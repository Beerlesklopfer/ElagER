// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Bank reconciliation, phase J4 of `docs/BUCHHALTUNG.md` (tables:
//! `db::ddl_bank`, parsers: `domain::bankimport`).
//!
//! * **Import:** a statement file (CAMT.053/.052, MT940, PayPal CSV) is
//!   stored once (BLOB, SHA-256) with the payment account the user chose
//!   (bank with the own bank account, or PayPal); its lines go into
//!   `elager_bankumsatz`. A line known already – same file again, an
//!   overlapping statement – is not stored twice ([`line_key`]). The
//!   account's IBAN must match the statement's when the file names one.
//! * **Suggestions, never automatic bookings:** for each open line the open
//!   invoices and incoming documents it may settle ([`suggestions`]): a
//!   document number in the purpose first (RE…/GS… of ElagER, EB… and the
//!   supplier's invoice number), then the counterparty's IBAN (bank accounts
//!   of the address, IBAN of the incoming document), then the supplier's
//!   name; each with a confidence and a German reason.
//! * **Confirm:** the existing payment functions book, in one transaction
//!   with the link of the line: `journal::record_payment` (money in for an
//!   invoice), `journal::refund` (money out: a customer's credit),
//!   `incoming::record_payment` (money out for an incoming document),
//!   `incoming::record_refund` (money in: the supplier's refund). Date,
//!   account and amount are the line's. Partial payments as those functions
//!   allow; a locked month is handled by them (moved to the first open month).
//! * **Templates:** an unmatched line is booked through `ledger::post_manual`
//!   (bank fees `nebenkosten`, `privatentnahme`, `privateinlage`,
//!   `geldtransit`); as a manual booking a date in a locked month is refused
//!   (another date can be given). Or it is ignored with a reason.
//! * **Unlink:** reverses the booking with the existing cancel functions
//!   (`cancel_payment`, `cancel_manual`) – journal rows are never deleted –
//!   and the line is open again.
//! * **Balance check:** the statement's closing balance against the journal
//!   balance of the payment account's ledger account on that day; a
//!   difference is a warning.

use super::bankimport::{self, Line, Statement};
use super::invoice::{date, dcol, dec, dval, insert, lock_suffix, opt_date, opt_int, opt_text, text};
use super::journal::{self, Accounts, BANK, CASH, PAYPAL};
use super::{conflict, incoming, invalid, ledger, not_found, sales_company, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::ddl_bank::{LINES, PARTS, STATEMENTS};
use crate::db::{Db, Row, RowExt, Schema, Tx, Value};
use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const OPEN: &str = "offen";
pub const LINKED: &str = "zugeordnet";
pub const IGNORED: &str = "ignoriert";

/// Kinds of documents a line is confirmed with.
pub const INVOICE: &str = "rechnung";
pub const INCOMING: &str = "eingangsbeleg";
/// What a confirmation books.
pub const PAYMENT: &str = "zahlung";
pub const REFUND: &str = "erstattung";
/// Suggestion kinds besides documents: several documents, an existing transfer booking.
pub const COMBINATION: &str = "kombination";
pub const TRANSIT: &str = "geldtransit";
/// Kind of a part booked with a template, and the action of linking an existing booking.
pub const TEMPLATE: &str = "vorlage";
pub const LINK: &str = "verknuepfen";

/// Templates for unmatched lines (`ledger::TEMPLATES`).
pub const TEMPLATES: &[&str] = &["nebenkosten", "privatentnahme", "privateinlage", "geldtransit"];
/// Template (and suggestion kind) of a prepayment to a supplier (Vorkasse,
/// v49): stored as a part of kind `vorlage` with this template.
pub const PREPAY: &str = "vorkasse";

const NEEDS_V41: &str = "Der Bankabgleich fehlt (ElagER-Erweiterung v41): ElagER einmal mit beschreibbarer Datenbank starten";

/// The tables exist (DDL v41).
pub fn available(schema: &Schema) -> bool {
    schema.has_table(LINES) && schema.has_table(STATEMENTS)
}

fn require(schema: &Schema) -> Result<()> {
    match available(schema) {
        true => Ok(()),
        false => Err(conflict(NEEDS_V41)),
    }
}

fn money(d: Decimal) -> String {
    journal::money(d)
}

fn de(d: NaiveDate) -> String {
    super::einvoice::de_date(d)
}

fn cut(s: Option<&str>, n: usize) -> Value {
    match s.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => Value::Text(s.chars().take(n).collect::<String>().trim_end().to_string()),
        None => Value::Null,
    }
}

/// Compact upper case: letters and digits only (bank purposes break lines anywhere).
pub(crate) fn compact(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_uppercase).collect()
}

fn iban_key(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase()
}

// ---------------------------------------------------------------------------
// Rows
// ---------------------------------------------------------------------------

/// An imported statement.
#[derive(Debug, Clone, Serialize)]
pub struct StatementRow {
    pub id: i64,
    pub format: String,
    pub konto: String,
    pub bankkonto_id: Option<i64>,
    pub datei_name: Option<String>,
    pub datei_sha256: String,
    pub auszug_iban: Option<String>,
    pub auszug_nr: Option<String>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    pub waehrung: Option<String>,
    pub anfangssaldo: Option<Decimal>,
    pub endsaldo: Option<Decimal>,
    pub endsaldo_datum: Option<NaiveDate>,
    pub zeilen: i64,
    pub neu: i64,
    pub hinweise: Vec<String>,
    pub importiert_von: Option<String>,
    pub importiert_am: Option<String>,
    /// lines of this statement still open
    pub offen: i64,
}

/// A line of a statement.
#[derive(Debug, Clone, Serialize)]
pub struct LineRow {
    pub id: i64,
    pub auszug_id: i64,
    pub konto: String,
    pub bankkonto_id: Option<i64>,
    pub format: String,
    pub buchungstag: NaiveDate,
    pub valuta: Option<NaiveDate>,
    pub betrag: Decimal,
    pub waehrung: String,
    pub gegen_name: Option<String>,
    pub gegen_iban: Option<String>,
    pub gegen_bic: Option<String>,
    pub verwendungszweck: Option<String>,
    pub buchungstext: Option<String>,
    pub referenz: Option<String>,
    pub end_to_end_id: Option<String>,
    pub saldo_nach: Option<Decimal>,
    pub status: String,
    pub buchung_id: Option<i64>,
    pub buchungsnr: Option<String>,
    /// the linked booking was reversed outside the reconciliation
    pub buchung_storniert: bool,
    pub rechnung_id: Option<i64>,
    pub rechnung_nr: Option<String>,
    pub eingangsbeleg_id: Option<i64>,
    pub eingangsbeleg_nr: Option<String>,
    pub vorlage: Option<String>,
    pub grund: Option<String>,
    pub erledigt_am: Option<String>,
    pub erledigt_von: Option<String>,
    /// the bookings the line was settled with (a collective payment has several)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub teile: Vec<PartRow>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vorschlaege: Vec<Suggestion>,
}

/// A part of a line's settlement (`elager_bankumsatz_teil`, active only).
#[derive(Debug, Clone, Serialize)]
pub struct PartRow {
    pub nr: i64,
    /// rechnung | eingangsbeleg | vorlage
    pub art: String,
    pub buchung_id: i64,
    pub buchungsnr: Option<String>,
    pub buchung_storniert: bool,
    pub rechnung_id: Option<i64>,
    pub rechnung_nr: Option<String>,
    pub eingangsbeleg_id: Option<i64>,
    pub eingangsbeleg_nr: Option<String>,
    pub vorlage: Option<String>,
    pub betrag: Decimal,
    /// only linked: the booking was written from the other side of a transfer
    pub fremdbuchung: bool,
}

fn statement_of(r: &Row) -> Result<StatementRow> {
    Ok(StatementRow {
        id: r.int("id").unwrap_or_default(),
        format: text(r, "format"),
        konto: text(r, "konto"),
        bankkonto_id: r.int("bankkonto_id"),
        datei_name: r.text("datei_name"),
        datei_sha256: text(r, "datei_sha256"),
        auszug_iban: r.text("auszug_iban").filter(|s| !s.is_empty()),
        auszug_nr: r.text("auszug_nr").filter(|s| !s.is_empty()),
        von: date(r, "von"),
        bis: date(r, "bis"),
        waehrung: r.text("waehrung").filter(|s| !s.is_empty()),
        anfangssaldo: dec(r, "anfangssaldo")?.map(|d| decimal::fixed(d, Scale::Money)),
        endsaldo: dec(r, "endsaldo")?.map(|d| decimal::fixed(d, Scale::Money)),
        endsaldo_datum: date(r, "endsaldo_datum"),
        zeilen: r.int("zeilen").unwrap_or_default(),
        neu: r.int("neu").unwrap_or_default(),
        hinweise: r.text("hinweise").map(|h| h.lines().map(str::to_string).filter(|l| !l.is_empty()).collect()).unwrap_or_default(),
        importiert_von: r.text("importiert_von"),
        importiert_am: r.text("importiert_am"),
        offen: r.int("offen").unwrap_or_default(),
    })
}

fn statement_sql(b: crate::db::Backend) -> String {
    format!(
        "SELECT a.ID, a.Format, a.Konto, a.Bankkonto_ID, a.Datei_Name, a.Datei_SHA256, a.Auszug_IBAN, a.Auszug_Nr, a.Von, a.Bis, a.Waehrung, \
         {}, {}, a.Endsaldo_Datum, a.Zeilen, a.Neu, a.Hinweise, a.Importiert_Von, a.Importiert_Am, \
         (SELECT COUNT(*) FROM {LINES} u WHERE u.Auszug_ID = a.ID AND u.Status = 'offen') AS offen FROM {STATEMENTS} a",
        dcol(b, "a.Anfangssaldo"),
        dcol(b, "a.Endsaldo"),
    )
}

fn line_sql(b: crate::db::Backend) -> String {
    format!(
        "SELECT u.ID, u.Auszug_ID, u.Konto, u.Bankkonto_ID, u.Format, u.Buchungstag, u.Valuta, {}, u.Waehrung, u.Gegen_Name, u.Gegen_IBAN, u.Gegen_BIC, \
         u.Verwendungszweck, u.Buchungstext, u.Referenz, u.End_To_End_ID, {}, u.Status, u.Buchung_ID, u.Rechnung_ID, u.Eingangsbeleg_ID, u.Vorlage, u.Grund, \
         u.Erledigt_Am, u.Erledigt_Von, b.Buchungsnr AS buchungsnr, r.Nummer AS rechnung_nr, e.Belegnr AS eingangsbeleg_nr, \
         (SELECT COUNT(*) FROM elager_buchung s WHERE s.Storno_Von_ID = u.Buchung_ID) AS storniert \
         FROM {LINES} u LEFT JOIN elager_buchung b ON b.ID = u.Buchung_ID LEFT JOIN elager_rechnung r ON r.ID = u.Rechnung_ID \
         LEFT JOIN elager_eingangsbeleg e ON e.ID = u.Eingangsbeleg_ID",
        dcol(b, "u.Betrag"),
        dcol(b, "u.Saldo_Nach"),
    )
}

fn line_of(r: &Row) -> Result<LineRow> {
    let opt = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(LineRow {
        id: r.int("id").unwrap_or_default(),
        auszug_id: r.int("auszug_id").unwrap_or_default(),
        konto: text(r, "konto"),
        bankkonto_id: r.int("bankkonto_id"),
        format: text(r, "format"),
        buchungstag: date(r, "buchungstag").ok_or_else(|| anyhow!("Umsatz ohne Buchungstag"))?,
        valuta: date(r, "valuta"),
        betrag: decimal::fixed(dec(r, "betrag")?.unwrap_or_default(), Scale::Money),
        waehrung: text(r, "waehrung"),
        gegen_name: opt("gegen_name"),
        gegen_iban: opt("gegen_iban"),
        gegen_bic: opt("gegen_bic"),
        verwendungszweck: opt("verwendungszweck"),
        buchungstext: opt("buchungstext"),
        referenz: opt("referenz"),
        end_to_end_id: opt("end_to_end_id"),
        saldo_nach: dec(r, "saldo_nach")?.map(|d| decimal::fixed(d, Scale::Money)),
        status: text(r, "status"),
        buchung_id: r.int("buchung_id"),
        buchungsnr: opt("buchungsnr"),
        buchung_storniert: r.int("storniert").unwrap_or(0) > 0,
        rechnung_id: r.int("rechnung_id"),
        rechnung_nr: opt("rechnung_nr"),
        eingangsbeleg_id: r.int("eingangsbeleg_id"),
        eingangsbeleg_nr: opt("eingangsbeleg_nr"),
        vorlage: opt("vorlage"),
        grund: opt("grund"),
        erledigt_am: opt("erledigt_am"),
        erledigt_von: opt("erledigt_von"),
        teile: Vec::new(),
        vorschlaege: Vec::new(),
    })
}

/// The active parts of the lines `ids`, per line in order.
async fn parts_of(tx: &mut Tx, ids: &[i64]) -> Result<HashMap<i64, Vec<PartRow>>> {
    let mut out: HashMap<i64, Vec<PartRow>> = HashMap::new();
    if !tx.schema.has_table(PARTS) {
        return Ok(out);
    }
    for chunk in ids.chunks(200) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let sql = format!(
            "SELECT t.Umsatz_ID, t.Nr, t.Art, t.Buchung_ID, b.Buchungsnr AS buchungsnr, t.Rechnung_ID, r.Nummer AS rechnung_nr, t.Eingangsbeleg_ID, \
             e.Belegnr AS eingangsbeleg_nr, t.Vorlage, {}, t.Fremdbuchung, (SELECT COUNT(*) FROM elager_buchung s WHERE s.Storno_Von_ID = t.Buchung_ID) AS storniert \
             FROM {PARTS} t LEFT JOIN elager_buchung b ON b.ID = t.Buchung_ID LEFT JOIN elager_rechnung r ON r.ID = t.Rechnung_ID \
             LEFT JOIN elager_eingangsbeleg e ON e.ID = t.Eingangsbeleg_ID WHERE t.Geloest_Am IS NULL AND t.Umsatz_ID IN ({marks}) ORDER BY t.Umsatz_ID, t.Nr",
            dcol(tx.backend, "t.Betrag")
        );
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        for r in tx.query(&sql, &params).await? {
            let opt = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            out.entry(r.int("umsatz_id").unwrap_or_default()).or_default().push(PartRow {
                nr: r.int("nr").unwrap_or_default(),
                art: text(&r, "art"),
                buchung_id: r.int("buchung_id").unwrap_or_default(),
                buchungsnr: opt("buchungsnr"),
                buchung_storniert: r.int("storniert").unwrap_or(0) > 0,
                rechnung_id: r.int("rechnung_id"),
                rechnung_nr: opt("rechnung_nr"),
                eingangsbeleg_id: r.int("eingangsbeleg_id"),
                eingangsbeleg_nr: opt("eingangsbeleg_nr"),
                vorlage: opt("vorlage"),
                betrag: decimal::fixed(dec(&r, "betrag")?.unwrap_or_default(), Scale::Money),
                fremdbuchung: r.int("fremdbuchung").unwrap_or(0) != 0,
            });
        }
    }
    Ok(out)
}

async fn line_tx(tx: &mut Tx, id: i64) -> Result<LineRow> {
    let sql = format!("{} WHERE u.ID = ?", line_sql(tx.backend));
    let r = tx.query_one(&sql, &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Umsatz {id} nicht gefunden")))?;
    let mut l = line_of(&r)?;
    l.teile = parts_of(tx, &[id]).await?.remove(&id).unwrap_or_default();
    Ok(l)
}

/// Locks line `id` (until commit) and reads it.
async fn locked_line(tx: &mut Tx, id: i64) -> Result<LineRow> {
    tx.query_one(&format!("SELECT ID FROM {LINES} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Umsatz {id} nicht gefunden")))?;
    line_tx(tx, id).await
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

/// The key that makes a line unique: the bank's reference with the booking
/// day and the amount where it has one (a bank may reuse a reference on
/// another day), else date, amount, IBAN and purpose; both with the place
/// among equal lines of the file (`seq`) and the payment account.
pub(crate) fn line_key(konto: &str, bankkonto_id: Option<i64>, l: &Line, seq: usize) -> String {
    let bk = bankkonto_id.map(|b| b.to_string()).unwrap_or_default();
    let amount = decimal::fixed(l.betrag, Scale::Money);
    let raw = match &l.referenz {
        Some(r) => format!("v2|{konto}|{bk}|ref|{r}|{}|{amount}|{seq}", l.buchungstag),
        None => format!(
            "v2|{konto}|{bk}|{}|{amount}|{}|{}|{seq}",
            l.buchungstag,
            l.gegen_iban.as_deref().map(iban_key).unwrap_or_default(),
            compact(l.zweck.as_deref().unwrap_or(""))
        ),
    };
    incoming::sha256(raw.as_bytes())
}

/// The keys of the lines of a statement, in order.
fn keys(konto: &str, bankkonto_id: Option<i64>, lines: &[Line]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    lines
        .iter()
        .map(|l| {
            let amount = decimal::fixed(l.betrag, Scale::Money);
            let k = match &l.referenz {
                Some(r) => format!("ref|{r}|{}|{amount}", l.buchungstag),
                None => format!("{}|{amount}|{}|{}", l.buchungstag, l.gegen_iban.as_deref().map(iban_key).unwrap_or_default(), compact(l.zweck.as_deref().unwrap_or(""))),
            };
            let n = seen.entry(k).or_default();
            *n += 1;
            line_key(konto, bankkonto_id, l, *n - 1)
        })
        .collect()
}

/// A line of a file that may be stored already under another key: same
/// payment account, day, amount and counterparty IBAN (CAMT.052 before
/// CAMT.053, MT940 and CAMT of the same account …). The user decides.
#[derive(Debug, Clone, Serialize)]
pub struct PossibleDuplicate {
    /// place of the line in the file (0-based), for `ueberspringen`
    pub index: usize,
    pub buchungstag: NaiveDate,
    pub betrag: Decimal,
    pub gegen_name: Option<String>,
    pub verwendungszweck: Option<String>,
    /// the stored line it resembles
    pub vorhanden_id: i64,
    pub vorhanden_auszug_id: i64,
    pub vorhanden_format: String,
    pub grund: String,
}

/// The lines of `lines` (with their `keys`) not stored yet that resemble a
/// stored line of the same payment account with another key.
async fn possible_duplicates(tx: &mut Tx, konto: &str, bankkonto_id: Option<i64>, lines: &[Line], ks: &[String], known: &BTreeSet<String>) -> Result<Vec<PossibleDuplicate>> {
    let fresh: Vec<usize> = (0..lines.len()).filter(|i| !known.contains(&ks[*i])).collect();
    let (Some(from), Some(to)) = (fresh.iter().map(|i| lines[*i].buchungstag).min(), fresh.iter().map(|i| lines[*i].buchungstag).max()) else {
        return Ok(Vec::new());
    };
    let mut sql = format!(
        "SELECT ID, Auszug_ID, Format, Buchungstag, {}, Gegen_IBAN, Dedupe_Key FROM {LINES} WHERE Konto = ? AND Buchungstag >= ? AND Buchungstag <= ?",
        dcol(tx.backend, "Betrag")
    );
    let mut p = vec![Value::Text(konto.into()), Value::Date(from), Value::Date(to)];
    match bankkonto_id {
        Some(b) => {
            sql.push_str(" AND Bankkonto_ID = ?");
            p.push(Value::Int(b));
        }
        None => sql.push_str(" AND Bankkonto_ID IS NULL"),
    }
    sql.push_str(" ORDER BY ID");
    let mine: BTreeSet<&String> = ks.iter().collect();
    let mut stored = Vec::new();
    for r in tx.query(&sql, &p).await? {
        let key = text(&r, "dedupe_key");
        if mine.contains(&key) {
            continue;
        }
        stored.push((
            r.int("id").unwrap_or_default(),
            r.int("auszug_id").unwrap_or_default(),
            text(&r, "format"),
            date(&r, "buchungstag"),
            decimal::fixed(dec(&r, "betrag")?.unwrap_or_default(), Scale::Money),
            r.text("gegen_iban").map(|i| iban_key(&i)).unwrap_or_default(),
        ));
    }
    let mut out = Vec::new();
    for i in fresh {
        let l = &lines[i];
        let amount = decimal::fixed(l.betrag, Scale::Money);
        let iban = l.gegen_iban.as_deref().map(iban_key).unwrap_or_default();
        if let Some(s) = stored.iter().find(|s| s.3 == Some(l.buchungstag) && s.4 == amount && s.5 == iban) {
            out.push(PossibleDuplicate {
                index: i,
                buchungstag: l.buchungstag,
                betrag: amount,
                gegen_name: l.gegen_name.clone(),
                verwendungszweck: l.zweck.clone(),
                vorhanden_id: s.0,
                vorhanden_auszug_id: s.1,
                vorhanden_format: s.2.clone(),
                grund: format!(
                    "Gleicher Tag, Betrag und Gegenkonto wie Umsatz {} (Kontoauszug {}, {}) – vielleicht derselbe Umsatz aus einer anderen Datei",
                    s.0, s.1, s.2
                ),
            });
        }
    }
    Ok(out)
}

/// Keys of `keys` already stored.
async fn known_keys(tx: &mut Tx, keys: &[String]) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for chunk in keys.chunks(200) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let params: Vec<Value> = chunk.iter().map(|k| Value::Text(k.clone())).collect();
        for r in tx.query(&format!("SELECT Dedupe_Key FROM {LINES} WHERE Dedupe_Key IN ({marks})"), &params).await? {
            if let Some(k) = r.text("dedupe_key") {
                out.insert(k);
            }
        }
    }
    Ok(out)
}

/// What a file holds, before it is imported (nothing stored).
#[derive(Debug, Clone, Serialize)]
pub struct Preview {
    pub format: String,
    pub datei_name: String,
    pub iban: Option<String>,
    pub konto_text: Option<String>,
    pub nummer: Option<String>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    pub anfangssaldo: Option<Decimal>,
    pub endsaldo: Option<Decimal>,
    pub endsaldo_datum: Option<NaiveDate>,
    pub zeilen: usize,
    pub eingaenge: Decimal,
    pub ausgaenge: Decimal,
    pub hinweise: Vec<String>,
    /// the payment account suggested (own IBAN or format)
    pub konto: Option<String>,
    pub bankkonto_id: Option<i64>,
    /// the same file was imported already (statement id)
    pub schon_importiert: Option<i64>,
    /// lines already stored (overlap), for the account suggested
    pub bekannt: usize,
    /// lines that may be stored already under another key (the user decides: skip or keep)
    pub moegliche_duplikate: Vec<PossibleDuplicate>,
}

fn parse_blocking(name: String, bytes: Vec<u8>) -> Result<Statement> {
    bankimport::parse(&name, &bytes)
}

async fn parse_file(name: &str, bytes: &[u8]) -> Result<Statement> {
    let (n, b) = (name.to_string(), bytes.to_vec());
    let mut st = tokio::task::spawn_blocking(move || parse_blocking(n, b)).await.map_err(|e| anyhow!("Kontoauszug nicht lesbar: {e}"))??;
    // the journal is in euro; amount 0 is no line
    let before = st.zeilen.len();
    st.zeilen.retain(|l| l.waehrung.eq_ignore_ascii_case("EUR") && !l.betrag.is_zero());
    if st.zeilen.len() < before {
        st.hinweise.push(format!("{} Umsätze ohne Betrag oder in fremder Währung nicht übernommen", before - st.zeilen.len()));
    }
    Ok(st)
}

/// The own bank account a statement belongs to: by its IBAN, or for MT940
/// `BLZ/Konto` by the bank code and account number inside a German IBAN.
fn own_account_of(st: &Statement, own: &[sales_company::BankAccount]) -> Option<i64> {
    if let Some(i) = st.iban.as_deref().map(iban_key) {
        return own.iter().find(|a| iban_key(&a.iban) == i).and_then(|a| a.id);
    }
    let (blz, kto) = st.konto_text.as_deref()?.split_once('/')?;
    let (blz, kto) = (blz.trim(), kto.trim().trim_start_matches('0'));
    if blz.len() != 8 || kto.is_empty() || !blz.chars().chain(kto.chars()).all(|c| c.is_ascii_digit()) || kto.len() > 10 {
        return None;
    }
    let want = format!("{blz}{kto:0>10}");
    own.iter().find(|a| a.iban.len() == 22 && a.iban.starts_with("DE") && a.iban[4..] == want).and_then(|a| a.id)
}

/// Reads a file and suggests the payment account; stores nothing.
pub async fn preview(db: &Db, name: &str, bytes: &[u8]) -> Result<Preview> {
    require(&*db.schema().await)?;
    let st = parse_file(name, bytes).await?;
    let own = sales_company::bank_accounts(db, None, true).await?;
    let (konto, bankkonto_id) = if st.format == bankimport::PAYPAL {
        (Some(PAYPAL.to_string()), None)
    } else {
        match own_account_of(&st, &own) {
            Some(id) => (Some(BANK.to_string()), Some(id)),
            None => (None, None),
        }
    };
    let sha = incoming::sha256(bytes);
    let mut tx = db.begin_read().await?;
    let schon = tx.scalar(&format!("SELECT ID FROM {STATEMENTS} WHERE Datei_SHA256 = ?"), &[Value::Text(sha)]).await?.as_i64();
    let (bekannt, moegliche_duplikate) = match &konto {
        Some(k) => {
            let ks = keys(k, bankkonto_id, &st.zeilen);
            let known = known_keys(&mut tx, &ks).await?;
            let dups = possible_duplicates(&mut tx, k, bankkonto_id, &st.zeilen, &ks, &known).await?;
            (known.len(), dups)
        }
        None => (0, Vec::new()),
    };
    let mut hinweise = st.hinweise.clone();
    if konto.is_none() {
        hinweise.push(match (&st.iban, &st.konto_text) {
            (Some(i), _) => format!("IBAN {i} des Auszugs ist kein eigenes Bankkonto (Einstellungen → Betrieb → Bankkonten) – Zahlungskonto wählen"),
            (None, Some(k)) => format!("Konto {k} des Auszugs passt zu keinem eigenen Bankkonto – Zahlungskonto wählen"),
            _ => "Der Auszug nennt kein Konto – Zahlungskonto wählen".into(),
        });
    }
    Ok(Preview {
        format: st.format.clone(),
        datei_name: name.to_string(),
        iban: st.iban.clone(),
        konto_text: st.konto_text.clone(),
        nummer: st.nummer.clone(),
        von: st.von,
        bis: st.bis,
        anfangssaldo: st.anfangssaldo,
        endsaldo: st.endsaldo,
        endsaldo_datum: st.endsaldo_datum,
        zeilen: st.zeilen.len(),
        eingaenge: st.zeilen.iter().filter(|l| l.betrag > Decimal::ZERO).map(|l| l.betrag).sum(),
        ausgaenge: st.zeilen.iter().filter(|l| l.betrag < Decimal::ZERO).map(|l| l.betrag).sum(),
        hinweise,
        konto,
        bankkonto_id,
        schon_importiert: schon,
        bekannt,
        moegliche_duplikate,
    })
}

/// The payment account of an import.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ImportInput {
    /// bank | paypal (a statement of a bank is never the cash box)
    pub konto: Option<String>,
    /// own bank account (bank only); default: the one the statement's IBAN names, else the standard account
    pub bankkonto_id: Option<i64>,
    /// places (0-based) of possible duplicates the user chose to skip (see [`Preview::moegliche_duplikate`])
    #[serde(default)]
    pub ueberspringen: Vec<usize>,
}

/// Result of [`import`].
#[derive(Debug, Clone, Serialize)]
pub struct ImportResult {
    pub auszug: StatementRow,
    /// lines stored now
    pub neu: usize,
    /// lines that were known already (same file or overlapping statement)
    pub doppelt: usize,
    /// possible duplicates skipped on the user's choice
    pub uebersprungen: usize,
    /// possible duplicates stored nevertheless (kept)
    pub moegliche_duplikate: usize,
    pub saldo: BalanceCheck,
}

/// Imports a statement file for the payment account the user chose.
pub async fn import(db: &Db, actor: &Actor, name: &str, bytes: Vec<u8>, input: &ImportInput) -> Result<ImportResult> {
    require(&*db.schema().await)?;
    if !journal::available(&*db.schema().await) {
        return Err(conflict("Das Buchungsjournal fehlt (ElagER-Erweiterung v32)"));
    }
    let st = parse_file(name, &bytes).await?;
    let konto = journal::payment_account(input.konto.as_deref())?;
    if konto == CASH {
        return Err(invalid("Ein Kontoauszug gehört zu einem Bankkonto oder zu PayPal, nicht zur Kasse"));
    }
    if (st.format == bankimport::PAYPAL) != (konto == PAYPAL) {
        return Err(invalid(if st.format == bankimport::PAYPAL {
            "Ein PayPal-Export gehört zum Zahlungskonto PayPal".to_string()
        } else {
            format!("Ein Kontoauszug ({}) gehört zum Zahlungskonto Bank, nicht zu PayPal", st.format)
        }));
    }
    if konto != BANK && input.bankkonto_id.is_some() {
        return Err(invalid("Bankkonto nur beim Zahlungskonto Bank angeben"));
    }
    let own = sales_company::bank_accounts(db, None, true).await?;
    let by_file = if konto == BANK { own_account_of(&st, &own) } else { None };
    let sha = incoming::sha256(&bytes);
    let mut tx = db.begin(&actor.user).await?;
    let bankkonto_id = if konto == BANK { journal::own_bank_account(&mut tx, input.bankkonto_id.or(by_file)).await? } else { None };
    if konto == BANK {
        let chosen = own.iter().find(|a| a.id.is_some() && a.id == bankkonto_id);
        if let (Some(i), Some(a)) = (st.iban.as_deref(), chosen) {
            if iban_key(i) != iban_key(&a.iban) {
                return Err(invalid(format!("Der Auszug gehört zu IBAN {i}, gewählt ist das Bankkonto {} – anderes Bankkonto wählen", a.iban)));
            }
        }
        if st.iban.is_none() && st.konto_text.is_some() && by_file.is_some() && by_file != bankkonto_id {
            return Err(invalid(format!("Der Auszug gehört zu Konto {}, gewählt ist ein anderes Bankkonto", st.konto_text.as_deref().unwrap_or(""))));
        }
    }
    if let Some(id) = tx.scalar(&format!("SELECT ID FROM {STATEMENTS} WHERE Datei_SHA256 = ?"), &[Value::Text(sha.clone())]).await?.as_i64() {
        return Err(conflict(format!("Diese Datei ist schon importiert (Kontoauszug {id}) – keine Umsätze doppelt")));
    }
    let ks = keys(konto, bankkonto_id, &st.zeilen);
    let known = known_keys(&mut tx, &ks).await?;
    let dups = possible_duplicates(&mut tx, konto, bankkonto_id, &st.zeilen, &ks, &known).await?;
    let skip: BTreeSet<usize> = input.ueberspringen.iter().copied().collect();
    if let Some(i) = skip.iter().find(|i| !dups.iter().any(|d| d.index == **i)) {
        return Err(invalid(format!("Zeile {} der Datei ist kein mögliches Duplikat: nur solche lassen sich überspringen", i + 1)));
    }
    let fresh: Vec<(&Line, &String)> = st.zeilen.iter().zip(ks.iter()).enumerate().filter(|(i, (_, k))| !known.contains(*k) && !skip.contains(i)).map(|(_, x)| x).collect();
    let kept = dups.len() - skip.len();
    let mut hinweise = st.hinweise.clone();
    if !skip.is_empty() {
        hinweise.push(format!("{} mögliche Duplikate auf Wunsch übersprungen", skip.len()));
    }
    if kept > 0 {
        hinweise.push(format!("{kept} mögliche Duplikate (gleicher Tag, Betrag, Gegenkonto wie schon gespeicherte Umsätze) übernommen – bitte prüfen"));
    }
    if st.waehrung.as_deref().is_some_and(|w| !w.eq_ignore_ascii_case("EUR")) {
        hinweise.push(format!("Konto in {} – das Journal führt Euro", st.waehrung.as_deref().unwrap_or("")));
    }
    if konto == BANK && st.iban.is_none() && by_file.is_none() {
        hinweise.push("Der Auszug nennt keine IBAN eines eigenen Bankkontos: Zuordnung zum gewählten Konto bitte prüfen".into());
    }
    let m = decimal::param(Scale::Money);
    let id = insert(
        &mut tx,
        &format!(
            "INSERT INTO {STATEMENTS} (Format, Konto, Bankkonto_ID, Datei, Datei_Name, Datei_SHA256, Auszug_IBAN, Auszug_Nr, Von, Bis, Waehrung, \
             Anfangssaldo, Endsaldo, Endsaldo_Datum, Zeilen, Neu, Hinweise, Importiert_Von, Importiert_Am) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, {m}, {m}, ?, ?, ?, ?, ?, ?)"
        ),
        vec![
            Value::Text(st.format.clone()),
            Value::Text(konto.into()),
            opt_int(bankkonto_id),
            Value::Blob(bytes),
            cut(Some(&incoming::clean_name(name)), 250),
            Value::Text(sha),
            cut(st.iban.as_deref().or(st.konto_text.as_deref()), 34),
            cut(st.nummer.as_deref(), 35),
            opt_date(st.von),
            opt_date(st.bis),
            cut(st.waehrung.as_deref(), 3),
            st.anfangssaldo.map(dval).unwrap_or(Value::Null),
            st.endsaldo.map(dval).unwrap_or(Value::Null),
            opt_date(st.endsaldo_datum),
            Value::Int(st.zeilen.len() as i64),
            Value::Int(fresh.len() as i64),
            if hinweise.is_empty() { Value::Null } else { Value::Text(hinweise.join("\n")) },
            opt_text(&actor.user),
            Value::DateTime(crate::db::value::now()),
        ],
    )
    .await?;
    for (l, k) in &fresh {
        let amount = Scale::Money.check(l.betrag, "Betrag")?;
        insert(
            &mut tx,
            &format!(
                "INSERT INTO {LINES} (Auszug_ID, Konto, Bankkonto_ID, Format, Buchungstag, Valuta, Betrag, Waehrung, Gegen_Name, Gegen_IBAN, Gegen_BIC, \
                 Verwendungszweck, Buchungstext, Referenz, End_To_End_ID, Saldo_Nach, Dedupe_Key, Status) \
                 VALUES (?, ?, ?, ?, ?, ?, {m}, ?, ?, ?, ?, ?, ?, ?, ?, {m}, ?, 'offen')"
            ),
            vec![
                Value::Int(id),
                Value::Text(konto.into()),
                opt_int(bankkonto_id),
                Value::Text(st.format.clone()),
                Value::Date(l.buchungstag),
                opt_date(l.valuta),
                dval(amount),
                Value::Text(l.waehrung.to_uppercase()),
                cut(l.gegen_name.as_deref(), 140),
                cut(l.gegen_iban.as_deref(), 34),
                cut(l.gegen_bic.as_deref(), 11),
                cut(l.zweck.as_deref(), 4000),
                cut(l.buchungstext.as_deref(), 100),
                cut(l.referenz.as_deref(), 100),
                cut(l.end_to_end.as_deref(), 100),
                l.saldo_nach.map(dval).unwrap_or(Value::Null),
                Value::Text((*k).clone()),
            ],
        )
        .await?;
    }
    tx.commit().await?;
    tracing::info!("Kontoauszug {name} ({}) importiert: {} neue Umsätze, {} schon bekannt, {} übersprungen ({})", st.format, fresh.len(), known.len(), skip.len(), actor.user);
    let auszug = statement(db, id).await?;
    let saldo = balance_check(db, id).await?;
    Ok(ImportResult { auszug, neu: fresh.len(), doppelt: known.len(), uebersprungen: skip.len(), moegliche_duplikate: kept, saldo })
}

/// One statement.
pub async fn statement(db: &Db, id: i64) -> Result<StatementRow> {
    require(&*db.schema().await)?;
    let r = db.query_one(&format!("{} WHERE a.ID = ?", statement_sql(db.backend)), &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Kontoauszug {id} nicht gefunden")))?;
    statement_of(&r)
}

/// All statements, newest first (at most `limit`, default 200).
pub async fn statements(db: &Db, limit: Option<i64>) -> Result<Vec<StatementRow>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let n = limit.unwrap_or(200).clamp(1, 5000);
    db.query(&format!("{} ORDER BY a.ID DESC LIMIT {n}", statement_sql(db.backend)), &[]).await?.iter().map(statement_of).collect()
}

/// The stored file of statement `id`: (name, bytes).
pub async fn file(db: &Db, id: i64) -> Result<(String, Vec<u8>)> {
    require(&*db.schema().await)?;
    let r = db.query_one(&format!("SELECT Datei_Name, Datei FROM {STATEMENTS} WHERE ID = ?"), &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Kontoauszug {id} nicht gefunden")))?;
    let bytes = match r.get("datei") {
        Some(Value::Blob(b)) => b.clone(),
        Some(Value::Text(t)) => t.clone().into_bytes(),
        _ => Vec::new(),
    };
    Ok((r.text("datei_name").unwrap_or_else(|| format!("kontoauszug-{id}")), bytes))
}

// ---------------------------------------------------------------------------
// Balance check
// ---------------------------------------------------------------------------

/// The statement's closing balance against the journal (a difference is a warning).
#[derive(Debug, Clone, Serialize)]
pub struct BalanceCheck {
    pub auszug_id: i64,
    pub konto: String,
    pub bankkonto_id: Option<i64>,
    /// the ledger account of the payment account (account mapping)
    pub sachkonto: Option<String>,
    pub datum: Option<NaiveDate>,
    pub saldo_auszug: Option<Decimal>,
    pub saldo_journal: Option<Decimal>,
    pub differenz: Option<Decimal>,
    /// lines of this payment account up to that day still open
    pub offene_umsaetze: i64,
    pub stimmt: bool,
    pub warnungen: Vec<String>,
}

/// Compares the closing balance of statement `id` with the journal balance
/// of its payment account's ledger account on the same day.
pub async fn balance_check(db: &Db, id: i64) -> Result<BalanceCheck> {
    let a = statement(db, id).await?;
    let datum = a.endsaldo_datum.or(a.bis);
    let mut out = BalanceCheck {
        auszug_id: id,
        konto: a.konto.clone(),
        bankkonto_id: a.bankkonto_id,
        sachkonto: None,
        datum,
        saldo_auszug: a.endsaldo,
        saldo_journal: None,
        differenz: None,
        offene_umsaetze: 0,
        stimmt: false,
        warnungen: Vec::new(),
    };
    let Some(day) = datum else {
        out.warnungen.push("Der Auszug nennt weder Endsaldo-Datum noch Zeitraum – kein Saldenabgleich möglich".into());
        return Ok(out);
    };
    let mut tx = db.begin_read().await?;
    // open lines of this payment account (and own bank account) only
    let (bk_sql, mut bk_p) = match a.bankkonto_id {
        Some(b) => (" AND Bankkonto_ID = ?", vec![Value::Int(b)]),
        None => (" AND Bankkonto_ID IS NULL", Vec::new()),
    };
    let mut p = vec![Value::Text(a.konto.clone()), Value::Date(day)];
    p.append(&mut bk_p);
    out.offene_umsaetze = tx
        .scalar(&format!("SELECT COUNT(*) FROM {LINES} WHERE Konto = ? AND Status = 'offen' AND Buchungstag <= ?{bk_sql}"), &p)
        .await?
        .as_i64()
        .unwrap_or(0);
    let acc = match Accounts::on(&mut tx, day).await {
        Ok(acc) => acc,
        Err(e) => {
            out.warnungen.push(format!("Kein Saldenabgleich: {e}"));
            return Ok(out);
        }
    };
    let sachkonto = match acc.payment(&a.konto, a.bankkonto_id) {
        Ok(k) => k,
        Err(e) => {
            out.warnungen.push(format!("Kein Saldenabgleich: {e}"));
            return Ok(out);
        }
    };
    // other active own bank accounts booking on the same ledger account
    let mut shared = 0;
    if a.konto == BANK {
        let ids: Vec<i64> = tx
            .query(&format!("SELECT ID FROM {} WHERE Adr_ID IS NULL AND Aktiv = 1", sales_company::BANK), &[])
            .await?
            .iter()
            .filter_map(|r| r.int("id"))
            .filter(|i| Some(*i) != a.bankkonto_id)
            .collect();
        shared = ids.iter().filter(|i| acc.payment(BANK, Some(**i)).ok().as_deref() == Some(sachkonto.as_str())).count();
    }
    // payments of this account booked on another ledger account before its mapping changed
    let info = ledger::ChartInfo::load(&mut tx).await?;
    let money_accounts = info.money(&acc.chart);
    let (bk_cond, mut bk_par) = match a.bankkonto_id {
        Some(b) => (" AND Bankkonto_ID = ?", vec![Value::Int(b)]),
        None => (" AND Bankkonto_ID IS NULL", Vec::new()),
    };
    let mut par = vec![Value::Text(a.konto.clone()), Value::Text(acc.chart.clone()), Value::Date(day)];
    par.append(&mut bk_par);
    let mut earlier: BTreeSet<String> = BTreeSet::new();
    for r in tx
        .query(&format!("SELECT DISTINCT Soll_Konto, Haben_Konto FROM {} WHERE Buchungsfall = ? AND Kontenrahmen = ? AND Belegdatum <= ?{bk_cond}", journal::TABLE), &par)
        .await?
    {
        for k in [text(&r, "soll_konto"), text(&r, "haben_konto")] {
            if k != sachkonto && money_accounts.contains(&k) {
                earlier.insert(k);
            }
        }
    }
    drop(tx);
    if !earlier.is_empty() {
        let list = earlier.into_iter().collect::<Vec<_>>().join(", ");
        out.warnungen.push(format!(
            "Dieses Zahlungskonto hat früher auf das Sachkonto {list} gebucht (Zuordnung geändert): der Journalsaldo von {sachkonto} enthält diese Buchungen nicht"
        ));
    }
    let j = journal::account_balance(db, &sachkonto, None, None, Some(day)).await?;
    out.sachkonto = Some(sachkonto.clone());
    out.saldo_journal = Some(decimal::fixed(j.saldo, Scale::Money));
    if shared > 0 {
        out.warnungen.push(format!(
            "{shared} weitere eigene Bankkonten buchen auf das Sachkonto {sachkonto}: der Journalsaldo umfasst alle, der Auszug nur dieses Konto – je Bankkonto ein eigenes Sachkonto zuordnen (Bankabgleich → Sachkonten)"
        ));
    }
    let Some(s) = a.endsaldo else {
        out.warnungen.push("Der Auszug nennt keinen Endsaldo – kein Saldenabgleich möglich".into());
        return Ok(out);
    };
    let diff = decimal::fixed(s - j.saldo, Scale::Money);
    out.differenz = Some(diff);
    out.stimmt = diff.is_zero();
    if !diff.is_zero() {
        let mut w = format!(
            "Saldo laut Auszug {} am {}, im Journal {} (Sachkonto {sachkonto}): Differenz {}",
            money(s),
            de(day),
            money(j.saldo),
            money(diff)
        );
        if out.offene_umsaetze > 0 {
            w.push_str(&format!(" – {} Umsätze bis zu diesem Tag sind noch offen", out.offene_umsaetze));
        } else {
            w.push_str(" – Anfangsbestand, fehlende oder verschobene Buchungen (festgeschriebene Monate) prüfen");
        }
        out.warnungen.push(w);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Lines and suggestions
// ---------------------------------------------------------------------------

/// Filter of [`lines`].
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LineFilter {
    /// offen | zugeordnet | ignoriert
    pub status: Option<String>,
    pub auszug_id: Option<i64>,
    /// bank | paypal
    pub konto: Option<String>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    pub limit: Option<i64>,
    /// with suggestions for the open lines
    #[serde(default)]
    pub vorschlaege: bool,
}

/// Lines of the statements, newest first.
pub async fn lines(db: &Db, f: &LineFilter) -> Result<Vec<LineRow>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let mut sql = format!("{} WHERE 1 = 1", line_sql(db.backend));
    let mut p = Vec::new();
    if let Some(s) = f.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if !crate::db::ddl_bank::STATES.contains(&s) {
            return Err(invalid(format!("Status „{s}“ unbekannt: offen, zugeordnet oder ignoriert")));
        }
        sql.push_str(" AND u.Status = ?");
        p.push(Value::Text(s.into()));
    }
    if let Some(a) = f.auszug_id {
        sql.push_str(" AND u.Auszug_ID = ?");
        p.push(Value::Int(a));
    }
    if let Some(k) = f.konto.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        sql.push_str(" AND u.Konto = ?");
        p.push(Value::Text(journal::payment_account(Some(k))?.into()));
    }
    if let Some(d) = f.von {
        sql.push_str(" AND u.Buchungstag >= ?");
        p.push(Value::Date(d));
    }
    if let Some(d) = f.bis {
        sql.push_str(" AND u.Buchungstag <= ?");
        p.push(Value::Date(d));
    }
    let n = f.limit.unwrap_or(500).clamp(1, 5000);
    sql.push_str(&format!(" ORDER BY u.Buchungstag DESC, u.ID DESC LIMIT {n}"));
    let mut tx = db.begin_read().await?;
    let mut v: Vec<LineRow> = tx.query(&sql, &p).await?.iter().map(line_of).collect::<Result<_>>()?;
    let linked: Vec<i64> = v.iter().filter(|l| l.status == LINKED).map(|l| l.id).collect();
    let mut parts = parts_of(&mut tx, &linked).await?;
    drop(tx);
    for l in v.iter_mut() {
        l.teile = parts.remove(&l.id).unwrap_or_default();
    }
    if f.vorschlaege && v.iter().any(|l| l.status == OPEN) {
        let ctx = Context::load(db).await?;
        for l in v.iter_mut().filter(|l| l.status == OPEN) {
            l.vorschlaege = ctx.suggest(l);
        }
    }
    Ok(v)
}

/// One line with its suggestions (when open).
pub async fn line(db: &Db, id: i64) -> Result<LineRow> {
    require(&*db.schema().await)?;
    let mut tx = db.begin_read().await?;
    let mut l = line_tx(&mut tx, id).await?;
    drop(tx);
    if l.status == OPEN {
        l.vorschlaege = Context::load(db).await?.suggest(&l);
    }
    Ok(l)
}

/// The suggestions of line `id` (empty for a line that is not open).
pub async fn suggestions(db: &Db, id: i64) -> Result<Vec<Suggestion>> {
    Ok(line(db, id).await?.vorschlaege)
}

/// A document (or a combination of documents, or an existing transfer
/// booking) a line may settle.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Suggestion {
    /// rechnung | eingangsbeleg | kombination (several documents, see `teile`)
    /// | geldtransit (link with an existing transfer booking, `id` = booking)
    pub art: String,
    pub id: i64,
    /// zahlung | erstattung | verknuepfen
    pub aktion: String,
    pub nummer: String,
    pub partner: String,
    /// open on the document (negative: credit)
    pub offen: Decimal,
    /// the line's amount (without sign)
    pub betrag: Decimal,
    /// 0–100
    pub konfidenz: u8,
    pub grund: String,
    /// less than open
    pub teilzahlung: bool,
    /// more than open (only with ueberzahlung)
    pub ueberzahlung: bool,
    /// a reason the booking will be refused (payment dated before the document)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hinweis: Option<String>,
    /// kombination: the parts to confirm with
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub teile: Vec<SuggestionPart>,
    /// vorkasse: the reference to confirm with (a part of art vorkasse)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vorkasse: Option<PrepayRef>,
}

/// A part of a combination suggestion.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct SuggestionPart {
    pub art: String,
    pub id: i64,
    pub nummer: String,
    pub offen: Decimal,
    pub betrag: Decimal,
}

struct Doc {
    art: &'static str,
    id: i64,
    adr_id: Option<i64>,
    /// numbers that may stand in the purpose: ElagER's (compact match) and others (token match)
    own: Vec<String>,
    foreign: Vec<String>,
    nummer: String,
    partner: String,
    saldo: Decimal,
    ibans: BTreeSet<String>,
    /// invoice or document date: a payment before it is refused
    datum: Option<NaiveDate>,
}

/// A transfer booking between two own payment accounts that is not reversed.
struct Transit {
    id: i64,
    nummer: String,
    datum: NaiveDate,
    soll: String,
    haben: String,
    betrag: Decimal,
    /// (Konto, Bankkonto_ID) of the lines it is linked with already
    linked: Vec<(String, Option<i64>)>,
}

/// What suggestions are made from (loaded once per request).
/// An order a prepayment may be for (suggestion "Vorkasse zu Bestellung …"):
/// a sent purchase order `BE…` or the supplier's order number of order lines,
/// not invoiced by a released document yet.
struct OrderRef {
    /// the number looked for in the purpose
    nummer: String,
    /// a purchase order (else an order number)
    bestellung_id: Option<i64>,
    adr_id: i64,
    partner: String,
    /// gross (see [`order_refs`])
    summe: Option<Decimal>,
}

struct Context {
    docs: Vec<Doc>,
    orders: Vec<OrderRef>,
    transits: Vec<Transit>,
    /// the account mapping valid today (the ledger account of a line's payment account)
    acc: Option<Accounts>,
}

/// Number `n` (its letters and digits) in the purpose as a whole word: no
/// letter or digit right before or after it; blanks and punctuation between
/// its characters are allowed (bank purposes break lines anywhere). Works on
/// characters, never on byte offsets.
fn has_own_number(purpose: &str, n: &str) -> bool {
    let want: Vec<char> = n.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_uppercase).collect();
    if want.len() < 4 {
        return false;
    }
    let p: Vec<char> = purpose.chars().flat_map(char::to_uppercase).collect();
    'start: for s in 0..p.len() {
        if p[s] != want[0] || (s > 0 && p[s - 1].is_alphanumeric()) {
            continue;
        }
        let (mut i, mut k) = (s, 0);
        while k < want.len() {
            match p.get(i) {
                Some(c) if *c == want[k] => k += 1,
                Some(c) if !c.is_alphanumeric() => {}
                _ => continue 'start,
            }
            i += 1;
        }
        if p.get(i).is_none_or(|c| !c.is_alphanumeric()) {
            return true;
        }
    }
    false
}

/// A supplier's number as a whole token of the purpose (at least 4
/// characters with a digit); long ones also with blanks removed.
fn has_foreign_number(purpose: &str, n: &str) -> bool {
    let n = n.trim().to_uppercase();
    if n.chars().count() < 4 || !n.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    let p = purpose.to_uppercase();
    let mut from = 0;
    while let Some(i) = p[from..].find(&n) {
        let (s, e) = (from + i, from + i + n.len());
        let before = p[..s].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after = p[e..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        if before && after {
            return true;
        }
        from = s + n.chars().next().map(char::len_utf8).unwrap_or(1);
    }
    compact(&n).len() >= 6 && has_own_number(&p, &n)
}

/// Words of a name (lower case, at least 3 characters, no legal forms).
fn name_words(s: &str) -> BTreeSet<String> {
    const FORMS: &[&str] = &["gmbh", "co", "kg", "ag", "ug", "ohg", "gbr", "ek", "e.k.", "mbh", "und", "the", "ltd", "inc", "sarl", "srl"];
    s.split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|w| w.chars().count() >= 3 && !FORMS.contains(&w.as_str()))
        .collect()
}

/// Same name: every significant word of the shorter one in the other.
fn same_name(a: &str, b: &str) -> bool {
    let (x, y) = (name_words(a), name_words(b));
    let (small, big) = if x.len() <= y.len() { (x, y) } else { (y, x) };
    !small.is_empty() && small.iter().all(|w| big.contains(w))
}

/// Transfer bookings (`geldtransit`) that are not reversed, with the lines linked to them.
async fn transits_tx(tx: &mut Tx) -> Result<Vec<Transit>> {
    if !journal::available(&tx.schema) {
        return Ok(Vec::new());
    }
    let t = journal::TABLE;
    let sql = format!(
        "SELECT b.ID, b.Buchungsnr, b.Belegdatum, b.Soll_Konto, b.Haben_Konto, {} FROM {t} b WHERE b.Buchungsfall = 'geldtransit' \
         AND b.Storno_Von_ID IS NULL AND NOT EXISTS (SELECT 1 FROM {t} x WHERE x.Storno_Von_ID = b.ID) ORDER BY b.ID",
        dcol(tx.backend, "b.Betrag")
    );
    let mut out = Vec::new();
    for r in tx.query(&sql, &[]).await? {
        let Some(datum) = date(&r, "belegdatum") else { continue };
        out.push(Transit {
            id: r.int("id").unwrap_or_default(),
            nummer: text(&r, "buchungsnr"),
            datum,
            soll: text(&r, "soll_konto"),
            haben: text(&r, "haben_konto"),
            betrag: decimal::fixed(dec(&r, "betrag")?.unwrap_or_default(), Scale::Money),
            linked: Vec::new(),
        });
    }
    if !out.is_empty() && tx.schema.has_table(PARTS) {
        let sql = format!("SELECT t.Buchung_ID, u.Konto, u.Bankkonto_ID FROM {PARTS} t JOIN {LINES} u ON u.ID = t.Umsatz_ID WHERE t.Geloest_Am IS NULL AND t.Vorlage = 'geldtransit'");
        for r in tx.query(&sql, &[]).await? {
            let b = r.int("buchung_id").unwrap_or_default();
            if let Some(x) = out.iter_mut().find(|x| x.id == b) {
                x.linked.push((text(&r, "konto"), r.int("bankkonto_id")));
            }
        }
    }
    Ok(out)
}

/// Orders for prepayment suggestions: sent purchase orders and the
/// supplier's order numbers of order lines – still open (an order line not
/// stored or cancelled; a purchase order with such a line or without any)
/// and without a released document of that purchase order or order number.
/// The lines of a purchase order are net (prices of the offers); suppliers
/// charge VAT to a Kleinunternehmer too, so the payment is always compared
/// with the gross: the sum of each priced line's net × (1 + its rate), each
/// line rounded to cents. Neither a purchase order line nor a supplier offer
/// stores a rate: every line takes the standard rate valid on the order's
/// date (`elager_ust_satz`), else 19 %.
async fn order_refs(tx: &mut Tx) -> Result<Vec<OrderRef>> {
    let mut out = Vec::new();
    let mut invoiced_po: BTreeSet<i64> = BTreeSet::new();
    let mut invoiced_nr: BTreeSet<(i64, String)> = BTreeSet::new();
    for r in tx.query(&format!("SELECT Adr_ID, Bestellung_ID, Lieferant_Auftrag FROM {} WHERE Status = 'freigegeben'", incoming::TABLE), &[]).await? {
        if let Some(b) = r.int("bestellung_id") {
            invoiced_po.insert(b);
        }
        if let (Some(a), Some(n)) = (r.int("adr_id"), r.text("lieferant_auftrag")) {
            invoiced_nr.insert((a, super::we_re::norm_order(&n)));
        }
    }
    let done = format!("({}, {})", super::codes::BEST_EINGELAGERT, super::codes::BEST_STORNIERT);
    let po = super::purchase_order::TABLE;
    if tx.schema.has_table(po) {
        // the net line totals of the sent purchase orders
        let mut nets: HashMap<i64, Vec<Decimal>> = HashMap::new();
        if tx.schema.has_table(super::purchase_order::POS) {
            let sql = format!(
                "SELECT p.Bestellung_ID, {} FROM {} p JOIN {po} b ON b.ID = p.Bestellung_ID WHERE b.Status = 'versendet' AND p.Gesamt IS NOT NULL",
                dcol(tx.backend, "p.Gesamt"),
                super::purchase_order::POS
            );
            for r in tx.query(&sql, &[]).await? {
                if let (Some(b), Some(n)) = (r.int("bestellung_id"), dec(&r, "gesamt")?) {
                    nets.entry(b).or_default().push(n);
                }
            }
        }
        let mut rates: HashMap<NaiveDate, Decimal> = HashMap::new();
        // purchase orders whose order lines are all stored or cancelled
        let mut closed: BTreeSet<i64> = BTreeSet::new();
        if tx.schema.has_table(super::purchase_order::POS) && tx.schema.has_table("bestellen") {
            let sql = format!(
                "SELECT bp.Bestellung_ID, SUM(CASE WHEN l.Status IN {done} THEN 0 ELSE 1 END) AS offen FROM {} bp JOIN bestellen l ON l.ID = bp.Bestellen_ID GROUP BY bp.Bestellung_ID",
                super::purchase_order::POS
            );
            for r in tx.query(&sql, &[]).await? {
                if let (Some(b), Some(0)) = (r.int("bestellung_id"), r.int("offen")) {
                    closed.insert(b);
                }
            }
        }
        let sql = format!("SELECT b.ID, b.Nummer, b.Datum, b.Adr_ID, COALESCE(b.Lieferant_Name, a.Firma, a.Bezeichnung) AS partner, {} FROM {po} b LEFT JOIN adr a ON a.ID = b.Adr_ID WHERE b.Status = 'versendet'", dcol(tx.backend, "b.Summe"));
        for r in tx.query(&sql, &[]).await? {
            let (Some(id), Some(adr)) = (r.int("id"), r.int("adr_id")) else { continue };
            if invoiced_po.contains(&id) || closed.contains(&id) {
                continue;
            }
            let on = date(&r, "datum").unwrap_or_else(super::today);
            let rate = match rates.get(&on) {
                Some(v) => *v,
                None => {
                    let v = standard_rate(tx, on).await?;
                    rates.insert(on, v);
                    v
                }
            };
            // the priced lines; a purchase order without them: its stored sum
            let lines = match nets.remove(&id) {
                Some(l) => l,
                None => dec(&r, "summe")?.into_iter().collect(),
            };
            let summe = (!lines.is_empty()).then(|| lines.iter().map(|n| gross_of(*n, rate)).sum());
            out.push(OrderRef { nummer: text(&r, "nummer"), bestellung_id: Some(id), adr_id: adr, partner: text(&r, "partner"), summe });
        }
    }
    if tx.schema.has_table("bestellen") {
        let sql = format!(
            "SELECT l.Auftrag, CASE WHEN l.UseLief12 = 2 THEN l.Lief2_Adr_ID ELSE l.Lief1_Adr_ID END AS adr_id, COALESCE(a.Firma, a.Bezeichnung) AS partner \
             FROM bestellen l LEFT JOIN adr a ON a.ID = CASE WHEN l.UseLief12 = 2 THEN l.Lief2_Adr_ID ELSE l.Lief1_Adr_ID END \
             WHERE l.Auftrag IS NOT NULL AND l.Auftrag <> '' AND (l.Status IS NULL OR l.Status NOT IN {done})"
        );
        let mut seen: BTreeSet<(i64, String)> = BTreeSet::new();
        for r in tx.query(&sql, &[]).await? {
            let (Some(adr), Some(n)) = (r.int("adr_id").filter(|a| *a > 0), r.text("auftrag")) else { continue };
            let key = (adr, super::we_re::norm_order(&n));
            if invoiced_nr.contains(&key) || !seen.insert(key) {
                continue;
            }
            out.push(OrderRef { nummer: n.trim().to_string(), bestellung_id: None, adr_id: adr, partner: text(&r, "partner"), summe: None });
        }
    }
    Ok(out)
}

/// Gross of the net line total `net` at `rate` percent, rounded to cents.
pub(crate) fn gross_of(net: Decimal, rate: Decimal) -> Decimal {
    decimal::fixed(net * (Decimal::ONE + rate / Decimal::ONE_HUNDRED), Scale::Money)
}

/// The standard VAT rate (percent) valid on `on`, else 19.
async fn standard_rate(tx: &mut Tx, on: NaiveDate) -> Result<Decimal> {
    let stored = match tx.schema.has_table("elager_ust_satz") {
        true => super::sales::vat_rate(tx, "S", super::sales::LEVEL_NORMAL, on).await?.map(|v| v.rate),
        false => None,
    };
    Ok(stored.unwrap_or(Decimal::new(19, 0)))
}

/// A payment matches a gross order sum within a cent (each line is rounded).
pub(crate) fn same_gross(summe: Decimal, amount: Decimal) -> bool {
    (decimal::fixed(summe, Scale::Money) - decimal::fixed(amount, Scale::Money)).abs() <= Decimal::new(1, 2)
}

impl Transit {
    /// Line `l` (ledger account `sachkonto` of its payment account) may be the
    /// other side of this transfer: same amount, the money on the right side,
    /// at most 5 days apart, and not linked from this payment account yet.
    fn fits(&self, l: &LineRow, sachkonto: &str) -> bool {
        let side = if l.betrag > Decimal::ZERO { &self.soll } else { &self.haben };
        side == sachkonto
            && self.betrag == decimal::fixed(l.betrag.abs(), Scale::Money)
            && (self.datum - l.buchungstag).num_days().abs() <= 5
            && !self.linked.iter().any(|(k, b)| *k == l.konto && *b == l.bankkonto_id)
    }
}

impl Context {
    async fn load(db: &Db) -> Result<Context> {
        let schema = db.schema().await.clone();
        let mut docs = Vec::new();
        // IBANs of the addresses (bank accounts table)
        let mut adr_ibans: HashMap<i64, BTreeSet<String>> = HashMap::new();
        if schema.has_table(sales_company::BANK) {
            for r in db.query(&format!("SELECT Adr_ID, IBAN FROM {} WHERE Adr_ID IS NOT NULL AND Aktiv = 1", sales_company::BANK), &[]).await? {
                if let (Some(a), Some(i)) = (r.int("adr_id"), r.text("iban")) {
                    adr_ibans.entry(a).or_default().insert(iban_key(&i));
                }
            }
        }
        // invoices: their number and the numbers of their cancellations/credit notes
        let items = journal::open_items(db, None).await?;
        let mut storno: HashMap<i64, Vec<String>> = HashMap::new();
        if !items.is_empty() {
            for r in db.query(&format!("SELECT DISTINCT Rechnung_ID, Belegnr FROM {} WHERE Rechnung_ID IS NOT NULL AND Belegart = 'Storno'", journal::TABLE), &[]).await? {
                if let (Some(id), Some(nr)) = (r.int("rechnung_id"), r.text("belegnr")) {
                    storno.entry(id).or_default().push(nr);
                }
            }
        }
        for o in items {
            let mut own: Vec<String> = o.nummer.iter().cloned().collect();
            own.extend(storno.remove(&o.rechnung_id).unwrap_or_default());
            docs.push(Doc {
                art: INVOICE,
                id: o.rechnung_id,
                adr_id: o.adr_id,
                own: own.iter().map(|n| compact(n)).filter(|n| !n.is_empty()).collect(),
                foreign: Vec::new(),
                nummer: o.nummer.clone().unwrap_or_else(|| o.rechnung_id.to_string()),
                partner: o.kunde_name.clone(),
                saldo: o.saldo,
                ibans: o.adr_id.and_then(|a| adr_ibans.get(&a).cloned()).unwrap_or_default(),
                datum: o.datum,
            });
        }
        // incoming documents: EB number, the supplier's number, the IBAN of the document
        if incoming::available(&schema) {
            let payables = incoming::open_payables(db, None).await?;
            let mut doc_iban: HashMap<i64, String> = HashMap::new();
            if !payables.is_empty() {
                for r in db.query(&format!("SELECT ID, Lieferant_IBAN FROM {} WHERE Status = 'freigegeben' AND Lieferant_IBAN IS NOT NULL", incoming::TABLE), &[]).await? {
                    if let (Some(id), Some(i)) = (r.int("id"), r.text("lieferant_iban")) {
                        doc_iban.insert(id, iban_key(&i));
                    }
                }
            }
            for p in payables {
                let mut ibans = p.adr_id.and_then(|a| adr_ibans.get(&a).cloned()).unwrap_or_default();
                ibans.extend(doc_iban.get(&p.eingangsbeleg_id).cloned());
                ibans.retain(|i| !i.is_empty());
                docs.push(Doc {
                    art: INCOMING,
                    id: p.eingangsbeleg_id,
                    adr_id: p.adr_id,
                    own: vec![compact(&p.belegnr)],
                    foreign: p.fremd_belegnr.iter().cloned().collect(),
                    nummer: p.belegnr.clone(),
                    partner: p.lieferant_name.clone().unwrap_or_default(),
                    saldo: p.saldo,
                    ibans,
                    datum: p.belegdatum,
                });
            }
        }
        let mut tx = db.begin_read().await?;
        let transits = transits_tx(&mut tx).await?;
        let acc = Accounts::on(&mut tx, super::today()).await.ok();
        let orders = if super::prepayment::available(&schema) { order_refs(&mut tx).await? } else { Vec::new() };
        drop(tx);
        Ok(Context { docs, orders, transits, acc })
    }

    /// The suggestions for line `l`, best first (at most 6).
    fn suggest(&self, l: &LineRow) -> Vec<Suggestion> {
        let amount = l.betrag.abs();
        let purpose = [l.verwendungszweck.as_deref(), l.end_to_end_id.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
        let iban = l.gegen_iban.as_deref().map(iban_key).filter(|i| !i.is_empty());
        let money_in = l.betrag > Decimal::ZERO;
        // open documents per address (for "the only open item of this payer")
        let mut per_adr: HashMap<(i64, &str), usize> = HashMap::new();
        for d in &self.docs {
            if let Some(a) = d.adr_id {
                *per_adr.entry((a, d.art)).or_default() += 1;
            }
        }
        let mut out: Vec<Suggestion> = Vec::new();
        // documents to pay in full by this line, named in the purpose / of the counterparty
        let (mut named, mut of_payer): (Vec<&Doc>, Vec<&Doc>) = (Vec::new(), Vec::new());
        for d in &self.docs {
            // which way the money goes decides payment or refund
            let aktion = match (d.art, money_in, d.saldo > Decimal::ZERO) {
                (INVOICE, true, true) | (INCOMING, false, true) => PAYMENT,
                (INVOICE, false, false) | (INCOMING, true, false) => REFUND,
                _ => continue,
            };
            let open = d.saldo.abs();
            if aktion == REFUND && amount > open {
                continue;
            }
            let shown_open = money(open);
            let fit = if amount == open {
                "Betrag stimmt mit dem offenen Betrag überein".to_string()
            } else if amount < open {
                format!("Teilbetrag: {} von {shown_open} offen", money(amount))
            } else {
                format!("Betrag {} größer als offen {shown_open} (Überzahlung nur ausdrücklich)", money(amount))
            };
            let exact = amount == open;
            let what = match (d.art, aktion) {
                (INVOICE, PAYMENT) => "Rechnungsnummer",
                (INVOICE, _) => "Rechnungs- bzw. Gutschriftsnummer",
                _ => "Belegnummer",
            };
            let by_number = d.own.iter().find(|n| has_own_number(&purpose, n)).cloned();
            let by_foreign = if by_number.is_none() { d.foreign.iter().find(|n| has_foreign_number(&purpose, n)).cloned() } else { None };
            let by_iban = iban.as_ref().is_some_and(|i| d.ibans.contains(i));
            // a document dated after the bank day: an invoice payment cannot be
            // earlier, an incoming document can (prepayment, like `early`)
            if aktion == PAYMENT && (d.art == INCOMING || d.datum.is_none_or(|x| x <= l.buchungstag)) {
                if by_number.is_some() || by_foreign.is_some() {
                    named.push(d);
                } else if by_iban {
                    of_payer.push(d);
                }
            }
            let (conf, why) = if let Some(n) = by_number {
                let shown = if d.art == INVOICE && compact(&d.nummer) != n { format!("{n} (zu {})", d.nummer) } else { d.nummer.clone() };
                (if exact { 100 } else if amount < open { 92 } else { 90 }, format!("{what} {shown} im Verwendungszweck; {fit}"))
            } else if let Some(n) = by_foreign {
                (if exact { 95 } else if amount < open { 88 } else { 86 }, format!("Rechnungsnummer des Lieferanten {n} im Verwendungszweck ({}); {fit}", d.nummer))
            } else if by_iban {
                let only = d.adr_id.is_some_and(|a| per_adr.get(&(a, d.art)).copied().unwrap_or(0) == 1);
                let who = if money_in { "Zahlers" } else { "Empfängers" };
                match (exact, only) {
                    (true, _) => (80, format!("IBAN des {who} gehört zu {}; {fit}", d.partner)),
                    (false, true) => (50, format!("IBAN des {who} gehört zu {}, einziger offener Posten; {fit}", d.partner)),
                    (false, false) => (30, format!("IBAN des {who} gehört zu {}; {fit}", d.partner)),
                }
            } else if d.art == INCOMING && l.gegen_name.as_deref().is_some_and(|n| same_name(n, &d.partner)) {
                (if exact { 60 } else { 25 }, format!("Name {} passt zum Lieferanten {}; {fit}", l.gegen_name.as_deref().unwrap_or(""), d.partner))
            } else {
                continue;
            };
            out.push(Suggestion {
                art: d.art.into(),
                id: d.id,
                aktion: aktion.into(),
                nummer: d.nummer.clone(),
                partner: d.partner.clone(),
                offen: decimal::fixed(d.saldo, Scale::Money),
                betrag: decimal::fixed(amount, Scale::Money),
                konfidenz: conf,
                grund: why,
                teilzahlung: amount < open,
                ueberzahlung: aktion == PAYMENT && amount > open,
                hinweis: early(d, l, aktion == PAYMENT),
                teile: Vec::new(),
                vorkasse: None,
            });
        }
        // a collective payment: several numbers in the purpose, or the amount is
        // the sum of several open items of the same counterparty
        if named.len() >= 2 {
            out.extend(combination(&named, amount, true));
        }
        if !out.iter().any(|s| s.art == COMBINATION && s.konfidenz >= 90) {
            let mut by_adr: BTreeMap<i64, Vec<&Doc>> = BTreeMap::new();
            for d in of_payer.iter().chain(named.iter()) {
                if let Some(a) = d.adr_id {
                    by_adr.entry(a).or_default().push(d);
                }
            }
            for docs in by_adr.values().filter(|v| v.len() >= 2) {
                if let Some(c) = subset_sum(docs, amount) {
                    out.extend(combination(&c, amount, false));
                }
            }
        }
        // a prepayment (Vorkasse): money out naming an order not invoiced yet
        if !money_in {
            for o in &self.orders {
                let named = match o.bestellung_id {
                    Some(_) => has_own_number(&purpose, &o.nummer),
                    None => has_foreign_number(&purpose, &o.nummer),
                };
                if !named {
                    continue;
                }
                let exact = o.summe.is_some_and(|s| same_gross(s, amount));
                let what = if o.bestellung_id.is_some() { "Bestellung" } else { "Auftragsnummer" };
                out.push(Suggestion {
                    art: PREPAY.into(),
                    id: o.bestellung_id.unwrap_or_default(),
                    aktion: PAYMENT.into(),
                    nummer: o.nummer.clone(),
                    partner: o.partner.clone(),
                    offen: decimal::fixed(o.summe.unwrap_or(amount), Scale::Money),
                    betrag: decimal::fixed(amount, Scale::Money),
                    konfidenz: if exact { 75 } else { 65 },
                    grund: format!(
                        "Vorkasse zu {what} {} ({}) – noch keine Rechnung: {what} im Verwendungszweck{}",
                        o.nummer,
                        o.partner,
                        if exact { "; Betrag stimmt mit der Bestellsumme überein" } else { "" }
                    ),
                    teilzahlung: false,
                    ueberzahlung: false,
                    hinweis: None,
                    teile: Vec::new(),
                    vorkasse: Some(PrepayRef {
                        adr_id: Some(o.adr_id),
                        lieferant_auftrag: if o.bestellung_id.is_none() { Some(o.nummer.clone()) } else { None },
                        bestellung_id: o.bestellung_id,
                        ..Default::default()
                    }),
                });
            }
        }
        // the other side of a transfer between own accounts that is booked already
        if let Some(sachkonto) = self.acc.as_ref().and_then(|a| a.payment(&l.konto, l.bankkonto_id).ok()) {
            for t in self.transits.iter().filter(|t| t.fits(l, &sachkonto)) {
                out.push(Suggestion {
                    art: TRANSIT.into(),
                    id: t.id,
                    aktion: LINK.into(),
                    nummer: t.nummer.clone(),
                    partner: format!("{} an {}", t.soll, t.haben),
                    offen: t.betrag,
                    betrag: decimal::fixed(amount, Scale::Money),
                    konfidenz: 85,
                    grund: format!(
                        "Geldtransit {} vom {} über {} ({} an {}) ist schon gebucht – mit dieser Buchung verknüpfen statt doppelt buchen",
                        t.nummer,
                        de(t.datum),
                        money(t.betrag),
                        t.soll,
                        t.haben
                    ),
                    teilzahlung: false,
                    ueberzahlung: false,
                    hinweis: None,
                    teile: Vec::new(),
                    vorkasse: None,
                });
            }
        }
        out.sort_by(|a, b| b.konfidenz.cmp(&a.konfidenz).then(a.art.cmp(&b.art)).then(a.id.cmp(&b.id)));
        out.dedup_by(|a, b| a.art == COMBINATION && b.art == COMBINATION && a.teile == b.teile);
        out.truncate(6);
        out
    }
}

/// A payment dated before the document is refused by the payment functions:
/// the reason, shown on the suggestion. Not for the payment of an incoming
/// document (`payment`): a prepayment (Vorkasse) is booked on its own date.
fn early(d: &Doc, l: &LineRow, payment: bool) -> Option<String> {
    if payment && d.art == INCOMING {
        return None;
    }
    let datum = d.datum.filter(|x| l.buchungstag < *x)?;
    Some(format!(
        "Zahlung vom {} liegt vor dem {} {} vom {}: eine Vorauszahlung bucht ElagER nicht – {} prüfen oder den Umsatz anders buchen",
        de(l.buchungstag),
        if d.art == INVOICE { "Rechnungsdatum der Rechnung" } else { "Belegdatum des Eingangsbelegs" },
        d.nummer,
        de(datum),
        if d.art == INVOICE { "Rechnungsdatum" } else { "Belegdatum" }
    ))
}

/// At most 5 of `docs` (the oldest 12 tried) whose open amounts add up to `amount` exactly.
fn subset_sum<'a>(docs: &[&'a Doc], amount: Decimal) -> Option<Vec<&'a Doc>> {
    let mut v: Vec<&Doc> = docs.to_vec();
    v.sort_by_key(|d| (d.datum, d.id));
    v.dedup_by_key(|d| (d.art, d.id));
    v.truncate(12);
    fn walk<'a>(v: &[&'a Doc], start: usize, left: Decimal, pick: &mut Vec<&'a Doc>, size: usize) -> bool {
        if pick.len() == size {
            return left.is_zero();
        }
        for i in start..v.len() {
            let o = v[i].saldo;
            if o <= left {
                pick.push(v[i]);
                if walk(v, i + 1, left - o, pick, size) {
                    return true;
                }
                pick.pop();
            }
        }
        false
    }
    for size in 2..=5.min(v.len()) {
        let mut pick = Vec::new();
        if walk(&v, 0, amount, &mut pick, size) {
            return Some(pick);
        }
    }
    None
}

/// A combination suggestion over `docs` (each paid in full, the last one
/// partly when they add up to more than `amount`; none when they add up to less).
fn combination(docs: &[&Doc], amount: Decimal, named: bool) -> Option<Suggestion> {
    let mut v: Vec<&Doc> = docs.to_vec();
    v.sort_by_key(|d| (d.datum, d.id));
    v.dedup_by_key(|d| (d.art, d.id));
    if v.len() < 2 || v.len() > 5 {
        return None;
    }
    let total: Decimal = v.iter().map(|d| d.saldo).sum();
    if total < amount {
        return None;
    }
    let mut left = amount;
    let mut teile = Vec::new();
    for d in &v {
        if left <= Decimal::ZERO {
            break;
        }
        let b = d.saldo.min(left);
        left -= b;
        teile.push(SuggestionPart { art: d.art.into(), id: d.id, nummer: d.nummer.clone(), offen: decimal::fixed(d.saldo, Scale::Money), betrag: decimal::fixed(b, Scale::Money) });
    }
    if teile.len() < 2 {
        return None;
    }
    let exact = total == amount;
    let numbers = teile.iter().map(|t| t.nummer.as_str()).collect::<Vec<_>>().join(", ");
    let mut partners: Vec<&str> = v.iter().map(|d| d.partner.as_str()).collect();
    partners.dedup();
    let grund = match (named, exact) {
        (true, true) => format!("Sammelzahlung: {numbers} im Verwendungszweck, Summe {} stimmt mit dem Betrag überein", money(total)),
        (true, false) => format!("Sammelzahlung: {numbers} im Verwendungszweck, Summe offen {} größer als der Betrag – der letzte Beleg teilweise", money(total)),
        (false, _) => format!("Sammelzahlung: Summe der {} offenen Posten {numbers} von {} ergibt genau den Betrag", teile.len(), partners.join(", ")),
    };
    Some(Suggestion {
        art: COMBINATION.into(),
        id: 0,
        aktion: PAYMENT.into(),
        nummer: numbers,
        partner: partners.join(", "),
        offen: decimal::fixed(total, Scale::Money),
        betrag: decimal::fixed(amount, Scale::Money),
        konfidenz: match (named, exact) {
            (true, true) => 98,
            (true, false) => 70,
            (false, _) => 75,
        },
        grund,
        teilzahlung: !exact,
        ueberzahlung: false,
        hinweis: None,
        teile,
        vorkasse: None,
    })
}

// ---------------------------------------------------------------------------
// Confirm, template, ignore, unlink
// ---------------------------------------------------------------------------

/// What a line is confirmed with: one document (`art`, `id`) for the whole
/// amount, or several parts (`teile`, a collective payment) adding up to it.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConfirmInput {
    /// rechnung | eingangsbeleg (without `teile`)
    #[serde(default)]
    pub art: String,
    /// its ID (without `teile`)
    #[serde(default)]
    pub id: i64,
    /// pay more than is open, or a document that is paid already (only after the user agreed)
    #[serde(default)]
    pub ueberzahlung: bool,
    /// a collective payment: the parts, their amounts add up to the line's amount
    #[serde(default)]
    pub teile: Vec<PartInput>,
}

/// A part of a confirmation.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartInput {
    /// rechnung | eingangsbeleg | vorlage
    pub art: String,
    /// the document (rechnung, eingangsbeleg)
    pub id: Option<i64>,
    /// without sign; required with several parts
    pub betrag: Option<Decimal>,
    /// vorlage: nebenkosten | privatentnahme | privateinlage | geldtransit
    pub vorlage: Option<String>,
    /// vorlage geldtransit: the other payment account and its own bank account
    pub gegenkonto: Option<String>,
    pub gegen_bankkonto_id: Option<i64>,
    /// vorlage: booking text (default from the line)
    pub text: Option<String>,
    /// vorkasse (or vorlage vorkasse): the prepayment's reference – supplier,
    /// the supplier's order number, purchase order, order line or document
    #[serde(flatten)]
    pub vorkasse: PrepayRef,
}

/// What a prepayment booked from a bank line refers to (`prepayment::Input`).
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct PrepayRef {
    pub adr_id: Option<i64>,
    pub lieferant_auftrag: Option<String>,
    pub bestellung_id: Option<i64>,
    pub bestellen_id: Option<i64>,
    pub eingangsbeleg_id: Option<i64>,
    /// paid for a fixed asset (no expense in the EÜR)
    #[serde(default)]
    pub anlage: bool,
}

/// Result of a confirmation, template booking or unlink.
#[derive(Debug, Clone, Serialize)]
pub struct Done {
    pub umsatz: LineRow,
    /// booking numbers written
    pub buchungen: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnungen: Vec<String>,
}

fn kind(art: &str) -> Result<&'static str> {
    match art.trim().to_lowercase().as_str() {
        INVOICE => Ok(INVOICE),
        INCOMING => Ok(INCOMING),
        TEMPLATE | PREPAY => Ok(TEMPLATE),
        a => Err(invalid(format!("Art „{a}“ unbekannt: rechnung, eingangsbeleg, vorlage oder vorkasse"))),
    }
}

fn check_open(l: &LineRow) -> Result<()> {
    if l.status != OPEN {
        return Err(conflict(format!("Umsatz {} ist {}: nur offene Umsätze lassen sich zuordnen (vorher lösen)", l.id, l.status)));
    }
    if !l.waehrung.eq_ignore_ascii_case("EUR") {
        return Err(invalid(format!("Umsatz {} ist in {}: das Journal führt Euro", l.id, l.waehrung)));
    }
    Ok(())
}

/// A checked part: kind, document or template, amount.
#[derive(Debug, Clone)]
struct Part {
    art: &'static str,
    id: Option<i64>,
    betrag: Decimal,
    vorlage: Option<String>,
    gegenkonto: Option<String>,
    gegen_bankkonto_id: Option<i64>,
    text: Option<String>,
    vorkasse: PrepayRef,
}

/// The parts of a confirmation of line `l`: one for the whole amount without
/// `teile`; with `teile` each positive, no document twice, the sum the line's amount.
fn parts(l: &LineRow, input: &ConfirmInput) -> Result<Vec<Part>> {
    let amount = l.betrag.abs();
    if input.teile.is_empty() {
        let art = kind(&input.art)?;
        if art == TEMPLATE {
            return Err(invalid("Vorlage ohne Teile: „Mit Vorlage buchen“ verwenden"));
        }
        return Ok(vec![Part { art, id: Some(input.id), betrag: amount, vorlage: None, gegenkonto: None, gegen_bankkonto_id: None, text: None, vorkasse: PrepayRef::default() }]);
    }
    if input.teile.len() > 20 {
        return Err(invalid("Höchstens 20 Teile je Umsatz"));
    }
    let single = input.teile.len() == 1;
    let mut out: Vec<Part> = Vec::new();
    for (i, t) in input.teile.iter().enumerate() {
        let n = i + 1;
        let art = kind(&t.art)?;
        let betrag = match t.betrag {
            Some(b) => Scale::Money.check(b, "Betrag")?,
            None if single => amount,
            None => return Err(invalid(format!("Teil {n}: Betrag fehlt"))),
        };
        if betrag <= Decimal::ZERO {
            return Err(invalid(format!("Teil {n}: Betrag muss größer als 0 sein")));
        }
        let (id, vorlage) = match art {
            TEMPLATE => {
                let v = match t.art.trim().eq_ignore_ascii_case(PREPAY) {
                    true => PREPAY.to_string(),
                    false => t.vorlage.as_deref().map(|v| v.trim().to_lowercase()).unwrap_or_default(),
                };
                if !TEMPLATES.contains(&v.as_str()) && v != PREPAY {
                    return Err(invalid(format!("Teil {n}: Vorlage „{v}“ unbekannt: nebenkosten, privatentnahme, privateinlage, geldtransit oder vorkasse")));
                }
                (None, Some(v))
            }
            _ => (Some(t.id.ok_or_else(|| invalid(format!("Teil {n}: id des Belegs fehlt")))?), None),
        };
        if id.is_some() && out.iter().any(|p| p.art == art && p.id == id) {
            return Err(invalid(format!("Teil {n}: derselbe Beleg zweimal – einen Teil mit dem ganzen Betrag angeben")));
        }
        out.push(Part { art, id, betrag, vorlage, gegenkonto: t.gegenkonto.clone(), gegen_bankkonto_id: t.gegen_bankkonto_id, text: t.text.clone(), vorkasse: t.vorkasse.clone() });
    }
    let sum: Decimal = out.iter().map(|p| p.betrag).sum();
    if sum != amount {
        return Err(invalid(format!("Die Teile ergeben {}, der Umsatz beträgt {}: die Summe muss genau stimmen (Rest z. B. mit einer Vorlage buchen)", money(sum), money(amount))));
    }
    Ok(out)
}

/// The customer's account the money came from (an active one of the invoice's address with the line's IBAN).
async fn counter_account(tx: &mut Tx, l: &LineRow, invoice: i64) -> Result<Option<i64>> {
    let Some(i) = l.gegen_iban.as_deref().map(iban_key) else { return Ok(None) };
    if !tx.schema.has_table(sales_company::BANK) {
        return Ok(None);
    }
    let ids: Vec<i64> = tx
        .query(
            &format!("SELECT k.ID FROM {} k WHERE k.IBAN = ? AND k.Aktiv = 1 AND k.Adr_ID = (SELECT r.Adr_ID FROM elager_rechnung r WHERE r.ID = ?)", sales_company::BANK),
            &[Value::Text(i), Value::Int(invoice)],
        )
        .await?
        .iter()
        .filter_map(|r| r.int("id"))
        .collect();
    Ok(if ids.len() == 1 { ids.first().copied() } else { None })
}

/// The head booking among `numbers` (a payment or refund: money against the document).
async fn head_booking(tx: &mut Tx, numbers: &[String]) -> Result<i64> {
    for nr in numbers.iter().rev() {
        let sql = format!("{} WHERE Buchungsnr = ?", journal::select_for(tx.backend, &tx.schema));
        if let Some(r) = tx.query_one(&sql, &[Value::Text(nr.clone())]).await? {
            let b = journal::booking_of(&r)?;
            if b.belegart == journal::KIND_PAYMENT && [BANK, CASH, PAYPAL].contains(&b.buchungsfall.as_str()) {
                return Ok(b.id);
            }
        }
    }
    Err(anyhow!("Zahlungsbuchung nicht gefunden ({})", numbers.join(", ")))
}

/// Sets line `line` to `zugeordnet` with its first part's booking and document.
async fn link(tx: &mut Tx, actor: &Actor, line: i64, booking: i64, rechnung: Option<i64>, beleg: Option<i64>, vorlage: Option<&str>) -> Result<()> {
    tx.execute_owned(
        &format!("UPDATE {LINES} SET Status = 'zugeordnet', Buchung_ID = ?, Rechnung_ID = ?, Eingangsbeleg_ID = ?, Vorlage = ?, Grund = NULL, Erledigt_Am = ?, Erledigt_Von = ? WHERE ID = ?"),
        vec![
            Value::Int(booking),
            opt_int(rechnung),
            opt_int(beleg),
            vorlage.map(|v| Value::Text(v.into())).unwrap_or(Value::Null),
            Value::DateTime(crate::db::value::now()),
            opt_text(&actor.user),
            Value::Int(line),
        ],
    )
    .await?;
    Ok(())
}

/// `e` with `what: ` before its message, of the same kind (HTTP status).
fn prefixed(e: anyhow::Error, what: &str) -> anyhow::Error {
    use super::DomainError as D;
    match e.downcast::<D>() {
        Ok(D::NotFound(m)) => not_found(format!("{what}: {m}")),
        Ok(D::Invalid(m)) => invalid(format!("{what}: {m}")),
        Ok(D::Conflict(m)) => conflict(format!("{what}: {m}")),
        Ok(other) => other.into(),
        Err(e) => e.context(what.to_string()),
    }
}

/// A part as booked: its head booking and what it was booked with.
struct BookedPart {
    nr: i64,
    art: &'static str,
    buchung_id: i64,
    rechnung: Option<i64>,
    beleg: Option<i64>,
    vorlage: Option<String>,
    betrag: Decimal,
    fremd: bool,
}

/// Stores the parts and links the line with the first.
async fn store_parts(tx: &mut Tx, actor: &Actor, line: i64, parts: &[BookedPart]) -> Result<()> {
    let first = parts.first().ok_or_else(|| anyhow!("Umsatz {line}: keine Buchung"))?;
    let m = decimal::param(Scale::Money);
    for p in parts {
        insert(
            tx,
            &format!(
                "INSERT INTO {PARTS} (Umsatz_ID, Nr, Art, Buchung_ID, Rechnung_ID, Eingangsbeleg_ID, Vorlage, Betrag, Fremdbuchung, Erfasst_Am, Erfasst_Von) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, {m}, ?, ?, ?)"
            ),
            vec![
                Value::Int(line),
                Value::Int(p.nr),
                Value::Text(p.art.into()),
                Value::Int(p.buchung_id),
                opt_int(p.rechnung),
                opt_int(p.beleg),
                p.vorlage.clone().map(Value::Text).unwrap_or(Value::Null),
                dval(p.betrag),
                Value::Int(i64::from(p.fremd)),
                Value::DateTime(crate::db::value::now()),
                opt_text(&actor.user),
            ],
        )
        .await?;
    }
    let rechnung = parts.iter().find_map(|p| p.rechnung);
    let beleg = parts.iter().find_map(|p| p.beleg);
    let vorlage = parts.iter().find_map(|p| p.vorlage.clone());
    link(tx, actor, line, first.buchung_id, rechnung, beleg, vorlage.as_deref()).await
}

/// Refuses paying an invoice more than is open (or one that is paid) unless the user agreed.
async fn invoice_guard(tx: &mut Tx, id: i64, betrag: Decimal, ueberzahlung: bool) -> Result<()> {
    if ueberzahlung {
        return Ok(());
    }
    let Some(open) = journal::invoice_open_tx(tx, id).await? else { return Ok(()) };
    let nr = tx.scalar("SELECT Nummer FROM elager_rechnung WHERE ID = ?", &[Value::Int(id)]).await?.as_str().map(str::to_string).unwrap_or_else(|| id.to_string());
    if open <= Decimal::ZERO {
        return Err(conflict(format!("Rechnung {nr} ist bezahlt (offen {}): eine weitere Zahlung nur ausdrücklich als Überzahlung (ueberzahlung: true) – Guthaben des Kunden", money(open))));
    }
    if betrag > open {
        return Err(invalid(format!(
            "Zahlbetrag {} ist größer als der offene Betrag {} der Rechnung {nr}: eine Überzahlung (Guthaben des Kunden) nur ausdrücklich (ueberzahlung: true)",
            money(betrag),
            money(open)
        )));
    }
    Ok(())
}

/// Books `amount` of line `l` (money out) as a prepayment to a supplier
/// (`prepayment::record_tx`, dated the line's booking day).
async fn prepayment_part(tx: &mut Tx, actor: &Actor, l: &LineRow, amount: Decimal, r: &PrepayRef, text: Option<String>, ueberzahlung: bool) -> Result<(BookedPart, Vec<String>, Vec<String>)> {
    if l.betrag > Decimal::ZERO {
        return Err(invalid("Vorkasse nur für Abbuchungen (Betrag negativ)"));
    }
    let input = super::prepayment::Input {
        adr_id: r.adr_id,
        lieferant_auftrag: r.lieferant_auftrag.clone(),
        bestellung_id: r.bestellung_id,
        bestellen_id: r.bestellen_id,
        eingangsbeleg_id: r.eingangsbeleg_id,
        am: Some(l.buchungstag),
        betrag: Some(amount),
        konto: Some(l.konto.clone()),
        bankkonto_id: if l.konto == BANK { l.bankkonto_id } else { None },
        gebuehr: None,
        text: text.filter(|t| !t.trim().is_empty()),
        ueberzahlung,
        anlage: r.anlage,
    };
    let rec = Box::pin(super::prepayment::record_tx(tx, actor, &input)).await?;
    let bp = BookedPart {
        nr: 1,
        art: TEMPLATE,
        buchung_id: rec.vorkasse.buchung_id,
        rechnung: None,
        beleg: rec.eingangsbeleg_id,
        vorlage: Some(PREPAY.into()),
        betrag: amount,
        fremd: false,
    };
    Ok((bp, rec.buchungen, rec.warnungen))
}

/// Books part `p` of line `l` with the existing functions.
async fn book_part(tx: &mut Tx, actor: &Actor, l: &LineRow, nr: i64, p: &Part, ueberzahlung: bool) -> Result<(BookedPart, Vec<String>, Vec<String>)> {
    let bank = if l.konto == BANK { l.bankkonto_id } else { None };
    let money_in = l.betrag > Decimal::ZERO;
    let amount = p.betrag;
    let (buchungen, warnungen, rechnung, beleg) = match (p.art, money_in, p.id) {
        (TEMPLATE, _, _) if p.vorlage.as_deref() == Some(PREPAY) => {
            let (bp, nrs, w) = prepayment_part(tx, actor, l, amount, &p.vorkasse, p.text.clone(), ueberzahlung).await?;
            return Ok((BookedPart { nr, ..bp }, nrs, w));
        }
        (TEMPLATE, _, _) => {
            // part of a confirmation (with the payment parts): in a locked month it moves to the
            // first open one like the payments, the line's date stays in the text
            let vorlage = p.vorlage.clone().unwrap_or_default();
            let moved = journal::shifted_date(tx, l.buchungstag).await?;
            let text = match moved {
                Some(_) => {
                    let base = p.text.clone().filter(|x| !x.trim().is_empty()).unwrap_or_else(|| template_text(&vorlage.trim().to_lowercase(), l));
                    Some(moved_text(&base, l.buchungstag))
                }
                None => p.text.clone(),
            };
            let t = TemplateInput {
                vorlage,
                gegenkonto: p.gegenkonto.clone(),
                gegen_bankkonto_id: p.gegen_bankkonto_id,
                text,
                datum: moved,
                ..Default::default()
            };
            let (b, w) = template_booking(tx, actor, l, &t, amount).await?;
            let bp = BookedPart { nr, art: TEMPLATE, buchung_id: b.id, rechnung: None, beleg: None, vorlage: p.vorlage.clone(), betrag: amount, fremd: false };
            return Ok((bp, vec![b.buchungsnr], w));
        }
        (INVOICE, true, Some(id)) => {
            invoice_guard(tx, id, amount, ueberzahlung).await?;
            let gegen = counter_account(tx, l, id).await?;
            let q = journal::PaymentInput { am: Some(l.buchungstag), betrag: Some(amount), konto: Some(l.konto.clone()), bankkonto_id: bank, gegen_bankkonto_id: gegen, skonto: None, gebuehr: None };
            let r = journal::record_payment_tx(tx, actor, id, &q).await?;
            (r.buchungen, r.warnungen, Some(id), None)
        }
        (INVOICE, false, Some(id)) => {
            let gegen = counter_account(tx, l, id).await?;
            let q = journal::RefundInput { am: Some(l.buchungstag), betrag: Some(amount), konto: Some(l.konto.clone()), bankkonto_id: bank, gegen_bankkonto_id: gegen };
            let r = journal::refund_tx(tx, actor, id, &q).await?;
            (r.buchungen, r.warnungen, Some(id), None)
        }
        (INCOMING, false, Some(id)) => {
            let q = incoming::PaymentInput { am: Some(l.buchungstag), betrag: Some(amount), konto: Some(l.konto.clone()), bankkonto_id: bank, gebuehr: None, ueberzahlung, text: None };
            let r = incoming::record_payment_tx(tx, actor, id, &q).await?;
            (r.buchungen, r.warnungen, None, Some(id))
        }
        (INCOMING, true, Some(id)) => {
            let q = incoming::RefundInput { am: Some(l.buchungstag), betrag: Some(amount), konto: Some(l.konto.clone()), bankkonto_id: bank };
            let r = incoming::record_refund_tx(tx, actor, id, &q).await?;
            (r.buchungen, r.warnungen, None, Some(id))
        }
        _ => return Err(invalid("Beleg fehlt")),
    };
    let head = head_booking(tx, &buchungen).await?;
    Ok((BookedPart { nr, art: p.art, buchung_id: head, rechnung, beleg, vorlage: None, betrag: amount, fremd: false }, buchungen, warnungen))
}

/// Confirms line `id` with an invoice or incoming document – or several and a
/// template for the rest (collective payment): books each part with the
/// existing functions and links the line, all in one transaction.
pub async fn confirm(db: &Db, actor: &Actor, id: i64, input: &ConfirmInput) -> Result<Done> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    let l = locked_line(&mut tx, id).await?;
    check_open(&l)?;
    let ps = parts(&l, input)?;
    let (mut buchungen, mut warnungen, mut booked) = (Vec::new(), Vec::new(), Vec::new());
    for (i, p) in ps.iter().enumerate() {
        let (b, nrs, w) = book_part(&mut tx, actor, &l, i as i64 + 1, p, input.ueberzahlung).await.map_err(|e| {
            if ps.len() > 1 {
                let what = p.id.map(|d| format!("{} {d}", p.art)).or(p.vorlage.clone()).unwrap_or_default();
                prefixed(e, &format!("Teil {} ({what})", i + 1))
            } else {
                e
            }
        })?;
        buchungen.extend(nrs);
        warnungen.extend(w);
        booked.push(b);
    }
    store_parts(&mut tx, actor, id, &booked).await?;
    let umsatz = line_tx(&mut tx, id).await?;
    tx.commit().await?;
    tracing::info!("Umsatz {id} ({}) zugeordnet ({} Teile): {} ({})", money(l.betrag), booked.len(), buchungen.join(", "), actor.user);
    Ok(Done { umsatz, buchungen, warnungen })
}

/// What [`confirm`] would book (MCP dry run): nothing is written.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub umsatz_id: i64,
    pub betrag: Decimal,
    pub konto: String,
    pub datum: NaiveDate,
    /// the booking date when `datum` lies in a locked month (payments; a template part is refused there)
    pub gebucht_am: NaiveDate,
    pub teile: Vec<PlanPart>,
    pub hinweise: Vec<String>,
}

/// A part of a [`Plan`].
#[derive(Debug, Clone, Serialize)]
pub struct PlanPart {
    pub art: String,
    pub id: Option<i64>,
    pub vorlage: Option<String>,
    /// zahlung | erstattung | vorlage
    pub aktion: String,
    pub nummer: String,
    pub partner: String,
    pub betrag: Decimal,
    pub offen_vorher: Option<Decimal>,
    pub offen_nachher: Option<Decimal>,
}

/// An issued invoice that is not among the open items (paid, or with a credit), for the plan of an over-payment.
async fn paid_invoice(db: &Db, id: i64) -> Result<Option<Doc>> {
    let mut tx = db.begin_read().await?;
    let Some(saldo) = journal::invoice_open_tx(&mut tx, id).await? else { return Ok(None) };
    let Some(r) = tx.query_one("SELECT Nummer, Kunde_Name, Datum, Adr_ID FROM elager_rechnung WHERE ID = ?", &[Value::Int(id)]).await? else { return Ok(None) };
    let nummer = r.text("nummer").unwrap_or_else(|| id.to_string());
    Ok(Some(Doc {
        art: INVOICE,
        id,
        adr_id: r.int("adr_id"),
        own: vec![compact(&nummer)],
        foreign: Vec::new(),
        nummer,
        partner: text(&r, "kunde_name"),
        saldo,
        ibans: BTreeSet::new(),
        datum: date(&r, "datum"),
    }))
}

/// The plan of [`confirm`] for line `id` (checks what can be checked without writing).
pub async fn plan(db: &Db, id: i64, input: &ConfirmInput) -> Result<Plan> {
    require(&*db.schema().await)?;
    let mut tx = db.begin_read().await?;
    let l = line_tx(&mut tx, id).await?;
    drop(tx);
    check_open(&l)?;
    let ps = parts(&l, input)?;
    let ctx = Context::load(db).await?;
    let money_in = l.betrag > Decimal::ZERO;
    let mut hinweise = Vec::new();
    let mut teile = Vec::new();
    for p in &ps {
        if p.art == TEMPLATE {
            teile.push(PlanPart {
                art: TEMPLATE.into(),
                id: None,
                vorlage: p.vorlage.clone(),
                aktion: TEMPLATE.into(),
                nummer: p.vorlage.clone().unwrap_or_default(),
                partner: String::new(),
                betrag: decimal::fixed(p.betrag, Scale::Money),
                offen_vorher: None,
                offen_nachher: None,
            });
            hinweise.push(match p.vorlage.as_deref() {
                Some(PREPAY) => "Vorkasse: Geleistete Anzahlungen an das Zahlungskonto am Buchungstag des Umsatzes; die Freigabe der passenden Rechnung verrechnet sie (Verbindlichkeiten an Geleistete Anzahlungen)".to_string(),
                v => format!("Vorlage {}: als Eigenbeleg gebucht, in einem festgeschriebenen Monat wie die Zahlungen zum ersten offenen Monat (Text „Umsatz vom …“)", v.unwrap_or("")),
            });
            if p.vorlage.as_deref() == Some(PREPAY) && money_in {
                hinweise.push("Vorkasse nur für Abbuchungen – wird abgewiesen".into());
            }
            continue;
        }
        let pid = p.id.unwrap_or_default();
        let what = if p.art == INVOICE { "Rechnung" } else { "Eingangsbeleg" };
        let paid;
        let d = match ctx.docs.iter().find(|d| d.art == p.art && d.id == pid) {
            Some(d) => d,
            // a paid invoice is shown when the user agreed to an over-payment (confirm books it then)
            None if p.art == INVOICE && money_in && input.ueberzahlung => {
                paid = paid_invoice(db, pid).await?.ok_or_else(|| not_found(format!("Rechnung {pid} nicht gefunden oder nicht ausgestellt")))?;
                &paid
            }
            None => return Err(conflict(format!("{what} {pid} hat keinen offenen Betrag (oder gibt es nicht)"))),
        };
        let aktion = match (p.art, money_in) {
            (INVOICE, true) | (INCOMING, false) => PAYMENT,
            _ => REFUND,
        };
        let overpay = aktion == PAYMENT && input.ueberzahlung && d.saldo <= Decimal::ZERO;
        if (aktion == PAYMENT) != (d.saldo > Decimal::ZERO) && !overpay {
            hinweise.push(format!("Die Richtung passt nicht: {} hat {} – die Buchung wird abgewiesen", d.nummer, if d.saldo > Decimal::ZERO { "einen offenen Betrag" } else { "ein Guthaben" }));
        }
        let open = if overpay { Decimal::ZERO } else { d.saldo.abs() };
        if p.betrag > open {
            hinweise.push(match aktion {
                PAYMENT if input.ueberzahlung => format!("{}: Überzahlung {} mehr als offen – Guthaben", d.nummer, money(p.betrag - open)),
                PAYMENT => format!("{}: mehr als offen – nur mit ueberzahlung=true (Zustimmung des Nutzers), sonst abgewiesen", d.nummer),
                _ => format!("{}: mehr als das Guthaben – wird abgewiesen", d.nummer),
            });
        } else if p.betrag < open {
            hinweise.push(format!("{}: Teilbetrag, danach noch {} offen", d.nummer, money(open - p.betrag)));
        }
        hinweise.extend(early(d, &l, aktion == PAYMENT));
        let sign = if d.saldo > Decimal::ZERO || overpay { Decimal::ONE } else { -Decimal::ONE };
        teile.push(PlanPart {
            art: p.art.into(),
            id: p.id,
            vorlage: None,
            aktion: aktion.into(),
            nummer: d.nummer.clone(),
            partner: d.partner.clone(),
            betrag: decimal::fixed(p.betrag, Scale::Money),
            offen_vorher: Some(decimal::fixed(d.saldo, Scale::Money)),
            offen_nachher: Some(decimal::fixed(d.saldo - sign * p.betrag, Scale::Money)),
        });
    }
    let bd = super::periods::booking_date(db, l.buchungstag).await?;
    hinweise.extend(bd.hinweis.clone());
    Ok(Plan {
        umsatz_id: id,
        betrag: decimal::fixed(l.betrag.abs(), Scale::Money),
        konto: l.konto.clone(),
        datum: l.buchungstag,
        gebucht_am: bd.gebucht_am,
        teile,
        hinweise,
    })
}

/// Booking an unmatched line with a template.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct TemplateInput {
    /// nebenkosten | privatentnahme | privateinlage | geldtransit
    pub vorlage: String,
    /// geldtransit: the other payment account (bank, kasse, paypal)
    pub gegenkonto: Option<String>,
    /// geldtransit to/from another own bank account: its ID
    pub gegen_bankkonto_id: Option<i64>,
    /// default the line's booking day (a locked month is refused: manual booking)
    pub datum: Option<NaiveDate>,
    /// default from the line (at most 60 characters)
    pub text: Option<String>,
    pub projekt_id: Option<i64>,
    /// geldtransit: link the line with this existing transfer booking (booked
    /// from the other account's side) instead of booking again
    pub buchung_id: Option<i64>,
    /// geldtransit: book although a matching transfer booking exists
    #[serde(default)]
    pub doppelt: bool,
    /// vorkasse: what the prepayment refers to
    #[serde(flatten)]
    pub vorkasse: PrepayRef,
}

/// The default text of a template booking: what and from the line, at most 60 characters.
/// The text of a template part moved out of a locked month: "… (Umsatz vom <date>)", at most 60 characters.
fn moved_text(base: &str, datum: NaiveDate) -> String {
    let note = format!("Umsatz vom {}", de(datum));
    let room = ledger::TEXT_MAX.saturating_sub(note.chars().count() + 3);
    let base = base.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(room).collect::<String>();
    format!("{} ({note})", base.trim_end())
}

fn template_text(vorlage: &str, l: &LineRow) -> String {
    let what = match vorlage {
        "nebenkosten" => "Gebühr",
        "privatentnahme" => "Privatentnahme",
        "privateinlage" => "Privateinlage",
        _ => "Geldtransit",
    };
    let from = l.verwendungszweck.as_deref().or(l.buchungstext.as_deref()).or(l.gegen_name.as_deref()).unwrap_or("");
    let s = format!("{what} {}", from.split_whitespace().collect::<Vec<_>>().join(" "));
    s.chars().take(ledger::TEXT_MAX).collect::<String>().trim_end().to_string()
}

/// Books `amount` of line `l` with template `t` (`ledger::post_manual_tx`);
/// a transfer that is booked already (from the other account) is refused
/// unless `doppelt`.
async fn template_booking(tx: &mut Tx, actor: &Actor, l: &LineRow, t: &TemplateInput, amount: Decimal) -> Result<(journal::Booking, Vec<String>)> {
    let vorlage = t.vorlage.trim().to_lowercase();
    if !TEMPLATES.contains(&vorlage.as_str()) {
        return Err(invalid(format!("Vorlage „{vorlage}“ für Umsätze unbekannt: nebenkosten, privatentnahme, privateinlage oder geldtransit")));
    }
    let money_in = l.betrag > Decimal::ZERO;
    match vorlage.as_str() {
        "nebenkosten" | "privatentnahme" if money_in => return Err(invalid(format!("Vorlage {vorlage} nur für Abbuchungen (Betrag negativ)"))),
        "privateinlage" if !money_in => return Err(invalid("Vorlage privateinlage nur für Gutschriften (Betrag positiv)")),
        _ => {}
    }
    let bank = if l.konto == BANK { l.bankkonto_id } else { None };
    let mut warnungen = Vec::new();
    let (von, nach, von_bank, nach_bank) = if vorlage == "geldtransit" {
        let other = journal::payment_account(Some(t.gegenkonto.as_deref().ok_or_else(|| invalid("Geldtransit: gegenkonto (bank, kasse, paypal) angeben"))?))?.to_string();
        if other != BANK && t.gegen_bankkonto_id.is_some() {
            return Err(invalid("gegen_bankkonto_id nur beim Gegenkonto bank angeben"));
        }
        let ob = if other == BANK { journal::own_bank_account(tx, t.gegen_bankkonto_id).await? } else { None };
        // the same transfer booked already from the other side?
        let acc = Accounts::on(tx, t.datum.unwrap_or(l.buchungstag)).await?;
        let (mine, theirs) = (acc.payment(&l.konto, bank)?, acc.payment(&other, ob)?);
        let (soll, haben) = if money_in { (&mine, &theirs) } else { (&theirs, &mine) };
        let twins: Vec<Transit> = transits_tx(tx).await?.into_iter().filter(|x| x.fits(l, &mine) && x.betrag == decimal::fixed(amount, Scale::Money) && &x.soll == soll && &x.haben == haben).collect();
        if let Some(x) = twins.first() {
            let msg = format!(
                "Geldtransit {} vom {} über {} ({} an {}) ist schon gebucht – mit dieser Buchung verknüpfen (buchung_id {}) statt doppelt buchen",
                x.nummer,
                de(x.datum),
                money(x.betrag),
                x.soll,
                x.haben,
                x.id
            );
            if !t.doppelt {
                return Err(conflict(format!("{msg}; ausdrücklich doppelt buchen nur mit doppelt: true")));
            }
            warnungen.push(format!("{msg} – trotzdem gebucht"));
        }
        if money_in { (Some(other), Some(l.konto.clone()), ob, bank) } else { (Some(l.konto.clone()), Some(other), bank, ob) }
    } else {
        (None, None, bank, None)
    };
    let m = ledger::ManualInput {
        vorlage: Some(vorlage.clone()),
        belegdatum: Some(t.datum.unwrap_or(l.buchungstag)),
        betrag: Some(amount),
        text: Some(t.text.clone().filter(|x| !x.trim().is_empty()).unwrap_or_else(|| template_text(&vorlage, l))),
        soll: None,
        haben: None,
        konto: Some(l.konto.clone()),
        von,
        nach,
        bezug: None,
        projekt_id: t.projekt_id,
        bankkonto_id: von_bank,
        nach_bankkonto_id: nach_bank,
        gegen: None,
        negativ: false,
    };
    Ok((ledger::post_manual_tx(tx, actor, &m).await?, warnungen))
}

/// Links line `l` with the existing transfer booking `booking` (written from
/// the other account's side): nothing is booked.
async fn link_transit(tx: &mut Tx, l: &LineRow, booking: i64) -> Result<Transit> {
    let acc = Accounts::on(tx, l.buchungstag).await?;
    let mine = acc.payment(&l.konto, if l.konto == BANK { l.bankkonto_id } else { None })?;
    let all = transits_tx(tx).await?;
    let x = all
        .into_iter()
        .find(|x| x.id == booking)
        .ok_or_else(|| conflict(format!("Buchung {booking} ist kein (unstornierter) Geldtransit")))?;
    if !x.fits(l, &mine) {
        return Err(conflict(format!(
            "Geldtransit {} ({} an {}, {} am {}) passt nicht zu Umsatz {}: Betrag, Konto {mine} auf der richtigen Seite und höchstens 5 Tage Abstand nötig, nicht schon von diesem Konto verknüpft",
            x.nummer,
            x.soll,
            x.haben,
            money(x.betrag),
            de(x.datum),
            l.id
        )));
    }
    Ok(x)
}

/// Books line `id` with a template (`ledger::post_manual`) – or links it with
/// an existing transfer booking (`buchung_id`) – and links it.
pub async fn book_template(db: &Db, actor: &Actor, id: i64, input: &TemplateInput) -> Result<Done> {
    require(&*db.schema().await)?;
    let vorlage = input.vorlage.trim().to_lowercase();
    if !TEMPLATES.contains(&vorlage.as_str()) && vorlage != PREPAY {
        return Err(invalid(format!("Vorlage „{vorlage}“ für Umsätze unbekannt: nebenkosten, privatentnahme, privateinlage, geldtransit oder vorkasse")));
    }
    let mut tx = db.begin(&actor.user).await?;
    let l = locked_line(&mut tx, id).await?;
    check_open(&l)?;
    let amount = l.betrag.abs();
    let (part, buchungen, warnungen) = match input.buchung_id {
        _ if vorlage == PREPAY => {
            if input.buchung_id.is_some() || input.gegenkonto.is_some() || input.datum.is_some() || input.projekt_id.is_some() {
                return Err(invalid("Vorkasse: nur Bezug (adr_id, lieferant_auftrag, bestellung_id, bestellen_id, eingangsbeleg_id) und Text angeben – Datum und Konto kommen vom Umsatz"));
            }
            prepayment_part(&mut tx, actor, &l, amount, &input.vorkasse, input.text.clone(), false).await?
        }
        Some(b) => {
            if vorlage != "geldtransit" {
                return Err(invalid("buchung_id nur bei der Vorlage geldtransit"));
            }
            let x = link_transit(&mut tx, &l, b).await?;
            let part = BookedPart { nr: 1, art: TEMPLATE, buchung_id: x.id, rechnung: None, beleg: None, vorlage: Some(vorlage.clone()), betrag: amount, fremd: true };
            (part, Vec::new(), vec![format!("Mit dem Geldtransit {} verknüpft: nichts neu gebucht", x.nummer)])
        }
        None => {
            let (b, w) = template_booking(&mut tx, actor, &l, input, amount).await?;
            let part = BookedPart { nr: 1, art: TEMPLATE, buchung_id: b.id, rechnung: None, beleg: None, vorlage: Some(vorlage.clone()), betrag: amount, fremd: false };
            (part, vec![b.buchungsnr], w)
        }
    };
    store_parts(&mut tx, actor, id, &[part]).await?;
    let umsatz = line_tx(&mut tx, id).await?;
    tx.commit().await?;
    tracing::info!("Umsatz {id} ({}) mit Vorlage {vorlage} erledigt: {} ({})", money(l.betrag), buchungen.join(", "), actor.user);
    Ok(Done { umsatz, buchungen, warnungen })
}

/// Marks line `id` as ignored (nothing booked); `grund` is required.
pub async fn ignore(db: &Db, actor: &Actor, id: i64, grund: &str) -> Result<LineRow> {
    require(&*db.schema().await)?;
    let g = grund.trim();
    if g.is_empty() {
        return Err(invalid("Grund fehlt: warum wird der Umsatz nicht gebucht?"));
    }
    if g.chars().count() > 250 {
        return Err(invalid("Grund: höchstens 250 Zeichen"));
    }
    let mut tx = db.begin(&actor.user).await?;
    let l = locked_line(&mut tx, id).await?;
    if l.status != OPEN {
        return Err(conflict(format!("Umsatz {id} ist {}: nur offene Umsätze lassen sich ignorieren", l.status)));
    }
    tx.execute_owned(
        &format!("UPDATE {LINES} SET Status = 'ignoriert', Grund = ?, Erledigt_Am = ?, Erledigt_Von = ? WHERE ID = ?"),
        vec![Value::Text(g.into()), Value::DateTime(crate::db::value::now()), opt_text(&actor.user), Value::Int(id)],
    )
    .await?;
    let out = line_tx(&mut tx, id).await?;
    tx.commit().await?;
    tracing::info!("Umsatz {id} ignoriert: {g} ({})", actor.user);
    Ok(out)
}

/// Undoes line `id`: an ignored line is open again; a linked one gets the
/// bookings of all its parts reversed with the existing cancel functions
/// (dated `am`, default today) – unless reversed already, and except a part
/// that only links a transfer booked from the other side – in one
/// transaction; the parts are marked undone and the line is open again.
/// Reversing a transfer this line booked also releases the other account's
/// line linked to it (open again).
pub async fn unlink(db: &Db, actor: &Actor, id: i64, am: Option<NaiveDate>, grund: Option<&str>) -> Result<Done> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    let l = locked_line(&mut tx, id).await?;
    let (mut buchungen, mut warnungen) = (Vec::new(), Vec::new());
    match l.status.as_str() {
        IGNORED => {}
        LINKED if l.teile.is_empty() => return Err(anyhow!("Umsatz {id}: Zuordnung ohne Teile")),
        LINKED => {
            for p in l.teile.iter().rev() {
                let shown = p.buchungsnr.clone().unwrap_or_else(|| p.buchung_id.to_string());
                if p.fremdbuchung {
                    warnungen.push(format!("Verknüpfung mit dem Geldtransit {shown} gelöst: die Buchung bleibt (sie gehört zum anderen Konto)"));
                    continue;
                }
                if p.buchung_storniert {
                    warnungen.push(format!("Die Buchung {shown} war schon storniert: nur die Zuordnung wird gelöst"));
                    continue;
                }
                // a prepayment (Vorkasse): reversed as a whole (reclassification, payment, fee)
                if p.art == TEMPLATE && p.vorlage.as_deref() == Some(PREPAY) {
                    let pid = super::prepayment::by_booking_tx(&mut tx, p.buchung_id).await?.ok_or_else(|| anyhow!("Vorkasse zur Buchung {shown} fehlt"))?;
                    let r = Box::pin(super::prepayment::cancel_tx(&mut tx, actor, pid, am)).await?;
                    buchungen.extend(r.buchungen);
                    warnungen.extend(r.warnungen);
                    continue;
                }
                // a transfer this line booked may be linked from the other account's line
                if p.art == TEMPLATE {
                    let others: Vec<i64> = tx
                        .query(
                            &format!("SELECT Umsatz_ID FROM {PARTS} WHERE Buchung_ID = ? AND Geloest_Am IS NULL AND Fremdbuchung = 1 AND Umsatz_ID <> ?"),
                            &[Value::Int(p.buchung_id), Value::Int(id)],
                        )
                        .await?
                        .iter()
                        .filter_map(|r| r.int("umsatz_id"))
                        .collect();
                    // the other account's line linked to this transfer is released in the same transaction
                    for o in others {
                        let ol = locked_line(&mut tx, o).await?;
                        let rest = ol.teile.iter().filter(|t| !(t.fremdbuchung && t.buchung_id == p.buchung_id)).count();
                        if rest > 0 {
                            return Err(conflict(format!(
                                "Umsatz {o} ist mit {shown} und weiteren Buchungen verknüpft: erst Umsatz {o} lösen, dann diesen Umsatz"
                            )));
                        }
                        tx.execute_owned(
                            &format!("UPDATE {PARTS} SET Geloest_Am = ?, Geloest_Von = ? WHERE Umsatz_ID = ? AND Buchung_ID = ? AND Fremdbuchung = 1 AND Geloest_Am IS NULL"),
                            vec![Value::DateTime(crate::db::value::now()), opt_text(&actor.user), Value::Int(o), Value::Int(p.buchung_id)],
                        )
                        .await?;
                        tx.execute(
                            &format!("UPDATE {LINES} SET Status = 'offen', Buchung_ID = NULL, Rechnung_ID = NULL, Eingangsbeleg_ID = NULL, Vorlage = NULL, Grund = NULL, Erledigt_Am = NULL, Erledigt_Von = NULL WHERE ID = ?"),
                            &[Value::Int(o)],
                        )
                        .await?;
                        warnungen.push(format!("Umsatz {o} war mit dem Geldtransit {shown} verknüpft: diese Verknüpfung ist mit gelöst, Umsatz {o} ist wieder offen"));
                    }
                    let r = ledger::cancel_manual_tx(&mut tx, actor, p.buchung_id, am, grund).await?;
                    buchungen.push(r.buchungsnr);
                } else if p.art == INVOICE {
                    let r = journal::cancel_payment_tx(&mut tx, actor, p.buchung_id, am).await?;
                    buchungen.extend(r.buchungen);
                    warnungen.extend(r.warnungen);
                } else {
                    let r = incoming::cancel_payment_tx(&mut tx, actor, p.buchung_id, am).await?;
                    buchungen.extend(r.buchungen);
                    warnungen.extend(r.warnungen);
                }
            }
            tx.execute_owned(
                &format!("UPDATE {PARTS} SET Geloest_Am = ?, Geloest_Von = ? WHERE Umsatz_ID = ? AND Geloest_Am IS NULL"),
                vec![Value::DateTime(crate::db::value::now()), opt_text(&actor.user), Value::Int(id)],
            )
            .await?;
        }
        _ => return Err(conflict(format!("Umsatz {id} ist offen: nichts zu lösen"))),
    }
    tx.execute(
        &format!("UPDATE {LINES} SET Status = 'offen', Buchung_ID = NULL, Rechnung_ID = NULL, Eingangsbeleg_ID = NULL, Vorlage = NULL, Grund = NULL, Erledigt_Am = NULL, Erledigt_Von = NULL WHERE ID = ?"),
        &[Value::Int(id)],
    )
    .await?;
    let umsatz = line_tx(&mut tx, id).await?;
    tx.commit().await?;
    tracing::info!("Umsatz {id} gelöst ({}): {}", actor.user, buchungen.join(", "));
    Ok(Done { umsatz, buchungen, warnungen })
}

// ---------------------------------------------------------------------------
// Ledger accounts of the own bank accounts, opening booking
// ---------------------------------------------------------------------------

/// The ledger account of an own bank account (or of the cash box, PayPal) in the chart valid today.
#[derive(Debug, Clone, Serialize)]
pub struct LedgerAccount {
    /// bank | kasse | paypal
    pub konto: String,
    pub bankkonto_id: Option<i64>,
    pub bezeichnung: Option<String>,
    pub iban: Option<String>,
    pub standard: bool,
    pub kontenrahmen: String,
    /// mapped explicitly (case `bank_<id>`; cash box, PayPal: `kasse`, `paypal`)
    pub sachkonto: Option<String>,
    /// what bookings use: the explicit one, else the one of `bank`
    pub wirksam: Option<String>,
    /// a free number to confirm (none when mapped)
    pub vorschlag: Option<String>,
    /// further own bank accounts booking on the same ledger account
    pub geteilt_mit: Vec<i64>,
}

/// The ledger accounts of the active own bank accounts, of the cash box and of PayPal.
pub async fn ledger_accounts(db: &Db) -> Result<Vec<LedgerAccount>> {
    let own = sales_company::bank_accounts(db, None, false).await?;
    let mut tx = db.begin_read().await?;
    let acc = Accounts::on(&mut tx, super::today()).await?;
    let info = ledger::ChartInfo::load(&mut tx).await?;
    // accounts booked on already (by hand, too) are no free number
    let mut booked: BTreeSet<String> = BTreeSet::new();
    if journal::available(&tx.schema) {
        for side in ["Soll_Konto", "Haben_Konto"] {
            for r in tx.query(&format!("SELECT DISTINCT {side} AS k FROM {} WHERE Kontenrahmen = ?", journal::TABLE), &[Value::Text(acc.chart.clone())]).await? {
                booked.extend(r.text("k"));
            }
        }
    }
    drop(tx);
    let chart = acc.chart.clone();
    let bank = acc.get(BANK).ok();
    let mut out = Vec::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for a in own.iter().filter(|a| a.aktiv) {
        let Some(id) = a.id else { continue };
        let explicit = info.case(&chart, &journal::bank_case(id)).map(str::to_string);
        let wirksam = acc.payment(BANK, Some(id)).ok();
        out.push(LedgerAccount {
            konto: BANK.into(),
            bankkonto_id: Some(id),
            bezeichnung: a.bezeichnung.clone().or(a.bank.clone()),
            iban: Some(a.iban.clone()),
            standard: a.standard,
            kontenrahmen: chart.clone(),
            sachkonto: explicit,
            wirksam,
            vorschlag: None,
            geteilt_mit: Vec::new(),
        });
    }
    // who shares a ledger account
    let eff: Vec<(Option<i64>, Option<String>)> = out.iter().map(|l| (l.bankkonto_id, l.wirksam.clone())).collect();
    for l in out.iter_mut() {
        l.geteilt_mit = eff.iter().filter(|(i, w)| *i != l.bankkonto_id && w.is_some() && *w == l.wirksam).filter_map(|(i, _)| *i).collect();
    }
    // suggestions: the standard account keeps the one of `bank`; the others
    // the next number after it in the same hundred that no booking case and no booking uses
    let used: BTreeSet<String> = [BANK, CASH, PAYPAL].iter().filter_map(|c| info.case(&chart, c)).map(str::to_string).chain(out.iter().filter_map(|l| l.sachkonto.clone())).collect();
    taken.extend(used);
    taken.extend(booked);
    let first_shared = out.iter().position(|l| l.sachkonto.is_none() && l.standard).or_else(|| out.iter().position(|l| l.sachkonto.is_none()));
    for (i, l) in out.iter_mut().enumerate() {
        if l.sachkonto.is_some() {
            continue;
        }
        if Some(i) == first_shared && bank.is_some() {
            l.vorschlag = bank.clone();
            continue;
        }
        let Some(b) = bank.as_deref().and_then(|b| b.parse::<u32>().ok()) else { continue };
        let end = (b / 100 + 1) * 100;
        let free = |n: &u32| {
            let k = n.to_string();
            !taken.contains(&k) && info.cases_of(&chart, &k).is_empty() && info.account(&chart, &k).and_then(|x| x.typ.as_deref()).is_none_or(|t| t == ledger::ASSET)
        };
        // prefer a number of the chart, else any free one
        let pick = (b + 1..end).filter(free).find(|n| info.account(&chart, &n.to_string()).is_some()).or_else(|| (b + 1..end).find(free));
        if let Some(n) = pick {
            let k = n.to_string();
            taken.insert(k.clone());
            l.vorschlag = Some(k);
        }
    }
    out.push(LedgerAccount {
        konto: CASH.into(),
        bankkonto_id: None,
        bezeichnung: None,
        iban: None,
        standard: false,
        kontenrahmen: chart.clone(),
        sachkonto: info.case(&chart, CASH).map(str::to_string),
        wirksam: acc.get(CASH).ok(),
        vorschlag: None,
        geteilt_mit: Vec::new(),
    });
    out.push(LedgerAccount {
        konto: PAYPAL.into(),
        bankkonto_id: None,
        bezeichnung: Some("PayPal".into()),
        iban: None,
        standard: false,
        kontenrahmen: chart.clone(),
        sachkonto: info.case(&chart, PAYPAL).map(str::to_string),
        wirksam: acc.get(PAYPAL).ok(),
        vorschlag: None,
        geteilt_mit: Vec::new(),
    });
    Ok(out)
}

/// Maps own bank account `bankkonto_id` to ledger account `konto` (case
/// `bank_<id>`) in the chart valid today; empty clears the mapping (the
/// account of `bank` is used again).
pub async fn set_ledger_account(db: &Db, actor: &Actor, bankkonto_id: i64, konto: Option<&str>) -> Result<LedgerAccount> {
    let own = sales_company::bank_accounts(db, None, true).await?;
    let a = own.iter().find(|a| a.id == Some(bankkonto_id)).ok_or_else(|| not_found(format!("Eigenes Bankkonto {bankkonto_id} nicht gefunden")))?;
    let mut tx = db.begin_read().await?;
    let acc = Accounts::on(&mut tx, super::today()).await?;
    let info = ledger::ChartInfo::load(&mut tx).await?;
    drop(tx);
    let case = journal::bank_case(bankkonto_id);
    let konto = konto.map(str::trim).filter(|k| !k.is_empty()).map(sales_company::check_account).transpose()?;
    if let Some(k) = &konto {
        let other: Vec<String> = info.cases_of(&acc.chart, k).into_iter().filter(|c| c != &case && c != BANK).collect();
        if !other.is_empty() {
            return Err(conflict(format!("Sachkonto {k} ist schon dem Buchungsfall {} zugeordnet: je Bankkonto ein eigenes Geldkonto wählen", other.join(", "))));
        }
        if let Some(t) = info.account(&acc.chart, k).and_then(|x| x.typ.as_deref()) {
            if t != ledger::ASSET {
                return Err(invalid(format!("Sachkonto {k} ist im {} kein Aktivkonto ({t}): ein Bankkonto braucht ein Geldkonto", acc.chart)));
            }
        }
    }
    let label = format!("Bank {}", a.bezeichnung.clone().or(a.bank.clone()).unwrap_or_else(|| a.iban.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect()));
    sales_company::set_account(db, actor, &acc.chart, &case, konto.as_deref(), Some(&label)).await?;
    tracing::info!("Bankkonto {bankkonto_id}: Sachkonto {} ({})", konto.as_deref().unwrap_or("wie bank"), actor.user);
    ledger_accounts(db).await?.into_iter().find(|l| l.bankkonto_id == Some(bankkonto_id)).ok_or_else(|| anyhow!("Bankkonto {bankkonto_id} verschwunden"))
}

/// The opening booking of a payment account: the existing one, or a proposal
/// from the first statement's opening balance.
#[derive(Debug, Clone, Serialize)]
pub struct OpeningProposal {
    pub konto: String,
    pub bankkonto_id: Option<i64>,
    pub sachkonto: Option<String>,
    /// the opening booking that exists (not reversed)
    pub buchung_id: Option<i64>,
    pub buchungsnr: Option<String>,
    pub gebucht_datum: Option<NaiveDate>,
    pub gebucht_betrag: Option<Decimal>,
    /// proposal: cut-off day and balance (signed) from the first statement
    pub datum: Option<NaiveDate>,
    pub betrag: Option<Decimal>,
    pub quelle: Option<String>,
}

/// The opening booking of payment account `konto` (bank with `bankkonto_id`, or paypal).
pub async fn opening_proposal(db: &Db, konto: &str, bankkonto_id: Option<i64>) -> Result<OpeningProposal> {
    require(&*db.schema().await)?;
    let konto = journal::payment_account(Some(konto))?;
    let mut tx = db.begin_read().await?;
    let bk = if konto == BANK { journal::own_bank_account(&mut tx, bankkonto_id).await? } else { None };
    let acc = Accounts::on(&mut tx, super::today()).await?;
    let sachkonto = acc.payment(konto, bk).ok();
    let mut out = OpeningProposal { konto: konto.into(), bankkonto_id: bk, sachkonto: sachkonto.clone(), buchung_id: None, buchungsnr: None, gebucht_datum: None, gebucht_betrag: None, datum: None, betrag: None, quelle: None };
    if let Some(k) = &sachkonto {
        let t = journal::TABLE;
        let sql = format!(
            "SELECT b.ID, b.Buchungsnr, b.Belegdatum, b.Soll_Konto, {} FROM {t} b WHERE b.Buchungsfall = ? AND b.Kontenrahmen = ? AND (b.Soll_Konto = ? OR b.Haben_Konto = ?) \
             AND b.Storno_Von_ID IS NULL AND NOT EXISTS (SELECT 1 FROM {t} x WHERE x.Storno_Von_ID = b.ID) ORDER BY b.ID",
            dcol(tx.backend, "b.Betrag")
        );
        if let Some(r) = tx.query(&sql, &[Value::Text(ledger::OPENING.into()), Value::Text(acc.chart.clone()), Value::Text(k.clone()), Value::Text(k.clone())]).await?.first() {
            let b = dec(r, "betrag")?.unwrap_or_default();
            out.buchung_id = r.int("id");
            out.buchungsnr = r.text("buchungsnr");
            out.gebucht_datum = date(r, "belegdatum");
            out.gebucht_betrag = Some(decimal::fixed(if text(r, "soll_konto") == *k { b } else { -b }, Scale::Money));
        }
    }
    let (cond, mut p) = match bk {
        Some(b) => (" AND Bankkonto_ID = ?", vec![Value::Int(b)]),
        None => (" AND Bankkonto_ID IS NULL", Vec::new()),
    };
    let mut params = vec![Value::Text(konto.into())];
    params.append(&mut p);
    let sql = format!(
        "SELECT ID, Format, Von, Auszug_Nr, {} FROM {STATEMENTS} WHERE Konto = ?{cond} AND Anfangssaldo IS NOT NULL AND Von IS NOT NULL ORDER BY Von, ID",
        dcol(tx.backend, "Anfangssaldo")
    );
    if let Some(r) = tx.query(&sql, &params).await?.first() {
        out.datum = date(r, "von");
        out.betrag = dec(r, "anfangssaldo")?.map(|d| decimal::fixed(d, Scale::Money));
        out.quelle = Some(format!(
            "Anfangssaldo des ersten Kontoauszugs ({} {}, ab {})",
            text(r, "format"),
            r.text("auszug_nr").unwrap_or_else(|| format!("Nr. {}", r.int("id").unwrap_or_default())),
            out.datum.map(de).unwrap_or_default()
        ));
    }
    Ok(out)
}

/// An opening booking.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OpeningInput {
    /// bank | kasse | paypal
    pub konto: String,
    pub bankkonto_id: Option<i64>,
    /// the cut-off day
    pub datum: NaiveDate,
    /// the balance on that day, signed (negative: overdraft)
    pub betrag: Decimal,
    /// saldenvortrag (default) | privateinlage
    pub gegen: Option<String>,
    pub text: Option<String>,
}

/// Books the opening balance of a payment account (`ledger::post_manual`, template `eroeffnung`): once per ledger account, before its other bookings.
pub async fn opening(db: &Db, actor: &Actor, input: &OpeningInput) -> Result<journal::Booking> {
    let betrag = Scale::Money.check(input.betrag, "Betrag")?;
    if betrag.is_zero() {
        return Err(invalid("Anfangsbestand 0,00 €: keine Eröffnungsbuchung nötig"));
    }
    let konto = journal::payment_account(Some(&input.konto))?;
    let text = input.text.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| {
        let what = match konto {
            BANK => "Bank",
            CASH => "Kasse",
            _ => "PayPal",
        };
        format!("Eröffnung {what} zum {}", de(input.datum))
    });
    let m = ledger::ManualInput {
        vorlage: Some(ledger::OPENING.into()),
        belegdatum: Some(input.datum),
        betrag: Some(betrag.abs()),
        text: Some(text),
        konto: Some(konto.into()),
        bankkonto_id: if konto == BANK { input.bankkonto_id } else { None },
        gegen: input.gegen.clone(),
        negativ: betrag < Decimal::ZERO,
        ..Default::default()
    };
    let b = ledger::post_manual(db, actor, &m).await?;
    tracing::info!("Eröffnungsbuchung {} für {konto} ({})", b.buchungsnr, actor.user);
    Ok(b)
}

/// Counts per state (for the overview and MCP).
pub async fn counts(db: &Db) -> Result<BTreeMap<String, i64>> {
    let mut out = BTreeMap::new();
    if !available(&*db.schema().await) {
        return Ok(out);
    }
    for r in db.query(&format!("SELECT Status, COUNT(*) AS n FROM {LINES} GROUP BY Status"), &[]).await? {
        out.insert(text(&r, "status"), r.int("n").unwrap_or(0));
    }
    Ok(out)
}

#[cfg(test)]
#[path = "bank_tests.rs"]
pub(crate) mod tests;
