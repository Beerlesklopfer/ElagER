// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Order history of a project (tab "Bestellungen"), read only.
//!
//! - **Lines:** EleLa's order lines with `bestellen.Projekt_ID` = the project
//!   (current and archived, [`super::orders::list`]); amounts as a purchase
//!   order computes them ([`super::purchase_order::line_of`]: offer price ×
//!   packs − discount, net).
//! - **Purchase orders:** the documents `BE…` that contain one of the lines.
//! - **Boards:** the lines with a Gerber ZIP ([`super::gerberzip`]); its name
//!   gives the state (`v1.0-B`, or line and commit without a release).
//! - **Sums** per state ("ohne Revision": lines without a Gerber ZIP) and in
//!   total. Prices are stored net; gross adds the standard rate (`S`/`normal`)
//!   of `elager_ust_satz` valid on the line's status date (today without one).
//!   Without such a rate the gross amount stays empty. A line of a sent
//!   purchase order shows the Gerber ZIP as it was sent (snapshot). Counted as spent:
//!   bestellt, geliefert, eingelagert, Teillieferung; open or later lines are
//!   summed apart as planned, cancelled lines not at all.

use super::codes::{self, BEST_BESTELLT, BEST_EINGELAGERT, BEST_GELIEFERT, BEST_OFFEN, BEST_TEILLIEFERUNG};
use super::einvoice::round2;
use super::orders::{self, OrderFilter};
use super::purchase_order as po;
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// Status "später" (EleLa).
const BEST_SPAETER: i64 = 4;

/// One order line of the project.
#[derive(Debug, Clone, Serialize)]
pub struct OrderLine {
    /// `bestellen.ID`
    pub id: i64,
    pub bezeichnung: String,
    pub artikelnr: String,
    pub menge: Decimal,
    pub einheit: String,
    pub lieferant: Option<String>,
    pub einzelpreis: Option<Decimal>,
    pub netto: Option<Decimal>,
    pub brutto: Option<Decimal>,
    /// VAT rate used for `brutto` (percent)
    pub ust_satz: Option<Decimal>,
    pub status: Option<i64>,
    pub status_text: String,
    /// status date (`SDatum`)
    pub datum: Option<NaiveDate>,
    pub archiv: bool,
    /// Gerber ZIP of the line (file name)
    pub gerber: Option<String>,
    /// state the Gerber ZIP stands for (`v1.0-B`); None: no Gerber ZIP
    pub stand: Option<String>,
    /// purchase orders `BE…` the line is in
    pub bestellscheine: Vec<String>,
}

/// A purchase order with lines of the project.
#[derive(Debug, Clone, Serialize)]
pub struct Document {
    pub id: i64,
    pub nummer: String,
    pub status: String,
    pub datum: Option<String>,
    pub lieferant: String,
    pub versendet_am: Option<String>,
    /// recipients of the last successful send
    pub an: Option<String>,
    /// the project's lines in it (`bestellen.ID`)
    pub positionen: Vec<i64>,
}

/// Sum of the lines of one state.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Sum {
    /// state (`v1.0-B`); None: "ohne Revision"
    pub stand: Option<String>,
    /// spent (ordered lines)
    pub netto: Decimal,
    /// None: no counted line has a VAT rate
    pub brutto: Option<Decimal>,
    /// lines counted (ordered)
    pub positionen: i64,
    /// counted lines without price or without VAT rate (their gross is missing)
    pub ohne_preis: i64,
    pub ohne_ust: i64,
    /// planned (open, later), net
    pub geplant_netto: Decimal,
}

#[derive(Debug, Clone, Serialize)]
pub struct History {
    pub projekt_id: i64,
    pub positionen: Vec<OrderLine>,
    pub bestellscheine: Vec<Document>,
    /// lines with a Gerber ZIP
    pub leiterplatten: Vec<OrderLine>,
    pub summen: Vec<Sum>,
    pub gesamt: Sum,
}

fn date_of(r: &Row, key: &str) -> Option<NaiveDate> {
    match r.get(key)? {
        Value::Date(d) => Some(*d),
        Value::DateTime(d) => Some(d.date()),
        v => v.to_text().and_then(|t| NaiveDate::parse_from_str(t.get(..10)?, "%Y-%m-%d").ok()),
    }
}

/// Line `l` counts as spent, as planned, or not at all.
fn counts(status: Option<i64>) -> (bool, bool) {
    match status.unwrap_or(BEST_OFFEN) {
        BEST_BESTELLT | BEST_GELIEFERT | BEST_EINGELAGERT | BEST_TEILLIEFERUNG => (true, false),
        BEST_OFFEN | BEST_SPAETER => (false, true),
        _ => (false, false),
    }
}

/// Gross of `net` at `rate` percent, rounded to cents.
pub fn gross(net: Decimal, rate: Decimal) -> Decimal {
    round2(net + net * rate / Decimal::ONE_HUNDRED)
}

/// Sums per state (None last) and in total.
pub fn sums(lines: &[OrderLine]) -> (Vec<Sum>, Sum) {
    let mut by: BTreeMap<(bool, String), Sum> = BTreeMap::new();
    let mut total = Sum::default();
    for l in lines {
        let (spent, planned) = counts(l.status);
        if !spent && !planned {
            continue;
        }
        let key = (l.stand.is_none(), l.stand.clone().unwrap_or_default());
        let s = by.entry(key).or_insert_with(|| Sum { stand: l.stand.clone(), ..Default::default() });
        for s in [s, &mut total] {
            if planned {
                s.geplant_netto += l.netto.unwrap_or_default();
                continue;
            }
            s.positionen += 1;
            match l.netto {
                None => s.ohne_preis += 1,
                Some(n) => {
                    s.netto += n;
                    match l.brutto {
                        Some(b) => s.brutto = Some(s.brutto.unwrap_or_default() + b),
                        None => s.ohne_ust += 1,
                    }
                }
            }
        }
    }
    (by.into_values().collect(), total)
}

/// The order history of project `id`.
pub async fn history(db: &Db, id: i64) -> Result<History> {
    let p = super::projects::ensure_live(db, id).await?;
    let project = p.text("bezeichnung").unwrap_or_default();
    let mut rows = Vec::new();
    for archiv in [false, true] {
        let f = OrderFilter { archiv: Some(archiv), projekt_id: Some(id), limit: Some(10_000), ..Default::default() };
        rows.extend(orders::list(db, &f).await?.into_iter().filter(|r| r.int("geloescht").unwrap_or(0) == 0));
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.int("id").unwrap_or(0)));
    let ids: Vec<i64> = rows.iter().filter_map(|r| r.int("id")).collect();

    // VAT rate per date (standard rate)
    let has_vat = db.schema().await.has_table("elager_ust_satz");
    let mut rates: HashMap<NaiveDate, Option<Decimal>> = HashMap::new();
    let mut tx = db.begin_read().await?;
    let mut lines = Vec::new();
    for r in &rows {
        let l = po::line_of(0, r);
        let datum = date_of(r, "sdatum");
        let on = datum.unwrap_or_else(super::today);
        let rate = match (has_vat, rates.get(&on)) {
            (false, _) => None,
            (true, Some(x)) => *x,
            (true, None) => {
                let x = super::sales::vat_rate(&mut tx, "S", super::sales::LEVEL_NORMAL, on).await?.map(|v| v.rate);
                rates.insert(on, x);
                x
            }
        };
        let supplier = match r.int("uselief12") == Some(2) {
            true => r.text("lieferant2"),
            false => r.text("lieferant1"),
        };
        let st = r.int("status");
        lines.push(OrderLine {
            id: l.bestellen_id,
            stand: l.gerber.as_ref().map(|g| super::gerberzip::state_of(&project, g).unwrap_or_else(|| g.clone())),
            gerber: l.gerber.clone(),
            bezeichnung: l.bezeichnung,
            artikelnr: l.artikelnr,
            menge: l.menge,
            einheit: l.einheit,
            lieferant: supplier.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
            einzelpreis: l.einzelpreis,
            brutto: l.gesamt.zip(rate).map(|(n, r)| gross(n, r)),
            netto: l.gesamt,
            ust_satz: rate,
            status: st,
            status_text: codes::BESTELL_STATUS.iter().find(|c| Some(c.code) == st).map(|c| c.text.to_string()).unwrap_or_default(),
            datum,
            archiv: r.int("archiv").unwrap_or(0) != 0,
            bestellscheine: Vec::new(),
        });
    }
    drop(tx);

    // purchase orders containing the lines
    let mut docs: Vec<Document> = Vec::new();
    let mut sent: Vec<i64> = Vec::new();
    if po::available(&*db.schema().await) && !ids.is_empty() {
        let list = ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
        let rs = db
            .query(
                &format!(
                    "SELECT b.ID AS id, b.Nummer AS nummer, b.Status AS status, b.Datum AS datum, b.Lieferant_Name AS lieferant_name, \
                     b.Adr_ID AS adr_id, b.Versendet_Am AS versendet_am, p.Bestellen_ID AS bid, p.Beschreibung AS beschreibung \
                     FROM {} p JOIN {} b ON b.ID = p.Bestellung_ID WHERE p.Bestellen_ID IN ({list}) ORDER BY b.ID DESC, p.Nr",
                    po::POS,
                    po::TABLE
                ),
                &[],
            )
            .await?;
        for r in rs {
            let Some(did) = r.int("id") else { continue };
            let bid = r.int("bid").unwrap_or_default();
            // sent: the Gerber ZIP as it went out (newest document first wins)
            if r.text("status").is_some_and(|s| s.trim() == po::SENT) {
                if let Some(l) = lines.iter_mut().find(|l| l.id == bid && !sent.contains(&bid)) {
                    sent.push(bid);
                    let g = po::gerber_of_description(&r.text("beschreibung").unwrap_or_default());
                    l.stand = g.as_ref().map(|g| super::gerberzip::state_of(&project, g).unwrap_or_else(|| g.clone()));
                    l.gerber = g;
                }
            }
            if let Some(d) = docs.iter_mut().find(|d| d.id == did) {
                d.positionen.push(bid);
                continue;
            }
            let lieferant = match r.text("lieferant_name").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                Some(n) => n,
                None => db
                    .scalar("SELECT COALESCE(Firma, Bezeichnung) FROM adr WHERE ID = ?", &[Value::Int(r.int("adr_id").unwrap_or(0))])
                    .await?
                    .to_text()
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default(),
            };
            let an = po::log(db, did).await?.into_iter().find(|e| e.ok).map(|e| e.an);
            docs.push(Document {
                id: did,
                nummer: r.text("nummer").map(|s| s.trim().to_string()).unwrap_or_default(),
                status: r.text("status").map(|s| s.trim().to_string()).unwrap_or_default(),
                datum: r.get("datum").and_then(Value::to_text).map(|s| s.chars().take(10).collect()),
                lieferant,
                versendet_am: r.text("versendet_am").filter(|s| !s.trim().is_empty()),
                an,
                positionen: vec![bid],
            });
        }
    }
    for l in &mut lines {
        l.bestellscheine = docs.iter().filter(|d| d.positionen.contains(&l.id) && d.status != po::CANCELLED).map(|d| d.nummer.clone()).collect();
    }
    let (summen, gesamt) = sums(&lines);
    Ok(History {
        projekt_id: id,
        leiterplatten: lines.iter().filter(|l| l.gerber.is_some()).cloned().collect(),
        positionen: lines,
        bestellscheine: docs,
        summen,
        gesamt,
    })
}
