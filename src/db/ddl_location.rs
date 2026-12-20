// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the project storage location (extension v46, domain:
//! `domain::projectlocation`).
//!
//! * `elager_projekt_lagerort` – ElagER's own data of a project's storage
//!   location that EleLa has no column for: the compartment (`Fach`) of the
//!   project box (EleLa `projekt.Kiste_ID`). One row per project
//!   (`Projekt_ID`, unique); `Projekt_GUID` is the project's IDGUID, so a row
//!   left behind by a project deleted elsewhere (EleLa) never shows up at a
//!   new project with the same ID. The boxes themselves stay in EleLa's
//!   columns `projekt.Kiste_ID` and `projekt.BKiste_ID` (kitting box).
//!
//! EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum) and the stamp/audit
//! triggers of the sales tables; `db uninstall` removes the triggers and keeps
//! the table (user data, also with `--purge`).

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers};
use super::ddl_sales::{create_table, index, Col, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

pub const TABLE: &str = "elager_projekt_lagerort";

/// Longest compartment text: like EleLa's `bauteilkiste.Lagernr` (VARCHAR(40)).
pub const FACH_MAX: u16 = 40;

const LAGERORT: &[Col] = &[("Projekt_ID", Ty::Int, "NOT NULL"), ("Projekt_GUID", Ty::Str(38), ""), ("Fach", Ty::Str(FACH_MAX), "")];

fn stamp_triggers(b: Backend) -> Vec<String> {
    let t = TABLE;
    let mut v = Vec::new();
    match b {
        Backend::Sqlite => {
            for s in ["ai", "au", "ad"] {
                v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"));
            }
            v.extend(sqlite_stamp_triggers(t));
        }
        Backend::Postgres => {
            v.push(format!("DROP TRIGGER IF EXISTS elager_stamp_{t} ON {t}"));
            v.push(format!("CREATE TRIGGER elager_stamp_{t} BEFORE INSERT OR UPDATE ON {t} FOR EACH ROW EXECUTE FUNCTION {PG_STAMP_FN}()"));
            v.push(format!("DROP TRIGGER IF EXISTS elager_audit_{t} ON {t}"));
            v.push(format!("CREATE TRIGGER elager_audit_{t} AFTER INSERT OR UPDATE OR DELETE ON {t} FOR EACH ROW EXECUTE FUNCTION {PG_AUDIT_FN}()"));
        }
        Backend::MySql => {
            for s in ["bi", "bu", "ai", "au", "ad"] {
                v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"));
            }
            v.extend(mysql_stamp_triggers(t));
        }
    }
    v
}

/// Removes the stamp/audit triggers of v46 (uninstall; PostgreSQL: they go
/// with the functions of the sales tables).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => ["ai", "au", "ad"].iter().map(|s| format!("DROP TRIGGER IF EXISTS elager_{TABLE}_{s}")).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => ["bi", "bu", "ai", "au", "ad"].iter().map(|s| format!("DROP TRIGGER IF EXISTS elager_{TABLE}_{s}")).collect(),
    }
}

/// All statements of v46 (each idempotent; needs the sales tables and their
/// PostgreSQL functions first). No reference to EleLa's tables: the CI runs
/// this on databases without the EleLa schema.
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![create_table(b, TABLE, LAGERORT, &[]), index(b, true, "elager_projekt_lagerort_ux", TABLE, "Projekt_ID")];
    if b == Backend::MySql {
        v.push(format!(
            "{}Eindeutiger Index elager_projekt_lagerort_ux fehlt nach dem Upgrade (CREATE INDEX fehlgeschlagen?), Version nicht erhöht\nSELECT 1 FROM {TABLE} FORCE INDEX (elager_projekt_lagerort_ux) WHERE 1 = 0",
            super::ddl::CHECK
        ));
    }
    v.extend(stamp_triggers(b));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_create_one_table() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b);
            assert!(s[0].contains("CREATE TABLE IF NOT EXISTS elager_projekt_lagerort ("), "{b:?}");
            assert!(s[0].contains("Fach") && s[0].contains("Projekt_GUID"), "{b:?}");
            assert!(s.iter().any(|x| x.contains("elager_projekt_lagerort_ux")), "{b:?}");
            // no EleLa table: the CI runs it on databases without the EleLa schema
            assert!(!s.iter().any(|x| x.contains(" projekt ") || x.contains(" projekt(")), "{b:?}");
            assert_eq!(uninstall_statements(b).is_empty(), b == Backend::Postgres);
        }
    }
}
