// SPDX-FileCopyrightText: 2026 ElageR contributors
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
//!   document number in the purpose first (RE…/GS… of ElageR, EB… and the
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
use crate::db::ddl_bank::{LINES, STATEMENTS};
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

/// Templates for unmatched lines (`ledger::TEMPLATES`).
pub const TEMPLATES: &[&str] = &["nebenkosten", "privatentnahme", "privateinlage", "geldtransit"];

const NEEDS_V41: &str = "Der Bankabgleich fehlt (ElageR-Erweiterung v41): ElageR einmal mit beschreibbarer Datenbank starten";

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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vorschlaege: Vec<Suggestion>,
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
        vorschlaege: Vec::new(),
    })
}

async fn line_tx(tx: &mut Tx, id: i64) -> Result<LineRow> {
    let sql = format!("{} WHERE u.ID = ?", line_sql(tx.backend));
    let r = tx.query_one(&sql, &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Umsatz {id} nicht gefunden")))?;
    line_of(&r)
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

/// The key that makes a line unique: the bank's reference where it has one,
/// else date, amount, IBAN, purpose and the place among equal lines of the
/// file (`seq`); always with the payment account.
pub(crate) fn line_key(konto: &str, bankkonto_id: Option<i64>, l: &Line, seq: usize) -> String {
    let bk = bankkonto_id.map(|b| b.to_string()).unwrap_or_default();
    let raw = match &l.referenz {
        Some(r) => format!("v1|{konto}|{bk}|ref|{r}"),
        None => format!(
            "v1|{konto}|{bk}|{}|{}|{}|{}|{seq}",
            l.buchungstag,
            decimal::fixed(l.betrag, Scale::Money),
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
            let seq = if l.referenz.is_none() {
                let k = format!("{}|{}|{}|{}", l.buchungstag, decimal::fixed(l.betrag, Scale::Money), l.gegen_iban.as_deref().unwrap_or(""), compact(l.zweck.as_deref().unwrap_or("")));
                let n = seen.entry(k).or_default();
                *n += 1;
                *n - 1
            } else {
                0
            };
            line_key(konto, bankkonto_id, l, seq)
        })
        .collect()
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
    let bekannt = match &konto {
        Some(k) => known_keys(&mut tx, &keys(k, bankkonto_id, &st.zeilen)).await?.len(),
        None => 0,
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
    })
}

/// The payment account of an import.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ImportInput {
    /// bank | paypal (a statement of a bank is never the cash box)
    pub konto: Option<String>,
    /// own bank account (bank only); default: the one the statement's IBAN names, else the standard account
    pub bankkonto_id: Option<i64>,
}

/// Result of [`import`].
#[derive(Debug, Clone, Serialize)]
pub struct ImportResult {
    pub auszug: StatementRow,
    /// lines stored now
    pub neu: usize,
    /// lines that were known already (same file or overlapping statement)
    pub doppelt: usize,
    pub saldo: BalanceCheck,
}

/// Imports a statement file for the payment account the user chose.
pub async fn import(db: &Db, actor: &Actor, name: &str, bytes: Vec<u8>, input: &ImportInput) -> Result<ImportResult> {
    require(&*db.schema().await)?;
    if !journal::available(&*db.schema().await) {
        return Err(conflict("Das Buchungsjournal fehlt (ElageR-Erweiterung v32)"));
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
    let fresh: Vec<(&Line, &String)> = st.zeilen.iter().zip(ks.iter()).filter(|(_, k)| !known.contains(*k)).collect();
    let mut hinweise = st.hinweise.clone();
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
    tracing::info!("Kontoauszug {name} ({}) importiert: {} neue Umsätze, {} schon bekannt ({})", st.format, fresh.len(), st.zeilen.len() - fresh.len(), actor.user);
    let auszug = statement(db, id).await?;
    let saldo = balance_check(db, id).await?;
    Ok(ImportResult { auszug, neu: fresh.len(), doppelt: st.zeilen.len() - fresh.len(), saldo })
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
    out.offene_umsaetze = tx
        .scalar(
            &format!("SELECT COUNT(*) FROM {LINES} WHERE Konto = ? AND Status = 'offen' AND Buchungstag <= ?"),
            &[Value::Text(a.konto.clone()), Value::Date(day)],
        )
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
    let sachkonto = match acc.get(&a.konto) {
        Ok(k) => k,
        Err(e) => {
            out.warnungen.push(format!("Kein Saldenabgleich: {e}"));
            return Ok(out);
        }
    };
    let own_banks = if a.konto == BANK {
        tx.scalar(&format!("SELECT COUNT(*) FROM {} WHERE Adr_ID IS NULL AND Aktiv = 1", sales_company::BANK), &[]).await?.as_i64().unwrap_or(0)
    } else {
        0
    };
    drop(tx);
    let j = journal::account_balance(db, &sachkonto, None, None, Some(day)).await?;
    out.sachkonto = Some(sachkonto.clone());
    out.saldo_journal = Some(decimal::fixed(j.saldo, Scale::Money));
    if own_banks > 1 {
        out.warnungen.push(format!(
            "Alle {own_banks} eigenen Bankkonten buchen auf das Sachkonto {sachkonto}: der Journalsaldo umfasst alle, der Auszug nur dieses Konto"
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
    let mut v: Vec<LineRow> = db.query(&sql, &p).await?.iter().map(line_of).collect::<Result<_>>()?;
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

/// A document a line may settle.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Suggestion {
    /// rechnung | eingangsbeleg
    pub art: String,
    pub id: i64,
    /// zahlung | erstattung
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
    /// more than open (incoming documents: only with ueberzahlung)
    pub ueberzahlung: bool,
}

struct Doc {
    art: &'static str,
    id: i64,
    adr_id: Option<i64>,
    /// numbers that may stand in the purpose: ElageR's (compact match) and others (token match)
    own: Vec<String>,
    foreign: Vec<String>,
    nummer: String,
    partner: String,
    saldo: Decimal,
    ibans: BTreeSet<String>,
}

/// What suggestions are made from (loaded once per request).
struct Context {
    docs: Vec<Doc>,
}

/// `n` (compact) in the compact purpose, not followed by a digit.
fn has_own_number(purpose_compact: &str, n: &str) -> bool {
    if n.len() < 4 {
        return false;
    }
    let mut from = 0;
    while let Some(i) = purpose_compact[from..].find(n) {
        let end = from + i + n.len();
        if !purpose_compact[end..].starts_with(|c: char| c.is_ascii_digit()) {
            return true;
        }
        from += i + 1;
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
    let c = compact(&n);
    c.len() >= 6 && has_own_number(&compact(&p), &c)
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
                });
            }
        }
        Ok(Context { docs })
    }

    /// The suggestions for line `l`, best first (at most 5).
    fn suggest(&self, l: &LineRow) -> Vec<Suggestion> {
        let amount = l.betrag.abs();
        let purpose = [l.verwendungszweck.as_deref(), l.end_to_end_id.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
        let pc = compact(&purpose);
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
            } else if d.art == INVOICE {
                format!("Betrag {} größer als offen {shown_open} (Überzahlung: Guthaben des Kunden)", money(amount))
            } else {
                format!("Betrag {} größer als offen {shown_open} (Überzahlung nur ausdrücklich)", money(amount))
            };
            let exact = amount == open;
            let what = match (d.art, aktion) {
                (INVOICE, PAYMENT) => "Rechnungsnummer",
                (INVOICE, _) => "Rechnungs- bzw. Gutschriftsnummer",
                _ => "Belegnummer",
            };
            let (conf, why) = if let Some(n) = d.own.iter().find(|n| has_own_number(&pc, n)) {
                let shown = if d.art == INVOICE && compact(&d.nummer) != *n { format!("{n} (zu {})", d.nummer) } else { d.nummer.clone() };
                (if exact { 100 } else if amount < open { 92 } else { 90 }, format!("{what} {shown} im Verwendungszweck; {fit}"))
            } else if let Some(n) = d.foreign.iter().find(|n| has_foreign_number(&purpose, n)) {
                (if exact { 95 } else if amount < open { 88 } else { 86 }, format!("Rechnungsnummer des Lieferanten {n} im Verwendungszweck ({}); {fit}", d.nummer))
            } else if iban.as_ref().is_some_and(|i| d.ibans.contains(i)) {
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
            });
        }
        out.sort_by(|a, b| b.konfidenz.cmp(&a.konfidenz).then(a.art.cmp(&b.art)).then(a.id.cmp(&b.id)));
        out.truncate(5);
        out
    }
}

// ---------------------------------------------------------------------------
// Confirm, template, ignore, unlink
// ---------------------------------------------------------------------------

/// What a line is confirmed with.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConfirmInput {
    /// rechnung | eingangsbeleg
    pub art: String,
    /// its ID
    pub id: i64,
    /// incoming document: pay more than is open (only after the user agreed)
    #[serde(default)]
    pub ueberzahlung: bool,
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
        a => Err(invalid(format!("Art „{a}“ unbekannt: rechnung oder eingangsbeleg"))),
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

/// Confirms line `id` with an invoice or incoming document: books the payment
/// (or refund) with the existing functions and links the line, in one transaction.
pub async fn confirm(db: &Db, actor: &Actor, id: i64, input: &ConfirmInput) -> Result<Done> {
    require(&*db.schema().await)?;
    let art = kind(&input.art)?;
    let mut tx = db.begin(&actor.user).await?;
    let l = locked_line(&mut tx, id).await?;
    check_open(&l)?;
    let amount = l.betrag.abs();
    let bank = if l.konto == BANK { l.bankkonto_id } else { None };
    let money_in = l.betrag > Decimal::ZERO;
    let (buchungen, warnungen, rechnung, beleg) = match (art, money_in) {
        (INVOICE, true) => {
            let gegen = counter_account(&mut tx, &l, input.id).await?;
            let p = journal::PaymentInput { am: Some(l.buchungstag), betrag: Some(amount), konto: Some(l.konto.clone()), bankkonto_id: bank, gegen_bankkonto_id: gegen, skonto: None, gebuehr: None };
            let r = journal::record_payment_tx(&mut tx, actor, input.id, &p).await?;
            (r.buchungen, r.warnungen, Some(input.id), None)
        }
        (INVOICE, false) => {
            let gegen = counter_account(&mut tx, &l, input.id).await?;
            let p = journal::RefundInput { am: Some(l.buchungstag), betrag: Some(amount), konto: Some(l.konto.clone()), bankkonto_id: bank, gegen_bankkonto_id: gegen };
            let r = journal::refund_tx(&mut tx, actor, input.id, &p).await?;
            (r.buchungen, r.warnungen, Some(input.id), None)
        }
        (_, false) => {
            let p = incoming::PaymentInput { am: Some(l.buchungstag), betrag: Some(amount), konto: Some(l.konto.clone()), bankkonto_id: bank, gebuehr: None, ueberzahlung: input.ueberzahlung };
            let r = incoming::record_payment_tx(&mut tx, actor, input.id, &p).await?;
            (r.buchungen, r.warnungen, None, Some(input.id))
        }
        (_, true) => {
            let p = incoming::RefundInput { am: Some(l.buchungstag), betrag: Some(amount), konto: Some(l.konto.clone()), bankkonto_id: bank };
            let r = incoming::record_refund_tx(&mut tx, actor, input.id, &p).await?;
            (r.buchungen, r.warnungen, None, Some(input.id))
        }
    };
    let head = head_booking(&mut tx, &buchungen).await?;
    link(&mut tx, actor, id, head, rechnung, beleg, None).await?;
    let umsatz = line_tx(&mut tx, id).await?;
    tx.commit().await?;
    tracing::info!("Umsatz {id} ({}) mit {art} {} zugeordnet: {} ({})", money(l.betrag), input.id, buchungen.join(", "), actor.user);
    Ok(Done { umsatz, buchungen, warnungen })
}

/// What [`confirm`] would book (MCP dry run): nothing is written.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub umsatz_id: i64,
    pub art: String,
    pub id: i64,
    pub aktion: String,
    pub nummer: String,
    pub partner: String,
    pub betrag: Decimal,
    pub konto: String,
    pub datum: NaiveDate,
    /// the booking date when `datum` lies in a locked month
    pub gebucht_am: NaiveDate,
    pub offen_vorher: Decimal,
    pub offen_nachher: Decimal,
    pub hinweise: Vec<String>,
}

/// The plan of [`confirm`] for line `id` (checks what can be checked without writing).
pub async fn plan(db: &Db, id: i64, input: &ConfirmInput) -> Result<Plan> {
    require(&*db.schema().await)?;
    let art = kind(&input.art)?;
    let mut tx = db.begin_read().await?;
    let l = line_tx(&mut tx, id).await?;
    drop(tx);
    check_open(&l)?;
    let ctx = Context::load(db).await?;
    let d = ctx
        .docs
        .iter()
        .find(|d| d.art == art && d.id == input.id)
        .ok_or_else(|| conflict(format!("{} {} hat keinen offenen Betrag (oder gibt es nicht)", if art == INVOICE { "Rechnung" } else { "Eingangsbeleg" }, input.id)))?;
    let money_in = l.betrag > Decimal::ZERO;
    let aktion = match (art, money_in) {
        (INVOICE, true) | (INCOMING, false) => PAYMENT,
        _ => REFUND,
    };
    let amount = l.betrag.abs();
    let mut hinweise = Vec::new();
    if (aktion == PAYMENT) != (d.saldo > Decimal::ZERO) {
        hinweise.push(format!("Die Richtung passt nicht: {} hat {} – die Buchung wird abgewiesen", d.nummer, if d.saldo > Decimal::ZERO { "einen offenen Betrag" } else { "ein Guthaben" }));
    }
    let open = d.saldo.abs();
    if amount > open {
        hinweise.push(match (art, aktion) {
            (INVOICE, PAYMENT) => format!("Überzahlung: {} mehr als offen – Guthaben des Kunden", money(amount - open)),
            (INCOMING, PAYMENT) if input.ueberzahlung => format!("Überzahlung: {} mehr als offen – Guthaben beim Lieferanten", money(amount - open)),
            (INCOMING, PAYMENT) => "Mehr als offen: nur mit ueberzahlung=true (Zustimmung des Nutzers), sonst abgewiesen".to_string(),
            _ => "Mehr als das Guthaben: wird abgewiesen".to_string(),
        });
    } else if amount < open {
        hinweise.push(format!("Teilbetrag: danach noch {} offen", money(open - amount)));
    }
    let bd = super::periods::booking_date(db, l.buchungstag).await?;
    hinweise.extend(bd.hinweis.clone());
    let sign = if d.saldo > Decimal::ZERO { Decimal::ONE } else { -Decimal::ONE };
    Ok(Plan {
        umsatz_id: id,
        art: art.into(),
        id: input.id,
        aktion: aktion.into(),
        nummer: d.nummer.clone(),
        partner: d.partner.clone(),
        betrag: decimal::fixed(amount, Scale::Money),
        konto: l.konto.clone(),
        datum: l.buchungstag,
        gebucht_am: bd.gebucht_am,
        offen_vorher: decimal::fixed(d.saldo, Scale::Money),
        offen_nachher: decimal::fixed(d.saldo - sign * amount, Scale::Money),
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
    /// default the line's booking day (a locked month is refused: manual booking)
    pub datum: Option<NaiveDate>,
    /// default from the line (at most 60 characters)
    pub text: Option<String>,
    pub projekt_id: Option<i64>,
}

/// The default text of a template booking: what and from the line, at most 60 characters.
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

/// Books line `id` with a template (`ledger::post_manual`) and links it.
pub async fn book_template(db: &Db, actor: &Actor, id: i64, input: &TemplateInput) -> Result<Done> {
    require(&*db.schema().await)?;
    let vorlage = input.vorlage.trim().to_lowercase();
    if !TEMPLATES.contains(&vorlage.as_str()) {
        return Err(invalid(format!("Vorlage „{vorlage}“ für Umsätze unbekannt: nebenkosten, privatentnahme, privateinlage oder geldtransit")));
    }
    let mut tx = db.begin(&actor.user).await?;
    let l = locked_line(&mut tx, id).await?;
    check_open(&l)?;
    let money_in = l.betrag > Decimal::ZERO;
    match vorlage.as_str() {
        "nebenkosten" | "privatentnahme" if money_in => return Err(invalid(format!("Vorlage {vorlage} nur für Abbuchungen (Betrag negativ)"))),
        "privateinlage" if !money_in => return Err(invalid("Vorlage privateinlage nur für Gutschriften (Betrag positiv)")),
        _ => {}
    }
    let (von, nach) = if vorlage == "geldtransit" {
        let other = journal::payment_account(Some(input.gegenkonto.as_deref().ok_or_else(|| invalid("Geldtransit: gegenkonto (bank, kasse, paypal) angeben"))?))?.to_string();
        if money_in { (Some(other), Some(l.konto.clone())) } else { (Some(l.konto.clone()), Some(other)) }
    } else {
        (None, None)
    };
    let m = ledger::ManualInput {
        vorlage: Some(vorlage.clone()),
        belegdatum: Some(input.datum.unwrap_or(l.buchungstag)),
        betrag: Some(l.betrag.abs()),
        text: Some(input.text.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| template_text(&vorlage, &l))),
        soll: None,
        haben: None,
        konto: Some(l.konto.clone()),
        von,
        nach,
        bezug: None,
        projekt_id: input.projekt_id,
    };
    let b = ledger::post_manual_tx(&mut tx, actor, &m).await?;
    link(&mut tx, actor, id, b.id, None, None, Some(&vorlage)).await?;
    let umsatz = line_tx(&mut tx, id).await?;
    tx.commit().await?;
    tracing::info!("Umsatz {id} ({}) mit Vorlage {vorlage} gebucht: {} ({})", money(l.betrag), b.buchungsnr, actor.user);
    Ok(Done { umsatz, buchungen: vec![b.buchungsnr], warnungen: Vec::new() })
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

/// Undoes line `id`: an ignored line is open again; a linked one gets its
/// booking reversed with the existing cancel functions (dated `am`, default
/// today) – unless it was reversed already – and is open again.
pub async fn unlink(db: &Db, actor: &Actor, id: i64, am: Option<NaiveDate>, grund: Option<&str>) -> Result<Done> {
    require(&*db.schema().await)?;
    let mut tx = db.begin(&actor.user).await?;
    let l = locked_line(&mut tx, id).await?;
    let (mut buchungen, mut warnungen) = (Vec::new(), Vec::new());
    match l.status.as_str() {
        IGNORED => {}
        LINKED => {
            let b = l.buchung_id.ok_or_else(|| anyhow!("Umsatz {id}: Buchung fehlt"))?;
            let done = tx.scalar(&format!("SELECT COUNT(*) FROM {} WHERE Storno_Von_ID = ?", journal::TABLE), &[Value::Int(b)]).await?.as_i64().unwrap_or(0) > 0;
            if done {
                warnungen.push(format!("Die Buchung {} war schon storniert: nur die Zuordnung wird gelöst", l.buchungsnr.as_deref().unwrap_or("")));
            } else if l.vorlage.is_some() {
                let r = ledger::cancel_manual_tx(&mut tx, actor, b, am, grund).await?;
                buchungen.push(r.buchungsnr);
            } else if l.rechnung_id.is_some() {
                let r = journal::cancel_payment_tx(&mut tx, actor, b, am).await?;
                buchungen.extend(r.buchungen);
                warnungen.extend(r.warnungen);
            } else if l.eingangsbeleg_id.is_some() {
                let r = incoming::cancel_payment_tx(&mut tx, actor, b, am).await?;
                buchungen.extend(r.buchungen);
                warnungen.extend(r.warnungen);
            } else {
                return Err(anyhow!("Umsatz {id}: Zuordnung ohne Beleg oder Vorlage"));
            }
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
