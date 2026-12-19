// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Goods receipt (Wareneingang): the open order lines (`bestellen`, status
//! 0/1/2/4/5, not archived) of one delivery with a suggested storage place each.
//!
//! A delivery is the set of open lines with the same supplier order number
//! (`Auftrag`, e.g. Reichelt's `I-189846`), or all open lines of a supplier. It
//! opens by that number, by supplier, or by a scanned code (the number on a
//! delivery note or the order field of a bag label; a bag label of a part opens
//! the one delivery that part is open in).
//!
//! Place suggestion, best first:
//! 1. the line's own target place (`BauteilKiste_ID`), then other places of the
//!    same variant (never a reserve place: the reserve is filled by a split);
//! 2. a place of the same part (other variant): its box and compartment;
//! 3. a free compartment in a box whose contents share the part's category
//!    (`tree_typ`, then its parent category) or package, next to them.
//!
//! Everything here only reads. Booking goes through [`super::orders::receive`]
//! (weighted purchase price, split into the reserve store); a new place in a box
//! compartment is made there too (`Receive::lagernr`). Storage only, no ERP code.

use super::codes::BEST_EINZULAGERN_SET;
use super::fachraster::{self, Cell, Layout};
use super::scancode::{interpret, Meaning};
use super::{invalid, not_found};
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Suggestions given per line at most.
const MAX_SUGGESTIONS: usize = 5;
/// Boxes a free compartment is suggested from, per line.
const FREE_BOXES: usize = 2;

/// Which delivery: by supplier order number, by supplier, or by a scanned code.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Query {
    /// Supplier order number (`bestellen.Auftrag`), compared without case and outer blanks.
    #[serde(default)]
    pub order: Option<String>,
    /// Supplier (address id) the lines are ordered from (`UseLief12` chooses supplier 1 or 2).
    #[serde(default)]
    pub supplier_id: Option<i64>,
    /// With `supplier_id` and no `order`: only the supplier's lines without an order number.
    #[serde(default)]
    pub without_order: bool,
    /// A scanned code: a delivery note or order number, or the label of a bag.
    #[serde(default)]
    pub code: Option<String>,
}

/// An open delivery for the choice list.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Summary {
    pub order: Option<String>,
    pub supplier_id: Option<i64>,
    pub supplier: Option<String>,
    /// open lines
    pub lines: usize,
    /// latest status date of its lines (ordered or delivered), `YYYY-MM-DD`
    pub date: Option<String>,
}

/// Where a line's parts may go.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Suggestion {
    /// `order` (the line's own place), `variant` (a place of the variant), `part` (where
    /// another variant of the part lies: a new place there), `category` or `package`
    /// (a free compartment in a box holding parts of that category or package).
    pub kind: &'static str,
    /// The existing place (`bauteilkiste.ID`) to book onto; None: a new place in
    /// `box_id` at `compartment` (receive with `kiste_id` + `lagernr`).
    pub place_id: Option<i64>,
    pub box_id: Option<i64>,
    #[serde(rename = "box")]
    pub box_name: Option<String>,
    pub compartment: Option<String>,
    /// Stock on the existing place now.
    pub stock: Option<f64>,
    /// Maximum quantity of the existing place (reserve store): more goes into the reserve.
    pub max: Option<f64>,
    /// The existing place has a reserve place already (a split needs no reserve box).
    pub has_reserve: bool,
    /// „Allit Sorter 5 · Fach 27h“
    pub text: String,
    /// Why (German, shown as it is).
    pub reason: String,
}

/// One open order line of a delivery.
#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub id: i64,
    pub part_id: Option<i64>,
    pub variant_id: Option<i64>,
    /// Text of the line (`Bezeichnung`), else the part's name.
    pub name: String,
    pub part: Option<String>,
    pub variant: Option<String>,
    pub package: Option<String>,
    /// Manufacturer part number of the variant.
    pub mpn: Option<String>,
    /// The supplier's article number (`LiefN_BestellNr`).
    pub supplier_pn: Option<String>,
    pub supplier_id: Option<i64>,
    pub supplier: Option<String>,
    pub order: Option<String>,
    pub status: i64,
    /// Packs ordered, received so far and still open.
    pub ordered: f64,
    pub received: f64,
    pub open: f64,
    /// Pieces per pack (1 without).
    pub pack_size: f64,
    /// Pieces expected: open packs × pack size.
    pub pieces: f64,
    pub project: Option<String>,
    pub bauteil_foto_id: Option<i64>,
    pub variante_foto_id: Option<i64>,
    pub gehause_foto_id: Option<i64>,
    /// Booking needs a variant; a line without one is listed, not booked.
    pub receivable: bool,
    pub suggestions: Vec<Suggestion>,
}

/// A delivery with its open lines.
#[derive(Debug, Clone, Serialize)]
pub struct Delivery {
    pub order: Option<String>,
    pub supplier_id: Option<i64>,
    pub supplier: Option<String>,
    pub lines: Vec<Line>,
    /// Lines the scanned code (if any) names; the first is the one to put away now.
    pub matched: Vec<i64>,
    /// Quantity (pieces) printed on a scanned bag label.
    pub label_quantity: Option<f64>,
}

/// A code read during the put-away: the lines it names.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Match {
    pub line_ids: Vec<i64>,
    /// Quantity (pieces) printed on the label.
    pub label_quantity: Option<f64>,
    /// How: `variant` (Kanban card), `supplier_pn`, `mpn`, `lookup` (the code's parts in the inventory).
    pub how: Option<&'static str>,
}

// ---------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------

const LINE_SQL: &str = "SELECT o.*, b.Bezeichnung AS bauteil, b.tree_typ_ID AS typ, v.Bezeichnung AS variante, v.Gehause_ID AS gehause_id, \
     g.Bezeichnung AS gehause, v.ArtikelNr AS artikelnr, l1.Bezeichnung AS lieferant1, l2.Bezeichnung AS lieferant2, pr.Bezeichnung AS projekt, \
     b.Foto_ID AS bauteil_foto_id, v.Foto_ID AS variante_foto_id, g.Foto_ID AS gehause_foto_id \
     FROM bestellen o \
     LEFT JOIN bauteil b ON b.ID = o.Bauteil_ID \
     LEFT JOIN bauteilvariante v ON v.ID = o.BauteilVariante_ID \
     LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
     LEFT JOIN adr l1 ON l1.ID = o.Lief1_Adr_ID \
     LEFT JOIN adr l2 ON l2.ID = o.Lief2_Adr_ID \
     LEFT JOIN projekt pr ON pr.ID = o.Projekt_ID";

/// The supplier a line is ordered from (UseLief12 = 2: supplier 2).
const SUPPLIER_EXPR: &str = "(CASE WHEN o.UseLief12 = 2 THEN o.Lief2_Adr_ID ELSE o.Lief1_Adr_ID END)";

fn open_cond() -> String {
    format!("(o.Archiv = 0 OR o.Archiv IS NULL) AND o.Status IN {BEST_EINZULAGERN_SET}")
}

fn trimmed(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

async fn open_rows(db: &Db, extra: &str, params: Vec<Value>) -> Result<Vec<Row>> {
    db.query(&format!("{LINE_SQL} WHERE {} {extra} ORDER BY o.Auftrag, b.Bezeichnung, o.Bezeichnung, o.ID", open_cond()), &params).await
}

fn supplier_of(r: &Row) -> (Option<i64>, Option<String>, Option<String>, Option<f64>) {
    if r.int("uselief12") == Some(2) {
        (r.int("lief2_adr_id"), r.text("lieferant2"), r.text("lief2_bestellnr"), r.float("lief2_mengevpe"))
    } else {
        (r.int("lief1_adr_id"), r.text("lieferant1"), r.text("lief1_bestellnr"), r.float("lief1_mengevpe"))
    }
}

/// The open deliveries: one per supplier and order number (lines without a number
/// form one per supplier), the newest first.
pub async fn open_deliveries(db: &Db) -> Result<Vec<Summary>> {
    let rows = open_rows(db, "", vec![]).await?;
    let mut map: BTreeMap<(Option<i64>, String), (Summary, Vec<Row>)> = BTreeMap::new();
    for r in &rows {
        let (sid, sname, ..) = supplier_of(r);
        let order = trimmed(r.text("auftrag"));
        let date = r.text("sdatum").map(|d| d.chars().take(10).collect::<String>());
        let (s, group) = map
            .entry((sid, order.clone().unwrap_or_default().to_lowercase()))
            .or_insert_with(|| (Summary { order: None, supplier_id: sid, supplier: sname.clone(), lines: 0, date: None }, Vec::new()));
        s.lines += 1;
        if date > s.date {
            s.date = date;
        }
        group.push(r.clone());
    }
    let mut out: Vec<Summary> = map
        .into_values()
        .map(|(mut s, group)| {
            s.order = order_spelling(&group);
            s
        })
        .collect();
    out.sort_by(|a, b| b.date.cmp(&a.date).then(a.supplier.cmp(&b.supplier)).then(a.order.cmp(&b.order)));
    Ok(out)
}

/// The order number as most lines of a delivery write it (" i-189846 " on one line
/// does not rename the delivery); None without any.
fn order_spelling(rows: &[Row]) -> Option<String> {
    let mut spellings: Vec<(String, usize)> = Vec::new();
    for o in rows.iter().filter_map(|r| trimmed(r.text("auftrag"))) {
        match spellings.iter_mut().find(|(s, _)| *s == o) {
            Some(x) => x.1 += 1,
            None => spellings.push((o, 1)),
        }
    }
    spellings.iter().fold(None::<&(String, usize)>, |best, x| if best.is_none_or(|b| x.1 > b.1) { Some(x) } else { best }).map(|x| x.0.clone())
}

/// The rows of the delivery `q` names (without its code).
async fn delivery_rows(db: &Db, q: &Query) -> Result<Vec<Row>> {
    let mut extra = String::new();
    let mut p = Vec::new();
    match trimmed(q.order.clone()) {
        Some(order) => {
            extra.push_str(" AND LOWER(TRIM(o.Auftrag)) = ?");
            p.push(Value::Text(order.to_lowercase()));
        }
        None if q.without_order => extra.push_str(" AND (o.Auftrag IS NULL OR TRIM(o.Auftrag) = '')"),
        None if q.supplier_id.is_none() => return Err(invalid("Lieferung angeben: Auftragsnummer, Lieferant oder gescannten Code")),
        None => {}
    }
    if let Some(s) = q.supplier_id {
        extra.push_str(&format!(" AND {SUPPLIER_EXPR} = ?"));
        p.push(Value::Int(s));
    }
    open_rows(db, &extra, p).await
}

/// A delivery with its open lines and a suggested place for each.
pub async fn open(db: &Db, q: &Query) -> Result<Delivery> {
    let code = trimmed(q.code.clone());
    let (rows, matched, label_quantity) = match &code {
        None => (delivery_rows(db, q).await?, vec![], None),
        Some(c) => by_code(db, q, c).await?,
    };
    let lines = build_lines(db, &rows).await?;
    let first = rows.first();
    let (sid, sname, ..) = first.map(supplier_of).unwrap_or_default();
    let order = order_spelling(&rows);
    // a delivery by supplier only shows its name but no single order number
    let order = if trimmed(q.order.clone()).is_some() || code.is_some() { order } else { None };
    Ok(Delivery { order, supplier_id: sid.or(q.supplier_id), supplier: sname, lines, matched, label_quantity })
}

/// The delivery a code opens: an order number (delivery note, `K`/`on` of a label),
/// else the one delivery the code's part is open in.
async fn by_code(db: &Db, q: &Query, code: &str) -> Result<(Vec<Row>, Vec<i64>, Option<f64>)> {
    let meaning = interpret(code);
    let mut numbers: Vec<String> = Vec::new();
    match &meaning {
        Meaning::Label(l) => numbers.extend(l.order.clone()),
        Meaning::Plain { text } => numbers.push(text.clone()),
        _ => {}
    }
    for n in numbers {
        let q2 = Query { order: Some(n), supplier_id: q.supplier_id, ..Default::default() };
        let rows = delivery_rows(db, &q2).await?;
        if !rows.is_empty() {
            // a bag label also names its line
            let m = match &meaning {
                Meaning::Label(_) => match_rows(db, &rows, code).await?,
                _ => Match::default(),
            };
            return Ok((rows, m.line_ids, m.label_quantity));
        }
    }
    // a part's code: the open lines of that part, wherever they are
    let mut all = open_rows(db, "", vec![]).await?;
    if let Some(s) = q.supplier_id {
        all.retain(|r| supplier_of(r).0 == Some(s));
    }
    let m = match_rows(db, &all, code).await?;
    if m.line_ids.is_empty() {
        return Err(not_found(format!("Zu „{}“ gibt es keine offene Lieferung und keine offene Bestellposition", short(code))));
    }
    let hits: Vec<&Row> = all.iter().filter(|r| r.int("id").is_some_and(|i| m.line_ids.contains(&i))).collect();
    let key = |r: &Row| (supplier_of(r).0, trimmed(r.text("auftrag")).map(|s| s.to_lowercase()));
    let k0 = key(hits[0]);
    if hits.iter().any(|r| key(r) != k0) {
        let mut names: Vec<String> = hits
            .iter()
            .map(|r| format!("{} {}", supplier_of(r).1.unwrap_or_else(|| "—".into()), trimmed(r.text("auftrag")).unwrap_or_else(|| "ohne Auftragsnummer".into())))
            .collect();
        names.dedup();
        return Err(invalid(format!("„{}“ ist in mehreren Lieferungen offen: {} – bitte Lieferung wählen", short(code), names.join("; "))));
    }
    let rows: Vec<Row> = all.iter().filter(|r| key(r) == k0).cloned().collect();
    Ok((rows, m.line_ids, m.label_quantity))
}

/// A code shortened for messages (labels carry control characters and long payloads).
fn short(code: &str) -> String {
    let s: String = code.chars().filter(|c| !c.is_control()).collect();
    let s = s.trim();
    if s.chars().count() > 40 {
        format!("{}…", s.chars().take(40).collect::<String>())
    } else {
        s.to_string()
    }
}

/// Which lines of delivery `q` a code read during the put-away names.
pub async fn match_code(db: &Db, q: &Query, code: &str) -> Result<Match> {
    let rows = delivery_rows(db, q).await?;
    match_rows(db, &rows, code).await
}

/// Article numbers compared without case, blanks, dashes, slashes and dots
/// (Reichelt writes „1N 4148“, a bag may read „1N4148“).
pub fn squeeze(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, ' ' | '-' | '/' | '.') && !c.is_control()).flat_map(char::to_lowercase).collect()
}

/// Lines whose supplier or manufacturer number is one of `keys` (pure; `lines`: id,
/// supplier number, manufacturer number). Supplier numbers win over manufacturer numbers.
pub fn match_numbers(lines: &[(i64, Option<String>, Option<String>)], keys: &[String]) -> (Vec<i64>, Option<&'static str>) {
    let keys: Vec<String> = keys.iter().map(|k| squeeze(k)).filter(|k| k.len() >= 3).collect();
    if keys.is_empty() {
        return (vec![], None);
    }
    let hit = |v: &Option<String>| v.as_deref().map(squeeze).is_some_and(|v| keys.contains(&v));
    let by_pn: Vec<i64> = lines.iter().filter(|l| hit(&l.1)).map(|l| l.0).collect();
    if !by_pn.is_empty() {
        return (by_pn, Some("supplier_pn"));
    }
    let by_mpn: Vec<i64> = lines.iter().filter(|l| hit(&l.2)).map(|l| l.0).collect();
    if !by_mpn.is_empty() {
        return (by_mpn, Some("mpn"));
    }
    (vec![], None)
}

async fn match_rows(db: &Db, rows: &[Row], code: &str) -> Result<Match> {
    let meaning = interpret(code);
    let ids = |pred: &dyn Fn(&Row) -> bool| -> Vec<i64> { rows.iter().filter(|r| pred(r)).filter_map(|r| r.int("id")).collect() };
    let mut m = Match::default();
    let keys: Vec<String> = match &meaning {
        Meaning::Variant { id } => {
            m.line_ids = ids(&|r| r.int("bauteilvariante_id") == Some(*id));
            m.how = Some("variant");
            return Ok(m);
        }
        Meaning::Label(l) => {
            m.label_quantity = l.quantity;
            [&l.supplier_pn, &l.mpn, &l.customer_pn].into_iter().flatten().cloned().collect()
        }
        Meaning::Plain { text } => vec![text.clone()],
        _ => vec![],
    };
    let numbers: Vec<(i64, Option<String>, Option<String>)> =
        rows.iter().filter_map(|r| Some((r.int("id")?, supplier_of(r).2, r.text("artikelnr")))).collect();
    let (found, how) = match_numbers(&numbers, &keys);
    if !found.is_empty() {
        m.line_ids = found;
        m.how = how;
        return Ok(m);
    }
    // the code's parts in the inventory (EAN, stored order numbers, names)
    let hit = super::scan::resolve(db, super::scan::Code { format: String::new(), text: code.to_string() }).await?;
    let variants: HashSet<i64> = hit.candidates.iter().map(|c| c.variant_id).collect();
    m.line_ids = ids(&|r| r.int("bauteilvariante_id").is_some_and(|v| variants.contains(&v)));
    if !m.line_ids.is_empty() {
        m.how = Some("lookup");
    }
    Ok(m)
}

// ---------------------------------------------------------------------------
// Place suggestions
// ---------------------------------------------------------------------------

/// A storage place as the suggestion sees it.
#[derive(Debug, Clone, Default)]
pub struct PlaceInfo {
    pub id: i64,
    pub part: Option<i64>,
    pub variant: Option<i64>,
    pub box_id: Option<i64>,
    pub box_name: Option<String>,
    pub compartment: Option<String>,
    pub stock: f64,
    pub typ: Option<i64>,
    pub package: Option<i64>,
    pub max: Option<f64>,
    /// A reserve place (it has a home place).
    pub is_reserve: bool,
    pub has_reserve: bool,
}

/// A box with a compartment grid.
#[derive(Debug, Clone, Default)]
pub struct BoxGrid {
    pub id: i64,
    pub name: String,
    pub cols: u32,
    pub rows: u32,
    pub layout: Layout,
}

/// What the suggestions are made from (loaded once per delivery).
#[derive(Debug, Clone, Default)]
pub struct Stock {
    pub places: Vec<PlaceInfo>,
    pub boxes: Vec<BoxGrid>,
    pub reserve_boxes: HashSet<i64>,
    /// category → its parent category (`tree_typ.ID_ID`)
    pub parent: HashMap<i64, i64>,
}

/// The line a place is wanted for.
#[derive(Debug, Clone, Default)]
pub struct Want {
    pub variant: i64,
    pub part: Option<i64>,
    pub typ: Option<i64>,
    pub package: Option<i64>,
    /// The line's own target place (`bestellen.BauteilKiste_ID`).
    pub order_place: Option<i64>,
}

/// Compartment text as the box grid numbers it: at least two digits, as many as its
/// highest number has (`lib/fachraster.js` drawers()), plus the half `v`/`h`.
pub fn compartment_text(nr: u32, half: Option<char>, cols: u32, rows: u32) -> String {
    let width = 2.max((cols * rows).to_string().len());
    let mut s = format!("{nr:0width$}");
    if let Some(h) = half {
        s.push(h);
    }
    s
}

/// Free compartments of box `b` (number, half) in grid order: not blocked, not covered
/// by a join, no place in it; a split compartment offers each free half.
pub fn free_compartments(b: &BoxGrid, places: &[PlaceInfo]) -> Vec<(u32, Option<char>)> {
    let mut used: HashSet<(u32, Option<char>)> = HashSet::new();
    for p in places.iter().filter(|p| p.box_id == Some(b.id)) {
        if let Some(f) = p.compartment.as_deref().and_then(fachraster::fach_nr) {
            used.insert(f);
        }
    }
    let mut out = Vec::new();
    for nr in 1..=b.cols * b.rows {
        if !matches!(b.layout.cell(nr, b.cols), Cell::Free) {
            continue;
        }
        let whole = used.contains(&(nr, None));
        if b.layout.geteilt.contains(&nr) {
            for h in ['v', 'h'] {
                if !whole && !used.contains(&(nr, Some(h))) {
                    out.push((nr, Some(h)));
                }
            }
        } else if !whole && !used.contains(&(nr, Some('v'))) && !used.contains(&(nr, Some('h'))) {
            out.push((nr, None));
        }
    }
    out
}

fn place_suggestion(kind: &'static str, p: &PlaceInfo, reason: String) -> Suggestion {
    Suggestion {
        kind,
        place_id: Some(p.id),
        box_id: p.box_id,
        box_name: p.box_name.clone(),
        compartment: p.compartment.clone(),
        stock: Some(p.stock),
        max: p.max,
        has_reserve: p.has_reserve,
        text: super::reserve::short_place(p.box_name.as_deref(), p.compartment.as_deref()),
        reason,
    }
}

/// The places suggested for `w`, best first (see the module text). `taken` holds the
/// free compartments already suggested first for earlier lines of the delivery (box,
/// compartment): they are not offered again, and this line's first free one is added.
pub fn suggest(s: &Stock, w: &Want, taken: &mut HashSet<(i64, String)>) -> Vec<Suggestion> {
    let mut out: Vec<Suggestion> = Vec::new();
    // 1. the variant's places: the line's own first, then those in a box, most stock first
    let mut own: Vec<&PlaceInfo> = s.places.iter().filter(|p| p.variant == Some(w.variant) && !p.is_reserve).collect();
    own.sort_by(|a, b| {
        let first = |p: &PlaceInfo| (Some(p.id) != w.order_place, p.box_id.is_none());
        first(a).cmp(&first(b)).then(b.stock.total_cmp(&a.stock)).then(a.id.cmp(&b.id))
    });
    for p in own {
        let (kind, reason) = if Some(p.id) == w.order_place {
            ("order", "Lagerplatz der Bestellposition".to_string())
        } else {
            ("variant", "Lagerplatz dieser Variante".to_string())
        };
        out.push(place_suggestion(kind, p, reason));
    }
    // 2. where another variant of the part lies: a new place of this one there
    let mut seen: HashSet<(i64, Option<String>)> = HashSet::new();
    for p in s.places.iter().filter(|p| w.part.is_some() && p.part == w.part && p.variant != Some(w.variant) && !p.is_reserve) {
        let Some(bid) = p.box_id else { continue };
        if s.reserve_boxes.contains(&bid) || !seen.insert((bid, p.compartment.clone())) {
            continue;
        }
        out.push(Suggestion {
            kind: "part",
            place_id: None,
            box_id: Some(bid),
            box_name: p.box_name.clone(),
            compartment: p.compartment.clone(),
            stock: None,
            max: None,
            has_reserve: false,
            text: super::reserve::short_place(p.box_name.as_deref(), p.compartment.as_deref()),
            reason: "neuer Lagerplatz, wo eine andere Variante des Bauteils liegt".into(),
        });
    }
    // 3. a free compartment next to parts of the same category or package
    let have_place = !out.is_empty();
    for (b, kind, near) in matching_boxes(s, w).into_iter().take(FREE_BOXES) {
        let free = free_compartments(b, &s.places);
        let pos = |nr: u32| (((nr - 1) / b.cols) as i64, ((nr - 1) % b.cols) as i64);
        let dist = |nr: u32| near.iter().map(|&m| {
            let (r1, c1) = pos(nr);
            let (r2, c2) = pos(m);
            (r1 - r2).abs() + (c1 - c2).abs()
        }).min().unwrap_or(0);
        let best = free
            .iter()
            .map(|&(nr, h)| (nr, h, compartment_text(nr, h, b.cols, b.rows)))
            .filter(|(_, _, t)| !taken.contains(&(b.id, t.clone())))
            .min_by_key(|(nr, h, _)| (dist(*nr), *nr, *h));
        let Some((_, _, text)) = best else { continue };
        if !have_place && !out.iter().any(|x| x.place_id.is_none() && x.kind != "part") {
            // the line's first choice: no later line gets the same compartment
            taken.insert((b.id, text.clone()));
        }
        let reason = match kind {
            "category" => "freies Fach bei Bauteilen derselben Kategorie",
            _ => "freies Fach bei Bauteilen mit demselben Gehäuse",
        };
        out.push(Suggestion {
            kind,
            place_id: None,
            box_id: Some(b.id),
            box_name: Some(b.name.clone()),
            compartment: Some(text.clone()),
            stock: None,
            max: None,
            has_reserve: false,
            text: super::reserve::short_place(Some(&b.name), Some(&text)),
            reason: reason.into(),
        });
    }
    out.truncate(MAX_SUGGESTIONS);
    out
}

/// Boxes (with a grid, no reserve store) holding parts like `w`, best first: most of
/// the same category, then of the same package, then of a sibling category. Each with
/// its kind (`category`/`package`) and the compartment numbers of those parts.
fn matching_boxes<'a>(s: &'a Stock, w: &Want) -> Vec<(&'a BoxGrid, &'static str, Vec<u32>)> {
    let parent = |t: Option<i64>| t.and_then(|t| s.parent.get(&t).copied()).filter(|p| *p > 0);
    let mut scored = Vec::new();
    for b in s.boxes.iter().filter(|b| !s.reserve_boxes.contains(&b.id)) {
        let (mut typ, mut pkg, mut sib) = (0usize, 0usize, 0usize);
        let mut near = Vec::new();
        for p in s.places.iter().filter(|p| p.box_id == Some(b.id) && !p.is_reserve) {
            let same_typ = w.typ.is_some_and(|t| t > 0) && p.typ == w.typ;
            let same_pkg = w.package.is_some_and(|g| g > 0) && p.package == w.package;
            let sibling = !same_typ && parent(w.typ).is_some() && parent(p.typ) == parent(w.typ);
            typ += same_typ as usize;
            pkg += same_pkg as usize;
            sib += sibling as usize;
            if same_typ || same_pkg || sibling {
                if let Some((nr, _)) = p.compartment.as_deref().and_then(fachraster::fach_nr) {
                    near.push(nr);
                }
            }
        }
        if typ + pkg + sib > 0 {
            let kind = if typ > 0 || (pkg == 0 && sib > 0) { "category" } else { "package" };
            scored.push(((typ, pkg, sib), b, kind, near));
        }
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.name.cmp(&b.1.name)).then(a.1.id.cmp(&b.1.id)));
    scored.into_iter().map(|(_, b, k, n)| (b, k, n)).collect()
}

/// Places, grid boxes, reserve boxes and the category tree from the database.
pub async fn load_stock(db: &Db) -> Result<Stock> {
    let mut rows = db
        .query(
            "SELECT k.ID AS id, k.Bauteil_ID AS part, k.BauteilVariante_ID AS variant, k.Kiste_ID AS box_id, x.Bezeichnung AS box_name, \
             k.Lagernr AS lagernr, k.Menge AS menge, b.tree_typ_ID AS typ, v.Gehause_ID AS package \
             FROM bauteilkiste k LEFT JOIN kiste x ON x.ID = k.Kiste_ID LEFT JOIN bauteil b ON b.ID = k.Bauteil_ID \
             LEFT JOIN bauteilvariante v ON v.ID = k.BauteilVariante_ID ORDER BY k.ID",
            &[],
        )
        .await?;
    super::reserve::annotate_places(db, &mut rows).await?;
    let places = rows
        .iter()
        .filter_map(|r| {
            Some(PlaceInfo {
                id: r.int("id")?,
                part: r.int("part"),
                variant: r.int("variant"),
                box_id: r.int("box_id").filter(|b| *b > 0),
                box_name: r.text("box_name"),
                compartment: trimmed(r.text("lagernr")),
                stock: r.float("menge").unwrap_or(0.0),
                typ: r.int("typ"),
                package: r.int("package").filter(|g| *g > 0),
                max: r.float("hoechstmenge"),
                is_reserve: r.int("stammplatz_id").is_some(),
                has_reserve: r.get("reserve").is_some_and(|v| matches!(v, Value::Json(serde_json::Value::Array(a)) if !a.is_empty())),
            })
        })
        .collect();
    let schema = db.schema().await.clone();
    let (cols, join) = if schema.has_table(fachraster::TABLE) {
        (
            ", r.Gesperrt AS gesperrt, r.Verbunden AS verbunden, r.Geteilt AS geteilt",
            " LEFT JOIN elager_fachraster r ON r.Kiste_ID = x.ID AND (r.Kiste_GUID IS NULL OR r.Kiste_GUID = x.IDGUID)",
        )
    } else {
        ("", "")
    };
    let mut boxes = Vec::new();
    for r in db.query(&format!("SELECT x.ID AS id, x.Bezeichnung AS name, x.Groesse AS groesse{cols} FROM kiste x{join} ORDER BY x.ID"), &[]).await? {
        let Some((c, rw)) = r.text("groesse").as_deref().and_then(fachraster::grid_of) else { continue };
        // a stored layout that no longer parses blocks nothing (as fachraster::load_tx)
        let layout = Layout::parse(r.text("gesperrt").as_deref(), r.text("verbunden").as_deref(), r.text("geteilt").as_deref()).unwrap_or_default();
        let layout = if layout.check(c, rw).is_ok() { layout } else { Layout::default() };
        boxes.push(BoxGrid { id: r.int("id").unwrap_or(0), name: r.text("name").unwrap_or_default(), cols: c, rows: rw, layout });
    }
    let reserve_boxes = super::reserve::reserve_boxes(db).await?.into_iter().map(|b| b.id).collect();
    let parent = db
        .query("SELECT ID AS id, ID_ID AS parent FROM tree_typ", &[])
        .await?
        .iter()
        .filter_map(|r| Some((r.int("id")?, r.int("parent")?)))
        .collect();
    Ok(Stock { places, boxes, reserve_boxes, parent })
}

async fn build_lines(db: &Db, rows: &[Row]) -> Result<Vec<Line>> {
    let stock = load_stock(db).await?;
    let mut taken = HashSet::new();
    let mut out = Vec::new();
    for r in rows {
        let (sid, sname, spn, svpe) = supplier_of(r);
        let pack = svpe.or(r.float("lief_mengevpe")).filter(|v| *v > 0.0).unwrap_or(1.0);
        let ordered = r.float("menge").unwrap_or(0.0);
        let received = r.float("lager_mengevpesum").unwrap_or(0.0);
        let open = (ordered - received).max(0.0);
        let vid = r.int("bauteilvariante_id").filter(|v| *v > 0);
        let suggestions = match vid {
            Some(v) => suggest(
                &stock,
                &Want { variant: v, part: r.int("bauteil_id"), typ: r.int("typ"), package: r.int("gehause_id").filter(|g| *g > 0), order_place: r.int("bauteilkiste_id") },
                &mut taken,
            ),
            None => vec![],
        };
        let part = trimmed(r.text("bauteil"));
        out.push(Line {
            id: r.int("id").unwrap_or(0),
            part_id: r.int("bauteil_id"),
            variant_id: vid,
            name: trimmed(r.text("bezeichnung")).or(part.clone()).unwrap_or_default(),
            part,
            variant: trimmed(r.text("variante")),
            package: trimmed(r.text("gehause")),
            mpn: trimmed(r.text("artikelnr")),
            supplier_pn: trimmed(spn),
            supplier_id: sid,
            supplier: sname,
            order: trimmed(r.text("auftrag")),
            status: r.int("status").unwrap_or(0),
            ordered,
            received,
            open,
            pack_size: pack,
            pieces: open * pack,
            project: trimmed(r.text("projekt")),
            bauteil_foto_id: r.int("bauteil_foto_id").filter(|f| *f > 0),
            variante_foto_id: r.int("variante_foto_id").filter(|f| *f > 0),
            gehause_foto_id: r.int("gehause_foto_id").filter(|f| *f > 0),
            receivable: vid.is_some(),
            suggestions,
        });
    }
    Ok(out)
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
