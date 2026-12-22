// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the export log of the inventory list (extension v52, domain:
//! `domain::inventurnachweis`).
//!
//! * `elager_inventur_export` – one row per downloaded inventory list (CSV,
//!   XLSX, PDF, JSON): time (the list's Stichtag), user, format, file name,
//!   size and SHA-256 of the file exactly as sent, scope and total value. With
//!   the hash a filed list can later be shown to be the one ElagER produced.
//!
//! EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum) and the stamp/audit
//! triggers of the sales tables, so every row also shows up in the change log
//! (`elager_audit`). Lock triggers keep the log append-only: a row is never
//! changed or deleted. `db uninstall` removes the stamp/audit triggers and
//! keeps the table with its locks (evidence, also with `--purge`).

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers};
use super::ddl_sales::{create_table, index, lock_triggers, protected_changed, Col, Rule, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

pub const TABLE: &str = "elager_inventur_export";

/// Longest scope text (longer ones are cut).
pub const UMFANG_MAX: u16 = 250;

const COLS: &[Col] = &[
    ("Zeit", Ty::Ts, "NOT NULL"),
    ("Benutzer", Ty::Str(100), ""),
    ("Format", Ty::Str(10), "NOT NULL"),
    ("Dateiname", Ty::Str(120), ""),
    ("Groesse", Ty::Int, ""),
    ("Sha256", Ty::Str(64), "NOT NULL"),
    ("Umfang", Ty::Str(UMFANG_MAX), ""),
    ("Plaetze", Ty::Int, ""),
    ("Wert", Ty::Money, ""),
];

const MSG_FIXED: &str = "Das Exportprotokoll der Inventurliste wird nicht geändert";
const MSG_DEL: &str = "Das Exportprotokoll der Inventurliste wird nicht gelöscht";

fn rules(b: Backend) -> Vec<Rule> {
    vec![Rule::new("UPDATE", protected_changed(b, COLS, &[]), MSG_FIXED), Rule::new("DELETE", "1 = 1", MSG_DEL)]
}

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

/// Removes the stamp/audit triggers of v52 (uninstall; PostgreSQL: they go
/// with the functions of the sales tables).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => ["ai", "au", "ad"].iter().map(|s| format!("DROP TRIGGER IF EXISTS elager_{TABLE}_{s}")).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => ["bi", "bu", "ai", "au", "ad"].iter().map(|s| format!("DROP TRIGGER IF EXISTS elager_{TABLE}_{s}")).collect(),
    }
}

/// All statements of v52 (each idempotent; needs the sales tables and their
/// PostgreSQL functions first). No reference to EleLa's tables: the CI runs
/// this on databases without the EleLa schema.
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![create_table(b, TABLE, COLS, &[]), index(b, false, "elager_inventur_export_zeit_ix", TABLE, "Zeit")];
    v.extend(stamp_triggers(b));
    v.extend(lock_triggers(b, TABLE, &rules(b)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_create_one_table() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b);
            assert!(s[0].contains("CREATE TABLE IF NOT EXISTS elager_inventur_export ("), "{b:?}");
            assert!(s[0].contains("Sha256 VARCHAR(64) NOT NULL") && s[0].contains("Umfang"), "{b:?}");
            assert!(s.iter().any(|x| x.contains("elager_inventur_export_zeit_ix")), "{b:?}");
            assert!(s.iter().any(|x| x.contains("elager_inventur_export_lock_bd")), "{b:?}");
            assert!(!s.iter().any(|x| x.contains(" bauteilkiste")), "{b:?}");
            assert_eq!(uninstall_statements(b).is_empty(), b == Backend::Postgres);
        }
    }
}
