// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! KiCad project text variables written when a revision is released.
//!
//! - **What:** `ELAGER_VERSION`, `ELAGER_REV`, `ELAGER_TAG`, `ELAGER_DATE`
//!   (release date, `YYYY-MM-DD`) and `ELAGER_CODE` (`EL-P<project>`) in the
//!   object `text_variables` of every `.kicad_pro` of the released line. KiCad
//!   resolves `${ELAGER_TAG}` etc. in board and schematic (e.g. a text on B.SilkS).
//! - **Which values:** those of the revision being released, on its line: the
//!   tag of a variant line is `v<Version>-<Name>-<Rev>`; the code is the
//!   project's (variants have none of their own). A sub-project with its own
//!   folder writes its own code.
//! - **How:** from the head commit of the line (never the working tree), only
//!   files tracked there; the file is changed as text: the value of
//!   `text_variables` is replaced (or the key inserted where KiCad's sorted
//!   order puts it), everything else stays byte for byte. Other variables in
//!   the object stay. A file that already holds the values is not touched; no
//!   file changed → no commit.
//! - **Commit:** one commit `ElagER: Textvariablen für <tag>` on top of the head
//!   (built with a temporary index, author the ElagER user); the release then
//!   tags it. The main line's folder is fast-forwarded (as "Gerber neu
//!   erzeugen" does), a variant's branch moved by compare-and-swap. [`undo`]
//!   takes it back when tagging or the database step fails.
//! - `.kicad_pcb` and `.kicad_sch` are never written.

use crate::gitrepo::{run_env, Out, TIMEOUT};
use anyhow::{anyhow, bail, Result};
use serde_json::{Map, Value};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Name of the JSON key in `.kicad_pro`.
pub const KEY: &str = "text_variables";

/// The variables of a release, in KiCad's (sorted) order.
pub fn vars(version: &str, revision: &str, tag: &str, date: chrono::NaiveDate, project_id: i64) -> Vec<(String, String)> {
    let mut v = vec![
        ("ELAGER_CODE".to_string(), format!("EL-P{project_id}")),
        ("ELAGER_DATE".to_string(), date.format("%Y-%m-%d").to_string()),
        ("ELAGER_REV".to_string(), revision.trim().to_string()),
        ("ELAGER_TAG".to_string(), tag.to_string()),
        ("ELAGER_VERSION".to_string(), version.trim().to_string()),
    ];
    v.sort();
    v
}

/// One top-level member of a JSON object: byte offsets of the key's opening
/// quote and of the value.
struct Member {
    key: String,
    key_start: usize,
    value: std::ops::Range<usize>,
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    i
}

/// End of the string starting at `b[i] == '"'` (index after the closing quote).
fn string_end(b: &[u8], mut i: usize) -> Result<usize> {
    i += 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Ok(i + 1),
            _ => i += 1,
        }
    }
    bail!("Zeichenkette nicht abgeschlossen")
}

/// End of the JSON value starting at `i`.
fn value_end(b: &[u8], i: usize) -> Result<usize> {
    match b.get(i) {
        Some(b'"') => string_end(b, i),
        Some(b'{') | Some(b'[') => {
            let mut depth = 0usize;
            let mut j = i;
            while j < b.len() {
                match b[j] {
                    b'"' => {
                        j = string_end(b, j)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(j + 1);
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            bail!("Objekt nicht abgeschlossen")
        }
        Some(_) => {
            let mut j = i;
            while j < b.len() && !matches!(b[j], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                j += 1;
            }
            Ok(j)
        }
        None => bail!("Wert fehlt"),
    }
}

/// The members of the top-level object of `text` (valid JSON, checked before)
/// and the offset of its closing brace.
fn members(text: &str) -> Result<(Vec<Member>, usize, usize)> {
    let b = text.as_bytes();
    let open = skip_ws(b, 0);
    if b.get(open) != Some(&b'{') {
        bail!("kein JSON-Objekt");
    }
    let mut out = Vec::new();
    let mut i = skip_ws(b, open + 1);
    if b.get(i) == Some(&b'}') {
        return Ok((out, open, i));
    }
    loop {
        if b.get(i) != Some(&b'"') {
            bail!("Schlüssel erwartet");
        }
        let ke = string_end(b, i)?;
        let key: String = serde_json::from_str(&text[i..ke])?;
        let colon = skip_ws(b, ke);
        if b.get(colon) != Some(&b':') {
            bail!("„:“ erwartet");
        }
        let vs = skip_ws(b, colon + 1);
        let ve = value_end(b, vs)?;
        out.push(Member { key, key_start: i, value: vs..ve });
        let next = skip_ws(b, ve);
        match b.get(next) {
            Some(b',') => i = skip_ws(b, next + 1),
            Some(b'}') => return Ok((out, open, next)),
            _ => bail!("„,“ oder „}}“ erwartet"),
        }
    }
}

/// `text_variables` rendered as KiCad writes it, the members on level 2.
fn render(map: &Map<String, Value>, ind: &str, nl: &str) -> Result<String> {
    if map.is_empty() {
        return Ok("{}".into());
    }
    let mut s = String::from("{");
    for (n, (k, v)) in map.iter().enumerate() {
        if n > 0 {
            s.push(',');
        }
        s.push_str(nl);
        s.push_str(ind);
        s.push_str(ind);
        s.push_str(&serde_json::to_string(k)?);
        s.push_str(": ");
        s.push_str(&serde_json::to_string(v)?);
    }
    s.push_str(nl);
    s.push_str(ind);
    s.push('}');
    Ok(s)
}

/// The content of a `.kicad_pro` with `vars` set in `text_variables`; None
/// when it holds them already. Other keys and other variables stay as they are.
pub fn apply(text: &str, vars: &[(String, String)]) -> Result<Option<String>> {
    let (bom, body) = match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    };
    let doc: Value = serde_json::from_str(body).map_err(|e| anyhow!("kein gültiges JSON ({e})"))?;
    let Value::Object(top) = &doc else { bail!("kein JSON-Objekt") };
    let old = match top.get(KEY) {
        None => None,
        Some(Value::Object(m)) => Some(m.clone()),
        Some(_) => bail!("„{KEY}“ ist kein Objekt"),
    };
    let mut want = old.clone().unwrap_or_default();
    let was_sorted = want.keys().zip(want.keys().skip(1)).all(|(a, b)| a <= b);
    for (k, v) in vars {
        want.insert(k.clone(), Value::String(v.clone()));
    }
    if was_sorted {
        let mut all: Vec<(String, Value)> = want.into_iter().collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        want = all.into_iter().collect();
    }
    if old.as_ref() == Some(&want) {
        return Ok(None);
    }

    let nl = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let (ms, open, close) = members(body)?;
    let ind: String = match ms.first() {
        Some(m) => {
            let line_start = body[..m.key_start].rfind('\n').map(|p| p + 1).unwrap_or(0);
            let lead = &body[line_start..m.key_start];
            if !lead.is_empty() && lead.chars().all(|c| c == ' ' || c == '\t') { lead.to_string() } else { "  ".into() }
        }
        None => "  ".into(),
    };
    let obj = render(&want, &ind, nl)?;
    let key = serde_json::to_string(KEY)?;
    let out = if let Some(m) = ms.iter().find(|m| m.key == KEY) {
        format!("{}{obj}{}", &body[..m.value.start], &body[m.value.end..])
    } else if ms.is_empty() {
        format!("{}{nl}{ind}{key}: {obj}{nl}{}", &body[..open + 1], &body[close..])
    } else {
        let top_sorted = ms.iter().zip(ms.iter().skip(1)).all(|(a, b)| a.key <= b.key);
        match ms.iter().find(|m| top_sorted && m.key.as_str() > KEY) {
            Some(m) => format!("{}{key}: {obj},{nl}{ind}{}", &body[..m.key_start], &body[m.key_start..]),
            None => {
                let last = ms.last().map(|m| m.value.end).unwrap_or(open + 1);
                format!("{},{nl}{ind}{key}: {obj}{}", &body[..last], &body[last..])
            }
        }
    };
    // the result must be the same document with only the variables changed
    let mut expect = top.clone();
    expect.insert(KEY.into(), Value::Object(want.clone()));
    match serde_json::from_str::<Value>(&out) {
        Ok(Value::Object(got)) if got == expect && got.get(KEY) == Some(&Value::Object(want)) => Ok(Some(format!("{bom}{out}"))),
        _ => bail!("Textvariablen ließen sich nicht sicher eintragen"),
    }
}

/// KiCad lock files (`~<file>.lck`) in `dir` and below (hidden folders left
/// out, symlinks not followed); None when the folder cannot be scanned fully.
pub fn lock_files(dir: &Path) -> Option<Vec<PathBuf>> {
    const MAX: usize = 50_000;
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).ok()? {
            let e = e.ok()?;
            seen += 1;
            if seen > MAX {
                return None;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let t = e.file_type().ok()?;
            if t.is_dir() && !name.starts_with('.') {
                todo.push(e.path());
            } else if t.is_file() && crate::gitpaths::is_lock_file(&name) {
                out.push(e.path());
            }
        }
    }
    Some(out)
}

/// Refuses when KiCad has the project in `dir` open (its lock files there):
/// KiCad would write the old values back when saving.
pub async fn ensure_closed(dir: &Path) -> Result<()> {
    let d = dir.to_path_buf();
    let found = tokio::task::spawn_blocking(move || lock_files(&d)).await?;
    match found {
        None => Err(crate::domain::conflict("Projekt in KiCad schließen, dann freigeben (KiCad-Sperrdateien im Projektordner nicht prüfbar)")),
        Some(f) if !f.is_empty() => {
            let n = f[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Err(crate::domain::conflict(format!("Projekt in KiCad schließen, dann freigeben (Sperrdatei {n})")))
        }
        Some(_) => Ok(()),
    }
}

fn env() -> Vec<(&'static str, &'static OsStr)> {
    crate::githttp::isolated().to_vec()
}

async fn git(dir: &Path, args: &[&str], id: Option<&(String, String)>, extra: &[(&str, &OsStr)]) -> Result<Out> {
    let mut e: Vec<(&str, &OsStr)> = env();
    e.extend_from_slice(extra);
    run_env(dir, args, id, TIMEOUT, &e).await
}

async fn must(dir: &Path, args: &[&str], id: Option<&(String, String)>, extra: &[(&str, &OsStr)]) -> Result<Out> {
    let o = git(dir, args, id, extra).await?;
    if !o.ok {
        bail!("git {}: {}", args.iter().find(|a| !a.starts_with('-')).unwrap_or(&""), o.reason());
    }
    Ok(o)
}

/// A temporary folder inside the repository's `.git`, removed when dropped.
struct Work(PathBuf);

impl Work {
    fn new(dir: &Path) -> Result<Work> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = dir.join(".git").join(format!("elager-textvar-{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&p)?;
        Ok(Work(p))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A `.kicad_pro` that ElagER writes (tracked, regular file).
fn is_project_file(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".kicad_pro") && !crate::gitpaths::withheld_import(path)
}

/// Commit on top of `base` with the variables in every `.kicad_pro` of its
/// tree; None when no file changes. Returns the new commit and the files.
pub async fn commit(dir: &Path, base: &str, vars: &[(String, String)], message: &str, id: &(String, String)) -> Result<Option<(String, Vec<String>)>> {
    crate::gitrepo::check_safe(dir).await?;
    let o = must(dir, &["-c", "core.quotePath=false", "ls-tree", "-r", "-z", "--full-tree", base], None, &[]).await?;
    let mut files: Vec<(String, String, Vec<u8>)> = Vec::new();
    for entry in o.stdout.split(|c| *c == 0).filter(|e| !e.is_empty()) {
        let entry = String::from_utf8_lossy(entry);
        let Some((meta, path)) = entry.split_once('\t') else { continue };
        let mut f = meta.split(' ');
        let (mode, kind) = (f.next().unwrap_or(""), f.next().unwrap_or(""));
        if kind != "blob" || !(mode == "100644" || mode == "100755") || !is_project_file(path) {
            continue;
        }
        let blob = must(dir, &["cat-file", "blob", &format!("{base}:{path}")], None, &[]).await?;
        let text = String::from_utf8(blob.stdout).map_err(|_| anyhow!("{path}: keine UTF-8-Datei"))?;
        if let Some(new) = apply(&text, vars).map_err(|e| anyhow!("{path}: {e}"))? {
            files.push((mode.to_string(), path.to_string(), new.into_bytes()));
        }
    }
    if files.is_empty() {
        return Ok(None);
    }
    let work = Work::new(dir)?;
    let index = work.0.join("index");
    let ienv: [(&str, &OsStr); 1] = [("GIT_INDEX_FILE", index.as_os_str())];
    must(dir, &["read-tree", base], None, &ienv).await?;
    for (n, (mode, path, bytes)) in files.iter().enumerate() {
        let f = work.0.join(format!("f{n}"));
        tokio::fs::write(&f, bytes).await?;
        let fs: OsString = f.into_os_string();
        let sha = must(dir, &["hash-object", "-w", "--no-filters", "--", &fs.to_string_lossy()], None, &ienv).await?.text();
        must(dir, &["update-index", "--add", "--cacheinfo", &format!("{mode},{sha},{path}")], None, &ienv).await?;
    }
    let tree = must(dir, &["write-tree"], None, &ienv).await?.text();
    let new = must(dir, &["commit-tree", &tree, "-p", base, "-m", message], Some(id), &[]).await?.text();
    Ok(Some((new, files.into_iter().map(|f| f.1).collect())))
}

/// How the line was moved to the commit with the variables.
#[derive(Debug)]
pub enum Moved {
    /// The folder's checked-out branch (or HEAD) fast-forwarded.
    Worktree { base: String, new: String },
    /// A branch that is not checked out, moved by compare-and-swap.
    Ref { name: String, base: String, new: String },
}

impl Moved {
    pub fn commit(&self) -> &str {
        match self {
            Moved::Worktree { new, .. } | Moved::Ref { new, .. } => new,
        }
    }
}

/// Moves the line from `base` to `new`: `branch` None = the folder's HEAD
/// (main line); a branch checked out in the folder is fast-forwarded there
/// too, any other is moved without touching the working tree.
pub async fn advance(dir: &Path, branch: Option<&str>, base: &str, new: &str) -> Result<Moved> {
    let checked_out = crate::gitrepo::checked_out_branch(dir).await?;
    match branch {
        Some(b) if checked_out.as_deref() != Some(b) => {
            let name = format!("refs/heads/{b}");
            must(dir, &["update-ref", "-m", "ElagER: Textvariablen", &name, new, base], None, &[]).await?;
            Ok(Moved::Ref { name, base: base.into(), new: new.into() })
        }
        _ => {
            crate::library::clear_stale_lock(dir).await;
            must(dir, &["-c", "core.symlinks=false", "merge", "-q", "--ff-only", "--no-overwrite-ignore", new], None, &[]).await?;
            let head = must(dir, &["rev-parse", "HEAD"], None, &[]).await?.text();
            if head != new {
                bail!("Projektordner steht nach dem Übernehmen nicht auf dem neuen Commit");
            }
            Ok(Moved::Worktree { base: base.into(), new: new.into() })
        }
    }
}

/// Takes [`advance`] back (the release failed); only when nothing moved the line since.
/// Returns a note for the user's error message when the commit stays.
pub async fn undo(dir: &Path, m: &Moved) -> Option<String> {
    let r = match m {
        Moved::Ref { name, base, new } => must(dir, &["update-ref", "-m", "ElagER: Freigabe gescheitert", name, base, new], None, &[]).await.map(|_| ()),
        Moved::Worktree { base, new } => match must(dir, &["rev-parse", "HEAD"], None, &[]).await {
            Ok(h) if h.text() == *new => must(dir, &["-c", "core.symlinks=false", "reset", "-q", "--keep", base], None, &[]).await.map(|_| ()),
            Ok(_) => Err(anyhow!("HEAD steht nicht mehr auf {new}")),
            Err(e) => Err(e),
        },
    };
    match r {
        Ok(()) => None,
        Err(e) => {
            tracing::warn!("Commit mit den KiCad-Textvariablen in {} nicht zurückgenommen: {e:#}", dir.display());
            Some(format!(" (der Commit {} mit den KiCad-Textvariablen blieb stehen: {e:#})", &m.commit()[..m.commit().len().min(12)]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v() -> Vec<(String, String)> {
        vars("1.0", "A", "v1.0-A", chrono::NaiveDate::from_ymd_opt(2026, 12, 20).unwrap(), 42)
    }

    const PRO: &str = "{\n  \"board\": {\n    \"design_settings\": {\n      \"defaults\": {\n        \"apply_defaults_to_fp_fields\": false,\n        \"board_outline_line_width\": 0.049999999999999996,\n        \"copper_text_size_v\": 1.5\n      }\n    }\n  },\n  \"meta\": {\n    \"filename\": \"Board.kicad_pro\",\n    \"version\": 1\n  },\n  \"sheets\": [\n    [\n      \"e63e39d7-6ac0-4ffd-8aa3-1841a4541b55\",\n      \"Root\"\n    ]\n  ],\n  \"text_variables\": {}\n}\n";

    #[test]
    fn writes_into_empty_object_and_keeps_the_rest() {
        let out = apply(PRO, &v()).unwrap().unwrap();
        let want = "  \"text_variables\": {\n    \"ELAGER_CODE\": \"EL-P42\",\n    \"ELAGER_DATE\": \"2026-12-20\",\n    \"ELAGER_REV\": \"A\",\n    \"ELAGER_TAG\": \"v1.0-A\",\n    \"ELAGER_VERSION\": \"1.0\"\n  }\n}\n";
        assert!(out.ends_with(want), "{out}");
        // everything before is byte for byte the same (the float too)
        assert_eq!(&out[..PRO.find("  \"text_variables\"").unwrap()], &PRO[..PRO.find("  \"text_variables\"").unwrap()]);
        assert!(out.contains("0.049999999999999996"));
        // idempotent
        assert_eq!(apply(&out, &v()).unwrap(), None);
    }

    #[test]
    fn inserts_missing_key_in_sorted_place() {
        let pro = PRO.replace(",\n  \"text_variables\": {}", "").replace("  \"sheets\"", "  \"schematic\": {\n    \"legacy_lib_dir\": \"\"\n  },\n  \"sheets\"") + "";
        let pro = pro.trim_end().strip_suffix('}').unwrap().to_string() + "  ,\"zzz\": 1\n}\n";
        let out = apply(&pro, &v()).unwrap().unwrap();
        let tv = out.find("\"text_variables\"").unwrap();
        assert!(out.find("\"sheets\"").unwrap() < tv && tv < out.find("\"zzz\"").unwrap(), "{out}");
        let j: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(j["text_variables"]["ELAGER_TAG"], "v1.0-A");
        assert_eq!(j["zzz"], 1);
        assert_eq!(apply(&out, &v()).unwrap(), None);
    }

    #[test]
    fn appends_at_end_and_keeps_other_variables() {
        let pro = "{\r\n\t\"meta\": {\r\n\t\t\"version\": 1\r\n\t},\r\n\t\"a\": 2\r\n}";
        let out = apply(pro, &v()).unwrap().unwrap();
        assert!(out.contains("\t\"a\": 2,\r\n\t\"text_variables\": {\r\n\t\t\"ELAGER_CODE\""), "{out:?}");
        // other variables stay, ours are updated
        let other = out.replace("\"ELAGER_CODE\": \"EL-P42\"", "\"BOARD\": \"X\",\r\n\t\t\"ELAGER_CODE\": \"EL-P1\"");
        let out2 = apply(&other, &v()).unwrap().unwrap();
        let j: Value = serde_json::from_str(&out2).unwrap();
        assert_eq!((j["text_variables"]["BOARD"].as_str(), j["text_variables"]["ELAGER_CODE"].as_str()), (Some("X"), Some("EL-P42")));
        assert!(out2.find("\"BOARD\"").unwrap() < out2.find("\"ELAGER_CODE\"").unwrap());
        // empty object and BOM
        let out3 = apply("\u{feff}{}", &v()).unwrap().unwrap();
        assert!(out3.starts_with("\u{feff}{\n  \"text_variables\": {\n"), "{out3:?}");
    }

    #[test]
    fn refuses_what_is_no_project_file() {
        assert!(apply("[1]", &v()).is_err());
        assert!(apply("{\"text_variables\": 3}", &v()).is_err());
        assert!(apply("{nope", &v()).is_err());
    }

    /// Umlauts in folder and file names; a tracked symlink named `.kicad_pro`
    /// (pointing outside the repository) and a backup copy are left alone.
    #[cfg(unix)]
    #[tokio::test]
    async fn commit_handles_umlauts_and_skips_symlinks() {
        let git = |dir: &Path, args: &[&str]| {
            let o = std::process::Command::new("git").arg("-C").arg(dir).args(args).env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap();
            assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8(o.stdout).unwrap().trim().to_string()
        };
        if !std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let outside = d.path().join("outside.kicad_pro");
        std::fs::write(&outside, "{}\n").unwrap();
        let dir = d.path().join("Fräslift");
        std::fs::create_dir_all(dir.join("Gehäuse")).unwrap();
        std::fs::create_dir_all(dir.join("Fräslift-backups")).unwrap();
        std::fs::write(dir.join("Gehäuse").join("Fräslift.kicad_pro"), "{\n  \"meta\": {\n    \"version\": 1\n  }\n}\n").unwrap();
        std::fs::write(dir.join("Fräslift-backups").join("alt.kicad_pro"), "{}\n").unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("Link.kicad_pro")).unwrap();
        git(&dir, &["init", "-q"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["-c", "user.name=T", "-c", "user.email=t@x", "commit", "-q", "-m", "init"]);
        let base = git(&dir, &["rev-parse", "HEAD"]);
        let (new, files) = commit(&dir, &base, &v(), "x", &("t".into(), "t@x".into())).await.unwrap().unwrap();
        assert_eq!(files, vec!["Gehäuse/Fräslift.kicad_pro".to_string()]);
        let shown = git(&dir, &["show", &format!("{new}:Gehäuse/Fräslift.kicad_pro")]);
        assert_eq!(serde_json::from_str::<Value>(&shown).unwrap()["text_variables"]["ELAGER_TAG"], "v1.0-A");
        assert_eq!(git(&dir, &["-c", "core.quotePath=false", "diff", "--name-only", &base, &new]), "Gehäuse/Fräslift.kicad_pro");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "{}\n", "symlink target untouched");
        // the temporary index is gone, the folder's own index untouched
        assert!(!std::fs::read_dir(dir.join(".git")).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("elager-textvar-")));
        assert_eq!(git(&dir, &["status", "--porcelain"]), "");
    }

    #[test]
    fn finds_lock_files() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(lock_files(d.path()).unwrap().len(), 0);
        std::fs::create_dir(d.path().join(".git")).unwrap();
        std::fs::write(d.path().join(".git").join("~x.kicad_pro.lck"), "").unwrap();
        assert_eq!(lock_files(d.path()).unwrap().len(), 0, "hidden folders do not count");
        std::fs::create_dir(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join("sub").join("~B.kicad_sch.lck"), "").unwrap();
        assert_eq!(lock_files(d.path()).unwrap().len(), 1);
    }
}
