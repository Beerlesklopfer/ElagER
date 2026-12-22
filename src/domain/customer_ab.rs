// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Order confirmations to customers (Auftragsbestätigung, AB): the document
//! between offer (`domain::offer`) and invoice (`domain::invoice`). Tables and
//! lock triggers: `db::ddl_ab` (DDL v50). Not to be mixed up with the order
//! confirmations of suppliers (`domain::orderconf`, incoming).
//!
//! * Draft (`Entwurf`): from an offer with one click ([`from_offer`]: lines,
//!   prices and texts taken over, each line remembers its offer line), or
//!   free / from a project like an invoice ([`create`]: device, BOM or no
//!   lines). Customer snapshot, the customer's order number and date, a
//!   delivery date for the whole order or per line, a down payment (amount
//!   or percent of the gross total), the number of devices built from the
//!   project's BOM. Freely changeable and deletable.
//! * Confirm ([`confirm`], also implicitly before the first e-mail): number
//!   `AB<Jahr>-<NNNN>` (own gap-free range, kind `Auftragsbestätigung`, the
//!   code path of `sales::next_number`), date today, VAT rates valid today,
//!   the down payment fixed as amount, the clerk as snapshot, the PDF
//!   (template `auftragsbestaetigung.typ`, plain PDF, no e-invoice) stored
//!   read-only under `auftragsbestaetigungen/<Jahr>/<Nummer>.pdf` in the
//!   invoice folder with its SHA-256, and the material reserved. An open
//!   offer it comes from becomes `angenommen`. All or nothing.
//! * After that only the status changes: bestaetigt → berechnet (an invoice
//!   made from it, [`to_invoice`]) or storniert ([`cancel`]). A changed order
//!   is a new AB. An AB is no accounting document: nothing is booked.
//! * Deviations from the offer (quantity, price, a substitute article, lines
//!   added or dropped) are computed against the offer lines (locked since the
//!   offer was finalized) and shown in the GUI and on the PDF.
//! * Material: the variant lines (pieces) and, with `Fertigung_Menge`, the
//!   project's BOM times that number are claimed in
//!   `elager_kundenab_reservierung` when the AB is confirmed; the claims end
//!   when it is invoiced or cancelled. What is missing is computed live
//!   (stock less the claims made before, first come first served) and can be
//!   put on the order list on request ([`order_missing`]).
//! * E-mail like offers: template with placeholders, recipients by purpose
//!   (angebot → allgemein → `adr.EMail`), the mail account for offers,
//!   personal sender and clerk rules of v45, the footer, BCC to the company,
//!   send log `elager_kundenab_versand` (append-only, also failures).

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
use std::collections::BTreeMap;
use std::sync::Mutex;

pub use crate::db::ddl_ab::{INVOICES, LOG, POS, RESERVATIONS, SETTINGS, TABLE};

pub const DRAFT: &str = "Entwurf";
pub const CONFIRMED: &str = "bestaetigt";
pub const INVOICED: &str = "berechnet";
pub const CANCELLED: &str = "storniert";

/// Folder of the stored PDFs inside the invoice folder.
pub const SUBDIR: &str = "auftragsbestaetigungen";

/// Kind of document in project mail folders (`elager_mail_ablage.Beleg`).
pub const BELEG: &str = "kundenab";

pub const DEFAULT_INTRO: &str = "Vielen Dank für Ihren Auftrag. Wir bestätigen Ihnen die Bestellung wie folgt:";
pub const DEFAULT_CLOSING: &str = "Bitte prüfen Sie die Auftragsbestätigung. Weicht sie von Ihrer Bestellung ab, geben Sie uns bitte umgehend Bescheid.";

/// Longest intro/closing text (characters).
const MAX_TEXT_BLOCK: usize = 2000;

/// Units counted in pieces: only such lines claim stock.
const PIECE_UNITS: &[&str] = &["C62", "H87"];

/// The tables exist (v50 and what it needs).
pub fn available(schema: &crate::db::Schema) -> bool {
    [TABLE, POS, LOG, SETTINGS, RESERVATIONS, INVOICES, "elager_nummernkreis", "elager_firma", "elager_rechnung"].iter().all(|t| schema.has_table(t))
}

async fn ensure(db: &Db) -> Result<()> {
    match available(&*db.schema().await) {
        true => Ok(()),
        false => Err(invalid("Auftragsbestätigungen brauchen die ElagER-Erweiterung v50 (ElagER einmal mit beschreibbarer Datenbank starten)")),
    }
}

// ---------------------------------------------------------------------------
// Defaults (Einstellungen → Betrieb)
// ---------------------------------------------------------------------------

/// Defaults of new order confirmations (`elager_kundenab_vorgabe`, one row).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Settings {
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
    let r = tx.query_one(&format!("SELECT Einleitung, Schluss, Mail_Betreff, Mail_Text FROM {SETTINGS} ORDER BY ID LIMIT 1"), &[]).await?;
    Ok(match r {
        None => Settings::default(),
        Some(r) => {
            let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            Settings { einleitung: t("einleitung"), schluss: t("schluss"), mail_betreff: t("mail_betreff"), mail_text: t("mail_text") }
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

/// How a line differs from the offer line it was taken from.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Deviation {
    /// menge, preis, artikel (another variant or name), neu (no offer line)
    pub art: Vec<String>,
    pub angebot_menge: Option<Decimal>,
    pub angebot_einzelpreis: Option<Decimal>,
    pub angebot_bezeichnung: Option<String>,
    /// the text printed under the line
    pub text: String,
}

/// A line as stored.
#[derive(Debug, Clone, Serialize)]
pub struct AbLine {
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
    /// the offer line it was taken from (`elager_angebotpos.ID`)
    pub angebotpos_id: Option<i64>,
    pub liefertermin: Option<NaiveDate>,
    /// against the offer (None: as offered, or no offer)
    pub abweichung: Option<Deviation>,
}

impl AbLine {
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

    /// The line as input of an invoice draft.
    fn to_invoice_input(&self) -> LineInput {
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

/// A line of a draft as entered (prices net); like an invoice line plus the
/// delivery date and the offer line.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AbLineInput {
    pub bezeichnung: String,
    #[serde(default)]
    pub beschreibung: Option<String>,
    pub menge: Decimal,
    #[serde(default)]
    pub einheit: Option<String>,
    pub einzelpreis: Decimal,
    #[serde(default)]
    pub ust_kategorie: Option<String>,
    #[serde(default)]
    pub ust_stufe: Option<String>,
    #[serde(default)]
    pub bauteilvariante_id: Option<i64>,
    #[serde(default)]
    pub projektpos_id: Option<i64>,
    /// the offer line it comes from (keeps the comparison with the offer)
    #[serde(default)]
    pub angebotpos_id: Option<i64>,
    #[serde(default)]
    pub liefertermin: Option<NaiveDate>,
}

impl AbLineInput {
    fn of(l: &LineInput) -> AbLineInput {
        AbLineInput {
            bezeichnung: l.bezeichnung.clone(),
            beschreibung: l.beschreibung.clone(),
            menge: l.menge,
            einheit: l.einheit.clone(),
            einzelpreis: l.einzelpreis,
            ust_kategorie: l.ust_kategorie.clone(),
            ust_stufe: l.ust_stufe.clone(),
            bauteilvariante_id: l.bauteilvariante_id,
            projektpos_id: l.projektpos_id,
            angebotpos_id: None,
            liefertermin: None,
        }
    }

    fn line(&self) -> LineInput {
        LineInput {
            anlage_id: None,
            bezeichnung: self.bezeichnung.clone(),
            beschreibung: self.beschreibung.clone(),
            menge: self.menge,
            einheit: self.einheit.clone(),
            einzelpreis: self.einzelpreis,
            ust_kategorie: self.ust_kategorie.clone(),
            ust_stufe: self.ust_stufe.clone(),
            bauteilvariante_id: self.bauteilvariante_id,
            projektpos_id: self.projektpos_id,
        }
    }
}

/// An invoice made from the AB.
#[derive(Debug, Clone, Serialize)]
pub struct DocRef {
    pub id: i64,
    pub nummer: Option<String>,
    pub status: String,
}

/// One claim on the stock (`elager_kundenab_reservierung`).
#[derive(Debug, Clone, Serialize)]
pub struct Reservation {
    pub id: i64,
    pub variante_id: i64,
    pub bezeichnung: String,
    pub menge: Decimal,
    /// position | stueckliste
    pub quelle: String,
    /// aktiv | aufgeloest
    pub status: String,
    pub aufgeloest_am: Option<String>,
    pub grund: Option<String>,
}

/// An order confirmation with its lines, as GUI and AI see it.
#[derive(Debug, Clone, Serialize)]
pub struct CustomerAb {
    pub id: i64,
    pub nummer: Option<String>,
    pub bezeichnung: String,
    /// Entwurf, bestaetigt, berechnet, storniert
    pub status: String,
    /// sent successfully at least once
    pub versendet: bool,
    pub datum: Option<NaiveDate>,
    pub status_am: Option<NaiveDate>,
    pub storno_grund: Option<String>,
    /// the offer (`kosten.ID`) and its number
    pub angebot_id: Option<i64>,
    pub angebot_nummer: Option<String>,
    pub adr_id: Option<i64>,
    pub kunde: Party,
    pub kunde_nr: Option<String>,
    pub kunde_bestellnr: Option<String>,
    pub kunde_bestelldatum: Option<NaiveDate>,
    pub projekt_id: Option<i64>,
    pub projekt_name: Option<String>,
    pub liefertermin: Option<NaiveDate>,
    /// betrag | prozent
    pub anzahlung_art: Option<String>,
    pub anzahlung_wert: Option<Decimal>,
    /// the gross down payment (stored when confirmed; drafts: as it would be now)
    pub anzahlung_betrag: Option<Decimal>,
    /// devices built from the project's BOM (material)
    pub fertigung_menge: Option<Decimal>,
    pub einleitung: Option<String>,
    pub einleitung_standard: String,
    pub schluss: Option<String>,
    pub schluss_standard: String,
    pub kleinunternehmer: bool,
    pub summe_netto: Option<Decimal>,
    pub summe_ust: Option<Decimal>,
    pub summe_brutto: Option<Decimal>,
    pub summen: einvoice::Totals,
    pub datei: Option<String>,
    pub sha256: Option<String>,
    pub erstellt_von: Option<String>,
    pub abgeschlossen_von: Option<String>,
    pub abgeschlossen_am: Option<String>,
    /// the clerk stored when confirmed
    pub sachbearbeiter: Option<super::clerk::Clerk>,
    pub positionen: Vec<AbLine>,
    /// some line differs from the offer
    pub abweichungen: bool,
    /// offer lines not taken over ("Pos. 3 Kabel")
    pub entfallen: Vec<String>,
    /// drafts: what still prevents confirming (empty: ready)
    pub pruefung: Vec<String>,
    /// invoices made from it
    pub rechnungen: Vec<DocRef>,
    /// material claimed when confirmed
    pub reservierungen: Vec<Reservation>,
    /// e-mail send log, newest first
    pub versand: Vec<LogEntry>,
}

fn header_sql(b: crate::db::Backend) -> String {
    format!(
        "SELECT ID, Status, Nummer, Datum, Bezeichnung, Angebot_ID, Adr_ID, Projekt_ID, Kunde_Name, Kunde_Zusatz, Kunde_Strasse, Kunde_PLZ, Kunde_Ort, \
         Kunde_Land, Kunde_UStIdNr, Kunde_Nr, Kunde_Bestellnr, Kunde_Bestelldatum, Liefertermin, Anzahlung_Art, {}, {}, {}, Einleitung, Schluss, \
         Kleinunternehmer, Firma_ID, {}, {}, {}, Datei, Sha256, Bearbeiter_ID, Bearbeiter, Bearbeiter_Name, Bearbeiter_Funktion, Bearbeiter_Telefon, \
         Bearbeiter_Email, Erstellt_Von, Abgeschlossen_Von, Abgeschlossen_Am, Status_Am, Storno_Grund FROM {TABLE}",
        dcol(b, "Anzahlung_Wert"),
        dcol(b, "Anzahlung_Betrag"),
        dcol(b, "Fertigung_Menge"),
        dcol(b, "Summe_Netto"),
        dcol(b, "Summe_USt"),
        dcol(b, "Summe_Brutto"),
    )
}

/// Header of AB `id`; `lock`: FOR UPDATE.
async fn header(tx: &mut Tx, id: i64, lock: bool) -> Result<Row> {
    let sql = format!("{} WHERE ID = ?{}", header_sql(tx.backend), if lock { invoice::lock_suffix(tx.backend) } else { "" });
    tx.query_one(&sql, &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Auftragsbestätigung {id} nicht gefunden")))
}

async fn lines(tx: &mut Tx, id: i64) -> Result<Vec<AbLine>> {
    let b = tx.backend;
    let sql = format!(
        "SELECT ID, Nr, Bezeichnung, Beschreibung, {}, Einheit, {}, USt_Kategorie, USt_Stufe, {}, {}, BauteilVariante_ID, ProjektPos_ID, \
         Angebotpos_ID, Liefertermin FROM {POS} WHERE KundenAB_ID = ? ORDER BY Nr, ID",
        dcol(b, "Menge"),
        dcol(b, "Einzelpreis"),
        dcol(b, "USt_Satz"),
        dcol(b, "Netto")
    );
    tx.query(&sql, &[Value::Int(id)])
        .await?
        .iter()
        .map(|r| {
            Ok(AbLine {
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
                angebotpos_id: r.int("angebotpos_id"),
                liefertermin: invoice::date(r, "liefertermin"),
                abweichung: None,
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

fn opt_t(r: &Row, k: &str) -> Option<String> {
    r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Customer number: the stored one, else the address's.
async fn customer_no(tx: &mut Tx, h: &Row) -> Result<String> {
    match opt_t(h, "kunde_nr") {
        Some(k) => Ok(k),
        None => invoice::customer_number(tx, h.int("adr_id")).await,
    }
}

/// A line of the offer, to compare with.
#[derive(Debug, Clone)]
struct OfferLine {
    id: i64,
    nr: i64,
    bezeichnung: String,
    menge: Decimal,
    einzelpreis: Decimal,
    variante: Option<i64>,
}

/// Number and lines of offer `kosten_id` (None: no such offer).
async fn offer_lines(tx: &mut Tx, kosten_id: i64) -> Result<Option<(String, Vec<OfferLine>)>> {
    if !tx.schema.has_table(super::offer::TABLE) {
        return Ok(None);
    }
    let Some(h) = tx.query_one(&format!("SELECT ID, Nummer FROM {} WHERE Kosten_ID = ?", super::offer::TABLE), &[Value::Int(kosten_id)]).await? else {
        return Ok(None);
    };
    let b = tx.backend;
    let rows = tx
        .query(
            &format!(
                "SELECT ID, Nr, Bezeichnung, {}, {}, BauteilVariante_ID FROM {} WHERE Angebot_ID = ? ORDER BY Nr, ID",
                dcol(b, "Menge"),
                dcol(b, "Einzelpreis"),
                super::offer::POS
            ),
            &[Value::Int(h.int("id").unwrap_or_default())],
        )
        .await?;
    let mut out = Vec::new();
    for r in rows {
        out.push(OfferLine {
            id: r.int("id").unwrap_or_default(),
            nr: r.int("nr").unwrap_or_default(),
            bezeichnung: text(&r, "bezeichnung"),
            menge: dec(&r, "menge")?.unwrap_or_default().round_dp(4),
            einzelpreis: dec(&r, "einzelpreis")?.unwrap_or_default().round_dp(4),
            variante: r.int("bauteilvariante_id"),
        });
    }
    Ok(Some((text(&h, "nummer"), out)))
}

/// A quantity the German way (1,5).
pub(crate) fn de_qty(d: Decimal) -> String {
    d.normalize().to_string().replace('.', ",")
}

/// Compares the AB lines with the offer lines: marks each deviating line and
/// returns the offer lines not taken over.
fn compare(pos: &mut [AbLine], offer: &[OfferLine]) -> Vec<String> {
    for l in pos.iter_mut() {
        l.abweichung = match l.angebotpos_id.and_then(|o| offer.iter().find(|x| x.id == o)) {
            None => Some(Deviation {
                art: vec!["neu".into()],
                angebot_menge: None,
                angebot_einzelpreis: None,
                angebot_bezeichnung: None,
                text: "neue Position (nicht im Angebot)".into(),
            }),
            Some(o) => {
                let mut art = Vec::new();
                let mut parts = Vec::new();
                if o.menge != l.menge {
                    art.push("menge".to_string());
                    parts.push(format!("Menge {} statt {}", de_qty(l.menge), de_qty(o.menge)));
                }
                if o.einzelpreis != l.einzelpreis {
                    art.push("preis".to_string());
                    parts.push(format!(
                        "Einzelpreis {} statt {}",
                        super::invoice_mail::de_amount(l.einzelpreis, "EUR"),
                        super::invoice_mail::de_amount(o.einzelpreis, "EUR")
                    ));
                }
                if o.variante != l.bauteilvariante_id || o.bezeichnung.trim() != l.bezeichnung.trim() {
                    art.push("artikel".to_string());
                    parts.push(format!("Ersatz für „{}“", o.bezeichnung.trim()));
                }
                (!art.is_empty()).then(|| Deviation {
                    art,
                    angebot_menge: Some(o.menge),
                    angebot_einzelpreis: Some(o.einzelpreis),
                    angebot_bezeichnung: Some(o.bezeichnung.clone()),
                    text: parts.join(", "),
                })
            }
        };
    }
    offer
        .iter()
        .filter(|o| !pos.iter().any(|l| l.angebotpos_id == Some(o.id)))
        .map(|o| format!("Pos. {} {}", o.nr, o.bezeichnung.trim()))
        .collect()
}

/// The gross down payment of `art`/`wert` on a gross total.
pub fn down_payment(art: Option<&str>, wert: Option<Decimal>, brutto: Decimal) -> Option<Decimal> {
    let w = wert?;
    match art? {
        "betrag" => Some(w.round_dp(2)),
        "prozent" => Some(einvoice::round2(brutto * w / Decimal::ONE_HUNDRED)),
        _ => None,
    }
}

/// The sentence printed about the down payment.
fn down_payment_text(art: Option<&str>, wert: Option<Decimal>, betrag: Option<Decimal>) -> Option<String> {
    let b = betrag.filter(|b| !b.is_zero())?;
    let amount = super::invoice_mail::de_amount(b, "EUR");
    Some(match art {
        Some("prozent") => format!(
            "Wir bitten um eine Anzahlung von {amount} ({} % des Gesamtbetrags) nach Erhalt dieser Auftragsbestätigung; sie wird mit der Schlussrechnung verrechnet.",
            de_qty(wert.unwrap_or_default())
        ),
        _ => format!("Wir bitten um eine Anzahlung von {amount} nach Erhalt dieser Auftragsbestätigung; sie wird mit der Schlussrechnung verrechnet."),
    })
}

fn clerk_of(h: &Row) -> Option<super::clerk::Clerk> {
    let name = opt_t(h, "bearbeiter_name")?;
    Some(super::clerk::Clerk {
        benutzer_id: h.int("bearbeiter_id"),
        benutzer: opt_t(h, "bearbeiter"),
        name,
        funktion: opt_t(h, "bearbeiter_funktion"),
        telefon: opt_t(h, "bearbeiter_telefon"),
        email: opt_t(h, "bearbeiter_email"),
    })
}

/// An AB with lines, totals, deviations, invoices, reservations and (drafts) the checks.
pub async fn get(db: &Db, id: i64) -> Result<CustomerAb> {
    ensure(db).await?;
    let mut tx = db.begin_read().await?;
    let mut o = load(&mut tx, id).await?;
    drop(tx);
    if o.status != DRAFT {
        o.versand = log(db, id).await?;
        o.versendet = o.versand.iter().any(|e| e.ok) || is_unlogged(db, id);
    }
    Ok(o)
}

async fn load(tx: &mut Tx, id: i64) -> Result<CustomerAb> {
    let h = header(tx, id, false).await?;
    let mut pos = lines(tx, id).await?;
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
    }
    let angebot_id = h.int("angebot_id").filter(|k| *k > 0);
    let (angebot_nummer, entfallen) = match angebot_id {
        Some(k) => match offer_lines(tx, k).await? {
            Some((nr, ol)) => {
                let e = compare(&mut pos, &ol);
                (Some(nr).filter(|n| !n.is_empty()), e)
            }
            None => (None, Vec::new()),
        },
        None => (None, Vec::new()),
    };
    let summen = einvoice::totals(&pos.iter().map(AbLine::to_line).collect::<Vec<_>>(), kleinunternehmer);
    let anzahlung_art = opt_t(&h, "anzahlung_art");
    let anzahlung_wert = dec(&h, "anzahlung_wert")?;
    let anzahlung_betrag = match draft {
        true => down_payment(anzahlung_art.as_deref(), anzahlung_wert, summen.brutto),
        false => dec(&h, "anzahlung_betrag")?,
    };
    if draft {
        pruefung.extend(checks(tx, &h, &pos, anzahlung_betrag, summen.brutto).await?);
    }
    let projekt_id = h.int("projekt_id").filter(|p| *p > 0);
    let projekt_name = match projekt_id {
        Some(p) => invoice::project_name(tx, p).await?,
        None => None,
    };
    let rechnungen = tx
        .query(
            &format!("SELECT r.ID, r.Nummer, r.Status FROM {INVOICES} l JOIN elager_rechnung r ON r.ID = l.Rechnung_ID WHERE l.KundenAB_ID = ? ORDER BY r.ID"),
            &[Value::Int(id)],
        )
        .await?
        .iter()
        .map(|r| DocRef { id: r.int("id").unwrap_or_default(), nummer: r.text("nummer"), status: text(r, "status") })
        .collect();
    let reservierungen = reservations(tx, id).await?;
    let kunde_nr = Some(customer_no(tx, &h).await?).filter(|k| !k.is_empty());
    Ok(CustomerAb {
        id,
        nummer: h.text("nummer"),
        bezeichnung: text(&h, "bezeichnung"),
        status,
        versendet: false,
        datum: invoice::date(&h, "datum"),
        status_am: invoice::date(&h, "status_am"),
        storno_grund: opt_t(&h, "storno_grund"),
        angebot_id,
        angebot_nummer,
        adr_id: h.int("adr_id"),
        kunde: customer_of(&h),
        kunde_nr,
        kunde_bestellnr: opt_t(&h, "kunde_bestellnr"),
        kunde_bestelldatum: invoice::date(&h, "kunde_bestelldatum"),
        projekt_id,
        projekt_name,
        liefertermin: invoice::date(&h, "liefertermin"),
        anzahlung_art,
        anzahlung_wert,
        anzahlung_betrag,
        fertigung_menge: dec(&h, "fertigung_menge")?,
        einleitung: opt_t(&h, "einleitung"),
        einleitung_standard: set.intro(),
        schluss: opt_t(&h, "schluss"),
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
        sachbearbeiter: clerk_of(&h),
        abweichungen: pos.iter().any(|l| l.abweichung.is_some()) || !entfallen.is_empty(),
        positionen: pos,
        entfallen,
        pruefung,
        rechnungen,
        reservierungen,
        versand: Vec::new(),
    })
}

async fn reservations(tx: &mut Tx, id: i64) -> Result<Vec<Reservation>> {
    let rows = tx
        .query(
            &format!(
                "SELECT r.ID, r.BauteilVariante_ID, {}, r.Quelle, r.Status, r.Aufgeloest_Am, r.Grund, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante \
                 FROM {RESERVATIONS} r LEFT JOIN bauteilvariante v ON v.ID = r.BauteilVariante_ID LEFT JOIN bauteil b ON b.ID = v.Bauteil_ID \
                 WHERE r.KundenAB_ID = ? ORDER BY r.ID",
                dcol(tx.backend, "r.Menge")
            ),
            &[Value::Int(id)],
        )
        .await?;
    rows.iter()
        .map(|r| {
            Ok(Reservation {
                id: r.int("id").unwrap_or_default(),
                variante_id: r.int("bauteilvariante_id").unwrap_or_default(),
                bezeichnung: variant_name(r),
                menge: dec(r, "menge")?.unwrap_or_default().round_dp(4),
                quelle: text(r, "quelle"),
                status: text(r, "status"),
                aufgeloest_am: opt_t(r, "aufgeloest_am"),
                grund: opt_t(r, "grund"),
            })
        })
        .collect()
}

fn variant_name(r: &Row) -> String {
    let b = text(r, "bauteil");
    match opt_t(r, "variante") {
        Some(v) if !b.is_empty() => format!("{b} / {v}"),
        Some(v) => v,
        None if !b.is_empty() => b,
        None => format!("Variante #{}", r.int("bauteilvariante_id").unwrap_or_default()),
    }
}

/// What prevents confirming a draft (besides the company data).
async fn checks(tx: &mut Tx, h: &Row, pos: &[AbLine], anzahlung: Option<Decimal>, brutto: Decimal) -> Result<Vec<String>> {
    let mut p = Vec::new();
    if text(h, "bezeichnung").is_empty() {
        p.push("Bezeichnung der Auftragsbestätigung fehlt".to_string());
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
        p.push("Die Auftragsbestätigung hat keine Positionen".to_string());
    }
    if let Some(a) = anzahlung {
        if a > brutto {
            p.push("Die Anzahlung ist höher als der Gesamtbetrag".to_string());
        }
    }
    if let Some(d) = invoice::date(h, "liefertermin") {
        if d < super::today() {
            p.push(format!("Der Liefertermin ({}) liegt in der Vergangenheit", einvoice::de_date(d)));
        }
    }
    Ok(p)
}

/// The AB an invoice was made from (id, number); None: none, or before v50.
pub(crate) async fn number_of_invoice(tx: &mut Tx, rechnung_id: i64) -> Result<Option<(i64, String)>> {
    if !tx.schema.has_table(INVOICES) || !tx.schema.has_table(TABLE) {
        return Ok(None);
    }
    let r = tx
        .query_one(
            &format!("SELECT a.ID, a.Nummer FROM {INVOICES} l JOIN {TABLE} a ON a.ID = l.KundenAB_ID WHERE l.Rechnung_ID = ? ORDER BY l.ID"),
            &[Value::Int(rechnung_id)],
        )
        .await?;
    Ok(r.and_then(|r| Some((r.int("id")?, opt_t(&r, "nummer")?))))
}

/// An invoice draft is deleted: its link to the AB goes with it, and an AB
/// left without a valid invoice is confirmed again (`berechnet` → `bestaetigt`).
pub(crate) async fn unlink_invoice(tx: &mut Tx, rechnung_id: i64) -> Result<()> {
    if !tx.schema.has_table(INVOICES) || !tx.schema.has_table(TABLE) {
        return Ok(());
    }
    let abs: Vec<i64> = tx
        .query(&format!("SELECT KundenAB_ID FROM {INVOICES} WHERE Rechnung_ID = ?"), &[Value::Int(rechnung_id)])
        .await?
        .iter()
        .filter_map(|r| r.int("kundenab_id"))
        .collect();
    tx.execute(&format!("DELETE FROM {INVOICES} WHERE Rechnung_ID = ?"), &[Value::Int(rechnung_id)]).await?;
    for ab in abs {
        let left = tx
            .scalar(
                &format!(
                    "SELECT COUNT(*) FROM {INVOICES} l JOIN elager_rechnung r ON r.ID = l.Rechnung_ID WHERE l.KundenAB_ID = ? AND r.Status <> 'storniert'"
                ),
                &[Value::Int(ab)],
            )
            .await?
            .as_i64()
            .unwrap_or(0);
        if left == 0 {
            let h = header(tx, ab, true).await?;
            if text(&h, "status") != INVOICED {
                continue;
            }
            tx.execute(
                &format!("UPDATE {TABLE} SET Status = 'bestaetigt', Status_Am = ? WHERE ID = ? AND Status = 'berechnet'"),
                &[Value::Date(super::today()), Value::Int(ab)],
            )
            .await?;
            // the order is open again: claim its material anew (first come first served
            // from now on – what others claimed meanwhile comes first; the material
            // check shows what is missing)
            let active = tx
                .scalar(&format!("SELECT COUNT(*) FROM {RESERVATIONS} WHERE KundenAB_ID = ? AND Status = 'aktiv'"), &[Value::Int(ab)])
                .await?
                .as_i64()
                .unwrap_or(0);
            if active == 0 {
                let n = reserve_tx(tx, &h, ab).await?;
                tracing::info!("Auftragsbestätigung #{ab} wieder bestätigt (Rechnungsentwurf #{rechnung_id} gelöscht): {n} Reservierungen neu");
            }
        }
    }
    Ok(())
}

/// Filter of [`list`].
#[derive(Debug, Default, Deserialize)]
pub struct ListFilter {
    /// Entwurf, bestaetigt, berechnet, storniert (empty or alle: all)
    pub status: Option<String>,
    pub adr_id: Option<i64>,
    pub projekt_id: Option<i64>,
    /// the offer (`kosten.ID`)
    pub angebot_id: Option<i64>,
    /// number, title or customer name
    pub q: Option<String>,
    pub limit: Option<i64>,
}

/// One row of the list.
#[derive(Debug, Clone, Serialize)]
pub struct ListRow {
    pub id: i64,
    pub nummer: Option<String>,
    pub bezeichnung: String,
    pub status: String,
    pub datum: Option<NaiveDate>,
    pub liefertermin: Option<NaiveDate>,
    pub kunde_name: String,
    pub adr_id: Option<i64>,
    pub projekt_id: Option<i64>,
    pub angebot_id: Option<i64>,
    /// the gross total (a draft: as it would be now)
    pub betrag: Option<Decimal>,
    pub netto: Option<Decimal>,
    pub brutto: Option<Decimal>,
    /// the newest invoice made from it (not cancelled)
    pub rechnung_id: Option<i64>,
    pub versand_anzahl: i64,
    pub versendet_am: Option<String>,
}

/// Order confirmations, drafts first, then newest.
pub async fn list(db: &Db, f: &ListFilter) -> Result<Vec<ListRow>> {
    ensure(db).await?;
    let b = db.backend;
    let mut sql = format!(
        "SELECT a.ID, a.Nummer, a.Bezeichnung, a.Status, a.Datum, a.Liefertermin, a.Kunde_Name, a.Adr_ID, a.Projekt_ID, a.Angebot_ID, {}, {} \
         FROM {TABLE} a WHERE 1 = 1",
        dcol(b, "a.Summe_Brutto"),
        dcol(b, "a.Summe_Netto"),
    );
    let mut params = Vec::new();
    match f.status.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("alle") => {}
        Some(s) if [DRAFT, CONFIRMED, INVOICED, CANCELLED].contains(&s) => {
            sql.push_str(" AND a.Status = ?");
            params.push(Value::Text(s.into()));
        }
        Some(s) => return Err(invalid(format!("Unbekannter Status {s} (Entwurf, bestaetigt, berechnet, storniert)"))),
    }
    for (col, v) in [("a.Adr_ID", f.adr_id), ("a.Projekt_ID", f.projekt_id), ("a.Angebot_ID", f.angebot_id)] {
        if let Some(v) = v {
            sql.push_str(&format!(" AND {col} = ?"));
            params.push(Value::Int(v));
        }
    }
    if let Some(q) = f.q.as_deref().filter(|q| !q.trim().is_empty()) {
        sql.push_str(" AND (LOWER(a.Nummer) LIKE ? OR LOWER(a.Kunde_Name) LIKE ? OR LOWER(a.Bezeichnung) LIKE ? OR LOWER(a.Kunde_Bestellnr) LIKE ?)");
        for _ in 0..4 {
            params.push(super::like(q));
        }
    }
    sql.push_str(" ORDER BY CASE WHEN a.Status = 'Entwurf' THEN 0 ELSE 1 END, a.Datum DESC, a.ID DESC");
    sql.push_str(&format!(" LIMIT {}", f.limit.unwrap_or(500).clamp(1, 5000)));
    let rows = db.query(&sql, &params).await?;
    let mut invoices = std::collections::HashMap::new();
    for r in db
        .query(
            &format!(
                "SELECT l.KundenAB_ID AS k, MAX(l.Rechnung_ID) AS r FROM {INVOICES} l JOIN elager_rechnung r ON r.ID = l.Rechnung_ID \
                 WHERE r.Status <> 'storniert' GROUP BY l.KundenAB_ID"
            ),
            &[],
        )
        .await?
    {
        if let (Some(k), Some(i)) = (r.int("k"), r.int("r")) {
            invoices.insert(k, i);
        }
    }
    // drafts: net and gross from their lines (VAT per rate on the sum, like the totals)
    let mut drafts: std::collections::HashMap<i64, BTreeMap<String, (Decimal, Decimal)>> = std::collections::HashMap::new();
    for r in db
        .query(
            &format!(
                "SELECT p.KundenAB_ID AS k, {}, {} FROM {POS} p JOIN {TABLE} a ON a.ID = p.KundenAB_ID WHERE a.Status = 'Entwurf'",
                dcol(b, "p.Netto"),
                dcol(b, "p.USt_Satz")
            ),
            &[],
        )
        .await?
    {
        let (Some(k), Some(n)) = (r.int("k"), dec(&r, "netto")?) else { continue };
        let satz = dec(&r, "ust_satz")?.unwrap_or_default();
        let e = drafts.entry(k).or_default().entry(satz.normalize().to_string()).or_insert((satz, Decimal::ZERO));
        e.1 += n;
    }
    let draft_sums = |k: i64| -> (Decimal, Decimal) {
        let mut netto = Decimal::ZERO;
        let mut steuer = Decimal::ZERO;
        for (satz, n) in drafts.get(&k).map(|m| m.values().cloned().collect::<Vec<_>>()).unwrap_or_default() {
            netto += n;
            steuer += einvoice::round2(n * satz / Decimal::ONE_HUNDRED);
        }
        (einvoice::round2(netto), einvoice::round2(netto) + steuer)
    };
    let sent = summary(db).await?;
    rows.iter()
        .map(|r| {
            let id = r.int("id").unwrap_or_default();
            let status = text(r, "status");
            let (netto, brutto) = match status.as_str() {
                DRAFT => {
                    let (n, b) = draft_sums(id);
                    (Some(n), Some(b))
                }
                _ => (dec(r, "summe_netto")?, dec(r, "summe_brutto")?),
            };
            let (versand_anzahl, versendet_am) = sent.get(&id).cloned().unwrap_or((0, None));
            Ok(ListRow {
                id,
                nummer: r.text("nummer"),
                bezeichnung: text(r, "bezeichnung"),
                status,
                datum: invoice::date(r, "datum"),
                liefertermin: invoice::date(r, "liefertermin"),
                kunde_name: text(r, "kunde_name"),
                adr_id: r.int("adr_id"),
                projekt_id: r.int("projekt_id"),
                angebot_id: r.int("angebot_id"),
                betrag: brutto,
                netto,
                brutto,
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

/// A new draft, free or from a project (like an invoice).
#[derive(Debug, Default, Deserialize)]
pub struct NewAb {
    /// customer (`adr`, marked as customer); without it the project's customer
    pub adr_id: Option<i64>,
    pub projekt_id: Option<i64>,
    #[serde(default)]
    pub projekt_positionen: ProjectLines,
    /// title; default from project or customer
    pub bezeichnung: Option<String>,
    pub kunde_bestellnr: Option<String>,
    pub kunde_bestelldatum: Option<NaiveDate>,
    pub liefertermin: Option<NaiveDate>,
    /// betrag | prozent
    pub anzahlung_art: Option<String>,
    pub anzahlung_wert: Option<Decimal>,
    /// devices built from the project's BOM; default 1 with projekt_positionen geraet
    pub fertigung_menge: Option<Decimal>,
    pub einleitung: Option<String>,
    pub schluss: Option<String>,
    pub positionen: Option<Vec<AbLineInput>>,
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
    pub kunde_bestellnr: Option<Option<String>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub kunde_bestelldatum: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub liefertermin: Option<Option<NaiveDate>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub anzahlung_art: Option<Option<String>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub anzahlung_wert: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub fertigung_menge: Option<Option<Decimal>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub projekt_id: Option<Option<i64>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub einleitung: Option<Option<String>>,
    #[serde(default, deserialize_with = "invoice::double_option")]
    pub schluss: Option<Option<String>>,
    /// replaces all lines (in this order)
    pub positionen: Option<Vec<AbLineInput>>,
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn check_title(t: &str) -> Result<String> {
    let t = t.trim();
    if t.is_empty() {
        return Err(invalid("Bezeichnung der Auftragsbestätigung fehlt"));
    }
    invoice::check_len("Bezeichnung der Auftragsbestätigung", t, 100)?;
    Ok(t.to_string())
}

fn check_block(what: &str, v: Option<&str>) -> Result<()> {
    invoice::check_len(what, v.unwrap_or("").trim(), MAX_TEXT_BLOCK)
}

/// The down payment as entered: kind and value checked together.
fn check_down_payment(art: Option<&str>, wert: Option<Decimal>) -> Result<(Option<String>, Option<Decimal>)> {
    let art = art.map(|a| a.trim().to_lowercase()).filter(|a| !a.is_empty());
    match (art.as_deref(), wert) {
        (None, None) => Ok((None, None)),
        (None, Some(w)) if w.is_zero() => Ok((None, None)),
        (None, Some(_)) => Err(invalid("Anzahlung: Art fehlt (betrag oder prozent)")),
        (Some(a), _) if a != "betrag" && a != "prozent" => Err(invalid(format!("Anzahlung: unbekannte Art {a} (betrag oder prozent)"))),
        (Some(_), None) => Err(invalid("Anzahlung: Betrag bzw. Prozentsatz fehlt")),
        (Some(_), Some(w)) if w.is_sign_negative() || w.is_zero() => Err(invalid("Anzahlung muss größer als 0 sein")),
        (Some("prozent"), Some(w)) if w > Decimal::ONE_HUNDRED => Err(invalid("Anzahlung: höchstens 100 %")),
        (Some(a), Some(w)) => Ok((Some(a.to_string()), Some(w.round_dp(4)))),
    }
}

fn check_count(m: Option<Decimal>) -> Result<Option<Decimal>> {
    match m {
        Some(m) if m <= Decimal::ZERO => Err(invalid("Stückzahl der Fertigung muss größer als 0 sein")),
        m => Ok(m.map(|m| m.round_dp(4))),
    }
}

/// Creates a draft, free or from a project; returns its id.
pub async fn create(db: &Db, actor: &Actor, n: &NewAb) -> Result<i64> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::require_company(&mut tx, &ext).await?;
    let mut adr_id = n.adr_id;
    let mut lines_in: Vec<AbLineInput> = n.positionen.clone().unwrap_or_default();
    let mut fertigung = n.fertigung_menge;
    if let Some(p) = n.projekt_id {
        // BOM lines are the material already: a device count on top would count it twice
        if n.projekt_positionen == ProjectLines::Stueckliste && n.fertigung_menge.is_some_and(|m| m > Decimal::ZERO) {
            return Err(invalid("Positionen aus der Stückliste und „Geräte zu fertigen“ schließen sich aus: das Material stünde doppelt im Bedarf"));
        }
        let (padr, plines) = invoice::project_lines(&mut tx, p, n.projekt_positionen, &c).await?;
        adr_id = adr_id.or(padr);
        lines_in.extend(plines.iter().map(AbLineInput::of));
        // the device line: its quantity is the number of devices built from the BOM
        if n.projekt_positionen == ProjectLines::Geraet && fertigung.is_none() {
            let dev = device_variant(&mut tx, p).await?;
            fertigung = device_count(&lines_in, dev).or(Some(Decimal::ONE));
        }
    }
    let fertigung = check_count(fertigung)?;
    let kunde = match adr_id {
        Some(a) => invoice::customer(&mut tx, a, &c.party.land).await?,
        None => Party::default(),
    };
    invoice::check_customer(&kunde)?;
    let projekt_name = match n.projekt_id {
        Some(p) => invoice::project_name(&mut tx, p).await?,
        None => None,
    };
    let title = match n.bezeichnung.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None => match (&projekt_name, kunde.name.is_empty()) {
            (Some(p), _) => cut(&format!("Auftrag {p}"), 100),
            (None, false) => cut(&format!("Auftrag {}", kunde.name), 100),
            (None, true) => "Auftrag".into(),
        },
    };
    let head = Head {
        title: check_title(&title)?,
        angebot_id: None,
        adr_id,
        projekt_id: n.projekt_id,
        kunde,
        kunde_bestellnr: n.kunde_bestellnr.clone(),
        kunde_bestelldatum: n.kunde_bestelldatum,
        liefertermin: n.liefertermin,
        anzahlung: check_down_payment(n.anzahlung_art.as_deref(), n.anzahlung_wert)?,
        fertigung,
        einleitung: n.einleitung.clone(),
        schluss: n.schluss.clone(),
    };
    let id = insert_draft(&mut tx, actor, &c, &head).await?;
    write_lines(&mut tx, id, None, &lines_in, &c, super::today()).await?;
    tx.commit().await?;
    Ok(id)
}

/// The device variant of project `p` (`projekt.BauteilVariante_ID`).
async fn device_variant(tx: &mut Tx, p: i64) -> Result<Option<i64>> {
    Ok(tx.scalar("SELECT BauteilVariante_ID FROM projekt WHERE ID = ?", &[Value::Int(p)]).await?.as_i64().filter(|v| *v > 0))
}

/// How many devices the lines order: the quantity of the device variant's lines.
fn device_count(lines: &[AbLineInput], device: Option<i64>) -> Option<Decimal> {
    let d = device?;
    let m: Decimal = lines.iter().filter(|l| l.bauteilvariante_id == Some(d) && l.menge > Decimal::ZERO).map(|l| l.menge).sum();
    (m > Decimal::ZERO).then(|| m.round_dp(4))
}

/// The header of a new draft.
struct Head {
    title: String,
    angebot_id: Option<i64>,
    adr_id: Option<i64>,
    projekt_id: Option<i64>,
    kunde: Party,
    kunde_bestellnr: Option<String>,
    kunde_bestelldatum: Option<NaiveDate>,
    liefertermin: Option<NaiveDate>,
    anzahlung: (Option<String>, Option<Decimal>),
    fertigung: Option<Decimal>,
    einleitung: Option<String>,
    schluss: Option<String>,
}

async fn insert_draft(tx: &mut Tx, actor: &Actor, c: &invoice::Company, h: &Head) -> Result<i64> {
    check_block("Einleitung", h.einleitung.as_deref())?;
    check_block("Schlusstext", h.schluss.as_deref())?;
    let bestellnr = h.kunde_bestellnr.as_deref().unwrap_or("").trim().to_string();
    invoice::check_len("Bestellnummer des Kunden", &bestellnr, 60)?;
    if h.liefertermin.is_some_and(|d| d < super::today()) {
        return Err(invalid("Der Liefertermin liegt in der Vergangenheit"));
    }
    let qty = |d: Option<Decimal>| d.map(dval).unwrap_or(decimal::value(None));
    invoice::insert(
        tx,
        &format!(
            "INSERT INTO {TABLE} (Bezeichnung, Status, Angebot_ID, Adr_ID, Projekt_ID, Kunde_Name, Kunde_Zusatz, Kunde_Strasse, Kunde_PLZ, Kunde_Ort, \
             Kunde_Land, Kunde_UStIdNr, Kunde_Nr, Kunde_Bestellnr, Kunde_Bestelldatum, Liefertermin, Anzahlung_Art, Anzahlung_Wert, Fertigung_Menge, \
             Einleitung, Schluss, Kleinunternehmer, Erstellt_Von) VALUES (?, 'Entwurf', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, {q}, {q}, ?, ?, ?, ?)",
            q = decimal::param(Scale::Qty)
        ),
        vec![
            Value::Text(h.title.clone()),
            opt_int(h.angebot_id),
            opt_int(h.adr_id),
            opt_int(h.projekt_id),
            opt_text(&h.kunde.name),
            opt_text(&h.kunde.zusatz),
            opt_text(&h.kunde.strasse),
            opt_text(&h.kunde.plz),
            opt_text(&h.kunde.ort),
            opt_text(&h.kunde.land),
            opt_text(&h.kunde.ustidnr),
            opt_text(&cut(&h.kunde.id, 30)),
            opt_text(&bestellnr),
            opt_date(h.kunde_bestelldatum),
            opt_date(h.liefertermin),
            h.anzahlung.0.clone().map(Value::Text).unwrap_or(Value::NullOf(ColKind::Text)),
            qty(h.anzahlung.1),
            qty(h.fertigung),
            opt_text(h.einleitung.as_deref().unwrap_or("")),
            opt_text(h.schluss.as_deref().unwrap_or("")),
            Value::Int(c.kleinunternehmer as i64),
            Value::Text(cut(&actor.user, 100)),
        ],
    )
    .await
}

/// Replaces the lines of draft `id`. `offer`: the ids of the offer's lines
/// (a line may only name one of them).
async fn write_lines(tx: &mut Tx, id: i64, offer: Option<&[i64]>, input: &[AbLineInput], c: &invoice::Company, on: NaiveDate) -> Result<()> {
    tx.execute(&format!("DELETE FROM {POS} WHERE KundenAB_ID = ?"), &[Value::Int(id)]).await?;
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
        if let Some(o) = l.angebotpos_id {
            if !offer.is_some_and(|ids| ids.contains(&o)) {
                return Err(invalid(format!("Position {nr}: Angebotsposition #{o} gehört nicht zum Angebot dieser Auftragsbestätigung")));
            }
        }
        if l.liefertermin.is_some_and(|d| d < super::today()) {
            return Err(invalid(format!("Position {nr}: Liefertermin liegt in der Vergangenheit")));
        }
        let (kat, satz, ust_id) = invoice::line_vat(tx, &l.line(), c, on).await?;
        let stufe = match kat.as_str() {
            "S" => Some(match l.ust_stufe.as_deref().map(str::trim) {
                Some("ermaessigt") | Some("ermäßigt") => sales::LEVEL_REDUCED,
                _ => sales::LEVEL_NORMAL,
            }),
            _ => None,
        };
        let netto = einvoice::round2(menge * preis);
        tx.execute_owned(
            &format!(
                "INSERT INTO {POS} (KundenAB_ID, Nr, Bezeichnung, Beschreibung, Menge, Einheit, Einzelpreis, USt_Kategorie, USt_Stufe, USt_Satz, \
                 UstSatz_ID, Netto, BauteilVariante_ID, ProjektPos_ID, Angebotpos_ID, Liefertermin) \
                 VALUES (?, ?, ?, ?, {qty}, ?, {qty}, ?, ?, {pct}, ?, {money}, ?, ?, ?, ?)",
                qty = decimal::param(Scale::Qty),
                pct = decimal::param(Scale::Pct),
                money = decimal::param(Scale::Money)
            ),
            vec![
                Value::Int(id),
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
                opt_int(l.angebotpos_id),
                opt_date(l.liefertermin),
            ],
        )
        .await?;
    }
    Ok(())
}

/// The ids of the lines of the AB's offer (None: no offer).
async fn offer_line_ids(tx: &mut Tx, h: &Row) -> Result<Option<Vec<i64>>> {
    match h.int("angebot_id").filter(|k| *k > 0) {
        Some(k) => Ok(offer_lines(tx, k).await?.map(|(_, l)| l.iter().map(|x| x.id).collect())),
        None => Ok(None),
    }
}

/// Locked header of a draft (refuses anything else).
async fn locked_draft(tx: &mut Tx, id: i64) -> Result<Row> {
    let h = header(tx, id, true).await?;
    let status = text(&h, "status");
    if status != DRAFT {
        return Err(conflict(format!(
            "Auftragsbestätigung {} ist {} und nicht mehr änderbar – für eine geänderte Bestellung eine neue Auftragsbestätigung anlegen",
            h.text("nummer").unwrap_or_else(|| id.to_string()),
            status_text(&status)
        )));
    }
    Ok(h)
}

/// The status as written in messages.
pub fn status_text(s: &str) -> &str {
    match s {
        CONFIRMED => "bestätigt",
        INVOICED => "berechnet",
        CANCELLED => "storniert",
        s => s,
    }
}

/// Changes a draft.
pub async fn update_draft(db: &Db, actor: &Actor, id: i64, p: &DraftPatch) -> Result<()> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    let h = locked_draft(&mut tx, id).await?;
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::require_company(&mut tx, &ext).await?;
    let mut sets: Vec<String> = Vec::new();
    let mut vals: Vec<Value> = Vec::new();
    if let Some(a) = p.adr_id {
        let kd = invoice::customer(&mut tx, a, &c.party.land).await?;
        invoice::check_customer(&kd)?;
        sets.push("Adr_ID = ?".into());
        vals.push(Value::Int(a));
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
    if let Some(b) = &p.kunde_bestellnr {
        let b = b.as_deref().unwrap_or("").trim().to_string();
        invoice::check_len("Bestellnummer des Kunden", &b, 60)?;
        sets.push("Kunde_Bestellnr = ?".into());
        vals.push(opt_text(&b));
    }
    if let Some(d) = p.kunde_bestelldatum {
        sets.push("Kunde_Bestelldatum = ?".into());
        vals.push(opt_date(d));
    }
    if let Some(d) = p.liefertermin {
        if d.is_some_and(|d| d < super::today()) {
            return Err(invalid("Der Liefertermin liegt in der Vergangenheit"));
        }
        sets.push("Liefertermin = ?".into());
        vals.push(opt_date(d));
    }
    if p.anzahlung_art.is_some() || p.anzahlung_wert.is_some() {
        let art = match &p.anzahlung_art {
            Some(a) => a.clone(),
            None => opt_t(&h, "anzahlung_art"),
        };
        let wert = match p.anzahlung_wert {
            Some(w) => w,
            None => dec(&h, "anzahlung_wert")?,
        };
        let (a, w) = check_down_payment(art.as_deref(), wert)?;
        sets.push("Anzahlung_Art = ?".into());
        vals.push(a.map(Value::Text).unwrap_or(Value::NullOf(ColKind::Text)));
        sets.push(format!("Anzahlung_Wert = {}", decimal::param(Scale::Qty)));
        vals.push(w.map(dval).unwrap_or(decimal::value(None)));
    }
    if let Some(m) = p.fertigung_menge {
        let m = check_count(m)?;
        sets.push(format!("Fertigung_Menge = {}", decimal::param(Scale::Qty)));
        vals.push(m.map(dval).unwrap_or(decimal::value(None)));
    }
    if let Some(pid) = p.projekt_id {
        if let Some(pid) = pid {
            invoice::project_name(&mut tx, pid).await?.ok_or_else(|| not_found(format!("Projekt {pid} nicht gefunden")))?;
        }
        sets.push("Projekt_ID = ?".into());
        vals.push(opt_int(pid));
    }
    for (col, what, v) in [("Einleitung", "Einleitung", &p.einleitung), ("Schluss", "Schlusstext", &p.schluss)] {
        if let Some(e) = v {
            check_block(what, e.as_deref())?;
            sets.push(format!("{col} = ?"));
            vals.push(opt_text(e.as_deref().unwrap_or("")));
        }
    }
    if let Some(t) = &p.bezeichnung {
        sets.push("Bezeichnung = ?".into());
        vals.push(Value::Text(check_title(t)?));
    }
    if !sets.is_empty() {
        vals.push(Value::Int(id));
        tx.execute_owned(&format!("UPDATE {TABLE} SET {} WHERE ID = ?", sets.join(", ")), vals).await?;
    }
    if let Some(lines) = &p.positionen {
        let ids = offer_line_ids(&mut tx, &h).await?;
        write_lines(&mut tx, id, ids.as_deref(), lines, &c, super::today()).await?;
        // the device line's quantity is the number of devices (unless given explicitly)
        let projekt = match p.projekt_id {
            Some(pid) => pid,
            None => h.int("projekt_id").filter(|x| *x > 0),
        };
        if let (None, Some(pid)) = (p.fertigung_menge, projekt) {
            if let Some(m) = device_count(lines, device_variant(&mut tx, pid).await?) {
                tx.execute_owned(&format!("UPDATE {TABLE} SET Fertigung_Menge = {} WHERE ID = ?", decimal::param(Scale::Qty)), vec![dval(m), Value::Int(id)]).await?;
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Deletes a draft with its lines.
pub async fn delete_draft(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    locked_draft(&mut tx, id).await?;
    tx.execute(&format!("DELETE FROM {POS} WHERE KundenAB_ID = ?"), &[Value::Int(id)]).await?;
    tx.execute(&format!("DELETE FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)]).await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// From an offer
// ---------------------------------------------------------------------------

/// Offer → AB draft: the offer's customer snapshot, project, title, texts and
/// all lines (each remembers its offer line). One transaction with the offer
/// row locked, so two clicks at once make one AB. A second AB of the same
/// offer only with `erneut` (cancelled ones do not count); a version replaced
/// by a finalized newer one only with `trotz_ersetzt`. Returns the AB id.
/// A valid invoice made from offer `kosten_id` (number, or "im Entwurf #id"),
/// leaving out those linked to AB `except`.
async fn offer_invoice(tx: &mut Tx, kosten_id: i64, except: Option<i64>) -> Result<Option<String>> {
    let mut sql = "SELECT r.ID, r.Nummer FROM elager_rechnung r WHERE r.Kosten_ID = ? AND r.Status <> 'storniert'".to_string();
    let mut params = vec![Value::Int(kosten_id)];
    if let Some(ab) = except {
        sql.push_str(&format!(" AND r.ID NOT IN (SELECT l.Rechnung_ID FROM {INVOICES} l WHERE l.KundenAB_ID = ?)"));
        params.push(Value::Int(ab));
    }
    sql.push_str(" ORDER BY r.ID");
    Ok(tx.query_one(&sql, &params).await?.map(|r| r.text("nummer").unwrap_or_else(|| format!("im Entwurf #{}", r.int("id").unwrap_or_default()))))
}

pub async fn from_offer(db: &Db, actor: &Actor, kosten_id: i64, erneut: bool, trotz_ersetzt: bool) -> Result<i64> {
    ensure(db).await?;
    if !db.schema().await.has_table(super::offer::TABLE) {
        return Err(invalid("Angebote gibt es in dieser Datenbank nicht (Erweiterung v31)"));
    }
    let mut tx = db.begin(&actor.user).await?;
    let b = tx.backend;
    let o = tx
        .query_one(
            &format!(
                "SELECT ID, Status, Nummer, Stamm_Nummer, Fassung, Bezeichnung, Adr_ID, Projekt_ID, Kunde_Name, Kunde_Zusatz, Kunde_Strasse, Kunde_PLZ, \
                 Kunde_Ort, Kunde_Land, Kunde_UStIdNr, Kunde_Nr FROM {} WHERE Kosten_ID = ?{}",
                super::offer::TABLE,
                invoice::lock_suffix(b)
            ),
            &[Value::Int(kosten_id)],
        )
        .await?
        .ok_or_else(|| not_found(format!("Angebot {kosten_id} nicht gefunden")))?;
    let nummer = text(&o, "nummer");
    match text(&o, "status").as_str() {
        super::offer::DRAFT => return Err(invalid("Ein Angebot im Entwurf wird erst abgeschlossen, dann bestätigt")),
        super::offer::REJECTED => return Err(invalid(format!("Angebot {nummer} ist abgelehnt: erst den Status ändern"))),
        _ => {}
    }
    // a finalized newer version replaces this one
    if let Some(stamm) = opt_t(&o, "stamm_nummer") {
        if let Some(n) = tx
            .query_one(
                &format!("SELECT Nummer FROM {} WHERE Stamm_Nummer = ? AND Fassung > ? AND Status <> 'Entwurf' ORDER BY Fassung DESC", super::offer::TABLE),
                &[Value::Text(stamm), Value::Int(o.int("fassung").unwrap_or(1))],
            )
            .await?
        {
            if !trotz_ersetzt {
                return Err(conflict(format!(
                    "Angebot {nummer} ist durch die neuere Fassung {} ersetzt – gilt das wirklich für die alte Fassung? Nur nach ausdrücklicher Rückfrage fortfahren (trotz_ersetzt: true)",
                    text(&n, "nummer")
                )));
            }
        }
    }
    // invoiced directly from the offer already: an AB (and its invoice) would bill it twice
    if let Some(r) = offer_invoice(&mut tx, kosten_id, None).await? {
        if !erneut {
            return Err(conflict(format!(
                "Angebot {nummer} ist schon mit der Rechnung {} berechnet – eine Auftragsbestätigung dazu nur nach Rückfrage (erneut: true)",
                r
            )));
        }
    }
    // checked under the lock: a parallel call waits and then sees the first AB
    if let Some(r) = tx
        .query_one(&format!("SELECT ID, Nummer FROM {TABLE} WHERE Angebot_ID = ? AND Status <> 'storniert' ORDER BY ID"), &[Value::Int(kosten_id)])
        .await?
    {
        if !erneut {
            return Err(conflict(format!(
                "Zu Angebot {nummer} gibt es schon die Auftragsbestätigung {} – eine weitere nur nach Rückfrage (erneut: true)",
                r.text("nummer").unwrap_or_else(|| format!("im Entwurf #{}", r.int("id").unwrap_or_default()))
            )));
        }
    }
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::require_company(&mut tx, &ext).await?;
    let aid = o.int("id").unwrap_or_default();
    let rows = tx
        .query(
            &format!(
                "SELECT ID, Bezeichnung, Beschreibung, {}, Einheit, {}, USt_Kategorie, USt_Stufe, BauteilVariante_ID, ProjektPos_ID FROM {} \
                 WHERE Angebot_ID = ? ORDER BY Nr, ID",
                dcol(b, "Menge"),
                dcol(b, "Einzelpreis"),
                super::offer::POS
            ),
            &[Value::Int(aid)],
        )
        .await?;
    let mut input = Vec::new();
    for r in &rows {
        let kat = text(r, "ust_kategorie");
        input.push(AbLineInput {
            bezeichnung: text(r, "bezeichnung"),
            beschreibung: opt_t(r, "beschreibung"),
            menge: dec(r, "menge")?.unwrap_or_default().round_dp(4),
            einheit: Some(text(r, "einheit")),
            einzelpreis: dec(r, "einzelpreis")?.unwrap_or_default().round_dp(4),
            // a change of small business status takes the new treatment
            ust_kategorie: (c.kleinunternehmer == (kat == "E")).then_some(kat),
            ust_stufe: opt_t(r, "ust_stufe"),
            bauteilvariante_id: r.int("bauteilvariante_id"),
            projektpos_id: r.int("projektpos_id"),
            angebotpos_id: r.int("id"),
            liefertermin: None,
        });
    }
    let projekt_id = o.int("projekt_id").filter(|p| *p > 0);
    // the device line of the project: its material is the project's BOM
    let fertigung = match projekt_id {
        Some(p) => {
            let dev = tx.scalar("SELECT BauteilVariante_ID FROM projekt WHERE ID = ?", &[Value::Int(p)]).await?.as_i64().filter(|v| *v > 0);
            dev.and_then(|d| input.iter().find(|l| l.bauteilvariante_id == Some(d))).map(|l| l.menge).filter(|m| *m > Decimal::ZERO)
        }
        None => None,
    };
    let title = opt_t(&o, "bezeichnung").unwrap_or_else(|| format!("Auftrag zu {nummer}"));
    let head = Head {
        title: check_title(&cut(&title, 100))?,
        angebot_id: Some(kosten_id),
        adr_id: o.int("adr_id"),
        projekt_id,
        kunde: Party { id: customer_no(&mut tx, &o).await?, ..customer_of(&o) },
        kunde_bestellnr: None,
        kunde_bestelldatum: None,
        liefertermin: None,
        anzahlung: (None, None),
        fertigung,
        einleitung: None,
        schluss: None,
    };
    let id = insert_draft(&mut tx, actor, &c, &head).await?;
    let ids: Vec<i64> = rows.iter().filter_map(|r| r.int("id")).collect();
    write_lines(&mut tx, id, Some(&ids), &input, &c, super::today()).await?;
    tx.commit().await?;
    tracing::info!("Angebot {nummer} → Auftragsbestätigung im Entwurf #{id} ({})", actor.user);
    Ok(id)
}

// ---------------------------------------------------------------------------
// Material: reservation and missing parts
// ---------------------------------------------------------------------------

/// What the AB needs per (variant, source): the variant lines in pieces and
/// the project's BOM times the number of devices. Labour and test points
/// need nothing; BOM positions without a variant are returned by name.
async fn needs(tx: &mut Tx, h: &Row, pos: &[AbLine]) -> Result<(BTreeMap<(i64, &'static str), Decimal>, Vec<String>)> {
    let mut need: BTreeMap<(i64, &'static str), Decimal> = BTreeMap::new();
    let mut unlinked = Vec::new();
    // BOM lines (taken over with projekt_positionen stueckliste) are the material
    // already: the device count would count the BOM twice
    let bom_lines = pos.iter().any(|l| l.projektpos_id.is_some());
    let fertigung = dec(h, "fertigung_menge")?.filter(|m| *m > Decimal::ZERO && !bom_lines);
    let projekt = h.int("projekt_id").filter(|p| *p > 0);
    // the device itself is built, not taken from stock
    let device = match (projekt, fertigung) {
        (Some(p), Some(_)) => tx.scalar("SELECT BauteilVariante_ID FROM projekt WHERE ID = ?", &[Value::Int(p)]).await?.as_i64().filter(|v| *v > 0),
        _ => None,
    };
    for l in pos {
        let Some(v) = l.bauteilvariante_id else { continue };
        if !PIECE_UNITS.contains(&l.einheit.as_str()) || l.menge <= Decimal::ZERO || Some(v) == device {
            continue;
        }
        *need.entry((v, "position")).or_default() += l.menge;
    }
    if let (Some(p), Some(n)) = (projekt, fertigung) {
        let src = super::projects::Source::Main;
        let rows = tx
            .query(
                &format!(
                    "SELECT pp.BauteilVariante_ID, pp.Menge, pp.Art, pp.Bezeichnung, pp.Symbol, pp.Wert FROM {} WHERE {} \
                     AND (pp.Status IS NULL OR pp.Status NOT IN {})",
                    src.table(),
                    src.current(),
                    super::codes::PPOS_OHNE_BEDARF
                ),
                &[src.arg(p)],
            )
            .await?;
        for r in rows {
            // work time and test points consume no stock
            if matches!(r.int("art"), Some(1) | Some(3)) {
                continue;
            }
            let per = Decimal::try_from(r.float("menge").unwrap_or(1.0)).unwrap_or(Decimal::ONE).round_dp(4);
            match r.int("bauteilvariante_id").filter(|v| *v > 0) {
                Some(v) => *need.entry((v, "stueckliste")).or_default() += per * n,
                None => unlinked.push(
                    [text(&r, "bezeichnung"), text(&r, "wert"), text(&r, "symbol")].into_iter().find(|s| !s.is_empty()).unwrap_or_else(|| "Position ohne Variante".into()),
                ),
            }
        }
    }
    need.retain(|_, m| *m > Decimal::ZERO);
    Ok((need, unlinked))
}

/// One variant of the material check.
#[derive(Debug, Clone, Serialize)]
pub struct MaterialLine {
    pub variante_id: i64,
    pub bauteil_id: Option<i64>,
    pub bezeichnung: String,
    /// pieces this AB needs (lines and BOM together)
    pub bedarf: Decimal,
    /// of which from the BOM
    pub davon_stueckliste: Decimal,
    /// stock on available places
    pub bestand: f64,
    /// claimed before by other ABs (confirmed earlier)
    pub reserviert_andere: Decimal,
    /// claimed by this AB and not yet withdrawn (active reservations)
    pub reserviert: Decimal,
    /// withdrawn from stock for the AB's project since the claim (consumes it)
    pub entnommen: Decimal,
    /// pieces still missing for this AB
    pub fehlt: Decimal,
}

/// The material check of an AB.
#[derive(Debug, Clone, Serialize)]
pub struct Material {
    pub kundenab_id: i64,
    pub status: String,
    /// the AB holds active reservations
    pub reserviert: bool,
    pub zeilen: Vec<MaterialLine>,
    /// everything is there (no line missing, no BOM position without variant)
    pub vollstaendig: bool,
    /// BOM positions without a variant (cannot be checked)
    pub ohne_variante: Vec<String>,
}

/// Material of AB `id`: need, stock, the claims of others (first come first
/// served: the reservations made before this AB's) and what is missing.
pub async fn material(db: &Db, id: i64) -> Result<Material> {
    ensure(db).await?;
    let mut tx = db.begin_read().await?;
    let h = header(&mut tx, id, false).await?;
    let status = text(&h, "status");
    let pos = lines(&mut tx, id).await?;
    let own = reservations(&mut tx, id).await?;
    let active: Vec<&Reservation> = own.iter().filter(|r| r.status == "aktiv").collect();
    // a confirmed AB needs what it claimed; a draft what it would claim now
    let (mut need, unlinked) = needs(&mut tx, &h, &pos).await?;
    if !active.is_empty() {
        need.clear();
        for r in &active {
            *need.entry((r.variante_id, if r.quelle == "stueckliste" { "stueckliste" } else { "position" })).or_default() += r.menge;
        }
    }
    let mut per: BTreeMap<i64, (Decimal, Decimal)> = BTreeMap::new();
    for ((v, q), m) in &need {
        let e = per.entry(*v).or_default();
        e.0 += *m;
        if *q == "stueckliste" {
            e.1 += *m;
        }
    }
    let mut zeilen = Vec::new();
    for (v, (bedarf, bom)) in per {
        let info = tx
            .query_one(
                &format!(
                    "SELECT v.ID AS bauteilvariante_id, v.Bauteil_ID, v.Bezeichnung AS variante, b.Bezeichnung AS bauteil, {} AS bestand FROM bauteilvariante v \
                     LEFT JOIN bauteil b ON b.ID = v.Bauteil_ID WHERE v.ID = ?",
                    super::parts::avail_sql("v.ID")
                ),
                &[Value::Int(v)],
            )
            .await?;
        let bestand = info.as_ref().and_then(|r| r.float("bestand")).unwrap_or(0.0);
        // first come first served: only claims made before this AB's first one count against it;
        // withdrawals for an AB's project consume its claims (the stock left already)
        let claims = open_claims(&mut tx, v).await?;
        let first_own = claims.iter().filter(|c| c.ab == id).map(|c| c.id).min();
        let others: Decimal = claims.iter().filter(|c| c.ab != id && first_own.is_none_or(|f| c.id < f)).map(|c| c.open).sum();
        let mine: Decimal = claims.iter().filter(|c| c.ab == id).map(|c| c.open).sum();
        let taken: Decimal = claims.iter().filter(|c| c.ab == id).map(|c| c.menge - c.open).sum();
        let free = (Decimal::try_from(bestand).unwrap_or_default().round_dp(4) - others).max(Decimal::ZERO);
        zeilen.push(MaterialLine {
            variante_id: v,
            bauteil_id: info.as_ref().and_then(|r| r.int("bauteil_id")),
            bezeichnung: info.as_ref().map(variant_name).unwrap_or_else(|| format!("Variante #{v} (gelöscht)")),
            bedarf,
            davon_stueckliste: bom,
            bestand,
            reserviert_andere: others,
            reserviert: mine,
            entnommen: taken,
            fehlt: (bedarf - taken - free).max(Decimal::ZERO),
        });
    }
    let vollstaendig = zeilen.iter().all(|z| z.fehlt.is_zero()) && unlinked.is_empty();
    Ok(Material { kundenab_id: id, status, reserviert: !active.is_empty(), zeilen, vollstaendig, ohne_variante: unlinked })
}

/// An active claim on a variant with what is still open of it.
pub(crate) struct Claim {
    pub(crate) id: i64,
    pub(crate) ab: i64,
    pub(crate) menge: Decimal,
    /// not yet withdrawn for the AB's project
    pub(crate) open: Decimal,
}

/// Active claims on variant `v` (oldest first). Withdrawals booked for an
/// AB's project since its claims were made (net, `bauteilbewegung.PMMenge`)
/// consume the claims of that project in the order they were made.
pub(crate) async fn open_claims(tx: &mut Tx, v: i64) -> Result<Vec<Claim>> {
    let rows = tx
        .query(
            &format!(
                "SELECT r.ID, r.KundenAB_ID, {}, a.Projekt_ID FROM {RESERVATIONS} r JOIN {TABLE} a ON a.ID = r.KundenAB_ID \
                 WHERE r.Status = 'aktiv' AND r.BauteilVariante_ID = ? ORDER BY r.ID",
                dcol(tx.backend, "r.Menge")
            ),
            &[Value::Int(v)],
        )
        .await?;
    let mut claims = Vec::new();
    let mut projects: Vec<i64> = Vec::new();
    let mut of_project = Vec::new();
    for r in &rows {
        let menge = dec(r, "menge")?.unwrap_or_default();
        let p = r.int("projekt_id").filter(|p| *p > 0);
        if let Some(p) = p {
            if !projects.contains(&p) {
                projects.push(p);
            }
        }
        of_project.push(p);
        claims.push(Claim { id: r.int("id").unwrap_or_default(), ab: r.int("kundenab_id").unwrap_or_default(), menge, open: menge });
    }
    let journal = tx.schema.has_table("bauteilbewegung") && tx.schema.has_col("bauteilbewegung", "Projekt_ID");
    if !journal {
        return Ok(claims);
    }
    for p in projects {
        let s = tx
            .scalar(
                &format!(
                    "SELECT SUM(m.PMMenge) FROM bauteilbewegung m WHERE m.Projekt_ID = ? AND m.BauteilVariante_ID = ? AND COALESCE(m.Geloescht, 0) = 0 \
                     AND m.Datum >= (SELECT MIN(r.Erstellt_Am) FROM {RESERVATIONS} r JOIN {TABLE} a ON a.ID = r.KundenAB_ID \
                     WHERE r.Status = 'aktiv' AND r.BauteilVariante_ID = ? AND a.Projekt_ID = ?)"
                ),
                &[Value::Int(p), Value::Int(v), Value::Int(v), Value::Int(p)],
            )
            .await?;
        let net = s.as_f64().unwrap_or(0.0);
        let mut left = Decimal::try_from(-net).unwrap_or_default().round_dp(4).max(Decimal::ZERO);
        for (c, cp) in claims.iter_mut().zip(&of_project) {
            if *cp == Some(p) && left > Decimal::ZERO {
                let used = left.min(c.open);
                c.open -= used;
                left -= used;
            }
        }
    }
    Ok(claims)
}

/// Claims the material of AB `id` (inside the caller's transaction, AB locked).
async fn reserve_tx(tx: &mut Tx, h: &Row, id: i64) -> Result<usize> {
    let pos = lines(tx, id).await?;
    let (need, _) = needs(tx, h, &pos).await?;
    for ((v, q), m) in &need {
        tx.execute_owned(
            &format!(
                "INSERT INTO {RESERVATIONS} (KundenAB_ID, BauteilVariante_ID, Menge, Quelle, Status, Erstellt_Am) VALUES (?, ?, {}, ?, 'aktiv', ?)",
                decimal::param(Scale::Qty)
            ),
            vec![Value::Int(id), Value::Int(*v), dval(*m), Value::Text((*q).into()), Value::DateTime(crate::db::value::now())],
        )
        .await?;
    }
    Ok(need.len())
}

/// Ends the active claims of AB `id` (`grund`: berechnet, storniert, manuell).
async fn release_tx(tx: &mut Tx, id: i64, grund: &str) -> Result<()> {
    tx.execute_owned(
        &format!("UPDATE {RESERVATIONS} SET Status = 'aufgeloest', Aufgeloest_Am = ?, Grund = ? WHERE KundenAB_ID = ? AND Status = 'aktiv'"),
        vec![Value::DateTime(crate::db::value::now()), Value::Text(grund.into()), Value::Int(id)],
    )
    .await?;
    Ok(())
}

/// Claims the material of a confirmed AB again (after releasing it, or when
/// its invoice draft was deleted). Refused while it holds active claims.
pub async fn reserve(db: &Db, actor: &Actor, id: i64) -> Result<Material> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    let h = header(&mut tx, id, true).await?;
    if text(&h, "status") != CONFIRMED {
        return Err(invalid(format!("Material wird nur für eine bestätigte Auftragsbestätigung reserviert (Status {})", status_text(&text(&h, "status")))));
    }
    let n = tx.scalar(&format!("SELECT COUNT(*) FROM {RESERVATIONS} WHERE KundenAB_ID = ? AND Status = 'aktiv'"), &[Value::Int(id)]).await?.as_i64().unwrap_or(0);
    if n > 0 {
        return Err(conflict("Das Material ist schon reserviert"));
    }
    reserve_tx(&mut tx, &h, id).await?;
    tx.commit().await?;
    material(db, id).await
}

/// Releases the material of AB `id` by hand.
pub async fn release(db: &Db, actor: &Actor, id: i64) -> Result<Material> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    header(&mut tx, id, true).await?;
    release_tx(&mut tx, id, "manuell").await?;
    tx.commit().await?;
    material(db, id).await
}

/// Puts the missing material of AB `id` on the order list (only on request):
/// one order line per variant missing (or only those in `nur`), packs from
/// the cheapest supplier offer, the project of the AB.
pub async fn order_missing(db: &Db, actor: &Actor, id: i64, nur: Option<&[i64]>) -> Result<Vec<super::orders::OrderCreated>> {
    let m = material(db, id).await?;
    match m.status.as_str() {
        CANCELLED => return Err(invalid("Die Auftragsbestätigung ist storniert: nichts zu bestellen")),
        INVOICED => return Err(invalid("Die Auftragsbestätigung ist berechnet, ihre Reservierung aufgelöst: nichts zu bestellen")),
        _ => {}
    }
    let projekt_id = {
        let mut tx = db.begin_read().await?;
        header(&mut tx, id, false).await?.int("projekt_id").filter(|p| *p > 0)
    };
    let nummer = get(db, id).await?.nummer.unwrap_or_else(|| format!("Entwurf #{id}"));
    let mut created = Vec::new();
    for l in m.zeilen.iter().filter(|l| l.fehlt > Decimal::ZERO) {
        if nur.is_some_and(|n| !n.contains(&l.variante_id)) {
            continue;
        }
        let pieces = l.fehlt.to_string().parse::<f64>().unwrap_or(0.0);
        let (lieferant_id, packs) = match super::parts::best_offer(db, l.variante_id, pieces).await? {
            Some((o, packs)) => (o.int("adr_id"), packs),
            None => (None, pieces.ceil()),
        };
        let r = super::orders::create(
            db,
            actor,
            &super::orders::NewOrder {
                variante_id: l.variante_id,
                quantity: Some(packs),
                lieferant_id,
                projekt_id,
                bemerkung: Some(format!("für Auftragsbestätigung {nummer}")),
                allow_duplicate: true,
                ..Default::default()
            },
        )
        .await?;
        created.push(r);
    }
    Ok(created)
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

/// The data the template `auftragsbestaetigung.typ` reads: the invoice data
/// (same layout) with the fields of the AB.
fn template_data(doc: &Doc, ab: &CustomerAb, schluss: &str) -> serde_json::Value {
    let mut v = einvoice::template_data(doc);
    v["titel"] = serde_json::json!(format!("Auftragsbestätigung {}", doc.nummer));
    v["art"] = serde_json::json!("Auftragsbestätigung");
    v["zahlung"] = serde_json::Value::Null;
    v["faellig"] = serde_json::Value::Null;
    v["bezug"] = serde_json::Value::Null;
    v["gueltig_bis"] = serde_json::Value::Null;
    v["angebot"] = serde_json::json!(ab.angebot_nummer);
    v["bestellung"] = serde_json::json!(ab.kunde_bestellnr);
    v["bestelldatum"] = serde_json::json!(ab.kunde_bestelldatum.map(einvoice::de_date));
    v["liefertermin"] = serde_json::json!(ab.liefertermin.map(einvoice::de_date));
    v["anzahlung"] = serde_json::json!(down_payment_text(ab.anzahlung_art.as_deref(), ab.anzahlung_wert, ab.anzahlung_betrag));
    v["abweichungen"] = serde_json::json!(ab.positionen.iter().any(|l| l.abweichung.is_some()));
    v["entfallen"] = serde_json::json!(ab.entfallen);
    v["schluss"] = serde_json::json!(schluss.trim());
    if let Some(arr) = v["positionen"].as_array_mut() {
        for (p, l) in arr.iter_mut().zip(&ab.positionen) {
            p["liefertermin"] = serde_json::json!(l.liefertermin.map(einvoice::de_date));
            p["abweichung"] = serde_json::json!(l.abweichung.as_ref().map(|a| a.text.clone()));
        }
    }
    v
}

fn doc_of(ab: &CustomerAb, c: &invoice::Company, datum: NaiveDate, nummer: &str, kunde_nr: String) -> Doc {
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
        kaeufer: Party { id: kunde_nr, ..ab.kunde.clone() },
        kleinunternehmer: ab.kleinunternehmer,
        positionen: ab.positionen.iter().map(AbLine::to_line).collect(),
        bezug: None,
        projekt: ab.projekt_name.clone(),
        einleitung: ab.einleitung.clone().unwrap_or_else(|| ab.einleitung_standard.clone()),
        angebot: None,
        auftrag: None,
        kontakt: None,
        ansprechpartner: None,
    }
}

/// Preview of draft `id` as PDF: "ENTWURF" in place of the number and across
/// every page; nothing stored, no number taken. `user`: the clerk it would name.
pub async fn preview(db: &Db, store: &Store, id: i64, user: &str) -> Result<Vec<u8>> {
    ensure(db).await?;
    let clerk = super::clerk::of_user(db, user).await?;
    let mut tx = db.begin_read().await?;
    let ab = load(&mut tx, id).await?;
    if ab.status != DRAFT {
        return Err(invalid("Die Vorschau gibt es nur für Entwürfe; eine bestätigte Auftragsbestätigung als PDF öffnen"));
    }
    let today = super::today();
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::company(&mut tx, &ext, today, false).await?.ok_or_else(|| super::sales_company::none_on(today))?;
    let h = header(&mut tx, id, false).await?;
    let kunde_nr = customer_no(&mut tx, &h).await?;
    let mut doc = doc_of(&ab, &c, today, "ENTWURF", kunde_nr);
    doc.ansprechpartner = clerk.as_ref().map(super::clerk::line);
    let schluss = ab.schluss.clone().unwrap_or_else(|| ab.schluss_standard.clone());
    let data = template_data(&doc, &ab, &schluss);
    let logo = invoice::load_logo(&mut tx, c.logo_id).await?;
    drop(tx);
    let template = store.customer_ab_template()?;
    tokio::task::spawn_blocking(move || super::invoicepdf::render_draft(&template, &data, logo.as_ref(), today))
        .await
        .map_err(|e| anyhow!("PDF-Erzeugung abgebrochen: {e}"))?
}

/// The stored PDF of a confirmed AB: file name and bytes (SHA-256 checked).
pub async fn pdf(db: &Db, store: &Store, id: i64) -> Result<(String, Vec<u8>)> {
    ensure(db).await?;
    let r = db
        .query_one(&format!("SELECT Nummer, Datei, Sha256 FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Auftragsbestätigung {id} nicht gefunden")))?;
    let rel = r
        .text("datei")
        .filter(|d| !d.trim().is_empty())
        .ok_or_else(|| invalid("Ein Entwurf hat noch kein PDF: die Vorschau öffnen oder die Auftragsbestätigung bestätigen"))?;
    let path = store.path(rel.trim())?;
    let bytes = tokio::fs::read(&path).await.map_err(|e| not_found(format!("PDF {} nicht lesbar: {e}", path.display())))?;
    let sha = super::datasheets::sha256_hex(&bytes);
    if r.text("sha256").is_some_and(|s| !s.eq_ignore_ascii_case(sha.trim())) {
        return Err(conflict(format!("PDF {} wurde nach dem Bestätigen verändert (SHA-256 stimmt nicht)", path.display())));
    }
    Ok((format!("{}.pdf", text(&r, "nummer")), bytes))
}

// ---------------------------------------------------------------------------
// Confirm, cancel, invoice
// ---------------------------------------------------------------------------

/// Result of confirming.
#[derive(Debug, Clone, Serialize)]
pub struct Confirmed {
    pub id: i64,
    pub nummer: String,
    pub datei: String,
    pub sha256: String,
    pub summe_brutto: Decimal,
    pub anzahlung_betrag: Option<Decimal>,
    /// variants reserved
    pub reservierungen: usize,
    /// the material check right after (what is missing)
    pub material: Option<Material>,
    /// material not covered, with the ABs confirmed earlier that hold it
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnung: Option<String>,
}

/// Confirms draft `id`: number, VAT rates of today, down payment, clerk, PDF
/// stored, material reserved, status `bestaetigt` – all or nothing. Runs as
/// its own task (a dropped request cannot stop it between commit and keeping
/// the file).
pub async fn confirm(db: &Db, store: &Store, actor: &Actor, id: i64) -> Result<Confirmed> {
    ensure(db).await?;
    let (db2, store, actor) = (db.clone(), store.clone(), actor.clone());
    let mut r = tokio::spawn(async move { crate::db::retry_deadlock(|| confirm_now(&db2, &store, &actor, id)).await })
        .await
        .map_err(|e| anyhow!("Bestätigen abgebrochen: {e}"))??;
    r.material = material(db, id).await.ok();
    if let Some(m) = &r.material {
        r.warnung = shortage_warning(db, id, m).await.unwrap_or_else(|e| {
            tracing::warn!("Materialprüfung nach dem Bestätigen: {e:#}");
            None
        });
    }
    Ok(r)
}

/// „Material nicht gedeckt: 10k 0603 fehlt 2 (reserviert für AB2026-0001 (Kunde): 4 Stück)“
/// for the lines of AB `id` that are missing (None: everything is there).
async fn shortage_warning(db: &Db, id: i64, m: &Material) -> Result<Option<String>> {
    let short: Vec<&MaterialLine> = m.zeilen.iter().filter(|z| z.fehlt > Decimal::ZERO).collect();
    if short.is_empty() {
        return Ok(None);
    }
    let vs: Vec<i64> = short.iter().map(|z| z.variante_id).collect();
    let mut held = super::ab_reservation::of_variants(db, Some(&vs)).await?;
    let parts: Vec<String> = short
        .iter()
        .map(|z| {
            let others = held
                .get_mut(&z.variante_id)
                .map(|r| {
                    r.auftraege.retain(|a| a.kundenab_id != id);
                    r.text(None)
                })
                .unwrap_or_default();
            if others.is_empty() {
                format!("{} fehlt {}", z.bezeichnung, de_qty(z.fehlt))
            } else {
                format!("{} fehlt {} (reserviert für {})", z.bezeichnung, de_qty(z.fehlt), others.join(", "))
            }
        })
        .collect();
    Ok(Some(format!("Material nicht gedeckt: {}", parts.join("; "))))
}

async fn confirm_now(db: &Db, store: &Store, actor: &Actor, id: i64) -> Result<Confirmed> {
    let mut tx = db.begin(&actor.user).await?;
    let h = locked_draft(&mut tx, id).await?;
    let today = super::today();
    let ext = invoice::Ext::of_tx(&tx);
    let c = invoice::company(&mut tx, &ext, today, true).await?.ok_or_else(|| super::sales_company::none_on(today))?;
    if let Some(f) = &c.fehlt {
        return Err(invalid(f.clone()));
    }
    let small = c.kleinunternehmer;
    let mut ab = load(&mut tx, id).await?;
    if !ab.pruefung.is_empty() {
        return Err(invalid(format!("Nicht bestätigbar: {}", ab.pruefung.join("; "))));
    }
    // the rates valid today (a draft may be older than a change of rate)
    for l in ab.positionen.iter_mut() {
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
    ab.kleinunternehmer = small;
    let t = einvoice::totals(&ab.positionen.iter().map(AbLine::to_line).collect::<Vec<_>>(), small);
    ab.anzahlung_betrag = down_payment(ab.anzahlung_art.as_deref(), ab.anzahlung_wert, t.brutto);
    let nummer = sales::next_number(&mut tx, DocKind::CustomerAb, today.year()).await?;
    invoice::check_doc_number("Nummer der Auftragsbestätigung", &nummer)?;
    let kunde_nr = customer_no(&mut tx, &h).await?;
    let mut doc = doc_of(&ab, &c, today, &nummer, kunde_nr.clone());
    // the clerk (logged-in user) as snapshot, stored with the header below
    let clerk = super::clerk::of_user_tx(&mut tx, actor.person()).await?;
    doc.ansprechpartner = clerk.as_ref().map(super::clerk::line);
    let schluss = ab.schluss.clone().unwrap_or_else(|| ab.schluss_standard.clone());
    let data = template_data(&doc, &ab, &schluss);
    let logo = invoice::load_logo(&mut tx, c.logo_id).await?;
    let template = store.customer_ab_template()?;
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
    for l in &ab.positionen {
        tx.execute_owned(
            &format!("UPDATE {POS} SET USt_Satz = {}, Netto = {} WHERE ID = ?", decimal::param(Scale::Pct), decimal::param(Scale::Money)),
            vec![dval(l.ust_satz), dval(l.netto), Value::Int(l.id)],
        )
        .await?;
    }
    // the material, claimed with the confirmation (the AB still a draft: no lock trigger involved)
    let reserved = reserve_tx(&mut tx, &h, id).await?;
    let cl = |f: fn(&super::clerk::Clerk) -> Option<String>, n: usize| clerk.as_ref().and_then(f).map(|s| Value::Text(cut(&s, n))).unwrap_or(Value::NullOf(ColKind::Text));
    tx.execute_owned(
        &format!(
            "UPDATE {TABLE} SET Status = 'bestaetigt', Nummer = ?, Datum = ?, Kunde_Nr = ?, Einleitung = ?, Schluss = ?, Kleinunternehmer = ?, Firma_ID = ?, \
             Summe_Netto = {money}, Summe_USt = {money}, Summe_Brutto = {money}, Anzahlung_Betrag = {money}, Datei = ?, Sha256 = ?, \
             Bearbeiter_ID = ?, Bearbeiter = ?, Bearbeiter_Name = ?, Bearbeiter_Funktion = ?, Bearbeiter_Telefon = ?, Bearbeiter_Email = ?, \
             Abgeschlossen_Von = ?, Abgeschlossen_Am = ? WHERE ID = ?",
            money = decimal::param(Scale::Money)
        ),
        vec![
            Value::Text(nummer.clone()),
            Value::Date(today),
            opt_text(&cut(&kunde_nr, 30)),
            opt_text(&doc.einleitung),
            opt_text(&schluss),
            Value::Int(small as i64),
            Value::Int(c.id),
            dval(t.netto),
            dval(t.steuer),
            dval(t.brutto),
            ab.anzahlung_betrag.map(dval).unwrap_or(decimal::value(None)),
            Value::Text(rel.clone()),
            Value::Text(sha256.clone()),
            opt_int(clerk.as_ref().and_then(|c| c.benutzer_id)),
            cl(|c| c.benutzer.clone(), 50),
            cl(|c| Some(c.name.clone()), 100),
            cl(|c| c.funktion.clone(), 100),
            cl(|c| c.telefon.clone(), 50),
            cl(|c| c.email.clone(), 250),
            Value::Text(cut(&actor.user, 100)),
            Value::DateTime(crate::db::value::now()),
            Value::Int(id),
        ],
    )
    .await?;
    // the offer it comes from is accepted now
    if let Some(k) = ab.angebot_id {
        tx.execute(
            &format!("UPDATE {} SET Status = 'angenommen', Status_Am = ? WHERE Kosten_ID = ? AND Status = 'offen'", super::offer::TABLE),
            &[Value::Date(today), Value::Int(k)],
        )
        .await?;
    }
    tx.commit().await?;
    written.keep();
    tracing::info!("Auftragsbestätigung {nummer} bestätigt ({})", actor.user);
    Ok(Confirmed { id, nummer, datei: rel, sha256, summe_brutto: t.brutto, anzahlung_betrag: ab.anzahlung_betrag, reservierungen: reserved, material: None, warnung: None })
}

/// Cancels a confirmed AB (storniert, final) and releases its material. Not
/// while an invoice made from it is valid (cancel it or delete its draft first).
pub async fn cancel(db: &Db, actor: &Actor, id: i64, grund: Option<&str>) -> Result<CustomerAb> {
    ensure(db).await?;
    let grund = grund.map(str::trim).filter(|g| !g.is_empty());
    if let Some(g) = grund {
        invoice::check_len("Grund", g, 250)?;
    }
    let mut tx = db.begin(&actor.user).await?;
    let h = header(&mut tx, id, true).await?;
    let nummer = text(&h, "nummer");
    match text(&h, "status").as_str() {
        DRAFT => return Err(invalid("Ein Entwurf wird nicht storniert, sondern gelöscht")),
        CANCELLED => return Err(conflict(format!("Auftragsbestätigung {nummer} ist schon storniert"))),
        _ => {}
    }
    if let Some(r) = tx
        .query_one(
            &format!("SELECT r.ID, r.Nummer FROM {INVOICES} l JOIN elager_rechnung r ON r.ID = l.Rechnung_ID WHERE l.KundenAB_ID = ? AND r.Status <> 'storniert' ORDER BY r.ID"),
            &[Value::Int(id)],
        )
        .await?
    {
        return Err(conflict(format!(
            "Zu Auftragsbestätigung {nummer} gibt es die Rechnung {} – erst die Rechnung stornieren bzw. den Rechnungsentwurf löschen",
            r.text("nummer").unwrap_or_else(|| format!("im Entwurf #{}", r.int("id").unwrap_or_default()))
        )));
    }
    release_tx(&mut tx, id, "storniert").await?;
    tx.execute_owned(
        &format!("UPDATE {TABLE} SET Status = 'storniert', Status_Am = ?, Storno_Grund = ? WHERE ID = ?"),
        vec![Value::Date(super::today()), grund.map(|g| Value::Text(g.into())).unwrap_or(Value::NullOf(ColKind::Text)), Value::Int(id)],
    )
    .await?;
    tx.commit().await?;
    tracing::info!("Auftragsbestätigung {nummer} storniert ({})", actor.user);
    get(db, id).await
}

/// Result of AB → invoice.
#[derive(Debug, Clone, Serialize)]
pub struct Invoiced {
    pub rechnung_id: i64,
    /// the down payment deducted (gross), None: none deducted
    pub anzahlung_abgezogen: Option<Decimal>,
    pub warnung: Option<String>,
}

/// The lines deducting the down payment `amount` (gross) from an invoice of
/// `pos`: one negative line per VAT group, the amount split by the groups'
/// gross shares, net = gross / (1 + rate) (interim solution until a real
/// down-payment invoice exists – checked by the tax adviser).
fn down_payment_lines(pos: &[AbLine], amount: Decimal, nummer: &str, small: bool) -> Vec<LineInput> {
    let text = format!("abzüglich Anzahlung laut Auftragsbestätigung {nummer}");
    let line = |kat: &str, stufe: Option<String>, net: Decimal| LineInput {
        anlage_id: None,
        bezeichnung: text.clone(),
        beschreibung: None,
        menge: -Decimal::ONE,
        einheit: Some("C62".into()),
        einzelpreis: net,
        ust_kategorie: Some(kat.to_string()),
        ust_stufe: stufe,
        bauteilvariante_id: None,
        projektpos_id: None,
    };
    if small {
        return vec![line("E", None, amount)];
    }
    // gross per (category, level, rate), in the order of the lines
    let mut groups: Vec<(String, Option<String>, Decimal, Decimal)> = Vec::new();
    for l in pos.iter().filter(|l| l.netto > Decimal::ZERO) {
        let gross = l.netto + einvoice::round2(l.netto * l.ust_satz / Decimal::ONE_HUNDRED);
        match groups.iter_mut().find(|g| g.0 == l.ust_kategorie && g.1 == l.ust_stufe && g.2 == l.ust_satz) {
            Some(g) => g.3 += gross,
            None => groups.push((l.ust_kategorie.clone(), l.ust_stufe.clone(), l.ust_satz, gross)),
        }
    }
    let total: Decimal = groups.iter().map(|g| g.3).sum();
    if groups.is_empty() || total <= Decimal::ZERO {
        return vec![line("S", None, amount)];
    }
    let mut left = amount;
    let n = groups.len();
    groups
        .into_iter()
        .enumerate()
        .map(|(i, (kat, stufe, satz, gross))| {
            let share = if i + 1 == n { left } else { einvoice::round2(amount * gross / total) };
            left -= share;
            let net = einvoice::round2(share * Decimal::ONE_HUNDRED / (Decimal::ONE_HUNDRED + satz));
            line(&kat, stufe, net)
        })
        .collect()
}

/// AB → invoice: an invoice draft with the AB's customer snapshot, project
/// and all lines, referencing the AB ("Bezug: Auftragsbestätigung AB…") and
/// its offer; the AB becomes `berechnet` and its material is released. One
/// transaction with the AB (and its offer) locked, so two clicks at once make
/// one invoice. A second invoice – of the AB, or of its offer made directly –
/// only with `erneut` (cancelled ones do not count). `anzahlung_abziehen`
/// (default: when the AB names a down payment) adds the negative line
/// "abzüglich Anzahlung laut Auftragsbestätigung AB…".
pub async fn to_invoice(db: &Db, actor: &Actor, id: i64, erneut: bool, anzahlung_abziehen: Option<bool>) -> Result<Invoiced> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    header(&mut tx, id, true).await?;
    let ab = load(&mut tx, id).await?;
    let nummer = ab.nummer.clone().unwrap_or_default();
    match ab.status.as_str() {
        DRAFT => return Err(invalid("Ein Entwurf wird erst bestätigt, dann berechnet")),
        CANCELLED => return Err(invalid(format!("Auftragsbestätigung {nummer} ist storniert"))),
        _ => {}
    }
    if let Some(r) = ab.rechnungen.iter().find(|r| r.status != "storniert") {
        if !erneut {
            return Err(conflict(format!(
                "Zu Auftragsbestätigung {nummer} gibt es schon die Rechnung {} – eine weitere nur nach Rückfrage (erneut: true)",
                r.nummer.clone().unwrap_or_else(|| format!("im Entwurf #{}", r.id))
            )));
        }
    }
    // the offer invoiced directly (or through another AB): the same offer twice
    if let Some(k) = ab.angebot_id {
        if tx.schema.has_table(super::offer::TABLE) {
            tx.query(&format!("SELECT ID FROM {} WHERE Kosten_ID = ?{}", super::offer::TABLE, invoice::lock_suffix(tx.backend)), &[Value::Int(k)]).await?;
        }
        if let Some(r) = offer_invoice(&mut tx, k, Some(id)).await? {
            if !erneut {
                return Err(conflict(format!(
                    "Angebot {} ist schon mit der Rechnung {r} berechnet – eine weitere Rechnung zu Auftragsbestätigung {nummer} nur nach Rückfrage (erneut: true)",
                    ab.angebot_nummer.clone().unwrap_or_default()
                )));
            }
        }
    }
    let anzahlung = ab.anzahlung_betrag.filter(|a| *a > Decimal::ZERO);
    let abziehen = anzahlung.is_some() && anzahlung_abziehen.unwrap_or(true);
    let mut positionen: Vec<LineInput> = ab.positionen.iter().map(AbLine::to_invoice_input).collect();
    if let (true, Some(a)) = (abziehen, anzahlung) {
        positionen.extend(down_payment_lines(&ab.positionen, a, &nummer, ab.kleinunternehmer));
    }
    let n = invoice::NewDraft {
        adr_id: ab.adr_id,
        projekt_id: None,
        projekt_positionen: ProjectLines::Keine,
        leistung_von: None,
        leistung_bis: None,
        positionen: Some(positionen),
        kosten_id: ab.angebot_id,
    };
    let ext = invoice::Ext::of_tx(&tx);
    let mut kunde = ab.kunde.clone();
    kunde.id = ab.kunde_nr.clone().unwrap_or_default();
    let rid = invoice::create_draft_tx(&mut tx, &ext, &n, Some(&kunde)).await?;
    if let (Some(p), true) = (ab.projekt_id, ext.projekt) {
        tx.execute("UPDATE elager_rechnung SET Projekt_ID = ? WHERE ID = ?", &[Value::Int(p), Value::Int(rid)]).await?;
    }
    tx.execute(&format!("INSERT INTO {INVOICES} (KundenAB_ID, Rechnung_ID) VALUES (?, ?)"), &[Value::Int(id), Value::Int(rid)]).await?;
    release_tx(&mut tx, id, "berechnet").await?;
    if ab.status == CONFIRMED {
        tx.execute(&format!("UPDATE {TABLE} SET Status = 'berechnet', Status_Am = ? WHERE ID = ?"), &[Value::Date(super::today()), Value::Int(id)]).await?;
    }
    tx.commit().await?;
    tracing::info!("Auftragsbestätigung {nummer} → Rechnungsentwurf #{rid} ({})", actor.user);
    let warnung = match (anzahlung, abziehen) {
        (Some(a), false) => Some(format!(
            "Die Anzahlung von {} laut Auftragsbestätigung {nummer} ist in der Rechnung nicht abgezogen – vor dem Ausstellen prüfen",
            super::invoice_mail::de_amount(a, "EUR")
        )),
        (Some(_), true) if !ab.kleinunternehmer => {
            Some("Anzahlung als Minusposition je Steuersatz abgezogen (Übergangslösung bis zur Anzahlungsrechnung) – Beträge und Steuer vor dem Ausstellen prüfen".into())
        }
        _ => None,
    };
    Ok(Invoiced { rechnung_id: rid, anzahlung_abgezogen: anzahlung.filter(|_| abziehen), warnung })
}

// ---------------------------------------------------------------------------
// E-mail
// ---------------------------------------------------------------------------

/// Placeholders of the e-mail template, with what they stand for.
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("anrede", "nur im Text: Anrede des ersten Empfängers, z. B. „Sehr geehrte Frau Muster,“"),
    ("nummer", "Nummer der Auftragsbestätigung"),
    ("bezeichnung", "Bezeichnung"),
    ("datum", "Datum der Auftragsbestätigung"),
    ("liefertermin", "Liefertermin"),
    ("angebot", "Nummer des Angebots"),
    ("bestellnr", "Bestellnummer des Kunden"),
    ("betrag", "Gesamtbetrag (brutto)"),
    ("netto", "Summe netto"),
    ("anzahlung", "Anzahlung (brutto)"),
    ("kunde", "Name des Kunden"),
    ("kundennummer", "Kundennummer"),
    ("projekt", "Projekt"),
    ("firma", "eigener Firmenname"),
    ("sachbearbeiter", "Name des Sachbearbeiters (angemeldeter Benutzer, Anzeigename)"),
    ("sachbearbeiter_funktion", "Funktion des Sachbearbeiters"),
    ("sachbearbeiter_telefon", "Telefon des Sachbearbeiters"),
    ("sachbearbeiter_email", "E-Mail des Sachbearbeiters"),
];

pub const DEFAULT_SUBJECT: &str = "Auftragsbestätigung {{nummer}}";
pub const DEFAULT_TEXT: &str = "{{anrede}}\n\nvielen Dank für Ihren Auftrag. Anbei erhalten Sie unsere Auftragsbestätigung {{nummer}} vom {{datum}} über {{betrag}}.\n\n\
Bitte prüfen Sie die Angaben; weicht etwas von Ihrer Bestellung ab, geben Sie uns bitte kurz Bescheid.\n\nMit freundlichen Grüßen\n{{firma}}";

/// Longest mail text accepted (characters).
pub const MAX_MAIL_TEXT: usize = super::invoice_mail::MAX_TEXT;

fn de_date(d: Option<NaiveDate>) -> String {
    d.map(einvoice::de_date).unwrap_or_default()
}

/// The placeholder values of an AB. A draft has no number or date yet: those
/// placeholders stay as written and are filled when it is sent.
pub fn values(o: &CustomerAb, firma: &str, anrede: &str) -> Vec<(&'static str, String)> {
    let mut v = vec![
        ("anrede", anrede.to_string()),
        ("bezeichnung", o.bezeichnung.clone()),
        ("betrag", super::invoice_mail::de_amount(o.summe_brutto.unwrap_or(o.summen.brutto), "EUR")),
        ("netto", super::invoice_mail::de_amount(o.summe_netto.unwrap_or(o.summen.netto), "EUR")),
        ("anzahlung", o.anzahlung_betrag.map(|a| super::invoice_mail::de_amount(a, "EUR")).unwrap_or_default()),
        ("liefertermin", de_date(o.liefertermin)),
        ("angebot", o.angebot_nummer.clone().unwrap_or_default()),
        ("bestellnr", o.kunde_bestellnr.clone().unwrap_or_default()),
        ("kunde", o.kunde.name.clone()),
        ("kundennummer", o.kunde_nr.clone().unwrap_or_default()),
        ("projekt", o.projekt_name.clone().unwrap_or_default()),
        ("firma", firma.to_string()),
    ];
    if o.status != DRAFT {
        v.push(("nummer", o.nummer.clone().unwrap_or_default()));
        v.push(("datum", de_date(o.datum)));
    }
    v
}

/// Why `o` cannot be sent (None: it can; a draft is confirmed first).
fn refusal(o: &CustomerAb) -> Option<String> {
    match o.status.as_str() {
        CANCELLED => Some(format!("Auftragsbestätigung {} ist storniert und wird nicht versendet", o.nummer.clone().unwrap_or_default())),
        _ => None,
    }
}

/// The send log, newest first.
pub async fn log(db: &Db, id: i64) -> Result<Vec<LogEntry>> {
    let rows = db
        .query(
            &format!("SELECT ID, Zeit, An, Bcc, Absender, Betreff, Message_ID, Benutzer, Ok, Fehler, Konto FROM {LOG} WHERE KundenAB_ID = ? ORDER BY Zeit DESC, ID DESC"),
            &[Value::Int(id)],
        )
        .await?;
    Ok(rows
        .iter()
        .map(|r| {
            let t = |k: &str| opt_t(r, k);
            LogEntry {
                id: r.int("id").unwrap_or_default(),
                art: "Auftragsbestätigung".into(),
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

/// Per AB: successful sends and the time of the last one.
async fn summary(db: &Db) -> Result<std::collections::HashMap<i64, (i64, Option<String>)>> {
    let mut m = std::collections::HashMap::new();
    for r in db.query(&format!("SELECT KundenAB_ID AS id, COUNT(*) AS n, MAX(Zeit) AS zuletzt FROM {LOG} WHERE Ok = 1 GROUP BY KundenAB_ID"), &[]).await? {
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
    konto: Option<&'a str>,
}

async fn write_log(db: &Db, actor: &Actor, id: i64, a: &Attempt<'_>) -> Result<i64> {
    let mut tx = db.begin(&actor.user).await?;
    let opt = |s: Option<&str>, n: usize| s.map(|s| Value::Text(cut(s, n))).unwrap_or(Value::Null);
    let mut d = crud::Data::new();
    d.insert("kundenab_id".into(), Value::Int(id));
    d.insert("zeit".into(), Value::DateTime(crate::db::value::now()));
    d.insert("an".into(), Value::Text(cut(a.an, 500)));
    d.insert("bcc".into(), opt(a.bcc, 250));
    d.insert("absender".into(), Value::Text(cut(a.absender, 250)));
    d.insert("betreff".into(), Value::Text(cut(a.betreff, 255)));
    d.insert("message_id".into(), opt(a.message_id, 255));
    d.insert("benutzer".into(), Value::Text(cut(&actor.user, 100)));
    d.insert("ok".into(), Value::Int(a.fehler.is_none() as i64));
    d.insert("fehler".into(), opt(a.fehler, 4000));
    d.insert("konto".into(), opt(a.konto, 32));
    let n = crud::insert(&mut tx, LOG, &d).await?;
    tx.commit().await?;
    Ok(n)
}

/// The send dialog prefilled.
#[derive(Debug, Clone, Serialize)]
pub struct Prepared {
    pub kundenab_id: i64,
    pub nummer: Option<String>,
    /// a draft: sending confirms it first (number, PDF, reservation)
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
    pub schon_versendet: bool,
    /// the clerk the mail names (stored when confirmed, else the user who sends)
    pub sachbearbeiter: Option<super::clerk::Clerk>,
}

/// Company name, e-mail and the defaults valid today.
async fn company_now(db: &Db) -> Result<(String, Option<String>, Settings)> {
    let set = settings(db).await?;
    Ok(match super::sales_company::valid_on(db, super::today()).await? {
        Some(c) => (c.name.clone().unwrap_or_default(), c.email.clone(), set),
        None => (String::new(), None, set),
    })
}

/// The clerk a mail of `o` names: the snapshot, else the user's profile.
async fn clerk_for(db: &Db, o: &CustomerAb, user: &str) -> Result<Option<super::clerk::Clerk>> {
    match &o.sachbearbeiter {
        Some(c) => Ok(Some(c.clone())),
        None => super::clerk::of_user(db, user).await,
    }
}

/// Prefilled data of the send dialog.
pub async fn prepare(db: &Db, status: mail::Status, actor: &Actor, id: i64) -> Result<Prepared> {
    let o = get(db, id).await?;
    if let Some(why) = refusal(&o) {
        return Err(invalid(why));
    }
    let (firma, own_mail, set) = company_now(db).await?;
    let bcc = status.bcc.clone().or(own_mail);
    let r = super::address_emails::resolve_rows(db, o.adr_id, super::address_emails::FOR_OFFER).await?;
    let clerk = clerk_for(db, &o, actor.person()).await?;
    let mut vals = values(&o, &firma, &salutation_of(r.rows.first()));
    vals.extend(super::clerk::values(clerk.as_ref()));
    let s = own(&set.mail_betreff).unwrap_or_else(|| DEFAULT_SUBJECT.into());
    let t = super::clerk::drop_empty_lines(&own(&set.mail_text).unwrap_or_else(|| DEFAULT_TEXT.into()), clerk.as_ref());
    let sig = super::mail_footer::rendered(db, clerk.as_ref()).await?;
    Ok(Prepared {
        kundenab_id: id,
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
        schon_versendet: o.versendet,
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
    #[serde(default)]
    pub betreff: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub confirm: bool,
    /// required when it was already sent successfully
    #[serde(default)]
    pub erneut: bool,
    /// a draft: confirm it first (number, PDF, reservation); without it a draft is refused
    #[serde(default)]
    pub bestaetigen: bool,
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
            return Err(conflict("Diese Auftragsbestätigung wird gerade versendet: bitte warten"));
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

/// Sends AB `id` by e-mail with its stored PDF (a draft is confirmed first
/// when `bestaetigen` is set, after recipients, BCC, subject and text were
/// checked). Every attempt from the PDF on is logged.
pub async fn send(db: &Db, store: &Store, cfg: Result<mail::Config>, actor: &Actor, id: i64, req: &SendRequest) -> Result<Sent> {
    if !req.confirm {
        return Err(invalid("Versand braucht die ausdrückliche Bestätigung (confirm: true): Empfänger und Text vorher prüfen"));
    }
    ensure(db).await?;
    let mut o = get(db, id).await?;
    if let Some(why) = refusal(&o) {
        return Err(invalid(why));
    }
    let mut cfg = cfg.map_err(|e| invalid(e.to_string()))?;
    let _guard = SendingGuard::take(db, id)?;
    let draft = o.status == DRAFT;
    if draft && !req.bestaetigen {
        return Err(invalid("Ein Entwurf wird vor dem Versand bestätigt (Nummer, PDF, Reservierung): bestaetigen: true"));
    }
    if !draft && o.versendet && !req.erneut {
        let prev = o.versand.iter().find(|e| e.ok);
        return Err(conflict(format!(
            "Auftragsbestätigung {} wurde schon {}versendet: erneut senden nur nach Rückfrage (erneut: true)",
            o.nummer.clone().unwrap_or_default(),
            prev.map(|p| format!("am {} an {} ", p.zeit.clone().unwrap_or_default(), p.an)).unwrap_or_default()
        )));
    }
    // everything that can be checked is checked before a draft is confirmed for good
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
    // the clerk as it will be stored when confirming (a confirmed AB keeps its own)
    let clerk = clerk_for(db, &o, actor.person()).await?;
    let (reply, reply_note) = super::clerk::checked_reply_to(db, clerk.as_ref(), &cfg.sender).await?;
    if reply.is_some() {
        cfg.reply_to = reply;
    }
    let footer = super::mail_footer::rendered(db, clerk.as_ref()).await?;
    let (text_tpl, given) = match req.text.as_deref() {
        None => (super::clerk::drop_empty_lines(&own(&set.mail_text).unwrap_or_else(|| DEFAULT_TEXT.into()), clerk.as_ref()), false),
        Some(t) if t.trim().is_empty() => return Err(invalid("Text ist leer")),
        Some(t) => (t.to_string(), true),
    };
    let rendered = |o: &CustomerAb| -> Result<(String, String)> {
        let mut vals = values(o, &firma, &anrede);
        vals.extend(super::clerk::values(clerk.as_ref()));
        let body = render(&text_tpl, &vals);
        let t = match given {
            false => super::mail_footer::append(&body, footer.as_deref()),
            true => super::mail_footer::ensure(&body, footer.as_deref()),
        };
        let b = render_subject(&subject_tpl, &vals);
        if t.chars().count() > MAX_MAIL_TEXT {
            return Err(invalid(format!("Text: höchstens {MAX_MAIL_TEXT} Zeichen")));
        }
        // a number and a date are at most 40 + 10 characters
        let margin = if o.status == DRAFT { 50 } else { 0 };
        if b.chars().count() + margin > 255 {
            return Err(invalid("Betreff: höchstens 255 Zeichen (mit Nummer und Datum)"));
        }
        Ok((b, t))
    };
    rendered(&o)?;
    if draft {
        confirm(db, store, actor, id).await?;
        o = get(db, id).await?;
    }
    let (betreff, text_out) = rendered(&o)?;
    let nummer = o.nummer.clone().unwrap_or_default();
    let absender = cfg.sender.to_string();
    let (name, bytes) = match pdf(db, store, id).await {
        Ok(p) => p,
        Err(e) => {
            let msg = e.to_string();
            let a = Attempt { an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: None, fehler: Some(&msg), konto: cfg.konto.as_deref() };
            if let Err(le) = write_log(db, actor, id, &a).await {
                tracing::error!("Versandprotokoll zu Auftragsbestätigung #{id} nicht geschrieben: {le}");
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
    match mail::send_message(&cfg, &out).await {
        Ok((mid, copy)) => {
            tracing::info!("Auftragsbestätigung {nummer} per E-Mail an {an_text} versendet von {} ({mid})", actor.user);
            let a = Attempt { an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: Some(&mid), fehler: None, konto: cfg.konto.as_deref() };
            let (log_id, warnung) = match write_log(db, actor, id, &a).await {
                Ok(l) => (l, None),
                Err(e) => {
                    tracing::error!("Versandprotokoll zu Auftragsbestätigung #{id} ({mid}) nicht geschrieben: {e}");
                    let k = key(db, id);
                    let mut v = UNLOGGED.lock().unwrap_or_else(|e| e.into_inner());
                    if !v.contains(&k) {
                        v.push(k);
                    }
                    (0, Some(format!("Die E-Mail wurde versendet (Message-ID {mid}), das Versandprotokoll ließ sich aber nicht schreiben: {e}")))
                }
            };
            if let Some(c) = copy {
                c.spawn_for(o.projekt_id.into_iter().collect(), BELEG, id);
            }
            Ok(Sent { ok: true, nummer, message_id: mid, an: an_text, bcc: bcc_text, anhang: name, protokoll_id: log_id, warnung: super::invoice_mail::join_notes(warnung, reply_note) })
        }
        Err(e) => {
            let msg = e.to_string();
            let a = Attempt { an: &an_text, bcc: bcc_text.as_deref(), absender: &absender, betreff: &betreff, message_id: None, fehler: Some(&msg), konto: cfg.konto.as_deref() };
            if let Err(le) = write_log(db, actor, id, &a).await {
                tracing::error!("Versandprotokoll zu Auftragsbestätigung #{id} nicht geschrieben: {le}");
            }
            Err(conflict(msg))
        }
    }
}

#[cfg(test)]
#[path = "customer_ab_tests.rs"]
pub(crate) mod tests;
