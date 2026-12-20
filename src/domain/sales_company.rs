// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The own company (`elager_firma`, menu Einstellungen → Betrieb): master data
//! printed on invoices, versioned by `Gueltig_Ab` (one company per database).
//!
//! * The version valid on a date is the one with the latest `Gueltig_Ab` on or
//!   before it ([`valid_on`]); "current" is the one valid today.
//! * An invoice keeps the mandatory fields as a snapshot (`Firma_Name` …
//!   `Firma_UStIdNr`, `Kleinunternehmer`) plus `Firma_ID`, the version used.
//!   Contact data, chart of accounts and the logo are not snapshotted, so a version
//!   referenced by an issued invoice (status ≠ Entwurf) is never changed in
//!   place: a change then is a new version with its own `Gueltig_Ab`
//!   (e.g. the switch to Regelbesteuerung), the old one stays as it was.
//!   Unreferenced versions (also those used only by drafts) may be edited.
//! * Issuing (R1) reads the version with [`valid_on_tx`] and `lock = true`
//!   (share lock): an edit of that version, which locks it for update, waits
//!   for the issuing transaction and then sees the invoice.
//! * The logo is a picture in EleLa's table `foto` (`Tabelle` =
//!   `elager_firma`, PNG, JPG or SVG, at most [`LOGO_MAX`]); `Logo` holds
//!   `foto:<ID>`. A new version takes over the logo of the version it is
//!   copied from (the same picture row); a picture no version names any more
//!   is deleted.
//! * Amounts (`Stundensatz`, `Aufschlag`) are read and written exactly with
//!   `db::decimal`.
//! * Bank accounts (`elager_bankkonto`, 1:n, not versioned):
//!   [`invoice_bank_accounts`] gives those to print on an invoice.
//! * Period lock of the journal (`Festschreibung_Art`/`_Frist_Tage`): chosen
//!   once with [`set_period_lock`], then fixed by trigger.
//! * Chart of accounts: `Kontenrahmen` of the version names a chart of
//!   `elager_konto_zuordnung` (built-in: `data/kontenrahmen/*.csv`);
//!   [`revenue_account`] gives the account of a booking case on a date.

// lookups for issuing (R1), payments and the DATEV export (R4) come before their callers
#![allow(dead_code)]

use super::{conflict, invalid, not_found, today, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{crud, Backend, Db, Row, RowExt, Tx, Value};
use anyhow::Result;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::Value as J;

pub const TABLE: &str = "elager_firma";

/// Largest logo accepted (bytes).
pub const LOGO_MAX: usize = 2 * 1024 * 1024;

/// `foto.Tabelle` of the logos.
const LOGO_TABELLE: &str = "elager_firma";

/// Mandatory note on invoices of a small business.
pub const KLEINUNTERNEHMER_HINWEIS: &str = "Gemäß § 19 UStG wird keine Umsatzsteuer berechnet.";

/// Text fields: JSON key = lower-case column, German label for messages.
const TEXT_FIELDS: &[(&str, &str)] = &[
    ("name", "Name"),
    ("zusatz", "Zusatz"),
    ("strasse", "Straße"),
    ("plz", "PLZ"),
    ("ort", "Ort"),
    ("land", "Land"),
    ("telefon", "Telefon"),
    ("email", "E-Mail"),
    ("web", "Web"),
    ("steuernummer", "Steuernummer"),
    ("ustidnr", "USt-IdNr."),
    ("kontenrahmen", "Kontenrahmen"),
    ("einleitung", "Einleitung"),
    ("einleitung_gutschrift", "Einleitung Storno/Gutschrift"),
    ("mail_betreff_rechnung", "E-Mail-Betreff Rechnung"),
    ("mail_text_rechnung", "E-Mail-Text Rechnung"),
    ("mail_betreff_erinnerung", "E-Mail-Betreff Zahlungserinnerung"),
    ("mail_text_erinnerung", "E-Mail-Text Zahlungserinnerung"),
    ("mail_betreff_bestellung", "E-Mail-Betreff Bestellung"),
    ("mail_text_bestellung", "E-Mail-Text Bestellung"),
];

/// The e-mail templates (DDL v25; the purchase order ones v27): key, longest
/// text in characters.
pub const MAIL_FIELDS: &[(&str, usize)] = &[
    ("mail_betreff_rechnung", 255),
    ("mail_text_rechnung", 5000),
    ("mail_betreff_erinnerung", 255),
    ("mail_text_erinnerung", 5000),
    ("mail_betreff_bestellung", 255),
    ("mail_text_bestellung", 5000),
];

/// The purchase order templates (DDL v27).
const ORDER_MAIL_FIELDS: &[&str] = &["mail_betreff_bestellung", "mail_text_bestellung"];

/// Default introduction of an invoice when the version has none
/// (`Einleitung` empty).
pub const EINLEITUNG_STANDARD: &str = "Vielen Dank für Ihren Auftrag. Wir berechnen Ihnen folgende Leistungen:";

/// Longest introduction text (characters).
pub const EINLEITUNG_MAX: usize = 2000;

/// All keys [`save`] takes besides `id`.
pub const FIELDS: &[&str] = &[
    "gueltig_ab", "name", "zusatz", "strasse", "plz", "ort", "land", "telefon", "email", "web", "steuernummer", "ustidnr", "kontenrahmen", "kleinunternehmer", "zahlungsziel_tage", "stundensatz", "aufschlag",
    "einleitung", "einleitung_gutschrift", "mail_betreff_rechnung", "mail_text_rechnung", "mail_betreff_erinnerung", "mail_text_erinnerung",
    "mail_betreff_bestellung", "mail_text_bestellung",
];

fn ser_money<S: serde::Serializer>(d: &Option<Decimal>, s: S) -> Result<S::Ok, S::Error> {
    match d {
        Some(d) => s.serialize_str(&decimal::fixed(*d, Scale::Money).to_string()),
        None => s.serialize_none(),
    }
}

fn ser_pct<S: serde::Serializer>(d: &Option<Decimal>, s: S) -> Result<S::Ok, S::Error> {
    match d {
        Some(d) => s.serialize_str(&decimal::fixed(*d, Scale::Pct).to_string()),
        None => s.serialize_none(),
    }
}

/// One version of the company data. Amounts serialize as strings with their
/// scale (`"85.00"`), never as floats.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Company {
    /// None: not stored yet
    pub id: Option<i64>,
    pub gueltig_ab: Option<NaiveDate>,
    pub name: Option<String>,
    pub zusatz: Option<String>,
    pub strasse: Option<String>,
    pub plz: Option<String>,
    pub ort: Option<String>,
    /// ISO 3166-1 alpha-2
    pub land: Option<String>,
    pub telefon: Option<String>,
    pub email: Option<String>,
    pub web: Option<String>,
    pub steuernummer: Option<String>,
    pub ustidnr: Option<String>,
    /// chart of accounts: a `Kontenrahmen` value of `elager_konto_zuordnung`
    /// (`SKR03`, `SKR04` …)
    pub kontenrahmen: Option<String>,
    /// §19 UStG: never VAT on invoices
    pub kleinunternehmer: bool,
    pub zahlungsziel_tage: Option<i64>,
    #[serde(serialize_with = "ser_money")]
    pub stundensatz: Option<Decimal>,
    /// mark-up on the purchase price in percent
    #[serde(serialize_with = "ser_pct")]
    pub aufschlag: Option<Decimal>,
    /// picture of the logo (`foto.ID`, served by `/api/photos/{id}`)
    pub logo_id: Option<i64>,
    /// introduction sentence of invoices (None: [`EINLEITUNG_STANDARD`])
    pub einleitung: Option<String>,
    /// introduction of cancellations and credit notes (None: the code's default)
    pub einleitung_gutschrift: Option<String>,
    /// e-mail templates (v25; None: the defaults of `invoice_mail`)
    pub mail_betreff_rechnung: Option<String>,
    pub mail_text_rechnung: Option<String>,
    pub mail_betreff_erinnerung: Option<String>,
    pub mail_text_erinnerung: Option<String>,
    /// e-mail template of purchase orders (v27; None: the default of `purchase_order`)
    pub mail_betreff_bestellung: Option<String>,
    pub mail_text_bestellung: Option<String>,
}

impl Company {
    fn text_mut(&mut self, key: &str) -> Option<&mut Option<String>> {
        Some(match key {
            "name" => &mut self.name,
            "zusatz" => &mut self.zusatz,
            "strasse" => &mut self.strasse,
            "plz" => &mut self.plz,
            "ort" => &mut self.ort,
            "land" => &mut self.land,
            "telefon" => &mut self.telefon,
            "email" => &mut self.email,
            "web" => &mut self.web,
            "steuernummer" => &mut self.steuernummer,
            "ustidnr" => &mut self.ustidnr,
            "kontenrahmen" => &mut self.kontenrahmen,
            "einleitung" => &mut self.einleitung,
            "einleitung_gutschrift" => &mut self.einleitung_gutschrift,
            "mail_betreff_rechnung" => &mut self.mail_betreff_rechnung,
            "mail_text_rechnung" => &mut self.mail_text_rechnung,
            "mail_betreff_erinnerung" => &mut self.mail_betreff_erinnerung,
            "mail_text_erinnerung" => &mut self.mail_text_erinnerung,
            "mail_betreff_bestellung" => &mut self.mail_betreff_bestellung,
            "mail_text_bestellung" => &mut self.mail_text_bestellung,
            _ => return None,
        })
    }

    /// Text field `key` (see [`TEXT_FIELDS`]).
    pub fn text(&self, key: &str) -> Option<&str> {
        match key {
            "name" => self.name.as_deref(),
            "zusatz" => self.zusatz.as_deref(),
            "strasse" => self.strasse.as_deref(),
            "plz" => self.plz.as_deref(),
            "ort" => self.ort.as_deref(),
            "land" => self.land.as_deref(),
            "telefon" => self.telefon.as_deref(),
            "email" => self.email.as_deref(),
            "web" => self.web.as_deref(),
            "steuernummer" => self.steuernummer.as_deref(),
            "ustidnr" => self.ustidnr.as_deref(),
            "kontenrahmen" => self.kontenrahmen.as_deref(),
            "einleitung" => self.einleitung.as_deref(),
            "einleitung_gutschrift" => self.einleitung_gutschrift.as_deref(),
            "mail_betreff_rechnung" => self.mail_betreff_rechnung.as_deref(),
            "mail_text_rechnung" => self.mail_text_rechnung.as_deref(),
            "mail_betreff_erinnerung" => self.mail_betreff_erinnerung.as_deref(),
            "mail_text_erinnerung" => self.mail_text_erinnerung.as_deref(),
            "mail_betreff_bestellung" => self.mail_betreff_bestellung.as_deref(),
            "mail_text_bestellung" => self.mail_text_bestellung.as_deref(),
            _ => None,
        }
    }

    /// Introduction of an invoice: the version's text, else [`EINLEITUNG_STANDARD`].
    pub fn invoice_intro(&self) -> &str {
        self.einleitung.as_deref().unwrap_or(EINLEITUNG_STANDARD)
    }

    /// What an invoice needs but this version lacks (German labels, empty =
    /// ready): name, address and either the tax number or the VAT id.
    pub fn missing_for_invoice(&self) -> Vec<String> {
        let mut m = vec![];
        for (k, label) in [("name", "Name"), ("strasse", "Straße"), ("plz", "PLZ"), ("ort", "Ort"), ("land", "Land")] {
            if self.text(k).is_none() {
                m.push(label.to_string());
            }
        }
        if self.steuernummer.is_none() && self.ustidnr.is_none() {
            m.push("Steuernummer oder USt-IdNr.".to_string());
        }
        m
    }

    /// Refuses issuing an invoice with this version when a mandatory field
    /// (§14 Abs. 4 UStG) is missing.
    pub fn check_for_invoice(&self) -> Result<()> {
        let m = self.missing_for_invoice();
        match m.is_empty() {
            true => Ok(()),
            false => Err(invalid(format!("Firmendaten unvollständig für eine Rechnung, es fehlt: {} (Einstellungen → Betrieb)", m.join(", ")))),
        }
    }
}

/// A version with what the GUI shows about it.
#[derive(Debug, Clone, Serialize)]
pub struct CompanyView {
    #[serde(flatten)]
    pub company: Company,
    /// issued invoices (status ≠ Entwurf) that name this version
    pub rechnungen: i64,
    /// referenced by an issued invoice: changes need a new version
    pub gesperrt: bool,
    /// valid today
    pub aktuell: bool,
    /// missing for an invoice (empty = complete)
    pub fehlt: Vec<String>,
    pub aenddatum: Option<String>,
}

/// The tables exist (extension v24: company data with chart of accounts).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_col(TABLE, "kontenrahmen") && schema.has_col(TABLE, "festschreibung_art") && schema.has_table(ACCOUNTS)
}

async fn ensure(db: &Db) -> Result<()> {
    match available(&*db.schema().await) {
        true => Ok(()),
        false => Err(invalid("Firmendaten brauchen die ElagER-Erweiterung v24 (ElagER einmal mit beschreibbarer Datenbank starten oder elager db install)")),
    }
}

/// The e-mail templates are stored (DDL v25).
pub fn has_mail_templates(schema: &crate::db::Schema) -> bool {
    schema.has_col(TABLE, "mail_text_erinnerung")
}

/// The purchase order templates are stored (DDL v27).
pub fn has_order_mail_templates(schema: &crate::db::Schema) -> bool {
    schema.has_col(TABLE, "mail_text_bestellung")
}

/// The mail template keys the database can store.
fn stored_mail_fields(schema: &crate::db::Schema) -> Vec<&'static str> {
    MAIL_FIELDS
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| match ORDER_MAIL_FIELDS.contains(k) {
            true => has_order_mail_templates(schema),
            false => has_mail_templates(schema),
        })
        .collect()
}

fn select_sql(b: Backend, schema: &crate::db::Schema) -> String {
    format!(
        "SELECT ID, Gueltig_Ab, Name, Zusatz, Strasse, PLZ, Ort, Land, Telefon, Email, Web, Steuernummer, UStIdNr, \
         Kontenrahmen, Kleinunternehmer, Zahlungsziel_Tage, {}, {}, Logo, Einleitung, Einleitung_Gutschrift{}{}, AendDatum FROM {TABLE}",
        decimal::select(b, "Stundensatz", "stundensatz"),
        decimal::select(b, "Aufschlag", "aufschlag"),
        if has_mail_templates(schema) { ", Mail_Betreff_Rechnung, Mail_Text_Rechnung, Mail_Betreff_Erinnerung, Mail_Text_Erinnerung" } else { "" },
        if has_order_mail_templates(schema) { ", Mail_Betreff_Bestellung, Mail_Text_Bestellung" } else { "" },
    )
}

/// `foto:<ID>` → ID.
fn logo_ref(s: Option<String>) -> Option<i64> {
    s?.trim().strip_prefix("foto:")?.parse().ok()
}

fn logo_value(id: Option<i64>) -> Value {
    id.map(|i| Value::Text(format!("foto:{i}"))).unwrap_or(Value::Null)
}

fn from_row(r: &Row) -> Result<Company> {
    let text = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(Company {
        id: r.int("id"),
        gueltig_ab: r.text("gueltig_ab").and_then(|s| crate::db::value::parse_date(&s)),
        name: text("name"),
        zusatz: text("zusatz"),
        strasse: text("strasse"),
        plz: text("plz"),
        ort: text("ort"),
        land: text("land"),
        telefon: text("telefon"),
        email: text("email"),
        web: text("web"),
        steuernummer: text("steuernummer"),
        ustidnr: text("ustidnr"),
        kontenrahmen: text("kontenrahmen"),
        kleinunternehmer: r.int("kleinunternehmer").unwrap_or(0) != 0,
        zahlungsziel_tage: r.int("zahlungsziel_tage"),
        stundensatz: decimal::get(r, "stundensatz")?,
        aufschlag: decimal::get(r, "aufschlag")?,
        logo_id: logo_ref(r.text("logo")),
        einleitung: text("einleitung"),
        einleitung_gutschrift: text("einleitung_gutschrift"),
        mail_betreff_rechnung: text("mail_betreff_rechnung"),
        mail_text_rechnung: text("mail_text_rechnung"),
        mail_betreff_erinnerung: text("mail_betreff_erinnerung"),
        mail_text_erinnerung: text("mail_text_erinnerung"),
        mail_betreff_bestellung: text("mail_betreff_bestellung"),
        mail_text_bestellung: text("mail_text_bestellung"),
    })
}

/// Issued invoices (status ≠ Entwurf) naming version `id`.
async fn issued_count(tx: &mut Tx, id: i64) -> Result<i64> {
    Ok(tx
        .scalar("SELECT COUNT(*) FROM elager_rechnung WHERE Firma_ID = ? AND Status <> 'Entwurf'", &[Value::Int(id)])
        .await?
        .as_i64()
        .unwrap_or(0))
}

/// The version valid on `date` inside a transaction. `lock`: share-lock the
/// row until the transaction ends (issuing an invoice: an edit of the
/// version waits, see the module documentation).
pub async fn valid_on_tx(tx: &mut Tx, date: NaiveDate, lock: bool) -> Result<Option<Company>> {
    let id = tx
        .scalar(&format!("SELECT ID FROM {TABLE} WHERE Gueltig_Ab <= ? ORDER BY Gueltig_Ab DESC LIMIT 1"), &[Value::Date(date)])
        .await?
        .as_i64();
    let Some(id) = id else { return Ok(None) };
    let share = match (lock, tx.backend) {
        (false, _) | (_, Backend::Sqlite) => "",
        (true, Backend::Postgres) => " FOR SHARE",
        (true, Backend::MySql) => " LOCK IN SHARE MODE",
    };
    let sql = format!("{} WHERE ID = ?{share}", select_sql(tx.backend, &tx.schema));
    match tx.query_one(&sql, &[Value::Int(id)]).await? {
        Some(r) => Ok(Some(from_row(&r)?)),
        None => Ok(None),
    }
}

/// The version valid on `date` (None: no company data for that date).
pub async fn valid_on(db: &Db, date: NaiveDate) -> Result<Option<Company>> {
    ensure(db).await?;
    // without a transaction: SQLite's BEGIN IMMEDIATE would take the write lock
    let id = db
        .scalar(&format!("SELECT ID FROM {TABLE} WHERE Gueltig_Ab <= ? ORDER BY Gueltig_Ab DESC LIMIT 1"), &[Value::Date(date)])
        .await?
        .as_i64();
    let Some(id) = id else { return Ok(None) };
    let sql = format!("{} WHERE ID = ?", select_sql(db.backend, &*db.schema().await));
    match db.query_one(&sql, &[Value::Int(id)]).await? {
        Some(r) => Ok(Some(from_row(&r)?)),
        None => Ok(None),
    }
}

/// The version valid today.
pub async fn current(db: &Db) -> Result<Option<Company>> {
    valid_on(db, today()).await
}

async fn views(db: &Db, cond: &str, params: &[Value]) -> Result<Vec<CompanyView>> {
    let sql = format!("{}{cond} ORDER BY Gueltig_Ab DESC", select_sql(db.backend, &*db.schema().await));
    let rows = db.query(&sql, params).await?;
    let counts = db
        .query("SELECT Firma_ID AS id, COUNT(*) AS n FROM elager_rechnung WHERE Status <> 'Entwurf' AND Firma_ID IS NOT NULL GROUP BY Firma_ID", &[])
        .await?;
    let current = db
        .scalar(&format!("SELECT ID FROM {TABLE} WHERE Gueltig_Ab <= ? ORDER BY Gueltig_Ab DESC LIMIT 1"), &[Value::Date(today())])
        .await?
        .as_i64();
    rows.iter()
        .map(|r| {
            let company = from_row(r)?;
            let n = counts.iter().find(|c| c.int("id") == company.id).and_then(|c| c.int("n")).unwrap_or(0);
            Ok(CompanyView {
                rechnungen: n,
                gesperrt: n > 0,
                aktuell: company.id.is_some() && company.id == current,
                fehlt: company.missing_for_invoice(),
                aenddatum: r.text("aenddatum"),
                company,
            })
        })
        .collect()
}

/// All versions, newest start first.
pub async fn versions(db: &Db) -> Result<Vec<CompanyView>> {
    ensure(db).await?;
    views(db, "", &[]).await
}

/// One version by id.
pub async fn get(db: &Db, id: i64) -> Result<CompanyView> {
    ensure(db).await?;
    views(db, " WHERE ID = ?", &[Value::Int(id)])
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| not_found(format!("Firmendaten #{id} nicht gefunden")))
}

/// The version valid on `date` with its view data.
pub async fn view_on(db: &Db, date: NaiveDate) -> Result<Option<CompanyView>> {
    match valid_on(db, date).await?.and_then(|c| c.id) {
        Some(id) => Ok(Some(get(db, id).await?)),
        None => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// IBAN check (ISO 13616), see [`super::validate::iban`].
pub fn normalize_iban(s: &str) -> Result<String> {
    super::validate::iban(s)
}

/// BIC check (ISO 9362), see [`super::validate::bic`].
pub fn normalize_bic(s: &str) -> Result<String> {
    super::validate::bic(s)
}

/// VAT id with check digits, see [`super::validate::vat_id`] (a warning for
/// countries checked by format only is dropped here; [`save`] reports it).
pub fn normalize_vat_id(s: &str) -> Result<String> {
    super::validate::vat_id_value(s)
}

/// Checks a German tax number (Steuernummer) loosely: digits with `/`,
/// spaces or `-`, 10 to 13 digits (local form `12/345/67890` or the
/// 13-digit ELSTER form). Kept as typed.
pub fn check_tax_number(s: &str) -> Result<String> {
    let t = s.trim();
    let digits = t.chars().filter(|c| c.is_ascii_digit()).count();
    let ok = t.chars().all(|c| c.is_ascii_digit() || matches!(c, '/' | ' ' | '-')) && (10..=13).contains(&digits);
    match ok {
        true => Ok(t.to_string()),
        false => Err(invalid(format!("Steuernummer {s}: 10 bis 13 Ziffern erwartet, getrennt mit / (z. B. 12/345/67890)"))),
    }
}

/// Normalizes and checks all fields of `c`; Err names every problem.
pub fn validate(c: &mut Company) -> Result<()> {
    let mut errs: Vec<String> = vec![];
    let mut put = |r: Result<String>, slot: &mut Option<String>| match r {
        Ok(v) => *slot = Some(v),
        Err(e) => errs.push(e.to_string()),
    };
    if let Some(s) = c.ustidnr.clone() {
        put(normalize_vat_id(&s), &mut c.ustidnr);
    }
    if let Some(s) = c.steuernummer.clone() {
        put(check_tax_number(&s), &mut c.steuernummer);
    }
    if c.name.is_none() {
        errs.push("Name fehlt".into());
    }
    if c.gueltig_ab.is_none() {
        errs.push("Gültig ab fehlt".into());
    }
    let land = c.land.clone().unwrap_or_else(|| "DE".into()).to_uppercase();
    if land.len() != 2 || !land.chars().all(|ch| ch.is_ascii_uppercase()) {
        errs.push(format!("Land {land}: Ländercode aus zwei Buchstaben erwartet (DE, AT …)"));
    }
    if land == "DE" {
        if let Some(p) = &c.plz {
            if p.len() != 5 || !p.chars().all(|ch| ch.is_ascii_digit()) {
                errs.push(format!("PLZ {p}: in Deutschland 5 Ziffern"));
            }
        }
    }
    c.land = Some(land);
    let kr = c.kontenrahmen.clone().unwrap_or_else(|| DEFAULT_CHART.into());
    match check_chart(&kr) {
        Ok(k) => c.kontenrahmen = Some(k),
        Err(e) => errs.push(e.to_string()),
    }
    if let Some(e) = &c.email {
        let ok = e.split_once('@').is_some_and(|(a, d)| !a.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.')) && !e.contains(char::is_whitespace);
        if !ok {
            errs.push(format!("E-Mail {e}: keine gültige Adresse"));
        }
    }
    if let Some(t) = c.zahlungsziel_tage {
        if !(0..=365).contains(&t) {
            errs.push(format!("Zahlungsziel {t} Tage: 0 bis 365 erwartet"));
        }
    }
    if let Some(d) = c.stundensatz {
        match Scale::Money.check(d, "Stundensatz") {
            Ok(_) if d.is_sign_negative() && !d.is_zero() => errs.push("Stundensatz darf nicht negativ sein".into()),
            Ok(r) => c.stundensatz = Some(r),
            Err(e) => errs.push(e.to_string()),
        }
    }
    for (v, label) in [(&c.einleitung, "Einleitung"), (&c.einleitung_gutschrift, "Einleitung Storno/Gutschrift")] {
        if v.as_ref().is_some_and(|t| t.chars().count() > EINLEITUNG_MAX) {
            errs.push(format!("{label}: höchstens {EINLEITUNG_MAX} Zeichen"));
        }
    }
    for (k, max) in MAIL_FIELDS {
        let label = TEXT_FIELDS.iter().find(|f| f.0 == *k).map(|f| f.1).unwrap_or(k);
        let v = c.text(k).unwrap_or("");
        if v.chars().count() > *max {
            errs.push(format!("{label}: höchstens {max} Zeichen"));
        }
        if k.contains("betreff") && v.contains(['\r', '\n']) {
            errs.push(format!("{label}: keine Zeilenumbrüche"));
        }
    }
    if let Some(d) = c.aufschlag {
        match Scale::Pct.check(d, "Aufschlag") {
            Ok(_) if d.is_sign_negative() && !d.is_zero() => errs.push("Aufschlag darf nicht negativ sein".into()),
            Ok(r) => c.aufschlag = Some(r),
            Err(e) => errs.push(e.to_string()),
        }
    }
    match errs.is_empty() {
        true => Ok(()),
        false => Err(invalid(format!("Firmendaten ungültig: {}", errs.join("; ")))),
    }
}

/// Applies the keys of `input` (JSON object, keys as [`FIELDS`]; null or ""
/// clears a field) to `c`. Unknown keys are refused.
pub fn apply(c: &mut Company, input: &J) -> Result<()> {
    let obj = input.as_object().ok_or_else(|| invalid("JSON-Objekt erwartet"))?;
    for (k, v) in obj {
        let key = k.to_lowercase();
        match key.as_str() {
            "id" | "neu" => {}
            "gueltig_ab" => {
                c.gueltig_ab = match v {
                    J::String(s) if !s.trim().is_empty() => {
                        Some(crate::db::value::parse_date(s.trim()).ok_or_else(|| invalid(format!("Gültig ab: „{s}“ ist kein Datum (JJJJ-MM-TT)")))?)
                    }
                    J::Null | J::String(_) => None,
                    _ => return Err(invalid("Gültig ab: Datum als Text (JJJJ-MM-TT) erwartet")),
                }
            }
            "kleinunternehmer" => {
                c.kleinunternehmer = match v {
                    J::Bool(b) => *b,
                    J::Number(n) => n.as_i64().unwrap_or(0) != 0,
                    J::Null => false,
                    _ => return Err(invalid("Kleinunternehmer: true oder false erwartet")),
                }
            }
            "zahlungsziel_tage" => {
                c.zahlungsziel_tage = match v {
                    J::Null => None,
                    J::Number(n) => Some(n.as_i64().ok_or_else(|| invalid("Zahlungsziel: ganze Zahl von Tagen erwartet"))?),
                    J::String(s) if s.trim().is_empty() => None,
                    J::String(s) => Some(s.trim().parse().map_err(|_| invalid(format!("Zahlungsziel: „{s}“ ist keine ganze Zahl")))?),
                    _ => return Err(invalid("Zahlungsziel: ganze Zahl von Tagen erwartet")),
                }
            }
            "festschreibung_art" | "festschreibung_frist_tage" | "festschreibung" => {
                return Err(invalid(format!("{k}: die Festschreibung wird einmalig eigens gewählt (Einstellungen → Betrieb, POST /api/company/period-lock)")))
            }
            "bank" | "kontoinhaber" | "iban" | "bic" => {
                return Err(invalid(format!("{k}: Bankkonten stehen in einer eigenen Liste (Einstellungen → Betrieb → Bankkonten, MCP set_bank_account)")))
            }
            "stundensatz" => c.stundensatz = decimal::from_json(v, "Stundensatz")?,
            "aufschlag" => c.aufschlag = decimal::from_json(v, "Aufschlag")?,
            _ => {
                let Some(slot) = c.text_mut(&key) else {
                    return Err(invalid(format!("Unbekanntes Feld {k} (erlaubt: {})", FIELDS.join(", "))));
                };
                *slot = match v {
                    J::Null => None,
                    J::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
                    J::Number(n) => Some(n.to_string()),
                    _ => return Err(invalid(format!("{k}: Text erwartet"))),
                };
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/// Result of [`save`].
#[derive(Debug, Serialize)]
pub struct Saved {
    pub id: i64,
    /// a new version was created (else one was changed in place)
    pub neu: bool,
    pub firma: CompanyView,
    /// format-only checks (VAT id of a country without implemented check digits)
    pub warnungen: Vec<String>,
}

fn data_of(c: &Company) -> crud::Data {
    let mut d = crud::Data::new();
    d.insert("gueltig_ab".into(), c.gueltig_ab.map(Value::Date).unwrap_or(Value::Null));
    for (k, _) in TEXT_FIELDS {
        d.insert((*k).into(), c.text(k).map(|s| Value::Text(s.into())).unwrap_or(Value::Null));
    }
    d.insert("kleinunternehmer".into(), Value::Int(c.kleinunternehmer as i64));
    d.insert("zahlungsziel_tage".into(), c.zahlungsziel_tage.map(Value::Int).unwrap_or(Value::Null));
    d.insert("stundensatz".into(), decimal::crud_value(c.stundensatz, Scale::Money));
    d.insert("aufschlag".into(), decimal::crud_value(c.aufschlag, Scale::Pct));
    d.insert("logo".into(), logo_value(c.logo_id));
    d
}

fn locked_msg(c: &Company, n: i64) -> anyhow::Error {
    let ab = c.gueltig_ab.map(|d| d.format("%d.%m.%Y").to_string()).unwrap_or_default();
    conflict(format!(
        "Die Firmendaten gültig ab {ab} stehen auf {n} ausgestellten Rechnung(en) und bleiben unverändert (nur die E-Mail-Vorlagen sind änderbar). \
         Änderungen als neue Version mit eigenem „Gültig ab“ speichern (z. B. ab heute)."
    ))
}

fn is_unique_violation(e: &anyhow::Error) -> bool {
    e.chain().any(|c| match c.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::Database(d)) => d.kind() == sqlx::error::ErrorKind::UniqueViolation,
        _ => false,
    })
}

/// Saves company data from `input` (JSON object with the keys of [`FIELDS`];
/// omitted keys keep their value, null or "" clears):
///
/// * `id` given: that version is changed in place (`gueltig_ab` moves its
///   start). Refused while an issued invoice names it.
/// * no `id`, `gueltig_ab` given: a version starting on exactly that date is
///   changed in place (same rule); otherwise a new version starts then, its
///   omitted fields copied from the version valid on that date (logo too).
/// * neither: the version valid today is changed in place; without one a new
///   version starts today.
/// * `neu: true` (with `gueltig_ab`, without `id`): only a new version; a
///   version already starting that day is a conflict, never edited silently.
pub async fn save(db: &Db, actor: &Actor, input: &J) -> Result<Saved> {
    ensure(db).await?;
    if !input.is_object() {
        return Err(invalid("JSON-Objekt erwartet"));
    }
    let id = match input.get("id") {
        None | Some(J::Null) => None,
        Some(v) => Some(v.as_i64().ok_or_else(|| invalid("id: ganze Zahl erwartet"))?),
    };
    let date = match input.get("gueltig_ab") {
        Some(J::String(s)) if !s.trim().is_empty() => {
            Some(crate::db::value::parse_date(s.trim()).ok_or_else(|| invalid(format!("Gültig ab: „{s}“ ist kein Datum (JJJJ-MM-TT)")))?)
        }
        Some(J::String(_)) | Some(J::Null) if id.is_some() => return Err(invalid("Gültig ab darf nicht leer sein")),
        _ => None,
    };
    // "neu": a new version must start on gueltig_ab, never edit one in place
    let neu_only = match input.get("neu") {
        None | Some(J::Null) => false,
        Some(J::Bool(b)) => *b,
        Some(_) => return Err(invalid("neu: true oder false erwartet")),
    };
    if neu_only && (id.is_some() || date.is_none()) {
        return Err(invalid("neu: nur mit „Gültig ab“ und ohne id"));
    }
    let mut tx = db.begin(&actor.user).await?;
    if neu_only {
        let d = date.unwrap_or_else(today);
        if let Some(other) = tx.scalar(&format!("SELECT ID FROM {TABLE} WHERE Gueltig_Ab = ?"), &[Value::Date(d)]).await?.as_i64() {
            return Err(conflict(format!(
                "Es gibt schon eine Version gültig ab {} (#{other}); diese bearbeiten oder ein anderes Datum wählen",
                d.format("%d.%m.%Y")
            )));
        }
    }
    // the version to change in place, if any
    let target = match (id, date) {
        (Some(id), _) => Some(id),
        (None, Some(d)) => tx.scalar(&format!("SELECT ID FROM {TABLE} WHERE Gueltig_Ab = ?"), &[Value::Date(d)]).await?.as_i64(),
        (None, None) => valid_on_tx(&mut tx, today(), false).await?.and_then(|c| c.id),
    };
    // locked: issued invoices name the version (only the mail templates may change)
    let (mut c, neu, locked) = match target {
        Some(tid) => {
            let row = crud::lock_row(&mut tx, TABLE, tid).await?.ok_or_else(|| not_found(format!("Firmendaten #{tid} nicht gefunden")))?;
            // the decimals exactly, under the lock just taken
            let r = tx.query_one(&format!("{} WHERE ID = ?", select_sql(tx.backend, &tx.schema)), &[Value::Int(tid)]).await?.unwrap_or(row);
            let c = from_row(&r)?;
            let n = issued_count(&mut tx, tid).await?;
            (c, false, n)
        }
        None => {
            let from = date.unwrap_or_else(today);
            let mut c = valid_on_tx(&mut tx, from, false).await?.unwrap_or_default();
            c.id = None;
            c.gueltig_ab = Some(from);
            (c, true, 0)
        }
    };
    let before = c.clone();
    apply(&mut c, input)?;
    validate(&mut c)?;
    if locked > 0 {
        // the mail templates are not printed on the invoice (not GoBD-relevant):
        // they may change on a locked version, everything else may not
        let mut old = before;
        let _ = validate(&mut old);
        let strip = |mut d: crud::Data| {
            for (k, _) in MAIL_FIELDS {
                d.shift_remove(*k);
            }
            d
        };
        if !has_mail_templates(&tx.schema) || strip(data_of(&old)) != strip(data_of(&c)) {
            return Err(locked_msg(&c, locked));
        }
        let all = data_of(&c);
        let stored = stored_mail_fields(&tx.schema);
        if MAIL_FIELDS.iter().any(|(k, _)| !stored.contains(k) && c.text(k).is_some()) {
            return Err(invalid("Die Bestell-Mailvorlage braucht die ElagER-Erweiterung v27 (ElagER einmal mit beschreibbarer Datenbank starten)"));
        }
        let d: crud::Data = stored.iter().filter_map(|k| all.get(*k).map(|v| ((*k).to_string(), v.clone()))).collect();
        if let Some((col, max)) = d.iter().find_map(|(k, v)| super::misc::too_long(&tx.schema, TABLE, k, v)) {
            return Err(invalid(format!("Feld {col}: höchstens {max} Zeichen")));
        }
        let id = c.id.ok_or_else(|| not_found("Firmendaten ohne ID"))?;
        crud::update(&mut tx, TABLE, id, &d).await?;
        tx.commit().await?;
        return Ok(Saved { id, neu: false, firma: get(db, id).await?, warnungen: Vec::new() });
    }
    let kr = c.kontenrahmen.clone().unwrap_or_default();
    let known = charts_tx(&mut tx).await?;
    if !known.is_empty() && !known.contains(&kr) {
        return Err(invalid(format!("Kontenrahmen {kr} hat keine Konten (vorhanden: {}); erst Konten dafür anlegen", known.join(", "))));
    }
    let mut d = data_of(&c);
    let stored = stored_mail_fields(&tx.schema);
    for (k, _) in MAIL_FIELDS.iter().filter(|(k, _)| !stored.contains(k)) {
        if c.text(k).is_some() {
            return Err(invalid(match ORDER_MAIL_FIELDS.contains(k) {
                true => "Die Bestell-Mailvorlage braucht die ElagER-Erweiterung v27 (ElagER einmal mit beschreibbarer Datenbank starten)",
                false => "E-Mail-Vorlagen brauchen die ElagER-Erweiterung v25 (ElagER einmal mit beschreibbarer Datenbank starten)",
            }));
        }
        d.shift_remove(*k);
    }
    if let Some((col, max)) = d.iter().find_map(|(k, v)| super::misc::too_long(&tx.schema, TABLE, k, v)) {
        return Err(invalid(format!("Feld {col}: höchstens {max} Zeichen")));
    }
    // another version starting on that date
    let clash = tx
        .scalar(&format!("SELECT ID FROM {TABLE} WHERE Gueltig_Ab = ? AND ID <> ?"), &[c.gueltig_ab.map(Value::Date).unwrap_or(Value::Null), Value::Int(c.id.unwrap_or(0))])
        .await?
        .as_i64();
    if let Some(other) = clash {
        return Err(conflict(format!(
            "Es gibt schon Firmendaten gültig ab {} (#{other}); jedes „Gültig ab“ nur einmal",
            c.gueltig_ab.map(|d| d.format("%d.%m.%Y").to_string()).unwrap_or_default()
        )));
    }
    if c.id.is_none() {
        // a new version carries the period lock chosen once (trigger: same
        // value); under the lock of all versions, see set_period_lock
        lock_versions(&mut tx).await?;
        if let Some(pl) = period_lock_tx(&mut tx).await? {
            d.insert("festschreibung_art".into(), Value::Text(pl.art));
            d.insert("festschreibung_frist_tage".into(), pl.frist_tage.map(Value::Int).unwrap_or(Value::Null));
        }
    }
    let written = match c.id {
        Some(id) => crud::update(&mut tx, TABLE, id, &d).await.map(|_| id),
        None => crud::insert(&mut tx, TABLE, &d).await,
    };
    let id = match written {
        Ok(id) => id,
        Err(e) if is_unique_violation(&e) => return Err(conflict("Es gibt schon Firmendaten mit diesem „Gültig ab“")),
        Err(e) => return Err(e),
    };
    tx.commit().await?;
    let warnungen = c.ustidnr.as_deref().and_then(|v| super::validate::vat_id(v).ok()?.warnung).into_iter().collect();
    Ok(Saved { id, neu, firma: get(db, id).await?, warnungen })
}

/// Deletes version `id`; refused while any invoice (drafts too) names it.
pub async fn delete(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    let row = crud::lock_row(&mut tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Firmendaten #{id} nicht gefunden")))?;
    let n = tx.scalar("SELECT COUNT(*) FROM elager_rechnung WHERE Firma_ID = ?", &[Value::Int(id)]).await?.as_i64().unwrap_or(0);
    if n > 0 {
        return Err(conflict(format!("Diese Firmendaten stehen auf {n} Rechnung(en) (auch Entwürfe) und lassen sich nicht löschen")));
    }
    crud::delete(&mut tx, TABLE, id).await?;
    drop_unused_logo(&mut tx, logo_ref(row.text("logo"))).await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Logo
// ---------------------------------------------------------------------------

/// `BildTyp` of a logo from its content: PNG, JPG or SVG (an SVG with
/// scripts, event handlers or external references is refused: the picture is
/// served by ElagER itself).
pub fn logo_type(b: &[u8]) -> Result<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok("PNG");
    }
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Ok("JPG");
    }
    let s = std::str::from_utf8(b).map_err(|_| invalid("Logo: nur PNG, JPG oder SVG"))?;
    let lower = s.trim_start_matches('\u{feff}').to_ascii_lowercase();
    let head = lower.trim_start();
    if !(head.starts_with("<svg") || head.starts_with("<?xml") || head.starts_with("<!--")) || !lower.contains("<svg") {
        return Err(invalid("Logo: nur PNG, JPG oder SVG"));
    }
    let compact: String = lower.chars().filter(|c| !c.is_whitespace()).collect();
    let forbidden = ["<script", "javascript:", "<foreignobject", "<!entity", "<iframe", "<embed", "<object", "href=\"http", "href='http", "href=\"//", "href='//", "url(http", "url(//", "@import"];
    let handler = lower
        .match_indices(" on")
        .chain(lower.match_indices("\non"))
        .chain(lower.match_indices("\ton"))
        .any(|(i, m)| {
            let rest = &lower[i + m.len()..];
            let name: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
            !name.is_empty() && rest[name.len()..].trim_start().starts_with('=')
        });
    if handler || forbidden.iter().any(|f| compact.contains(f)) {
        return Err(invalid("Logo: SVG mit Skripten, Ereignis-Attributen oder externen Verweisen wird nicht angenommen"));
    }
    Ok("SVG")
}

/// Deletes logo picture `foto` when no version names it any more.
async fn drop_unused_logo(tx: &mut Tx, foto: Option<i64>) -> Result<()> {
    let Some(f) = foto else { return Ok(()) };
    let used = tx.scalar(&format!("SELECT COUNT(*) FROM {TABLE} WHERE Logo = ?"), &[Value::Text(format!("foto:{f}"))]).await?.as_i64().unwrap_or(0);
    if used == 0 {
        // only a logo picture, never another picture a hand-edited Logo might name
        tx.execute("DELETE FROM foto WHERE ID = ? AND Tabelle = ?", &[Value::Int(f), Value::Text(LOGO_TABELLE.into())]).await?;
    }
    Ok(())
}

/// Sets (`Some(bytes)`) or removes (`None`) the logo of version `id`, under
/// the rule of [`save`] (not while an issued invoice names the version).
/// Returns the picture id.
pub async fn set_logo(db: &Db, actor: &Actor, id: i64, logo: Option<(Vec<u8>, Option<String>)>) -> Result<Option<i64>> {
    ensure(db).await?;
    let typ = match &logo {
        Some((b, _)) if b.is_empty() => return Err(invalid("Das Logo ist leer")),
        Some((b, _)) if b.len() > LOGO_MAX => {
            return Err(invalid(format!("Logo ist zu groß ({} KiB, höchstens {} MiB)", b.len() / 1024, LOGO_MAX >> 20)))
        }
        Some((b, _)) => Some(logo_type(b)?),
        None => None,
    };
    let mut tx = db.begin(&actor.user).await?;
    let row = crud::lock_row(&mut tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Firmendaten #{id} nicht gefunden")))?;
    let n = issued_count(&mut tx, id).await?;
    if n > 0 {
        let r = tx.query_one(&format!("{} WHERE ID = ?", select_sql(tx.backend, &tx.schema)), &[Value::Int(id)]).await?.unwrap_or(row.clone());
        return Err(locked_msg(&from_row(&r)?, n));
    }
    let old = logo_ref(row.text("logo"));
    let new = match (logo, typ) {
        (Some((bytes, file)), Some(typ)) => {
            let mut d = crate::data! {"tabelle" => LOGO_TABELLE, "bildtyp" => typ, "bezeichnung" => "Firmenlogo", "bild" => Value::Blob(bytes)};
            if let Some(f) = file.map(|f| f.trim().chars().take(255).collect::<String>()).filter(|f| !f.is_empty()) {
                d.insert("bilddatei".into(), Value::Text(f));
            }
            Some(crud::insert_owned(&mut tx, "foto", d).await?)
        }
        _ => None,
    };
    crud::update(&mut tx, TABLE, id, &crate::data! {"logo" => logo_value(new)}).await?;
    if old != new {
        drop_unused_logo(&mut tx, old).await?;
    }
    tx.commit().await?;
    Ok(new)
}

/// The logo of version `id` (bytes, MIME type).
pub async fn logo(db: &Db, id: i64) -> Result<Option<(Vec<u8>, String)>> {
    let row = crud::get(db, TABLE, id).await?.ok_or_else(|| not_found(format!("Firmendaten #{id} nicht gefunden")))?;
    match logo_ref(row.text("logo")) {
        Some(f) => super::misc::photo(db, f).await,
        None => Ok(None),
    }
}

/// Error for a missing company (R1: issuing without company data).
pub fn none_on(date: NaiveDate) -> anyhow::Error {
    invalid(format!("Keine Firmendaten gültig am {} (Einstellungen → Betrieb)", date.format("%d.%m.%Y")))
}

// ---------------------------------------------------------------------------
// Period lock of the journal (Festschreibung, v24)
// ---------------------------------------------------------------------------

/// How booked periods of the journal (later PR) get locked. Chosen exactly
/// once for the company: while unset it may be set, afterwards a trigger on
/// `elager_firma` refuses any change on all databases. Stored in every version
/// of `elager_firma` (a new version carries it over, see [`save`]); it is not
/// printed on invoices, so setting it is no change of a locked version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PeriodLock {
    /// `manuell` or `automatisch`
    pub art: String,
    /// automatic: days after which a period is locked
    pub frist_tage: Option<i64>,
}

pub const PERIOD_LOCK_KINDS: &[&str] = &["manuell", "automatisch"];

/// Checks a period-lock choice (same rule as the trigger).
pub fn check_period_lock(art: &str, frist_tage: Option<i64>) -> Result<PeriodLock> {
    let art = art.trim().to_lowercase();
    match (art.as_str(), frist_tage) {
        ("manuell", None) => Ok(PeriodLock { art, frist_tage: None }),
        ("manuell", Some(_)) => Err(invalid("Festschreibung manuell: keine Frist angeben")),
        ("automatisch", Some(d)) if (1..=3650).contains(&d) => Ok(PeriodLock { art, frist_tage: Some(d) }),
        ("automatisch", _) => Err(invalid("Festschreibung automatisch: Frist von 1 bis 3650 Tagen angeben")),
        _ => Err(invalid(format!("Festschreibung: „{art}“ unbekannt (manuell oder automatisch)"))),
    }
}

/// All versions locked for update (one statement, ordered by ID): choosing
/// the period lock and starting a new version wait for each other.
async fn lock_versions(tx: &mut Tx) -> Result<Vec<i64>> {
    let lock = tx.for_update();
    Ok(tx.query(&format!("SELECT ID FROM {TABLE} ORDER BY ID{lock}"), &[]).await?.iter().filter_map(|r| r.int("id")).collect())
}

/// All company versions, locked (serializes period locks and the mode choice).
pub(crate) async fn lock_versions_pub(tx: &mut Tx) -> Result<Vec<i64>> {
    lock_versions(tx).await
}

/// The chosen period lock inside a transaction, plain read (also in a
/// read-only transaction); None without the columns or the choice.
pub(crate) async fn period_lock_read_tx(tx: &mut Tx) -> Result<Option<PeriodLock>> {
    if !tx.schema.has_col(TABLE, "Festschreibung_Art") {
        return Ok(None);
    }
    let r = tx
        .query_one(
            &format!("SELECT Festschreibung_Art AS art, Festschreibung_Frist_Tage AS frist FROM {TABLE} WHERE Festschreibung_Art IS NOT NULL ORDER BY ID LIMIT 1"),
            &[],
        )
        .await?;
    Ok(r.and_then(|r| Some(PeriodLock { art: r.text("art")?, frist_tage: r.int("frist") })))
}

/// The chosen period lock inside a transaction (a locking read: MySQL's
/// snapshot of earlier plain reads would not see a choice committed since).
async fn period_lock_tx(tx: &mut Tx) -> Result<Option<PeriodLock>> {
    let lock = tx.for_update();
    let r = tx
        .query_one(
            &format!("SELECT Festschreibung_Art AS art, Festschreibung_Frist_Tage AS frist FROM {TABLE} WHERE Festschreibung_Art IS NOT NULL ORDER BY ID LIMIT 1{lock}"),
            &[],
        )
        .await?;
    Ok(r.and_then(|r| Some(PeriodLock { art: r.text("art")?, frist_tage: r.int("frist") })))
}

/// The chosen period-lock mode (None: not chosen yet).
pub async fn period_lock(db: &Db) -> Result<Option<PeriodLock>> {
    ensure(db).await?;
    let r = db
        .query_one(
            &format!("SELECT Festschreibung_Art AS art, Festschreibung_Frist_Tage AS frist FROM {TABLE} WHERE Festschreibung_Art IS NOT NULL ORDER BY ID LIMIT 1"),
            &[],
        )
        .await?;
    Ok(r.and_then(|r| Some(PeriodLock { art: r.text("art")?, frist_tage: r.int("frist") })))
}

/// Chooses the period-lock mode, once: refused when already chosen (also by
/// the trigger) or when no company data exist yet. Written into every version.
pub async fn set_period_lock(db: &Db, actor: &Actor, art: &str, frist_tage: Option<i64>) -> Result<PeriodLock> {
    ensure(db).await?;
    let pl = check_period_lock(art, frist_tage)?;
    let mut tx = db.begin(&actor.user).await?;
    // all versions under lock: a concurrent choice or new version waits
    let ids = lock_versions(&mut tx).await?;
    if ids.is_empty() {
        return Err(invalid("Erst die Firmendaten speichern, dann die Festschreibung wählen"));
    }
    if let Some(old) = period_lock_tx(&mut tx).await? {
        return Err(conflict(format!(
            "Festschreibung ist schon gewählt ({}{}) und nicht mehr änderbar",
            old.art,
            old.frist_tage.map(|d| format!(", {d} Tage")).unwrap_or_default()
        )));
    }
    let mut d = crud::Data::new();
    d.insert("festschreibung_art".into(), Value::Text(pl.art.clone()));
    d.insert("festschreibung_frist_tage".into(), pl.frist_tage.map(Value::Int).unwrap_or(Value::Null));
    for id in ids {
        crud::update(&mut tx, TABLE, id, &d).await?;
    }
    // a version committed while this one waited for the lock (locking read: sees it)
    let lock = tx.for_update();
    let late: Vec<i64> =
        tx.query(&format!("SELECT ID FROM {TABLE} WHERE Festschreibung_Art IS NULL{lock}"), &[]).await?.iter().filter_map(|r| r.int("id")).collect();
    for id in late {
        crud::update(&mut tx, TABLE, id, &d).await?;
    }
    tx.commit().await?;
    Ok(pl)
}

// ---------------------------------------------------------------------------
// Bank accounts (elager_bankkonto, v24)
// ---------------------------------------------------------------------------

/// Bank accounts of the own company (`Adr_ID` NULL; 1:n, not bound to a
/// version of `elager_firma`, valid by `Aktiv` and the optional
/// `Gueltig_Ab`/`Gueltig_Bis`) and of addresses (`Adr_ID`: customers, for
/// matching incoming payments). The old bank columns of `elager_firma` are no
/// longer used, those of EleLa's `adr` were copied once and are not kept in
/// sync (ElagER writes only this table). Customer accounts are sensitive: the
/// API shows them only with the right `einstellungen`, MCP only masked
/// ([`mask_iban`]) and never changes them.
pub const BANK: &str = "elager_bankkonto";

/// A bank account.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct BankAccount {
    pub id: Option<i64>,
    /// None: the own company
    pub adr_id: Option<i64>,
    pub bezeichnung: Option<String>,
    /// name of the bank
    pub bank: Option<String>,
    pub kontoinhaber: Option<String>,
    /// compact, upper case
    pub iban: String,
    pub bic: Option<String>,
    /// shown on invoices
    pub auf_rechnung: bool,
    /// the default account
    pub standard: bool,
    pub aktiv: bool,
    pub reihenfolge: Option<i64>,
    pub gueltig_ab: Option<NaiveDate>,
    pub gueltig_bis: Option<NaiveDate>,
}

const BANK_COLS: &str = "ID, Adr_ID, Bezeichnung, Bank, Kontoinhaber, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge, Gueltig_Ab, Gueltig_Bis";

fn bank_of(r: &Row) -> BankAccount {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let d = |k: &str| r.text(k).and_then(|s| crate::db::value::parse_date(&s));
    BankAccount {
        id: r.int("id"),
        adr_id: r.int("adr_id"),
        bezeichnung: t("bezeichnung"),
        bank: t("bank"),
        kontoinhaber: t("kontoinhaber"),
        iban: t("iban").unwrap_or_default(),
        bic: t("bic"),
        auf_rechnung: r.int("auf_rechnung").unwrap_or(0) != 0,
        standard: r.int("standard").unwrap_or(0) != 0,
        aktiv: r.int("aktiv").unwrap_or(0) != 0,
        reihenfolge: r.int("reihenfolge"),
        gueltig_ab: d("gueltig_ab"),
        gueltig_bis: d("gueltig_bis"),
    }
}

const BANK_ORDER: &str = " ORDER BY Standard DESC, COALESCE(Reihenfolge, 0), ID";

/// The bank accounts of the own company (`adr` None) or of an address
/// (inactive ones too: `all`), default first, then by `Reihenfolge`.
pub async fn bank_accounts(db: &Db, adr: Option<i64>, all: bool) -> Result<Vec<BankAccount>> {
    ensure(db).await?;
    let (owner, p) = match adr {
        None => (" WHERE Adr_ID IS NULL", vec![]),
        Some(a) => (" WHERE Adr_ID = ?", vec![Value::Int(a)]),
    };
    let act = if all { "" } else { " AND Aktiv = 1" };
    Ok(db.query(&format!("SELECT {BANK_COLS} FROM {BANK}{owner}{act}{BANK_ORDER}"), &p).await?.iter().map(bank_of).collect())
}

/// IBAN masked for MCP: country code and the last four characters
/// (`DE…3000`).
pub fn mask_iban(iban: &str) -> String {
    super::validate::mask_iban(iban)
}

/// A customer's account as MCP may show it: IBAN masked, no BIC, holder or
/// bank name.
pub fn masked(a: &BankAccount) -> J {
    serde_json::json!({"id": a.id, "adr_id": a.adr_id, "bezeichnung": a.bezeichnung, "iban": mask_iban(&a.iban), "aktiv": a.aktiv})
}

/// The addresses with an active account of `iban` (matching an incoming
/// payment to its payer).
pub async fn addresses_by_iban(db: &Db, iban: &str) -> Result<Vec<i64>> {
    ensure(db).await?;
    let iban = normalize_iban(iban)?;
    Ok(db
        .query(&format!("SELECT DISTINCT Adr_ID AS a FROM {BANK} WHERE IBAN = ? AND Adr_ID IS NOT NULL AND Aktiv = 1 ORDER BY Adr_ID"), &[Value::Text(iban)])
        .await?
        .iter()
        .filter_map(|r| r.int("a"))
        .collect())
}

/// The address an account `iban` belongs to; None when no address or
/// several have it (then [`addresses_by_iban`] names them).
pub async fn find_address_by_iban(db: &Db, iban: &str) -> Result<Option<i64>> {
    let v = addresses_by_iban(db, iban).await?;
    Ok(if v.len() == 1 { v.first().copied() } else { None })
}

const INVOICE_BANK_COND: &str = " WHERE Adr_ID IS NULL AND Aktiv = 1 AND Auf_Rechnung = 1 AND (Gueltig_Ab IS NULL OR Gueltig_Ab <= ?) AND (Gueltig_Bis IS NULL OR Gueltig_Bis >= ?)";

/// The accounts to print on an invoice dated `date`: active, marked
/// `Auf_Rechnung`, valid on that date; default first, then by `Reihenfolge`.
pub async fn invoice_bank_accounts(db: &Db, date: NaiveDate) -> Result<Vec<BankAccount>> {
    ensure(db).await?;
    let p = [Value::Date(date), Value::Date(date)];
    Ok(db.query(&format!("SELECT {BANK_COLS} FROM {BANK}{INVOICE_BANK_COND}{BANK_ORDER}"), &p).await?.iter().map(bank_of).collect())
}

/// [`invoice_bank_accounts`] inside a transaction (issuing).
pub async fn invoice_bank_accounts_tx(tx: &mut Tx, date: NaiveDate) -> Result<Vec<BankAccount>> {
    let p = [Value::Date(date), Value::Date(date)];
    Ok(tx.query(&format!("SELECT {BANK_COLS} FROM {BANK}{INVOICE_BANK_COND}{BANK_ORDER}"), &p).await?.iter().map(bank_of).collect())
}

fn owner_label(adr: Option<i64>) -> String {
    match adr {
        None => "der eigenen Firma".into(),
        Some(a) => format!("Adresse #{a}"),
    }
}

fn opt_date(v: &J, what: &str) -> Result<Option<NaiveDate>> {
    match v {
        J::Null => Ok(None),
        J::String(s) if s.trim().is_empty() => Ok(None),
        J::String(s) => Ok(Some(crate::db::value::parse_date(s.trim()).ok_or_else(|| invalid(format!("{what}: „{s}“ ist kein Datum (JJJJ-MM-TT)")))?)),
        _ => Err(invalid(format!("{what}: Datum als Text (JJJJ-MM-TT) erwartet"))),
    }
}

fn flag(v: &J, what: &str) -> Result<bool> {
    match v {
        J::Bool(b) => Ok(*b),
        J::Number(n) => Ok(n.as_i64().unwrap_or(0) != 0),
        _ => Err(invalid(format!("{what}: true oder false erwartet"))),
    }
}

/// Applies `input` (keys: bezeichnung, bank, kontoinhaber, iban, bic,
/// auf_rechnung, standard, aktiv, reihenfolge, gueltig_ab, gueltig_bis; null
/// or "" clears) to `a` and checks the result.
pub fn apply_bank(a: &mut BankAccount, input: &J) -> Result<()> {
    let obj = input.as_object().ok_or_else(|| invalid("JSON-Objekt erwartet"))?;
    let text = |v: &J, k: &str| -> Result<Option<String>> {
        match v {
            J::Null => Ok(None),
            J::String(s) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
            _ => Err(invalid(format!("{k}: Text erwartet"))),
        }
    };
    for (k, v) in obj {
        match k.to_lowercase().as_str() {
            "id" | "adr_id" => {}
            "bezeichnung" => a.bezeichnung = text(v, k)?,
            "bank" => a.bank = text(v, k)?,
            "kontoinhaber" => a.kontoinhaber = text(v, k)?,
            "iban" => a.iban = text(v, k)?.unwrap_or_default(),
            "bic" => a.bic = text(v, k)?,
            "auf_rechnung" => a.auf_rechnung = flag(v, "Auf Rechnung")?,
            "standard" => a.standard = flag(v, "Standard")?,
            "aktiv" => a.aktiv = flag(v, "Aktiv")?,
            "reihenfolge" => {
                a.reihenfolge = match v {
                    J::Null => None,
                    J::Number(n) => Some(n.as_i64().ok_or_else(|| invalid("Reihenfolge: ganze Zahl erwartet"))?),
                    _ => return Err(invalid("Reihenfolge: ganze Zahl erwartet")),
                }
            }
            "gueltig_ab" => a.gueltig_ab = opt_date(v, "Gültig ab")?,
            "gueltig_bis" => a.gueltig_bis = opt_date(v, "Gültig bis")?,
            _ => return Err(invalid(format!("Unbekanntes Feld {k} eines Bankkontos"))),
        }
    }
    let mut errs = vec![];
    match a.iban.is_empty() {
        true => errs.push("IBAN fehlt".to_string()),
        false => match normalize_iban(&a.iban) {
            Ok(i) => a.iban = i,
            Err(e) => errs.push(e.to_string()),
        },
    }
    if let Some(b) = a.bic.clone() {
        match normalize_bic(&b) {
            Ok(b) => a.bic = Some(b),
            Err(e) => errs.push(e.to_string()),
        }
    }
    if let (Some(ab), Some(bis)) = (a.gueltig_ab, a.gueltig_bis) {
        if bis < ab {
            errs.push("Gültig bis liegt vor Gültig ab".into());
        }
    }
    if a.standard && !a.aktiv {
        errs.push("Ein inaktives Konto kann nicht Standard sein".into());
    }
    match errs.is_empty() {
        true => Ok(()),
        false => Err(invalid(format!("Bankkonto ungültig: {}", errs.join("; ")))),
    }
}

/// Creates (no `id`) or changes (`id`) a bank account of the own company
/// (`adr` None) or of address `adr`; omitted keys keep their value (a new
/// account of the company: shown on invoices, active, the first one the
/// default). Marking one as default clears the mark elsewhere. Accounts of an
/// address are never shown on invoices nor default. Accounts are deactivated
/// (`aktiv: false`), never deleted: an issued invoice or a payment may name
/// them.
pub async fn save_bank_account(db: &Db, actor: &Actor, adr: Option<i64>, input: &J) -> Result<BankAccount> {
    ensure(db).await?;
    if let Some(a) = adr {
        if crud::get(db, "adr", a).await?.is_none() {
            return Err(not_found(format!("Adresse #{a} nicht gefunden")));
        }
    }
    let id = match input.get("id") {
        None | Some(J::Null) => None,
        Some(v) => Some(v.as_i64().ok_or_else(|| invalid("id: ganze Zahl erwartet"))?),
    };
    let mut tx = db.begin(&actor.user).await?;
    if adr.is_none() {
        // the own accounts under lock: two concurrent saves of a default wait for each other
        let lock = tx.for_update();
        tx.query(&format!("SELECT ID FROM {BANK} WHERE Adr_ID IS NULL{lock}"), &[]).await?;
    }
    let mut a = match id {
        Some(id) => {
            crud::lock_row(&mut tx, BANK, id).await?.ok_or_else(|| not_found(format!("Bankkonto #{id} nicht gefunden")))?;
            let r = tx.query_one(&format!("SELECT {BANK_COLS} FROM {BANK} WHERE ID = ?"), &[Value::Int(id)]).await?.ok_or_else(|| not_found("Bankkonto verschwunden"))?;
            let a = bank_of(&r);
            if a.adr_id != adr {
                return Err(not_found(format!("Bankkonto #{id} gehört nicht zu {}", owner_label(adr))));
            }
            a
        }
        None if adr.is_some() => BankAccount { adr_id: adr, aktiv: true, ..Default::default() },
        None => {
            let any = tx.scalar(&format!("SELECT COUNT(*) FROM {BANK} WHERE Adr_ID IS NULL AND Aktiv = 1 AND Standard = 1"), &[]).await?.as_i64().unwrap_or(0);
            BankAccount { auf_rechnung: true, aktiv: true, standard: any == 0, ..Default::default() }
        }
    };
    apply_bank(&mut a, input)?;
    if adr.is_some() && (a.standard || a.auf_rechnung) {
        if input.get("standard").is_some_and(|v| v.as_bool() == Some(true)) || input.get("auf_rechnung").is_some_and(|v| v.as_bool() == Some(true)) {
            return Err(invalid("Standard und Auf Rechnung gibt es nur für eigene Bankkonten"));
        }
        a.standard = false;
        a.auf_rechnung = false;
    }
    let (owner, mut p) = match adr {
        None => ("Adr_ID IS NULL", vec![]),
        Some(x) => ("Adr_ID = ?", vec![Value::Int(x)]),
    };
    p.splice(0..0, [Value::Text(a.iban.clone()), Value::Int(id.unwrap_or(0))]);
    let dup = tx.scalar(&format!("SELECT ID FROM {BANK} WHERE IBAN = ? AND ID <> ? AND {owner}"), &p).await?.as_i64();
    if let Some(d) = dup {
        return Err(conflict(format!("Die IBAN {} ist bei {} schon als Bankkonto #{d} eingetragen", a.iban, owner_label(adr))));
    }
    let t = |o: &Option<String>| o.clone().map(Value::Text).unwrap_or(Value::Null);
    let d = crate::data! {
        "adr_id" => adr.map(Value::Int).unwrap_or(Value::Null),
        "bezeichnung" => t(&a.bezeichnung), "bank" => t(&a.bank), "kontoinhaber" => t(&a.kontoinhaber),
        "iban" => a.iban.clone(), "bic" => t(&a.bic),
        "auf_rechnung" => a.auf_rechnung as i64, "standard" => a.standard as i64, "aktiv" => a.aktiv as i64,
        "reihenfolge" => a.reihenfolge.map(Value::Int).unwrap_or(Value::Null),
        "gueltig_ab" => a.gueltig_ab.map(Value::Date).unwrap_or(Value::Null),
        "gueltig_bis" => a.gueltig_bis.map(Value::Date).unwrap_or(Value::Null),
    };
    if let Some((col, max)) = d.iter().find_map(|(k, v)| super::misc::too_long(&tx.schema, BANK, k, v)) {
        return Err(invalid(format!("Feld {col}: höchstens {max} Zeichen")));
    }
    // one default per owner (trigger and index): clear the old one first
    if a.standard {
        let others: Vec<i64> = tx
            .query(&format!("SELECT ID FROM {BANK} WHERE Adr_ID IS NULL AND Standard = 1 AND ID <> ?"), &[Value::Int(id.unwrap_or(0))])
            .await?
            .iter()
            .filter_map(|r| r.int("id"))
            .collect();
        for o in others {
            crud::update(&mut tx, BANK, o, &crate::data! {"standard" => 0i64}).await?;
        }
    }
    let id = match id {
        Some(id) => {
            crud::update(&mut tx, BANK, id, &d).await?;
            id
        }
        None => crud::insert(&mut tx, BANK, &d).await?,
    };
    let r = tx.query_one(&format!("SELECT {BANK_COLS} FROM {BANK} WHERE ID = ?"), &[Value::Int(id)]).await?.ok_or_else(|| not_found("Bankkonto verschwunden"))?;
    tx.commit().await?;
    Ok(bank_of(&r))
}

// ---------------------------------------------------------------------------
// Chart of accounts (elager_konto_zuordnung, v24)
// ---------------------------------------------------------------------------

/// The table of the account mapping: one row per chart (`Kontenrahmen`, free
/// text) and booking case (`Buchungsfall`).
pub const ACCOUNTS: &str = "elager_konto_zuordnung";

/// Chart of a new company version.
pub const DEFAULT_CHART: &str = "SKR03";

/// The charts built into ElagER: the files of `data/kontenrahmen` (CSV,
/// see [`parse_accounts_csv`]), also installed as
/// `/usr/share/elager/kontenrahmen/*.csv`. A further chart is a new file here
/// (and a line in this list) or an import ([`import_accounts`]). The numbers
/// were checked against DATEV's documents and the SKR 03/04 tables of Haufe
/// and NWB (December 2026); the tax adviser should confirm them.
pub const CHART_FILES: &[(&str, &str)] = &[
    ("skr03.csv", include_str!("../../data/kontenrahmen/skr03.csv")),
    ("skr04.csv", include_str!("../../data/kontenrahmen/skr04.csv")),
];

/// A row of an account CSV.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AccountRow {
    pub kontenrahmen: String,
    pub buchungsfall: String,
    pub konto: Option<String>,
    pub bezeichnung: Option<String>,
}

/// Splits one CSV line at `sep`; fields may be quoted ("…", "" inside).
pub(crate) fn csv_fields(line: &str, sep: char) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' if quoted => quoted = false,
            '"' if cur.trim().is_empty() => {
                cur.clear();
                quoted = true;
            }
            c if c == sep && !quoted => out.push(std::mem::take(&mut cur).trim().to_string()),
            c => cur.push(c),
        }
    }
    out.push(cur.trim().to_string());
    out
}

/// Parses an account CSV (UTF-8, `;` as separator – `,` is taken when the
/// header has no `;`; fields may be quoted; empty lines and lines starting
/// with `#` are skipped). The header names the columns `Kontenrahmen`,
/// `Buchungsfall`, `Konto`, `Bezeichnung` (any order, case ignored; `Konto`
/// may be empty). Every value is checked; Err names the line. One record per
/// line: a quoted field cannot span lines. A replacement character (U+FFFD,
/// a file not saved as UTF-8 and decoded lossily) is refused.
pub fn parse_accounts_csv(text: &str) -> Result<Vec<AccountRow>> {
    if let Some(n) = text.lines().position(|l| l.contains('\u{fffd}')) {
        return Err(invalid(format!("CSV Zeile {}: Zeichen „\u{fffd}“ – die Datei ist kein UTF-8; bitte als UTF-8 speichern", n + 1)));
    }
    let mut lines = text.trim_start_matches('\u{feff}').lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    let (_, head) = lines.next().ok_or_else(|| invalid("CSV ist leer"))?;
    let sep = if head.contains(';') { ';' } else { ',' };
    let cols: Vec<String> = csv_fields(head, sep).into_iter().map(|c| c.to_lowercase()).collect();
    let at = |name: &str| cols.iter().position(|c| c == name);
    let (Some(ik), Some(ib), Some(ikt)) = (at("kontenrahmen"), at("buchungsfall"), at("konto")) else {
        return Err(invalid("CSV: Kopfzeile Kontenrahmen;Buchungsfall;Konto;Bezeichnung erwartet"));
    };
    let ibz = at("bezeichnung");
    let mut out: Vec<AccountRow> = vec![];
    for (n, line) in lines {
        let f = csv_fields(line, sep);
        let get = |i: usize| f.get(i).map(String::as_str).unwrap_or("");
        let row = (|| -> Result<AccountRow> {
            let konto = Some(get(ikt)).filter(|k| !k.is_empty()).map(check_account).transpose()?;
            Ok(AccountRow {
                kontenrahmen: check_chart(get(ik))?,
                buchungsfall: check_case(get(ib))?,
                konto,
                bezeichnung: ibz.map(get).filter(|b| !b.is_empty()).map(|b| b.chars().take(150).collect()),
            })
        })()
        .map_err(|e| invalid(format!("CSV Zeile {}: {e}", n + 1)))?;
        if out.iter().any(|r| r.kontenrahmen == row.kontenrahmen && r.buchungsfall == row.buchungsfall) {
            return Err(invalid(format!("CSV Zeile {}: {} / {} steht doppelt", n + 1, row.kontenrahmen, row.buchungsfall)));
        }
        out.push(row);
    }
    Ok(out)
}

/// The rows of all built-in charts ([`CHART_FILES`]).
pub fn builtin_accounts() -> Vec<AccountRow> {
    CHART_FILES
        .iter()
        .flat_map(|(name, text)| parse_accounts_csv(text).unwrap_or_else(|e| panic!("data/kontenrahmen/{name}: {e}")))
        .collect()
}

/// Booking cases ElagER knows (key, German label; in the order of the first
/// built-in chart); the mapping may hold further ones.
pub fn booking_cases() -> Vec<(String, String)> {
    let rows = builtin_accounts();
    let first = rows.first().map(|r| r.kontenrahmen.clone()).unwrap_or_default();
    rows.into_iter().filter(|r| r.kontenrahmen == first).map(|r| (r.buchungsfall, r.bezeichnung.unwrap_or_default())).collect()
}

/// Result of [`import_accounts`].
#[derive(Debug, Serialize, Default)]
pub struct ImportReport {
    /// new rows
    pub angelegt: Vec<AccountRow>,
    /// rows that differed and were overwritten (`overwrite`)
    pub ueberschrieben: Vec<AccountRow>,
    /// rows that differ from the stored one and were left alone
    pub konflikte: Vec<Conflict>,
    /// rows equal to the stored one
    pub unveraendert: usize,
    pub dry_run: bool,
}

/// A row of an import that differs from the stored mapping.
#[derive(Debug, Serialize)]
pub struct Conflict {
    pub kontenrahmen: String,
    pub buchungsfall: String,
    pub konto_alt: Option<String>,
    pub konto_neu: Option<String>,
    pub bezeichnung_alt: Option<String>,
    pub bezeichnung_neu: Option<String>,
}

/// Imports an account CSV ([`parse_accounts_csv`]): new (chart, case) pairs
/// are created; a pair already stored with another account or designation is
/// a conflict and stays unless `overwrite`; `dry_run` changes nothing. One
/// transaction: all or nothing.
/// An account of an imported mapping row comes into the chart when it lacks
/// it (review #191, K5).
async fn ensure_in_chart(tx: &mut crate::db::Tx, r: &AccountRow) -> Result<()> {
    match r.konto.as_deref() {
        Some(k) => super::ledger::ensure_account_tx(tx, &r.kontenrahmen, k, r.bezeichnung.as_deref()).await,
        None => Ok(()),
    }
}

/// A mapping row of an import may name its account (J7: active, fitting type); also in a dry run.
async fn check_target(tx: &mut crate::db::Tx, r: &AccountRow) -> Result<()> {
    match r.konto.as_deref() {
        Some(k) => super::chart::check_mapping_target(tx, &r.kontenrahmen, &r.buchungsfall, k)
            .await
            .map_err(|e| invalid(format!("{} / {}: {e}", r.kontenrahmen, r.buchungsfall))),
        None => Ok(()),
    }
}

pub async fn import_accounts(db: &Db, actor: &Actor, csv: &str, overwrite: bool, dry_run: bool) -> Result<ImportReport> {
    ensure(db).await?;
    let rows = parse_accounts_csv(csv)?;
    if rows.is_empty() {
        return Err(invalid("CSV enthält keine Zeilen"));
    }
    let mut rep = ImportReport { dry_run, ..Default::default() };
    let mut tx = db.begin(&actor.user).await?;
    for r in rows {
        let old = tx
            .query_one(
                &format!("SELECT ID, Kontenrahmen, Buchungsfall, Konto, Bezeichnung FROM {ACCOUNTS} WHERE Kontenrahmen = ? AND Buchungsfall = ?{}", tx.for_update()),
                &[Value::Text(r.kontenrahmen.clone()), Value::Text(r.buchungsfall.clone())],
            )
            .await?
            .map(|r| account_of(&r));
        let data = crate::data! {
            "kontenrahmen" => r.kontenrahmen.clone(), "buchungsfall" => r.buchungsfall.clone(),
            "konto" => r.konto.clone().map(Value::Text).unwrap_or(Value::Null),
            "bezeichnung" => r.bezeichnung.clone().map(Value::Text).unwrap_or(Value::Null),
        };
        match old {
            None => {
                check_target(&mut tx, &r).await?;
                if !dry_run {
                    crud::insert(&mut tx, ACCOUNTS, &data).await?;
                    ensure_in_chart(&mut tx, &r).await?;
                }
                rep.angelegt.push(r);
            }
            Some(o) if o.konto == r.konto && o.bezeichnung == r.bezeichnung => rep.unveraendert += 1,
            Some(o) if overwrite => {
                bank_mapping_guard(&mut tx, &r.kontenrahmen, &r.buchungsfall, o.konto.as_deref(), r.konto.as_deref()).await?;
                if o.konto != r.konto {
                    check_target(&mut tx, &r).await?;
                }
                if !dry_run {
                    crud::update(&mut tx, ACCOUNTS, o.id, &data).await?;
                    ensure_in_chart(&mut tx, &r).await?;
                }
                rep.ueberschrieben.push(r);
            }
            Some(o) => rep.konflikte.push(Conflict {
                kontenrahmen: r.kontenrahmen,
                buchungsfall: r.buchungsfall,
                konto_alt: o.konto,
                konto_neu: r.konto,
                bezeichnung_alt: o.bezeichnung,
                bezeichnung_neu: r.bezeichnung,
            }),
        }
    }
    if !dry_run {
        tx.commit().await?;
    }
    Ok(rep)
}

/// A row of the account mapping.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Account {
    pub id: i64,
    pub kontenrahmen: String,
    pub buchungsfall: String,
    /// None: not set (ask the tax adviser)
    pub konto: Option<String>,
    pub bezeichnung: Option<String>,
}

fn account_of(r: &Row) -> Account {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Account {
        id: r.int("id").unwrap_or(0),
        kontenrahmen: t("kontenrahmen").unwrap_or_default(),
        buchungsfall: t("buchungsfall").unwrap_or_default(),
        konto: t("konto"),
        bezeichnung: t("bezeichnung"),
    }
}

/// Name of a chart: 1–20 letters, digits, `-`, `_`, `.`, spaces inside;
/// upper case (`skr03` → `SKR03`).
pub fn check_chart(s: &str) -> Result<String> {
    let k = s.trim().to_uppercase();
    let ok = !k.is_empty() && k.chars().count() <= 20 && k.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '));
    match ok {
        true => Ok(k),
        false => Err(invalid(format!("Kontenrahmen „{s}“: 1 bis 20 Buchstaben oder Ziffern erwartet (z. B. SKR03)"))),
    }
}

/// Booking case key: 1–40 lower-case letters, digits or `_`.
pub fn check_case(s: &str) -> Result<String> {
    let k = s.trim().to_lowercase();
    let ok = !k.is_empty() && k.len() <= 40 && k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    match ok {
        true => Ok(k),
        false => Err(invalid(format!("Buchungsfall „{s}“: Kleinbuchstaben, Ziffern und _ erwartet (z. B. erloese_19)"))),
    }
}

/// Account number: 4 to 8 digits (DATEV general ledger accounts).
pub fn check_account(s: &str) -> Result<String> {
    let k = s.trim();
    let ok = (4..=8).contains(&k.len()) && k.chars().all(|c| c.is_ascii_digit());
    match ok {
        true => Ok(k.to_string()),
        false => Err(invalid(format!("Konto „{s}“: 4 bis 8 Ziffern erwartet"))),
    }
}

async fn charts_tx(tx: &mut Tx) -> Result<Vec<String>> {
    Ok(tx
        .query(&format!("SELECT DISTINCT Kontenrahmen AS k FROM {ACCOUNTS} ORDER BY Kontenrahmen"), &[])
        .await?
        .iter()
        .filter_map(|r| r.text("k"))
        .collect())
}

/// The charts present in the mapping (distinct `Kontenrahmen`), sorted.
pub async fn charts(db: &Db) -> Result<Vec<String>> {
    ensure(db).await?;
    Ok(db
        .query(&format!("SELECT DISTINCT Kontenrahmen AS k FROM {ACCOUNTS} ORDER BY Kontenrahmen"), &[])
        .await?
        .iter()
        .filter_map(|r| r.text("k"))
        .collect())
}

/// The mapping rows, of one chart or all; ordered by chart, then by the
/// order of [`booking_cases`] (further cases after them by name).
pub async fn accounts(db: &Db, chart: Option<&str>) -> Result<Vec<Account>> {
    ensure(db).await?;
    let (cond, p) = match chart {
        Some(c) => (" WHERE Kontenrahmen = ?", vec![Value::Text(check_chart(c)?)]),
        None => ("", vec![]),
    };
    let mut v: Vec<Account> = db
        .query(&format!("SELECT ID, Kontenrahmen, Buchungsfall, Konto, Bezeichnung FROM {ACCOUNTS}{cond}"), &p)
        .await?
        .iter()
        .map(account_of)
        .collect();
    let cases = booking_cases();
    let rank = |b: &str| cases.iter().position(|s| s.0 == b).unwrap_or(usize::MAX);
    v.sort_by(|a, b| (&a.kontenrahmen, rank(&a.buchungsfall), &a.buchungsfall).cmp(&(&b.kontenrahmen, rank(&b.buchungsfall), &b.buchungsfall)));
    Ok(v)
}

/// The ledger account of an own bank account (`bank_<id>`, J4) is fixed once
/// it is booked on: changing or clearing an explicit mapping is refused when
/// the journal has bookings of that bank account or on its account (the
/// balance, the bank reconciliation and the DATEV export depend on it).
pub(crate) async fn bank_mapping_guard(tx: &mut crate::db::Tx, chart: &str, case: &str, old: Option<&str>, new: Option<&str>) -> Result<()> {
    let Some(id) = case.strip_prefix("bank_").filter(|_| super::ledger::is_bank_case(case)).and_then(|n| n.parse::<i64>().ok()) else { return Ok(()) };
    let Some(old) = old.filter(|o| Some(*o) != new) else { return Ok(()) };
    if !super::journal::available(&tx.schema) {
        return Ok(());
    }
    let hit = tx
        .query_one(
            &format!(
                "SELECT Buchungsnr FROM {} WHERE Kontenrahmen = ? AND (Bankkonto_ID = ? OR Gegen_Bankkonto_ID = ? OR Soll_Konto = ? OR Haben_Konto = ?) ORDER BY ID LIMIT 1",
                super::journal::TABLE
            ),
            &[Value::Text(chart.into()), Value::Int(id), Value::Int(id), Value::Text(old.into()), Value::Text(old.into())],
        )
        .await?;
    if let Some(nr) = hit.and_then(|r| r.text("buchungsnr")) {
        return Err(conflict(format!(
            "Das Bankkonto {id} ist dem Sachkonto {old} zugeordnet und es gibt schon Buchungen (z. B. {nr}): die Zuordnung lässt sich nicht mehr ändern oder lösen – \
             sonst stimmen Saldo, Bankabgleich, EÜR und DATEV-Export nicht mehr. Ein anderes Sachkonto nur für ein neues Bankkonto"
        )));
    }
    Ok(())
}

/// Sets the account of `case` in `chart` (a new chart or case is a new row).
/// `konto` None or "" clears the number; `bezeichnung` None keeps it.
pub async fn set_account(db: &Db, actor: &Actor, chart: &str, case: &str, konto: Option<&str>, bezeichnung: Option<&str>) -> Result<Account> {
    ensure(db).await?;
    let chart = check_chart(chart)?;
    let case = check_case(case)?;
    let konto = konto.map(str::trim).filter(|k| !k.is_empty()).map(check_account).transpose()?;
    let mut tx = db.begin(&actor.user).await?;
    let row = tx
        .query_one(&format!("SELECT ID, Konto FROM {ACCOUNTS} WHERE Kontenrahmen = ? AND Buchungsfall = ?{}", tx.for_update()), &[Value::Text(chart.clone()), Value::Text(case.clone())])
        .await?;
    let found = row.as_ref().and_then(|r| r.int("id"));
    let old = row.as_ref().and_then(|r| r.text("konto")).map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    bank_mapping_guard(&mut tx, &chart, &case, old.as_deref(), konto.as_deref()).await?;
    // never to a deactivated account or one of another type (J7); an unchanged mapping stays as it is
    if let Some(k) = konto.as_deref().filter(|k| Some(*k) != old.as_deref()) {
        super::chart::check_mapping_target(&mut tx, &chart, &case, k).await?;
    }
    let mut d = crate::data! {"konto" => konto.map(Value::Text).unwrap_or(Value::Null)};
    match bezeichnung {
        Some(b) if b.trim().is_empty() => {
            d.insert("bezeichnung".into(), Value::Null);
        }
        Some(b) => {
            d.insert("bezeichnung".into(), Value::Text(b.trim().to_string()));
        }
        None if found.is_none() => {
            let label = booking_cases().into_iter().find(|s| s.0 == case).map(|s| s.1);
            d.insert("bezeichnung".into(), label.map(Value::from).unwrap_or(Value::Null));
        }
        None => {}
    }
    if let Some((col, max)) = d.iter().find_map(|(k, v)| super::misc::too_long(&tx.schema, ACCOUNTS, k, v)) {
        return Err(invalid(format!("Feld {col}: höchstens {max} Zeichen")));
    }
    let id = match found {
        Some(id) => {
            crud::update(&mut tx, ACCOUNTS, id, &d).await?;
            id
        }
        None => {
            d.insert("kontenrahmen".into(), Value::Text(chart));
            d.insert("buchungsfall".into(), Value::Text(case));
            match crud::insert(&mut tx, ACCOUNTS, &d).await {
                Ok(id) => id,
                Err(e) if is_unique_violation(&e) => return Err(conflict("Diese Zuordnung wurde gerade angelegt – bitte erneut versuchen")),
                Err(e) => return Err(e),
            }
        }
    };
    let r = tx
        .query_one(&format!("SELECT ID, Kontenrahmen, Buchungsfall, Konto, Bezeichnung FROM {ACCOUNTS} WHERE ID = ?"), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found("Zuordnung verschwunden"))?;
    let a = account_of(&r);
    // the full chart (v38) knows every account the mapping uses
    if let Some(k) = &a.konto {
        super::ledger::ensure_account_tx(&mut tx, &a.kontenrahmen, k, a.bezeichnung.as_deref()).await?;
    }
    tx.commit().await?;
    Ok(a)
}

/// Deletes a mapping row; the last row of a chart a company version uses
/// stays.
pub async fn delete_account(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    let r = crud::lock_row(&mut tx, ACCOUNTS, id).await?.ok_or_else(|| not_found(format!("Kontenzuordnung #{id} nicht gefunden")))?;
    let a = account_of(&r);
    let left = tx.scalar(&format!("SELECT COUNT(*) FROM {ACCOUNTS} WHERE Kontenrahmen = ?"), &[Value::Text(a.kontenrahmen.clone())]).await?.as_i64().unwrap_or(0);
    let used = tx.scalar(&format!("SELECT COUNT(*) FROM {TABLE} WHERE Kontenrahmen = ?"), &[Value::Text(a.kontenrahmen.clone())]).await?.as_i64().unwrap_or(0);
    if left <= 1 && used > 0 {
        return Err(conflict(format!("Kontenrahmen {} wird von Firmendaten verwendet; die letzte Zuordnung bleibt", a.kontenrahmen)));
    }
    bank_mapping_guard(&mut tx, &a.kontenrahmen, &a.buchungsfall, a.konto.as_deref(), None).await?;
    crud::delete(&mut tx, ACCOUNTS, id).await?;
    tx.commit().await?;
    Ok(())
}

/// The account of booking case `case` on `date` inside a transaction: the
/// chart of the company version valid on that date, then its mapping. None:
/// no company data, or no account set for the case.
pub async fn account_on_tx(tx: &mut Tx, case: &str, date: NaiveDate) -> Result<Option<String>> {
    let Some(c) = valid_on_tx(tx, date, false).await? else { return Ok(None) };
    let chart = c.kontenrahmen.unwrap_or_else(|| DEFAULT_CHART.into());
    Ok(tx
        .query_one(&format!("SELECT Konto FROM {ACCOUNTS} WHERE Kontenrahmen = ? AND Buchungsfall = ?"), &[Value::Text(chart), Value::Text(case.to_string())])
        .await?
        .and_then(|r| r.text("konto"))
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty()))
}

/// The revenue (or other) account of booking case `case` (e.g.
/// `erloese_kleinunternehmer`, `erloese_19`, `forderungen`; see
/// [`booking_cases`]) for a document dated `date`: the chart of the company
/// version valid then, and the account mapped to the case in that chart.
/// None: no company data on that date or no account set.
pub async fn revenue_account(db: &Db, case: &str, date: NaiveDate) -> Result<Option<String>> {
    let Some(c) = valid_on(db, date).await? else { return Ok(None) };
    let chart = c.kontenrahmen.unwrap_or_else(|| DEFAULT_CHART.into());
    Ok(db
        .query_one(&format!("SELECT Konto FROM {ACCOUNTS} WHERE Kontenrahmen = ? AND Buchungsfall = ?"), &[Value::Text(chart), Value::Text(case.to_string())])
        .await?
        .and_then(|r| r.text("konto"))
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty()))
}

#[cfg(test)]
#[path = "sales_company_tests.rs"]
mod tests;
