// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reads the bill of materials straight from a KiCad schematic (`.kicad_sch`,
//! KiCad 6–10, parsed with konnect-sexp), including hierarchical sub-sheets.
//!
//! Designators are resolved like KiCad does: by walking the sheet hierarchy and
//! taking, for every symbol, the instance entry whose sheet path matches
//! (`/<root uuid>/<sheet uuid>/…`, KiCad 7+), or the root's `symbol_instances`
//! (KiCad 6). The project name stored in the file is not relied upon. Sheet-level
//! "do not populate" / "exclude from BOM" apply to everything below the sheet.

use super::projects::BomRow;
use anyhow::Result;
use konnect_sexp::{parse_sexp, SexpNode};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Real KiCad files nest less than 15 levels; deep input would overflow the
/// recursive parser's stack.
const MAX_NESTING: usize = 200;
/// Largest single schematic file (disk or upload). Real sheets are well below
/// 1 MB; the parsed tree takes many times the file size in memory.
pub const MAX_FILE: u64 = 6 * 1024 * 1024;
/// Total text of all sheets read for one import.
const MAX_TOTAL: usize = 20 * 1024 * 1024;

/// User-input problems are reported as 400, not as server errors.
macro_rules! invalid {
    ($($t:tt)*) => { return Err(super::invalid(format!($($t)*))) };
}
/// Sheet hierarchy depth and total sheet instances (guards against cycles).
const MAX_SHEET_DEPTH: usize = 32;
const MAX_SHEET_INSTANCES: usize = 5000;

/// Parses a KiCad S-expression document after checking size and nesting depth.
pub fn parse(src: &str) -> Result<SexpNode> {
    if src.len() as u64 > MAX_FILE {
        invalid!("Schaltplan ist zu groß ({:.1} MB, höchstens {} MB)", src.len() as f64 / 1_048_576.0, MAX_FILE / 1_048_576);
    }
    check_nesting(src)?;
    parse_sexp(src).map_err(|e| {
        let msg: String = e.to_string().chars().take(200).collect();
        super::invalid(format!("Schaltplan nicht lesbar: {msg}"))
    })
}

fn check_nesting(src: &str) -> Result<()> {
    let (mut depth, mut in_str, mut esc) = (0usize, false, false);
    for c in src.chars() {
        if in_str {
            match (esc, c) {
                (true, _) => esc = false,
                (false, '\\') => esc = true,
                (false, '"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_str = true,
            '(' => {
                depth += 1;
                if depth > MAX_NESTING {
                    invalid!("Schaltplan ist zu tief verschachtelt – keine gültige KiCad-Datei");
                }
            }
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

fn atom(n: &SexpNode, i: usize) -> Option<&str> {
    n.get(i).and_then(SexpNode::as_str)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    pub reference: String,
    pub value: String,
    pub footprint: String,
    pub mpn: String,
}

fn prop(sym: &SexpNode, names: &[&str]) -> String {
    sym.find_all("property")
        .into_iter()
        .find(|p| atom(p, 1).is_some_and(|n| names.iter().any(|w| n.eq_ignore_ascii_case(w))))
        .and_then(|p| atom(p, 2))
        .map(|s| s.trim().to_string())
        .filter(|s| s != "~")
        .unwrap_or_default()
}

fn yes(n: &SexpNode, name: &str) -> Option<bool> {
    n.find_str(name).map(|v| v == "yes")
}

const MPN_FIELDS: &[&str] = &[
    "MPN",
    "Manufacturer Part Number",
    "Manufacturer_Part_Number",
    "Manufacturer_PN",
    "MFR_PN",
    "Mfr. Part #",
    "ArtikelNr",
    "Part Number",
];

/// What was read, plus hints for the user (German, shown in the GUI).
#[derive(Debug, Default)]
pub struct Schematic {
    pub parts: Vec<Part>,
    pub warnings: Vec<String>,
}

/// Loads a sub-sheet named `sheetfile`, referenced from the sheet file `from`:
/// returns the file it was found at and its text; `None` = not found / not allowed.
type Loader<'a> = dyn Fn(&Path, &str) -> Option<(PathBuf, String)> + 'a;

#[derive(Clone, Copy, Default)]
struct Flags {
    dnp: bool,
    exclude: bool,
}

struct Walk<'a> {
    loader: Option<&'a Loader<'a>>,
    /// KiCad 6: `symbol_instances` of the root, "/sheet…/symbol" → reference.
    k6: HashMap<String, String>,
    cache: HashMap<PathBuf, Rc<SexpNode>>,
    /// Text read so far (sub-sheets), against MAX_TOTAL.
    bytes: usize,
    by_ref: BTreeMap<String, Part>,
    instances: usize,
    dnp: usize,
    unannotated: usize,
    warnings: Vec<String>,
}

impl Walk<'_> {
    fn warn(&mut self, w: String) {
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    /// One sheet instance. `path` = KiCad 7+ sheet path (with root uuid),
    /// `k6` = KiCad 6 sheet path (without root).
    fn sheet(&mut self, node: &SexpNode, file: Option<&Path>, path: &str, k6: &str, flags: Flags, depth: usize) -> Result<()> {
        self.instances += 1;
        if self.instances > MAX_SHEET_INSTANCES || depth > MAX_SHEET_DEPTH {
            invalid!("Schaltplan-Hierarchie zu groß oder zyklisch");
        }
        for sym in node.find_all("symbol").into_iter().filter(|s| s.find("lib_id").is_some()) {
            if flags.exclude || yes(sym, "in_bom") == Some(false) {
                continue;
            }
            let uuid = sym.find_str("uuid").unwrap_or("");
            let by_path = sym.find("instances").and_then(|inst| {
                inst.find_all("project")
                    .into_iter()
                    .flat_map(|p| p.find_all("path"))
                    .find(|p| atom(p, 1) == Some(path))
                    .and_then(|p| p.find_str("reference"))
                    .map(str::to_string)
            });
            let reference = by_path
                .or_else(|| self.k6.get(&format!("{k6}/{uuid}")).cloned())
                .unwrap_or_else(|| prop(sym, &["Reference"]));
            if reference.is_empty() || reference.starts_with('#') {
                continue; // power symbols, flags
            }
            if reference.ends_with('?') {
                self.unannotated += 1;
                continue;
            }
            if flags.dnp || yes(sym, "dnp") == Some(true) {
                self.dnp += 1;
                continue;
            }
            let footprint = prop(sym, &["Footprint"]);
            self.add(Part {
                value: prop(sym, &["Value"]),
                footprint: footprint.rsplit_once(':').map(|(_, f)| f.to_string()).unwrap_or(footprint),
                mpn: prop(sym, MPN_FIELDS),
                reference,
            });
        }
        for sh in node.find_all("sheet") {
            let sf = prop(sh, &["Sheetfile", "Sheet file"]).replace('\\', "/");
            if sf.is_empty() {
                continue;
            }
            let child_flags = Flags {
                dnp: flags.dnp || yes(sh, "dnp") == Some(true),
                exclude: flags.exclude || yes(sh, "in_bom") == Some(false),
            };
            let Some(loader) = self.loader else {
                self.warn(format!(
                    "Unterplan „{sf}“ nicht enthalten – beim Hochladen wird nur der Hauptplan gelesen; über den Projektordner werden Unterpläne mitgelesen"
                ));
                continue;
            };
            let Some((child_file, text)) = loader(file.unwrap_or(Path::new("")), &sf) else {
                self.warn(format!("Unterplan „{sf}“ nicht gefunden oder nicht freigegeben"));
                continue;
            };
            let child = match self.cache.get(&child_file) {
                Some(n) => n.clone(),
                None => {
                    self.bytes += text.len();
                    if self.bytes > MAX_TOTAL {
                        invalid!("Schaltpläne zusammen zu groß (höchstens {} MB)", MAX_TOTAL / 1_048_576);
                    }
                    let n = parse(&text)?;
                    if n.head() != Some("kicad_sch") {
                        invalid!("{sf} ist kein KiCad-Schaltplan");
                    }
                    let n = Rc::new(n);
                    self.cache.insert(child_file.clone(), n.clone());
                    n
                }
            };
            let su = sh.find_str("uuid").unwrap_or("");
            self.sheet(&child, Some(&child_file), &format!("{path}/{su}"), &format!("{k6}/{su}"), child_flags, depth + 1)?;
        }
        Ok(())
    }

    /// Multi-unit parts (U1A, U1B …) appear once per unit: one position, fields merged.
    fn add(&mut self, p: Part) {
        let Some(e) = self.by_ref.get_mut(&p.reference) else {
            self.by_ref.insert(p.reference.clone(), p);
            return;
        };
        let mut clash = false;
        for (old, new) in [(&mut e.value, p.value), (&mut e.footprint, p.footprint), (&mut e.mpn, p.mpn)] {
            if old.is_empty() {
                *old = new;
            } else if !new.is_empty() && *old != new {
                clash = true;
            }
        }
        if clash {
            self.warn(format!(
                "Referenz {} kommt mehrfach mit unterschiedlichen Werten vor – nur einmal übernommen",
                p.reference
            ));
        }
    }

    fn finish(mut self) -> Schematic {
        if self.dnp > 0 {
            self.warnings.push(format!("{} Bauteil(e) als „nicht bestücken“ (DNP) markiert – nicht übernommen", self.dnp));
        }
        if self.unannotated > 0 {
            self.warnings.push(format!("{} Bauteil(e) ohne Referenz (z. B. „R?“) – erst in KiCad annotieren", self.unannotated));
        }
        let mut parts: Vec<Part> = self.by_ref.into_values().collect();
        parts.sort_by_cached_key(|p| natural(&p.reference));
        Schematic { parts, warnings: self.warnings }
    }
}

fn walk(root: &SexpNode, file: Option<&Path>, loader: Option<&Loader>) -> Result<Schematic> {
    if root.head() != Some("kicad_sch") {
        invalid!("Die Datei ist kein KiCad-Schaltplan (KiCad 6 oder neuer)");
    }
    let k6 = root
        .find("symbol_instances")
        .map(|si| {
            si.find_all("path")
                .into_iter()
                .filter_map(|p| Some((atom(p, 1)?.to_string(), p.find_str("reference")?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let mut w = Walk {
        loader,
        k6,
        cache: HashMap::new(),
        bytes: 0,
        by_ref: BTreeMap::new(),
        instances: 0,
        dnp: 0,
        unannotated: 0,
        warnings: vec![],
    };
    let root_path = format!("/{}", root.find_str("uuid").unwrap_or(""));
    w.sheet(root, file, &root_path, "", Flags::default(), 0)?;
    Ok(w.finish())
}

fn read_capped(p: &Path) -> Option<String> {
    if std::fs::metadata(p).ok()?.len() > MAX_FILE {
        return None;
    }
    std::fs::read_to_string(p).ok()
}

/// Parts of a schematic and all its sub-sheets. `allowed` decides whether a file
/// may be read (document roots, checked on the canonical path). Sub-sheets are
/// looked up next to the referring sheet, then in the project (root) folder.
pub fn schematic_parts(file: &Path, allowed: &dyn Fn(&Path) -> bool) -> Result<Schematic> {
    let unreadable = |e: std::io::Error| super::invalid(format!("Schaltplan nicht lesbar: {e}"));
    let root_file = std::fs::canonicalize(file).map_err(unreadable)?;
    let len = std::fs::metadata(&root_file).map_err(unreadable)?.len();
    if len > MAX_FILE {
        invalid!("Schaltplan ist zu groß ({:.1} MB, höchstens {} MB)", len as f64 / 1_048_576.0, MAX_FILE / 1_048_576);
    }
    let root = parse(&std::fs::read_to_string(&root_file).map_err(unreadable)?)?;
    let root_dir = root_file.parent().unwrap_or(Path::new("/")).to_path_buf();
    let loader = move |from: &Path, sf: &str| -> Option<(PathBuf, String)> {
        let near = from.parent().map(|d| d.join(sf));
        [near, Some(root_dir.join(sf))].into_iter().flatten().find_map(|cand| {
            let c = std::fs::canonicalize(&cand).ok()?;
            if !c.is_file() || !allowed(&c) {
                return None;
            }
            Some((c.clone(), read_capped(&c)?))
        })
    };
    walk(&root, Some(&root_file), Some(&loader))
}

/// Parts from schematic text (uploaded file): only this sheet, sub-sheets are reported.
pub fn schematic_text(text: &str) -> Result<Schematic> {
    walk(&parse(text)?, None, None)
}

/// The KiCad project to open for a project folder or file: a `.kicad_pro` is taken as
/// it is; a schematic or board opens its sibling `.kicad_pro` if there is one, else
/// itself; in a folder the `.kicad_pro` named like the folder wins, otherwise the
/// first one by name. KiCad's own backups (`*-backups`, `~` files) are skipped.
pub fn project_file(path: &Path) -> Option<PathBuf> {
    let ext = |p: &Path| p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    if path.is_file() {
        return match ext(path).as_deref() {
            Some("kicad_pro") => Some(path.to_path_buf()),
            Some("kicad_sch" | "kicad_pcb") => {
                let pro = path.with_extension("kicad_pro");
                Some(if pro.is_file() { pro } else { path.to_path_buf() })
            }
            _ => None,
        };
    }
    let mut pros: Vec<PathBuf> = std::fs::read_dir(path)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && ext(p).as_deref() == Some("kicad_pro"))
        .filter(|p| !p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('~') || n.starts_with('_')))
        .collect();
    pros.sort();
    let folder = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_lowercase();
    let same = pros.iter().position(|p| p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.to_lowercase() == folder));
    match same {
        Some(i) => Some(pros.swap_remove(i)),
        None => pros.into_iter().next(),
    }
}

/// Sort key for designators: C2 before C10.
pub fn natural(r: &str) -> (String, u64, String) {
    let prefix: String = r.chars().take_while(|c| !c.is_ascii_digit()).collect();
    let rest = &r[prefix.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (prefix, digits.parse().unwrap_or(0), rest[digits.len()..].to_string())
}

/// BOM lines grouped like a KiCad BOM export (one line per value/footprint/MPN
/// with all its designators), so each part type is matched against stock once.
/// Designators stay as they are – no CSV round trip that would split "SW1-4".
pub fn to_rows(parts: &[Part]) -> Vec<BomRow> {
    let mut rows: Vec<BomRow> = vec![];
    for p in parts {
        match rows.iter_mut().find(|r| r.value == p.value && r.footprint == p.footprint && r.mpn == p.mpn) {
            Some(r) => r.refs.push(p.reference.clone()),
            None => rows.push(BomRow {
                refs: vec![p.reference.clone()],
                value: p.value.clone(),
                footprint: p.footprint.clone(),
                mpn: p.mpn.clone(),
            }),
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(s: &Schematic) -> Vec<&str> {
        s.parts.iter().map(|p| p.reference.as_str()).collect()
    }

    const FLAT: &str = r##"(kicad_sch (version 20250114) (generator "eeschema") (uuid "root")
      (lib_symbols (symbol "Device:R" (property "Reference" "R" (at 0 0 0)) (property "Value" "R" (at 0 0 0))))
      (symbol (lib_id "Device:R") (unit 1) (in_bom yes) (on_board yes) (dnp no) (uuid "s1")
        (property "Reference" "R1" (at 0 0 0)) (property "Value" "10k" (at 0 0 0))
        (property "Footprint" "Resistor_SMD:R_0805_2012Metric" (at 0 0 0)) (property "MPN" "RC0805FR-0710KL" (at 0 0 0))
        (instances (project "demo" (path "/root" (reference "R1") (unit 1)))))
      (symbol (lib_id "Amp:AD823") (unit 1) (in_bom yes) (uuid "s2") (property "Reference" "U1" (at 0 0 0)) (property "Value" "AD823" (at 0 0 0)) (property "Footprint" "" (at 0 0 0)))
      (symbol (lib_id "Amp:AD823") (unit 2) (in_bom yes) (uuid "s3") (property "Reference" "U1" (at 0 0 0)) (property "Value" "AD823" (at 0 0 0)) (property "Footprint" "Package_DIP:DIP-8_W7.62mm" (at 0 0 0)))
      (symbol (lib_id "power:GND") (unit 1) (in_bom yes) (property "Reference" "#PWR01" (at 0 0 0)) (property "Value" "GND" (at 0 0 0)))
      (symbol (lib_id "Device:C") (unit 1) (in_bom no) (property "Reference" "C9" (at 0 0 0)))
      (symbol (lib_id "Device:C") (unit 1) (dnp yes) (property "Reference" "C8" (at 0 0 0)))
      (symbol (lib_id "Switch:SW") (unit 1) (in_bom yes) (property "Reference" "SW1-4" (at 0 0 0)) (property "Value" "DIP" (at 0 0 0)))
      (symbol (lib_id "Device:R") (unit 1) (in_bom yes) (property "Reference" "R?" (at 0 0 0)) (property "Value" "x \"q\" (" (at 0 0 0))))"##;

    #[test]
    fn flat_sheet() {
        let s = schematic_text(FLAT).unwrap();
        assert_eq!(refs(&s), ["R1", "SW1-4", "U1"]);
        assert_eq!(s.warnings.len(), 2, "{:?}", s.warnings); // DNP + unannotated
        assert_eq!(s.parts[0].footprint, "R_0805_2012Metric");
        assert_eq!(s.parts[0].mpn, "RC0805FR-0710KL");
        // unit A had no footprint, unit B has one: merged
        assert_eq!(s.parts[2].footprint, "DIP-8_W7.62mm");
        // designators are not split
        let rows = to_rows(&s.parts);
        assert_eq!(rows.iter().map(|r| r.refs.len()).sum::<usize>(), 3);
        assert!(rows.iter().any(|r| r.refs == ["SW1-4"]));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("elager-kicad-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        d
    }

    // Sheet "kanal" placed three times (C excluded from BOM). The second instance
    // is stored under project "" (KiCad does that); there is also a stale path of
    // a deleted sheet and an entry of a foreign project.
    const TOP: &str = r##"(kicad_sch (version 1) (uuid "root")
      (symbol (lib_id "Device:R") (in_bom yes) (uuid "r1") (property "Reference" "R1" (at 0 0 0)) (property "Value" "10k" (at 0 0 0)) (property "Footprint" "R:R_0805" (at 0 0 0)))
      (sheet (uuid "shA") (property "Sheetname" "A" (at 0 0 0)) (property "Sheetfile" "sub/kanal.kicad_sch" (at 0 0 0)))
      (sheet (uuid "shB") (dnp no) (property "Sheetname" "B" (at 0 0 0)) (property "Sheetfile" "sub/kanal.kicad_sch" (at 0 0 0)))
      (sheet (uuid "shC") (in_bom no) (property "Sheetname" "C" (at 0 0 0)) (property "Sheetfile" "sub/kanal.kicad_sch" (at 0 0 0)))
      (sheet (uuid "shD") (property "Sheetname" "Fehlt" (at 0 0 0)) (property "Sheetfile" "fehlt.kicad_sch" (at 0 0 0))))"##;
    const KANAL: &str = r##"(kicad_sch (version 1) (uuid "kanal")
      (symbol (lib_id "Device:R") (in_bom yes) (uuid "r10") (property "Reference" "R10" (at 0 0 0)) (property "Value" "10k" (at 0 0 0)) (property "Footprint" "R:R_0805" (at 0 0 0))
        (instances
          (project "top" (path "/root/shA" (reference "R10") (unit 1)) (path "/root/geloescht" (reference "R77") (unit 1)) (path "/root/shC" (reference "R30") (unit 1)))
          (project "" (path "/root/shB" (reference "R20") (unit 1)))
          (project "anderes" (path "/x/y" (reference "R99") (unit 1)))))
      (sheet (uuid "leaf") (property "Sheetname" "L" (at 0 0 0)) (property "Sheetfile" "sub/leaf.kicad_sch" (at 0 0 0))))"##;
    const LEAF: &str = r##"(kicad_sch (version 1) (uuid "leaf")
      (symbol (lib_id "Device:C") (in_bom yes) (uuid "c1") (property "Reference" "C1" (at 0 0 0)) (property "Value" "100n" (at 0 0 0))
        (instances (project "top" (path "/root/shA/leaf" (reference "C1") (unit 1)) (path "/root/shB/leaf" (reference "C2") (unit 1))))))"##;

    #[test]
    fn hierarchy_by_sheet_path() {
        let d = tmp("h");
        // file named differently from the project in the instances ("top")
        std::fs::write(d.join("umbenannt.kicad_sch"), TOP).unwrap();
        std::fs::write(d.join("sub/kanal.kicad_sch"), KANAL).unwrap();
        // "sub/leaf.kicad_sch" is relative to the project folder, not to sub/ (KiCad style)
        std::fs::write(d.join("sub/leaf.kicad_sch"), LEAF).unwrap();
        let s = schematic_parts(&d.join("umbenannt.kicad_sch"), &|_| true).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        // shA → R10/C1, shB (project "") → R20/C2, shC excluded from BOM, no R77/R99
        assert_eq!(refs(&s), ["C1", "C2", "R1", "R10", "R20"]);
        assert!(s.warnings.iter().any(|w| w.contains("fehlt.kicad_sch")), "{:?}", s.warnings);
        let rows = to_rows(&s.parts);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].refs, ["R1", "R10", "R20"]);
    }

    #[test]
    fn sheet_dnp_applies_below() {
        let d = tmp("dnp");
        std::fs::write(d.join("top.kicad_sch"), TOP.replace(r#"(uuid "shB") (dnp no)"#, r#"(uuid "shB") (dnp yes)"#)).unwrap();
        std::fs::write(d.join("sub/kanal.kicad_sch"), KANAL).unwrap();
        std::fs::write(d.join("sub/leaf.kicad_sch"), LEAF).unwrap();
        let s = schematic_parts(&d.join("top.kicad_sch"), &|_| true).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(refs(&s), ["C1", "R1", "R10"]);
        assert!(s.warnings.iter().any(|w| w.contains("DNP")));
    }

    #[test]
    fn sub_sheet_outside_allowed_is_skipped() {
        let d = tmp("deny");
        std::fs::write(d.join("top.kicad_sch"), TOP).unwrap();
        std::fs::write(d.join("sub/kanal.kicad_sch"), KANAL).unwrap();
        let s = schematic_parts(&d.join("top.kicad_sch"), &|p| !p.ends_with("kanal.kicad_sch")).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(refs(&s), ["R1"]);
    }

    #[test]
    fn kicad6_symbol_instances() {
        let d = tmp("k6");
        let top = r##"(kicad_sch (version 20211123) (uuid "root")
          (sheet (uuid "shA") (property "Sheet file" "k.kicad_sch" (id 1) (at 0 0 0)))
          (sheet (uuid "shB") (property "Sheet file" "k.kicad_sch" (id 1) (at 0 0 0)))
          (symbol_instances (path "/shA/r" (reference "R1") (unit 1)) (path "/shB/r" (reference "R2") (unit 1))))"##;
        let k = r##"(kicad_sch (version 20211123) (uuid "k")
          (symbol (lib_id "Device:R") (in_bom yes) (uuid "r") (property "Reference" "R?" (id 0) (at 0 0 0)) (property "Value" "1k" (id 1) (at 0 0 0))))"##;
        std::fs::write(d.join("top.kicad_sch"), top).unwrap();
        std::fs::write(d.join("k.kicad_sch"), k).unwrap();
        let s = schematic_parts(&d.join("top.kicad_sch"), &|_| true).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(refs(&s), ["R1", "R2"]);
    }

    #[test]
    fn self_referencing_sheet_is_stopped() {
        let d = tmp("cycle");
        let top = r##"(kicad_sch (version 1) (uuid "root")
          (sheet (uuid "s") (property "Sheetfile" "top.kicad_sch" (at 0 0 0))))"##;
        std::fs::write(d.join("top.kicad_sch"), top).unwrap();
        let e = schematic_parts(&d.join("top.kicad_sch"), &|_| true).unwrap_err();
        std::fs::remove_dir_all(&d).unwrap();
        assert!(e.to_string().contains("zyklisch"));
    }

    #[test]
    fn upload_reports_sub_sheets_and_rejects_bombs() {
        let s = schematic_text(TOP).unwrap();
        assert_eq!(refs(&s), ["R1"]);
        assert_eq!(s.warnings.len(), 2, "{:?}", s.warnings); // one per sub-sheet file
        let bomb = format!("(kicad_sch {}", "(".repeat(30_000));
        assert!(schematic_text(&bomb).unwrap_err().to_string().contains("verschachtelt"));
        // parentheses inside strings do not count
        assert!(check_nesting(&format!("(a \"{}\")", "(".repeat(1000))).is_ok());
        assert!(schematic_text("(kicad_pcb (version 1))").is_err());
    }

    #[test]
    fn finds_project_file() {
        let d = tmp("pro");
        assert_eq!(project_file(&d), None);
        let name = d.file_name().unwrap().to_str().unwrap().to_string();
        std::fs::write(d.join("andere.kicad_pro"), "{}").unwrap();
        std::fs::write(d.join("~gesperrt.kicad_pro"), "{}").unwrap();
        assert_eq!(project_file(&d), Some(d.join("andere.kicad_pro")));
        // the project named like its folder wins
        std::fs::write(d.join(format!("{name}.kicad_pro")), "{}").unwrap();
        assert_eq!(project_file(&d), Some(d.join(format!("{name}.kicad_pro"))));
        // a schematic opens its sibling project, a lone board opens itself
        std::fs::write(d.join("andere.kicad_sch"), "").unwrap();
        assert_eq!(project_file(&d.join("andere.kicad_sch")), Some(d.join("andere.kicad_pro")));
        std::fs::write(d.join("sub/einzeln.kicad_pcb"), "").unwrap();
        assert_eq!(project_file(&d.join("sub/einzeln.kicad_pcb")), Some(d.join("sub/einzeln.kicad_pcb")));
        std::fs::write(d.join("liesmich.txt"), "").unwrap();
        assert_eq!(project_file(&d.join("liesmich.txt")), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["R10", "R2", "C1", "R1"];
        v.sort_by(|a, b| natural(a).cmp(&natural(b)));
        assert_eq!(v, ["C1", "R1", "R2", "R10"]);
    }
}

/// Manual check against real projects: `ELAGER_KICAD_SCH=/path/x.kicad_sch cargo test real_schematic -- --ignored --nocapture`
#[cfg(test)]
#[test]
#[ignore]
fn real_schematic() {
    let f = std::env::var("ELAGER_KICAD_SCH").expect("ELAGER_KICAD_SCH");
    let s = schematic_parts(Path::new(&f), &|_| true).unwrap();
    let refs: Vec<&str> = s.parts.iter().map(|p| p.reference.as_str()).collect();
    println!("REFS {}", refs.join(","));
    println!("WARN {:?}", s.warnings);
}
