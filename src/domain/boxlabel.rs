// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Labels of a box put together from the database, as the storage view lays
//! them out: the front label, the contents list for the lid (after the box's
//! compartment grid) and the compartment labels. Printed or previewed by the
//! server (see `render`), so the AI prints them without a browser.

use super::fachraster::{grid_of, Layout as Raster};
use super::kanban::{preview_job, print_job, setup};
use super::render::{Cell, Job, Layout};
use super::{invalid, not_found};
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use std::collections::{BTreeSet, HashSet};

/// One compartment of the box front: its number, place in the grid, span, and
/// what is stored in it (front/back halves of a split one apart).
#[derive(Debug, Clone)]
pub struct Drawer {
    /// The compartment number (`nr` is it as written, e.g. "07")
    #[cfg_attr(not(test), allow(dead_code))]
    pub n: u32,
    pub nr: String,
    pub col: u32,
    pub row: u32,
    pub w: u32,
    pub h: u32,
    pub blocked: bool,
    pub text: String,
    /// Split front/back: (lagernr, text) of `v` and `h`
    pub halves: Option<Vec<(String, String)>>,
    /// Text of the drawer label: one per drawer, a split one too (both halves
    /// together); the drawer's stored designation if it has one
    pub label: String,
    /// The drawer's own designation (extension v16), if one is stored
    #[cfg_attr(not(test), allow(dead_code))]
    pub name: Option<String>,
}

/// The layout made to fit the grid: numbers outside it and joins that are no
/// proper rectangle inside it or overlap an earlier one are dropped (the grid
/// may have changed after the layout was saved).
fn fit(l: &Raster, cols: u32, rows: u32) -> Raster {
    let n = cols * rows;
    let mut taken = HashSet::new();
    let mut verbunden = Vec::new();
    for &(a, b) in &l.verbunden {
        if a == 0 || b > n || a >= b || (a - 1) % cols > (b - 1) % cols {
            continue;
        }
        let m: Vec<u32> = members(a, b, cols).collect();
        if m.iter().any(|x| taken.contains(x)) {
            continue;
        }
        taken.extend(m);
        verbunden.push((a, b));
    }
    Raster {
        gesperrt: l.gesperrt.iter().copied().filter(|&g| g >= 1 && g <= n).collect(),
        verbunden,
        geteilt: l.geteilt.iter().copied().filter(|&g| g >= 1 && g <= n).collect(),
        namen: l.namen.iter().filter(|(&k, _)| k >= 1 && k <= n).map(|(k, v)| (*k, v.clone())).collect(),
    }
}

fn members(a: u32, b: u32, cols: u32) -> impl Iterator<Item = u32> {
    let (ra, ca, rb, cb) = ((a - 1) / cols, (a - 1) % cols, (b - 1) / cols, (b - 1) % cols);
    (ra..=rb).flat_map(move |r| (ca..=cb).map(move |c| r * cols + c + 1))
}

/// What a compartment shows: its contents label (the first entry's
/// `Bezeichnung`), else the parts in it.
fn text_of(items: &[&Row]) -> String {
    if let Some(l) = items.iter().filter_map(|e| e.text("bezeichnung")).map(|s| s.trim().to_string()).find(|s| !s.is_empty()) {
        return l;
    }
    let mut seen = BTreeSet::new();
    let mut names = Vec::new();
    for b in items.iter().filter_map(|e| e.text("bauteil")) {
        if seen.insert(b.clone()) {
            names.push(b);
        }
    }
    names.join(", ")
}

/// The compartments of a box laid out like its front, with their contents.
/// A drawer with a stored designation (`raster.namen`) shows it instead of what
/// its contents suggest. None: the box has no grid ("C x R" in Groesse).
pub fn drawers(groesse: &str, raster: &Raster, contents: &[Row]) -> Option<(u32, u32, Vec<Drawer>)> {
    let (cols, rows) = grid_of(groesse)?;
    // as large as a contents list may be drawn
    if cols == 0 || rows == 0 || cols > super::render::MAX_GRID || rows > super::render::MAX_GRID {
        return None;
    }
    let l = fit(raster, cols, rows);
    let width = (cols * rows).to_string().len().max(2);
    let mut covered = HashSet::new();
    let mut span = std::collections::HashMap::new();
    for &(a, b) in &l.verbunden {
        covered.extend(members(a, b, cols).skip(1));
        span.insert(a, ((b - 1) % cols - (a - 1) % cols + 1, (b - 1) / cols - (a - 1) / cols + 1));
    }
    let mut out = Vec::new();
    for n in 1..=cols * rows {
        if covered.contains(&n) {
            continue;
        }
        let nr = format!("{n:0width$}");
        let blocked = l.gesperrt.contains(&n);
        let (w, h) = span.get(&n).copied().unwrap_or((1, 1));
        let in_cell = |half: Option<char>| -> Vec<&Row> {
            contents
                .iter()
                .filter(|e| e.text("lagernr").as_deref().and_then(super::fachraster::fach_nr) == Some((n, half)))
                .collect()
        };
        let name = (!blocked).then(|| l.namen.get(&n).cloned()).flatten();
        let halves = (l.geteilt.contains(&n) && !blocked).then(|| ['v', 'h'].iter().map(|&x| (format!("{nr}{x}"), text_of(&in_cell(Some(x))))).collect::<Vec<_>>());
        let label = match &halves {
            _ if name.is_some() => name.clone().unwrap_or_default(),
            Some(_) => text_of(&[in_cell(Some('v')), in_cell(Some('h'))].concat()),
            None if blocked => String::new(),
            None => text_of(&in_cell(None)),
        };
        let text = match &halves {
            _ if name.is_some() => name.clone().unwrap_or_default(),
            Some(hs) => hs.iter().filter(|(_, t)| !t.is_empty()).map(|(l, t)| format!("{}: {t}", l.chars().last().unwrap_or(' '))).collect::<Vec<_>>().join(" "),
            None if blocked => String::new(),
            None => text_of(&in_cell(None)),
        };
        out.push(Drawer { n, nr, col: (n - 1) % cols + 1, row: (n - 1) / cols + 1, w, h, blocked, text, halves, label, name });
    }
    Some((cols, rows, out))
}

/// The box row, its compartment layout, its contents and the lid size of its
/// kind (mm, inside), if one is set.
async fn load(db: &Db, box_id: i64) -> Result<(Row, Raster, Vec<Row>, Option<(f64, f64)>)> {
    let k = crate::db::crud::get(db, "kiste", box_id).await?.ok_or_else(|| not_found(format!("Kiste #{box_id} nicht gefunden")))?;
    let mut raster = Raster::default();
    let mut lid = None;
    let schema = db.schema().await;
    if schema.has_table("elager_fachraster") {
        let rows = db.query("SELECT * FROM elager_fachraster WHERE Kiste_ID = ?", &[Value::Int(box_id)]).await?;
        let guid = k.text("idguid");
        if let Some(r) = rows.iter().find(|r| r.text("kiste_guid").is_none() || r.text("kiste_guid") == guid) {
            raster = Raster::parse(r.text("gesperrt").as_deref(), r.text("verbunden").as_deref(), r.text("geteilt").as_deref()).unwrap_or_default();
            raster.namen = super::fachraster::parse_names(r.text("namen").as_deref());
            if let (Some(kind), true) = (r.int("kistenart_id"), schema.has_table("elager_kistenart")) {
                if let Some(a) = crate::db::crud::get(db, "elager_kistenart", kind).await? {
                    let mm = |c: &str| a.float(c).filter(|v| *v > 0.0);
                    lid = mm("deckel_breite").zip(mm("deckel_hoehe"));
                }
            }
        }
    }
    let contents = super::misc::box_contents(db, Some(box_id)).await?;
    Ok((k, raster, contents, lid))
}

/// A label of the box: `kiste` (front), `inhalt` (contents list for the lid)
/// or `fach` (compartment labels; `drawers`: the compartment numbers to print,
/// e.g. "07", "15v" meaning drawer 15 (one label per drawer, a split one too), empty = all).
pub async fn job(db: &Db, box_id: i64, art: &str, drawers_wanted: &[String]) -> Result<Job> {
    let (k, raster, contents, lid) = load(db, box_id).await?;
    // the lid size is that of the contents list only
    let lid = lid.filter(|_| art == "inhalt");
    let title = k.text("bezeichnung").unwrap_or_default();
    let grid = || drawers(&k.text("groesse").unwrap_or_default(), &raster, &contents).ok_or_else(|| invalid(format!("Kiste „{title}“ hat kein Fachraster (Größe „Spalten x Zeilen“, z. B. 8x6, höchstens {m}x{m})", m = super::render::MAX_GRID)));
    let layout = match art {
        "kiste" => Layout::Kiste { title, subtitle: String::new(), code: format!("EL-K{box_id}") },
        "inhalt" => {
            let (cols, rows, ds) = grid()?;
            let cells = ds
                .iter()
                .map(|d| Cell { nr: d.nr.clone(), text: d.text.clone(), col: d.col, row: d.row, w: d.w, h: d.h, blocked: d.blocked })
                .collect();
            Layout::Inhalt { title, cols, rows, cells }
        }
        "fach" => {
            let (_, _, ds) = grid()?;
            // one per compartment, also for a split one (its front has room for one label,
            // with the plain number); none for a blocked one
            let all: Vec<Cell> = ds.iter().filter(|d| !d.blocked).map(|d| Cell { nr: d.nr.clone(), text: d.label.clone(), ..Default::default() }).collect();
            // "13v" / "13h" ask for the label of drawer 13
            let norm = |s: &str| {
                let s = s.trim();
                s.strip_suffix(['v', 'V', 'h', 'H']).unwrap_or(s).trim_start_matches('0').to_lowercase()
            };
            let cells: Vec<Cell> = if drawers_wanted.is_empty() {
                all
            } else {
                let unknown: Vec<&String> = drawers_wanted.iter().filter(|w| !all.iter().any(|c| norm(&c.nr) == norm(w))).collect();
                if !unknown.is_empty() {
                    return Err(invalid(format!("Fach {} gibt es in „{title}“ nicht (gesperrt, überdeckt oder außerhalb)", unknown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))));
                }
                all.into_iter().filter(|c| drawers_wanted.iter().any(|w| norm(w) == norm(&c.nr))).collect()
            };
            Layout::Fach { cells, fw: None, fh: None, turn: false }
        }
        a => return Err(invalid(format!("Unbekannte Etikettenart '{a}' für Kisten (kiste, inhalt, fach)"))),
    };
    Ok(Job { layout, umriss: None, laenge: None, ausrichtung: None, breite: lid.map(|l| l.0), hoehe: lid.map(|l| l.1) })
}

/// Prints a label of the box on the printer and medium set up for it.
#[allow(clippy::too_many_arguments)]
pub async fn print(db: &Db, box_id: i64, art: &str, drawers_wanted: &[String], printer: Option<i64>, medium: Option<i64>, copies: Option<i64>) -> Result<super::printers::PrintReport> {
    let mut j = job(db, box_id, art, drawers_wanted).await?;
    let s = setup(db, "kiste", box_id, printer, medium, &mut j).await?;
    print_job(db, &s, j, copies).await
}

/// The label of the box drawn for its medium, without printing.
pub async fn preview(db: &Db, box_id: i64, art: &str, drawers_wanted: &[String], printer: Option<i64>, medium: Option<i64>) -> Result<super::printers::Preview> {
    let mut j = job(db, box_id, art, drawers_wanted).await?;
    let s = setup(db, "kiste", box_id, printer, medium, &mut j).await?;
    preview_job(db, &s, &j).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data;

    #[test]
    fn drawers_follow_the_grid() {
        let raster = Raster::parse(Some("6"), Some("3-4 7-12"), Some("5")).unwrap();
        let contents = vec![
            data! {"lagernr" => "01", "bauteil" => "LED"},
            data! {"lagernr" => "1", "bauteil" => "LED"},
            data! {"lagernr" => "03", "bauteil" => "LCD", "bezeichnung" => "Displays"},
            data! {"lagernr" => "05v", "bauteil" => "R 10k"},
            data! {"lagernr" => "05h", "bauteil" => "R 1k"},
            data! {"lagernr" => "07", "bauteil" => "TFT"},
        ];
        // 4 × 3: 3-4 joined, 6 blocked, 7-12 a 3 × 2 block (7 8, 11 12 → cols 3..4 rows 2..3)
        let (cols, rows, ds) = drawers("4x3 Fächer", &raster, &contents).unwrap();
        assert_eq!((cols, rows), (4, 3));
        let by = |n: u32| ds.iter().find(|d| d.n == n).unwrap();
        assert_eq!(by(1).text, "LED");
        assert_eq!((by(3).w, by(3).h, by(3).text.as_str()), (2, 1, "Displays"));
        assert!(ds.iter().all(|d| d.n != 4));
        assert!(by(6).blocked && by(6).text.is_empty());
        assert_eq!(by(5).text, "v: R 10k h: R 1k");
        assert_eq!(by(5).halves.as_ref().unwrap()[0].0, "05v");
        // a split drawer still has one label, with both halves' contents
        assert_eq!(by(5).label, "R 10k, R 1k");
        assert_eq!(by(3).label, "Displays");
        assert_eq!((by(7).w, by(7).h), (2, 2));
        assert!(ds.iter().all(|d| ![8, 11, 12].contains(&d.n)));
        assert!(drawers("ohne Raster", &raster, &contents).is_none());
    }

    #[test]
    fn split_drawer_label_takes_the_front_half_first() {
        let raster = Raster::parse(None, None, Some("2")).unwrap();
        // sorted by number like box_contents: the back half comes first
        let contents = vec![data! {"lagernr" => "02h", "bauteil" => "D", "bezeichnung" => "Dioden"}, data! {"lagernr" => "02v", "bauteil" => "R", "bezeichnung" => "Widerstände"}];
        let (_, _, ds) = drawers("2x1 Fächer", &raster, &contents).unwrap();
        assert_eq!(ds.iter().find(|d| d.n == 2).unwrap().label, "Widerstände");
    }

    /// A split drawer gives one field with the plain number; a stored designation
    /// wins over what its contents suggest, for the label and the contents list.
    #[test]
    fn split_drawer_one_field_and_stored_name() {
        let mut raster = Raster::parse(None, None, Some("43")).unwrap();
        let contents = vec![
            data! {"lagernr" => "43v", "bauteil" => "ESP 8266", "bezeichnung" => "ESP 8266 ESP32"},
            data! {"lagernr" => "43h", "bauteil" => "ESP32", "bezeichnung" => "ESP 8266 ESP32"},
        ];
        let (_, _, ds) = drawers("8x6", &raster, &contents).unwrap();
        let d = ds.iter().find(|d| d.n == 43).unwrap();
        assert_eq!((d.nr.as_str(), d.label.as_str(), d.name.as_deref()), ("43", "ESP 8266 ESP32", None));
        assert!(ds.iter().all(|d| !d.nr.ends_with('v') && !d.nr.ends_with('h')));
        raster.namen.insert(43, "ESP-Module".into());
        // a designation of a compartment outside the grid is dropped
        raster.namen.insert(99, "weg".into());
        let (_, _, ds) = drawers("8x6", &raster, &contents).unwrap();
        let d = ds.iter().find(|d| d.n == 43).unwrap();
        assert_eq!((d.label.as_str(), d.text.as_str(), d.name.as_deref()), ("ESP-Module", "ESP-Module", Some("ESP-Module")));
        // an empty drawer can carry a designation as well
        raster.namen.insert(2, "Reserve".into());
        let (_, _, ds) = drawers("8x6", &raster, &contents).unwrap();
        assert_eq!(ds.iter().find(|d| d.n == 2).unwrap().label, "Reserve");
    }

    #[test]
    fn overlapping_or_outside_joins_are_dropped() {
        let l = Raster { gesperrt: vec![99], verbunden: vec![(1, 2), (2, 6), (3, 13)], geteilt: vec![], namen: Default::default() };
        let f = fit(&l, 4, 3);
        assert_eq!(f.verbunden, vec![(1, 2)]);
        assert!(f.gesperrt.is_empty());
    }
}
