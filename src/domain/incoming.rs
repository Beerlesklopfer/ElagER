// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Incoming documents – the expenses (phase J2 of `docs/BUCHHALTUNG.md`).
//! Tables and lock triggers: `db::ddl_incoming`; the bookings go into the
//! journal of J1 (`domain::journal`, column `Eingangsbeleg_ID`).
//!
//! * Capture: by hand (fields, optionally a file) or from a file (PDF,
//!   ZUGFeRD PDF, XRechnung CII/UBL XML, picture) with the fields prefilled
//!   from the e-invoice (`domain::einvoice_read`): supplier by VAT id, IBAN
//!   or name, invoice number, dates, amounts per rate, purchase order. The
//!   IMAP poll (`crate::incomingmail`) captures every PDF/XML attachment the
//!   same way (`Quelle` imap). Every document gets its number `EB<Jahr>-NNNN`
//!   (gap-free) on capture and starts as `neu`: nothing is booked.
//! * Creditor numbers: the first document of a supplier gives the address
//!   its number 70000–99999 (`elager_kreditor`), never changed.
//! * Release (`freigeben`, explicit): books the gross amount (small business,
//!   § 19 UStG: no input tax) – expense (booking case of the document) to
//!   payables (`verbindlichkeiten`, the supplier as personal account
//!   `Adr_ID`), or, when already paid, expense to bank, cash or PayPal dated
//!   the payment. Regular taxation is refused (input tax per rate is only
//!   prepared in the account mapping). From then on the document is locked.
//! * Payment of an open document: payables to bank, cash or PayPal (partial
//!   payments allowed; more than is open only when asked for explicitly –
//!   an over-payment leaves a credit with the supplier), optional fee
//!   (`nebenkosten_geldverkehr`), optional booking text. A payment may be
//!   dated before the document (prepayment, Vorkasse). A payment is reversed
//!   as a whole (`Zahlungsstorno`). What a document shows of its payments is
//!   derived from the bookings, never stored: `zahlstatus`, the last payment.
//! * Credit note of a supplier (`Belegtyp` 381, open point 11): its release
//!   books payables to expense (`Belegart` `Gutschrift`), or – already
//!   refunded – bank, cash or PayPal to expense; optionally with a reference
//!   (`Bezug_ID`, v39) to the original document of the same supplier. Not
//!   for documents paid privately or contributions (refused: whether a credit
//!   goes to private deposits is not decided).
//! * Refund received ([`record_refund`]): bank, cash or PayPal to payables
//!   on a document with a credit (negative balance: a credit note or an
//!   over-payment), at most the credit; reversed like a payment.
//! * Cancellation (`storniert`): every booking of the document not reversed
//!   yet is mirrored (release as `Storno`, payments as `Zahlungsstorno`): the
//!   document was captured wrongly. A refund or credit note of the supplier
//!   is no cancellation.
//! * Open payables: the balance of each released document on its payables
//!   account (credit +, debit −; negative: a credit with the supplier).

use super::einvoice_read::{self, Read};
use super::invoice::{dcol, dec, date, dval, insert, lock_suffix, opt_int, opt_text, text};
use super::journal::{self, Accounts, Booking, Post, BANK, BANK_FEES, CASH, PAYPAL};
use super::sales::{self, DocKind};
use super::sales_company;
use super::we_re;
use super::{conflict, invalid, not_found, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::schema::ColKind;
use crate::db::{Backend, Db, Row, RowExt, Tx, Value};
use anyhow::{anyhow, Result};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::{Map, Value as J};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

pub const TABLE: &str = "elager_eingangsbeleg";
pub const CREDITORS: &str = "elager_kreditor";

/// `Status` of a document.
pub const NEW: &str = "neu";
pub const RELEASED: &str = "freigegeben";
pub const DISCARDED: &str = "verworfen";
pub const CANCELLED: &str = "storniert";

/// `Quelle` of a document.
pub const SOURCE_MANUAL: &str = "manuell";
pub const SOURCE_IMAP: &str = "imap";

/// `Belegtyp` (UNTDID 1001) of a credit note (booked payables to expense, v39).
pub const CREDIT_NOTE: &str = "381";
/// `Belegtyp` of an invoice.
pub const INVOICE_TYPE: &str = "380";

/// The column `Bezug_ID` (the original document of a credit note) exists (v39).
pub(crate) fn has_reference(schema: &crate::db::Schema) -> bool {
    schema.has_col(TABLE, "Bezug_ID")
}

/// The columns `Lieferant_Auftrag` (the supplier's order number) and
/// `Schlussrechnung` (v43) exist.
pub(crate) fn has_order_ref(schema: &crate::db::Schema) -> bool {
    schema.has_col(TABLE, "Lieferant_Auftrag") && schema.has_col(TABLE, "Schlussrechnung")
}

/// E-invoice formats: their type code is fixed (it comes from the file).
pub(crate) const EINVOICE_FORMATS: &[&str] = &["zugferd", "xrechnung_cii", "xrechnung_ubl"];

/// `Zuordnung` of the supplier: found by VAT id, IBAN or name (prefill), or chosen.
pub const MATCH_NAME: &str = "name";
pub const MATCH_MANUAL: &str = "manuell";

/// `zahlungsart` of a document the owner paid privately: booked expense to
/// the private deposit (`privateinlage`); stored as `Zahlung_Privat` = 1 (v37).
pub const PRIVATE: &str = "privat";
/// Booking case of the private deposit (Privateinlagen).
pub const PRIVATE_DEPOSIT: &str = "privateinlage";

/// The column `Zahlung_Privat` exists (v37; a read-only server may run on an older database).
pub(crate) fn has_private(schema: &crate::db::Schema) -> bool {
    schema.has_col(TABLE, "Zahlung_Privat")
}

/// Booking case of the payables (Verbindlichkeiten aus Lieferungen und Leistungen).
pub const PAYABLES: &str = "verbindlichkeiten";

/// Largest file of a document.
pub const MAX_FILE: usize = 20 * 1024 * 1024;

/// Net limit of a low-value asset (GWG, § 6 Abs. 2 EStG) in euro.
pub const GWG_LIMIT: i64 = 800;
pub const GWG: &str = "gwg";

/// The expense cases a document may book (key, German label). A further
/// case of the account mapping whose key starts with `aufwand_` is allowed too.
pub const EXPENSE_CASES: &[(&str, &str)] = &[
    ("wareneingang", "Wareneingang / Material"),
    ("werkzeug", "Werkzeuge und Kleingeräte"),
    (GWG, "Geringwertiges Wirtschaftsgut (bis 800 € netto)"),
    ("buerobedarf", "Bürobedarf"),
    ("porto", "Porto"),
    ("software", "Software"),
    ("fremdleistung", "Fremdleistung"),
    ("nebenkosten_geldverkehr", "Nebenkosten des Geldverkehrs (Bank- und PayPal-Gebühren)"),
];

const NEEDS_V35: &str = "Die Eingangsbelege fehlen (ElagER-Erweiterung v35): ElagER einmal mit beschreibbarer Datenbank starten";

/// The tables exist (DDL v35).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE) && journal::available(schema) && journal::has_incoming(schema)
}

fn require(schema: &crate::db::Schema) -> Result<()> {
    match available(schema) {
        true => Ok(()),
        false => Err(conflict(NEEDS_V35)),
    }
}

/// Booking case of a fixed asset (v47, `domain::fixedassets`): the release
/// books the asset account, no expense; the depreciation follows yearly.
pub const ASSET: &str = super::fixedassets::ASSET_CASE;

pub(crate) fn check_case(case: &str) -> Result<String> {
    let c = case.trim().to_lowercase();
    if EXPENSE_CASES.iter().any(|(k, _)| *k == c) || (c.starts_with("aufwand_") && c.len() > 8) || c == ASSET {
        return Ok(c);
    }
    Err(invalid(format!(
        "Buchungsfall „{case}“ ist kein Aufwand: {} (oder ein eigener Fall aufwand_… der Kontenzuordnung), für Anlagevermögen {ASSET}",
        EXPENSE_CASES.iter().map(|c| c.0).collect::<Vec<_>>().join(", ")
    )))
}

/// The German label of a document's booking case (the key itself when unknown).
pub(crate) fn case_label(case: &str) -> String {
    if case == ASSET {
        return super::fixedassets::ASSET_LABEL.to_string();
    }
    EXPENSE_CASES.iter().find(|c| c.0 == case).map(|c| c.1.to_string()).unwrap_or_else(|| case.to_string())
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// An incoming document (without the file itself).
#[derive(Debug, Clone, Serialize, Default)]
pub struct IncomingDoc {
    pub id: i64,
    pub belegnr: String,
    pub status: String,
    pub adr_id: Option<i64>,
    pub kreditor_nr: Option<i64>,
    pub lieferant_name: Option<String>,
    pub lieferant_anschrift: Option<String>,
    pub lieferant_ustidnr: Option<String>,
    pub lieferant_iban: Option<String>,
    pub fremd_belegnr: Option<String>,
    pub belegdatum: Option<NaiveDate>,
    pub eingang_am: Option<NaiveDate>,
    pub faellig: Option<NaiveDate>,
    pub waehrung: String,
    pub brutto: Option<Decimal>,
    pub netto_19: Option<Decimal>,
    pub ust_19: Option<Decimal>,
    pub netto_7: Option<Decimal>,
    pub ust_7: Option<Decimal>,
    pub netto_0: Option<Decimal>,
    pub buchungsfall: Option<String>,
    pub text: Option<String>,
    pub zahlungsart: Option<String>,
    pub bezahlt_am: Option<NaiveDate>,
    pub zahlungskonto_id: Option<i64>,
    pub bestellung_id: Option<i64>,
    pub bestellung_nr: Option<String>,
    pub projekt_id: Option<i64>,
    pub datei_name: Option<String>,
    pub datei_typ: Option<String>,
    pub datei_sha256: Option<String>,
    pub datei_groesse: Option<i64>,
    pub format: Option<String>,
    pub quelle: String,
    pub message_id: Option<String>,
    pub anhang_nr: Option<i64>,
    pub mailkonto_id: Option<i64>,
    pub postfach: Option<String>,
    pub bemerkung: Option<String>,
    /// type code of the e-invoice (380 invoice, 381 credit note, …)
    pub belegtyp: Option<String>,
    /// a credit note of the supplier (`belegtyp` 381): booked payables to expense
    pub gutschrift: bool,
    /// a credit note's original document (v39) and its number
    pub bezug_id: Option<i64>,
    pub bezug_belegnr: Option<String>,
    /// the supplier's order number (v43; `bestellen.Auftrag`, e-invoice BuyerOrderReference)
    pub lieferant_auftrag: Option<String>,
    /// released as the final invoice of its goods (v43, WE/RE)
    pub schlussrechnung: bool,
    /// how the supplier was found: ustidnr | iban | name | manuell
    pub zuordnung: Option<String>,
    pub erfasst_von: Option<String>,
    pub freigegeben_am: Option<String>,
    pub freigegeben_von: Option<String>,
    /// open payable (released, not paid at release): gross less payments
    pub saldo: Option<Decimal>,
    /// paid so far (at release or later)
    pub bezahlt: Option<Decimal>,
    /// how far a released document is paid, derived from its bookings (never
    /// stored, so a payment reversal reverts it): `offen`, `teilweise_bezahlt`,
    /// `bezahlt` (balance 0), `guthaben` (credit with the supplier); None
    /// unless released
    pub zahlstatus: Option<String>,
    /// date and account (bank, kasse, paypal, privat) of the last payment not
    /// reversed – the one at release (`zahlungsart`, `bezahlt_am`) or a later
    /// payment booking; derived, `zahlungsart` keeps meaning "paid at release"
    pub letzte_zahlung_am: Option<NaiveDate>,
    pub letzte_zahlung_konto: Option<String>,
    /// the bookings of the document (detail only)
    pub buchungen: Vec<Booking>,
    /// prepayments (Vorkasse, v49) assigned to or cleared with the document
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vorkasse: Vec<super::prepayment::Prepayment>,
    /// what to check before the release (detail only): supplier found by
    /// name only, IBAN of the invoice unknown at the supplier, credit note,
    /// own receipt
    pub warnungen: Vec<String>,
    /// `eigenbeleg` or `einlagebeleg` (v37, `domain::ownreceipt`); None: a supplier's document
    pub art: Option<String>,
    /// the lines of an own receipt or contribution (as on its PDF)
    pub positionen: Option<J>,
    /// further files (detail only; v37): the private receipts of a contribution …
    /// (without the late proofs of v53)
    pub anhaenge: Vec<Attachment>,
    /// late proofs (detail only; v53, `domain::receiptproof`): N1, N2 …, also on
    /// a released document, append-only, a wrong one marked invalid
    pub nachweise: Vec<super::receiptproof::Proof>,
}

/// A further file of a document (`elager_eingangsbeleg_anhang`, without its bytes).
#[derive(Debug, Clone, Serialize)]
pub struct Attachment {
    pub nr: i64,
    pub datei_name: Option<String>,
    pub datei_typ: Option<String>,
    pub datei_sha256: String,
    pub datei_groesse: Option<i64>,
}

/// `Art` of an own receipt (missing original) and of a contribution in kind (v37).
pub const KIND_OWN: &str = "eigenbeleg";
pub const KIND_DEPOSIT: &str = "einlagebeleg";

pub(crate) fn length_of(b: Backend, col: &str) -> String {
    match b {
        Backend::Postgres => format!("octet_length({col})"),
        _ => format!("LENGTH({col})"),
    }
}

/// The SELECT of the documents for `schema` (every column it has).
fn select_for(b: Backend, schema: &crate::db::Schema) -> String {
    select_sql_with(b, has_private(schema), has_reference(schema), has_order_ref(schema))
}

fn select_sql_with(b: Backend, v37: bool, v39: bool, v43: bool) -> String {
    let m = |c: &str| dcol(b, &format!("e.{c}"));
    let privat = if v37 { "e.Zahlung_Privat AS zahlung_privat, e.Art AS art, e.Positionen AS positionen" } else { "NULL AS zahlung_privat, NULL AS art, NULL AS positionen" };
    let privat = format!(
        "{privat}, {} AS bezug_id, {} AS lieferant_auftrag, {} AS schlussrechnung",
        if v39 { "e.Bezug_ID" } else { "NULL" },
        if v43 { "e.Lieferant_Auftrag" } else { "NULL" },
        if v43 { "e.Schlussrechnung" } else { "NULL" }
    );
    format!(
        "SELECT e.ID, e.Belegnr, e.Status, e.Adr_ID, k.Kreditor_Nr, e.Lieferant_Name, e.Lieferant_Anschrift, e.Lieferant_UStIdNr, e.Lieferant_IBAN, \
         e.Fremd_Belegnr, e.Belegdatum, e.Eingang_Am, e.Faellig, e.Waehrung, {}, {}, {}, {}, {}, {}, e.Buchungsfall, e.Text, e.Zahlungsart, {privat}, \
         e.Bezahlt_Am, e.Zahlungskonto_ID, e.Bestellung_ID, b.Nummer AS bestellung_nr, e.Projekt_ID, e.Datei_Name, e.Datei_Typ, e.Datei_SHA256, \
         {} AS datei_groesse, e.Format, e.Quelle, e.Message_ID, e.Anhang_Nr, e.Mailkonto_ID, e.Postfach, e.Bemerkung, e.Belegtyp, e.Zuordnung, \
         e.Erfasst_Von, e.Freigegeben_Am, e.Freigegeben_Von FROM {TABLE} e LEFT JOIN {CREDITORS} k ON k.Adr_ID = e.Adr_ID \
         LEFT JOIN elager_bestellung b ON b.ID = e.Bestellung_ID",
        m("Brutto"),
        m("Netto_19"),
        m("USt_19"),
        m("Netto_7"),
        m("USt_7"),
        m("Netto_0"),
        length_of(b, "e.Datei")
    )
}

fn opt(r: &Row, k: &str) -> Option<String> {
    r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn money(r: &Row, k: &str) -> Result<Option<Decimal>> {
    Ok(dec(r, k)?.map(|d| decimal::fixed(d, Scale::Money)))
}

fn doc_of(r: &Row) -> Result<IncomingDoc> {
    Ok(IncomingDoc {
        id: r.int("id").unwrap_or_default(),
        belegnr: text(r, "belegnr"),
        status: text(r, "status"),
        adr_id: r.int("adr_id"),
        kreditor_nr: r.int("kreditor_nr"),
        lieferant_name: opt(r, "lieferant_name"),
        lieferant_anschrift: opt(r, "lieferant_anschrift"),
        lieferant_ustidnr: opt(r, "lieferant_ustidnr"),
        lieferant_iban: opt(r, "lieferant_iban"),
        fremd_belegnr: opt(r, "fremd_belegnr"),
        belegdatum: date(r, "belegdatum"),
        eingang_am: date(r, "eingang_am"),
        faellig: date(r, "faellig"),
        waehrung: opt(r, "waehrung").unwrap_or_else(|| "EUR".into()),
        brutto: money(r, "brutto")?,
        netto_19: money(r, "netto_19")?,
        ust_19: money(r, "ust_19")?,
        netto_7: money(r, "netto_7")?,
        ust_7: money(r, "ust_7")?,
        netto_0: money(r, "netto_0")?,
        buchungsfall: opt(r, "buchungsfall"),
        text: opt(r, "text"),
        zahlungsart: match r.int("zahlung_privat") {
            Some(1) => Some(PRIVATE.to_string()),
            _ => opt(r, "zahlungsart"),
        },
        bezahlt_am: date(r, "bezahlt_am"),
        zahlungskonto_id: r.int("zahlungskonto_id"),
        bestellung_id: r.int("bestellung_id"),
        bestellung_nr: opt(r, "bestellung_nr"),
        projekt_id: r.int("projekt_id"),
        datei_name: opt(r, "datei_name"),
        datei_typ: opt(r, "datei_typ"),
        datei_sha256: opt(r, "datei_sha256"),
        datei_groesse: r.int("datei_groesse"),
        format: opt(r, "format"),
        quelle: opt(r, "quelle").unwrap_or_else(|| SOURCE_MANUAL.into()),
        message_id: opt(r, "message_id"),
        anhang_nr: r.int("anhang_nr"),
        mailkonto_id: r.int("mailkonto_id"),
        postfach: opt(r, "postfach"),
        bemerkung: opt(r, "bemerkung"),
        belegtyp: opt(r, "belegtyp"),
        gutschrift: opt(r, "belegtyp").as_deref() == Some(CREDIT_NOTE),
        bezug_id: r.int("bezug_id"),
        lieferant_auftrag: opt(r, "lieferant_auftrag"),
        schlussrechnung: r.int("schlussrechnung") == Some(1),
        zuordnung: opt(r, "zuordnung"),
        erfasst_von: opt(r, "erfasst_von"),
        freigegeben_am: opt(r, "freigegeben_am"),
        freigegeben_von: opt(r, "freigegeben_von"),
        art: opt(r, "art"),
        positionen: opt(r, "positionen").and_then(|p| serde_json::from_str(&p).ok()),
        ..Default::default()
    })
}

/// Bookings of document `id`, in order.
pub(crate) async fn rows_of(tx: &mut Tx, id: i64) -> Result<Vec<Booking>> {
    // every column: a reversal mirrors the movement of a WE/RE booking (v43)
    let sql = format!("{} WHERE Eingangsbeleg_ID = ? ORDER BY ID", journal::select_for(tx.backend, &tx.schema));
    tx.query(&sql, &[Value::Int(id)]).await?.iter().map(journal::booking_of).collect()
}

/// The release booking of a document: `Rechnung` (expense to payables …) or,
/// for a credit note, `Gutschrift` (payables to expense …).
pub(crate) fn is_release(b: &Booking) -> bool {
    (b.belegart == journal::KIND_INVOICE || b.belegart == journal::KIND_CREDIT) && b.storno_von_id.is_none() && b.buchungsfall != we_re::ADJUST
}

/// The payables account of a released document from its release booking:
/// the credit of an invoice's, the debit of a credit note's (None without one).
pub(crate) fn payable_account(rows: &[Booking]) -> Option<String> {
    rows.iter().find(|b| is_release(b)).map(|b| if b.belegart == journal::KIND_CREDIT { b.soll_konto.clone() } else { b.haben_konto.clone() })
}

/// The payables account of a document released unpaid (None when it was paid at release).
fn payable_of(rows: &[Booking], paid_at_release: bool) -> Option<String> {
    match paid_at_release {
        true => None,
        false => payable_account(rows),
    }
}

/// Money paid for a document on payables account `v`: payments +, refunds
/// received − (each reversal the other way).
fn paid_on(rows: &[Booking], v: &str) -> Decimal {
    rows.iter()
        .filter(|b| is_payment_head(b))
        .map(|b| match (b.soll_konto == v, b.haben_konto == v) {
            (true, false) => b.betrag,
            (false, true) => -b.betrag,
            _ => Decimal::ZERO,
        })
        .sum()
}

/// Open payable on account `v`: credit +, debit −.
pub(crate) fn balance_of(rows: &[Booking], v: &str) -> Decimal {
    balance(rows, v)
}

fn balance(rows: &[Booking], v: &str) -> Decimal {
    rows.iter()
        .map(|b| match (b.haben_konto == v, b.soll_konto == v) {
            (true, false) => b.betrag,
            (false, true) => -b.betrag,
            _ => Decimal::ZERO,
        })
        .sum()
}

/// (open, paid) of a document from its bookings.
fn amounts(d: &IncomingDoc, rows: &[Booking]) -> (Option<Decimal>, Option<Decimal>) {
    if rows.is_empty() {
        return (None, None);
    }
    let paid_at_release = d.zahlungsart.is_some();
    match payable_of(rows, paid_at_release) {
        Some(v) => {
            let saldo = balance(rows, &v);
            (Some(decimal::fixed(saldo, Scale::Money)), Some(decimal::fixed(paid_on(rows, &v), Scale::Money)))
        }
        None => {
            // paid (a credit note: refunded) at release: the release, less its reversal, is the payment
            let rel: Decimal = rows.iter().filter(|b| is_release(b)).map(|b| b.betrag).sum();
            // WE/RE adjustments (against the expense account) move no money
            let back: Decimal = rows.iter().filter(|b| b.belegart == journal::KIND_CANCEL && b.buchungsfall != we_re::ADJUST).map(|b| b.betrag).sum();
            let sign = if d.gutschrift { -Decimal::ONE } else { Decimal::ONE };
            (Some(Decimal::ZERO.round_dp(2)), Some(decimal::fixed(sign * (rel - back), Scale::Money)))
        }
    }
}

/// `zahlstatus` of a released document from its balance and what was paid.
pub const PAY_OPEN: &str = "offen";
pub const PAY_PARTLY: &str = "teilweise_bezahlt";
pub const PAY_PAID: &str = "bezahlt";
pub const PAY_CREDIT: &str = "guthaben";

fn pay_status(d: &IncomingDoc) -> Option<&'static str> {
    if d.status != RELEASED {
        return None;
    }
    let saldo = d.saldo?;
    Some(if saldo.is_zero() {
        PAY_PAID
    } else if saldo < Decimal::ZERO {
        PAY_CREDIT
    } else if d.bezahlt.is_some_and(|b| b > Decimal::ZERO) {
        PAY_PARTLY
    } else {
        PAY_OPEN
    })
}

/// The last payment of a document not reversed: (date, account). Paid at
/// release: its payment; else the newest payment booking (payables to bank,
/// cash or PayPal; refunds received do not count). The date is the day of
/// the payment – for a booking moved out of a locked month the one of its
/// "(Beleg vom …)" note, not the booking day. None for a credit note: what it
/// shows paid at release or later is a refund received, no payment.
fn last_payment(d: &IncomingDoc, rows: &[Booking]) -> Option<(NaiveDate, String)> {
    if d.gutschrift {
        return None;
    }
    let rel = rows.iter().find(|b| is_release(b))?;
    if rows.iter().any(|b| b.storno_von_id == Some(rel.id)) {
        return None;
    }
    if let Some(z) = d.zahlungsart.as_deref() {
        return Some((d.bezahlt_am.or(rel.belegdatum)?, z.to_string()));
    }
    let v = payable_account(rows)?;
    let pays = rows
        .iter()
        .filter(|b| b.belegart == journal::KIND_PAYMENT && [BANK, CASH, PAYPAL].contains(&b.buchungsfall.as_str()) && b.soll_konto == v)
        .filter(|b| !rows.iter().any(|x| x.storno_von_id == Some(b.id)))
        .filter_map(|b| b.belegdatum.map(|am| (b.text.as_deref().and_then(|t| journal::late_date(t, am)).unwrap_or(am), b.id, b.buchungsfall.clone())));
    // a prepayment cleared with the document (Vorkasse, v49): its own day and account
    let pre = rows
        .iter()
        .filter(|b| b.belegart == journal::KIND_PAYMENT && b.buchungsfall == super::prepayment::CASE && b.soll_konto == v)
        .filter(|b| !rows.iter().any(|x| x.storno_von_id == Some(b.id)))
        .filter_map(|b| d.vorkasse.iter().find(|p| p.verrechnungen.iter().any(|c| c.buchung_id == b.id)).and_then(|p| p.am.map(|am| (am, b.id, p.konto.clone()))));
    pays.chain(pre).max().map(|(am, _, k)| (am, k))
}

/// Fills what is derived from the bookings: balance, paid, payment status, last payment.
fn fill_derived(d: &mut IncomingDoc, rows: &[Booking]) {
    (d.saldo, d.bezahlt) = amounts(d, rows);
    d.zahlstatus = pay_status(d).map(str::to_string);
    (d.letzte_zahlung_am, d.letzte_zahlung_konto) = last_payment(d, rows).map(|(a, k)| (Some(a), Some(k))).unwrap_or_default();
}

/// A payment (or refund) and its reversal – also the reclassification of a
/// prepayment (Verbindlichkeiten an Geleistete Anzahlungen, v49), which pays the document.
fn is_payment_head(b: &Booking) -> bool {
    (b.belegart == journal::KIND_PAYMENT || b.belegart == journal::KIND_PAYMENT_CANCEL) && [BANK, CASH, PAYPAL, super::prepayment::CASE].contains(&b.buchungsfall.as_str())
}

/// One document with its bookings and balance.
pub async fn get(db: &Db, id: i64) -> Result<IncomingDoc> {
    require(&*db.schema().await)?;
    let mut tx = db.begin_read().await?;
    let r = tx.query_one(&format!("{} WHERE e.ID = ?", select_for(tx.backend, &tx.schema)), &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Eingangsbeleg {id} nicht gefunden")))?;
    let mut d = doc_of(&r)?;
    let rows = rows_of(&mut tx, id).await?;
    d.vorkasse = super::prepayment::of_docs_tx(&mut tx, &[id]).await?.remove(&id).unwrap_or_default();
    fill_derived(&mut d, &rows);
    d.buchungen = rows;
    if let Some(b) = d.bezug_id {
        d.bezug_belegnr = tx.scalar(&format!("SELECT Belegnr FROM {TABLE} WHERE ID = ?"), &[Value::Int(b)]).await?.to_text();
    }
    d.warnungen = warnings_tx(&mut tx, &d).await?;
    if tx.schema.has_table(ATTACHMENTS) {
        // the proofs of v53 are listed apart
        let proofs = super::receiptproof::available(&tx.schema);
        let only = if proofs { " AND Nachweis_Nr IS NULL" } else { "" };
        let sql = format!("SELECT Nr, Datei_Name, Datei_Typ, Datei_SHA256, {} AS datei_groesse FROM {ATTACHMENTS} WHERE Eingangsbeleg_ID = ?{only} ORDER BY Nr", length_of(tx.backend, "Datei"));
        d.anhaenge = tx
            .query(&sql, &[Value::Int(id)])
            .await?
            .iter()
            .map(|r| Attachment {
                nr: r.int("nr").unwrap_or_default(),
                datei_name: opt(r, "datei_name"),
                datei_typ: opt(r, "datei_typ"),
                datei_sha256: text(r, "datei_sha256"),
                datei_groesse: r.int("datei_groesse"),
            })
            .collect();
        if proofs {
            d.nachweise = super::receiptproof::of_doc_tx(&mut tx, id).await?;
        }
    }
    Ok(d)
}

/// The table of further files (v37).
pub const ATTACHMENTS: &str = crate::db::ddl_incoming::ATTACHMENTS;

/// Further file `nr` of document `id`: (name, content type, bytes).
pub async fn attachment(db: &Db, id: i64, nr: i64) -> Result<(String, String, Vec<u8>)> {
    require(&*db.schema().await)?;
    if !db.schema().await.has_table(ATTACHMENTS) {
        return Err(not_found("Anhänge gibt es erst mit der ElagER-Erweiterung v37"));
    }
    let r = db
        .query_one(&format!("SELECT Datei, Datei_Name, Datei_Typ FROM {ATTACHMENTS} WHERE Eingangsbeleg_ID = ? AND Nr = ?"), &[Value::Int(id), Value::Int(nr)])
        .await?
        .ok_or_else(|| not_found(format!("Anhang {nr} des Eingangsbelegs {id} nicht gefunden")))?;
    let bytes = match r.get("datei") {
        Some(Value::Blob(b)) => b.clone(),
        _ => return Err(not_found(format!("Anhang {nr} des Eingangsbelegs {id} hat keine Datei"))),
    };
    let name = opt(&r, "datei_name").unwrap_or_else(|| format!("anhang-{nr}"));
    let typ = opt(&r, "datei_typ").unwrap_or_else(|| mime_of(&name, &bytes).to_string());
    Ok((name, typ, bytes))
}

/// Normalised IBAN (no blanks, upper case).
fn iban_key(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase()
}

/// What the user should check before releasing `d` (only while it is neu):
/// the supplier was found by name only; the IBAN of the invoice is not one
/// stored for the supplier (address or bank accounts); a credit note.
/// The numbers of the released credit notes referring to document `id` (v39), None without.
async fn credits_on_tx(tx: &mut Tx, id: i64) -> Result<Option<String>> {
    if !has_reference(&tx.schema) {
        return Ok(None);
    }
    let nrs: Vec<String> = tx
        .query(&format!("SELECT Belegnr FROM {TABLE} WHERE Bezug_ID = ? AND Status = '{RELEASED}' ORDER BY ID"), &[Value::Int(id)])
        .await?
        .iter()
        .filter_map(|r| r.text("belegnr"))
        .collect();
    Ok((!nrs.is_empty()).then(|| nrs.join(", ")))
}

/// The refunds received on a document not reversed yet (their numbers), None without.
fn refunds_left(rows: &[Booking]) -> Option<String> {
    let v = payable_account(rows)?;
    let reversed: Vec<i64> = rows.iter().filter_map(|b| b.storno_von_id).collect();
    let nrs: Vec<&str> = rows
        .iter()
        .filter(|b| b.belegart == journal::KIND_PAYMENT && b.haben_konto == v && is_payment_head(b) && !reversed.contains(&b.id))
        .map(|b| b.buchungsnr.as_str())
        .collect();
    (!nrs.is_empty()).then(|| nrs.join(", "))
}

async fn warnings_tx(tx: &mut Tx, d: &IncomingDoc) -> Result<Vec<String>> {
    let mut w = Vec::new();
    if d.status == RELEASED && !d.gutschrift {
        // said before a cancellation: the credit notes stay booked
        if let Some(c) = credits_on_tx(tx, d.id).await? {
            w.push(format!("Freigegebene Gutschriften beziehen sich auf diesen Beleg ({c}): ein Storno des Belegs storniert sie nicht"));
        }
    }
    if d.status != NEW {
        return Ok(w);
    }
    match d.art.as_deref() {
        Some(KIND_OWN) => w.push("Eigenbeleg – nur in Ausnahmefällen anerkannt (Originalbeleg fehlt; Grund und Angaben im PDF prüfen)".to_string()),
        Some(KIND_DEPOSIT) => w.push("Einlagebeleg – Sacheinlage aus dem Privatvermögen, gebucht an Privateinlagen; die privaten Kaufbelege liegen als Anhänge bei".to_string()),
        _ => {}
    }
    if d.gutschrift {
        w.extend(credit_warnings(tx, d).await?);
    }
    let Some(adr) = d.adr_id else { return Ok(w) };
    if d.zuordnung.as_deref() == Some(MATCH_NAME) {
        w.push("Lieferant nur über den Namen zugeordnet (keine USt-IdNr. oder IBAN passte) – Lieferant prüfen".to_string());
    }
    if let Some(iban) = d.lieferant_iban.as_deref().map(iban_key).filter(|i| !i.is_empty()) {
        let mut known: Vec<String> = Vec::new();
        if let Some(r) = tx.query_one("SELECT IBAN FROM adr WHERE ID = ?", &[Value::Int(adr)]).await? {
            known.extend(r.text("iban").map(|s| iban_key(&s)));
        }
        if tx.schema.has_table(sales_company::BANK) {
            for r in tx.query(&format!("SELECT IBAN FROM {} WHERE Adr_ID = ?", sales_company::BANK), &[Value::Int(adr)]).await? {
                known.extend(r.text("iban").map(|s| iban_key(&s)));
            }
        }
        known.retain(|k| !k.is_empty());
        if known.is_empty() {
            w.push(format!("Zum Lieferanten ist keine IBAN hinterlegt; die Rechnung nennt {iban} – vor der Zahlung prüfen"));
        } else if !known.contains(&iban) {
            w.push(format!("IBAN der Rechnung ({iban}) weicht von der hinterlegten Bankverbindung des Lieferanten ab – vor der Zahlung prüfen (Betrugsmasche?)"));
        }
    }
    Ok(w)
}

/// Refusal of a credit note on a purchase paid privately (or a contribution):
/// whether it reduces the private deposit or is a private withdrawal is not
/// decided – ElagER does not guess.
const PRIVATE_CREDIT: &str = "Gutschrift zu einem privat bezahlten Einkauf bzw. zu einem Eigen- oder Einlagebeleg: ob sie die Privateinlage mindert oder als Privatentnahme zu buchen ist, ist nicht festgelegt (Steuerberater fragen) – ElagER bucht sie nicht, der Beleg bleibt neu";

/// Document `id` with its balance (in `tx`, no lock).
pub(crate) async fn doc_tx(tx: &mut Tx, id: i64) -> Result<Option<IncomingDoc>> {
    let Some(r) = tx.query_one(&format!("{} WHERE e.ID = ?", select_for(tx.backend, &tx.schema)), &[Value::Int(id)]).await? else { return Ok(None) };
    let mut d = doc_of(&r)?;
    let rows = rows_of(tx, id).await?;
    fill_derived(&mut d, &rows);
    Ok(Some(d))
}

/// What to know before releasing credit note `d`: its original is still open
/// (ElagER does not set the two off against each other).
async fn credit_warnings(tx: &mut Tx, d: &IncomingDoc) -> Result<Vec<String>> {
    let mut w = Vec::new();
    let Some(b) = d.bezug_id else { return Ok(w) };
    if let Some(o) = doc_tx(tx, b).await? {
        if o.status == RELEASED && o.saldo.is_some_and(|s| s > Decimal::ZERO) {
            w.push(format!(
                "Der ursprüngliche Beleg {} ist noch offen ({}): ElagER verrechnet die Gutschrift nicht mit ihm – er bleibt offen, die Gutschrift steht als Guthaben beim Lieferanten, bis Zahlung und Erstattung gebucht sind",
                o.belegnr,
                journal::money(o.saldo.unwrap_or_default())
            ));
        }
    }
    Ok(w)
}

/// Checks a credit note before its release: no own receipt or contribution,
/// not paid privately; its original (if given) is a released invoice of the
/// same supplier, not paid privately, and the credit notes on it do not
/// exceed its amount.
async fn check_credit(tx: &mut Tx, d: &IncomingDoc, brutto: Decimal) -> Result<()> {
    let nr = &d.belegnr;
    if d.art.is_some() || d.zahlungsart.as_deref() == Some(PRIVATE) {
        return Err(invalid(format!("Eingangsbeleg {nr}: {PRIVATE_CREDIT}")));
    }
    let Some(b) = d.bezug_id else { return Ok(()) };
    // the original's row lock serialises releases of credit notes on it and its cancellation
    // (READ COMMITTED: the sum below then sees what the other one committed)
    tx.query_one(&format!("SELECT ID FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(b)]).await?;
    let o = doc_tx(tx, b).await?.ok_or_else(|| invalid(format!("Eingangsbeleg {nr}: ursprünglicher Beleg {b} nicht gefunden")))?;
    if o.id == d.id || o.gutschrift {
        return Err(invalid(format!("Eingangsbeleg {nr}: der Bezug {} ist selbst eine Gutschrift – den ursprünglichen Beleg (Rechnung) angeben", o.belegnr)));
    }
    if o.status != RELEASED {
        return Err(conflict(format!("Eingangsbeleg {nr}: der ursprüngliche Beleg {} ist {} – Bezug nur auf einen freigegebenen Beleg", o.belegnr, o.status)));
    }
    if o.adr_id != d.adr_id {
        return Err(invalid(format!("Eingangsbeleg {nr}: der ursprüngliche Beleg {} ist von einem anderen Lieferanten", o.belegnr)));
    }
    if o.art.is_some() || o.zahlungsart.as_deref() == Some(PRIVATE) {
        return Err(invalid(format!("Eingangsbeleg {nr}: {PRIVATE_CREDIT}")));
    }
    if o.buchungsfall.as_deref() == Some(ASSET) {
        return Err(invalid(format!("Eingangsbeleg {nr}: Gutschrift zu Anlagevermögen ({}) noch nicht unterstützt, siehe PLAN.md", o.belegnr)));
    }
    if has_reference(&tx.schema) {
        let others = tx
            .query(
                &format!("SELECT {} FROM {TABLE} WHERE Bezug_ID = ? AND Status = 'freigegeben' AND ID <> ?", dcol(tx.backend, "Brutto")),
                &[Value::Int(b), Value::Int(d.id)],
            )
            .await?;
        let mut sum = brutto;
        for r in &others {
            sum += dec(r, "brutto")?.unwrap_or_default();
        }
        if let Some(total) = o.brutto.filter(|t| sum > *t) {
            return Err(invalid(format!(
                "Eingangsbeleg {nr}: Gutschriften zu {} ergeben zusammen {}, mehr als der Beleg ({}) – Betrag oder Bezug prüfen",
                o.belegnr,
                journal::money(sum),
                journal::money(total)
            )));
        }
    }
    Ok(())
}

/// Filter of [`list`].
#[derive(Debug, Default, Clone, serde::Deserialize)]
pub struct ListFilter {
    /// neu | freigegeben | verworfen | storniert | offen (released, something
    /// left to pay: `zahlstatus` offen or teilweise_bezahlt) | bezahlt |
    /// teilweise_bezahlt | guthaben (released, by `zahlstatus`)
    pub status: Option<String>,
    /// number, supplier's number or supplier (part of it)
    pub q: Option<String>,
    pub jahr: Option<i32>,
    pub adr_id: Option<i64>,
    pub limit: Option<i64>,
}

/// Documents, newest first (without bookings; with the balance). `limit`
/// (default 500, at most 5000) counts after the filter, also for `offen`.
pub async fn list(db: &Db, f: &ListFilter) -> Result<Vec<IncomingDoc>> {
    list_upto(db, f, Some(f.limit.unwrap_or(500).clamp(1, 5000))).await
}

/// [`list`] with `limit` (None: all).
async fn list_upto(db: &Db, f: &ListFilter, limit: Option<i64>) -> Result<Vec<IncomingDoc>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let mut sql = format!("{} WHERE 1 = 1", select_for(db.backend, &*db.schema().await));
    let mut p = Vec::new();
    let wanted = f.status.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let open_only = wanted == Some("offen");
    // derived from the balance: filtered below, cut after that
    let pay_only = wanted.filter(|s| [PAY_PAID, PAY_PARTLY, PAY_CREDIT].contains(s));
    if let Some(s) = wanted {
        let s = if open_only || pay_only.is_some() { RELEASED } else { s };
        if !crate::db::ddl_incoming::STATES.contains(&s) {
            return Err(invalid(format!("Status „{s}“ unbekannt: neu, freigegeben, verworfen, storniert, offen, teilweise_bezahlt, bezahlt oder guthaben")));
        }
        sql.push_str(" AND e.Status = ?");
        p.push(Value::Text(s.into()));
    }
    if let Some(q) = f.q.as_deref().filter(|q| !q.trim().is_empty()) {
        sql.push_str(" AND (LOWER(e.Belegnr) LIKE ? OR LOWER(e.Fremd_Belegnr) LIKE ? OR LOWER(e.Lieferant_Name) LIKE ?)");
        for _ in 0..3 {
            p.push(super::like(q));
        }
    }
    if let Some(y) = f.jahr {
        sql.push_str(" AND e.Eingang_Am >= ? AND e.Eingang_Am <= ?");
        p.push(Value::Date(NaiveDate::from_ymd_opt(y, 1, 1).ok_or_else(|| invalid("Jahr ungültig"))?));
        p.push(Value::Date(NaiveDate::from_ymd_opt(y, 12, 31).ok_or_else(|| invalid("Jahr ungültig"))?));
    }
    if let Some(a) = f.adr_id {
        sql.push_str(" AND e.Adr_ID = ?");
        p.push(Value::Int(a));
    }
    sql.push_str(" ORDER BY e.ID DESC");
    if let (Some(n), false) = (limit, open_only || pay_only.is_some()) {
        // `offen` and the payment states are filtered below: cut after that
        sql.push_str(&format!(" LIMIT {n}"));
    }
    let mut docs: Vec<IncomingDoc> = db.query(&sql, &p).await?.iter().map(doc_of).collect::<Result<_>>()?;
    let by = bookings_by_doc(db, docs.iter().filter(|d| d.status != NEW && d.status != DISCARDED).map(|d| d.id).collect()).await?;
    let mut pre = super::prepayment::of_docs(db, &docs.iter().map(|d| d.id).collect::<Vec<_>>()).await?;
    for d in &mut docs {
        d.vorkasse = pre.remove(&d.id).unwrap_or_default();
        if let Some(rows) = by.get(&d.id) {
            fill_derived(d, rows);
        }
    }
    if let Some(p) = pay_only {
        docs.retain(|d| d.zahlstatus.as_deref() == Some(p));
    }
    if open_only || pay_only.is_some() {
        if open_only {
            // left to pay; a credit with the supplier is `guthaben`
            docs.retain(|d| d.saldo.is_some_and(|s| s > Decimal::ZERO));
        }
        if let Some(n) = limit {
            docs.truncate(usize::try_from(n).unwrap_or(usize::MAX));
        }
    }
    Ok(docs)
}

/// Documents `ids` with what is derived from their bookings (balance,
/// `zahlstatus`), by id; ids that do not exist are left out.
pub(crate) async fn docs_by_id(db: &Db, ids: &[i64]) -> Result<BTreeMap<i64, IncomingDoc>> {
    let mut out = BTreeMap::new();
    if ids.is_empty() || !available(&*db.schema().await) {
        return Ok(out);
    }
    let select = select_for(db.backend, &*db.schema().await);
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        for r in db.query(&format!("{select} WHERE e.ID IN ({marks})"), &params).await? {
            let d = doc_of(&r)?;
            out.insert(d.id, d);
        }
    }
    let by = bookings_by_doc(db, out.values().filter(|d| d.status != NEW && d.status != DISCARDED).map(|d| d.id).collect()).await?;
    let mut pre = super::prepayment::of_docs(db, &out.keys().copied().collect::<Vec<_>>()).await?;
    for d in out.values_mut() {
        d.vorkasse = pre.remove(&d.id).unwrap_or_default();
        if let Some(rows) = by.get(&d.id) {
            fill_derived(d, rows);
        }
    }
    Ok(out)
}

/// The bookings of the documents `ids`, by document.
async fn bookings_by_doc(db: &Db, ids: Vec<i64>) -> Result<BTreeMap<i64, Vec<Booking>>> {
    let mut by: BTreeMap<i64, Vec<Booking>> = BTreeMap::new();
    if ids.is_empty() {
        return Ok(by);
    }
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let sql = format!("{} WHERE Eingangsbeleg_ID IN ({marks}) ORDER BY ID", journal::select_sql(db.backend, true));
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        for r in db.query(&sql, &params).await? {
            let b = journal::booking_of(&r)?;
            by.entry(b.eingangsbeleg_id.unwrap_or_default()).or_default().push(b);
        }
    }
    Ok(by)
}

/// An open payable: a released document whose balance is not 0.
#[derive(Debug, Clone, Serialize)]
pub struct OpenPayable {
    pub eingangsbeleg_id: i64,
    pub belegnr: String,
    pub fremd_belegnr: Option<String>,
    pub status: String,
    /// a credit note of the supplier (its amount reduces what is owed)
    pub gutschrift: bool,
    pub adr_id: Option<i64>,
    pub kreditor_nr: Option<i64>,
    pub lieferant_name: Option<String>,
    pub belegdatum: Option<NaiveDate>,
    pub faellig: Option<NaiveDate>,
    pub betrag: Option<Decimal>,
    pub bezahlt: Option<Decimal>,
    /// open (negative: credit with the supplier)
    pub saldo: Decimal,
    pub tage_ueberfaellig: Option<i64>,
}

/// Open payables (balance ≠ 0), oldest first; optionally of one supplier.
pub async fn open_payables(db: &Db, adr_id: Option<i64>) -> Result<Vec<OpenPayable>> {
    // all of them: a cut list would hide debts; credits with the supplier too
    let docs = list_upto(db, &ListFilter { status: Some(RELEASED.into()), adr_id, ..Default::default() }, None).await?;
    let docs = docs.into_iter().filter(|d| d.saldo.is_some_and(|s| !s.is_zero()));
    let today = super::today();
    let mut out: Vec<OpenPayable> = docs
        .into_iter()
        .filter_map(|d| {
            let saldo = d.saldo?;
            Some(OpenPayable {
                eingangsbeleg_id: d.id,
                belegnr: d.belegnr,
                fremd_belegnr: d.fremd_belegnr,
                status: d.status,
                gutschrift: d.gutschrift,
                adr_id: d.adr_id,
                kreditor_nr: d.kreditor_nr,
                lieferant_name: d.lieferant_name,
                belegdatum: d.belegdatum,
                faellig: d.faellig,
                betrag: d.brutto,
                bezahlt: d.bezahlt,
                saldo,
                tage_ueberfaellig: d.faellig.filter(|f| *f < today && saldo > Decimal::ZERO).map(|f| (today - f).num_days()),
            })
        })
        .collect();
    out.sort_by(|a, b| (a.belegdatum, a.eingangsbeleg_id).cmp(&(b.belegdatum, b.eingangsbeleg_id)));
    Ok(out)
}

/// The stored file of document `id`: (name, content type, bytes).
pub async fn file(db: &Db, id: i64) -> Result<(String, String, Vec<u8>)> {
    require(&*db.schema().await)?;
    let r = db
        .query_one(&format!("SELECT Belegnr, Datei, Datei_Name, Datei_Typ FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Eingangsbeleg {id} nicht gefunden")))?;
    let bytes = match r.get("datei") {
        Some(Value::Blob(b)) => b.clone(),
        Some(Value::Text(t)) => t.clone().into_bytes(),
        _ => return Err(not_found(format!("Eingangsbeleg {} hat keine Datei", text(&r, "belegnr")))),
    };
    let name = opt(&r, "datei_name").unwrap_or_else(|| format!("{}.bin", text(&r, "belegnr")));
    let typ = opt(&r, "datei_typ").unwrap_or_else(|| mime_of(&name, &bytes).into());
    Ok((name, typ, bytes))
}

/// The content type of a file from its name and first bytes.
pub fn mime_of(name: &str, bytes: &[u8]) -> &'static str {
    let n = name.to_ascii_lowercase();
    if bytes.starts_with(b"%PDF") || n.ends_with(".pdf") {
        "application/pdf"
    } else if n.ends_with(".xml") || bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<') {
        "application/xml"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || n.ends_with(".jpg") || n.ends_with(".jpeg") {
        "image/jpeg"
    } else if bytes.starts_with(b"\x89PNG") || n.ends_with(".png") {
        "image/png"
    } else {
        "application/octet-stream"
    }
}

// ---------------------------------------------------------------------------
// Prefill: supplier, purchase order
// ---------------------------------------------------------------------------

/// What a file says, with the supplier and order found in the database.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Prefill {
    #[serde(flatten)]
    pub read: Read,
    pub adr_id: Option<i64>,
    /// how the supplier was found: ustid | iban | name
    pub treffer: Option<String>,
    pub adr_name: Option<String>,
    pub kreditor_nr: Option<i64>,
    pub bestellung_id: Option<i64>,
    pub projekt_id: Option<i64>,
    /// a document with the same supplier and invoice number (EB…)
    pub doppelt: Option<String>,
    pub datei_sha256: Option<String>,
    /// read by the AI (a scan without e-invoice data, `crate::belegocr`): the
    /// fields filled and the note for the remark
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ki: Option<crate::belegocr::KiRead>,
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase()
}

async fn unique_ids(db: &Db, sql: &str, p: &[Value]) -> Result<Vec<i64>> {
    let mut ids: Vec<i64> = db.query(sql, p).await?.iter().filter_map(|r| r.int("id")).collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// The supplier address of an invoice: by VAT id, else IBAN, else exact name
/// (only a unique hit counts).
pub async fn match_supplier(db: &Db, r: &Read, hints: &mut Vec<String>) -> Result<Option<(i64, &'static str)>> {
    let schema = db.schema().await.clone();
    if !schema.has_table("adr") {
        return Ok(None);
    }
    let mut tries: Vec<(&'static str, String, Vec<Value>)> = Vec::new();
    if let Some(u) = r.lieferant_ustid.as_deref().map(norm).filter(|u| u.len() > 4) {
        tries.push(("ustid", "SELECT ID FROM adr WHERE UPPER(REPLACE(UsSTID, ' ', '')) = ?".into(), vec![Value::Text(u)]));
    }
    if let Some(i) = r.lieferant_iban.as_deref().map(norm).filter(|i| i.len() > 10) {
        let mut sql = "SELECT ID FROM adr WHERE UPPER(REPLACE(IBAN, ' ', '')) = ?".to_string();
        let mut p = vec![Value::Text(i.clone())];
        if schema.has_table(sales_company::BANK) {
            sql = format!("{sql} UNION SELECT Adr_ID AS ID FROM {} WHERE Adr_ID IS NOT NULL AND UPPER(REPLACE(IBAN, ' ', '')) = ?", sales_company::BANK);
            p.push(Value::Text(i));
        }
        tries.push(("iban", sql, p));
    }
    if let Some(n) = r.lieferant_name.as_deref().map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()) {
        tries.push(("name", "SELECT ID FROM adr WHERE LOWER(TRIM(Firma)) = ? OR LOWER(TRIM(Bezeichnung)) = ?".into(), vec![Value::Text(n.clone()), Value::Text(n)]));
    }
    for (how, sql, p) in tries {
        match unique_ids(db, &sql, &p).await?.as_slice() {
            [] => {}
            [one] => return Ok(Some((*one, how))),
            more => hints.push(format!("Lieferant per {how} nicht eindeutig ({} Adressen): bitte wählen", more.len())),
        }
    }
    if r.lieferant_name.is_some() {
        hints.push("Lieferant nicht unter den Adressen gefunden: Adresse wählen oder anlegen".into());
    }
    Ok(None)
}

/// The purchase order with number `nr` and its project, when exactly one
/// project is named by its lines.
pub async fn match_order(db: &Db, nr: &str) -> Result<Option<(i64, Option<i64>)>> {
    let schema = db.schema().await.clone();
    if !schema.has_table("elager_bestellung") {
        return Ok(None);
    }
    let Some(id) = db.scalar("SELECT ID FROM elager_bestellung WHERE Nummer = ?", &[Value::Text(nr.trim().into())]).await?.as_i64() else { return Ok(None) };
    Ok(Some((id, order_project(db, id).await?)))
}

/// The one project of purchase order `id` (via EleLa's `bestellen.Projekt_ID`), if exactly one.
pub async fn order_project(db: &Db, id: i64) -> Result<Option<i64>> {
    if !db.schema().await.has_table("bestellen") {
        return Ok(None);
    }
    let ids = unique_ids(
        db,
        "SELECT o.Projekt_ID AS ID FROM elager_bestellungpos p JOIN bestellen o ON o.ID = p.Bestellen_ID WHERE p.Bestellung_ID = ? AND o.Projekt_ID > 0",
        &[Value::Int(id)],
    )
    .await?;
    Ok(match ids.as_slice() {
        [one] => Some(*one),
        _ => None,
    })
}

/// Reads `bytes` and looks up supplier, order and an earlier document.
#[cfg(test)]
pub async fn prefill(db: &Db, name: &str, bytes: &[u8]) -> Result<Prefill> {
    prefill_with(db, name, bytes, None).await
}

/// Like [`prefill`]; with `ocr` (the automatic AI reading switched on) a scan
/// without e-invoice data is read by the AI first (`crate::belegocr`; failures
/// are notes, never errors).
pub async fn prefill_with(db: &Db, name: &str, bytes: &[u8], ocr: Option<&crate::belegocr::Auto>) -> Result<Prefill> {
    if bytes.len() > MAX_FILE {
        return Err(invalid(format!("Datei ist zu groß (höchstens {} MB)", MAX_FILE >> 20)));
    }
    let mut read = read_file(name, bytes).await?;
    let ki = match ocr {
        Some(o) => {
            let own = crate::incomingmail::Own::ids(db).await?;
            crate::belegocr::auto_fill(o, name, bytes, &mut read, &own).await
        }
        None => None,
    };
    let mut hints = read.hints_clone();
    let found = match_supplier(db, &read, &mut hints).await?;
    let mut p = Prefill { read, datei_sha256: Some(sha256(bytes)), ki, ..Default::default() };
    if let Some((id, how)) = found {
        p.adr_id = Some(id);
        p.treffer = Some(how.into());
        p.adr_name = supplier_snapshot(db, id).await?.map(|s| s.name);
        p.kreditor_nr = creditor_of(db, id).await?;
    }
    if let Some(nr) = p.read.bestellung.clone() {
        if let Some((bid, pid)) = match_order(db, &nr).await? {
            p.bestellung_id = Some(bid);
            p.projekt_id = pid;
        }
    }
    if let (Some(a), Some(nr)) = (p.adr_id, p.read.nummer.as_deref()) {
        p.doppelt = duplicate(db, a, nr, None).await?;
        if let Some(d) = &p.doppelt {
            hints.push(format!("Rechnung {nr} dieses Lieferanten ist schon als {d} erfasst"));
        }
    }
    if let Some(d) = same_file(db, p.datei_sha256.as_deref().unwrap_or_default()).await? {
        hints.push(format!("Dieselbe Datei ist schon als {d} erfasst"));
    }
    p.read.hinweise = hints;
    Ok(p)
}

/// Reads a file off the async workers (parsing a large PDF or XML is CPU
/// work; the reader itself caps what it inflates and parses).
pub async fn read_file(name: &str, bytes: &[u8]) -> Result<Read> {
    let (name, bytes) = (name.to_string(), bytes.to_vec());
    tokio::task::spawn_blocking(move || einvoice_read::read(&name, &bytes)).await.map_err(|e| anyhow!("Datei nicht lesbar: {e}"))
}

impl Read {
    fn hints_clone(&self) -> Vec<String> {
        self.hinweise.clone()
    }
}

/// Another document (not `not`) of supplier `adr` with invoice number `nr`.
pub(crate) async fn duplicate_of(db: &Db, adr: i64, nr: &str, not: i64) -> Result<Option<String>> {
    duplicate(db, adr, nr, Some(not)).await
}

/// A document (not discarded or cancelled) of supplier `adr` with invoice number `nr`.
async fn duplicate(db: &Db, adr: i64, nr: &str, not: Option<i64>) -> Result<Option<String>> {
    if !available(&*db.schema().await) {
        return Ok(None);
    }
    let r = db
        .query_one(
            &format!("SELECT Belegnr FROM {TABLE} WHERE Adr_ID = ? AND Fremd_Belegnr = ? AND Status IN ('neu', 'freigegeben') AND ID <> ? ORDER BY ID"),
            &[Value::Int(adr), Value::Text(nr.trim().into()), Value::Int(not.unwrap_or(0))],
        )
        .await?;
    Ok(r.and_then(|r| opt(&r, "belegnr")))
}

async fn same_file(db: &Db, sha: &str) -> Result<Option<String>> {
    if sha.is_empty() || !available(&*db.schema().await) {
        return Ok(None);
    }
    let r = db.query_one(&format!("SELECT Belegnr FROM {TABLE} WHERE Datei_SHA256 = ? AND Status <> 'verworfen' ORDER BY ID"), &[Value::Text(sha.into())]).await?;
    Ok(r.and_then(|r| opt(&r, "belegnr")))
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Name, address line, VAT id and IBAN of an address.
#[derive(Debug, Clone)]
pub struct SupplierSnapshot {
    pub name: String,
    pub anschrift: Option<String>,
    pub ustid: Option<String>,
    pub iban: Option<String>,
}

pub async fn supplier_snapshot(db: &Db, adr: i64) -> Result<Option<SupplierSnapshot>> {
    let Some(r) = db.query_one("SELECT Bezeichnung, Firma, Strasse, PLZ, Ort, Land, UsSTID, IBAN FROM adr WHERE ID = ?", &[Value::Int(adr)]).await? else {
        return Ok(None);
    };
    let name = opt(&r, "firma").or_else(|| opt(&r, "bezeichnung")).unwrap_or_else(|| format!("Adresse {adr}"));
    let ort = [opt(&r, "plz"), opt(&r, "ort")].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let anschrift = [opt(&r, "strasse"), Some(ort).filter(|o| !o.is_empty()), opt(&r, "land")].into_iter().flatten().collect::<Vec<_>>().join(", ");
    Ok(Some(SupplierSnapshot {
        name,
        anschrift: Some(anschrift).filter(|a| !a.is_empty()),
        ustid: opt(&r, "usstid").map(|u| norm(&u)),
        iban: opt(&r, "iban").map(|i| norm(&i)),
    }))
}

// ---------------------------------------------------------------------------
// Creditor numbers
// ---------------------------------------------------------------------------

/// The creditor number of address `adr`, if it has one.
pub async fn creditor_of(db: &Db, adr: i64) -> Result<Option<i64>> {
    if !db.schema().await.has_table(CREDITORS) {
        return Ok(None);
    }
    Ok(db.scalar(&format!("SELECT Kreditor_Nr FROM {CREDITORS} WHERE Adr_ID = ?"), &[Value::Int(adr)]).await?.as_i64())
}

/// The creditor number of address `adr`: the stored one, else the next free
/// one of 70000–99999 (own transaction, retried when another one took it).
pub async fn ensure_creditor(db: &Db, actor: &Actor, adr: i64) -> Result<i64> {
    use crate::db::ddl_incoming::{CREDITOR_MAX, CREDITOR_MIN};
    require(&*db.schema().await)?;
    if db.scalar("SELECT ID FROM adr WHERE ID = ?", &[Value::Int(adr)]).await?.as_i64().is_none() {
        return Err(invalid(format!("Adresse {adr} nicht gefunden")));
    }
    let mut last = None;
    for _ in 0..5 {
        if let Some(n) = creditor_of(db, adr).await? {
            return Ok(n);
        }
        let mut tx = db.begin(&actor.user).await?;
        let max = tx.scalar(&format!("SELECT MAX(Kreditor_Nr) FROM {CREDITORS}"), &[]).await?.as_i64().unwrap_or(CREDITOR_MIN - 1);
        let next = max.max(CREDITOR_MIN - 1) + 1;
        if next > CREDITOR_MAX {
            return Err(conflict(format!("Kreditorennummern {CREDITOR_MIN}–{CREDITOR_MAX} sind aufgebraucht")));
        }
        let r = tx
            .execute_owned(
                &format!("INSERT INTO {CREDITORS} (Adr_ID, Kreditor_Nr, Vergeben_Am, Vergeben_Von) VALUES (?, ?, ?, ?)"),
                vec![Value::Int(adr), Value::Int(next), Value::DateTime(crate::db::value::now()), opt_text(&actor.user)],
            )
            .await;
        match r {
            Ok(_) => {
                tx.commit().await?;
                tracing::info!("Kreditorennummer {next} für Adresse {adr} vergeben ({})", actor.user);
                return Ok(next);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("Kreditorennummer nicht vergeben")))
}

// ---------------------------------------------------------------------------
// Capture and change (status neu)
// ---------------------------------------------------------------------------

/// The editable fields of a document.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Form {
    pub adr_id: Option<i64>,
    pub lieferant_name: Option<String>,
    pub lieferant_anschrift: Option<String>,
    pub lieferant_ustidnr: Option<String>,
    pub lieferant_iban: Option<String>,
    pub fremd_belegnr: Option<String>,
    pub belegdatum: Option<NaiveDate>,
    pub eingang_am: Option<NaiveDate>,
    pub faellig: Option<NaiveDate>,
    pub brutto: Option<Decimal>,
    pub netto_19: Option<Decimal>,
    pub ust_19: Option<Decimal>,
    pub netto_7: Option<Decimal>,
    pub ust_7: Option<Decimal>,
    pub netto_0: Option<Decimal>,
    pub buchungsfall: Option<String>,
    pub text: Option<String>,
    pub zahlungsart: Option<String>,
    pub bezahlt_am: Option<NaiveDate>,
    pub zahlungskonto_id: Option<i64>,
    pub bestellung_id: Option<i64>,
    pub projekt_id: Option<i64>,
    pub bemerkung: Option<String>,
    /// type code: from the e-invoice (fixed then), else `380` or `381` (credit note) by hand
    pub belegtyp: Option<String>,
    /// a credit note's original document (v39)
    pub bezug_id: Option<i64>,
    /// the supplier's order number (v43)
    pub lieferant_auftrag: Option<String>,
    /// not sent by a client: how the supplier was found (see [`MATCH_NAME`])
    pub zuordnung: Option<String>,
}

/// The fields a client may send ([`apply`]).
pub const FIELDS: &[&str] = &[
    "adr_id",
    "lieferant_name",
    "lieferant_anschrift",
    "lieferant_ustidnr",
    "lieferant_iban",
    "fremd_belegnr",
    "belegdatum",
    "eingang_am",
    "faellig",
    "brutto",
    "netto_19",
    "ust_19",
    "netto_7",
    "ust_7",
    "netto_0",
    "buchungsfall",
    "text",
    "zahlungsart",
    "bezahlt_am",
    "zahlungskonto_id",
    "bestellung_id",
    "projekt_id",
    "bemerkung",
    "belegtyp",
    "bezug_id",
    "lieferant_auftrag",
];

impl Form {
    fn of(d: &IncomingDoc) -> Form {
        Form {
            adr_id: d.adr_id,
            lieferant_name: d.lieferant_name.clone(),
            lieferant_anschrift: d.lieferant_anschrift.clone(),
            lieferant_ustidnr: d.lieferant_ustidnr.clone(),
            lieferant_iban: d.lieferant_iban.clone(),
            fremd_belegnr: d.fremd_belegnr.clone(),
            belegdatum: d.belegdatum,
            eingang_am: d.eingang_am,
            faellig: d.faellig,
            brutto: d.brutto,
            netto_19: d.netto_19,
            ust_19: d.ust_19,
            netto_7: d.netto_7,
            ust_7: d.ust_7,
            netto_0: d.netto_0,
            buchungsfall: d.buchungsfall.clone(),
            text: d.text.clone(),
            zahlungsart: d.zahlungsart.clone(),
            bezahlt_am: d.bezahlt_am,
            zahlungskonto_id: d.zahlungskonto_id,
            bestellung_id: d.bestellung_id,
            projekt_id: d.projekt_id,
            bemerkung: d.bemerkung.clone(),
            belegtyp: d.belegtyp.clone(),
            bezug_id: d.bezug_id,
            lieferant_auftrag: d.lieferant_auftrag.clone(),
            zuordnung: d.zuordnung.clone(),
        }
    }

    /// The fields of a prefill (only what it found).
    pub(crate) fn from_prefill(p: &Prefill) -> Form {
        let r = &p.read;
        let ort = [r.lieferant_plz.clone(), r.lieferant_ort.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
        let anschrift = [r.lieferant_strasse.clone(), Some(ort).filter(|o| !o.is_empty()), r.lieferant_land.clone()].into_iter().flatten().collect::<Vec<_>>().join(", ");
        Form {
            adr_id: p.adr_id,
            lieferant_name: r.lieferant_name.clone(),
            lieferant_anschrift: Some(anschrift).filter(|a| !a.is_empty()),
            lieferant_ustidnr: r.lieferant_ustid.clone(),
            lieferant_iban: r.lieferant_iban.clone(),
            fremd_belegnr: r.nummer.clone(),
            belegdatum: r.datum,
            faellig: r.faellig,
            brutto: r.brutto,
            netto_19: r.netto_19,
            ust_19: r.ust_19,
            netto_7: r.netto_7,
            ust_7: r.ust_7,
            netto_0: r.netto_0,
            bestellung_id: p.bestellung_id,
            projekt_id: p.projekt_id,
            lieferant_auftrag: r.lieferant_auftrag.clone().or_else(|| r.bestellung.clone()),
            belegtyp: r.typ.as_deref().map(|t| t.trim().chars().take(3).collect()).filter(|t: &String| !t.is_empty()),
            zuordnung: p.adr_id.and(p.treffer.clone()),
            ..Default::default()
        }
    }
}

fn j_text(v: &J, k: &str) -> Result<Option<String>> {
    match v {
        J::Null => Ok(None),
        J::String(s) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
        J::Number(n) => Ok(Some(n.to_string())),
        _ => Err(invalid(format!("{k}: Text erwartet"))),
    }
}

fn j_int(v: &J, k: &str) -> Result<Option<i64>> {
    match v {
        J::Null => Ok(None),
        J::Number(n) => n.as_i64().map(Some).ok_or_else(|| invalid(format!("{k}: ganze Zahl erwartet"))),
        J::String(s) if s.trim().is_empty() => Ok(None),
        J::String(s) => s.trim().parse().map(Some).map_err(|_| invalid(format!("{k}: ganze Zahl erwartet"))),
        _ => Err(invalid(format!("{k}: ganze Zahl erwartet"))),
    }
}

fn j_date(v: &J, k: &str) -> Result<Option<NaiveDate>> {
    match j_text(v, k)? {
        None => Ok(None),
        Some(s) => NaiveDate::parse_from_str(&s, "%Y-%m-%d").map(Some).map_err(|_| invalid(format!("{k}: Datum JJJJ-MM-TT erwartet"))),
    }
}

fn j_money(v: &J, k: &str) -> Result<Option<Decimal>> {
    match decimal::from_json(v, k)? {
        None => Ok(None),
        Some(d) if d < Decimal::ZERO => Err(invalid(format!("{k}: Betrag darf nicht negativ sein"))),
        Some(d) => Ok(Some(Scale::Money.check(d, k)?)),
    }
}

/// Applies the keys of `input` that are present (null clears) to `f`.
pub fn apply(f: &mut Form, input: &Map<String, J>) -> Result<()> {
    for (k, v) in input {
        match k.as_str() {
            "adr_id" => f.adr_id = j_int(v, k)?,
            "lieferant_name" => f.lieferant_name = j_text(v, k)?,
            "lieferant_anschrift" => f.lieferant_anschrift = j_text(v, k)?,
            "lieferant_ustidnr" => f.lieferant_ustidnr = j_text(v, k)?.map(|s| norm(&s)),
            "lieferant_iban" => f.lieferant_iban = j_text(v, k)?.map(|s| norm(&s)),
            "fremd_belegnr" => f.fremd_belegnr = j_text(v, k)?,
            "belegdatum" => f.belegdatum = j_date(v, k)?,
            "eingang_am" => f.eingang_am = j_date(v, k)?,
            "faellig" => f.faellig = j_date(v, k)?,
            "brutto" => f.brutto = j_money(v, k)?,
            "netto_19" => f.netto_19 = j_money(v, k)?,
            "ust_19" => f.ust_19 = j_money(v, k)?,
            "netto_7" => f.netto_7 = j_money(v, k)?,
            "ust_7" => f.ust_7 = j_money(v, k)?,
            "netto_0" => f.netto_0 = j_money(v, k)?,
            "buchungsfall" => f.buchungsfall = j_text(v, k)?.map(|c| check_case(&c)).transpose()?,
            "text" => f.text = j_text(v, k)?,
            "zahlungsart" => {
                f.zahlungsart = match j_text(v, k)? {
                    None => None,
                    Some(z) if z.trim().eq_ignore_ascii_case(PRIVATE) => Some(PRIVATE.to_string()),
                    Some(z) => Some(
                        journal::payment_account(Some(&z))
                            .map_err(|_| invalid(format!("Zahlungsart „{z}“ unbekannt: bank, kasse, paypal oder privat (Privateinlage)")))?
                            .to_string(),
                    ),
                }
            }
            "bezahlt_am" => f.bezahlt_am = j_date(v, k)?,
            "zahlungskonto_id" => f.zahlungskonto_id = j_int(v, k)?,
            "bestellung_id" => f.bestellung_id = j_int(v, k)?,
            "projekt_id" => f.projekt_id = j_int(v, k)?,
            "bemerkung" => f.bemerkung = j_text(v, k)?,
            "belegtyp" => {
                f.belegtyp = match j_text(v, k)? {
                    None => None,
                    Some(t) if t == INVOICE_TYPE || t == CREDIT_NOTE => Some(t),
                    Some(t) => return Err(invalid(format!("Belegtyp „{t}“: 380 (Rechnung) oder 381 (Gutschrift)"))),
                }
            }
            "bezug_id" => f.bezug_id = j_int(v, k)?,
            "lieferant_auftrag" => f.lieferant_auftrag = j_text(v, k)?,
            other => return Err(invalid(format!("Feld „{other}“ unbekannt (erlaubt: {})", FIELDS.join(", ")))),
        }
    }
    let cut = |s: &mut Option<String>, n: usize| {
        if let Some(t) = s.as_mut() {
            *t = t.chars().take(n).collect();
        }
    };
    cut(&mut f.lieferant_name, 150);
    cut(&mut f.lieferant_anschrift, 250);
    cut(&mut f.lieferant_ustidnr, 30);
    cut(&mut f.lieferant_iban, 34);
    cut(&mut f.fremd_belegnr, 60);
    cut(&mut f.lieferant_auftrag, 60);
    cut(&mut f.text, 250);
    Ok(())
}

/// Checks that need the database (address, order, project, own bank account)
/// and fills the supplier snapshot from the address when `refresh`.
pub(crate) async fn check_form(db: &Db, f: &mut Form, refresh: bool) -> Result<()> {
    if let Some(a) = f.adr_id {
        let snap = supplier_snapshot(db, a).await?.ok_or_else(|| invalid(format!("Adresse {a} nicht gefunden")))?;
        if refresh {
            f.lieferant_name = Some(snap.name);
            f.lieferant_anschrift = snap.anschrift.or(f.lieferant_anschrift.take());
            f.lieferant_ustidnr = snap.ustid.or(f.lieferant_ustidnr.take());
            f.lieferant_iban = f.lieferant_iban.take().or(snap.iban);
        } else if f.lieferant_ustidnr.is_none() {
            // the VAT id of the address fills an empty field (`usstid`)
            f.lieferant_ustidnr = snap.ustid;
        }
        f.lieferant_ustidnr = f.lieferant_ustidnr.take().map(|u| u.chars().take(30).collect());
    }
    if let Some(b) = f.bestellung_id {
        if db.scalar("SELECT ID FROM elager_bestellung WHERE ID = ?", &[Value::Int(b)]).await?.as_i64().is_none() {
            return Err(invalid(format!("Bestellung {b} nicht gefunden")));
        }
        if f.projekt_id.is_none() {
            f.projekt_id = order_project(db, b).await?;
        }
    }
    if let Some(b) = f.bezug_id {
        if !has_reference(&*db.schema().await) {
            return Err(conflict("Der Bezug einer Gutschrift braucht die ElagER-Erweiterung v39: ElagER einmal mit beschreibbarer Datenbank starten"));
        }
        if f.belegtyp.as_deref() != Some(CREDIT_NOTE) {
            return Err(invalid("Bezug auf einen ursprünglichen Beleg nur bei einer Gutschrift (Belegtyp 381)"));
        }
        let r = db
            .query_one(&format!("SELECT Status, Adr_ID, Projekt_ID, Bestellung_ID, Belegtyp FROM {TABLE} WHERE ID = ?"), &[Value::Int(b)])
            .await?
            .ok_or_else(|| invalid(format!("Ursprünglicher Beleg {b} nicht gefunden")))?;
        if text(&r, "status") != RELEASED || text(&r, "belegtyp") == CREDIT_NOTE {
            return Err(invalid(format!("Ursprünglicher Beleg {b}: nur ein freigegebener Beleg (keine Gutschrift) kann Bezug einer Gutschrift sein")));
        }
        if f.adr_id.is_some() && r.int("adr_id") != f.adr_id {
            return Err(invalid(format!("Ursprünglicher Beleg {b} ist von einem anderen Lieferanten")));
        }
        // the credit note belongs to the project and order of its original unless given
        if f.projekt_id.is_none() {
            f.projekt_id = r.int("projekt_id");
        }
        if f.bestellung_id.is_none() {
            f.bestellung_id = r.int("bestellung_id");
        }
    }
    if let Some(p) = f.projekt_id {
        if db.schema().await.has_table("projekt") && db.scalar("SELECT ID FROM projekt WHERE ID = ?", &[Value::Int(p)]).await?.as_i64().is_none() {
            return Err(invalid(format!("Projekt {p} nicht gefunden")));
        }
    }
    match (f.zahlungsart.as_deref(), f.zahlungskonto_id) {
        (Some(BANK), Some(k)) => {
            let mut tx = db.begin_read().await?;
            journal::own_bank_account(&mut tx, Some(k)).await?;
        }
        (_, Some(_)) => return Err(invalid("Zahlungskonto (Bankkonto) nur bei Zahlungsart bank angeben")),
        _ => {}
    }
    if f.zahlungsart.is_none() {
        f.bezahlt_am = None;
    }
    if f.zahlungsart.as_deref() == Some(PRIVATE) {
        if !has_private(&*db.schema().await) {
            return Err(conflict("Zahlungsart privat braucht die ElagER-Erweiterung v37: ElagER einmal mit beschreibbarer Datenbank starten"));
        }
        // paid by the owner with the purchase: the document date unless given
        f.bezahlt_am = f.bezahlt_am.or(f.belegdatum);
    }
    Ok(())
}

/// A file of a new document.
#[derive(Debug, Clone)]
pub struct NewFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Where an IMAP document came from.
#[derive(Debug, Clone, Default)]
pub struct MailSource {
    pub message_id: String,
    /// SHA-256 of the Message-ID (the duplicate key with attachment and file hash)
    pub mail_key: String,
    pub anhang_nr: i64,
    pub mailkonto_id: Option<i64>,
    pub postfach: Option<String>,
}

pub(crate) fn clean_name(n: &str) -> String {
    let n: String = n.rsplit(['/', '\\']).next().unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    let n = n.trim();
    match n.is_empty() {
        true => "beleg".into(),
        false => n.chars().take(250).collect(),
    }
}

/// Inserts a new document `f` (status neu) with its number in `tx`; returns (ID, number).
pub(crate) async fn insert_tx(tx: &mut Tx, actor: &Actor, f: &Form, file: Option<(&NewFile, &str)>, source: Option<&MailSource>) -> Result<(i64, String)> {
    insert_kind_tx(tx, actor, f, file, source, None).await
}

/// [`insert_tx`] of an own receipt or contribution: `kind` = (`Art`, `Positionen` as JSON), fixed from now on.
pub(crate) async fn insert_kind_tx(
    tx: &mut Tx,
    actor: &Actor,
    f: &Form,
    file: Option<(&NewFile, &str)>,
    source: Option<&MailSource>,
    kind: Option<(&str, &str)>,
) -> Result<(i64, String)> {
    let eingang = f.eingang_am.unwrap_or_else(super::today);
    let nr = sales::next_number(tx, DocKind::IncomingDoc, eingang.year()).await?;
    let m = decimal::param(Scale::Money);
    let date_v = |d: Option<NaiveDate>| d.map(Value::Date).unwrap_or(Value::NullOf(ColKind::Date));
    let money_v = |d: Option<Decimal>| d.map(dval).unwrap_or(Value::Null);
    let (datei, name, typ, sha, format) = match file {
        Some((nf, format)) => (
            Value::Blob(nf.bytes.clone()),
            Value::Text(clean_name(&nf.name)),
            Value::Text(mime_of(&nf.name, &nf.bytes).into()),
            Value::Text(sha256(&nf.bytes)),
            Value::Text(format.into()),
        ),
        None => (Value::NullOf(ColKind::Blob), Value::Null, Value::Null, Value::Null, Value::Null),
    };
    let (quelle, mid, key, anhang, konto, postfach) = match source {
        Some(s) => (
            SOURCE_IMAP,
            Value::Text(s.message_id.chars().take(255).collect()),
            Value::Text(s.mail_key.clone()),
            Value::Int(s.anhang_nr),
            opt_int(s.mailkonto_id),
            s.postfach.as_deref().map(opt_text).unwrap_or(Value::Null),
        ),
        None => (SOURCE_MANUAL, Value::Null, Value::Null, Value::NullOf(ColKind::Int), Value::NullOf(ColKind::Int), Value::Null),
    };
    let t = |s: &Option<String>| s.as_deref().map(opt_text).unwrap_or(Value::Null);
    // privately paid: Zahlungsart stays NULL (its CHECK of v35), Zahlung_Privat = 1 (v37)
    let private = f.zahlungsart.as_deref() == Some(PRIVATE);
    let zahlungsart = if private { None } else { f.zahlungsart.clone() };
    let (mut pcol, mut pval) = match (private, has_private(&tx.schema)) {
        (true, false) => return Err(conflict("Zahlungsart privat braucht die ElagER-Erweiterung v37")),
        (true, true) => (", Zahlung_Privat".to_string(), ", 1".to_string()),
        (false, _) => (String::new(), String::new()),
    };
    let mut kind_vals = Vec::new();
    if let Some(o) = f.lieferant_auftrag.as_deref().filter(|_| has_order_ref(&tx.schema)) {
        pcol.push_str(", Lieferant_Auftrag");
        pval.push_str(", ?");
        kind_vals.push(Value::Text(o.into()));
    }
    if let Some(b) = f.bezug_id {
        if !has_reference(&tx.schema) {
            return Err(conflict("Der Bezug einer Gutschrift braucht die ElagER-Erweiterung v39"));
        }
        pcol.push_str(", Bezug_ID");
        pval.push_str(", ?");
        kind_vals.push(Value::Int(b));
    }
    if let Some((art, pos)) = kind {
        if !has_private(&tx.schema) {
            return Err(conflict("Eigen- und Einlagebelege brauchen die ElagER-Erweiterung v37"));
        }
        pcol.push_str(", Art, Positionen");
        pval.push_str(", ?, ?");
        kind_vals.extend([Value::Text(art.into()), Value::Text(pos.into())]);
    }
    let id = insert(
        tx,
        &format!(
            "INSERT INTO {TABLE} (Belegnr, Status, Adr_ID, Lieferant_Name, Lieferant_Anschrift, Lieferant_UStIdNr, Lieferant_IBAN, Fremd_Belegnr, \
             Belegdatum, Eingang_Am, Faellig, Waehrung, Brutto, Netto_19, USt_19, Netto_7, USt_7, Netto_0, Buchungsfall, Text, Zahlungsart, Bezahlt_Am, \
             Zahlungskonto_ID, Bestellung_ID, Projekt_ID, Datei, Datei_Name, Datei_Typ, Datei_SHA256, Format, Quelle, Message_ID, Mail_Key, Anhang_Nr, \
             Mailkonto_ID, Postfach, Bemerkung, Belegtyp, Zuordnung, Erfasst_Von{pcol}) \
             VALUES (?, 'neu', ?, ?, ?, ?, ?, ?, ?, ?, ?, 'EUR', {m}, {m}, {m}, {m}, {m}, {m}, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?{pval})"
        ),
        vec![
            Value::Text(nr.clone()),
            opt_int(f.adr_id),
            t(&f.lieferant_name),
            t(&f.lieferant_anschrift),
            t(&f.lieferant_ustidnr),
            t(&f.lieferant_iban),
            t(&f.fremd_belegnr),
            date_v(f.belegdatum),
            Value::Date(eingang),
            date_v(f.faellig),
            money_v(f.brutto),
            money_v(f.netto_19),
            money_v(f.ust_19),
            money_v(f.netto_7),
            money_v(f.ust_7),
            money_v(f.netto_0),
            t(&f.buchungsfall),
            t(&f.text),
            t(&zahlungsart),
            date_v(f.bezahlt_am),
            opt_int(f.zahlungskonto_id),
            opt_int(f.bestellung_id),
            opt_int(f.projekt_id),
            datei,
            name,
            typ,
            sha,
            format,
            Value::Text(quelle.into()),
            mid,
            key,
            anhang,
            konto,
            postfach,
            t(&f.bemerkung),
            t(&f.belegtyp),
            t(&f.zuordnung),
            opt_text(&actor.user),
        ]
        .into_iter()
        .chain(kind_vals)
        .collect(),
    )
    .await?;
    Ok((id, nr))
}

/// The supplier's VAT id as the caller gave it: it wins over the one of the
/// address. `lieferant_ustidnr` absent or null: None (the address fills an
/// empty field); a value: Some(it); an empty string: Some(None) – the field
/// stays empty although the address has a VAT id.
fn given_ustid(input: &Map<String, J>, f: &Form) -> Option<Option<String>> {
    match input.get("lieferant_ustidnr") {
        None | Some(J::Null) => None,
        Some(_) => Some(f.lieferant_ustidnr.clone()),
    }
}

/// Captures a document (status neu): `input` holds the fields (see
/// [`FIELDS`]); with a file and `prefill`, what the file says fills the
/// fields `input` does not name. Nothing is booked.
#[cfg(test)]
pub async fn create(db: &Db, actor: &Actor, input: &Map<String, J>, file: Option<NewFile>, prefill_fields: bool) -> Result<IncomingDoc> {
    create_with(db, actor, input, file, prefill_fields, None).await
}

/// Like [`create`]; with `ocr` and `prefill_fields` a scan is read by the AI
/// (`crate::belegocr`) and its note goes into the remark unless `input` names one.
pub async fn create_with(db: &Db, actor: &Actor, input: &Map<String, J>, file: Option<NewFile>, prefill_fields: bool, ocr: Option<&crate::belegocr::Auto>) -> Result<IncomingDoc> {
    require(&*db.schema().await)?;
    if let Some(f) = &file {
        if f.bytes.len() > MAX_FILE {
            return Err(invalid(format!("Datei ist zu groß (höchstens {} MB)", MAX_FILE >> 20)));
        }
        if f.bytes.is_empty() {
            return Err(invalid("Datei ist leer"));
        }
    }
    let pre = match &file {
        Some(nf) => Some(prefill_with(db, &nf.name, &nf.bytes, ocr.filter(|_| prefill_fields)).await?),
        None => None,
    };
    let format = pre.as_ref().map(|p| p.read.format.clone());
    let mut form = match (&pre, prefill_fields) {
        (Some(p), true) => Form::from_prefill(p),
        _ => Form::default(),
    };
    if let (Some(k), true) = (pre.as_ref().and_then(|p| p.ki.as_ref()), prefill_fields) {
        let notes: Vec<String> = std::iter::once(k.vermerk.clone()).chain(pre.as_ref().map(|p| p.read.hinweise.clone()).unwrap_or_default()).collect();
        form.bemerkung = Some(notes.join("\n"));
    }
    apply(&mut form, input)?;
    // type code and how the supplier was found come from the file, also
    // when the client sent the (prefilled, reviewed) fields itself
    let from_file = pre.as_ref().map(Form::from_prefill).unwrap_or_default();
    // only an e-invoice fixes the type code (one read from a scan is a proposal)
    let einvoice = pre.as_ref().is_some_and(|p| EINVOICE_FORMATS.contains(&p.read.format.as_str()));
    if let Some(ft) = from_file.belegtyp.filter(|_| einvoice) {
        // the e-invoice says what it is; by hand only without one
        if input.contains_key("belegtyp") && form.belegtyp.as_deref() != Some(ft.as_str()) {
            return Err(invalid(format!("Belegtyp {ft} steht in der E-Rechnung und ist nicht änderbar")));
        }
        form.belegtyp = Some(ft);
    }
    form.zuordnung = match form.adr_id {
        None => None,
        Some(a) if from_file.adr_id == Some(a) => from_file.zuordnung,
        Some(_) => Some(MATCH_MANUAL.to_string()),
    };
    // the snapshot from the address unless the caller sent its own name
    let refresh = !input.contains_key("lieferant_name");
    let ustid = given_ustid(input, &form);
    check_form(db, &mut form, refresh).await?;
    if let Some(u) = ustid {
        form.lieferant_ustidnr = u;
    }
    if let Some(a) = form.adr_id {
        ensure_creditor(db, actor, a).await?;
    }
    let mut tx = db.begin(&actor.user).await?;
    let fmt = format.unwrap_or_default();
    let (id, nr) = insert_tx(&mut tx, actor, &form, file.as_ref().map(|f| (f, fmt.as_str())), None).await?;
    tx.commit().await?;
    tracing::info!("Eingangsbeleg {nr} erfasst ({})", actor.user);
    get(db, id).await
}

/// Changes a document while it is `neu`: the keys of `input` (null clears).
pub async fn update(db: &Db, actor: &Actor, id: i64, input: &Map<String, J>) -> Result<IncomingDoc> {
    update_matched(db, actor, id, input, None).await
}

/// Like [`update`]; `matched`: how a changed supplier was found (by the AI
/// reading: ustid | iban | name) instead of „manuell“.
pub(crate) async fn update_matched(db: &Db, actor: &Actor, id: i64, input: &Map<String, J>, matched: Option<&str>) -> Result<IncomingDoc> {
    let d = get(db, id).await?;
    if d.status != NEW {
        return Err(conflict(format!("Eingangsbeleg {} ist {}: nur neue Belege sind änderbar (Korrektur per Storno)", d.belegnr, d.status)));
    }
    let mut f = Form::of(&d);
    apply(&mut f, input)?;
    if f.belegtyp != d.belegtyp && d.format.as_deref().is_some_and(|x| EINVOICE_FORMATS.contains(&x)) && d.belegtyp.is_some() {
        return Err(invalid(format!("Belegtyp {} steht in der E-Rechnung und ist nicht änderbar", d.belegtyp.as_deref().unwrap_or(""))));
    }
    if f.bezug_id == Some(id) {
        return Err(invalid(format!("Eingangsbeleg {}: eine Gutschrift kann sich nicht auf sich selbst beziehen", d.belegnr)));
    }
    if f.adr_id != d.adr_id {
        f.zuordnung = f.adr_id.map(|_| matched.unwrap_or(MATCH_MANUAL).to_string());
    }
    if let (Some(neu), Some(alt)) = (f.eingang_am, d.eingang_am) {
        if neu.year() != alt.year() {
            return Err(invalid(format!(
                "Eingangsdatum {} liegt nicht im Jahr der Belegnummer {} – den Beleg verwerfen und im richtigen Jahr neu erfassen",
                super::einvoice::de_date(neu),
                d.belegnr
            )));
        }
    }
    let refresh = input.contains_key("adr_id") && f.adr_id != d.adr_id && !input.contains_key("lieferant_name");
    let ustid = given_ustid(input, &f);
    if refresh {
        // another address: its VAT id, also when it has none
        f.lieferant_ustidnr = None;
    }
    check_form(db, &mut f, refresh).await?;
    if let Some(u) = ustid {
        f.lieferant_ustidnr = u;
    }
    if d.art.is_some() {
        own_fixed(&d, &mut f)?;
    }
    if let Some(a) = f.adr_id {
        ensure_creditor(db, actor, a).await?;
    }
    let mut tx = db.begin(&actor.user).await?;
    let st = tx.scalar(&format!("SELECT Status FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(id)]).await?.to_text().unwrap_or_default();
    if st != NEW {
        return Err(conflict(format!("Eingangsbeleg {} ist inzwischen {st}", d.belegnr)));
    }
    let m = decimal::param(Scale::Money);
    let date_v = |d: Option<NaiveDate>| d.map(Value::Date).unwrap_or(Value::NullOf(ColKind::Date));
    let money_v = |d: Option<Decimal>| d.map(dval).unwrap_or(Value::Null);
    let t = |s: &Option<String>| s.as_deref().map(opt_text).unwrap_or(Value::Null);
    let private = f.zahlungsart.as_deref() == Some(PRIVATE);
    let zahlungsart = if private { None } else { f.zahlungsart.clone() };
    let pset = match (private, has_private(&tx.schema)) {
        (true, false) => return Err(conflict("Zahlungsart privat braucht die ElagER-Erweiterung v37")),
        (true, true) => ", Zahlung_Privat = 1",
        (false, true) => ", Zahlung_Privat = NULL",
        (false, false) => "",
    };
    // v39: the original of a credit note (checked in check_form)
    let (rset, mut rval) = match has_reference(&tx.schema) {
        true => (", Bezug_ID = ?".to_string(), vec![opt_int(f.bezug_id)]),
        false => (String::new(), vec![]),
    };
    // v43: the supplier's order number
    let rset = match has_order_ref(&tx.schema) {
        true => {
            rval.push(t(&f.lieferant_auftrag));
            format!("{rset}, Lieferant_Auftrag = ?")
        }
        false => rset,
    };
    tx.execute_owned(
        &format!(
            "UPDATE {TABLE} SET Adr_ID = ?, Lieferant_Name = ?, Lieferant_Anschrift = ?, Lieferant_UStIdNr = ?, Lieferant_IBAN = ?, Fremd_Belegnr = ?, \
             Belegdatum = ?, Eingang_Am = ?, Faellig = ?, Brutto = {m}, Netto_19 = {m}, USt_19 = {m}, Netto_7 = {m}, USt_7 = {m}, Netto_0 = {m}, \
             Buchungsfall = ?, Text = ?, Zahlungsart = ?, Bezahlt_Am = ?, Zahlungskonto_ID = ?, Bestellung_ID = ?, Projekt_ID = ?, Bemerkung = ?, Zuordnung = ?, Belegtyp = ?{pset}{rset} WHERE ID = ?"
        ),
        vec![
            opt_int(f.adr_id),
            t(&f.lieferant_name),
            t(&f.lieferant_anschrift),
            t(&f.lieferant_ustidnr),
            t(&f.lieferant_iban),
            t(&f.fremd_belegnr),
            date_v(f.belegdatum),
            Value::Date(f.eingang_am.or(d.eingang_am).unwrap_or_else(super::today)),
            date_v(f.faellig),
            money_v(f.brutto),
            money_v(f.netto_19),
            money_v(f.ust_19),
            money_v(f.netto_7),
            money_v(f.ust_7),
            money_v(f.netto_0),
            t(&f.buchungsfall),
            t(&f.text),
            t(&zahlungsart),
            date_v(f.bezahlt_am),
            opt_int(f.zahlungskonto_id),
            opt_int(f.bestellung_id),
            opt_int(f.projekt_id),
            t(&f.bemerkung),
            t(&f.zuordnung),
            t(&f.belegtyp),
        ]
        .into_iter()
        .chain(rval)
        .chain([Value::Int(id)])
        .collect(),
    )
    .await?;
    // another supplier: prepayments assigned to the document (v49) belong to the old one – no longer assigned
    let mut released = None;
    if f.adr_id != d.adr_id {
        let mine: Vec<&super::prepayment::Prepayment> = d.vorkasse.iter().filter(|p| p.eingangsbeleg_id == Some(id) && p.storno_id.is_none()).collect();
        if !mine.is_empty() {
            tx.execute(&format!("UPDATE {} SET Eingangsbeleg_ID = NULL WHERE Eingangsbeleg_ID = ? AND Storno_ID IS NULL", super::prepayment::TABLE), &[Value::Int(id)]).await?;
            released = Some(format!(
                "Anderer Lieferant: die Vorkasse des bisherigen Lieferanten ist {} nicht mehr zugeordnet und bleibt offen ({})",
                d.belegnr,
                mine.iter().map(|p| format!("{} vom {}", journal::money(p.betrag), p.am.map(super::einvoice::de_date).unwrap_or_default())).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    tx.commit().await?;
    let mut out = get(db, id).await?;
    if let Some(w) = released {
        tracing::info!("{w}");
        out.warnungen.insert(0, w);
    }
    Ok(out)
}

/// An own receipt or contribution (`d.art`): what its PDF shows stays – the
/// state after [`check_form`] (`f`) must equal the stored one in partner,
/// payment, booking case, project, date, amounts and note (the reason).
/// The one exception: an own receipt made out to a free name gets an address
/// whose name is that name (case and blanks aside); the name of the PDF stays.
/// Anything else: discard the document and create it anew.
fn own_fixed(d: &IncomingDoc, f: &mut Form) -> Result<()> {
    let before = Form::of(d);
    let renew = "– den Beleg verwerfen und neu erstellen";
    if d.art.as_deref() == Some(KIND_OWN) && before.adr_id.is_none() && f.adr_id.is_some() {
        let norm = |s: &Option<String>| s.as_deref().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        if norm(&f.lieferant_name) != norm(&before.lieferant_name) {
            return Err(conflict(format!(
                "{}: die Adresse „{}“ passt nicht zum Namen im PDF „{}“ {renew}",
                d.belegnr,
                f.lieferant_name.as_deref().unwrap_or(""),
                before.lieferant_name.as_deref().unwrap_or("")
            )));
        }
        f.lieferant_name = before.lieferant_name.clone();
    } else if f.adr_id != before.adr_id {
        return Err(conflict(format!("{}: der Lieferant steht im PDF des Belegs und ist nicht änderbar {renew}", d.belegnr)));
    }
    let fixed = [
        ("lieferant_name", f.lieferant_name != before.lieferant_name),
        ("zahlungsart", f.zahlungsart != before.zahlungsart),
        ("bezahlt_am", f.bezahlt_am != before.bezahlt_am),
        ("buchungsfall", f.buchungsfall != before.buchungsfall),
        ("projekt_id", f.projekt_id != before.projekt_id),
        ("belegdatum", f.belegdatum != before.belegdatum),
        ("brutto", f.brutto != before.brutto),
        ("netto/USt", (f.netto_19, f.ust_19, f.netto_7, f.ust_7, f.netto_0) != (before.netto_19, before.ust_19, before.netto_7, before.ust_7, before.netto_0)),
        ("bemerkung", f.bemerkung != before.bemerkung),
    ];
    if let Some((k, _)) = fixed.iter().find(|x| x.1) {
        return Err(conflict(format!("{}: „{k}“ steht im PDF des Belegs und ist nicht änderbar {renew}", d.belegnr)));
    }
    Ok(())
}

/// Discards a document that is `neu` (status verworfen; its number stays used).
pub async fn discard(db: &Db, actor: &Actor, id: i64) -> Result<IncomingDoc> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    let r = tx
        .query_one(&format!("SELECT Belegnr, Status FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Eingangsbeleg {id} nicht gefunden")))?;
    let (nr, st) = (text(&r, "belegnr"), text(&r, "status"));
    if st != NEW {
        return Err(conflict(format!("Eingangsbeleg {nr} ist {st}: nur neue Belege lassen sich verwerfen (gebuchte per Storno)")));
    }
    tx.execute(&format!("UPDATE {TABLE} SET Status = 'verworfen' WHERE ID = ?"), &[Value::Int(id)]).await?;
    // prepayments assigned to it (v49) are open again for the next document
    let d = IncomingDoc { id, belegnr: nr.clone(), ..Default::default() };
    if let Some(n) = super::prepayment::on_doc_cancel_tx(&mut tx, actor, &d).await? {
        tracing::info!("{n}");
    }
    tx.commit().await?;
    tracing::info!("Eingangsbeleg {nr} verworfen ({})", actor.user);
    get(db, id).await
}

// ---------------------------------------------------------------------------
// Release, payment, reversal
// ---------------------------------------------------------------------------

/// What a release will book (shown before asking).
#[derive(Debug, Clone, Serialize)]
pub struct ReleasePlan {
    pub eingangsbeleg_id: i64,
    pub belegnr: String,
    pub kontenrahmen: String,
    pub belegdatum: NaiveDate,
    pub soll_konto: String,
    pub haben_konto: String,
    pub buchungsfall: String,
    pub gegen_buchungsfall: String,
    pub betrag: Decimal,
    pub kreditor_nr: Option<i64>,
    pub text: String,
    /// a credit note: `soll_konto` is the payables (or money) account,
    /// `haben_konto` the expense account (`buchungsfall`)
    pub gutschrift: bool,
    /// what to check before releasing (see [`IncomingDoc::warnungen`])
    pub warnungen: Vec<String>,
    /// goods received not invoiced: what the release clears on WE/RE (a
    /// document with a purchase order whose receipts were booked, v43)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub we_re: Option<we_re::ReleaseClearing>,
    /// a fixed asset (case `anlage`, v47): the entry of the asset register
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anlage: Option<super::fixedassets::AssetPlan>,
    /// prepayments (Vorkasse, v49) the release reclassifies (Verbindlichkeiten
    /// an Geleistete Anzahlungen), and further open ones of the supplier
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vorkasse: Option<super::prepayment::ReleaseClearing>,
}

/// Options of a release.
#[derive(Debug, Default, Clone, serde::Deserialize)]
pub struct ReleaseOptions {
    /// the last invoice of its purchase order: what is left open on WE/RE of
    /// the order is cleared against the document's booking case
    #[serde(default)]
    pub schlussrechnung: bool,
    /// goods received not invoiced: the receipts (stock movements) this
    /// document clears, chosen by the user; without: by purchase order, else
    /// by the supplier's order number (`lieferant_auftrag`)
    #[serde(default, deserialize_with = "id_list")]
    pub bewegungen: Option<Vec<i64>>,
    /// a fixed asset (case `anlage`): its name in the asset register
    /// (default the document's text, else its first line, else supplier and number)
    #[serde(default)]
    pub anlage_bezeichnung: Option<String>,
    /// a fixed asset: the depreciation method (default and for now the only
    /// one: `digital_1j`, digital asset with a useful life of one year)
    #[serde(default)]
    pub afa_methode: Option<String>,
    /// prepayments (Vorkasse, v49) to reclassify, chosen by the user (an empty
    /// list: none); without: those assigned to the document and the open ones
    /// of the supplier with its purchase order or order number
    #[serde(default, deserialize_with = "id_list")]
    pub anzahlungen: Option<Vec<i64>>,
}

/// A list of ids as JSON array or as text `1,2,3` (query string).
pub(crate) fn id_list<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Vec<i64>>, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum L {
        Ids(Vec<i64>),
        Text(String),
    }
    match <Option<L> as serde::Deserialize>::deserialize(d)? {
        None => Ok(None),
        Some(L::Ids(v)) => Ok(Some(v)),
        Some(L::Text(t)) => t
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<i64>().map_err(|_| serde::de::Error::custom(format!("ID-Liste: Zahl erwartet statt „{s}“"))))
            .collect::<std::result::Result<Vec<_>, _>>()
            .map(Some),
    }
}

pub(crate) fn booking_text_of(d: &IncomingDoc) -> String {
    let mut t = d.belegnr.clone();
    if let Some(n) = d.lieferant_name.as_deref() {
        t.push(' ');
        t.push_str(n);
    }
    if let Some(n) = d.fremd_belegnr.as_deref() {
        t.push(' ');
        t.push_str(n);
    }
    t
}

/// Checks a document for its release and works out the booking (no write).
async fn plan_tx(tx: &mut Tx, d: &IncomingDoc, o: &ReleaseOptions) -> Result<ReleasePlan> {
    let nr = &d.belegnr;
    if d.status != NEW {
        return Err(conflict(format!("Eingangsbeleg {nr} ist {}: nur neue Belege lassen sich freigeben", d.status)));
    }
    let adr = d.adr_id.ok_or_else(|| invalid(format!("Eingangsbeleg {nr}: Lieferant (Adresse) fehlt")))?;
    let datum = d.belegdatum.ok_or_else(|| invalid(format!("Eingangsbeleg {nr}: Belegdatum fehlt")))?;
    let brutto = d.brutto.filter(|b| *b > Decimal::ZERO).ok_or_else(|| invalid(format!("Eingangsbeleg {nr}: Bruttobetrag fehlt oder ist 0")))?;
    let case = check_case(d.buchungsfall.as_deref().ok_or_else(|| invalid(format!("Eingangsbeleg {nr}: Buchungsfall (Aufwandskonto) fehlt")))?)?;
    let today = super::today();
    if datum > today {
        return Err(invalid(format!("Belegdatum {} liegt in der Zukunft", super::einvoice::de_date(datum))));
    }
    if d.waehrung != "EUR" {
        return Err(invalid(format!("Eingangsbeleg {nr}: nur Euro wird gebucht")));
    }
    if d.gutschrift && case == ASSET {
        return Err(invalid(format!(
            "Eingangsbeleg {nr}: eine Gutschrift zu einer Anlage ist ein Abgang bzw. eine Minderung der Anschaffungskosten – noch nicht umgesetzt, Steuerberater fragen"
        )));
    }
    if d.gutschrift {
        check_credit(tx, d, brutto).await?;
    }
    let parts = [d.netto_19, d.ust_19, d.netto_7, d.ust_7, d.netto_0];
    if parts.iter().any(Option::is_some) {
        let sum: Decimal = parts.iter().map(|x| x.unwrap_or_default()).sum();
        if sum != brutto {
            return Err(invalid(format!(
                "Eingangsbeleg {nr}: Netto und USt je Satz ergeben {}, der Bruttobetrag ist {} – Beträge prüfen",
                journal::money(sum),
                journal::money(brutto)
            )));
        }
    }
    if case == GWG && !d.gutschrift {
        let netto: Decimal = if parts.iter().any(Option::is_some) { [d.netto_19, d.netto_7, d.netto_0].iter().map(|x| x.unwrap_or_default()).sum() } else { brutto };
        if netto > Decimal::from(GWG_LIMIT) {
            return Err(invalid(format!(
                "Eingangsbeleg {nr}: {} netto liegt über der GWG-Grenze von {GWG_LIMIT} € – als Anlagevermögen buchen (Buchungsfall {ASSET}, AfA dann mit „AfA buchen“); ob es ein digitales Wirtschaftsgut ist: Steuerberater fragen",
                journal::money(netto)
            )));
        }
    }
    let c = sales_company::valid_on_tx(tx, datum, false).await?.ok_or_else(|| sales_company::none_on(datum))?;
    if !c.kleinunternehmer {
        return Err(invalid(
            "Regelbesteuerung: Eingangsbelege mit Vorsteuer bucht ElagER noch nicht (Vorsteuer je Satz ist vorbereitet, aber nicht freigegeben) – der Beleg bleibt neu",
        ));
    }
    if let Some(f) = d.fremd_belegnr.as_deref() {
        let dup = tx
            .query_one(
                &format!("SELECT Belegnr FROM {TABLE} WHERE Adr_ID = ? AND Fremd_Belegnr = ? AND Status = 'freigegeben' AND ID <> ?"),
                &[Value::Int(adr), Value::Text(f.into()), Value::Int(d.id)],
            )
            .await?;
        if let Some(r) = dup {
            return Err(conflict(format!("Rechnung {f} dieses Lieferanten ist schon als {} gebucht – doppelt? Den neuen Beleg verwerfen", text(&r, "belegnr"))));
        }
    }
    if case == ASSET {
        if o.schlussrechnung || o.bewegungen.as_ref().is_some_and(|b| !b.is_empty()) {
            return Err(invalid(format!("Eingangsbeleg {nr}: eine Anlage verrechnet keine Wareneingänge (WE/RE)")));
        }
    }
    if d.art.as_deref() == Some(KIND_DEPOSIT) && d.zahlungsart.as_deref() != Some(PRIVATE) {
        return Err(invalid(format!("Eingangsbeleg {nr}: ein Einlagebeleg wird an Privateinlagen gebucht (Zahlungsart privat)")));
    }
    let acc = Accounts::on(tx, datum).await?;
    let (gegen, belegdatum) = match d.zahlungsart.as_deref() {
        None => (PAYABLES.to_string(), datum),
        Some(z) => {
            // privately paid: the document date unless a date was set
            let am = match z {
                PRIVATE => d.bezahlt_am.or(Some(datum)),
                _ => d.bezahlt_am,
            };
            let am = am.ok_or_else(|| invalid(format!("Eingangsbeleg {nr}: bezahlt per {z}, aber ohne Zahlungsdatum")))?;
            if am > today {
                return Err(invalid(format!("Zahlungsdatum {} liegt in der Zukunft", super::einvoice::de_date(am))));
            }
            match z {
                // the owner paid with private money: expense to private deposit (no payable, no payment)
                PRIVATE => (PRIVATE_DEPOSIT.to_string(), am),
                _ => (journal::payment_account(Some(z))?.to_string(), am),
            }
        }
    };
    let kreditor = tx.scalar(&format!("SELECT Kreditor_Nr FROM {CREDITORS} WHERE Adr_ID = ?"), &[Value::Int(adr)]).await?.as_i64();
    // a credit note the other way round: payables (or the refund's money account) to expense
    // paid by bank at the release: the account of that own bank account (J4)
    let gegen_konto = if gegen == BANK { acc.payment(BANK, journal::own_bank_account(tx, d.zahlungskonto_id).await?)? } else { acc.get(&gegen)? };
    let (soll_konto, haben_konto) = match d.gutschrift {
        false => (acc.get(&case)?, gegen_konto),
        true => (gegen_konto, acc.get(&case)?),
    };
    let mut we_re = we_re::plan_release(tx, d, &acc.chart, brutto, o.schlussrechnung, o.bewegungen.as_deref()).await?;
    let mut anlage = None;
    if case == ASSET {
        // a fixed asset books its whole amount on the asset account: goods received of
        // its purchase order would stay on WE/RE – refused instead of left open silently
        if we_re.as_ref().is_some_and(|c| !c.positionen.is_empty()) {
            return Err(invalid(format!(
                "Eingangsbeleg {nr}: zur Bestellung sind Wareneingänge auf WE/RE gebucht – eine Anlage verrechnet sie nicht. Zuerst den Wareneingang zurücknehmen oder einen anderen Buchungsfall wählen"
            )));
        }
        we_re = None;
        anlage = Some(super::fixedassets::plan_release(o.anlage_bezeichnung.as_deref(), &asset_name_of(d), datum, brutto, o.afa_methode.as_deref(), &tx.schema)?);
    }
    // prepayments (v49): only a document released unpaid takes them (the plan refuses the rest)
    let vorkasse = Box::pin(super::prepayment::plan_release(tx, d, &acc.chart, brutto, o.anzahlungen.as_deref(), case == ASSET, belegdatum)).await?;
    Ok(ReleasePlan {
        eingangsbeleg_id: d.id,
        belegnr: nr.clone(),
        kontenrahmen: acc.chart.clone(),
        belegdatum,
        soll_konto,
        haben_konto,
        gutschrift: d.gutschrift,
        buchungsfall: case,
        gegen_buchungsfall: gegen,
        betrag: brutto,
        kreditor_nr: kreditor,
        text: booking_text_of(d),
        warnungen: {
            let mut w = warnings_tx(tx, d).await?;
            // B1: a late document in a locked month is booked in the first open one
            if let Some(on) = journal::shifted_date(tx, datum).await? {
                w.push(format!(
                    "Belegdatum {} liegt in einer festgeschriebenen Periode: gebucht wird zum {} (Buchungstext „{}“)",
                    super::einvoice::de_date(datum),
                    super::einvoice::de_date(on),
                    journal::late_note(datum)
                ));
            }
            if let Some(c) = &we_re {
                w.extend(c.hinweise.iter().cloned());
            }
            if let Some(c) = &vorkasse {
                w.extend(c.hinweise.iter().cloned());
            }
            w
        },
        we_re,
        anlage,
        vorkasse,
    })
}

/// The default name of a fixed asset: the document's text, else the first
/// line of an own receipt or contribution, else supplier and number.
fn asset_name_of(d: &IncomingDoc) -> String {
    let text = d.text.as_deref().map(str::trim).filter(|t| !t.is_empty());
    let lines = d.positionen.as_ref().and_then(J::as_array);
    let first = lines.and_then(|l| l.first()).and_then(|p| p.get("bezeichnung")).and_then(J::as_str).map(str::trim).filter(|t| !t.is_empty()).map(|first| {
        match lines.map(|l| l.len()).unwrap_or(0) > 1 {
            true => format!("{first} u. a."),
            false => first.to_string(),
        }
    });
    // an own receipt or contribution names its goods in the lines (its text is a generic title)
    let named = match d.art.is_some() {
        true => first.or(text.map(str::to_string)),
        false => text.map(str::to_string).or(first),
    };
    named.unwrap_or_else(|| booking_text_of(d))
}

/// What the release of document `id` would book (nothing written).
#[cfg(test)]
pub async fn release_plan(db: &Db, id: i64) -> Result<ReleasePlan> {
    release_plan_with(db, id, &ReleaseOptions::default()).await
}

/// [`release_plan`] with options (final invoice).
pub async fn release_plan_with(db: &Db, id: i64, o: &ReleaseOptions) -> Result<ReleasePlan> {
    let d = get(db, id).await?;
    let mut tx = db.begin_read().await?;
    plan_tx(&mut tx, &d, o).await
}

/// Result of a booking action.
#[derive(Debug, Clone, Serialize)]
pub struct Booked {
    pub eingangsbeleg_id: i64,
    pub status: String,
    /// open payable afterwards
    pub saldo: Option<Decimal>,
    pub buchungen: Vec<String>,
    /// what to check afterwards (a refund left without its payment, credit notes on a cancelled document)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnungen: Vec<String>,
}

/// Releases document `id`: books it (expense to payables, or to bank, cash
/// or PayPal when already paid) and locks it. Explicit only.
#[cfg(test)]
pub async fn release(db: &Db, actor: &Actor, id: i64) -> Result<Booked> {
    release_with(db, actor, id, &ReleaseOptions::default()).await
}

/// [`release`] with options: a document with a purchase order clears the open
/// receipts of the order on WE/RE first (`domain::we_re`), the rest goes to its
/// booking case; a final invoice also clears what is left open of the order.
pub async fn release_with(db: &Db, actor: &Actor, id: i64, o: &ReleaseOptions) -> Result<Booked> {
    // the creditor number in its own transaction (retried on a clash); the
    // document itself is read again below under the row lock
    let first = get(db, id).await?;
    if let Some(a) = first.adr_id.filter(|_| first.status == NEW) {
        ensure_creditor(db, actor, a).await?;
    }
    // the whole transaction again after a deadlock (number range, see `sales::next_number`)
    let nr = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let (d, _) = locked(&mut tx, id).await?;
        if let Some(a) = d.adr_id.filter(|a| Some(*a) != first.adr_id) {
            return Err(conflict(format!("Eingangsbeleg {}: Lieferant wurde inzwischen geändert (Adresse {a}) – bitte erneut freigeben", d.belegnr)));
        }
        // receipts, releases and cancellations of one purchase order and one
        // supplier one at a time (lock order: document → purchase order → supplier)
        if let Some(b) = d.bestellung_id {
            we_re::lock_order(&mut tx, b).await?;
        }
        if let Some(a) = d.adr_id.filter(|_| we_re::available(&tx.schema)) {
            we_re::lock_supplier(&mut tx, a).await?;
        }
        let plan = plan_tx(&mut tx, &d, o).await?;
        let bank = match d.zahlungsart.as_deref() {
            Some(BANK) => journal::own_bank_account(&mut tx, d.zahlungskonto_id).await?,
            _ => None,
        };
        let clearing = plan.we_re.clone().filter(|c| !c.positionen.is_empty());
        let mut nrs = Vec::new();
        // first the clearing (its credit is the payables account of the document)
        if let Some(c) = &clearing {
            for x in c.positionen.iter().filter(|x| x.verrechnet > Decimal::ZERO) {
                // a credit note: payables (or the money refunded) to WE/RE
                let (soll, haben) = match plan.gutschrift {
                    true => (plan.soll_konto.clone(), x.konto.clone()),
                    false => (x.konto.clone(), plan.haben_konto.clone()),
                };
                let p = Post {
                    belegdatum: plan.belegdatum,
                    soll,
                    haben,
                    kontenrahmen: plan.kontenrahmen.clone(),
                    betrag: x.verrechnet,
                    buchungsfall: we_re::CASE.into(),
                    belegart: if plan.gutschrift { journal::KIND_CREDIT } else { journal::KIND_INVOICE },
                    belegnr: d.belegnr.clone(),
                    rechnung_id: None,
                    adr_id: d.adr_id,
                    bankkonto_id: bank,
                    gegen_bankkonto_id: None,
                    storno_von_id: None,
                    text: plan.text.clone(),
                    eingangsbeleg_id: Some(id),
                    projekt_id: None,
                    bewegung_id: Some(x.bewegung_id),
                };
                nrs.push(journal::post(&mut tx, actor, &p).await?);
            }
        }
        let rest = clearing.as_ref().map(|c| plan.betrag - c.verrechnet).unwrap_or(plan.betrag);
        let p = Post {
            belegdatum: plan.belegdatum,
            soll: plan.soll_konto.clone(),
            haben: plan.haben_konto.clone(),
            kontenrahmen: plan.kontenrahmen.clone(),
            betrag: rest,
            buchungsfall: plan.buchungsfall.clone(),
            belegart: if plan.gutschrift { journal::KIND_CREDIT } else { journal::KIND_INVOICE },
            belegnr: d.belegnr.clone(),
            rechnung_id: None,
            adr_id: d.adr_id,
            bankkonto_id: bank,
            gegen_bankkonto_id: None,
            storno_von_id: None,
            text: plan.text.clone(),
            eingangsbeleg_id: Some(id),
            projekt_id: None,
            bewegung_id: None,
        };
        let mut main_nr = None;
        if rest > Decimal::ZERO {
            let n = journal::post(&mut tx, actor, &p).await?;
            main_nr = Some(n.clone());
            nrs.push(n);
        }
        // a fixed asset: its entry in the asset register, in the same transaction,
        // with the journal date of the asset booking (the depreciation year follows it)
        if let Some(a) = &plan.anlage {
            let n = main_nr.as_deref().ok_or_else(|| anyhow!("Eingangsbeleg {}: keine Buchung auf das Anlagekonto", d.belegnr))?;
            super::fixedassets::insert_tx(&mut tx, a, id, &plan.kontenrahmen, &plan.soll_konto, n).await?;
        }
        // final invoice: the rest of the order against the booking case
        if let Some(c) = &clearing {
            for x in c.positionen.iter().filter(|x| x.ausgeglichen > Decimal::ZERO) {
                let p = Post {
                    belegdatum: plan.belegdatum,
                    soll: x.konto.clone(),
                    haben: plan.soll_konto.clone(),
                    kontenrahmen: plan.kontenrahmen.clone(),
                    betrag: x.ausgeglichen,
                    buchungsfall: we_re::ADJUST.into(),
                    belegart: journal::KIND_INVOICE,
                    belegnr: d.belegnr.clone(),
                    rechnung_id: None,
                    adr_id: d.adr_id,
                    bankkonto_id: None,
                    gegen_bankkonto_id: None,
                    storno_von_id: None,
                    text: format!("WE/RE-Ausgleich {}", plan.text),
                    eingangsbeleg_id: Some(id),
                    projekt_id: None,
                    bewegung_id: Some(x.bewegung_id),
                };
                nrs.push(journal::post(&mut tx, actor, &p).await?);
            }
        }
        // prepayments (v49): Verbindlichkeiten an Geleistete Anzahlungen, dated the release
        let mut notes = clearing.as_ref().map(|c| c.hinweise.clone()).unwrap_or_default();
        // and every assignment to this document ends (a prepayment not taken stays open, with a warning)
        let (n, w) = Box::pin(super::prepayment::release_tx(&mut tx, actor, &d, plan.vorkasse.as_ref(), &plan.haben_konto, plan.belegdatum)).await?;
        nrs.extend(n);
        if let Some(c) = plan.vorkasse.as_ref().filter(|c| !c.anzahlungen.is_empty()) {
            notes.extend(c.hinweise.iter().cloned());
        }
        notes.extend(w);
        // the final invoice is remembered: receipts after it clear their rest too
        let fin = if o.schlussrechnung && !plan.gutschrift && has_order_ref(&tx.schema) { ", Schlussrechnung = 1" } else { "" };
        tx.execute_owned(
            &format!("UPDATE {TABLE} SET Status = 'freigegeben', Freigegeben_Am = ?, Freigegeben_Von = ?{fin} WHERE ID = ?"),
            vec![Value::DateTime(crate::db::value::now()), opt_text(&actor.user), Value::Int(id)],
        )
        .await?;
        tx.commit().await?;
        tracing::info!("Eingangsbeleg {} freigegeben und gebucht ({}, {})", d.belegnr, nrs.join(", "), actor.user);
        Ok((nrs, notes))
    })
    .await?;
    let (nrs, warnungen) = nr;
    let after = get(db, id).await?;
    Ok(Booked { eingangsbeleg_id: id, status: after.status, saldo: after.saldo, buchungen: nrs, warnungen })
}

/// A payment of an open document.
#[derive(Debug, Default, Clone, serde::Deserialize)]
pub struct PaymentInput {
    /// default today
    pub am: Option<NaiveDate>,
    /// default the open balance
    pub betrag: Option<Decimal>,
    /// bank (default), kasse or paypal
    pub konto: Option<String>,
    /// own bank account (bank only); default the standard account
    pub bankkonto_id: Option<i64>,
    /// fee of this payment (bank or PayPal)
    pub gebuehr: Option<Decimal>,
    /// pay more than is open (open point 14): the rest is a credit with the
    /// supplier; only when asked for explicitly
    #[serde(default)]
    pub ueberzahlung: bool,
    /// booking text of the payment (at most 60 characters, DATEV); default
    /// "Zahlung <number> <supplier> <their number>"
    #[serde(default)]
    pub text: Option<String>,
}

/// The booking text of a payment: the one given (trimmed, at most
/// `journal::TEXT_MAX` characters), else the standard text.
fn payment_text(given: Option<&str>, d: &IncomingDoc) -> Result<String> {
    match given.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) if t.chars().count() > journal::TEXT_MAX => Err(invalid(format!("Buchungstext ist zu lang ({} Zeichen, höchstens {})", t.chars().count(), journal::TEXT_MAX))),
        Some(t) => Ok(t.to_string()),
        None => Ok(format!("Zahlung {}", booking_text_of(d))),
    }
}

/// Locks document `id` and reads it with its bookings (in `tx`).
pub(crate) async fn locked(tx: &mut Tx, id: i64) -> Result<(IncomingDoc, Vec<Booking>)> {
    tx.query_one(&format!("SELECT ID FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Eingangsbeleg {id} nicht gefunden")))?;
    let r = tx.query_one(&format!("{} WHERE e.ID = ?", select_for(tx.backend, &tx.schema)), &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Eingangsbeleg {id} nicht gefunden")))?;
    let d = doc_of(&r)?;
    let rows = rows_of(tx, id).await?;
    Ok((d, rows))
}

/// Books a payment of a released, open document: payables to bank, cash or
/// PayPal, optional fee; never more than is open.
pub async fn record_payment(db: &Db, actor: &Actor, id: i64, p: &PaymentInput) -> Result<Booked> {
    require(&*db.schema().await)?;
    let r = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let r = record_payment_tx(&mut tx, actor, id, p).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await?;
    tracing::info!("Zahlung zu Eingangsbeleg {id} gebucht ({}): {}", actor.user, r.buchungen.join(", "));
    Ok(r)
}

/// [`record_payment`] in the caller's transaction (bank reconciliation); not committed.
pub(crate) async fn record_payment_tx(tx: &mut Tx, actor: &Actor, id: i64, p: &PaymentInput) -> Result<Booked> {
    require(&tx.schema)?;
    let (d, rows) = locked(tx, id).await?;
    let nr = d.belegnr.clone();
    if d.status != RELEASED {
        return Err(conflict(format!("Eingangsbeleg {nr} ist {}: Zahlung nur für freigegebene Belege", d.status)));
    }
    if d.gutschrift {
        return Err(conflict(format!("Eingangsbeleg {nr} ist eine Gutschrift: keine Zahlung – das Geld des Lieferanten über „Erstattung erhalten“ buchen")));
    }
    let v = payable_of(&rows, d.zahlungsart.is_some()).ok_or_else(|| conflict(format!("Eingangsbeleg {nr} wurde bei der Freigabe schon als bezahlt gebucht")))?;
    let open = balance(&rows, &v);
    let today = super::today();
    let am = p.am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Zahlungsdatum {} liegt in der Zukunft", super::einvoice::de_date(am))));
    }
    // a payment before the document date is a prepayment (Vorkasse: paid with
    // the order, invoiced on delivery): Geleistete Anzahlungen an Geld on its
    // own date, reclassified at once against the payables (v49, user
    // 20.12.2026); a date in a locked month moves to the first open one
    // (`journal::post`). Without v49 (read-only older database) as before.
    if d.belegdatum.is_some_and(|b| am < b) && super::prepayment::available(&tx.schema) {
        let input = super::prepayment::Input {
            eingangsbeleg_id: Some(id),
            am: Some(am),
            betrag: p.betrag,
            konto: p.konto.clone(),
            bankkonto_id: p.bankkonto_id,
            gebuehr: p.gebuehr,
            text: p.text.clone(),
            ueberzahlung: p.ueberzahlung,
            ..Default::default()
        };
        let r = Box::pin(super::prepayment::record_tx(tx, actor, &input)).await?;
        return Ok(Booked { eingangsbeleg_id: id, status: RELEASED.into(), saldo: r.saldo, buchungen: r.buchungen, warnungen: r.warnungen });
    }
    let text = payment_text(p.text.as_deref(), &d)?;
    let own = journal::payment_account(p.konto.as_deref())?;
    let gebuehr = journal::positive(p.gebuehr, "Gebühr")?;
    if own == CASH && gebuehr.is_some() {
        return Err(invalid("Gebühren gibt es nur bei Zahlung per Bank oder PayPal, nicht bar"));
    }
    if own != BANK && p.bankkonto_id.is_some() {
        return Err(invalid("Bankkonto nur bei Zahlung per Bank angeben"));
    }
    let betrag = match journal::positive(p.betrag, "Zahlbetrag")? {
        Some(b) => b,
        None if p.betrag.is_some() => return Err(invalid("Zahlbetrag 0,00 € muss größer als 0 sein")),
        None if open <= Decimal::ZERO => return Err(conflict(format!("Eingangsbeleg {nr} ist bezahlt (offen {})", journal::money(open)))),
        None => open,
    };
    if betrag > open && open <= Decimal::ZERO {
        return Err(conflict(format!("Eingangsbeleg {nr} ist bezahlt (offen {}): keine weitere Zahlung – ein Guthaben über „Erstattung erhalten“ ausgleichen", journal::money(open))));
    }
    if betrag > open && !p.ueberzahlung {
        return Err(invalid(format!(
            "Zahlbetrag {} ist größer als der offene Betrag {} von {nr}: eine Überzahlung (Guthaben beim Lieferanten) nur ausdrücklich (ueberzahlung: true)",
            journal::money(betrag),
            journal::money(open.max(Decimal::ZERO))
        )));
    }
    let chart = rows.iter().find(|b| is_release(b)).map(|b| b.kontenrahmen.clone()).ok_or_else(|| anyhow!("Eingangsbeleg {nr}: Freigabebuchung fehlt"))?;
    let acc = Accounts::of_chart(tx, &chart).await?;
    let bank = if own == BANK { journal::own_bank_account(tx, p.bankkonto_id).await? } else { None };
    if betrag > open {
        tracing::warn!("Überzahlung an den Lieferanten: {} auf {nr} (offen {})", journal::money(betrag), journal::money(open));
    }
    let base = Post {
        belegdatum: am,
        soll: v.clone(),
        haben: acc.payment(own, bank)?,
        kontenrahmen: acc.chart.clone(),
        betrag,
        buchungsfall: own.into(),
        belegart: journal::KIND_PAYMENT,
        belegnr: nr.clone(),
        rechnung_id: None,
        adr_id: d.adr_id,
        bankkonto_id: bank,
        gegen_bankkonto_id: None,
        storno_von_id: None,
        text,
        eingangsbeleg_id: Some(id),
        projekt_id: None,
        bewegung_id: None,
    };
    let fee = gebuehr.map(|g| acc.get(BANK_FEES).map(|k| (g, k))).transpose()?;
    let mut done = vec![journal::post(tx, actor, &base).await?];
    if let Some((g, k)) = fee {
        let f = Post { soll: k, haben: base.haben.clone(), betrag: g, buchungsfall: BANK_FEES.into(), adr_id: None, text: format!("Gebühr Zahlung {nr}"), ..base.clone() };
        done.push(journal::post(tx, actor, &f).await?);
    }
    let rows = rows_of(tx, id).await?;
    let saldo = decimal::fixed(balance(&rows, &v), Scale::Money);
    tracing::debug!("Zahlung {} zu Eingangsbeleg {nr} vorbereitet ({})", journal::money(betrag), actor.user);
    Ok(Booked { eingangsbeleg_id: id, status: RELEASED.into(), saldo: Some(saldo), buchungen: done, warnungen: Vec::new() })
}

/// A refund received from a supplier ("Erstattung erhalten").
#[derive(Debug, Default, Clone, serde::Deserialize)]
pub struct RefundInput {
    /// default today
    pub am: Option<NaiveDate>,
    /// default the whole credit; never more
    pub betrag: Option<Decimal>,
    /// bank (default), kasse or paypal
    pub konto: Option<String>,
    /// own bank account (bank only); default the standard account
    pub bankkonto_id: Option<i64>,
}

/// Books a refund the supplier paid on a released document with a credit
/// (negative balance: a credit note, an over-payment): bank, cash or PayPal
/// to payables, at most the credit, dated `am` (default today; not in the
/// future, not before the document date). Reversed like a payment
/// ([`cancel_payment`]).
pub async fn record_refund(db: &Db, actor: &Actor, id: i64, p: &RefundInput) -> Result<Booked> {
    require(&*db.schema().await)?;
    let r = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let r = record_refund_tx(&mut tx, actor, id, p).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await?;
    tracing::info!("Erstattung zu Eingangsbeleg {id} gebucht ({}): {}", actor.user, r.buchungen.join(", "));
    Ok(r)
}

/// [`record_refund`] in the caller's transaction; not committed.
pub(crate) async fn record_refund_tx(tx: &mut Tx, actor: &Actor, id: i64, p: &RefundInput) -> Result<Booked> {
    require(&tx.schema)?;
    let (d, rows) = locked(tx, id).await?;
    let nr = d.belegnr.clone();
    if d.status != RELEASED {
        return Err(conflict(format!("Eingangsbeleg {nr} ist {}: Erstattung nur für freigegebene Belege", d.status)));
    }
    let v = payable_of(&rows, d.zahlungsart.is_some())
        .ok_or_else(|| conflict(format!("Eingangsbeleg {nr} wurde bei der Freigabe schon als bezahlt bzw. erstattet gebucht: kein Guthaben offen")))?;
    let open = balance(&rows, &v);
    if open >= Decimal::ZERO {
        return Err(conflict(format!("Eingangsbeleg {nr} hat kein Guthaben beim Lieferanten (offen {}): nichts zu erstatten", journal::money(open))));
    }
    let credit = -open;
    let betrag = match journal::positive(p.betrag, "Erstattungsbetrag")? {
        Some(b) => b,
        None if p.betrag.is_some() => return Err(invalid("Erstattungsbetrag 0,00 € muss größer als 0 sein")),
        None => credit,
    };
    if betrag > credit {
        return Err(invalid(format!("Erstattungsbetrag {} ist größer als das Guthaben {} von {nr}", journal::money(betrag), journal::money(credit))));
    }
    let today = super::today();
    let am = p.am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Erstattungsdatum {} liegt in der Zukunft", super::einvoice::de_date(am))));
    }
    if let Some(datum) = d.belegdatum.filter(|b| am < *b) {
        return Err(invalid(format!("Erstattungsdatum {} liegt vor dem Belegdatum {}", super::einvoice::de_date(am), super::einvoice::de_date(datum))));
    }
    // the credit exists from the document's last booking on (release, payment)
    if let Some(last) = rows.iter().filter_map(|b| b.belegdatum).max().filter(|l| am < *l) {
        return Err(invalid(format!("Erstattungsdatum {} liegt vor der letzten Buchung des Belegs vom {}", super::einvoice::de_date(am), super::einvoice::de_date(last))));
    }
    let own = journal::payment_account(p.konto.as_deref())?;
    if own != BANK && p.bankkonto_id.is_some() {
        return Err(invalid("Bankkonto nur bei Erstattung auf die Bank angeben"));
    }
    let chart = rows.iter().find(|b| is_release(b)).map(|b| b.kontenrahmen.clone()).ok_or_else(|| anyhow!("Eingangsbeleg {nr}: Freigabebuchung fehlt"))?;
    let acc = Accounts::of_chart(tx, &chart).await?;
    let bank = if own == BANK { journal::own_bank_account(tx, p.bankkonto_id).await? } else { None };
    let post = Post {
        belegdatum: am,
        soll: acc.payment(own, bank)?,
        haben: v.clone(),
        kontenrahmen: acc.chart.clone(),
        betrag,
        buchungsfall: own.into(),
        belegart: journal::KIND_PAYMENT,
        belegnr: nr.clone(),
        rechnung_id: None,
        adr_id: d.adr_id,
        bankkonto_id: bank,
        gegen_bankkonto_id: None,
        storno_von_id: None,
        text: format!("Erstattung {}", booking_text_of(&d)),
        eingangsbeleg_id: Some(id),
        projekt_id: None,
        bewegung_id: None,
    };
    let done = vec![journal::post(tx, actor, &post).await?];
    let rows = rows_of(tx, id).await?;
    let saldo = decimal::fixed(balance(&rows, &v), Scale::Money);
    tracing::debug!("Erstattung {} zu Eingangsbeleg {nr} vorbereitet ({})", journal::money(betrag), actor.user);
    Ok(Booked { eingangsbeleg_id: id, status: RELEASED.into(), saldo: Some(saldo), buchungen: done, warnungen: Vec::new() })
}

/// Mirror of booking `b` dated `am` (accounts swapped, `Storno_Von_ID`).
fn mirror(b: &Booking, am: NaiveDate, kind: &'static str, text: String) -> Post {
    Post {
        belegdatum: am,
        soll: b.haben_konto.clone(),
        haben: b.soll_konto.clone(),
        kontenrahmen: b.kontenrahmen.clone(),
        betrag: b.betrag,
        buchungsfall: b.buchungsfall.clone(),
        belegart: kind,
        belegnr: b.belegnr.clone().unwrap_or_default(),
        rechnung_id: None,
        adr_id: b.adr_id,
        bankkonto_id: b.bankkonto_id,
        gegen_bankkonto_id: b.gegen_bankkonto_id,
        storno_von_id: Some(b.id),
        text,
        eingangsbeleg_id: b.eingangsbeleg_id,
        projekt_id: b.projekt_id,
        bewegung_id: b.bewegung_id,
    }
}

fn check_reversal_date(am: Option<NaiveDate>, not_before: Option<NaiveDate>, what: &str) -> Result<NaiveDate> {
    let today = super::today();
    let am = am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Stornodatum {} liegt in der Zukunft", super::einvoice::de_date(am))));
    }
    if let Some(n) = not_before.filter(|n| am < *n) {
        return Err(invalid(format!("Stornodatum {} liegt vor {what} {}", super::einvoice::de_date(am), super::einvoice::de_date(n))));
    }
    Ok(am)
}

/// Reverses one payment of a document as a whole (`Zahlungsstorno`): its
/// head booking and the fee booked with it.
pub async fn cancel_payment(db: &Db, actor: &Actor, booking_id: i64, am: Option<NaiveDate>) -> Result<Booked> {
    require(&*db.schema().await)?;
    let r = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let r = cancel_payment_tx(&mut tx, actor, booking_id, am).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await?;
    tracing::info!("Zahlung (Buchung {booking_id}) zu Eingangsbeleg {} storniert ({})", r.eingangsbeleg_id, actor.user);
    for w in &r.warnungen {
        tracing::warn!("{w}");
    }
    Ok(r)
}

/// [`cancel_payment`] in the caller's transaction; not committed.
pub(crate) async fn cancel_payment_tx(tx: &mut Tx, actor: &Actor, booking_id: i64, am: Option<NaiveDate>) -> Result<Booked> {
    require(&tx.schema)?;
    let head = tx
        .query_one(&format!("{} WHERE ID = ?", journal::select_sql(tx.backend, true)), &[Value::Int(booking_id)])
        .await?
        .map(|r| journal::booking_of(&r))
        .transpose()?
        .ok_or_else(|| not_found(format!("Buchung {booking_id} nicht gefunden")))?;
    // a prepayment (Vorkasse, v49): its reclassification takes back that one use,
    // its booking or fee reverses it as a whole
    let pre = match super::prepayment::clearing_by_booking_tx(tx, booking_id).await? {
        Some(c) => Some(Box::pin(super::prepayment::unclear_tx(tx, actor, c, am)).await?),
        None => match super::prepayment::by_booking_tx(tx, booking_id).await? {
            Some(pid) => Some(Box::pin(super::prepayment::cancel_tx(tx, actor, pid, am)).await?),
            None => None,
        },
    };
    if let Some(r) = pre {
        let id = r.eingangsbeleg_id.or(head.eingangsbeleg_id).unwrap_or_default();
        let status = match id {
            0 => String::new(),
            i => locked(tx, i).await?.0.status,
        };
        return Ok(Booked { eingangsbeleg_id: id, status, saldo: r.saldo, buchungen: r.buchungen, warnungen: r.warnungen });
    }
    let id = head.eingangsbeleg_id.ok_or_else(|| invalid(format!("Buchung {} gehört zu keinem Eingangsbeleg", head.buchungsnr)))?;
    let (d, rows) = locked(tx, id).await?;
    let i = rows.iter().position(|b| b.id == booking_id).ok_or_else(|| anyhow!("Buchung {} fehlt beim Beleg", head.buchungsnr))?;
    if !(head.belegart == journal::KIND_PAYMENT && [BANK, CASH, PAYPAL].contains(&head.buchungsfall.as_str())) {
        return Err(invalid(format!("Buchung {} ist keine Zahlung eines Eingangsbelegs – nur ganze Zahlungen sind stornierbar", head.buchungsnr)));
    }
    if rows.iter().any(|b| b.storno_von_id == Some(booking_id)) {
        return Err(conflict(format!("Die Zahlung {} ist schon storniert", head.buchungsnr)));
    }
    let am = check_reversal_date(am, head.belegdatum, "dem Zahlungsdatum")?;
    let mut group = vec![rows[i].clone()];
    group.extend(rows[i + 1..].iter().take_while(|b| b.belegart == journal::KIND_PAYMENT && b.buchungsfall == BANK_FEES).cloned());
    // a refund received credits the payables account
    let what = if payable_account(&rows).is_some_and(|v| head.haben_konto == v) { "Erstattung" } else { "Zahlung" };
    let mut done = Vec::new();
    for b in &group {
        done.push(journal::post(tx, actor, &mirror(b, am, journal::KIND_PAYMENT_CANCEL, format!("Storno {what} {} ({})", b.buchungsnr, d.belegnr))).await?);
    }
    let rows = rows_of(tx, id).await?;
    let saldo = payable_of(&rows, d.zahlungsart.is_some()).map(|v| decimal::fixed(balance(&rows, &v), Scale::Money));
    let mut warnungen = Vec::new();
    if what == "Zahlung" {
        if let Some(r) = refunds_left(&rows) {
            warnungen.push(format!("Zu {} ist eine Erstattung des Lieferanten gebucht ({r}): nach dem Storno dieser Zahlung ist sie ohne Überzahlung – prüfen, ob auch die Erstattung zu stornieren ist", d.belegnr));
        }
    }
    tracing::debug!("Zahlung {} zu Eingangsbeleg {} storniert ({})", head.buchungsnr, d.belegnr, actor.user);
    Ok(Booked { eingangsbeleg_id: id, status: d.status, saldo, buchungen: done, warnungen })
}

/// Cancels a released document: every booking of it not reversed yet is
/// mirrored (release as `Storno`, payments as `Zahlungsstorno`); status
/// `storniert`. For a document captured wrongly – a refund of the supplier
/// is no cancellation.
pub async fn cancel(db: &Db, actor: &Actor, id: i64, am: Option<NaiveDate>) -> Result<Booked> {
    require(&*db.schema().await)?;
    // the whole transaction again after a deadlock (number range, see `sales::next_number`)
    let (done, warnungen) = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let (d, rows) = locked(&mut tx, id).await?;
        if d.status != RELEASED {
            return Err(conflict(format!("Eingangsbeleg {} ist {}: nur freigegebene Belege lassen sich stornieren (neue verwerfen)", d.belegnr, d.status)));
        }
        // WE/RE: a receipt matching this document waits (lock order document → purchase order → supplier)
        if let Some(b) = d.bestellung_id {
            we_re::lock_order(&mut tx, b).await?;
        }
        if let Some(a) = d.adr_id.filter(|_| we_re::available(&tx.schema)) {
            we_re::lock_supplier(&mut tx, a).await?;
        }
        let last = rows.iter().filter_map(|b| b.belegdatum).max();
        let am = check_reversal_date(am, last, "der letzten Buchung vom")?;
        // a fixed asset: refused while depreciation is booked, else the asset is cancelled too
        super::fixedassets::on_cancel_tx(&mut tx, id, &d.belegnr).await?;
        let reversed: Vec<i64> = rows.iter().filter_map(|b| b.storno_von_id).collect();
        let v = payable_account(&rows);
        let mut done = Vec::new();
        for b in rows.iter().filter(|b| b.storno_von_id.is_none() && !reversed.contains(&b.id)) {
            // a refund received credits the payables account
            let what = if b.belegart == journal::KIND_PAYMENT && v.as_deref() == Some(b.haben_konto.as_str()) { "Erstattung" } else { "Zahlung" };
            let (kind, txt) = match b.belegart.as_str() {
                journal::KIND_INVOICE | journal::KIND_CREDIT => (journal::KIND_CANCEL, format!("Storno {}", booking_text_of(&d))),
                _ => (journal::KIND_PAYMENT_CANCEL, format!("Storno {what} {} ({})", b.buchungsnr, d.belegnr)),
            };
            done.push(journal::post(&mut tx, actor, &mirror(b, am, kind, txt)).await?);
        }
        tx.execute(&format!("UPDATE {TABLE} SET Status = ? WHERE ID = ?"), &[Value::Text(CANCELLED.into()), Value::Int(id)]).await?;
        let mut warnungen = credits_on_tx(&mut tx, id).await?.map(|c| format!("Freigegebene Gutschriften beziehen sich auf {} ({c}): sie bleiben gebucht – bei Bedarf einzeln stornieren", d.belegnr)).into_iter().collect::<Vec<_>>();
        // its prepayments (v49): the reclassification was mirrored above, they are open again
        warnungen.extend(super::prepayment::on_doc_cancel_tx(&mut tx, actor, &d).await?);
        tx.commit().await?;
        tracing::info!("Eingangsbeleg {} storniert ({})", d.belegnr, actor.user);
        Ok((done, warnungen))
    })
    .await?;
    let after = get(db, id).await?;
    Ok(Booked { eingangsbeleg_id: id, status: after.status, saldo: after.saldo, buchungen: done, warnungen })
}

#[cfg(test)]
#[path = "incoming_tests.rs"]
pub(crate) mod tests;
