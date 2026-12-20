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
//!   here). Optional fee (`nebenkosten_geldverkehr`), optional text.
//! * At the release of the matching document the prepayment is
//!   reclassified: **Verbindlichkeiten an Geleistete Anzahlungen**, dated the
//!   release booking (never before the payment), `Belegart` `Zahlung`, with
//!   `Eingangsbeleg_ID` – so the payable is settled. Which prepayments a
//!   release takes ([`plan_release`]): the ones chosen, else those assigned
//!   to the document and the open ones of the same supplier with its
//!   purchase order or order number (compared like `we_re::norm_order`).
//!   Always the whole prepayment: less than the document leaves the rest
//!   open, more leaves a credit with the supplier (debit balance of the
//!   payable, "Erstattung erhalten").
//! * A released document paid before its date: prepayment and
//!   reclassification at once.
//! * Reversal ([`cancel`]): the reclassification (if not reversed with the
//!   document), the prepayment and its fee are mirrored (`Zahlungsstorno`).
//!   A cancelled document (`incoming::cancel`) reverses its reclassification
//!   with its other bookings; its prepayments are open again
//!   ([`on_doc_cancel_tx`]), so the corrected document can take them.
//! * Status (`offen`, `verrechnet`, `storniert`) is derived from the row's
//!   booking columns, never stored.
//! * EÜR (cash principle): the prepayment is the outflow – an expense in the
//!   month of the payment, split on the expense accounts of the document it
//!   was cleared with; not cleared yet, on the prepayment account itself
//!   (Steuerberater prüft). Release and reclassification move no money.

use super::incoming::{self, IncomingDoc};
use super::invoice::{date, dcol, dec, dval, insert, lock_suffix, opt_int, opt_text, text};
use super::journal::{self, Accounts, Booking, Post, BANK, BANK_FEES, PAYPAL};
use super::we_re::norm_order;
use super::{conflict, invalid, not_found, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Row, RowExt, Tx, Value};
use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub const TABLE: &str = crate::db::ddl_vorkasse::TABLE;
/// Booking case of the prepayments (Geleistete Anzahlungen).
pub const CASE: &str = "anzahlung";
/// `konto` of a prepayment the owner paid with private money.
pub const PRIVATE: &str = "privat";

/// Derived status.
pub const OPEN: &str = "offen";
pub const CLEARED: &str = "verrechnet";
pub const CANCELLED: &str = "storniert";

/// How a release found a prepayment.
pub const RULE_CHOSEN: &str = "auswahl";
pub const RULE_DOC: &str = "beleg";
pub const RULE_ORDER: &str = "bestellung";
pub const RULE_NUMBER: &str = "auftrag";

const NEEDS_V49: &str = "Die Vorkasse fehlt (ElagER-Erweiterung v49): ElagER einmal mit beschreibbarer Datenbank starten";

/// The table exists (DDL v49) with the journal and the incoming documents.
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE) && incoming::available(schema)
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

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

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
    pub eingangsbeleg_id: Option<i64>,
    pub eingangsbeleg_nr: Option<String>,
    pub am: Option<NaiveDate>,
    pub betrag: Decimal,
    /// bank | kasse | paypal | privat
    pub konto: String,
    pub bankkonto_id: Option<i64>,
    pub kontenrahmen: String,
    /// the prepayment account debited (Geleistete Anzahlungen)
    pub anzahlungskonto: String,
    pub buchung_id: i64,
    pub buchungsnr: Option<String>,
    pub gebuehr_id: Option<i64>,
    pub verrechnung_id: Option<i64>,
    pub verrechnung_nr: Option<String>,
    pub verrechnet_am: Option<NaiveDate>,
    pub storno_id: Option<i64>,
    /// offen | verrechnet | storniert
    pub status: String,
    pub text: Option<String>,
    pub erfasst_von: Option<String>,
    pub erfasst_am: Option<String>,
}

fn select_sql(b: crate::db::Backend) -> String {
    format!(
        "SELECT v.ID, v.Adr_ID, COALESCE(a.Firma, a.Bezeichnung) AS lieferant_name, v.Lieferant_Auftrag, v.Bestellung_ID, o.Nummer AS bestellung_nr, \
         v.Bestellen_ID, v.Eingangsbeleg_ID, e.Belegnr AS eingangsbeleg_nr, v.Am, {}, v.Konto, v.Bankkonto_ID, v.Kontenrahmen, j.Soll_Konto AS anzahlungskonto, \
         v.Buchung_ID, j.Buchungsnr AS buchungsnr, v.Gebuehr_ID, v.Verrechnung_ID, r.Buchungsnr AS verrechnung_nr, r.Belegdatum AS verrechnet_am, \
         v.Storno_ID, v.Text, v.Erfasst_Von, v.Erfasst_Am \
         FROM {TABLE} v LEFT JOIN adr a ON a.ID = v.Adr_ID LEFT JOIN {} o ON o.ID = v.Bestellung_ID LEFT JOIN {} e ON e.ID = v.Eingangsbeleg_ID \
         LEFT JOIN {} j ON j.ID = v.Buchung_ID LEFT JOIN {} r ON r.ID = v.Verrechnung_ID",
        dcol(b, "v.Betrag"),
        super::purchase_order::TABLE,
        incoming::TABLE,
        journal::TABLE,
        journal::TABLE
    )
}

fn of(r: &Row) -> Result<Prepayment> {
    let opt = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut p = Prepayment {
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
        betrag: decimal::fixed(dec(r, "betrag")?.unwrap_or_default(), Scale::Money),
        konto: text(r, "konto"),
        bankkonto_id: r.int("bankkonto_id"),
        kontenrahmen: text(r, "kontenrahmen"),
        anzahlungskonto: text(r, "anzahlungskonto"),
        buchung_id: r.int("buchung_id").unwrap_or_default(),
        buchungsnr: opt("buchungsnr"),
        gebuehr_id: r.int("gebuehr_id"),
        verrechnung_id: r.int("verrechnung_id"),
        verrechnung_nr: opt("verrechnung_nr"),
        verrechnet_am: date(r, "verrechnet_am"),
        storno_id: r.int("storno_id"),
        text: opt("text"),
        erfasst_von: opt("erfasst_von"),
        erfasst_am: opt("erfasst_am"),
        ..Default::default()
    };
    p.status = match (p.storno_id, p.verrechnung_id) {
        (Some(_), _) => CANCELLED,
        (None, Some(_)) => CLEARED,
        _ => OPEN,
    }
    .to_string();
    Ok(p)
}

async fn get_tx(tx: &mut Tx, id: i64) -> Result<Prepayment> {
    let r = tx
        .query_one(&format!("{} WHERE v.ID = ?", select_sql(tx.backend)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Vorkasse {id} nicht gefunden")))?;
    of(&r)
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
    /// offen | verrechnet | storniert
    pub status: Option<String>,
}

/// Prepayments, newest first.
pub async fn list(db: &Db, f: &Filter) -> Result<Vec<Prepayment>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    if let Some(s) = f.status.as_deref().filter(|s| ![OPEN, CLEARED, CANCELLED].contains(s)) {
        return Err(invalid(format!("Status „{s}“ unbekannt: offen, verrechnet oder storniert")));
    }
    let mut sql = format!("{} WHERE 1 = 1", select_sql(db.backend));
    let mut p = Vec::new();
    for (col, v) in [("v.Adr_ID", f.adr_id), ("v.Eingangsbeleg_ID", f.eingangsbeleg_id), ("v.Bestellung_ID", f.bestellung_id), ("v.Bestellen_ID", f.bestellen_id)] {
        if let Some(v) = v {
            sql.push_str(&format!(" AND {col} = ?"));
            p.push(Value::Int(v));
        }
    }
    sql.push_str(" ORDER BY v.Am DESC, v.ID DESC");
    let mut out: Vec<Prepayment> = db.query(&sql, &p).await?.iter().map(of).collect::<Result<_>>()?;
    if let Some(s) = f.status.as_deref() {
        out.retain(|x| x.status == s);
    }
    if let Some(a) = f.auftrag.as_deref().map(norm_order).filter(|a| !a.is_empty()) {
        out.retain(|x| x.lieferant_auftrag.as_deref().map(norm_order).as_deref() == Some(a.as_str()));
    }
    Ok(out)
}

/// The prepayments assigned to documents `ids` (also cancelled ones), by document.
pub(crate) async fn of_docs_tx(tx: &mut Tx, ids: &[i64]) -> Result<BTreeMap<i64, Vec<Prepayment>>> {
    let mut by: BTreeMap<i64, Vec<Prepayment>> = BTreeMap::new();
    if ids.is_empty() || !available(&tx.schema) {
        return Ok(by);
    }
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        for r in tx.query(&format!("{} WHERE v.Eingangsbeleg_ID IN ({marks}) ORDER BY v.Am, v.ID", select_sql(tx.backend)), &params).await? {
            let p = of(&r)?;
            by.entry(p.eingangsbeleg_id.unwrap_or_default()).or_default().push(p);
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

/// The prepayment a journal row belongs to (its booking, fee or
/// reclassification), if any.
pub(crate) async fn by_booking_tx(tx: &mut Tx, booking_id: i64) -> Result<Option<i64>> {
    if !available(&tx.schema) {
        return Ok(None);
    }
    Ok(tx
        .query_one(&format!("SELECT ID FROM {TABLE} WHERE Buchung_ID = ? OR Verrechnung_ID = ? OR Gebuehr_ID = ?"), &[Value::Int(booking_id), Value::Int(booking_id), Value::Int(booking_id)])
        .await?
        .and_then(|r| r.int("id")))
}

/// For the EÜR: prepayment booking id → the document it is cleared with
/// (None while it is open).
pub(crate) async fn bookings_for_euer(tx: &mut Tx) -> Result<HashMap<i64, Option<i64>>> {
    let mut out = HashMap::new();
    if !tx.schema.has_table(TABLE) {
        return Ok(out);
    }
    for r in tx.query(&format!("SELECT Buchung_ID, Eingangsbeleg_ID, Verrechnung_ID FROM {TABLE}"), &[]).await? {
        if let Some(b) = r.int("buchung_id") {
            out.insert(b, r.int("verrechnung_id").and(r.int("eingangsbeleg_id")));
        }
    }
    Ok(out)
}

/// Prepayments not cancelled, for the order list: (adr, normalised order
/// number, purchase order, order line, amount, status).
pub(crate) async fn for_orders(db: &Db) -> Result<Vec<Prepayment>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let sql = format!("{} WHERE v.Storno_ID IS NULL ORDER BY v.ID", select_sql(db.backend));
    db.query(&sql, &[]).await?.iter().map(of).collect()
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
    /// a released document: pay more than is open (credit with the supplier)
    #[serde(default)]
    pub ueberzahlung: bool,
}

/// Result of recording, reversing or clearing.
#[derive(Debug, Clone, Serialize)]
pub struct Recorded {
    pub vorkasse: Prepayment,
    pub buchungen: Vec<String>,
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
                "Zahlbetrag {} ist größer als der offene Betrag {} von {}: eine Überzahlung (Guthaben beim Lieferanten) nur ausdrücklich (ueberzahlung: true)",
                journal::money(betrag),
                journal::money((*open).max(Decimal::ZERO)),
                d.belegnr
            )));
        }
    }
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
    let money = match konto {
        PRIVATE => acc.get(incoming::PRIVATE_DEPOSIT)?,
        own => acc.payment(own, bank)?,
    };
    let fee = gebuehr.map(|g| acc.get(BANK_FEES).map(|k| (g, k))).transpose()?;
    let base = Post {
        belegdatum: am,
        soll: anz.clone(),
        haben: money.clone(),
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
    let id = insert(
        tx,
        &format!(
            "INSERT INTO {TABLE} (Adr_ID, Lieferant_Auftrag, Bestellung_ID, Bestellen_ID, Eingangsbeleg_ID, Am, Betrag, Konto, Bankkonto_ID, Kontenrahmen, \
             Buchung_ID, Gebuehr_ID, Text, Erfasst_Am, Erfasst_Von) VALUES (?, ?, ?, ?, ?, ?, {m}, ?, ?, ?, ?, ?, ?, ?, ?)"
        ),
        vec![
            Value::Int(adr),
            stored_auftrag.as_deref().map(opt_text).unwrap_or(Value::Null),
            opt_int(bestellung),
            opt_int(input.bestellen_id),
            opt_int(input.eingangsbeleg_id),
            Value::Date(am),
            dval(betrag),
            Value::Text(konto.into()),
            opt_int(bank),
            Value::Text(acc.chart.clone()),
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
    // a released document: cleared at once
    if let (Some((v, rel_date, _)), Some((d, _))) = (&released, &doc) {
        let p = get_tx(tx, id).await?;
        let n = clear_tx(tx, actor, &p, d, v, *rel_date).await?;
        done.push(n);
        let rows = incoming::rows_of(tx, d.id).await?;
        let s = decimal::fixed(incoming::balance_of(&rows, v), Scale::Money);
        if s < Decimal::ZERO {
            warnungen.push(format!("Vorkasse übersteigt {}: Guthaben beim Lieferanten {} – über „Erstattung erhalten“ ausgleichen", d.belegnr, journal::money(-s)));
        }
        saldo = Some(s);
    }
    if let Some((d, _)) = doc.as_ref().filter(|(d, _)| d.status == incoming::NEW) {
        if let Some(b) = d.brutto {
            let before: Decimal = of_docs_tx(tx, &[d.id]).await?.remove(&d.id).unwrap_or_default().iter().filter(|p| p.status != CANCELLED).map(|p| p.betrag).sum();
            if before > b {
                warnungen.push(format!("Vorkasse zu {} ({}) übersteigt den Bruttobetrag {}: nach der Freigabe bleibt ein Guthaben beim Lieferanten", d.belegnr, journal::money(before), journal::money(b)));
            }
        }
    }
    let vorkasse = get_tx(tx, id).await?;
    Ok(Recorded { vorkasse, buchungen: done, saldo, warnungen })
}

/// Reclassifies prepayment `p` with released document `d` (payables account
/// `v`): Verbindlichkeiten an Geleistete Anzahlungen, dated `on` (not before
/// the payment), and remembers it. Returns the booking number.
async fn clear_tx(tx: &mut Tx, actor: &Actor, p: &Prepayment, d: &IncomingDoc, v: &str, on: NaiveDate) -> Result<String> {
    let am = p.am.map(|a| a.max(on)).unwrap_or(on);
    let post = Post {
        belegdatum: am,
        soll: v.to_string(),
        haben: p.anzahlungskonto.clone(),
        kontenrahmen: p.kontenrahmen.clone(),
        betrag: p.betrag,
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
    tx.execute(&format!("UPDATE {TABLE} SET Eingangsbeleg_ID = ?, Verrechnung_ID = ? WHERE ID = ?"), &[Value::Int(d.id), Value::Int(bid), Value::Int(p.id)]).await?;
    Ok(n)
}

// ---------------------------------------------------------------------------
// Release of a document
// ---------------------------------------------------------------------------

/// A prepayment a release takes over.
#[derive(Debug, Clone, Serialize)]
pub struct Planned {
    pub id: i64,
    pub am: Option<NaiveDate>,
    pub betrag: Decimal,
    pub konto: String,
    pub buchungsnr: Option<String>,
    pub lieferant_auftrag: Option<String>,
    /// auswahl | beleg | bestellung | auftrag
    pub regel: &'static str,
}

/// What a release does with prepayments (shown before asking).
#[derive(Debug, Clone, Serialize)]
pub struct ReleaseClearing {
    pub anzahlungen: Vec<Planned>,
    pub summe: Decimal,
    /// open on the document afterwards (negative: credit with the supplier)
    pub offen_nachher: Decimal,
    /// further open prepayments of the supplier not taken (to choose)
    pub weitere: Vec<Planned>,
    pub hinweise: Vec<String>,
}

/// Open prepayments of supplier `adr`.
async fn open_of_supplier(tx: &mut Tx, adr: i64) -> Result<Vec<Prepayment>> {
    let sql = format!("{} WHERE v.Adr_ID = ? AND v.Verrechnung_ID IS NULL AND v.Storno_ID IS NULL ORDER BY v.Am, v.ID", select_sql(tx.backend));
    tx.query(&sql, &[Value::Int(adr)]).await?.iter().map(of).collect()
}

fn planned(p: &Prepayment, regel: &'static str) -> Planned {
    Planned { id: p.id, am: p.am, betrag: p.betrag, konto: p.konto.clone(), buchungsnr: p.buchungsnr.clone(), lieferant_auftrag: p.lieferant_auftrag.clone(), regel }
}

/// Which prepayments the release of `d` (gross `brutto`, chart `chart`)
/// takes: `chosen` (ids; an empty list: none), else those assigned to the
/// document and the open ones of the same supplier naming its purchase
/// order or order number. None when the supplier has no open prepayment.
/// Refused: chosen ones that are not open prepayments of this supplier, and
/// a document paid at the release with prepayments assigned to it.
pub(crate) async fn plan_release(tx: &mut Tx, d: &IncomingDoc, chart: &str, brutto: Decimal, chosen: Option<&[i64]>) -> Result<Option<ReleaseClearing>> {
    if !available(&tx.schema) {
        return Ok(None);
    }
    let Some(adr) = d.adr_id else { return Ok(None) };
    // assigned to another supplier's document? (the supplier was changed): those are not open for this one
    let all = open_of_supplier(tx, adr).await?;
    let foreign: Vec<&Prepayment> = match chosen {
        Some(ids) => {
            let mut v = Vec::new();
            for id in ids {
                let p = all.iter().find(|p| p.id == *id).ok_or_else(|| invalid(format!("Vorkasse {id}: keine offene Vorkasse dieses Lieferanten")))?;
                v.push(p);
            }
            v
        }
        None => Vec::new(),
    };
    let assigned: Vec<&Prepayment> = all.iter().filter(|p| p.eingangsbeleg_id == Some(d.id)).collect();
    if all.is_empty() {
        return Ok(None);
    }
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
        hinweise.push(format!("Der Lieferant hat offene Vorkasse ({}) – dieser Beleg verrechnet sie nicht", journal::money(all.iter().map(|p| p.betrag).sum())));
        return Ok(Some(ReleaseClearing { anzahlungen: vec![], summe: Decimal::ZERO, offen_nachher: brutto, weitere: all.iter().map(|p| planned(p, RULE_DOC)).collect(), hinweise }));
    }
    let auftrag = d.lieferant_auftrag.as_deref().map(norm_order).filter(|a| !a.is_empty());
    let mut take: Vec<Planned> = Vec::new();
    match chosen {
        Some(_) => take.extend(foreign.iter().map(|p| planned(p, RULE_CHOSEN))),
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
                    take.push(planned(p, r));
                }
            }
        }
    }
    // a reclassification stays in the prepayment's chart
    let mut keep = Vec::new();
    for t in take {
        let p = all.iter().find(|p| p.id == t.id).ok_or_else(|| anyhow!("Vorkasse {} fehlt", t.id))?;
        if p.kontenrahmen != chart {
            if chosen.is_some() {
                return Err(invalid(format!("Vorkasse {} ist im Kontenrahmen {} gebucht, der Beleg im Kontenrahmen {chart}: nicht verrechenbar", p.buchungsnr.clone().unwrap_or_default(), p.kontenrahmen)));
            }
            hinweise.push(format!("Vorkasse {} im Kontenrahmen {} – nicht verrechnet (Beleg im Kontenrahmen {chart})", p.buchungsnr.clone().unwrap_or_default(), p.kontenrahmen));
            continue;
        }
        keep.push(t);
    }
    let summe: Decimal = keep.iter().map(|p| p.betrag).sum();
    let offen_nachher = brutto - summe;
    if !keep.is_empty() {
        hinweise.push(format!(
            "Vorkasse {} wird verrechnet (Verbindlichkeiten an Geleistete Anzahlungen): {}",
            journal::money(summe),
            keep.iter().map(|p| format!("{} vom {}", journal::money(p.betrag), p.am.map(de).unwrap_or_default())).collect::<Vec<_>>().join(", ")
        ));
        if offen_nachher < Decimal::ZERO {
            hinweise.push(format!("Die Vorkasse übersteigt den Beleg um {}: Guthaben beim Lieferanten – über „Erstattung erhalten“ ausgleichen", journal::money(-offen_nachher)));
        } else if offen_nachher > Decimal::ZERO {
            hinweise.push(format!("Danach noch offen: {}", journal::money(offen_nachher)));
        }
    }
    let weitere: Vec<Planned> = all.iter().filter(|p| !keep.iter().any(|k| k.id == p.id)).filter(|p| p.eingangsbeleg_id.is_none() || p.eingangsbeleg_id == Some(d.id)).map(|p| planned(p, RULE_CHOSEN)).collect();
    if !weitere.is_empty() && chosen.is_none() {
        hinweise.push(format!(
            "Weitere offene Vorkasse dieses Lieferanten ({}) ohne passende Bestellung oder Auftragsnummer – bei Bedarf zur Verrechnung auswählen",
            weitere.iter().map(|p| format!("{} vom {}", journal::money(p.betrag), p.am.map(de).unwrap_or_default())).collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(Some(ReleaseClearing { anzahlungen: keep, summe, offen_nachher, weitere, hinweise }))
}

/// Books the reclassifications planned in `c` for document `d` released on
/// `on` (its release booking's date) with payables account `v` – in the
/// release's transaction, the rows locked and checked again.
pub(crate) async fn release_tx(tx: &mut Tx, actor: &Actor, d: &IncomingDoc, c: &ReleaseClearing, v: &str, on: NaiveDate) -> Result<Vec<String>> {
    let mut done = Vec::new();
    for t in &c.anzahlungen {
        tx.query(&format!("SELECT ID FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(t.id)]).await?;
        let p = get_tx(tx, t.id).await?;
        if p.status != OPEN || p.eingangsbeleg_id.is_some_and(|e| e != d.id) || Some(p.adr_id) != d.adr_id {
            return Err(conflict(format!("Vorkasse {} wurde inzwischen geändert – bitte erneut freigeben", p.buchungsnr.unwrap_or_default())));
        }
        done.push(clear_tx(tx, actor, &p, d, v, on).await?);
    }
    Ok(done)
}

/// After document `doc` was cancelled (its reclassifications are mirrored
/// with its other bookings) or discarded: its prepayments are open again and
/// no longer assigned. Returns a note naming them (None without).
pub(crate) async fn on_doc_cancel_tx(tx: &mut Tx, doc: &IncomingDoc) -> Result<Option<String>> {
    if !available(&tx.schema) {
        return Ok(None);
    }
    let mine: Vec<Prepayment> = of_docs_tx(tx, &[doc.id]).await?.remove(&doc.id).unwrap_or_default().into_iter().filter(|p| p.storno_id.is_none()).collect();
    if mine.is_empty() {
        return Ok(None);
    }
    tx.execute(&format!("UPDATE {TABLE} SET Verrechnung_ID = NULL, Eingangsbeleg_ID = NULL WHERE Eingangsbeleg_ID = ? AND Storno_ID IS NULL"), &[Value::Int(doc.id)]).await?;
    Ok(Some(format!(
        "Vorkasse zu {} ist wieder offen ({}): sie wird mit dem nächsten passenden Beleg verrechnet oder über „Vorkasse stornieren“ zurückgenommen",
        doc.belegnr,
        mine.iter().map(|p| format!("{} vom {}", journal::money(p.betrag), p.am.map(de).unwrap_or_default())).collect::<Vec<_>>().join(", ")
    )))
}

// ---------------------------------------------------------------------------
// Reversal
// ---------------------------------------------------------------------------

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

async fn reversed(tx: &mut Tx, id: i64) -> Result<bool> {
    Ok(tx.scalar(&format!("SELECT COUNT(*) AS n FROM {} WHERE Storno_Von_ID = ?", journal::TABLE), &[Value::Int(id)]).await?.as_i64().unwrap_or(0) > 0)
}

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

/// Reverses prepayment `id` (in the caller's transaction): its
/// reclassification when it is cleared, the prepayment and its fee – each
/// mirrored as `Zahlungsstorno`, dated `am` (default today; not before the
/// payment or the reclassification).
pub(crate) async fn cancel_tx(tx: &mut Tx, actor: &Actor, id: i64, am: Option<NaiveDate>) -> Result<Recorded> {
    require(&tx.schema)?;
    // the document first (lock order as at the release: document → prepayment)
    let first = get_tx(tx, id).await?;
    let doc = match first.eingangsbeleg_id {
        Some(e) => Some(incoming::locked(tx, e).await?.0),
        None => None,
    };
    tx.query(&format!("SELECT ID FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(id)]).await?;
    let p = get_tx(tx, id).await?;
    if p.eingangsbeleg_id != first.eingangsbeleg_id {
        return Err(conflict(format!("Vorkasse {id} wurde inzwischen geändert – bitte erneut stornieren")));
    }
    let nr = p.buchungsnr.clone().unwrap_or_else(|| id.to_string());
    if p.storno_id.is_some() {
        return Err(conflict(format!("Die Vorkasse {nr} ist schon storniert")));
    }
    let today = super::today();
    let am = am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Stornodatum {} liegt in der Zukunft", de(am))));
    }
    let not_before = [p.am, p.verrechnet_am].into_iter().flatten().max();
    if let Some(n) = not_before.filter(|n| am < *n) {
        return Err(invalid(format!("Stornodatum {} liegt vor der Buchung der Vorkasse vom {}", de(am), de(n))));
    }
    let mut done = Vec::new();
    let mut saldo = None;
    if let Some(v) = p.verrechnung_id {
        if !reversed(tx, v).await? {
            let b = booking_tx(tx, v).await?;
            done.push(journal::post(tx, actor, &mirror(&b, am, cut(&format!("Storno Vorkasse {} ({})", b.buchungsnr, p.eingangsbeleg_nr.clone().unwrap_or_default()), journal::TEXT_MAX))).await?);
        }
    }
    let head = booking_tx(tx, p.buchung_id).await?;
    let n = journal::post(tx, actor, &mirror(&head, am, cut(&format!("Storno Vorkasse {}", head.buchungsnr), journal::TEXT_MAX))).await?;
    let storno = booking_id(tx, &n).await?;
    done.push(n);
    if let Some(f) = p.gebuehr_id {
        if !reversed(tx, f).await? {
            let b = booking_tx(tx, f).await?;
            done.push(journal::post(tx, actor, &mirror(&b, am, cut(&format!("Storno Gebühr {}", b.buchungsnr), journal::TEXT_MAX))).await?);
        }
    }
    tx.execute(&format!("UPDATE {TABLE} SET Storno_ID = ? WHERE ID = ?"), &[Value::Int(storno), Value::Int(id)]).await?;
    if let Some(d) = doc.filter(|d| d.status == incoming::RELEASED) {
        let rows = incoming::rows_of(tx, d.id).await?;
        saldo = incoming::payable_account(&rows).map(|v| decimal::fixed(incoming::balance_of(&rows, &v), Scale::Money));
    }
    let vorkasse = get_tx(tx, id).await?;
    tracing::debug!("Vorkasse {nr} storniert ({})", actor.user);
    Ok(Recorded { vorkasse, buchungen: done, saldo, warnungen: Vec::new() })
}

// ---------------------------------------------------------------------------
// Order list
// ---------------------------------------------------------------------------

/// The prepayments (not cancelled) of the order lines `lines` – (id,
/// active supplier, supplier's order number, purchase order) – by line: on
/// the line itself, on its purchase order, or with the same supplier and
/// order number.
pub(crate) fn of_lines(all: &[Prepayment], lines: &[(i64, Option<i64>, Option<String>, Option<i64>)]) -> HashMap<i64, Decimal> {
    let mut out = HashMap::new();
    for (id, adr, auftrag, be) in lines {
        let a = auftrag.as_deref().map(norm_order).filter(|a| !a.is_empty());
        let sum: Decimal = all
            .iter()
            .filter(|p| {
                p.bestellen_id == Some(*id)
                    || (be.is_some() && p.bestellung_id == *be)
                    || (adr.is_some_and(|x| x == p.adr_id) && a.is_some() && p.lieferant_auftrag.as_deref().map(norm_order) == a)
            })
            .map(|p| p.betrag)
            .sum();
        if sum > Decimal::ZERO {
            out.insert(*id, decimal::fixed(sum, Scale::Money));
        }
    }
    out
}

#[cfg(test)]
#[path = "prepayment_tests.rs"]
pub(crate) mod tests;
