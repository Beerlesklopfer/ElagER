// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the DATEV export settings (extension v40, phase J5 of
//! `docs/BUCHHALTUNG.md`, domain: `domain::datev`).
//!
//! * `elager_datev` – one row (`Schluessel` = `datev`, unique): consultant
//!   number (`Beraternummer`), client number (`Mandantennummer`), length of
//!   the general ledger accounts (`Sachkontenlaenge`, default 4) and the first
//!   month of the fiscal year (`WJ_Beginn_Monat`, default 1 = 1 January).
//! * Own table instead of columns of `elager_firma`: the company is versioned
//!   by `Gueltig_Ab`, and a version an issued invoice names is never changed
//!   in place. These settings are not printed on any document and apply to
//!   every export from now on (a new tax adviser means new numbers for all
//!   years), so a version history would only force new company versions.
//! * No CHECK on the ranges (they are DATEV's, checked in Rust and easy to
//!   adapt; SQLite cannot change a CHECK of an existing table).
//!
//! EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum) and the stamp/audit
//! triggers of the sales tables; `db uninstall` removes the triggers and
//! keeps the table.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers};
use super::ddl_sales::{create_table, index, Col, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

pub const TABLE: &str = "elager_datev";

/// The value of `Schluessel` of the only row.
pub const KEY: &str = "datev";

const DATEV: &[Col] = &[
    ("Schluessel", Ty::Str(10), "NOT NULL"),
    ("Beraternummer", Ty::Int, ""),
    ("Mandantennummer", Ty::Int, ""),
    ("Sachkontenlaenge", Ty::Int, "NOT NULL DEFAULT 4"),
    ("WJ_Beginn_Monat", Ty::Int, "NOT NULL DEFAULT 1"),
];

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

/// Removes the stamp/audit triggers of `elager_datev` (uninstall; PostgreSQL:
/// they go with the functions of the sales tables).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => ["ai", "au", "ad"].iter().map(|s| format!("DROP TRIGGER IF EXISTS elager_{TABLE}_{s}")).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => ["bi", "bu", "ai", "au", "ad"].iter().map(|s| format!("DROP TRIGGER IF EXISTS elager_{TABLE}_{s}")).collect(),
    }
}

/// All statements of v40 (each idempotent; needs the sales tables first).
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![create_table(b, TABLE, DATEV, &[]), index(b, true, "elager_datev_ux", TABLE, "Schluessel")];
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
            assert!(s[0].contains("CREATE TABLE IF NOT EXISTS elager_datev ("), "{b:?}");
            assert!(s[0].contains("Sachkontenlaenge"), "{b:?}");
            assert!(s.iter().any(|x| x.contains("elager_datev_ux")), "{b:?}");
        }
    }
}
