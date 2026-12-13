// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! "In KiCad öffnen" with a git checkout of the project (servers with project
//! repositories, links with `project=<id>`), run by the daemon:
//!
//! 1. take the project's lock (`POST /api/folder-lock?project=<id>` with this
//!    workstation and a client id); held by someone else: refused, naming the
//!    holder;
//! 2. clone (or fetch into a copy left over) into the persistent cache
//!    `~/.cache/elager-cli/projects/<server>/<id>` (never /tmp: a copy that could
//!    not be pushed must survive a reboot);
//! 3. start KiCad with the project file and `ELAGER_LIB` = the library clone;
//! 4. refresh the lock while KiCad runs (`PUT`, every `[Projekte] Erneuern` s);
//! 5. when KiCad has ended: commit what changed (author = ElageR user,
//!    `<user>@<workstation>`), push, release the lock (`DELETE`), delete the copy.
//!
//! When the push or the release fails, copy and lock stay, the user is told,
//! and the daemon tries again every `[Projekte] Wiederholen` s and at its next
//! start; `elager-cli projects status|push|discard` handle leftovers by hand.
//! The copy's state is kept in `.git/elager-cli.json`.
//!
//! **When has KiCad ended?** The started program may end at once (a launcher,
//! a wrapper script, a KiCad that hands the file to a running instance). So
//! after the started process ended, KiCad counts as running while (a) a
//! process of this user still has the checkout in its command line or open
//! files (KiCad started with the project file keeps it in its command line,
//! also in its forks), or (b) a KiCad lock file `~*.lck` exists in the checkout
//! *and* a KiCad process (`kicad`, `eeschema`, `pcbnew`) of this user runs (a
//! KiCad that took the project over). A lock file without any KiCad process is
//! one left by a crash and does not hold anything back. After a quick exit of
//! the started program (shorter than `[Projekte] Nachlauf` s) the daemon looks
//! that long for one of these signs before it concludes that KiCad has ended.

use crate::gitc::{self, Creds, Failure};
use crate::linkhelper::KicadLink;
use crate::paths::{Paths, Settings};
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// State of a project checkout, `.git/elager-cli.json`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Checkout {
    pub server: String,
    pub project: i64,
    pub name: String,
    /// project file, relative to the checkout
    pub file: String,
    pub branch: String,
    pub user: String,
    pub workstation: String,
    pub client_id: String,
    /// opened at (local time)
    pub opened: String,
    /// offen (KiCad runs), beendet (to be pushed), fehler (push or release failed)
    pub state: String,
    pub error: Option<String>,
}

fn meta_path(dir: &Path) -> PathBuf {
    dir.join(".git").join("elager-cli.json")
}

pub fn load_meta(dir: &Path) -> Option<Checkout> {
    serde_json::from_slice(&std::fs::read(meta_path(dir)).ok()?).ok()
}

fn save_meta(dir: &Path, m: &Checkout) -> Result<()> {
    std::fs::write(meta_path(dir), serde_json::to_vec_pretty(m)?)?;
    Ok(())
}

/// Folder name of a server address: `https://e.lan:8443` → `e.lan_8443`.
pub fn server_key(server: &str) -> String {
    let rest = server.split_once("://").map(|(_, r)| r).unwrap_or(server).trim_end_matches('/');
    rest.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c } else { '_' }).collect()
}

/// The checkout of project `id` from `server`.
pub fn checkout_dir(paths: &Paths, server: &str, id: i64) -> PathBuf {
    paths.projects_dir().join(server_key(server)).join(id.to_string())
}

/// Checkouts this daemon currently watches (KiCad open or being pushed).
fn active() -> &'static Mutex<HashSet<PathBuf>> {
    static A: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    A.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn active_list() -> Vec<String> {
    active().lock().unwrap().iter().map(|p| p.display().to_string()).collect()
}

/// Wakes the retry loop (session became valid).
pub fn retry_now() -> &'static tokio::sync::Notify {
    static N: OnceLock<tokio::sync::Notify> = OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

/// Why opening did not happen.
#[derive(Debug)]
pub enum OpenError {
    /// someone else holds the lock (message names holder, workstation, since)
    Locked(String),
    /// the server has no repository for the project: open over WebDAV instead
    NoGit(String),
    Other(anyhow::Error),
}

impl From<anyhow::Error> for OpenError {
    fn from(e: anyhow::Error) -> Self {
        OpenError::Other(e)
    }
}

/// `2026-12-13 21:05:00` → `13.12.2026 21:05`
fn since_shown(s: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").map(|t| t.format("%d.%m.%Y %H:%M").to_string()).unwrap_or_else(|_| s.to_string())
}

/// The German refusal for a lock held by someone else.
pub fn locked_message(name: &str, lock: &serde_json::Value) -> String {
    let user = lock["user"].as_str().unwrap_or("jemand anderem");
    let ws = lock["workstation"].as_str().map(|w| format!(" am Arbeitsplatz {w}")).unwrap_or_default();
    let since = lock["since"].as_str().map(|s| format!(" seit {}", since_shown(s))).unwrap_or_default();
    format!("Projekt „{name}“ ist gesperrt von {user}{ws}{since} – nicht geöffnet. Bitte {user} um Freigabe (oder einen Administrator).")
}

/// The project file in the checkout: the link's path below the project folder
/// (named `folder` on the server), else the longest tail of the path that exists.
pub fn locate_file(dir: &Path, segments: &[String], folder: Option<&str>) -> Option<PathBuf> {
    let n = segments.len();
    let tail = |k: usize| -> PathBuf { dir.join(segments[k..].iter().collect::<PathBuf>()) };
    if let Some(f) = folder {
        for k in 1..n.saturating_sub(1) {
            if segments[k] == f && tail(k + 1).is_file() {
                return Some(tail(k + 1));
            }
        }
    }
    (1..n).map(tail).find(|p| p.is_file())
}

fn api_error(code: u16, v: &serde_json::Value) -> anyhow::Error {
    let msg = v["error"].as_str().map(String::from).unwrap_or_else(|| format!("Server antwortet mit Status {code}"));
    match code {
        401 => crate::CliError::NotLoggedIn(format!("{msg} – bitte anmelden: elager-cli login")).into(),
        403 => crate::CliError::Forbidden(msg).into(),
        _ => anyhow!(msg),
    }
}

async fn lock_call(creds: &Creds, method: &str, id: i64, client_id: Option<&str>) -> Result<(u16, serde_json::Value)> {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let mut q = format!("/api/folder-lock?project={id}&workstation={}", enc(&gitc::header_safe(&creds.workstation)));
    if let Some(c) = client_id {
        q.push_str(&format!("&client_id={}", enc(c)));
    }
    creds.api().raw(method, &q, None, crate::client::TIMEOUT).await
}

/// Opens project `link.project` in KiCad from a git checkout (see the module
/// documentation). Returns the message for the user once KiCad runs; the rest
/// (refreshing, push, release) goes on in a task of the daemon.
pub async fn open(paths: &Paths, creds: &Creds, link: &KicadLink, notify: crate::daemon::Notifier) -> std::result::Result<String, OpenError> {
    let id = link.project.ok_or_else(|| anyhow!("Der Link nennt kein Projekt"))?;
    // the session's secret goes to the session's server only: the link must point there
    let own = crate::paths::allow_entry_of(&creds.server);
    if own.as_deref() != Some(link.authority().as_str()) {
        return Err(anyhow!("Der Link gehört zum Server {}, angemeldet ist {} auf {} – dort anmelden: elager-cli login --server https://{}", link.authority(), creds.user, creds.server, link.authority()).into());
    }
    let api = creds.api();
    let (code, v) = api.raw("GET", &format!("/api/projects/{id}"), None, crate::client::TIMEOUT).await?;
    if code != 200 {
        return Err(api_error(code, &v).into());
    }
    let name = v["projekt"]["bezeichnung"].as_str().filter(|n| !n.trim().is_empty()).map(String::from).unwrap_or_else(|| format!("#{id}"));
    if v["git_url"].is_null() {
        return Err(OpenError::NoGit(format!("Projekt „{name}“ hat auf dem Server kein Git-Repository (Projektordner nicht direkt unter ProjektRoot)")));
    }
    let folder = v["projekt"]["handbuch"].as_str().and_then(|h| h.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()).map(String::from);
    let dir = checkout_dir(paths, &creds.server, id);
    if !active().lock().unwrap().insert(dir.clone()) {
        return Err(anyhow!("Projekt „{name}“ ist an diesem Arbeitsplatz schon in KiCad geöffnet").into());
    }
    let r = open_inner(paths, creds, link, id, &name, folder.as_deref(), &dir, notify).await;
    if r.is_err() {
        active().lock().unwrap().remove(&dir);
    }
    r
}

#[allow(clippy::too_many_arguments)]
async fn open_inner(paths: &Paths, creds: &Creds, link: &KicadLink, id: i64, name: &str, folder: Option<&str>, dir: &Path, notify: crate::daemon::Notifier) -> std::result::Result<String, OpenError> {
    let old = load_meta(dir).filter(|m| m.server == creds.server && m.project == id);
    let client_id = old.as_ref().map(|m| m.client_id.clone()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let (code, v) = lock_call(creds, "POST", id, Some(&client_id)).await?;
    match code {
        200 => {}
        423 => return Err(OpenError::Locked(locked_message(name, &v["lock"]))),
        _ => return Err(api_error(code, &v).into()),
    }
    let new_lock = v["new"] == true;
    if let Some(e) = v["repo_error"].as_str() {
        eprintln!("Projekt #{id}: Repository auf dem Server: {e}");
    }
    let (d, c, o) = (dir.to_path_buf(), creds.clone(), old.clone());
    let prepared = tokio::task::spawn_blocking(move || prepare(&d, &c, id, o.as_ref())).await.map_err(|e| anyhow!("{e}"))?;
    let branch = match prepared {
        Ok(b) => b,
        Err(e) => {
            // nothing of ours is in the way: a lock taken just now goes again
            if new_lock && old.is_none() {
                let _ = lock_call(creds, "DELETE", id, None).await;
            }
            return Err(e.into());
        }
    };
    let Some(file) = locate_file(dir, &link.segments, folder) else {
        if old.is_none() {
            let _ = finish(paths, dir, creds, true).await;
        }
        return Err(anyhow!("{} ist im Repository von Projekt „{name}“ nicht zu finden", link.file_name()).into());
    };
    let rel = file.strip_prefix(dir).unwrap_or(&file).to_string_lossy().into_owned();
    let meta = Checkout {
        server: creds.server.clone(),
        project: id,
        name: name.to_string(),
        file: rel.clone(),
        branch,
        user: creds.user.clone(),
        workstation: creds.workstation.clone(),
        client_id,
        opened: crate::libsync::now_local(),
        state: "offen".into(),
        error: None,
    };
    save_meta(dir, &meta)?;
    let settings = Settings::load(paths);
    let lib = settings.library(paths);
    let started = Instant::now();
    let spawned = crate::kicadprog::spawn(crate::kicadprog::Tool::Kicad, std::slice::from_ref(&file), &[("ELAGER_LIB", lib.as_os_str())]);
    let (how, child) = match spawned {
        Ok(x) => x,
        Err(e) => {
            // nothing edited: release and clean up (a leftover with changes stays)
            let _ = finish(paths, dir, creds, true).await;
            return Err(anyhow!("KiCad nicht startbar: {e} (Pfad mit ELAGER_KICAD setzen)").into());
        }
    };
    eprintln!("Projekt #{id} „{name}“: KiCad gestartet ({how}) mit {}", file.display());
    let (p, d) = (paths.clone(), dir.to_path_buf());
    tokio::spawn(async move {
        watch(&p, &d, Some(child), started, notify).await;
    });
    Ok(format!("KiCad geöffnet: {rel} (Projekt „{name}“, gesperrt für Arbeitsplatz {})", creds.workstation))
}

/// Clone into `dir`, or bring a leftover copy up to date; returns the branch.
fn prepare(dir: &Path, creds: &Creds, id: i64, old: Option<&Checkout>) -> Result<String> {
    let url = format!("{}/git/projects/{id}.git", creds.server.trim_end_matches('/'));
    if old.is_some() && dir.join(".git").is_dir() {
        let _lock = gitc::lock_repo(dir, true)?;
        let f = gitc::run(dir, Some(creds), &["fetch", "-q", "origin"], gitc::NETWORK)?;
        if !f.ok {
            bail!("Holen von Projekt #{id}: {}", f.reason());
        }
        let branch = gitc::branch(dir).ok_or_else(|| anyhow!("Die Kopie {} hat keinen Zweig ausgecheckt", dir.display()))?;
        let up = format!("origin/{branch}");
        if let Some((ahead, behind)) = gitc::ahead_behind(dir, &up) {
            if behind > 0 && ahead == 0 {
                gitc::must(dir, None, &["merge", "-q", "--ff-only", &up], gitc::LOCAL)?;
            } else if behind > 0 {
                bail!("Die liegengebliebene Kopie von Projekt #{id} weicht vom Server ab – erst klären: elager-cli projects push {id} oder elager-cli projects discard {id}");
            }
        }
        return Ok(branch);
    }
    if dir.exists() {
        // a copy without state is a clone that never finished: ours, nothing in it
        std::fs::remove_dir_all(dir)?;
    }
    let parent = dir.parent().ok_or_else(|| anyhow!("Ungültiger Ordner"))?;
    crate::paths::private_dir(parent)?;
    let target = dir.to_string_lossy().into_owned();
    let o = gitc::run(parent, Some(creds), &["clone", "-q", &url, &target], gitc::NETWORK)?;
    if !o.ok {
        let _ = std::fs::remove_dir_all(dir);
        bail!("Klonen von Projekt #{id}: {}", o.reason());
    }
    gitc::branch(dir).ok_or_else(|| anyhow!("Das Repository von Projekt #{id} hat keinen Zweig"))
}

/// The current credentials for a checkout of `server` (the daemon's session).
fn creds_for(server: &str) -> Option<Creds> {
    crate::daemon::creds().filter(|c| c.server == server)
}

/// Waits until KiCad has ended (refreshing the lock), then [`finish_reported`].
async fn watch(paths: &Paths, dir: &Path, mut child: Option<std::process::Child>, started: Instant, notify: crate::daemon::Notifier) {
    let Some(meta) = load_meta(dir) else {
        active().lock().unwrap().remove(dir);
        return;
    };
    let mut refreshed = Instant::now();
    let mut refresh = |force: bool| {
        let interval = Settings::load(paths).project_refresh();
        let due = force || refreshed.elapsed() >= interval;
        if due {
            refreshed = Instant::now();
        }
        due
    };
    // the started program
    while let Some(c) = child.as_mut() {
        if !matches!(c.try_wait(), Ok(None)) {
            break;
        }
        if refresh(false) {
            refresh_lock(&meta).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let grace = Settings::load(paths).project_grace();
    // a quick exit: give a KiCad that takes over the time to show up
    while started.elapsed() < grace {
        let d = dir.to_path_buf();
        if tokio::task::spawn_blocking(move || still_running(&d)).await.unwrap_or(false) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    loop {
        let d = dir.to_path_buf();
        if !tokio::task::spawn_blocking(move || still_running(&d)).await.unwrap_or(false) {
            break;
        }
        if refresh(false) {
            refresh_lock(&meta).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let mut m = meta.clone();
    m.state = "beendet".into();
    let _ = save_meta(dir, &m);
    eprintln!("Projekt #{} „{}“: KiCad beendet", m.project, m.name);
    finish_reported(paths, dir, notify).await;
    active().lock().unwrap().remove(dir);
}

async fn refresh_lock(meta: &Checkout) {
    let Some(creds) = creds_for(&meta.server) else { return };
    match lock_call(&creds, "PUT", meta.project, Some(&meta.client_id)).await {
        Ok((200, _)) => {}
        Ok((code, v)) => eprintln!("Projekt #{}: Sperre nicht erneuert: {}", meta.project, v["error"].as_str().map(String::from).unwrap_or_else(|| format!("Status {code}"))),
        Err(e) => eprintln!("Projekt #{}: Sperre nicht erneuert: {e:#}", meta.project),
    }
}

/// [`finish`] with the outcome told to the user; a failure stays in the copy's state.
async fn finish_reported(paths: &Paths, dir: &Path, notify: crate::daemon::Notifier) {
    let Some(mut m) = load_meta(dir) else { return };
    let r = match creds_for(&m.server) {
        Some(c) => finish(paths, dir, &c, false).await,
        None => Err(anyhow!("Nicht angemeldet an {} – nach elager-cli login wird es erneut versucht", m.server)),
    };
    match r {
        Ok(msg) => {
            eprintln!("{msg}");
            notify("ElageR: Projekt übertragen", &msg);
        }
        Err(e) => {
            let e = format!("{e:#}");
            if e.contains("läuft gerade") {
                return;
            }
            let again = m.error.as_deref() == Some(e.as_str());
            m.state = "fehler".into();
            m.error = Some(e.clone());
            let _ = save_meta(dir, &m);
            eprintln!("Projekt #{} „{}“ nicht übertragen: {e}", m.project, m.name);
            if !again {
                notify(
                    &format!("ElageR: Projekt „{}“ nicht hochgeladen", m.name),
                    &format!("{e}\nDie Kopie und die Sperre bleiben; neuer Versuch automatisch oder mit: elager-cli projects push {}", m.project),
                );
            }
        }
    }
}

/// Commit, push, release, delete the copy. `wait`: wait for another finish of
/// the same copy (commands), else Err "läuft gerade" (daemon).
pub async fn finish(paths: &Paths, dir: &Path, creds: &Creds, wait: bool) -> Result<String> {
    let m = load_meta(dir).ok_or_else(|| anyhow!("{} ist keine Projektkopie von elager-cli", dir.display()))?;
    if m.server != creds.server {
        bail!("Die Kopie gehört zum Server {}, angemeldet ist {} – dort anmelden: elager-cli login --server {}", m.server, creds.server, m.server);
    }
    let d = dir.to_path_buf();
    let lock = tokio::task::spawn_blocking(move || gitc::lock_repo(&d, wait)).await??;
    let Some(lock) = lock else { bail!("Für Projekt #{} läuft gerade schon ein Hochladen", m.project) };
    let (d, c, mm) = (dir.to_path_buf(), creds.clone(), m.clone());
    let pushed = tokio::task::spawn_blocking(move || commit_and_push(&d, &c, &mm)).await??;
    let (code, v) = lock_call(creds, "DELETE", m.project, None).await?;
    if code != 200 {
        bail!("Hochgeladen, aber die Sperre wurde nicht freigegeben: {}", api_error(code, &v));
    }
    drop(lock);
    remove_checkout(paths, dir)?;
    Ok(match pushed {
        Some(msg) => format!("Projekt „{}“ hochgeladen ({msg}) und freigegeben", m.name),
        None => format!("Projekt „{}“ ohne Änderungen geschlossen und freigegeben", m.name),
    })
}

/// Commits the changes of the copy and pushes what the server does not have
/// yet; Some(summary) when something went up.
fn commit_and_push(dir: &Path, creds: &Creds, m: &Checkout) -> Result<Option<String>> {
    let staged = gitc::stage(dir)?;
    if !staged.is_empty() {
        let msg = format!("Projekt {}: {} ({}@{})", m.name, gitc::files_summary(&staged), creds.user, gitc::header_safe(&creds.workstation));
        gitc::commit(dir, creds, &msg)?;
    }
    let up = format!("origin/{}", m.branch);
    let ahead = gitc::ahead_behind(dir, &up).map(|(a, _)| a).unwrap_or(1);
    if ahead == 0 {
        return Ok(None);
    }
    let refspec = format!("HEAD:refs/heads/{}", m.branch);
    let p = gitc::run(dir, Some(creds), &["push", "-q", "origin", &refspec], gitc::NETWORK)?;
    if !p.ok {
        let why = match gitc::classify(&p.stderr) {
            Failure::Network => "Server nicht erreichbar",
            Failure::Behind => "der Server hat inzwischen einen neueren Stand",
            Failure::Refused => "vom Server abgelehnt",
        };
        bail!("Hochladen gescheitert ({why}): {}", p.reason());
    }
    let summary = gitc::files_summary(&staged);
    Ok(Some(if staged.is_empty() { format!("{ahead} Commit(s)") } else { summary }))
}

/// Deletes a checkout below the projects folder (and nothing else).
fn remove_checkout(paths: &Paths, dir: &Path) -> Result<()> {
    let root = paths.projects_dir();
    if !dir.starts_with(&root) || dir == root {
        bail!("{} liegt nicht im Ordner der Projektkopien", dir.display());
    }
    std::fs::remove_dir_all(dir)?;
    if let Some(p) = dir.parent() {
        let _ = std::fs::remove_dir(p);
    }
    Ok(())
}

/// Discards a copy: releases the lock (best effort when the server answers
/// otherwise) and deletes the copy with all unpushed changes.
pub async fn discard(paths: &Paths, dir: &Path, creds: &Creds) -> Result<String> {
    let m = load_meta(dir).ok_or_else(|| anyhow!("{} ist keine Projektkopie von elager-cli", dir.display()))?;
    if m.server != creds.server {
        bail!("Die Kopie gehört zum Server {}, angemeldet ist {}", m.server, creds.server);
    }
    let (code, v) = lock_call(creds, "DELETE", m.project, None).await?;
    if code != 200 {
        bail!("Sperre nicht freigegeben, Kopie bleibt: {}", api_error(code, &v));
    }
    remove_checkout(paths, dir)?;
    Ok(format!("Kopie von Projekt „{}“ gelöscht, Sperre freigegeben", m.name))
}

/// All copies below the projects folder: (folder, state).
pub fn leftovers(paths: &Paths) -> Vec<(PathBuf, Option<Checkout>)> {
    let mut out = Vec::new();
    for s in std::fs::read_dir(paths.projects_dir()).into_iter().flatten().flatten() {
        for p in std::fs::read_dir(s.path()).into_iter().flatten().flatten() {
            if p.path().is_dir() {
                out.push((p.path(), load_meta(&p.path())));
            }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The daemon's retry loop: copies of the logged-in server that are not watched
/// get pushed and released; one whose KiCad still runs (daemon restarted) is
/// watched again. Never returns.
pub async fn retry_loop(paths: Paths, notify: crate::daemon::Notifier) {
    // first round shortly after the start
    let mut wait = Duration::from_secs(3);
    loop {
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = retry_now().notified() => {}
        }
        wait = Settings::load(&paths).project_retry();
        let Some(creds) = crate::daemon::creds() else { continue };
        let base = paths.projects_dir().join(server_key(&creds.server));
        for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
            let dir = e.path();
            let Some(m) = load_meta(&dir) else { continue };
            if m.server != creds.server || !active().lock().unwrap().insert(dir.clone()) {
                continue;
            }
            let d = dir.clone();
            let running = m.state == "offen" && tokio::task::spawn_blocking(move || still_running(&d)).await.unwrap_or(false);
            if running {
                eprintln!("Projekt #{} „{}“: KiCad läuft noch – wird weiter beobachtet", m.project, m.name);
                let p = paths.clone();
                tokio::spawn(async move {
                    // started long ago: no grace period
                    watch(&p, &dir, None, Instant::now() - Duration::from_secs(86400), notify).await;
                });
                continue;
            }
            finish_reported(&paths, &dir, notify).await;
            active().lock().unwrap().remove(&dir);
        }
    }
}

// ------------------------------------------------------------------ is KiCad still running?

/// Whether KiCad still works on the checkout `dir` (see the module documentation).
pub fn still_running(dir: &Path) -> bool {
    !processes_using(dir).is_empty() || (has_lock_files(dir) && kicad_running())
}

/// KiCad lock files (`~*.lck`) in the checkout (git's folder left out).
pub fn has_lock_files(dir: &Path) -> bool {
    let mut stack = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                if depth < 6 && name != ".git" {
                    stack.push((e.path(), depth + 1));
                }
            } else if crate::gitpaths::is_lock_file(&name) {
                return true;
            }
        }
    }
    false
}

/// Processes of this user (not this one) with `dir` in their command line or
/// among their open files.
#[cfg(target_os = "linux")]
pub fn processes_using(dir: &Path) -> Vec<u32> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::ffi::OsStrExt;
    let me = std::process::id();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let prefix = dir.as_os_str().as_bytes().to_vec();
    let inside = |b: &[u8]| b == prefix.as_slice() || (b.starts_with(&prefix) && b.get(prefix.len()) == Some(&b'/'));
    let mut out = Vec::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if pid == me || std::fs::metadata(e.path()).map(|m| m.uid()).ok() != Some(uid) {
            continue;
        }
        let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
        if cmd.split(|b| *b == 0).any(inside) {
            out.push(pid);
            continue;
        }
        let fds = std::fs::read_dir(e.path().join("fd")).into_iter().flatten().flatten();
        if fds.take(4096).any(|f| std::fs::read_link(f.path()).is_ok_and(|t| inside(t.as_os_str().as_bytes()))) {
            out.push(pid);
        }
    }
    out
}

#[cfg(not(target_os = "linux"))]
pub fn processes_using(_dir: &Path) -> Vec<u32> {
    Vec::new()
}

/// A KiCad program of this user runs.
#[cfg(target_os = "linux")]
pub fn kicad_running() -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    std::fs::read_dir("/proc").into_iter().flatten().flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::metadata(e.path()).map(|m| m.uid()).ok() == Some(uid)
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| matches!(c.trim(), "kicad" | "eeschema" | "pcbnew"))
    })
}

#[cfg(not(target_os = "linux"))]
pub fn kicad_running() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_files() {
        assert_eq!(server_key("https://E.lan:8443/"), "E.lan_8443");
        assert_eq!(server_key("https://[::1]:8443"), "___1__8443");
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join("Netzteil.kicad_pro"), "{}").unwrap();
        std::fs::write(d.path().join("sub/Teil.kicad_sch"), "x").unwrap();
        let segs = |s: &str| s.split('/').map(String::from).collect::<Vec<_>>();
        assert_eq!(locate_file(d.path(), &segs("dav/docs/projects/Netzteil/Netzteil.kicad_pro"), Some("Netzteil")), Some(d.path().join("Netzteil.kicad_pro")));
        assert_eq!(locate_file(d.path(), &segs("dav/projects/Netzteil/sub/Teil.kicad_sch"), None), Some(d.path().join("sub/Teil.kicad_sch")));
        assert_eq!(locate_file(d.path(), &segs("dav/projects/Netzteil/Fehlt.kicad_pro"), Some("Netzteil")), None);
        let m = locked_message("Netzteil", &serde_json::json!({"user": "Ben", "workstation": "PC-7", "since": "2026-12-13 20:15:00"}));
        assert!(m.contains("gesperrt von Ben am Arbeitsplatz PC-7 seit 13.12.2026 20:15"), "{m}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_with_the_checkout_in_its_command_line() {
        let d = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(d.path()).unwrap();
        assert!(processes_using(&dir).is_empty());
        let file = dir.join("x.kicad_pro");
        std::fs::write(&file, "{}").unwrap();
        let mut ch = std::process::Command::new("sh").arg("-c").arg("sleep 30; : \"$0\"").arg(&file).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(processes_using(&dir).contains(&ch.id()));
        assert!(still_running(&dir));
        ch.kill().unwrap();
        ch.wait().unwrap();
        assert!(!processes_using(&dir).contains(&ch.id()));
        // a lock file without a KiCad process is left over from a crash
        std::fs::write(dir.join("~x.kicad_pro.lck"), "{}").unwrap();
        assert!(has_lock_files(&dir));
    }
}
