// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the personal sender, the clerk and the organisation-wide mail
//! footer (extension v45; domain: `domain::clerk`, `domain::mail_footer`,
//! `domain::mail_accounts`).
//!
//! * `elager_benutzer.Anzeigename`, `.Email`, `.Telefon`, `.Funktion` – the
//!   clerk data of a user (own profile, user administration).
//! * `elager_mailkonto.Benutzer_ID` – the user whose personal mailbox the
//!   account is (at most one account per user, unique index; NULL: an
//!   account of the company).
//! * `elager_beleg_bearbeiter` – the clerk of a document as a snapshot
//!   (invoice, offer, purchase order: `Beleg`, `Beleg_ID`; user id and name,
//!   function, phone, e-mail), written once when the document is finalized
//!   or first sent; append-only by trigger, so a later change of the profile
//!   never changes it.
//! * `elager_mail_vorlage` – texts for all mails of the organisation; today
//!   one row `Name` = `fusszeile`: the footer under every outgoing mail
//!   (`Text`, `Aktiv`). On the upgrade the signature of the first mail
//!   account that has one (`elager_mailkonto.Signatur`, v36) becomes its
//!   start value, once (marker [`FOOTER_MIGRATED`]); the column `Signatur`
//!   stays but is no longer used.
//! * `Konto` in the send logs `elager_rechnung_versand`,
//!   `elager_angebot_versand`, `elager_bestellung_versand`: the short name
//!   of the mail account that sent.
//!
//! The tables follow EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum;
//! stamp and audit triggers like the sales tables). On `db uninstall` (also
//! `--purge`) the stamp/audit triggers go; tables and columns stay.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers, CHECK, TRY};
use super::ddl_sales::{create_table, index, lock_triggers, protected_changed, Col, Rule, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

/// The clerk snapshots.
pub const CLERKS: &str = "elager_beleg_bearbeiter";
/// Texts of the organisation (the mail footer).
pub const TEXTS: &str = "elager_mail_vorlage";

/// The tables of v45 (stamp/audit triggers, removed again by uninstall).
pub const TABLES: &[&str] = &[CLERKS, TEXTS];

/// Values of `elager_beleg_bearbeiter.Beleg`.
pub const KINDS: &[&str] = &["rechnung", "angebot", "bestellung"];

/// `elager_mail_vorlage.Name` of the footer.
pub const FOOTER: &str = "fusszeile";

/// Marker in `elager_meta`: the signature was taken over as footer (v45).
pub const FOOTER_MIGRATED: &str = "mail_fusszeile_v45";

/// The profile columns added to `elager_benutzer`: name, type.
pub const USER_COLS: &[(&str, u16)] = &[("Anzeigename", 100), ("Email", 250), ("Telefon", 50), ("Funktion", 100)];

/// The send logs that get the column `Konto`.
pub const SEND_LOGS: &[&str] = &["elager_rechnung_versand", "elager_angebot_versand", "elager_bestellung_versand"];

const MSG_CLERK: &str = "Sachbearbeiter eines Belegs ist unveränderlich: der Eintrag wird weder geändert noch gelöscht";

const BEARBEITER: &[Col] = &[
    ("Beleg", Ty::Str(12), "NOT NULL"),
    ("Beleg_ID", Ty::Int, "NOT NULL"),
    ("Benutzer_ID", Ty::Int, ""),
    ("Benutzer", Ty::Str(50), ""),
    ("Name", Ty::Str(100), "NOT NULL"),
    ("Funktion", Ty::Str(100), ""),
    ("Telefon", Ty::Str(50), ""),
    ("Email", Ty::Str(250), ""),
    ("Zeit", Ty::Ts, ""),
];

const VORLAGE: &[Col] = &[
    ("Name", Ty::Str(40), "NOT NULL"),
    ("Text", Ty::Text, ""),
    ("Aktiv", Ty::Flag, "NOT NULL DEFAULT 1"),
    ("Geaendert_Von", Ty::Str(100), ""),
];

fn checks() -> Vec<String> {
    let kinds = KINDS.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ");
    vec![format!("CHECK (Beleg IN ({kinds}))")]
}

fn add_column(b: Backend, table: &str, col: &str, ty: &str) -> String {
    match b {
        Backend::Postgres => format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS {col} {ty}"),
        _ => format!("{TRY}ALTER TABLE {table} ADD COLUMN {col} {ty}"),
    }
}

fn check_column(table: &str, col: &str) -> String {
    format!("{CHECK}Spalte {col} von {table} fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT {col} FROM {table} WHERE 1 = 0")
}

fn stamp_triggers(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for t in TABLES {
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

/// Removes the stamp/audit triggers of v45 (uninstall). On PostgreSQL they
/// go with the functions of the sales tables (CASCADE).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    let sfx: &[&str] = match b {
        Backend::Sqlite => &["ai", "au", "ad"],
        Backend::Postgres => return Vec::new(),
        Backend::MySql => &["bi", "bu", "ai", "au", "ad"],
    };
    TABLES.iter().flat_map(|t| sfx.iter().map(move |s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect()
}

/// The signature of the first account that has one becomes the footer, once
/// and only when there is no footer yet.
fn migrate_signature(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{FOOTER_MIGRATED}')");
    vec![
        format!(
            "INSERT INTO {TEXTS} (Name, Text, Aktiv, Geaendert_Von) SELECT '{FOOTER}', k.Signatur, 1, 'Upgrade v45' FROM elager_mailkonto k \
             WHERE k.Signatur IS NOT NULL AND TRIM(k.Signatur) <> '' AND {todo} \
             AND NOT EXISTS (SELECT 1 FROM {TEXTS} f WHERE f.Name = '{FOOTER}') \
             AND k.ID = (SELECT MIN(s.ID) FROM elager_mailkonto s WHERE s.Signatur IS NOT NULL AND TRIM(s.Signatur) <> '')"
        ),
        format!("INSERT INTO elager_meta (name, val, txt) SELECT '{FOOTER_MIGRATED}', 1, 'Signatur als Mail-Fußzeile übernommen'{dual} WHERE {todo}"),
    ]
}

/// All statements of v45 (each idempotent; needs the user tables, the sales
/// tables with `elager_mailkonto` and their PostgreSQL functions, the offer
/// tables and the signature column of v36 first).
pub fn statements(b: Backend) -> Vec<String> {
    let checks = checks();
    let c: Vec<&str> = checks.iter().map(String::as_str).collect();
    let mut v = Vec::new();
    for (col, n) in USER_COLS {
        v.push(add_column(b, "elager_benutzer", col, &format!("VARCHAR({n})")));
    }
    v.push(add_column(b, "elager_mailkonto", "Benutzer_ID", "INTEGER"));
    for t in SEND_LOGS {
        v.push(add_column(b, t, "Konto", "VARCHAR(32)"));
    }
    if b != Backend::Postgres {
        for (col, _) in USER_COLS {
            v.push(check_column("elager_benutzer", col));
        }
        v.push(check_column("elager_mailkonto", "Benutzer_ID"));
        for t in SEND_LOGS {
            v.push(check_column(t, "Konto"));
        }
    }
    // several NULLs are allowed in a unique index on all three backends
    v.push(index(b, true, "elager_mailkonto_benutzer_ux", "elager_mailkonto", "Benutzer_ID"));
    v.push(create_table(b, CLERKS, BEARBEITER, &c));
    v.push(index(b, true, "elager_beleg_bearbeiter_ux", CLERKS, "Beleg, Beleg_ID"));
    v.push(create_table(b, TEXTS, VORLAGE, &[]));
    v.push(index(b, true, "elager_mail_vorlage_ux", TEXTS, "Name"));
    if b == Backend::MySql {
        for (t, i) in [("elager_mailkonto", "elager_mailkonto_benutzer_ux"), (CLERKS, "elager_beleg_bearbeiter_ux"), (TEXTS, "elager_mail_vorlage_ux")] {
            v.push(format!("{CHECK}Eindeutiger Index {i} fehlt nach dem Upgrade (CREATE INDEX fehlgeschlagen?), Version nicht erhöht\nSELECT 1 FROM {t} FORCE INDEX ({i}) WHERE 1 = 0"));
        }
    }
    v.extend(stamp_triggers(b));
    // the snapshot is written once and never changed (the stamp columns may follow)
    v.extend(lock_triggers(b, CLERKS, &[Rule::new("UPDATE", protected_changed(b, BEARBEITER, &[]), MSG_CLERK), Rule::new("DELETE", "1 = 1", MSG_CLERK)]));
    v.extend(migrate_signature(b));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_name_tables_columns_and_marker() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for t in TABLES {
                assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {t} (")), "{t} {b:?}");
            }
            for (col, _) in USER_COLS {
                assert!(s.contains("elager_benutzer ADD COLUMN") && s.contains(col), "{col} {b:?}");
            }
            assert!(s.contains("elager_mailkonto_benutzer_ux") && s.contains(FOOTER_MIGRATED), "{b:?}");
            assert!(s.contains(MSG_CLERK), "{b:?}");
            assert_eq!(uninstall_statements(b).is_empty(), b == Backend::Postgres);
        }
    }
}
