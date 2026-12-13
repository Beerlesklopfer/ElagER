// SPDX-FileCopyrightText: 2026 ElageR contributors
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
//! - **How:** default is a dry run that shows every change. `--apply` refuses
//!   while a KiCad program runs (KiCad writes these files when it closes),
//!   writes a timestamped backup of each file before changing it and replaces
//!   the file atomically (temporary file, fsync, rename). The tables are read
//!   with [`crate::sexpr`] and only get new lines inserted.

use crate::sexpr::{self, LibEntry};
use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};

/// The name of the path variable.
pub const VAR: &str = "ELAGER_LIB";
/// Description of the added entries.
const DESCR: &str = "ElageR-Bibliothek (elager-cli)";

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

/// What setup would do with one library table.
#[derive(Debug, Default)]
pub struct TablePlan {
    pub file: PathBuf,
    /// the table's text as read (None: missing)
    pub text: Option<String>,
    pub add: Vec<LibEntry>,
    /// nicknames already there with the same URI
    pub present: Vec<String>,
    /// nicknames there with another URI (or twice in the clone): not touched
    pub clashes: Vec<String>,
}

/// What setup would do.
#[derive(Debug)]
pub struct Plan {
    pub config_dir: PathBuf,
    pub kicad: String,
    pub lib: PathBuf,
    pub common: PathBuf,
    /// ELAGER_LIB: (old value, new value) when it changes
    pub var_change: Option<(Option<String>, String)>,
    pub sym: TablePlan,
    pub fp: TablePlan,
}

impl Plan {
    pub fn changes(&self) -> bool {
        self.var_change.is_some() || !self.sym.add.is_empty() || !self.fp.add.is_empty()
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

fn plan_table(file: PathBuf, libs: &[(String, String)], kind: &str) -> Result<TablePlan> {
    let mut tp = TablePlan { file, ..Default::default() };
    let existing = match std::fs::read(&tp.file) {
        Ok(b) => {
            let text = String::from_utf8(b).map_err(|_| anyhow!("{} ist kein UTF-8 – nicht angefasst", tp.file.display()))?;
            let doc = sexpr::parse(&text).map_err(|e| anyhow!("{} ist nicht lesbar ({e}) – nicht angefasst", tp.file.display()))?;
            if doc.root.head() != Some(kind) {
                bail!("{} ist keine {kind}-Datei – nicht angefasst", tp.file.display());
            }
            tp.text = Some(text);
            sexpr::lib_entries(&doc)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => bail!("{}: {e}", tp.file.display()),
    };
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
        match existing.iter().find(|(n, _)| n == nick) {
            Some((_, u)) if *u == uri => tp.present.push(nick.clone()),
            Some((_, u)) => tp.clashes.push(format!("{nick}: schon eingetragen mit {u} (nicht {uri}) – nicht überschrieben")),
            None => tp.add.push(LibEntry { name: nick.clone(), uri, kind: "KiCad".into(), descr: DESCR.into() }),
        }
    }
    Ok(tp)
}

/// Works out the changes for KiCad in `config_dir` and the clone `lib`.
pub fn plan(config_dir: &Path, kicad: &str, lib: &Path) -> Result<Plan> {
    if !lib.is_absolute() {
        bail!("Der Bibliotheksordner {} ist kein absoluter Pfad – [Bibliothek] Ordner mit vollem Pfad (oder ~/…) angeben", lib.display());
    }
    let common = config_dir.join("kicad_common.json");
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&common).map_err(|e| anyhow!("{}: {e}", common.display()))?)
        .map_err(|e| anyhow!("{} ist kein gültiges JSON ({e}) – nicht angefasst", common.display()))?;
    let want = lib.to_string_lossy().into_owned();
    let old = v.pointer(&format!("/environment/vars/{VAR}")).and_then(|x| x.as_str()).map(String::from);
    let var_change = (old.as_deref() != Some(want.as_str())).then(|| (old, want));
    let (sym, fp) = clone_libraries(lib);
    let sym_t = config_dir.join("sym-lib-table");
    let fp_t = config_dir.join("fp-lib-table");
    let plan = Plan {
        config_dir: config_dir.to_path_buf(),
        kicad: kicad.to_string(),
        lib: lib.to_path_buf(),
        common,
        var_change,
        sym: plan_table(sym_t, &sym, "sym_lib_table")?,
        fp: plan_table(fp_t, &fp, "fp_lib_table")?,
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
        for e in &t.add {
            o += &format!("  + {} → {}\n", e.name, e.uri);
        }
        if !t.present.is_empty() {
            o += &format!("  schon eingetragen: {}\n", t.present.join(", "));
        }
        for c in &t.clashes {
            o += &format!("  ! {c}\n");
        }
        if t.add.is_empty() && t.present.is_empty() && t.clashes.is_empty() {
            o += "  keine Bibliotheken dieser Art im Klon\n";
        }
    }
    o
}

/// Backups kept per file (older ones are removed).
pub const KEEP_BACKUPS: usize = 5;

/// `<file>.elager-backup-<time>` next to the file (a number appended when
/// taken); only the newest [`KEEP_BACKUPS`] stay.
fn backup(file: &Path) -> Result<PathBuf> {
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut to = file.with_file_name(format!("{name}.elager-backup-{ts}"));
    let mut n = 1;
    while to.exists() {
        n += 1;
        to = file.with_file_name(format!("{name}.elager-backup-{ts}-{n}"));
    }
    std::fs::copy(file, &to).map_err(|e| anyhow!("Sicherung {} nicht anlegbar: {e}", to.display()))?;
    let prefix = format!("{name}.elager-backup-");
    let mut old: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(file.parent().unwrap_or(Path::new(".")))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path()))
        .collect();
    // newest first: modification time, then name (same second)
    old.sort_by(|a, b| b.cmp(a));
    for (_, p) in old.into_iter().skip(KEEP_BACKUPS) {
        if p != to {
            let _ = std::fs::remove_file(p);
        }
    }
    Ok(to)
}

/// Replaces `file` with `content` atomically (temporary file in the same
/// folder, fsync, rename), keeping its permissions.
fn write_atomic(file: &Path, content: &[u8]) -> Result<()> {
    use std::io::Write;
    let dir = file.parent().ok_or_else(|| anyhow!("Ungültiger Pfad {}", file.display()))?;
    let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.elager-tmp-{}", std::process::id()));
    let r = (|| -> Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(content)?;
        f.sync_all()?;
        drop(f);
        if let Ok(m) = std::fs::metadata(file) {
            std::fs::set_permissions(&tmp, m.permissions())?;
        }
        std::fs::rename(&tmp, file)?;
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r.map_err(|e| anyhow!("{} nicht geschrieben: {e:#}", file.display()))
}

/// Carries out `p`: backups first, then each file atomically. Returns the
/// backups made. A file that is a symlink (dotfile managers) is changed at
/// its target: backup, temporary file and rename in the target's folder, the
/// link stays. `kicad_closed`: the user says KiCad is closed – only needed
/// where the processes cannot be listed.
pub fn apply(p: &Plan, kicad_closed: bool) -> Result<Vec<PathBuf>> {
    match crate::projsync::kicad_running_checked() {
        Some(true) => bail!("KiCad läuft – es schreibt diese Dateien beim Schließen neu und würde die Änderung überschreiben. Erst alle KiCad-Fenster schließen, dann erneut"),
        Some(false) => {}
        None if kicad_closed => {}
        None => bail!("Ob KiCad läuft, lässt sich hier nicht feststellen – alle KiCad-Programme schließen und mit --kicad-closed bestätigen"),
    }
    let mut backups = Vec::new();
    // everything prepared before the first write: a table that cannot be read stops all
    let mut writes: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    if let Some((_, new)) = &p.var_change {
        let text = std::fs::read(&p.common)?;
        let mut v: serde_json::Value = serde_json::from_slice(&text)?;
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
        writes.push((p.common.clone(), out));
    }
    for t in [&p.sym, &p.fp] {
        if t.add.is_empty() {
            continue;
        }
        let text = t.text.as_deref().ok_or_else(|| anyhow!("{} fehlt", t.file.display()))?;
        // read again: unchanged since the plan (else the plan is stale)
        if std::fs::read_to_string(&t.file).ok().as_deref() != Some(text) {
            bail!("{} hat sich inzwischen geändert – bitte erneut aufrufen", t.file.display());
        }
        let doc = sexpr::parse(text)?;
        let out = sexpr::insert_entries(text, &doc, &t.add);
        // what is written must read back as the old table plus the new entries
        let check = sexpr::parse(&out)?;
        if sexpr::lib_entries(&check).len() != sexpr::lib_entries(&doc).len() + t.add.len() {
            bail!("{}: Ergebnis der Änderung nicht stimmig – nicht geschrieben", t.file.display());
        }
        writes.push((t.file.clone(), out.into_bytes()));
    }
    // through symlinks to the real files
    let writes: Vec<(PathBuf, Vec<u8>)> = writes
        .into_iter()
        .map(|(f, c)| Ok((std::fs::canonicalize(&f).map_err(|e| anyhow!("{}: {e}", f.display()))?, c)))
        .collect::<Result<_>>()?;
    for (f, _) in &writes {
        backups.push(backup(f)?);
    }
    for (f, content) in &writes {
        write_atomic(f, content)?;
    }
    Ok(backups)
}

/// Libraries of the clone not yet in KiCad's tables (by nickname) – for the
/// hint after a clone or sync. Empty when KiCad is not set up here or the
/// tables cannot be read.
pub fn unregistered(lib: &Path) -> Vec<String> {
    let Ok((dir, kicad)) = find_config(None) else { return Vec::new() };
    let Ok(p) = plan(&dir, &kicad, lib) else { return Vec::new() };
    p.sym.add.iter().chain(p.fp.add.iter()).map(|e| e.name.clone()).collect()
}

/// The hint for new, unregistered libraries.
pub fn hint(names: &[String]) -> String {
    format!(
        "{} Bibliothek(en) der ElageR-Bibliothek sind in KiCad noch nicht eingetragen ({}) – „elager-cli library setup“ zeigt, was es eintragen würde",
        names.len(),
        crate::gitc::files_summary(names)
    )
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
}
