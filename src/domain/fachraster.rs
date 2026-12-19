// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Compartment grid of a box: blocked and joined compartments (ElagER
//! extension v6, table `elager_fachraster`, at most one row per box).
//!
//! The grid itself comes from `kiste.Groesse` ("8x6 …" = 8 columns × 6 rows),
//! its compartments numbered row by row from the top left (01, 02 …). A
//! blocked compartment (e.g. where the handle is) keeps its number but holds
//! nothing. A join is a rectangle of compartments from its top left `a` to its
//! bottom right `b` (movable dividers): it is one compartment numbered `a`, the
//! numbers of the others are not used. A split compartment (drawers with a
//! divider, front/back) holds two places, `15v` (vorne) and `15h` (hinten).
//! Stored readable: `Gesperrt` "44 45 46", `Verbunden` "3-4 11-13", `Geteilt` "15 16".
//! From extension v16 every compartment may carry its own designation (`Namen`,
//! a JSON object keyed by compartment number, `{"43": "ESP8266"}`): one per
//! physical drawer, also for a split or joined one, independent of its contents.

use super::{conflict, invalid, not_found, Actor};
use crate::db::{crud, Db, Row, RowExt, Tx, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const TABLE: &str = "elager_fachraster";

/// Column of the compartment designations (extension v16).
pub const NAMES_COL: &str = "Namen";

/// Longest designation of a compartment (characters).
pub const MAX_NAME: usize = 100;

/// Largest number of columns or rows taken as a compartment grid.
pub const MAX_SIDE: u32 = 100;

/// Columns × rows of a box, from the bare "C x R" in `Groesse` (as
/// `frontend/src/lib/boxsize.js`: no decimals, no third dimension, no unit).
pub fn grid_of(groesse: &str) -> Option<(u32, u32)> {
    grid_match(groesse).map(|(_, _, cols, rows)| (cols, rows))
}

/// `groesse` with its grid set to `cols` × `rows`: the "C x R" found by
/// [`grid_of`] replaced, else put in front ("4x3 Fächer, 230x420 mm").
pub fn with_grid(groesse: &str, cols: u32, rows: u32) -> String {
    let grid = format!("{cols}x{rows}");
    match grid_match(groesse) {
        Some((a, b, ..)) => {
            let c: Vec<char> = groesse.chars().collect();
            format!("{}{grid}{}", c[..a].iter().collect::<String>(), c[b..].iter().collect::<String>())
        }
        None if groesse.trim().is_empty() => grid,
        // a text starting with the measures gets a comma, as boxsize.js writes it
        None if groesse.trim_start().starts_with(|c: char| c.is_ascii_digit()) => format!("{grid}, {}", groesse.trim()),
        None => format!("{grid} {}", groesse.trim()),
    }
}

/// Char range and values of the grid "C x R" in `groesse` (see [`grid_of`]).
fn grid_match(groesse: &str) -> Option<(usize, usize, u32, u32)> {
    let c: Vec<char> = groesse.chars().collect();
    let is_x = |ch: char| matches!(ch, 'x' | 'X' | '×' | '*');
    let digits = |mut i: usize| {
        let s = i;
        while i < c.len() && c[i].is_ascii_digit() {
            i += 1;
        }
        (s, i)
    };
    let skip_ws = |mut i: usize| {
        while i < c.len() && c[i].is_whitespace() {
            i += 1;
        }
        i
    };
    let mut i = 0;
    while i < c.len() {
        if !c[i].is_ascii_digit() || (i > 0 && c[i - 1].is_ascii_digit()) {
            i += 1;
            continue;
        }
        // not a decimal part ("1,5x…") and no earlier dimension ("2x3x4")
        let before = c[..i].iter().rev().skip_while(|ch| ch.is_whitespace()).copied().next();
        let decimal = i >= 2 && matches!(c[i - 1], '.' | ',') && c[i - 2].is_ascii_digit();
        let (a0, a1) = digits(i);
        let j = skip_ws(a1);
        if decimal || before.is_some_and(is_x) || j >= c.len() || !is_x(c[j]) {
            i = a1;
            continue;
        }
        let k = skip_ws(j + 1);
        let (b0, b1) = digits(k);
        if b0 == b1 {
            i = a1;
            continue;
        }
        // nothing that makes it a measure: decimals, a third dimension, a unit
        let after = skip_ws(b1);
        let rest: String = c[after.min(c.len())..].iter().take(3).collect::<String>().to_lowercase();
        let unit = ["mm", "cm", "m"].iter().any(|u| {
            rest.starts_with(u) && !rest[u.len()..].chars().next().is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        });
        let frac = b1 + 1 < c.len() && matches!(c[b1], '.' | ',') && c[b1 + 1].is_ascii_digit();
        let third = after < c.len() && is_x(c[after]) && c.get(skip_ws(after + 1)).is_some_and(|ch| ch.is_ascii_digit());
        if unit || frac || third {
            i = b1;
            continue;
        }
        let cols: u32 = c[a0..a1].iter().collect::<String>().parse().ok()?;
        let rows: u32 = c[b0..b1].iter().collect::<String>().parse().ok()?;
        // the browser draws up to 20 × 40; larger numbers are no compartment grid
        return (cols > 0 && rows > 0 && cols <= MAX_SIDE && rows <= MAX_SIDE).then_some((a0, b1, cols, rows));
    }
    None
}

/// Blocked compartments and joins of one box.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Layout {
    pub gesperrt: Vec<u32>,
    /// (top left, bottom right) compartment numbers
    pub verbunden: Vec<(u32, u32)>,
    /// split front/back: places `<nr>v` and `<nr>h`
    pub geteilt: Vec<u32>,
    /// designations of compartments (v16), keyed by number; not part of the layout
    /// proper ([`Layout::is_empty`] ignores them)
    pub namen: BTreeMap<u32, String>,
}

/// Reads the stored designations (`{"43": "ESP8266"}`); entries that are no
/// compartment number or carry no text are dropped, so is a text that does not parse.
pub fn parse_names(s: Option<&str>) -> BTreeMap<u32, String> {
    let Some(s) = s.map(str::trim).filter(|s| !s.is_empty()) else { return BTreeMap::new() };
    let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(s) else { return BTreeMap::new() };
    m.into_iter()
        .filter_map(|(k, v)| {
            let n = k.trim().parse::<u32>().ok().filter(|n| *n > 0)?;
            let t = v.as_str()?.trim().to_string();
            (!t.is_empty()).then_some((n, t))
        })
        .collect()
}

/// The designations as stored (None: none left).
pub fn names_text(names: &BTreeMap<u32, String>) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let m: serde_json::Map<String, serde_json::Value> = names.iter().map(|(k, v)| (k.to_string(), serde_json::Value::String(v.clone()))).collect();
    Some(serde_json::Value::Object(m).to_string())
}

/// The compartment a designation is given for: "43", "043", "43v" and "43h" all
/// name drawer 43 (a split drawer has one designation).
pub fn name_key(k: &str) -> Result<u32> {
    fach_nr(k).map(|(n, _)| n).filter(|n| *n > 0).ok_or_else(|| invalid(format!("„{}“ ist keine Fachnummer", k.trim())))
}

/// What a compartment number is in a layout.
#[derive(Debug, PartialEq, Eq)]
pub enum Cell {
    Free,
    Blocked,
    /// part of the join numbered `.0`, not its first compartment
    Covered(u32),
}

impl Layout {
    pub fn is_empty(&self) -> bool {
        self.gesperrt.is_empty() && self.verbunden.is_empty() && self.geteilt.is_empty()
    }

    /// Reads the stored texts ("44 45 46", "3-4 11-13", "15 16"); separators blanks, commas or semicolons.
    pub fn parse(gesperrt: Option<&str>, verbunden: Option<&str>, geteilt: Option<&str>) -> Result<Layout> {
        let parts = |s: Option<&str>| -> Vec<String> {
            s.unwrap_or("").split(|ch: char| ch.is_whitespace() || ch == ',' || ch == ';').filter(|p| !p.is_empty()).map(str::to_string).collect()
        };
        let num = |p: &str| -> Result<u32> {
            p.trim().parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| invalid(format!("„{p}“ ist keine Fachnummer")))
        };
        let mut l = Layout::default();
        for p in parts(gesperrt) {
            // "44-46" for a row of blocked compartments is allowed
            match p.split_once('-') {
                Some((a, b)) => {
                    let (a, b) = (num(a)?, num(b)?);
                    if b < a || b - a > 1000 {
                        return Err(invalid(format!("„{p}“ ist kein Bereich von Fächern")));
                    }
                    l.gesperrt.extend(a..=b);
                }
                None => l.gesperrt.push(num(&p)?),
            }
        }
        for p in parts(verbunden) {
            let (a, b) = p.split_once('-').ok_or_else(|| invalid(format!("Verbindung „{p}“: erwartet „von-bis“, z. B. 3-4")))?;
            l.verbunden.push((num(a)?, num(b)?));
        }
        for p in parts(geteilt) {
            l.geteilt.push(num(&p)?);
        }
        l.gesperrt.sort_unstable();
        l.gesperrt.dedup();
        l.verbunden.sort_unstable();
        l.geteilt.sort_unstable();
        l.geteilt.dedup();
        Ok(l)
    }

    /// Blocked compartments, runs as ranges ("44-46 48").
    pub fn gesperrt_text(&self) -> String {
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        while i < self.gesperrt.len() {
            let mut j = i;
            while j + 1 < self.gesperrt.len() && self.gesperrt[j + 1] == self.gesperrt[j] + 1 {
                j += 1;
            }
            out.push(if j > i { format!("{}-{}", self.gesperrt[i], self.gesperrt[j]) } else { self.gesperrt[i].to_string() });
            i = j + 1;
        }
        out.join(" ")
    }

    pub fn verbunden_text(&self) -> String {
        self.verbunden.iter().map(|(a, b)| format!("{a}-{b}")).collect::<Vec<_>>().join(" ")
    }

    pub fn geteilt_text(&self) -> String {
        self.geteilt.iter().map(u32::to_string).collect::<Vec<_>>().join(" ")
    }

    /// The compartments of the join `a`–`b` in a grid of `cols` columns.
    fn members(a: u32, b: u32, cols: u32) -> impl Iterator<Item = u32> {
        let (ra, ca, rb, cb) = ((a - 1) / cols, (a - 1) % cols, (b - 1) / cols, (b - 1) % cols);
        (ra..=rb).flat_map(move |r| (ca..=cb).map(move |c| r * cols + c + 1))
    }

    /// Checks the layout against the grid (`cols` × `rows`): numbers inside it,
    /// joins proper rectangles of at least two compartments, nothing twice.
    pub fn check(&self, cols: u32, rows: u32) -> Result<()> {
        let n = cols * rows;
        let mut used = vec![0u8; n as usize + 1];
        for &g in &self.gesperrt {
            if g > n {
                return Err(invalid(format!("Fach {g} gibt es nicht: die Kiste hat {cols} × {rows} = {n} Fächer")));
            }
            used[g as usize] = 1;
        }
        for &(a, b) in &self.verbunden {
            for x in [a, b] {
                if x > n {
                    return Err(invalid(format!("Fach {x} gibt es nicht: die Kiste hat {cols} × {rows} = {n} Fächer")));
                }
            }
            if b <= a || (b - 1) % cols < (a - 1) % cols {
                return Err(invalid(format!("Verbindung {a}-{b}: von links oben nach rechts unten angeben (erstes Fach zuerst)")));
            }
            for m in Self::members(a, b, cols) {
                match used[m as usize] {
                    0 => used[m as usize] = 2,
                    1 => return Err(invalid(format!("Fach {m} ist gesperrt und kann nicht zu {a}-{b} gehören"))),
                    _ => return Err(invalid(format!("Fach {m} gehört zu zwei Verbindungen"))),
                }
            }
        }
        for &t in &self.geteilt {
            if t > n {
                return Err(invalid(format!("Fach {t} gibt es nicht: die Kiste hat {cols} × {rows} = {n} Fächer")));
            }
            match self.cell(t, cols) {
                Cell::Blocked => return Err(invalid(format!("Fach {t} ist gesperrt und kann nicht geteilt werden"))),
                Cell::Covered(a) => return Err(invalid(format!("Fach {t} gehört zum verbundenen Fach {a}: dieses teilen"))),
                Cell::Free => {}
            }
        }
        Ok(())
    }

    /// What compartment `nr` is (the layout checked against `cols`).
    pub fn cell(&self, nr: u32, cols: u32) -> Cell {
        if self.gesperrt.contains(&nr) {
            return Cell::Blocked;
        }
        for &(a, b) in &self.verbunden {
            if nr != a && Self::members(a, b, cols).any(|m| m == nr) {
                return Cell::Covered(a);
            }
        }
        Cell::Free
    }
}

/// Compartment number and half of a `Lagernr` ("07" → (7, None), "15v" →
/// (15, Some('v')), v = vorne, h = hinten); other texts are not grid compartments.
pub fn fach_nr(lagernr: &str) -> Option<(u32, Option<char>)> {
    let t = lagernr.trim();
    let (num, half) = match t.chars().last()?.to_ascii_lowercase() {
        c @ ('v' | 'h') => (t[..t.len() - 1].trim_end(), Some(c)),
        _ => (t, None),
    };
    if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((num.parse().ok()?, half))
}

/// Why `lagernr` cannot hold anything in the layout, if so.
fn refusal(l: &Layout, cols: u32, lagernr: &str) -> Option<String> {
    let (nr, half) = fach_nr(lagernr)?;
    let f = lagernr.trim();
    match l.cell(nr, cols) {
        Cell::Blocked => return Some(format!("Fach {f} ist gesperrt")),
        Cell::Covered(a) => return Some(format!("Fach {f} gehört zum verbundenen Fach {a:02}")),
        Cell::Free => {}
    }
    match (l.geteilt.contains(&nr), half) {
        (true, None) => Some(format!("Fach {f} ist geteilt: vorne ({f}v) oder hinten ({f}h) angeben")),
        (false, Some(_)) => Some(format!("Fach {nr:02} ist nicht vorne/hinten geteilt")),
        _ => None,
    }
}

/// The layout row of box `kiste` (its IDGUID `guid`): a row of an earlier box
/// with this ID (deleted outside ElagER) does not count.
fn own<'a>(rows: &'a [Row], guid: &Option<String>) -> Option<&'a Row> {
    rows.iter().find(|r| r.text("kiste_guid").is_none() || r.text("kiste_guid") == *guid)
}

/// Layout and columns of box `kiste_id` inside a transaction (None: no
/// extension table, no grid in Groesse or nothing blocked or joined).
pub async fn load_tx(tx: &mut Tx, kiste_id: i64) -> Result<Option<(Layout, u32)>> {
    if !tx.schema.has_table(TABLE) {
        return Ok(None);
    }
    let Some(k) = crud::get_tx(tx, "kiste", kiste_id).await? else { return Ok(None) };
    let Some((cols, _)) = k.text("groesse").as_deref().and_then(grid_of) else { return Ok(None) };
    let rows = tx.query(&format!("SELECT * FROM {TABLE} WHERE Kiste_ID = ?"), &[Value::Int(kiste_id)]).await?;
    let Some(r) = own(&rows, &k.text("idguid")) else { return Ok(None) };
    // a stored layout that no longer parses blocks nothing rather than everything
    let l = Layout::parse(r.text("gesperrt").as_deref(), r.text("verbunden").as_deref(), r.text("geteilt").as_deref()).unwrap_or_default();
    Ok((!l.is_empty()).then_some((l, cols)))
}

/// Refuses a storage place in a blocked compartment or in a joined one other
/// than its first (called with the box locked).
pub async fn check_place(tx: &mut Tx, kiste_id: i64, lagernr: Option<&str>) -> Result<()> {
    let Some(f) = lagernr else { return Ok(()) };
    if let Some((l, cols)) = load_tx(tx, kiste_id).await? {
        if let Some(why) = refusal(&l, cols, f) {
            return Err(invalid(why));
        }
    }
    Ok(())
}

/// Input of [`save`]: the texts as stored ("44-46", "3-4 11-13", "15 16"); an
/// empty text clears that part, a missing one keeps it as stored. The box's
/// kind (`elager_kistenart`, extension v7): missing keeps it, null clears it.
/// A template with a grid is copied to the box when it changes, or again with
/// `apply_template`. `kiste`: fields of the box itself (as for `/t/kiste`),
/// saved in the same transaction, so a refused template leaves them unsaved
/// and the other way round.
#[derive(Debug, Default, Deserialize)]
pub struct LayoutInput {
    pub gesperrt: Option<String>,
    pub verbunden: Option<String>,
    pub geteilt: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub kistenart_id: Option<Option<i64>>,
    #[serde(default)]
    pub apply_template: bool,
    #[serde(default)]
    pub kiste: Option<serde_json::Value>,
    /// Designations of compartments to set (extension v16), keyed by number
    /// ("43"; "43v"/"43h" mean drawer 43); an empty text or null removes one,
    /// compartments not named keep theirs.
    #[serde(default)]
    pub namen: Option<BTreeMap<String, Option<String>>>,
}

/// A field given (also as null) is `Some`, a missing one `None`.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Option<i64>>, D::Error> {
    Ok(Some(Option::<i64>::deserialize(d)?))
}

/// The kind kept with the layout: the one given, else the stored one; checked to exist.
async fn kind_of(tx: &mut Tx, input: &LayoutInput, stored: Option<&Row>) -> Result<Option<i64>> {
    let kind = match input.kistenart_id {
        Some(k) => k.filter(|k| *k > 0),
        // the stored kind is kept only while it exists (a deleted kind leaves
        // no dangling reference behind on the next save)
        None => match stored.and_then(|r| r.int("kistenart_id")).filter(|k| *k > 0) {
            Some(k) if tx.schema.has_table(KINDS) => crud::lock_ref(tx, KINDS, k).await?.map(|_| k),
            _ => None,
        },
    };
    if input.kistenart_id.is_some_and(|k| k.is_some_and(|k| k > 0)) {
        if !tx.schema.has_col(TABLE, "Kistenart_ID") || !tx.schema.has_table(KINDS) {
            return Err(invalid("Kistenvorlagen gibt es erst mit der ElagER-Erweiterung v7 (Server neu starten)"));
        }
        let k = kind.unwrap_or(0);
        // share-locked: the kind cannot be deleted under the reference
        if crud::lock_ref(tx, KINDS, k).await?.is_none() {
            return Err(not_found(format!("Kistenvorlage #{k} nicht gefunden")));
        }
    }
    Ok(kind)
}

/// Box templates (extension v7, "Kistenart"): compartments and inner size of
/// the lid; from v10 also the whole grid and where to get the box.
pub const KINDS: &str = "elager_kistenart";

/// A template assigned in [`save`] that brings a grid along.
struct TemplateGrid {
    cols: u32,
    rows: u32,
    row: Row,
}

/// The template named in `input` if it has a grid (Spalten × Zeilen).
/// Only when the template changes (`stored`: the box's current one) or
/// `apply_template` asks for it again. Share-locked: it cannot change under the copy.
async fn template_grid(tx: &mut Tx, input: &LayoutInput, stored: Option<i64>) -> Result<Option<TemplateGrid>> {
    let Some(Some(k)) = input.kistenart_id else { return Ok(None) };
    if k <= 0 || !tx.schema.has_table(KINDS) || (stored == Some(k) && !input.apply_template) {
        return Ok(None);
    }
    let Some(row) = crud::lock_ref(tx, KINDS, k).await? else { return Ok(None) };
    let side = |c: &str| row.int(c).filter(|n| *n > 0 && *n <= MAX_SIDE as i64).map(|n| n as u32);
    Ok(match (side("spalten"), side("zeilen")) {
        (Some(cols), Some(rows)) => Some(TemplateGrid { cols, rows, row }),
        _ => None,
    })
}

/// Checks a template before it is saved (generic table editor): Spalten and
/// Zeilen 1–[`MAX_SIDE`], a layout only with a grid and fitting it (stored
/// canonical), supplier and maker (v12) existing addresses with the matching
/// flag, the price not negative.
/// Parts not given are taken as stored.
pub async fn check_template(tx: &mut Tx, id: Option<i64>, data: &mut crud::Data) -> Result<()> {
    let stored = match id {
        Some(i) => crud::get_tx(tx, KINDS, i).await?,
        None => None,
    };
    let num = |k: &str, data: &crud::Data| -> Result<Option<i64>> {
        match data.get(k) {
            Some(Value::Null | Value::NullOf(_)) => Ok(None),
            Some(v) => super::parts::whole(v).map(Some).ok_or_else(|| invalid(format!("{k}: eine ganze Zahl angeben"))),
            None => Ok(stored.as_ref().and_then(|r| r.int(k))),
        }
    };
    let (cols, rows) = (num("spalten", data)?, num("zeilen", data)?);
    for (k, n) in [("spalten", cols), ("zeilen", rows)] {
        if let Some(n) = n {
            if n < 1 || n > MAX_SIDE as i64 {
                return Err(invalid(format!("{}: 1 bis {MAX_SIDE}", if k == "spalten" { "Spalten" } else { "Zeilen" })));
            }
            data.insert(k.into(), Value::Int(n));
        }
    }
    let text = |k: &str, data: &crud::Data| match data.get(k) {
        Some(v) => v.to_text(),
        None => stored.as_ref().and_then(|r| r.text(k)),
    };
    let layout_given = ["gesperrt", "verbunden", "geteilt"].iter().any(|k| data.contains_key(*k));
    if layout_given || data.contains_key("spalten") || data.contains_key("zeilen") {
        let l = Layout::parse(text("gesperrt", data).as_deref(), text("verbunden", data).as_deref(), text("geteilt", data).as_deref())?;
        if !l.is_empty() {
            let (Some(c), Some(r)) = (cols, rows) else {
                return Err(invalid("Ein Raster mit gesperrten, verbundenen oder geteilten Fächern braucht Spalten und Zeilen"));
            };
            l.check(c as u32, r as u32)?;
        }
        if layout_given {
            let t = |s: String| if s.is_empty() { Value::Null } else { Value::Text(s) };
            data.insert("gesperrt".into(), t(l.gesperrt_text()));
            data.insert("verbunden".into(), t(l.verbunden_text()));
            data.insert("geteilt".into(), t(l.geteilt_text()));
        }
    }
    // supplier and maker (v12) are separate roles: an existing address with the
    // matching flag (adr.Lieferant / adr.Hersteller), checked only when changed
    for (key, label, flag) in [("lieferant_id", "Lieferant", "lieferant"), ("hersteller_id", "Hersteller", "hersteller")] {
        match data.get(key) {
            None | Some(Value::Null | Value::NullOf(_)) => {}
            Some(v) => {
                let a = super::parts::whole(v).ok_or_else(|| invalid(format!("{label}: eine Adressnummer angeben")))?;
                // unchanged: kept even if the address is gone meanwhile (EleLa has no FK)
                let same = stored.as_ref().and_then(|r| r.int(key)) == Some(a);
                if same {
                    data.shift_remove(key);
                } else if a <= 0 {
                    data.insert(key.into(), tx.schema.coerce(KINDS, key, Value::Null));
                } else {
                    let Some(adr) = crud::lock_ref(tx, "adr", a).await? else {
                        return Err(not_found(format!("{label}: Adresse #{a} nicht gefunden")));
                    };
                    if adr.int(flag).unwrap_or(0) == 0 {
                        let name = adr.text("bezeichnung").unwrap_or_default();
                        return Err(invalid(format!("{label}: Adresse #{a} ({name}) ist nicht als {label} gekennzeichnet")));
                    }
                    data.insert(key.into(), Value::Int(a));
                }
            }
        }
    }
    // the maker's product page (v12): trimmed, an http(s) address or none
    if let Some(v) = data.get("hersteller_url") {
        let s = v.to_text().map(|s| s.trim().to_string()).unwrap_or_default();
        let l = s.to_lowercase();
        if !s.is_empty() && !(l.starts_with("http://") || l.starts_with("https://")) {
            return Err(invalid("Produkt-Link: eine Adresse mit http:// oder https:// angeben"));
        }
        let v = if s.is_empty() { tx.schema.coerce(KINDS, "hersteller_url", Value::Null) } else { Value::Text(s) };
        data.insert("hersteller_url".into(), v);
    }
    if let Some(p) = data.get("preis").and_then(Value::as_f64) {
        if p < 0.0 || !p.is_finite() {
            return Err(invalid("Preis darf nicht negativ sein"));
        }
    }
    Ok(())
}

/// Sets the blocked, joined and split compartments of box `kiste_id` (the
/// parts given replace the stored ones; all empty removes the row). The box must have a grid in Groesse; no
/// storage place may lie in a compartment that becomes blocked or covered.
pub async fn save(db: &Db, actor: &Actor, kiste_id: i64, input: &LayoutInput) -> Result<Layout> {
    if !db.schema().await.has_table(TABLE) {
        return Err(invalid(format!("Die Tabelle {TABLE} fehlt (ElagER-Erweiterung v6 nicht installiert)")));
    }
    let mut box_data = match &input.kiste {
        Some(v) => {
            let mut d = crud::data_from_json(v)?;
            super::misc::prepare_generic("kiste", Some(kiste_id), &mut d)?;
            Some(d)
        }
        None => None,
    };
    let mut tx = db.begin(&actor.user).await?;
    // exclusive: no storage place is created in the box while its layout changes
    let mut k = crud::lock_row(&mut tx, "kiste", kiste_id).await?.ok_or_else(|| not_found(format!("Kiste #{kiste_id} nicht gefunden")))?;
    // the grid before this save: the box fields given may already carry the template's
    let before = k.text("groesse");
    if let Some(d) = box_data.as_mut() {
        super::misc::generic_save_tx(&mut tx, "kiste", Some(kiste_id), d).await?;
        k = crud::get_tx(&mut tx, "kiste", kiste_id).await?.ok_or_else(|| not_found(format!("Kiste #{kiste_id} nicht gefunden")))?;
    }
    let guid = k.text("idguid");
    let rows = crud::lock_where(&mut tx, TABLE, "Kiste_ID = ?", &[Value::Int(kiste_id)]).await?;
    // parts not given stay as stored
    let stored = own(&rows, &guid);
    // a template with a grid newly assigned: the box takes its grid and layout
    // (the parts given still win)
    let stored_kind = stored.and_then(|r| r.int("kistenart_id"));
    let tpl = template_grid(&mut tx, input, stored_kind).await?;
    let groesse = match &tpl {
        Some(t) => Some(with_grid(&k.text("groesse").unwrap_or_default(), t.cols, t.rows)),
        None => k.text("groesse"),
    };
    let part = |given: &Option<String>, col: &str| match &tpl {
        Some(t) => given.clone().or_else(|| Some(t.row.text(col).unwrap_or_default())),
        None => given.clone().or_else(|| stored.and_then(|r| r.text(col))),
    };
    let l = Layout::parse(
        part(&input.gesperrt, "gesperrt").as_deref(),
        part(&input.verbunden, "verbunden").as_deref(),
        part(&input.geteilt, "geteilt").as_deref(),
    )?;
    if let Some(t) = &tpl {
        // no storage place may be left outside the template's grid
        let places = tx
            .query(
                "SELECT k.Lagernr, b.Bezeichnung AS bauteil FROM bauteilkiste k LEFT JOIN bauteil b ON b.ID = k.Bauteil_ID WHERE k.Kiste_ID = ?",
                &[Value::Int(kiste_id)],
            )
            .await?;
        // other columns renumber the compartments: numbered places would end up
        // somewhere else in the box
        let old_cols = before.as_deref().and_then(grid_of).map(|(c, _)| c);
        if old_cols.is_some_and(|c| c != t.cols) {
            if let Some(p) = places.iter().find(|p| p.text("lagernr").is_some_and(|f| fach_nr(&f).is_some())) {
                let what = p.text("bauteil").unwrap_or_else(|| "ein Lagerplatz".into());
                return Err(conflict(format!(
                    "Die Vorlage hat {} statt {} Spalten, die Fachnummern lägen dann an anderer Stelle (z. B. {what} in Fach {}): zuerst umlagern",
                    t.cols,
                    old_cols.unwrap_or(0),
                    p.text("lagernr").unwrap_or_default().trim()
                )));
            }
        }
        for p in &places {
            let Some(f) = p.text("lagernr") else { continue };
            if fach_nr(&f).is_some_and(|(nr, _)| nr > t.cols * t.rows) {
                let what = p.text("bauteil").unwrap_or_else(|| "ein Lagerplatz".into());
                return Err(conflict(format!(
                    "Fach {} gibt es in der Vorlage ({} × {} Fächer) nicht, liegt dort aber schon: {what}",
                    f.trim(),
                    t.cols,
                    t.rows
                )));
            }
        }
        if groesse != k.text("groesse") {
            let g = groesse.clone().unwrap_or_default();
            if let Some((_, max)) = super::misc::too_long(&tx.schema, "kiste", "groesse", &Value::Text(g.clone())) {
                return Err(invalid(format!("Größe mit dem Raster der Vorlage zu lang ({} Zeichen, höchstens {max})", g.chars().count())));
            }
            let mut d = crud::Data::new();
            d.insert("groesse".into(), Value::Text(g));
            crud::update(&mut tx, "kiste", kiste_id, &d).await?;
        }
    }
    // with a template copied also an empty layout is checked (a place "15v" in
    // a compartment no longer split)
    if !l.is_empty() || tpl.is_some() {
        let Some((cols, nrows)) = groesse.as_deref().and_then(grid_of) else {
            return Err(invalid("Die Kiste hat kein Fachraster: zuerst in der Größe Spalten × Reihen angeben, z. B. „8x6“"));
        };
        if let Err(e) = l.check(cols, nrows) {
            // the hint only when the parts given alone would fit: then the stored rest is the cause
            let kept = tpl.is_none()
                && [&input.gesperrt, &input.verbunden, &input.geteilt].iter().any(|p| p.is_none())
                && stored.is_some()
                && Layout::parse(input.gesperrt.as_deref(), input.verbunden.as_deref(), input.geteilt.as_deref()).is_ok_and(|g| g.check(cols, nrows).is_ok());
            return Err(if kept { invalid(format!("{e} (gespeichertes Raster passt nicht mehr zur Größe: den Teil neu angeben oder mit leerem Text löschen)")) } else { e });
        }
        let places = tx
            .query(
                "SELECT k.Lagernr, b.Bezeichnung AS bauteil FROM bauteilkiste k LEFT JOIN bauteil b ON b.ID = k.Bauteil_ID WHERE k.Kiste_ID = ?",
                &[Value::Int(kiste_id)],
            )
            .await?;
        for p in &places {
            if let Some(why) = p.text("lagernr").and_then(|f| refusal(&l, cols, &f)) {
                let what = p.text("bauteil").unwrap_or_else(|| "ein Lagerplatz".into());
                return Err(conflict(format!("{why}, liegt dort aber schon: {what}")));
            }
        }
    }
    // other columns renumber the compartments: stored designations would name other
    // drawers (refused like the storage places above, never moved or dropped silently)
    let old_cols = before.as_deref().and_then(grid_of).map(|(c, _)| c);
    let new_cols = groesse.as_deref().and_then(grid_of).map(|(c, _)| c);
    if let (Some(oc), Some(nc)) = (old_cols, new_cols) {
        if oc != nc && tx.schema.has_col(TABLE, NAMES_COL) {
            if let Some((n, name)) = parse_names(stored.and_then(|r| r.text("namen")).as_deref()).into_iter().next() {
                let by = if tpl.is_some() { "Die Vorlage hat" } else { "Die Größe hat" };
                return Err(conflict(format!(
                    "{by} {nc} statt {oc} Spalten, die Fach-Bezeichnungen lägen dann an anderer Stelle (z. B. „{name}“ an Fach {n:02}): zuerst die Bezeichnungen entfernen"
                )));
            }
        }
    }
    let kind = kind_of(&mut tx, input, stored).await?;
    let mut l = l;
    l.namen = merge_names(&tx, input, stored, groesse.as_deref(), &l)?;
    let mut current = None;
    for r in &rows {
        let Some(id) = r.int("id") else { continue };
        if current.is_none() && own(std::slice::from_ref(r), &guid).is_some() {
            current = Some(id);
        } else {
            crud::delete(&mut tx, TABLE, id).await?;
        }
    }
    for (s, max, what) in [(l.gesperrt_text(), 1000, "Gesperrt"), (l.verbunden_text(), 2000, "Verbunden"), (l.geteilt_text(), 1000, "Geteilt")] {
        if s.len() > max {
            return Err(invalid(format!("Raster zu lang: „{what}“ hat {} Zeichen, höchstens {max} passen", s.len())));
        }
    }
    let text = |s: String| if s.is_empty() { Value::Null } else { Value::Text(s) };
    let mut d = crud::Data::new();
    d.insert("gesperrt".into(), text(l.gesperrt_text()));
    d.insert("verbunden".into(), text(l.verbunden_text()));
    d.insert("geteilt".into(), text(l.geteilt_text()));
    if tx.schema.has_col(TABLE, "Kistenart_ID") {
        d.insert("kistenart_id".into(), kind.map(Value::Int).unwrap_or_else(|| tx.schema.coerce(TABLE, "kistenart_id", Value::Null)));
    }
    if tx.schema.has_col(TABLE, NAMES_COL) {
        d.insert("namen".into(), names_text(&l.namen).map(Value::Text).unwrap_or_else(|| tx.schema.coerce(TABLE, "namen", Value::Null)));
    }
    // the row stays while it holds a layout, the box's kind or a designation
    match (current, l.is_empty() && kind.is_none() && l.namen.is_empty()) {
        (Some(id), true) => {
            crud::delete(&mut tx, TABLE, id).await?;
        }
        (Some(id), false) => {
            d.insert("kiste_guid".into(), guid.map(Value::Text).unwrap_or(Value::Null));
            crud::update(&mut tx, TABLE, id, &d).await?;
        }
        (None, false) => {
            d.insert("kiste_id".into(), Value::Int(kiste_id));
            d.insert("kiste_guid".into(), guid.map(Value::Text).unwrap_or(Value::Null));
            crud::insert(&mut tx, TABLE, &d).await?;
        }
        (None, true) => {}
    }
    tx.commit().await?;
    Ok(l)
}

/// The designations kept with the layout `l` (checked against the grid in
/// `groesse`): the stored ones of compartments that still are drawers, with the
/// ones given in `input` set or removed.
fn merge_names(tx: &Tx, input: &LayoutInput, stored: Option<&Row>, groesse: Option<&str>, l: &Layout) -> Result<BTreeMap<u32, String>> {
    let has = tx.schema.has_col(TABLE, NAMES_COL);
    if !has {
        if input.namen.as_ref().is_some_and(|m| !m.is_empty()) {
            return Err(invalid("Fach-Bezeichnungen gibt es erst mit der ElagER-Erweiterung v16 (Server neu starten)"));
        }
        return Ok(BTreeMap::new());
    }
    let mut names = parse_names(stored.and_then(|r| r.text("namen")).as_deref());
    let grid = groesse.and_then(grid_of);
    // a drawer that is gone (blocked, covered by a join, outside the grid) loses its designation
    if let Some((cols, rows)) = grid {
        names.retain(|&n, _| n <= cols * rows && l.cell(n, cols) == Cell::Free);
    }
    for (k, v) in input.namen.iter().flatten() {
        let n = name_key(k)?;
        let text = v.as_deref().map(str::trim).unwrap_or("");
        if text.is_empty() {
            names.remove(&n);
            continue;
        }
        let Some((cols, rows)) = grid else {
            return Err(invalid("Die Kiste hat kein Fachraster: zuerst in der Größe Spalten × Reihen angeben, z. B. „8x6“"));
        };
        if n > cols * rows {
            return Err(invalid(format!("Fach {n:02} gibt es nicht: die Kiste hat {cols} × {rows} = {} Fächer", cols * rows)));
        }
        match l.cell(n, cols) {
            Cell::Blocked => return Err(invalid(format!("Fach {n:02} ist gesperrt und bekommt keine Bezeichnung"))),
            Cell::Covered(a) => return Err(invalid(format!("Fach {n:02} gehört zum verbundenen Fach {a:02}: dieses benennen"))),
            Cell::Free => {}
        }
        if text.chars().count() > MAX_NAME {
            return Err(invalid(format!("Bezeichnung von Fach {n:02} zu lang ({} Zeichen, höchstens {MAX_NAME})", text.chars().count())));
        }
        names.insert(n, text.to_string());
    }
    Ok(names)
}

/// The stored designations of the compartments of box `kiste_id` (empty without
/// extension v16 or without any).
pub async fn names(db: &Db, kiste_id: i64) -> Result<BTreeMap<u32, String>> {
    if !db.schema().await.has_col(TABLE, NAMES_COL) {
        return Ok(BTreeMap::new());
    }
    let Some(k) = crud::get(db, "kiste", kiste_id).await? else { return Ok(BTreeMap::new()) };
    let rows = db.query(&format!("SELECT * FROM {TABLE} WHERE Kiste_ID = ?"), &[Value::Int(kiste_id)]).await?;
    Ok(own(&rows, &k.text("idguid")).map(|r| parse_names(r.text("namen").as_deref())).unwrap_or_default())
}

/// Sets (or with an empty `name` removes) the designation of one compartment
/// of box `kiste_id`; returns the designation now stored (None: none, the label
/// then follows the contents).
pub async fn set_name(db: &Db, actor: &Actor, kiste_id: i64, fach: &str, name: Option<&str>) -> Result<(u32, Option<String>)> {
    let n = name_key(fach)?;
    let mut m = BTreeMap::new();
    m.insert(n.to_string(), name.map(str::to_string));
    let l = save(db, actor, kiste_id, &LayoutInput { namen: Some(m), ..Default::default() }).await?;
    Ok((n, l.namen.get(&n).cloned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_from_size_text() {
        assert_eq!(grid_of("8x6 + 2 Fächer"), Some((8, 6)));
        assert_eq!(grid_of("5*5 + 2 Fächer"), Some((5, 5)));
        assert_eq!(grid_of("5x10 Einschübe, 300x525 mm"), Some((5, 10)));
        assert_eq!(grid_of("Fächer 2 × 4"), Some((2, 4)));
        assert_eq!(grid_of("300x525 mm"), None);
        assert_eq!(grid_of("1,5x3"), None);
        assert_eq!(grid_of("2x3x4"), None);
        assert_eq!(grid_of("2x4"), Some((2, 4)));
        assert_eq!(grid_of("180x150x36 mm, 2x4"), Some((2, 4)));
        assert_eq!(grid_of(""), None);
        assert_eq!(grid_of("8x6 Möbelgriff"), None);
        assert_eq!(grid_of("8x6 m_"), Some((8, 6)));
        assert_eq!(grid_of("70000x70000"), None);
    }

    #[test]
    fn grid_set_in_size_text() {
        assert_eq!(with_grid("", 4, 3), "4x3");
        assert_eq!(with_grid("Fächer", 4, 3), "4x3 Fächer");
        assert_eq!(with_grid("8x6 Fächer, 300x525 mm", 4, 3), "4x3 Fächer, 300x525 mm");
        assert_eq!(with_grid("300x525 mm", 4, 3), "4x3, 300x525 mm");
        assert_eq!(grid_of(&with_grid("300x525 mm", 4, 3)), Some((4, 3)));
        assert_eq!(with_grid("Fächer 2 × 4 grün", 5, 10), "Fächer 5x10 grün");
    }

    /// A template carries its grid and procurement, checked on save; assigned
    /// to a box it sets the box's grid and layout, refused over stock.
    #[tokio::test]
    async fn template_grid_copied_to_box() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("test");
        let save_t = |id: Option<i64>, v: serde_json::Value| {
            let (db, actor) = (db.clone(), actor.clone());
            async move { super::super::misc::generic_save(&db, &actor, KINDS, id, crud::data_from_json(&v).unwrap()).await }
        };
        let adr = super::super::misc::generic_save(&db, &actor, "adr", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Reichelt", "lieferant": 1})).unwrap()).await.unwrap();
        let maker = super::super::misc::generic_save(&db, &actor, "adr", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Lockweiler", "hersteller": 1})).unwrap()).await.unwrap();
        let tpl = save_t(
            None,
            serde_json::json!({"bezeichnung": "Grüne Kiste", "spalten": 4, "zeilen": 3, "gesperrt": "2", "verbunden": "3-4 5-6 7-8 9-12", "geteilt": "1",
                "lieferant_id": adr, "hersteller_id": maker, "hersteller_url": " https://www.lockweiler-werke.com/to2 ", "produkttyp": "ProfiBox 4x3", "bestellnr": "SK 4x3", "url": "https://example.org/sk", "preis": 4.5}),
        )
        .await
        .unwrap();
        let row = crud::get(&db, KINDS, tpl).await.unwrap().unwrap();
        assert_eq!((row.text("verbunden").as_deref(), row.int("lieferant_id")), (Some("3-4 5-6 7-8 9-12"), Some(adr)));
        assert_eq!(row.text("produkttyp").as_deref(), Some("ProfiBox 4x3"));
        assert_eq!(row.int("hersteller_id"), Some(maker));
        assert_eq!(row.text("hersteller_url").as_deref(), Some("https://www.lockweiler-werke.com/to2"));
        // checked: a layout that does not fit, none without a grid, an unknown supplier, a negative price
        for (v, msg) in [
            (serde_json::json!({"gesperrt": "13"}), "gibt es nicht"),
            (serde_json::json!({"spalten": null}), "Spalten und Zeilen"),
            (serde_json::json!({"zeilen": 0}), "Zeilen"),
            (serde_json::json!({"lieferant_id": 9999}), "9999"),
            (serde_json::json!({"hersteller_id": 9998}), "Hersteller: Adresse #9998"),
            (serde_json::json!({"hersteller_url": "ftp://x"}), "Produkt-Link"),
            // separate roles: the maker is no supplier, the supplier no maker
            (serde_json::json!({"lieferant_id": maker}), "nicht als Lieferant gekennzeichnet"),
            (serde_json::json!({"hersteller_id": adr}), "nicht als Hersteller gekennzeichnet"),
            (serde_json::json!({"preis": -1}), "negativ"),
        ] {
            let e = save_t(Some(tpl), v.clone()).await.unwrap_err().to_string();
            assert!(e.contains(msg), "{v}: {e}");
        }
        // the supplier cannot be deleted while a template names it
        let e = super::super::misc::generic_delete(&db, &actor, "adr", adr).await.unwrap_err().to_string();
        assert!(e.contains("Kistenvorlage"), "{e}");
        // nor the maker
        let e = super::super::misc::generic_delete(&db, &actor, "adr", maker).await.unwrap_err().to_string();
        assert!(e.contains("Kistenvorlage (als Hersteller)"), "{e}");
        let kinds = super::super::misc::box_kinds(&db).await.unwrap();
        assert_eq!(kinds[0].text("lieferant").as_deref(), Some("Reichelt"));
        assert_eq!(kinds[0].text("hersteller").as_deref(), Some("Lockweiler"));

        // a new box from the template: grid into Groesse, layout copied
        let k = super::super::misc::generic_save(&db, &actor, "kiste", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "D-Sub", "groesse": "Fächer, 230x420 mm"})).unwrap()).await.unwrap();
        let l = save(&db, &actor, k, &LayoutInput { kistenart_id: Some(Some(tpl)), ..Default::default() }).await.unwrap();
        assert_eq!((l.gesperrt_text().as_str(), l.verbunden_text().as_str(), l.geteilt_text().as_str()), ("2", "3-4 5-6 7-8 9-12", "1"));
        let kiste = crud::get(&db, "kiste", k).await.unwrap().unwrap();
        assert_eq!(kiste.text("groesse").as_deref(), Some("4x3 Fächer, 230x420 mm"));
        // where to get it: the template's supplier offer (v12), the maker from the template
        super::super::boxoffers::create(&db, &actor, tpl, crud::data_from_json(&serde_json::json!({"lieferant_id": adr, "bestellnr": "SK 4x3"})).unwrap()).await.unwrap();
        let bx = super::super::misc::boxes(&db).await.unwrap();
        let r = bx.iter().find(|r| r.int("id") == Some(k)).unwrap();
        assert_eq!((r.text("bezug_lieferant").as_deref(), r.text("bezug_bestellnr").as_deref()), (Some("Reichelt"), Some("SK 4x3")));
        assert_eq!(r.text("bezug_hersteller").as_deref(), Some("Lockweiler"));

        // a box with stock where the template has none: refused, nothing changes
        let k2 = super::super::misc::generic_save(&db, &actor, "kiste", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Alt", "groesse": "4x6"})).unwrap()).await.unwrap();
        let mut tx = db.begin("test").await.unwrap();
        let typ = crud::insert(&mut tx, "tree_typ", &crate::data! {"bezeichnung" => "Stecker"}).await.unwrap();
        let b = crud::insert(&mut tx, "bauteil", &crate::data! {"bezeichnung" => "D-Sub 9", "tree_typ_id" => typ}).await.unwrap();
        let v = crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "smd" => 0, "status" => 0}).await.unwrap();
        crud::insert(&mut tx, "bauteilkiste", &crate::data! {"kiste_id" => k2, "bauteil_id" => b, "bauteilvariante_id" => v, "lagernr" => "20"}).await.unwrap();
        tx.commit().await.unwrap();
        let e = save(&db, &actor, k2, &LayoutInput { kistenart_id: Some(Some(tpl)), ..Default::default() }).await.unwrap_err().to_string();
        assert!(e.contains("Fach 20"), "{e}");
        assert_eq!(crud::get(&db, "kiste", k2).await.unwrap().unwrap().text("groesse").as_deref(), Some("4x6"));
        // stock in a compartment the template blocks: refused as well
        let mut tx = db.begin("test").await.unwrap();
        tx.execute("UPDATE bauteilkiste SET Lagernr = '02' WHERE Kiste_ID = ?", &[Value::Int(k2)]).await.unwrap();
        tx.commit().await.unwrap();
        let e = save(&db, &actor, k2, &LayoutInput { kistenart_id: Some(Some(tpl)), ..Default::default() }).await.unwrap_err().to_string();
        assert!(e.contains("gesperrt"), "{e}");
        assert_eq!(crud::get(&db, "kiste", k2).await.unwrap().unwrap().text("groesse").as_deref(), Some("4x6"));
        // parts given win over the template's
        let mut tx = db.begin("test").await.unwrap();
        tx.execute("DELETE FROM bauteilkiste WHERE Kiste_ID = ?", &[Value::Int(k2)]).await.unwrap();
        tx.commit().await.unwrap();
        let l = save(&db, &actor, k2, &LayoutInput { kistenart_id: Some(Some(tpl)), gesperrt: Some(String::new()), ..Default::default() }).await.unwrap();
        assert_eq!((l.gesperrt_text().as_str(), l.geteilt_text().as_str()), ("", "1"));

        // the box's own template again changes nothing (an own change stays) …
        save(&db, &actor, k, &LayoutInput { verbunden: Some("3-4".into()), ..Default::default() }).await.unwrap();
        let l = save(&db, &actor, k, &LayoutInput { kistenart_id: Some(Some(tpl)), gesperrt: Some("2".into()), ..Default::default() }).await.unwrap();
        assert_eq!(l.verbunden_text(), "3-4");
        // … unless asked to apply it again
        let l = save(&db, &actor, k, &LayoutInput { kistenart_id: Some(Some(tpl)), apply_template: true, ..Default::default() }).await.unwrap();
        assert_eq!(l.verbunden_text(), "3-4 5-6 7-8 9-12");

        // box fields and template in one transaction: a refused name keeps the template off
        let k3 = super::super::misc::generic_save(&db, &actor, "kiste", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Neu", "groesse": "Fächer"})).unwrap()).await.unwrap();
        let input = LayoutInput { kistenart_id: Some(Some(tpl)), kiste: Some(serde_json::json!({"bezeichnung": "D-Sub"})), ..Default::default() };
        let e = save(&db, &actor, k3, &input).await.unwrap_err().to_string();
        assert!(e.contains("existiert bereits"), "{e}");
        assert_eq!(crud::get(&db, "kiste", k3).await.unwrap().unwrap().text("groesse").as_deref(), Some("Fächer"));
        let input = LayoutInput { kistenart_id: Some(Some(tpl)), kiste: Some(serde_json::json!({"bezeichnung": "D-Sub 2", "lagerort": "Regal"})), ..Default::default() };
        save(&db, &actor, k3, &input).await.unwrap();
        let r = crud::get(&db, "kiste", k3).await.unwrap().unwrap();
        assert_eq!((r.text("bezeichnung").as_deref(), r.text("groesse").as_deref()), (Some("D-Sub 2"), Some("4x3 Fächer")));

        // other columns with numbered stock: refused (the numbers would move)
        let k4 = super::super::misc::generic_save(&db, &actor, "kiste", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Breit", "groesse": "6x2"})).unwrap()).await.unwrap();
        let mut tx = db.begin("test").await.unwrap();
        crud::insert(&mut tx, "bauteilkiste", &crate::data! {"kiste_id" => k4, "bauteil_id" => b, "bauteilvariante_id" => v, "lagernr" => "07"}).await.unwrap();
        tx.commit().await.unwrap();
        let e = save(&db, &actor, k4, &LayoutInput { kistenart_id: Some(Some(tpl)), ..Default::default() }).await.unwrap_err().to_string();
        assert!(e.contains("Spalten"), "{e}");
        // also when the box fields already bring the template's grid (as the browser sends them)
        let input = LayoutInput { kistenart_id: Some(Some(tpl)), kiste: Some(serde_json::json!({"groesse": "4x3"})), ..Default::default() };
        let e = save(&db, &actor, k4, &input).await.unwrap_err().to_string();
        assert!(e.contains("Spalten"), "{e}");
        // a half place in a template compartment that is not split: refused
        let plain = save_t(None, serde_json::json!({"bezeichnung": "Schlicht", "spalten": 6, "zeilen": 2})).await.unwrap();
        let mut tx = db.begin("test").await.unwrap();
        tx.execute("UPDATE bauteilkiste SET Lagernr = '07v' WHERE Kiste_ID = ?", &[Value::Int(k4)]).await.unwrap();
        tx.commit().await.unwrap();
        let e = save(&db, &actor, k4, &LayoutInput { kistenart_id: Some(Some(plain)), ..Default::default() }).await.unwrap_err().to_string();
        assert!(e.contains("nicht vorne/hinten geteilt"), "{e}");
    }

    #[test]
    fn layout_parse_check_and_cells() {
        let l = Layout::parse(Some("46 44-45"), Some("11-13, 3-4 23-24"), Some("16 15")).unwrap();
        assert_eq!(l.gesperrt, [44, 45, 46]);
        assert_eq!(l.verbunden, [(3, 4), (11, 13), (23, 24)]);
        assert_eq!((l.gesperrt_text().as_str(), l.verbunden_text().as_str()), ("44-46", "3-4 11-13 23-24"));
        assert_eq!(Layout { gesperrt: vec![1, 3, 4, 5, 9], ..Layout::default() }.gesperrt_text(), "1 3-5 9");
        l.check(8, 6).unwrap();
        assert_eq!(l.cell(44, 8), Cell::Blocked);
        assert_eq!(l.cell(12, 8), Cell::Covered(11));
        assert_eq!(l.cell(11, 8), Cell::Free);
        assert_eq!(l.cell(10, 8), Cell::Free);
        // a block over two rows: 1-10 in 8 columns is 1, 2, 9, 10
        let r = Layout::parse(None, Some("1-10"), None).unwrap();
        r.check(8, 6).unwrap();
        assert_eq!(r.cell(9, 8), Cell::Covered(1));
        assert_eq!(r.cell(3, 8), Cell::Free);
        for (g, v, msg) in [
            ("49", "", "gibt es nicht"),
            ("", "4-3", "links oben"),
            ("", "4-11", "links oben"), // column 3 is left of column 4
            ("", "5-5", "links oben"),
            ("12", "11-13", "gesperrt"),
            ("", "1-3 2-10", "zwei Verbindungen"),
        ] {
            let e = Layout::parse(Some(g), Some(v), None).unwrap().check(8, 6).unwrap_err().to_string();
            assert!(e.contains(msg), "{g}/{v}: {e}");
        }
        assert!(Layout::parse(Some("x"), None, None).is_err());
        assert!(Layout::parse(None, Some("3"), None).is_err());
        assert!(Layout::parse(Some("0"), None, None).is_err());
        assert_eq!(l.geteilt, [15, 16]);
        for (t, msg) in [("44", "gesperrt"), ("12", "verbundenen Fach 11"), ("49", "gibt es nicht")] {
            let e = Layout::parse(None, Some("11-13"), Some(t)).unwrap();
            let e = Layout { gesperrt: vec![44], ..e }.check(8, 6).unwrap_err().to_string();
            assert!(e.contains(msg), "{t}: {e}");
        }
        assert_eq!(fach_nr("15v"), Some((15, Some('v'))));
        assert_eq!(fach_nr(" 07 H"), Some((7, Some('h'))));
        assert_eq!(fach_nr("A1"), None);
        assert_eq!(fach_nr("v"), None);
        assert_eq!(refusal(&l, 8, "15").as_deref(), Some("Fach 15 ist geteilt: vorne (15v) oder hinten (15h) angeben"));
        assert_eq!(refusal(&l, 8, "15h"), None);
        assert_eq!(refusal(&l, 8, "14v").as_deref(), Some("Fach 14 ist nicht vorne/hinten geteilt"));
        assert_eq!(refusal(&l, 8, "45v").as_deref(), Some("Fach 45v ist gesperrt"));
        assert_eq!(refusal(&l, 8, "45").as_deref(), Some("Fach 45 ist gesperrt"));
        assert_eq!(refusal(&l, 8, "04").as_deref(), Some("Fach 04 gehört zum verbundenen Fach 03"));
        assert_eq!(refusal(&l, 8, "03"), None);
        assert_eq!(refusal(&l, 8, "A1"), None);
    }

    /// `/t/kiste` with `kistenart_id` (misc::save_box): stored with the layout and the
    /// template's grid applied, not silently dropped; an unknown template creates no box.
    #[tokio::test]
    async fn generic_box_create_keeps_its_kind() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("test");
        let data = |v: serde_json::Value| crud::data_from_json(&v).unwrap();
        let save_box = |id: Option<i64>, v: serde_json::Value| {
            let (db, actor) = (db.clone(), actor.clone());
            async move { super::super::misc::save_box(&db, &actor, id, data(v)).await }
        };
        let kind = super::super::misc::generic_save(&db, &actor, KINDS, None, data(serde_json::json!({"bezeichnung": "Assortment", "spalten": 4, "zeilen": 3, "gesperrt": "12"})))
            .await
            .unwrap();
        let kind_of_box = |k: i64| {
            let db = db.clone();
            async move { db.query(&format!("SELECT * FROM {TABLE} WHERE Kiste_ID = ?"), &[Value::Int(k)]).await.unwrap().first().and_then(|r| r.int("kistenart_id")) }
        };
        let k = save_box(None, serde_json::json!({"bezeichnung": "USB Stecker/Buchse", "kistenart_id": kind})).await.unwrap();
        assert_eq!(kind_of_box(k).await, Some(kind), "kind stored");
        let r = crud::get(&db, "kiste", k).await.unwrap().unwrap();
        assert_eq!(r.text("groesse").as_deref().and_then(grid_of), Some((4, 3)), "template grid applied: {r:?}");
        // update: fields and kind together; null clears it
        save_box(Some(k), serde_json::json!({"info": "Regal 2", "kistenart_id": null})).await.unwrap();
        assert_eq!(kind_of_box(k).await, None);
        assert_eq!(crud::get(&db, "kiste", k).await.unwrap().unwrap().text("info").as_deref(), Some("Regal 2"));
        // missing: kept
        save_box(Some(k), serde_json::json!({"kistenart_id": kind})).await.unwrap();
        save_box(Some(k), serde_json::json!({"info": "Regal 3"})).await.unwrap();
        assert_eq!(kind_of_box(k).await, Some(kind));
        // unknown or nonsense template: refused, no box left behind
        let boxes = || {
            let db = db.clone();
            async move { db.scalar("SELECT COUNT(*) FROM kiste", &[]).await.unwrap().as_i64().unwrap() }
        };
        let n = boxes().await;
        let e = save_box(None, serde_json::json!({"bezeichnung": "X", "kistenart_id": 9999})).await.unwrap_err().to_string();
        assert!(e.contains("9999"), "{e}");
        assert!(save_box(None, serde_json::json!({"bezeichnung": "Y", "kistenart_id": "abc"})).await.is_err());
        assert_eq!(boxes().await, n);
        // without the field: a plain box as before
        let plain = save_box(None, serde_json::json!({"bezeichnung": "Plain"})).await.unwrap();
        assert_eq!(kind_of_box(plain).await, None);
    }

    /// Saved per box, refused without grid or over a stock entry, places
    /// refused in blocked/covered compartments, removed with the box.
    #[tokio::test]
    async fn box_kind_set_kept_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("test");
        let gen = |t: &'static str, v: serde_json::Value| {
            let (db, actor) = (db.clone(), actor.clone());
            async move { super::super::misc::generic_save(&db, &actor, t, None, crud::data_from_json(&v).unwrap()).await.unwrap() }
        };
        let kind = gen(KINDS, serde_json::json!({"bezeichnung": "Sortimentskasten", "spalten": 4, "zeilen": 3, "deckel_breite": 120, "deckel_hoehe": 85})).await;
        let k = gen("kiste", serde_json::json!({"bezeichnung": "Kasten", "groesse": "4x3"})).await;
        let kind_of_box = || {
            let db = db.clone();
            async move { db.query(&format!("SELECT * FROM {TABLE} WHERE Kiste_ID = ?"), &[crate::db::Value::Int(k)]).await.unwrap().first().and_then(|r| r.int("kistenart_id")) }
        };
        let rows = || {
            let db = db.clone();
            async move { db.query(&format!("SELECT * FROM {TABLE}"), &[]).await.unwrap().len() }
        };
        // a kind alone keeps the row
        save(&db, &actor, k, &LayoutInput { kistenart_id: Some(Some(kind)), ..Default::default() }).await.unwrap();
        assert_eq!(kind_of_box().await, Some(kind));
        // a layout change leaves the kind as it is
        save(&db, &actor, k, &LayoutInput { gesperrt: Some("12".into()), ..Default::default() }).await.unwrap();
        assert_eq!(kind_of_box().await, Some(kind));
        // an unknown kind is refused, nothing changes
        let e = save(&db, &actor, k, &LayoutInput { kistenart_id: Some(Some(9999)), ..Default::default() }).await.unwrap_err().to_string();
        assert!(e.contains("9999"), "{e}");
        assert_eq!(kind_of_box().await, Some(kind));
        // counted with its box; a row of a box that is gone does not count
        let kinds = super::super::misc::box_kinds(&db).await.unwrap();
        assert_eq!(kinds[0].int("kisten"), Some(1));
        // cleared with the layout: the row goes
        save(&db, &actor, k, &LayoutInput { gesperrt: Some(String::new()), kistenart_id: Some(None), ..Default::default() }).await.unwrap();
        assert_eq!(rows().await, 0);
        // the boxes list carries kind and lid
        save(&db, &actor, k, &LayoutInput { kistenart_id: Some(Some(kind)), ..Default::default() }).await.unwrap();
        let bx = super::super::misc::boxes(&db).await.unwrap();
        let r = bx.iter().find(|r| r.int("id") == Some(k)).unwrap();
        assert_eq!((r.int("kistenart_id"), r.float("deckel_breite"), r.float("deckel_hoehe")), (Some(kind), Some(120.0), Some(85.0)));
        // in use: not deleted; a row left behind by a box EleLa deleted does not count
        let e = super::super::misc::generic_delete(&db, &actor, KINDS, kind).await.unwrap_err().to_string();
        assert!(e.contains("Kiste"), "{e}");
        let mut tx = db.begin("test").await.unwrap();
        crud::insert(&mut tx, TABLE, &crate::data! {"kiste_id" => 9999, "kistenart_id" => kind}).await.unwrap();
        tx.commit().await.unwrap();
        save(&db, &actor, k, &LayoutInput { kistenart_id: Some(None), ..Default::default() }).await.unwrap();
        assert_eq!(super::super::misc::box_kinds(&db).await.unwrap()[0].int("kisten"), Some(0));
        super::super::misc::generic_delete(&db, &actor, KINDS, kind).await.unwrap();
        // the row left behind no longer points at the deleted kind
        let left = db.query(&format!("SELECT * FROM {TABLE} WHERE Kiste_ID = 9999"), &[]).await.unwrap();
        assert_eq!(left[0].int("kistenart_id"), None);
    }

    #[tokio::test]
    async fn save_and_guard() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        for st in crate::db::ddl::raster_statements(db.backend) {
            let r = db.execute_raw(&st).await;
            assert!(r.is_ok() || st.starts_with(crate::db::ddl::TRY), "{st}: {r:?}");
        }
        db.reload_schema().await.unwrap();
        let actor = Actor::new("test");
        let gen = |t: &'static str, v: serde_json::Value| {
            let (db, actor) = (db.clone(), actor.clone());
            async move { super::super::misc::generic_save(&db, &actor, t, None, crud::data_from_json(&v).unwrap()).await.unwrap() }
        };
        let k = gen("kiste", serde_json::json!({"bezeichnung": "Koffer", "groesse": "8x6 + 2 Fächer"})).await;
        let ohne = gen("kiste", serde_json::json!({"bezeichnung": "Karton"})).await;
        let input = |g: &str, v: &str| LayoutInput { gesperrt: Some(g.into()), verbunden: Some(v.into()), geteilt: Some(String::new()), ..Default::default() };
        let e = save(&db, &actor, ohne, &input("1", "")).await.unwrap_err().to_string();
        assert!(e.contains("kein Fachraster"), "{e}");
        let l = save(&db, &actor, k, &input("44-46", "23-24")).await.unwrap();
        assert_eq!(l.gesperrt, [44, 45, 46]);
        // saved again: still one row
        save(&db, &actor, k, &input("44 45 46", "23-24 7-8")).await.unwrap();
        // a part not given stays: only the split changes
        let l = save(&db, &actor, k, &LayoutInput { geteilt: Some("9".into()), ..Default::default() }).await.unwrap();
        assert_eq!((l.gesperrt_text().as_str(), l.verbunden_text().as_str(), l.geteilt_text().as_str()), ("44-46", "7-8 23-24", "9"));
        save(&db, &actor, k, &LayoutInput { geteilt: Some(String::new()), ..Default::default() }).await.unwrap();
        let rows = db.query(&format!("SELECT * FROM {TABLE}"), &[]).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text("verbunden").as_deref(), Some("7-8 23-24"));

        // a storage place
        let mut tx = db.begin("test").await.unwrap();
        let typ = crud::insert(&mut tx, "tree_typ", &crate::data! {"bezeichnung" => "Anzeigen"}).await.unwrap();
        let b = crud::insert(&mut tx, "bauteil", &crate::data! {"bezeichnung" => "5461AB", "tree_typ_id" => typ}).await.unwrap();
        let v = crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "smd" => 0, "status" => 0}).await.unwrap();
        tx.commit().await.unwrap();
        for (f, msg) in [("45", "gesperrt"), ("24", "verbundenen Fach 23")] {
            let e = super::super::stock::create_entry(&db, &actor, v, k, Some(f.into()), None, None).await.unwrap_err().to_string();
            assert!(e.contains(msg), "{f}: {e}");
        }
        // split front/back: only 05v / 05h
        save(&db, &actor, k, &LayoutInput { gesperrt: Some("44-46".into()), verbunden: Some("23-24 7-8".into()), geteilt: Some("5".into()), ..Default::default() }).await.unwrap();
        let e = super::super::stock::create_entry(&db, &actor, v, k, Some("05".into()), None, None).await.unwrap_err().to_string();
        assert!(e.contains("05v"), "{e}");
        let vorne = super::super::stock::create_entry(&db, &actor, v, k, Some("05v".into()), None, None).await.unwrap();
        // no longer split while 05v is used
        let e = save(&db, &actor, k, &input("44-46", "23-24 7-8")).await.unwrap_err().to_string();
        assert!(e.contains("nicht vorne/hinten geteilt"), "{e}");
        super::super::stock::update_entry(&db, &actor, vorne, crud::data_from_json(&serde_json::json!({"kiste_id": ohne})).unwrap()).await.unwrap();
        save(&db, &actor, k, &input("44-46", "23-24 7-8")).await.unwrap();
        let place = super::super::stock::create_entry(&db, &actor, v, k, Some("23".into()), None, None).await.unwrap();
        let e = super::super::stock::update_entry(&db, &actor, place, crud::data_from_json(&serde_json::json!({"lagernr": "46"})).unwrap()).await.unwrap_err().to_string();
        assert!(e.contains("gesperrt"), "{e}");
        // the layout cannot cover the occupied compartment 23
        let e = save(&db, &actor, k, &input("", "22-23")).await.unwrap_err().to_string();
        assert!(e.contains("5461AB"), "{e}");
        // boxes list carries the layout
        let bx = super::super::misc::boxes(&db).await.unwrap();
        let r = bx.iter().find(|r| r.int("id") == Some(k)).unwrap();
        assert_eq!(r.text("gesperrt").as_deref(), Some("44-46"));
        assert_eq!(r.text("verbunden").as_deref(), Some("7-8 23-24"));
        assert!(r.contains_key("geteilt"), "{r:?}");
        // cleared: row gone
        super::super::stock::update_entry(&db, &actor, place, crud::data_from_json(&serde_json::json!({"kiste_id": ohne})).unwrap()).await.unwrap();
        save(&db, &actor, k, &input("", "")).await.unwrap();
        assert!(db.query(&format!("SELECT * FROM {TABLE}"), &[]).await.unwrap().is_empty());
        // removed with the box
        save(&db, &actor, k, &input("1", "")).await.unwrap();
        super::super::misc::generic_delete(&db, &actor, "kiste", k).await.unwrap();
        assert!(db.query(&format!("SELECT * FROM {TABLE}"), &[]).await.unwrap().is_empty());
    }

    /// Every drawer keeps its own designation: set, renamed and removed, one for
    /// a split drawer ("43v" names drawer 43), refused for blocked or covered
    /// compartments, dropped when its drawer goes; it is the compartment label's text.
    #[tokio::test]
    async fn compartment_names_are_stored() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("test");
        assert!(db.schema().await.has_col(TABLE, NAMES_COL));
        let k = super::super::misc::generic_save(&db, &actor, "kiste", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Allit Sorter 2", "groesse": "8x6"})).unwrap()).await.unwrap();
        // contents in both halves of split drawer 43, labelled alike
        save(&db, &actor, k, &LayoutInput { geteilt: Some("43".into()), ..Default::default() }).await.unwrap();
        let mut tx = db.begin("test").await.unwrap();
        let typ = crud::insert(&mut tx, "tree_typ", &crate::data! {"bezeichnung" => "Module"}).await.unwrap();
        for (nr, part) in [("43v", "ESP 8266"), ("43h", "ESP32")] {
            let b = crud::insert(&mut tx, "bauteil", &crate::data! {"bezeichnung" => part, "tree_typ_id" => typ}).await.unwrap();
            let v = crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "smd" => 0, "status" => 0}).await.unwrap();
            crud::insert(&mut tx, "bauteilkiste", &crate::data! {"kiste_id" => k, "bauteil_id" => b, "bauteilvariante_id" => v, "lagernr" => nr, "bezeichnung" => "ESP 8266 ESP32"}).await.unwrap();
        }
        tx.commit().await.unwrap();
        let fach_cells = |db: Db| async move {
            match super::super::boxlabel::job(&db, k, "fach", &["43".to_string()]).await.unwrap().layout {
                crate::domain::render::Layout::Fach { cells, .. } => cells.into_iter().map(|c| (c.nr, c.text)).collect::<Vec<_>>(),
                _ => unreachable!(),
            }
        };
        // without a designation: one field "43", the halves' text once
        assert_eq!(fach_cells(db.clone()).await, vec![("43".to_string(), "ESP 8266 ESP32".to_string())]);
        // asked for by both halves (as from an older compartment window) or for the whole box: still one field "43"
        let one = |cells: Vec<crate::domain::render::Cell>| cells.into_iter().filter(|c| c.nr.starts_with("43")).map(|c| c.nr).collect::<Vec<_>>();
        for wanted in [vec!["43v".to_string(), "43h".to_string()], vec![]] {
            let crate::domain::render::Layout::Fach { cells, .. } = super::super::boxlabel::job(&db, k, "fach", &wanted).await.unwrap().layout else { unreachable!() };
            assert_eq!(one(cells), vec!["43".to_string()], "{wanted:?}");
        }

        // set via the half's number: stored for drawer 43, used by the label
        assert_eq!(set_name(&db, &actor, k, "43v", Some("  ESP-Module ")).await.unwrap(), (43, Some("ESP-Module".into())));
        assert_eq!(names(&db, k).await.unwrap().get(&43).map(String::as_str), Some("ESP-Module"));
        assert_eq!(fach_cells(db.clone()).await, vec![("43".to_string(), "ESP-Module".to_string())]);
        // renamed: persists, the layout stays
        set_name(&db, &actor, k, "43", Some("ESP 8266 / ESP32")).await.unwrap();
        assert_eq!(names(&db, k).await.unwrap().get(&43).map(String::as_str), Some("ESP 8266 / ESP32"));
        let bx = super::super::misc::boxes(&db).await.unwrap();
        let r = bx.iter().find(|r| r.int("id") == Some(k)).unwrap();
        assert_eq!(r.text("geteilt").as_deref(), Some("43"));
        assert_eq!(serde_json::to_value(r.get("fachnamen").unwrap()).unwrap(), serde_json::json!({"43": "ESP 8266 / ESP32"}));
        // an empty drawer gets one too; several at once through the layout input
        let mut m = BTreeMap::new();
        m.insert("2".to_string(), Some("Reserve".to_string()));
        m.insert("7".to_string(), Some("Sensoren".to_string()));
        let l = save(&db, &actor, k, &LayoutInput { namen: Some(m), ..Default::default() }).await.unwrap();
        assert_eq!(l.namen.len(), 3);
        // refused: outside the grid, blocked, covered, too long, no number
        save(&db, &actor, k, &LayoutInput { gesperrt: Some("48".into()), verbunden: Some("11-12".into()), ..Default::default() }).await.unwrap();
        for (f, msg) in [("49", "gibt es nicht"), ("48", "gesperrt"), ("12", "verbundenen Fach 11"), ("x", "keine Fachnummer")] {
            let e = set_name(&db, &actor, k, f, Some("A")).await.unwrap_err().to_string();
            assert!(e.contains(msg), "{f}: {e}");
        }
        let e = set_name(&db, &actor, k, "11", Some(&"x".repeat(MAX_NAME + 1))).await.unwrap_err().to_string();
        assert!(e.contains("zu lang"), "{e}");
        // a drawer that gets blocked loses its designation
        let l = save(&db, &actor, k, &LayoutInput { gesperrt: Some("2 48".into()), ..Default::default() }).await.unwrap();
        assert_eq!(l.namen.keys().copied().collect::<Vec<_>>(), vec![7, 43]);
        // removed: the label follows the contents again
        assert_eq!(set_name(&db, &actor, k, "43", Some("")).await.unwrap(), (43, None));
        assert_eq!(fach_cells(db.clone()).await, vec![("43".to_string(), "ESP 8266 ESP32".to_string())]);
        // a box with designations only keeps its row
        let k2 = super::super::misc::generic_save(&db, &actor, "kiste", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Leer", "groesse": "2x2"})).unwrap()).await.unwrap();
        set_name(&db, &actor, k2, "1", Some("Kleinkram")).await.unwrap();
        assert_eq!(names(&db, k2).await.unwrap().get(&1).map(String::as_str), Some("Kleinkram"));
        set_name(&db, &actor, k2, "1", None).await.unwrap();
        assert!(db.query("SELECT * FROM elager_fachraster WHERE Kiste_ID = ?", &[Value::Int(k2)]).await.unwrap().is_empty());
        // without a grid nothing can be named
        let k3 = super::super::misc::generic_save(&db, &actor, "kiste", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Tüte"})).unwrap()).await.unwrap();
        let e = set_name(&db, &actor, k3, "1", Some("A")).await.unwrap_err().to_string();
        assert!(e.contains("kein Fachraster"), "{e}");
    }

    /// `Namen` is MEDIUMTEXT on MySQL (TEXT stops at 64 KiB), TEXT elsewhere.
    #[test]
    fn names_column_per_dialect() {
        use crate::db::Backend;
        let col = |b| crate::db::ddl::raster_statements(b).into_iter().find(|s| s.contains("ADD COLUMN") && s.contains("Namen")).unwrap();
        assert!(col(Backend::MySql).ends_with("Namen MEDIUMTEXT"), "{}", col(Backend::MySql));
        assert!(col(Backend::Sqlite).ends_with("Namen TEXT"));
        assert!(col(Backend::Postgres).ends_with("Namen TEXT"));
    }

    /// A template with other columns renumbers the drawers: refused while the box
    /// has designations (like storage places), allowed once they are removed; a
    /// template with the same columns keeps them.
    #[tokio::test]
    async fn template_with_other_columns_refused_over_names() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("test");
        let tpl = |v: serde_json::Value| {
            let (db, actor) = (db.clone(), actor.clone());
            async move { super::super::misc::generic_save(&db, &actor, KINDS, None, crud::data_from_json(&v).unwrap()).await.unwrap() }
        };
        let narrow = tpl(serde_json::json!({"bezeichnung": "Schmal", "spalten": 4, "zeilen": 12})).await;
        let same = tpl(serde_json::json!({"bezeichnung": "Gleich", "spalten": 8, "zeilen": 3})).await;
        let k = super::super::misc::generic_save(&db, &actor, "kiste", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Sorter", "groesse": "8x6"})).unwrap()).await.unwrap();
        set_name(&db, &actor, k, "10", Some("Dioden")).await.unwrap();
        let e = save(&db, &actor, k, &LayoutInput { kistenart_id: Some(Some(narrow)), ..Default::default() }).await.unwrap_err().to_string();
        assert!(e.contains("4 statt 8 Spalten") && e.contains("„Dioden“ an Fach 10") && e.contains("Bezeichnungen entfernen"), "{e}");
        // nothing changed
        assert_eq!(crud::get(&db, "kiste", k).await.unwrap().unwrap().text("groesse").as_deref(), Some("8x6"));
        assert_eq!(names(&db, k).await.unwrap().get(&10).map(String::as_str), Some("Dioden"));
        // the same columns (fewer rows): the designation stays
        let l = save(&db, &actor, k, &LayoutInput { kistenart_id: Some(Some(same)), ..Default::default() }).await.unwrap();
        assert_eq!(l.namen.get(&10).map(String::as_str), Some("Dioden"));
        // removed: the narrow template applies
        set_name(&db, &actor, k, "10", None).await.unwrap();
        save(&db, &actor, k, &LayoutInput { kistenart_id: Some(Some(narrow)), ..Default::default() }).await.unwrap();
        assert!(crud::get(&db, "kiste", k).await.unwrap().unwrap().text("groesse").unwrap().starts_with("4x12"));
    }

    /// A v15 database has no `elager_fachraster.Namen`: naming is refused with a
    /// clear message, the layout still saves; the upgrade to v16 adds the column.
    #[tokio::test]
    async fn compartment_names_need_v16() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("test");
        db.execute_raw("ALTER TABLE elager_fachraster DROP COLUMN Namen; UPDATE elager_meta SET val = 15 WHERE name = 'ddl_version'").await.unwrap();
        db.reload_schema().await.unwrap();
        let k = super::super::misc::generic_save(&db, &actor, "kiste", None, crud::data_from_json(&serde_json::json!({"bezeichnung": "Alt", "groesse": "4x3"})).unwrap()).await.unwrap();
        save(&db, &actor, k, &LayoutInput { geteilt: Some("5".into()), ..Default::default() }).await.unwrap();
        assert!(set_name(&db, &actor, k, "5", Some("A")).await.unwrap_err().to_string().contains("v16"));
        assert!(names(&db, k).await.unwrap().is_empty());
        assert!(super::super::misc::boxes(&db).await.unwrap()[0].get("fachnamen").is_none());
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(15));
        // as after a restart: pooled SQLite connections keep statements prepared
        // for the table without the column
        let url = format!("sqlite://{}", dir.path().join("test.sq3").display());
        let db = crate::db::Db::connect(crate::db::ConnectOptions { url, readonly: false, create: false }).await.unwrap();
        assert!(db.schema().await.has_col(TABLE, NAMES_COL));
        set_name(&db, &actor, k, "5", Some("A")).await.unwrap();
        let l = save(&db, &actor, k, &LayoutInput::default()).await.unwrap();
        assert_eq!((l.geteilt_text().as_str(), l.namen.get(&5).map(String::as_str)), ("5", Some("A")));
    }
}
