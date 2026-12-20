// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Prepayments to suppliers (Vorkasse, geleistete Anzahlungen; DDL v49,
//! `docs/BUCHHALTUNG.md`, "Vorkasse"). Decisions of the user (20.12.2026):
//!
//! * A payment before the supplier's invoice is booked on its own day to the
//!   booking case `anzahlung` ("Geleistete Anzahlungen"): **Geleistete
//!   Anzahlungen an Bank, Kasse, PayPal bzw. Privateinlagen** – with or
//!   without a document: on an order (the supplier's order number
//!   `bestellen.Auftrag`, the purchase order `BE…`, EleLa's order line), on a
//!   document still `neu`, or on a released document whose date is later
//!   than the payment ([`incoming::record_payment`] routes such a payment
//!   here). Optional fee (`nebenkosten_geldverkehr`), optional text, the
//!   flag `anlage` (paid for a fixed asset).
//! * At the release of a matching document the prepayment is reclassified:
//!   **Verbindlichkeiten an Geleistete Anzahlungen**, dated the release
//!   booking (never before the payment), `Belegart` `Zahlung`, with
//!   `Eingangsbeleg_ID` – one row in `elager_vorkasse_verrechnung` per use.
//!   Which prepayments a release takes ([`plan_release`]): the ones chosen,
//!   else those assigned to the document and the open ones of the same
//!   supplier with its purchase order or order number (compared like
//!   `we_re::norm_order`). A document takes **at most its gross**: what is
//!   left of a prepayment stays open for later documents of the supplier
//!   (partial invoices: 1000 € prepaid, invoices of 300 € and 700 €).
//! * An assignment to a document ends with its release: a prepayment the
//!   release does not take is no longer assigned (warning) – an open
//!   prepayment never points to a released document.
//! * A released document paid before its date: prepayment and
//!   reclassification at once (at most what is open; the rest stays open).
//! * Reversal ([`cancel`]): the active reclassifications, the prepayment and
//!   its fee are mirrored (`Zahlungsstorno`). A cancelled document
//!   (`incoming::cancel`) reverses its reclassification with its other
//!   bookings; that use is reversed, the prepayment open again
//!   ([`on_doc_cancel_tx`]). One use alone is taken back by cancelling its
//!   reclassification ([`unclear_tx`], `incoming::cancel_payment`).
//! * Status (`offen`, `teilweise`, `verrechnet`, `storniert`) is derived
//!   from the rows, never stored.
//! * EÜR (cash principle, [`bookings_for_euer`]): the prepayment is the
//!   outflow – an expense in the month of the payment, split on the expense
//!   accounts of the documents that used it **by the end of the report
//!   period**; the part not used by then on the prepayment account itself
//!   (Steuerberater prüft). A later use changes no earlier report. A
//!   prepayment for a fixed asset is no expense at all (the depreciation
//!   is). Release and reclassification move no money.

use super::incoming::{self, IncomingDoc};
use super::invoice::{date, dcol, dec, dval, insert, lock_suffix, opt_int, opt_text, text};
use super::journal::{self, Accounts, Booking, Post, BANK, BANK_FEES, PAYPAL};
use super::we_re::norm_order;
use super::{conflict, invalid, not_found, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Row, RowExt, Tx, Value};
use anyhow::{anyhow, Result};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const TABLE: &str = crate::db::ddl_vorkasse::TABLE;
/// The uses of the prepayments by released documents.
pub const CLEARING: &str = crate::db::ddl_vorkasse::CLEARING;
/// Booking case of the prepayments (Geleistete Anzahlungen).
pub const CASE: &str = "anzahlung";
/// `konto` of a prepayment the owner paid with private money.
pub const PRIVATE: &str = "privat";

/// Derived status.
pub const OPEN: &str = "offen";
pub const PARTLY: &str = "teilweise";
pub const CLEARED: &str = "verrechnet";
pub const CANCELLED: &str = "storniert";

/// How a release found a prepayment.
pub const RULE_CHOSEN: &str = "auswahl";
pub const RULE_DOC: &str = "beleg";
pub const RULE_ORDER: &str = "bestellung";
pub const RULE_NUMBER: &str = "auftrag";

const NEEDS_V49: &str = "Die Vorkasse fehlt (ElagER-Erweiterung v49): ElagER einmal mit beschreibbarer Datenbank starten";

/// The tables exist (DDL v49) with the journal and the incoming documents.
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE) && schema.has_table(CLEARING) && incoming::available(schema)
}

fn require(schema: &crate::db::Schema) -> Result<()> {
    match available(schema) {
        true => Ok(()),
        false => Err(conflict(NEEDS_V49)),
    }
}

fn de(d: NaiveDate) -> String {
    super::einvoice::de_date(d)
}

fn cut(s: &str, n: usize) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(n).collect::<String>().trim_end().to_string()
}

fn money(d: Decimal) -> Decimal {
    decimal::fixed(d, Scale::Money)
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// One use of a prepayment by a released document (its reclassification).
#[derive(Debug, Clone, Serialize, Default)]
pub struct Clearing {
    pub id: i64,
    pub eingangsbeleg_id: i64,
    pub eingangsbeleg_nr: Option<String>,
    /// the reclassification (Verbindlichkeiten an Geleistete Anzahlungen)
    pub buchung_id: i64,
    pub buchungsnr: Option<String>,
    pub am: Option<NaiveDate>,
    pub betrag: Decimal,
    /// its reversal (document cancelled, use taken back, prepayment cancelled)
    pub storno_id: Option<i64>,
}

/// A prepayment with what is derived from its bookings.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Prepayment {
    pub id: i64,
    pub adr_id: i64,
    pub lieferant_name: Option<String>,
    pub lieferant_auftrag: Option<String>,
    pub bestellung_id: Option<i64>,
    pub bestellung_nr: Option<String>,
    pub bestellen_id: Option<i64>,
    /// assigned to this document (not released yet)
    pub eingangsbeleg_id: Option<i64>,
    pub eingangsbeleg_nr: Option<String>,
    pub am: Option<NaiveDate>,
    pub betrag: Decimal,
    /// bank | kasse | paypal | privat
    pub konto: String,
    pub bankkonto_id: Option<i64>,
    pub kontenrahmen: String,
    /// paid for a fixed asset (no expense in the EÜR)
    pub anlage: bool,
    /// the prepayment account debited (Geleistete Anzahlungen)
    pub anzahlungskonto: String,
    pub buchung_id: i64,
    pub buchungsnr: Option<String>,
    pub gebuehr_id: Option<i64>,
    /// used by released documents (not reversed)
    pub verrechnet: Decimal,
    /// still open for later documents (0 when cancelled)
    pub rest: Decimal,
    /// day of the last use not reversed
    pub verrechnet_am: Option<NaiveDate>,
    /// every use, reversed ones too
    pub verrechnungen: Vec<Clearing>,
    pub storno_id: Option<i64>,
    /// offen | teilweise | verrechnet | storniert
    pub status: String,
    pub text: Option<String>,
    pub erfasst_von: Option<String>,
    pub erfasst_am: Option<String>,
}

impl Prepayment {
    /// Not cancelled and something left to use.
    pub fn usable(&self) -> bool {
        self.storno_id.is_none() && self.rest > Decimal::ZERO
    }

    fn active(&self) -> impl Iterator<Item = &Clearing> {
        self.verrechnungen.iter().filter(|c| c.storno_id.is_none())
    }

    fn derive(&mut self) {
        self.verrechnet = money(self.active().map(|c| c.betrag).sum());
        self.verrechnet_am = self.active().filter_map(|c| c.am).max();
        self.rest = match self.storno_id {
            Some(_) => money(Decimal::ZERO),
            None => money(self.betrag - self.verrechnet),
        };
        self.status = match self.storno_id {
            Some(_) => CANCELLED,
            None if self.rest <= Decimal::ZERO => CLEARED,
            None if self.verrechnet > Decimal::ZERO => PARTLY,
            None => OPEN,
        }
        .to_string();
    }

    fn label(&self) -> String {
        format!("{} vom {}", journal::money(self.betrag), self.am.map(de).unwrap_or_default())
    }
}

fn select_sql(b: crate::db::Backend) -> String {
    format!(
        "SELECT v.ID, v.Adr_ID, COALESCE(a.Firma, a.Bezeichnung) AS lieferant_name, v.Lieferant_Auftrag, v.Bestellung_ID, o.Nummer AS bestellung_nr, \
         v.Bestellen_ID, v.Eingangsbeleg_ID, e.Belegnr AS eingangsbeleg_nr, v.Am, {}, v.Konto, v.Bankkonto_ID, v.Kontenrahmen, v.Anlage, j.Soll_Konto AS anzahlungskonto, \
         v.Buchung_ID, j.Buchungsnr AS buchungsnr, v.Gebuehr_ID, v.Storno_ID, v.Text, v.Erfasst_Von, v.Erfasst_Am \
         FROM {TABLE} v LEFT JOIN adr a ON a.ID = v.Adr_ID LEFT JOIN {} o ON o.ID = v.Bestellung_ID LEFT JOIN {} e ON e.ID = v.Eingangsbeleg_ID \
         LEFT JOIN {} j ON j.ID = v.Buchung_ID",
        dcol(b, "v.Betrag"),
        super::purchase_order::TABLE,
        incoming::TABLE,
        journal::TABLE
    )
}

fn of(r: &Row) -> Result<Prepayment> {
    let opt = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(Prepayment {
        id: r.int("id").unwrap_or_default(),
        adr_id: r.int("adr_id").unwrap_or_default(),
        lieferant_name: opt("lieferant_name"),
        lieferant_auftrag: opt("lieferant_auftrag"),
        bestellung_id: r.int("bestellung_id"),
        bestellung_nr: opt("bestellung_nr"),
        bestellen_id: r.int("bestellen_id"),
        eingangsbeleg_id: r.int("eingangsbeleg_id"),
        eingangsbeleg_nr: opt("eingangsbeleg_nr"),
        am: date(r, "am"),
        betrag: money(dec(r, "betrag")?.unwrap_or_default()),
        konto: text(r, "konto"),
        bankkonto_id: r.int("bankkonto_id"),
        kontenrahmen: text(r, "kontenrahmen"),
        anlage: r.int("anlage").unwrap_or(0) != 0,
        anzahlungskonto: text(r, "anzahlungskonto"),
        buchung_id: r.int("buchung_id").unwrap_or_default(),
        buchungsnr: opt("buchungsnr"),
        gebuehr_id: r.int("gebuehr_id"),
        storno_id: r.int("storno_id"),
        text: opt("text"),
        erfasst_von: opt("erfasst_von"),
        erfasst_am: opt("erfasst_am"),
        ..Default::default()
    })
}

/// Reads the rows of `sql` (a [`select_sql`] with conditions) with their uses.
async fn load(tx: &mut Tx, sql: &str, params: &[Value]) -> Result<Vec<Prepayment>> {
    let mut out: Vec<Prepayment> = tx.query(sql, params).await?.iter().map(of).collect::<Result<_>>()?;
    let ids: Vec<i64> = out.iter().map(|p| p.id).collect();
    let mut by: HashMap<i64, Vec<Clearing>> = HashMap::new();
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        let sql = format!(
            "SELECT c.ID, c.Vorkasse_ID, c.Eingangsbeleg_ID, e.Belegnr AS eingangsbeleg_nr, c.Buchung_ID, j.Buchungsnr AS buchungsnr, j.Belegdatum AS am, {}, c.Storno_ID \
             FROM {CLEARING} c LEFT JOIN {} e ON e.ID = c.Eingangsbeleg_ID LEFT JOIN {} j ON j.ID = c.Buchung_ID WHERE c.Vorkasse_ID IN ({marks}) ORDER BY c.ID",
            dcol(tx.backend, "c.Betrag"),
            incoming::TABLE,
            journal::TABLE
        );
        for r in tx.query(&sql, &params).await? {
            by.entry(r.int("vorkasse_id").unwrap_or_default()).or_default().push(Clearing {
                id: r.int("id").unwrap_or_default(),
                eingangsbeleg_id: r.int("eingangsbeleg_id").unwrap_or_default(),
                eingangsbeleg_nr: r.text("eingangsbeleg_nr").map(|s| s.trim().to_string()),
                buchung_id: r.int("buchung_id").unwrap_or_default(),
                buchungsnr: r.text("buchungsnr"),
                am: date(&r, "am"),
                betrag: money(dec(&r, "betrag")?.unwrap_or_default()),
                storno_id: r.int("storno_id"),
            });
        }
    }
    for p in &mut out {
        p.verrechnungen = by.remove(&p.id).unwrap_or_default();
        p.derive();
    }
    Ok(out)
}

async fn get_tx(tx: &mut Tx, id: i64) -> Result<Prepayment> {
    load(tx, &format!("{} WHERE v.ID = ?", select_sql(tx.backend)), &[Value::Int(id)])
        .await?
        .pop()
        .ok_or_else(|| not_found(format!("Vorkasse {id} nicht gefunden")))
}

/// One prepayment.
pub async fn get(db: &Db, id: i64) -> Result<Prepayment> {
    require(&*db.schema().await)?;
    let mut tx = db.begin_read().await?;
    get_tx(&mut tx, id).await
}

/// Filter of [`list`].
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Filter {
    pub adr_id: Option<i64>,
    pub eingangsbeleg_id: Option<i64>,
    pub bestellung_id: Option<i64>,
    pub bestellen_id: Option<i64>,
    /// the supplier's order number (compared on letters and digits)
    pub auftrag: Option<String>,
    /// offen | teilweise | verrechnet | storniert
    pub status: Option<String>,
}

/// Prepayments, newest first.
pub async fn list(db: &Db, f: &Filter) -> Result<Vec<Prepayment>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    if let Some(s) = f.status.as_deref().filter(|s| ![OPEN, PARTLY, CLEARED, CANCELLED].contains(s)) {
        return Err(invalid(format!("Status „{s}“ unbekannt: offen, teilweise, verrechnet oder storniert")));
    }
    let mut sql = format!("{} WHERE 1 = 1", select_sql(db.backend));
    let mut p = Vec::new();
    for (col, v) in [("v.Adr_ID", f.adr_id), ("v.Bestellung_ID", f.bestellung_id), ("v.Bestellen_ID", f.bestellen_id)] {
        if let Some(v) = v {
            sql.push_str(&format!(" AND {col} = ?"));
            p.push(Value::Int(v));
        }
    }
    // a document: assigned to it or used by it
    if let Some(e) = f.eingangsbeleg_id {
        sql.push_str(&format!(" AND (v.Eingangsbeleg_ID = ? OR v.ID IN (SELECT Vorkasse_ID FROM {CLEARING} WHERE Eingangsbeleg_ID = ?))"));
        p.extend([Value::Int(e), Value::Int(e)]);
    }
    sql.push_str(" ORDER BY v.Am DESC, v.ID DESC");
    let mut tx = db.begin_read().await?;
    let mut out = load(&mut tx, &sql, &p).await?;
    if let Some(s) = f.status.as_deref() {
        out.retain(|x| x.status == s);
    }
    if let Some(a) = f.auftrag.as_deref().map(norm_order).filter(|a| !a.is_empty()) {
        out.retain(|x| x.lieferant_auftrag.as_deref().map(norm_order).as_deref() == Some(a.as_str()));
    }
    Ok(out)
}

/// The prepayments of documents `ids` – assigned to one or used by one
/// (also reversed uses and cancelled prepayments), by document.
pub(crate) async fn of_docs_tx(tx: &mut Tx, ids: &[i64]) -> Result<BTreeMap<i64, Vec<Prepayment>>> {
    let mut by: BTreeMap<i64, Vec<Prepayment>> = BTreeMap::new();
    if ids.is_empty() || !available(&tx.schema) {
        return Ok(by);
    }
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let mut params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        params.extend(chunk.iter().map(|i| Value::Int(*i)));
        let sql = format!(
            "{} WHERE v.Eingangsbeleg_ID IN ({marks}) OR v.ID IN (SELECT Vorkasse_ID FROM {CLEARING} WHERE Eingangsbeleg_ID IN ({marks})) ORDER BY v.Am, v.ID",
            select_sql(tx.backend)
        );
        for p in load(tx, &sql, &params).await? {
            let docs: BTreeSet<i64> = p.eingangsbeleg_id.into_iter().chain(p.verrechnungen.iter().map(|c| c.eingangsbeleg_id)).filter(|d| chunk.contains(d)).collect();
            for d in docs {
                by.entry(d).or_default().push(p.clone());
            }
        }
    }
    Ok(by)
}

/// [`of_docs_tx`] in a read transaction of its own.
pub(crate) async fn of_docs(db: &Db, ids: &[i64]) -> Result<BTreeMap<i64, Vec<Prepayment>>> {
    if ids.is_empty() || !available(&*db.schema().await) {
        return Ok(BTreeMap::new());
    }
    let mut tx = db.begin_read().await?;
    of_docs_tx(&mut tx, ids).await
}

/// The prepayment a journal row is the booking or the fee of, if any.
pub(crate) async fn by_booking_tx(tx: &mut Tx, booking_id: i64) -> Result<Option<i64>> {
    if !available(&tx.schema) {
        return Ok(None);
    }
    Ok(tx
        .query_one(&format!("SELECT ID FROM {TABLE} WHERE Buchung_ID = ? OR Gebuehr_ID = ?"), &[Value::Int(booking_id), Value::Int(booking_id)])
        .await?
        .and_then(|r| r.int("id")))
}

/// The use (clearing row id) a journal row is the reclassification of, if any.
pub(crate) async fn clearing_by_booking_tx(tx: &mut Tx, booking_id: i64) -> Result<Option<i64>> {
    if !available(&tx.schema) {
        return Ok(None);
    }
    Ok(tx.query_one(&format!("SELECT ID FROM {CLEARING} WHERE Buchung_ID = ?"), &[Value::Int(booking_id)]).await?.and_then(|r| r.int("id")))
}

/// For the EÜR: a use of a prepayment with its day and the day of its reversal.
#[derive(Debug, Clone)]
pub(crate) struct EuerClearing {
    pub doc: i64,
    pub betrag: Decimal,
    pub am: NaiveDate,
    pub storno_am: Option<NaiveDate>,
}

/// For the EÜR: a prepayment (by its booking id).
#[derive(Debug, Clone, Default)]
pub(crate) struct EuerPrepaid {
    pub anlage: bool,
    /// day of the payment
    pub am: Option<NaiveDate>,
    /// day of its reversal
    pub storno_am: Option<NaiveDate>,
    pub clearings: Vec<EuerClearing>,
}

impl EuerPrepaid {
    /// The uses the payment is split on in a report up to `asof`: booked by
    /// then and not reversed by then – a use reversed with the prepayment
    /// itself (on or after its reversal day) counts, so payment and reversal
    /// split alike.
    pub(crate) fn valid_on(&self, asof: NaiveDate) -> impl Iterator<Item = &EuerClearing> {
        let gone = self.storno_am;
        self.clearings.iter().filter(move |c| c.am <= asof && c.storno_am.is_none_or(|s| s > asof || gone.is_some_and(|g| s >= g)))
    }

    /// The day the reversal of the payment is split as of, in a report up
    /// to `bis`: like the payment in the same year, else as at the end of
    /// the payment's year (as the payment was counted).
    pub(crate) fn reversal_asof(&self, reversal: NaiveDate, bis: NaiveDate) -> NaiveDate {
        match self.am {
            Some(a) if a.year() != reversal.year() => NaiveDate::from_ymd_opt(a.year(), 12, 31).unwrap_or(a),
            _ => bis,
        }
    }
}

/// For the EÜR: prepayment booking id → asset flag and uses.
pub(crate) async fn bookings_for_euer(tx: &mut Tx) -> Result<HashMap<i64, EuerPrepaid>> {
    let mut out: HashMap<i64, EuerPrepaid> = HashMap::new();
    if !tx.schema.has_table(TABLE) || !tx.schema.has_table(CLEARING) {
        return Ok(out);
    }
    let mut by_id: HashMap<i64, i64> = HashMap::new();
    let sql = format!("SELECT v.ID, v.Buchung_ID, v.Anlage, v.Am, s.Belegdatum AS storno_am FROM {TABLE} v LEFT JOIN {} s ON s.ID = v.Storno_ID", journal::TABLE);
    for r in tx.query(&sql, &[]).await? {
        if let (Some(id), Some(b)) = (r.int("id"), r.int("buchung_id")) {
            by_id.insert(id, b);
            out.insert(b, EuerPrepaid { anlage: r.int("anlage").unwrap_or(0) != 0, am: date(&r, "am"), storno_am: date(&r, "storno_am"), clearings: Vec::new() });
        }
    }
    let sql = format!(
        "SELECT c.Vorkasse_ID, c.Eingangsbeleg_ID, {}, j.Belegdatum AS am, s.Belegdatum AS storno_am FROM {CLEARING} c \
         JOIN {} j ON j.ID = c.Buchung_ID LEFT JOIN {} s ON s.ID = c.Storno_ID",
        dcol(tx.backend, "c.Betrag"),
        journal::TABLE,
        journal::TABLE
    );
    for r in tx.query(&sql, &[]).await? {
        let Some(b) = r.int("vorkasse_id").and_then(|v| by_id.get(&v)) else { continue };
        let Some(am) = date(&r, "am") else { continue };
        if let Some(p) = out.get_mut(b) {
            p.clearings.push(EuerClearing { doc: r.int("eingangsbeleg_id").unwrap_or_default(), betrag: money(dec(&r, "betrag")?.unwrap_or_default()), am, storno_am: date(&r, "storno_am") });
        }
    }
    Ok(out)
}

/// Prepayments not cancelled, for the order list.
pub(crate) async fn for_orders(db: &Db) -> Result<Vec<Prepayment>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let mut tx = db.begin_read().await?;
    let sql = format!("{} WHERE v.Storno_ID IS NULL ORDER BY v.ID", select_sql(tx.backend));
    load(&mut tx, &sql, &[]).await
}

// ---------------------------------------------------------------------------
// Recording
// ---------------------------------------------------------------------------

/// A prepayment to record.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Input {
    /// the supplier (default: of the document, order line or purchase order)
    pub adr_id: Option<i64>,
    /// the supplier's order number (default: of the order line or document)
    pub lieferant_auftrag: Option<String>,
    /// purchase order `BE…` (default: of the order line or document)
    pub bestellung_id: Option<i64>,
    /// EleLa's order line (`bestellen.ID`)
    pub bestellen_id: Option<i64>,
    /// a document (status neu; or released and dated after the payment)
    pub eingangsbeleg_id: Option<i64>,
    /// default today
    pub am: Option<NaiveDate>,
    /// required (a released document: default what is open)
    pub betrag: Option<Decimal>,
    /// bank (default), kasse, paypal or privat
    pub konto: Option<String>,
    pub bankkonto_id: Option<i64>,
    /// fee of this payment (bank or PayPal)
    pub gebuehr: Option<Decimal>,
    /// booking text (at most 60 characters); default "Vorkasse <supplier> <reference>"
    pub text: Option<String>,
    /// a released document: pay more than is open (the rest stays an open prepayment)
    #[serde(default)]
    pub ueberzahlung: bool,
    /// paid for a fixed asset (no expense in the EÜR; default: the
    /// document's booking case is `anlage`)
    #[serde(default)]
    pub anlage: bool,
}

/// Result of recording, reversing or clearing.
#[derive(Debug, Clone, Serialize)]
pub struct Recorded {
    pub vorkasse: Prepayment,
    pub buchungen: Vec<String>,
    /// the document concerned (a released one's balance is `saldo`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eingangsbeleg_id: Option<i64>,
    /// the document's open balance afterwards (when it is released)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saldo: Option<Decimal>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnungen: Vec<String>,
}

async fn booking_id(tx: &mut Tx, nr: &str) -> Result<i64> {
    tx.scalar(&format!("SELECT ID FROM {} WHERE Buchungsnr = ?", journal::TABLE), &[Value::Text(nr.into())])
        .await?
        .as_i64()
        .ok_or_else(|| anyhow!("Buchung {nr} nicht gefunden"))
}

async fn supplier_name(tx: &mut Tx, adr: i64) -> Result<String> {
    tx.query_one("SELECT COALESCE(Firma, Bezeichnung) AS n FROM adr WHERE ID = ?", &[Value::Int(adr)])
        .await?
        .map(|r| text(&r, "n"))
        .ok_or_else(|| invalid(format!("Lieferant (Adresse {adr}) nicht gefunden")))
}

/// The payment account of a prepayment: (`konto`, booking case of the money side).
fn account_of(k: Option<&str>) -> Result<(&'static str, &'static str)> {
    match k.map(str::trim).map(str::to_lowercase).as_deref() {
        Some(PRIVATE) => Ok((PRIVATE, incoming::PRIVATE_DEPOSIT)),
        other => {
            let own = journal::payment_account(other).map_err(|_| invalid(format!("Zahlungskonto „{}“ unbekannt: bank, kasse, paypal oder privat", other.unwrap_or(""))))?;
            Ok((own, own))
        }
    }
}

/// Merges a reference given twice: equal or one of them.
fn same<T: PartialEq + std::fmt::Display + Clone>(a: Option<T>, b: Option<T>, what: &str) -> Result<Option<T>> {
    match (a, b) {
        (Some(x), Some(y)) if x != y => Err(invalid(format!("{what} widerspricht sich ({x} und {y})"))),
        (x, y) => Ok(x.or(y)),
    }
}

/// The document is booked (or to be booked) as a fixed asset.
fn is_asset_doc(d: &IncomingDoc, rows: &[Booking]) -> bool {
    match d.status.as_str() {
        incoming::RELEASED => rows.iter().any(|b| incoming::is_release(b) && b.buchungsfall == incoming::ASSET),
        _ => d.buchungsfall.as_deref() == Some(incoming::ASSET),
    }
}

/// Records a prepayment in its own transaction.
pub async fn record(db: &Db, actor: &Actor, input: &Input) -> Result<Recorded> {
    require(&*db.schema().await)?;
    let r = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let r = Box::pin(record_tx(&mut tx, actor, input)).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await?;
    tracing::info!("Vorkasse {} an Lieferant {} gebucht ({}): {}", journal::money(r.vorkasse.betrag), r.vorkasse.adr_id, actor.user, r.buchungen.join(", "));
    let vorkasse = get(db, r.vorkasse.id).await?;
    Ok(Recorded { vorkasse, ..r })
}

/// [`record`] in the caller's transaction (bank reconciliation, payment of a
/// released document dated before it); not committed.
pub(crate) async fn record_tx(tx: &mut Tx, actor: &Actor, input: &Input) -> Result<Recorded> {
    require(&tx.schema)?;
    // the document first (lock order: document → purchase order → supplier)
    let doc: Option<(IncomingDoc, Vec<Booking>)> = match input.eingangsbeleg_id {
        Some(id) => Some(incoming::locked(tx, id).await?),
        None => None,
    };
    let line = match input.bestellen_id {
        Some(id) => {
            let row = crate::db::crud::get_tx(tx, "bestellen", id).await?.ok_or_else(|| not_found(format!("Bestellposition {id} nicht gefunden")))?;
            Some(super::we_re::line_info(tx, &row).await?)
        }
        None => None,
    };
    let order = match input.bestellung_id {
        Some(id) => Some(
            tx.query_one(&format!("SELECT Nummer, Adr_ID FROM {} WHERE ID = ?", super::purchase_order::TABLE), &[Value::Int(id)])
                .await?
                .ok_or_else(|| not_found(format!("Bestellung {id} nicht gefunden")))?,
        ),
        None => None,
    };
    let d = doc.as_ref().map(|x| &x.0);
    let adr = same(input.adr_id, d.and_then(|d| d.adr_id), "Lieferant (Adresse) des Belegs")?;
    let adr = same(adr, line.as_ref().and_then(|l| l.adr), "Lieferant (Adresse) der Bestellposition")?;
    let adr = same(adr, order.as_ref().and_then(|o| o.int("adr_id")), "Lieferant (Adresse) der Bestellung")?;
    let adr = adr.ok_or_else(|| invalid("Vorkasse: Lieferant (adr_id) fehlt"))?;
    let given = input.lieferant_auftrag.as_deref().map(str::trim).filter(|a| !a.is_empty()).map(str::to_string);
    let auftrag = given.or_else(|| line.as_ref().and_then(|l| l.auftrag.clone())).or_else(|| d.and_then(|d| d.lieferant_auftrag.clone()));
    if let Some(a) = auftrag.as_deref().filter(|a| a.chars().count() > 60) {
        return Err(invalid(format!("Auftragsnummer ist zu lang ({} Zeichen, höchstens 60)", a.chars().count())));
    }
    let bestellung = input.bestellung_id.or_else(|| line.as_ref().and_then(|l| l.bid)).or_else(|| d.and_then(|d| d.bestellung_id));
    if doc.is_none() && line.is_none() && bestellung.is_none() && auftrag.is_none() {
        return Err(invalid("Vorkasse braucht einen Bezug: Bestellung (bestellung_id, bestellen_id), Auftragsnummer des Lieferanten (lieferant_auftrag) oder Eingangsbeleg (eingangsbeleg_id)"));
    }
    let name = supplier_name(tx, adr).await?;
    let today = super::today();
    let am = input.am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Zahlungsdatum {} liegt in der Zukunft", de(am))));
    }
    let (konto, money_case) = account_of(input.konto.as_deref())?;
    let gebuehr = journal::positive(input.gebuehr, "Gebühr")?;
    if gebuehr.is_some() && ![BANK, PAYPAL].contains(&konto) {
        return Err(invalid("Gebühren gibt es nur bei Zahlung per Bank oder PayPal"));
    }
    if konto != BANK && input.bankkonto_id.is_some() {
        return Err(invalid("Bankkonto nur bei Zahlung per Bank angeben"));
    }
    // a released document: paid before its date (else a normal payment); never more than open unless asked
    let mut released: Option<(String, NaiveDate, Decimal)> = None;
    if let Some((d, rows)) = &doc {
        let nr = &d.belegnr;
        if d.gutschrift {
            return Err(conflict(format!("Eingangsbeleg {nr} ist eine Gutschrift: keine Vorkasse")));
        }
        if d.zahlungsart.is_some() {
            return Err(conflict(format!("Eingangsbeleg {nr} ist als „bei der Freigabe bezahlt“ erfasst ({}) – Vorkasse nicht möglich (Zahlungsart leeren)", d.zahlungsart.as_deref().unwrap_or(""))));
        }
        match d.status.as_str() {
            incoming::NEW => {}
            incoming::RELEASED => {
                let datum = d.belegdatum.ok_or_else(|| anyhow!("Eingangsbeleg {nr}: Belegdatum fehlt"))?;
                if am >= datum {
                    return Err(invalid(format!("Zahlung am {} liegt nicht vor dem Belegdatum {} von {nr}: als Zahlung erfassen, nicht als Vorkasse", de(am), de(datum))));
                }
                let v = incoming::payable_account(rows).ok_or_else(|| anyhow!("Eingangsbeleg {nr}: Freigabebuchung fehlt"))?;
                let rel = rows.iter().find(|b| incoming::is_release(b)).ok_or_else(|| anyhow!("Eingangsbeleg {nr}: Freigabebuchung fehlt"))?;
                let open = incoming::balance_of(rows, &v);
                released = Some((v, rel.belegdatum.unwrap_or(datum), open));
            }
            s => return Err(conflict(format!("Eingangsbeleg {nr} ist {s}: Vorkasse nur zu neuen oder freigegebenen Belegen"))),
        }
    }
    let betrag = match journal::positive(input.betrag, "Betrag")? {
        Some(b) => b,
        None if input.betrag.is_some() => return Err(invalid("Betrag 0,00 € muss größer als 0 sein")),
        None => match &released {
            Some((_, _, open)) if *open > Decimal::ZERO => *open,
            _ => return Err(invalid("Vorkasse: Betrag fehlt")),
        },
    };
    if let (Some((_, _, open)), Some((d, _))) = (&released, &doc) {
        if *open <= Decimal::ZERO && !input.ueberzahlung {
            return Err(conflict(format!("Eingangsbeleg {} ist bezahlt (offen {}): keine weitere Zahlung – ein Guthaben über „Erstattung erhalten“ ausgleichen", d.belegnr, journal::money(*open))));
        }
        if betrag > *open && !input.ueberzahlung {
            return Err(invalid(format!(
                "Zahlbetrag {} ist größer als der offene Betrag {} von {}: mehr nur ausdrücklich (ueberzahlung: true) – der Rest bleibt als offene Vorkasse beim Lieferanten",
                journal::money(betrag),
                journal::money((*open).max(Decimal::ZERO)),
                d.belegnr
            )));
        }
    }
    let anlage = input.anlage || doc.as_ref().is_some_and(|(d, rows)| is_asset_doc(d, rows));
    let btext = match input.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) if t.chars().count() > journal::TEXT_MAX => return Err(invalid(format!("Buchungstext ist zu lang ({} Zeichen, höchstens {})", t.chars().count(), journal::TEXT_MAX))),
        Some(t) => t.to_string(),
        None => {
            let reference = d.map(|d| d.belegnr.clone()).or_else(|| order.as_ref().map(|o| text(o, "nummer"))).or_else(|| auftrag.clone()).unwrap_or_default();
            cut(&format!("Vorkasse {reference} {name}"), journal::TEXT_MAX)
        }
    };
    let belegnr = cut(
        &d.map(|d| d.belegnr.clone())
            .or_else(|| order.as_ref().map(|o| text(o, "nummer")))
            .or_else(|| line.as_ref().map(|l| l.belegnr.clone()))
            .or_else(|| auftrag.clone())
            .unwrap_or_else(|| "Vorkasse".into()),
        40,
    );
    // the chart: a released document's (the reclassification stays in it), else the one of the day
    let acc = match &doc {
        Some((d, rows)) if d.status == incoming::RELEASED => {
            let chart = rows.iter().find(|b| incoming::is_release(b)).map(|b| b.kontenrahmen.clone()).ok_or_else(|| anyhow!("Eingangsbeleg {}: Freigabebuchung fehlt", d.belegnr))?;
            Accounts::of_chart(tx, &chart).await?
        }
        _ => Accounts::on(tx, am).await?,
    };
    let bank = if konto == BANK { journal::own_bank_account(tx, input.bankkonto_id).await? } else { None };
    let anz = acc.get(CASE)?;
    let money_acc = match konto {
        PRIVATE => acc.get(incoming::PRIVATE_DEPOSIT)?,
        own => acc.payment(own, bank)?,
    };
    let fee = gebuehr.map(|g| acc.get(BANK_FEES).map(|k| (g, k))).transpose()?;
    let base = Post {
        belegdatum: am,
        soll: anz.clone(),
        haben: money_acc.clone(),
        kontenrahmen: acc.chart.clone(),
        betrag,
        buchungsfall: money_case.into(),
        belegart: journal::KIND_PAYMENT,
        belegnr: belegnr.clone(),
        rechnung_id: None,
        adr_id: Some(adr),
        bankkonto_id: bank,
        gegen_bankkonto_id: None,
        storno_von_id: None,
        text: btext.clone(),
        eingangsbeleg_id: None,
        projekt_id: None,
        bewegung_id: None,
    };
    let nr = journal::post(tx, actor, &base).await?;
    let mut done = vec![nr.clone()];
    let head = booking_id(tx, &nr).await?;
    let mut fee_id = None;
    if let Some((g, k)) = fee {
        let f = Post { soll: k, betrag: g, buchungsfall: BANK_FEES.into(), adr_id: None, text: cut(&format!("Gebühr {btext}"), journal::TEXT_MAX), ..base.clone() };
        let n = journal::post(tx, actor, &f).await?;
        fee_id = Some(booking_id(tx, &n).await?);
        done.push(n);
    }
    let m = decimal::param(Scale::Money);
    // VARCHAR(60): characters, on a SQL_ASCII database bytes
    let stored_text = tx.schema.fit(&btext, 60);
    let stored_auftrag = auftrag.as_deref().map(|a| tx.schema.fit(a, 60));
    // only a document not released yet is assigned; a released one gets the use below
    let assigned = doc.as_ref().filter(|(d, _)| d.status == incoming::NEW).map(|(d, _)| d.id);
    let id = insert(
        tx,
        &format!(
            "INSERT INTO {TABLE} (Adr_ID, Lieferant_Auftrag, Bestellung_ID, Bestellen_ID, Eingangsbeleg_ID, Am, Betrag, Konto, Bankkonto_ID, Kontenrahmen, Anlage, \
             Buchung_ID, Gebuehr_ID, Text, Erfasst_Am, Erfasst_Von) VALUES (?, ?, ?, ?, ?, ?, {m}, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        ),
        vec![
            Value::Int(adr),
            stored_auftrag.as_deref().map(opt_text).unwrap_or(Value::Null),
            opt_int(bestellung),
            opt_int(input.bestellen_id),
            opt_int(assigned),
            Value::Date(am),
            dval(betrag),
            Value::Text(konto.into()),
            opt_int(bank),
            Value::Text(acc.chart.clone()),
            Value::Int(anlage as i64),
            Value::Int(head),
            opt_int(fee_id),
            opt_text(&stored_text),
            Value::DateTime(crate::db::value::now()),
            opt_text(&actor.user),
        ],
    )
    .await?;
    let mut saldo = None;
    let mut warnungen = Vec::new();
    // a released document: used at once, at most what is open
    if let (Some((v, rel_date, open)), Some((d, _))) = (&released, &doc) {
        let take = betrag.min(*open);
        if take > Decimal::ZERO {
            let p = get_tx(tx, id).await?;
            done.push(clear_tx(tx, actor, &p, d, v, *rel_date, take).await?);
        }
        let rest = money(betrag - take.max(Decimal::ZERO));
        if rest > Decimal::ZERO {
            warnungen.push(format!("Vorkasse übersteigt den offenen Betrag von {}: {} bleiben als offene Vorkasse beim Lieferanten (für weitere Belege)", d.belegnr, journal::money(rest)));
        }
        let rows = incoming::rows_of(tx, d.id).await?;
        saldo = Some(money(incoming::balance_of(&rows, v)));
    }
    if let Some((d, _)) = doc.as_ref().filter(|(d, _)| d.status == incoming::NEW) {
        if let Some(b) = d.brutto {
            let before: Decimal = of_docs_tx(tx, &[d.id]).await?.remove(&d.id).unwrap_or_default().iter().filter(|p| p.eingangsbeleg_id == Some(d.id)).map(|p| p.rest).sum();
            if before > b {
                warnungen.push(format!(
                    "Vorkasse zu {} ({}) übersteigt den Bruttobetrag {}: der Beleg nimmt höchstens seinen Bruttobetrag, der Rest bleibt als offene Vorkasse für weitere Belege",
                    d.belegnr,
                    journal::money(before),
                    journal::money(b)
                ));
            }
        }
    }
    let vorkasse = get_tx(tx, id).await?;
    Ok(Recorded { vorkasse, buchungen: done, eingangsbeleg_id: doc.as_ref().map(|(d, _)| d.id), saldo, warnungen })
}

/// Uses `amount` of prepayment `p` for released document `d` (payables
/// account `v`): Verbindlichkeiten an Geleistete Anzahlungen, dated `on`
/// (not before the payment), one clearing row; the assignment ends.
/// Returns the booking number.
async fn clear_tx(tx: &mut Tx, actor: &Actor, p: &Prepayment, d: &IncomingDoc, v: &str, on: NaiveDate, amount: Decimal) -> Result<String> {
    if amount <= Decimal::ZERO || amount > p.rest || p.storno_id.is_some() {
        return Err(conflict(format!("Vorkasse {}: {} nicht verrechenbar (offen {})", p.buchungsnr.clone().unwrap_or_default(), journal::money(amount), journal::money(p.rest))));
    }
    let am = p.am.map(|a| a.max(on)).unwrap_or(on);
    let post = Post {
        belegdatum: am,
        soll: v.to_string(),
        haben: p.anzahlungskonto.clone(),
        kontenrahmen: p.kontenrahmen.clone(),
        betrag: amount,
        buchungsfall: CASE.into(),
        belegart: journal::KIND_PAYMENT,
        belegnr: d.belegnr.clone(),
        rechnung_id: None,
        adr_id: d.adr_id,
        bankkonto_id: None,
        gegen_bankkonto_id: None,
        storno_von_id: None,
        text: cut(&format!("Vorkasse vom {} {}", p.am.map(de).unwrap_or_default(), incoming::booking_text_of(d)), journal::TEXT_MAX),
        eingangsbeleg_id: Some(d.id),
        projekt_id: None,
        bewegung_id: None,
    };
    let n = journal::post(tx, actor, &post).await?;
    let bid = booking_id(tx, &n).await?;
    let m = decimal::param(Scale::Money);
    insert(
        tx,
        &format!("INSERT INTO {CLEARING} (Vorkasse_ID, Eingangsbeleg_ID, Buchung_ID, Betrag, Erfasst_Am, Erfasst_Von) VALUES (?, ?, ?, {m}, ?, ?)"),
        vec![Value::Int(p.id), Value::Int(d.id), Value::Int(bid), dval(amount), Value::DateTime(crate::db::value::now()), opt_text(&actor.user)],
    )
    .await?;
    if p.eingangsbeleg_id.is_some() {
        tx.execute(&format!("UPDATE {TABLE} SET Eingangsbeleg_ID = NULL WHERE ID = ?"), &[Value::Int(p.id)]).await?;
    }
    Ok(n)
}

// ---------------------------------------------------------------------------
// Release of a document
// ---------------------------------------------------------------------------

/// A prepayment a release takes (or could take).
#[derive(Debug, Clone, Serialize)]
pub struct Planned {
    pub id: i64,
    pub am: Option<NaiveDate>,
    /// what this release uses of it
    pub betrag: Decimal,
    /// open on it before the release
    pub offen: Decimal,
    pub konto: String,
    pub buchungsnr: Option<String>,
    pub lieferant_auftrag: Option<String>,
    pub anlage: bool,
    /// auswahl | beleg | bestellung | auftrag
    pub regel: &'static str,
}

/// What a release does with prepayments (shown before asking).
#[derive(Debug, Clone, Serialize)]
pub struct ReleaseClearing {
    pub anzahlungen: Vec<Planned>,
    pub summe: Decimal,
    /// open on the document afterwards
    pub offen_nachher: Decimal,
    /// further open prepayments of the supplier not taken (to choose)
    pub weitere: Vec<Planned>,
    /// assigned to the document but not taken: the assignment ends
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub freigegeben: Vec<Planned>,
    pub hinweise: Vec<String>,
}

/// Prepayments of supplier `adr` with something left to use.
async fn open_of_supplier(tx: &mut Tx, adr: i64) -> Result<Vec<Prepayment>> {
    let sql = format!("{} WHERE v.Adr_ID = ? AND v.Storno_ID IS NULL ORDER BY v.Am, v.ID", select_sql(tx.backend));
    let mut all = load(tx, &sql, &[Value::Int(adr)]).await?;
    all.retain(Prepayment::usable);
    Ok(all)
}

fn planned(p: &Prepayment, betrag: Decimal, regel: &'static str) -> Planned {
    Planned {
        id: p.id,
        am: p.am,
        betrag: money(betrag),
        offen: p.rest,
        konto: p.konto.clone(),
        buchungsnr: p.buchungsnr.clone(),
        lieferant_auftrag: p.lieferant_auftrag.clone(),
        anlage: p.anlage,
        regel,
    }
}

fn labels<'a>(ps: impl Iterator<Item = &'a Prepayment>) -> String {
    ps.map(Prepayment::label).collect::<Vec<_>>().join(", ")
}

/// Which prepayments the release of `d` (gross `brutto`, chart `chart`,
/// booked on `on`, `asset`: as a fixed asset) takes and how much of each:
/// `chosen` (ids; an empty list: none), else those assigned to the document
/// and the open ones of the same supplier naming its purchase order or
/// order number – in the order of payment, together at most the gross.
/// None when the supplier has nothing open. Refused: chosen ones that are
/// not open prepayments of this supplier or are assigned to another
/// document, and a document paid at the release with prepayments assigned.
pub(crate) async fn plan_release(tx: &mut Tx, d: &IncomingDoc, chart: &str, brutto: Decimal, chosen: Option<&[i64]>, asset: bool, on: NaiveDate) -> Result<Option<ReleaseClearing>> {
    if !available(&tx.schema) {
        return Ok(None);
    }
    let Some(adr) = d.adr_id else { return Ok(None) };
    let all = open_of_supplier(tx, adr).await?;
    // assigned to this document (also of another supplier: the supplier was changed before v49's check)
    let mut assigned = all.iter().filter(|p| p.eingangsbeleg_id == Some(d.id)).cloned().collect::<Vec<_>>();
    if let Some(e) = tx.query(&format!("SELECT ID FROM {TABLE} WHERE Eingangsbeleg_ID = ? AND Storno_ID IS NULL AND Adr_ID <> ?"), &[Value::Int(d.id), Value::Int(adr)]).await?.first().and_then(|r| r.int("id")) {
        assigned.push(get_tx(tx, e).await?);
    }
    if all.is_empty() && assigned.is_empty() {
        return Ok(None);
    }
    let unassign = |keep: &[Planned], hinweise: &mut Vec<String>| -> Vec<Planned> {
        let gone: Vec<&Prepayment> = assigned.iter().filter(|p| !keep.iter().any(|k| k.id == p.id)).collect();
        if !gone.is_empty() {
            hinweise.push(format!("Dem Beleg zugeordnete Vorkasse wird nicht verrechnet und nach der Freigabe nicht mehr zugeordnet (bleibt offen): {}", labels(gone.iter().copied())));
        }
        gone.into_iter().map(|p| planned(p, Decimal::ZERO, RULE_DOC)).collect()
    };
    let mut hinweise = Vec::new();
    if d.gutschrift || d.zahlungsart.is_some() {
        if d.zahlungsart.is_some() && !assigned.is_empty() {
            return Err(conflict(format!(
                "Eingangsbeleg {}: zum Beleg ist Vorkasse gebucht ({}) – „bei der Freigabe bezahlt“ würde doppelt zahlen: Zahlungsart leeren",
                d.belegnr,
                assigned.iter().filter_map(|p| p.buchungsnr.clone()).collect::<Vec<_>>().join(", ")
            )));
        }
        if chosen.is_some_and(|c| !c.is_empty()) {
            return Err(invalid(format!("Eingangsbeleg {}: eine Gutschrift bzw. ein bei der Freigabe bezahlter Beleg verrechnet keine Vorkasse", d.belegnr)));
        }
        if !all.is_empty() {
            hinweise.push(format!("Der Lieferant hat offene Vorkasse ({}) – dieser Beleg verrechnet sie nicht", journal::money(all.iter().map(|p| p.rest).sum())));
        }
        let freigegeben = unassign(&[], &mut hinweise);
        return Ok(Some(ReleaseClearing { anzahlungen: vec![], summe: Decimal::ZERO, offen_nachher: brutto, weitere: all.iter().map(|p| planned(p, p.rest, RULE_DOC)).collect(), freigegeben, hinweise }));
    }
    let auftrag = d.lieferant_auftrag.as_deref().map(norm_order).filter(|a| !a.is_empty());
    // candidates in the order of payment
    let mut cand: Vec<(&Prepayment, &'static str)> = Vec::new();
    match chosen {
        Some(ids) => {
            for id in ids {
                let p = all.iter().find(|p| p.id == *id).ok_or_else(|| invalid(format!("Vorkasse {id}: keine offene Vorkasse dieses Lieferanten")))?;
                if p.eingangsbeleg_id.is_some_and(|e| e != d.id) {
                    return Err(invalid(format!("Vorkasse {} ist einem anderen Beleg ({}) zugeordnet", p.label(), p.eingangsbeleg_nr.clone().unwrap_or_default())));
                }
                if !cand.iter().any(|(c, _)| c.id == p.id) {
                    cand.push((p, RULE_CHOSEN));
                }
            }
            cand.sort_by_key(|(p, _)| (p.am, p.id));
        }
        None => {
            for p in &all {
                let regel = if p.eingangsbeleg_id == Some(d.id) {
                    Some(RULE_DOC)
                } else if p.eingangsbeleg_id.is_some() {
                    None
                } else if d.bestellung_id.is_some() && p.bestellung_id == d.bestellung_id {
                    Some(RULE_ORDER)
                } else if auftrag.is_some() && p.lieferant_auftrag.as_deref().map(norm_order) == auftrag {
                    Some(RULE_NUMBER)
                } else {
                    None
                };
                if let Some(r) = regel {
                    cand.push((p, r));
                }
            }
        }
    }
    // the chart and the kind (asset or not) must fit; together at most the gross
    let mut keep: Vec<Planned> = Vec::new();
    let mut left = brutto.max(Decimal::ZERO);
    for (p, regel) in cand {
        let nr = p.buchungsnr.clone().unwrap_or_default();
        if p.kontenrahmen != chart {
            if chosen.is_some() {
                return Err(invalid(format!("Vorkasse {nr} ist im Kontenrahmen {} gebucht, der Beleg im Kontenrahmen {chart}: nicht verrechenbar", p.kontenrahmen)));
            }
            hinweise.push(format!("Vorkasse {nr} im Kontenrahmen {} – nicht verrechnet (Beleg im Kontenrahmen {chart})", p.kontenrahmen));
            continue;
        }
        if p.anlage && !asset {
            if chosen.is_some() {
                return Err(invalid(format!("Vorkasse {nr} ist für eine Anlage gebucht, der Beleg nicht als Anlage: nicht verrechenbar")));
            }
            hinweise.push(format!("Vorkasse {nr} ist für eine Anlage gebucht – nicht mit diesem Beleg verrechnet (Buchungsfall keine Anlage)"));
            continue;
        }
        if left <= Decimal::ZERO {
            hinweise.push(format!("Vorkasse {nr} ({}) wird nicht gebraucht: der Beleg ist durch frühere Vorkasse gedeckt", p.label()));
            continue;
        }
        if asset && !p.anlage && p.am.is_some_and(|a| a.year() != on.year()) {
            hinweise.push(format!(
                "Vorkasse {nr} vom {} ist nicht als Anlage gebucht und wurde in der EÜR {} als Ausgabe gezählt – die Anlage wird {} abgeschrieben (Steuerberater prüft)",
                p.am.map(de).unwrap_or_default(),
                p.am.map(|a| a.year()).unwrap_or_default(),
                on.year()
            ));
        }
        let take = p.rest.min(left);
        left -= take;
        keep.push(planned(p, take, regel));
    }
    let summe = money(keep.iter().map(|p| p.betrag).sum());
    let offen_nachher = money(brutto - summe);
    if !keep.is_empty() {
        hinweise.push(format!(
            "Vorkasse {} wird verrechnet (Verbindlichkeiten an Geleistete Anzahlungen): {}",
            journal::money(summe),
            keep.iter().map(|p| format!("{} vom {}", journal::money(p.betrag), p.am.map(de).unwrap_or_default())).collect::<Vec<_>>().join(", ")
        ));
        for p in keep.iter().filter(|p| p.betrag < p.offen) {
            hinweise.push(format!(
                "Von der Vorkasse vom {} bleiben {} offen – für weitere Belege des Lieferanten",
                p.am.map(de).unwrap_or_default(),
                journal::money(p.offen - p.betrag)
            ));
        }
        if offen_nachher > Decimal::ZERO {
            hinweise.push(format!("Danach noch offen: {}", journal::money(offen_nachher)));
        }
    }
    let freigegeben = unassign(&keep, &mut hinweise);
    let weitere: Vec<Planned> = all
        .iter()
        .filter(|p| !keep.iter().any(|k| k.id == p.id))
        .filter(|p| p.eingangsbeleg_id.is_none() || p.eingangsbeleg_id == Some(d.id))
        .map(|p| planned(p, p.rest, RULE_CHOSEN))
        .collect();
    if !weitere.is_empty() && chosen.is_none() && offen_nachher > Decimal::ZERO {
        hinweise.push(format!(
            "Weitere offene Vorkasse dieses Lieferanten ({}) ohne passende Bestellung oder Auftragsnummer – bei Bedarf zur Verrechnung auswählen",
            weitere.iter().map(|p| format!("{} vom {}", journal::money(p.offen), p.am.map(de).unwrap_or_default())).collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(Some(ReleaseClearing { anzahlungen: keep, summe, offen_nachher, weitere, freigegeben, hinweise }))
}

/// Books the uses planned in `c` for document `d` released on `on` (its
/// release booking's date) with payables account `v` – in the release's
/// transaction, the rows locked and checked again – and ends every
/// assignment to `d` (an open prepayment never points to a released
/// document). Returns the booking numbers and warnings.
pub(crate) async fn release_tx(tx: &mut Tx, actor: &Actor, d: &IncomingDoc, c: Option<&ReleaseClearing>, v: &str, on: NaiveDate) -> Result<(Vec<String>, Vec<String>)> {
    let mut done = Vec::new();
    let mut warn = Vec::new();
    if !available(&tx.schema) {
        return Ok((done, warn));
    }
    for t in c.map(|c| c.anzahlungen.as_slice()).unwrap_or_default() {
        tx.query(&format!("SELECT ID FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(t.id)]).await?;
        let p = get_tx(tx, t.id).await?;
        if !p.usable() || p.rest < t.betrag || p.eingangsbeleg_id.is_some_and(|e| e != d.id) || Some(p.adr_id) != d.adr_id {
            return Err(conflict(format!("Vorkasse {} wurde inzwischen geändert – bitte erneut freigeben", p.buchungsnr.unwrap_or_default())));
        }
        done.push(clear_tx(tx, actor, &p, d, v, on, t.betrag).await?);
    }
    let rest = load(tx, &format!("{} WHERE v.Eingangsbeleg_ID = ? AND v.Storno_ID IS NULL", select_sql(tx.backend)), &[Value::Int(d.id)]).await?;
    if !rest.is_empty() {
        tx.execute(&format!("UPDATE {TABLE} SET Eingangsbeleg_ID = NULL WHERE Eingangsbeleg_ID = ? AND Storno_ID IS NULL"), &[Value::Int(d.id)]).await?;
        warn.push(format!("Vorkasse war {} zugeordnet, wurde nicht verrechnet und ist nicht mehr zugeordnet (bleibt offen): {}", d.belegnr, labels(rest.iter())));
    }
    Ok((done, warn))
}

/// Mirror of booking `b` dated `am` as `Zahlungsstorno`.
fn mirror(b: &Booking, am: NaiveDate, text: String) -> Post {
    Post {
        belegdatum: am,
        soll: b.haben_konto.clone(),
        haben: b.soll_konto.clone(),
        kontenrahmen: b.kontenrahmen.clone(),
        betrag: b.betrag,
        buchungsfall: b.buchungsfall.clone(),
        belegart: journal::KIND_PAYMENT_CANCEL,
        belegnr: b.belegnr.clone().unwrap_or_default(),
        rechnung_id: None,
        adr_id: b.adr_id,
        bankkonto_id: b.bankkonto_id,
        gegen_bankkonto_id: b.gegen_bankkonto_id,
        storno_von_id: Some(b.id),
        text,
        eingangsbeleg_id: b.eingangsbeleg_id,
        projekt_id: b.projekt_id,
        bewegung_id: None,
    }
}

async fn booking_tx(tx: &mut Tx, id: i64) -> Result<Booking> {
    tx.query_one(&format!("{} WHERE ID = ?", journal::select_for(tx.backend, &tx.schema)), &[Value::Int(id)])
        .await?
        .map(|r| journal::booking_of(&r))
        .transpose()?
        .ok_or_else(|| anyhow!("Buchung {id} nicht gefunden"))
}

/// The reversal of journal row `id`, if any.
async fn reversal_of(tx: &mut Tx, id: i64) -> Result<Option<i64>> {
    Ok(tx.query_one(&format!("SELECT ID FROM {} WHERE Storno_Von_ID = ?", journal::TABLE), &[Value::Int(id)]).await?.and_then(|r| r.int("id")))
}

/// Reverses use `c` (mirrored unless it is already): its reclassification,
/// the row's reversal. Returns the new booking number, if one was posted.
async fn reverse_use(tx: &mut Tx, actor: &Actor, c: &Clearing, am: NaiveDate) -> Result<Option<String>> {
    let (storno, nr) = match reversal_of(tx, c.buchung_id).await? {
        Some(s) => (s, None),
        None => {
            let b = booking_tx(tx, c.buchung_id).await?;
            let n = journal::post(tx, actor, &mirror(&b, am, cut(&format!("Storno Vorkasse {} ({})", b.buchungsnr, c.eingangsbeleg_nr.clone().unwrap_or_default()), journal::TEXT_MAX))).await?;
            (booking_id(tx, &n).await?, Some(n))
        }
    };
    tx.execute(&format!("UPDATE {CLEARING} SET Storno_ID = ? WHERE ID = ?"), &[Value::Int(storno), Value::Int(c.id)]).await?;
    Ok(nr)
}

/// After document `doc` was cancelled (its reclassifications are mirrored
/// with its other bookings) or discarded: its uses are reversed, the
/// prepayments open again and no longer assigned. Returns a note naming
/// them (None without).
pub(crate) async fn on_doc_cancel_tx(tx: &mut Tx, actor: &Actor, doc: &IncomingDoc) -> Result<Option<String>> {
    if !available(&tx.schema) {
        return Ok(None);
    }
    let mine: Vec<Prepayment> = of_docs_tx(tx, &[doc.id]).await?.remove(&doc.id).unwrap_or_default().into_iter().filter(|p| p.storno_id.is_none()).collect();
    let mut hit = Vec::new();
    for p in &mine {
        let uses: Vec<Clearing> = p.active().filter(|c| c.eingangsbeleg_id == doc.id).cloned().collect();
        for c in &uses {
            // the document's cancellation mirrored it already; else (never expected) now
            if let Some(n) = reverse_use(tx, actor, c, super::today().max(c.am.unwrap_or_default())).await? {
                tracing::warn!("Verrechnung {} der Vorkasse {} nachträglich storniert: {n}", c.buchungsnr.clone().unwrap_or_default(), p.id);
            }
        }
        if !uses.is_empty() || p.eingangsbeleg_id == Some(doc.id) {
            hit.push(p);
        }
    }
    tx.execute(&format!("UPDATE {TABLE} SET Eingangsbeleg_ID = NULL WHERE Eingangsbeleg_ID = ? AND Storno_ID IS NULL"), &[Value::Int(doc.id)]).await?;
    if hit.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "Vorkasse zu {} ist wieder offen ({}): sie wird mit dem nächsten passenden Beleg verrechnet oder über „Vorkasse stornieren“ zurückgenommen",
        doc.belegnr,
        labels(hit.into_iter())
    )))
}

// ---------------------------------------------------------------------------
// Reversal
// ---------------------------------------------------------------------------

/// Reverses prepayment `id` in its own transaction.
pub async fn cancel(db: &Db, actor: &Actor, id: i64, am: Option<NaiveDate>) -> Result<Recorded> {
    require(&*db.schema().await)?;
    let r = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let r = Box::pin(cancel_tx(&mut tx, actor, id, am)).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await?;
    tracing::info!("Vorkasse {id} storniert ({}): {}", actor.user, r.buchungen.join(", "));
    Ok(r)
}

/// The documents prepayment `p` is assigned to or used by (not reversed), sorted.
fn docs_of(p: &Prepayment) -> Vec<i64> {
    let s: BTreeSet<i64> = p.eingangsbeleg_id.into_iter().chain(p.active().map(|c| c.eingangsbeleg_id)).collect();
    s.into_iter().collect()
}

fn check_date(am: Option<NaiveDate>, not_before: Option<NaiveDate>, what: &str) -> Result<NaiveDate> {
    let today = super::today();
    let am = am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Stornodatum {} liegt in der Zukunft", de(am))));
    }
    if let Some(n) = not_before.filter(|n| am < *n) {
        return Err(invalid(format!("Stornodatum {} liegt vor {what} vom {}", de(am), de(n))));
    }
    Ok(am)
}

/// The balance of released document `id` (None when it is not released).
async fn saldo_of(tx: &mut Tx, id: i64) -> Result<Option<Decimal>> {
    let (d, rows) = incoming::locked(tx, id).await?;
    if d.status != incoming::RELEASED {
        return Ok(None);
    }
    Ok(incoming::payable_account(&rows).map(|v| money(incoming::balance_of(&rows, &v))))
}

/// Reverses prepayment `id` (in the caller's transaction): its uses not
/// reversed yet, the prepayment and its fee – each mirrored as
/// `Zahlungsstorno`, dated `am` (default today; not before the payment or a
/// use).
pub(crate) async fn cancel_tx(tx: &mut Tx, actor: &Actor, id: i64, am: Option<NaiveDate>) -> Result<Recorded> {
    require(&tx.schema)?;
    // the documents first (lock order as at the release: document → prepayment)
    let first = get_tx(tx, id).await?;
    let docs = docs_of(&first);
    for e in &docs {
        incoming::locked(tx, *e).await?;
    }
    tx.query(&format!("SELECT ID FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(id)]).await?;
    let p = get_tx(tx, id).await?;
    if docs_of(&p) != docs {
        return Err(conflict(format!("Vorkasse {id} wurde inzwischen geändert – bitte erneut stornieren")));
    }
    let nr = p.buchungsnr.clone().unwrap_or_else(|| id.to_string());
    if p.storno_id.is_some() {
        return Err(conflict(format!("Die Vorkasse {nr} ist schon storniert")));
    }
    let not_before = [p.am, p.verrechnet_am].into_iter().flatten().max();
    let am = check_date(am, not_before, "der Buchung der Vorkasse")?;
    let mut done = Vec::new();
    let uses: Vec<Clearing> = p.active().cloned().collect();
    for c in &uses {
        done.extend(reverse_use(tx, actor, c, am).await?);
    }
    let head = booking_tx(tx, p.buchung_id).await?;
    let n = journal::post(tx, actor, &mirror(&head, am, cut(&format!("Storno Vorkasse {}", head.buchungsnr), journal::TEXT_MAX))).await?;
    let storno = booking_id(tx, &n).await?;
    done.push(n);
    if let Some(f) = p.gebuehr_id {
        if reversal_of(tx, f).await?.is_none() {
            let b = booking_tx(tx, f).await?;
            done.push(journal::post(tx, actor, &mirror(&b, am, cut(&format!("Storno Gebühr {}", b.buchungsnr), journal::TEXT_MAX))).await?);
        }
    }
    tx.execute(&format!("UPDATE {TABLE} SET Storno_ID = ? WHERE ID = ?"), &[Value::Int(storno), Value::Int(id)]).await?;
    // the document concerned: the last one that used it, else the assigned one
    let doc = uses.last().map(|c| c.eingangsbeleg_id).or(p.eingangsbeleg_id);
    let saldo = match doc {
        Some(e) => saldo_of(tx, e).await?,
        None => None,
    };
    let mut warnungen = Vec::new();
    let others: BTreeSet<String> = uses.iter().filter(|c| Some(c.eingangsbeleg_id) != doc).filter_map(|c| c.eingangsbeleg_nr.clone()).collect();
    if !others.is_empty() {
        warnungen.push(format!("Auch die Verrechnung mit {} ist storniert: der Beleg ist um den Betrag wieder offen", others.into_iter().collect::<Vec<_>>().join(", ")));
    }
    let vorkasse = get_tx(tx, id).await?;
    tracing::debug!("Vorkasse {nr} storniert ({})", actor.user);
    Ok(Recorded { vorkasse, buchungen: done, eingangsbeleg_id: doc, saldo, warnungen })
}

/// Takes back one use (clearing row `clearing_id`, in the caller's
/// transaction): its reclassification mirrored, dated `am` (default today;
/// not before it); the prepayment stays booked and is open by the amount
/// again, the document open by it.
pub(crate) async fn unclear_tx(tx: &mut Tx, actor: &Actor, clearing_id: i64, am: Option<NaiveDate>) -> Result<Recorded> {
    require(&tx.schema)?;
    let r = tx
        .query_one(&format!("SELECT Vorkasse_ID, Eingangsbeleg_ID FROM {CLEARING} WHERE ID = ?"), &[Value::Int(clearing_id)])
        .await?
        .ok_or_else(|| not_found(format!("Verrechnung {clearing_id} nicht gefunden")))?;
    let (vid, doc) = (r.int("vorkasse_id").unwrap_or_default(), r.int("eingangsbeleg_id").unwrap_or_default());
    incoming::locked(tx, doc).await?;
    tx.query(&format!("SELECT ID FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(vid)]).await?;
    let p = get_tx(tx, vid).await?;
    let c = p.verrechnungen.iter().find(|c| c.id == clearing_id).cloned().ok_or_else(|| anyhow!("Verrechnung {clearing_id} fehlt"))?;
    let shown = c.buchungsnr.clone().unwrap_or_default();
    if c.storno_id.is_some() || p.storno_id.is_some() {
        return Err(conflict(format!("Die Verrechnung {shown} der Vorkasse ist schon storniert")));
    }
    let am = check_date(am, c.am, "der Verrechnung")?;
    let done: Vec<String> = reverse_use(tx, actor, &c, am).await?.into_iter().collect();
    let saldo = saldo_of(tx, doc).await?;
    let vorkasse = get_tx(tx, vid).await?;
    let warnungen = vec![format!(
        "Verrechnung {shown} storniert: die Vorkasse {} bleibt gebucht, {} sind wieder offen – ganz zurücknehmen über „Vorkasse stornieren“",
        vorkasse.buchungsnr.clone().unwrap_or_default(),
        journal::money(vorkasse.rest)
    )];
    Ok(Recorded { vorkasse, buchungen: done, eingangsbeleg_id: Some(doc), saldo, warnungen })
}

// ---------------------------------------------------------------------------
// Order list
// ---------------------------------------------------------------------------

/// The prepayments (not cancelled) of the order lines `lines` – (id,
/// active supplier, supplier's order number, purchase order) – by line. A
/// prepayment counts once, on one line: its own line, else the first line
/// of its purchase order, else the first line of the same supplier and
/// order number – never the full amount on every line of an order.
pub(crate) fn of_lines(all: &[Prepayment], lines: &[(i64, Option<i64>, Option<String>, Option<i64>)]) -> HashMap<i64, Decimal> {
    let mut sorted: Vec<&(i64, Option<i64>, Option<String>, Option<i64>)> = lines.iter().collect();
    sorted.sort_by_key(|l| l.0);
    let mut out: HashMap<i64, Decimal> = HashMap::new();
    for p in all.iter().filter(|p| p.storno_id.is_none()) {
        let own = sorted.iter().find(|(id, ..)| p.bestellen_id == Some(*id));
        let by_order = || sorted.iter().find(|(_, _, _, be)| be.is_some() && p.bestellung_id == *be);
        let by_number = || {
            sorted.iter().find(|(_, adr, auftrag, _)| {
                let a = auftrag.as_deref().map(norm_order).filter(|a| !a.is_empty());
                adr.is_some_and(|x| x == p.adr_id) && a.is_some() && p.lieferant_auftrag.as_deref().map(norm_order) == a
            })
        };
        // paid on an order line: only that line (also when it is not among `lines`)
        let line = match p.bestellen_id {
            Some(_) => own,
            None => by_order().or_else(by_number),
        };
        if let Some((id, ..)) = line {
            *out.entry(*id).or_default() += p.betrag;
        }
    }
    out.retain(|_, v| *v > Decimal::ZERO);
    out.values_mut().for_each(|v| *v = money(*v));
    out
}

#[cfg(test)]
#[path = "prepayment_tests.rs"]
pub(crate) mod tests;
