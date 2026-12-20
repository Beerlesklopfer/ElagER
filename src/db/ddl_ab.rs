// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the order confirmations to customers (extension v50,
//! `domain::customer_ab`). Not to be mixed up with the order confirmations
//! of suppliers (`ddl_orderconf`, v44, `elager_auftragsbestaetigung`).
//!
//! An order confirmation (Auftragsbestätigung, AB) lies between offer and
//! invoice. It lives in ElagER's own tables only: EleLa has no such document
//! and none of its tables is written.
//!
//! * `elager_kundenab` – the header: status (Entwurf | bestaetigt |
//!   berechnet | storniert), number `AB<Jahr>-<NNNN>` from
//!   `elager_nummernkreis` (kind `Auftragsbestätigung`, assigned when it is
//!   confirmed), the offer it comes from (`Angebot_ID` = `kosten.ID`, the
//!   public id of offers), customer snapshot with the customer's own order
//!   number and date, delivery date, down payment (amount or percent, the
//!   amount fixed when confirmed), the number of devices built from the
//!   project's BOM (`Fertigung_Menge`, for the material reservation), texts,
//!   totals, stored PDF with its SHA-256 and the clerk as snapshot (the
//!   clerk table of v45 only knows invoices, offers and purchase orders).
//! * `elager_kundenabpos` – the lines; `Angebotpos_ID` names the offer line
//!   a line was taken from (deviations are shown against it), `Liefertermin`
//!   a delivery date of the line.
//! * `elager_kundenab_versand` – send log (append-only, like the offers').
//! * `elager_kundenab_vorgabe` – defaults: texts and e-mail template.
//! * `elager_kundenab_reservierung` – the material reserved when the AB was
//!   confirmed: one row per variant and source (line or BOM), `aktiv` until
//!   the AB is invoiced or cancelled (`aufgeloest`). ElagER's own claim on
//!   the stock: EleLa's `bauteilkiste.MengeRes` (meaning not settled) is not
//!   written.
//! * `elager_kundenab_rechnung` – which invoice was made from which AB
//!   (printed as "Bezug: Auftragsbestätigung AB…"); the row of an invoice
//!   draft goes with the draft.
//!
//! Lock triggers: once confirmed, only `Status` (bestaetigt → berechnet |
//! storniert, berechnet → storniert | bestaetigt; never back to a draft,
//! storniert is final), `Status_Am` and `Storno_Grund` change; it is never
//! deleted; its lines are locked. A changed order is a new AB.
//!
//! EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum) and the stamp/audit
//! triggers of the sales tables; `db uninstall` removes the stamp/audit
//! triggers, tables and lock triggers stay (user data).

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers};
use super::ddl_sales::{
    create_table, header_rules, index, line_rules, lock_triggers, protected_changed, versand_rules, Col, Rule, Ty, PG_AUDIT_FN, PG_STAMP_FN,
};
use super::Backend;

pub const TABLE: &str = "elager_kundenab";
pub const POS: &str = "elager_kundenabpos";
pub const LOG: &str = "elager_kundenab_versand";
pub const SETTINGS: &str = "elager_kundenab_vorgabe";
pub const RESERVATIONS: &str = "elager_kundenab_reservierung";
pub const INVOICES: &str = "elager_kundenab_rechnung";

/// All tables of v50 (stamp/audit triggers, removed again by uninstall).
pub const TABLES: &[&str] = &[TABLE, POS, LOG, SETTINGS, RESERVATIONS, INVOICES];

const KUNDENAB: &[Col] = &[
    ("Bezeichnung", Ty::Str(100), ""),
    // Entwurf | bestaetigt | berechnet | storniert
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'Entwurf'"),
    // AB2026-0001; NULL while a draft
    ("Nummer", Ty::Str(40), ""),
    // the day it was confirmed
    ("Datum", Ty::Date, ""),
    // the offer it comes from: kosten.ID (the public id of offers), no foreign key
    ("Angebot_ID", Ty::Int, ""),
    ("Adr_ID", Ty::Int, ""),
    ("Projekt_ID", Ty::Int, ""),
    ("Kunde_Name", Ty::Str(100), ""),
    ("Kunde_Zusatz", Ty::Str(100), ""),
    ("Kunde_Strasse", Ty::Str(100), ""),
    ("Kunde_PLZ", Ty::Str(20), ""),
    ("Kunde_Ort", Ty::Str(100), ""),
    ("Kunde_Land", Ty::Str(2), ""),
    ("Kunde_UStIdNr", Ty::Str(20), ""),
    ("Kunde_Nr", Ty::Str(30), ""),
    // the customer's own order: number and date ("Ihre Bestellung")
    ("Kunde_Bestellnr", Ty::Str(60), ""),
    ("Kunde_Bestelldatum", Ty::Date, ""),
    // delivery date of the whole order (lines may have their own)
    ("Liefertermin", Ty::Date, ""),
    // down payment: betrag (a gross amount) | prozent (of the gross total)
    ("Anzahlung_Art", Ty::Str(8), ""),
    ("Anzahlung_Wert", Ty::Qty, ""),
    // the gross amount of the down payment, fixed when confirmed
    ("Anzahlung_Betrag", Ty::Money, ""),
    // devices built from the project's BOM (material reservation); NULL: none
    ("Fertigung_Menge", Ty::Qty, ""),
    ("Einleitung", Ty::Text, ""),
    ("Schluss", Ty::Text, ""),
    ("Kleinunternehmer", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Firma_ID", Ty::Int, ""),
    ("Summe_Netto", Ty::Money, ""),
    ("Summe_USt", Ty::Money, ""),
    ("Summe_Brutto", Ty::Money, ""),
    ("Datei", Ty::Str(500), ""),
    ("Sha256", Ty::Str(64), ""),
    // the clerk when confirmed (snapshot of the user's profile)
    ("Bearbeiter_ID", Ty::Int, ""),
    ("Bearbeiter", Ty::Str(50), ""),
    ("Bearbeiter_Name", Ty::Str(100), ""),
    ("Bearbeiter_Funktion", Ty::Str(100), ""),
    ("Bearbeiter_Telefon", Ty::Str(50), ""),
    ("Bearbeiter_Email", Ty::Str(250), ""),
    ("Erstellt_Von", Ty::Str(100), ""),
    ("Abgeschlossen_Von", Ty::Str(100), ""),
    ("Abgeschlossen_Am", Ty::Ts, ""),
    // day of the last status change after confirming (invoiced, cancelled)
    ("Status_Am", Ty::Date, ""),
    ("Storno_Grund", Ty::Str(250), ""),
];

const KUNDENAB_CHECKS: &[&str] = &[
    "CHECK (Status IN ('Entwurf', 'bestaetigt', 'berechnet', 'storniert'))",
    // a confirmed AB has its number and stored PDF
    "CHECK (Status = 'Entwurf' OR (Nummer IS NOT NULL AND Datei IS NOT NULL AND Sha256 IS NOT NULL))",
    "CHECK (Anzahlung_Art IS NULL OR Anzahlung_Art IN ('betrag', 'prozent'))",
    "CHECK (Anzahlung_Wert IS NULL OR Anzahlung_Wert >= 0)",
    "CHECK (Fertigung_Menge IS NULL OR Fertigung_Menge > 0)",
];

const KUNDENABPOS: &[Col] = &[
    ("KundenAB_ID", Ty::Int, "NOT NULL"),
    ("Nr", Ty::Int, "NOT NULL"),
    ("Bezeichnung", Ty::Str(255), "NOT NULL"),
    ("Beschreibung", Ty::Text, ""),
    ("Menge", Ty::Qty, "NOT NULL"),
    // UN/ECE Rec 20 (C62 piece, HUR hour …)
    ("Einheit", Ty::Str(3), "NOT NULL DEFAULT 'C62'"),
    ("Einzelpreis", Ty::Qty, "NOT NULL"),
    ("USt_Kategorie", Ty::Str(2), "NOT NULL"),
    // normal | ermaessigt (category S)
    ("USt_Stufe", Ty::Str(20), ""),
    ("USt_Satz", Ty::Pct, "NOT NULL"),
    ("UstSatz_ID", Ty::Int, ""),
    ("Netto", Ty::Money, "NOT NULL"),
    ("BauteilVariante_ID", Ty::Int, ""),
    ("ProjektPos_ID", Ty::Int, ""),
    // the offer line it was taken from (elager_angebotpos.ID)
    ("Angebotpos_ID", Ty::Int, ""),
    ("Liefertermin", Ty::Date, ""),
];

const VERSAND: &[Col] = &[
    ("KundenAB_ID", Ty::Int, "NOT NULL"),
    ("Zeit", Ty::Ts, "NOT NULL"),
    ("An", Ty::Str(500), "NOT NULL"),
    ("Bcc", Ty::Str(250), ""),
    ("Absender", Ty::Str(250), ""),
    ("Betreff", Ty::Str(255), ""),
    ("Message_ID", Ty::Str(255), ""),
    ("Benutzer", Ty::Str(100), ""),
    ("Ok", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Fehler", Ty::Text, ""),
    ("Konto", Ty::Str(32), ""),
];

const VORGABE: &[Col] = &[
    ("Einleitung", Ty::Text, ""),
    ("Schluss", Ty::Text, ""),
    ("Mail_Betreff", Ty::Str(255), ""),
    ("Mail_Text", Ty::Text, ""),
];

const RESERVIERUNG: &[Col] = &[
    ("KundenAB_ID", Ty::Int, "NOT NULL"),
    ("BauteilVariante_ID", Ty::Int, "NOT NULL"),
    // pieces claimed
    ("Menge", Ty::Qty, "NOT NULL"),
    // position | stueckliste
    ("Quelle", Ty::Str(12), "NOT NULL"),
    // aktiv | aufgeloest
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'aktiv'"),
    // when the claim was made: withdrawals for the AB's project count from here
    ("Erstellt_Am", Ty::Ts, ""),
    ("Aufgeloest_Am", Ty::Ts, ""),
    // berechnet | storniert | manuell
    ("Grund", Ty::Str(20), ""),
];

const RESERVIERUNG_CHECKS: &[&str] = &[
    "CHECK (Status IN ('aktiv', 'aufgeloest'))",
    "CHECK (Quelle IN ('position', 'stueckliste'))",
    "CHECK (Menge > 0)",
];

const RECHNUNG: &[Col] = &[("KundenAB_ID", Ty::Int, "NOT NULL"), ("Rechnung_ID", Ty::Int, "NOT NULL")];

const MSG_AB: &str = "Auftragsbestätigung ist bestätigt und gesperrt: nur der Status (berechnet, storniert) ist änderbar – für eine geänderte Bestellung eine neue Auftragsbestätigung anlegen";
const MSG_ABPOS: &str = "Position einer bestätigten Auftragsbestätigung ist gesperrt – für Änderungen eine neue Auftragsbestätigung anlegen";
const MSG_AB_STORNO: &str = "Eine stornierte Auftragsbestätigung bleibt storniert";
const MSG_RES: &str = "Reservierungen werden nicht gelöscht; eine aufgelöste bleibt aufgelöst; Menge, Variante und Auftragsbestätigung einer Reservierung sind fest";

/// `elager_kundenab`: once confirmed only the status (never back to a draft,
/// storniert final), its day and the reason of a cancellation change; never
/// deleted; plus the rules shared with invoices.
fn kundenab_rules(b: Backend) -> Vec<Rule> {
    let changed = protected_changed(b, KUNDENAB, &["Status", "Status_Am", "Storno_Grund"]);
    let upd = format!("OLD.Status <> 'Entwurf' AND ({changed} OR NEW.Status = 'Entwurf')");
    let mut v = vec![
        Rule::new("UPDATE", upd, MSG_AB),
        Rule::new("UPDATE", "OLD.Status = 'storniert' AND NEW.Status <> 'storniert'", MSG_AB_STORNO),
        Rule::new("DELETE", "OLD.Status <> 'Entwurf'", MSG_AB),
    ];
    v.extend(header_rules(TABLE, POS, "KundenAB_ID", MSG_AB));
    v
}

/// A reservation only goes from aktiv to aufgeloest; what it claims never changes.
fn reservierung_rules(b: Backend) -> Vec<Rule> {
    let changed = protected_changed(b, RESERVIERUNG, &["Status", "Aufgeloest_Am", "Grund"]);
    vec![
        Rule::new("UPDATE", format!("{changed} OR (OLD.Status = 'aufgeloest' AND NEW.Status <> 'aufgeloest')"), MSG_RES),
        Rule::new("INSERT", "NEW.Status <> 'aktiv'", MSG_RES),
        // the history of claims stays (a draft never holds any)
        Rule::new("DELETE", "1 = 1", MSG_RES),
    ]
}

/// Stamp/audit triggers of the v50 tables (dropped first: idempotent).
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

/// Removes the stamp/audit triggers of the v50 tables (uninstall). On
/// PostgreSQL they go with the functions of the sales tables (CASCADE).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    let sfx: &[&str] = match b {
        Backend::Sqlite => &["ai", "au", "ad"],
        Backend::Postgres => return Vec::new(),
        Backend::MySql => &["bi", "bu", "ai", "au", "ad"],
    };
    TABLES.iter().flat_map(|t| sfx.iter().map(move |s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect()
}

/// All statements of v50 (each idempotent; needs the sales tables and their
/// PostgreSQL functions, i.e. `ddl_sales::statements` first).
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![
        create_table(b, TABLE, KUNDENAB, KUNDENAB_CHECKS),
        index(b, true, "elager_kundenab_nr_ux", TABLE, "Nummer"),
        index(b, false, "elager_kundenab_adr_ix", TABLE, "Adr_ID"),
        index(b, false, "elager_kundenab_angebot_ix", TABLE, "Angebot_ID"),
        index(b, false, "elager_kundenab_projekt_ix", TABLE, "Projekt_ID"),
        create_table(b, POS, KUNDENABPOS, &[]),
        index(b, false, "elager_kundenabpos_ix", POS, "KundenAB_ID"),
        create_table(b, LOG, VERSAND, &[]),
        index(b, false, "elager_kundenab_versand_ix", LOG, "KundenAB_ID"),
        create_table(b, SETTINGS, VORGABE, &[]),
        create_table(b, RESERVATIONS, RESERVIERUNG, RESERVIERUNG_CHECKS),
        index(b, false, "elager_kundenab_res_ix", RESERVATIONS, "KundenAB_ID"),
        index(b, false, "elager_kundenab_res_var_ix", RESERVATIONS, "BauteilVariante_ID"),
        create_table(b, INVOICES, RECHNUNG, &[]),
        index(b, true, "elager_kundenab_rechnung_ux", INVOICES, "Rechnung_ID"),
        index(b, false, "elager_kundenab_rechnung_ix", INVOICES, "KundenAB_ID"),
    ];
    v.extend(stamp_triggers(b));
    v.extend(lock_triggers(b, TABLE, &kundenab_rules(b)));
    v.extend(lock_triggers(b, POS, &line_rules(POS, TABLE, "KundenAB_ID", MSG_ABPOS)));
    v.extend(lock_triggers(b, LOG, &versand_rules(b, VERSAND)));
    v.extend(lock_triggers(b, RESERVATIONS, &reservierung_rules(b)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_name_all_tables() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for t in TABLES {
                assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {t} (")), "{t} on {b:?}");
            }
            assert!(s.contains("elager_kundenab_lock_bu"), "lock trigger on {b:?}");
            assert!(s.contains("elager_kundenab_reservierung_lock_bu"), "reservation lock on {b:?}");
        }
    }
}
