// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the mail app (extension v34, domain: `domain::mail_links`).
//!
//! * `elager_mail_link` – a received or sent mail assigned to a project, an
//!   invoice or a purchase order: the mail account (`Konto_ID`, short name as
//!   text), where it was (`Ordner`, `Uid`, `Uidvalidity`; a mail may move
//!   later), its `Message_ID` (the stable key), subject, sender and date as a
//!   snapshot, and the target (`Ziel_Art` projekt | rechnung | bestellung,
//!   `Ziel_ID`). One mail per target at most (unique index).
//! * The role `admin` gets the new right `mail` once (marker [`ADMIN_MAIL_V34`]),
//!   so "admin: everything" stays true; removing it afterwards sticks.
//!
//! The table follows EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum) and
//! gets the stamp/audit triggers of the sales tables. On `db uninstall` (also
//! `--purge`) the stamp/audit triggers go; the table stays.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers};
use super::ddl_sales::{create_table, index, Col, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

/// The mail app's tables (stamp/audit triggers, removed again by uninstall).
pub const MAIL_TABLES: &[&str] = &["elager_mail_link"];

/// Marker in `elager_meta`: the role admin got the right `mail` (v34).
pub const ADMIN_MAIL_V34: &str = "rolle_admin_mail_v34";

/// Values of `elager_mail_link.Ziel_Art`.
pub const TARGET_KINDS: &[&str] = &["projekt", "rechnung", "bestellung"];

const MAIL_LINK: &[Col] = &[
    ("Konto_ID", Ty::Int, "NOT NULL"),
    ("Konto", Ty::Str(32), ""),
    ("Ordner", Ty::Str(250), ""),
    ("Uid", Ty::Int, ""),
    ("Uidvalidity", Ty::Int, ""),
    ("Message_ID", Ty::Str(250), "NOT NULL"),
    ("Betreff", Ty::Str(250), ""),
    ("Absender", Ty::Str(250), ""),
    // RFC 3339 as sent, text: no time zone conversion between the backends
    ("Datum", Ty::Str(40), ""),
    ("Ziel_Art", Ty::Str(20), "NOT NULL"),
    ("Ziel_ID", Ty::Int, "NOT NULL"),
    ("Erstellt_Von", Ty::Str(100), ""),
];

fn checks() -> Vec<String> {
    let kinds = TARGET_KINDS.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ");
    vec![format!("CHECK (Ziel_Art IN ({kinds}))")]
}

fn stamp_triggers(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for t in MAIL_TABLES {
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

/// Removes the stamp/audit triggers of the mail tables (uninstall). On
/// PostgreSQL they go with the functions of the sales tables (CASCADE).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => MAIL_TABLES.iter().flat_map(|t| ["ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => MAIL_TABLES.iter().flat_map(|t| ["bi", "bu", "ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
    }
}

/// The right `mail` for the role admin, once.
fn admin_right(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{ADMIN_MAIL_V34}')");
    let concat = match b {
        Backend::MySql => "CONCAT(COALESCE(Rechte, ''), ',mail')".to_string(),
        _ => "COALESCE(Rechte, '') || ',mail'".to_string(),
    };
    vec![
        format!(
            "UPDATE elager_rolle SET Rechte = {concat} WHERE LOWER(Name) = 'admin' AND LOWER(COALESCE(Rechte, '')) NOT LIKE '%mail%' AND {todo}"
        ),
        format!("INSERT INTO elager_meta (name, val, txt) SELECT '{ADMIN_MAIL_V34}', 1, 'Recht mail für admin'{dual} WHERE {todo}"),
    ]
}

/// All statements of v34 (each idempotent; needs the sales tables and their
/// PostgreSQL functions, i.e. `ddl_sales::statements` first, and the user tables).
pub fn statements(b: Backend) -> Vec<String> {
    let checks = checks();
    let mut v = vec![
        create_table(b, "elager_mail_link", MAIL_LINK, &checks.iter().map(String::as_str).collect::<Vec<_>>()),
        index(b, true, "elager_mail_link_ux", "elager_mail_link", "Konto_ID, Message_ID, Ziel_Art, Ziel_ID"),
        index(b, false, "elager_mail_link_ziel_ix", "elager_mail_link", "Ziel_Art, Ziel_ID"),
        index(b, false, "elager_mail_link_mid_ix", "elager_mail_link", "Message_ID"),
    ];
    v.extend(stamp_triggers(b));
    v.extend(admin_right(b));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_name_the_table() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            assert!(s.contains("CREATE TABLE IF NOT EXISTS elager_mail_link ("), "{b:?}");
            assert!(s.contains("elager_mail_link_ux"), "{b:?}");
            assert!(s.contains(ADMIN_MAIL_V34), "{b:?}");
        }
    }
}
