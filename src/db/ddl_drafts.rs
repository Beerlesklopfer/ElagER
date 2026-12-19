// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of drafts of document mails and mail signatures (extension v36,
//! domain: `domain::doc_drafts`, `domain::signature`).
//!
//! * `elager_beleg_entwurf` – a mail of the send dialog (invoice, offer,
//!   purchase order) put into the Drafts folder of the sending account
//!   instead of being sent: the document (`Beleg` rechnung | angebot |
//!   bestellung, `Beleg_ID`, `Art` Rechnung | Erinnerung for invoices), the
//!   `Token` of its header `X-ElageR-Beleg` (unique, random), where it went
//!   (`Konto_ID`, `Konto`, `Ordner`), what it says (`An`, `Bcc`, `Absender`,
//!   `Betreff`, `Message_ID`), who stored it when; for a purchase order in
//!   draft status the final PDF stored with it (`Datum`, `Datei`, `Sha256`,
//!   `Stand` = fingerprint of its lines). `Versendet`/`Versand_Message_ID`
//!   are set when the mail app sends it (the send log of the document gets
//!   its row then).
//! * `elager_mailkonto.Signatur` – the signature of a mail account.
//!
//! Both follow EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum; stamp and
//! audit triggers like the sales tables). On `db uninstall` (also `--purge`)
//! the triggers go; table and column stay.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers, CHECK, TRY};
use super::ddl_sales::{create_table, index, Col, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

pub const TABLE: &str = "elager_beleg_entwurf";

/// The tables of v36 (stamp/audit triggers, removed again by uninstall).
pub const DRAFT_TABLES: &[&str] = &[TABLE];

/// Values of `Beleg`.
pub const KINDS: &[&str] = &["rechnung", "angebot", "bestellung"];

const ENTWURF: &[Col] = &[
    ("Beleg", Ty::Str(12), "NOT NULL"),
    ("Beleg_ID", Ty::Int, "NOT NULL"),
    // invoices: Rechnung | Erinnerung; else empty
    ("Art", Ty::Str(12), ""),
    ("Token", Ty::Str(40), "NOT NULL"),
    ("Zeit", Ty::Ts, "NOT NULL"),
    ("Konto_ID", Ty::Int, ""),
    ("Konto", Ty::Str(32), ""),
    ("Ordner", Ty::Str(250), ""),
    ("An", Ty::Str(500), ""),
    ("Bcc", Ty::Str(250), ""),
    ("Absender", Ty::Str(250), ""),
    ("Betreff", Ty::Str(255), ""),
    ("Message_ID", Ty::Str(255), ""),
    ("Benutzer", Ty::Str(100), ""),
    // purchase order in draft status: the final PDF stored for this draft
    ("Datum", Ty::Date, ""),
    ("Datei", Ty::Str(250), ""),
    ("Sha256", Ty::Str(64), ""),
    ("Stand", Ty::Str(64), ""),
    // sent from the mail app
    ("Versendet", Ty::Ts, ""),
    ("Versand_Message_ID", Ty::Str(255), ""),
];

fn checks() -> Vec<String> {
    let kinds = KINDS.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ");
    vec![format!("CHECK (Beleg IN ({kinds}))")]
}

fn stamp_triggers(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for t in DRAFT_TABLES {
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
    }
    v
}

/// Removes the stamp/audit triggers of v36 (uninstall). On PostgreSQL they
/// go with the functions of the sales tables (CASCADE).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => DRAFT_TABLES.iter().flat_map(|t| ["ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => DRAFT_TABLES.iter().flat_map(|t| ["bi", "bu", "ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
    }
}

/// All statements of v36 (each idempotent; needs the sales tables with
/// `elager_mailkonto` and their PostgreSQL functions first).
pub fn statements(b: Backend) -> Vec<String> {
    let checks = checks();
    let c: Vec<&str> = checks.iter().map(String::as_str).collect();
    let mut v = vec![
        match b {
            Backend::Postgres => "ALTER TABLE elager_mailkonto ADD COLUMN IF NOT EXISTS Signatur TEXT".to_string(),
            _ => format!("{TRY}ALTER TABLE elager_mailkonto ADD COLUMN Signatur TEXT"),
        },
        create_table(b, TABLE, ENTWURF, &c),
        index(b, true, "elager_beleg_entwurf_token_ux", TABLE, "Token"),
        index(b, false, "elager_beleg_entwurf_beleg_ix", TABLE, "Beleg, Beleg_ID"),
    ];
    if b != Backend::Postgres {
        v.push(format!("{CHECK}Spalte Signatur von elager_mailkonto fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT Signatur FROM elager_mailkonto WHERE 1 = 0"));
    }
    v.extend(stamp_triggers(b));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_name_table_and_column() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {TABLE} (")), "{b:?}");
            assert!(s.contains("ADD COLUMN") && s.contains("Signatur"), "{b:?}");
            assert!(s.contains("elager_beleg_entwurf_token_ux"), "{b:?}");
        }
    }
}
