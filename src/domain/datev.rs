// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DATEV export (phase J5 of `docs/BUCHHALTUNG.md`, = R4 of
//! `docs/ANGEBOT-RECHNUNG.md`): the journal as a DATEV "Buchungsstapel"
//! (format EXTF, category 21) and the personal accounts booked in the period
//! as "Debitoren/Kreditoren" master data (category 16), both for the tax
//! adviser. Reads the journal only; nothing is booked or changed.
//!
//! * **Settings** (`elager_datev`, DDL v40, `db::ddl_datev`): consultant and
//!   client number (entered by the user; without them no export), length of
//!   the general ledger accounts (default 4) and the first month of the
//!   fiscal year (default January).
//! * **One batch per fiscal year:** `von`/`bis` must lie in one fiscal year;
//!   the document date is written as `TTMM`, the year comes from the header.
//! * **Rows:** one per booking: amount (always > 0, decimal comma), `S`,
//!   `EUR`, Konto = debit account, Gegenkonto = credit account, no BU key
//!   (small business, § 19 UStG), Belegfeld 1 = document number (else the
//!   booking number), booking text (≤ 60), Festschreibung 1 for a booking in
//!   a locked month, else 0. A reversal (Storno) is exported as what it is in
//!   the journal: the mirrored booking (accounts swapped, positive amount),
//!   without the "Generalumkehr" flag.
//! * **Personal accounts:** a booking on the receivables account of the
//!   account mapping (`forderungen`) with an address gets the debtor number
//!   instead = the customer number of the address (`adr.KundNr`), numeric and
//!   in 10^L … 7·10^L − 1 (L = Sachkontenlänge: 10000–69999 for 4); on the
//!   payables account (`verbindlichkeiten`) the creditor number of
//!   `elager_kreditor` (70000–99999, so only with L = 4). A missing or
//!   unsuitable number refuses the export with the address named – ElagER
//!   never invents a number.
//! * **Encoding:** Windows-1252 ("ANSI"), lines end with CR LF, fields
//!   separated by `;`, texts in `"` with `"` doubled; characters Windows-1252
//!   lacks become `?` (warning).
//! * **Master data:** account number, name, address type, short name, EU
//!   country and VAT id, address type `STR`, street, postcode, city, country
//!   (ISO code), and the first active bank account of the address
//!   (`elager_bankkonto`, never EleLa's old `adr.IBAN`) with IBAN, BIC, bank.
//!   The file is for the tax adviser, so the IBAN is complete; it is never
//!   logged and never given out through MCP ([`Summary`] holds no person data
//!   beyond names in messages).
//!
//! # Assumptions about the DATEV format (no local source)
//!
//! No DATEV specification was available locally (repository, cargo registry,
//! documentation), so the layout below follows the publicly documented DATEV
//! format as known to the authors and **must be checked with the DATEV
//! checking program or by the tax adviser** before productive use. Every
//! assumption is marked `ASSUMPTION` in this file and listed in
//! `docs/BUCHHALTUNG.md` ("Umsetzung J5"). The field lists are constants
//! ([`BATCH_COLUMNS`], [`MASTER_COLUMNS`], [`header`]), so a correction is
//! one place.

use super::journal::{self, Booking};
use super::ledger::{self, ChartInfo};
use super::{invalid, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::ddl_datev::{KEY, TABLE};
use crate::db::{crud, Db, RowExt, Tx, Value};
use anyhow::Result;
use chrono::{Datelike, Months, NaiveDate, NaiveDateTime};
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::Value as J;
use std::collections::{BTreeMap, BTreeSet, HashMap};

const NEEDS_V40: &str = "Die DATEV-Einstellungen fehlen (ElagER-Erweiterung v40): ElagER einmal mit beschreibbarer Datenbank starten";

/// ASSUMPTION: consultant numbers 1001–9999999, client numbers 1–99999.
pub const BERATER_MIN: i64 = 1001;
pub const BERATER_MAX: i64 = 9_999_999;
pub const MANDANT_MIN: i64 = 1;
pub const MANDANT_MAX: i64 = 99_999;
/// ASSUMPTION: DATEV allows general ledger accounts of 4 to 8 digits.
pub const LENGTH_MIN: i64 = 4;
pub const LENGTH_MAX: i64 = 8;

/// Longest booking text (DATEV).
pub const TEXT_MAX: usize = 60;
/// ASSUMPTION: Belegfeld 1 holds at most 36 characters of `A-Z a-z 0-9 $ & % * + - /`.
pub const BELEGFELD_MAX: usize = 36;

/// The tax adviser checks: on every summary.
pub const NOTE: &str = "DATEV-Format ohne lokal vorliegende Spezifikation umgesetzt – vor der ersten Übergabe mit dem DATEV-Prüfprogramm bzw. dem Steuerberater prüfen";

/// The table exists (DDL v40).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE)
}

// ---------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------

/// The DATEV settings (Einstellungen → Betrieb → DATEV-Export).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Settings {
    pub beraternummer: Option<i64>,
    pub mandantennummer: Option<i64>,
    /// length of the general ledger accounts (4 … 8)
    pub sachkontenlaenge: i64,
    /// first month of the fiscal year (1 = January); the fiscal year starts on its 1st
    pub wj_beginn_monat: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { beraternummer: None, mandantennummer: None, sachkontenlaenge: 4, wj_beginn_monat: 1 }
    }
}

impl Settings {
    /// What is missing for an export (German messages).
    pub fn missing(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.beraternummer.is_none() {
            v.push("Beraternummer fehlt (Einstellungen → Betrieb → DATEV-Export; vom Steuerberater)".to_string());
        }
        if self.mandantennummer.is_none() {
            v.push("Mandantennummer fehlt (Einstellungen → Betrieb → DATEV-Export; vom Steuerberater)".to_string());
        }
        v
    }
}

fn check_range(what: &str, v: i64, min: i64, max: i64) -> Result<i64> {
    if (min..=max).contains(&v) {
        Ok(v)
    } else {
        Err(invalid(format!("{what}: {v} liegt nicht zwischen {min} und {max}")))
    }
}

/// Number of a JSON field: integer or digits in a string; `null`/"" → None.
fn num(input: &J, key: &str, what: &str) -> Result<Option<Option<i64>>> {
    match input.get(key) {
        None => Ok(None),
        Some(J::Null) => Ok(Some(None)),
        Some(J::Number(n)) => n.as_i64().map(|i| Some(Some(i))).ok_or_else(|| invalid(format!("{what}: ganze Zahl erwartet"))),
        Some(J::String(s)) if s.trim().is_empty() => Ok(Some(None)),
        Some(J::String(s)) => s.trim().parse::<i64>().map(|i| Some(Some(i))).map_err(|_| invalid(format!("{what}: „{}“ ist keine ganze Zahl", s.trim()))),
        Some(_) => Err(invalid(format!("{what}: ganze Zahl erwartet"))),
    }
}

/// Applies `input` (`beraternummer`, `mandantennummer`, `sachkontenlaenge`,
/// `wj_beginn_monat`; omitted keys stay) and checks the ranges.
pub fn apply(s: &mut Settings, input: &J) -> Result<()> {
    if !input.is_object() {
        return Err(invalid("DATEV-Einstellungen: JSON-Objekt erwartet"));
    }
    if let Some(v) = num(input, "beraternummer", "Beraternummer")? {
        s.beraternummer = v.map(|v| check_range("Beraternummer", v, BERATER_MIN, BERATER_MAX)).transpose()?;
    }
    if let Some(v) = num(input, "mandantennummer", "Mandantennummer")? {
        s.mandantennummer = v.map(|v| check_range("Mandantennummer", v, MANDANT_MIN, MANDANT_MAX)).transpose()?;
    }
    if let Some(v) = num(input, "sachkontenlaenge", "Sachkontenlänge")? {
        s.sachkontenlaenge = check_range("Sachkontenlänge", v.unwrap_or(4), LENGTH_MIN, LENGTH_MAX)?;
    }
    if let Some(v) = num(input, "wj_beginn_monat", "Beginn des Wirtschaftsjahres (Monat)")? {
        s.wj_beginn_monat = check_range("Beginn des Wirtschaftsjahres (Monat)", v.unwrap_or(1), 1, 12)?;
    }
    Ok(())
}

async fn settings_tx(tx: &mut Tx) -> Result<Settings> {
    if !available(&tx.schema) {
        return Ok(Settings::default());
    }
    let r = tx
        .query_one(&format!("SELECT Beraternummer, Mandantennummer, Sachkontenlaenge, WJ_Beginn_Monat FROM {TABLE} WHERE Schluessel = ?"), &[Value::Text(KEY.into())])
        .await?;
    Ok(match r {
        None => Settings::default(),
        Some(r) => Settings {
            beraternummer: r.int("beraternummer"),
            mandantennummer: r.int("mandantennummer"),
            sachkontenlaenge: r.int("sachkontenlaenge").unwrap_or(4),
            wj_beginn_monat: r.int("wj_beginn_monat").unwrap_or(1),
        },
    })
}

/// The stored settings (defaults while none are stored).
pub async fn settings(db: &Db) -> Result<Settings> {
    let mut tx = db.begin_read().await?;
    settings_tx(&mut tx).await
}

fn is_unique_violation(e: &anyhow::Error) -> bool {
    e.chain().any(|c| match c.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::Database(d)) => d.kind() == sqlx::error::ErrorKind::UniqueViolation,
        _ => false,
    })
}

/// Saves the settings (one row, created on the first save).
pub async fn save_settings(db: &Db, actor: &Actor, input: &J) -> Result<Settings> {
    if !available(&*db.schema().await) {
        return Err(super::conflict(NEEDS_V40));
    }
    let mut tx = db.begin(&actor.user).await?;
    let lock = tx.for_update();
    let row = tx.query_one(&format!("SELECT ID FROM {TABLE} WHERE Schluessel = ?{lock}"), &[Value::Text(KEY.into())]).await?;
    let mut s = settings_tx(&mut tx).await?;
    apply(&mut s, input)?;
    let mut d = crud::Data::new();
    d.insert("beraternummer".into(), s.beraternummer.map(Value::Int).unwrap_or(Value::Null));
    d.insert("mandantennummer".into(), s.mandantennummer.map(Value::Int).unwrap_or(Value::Null));
    d.insert("sachkontenlaenge".into(), Value::Int(s.sachkontenlaenge));
    d.insert("wj_beginn_monat".into(), Value::Int(s.wj_beginn_monat));
    match row.and_then(|r| r.int("id")) {
        Some(id) => {
            crud::update(&mut tx, TABLE, id, &d).await?;
        }
        None => {
            d.insert("schluessel".into(), Value::Text(KEY.into()));
            // two first saves at once: the unique key lets one win
            if let Err(e) = crud::insert(&mut tx, TABLE, &d).await {
                if is_unique_violation(&e) {
                    return Err(super::conflict("Die DATEV-Einstellungen wurden gerade von anderer Stelle angelegt – bitte neu laden und erneut speichern"));
                }
                return Err(e);
            }
        }
    }
    tx.commit().await?;
    Ok(s)
}

// ---------------------------------------------------------------------------
// Fiscal year
// ---------------------------------------------------------------------------

/// First day of the fiscal year containing `d` (it starts on the 1st of `month`).
pub fn fiscal_year_start(d: NaiveDate, month: i64) -> NaiveDate {
    let m = month.clamp(1, 12) as u32;
    let y = if d.month() >= m { d.year() } else { d.year() - 1 };
    NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(d)
}

/// Last day of the fiscal year starting on `start`.
pub fn fiscal_year_end(start: NaiveDate) -> NaiveDate {
    start.checked_add_months(Months::new(12)).and_then(|d| d.pred_opt()).unwrap_or(start)
}

/// Checks the period: `von` ≤ `bis`, both in one fiscal year. Returns the
/// start of that fiscal year.
pub fn check_period(von: NaiveDate, bis: NaiveDate, month: i64) -> Result<NaiveDate> {
    if von > bis {
        return Err(invalid("Zeitraum: von liegt nach bis"));
    }
    let start = fiscal_year_start(von, month);
    let end = fiscal_year_end(start);
    if bis > end {
        return Err(invalid(format!(
            "Zeitraum {} bis {} geht über das Wirtschaftsjahr hinaus ({} bis {}): je Wirtschaftsjahr ein eigener Buchungsstapel",
            de(von),
            de(bis),
            de(start),
            de(end)
        )));
    }
    Ok(start)
}

fn de(d: NaiveDate) -> String {
    d.format("%d.%m.%Y").to_string()
}

/// `von`/`bis` with defaults: the fiscal year of today, up to its end.
pub fn period_or_default(von: Option<NaiveDate>, bis: Option<NaiveDate>, month: i64) -> (NaiveDate, NaiveDate) {
    let start = fiscal_year_start(von.or(bis).unwrap_or_else(super::today), month);
    (von.unwrap_or(start), bis.unwrap_or_else(|| fiscal_year_end(start)))
}

// ---------------------------------------------------------------------------
// The CSV format
// ---------------------------------------------------------------------------

/// The columns of the Buchungsstapel. ASSUMPTION: format version 700,
/// Buchungsstapel format version 13 with these 125 columns in this order;
/// ElagER fills 1–3, 7, 8, 10, 11, 14 and 114 (Festschreibung).
pub const BATCH_COLUMNS: &[&str] = &[
    "Umsatz (ohne Soll/Haben-Kz)",
    "Soll/Haben-Kennzeichen",
    "WKZ Umsatz",
    "Kurs",
    "Basis-Umsatz",
    "WKZ Basis-Umsatz",
    "Konto",
    "Gegenkonto (ohne BU-Schlüssel)",
    "BU-Schlüssel",
    "Belegdatum",
    "Belegfeld 1",
    "Belegfeld 2",
    "Skonto",
    "Buchungstext",
    "Postensperre",
    "Diverse Adressnummer",
    "Geschäftspartnerbank",
    "Sachverhalt",
    "Zinssperre",
    "Beleglink",
    "Beleginfo - Art 1",
    "Beleginfo - Inhalt 1",
    "Beleginfo - Art 2",
    "Beleginfo - Inhalt 2",
    "Beleginfo - Art 3",
    "Beleginfo - Inhalt 3",
    "Beleginfo - Art 4",
    "Beleginfo - Inhalt 4",
    "Beleginfo - Art 5",
    "Beleginfo - Inhalt 5",
    "Beleginfo - Art 6",
    "Beleginfo - Inhalt 6",
    "Beleginfo - Art 7",
    "Beleginfo - Inhalt 7",
    "Beleginfo - Art 8",
    "Beleginfo - Inhalt 8",
    "KOST1 - Kostenstelle",
    "KOST2 - Kostenstelle",
    "Kost-Menge",
    "EU-Land u. UStID (Bestimmung)",
    "EU-Steuersatz (Bestimmung)",
    "Abw. Versteuerungsart",
    "Sachverhalt L+L",
    "Funktionsergänzung L+L",
    "BU 49 Hauptfunktionstyp",
    "BU 49 Hauptfunktionsnummer",
    "BU 49 Funktionsergänzung",
    "Zusatzinformation - Art 1",
    "Zusatzinformation- Inhalt 1",
    "Zusatzinformation - Art 2",
    "Zusatzinformation- Inhalt 2",
    "Zusatzinformation - Art 3",
    "Zusatzinformation- Inhalt 3",
    "Zusatzinformation - Art 4",
    "Zusatzinformation- Inhalt 4",
    "Zusatzinformation - Art 5",
    "Zusatzinformation- Inhalt 5",
    "Zusatzinformation - Art 6",
    "Zusatzinformation- Inhalt 6",
    "Zusatzinformation - Art 7",
    "Zusatzinformation- Inhalt 7",
    "Zusatzinformation - Art 8",
    "Zusatzinformation- Inhalt 8",
    "Zusatzinformation - Art 9",
    "Zusatzinformation- Inhalt 9",
    "Zusatzinformation - Art 10",
    "Zusatzinformation- Inhalt 10",
    "Zusatzinformation - Art 11",
    "Zusatzinformation- Inhalt 11",
    "Zusatzinformation - Art 12",
    "Zusatzinformation- Inhalt 12",
    "Zusatzinformation - Art 13",
    "Zusatzinformation- Inhalt 13",
    "Zusatzinformation - Art 14",
    "Zusatzinformation- Inhalt 14",
    "Zusatzinformation - Art 15",
    "Zusatzinformation- Inhalt 15",
    "Zusatzinformation - Art 16",
    "Zusatzinformation- Inhalt 16",
    "Zusatzinformation - Art 17",
    "Zusatzinformation- Inhalt 17",
    "Zusatzinformation - Art 18",
    "Zusatzinformation- Inhalt 18",
    "Zusatzinformation - Art 19",
    "Zusatzinformation- Inhalt 19",
    "Zusatzinformation - Art 20",
    "Zusatzinformation- Inhalt 20",
    "Stück",
    "Gewicht",
    "Zahlweise",
    "Forderungsart",
    "Veranlagungsjahr",
    "Zugeordnete Fälligkeit",
    "Skontotyp",
    "Auftragsnummer",
    "Buchungstyp",
    "USt-Schlüssel (Anzahlungen)",
    "EU-Land (Anzahlungen)",
    "Sachverhalt L+L (Anzahlungen)",
    "EU-Steuersatz (Anzahlungen)",
    "Erlöskonto (Anzahlungen)",
    "Herkunft-Kz",
    "Buchungs GUID",
    "KOST-Datum",
    "SEPA-Mandatsreferenz",
    "Skontosperre",
    "Gesellschaftername",
    "Beteiligtennummer",
    "Identifikationsnummer",
    "Zeichnernummer",
    "Postensperre bis",
    "Bezeichnung SoBil-Sachverhalt",
    "Kennzeichen SoBil-Buchung",
    "Festschreibung",
    "Leistungsdatum",
    "Datum Zuord. Steuerperiode",
    "Fälligkeit",
    "Generalumkehr (GU)",
    "Steuersatz",
    "Land",
    "Abrechnungsreferenz",
    "BVV-Position",
    "EU-Land u. UStID (Ursprung)",
    "EU-Steuersatz (Ursprung)",
    "Abw. Skontokonto",
];

/// 0-based index of column `name` of the Buchungsstapel.
fn col(name: &str) -> usize {
    BATCH_COLUMNS.iter().position(|c| *c == name).expect("DATEV column")
}

/// The columns of the master data "Debitoren/Kreditoren". ASSUMPTION:
/// format version 5; ElagER writes the first 51 columns (up to the first bank
/// account) and leaves out the rest (bank accounts 2–5, dunning, payment
/// terms …), assuming the import takes missing trailing columns as empty.
pub const MASTER_COLUMNS: &[&str] = &[
    "Konto",
    "Name (Adressatentyp Unternehmen)",
    "Unternehmensgegenstand",
    "Name (Adressatentyp natürl. Person)",
    "Vorname (Adressatentyp natürl. Person)",
    "Name (Adressatentyp keine Angabe)",
    "Adressatentyp",
    "Kurzbezeichnung",
    "EU-Land",
    "EU-UStID",
    "Anrede",
    "Titel/Akad. Grad",
    "Adelstitel",
    "Namensvorsatz",
    "Adressart",
    "Straße",
    "Postfach",
    "Postleitzahl",
    "Ort",
    "Land",
    "Versandzusatz",
    "Adresszusatz",
    "Abweichende Anrede",
    "Abw. Zustellbezeichnung 1",
    "Abw. Zustellbezeichnung 2",
    "Kennz. Korrespondenzadresse",
    "Adresse Gültig von",
    "Adresse Gültig bis",
    "Telefon",
    "Bemerkung (Telefon)",
    "Telefon GL",
    "Bemerkung (Telefon GL)",
    "E-Mail",
    "Bemerkung (E-Mail)",
    "Internet",
    "Bemerkung (Internet)",
    "Fax",
    "Bemerkung (Fax)",
    "Sonstige",
    "Bemerkung (Sonstige)",
    "Bankleitzahl 1",
    "Bankbezeichnung 1",
    "Bank-Kontonummer 1",
    "Länderkennzeichen 1",
    "IBAN-Nr. 1",
    "Leerfeld",
    "SWIFT-Code 1",
    "Abw. Kontoinhaber 1",
    "Kennz. Hauptbankverb. 1",
    "Bankverb 1 Gültig von",
    "Bankverb 1 Gültig bis",
];

fn mcol(name: &str) -> usize {
    MASTER_COLUMNS.iter().position(|c| *c == name).expect("DATEV column")
}

/// One CSV field. ASSUMPTION: numbers and flags (amounts, accounts,
/// dates, Festschreibung, Adressatentyp, Hauptbankverbindung) are written
/// without quotes, texts (also codes like "S", "EUR", "STR", postcodes,
/// document numbers) in quotes.
#[derive(Debug, Clone, PartialEq)]
enum F {
    Empty,
    /// written as is (numbers, codes without quotes)
    Raw(String),
    /// written in quotes
    Text(String),
}

/// A text field: line breaks and tabs become spaces, `"` is doubled.
fn quote(s: &str) -> String {
    let clean: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    format!("\"{}\"", clean.replace('"', "\"\""))
}

fn line(fields: &[F]) -> String {
    fields
        .iter()
        .map(|f| match f {
            F::Empty => String::new(),
            F::Raw(s) => s.clone(),
            F::Text(s) => quote(s),
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// Amount with decimal comma, two places, no thousands separator.
pub fn amount(d: Decimal) -> String {
    decimal::fixed(d, Scale::Money).to_string().replace('.', ",")
}

/// Encodes `s` as Windows-1252; characters it lacks become `?` (counted).
pub fn to_cp1252(s: &str) -> (Vec<u8>, usize) {
    let mut out = Vec::with_capacity(s.len());
    let mut bad = 0;
    let mut buf = [0u8; 4];
    for c in s.chars() {
        let (b, _, err) = encoding_rs::WINDOWS_1252.encode(c.encode_utf8(&mut buf));
        if err || b.len() != 1 {
            out.push(b'?');
            bad += 1;
        } else {
            out.extend_from_slice(&b);
        }
    }
    (out, bad)
}

/// What goes into the header line.
#[derive(Debug, Clone)]
pub struct Head {
    pub settings: Settings,
    pub wj_beginn: NaiveDate,
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub erzeugt: NaiveDateTime,
    pub benutzer: String,
    /// `SKR03` → `03`
    pub kontenrahmen: Option<String>,
    /// all rows in locked months (batch header field 21)
    pub festgeschrieben: bool,
}

/// Category of a file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Batch,
    Master,
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y%m%d").to_string()
}

/// The two-digit SKR code of a chart (`SKR03` → `03`), None for others.
pub fn skr_code(chart: &str) -> Option<String> {
    let c = chart.trim().to_uppercase();
    let n = c.strip_prefix("SKR")?;
    (n.len() == 2 && n.chars().all(|c| c.is_ascii_digit())).then(|| n.to_string())
}

/// The header line (31 fields). ASSUMPTION: field order of format version 700:
/// 1 "EXTF", 2 version 700, 3 category (21 Buchungsstapel, 16
/// Debitoren/Kreditoren), 4 format name, 5 format version (13 resp. 5),
/// 6 created (JJJJMMTTHHMMSSmmm), 7 imported (empty), 8 origin "RE",
/// 9 exported by, 10 imported by (empty), 11 consultant, 12 client,
/// 13 fiscal year start (JJJJMMTT), 14 account length, 15/16 date from/to
/// (JJJJMMTT; empty for master data), 17 name of the batch (≤ 30), 18
/// dictation code (empty), 19 booking type 1 (financial accounting), 20
/// accounting purpose 0, 21 Festschreibung, 22 currency "EUR" (19–22 empty
/// for master data), 23 reserved, 24 derivative flag, 25/26 reserved, 27 SKR
/// ("03"/"04"), 28 industry solution id, 29/30 reserved, 31 application info.
pub fn header(h: &Head, kind: Kind) -> String {
    let batch = kind == Kind::Batch;
    let (kat, name, ver) = if batch { ("21", "Buchungsstapel", "13") } else { ("16", "Debitoren/Kreditoren", "5") };
    let user: String = h.benutzer.chars().take(25).collect();
    let bez = if batch { format!("ElagER Buchungen {}", h.wj_beginn.year()) } else { "ElagER Debitoren/Kreditoren".to_string() };
    let opt = |b: bool, f: F| if b { f } else { F::Empty };
    let fields = vec![
        F::Text("EXTF".into()),
        F::Raw("700".into()),
        F::Raw(kat.into()),
        F::Text(name.into()),
        F::Raw(ver.into()),
        F::Raw(format!("{}{:03}", h.erzeugt.format("%Y%m%d%H%M%S"), h.erzeugt.and_utc().timestamp_subsec_millis().min(999))),
        F::Empty,
        F::Text("RE".into()),
        F::Text(user),
        F::Text(String::new()),
        F::Raw(h.settings.beraternummer.map(|n| n.to_string()).unwrap_or_default()),
        F::Raw(h.settings.mandantennummer.map(|n| n.to_string()).unwrap_or_default()),
        F::Raw(ymd(h.wj_beginn)),
        F::Raw(h.settings.sachkontenlaenge.to_string()),
        opt(batch, F::Raw(ymd(h.von))),
        opt(batch, F::Raw(ymd(h.bis))),
        F::Text(bez.chars().take(30).collect()),
        F::Text(String::new()),
        opt(batch, F::Raw("1".into())),
        opt(batch, F::Raw("0".into())),
        opt(batch, F::Raw(if h.festgeschrieben { "1" } else { "0" }.into())),
        opt(batch, F::Text("EUR".into())),
        F::Empty,
        F::Text(String::new()),
        F::Empty,
        F::Empty,
        F::Text(h.kontenrahmen.as_deref().and_then(skr_code).unwrap_or_default()),
        F::Empty,
        F::Empty,
        F::Text(String::new()),
        F::Text(String::new()),
    ];
    debug_assert_eq!(fields.len(), 31);
    line(&fields)
}

/// One row of the Buchungsstapel, accounts already resolved.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub betrag: Decimal,
    pub konto: String,
    pub gegenkonto: String,
    pub belegdatum: NaiveDate,
    pub belegfeld1: String,
    pub text: String,
    pub festgeschrieben: bool,
}

/// Belegfeld 1 limited to the characters and length DATEV takes (others
/// become `-`); true when it had to be changed.
pub fn belegfeld(s: &str) -> (String, bool) {
    let ok = |c: char| c.is_ascii_alphanumeric() || "$&%*+-/".contains(c);
    let clean: String = s.trim().chars().map(|c| if ok(c) { c } else { '-' }).take(BELEGFELD_MAX).collect();
    let changed = clean != s.trim();
    (clean, changed)
}

fn batch_line(r: &Row) -> String {
    let mut f = vec![F::Empty; BATCH_COLUMNS.len()];
    f[col("Umsatz (ohne Soll/Haben-Kz)")] = F::Raw(amount(r.betrag));
    f[col("Soll/Haben-Kennzeichen")] = F::Text("S".into());
    f[col("WKZ Umsatz")] = F::Text("EUR".into());
    f[col("Konto")] = F::Raw(r.konto.clone());
    f[col("Gegenkonto (ohne BU-Schlüssel)")] = F::Raw(r.gegenkonto.clone());
    f[col("Belegdatum")] = F::Raw(r.belegdatum.format("%d%m").to_string());
    f[col("Belegfeld 1")] = F::Text(r.belegfeld1.clone());
    f[col("Buchungstext")] = F::Text(r.text.chars().take(TEXT_MAX).collect());
    f[col("Festschreibung")] = F::Raw(if r.festgeschrieben { "1" } else { "0" }.into());
    line(&f)
}

/// The Buchungsstapel as Windows-1252 bytes and the number of characters
/// replaced by `?`.
pub fn render_batch(h: &Head, rows: &[Row]) -> (Vec<u8>, usize) {
    let mut s = header(h, Kind::Batch);
    s.push_str("\r\n");
    s.push_str(&BATCH_COLUMNS.join(";"));
    s.push_str("\r\n");
    for r in rows {
        s.push_str(&batch_line(r));
        s.push_str("\r\n");
    }
    to_cp1252(&s)
}

/// A personal account of the master data.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Person {
    pub konto: i64,
    pub firma: String,
    pub name: String,
    pub strasse: String,
    pub plz: String,
    pub ort: String,
    /// ISO code, empty if unknown
    pub land: String,
    pub ustidnr: String,
    pub iban: String,
    pub bic: String,
    pub bank: String,
    pub kontoinhaber: String,
}

fn master_line(p: &Person) -> String {
    let mut f = vec![F::Empty; MASTER_COLUMNS.len()];
    f[mcol("Konto")] = F::Raw(p.konto.to_string());
    // ASSUMPTION: Adressatentyp 2 = Unternehmen, 0 = keine Angabe
    if p.firma.is_empty() {
        f[mcol("Name (Adressatentyp keine Angabe)")] = F::Text(p.name.chars().take(50).collect());
        f[mcol("Adressatentyp")] = F::Raw("0".into());
    } else {
        f[mcol("Name (Adressatentyp Unternehmen)")] = F::Text(p.firma.chars().take(50).collect());
        f[mcol("Adressatentyp")] = F::Raw("2".into());
    }
    let short = if p.firma.is_empty() { &p.name } else { &p.firma };
    f[mcol("Kurzbezeichnung")] = F::Text(short.chars().take(15).collect());
    let vat: String = p.ustidnr.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    if vat.len() > 2 && vat[..2].chars().all(|c| c.is_ascii_alphabetic()) {
        // ASSUMPTION: EU-Land = the two letters, EU-UStID = the rest
        f[mcol("EU-Land")] = F::Text(vat[..2].to_string());
        f[mcol("EU-UStID")] = F::Text(vat[2..].to_string());
    }
    if !(p.strasse.is_empty() && p.plz.is_empty() && p.ort.is_empty()) {
        // ASSUMPTION: Adressart "STR" = street address
        f[mcol("Adressart")] = F::Text("STR".into());
        f[mcol("Straße")] = F::Text(p.strasse.chars().take(36).collect());
        f[mcol("Postleitzahl")] = F::Text(p.plz.chars().take(10).collect());
        f[mcol("Ort")] = F::Text(p.ort.chars().take(30).collect());
        f[mcol("Land")] = F::Text(p.land.clone());
    }
    if !p.iban.is_empty() {
        f[mcol("Bankbezeichnung 1")] = F::Text(p.bank.chars().take(30).collect());
        f[mcol("Länderkennzeichen 1")] = F::Text(p.iban.chars().take(2).collect());
        f[mcol("IBAN-Nr. 1")] = F::Text(p.iban.clone());
        f[mcol("SWIFT-Code 1")] = F::Text(p.bic.clone());
        f[mcol("Abw. Kontoinhaber 1")] = F::Text(p.kontoinhaber.chars().take(70).collect());
        f[mcol("Kennz. Hauptbankverb. 1")] = F::Raw("1".into());
    }
    line(&f)
}

/// The master data file as Windows-1252 bytes and the number of replaced characters.
pub fn render_master(h: &Head, persons: &[Person]) -> (Vec<u8>, usize) {
    let mut s = header(h, Kind::Master);
    s.push_str("\r\n");
    s.push_str(&MASTER_COLUMNS.join(";"));
    s.push_str("\r\n");
    for p in persons {
        s.push_str(&master_line(p));
        s.push_str("\r\n");
    }
    to_cp1252(&s)
}

// ---------------------------------------------------------------------------
// From the journal
// ---------------------------------------------------------------------------

/// What an export would contain (preview, MCP): counts, sums, period,
/// problems. No person data (no IBAN, no address).
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub wj_beginn: NaiveDate,
    pub wj_ende: NaiveDate,
    pub kontenrahmen: Option<String>,
    pub buchungen: usize,
    /// every row is "S" with its amount: debit and credit sums are equal
    pub summe_soll: Decimal,
    pub summe_haben: Decimal,
    pub festgeschrieben: usize,
    /// months of the period with bookings that are not locked
    pub offene_monate: Vec<String>,
    pub debitoren: usize,
    pub kreditoren: usize,
    /// refuse the export
    pub fehler: Vec<String>,
    pub warnungen: Vec<String>,
    pub exportierbar: bool,
    pub datei_buchungsstapel: String,
    pub datei_stammdaten: String,
    pub hinweis: &'static str,
}

/// Everything prepared for both files.
pub(crate) struct Prepared {
    pub summary: Summary,
    head: Head,
    rows: Vec<Row>,
    persons: Vec<Person>,
}

/// File name of the Buchungsstapel (DATEV convention `EXTF_…`).
pub fn batch_file_name(von: NaiveDate, bis: NaiveDate) -> String {
    format!("EXTF_Buchungsstapel_{}_{}.csv", ymd(von), ymd(bis))
}

/// File name of the master data.
pub fn master_file_name(von: NaiveDate, bis: NaiveDate) -> String {
    format!("EXTF_Stammdaten_Debitoren_Kreditoren_{}_{}.csv", ymd(von), ymd(bis))
}

/// The address data the master data need.
struct Addr {
    name: String,
    firma: String,
    strasse: String,
    plz: String,
    ort: String,
    land: String,
    ustidnr: String,
    kundnr: String,
}

async fn address(tx: &mut Tx, id: i64) -> Result<Option<Addr>> {
    let r = tx.query_one("SELECT Bezeichnung, Firma, Strasse, PLZ, Ort, Land, UsSTID, KundNr FROM adr WHERE ID = ?", &[Value::Int(id)]).await?;
    Ok(r.map(|r| {
        let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).unwrap_or_default();
        Addr { name: t("bezeichnung"), firma: t("firma"), strasse: t("strasse"), plz: t("plz"), ort: t("ort"), land: t("land"), ustidnr: t("usstid"), kundnr: t("kundnr") }
    }))
}

/// The last locked month (`JJJJ-MM`), None if none.
async fn last_locked(tx: &mut Tx) -> Result<Option<String>> {
    if !tx.schema.has_table(super::periods::TABLE) {
        return Ok(None);
    }
    Ok(tx.scalar(&format!("SELECT MAX(Periode) FROM {}", super::periods::TABLE), &[]).await?.to_text().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
}

/// The collective accounts (Sammelkonten) per (chart, debtor): today's
/// mapping of `forderungen` / `verbindlichkeiten` plus every account the
/// journal used as such in a booking whose sides are unambiguous:
/// * debit of an invoice's issue booking (`Rechnung`, Rechnung_ID, no
///   incoming document, no cancellation; J1 books receivables to revenue);
/// * credit of the release (`Rechnung`) of an incoming invoice that was not
///   paid at its release and is no credit note (`Belegtyp` 381 is booked as
///   `Gutschrift` anyway); the document row is frozen from its release on, so
///   `Zahlungsart`/`Zahlung_Privat` still show that state;
/// * debit of the payment (`Zahlung`) of an incoming document whose credit
///   is a money account and whose debit is not – a refund received (money to
///   payables) or a credit note paid back (money to expense) never counts.
///
/// Refunds, credit notes, over-payments and cancellations are never used to
/// derive an account. On top, an account derived from the journal is dropped
/// when today's mapping uses it for any other booking case or its type is
/// revenue or expense – a bank, cash, expense or revenue account is never a
/// collective account (review #193, CI after merging #192).
async fn collective_accounts(tx: &mut Tx, info: &ChartInfo, charts: &BTreeSet<String>) -> Result<BTreeMap<(String, bool), BTreeSet<String>>> {
    let mut m: BTreeMap<(String, bool), BTreeSet<String>> = BTreeMap::new();
    for c in charts {
        if let Some(k) = info.case(c, journal::RECEIVABLES) {
            m.entry((c.clone(), true)).or_default().insert(k.to_string());
        }
        if let Some(k) = info.case(c, ledger::PAYABLES) {
            m.entry((c.clone(), false)).or_default().insert(k.to_string());
        }
    }
    if !journal::available(&tx.schema) {
        return Ok(m);
    }
    let t = journal::TABLE;
    let incoming = tx.schema.has_col(t, "Eingangsbeleg_ID");
    let no_doc = if incoming { " AND Eingangsbeleg_ID IS NULL" } else { "" };
    // (sql, debtor, the derived account is the debit side, the other side must be money)
    let mut queries = vec![(
        format!(
            "SELECT DISTINCT Kontenrahmen, Soll_Konto, Haben_Konto FROM {t} \
             WHERE Belegart = '{}' AND Rechnung_ID IS NOT NULL AND Storno_Von_ID IS NULL{no_doc}",
            journal::KIND_INVOICE
        ),
        true,
        true,
        false,
    )];
    if incoming {
        queries.push((
            format!(
                "SELECT DISTINCT Kontenrahmen, Soll_Konto, Haben_Konto FROM {t} \
                 WHERE Belegart = '{}' AND Eingangsbeleg_ID IS NOT NULL AND Storno_Von_ID IS NULL",
                journal::KIND_PAYMENT
            ),
            false,
            true,
            true,
        ));
        let doc = super::incoming::TABLE;
        if tx.schema.has_table(doc) {
            let private = if tx.schema.has_col(doc, "Zahlung_Privat") { " AND COALESCE(e.Zahlung_Privat, 0) = 0" } else { "" };
            let credit_note = if tx.schema.has_col(doc, "Belegtyp") { " AND (e.Belegtyp IS NULL OR e.Belegtyp <> '381')" } else { "" };
            queries.push((
                format!(
                    "SELECT DISTINCT b.Kontenrahmen, b.Soll_Konto, b.Haben_Konto FROM {t} b JOIN {doc} e ON e.ID = b.Eingangsbeleg_ID \
                     WHERE b.Belegart = '{}' AND b.Storno_Von_ID IS NULL AND e.Zahlungsart IS NULL{private}{credit_note}",
                    journal::KIND_INVOICE
                ),
                false,
                false,
                false,
            ));
        }
    }
    for (sql, debtor, debit, other_is_money) in queries {
        for r in tx.query(&sql, &[]).await? {
            let f = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let (Some(c), Some(soll), Some(haben)) = (f("kontenrahmen"), f("soll_konto"), f("haben_konto")) else { continue };
            if !charts.contains(&c) {
                continue;
            }
            let (k, other) = if debit { (soll, haben) } else { (haben, soll) };
            let money = info.money(&c);
            if money.contains(&k) || (other_is_money && !money.contains(&other)) {
                continue;
            }
            if !derivable(info, &c, &k, debtor) {
                continue;
            }
            m.entry((c, debtor)).or_default().insert(k);
        }
    }
    Ok(m)
}

/// An account found in the journal may count as a collective account only if
/// today's mapping uses it for no other booking case and it is no revenue or
/// expense account.
fn derivable(info: &ChartInfo, chart: &str, konto: &str, debtor: bool) -> bool {
    let own = if debtor { journal::RECEIVABLES } else { ledger::PAYABLES };
    if info.cases_of(chart, konto).iter().any(|c| c != own) {
        return false;
    }
    !matches!(info.typ(chart, konto), Some(t) if t == ledger::INCOME || t == ledger::EXPENSE)
}

/// Which personal account a side of a booking is.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Debtor,
    Creditor,
}

/// Prepares the export of `von`–`bis` (defaults: the fiscal year of today).
pub(crate) async fn prepare(db: &Db, actor: &Actor, von: Option<NaiveDate>, bis: Option<NaiveDate>) -> Result<Prepared> {
    let schema = db.schema().await.clone();
    let mut tx = db.begin_read().await?;
    let settings = settings_tx(&mut tx).await?;
    let (von, bis) = period_or_default(von, bis, settings.wj_beginn_monat);
    let wj_beginn = check_period(von, bis, settings.wj_beginn_monat)?;
    let mut fehler = settings.missing();
    if !available(&schema) {
        fehler.push(NEEDS_V40.into());
    }
    let mut warnungen = Vec::new();
    let len = settings.sachkontenlaenge.clamp(LENGTH_MIN, LENGTH_MAX) as u32;
    let deb = (10i64.pow(len), 7 * 10i64.pow(len) - 1);
    let cred = (7 * 10i64.pow(len), 10i64.pow(len + 1) - 1);

    let mut bookings: Vec<Booking> = Vec::new();
    if journal::available(&schema) {
        let sql = format!("{} WHERE Belegdatum >= ? AND Belegdatum <= ? ORDER BY Belegdatum, ID", journal::select_for(db.backend, &schema));
        bookings = tx.query(&sql, &[Value::Date(von), Value::Date(bis)]).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
    }
    let info = ChartInfo::load(&mut tx).await?;
    let locked = last_locked(&mut tx).await?;
    let charts: BTreeSet<String> = bookings.iter().map(|b| b.kontenrahmen.clone()).collect();
    if charts.len() > 1 {
        fehler.push(format!(
            "Der Zeitraum enthält Buchungen in mehreren Kontenrahmen ({}): ein DATEV-Stapel kennt nur einen – Zeitraum am Wechsel teilen",
            charts.iter().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    let kontenrahmen = charts.iter().next().cloned();
    if let Some(k) = &kontenrahmen {
        if skr_code(k).is_none() {
            warnungen.push(format!("Kontenrahmen „{k}“ ist kein SKR03/SKR04: Feld SKR im Kopf bleibt leer"));
        }
    }

    // pass 1: which side of which booking is a personal account. The
    // collective accounts come from the journal itself, not only from today's
    // account mapping (S2 of the review of #193): the mapping of `forderungen`
    // and `verbindlichkeiten` can be changed after bookings exist, and a
    // booking keeps the account it was posted to.
    let collective = collective_accounts(&mut tx, &info, &charts).await?;
    for ((chart, debtor), set) in &collective {
        if set.len() > 1 {
            warnungen.push(format!(
                "Kontenzuordnung „{}“ im Kontenrahmen {chart} wurde geändert: Buchungen auf {} gehen alle als Personenkonto hinaus",
                if *debtor { "Forderungen" } else { "Verbindlichkeiten" },
                set.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    for chart in &charts {
        let r = collective.get(&(chart.clone(), true));
        let p = collective.get(&(chart.clone(), false));
        if let (Some(r), Some(p)) = (r, p) {
            let both: Vec<String> = r.intersection(p).cloned().collect();
            if !both.is_empty() {
                fehler.push(format!("Konto {} ist im Kontenrahmen {chart} zugleich Forderungs- und Verbindlichkeitenkonto: Kontenzuordnung prüfen", both.join(", ")));
            }
        }
    }
    let side = |b: &Booking, konto: &str| -> Option<Side> {
        let is = |debtor: bool| collective.get(&(b.kontenrahmen.clone(), debtor)).is_some_and(|s| s.contains(konto));
        if is(true) {
            Some(Side::Debtor)
        } else if is(false) {
            Some(Side::Creditor)
        } else {
            None
        }
    };
    let mut wanted: BTreeSet<(i64, bool)> = BTreeSet::new(); // (address, debtor)
    for b in &bookings {
        for k in [&b.soll_konto, &b.haben_konto] {
            if let (Some(s), Some(a)) = (side(b, k), b.adr_id) {
                wanted.insert((a, s == Side::Debtor));
            }
        }
    }
    // pass 2: the numbers and addresses
    let mut addrs: HashMap<i64, Option<Addr>> = HashMap::new();
    let mut numbers: HashMap<(i64, bool), i64> = HashMap::new();
    let has_creditors = tx.schema.has_table("elager_kreditor");
    for (adr, debtor) in &wanted {
        if !addrs.contains_key(adr) {
            let a = address(&mut tx, *adr).await?;
            addrs.insert(*adr, a);
        }
        let name = addrs[adr].as_ref().map(|a| a.name.clone()).unwrap_or_else(|| format!("ID {adr}"));
        if addrs[adr].is_none() {
            fehler.push(format!("Adresse {adr} nicht gefunden: kein Personenkonto möglich"));
            continue;
        }
        if *debtor {
            let k = addrs[adr].as_ref().map(|a| a.kundnr.clone()).unwrap_or_default();
            match k.parse::<i64>() {
                _ if k.is_empty() => fehler.push(format!("Adresse „{name}“: Kundennummer (Debitor) fehlt – in der Adresse eintragen ({}–{})", deb.0, deb.1)),
                Ok(n) if (deb.0..=deb.1).contains(&n) && k.chars().all(|c| c.is_ascii_digit()) => {
                    numbers.insert((*adr, true), n);
                }
                _ => fehler.push(format!(
                    "Adresse „{name}“: Kundennummer „{k}“ ist als Debitorennummer nicht geeignet (Zahl von {} bis {} bei Sachkontenlänge {len})",
                    deb.0, deb.1
                )),
            }
        } else {
            let n = if has_creditors { tx.scalar("SELECT Kreditor_Nr FROM elager_kreditor WHERE Adr_ID = ?", &[Value::Int(*adr)]).await?.as_i64() } else { None };
            match n {
                None => fehler.push(format!("Adresse „{name}“: keine Kreditorennummer vergeben")),
                Some(n) if (cred.0..=cred.1).contains(&n) => {
                    numbers.insert((*adr, false), n);
                }
                Some(n) => fehler.push(format!(
                    "Adresse „{name}“: Kreditorennummer {n} passt nicht zur Sachkontenlänge {len} ({}–{}); Kreditorennummern von ElagER sind fünfstellig, also Sachkontenlänge 4",
                    cred.0, cred.1
                )),
            }
        }
    }
    // one number, one address
    let mut owner: BTreeMap<i64, i64> = BTreeMap::new();
    for ((adr, _), n) in &numbers {
        if let Some(other) = owner.insert(*n, *adr) {
            if other != *adr {
                let nm = |a: i64| addrs.get(&a).and_then(|x| x.as_ref()).map(|x| x.name.clone()).unwrap_or_default();
                fehler.push(format!("Personenkonto {n} gehört zu zwei Adressen („{}“ und „{}“): Kundennummer eindeutig machen", nm(other), nm(*adr)));
            }
        }
    }

    // the customer number is the debtor number (Nutzer, 15.12.2026), but at a
    // supplier `adr.KundNr` means "our number with the supplier" (S1 of the
    // review of #193): warn, and warn when it differs from the number the
    // invoices were issued with
    let has_supplier = tx.schema.has_col("adr", "Lieferant");
    let snap = tx.schema.has_col("elager_rechnung", "Kunde_Nr");
    let debtors: Vec<i64> = numbers.keys().filter(|(_, d)| *d).map(|(a, _)| *a).collect::<BTreeSet<_>>().into_iter().collect();
    for adr in debtors {
        let name = addrs.get(&adr).and_then(|a| a.as_ref()).map(|a| a.name.clone()).unwrap_or_default();
        let kundnr = addrs.get(&adr).and_then(|a| a.as_ref()).map(|a| a.kundnr.clone()).unwrap_or_default();
        let supplier = has_supplier && tx.scalar("SELECT Lieferant FROM adr WHERE ID = ?", &[Value::Int(adr)]).await?.as_i64().unwrap_or(0) != 0;
        let creditor = has_creditors && tx.scalar("SELECT Kreditor_Nr FROM elager_kreditor WHERE Adr_ID = ?", &[Value::Int(adr)]).await?.as_i64().is_some();
        if supplier || creditor {
            warnungen.push(format!(
                "Adresse „{name}“ ist Debitor {kundnr} und zugleich {}: bei Lieferanten ist die Kundennummer oft „unsere Kundennummer beim Lieferanten“ – Debitorennummer prüfen",
                if creditor { "Kreditor" } else { "Lieferant" }
            ));
        }
        if snap {
            let ids: BTreeSet<i64> = bookings.iter().filter(|b| b.adr_id == Some(adr)).filter_map(|b| b.rechnung_id).collect();
            let mut other: BTreeSet<String> = BTreeSet::new();
            for id in ids {
                if let Some(k) = tx.scalar("SELECT Kunde_Nr FROM elager_rechnung WHERE ID = ?", &[Value::Int(id)]).await?.to_text() {
                    let k = k.trim().to_string();
                    if !k.is_empty() && k != kundnr {
                        other.insert(k);
                    }
                }
            }
            if !other.is_empty() {
                warnungen.push(format!(
                    "Adresse „{name}“: Kundennummer {kundnr} weicht von der Kundennummer auf ihren Rechnungen ab ({}) – exportiert wird {kundnr}",
                    other.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
        }
    }

    // pass 3: the rows
    let mut rows = Vec::with_capacity(bookings.len());
    let mut bad_accounts: BTreeSet<String> = BTreeSet::new();
    let mut sum = Decimal::ZERO;
    let mut open: BTreeSet<String> = BTreeSet::new();
    let mut fest = 0;
    let mut beleg_changed: Vec<String> = Vec::new();
    for b in &bookings {
        let Some(datum) = b.belegdatum else { continue };
        if b.waehrung.trim() != "EUR" {
            fehler.push(format!("Buchung {}: Währung {} – exportiert wird nur EUR", b.buchungsnr, b.waehrung));
        }
        let mut account = |konto: &str| -> String {
            match side(b, konto) {
                Some(s) => match b.adr_id.and_then(|a| numbers.get(&(a, s == Side::Debtor))) {
                    Some(n) => n.to_string(),
                    None => {
                        if b.adr_id.is_none() {
                            fehler.push(format!("Buchung {}: Sammelkonto {konto} ohne Adresse – kein Personenkonto möglich", b.buchungsnr));
                        }
                        konto.to_string()
                    }
                },
                None => {
                    if !(konto.len() == len as usize && konto.chars().all(|c| c.is_ascii_digit())) {
                        bad_accounts.insert(konto.to_string());
                    }
                    konto.to_string()
                }
            }
        };
        let konto = account(&b.soll_konto);
        let gegenkonto = account(&b.haben_konto);
        let (belegfeld1, changed) = belegfeld(b.belegnr.as_deref().unwrap_or(&b.buchungsnr));
        if changed {
            beleg_changed.push(b.belegnr.clone().unwrap_or_default());
        }
        let is_fest = locked.as_deref().is_some_and(|l| b.periode.as_str() <= l);
        if is_fest {
            fest += 1;
        } else {
            open.insert(b.periode.clone());
        }
        sum += b.betrag;
        rows.push(Row { betrag: b.betrag, konto, gegenkonto, belegdatum: datum, belegfeld1, text: b.text.clone().unwrap_or_default(), festgeschrieben: is_fest });
    }
    if !bad_accounts.is_empty() {
        fehler.push(format!(
            "Sachkonten passen nicht zur Sachkontenlänge {len} (genau {len} Ziffern): {}",
            bad_accounts.iter().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if !beleg_changed.is_empty() {
        warnungen.push(format!(
            "Belegfeld 1: bei {} Buchungen Zeichen außer A–Z, 0–9 und $&%*+-/ durch „-“ ersetzt bzw. auf {BELEGFELD_MAX} Zeichen gekürzt ({}{})",
            beleg_changed.len(),
            beleg_changed.iter().take(5).cloned().collect::<Vec<_>>().join(", "),
            if beleg_changed.len() > 5 { ", …" } else { "" }
        ));
    }
    if bookings.is_empty() {
        warnungen.push("Keine Buchungen im Zeitraum".into());
    }
    let offene_monate: Vec<String> = open.into_iter().collect();
    if !offene_monate.is_empty() {
        warnungen.push(format!("Nicht festgeschriebene Monate: {} – diese Buchungen gehen mit Festschreibung 0 hinaus", offene_monate.join(", ")));
    }
    fehler.dedup();

    // the master data: every personal account of the rows
    let mut persons = Vec::new();
    let has_banks = tx.schema.has_table(super::sales_company::BANK);
    let default_country = "DE";
    for ((adr, _), n) in numbers.iter().collect::<BTreeMap<_, _>>() {
        let Some(Some(a)) = addrs.get(adr) else { continue };
        let mut p = Person {
            konto: *n,
            firma: a.firma.clone(),
            name: a.name.clone(),
            strasse: a.strasse.clone(),
            plz: a.plz.clone(),
            ort: a.ort.clone(),
            land: super::invoice::country_code(&a.land, default_country).unwrap_or_default(),
            ustidnr: a.ustidnr.clone(),
            ..Default::default()
        };
        if has_banks {
            let r = tx
                .query_one(
                    &format!("SELECT IBAN, BIC, Bank, Kontoinhaber FROM {} WHERE Adr_ID = ? AND Aktiv = 1 ORDER BY Standard DESC, COALESCE(Reihenfolge, 0), ID", super::sales_company::BANK),
                    &[Value::Int(*adr)],
                )
                .await?;
            if let Some(r) = r {
                let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).unwrap_or_default();
                p.iban = t("iban").replace(' ', "").to_uppercase();
                p.bic = t("bic");
                p.bank = t("bank");
                p.kontoinhaber = t("kontoinhaber");
            }
        }
        persons.push(p);
    }
    drop(tx);
    let debitoren = numbers.keys().filter(|(_, d)| *d).count();
    let kreditoren = numbers.len() - debitoren;
    let head = Head {
        settings,
        wj_beginn,
        von,
        bis,
        erzeugt: chrono::Local::now().naive_local(),
        benutzer: actor.user.clone(),
        kontenrahmen: kontenrahmen.clone(),
        festgeschrieben: !rows.is_empty() && fest == rows.len(),
    };
    let replaced = render_batch(&head, &rows).1 + render_master(&head, &persons).1;
    if replaced > 0 {
        warnungen.push(format!("{replaced} Zeichen gibt es in Windows-1252 nicht: im Export durch „?“ ersetzt"));
    }
    let summary = Summary {
        von,
        bis,
        wj_beginn,
        wj_ende: fiscal_year_end(wj_beginn),
        kontenrahmen,
        buchungen: rows.len(),
        summe_soll: decimal::fixed(sum, Scale::Money),
        summe_haben: decimal::fixed(sum, Scale::Money),
        festgeschrieben: fest,
        offene_monate,
        debitoren,
        kreditoren,
        exportierbar: fehler.is_empty(),
        fehler,
        warnungen,
        datei_buchungsstapel: batch_file_name(von, bis),
        datei_stammdaten: master_file_name(von, bis),
        hinweis: NOTE,
    };
    Ok(Prepared { summary, head, rows, persons })
}

/// The preview (also MCP): counts, sums, problems; no file, no person data.
pub async fn summary(db: &Db, actor: &Actor, von: Option<NaiveDate>, bis: Option<NaiveDate>) -> Result<Summary> {
    Ok(prepare(db, actor, von, bis).await?.summary)
}

/// A file of the export.
#[derive(Debug, Clone)]
pub struct File {
    pub name: String,
    pub bytes: Vec<u8>,
}

fn refuse(s: &Summary) -> Result<()> {
    if s.fehler.is_empty() {
        return Ok(());
    }
    Err(invalid(format!("DATEV-Export nicht möglich: {}", s.fehler.join("; "))))
}

/// The Buchungsstapel of `von`–`bis`; refused with every problem named.
pub async fn batch(db: &Db, actor: &Actor, von: Option<NaiveDate>, bis: Option<NaiveDate>) -> Result<File> {
    let p = prepare(db, actor, von, bis).await?;
    refuse(&p.summary)?;
    let (bytes, _) = render_batch(&p.head, &p.rows);
    Ok(File { name: p.summary.datei_buchungsstapel, bytes })
}

/// The master data of the personal accounts booked in `von`–`bis`.
pub async fn master_data(db: &Db, actor: &Actor, von: Option<NaiveDate>, bis: Option<NaiveDate>) -> Result<File> {
    let p = prepare(db, actor, von, bis).await?;
    refuse(&p.summary)?;
    let (bytes, _) = render_master(&p.head, &p.persons);
    Ok(File { name: p.summary.datei_stammdaten, bytes })
}

#[cfg(test)]
#[path = "datev_tests.rs"]
pub(crate) mod tests;
