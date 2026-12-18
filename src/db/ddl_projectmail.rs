// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the project mail folders (extension v33, `domain::projectmail`).
//!
//! * `elager_projekt_mail` – one row per project (unique `Projekt_ID`,
//!   `Projekt_GUID` = the project's IDGUID): the switch `Aktiv` (mail folder
//!   on/off), the folder as shown (`Ordner`, e.g. `Projekte/Netzteil`) and as
//!   the server names it (`Postfach`: delimiter of the server, modified
//!   UTF-7), the account that holds it (`Konto`, short name), and the state
//!   of the last folder step (`Status`, `Fehler`, `Geprueft`). A project
//!   without a row has the switch off.
//! * `elager_mail_ablage` – what ElageR filed into project folders: `Art`
//!   `gesendet` (a copy of a sent invoice, offer or purchase order; its
//!   Message-ID is what replies are matched against) or `antwort` (a reply
//!   moved from INBOX). Unique per (Art, Message_ID, Projekt_ID): a reply is
//!   moved at most once, also when the user moves it back.
//!
//! Neither table gets stamp/audit or lock triggers; both hold user data and
//! stay on `db uninstall` (also with `--purge`).

use super::ddl_sales::{create_table, index, Col, Ty};
use super::Backend;

/// The tables of v33.
#[cfg_attr(not(test), allow(dead_code))]
pub const PROJECT_MAIL_TABLES: &[&str] = &["elager_projekt_mail", "elager_mail_ablage"];

const PROJEKT_MAIL: &[Col] = &[
    ("Projekt_ID", Ty::Int, "NOT NULL"),
    ("Projekt_GUID", Ty::Guid, ""),
    ("Aktiv", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Ordner", Ty::Str(255), ""),
    ("Postfach", Ty::Str(500), ""),
    ("Konto", Ty::Str(32), ""),
    ("Status", Ty::Str(16), ""),
    ("Fehler", Ty::Str(500), ""),
    ("Geprueft", Ty::Ts, ""),
];

const ABLAGE: &[Col] = &[
    ("Projekt_ID", Ty::Int, "NOT NULL"),
    ("Art", Ty::Str(16), "NOT NULL"),
    ("Message_ID", Ty::Str(255), "NOT NULL"),
    // for a reply: the Message-ID of the sent mail it answers
    ("Bezug", Ty::Str(255), ""),
    // rechnung | angebot | bestellung
    ("Beleg", Ty::Str(16), ""),
    ("Beleg_ID", Ty::Int, ""),
    ("Betreff", Ty::Str(255), ""),
    ("Von", Ty::Str(255), ""),
    ("Zeit", Ty::Ts, ""),
    // offen | ok | fehler
    ("Status", Ty::Str(16), ""),
    ("Fehler", Ty::Str(500), ""),
];

/// All statements of v33 (each idempotent).
pub fn statements(b: Backend) -> Vec<String> {
    vec![
        create_table(b, "elager_projekt_mail", PROJEKT_MAIL, &[]),
        index(b, true, "elager_projekt_mail_ux", "elager_projekt_mail", "Projekt_ID"),
        create_table(b, "elager_mail_ablage", ABLAGE, &[]),
        index(b, true, "elager_mail_ablage_ux", "elager_mail_ablage", "Art, Message_ID, Projekt_ID"),
        index(b, false, "elager_mail_ablage_projekt_ix", "elager_mail_ablage", "Projekt_ID"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_name_all_tables() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for t in PROJECT_MAIL_TABLES {
                assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {t} (")), "{t} on {b:?}");
            }
            assert!(s.contains("elager_mail_ablage_ux"), "{b:?}");
        }
    }
}
