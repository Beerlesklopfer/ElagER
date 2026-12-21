// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Invoices without delivery note (phase R1 of `docs/ANGEBOT-RECHNUNG.md`):
//! draft, issue, paid, cancellation. Tables and lock triggers: `db::ddl_sales`;
//! numbers and VAT rates: `sales`; content, totals and XML: `einvoice`; the
//! PDF/A-3: `invoicepdf`.
//!
//! * Draft: a customer (`adr`, copied into the draft as snapshot and editable
//!   there), lines free or from a project (device at `projekt.VPreis`, BOM,
//!   labour), all prices net. Freely changeable and deletable.
//! * Issue (only on explicit request): one transaction locks the draft
//!   (`FOR UPDATE`, so no line can slip in), takes the company data valid on the
//!   invoice date as snapshot, computes the totals (EN 16931), allocates the
//!   number (`RE…`), renders PDF/A-3 + CII and stores the file read-only in
//!   the invoice folder (`<Jahr>/<Nummer>.pdf`) with its SHA-256. Any failure
//!   rolls everything back: no number is used up, no file stays.
//! * Small business (§19 UStG, flag in `elager_firma`): every line category E
//!   with 0 % and the exemption reason; a rate above 0 is refused. The issued
//!   invoices of the calendar year are summed: warning from 80 % of the limits,
//!   refusal when an invoice would pass 100,000 €.
//! * Cancellation (Storno): a cancellation invoice with its own number from the
//!   credit note range (`GS…`, number range `Gutschrift`), the original's lines
//!   with negative quantities, its tax treatment and its supply date, and a
//!   reference to it (`Bezug_ID`); the original becomes `storniert`. The
//!   document is titled "Stornorechnung", never "Gutschrift" (that word means
//!   self-billing in §14 Abs. 2 UStG). Both in one transaction.
//! * Payments (J1, `journal`): each payment is booked (bank or cash to
//!   receivables, partial and over-payments allowed); the status follows from
//!   the balance. Issuing and cancelling book in the same transaction.

use super::einvoice::{self, Bank, Doc, DocType, Line, Party};
use super::invoicepdf;
use super::sales::{self, DocKind};
use super::{conflict, invalid, not_found, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{Backend, ColKind, Db, Row, RowExt, Tx, Value};
use anyhow::{anyhow, Context, Result};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};
use std::str::FromStr;

pub const DRAFT: &str = "Entwurf";
pub const ISSUED: &str = "ausgestellt";
pub const PAID: &str = "bezahlt";
pub const CANCELLED: &str = "storniert";

/// Payment term when the company sets none (days).
const DEFAULT_PAYMENT_DAYS: i64 = 14;

/// Turnover limits of a small business since 2025 (§19 Abs. 1 UStG), euro.
fn limit_previous_year() -> Decimal {
    Decimal::from(25_000)
}
fn limit_current_year() -> Decimal {
    Decimal::from(100_000)
}

// ---------------------------------------------------------------------------
// Invoice folder
// ---------------------------------------------------------------------------

/// Where issued invoices are kept: `<root>/<Jahr>/<Nummer>.pdf`, read-only.
/// A file `<root>/vorlage/rechnung.typ` replaces the built-in template.
#[derive(Debug, Clone)]
pub struct Store {
    pub root: PathBuf,
}

/// Folder name next to the library repository / project folders on a server.
pub const DIR_NAME: &str = "invoices";

impl Store {
    /// The template: the folder's own `vorlage/rechnung.typ`, else the built-in one.
    pub fn template(&self) -> Result<String> {
        self.own_template("rechnung.typ", invoicepdf::DEFAULT_TEMPLATE)
    }

    /// The template of purchase orders: `vorlage/bestellung.typ`, else the built-in one.
    pub fn order_template(&self) -> Result<String> {
        self.own_template("bestellung.typ", invoicepdf::ORDER_TEMPLATE)
    }

    /// The template of offers: `vorlage/angebot.typ`, else the built-in one.
    pub fn offer_template(&self) -> Result<String> {
        self.own_template("angebot.typ", invoicepdf::OFFER_TEMPLATE)
    }

    /// The template of order confirmations to customers: `vorlage/auftragsbestaetigung.typ`, else the built-in one.
    pub fn customer_ab_template(&self) -> Result<String> {
        self.own_template("auftragsbestaetigung.typ", invoicepdf::CUSTOMER_AB_TEMPLATE)
    }

    /// The template of own receipts and contributions: `vorlage/eigenbeleg.typ`, else the built-in one.
    pub fn own_receipt_template(&self) -> Result<String> {
        self.own_template("eigenbeleg.typ", invoicepdf::OWN_RECEIPT_TEMPLATE)
    }

    fn own_template(&self, name: &str, builtin: &str) -> Result<String> {
        let own = self.root.join("vorlage").join(name);
        match std::fs::read_to_string(&own) {
            Ok(t) => Ok(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(builtin.to_string()),
            Err(e) => Err(anyhow!("Vorlage {} nicht lesbar: {e}", own.display())),
        }
    }

    /// Absolute path of a stored file (`Datei` of the invoice), inside the folder only.
    pub fn path(&self, rel: &str) -> Result<PathBuf> {
        let p = Path::new(rel);
        if rel.is_empty() || p.is_absolute() || p.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            return Err(invalid(format!("Ungültiger Dateiname der Rechnung: {rel}")));
        }
        Ok(self.root.join(p))
    }
}

// ---------------------------------------------------------------------------
// Reading values
// ---------------------------------------------------------------------------

/// `col` as text in a SELECT (`db::decimal`): the generic row decoder would turn DECIMAL into f64.
pub(crate) fn dcol(b: Backend, col: &str) -> String {
    decimal::select(b, col, &col.rsplit('.').next().unwrap_or(col).to_lowercase())
}

/// A DECIMAL read through [`dcol`] (or an integer), never through f64 arithmetic.
pub(crate) fn dec(r: &Row, key: &str) -> Result<Option<Decimal>> {
    decimal::get(r, key)
}

/// An EleLa DOUBLE (prices of projects and variants) as decimal, rounded to 4 places.
pub(crate) fn from_float(v: Option<f64>) -> Decimal {
    v.filter(|f| f.is_finite())
        .and_then(|f| Decimal::from_str(&format!("{f}")).ok())
        .map(|d| d.round_dp(4))
        .unwrap_or_default()
}

pub(crate) fn date(r: &Row, key: &str) -> Option<NaiveDate> {
    match r.get(key)? {
        Value::Date(d) => Some(*d),
        Value::DateTime(d) => Some(d.date()),
        v => v.to_text().and_then(|t| NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok()),
    }
}

pub(crate) fn text(r: &Row, key: &str) -> String {
    r.text(key).map(|s| s.trim().to_string()).unwrap_or_default()
}

pub(crate) fn opt_date(d: Option<NaiveDate>) -> Value {
    d.map(Value::Date).unwrap_or(Value::NullOf(ColKind::Date))
}
pub(crate) fn opt_int(i: Option<i64>) -> Value {
    i.map(Value::Int).unwrap_or(Value::NullOf(ColKind::Int))
}
pub(crate) fn opt_text(s: &str) -> Value {
    match s.trim() {
        "" => Value::Null,
        t => Value::Text(t.to_string()),
    }
}
/// The value for a `decimal::param` placeholder.
pub(crate) fn dval(d: Decimal) -> Value {
    decimal::value(Some(d.normalize()))
}

/// Row lock while issuing, cancelling or paying: `FOR UPDATE` (also on
/// PostgreSQL: the line triggers take `FOR SHARE` on the document).
pub(crate) fn lock_suffix(b: Backend) -> &'static str {
    match b {
        Backend::Sqlite => "",
        _ => " FOR UPDATE",
    }
}

/// INSERT returning the new ID on every backend.
pub(crate) async fn insert(tx: &mut Tx, sql: &str, params: Vec<Value>) -> Result<i64> {
    if tx.backend == Backend::Postgres {
        let rows = tx.query_owned(&format!("{sql} RETURNING ID"), params).await?;
        return rows.first().and_then(|r| r.int("id")).ok_or_else(|| anyhow!("Keine ID von INSERT erhalten"));
    }
    tx.execute_owned(sql, params).await?.last_insert_id.ok_or_else(|| anyhow!("Keine ID von INSERT erhalten"))
}

// ---------------------------------------------------------------------------
// Columns of DDL v24
// ---------------------------------------------------------------------------

/// Columns that come with DDL v24 (company settings): project, customer number
/// and intro sentence of an invoice, intro sentences of the company. Read and
/// written only where the database has them; without them the project comes
/// from the lines, the customer number from the address and the intro is the
/// default text.
#[derive(Debug, Clone, Copy, Default)]
pub struct Ext {
    pub projekt: bool,
    pub kunde_nr: bool,
    pub einleitung: bool,
    /// `elager_bankkonto` (several own accounts)
    pub bankkonto: bool,
}

impl Ext {
    pub async fn of(db: &Db) -> Ext {
        let s = db.schema().await;
        Ext {
            projekt: s.has_col("elager_rechnung", "Projekt_ID"),
            kunde_nr: s.has_col("elager_rechnung", "Kunde_Nr"),
            einleitung: s.has_col("elager_rechnung", "Einleitung"),
            bankkonto: s.has_table(super::sales_company::BANK),
        }
    }

    /// The same from the schema of an open transaction.
    pub fn of_tx(tx: &Tx) -> Ext {
        let s = &tx.schema;
        Ext {
            projekt: s.has_col("elager_rechnung", "Projekt_ID"),
            kunde_nr: s.has_col("elager_rechnung", "Kunde_Nr"),
            einleitung: s.has_col("elager_rechnung", "Einleitung"),
            bankkonto: s.has_table(super::sales_company::BANK),
        }
    }
}

// ---------------------------------------------------------------------------
// Own company
// ---------------------------------------------------------------------------

/// The company data (`elager_firma`) valid on a date, as invoices need it.
#[derive(Debug, Clone, Serialize)]
pub struct Company {
    pub id: i64,
    pub party: Party,
    /// accounts printed on invoices (the first, the default, is the payee account of the e-invoice)
    pub banken: Vec<Bank>,
    pub kleinunternehmer: bool,
    pub zahlungsziel_tage: Option<i64>,
    pub stundensatz: Option<Decimal>,
    pub aufschlag: Option<Decimal>,
    /// the logo (`foto.ID`)
    pub logo_id: Option<i64>,
    /// fields §14 UStG needs but the version lacks (empty: complete)
    pub fehlt: Option<String>,
    /// intro sentence of invoices / cancellation invoices (empty: default)
    pub einleitung: String,
    pub einleitung_storno: String,
}

impl Company {
    /// The intro sentence for a document of kind `art`.
    fn intro(&self, art: DocType) -> String {
        let own = match art {
            DocType::Rechnung => &self.einleitung,
            DocType::Storno => &self.einleitung_storno,
        };
        if own.trim().is_empty() { einvoice::default_intro(art).to_string() } else { own.trim().to_string() }
    }
}

/// The version of `elager_firma` valid on `on` (`sales_company::valid_on_tx`;
/// `lock`: share lock until the transaction ends, while issuing).
pub async fn company(tx: &mut Tx, ext: &Ext, on: NaiveDate, lock: bool) -> Result<Option<Company>> {
    let Some(f) = super::sales_company::valid_on_tx(tx, on, lock).await? else { return Ok(None) };
    let t = |o: &Option<String>| o.as_deref().map(str::trim).unwrap_or("").to_string();
    let party = Party {
        name: t(&f.name),
        zusatz: t(&f.zusatz),
        strasse: t(&f.strasse),
        plz: t(&f.plz),
        ort: t(&f.ort),
        land: t(&f.land).to_uppercase(),
        steuernummer: t(&f.steuernummer),
        ustidnr: t(&f.ustidnr),
        telefon: t(&f.telefon),
        email: t(&f.email),
        web: t(&f.web),
        id: String::new(),
    };
    let banken = invoice_bank_accounts(tx, ext, f.id, on).await?;
    let fehlt = f.check_for_invoice().err().map(|e| e.to_string());
    Ok(Some(Company {
        id: f.id.unwrap_or_default(),
        party,
        banken,
        kleinunternehmer: f.kleinunternehmer,
        zahlungsziel_tage: f.zahlungsziel_tage,
        stundensatz: f.stundensatz,
        aufschlag: f.aufschlag,
        logo_id: f.logo_id,
        fehlt,
        einleitung: f.invoice_intro().to_string(),
        einleitung_storno: t(&f.einleitung_gutschrift),
    }))
}

/// The bank accounts printed on invoices dated `on`, the payee account (the
/// default) first: the own accounts of `elager_bankkonto` (active, shown on
/// invoices, valid on that date). Only without that table (before DDL v24) the
/// one account in the columns of `elager_firma`.
async fn invoice_bank_accounts(tx: &mut Tx, ext: &Ext, firma_id: Option<i64>, on: NaiveDate) -> Result<Vec<Bank>> {
    if ext.bankkonto {
        return Ok(super::sales_company::invoice_bank_accounts_tx(tx, on)
            .await?
            .into_iter()
            .map(|a| Bank {
                name: a.bank.unwrap_or_default(),
                inhaber: a.kontoinhaber.unwrap_or_default(),
                iban: a.iban,
                bic: a.bic.unwrap_or_default(),
            })
            .collect());
    }
    let Some(id) = firma_id else { return Ok(Vec::new()) };
    let Some(firma) = tx.query_one("SELECT Bank, Kontoinhaber, IBAN, BIC FROM elager_firma WHERE ID = ?", &[Value::Int(id)]).await? else {
        return Ok(Vec::new());
    };
    let b = Bank { name: text(&firma, "bank"), inhaber: text(&firma, "kontoinhaber"), iban: text(&firma, "iban"), bic: text(&firma, "bic") };
    Ok(if b.iban.is_empty() && b.name.is_empty() { Vec::new() } else { vec![b] })
}

const NO_SUPPLY_DATE: &str = "Kein Leistungsdatum angegeben: das Ausstellungsdatum gilt als Leistungsdatum";

pub(crate) const NO_COMPANY: &str = "Betriebsdaten fehlen: zuerst unter Einstellungen → Betrieb den eigenen Betrieb erfassen (Name, Anschrift, Steuernummer, Bank, Kleinunternehmer ja/nein)";

// ---------------------------------------------------------------------------
// Customer
// ---------------------------------------------------------------------------

/// ISO 3166-1 alpha-2 code of an `adr.Land` text (codes and common German and
/// English names); None if unknown: the draft shows the text, issuing refuses
/// it until it is corrected (no guessing).
pub fn country_code(land: &str, default: &str) -> Option<String> {
    let l = land.trim();
    if l.is_empty() {
        return Some(default.to_string());
    }
    if l.len() == 2 && l.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(l.to_ascii_uppercase());
    }
    let code = match l.to_lowercase().as_str() {
        "deutschland" | "germany" | "brd" | "d" => "DE",
        "österreich" | "oesterreich" | "austria" | "a" => "AT",
        "schweiz" | "switzerland" | "ch" => "CH",
        "frankreich" | "france" => "FR",
        "niederlande" | "netherlands" | "holland" => "NL",
        "belgien" | "belgium" => "BE",
        "luxemburg" | "luxembourg" => "LU",
        "italien" | "italy" => "IT",
        "spanien" | "spain" => "ES",
        "portugal" => "PT",
        "polen" | "poland" => "PL",
        "tschechien" | "czech republic" | "czechia" => "CZ",
        "dänemark" | "daenemark" | "denmark" => "DK",
        "schweden" | "sweden" => "SE",
        "großbritannien" | "grossbritannien" | "vereinigtes königreich" | "united kingdom" | "uk" | "england" => "GB",
        "usa" | "vereinigte staaten" | "united states" => "US",
        "china" => "CN",
        _ => return None,
    };
    Some(code.into())
}

/// Customer snapshot of an address: company name (else the address name), the
/// contact person as second line, VAT id.
pub(crate) async fn customer(tx: &mut Tx, adr_id: i64, default_country: &str) -> Result<Party> {
    let r = tx
        .query_one("SELECT Bezeichnung, Firma, Name, Strasse, PLZ, Ort, Land, UsSTID, EMail, KundNr, Kunde, Gesperrt FROM adr WHERE ID = ?", &[Value::Int(adr_id)])
        .await?
        .ok_or_else(|| not_found(format!("Adresse {adr_id} nicht gefunden")))?;
    // only addresses marked as customer (Adressen → Kunde) are invoiced
    if r.int("kunde").unwrap_or(0) == 0 {
        return Err(invalid(format!("Adresse „{}“ ist nicht als Kunde markiert (Adressen → Kunde)", text(&r, "bezeichnung"))));
    }
    if r.int("gesperrt").unwrap_or(0) != 0 {
        return Err(invalid(format!("Adresse „{}“ ist gesperrt (Adressen → Gesperrt)", text(&r, "bezeichnung"))));
    }
    let firma = text(&r, "firma");
    let (name, zusatz) = if firma.is_empty() { (text(&r, "bezeichnung"), String::new()) } else { (firma, text(&r, "name")) };
    let land_raw = text(&r, "land");
    Ok(Party {
        name,
        zusatz,
        strasse: text(&r, "strasse"),
        plz: text(&r, "plz"),
        ort: text(&r, "ort"),
        // unknown: empty, the checks before issuing name it (column holds 2 characters)
        land: country_code(&land_raw, default_country).unwrap_or_default(),
        ustidnr: text(&r, "usstid"),
        email: text(&r, "email"),
        id: text(&r, "kundnr"),
        ..Default::default()
    })
}

/// Refuses a text longer than its column (`max` characters).
pub(crate) fn check_len(what: &str, v: &str, max: usize) -> Result<()> {
    let n = v.chars().count();
    if n > max {
        return Err(invalid(format!("{what}: {n} Zeichen, höchstens {max} möglich")));
    }
    Ok(())
}

/// The customer snapshot fits the columns of `elager_rechnung` (fields of the address).
pub(crate) fn check_customer(k: &Party) -> Result<()> {
    for (what, v, max) in [
        ("Name bzw. Firma der Adresse", &k.name, 100),
        ("Ansprechpartner der Adresse", &k.zusatz, 100),
        ("Straße der Adresse", &k.strasse, 100),
        ("PLZ der Adresse", &k.plz, 20),
        ("Ort der Adresse", &k.ort, 100),
        ("USt-IdNr. der Adresse", &k.ustidnr, 20),
    ] {
        check_len(what, v, max)?;
    }
    Ok(())
}

/// Customer number of an address (`adr.KundNr`), empty if none.
pub(crate) async fn customer_number(tx: &mut Tx, adr_id: Option<i64>) -> Result<String> {
    let Some(a) = adr_id else { return Ok(String::new()) };
    Ok(tx.scalar("SELECT KundNr FROM adr WHERE ID = ?", &[Value::Int(a)]).await?.to_text().map(|s| s.trim().to_string()).unwrap_or_default())
}

/// Name of a project (`projekt.Bezeichnung`).
pub(crate) async fn project_name(tx: &mut Tx, id: i64) -> Result<Option<String>> {
    Ok(tx.scalar("SELECT Bezeichnung FROM projekt WHERE ID = ?", &[Value::Int(id)]).await?.to_text().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
}

/// The project of an invoice: the stored `Projekt_ID` (DDL v24); only without
/// that column the project of the first line taken from a BOM.
async fn invoice_project(tx: &mut Tx, ext: &Ext, h: &Row, pos: &[InvoiceLine]) -> Result<(Option<i64>, Option<String>)> {
    let mut id = h.int("projekt_id").filter(|p| *p > 0);
    if id.is_none() && !ext.projekt {
        if let Some(pp) = pos.iter().find_map(|l| l.projektpos_id) {
            id = tx.scalar("SELECT Projekt_ID FROM projektpos WHERE ID = ?", &[Value::Int(pp)]).await?.as_i64().filter(|p| *p > 0);
        }
    }
    let name = match id {
        Some(p) => project_name(tx, p).await?,
        None => None,
    };
    Ok((id, name))
}

// ---------------------------------------------------------------------------
// Reading invoices
// ---------------------------------------------------------------------------

/// A line as stored.
#[derive(Debug, Clone, Serialize)]
pub struct InvoiceLine {
    pub id: i64,
    pub nr: i64,
    pub bezeichnung: String,
    pub beschreibung: String,
    pub menge: Decimal,
    pub einheit: String,
    pub einzelpreis: Decimal,
    pub ust_kategorie: String,
    pub ust_satz: Decimal,
    pub ustsatz_id: Option<i64>,
    /// stored net amount (issued) or computed (draft)
    pub netto: Decimal,
    pub bauteilvariante_id: Option<i64>,
    pub projektpos_id: Option<i64>,
    /// the fixed asset this line sells (v51, `domain::disposal`)
    pub anlage_id: Option<i64>,
}

impl InvoiceLine {
    pub(crate) fn to_line(&self) -> Line {
        Line {
            nr: self.nr,
            bezeichnung: self.bezeichnung.clone(),
            beschreibung: self.beschreibung.clone(),
            menge: self.menge,
            einheit: self.einheit.clone(),
            einzelpreis: self.einzelpreis,
            kategorie: self.ust_kategorie.clone(),
            satz: self.ust_satz,
        }
    }
}

/// An invoice with its lines, as GUI and AI see it.
#[derive(Debug, Clone, Serialize)]
pub struct Invoice {
    pub id: i64,
    pub nummer: Option<String>,
    pub art: String,
    pub status: String,
    pub datum: Option<NaiveDate>,
    pub leistung_von: Option<NaiveDate>,
    pub leistung_bis: Option<NaiveDate>,
    pub faellig: Option<NaiveDate>,
    pub waehrung: String,
    pub adr_id: Option<i64>,
    pub kunde: Party,
    /// customer number: snapshot of an issued invoice, else the address's
    pub kunde_nr: Option<String>,
    pub projekt_id: Option<i64>,
    pub projekt_name: Option<String>,
    /// the invoice's own intro sentence (draft) or the one printed (issued, v24)
    pub einleitung: Option<String>,
    /// the intro sentence used when `einleitung` is empty
    pub einleitung_standard: String,
    /// project and intro can be stored with the invoice (DDL v24)
    pub erweitert: bool,
    pub firma_id: Option<i64>,
    pub firma_name: Option<String>,
    pub kleinunternehmer: bool,
    /// cancellation: the cancelled invoice
    pub bezug_id: Option<i64>,
    pub bezug_nummer: Option<String>,
    /// the offer the invoice comes from (`kosten.ID`) and its number
    pub angebot_id: Option<i64>,
    pub angebot_nummer: Option<String>,
    /// the order confirmation the invoice comes from (`elager_kundenab.ID`, v50) and its number
    pub auftrag_id: Option<i64>,
    pub auftrag_nummer: Option<String>,
    /// cancelled invoice: its cancellation
    pub storno_id: Option<i64>,
    pub storno_nummer: Option<String>,
    pub summe_netto: Option<Decimal>,
    pub summe_ust: Option<Decimal>,
    pub summe_brutto: Option<Decimal>,
    pub datei: Option<String>,
    pub sha256: Option<String>,
    pub ausgestellt_von: Option<String>,
    pub ausgestellt_am: Option<String>,
    pub bezahlt_am: Option<NaiveDate>,
    pub bezahlt_betrag: Option<Decimal>,
    pub positionen: Vec<InvoiceLine>,
    /// totals of the lines (drafts: as they would be issued now)
    pub summen: einvoice::Totals,
    /// drafts: what still prevents issuing (empty: ready)
    pub pruefung: Vec<String>,
    /// hints that do not prevent issuing (turnover limits …)
    pub warnungen: Vec<String>,
    /// e-mail send log, newest first (`invoice_mail`, DDL v25)
    pub versand: Vec<super::invoice_mail::LogEntry>,
    /// its mails stored as drafts (`doc_drafts`, v36)
    pub entwuerfe: Vec<super::doc_drafts::Entry>,
    /// a payment reminder can be sent (issued, unpaid, overdue invoice)
    pub erinnerung_moeglich: bool,
    /// open balance from the journal (None: no bookings; negative: credit of the customer)
    pub saldo: Option<Decimal>,
    /// payments received according to the journal
    pub bezahlt_summe: Option<Decimal>,
    /// the bookings of the invoice (issue, payments, reversal)
    pub buchungen: Vec<super::journal::Booking>,
}

const HEADER_COLS: &str = "ID, Nummer, Art, Status, Datum, Leistung_Von, Leistung_Bis, Faellig, Waehrung, Adr_ID, Kunde_Name, Kunde_Zusatz, \
     Kunde_Strasse, Kunde_PLZ, Kunde_Ort, Kunde_Land, Kunde_UStIdNr, Firma_ID, Firma_Name, Kleinunternehmer, Bezug_ID, Datei, Sha256, \
     Ausgestellt_Von, Ausgestellt_Am, Bezahlt_Am, Kosten_ID";

fn header_select(b: Backend, ext: &Ext) -> String {
    format!(
        "SELECT {HEADER_COLS}, {}, {}, {}, {}{}{}{} FROM elager_rechnung",
        dcol(b, "Summe_Netto"),
        dcol(b, "Summe_USt"),
        dcol(b, "Summe_Brutto"),
        dcol(b, "Bezahlt_Betrag"),
        if ext.projekt { ", Projekt_ID" } else { "" },
        if ext.kunde_nr { ", Kunde_Nr" } else { "" },
        if ext.einleitung { ", Einleitung" } else { "" },
    )
}

pub(crate) async fn header(tx: &mut Tx, ext: &Ext, id: i64, lock: bool) -> Result<Row> {
    let sql = format!("{} WHERE ID = ?{}", header_select(tx.backend, ext), if lock { lock_suffix(tx.backend) } else { "" });
    tx.query_one(&sql, &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Rechnung {id} nicht gefunden")))
}

pub(crate) async fn lines(tx: &mut Tx, id: i64) -> Result<Vec<InvoiceLine>> {
    let b = tx.backend;
    let sql = format!(
        "SELECT ID, Nr, Bezeichnung, Beschreibung, {}, Einheit, {}, {}, USt_Kategorie, UstSatz_ID, {}, BauteilVariante_ID, ProjektPos_ID, {} AS Anlage_ID \
         FROM elager_rechnungpos WHERE Rechnung_ID = ? ORDER BY Nr, ID",
        dcol(b, "Menge"),
        dcol(b, "Einzelpreis"),
        dcol(b, "USt_Satz"),
        dcol(b, "Netto"),
        if super::disposal::has_line_column(&tx.schema) { "Anlage_ID" } else { "NULL" }
    );
    let rows = tx.query(&sql, &[Value::Int(id)]).await?;
    rows.iter()
        .map(|r| {
            Ok(InvoiceLine {
                id: r.int("id").unwrap_or_default(),
                nr: r.int("nr").unwrap_or_default(),
                bezeichnung: text(r, "bezeichnung"),
                beschreibung: text(r, "beschreibung"),
                menge: dec(r, "menge")?.unwrap_or_default().round_dp(4),
                einheit: text(r, "einheit"),
                einzelpreis: dec(r, "einzelpreis")?.unwrap_or_default().round_dp(4),
                ust_kategorie: text(r, "ust_kategorie"),
                ust_satz: dec(r, "ust_satz")?.unwrap_or_default().round_dp(2),
                ustsatz_id: r.int("ustsatz_id"),
                netto: dec(r, "netto")?.unwrap_or_default().round_dp(2),
                bauteilvariante_id: r.int("bauteilvariante_id"),
                projektpos_id: r.int("projektpos_id"),
                anlage_id: r.int("anlage_id"),
            })
        })
        .collect()
}

fn customer_of(r: &Row) -> Party {
    Party {
        name: text(r, "kunde_name"),
        zusatz: text(r, "kunde_zusatz"),
        strasse: text(r, "kunde_strasse"),
        plz: text(r, "kunde_plz"),
        ort: text(r, "kunde_ort"),
        land: text(r, "kunde_land"),
        ustidnr: text(r, "kunde_ustidnr"),
        ..Default::default()
    }
}

/// An invoice with lines, totals and (drafts) the checks before issuing.
pub async fn get(db: &Db, id: i64) -> Result<Invoice> {
    let ext = Ext::of(db).await;
    let mut tx = db.begin_read().await?;
    let mut inv = load(&mut tx, &ext, id).await?;
    drop(tx);
    inv.erinnerung_moeglich = super::invoice_mail::reminder_possible(&inv, super::today());
    if inv.status != DRAFT {
        inv.versand = super::invoice_mail::log(db, id).await?;
        inv.entwuerfe = super::doc_drafts::list(db, "rechnung", id).await?;
        // a cancellation invoice has no bookings of its own: they are the original's
        let booked = if inv.art == "Storno" { inv.bezug_id.unwrap_or(id) } else { id };
        if let Some((saldo, bezahlt)) = super::journal::invoice_balance(db, booked).await? {
            if inv.art != "Storno" {
                inv.saldo = Some(saldo);
                inv.bezahlt_summe = Some(bezahlt);
            }
        }
        inv.buchungen = super::journal::invoice_bookings(db, booked).await?;
        if inv.art == "Storno" {
            inv.buchungen.retain(|b| b.belegart == super::journal::KIND_CANCEL);
        }
    }
    Ok(inv)
}

async fn load(tx: &mut Tx, ext: &Ext, id: i64) -> Result<Invoice> {
    let h = header(tx, ext, id, false).await?;
    let mut pos = lines(tx, id).await?;
    let status = text(&h, "status");
    let draft = status == DRAFT;
    let mut kleinunternehmer = h.int("kleinunternehmer").unwrap_or(0) != 0;
    let mut pruefung = Vec::new();
    let mut warnungen = Vec::new();
    let art = if text(&h, "art") == "Storno" { DocType::Storno } else { DocType::Rechnung };
    let (projekt_id, projekt_name) = invoice_project(tx, ext, &h, &pos).await?;
    // with DDL v24 the stored customer number (draft: taken from the address, issued: snapshot)
    let kunde_nr = match h.text("kunde_nr").map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        Some(k) => Some(k),
        None if !ext.kunde_nr => Some(customer_number(tx, h.int("adr_id")).await?).filter(|k| !k.is_empty()),
        None => None,
    };
    let mut einleitung_standard = einvoice::default_intro(art).to_string();
    if draft && text(&h, "kunde_land").is_empty() {
        if let Some(a) = h.int("adr_id") {
            let raw = tx.scalar("SELECT Land FROM adr WHERE ID = ?", &[Value::Int(a)]).await?.to_text().unwrap_or_default();
            if !raw.trim().is_empty() {
                pruefung.push(format!("Land „{}“ der Adresse nicht erkannt: im Entwurf den ISO-Ländercode eintragen (z. B. AT)", raw.trim()));
            }
        }
    }
    if draft && date(&h, "leistung_von").is_none() {
        warnungen.push(NO_SUPPLY_DATE.to_string());
    }
    if draft {
        for l in &mut pos {
            l.netto = einvoice::round2(l.menge * l.einzelpreis);
        }
        // the checks of issuing, with the company data of today and a placeholder number
        let today = super::today();
        match company(tx, ext, today, false).await? {
            None => pruefung.push(NO_COMPANY.to_string()),
            Some(c) => {
                if text(&h, "art") != "Storno" {
                    kleinunternehmer = c.kleinunternehmer;
                }
                einleitung_standard = c.intro(art);
                if let Some(f) = &c.fehlt {
                    pruefung.push(f.clone());
                }
                let doc = draft_doc(&h, &pos, &c, kleinunternehmer, today, "ENTWURF", None, projekt_name.clone(), kunde_nr.clone().unwrap_or_default());
                pruefung.extend(einvoice::check(&doc));
                // the accounts the issue booking needs (J1)
                if text(&h, "art") != "Storno" {
                    let t = einvoice::totals(&doc.positionen, kleinunternehmer);
                    if !t.brutto.is_zero() {
                        if let Err(e) = super::journal::check_invoice(tx, today, &t, kleinunternehmer, &doc.kaeufer.land).await {
                            pruefung.push(e.to_string());
                        }
                    }
                }
                if kleinunternehmer {
                    let t = einvoice::totals(&doc.positionen, true);
                    match turnover_check(tx, today, t.netto - asset_net(&pos)).await {
                        Ok(w) => warnungen.extend(w),
                        Err(e) => pruefung.push(e.to_string()),
                    }
                }
            }
        }
    }
    let summen = einvoice::totals(&pos.iter().map(InvoiceLine::to_line).collect::<Vec<_>>(), kleinunternehmer);
    let bezug_id = h.int("bezug_id");
    let bezug_nummer = match bezug_id {
        Some(b) => tx.scalar("SELECT Nummer FROM elager_rechnung WHERE ID = ?", &[Value::Int(b)]).await?.to_text(),
        None => None,
    };
    let storno = tx
        .query_one("SELECT ID, Nummer FROM elager_rechnung WHERE Bezug_ID = ? AND Art = 'Storno' ORDER BY ID DESC", &[Value::Int(id)])
        .await?;
    let angebot_id = h.int("kosten_id").filter(|k| *k > 0);
    let angebot_nummer = offer_number(tx, angebot_id).await?;
    let ab = super::customer_ab::number_of_invoice(tx, id).await?;
    Ok(Invoice {
        id,
        nummer: h.text("nummer"),
        art: text(&h, "art"),
        status,
        datum: date(&h, "datum"),
        leistung_von: date(&h, "leistung_von"),
        leistung_bis: date(&h, "leistung_bis"),
        faellig: date(&h, "faellig"),
        waehrung: text(&h, "waehrung"),
        adr_id: h.int("adr_id"),
        kunde: customer_of(&h),
        kunde_nr,
        projekt_id,
        projekt_name,
        einleitung: h.text("einleitung").map(|e| e.trim().to_string()).filter(|e| !e.is_empty()),
        einleitung_standard,
        erweitert: ext.projekt && ext.einleitung,
        firma_id: h.int("firma_id"),
        firma_name: h.text("firma_name"),
        kleinunternehmer,
        bezug_id,
        bezug_nummer,
        angebot_id,
        angebot_nummer,
        auftrag_id: ab.as_ref().map(|(i, _)| *i),
        auftrag_nummer: ab.map(|(_, n)| n),
        storno_id: storno.as_ref().and_then(|r| r.int("id")),
        storno_nummer: storno.as_ref().and_then(|r| r.text("nummer")),
        summe_netto: dec(&h, "summe_netto")?,
        summe_ust: dec(&h, "summe_ust")?,
        summe_brutto: dec(&h, "summe_brutto")?,
        datei: h.text("datei"),
        sha256: h.text("sha256"),
        ausgestellt_von: h.text("ausgestellt_von"),
        ausgestellt_am: h.text("ausgestellt_am"),
        bezahlt_am: date(&h, "bezahlt_am"),
        bezahlt_betrag: dec(&h, "bezahlt_betrag")?,
        positionen: pos,
        summen,
        pruefung,
        warnungen,
        versand: Vec::new(),
        entwuerfe: Vec::new(),
        erinnerung_moeglich: false,
        saldo: None,
        bezahlt_summe: None,
        buchungen: Vec::new(),
    })
}

/// The document a draft would become (`nummer` as given).
#[allow(clippy::too_many_arguments)]
fn draft_doc(
    h: &Row,
    pos: &[InvoiceLine],
    c: &Company,
    small: bool,
    today: NaiveDate,
    nummer: &str,
    bezug: Option<(String, NaiveDate)>,
    projekt: Option<String>,
    kunde_nr: String,
) -> Doc {
    let art = if text(h, "art") == "Storno" { DocType::Storno } else { DocType::Rechnung };
    let einleitung = h.text("einleitung").map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).unwrap_or_else(|| c.intro(art));
    let von = date(h, "leistung_von").unwrap_or(today);
    let bis = date(h, "leistung_bis").filter(|b| *b != von);
    let faellig = match art {
        DocType::Rechnung => Some(date(h, "faellig").unwrap_or_else(|| today + chrono::Days::new(c.zahlungsziel_tage.unwrap_or(DEFAULT_PAYMENT_DAYS).max(0) as u64))),
        DocType::Storno => None,
    };
    Doc {
        art,
        nummer: nummer.to_string(),
        datum: today,
        leistung_von: von,
        leistung_bis: bis,
        faellig,
        waehrung: match text(h, "waehrung") {
            w if w.is_empty() => "EUR".into(),
            w => w,
        },
        verkaeufer: c.party.clone(),
        banken: c.banken.clone(),
        kaeufer: Party { id: kunde_nr, ..customer_of(h) },
        kleinunternehmer: small,
        positionen: pos.iter().map(InvoiceLine::to_line).collect(),
        bezug,
        projekt,
        einleitung,
        angebot: None,
        auftrag: None,
        kontakt: None,
        ansprechpartner: None,
    }
}

/// Number of offer `kosten_id` (`elager_angebot`, DDL v31), None without one.
pub(crate) async fn offer_number(tx: &mut Tx, kosten_id: Option<i64>) -> Result<Option<String>> {
    let Some(k) = kosten_id else { return Ok(None) };
    if !tx.schema.has_table("elager_angebot") {
        return Ok(None);
    }
    Ok(tx
        .scalar("SELECT Nummer FROM elager_angebot WHERE Kosten_ID = ?", &[Value::Int(k)])
        .await?
        .to_text()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty()))
}

/// Filter of [`list`].
#[derive(Debug, Default, Deserialize)]
pub struct ListFilter {
    /// Entwurf, ausgestellt, bezahlt, storniert; `offen` = ausgestellt (not paid)
    pub status: Option<String>,
    pub jahr: Option<i32>,
    pub adr_id: Option<i64>,
    /// number or customer name
    pub q: Option<String>,
    pub limit: Option<i64>,
}

/// One row of the invoice list.
#[derive(Debug, Clone, Serialize)]
pub struct ListRow {
    pub id: i64,
    pub nummer: Option<String>,
    pub art: String,
    pub status: String,
    pub datum: Option<NaiveDate>,
    pub faellig: Option<NaiveDate>,
    pub kunde_name: String,
    pub adr_id: Option<i64>,
    /// issued: the invoice total; draft: the net sum of its lines
    pub betrag: Option<Decimal>,
    pub bezahlt_am: Option<NaiveDate>,
    pub bezug_id: Option<i64>,
    pub ueberfaellig: bool,
    /// successful e-mail sends (invoice and reminders) and the time of the last
    pub versand_anzahl: i64,
    pub versendet_am: Option<String>,
}

/// Invoices, newest first (drafts first).
pub async fn list(db: &Db, f: &ListFilter) -> Result<Vec<ListRow>> {
    let b = db.backend;
    let mut sql = format!(
        "SELECT r.ID, r.Nummer, r.Art, r.Status, r.Datum, r.Faellig, r.Kunde_Name, r.Adr_ID, r.Bezahlt_Am, r.Bezug_ID, {}, \
         (SELECT {} FROM elager_rechnungpos p WHERE p.Rechnung_ID = r.ID) AS entwurf_netto FROM elager_rechnung r WHERE 1 = 1",
        dcol(b, "r.Summe_Brutto"),
        decimal::text(b, "SUM(p.Netto)")
    );
    let mut params = Vec::new();
    match f.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("alle") => {}
        Some("offen") => sql.push_str(" AND r.Status = 'ausgestellt' AND r.Art = 'Rechnung'"),
        Some(s) if [DRAFT, ISSUED, PAID, CANCELLED].contains(&s) => {
            sql.push_str(" AND r.Status = ?");
            params.push(Value::Text(s.into()));
        }
        Some(s) => return Err(invalid(format!("Unbekannter Status {s} (Entwurf, ausgestellt, bezahlt, storniert, offen)"))),
    }
    if let Some(y) = f.jahr {
        sql.push_str(" AND r.Datum >= ? AND r.Datum <= ?");
        let from = NaiveDate::from_ymd_opt(y, 1, 1).ok_or_else(|| invalid("Ungültiges Jahr"))?;
        let to = NaiveDate::from_ymd_opt(y, 12, 31).ok_or_else(|| invalid("Ungültiges Jahr"))?;
        params.push(Value::Date(from));
        params.push(Value::Date(to));
    }
    if let Some(a) = f.adr_id {
        sql.push_str(" AND r.Adr_ID = ?");
        params.push(Value::Int(a));
    }
    if let Some(q) = f.q.as_deref().filter(|q| !q.trim().is_empty()) {
        sql.push_str(" AND (LOWER(r.Nummer) LIKE ? OR LOWER(r.Kunde_Name) LIKE ?)");
        params.push(super::like(q));
        params.push(super::like(q));
    }
    sql.push_str(" ORDER BY CASE WHEN r.Status = 'Entwurf' THEN 0 ELSE 1 END, r.Datum DESC, r.ID DESC");
    sql.push_str(&format!(" LIMIT {}", f.limit.unwrap_or(500).clamp(1, 5000)));
    let today = super::today();
    let sent = super::invoice_mail::summary(db).await?;
    db.query(&sql, &params)
        .await?
        .iter()
        .map(|r| {
            let status = text(r, "status");
            let faellig = date(r, "faellig");
            let betrag = match status.as_str() {
                DRAFT => dec(r, "entwurf_netto")?.map(einvoice::round2),
                _ => dec(r, "summe_brutto")?,
            };
            let id = r.int("id").unwrap_or_default();
            let (versand_anzahl, versendet_am) = sent.get(&id).cloned().unwrap_or((0, None));
            Ok(ListRow {
                id,
                versand_anzahl,
                versendet_am,
                nummer: r.text("nummer"),
                art: text(r, "art"),
                ueberfaellig: status == ISSUED && text(r, "art") == "Rechnung" && faellig.is_some_and(|f| f < today),
                status,
                datum: date(r, "datum"),
                faellig,
                kunde_name: text(r, "kunde_name"),
                adr_id: r.int("adr_id"),
                betrag,
                bezahlt_am: date(r, "bezahlt_am"),
                bezug_id: r.int("bezug_id"),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Drafts
// ---------------------------------------------------------------------------

/// `null` and missing apart: `Some(None)` clears, `None` keeps.
pub(crate) fn double_option<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(d).map(Some)
}

/// Which lines a project contributes to a new draft.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProjectLines {
    /// the device: one line with the project's name and sales price
    #[default]
    Geraet,
    /// the BOM: one line per current position (labour positions in hours)
    Stueckliste,
    /// no lines (only the customer of the project)
    Keine,
}

#[derive(Debug, Default, Deserialize)]
pub struct NewDraft {
    /// customer (`adr`); without it the project's customer
    pub adr_id: Option<i64>,
    pub projekt_id: Option<i64>,
    #[serde(default)]
    pub projekt_positionen: ProjectLines,
    pub leistung_von: Option<NaiveDate>,
    pub leistung_bis: Option<NaiveDate>,
    pub positionen: Option<Vec<LineInput>>,
    /// the offer it comes from (`kosten.ID`): set only by `domain::offer::to_invoice`,
    /// never taken from a request (it would print "Bezug: Angebot …" on the invoice)
    #[serde(skip)]
    pub kosten_id: Option<i64>,
}

/// A line of a draft as entered (prices net).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct LineInput {
    pub bezeichnung: String,
    #[serde(default)]
    pub beschreibung: Option<String>,
    pub menge: Decimal,
    /// UN/ECE Rec 20 code, default C62 (piece)
    #[serde(default)]
    pub einheit: Option<String>,
    pub einzelpreis: Decimal,
    /// UNCL 5305; default: E for a small business, else S
    #[serde(default)]
    pub ust_kategorie: Option<String>,
    /// category S: normal (default) or ermaessigt
    #[serde(default)]
    pub ust_stufe: Option<String>,
    #[serde(default)]
    pub bauteilvariante_id: Option<i64>,
    #[serde(default)]
    pub projektpos_id: Option<i64>,
    /// sells this fixed asset (v51; quantity 1, small business only): its
    /// amount is booked on "Erlöse aus Anlagenverkäufen", the issue disposes of it
    #[serde(default)]
    pub anlage_id: Option<i64>,
}

/// Changes of a draft; missing fields stay, `null` clears.
#[derive(Debug, Default, Deserialize)]
pub struct DraftPatch {
    /// new customer address: its data replace the customer fields
    pub adr_id: Option<i64>,
    pub kunde_name: Option<String>,
    pub kunde_zusatz: Option<String>,
    pub kunde_strasse: Option<String>,
    pub kunde_plz: Option<String>,
    pub kunde_ort: Option<String>,
    pub kunde_land: Option<String>,
    pub kunde_ustidnr: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub leistung_von: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "double_option")]
    pub leistung_bis: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "double_option")]
    pub faellig: Option<Option<NaiveDate>>,
    /// project reference (`null` removes it; needs DDL v24)
    #[serde(default, deserialize_with = "double_option")]
    pub projekt_id: Option<Option<i64>>,
    /// own intro sentence of this invoice (`null`/empty: the company's or the default; needs DDL v24)
    #[serde(default, deserialize_with = "double_option")]
    pub einleitung: Option<Option<String>>,
    /// replaces all lines (in this order)
    pub positionen: Option<Vec<LineInput>>,
}

pub(crate) async fn require_company(tx: &mut Tx, ext: &Ext) -> Result<Company> {
    company(tx, ext, super::today(), false).await?.ok_or_else(|| invalid(NO_COMPANY))
}

const NEEDS_V24: &str = "Projekt und Einleitungstext lassen sich erst mit dem Datenbank-Update v24 (Betriebsdaten) an der Rechnung speichern";

/// Creates a draft; returns its id.
pub async fn create_draft(db: &Db, actor: &Actor, n: &NewDraft) -> Result<i64> {
    let ext = Ext::of(db).await;
    let mut tx = db.begin(&actor.user).await?;
    let id = create_draft_tx(&mut tx, &ext, n, None).await?;
    tx.commit().await?;
    Ok(id)
}

/// [`create_draft`] inside the caller's transaction. `snapshot`: the customer
/// as given (an offer's snapshot, `Party::id` = customer number) instead of the
/// address's current data.
pub(crate) async fn create_draft_tx(tx: &mut Tx, ext: &Ext, n: &NewDraft, snapshot: Option<&Party>) -> Result<i64> {
    let c = require_company(tx, ext).await?;
    let mut adr_id = n.adr_id;
    let mut lines_in: Vec<LineInput> = n.positionen.clone().unwrap_or_default();
    if let Some(p) = n.projekt_id {
        let (padr, plines) = project_lines(tx, p, n.projekt_positionen, &c).await?;
        adr_id = adr_id.or(padr);
        lines_in.extend(plines);
    }
    let kunde = match (snapshot, adr_id) {
        (Some(k), _) => k.clone(),
        (None, Some(a)) => customer(tx, a, &c.party.land).await?,
        (None, None) => Party::default(),
    };
    check_customer(&kunde)?;
    if let (Some(v), Some(b)) = (n.leistung_von, n.leistung_bis) {
        if b < v {
            return Err(invalid("Leistungszeitraum: Ende liegt vor dem Beginn"));
        }
    }
    let id = insert(
        tx,
        "INSERT INTO elager_rechnung (Art, Status, Waehrung, Adr_ID, Kunde_Name, Kunde_Zusatz, Kunde_Strasse, Kunde_PLZ, Kunde_Ort, \
         Kunde_Land, Kunde_UStIdNr, Kleinunternehmer, Leistung_Von, Leistung_Bis, Kosten_ID) VALUES ('Rechnung', 'Entwurf', 'EUR', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        vec![
            opt_int(adr_id),
            opt_text(&kunde.name),
            opt_text(&kunde.zusatz),
            opt_text(&kunde.strasse),
            opt_text(&kunde.plz),
            opt_text(&kunde.ort),
            opt_text(&kunde.land),
            opt_text(&kunde.ustidnr),
            Value::Int(c.kleinunternehmer as i64),
            opt_date(n.leistung_von),
            opt_date(n.leistung_bis),
            opt_int(n.kosten_id),
        ],
    )
    .await?;
    // DDL v24: project and customer number stored with the draft
    if let (Some(p), true) = (n.projekt_id, ext.projekt) {
        tx.execute("UPDATE elager_rechnung SET Projekt_ID = ? WHERE ID = ?", &[Value::Int(p), Value::Int(id)]).await?;
    }
    if ext.kunde_nr && !kunde.id.is_empty() {
        check_len("Kundennummer der Adresse", &kunde.id, 30)?;
        tx.execute("UPDATE elager_rechnung SET Kunde_Nr = ? WHERE ID = ?", &[Value::Text(kunde.id.clone()), Value::Int(id)]).await?;
    }
    let on = n.leistung_von.unwrap_or_else(super::today);
    write_lines(tx, id, &lines_in, &c, on).await?;
    Ok(id)
}

/// Lines from a project (and its customer).
pub(crate) async fn project_lines(tx: &mut Tx, id: i64, which: ProjectLines, c: &Company) -> Result<(Option<i64>, Vec<LineInput>)> {
    let p = tx
        .query_one("SELECT ID, Bezeichnung, Variante, VPreis, Adr_ID, BauteilVariante_ID FROM projekt WHERE ID = ?", &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Projekt {id} nicht gefunden")))?;
    let adr = p.int("adr_id").filter(|a| *a > 0);
    let mut out = Vec::new();
    match which {
        ProjectLines::Keine => {}
        ProjectLines::Geraet => {
            let variante = text(&p, "variante");
            out.push(LineInput {
                anlage_id: None,
                bezeichnung: text(&p, "bezeichnung"),
                beschreibung: (!variante.is_empty()).then_some(variante),
                menge: Decimal::ONE,
                einheit: Some("C62".into()),
                einzelpreis: from_float(p.float("vpreis")),
                ust_kategorie: None,
                ust_stufe: None,
                bauteilvariante_id: p.int("bauteilvariante_id").filter(|v| *v > 0),
                projektpos_id: None,
            });
        }
        ProjectLines::Stueckliste => {
            let rows = tx
                .query(
                    "SELECT pp.ID, pp.Bezeichnung, pp.Symbol, pp.Wert, pp.Gehause, pp.Menge, pp.EPreis, pp.Art, pp.BauteilVariante_ID, \
                     v.VPreis AS v_vpreis, b.Bezeichnung AS b_bez FROM projektpos pp \
                     LEFT JOIN bauteilvariante v ON v.ID = pp.BauteilVariante_ID LEFT JOIN bauteil b ON b.ID = pp.Bauteil_ID \
                     WHERE pp.Projekt_ID = ? AND pp.ID_ID_Version IS NULL AND COALESCE(pp.Geloescht, 0) = 0 ORDER BY pp.ID",
                    &[Value::Int(id)],
                )
                .await?;
            for r in rows {
                let labour = r.int("art") == Some(1);
                let name = [text(&r, "bezeichnung"), text(&r, "b_bez"), text(&r, "wert")]
                    .into_iter()
                    .find(|s| !s.is_empty())
                    .unwrap_or_else(|| "Position".into());
                let detail: Vec<String> = [text(&r, "wert"), text(&r, "gehause"), text(&r, "symbol")]
                    .into_iter()
                    .filter(|s| !s.is_empty() && *s != name)
                    .collect();
                let epreis = from_float(r.float("epreis"));
                let price = if labour {
                    c.stundensatz.filter(|s| !s.is_zero()).unwrap_or(epreis)
                } else {
                    let v = from_float(r.float("v_vpreis"));
                    if !v.is_zero() {
                        v
                    } else {
                        match c.aufschlag {
                            Some(a) => (epreis * (Decimal::ONE_HUNDRED + a) / Decimal::ONE_HUNDRED).round_dp(4),
                            None => epreis,
                        }
                    }
                };
                let menge = from_float(r.float("menge"));
                out.push(LineInput {
                    anlage_id: None,
                    bezeichnung: name,
                    beschreibung: (!detail.is_empty()).then(|| detail.join(", ")),
                    menge: if menge.is_zero() { Decimal::ONE } else { menge },
                    einheit: Some(if labour { "HUR" } else { "C62" }.into()),
                    einzelpreis: price,
                    ust_kategorie: None,
                    ust_stufe: None,
                    bauteilvariante_id: r.int("bauteilvariante_id").filter(|v| *v > 0),
                    projektpos_id: r.int("id"),
                });
            }
        }
    }
    Ok((adr, out))
}

/// VAT category, rate and rate row of an entered line.
pub(crate) async fn line_vat(tx: &mut Tx, l: &LineInput, c: &Company, on: NaiveDate) -> Result<(String, Decimal, Option<i64>)> {
    let kat = l.ust_kategorie.as_deref().map(|k| k.trim().to_uppercase()).filter(|k| !k.is_empty());
    if c.kleinunternehmer {
        return match kat.as_deref() {
            None | Some("E") => Ok(("E".into(), Decimal::ZERO, None)),
            Some(k) => Err(invalid(format!(
                "„{}“: Als Kleinunternehmer (§ 19 UStG) gibt es keine Umsatzsteuer – nur Kategorie E (Kategorie {k} abgelehnt)",
                l.bezeichnung
            ))),
        };
    }
    match kat.as_deref().unwrap_or("S") {
        "S" => {
            let level = match l.ust_stufe.as_deref().map(str::trim) {
                None | Some("") | Some("normal") => sales::LEVEL_NORMAL,
                Some("ermaessigt") | Some("ermäßigt") => sales::LEVEL_REDUCED,
                Some(s) => return Err(invalid(format!("Unbekannte Steuerstufe {s} (normal, ermaessigt)"))),
            };
            let r = sales::vat_rate(tx, "S", level, on)
                .await?
                .ok_or_else(|| invalid(format!("Kein USt-Satz S/{level} gültig am {} (Tabelle elager_ust_satz)", einvoice::de_date(on))))?;
            Ok(("S".into(), r.rate, Some(r.id)))
        }
        k @ ("AE" | "K" | "G" | "Z" | "O") => Ok((k.to_string(), Decimal::ZERO, None)),
        k => Err(invalid(format!("Unbekannte USt-Kategorie {k}"))),
    }
}

/// Replaces the lines of draft `id` (numbered 1…n in the given order).
async fn write_lines(tx: &mut Tx, id: i64, input: &[LineInput], c: &Company, on: NaiveDate) -> Result<()> {
    tx.execute("DELETE FROM elager_rechnungpos WHERE Rechnung_ID = ?", &[Value::Int(id)]).await?;
    for (i, l) in input.iter().enumerate() {
        let nr = i as i64 + 1;
        let name = l.bezeichnung.trim();
        if name.is_empty() {
            return Err(invalid(format!("Position {nr}: Bezeichnung fehlt")));
        }
        check_len(&format!("Position {nr}: Bezeichnung"), name, 255)?;
        check_len(&format!("Position {nr}: Beschreibung"), l.beschreibung.as_deref().unwrap_or("").trim(), 2000)?;
        let einheit = l.einheit.as_deref().map(|u| u.trim().to_uppercase()).filter(|u| !u.is_empty()).unwrap_or_else(|| "C62".into());
        if !einvoice::valid_unit(&einheit) {
            return Err(invalid(format!("Position {nr}: Einheit „{einheit}“ ist kein UN/ECE-Rec-20-Code (z. B. C62 Stück, HUR Stunde)")));
        }
        let menge = l.menge.round_dp(4);
        let preis = l.einzelpreis.round_dp(4);
        if preis.is_sign_negative() && !preis.is_zero() {
            return Err(invalid(format!("Position {nr}: Einzelpreis ist negativ (für Abzüge eine negative Menge eingeben)")));
        }
        let (kat, satz, ust_id) = line_vat(tx, l, c, on).await?;
        if let Some(a) = l.anlage_id {
            super::disposal::check_line_tx(tx, nr, a, menge).await?;
            if !c.kleinunternehmer {
                return Err(invalid(format!("Position {nr}: {}", super::disposal::REGULAR_REFUSED)));
            }
        }
        let (asset_col, asset_val) = if super::disposal::has_line_column(&tx.schema) { (", Anlage_ID", ", ?") } else { ("", "") };
        let mut vals = vec![
                Value::Int(id),
                Value::Int(nr),
                Value::Text(name.to_string()),
                opt_text(l.beschreibung.as_deref().unwrap_or("")),
                dval(menge),
                Value::Text(einheit),
                dval(preis),
                dval(satz),
                Value::Text(kat),
                opt_int(ust_id),
                dval(einvoice::round2(menge * preis)),
                opt_int(l.bauteilvariante_id),
                opt_int(l.projektpos_id),
            ];
        if !asset_col.is_empty() {
            vals.push(opt_int(l.anlage_id));
        }
        tx.execute_owned(
            &format!(
                "INSERT INTO elager_rechnungpos (Rechnung_ID, Nr, Bezeichnung, Beschreibung, Menge, Einheit, Einzelpreis, USt_Satz, USt_Kategorie, \
                 UstSatz_ID, Netto, BauteilVariante_ID, ProjektPos_ID{asset_col}) VALUES (?, ?, ?, ?, {qty}, ?, {qty}, {pct}, ?, ?, {money}, ?, ?{asset_val})",
                qty = decimal::param(Scale::Qty),
                pct = decimal::param(Scale::Pct),
                money = decimal::param(Scale::Money)
            ),
            vals,
        )
        .await?;
    }
    Ok(())
}

/// Locked header of a draft (refuses anything else).
async fn locked_draft(tx: &mut Tx, ext: &Ext, id: i64) -> Result<Row> {
    let h = header(tx, ext, id, true).await?;
    let status = text(&h, "status");
    if status != DRAFT {
        return Err(conflict(format!("Rechnung {} ist {status} und nicht mehr änderbar", h.text("nummer").unwrap_or_else(|| id.to_string()))));
    }
    Ok(h)
}

/// Changes a draft.
pub async fn update_draft(db: &Db, actor: &Actor, id: i64, p: &DraftPatch) -> Result<()> {
    let ext = Ext::of(db).await;
    let mut tx = db.begin(&actor.user).await?;
    let h = locked_draft(&mut tx, &ext, id).await?;
    let c = require_company(&mut tx, &ext).await?;
    let mut sets: Vec<String> = Vec::new();
    let mut vals: Vec<Value> = Vec::new();
    if let Some(a) = p.adr_id {
        let k = customer(&mut tx, a, &c.party.land).await?;
        sets.push("Adr_ID = ?".into());
        vals.push(Value::Int(a));
        for (col, v) in [
            ("Kunde_Name", &k.name),
            ("Kunde_Zusatz", &k.zusatz),
            ("Kunde_Strasse", &k.strasse),
            ("Kunde_PLZ", &k.plz),
            ("Kunde_Ort", &k.ort),
            ("Kunde_Land", &k.land),
            ("Kunde_UStIdNr", &k.ustidnr),
        ] {
            sets.push(format!("{col} = ?"));
            vals.push(opt_text(v));
        }
        check_customer(&k)?;
        if ext.kunde_nr {
            sets.push("Kunde_Nr = ?".into());
            vals.push(opt_text(&k.id));
        }
    }
    let limits = [("Kunde_Name", 100), ("Kunde_Zusatz", 100), ("Kunde_Strasse", 100), ("Kunde_PLZ", 20), ("Kunde_Ort", 100), ("Kunde_Land", 2), ("Kunde_UStIdNr", 20)];
    for ((col, max), v) in limits.iter().zip([&p.kunde_name, &p.kunde_zusatz, &p.kunde_strasse, &p.kunde_plz, &p.kunde_ort, &p.kunde_land, &p.kunde_ustidnr]) {
        if let Some(v) = v {
            let v = if *col == "Kunde_Land" { v.trim().to_uppercase() } else { v.trim().to_string() };
            if v.chars().count() > *max {
                return Err(invalid(format!("{col}: höchstens {max} Zeichen")));
            }
            sets.push(format!("{col} = ?"));
            vals.push(opt_text(&v));
        }
    }
    for (col, v) in [("Leistung_Von", p.leistung_von), ("Leistung_Bis", p.leistung_bis), ("Faellig", p.faellig)] {
        if let Some(v) = v {
            sets.push(format!("{col} = ?"));
            vals.push(opt_date(v));
        }
    }
    if let Some(pid) = p.projekt_id {
        match (ext.projekt, pid) {
            (true, Some(pid)) => {
                project_name(&mut tx, pid).await?.ok_or_else(|| not_found(format!("Projekt {pid} nicht gefunden")))?;
                sets.push("Projekt_ID = ?".into());
                vals.push(Value::Int(pid));
            }
            (true, None) => {
                sets.push("Projekt_ID = ?".into());
                vals.push(Value::NullOf(ColKind::Int));
            }
            (false, Some(_)) => return Err(invalid(NEEDS_V24)),
            (false, None) => {}
        }
    }
    if let Some(e) = &p.einleitung {
        let e = e.as_deref().map(str::trim).unwrap_or("");
        if e.chars().count() > 2000 {
            return Err(invalid("Einleitung: höchstens 2000 Zeichen"));
        }
        if ext.einleitung {
            sets.push("Einleitung = ?".into());
            vals.push(opt_text(e));
        } else if !e.is_empty() {
            return Err(invalid(NEEDS_V24));
        }
    }
    let von = p.leistung_von.unwrap_or_else(|| date(&h, "leistung_von"));
    let bis = p.leistung_bis.unwrap_or_else(|| date(&h, "leistung_bis"));
    if let (Some(v), Some(b)) = (von, bis) {
        if b < v {
            return Err(invalid("Leistungszeitraum: Ende liegt vor dem Beginn"));
        }
    }
    if !sets.is_empty() {
        vals.push(Value::Int(id));
        tx.execute_owned(&format!("UPDATE elager_rechnung SET {} WHERE ID = ?", sets.join(", ")), vals).await?;
    }
    if let Some(lines) = &p.positionen {
        write_lines(&mut tx, id, lines, &c, von.unwrap_or_else(super::today)).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Deletes a draft with its lines.
pub async fn delete_draft(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    let ext = Ext::of(db).await;
    let mut tx = db.begin(&actor.user).await?;
    locked_draft(&mut tx, &ext, id).await?;
    // the link to an order confirmation goes with the draft (v50)
    super::customer_ab::unlink_invoice(&mut tx, id).await?;
    tx.execute("DELETE FROM elager_rechnungpos WHERE Rechnung_ID = ?", &[Value::Int(id)]).await?;
    tx.execute("DELETE FROM elager_rechnung WHERE ID = ?", &[Value::Int(id)]).await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Small business limits
// ---------------------------------------------------------------------------

/// Sum of the issued small-business invoices (net, cancellations negative) of `year`.
pub(crate) async fn turnover(tx: &mut Tx, year: i32) -> Result<Decimal> {
    let range = [
        Value::Date(NaiveDate::from_ymd_opt(year, 1, 1).expect("valid year")),
        Value::Date(NaiveDate::from_ymd_opt(year, 12, 31).expect("valid year")),
    ];
    let r = tx
        .query_one(
            &format!(
                "SELECT {} AS s FROM elager_rechnung WHERE Status <> 'Entwurf' AND Kleinunternehmer = 1 \
                 AND Datum >= ? AND Datum <= ?",
                decimal::text(tx.backend, "SUM(Summe_Netto)")
            ),
            &range,
        )
        .await?;
    let all = r.as_ref().map(|r| dec(r, "s")).transpose()?.flatten().unwrap_or_default();
    Ok(all - asset_sales(tx, &range).await?)
}

/// The net amount of fixed-asset sales on the invoices of `range` (v51):
/// lines with `Anlage_ID`, less those of cancelled originals (a cancellation's
/// lines carry no `Anlage_ID`; its original's are found by `Bezug_ID`). Sales
/// of fixed assets do not count towards the small-business turnover
/// (§ 19 Abs. 2 UStG: Gesamtumsatz without the sale of fixed assets –
/// Steuerberater prüft).
async fn asset_sales(tx: &mut Tx, range: &[Value; 2]) -> Result<Decimal> {
    if !super::disposal::has_line_column(&tx.schema) {
        return Ok(Decimal::ZERO);
    }
    let sum = decimal::text(tx.backend, "SUM(p.Netto)");
    let sold = tx
        .query_one(
            &format!(
                "SELECT {sum} AS s FROM elager_rechnungpos p JOIN elager_rechnung r ON r.ID = p.Rechnung_ID \
                 WHERE p.Anlage_ID IS NOT NULL AND r.Art <> 'Storno' AND r.Status <> 'Entwurf' AND r.Kleinunternehmer = 1 AND r.Datum >= ? AND r.Datum <= ?"
            ),
            range,
        )
        .await?;
    let undone = tx
        .query_one(
            &format!(
                "SELECT {sum} AS s FROM elager_rechnung s JOIN elager_rechnungpos p ON p.Rechnung_ID = s.Bezug_ID \
                 WHERE p.Anlage_ID IS NOT NULL AND s.Art = 'Storno' AND s.Status <> 'Entwurf' AND s.Kleinunternehmer = 1 AND s.Datum >= ? AND s.Datum <= ?"
            ),
            range,
        )
        .await?;
    let get = |r: Option<Row>| -> Result<Decimal> { Ok(r.as_ref().map(|r| dec(r, "s")).transpose()?.flatten().unwrap_or_default()) };
    Ok(get(sold)? - get(undone)?)
}

/// The net amount of the lines of an invoice that sell fixed assets (v51).
pub(crate) fn asset_net(lines: &[InvoiceLine]) -> Decimal {
    lines.iter().filter(|l| l.anlage_id.is_some()).map(|l| einvoice::round2(l.menge * l.einzelpreis)).sum()
}

/// Warnings near the limits; an error when this invoice (`amount` net) would
/// pass the limit of the current year or the previous year was above its limit.
async fn turnover_check(tx: &mut Tx, on: NaiveDate, amount: Decimal) -> Result<Vec<String>> {
    let cur = turnover(tx, on.year()).await?;
    let prev = turnover(tx, on.year() - 1).await?;
    let money = |d: Decimal| einvoice::de_money(d, "EUR");
    let after = cur + amount;
    if after > limit_current_year() {
        return Err(invalid(format!(
            "Kleinunternehmergrenze überschritten: mit dieser Rechnung {} Umsatz im Jahr {} (Grenze {}). Ab dem Umsatz, der die Grenze überschreitet, gilt die Regelbesteuerung – erst die Betriebsdaten umstellen (neue Fassung mit Kleinunternehmer = nein)",
            money(after),
            on.year(),
            money(limit_current_year())
        )));
    }
    let mut w = Vec::new();
    let pct = |a: Decimal, l: Decimal| (a * Decimal::ONE_HUNDRED / l).round_dp(0);
    if after * Decimal::from(5) >= limit_current_year() * Decimal::from(4) {
        w.push(format!(
            "Kleinunternehmer: Umsatz {} im Jahr {} mit dieser Rechnung ({} % der Grenze von {})",
            money(after),
            on.year(),
            pct(after, limit_current_year()),
            money(limit_current_year())
        ));
    }
    if prev > limit_previous_year() {
        return Err(invalid(format!(
            "Kleinunternehmer: Umsatz im Vorjahr {} über {} – die Regelung gilt in diesem Jahr nicht mehr (§ 19 Abs. 1 UStG). Erst die Betriebsdaten umstellen (neue Fassung mit Kleinunternehmer = nein)",
            money(prev),
            money(limit_previous_year())
        )));
    }
    if prev * Decimal::from(5) >= limit_previous_year() * Decimal::from(4) {
        w.push(format!("Kleinunternehmer: Umsatz im Vorjahr {} ({} % der Grenze von {})", money(prev), pct(prev, limit_previous_year()), money(limit_previous_year())));
    }
    Ok(w)
}

// ---------------------------------------------------------------------------
// Issuing
// ---------------------------------------------------------------------------

/// Result of issuing or cancelling.
#[derive(Debug, Clone, Serialize)]
pub struct Issued {
    pub id: i64,
    pub nummer: String,
    pub datei: String,
    pub sha256: String,
    pub summe_brutto: Decimal,
    pub warnungen: Vec<String>,
}

/// A file written while issuing; removed again unless [`Written::keep`].
pub(crate) struct Written(pub(crate) Option<PathBuf>);

impl Written {
    pub(crate) fn keep(mut self) {
        self.0 = None;
    }
}

impl Drop for Written {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            make_writable(&p);
            let _ = std::fs::remove_file(&p);
        }
    }
}

fn make_writable(p: &Path) {
    if let Ok(m) = std::fs::metadata(p) {
        let mut perm = m.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        let _ = std::fs::set_permissions(p, perm);
    }
}

/// Writes the PDF as a new read-only file. An existing file is never replaced
/// (it may belong to an issued invoice: wrong number range or folder): the
/// issue stops with a message. A partly written file is removed again; once
/// this returns Ok the caller's guard owns the file.
pub(crate) fn write_pdf(path: &Path, nummer: &str, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or_else(|| anyhow!("Rechnungsordner fehlt"))?;
    std::fs::create_dir_all(dir).with_context(|| format!("Rechnungsordner {} nicht anlegbar", dir.display()))?;
    let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(conflict(format!(
                "PDF {nummer} existiert bereits im Rechnungsordner ({}) – Nummernkreis und Ordner prüfen",
                path.display()
            )))
        }
        Err(e) => return Err(anyhow!("{} nicht anlegbar: {e}", path.display())),
    };
    let written = (|| -> std::io::Result<()> {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        let mut perm = std::fs::metadata(path)?.permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(path, perm)
    })();
    if let Err(e) = written {
        // only the file this call created
        make_writable(path);
        let _ = std::fs::remove_file(path);
        return Err(anyhow!("{} nicht schreibbar: {e}", path.display()));
    }
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Number safe as file name (prefixes are user data).
pub(crate) fn check_number(n: &str) -> Result<()> {
    check_doc_number("Rechnungsnummer", n)
}

/// A document number (`what`: Rechnungsnummer, Angebotsnummer …) usable as file name.
pub(crate) fn check_doc_number(what: &str, n: &str) -> Result<()> {
    if n.is_empty() || n.starts_with('.') || !n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err(invalid(format!("{what} „{n}“ taugt nicht als Dateiname: Präfix des Nummernkreises prüfen")));
    }
    Ok(())
}

/// The company logo (`foto`), None if unset or not usable (then without logo).
pub(crate) async fn load_logo(tx: &mut Tx, id: Option<i64>) -> Result<Option<invoicepdf::Logo>> {
    let Some(id) = id else { return Ok(None) };
    let Some(r) = tx.query_one("SELECT Bild, BildTyp FROM foto WHERE ID = ?", &[Value::Int(id)]).await? else {
        tracing::warn!("Logo (Foto {id}) nicht gefunden – ohne Logo");
        return Ok(None);
    };
    let ext = match text(&r, "bildtyp").to_uppercase().as_str() {
        "PNG" => "png",
        "JPG" | "JPEG" => "jpg",
        "GIF" => "gif",
        "WEBP" => "webp",
        "SVG" => "svg",
        t => {
            tracing::warn!("Logo (Foto {id}): Bildtyp {t} nicht unterstützt – ohne Logo");
            return Ok(None);
        }
    };
    Ok(match r.get("bild") {
        Some(Value::Blob(b)) if !b.is_empty() => Some(invoicepdf::Logo { bytes: b.clone(), ext: ext.into() }),
        _ => None,
    })
}

/// Renders and stores the PDF of `doc`; returns the relative file name, the
/// SHA-256 and the guard that removes the file unless the transaction commits.
async fn render_and_store(store: &Store, doc: &Doc, logo: Option<invoicepdf::Logo>) -> Result<(String, String, Written)> {
    check_number(&doc.nummer)?;
    let template = store.template()?;
    let xml = einvoice::cii_xml(doc);
    let data = einvoice::template_data(doc);
    let day = doc.datum;
    let pdf = tokio::task::spawn_blocking(move || invoicepdf::render(&template, &data, &xml, logo.as_ref(), day))
        .await
        .map_err(|e| anyhow!("PDF-Erzeugung abgebrochen: {e}"))??;
    let rel = format!("{}/{}.pdf", doc.datum.year(), doc.nummer);
    let path = store.path(&rel)?;
    let p2 = path.clone();
    let bytes = pdf.clone();
    let nummer = doc.nummer.clone();
    tokio::task::spawn_blocking(move || write_pdf(&p2, &nummer, &bytes)).await.map_err(|e| anyhow!("Schreiben abgebrochen: {e}"))??;
    // from here the file is ours: the guard removes it unless the transaction commits
    let guard = Written(Some(path));
    Ok((rel, super::datasheets::sha256_hex(&pdf), guard))
}

/// Issues draft `id` inside `tx` (locks it; for a cancellation `bezug` names
/// the original). The caller commits and then keeps the file.
async fn issue_in_tx(tx: &mut Tx, ext: &Ext, store: &Store, actor: &Actor, id: i64, bezug: Option<(String, NaiveDate)>) -> Result<(Issued, Written)> {
    let h = locked_draft(tx, ext, id).await?;
    let storno = text(&h, "art") == "Storno";
    let today = super::today();
    let c = company(tx, ext, today, true).await?.ok_or_else(|| super::sales_company::none_on(today))?;
    if let Some(f) = &c.fehlt {
        return Err(invalid(f.clone()));
    }
    // a cancellation mirrors the tax treatment of its original
    let small = if storno { h.int("kleinunternehmer").unwrap_or(0) != 0 } else { c.kleinunternehmer };
    let mut pos = lines(tx, id).await?;
    let von = date(&h, "leistung_von").unwrap_or(today);
    if !storno && !small {
        // the rate valid on the date of supply (it may differ from the day the line was entered)
        for l in pos.iter_mut().filter(|l| l.ust_kategorie == "S") {
            let level = match l.ustsatz_id {
                Some(r) => tx.scalar("SELECT Stufe FROM elager_ust_satz WHERE ID = ?", &[Value::Int(r)]).await?.to_text(),
                None => None,
            }
            .unwrap_or_else(|| sales::LEVEL_NORMAL.to_string());
            let r = sales::vat_rate(tx, "S", &level, von)
                .await?
                .ok_or_else(|| invalid(format!("Kein USt-Satz S/{level} gültig am {}", einvoice::de_date(von))))?;
            l.ust_satz = r.rate;
            l.ustsatz_id = Some(r.id);
        }
    }
    let mut warnungen = Vec::new();
    if date(&h, "leistung_von").is_none() {
        warnungen.push(NO_SUPPLY_DATE.to_string());
    }
    let (projekt_id, projekt) = invoice_project(tx, ext, &h, &pos).await?;
    // customer number: a cancellation keeps the original's (copied into its header)
    let kunde_nr = match h.text("kunde_nr").map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        Some(k) => k,
        None => customer_number(tx, h.int("adr_id")).await?,
    };
    let mut probe = draft_doc(&h, &pos, &c, small, today, "ENTWURF", bezug.clone(), projekt, kunde_nr);
    probe.angebot = offer_number(tx, h.int("kosten_id").filter(|k| *k > 0)).await?;
    probe.auftrag = super::customer_ab::number_of_invoice(tx, id).await?.map(|(_, n)| n);
    let problems = einvoice::check(&probe);
    if !problems.is_empty() {
        return Err(invalid(format!("Nicht ausstellbar: {}", problems.join("; "))));
    }
    let t = einvoice::totals(&probe.positionen, small);
    if small && !storno {
        // sales of fixed assets do not count (§ 19 Abs. 2 UStG; Steuerberater prüft)
        warnungen.extend(turnover_check(tx, today, t.netto - asset_net(&pos)).await?);
    }
    // the journal (J1): the account mapping must hold every account of the
    // issue booking – checked before a number is taken
    if !storno {
        super::journal::check_invoice(tx, today, &t, small, &probe.kaeufer.land).await?;
    }
    let kind = if storno { DocKind::CreditNote } else { DocKind::Invoice };
    let nummer = sales::next_number(tx, kind, today.year()).await?;
    let mut doc = Doc { nummer: nummer.clone(), ..probe };
    // the clerk (logged-in user) as snapshot, in this transaction: printed and in the XML
    let clerk = super::clerk::ensure_tx(tx, "rechnung", id, actor.person()).await?;
    doc.kontakt = clerk.as_ref().map(super::clerk::contact);
    doc.ansprechpartner = clerk.as_ref().map(super::clerk::line);
    let logo = load_logo(tx, c.logo_id).await?;
    let (datei, sha256, written) = render_and_store(store, &doc, logo).await?;
    // lines first (still a draft), then the header: from then on the triggers lock both
    for l in &pos {
        tx.execute_owned(
            &format!("UPDATE elager_rechnungpos SET USt_Satz = {}, UstSatz_ID = ?, Netto = {} WHERE ID = ?", decimal::param(Scale::Pct), decimal::param(Scale::Money)),
            vec![dval(l.ust_satz), opt_int(l.ustsatz_id), dval(einvoice::round2(l.menge * l.einzelpreis)), Value::Int(l.id)],
        )
        .await?;
    }
    let s = &c.party;
    // one UPDATE: once the status is 'ausgestellt' the lock triggers refuse every
    // further change of the header, so the snapshots of DDL v24 go in here too
    let mut extra = String::new();
    let mut extra_vals = Vec::new();
    if ext.projekt {
        extra.push_str(", Projekt_ID = ?");
        extra_vals.push(opt_int(projekt_id));
    }
    if ext.kunde_nr {
        extra.push_str(", Kunde_Nr = ?");
        extra_vals.push(opt_text(&doc.kaeufer.id));
    }
    if ext.einleitung {
        extra.push_str(", Einleitung = ?");
        extra_vals.push(opt_text(&doc.einleitung));
    }
    let mut vals = vec![
            Value::Text(nummer.clone()),
            Value::Date(today),
            Value::Date(doc.leistung_von),
            opt_date(doc.leistung_bis),
            opt_date(doc.faellig),
            Value::Int(c.id),
            opt_text(&s.name),
            opt_text(&s.strasse),
            opt_text(&s.plz),
            opt_text(&s.ort),
            opt_text(&s.land),
            opt_text(&s.steuernummer),
            opt_text(&s.ustidnr),
            Value::Int(small as i64),
            dval(t.netto),
            dval(t.steuer),
            dval(t.brutto),
            Value::Text(datei.clone()),
            Value::Text(sha256.clone()),
            Value::Text(actor.user.clone()),
            Value::DateTime(crate::db::value::now()),
    ];
    vals.extend(extra_vals);
    vals.push(Value::Int(id));
    tx.execute_owned(
        &format!(
            "UPDATE elager_rechnung SET Nummer = ?, Status = 'ausgestellt', Datum = ?, Leistung_Von = ?, Leistung_Bis = ?, Faellig = ?, \
             Firma_ID = ?, Firma_Name = ?, Firma_Strasse = ?, Firma_PLZ = ?, Firma_Ort = ?, Firma_Land = ?, Firma_Steuernummer = ?, Firma_UStIdNr = ?, \
             Kleinunternehmer = ?, Summe_Netto = {money}, Summe_USt = {money}, Summe_Brutto = {money}, \
             Datei = ?, Sha256 = ?, Ausgestellt_Von = ?, Ausgestellt_Am = ?{extra} WHERE ID = ?",
            money = decimal::param(Scale::Money)
        ),
        vals,
    )
    .await?;
    // the issue booking (receivables to revenue), in this transaction; a
    // cancellation is booked by `cancel_now` on the original
    if !storno && super::journal::available(&tx.schema) {
        super::journal::sync_invoice(tx, actor, id).await?;
        // lines selling a fixed asset: its disposal (v51)
        super::disposal::by_invoice_tx(tx, actor, id, &nummer, today, small).await?;
    }
    Ok((Issued { id, nummer, datei, sha256, summe_brutto: t.brutto, warnungen }, written))
}

/// Runs `f` as its own task: a client that drops the request (HTTP timeout,
/// closed MCP session) cannot stop it between commit and keeping the file.
async fn detached<F>(f: F) -> Result<Issued>
where
    F: std::future::Future<Output = Result<Issued>> + Send + 'static,
{
    tokio::spawn(f).await.map_err(|e| anyhow!("Ausstellen abgebrochen: {e}"))?
}

/// Issues a draft: number, PDF/A-3 with CII, file, lock – all or nothing.
pub async fn issue(db: &Db, store: &Store, actor: &Actor, id: i64) -> Result<Issued> {
    let (db, store, actor) = (db.clone(), store.clone(), actor.clone());
    detached(async move { crate::db::retry_deadlock(|| issue_now(&db, &store, &actor, id)).await }).await
}

async fn issue_now(db: &Db, store: &Store, actor: &Actor, id: i64) -> Result<Issued> {
    let ext = Ext::of(db).await;
    let mut tx = db.begin(&actor.user).await?;
    let (issued, written) = issue_in_tx(&mut tx, &ext, store, actor, id, None).await?;
    tx.commit().await?;
    written.keep();
    tracing::info!("Rechnung {} ausgestellt ({})", issued.nummer, actor.user);
    Ok(issued)
}

/// Cancels an issued invoice: cancellation invoice (own number, negative
/// quantities, reference) issued and the original set to `storniert`, in one
/// transaction. Returns the cancellation.
pub async fn cancel(db: &Db, store: &Store, actor: &Actor, id: i64) -> Result<Issued> {
    let (db, store, actor) = (db.clone(), store.clone(), actor.clone());
    detached(async move { crate::db::retry_deadlock(|| cancel_now(&db, &store, &actor, id)).await }).await
}

async fn cancel_now(db: &Db, store: &Store, actor: &Actor, id: i64) -> Result<Issued> {
    let ext = Ext::of(db).await;
    let mut tx = db.begin(&actor.user).await?;
    let h = header(&mut tx, &ext, id, true).await?;
    let status = text(&h, "status");
    let nummer = text(&h, "nummer");
    if text(&h, "art") != "Rechnung" {
        return Err(invalid(format!("{nummer} ist keine Rechnung: nur Rechnungen lassen sich stornieren")));
    }
    if status != ISSUED && status != PAID {
        return Err(conflict(match status.as_str() {
            DRAFT => "Ein Entwurf wird nicht storniert, sondern gelöscht".to_string(),
            _ => format!("Rechnung {nummer} ist bereits {status}"),
        }));
    }
    let datum = date(&h, "datum").ok_or_else(|| anyhow!("Rechnung {nummer} ohne Datum"))?;
    let sid = insert(
        &mut tx,
        "INSERT INTO elager_rechnung (Art, Status, Waehrung, Adr_ID, Kunde_Name, Kunde_Zusatz, Kunde_Strasse, Kunde_PLZ, Kunde_Ort, Kunde_Land, \
         Kunde_UStIdNr, Kleinunternehmer, Leistung_Von, Leistung_Bis, Bezug_ID) \
         SELECT 'Storno', 'Entwurf', Waehrung, Adr_ID, Kunde_Name, Kunde_Zusatz, Kunde_Strasse, Kunde_PLZ, Kunde_Ort, Kunde_Land, Kunde_UStIdNr, \
         Kleinunternehmer, Leistung_Von, Leistung_Bis, ID FROM elager_rechnung WHERE ID = ?",
        vec![Value::Int(id)],
    )
    .await?;
    // the original's project and customer number (read above, set as values:
    // MySQL refuses an UPDATE with a subselect on the same table)
    if ext.projekt {
        tx.execute("UPDATE elager_rechnung SET Projekt_ID = ? WHERE ID = ?", &[opt_int(h.int("projekt_id")), Value::Int(sid)]).await?;
    }
    if ext.kunde_nr {
        tx.execute("UPDATE elager_rechnung SET Kunde_Nr = ? WHERE ID = ?", &[opt_text(&text(&h, "kunde_nr")), Value::Int(sid)]).await?;
    }
    tx.execute(
        "INSERT INTO elager_rechnungpos (Rechnung_ID, Nr, Bezeichnung, Beschreibung, Menge, Einheit, Einzelpreis, Rabatt, USt_Satz, USt_Kategorie, \
         UstSatz_ID, Netto, BauteilVariante_ID, ProjektPos_ID) \
         SELECT ?, Nr, Bezeichnung, Beschreibung, -Menge, Einheit, Einzelpreis, Rabatt, USt_Satz, USt_Kategorie, UstSatz_ID, -Netto, \
         BauteilVariante_ID, ProjektPos_ID FROM elager_rechnungpos WHERE Rechnung_ID = ? ORDER BY Nr",
        &[Value::Int(sid), Value::Int(id)],
    )
    .await?;
    let (issued, written) = issue_in_tx(&mut tx, &ext, store, actor, sid, Some((nummer.clone(), datum))).await?;
    tx.execute("UPDATE elager_rechnung SET Status = 'storniert' WHERE ID = ?", &[Value::Int(id)]).await?;
    // the journal: reverse the issue bookings (booked first if the invoice predates J1)
    if super::journal::available(&tx.schema) {
        super::journal::sync_invoice(&mut tx, actor, id).await?;
        // a fixed asset sold by the invoice is active again (v51)
        super::disposal::on_invoice_cancel_tx(&mut tx, actor, id, super::today()).await?;
    }
    tx.commit().await?;
    written.keep();
    tracing::info!("Rechnung {nummer} storniert durch {} ({})", issued.nummer, actor.user);
    Ok(issued)
}

/// A payment ("Zahlung erfassen"): see `journal::PaymentInput`.
pub type Payment = super::journal::PaymentInput;

/// Records a payment of an issued invoice in the journal (`journal::record_payment`):
/// amount default the open balance, partial and over-payments allowed; the
/// status becomes `bezahlt` once the balance is 0 or less.
pub async fn mark_paid(db: &Db, actor: &Actor, id: i64, p: &Payment) -> Result<super::journal::PaymentResult> {
    super::journal::record_payment(db, actor, id, p).await
}

/// Preview of draft `id` as PDF: laid out like issuing, with "ENTWURF" in place of
/// the number and across every page, without the electronic invoice attached;
/// nothing stored, no number taken. Read-only. The clerk: the one the invoice
/// would name when `user` issued it ("": none).
pub async fn preview_as(db: &Db, store: &Store, id: i64, user: &str) -> Result<Vec<u8>> {
    let clerk = super::clerk::current(db, user, "rechnung", id).await?;
    let ext = Ext::of(db).await;
    let mut tx = db.begin_read().await?;
    let h = header(&mut tx, &ext, id, false).await?;
    if text(&h, "status") != DRAFT {
        return Err(invalid("Die Vorschau gibt es nur für Entwürfe; eine ausgestellte Rechnung als PDF öffnen"));
    }
    let today = super::today();
    let c = company(&mut tx, &ext, today, false).await?.ok_or_else(|| super::sales_company::none_on(today))?;
    let storno = text(&h, "art") == "Storno";
    let small = if storno { h.int("kleinunternehmer").unwrap_or(0) != 0 } else { c.kleinunternehmer };
    let mut pos = lines(&mut tx, id).await?;
    for l in &mut pos {
        l.netto = einvoice::round2(l.menge * l.einzelpreis);
    }
    let (_, projekt) = invoice_project(&mut tx, &ext, &h, &pos).await?;
    let kunde_nr = match h.text("kunde_nr").map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        Some(k) => k,
        None => customer_number(&mut tx, h.int("adr_id")).await?,
    };
    let mut doc = draft_doc(&h, &pos, &c, small, today, "ENTWURF", None, projekt, kunde_nr);
    doc.angebot = offer_number(&mut tx, h.int("kosten_id").filter(|k| *k > 0)).await?;
    doc.auftrag = super::customer_ab::number_of_invoice(&mut tx, id).await?.map(|(_, n)| n);
    doc.ansprechpartner = clerk.as_ref().map(super::clerk::line);
    let logo = load_logo(&mut tx, c.logo_id).await?;
    drop(tx);
    let template = store.template()?;
    let data = einvoice::template_data(&doc);
    tokio::task::spawn_blocking(move || invoicepdf::render_draft(&template, &data, logo.as_ref(), today))
        .await
        .map_err(|e| anyhow!("PDF-Erzeugung abgebrochen: {e}"))?
}

/// The stored PDF of an issued invoice: file name and bytes; the SHA-256 is
/// checked against the one recorded at issue.
pub async fn pdf(db: &Db, store: &Store, id: i64) -> Result<(String, Vec<u8>)> {
    let r = db
        .query_one("SELECT Nummer, Datei, Sha256, Status FROM elager_rechnung WHERE ID = ?", &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Rechnung {id} nicht gefunden")))?;
    let rel = r.text("datei").filter(|d| !d.trim().is_empty()).ok_or_else(|| invalid("Ein Entwurf hat noch kein PDF: erst ausstellen"))?;
    let path = store.path(rel.trim())?;
    let bytes = tokio::fs::read(&path).await.map_err(|e| not_found(format!("PDF {} nicht lesbar: {e}", path.display())))?;
    let sha = super::datasheets::sha256_hex(&bytes);
    if r.text("sha256").is_some_and(|s| !s.eq_ignore_ascii_case(sha.trim())) {
        return Err(conflict(format!("PDF {} wurde nach dem Ausstellen verändert (SHA-256 stimmt nicht)", path.display())));
    }
    Ok((format!("{}.pdf", text(&r, "nummer")), bytes))
}

#[cfg(test)]
#[path = "invoice_tests.rs"]
pub(crate) mod tests;
