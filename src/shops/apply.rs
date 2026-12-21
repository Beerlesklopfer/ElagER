// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The writes of the supplier interfaces, each on the user's click:
//!
//! - [`create_offer`]: a supplier offer (`bauteiladr`) of a variant from a
//!   shop product – supplier = the shop's address, order number = the shop's
//!   product number, price per pack (net) at the chosen break; an existing
//!   offer with the same supplier, order number and break is updated instead.
//! - [`refresh`]: price and date (`WDatum`, EleLa "letzte Webabfrage") of the
//!   existing offers of the shop, within the day's calls.
//! - [`adopt`]: the data of a new part: variant with manufacturer, part
//!   number, package and SMD, the datasheet as file and the product picture.
//!
//! The shop's stock is shown and reported, not stored: EleLa has no column
//! for it. Offers are stored only in euro (net, [`super::OFFER_CURRENCY`]): a
//! product priced in another currency is shown, but neither taken over nor
//! refreshed. Downloads (datasheet, picture) take only the addresses the shop
//! returns, never internal addresses, within the limits of the datasheet and
//! picture code.

use anyhow::Result;
use serde::{Deserialize, Serialize};

use super::{all_offer_values, default_variation, offer_values, unit_price_at, variation, OfferValues, Product, ShopClient, OFFER_CURRENCY};
use crate::db::{Db, RowExt, Value};
use crate::domain::{invalid, not_found, Actor, DomainError};

/// Address names that count as the shop's (lower case, without blanks and hyphens).
fn supplier_names(shop: &str) -> &'static [&'static str] {
    match shop {
        "digikey" => &["digikey", "digikeyelectronics", "digikeycorporation"],
        "mouser" => &["mouser", "mouserelectronics", "mouserelectronicsinc"],
        _ => &[],
    }
}

/// The shop has no address yet (409 with code `supplier_missing`): the GUI
/// asks the user and sends again with `create_supplier`.
#[derive(Debug)]
pub struct SupplierMissing {
    pub shop: &'static str,
}

impl std::fmt::Display for SupplierMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Den Lieferanten „{}“ gibt es noch nicht in den Adressen – soll ElagER ihn anlegen?", self.shop)
    }
}

impl std::error::Error for SupplierMissing {}

/// `LOWER(REPLACE(REPLACE(col, '-', ''), ' ', ''))`: the same in all three databases.
fn squeezed(col: &str) -> String {
    format!("LOWER(REPLACE(REPLACE(COALESCE({col}, ''), '-', ''), ' ', ''))")
}

/// Not blocked and not marked deleted (EleLa `Geloescht`).
fn usable_adr(schema: &crate::db::Schema) -> String {
    let mut c = String::from(" AND COALESCE(Gesperrt, 0) = 0");
    if schema.has_col("adr", "Geloescht") {
        c.push_str(" AND COALESCE(Geloescht, 0) = 0");
    }
    c
}

/// The address of the shop (by name; suppliers first).
pub async fn find_supplier(db: &Db, shop: &str) -> Result<Option<i64>> {
    let names = supplier_names(shop);
    if names.is_empty() {
        return Ok(None);
    }
    let marks = vec!["?"; names.len()].join(", ");
    let usable = usable_adr(&*db.schema().await);
    let sql = format!(
        "SELECT ID FROM adr WHERE ({} IN ({marks}) OR {} IN ({marks})){usable} ORDER BY COALESCE(Lieferant, 0) DESC, ID",
        squeezed("Bezeichnung"),
        squeezed("Firma")
    );
    let params: Vec<Value> = names.iter().chain(names.iter()).map(|n| Value::Text(n.to_string())).collect();
    Ok(db.query(&sql, &params).await?.first().and_then(|r| r.int("id")))
}

/// Creates the shop's address as supplier, with its search page as web
/// address (`<BESTELLNR>` is replaced by the order number, as in EleLa).
pub async fn create_supplier(db: &Db, actor: &Actor, shop: &str) -> Result<i64> {
    let (name, firma, internet) = match shop {
        "digikey" => ("DigiKey", "DigiKey Electronics", "https://www.digikey.de/de/products/result?keywords=<BESTELLNR>"),
        "mouser" => ("Mouser", "Mouser Electronics", "https://www.mouser.de/c/?q=<BESTELLNR>"),
        _ => return Err(invalid(format!("Für {shop} legt ElagER keine Adresse an"))),
    };
    let d = crate::data! {"bezeichnung" => name, "firma" => firma, "internet" => internet, "lieferant" => 1};
    crate::domain::misc::generic_save(db, actor, "adr", None, d).await
}

/// A manufacturer address by name (`Bezeichnung` or `Firma`, case ignored;
/// manufacturers first).
async fn find_manufacturer(db: &Db, name: &str) -> Result<Option<i64>> {
    let usable = usable_adr(&*db.schema().await);
    let sql = format!("SELECT ID FROM adr WHERE (LOWER(Bezeichnung) = ? OR LOWER(COALESCE(Firma, '')) = ?){usable} ORDER BY COALESCE(Hersteller, 0) DESC, ID");
    let n = Value::Text(name.trim().to_lowercase());
    Ok(db.query(&sql, &[n.clone(), n]).await?.first().and_then(|r| r.int("id")))
}

/// Package names to look for: the supplier's name, the package/case and its
/// part before " (" ("0603 (1608 Metric)" → "0603").
fn package_candidates(p: &Product) -> Vec<String> {
    let mut c: Vec<String> = Vec::new();
    for s in [p.supplier_package.as_deref(), p.package.as_deref()].into_iter().flatten() {
        for x in [s.trim(), s.split(" (").next().unwrap_or("").trim(), s.split(',').next().unwrap_or("").trim()] {
            let x = x.to_lowercase();
            if !x.is_empty() && !c.contains(&x) {
                c.push(x);
            }
        }
    }
    c
}

/// A package (`gehause`) whose name, standard or manufacturer name equals a candidate.
async fn find_package(db: &Db, p: &Product) -> Result<Option<i64>> {
    let cands = package_candidates(p);
    if cands.is_empty() {
        return Ok(None);
    }
    let schema = db.schema().await;
    let deleted = if schema.has_col("gehause", "Geloescht") { " AND COALESCE(Geloescht, 0) = 0" } else { "" };
    drop(schema);
    for c in &cands {
        let sql = format!("SELECT ID FROM gehause WHERE (LOWER(Bezeichnung) = ? OR LOWER(COALESCE(Normbez, '')) = ? OR LOWER(COALESCE(Herstellerbez, '')) = ?){deleted} ORDER BY ID");
        let v = Value::Text(c.clone());
        if let Some(id) = db.query(&sql, &[v.clone(), v.clone(), v]).await?.first().and_then(|r| r.int("id")) {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Supplier offer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct OfferRequest {
    pub variant_id: i64,
    /// the shop's product number (DigiKey: of the packaging to order; Mouser: Mouser part number)
    pub order_no: String,
    /// pieces of the price break (default: the proposal)
    pub break_qty: Option<i64>,
    /// pieces per pack (default: the proposal)
    pub pack: Option<i64>,
    /// every break as an offer row of its own
    #[serde(default)]
    pub all_breaks: bool,
    /// an address of the user's choice instead of the shop's
    pub supplier_id: Option<i64>,
    /// create the shop's address when it is missing (the user confirmed it)
    #[serde(default)]
    pub create_supplier: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SavedOffer {
    pub id: i64,
    /// new row (false: an existing offer was updated)
    pub created: bool,
    #[serde(flatten)]
    pub values: OfferValues,
}

#[derive(Debug, Clone, Serialize)]
pub struct OfferResult {
    pub supplier_id: i64,
    pub supplier_created: bool,
    pub offers: Vec<SavedOffer>,
    pub currency: String,
    /// the shop's stock of the ordered packaging
    pub stock: Option<i64>,
}

/// Not marked deleted (EleLa `Geloescht`), for alias `a` of `bauteiladr`.
fn offer_alive(schema: &crate::db::Schema) -> &'static str {
    if schema.has_col("bauteiladr", "Geloescht") {
        " AND COALESCE(a.Geloescht, 0) = 0"
    } else {
        ""
    }
}

/// Stores offer values for a variant: updates the offer with the same
/// supplier, order number and break, else inserts one.
async fn save_offer(db: &Db, actor: &Actor, part_id: i64, variant_id: i64, supplier_id: i64, o: &OfferValues, note: Option<&str>) -> Result<SavedOffer> {
    let schema = db.schema().await;
    let alive = offer_alive(&schema);
    let wdatum = schema.has_col("bauteiladr", "WDatum");
    if let Some((_, max)) = crate::domain::misc::too_long(&schema, "bauteiladr", "bestellnr", &Value::Text(o.order_no.clone())) {
        return Err(invalid(format!("Bestellnummer {} ist länger als {max} Zeichen", o.order_no)));
    }
    drop(schema);
    let existing = db
        .query(
            &format!("SELECT a.ID FROM bauteiladr a WHERE a.BauteilVariante_ID = ? AND a.Adr_ID = ? AND LOWER(a.BestellNr) = ? AND (CASE WHEN COALESCE(a.EPMenge, 0) <= 0 THEN 1 ELSE a.EPMenge END) = ? AND ABS((CASE WHEN COALESCE(a.VPEMenge, 0) <= 0 THEN 1 ELSE a.VPEMenge END) - ?) < 0.001{alive} ORDER BY a.ID"),
            &[Value::Int(variant_id), Value::Int(supplier_id), Value::Text(o.order_no.to_lowercase()), Value::Int(o.epmenge), Value::Float(o.vpemenge)],
        )
        .await?
        .first()
        .and_then(|r| r.int("id"));
    let mut d = crate::data! {"epreis" => o.epreis, "vpemenge" => o.vpemenge};
    if wdatum {
        d.insert("wdatum".into(), Value::Date(crate::domain::today()));
    }
    match existing {
        Some(id) => {
            crate::domain::parts::upsert_supplier(db, actor, Some(id), d).await?;
            Ok(SavedOffer { id, created: false, values: o.clone() })
        }
        None => {
            d.insert("bauteil_id".into(), Value::Int(part_id));
            d.insert("bauteilvariante_id".into(), Value::Int(variant_id));
            d.insert("adr_id".into(), Value::Int(supplier_id));
            d.insert("bestellnr".into(), Value::Text(o.order_no.clone()));
            d.insert("epmenge".into(), Value::Int(o.epmenge));
            if let Some(n) = note {
                d.insert("bemerkung".into(), Value::Text(n.to_string()));
            }
            let id = crate::domain::parts::upsert_supplier(db, actor, None, d).await?;
            Ok(SavedOffer { id, created: true, values: o.clone() })
        }
    }
}

/// Creates (or updates) the supplier offer of a variant from the shop's product.
pub async fn create_offer<C: ShopClient>(db: &Db, actor: &Actor, client: &C, req: &OfferRequest) -> Result<OfferResult> {
    let v = crate::db::crud::get(db, "bauteilvariante", req.variant_id).await?.ok_or_else(|| not_found(format!("Variante #{} nicht gefunden", req.variant_id)))?;
    let part_id = v.int("bauteil_id").ok_or_else(|| not_found(format!("Variante #{} ohne Bauteil", req.variant_id)))?;
    let shop = client.name();
    let product = client.details(&req.order_no, false).await?;
    euro_only(shop, &product)?;
    let var = variation(&product, &req.order_no)
        .or_else(|| default_variation(&product))
        .ok_or_else(|| invalid(format!("{shop} nennt für {} keine bestellbare Verpackung mit Preisen", product.mpn)))?;
    // the proposal only for the packaging it was made for
    let sugg = product.suggestion.as_ref().filter(|s| s.order_no.eq_ignore_ascii_case(&var.order_no));
    let pack = req.pack.or(sugg.map(|s| s.pack)).unwrap_or(1);
    let values = if req.all_breaks {
        all_offer_values(var, pack)?
    } else {
        let qty = req.break_qty.or(sugg.map(|s| s.break_qty)).or(var.breaks.first().map(|b| b.qty)).ok_or_else(|| invalid(format!("{} hat keine Preisstaffeln", var.order_no)))?;
        vec![offer_values(var, qty, pack)?]
    };
    let (supplier_id, supplier_created) = match req.supplier_id {
        Some(id) => {
            if crate::db::crud::get(db, "adr", id).await?.is_none() {
                return Err(not_found(format!("Adresse #{id} nicht gefunden")));
            }
            (id, false)
        }
        None => match find_supplier(db, client.shop()).await? {
            Some(id) => (id, false),
            None if req.create_supplier => (create_supplier(db, actor, client.shop()).await?, true),
            None => return Err(SupplierMissing { shop }.into()),
        },
    };
    let note = product.product_url.as_deref().map(|u| format!("{shop}: {u}"));
    let mut offers = Vec::new();
    for o in &values {
        offers.push(save_offer(db, actor, part_id, req.variant_id, supplier_id, o, note.as_deref()).await?);
    }
    Ok(OfferResult { supplier_id, supplier_created, offers, currency: product.currency.clone(), stock: var.stock })
}

/// Offers are stored in euro only: EleLa has no currency column, a price in
/// dollars would be read as euro.
fn euro_only(shop: &str, p: &Product) -> Result<()> {
    // without prices there is nothing to store: the caller says so
    if p.currency.eq_ignore_ascii_case(OFFER_CURRENCY) || p.variations.iter().all(|v| v.breaks.is_empty()) {
        return Ok(());
    }
    Err(invalid(format!(
        "{shop} nennt die Preise von {} in {} – ElagER speichert Angebote nur in Euro (netto). Im {shop}-Konto Land und Währung auf Euro stellen (Handbuch „Händler-Schnittstellen“)",
        p.mpn,
        if p.currency.is_empty() { "unbekannter Währung" } else { p.currency.as_str() }
    )))
}

// ---------------------------------------------------------------------------
// Refresh
// ---------------------------------------------------------------------------

/// Which offers a refresh checks.
#[derive(Debug, Clone, Copy)]
pub enum Scope {
    All,
    Part(i64),
    Variant(i64),
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RefreshItem {
    pub offer_id: i64,
    pub variant_id: Option<i64>,
    pub order_no: String,
    pub old_price: Option<f64>,
    pub new_price: f64,
    /// the shop's stock of this packaging
    pub stock: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RefreshFailure {
    pub order_no: String,
    pub offer_ids: Vec<i64>,
    pub error: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RefreshReport {
    /// local time of the run
    pub at: String,
    /// offers checked
    pub checked: usize,
    /// offers whose price changed
    pub updated: usize,
    pub unchanged: usize,
    /// calls to the shop
    pub calls: u32,
    /// offers left for later (calls of the day used up)
    pub skipped: usize,
    pub failed: Vec<RefreshFailure>,
    pub items: Vec<RefreshItem>,
}

/// Refreshes price and date of the shop's offers in `scope` with at most
/// `max_calls` calls (one per order number, asked fresh); stops when the day's
/// calls are used up.
pub async fn refresh<C: ShopClient>(db: &Db, actor: &Actor, client: &C, scope: Scope, max_calls: u32) -> Result<RefreshReport> {
    let mut r = RefreshReport { at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(), ..Default::default() };
    let shop = client.name();
    let Some(supplier) = find_supplier(db, client.shop()).await? else {
        return Err(not_found(format!("Keine Adresse „{shop}“ – es gibt noch keine {shop}-Angebote zum Abgleichen")));
    };
    let schema = db.schema().await;
    let alive = offer_alive(&schema);
    let wdatum = schema.has_col("bauteiladr", "WDatum");
    let per_m = if schema.has_col("bauteiladr", "EPreisM") && schema.has_col("bauteiladr", "MengeEP") { ", a.EPreisM, a.MengeEP" } else { "" };
    drop(schema);
    let (cond, mut params) = match scope {
        Scope::All => (String::new(), vec![]),
        Scope::Part(id) => (" AND a.Bauteil_ID = ?".to_string(), vec![Value::Int(id)]),
        Scope::Variant(id) => (" AND a.BauteilVariante_ID = ?".to_string(), vec![Value::Int(id)]),
    };
    params.insert(0, Value::Int(supplier));
    // the longest unchecked first: a run that stops at its limit continues
    // with the rest next time
    let order = if wdatum { "a.WDatum IS NOT NULL, a.WDatum, " } else { "" };
    let rows = db
        .query(
            &format!("SELECT a.ID, a.BauteilVariante_ID, a.BestellNr, a.EPreis, a.VPEMenge, a.EPMenge{per_m} FROM bauteiladr a WHERE a.Adr_ID = ? AND a.BestellNr IS NOT NULL AND a.BestellNr <> ''{cond}{alive} ORDER BY {order}a.BestellNr, a.ID"),
            &params,
        )
        .await?;
    // one call per order number
    let mut groups: Vec<(String, Vec<crate::db::Row>)> = Vec::new();
    for row in rows {
        let nr = row.text("bestellnr").unwrap_or_default().trim().to_string();
        match groups.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&nr)) {
            Some((_, g)) => g.push(row),
            None => groups.push((nr, vec![row])),
        }
    }
    let mut stop = false;
    for (nr, offers) in groups {
        if stop || r.calls >= max_calls || client.calls_left().await == 0 {
            r.skipped += offers.len();
            stop = true;
            continue;
        }
        r.calls += 1;
        let product = match client.details(&nr, true).await {
            Ok(p) => p,
            Err(e) => {
                if matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Busy(_))) {
                    stop = true;
                }
                r.failed.push(RefreshFailure { order_no: nr.clone(), offer_ids: offers.iter().filter_map(|o| o.int("id")).collect(), error: format!("{e:#}") });
                continue;
            }
        };
        if let Err(e) = euro_only(shop, &product) {
            r.failed.push(RefreshFailure { order_no: nr.clone(), offer_ids: offers.iter().filter_map(|o| o.int("id")).collect(), error: e.to_string() });
            continue;
        }
        let Some(var) = variation(&product, &nr) else {
            r.failed.push(RefreshFailure { order_no: nr.clone(), offer_ids: offers.iter().filter_map(|o| o.int("id")).collect(), error: format!("Bestellnummer {nr} nicht mehr bei {shop} gelistet") });
            continue;
        };
        for o in offers {
            let Some(id) = o.int("id") else { continue };
            r.checked += 1;
            let vpe = o.float("vpemenge").filter(|v| *v > 0.0).unwrap_or(1.0);
            let pieces = (o.float("epmenge").filter(|v| *v > 0.0).unwrap_or(1.0) * vpe).round() as i64;
            let Some(unit) = unit_price_at(var, pieces) else {
                let error = match var.breaks.first() {
                    Some(b) => format!("{shop} verkauft {nr} erst ab {} Stück, das Angebot gilt für {pieces}", b.qty),
                    None => format!("{shop} nennt keinen Preis"),
                };
                r.failed.push(RefreshFailure { order_no: nr.clone(), offer_ids: vec![id], error });
                continue;
            };
            let new_price = (unit * vpe * 100_000.0).round() / 100_000.0;
            let old = o.float("epreis");
            let changed = old.is_none_or(|p| (p - new_price).abs() > 1e-9);
            let mut d = crate::db::crud::Data::new();
            if changed {
                d.insert("epreis".into(), Value::Float(new_price));
                // EleLa's price per `MengeEP` pieces follows, else it would
                // bring the old price back on the next edit
                if let Some(m) = o.float("mengeep").filter(|m| *m > 0.0) {
                    if o.get("epreism").is_some_and(|v| !matches!(v, Value::Null)) {
                        d.insert("epreism".into(), Value::Float((new_price * m * 100_000.0).round() / 100_000.0));
                    }
                }
            }
            if wdatum {
                d.insert("wdatum".into(), Value::Date(crate::domain::today()));
            }
            if !d.is_empty() {
                crate::domain::parts::upsert_supplier(db, actor, Some(id), d).await?;
            }
            if changed {
                r.updated += 1;
            } else {
                r.unchanged += 1;
            }
            r.items.push(RefreshItem { offer_id: id, variant_id: o.int("bauteilvariante_id"), order_no: nr.clone(), old_price: old, new_price, stock: var.stock });
        }
    }
    if matches!(scope, Scope::All) {
        client.remember_refresh(&r).await;
    }
    Ok(r)
}

// ---------------------------------------------------------------------------
// Data of a new part
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
pub struct AdoptRequest {
    pub part_id: i64,
    /// the shop's product number (or manufacturer part number)
    pub order_no: String,
    /// create a variant (manufacturer, part number, package, SMD)
    #[serde(default)]
    pub create_variant: bool,
    /// an existing variant for datasheet and picture (else the part)
    pub variant_id: Option<i64>,
    #[serde(default)]
    pub datasheet: bool,
    #[serde(default)]
    pub photo: bool,
    /// create the manufacturer's address when it is missing
    #[serde(default)]
    pub create_manufacturer: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct AdoptReport {
    pub variant_id: Option<i64>,
    pub variant_created: bool,
    pub manufacturer_id: Option<i64>,
    pub manufacturer_created: bool,
    pub package_id: Option<i64>,
    pub datasheet_id: Option<i64>,
    pub photo_id: Option<i64>,
    /// what could not be taken over (the rest was)
    pub warnings: Vec<String>,
}

/// Time limit of the picture download.
const PHOTO_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Takes the shop's data over into part `part_id`: optionally a new variant,
/// the datasheet (as file) and the product picture. What fails is reported,
/// the rest is kept.
pub async fn adopt<C: ShopClient>(db: &Db, actor: &Actor, client: &C, req: &AdoptRequest) -> Result<AdoptReport> {
    if crate::db::crud::get(db, "bauteil", req.part_id).await?.is_none() {
        return Err(not_found(format!("Bauteil #{} nicht gefunden", req.part_id)));
    }
    if let Some(vid) = req.variant_id {
        let v = crate::db::crud::get(db, "bauteilvariante", vid).await?.ok_or_else(|| not_found(format!("Variante #{vid} nicht gefunden")))?;
        if v.int("bauteil_id") != Some(req.part_id) {
            return Err(invalid(format!("Variante #{vid} gehört nicht zu Bauteil #{}", req.part_id)));
        }
    }
    let shop = client.name();
    let p = client.details(&req.order_no, false).await?;
    let mut r = AdoptReport { variant_id: req.variant_id, ..Default::default() };
    if req.create_variant && req.variant_id.is_none() {
        adopt_variant(db, actor, req, &p, &mut r).await?;
    }
    let (kind, owner_id) = match r.variant_id {
        Some(v) => ("variant", v),
        None => ("part", req.part_id),
    };
    if req.datasheet {
        match &p.datasheet_url {
            None => r.warnings.push(format!("{shop} nennt kein Datenblatt")),
            Some(url) => match adopt_datasheet(db, actor, kind, owner_id, url, &p, shop).await {
                Ok(id) => r.datasheet_id = Some(id),
                Err(e) => r.warnings.push(format!("Datenblatt nicht übernommen: {:#}", crate::db::user_error(e))),
            },
        }
    }
    if req.photo {
        match &p.photo_url {
            None => r.warnings.push(format!("{shop} nennt kein Produktbild")),
            Some(url) => match adopt_photo(db, actor, kind, owner_id, url, &p).await {
                Ok(id) => r.photo_id = Some(id),
                Err(e) => r.warnings.push(format!("Produktbild nicht übernommen: {:#}", crate::db::user_error(e))),
            },
        }
    }
    Ok(r)
}

async fn adopt_variant(db: &Db, actor: &Actor, req: &AdoptRequest, p: &Product, r: &mut AdoptReport) -> Result<()> {
    let schema = db.schema().await;
    let mut mpn = Value::Text(p.mpn.clone());
    if let Some((_, max)) = crate::domain::misc::too_long(&schema, "bauteilvariante", "artikelnr", &mpn) {
        r.warnings.push(format!("Herstellernummer {} auf {max} Zeichen gekürzt", p.mpn));
        mpn = Value::Text(p.mpn.chars().take(max).collect());
    }
    drop(schema);
    // the same part number at this part: take that variant
    let same = db
        .query("SELECT ID FROM bauteilvariante WHERE Bauteil_ID = ? AND LOWER(ArtikelNr) = ? ORDER BY ID", &[Value::Int(req.part_id), Value::Text(mpn.to_text().unwrap_or_default().to_lowercase())])
        .await?
        .first()
        .and_then(|x| x.int("id"));
    if let Some(id) = same {
        r.variant_id = Some(id);
        r.warnings.push(format!("Variante mit Herstellernummer {} gibt es schon (#{id}) – keine neue angelegt", p.mpn));
        return Ok(());
    }
    let mut d = crate::data! {"bauteil_id" => req.part_id, "artikelnr" => mpn};
    if let Some(name) = p.manufacturer.as_deref().filter(|n| !n.trim().is_empty()) {
        match find_manufacturer(db, name).await? {
            Some(id) => r.manufacturer_id = Some(id),
            None if req.create_manufacturer => {
                let n: String = name.trim().chars().take(100).collect();
                let id = crate::domain::misc::generic_save(db, actor, "adr", None, crate::data! {"bezeichnung" => n, "hersteller" => 1}).await?;
                r.manufacturer_id = Some(id);
                r.manufacturer_created = true;
            }
            None => r.warnings.push(format!("Hersteller „{name}“ nicht in den Adressen – Variante ohne Hersteller angelegt")),
        }
    }
    if let Some(id) = r.manufacturer_id {
        d.insert("adr_id".into(), Value::Int(id));
    }
    match find_package(db, p).await? {
        Some(id) => {
            r.package_id = Some(id);
            d.insert("gehause_id".into(), Value::Int(id));
        }
        None => {
            if let Some(name) = p.supplier_package.as_deref().or(p.package.as_deref()) {
                r.warnings.push(format!("Gehäuse „{name}“ nicht gefunden – bitte in der Variante wählen"));
            }
        }
    }
    if let Some(smd) = p.smd {
        d.insert("smd".into(), Value::Int(smd as i64));
    }
    let id = crate::domain::parts::create_variant(db, actor, d).await?;
    r.variant_id = Some(id);
    r.variant_created = true;
    Ok(())
}

async fn adopt_datasheet(db: &Db, actor: &Actor, kind: &str, id: i64, url: &str, p: &Product, shop: &str) -> Result<i64> {
    use crate::domain::datasheets;
    if !datasheets::available(&*db.schema().await) {
        return Err(invalid("Datenblätter brauchen die ElagER-Erweiterung (v11)"));
    }
    let owner = if kind == "variant" { datasheets::Owner::Variant(id) } else { datasheets::Owner::Part(id) };
    let _slot = crate::api::UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    // never an internal address: the address comes from the shop's answer
    let f = datasheets::fetch(url, datasheets::MAX_BYTES, datasheets::FETCH_TIMEOUT, false).await?;
    datasheets::add_fetched(db, actor, owner, f, Some(format!("Datenblatt {}", p.mpn)), Some(format!("von {shop} übernommen"))).await
}

async fn adopt_photo(db: &Db, actor: &Actor, kind: &str, id: i64, url: &str, p: &Product) -> Result<i64> {
    use crate::domain::photos;
    let u = crate::httpc::download_url(url).map_err(|e| invalid(e.to_string()))?;
    let _slot = crate::api::UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let d = crate::httpc::download(u.as_str(), photos::MAX_BYTES, crate::httpc::Opts::timeout(PHOTO_TIMEOUT), false).await.map_err(|e| {
        if e.downcast_ref::<crate::httpc::Internal>().is_some() {
            DomainError::Forbidden(e.to_string()).into()
        } else {
            invalid(format!("Download fehlgeschlagen: {e:#}"))
        }
    })?;
    let file = url::Url::parse(&d.url).ok().and_then(|u| u.path_segments().and_then(|mut s| s.next_back().map(str::to_string))).filter(|s| !s.is_empty());
    photos::add(db, actor, kind, id, photos::NewPhoto { bytes: d.bytes, name: Some(p.mpn.chars().take(100).collect()), file, main: None }).await
}
