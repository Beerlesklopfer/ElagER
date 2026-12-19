// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the bank reconciliation (extension v41, phase J4 of
//! `docs/BUCHHALTUNG.md`, domain: `domain::bank`).
//!
//! * `elager_kontoauszug` – one imported statement file (CAMT.053, CAMT.052,
//!   MT940 or a PayPal activity CSV) as BLOB with its SHA-256, the payment
//!   account it belongs to (`Konto` bank | kasse | paypal, `Bankkonto_ID` of
//!   the own bank account), what the file says about itself (IBAN, statement
//!   number, period, opening and closing balance) and how many lines it held
//!   and how many were new. A file is imported once (unique SHA-256) and never
//!   changed or deleted (GoBD).
//! * `elager_bankumsatz` – one line of a statement: booking and value date,
//!   signed amount, counterparty (name, IBAN, BIC), purpose, the bank's
//!   reference and the end-to-end id, the file format and the payment account.
//!   `Dedupe_Key` (SHA-256, unique) keeps a line that comes again – the same
//!   file once more or an overlapping statement – from being stored twice. Its
//!   state: `offen` → `zugeordnet` (with the head booking `Buchung_ID` and the
//!   invoice, incoming document or template it was booked with) or
//!   `ignoriert` (with a reason); unlinking sets it back to `offen`. The data
//!   of the bank never changes; only the state columns do.
//!
//! * `elager_bankumsatz_teil` – the bookings a line was settled with: one
//!   row per part (a collective payment over several invoices or incoming
//!   documents, a remainder booked with a template), with its amount and the
//!   booking. Unlinking marks every part of the line as undone
//!   (`Geloest_Am`) after reversing its booking; nothing is deleted. A part
//!   with `Fremdbuchung = 1` only links a booking written from the other side
//!   of a transfer between own accounts: undoing it reverses nothing.
//! * The booking case `saldenvortrag` (SKR03/SKR04 9000) for the opening
//!   booking of a payment account is added to charts seeded before (once).
//!
//! Lock triggers (also against direct SQL): no UPDATE of a statement, no
//! DELETE of either table, no INSERT on an existing ID, file or line key; a
//! new line is `offen`; `zugeordnet` only with an existing booking. PostgreSQL:
//! `TRUNCATE` refused. Both tables follow EleLa's conventions and get the
//! stamp/audit triggers of the sales tables; they stay on `db uninstall`
//! (also `--purge`): statements are kept for the retention periods.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers, CHECK};
use super::ddl_sales::{create_table, index, lock_triggers, protected_changed, Col, Rule, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

/// An imported statement file.
pub const STATEMENTS: &str = "elager_kontoauszug";
/// A line of a statement.
pub const LINES: &str = "elager_bankumsatz";

/// A part of a line's settlement (one booking).
pub const PARTS: &str = "elager_bankumsatz_teil";

/// The tables with stamp/audit and lock triggers.
pub const BANK_TABLES: &[&str] = &[STATEMENTS, LINES, PARTS];

/// Values of `elager_bankumsatz_teil.Art`.
pub const PART_KINDS: &[&str] = &["rechnung", "eingangsbeleg", "vorlage"];

/// Marker of the booking case added in v41 and the case.
pub const CASES_V41: &str = "konto_cases_v41";
pub const NEW_CASES_V41: &[&str] = &["saldenvortrag"];

/// Values of `Format`.
pub const FORMATS: &[&str] = &["camt053", "camt052", "mt940", "paypal"];
/// Values of `Konto` (the payment accounts of the journal).
pub const ACCOUNTS: &[&str] = &["bank", "kasse", "paypal"];
/// Values of `elager_bankumsatz.Status`.
pub const STATES: &[&str] = &["offen", "zugeordnet", "ignoriert"];

pub(super) const KONTOAUSZUG: &[Col] = &[
    // camt053 | camt052 | mt940 | paypal
    ("Format", Ty::Str(10), "NOT NULL"),
    // the payment account the user chose: bank | kasse | paypal, and the own bank account
    ("Konto", Ty::Str(10), "NOT NULL"),
    ("Bankkonto_ID", Ty::Int, ""),
    // the file as received, fixed
    ("Datei", Ty::Blob, "NOT NULL"),
    ("Datei_Name", Ty::Str(250), ""),
    ("Datei_SHA256", Ty::Str(64), "NOT NULL"),
    // what the file says about itself
    ("Auszug_IBAN", Ty::Str(34), ""),
    ("Auszug_Nr", Ty::Str(35), ""),
    ("Von", Ty::Date, ""),
    ("Bis", Ty::Date, ""),
    ("Waehrung", Ty::Str(3), ""),
    ("Anfangssaldo", Ty::Money, ""),
    ("Endsaldo", Ty::Money, ""),
    ("Endsaldo_Datum", Ty::Date, ""),
    // lines in the file and lines stored (the rest were known already)
    ("Zeilen", Ty::Int, ""),
    ("Neu", Ty::Int, ""),
    ("Hinweise", Ty::Text, ""),
    ("Importiert_Von", Ty::Str(100), ""),
    ("Importiert_Am", Ty::Ts, ""),
];

pub(super) const BANKUMSATZ: &[Col] = &[
    ("Auszug_ID", Ty::Int, "NOT NULL"),
    ("Konto", Ty::Str(10), "NOT NULL"),
    ("Bankkonto_ID", Ty::Int, ""),
    ("Format", Ty::Str(10), "NOT NULL"),
    ("Buchungstag", Ty::Date, "NOT NULL"),
    ("Valuta", Ty::Date, ""),
    // signed: > 0 money in, < 0 money out
    ("Betrag", Ty::Money, "NOT NULL"),
    ("Waehrung", Ty::Str(3), "NOT NULL DEFAULT 'EUR'"),
    ("Gegen_Name", Ty::Str(140), ""),
    ("Gegen_IBAN", Ty::Str(34), ""),
    ("Gegen_BIC", Ty::Str(11), ""),
    ("Verwendungszweck", Ty::Text, ""),
    // the bank's text of the transaction (Gutschrift, SEPA-Lastschrift, PayPal type …)
    ("Buchungstext", Ty::Str(100), ""),
    // the bank's reference (CAMT AcctSvcrRef, MT940 bank reference, PayPal transaction code)
    ("Referenz", Ty::Str(100), ""),
    ("End_To_End_ID", Ty::Str(100), ""),
    // PayPal: the balance after this line
    ("Saldo_Nach", Ty::Money, ""),
    // SHA-256 of the account and the reference (or of date, amount, IBAN, purpose and sequence)
    ("Dedupe_Key", Ty::Str(64), "NOT NULL"),
    // offen | zugeordnet | ignoriert
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'offen'"),
    // the head booking a confirmation wrote and what it was booked with
    ("Buchung_ID", Ty::Int, ""),
    ("Rechnung_ID", Ty::Int, ""),
    ("Eingangsbeleg_ID", Ty::Int, ""),
    ("Vorlage", Ty::Str(20), ""),
    ("Grund", Ty::Str(250), ""),
    ("Erledigt_Am", Ty::Ts, ""),
    ("Erledigt_Von", Ty::Str(100), ""),
];

pub(super) const TEIL: &[Col] = &[
    ("Umsatz_ID", Ty::Int, "NOT NULL"),
    // order within the line
    ("Nr", Ty::Int, "NOT NULL"),
    // rechnung | eingangsbeleg | vorlage
    ("Art", Ty::Str(15), "NOT NULL"),
    // the head booking of this part (payment, refund or template booking)
    ("Buchung_ID", Ty::Int, "NOT NULL"),
    ("Rechnung_ID", Ty::Int, ""),
    ("Eingangsbeleg_ID", Ty::Int, ""),
    ("Vorlage", Ty::Str(20), ""),
    // the part of the line's amount (without sign)
    ("Betrag", Ty::Money, "NOT NULL"),
    // 1: the booking was written elsewhere (a transfer between two own
    // accounts booked from the other side); undoing only releases the link
    ("Fremdbuchung", Ty::Int, "NOT NULL DEFAULT 0"),
    ("Erfasst_Am", Ty::Ts, ""),
    ("Erfasst_Von", Ty::Str(100), ""),
    // set once when the part was undone (its booking reversed)
    ("Geloest_Am", Ty::Ts, ""),
    ("Geloest_Von", Ty::Str(100), ""),
];

/// The columns set once when a part is undone.
const TEIL_DONE: &[Col] = &[("Geloest_Am", Ty::Ts, ""), ("Geloest_Von", Ty::Str(100), "")];

/// The state columns of a line (everything else is the bank's and fixed).
const LINE_FREE: &[&str] = &["Status", "Buchung_ID", "Rechnung_ID", "Eingangsbeleg_ID", "Vorlage", "Grund", "Erledigt_Am", "Erledigt_Von"];

fn list(v: &[&str]) -> String {
    v.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ")
}

fn statement_checks(b: Backend) -> Vec<String> {
    let mut v = vec![format!("CHECK (Format IN ({}))", list(FORMATS)), format!("CHECK (Konto IN ({}))", list(ACCOUNTS))];
    if b == Backend::Sqlite {
        for c in ["Von", "Bis", "Endsaldo_Datum"] {
            v.push(format!("CHECK ({c} IS NULL OR {c} = date({c}))"));
        }
    }
    v
}

fn line_checks(b: Backend) -> Vec<String> {
    let mut v = vec![
        format!("CHECK (Format IN ({}))", list(FORMATS)),
        format!("CHECK (Konto IN ({}))", list(ACCOUNTS)),
        format!("CHECK (Status IN ({}))", list(STATES)),
        "CHECK (Betrag <> 0)".to_string(),
        "CHECK (Status <> 'zugeordnet' OR Buchung_ID IS NOT NULL)".to_string(),
        "CHECK (Status <> 'ignoriert' OR Grund IS NOT NULL)".to_string(),
    ];
    if b == Backend::Sqlite {
        v.push("CHECK (Buchungstag = date(Buchungstag))".into());
        v.push("CHECK (Valuta IS NULL OR Valuta = date(Valuta))".into());
    }
    v
}

const MSG_KA: &str = "Kontoauszüge sind unveränderbar und werden nicht gelöscht (GoBD)";
const MSG_KA_NEW: &str = "Kontoauszug mit dieser ID oder Datei ist schon importiert";
const MSG_BU: &str = "Umsätze eines Kontoauszugs sind unveränderbar (GoBD): nur Zuordnung und Status sind änderbar";
const MSG_BU_DEL: &str = "Umsätze eines Kontoauszugs werden nicht gelöscht (GoBD): ignorieren statt löschen";
const MSG_BU_NEW: &str = "Ein neuer Umsatz beginnt offen; ID oder Umsatz (Dedupe-Schlüssel) schon vorhanden";
const MSG_BU_LINK: &str = "Ein Umsatz wird nur mit einer vorhandenen Buchung zugeordnet";
const MSG_TEIL: &str = "Teile eines zugeordneten Umsatzes sind unveränderbar und werden nicht gelöscht (GoBD): nur einmal als gelöst markieren";
const MSG_TEIL_NEW: &str = "Ein neuer Teil braucht eine vorhandene Buchung und ist nicht gelöst";

fn part_checks() -> Vec<String> {
    vec![format!("CHECK (Art IN ({}))", list(PART_KINDS)), "CHECK (Betrag > 0)".to_string(), "CHECK (Fremdbuchung IN (0, 1))".to_string()]
}

fn part_rules(b: Backend) -> Vec<Rule> {
    vec![
        Rule::new(
            "INSERT",
            format!("NEW.Geloest_Am IS NOT NULL OR EXISTS (SELECT 1 FROM {PARTS} o WHERE o.ID = NEW.ID) OR NOT EXISTS (SELECT 1 FROM elager_buchung x WHERE x.ID = NEW.Buchung_ID)"),
            MSG_TEIL_NEW,
        ),
        Rule::new("UPDATE", protected_changed(b, TEIL, &["Geloest_Am", "Geloest_Von"]), MSG_TEIL),
        // once undone, the stamp of undoing is fixed (the stamp triggers may still touch the row)
        Rule::new("UPDATE", format!("OLD.Geloest_Am IS NOT NULL AND {}", protected_changed(b, TEIL_DONE, &[])), MSG_TEIL),
        Rule::new("DELETE", "1 = 1", MSG_TEIL),
    ]
}

fn statement_rules(b: Backend) -> Vec<Rule> {
    vec![
        Rule::new("UPDATE", protected_changed(b, KONTOAUSZUG, &[]), MSG_KA),
        Rule::new("DELETE", "1 = 1", MSG_KA),
        Rule::new("INSERT", format!("EXISTS (SELECT 1 FROM {STATEMENTS} o WHERE o.ID = NEW.ID OR o.Datei_SHA256 = NEW.Datei_SHA256)"), MSG_KA_NEW),
    ]
}

fn line_rules(b: Backend) -> Vec<Rule> {
    vec![
        Rule::new("INSERT", format!("NEW.Status <> 'offen' OR EXISTS (SELECT 1 FROM {LINES} o WHERE o.ID = NEW.ID OR o.Dedupe_Key = NEW.Dedupe_Key)"), MSG_BU_NEW),
        Rule::new("UPDATE", protected_changed(b, BANKUMSATZ, LINE_FREE), MSG_BU),
        Rule::new(
            "UPDATE",
            "NEW.Status = 'zugeordnet' AND NOT EXISTS (SELECT 1 FROM elager_buchung x WHERE x.ID = NEW.Buchung_ID)",
            MSG_BU_LINK,
        ),
        Rule::new("DELETE", "1 = 1", MSG_BU_DEL),
    ]
}

/// PostgreSQL: `TRUNCATE` bypasses the row triggers.
fn pg_truncate_guard() -> Vec<String> {
    let mut v = vec![format!(
        "CREATE OR REPLACE FUNCTION elager_bank_no_truncate() RETURNS trigger LANGUAGE plpgsql AS $f$\n\
         BEGIN\n  RAISE EXCEPTION '{MSG_KA}' USING ERRCODE = 'check_violation';\nEND\n$f$"
    )];
    for t in BANK_TABLES {
        v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_no_truncate ON {t}"));
        v.push(format!("CREATE TRIGGER elager_{t}_no_truncate BEFORE TRUNCATE ON {t} FOR EACH STATEMENT EXECUTE FUNCTION elager_bank_no_truncate()"));
    }
    v
}

fn stamp_triggers(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for t in BANK_TABLES {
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

/// Removes the stamp/audit triggers of the bank tables (uninstall); the tables
/// and their lock triggers stay.
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => BANK_TABLES.iter().flat_map(|t| ["ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => BANK_TABLES.iter().flat_map(|t| ["bi", "bu", "ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
    }
}

/// All statements of v41 (each idempotent; needs the sales tables, their
/// PostgreSQL functions and the journal first).
pub fn statements(b: Backend) -> Vec<String> {
    let sc = statement_checks(b);
    let lc = line_checks(b);
    let mut v = vec![
        create_table(b, STATEMENTS, KONTOAUSZUG, &sc.iter().map(String::as_str).collect::<Vec<_>>()),
        index(b, true, "elager_kontoauszug_sha_ux", STATEMENTS, "Datei_SHA256"),
        create_table(b, LINES, BANKUMSATZ, &lc.iter().map(String::as_str).collect::<Vec<_>>()),
        index(b, true, "elager_bankumsatz_key_ux", LINES, "Dedupe_Key"),
        index(b, false, "elager_bankumsatz_auszug_ix", LINES, "Auszug_ID"),
        index(b, false, "elager_bankumsatz_status_ix", LINES, "Status"),
        index(b, false, "elager_bankumsatz_buchung_ix", LINES, "Buchung_ID"),
        create_table(b, PARTS, TEIL, &part_checks().iter().map(String::as_str).collect::<Vec<_>>()),
        index(b, false, "elager_bankumsatz_teil_umsatz_ix", PARTS, "Umsatz_ID"),
        index(b, false, "elager_bankumsatz_teil_buchung_ix", PARTS, "Buchung_ID"),
    ];
    if b == Backend::MySql {
        // MariaDB/MySQL create indexes as TRY steps: without the unique index a
        // file or a line could come twice – the version is not raised then
        for (t, i) in [(STATEMENTS, "elager_kontoauszug_sha_ux"), (LINES, "elager_bankumsatz_key_ux")] {
            v.push(format!("{CHECK}Eindeutiger Index {i} fehlt nach dem Upgrade (CREATE INDEX fehlgeschlagen?), Version nicht erhöht\nSELECT 1 FROM {t} FORCE INDEX ({i}) WHERE 1 = 0"));
        }
    }
    v.extend(stamp_triggers(b));
    v.extend(lock_triggers(b, STATEMENTS, &statement_rules(b)));
    v.extend(lock_triggers(b, LINES, &line_rules(b)));
    v.extend(lock_triggers(b, PARTS, &part_rules(b)));
    v.extend(super::ddl_journal::add_cases(b, CASES_V41, NEW_CASES_V41, "Buchungsfall v41 (Saldenvortrag) ergänzt"));
    if b == Backend::Postgres {
        v.extend(pg_truncate_guard());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_name_both_tables() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for t in BANK_TABLES {
                assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {t} (")), "{t} on {b:?}");
                assert!(s.contains(&format!("{t}_lock_bd")), "{t} on {b:?}");
            }
            assert!(s.contains("elager_bankumsatz_key_ux") && s.contains("elager_kontoauszug_sha_ux"), "{b:?}");
            assert_eq!(s.contains("BEFORE TRUNCATE ON elager_bankumsatz"), b == Backend::Postgres, "{b:?}");
        }
    }
}
