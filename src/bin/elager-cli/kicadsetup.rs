// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! `elager-cli library setup`: makes the installed KiCad use the library clone.
//!
//! - **Which KiCad:** the settings folder of the installed major version,
//!   `$KICAD_CONFIG_HOME/<version>` or `~/.config/kicad/<version>` (Linux;
//!   `XDG_CONFIG_HOME` respected), `<version>` like `9.0` from `kicad-cli
//!   version` (`ELAGER_KICAD_CLI`), else the newest version folder there, or
//!   `--kicad-version`. KiCad must have been started once (it creates the files
//!   and asks for the global library tables then); otherwise nothing is done.
//! - **What changes:** the path variable `ELAGER_LIB` in `kicad_common.json`
//!   (`environment.vars`) becomes the clone; the libraries of the clone
//!   (`*.kicad_sym` files, `*.pretty` folders) are added to the global
//!   `sym-lib-table` / `fp-lib-table` as `${ELAGER_LIB}/<path>`. An entry with
//!   the same nickname and URI is left as it is; one with the same nickname and
//!   another URI is reported and never overwritten.
//! - **Stale entries:** an entry whose URI starts with `${ELAGER_LIB}/` but
//!   whose target is no longer in the clone is removed (`--keep-stale` keeps
//!   it); entries without `${ELAGER_LIB}` or leaving the clone (`..`) are
//!   never touched. Stale means: the target is missing (not merely
//!   unreadable) and not committed at HEAD – a clone being made or killed
//!   half-way has nothing stale; the command holds the clone and sync locks.
//!   An entry whose library moved in the clone (same nickname) only gets its
//!   URI changed, in place.
//! - **How:** default is a dry run that shows every change. `--apply` refuses
//!   while a KiCad program runs (KiCad writes these files when it closes).
//!   On errors all three files stay as they were (a crash between two renames
//!   can still leave them half done; leftover temporary files are removed by
//!   the next run): the new contents
//!   and their temporary files (in the real file's folder, through symlinks)
//!   are prepared and checked first, a timestamped backup of each file is
//!   taken, then – right after checking that no file changed since it was
//!   read (time and SHA-256) – the temporary files are renamed one after the
//!   other; when a rename fails, the files already replaced are put back
//!   from this run's backups. The tables are read with [`crate::sexpr`]; an
//!   entry is cut out as exactly its own bytes, new ones are inserted as new
//!   lines, and the result must read back as the old entries minus the
//!   removed plus the added ones.

use crate::sexpr::{self, LibEntry};
use anyhow::{anyhow, bail, Result};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The name of the path variable.
pub const VAR: &str = "ELAGER_LIB";
/// Description of the added entries.
const DESCR: &str = "ElagER-Bibliothek (elager-cli)";

/// The base folder of KiCad's settings (without version).
pub fn config_base() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("KICAD_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Some(d);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        return home.map(|h| h.join("Library/Preferences/kicad"));
    }
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("kicad"));
    }
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| home.map(|h| h.join(".config"))).map(|c| c.join("kicad"))
}

/// `9.0.2` (also `9.0.2-1`, `Version: 9.0.2, release build`) → `9.0`.
pub fn major_minor(text: &str) -> Option<String> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).find_map(|tok| {
        let mut it = tok.split('.');
        let (a, b) = (it.next()?, it.next()?);
        if a.is_empty() || b.is_empty() || a.len() > 3 || b.len() > 3 {
            return None;
        }
        Some(format!("{}.{}", a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))
    })
}

/// The version of the installed KiCad, asked from `kicad-cli version`; the
/// answer is kept for an hour (the daemon asks after every pull from the server).
fn installed_version() -> Option<String> {
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Option<String>)>> = std::sync::Mutex::new(None);
    if let Some((at, v)) = CACHE.lock().unwrap().as_ref() {
        if at.elapsed() < std::time::Duration::from_secs(3600) {
            return v.clone();
        }
    }
    let v = ask_kicad_cli();
    *CACHE.lock().unwrap() = Some((std::time::Instant::now(), v.clone()));
    v
}

fn ask_kicad_cli() -> Option<String> {
    for p in crate::kicadprog::candidates(crate::kicadprog::Tool::Cli) {
        let mut c = std::process::Command::new(&p.prog);
        c.args(&p.pre).arg("version").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        if let Ok(o) = c.output() {
            if o.status.success() {
                if let Some(v) = major_minor(&String::from_utf8_lossy(&o.stdout)) {
                    return Some(v);
                }
            }
        }
    }
    None
}

/// Version folders below `base`, oldest first (`8.0`, `9.0`, `9.99`).
fn version_dirs(base: &Path) -> Vec<String> {
    let mut v: Vec<(u32, u32, String)> = std::fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let (a, b) = n.split_once('.')?;
            Some((a.parse().ok()?, b.parse().ok()?, n))
        })
        .collect();
    v.sort();
    v.into_iter().map(|(_, _, n)| n).collect()
}

/// The settings folder of the KiCad to set up, and how it was found.
pub fn find_config(explicit: Option<&str>) -> Result<(PathBuf, String)> {
    let base = config_base().ok_or_else(|| anyhow!("Kein Ort für KiCads Einstellungen bekannt (HOME oder KICAD_CONFIG_HOME setzen)"))?;
    let (version, how) = match explicit {
        Some(v) => (major_minor(v).ok_or_else(|| anyhow!("--kicad-version erwartet z. B. 9.0, nicht {v}"))?, "--kicad-version".to_string()),
        None => match installed_version() {
            Some(v) => (v, "kicad-cli version".to_string()),
            None => match version_dirs(&base).pop() {
                Some(v) => (v, format!("neuester Versionsordner in {} (kicad-cli nicht gefunden)", base.display())),
                None => bail!("Kein KiCad gefunden: weder kicad-cli noch ein Versionsordner in {} – KiCad installieren und einmal starten", base.display()),
            },
        },
    };
    let dir = base.join(&version);
    if !dir.join("kicad_common.json").is_file() {
        bail!(
            "KiCad {version} wurde hier noch nicht eingerichtet ({} fehlt) – KiCad einmal starten (den Dialog zu den globalen Bibliothekstabellen bestätigen) und schließen, dann erneut",
            dir.join("kicad_common.json").display()
        );
    }
    Ok((dir, format!("KiCad {version} ({how})")))
}

/// The libraries of the clone: (symbol libraries, footprint libraries), as
/// (nickname, path relative to the clone with `/`), sorted by path.
pub fn clone_libraries(lib: &Path) -> (Vec<(String, String)>, Vec<(String, String)>) {
    let (mut sym, mut fp) = (Vec::new(), Vec::new());
    let mut stack = vec![(lib.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let rel = p.strip_prefix(lib).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            if rel == ".git" || crate::gitpaths::withheld_import(&rel) {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().into_owned();
            if t.is_dir() {
                if let Some(stem) = name.strip_suffix(".pretty").filter(|s| !s.is_empty()) {
                    fp.push((stem.to_string(), rel));
                } else if depth < 16 {
                    stack.push((p, depth + 1));
                }
            } else if t.is_file() {
                if let Some(stem) = name.strip_suffix(".kicad_sym").filter(|s| !s.is_empty()) {
                    sym.push((stem.to_string(), rel));
                }
            }
        }
    }
    sym.sort_by(|a, b| a.1.cmp(&b.1));
    fp.sort_by(|a, b| a.1.cmp(&b.1));
    (sym, fp)
}

/// A file as it was read for the plan: content, modification time and
/// SHA-256, to find out later whether it changed in between.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub bytes: Vec<u8>,
    pub mtime: Option<SystemTime>,
    pub hash: [u8; 32],
}

impl Snapshot {
    fn read(file: &Path) -> std::io::Result<Snapshot> {
        let mtime = std::fs::metadata(file)?.modified().ok();
        let bytes = std::fs::read(file)?;
        Ok(Snapshot { hash: sha256(&bytes), bytes, mtime })
    }

    /// Whether `file` is still exactly as read (time and content).
    fn unchanged(&self, file: &Path) -> bool {
        std::fs::metadata(file).ok().and_then(|m| m.modified().ok()) == self.mtime && std::fs::read(file).is_ok_and(|b| sha256(&b) == self.hash)
    }
}

fn sha256(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

/// An entry whose library moved in the clone: only its URI changes (options,
/// description, flags and its place in the table stay).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retarget {
    pub index: usize,
    pub name: String,
    pub from: String,
    pub to: String,
}

/// An entry of a table that points into the clone at something no longer there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stale {
    /// index among the table's top-level items (`doc.root.items()`)
    pub index: usize,
    pub name: String,
    pub uri: String,
}

/// What setup would do with one library table.
#[derive(Debug, Default)]
pub struct TablePlan {
    pub file: PathBuf,
    /// the table's text as read (None: missing)
    pub text: Option<String>,
    /// the file as read, for the check before writing
    pub snap: Option<Snapshot>,
    pub add: Vec<LibEntry>,
    /// nicknames already there with the same URI
    pub present: Vec<String>,
    /// nicknames there with another URI (or twice in the clone): not touched
    pub clashes: Vec<String>,
    /// `${ELAGER_LIB}/…` entries whose target is gone from the clone
    pub stale: Vec<Stale>,
    /// `--keep-stale`: the stale entries stay
    pub keep_stale: bool,
    /// entries whose library moved in the clone: URI changed in place
    pub retarget: Vec<Retarget>,
}

impl TablePlan {
    /// The stale entries that are removed.
    pub fn remove(&self) -> &[Stale] {
        if self.keep_stale {
            &[]
        } else {
            &self.stale
        }
    }

    fn changes(&self) -> bool {
        !self.add.is_empty() || !self.remove().is_empty() || !self.retarget.is_empty()
    }
}

/// What setup would do.
#[derive(Debug)]
pub struct Plan {
    pub config_dir: PathBuf,
    pub kicad: String,
    pub lib: PathBuf,
    pub common: PathBuf,
    /// kicad_common.json as read
    pub common_snap: Snapshot,
    /// ELAGER_LIB: (old value, new value) when it changes
    pub var_change: Option<(Option<String>, String)>,
    /// why stale entries were not looked for (None: they were)
    pub stale_check: Option<String>,
    pub sym: TablePlan,
    pub fp: TablePlan,
}

impl Plan {
    pub fn changes(&self) -> bool {
        self.var_change.is_some() || self.sym.changes() || self.fp.changes()
    }
}

/// Why a library cannot be registered under its nickname (KiCad splits a
/// library id at `:` and expands `${…}`), None when it can.
pub fn unfit_name(nick: &str, rel: &str) -> Option<&'static str> {
    if nick.trim() != nick {
        return Some("Leerzeichen am Anfang oder Ende");
    }
    if nick.contains(':') {
        return Some("Doppelpunkt im Namen");
    }
    if nick.chars().any(|c| c.is_control() || matches!(c, '"' | '\\' | '$' | '/')) {
        return Some("Steuerzeichen, \", \\, $ oder / im Namen");
    }
    if rel.contains("${") || rel.chars().any(|c| c.is_control()) {
        return Some("${ oder Steuerzeichen im Pfad");
    }
    None
}

/// The path of a `${ELAGER_LIB}/…` URI inside the clone; None for any other
/// URI and for one that could leave the clone or is not a plain relative path
/// (`..`, `.`, empty segments, `${ELAGER_LIB}//abs`, `\\`, a drive `C:`) –
/// such entries are never touched.
pub fn clone_path(uri: &str) -> Option<&str> {
    let rel = uri.strip_prefix(&format!("${{{VAR}}}/")[..])?;
    let plain = !rel.is_empty() && !rel.contains(['\\', ':']) && rel.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..");
    plain.then_some(rel)
}

/// The paths committed at HEAD of the clone (`git ls-tree -r HEAD`); None
/// when HEAD does not resolve (a clone being made, killed half-way, no
/// commit yet) or git fails – then no entry counts as stale.
fn committed_paths(lib: &Path) -> Option<std::collections::HashSet<String>> {
    let head = crate::gitc::run(lib, None, &["rev-parse", "-q", "--verify", "HEAD^{commit}"], crate::gitc::LOCAL).ok()?;
    if !head.ok || head.text().is_empty() {
        return None;
    }
    let o = crate::gitc::run(lib, None, &["ls-tree", "-r", "-z", "--name-only", "HEAD"], crate::gitc::LOCAL).ok()?;
    o.ok.then(|| o.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).collect())
}

/// Whether `rel` (a file or a folder) is committed.
fn is_committed(committed: &std::collections::HashSet<String>, rel: &str) -> bool {
    let dir = format!("{rel}/");
    committed.contains(rel) || committed.iter().any(|p| p.starts_with(&dir))
}

/// How the clone was found for the stale check.
#[derive(Debug, Clone)]
pub enum CloneCheck {
    /// the clone with the paths committed at HEAD
    Ready(std::collections::HashSet<String>),
    /// no stale check: why
    Unavailable(String),
}

impl CloneCheck {
    pub fn of(lib: &Path) -> CloneCheck {
        if !lib.is_dir() {
            return CloneCheck::Unavailable(format!("{} fehlt", lib.display()));
        }
        match committed_paths(lib) {
            Some(c) => CloneCheck::Ready(c),
            None => CloneCheck::Unavailable("der Klon hat noch keinen vollständigen Stand (HEAD)".into()),
        }
    }
}

fn plan_table(file: PathBuf, lib: &Path, check: &CloneCheck, libs: &[(String, String)], kind: &str, keep_stale: bool) -> Result<TablePlan> {
    let mut tp = TablePlan { file, keep_stale, ..Default::default() };
    // (item index, nickname, URI) of every entry
    let existing: Vec<(usize, String, String)> = match Snapshot::read(&tp.file) {
        Ok(snap) => {
            let text = String::from_utf8(snap.bytes.clone()).map_err(|_| anyhow!("{} ist kein UTF-8 – nicht angefasst", tp.file.display()))?;
            let doc = sexpr::parse(&text).map_err(|e| anyhow!("{} ist nicht lesbar ({e}) – nicht angefasst", tp.file.display()))?;
            if doc.root.head() != Some(kind) {
                bail!("{} ist keine {kind}-Datei – nicht angefasst", tp.file.display());
            }
            tp.text = Some(text);
            tp.snap = Some(snap);
            lib_items(&doc)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => bail!("{}: {e}", tp.file.display()),
    };
    // the libraries of the clone that can be registered, by nickname (the first of a name)
    let mut fit: Vec<(&str, &str)> = Vec::new();
    for (nick, rel) in libs {
        if unfit_name(nick, rel).is_none() && !fit.iter().any(|(n, _)| n == nick) {
            fit.push((nick, rel));
        }
    }
    // stale: points into the clone at something that is neither there nor committed
    if let CloneCheck::Ready(committed) = check {
        for (index, name, uri) in &existing {
            let Some(rel) = clone_path(uri) else { continue };
            match std::fs::symlink_metadata(lib.join(rel)) {
                Ok(_) => continue,
                Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => {}
                Err(e) => {
                    tp.clashes.push(format!("{name}: {uri} nicht prüfbar ({e}) – bleibt"));
                    continue;
                }
            }
            if is_committed(committed, rel) {
                continue;
            }
            // the library moved in the clone: only its URI is changed (when not --keep-stale)
            match fit.iter().find(|(n, _)| n == name) {
                Some((_, new_rel)) if !keep_stale => tp.retarget.push(Retarget { index: *index, name: name.clone(), from: uri.clone(), to: format!("${{{VAR}}}/{new_rel}") }),
                _ => tp.stale.push(Stale { index: *index, name: name.clone(), uri: uri.clone() }),
            }
        }
    }
    // removed or re-pointed entries make room for their nickname
    let gone = |i: &usize| tp.remove().iter().any(|s| s.index == *i) || tp.retarget.iter().any(|r| r.index == *i);
    let existing: Vec<(String, String)> = existing.into_iter().filter(|(i, _, _)| !gone(i)).map(|(_, n, u)| (n, u)).collect();
    let mut seen = std::collections::HashSet::new();
    for (nick, rel) in libs {
        if let Some(why) = unfit_name(nick, rel) {
            tp.clashes.push(format!("{rel}: {why} – übersprungen (Datei umbenennen)"));
            continue;
        }
        let uri = format!("${{{VAR}}}/{rel}");
        if !seen.insert(nick.clone()) {
            tp.clashes.push(format!("{nick}: zweimal in der Bibliothek ({rel} übersprungen)"));
            continue;
        }
        if tp.retarget.iter().any(|r| r.name == *nick) {
            continue;
        }
        match existing.iter().find(|(n, _)| n == nick) {
            Some((_, u)) if *u == uri => tp.present.push(nick.clone()),
            Some((_, u)) => tp.clashes.push(format!("{nick}: schon eingetragen mit {u} (nicht {uri}) – nicht überschrieben")),
            None => tp.add.push(LibEntry { name: nick.clone(), uri, kind: "KiCad".into(), descr: DESCR.into() }),
        }
    }
    Ok(tp)
}

/// The `(lib …)` entries of a table with their item index: (index, nickname, URI).
fn lib_items(doc: &sexpr::Doc) -> Vec<(usize, String, String)> {
    doc.root
        .items()
        .iter()
        .enumerate()
        .filter(|(_, c)| c.head() == Some("lib"))
        .filter_map(|(i, c)| Some((i, c.field("name")?.to_string(), c.field("uri").unwrap_or("").to_string())))
        .collect()
}

/// Works out the changes for KiCad in `config_dir` and the clone `lib`;
/// `keep_stale`: leave stale `${ELAGER_LIB}` entries in the tables.
pub fn plan(config_dir: &Path, kicad: &str, lib: &Path, keep_stale: bool) -> Result<Plan> {
    if !lib.is_absolute() {
        bail!("Der Bibliotheksordner {} ist kein absoluter Pfad – [Bibliothek] Ordner mit vollem Pfad (oder ~/…) angeben", lib.display());
    }
    let common = config_dir.join("kicad_common.json");
    let common_snap = Snapshot::read(&common).map_err(|e| anyhow!("{}: {e}", common.display()))?;
    let v: serde_json::Value = serde_json::from_slice(&common_snap.bytes).map_err(|e| anyhow!("{} ist kein gültiges JSON ({e}) – nicht angefasst", common.display()))?;
    let want = lib.to_string_lossy().into_owned();
    let old = v.pointer(&format!("/environment/vars/{VAR}")).and_then(|x| x.as_str()).map(String::from);
    let var_change = (old.as_deref() != Some(want.as_str())).then(|| (old, want));
    let (sym, fp) = clone_libraries(lib);
    let check = CloneCheck::of(lib);
    let sym_t = config_dir.join("sym-lib-table");
    let fp_t = config_dir.join("fp-lib-table");
    let plan = Plan {
        config_dir: config_dir.to_path_buf(),
        kicad: kicad.to_string(),
        lib: lib.to_path_buf(),
        common,
        common_snap,
        var_change,
        stale_check: match &check {
            CloneCheck::Ready(_) => None,
            CloneCheck::Unavailable(why) => Some(why.clone()),
        },
        sym: plan_table(sym_t, lib, &check, &sym, "sym_lib_table", keep_stale)?,
        fp: plan_table(fp_t, lib, &check, &fp, "fp_lib_table", keep_stale)?,
    };
    for t in [&plan.sym, &plan.fp] {
        if t.text.is_none() && !t.add.is_empty() {
            bail!(
                "{} fehlt – KiCad hat seine globalen Bibliothekstabellen noch nicht angelegt. KiCad einmal starten, den Dialog dazu bestätigen und schließen, dann erneut",
                t.file.display()
            );
        }
    }
    Ok(plan)
}

/// Nickname of ElagER's HTTP library (the stock) in the symbol table.
pub const HTTP_NICK: &str = "ElagER";
/// Description of that entry.
const HTTP_DESCR: &str = "ElagER-Lager (HTTP-Bibliothek, elager-cli)";

/// What `library httplib --apply` changes in KiCad in `config_dir`: the entry
/// [`HTTP_NICK`] of type `HTTP` pointing at `file` (the `.kicad_httplib`) in
/// the global symbol table. Same name and same path: nothing to do; same name
/// and another path: reported, never overwritten. Nothing else changes (no
/// path variable, no footprint table, no stale entries).
pub fn plan_httplib(config_dir: &Path, kicad: &str, file: &Path) -> Result<Plan> {
    if !file.is_absolute() {
        bail!("{} ist kein absoluter Pfad", file.display());
    }
    let common = config_dir.join("kicad_common.json");
    let common_snap = Snapshot::read(&common).map_err(|e| anyhow!("{}: {e} – KiCad einmal starten und schließen, dann erneut", common.display()))?;
    let uri = file.to_string_lossy().into_owned();
    let mut sym = TablePlan { file: config_dir.join("sym-lib-table"), ..Default::default() };
    let snap = Snapshot::read(&sym.file).map_err(|e| {
        anyhow!("{}: {e} – KiCad hat seine globalen Bibliothekstabellen noch nicht angelegt. KiCad einmal starten, den Dialog dazu bestätigen und schließen, dann erneut", sym.file.display())
    })?;
    let text = String::from_utf8(snap.bytes.clone()).map_err(|_| anyhow!("{} ist kein UTF-8 – nicht angefasst", sym.file.display()))?;
    let doc = sexpr::parse(&text).map_err(|e| anyhow!("{} ist nicht lesbar ({e}) – nicht angefasst", sym.file.display()))?;
    if doc.root.head() != Some("sym_lib_table") {
        bail!("{} ist keine sym_lib_table-Datei – nicht angefasst", sym.file.display());
    }
    match lib_items(&doc).into_iter().find(|(_, n, _)| n == HTTP_NICK) {
        Some((_, _, u)) if u == uri => sym.present.push(HTTP_NICK.into()),
        Some((_, _, u)) => sym.clashes.push(u),
        None => sym.add.push(LibEntry { name: HTTP_NICK.into(), uri, kind: "HTTP".into(), descr: HTTP_DESCR.into() }),
    }
    sym.text = Some(text);
    sym.snap = Some(snap);
    Ok(Plan {
        config_dir: config_dir.to_path_buf(),
        kicad: kicad.to_string(),
        lib: file.parent().map(Path::to_path_buf).unwrap_or_default(),
        common,
        common_snap,
        var_change: None,
        stale_check: None,
        sym,
        fp: TablePlan { file: config_dir.join("fp-lib-table"), ..Default::default() },
    })
}

/// [`plan_httplib`] for the user (German).
pub fn describe_httplib(p: &Plan) -> String {
    let mut o = format!("KiCad:      {} – Einstellungen in {}\n{}:\n", p.kicad, p.config_dir.display(), p.sym.file.display());
    for e in &p.sym.add {
        o += &format!("  + {} (HTTP) → {}\n", e.name, e.uri);
    }
    if !p.sym.present.is_empty() {
        o += &format!("  schon eingetragen: {}\n", p.sym.present.join(", "));
    }
    for u in &p.sym.clashes {
        o += &format!("  ! {HTTP_NICK}: schon eingetragen mit {u} – nicht überschrieben\n");
    }
    o
}

/// Refuses a [`plan_httplib`] whose nickname is taken by another library: the
/// message says that nothing was added and how to resolve it.
pub fn check_httplib_clash(p: &Plan) -> Result<()> {
    match p.sym.clashes.first() {
        None => Ok(()),
        Some(u) => bail!(
            "Nichts eingetragen: In {} gibt es schon eine Bibliothek „{HTTP_NICK}“ mit dem Pfad {u}. \
             Diesen Eintrag in KiCad unter Einstellungen → Symbolbibliotheken verwalten (Reiter Global) entfernen \
             oder umbenennen, KiCad schließen und dann erneut: elager-cli library httplib --apply",
            p.sym.file.display()
        ),
    }
}

/// The plan for the user (German).
pub fn describe(p: &Plan) -> String {
    let mut o = format!("KiCad:      {} – Einstellungen in {}\nBibliothek: {}\n", p.kicad, p.config_dir.display(), p.lib.display());
    match &p.var_change {
        Some((None, new)) => o += &format!("{}:\n  Pfadvariable {VAR} = {new} neu anlegen\n", p.common.display()),
        Some((Some(old), new)) => o += &format!("{}:\n  Pfadvariable {VAR} ändern: {old} → {new}\n", p.common.display()),
        None => o += &format!("{}:\n  Pfadvariable {VAR} stimmt schon\n", p.common.display()),
    }
    for t in [&p.sym, &p.fp] {
        o += &format!("{}:\n", t.file.display());
        for r in &t.retarget {
            o += &format!("  ~ {}: {} → {} (Bibliothek im Klon verschoben; nur die Adresse wird geändert)\n", r.name, r.from, r.to);
        }
        for s in &t.stale {
            if t.keep_stale {
                o += &format!("  = {} → {}: gibt es im Klon nicht mehr – bleibt (--keep-stale)\n", s.name, s.uri);
            } else {
                o += &format!("  - {} → {}: entfernen (gibt es im Klon nicht mehr)\n", s.name, s.uri);
            }
        }
        for e in &t.add {
            o += &format!("  + {} → {}\n", e.name, e.uri);
        }
        if !t.present.is_empty() {
            o += &format!("  schon eingetragen: {}\n", t.present.join(", "));
        }
        for c in &t.clashes {
            o += &format!("  ! {c}\n");
        }
        if t.add.is_empty() && t.present.is_empty() && t.clashes.is_empty() && t.stale.is_empty() && t.retarget.is_empty() {
            o += "  keine Bibliotheken dieser Art im Klon\n";
        }
    }
    if let Some(why) = &p.stale_check {
        o += &format!("Veraltete Einträge nicht gesucht: {why}\n");
    }
    o
}

/// Backups kept per file (older ones are removed).
pub const KEEP_BACKUPS: usize = 5;

/// `<file>.elager-backup-<time>` next to the file (a number appended when
/// taken).
fn backup(file: &Path) -> Result<PathBuf> {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    // a number above every backup of the same second (also pruned ones' successors),
    // so the newest always sorts last by name
    let prefix = format!("{name}.elager-backup-");
    let last = std::fs::read_dir(file.parent().unwrap_or(Path::new(".")))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| backup_stamp(e.file_name().to_string_lossy().strip_prefix(&prefix)?))
        .filter(|(t, _)| *t == ts)
        .map(|(_, n)| n)
        .max();
    let mut n = last.map_or(1, |n| n + 1);
    let name_for = |n: u32| file.with_file_name(if n == 1 { format!("{prefix}{ts}") } else { format!("{prefix}{ts}-{n}") });
    while name_for(n).exists() {
        n += 1;
    }
    let to = name_for(n);
    std::fs::copy(file, &to).map_err(|e| anyhow!("Sicherung {} nicht anlegbar: {e}", to.display()))?;
    Ok(to)
}

/// Sort key of a backup name's tail `YYYYmmdd-HHMMSS[-n]` (None: not ours).
fn backup_stamp(tail: &str) -> Option<(String, u32)> {
    let (ts, n) = match tail.get(15..) {
        Some("") => (tail, 1),
        Some(rest) => (&tail[..15], rest.strip_prefix('-')?.parse().ok()?),
        None => return None,
    };
    let ok = ts.len() == 15 && ts.bytes().enumerate().all(|(i, b)| if i == 8 { b == b'-' } else { b.is_ascii_digit() });
    ok.then(|| (ts.to_string(), n))
}

/// Only the newest [`KEEP_BACKUPS`] backups of `file` stay (`keep` in any
/// case), newest by the time in their name (copies and restores change
/// the modification time).
fn prune_backups(file: &Path, keep: &Path) {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let prefix = format!("{name}.elager-backup-");
    let mut old: Vec<((String, u32), PathBuf)> = std::fs::read_dir(file.parent().unwrap_or(Path::new(".")))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((backup_stamp(e.file_name().to_string_lossy().strip_prefix(&prefix)?)?, e.path())))
        .collect();
    // newest first
    old.sort_by(|a, b| b.cmp(a));
    for (_, p) in old.into_iter().skip(KEEP_BACKUPS) {
        if p != keep {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// One file to replace: the real file (symlinks resolved), its new content
/// and how it was read for the plan.
#[derive(Debug)]
struct Write {
    target: PathBuf,
    content: Vec<u8>,
    snap: Snapshot,
}

/// Writes `content` to the new file `tmp` (fsync, permissions of `like`)
/// and reads it back.
fn write_temp(tmp: &Path, content: &[u8], like: &Path) -> Result<()> {
    use std::io::Write as _;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
    f.write_all(content)?;
    f.sync_all()?;
    drop(f);
    if let Ok(m) = std::fs::metadata(like) {
        std::fs::set_permissions(tmp, m.permissions())?;
    }
    if std::fs::read(tmp)? != content {
        bail!("liest sich nicht so zurück, wie geschrieben");
    }
    Ok(())
}

fn temp_name(target: &Path, what: &str) -> Result<PathBuf> {
    let dir = target.parent().ok_or_else(|| anyhow!("Ungültiger Pfad {}", target.display()))?;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(dir.join(format!(".{name}.elager-{what}-{}", std::process::id())))
}

fn sync_dir(file: &Path) {
    if let Some(d) = file.parent().and_then(|d| std::fs::File::open(d).ok()) {
        let _ = d.sync_all();
    }
}

/// Test hook: the rename with this number (1 = first) fails. Only in debug
/// builds (the tests); a release build ignores it.
fn fail_rename_at() -> Option<usize> {
    if cfg!(debug_assertions) {
        std::env::var("ELAGER_CLI_TEST_FAIL_RENAME").ok().and_then(|v| v.trim().parse().ok())
    } else {
        None
    }
}

/// Replaces all `writes` or none: temporary files next to each target
/// (written, synced, read back), backups of each target, then – right after
/// checking that no target changed since it was read – the renames, one
/// after the other. When a rename fails, the targets already replaced are
/// put back from the backups of this run. Returns the backups.
fn commit(writes: &[Write], fail_at: Option<usize>) -> Result<Vec<PathBuf>> {
    for w in writes {
        remove_leftovers(&w.target);
    }
    let mut temps: Vec<PathBuf> = Vec::new();
    let mut backups: Vec<PathBuf> = Vec::new();
    let undo = |temps: &[PathBuf], backups: &[PathBuf]| {
        for p in temps.iter().chain(backups) {
            let _ = std::fs::remove_file(p);
        }
    };
    // 1. temporary files
    for w in writes {
        let tmp = temp_name(&w.target, "tmp")?;
        let _ = std::fs::remove_file(&tmp);
        if let Err(e) = write_temp(&tmp, &w.content, &w.target) {
            let _ = std::fs::remove_file(&tmp);
            undo(&temps, &backups);
            bail!("{} nicht geschrieben (Zwischendatei {}: {e:#}) – keine Datei geändert", w.target.display(), tmp.display());
        }
        temps.push(tmp);
    }
    // 2. backups, each as read for the plan
    for w in writes {
        match backup(&w.target) {
            Ok(b) if std::fs::read(&b).is_ok_and(|x| sha256(&x) == w.snap.hash) => backups.push(b),
            Ok(b) => {
                backups.push(b);
                undo(&temps, &backups);
                bail!("{} hat sich inzwischen geändert – keine Datei geändert, bitte erneut aufrufen", w.target.display());
            }
            Err(e) => {
                undo(&temps, &backups);
                return Err(e.context("keine Datei geändert"));
            }
        }
    }
    // 3. nothing changed since it was read (KiCad or the user may have saved)
    for w in writes {
        if !w.snap.unchanged(&w.target) {
            undo(&temps, &backups);
            bail!("{} hat sich inzwischen geändert – keine Datei geändert, bitte erneut aufrufen", w.target.display());
        }
    }
    // 4. the renames
    for (i, w) in writes.iter().enumerate() {
        let r = if fail_at == Some(i + 1) { Err(std::io::Error::other("Testfehler (ELAGER_CLI_TEST_FAIL_RENAME)")) } else { std::fs::rename(&temps[i], &w.target) };
        if let Err(e) = r {
            for t in &temps[i..] {
                let _ = std::fs::remove_file(t);
            }
            let mut msg = format!("{} nicht geschrieben: {e}", w.target.display());
            let mut lost = Vec::new();
            let mut back = Vec::new();
            for (j, done) in writes[..i].iter().enumerate() {
                match restore(&backups[j], &done.target) {
                    Ok(()) => back.push(done.target.display().to_string()),
                    Err(e) => lost.push(format!("{} ({e:#}; Sicherung: {})", done.target.display(), backups[j].display())),
                }
            }
            if !back.is_empty() {
                msg += &format!(". Schon geschriebene Dateien aus der Sicherung zurückgeholt: {}", back.join(", "));
            }
            if !lost.is_empty() {
                msg += &format!(". ACHTUNG – nicht zurückgeholt, bitte von Hand aus der Sicherung kopieren: {}", lost.join(", "));
            } else {
                msg += ". KiCads Einstellungen sind unverändert";
            }
            for (w, b) in writes.iter().zip(&backups) {
                prune_backups(&w.target, b);
            }
            bail!("{msg}");
        }
        sync_dir(&w.target);
    }
    for (w, b) in writes.iter().zip(&backups) {
        prune_backups(&w.target, b);
    }
    Ok(backups)
}

/// Removes temporary files of an earlier run that was killed (any process
/// id, only this program's names) next to `target`.
fn remove_leftovers(target: &Path) {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ours = |n: &str| {
        ["tmp", "restore"].iter().any(|what| {
            n.strip_prefix(&format!(".{name}.elager-{what}-")).is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    for e in std::fs::read_dir(target.parent().unwrap_or(Path::new("."))).into_iter().flatten().flatten() {
        if ours(&e.file_name().to_string_lossy()) && e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Puts `backup` back in place of `target` (temporary copy, rename).
fn restore(backup: &Path, target: &Path) -> Result<()> {
    let tmp = temp_name(target, "restore")?;
    let _ = std::fs::remove_file(&tmp);
    let r = (|| -> Result<()> {
        let bytes = std::fs::read(backup)?;
        write_temp(&tmp, &bytes, target)?;
        std::fs::rename(&tmp, target)?;
        sync_dir(target);
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// The new text of table `t`: the stale entries cut out, the new ones
/// inserted; checked by reading it back (old entries minus removed plus added).
fn new_table(t: &TablePlan) -> Result<String> {
    let text = t.text.as_deref().ok_or_else(|| anyhow!("{} fehlt", t.file.display()))?;
    let doc = sexpr::parse(text)?;
    let remove: Vec<usize> = t.remove().iter().map(|s| s.index).collect();
    // the plan's indices must still name the entries it showed
    let at_place = |index: usize, name: &str, uri: &str| {
        let item = doc.root.items().get(index);
        item.and_then(|c| c.field("name")) == Some(name) && item.and_then(|c| c.field("uri")) == Some(uri)
    };
    for (index, name, uri) in t.remove().iter().map(|s| (s.index, &s.name, &s.uri)).chain(t.retarget.iter().map(|r| (r.index, &r.name, &r.from))) {
        if !at_place(index, name, uri) {
            bail!("{}: Eintrag {name} nicht mehr an seiner Stelle – nicht geschrieben", t.file.display());
        }
    }
    let mut want: Vec<sexpr::Sexp> = doc.root.items().to_vec();
    // moved libraries: the URI in place (same number of items, the indices stay)
    let mut text = text.to_string();
    for r in &t.retarget {
        let d = sexpr::parse(&text)?;
        text = sexpr::replace_field(&text, &d, r.index, "uri", &r.to).ok_or_else(|| anyhow!("{}: Adresse von {} nicht änderbar – nicht geschrieben", t.file.display(), r.name))?;
        if let sexpr::Sexp::List(fields) = &mut want[r.index] {
            for f in fields.iter_mut().filter(|f| f.head() == Some("uri")) {
                if let sexpr::Sexp::List(kv) = f {
                    kv[1] = sexpr::Sexp::Str(r.to.clone());
                }
            }
        }
    }
    let doc = sexpr::parse(&text)?;
    let cut = sexpr::remove_entries(&text, &doc, &remove);
    let out = sexpr::insert_entries(&cut, &sexpr::parse(&cut)?, &t.add);
    let mut want: Vec<sexpr::Sexp> = want.into_iter().enumerate().filter(|(i, _)| !remove.contains(i)).map(|(_, c)| c).collect();
    want.extend(t.add.iter().map(LibEntry::to_sexp));
    match sexpr::parse(&out) {
        Ok(check) if check.root == sexpr::Sexp::List(want) => Ok(out),
        _ => bail!("{}: Ergebnis der Änderung nicht stimmig – nicht geschrieben", t.file.display()),
    }
}

/// Carries out `p`: all three files or none (see the module doc). Returns
/// the backups made. A file that is a symlink (dotfile managers) is changed
/// at its target: backup, temporary file and rename in the target's folder,
/// the link stays. `kicad_closed`: the user says KiCad is closed – only
/// needed where the processes cannot be listed.
pub fn apply(p: &Plan, kicad_closed: bool) -> Result<Vec<PathBuf>> {
    match crate::projsync::kicad_running_checked() {
        Some(true) => bail!("KiCad läuft – es schreibt diese Dateien beim Schließen neu und würde die Änderung überschreiben. Erst alle KiCad-Fenster schließen, dann erneut"),
        Some(false) => {}
        None if kicad_closed => {}
        None => bail!("Ob KiCad läuft, lässt sich hier nicht feststellen – alle KiCad-Programme schließen und mit --kicad-closed bestätigen"),
    }
    commit(&prepare(p)?, fail_rename_at())
}

/// The new contents of the files `p` changes, at their real paths, checked.
fn prepare(p: &Plan) -> Result<Vec<Write>> {
    // everything prepared before the first write: a table that cannot be read stops all
    let mut writes: Vec<(PathBuf, Vec<u8>, Snapshot)> = Vec::new();
    if let Some((_, new)) = &p.var_change {
        let mut v: serde_json::Value = serde_json::from_slice(&p.common_snap.bytes)?;
        let obj = v.as_object_mut().ok_or_else(|| anyhow!("{} ist kein JSON-Objekt", p.common.display()))?;
        let env = obj.entry("environment").or_insert_with(|| serde_json::json!({}));
        if !env.is_object() {
            *env = serde_json::json!({});
        }
        let vars = env.as_object_mut().expect("object").entry("vars").or_insert(serde_json::Value::Null);
        if !vars.is_object() {
            // KiCad writes `"vars": null` while there are none
            *vars = serde_json::json!({});
        }
        vars.as_object_mut().expect("object").insert(VAR.to_string(), serde_json::Value::String(new.clone()));
        let mut out = serde_json::to_vec_pretty(&v)?;
        out.push(b'\n');
        // what is written must read back with the new value
        let check: serde_json::Value = serde_json::from_slice(&out)?;
        if check.pointer(&format!("/environment/vars/{VAR}")).and_then(|x| x.as_str()) != Some(new.as_str()) {
            bail!("{}: Ergebnis der Änderung nicht stimmig – nicht geschrieben", p.common.display());
        }
        writes.push((p.common.clone(), out, p.common_snap.clone()));
    }
    for t in [&p.sym, &p.fp] {
        if !t.changes() {
            continue;
        }
        let snap = t.snap.clone().ok_or_else(|| anyhow!("{} fehlt", t.file.display()))?;
        writes.push((t.file.clone(), new_table(t)?.into_bytes(), snap));
    }
    // through symlinks to the real files; unchanged since the plan (else the plan is stale)
    writes
        .into_iter()
        .map(|(f, content, snap)| {
            let target = std::fs::canonicalize(&f).map_err(|e| anyhow!("{}: {e}", f.display()))?;
            if !snap.unchanged(&target) {
                bail!("{} hat sich inzwischen geändert – bitte erneut aufrufen", f.display());
            }
            Ok(Write { target, content, snap })
        })
        .collect()
}

/// What the tables lack or carry too much – for the hint after a clone or
/// sync: libraries of the clone not yet registered and stale entries (by
/// nickname).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Pending {
    pub new: Vec<String>,
    pub stale: Vec<String>,
}

impl Pending {
    pub fn is_empty(&self) -> bool {
        self.new.is_empty() && self.stale.is_empty()
    }
}

/// [`Pending`] for the clone `lib`; empty when KiCad is not set up here or
/// the tables cannot be read. Never changes anything.
pub fn pending(lib: &Path) -> Pending {
    let Ok((dir, kicad)) = find_config(None) else { return Pending::default() };
    let Ok(p) = plan(&dir, &kicad, lib, false) else { return Pending::default() };
    let mut stale: Vec<String> = Vec::new();
    // stale and moved (re-pointed) entries of both tables, each name once
    for n in p.sym.stale.iter().chain(&p.fp.stale).map(|s| &s.name).chain(p.sym.retarget.iter().chain(&p.fp.retarget).map(|r| &r.name)) {
        if !stale.contains(n) {
            stale.push(n.clone());
        }
    }
    let mut new: Vec<String> = Vec::new();
    for n in p.sym.add.iter().chain(&p.fp.add).map(|e| &e.name) {
        if !new.contains(n) {
            new.push(n.clone());
        }
    }
    Pending { new, stale }
}

/// The hint for new, unregistered libraries and stale entries.
pub fn hint(p: &Pending) -> String {
    let mut parts = Vec::new();
    if !p.new.is_empty() {
        parts.push(format!(
            "{} Bibliothek(en) der ElagER-Bibliothek sind in KiCad noch nicht eingetragen ({}) – „elager-cli library setup“ zeigt, was es eintragen würde",
            p.new.len(),
            crate::gitc::files_summary(&p.new)
        ));
    }
    if !p.stale.is_empty() {
        parts.push(format!(
            "{} Eintrag/Einträge in KiCads Bibliothekstabellen zeigen auf Bibliotheken, die es in der ElagER-Bibliothek nicht mehr (oder an anderer Stelle) gibt ({}) – „elager-cli library setup“ zeigt, was es entfernen oder anpassen würde",
            p.stale.len(),
            crate::gitc::files_summary(&p.stale)
        ));
    }
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(major_minor("9.0.2").as_deref(), Some("9.0"));
        assert_eq!(major_minor("9.0.2-1\n").as_deref(), Some("9.0"));
        assert_eq!(major_minor("Version: 8.0.5, release build").as_deref(), Some("8.0"));
        assert_eq!(major_minor("9.99.0-123-gabc").as_deref(), Some("9.99"));
        assert_eq!(major_minor("kaputt"), None);
        let d = tempfile::tempdir().unwrap();
        assert_eq!(unfit_name("Eigen", "sym/Eigen.kicad_sym"), None);
        for (n, r) in [("A:B", "A:B.kicad_sym"), (" A", " A.kicad_sym"), ("A ", "A .kicad_sym"), ("$X", "$X.kicad_sym"), ("A\"B", "x"), ("A\\B", "x"), ("A\tB", "x"), ("A", "${HOME}/A.kicad_sym")] {
            assert!(unfit_name(n, r).is_some(), "{n:?} {r:?}");
        }
        for v in ["7.0", "9.0", "10.0", "8.0", "nix", "colors"] {
            std::fs::create_dir_all(d.path().join(v)).unwrap();
        }
        assert_eq!(version_dirs(d.path()), vec!["7.0", "8.0", "9.0", "10.0"]);
    }

    #[test]
    fn libraries_of_the_clone() {
        let d = tempfile::tempdir().unwrap();
        let l = d.path();
        for f in ["sym/Eigen.kicad_sym", "Top.kicad_sym", "fp/Eigen.pretty/R.kicad_mod", ".git/x.kicad_sym", "~Lock.kicad_sym", "alt-backups/A.kicad_sym", "3d/R.step"] {
            std::fs::create_dir_all(l.join(f).parent().unwrap()).unwrap();
            std::fs::write(l.join(f), "x").unwrap();
        }
        let (sym, fp) = clone_libraries(l);
        assert_eq!(sym, vec![("Top".to_string(), "Top.kicad_sym".to_string()), ("Eigen".to_string(), "sym/Eigen.kicad_sym".to_string())]);
        assert_eq!(fp, vec![("Eigen".to_string(), "fp/Eigen.pretty".to_string())]);
    }

    const COMMON: &str = "{\n  \"environment\": {\n    \"vars\": null\n  }\n}\n";

    /// git in `dir` (no identity of the person running the tests needed).
    fn git(dir: &Path, args: &[&str]) {
        let o = std::process::Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    }

    /// The clone `lib` as a git repository with everything in it committed.
    fn commit_all(lib: &Path) {
        if !lib.join(".git").is_dir() {
            git(lib, &["init", "-q"]);
        }
        git(lib, &["add", "-A"]);
        git(lib, &["commit", "-q", "--allow-empty", "-m", "x"]);
    }

    /// A KiCad settings folder and a committed clone: Gut and neu/Moved in the
    /// clone; the symbol table (CRLF) has Alt (gone), Gut, Moved at its old
    /// place (with options and disabled), entries without ${ELAGER_LIB} and
    /// one leaving the clone; the footprint table has Weg.pretty (gone).
    fn world() -> (tempfile::TempDir, PathBuf, PathBuf, String, String) {
        let d = tempfile::tempdir().unwrap();
        let cfg = d.path().join("kicad/9.0");
        let lib = d.path().join("lib");
        std::fs::create_dir_all(&cfg).unwrap();
        for f in ["Gut.kicad_sym", "neu/Moved.kicad_sym", "fp/Da.pretty/R.kicad_mod"] {
            std::fs::create_dir_all(lib.join(f).parent().unwrap()).unwrap();
            std::fs::write(lib.join(f), "x").unwrap();
        }
        std::fs::write(cfg.join("kicad_common.json"), COMMON).unwrap();
        let sym = [
            "(sym_lib_table",
            "  (version 7)",
            "  (lib (name \"4xxx\")(type \"KiCad\")(uri \"${KICAD9_SYMBOL_DIR}/4xxx.kicad_sym\")(options \"\")(descr \"\"))",
            "  (lib (name \"Alt\")(type \"KiCad\")(uri \"${ELAGER_LIB}/Alt.kicad_sym\")(options \"\")(descr \"ElagER-Bibliothek (elager-cli)\"))",
            "  (lib (name \"Gut\")(type \"KiCad\")(uri \"${ELAGER_LIB}/Gut.kicad_sym\")(options \"\")(descr \"\"))",
            "  (lib (name \"Fremd\")(type \"KiCad\")(uri \"/weg/${ELAGER_LIB}/Fremd.kicad_sym\")(options \"\")(descr \"\"))",
            "  (lib (name \"Moved\")(type \"KiCad\")(uri \"${ELAGER_LIB}/sym/Moved.kicad_sym\")(options \"x=1\")(descr \"Meins\")(disabled))",
            "  (lib (name \"Var\")(type \"KiCad\")(uri \"${ELAGER_LIBX}/Var.kicad_sym\")(options \"\")(descr \"\"))",
            "  (lib (name \"Up\")(type \"KiCad\")(uri \"${ELAGER_LIB}/../shared/Up.kicad_sym\")(options \"\")(descr \"\"))",
            "  (lib (name \"Abs\")(type \"KiCad\")(uri \"${ELAGER_LIB}//abs/Abs.kicad_sym\")(options \"\")(descr \"\"))",
            ")",
            "",
        ]
        .join("\r\n");
        let fp = "(fp_lib_table\n  (version 7)\n  (lib (name \"Weg\")(type \"KiCad\")(uri \"${ELAGER_LIB}/Weg.pretty\")(options \"\")(descr \"\"))\n  (lib (name \"Da\")(type \"KiCad\")(uri \"${ELAGER_LIB}/fp/Da.pretty\")(options \"\")(descr \"\"))\n)\n".to_string();
        std::fs::write(cfg.join("sym-lib-table"), &sym).unwrap();
        std::fs::write(cfg.join("fp-lib-table"), &fp).unwrap();
        commit_all(&lib);
        (d, cfg, lib, sym, fp)
    }

    fn line_of(text: &str, name: &str) -> String {
        text.split_inclusive('\n').find(|l| l.contains(&format!("(name \"{name}\")"))).unwrap().to_string()
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".elager-")).collect()
    }

    #[test]
    fn stale_entries_are_removed_byte_exactly() {
        let (_d, cfg, lib, sym, fp) = world();
        let p = plan(&cfg, "KiCad 9.0", &lib, false).unwrap();
        let names = |v: &[Stale]| v.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&p.sym.stale), ["Alt"]);
        assert_eq!(names(&p.fp.stale), ["Weg"]);
        // the moved library: only its URI changes, nothing is added
        assert_eq!(p.sym.retarget, [Retarget { index: 6, name: "Moved".into(), from: "${ELAGER_LIB}/sym/Moved.kicad_sym".into(), to: "${ELAGER_LIB}/neu/Moved.kicad_sym".into() }]);
        assert!(p.sym.add.is_empty(), "{:?}", p.sym.add);
        assert_eq!(p.sym.present, ["Gut"]);
        assert!(p.sym.clashes.is_empty(), "{:?}", p.sym.clashes);
        assert!(p.stale_check.is_none());
        let t = describe(&p);
        assert!(t.contains("  - Alt → ${ELAGER_LIB}/Alt.kicad_sym: entfernen"), "{t}");
        assert!(t.contains("  - Weg → ${ELAGER_LIB}/Weg.pretty: entfernen"), "{t}");
        assert!(t.contains("  ~ Moved: ${ELAGER_LIB}/sym/Moved.kicad_sym → ${ELAGER_LIB}/neu/Moved.kicad_sym"), "{t}");
        // entries without ${ELAGER_LIB} or leaving the clone: never touched
        assert!(!t.contains("Fremd") && !t.contains("Var") && !t.contains("Up") && !t.contains("Abs"), "{t}");

        let backups = commit(&prepare(&p).unwrap(), None).unwrap();
        assert_eq!(backups.len(), 3);
        let new_sym = std::fs::read_to_string(cfg.join("sym-lib-table")).unwrap();
        // exactly the Alt line out, Moved keeps place, options, description and (disabled), CRLF kept
        let want = sym.replace(&line_of(&sym, "Alt"), "").replace("${ELAGER_LIB}/sym/Moved.kicad_sym", "${ELAGER_LIB}/neu/Moved.kicad_sym");
        assert_eq!(new_sym, want);
        assert_eq!(std::fs::read_to_string(cfg.join("fp-lib-table")).unwrap(), fp.replace(&line_of(&fp, "Weg"), ""));
        assert!(leftovers(&cfg).iter().all(|n| n.contains(".elager-backup-")), "{:?}", leftovers(&cfg));
        // now nothing to do
        let p = plan(&cfg, "KiCad 9.0", &lib, false).unwrap();
        assert!(!p.changes() && p.sym.stale.is_empty());
    }

    #[test]
    fn httplib_entry() {
        let (d, cfg, _lib, sym, _fp) = world();
        let file = d.path().join("data/ElagER.kicad_httplib");
        let p = plan_httplib(&cfg, "KiCad 9.0", &file).unwrap();
        assert!(p.changes() && !p.fp.changes() && p.var_change.is_none());
        assert_eq!(p.sym.add.len(), 1);
        assert!(describe_httplib(&p).contains("+ ElagER (HTTP) → "), "{}", describe_httplib(&p));
        let backups = commit(&prepare(&p).unwrap(), None).unwrap();
        assert_eq!(backups.len(), 1, "only the symbol table changes");
        let new_sym = std::fs::read_to_string(cfg.join("sym-lib-table")).unwrap();
        // every old entry byte for byte, the new one added as an HTTP library
        let doc = sexpr::parse(&new_sym).unwrap();
        let old = sexpr::parse(&sym).unwrap();
        assert_eq!(&doc.root.items()[..old.root.items().len()], old.root.items());
        let e = doc.root.items().last().unwrap();
        assert_eq!((e.field("name"), e.field("type"), e.field("uri")), (Some("ElagER"), Some("HTTP"), Some(file.to_str().unwrap())));
        // again: nothing to do; another path under the same name is never overwritten
        assert!(!plan_httplib(&cfg, "KiCad 9.0", &file).unwrap().changes());
        let p = plan_httplib(&cfg, "KiCad 9.0", &d.path().join("anders.kicad_httplib")).unwrap();
        assert!(!p.changes() && p.sym.clashes.len() == 1, "{:?}", p.sym.clashes);
        // refused with its own message naming the entry and the way out (exit code 1)
        let e = check_httplib_clash(&p).unwrap_err().to_string();
        assert!(e.starts_with("Nichts eingetragen") && e.contains(file.to_str().unwrap()) && e.contains("Symbolbibliotheken verwalten"), "{e}");
        assert!(check_httplib_clash(&plan_httplib(&cfg, "KiCad 9.0", &file).unwrap()).is_ok());
        // a missing table: refused with the hint to start KiCad once
        std::fs::remove_file(cfg.join("sym-lib-table")).unwrap();
        assert!(plan_httplib(&cfg, "KiCad 9.0", &file).unwrap_err().to_string().contains("KiCad einmal starten"));
    }

    #[test]
    fn keep_stale_leaves_them() {
        let (_d, cfg, lib, sym, fp) = world();
        let p = plan(&cfg, "KiCad 9.0", &lib, true).unwrap();
        assert_eq!(p.sym.stale.len(), 2);
        assert!(p.sym.remove().is_empty() && p.sym.add.is_empty() && !p.fp.changes());
        // the moved library cannot take the nickname while the old entry stays
        assert!(p.sym.clashes.iter().any(|c| c.starts_with("Moved: schon eingetragen")), "{:?}", p.sym.clashes);
        assert!(describe(&p).contains("Alt → ${ELAGER_LIB}/Alt.kicad_sym: gibt es im Klon nicht mehr – bleibt (--keep-stale)"));
        commit(&prepare(&p).unwrap(), None).unwrap();
        assert_eq!(std::fs::read_to_string(cfg.join("sym-lib-table")).unwrap(), sym);
        assert_eq!(std::fs::read_to_string(cfg.join("fp-lib-table")).unwrap(), fp);
        // without the clone folder nothing counts as stale
        let p = plan(&cfg, "KiCad 9.0", &lib.join("fehlt"), false).unwrap();
        assert!(p.sym.stale.is_empty() && p.fp.stale.is_empty());
    }

    #[test]
    fn all_or_nothing() {
        let (_d, cfg, lib, sym, fp) = world();
        let files = ["kicad_common.json", "sym-lib-table", "fp-lib-table"].map(|f| cfg.join(f));
        let before: Vec<Vec<u8>> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
        let same = || files.iter().zip(&before).all(|(f, b)| std::fs::read(f).unwrap() == *b);
        let p = plan(&cfg, "KiCad 9.0", &lib, false).unwrap();
        let w = prepare(&p).unwrap();
        assert_eq!(w.len(), 3);
        // the third rename fails: the first two are put back from the backups
        let e = commit(&w, Some(3)).unwrap_err().to_string();
        assert!(e.contains("fp-lib-table nicht geschrieben: Testfehler") && e.contains("aus der Sicherung zurückgeholt") && e.contains("kicad_common.json") && e.contains("unverändert"), "{e}");
        assert!(same());
        // the backups of the run stay, no temporary file is left
        let left = leftovers(&cfg);
        assert_eq!(left.iter().filter(|n| n.contains(".elager-backup-")).count(), 3, "{left:?}");
        assert!(left.iter().all(|n| n.contains(".elager-backup-")), "{left:?}");
        // put back means written anew: a plan read before is stale now
        assert!(commit(&w, None).unwrap_err().to_string().contains("inzwischen geändert"));
        assert!(same());
        // the first one fails: nothing to put back
        let p = plan(&cfg, "KiCad 9.0", &lib, false).unwrap();
        let w = prepare(&p).unwrap();
        let e = commit(&w, Some(1)).unwrap_err().to_string();
        assert!(e.contains("kicad_common.json nicht geschrieben") && !e.contains("zurückgeholt"), "{e}");
        assert!(same());
        for b in leftovers(&cfg) {
            std::fs::remove_file(cfg.join(b)).unwrap();
        }
        // a file saved after the plan was read: nothing written, nothing left behind
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&files[2], fp.replace("Da", "Do")).unwrap();
        let e = commit(&w, None).unwrap_err().to_string();
        assert!(e.contains("fp-lib-table hat sich inzwischen geändert"), "{e}");
        assert!(leftovers(&cfg).is_empty(), "{:?}", leftovers(&cfg));
        assert_eq!(std::fs::read(&files[0]).unwrap(), before[0]);
        assert_eq!(std::fs::read_to_string(&files[1]).unwrap(), sym);
        // also caught while preparing; then the same content with only a new time
        assert!(prepare(&p).unwrap_err().to_string().contains("inzwischen geändert"));
        std::fs::write(&files[2], &fp).unwrap();
        let w = prepare(&plan(&cfg, "KiCad 9.0", &lib, false).unwrap()).unwrap();
        let f = std::fs::File::options().write(true).open(&files[1]).unwrap();
        f.set_modified(SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
        drop(f);
        let e = commit(&w, None).unwrap_err().to_string();
        assert!(e.contains("sym-lib-table hat sich inzwischen geändert"), "{e}");
        assert!(leftovers(&cfg).is_empty());
        // a table whose plan no longer fits its entries is refused
        let mut p = plan(&cfg, "KiCad 9.0", &lib, false).unwrap();
        p.sym.stale[0].index = 2;
        assert!(new_table(&p.sym).unwrap_err().to_string().contains("nicht mehr an seiner Stelle"));
    }

    #[test]
    fn half_made_or_unreadable_clone_removes_nothing() {
        let (_d, cfg, lib, _sym, _fp) = world();
        // committed but not (yet) in the working tree – a clone killed while checking out
        std::fs::remove_file(lib.join("Gut.kicad_sym")).unwrap();
        let p = plan(&cfg, "KiCad 9.0", &lib, false).unwrap();
        assert!(!p.sym.stale.iter().any(|s| s.name == "Gut"), "{:?}", p.sym.stale);
        // no commit at all (a clone being made): nothing stale, the reason shown
        std::fs::remove_dir_all(lib.join(".git")).unwrap();
        git(&lib, &["init", "-q"]);
        let p = plan(&cfg, "KiCad 9.0", &lib, false).unwrap();
        assert!(p.sym.stale.is_empty() && p.fp.stale.is_empty() && p.sym.retarget.is_empty());
        assert!(describe(&p).contains("Veraltete Einträge nicht gesucht: der Klon hat noch keinen vollständigen Stand"), "{}", describe(&p));
        // an empty folder without git
        let empty = lib.parent().unwrap().join("leer");
        std::fs::create_dir_all(&empty).unwrap();
        let p = plan(&cfg, "KiCad 9.0", &empty, false).unwrap();
        assert!(p.sym.stale.is_empty() && p.fp.stale.is_empty());
    }

    /// An entry whose target cannot be looked at (no permission) stays.
    #[cfg(unix)]
    #[test]
    fn unreadable_target_keeps_the_entry() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            return; // root reads everything
        }
        let (_d, cfg, lib, _sym, _fp) = world();
        let t = cfg.join("sym-lib-table");
        let text = std::fs::read_to_string(&t).unwrap().replace(
            "\r\n)\r\n",
            "\r\n  (lib (name \"Zu\")(type \"KiCad\")(uri \"${ELAGER_LIB}/zu/Zu.kicad_sym\")(options \"\")(descr \"\"))\r\n)\r\n",
        );
        std::fs::write(&t, text).unwrap();
        std::fs::create_dir_all(lib.join("zu")).unwrap();
        std::fs::set_permissions(lib.join("zu"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let p = plan(&cfg, "KiCad 9.0", &lib, false);
        std::fs::set_permissions(lib.join("zu"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = p.unwrap();
        assert!(!p.sym.stale.iter().any(|s| s.name == "Zu"), "{:?}", p.sym.stale);
        assert!(p.sym.clashes.iter().any(|c| c.starts_with("Zu: ${ELAGER_LIB}/zu/Zu.kicad_sym nicht prüfbar") && c.ends_with("– bleibt")), "{:?}", p.sym.clashes);
    }

    #[test]
    fn clone_paths() {
        assert_eq!(clone_path("${ELAGER_LIB}/sym/A.kicad_sym"), Some("sym/A.kicad_sym"));
        for no in ["${ELAGER_LIB}/../x", "${ELAGER_LIB}//abs", "${ELAGER_LIB}/a/./b", "${ELAGER_LIB}/", "${ELAGER_LIB}/a/", "${ELAGER_LIB}/C:/x", "${ELAGER_LIB}/a\\b", "${ELAGER_LIBX}/a", "/x/${ELAGER_LIB}/a"] {
            assert_eq!(clone_path(no), None, "{no}");
        }
    }

    #[test]
    fn leftovers_and_backup_order() {
        let (_d, cfg, lib, _sym, _fp) = world();
        // a run killed between renames left its temporary files
        for n in [".sym-lib-table.elager-tmp-4711", ".fp-lib-table.elager-restore-99", ".sym-lib-table.elager-tmp-x", "sym-lib-table.elager-tmp-1"] {
            std::fs::write(cfg.join(n), "alt").unwrap();
        }
        // older backups, one with a newer modification time than its name says
        for n in ["20200101-000000", "20200101-000001", "20200101-000001-2", "20200102-000000", "20200103-000000", "20200104-000000"] {
            std::fs::write(cfg.join(format!("sym-lib-table.elager-backup-{n}")), "b").unwrap();
        }
        let f = std::fs::File::options().write(true).open(cfg.join("sym-lib-table.elager-backup-20200101-000000")).unwrap();
        f.set_modified(SystemTime::now() + std::time::Duration::from_secs(3600)).unwrap();
        drop(f);
        let p = plan(&cfg, "KiCad 9.0", &lib, false).unwrap();
        commit(&prepare(&p).unwrap(), None).unwrap();
        let left = leftovers(&cfg);
        assert!(!left.iter().any(|n| n.contains("tmp-4711") || n.contains("restore-99")), "{left:?}");
        // not our pattern: left alone
        assert!(left.iter().any(|n| n == ".sym-lib-table.elager-tmp-x"), "{left:?}");
        let mut bk: Vec<&String> = left.iter().filter(|n| n.starts_with("sym-lib-table.elager-backup-")).collect();
        bk.sort();
        assert_eq!(bk.len(), KEEP_BACKUPS, "{bk:?}");
        // the oldest by name went, whatever its modification time
        assert!(!bk.iter().any(|n| n.ends_with("20200101-000000") || n.ends_with("20200101-000001")), "{bk:?}");
        assert_eq!(backup_stamp("20200101-000001-2"), Some(("20200101-000001".into(), 2)));
        assert_eq!(backup_stamp("20200101-000001"), Some(("20200101-000001".into(), 1)));
        assert_eq!(backup_stamp("kaputt"), None);
    }

    #[test]
    fn hints() {
        let p = Pending { new: vec!["A".into()], stale: vec![] };
        assert!(hint(&p).contains("noch nicht eingetragen") && !hint(&p).contains("nicht mehr gibt"));
        let p = Pending { new: vec![], stale: vec!["Alt".into(), "Weg".into()] };
        let h = hint(&p);
        assert!(h.starts_with("2 Eintrag/Einträge") && h.contains("nicht mehr (oder an anderer Stelle) gibt") && h.contains("entfernen oder anpassen würde") && h.contains("Alt"), "{h}");
        assert!(Pending::default().is_empty());
    }
}
