// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Matches BOM lines (KiCad values and footprints) against parts in stock.
//!
//! KiCad writes `33k`, `3p3`, `10 uF / 50V` and footprints like
//! `R_Axial_DIN0207_L6.3mm_D2.5mm_P10.16mm_Horizontal`; EleLa users name parts
//! `R 33 KOhm` or `100nF` and keep one variant per package (`0207`, `0805`,
//! `DIP 8`). Values are therefore compared as electrical quantities (kind +
//! number), part numbers by a normalised name, and packages token by token.
//!
//! A wrong part in a bill of materials is worse than none: whenever the choice
//! is not clear (several candidates without a fitting package, potentiometers,
//! arrays, NTCs …) no match is made.

use crate::db::{Db, Row, RowExt};
use anyhow::Result;
use std::collections::HashMap;

/// What a value measures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Ohm,
    Farad,
    Henry,
}

/// "33k" → 33000 Ω, "4k7"/"4M7" → 4700 / 4.7e6, "3p3" → 3.3e-12 F, "10 uF / 50V" → 1e-5 F,
/// "100n 50V" → 1e-7, "R 33 KOhm" → 33000 Ω, "1,0 MOhm" → 1e6 Ω, "100R"/"0R" → Ω.
/// The kind comes from the unit or, without one, from `hint` (designator prefix /
/// category). Lower-case `m` is milli, upper-case `M` mega. "10MHz", "12 V",
/// "TL082" are no passive values (`None`).
pub fn parse_value(s: &str, hint: Option<Kind>) -> Option<(f64, Kind)> {
    let mut s = s.trim().replace(',', ".").replace(['µ', 'μ'], "u").replace('Ω', "Ohm");
    let mut hint = hint;
    // EleLa resistor naming: "R 33 KOhm"
    if let Some(rest) = s.strip_prefix("R ").or_else(|| s.strip_prefix("r ")) {
        if rest.starts_with(|c: char| c.is_ascii_digit()) {
            s = rest.to_string();
            hint = Some(Kind::Ohm);
        }
    }
    // only the first quantity: "10 uF / 50V" → "10 uF", "100/1%" → "100"
    let s = s.split(['/', '(']).next()?.trim();
    // "33 KOhm", "10 uF": number and unit separated by a space; "100n 50V": stop at the space
    let mut words = s.split_whitespace();
    let first = words.next()?;
    let t = if first.chars().all(|c| c.is_ascii_digit() || c == '.') {
        match words.next() {
            Some(w) if w.starts_with(|c: char| c.is_alphabetic()) => format!("{first}{w}"),
            _ => first.to_string(),
        }
    } else {
        first.to_string()
    };
    let num_end = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
    if num_end == 0 {
        return None;
    }
    let int_part: f64 = t[..num_end].parse().ok()?;
    let mut value = int_part;
    let mut rest = &t[num_end..];
    let mut ohm_letter = false;
    if let Some(c) = rest.chars().next() {
        let lower_rest = rest.to_lowercase();
        let mult = match c {
            'p' | 'P' => Some(1e-12),
            'n' | 'N' => Some(1e-9),
            'u' | 'U' => Some(1e-6),
            'm' if lower_rest.starts_with("meg") => Some(1e6),
            'm' => Some(1e-3),
            'M' => Some(1e6),
            'k' | 'K' => Some(1e3),
            'G' => Some(1e9),
            'r' | 'R' if !lower_rest.starts_with("rd") => {
                ohm_letter = true;
                Some(1.0)
            }
            _ => None,
        };
        if let Some(m) = mult {
            let skip = if lower_rest.starts_with("meg") { 3 } else { 1 };
            let after = &rest[skip..];
            let dig_end = after.find(|ch: char| !ch.is_ascii_digit()).unwrap_or(after.len());
            let frac = if dig_end > 0 && !t[..num_end].contains('.') {
                format!("0.{}", &after[..dig_end]).parse::<f64>().ok()?
            } else {
                0.0
            };
            value = (int_part + frac) * m;
            rest = &after[dig_end..];
        }
    }
    let rest = rest.to_lowercase();
    let kind = match rest.as_str() {
        "" if ohm_letter => Some(Kind::Ohm),
        "" => hint,
        "ohm" | "ohms" | "r" => Some(Kind::Ohm),
        "f" => Some(Kind::Farad),
        "h" => Some(Kind::Henry),
        _ => None, // "hz", "v", "w", "rd" …: not a passive value
    };
    kind.map(|k| (value, k))
}

/// Kind implied by a designator: R1 → Ω, C3 → F, L2 → H. Arrays (RN), potentiometers
/// (RV/VR), thermistors (TH/RT) and everything else have none.
pub fn kind_of_ref(r: &str) -> Option<Kind> {
    let p: String = r.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_uppercase();
    match p.as_str() {
        "R" => Some(Kind::Ohm),
        "C" => Some(Kind::Farad),
        "L" => Some(Kind::Henry),
        _ => None,
    }
}

enum Category {
    Kind(Kind),
    /// Resistive or capacitive, but not a plain resistor/capacitor (poti, NTC, array …).
    Exclude,
    Unknown,
}

/// Words marking resistive/capacitive parts that are not plain R/C/L (category or part name).
const EXCLUDE: &[&str] = &[
    "poti", "potentiom", "trimm", "ntc", "ptc", "ldr", "foto", "photo", "varistor", "heiz", "sensor", "thermist", "netzwerk", "array",
    "sicherung", "fuse", "shunt", "dms", "drehko", "variabel",
];

fn excluded(s: &str) -> bool {
    let s = s.to_lowercase();
    EXCLUDE.iter().any(|w| s.contains(w))
}

fn category(c: &str) -> Category {
    let c = c.to_lowercase();
    if excluded(&c) {
        Category::Exclude
    } else if c.contains("widerst") || c.contains("resistor") {
        Category::Kind(Kind::Ohm)
    } else if c.contains("kondens") || c.contains("elko") || c.contains("capacitor") {
        Category::Kind(Kind::Farad)
    } else if c.contains("indukt") || c.contains("spule") || c.contains("drossel") || c.contains("inductor") {
        Category::Kind(Kind::Henry)
    } else {
        Category::Unknown
    }
}

/// Kind for a part: its own category decides; only an unknown category falls back to the parent.
/// `Err(())` = excluded from value matching.
fn part_kind(typ: Option<&str>, parent: Option<&str>) -> Result<Option<Kind>, ()> {
    for c in [typ, parent].into_iter().flatten() {
        match category(c) {
            Category::Kind(k) => return Ok(Some(k)),
            Category::Exclude => return Err(()),
            Category::Unknown => {}
        }
    }
    Ok(None)
}

fn same_value(a: f64, b: f64) -> bool {
    if a == 0.0 || b == 0.0 {
        return a == b;
    }
    ((a - b) / a).abs() < 1e-6
}

/// Part numbers compared without case, spaces, dashes and dots: "BSS 123" = "BSS123".
pub fn name_key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

fn pkg_key(s: &str) -> String {
    // "SO 08" / "SOIC-8" → "so8", "DIP 8" → "dip8", "TO-92" → "to92", sizes like "0805" keep their zeros
    let k = name_key(s).replace("soic", "so");
    let letters: String = k.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    if letters.is_empty() {
        return k;
    }
    let digits = k[letters.len()..].trim_start_matches('0');
    format!("{letters}{digits}")
}

/// Does the KiCad footprint fit the EleLa package name?
/// `R_Axial_DIN0207_L6.3mm…` fits `0207`, `DIP-8_W7.62mm` fits `DIP 8`,
/// `TO-92_Wide` fits `TO-92`, `TO-220-3_Vertical` fits `TO-220`, `C_0805_2012Metric`
/// fits `0805`. Arrays (`R_Array_…_4x0603`) never fit a single-part package.
pub fn footprint_fits(footprint: &str, package: &str) -> bool {
    let p = pkg_key(package);
    if p.is_empty() || !p.chars().any(|c| c.is_ascii_digit()) {
        return false; // "DUMMY", "Axial", "Radial": too unspecific
    }
    let lower = footprint.to_lowercase();
    if lower.contains("array") || lower.contains("network") {
        return false;
    }
    let numeric = p.chars().all(|c| c.is_ascii_digit());
    footprint.split(['_', ' ']).filter(|t| !t.is_empty()).any(|tok| {
        // same package with the usual pin count / exposed pad spelled out
        let tl = tok.to_lowercase();
        let base = tl.strip_suffix("-3").or_else(|| tl.strip_suffix("-1ep")).unwrap_or(&tl);
        let exact = pkg_key(tok) == p || pkg_key(base) == p;
        let size_code = numeric && {
            let k = name_key(tok);
            // "DIN0207" → 0207, but not "4x0603"
            k.ends_with(&p) && k.len() <= p.len() + 3 && k[..k.len() - p.len()].chars().all(|c| c.is_ascii_alphabetic())
        };
        exact || size_code
    })
}

/// Footprint name without its library ("Package_TO_SOT_SMD:TO-252-2" → "to-252-2").
fn fp_name(f: &str) -> String {
    super::ecad::split_ref(f).1.to_lowercase()
}

#[derive(Debug, Clone)]
struct Variant {
    id: i64,
    package: String,
    /// KiCad footprint names of the package (gehause.LibraryRef, without library), lower case
    footprints: Vec<String>,
    key: String,
    stock: f64,
}

#[derive(Debug, Clone)]
struct Part {
    id: i64,
    key: String,
    value: Option<(f64, Kind)>,
    variants: Vec<Variant>,
}

/// Result for one BOM line.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub part_id: i64,
    pub variant_id: Option<i64>,
    pub by: &'static str,
}

/// All parts and variants, loaded once per import.
pub struct Stock {
    parts: Vec<Part>,
    /// normalised article number → (part index, variant index)
    articles: HashMap<String, (usize, usize)>,
}

impl Stock {
    pub async fn load(db: &Db) -> Result<Stock> {
        let parts = db
            .query(
                "SELECT b.ID, b.Bezeichnung, t.Bezeichnung AS typ, tp.Bezeichnung AS typ2 FROM bauteil b \
                 LEFT JOIN tree_typ t ON t.ID = b.tree_typ_ID LEFT JOIN tree_typ tp ON tp.ID = t.ID_ID \
                 WHERE COALESCE(b.Geloescht, 0) = 0",
                &[],
            )
            .await?;
        // older EleLa databases have no gehause.LibraryRef
        let fp_col = if db.schema().await.has_col("gehause", "libraryref") { "g.LibraryRef" } else { "NULL" };
        let variants = db
            .query(
                &format!("SELECT v.ID, v.Bauteil_ID, v.Bezeichnung, v.ArtikelNr, v.ArtikelNr2, g.Bezeichnung AS gehause, {fp_col} AS gehause_ref, \
                 (SELECT COALESCE(SUM(k.Menge), 0) FROM bauteilkiste k WHERE k.BauteilVariante_ID = v.ID) AS menge \
                 FROM bauteilvariante v LEFT JOIN gehause g ON g.ID = v.Gehause_ID WHERE COALESCE(v.Geloescht, 0) = 0"),
                &[],
            )
            .await?;
        Ok(Stock::from_rows(&parts, &variants))
    }

    fn from_rows(parts: &[Row], variants: &[Row]) -> Stock {
        let mut out: Vec<Part> = Vec::with_capacity(parts.len());
        let mut index: HashMap<i64, usize> = HashMap::new();
        for r in parts {
            let (Some(id), Some(name)) = (r.int("id"), r.text("bezeichnung")) else { continue };
            // "47k Poti" in a plain resistor category is still no resistor
            let value = match part_kind(r.text("typ").as_deref(), r.text("typ2").as_deref()) {
                Ok(hint) if !excluded(&name) => parse_value(&name, hint),
                _ => None,
            };
            index.insert(id, out.len());
            out.push(Part { id, key: name_key(&name), value, variants: vec![] });
        }
        let mut articles = HashMap::new();
        for v in variants {
            let (Some(id), Some(pid)) = (v.int("id"), v.int("bauteil_id")) else { continue };
            let Some(&pi) = index.get(&pid) else { continue };
            let arts: Vec<String> = [v.text("artikelnr"), v.text("artikelnr2")].into_iter().flatten().map(|a| name_key(&a)).filter(|a| !a.is_empty()).collect();
            let vi = out[pi].variants.len();
            for a in arts {
                articles.entry(a).or_insert((pi, vi));
            }
            out[pi].variants.push(Variant {
                id,
                package: v.text("gehause").unwrap_or_default(),
                footprints: super::ecad::footprint_slots(v.get("gehause_ref")).into_iter().map(|(_, f)| fp_name(&f)).filter(|f| !f.is_empty()).collect(),
                key: v.text("bezeichnung").map(|b| name_key(&b)).unwrap_or_default(),
                stock: v.float("menge").unwrap_or(0.0),
            });
        }
        Stock { parts: out, articles }
    }

    /// Best match for one BOM line, or `None` when there is none or it is ambiguous.
    pub fn find(&self, value: &str, footprint: &str, mpn: &str, first_ref: &str) -> Option<Hit> {
        // 1) manufacturer part number against the variants' article numbers
        if !mpn.trim().is_empty() {
            if let Some(&(pi, vi)) = self.articles.get(&name_key(mpn)) {
                let p = &self.parts[pi];
                return Some(Hit { part_id: p.id, variant_id: Some(p.variants[vi].id), by: "mpn" });
            }
        }
        if value.trim().is_empty() {
            return None;
        }
        // the package's own footprints (gehause.LibraryRef) first, then its name
        let fp = fp_name(footprint);
        let fits = |v: &Variant| !footprint.is_empty() && ((!fp.is_empty() && v.footprints.contains(&fp)) || footprint_fits(footprint, &v.package));
        let best_variant = |p: &Part, only: Option<&str>| -> Option<usize> {
            (0..p.variants.len())
                .filter(|&i| only.is_none_or(|k| p.variants[i].key == k || p.key == k))
                .filter(|&i| fits(&p.variants[i]))
                .max_by(|&a, &b| p.variants[a].stock.total_cmp(&p.variants[b].stock))
        };
        // 2) electrical value of the same kind
        if let Some((want, kind)) = parse_value(value, kind_of_ref(first_ref)) {
            let cands: Vec<&Part> = self.parts.iter().filter(|p| p.value.is_some_and(|(v, k)| k == kind && same_value(v, want))).collect();
            return choose(&cands, |p| best_variant(p, None), "wert+gehäuse", "wert (Gehäuse fehlt)");
        }
        // potentiometers, arrays, thermistors with a plain value (RV1 "10k", RN1 "4k7"): no guessing by name.
        // Other designators keep the name match (D1 "1N4148", U1 "555").
        let prefix: String = first_ref.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_uppercase();
        if (prefix.starts_with('R') || prefix == "VR" || prefix == "TH") && parse_value(value, Some(Kind::Ohm)).is_some() {
            return None;
        }
        // 3) part number against part and variant names
        let key = name_key(value);
        if key.is_empty() {
            return None;
        }
        let cands: Vec<&Part> = self
            .parts
            .iter()
            .filter(|p| p.value.is_none() && (p.key == key || p.variants.iter().any(|v| v.key == key)))
            .collect();
        choose(&cands, |p| best_variant(p, Some(&key)), "name+gehäuse", "name (Gehäuse fehlt)")
    }
}

/// Prefers a candidate with a variant in the fitting package (most stock); a part
/// without one is only taken when it is the only candidate.
fn choose(cands: &[&Part], variant: impl Fn(&Part) -> Option<usize>, with: &'static str, without: &'static str) -> Option<Hit> {
    let with_pkg: Vec<(&Part, usize)> = cands.iter().filter_map(|p| variant(p).map(|v| (*p, v))).collect();
    if let Some((p, v)) = with_pkg.into_iter().max_by(|a, b| a.0.variants[a.1].stock.total_cmp(&b.0.variants[b.1].stock)) {
        return Some(Hit { part_id: p.id, variant_id: Some(p.variants[v].id), by: with });
    }
    match cands {
        [p] => Some(Hit { part_id: p.id, variant_id: None, by: without }),
        _ => None, // none, or ambiguous
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Value;

    fn val(s: &str, hint: Option<Kind>) -> Option<(f64, Kind)> {
        parse_value(s, hint)
    }
    fn is(s: &str, hint: Option<Kind>, want: f64, k: Kind) {
        let (v, kk) = val(s, hint).unwrap_or_else(|| panic!("{s}: None"));
        assert!(same_value(v, want) && kk == k, "{s}: {v} {kk:?}, erwartet {want} {k:?}");
    }

    #[test]
    fn values() {
        let ohm = Some(Kind::Ohm);
        let f = Some(Kind::Farad);
        is("33k", ohm, 33e3, Kind::Ohm);
        is("R 33 KOhm", None, 33e3, Kind::Ohm);
        is("R 1,0 MOhm", None, 1e6, Kind::Ohm);
        is("R 4,7 KOhm", None, 4.7e3, Kind::Ohm);
        is("4k7", ohm, 4.7e3, Kind::Ohm);
        is("4M7", ohm, 4.7e6, Kind::Ohm);
        is("2M2", ohm, 2.2e6, Kind::Ohm);
        is("1M/1%", ohm, 1e6, Kind::Ohm);
        is("1meg", ohm, 1e6, Kind::Ohm);
        is("1k0", ohm, 1e3, Kind::Ohm);
        is("100", ohm, 100.0, Kind::Ohm);
        is("100R", None, 100.0, Kind::Ohm);
        is("0R", None, 0.0, Kind::Ohm);
        is("2R2", None, 2.2, Kind::Ohm);
        is("R 100 Ohm", None, 100.0, Kind::Ohm);
        is("47k 0.25W", ohm, 47e3, Kind::Ohm);
        is("4k7 5%", ohm, 4.7e3, Kind::Ohm);
        is("4k7 1W", ohm, 4.7e3, Kind::Ohm);
        is("3p3", f, 3.3e-12, Kind::Farad);
        is("10 uF / 50V", None, 1e-5, Kind::Farad);
        is("100n 50V", f, 1e-7, Kind::Farad);
        is("10u 16V", f, 1e-5, Kind::Farad);
        is("4.7uF", None, 4.7e-6, Kind::Farad);
        is("100 nF", None, 1e-7, Kind::Farad);
        is("1µ5", f, 1.5e-6, Kind::Farad);
        is("47u", f, 47e-6, Kind::Farad);
        is("100nF", None, 1e-7, Kind::Farad);
        is("10mH", None, 1e-2, Kind::Henry);
        assert_eq!(val("10MHz", None), None);
        assert_eq!(val("16MHz", Some(Kind::Henry)), None);
        assert_eq!(val("TL082", None), None);
        assert_eq!(val("12 V", None), None);
        assert_eq!(val("BC547", ohm), None);
        assert_eq!(val("RD", None), None);
        assert_eq!(val("DNP", ohm), None);
        assert_eq!(val("~", ohm), None);
        assert_eq!(val("10k", None), None); // no kind without hint
        // multibyte characters after "R" must not panic
        assert_eq!(val("Röhre ECC83", None), None);
        assert_eq!(val("R–Netz", None), None);
        assert_eq!(val("r€", None), None);
    }

    #[test]
    fn packages() {
        assert!(footprint_fits("R_Axial_DIN0207_L6.3mm_D2.5mm_P15.24mm_Horizontal", "0207"));
        assert!(!footprint_fits("R_Axial_DIN0309_L9.0mm_D3.2mm_P2.54mm_Vertical", "0207"));
        assert!(footprint_fits("C_0805_2012Metric", "0805"));
        assert!(footprint_fits("DIP-8_W7.62mm", "DIP 8"));
        assert!(!footprint_fits("DIP-8_W7.62mm", "DIP 18"));
        assert!(footprint_fits("TO-92_Wide", "TO-92"));
        assert!(footprint_fits("TO-220-3_Vertical", "TO-220"));
        assert!(footprint_fits("SOT-23-3", "SOT 23"));
        assert!(footprint_fits("QFN-32-1EP_5x5mm_P0.5mm", "QFN32"));
        assert!(footprint_fits("SOIC-8_3.9x4.9mm_P1.27mm", "SO 08"));
        assert!(footprint_fits("SOT-23", "SOT 23"));
        assert!(!footprint_fits("SOT-23-5", "SOT 23"));
        assert!(footprint_fits("D_DO-41_SOD81_P10.16mm_Horizontal", "DO 41"));
        assert!(!footprint_fits("R_0805_2012Metric", "DUMMY"));
        assert!(!footprint_fits("R_Axial_DIN0207", "Axial"));
        assert!(!footprint_fits("R_Array_Convex_4x0603", "0603"));
    }

    fn row(kv: &[(&str, Value)]) -> Row {
        kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    fn stock() -> Stock {
        use Value::{Float as F, Int as I, Null as N, Text as T};
        let t = |s: &str| T(s.into());
        let p = |id: i64, name: &str, typ: &str, parent: Value| row(&[("id", I(id)), ("bezeichnung", t(name)), ("typ", t(typ)), ("typ2", parent)]);
        let parts = vec![
            p(21, "R 33 KOhm", "Widerstände", N),
            p(22, "R 10 KOhm", "Widerstände", N),
            p(30, "100nF", "Keramische Kondensatoren", N),
            p(31, "100n", "Folienkondensatoren", N),
            p(40, "BSS 123", "MOSFET-N", N),
            p(41, "BC547", "NPN", N),
            p(50, "33p", "Keramische Kondensatoren", N),
            p(60, "10k", "Trimmpotis", t("Widerstände")),
            p(61, "10k", "NTC-Widerstände", N),
            p(62, "10k", "Potentiometer", t("Widerstände")),
            p(70, "10mH", "Drosseln", N),
            p(80, "100u", "Elkos", N),
            p(81, "100µF", "Keramische Kondensatoren", N),
            p(90, "R 4,7 mOhm", "Shunt-Widerstände", N),
            p(42, "1N4148", "Dioden", N),
            p(43, "555", "Timer", N),
            p(44, "47k Poti", "Widerstände", N),
            p(45, "Röhre ECC83", "Röhren", N),
            p(46, "r€", "Widerstände", N),
            p(47, "AMS1117CD-5.0", "Spannungsregler", N),
        ];
        let v = |id: i64, part: i64, name: Value, pkg: &str, art: Value, stock: f64| {
            row(&[("id", I(id)), ("bauteil_id", I(part)), ("bezeichnung", name), ("artikelnr", art), ("artikelnr2", N), ("gehause", t(pkg)), ("menge", F(stock))])
        };
        let variants = vec![
            v(38, 21, N, "0207", N, 0.0),
            v(39, 21, N, "0805", N, 5.0),
            v(26, 22, N, "0603", N, 9.0),
            v(70, 30, N, "0805", N, 100.0),
            v(71, 31, N, "RM5", N, 3.0),
            v(80, 40, N, "SOT 23", t("BSS123LT1G"), 10.0),
            v(85, 41, t("BC547B"), "TO-92", N, 20.0),
            v(90, 60, N, "0805", N, 1.0),
        ];
        let mut variants = variants;
        // package without a name match, known by its footprints (gehause.LibraryRef)
        let mut dpack = v(406, 47, N, "D-PACK", N, 0.0);
        dpack.insert("gehause_ref".into(), t(r#"{"F1": "Package_TO_SOT_SMD:TO-252-2", "F2": "Package_TO_SOT_SMD:TO-252-3_TabPin2", "F3": "Lib:", "note": "x"}"#));
        variants.push(dpack);
        Stock::from_rows(&parts, &variants)
    }

    #[test]
    fn matching() {
        let s = stock();
        // value + package: KiCad "33k" on DIN0207 → R 33 KOhm, variant 0207
        assert_eq!(s.find("33k", "R_Axial_DIN0207_L6.3mm_D2.5mm_P15.24mm", "", "R1"), Some(Hit { part_id: 21, variant_id: Some(38), by: "wert+gehäuse" }));
        // package not in stock: part only (single candidate)
        assert_eq!(s.find("33k", "R_Axial_DIN0309_L9.0mm", "", "R1"), Some(Hit { part_id: 21, variant_id: None, by: "wert (Gehäuse fehlt)" }));
        // a 33 pF capacitor is not the 33 kΩ resistor
        assert_eq!(s.find("33p", "C_Disc_D5.0mm", "", "C1").map(|h| h.part_id), Some(50));
        // same value twice: the one with the fitting package wins …
        assert_eq!(s.find("100n", "C_0805_2012Metric", "", "C5"), Some(Hit { part_id: 30, variant_id: Some(70), by: "wert+gehäuse" }));
        // … without a fitting package it is ambiguous: no match
        assert_eq!(s.find("100n", "C_Disc_D5.0mm", "", "C5"), None);
        assert_eq!(s.find("100u", "C_0805_2012Metric", "", "C1"), None);
        // trimmer/NTC/poti under "Widerstände" never stand in for a resistor
        assert_eq!(s.find("10k", "R_0805_2012Metric", "", "R1"), Some(Hit { part_id: 22, variant_id: None, by: "wert (Gehäuse fehlt)" }));
        assert_eq!(s.find("10k", "R_0603_1608Metric", "", "R1"), Some(Hit { part_id: 22, variant_id: Some(26), by: "wert+gehäuse" }));
        // potentiometer / array designators: no guessing, not even by name
        assert_eq!(s.find("10k", "Potentiometer_Piher", "", "RV1"), None);
        assert_eq!(s.find("10k", "R_Array_Convex_4x0603", "", "RN1"), None);
        // a crystal is no choke
        assert_eq!(s.find("10MHz", "Crystal_HC49", "", "Y1"), None);
        // mega is not milli
        assert_eq!(s.find("4M7", "R_0805", "", "R9"), None);
        // part numbers, normalised; variant names count too
        assert_eq!(s.find("BSS123", "SOT-23", "", "Q1"), Some(Hit { part_id: 40, variant_id: Some(80), by: "name+gehäuse" }));
        assert_eq!(s.find("BC547B", "TO-92_Wide", "", "Q2"), Some(Hit { part_id: 41, variant_id: Some(85), by: "name+gehäuse" }));
        assert_eq!(s.find("BC547B", "SOT-23", "", "Q2"), Some(Hit { part_id: 41, variant_id: None, by: "name (Gehäuse fehlt)" }));
        // the package's own footprints count, with or without library, any case
        assert_eq!(s.find("AMS1117CD-5.0", "Package_TO_SOT_SMD:TO-252-3_TabPin2", "", "U2"), Some(Hit { part_id: 47, variant_id: Some(406), by: "name+gehäuse" }));
        assert_eq!(s.find("AMS1117CD-5.0", "to-252-2", "", "U2"), Some(Hit { part_id: 47, variant_id: Some(406), by: "name+gehäuse" }));
        assert_eq!(s.find("AMS1117CD-5.0", "TO-263-2", "", "U2"), Some(Hit { part_id: 47, variant_id: None, by: "name (Gehäuse fehlt)" }));
        // an empty footprint name never fits
        assert_eq!(s.find("AMS1117CD-5.0", "X:", "", "U2"), Some(Hit { part_id: 47, variant_id: None, by: "name (Gehäuse fehlt)" }));
        // numbers that look like values are still part numbers outside R designators
        assert_eq!(s.find("1N4148", "D_DO-35", "", "D1").map(|h| h.part_id), Some(42));
        assert_eq!(s.find("555", "DIP-8_W7.62mm", "", "U1").map(|h| h.part_id), Some(43));
        // a "47k Poti" filed under resistors is no resistor
        assert_eq!(s.find("47k", "R_0805", "", "R3"), None);
        // MPN wins
        assert_eq!(s.find("whatever", "", "BSS123LT1G", "Q1").map(|h| h.by), Some("mpn"));
        assert_eq!(s.find("TL082", "DIP-8_W7.62mm", "", "U2"), None);
    }
}
