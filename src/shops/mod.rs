// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Supplier interfaces (Händler-Schnittstellen): product data, prices and the
//! stock of a distributor, read through its API.
//!
//! The common frame is shop independent: a [`Product`] with its order
//! variations ([`Variation`], e.g. cut tape and reel at DigiKey, each with its
//! own order number, minimum quantity and price breaks), the choice of a price
//! break for a supplier offer ([`suggest`], [`offer_values`]) and the writes
//! into the database ([`apply`]: supplier offer, refresh, data of a new part).
//! Each shop is a module that turns its API's answers into these types:
//! [`digikey`] and [`mouser`]; TME, LCSC and Farnell fit the same types later.
//! [`ShopClient`] is what the writes need of a shop, [`Client`] the client of
//! any shop for the REST endpoints, the MCP tool and the nightly refresh.
//!
//! Nothing here writes on its own: searching and reading never change the
//! database, the writes in [`apply`] run on the user's click (REST) or the
//! nightly refresh the user switched on (`[DigiKey] Abgleich`, `[Mouser] Abgleich`).

pub mod apply;
pub mod digikey;
pub mod http;
pub mod mouser;

#[cfg(test)]
mod digikey_tests;
#[cfg(test)]
mod mouser_tests;

use std::future::Future;
use std::time::Duration;

use serde::Serialize;

use crate::settings::ElagerIni;

/// The shops ElagER can query: (id in the API, display name).
pub const SHOPS: &[(&str, &str)] = &[("digikey", "DigiKey"), ("mouser", "Mouser")];

/// The only currency supplier offers are stored in (net, EleLa has no currency column).
pub const OFFER_CURRENCY: &str = "EUR";

/// The display name of shop `id` (lower case), or a clear refusal.
pub fn shop_name(id: &str) -> anyhow::Result<&'static str> {
    SHOPS
        .iter()
        .find(|(i, _)| i.eq_ignore_ascii_case(id.trim()))
        .map(|(_, n)| *n)
        .ok_or_else(|| crate::domain::not_found(format!("Händler „{id}“ unbekannt (möglich: {})", SHOPS.iter().map(|s| s.0).collect::<Vec<_>>().join(", "))))
}

// ---------------------------------------------------------------------------
// Calls of the day (shared by the shops)
// ---------------------------------------------------------------------------

/// Calls of the current day.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Usage {
    /// local date the counters belong to
    pub day: Option<chrono::NaiveDate>,
    /// product calls ElagER made today (each counts against the shop's daily limit)
    pub calls: u32,
    /// tokens fetched today (DigiKey; do not count against the limit)
    pub tokens: u32,
    /// the shop's remaining calls of the day as its last answer said (DigiKey `X-RateLimit-Remaining`)
    pub remaining: Option<i64>,
    /// the shop's daily limit as its last answer said (DigiKey `X-RateLimit-Limit`)
    pub limit: Option<i64>,
    /// no calls before this time (daily limit reached)
    pub blocked_until: Option<chrono::DateTime<chrono::Local>>,
    pub last_error: Option<String>,
    pub last_ok: Option<chrono::DateTime<chrono::Local>>,
}

/// New day: the counters start again.
pub(crate) fn roll_day(u: &mut Usage) {
    let today = crate::domain::today();
    if u.day != Some(today) {
        *u = Usage { day: Some(today), last_ok: u.last_ok, last_error: u.last_error.clone(), blocked_until: u.blocked_until.filter(|b| *b > chrono::Local::now()), ..Usage::default() };
    }
}

/// A number of the elager.ini, at most `max`, else `default`.
pub(crate) fn ini_num(v: Option<String>, default: u32, max: u32) -> u32 {
    v.and_then(|s| s.trim().parse::<u32>().ok()).map(|n| n.min(max)).unwrap_or(default)
}

/// An environment variable (never in tests: they must not pick up real credentials).
pub(crate) fn env(name: &str) -> Option<String> {
    if cfg!(test) {
        return None;
    }
    std::env::var(name).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// The client of a shop
// ---------------------------------------------------------------------------

/// What the writes ([`apply`]) need of a shop's client.
pub trait ShopClient: Sync {
    /// shop id (see [`SHOPS`])
    fn shop(&self) -> &'static str;
    /// display name ("DigiKey", "Mouser")
    fn name(&self) -> &'static str;
    /// one product by the shop's order number (or manufacturer part number);
    /// `force` asks the shop even when the answer is cached
    fn details(&self, number: &str, force: bool) -> impl Future<Output = anyhow::Result<Product>> + Send;
    /// calls still allowed today
    fn calls_left(&self) -> impl Future<Output = u32> + Send;
    /// keeps the report of a refresh of all offers for the status
    fn remember_refresh(&self, r: &apply::RefreshReport) -> impl Future<Output = ()> + Send;
}

/// The client of any shop.
pub enum Client {
    DigiKey(digikey::Client),
    Mouser(mouser::Client),
}

/// Nightly refresh settings of a shop: (switched on, hour, most calls).
#[derive(Debug, Clone, Copy)]
pub struct Nightly {
    pub on: bool,
    pub hour: u32,
    pub max: u32,
}

impl Client {
    /// The client of shop `shop` from the elager.ini, or a clear refusal
    /// (unknown shop, not set up).
    pub fn from_ini(ini: &ElagerIni, shop: &str) -> anyhow::Result<Client> {
        shop_name(shop)?;
        Ok(match shop.trim().to_ascii_lowercase().as_str() {
            mouser::SHOP => Client::Mouser(mouser::Client::new(mouser::require(ini)?)),
            _ => Client::DigiKey(digikey::Client::new(digikey::require(ini)?)),
        })
    }

    /// Most products of one search.
    pub fn max_limit(&self) -> usize {
        match self {
            Client::DigiKey(_) => digikey::MAX_LIMIT,
            Client::Mouser(_) => mouser::MAX_LIMIT,
        }
    }

    pub async fn search(&self, q: &str, limit: usize, force: bool) -> anyhow::Result<SearchResult> {
        match self {
            Client::DigiKey(c) => c.search(q, limit, force).await,
            Client::Mouser(c) => c.search(q, limit, force).await,
        }
    }
}

impl ShopClient for Client {
    fn shop(&self) -> &'static str {
        match self {
            Client::DigiKey(c) => c.shop(),
            Client::Mouser(c) => c.shop(),
        }
    }
    fn name(&self) -> &'static str {
        match self {
            Client::DigiKey(c) => c.name(),
            Client::Mouser(c) => c.name(),
        }
    }
    async fn details(&self, number: &str, force: bool) -> anyhow::Result<Product> {
        match self {
            Client::DigiKey(c) => c.details(number, force).await,
            Client::Mouser(c) => c.details(number, force).await,
        }
    }
    async fn calls_left(&self) -> u32 {
        match self {
            Client::DigiKey(c) => ShopClient::calls_left(c).await,
            Client::Mouser(c) => ShopClient::calls_left(c).await,
        }
    }
    async fn remember_refresh(&self, r: &apply::RefreshReport) {
        match self {
            Client::DigiKey(c) => ShopClient::remember_refresh(c, r).await,
            Client::Mouser(c) => ShopClient::remember_refresh(c, r).await,
        }
    }
}

/// The nightly refresh settings of shop `shop`.
pub fn nightly(ini: &ElagerIni, shop: &str) -> Nightly {
    match shop {
        mouser::SHOP => {
            let s = mouser::settings(ini);
            Nightly { on: s.nightly, hour: s.nightly_hour, max: s.nightly_max }
        }
        _ => {
            let s = digikey::settings(ini);
            Nightly { on: s.nightly, hour: s.nightly_hour, max: s.nightly_max }
        }
    }
}

/// Checks every ten minutes whether a shop's nightly refresh is due (`[<Shop>]
/// Abgleich`, `AbgleichStunde`) and runs it once per day with at most
/// `AbgleichMax` calls (user „<Shop>-Abgleich“ in the change log).
pub fn spawn_nightly(db: crate::db::Db, ini_path: std::path::PathBuf) {
    tokio::spawn(async move {
        let mut last: std::collections::HashMap<&'static str, chrono::NaiveDate> = Default::default();
        let mut every = tokio::time::interval(Duration::from_secs(600));
        loop {
            every.tick().await;
            let Ok(ini) = ElagerIni::load(ini_path.clone()) else { continue };
            let now = chrono::Local::now();
            use chrono::Timelike;
            for (shop, name) in SHOPS {
                let n = nightly(&ini, shop);
                if !n.on || now.hour() != n.hour || last.get(shop) == Some(&now.date_naive()) {
                    continue;
                }
                let Ok(client) = Client::from_ini(&ini, shop) else { continue };
                last.insert(shop, now.date_naive());
                let actor = crate::domain::Actor::new(format!("{name}-Abgleich"));
                match apply::refresh(&db, &actor, &client, apply::Scope::All, n.max).await {
                    Ok(r) => tracing::info!("{name}-Abgleich: {} Angebote geprüft, {} geändert, {} Fehler, {} Abfragen", r.checked, r.updated, r.failed.len(), r.calls),
                    Err(e) => tracing::warn!("{name}-Abgleich: {e:#}"),
                }
            }
        }
    });
}

/// One price break: from `qty` pieces on, `unit_price` per piece (net, in the
/// product's currency).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PriceBreak {
    pub qty: i64,
    pub unit_price: f64,
}

/// One way to order a product (packaging): its own order number, minimum
/// order quantity and price breaks.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Variation {
    /// the shop's order number (DigiKey product number, Mouser part number)
    pub order_no: String,
    /// packaging as the shop names it (cut tape, reel, tube …)
    pub packaging: Option<String>,
    /// minimum order quantity in pieces (at least 1)
    pub moq: i64,
    /// pieces in the manufacturer's standard package
    pub standard_package: Option<i64>,
    /// pieces in stock at the shop for this packaging
    pub stock: Option<i64>,
    /// ascending by quantity
    pub breaks: Vec<PriceBreak>,
    /// sold by a third party through the shop's marketplace
    pub marketplace: bool,
}

/// A product as the shop describes it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Product {
    /// shop id (see [`SHOPS`])
    pub shop: &'static str,
    /// manufacturer part number
    pub mpn: String,
    pub manufacturer: Option<String>,
    pub description: Option<String>,
    pub detailed_description: Option<String>,
    /// package / case (e.g. "0603 (1608 Metric)")
    pub package: Option<String>,
    /// the supplier's package name (e.g. "SOT-23-3")
    pub supplier_package: Option<String>,
    /// surface mount (true), through hole (false), unknown (None)
    pub smd: Option<bool>,
    /// category path, outermost first, joined with " › "
    pub category: Option<String>,
    pub datasheet_url: Option<String>,
    pub photo_url: Option<String>,
    pub product_url: Option<String>,
    /// pieces in stock at the shop (all packagings)
    pub stock: Option<i64>,
    /// currency of all prices (ISO code)
    pub currency: String,
    /// prices are net (without VAT)
    pub net: bool,
    pub status: Option<String>,
    pub discontinued: bool,
    pub variations: Vec<Variation>,
    /// the break and pack size proposed for a supplier offer
    pub suggestion: Option<Suggestion>,
}

/// The proposed offer of a product: order number, price break, pack size.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Suggestion {
    pub order_no: String,
    /// pieces of the price break
    pub break_qty: i64,
    /// pieces per pack (VPE) of the offer
    pub pack: i64,
    /// price per piece at that break
    pub unit_price: f64,
    /// an SMD resistor, capacitor or inductor (break at 100, pack 100)
    pub smd_rlc: bool,
}

/// Search result of a shop.
#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    pub shop: &'static str,
    pub query: String,
    /// number of products the shop found (more than returned)
    pub total: i64,
    pub products: Vec<Product>,
    /// answered from ElagER's cache (no call to the shop)
    pub cached: bool,
}

/// Pieces an SMD resistor, capacitor or inductor is bought in by default.
pub const RLC_PACK: i64 = 100;

/// Category words of resistors, capacitors and inductors (English and German,
/// lower case; the shop answers in the language asked for).
const RLC_WORDS: &[&str] = &["resistor", "widerst", "capacitor", "kondensator", "inductor", "induktiv", "spule", "ferrite bead", "ferrit"];

/// An SMD resistor, capacitor or inductor: surface mount and a category (or,
/// without one, a description) naming one of them. Resistor networks and
/// trimmers count too: they are bought the same way.
pub fn is_smd_rlc(p: &Product) -> bool {
    if p.smd != Some(true) {
        return false;
    }
    let text = p.category.as_deref().or(p.description.as_deref()).unwrap_or("").to_lowercase();
    RLC_WORDS.iter().any(|w| text.contains(w))
}

/// The variation proposed for an offer: not from the marketplace, with prices,
/// the smallest minimum quantity first (ties: more stock).
pub fn default_variation(p: &Product) -> Option<&Variation> {
    p.variations
        .iter()
        .filter(|v| !v.marketplace && !v.breaks.is_empty())
        .min_by(|a, b| a.moq.cmp(&b.moq).then(b.stock.unwrap_or(0).cmp(&a.stock.unwrap_or(0))))
        .or_else(|| p.variations.iter().find(|v| !v.breaks.is_empty()))
}

/// Price per piece at `qty` pieces: the largest break up to `qty` (None below
/// the first break).
pub fn unit_price_at(v: &Variation, qty: i64) -> Option<f64> {
    v.breaks.iter().filter(|b| b.qty <= qty).max_by_key(|b| b.qty).map(|b| b.unit_price)
}

/// The proposal for an offer of `p`: SMD resistors, capacitors and inductors
/// at the break of [`RLC_PACK`] pieces (or the largest below) in packs of
/// [`RLC_PACK`]; everything else at the first break, single pieces.
pub fn suggest(p: &Product) -> Option<Suggestion> {
    let v = default_variation(p)?;
    let first = v.breaks.first()?;
    let rlc = is_smd_rlc(p);
    let (break_qty, pack) = if rlc {
        let b = v.breaks.iter().filter(|b| b.qty <= RLC_PACK).max_by_key(|b| b.qty).unwrap_or(first);
        (b.qty, RLC_PACK)
    } else {
        (first.qty, 1)
    };
    Some(Suggestion { order_no: v.order_no.clone(), break_qty, pack, unit_price: unit_price_at(v, break_qty)?, smd_rlc: rlc })
}

/// The columns of an EleLa supplier offer (`bauteiladr`) for one break.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OfferValues {
    pub order_no: String,
    /// `EPreis`: price per pack (VPE)
    pub epreis: f64,
    /// `VPEMenge`: pieces per pack
    pub vpemenge: f64,
    /// `EPMenge`: price break in packs ("ab Menge")
    pub epmenge: i64,
    /// price per piece at the break
    pub unit_price: f64,
    /// pieces of the break
    pub break_qty: i64,
}

/// Rounds a price to 5 decimals (EleLa shows 4; unit prices of passives have 4–5).
fn round_price(x: f64) -> f64 {
    (x * 100_000.0).round() / 100_000.0
}

/// The offer columns for break `break_qty` (one of `v`'s breaks) in packs of
/// `pack` pieces: `EPMenge` = the break in packs (rounded up, at least 1),
/// `EPreis` = price per piece at `EPMenge` × `pack` pieces × pack. In EleLa a break is a row of its own.
pub fn offer_values(v: &Variation, break_qty: i64, pack: i64) -> anyhow::Result<OfferValues> {
    if pack < 1 {
        return Err(crate::domain::invalid("Packungsgröße muss mindestens 1 sein"));
    }
    let b = v.breaks.iter().find(|b| b.qty == break_qty).ok_or_else(|| {
        crate::domain::invalid(format!(
            "Preisstaffel ab {break_qty} Stück gibt es bei {} nicht (vorhanden: {})",
            v.order_no,
            v.breaks.iter().map(|b| b.qty.to_string()).collect::<Vec<_>>().join(", ")
        ))
    })?;
    if !(b.unit_price.is_finite() && b.unit_price > 0.0) {
        return Err(crate::domain::invalid(format!("Kein gültiger Preis für {} ab {break_qty} Stück", v.order_no)));
    }
    let epmenge = ((break_qty as f64) / (pack as f64)).ceil().max(1.0) as i64;
    // priced like the refresh: at the pieces really bought (a break of 250 in
    // packs of 100 buys 300, possibly at a lower price)
    let unit = unit_price_at(v, epmenge * pack).unwrap_or(b.unit_price);
    Ok(OfferValues { order_no: v.order_no.clone(), epreis: round_price(unit * pack as f64), vpemenge: pack as f64, epmenge, unit_price: unit, break_qty })
}

/// The offer columns of every break that makes sense in packs of `pack`: a
/// break below one pack only as the price of the first pack (the largest such
/// break), and per number of packs the cheapest.
pub fn all_offer_values(v: &Variation, pack: i64) -> anyhow::Result<Vec<OfferValues>> {
    let mut out: Vec<OfferValues> = Vec::new();
    let below = v.breaks.iter().filter(|b| b.qty <= pack).max_by_key(|b| b.qty).map(|b| b.qty);
    for b in v.breaks.iter().filter(|b| b.qty >= pack || Some(b.qty) == below) {
        let o = offer_values(v, b.qty, pack)?;
        match out.iter_mut().find(|x| x.epmenge == o.epmenge) {
            Some(x) if o.epreis < x.epreis => *x = o,
            Some(_) => {}
            None => out.push(o),
        }
    }
    if out.is_empty() {
        return Err(crate::domain::invalid(format!("{} hat keine Preisstaffeln", v.order_no)));
    }
    Ok(out)
}

/// The variation of `p` with order number `order_no` (case ignored).
pub fn variation<'a>(p: &'a Product, order_no: &str) -> Option<&'a Variation> {
    p.variations.iter().find(|v| v.order_no.eq_ignore_ascii_case(order_no.trim()))
}
