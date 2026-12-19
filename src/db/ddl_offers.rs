// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the offers (extension v31, `domain::offer`, see `docs/ANGEBOT-RECHNUNG.md`).
//!
//! An offer is a row of EleLa's `kosten` with its lines in `kostenpos`, so
//! EleLa keeps showing it. EleLa's tables are never altered: everything EleLa
//! does not know lives in extension tables keyed to the EleLa rows.
//!
//! * `elager_angebot` – one row per `kosten` row written by ElagER
//!   (`Kosten_ID`, unique): status (Entwurf | offen | angenommen | abgelehnt;
//!   "abgelaufen" is derived from `Gueltig_Bis`), number `AN<Jahr>-<NNNN>`
//!   from `elager_nummernkreis` (kind `Angebot`, assigned when the offer is
//!   finalized), version (`Fassung`, `Stamm_Nummer`, `Vorgaenger_ID` =
//!   `kosten.ID` of the previous version; version n > 1 is numbered
//!   `<Stamm_Nummer>-<n>`), date and validity, customer snapshot, texts
//!   before/after the lines, totals, stored PDF with its SHA-256
//! * `elager_angebotpos` – the lines (`Angebot_ID` = `elager_angebot.ID`,
//!   `Kostenpos_ID` = `kostenpos.ID`): name, description, quantity, UN/ECE unit,
//!   unit price, VAT category, level and rate, net amount (decimals; EleLa's
//!   `kostenpos` gets the same values as DOUBLE for display)
//! * `elager_angebot_versand` – send log (append-only, like
//!   `elager_rechnung_versand`)
//! * `elager_angebot_vorgabe` – defaults of new offers (Einstellungen →
//!   Betrieb): validity in days, intro and closing text, e-mail template. One
//!   row; not versioned (nothing of it is a snapshot of an issued document).
//!
//! Lock triggers: once an offer is no draft, only `Status` (offen ↔
//! angenommen | abgelehnt, never back to Entwurf) and `Status_Am` change; it is
//! never deleted; its lines are locked. A changed offer is a new version (a new
//! draft), the old one stays as it was.
//!
//! All four tables follow EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum)
//! and get the stamp/audit triggers of the sales tables. On `db uninstall` the
//! stamp/audit triggers go; tables and lock triggers stay (user data).
//!
//! The whole step is [`statements`]: `ddl::upgrade_statements` adds it as one
//! block, so renumbering the version only touches `ddl::DDL_VERSION`.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers};
use super::ddl_sales::{
    create_table, differs, header_rules, index, line_rules, lock_triggers, protected_changed, versand_rules, Col, Rule, Ty, PG_AUDIT_FN, PG_STAMP_FN,
};
use super::Backend;

/// The offer tables (stamp/audit triggers, removed again by uninstall).
pub const OFFER_TABLES: &[&str] = &["elager_angebot", "elager_angebotpos", "elager_angebot_versand", "elager_angebot_vorgabe"];

const ANGEBOT: &[Col] = &[
    // EleLa's kosten.ID (no foreign key)
    ("Kosten_ID", Ty::Int, "NOT NULL"),
    // the title: kept with every change of a draft (beside kosten.Bezeichnung) and
    // fixed when finalized; finalized offers show this one, drafts EleLa's
    ("Bezeichnung", Ty::Str(100), ""),
    // Entwurf | offen | angenommen | abgelehnt
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'Entwurf'"),
    // AN2026-0001, version n > 1: AN2026-0001-n; NULL while a draft of version 1
    ("Nummer", Ty::Str(40), ""),
    ("Stamm_Nummer", Ty::Str(30), ""),
    ("Fassung", Ty::Int, "NOT NULL DEFAULT 1"),
    // kosten.ID of the previous version
    ("Vorgaenger_ID", Ty::Int, ""),
    // offer date (set when finalized) and valid until
    ("Datum", Ty::Date, ""),
    ("Gueltig_Bis", Ty::Date, ""),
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
    // text before and after the lines (empty: the defaults)
    ("Einleitung", Ty::Text, ""),
    ("Schluss", Ty::Text, ""),
    ("Kleinunternehmer", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Firma_ID", Ty::Int, ""),
    ("Summe_Netto", Ty::Money, ""),
    ("Summe_USt", Ty::Money, ""),
    ("Summe_Brutto", Ty::Money, ""),
    ("Datei", Ty::Str(500), ""),
    ("Sha256", Ty::Str(64), ""),
    ("Erstellt_Von", Ty::Str(100), ""),
    ("Abgeschlossen_Von", Ty::Str(100), ""),
    ("Abgeschlossen_Am", Ty::Ts, ""),
    // day of the last status change after finalizing (accepted, rejected)
    ("Status_Am", Ty::Date, ""),
];

const ANGEBOT_CHECKS: &[&str] = &[
    "CHECK (Status IN ('Entwurf', 'offen', 'angenommen', 'abgelehnt'))",
    // a finalized offer has its number and stored PDF
    "CHECK (Status = 'Entwurf' OR (Nummer IS NOT NULL AND Datei IS NOT NULL AND Sha256 IS NOT NULL))",
    "CHECK (Fassung >= 1)",
];

const ANGEBOTPOS: &[Col] = &[
    ("Angebot_ID", Ty::Int, "NOT NULL"),
    // EleLa's kostenpos.ID (no foreign key)
    ("Kostenpos_ID", Ty::Int, ""),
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
];

const VERSAND: &[Col] = &[
    ("Angebot_ID", Ty::Int, "NOT NULL"),
    ("Zeit", Ty::Ts, "NOT NULL"),
    ("An", Ty::Str(500), "NOT NULL"),
    ("Bcc", Ty::Str(250), ""),
    ("Absender", Ty::Str(250), ""),
    ("Betreff", Ty::Str(255), ""),
    ("Message_ID", Ty::Str(255), ""),
    ("Benutzer", Ty::Str(100), ""),
    ("Ok", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Fehler", Ty::Text, ""),
];

const VORGABE: &[Col] = &[
    // validity of a new offer in days (NULL: the code's default)
    ("Gueltig_Tage", Ty::Int, ""),
    ("Einleitung", Ty::Text, ""),
    ("Schluss", Ty::Text, ""),
    ("Mail_Betreff", Ty::Str(255), ""),
    ("Mail_Text", Ty::Text, ""),
];

const VORGABE_CHECKS: &[&str] = &["CHECK (Gueltig_Tage IS NULL OR Gueltig_Tage BETWEEN 1 AND 3650)"];

const MSG_AN: &str = "Angebot ist abgeschlossen und gesperrt: nur der Status (offen, angenommen, abgelehnt) ist änderbar – für Änderungen eine neue Fassung anlegen";
const MSG_ANPOS: &str = "Position eines abgeschlossenen Angebots ist gesperrt – für Änderungen eine neue Fassung anlegen";

/// `elager_angebot`: once finalized only the status changes (never back to a
/// draft) and nothing is deleted; plus the rules shared with invoices (a new
/// offer is a draft, a draft with lines is not deleted, no row takes the ID or
/// number of a finalized one).
fn angebot_rules(b: Backend) -> Vec<Rule> {
    let changed = protected_changed(b, ANGEBOT, &["Status", "Status_Am"]);
    let upd = format!("OLD.Status <> 'Entwurf' AND ({changed} OR NEW.Status = 'Entwurf')");
    let mut v = vec![Rule::new("UPDATE", upd, MSG_AN), Rule::new("DELETE", "OLD.Status <> 'Entwurf'", MSG_AN)];
    v.extend(header_rules("elager_angebot", "elager_angebotpos", "Angebot_ID", MSG_AN));
    // the link to EleLa's row never moves once finalized
    v.push(Rule::new("UPDATE", format!("OLD.Status <> 'Entwurf' AND {}", differs(b, "Kosten_ID")), MSG_AN));
    v
}

/// Stamp/audit triggers of the offer tables (dropped first: idempotent). The
/// PostgreSQL functions are the ones of the sales tables.
fn stamp_triggers(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for t in OFFER_TABLES {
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

/// Removes the stamp/audit triggers of the offer tables (uninstall). On
/// PostgreSQL they go with the functions of the sales tables (CASCADE).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => OFFER_TABLES.iter().flat_map(|t| ["ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => OFFER_TABLES
            .iter()
            .flat_map(|t| ["bi", "bu", "ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}")))
            .collect(),
    }
}

/// All statements of the offer step (each idempotent; needs the sales tables
/// and their PostgreSQL functions, i.e. `ddl_sales::statements` first).
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![
        create_table(b, "elager_angebot", ANGEBOT, ANGEBOT_CHECKS),
        index(b, true, "elager_angebot_kosten_ux", "elager_angebot", "Kosten_ID"),
        index(b, true, "elager_angebot_nr_ux", "elager_angebot", "Nummer"),
        index(b, true, "elager_angebot_fassung_ux", "elager_angebot", "Stamm_Nummer, Fassung"),
        index(b, false, "elager_angebot_adr_ix", "elager_angebot", "Adr_ID"),
        create_table(b, "elager_angebotpos", ANGEBOTPOS, &[]),
        index(b, false, "elager_angebotpos_ix", "elager_angebotpos", "Angebot_ID"),
        create_table(b, "elager_angebot_versand", VERSAND, &[]),
        index(b, false, "elager_angebot_versand_ix", "elager_angebot_versand", "Angebot_ID"),
        create_table(b, "elager_angebot_vorgabe", VORGABE, VORGABE_CHECKS),
    ];
    v.extend(stamp_triggers(b));
    v.extend(lock_triggers(b, "elager_angebot", &angebot_rules(b)));
    v.extend(lock_triggers(b, "elager_angebotpos", &line_rules("elager_angebotpos", "elager_angebot", "Angebot_ID", MSG_ANPOS)));
    v.extend(lock_triggers(b, "elager_angebot_versand", &versand_rules(b, VERSAND)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_name_all_tables() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for t in OFFER_TABLES {
                assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {t} (")), "{t} on {b:?}");
            }
            assert!(s.contains("elager_angebot_lock_bu"), "lock trigger on {b:?}");
        }
    }
}
