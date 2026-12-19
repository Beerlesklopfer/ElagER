// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! ECAD data of the variants of a part, as EleLa stores it:
//! - schematic symbol at the variant: `bauteilvariante.Library` + `LibraryRef`
//!   (KiCad: `<Library>:<Symbol>`),
//! - footprints at the variant's package: `gehause.LibraryRef`, a JSON object
//!   `{"F1": "<Library>:<Footprint>", "F2": …}` (one entry per footprint),
//! - 3D models are not in the database: they are read from the footprint files,
//! - CAD files linked directly to the variant (ElagER table `elager_cad`, see
//!   `cadfiles`), independent of a package.
//!
//! Symbols and footprints are resolved against the local KiCad library tables
//! (`sym-lib-table`, `fp-lib-table` of the newest KiCad version in the user's
//! config folder) with KiCad's path variables (`kicad_common.json`, process
//! environment, install defaults).

use super::{cadfiles, not_found, parts};
use crate::files::FileAccess;
use crate::db::{Db, RowExt, Value};
use anyhow::Result;
use konnect_sexp::{parse_sexp, SexpNode};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Library files above this size are not read (a symbol library is a few MB).
const MAX_LIB_FILE: u64 = 64 * 1024 * 1024;
/// Footprint files above this size are not parsed.
const MAX_FP_FILE: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LibRef {
    /// as stored, `<Library>:<Name>`
    pub reference: String,
    pub library: String,
    pub name: String,
    /// the library is in KiCad's library table
    pub library_known: bool,
    /// symbol/footprint file (resolved), if the library is known
    pub file: Option<String>,
    /// the symbol/footprint exists in its library
    pub found: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Model {
    /// as written in the footprint (with path variables)
    pub path: String,
    /// resolved path; None if a variable is unknown (e.g. ${KIPRJMOD})
    pub file: Option<String>,
    pub found: bool,
    /// inside the released document folders (`--doc-root`), so it can be served
    pub allowed: bool,
    /// the 3D viewer can show it (mesh or STEP)
    pub viewable: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Footprint {
    /// key in gehause.LibraryRef (F1, F2, …)
    pub slot: String,
    #[serde(flatten)]
    pub lib: LibRef,
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VariantCad {
    pub variant_id: i64,
    pub gehause_id: Option<i64>,
    pub gehause: Option<String>,
    /// raw values of the variant (for editing)
    pub library: Option<String>,
    pub library_ref: Option<String>,
    pub symbol: Option<LibRef>,
    pub footprints: Vec<Footprint>,
    /// CAD files linked directly to the variant (`elager_cad`)
    pub files: Vec<cadfiles::CadFile>,
    /// gehause.LibraryRef as stored if it is a JSON object: saving replaces only
    /// the footprint slots shown and keeps every other key
    pub package_ref: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PartCad {
    /// KiCad config folder whose library tables were used; None if not found
    /// or resolution is off (server in the network without token)
    pub kicad_config: Option<String>,
    pub resolved: bool,
    /// table `elager_cad` exists (ElagER extension v2), files can be linked
    pub files_available: bool,
    /// installed ElagER extension version (None: not installed)
    pub extension_version: Option<i64>,
    pub variants: Vec<VariantCad>,
}

/// The local KiCad libraries: path variables and library tables.
#[derive(Debug, Default)]
pub struct KicadLibs {
    pub config_dir: Option<PathBuf>,
    vars: HashMap<String, String>,
    sym: HashMap<String, String>,
    fp: HashMap<String, String>,
    /// symbol library files read during this request (one read per file, not per variant)
    sym_files: std::cell::RefCell<HashMap<PathBuf, Option<std::rc::Rc<String>>>>,
}

/// KiCad's config root (holds one folder per version, e.g. `10.0`).
fn config_root() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("kicad"))
    } else if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Preferences/kicad"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| home.map(|h| h.join(".config"))).map(|c| c.join("kicad"))
    }
}

/// Newest version folder (`10.0` before `9.0`) that has a library table.
fn newest_config(root: &Path) -> Option<(PathBuf, u32)> {
    let mut best: Option<((u32, u32), PathBuf)> = None;
    for e in std::fs::read_dir(root).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let mut it = name.split('.');
        let (Some(Ok(maj)), Some(Ok(min))) = (it.next().map(str::parse::<u32>), it.next().map(str::parse::<u32>)) else { continue };
        let dir = e.path();
        if !dir.join("fp-lib-table").is_file() && !dir.join("sym-lib-table").is_file() {
            continue;
        }
        if best.as_ref().is_none_or(|(v, _)| (maj, min) > *v) {
            best = Some(((maj, min), dir));
        }
    }
    best.map(|((maj, _), d)| (d, maj))
}

/// Install defaults for KiCad's library variables (used when neither the
/// environment nor kicad_common.json set them), and `ELAGER_LIB` for the users'
/// own libraries when this server keeps them ([`crate::library`]).
fn default_vars(major: u32, elager_lib: Option<&Path>) -> Vec<(String, String)> {
    let share = if cfg!(windows) {
        format!("C:\\Program Files\\KiCad\\{major}.0\\share\\kicad")
    } else if cfg!(target_os = "macos") {
        "/Applications/KiCad/KiCad.app/Contents/SharedSupport".to_string()
    } else {
        "/usr/share/kicad".to_string()
    };
    let sep = if cfg!(windows) { "\\" } else { "/" };
    let mut out: Vec<(String, String)> = [("SYMBOL_DIR", "symbols"), ("FOOTPRINT_DIR", "footprints"), ("3DMODEL_DIR", "3dmodels")]
        .iter()
        .map(|(k, d)| (format!("KICAD{major}_{k}"), format!("{share}{sep}{d}")))
        .collect();
    if let Some(lib) = elager_lib {
        out.push(("ELAGER_LIB".into(), lib.display().to_string()));
    }
    out
}

/// Reads `(lib (name …) (type …) (uri …))` entries; nested tables (type "Table") are followed.
fn read_table(file: &Path, vars: &HashMap<String, String>, out: &mut HashMap<String, String>, depth: u32) {
    if depth > 4 {
        return;
    }
    let Ok(text) = std::fs::read_to_string(file) else { return };
    let Ok(tree) = parse_sexp(&text) else { return };
    for lib in tree.find_all("lib") {
        let (Some(name), Some(uri)) = (lib.find_str("name"), lib.find_str("uri")) else { continue };
        if lib.find_str("disabled").is_some() || lib.find("disabled").is_some() {
            continue;
        }
        if lib.find_str("type").is_some_and(|t| t.eq_ignore_ascii_case("table")) {
            if let Some(p) = expand(uri, vars) {
                let p = PathBuf::from(p);
                let p = if p.is_relative() { file.parent().unwrap_or(Path::new(".")).join(p) } else { p };
                read_table(&p, vars, out, depth + 1);
            }
            continue;
        }
        // the first entry of a name wins, like in KiCad
        out.entry(name.to_string()).or_insert_with(|| uri.to_string());
    }
}

/// Replaces `${VAR}` and `$(VAR)`; None if a variable is unknown.
pub fn expand(s: &str, vars: &HashMap<String, String>) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let close = match after.chars().next() {
            Some('{') => '}',
            Some('(') => ')',
            _ => {
                out.push('$');
                rest = after;
                continue;
            }
        };
        let end = after.find(close)?;
        let name = &after[1..end];
        out.push_str(vars.get(name)?);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

impl KicadLibs {
    pub fn load() -> KicadLibs {
        let Some((dir, major)) = config_root().as_deref().and_then(newest_config) else { return KicadLibs::default() };
        let mut vars: HashMap<String, String> = default_vars(major, crate::library::checkout_dir()).into_iter().collect();
        if let Ok(text) = std::fs::read_to_string(dir.join("kicad_common.json")) {
            if let Ok(j) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(m) = j.pointer("/environment/vars").and_then(|v| v.as_object()) {
                    for (k, v) in m {
                        if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                            vars.insert(k.clone(), s.trim_end_matches(['/', '\\']).to_string());
                        }
                    }
                }
            }
        }
        // the process environment overrides KiCad's settings, as in KiCad
        for (k, v) in std::env::vars() {
            if (k.starts_with("KICAD") || k == "ELAGER_LIB") && !v.is_empty() {
                vars.insert(k, v);
            }
        }
        let (mut sym, mut fp) = (HashMap::new(), HashMap::new());
        read_table(&dir.join("sym-lib-table"), &vars, &mut sym, 0);
        read_table(&dir.join("fp-lib-table"), &vars, &mut fp, 0);
        KicadLibs { config_dir: Some(dir), vars, sym, fp, ..Default::default() }
    }

    fn lib_path(&self, table: &HashMap<String, String>, lib: &str) -> Option<Option<PathBuf>> {
        table.get(lib).map(|uri| expand(uri, &self.vars).map(PathBuf::from))
    }

    pub fn symbol(&self, reference: &str) -> LibRef {
        let (library, name) = split_ref(reference);
        let mut r = LibRef { reference: reference.to_string(), library: library.clone(), name: name.clone(), library_known: false, file: None, found: false };
        let Some(path) = self.lib_path(&self.sym, &library) else { return r };
        r.library_known = true;
        let Some(path) = path else { return r };
        if !safe_name(&name) {
            return r;
        }
        // KiCad 9+: a symbol library may be a folder with one file per symbol
        let file = if path.is_dir() { path.join(format!("{name}.kicad_sym")) } else { path };
        r.found = !name.is_empty() && self.file_has_symbol(&file, &name);
        r.file = Some(file.display().to_string());
        r
    }

    pub fn footprint(&self, slot: &str, reference: &str) -> Footprint {
        let (library, name) = split_ref(reference);
        let mut lib = LibRef { reference: reference.to_string(), library: library.clone(), name: name.clone(), library_known: false, file: None, found: false };
        let mut models = Vec::new();
        if let Some(path) = self.lib_path(&self.fp, &library) {
            lib.library_known = true;
            if let Some(dir) = path.filter(|_| safe_name(&name)) {
                let file = dir.join(format!("{name}.kicad_mod"));
                lib.found = !name.is_empty() && file.is_file();
                if lib.found {
                    models = footprint_models(&file).into_iter().map(|p| self.model(&p, &dir)).collect();
                }
                lib.file = Some(file.display().to_string());
            }
        }
        Footprint { slot: slot.to_string(), lib, models }
    }

    fn model(&self, path: &str, fp_dir: &Path) -> Model {
        let file = expand(path, &self.vars).map(PathBuf::from).map(|p| if p.is_relative() { fp_dir.join(p) } else { p });
        let found = file.as_ref().is_some_and(|p| p.is_file());
        Model { path: path.to_string(), file: file.map(|p| p.display().to_string()), found, allowed: false, viewable: false }
    }
}

/// `Lib:Name` → (Lib, Name); without a colon the whole text is the name.
pub fn split_ref(r: &str) -> (String, String) {
    match r.trim().split_once(':') {
        Some((l, n)) => (l.trim().to_string(), n.trim().to_string()),
        None => (String::new(), r.trim().to_string()),
    }
}

impl KicadLibs {
    /// Whether a `.kicad_sym` file defines the top-level symbol `name`; each file is
    /// read once per request.
    fn file_has_symbol(&self, file: &Path, name: &str) -> bool {
        let text = self
            .sym_files
            .borrow_mut()
            .entry(file.to_path_buf())
            .or_insert_with(|| {
                if std::fs::metadata(file).map(|m| m.len() > MAX_LIB_FILE).unwrap_or(true) {
                    return None;
                }
                std::fs::read_to_string(file).ok().map(std::rc::Rc::new)
            })
            .clone();
        let Some(text) = text else { return false };
        let quoted = name.replace('\\', "\\\\").replace('"', "\\\"");
        text.contains(&format!("(symbol \"{quoted}\""))
    }
}

/// A symbol or footprint name is a file name in its library: no path separators
/// and no `..`, so a reference can never point outside the library.
fn safe_name(name: &str) -> bool {
    !name.contains(['/', '\\']) && !name.contains("..")
}

/// The `(model "<path>" …)` entries of a footprint file.
pub fn footprint_models(file: &Path) -> Vec<String> {
    if std::fs::metadata(file).map(|m| m.len() > MAX_FP_FILE).unwrap_or(true) {
        return vec![];
    }
    let Ok(text) = std::fs::read_to_string(file) else { return vec![] };
    let Ok(tree) = parse_sexp(&text) else { return vec![] };
    tree.find_all("model")
        .into_iter()
        .filter(|m| !model_hidden(m))
        .filter_map(|m| m.get(1).and_then(SexpNode::as_str).map(str::to_string))
        .collect()
}

/// A footprint's 3D model is hidden by `(hide yes)` (KiCad 8+) or by the bare atom
/// `hide` (older format); `(hide no)` is visible.
fn model_hidden(m: &SexpNode) -> bool {
    m.find_str("hide") == Some("yes") || m.children().is_some_and(|c| c.iter().skip(2).any(|n| matches!(n, SexpNode::Atom(a) if a == "hide")))
}

/// A footprint slot key of gehause.LibraryRef: `F<n>`. Other keys are kept as they are.
pub fn is_slot(k: &str) -> bool {
    k.len() > 1 && k.starts_with('F') && k[1..].bytes().all(|b| b.is_ascii_digit())
}

/// gehause.LibraryRef as JSON object, if it is one.
pub fn package_ref_object(v: Option<&Value>) -> Option<serde_json::Value> {
    let j = match v? {
        Value::Json(j) => j.clone(),
        other => serde_json::from_str::<serde_json::Value>(other.to_text()?.trim()).ok()?,
    };
    j.is_object().then_some(j)
}

/// Footprint slots of a package: `{"F1": "Lib:Fp", …}` in key order (F1, F2, …, F10);
/// a plain text value counts as F1.
pub fn footprint_slots(v: Option<&Value>) -> Vec<(String, String)> {
    let Some(v) = v else { return vec![] };
    let json = match v {
        Value::Json(j) => j.clone(),
        other => match other.to_text() {
            Some(t) if t.trim().is_empty() => return vec![],
            Some(t) => match serde_json::from_str::<serde_json::Value>(&t) {
                Ok(j) => j,
                Err(_) => return vec![("F1".into(), t.trim().to_string())],
            },
            None => return vec![],
        },
    };
    let mut slots: Vec<(String, String)> = match json {
        serde_json::Value::Object(m) => m
            .into_iter()
            .filter(|(k, _)| is_slot(k))
            .filter_map(|(k, v)| v.as_str().map(|s| (k, s.trim().to_string())))
            .filter(|(_, s)| !s.is_empty())
            .collect(),
        serde_json::Value::String(s) if !s.trim().is_empty() => vec![("F1".into(), s.trim().to_string())],
        _ => vec![],
    };
    slots.sort_by_key(|(k, _)| (k.trim_start_matches(|c: char| c.is_alphabetic()).parse::<u32>().unwrap_or(u32::MAX), k.clone()));
    slots
}

/// ECAD data of all variants of part `id`. Without `resolve` (server in the
/// network without token) only the database values are returned.
pub async fn part_cad(db: &Db, fa: &FileAccess, id: i64, resolve: bool) -> Result<PartCad> {
    let exists = db.scalar("SELECT ID FROM bauteil WHERE ID = ?", &[Value::Int(id)]).await?;
    if exists.as_i64().is_none() {
        return Err(not_found(format!("Bauteil #{id} nicht gefunden")));
    }
    let rows = parts::variant_rows(db, "v.Bauteil_ID = ?", &[Value::Int(id)]).await?;
    let gehause_ids: Vec<i64> = rows.iter().filter_map(|r| r.int("gehause_id")).collect();
    let mut packages: HashMap<i64, Option<Value>> = HashMap::new();
    for gid in gehause_ids {
        if let std::collections::hash_map::Entry::Vacant(e) = packages.entry(gid) {
            let r = db.query_one("SELECT LibraryRef FROM gehause WHERE ID = ?", &[Value::Int(gid)]).await?;
            e.insert(r.and_then(|r| r.get("libraryref").cloned()));
        }
    }
    let guids: Vec<String> = rows.iter().filter_map(|r| r.text("idguid")).collect();
    let files_available = cadfiles::available(db).await;
    let extension_version = db.schema().await.elager_ddl_version;
    let linked = cadfiles::rows_by_guid(db, &guids).await?;
    let ph = super::projects::placeholders(db).await?;
    let fa = fa.clone();
    let rows_owned = rows;
    let packages_owned = packages;
    tokio::task::spawn_blocking(move || {
        let libs = if resolve { KicadLibs::load() } else { KicadLibs::default() };
        let variants = rows_owned
            .iter()
            .map(|r| {
                let library = r.text("library").filter(|s| !s.trim().is_empty());
                let library_ref = r.text("libraryref").filter(|s| !s.trim().is_empty());
                let symbol = library_ref.as_ref().map(|name| {
                    let reference = match &library {
                        Some(l) => format!("{}:{}", l.trim(), name.trim()),
                        None => name.trim().to_string(),
                    };
                    libs.symbol(&reference)
                });
                let gehause_id = r.int("gehause_id");
                let slots = gehause_id.and_then(|g| packages_owned.get(&g).cloned().flatten());
                let mut footprints: Vec<Footprint> = footprint_slots(slots.as_ref()).iter().map(|(k, v)| libs.footprint(k, v)).collect();
                for m in footprints.iter_mut().flat_map(|f| f.models.iter_mut()).filter(|m| m.found) {
                    if let Some(f) = &m.file {
                        (m.allowed, m.viewable) = cadfiles::local_state(&fa, Path::new(f));
                    }
                }
                let files = r
                    .text("idguid")
                    .and_then(|g| linked.get(&g))
                    .map(|l| cadfiles::with_state(&fa, &ph, l))
                    .unwrap_or_default();
                let package_ref = package_ref_object(slots.as_ref());
                VariantCad {
                    variant_id: r.int("id").unwrap_or_default(),
                    gehause_id,
                    gehause: r.text("gehause"),
                    library,
                    library_ref,
                    symbol,
                    footprints,
                    files,
                    package_ref,
                }
            })
            .collect();
        PartCad {
            kicad_config: libs.config_dir.as_ref().map(|d| d.display().to_string()),
            resolved: resolve && libs.config_dir.is_some(),
            files_available,
            extension_version,
            variants,
        }
    })
    .await
    .map_err(|e| anyhow::anyhow!("CAD-Auflösung abgebrochen: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elager_lib_in_default_vars() {
        let v: HashMap<String, String> = default_vars(10, Some(Path::new("/var/lib/elager/library"))).into_iter().collect();
        assert_eq!(v.get("ELAGER_LIB").map(String::as_str), Some("/var/lib/elager/library"));
        assert!(v.contains_key("KICAD10_3DMODEL_DIR"));
        assert_eq!(expand("${ELAGER_LIB}/3d/X.step", &v).as_deref(), Some("/var/lib/elager/library/3d/X.step"));
        // without a library on this server the variable is not there
        assert!(!default_vars(10, None).iter().any(|(k, _)| k == "ELAGER_LIB"));
    }

    #[test]
    fn expands_variables() {
        let v: HashMap<String, String> = [("KICAD10_FOOTPRINT_DIR".to_string(), "/fp".to_string())].into();
        assert_eq!(expand("${KICAD10_FOOTPRINT_DIR}/A.pretty", &v).as_deref(), Some("/fp/A.pretty"));
        assert_eq!(expand("$(KICAD10_FOOTPRINT_DIR)/A.pretty", &v).as_deref(), Some("/fp/A.pretty"));
        assert_eq!(expand("${KIPRJMOD}/x.step", &v), None);
        assert_eq!(expand("/plain/path", &v).as_deref(), Some("/plain/path"));
    }

    #[test]
    fn splits_references() {
        assert_eq!(split_ref("Device:R"), ("Device".into(), "R".into()));
        assert_eq!(split_ref(" R "), (String::new(), "R".into()));
    }

    #[test]
    fn reads_footprint_slots_like_elela() {
        let j = Value::Json(serde_json::json!({"F2": "B:Two", "F1": "A:One", "F10": "C:Ten", "F3": ""}));
        assert_eq!(
            footprint_slots(Some(&j)),
            vec![("F1".into(), "A:One".into()), ("F2".into(), "B:Two".into()), ("F10".into(), "C:Ten".into())]
        );
        assert_eq!(footprint_slots(Some(&Value::Text(r#"{"F1":"A:One"}"#.into()))), vec![("F1".into(), "A:One".into())]);
        assert_eq!(footprint_slots(Some(&Value::Text("A:One".into()))), vec![("F1".into(), "A:One".into())]);
        assert!(footprint_slots(Some(&Value::Null)).is_empty());
        // only F<n> keys are footprints
        let j = Value::Json(serde_json::json!({"F1": "A:One", "Note": "x", "F2": 5}));
        assert_eq!(footprint_slots(Some(&j)), vec![("F1".into(), "A:One".into())]);
    }

    #[test]
    fn resolves_symbol_footprint_and_models() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::write(d.join("My.kicad_sym"), "(kicad_symbol_lib (symbol \"NCJ5FI\" (symbol \"NCJ5FI_0_1\")))").unwrap();
        std::fs::create_dir(d.join("My.pretty")).unwrap();
        std::fs::create_dir(d.join("3d")).unwrap();
        std::fs::write(d.join("3d/a.step"), "x").unwrap();
        std::fs::write(
            d.join("My.pretty/Jack.kicad_mod"),
            "(footprint \"Jack\" (model \"${M}/a.step\" (offset (xyz 0 0 0))) (model \"${M}/missing.wrl\") (model \"${KIPRJMOD}/p.step\"))",
        )
        .unwrap();
        let libs = KicadLibs {
            config_dir: Some(d.to_path_buf()),
            vars: [("M".to_string(), d.join("3d").display().to_string())].into(),
            sym: [("My".to_string(), d.join("My.kicad_sym").display().to_string())].into(),
            fp: [("My".to_string(), d.join("My.pretty").display().to_string())].into(),
            ..Default::default()
        };
        let s = libs.symbol("My:NCJ5FI");
        assert!(s.library_known && s.found);
        assert!(!libs.symbol("My:NCJ5").found, "sub-symbol prefix must not count");
        assert!(!libs.symbol("Other:X").library_known);
        let f = libs.footprint("F1", "My:Jack");
        assert!(f.lib.found);
        assert_eq!(f.models.iter().map(|m| m.found).collect::<Vec<_>>(), vec![true, false, false]);
        assert!(f.models[2].file.is_none());
        assert!(!libs.footprint("F2", "My:Nope").lib.found);
        // names never leave the library folder
        std::fs::write(d.join("Out.kicad_mod"), "(footprint \"Out\")").unwrap();
        for bad in ["My:../Out", "My:..\\Out", "My:sub/Jack", "My:sub\\Jack"] {
            let f = libs.footprint("F1", bad);
            assert!(!f.lib.found && f.lib.file.is_none(), "{bad}");
        }
        assert!(!libs.symbol("My:../My").found);
    }

    #[test]
    fn hidden_models() {
        let fp = |m: &str| {
            let dir = tempfile::tempdir().unwrap();
            let f = dir.path().join("x.kicad_mod");
            std::fs::write(&f, format!("(footprint \"x\" {m})")).unwrap();
            footprint_models(&f)
        };
        assert!(fp("(model \"a.step\" (hide yes))").is_empty());
        assert_eq!(fp("(model \"a.step\" (hide no))"), vec!["a.step"]);
        assert!(fp("(model \"a.wrl\" hide (offset (xyz 0 0 0)))").is_empty());
        assert_eq!(fp("(model \"a.wrl\" (offset (xyz 0 0 0)))"), vec!["a.wrl"]);
    }

    #[test]
    fn package_ref_keeps_object() {
        let j = Value::Text(r#"{"F1":"A:B","Note":"x","F3":"C:D"}"#.into());
        let o = package_ref_object(Some(&j)).unwrap();
        assert_eq!(o["Note"], "x");
        assert!(package_ref_object(Some(&Value::Text("A:B".into()))).is_none());
        assert!(package_ref_object(None).is_none());
    }
}
