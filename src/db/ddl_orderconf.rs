// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the order confirmations from suppliers (extension v44, domain:
//! `domain::orderconf`, fetch: `crate::orderconfmail`).
//!
//! * `elager_auftragsbestaetigung` – one order confirmation (AB) as fetched
//!   from a mail: the mail (SHA-256 of its Message-ID `Mail_Key`, unique;
//!   account, folder, UID and UIDVALIDITY to mark it read later), the
//!   supplier (`Adr_ID`, how it was recognised), our purchase order when the
//!   mail answers one (`Bestellung_ID`), what was read from it (supplier order
//!   number `Auftrag`, date, our customer number, shipping, total, payment
//!   method, `Netto` = prices are net), the text the positions were read
//!   from and its `Status`: `neu` → `uebernommen` | `abgelehnt` | `ignoriert`.
//! * `elager_auftragsbestaetigung_pos` – the positions as read (supplier
//!   article number, description, quantity, unit price, line total; `Unklar`
//!   with the raw line when the reading was ambiguous) and the order line
//!   (`bestellen.ID`) it was assigned to by hand or when applied.
//! * `elager_auftragsbestaetigung_anhang` – the PDF attachments of the mail
//!   (BLOB with SHA-256).
//!
//! UID and UIDVALIDITY are text: both are unsigned 32-bit numbers, larger
//! than PostgreSQL's INTEGER. EleLa's conventions (ID, IDGUID, IDGUIDT,
//! AendDatum) and the stamp/audit triggers of the sales tables; `db
//! uninstall` removes the triggers and keeps the tables.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers, CHECK};
use super::ddl_sales::{create_table, index, Col, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

pub const TABLE: &str = "elager_auftragsbestaetigung";
pub const POS: &str = "elager_auftragsbestaetigung_pos";
pub const ATTACHMENTS: &str = "elager_auftragsbestaetigung_anhang";

/// All tables of v44 (parents first).
pub const TABLES: &[&str] = &[TABLE, POS, ATTACHMENTS];

/// Values of `elager_auftragsbestaetigung.Status`.
pub const STATES: &[&str] = &["neu", "uebernommen", "abgelehnt", "ignoriert"];

const AB: &[Col] = &[
    // SHA-256 of the Message-ID (fixed length: fits a unique index everywhere)
    ("Mail_Key", Ty::Str(64), "NOT NULL"),
    ("Message_ID", Ty::Str(255), ""),
    ("Konto_ID", Ty::Int, ""),
    ("Konto", Ty::Str(32), ""),
    ("Ordner", Ty::Str(500), ""),
    ("UID", Ty::Str(20), ""),
    ("UIDValidity", Ty::Str(20), ""),
    ("Betreff", Ty::Str(255), ""),
    ("Von", Ty::Str(255), ""),
    ("Mail_Datum", Ty::Str(64), ""),
    // supplier (adr.ID, no foreign key) and how it was found
    ("Adr_ID", Ty::Int, ""),
    ("Erkannt", Ty::Str(20), ""),
    // our purchase order (elager_bestellung.ID) the mail answers or names
    ("Bestellung_ID", Ty::Int, ""),
    ("Bezug", Ty::Str(50), ""),
    // read from the confirmation
    ("Auftrag", Ty::Str(50), ""),
    ("Auftrag_Datum", Ty::Date, ""),
    ("Kunden_Nr", Ty::Str(50), ""),
    ("Zahlungsart", Ty::Str(50), ""),
    ("Versand", Ty::Money, ""),
    ("Summe", Ty::Money, ""),
    ("Waehrung", Ty::Str(3), ""),
    ("Netto", Ty::Flag, "NOT NULL DEFAULT 0"),
    // text | html | pdf: what the positions were read from
    ("Quelle", Ty::Str(10), ""),
    ("Text", Ty::Text, ""),
    ("Hinweise", Ty::Text, ""),
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'neu'"),
    ("Erfasst", Ty::Ts, ""),
    ("Erledigt_Am", Ty::Ts, ""),
    ("Erledigt_Von", Ty::Str(100), ""),
    // what was applied (one line per change) or why it was rejected
    ("Ergebnis", Ty::Text, ""),
    ("Gelesen", Ty::Flag, "NOT NULL DEFAULT 0"),
];

const AB_POS: &[Col] = &[
    ("AB_ID", Ty::Int, "NOT NULL"),
    ("Nr", Ty::Int, "NOT NULL"),
    ("ArtikelNr", Ty::Str(60), ""),
    ("Bezeichnung", Ty::Str(250), ""),
    ("Menge", Ty::Qty, ""),
    ("Einzelpreis", Ty::Qty, ""),
    ("Gesamtpreis", Ty::Money, ""),
    ("Unklar", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Roh", Ty::Str(500), ""),
    // the order line (bestellen.ID): by hand (manuell) or when applied
    ("Bestellen_ID", Ty::Int, ""),
    ("Zuordnung", Ty::Str(20), ""),
];

const AB_ANHANG: &[Col] = &[
    ("AB_ID", Ty::Int, "NOT NULL"),
    ("Nr", Ty::Int, "NOT NULL"),
    ("Name", Ty::Str(255), ""),
    ("Typ", Ty::Str(100), ""),
    ("Groesse", Ty::Int, ""),
    ("Sha256", Ty::Str(64), ""),
    ("Datei", Ty::Blob, ""),
];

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

/// Removes the stamp/audit triggers (uninstall; PostgreSQL: they go with the
/// functions of the sales tables). The tables and their rows stay.
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    let sfx: &[&str] = match b {
        Backend::Sqlite => &["ai", "au", "ad"],
        Backend::Postgres => return Vec::new(),
        Backend::MySql => &["bi", "bu", "ai", "au", "ad"],
    };
    TABLES.iter().flat_map(|t| sfx.iter().map(move |s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect()
}

/// All statements of v44 (each idempotent; needs the sales tables first for
/// the PostgreSQL trigger functions).
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![
        create_table(b, TABLE, AB, &[]),
        create_table(b, POS, AB_POS, &[]),
        create_table(b, ATTACHMENTS, AB_ANHANG, &[]),
        index(b, true, "elager_ab_mailkey_ux", TABLE, "Mail_Key"),
        index(b, false, "elager_ab_status_ix", TABLE, "Status"),
        index(b, true, "elager_ab_pos_ux", POS, "AB_ID, Nr"),
        index(b, true, "elager_ab_anhang_ux", ATTACHMENTS, "AB_ID, Nr"),
    ];
    if b == Backend::MySql {
        // indexes are TRY steps on MariaDB/MySQL: a missing unique index would
        // let the same mail in twice – the version is not raised then
        for (t, i) in [(TABLE, "elager_ab_mailkey_ux"), (POS, "elager_ab_pos_ux"), (ATTACHMENTS, "elager_ab_anhang_ux")] {
            v.push(format!("{CHECK}Eindeutiger Index {i} fehlt nach dem Upgrade (CREATE INDEX fehlgeschlagen?), Version nicht erhöht\nSELECT 1 FROM {t} FORCE INDEX ({i}) WHERE 1 = 0"));
        }
    }
    v.extend(stamp_triggers(b));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_create_three_tables() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b);
            for t in TABLES {
                assert!(s.iter().any(|x| x.contains(&format!("CREATE TABLE IF NOT EXISTS {t} ("))), "{t} {b:?}");
            }
            assert!(s.iter().any(|x| x.contains("elager_ab_mailkey_ux")), "{b:?}");
            assert_eq!(uninstall_statements(b).is_empty(), b == Backend::Postgres);
        }
    }
}
