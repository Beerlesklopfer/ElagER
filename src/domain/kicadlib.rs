// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The stock as a KiCad HTTP library (KiCad 8+, read-only): categories and
//! parts as KiCad's symbol chooser shows them.
//!
//! - **Category** = an ElageR part category (`tree_typ`); its name is the
//!   path in the category tree (`Transistor / N-Mosfet`). Only categories with
//!   at least one listed part appear.
//! - **Part** = a *variant* (`bauteilvariante`), not the part: EleLa keeps the
//!   schematic symbol at the variant (`Library` + `LibraryRef`) and the
//!   footprint at the variant's package (`gehause.LibraryRef`, slot `F1`), and
//!   stock, manufacturer and article number are per variant too. A variant
//!   without its own symbol takes the part's (`bauteil.Library` +
//!   `LibraryRef`), if that is set.
//! - Only variants with a full symbol id (`Library:Symbol`) are listed; the
//!   others are counted ([`Categories::skipped`]) and left out. Variants or
//!   parts marked deleted by EleLa (`Geloescht = 1`) never appear.
//! - Variants with status "verschrottet" (6) or "gesperrt" (7, see
//!   [`super::codes::VARIANTE_STATUS`]) are hidden.
//! - **Fields:** KiCad copies them into the schematic for good, so by default
//!   only what describes the part goes out (value, footprint, a web datasheet,
//!   description, manufacturer, article number, the code `EL-V<ID>`). Stock,
//!   places, supplier and order number, the link into ElageR (with host) and
//!   the datasheet stored in ElageR are internals: only with `[KiCad]
//!   HttpIntern=1` in the ElageR.ini ([`Links::internal`]).
//! - Every list is a fixed number of queries (variants, places, suppliers,
//!   datasheets), whatever the number of parts: KiCad asks often.

use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use indexmap::IndexMap;
use serde::Serialize;
use std::collections::HashMap;

/// Most storage places named in the field `Lagerort`; the rest is counted.
const MAX_PLACES: usize = 5;

/// Field names in KiCad (stay German: they end up in schematics and BOMs).
pub const F_STOCK: &str = "Lagerbestand";
pub const F_PLACE: &str = "Lagerort";
pub const F_MAKER: &str = "Hersteller";
pub const F_MPN: &str = "Artikelnummer";
pub const F_SUPPLIER: &str = "Lieferant";
pub const F_ORDER_NO: &str = "Bestellnummer";
pub const F_CODE: &str = "ElageR";
pub const F_LINK: &str = "ElageR-Link";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub description: String,
}

/// The categories and how many variants were left out for lack of a symbol.
#[derive(Debug, Clone)]
pub struct Categories {
    pub list: Vec<Category>,
    pub skipped: usize,
}

/// One field of a part: value and whether KiCad shows it on the schematic.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub value: String,
    pub visible: bool,
}

/// A variant as a KiCad library part.
#[derive(Debug, Clone)]
pub struct LibPart {
    pub id: String,
    pub name: String,
    pub description: String,
    pub keywords: String,
    pub symbol: String,
    /// in the order KiCad shows them
    pub fields: IndexMap<String, Field>,
}

/// Addresses the fields point at: `base` is the server as KiCad reached it
/// (`http://host:port`), empty when unknown (then links are relative).
#[derive(Debug, Clone, Default)]
pub struct Links {
    pub base: String,
    /// also send the internal fields (stock, places, supplier, link, stored datasheet)
    pub internal: bool,
}

/// `bauteilvariante.Status` values that are never listed: 6 verschrottet,
/// 7 gesperrt (codes as in [`super::codes::VARIANTE_STATUS`]).
pub const HIDDEN_STATUS: [i64; 2] = [6, super::codes::VARIANTE_GESPERRT];

/// What a column list needs to know about the database (older EleLa versions
/// may lack a column).
struct Cols {
    /// condition: variant and part not marked deleted
    alive: String,
    /// the part's own symbol columns, or NULLs
    part_symbol: &'static str,
    supplier_alive: &'static str,
    datasheets: bool,
}

async fn cols(db: &Db) -> Cols {
    let s = db.schema().await;
    let mut alive = Vec::new();
    if s.has_col("bauteilvariante", "Geloescht") {
        alive.push("COALESCE(v.Geloescht, 0) = 0".to_string());
    }
    if s.has_col("bauteil", "Geloescht") {
        alive.push("COALESCE(b.Geloescht, 0) = 0".to_string());
    }
    if s.has_col("bauteilvariante", "Status") {
        let hidden = HIDDEN_STATUS.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", ");
        alive.push(format!("COALESCE(v.Status, 0) NOT IN ({hidden})"));
    }
    Cols {
        alive: if alive.is_empty() { "1 = 1".into() } else { alive.join(" AND ") },
        part_symbol: if s.has_col("bauteil", "LibraryRef") && s.has_col("bauteil", "Library") {
            "b.Library AS b_library, b.LibraryRef AS b_libraryref"
        } else {
            "NULL AS b_library, NULL AS b_libraryref"
        },
        supplier_alive: if s.has_col("bauteiladr", "Geloescht") { " AND COALESCE(a.Geloescht, 0) = 0" } else { "" },
        datasheets: super::datasheets::available(&s),
    }
}

/// The KiCad symbol id of a variant row (`Library:Symbol`): the variant's own,
/// else the part's; None when neither gives a library and a symbol name.
pub fn symbol_id(r: &Row) -> Option<String> {
    let own = qualified(r.text("library"), r.text("libraryref"));
    match own {
        Some(s) => Some(s),
        // the part's symbol only when the variant names none at all
        None if blank(r.text("libraryref")) => qualified(r.text("b_library"), r.text("b_libraryref")),
        None => None,
    }
}

fn blank(s: Option<String>) -> bool {
    s.map(|s| s.trim().is_empty()).unwrap_or(true)
}

/// `Library` + `LibraryRef` → `Library:Symbol`. A `LibraryRef` that already
/// holds `Library:Symbol` counts as it is (as the CAD view reads it).
fn qualified(library: Option<String>, reference: Option<String>) -> Option<String> {
    let reference = reference.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())?;
    let library = library.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let full = match library {
        Some(l) if !reference.contains(':') => format!("{l}:{reference}"),
        _ => reference,
    };
    let (l, n) = full.split_once(':')?;
    (!l.trim().is_empty() && !n.trim().is_empty() && !n.contains(':')).then_some(full)
}

/// Condition for "has a symbol at all" (fine filter: [`symbol_id`]).
fn has_symbol_sql(c: &Cols) -> String {
    let part = if c.part_symbol.starts_with("NULL") { "" } else { " OR COALESCE(TRIM(b.LibraryRef), '') <> ''" };
    format!("(COALESCE(TRIM(v.LibraryRef), '') <> ''{part})")
}

/// `Transistor / N-Mosfet` for every category (cycles and over-deep trees cut).
async fn category_paths(db: &Db) -> Result<HashMap<i64, String>> {
    let rows = db.query("SELECT ID, ID_ID, Bezeichnung FROM tree_typ", &[]).await?;
    let nodes: HashMap<i64, (Option<i64>, String)> =
        rows.iter().filter_map(|r| Some((r.int("id")?, (r.int("id_id"), r.text("bezeichnung").unwrap_or_default().trim().to_string())))).collect();
    let mut out = HashMap::new();
    for (&id, _) in &nodes {
        let mut names = Vec::new();
        let mut cur = Some(id);
        while let Some(c) = cur {
            if names.len() >= 16 {
                break;
            }
            let Some((parent, name)) = nodes.get(&c) else { break };
            names.push(name.clone());
            cur = parent.filter(|p| *p != c && *p != 0);
        }
        names.reverse();
        out.insert(id, clean_name(&names.join(" / ")));
    }
    Ok(out)
}

/// A name KiCad can use: no `:` (it splits library ids there), no control
/// characters, trimmed.
pub fn clean_name(s: &str) -> String {
    let s: String = s.chars().map(|c| if c == ':' { '-' } else if c.is_control() { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The categories that have at least one listed variant.
pub async fn categories(db: &Db) -> Result<Categories> {
    let c = cols(db).await;
    let rows = db
        .query(
            &format!(
                "SELECT b.tree_typ_ID AS typ, v.Library, v.LibraryRef, {} FROM bauteilvariante v JOIN bauteil b ON b.ID = v.Bauteil_ID \
                 WHERE {} AND {}",
                c.part_symbol,
                c.alive,
                has_symbol_sql(&c)
            ),
            &[],
        )
        .await?;
    let total = db.scalar(&format!("SELECT COUNT(*) FROM bauteilvariante v JOIN bauteil b ON b.ID = v.Bauteil_ID WHERE {}", c.alive), &[]).await?.as_i64().unwrap_or(0);
    let mut count: HashMap<i64, usize> = HashMap::new();
    for r in &rows {
        if let (Some(t), Some(_)) = (r.int("typ"), symbol_id(r)) {
            *count.entry(t).or_default() += 1;
        }
    }
    let listed: usize = count.values().sum();
    let paths = category_paths(db).await?;
    let mut list: Vec<Category> = count
        .iter()
        .map(|(id, n)| {
            let name = paths.get(id).cloned().filter(|s| !s.is_empty()).unwrap_or_else(|| format!("Kategorie {id}"));
            Category { id: id.to_string(), description: format!("{name} – {n} Variante(n) mit KiCad-Symbol"), name }
        })
        .collect();
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
    Ok(Categories { list, skipped: (total.max(0) as usize).saturating_sub(listed) })
}

/// The listed variants of category `typ_id`, and how many of it were skipped.
pub async fn parts_in_category(db: &Db, typ_id: i64, links: &Links) -> Result<(Vec<LibPart>, usize)> {
    load(db, "b.tree_typ_ID = ?", &[Value::Int(typ_id)], links).await
}

/// One listed variant (None: unknown, deleted or without symbol).
pub async fn part(db: &Db, variant_id: i64, links: &Links) -> Result<Option<LibPart>> {
    Ok(load(db, "v.ID = ?", &[Value::Int(variant_id)], links).await?.0.into_iter().next())
}

/// Pieces as text: whole numbers without decimals (`12`, `2.5`).
pub fn pieces(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let s = format!("{n:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// `Sorter 5/27h, Kiste 22` – the places of a variant, short: those with
/// stock, or (none with stock) every place it has; at most [`MAX_PLACES`].
pub fn place_list(places: &[(String, String, f64)]) -> String {
    let stocked: Vec<&(String, String, f64)> = places.iter().filter(|p| p.2 > 0.0).collect();
    let shown: Vec<&(String, String, f64)> = if stocked.is_empty() { places.iter().collect() } else { stocked };
    let mut names: Vec<String> = Vec::new();
    for (kiste, fach, _) in &shown {
        let n = match (kiste.trim(), fach.trim()) {
            ("", "") => continue,
            (k, "") => k.to_string(),
            ("", f) => format!("Fach {f}"),
            (k, f) => format!("{k}/{f}"),
        };
        if !names.contains(&n) {
            names.push(n);
        }
    }
    let more = names.len().saturating_sub(MAX_PLACES);
    names.truncate(MAX_PLACES);
    let mut s = names.join(", ");
    if more > 0 {
        s.push_str(&format!(" (+{more})"));
    }
    s
}

async fn load(db: &Db, where_sql: &str, params: &[Value], links: &Links) -> Result<(Vec<LibPart>, usize)> {
    let c = cols(db).await;
    // the variants asked for, as a subquery for the other lists (no IN lists, no N+1)
    let ids = format!("SELECT v.ID FROM bauteilvariante v JOIN bauteil b ON b.ID = v.Bauteil_ID WHERE {where_sql} AND {}", c.alive);
    let rows = db
        .query(
            &format!(
                "SELECT v.ID, v.Bauteil_ID, v.Bezeichnung, v.ArtikelNr, v.Library, v.LibraryRef, {}, \
                 b.Bezeichnung AS bauteil, b.Beschreibung AS beschreibung, \
                 g.Bezeichnung AS gehause, g.LibraryRef AS footprints, h.Bezeichnung AS hersteller, \
                 (SELECT COALESCE(SUM(k.Menge), 0) FROM bauteilkiste k WHERE k.BauteilVariante_ID = v.ID) AS menge \
                 FROM bauteilvariante v JOIN bauteil b ON b.ID = v.Bauteil_ID \
                 LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
                 LEFT JOIN adr h ON h.ID = v.Adr_ID \
                 WHERE {where_sql} AND {} AND {} \
                 ORDER BY b.Bezeichnung, v.Bezeichnung, v.ID",
                c.part_symbol,
                c.alive,
                has_symbol_sql(&c)
            ),
            params,
        )
        .await?;
    let total = db.scalar(&format!("SELECT COUNT(*) FROM ({ids}) n"), params).await?.as_i64().unwrap_or(0).max(0) as usize;
    let rows: Vec<(Row, String)> = rows.into_iter().filter_map(|r| symbol_id(&r).map(|s| (r, s))).collect();
    let skipped = total.saturating_sub(rows.len());
    if rows.is_empty() {
        return Ok((vec![], skipped));
    }
    // storage places: box and compartment with their stock
    let mut places: HashMap<i64, Vec<(String, String, f64)>> = HashMap::new();
    let mut suppliers: HashMap<i64, (String, String)> = HashMap::new();
    if links.internal {
    for r in db
        .query(
            &format!(
                "SELECT k.BauteilVariante_ID AS vid, x.Bezeichnung AS kiste, k.Lagernr, k.Menge FROM bauteilkiste k \
                 LEFT JOIN kiste x ON x.ID = k.Kiste_ID WHERE k.BauteilVariante_ID IN ({ids}) ORDER BY x.Bezeichnung, k.Lagernr, k.ID"
            ),
            params,
        )
        .await?
    {
        if let Some(v) = r.int("vid") {
            places.entry(v).or_default().push((r.text("kiste").unwrap_or_default(), r.text("lagernr").unwrap_or_default(), r.float("menge").unwrap_or(0.0)));
        }
    }
    // the first supplier offer with an order number (by supplier name, smallest quantity tier)
    for r in db
        .query(
            &format!(
                "SELECT a.BauteilVariante_ID AS vid, l.Bezeichnung AS lieferant, a.BestellNr FROM bauteiladr a LEFT JOIN adr l ON l.ID = a.Adr_ID \
                 WHERE a.BauteilVariante_ID IN ({ids}){} ORDER BY a.BauteilVariante_ID, l.Bezeichnung, a.EPMenge, a.ID",
                c.supplier_alive
            ),
            params,
        )
        .await?
    {
        let (Some(v), Some(nr)) = (r.int("vid"), r.text("bestellnr").filter(|s| !s.trim().is_empty())) else { continue };
        suppliers.entry(v).or_insert_with(|| (r.text("lieferant").unwrap_or_default().trim().to_string(), nr.trim().to_string()));
    }
    }
    let datasheets = if c.datasheets { datasheet_urls(db, &ids, params, links).await? } else { Default::default() };
    let parts = rows
        .into_iter()
        .map(|(r, symbol)| {
            let id = r.int("id").unwrap_or_default();
            let part_id = r.int("bauteil_id").unwrap_or_default();
            let bauteil = r.text("bauteil").unwrap_or_default().trim().to_string();
            let variante = r.text("bezeichnung").unwrap_or_default().trim().to_string();
            let gehause = r.text("gehause").unwrap_or_default().trim().to_string();
            let mpn = r.text("artikelnr").unwrap_or_default().trim().to_string();
            let maker = r.text("hersteller").unwrap_or_default().trim().to_string();
            // label: the variant's name if it says more than the part's, and the package
            let mut label = if !variante.is_empty() && !variante.eq_ignore_ascii_case(&bauteil) { variante.clone() } else { bauteil.clone() };
            if !gehause.is_empty() && !label.to_lowercase().contains(&gehause.to_lowercase()) {
                label = format!("{label} {gehause}");
            }
            let code = format!("EL-V{id}");
            let footprint = super::ecad::footprint_slots(r.get("footprints")).into_iter().next().map(|(_, f)| f).unwrap_or_default();
            let description = r
                .text("beschreibung")
                .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| label.clone());
            let description: String = description.chars().take(250).collect();
            let mut fields: IndexMap<String, Field> = IndexMap::new();
            let mut put = |k: &str, v: String, visible: bool| {
                fields.insert(k.to_string(), Field { value: v, visible });
            };
            put("value", if bauteil.is_empty() { label.clone() } else { bauteil.clone() }, true);
            put("footprint", footprint, false);
            put("datasheet", datasheets.get(&id).cloned().unwrap_or_default(), false);
            put("description", description.clone(), false);
            if !maker.is_empty() {
                put(F_MAKER, maker.clone(), false);
            }
            if !mpn.is_empty() {
                put(F_MPN, mpn.clone(), false);
            }
            put(F_CODE, code.clone(), false);
            // internals (off by default): KiCad keeps them in the schematic for good
            if links.internal {
                put(F_STOCK, pieces(r.float("menge").unwrap_or(0.0)), false);
                put(F_PLACE, places.get(&id).map(|p| place_list(p)).unwrap_or_default(), false);
                if let Some((l, nr)) = suppliers.get(&id) {
                    if !l.is_empty() {
                        put(F_SUPPLIER, l.clone(), false);
                    }
                    put(F_ORDER_NO, nr.clone(), false);
                }
                put(F_LINK, format!("{}/#/parts/{part_id}", links.base), false);
            }
            let keywords = [mpn.as_str(), maker.as_str(), gehause.as_str(), code.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" ");
            LibPart {
                id: id.to_string(),
                // the code keeps names unique in a category (two variants may share a label)
                name: clean_name(&format!("{label} ({code})")),
                description,
                keywords,
                symbol,
                fields,
            }
        })
        .collect();
    Ok((parts, skipped))
}

/// The datasheet address per variant: a file stored in ElageR (served by
/// `/api/datasheets/{id}/file`, only with [`Links::internal`]) before a web
/// link, the variant's own before the part's.
async fn datasheet_urls(db: &Db, ids: &str, params: &[Value], links: &Links) -> Result<HashMap<i64, String>> {
    let table = super::datasheets::TABLE;
    let live = super::datasheets::LIVE;
    let mut p: Vec<Value> = params.to_vec();
    p.extend_from_slice(params);
    let rows = db
        .query(
            &format!(
                "SELECT d.ID, d.Variante_ID, d.Bauteil_ID, d.Dateiname, d.Url, w.ID AS vid FROM {table} d \
                 JOIN bauteilvariante w ON (w.ID = d.Variante_ID AND w.ID IN ({ids})) \
                 OR (d.Variante_ID IS NULL AND w.Bauteil_ID = d.Bauteil_ID AND w.ID IN ({ids})) \
                 WHERE {live} ORDER BY d.ID"
            ),
            &p,
        )
        .await?;
    // (rank, address) per variant: 0 own file, 1 part's file, 2 own link, 3 part's link
    let mut best: HashMap<i64, (u8, String)> = HashMap::new();
    for r in rows {
        let Some(vid) = r.int("vid") else { continue };
        let own = r.int("variante_id").is_some();
        let file = r.text("dateiname").is_some_and(|s| !s.trim().is_empty());
        // a web address: a link, or the source a stored file was downloaded from
        let web = r.text("url").map(|s| s.trim().to_string()).filter(|u| super::datasheets::is_url(u));
        let (rank, url) = match (file && links.internal, web) {
            (true, _) => (if own { 0 } else { 1 }, format!("{}/api/datasheets/{}/file", links.base, r.int("id").unwrap_or_default())),
            (false, Some(u)) => (if own { 2 } else { 3 }, u),
            (false, None) => continue,
        };
        match best.get(&vid) {
            Some((r0, _)) if *r0 <= rank => {}
            _ => {
                best.insert(vid, (rank, url));
            }
        }
    }
    Ok(best.into_iter().map(|(k, (_, u))| (k, u)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pairs: &[(&str, &str)]) -> Row {
        pairs.iter().map(|(k, v)| (k.to_string(), Value::Text(v.to_string()))).collect()
    }

    #[test]
    fn symbol_ids() {
        assert_eq!(symbol_id(&row(&[("library", "Device"), ("libraryref", "R")])).as_deref(), Some("Device:R"));
        assert_eq!(symbol_id(&row(&[("libraryref", "Device:R")])).as_deref(), Some("Device:R"));
        // a name without library is no usable symbol id
        assert_eq!(symbol_id(&row(&[("libraryref", "R")])), None);
        // the part's symbol when the variant names none
        assert_eq!(symbol_id(&row(&[("b_library", "Transistor_BJT"), ("b_libraryref", "BC547")])).as_deref(), Some("Transistor_BJT:BC547"));
        // the variant's own (even unusable) wins over the part's
        assert_eq!(symbol_id(&row(&[("libraryref", "R"), ("b_library", "Device"), ("b_libraryref", "R")])), None);
        assert_eq!(symbol_id(&row(&[("library", " "), ("libraryref", "  ")])), None);
    }

    #[test]
    fn places_and_pieces() {
        let p = vec![("Sorter 5".to_string(), "27h".to_string(), 10.0), ("Kiste 22".to_string(), String::new(), 0.0), ("Reserve".into(), "3".into(), 100.0)];
        assert_eq!(place_list(&p), "Sorter 5/27h, Reserve/3");
        assert_eq!(place_list(&[("Kiste 22".into(), String::new(), 0.0)]), "Kiste 22");
        let many: Vec<_> = (1..=7).map(|i| ("K".to_string(), i.to_string(), 1.0)).collect();
        assert_eq!(place_list(&many), "K/1, K/2, K/3, K/4, K/5 (+2)");
        assert_eq!(pieces(12.0), "12");
        assert_eq!(pieces(2.5), "2.5");
        assert_eq!(clean_name("Quarz 8:00\tMHz"), "Quarz 8-00 MHz");
    }
}
