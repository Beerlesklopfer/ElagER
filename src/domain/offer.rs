// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Offers to customers (phase R3 of `docs/ANGEBOT-RECHNUNG.md`). Tables and lock
//! triggers: `db::ddl_offers` (DDL v31).
//!
//! * An offer is a row of EleLa's `kosten` with its lines in `kostenpos` (so
//!   EleLa shows it); what EleLa does not know lives in `elager_angebot` /
//!   `elager_angebotpos`. ElagER reads only its own tables; the EleLa columns
//!   written are a mirror for EleLa: `kosten.Projekt_ID`, `Adr_ID`,
//!   `Bezeichnung`, `DAngebot`, `DGueltig`, `GPreis` (net total) and
//!   `kostenpos.Kosten_ID`, `Projekt_ID`, `ProjektPos_ID`, `BauteilVariante_ID`,
//!   `Nr`, `Bezeichnung`, `Beschreibung`, `Menge`, `VPreis`, `VPSum`. `Status`,
//!   `Auftrag`, `Bestellnr`, `Rabatt`, `Art` … are never written (their meaning
//!   in EleLa is not settled). The public id of an offer is `kosten.ID`.
//! * Draft (`Entwurf`): customer (snapshot of an address marked as customer),
//!   lines free or from a project (like invoices: device, BOM or none), prices
//!   net; freely changeable and deletable.
//! * Finalize (status `offen`, also implicitly before the first e-mail):
//!   number `AN<Jahr>-<NNNN>` (own range, kind `Angebot`, gap-free), date
//!   today, valid until (given, else today + the days of the defaults, 30),
//!   VAT rates valid today, PDF (Typst template `angebot.typ`, plain PDF, no
//!   e-invoice) stored read-only under `angebote/<Jahr>/<Nummer>.pdf` in the
//!   invoice folder with its SHA-256. All or nothing.
//! * After that only the status changes: offen ↔ angenommen | abgelehnt;
//!   "abgelaufen" is shown for an open offer whose date has passed. A change of
//!   content is a new version (`Fassung`): a draft copied from the offer,
//!   numbered `<Nummer>-<n>` when finalized; the old version stays unchanged.
//! * Offer → invoice: an invoice draft with all lines and `Kosten_ID`, printed
//!   as "Bezug: Angebot AN…"; an open offer becomes `angenommen`.
//! * E-mail like invoices: template with placeholders, recipients by purpose
//!   (angebot → allgemein → `adr.EMail`), BCC to the company, send log
//!   `elager_angebot_versand` (append-only, also failures).

use super::einvoice::{self, Doc, DocType, Line, Party};
use super::invoice::{self, dcol, dec, dval, opt_date, opt_int, opt_text, text, LineInput, ProjectLines, Store};
use super::invoice_mail::{render, render_subject, salutation_of, LogEntry};
use super::sales::{self, DocKind};
use super::{conflict, invalid, not_found, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{crud, ColKind, Db, Row, RowExt, Tx, Value};
use crate::mail;
use anyhow::{anyhow, Result};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

pub const TABLE: &str = "elager_angebot";
pub const POS: &str = "elager_angebotpos";
pub const LOG: &str = "elager_angebot_versand";
pub const SETTINGS: &str = "elager_angebot_vorgabe";

pub const DRAFT: &str = "Entwurf";
pub const OPEN: &str = "offen";
pub const ACCEPTED: &str = "angenommen";
pub const REJECTED: &str = "abgelehnt";
/// shown for an open offer whose validity has passed (never stored)
pub const EXPIRED: &str = "abgelaufen";

/// Folder of the stored PDFs inside the invoice folder.
pub const SUBDIR: &str = "angebote";

/// Validity of a new offer when the defaults name none (days).
pub const DEFAULT_VALID_DAYS: i64 = 30;
pub const DEFAULT_INTRO: &str = "Vielen Dank für Ihre Anfrage. Gerne bieten wir Ihnen an:";
pub const DEFAULT_CLOSING: &str = "Wir freuen uns auf Ihren Auftrag.";

/// Longest intro/closing text (characters).
const MAX_TEXT_BLOCK: usize = 2000;

/// The tables exist (EleLa's `kosten`/`kostenpos` and the extension v31).
pub fn available(schema: &crate::db::Schema) -> bool {
    ["kosten", "kostenpos", TABLE, POS, LOG, SETTINGS, "elager_nummernkreis", "elager_firma"].iter().all(|t| schema.has_table(t))
}

async fn ensure(db: &Db) -> Result<()> {
    match available(&*db.schema().await) {
        true => Ok(()),
        false => Err(invalid(
            "Angebote brauchen EleLas Tabellen kosten/kostenpos und die ElagER-Erweiterung v31 (ElagER einmal mit beschreibbarer Datenbank starten)",
        )),
    }
}

// ---------------------------------------------------------------------------
// Defaults (Einstellungen → Betrieb)
// ---------------------------------------------------------------------------

/// Defaults of new offers (`elager_angebot_vorgabe`, one row; None: the code's default).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    #[serde(default)]
    pub gueltig_tage: Option<i64>,
    #[serde(default)]
    pub einleitung: Option<String>,
    #[serde(default)]
    pub schluss: Option<String>,
    #[serde(default)]
    pub mail_betreff: Option<String>,
    #[serde(default)]
    pub mail_text: Option<String>,
}

impl Settings {
    pub fn valid_days(&self) -> i64 {
        self.gueltig_tage.filter(|d| *d > 0).unwrap_or(DEFAULT_VALID_DAYS)
    }
    fn intro(&self) -> String {
        own(&self.einleitung).unwrap_or_else(|| DEFAULT_INTRO.into())
    }
    fn closing(&self) -> String {
        own(&self.schluss).unwrap_or_else(|| DEFAULT_CLOSING.into())
    }
}

/// A non-empty, trimmed text.
fn own(o: &Option<String>) -> Option<String> {
    o.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

async fn settings_tx(tx: &mut Tx) -> Result<Settings> {
    let r = tx.query_one(&format!("SELECT Gueltig_Tage, Einleitung, Schluss, Mail_Betreff, Mail_Text FROM {SETTINGS} ORDER BY ID LIMIT 1"), &[]).await?;
    Ok(match r {
        None => Settings::default(),
        Some(r) => {
            let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            Settings { gueltig_tage: r.int("gueltig_tage"), einleitung: t("einleitung"), schluss: t("schluss"), mail_betreff: t("mail_betreff"), mail_text: t("mail_text") }
        }
    })
}

/// The stored defaults.
pub async fn settings(db: &Db) -> Result<Settings> {
    ensure(db).await?;
    let mut tx = db.begin_read().await?;
    settings_tx(&mut tx).await
}

/// Saves the defaults (all fields; empty texts clear).
pub async fn save_settings(db: &Db, actor: &Actor, s: &Settings) -> Result<Settings> {
    ensure(db).await?;
    if let Some(d) = s.gueltig_tage {
        if !(1..=3650).contains(&d) {
            return Err(invalid("Gültigkeit eines Angebots: 1 bis 3650 Tage"));
        }
    }
    for (what, v, max) in [
        ("Einleitung", &s.einleitung, MAX_TEXT_BLOCK),
        ("Schlusstext", &s.schluss, MAX_TEXT_BLOCK),
        ("E-Mail-Betreff", &s.mail_betreff, 255),
        ("E-Mail-Text", &s.mail_text, MAX_MAIL_TEXT),
    ] {
        invoice::check_len(what, v.as_deref().unwrap_or("").trim(), max)?;
    }
    let mut tx = db.begin(&actor.user).await?;
    let mut d = crud::Data::new();
    d.insert("gueltig_tage".into(), s.gueltig_tage.map(Value::Int).unwrap_or(Value::NullOf(ColKind::Int)));
    for (k, v) in [("einleitung", &s.einleitung), ("schluss", &s.schluss), ("mail_betreff", &s.mail_betreff), ("mail_text", &s.mail_text)] {
        d.insert(k.into(), opt_text(v.as_deref().unwrap_or("")));
    }
    match tx.scalar(&format!("SELECT ID FROM {SETTINGS} ORDER BY ID LIMIT 1"), &[]).await?.as_i64() {
        Some(id) => {
            crud::update(&mut tx, SETTINGS, id, &d).await?;
        }
        None => {
            crud::insert(&mut tx, SETTINGS, &d).await?;
        }
    }
    let out = settings_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(out)
}

/// The defaults of the code, for the GUI (shown greyed where a field is empty).
pub fn defaults() -> serde_json::Value {
    serde_json::json!({
        "gueltig_tage": DEFAULT_VALID_DAYS,
        "einleitung": DEFAULT_INTRO,
        "schluss": DEFAULT_CLOSING,
        "mail_betreff": DEFAULT_SUBJECT,
        "mail_text": DEFAULT_TEXT,
        "platzhalter": PLACEHOLDERS.iter().map(|(k, v)| serde_json::json!({"name": format!("{{{{{k}}}}}"), "bedeutung": v})).collect::<Vec<_>>(),
    })
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// A line as stored.
#[derive(Debug, Clone, Serialize)]
pub struct OfferLine {
    pub id: i64,
    pub nr: i64,
    pub bezeichnung: String,
    pub beschreibung: String,
    pub menge: Decimal,
    pub einheit: String,
    pub einzelpreis: Decimal,
    pub ust_kategorie: String,
    pub ust_stufe: Option<String>,
    pub ust_satz: Decimal,
    pub netto: Decimal,
    pub bauteilvariante_id: Option<i64>,
    pub projektpos_id: Option<i64>,
}

impl OfferLine {
    fn to_line(&self) -> Line {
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

    /// The line as input of a new draft (new version, invoice).
    fn to_input(&self) -> LineInput {
        LineInput {
            anlage_id: None,
            bezeichnung: self.bezeichnung.clone(),
            beschreibung: (!self.beschreibung.is_empty()).then(|| self.beschreibung.clone()),
            menge: self.menge,
            einheit: Some(self.einheit.clone()),
            einzelpreis: self.einzelpreis,
            ust_kategorie: Some(self.ust_kategorie.clone()),
            ust_stufe: self.ust_stufe.clone(),
            bauteilvariante_id: self.bauteilvariante_id,
            projektpos_id: self.projektpos_id,
        }
    }
}

/// Another version of the same offer, or an invoice made from it.
#[derive(Debug, Clone, Serialize)]
pub struct DocRef {
    pub id: i64,
    pub nummer: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fassung: Option<i64>,
}

/// An offer with its lines, as GUI and AI see it.
#[derive(Debug, Clone, Serialize)]
pub struct Offer {
    /// `kosten.ID`
    pub id: i64,
    pub nummer: Option<String>,
    pub stamm_nummer: Option<String>,
    pub fassung: i64,
    pub vorgaenger_id: Option<i64>,
    /// title (EleLa's `kosten.Bezeichnung`)
    pub bezeichnung: String,
    /// stored status: Entwurf, offen, angenommen, abgelehnt
    pub status: String,
    /// status as shown: `abgelaufen` for an open offer past its validity
    pub status_anzeige: String,
    pub abgelaufen: bool,
    pub datum: Option<NaiveDate>,
    pub gueltig_bis: Option<NaiveDate>,
    /// draft without date: the validity finalizing would give today
    pub gueltig_bis_vorschlag: Option<NaiveDate>,
    pub status_am: Option<NaiveDate>,
    pub adr_id: Option<i64>,
    pub kunde: Party,
    pub kunde_nr: Option<String>,
    pub projekt_id: Option<i64>,
    pub projekt_name: Option<String>,
    pub einleitung: Option<String>,
    pub einleitung_standard: String,
    pub schluss: Option<String>,
    pub schluss_standard: String,
    pub kleinunternehmer: bool,
    pub summe_netto: Option<Decimal>,
    pub summe_ust: Option<Decimal>,
    pub summe_brutto: Option<Decimal>,
    /// totals of the lines (drafts: as they would be finalized today)
    pub summen: einvoice::Totals,
    pub datei: Option<String>,
    pub sha256: Option<String>,
    pub erstellt_von: Option<String>,
    pub abgeschlossen_von: Option<String>,
    pub abgeschlossen_am: Option<String>,
    pub positionen: Vec<OfferLine>,
    /// drafts: what still prevents finalizing (empty: ready)
    pub pruefung: Vec<String>,
    /// all versions with the same base number, oldest first (this one included)
    pub fassungen: Vec<DocRef>,
    /// a newer version exists
    pub ersetzt_durch: Option<DocRef>,
    /// invoices made from this offer
    pub rechnungen: Vec<DocRef>,
    /// e-mail send log, newest first
    pub versand: Vec<LogEntry>,
    /// its mails stored as drafts (`doc_drafts`, v36)
    pub entwuerfe: Vec<super::doc_drafts::Entry>,
}

/// The stored status as shown on `today`.
pub fn shown_status(status: &str, gueltig_bis: Option<NaiveDate>, today: NaiveDate) -> &str {
    match (status, gueltig_bis) {
        (OPEN, Some(g)) if g < today => EXPIRED,
        (s, _) => s,
    }
}

/// The title shown: a draft's is EleLa's `kosten.Bezeichnung` (edited there
/// too), a finalized offer's the snapshot `elager_angebot.Bezeichnung`; each
/// falls back to the other (a `kosten` row deleted in EleLa).
const TITLE: &str = "CASE WHEN a.Status = 'Entwurf' THEN COALESCE(k.Bezeichnung, a.Bezeichnung) ELSE COALESCE(a.Bezeichnung, k.Bezeichnung) END";

/// `kosten.Geloescht` when EleLa's table has it (0 otherwise).
fn deleted_col(s: &crate::db::Schema) -> &'static str {
    if s.has_col("kosten", "Geloescht") {
        "COALESCE(k.Geloescht, 0)"
    } else {
        "0"
    }
}

/// Header columns; `kosten` is LEFT JOINed: an offer stays readable when EleLa
/// deleted its row (`k_id` NULL, see [`checks`]).
fn header_sql(b: crate::db::Backend, s: &crate::db::Schema) -> String {
    format!(
        "SELECT a.ID AS angebot_id, a.Kosten_ID, a.Status, a.Nummer, a.Stamm_Nummer, a.Fassung, a.Vorgaenger_ID, a.Datum, a.Gueltig_Bis, \
         a.Adr_ID, a.Projekt_ID, a.Kunde_Name, a.Kunde_Zusatz, a.Kunde_Strasse, a.Kunde_PLZ, a.Kunde_Ort, a.Kunde_Land, a.Kunde_UStIdNr, \
         a.Kunde_Nr, a.Einleitung, a.Schluss, a.Kleinunternehmer, a.Firma_ID, {}, {}, {}, a.Datei, a.Sha256, a.Erstellt_Von, \
         a.Abgeschlossen_Von, a.Abgeschlossen_Am, a.Status_Am, {TITLE} AS k_bezeichnung, k.ID AS k_id, {} AS k_geloescht \
         FROM {TABLE} a LEFT JOIN kosten k ON k.ID = a.Kosten_ID",
        dcol(b, "a.Summe_Netto"),
        dcol(b, "a.Summe_USt"),
        dcol(b, "a.Summe_Brutto"),
        deleted_col(s),
    )
}

/// Header of offer `id` (`kosten.ID`); `lock`: the offer row FOR UPDATE.
/// The lock is taken on `elager_angebot` alone: PostgreSQL refuses FOR UPDATE
/// on the nullable side of the LEFT JOIN with `kosten`, and EleLa's row is
/// never locked by ElagER.
async fn header(tx: &mut Tx, id: i64, lock: bool) -> Result<Row> {
    if lock {
        let sql = format!("SELECT ID FROM {TABLE} WHERE Kosten_ID = ?{}", invoice::lock_suffix(tx.backend));
        tx.query_one(&sql, &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Angebot {id} nicht gefunden")))?;
    }
    let sql = format!("{} WHERE a.Kosten_ID = ?", header_sql(tx.backend, &tx.schema));
    tx.query_one(&sql, &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Angebot {id} nicht gefunden")))
}

async fn lines(tx: &mut Tx, angebot_id: i64) -> Result<Vec<OfferLine>> {
    let b = tx.backend;
    let sql = format!(
        "SELECT ID, Nr, Bezeichnung, Beschreibung, {}, Einheit, {}, USt_Kategorie, USt_Stufe, {}, {}, BauteilVariante_ID, ProjektPos_ID \
         FROM {POS} WHERE Angebot_ID = ? ORDER BY Nr, ID",
        dcol(b, "Menge"),
        dcol(b, "Einzelpreis"),
        dcol(b, "USt_Satz"),
        dcol(b, "Netto")
    );
    tx.query(&sql, &[Value::Int(angebot_id)])
        .await?
        .iter()
        .map(|r| {
            Ok(OfferLine {
                id: r.int("id").unwrap_or_default(),
                nr: r.int("nr").unwrap_or_default(),
                bezeichnung: text(r, "bezeichnung"),
                beschreibung: text(r, "beschreibung"),
                menge: dec(r, "menge")?.unwrap_or_default().round_dp(4),
                einheit: text(r, "einheit"),
                einzelpreis: dec(r, "einzelpreis")?.unwrap_or_default().round_dp(4),
                ust_kategorie: text(r, "ust_kategorie"),
                ust_stufe: r.text("ust_stufe").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                ust_satz: dec(r, "ust_satz")?.unwrap_or_default().round_dp(2),
                netto: dec(r, "netto")?.unwrap_or_default().round_dp(2),
                bauteilvariante_id: r.int("bauteilvariante_id"),
                projektpos_id: r.int("projektpos_id"),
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
        id: text(r, "kunde_nr"),
        ..Default::default()
    }
}

/// Customer number: the stored one, else the address's.
async fn customer_no(tx: &mut Tx, h: &Row) -> Result<String> {
    match h.text("kunde_nr").map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        Some(k) => Ok(k),
        None => invoice::customer_number(tx, h.int("adr_id")).await,
    }
}

/// An offer with lines, totals, versions, invoices and (drafts) the checks.
pub async fn get(db: &Db, id: i64) -> Result<Offer> {
    ensure(db).await?;
    let mut tx = db.begin_read().await?;
    let mut o = load(&mut tx, id).await?;
    drop(tx);
    if o.status != DRAFT {
        o.versand = log(db, id).await?;
        o.entwuerfe = super::doc_drafts::list(db, "angebot", id).await?;
    }
    Ok(o)
}

async fn load(tx: &mut Tx, id: i64) -> Result<Offer> {
    let h = header(tx, id, false).await?;
    let aid = h.int("angebot_id").unwrap_or_default();
    let mut pos = lines(tx, aid).await?;
    let status = text(&h, "status");
    let draft = status == DRAFT;
    let today = super::today();
    let set = settings_tx(tx).await?;
    let mut kleinunternehmer = h.int("kleinunternehmer").unwrap_or(0) != 0;
    let mut pruefung = Vec::new();
    let ext = invoice::Ext::of_tx(tx);
    if draft {
        for l in &mut pos {
            l.netto = einvoice::round2(l.menge * l.einzelpreis);
        }
        match invoice::company(tx, &ext, today, false).await? {
            None => pruefung.push(invoice::NO_COMPANY.to_string()),
            Some(c) => {
                kleinunternehmer = c.kleinunternehmer;
                if let Some(f) = &c.fehlt {
                    pruefung.push(f.clone());
                }
            }
        }
        pruefung.extend(checks(tx, &h, &pos).await?);
    }
    let summen = einvoice::totals(&pos.iter().map(OfferLine::to_line).collect::<Vec<_>>(), kleinunternehmer);
    let projekt_id = h.int("projekt_id").filter(|p| *p > 0);
    let projekt_name = match projekt_id {
        Some(p) => invoice::project_name(tx, p).await?,
        None => None,
    };
    let gueltig_bis = invoice::date(&h, "gueltig_bis");
    let stamm = h.text("stamm_nummer").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let fassungen = versions(tx, id, stamm.as_deref()).await?;
    let fassung = h.int("fassung").unwrap_or(1);
    let ersetzt_durch = fassungen.iter().filter(|v| v.fassung.unwrap_or(0) > fassung).max_by_key(|v| v.fassung).cloned();
    let rechnungen = tx
        .query("SELECT ID, Nummer, Status FROM elager_rechnung WHERE Kosten_ID = ? ORDER BY ID", &[Value::Int(id)])
        .await?
        .iter()
        .map(|r| DocRef { id: r.int("id").unwrap_or_default(), nummer: r.text("nummer"), status: text(r, "status"), fassung: None })
        .collect();
    let kunde_nr = Some(customer_no(tx, &h).await?).filter(|k| !k.is_empty());
    Ok(Offer {
        id,
        nummer: h.text("nummer"),
        stamm_nummer: stamm,
        fassung,
        vorgaenger_id: h.int("vorgaenger_id"),
        bezeichnung: text(&h, "k_bezeichnung"),
        status_anzeige: shown_status(&status, gueltig_bis, today).to_string(),
        abgelaufen: shown_status(&status, gueltig_bis, today) == EXPIRED,
        status,
        datum: invoice::date(&h, "datum"),
        gueltig_bis,
        gueltig_bis_vorschlag: (draft && gueltig_bis.is_none()).then(|| today + chrono::Days::new(set.valid_days() as u64)),
        status_am: invoice::date(&h, "status_am"),
        adr_id: h.int("adr_id"),
        kunde: customer_of(&h),
        kunde_nr,
        projekt_id,
        projekt_name,
        einleitung: h.text("einleitung").map(|e| e.trim().to_string()).filter(|e| !e.is_empty()),
        einleitung_standard: set.intro(),
        schluss: h.text("schluss").map(|e| e.trim().to_string()).filter(|e| !e.is_empty()),
        schluss_standard: set.closing(),
        kleinunternehmer,
        summe_netto: dec(&h, "summe_netto")?,
        summe_ust: dec(&h, "summe_ust")?,
        summe_brutto: dec(&h, "summe_brutto")?,
        summen,
        datei: h.text("datei"),
        sha256: h.text("sha256"),
        erstellt_von: h.text("erstellt_von"),
        abgeschlossen_von: h.text("abgeschlossen_von"),
        abgeschlossen_am: h.text("abgeschlossen_am"),
        positionen: pos,
        pruefung,
        fassungen,
        ersetzt_durch,
        rechnungen,
        versand: Vec::new(),
        entwuerfe: Vec::new(),
    })
}

/// All versions sharing the base number `stamm` (only this one without).
async fn versions(tx: &mut Tx, id: i64, stamm: Option<&str>) -> Result<Vec<DocRef>> {
    let rows = match stamm {
        Some(s) => tx.query(&format!("SELECT Kosten_ID, Nummer, Status, Fassung FROM {TABLE} WHERE Stamm_Nummer = ? ORDER BY Fassung, ID"), &[Value::Text(s.into())]).await?,
        None => tx.query(&format!("SELECT Kosten_ID, Nummer, Status, Fassung FROM {TABLE} WHERE Kosten_ID = ?"), &[Value::Int(id)]).await?,
    };
    Ok(rows
        .iter()
        .map(|r| DocRef { id: r.int("kosten_id").unwrap_or_default(), nummer: r.text("nummer"), status: text(r, "status"), fassung: r.int("fassung") })
        .collect())
}

/// What prevents finalizing a draft (besides the company data).
async fn checks(tx: &mut Tx, h: &Row, pos: &[OfferLine]) -> Result<Vec<String>> {
    let mut p = Vec::new();
    if text(h, "k_bezeichnung").is_empty() {
        p.push("Bezeichnung des Angebots fehlt".to_string());
    }
    // EleLa's row: a draft is only finalized while EleLa still has it
    if h.int("k_id").is_none() {
        p.push("Der Datensatz in EleLa (kosten) fehlt – in EleLa gelöscht? Entwurf löschen und neu anlegen".to_string());
    } else if h.int("k_geloescht").unwrap_or(0) != 0 {
        p.push("In EleLa als gelöscht markiert – erst dort wiederherstellen oder den Entwurf löschen".to_string());
    }
    if text(h, "kunde_name").is_empty() {
        p.push("Kunde fehlt: eine Adresse wählen oder Name und Anschrift eintragen".to_string());
    }
    if text(h, "kunde_land").is_empty() {
        if let Some(a) = h.int("adr_id") {
            let raw = tx.scalar("SELECT Land FROM adr WHERE ID = ?", &[Value::Int(a)]).await?.to_text().unwrap_or_default();
            if !raw.trim().is_empty() {
                p.push(format!("Land „{}“ der Adresse nicht erkannt: im Entwurf den ISO-Ländercode eintragen (z. B. AT)", raw.trim()));
            }
        }
    }
    if pos.is_empty() {
        p.push("Das Angebot hat keine Positionen".to_string());
    }
    if let Some(g) = invoice::date(h, "gueltig_bis") {
        if g < super::today() {
            p.push(format!("„Gültig bis“ ({}) liegt in der Vergangenheit", einvoice::de_date(g)));
        }
    }
    Ok(p)
}

/// Filter of [`list`].
#[derive(Debug, Default, Deserialize)]
pub struct ListFilter {
    /// Entwurf, offen, abgelaufen, angenommen, abgelehnt (empty or alle: all)
    pub status: Option<String>,
    pub adr_id: Option<i64>,
    /// number, title or customer name
    pub q: Option<String>,
    pub limit: Option<i64>,
}

/// One row of the offer list.
#[derive(Debug, Clone, Serialize)]
pub struct ListRow {
    pub id: i64,
    pub nummer: Option<String>,
    pub fassung: i64,
    pub bezeichnung: String,
    pub status: String,
    pub status_anzeige: String,
    pub datum: Option<NaiveDate>,
    pub gueltig_bis: Option<NaiveDate>,
    pub kunde_name: String,
    pub adr_id: Option<i64>,
    /// finalized: the gross total; draft: the net sum of its lines
    pub betrag: Option<Decimal>,
    /// a newer version exists
    pub ersetzt: bool,
    /// the newest invoice made from it (not cancelled)
    pub rechnung_id: Option<i64>,
    pub versand_anzahl: i64,
    pub versendet_am: Option<String>,
}

/// Offers, drafts first, then newest.
pub async fn list(db: &Db, f: &ListFilter) -> Result<Vec<ListRow>> {
    ensure(db).await?;
    let b = db.backend;
    let today = super::today();
    let mut sql = format!(
        "SELECT a.Kosten_ID, a.Nummer, a.Fassung, a.Stamm_Nummer, a.Status, a.Datum, a.Gueltig_Bis, a.Kunde_Name, a.Adr_ID, {TITLE} AS k_bezeichnung, {}, \
         (SELECT {} FROM {POS} p WHERE p.Angebot_ID = a.ID) AS entwurf_netto FROM {TABLE} a LEFT JOIN kosten k ON k.ID = a.Kosten_ID WHERE 1 = 1",
        dcol(b, "a.Summe_Brutto"),
        decimal::text(b, "SUM(p.Netto)")
    );
    let mut params = Vec::new();
    match f.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("alle") => {}
        Some(OPEN) => {
            sql.push_str(" AND a.Status = 'offen' AND (a.Gueltig_Bis IS NULL OR a.Gueltig_Bis >= ?)");
            params.push(Value::Date(today));
        }
        Some(EXPIRED) => {
            sql.push_str(" AND a.Status = 'offen' AND a.Gueltig_Bis < ?");
            params.push(Value::Date(today));
        }
        Some(s) if [DRAFT, ACCEPTED, REJECTED].contains(&s) => {
            sql.push_str(" AND a.Status = ?");
            params.push(Value::Text(s.into()));
        }
        Some(s) => return Err(invalid(format!("Unbekannter Status {s} (Entwurf, offen, abgelaufen, angenommen, abgelehnt)"))),
    }
    if let Some(a) = f.adr_id {
        sql.push_str(" AND a.Adr_ID = ?");
        params.push(Value::Int(a));
    }
    if let Some(q) = f.q.as_deref().filter(|q| !q.trim().is_empty()) {
        sql.push_str(&format!(" AND (LOWER(a.Nummer) LIKE ? OR LOWER(a.Kunde_Name) LIKE ? OR LOWER({TITLE}) LIKE ?)"));
        for _ in 0..3 {
            params.push(super::like(q));
        }
    }
    sql.push_str(" ORDER BY CASE WHEN a.Status = 'Entwurf' THEN 0 ELSE 1 END, a.Datum DESC, a.ID DESC");
    sql.push_str(&format!(" LIMIT {}", f.limit.unwrap_or(500).clamp(1, 5000)));
    let rows = db.query(&sql, &params).await?;
    // newest version per base number; newest invoice per offer; sends per offer
    let mut newest = std::collections::HashMap::new();
    for r in db.query(&format!("SELECT Stamm_Nummer AS s, MAX(Fassung) AS f FROM {TABLE} WHERE Stamm_Nummer IS NOT NULL GROUP BY Stamm_Nummer"), &[]).await? {
        if let (Some(s), Some(n)) = (r.text("s"), r.int("f")) {
            newest.insert(s, n);
        }
    }
    let mut invoices = std::collections::HashMap::new();
    for r in db
        .query("SELECT Kosten_ID AS k, MAX(ID) AS r FROM elager_rechnung WHERE Kosten_ID IS NOT NULL AND Status <> 'storniert' GROUP BY Kosten_ID", &[])
        .await?
    {
        if let (Some(k), Some(i)) = (r.int("k"), r.int("r")) {
            invoices.insert(k, i);
        }
    }
    let sent = summary(db).await?;
    rows.iter()
        .map(|r| {
            let id = r.int("kosten_id").unwrap_or_default();
            let status = text(r, "status");
            let gueltig_bis = invoice::date(r, "gueltig_bis");
            let fassung = r.int("fassung").unwrap_or(1);
            let betrag = match status.as_str() {
                DRAFT => dec(r, "entwurf_netto")?.map(einvoice::round2),
                _ => dec(r, "summe_brutto")?,
            };
            let (versand_anzahl, versendet_am) = sent.get(&id).cloned().unwrap_or((0, None));
            Ok(ListRow {
                id,
                nummer: r.text("nummer"),
                fassung,
                bezeichnung: text(r, "k_bezeichnung"),
                status_anzeige: shown_status(&status, gueltig_bis, today).to_string(),
                status,
                datum: invoice::date(r, "datum"),
                gueltig_bis,
                kunde_name: text(r, "kunde_name"),
                adr_id: r.int("adr_id"),
                betrag,
                ersetzt: r.text("stamm_nummer").and_then(|s| newest.get(&s)).is_some_and(|n| *n > fassung),
                rechnung_id: invoices.get(&id).copied(),
                versand_anzahl,
                versendet_am,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Drafts
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub struct NewOffer {
    /// customer (`adr`, marked as customer); without it the project's customer
    pub adr_id: Option<i64>,
    pub projekt_id: Option<i64>,
    #[serde(default)]
    pub projekt_positionen: ProjectLines,
    /// title (EleLa's `kosten.Bezeichnung`); default from project or customer
    pub bezeichnung: Option<String>,
    pub gueltig_bis: Option<NaiveDate>,
    pub einleitung: Option<String>,
    pub schluss: Option<String>,
    pub positionen: Option<Vec<LineInput>>,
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
    pub bezeichnung: Option<String>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub gueltig_bis: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub projekt_id: Option<Option<i64>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub einleitung: Option<Option<String>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub schluss: Option<Option<String>>,
    /// replaces all lines (in this order)
    pub positionen: Option<Vec<LineInput>>,
}

fn f64_of(d: Decimal) -> Value {
    d.normalize().to_string().parse::<f64>().map(Value::Float).unwrap_or(Value::NullOf(ColKind::Float))
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn check_title(t: &str) -> Result<String> {
    let t = t.trim();
    if t.is_empty() {
        return Err(invalid("Bezeichnung des Angebots fehlt"));
    }
    invoice::check_len("Bezeichnung des Angebots", t, 100)?;
    Ok(t.to_string())
}

fn check_block(what: &str, v: Option<&str>) -> Result<()> {
    invoice::check_len(what, v.unwrap_or("").trim(), MAX_TEXT_BLOCK)
}

/// Creates a draft; returns its id (`kosten.ID`).
pub async fn create(db: &Db, actor: &Actor, n: &NewOffer) -> Result<i64> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    crud::lock_id_param_for(&mut tx, "kosten").await?;
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::require_company(&mut tx, &ext).await?;
    let mut adr_id = n.adr_id;
    let mut lines_in: Vec<LineInput> = n.positionen.clone().unwrap_or_default();
    if let Some(p) = n.projekt_id {
        let (padr, plines) = invoice::project_lines(&mut tx, p, n.projekt_positionen, &c).await?;
        adr_id = adr_id.or(padr);
        lines_in.extend(plines);
    }
    let kunde = match adr_id {
        Some(a) => invoice::customer(&mut tx, a, &c.party.land).await?,
        None => Party::default(),
    };
    invoice::check_customer(&kunde)?;
    check_block("Einleitung", n.einleitung.as_deref())?;
    check_block("Schlusstext", n.schluss.as_deref())?;
    let projekt_name = match n.projekt_id {
        Some(p) => invoice::project_name(&mut tx, p).await?,
        None => None,
    };
    let title = match n.bezeichnung.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None => match (&projekt_name, kunde.name.is_empty()) {
            (Some(p), _) => cut(&format!("Angebot {p}"), 100),
            (None, false) => cut(&format!("Angebot {}", kunde.name), 100),
            (None, true) => "Angebot".into(),
        },
    };
    let title = check_title(&title)?;
    if let Some(g) = n.gueltig_bis {
        if g < super::today() {
            return Err(invalid("„Gültig bis“ liegt in der Vergangenheit"));
        }
    }
    let mut k = crud::Data::new();
    k.insert("bezeichnung".into(), Value::Text(title.clone()));
    k.insert("adr_id".into(), opt_int(adr_id));
    k.insert("projekt_id".into(), opt_int(n.projekt_id));
    k.insert("dgueltig".into(), opt_date(n.gueltig_bis));
    let kosten_id = crud::insert(&mut tx, "kosten", &k).await?;
    let aid = invoice::insert(
        &mut tx,
        &format!(
            "INSERT INTO {TABLE} (Kosten_ID, Bezeichnung, Status, Fassung, Adr_ID, Projekt_ID, Kunde_Name, Kunde_Zusatz, Kunde_Strasse, Kunde_PLZ, Kunde_Ort, Kunde_Land, \
             Kunde_UStIdNr, Kunde_Nr, Gueltig_Bis, Einleitung, Schluss, Kleinunternehmer, Erstellt_Von) VALUES (?, ?, 'Entwurf', 1, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        ),
        vec![
            Value::Int(kosten_id),
            Value::Text(title),
            opt_int(adr_id),
            opt_int(n.projekt_id),
            opt_text(&kunde.name),
            opt_text(&kunde.zusatz),
            opt_text(&kunde.strasse),
            opt_text(&kunde.plz),
            opt_text(&kunde.ort),
            opt_text(&kunde.land),
            opt_text(&kunde.ustidnr),
            opt_text(&cut(&kunde.id, 30)),
            opt_date(n.gueltig_bis),
            opt_text(n.einleitung.as_deref().unwrap_or("")),
            opt_text(n.schluss.as_deref().unwrap_or("")),
            Value::Int(c.kleinunternehmer as i64),
            Value::Text(cut(&actor.user, 100)),
        ],
    )
    .await?;
    write_lines(&mut tx, aid, kosten_id, n.projekt_id, &lines_in, &c, super::today()).await?;
    tx.commit().await?;
    Ok(kosten_id)
}

/// Replaces the lines of draft `aid` (EleLa's `kostenpos` of `kosten_id` with them).
async fn write_lines(tx: &mut Tx, aid: i64, kosten_id: i64, projekt_id: Option<i64>, input: &[LineInput], c: &invoice::Company, on: NaiveDate) -> Result<()> {
    let old: Vec<i64> = tx
        .query(&format!("SELECT Kostenpos_ID FROM {POS} WHERE Angebot_ID = ? AND Kostenpos_ID IS NOT NULL"), &[Value::Int(aid)])
        .await?
        .iter()
        .filter_map(|r| r.int("kostenpos_id"))
        .collect();
    tx.execute(&format!("DELETE FROM {POS} WHERE Angebot_ID = ?"), &[Value::Int(aid)]).await?;
    for kp in old {
        crud::delete(tx, "kostenpos", kp).await?;
    }
    for (i, l) in input.iter().enumerate() {
        let nr = i as i64 + 1;
        let name = l.bezeichnung.trim();
        if name.is_empty() {
            return Err(invalid(format!("Position {nr}: Bezeichnung fehlt")));
        }
        invoice::check_len(&format!("Position {nr}: Bezeichnung"), name, 255)?;
        let beschreibung = l.beschreibung.as_deref().unwrap_or("").trim();
        invoice::check_len(&format!("Position {nr}: Beschreibung"), beschreibung, 2000)?;
        let einheit = l.einheit.as_deref().map(|u| u.trim().to_uppercase()).filter(|u| !u.is_empty()).unwrap_or_else(|| "C62".into());
        if !einvoice::valid_unit(&einheit) {
            return Err(invalid(format!("Position {nr}: Einheit „{einheit}“ ist kein UN/ECE-Rec-20-Code (z. B. C62 Stück, HUR Stunde)")));
        }
        let menge = l.menge.round_dp(4);
        let preis = l.einzelpreis.round_dp(4);
        if preis.is_sign_negative() && !preis.is_zero() {
            return Err(invalid(format!("Position {nr}: Einzelpreis ist negativ (für Abzüge eine negative Menge eingeben)")));
        }
        let (kat, satz, ust_id) = invoice::line_vat(tx, l, c, on).await?;
        let stufe = match kat.as_str() {
            "S" => Some(match l.ust_stufe.as_deref().map(str::trim) {
                Some("ermaessigt") | Some("ermäßigt") => sales::LEVEL_REDUCED,
                _ => sales::LEVEL_NORMAL,
            }),
            _ => None,
        };
        let netto = einvoice::round2(menge * preis);
        // EleLa's line (display; the amounts as DOUBLE)
        let mut k = crud::Data::new();
        k.insert("kosten_id".into(), Value::Int(kosten_id));
        k.insert("projekt_id".into(), opt_int(projekt_id));
        k.insert("projektpos_id".into(), opt_int(l.projektpos_id));
        k.insert("bauteilvariante_id".into(), opt_int(l.bauteilvariante_id));
        k.insert("nr".into(), Value::Int(nr));
        k.insert("bezeichnung".into(), Value::Text(cut(name, 100)));
        k.insert("beschreibung".into(), opt_text(beschreibung));
        k.insert("menge".into(), f64_of(menge));
        k.insert("vpreis".into(), f64_of(preis));
        k.insert("vpsum".into(), f64_of(netto));
        let kp = crud::insert(tx, "kostenpos", &k).await?;
        tx.execute_owned(
            &format!(
                "INSERT INTO {POS} (Angebot_ID, Kostenpos_ID, Nr, Bezeichnung, Beschreibung, Menge, Einheit, Einzelpreis, USt_Kategorie, USt_Stufe, USt_Satz, \
                 UstSatz_ID, Netto, BauteilVariante_ID, ProjektPos_ID) VALUES (?, ?, ?, ?, ?, {qty}, ?, {qty}, ?, ?, {pct}, ?, {money}, ?, ?)",
                qty = decimal::param(Scale::Qty),
                pct = decimal::param(Scale::Pct),
                money = decimal::param(Scale::Money)
            ),
            vec![
                Value::Int(aid),
                Value::Int(kp),
                Value::Int(nr),
                Value::Text(name.to_string()),
                opt_text(beschreibung),
                dval(menge),
                Value::Text(einheit),
                dval(preis),
                Value::Text(kat),
                stufe.map(|s| Value::Text(s.into())).unwrap_or(Value::NullOf(ColKind::Text)),
                dval(satz),
                opt_int(ust_id),
                dval(netto),
                opt_int(l.bauteilvariante_id),
                opt_int(l.projektpos_id),
            ],
        )
        .await?;
    }
    Ok(())
}

/// Locked header of a draft (refuses anything else).
async fn locked_draft(tx: &mut Tx, id: i64) -> Result<Row> {
    let h = header(tx, id, true).await?;
    let status = text(&h, "status");
    if status != DRAFT {
        return Err(conflict(format!(
            "Angebot {} ist {status} und nicht mehr änderbar – für Änderungen eine neue Fassung anlegen",
            h.text("nummer").unwrap_or_else(|| id.to_string())
        )));
    }
    Ok(h)
}

/// Changes a draft.
pub async fn update_draft(db: &Db, actor: &Actor, id: i64, p: &DraftPatch) -> Result<()> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    crud::lock_id_param_for(&mut tx, "kostenpos").await?;
    let h = locked_draft(&mut tx, id).await?;
    let aid = h.int("angebot_id").unwrap_or_default();
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::require_company(&mut tx, &ext).await?;
    let mut sets: Vec<String> = Vec::new();
    let mut vals: Vec<Value> = Vec::new();
    let mut k = crud::Data::new();
    if let Some(a) = p.adr_id {
        let kd = invoice::customer(&mut tx, a, &c.party.land).await?;
        invoice::check_customer(&kd)?;
        sets.push("Adr_ID = ?".into());
        vals.push(Value::Int(a));
        k.insert("adr_id".into(), Value::Int(a));
        for (col, v) in [
            ("Kunde_Name", &kd.name),
            ("Kunde_Zusatz", &kd.zusatz),
            ("Kunde_Strasse", &kd.strasse),
            ("Kunde_PLZ", &kd.plz),
            ("Kunde_Ort", &kd.ort),
            ("Kunde_Land", &kd.land),
            ("Kunde_UStIdNr", &kd.ustidnr),
        ] {
            sets.push(format!("{col} = ?"));
            vals.push(opt_text(v));
        }
        sets.push("Kunde_Nr = ?".into());
        vals.push(opt_text(&cut(&kd.id, 30)));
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
    if let Some(g) = p.gueltig_bis {
        if g.is_some_and(|g| g < super::today()) {
            return Err(invalid("„Gültig bis“ liegt in der Vergangenheit"));
        }
        sets.push("Gueltig_Bis = ?".into());
        vals.push(opt_date(g));
        k.insert("dgueltig".into(), opt_date(g));
    }
    let mut projekt_id = h.int("projekt_id");
    if let Some(pid) = p.projekt_id {
        if let Some(pid) = pid {
            invoice::project_name(&mut tx, pid).await?.ok_or_else(|| not_found(format!("Projekt {pid} nicht gefunden")))?;
        }
        projekt_id = pid;
        sets.push("Projekt_ID = ?".into());
        vals.push(opt_int(pid));
        k.insert("projekt_id".into(), opt_int(pid));
    }
    for (col, what, v) in [("Einleitung", "Einleitung", &p.einleitung), ("Schluss", "Schlusstext", &p.schluss)] {
        if let Some(e) = v {
            check_block(what, e.as_deref())?;
            sets.push(format!("{col} = ?"));
            vals.push(opt_text(e.as_deref().unwrap_or("")));
        }
    }
    if let Some(t) = &p.bezeichnung {
        let t = check_title(t)?;
        sets.push("Bezeichnung = ?".into());
        vals.push(Value::Text(t.clone()));
        k.insert("bezeichnung".into(), Value::Text(t));
    }
    if !sets.is_empty() {
        vals.push(Value::Int(aid));
        tx.execute_owned(&format!("UPDATE {TABLE} SET {} WHERE ID = ?", sets.join(", ")), vals).await?;
    }
    if !k.is_empty() {
        crud::update(&mut tx, "kosten", id, &k).await?;
    }
    if let Some(lines) = &p.positionen {
        write_lines(&mut tx, aid, id, projekt_id, lines, &c, super::today()).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Deletes a draft with its lines (also EleLa's rows).
pub async fn delete_draft(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    let h = locked_draft(&mut tx, id).await?;
    let aid = h.int("angebot_id").unwrap_or_default();
    let kps: Vec<i64> =
        tx.query(&format!("SELECT Kostenpos_ID FROM {POS} WHERE Angebot_ID = ?"), &[Value::Int(aid)]).await?.iter().filter_map(|r| r.int("kostenpos_id")).collect();
    tx.execute(&format!("DELETE FROM {POS} WHERE Angebot_ID = ?"), &[Value::Int(aid)]).await?;
    for kp in kps {
        crud::delete(&mut tx, "kostenpos", kp).await?;
    }
    tx.execute(&format!("DELETE FROM {TABLE} WHERE ID = ?"), &[Value::Int(aid)]).await?;
    crud::delete(&mut tx, "kosten", id).await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

/// The data the template `angebot.typ` reads: the invoice data (same layout,
/// same formatting) with the offer's own fields.
fn template_data(doc: &Doc, gueltig_bis: Option<NaiveDate>, schluss: &str, vorgaenger: Option<&str>) -> serde_json::Value {
    let mut v = einvoice::template_data(doc);
    v["titel"] = serde_json::json!(format!("Angebot {}", doc.nummer));
    v["art"] = serde_json::json!("Angebot");
    v["zahlung"] = serde_json::Value::Null;
    v["faellig"] = serde_json::Value::Null;
    v["bezug"] = serde_json::Value::Null;
    v["gueltig_bis"] = serde_json::json!(gueltig_bis.map(einvoice::de_date));
    v["schluss"] = serde_json::json!(schluss.trim());
    v["vorgaenger"] = serde_json::json!(vorgaenger);
    v
}

/// The document of offer header `h` with lines `pos` (`nummer`, `datum` as given).
#[allow(clippy::too_many_arguments)]
fn doc_of(h: &Row, pos: &[OfferLine], c: &invoice::Company, small: bool, datum: NaiveDate, nummer: &str, kunde_nr: String, projekt: Option<String>, set: &Settings) -> Doc {
    Doc {
        art: DocType::Rechnung,
        nummer: nummer.to_string(),
        datum,
        leistung_von: datum,
        leistung_bis: None,
        faellig: None,
        waehrung: "EUR".into(),
        verkaeufer: c.party.clone(),
        banken: c.banken.clone(),
        kaeufer: Party { id: kunde_nr, ..customer_of(h) },
        kleinunternehmer: small,
        positionen: pos.iter().map(OfferLine::to_line).collect(),
        bezug: None,
        projekt,
        einleitung: h.text("einleitung").map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).unwrap_or_else(|| set.intro()),
        angebot: None,
        auftrag: None,
        kontakt: None,
        ansprechpartner: None,
    }
}

/// Number of the previous version (printed as "ersetzt …").
async fn predecessor_number(tx: &mut Tx, h: &Row) -> Result<Option<String>> {
    match h.int("vorgaenger_id") {
        Some(v) => Ok(tx.scalar(&format!("SELECT Nummer FROM {TABLE} WHERE Kosten_ID = ?"), &[Value::Int(v)]).await?.to_text()),
        None => Ok(None),
    }
}

/// Preview of draft `id` as PDF: "ENTWURF" in place of the number and across
/// every page; nothing stored, no number taken. Read-only.
pub async fn preview(db: &Db, store: &Store, id: i64) -> Result<Vec<u8>> {
    preview_as(db, store, id, "").await
}

/// [`preview`] with the clerk the offer would name when `user` finalized it.
pub async fn preview_as(db: &Db, store: &Store, id: i64, user: &str) -> Result<Vec<u8>> {
    ensure(db).await?;
    let clerk = super::clerk::current(db, user, "angebot", id).await?;
    let mut tx = db.begin_read().await?;
    let h = header(&mut tx, id, false).await?;
    if text(&h, "status") != DRAFT {
        return Err(invalid("Die Vorschau gibt es nur für Entwürfe; ein abgeschlossenes Angebot als PDF öffnen"));
    }
    let today = super::today();
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::company(&mut tx, &ext, today, false).await?.ok_or_else(|| super::sales_company::none_on(today))?;
    let set = settings_tx(&mut tx).await?;
    let mut pos = lines(&mut tx, h.int("angebot_id").unwrap_or_default()).await?;
    for l in &mut pos {
        l.netto = einvoice::round2(l.menge * l.einzelpreis);
    }
    let projekt = match h.int("projekt_id").filter(|p| *p > 0) {
        Some(p) => invoice::project_name(&mut tx, p).await?,
        None => None,
    };
    let kunde_nr = customer_no(&mut tx, &h).await?;
    let mut doc = doc_of(&h, &pos, &c, c.kleinunternehmer, today, "ENTWURF", kunde_nr, projekt, &set);
    doc.ansprechpartner = clerk.as_ref().map(super::clerk::line);
    let gueltig = invoice::date(&h, "gueltig_bis").unwrap_or_else(|| today + chrono::Days::new(set.valid_days() as u64));
    let schluss = h.text("schluss").map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).unwrap_or_else(|| set.closing());
    let vorg = predecessor_number(&mut tx, &h).await?;
    let data = template_data(&doc, Some(gueltig), &schluss, vorg.as_deref());
    let logo = invoice::load_logo(&mut tx, c.logo_id).await?;
    drop(tx);
    let template = store.offer_template()?;
    tokio::task::spawn_blocking(move || super::invoicepdf::render_draft(&template, &data, logo.as_ref(), today))
        .await
        .map_err(|e| anyhow!("PDF-Erzeugung abgebrochen: {e}"))?
}

/// The stored PDF of a finalized offer: file name and bytes (SHA-256 checked).
pub async fn pdf(db: &Db, store: &Store, id: i64) -> Result<(String, Vec<u8>)> {
    ensure(db).await?;
    let r = db
        .query_one(&format!("SELECT Nummer, Datei, Sha256 FROM {TABLE} WHERE Kosten_ID = ?"), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Angebot {id} nicht gefunden")))?;
    let rel = r.text("datei").filter(|d| !d.trim().is_empty()).ok_or_else(|| invalid("Ein Entwurf hat noch kein PDF: die Vorschau öffnen oder das Angebot abschließen"))?;
    let path = store.path(rel.trim())?;
    let bytes = tokio::fs::read(&path).await.map_err(|e| not_found(format!("PDF {} nicht lesbar: {e}", path.display())))?;
    let sha = super::datasheets::sha256_hex(&bytes);
    if r.text("sha256").is_some_and(|s| !s.eq_ignore_ascii_case(sha.trim())) {
        return Err(conflict(format!("PDF {} wurde nach dem Abschließen verändert (SHA-256 stimmt nicht)", path.display())));
    }
    Ok((format!("{}.pdf", text(&r, "nummer")), bytes))
}

// ---------------------------------------------------------------------------
// Finalize, status, versions, invoice
// ---------------------------------------------------------------------------

/// Result of finalizing.
#[derive(Debug, Clone, Serialize)]
pub struct Finalized {
    pub id: i64,
    pub nummer: String,
    pub datei: String,
    pub sha256: String,
    pub gueltig_bis: NaiveDate,
    pub summe_brutto: Decimal,
}

/// Finalizes draft `id`: number, validity, VAT rates of today, PDF stored,
/// status `offen` – all or nothing. Runs as its own task (a dropped request
/// cannot stop it between commit and keeping the file).
pub async fn finalize(db: &Db, store: &Store, actor: &Actor, id: i64) -> Result<Finalized> {
    ensure(db).await?;
    let (db, store, actor) = (db.clone(), store.clone(), actor.clone());
    tokio::spawn(async move { crate::db::retry_deadlock(|| finalize_now(&db, &store, &actor, id)).await }).await.map_err(|e| anyhow!("Abschließen abgebrochen: {e}"))?
}

async fn finalize_now(db: &Db, store: &Store, actor: &Actor, id: i64) -> Result<Finalized> {
    let mut tx = db.begin(&actor.user).await?;
    let h = locked_draft(&mut tx, id).await?;
    let aid = h.int("angebot_id").unwrap_or_default();
    let today = super::today();
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::company(&mut tx, &ext, today, true).await?.ok_or_else(|| super::sales_company::none_on(today))?;
    if let Some(f) = &c.fehlt {
        return Err(invalid(f.clone()));
    }
    let small = c.kleinunternehmer;
    let mut pos = lines(&mut tx, aid).await?;
    let problems = checks(&mut tx, &h, &pos).await?;
    if !problems.is_empty() {
        return Err(invalid(format!("Nicht abschließbar: {}", problems.join("; "))));
    }
    // the rates valid today (a draft may be older than a change of rate)
    for l in pos.iter_mut() {
        if small {
            if l.ust_kategorie != "E" || !l.ust_satz.is_zero() {
                return Err(invalid(format!("Position {}: als Kleinunternehmer (§ 19 UStG) nur ohne Umsatzsteuer – Positionen neu speichern", l.nr)));
            }
        } else if l.ust_kategorie == "S" {
            let level = l.ust_stufe.clone().unwrap_or_else(|| sales::LEVEL_NORMAL.to_string());
            let r = sales::vat_rate(&mut tx, "S", &level, today)
                .await?
                .ok_or_else(|| invalid(format!("Kein USt-Satz S/{level} gültig am {}", einvoice::de_date(today))))?;
            l.ust_satz = r.rate;
        } else if l.ust_kategorie == "E" {
            return Err(invalid(format!("Position {}: Kategorie E gibt es nur als Kleinunternehmer – Positionen neu speichern", l.nr)));
        }
        l.netto = einvoice::round2(l.menge * l.einzelpreis);
    }
    let set = settings_tx(&mut tx).await?;
    let fassung = h.int("fassung").unwrap_or(1).max(1);
    let (nummer, stamm) = match (fassung, h.text("stamm_nummer").map(|s| s.trim().to_string()).filter(|s| !s.is_empty())) {
        (1, _) => {
            let n = sales::next_number(&mut tx, DocKind::Offer, today.year()).await?;
            (n.clone(), n)
        }
        (f, Some(s)) => (format!("{s}-{f}"), s),
        (f, None) => return Err(anyhow!("Fassung {f} ohne Stammnummer")),
    };
    invoice::check_doc_number("Angebotsnummer", &nummer)?;
    let gueltig = invoice::date(&h, "gueltig_bis").unwrap_or_else(|| today + chrono::Days::new(set.valid_days() as u64));
    let kunde_nr = customer_no(&mut tx, &h).await?;
    let projekt = match h.int("projekt_id").filter(|p| *p > 0) {
        Some(p) => invoice::project_name(&mut tx, p).await?,
        None => None,
    };
    let mut doc = doc_of(&h, &pos, &c, small, today, &nummer, kunde_nr.clone(), projekt, &set);
    // the clerk (logged-in user) as snapshot, in this transaction
    let clerk = super::clerk::ensure_tx(&mut tx, "angebot", id, actor.person()).await?;
    doc.ansprechpartner = clerk.as_ref().map(super::clerk::line);
    let schluss = h.text("schluss").map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).unwrap_or_else(|| set.closing());
    let vorg = predecessor_number(&mut tx, &h).await?;
    let data = template_data(&doc, Some(gueltig), &schluss, vorg.as_deref());
    let t = einvoice::totals(&doc.positionen, small);
    let logo = invoice::load_logo(&mut tx, c.logo_id).await?;
    let template = store.offer_template()?;
    let pdf = tokio::task::spawn_blocking(move || super::invoicepdf::render_plain(&template, &data, logo.as_ref(), today))
        .await
        .map_err(|e| anyhow!("PDF-Erzeugung abgebrochen: {e}"))??;
    let rel = format!("{SUBDIR}/{}/{nummer}.pdf", today.year());
    let path = store.path(&rel)?;
    let (p2, bytes, n2) = (path.clone(), pdf.clone(), nummer.clone());
    tokio::task::spawn_blocking(move || invoice::write_pdf(&p2, &n2, &bytes)).await.map_err(|e| anyhow!("Schreiben abgebrochen: {e}"))??;
    let written = invoice::Written(Some(path));
    let sha256 = super::datasheets::sha256_hex(&pdf);
    // lines first (still a draft), then the header: from then on the triggers lock both
    for l in &pos {
        tx.execute_owned(
            &format!("UPDATE {POS} SET USt_Satz = {}, Netto = {} WHERE ID = ?", decimal::param(Scale::Pct), decimal::param(Scale::Money)),
            vec![dval(l.ust_satz), dval(l.netto), Value::Int(l.id)],
        )
        .await?;
    }
    tx.execute_owned(
        &format!(
            "UPDATE {TABLE} SET Status = 'offen', Bezeichnung = ?, Nummer = ?, Stamm_Nummer = ?, Datum = ?, Gueltig_Bis = ?, Kunde_Nr = ?, Einleitung = ?, Schluss = ?, \
             Kleinunternehmer = ?, Firma_ID = ?, Summe_Netto = {money}, Summe_USt = {money}, Summe_Brutto = {money}, Datei = ?, Sha256 = ?, \
             Abgeschlossen_Von = ?, Abgeschlossen_Am = ? WHERE ID = ?",
            money = decimal::param(Scale::Money)
        ),
        vec![
            Value::Text(cut(&text(&h, "k_bezeichnung"), 100)),
            Value::Text(nummer.clone()),
            Value::Text(stamm),
            Value::Date(today),
            Value::Date(gueltig),
            opt_text(&cut(&kunde_nr, 30)),
            opt_text(&doc.einleitung),
            opt_text(&schluss),
            Value::Int(small as i64),
            Value::Int(c.id),
            dval(t.netto),
            dval(t.steuer),
            dval(t.brutto),
            Value::Text(rel.clone()),
            Value::Text(sha256.clone()),
            Value::Text(cut(&actor.user, 100)),
            Value::DateTime(crate::db::value::now()),
            Value::Int(aid),
        ],
    )
    .await?;
    // EleLa's mirror: date, validity, net total
    let mut k = crud::Data::new();
    k.insert("dangebot".into(), Value::Date(today));
    k.insert("dgueltig".into(), Value::Date(gueltig));
    k.insert("gpreis".into(), f64_of(t.netto));
    crud::update(&mut tx, "kosten", id, &k).await?;
    tx.commit().await?;
    written.keep();
    tracing::info!("Angebot {nummer} abgeschlossen ({})", actor.user);
    Ok(Finalized { id, nummer, datei: rel, sha256, gueltig_bis: gueltig, summe_brutto: t.brutto })
}

/// Sets the status: `offen` finalizes a draft (see [`finalize`]) or takes back
/// an acceptance/rejection; `angenommen`, `abgelehnt` only after finalizing.
///
/// Accepting a version that a finalized newer one replaces needs
/// `trotz_ersetzt` (see [`superseded`]).
pub async fn set_status(db: &Db, store: Option<&Store>, actor: &Actor, id: i64, status: &str, trotz_ersetzt: bool) -> Result<Offer> {
    ensure(db).await?;
    let want = status.trim().to_lowercase();
    if want == ACCEPTED {
        check_superseded(&get(db, id).await?, trotz_ersetzt)?;
    }
    let current = {
        let mut tx = db.begin_read().await?;
        text(&header(&mut tx, id, false).await?, "status")
    };
    match (current.as_str(), want.as_str()) {
        (DRAFT, OPEN) => {
            let store = store.ok_or_else(|| conflict("Kein Rechnungsordner eingerichtet: Angebote lassen sich nicht abschließen"))?;
            finalize(db, store, actor, id).await?;
        }
        (DRAFT, _) => return Err(invalid("Ein Entwurf wird erst abgeschlossen (Status offen), dann angenommen oder abgelehnt")),
        (_, s) if [OPEN, ACCEPTED, REJECTED].contains(&s) => {
            let mut tx = db.begin(&actor.user).await?;
            let h = header(&mut tx, id, true).await?;
            if text(&h, "status") == DRAFT {
                return Err(conflict("Das Angebot wurde inzwischen geändert"));
            }
            tx.execute(
                &format!("UPDATE {TABLE} SET Status = ?, Status_Am = ? WHERE ID = ?"),
                &[Value::Text(s.into()), Value::Date(super::today()), Value::Int(h.int("angebot_id").unwrap_or_default())],
            )
            .await?;
            tx.commit().await?;
        }
        (_, s) => return Err(invalid(format!("Unbekannter Status {s} (offen, angenommen, abgelehnt; abgelaufen ergibt sich aus dem Datum)"))),
    }
    get(db, id).await
}

/// A new version of finalized offer `id`: a draft with its customer, texts and
/// lines, numbered `<Stammnummer>-<n>` when finalized. The old version stays.
pub async fn new_version(db: &Db, actor: &Actor, id: i64) -> Result<i64> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    crud::lock_id_param_for(&mut tx, "kosten").await?;
    let h = header(&mut tx, id, true).await?;
    if text(&h, "status") == DRAFT {
        return Err(invalid("Ein Entwurf ist selbst änderbar: keine neue Fassung nötig"));
    }
    let stamm = h.text("stamm_nummer").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("Angebot {id} ohne Stammnummer"))?;
    // all versions of the base number locked before the next version number is
    // taken (two clicks at once; the unique index (Stamm_Nummer, Fassung) backs it)
    tx.query(
        &format!("SELECT ID FROM {TABLE} WHERE Stamm_Nummer = ? ORDER BY ID{}", invoice::lock_suffix(tx.backend)),
        &[Value::Text(stamm.clone())],
    )
    .await?;
    if let Some(d) = tx
        .query_one(&format!("SELECT Kosten_ID FROM {TABLE} WHERE Stamm_Nummer = ? AND Status = 'Entwurf'"), &[Value::Text(stamm.clone())])
        .await?
        .and_then(|r| r.int("kosten_id"))
    {
        return Err(conflict(format!("Zu {stamm} gibt es schon eine neue Fassung im Entwurf (Angebot #{d})")));
    }
    let next = tx.scalar(&format!("SELECT MAX(Fassung) FROM {TABLE} WHERE Stamm_Nummer = ?"), &[Value::Text(stamm.clone())]).await?.as_i64().unwrap_or(1) + 1;
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::require_company(&mut tx, &ext).await?;
    let pos = lines(&mut tx, h.int("angebot_id").unwrap_or_default()).await?;
    let projekt_id = h.int("projekt_id");
    let mut k = crud::Data::new();
    k.insert("bezeichnung".into(), Value::Text(cut(&text(&h, "k_bezeichnung"), 100)));
    k.insert("adr_id".into(), opt_int(h.int("adr_id")));
    k.insert("projekt_id".into(), opt_int(projekt_id));
    let kosten_id = crud::insert(&mut tx, "kosten", &k).await?;
    let aid = invoice::insert(
        &mut tx,
        &format!(
            "INSERT INTO {TABLE} (Kosten_ID, Bezeichnung, Status, Stamm_Nummer, Fassung, Vorgaenger_ID, Adr_ID, Projekt_ID, Kunde_Name, Kunde_Zusatz, Kunde_Strasse, \
             Kunde_PLZ, Kunde_Ort, Kunde_Land, Kunde_UStIdNr, Kunde_Nr, Einleitung, Schluss, Kleinunternehmer, Erstellt_Von) \
             VALUES (?, ?, 'Entwurf', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        ),
        vec![
            Value::Int(kosten_id),
            Value::Text(cut(&text(&h, "k_bezeichnung"), 100)),
            Value::Text(stamm),
            Value::Int(next),
            Value::Int(id),
            opt_int(h.int("adr_id")),
            opt_int(projekt_id),
            opt_text(&text(&h, "kunde_name")),
            opt_text(&text(&h, "kunde_zusatz")),
            opt_text(&text(&h, "kunde_strasse")),
            opt_text(&text(&h, "kunde_plz")),
            opt_text(&text(&h, "kunde_ort")),
            opt_text(&text(&h, "kunde_land")),
            opt_text(&text(&h, "kunde_ustidnr")),
            opt_text(&text(&h, "kunde_nr")),
            opt_text(&text(&h, "einleitung")),
            opt_text(&text(&h, "schluss")),
            Value::Int(c.kleinunternehmer as i64),
            Value::Text(cut(&actor.user, 100)),
        ],
    )
    .await?;
    // the old lines; a change of small business status takes the new treatment
    let input: Vec<LineInput> = pos
        .iter()
        .map(|l| {
            let mut i = l.to_input();
            if c.kleinunternehmer != (l.ust_kategorie == "E") {
                i.ust_kategorie = None;
            }
            i
        })
        .collect();
    write_lines(&mut tx, aid, kosten_id, projekt_id, &input, &c, super::today()).await?;
    tx.commit().await?;
    Ok(kosten_id)
}

/// Offer → invoice: an invoice draft with the offer's customer snapshot, project
/// and all lines, referencing the offer (`Kosten_ID`); an open offer becomes
/// `angenommen`. One transaction with the offer header locked, so two clicks
/// at once make one invoice. A second invoice of the same offer only with
/// `erneut` (cancelled ones do not count); a version replaced by a finalized
/// newer one only with `trotz_ersetzt`. Returns the invoice id.
pub async fn to_invoice(db: &Db, actor: &Actor, id: i64, erneut: bool, trotz_ersetzt: bool) -> Result<i64> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    // FOR UPDATE (SQLite: BEGIN IMMEDIATE holds the write lock)
    let h = header(&mut tx, id, true).await?;
    let o = load(&mut tx, id).await?;
    let nummer = o.nummer.clone().unwrap_or_default();
    match o.status.as_str() {
        DRAFT => return Err(invalid("Ein Entwurf wird erst abgeschlossen, dann zur Rechnung")),
        REJECTED => return Err(invalid(format!("Angebot {nummer} ist abgelehnt: erst den Status ändern"))),
        _ => {}
    }
    check_superseded(&o, trotz_ersetzt)?;
    // checked under the lock: a parallel call waits and then sees the first invoice
    if let Some(r) = tx
        .query_one(
            "SELECT ID, Nummer FROM elager_rechnung WHERE Kosten_ID = ? AND Status <> 'storniert' ORDER BY ID",
            &[Value::Int(id)],
        )
        .await?
    {
        if !erneut {
            return Err(conflict(format!(
                "Zu Angebot {nummer} gibt es schon die Rechnung {} – eine weitere nur nach Rückfrage (erneut: true)",
                r.text("nummer").unwrap_or_else(|| format!("im Entwurf #{}", r.int("id").unwrap_or_default()))
            )));
        }
    }
    let n = invoice::NewDraft {
        adr_id: o.adr_id,
        projekt_id: None,
        projekt_positionen: ProjectLines::Keine,
        leistung_von: None,
        leistung_bis: None,
        positionen: Some(o.positionen.iter().map(OfferLine::to_input).collect()),
        kosten_id: Some(id),
    };
    let ext = invoice::Ext::of_tx(&tx);
    let mut kunde = o.kunde.clone();
    kunde.id = o.kunde_nr.clone().unwrap_or_default();
    let rid = invoice::create_draft_tx(&mut tx, &ext, &n, Some(&kunde)).await?;
    if let (Some(p), true) = (o.projekt_id, ext.projekt) {
        tx.execute("UPDATE elager_rechnung SET Projekt_ID = ? WHERE ID = ?", &[Value::Int(p), Value::Int(rid)]).await?;
    }
    if o.status == OPEN {
        tx.execute(
            &format!("UPDATE {TABLE} SET Status = 'angenommen', Status_Am = ? WHERE ID = ?"),
            &[Value::Date(super::today()), Value::Int(h.int("angebot_id").unwrap_or_default())],
        )
        .await?;
    }
    tx.commit().await?;
    tracing::info!("Angebot {nummer} → Rechnungsentwurf #{rid} ({})", actor.user);
    Ok(rid)
}

// ---------------------------------------------------------------------------
// E-mail
// ---------------------------------------------------------------------------

/// Placeholders of the e-mail template, with what they stand for.
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("anrede", "nur im Text: Anrede des ersten Empfängers, z. B. „Sehr geehrte Frau Muster,“"),
    ("nummer", "Angebotsnummer"),
    ("bezeichnung", "Bezeichnung des Angebots"),
    ("datum", "Angebotsdatum"),
    ("gueltig_bis", "gültig bis"),
    ("betrag", "Gesamtbetrag (brutto)"),
    ("netto", "Summe netto"),
    ("kunde", "Name des Kunden"),
    ("kundennummer", "Kundennummer"),
    ("projekt", "Projekt"),
    ("fassung", "Fassung (1, 2 …)"),
    ("firma", "eigener Firmenname"),
    ("sachbearbeiter", "Name des Sachbearbeiters (angemeldeter Benutzer, Anzeigename)"),
    ("sachbearbeiter_funktion", "Funktion des Sachbearbeiters"),
    ("sachbearbeiter_telefon", "Telefon des Sachbearbeiters"),
    ("sachbearbeiter_email", "E-Mail des Sachbearbeiters"),
];

pub const DEFAULT_SUBJECT: &str = "Angebot {{nummer}}";
pub const DEFAULT_TEXT: &str = "{{anrede}}\n\nvielen Dank für Ihre Anfrage. Anbei erhalten Sie unser Angebot {{nummer}} vom {{datum}} über {{betrag}}. \
Das Angebot gilt bis zum {{gueltig_bis}}.\n\nFür Rückfragen stehen wir Ihnen gern zur Verfügung.\n\nMit freundlichen Grüßen\n{{firma}}";

/// Longest mail text accepted (characters).
pub const MAX_MAIL_TEXT: usize = super::invoice_mail::MAX_TEXT;

fn de_date(d: Option<NaiveDate>) -> String {
    d.map(einvoice::de_date).unwrap_or_default()
}

/// The placeholder values of an offer. A draft has no number, date or validity
/// yet: those placeholders stay as written and are filled when it is sent.
pub fn values(o: &Offer, firma: &str, anrede: &str) -> Vec<(&'static str, String)> {
    let mut v = vec![
        ("anrede", anrede.to_string()),
        ("bezeichnung", o.bezeichnung.clone()),
        ("betrag", super::invoice_mail::de_amount(o.summe_brutto.unwrap_or(o.summen.brutto), "EUR")),
        ("netto", super::invoice_mail::de_amount(o.summe_netto.unwrap_or(o.summen.netto), "EUR")),
        ("kunde", o.kunde.name.clone()),
        ("kundennummer", o.kunde_nr.clone().unwrap_or_default()),
        ("projekt", o.projekt_name.clone().unwrap_or_default()),
        ("fassung", o.fassung.to_string()),
        ("firma", firma.to_string()),
    ];
    if o.status != DRAFT {
        v.push(("nummer", o.nummer.clone().unwrap_or_default()));
        v.push(("datum", de_date(o.datum)));
        v.push(("gueltig_bis", de_date(o.gueltig_bis)));
    }
    v
}

/// The warning when a finalized newer version replaces `o` (None: it is the
/// current version, or the newer one is still a draft). Sending, invoicing or
/// accepting such an offer needs an explicit confirmation.
pub fn superseded(o: &Offer) -> Option<String> {
    let n = o.ersetzt_durch.as_ref().filter(|d| d.status != DRAFT)?;
    Some(format!(
        "Angebot {} ist durch die neuere Fassung {} ersetzt – gilt das wirklich für die alte Fassung? Nur nach ausdrücklicher Rückfrage fortfahren",
        o.nummer.clone().unwrap_or_default(),
        n.nummer.clone().unwrap_or_default()
    ))
}

/// Refuses an action on a superseded offer without the explicit confirmation.
fn check_superseded(o: &Offer, confirmed: bool) -> Result<()> {
    match superseded(o) {
        Some(w) if !confirmed => Err(conflict(format!("{w} (trotz_ersetzt: true)"))),
        _ => Ok(()),
    }
}

/// Why `o` cannot be sent (None: it can; a draft is finalized first).
fn refusal(o: &Offer) -> Option<String> {
    match o.status.as_str() {
        REJECTED => Some(format!("Angebot {} ist abgelehnt und wird nicht versendet", o.nummer.clone().unwrap_or_default())),
        _ => None,
    }
}

/// The send log exists.
async fn log(db: &Db, id: i64) -> Result<Vec<LogEntry>> {
    let konto = if db.schema().await.has_col(LOG, "konto") { ", v.Konto" } else { "" };
    let rows = db
        .query(
            &format!(
                "SELECT v.ID, v.Zeit, v.An, v.Bcc, v.Absender, v.Betreff, v.Message_ID, v.Benutzer, v.Ok, v.Fehler{konto} FROM {LOG} v \
                 JOIN {TABLE} a ON a.ID = v.Angebot_ID WHERE a.Kosten_ID = ? ORDER BY v.Zeit DESC, v.ID DESC"
            ),
            &[Value::Int(id)],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            LogEntry {
                id: r.int("id").unwrap_or_default(),
                art: "Angebot".into(),
                zeit: t("zeit"),
                an: t("an").unwrap_or_default(),
                bcc: t("bcc"),
                absender: t("absender"),
                betreff: t("betreff"),
                message_id: t("message_id"),
                benutzer: t("benutzer"),
                konto: t("konto"),
                ok: r.int("ok").unwrap_or(0) != 0,
                fehler: t("fehler"),
            }
        })
        .collect())
}

/// Per offer (`kosten.ID`): successful sends and the time of the last one.
async fn summary(db: &Db) -> Result<std::collections::HashMap<i64, (i64, Option<String>)>> {
    let mut m = std::collections::HashMap::new();
    for r in db
        .query(&format!("SELECT a.Kosten_ID AS id, COUNT(*) AS n, MAX(v.Zeit) AS zuletzt FROM {LOG} v JOIN {TABLE} a ON a.ID = v.Angebot_ID WHERE v.Ok = 1 GROUP BY a.Kosten_ID"), &[])
        .await?
    {
        if let Some(id) = r.int("id") {
            m.insert(id, (r.int("n").unwrap_or(0), r.text("zuletzt")));
        }
    }
    Ok(m)
}

/// What one attempt writes into the log.
struct Attempt<'a> {
    an: &'a str,
    bcc: Option<&'a str>,
    absender: &'a str,
    betreff: &'a str,
    message_id: Option<&'a str>,
    fehler: Option<&'a str>,
    /// the sending mail account (short name)
    konto: Option<&'a str>,
}

async fn write_log(db: &Db, actor: &Actor, id: i64, a: &Attempt<'_>) -> Result<i64> {
    let mut tx = db.begin(&actor.user).await?;
    let aid = tx
        .scalar(&format!("SELECT ID FROM {TABLE} WHERE Kosten_ID = ?"), &[Value::Int(id)])
        .await?
        .as_i64()
        .ok_or_else(|| not_found(format!("Angebot {id} nicht gefunden")))?;
    let opt = |s: Option<&str>, n: usize| s.map(|s| Value::Text(cut(s, n))).unwrap_or(Value::Null);
    let mut d = crud::Data::new();
    d.insert("angebot_id".into(), Value::Int(aid));
    d.insert("zeit".into(), Value::DateTime(crate::db::value::now()));
    d.insert("an".into(), Value::Text(cut(a.an, 500)));
    d.insert("bcc".into(), opt(a.bcc, 250));
    d.insert("absender".into(), Value::Text(cut(a.absender, 250)));
    d.insert("betreff".into(), Value::Text(cut(a.betreff, 255)));
    d.insert("message_id".into(), opt(a.message_id, 255));
    d.insert("benutzer".into(), Value::Text(cut(&actor.user, 100)));
    d.insert("ok".into(), Value::Int(a.fehler.is_none() as i64));
    d.insert("fehler".into(), opt(a.fehler, 4000));
    if tx.schema.has_col(LOG, "konto") {
        d.insert("konto".into(), opt(a.konto, 32));
    }
    let n = crud::insert(&mut tx, LOG, &d).await?;
    tx.commit().await?;
    Ok(n)
}

/// The send dialog prefilled.
#[derive(Debug, Clone, Serialize)]
pub struct Prepared {
    pub angebot_id: i64,
    pub nummer: Option<String>,
    /// a draft: sending finalizes it first (number, PDF)
    pub entwurf: bool,
    pub an: String,
    /// angebot, allgemein, adresse (adr.EMail) or empty
    pub an_quelle: String,
    pub bcc: Option<String>,
    pub betreff: String,
    pub text: String,
    pub anhang: String,
    pub mail: mail::Status,
    pub versand: Vec<LogEntry>,
    /// the mail stored as draft (`doc_drafts`, v36)
    pub entwuerfe: Vec<super::doc_drafts::Entry>,
    pub schon_versendet: bool,
    /// a finalized newer version exists: sending needs `trotz_ersetzt`
    pub ersetzt_warnung: Option<String>,
    /// the clerk the mail names (stored at finalizing, else the user who sends)
    pub sachbearbeiter: Option<super::clerk::Clerk>,
}

/// Company name, e-mail and the offer defaults valid today.
async fn company_now(db: &Db) -> Result<(String, Option<String>, Settings)> {
    let set = settings(db).await?;
    Ok(match super::sales_company::valid_on(db, super::today()).await? {
        Some(c) => (c.name.clone().unwrap_or_default(), c.email.clone(), set),
        None => (String::new(), None, set),
    })
}

/// Prefilled data of the send dialog.
pub async fn prepare(db: &Db, status: mail::Status, actor: &Actor, id: i64) -> Result<Prepared> {
    let o = get(db, id).await?;
    if let Some(why) = refusal(&o) {
        return Err(invalid(why));
    }
    let (firma, own_mail, set) = company_now(db).await?;
    // BCC: the sending mail account's own address, else the company e-mail
    let bcc = status.bcc.clone().or(own_mail);
    let r = super::address_emails::resolve_rows(db, o.adr_id, super::address_emails::FOR_OFFER).await?;
    let clerk = super::clerk::current(db, actor.person(), "angebot", id).await?;
    let mut vals = values(&o, &firma, &salutation_of(r.rows.first()));
    vals.extend(super::clerk::values(clerk.as_ref()));
    let s = own(&set.mail_betreff).unwrap_or_else(|| DEFAULT_SUBJECT.into());
    let t = super::clerk::drop_empty_lines(&own(&set.mail_text).unwrap_or_else(|| DEFAULT_TEXT.into()), clerk.as_ref());
    // the footer of the organisation, visible and editable in the dialog
    let sig = super::mail_footer::rendered(db, clerk.as_ref()).await?;
    Ok(Prepared {
        angebot_id: id,
        entwuerfe: super::doc_drafts::list(db, "angebot", id).await?,
        nummer: o.nummer.clone(),
        entwurf: o.status == DRAFT,
        an: r.emails.join(", "),
        an_quelle: r.source,
        bcc,
        betreff: render_subject(&s, &vals),
        text: super::mail_footer::append(&render(&t, &vals), sig.as_deref()),
        anhang: match &o.nummer {
            Some(n) => format!("{n}.pdf"),
            None => "{{nummer}}.pdf".into(),
        },
        mail: status,
        schon_versendet: is_unlogged(db, id) || o.versand.iter().any(|e| e.ok),
        ersetzt_warnung: superseded(&o),
        versand: o.versand,
        sachbearbeiter: clerk,
    })
}

/// A send request (GUI dialog, MCP).
#[derive(Debug, Clone, Deserialize, Default)]
pub struct SendRequest {
    /// recipient(s), `,` or `;` separated; empty: the address's
    #[serde(default)]
    pub an: Option<String>,
    /// blind copy to the company's own e-mail (default true)
    #[serde(default)]
    pub bcc: Option<bool>,
    /// empty: from the template; placeholders are filled here too
    #[serde(default)]
    pub betreff: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub confirm: bool,
    /// required when it was already sent successfully
    #[serde(default)]
    pub erneut: bool,
    /// a draft: finalize it first (number, PDF); without it a draft is refused
    #[serde(default)]
    pub abschliessen: bool,
    /// send although a finalized newer version replaces this one
    #[serde(default)]
    pub trotz_ersetzt: bool,
    /// store the mail as draft in the account's Drafts folder instead of
    /// sending it (no `confirm` needed, nothing logged as sent; a draft offer
    /// is finalized all the same with `abschliessen`)
    #[serde(default)]
    pub entwurf: bool,
}

/// Result of a successful send.
#[derive(Debug, Clone, Serialize)]
pub struct Sent {
    pub ok: bool,
    pub nummer: String,
    pub message_id: String,
    pub an: String,
    pub bcc: Option<String>,
    pub anhang: String,
    pub protokoll_id: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnung: Option<String>,
    /// stored as draft in this folder instead of sent (`entwurf`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entwurf_ordner: Option<String>,
}

static UNLOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());
static SENDING: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn key(db: &Db, id: i64) -> String {
    format!("{}#{id}", db.display_url)
}

fn is_unlogged(db: &Db, id: i64) -> bool {
    UNLOGGED.lock().unwrap_or_else(|e| e.into_inner()).contains(&key(db, id))
}

struct SendingGuard(String);

impl SendingGuard {
    fn take(db: &Db, id: i64) -> Result<SendingGuard> {
        let k = key(db, id);
        let mut s = SENDING.lock().unwrap_or_else(|e| e.into_inner());
        if s.contains(&k) {
            return Err(conflict("Dieses Angebot wird gerade versendet: bitte warten"));
        }
        s.push(k.clone());
        Ok(SendingGuard(k))
    }
}

impl Drop for SendingGuard {
    fn drop(&mut self) {
        SENDING.lock().unwrap_or_else(|e| e.into_inner()).retain(|k| *k != self.0);
    }
}

/// Sends offer `id` by e-mail with its stored PDF (a draft is finalized first
/// when `abschliessen` is set, after recipients, BCC, subject and text were
/// checked). Every attempt from the PDF on is logged.
pub async fn send(db: &Db, store: &Store, cfg: Result<mail::Config>, actor: &Actor, id: i64, req: &SendRequest) -> Result<Sent> {
    // a draft is checked later, in the mail app, before it is sent
    if !req.confirm && !req.entwurf {
        return Err(invalid("Versand braucht die ausdrückliche Bestätigung (confirm: true): Empfänger und Text vorher prüfen"));
    }
    ensure(db).await?;
    let mut o = get(db, id).await?;
    if let Some(why) = refusal(&o) {
        return Err(invalid(why));
    }
    check_superseded(&o, req.trotz_ersetzt)?;
    let mut cfg = cfg.map_err(|e| invalid(e.to_string()))?;
    let _guard = SendingGuard::take(db, id)?;
    let draft = o.status == DRAFT;
    if draft && !req.abschliessen {
        return Err(invalid("Ein Entwurf wird vor dem Versand abgeschlossen (Nummer, PDF): abschliessen: true"));
    }
    // finalizing gives the number for good: also for a mail stored as draft only after checking
    if draft && !req.confirm {
        return Err(invalid("Ein Angebot im Entwurf wird dabei abgeschlossen (Nummer, PDF): nur mit ausdrücklicher Bestätigung (confirm: true), Empfänger und Text vorher prüfen"));
    }
    if !draft && (is_unlogged(db, id) || o.versand.iter().any(|e| e.ok)) && !req.erneut && !req.entwurf {
        let prev = o.versand.iter().find(|e| e.ok);
        return Err(conflict(format!(
            "Angebot {} wurde schon {}versendet: erneut senden nur nach Rückfrage (erneut: true)",
            o.nummer.clone().unwrap_or_default(),
            prev.map(|p| format!("am {} an {} ", p.zeit.clone().unwrap_or_default(), p.an)).unwrap_or_default()
        )));
    }
    // everything that can be checked is checked before a draft is finalized for good
    let resolved = super::address_emails::resolve_rows(db, o.adr_id, super::address_emails::FOR_OFFER).await?;
    let given = req.an.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let an_text = match given {
        Some(a) => a.to_string(),
        None => resolved.emails.join(", "),
    };
    let to = mail::mailboxes(&an_text).map_err(|e| invalid(format!("Empfänger: {e}")))?;
    if to.is_empty() {
        return Err(invalid("Kein Empfänger: E-Mail-Adresse eintragen (bei der Adresse unter E-Mail-Adressen oder im Dialog)"));
    }
    let anrede = match given {
        None => salutation_of(resolved.rows.first()),
        Some(_) => salutation_of(resolved.first_contact(to[0].email.as_ref())),
    };
    let an_text = to.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", ");
    let (firma, own_mail, set) = company_now(db).await?;
    let bcc = super::invoice_mail::document_bcc(&cfg, req.bcc.unwrap_or(true), own_mail)?;
    let bcc_text = (!bcc.is_empty()).then(|| bcc.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", "));
    let subject_tpl = match req.betreff.as_deref().map(str::trim) {
        None => own(&set.mail_betreff).unwrap_or_else(|| DEFAULT_SUBJECT.into()),
        Some("") => return Err(invalid("Betreff ist leer")),
        Some(b) => b.to_string(),
    };
    // the clerk as it will be stored at finalizing (a finalized offer keeps its
    // own; one finalized before v45 gets none stored: its PDF names nobody)
    let clerk = match draft {
        true => super::clerk::of_user(db, actor.person()).await?,
        false => super::clerk::current(db, actor.person(), "angebot", id).await?,
    };
    // the clerk's address only if it passes the profile rule (else a note)
    let (reply, reply_note) = super::clerk::checked_reply_to(db, clerk.as_ref(), &cfg.sender).await?;
    if reply.is_some() {
        cfg.reply_to = reply;
    }
    let footer = super::mail_footer::rendered(db, clerk.as_ref()).await?;
    // the text is rendered first and the (already rendered) footer added
    // afterwards: a value in the footer that looks like a placeholder stays
    let (text_tpl, given) = match req.text.as_deref() {
        // the template; the footer below it (the dialog shows both)
        None => (super::clerk::drop_empty_lines(&own(&set.mail_text).unwrap_or_else(|| DEFAULT_TEXT.into()), clerk.as_ref()), false),
        Some(t) if t.trim().is_empty() => return Err(invalid("Text ist leer")),
        Some(t) => (t.to_string(), true),
    };
    let rendered = |o: &Offer| -> Result<(String, String)> {
        let mut vals = values(o, &firma, &anrede);
        vals.extend(super::clerk::values(clerk.as_ref()));
        let body = render(&text_tpl, &vals);
        let t = match given {
            false => super::mail_footer::append(&body, footer.as_deref()),
            // the footer goes under every mail: added unless the text has it (or its own)
            true => super::mail_footer::ensure(&body, footer.as_deref()),
        };
        let b = render_subject(&subject_tpl, &vals);
        if t.chars().count() > MAX_MAIL_TEXT {
            return Err(invalid(format!("Text: höchstens {MAX_MAIL_TEXT} Zeichen")));
        }
        // a number, a date and a validity date are at most 40 + 10 + 10 characters
        let margin = if o.status == DRAFT { 60 } else { 0 };
        if b.chars().count() + margin > 255 {
            return Err(invalid("Betreff: höchstens 255 Zeichen (mit Nummer und Datum)"));
        }
        Ok((b, t))
    };
    rendered(&o)?;
    if draft {
        finalize(db, store, actor, id).await?;
        o = get(db, id).await?;
    }
    let (betreff, text_out) = rendered(&o)?;
    let nummer = o.nummer.clone().unwrap_or_default();
    let absender = cfg.sender.to_string();
    let (name, bytes) = match pdf(db, store, id).await {
        Ok(p) => p,
        Err(e) if req.entwurf => return Err(e),
        Err(e) => {
            let msg = e.to_string();
            let a = Attempt { an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: None, fehler: Some(&msg), konto: cfg.konto.as_deref() };
            if let Err(le) = write_log(db, actor, id, &a).await {
                tracing::error!("Versandprotokoll zu Angebot #{id} nicht geschrieben: {le}");
            }
            return Err(e);
        }
    };
    let out = mail::Outgoing {
        to,
        bcc,
        subject: betreff.clone(),
        body: text_out,
        attachments: vec![mail::Attachment { name: name.clone(), content_type: "application/pdf".into(), bytes }],
    };
    if req.entwurf {
        let info = super::doc_drafts::Info { an: an_text.clone(), bcc: bcc_text.clone(), absender, betreff, ..Default::default() };
        let d = super::doc_drafts::store(db, &cfg, actor, "angebot", id, None, &out, &info).await?;
        return Ok(Sent { ok: true, nummer, message_id: d.message_id, an: an_text, bcc: bcc_text, anhang: name, protokoll_id: 0, warnung: reply_note, entwurf_ordner: Some(d.ordner) });
    }
    match mail::send_message(&cfg, &out).await {
        Ok((mid, copy)) => {
            tracing::info!("Angebot {nummer} per E-Mail an {an_text} versendet von {} ({mid})", actor.user);
            let a = Attempt { an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: Some(&mid), fehler: None, konto: cfg.konto.as_deref() };
            let (log_id, warnung) = match write_log(db, actor, id, &a).await {
                Ok(l) => (l, None),
                Err(e) => {
                    tracing::error!("Versandprotokoll zu Angebot #{id} ({mid}) nicht geschrieben: {e}");
                    let k = key(db, id);
                    let mut v = UNLOGGED.lock().unwrap_or_else(|e| e.into_inner());
                    if !v.contains(&k) {
                        v.push(k);
                    }
                    (0, Some(format!("Die E-Mail wurde versendet (Message-ID {mid}), das Versandprotokoll ließ sich aber nicht schreiben: {e}")))
                }
            };
            // the copy into the account's IMAP folder Gesendet: after the log, in the background
            // and into the project's mail folder (`crate::projectmail`)
            if let Some(c) = copy {
                c.spawn_for(o.projekt_id.into_iter().collect(), "angebot", id);
            }
            Ok(Sent { ok: true, nummer, message_id: mid, an: an_text, bcc: bcc_text, anhang: name, protokoll_id: log_id, warnung: super::invoice_mail::join_notes(warnung, reply_note), entwurf_ordner: None })
        }
        Err(e) => {
            let msg = e.to_string();
            let a = Attempt { an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: None, fehler: Some(&msg), konto: cfg.konto.as_deref() };
            if let Err(le) = write_log(db, actor, id, &a).await {
                tracing::error!("Versandprotokoll zu Angebot #{id} nicht geschrieben: {le}");
            }
            Err(conflict(msg))
        }
    }
}

/// The mail app sent the stored draft `r` of an offer: its send log gets the
/// row the dialog would have written. Returns the project and warnings.
pub async fn log_from_draft(db: &Db, actor: &Actor, r: &super::doc_drafts::Row, sent: &super::doc_drafts::SentInfo) -> Result<(Vec<i64>, Vec<String>)> {
    let o = get(db, r.beleg_id).await?;
    let a = Attempt { an: &sent.an, bcc: sent.bcc.as_deref(), absender: &sent.absender, betreff: &sent.betreff, message_id: Some(&sent.message_id), fehler: None, konto: sent.konto.as_deref() };
    tracing::info!("Angebot {} aus der Mail-App versendet ({}) von {}", o.nummer.clone().unwrap_or_default(), sent.message_id, actor.user);
    let mut warn = Vec::new();
    if let Err(e) = write_log(db, actor, r.beleg_id, &a).await {
        tracing::error!("Versandprotokoll zu Angebot #{} ({}) nicht geschrieben: {e}", r.beleg_id, sent.message_id);
        let k = key(db, r.beleg_id);
        let mut v = UNLOGGED.lock().unwrap_or_else(|e| e.into_inner());
        if !v.contains(&k) {
            v.push(k);
        }
        warn.push(format!("Versendet, das Versandprotokoll des Angebots ließ sich aber nicht schreiben: {e}"));
    }
    Ok((o.projekt_id.into_iter().collect(), warn))
}

#[cfg(test)]
#[path = "offer_tests.rs"]
pub(crate) mod tests;
