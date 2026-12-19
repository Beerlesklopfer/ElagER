// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Goods received not invoiced (Wareneingang ohne Rechnung, WE/RE-Verrechnung;
//! `docs/BUCHHALTUNG.md`, Nutzer 19.12.2026). Column `elager_buchung.Bewegung_ID`
//! (v43, `db::ddl_journal`), booking case `we_re_verrechnung`.
//!
//! * **Receipt** ([`on_receipt`], called by `orders::receive` in the stock
//!   transaction): when the bookkeeping is set up (journal v43 and a company
//!   version valid on the receipt date), the order line belongs to a purchase
//!   order (`BE…`, not cancelled) and has a price, every stock movement of the
//!   receipt gets one booking `wareneingang` an `we_re_verrechnung` (pieces ×
//!   unit price; small business: gross with the standard VAT rate of the day,
//!   regular taxation: net), `Belegart` Rechnung (the list of document kinds
//!   is fixed by a CHECK SQLite cannot change), `Belegnr` = the purchase order,
//!   `Adr_ID` = the supplier, `Bewegung_ID` = the movement. A trigger refuses a
//!   second receipt booking of the same movement. Otherwise the receipt is
//!   booked into stock as before and the answer names why no booking was
//!   written (no price, no purchase order, incomplete account mapping).
//! * **Release of an incoming document** with a purchase order ([`plan_release`],
//!   `incoming::release`): the open receipts of the order's lines are cleared
//!   oldest first up to the gross amount of the document – `we_re_verrechnung`
//!   an Verbindlichkeiten (or bank, cash, PayPal, private deposits when paid at
//!   release), one booking per movement, never more than open and never more
//!   than the document. What the document has beyond the cleared amount
//!   (shipping, price increase, goods not received yet) goes to its booking
//!   case as before. A final invoice (`schlussrechnung`) also clears what is
//!   left open of the order against the document's booking case
//!   (`we_re_verrechnung` an Aufwand, case `we_re_ausgleich`: the receipts
//!   were valued too high).
//! * **Receipt after the invoice**: what a released document of the order
//!   booked to its booking case and no later receipt has taken yet is matched
//!   right away (`we_re_verrechnung` an Aufwand, `we_re_ausgleich`, with the
//!   document's `Eingangsbeleg_ID`): the expense is not booked twice.
//! * **Cancelling the document** mirrors all of its bookings (incoming.rs),
//!   with their movement: the receipts are open again.
//! * Open per movement = credit − debit on the WE/RE account of its receipt
//!   booking over every booking that names the movement ([`open_list`]).
//! * [`backfill`]: receipts since a date without a WE/RE booking whose
//!   purchase order has no released incoming document; dry run by default.

use super::incoming::{self, IncomingDoc};
use super::invoice::{date, lock_suffix, text};
use super::journal::{self, Accounts, Booking, Post};
use super::purchase_order as po;
use super::sales_company;
use super::{invalid, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Row, RowExt, Schema, Tx, Value};
use anyhow::Result;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::str::FromStr;

/// Booking case of the clearing account (mapping key).
pub const CASE: &str = "we_re_verrechnung";
/// Booking case of the bookings that clear the account against an expense
/// account (final invoice, receipt after the invoice). Not a mapping key.
pub const ADJUST: &str = "we_re_ausgleich";
/// Booking case of the receipt's expense side.
pub const GOODS: &str = "wareneingang";

/// Shown with the list.
pub const NOTE: &str = "Interne Auswertung – keine Steuerberatung. WE/RE-Verrechnungskonto und EÜR-Behandlung: Steuerberater prüft";

/// Everything the WE/RE bookings need exists (journal v43, purchase orders, company).
pub fn available(schema: &Schema) -> bool {
    journal::available(schema)
        && journal::has_movement(schema)
        && po::available(schema)
        && schema.has_table(sales_company::TABLE)
        && schema.has_table("bauteilbewegung")
        && schema.has_table("bestellen")
}

fn m2(d: Decimal) -> Decimal {
    decimal::fixed(d, Scale::Money)
}

fn dec_of(f: f64) -> Option<Decimal> {
    if !f.is_finite() {
        return None;
    }
    Decimal::from_str(&format!("{f}")).ok()
}

/// The purchase order (`BE…`, not cancelled; a sent one first, then the newest)
/// of order line `bestellen_id`: (id, number, supplier, supplier name, line number).
async fn order_of_line(tx: &mut Tx, bestellen_id: i64) -> Result<Option<(i64, String, Option<i64>, String, Option<i64>)>> {
    let r = tx
        .query_one(
            &format!(
                "SELECT b.ID AS id, b.Nummer AS nummer, b.Adr_ID AS adr_id, b.Lieferant_Name AS lname, p.Nr AS nr FROM {} p JOIN {} b ON b.ID = p.Bestellung_ID \
                 WHERE p.Bestellen_ID = ? AND b.Status <> '{}' ORDER BY CASE WHEN b.Status = '{}' THEN 0 ELSE 1 END, b.ID DESC LIMIT 1",
                po::POS,
                po::TABLE,
                po::CANCELLED,
                po::SENT
            ),
            &[Value::Int(bestellen_id)],
        )
        .await?;
    Ok(r.map(|r| (r.int("id").unwrap_or_default(), text(&r, "nummer"), r.int("adr_id"), text(&r, "lname"), r.int("nr"))))
}

/// Locks the purchase order row: receipts, releases and cancellations of its
/// documents are serialised (lock order: order line or document first, then this).
pub(crate) async fn lock_order(tx: &mut Tx, bestellung_id: i64) -> Result<()> {
    if po::available(&tx.schema) {
        tx.query(&format!("SELECT ID FROM {} WHERE ID = ?{}", po::TABLE, lock_suffix(tx.backend)), &[Value::Int(bestellung_id)]).await?;
    }
    Ok(())
}

/// The value of `pieces` at the net unit price `unit` on `datum`: small business
/// gross with the standard VAT rate valid that day (as the project's order
/// history computes it), regular taxation net. Err(text): why there is none.
async fn value_of(tx: &mut Tx, pieces: f64, unit: f64, small: bool, datum: NaiveDate) -> Result<std::result::Result<Decimal, String>> {
    let (Some(p), Some(u)) = (dec_of(pieces), dec_of(unit)) else { return Ok(Err("Menge oder Preis ungültig".into())) };
    let net = super::einvoice::round2(p * u);
    if !small {
        return Ok(Ok(net));
    }
    if !tx.schema.has_table("elager_ust_satz") {
        return Ok(Err("USt-Sätze fehlen (Kleinunternehmer: gebucht wird brutto)".into()));
    }
    match super::sales::vat_rate(tx, "S", super::sales::LEVEL_NORMAL, datum).await? {
        Some(v) => Ok(Ok(super::projectorders::gross(net, v.rate))),
        None => Ok(Err(format!("kein Regelsteuersatz am {} (Kleinunternehmer: gebucht wird brutto)", super::einvoice::de_date(datum)))),
    }
}

/// What a receipt booked or why it did not.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Outcome {
    pub buchungen: Vec<String>,
    pub warnungen: Vec<String>,
}

/// One stock movement of a receipt: id and pieces (> 0).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Movement {
    pub(crate) bewegung_id: i64,
    pub(crate) stueck: f64,
}

/// The WE/RE bookings of a receipt of order line `line` (the locked
/// `bestellen` row) in the stock transaction `tx`; see the module docs.
pub(crate) async fn on_receipt(tx: &mut Tx, actor: &Actor, line: &Row, moves: &[Movement], unit: Option<f64>, datum: NaiveDate) -> Result<Outcome> {
    let mut out = Outcome::default();
    if !available(&tx.schema) {
        return Ok(out);
    }
    // the bookkeeping is used from the first company version on
    let Some(company) = sales_company::valid_on_tx(tx, datum, false).await? else { return Ok(out) };
    let id = line.int("id").unwrap_or_default();
    let Some((bid, nummer, adr, lname, nr)) = order_of_line(tx, id).await? else {
        out.warnungen.push(format!("Bestellposition #{id} gehört zu keinem Bestellschein (BE…) – keine WE/RE-Buchung, die Lieferantenrechnung bucht den Aufwand"));
        return Ok(out);
    };
    let Some(unit) = unit.filter(|u| u.is_finite() && *u > 0.0) else {
        out.warnungen.push(format!("Bestellposition #{id} ({nummer}) ohne Preis – keine WE/RE-Buchung"));
        return Ok(out);
    };
    let acc = Accounts::on(tx, datum).await?;
    let (goods, clearing) = match (acc.get(GOODS), acc.get(CASE)) {
        (Ok(g), Ok(c)) => (g, c),
        (Err(e), _) | (_, Err(e)) => {
            out.warnungen.push(format!("Keine WE/RE-Buchung: {e}"));
            return Ok(out);
        }
    };
    lock_order(tx, bid).await?;
    let pos = nr.map(|n| format!(" Pos. {n}")).unwrap_or_default();
    for m in moves.iter().filter(|m| m.stueck > 0.0) {
        if receipt_booked(tx, m.bewegung_id).await? {
            continue;
        }
        let betrag = match value_of(tx, m.stueck, unit, company.kleinunternehmer, datum).await? {
            Ok(b) if b > Decimal::ZERO => b,
            Ok(_) => continue,
            Err(why) => {
                out.warnungen.push(format!("Keine WE/RE-Buchung für Bestellposition #{id}: {why}"));
                continue;
            }
        };
        let p = Post {
            belegdatum: datum,
            soll: goods.clone(),
            haben: clearing.clone(),
            kontenrahmen: acc.chart.clone(),
            betrag,
            buchungsfall: CASE.into(),
            belegart: journal::KIND_INVOICE,
            belegnr: nummer.clone(),
            rechnung_id: None,
            adr_id: adr,
            bankkonto_id: None,
            gegen_bankkonto_id: None,
            storno_von_id: None,
            text: format!("WE {nummer}{pos} {lname}"),
            eingangsbeleg_id: None,
            projekt_id: None,
            bewegung_id: Some(m.bewegung_id),
        };
        out.buchungen.push(journal::post(tx, actor, &p).await?);
        // the invoice came first: take what its release booked as expense
        out.buchungen.extend(match_released(tx, actor, bid, &nummer, m.bewegung_id, &acc.chart, &clearing, betrag, datum).await?);
    }
    Ok(out)
}

/// The movement has its receipt booking.
async fn receipt_booked(tx: &mut Tx, bewegung_id: i64) -> Result<bool> {
    Ok(tx
        .query_one(
            &format!("SELECT ID FROM {} WHERE Bewegung_ID = ? AND Eingangsbeleg_ID IS NULL AND Storno_Von_ID IS NULL", journal::TABLE),
            &[Value::Int(bewegung_id)],
        )
        .await?
        .is_some())
}

/// Released documents of purchase order `bid` (not credit notes), oldest first.
async fn released_docs(tx: &mut Tx, bid: i64) -> Result<Vec<i64>> {
    let rows = tx
        .query(
            &format!("SELECT ID FROM {} WHERE Bestellung_ID = ? AND Status = '{}' ORDER BY ID", incoming::TABLE, incoming::RELEASED),
            &[Value::Int(bid)],
        )
        .await?;
    Ok(rows.iter().filter_map(|r| r.int("id")).collect())
}

/// Bookings of document `id`.
async fn doc_rows(tx: &mut Tx, id: i64) -> Result<Vec<Booking>> {
    let sql = format!("{} WHERE Eingangsbeleg_ID = ? ORDER BY ID", journal::select_for(tx.backend, &tx.schema));
    tx.query(&sql, &[Value::Int(id)]).await?.iter().map(journal::booking_of).collect()
}

/// Rows not reversed and no reversal.
fn live(rows: &[Booking]) -> Vec<&Booking> {
    let reversed: Vec<i64> = rows.iter().filter_map(|b| b.storno_von_id).collect();
    rows.iter().filter(|b| b.storno_von_id.is_none() && !reversed.contains(&b.id)).collect()
}

/// What a released document booked to its expense case (no movement) and no
/// receipt has taken yet: (expense account, amount ≥ 0, chart).
fn unmatched(rows: &[Booking], case: &str) -> Option<(String, Decimal, String)> {
    let l = live(rows);
    let head = l.iter().find(|b| b.belegart == journal::KIND_INVOICE && b.buchungsfall == case && b.bewegung_id.is_none())?;
    let booked: Decimal = l.iter().filter(|b| b.belegart == journal::KIND_INVOICE && b.buchungsfall == case && b.bewegung_id.is_none()).map(|b| b.betrag).sum();
    let taken: Decimal = l.iter().filter(|b| b.buchungsfall == ADJUST && b.haben_konto == head.soll_konto).map(|b| b.betrag).sum();
    Some((head.soll_konto.clone(), (booked - taken).max(Decimal::ZERO), head.kontenrahmen.clone()))
}

/// Receipt after the invoice: clears the new receipt booking (`amount` on
/// `clearing`) against what released documents of the order booked as expense.
#[allow(clippy::too_many_arguments)]
async fn match_released(tx: &mut Tx, actor: &Actor, bid: i64, nummer: &str, bewegung_id: i64, chart: &str, clearing: &str, amount: Decimal, datum: NaiveDate) -> Result<Vec<String>> {
    let mut left = amount;
    let mut done = Vec::new();
    for doc_id in released_docs(tx, bid).await? {
        if left <= Decimal::ZERO {
            break;
        }
        let d = incoming::doc_tx(tx, doc_id).await?;
        let Some(d) = d.filter(|d| !d.gutschrift) else { continue };
        let Some(case) = d.buchungsfall.clone() else { continue };
        let rows = doc_rows(tx, doc_id).await?;
        let Some((expense, free, c)) = unmatched(&rows, &case) else { continue };
        if c != chart || free <= Decimal::ZERO {
            continue;
        }
        let take = left.min(free);
        let p = Post {
            belegdatum: datum,
            soll: clearing.to_string(),
            haben: expense,
            kontenrahmen: chart.to_string(),
            betrag: take,
            buchungsfall: ADJUST.into(),
            belegart: journal::KIND_INVOICE,
            belegnr: d.belegnr.clone(),
            rechnung_id: None,
            adr_id: d.adr_id,
            bankkonto_id: None,
            gegen_bankkonto_id: None,
            storno_von_id: None,
            text: format!("WE/RE-Ausgleich {} {nummer}", d.belegnr),
            eingangsbeleg_id: Some(doc_id),
            projekt_id: None,
            bewegung_id: Some(bewegung_id),
        };
        done.push(journal::post(tx, actor, &p).await?);
        left -= take;
    }
    Ok(done)
}

// ---------------------------------------------------------------------------
// Open receipts
// ---------------------------------------------------------------------------

/// The open amount of one movement from all its bookings.
#[derive(Debug, Clone)]
struct OpenMove {
    bewegung_id: i64,
    /// the receipt booking
    receipt: Booking,
    /// booked at receipt (less its reversal)
    betrag: Decimal,
    offen: Decimal,
}

/// Groups bookings naming a movement into the open amount per movement.
fn open_moves(rows: Vec<Booking>) -> Vec<OpenMove> {
    let mut by: BTreeMap<i64, Vec<Booking>> = BTreeMap::new();
    for b in rows {
        if let Some(m) = b.bewegung_id {
            by.entry(m).or_default().push(b);
        }
    }
    let mut out = Vec::new();
    for (m, rows) in by {
        let Some(receipt) = rows.iter().find(|b| b.eingangsbeleg_id.is_none() && b.storno_von_id.is_none()).cloned() else { continue };
        let we = receipt.haben_konto.clone();
        let mut offen = Decimal::ZERO;
        let mut betrag = Decimal::ZERO;
        for b in rows.iter().filter(|b| b.kontenrahmen == receipt.kontenrahmen) {
            if b.haben_konto == we {
                offen += b.betrag;
            } else if b.soll_konto == we {
                offen -= b.betrag;
            }
            if b.eingangsbeleg_id.is_none() {
                betrag += if b.haben_konto == we { b.betrag } else { -b.betrag };
            }
        }
        out.push(OpenMove { bewegung_id: m, receipt, betrag, offen });
    }
    out
}

/// Open movements of purchase order `bid` (oldest receipt first).
async fn open_of_order(tx: &mut Tx, bid: i64) -> Result<Vec<OpenMove>> {
    let sql = format!(
        "{} WHERE Bewegung_ID IN (SELECT m.ID FROM bauteilbewegung m WHERE m.Bestellen_ID IN (SELECT p.Bestellen_ID FROM {} p WHERE p.Bestellung_ID = ?)) ORDER BY ID",
        journal::select_for(tx.backend, &tx.schema),
        po::POS
    );
    let rows: Vec<Booking> = tx.query(&sql, &[Value::Int(bid)]).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
    let mut v: Vec<OpenMove> = open_moves(rows).into_iter().filter(|m| m.offen > Decimal::ZERO).collect();
    v.sort_by(|a, b| (a.receipt.belegdatum, a.receipt.id).cmp(&(b.receipt.belegdatum, b.receipt.id)));
    Ok(v)
}

/// One cleared receipt of a release.
#[derive(Debug, Clone, Serialize)]
pub struct Cleared {
    pub bewegung_id: i64,
    pub buchungsnr: String,
    pub datum: Option<NaiveDate>,
    /// open before
    pub offen: Decimal,
    /// cleared by the release (against payables / money)
    pub verrechnet: Decimal,
    /// cleared against the expense account (final invoice)
    pub ausgeglichen: Decimal,
    /// WE/RE account (credit of the receipt booking)
    pub konto: String,
}

/// What the release of a document with a purchase order books on WE/RE.
#[derive(Debug, Clone, Serialize)]
pub struct ReleaseClearing {
    pub bestellung_id: i64,
    pub bestellnr: Option<String>,
    pub schlussrechnung: bool,
    /// open on the order before the release (in the chart of the release)
    pub offen_vorher: Decimal,
    /// cleared against payables (or money / private deposits)
    pub verrechnet: Decimal,
    /// booked to the document's booking case (shipping, price difference, not received)
    pub aufwand: Decimal,
    /// final invoice: the rest of the order cleared against the booking case
    pub ausgleich: Decimal,
    pub offen_nachher: Decimal,
    pub positionen: Vec<Cleared>,
    pub hinweise: Vec<String>,
}

/// The clearing of a release (no write): document `d`, gross `brutto` in chart `chart`.
pub(crate) async fn plan_release(tx: &mut Tx, d: &IncomingDoc, chart: &str, brutto: Decimal, final_invoice: bool) -> Result<Option<ReleaseClearing>> {
    let Some(bid) = d.bestellung_id else { return Ok(None) };
    if d.gutschrift || !available(&tx.schema) {
        return Ok(None);
    }
    let nr = tx.query_one(&format!("SELECT Nummer FROM {} WHERE ID = ?", po::TABLE), &[Value::Int(bid)]).await?.map(|r| text(&r, "nummer"));
    let all = open_of_order(tx, bid).await?;
    let mut hinweise = Vec::new();
    let other: Decimal = all.iter().filter(|m| m.receipt.kontenrahmen != chart).map(|m| m.offen).sum();
    if other > Decimal::ZERO {
        hinweise.push(format!("{} WE/RE offen in einem anderen Kontenrahmen – nicht verrechnet", journal::money(other)));
    }
    let moves: Vec<OpenMove> = all.into_iter().filter(|m| m.receipt.kontenrahmen == chart).collect();
    let offen_vorher: Decimal = moves.iter().map(|m| m.offen).sum();
    let mut left = brutto;
    let mut positionen = Vec::new();
    for m in &moves {
        let take = left.min(m.offen).max(Decimal::ZERO);
        left -= take;
        let rest = m.offen - take;
        let ausgeglichen = if final_invoice { rest } else { Decimal::ZERO };
        if take.is_zero() && ausgeglichen.is_zero() {
            continue;
        }
        positionen.push(Cleared {
            bewegung_id: m.bewegung_id,
            buchungsnr: m.receipt.buchungsnr.clone(),
            datum: m.receipt.belegdatum,
            offen: m2(m.offen),
            verrechnet: m2(take),
            ausgeglichen: m2(ausgeglichen),
            konto: m.receipt.haben_konto.clone(),
        });
    }
    let verrechnet: Decimal = positionen.iter().map(|p| p.verrechnet).sum();
    let ausgleich: Decimal = positionen.iter().map(|p| p.ausgeglichen).sum();
    let offen_nachher = offen_vorher - verrechnet - ausgleich;
    if offen_vorher.is_zero() {
        hinweise.push(format!("Zur Bestellung {} ist kein Wareneingang offen: der Beleg bucht den Aufwand wie bisher", nr.clone().unwrap_or_default()));
    } else if offen_nachher > Decimal::ZERO {
        hinweise.push(format!(
            "Nach der Freigabe bleiben {} WE/RE der Bestellung {} offen (Teilrechnung?) – ist es die letzte Rechnung, „Schlussrechnung“ wählen",
            journal::money(offen_nachher),
            nr.clone().unwrap_or_default()
        ));
    }
    if ausgleich > Decimal::ZERO {
        hinweise.push(format!("Schlussrechnung: {} WE/RE werden gegen den Aufwand ausgeglichen (Wareneingang zu hoch bewertet)", journal::money(ausgleich)));
    }
    Ok(Some(ReleaseClearing {
        bestellung_id: bid,
        bestellnr: nr,
        schlussrechnung: final_invoice,
        offen_vorher: m2(offen_vorher),
        verrechnet: m2(verrechnet),
        aufwand: m2(brutto - verrechnet),
        ausgleich: m2(ausgleich),
        offen_nachher: m2(offen_nachher),
        positionen,
        hinweise,
    }))
}

// ---------------------------------------------------------------------------
// The list "Wareneingang ohne Rechnung"
// ---------------------------------------------------------------------------

/// Filter of the list.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Filter {
    /// supplier (address)
    pub adr_id: Option<i64>,
    /// purchase order (`elager_bestellung.ID`)
    pub bestellung_id: Option<i64>,
}

/// One open receipt.
#[derive(Debug, Clone, Serialize)]
pub struct OpenReceipt {
    pub bewegung_id: i64,
    pub bestellen_id: Option<i64>,
    pub bestellung_id: Option<i64>,
    pub bestellnr: Option<String>,
    pub adr_id: Option<i64>,
    pub lieferant: Option<String>,
    pub bezeichnung: Option<String>,
    pub stueck: Option<f64>,
    /// day of the receipt (stock movement), else of the booking
    pub eingang: Option<NaiveDate>,
    pub buchungsnr: String,
    pub kontenrahmen: String,
    pub konto: String,
    /// booked at receipt
    pub betrag: Decimal,
    pub verrechnet: Decimal,
    pub offen: Decimal,
    /// days since the receipt
    pub tage: Option<i64>,
}

/// A sum per purchase order or supplier.
#[derive(Debug, Clone, Serialize)]
pub struct Group {
    pub id: Option<i64>,
    pub name: String,
    pub positionen: usize,
    pub offen: Decimal,
    /// oldest receipt
    pub aeltester: Option<NaiveDate>,
    pub tage: Option<i64>,
}

/// The list "Wareneingang ohne Rechnung".
#[derive(Debug, Clone, Serialize)]
pub struct OpenList {
    pub positionen: Vec<OpenReceipt>,
    pub je_bestellung: Vec<Group>,
    pub je_lieferant: Vec<Group>,
    pub summe: Decimal,
    /// open total per chart and WE/RE account (the trial balance shows the same)
    pub konten: Vec<(String, String, Decimal)>,
    pub hinweis: &'static str,
}

/// Open receipts (goods received, not invoiced yet), oldest first.
pub async fn open_list(db: &Db, f: &Filter) -> Result<OpenList> {
    let mut out = OpenList { positionen: vec![], je_bestellung: vec![], je_lieferant: vec![], summe: m2(Decimal::ZERO), konten: vec![], hinweis: NOTE };
    if !available(&*db.schema().await) {
        return Ok(out);
    }
    let mut tx = db.begin_read().await?;
    let sql = format!("{} WHERE Bewegung_ID IS NOT NULL ORDER BY ID", journal::select_for(tx.backend, &tx.schema));
    let rows: Vec<Booking> = tx.query(&sql, &[]).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
    let moves: Vec<OpenMove> = open_moves(rows).into_iter().filter(|m| !m.offen.is_zero()).collect();
    let today = super::today();
    for m in moves {
        let mv = tx.query_one("SELECT Bestellen_ID AS bestellen_id, PMMenge AS pm, Datum AS datum FROM bauteilbewegung WHERE ID = ?", &[Value::Int(m.bewegung_id)]).await?;
        let bestellen_id = mv.as_ref().and_then(|r| r.int("bestellen_id"));
        let eingang = mv.as_ref().and_then(|r| date(r, "datum")).or(m.receipt.belegdatum);
        let (mut bestellung_id, mut bestellnr, mut lieferant) = (None, m.receipt.belegnr.clone(), None);
        if let Some(l) = bestellen_id {
            if let Some((id, nr, _, ln, _)) = order_of_line(&mut tx, l).await? {
                bestellung_id = Some(id);
                bestellnr = Some(nr);
                lieferant = Some(ln).filter(|s| !s.is_empty());
            }
        }
        if f.bestellung_id.is_some_and(|b| Some(b) != bestellung_id) || f.adr_id.is_some_and(|a| Some(a) != m.receipt.adr_id) {
            continue;
        }
        if lieferant.is_none() {
            if let Some(a) = m.receipt.adr_id {
                lieferant = tx
                    .query_one("SELECT COALESCE(Firma, Bezeichnung) AS n FROM adr WHERE ID = ?", &[Value::Int(a)])
                    .await?
                    .map(|r| text(&r, "n"))
                    .filter(|s| !s.is_empty());
            }
        }
        let bezeichnung = match bestellen_id {
            Some(l) => tx
                .query_one("SELECT Bezeichnung AS b FROM bestellen WHERE ID = ?", &[Value::Int(l)])
                .await?
                .map(|r| text(&r, "b"))
                .filter(|s| !s.is_empty()),
            None => None,
        };
        out.positionen.push(OpenReceipt {
            bewegung_id: m.bewegung_id,
            bestellen_id,
            bestellung_id,
            bestellnr,
            adr_id: m.receipt.adr_id,
            lieferant,
            bezeichnung: bezeichnung.or_else(|| m.receipt.text.clone()),
            stueck: mv.as_ref().and_then(|r| r.float("pm")),
            eingang,
            buchungsnr: m.receipt.buchungsnr.clone(),
            kontenrahmen: m.receipt.kontenrahmen.clone(),
            konto: m.receipt.haben_konto.clone(),
            betrag: m2(m.betrag),
            verrechnet: m2(m.betrag - m.offen),
            offen: m2(m.offen),
            tage: eingang.map(|e| (today - e).num_days()),
        });
    }
    drop(tx);
    out.positionen.sort_by(|a, b| (a.eingang, a.bewegung_id).cmp(&(b.eingang, b.bewegung_id)));
    out.summe = m2(out.positionen.iter().map(|p| p.offen).sum());
    let group = |key: &dyn Fn(&OpenReceipt) -> (Option<i64>, String)| -> Vec<Group> {
        let mut by: Vec<Group> = Vec::new();
        for p in &out.positionen {
            let (id, name) = key(p);
            match by.iter_mut().find(|g| g.id == id && g.name == name) {
                Some(g) => {
                    g.positionen += 1;
                    g.offen += p.offen;
                    if p.eingang < g.aeltester || g.aeltester.is_none() {
                        g.aeltester = p.eingang;
                    }
                }
                None => by.push(Group { id, name, positionen: 1, offen: p.offen, aeltester: p.eingang, tage: None }),
            }
        }
        for g in &mut by {
            g.offen = m2(g.offen);
            g.tage = g.aeltester.map(|e| (today - e).num_days());
        }
        by
    };
    out.je_bestellung = group(&|p| (p.bestellung_id, p.bestellnr.clone().unwrap_or_default()));
    out.je_lieferant = group(&|p| (p.adr_id, p.lieferant.clone().unwrap_or_default()));
    let mut k: BTreeMap<(String, String), Decimal> = BTreeMap::new();
    for p in &out.positionen {
        *k.entry((p.kontenrahmen.clone(), p.konto.clone())).or_default() += p.offen;
    }
    out.konten = k.into_iter().map(|((c, a), v)| (c, a, m2(v))).collect();
    Ok(out)
}

// ---------------------------------------------------------------------------
// Backfill
// ---------------------------------------------------------------------------

/// Input of [`backfill`].
#[derive(Debug, Clone, Deserialize)]
pub struct BackfillInput {
    /// receipts from this day on
    pub seit: NaiveDate,
    /// only list (default)
    #[serde(default = "yes")]
    pub dry_run: bool,
}

fn yes() -> bool {
    true
}

/// A receipt the backfill books (or would book).
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub bewegung_id: i64,
    pub bestellen_id: i64,
    pub bestellnr: String,
    pub datum: NaiveDate,
    pub stueck: f64,
    /// None: no value (the reason is in `grund`)
    pub betrag: Option<Decimal>,
    pub lieferant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grund: Option<String>,
}

/// Result of [`backfill`].
#[derive(Debug, Clone, Serialize)]
pub struct BackfillReport {
    pub dry_run: bool,
    pub seit: NaiveDate,
    pub kandidaten: Vec<Candidate>,
    pub summe: Decimal,
    pub buchungen: Vec<String>,
    pub hinweise: Vec<String>,
}

/// Receipts since `seit` without a WE/RE booking whose purchase order has no
/// released incoming document; booked (dated the receipt, shifted out of
/// locked months) unless `dry_run`.
pub async fn backfill(db: &Db, actor: &Actor, input: &BackfillInput) -> Result<BackfillReport> {
    if !available(&*db.schema().await) {
        return Err(invalid("Wareneingang ohne Rechnung braucht die ElageR-Erweiterung v43 (ElageR einmal mit beschreibbarer Datenbank starten)"));
    }
    if input.seit > super::today() {
        return Err(invalid("„seit“ liegt in der Zukunft"));
    }
    let run = || async {
        let mut tx = if input.dry_run { db.begin_read().await? } else { db.begin(&actor.user).await? };
        let rows = tx
            .query(
                &format!(
                    "SELECT m.ID AS id, m.Bestellen_ID AS bestellen_id, m.PMMenge AS pm, m.EPreis AS ep, m.Datum AS datum FROM bauteilbewegung m \
                     WHERE m.Bestellen_ID IS NOT NULL AND m.PMMenge > 0 AND m.Datum >= ? \
                     AND m.Bestellen_ID IN (SELECT p.Bestellen_ID FROM {} p) \
                     AND NOT EXISTS (SELECT 1 FROM {} j WHERE j.Bewegung_ID = m.ID) ORDER BY m.Datum, m.ID",
                    po::POS,
                    journal::TABLE
                ),
                &[Value::Date(input.seit)],
            )
            .await?;
        let mut report = BackfillReport { dry_run: input.dry_run, seit: input.seit, kandidaten: vec![], summe: m2(Decimal::ZERO), buchungen: vec![], hinweise: vec![] };
        let mut docs: HashMap<i64, bool> = HashMap::new();
        for r in rows {
            let (Some(mid), Some(line)) = (r.int("id"), r.int("bestellen_id")) else { continue };
            let Some(datum) = date(&r, "datum") else { continue };
            let Some((bid, nr, _, ln, _)) = order_of_line(&mut tx, line).await? else { continue };
            let invoiced = match docs.get(&bid) {
                Some(v) => *v,
                None => {
                    let v = !released_docs(&mut tx, bid).await?.is_empty();
                    docs.insert(bid, v);
                    v
                }
            };
            if invoiced {
                continue;
            }
            let stueck = r.float("pm").unwrap_or_default();
            let unit = r.float("ep").filter(|u| u.is_finite() && *u > 0.0);
            let company = sales_company::valid_on_tx(&mut tx, datum, false).await?;
            let mut c = Candidate { bewegung_id: mid, bestellen_id: line, bestellnr: nr.clone(), datum, stueck, betrag: None, lieferant: Some(ln).filter(|s| !s.is_empty()), grund: None };
            match (unit, company) {
                (None, _) => c.grund = Some("ohne Preis".into()),
                (_, None) => c.grund = Some(format!("keine Firmendaten am {}", super::einvoice::de_date(datum))),
                (Some(u), Some(co)) => match value_of(&mut tx, stueck, u, co.kleinunternehmer, datum).await? {
                    Ok(v) => c.betrag = Some(v),
                    Err(why) => c.grund = Some(why),
                },
            }
            if let Some(v) = c.betrag {
                report.summe += v;
            }
            if !input.dry_run && c.betrag.is_some() {
                let line_row = tx.query_one("SELECT * FROM bestellen WHERE ID = ?", &[Value::Int(line)]).await?.unwrap_or_default();
                let o = on_receipt(&mut tx, actor, &line_row, &[Movement { bewegung_id: mid, stueck }], unit, datum).await?;
                report.buchungen.extend(o.buchungen);
                report.hinweise.extend(o.warnungen);
            }
            report.kandidaten.push(c);
        }
        report.summe = m2(report.summe);
        if input.dry_run {
            drop(tx);
        } else {
            tx.commit().await?;
        }
        Ok(report)
    };
    let report = if input.dry_run { run().await? } else { crate::db::retry_deadlock(run).await? };
    if !input.dry_run {
        tracing::info!("WE/RE nachgebucht seit {}: {} Buchungen ({})", input.seit, report.buchungen.len(), actor.user);
    }
    Ok(report)
}

#[cfg(test)]
#[path = "we_re_tests.rs"]
pub(crate) mod tests;
