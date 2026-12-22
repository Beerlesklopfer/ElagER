// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Goods received not invoiced (Wareneingang ohne Rechnung, WE/RE-Verrechnung;
//! `docs/BUCHHALTUNG.md`, Nutzer 19.12.2026). Column `elager_buchung.Bewegung_ID`
//! (v43, `db::ddl_journal`), booking case `we_re_verrechnung`.
//!
//! * **Receipt** ([`on_receipt`], called by `orders::receive` in the stock
//!   transaction): when the bookkeeping is set up (journal v43 and a company
//!   version valid on the receipt date) and the order line has a supplier and
//!   a price – with or without a purchase order (`BE…`, sent) – every stock
//!   movement of the receipt gets one booking `wareneingang` an
//!   `we_re_verrechnung` (pieces × unit price of the purchase order line, else
//!   of the order line; small business: gross with the standard VAT rate of
//!   the day, regular taxation: net), `Belegart` Rechnung (the list of document
//!   kinds is fixed by a CHECK SQLite cannot change), `Belegnr` = the purchase
//!   order or the supplier's order number, `Adr_ID` = the supplier,
//!   `Bewegung_ID` = the movement. A trigger refuses a second receipt booking
//!   of the same movement. Whatever is missing or wrong is a warning: the
//!   bookkeeping never blocks a receipt.
//! * **Release of an incoming document** ([`plan_release`], `incoming::release`):
//!   open receipts of the same supplier – chosen ones, else those of the
//!   document's purchase order, else those whose order line names the
//!   document's `Lieferant_Auftrag` – are cleared oldest first up to the gross
//!   amount of the document – `we_re_verrechnung` an Verbindlichkeiten (or
//!   bank, cash, PayPal, private deposits when paid at release), one booking
//!   per movement, never more than open and never more than the document. The
//!   rest goes to its booking case as before. A final invoice
//!   (`schlussrechnung`) also clears what is left open of them against the
//!   document's booking case (`we_re_ausgleich`). A credit note clears
//!   receipts taken back after the invoice (WE/RE in debit).
//! * **Receipt after the invoice**: what a released document of the line
//!   booked to its booking case and no later receipt has taken yet is matched
//!   right away (`we_re_verrechnung` an Aufwand, `we_re_ausgleich`, with the
//!   document's `Eingangsbeleg_ID`); after a final invoice the whole receipt.
//! * **Cancelling the document** mirrors all of its bookings (incoming.rs),
//!   with their movement: the receipts are open again.
//! * **Taking a receipt back** ([`reverse_receipt`]): withdrawal from the same
//!   place, the order line's quantity and status, WE/RE an Wareneingang
//!   (`we_re_ruecknahme`) for its share.
//! * **Settling** ([`settle`]): what is open against the goods account, by hand.
//! * Open per movement = credit − debit on the WE/RE account of its receipt
//!   booking over every booking that names the movement ([`open_list`]).
//! * [`backfill`]: receipts since a date without a WE/RE booking whose order
//!   has no released incoming document; dry run by default, books only the
//!   receipts chosen.

use super::incoming::{self, IncomingDoc};
use super::invoice::{date, lock_suffix, text};
use super::journal::{self, Accounts, Booking, Post};
use super::purchase_order as po;
use super::sales_company;
use super::codes::{BEST_BESTELLT, BEST_EINGELAGERT, BEST_TEILLIEFERUNG};
use super::{conflict, invalid, not_found, Actor};
use crate::db::crud;
use crate::db::ddl_journal::RETURNS;
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Row, RowExt, Schema, Tx, Value};
use anyhow::Result;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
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

/// The sent purchase order (`BE…`, status versendet; the newest) of order
/// line `bestellen_id`: (id, number, supplier, supplier name, line number).
/// Drafts do not count: their lines are not ordered yet, and a draft's row is
/// locked before its lines (`purchase_order::mark_sent`, `update_draft`).
async fn order_of_line(tx: &mut Tx, bestellen_id: i64) -> Result<Option<(i64, String, Option<i64>, String, Option<i64>)>> {
    if !po::available(&tx.schema) {
        return Ok(None);
    }
    let r = tx
        .query_one(
            &format!(
                "SELECT b.ID AS id, b.Nummer AS nummer, b.Adr_ID AS adr_id, b.Lieferant_Name AS lname, p.Nr AS nr FROM {} p JOIN {} b ON b.ID = p.Bestellung_ID \
                 WHERE p.Bestellen_ID = ? AND b.Status = '{}' ORDER BY b.ID DESC LIMIT 1",
                po::POS,
                po::TABLE,
                po::SENT
            ),
            &[Value::Int(bestellen_id)],
        )
        .await?;
    Ok(r.map(|r| (r.int("id").unwrap_or_default(), text(&r, "nummer"), r.int("adr_id"), text(&r, "lname"), r.int("nr"))))
}

/// Locks the sent purchase order of order line `bestellen_id` (if any) before
/// the line itself is locked: receipts and reversals take the purchase order
/// first, like `purchase_order::mark_sent` (lock order: purchase order →
/// order line → variant → places → supplier).
pub(crate) async fn lock_order_of_line(tx: &mut Tx, bestellen_id: i64) -> Result<()> {
    if let Some((bid, ..)) = order_of_line(tx, bestellen_id).await? {
        lock_order(tx, bid).await?;
    }
    Ok(())
}

/// A supplier's order number for comparing: letters and digits only, upper
/// case („i 189846“, „I-189846“ and „I189846“ are the same order).
pub(crate) fn norm_order(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_uppercase()
}

/// Under what a received order line is booked: its purchase order (`BE…`)
/// when it has one, else the line itself – its active supplier (`UseLief12`
/// → `Lief1_Adr_ID`/`Lief2_Adr_ID`) and the supplier's order number (`Auftrag`).
#[derive(Debug, Clone, Default)]
pub(crate) struct LineInfo {
    pub(crate) id: i64,
    /// purchase order `elager_bestellung.ID`
    pub(crate) bid: Option<i64>,
    /// `Belegnr` of the bookings: the BE number, else the order number, else `Pos. <id>`
    pub(crate) belegnr: String,
    pub(crate) adr: Option<i64>,
    pub(crate) lieferant: String,
    /// line number on the purchase order
    pub(crate) nr: Option<i64>,
    /// the supplier's order number (`bestellen.Auftrag`)
    pub(crate) auftrag: Option<String>,
}

async fn adr_name(tx: &mut Tx, adr: i64) -> Result<String> {
    Ok(tx
        .query_one("SELECT COALESCE(Firma, Bezeichnung) AS n FROM adr WHERE ID = ?", &[Value::Int(adr)])
        .await?
        .map(|r| text(&r, "n"))
        .unwrap_or_default())
}

/// [`LineInfo`] of the `bestellen` row `line`.
pub(crate) async fn line_info(tx: &mut Tx, line: &Row) -> Result<LineInfo> {
    let id = line.int("id").unwrap_or_default();
    let auftrag = line.text("auftrag").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some((bid, nummer, adr, lname, nr)) = order_of_line(tx, id).await? {
        let lieferant = match (lname.is_empty(), adr) {
            (true, Some(a)) => adr_name(tx, a).await?,
            _ => lname,
        };
        return Ok(LineInfo { id, bid: Some(bid), belegnr: nummer, adr, lieferant, nr, auftrag });
    }
    let pre = if line.int("uselief12") == Some(2) { "lief2_" } else { "lief1_" };
    let adr = line.int(&format!("{pre}adr_id")).filter(|a| *a > 0);
    let lieferant = match adr {
        Some(a) => adr_name(tx, a).await?,
        None => String::new(),
    };
    let belegnr = auftrag.clone().unwrap_or_else(|| format!("Pos. {id}")).chars().take(40).collect();
    Ok(LineInfo { id, bid: None, belegnr, adr, lieferant, nr: None, auftrag })
}

/// Locks the purchase order row: receipts, releases and cancellations of its
/// documents are serialised (lock order: document → purchase order → order
/// line → supplier; receipts lock it before the order line, see
/// [`lock_order_of_line`]).
pub(crate) async fn lock_order(tx: &mut Tx, bestellung_id: i64) -> Result<()> {
    if po::available(&tx.schema) {
        tx.query(&format!("SELECT ID FROM {} WHERE ID = ?{}", po::TABLE, lock_suffix(tx.backend)), &[Value::Int(bestellung_id)]).await?;
    }
    Ok(())
}

/// Locks the supplier's address row: receipts, reversals, releases and
/// cancellations of one supplier's WE/RE are serialised (always the last
/// lock: after the order line, variant, places, document and purchase order).
pub(crate) async fn lock_supplier(tx: &mut Tx, adr: i64) -> Result<()> {
    tx.query(&format!("SELECT ID FROM adr WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(adr)]).await?;
    Ok(())
}

fn f64_of(d: Decimal) -> Option<f64> {
    d.to_string().parse::<f64>().ok()
}

/// The net unit price (per piece) of a received order line: the price of its
/// line on the sent purchase order (Einzelpreis per pack less discount / VPE),
/// else the line's price of the active supplier (`Lief1_EPreis`/`Lief2_EPreis`
/// per pack less `Rabatt` / `MengeVPE`, as `orders::receive` computes it).
pub(crate) async fn unit_price(tx: &mut Tx, line: &Row, info: &LineInfo) -> Result<Option<f64>> {
    let ok = |u: f64| u.is_finite() && u > 0.0;
    if let Some(b) = info.bid {
        let be = tx.backend;
        let r = tx
            .query_one(
                &format!(
                    "SELECT {}, {}, {} FROM {} WHERE Bestellung_ID = ? AND Bestellen_ID = ?",
                    decimal::select(be, "Einzelpreis", "ep"),
                    decimal::select(be, "Rabatt", "rab"),
                    decimal::select(be, "VPE", "vpe"),
                    po::POS
                ),
                &[Value::Int(b), Value::Int(info.id)],
            )
            .await?;
        if let Some(r) = r {
            let g = |k: &str| decimal::get(&r, k).ok().flatten().and_then(f64_of);
            if let Some(ep) = g("ep") {
                let vpe = g("vpe").filter(|v| *v > 0.0).unwrap_or(1.0);
                let u = ep * (1.0 - g("rab").unwrap_or(0.0) / 100.0) / vpe;
                return Ok(Some(u).filter(|u| ok(*u)));
            }
        }
    }
    let pre = if line.int("uselief12") == Some(2) { "lief2_" } else { "lief1_" };
    let vpe = line.float(&format!("{pre}mengevpe")).or(line.float("lief_mengevpe")).filter(|v| *v > 0.0).unwrap_or(1.0);
    let rab = line.float(&format!("{pre}rabatt")).unwrap_or(0.0);
    Ok(line.float(&format!("{pre}epreis")).map(|p| p * (1.0 - rab / 100.0) / vpe).filter(|u| ok(*u)))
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

/// A receipt cleared right away against an incoming document released before
/// the goods came (goods after the invoice).
#[derive(Debug, Clone, Serialize)]
pub struct Settled {
    pub eingangsbeleg_id: i64,
    pub belegnr: String,
    pub buchungsnr: String,
    pub betrag: Decimal,
}

/// What a receipt booked or why it did not.
#[derive(Debug, Default, Clone, Serialize)]
pub struct Outcome {
    pub buchungen: Vec<String>,
    pub warnungen: Vec<String>,
    /// goods after the invoice: which document took the receipt and how much
    pub ausgleich: Vec<Settled>,
}

/// One stock movement of a receipt: id and pieces (> 0).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Movement {
    pub(crate) bewegung_id: i64,
    pub(crate) stueck: f64,
}

/// Everything a receipt booking of an order line needs, checked before the
/// first write ([`prepare_receipt`]).
pub(crate) struct Prepared {
    small: bool,
    info: LineInfo,
    adr: i64,
    unit: f64,
    chart: String,
    goods: String,
    clearing: String,
}

/// Whether a receipt of order line `line` on `datum` books WE/RE: Ok(Ok(_))
/// yes, Ok(Err(Some(w))) no with warning `w`, Ok(Err(None)) no (bookkeeping
/// not in use). Reads only.
pub(crate) async fn prepare_receipt(tx: &mut Tx, line: &Row, datum: NaiveDate) -> Result<std::result::Result<Prepared, Option<String>>> {
    if !available(&tx.schema) {
        return Ok(Err(None));
    }
    // the bookkeeping is used from the first company version on
    let Some(company) = sales_company::valid_on_tx(tx, datum, false).await? else {
        let any = tx.scalar(&format!("SELECT COUNT(*) FROM {}", sales_company::TABLE), &[]).await?.as_i64().unwrap_or(0);
        return Ok(Err((any > 0).then(|| format!("Keine WE/RE-Buchung: keine Firmendaten gültig am {} (FiBu → Firma)", super::einvoice::de_date(datum)))));
    };
    let info = line_info(tx, line).await?;
    let id = info.id;
    let Some(adr) = info.adr else {
        return Ok(Err(Some(format!("Bestellposition #{id} ohne Lieferant – keine WE/RE-Buchung"))));
    };
    let Some(unit) = unit_price(tx, line, &info).await? else {
        return Ok(Err(Some(format!("Bestellposition #{id} ({}) ohne Preis – keine WE/RE-Buchung", info.belegnr))));
    };
    let acc = Accounts::on(tx, datum).await?;
    let (goods, clearing) = match (acc.get(GOODS), acc.get(CASE)) {
        (Ok(g), Ok(c)) => (g, c),
        (Err(e), _) | (_, Err(e)) => return Ok(Err(Some(format!("Keine WE/RE-Buchung: {e}")))),
    };
    if goods == clearing {
        return Ok(Err(Some(format!("Keine WE/RE-Buchung: Wareneingang und WE/RE-Verrechnung haben dasselbe Konto {goods} – Kontenzuordnung prüfen"))));
    }
    if !(1900..=9999).contains(&chrono::Datelike::year(&datum)) {
        return Ok(Err(Some(format!("Keine WE/RE-Buchung: ungültiges Jahr {datum}"))));
    }
    Ok(Ok(Prepared { small: company.kleinunternehmer, info, adr, unit, chart: acc.chart, goods, clearing }))
}

/// What receiving `pieces` of order line `id` today would book (preview of
/// MCP `receive_order`, gap L14): nothing is written.
#[derive(Debug, Serialize)]
pub struct ReceiptPreview {
    /// a WE/RE booking would be made
    pub bucht: bool,
    pub soll: Option<String>,
    pub haben: Option<String>,
    pub betrag: Option<Decimal>,
    pub belegnr: Option<String>,
    pub hinweis: Option<String>,
}

pub async fn receipt_preview(db: &Db, id: i64, pieces: f64) -> Result<ReceiptPreview> {
    // reads only: no write lock
    let mut tx = db.begin_read().await?;
    let line = crud::get_tx(&mut tx, "bestellen", id).await?.ok_or_else(|| not_found(format!("Bestellposition #{id} nicht gefunden")))?;
    let datum = super::today();
    let out = match prepare_receipt(&mut tx, &line, datum).await? {
        Err(w) => ReceiptPreview { bucht: false, soll: None, haben: None, betrag: None, belegnr: None, hinweis: w },
        Ok(p) => match value_of(&mut tx, pieces, p.unit, p.small, datum).await? {
            Ok(b) if b > Decimal::ZERO => ReceiptPreview { bucht: true, soll: Some(p.goods), haben: Some(p.clearing), betrag: Some(b), belegnr: Some(p.info.belegnr), hinweis: None },
            Ok(_) => ReceiptPreview { bucht: false, soll: None, haben: None, betrag: None, belegnr: Some(p.info.belegnr), hinweis: None },
            Err(why) => ReceiptPreview { bucht: false, soll: None, haben: None, betrag: None, belegnr: Some(p.info.belegnr), hinweis: Some(format!("Keine WE/RE-Buchung für Bestellposition #{id}: {why}")) },
        },
    };
    // reads only: dropped, never committed
    drop(tx);
    Ok(out)
}

/// The WE/RE bookings of a receipt of order line `line` (the locked
/// `bestellen` row) in the stock transaction `tx`; see the module docs.
///
/// A bookkeeping that is not set up or set up wrongly never blocks the
/// receipt: everything a booking needs (company version, supplier, price,
/// account mapping, two different accounts, VAT rate, a valid year for the
/// number range) is checked before the first write, and a missing part is a
/// warning in the answer. Only a database error aborts the receipt.
pub(crate) async fn on_receipt(tx: &mut Tx, actor: &Actor, line: &Row, moves: &[Movement], datum: NaiveDate) -> Result<Outcome> {
    on_receipt_as(tx, actor, line, moves, datum, true).await
}

/// [`on_receipt`]; with `may_book` false (MCP user without the accounting
/// right, gap L14) a receipt that would book is refused before the first
/// booking (`Forbidden`; the caller's transaction is dropped, nothing written).
pub(crate) async fn on_receipt_as(tx: &mut Tx, actor: &Actor, line: &Row, moves: &[Movement], datum: NaiveDate, may_book: bool) -> Result<Outcome> {
    let mut out = Outcome::default();
    let Prepared { small, info, adr, unit, chart, goods, clearing } = match prepare_receipt(tx, line, datum).await? {
        Ok(p) => p,
        Err(w) => {
            out.warnungen.extend(w);
            return Ok(out);
        }
    };
    let id = info.id;
    // the purchase order is locked already (before the order line); the supplier last
    if let Some(b) = info.bid {
        lock_order(tx, b).await?;
    }
    lock_supplier(tx, adr).await?;
    let pos = info.nr.map(|n| format!(" Pos. {n}")).unwrap_or_default();
    for m in moves.iter().filter(|m| m.stueck > 0.0) {
        if receipt_booked(tx, m.bewegung_id).await? {
            continue;
        }
        let betrag = match value_of(tx, m.stueck, unit, small, datum).await? {
            Ok(b) if b > Decimal::ZERO => b,
            Ok(_) => continue,
            Err(why) => {
                out.warnungen.push(format!("Keine WE/RE-Buchung für Bestellposition #{id}: {why}"));
                continue;
            }
        };
        if !may_book {
            return Err(super::DomainError::Forbidden(format!(
                "Keine Berechtigung: Einlagern von Bestellposition #{id} bucht Wareneingang an WE/RE ({}) – dafür fehlt das Recht „Einstellungen“ (Buchhaltung); nichts eingelagert",
                info.belegnr
            ))
            .into());
        }
        let p = Post {
            belegdatum: datum,
            soll: goods.clone(),
            haben: clearing.clone(),
            kontenrahmen: chart.clone(),
            betrag,
            buchungsfall: CASE.into(),
            belegart: journal::KIND_INVOICE,
            belegnr: info.belegnr.clone(),
            rechnung_id: None,
            adr_id: Some(adr),
            bankkonto_id: None,
            gegen_bankkonto_id: None,
            storno_von_id: None,
            text: format!("WE {}{pos} {}", info.belegnr, info.lieferant),
            eingangsbeleg_id: None,
            projekt_id: None,
            bewegung_id: Some(m.bewegung_id),
        };
        out.buchungen.push(journal::post(tx, actor, &p).await?);
        // the invoice came first: take what its release booked as expense
        for s in match_released(tx, actor, &info, m.bewegung_id, &chart, &clearing, betrag, datum).await? {
            out.buchungen.push(s.buchungsnr.clone());
            out.ausgleich.push(s);
        }
    }
    Ok(out)
}

/// The movement has its receipt booking.
async fn receipt_booked(tx: &mut Tx, bewegung_id: i64) -> Result<bool> {
    Ok(tx
        .query_one(
            &format!("SELECT ID FROM {} WHERE Bewegung_ID = ? AND Buchungsfall = '{CASE}' AND Eingangsbeleg_ID IS NULL AND Storno_Von_ID IS NULL", journal::TABLE),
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

/// Released documents of the line: those of its purchase order, else those of
/// its supplier that name its order number (`Lieferant_Auftrag`), oldest first.
async fn released_docs_for(tx: &mut Tx, info: &LineInfo) -> Result<Vec<i64>> {
    if let Some(b) = info.bid {
        return released_docs(tx, b).await;
    }
    let (Some(adr), Some(a)) = (info.adr, info.auftrag.as_deref().map(norm_order)) else { return Ok(vec![]) };
    if !incoming::has_order_ref(&tx.schema) {
        return Ok(vec![]);
    }
    let rows = tx
        .query(
            &format!(
                "SELECT ID AS id, Lieferant_Auftrag AS auftrag FROM {} WHERE Adr_ID = ? AND Status = '{}' AND Lieferant_Auftrag IS NOT NULL ORDER BY ID",
                incoming::TABLE,
                incoming::RELEASED
            ),
            &[Value::Int(adr)],
        )
        .await?;
    Ok(rows.iter().filter(|r| norm_order(&text(r, "auftrag")) == a).filter_map(|r| r.int("id")).collect())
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
/// `clearing`) against what released documents of the line (its purchase
/// order, else its supplier and order number) booked as expense.
#[allow(clippy::too_many_arguments)]
async fn match_released(tx: &mut Tx, actor: &Actor, info: &LineInfo, bewegung_id: i64, chart: &str, clearing: &str, amount: Decimal, datum: NaiveDate) -> Result<Vec<Settled>> {
    let mut left = amount;
    let mut done = Vec::new();
    for doc_id in released_docs_for(tx, info).await? {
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
            text: format!("WE/RE-Ausgleich {} {}", d.belegnr, info.belegnr),
            eingangsbeleg_id: Some(doc_id),
            projekt_id: None,
            bewegung_id: Some(bewegung_id),
        };
        let nr = journal::post(tx, actor, &p).await?;
        done.push(Settled { eingangsbeleg_id: doc_id, belegnr: d.belegnr.clone(), buchungsnr: nr, betrag: m2(take) });
        left -= take;
    }
    // a final invoice came first: what the receipt has beyond the invoice is
    // cleared against its expense account too (nothing more will be invoiced)
    if left > Decimal::ZERO {
        if let Some((d, expense)) = last_final(tx, info, chart).await? {
            let p = Post {
                belegdatum: datum,
                soll: clearing.to_string(),
                haben: expense,
                kontenrahmen: chart.to_string(),
                betrag: left,
                buchungsfall: ADJUST.into(),
                belegart: journal::KIND_INVOICE,
                belegnr: d.belegnr.clone(),
                rechnung_id: None,
                adr_id: d.adr_id,
                bankkonto_id: None,
                gegen_bankkonto_id: None,
                storno_von_id: None,
                text: format!("WE/RE-Ausgleich Schlussrechnung {} {}", d.belegnr, info.belegnr),
                eingangsbeleg_id: Some(d.id),
                projekt_id: None,
                bewegung_id: Some(bewegung_id),
            };
            let nr = journal::post(tx, actor, &p).await?;
            done.push(Settled { eingangsbeleg_id: d.id, belegnr: d.belegnr.clone(), buchungsnr: nr, betrag: m2(left) });
        }
    }
    Ok(done)
}

/// The newest released final invoice (`Schlussrechnung`) of the line (its
/// purchase order, else supplier and order number) in `chart` with its
/// expense account.
async fn last_final(tx: &mut Tx, info: &LineInfo, chart: &str) -> Result<Option<(IncomingDoc, String)>> {
    for doc_id in released_docs_for(tx, info).await?.into_iter().rev() {
        let Some(d) = incoming::doc_tx(tx, doc_id).await?.filter(|d| d.schlussrechnung && !d.gutschrift) else { continue };
        let Some(case) = d.buchungsfall.clone() else { continue };
        let rows = doc_rows(tx, doc_id).await?;
        let l = live(&rows);
        let head = l.iter().find(|b| b.belegart == journal::KIND_INVOICE && (b.buchungsfall == case || b.buchungsfall == ADJUST) && b.kontenrahmen == chart);
        let expense = match head {
            Some(b) if b.buchungsfall == case => b.soll_konto.clone(),
            Some(b) => b.haben_konto.clone(),
            // all of it cleared receipts: the account of its booking case
            None => {
                let acc = Accounts::on(tx, super::today()).await?;
                match acc.get(&case) {
                    Ok(k) if acc.chart == chart => k,
                    _ => continue,
                }
            }
        };
        return Ok(Some((d, expense)));
    }
    Ok(None)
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
        let Some(receipt) = rows.iter().find(|b| b.buchungsfall == CASE && b.eingangsbeleg_id.is_none() && b.storno_von_id.is_none()).cloned() else { continue };
        let we = receipt.haben_konto.clone();
        let mut offen = Decimal::ZERO;
        let mut betrag = Decimal::ZERO;
        for b in rows.iter().filter(|b| b.kontenrahmen == receipt.kontenrahmen) {
            if b.haben_konto == we {
                offen += b.betrag;
            } else if b.soll_konto == we {
                offen -= b.betrag;
            }
            if b.eingangsbeleg_id.is_none() && (b.buchungsfall == CASE || b.buchungsfall == RETURN) {
                betrag += if b.haben_konto == we { b.betrag } else { -b.betrag };
            }
        }
        out.push(OpenMove { bewegung_id: m, receipt, betrag, offen });
    }
    out
}

fn oldest_first(v: &mut [OpenMove]) {
    v.sort_by(|a, b| (a.receipt.belegdatum, a.receipt.id).cmp(&(b.receipt.belegdatum, b.receipt.id)));
}

/// Movements of purchase order `bid` with an open amount (≠ 0; oldest receipt first).
async fn open_of_order(tx: &mut Tx, bid: i64) -> Result<Vec<OpenMove>> {
    let sql = format!(
        "{} WHERE Bewegung_ID IN (SELECT m.ID FROM bauteilbewegung m WHERE m.Bestellen_ID IN (SELECT p.Bestellen_ID FROM {} p WHERE p.Bestellung_ID = ?)) ORDER BY ID",
        journal::select_for(tx.backend, &tx.schema),
        po::POS
    );
    let rows: Vec<Booking> = tx.query(&sql, &[Value::Int(bid)]).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
    let mut v: Vec<OpenMove> = open_moves(rows).into_iter().filter(|m| !m.offen.is_zero()).collect();
    oldest_first(&mut v);
    Ok(v)
}

/// Movements of supplier `adr` (the address of their receipt booking) with an
/// open amount (≠ 0; oldest receipt first).
async fn open_of_supplier(tx: &mut Tx, adr: i64) -> Result<Vec<OpenMove>> {
    let sql = format!(
        "{} WHERE Bewegung_ID IN (SELECT r.Bewegung_ID FROM {} r WHERE r.Adr_ID = ? AND r.Buchungsfall = '{CASE}' AND r.Bewegung_ID IS NOT NULL \
         AND r.Eingangsbeleg_ID IS NULL AND r.Storno_Von_ID IS NULL) ORDER BY ID",
        journal::select_for(tx.backend, &tx.schema),
        journal::TABLE
    );
    let rows: Vec<Booking> = tx.query(&sql, &[Value::Int(adr)]).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
    let mut v: Vec<OpenMove> = open_moves(rows).into_iter().filter(|m| !m.offen.is_zero()).collect();
    oldest_first(&mut v);
    Ok(v)
}

/// Order line of movement `m`: (line, the supplier's order number, designation, pieces).
async fn line_of_move(tx: &mut Tx, m: i64) -> Result<(Option<i64>, Option<String>, Option<String>, Option<f64>)> {
    let r = tx
        .query_one(
            "SELECT m.Bestellen_ID AS bestellen_id, m.PMMenge AS pm, o.Auftrag AS auftrag, o.Bezeichnung AS bez FROM bauteilbewegung m \
             LEFT JOIN bestellen o ON o.ID = m.Bestellen_ID WHERE m.ID = ?",
            &[Value::Int(m)],
        )
        .await?;
    let t = |r: &Row, k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(match r {
        Some(r) => (r.int("bestellen_id"), t(&r, "auftrag"), t(&r, "bez"), r.float("pm")),
        None => (None, None, None, None),
    })
}

/// A receipt of the supplier the release dialog offers.
#[derive(Debug, Clone, Serialize)]
pub struct Offered {
    pub bewegung_id: i64,
    pub datum: Option<NaiveDate>,
    pub belegnr: Option<String>,
    pub auftrag: Option<String>,
    pub bezeichnung: Option<String>,
    pub stueck: Option<f64>,
    /// open amount (credit note: the amount the supplier owes back)
    pub offen: Decimal,
    /// cleared by this release
    pub gewaehlt: bool,
}

/// One cleared receipt of a release.
#[derive(Debug, Clone, Serialize)]
pub struct Cleared {
    pub bewegung_id: i64,
    pub buchungsnr: String,
    pub datum: Option<NaiveDate>,
    /// open before (credit note: owed back)
    pub offen: Decimal,
    /// cleared by the release (against payables / money)
    pub verrechnet: Decimal,
    /// cleared against the expense account (final invoice)
    pub ausgeglichen: Decimal,
    /// WE/RE account (credit of the receipt booking)
    pub konto: String,
}

/// How a release found its receipts.
pub const RULE_SELECTION: &str = "auswahl";
pub const RULE_ORDER: &str = "bestellung";
pub const RULE_NUMBER: &str = "auftrag";
pub const RULE_NONE: &str = "keine";

/// What the release of a document books on WE/RE.
#[derive(Debug, Clone, Serialize)]
pub struct ReleaseClearing {
    /// auswahl (receipts chosen), bestellung (purchase order BE…), auftrag
    /// (the supplier's order number), keine (nothing assigned)
    pub regel: &'static str,
    pub bestellung_id: Option<i64>,
    pub bestellnr: Option<String>,
    pub auftrag: Option<String>,
    /// a credit note: clears receipts taken back after the invoice (WE/RE in debit)
    pub gutschrift: bool,
    pub schlussrechnung: bool,
    /// open on the receipts found before the release (in the chart of the release)
    pub offen_vorher: Decimal,
    /// cleared against payables (or money / private deposits)
    pub verrechnet: Decimal,
    /// booked to the document's booking case (shipping, price difference, not received)
    pub aufwand: Decimal,
    /// final invoice: the rest of the receipts cleared against the booking case
    pub ausgleich: Decimal,
    pub offen_nachher: Decimal,
    pub positionen: Vec<Cleared>,
    /// every open receipt of the supplier (for the choice in the release dialog)
    pub kandidaten: Vec<Offered>,
    pub hinweise: Vec<String>,
}

/// The clearing of a release (no write): document `d`, gross `brutto` in chart
/// `chart`; `selection`: the movements the user chose (else by purchase order,
/// else by the supplier's order number).
pub(crate) async fn plan_release(tx: &mut Tx, d: &IncomingDoc, chart: &str, brutto: Decimal, final_invoice: bool, selection: Option<&[i64]>) -> Result<Option<ReleaseClearing>> {
    if !available(&tx.schema) {
        return Ok(None);
    }
    let Some(adr) = d.adr_id else { return Ok(None) };
    let credit = d.gutschrift;
    // an invoice clears what is open (credit), a credit note what was taken back after the invoice (debit)
    let due = |o: Decimal| if credit { -o } else { o };
    let mut hinweise = Vec::new();
    let supplier: Vec<OpenMove> = open_of_supplier(tx, adr).await?.into_iter().filter(|m| due(m.offen) > Decimal::ZERO).collect();
    let other: Decimal = supplier.iter().filter(|m| m.receipt.kontenrahmen != chart).map(|m| due(m.offen)).sum();
    if other > Decimal::ZERO {
        hinweise.push(format!("{} WE/RE offen in einem anderen Kontenrahmen – nicht verrechnet", journal::money(other)));
    }
    let supplier: Vec<OpenMove> = supplier.into_iter().filter(|m| m.receipt.kontenrahmen == chart).collect();
    let mut kandidaten = Vec::new();
    for m in &supplier {
        let (_, auftrag, bez, stueck) = line_of_move(tx, m.bewegung_id).await?;
        kandidaten.push(Offered {
            bewegung_id: m.bewegung_id,
            datum: m.receipt.belegdatum,
            belegnr: m.receipt.belegnr.clone(),
            auftrag,
            bezeichnung: bez,
            stueck,
            offen: m2(due(m.offen)),
            gewaehlt: false,
        });
    }
    let nr = match d.bestellung_id {
        Some(b) => tx.query_one(&format!("SELECT Nummer FROM {} WHERE ID = ?", po::TABLE), &[Value::Int(b)]).await?.map(|r| text(&r, "nummer")),
        None => None,
    };
    let auftrag = d.lieferant_auftrag.as_deref().map(norm_order).filter(|a| !a.is_empty());
    let selection = selection.filter(|s| !s.is_empty());
    let (regel, moves): (&'static str, Vec<OpenMove>) = if let Some(sel) = selection {
        for id in sel {
            if !supplier.iter().any(|m| m.bewegung_id == *id) {
                return Err(invalid(format!("Lagerbewegung {id}: kein offener Wareneingang dieses Lieferanten im Kontenrahmen {chart}")));
            }
        }
        (RULE_SELECTION, supplier.iter().filter(|m| sel.contains(&m.bewegung_id)).cloned().collect())
    } else if let Some(b) = d.bestellung_id {
        let v = open_of_order(tx, b).await?.into_iter().filter(|m| due(m.offen) > Decimal::ZERO && m.receipt.kontenrahmen == chart).collect();
        (RULE_ORDER, v)
    } else if let Some(a) = &auftrag {
        let ids: Vec<i64> = kandidaten.iter().filter(|k| k.auftrag.as_deref().map(norm_order).as_ref() == Some(a)).map(|k| k.bewegung_id).collect();
        (RULE_NUMBER, supplier.iter().filter(|m| ids.contains(&m.bewegung_id)).cloned().collect())
    } else {
        (RULE_NONE, Vec::new())
    };
    if regel == RULE_NONE && kandidaten.is_empty() {
        return Ok(None);
    }
    let offen_vorher: Decimal = moves.iter().map(|m| due(m.offen)).sum();
    let mut left = brutto;
    let mut positionen = Vec::new();
    for m in &moves {
        let open = due(m.offen);
        let take = left.min(open).max(Decimal::ZERO);
        left -= take;
        let rest = open - take;
        let ausgeglichen = if final_invoice && !credit { rest } else { Decimal::ZERO };
        if take.is_zero() && ausgeglichen.is_zero() {
            continue;
        }
        positionen.push(Cleared {
            bewegung_id: m.bewegung_id,
            buchungsnr: m.receipt.buchungsnr.clone(),
            datum: m.receipt.belegdatum,
            offen: m2(open),
            verrechnet: m2(take),
            ausgeglichen: m2(ausgeglichen),
            konto: m.receipt.haben_konto.clone(),
        });
    }
    for k in &mut kandidaten {
        k.gewaehlt = positionen.iter().any(|p| p.bewegung_id == k.bewegung_id);
    }
    let verrechnet: Decimal = positionen.iter().map(|p| p.verrechnet).sum();
    let ausgleich: Decimal = positionen.iter().map(|p| p.ausgeglichen).sum();
    let offen_nachher = offen_vorher - verrechnet - ausgleich;
    let what = match regel {
        RULE_ORDER => format!("zur Bestellung {}", nr.clone().unwrap_or_default()),
        RULE_NUMBER => format!("zum Auftrag {}", d.lieferant_auftrag.clone().unwrap_or_default()),
        _ => "der gewählten Wareneingänge".to_string(),
    };
    let rest_open: Decimal = kandidaten.iter().filter(|k| !k.gewaehlt).map(|k| k.offen).sum();
    if regel != RULE_NONE && offen_vorher.is_zero() {
        hinweise.push(format!("{} ist kein Wareneingang offen: der Beleg bucht den Aufwand wie bisher", capitalize(&what)));
    }
    if (regel == RULE_NONE || offen_vorher.is_zero()) && rest_open > Decimal::ZERO {
        let n = kandidaten.iter().filter(|k| !k.gewaehlt).count();
        hinweise.push(match credit {
            false => format!(
                "Dieser Lieferant hat {n} offene Wareneingänge ohne Rechnung ({}) – keiner ist diesem Beleg zugeordnet. Auftragsnummer des Lieferanten eintragen oder Wareneingänge auswählen; sonst bucht der Beleg den Aufwand wie bisher",
                journal::money(rest_open)
            ),
            true => format!(
                "Dieser Lieferant hat {n} nach der Rechnung zurückgenommene Wareneingänge ({}) – auswählen, wenn die Gutschrift sie ausgleicht",
                journal::money(rest_open)
            ),
        });
    } else if offen_nachher > Decimal::ZERO && !credit {
        hinweise.push(format!(
            "Nach der Freigabe bleiben {} WE/RE {what} offen (Teilrechnung?) – ist es die letzte Rechnung, „Schlussrechnung“ wählen",
            journal::money(offen_nachher)
        ));
    }
    if ausgleich > Decimal::ZERO {
        hinweise.push(format!("Schlussrechnung: {} WE/RE werden gegen den Aufwand ausgeglichen (Wareneingang zu hoch bewertet)", journal::money(ausgleich)));
    }
    if credit && verrechnet > Decimal::ZERO {
        hinweise.push(format!("Die Gutschrift gleicht {} zurückgenommene Ware auf WE/RE aus", journal::money(verrechnet)));
    }
    Ok(Some(ReleaseClearing {
        regel,
        bestellung_id: d.bestellung_id,
        bestellnr: nr,
        auftrag: d.lieferant_auftrag.clone(),
        gutschrift: credit,
        schlussrechnung: final_invoice && !credit,
        offen_vorher: m2(offen_vorher),
        verrechnet: m2(verrechnet),
        aufwand: m2(brutto - verrechnet),
        ausgleich: m2(ausgleich),
        offen_nachher: m2(offen_nachher),
        positionen,
        kandidaten,
        hinweise,
    }))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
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
    /// the supplier's order number (`bestellen.Auftrag`)
    pub auftrag: Option<String>,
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
        let (_, auftrag, bezeichnung, _) = line_of_move(&mut tx, m.bewegung_id).await?;
        out.positionen.push(OpenReceipt {
            bewegung_id: m.bewegung_id,
            bestellen_id,
            bestellung_id,
            bestellnr,
            auftrag,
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
    /// book only these receipts (stock movements) …
    #[serde(default, deserialize_with = "super::incoming::id_list")]
    pub bewegungen: Option<Vec<i64>>,
    /// … or the receipts of these order lines (`bestellen.ID`); one of both is
    /// needed to book (dry_run false)
    #[serde(default, deserialize_with = "super::incoming::id_list")]
    pub bestellen: Option<Vec<i64>>,
}

fn yes() -> bool {
    true
}

/// A receipt the backfill books (or would book).
#[derive(Debug, Clone, Serialize)]
pub struct Candidate {
    pub bewegung_id: i64,
    pub bestellen_id: i64,
    /// purchase order (BE…), else the supplier's order number
    pub bestellnr: String,
    pub datum: NaiveDate,
    /// pieces (less what was taken back)
    pub stueck: f64,
    /// None: no value (the reason is in `grund`)
    pub betrag: Option<Decimal>,
    pub lieferant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grund: Option<String>,
    /// to check first: released documents of the supplier from the receipt
    /// day on may hold this expense already (booking it again doubles it)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pruefen: Option<String>,
    /// chosen for booking (`bewegungen` / `bestellen`)
    pub gewaehlt: bool,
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

/// Pieces of receipt movement `m` taken back so far (v43).
async fn taken_back(tx: &mut Tx, m: i64) -> Result<f64> {
    if !tx.schema.has_table(RETURNS) {
        return Ok(0.0);
    }
    let r = tx.query_one(&format!("SELECT {} FROM {RETURNS} WHERE Bewegung_ID = ?", decimal::select(tx.backend, "COALESCE(SUM(Stueck), 0)", "n")), &[Value::Int(m)]).await?;
    Ok(r.and_then(|r| decimal::get(&r, "n").ok().flatten()).and_then(f64_of).unwrap_or(0.0))
}

/// Receipts since `seit` without a WE/RE booking whose order (purchase order,
/// else supplier and order number) has no released incoming document. The
/// value is the order line's price (as at a receipt), not the movement's
/// `EPreis` (EleLa writes its own value there). Unless `dry_run`, books the
/// chosen receipts (`bewegungen` / `bestellen`; dated the receipt, shifted out
/// of locked months) – never all of them at once: a released document of the
/// supplier without order reference may hold the expense already (`pruefen`).
pub async fn backfill(db: &Db, actor: &Actor, input: &BackfillInput) -> Result<BackfillReport> {
    if !available(&*db.schema().await) {
        return Err(invalid("Wareneingang ohne Rechnung braucht die ElagER-Erweiterung v43 (ElagER einmal mit beschreibbarer Datenbank starten)"));
    }
    if input.seit > super::today() {
        return Err(invalid("„seit“ liegt in der Zukunft"));
    }
    let moves = input.bewegungen.clone().unwrap_or_default();
    let lines = input.bestellen.clone().unwrap_or_default();
    if !input.dry_run && moves.is_empty() && lines.is_empty() {
        return Err(invalid("Nachbuchen nur für ausgewählte Wareneingänge: „bewegungen“ (Lagerbewegungen) oder „bestellen“ (Bestellpositionen) angeben – erst die Probe (dry_run) ansehen"));
    }
    let chosen = |m: i64, l: i64| moves.contains(&m) || lines.contains(&l);
    let run = || async {
        let mut tx = if input.dry_run { db.begin_read().await? } else { db.begin(&actor.user).await? };
        let rows = tx
            .query(
                &format!(
                    "SELECT m.ID AS id, m.Bestellen_ID AS bestellen_id, m.PMMenge AS pm, m.Datum AS datum FROM bauteilbewegung m \
                     WHERE m.Bestellen_ID IS NOT NULL AND m.PMMenge > 0 AND m.Datum >= ? \
                     AND NOT EXISTS (SELECT 1 FROM {} j WHERE j.Bewegung_ID = m.ID) ORDER BY m.Datum, m.ID",
                    journal::TABLE
                ),
                &[Value::Date(input.seit)],
            )
            .await?;
        let mut report = BackfillReport { dry_run: input.dry_run, seit: input.seit, kandidaten: vec![], summe: m2(Decimal::ZERO), buchungen: vec![], hinweise: vec![] };
        for r in rows {
            let (Some(mid), Some(line)) = (r.int("id"), r.int("bestellen_id")) else { continue };
            let Some(datum) = date(&r, "datum") else { continue };
            let Some(line_row) = tx.query_one("SELECT * FROM bestellen WHERE ID = ?", &[Value::Int(line)]).await? else { continue };
            let info = line_info(&mut tx, &line_row).await?;
            if !released_docs_for(&mut tx, &info).await?.is_empty() {
                continue;
            }
            let stueck = r.float("pm").unwrap_or_default() - taken_back(&mut tx, mid).await?;
            if stueck <= 1e-9 {
                continue;
            }
            let unit = unit_price(&mut tx, &line_row, &info).await?;
            let company = sales_company::valid_on_tx(&mut tx, datum, false).await?;
            let mut c = Candidate {
                bewegung_id: mid,
                bestellen_id: line,
                bestellnr: info.belegnr.clone(),
                datum,
                stueck,
                betrag: None,
                lieferant: Some(info.lieferant.clone()).filter(|s| !s.is_empty()),
                grund: None,
                pruefen: None,
                gewaehlt: chosen(mid, line),
            };
            match (info.adr, unit, company) {
                (None, _, _) => c.grund = Some("ohne Lieferant".into()),
                (_, None, _) => c.grund = Some("ohne Preis".into()),
                (_, _, None) => c.grund = Some(format!("keine Firmendaten am {}", super::einvoice::de_date(datum))),
                (Some(_), Some(u), Some(co)) => match value_of(&mut tx, stueck, u, co.kleinunternehmer, datum).await? {
                    Ok(v) => c.betrag = Some(v),
                    Err(why) => c.grund = Some(why),
                },
            }
            // released documents of the supplier from the receipt day on (not
            // credit notes) may hold this expense already without naming the order
            if let (Some(adr), true) = (info.adr, c.betrag.is_some()) {
                let later = tx
                    .query(
                        &format!(
                            "SELECT Belegnr AS nr FROM {} WHERE Adr_ID = ? AND Status = '{}' AND (Belegtyp IS NULL OR Belegtyp <> '{}') AND Belegdatum >= ? ORDER BY ID",
                            incoming::TABLE,
                            incoming::RELEASED,
                            incoming::CREDIT_NOTE
                        ),
                        &[Value::Int(adr), Value::Date(datum)],
                    )
                    .await?;
                if !later.is_empty() {
                    let nrs: Vec<String> = later.iter().map(|r| text(r, "nr")).collect();
                    c.pruefen = Some(format!(
                        "freigegebene Belege des Lieferanten ab dem Eingangstag ({}) – prüfen, ob die Ware dort schon als Aufwand gebucht ist; dann nicht nachbuchen",
                        nrs.join(", ")
                    ));
                }
            }
            if let Some(v) = c.betrag {
                report.summe += v;
            }
            if !input.dry_run && c.gewaehlt && c.betrag.is_some() {
                let o = on_receipt(&mut tx, actor, &line_row, &[Movement { bewegung_id: mid, stueck }], datum).await?;
                report.buchungen.extend(o.buchungen);
                report.hinweise.extend(o.warnungen);
            }
            report.kandidaten.push(c);
        }
        for id in &moves {
            if !report.kandidaten.iter().any(|c| c.bewegung_id == *id) {
                report.hinweise.push(format!("Lagerbewegung {id}: kein Wareneingang ohne WE/RE-Buchung seit {} – nicht gebucht", super::einvoice::de_date(input.seit)));
            }
        }
        if report.kandidaten.iter().any(|c| c.pruefen.is_some()) {
            report.hinweise.push("Mit „prüfen“ markierte Eingänge: erst die genannten Belege ansehen – ist die Ware dort schon Aufwand, verdoppelt das Nachbuchen ihn".into());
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

// ---------------------------------------------------------------------------
// Settling open WE/RE by hand (WE/RE ausgleichen)
// ---------------------------------------------------------------------------

/// Input of [`settle`].
#[derive(Debug, Default, Clone, Deserialize)]
pub struct SettleInput {
    /// the receipts (stock movements) to settle …
    #[serde(default, deserialize_with = "super::incoming::id_list")]
    pub bewegungen: Option<Vec<i64>>,
    /// … and/or every open receipt of this purchase order (`elager_bestellung.ID`)
    pub bestellung_id: Option<i64>,
    /// why (no invoice will come, price agreed lower, goods kept without credit note …)
    pub grund: Option<String>,
    /// booking day (default today; shifted out of locked months)
    pub datum: Option<NaiveDate>,
}

/// One settled receipt.
#[derive(Debug, Clone, Serialize)]
pub struct SettledMove {
    pub bewegung_id: i64,
    pub buchungsnr: String,
    /// open before (negative: WE/RE in debit, goods taken back after the invoice)
    pub offen: Decimal,
    pub soll: String,
    pub haben: String,
}

/// Result of [`settle`].
#[derive(Debug, Clone, Serialize)]
pub struct SettleReport {
    pub positionen: Vec<SettledMove>,
    pub summe: Decimal,
    pub hinweise: Vec<String>,
}

/// Clears what is open on chosen receipts against their goods account (case
/// `we_re_ausgleich`, with the movement, no incoming document): open in
/// credit WE/RE an Wareneingang (no invoice comes, it was lower), in debit
/// Wareneingang an WE/RE (taken back after the invoice, no credit note).
pub async fn settle(db: &Db, actor: &Actor, input: &SettleInput) -> Result<SettleReport> {
    if !available(&*db.schema().await) {
        return Err(invalid("Wareneingang ohne Rechnung braucht die ElagER-Erweiterung v43 (ElagER einmal mit beschreibbarer Datenbank starten)"));
    }
    let chosen = input.bewegungen.clone().unwrap_or_default();
    if chosen.is_empty() && input.bestellung_id.is_none() {
        return Err(invalid("Wareneingänge (bewegungen) oder eine Bestellung (bestellung_id) angeben"));
    }
    let grund = input.grund.as_deref().map(str::trim).filter(|g| !g.is_empty()).ok_or_else(|| invalid("Grund angeben (z. B. „keine Rechnung mehr zu erwarten“)"))?;
    let datum = input.datum.unwrap_or_else(super::today);
    let report = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let mut ids = chosen.clone();
        if let Some(b) = input.bestellung_id {
            lock_order(&mut tx, b).await?;
            let of = open_of_order(&mut tx, b).await?;
            if of.is_empty() && chosen.is_empty() {
                return Err(conflict(format!("Bestellung #{b}: kein Wareneingang offen")));
            }
            ids.extend(of.into_iter().map(|m| m.bewegung_id));
        }
        ids.sort_unstable();
        ids.dedup();
        // the suppliers first (ascending), then read what is open under the lock
        let mut sup = Vec::new();
        for id in &ids {
            let m = open_move(&mut tx, *id).await?.filter(|m| !m.offen.is_zero()).ok_or_else(|| invalid(format!("Lagerbewegung {id}: kein offener Wareneingang (WE/RE)")))?;
            sup.extend(m.receipt.adr_id);
        }
        sup.sort_unstable();
        sup.dedup();
        for a in sup {
            lock_supplier(&mut tx, a).await?;
        }
        let mut out = SettleReport { positionen: vec![], summe: m2(Decimal::ZERO), hinweise: vec![] };
        for id in &ids {
            let Some(m) = open_move(&mut tx, *id).await?.filter(|m| !m.offen.is_zero()) else { continue };
            let r = &m.receipt;
            let (soll, haben) = match m.offen > Decimal::ZERO {
                true => (r.haben_konto.clone(), r.soll_konto.clone()),
                false => (r.soll_konto.clone(), r.haben_konto.clone()),
            };
            let belegnr = r.belegnr.clone().unwrap_or_default();
            let p = Post {
                belegdatum: datum,
                soll: soll.clone(),
                haben: haben.clone(),
                kontenrahmen: r.kontenrahmen.clone(),
                betrag: m.offen.abs(),
                buchungsfall: ADJUST.into(),
                belegart: journal::KIND_INVOICE,
                belegnr: belegnr.clone(),
                rechnung_id: None,
                adr_id: r.adr_id,
                bankkonto_id: None,
                gegen_bankkonto_id: None,
                storno_von_id: None,
                text: format!("WE/RE ausgeglichen {belegnr}: {grund}"),
                eingangsbeleg_id: None,
                projekt_id: None,
                bewegung_id: Some(*id),
            };
            let nr = journal::post(&mut tx, actor, &p).await?;
            out.summe += m.offen;
            out.positionen.push(SettledMove { bewegung_id: *id, buchungsnr: nr, offen: m2(m.offen), soll, haben });
        }
        out.summe = m2(out.summe);
        tx.commit().await?;
        Ok(out)
    })
    .await?;
    tracing::info!("WE/RE ausgeglichen: {} Wareneingänge, {} ({})", report.positionen.len(), report.summe, actor.user);
    Ok(report)
}

/// The open amount of movement `m` from all its bookings (None: no receipt booking).
async fn open_move(tx: &mut Tx, m: i64) -> Result<Option<OpenMove>> {
    let sql = format!("{} WHERE Bewegung_ID = ? ORDER BY ID", journal::select_for(tx.backend, &tx.schema));
    let rows: Vec<Booking> = tx.query(&sql, &[Value::Int(m)]).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
    Ok(open_moves(rows).into_iter().next())
}

// ---------------------------------------------------------------------------
// Taking back a goods receipt (Wareneingang zurücknehmen)
// ---------------------------------------------------------------------------

/// Booking case of the reversal of (part of) a receipt booking: WE/RE an
/// Wareneingang. Not a mapping key.
pub const RETURN: &str = "we_re_ruecknahme";

/// Input of [`reverse_receipt`].
#[derive(Debug, Default, Clone, Deserialize)]
pub struct ReverseInput {
    /// pieces to take back; default what is left of the receipt
    pub stueck: Option<f64>,
    pub grund: Option<String>,
}

/// Result of [`reverse_receipt`].
#[derive(Debug, Clone, Serialize)]
pub struct Reversed {
    /// the receipt movement and the withdrawal that reverses it
    pub bewegung_id: i64,
    pub rueck_bewegung_id: i64,
    pub bestellen_id: i64,
    pub stueck: f64,
    /// pieces of the receipt still not taken back
    pub rest: f64,
    /// the order line afterwards: packs received, status
    pub geliefert_vpe: f64,
    pub status: i64,
    pub buchungen: Vec<String>,
    /// reversed WE/RE (gross for a small business)
    pub betrag: Option<Decimal>,
    /// already invoiced: WE/RE now in debit by this amount (credit note expected)
    pub differenz: Option<Decimal>,
    pub warnungen: Vec<String>,
}

/// Takes back `stueck` pieces (default the rest) of receipt movement
/// `bewegung_id` of an order line: withdrawal from the same place (refused
/// when it holds less), the order line's received quantity and status, and
/// the reversal of its WE/RE booking (see the module docs and
/// `docs/BUCHHALTUNG.md`) – all in one transaction.
pub async fn reverse_receipt(db: &Db, actor: &Actor, bewegung_id: i64, input: &ReverseInput) -> Result<Reversed> {
    if !db.schema().await.has_table(RETURNS) {
        return Err(conflict("Wareneingang zurücknehmen braucht die ElagER-Erweiterung v43 (ElagER einmal mit beschreibbarer Datenbank starten)"));
    }
    super::stock::retrying(|| reverse_once(db, actor, bewegung_id, input)).await
}

async fn reverse_once(db: &Db, actor: &Actor, mid: i64, input: &ReverseInput) -> Result<Reversed> {
    let mut tx = db.begin_stock(&actor.user).await?;
    let mv = tx
        .query_one("SELECT Bestellen_ID AS bestellen_id, PMMenge AS pm, BauteilKiste_ID AS place, BauteilVariante_ID AS var FROM bauteilbewegung WHERE ID = ?", &[Value::Int(mid)])
        .await?
        .ok_or_else(|| not_found(format!("Lagerbewegung #{mid} nicht gefunden")))?;
    let pm = mv.float("pm").unwrap_or_default();
    let (Some(line_id), true) = (mv.int("bestellen_id"), pm > 0.0) else {
        return Err(invalid(format!("Lagerbewegung #{mid} ist keine Einlagerung einer Bestellung")));
    };
    // lock order as in orders::receive: purchase order → order line → variant → its places → supplier
    lock_order_of_line(&mut tx, line_id).await?;
    let o = crud::lock_row(&mut tx, "bestellen", line_id).await?.ok_or_else(|| not_found(format!("Bestellposition #{line_id} nicht gefunden")))?;
    if let Some(vid) = mv.int("var").or(o.int("bauteilvariante_id")) {
        crud::lock_row(&mut tx, "bauteilvariante", vid).await?;
        crud::lock_where(&mut tx, "bauteilkiste", "BauteilVariante_ID = ?", &[Value::Int(vid)]).await?;
    }
    let rest = pm - taken_back(&mut tx, mid).await?;
    if rest <= 1e-9 {
        return Err(conflict(format!("Wareneingang #{mid} ist schon vollständig zurückgenommen")));
    }
    let q = input.stueck.unwrap_or(rest);
    if !q.is_finite() || q <= 0.0 {
        return Err(invalid("Stück: eine Menge größer als 0 angeben"));
    }
    if q > rest + 1e-9 {
        return Err(invalid(format!("Von Wareneingang #{mid} sind nur noch {rest} Stück zurücknehmbar")));
    }
    let q = q.min(rest);
    let last = (rest - q).abs() <= 1e-9;
    let place = mv.int("place").ok_or_else(|| conflict(format!("Wareneingang #{mid} hat keinen Lagerplatz")))?;
    let grund = input.grund.as_deref().map(str::trim).filter(|g| !g.is_empty()).map(str::to_string);
    let b = super::stock::Booking {
        bauteilkiste_id: Some(place),
        delta: -q,
        reason: Some(format!("Rücknahme Wareneingang #{mid}{}", grund.as_deref().map(|g| format!(": {g}")).unwrap_or_default())),
        bestellen_id: Some(line_id),
        projekt_id: o.int("projekt_id").filter(|p| *p > 0),
        ..Default::default()
    };
    let bk = super::stock::book_in_tx(&mut tx, actor, &b).await?;
    tx.execute_owned(
        &format!(
            "INSERT INTO {RETURNS} (Bewegung_ID, Rueck_Bewegung_ID, Bestellen_ID, Stueck, Grund, Erfasst_Am, Erfasst_Von) VALUES (?, ?, ?, {}, ?, ?, ?)",
            decimal::param(Scale::Qty)
        ),
        vec![
            Value::Int(mid),
            Value::Int(bk.bewegung_id),
            Value::Int(line_id),
            decimal::value(dec_of(q)),
            grund.clone().map(|g| Value::Text(g.chars().take(200).collect())).unwrap_or(Value::Null),
            Value::DateTime(crate::db::value::now()),
            Value::Text(actor.user.chars().take(100).collect()),
        ],
    )
    .await?;
    // the order line: received packs and status
    let pre = if o.int("uselief12") == Some(2) { "lief2_" } else { "lief1_" };
    let vpe = o.float(&format!("{pre}mengevpe")).or(o.float("lief_mengevpe")).filter(|v| *v > 0.0).unwrap_or(1.0);
    let bestellt = o.float("menge").unwrap_or(0.0);
    let summe = (o.float("lager_mengevpesum").unwrap_or(0.0) - q / vpe).max(0.0);
    let status = if summe <= 1e-9 {
        BEST_BESTELLT
    } else if summe + 1e-9 >= bestellt {
        BEST_EINGELAGERT
    } else {
        BEST_TEILLIEFERUNG
    };
    crud::update(&mut tx, "bestellen", line_id, &crate::data! {"lager_mengevpesum" => summe, "status" => status}).await?;
    let fibu = on_reversal(&mut tx, actor, &o, mid, q, pm, last, super::today()).await?;
    tx.commit().await?;
    tracing::info!("Wareneingang #{mid} zurückgenommen: {q} Stück ({})", actor.user);
    Ok(Reversed {
        bewegung_id: mid,
        rueck_bewegung_id: bk.bewegung_id,
        bestellen_id: line_id,
        stueck: q,
        rest: (rest - q).max(0.0),
        geliefert_vpe: summe,
        status,
        buchungen: fibu.buchungen,
        betrag: fibu.betrag,
        differenz: fibu.differenz,
        warnungen: fibu.warnungen,
    })
}

#[derive(Debug, Default)]
struct ReversalOutcome {
    buchungen: Vec<String>,
    betrag: Option<Decimal>,
    differenz: Option<Decimal>,
    warnungen: Vec<String>,
}

/// The WE/RE side of taking back `q` of `pm` pieces of movement `mid`: its
/// share of the receipt booking (the last reversal takes what is left, no
/// rounding rest) as WE/RE an Wareneingang. When an invoice already cleared
/// more than is open, the clearing account stays in debit by the difference –
/// goods invoiced but sent back – until a credit note of the supplier clears it.
#[allow(clippy::too_many_arguments)]
async fn on_reversal(tx: &mut Tx, actor: &Actor, line: &Row, mid: i64, q: f64, pm: f64, last: bool, datum: NaiveDate) -> Result<ReversalOutcome> {
    let mut out = ReversalOutcome::default();
    if !available(&tx.schema) {
        return Ok(out);
    }
    let sql = format!("{} WHERE Bewegung_ID = ? ORDER BY ID", journal::select_for(tx.backend, &tx.schema));
    let rows: Vec<Booking> = tx.query(&sql, &[Value::Int(mid)]).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
    let Some(m) = open_moves(rows.clone()).into_iter().next() else {
        out.warnungen.push("Der Wareneingang hat keine WE/RE-Buchung – nur der Bestand wurde zurückgebucht".into());
        return Ok(out);
    };
    let r = &m.receipt;
    let done: Decimal = rows.iter().filter(|b| b.buchungsfall == RETURN && b.storno_von_id.is_none()).map(|b| b.betrag).sum();
    let left = r.betrag - done;
    let share = match (last, dec_of(q), dec_of(pm)) {
        (true, _, _) => left,
        (false, Some(q), Some(pm)) if !pm.is_zero() => m2(r.betrag * q / pm),
        _ => left,
    };
    let v = share.min(left);
    if v <= Decimal::ZERO {
        return Ok(out);
    }
    let info = line_info(tx, line).await?;
    if let Some(b) = info.bid {
        lock_order(tx, b).await?;
    }
    if let Some(a) = r.adr_id {
        lock_supplier(tx, a).await?;
    }
    let p = Post {
        belegdatum: datum,
        soll: r.haben_konto.clone(),
        haben: r.soll_konto.clone(),
        kontenrahmen: r.kontenrahmen.clone(),
        betrag: v,
        buchungsfall: RETURN.into(),
        belegart: journal::KIND_INVOICE,
        belegnr: r.belegnr.clone().unwrap_or_default(),
        rechnung_id: None,
        adr_id: r.adr_id,
        bankkonto_id: None,
        gegen_bankkonto_id: None,
        storno_von_id: None,
        text: format!("Rücknahme WE {} {q} Stk", r.belegnr.clone().unwrap_or_default()),
        eingangsbeleg_id: None,
        projekt_id: None,
        bewegung_id: Some(mid),
    };
    out.buchungen.push(journal::post(tx, actor, &p).await?);
    out.betrag = Some(m2(v));
    let open = m.offen.max(Decimal::ZERO);
    if v > open {
        let diff = m2(v - open);
        out.differenz = Some(diff);
        out.warnungen.push(format!(
            "{} der zurückgenommenen Ware sind schon mit einer Lieferantenrechnung verrechnet: das WE/RE-Konto steht mit {} im Soll, bis eine Gutschrift des Lieferanten (Eingangsbeleg Gutschrift, diesen Wareneingang auswählen) sie ausgleicht (Steuerberater prüft)",
            journal::money(diff),
            journal::money(diff)
        ));
    }
    Ok(out)
}

/// Order lines of `ids` whose receipts were booked on WE/RE and have nothing
/// open there any more (all invoiced, or settled by hand): at least one
/// receipt booking, every movement of the line with open = 0. A line without
/// any WE/RE receipt booking (EleLa, before v43, no bookkeeping) is not in it.
pub(crate) async fn lines_cleared(db: &Db, ids: &[i64]) -> Result<std::collections::HashSet<i64>> {
    let mut out = std::collections::HashSet::new();
    if ids.is_empty() || !available(&*db.schema().await) {
        return Ok(out);
    }
    let select = journal::select_for(db.backend, &*db.schema().await);
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        let mut line_of: BTreeMap<i64, i64> = BTreeMap::new();
        for r in db.query(&format!("SELECT ID AS id, Bestellen_ID AS line FROM bauteilbewegung WHERE Bestellen_ID IN ({marks})"), &params).await? {
            if let (Some(m), Some(l)) = (r.int("id"), r.int("line")) {
                line_of.insert(m, l);
            }
        }
        let sql = format!("{select} WHERE Bewegung_ID IN (SELECT m.ID FROM bauteilbewegung m WHERE m.Bestellen_ID IN ({marks})) ORDER BY ID");
        let rows: Vec<Booking> = db.query(&sql, &params).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
        // per line: (has a receipt booking, something open)
        let mut state: BTreeMap<i64, (bool, bool)> = BTreeMap::new();
        for m in open_moves(rows) {
            let Some(l) = line_of.get(&m.bewegung_id) else { continue };
            let s = state.entry(*l).or_default();
            s.0 = true;
            s.1 |= !m.offen.is_zero();
        }
        out.extend(state.into_iter().filter(|(_, (any, open))| *any && !*open).map(|(l, _)| l));
    }
    Ok(out)
}

/// A receipt of an order line with what was taken back and its WE/RE.
#[derive(Debug, Clone, Serialize)]
pub struct LineReceipt {
    pub bewegung_id: i64,
    pub datum: Option<NaiveDate>,
    pub stueck: f64,
    pub zurueck: f64,
    pub rest: f64,
    pub bauteilkiste_id: Option<i64>,
    pub ort: Option<String>,
    /// WE/RE booked at receipt (less reversals) and open
    pub betrag: Option<Decimal>,
    pub offen: Option<Decimal>,
}

/// The receipts of order line `id` (oldest first).
pub async fn line_receipts(db: &Db, id: i64) -> Result<Vec<LineReceipt>> {
    let mut tx = db.begin_read().await?;
    let rows = tx
        .query(
            "SELECT m.ID AS id, m.PMMenge AS pm, m.Datum AS datum, m.BauteilKiste_ID AS place, k.Lagernr AS fach, x.Bezeichnung AS kiste FROM bauteilbewegung m \
             LEFT JOIN bauteilkiste k ON k.ID = m.BauteilKiste_ID LEFT JOIN kiste x ON x.ID = k.Kiste_ID \
             WHERE m.Bestellen_ID = ? AND m.PMMenge > 0 ORDER BY m.Datum, m.ID",
            &[Value::Int(id)],
        )
        .await?;
    let fibu = available(&tx.schema);
    let mut out = Vec::new();
    for r in rows {
        let Some(mid) = r.int("id") else { continue };
        let stueck = r.float("pm").unwrap_or_default();
        let zurueck = taken_back(&mut tx, mid).await?;
        let (mut betrag, mut offen) = (None, None);
        if fibu {
            let sql = format!("{} WHERE Bewegung_ID = ? ORDER BY ID", journal::select_for(tx.backend, &tx.schema));
            let b: Vec<Booking> = tx.query(&sql, &[Value::Int(mid)]).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
            if let Some(m) = open_moves(b).into_iter().next() {
                betrag = Some(m2(m.betrag));
                offen = Some(m2(m.offen));
            }
        }
        let ort = [r.text("kiste"), r.text("fach")].into_iter().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        out.push(LineReceipt {
            bewegung_id: mid,
            datum: date(&r, "datum"),
            stueck,
            zurueck,
            rest: (stueck - zurueck).max(0.0),
            bauteilkiste_id: r.int("place"),
            ort: Some(ort).filter(|o| !o.is_empty()),
            betrag,
            offen,
        });
    }
    Ok(out)
}

#[cfg(test)]
#[path = "we_re_tests.rs"]
pub(crate) mod tests;
