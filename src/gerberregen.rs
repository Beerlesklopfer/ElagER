// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! "Gerber neu erzeugen": the Gerber and drill files of a line (main or a
//! variant `variante/<Name>`) made again from the `.kicad_pcb` at the head of
//! that line with kicad-cli, and committed to the line's branch.
//!
//! - **What is read:** the head commit of the line, from the git objects
//!   (never from the folder's working tree or a user's checkout). The KiCad
//!   files in the top of the project (`*.kicad_*`, library tables) are written
//!   to a temporary folder below ElagER's cache; the board is found there as
//!   [`crate::kicadapp::pcb_file`] finds it in a project folder.
//! - **Settings "as set in KiCad":** a board with stored plot settings
//!   (`pcbplotparams`) is plotted with `kicad-cli pcb export gerbers
//!   --board-plot-params` (layers, extensions, format, origin as in KiCad's
//!   plot dialog). Without them: common board-house defaults (copper, paste,
//!   silkscreen, mask, Edge.Cuts; Protel extensions). kicad-cli does not read
//!   KiCad's drill dialog: the drill files follow the drill files found in the
//!   line (one file or PTH/NPTH apart, mm or inch, a Gerber drill map), else
//!   Excellon, mm, PTH and NPTH apart; their origin follows the Gerber plot
//!   (auxiliary origin when the plot settings use it), so they line up.
//! - **Where the files go:** the folder holding the line's Gerber files; when
//!   several folders hold some, the plot settings' output folder among them
//!   (else refused, naming the folders). Without Gerber files: the plot
//!   settings' output folder (relative, inside the project), else `gerber/`.
//!   Every file kicad-cli wrote goes there; the Gerber/drill files there that
//!   kicad-cli did not write again are removed (stale).
//! - **Commit:** one commit `Gerber neu erzeugt aus <commit7>` on the line's
//!   branch, author the ElagER user; byte-identical output makes none. A
//!   variant's branch moves by compare-and-swap of the ref; the main line
//!   fast-forwards the project folder (`merge --ff-only`, nothing in the way
//!   is overwritten), as an accepted push does ([`crate::projectgit`]).
//! - **Main line's branch:** `main`, else `master`, else the checked-out
//!   branch unless a variant's ([`crate::domain::gerberzip::main_branch`]);
//!   it must be the branch checked out in the folder. A variant's branch must
//!   not be checked out there (its working tree would fall behind).
//! - **Refused (409):** database read-only, no git repository, the line
//!   locked (KiCad open, an elager-cli checkout, KiCad lock files in the
//!   folder or a folder that cannot be scanned for them), the line frozen (the
//!   main line: any project using the folder), uncommitted changes to the
//!   top-level KiCad files for the main line, the wrong branch checked out,
//!   the line changed while kicad-cli ran. No board: 404.
//! - **At once:** one export at a time on the server (a second one waits up
//!   to 20 s); requests for the same line queue, and one that came in before
//!   an export of its line started takes that export's result.

use crate::db::{Db, Row, RowExt};
use crate::domain::{conflict, folderlocks, not_found, variants, Actor};
use crate::files::FileAccess;
use crate::gitrepo::{run_env, Out, TIMEOUT_LONG};
use crate::kicadprog::Program;
use anyhow::Result;
use serde::Serialize;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Folder for the files when the line has none and the board names none.
pub const DEFAULT_DIR: &str = "gerber";
/// Folder below ElagER's cache for the temporary folders of the exports.
const WORK_DIR: &str = "gerber-regen";
/// Temporary folders older than this are leftovers (an export takes at most
/// two kicad-cli calls of [`CLI_TIMEOUT`]).
const LEFTOVER_AGE: Duration = Duration::from_secs(3600);
/// Longest one kicad-cli call may take.
const CLI_TIMEOUT: Duration = Duration::from_secs(300);
/// How long a request waits for the export of another line.
const OTHER_WAIT: Duration = Duration::from_secs(20);

/// Result of a regeneration.
#[derive(Debug, Clone, Serialize)]
pub struct Regenerated {
    /// `main` or the variant's name.
    pub line: String,
    pub branch: String,
    /// Commit the board was taken from (the head of the line before).
    pub source_commit: String,
    /// The new commit (None: output unchanged, nothing committed).
    pub commit: Option<String>,
    /// Whether a commit was made.
    pub changed: bool,
    /// Board file (relative to the project folder).
    pub board: String,
    /// Output folder relative to the project folder (`.` = the folder itself).
    pub dir: String,
    /// `board`: the board's own plot settings; `standard`: the defaults.
    pub settings: &'static str,
    /// Files written (relative paths) and stale ones removed.
    pub written: Vec<String>,
    pub removed: Vec<String>,
    /// Answered with the export of a request that came in just before.
    pub shared: bool,
    pub message: String,
}

/// The programs and the folder for temporary files.
pub struct Exporter {
    pub progs: Vec<Program>,
    pub work: PathBuf,
}

impl Exporter {
    /// kicad-cli as found on this machine ([`crate::kicadprog::candidates`],
    /// `ELAGER_KICAD_CLI` first), temporary files in ElagER's cache.
    pub fn local() -> Exporter {
        Exporter { progs: crate::kicadprog::candidates(crate::kicadprog::Tool::Cli), work: crate::kicadprog::cache_dir().join(WORK_DIR) }
    }
}

/// Removes temporary folders that an ElagER ended during an export left in
/// `<cache>/gerber-regen` (only there, only ones older than an hour).
pub fn remove_leftovers() {
    let n = remove_old_in(&crate::kicadprog::cache_dir().join(WORK_DIR), LEFTOVER_AGE);
    if n > 0 {
        tracing::info!("{n} liegengebliebene(n) temporäre(n) Gerber-Ordner entfernt");
    }
}

/// Removes the entries of `base` not changed for `age`; returns how many.
fn remove_old_in(base: &Path, age: Duration) -> usize {
    let Ok(rd) = std::fs::read_dir(base) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let Ok(m) = std::fs::symlink_metadata(e.path()) else { continue };
        if m.modified().ok().and_then(|t| t.elapsed().ok()).is_none_or(|d| d < age) {
            continue;
        }
        // never follows a symlink: a link is removed itself
        let ok = if m.is_dir() { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
        if ok.is_ok() {
            n += 1;
        }
    }
    n
}

/// Regenerates the Gerber files of line `line` (None/`main`: main line) of
/// project `id` (folder `dir`, resolved); see the module documentation.
pub async fn regenerate(db: &Db, fa: &FileAccess, actor: &Actor, id: i64, dir: &Path, line: Option<&str>, ex: &Exporter) -> Result<Regenerated> {
    // the moment the request came in: before the first await, so a request is
    // registered before any export it may share can start (variant names
    // count without regard to case)
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – Gerber neu erzeugen geht nicht"));
    }
    let line_key = if variants::is_main(line) { variants::MAIN.to_string() } else { line.unwrap_or_default().trim().to_lowercase() };
    let key = format!("{}\n{line_key}", dir.display());
    let ticket = line_entry(&key, |e| e.starts);
    let p = crate::domain::projects::ensure_live(db, id).await?;
    if let Some(orig) = p.int("id_id_version") {
        return Err(conflict(format!("Projekt #{id} ist ein älterer Versionsstand – Gerber nur im aktuellen Projekt #{orig} neu erzeugen")));
    }
    // only the folder's own repository counts (not one of a parent folder)
    if !dir.join(".git").exists() {
        return Err(conflict("Der Projektordner ist kein Git-Repository – Gerber neu erzeugen braucht ein Repository (zuerst „Repository anlegen“)"));
    }
    crate::gitrepo::check_safe(dir).await.map_err(|e| conflict(e.to_string()))?;
    let l = match variants::is_main(line) {
        true => None,
        false => Some(variants::find(db, id, line).await?),
    };
    let name = l.as_ref().map(|l| l.name.clone()).unwrap_or_else(|| variants::MAIN.into());
    let branch = match &l {
        Some(l) => l.branch.clone(),
        None => crate::domain::gerberzip::main_branch(dir)
            .await?
            .ok_or_else(|| conflict("Die Hauptlinie hat keinen Zweig (weder main noch master) – Gerber neu erzeugen geht nur auf einem Zweig"))?,
    };
    check_line(db, fa, id, dir, &p, l.as_ref(), &branch).await?;

    // requests for the same line queue; one that came in before an export
    // of the line started takes its result while the line is unchanged
    let lock = line_entry(&key, |e| e.lock.clone());
    let _line = lock.lock().await;
    let head = crate::gitrepo::branch_commit(dir, &branch).await?.ok_or_else(|| conflict(format!("Die Linie {name} hat noch keinen Commit")))?;
    if let Some(last) = line_entry(&key, |e| (e.starts > ticket).then(|| e.last.clone()).flatten()) {
        if last.commit.as_deref().unwrap_or(&last.source_commit) == head {
            return Ok(Regenerated { shared: true, ..last });
        }
    }
    static EXPORTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _permit = match tokio::time::timeout(OTHER_WAIT, EXPORTS.acquire()).await {
        Ok(p) => p?,
        Err(_) => return Err(conflict("Ein anderer Gerber-Export läuft noch – bitte gleich noch einmal versuchen")),
    };
    line_entry(&key, |e| e.starts += 1);
    let r = run(db, fa, actor, id, dir, &p, l.as_ref(), &name, &branch, &head, ex).await;
    if let Ok(r) = &r {
        line_entry(&key, |e| e.last = Some(r.clone()));
    }
    r
}

/// [`regenerate`] for project `id` with its folder and kicad-cli of this
/// machine, as a job of its own: a client that goes away does not stop it
/// between commit and branch update.
pub async fn regenerate_project(st: &crate::api::Shared, actor: Actor, id: i64, line: Option<String>) -> Result<Regenerated> {
    let dir = crate::api::project_folder(st, id)
        .await
        .map_err(|e| e.into_inner())?
        .ok_or_else(|| conflict("Für dieses Projekt ist kein Projektordner eingetragen"))?;
    let st = st.clone();
    tokio::spawn(async move { regenerate(&st.db, &st.files, &actor, id, &dir, line.as_deref(), &Exporter::local()).await }).await?
}

#[derive(Default)]
struct LineState {
    lock: Arc<tokio::sync::Mutex<()>>,
    /// Exports of the line started so far (a counter: "started after the
    /// request" is `starts > ticket`).
    starts: u64,
    last: Option<Regenerated>,
}

fn line_entry<R>(key: &str, f: impl FnOnce(&mut LineState) -> R) -> R {
    static LINES: Mutex<Option<HashMap<String, LineState>>> = Mutex::new(None);
    let mut m = LINES.lock().unwrap_or_else(|e| e.into_inner());
    f(m.get_or_insert_with(Default::default).entry(key.to_string()).or_default())
}

/// Refuses a line that is locked (KiCad, an elager-cli checkout, KiCad lock
/// files in the folder for the main line), frozen, or whose branch is not (the
/// main line) or is (a variant) the one checked out in the folder; the main
/// line also with uncommitted changes to the top-level KiCad files.
async fn check_line(db: &Db, fa: &FileAccess, id: i64, dir: &Path, p: &Row, l: Option<&variants::Line>, branch: &str) -> Result<()> {
    if let Some(lock) = folderlocks::of_line(db, fa, id, l.map(|l| l.name.as_str())).await? {
        return Err(conflict(format!("{} – Gerber erst neu erzeugen, wenn KiCad geschlossen ist", lock.message())));
    }
    let checked_out = crate::gitrepo::checked_out_branch(dir).await?;
    match l {
        None => {
            if checked_out.as_deref() != Some(branch) {
                let x = checked_out.unwrap_or_else(|| "kein Zweig (losgelöster HEAD)".into());
                return Err(conflict(format!("Im Projektordner ist {x} ausgecheckt, nicht {branch} – Gerber der Hauptlinie erst neu erzeugen, wenn dort {branch} ausgecheckt ist")));
            }
            // the project folder as a whole (it may sit below the lockable folder)
            if let Some(k) = folderlocks::key(fa, dir) {
                let fa2 = fa.clone();
                let files = tokio::task::spawn_blocking(move || folderlocks::lock_files(&fa2, &k))
                    .await?
                    .ok_or_else(|| conflict("KiCad-Sperrdateien nicht prüfbar (Projektordner nicht vollständig lesbar oder zu groß) – Gerber neu erzeugen abgelehnt"))?;
                if let Some(f) = files.first() {
                    let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    return Err(conflict(format!("KiCad hat das Projekt geöffnet (Sperrdatei {n}) – Gerber erst neu erzeugen, wenn KiCad geschlossen ist")));
                }
            }
            if board_dirty(dir).await? {
                return Err(conflict("Nicht eingecheckte Änderungen an der Platine im Projektordner – erst einchecken, dann Gerber neu erzeugen"));
            }
            if let Some(f) = crate::domain::revisions::frozen(db, p).await? {
                return Err(conflict(format!("Projekt #{id} ist als Version {} eingefroren – erst „Neue Revision beginnen“, dann Gerber neu erzeugen", f.label)));
            }
            // every project using the folder, as a push into it (projectgit::may_push)
            for row in crate::projectgit::rows_of_folder_in(db, fa, dir).await? {
                if let Some(f) = crate::domain::revisions::frozen(db, &row).await? {
                    let pid = row.int("id").unwrap_or(id);
                    return Err(conflict(format!("Projekt #{pid} (Ordner dieses Projekts) ist als Version {} eingefroren – erst „Neue Revision beginnen“, dann Gerber neu erzeugen", f.label)));
                }
            }
        }
        Some(l) => {
            if checked_out.as_deref() == Some(branch) {
                return Err(conflict(format!("Im Projektordner ist der Zweig {branch} ausgecheckt – Gerber der Variante erst neu erzeugen, wenn dort wieder die Hauptlinie ausgecheckt ist")));
            }
            if let Some(f) = crate::domain::revisions::frozen_line(db, l).await? {
                return Err(conflict(format!("Variante {} ist als Version {} eingefroren – erst „Neue Revision beginnen“, dann Gerber neu erzeugen", l.name, f.label)));
            }
        }
    }
    Ok(())
}

/// Uncommitted changes (or untracked files) among the top-level KiCad files
/// (`*.kicad_*`) of the folder's working tree; lock and backup files do not count.
async fn board_dirty(dir: &Path) -> Result<bool> {
    let args = ["--no-optional-locks", "-c", "core.quotePath=false", "status", "--porcelain", "-z", "--untracked-files=all", "--", ":(glob)*.kicad_*"];
    let o = git_must(dir, &args, None, &git_env(None)).await?;
    Ok(o.stdout.split(|b| *b == 0).filter(|e| e.len() > 3).any(|e| !crate::gitpaths::withheld_import(&String::from_utf8_lossy(&e[3..]))))
}

/// A temporary folder, removed when dropped.
struct Work(PathBuf);

impl Work {
    fn new(base: &Path) -> Result<Work> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = base.join(format!("{}-{nanos}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&p)?;
        Ok(Work(p))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git_env(index: Option<&Path>) -> Vec<(&'static str, OsString)> {
    let mut env: Vec<(&'static str, OsString)> = crate::githttp::isolated().iter().map(|(k, v)| (*k, v.to_os_string())).collect();
    if let Some(i) = index {
        env.push(("GIT_INDEX_FILE", i.as_os_str().to_os_string()));
    }
    env
}

async fn git_in(dir: &Path, args: &[&str], identity: Option<&(String, String)>, env: &[(&'static str, OsString)]) -> Result<Out> {
    let env: Vec<(&str, &OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
    run_env(dir, args, identity, TIMEOUT_LONG, &env).await
}

async fn git_must(dir: &Path, args: &[&str], identity: Option<&(String, String)>, env: &[(&'static str, OsString)]) -> Result<Out> {
    let o = git_in(dir, args, identity, env).await?;
    if !o.ok {
        anyhow::bail!("git {}: {}", args.iter().find(|a| !a.starts_with('-')).unwrap_or(&""), o.reason());
    }
    Ok(o)
}

/// Files of the top of the tree of `rev` that kicad-cli reads: KiCad files
/// (`*.kicad_*`) and the library tables.
fn kicad_top_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let kicad = lower.rsplit_once('.').is_some_and(|(_, e)| e.starts_with("kicad_"));
    (kicad || lower == "fp-lib-table" || lower == "sym-lib-table") && !crate::gitpaths::withheld_import(name)
}

/// Writes the KiCad files of the top of `rev` into `to`.
async fn write_top_files(dir: &Path, rev: &str, to: &Path) -> Result<()> {
    let o = git_must(dir, &["-c", "core.quotePath=false", "ls-tree", "-z", rev], None, &git_env(None)).await?;
    for entry in o.stdout.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let Ok(e) = std::str::from_utf8(entry) else { continue };
        let Some((meta, name)) = e.split_once('\t') else { continue };
        let mut it = meta.split_whitespace();
        let (mode, kind, obj) = (it.next(), it.next(), it.next());
        if kind != Some("blob") || !matches!(mode, Some("100644" | "100755")) || !kicad_top_file(name) || name.contains(['/', '\\']) {
            continue;
        }
        let Some(obj) = obj else { continue };
        let data = git_must(dir, &["cat-file", "blob", obj], None, &git_env(None)).await?.stdout;
        tokio::fs::write(to.join(name), data).await?;
    }
    Ok(())
}

/// What the board file says about plotting.
#[derive(Debug, Default, PartialEq)]
struct PlotParams {
    /// The board has stored plot settings (`pcbplotparams`).
    stored: bool,
    /// Output folder of the plot settings (as written, may be empty).
    output_dir: String,
    /// Plot (and drill) relative to the auxiliary origin.
    aux_origin: bool,
    /// Inner copper layers (`In1.Cu` …) of the board's layer table.
    inner: Vec<String>,
}

/// The string after `(<key> "` in `text`, KiCad escapes undone.
fn quoted_after(text: &str, key: &str) -> Option<String> {
    let start = text.find(&format!("({key} \""))? + key.len() + 3;
    let mut out = String::new();
    let mut esc = false;
    for c in text[start..].chars() {
        match (esc, c) {
            (true, c) => {
                out.push(c);
                esc = false;
            }
            (false, '\\') => esc = true,
            (false, '"') => return Some(out),
            (false, c) => out.push(c),
        }
    }
    None
}

fn plot_params(board: &str) -> PlotParams {
    let stored = board.contains("(pcbplotparams");
    let section = board.find("(pcbplotparams").map(|i| &board[i..]).unwrap_or("");
    let aux = section.find("(useauxorigin ").map(|i| &section[i + 14..]).is_some_and(|r| r.starts_with("yes") || r.starts_with("true"));
    // the layer table comes before the setup section
    let layers = board.find("(layers").map(|i| &board[i..]).map(|r| &r[..r.find("(setup").unwrap_or(r.len())]).unwrap_or("");
    let mut inner: Vec<(u32, String)> = layers
        .split('"')
        .filter_map(|t| {
            let n = t.strip_prefix("In")?.strip_suffix(".Cu")?;
            Some((n.parse::<u32>().ok()?, t.to_string()))
        })
        .collect();
    inner.sort();
    inner.dedup();
    PlotParams {
        stored,
        output_dir: if stored { quoted_after(section, "outputdirectory").unwrap_or_default() } else { String::new() },
        aux_origin: aux,
        inner: inner.into_iter().map(|(_, n)| n).collect(),
    }
}

/// The plot settings' output folder as a folder inside the project (relative,
/// `/`-separated, no `..`, nothing hidden or withheld); None when it is not one.
fn clean_output_dir(raw: &str) -> Option<String> {
    let s = raw.trim().replace('\\', "/");
    if s.is_empty() || s.starts_with('/') || s.contains(['$', ':', '~']) {
        return None;
    }
    let parts: Vec<&str> = s.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.iter().any(|p| *p == ".." || p.starts_with('.')) {
        return None;
    }
    let out = parts.join("/");
    (!crate::gitpaths::withheld_import(&format!("{out}/x.gbr"))).then_some(out)
}

/// Parent folder of a relative path (`""` for the top).
fn parent_of(rel: &str) -> &str {
    rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

/// The folder of the line's Gerber set, with its Gerber/drill files: the only
/// folder holding such files, else `preferred` (the plot settings' output
/// folder) when it holds some; several folders and none of them preferred:
/// refused (409) naming them.
fn existing_set(files: &[String], preferred: Option<&str>) -> Result<Option<(String, Vec<String>)>> {
    let mut by_dir: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
    for f in files {
        by_dir.entry(parent_of(f)).or_default().push(f.clone());
    }
    if by_dir.len() <= 1 {
        return Ok(by_dir.into_iter().next().map(|(d, f)| (d.to_string(), f)));
    }
    if let Some(f) = preferred.and_then(|p| by_dir.remove(p)) {
        return Ok(Some((preferred.unwrap_or_default().to_string(), f)));
    }
    let names: Vec<String> = by_dir.keys().map(|d| if d.is_empty() { "./".to_string() } else { format!("{d}/") }).collect();
    Err(conflict(format!(
        "Gerber-Dateien liegen in mehreren Ordnern ({}) und keiner ist der Ausgabeordner der Plot-Einstellungen – erst die überzähligen entfernen oder in KiCad den Ausgabeordner wählen",
        names.join(", ")
    )))
}

/// Drill settings taken from the drill files found in the line.
#[derive(Debug, PartialEq)]
struct DrillOpts {
    separate: bool,
    inch: bool,
    /// `--map-format` of a drill map found (`gerberx2`), None without one.
    map: Option<&'static str>,
}

fn drill_opts(existing: &[String], first_drill: Option<&str>) -> DrillOpts {
    let names: Vec<String> = existing.iter().map(|f| f.rsplit('/').next().unwrap_or(f).to_ascii_lowercase()).collect();
    let drl: Vec<&String> = names.iter().filter(|n| n.ends_with(".drl")).collect();
    let split = drl.iter().any(|n| n.ends_with("-pth.drl") || n.ends_with("-npth.drl"));
    let single = drl.iter().any(|n| !(n.ends_with("-pth.drl") || n.ends_with("-npth.drl")));
    let map = names.iter().any(|n| n.contains("-drl_map.") && n.ends_with(".gbr")).then_some("gerberx2");
    let inch = first_drill.is_some_and(|t| t.lines().take(40).any(|l| l.trim_start().starts_with("INCH")));
    DrillOpts { separate: split || !single, inch, map }
}

/// Runs kicad-cli with `args`; returns its log.
async fn run_cli(progs: &[Program], args: &[OsString]) -> Result<String> {
    if progs.is_empty() {
        return Err(conflict("kicad-cli nicht gefunden (KiCad 9 oder neuer installieren oder ELAGER_KICAD_CLI setzen)"));
    }
    let mut err = String::new();
    for p in progs {
        let mut cmd = tokio::process::Command::new(&p.prog);
        cmd.args(&p.pre).args(args).stdin(Stdio::null()).kill_on_drop(true);
        if let Some((k, v)) = crate::kicadprog::utf8_locale() {
            cmd.env(k, v);
        }
        let out = match tokio::time::timeout(CLI_TIMEOUT, cmd.output()).await {
            Err(_) => {
                err = "kicad-cli hat nach 5 Minuten nicht geantwortet".into();
                break;
            }
            Ok(Err(e)) => {
                err = format!("{}: {e}", p.display());
                continue;
            }
            Ok(Ok(o)) => o,
        };
        let log = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        if !out.status.success() {
            let tail: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).collect();
            err = format!("kicad-cli: {}", tail[tail.len().saturating_sub(3)..].join(" / "));
            break;
        }
        return Ok(log);
    }
    Err(conflict(if err.is_empty() { "kicad-cli nicht startbar".to_string() } else { err }))
}

/// Board-house defaults when the board has no plot settings.
fn default_layers(inner: &[String]) -> String {
    let mut l = vec!["F.Cu".to_string()];
    l.extend(inner.iter().cloned());
    l.extend(["B.Cu", "F.Paste", "B.Paste", "F.SilkS", "B.SilkS", "F.Mask", "B.Mask", "Edge.Cuts"].map(String::from));
    l.join(",")
}

/// Author and committer: the ElagER user (as the wiki's commits).
fn identity(a: &Actor) -> (String, String) {
    crate::projectwiki::identity(a)
}

#[allow(clippy::too_many_arguments)]
async fn run(db: &Db, fa: &FileAccess, actor: &Actor, id: i64, dir: &Path, p: &Row, l: Option<&variants::Line>, name: &str, branch: &str, head: &str, ex: &Exporter) -> Result<Regenerated> {
    let short: String = head.chars().take(7).collect();
    let work = Work::new(&ex.work)?;
    let folder_name = dir.file_name().map(|n| n.to_os_string()).unwrap_or_else(|| "projekt".into());
    let src = work.0.join("src").join(&folder_name);
    let out = work.0.join("out");
    tokio::fs::create_dir_all(&src).await?;
    tokio::fs::create_dir_all(&out).await?;
    write_top_files(dir, head, &src).await?;
    let pcb = {
        let s = src.clone();
        tokio::task::spawn_blocking(move || crate::kicadapp::pcb_file(&s)).await?
    }
    .ok_or_else(|| not_found(format!("Keine Platine (.kicad_pcb) im Stand {short} der Linie {name}")))?;
    let board = pcb.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // read only: which plot settings the board has
    let params = plot_params(&String::from_utf8_lossy(&tokio::fs::read(&pcb).await?));

    let existing: Vec<String> = crate::domain::gerberzip::git_files(dir, head).await?.into_iter().map(|f| f.0).collect();
    let preferred = clean_output_dir(&params.output_dir);
    let set = existing_set(&existing, preferred.as_deref())?;
    let out_rel = match &set {
        Some((d, _)) => d.clone(),
        None => preferred.unwrap_or_else(|| DEFAULT_DIR.into()),
    };
    let old: Vec<String> = set.map(|s| s.1).unwrap_or_default();
    let first_drill = match old.iter().find(|f| f.to_ascii_lowercase().ends_with(".drl")) {
        Some(f) => git_in(dir, &["cat-file", "blob", &format!("{head}:{f}")], None, &git_env(None)).await.ok().filter(|o| o.ok).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()),
        None => None,
    };
    let drill = drill_opts(&old, first_drill.as_deref());

    // kicad-cli: Gerber files, then drill files, into `out`
    let mut out_arg = out.clone().into_os_string();
    out_arg.push(std::path::MAIN_SEPARATOR_STR);
    let mut g: Vec<OsString> = ["pcb", "export", "gerbers", "-o"].iter().map(OsString::from).collect();
    g.push(out_arg.clone());
    if params.stored {
        g.push("--board-plot-params".into());
    } else {
        g.push("--layers".into());
        g.push(default_layers(&params.inner).into());
    }
    g.push(pcb.clone().into_os_string());
    run_cli(&ex.progs, &g).await?;
    let mut d: Vec<OsString> = ["pcb", "export", "drill", "-o"].iter().map(OsString::from).collect();
    d.push(out_arg);
    for a in ["--format", "excellon", "--excellon-zeros-format", "decimal", "--excellon-oval-format", "alternate", "--excellon-units", if drill.inch { "in" } else { "mm" }] {
        d.push(a.into());
    }
    d.push("--drill-origin".into());
    d.push(if params.aux_origin { "plot" } else { "absolute" }.into());
    if drill.separate {
        d.push("--excellon-separate-th".into());
    }
    if let Some(m) = drill.map {
        d.extend(["--generate-map", "--map-format", m].map(OsString::from));
    }
    d.push(pcb.clone().into_os_string());
    run_cli(&ex.progs, &d).await?;

    // every file kicad-cli wrote into the fresh folder (whatever its
    // extension: Protel names, job file), except ones ElagER never takes in
    let rel = |n: &str| if out_rel.is_empty() { n.to_string() } else { format!("{out_rel}/{n}") };
    let mut produced: Vec<(String, PathBuf)> = Vec::new();
    let mut rd = tokio::fs::read_dir(&out).await?;
    while let Some(e) = rd.next_entry().await? {
        let n = e.file_name().to_string_lossy().into_owned();
        if e.file_type().await?.is_file() && !crate::gitpaths::withheld_import(&rel(&n)) {
            produced.push((n, e.path()));
        }
    }
    produced.sort();
    if !produced.iter().any(|(n, _)| crate::domain::gerberzip::is_gerber(n)) {
        return Err(conflict("kicad-cli hat keine Gerber- oder Bohrdateien geschrieben"));
    }
    let written: Vec<String> = produced.iter().map(|(n, _)| rel(n)).collect();
    let removed: Vec<String> = old.iter().filter(|f| !written.contains(f)).cloned().collect();

    // the new tree: the head's tree with the files replaced (a temporary index)
    let index = work.0.join("index");
    let ienv = git_env(Some(&index));
    git_must(dir, &["read-tree", head], None, &ienv).await?;
    let mut args: Vec<String> = vec!["hash-object".into(), "-w".into(), "--no-filters".into(), "--".into()];
    args.extend(produced.iter().map(|(_, p)| p.to_string_lossy().into_owned()));
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let shas = git_must(dir, &argv, None, &ienv).await?.text();
    let shas: Vec<&str> = shas.lines().collect();
    if shas.len() != produced.len() {
        anyhow::bail!("git hash-object: {} statt {} Einträge", shas.len(), produced.len());
    }
    for (path, sha) in written.iter().zip(&shas) {
        git_must(dir, &["update-index", "--add", "--cacheinfo", &format!("100644,{sha},{path}")], None, &ienv).await?;
    }
    for path in &removed {
        git_must(dir, &["update-index", "--force-remove", "--", path], None, &ienv).await?;
    }
    let tree = git_must(dir, &["write-tree"], None, &ienv).await?.text();
    let old_tree = git_must(dir, &["rev-parse", &format!("{head}^{{tree}}")], None, &git_env(None)).await?.text();
    let mut r = Regenerated {
        line: name.to_string(),
        branch: branch.to_string(),
        source_commit: head.to_string(),
        commit: None,
        changed: false,
        board,
        dir: if out_rel.is_empty() { ".".into() } else { out_rel.clone() },
        settings: if params.stored { "board" } else { "standard" },
        written,
        removed,
        shared: false,
        message: String::new(),
    };
    if tree == old_tree {
        r.message = format!("Gerber-Dateien unverändert – kein Commit (Linie {name}, Stand {short})");
        return Ok(r);
    }

    // commit and move the branch: under the project's and the folder's guard,
    // after checking again (the project may have gone to the trash meanwhile)
    let mut on = vec![crate::domain::projecttrash::project_guard_key(id), dir.to_path_buf()];
    on.extend(folderlocks::key(fa, dir));
    let _guard = folderlocks::guard(&on).await;
    crate::domain::projects::ensure_live(db, id).await?;
    check_line(db, fa, id, dir, p, l, branch).await?;
    if crate::gitrepo::branch_commit(dir, branch).await?.as_deref() != Some(head) {
        return Err(conflict(format!("Die Linie {name} hat sich während des Exports geändert (neuer Commit) – bitte Gerber noch einmal neu erzeugen")));
    }
    let id_ = identity(actor);
    let msg = format!("Gerber neu erzeugt aus {short}");
    let new = git_must(dir, &["commit-tree", &tree, "-p", head, "-m", &msg], Some(&id_), &git_env(None)).await?.text();
    if l.is_some() {
        let o = git_in(dir, &["update-ref", "-m", "ElagER: Gerber neu erzeugt", &format!("refs/heads/{branch}"), &new, head], None, &git_env(None)).await?;
        if !o.ok {
            return Err(conflict(format!("Zweig {branch} nicht übernommen ({}) – bitte Gerber noch einmal neu erzeugen", o.reason())));
        }
    } else {
        // the main line is the folder's working tree (its branch checked out,
        // see check_line): fast-forward it, nothing in the way is overwritten
        crate::library::clear_stale_lock(dir).await;
        let o = git_in(dir, &["-c", "core.symlinks=false", "merge", "-q", "--ff-only", "--no-overwrite-ignore", &new], Some(&id_), &git_env(None)).await?;
        if !o.ok {
            return Err(conflict(format!("Projektordner auf dem Server: {} – nichts übernommen", o.reason())));
        }
    }
    if crate::gitrepo::branch_commit(dir, branch).await?.as_deref() != Some(new.as_str()) {
        return Err(conflict(format!("Zweig {branch} steht nach dem Übernehmen nicht auf dem neuen Commit {} – bitte den Projektordner prüfen", &new[..new.len().min(7)])));
    }
    tracing::info!("Projekt #{id}: Gerber der Linie {name} neu erzeugt ({} Dateien, {} entfernt), Commit {} von {}", r.written.len(), r.removed.len(), &new[..new.len().min(12)], actor.user);
    r.message = format!("Gerber neu erzeugt und eingecheckt: {} Dateien in {}{} (Linie {name}, Commit {})", r.written.len(), r.dir, if r.removed.is_empty() { String::new() } else { format!(", {} veraltete entfernt", r.removed.len()) }, &new[..new.len().min(7)]);
    r.commit = Some(new);
    r.changed = true;
    Ok(r)
}

#[cfg(test)]
#[path = "gerberregen_tests.rs"]
mod tests;
