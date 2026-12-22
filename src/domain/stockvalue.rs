// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Stock value and inventory list: a price per piece for every storage place,
//! its value and the date it was last counted (booking reason "Inventur").
//!
//! Price per piece, first that applies:
//! 1. the variant's `EPreis` (> 0): EleLa's price per piece, kept up to date by
//!    ElagER as weighted purchase price when an order is put away;
//! 2. the cheapest supplier offer (`bauteiladr`) per piece, exactly as the order
//!    code computes it: `EPreis` is the price per pack, so
//!    `EPreis × (1 − Rabatt/100) / VPEMenge` (offer discount, else the
//!    supplier's), price tiers ("Ab Menge") in packs for the place's quantity;
//!    offers of blocked suppliers do not count. When no tier applies to the
//!    quantity, the cheapest offer of all is taken;
//! 3. none.
//!
//! Besides that value (the valuation of the list and its totals) every place
//! carries two comparison values, both rounded to cents and None when there is
//! no price for them:
//! - `wert_wiederbeschaffung`: quantity × the cheapest current supplier offer
//!   per piece (rule 2 above, also when the variant has its own price);
//! - `wert_einkauf`: quantity × the variant's `EPreis` (own weighted purchase
//!   price, rule 1).
//!
//! As evidence the place names the offer its price comes from: order number
//! (`BestellNr`), price date (`AendDatum` of the offer, of the variant for
//! rule 1), the offer's note, and whether that note marks the offer as a
//! comparable type used for the valuation only ([`is_vergleichstyp`]).
//!
//! Everything comes from at most three queries (places, offers, last counts),
//! whatever the number of places; the last counts (a scan of the journal) only
//! when asked for ([`Detail`]).

use super::parts::{choose_offer_in, piece_price, valid_offer};
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use serde::Serialize;
use std::collections::HashMap;

/// Booking reason of a count; a reason given with a count that does not start
/// with it follows after a colon (see [`super::stock::set_count`]).
pub const INVENTUR: &str = "Inventur";

/// The valuation rule in words (headers of the exports).
pub const BEWERTUNGSREGEL: &str = "Stückpreis: E-Preis der Variante (eigener gewichteter Einkaufspreis aus den Wareneingängen), \
    sonst das günstigste Lieferantenangebot je Stück (E-Preis je VPE ÷ VPE, abzüglich Rabatt, Preisstaffel zur Menge des Platzes); \
    Angebote gesperrter oder gelöschter Lieferanten zählen nicht. Wert = Menge × Stückpreis, auf Cent gerundet. \
    Wert Wiederbeschaffung = Menge × günstigstes aktuelles Angebot je Stück; Wert Einkauf = Menge × E-Preis der Variante.";

/// Does an offer note mark a comparable type? The note of an offer that is
/// not the part itself but a comparable type, entered only to value the
/// stock, says "Vergleichstyp für Bewertung"; the word "Vergleichstyp"
/// counts, in any case.
pub fn is_vergleichstyp(note: Option<&str>) -> bool {
    note.is_some_and(|n| n.to_lowercase().contains("vergleichstyp"))
}

/// Which storage places to value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    /// One box; `Box(0)` = the places without a box (like `/boxes/0/contents`).
    Box(i64),
}

impl Scope {
    pub fn from_box(id: Option<i64>) -> Self {
        id.map(Scope::Box).unwrap_or(Scope::All)
    }
}

/// How much to load besides price and value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// price, value and quantity only (overview, box list)
    Value,
    /// names of box, part, variant and package, and the date of the last count
    Full,
    /// the date of the last count, no names (box contents bring their own)
    Counts,
}

impl Detail {
    fn names(self) -> bool {
        self == Detail::Full
    }
    fn counts(self) -> bool {
        self != Detail::Value
    }
}

/// One storage place with its value.
#[derive(Debug, Clone, Serialize)]
pub struct PlaceValue {
    pub bauteilkiste_id: i64,
    pub kiste_id: Option<i64>,
    pub kiste: Option<String>,
    pub lagernr: Option<String>,
    pub bauteil_id: Option<i64>,
    pub bauteil: Option<String>,
    pub bauteilvariante_id: Option<i64>,
    pub variante: Option<String>,
    pub gehause: Option<String>,
    pub menge: f64,
    pub preis_stueck: Option<f64>,
    /// `variante`, `angebot` or `keine`
    pub preis_quelle: &'static str,
    /// supplier of the offer the price comes from
    pub lieferant: Option<String>,
    /// order number (`BestellNr`) of that offer
    pub bestellnr: Option<String>,
    /// date of the price (`YYYY-MM-DD`): `AendDatum` of the offer, or of the
    /// variant when the price is the variant's
    pub preis_datum: Option<String>,
    /// note (`Bemerkung`) of the offer
    pub bemerkung: Option<String>,
    /// the offer is a comparable type ([`is_vergleichstyp`])
    pub vergleichstyp: bool,
    pub wert: f64,
    /// cheapest current supplier offer per piece (None: no offer)
    pub preis_wiederbeschaffung: Option<f64>,
    /// quantity × `preis_wiederbeschaffung` (None: no offer)
    pub wert_wiederbeschaffung: Option<f64>,
    /// quantity × the variant's `EPreis` (None: no own purchase price)
    pub wert_einkauf: Option<f64>,
    /// supplier and order number of the offer behind `wert_wiederbeschaffung`
    /// when it is not the offer of `wert` (the variant has its own price)
    pub angebot_wiederbeschaffung: Option<String>,
    /// last booking with reason "Inventur" (`YYYY-MM-DD HH:MM:SS.zzz`)
    pub inventur: Option<String>,
}

impl PlaceValue {
    pub fn priced(&self) -> bool {
        self.preis_stueck.is_some()
    }
    /// Quantity on hand but no price.
    pub fn missing_price(&self) -> bool {
        self.menge > 0.0 && !self.priced()
    }
    /// Never counted, or last counted before `since` (`YYYY-MM-DD`).
    pub fn not_counted(&self, since: Option<&str>) -> bool {
        match (&self.inventur, since) {
            (None, _) => true,
            (Some(d), Some(s)) => d.get(..10).unwrap_or(d) < s,
            (Some(_), None) => false,
        }
    }
}

/// Totals of a set of places. Coverage counts places with stock only.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Totals {
    pub wert: f64,
    /// sum of `wert_wiederbeschaffung` (places with an offer)
    pub wert_wiederbeschaffung: f64,
    /// sum of `wert_einkauf` (places with an own purchase price)
    pub wert_einkauf: f64,
    pub stueck: f64,
    pub stueck_bepreist: f64,
    pub plaetze: i64,
    pub plaetze_bepreist: i64,
    /// share of the pieces that have a price (0..1; 1 without stock)
    pub abdeckung: f64,
}

impl Totals {
    pub fn of<'a>(places: impl IntoIterator<Item = &'a PlaceValue>) -> Totals {
        let mut t = Totals::default();
        for p in places {
            if p.menge <= 0.0 {
                continue;
            }
            t.plaetze += 1;
            t.stueck += p.menge;
            t.wert += p.wert;
            t.wert_wiederbeschaffung += p.wert_wiederbeschaffung.unwrap_or(0.0);
            t.wert_einkauf += p.wert_einkauf.unwrap_or(0.0);
            if p.priced() {
                t.plaetze_bepreist += 1;
                t.stueck_bepreist += p.menge;
            }
        }
        t.wert = cents(t.wert);
        t.wert_wiederbeschaffung = cents(t.wert_wiederbeschaffung);
        t.wert_einkauf = cents(t.wert_einkauf);
        t.abdeckung = if t.stueck > 0.0 { t.stueck_bepreist / t.stueck } else { 1.0 };
        t
    }
}

/// Totals of one box (`kiste_id` None = places without a box).
#[derive(Debug, Clone, Serialize)]
pub struct BoxTotals {
    pub kiste_id: Option<i64>,
    pub kiste: Option<String>,
    #[serde(flatten)]
    pub summe: Totals,
}

/// Per-box totals in the order the places come (box name).
pub fn box_totals(places: &[PlaceValue]) -> Vec<BoxTotals> {
    let mut order: Vec<Option<i64>> = Vec::new();
    let mut by: HashMap<Option<i64>, Vec<&PlaceValue>> = HashMap::new();
    for p in places {
        by.entry(p.kiste_id)
            .or_insert_with(|| {
                order.push(p.kiste_id);
                Vec::new()
            })
            .push(p);
    }
    order
        .into_iter()
        .map(|k| {
            let list = &by[&k];
            BoxTotals { kiste_id: k, kiste: list[0].kiste.clone(), summe: Totals::of(list.iter().copied()) }
        })
        .collect()
}

/// The cheapest offer per piece for `menge` pieces (price tiers), else the
/// cheapest of all when no tier applies to the quantity. `offers` hold only
/// offers with a usable price ([`valid_offer`]).
fn cheapest_offer(offers: Option<&Vec<Row>>, menge: f64) -> Option<&Row> {
    let offers = offers.filter(|o| !o.is_empty())?;
    choose_offer_in(offers, menge)
        .map(|(i, _)| &offers[i])
        .or_else(|| offers.iter().min_by(|a, b| piece_price(a).total_cmp(&piece_price(b))))
}

/// The variant's own price per piece, if usable.
fn own_price(variant_price: Option<f64>) -> Option<f64> {
    variant_price.filter(|p| p.is_finite() && *p > 0.0)
}

/// Date part (`YYYY-MM-DD`) of a stored timestamp.
fn day(ts: Option<String>) -> Option<String> {
    ts.map(|d| d.trim().get(..10).unwrap_or(d.trim()).to_string()).filter(|d| !d.is_empty())
}

fn text_of(r: &Row, key: &str) -> Option<String> {
    r.text(key).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Value of a place in euros, rounded to cents: totals are sums of the rounded
/// values, so they match the column they are the sum of.
fn cents(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Every storage place in `scope` with price and value (and, depending on
/// `detail`, names and last count), ordered by box, compartment and part.
pub async fn place_values(db: &Db, scope: Scope, detail: Detail) -> Result<Vec<PlaceValue>> {
    let (cond, params) = match scope {
        Scope::All => ("1 = 1", vec![]),
        Scope::Box(0) => ("k.Kiste_ID IS NULL", vec![]),
        Scope::Box(id) => ("k.Kiste_ID = ?", vec![Value::Int(id)]),
    };
    let sql = if detail.names() {
        format!(
            "SELECT k.ID AS id, k.Kiste_ID AS kiste_id, x.Bezeichnung AS kiste, k.Lagernr AS lagernr, k.Bauteil_ID AS bauteil_id, \
             b.Bezeichnung AS bauteil, k.BauteilVariante_ID AS bauteilvariante_id, v.Bezeichnung AS variante, \
             g.Bezeichnung AS gehause, k.Menge AS menge, v.EPreis AS v_epreis, v.AendDatum AS v_aenddatum \
             FROM bauteilkiste k \
             LEFT JOIN kiste x ON x.ID = k.Kiste_ID \
             LEFT JOIN bauteil b ON b.ID = k.Bauteil_ID \
             LEFT JOIN bauteilvariante v ON v.ID = k.BauteilVariante_ID \
             LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
             WHERE {cond} \
             ORDER BY CASE WHEN x.Bezeichnung IS NULL THEN 1 ELSE 0 END, x.Bezeichnung, k.Kiste_ID, k.Lagernr, b.Bezeichnung, v.Bezeichnung, k.ID"
        )
    } else {
        format!(
            "SELECT k.ID AS id, k.Kiste_ID AS kiste_id, k.Lagernr AS lagernr, k.Bauteil_ID AS bauteil_id, \
             k.BauteilVariante_ID AS bauteilvariante_id, k.Menge AS menge, v.EPreis AS v_epreis, v.AendDatum AS v_aenddatum \
             FROM bauteilkiste k LEFT JOIN bauteilvariante v ON v.ID = k.BauteilVariante_ID \
             WHERE {cond} ORDER BY k.Kiste_ID, k.Lagernr, k.ID"
        )
    };
    let places = db.query(&sql, &params).await?;
    // offers of the variants in scope: the price of those without their own
    // price, the replacement value of all. Order number, note and date are
    // evidence of the list only (`Detail::Full`), and only where EleLa has the column.
    let (deleted, evidence) = {
        let schema = db.schema().await;
        let mut ev = String::new();
        if detail.names() {
            for (col, alias) in [("BestellNr", "bestellnr"), ("Bemerkung", "bemerkung"), ("AendDatum", "aenddatum")] {
                if schema.has_col("bauteiladr", col) {
                    ev.push_str(&format!(", a.{col} AS {alias}"));
                }
            }
        }
        (super::parts::not_deleted(&schema, "a", "l"), ev)
    };
    let offer_rows = db
        .query(
            &format!(
                "SELECT a.ID AS id, a.BauteilVariante_ID AS bauteilvariante_id, a.Adr_ID AS adr_id, a.EPreis AS epreis, \
                 a.VPEMenge AS vpemenge, a.EPMenge AS epmenge, a.Rabatt AS rabatt, l.Bezeichnung AS lieferant, l.Rabatt AS adr_rabatt{evidence} \
                 FROM bauteiladr a LEFT JOIN adr l ON l.ID = a.Adr_ID \
                 WHERE a.EPreis > 0 AND (l.Gesperrt = 0 OR l.Gesperrt IS NULL){deleted} \
                 AND a.BauteilVariante_ID IN (SELECT k.BauteilVariante_ID FROM bauteilkiste k WHERE {cond}) \
                 ORDER BY a.ID"
            ),
            &params,
        )
        .await?;
    let mut offers: HashMap<i64, Vec<Row>> = HashMap::new();
    for o in offer_rows.into_iter().filter(valid_offer) {
        if let Some(v) = o.int("bauteilvariante_id") {
            offers.entry(v).or_default().push(o);
        }
    }
    // last count per place: a scan of the journal, only when asked for.
    // LOWER(): LIKE is case-sensitive on PostgreSQL, not on SQLite/MySQL.
    // MAX(Datum) is a date comparison on PostgreSQL/MySQL; on SQLite it compares
    // the stored text, which is right for EleLa's and ElagER's
    // `YYYY-MM-DD HH:MM:SS.zzz` (and ISO with `T`). A row stored in German
    // order (`DD.MM.YYYY`, which `parse_datetime` also reads) would compare
    // wrong; neither EleLa nor ElagER writes the journal that way.
    let mut counted: HashMap<i64, String> = HashMap::new();
    if detail.counts() {
        let mut p = vec![Value::Text(format!("{}%", INVENTUR.to_lowercase()))];
        p.extend(params.iter().cloned());
        for r in db
            .query(
                &format!(
                    "SELECT w.BauteilKiste_ID AS id, MAX(w.Datum) AS datum FROM bauteilbewegung w \
                     WHERE LOWER(w.Grund) LIKE ? AND w.BauteilKiste_ID IN (SELECT k.ID FROM bauteilkiste k WHERE {cond}) \
                     GROUP BY w.BauteilKiste_ID"
                ),
                &p,
            )
            .await?
        {
            if let (Some(id), Some(d)) = (r.int("id"), r.text("datum")) {
                counted.insert(id, d);
            }
        }
    }
    Ok(places
        .into_iter()
        .filter_map(|r| {
            let id = r.int("id")?;
            let vid = r.int("bauteilvariante_id");
            let menge = r.float("menge").unwrap_or(0.0);
            let own = own_price(r.float("v_epreis"));
            let offer = cheapest_offer(vid.and_then(|v| offers.get(&v)), menge);
            let ersatz = offer.map(piece_price);
            // the offer the valuation uses (None: the variant's price or no price)
            let used = if own.is_some() { None } else { offer };
            let (preis, quelle) = match (own, ersatz) {
                (Some(p), _) => (Some(p), "variante"),
                (None, Some(p)) => (Some(p), "angebot"),
                (None, None) => (None, "keine"),
            };
            // the replacement offer when the value comes from the variant's own price
            let other = if own.is_some() { offer } else { None };
            // note (and comparable-type flag) of the offer behind `wert`, else of
            // the one behind `wert_wiederbeschaffung`: a comparable type is
            // flagged whichever value it prices
            let bemerkung = used.or(other).and_then(|o| text_of(o, "bemerkung"));
            let value = |p: f64| cents(p * menge.max(0.0));
            Some(PlaceValue {
                bauteilkiste_id: id,
                kiste_id: r.int("kiste_id"),
                kiste: r.text("kiste"),
                lagernr: r.text("lagernr").filter(|s| !s.trim().is_empty()),
                bauteil_id: r.int("bauteil_id"),
                bauteil: r.text("bauteil"),
                bauteilvariante_id: vid,
                variante: r.text("variante"),
                gehause: r.text("gehause"),
                menge,
                preis_stueck: preis,
                preis_quelle: quelle,
                lieferant: used.and_then(|o| o.text("lieferant")),
                bestellnr: used.and_then(|o| text_of(o, "bestellnr")),
                preis_datum: match used {
                    Some(o) => day(o.text("aenddatum")),
                    None if own.is_some() => day(r.text("v_aenddatum")),
                    None => None,
                },
                vergleichstyp: is_vergleichstyp(bemerkung.as_deref()),
                bemerkung,
                wert: preis.map(value).unwrap_or(0.0),
                preis_wiederbeschaffung: ersatz,
                wert_wiederbeschaffung: ersatz.map(value),
                wert_einkauf: own.map(value),
                angebot_wiederbeschaffung: other
                    .map(|o| [o.text("lieferant"), text_of(o, "bestellnr")].into_iter().flatten().collect::<Vec<_>>().join(" "))
                    .filter(|s| !s.is_empty()),
                inventur: counted.remove(&id),
            })
        })
        .collect())
}

/// Which places the inventory list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    All,
    /// quantity > 0 without a price
    MissingPrice,
    /// never counted or counted before the cutoff date
    NotCounted,
}

impl Filter {
    pub fn parse(s: Option<&str>) -> Result<Filter> {
        Ok(match s.map(str::trim).unwrap_or("") {
            "" | "alle" | "all" => Filter::All,
            "ohne_preis" | "missing_price" => Filter::MissingPrice,
            "nicht_gezaehlt" | "not_counted" => Filter::NotCounted,
            other => return Err(super::invalid(format!("Unbekannter Filter „{other}“ (ohne_preis, nicht_gezaehlt)"))),
        })
    }
}

/// The inventory list: places, totals per box and overall (of the places shown).
#[derive(Debug, Clone, Serialize)]
pub struct Inventory {
    pub plaetze: Vec<PlaceValue>,
    pub kisten: Vec<BoxTotals>,
    pub summe: Totals,
}

/// Checks a cutoff date (`YYYY-MM-DD`).
pub fn parse_since(s: Option<&str>) -> Result<Option<String>> {
    match s.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(d) => chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d")
            .map(|d| Some(d.format("%Y-%m-%d").to_string()))
            .map_err(|_| super::invalid(format!("Ungültiges Datum „{d}“ (JJJJ-MM-TT)"))),
    }
}

pub async fn inventory(db: &Db, scope: Scope, filter: Filter, since: Option<&str>) -> Result<Inventory> {
    let mut plaetze = place_values(db, scope, Detail::Full).await?;
    match filter {
        Filter::All => {}
        Filter::MissingPrice => plaetze.retain(PlaceValue::missing_price),
        Filter::NotCounted => plaetze.retain(|p| p.not_counted(since)),
    }
    let kisten = box_totals(&plaetze);
    let summe = Totals::of(&plaetze);
    Ok(Inventory { plaetze, kisten, summe })
}

/// German number: decimal comma, no thousands separator (for CSV).
fn de_num(v: f64, decimals: usize) -> String {
    format!("{v:.decimals$}").replace('.', ",")
}

fn de_qty(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    s.replace('.', ",")
}

/// A text cell of the CSV: text a spreadsheet would take for a formula
/// (starting with = + - @, tab or CR) gets a leading apostrophe; numbers
/// are written with [`csv_field`] only.
pub(crate) fn csv_text(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        csv_field(&format!("'{s}"))
    } else {
        csv_field(s)
    }
}

/// A CSV field: quoted when it holds the separator, quotes or line breaks.
fn csv_field(s: &str) -> String {
    if s.contains([';', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Price source in words (exports).
pub fn source_label(quelle: &str) -> &'static str {
    match quelle {
        "variante" => "Variante",
        "angebot" => "Angebot",
        _ => "ohne Preis",
    }
}

/// Column titles of the place table (CSV and XLSX).
pub const COLUMNS: [&str; 18] = [
    "Kiste",
    "Fach",
    "Bauteil",
    "Variante",
    "Gehäuse",
    "Menge",
    "Stückpreis",
    "Preisquelle",
    "Lieferant",
    "Bestellnr.",
    "Preisstand",
    "Vergleichstyp",
    "Bemerkung Angebot",
    "Wert",
    "Wert Wiederbeschaffung",
    "Angebot Wiederbeschaffung",
    "Wert Einkauf",
    "Letzte Inventur",
];

/// The inventory list as CSV for spreadsheets: semicolon separated, decimal
/// comma, UTF-8 with BOM, the overall total as last line of the table, then
/// after an empty line the evidence `header` (key; value) – the table stays
/// first, so an import that reads the first line as column titles still works.
pub fn inventory_csv(inv: &Inventory, header: &[(&str, String)]) -> String {
    let mut out = String::from("\u{feff}");
    out.push_str(&COLUMNS.join(";"));
    out.push_str("\r\n");
    let opt_num = |v: Option<f64>, d: usize| v.map(|v| de_num(v, d)).unwrap_or_default();
    for p in &inv.plaetze {
        let text = |v: Option<&str>| csv_text(v.unwrap_or_default());
        let cells = [
            text(Some(p.kiste.as_deref().unwrap_or("ohne Kiste"))),
            text(p.lagernr.as_deref()),
            text(p.bauteil.as_deref()),
            text(p.variante.as_deref()),
            text(p.gehause.as_deref()),
            de_qty(p.menge),
            opt_num(p.preis_stueck, 4),
            text(Some(source_label(p.preis_quelle))),
            text(p.lieferant.as_deref()),
            text(p.bestellnr.as_deref()),
            p.preis_datum.clone().unwrap_or_default(),
            if p.vergleichstyp { "ja".into() } else { String::new() },
            text(p.bemerkung.as_deref()),
            de_num(p.wert, 2),
            opt_num(p.wert_wiederbeschaffung, 2),
            text(p.angebot_wiederbeschaffung.as_deref()),
            opt_num(p.wert_einkauf, 2),
            p.inventur.as_deref().and_then(|d| d.get(..10)).unwrap_or_default().to_string(),
        ];
        out.push_str(&cells.join(";"));
        out.push_str("\r\n");
    }
    let s = &inv.summe;
    out.push_str(&format!(
        ";;Summe;;;{};;;;;;;;{};{};;{};\r\n",
        de_qty(s.stueck),
        de_num(s.wert, 2),
        de_num(s.wert_wiederbeschaffung, 2),
        de_num(s.wert_einkauf, 2)
    ));
    if !header.is_empty() {
        out.push_str("\r\n");
        for (k, v) in header {
            out.push_str(&format!("{};{}\r\n", csv_text(k), csv_text(v)));
        }
    }
    out
}

/// Value of the whole stock (or one box) for the overview and the AI.
#[derive(Debug, Clone, Serialize)]
pub struct StockValue {
    #[serde(flatten)]
    pub summe: Totals,
    pub kisten: Vec<BoxTotals>,
    /// places with stock but no price (at most `limit`)
    pub ohne_preis: Vec<PlaceValue>,
    pub ohne_preis_gesamt: usize,
}

pub async fn stock_value(db: &Db, scope: Scope, limit: usize) -> Result<StockValue> {
    let places = place_values(db, scope, Detail::Full).await?;
    let summe = Totals::of(&places);
    let kisten = box_totals(&places);
    let missing: Vec<PlaceValue> = places.into_iter().filter(PlaceValue::missing_price).collect();
    let ohne_preis_gesamt = missing.len();
    Ok(StockValue { summe, kisten, ohne_preis: missing.into_iter().take(limit).collect(), ohne_preis_gesamt })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data;
    use crate::db::crud;
    use crate::domain::stock::{self, Booking};
    use crate::domain::Actor;

    async fn setup() -> (tempfile::TempDir, Db, Actor) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        (dir, db, Actor::new("tester"))
    }

    async fn ins(db: &Db, actor: &Actor, table: &str, d: crud::Data) -> i64 {
        let mut tx = db.begin(&actor.user).await.unwrap();
        let id = crud::insert(&mut tx, table, &d).await.unwrap();
        tx.commit().await.unwrap();
        id
    }

    /// part + variant (with `epreis`) + storage place in `kiste` with `menge`
    async fn place(db: &Db, actor: &Actor, name: &str, epreis: Option<f64>, kiste: Option<i64>, lagernr: &str, menge: f64) -> (i64, i64) {
        let b = ins(db, actor, "bauteil", data! {"bezeichnung" => name, "tree_typ_id" => 1}).await;
        let mut v = data! {"bauteil_id" => b, "bezeichnung" => format!("{name}-V")};
        if let Some(p) = epreis {
            v.insert("epreis".into(), Value::Float(p));
        }
        let v = ins(db, actor, "bauteilvariante", v).await;
        let mut k = data! {"bauteil_id" => b, "bauteilvariante_id" => v, "lagernr" => lagernr, "menge" => 0.0};
        if let Some(x) = kiste {
            k.insert("kiste_id".into(), Value::Int(x));
        }
        let k = ins(db, actor, "bauteilkiste", k).await;
        if menge > 0.0 {
            stock::book(db, actor, &Booking { bauteilkiste_id: Some(k), delta: menge, reason: Some("Zugang".into()), ..Default::default() }).await.unwrap();
        }
        (v, k)
    }

    async fn offer(db: &Db, actor: &Actor, variant: i64, adr: i64, epreis: f64, vpe: f64, rabatt: Option<f64>, ab: f64) {
        let b = crud::get(db, "bauteilvariante", variant).await.unwrap().unwrap().int("bauteil_id").unwrap();
        let mut d = data! {"bauteil_id" => b, "bauteilvariante_id" => variant, "adr_id" => adr, "epreis" => epreis, "vpemenge" => vpe, "epmenge" => ab};
        if let Some(r) = rabatt {
            d.insert("rabatt".into(), Value::Float(r));
        }
        ins(db, actor, "bauteiladr", d).await;
    }

    fn by_id(v: &[PlaceValue], id: i64) -> &PlaceValue {
        v.iter().find(|p| p.bauteilkiste_id == id).unwrap()
    }

    #[tokio::test]
    async fn prices_values_and_totals() {
        let (_dir, db, actor) = setup().await;
        let reichelt = ins(&db, &actor, "adr", data! {"bezeichnung" => "Reichelt", "lieferant" => 1}).await;
        let mouser = ins(&db, &actor, "adr", data! {"bezeichnung" => "Mouser", "lieferant" => 1, "rabatt" => 10.0}).await;
        let gesperrt = ins(&db, &actor, "adr", data! {"bezeichnung" => "Alt", "lieferant" => 1, "gesperrt" => 1}).await;
        let k1 = ins(&db, &actor, "kiste", data! {"bezeichnung" => "A-Kiste"}).await;
        let k2 = ins(&db, &actor, "kiste", data! {"bezeichnung" => "B-Kiste"}).await;

        // variant price wins over a cheaper offer
        let (v1, p1) = place(&db, &actor, "R1", Some(0.5), Some(k1), "1", 10.0).await;
        offer(&db, &actor, v1, reichelt, 0.01, 1.0, None, 1.0).await;
        // offer price per pack divided by the pack size; the cheapest per piece wins
        let (v2, p2) = place(&db, &actor, "C1", None, Some(k1), "2", 100.0).await;
        offer(&db, &actor, v2, reichelt, 2.0, 100.0, None, 1.0).await; // 0.02 / piece
        offer(&db, &actor, v2, mouser, 3.0, 1.0, None, 1.0).await; // 2.70 / piece
        // supplier discount applies, the blocked supplier's offer does not count
        let (v3, p3) = place(&db, &actor, "IC1", Some(0.0), Some(k2), "", 4.0).await;
        offer(&db, &actor, v3, mouser, 10.0, 1.0, None, 1.0).await; // 9.00 after 10 %
        offer(&db, &actor, v3, gesperrt, 1.0, 1.0, None, 1.0).await;
        // tier above the quantity: not used while a lower tier applies
        let (v4, p4) = place(&db, &actor, "D1", None, Some(k2), "3", 5.0).await;
        offer(&db, &actor, v4, reichelt, 0.10, 1.0, None, 1.0).await;
        offer(&db, &actor, v4, mouser, 0.01, 1.0, Some(0.0), 1000.0).await;
        // no price at all: the only offer is marked deleted (EleLa Geloescht = 1)
        let (v5, p5) = place(&db, &actor, "X1", None, Some(k2), "4", 7.0).await;
        offer(&db, &actor, v5, reichelt, 0.5, 1.0, None, 1.0).await;
        let mut tx = db.begin(&actor.user).await.unwrap();
        tx.execute("UPDATE bauteiladr SET Geloescht = 1 WHERE BauteilVariante_ID = ?", &[Value::Int(v5)]).await.unwrap();
        tx.commit().await.unwrap();
        // place without stock and without box
        let (_v6, p6) = place(&db, &actor, "Leer", None, None, "", 0.0).await;

        let all = place_values(&db, Scope::All, Detail::Full).await.unwrap();
        assert_eq!(all.len(), 6);
        let a = by_id(&all, p1);
        assert_eq!((a.preis_stueck, a.preis_quelle, a.wert), (Some(0.5), "variante", 5.0));
        let b = by_id(&all, p2);
        assert_eq!((b.preis_stueck, b.preis_quelle, b.lieferant.as_deref()), (Some(0.02), "angebot", Some("Reichelt")));
        assert!((b.wert - 2.0).abs() < 1e-9);
        let c = by_id(&all, p3);
        assert_eq!((c.preis_quelle, c.lieferant.as_deref()), ("angebot", Some("Mouser")));
        assert!((c.preis_stueck.unwrap() - 9.0).abs() < 1e-9, "{c:?}");
        let d = by_id(&all, p4);
        assert_eq!((d.preis_stueck, d.lieferant.as_deref()), (Some(0.10), Some("Reichelt")));
        let e = by_id(&all, p5);
        assert_eq!((e.preis_stueck, e.preis_quelle, e.wert), (None, "keine", 0.0));
        assert!(e.missing_price());
        assert!(!by_id(&all, p6).missing_price(), "no stock: not missing a price");
        // ordered by box name, places without box last
        assert_eq!(all.first().unwrap().kiste.as_deref(), Some("A-Kiste"));
        assert_eq!(all.last().unwrap().bauteilkiste_id, p6);

        let t = Totals::of(&all);
        assert_eq!((t.plaetze, t.plaetze_bepreist), (5, 4));
        assert_eq!((t.stueck, t.stueck_bepreist), (126.0, 119.0));
        assert!((t.wert - (5.0 + 2.0 + 36.0 + 0.5)).abs() < 1e-9, "{t:?}");
        assert!((t.abdeckung - 119.0 / 126.0).abs() < 1e-9);

        let boxes = box_totals(&all);
        assert_eq!(boxes.len(), 3);
        assert_eq!((boxes[0].kiste_id, boxes[0].summe.wert), (Some(k1), 7.0));
        assert_eq!(boxes[1].summe.plaetze_bepreist, 2);
        assert_eq!(boxes[2].kiste_id, None);

        // one box only; box 0 = without box
        let only = place_values(&db, Scope::Box(k1), Detail::Full).await.unwrap();
        assert_eq!(only.iter().map(|p| p.bauteilkiste_id).collect::<Vec<_>>(), vec![p1, p2]);
        assert_eq!(place_values(&db, Scope::Box(0), Detail::Full).await.unwrap().len(), 1);

        let sv = stock_value(&db, Scope::All, 10).await.unwrap();
        assert_eq!(sv.ohne_preis_gesamt, 1);
        assert_eq!(sv.ohne_preis[0].bauteilkiste_id, p5);
        assert_eq!(sv.summe, t);

        // box contents and the box list carry the same values
        let contents = crate::domain::misc::box_contents(&db, Some(k1)).await.unwrap();
        let c2 = contents.iter().find(|r| r.int("id") == Some(p2)).unwrap();
        assert_eq!((c2.float("preis_stueck"), c2.text("preis_quelle").as_deref(), c2.text("lieferant").as_deref()), (Some(0.02), Some("angebot"), Some("Reichelt")));
        assert!((c2.float("wert").unwrap() - 2.0).abs() < 1e-9);
        let without = crate::domain::misc::box_contents(&db, None).await.unwrap();
        assert_eq!(without[0].text("preis_quelle").as_deref(), Some("keine"));
        let list = crate::domain::misc::boxes(&db).await.unwrap();
        let b2 = list.iter().find(|r| r.int("id") == Some(k2)).unwrap();
        assert_eq!((b2.int("plaetze_bestand"), b2.int("plaetze_bepreist")), (Some(3), Some(2)));
        assert!((b2.float("wert").unwrap() - 36.5).abs() < 1e-9);

        // the overview uses the same computation
        let o = crate::domain::misc::overview(&db).await.unwrap();
        assert!((o.lagerwert - t.wert).abs() < 1e-9);
        assert!((o.lagerwert_abdeckung - t.abdeckung).abs() < 1e-9);
    }

    #[tokio::test]
    async fn inventory_dates_and_filters() {
        let (_dir, db, actor) = setup().await;
        let k = ins(&db, &actor, "kiste", data! {"bezeichnung" => "Kiste"}).await;
        let (_, a) = place(&db, &actor, "A", Some(1.0), Some(k), "1", 3.0).await;
        let (_, b) = place(&db, &actor, "B", None, Some(k), "2", 2.0).await;
        // a count that changes the stock, one with own reason, one that confirms it
        stock::set_count(&db, &actor, a, 5.0, None).await.unwrap();
        stock::set_count(&db, &actor, a, 5.0, Some("Jahresinventur".into())).await.unwrap();
        let journal = db.query("SELECT Grund AS grund, PMMenge AS d FROM bauteilbewegung WHERE BauteilKiste_ID = ? ORDER BY ID", &[Value::Int(a)]).await.unwrap();
        let reasons: Vec<_> = journal.iter().map(|r| r.text("grund").unwrap_or_default()).collect();
        assert_eq!(reasons, vec!["Zugang", "Inventur", "Inventur: Jahresinventur"]);
        assert_eq!(journal[2].float("d"), Some(0.0), "confirmed count journaled with 0");
        // an older count of b (dated back)
        stock::set_count(&db, &actor, b, 2.0, None).await.unwrap();
        let mut tx = db.begin(&actor.user).await.unwrap();
        tx.execute("UPDATE bauteilbewegung SET Datum = '2020-01-02 10:00:00.000' WHERE BauteilKiste_ID = ? AND Grund = 'Inventur'", &[Value::Int(b)]).await.unwrap();
        tx.commit().await.unwrap();

        let all = place_values(&db, Scope::All, Detail::Full).await.unwrap();
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        assert!(by_id(&all, a).inventur.as_deref().is_some_and(|d| d.starts_with(&today)), "{:?}", by_id(&all, a).inventur);
        assert_eq!(by_id(&all, b).inventur.as_deref(), Some("2020-01-02 10:00:00.000"));

        let inv = inventory(&db, Scope::All, Filter::NotCounted, Some("2024-01-01")).await.unwrap();
        assert_eq!(inv.plaetze.iter().map(|p| p.bauteilkiste_id).collect::<Vec<_>>(), vec![b]);
        assert!(inventory(&db, Scope::All, Filter::NotCounted, None).await.unwrap().plaetze.is_empty());
        let inv = inventory(&db, Scope::Box(k), Filter::MissingPrice, None).await.unwrap();
        assert_eq!(inv.plaetze.len(), 1);
        assert_eq!((inv.summe.stueck, inv.summe.wert, inv.summe.abdeckung), (2.0, 0.0, 0.0));

        let csv = inventory_csv(&inventory(&db, Scope::All, Filter::All, None).await.unwrap(), &[("Stichtag", "2026-12-22 10:00".into()), ("Umfang", "=alle".into())]);
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(
            lines[0],
            "\u{feff}Kiste;Fach;Bauteil;Variante;Gehäuse;Menge;Stückpreis;Preisquelle;Lieferant;Bestellnr.;Preisstand;Vergleichstyp;Bemerkung Angebot;Wert;Wert Wiederbeschaffung;Angebot Wiederbeschaffung;Wert Einkauf;Letzte Inventur"
        );
        // the variant's price: dated by the variant, purchase value = value, no offer
        assert_eq!(lines[1], format!("Kiste;1;A;A-V;;5;1,0000;Variante;;;{today};;;5,00;;;5,00;{today}"));
        assert_eq!(lines[2], "Kiste;2;B;B-V;;2;;ohne Preis;;;;;;0,00;;;;2020-01-02");
        assert_eq!(lines[3], ";;Summe;;;7;;;;;;;;5,00;0,00;;5,00;");
        // the evidence after an empty line; text that looks like a formula is defused
        assert_eq!(&lines[4..], ["", "Stichtag;2026-12-22 10:00", "Umfang;'=alle"]);
        assert!(lines.iter().all(|l| l.is_empty() || l.split(';').count() == 18 || l.split(';').count() == 2), "{lines:?}");

        assert!(Filter::parse(Some("quatsch")).is_err());
        assert!(parse_since(Some("2024-13-01")).is_err());
        assert_eq!(parse_since(Some(" 2024-02-01 ")).unwrap().as_deref(), Some("2024-02-01"));
    }

    #[tokio::test]
    async fn rounding_lowercase_reason_and_zero_rows() {
        let (_dir, db, actor) = setup().await;
        // 3 × 0.3333 = 0.9999 → 1.00 per row; the total is the sum of the rows
        let (_, a) = place(&db, &actor, "A", Some(0.3333), None, "", 3.0).await;
        let (_, b) = place(&db, &actor, "B", Some(0.3333), None, "", 3.0).await;
        let inv = inventory(&db, Scope::All, Filter::All, None).await.unwrap();
        assert!(inv.plaetze.iter().all(|p| p.wert == 1.0), "{:?}", inv.plaetze);
        assert_eq!(inv.summe.wert, 2.0);
        // a reason in other case counts as a count, on every backend
        stock::book(&db, &actor, &Booking { bauteilkiste_id: Some(a), delta: 1.0, reason: Some("inventur nachgezählt".into()), ..Default::default() }).await.unwrap();
        let all = place_values(&db, Scope::All, Detail::Full).await.unwrap();
        assert!(by_id(&all, a).inventur.is_some());
        assert!(by_id(&all, b).inventur.is_none());
        // without counts the journal is not read
        assert!(place_values(&db, Scope::All, Detail::Value).await.unwrap().iter().all(|p| p.inventur.is_none()));
        // a confirmed count (PMMenge 0) is journaled, but not among the latest movements
        stock::set_count(&db, &actor, b, 3.0, None).await.unwrap();
        let latest = stock::recent_movements(&db, 50, false).await.unwrap();
        assert!(latest.iter().all(|m| m.float("pmmenge") != Some(0.0)), "{latest:?}");
        assert!(stock::recent_movements(&db, 50, true).await.unwrap().iter().any(|m| m.float("pmmenge") == Some(0.0)));
        let o = crate::domain::misc::overview(&db).await.unwrap();
        assert!(o.letzte_bewegungen.iter().all(|m| m.float("pmmenge") != Some(0.0)));
    }

    #[test]
    fn csv_text_cells_cannot_be_formulas() {
        assert_eq!(csv_text("-12V Regler"), "'-12V Regler");
        assert_eq!(csv_text("=HYPERLINK(\"http://x\";\"y\")"), "\"'=HYPERLINK(\"\"http://x\"\";\"\"y\"\")\"");
        for s in ["+5V", "@SUM(A1)", "\tx", "\rx"] {
            assert!(csv_text(s).trim_start_matches('"').starts_with('\''), "{s:?}");
        }
        assert_eq!(csv_text("NE555"), "NE555");
        let mut p = PlaceValue {
            bauteilkiste_id: 1, kiste_id: None, kiste: None, lagernr: None, bauteil_id: None, bauteil: Some("-12V Regler".into()),
            bauteilvariante_id: None, variante: Some("=1+1".into()), gehause: None, menge: 2.0, preis_stueck: Some(0.5),
            preis_quelle: "variante", lieferant: None, bestellnr: None, preis_datum: None, bemerkung: Some("@x".into()), vergleichstyp: false,
            wert: 1.0, preis_wiederbeschaffung: None, wert_wiederbeschaffung: None, wert_einkauf: Some(1.0), angebot_wiederbeschaffung: None, inventur: None,
        };
        let inv = Inventory { plaetze: vec![p.clone()], kisten: box_totals(&[p.clone()]), summe: Totals::of([&p]) };
        let line = inventory_csv(&inv, &[]).lines().nth(1).unwrap().to_string();
        assert_eq!(line, "ohne Kiste;;'-12V Regler;'=1+1;;2;0,5000;Variante;;;;;'@x;1,00;;;1,00;");
        // numbers stay numbers (no apostrophe before a negative quantity)
        p.menge = -1.0;
        assert_eq!(de_qty(p.menge), "-1");
    }

    #[test]
    fn csv_quotes_separator() {
        assert_eq!(csv_field("a;b"), "\"a;b\"");
        assert_eq!(csv_field("5\" Disk"), "\"5\"\" Disk\"");
        assert_eq!(de_qty(2.5), "2,5");
        assert_eq!(de_qty(1000.0), "1000");
    }
}
