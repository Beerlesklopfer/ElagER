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
//! (This stays a poll of `/proc` every second: what decides is whether a
//! process still uses the copy, which file-system notifications cannot see; a
//! lock file alone is no proof, see above.)
//!
//! **Read-only** (`readonly=1` in the link, `elager-cli open-url --read-only`,
//! or confirmed at the prompt when the lock is someone else's): no lock is
//! taken or touched; the project is cloned into its own folder
//! `~/.cache/elager-cli/projects/<server>/<id>.ro`, its files are made
//! read-only (`chmod a-w`, best effort; folders stay writable for KiCad's lock
//! and backup files), KiCad starts, and when it has ended the copy is simply
//! deleted – never committed, never pushed. `projects push` refuses such a copy.
//!
//! **Variants** (`variant=<Name>` in the link, a branch `variante/<Name>` of
//! the project's repository): each line has its own lock (`variant=` at
//! `/api/folder-lock`), its own address `/git/projects/<id>@<Name>.git`
//! (cloned with `-b variante/<Name>`) and its own working copy
//! `…/projects/<server>/<id>@<Name>` (read-only `<id>@<Name>.ro`), next to
//! `<id>` of the main line – so two lines of one project can be open at the
//! same time, on one workstation or on several. Links without `variant=` (or
//! `variant=main`) open the main line as before.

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
    /// a read-only copy (`<id>.ro`): never committed or pushed, deleted after KiCad
    #[serde(default)]
    pub readonly: bool,
    /// the variant line (None: the main line; copies of older versions have none)
    #[serde(default)]
    pub variant: Option<String>,
}

impl Checkout {
    /// `#24` or `#24@RPI`, as `projects push|discard` take it.
    pub fn key(&self) -> String {
        match &self.variant {
            Some(v) => format!("{}@{v}", self.project),
            None => self.project.to_string(),
        }
    }
}

fn meta_path(dir: &Path) -> PathBuf {
    dir.join(".git").join("elager-cli.json")
}

pub fn load_meta(dir: &Path) -> Option<Checkout> {
    serde_json::from_slice(&std::fs::read(meta_path(dir)).ok()?).ok()
}

/// Writes the state atomically (temporary file, fsync, rename): a crash never
/// leaves a truncated state behind.
fn save_meta(dir: &Path, m: &Checkout) -> Result<()> {
    use std::io::Write;
    let tmp = dir.join(".git").join("elager-cli.json.tmp");
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(&serde_json::to_vec_pretty(m)?)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, meta_path(dir))?;
    Ok(())
}

/// Moves a copy aside instead of deleting it: `<id>.rescued-<time>` next to it.
pub fn rescue(dir: &Path) -> Result<PathBuf> {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut target = dir.with_file_name(format!("{name}.rescued-{ts}"));
    let mut n = 1;
    while target.exists() {
        n += 1;
        target = dir.with_file_name(format!("{name}.rescued-{ts}-{n}"));
    }
    std::fs::rename(dir, &target)?;
    Ok(target)
}

/// A folder name of a rescued copy.
pub fn is_rescued(dir: &Path) -> bool {
    dir.file_name().is_some_and(|n| n.to_string_lossy().contains(".rescued-"))
}

/// The project ID in the folder name of a rescued copy (`<id>.rescued-<time>`,
/// also `<id>@<Variante>.rescued-<time>`).
pub fn rescued_id(dir: &Path) -> Option<i64> {
    rescued_line(dir).map(|(id, _)| id)
}

/// Project ID and variant (None: main line) of a rescued copy
/// (`<id>.rescued-…`, `<id>@<Variante>.rescued-…`).
pub fn rescued_line(dir: &Path) -> Option<(i64, Option<String>)> {
    let n = dir.file_name()?.to_str()?;
    let (copy, _) = n.split_once(".rescued-")?;
    copy_name(copy)
}

/// Project ID and variant of a copy's folder name: `<id>` or `<id>@<Variante>`.
pub fn copy_name(name: &str) -> Option<(i64, Option<String>)> {
    let (id, variant) = match name.split_once('@') {
        Some((id, v)) => (id, Some(crate::linkhelper::parse_variant(v).ok().flatten().filter(|c| c == v)?)),
        None => (name, None),
    };
    if id.is_empty() || id.len() > 18 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((id.parse().ok()?, variant))
}

/// Folder name of a copy: `<id>` for the main line, `<id>@<Variante>` for a variant.
pub fn copy_dir_name(id: i64, variant: Option<&str>) -> String {
    match variant {
        Some(v) => format!("{id}@{v}"),
        None => id.to_string(),
    }
}

/// Address of the repository of a line: `/git/projects/<id>.git` or `…/<id>@<Variante>.git`.
pub fn repo_url(server: &str, id: i64, variant: Option<&str>) -> String {
    format!("{}/git/projects/{}.git", server.trim_end_matches('/'), copy_dir_name(id, variant))
}

/// `git clone` arguments for a line: a variant's branch by name (its server
/// address shows no other branch to take as HEAD).
fn clone_args<'a>(url: &'a str, target: &'a str, branch: &'a Option<String>) -> Vec<&'a str> {
    let mut a = vec!["clone", "-q"];
    if let Some(b) = branch {
        a.extend(["-b", b.as_str()]);
    }
    a.extend([url, target]);
    a
}

/// The rescued copies of project `id` from `server` (`<id>.rescued-…`), oldest first.
pub fn rescued_dirs(paths: &Paths, server: &str, id: i64, variant: Option<&str>) -> Vec<PathBuf> {
    // only the copies of this line: `discard 7` never touches `7@RPI.rescued-…`
    let same = |v: &Option<String>| match (v.as_deref(), variant) {
        (None, None) => true,
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => false,
    };
    let base = paths.projects_dir().join(server_key(server));
    let mut v: Vec<PathBuf> = std::fs::read_dir(&base)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && rescued_line(p).is_some_and(|(i, v)| i == id && same(&v)))
        .collect();
    v.sort();
    v
}

/// What a rescued copy still holds that the server does not have.
#[derive(Debug, Default)]
pub struct Unsaved {
    /// commits no remote branch has ("<hash> <subject>")
    pub commits: Vec<String>,
    /// changed or new files that are not ignored, and stashes ([`would_lose`])
    pub files: Vec<String>,
}

/// [`Unsaved`] of a rescued copy; a folder git cannot read (no `.git`) holds
/// files only, listed as such.
pub fn unsaved(dir: &Path) -> Unsaved {
    if !dir.join(".git").exists() {
        let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        return Unsaved { commits: Vec::new(), files };
    }
    Unsaved {
        commits: unpushed_commits(dir).unwrap_or_else(|e| vec![format!("(Commits nicht lesbar: {e:#})")]),
        files: would_lose(dir).unwrap_or_else(|e| vec![format!("(Dateien nicht lesbar: {e:#})")]),
    }
}

/// Deletes a rescued copy (`projects discard`). It holds no lock (the lock went
/// with the copy it was rescued from), so the server is not asked. Refused
/// outside the projects folder, for any other folder name, while a program
/// still uses it, and – unless `force` – when it has commits the server lacks.
pub fn remove_rescued(paths: &Paths, dir: &Path, force: bool) -> Result<()> {
    let root = paths.projects_dir();
    if !dir.starts_with(&root) || dir == root || !is_rescued(dir) {
        bail!("{} ist keine beiseitegelegte Projektkopie", dir.display());
    }
    if still_running(dir, false) {
        bail!("{} ist noch in KiCad offen – erst KiCad schließen", dir.display());
    }
    let u = unsaved(dir);
    if !u.commits.is_empty() && !force {
        bail!("{} enthält {} nicht hochgeladene(n) Commit(s) – nur mit --force löschen", dir.display(), u.commits.len());
    }
    remove_tree(dir)?;
    Ok(())
}

/// Folder name of a server address: `https://e.lan:8443` → `e.lan_8443`.
pub fn server_key(server: &str) -> String {
    let rest = server.split_once("://").map(|(_, r)| r).unwrap_or(server).trim_end_matches('/');
    rest.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c } else { '_' }).collect()
}

/// The checkout of line `variant` (None: main line) of project `id` from `server`.
pub fn checkout_dir(paths: &Paths, server: &str, id: i64, variant: Option<&str>) -> PathBuf {
    paths.projects_dir().join(server_key(server)).join(copy_dir_name(id, variant))
}

/// The read-only copy of a line of project `id` from `server` (`<id>.ro`, `<id>@<Variante>.ro`).
pub fn readonly_dir(paths: &Paths, server: &str, id: i64, variant: Option<&str>) -> PathBuf {
    paths.projects_dir().join(server_key(server)).join(format!("{}.ro", copy_dir_name(id, variant)))
}

/// A folder name of a read-only copy (`<id>.ro`, `<id>@<Variante>.ro`).
pub fn is_readonly_name(dir: &Path) -> bool {
    dir.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".ro")).is_some_and(|c| copy_name(c).is_some())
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

/// The holder of a lock: `ben am Arbeitsplatz PC-7 seit 13.12.2026 20:15`.
pub fn holder_text(lock: &serde_json::Value) -> String {
    let user = lock["user"].as_str().unwrap_or("jemand anderem");
    let ws = lock["workstation"].as_str().map(|w| format!(" am Arbeitsplatz {w}")).unwrap_or_default();
    let since = lock["since"].as_str().map(|s| format!(" seit {}", since_shown(s))).unwrap_or_default();
    format!("{user}{ws}{since}")
}

/// The German refusal for a lock held by someone else.
pub fn locked_message(name: &str, lock: &serde_json::Value) -> String {
    let user = lock["user"].as_str().unwrap_or("jemand anderem");
    format!("Projekt „{name}“ ist gesperrt von {} – nicht geöffnet. Bitte {user} um Freigabe (oder einen Administrator) – oder nur lesend öffnen.", holder_text(lock))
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

async fn lock_call(creds: &Creds, method: &str, id: i64, variant: Option<&str>, client_id: Option<&str>) -> Result<(u16, serde_json::Value)> {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let mut q = format!("/api/folder-lock?project={id}&workstation={}", enc(&gitc::header_safe(&creds.workstation)));
    if let Some(v) = variant {
        q.push_str(&format!("&variant={}", enc(v)));
    }
    if let Some(c) = client_id {
        q.push_str(&format!("&client_id={}", enc(c)));
    }
    creds.api().raw(method, &q, None, crate::client::TIMEOUT).await
}

/// Opens project `link.project` in KiCad from a git checkout (see the module
/// documentation). Returns the message for the user once KiCad runs; the rest
/// (refreshing, push, release) goes on in a task of the daemon. `readonly`:
/// a read-only copy without lock (also when the link says `readonly=1`).
pub async fn open(paths: &Paths, creds: &Creds, link: &KicadLink, readonly: bool, notify: crate::daemon::Notifier) -> std::result::Result<String, OpenError> {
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
    let base = v["projekt"]["bezeichnung"].as_str().filter(|n| !n.trim().is_empty()).map(String::from).unwrap_or_else(|| format!("#{id}"));
    let variant = link.variant.clone();
    // the name in messages and commits names the line
    let name = match &variant {
        Some(var) => format!("{base} (Variante {var})"),
        None => base,
    };
    if v["git_url"].is_null() {
        return Err(OpenError::NoGit(format!("Projekt „{name}“ hat auf dem Server kein Git-Repository (Projektordner nicht direkt unter ProjektRoot)")));
    }
    let folder = v["projekt"]["handbuch"].as_str().and_then(|h| h.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next()).map(String::from);
    // before anything is locked: the link's file must lie in this project's folder
    if let Some(f) = &folder {
        let n = link.segments.len();
        if !link.segments[..n.saturating_sub(1)].iter().any(|s| s == f) {
            return Err(anyhow!("Der Link zeigt nicht in den Projektordner von Projekt „{name}“ ({f}) – nicht geöffnet").into());
        }
    }
    if readonly || link.readonly {
        let dir = readonly_dir(paths, &creds.server, id, variant.as_deref());
        if !active().lock().unwrap().insert(dir.clone()) {
            return Err(anyhow!("Projekt „{name}“ ist an diesem Arbeitsplatz schon nur lesend in KiCad geöffnet").into());
        }
        let r = open_readonly(paths, creds, link, id, &name, folder.as_deref(), &dir, notify).await;
        if r.is_err() {
            active().lock().unwrap().remove(&dir);
        }
        return r;
    }
    let dir = checkout_dir(paths, &creds.server, id, variant.as_deref());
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
    let variant = link.variant.clone();
    let var = variant.as_deref();
    let old = load_meta(dir).filter(|m| m.server == creds.server && m.project == id && m.variant.as_deref() == var);
    let client_id = old.as_ref().map(|m| m.client_id.clone()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let (code, v) = lock_call(creds, "POST", id, var, Some(&client_id)).await?;
    match code {
        200 => {}
        423 => return Err(OpenError::Locked(locked_message(name, &v["lock"]))),
        _ => return Err(api_error(code, &v).into()),
    }
    let new_lock = v["new"] == true;
    if let Some(e) = v["repo_error"].as_str() {
        eprintln!("Projekt #{id}: Repository auf dem Server: {e}");
    }
    let (d, c, o, vv) = (dir.to_path_buf(), creds.clone(), old.clone(), variant.clone());
    let prepared = tokio::task::spawn_blocking(move || prepare(&d, &c, id, vv.as_deref(), o.as_ref())).await.map_err(|e| anyhow!("{e}"))?;
    let (branch, rescued) = match prepared {
        Ok(b) => b,
        Err(e) => {
            // nothing of ours is in the way: a lock taken just now goes again
            if new_lock && old.is_none() {
                let _ = lock_call(creds, "DELETE", id, var, Some(&client_id)).await;
            }
            return Err(e.into());
        }
    };
    if let Some(r) = &rescued {
        notify(&format!("ElageR: Kopie von Projekt „{name}“ beiseitegelegt"), &format!("Eine Kopie ohne gültigen Zustand lag im Weg; sie liegt jetzt in {} (elager-cli projects status)", r.display()));
    }
    let Some(file) = locate_file(dir, &link.segments, folder) else {
        // nothing was opened: the lock taken just now and the fresh clone go again
        if new_lock {
            let _ = lock_call(creds, "DELETE", id, var, Some(&client_id)).await;
        }
        if old.is_none() {
            let _ = remove_tree(dir);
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
        readonly: false,
        variant: variant.clone(),
    };
    save_meta(dir, &meta)?;
    let settings = Settings::load(paths);
    let lib = settings.library(paths);
    let started = Instant::now();
    let prefix = scope_prefix();
    let spawned = crate::kicadprog::spawn(crate::kicadprog::Tool::Kicad, std::slice::from_ref(&file), &[("ELAGER_LIB", lib.as_os_str())], &prefix);
    let (how, child) = match spawned {
        Ok(x) => x,
        Err(e) => {
            // nothing edited: release and clean up (a leftover with changes stays)
            let mut m = meta.clone();
            m.state = "beendet".into();
            let _ = save_meta(dir, &m);
            let _ = finish(paths, dir, creds, true, true).await;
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

/// A read-only copy: no lock, own folder, files read-only, deleted after KiCad.
#[allow(clippy::too_many_arguments)]
async fn open_readonly(paths: &Paths, creds: &Creds, link: &KicadLink, id: i64, name: &str, folder: Option<&str>, dir: &Path, notify: crate::daemon::Notifier) -> std::result::Result<String, OpenError> {
    // who works on it (only shown; the lock is never touched)
    let variant = link.variant.clone();
    let holder = match lock_call(creds, "GET", id, variant.as_deref(), None).await {
        Ok((200, v)) if v["locked"] == true => Some(holder_text(&v["lock"])),
        _ => None,
    };
    let (d, c, p, vv) = (dir.to_path_buf(), creds.clone(), paths.clone(), variant.clone());
    tokio::task::spawn_blocking(move || prepare_readonly(&p, &d, &c, id, vv.as_deref())).await.map_err(|e| anyhow!("{e}"))??;
    let Some(file) = locate_file(dir, &link.segments, folder) else {
        let _ = remove_readonly(paths, dir);
        return Err(anyhow!("{} ist im Repository von Projekt „{name}“ nicht zu finden", link.file_name()).into());
    };
    let rel = file.strip_prefix(dir).unwrap_or(&file).to_string_lossy().into_owned();
    let meta = Checkout {
        server: creds.server.clone(),
        project: id,
        name: name.to_string(),
        file: rel.clone(),
        branch: gitc::branch(dir).unwrap_or_default(),
        user: creds.user.clone(),
        workstation: creds.workstation.clone(),
        client_id: String::new(),
        opened: crate::libsync::now_local(),
        state: "nur_lesen".into(),
        error: None,
        readonly: true,
        variant,
    };
    save_meta(dir, &meta)?;
    make_readonly(dir);
    let lib = Settings::load(paths).library(paths);
    let started = Instant::now();
    let spawned = crate::kicadprog::spawn(crate::kicadprog::Tool::Kicad, std::slice::from_ref(&file), &[("ELAGER_LIB", lib.as_os_str())], &scope_prefix());
    let (how, child) = match spawned {
        Ok(x) => x,
        Err(e) => {
            let _ = remove_readonly(paths, dir);
            return Err(anyhow!("KiCad nicht startbar: {e} (Pfad mit ELAGER_KICAD setzen)").into());
        }
    };
    eprintln!("Projekt #{id} „{name}“: KiCad nur lesend gestartet ({how}) mit {}", file.display());
    let (p, d) = (paths.clone(), dir.to_path_buf());
    tokio::spawn(async move {
        watch(&p, &d, Some(child), started, notify).await;
    });
    let by = holder.map(|h| format!(", in Bearbeitung von {h}")).unwrap_or_default();
    Ok(format!("KiCad geöffnet, nur lesen: {rel} (Projekt „{name}“{by}) – Änderungen werden nicht hochgeladen, die Kopie wird nach KiCad gelöscht"))
}

/// A fresh clone into the read-only folder. A leftover one is closed first
/// (deleted, or moved aside when it holds new files) – but never while a
/// KiCad still works on it (a daemon restarted under a running KiCad).
fn prepare_readonly(paths: &Paths, dir: &Path, creds: &Creds, id: i64, variant: Option<&str>) -> Result<()> {
    if dir.exists() {
        if still_running(dir, false) {
            bail!("Eine Nur-lesen-Kopie von Projekt #{id} ist noch in KiCad offen ({}) – erst dieses KiCad schließen", dir.display());
        }
        if let Some((to, files)) = close_readonly(paths, dir)? {
            eprintln!("Projekt #{id}: alte Nur-lesen-Kopie mit neuen Dateien ({}) nach {} gelegt", gitc::files_summary(&files), to.display());
        }
    }
    let parent = dir.parent().ok_or_else(|| anyhow!("Ungültiger Ordner"))?;
    crate::paths::private_dir(parent)?;
    let url = repo_url(&creds.server, id, variant);
    let target = dir.to_string_lossy().into_owned();
    let branch = variant.map(|v| format!("variante/{v}"));
    let o = gitc::run(parent, Some(creds), &clone_args(&url, &target, &branch), gitc::NETWORK)?;
    if !o.ok {
        let _ = remove_readonly(paths, dir);
        bail!("Klonen von Projekt #{id}: {}", o.reason());
    }
    Ok(())
}

/// Takes the write permission from the copy's files (`chmod a-w`, best
/// effort); git's folder and the folders themselves stay writable (KiCad's
/// lock and backup files, deleting the copy).
fn make_readonly(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut stack = vec![(dir.to_path_buf(), 0usize)];
        while let Some((d, depth)) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let Ok(t) = e.file_type() else { continue };
                if t.is_dir() {
                    if depth < 32 && e.file_name() != ".git" {
                        stack.push((e.path(), depth + 1));
                    }
                } else if t.is_file() {
                    if let Ok(m) = e.metadata() {
                        let mode = m.permissions().mode() & !0o222;
                        let _ = std::fs::set_permissions(e.path(), std::fs::Permissions::from_mode(mode));
                    }
                }
            }
        }
    }
    // Windows: the read-only attribute (KiCad then opens the files read-only)
    #[cfg(not(unix))]
    {
        let mut stack = vec![(dir.to_path_buf(), 0usize)];
        while let Some((d, depth)) = stack.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let Ok(t) = e.file_type() else { continue };
                if t.is_dir() {
                    if depth < 32 && e.file_name() != ".git" {
                        stack.push((e.path(), depth + 1));
                    }
                } else if t.is_file() {
                    if let Ok(m) = e.metadata() {
                        let mut perm = m.permissions();
                        perm.set_readonly(true);
                        let _ = std::fs::set_permissions(e.path(), perm);
                    }
                }
            }
        }
    }
}

/// Deletes a folder tree; Windows: files with the read-only attribute (the
/// read-only copy's files, git's object files) lose it first when the plain
/// removal fails.
pub fn remove_tree(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        #[cfg(not(unix))]
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            let mut stack = vec![dir.to_path_buf()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    let Ok(t) = e.file_type() else { continue };
                    if t.is_dir() {
                        stack.push(e.path());
                    } else if let Ok(m) = e.metadata() {
                        let mut perm = m.permissions();
                        if perm.readonly() {
                            #[allow(clippy::permissions_set_readonly_false)]
                            perm.set_readonly(false);
                            let _ = std::fs::set_permissions(e.path(), perm);
                        }
                    }
                }
            }
            std::fs::remove_dir_all(dir)
        }
        Err(e) => Err(e),
    }
}

/// Files in a read-only copy that would get lost with it: new or changed
/// files (plots, Gerber, BOM, "Save as" – the folders are writable), ignored
/// ones included. KiCad's lock files, backups, autosaves, `fp-info-cache` and
/// the local view settings (`*.kicad_prl`) do not count.
pub fn readonly_new_files(dir: &Path) -> Result<Vec<String>> {
    let o = gitc::must(dir, None, &["status", "--porcelain", "-z", "--ignored", "--untracked-files=all"], gitc::LOCAL)?;
    Ok(o.stdout
        .split(|b| *b == 0)
        .filter(|l| l.len() > 3)
        .map(|l| String::from_utf8_lossy(&l[3..]).into_owned())
        .filter(|p| {
            let name = p.trim_end_matches('/').rsplit('/').next().unwrap_or("");
            let lower = name.to_lowercase();
            !(crate::gitpaths::is_lock_file(name)
                || lower.ends_with(".lck")
                || name == "fp-info-cache"
                || name.starts_with("_autosave-")
                || name.starts_with("#auto_saved_files")
                || lower.ends_with(".kicad_prl")
                || lower.ends_with(".bak")
                || name.ends_with('~')
                || p.split('/').any(|c| c.to_lowercase().ends_with("-backups")))
        })
        .collect())
}

/// Ends a read-only copy whose KiCad is closed: deleted, unless it holds new
/// files ([`readonly_new_files`]) – then it is moved to `<id>.ro-<time>`
/// (Some((folder, files))) and never deleted automatically.
pub fn close_readonly(paths: &Paths, dir: &Path) -> Result<Option<(PathBuf, Vec<String>)>> {
    let root = paths.projects_dir();
    if !dir.starts_with(&root) || !is_readonly_name(dir) {
        bail!("{} ist keine Nur-lesen-Kopie", dir.display());
    }
    let new = if dir.join(".git").is_dir() { readonly_new_files(dir)? } else { Vec::new() };
    if new.is_empty() {
        remove_readonly(paths, dir)?;
        return Ok(None);
    }
    if let Some(mut m) = load_meta(dir) {
        m.state = "gerettet".into();
        m.error = Some(format!("Neue Dateien: {}", gitc::files_summary(&new)));
        let _ = save_meta(dir, &m);
    }
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut to = dir.with_file_name(format!("{name}-{ts}"));
    let mut n = 1;
    while to.exists() {
        n += 1;
        to = dir.with_file_name(format!("{name}-{ts}-{n}"));
    }
    std::fs::rename(dir, &to)?;
    Ok(Some((to, new)))
}

/// A read-only copy moved aside because of new files (`<id>.ro-<time>`, `<id>@<Variante>.ro-<time>`).
pub fn is_readonly_rescued(dir: &Path) -> bool {
    dir.file_name().and_then(|n| n.to_str()).and_then(|n| n.split_once(".ro-")).is_some_and(|(c, _)| copy_name(c).is_some())
}

/// [`close_readonly`] with the outcome in the log and, when files were kept,
/// told to the user.
fn close_readonly_reported(paths: &Paths, dir: &Path, notify: crate::daemon::Notifier) {
    let m = load_meta(dir);
    let what = m.as_ref().map(|m| format!("Projekt #{} „{}“", m.project, m.name)).unwrap_or_else(|| dir.display().to_string());
    match close_readonly(paths, dir) {
        Ok(None) => eprintln!("{what}: Nur-lesen-Kopie gelöscht"),
        Ok(Some((to, files))) => {
            let msg = format!("In der Nur-lesen-Kopie sind neue Dateien entstanden ({}); sie liegt jetzt in {} und wird nicht gelöscht (elager-cli projects status)", gitc::files_summary(&files), to.display());
            eprintln!("{what}: {msg}");
            notify(&format!("ElageR: Nur-lesen-Kopie von {what} aufbewahrt"), &msg);
        }
        Err(e) => eprintln!("{what}: {e:#}"),
    }
}

/// Deletes a read-only copy (only a `<id>.ro` folder below the projects folder).
pub fn remove_readonly(paths: &Paths, dir: &Path) -> Result<()> {
    let root = paths.projects_dir();
    if !dir.starts_with(&root) || !is_readonly_name(dir) {
        bail!("{} ist keine Nur-lesen-Kopie", dir.display());
    }
    if let Err(e) = remove_tree(dir) {
        // folders made read-only by hand: give the write permission back, then again
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut stack = vec![dir.to_path_buf()];
            while let Some(d) = stack.pop() {
                let _ = std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700));
                for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                    if e.file_type().is_ok_and(|t| t.is_dir()) {
                        stack.push(e.path());
                    }
                }
            }
        }
        remove_tree(dir).map_err(|_| anyhow!("Nur-lesen-Kopie {} nicht löschbar: {e}", dir.display()))?;
    }
    Ok(())
}

/// How KiCad is started: in its own transient systemd scope when the daemon
/// runs under systemd (`INVOCATION_ID`) – else KiCad would be in the cgroup of
/// `elager-cli.service` and die with every stop or restart of the daemon.
fn scope_prefix() -> Vec<String> {
    let under_systemd = std::env::var_os("INVOCATION_ID").is_some_and(|v| !v.is_empty());
    let have = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("systemd-run").is_file()));
    if under_systemd && have {
        ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--"].iter().map(|s| s.to_string()).collect()
    } else {
        Vec::new()
    }
}

/// Clone into `dir`, or bring a leftover copy up to date; returns the branch
/// and, when a copy without valid state was in the way, where it was moved
/// (never deleted: it may hold commits that were never pushed).
fn prepare(dir: &Path, creds: &Creds, id: i64, variant: Option<&str>, old: Option<&Checkout>) -> Result<(String, Option<PathBuf>)> {
    let url = repo_url(&creds.server, id, variant);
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
                let k = copy_dir_name(id, variant);
                bail!("Die liegengebliebene Kopie von Projekt #{id} weicht vom Server ab – erst klären: elager-cli projects push {k} oder elager-cli projects discard {k}");
            }
        }
        return Ok((branch, None));
    }
    let mut rescued = None;
    if dir.exists() {
        if empty_dir(dir) {
            std::fs::remove_dir(dir)?;
        } else {
            let r = rescue(dir)?;
            eprintln!("Projekt #{id}: Kopie ohne gültigen Zustand beiseitegelegt nach {}", r.display());
            rescued = Some(r);
        }
    }
    let parent = dir.parent().ok_or_else(|| anyhow!("Ungültiger Ordner"))?;
    crate::paths::private_dir(parent)?;
    let target = dir.to_string_lossy().into_owned();
    let branch = variant.map(|v| format!("variante/{v}"));
    let o = gitc::run(parent, Some(creds), &clone_args(&url, &target, &branch), gitc::NETWORK)?;
    if !o.ok {
        let _ = remove_tree(dir);
        bail!("Klonen von Projekt #{id}: {}", o.reason());
    }
    let branch = gitc::branch(dir).ok_or_else(|| anyhow!("Das Repository von Projekt #{id} hat keinen Zweig"))?;
    Ok((branch, rescued))
}

fn empty_dir(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none())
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
    let mut told: Option<String> = None;
    // refreshes the lock when due; a problem is told once (and kept in the state)
    macro_rules! refresh {
        () => {
            if refreshed.elapsed() >= Settings::load(paths).project_refresh() {
                refreshed = Instant::now();
                if let Some(problem) = refresh_lock(&meta).await {
                    if told.as_deref() != Some(problem.as_str()) {
                        let mut m = load_meta(dir).unwrap_or_else(|| meta.clone());
                        m.error = Some(problem.clone());
                        let _ = save_meta(dir, &m);
                        notify(&format!("ElageR: Sperre von Projekt „{}“", meta.name), &problem);
                        told = Some(problem);
                    }
                } else {
                    told = None;
                }
            }
        };
    }
    let ro = meta.readonly;
    // the started program
    while let Some(c) = child.as_mut() {
        if !matches!(c.try_wait(), Ok(None)) {
            break;
        }
        if !ro {
            refresh!();
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let grace = Settings::load(paths).project_grace();
    // a quick exit: give a KiCad that takes over the time to show up (here the
    // command line counts, too)
    while started.elapsed() < grace {
        let d = dir.to_path_buf();
        if tokio::task::spawn_blocking(move || still_running(&d, true)).await.unwrap_or(false) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // macOS and Windows read the process list through other programs or many
    // system calls: "ended" counts only when seen twice in a row
    let needed = if cfg!(target_os = "linux") { 1 } else { 2 };
    let mut ended = 0;
    loop {
        let d = dir.to_path_buf();
        if !tokio::task::spawn_blocking(move || still_running(&d, false)).await.unwrap_or(false) {
            ended += 1;
            if ended >= needed {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        }
        ended = 0;
        if !ro {
            refresh!();
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    if ro {
        // nothing is committed, pushed or released: the copy goes (new files kept aside)
        eprintln!("Projekt #{} „{}“: KiCad beendet (nur lesen)", meta.project, meta.name);
        close_readonly_reported(paths, dir, notify);
        active().lock().unwrap().remove(dir);
        return;
    }
    let mut m = meta.clone();
    m.state = "beendet".into();
    let _ = save_meta(dir, &m);
    eprintln!("Projekt #{} „{}“: KiCad beendet", m.project, m.name);
    finish_reported(paths, dir, notify).await;
    active().lock().unwrap().remove(dir);
}

/// Refreshes the lock; Some(problem for the user) when that did not work.
async fn refresh_lock(meta: &Checkout) -> Option<String> {
    let Some(creds) = creds_for(&meta.server) else {
        let p = format!("Nicht (mehr) angemeldet an {} – die Sperre wird nicht erneuert; bitte: elager-cli login", meta.server);
        eprintln!("Projekt #{}: {p}", meta.project);
        return Some(p);
    };
    let p = match lock_call(&creds, "PUT", meta.project, meta.variant.as_deref(), Some(&meta.client_id)).await {
        Ok((200, _)) => return None,
        Ok((423, v)) => format!(
            "Die Sperre gehört nicht mehr diesem Arbeitsplatz ({}) – Änderungen lassen sich nicht hochladen, bis das geklärt ist",
            v["error"].as_str().unwrap_or("gesperrt")
        ),
        Ok((code, v)) => format!("Sperre nicht erneuert: {}", v["error"].as_str().map(String::from).unwrap_or_else(|| format!("Status {code}"))),
        // offline for a moment: no lock is lost by that (the server has no expiry)
        Err(e) => {
            eprintln!("Projekt #{}: Sperre nicht erneuert: {e:#}", meta.project);
            return None;
        }
    };
    eprintln!("Projekt #{}: {p}", meta.project);
    Some(p)
}

/// [`finish`] with the outcome told to the user; a failure stays in the copy's state.
async fn finish_reported(paths: &Paths, dir: &Path, notify: crate::daemon::Notifier) {
    let Some(mut m) = load_meta(dir) else { return };
    let r = match creds_for(&m.server) {
        Some(c) => finish(paths, dir, &c, false, true).await,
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
                    &format!("{e}\nDie Kopie und die Sperre bleiben; neuer Versuch automatisch oder mit: elager-cli projects push {}", m.key()),
                );
            }
        }
    }
}

/// Refuses while KiCad may still work on the copy: a KiCad process on it, or
/// (for the commands, `by_daemon` false) the state "offen" – then only the
/// daemon, which watches KiCad, may finish it.
fn ensure_closed(dir: &Path, m: &Checkout, by_daemon: bool) -> Result<()> {
    let d = dir.to_path_buf();
    if still_running(&d, false) {
        bail!("Projekt #{} „{}“ ist noch in KiCad offen – erst KiCad schließen", m.project, m.name);
    }
    if !by_daemon && m.state == "offen" {
        bail!(
            "Projekt #{} „{}“ ist laut Zustand noch in KiCad offen und der Daemon beobachtet es nicht – den Daemon starten (systemctl --user start elager-cli), er übernimmt die Kopie, sobald KiCad zu ist",
            m.project,
            m.name
        );
    }
    Ok(())
}

/// Commit, push, release, delete the copy. `wait`: wait for another finish of
/// the same copy (commands), else Err "läuft gerade" (daemon). `by_daemon`:
/// called by the daemon after it saw KiCad end.
pub async fn finish(paths: &Paths, dir: &Path, creds: &Creds, wait: bool, by_daemon: bool) -> Result<String> {
    let m = load_meta(dir).ok_or_else(|| anyhow!("{} ist keine Projektkopie von elager-cli", dir.display()))?;
    if m.readonly || is_readonly_name(dir) {
        bail!("{}", readonly_refusal(&m));
    }
    if m.server != creds.server {
        bail!("Die Kopie gehört zum Server {}, angemeldet ist {} – dort anmelden: elager-cli login --server {}", m.server, creds.server, m.server);
    }
    let d = dir.to_path_buf();
    let lock = tokio::task::spawn_blocking(move || gitc::lock_repo(&d, wait)).await??;
    let Some(lock) = lock else { bail!("Für Projekt #{} läuft gerade schon ein Hochladen", m.project) };
    let (d, mm) = (dir.to_path_buf(), m.clone());
    tokio::task::spawn_blocking(move || ensure_closed(&d, &mm, by_daemon)).await??;
    let (d, c, mm) = (dir.to_path_buf(), creds.clone(), m.clone());
    let pushed = tokio::task::spawn_blocking(move || commit_and_push(&d, &c, &mm)).await??;
    let (code, v) = lock_call(creds, "DELETE", m.project, m.variant.as_deref(), Some(&m.client_id)).await?;
    if code != 200 {
        bail!("Hochgeladen, aber die Sperre wurde nicht freigegeben: {}", api_error(code, &v));
    }
    drop(lock);
    let kept = remove_checkout(paths, dir)?;
    let mut msg = match pushed {
        Some(msg) => format!("Projekt „{}“ hochgeladen ({msg}) und freigegeben", m.name),
        None => format!("Projekt „{}“ ohne Änderungen geschlossen und freigegeben", m.name),
    };
    if let Some((to, what)) = kept {
        msg += &format!("; nicht hochgeladene Dateien ({what}) liegen in {}", to.display());
    }
    Ok(msg)
}

/// Why a read-only copy is not pushed.
pub fn readonly_refusal(m: &Checkout) -> String {
    format!("Projekt #{} „{}“ ist nur lesend geöffnet – eine Nur-lesen-Kopie wird nie hochgeladen (zum Bearbeiten die Freigabe abwarten und normal öffnen)", m.project, m.name)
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

/// What would get lost with the copy after a push: everything git did not
/// take – untracked and ignored files (hidden files, settings, databases,
/// keys, outputs, `*.bak`, …), anything left uncommitted – and
/// stashes. Only files KiCad regenerates and that never hold work count as
/// nothing to lose ([`regenerable`]): `*.kicad_prl` (rewritten on every
/// close), backups, KiCad's local history `.history/`, lock files, `fp-info-cache`, autosaves. The user's global
/// excludes (`core.excludesFile`) never hide a file. Commits not pushed:
/// [`unpushed_commits`].
pub fn would_lose(dir: &Path) -> Result<Vec<String>> {
    let o = gitc::must(dir, None, &["-c", "core.excludesFile=", "status", "--porcelain", "-z", "--ignored", "--untracked-files=all"], gitc::LOCAL)?;
    let mut out: Vec<String> = o
        .stdout
        .split(|b| *b == 0)
        .filter(|l| l.len() > 3)
        .map(|l| String::from_utf8_lossy(&l[3..]).into_owned())
        .filter(|p| !regenerable(p))
        .collect();
    let stash = gitc::must(dir, None, &["stash", "list"], gitc::LOCAL)?;
    if !stash.stdout.is_empty() {
        out.push("git stash".into());
    }
    Ok(out)
}

/// A file of a project copy that KiCad writes by itself and that holds no
/// work: `*.kicad_prl`, anything in `*-backups/` and in `.history/` (KiCad's
/// local history, a repository of its own), lock files (`~*.lck`,
/// `*.lck`), `fp-info-cache`, autosaves (`_autosave-*`, `#auto_saved_files#`)
/// and KiCad's `*-bak` files. Not lost when the copy is deleted after a push.
pub fn regenerable(path: &str) -> bool {
    let p = path.trim_end_matches('/');
    let name = p.rsplit('/').next().unwrap_or("");
    let lower = name.to_lowercase();
    p.split('/').any(|c| c.to_lowercase().ends_with("-backups") || c == ".history")
        || crate::gitpaths::is_lock_file(name)
        || lower.ends_with(".lck")
        || lower.ends_with(".kicad_prl")
        || name == "fp-info-cache"
        || name.starts_with("_autosave-")
        || name == "#auto_saved_files#"
        || lower.ends_with("-bak")
}

/// Commits of the copy that no remote branch has (`git log HEAD --branches
/// --not --remotes`: also a detached HEAD), newest first as "<short hash>
/// <subject>". Without any remote-tracking branch (an aborted clone) every
/// commit counts; with an unborn HEAD only the branches.
pub fn unpushed_commits(dir: &Path) -> Result<Vec<String>> {
    let base = ["log", "--oneline", "--no-decorate"];
    let tail = ["--branches", "--not", "--remotes"];
    let with_head: Vec<&str> = base.iter().chain(["HEAD"].iter()).chain(tail.iter()).copied().collect();
    let o = gitc::run(dir, None, &with_head, gitc::LOCAL)?;
    let o = if o.ok {
        o
    } else {
        // HEAD unborn (no commit yet): the branches alone
        let only: Vec<&str> = base.iter().chain(tail.iter()).copied().collect();
        gitc::must(dir, None, &only, gitc::LOCAL)?
    };
    Ok(String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect())
}

/// Deletes a checkout below the projects folder (and nothing else) – unless
/// something in it would get lost ([`unpushed_commits`], [`would_lose`]): then
/// it is moved aside (Some((folder, what))).
fn remove_checkout(paths: &Paths, dir: &Path) -> Result<Option<(PathBuf, String)>> {
    let root = paths.projects_dir();
    if !dir.starts_with(&root) || dir == root {
        bail!("{} liegt nicht im Ordner der Projektkopien", dir.display());
    }
    let mut lose = would_lose(dir)?;
    let commits = unpushed_commits(dir)?;
    if !commits.is_empty() {
        lose.insert(0, format!("{} Commit(s)", commits.len()));
    }
    if !lose.is_empty() {
        if let Some(mut m) = load_meta(dir) {
            m.state = "gerettet".into();
            m.error = Some(format!("Nicht hochgeladen: {}", gitc::files_summary(&lose)));
            let _ = save_meta(dir, &m);
        }
        let to = rescue(dir)?;
        return Ok(Some((to, gitc::files_summary(&lose))));
    }
    remove_tree(dir)?;
    if let Some(p) = dir.parent() {
        let _ = std::fs::remove_dir(p);
    }
    Ok(None)
}

/// Discards a copy: releases the lock (best effort when the server answers
/// otherwise) and deletes the copy with all unpushed changes.
pub async fn discard(paths: &Paths, dir: &Path, creds: &Creds) -> Result<String> {
    let m = load_meta(dir).ok_or_else(|| anyhow!("{} ist keine Projektkopie von elager-cli", dir.display()))?;
    if m.server != creds.server {
        bail!("Die Kopie gehört zum Server {}, angemeldet ist {}", m.server, creds.server);
    }
    if m.readonly || is_readonly_name(dir) {
        // no lock of ours: only the copy goes (discarding means: with new files)
        let (d, mm) = (dir.to_path_buf(), m.clone());
        tokio::task::spawn_blocking(move || ensure_closed(&d, &mm, true)).await??;
        remove_readonly(paths, dir)?;
        return Ok(format!("Nur-lesen-Kopie von Projekt „{}“ gelöscht", m.name));
    }
    let (d, mm) = (dir.to_path_buf(), m.clone());
    tokio::task::spawn_blocking(move || ensure_closed(&d, &mm, false)).await??;
    // a lock that is somebody else's by now is left alone
    let (code, v) = lock_call(creds, "GET", m.project, m.variant.as_deref(), None).await?;
    if code != 200 {
        bail!("Sperre nicht lesbar, Kopie bleibt: {}", api_error(code, &v));
    }
    let l = &v["lock"];
    let ours = v["locked"] == true
        && l["user"].as_str().is_some_and(|u| u.to_lowercase() == creds.user.to_lowercase())
        && l["workstation"].as_str().is_some_and(|w| w.to_lowercase() == gitc::header_safe(&creds.workstation).to_lowercase())
        && l["client_id"].as_str().is_none_or(|c| c == m.client_id);
    let note = if ours {
        let (code, v) = lock_call(creds, "DELETE", m.project, m.variant.as_deref(), Some(&m.client_id)).await?;
        if code != 200 {
            bail!("Sperre nicht freigegeben, Kopie bleibt: {}", api_error(code, &v));
        }
        "Sperre freigegeben".to_string()
    } else if v["locked"] == true {
        format!("die Sperre hält inzwischen {} – nicht angetastet", l["user"].as_str().unwrap_or("jemand anderes"))
    } else {
        "keine Sperre mehr".to_string()
    };
    let root = paths.projects_dir();
    if !dir.starts_with(&root) || dir == root {
        bail!("{} liegt nicht im Ordner der Projektkopien", dir.display());
    }
    remove_tree(dir)?;
    Ok(format!("Kopie von Projekt „{}“ gelöscht, {note}", m.name))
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
        // a restart of the daemon (program updated) waits for this round
        let _busy = crate::selfupdate::busy().await;
        let base = paths.projects_dir().join(server_key(&creds.server));
        for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
            let dir = e.path();
            // a read-only copy nobody watches: watched again while its KiCad runs, else deleted
            if is_readonly_name(&dir) {
                if !active().lock().unwrap().insert(dir.clone()) {
                    continue;
                }
                let d = dir.clone();
                if tokio::task::spawn_blocking(move || still_running(&d, false)).await.unwrap_or(false) {
                    if load_meta(&dir).is_some_and(|m| m.readonly) {
                        eprintln!("Nur-lesen-Kopie {}: KiCad läuft noch – wird weiter beobachtet", dir.display());
                        let p = paths.clone();
                        tokio::spawn(async move {
                            watch(&p, &dir, None, Instant::now() - Duration::from_secs(86400), notify).await;
                        });
                    } else {
                        // no state, but in use: left alone
                        active().lock().unwrap().remove(&dir);
                    }
                    continue;
                }
                eprintln!("Liegengebliebene Nur-lesen-Kopie {}", dir.display());
                close_readonly_reported(&paths, &dir, notify);
                active().lock().unwrap().remove(&dir);
                continue;
            }
            // only the copies themselves (`<id>`, `<id>@<Variante>`), not the ones moved aside
            if copy_name(&e.file_name().to_string_lossy()).is_none() {
                continue;
            }
            let Some(m) = load_meta(&dir) else { continue };
            if m.server != creds.server || !active().lock().unwrap().insert(dir.clone()) {
                continue;
            }
            let d = dir.clone();
            let running = m.state == "offen" && tokio::task::spawn_blocking(move || still_running(&d, false)).await.unwrap_or(false);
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

/// Whether KiCad still works on the checkout `dir` (see the module
/// documentation): a process has files in it open, or a KiCad lock file lies
/// in it while a KiCad process (or one with the checkout in its command line)
/// runs. The command line alone counts only during the grace period after a
/// quick exit (`grace`): a KiCad that switched to another project keeps its
/// old arguments.
pub fn still_running(dir: &Path, grace: bool) -> bool {
    let (cmd, fds) = processes(dir);
    if !fds.is_empty() {
        return true;
    }
    if has_lock_files(dir) && (!cmd.is_empty() || kicad_running()) {
        return true;
    }
    grace && !cmd.is_empty()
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
pub fn processes_using(dir: &Path) -> Vec<u32> {
    let (mut a, b) = processes(dir);
    a.extend(b);
    a
}

/// Processes of this user (not this one): (with `dir` in their command line,
/// with files below `dir` open).
#[cfg(target_os = "linux")]
pub fn processes(dir: &Path) -> (Vec<u32>, Vec<u32>) {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::ffi::OsStrExt;
    let me = std::process::id();
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let prefix = dir.as_os_str().as_bytes().to_vec();
    let inside = |b: &[u8]| b == prefix.as_slice() || (b.starts_with(&prefix) && b.get(prefix.len()) == Some(&b'/'));
    let (mut cmds, mut fd_users) = (Vec::new(), Vec::new());
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        if pid == me || std::fs::metadata(e.path()).map(|m| m.uid()).ok() != Some(uid) {
            continue;
        }
        let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
        if cmd.split(|b| *b == 0).any(inside) {
            cmds.push(pid);
        }
        let fds = std::fs::read_dir(e.path().join("fd")).into_iter().flatten().flatten();
        if fds.take(4096).any(|f| std::fs::read_link(f.path()).is_ok_and(|t| inside(t.as_os_str().as_bytes()))) {
            fd_users.push(pid);
        }
    }
    (cmds, fd_users)
}

/// Processes of this user (not this one) with `dir` in their command line
/// (`ps -x -o pid=,command=`); open files are not looked at on macOS (a
/// `lsof` every second would cost too much) – the command line and KiCad's
/// lock files decide.
#[cfg(target_os = "macos")]
pub fn processes(dir: &Path) -> (Vec<u32>, Vec<u32>) {
    let mut cmd = std::process::Command::new("ps");
    cmd.args(["-x", "-o", "pid=,command="]);
    let crate::linkhelper::Ran::Done(o) = crate::linkhelper::run_limited(&mut cmd, Duration::from_secs(5)) else { return (Vec::new(), Vec::new()) };
    if !o.status.success() {
        return (Vec::new(), Vec::new());
    }
    (command_lines_with(&ps_pid_commands(&String::from_utf8_lossy(&o.stdout)), dir), Vec::new())
}

/// Processes of this user (not this one) with `dir` in their command line
/// (read through the Win32 API); open files are not looked at on Windows –
/// the command line and KiCad's lock files decide.
#[cfg(windows)]
pub fn processes(dir: &Path) -> (Vec<u32>, Vec<u32>) {
    // a list that cannot be read at all counts as "nobody" only after a second try
    let list = crate::win::my_processes().or_else(|_| crate::win::my_processes()).unwrap_or_default();
    let lines: Vec<(u32, String)> = list.into_iter().map(|(pid, _, cmd)| (pid, cmd)).collect();
    (command_lines_with(&lines, dir), Vec::new())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn processes(_dir: &Path) -> (Vec<u32>, Vec<u32>) {
    (Vec::new(), Vec::new())
}

/// The pids among `lines` (pid, command line as one string) whose command
/// line names `dir` or something below it: the path followed by a separator,
/// a blank, a quote or the end (Windows: case-insensitive, `\` and `/`).
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn command_lines_with(lines: &[(u32, String)], dir: &Path) -> Vec<u32> {
    let me = std::process::id();
    let windows = cfg!(windows);
    let norm = |s: &str| if windows { s.replace('/', "\\").to_lowercase() } else { s.to_string() };
    let needle = norm(&dir.to_string_lossy());
    let needle = needle.trim_end_matches(['/', '\\']);
    if needle.is_empty() {
        return Vec::new();
    }
    lines
        .iter()
        .filter(|(pid, _)| *pid != me)
        .filter(|(_, cmd)| {
            let hay = norm(cmd);
            hay.match_indices(needle).any(|(i, _)| {
                let next = hay[i + needle.len()..].chars().next();
                matches!(next, None | Some('/' | '\\' | ' ' | '"' | '\''))
            })
        })
        .map(|(pid, _)| *pid)
        .collect()
}

/// The lines of `ps -x -o pid=,command=`: (pid, command line).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn ps_pid_commands(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim_start();
            let (pid, rest) = l.split_once(char::is_whitespace)?;
            Some((pid.parse().ok()?, rest.trim().to_string()))
        })
        .collect()
}

/// Programs that count as KiCad (any of them may write KiCad's settings when
/// it closes): `kicad`, `eeschema`, `pcbnew`, `gerbview`, `pl_editor`,
/// `pcb_calculator`, `bitmap2component` (`kicad-cli` does not count). The
/// tests name their own fake with `ELAGER_CLI_KICAD_NAMES` (comma-separated),
/// so a real KiCad of the person running them does not count.
fn kicad_names() -> Vec<String> {
    match std::env::var("ELAGER_CLI_KICAD_NAMES") {
        Ok(v) if !v.trim().is_empty() => v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        _ => ["kicad", "eeschema", "pcbnew", "gerbview", "pl_editor", "pcb_calculator", "bitmap2component"].iter().map(|s| s.to_string()).collect(),
    }
}

/// Whether the process name `seen` (Linux `comm`: at most 15 bytes; a path
/// or `.exe` elsewhere) is one of `names`.
pub fn is_kicad_name(seen: &str, names: &[String]) -> bool {
    let base = seen.trim().rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    names.iter().any(|n| {
        let n = n.to_lowercase();
        // the kernel cuts `comm` to 15 bytes (bitmap2component → bitmap2componen)
        base == n || (base.len() == 15 && n.len() > 15 && n.starts_with(base))
    })
}

/// A KiCad program of this user runs (false when that cannot be found out;
/// [`kicad_running_checked`] tells the difference).
pub fn kicad_running() -> bool {
    kicad_running_checked().unwrap_or(false)
}

/// Whether a KiCad program of this user runs; None when the processes cannot
/// be listed.
#[cfg(target_os = "linux")]
pub fn kicad_running_checked() -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let names = kicad_names();
    let rd = std::fs::read_dir("/proc").ok()?;
    Some(rd.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::metadata(e.path()).map(|m| m.uid()).ok() == Some(uid)
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| is_kicad_name(&c, &names))
    }))
}

/// Whether a KiCad program runs (macOS: `ps`, Windows: the process list); None when
/// the processes cannot be listed.
#[cfg(not(target_os = "linux"))]
pub fn kicad_running_checked() -> Option<bool> {
    kicad_running_named(&kicad_names())
}

/// Whether a program named like one of `names` runs for this user (macOS:
/// `ps -x`, only the own processes; Windows: the Win32 process list, owner
/// compared by SID – a `tasklist /FI USERNAME` filter may miss Microsoft and
/// Entra ID accounts); None when the processes cannot be listed.
#[cfg(not(target_os = "linux"))]
pub fn kicad_running_named(names: &[String]) -> Option<bool> {
    #[cfg(windows)]
    {
        let list = crate::win::my_processes().or_else(|_| crate::win::my_processes()).ok()?;
        Some(list.iter().any(|(_, image, _)| is_kicad_name(image, names)))
    }
    #[cfg(not(windows))]
    {
        let mut cmd = std::process::Command::new("ps");
        cmd.args(["-x", "-o", "comm="]);
        let crate::linkhelper::Ran::Done(out) = crate::linkhelper::run_limited(&mut cmd, Duration::from_secs(10)) else { return None };
        if !out.status.success() {
            return None;
        }
        Some(ps_commands(&String::from_utf8_lossy(&out.stdout)).iter().any(|s| is_kicad_name(s, names)))
    }
}

/// The image names (`kicad.exe`) in the output of `tasklist /FO CSV /NH`:
/// the first field of every CSV record whose second field is a PID. Lines
/// that are no such record – `INFO: No tasks are running …` (localized), a
/// header line in any language – are skipped. Fields are quoted, may contain
/// commas, and `""` stands for a quote.
// (kept for diagnostics; the process check uses the Win32 list since PR #138)
#[allow(dead_code)]
pub fn tasklist_images(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let f = csv_fields(l.trim_start_matches('\u{feff}').trim());
            (f.len() >= 2 && !f[0].is_empty() && f[1].trim().parse::<u32>().is_ok()).then(|| f[0].clone())
        })
        .collect()
}

/// The fields of one CSV line (RFC 4180 quoting); empty for a line that is
/// not CSV at all (unbalanced quotes).
#[allow(dead_code)]
fn csv_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    if quoted {
        return Vec::new();
    }
    fields.push(cur);
    fields
}

/// The program names in the output of `ps -x -o comm=` (macOS: the path of
/// the executable, which may contain blanks, e.g. inside `KiCad.app`), one
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn ps_commands(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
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
        assert!(m.contains("gesperrt von Ben am Arbeitsplatz PC-7 seit 13.12.2026 20:15") && m.contains("nur lesend"), "{m}");
        assert!(is_readonly_name(Path::new("/x/12.ro")) && !is_readonly_name(Path::new("/x/12")) && !is_readonly_name(Path::new("/x/.ro")) && !is_readonly_name(Path::new("/x/a.ro")));
        let p = Paths::below(d.path());
        assert_eq!(readonly_dir(&p, "https://e.lan", 7, None), p.projects_dir().join("e.lan/7.ro"));
        // only read-only folders below the projects folder are deleted
        assert!(remove_readonly(&p, d.path()).is_err());
        assert!(remove_readonly(&p, &checkout_dir(&p, "https://e.lan", 7, None)).is_err());
        assert!(close_readonly(&p, &checkout_dir(&p, "https://e.lan", 7, None)).is_err());
        assert!(is_readonly_rescued(Path::new("/x/7.ro-20261213-210000")) && !is_readonly_rescued(Path::new("/x/7.ro")) && !is_readonly_rescued(Path::new("/x/7.rescued-1")));
        assert_eq!(rescued_id(Path::new("/x/7.rescued-20261213-210000")), Some(7));
        assert_eq!(rescued_id(Path::new("/x/12.rescued-20261213-210000-2")), Some(12));
        for n in ["/x/7", "/x/7.ro-20261213", "/x/a.rescued-1", "/x/.rescued-1", "/x/7.ro.rescued-1"] {
            assert_eq!(rescued_id(Path::new(n)), None, "{n}");
        }
        // a variant's copy lies next to the main line's, never in it
        let main = checkout_dir(&p, "https://e.lan", 7, None);
        let rpi = checkout_dir(&p, "https://e.lan", 7, Some("RPI"));
        assert_eq!(main, p.projects_dir().join("e.lan/7"));
        assert_eq!(rpi, p.projects_dir().join("e.lan/7@RPI"));
        assert!(!rpi.starts_with(&main) && rpi != checkout_dir(&p, "https://e.lan", 7, Some("BPI")));
        assert_eq!(readonly_dir(&p, "https://e.lan", 7, Some("RPI")), p.projects_dir().join("e.lan/7@RPI.ro"));
        assert_eq!(repo_url("https://e.lan/", 7, Some("RPI")), "https://e.lan/git/projects/7@RPI.git");
        assert_eq!(repo_url("https://e.lan", 7, None), "https://e.lan/git/projects/7.git");
        assert_eq!(copy_name("7@RPI-2"), Some((7, Some("RPI-2".into()))));
        assert_eq!(copy_name("7"), Some((7, None)));
        for bad in ["7@", "7@main", "@RPI", "7@a.b", "7@-x", "x@RPI", "7.ro"] {
            assert_eq!(copy_name(bad), None, "{bad}");
        }
        assert!(is_readonly_name(Path::new("/x/7@RPI.ro")) && !is_readonly_name(Path::new("/x/7@RPI")));
        assert!(is_readonly_rescued(Path::new("/x/7@RPI.ro-20261213-210000")));
        assert_eq!(rescued_id(Path::new("/x/7@RPI.rescued-20261213-210000")), Some(7));
        let branch = Some("variante/RPI".to_string());
        assert_eq!(clone_args("u", "t", &branch), ["clone", "-q", "-b", "variante/RPI", "u", "t"]);
        assert_eq!(clone_args("u", "t", &None), ["clone", "-q", "u", "t"]);
        // state files of older versions have no variant: the main line
        let old: Checkout = serde_json::from_str(r#"{"server":"s","project":7,"name":"N","file":"N.kicad_pro","branch":"main","user":"u","workstation":"w","client_id":"c","opened":"o","state":"offen","error":null}"#).unwrap();
        assert_eq!((old.variant, old.readonly), (None, false));
        // KiCad's programs, also as cut by the kernel, as a path or with .exe
        let names = kicad_names();
        for seen in ["kicad\n", "pcbnew", "gerbview", "pl_editor", "pcb_calculator", "bitmap2componen", "/Applications/KiCad/KiCad.app/Contents/MacOS/kicad", "KiCad.EXE", "C:\\Program Files\\KiCad\\bin\\eeschema.exe"] {
            assert!(is_kicad_name(seen, &names), "{seen}");
        }
        for seen in ["kicad-cli", "kicadx", "bitmap2", "sh", ""] {
            assert!(!is_kicad_name(seen, &names), "{seen}");
        }
    }

    /// Output of `tasklist /FO CSV /NH` as Windows prints it (also in German,
    /// with names containing commas and quotes).
    const TASKLIST: &str = "\r\n\"System Idle Process\",\"0\",\"Services\",\"0\",\"8 K\"\r\n\"svchost.exe\",\"1044\",\"Services\",\"0\",\"21.344 K\"\r\n\"Some, Tool.exe\",\"4711\",\"Console\",\"1\",\"1,234 K\"\r\n\"say \"\"hi\"\".exe\",\"4712\",\"Console\",\"1\",\"12 K\"\r\n\"kicad.exe\",\"8120\",\"Console\",\"1\",\"312.400 K\"\r\n\"EESCHEMA.EXE\",\"8124\",\"Console\",\"1\",\"98.000 K\"\r\n";

    #[test]
    fn tasklist_output() {
        let names = kicad_names();
        let seen = tasklist_images(TASKLIST);
        assert_eq!(seen, ["System Idle Process", "svchost.exe", "Some, Tool.exe", "say \"hi\".exe", "kicad.exe", "EESCHEMA.EXE"]);
        assert!(seen.iter().any(|s| is_kicad_name(s, &names)));
        assert_eq!(seen.iter().filter(|s| is_kicad_name(s, &names)).count(), 2);
        // nothing of KiCad running
        let none = "\"explorer.exe\",\"5000\",\"Console\",\"1\",\"80.000 K\"\r\n\"kicad-cli.exe\",\"5001\",\"Console\",\"1\",\"9.000 K\"\r\n\"kicad.exe.bak\",\"5002\",\"Console\",\"1\",\"1 K\"\r\n";
        assert!(!tasklist_images(none).iter().any(|s| is_kicad_name(s, &names)));
        // no tasks (English, German), a header line in another language, a BOM, garbage
        for empty in [
            "INFO: No tasks are running which match the specified criteria.\r\n",
            "INFORMATION: Es werden keine Aufgaben mit den angegebenen Kriterien ausgeführt.\r\n",
            "\"Abbildname\",\"PID\",\"Sitzungsname\",\"Sitz.-Nr.\",\"Speichernutzung\"\r\n",
            "\"Nom de l'image\",\"PID\",\"Nom de la session\",\"Numéro de session\",\"Utilisation\"\r\n",
            "\"kicad.exe,\"1\"\r\n",
            "",
        ] {
            assert!(tasklist_images(empty).is_empty(), "{empty:?}");
        }
        assert_eq!(tasklist_images("\u{feff}\"pcbnew.exe\",\"77\",\"Console\",\"1\",\"1 K\""), ["pcbnew.exe"]);
        // a name with commas does not shift the PID check
        assert_eq!(csv_fields("\"a,b\",\"7\""), ["a,b", "7"]);
        assert_eq!(csv_fields("x,,y"), ["x", "", "y"]);
    }

    #[test]
    fn ps_output() {
        let names = kicad_names();
        // macOS `ps -x -o comm=`: executable paths, some with blanks
        let mac = "/sbin/launchd\n/usr/libexec/UserEventAgent\n/Applications/KiCad/KiCad.app/Contents/MacOS/kicad\n/Applications/KiCad 9/KiCad.app/Contents/Applications/pcbnew.app/Contents/MacOS/pcbnew\n/System/Library/CoreServices/Finder.app/Contents/MacOS/Finder\n-zsh\n  \n";
        let seen = ps_commands(mac);
        assert_eq!(seen.len(), 6);
        assert_eq!(seen[3], "/Applications/KiCad 9/KiCad.app/Contents/Applications/pcbnew.app/Contents/MacOS/pcbnew");
        assert_eq!(seen.iter().filter(|s| is_kicad_name(s, &names)).count(), 2);
        // case, the CLI, look-alikes, the app bundle folder itself
        assert!(is_kicad_name("/Applications/KiCad/KiCad.app/Contents/MacOS/KiCad", &names));
        for no in ["/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli", "/Applications/KiCad/KiCad.app", "/usr/local/bin/kicadx", "eeschema-helper"] {
            assert!(!is_kicad_name(no, &names), "{no}");
        }
        assert!(!ps_commands("/bin/bash\n/usr/bin/ssh-agent\n").iter().any(|s| is_kicad_name(s, &names)));
        assert!(ps_commands("").is_empty());
    }

    /// A process with the checkout in its command line, on every system
    /// (Linux: /proc, macOS: ps, Windows: the Win32 process list); open files
    /// are looked at on Linux only.
    #[test]
    fn a_process_with_the_checkout_in_its_command_line() {
        let d = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(d.path()).unwrap();
        // Windows: canonicalize gives a \\?\ path, the command line has the plain one
        #[cfg(windows)]
        let dir = PathBuf::from(dir.to_string_lossy().trim_start_matches(r"\\?\").to_string());
        assert!(processes_using(&dir).is_empty());
        let file = dir.join("x.kicad_pro");
        std::fs::write(&file, "{}").unwrap();
        #[cfg(unix)]
        let mut ch = std::process::Command::new("sh").arg("-c").arg("sleep 30; : \"$0\"").arg(&file).spawn().unwrap();
        #[cfg(windows)]
        let mut ch = std::process::Command::new("cmd").arg("/c").arg(format!("ping -n 30 127.0.0.1 >nul & rem {}", file.display())).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        assert!(processes_using(&dir).contains(&ch.id()), "{:?}", processes(&dir));
        // the command line alone: only during the grace period
        assert!(still_running(&dir, true));
        assert!(!still_running(&dir, false));
        // with a KiCad lock file it is a KiCad at work
        std::fs::write(dir.join("~x.kicad_pro.lck"), "{}").unwrap();
        assert!(still_running(&dir, false), "{:?} {} {:?}", processes(&dir), has_lock_files(&dir), ch.try_wait());
        std::fs::remove_file(dir.join("~x.kicad_pro.lck")).unwrap();
        // open files count always (Linux)
        #[cfg(target_os = "linux")]
        {
            let mut holder = std::process::Command::new("sh").arg("-c").arg("exec 3<\"$0\"; sleep 30").arg(dir.join("x.kicad_pro")).spawn().unwrap();
            std::thread::sleep(Duration::from_millis(200));
            assert!(still_running(&dir, false));
            holder.kill().unwrap();
            holder.wait().unwrap();
        }
        ch.kill().unwrap();
        ch.wait().unwrap();
        #[cfg(windows)]
        std::thread::sleep(Duration::from_millis(300));
        assert!(!processes_using(&dir).contains(&ch.id()));
        // a lock file without a KiCad process is left over from a crash
        std::fs::write(dir.join("~x.kicad_pro.lck"), "{}").unwrap();
        assert!(has_lock_files(&dir));
    }

    #[test]
    fn command_lines_naming_a_folder() {
        let dir = if cfg!(windows) { PathBuf::from(r"C:\Users\a\AppData\Local\elager-cli\projects\e.lan\7") } else { PathBuf::from("/home/a/.cache/elager-cli/projects/e.lan/7") };
        let d = dir.to_string_lossy().to_string();
        let lines = vec![
            (10, format!("kicad {d}/N.kicad_pro")),
            (11, format!("kicad \"{d}\"")),
            (12, format!("{d}0/x")),
            (13, format!("vim {d}")),
            (14, "bash".to_string()),
            (std::process::id(), format!("selbst {d}")),
        ];
        assert_eq!(command_lines_with(&lines, &dir), [10, 11, 13]);
        if cfg!(windows) {
            let upper = vec![(20, format!("KICAD.EXE {}", d.to_uppercase().replace('\\', "/")))];
            assert_eq!(command_lines_with(&upper, &dir), [20]);
        }
        let ps = "  501 /Applications/KiCad/KiCad.app/Contents/MacOS/kicad /Users/a/Library/Caches/elager-cli/projects/e.lan/7/N.kicad_pro\n 77 -zsh\nkaputt\n";
        assert_eq!(ps_pid_commands(ps), [(501, "/Applications/KiCad/KiCad.app/Contents/MacOS/kicad /Users/a/Library/Caches/elager-cli/projects/e.lan/7/N.kicad_pro".to_string()), (77, "-zsh".to_string())]);
    }

    /// The process list of this system answers (macOS: ps, Windows: tasklist for
    /// this user) and finds a program by its name.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn a_running_program_is_found_by_name() {
        let names = vec!["elager-kein-solches-programm".to_string()];
        assert_eq!(kicad_running_named(&names), Some(false));
        #[cfg(unix)]
        let (mut ch, name) = (std::process::Command::new("sleep").arg("30").spawn().unwrap(), "sleep");
        #[cfg(windows)]
        let (mut ch, name) = (std::process::Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap(), "ping");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(kicad_running_named(&[name.to_string()]), Some(true));
        ch.kill().unwrap();
        ch.wait().unwrap();
        // the real check answers, too (no KiCad on the build machines)
        assert!(kicad_running_checked().is_some());
    }

    /// The read-only copy: files lose the write permission (Windows: the
    /// read-only attribute), git's folder does not, and the copy can still be deleted.
    #[test]
    fn rescue_only_for_what_would_be_lost_and_discard_of_rescued_copies() {
        let have_git = std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success());
        if !have_git {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        // an empty global configuration (works on every system, unlike /dev/null)
        let cfg = d.path().join("gitconfig");
        std::fs::write(&cfg, "").unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let o = std::process::Command::new("git")
                .current_dir(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@x", "-c", "init.defaultBranch=main"])
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", &cfg)
                .output()
                .unwrap();
            assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        };
        let bare = d.path().join("origin.git");
        std::fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "-q", "--bare"]);
        let p = Paths::below(&d.path().join("home"));
        let copy = checkout_dir(&p, "https://e.lan", 7, None);
        std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
        git(d.path(), &["clone", "-q", bare.to_str().unwrap(), copy.to_str().unwrap()]);
        std::fs::write(copy.join(".gitignore"), "# as ElageR writes it (gitrepo::KICAD_GITIGNORE, excerpt)\n*.lck\n~*.lck\n*.kicad_prl\n*-backups/\nfp-info-cache\n").unwrap();
        std::fs::write(copy.join("N.kicad_pro"), "{}").unwrap();
        git(&copy, &["add", "-A"]);
        git(&copy, &["commit", "-qm", "erst"]);
        git(&copy, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        // what KiCad leaves behind and the .gitignore excludes is never uploaded: nothing to lose
        std::fs::write(copy.join("N.kicad_prl"), "{\"board\": 1}").unwrap();
        std::fs::create_dir_all(copy.join("N-backups")).unwrap();
        std::fs::write(copy.join("N-backups/N-2026.zip"), "z").unwrap();
        std::fs::write(copy.join("fp-info-cache"), "c").unwrap();
        std::fs::write(copy.join("~N.kicad_pro.lck"), "{}").unwrap();
        assert_eq!(would_lose(&copy).unwrap(), Vec::<String>::new());
        assert_eq!(unpushed_commits(&copy).unwrap(), Vec::<String>::new());
        // (a lock file next to a KiCad running elsewhere on this machine would count as "open")
        std::fs::remove_file(copy.join("~N.kicad_pro.lck")).unwrap();
        // an ignored file that is not KiCad's own regenerable output counts: a
        // database, settings, also via .git/info/exclude and a configured
        // core.excludesFile (never trusted to hide anything)
        for f in ["messung.db", "geraet.ini", "export.pdf", "notiz.local"] {
            std::fs::write(copy.join(f), "x").unwrap();
        }
        std::fs::write(copy.join(".git/info/exclude"), "*.local\n").unwrap();
        std::fs::write(d.path().join("excludes"), "*.pdf\n").unwrap();
        git(&copy, &["config", "core.excludesFile", d.path().join("excludes").to_str().unwrap()]);
        let mut lost = would_lose(&copy).unwrap();
        lost.sort();
        assert_eq!(lost, ["export.pdf", "geraet.ini", "messung.db", "notiz.local"]);
        for f in ["messung.db", "geraet.ini", "export.pdf", "notiz.local"] {
            std::fs::remove_file(copy.join(f)).unwrap();
        }
        assert!(regenerable("Board-backups/x.zip") && regenerable("B.kicad_prl") && regenerable("_autosave-B.kicad_sch") && regenerable("B.kicad_pcb-bak"));
        assert!(regenerable("#auto_saved_files#") && regenerable("sub/~B.kicad_sch.lck") && regenerable("fp-info-cache"));
        assert!(regenerable(".history/") && regenerable(".history/a") && regenerable("sub/.history/x"));
        assert!(!regenerable("B.kicad_pcb") && !regenerable("x.ini") && !regenerable("x.history") && !regenerable("x.bak"));
        // KiCad 10's local history: a folder with a repository of its own and a
        // .gitignore – alone nothing to lose, next to a database the copy is kept
        let hist = copy.join(".history");
        std::fs::create_dir_all(&hist).unwrap();
        git(&hist, &["init", "-q"]);
        std::fs::write(hist.join(".gitignore"), "*.lck\n").unwrap();
        std::fs::write(hist.join("N.kicad_sch"), "s").unwrap();
        git(&hist, &["add", "-A"]);
        git(&hist, &["commit", "-qm", "lokale Historie"]);
        assert_eq!(would_lose(&copy).unwrap(), Vec::<String>::new());
        std::fs::write(copy.join(".gitignore"), "*.lck\n~*.lck\n*.kicad_prl\n*-backups/\nfp-info-cache\n.history/\n").unwrap();
        git(&copy, &["commit", "-qam", "history ignoriert"]);
        git(&copy, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
        assert_eq!(would_lose(&copy).unwrap(), Vec::<String>::new(), "also as an ignored folder");
        std::fs::write(copy.join("messung.db"), "x").unwrap();
        assert_eq!(would_lose(&copy).unwrap(), vec!["messung.db".to_string()]);
        std::fs::remove_file(copy.join("messung.db")).unwrap();
        // a file git did not take although nothing ignores it counts, an unpushed commit too
        std::fs::write(copy.join(".notizen"), "privat").unwrap();
        assert_eq!(would_lose(&copy).unwrap(), vec![".notizen".to_string()]);
        std::fs::write(copy.join("N.kicad_pro"), "{\"x\": 1}").unwrap();
        git(&copy, &["commit", "-qam", "lokaler Stand"]);
        let c = unpushed_commits(&copy).unwrap();
        assert!(c.len() == 1 && c[0].ends_with("lokaler Stand"), "{c:?}");
        // a commit on a detached HEAD (on no branch) counts too
        git(&copy, &["checkout", "-q", "--detach"]);
        std::fs::write(copy.join("N.kicad_pro"), "{\"x\": 2}").unwrap();
        git(&copy, &["commit", "-qam", "abgehaengt"]);
        let c = unpushed_commits(&copy).unwrap();
        assert!(c.len() == 2 && c[0].ends_with("abgehaengt"), "{c:?}");

        // rescued: found by project and server, refused with commits unless forced
        let r = rescue(&copy).unwrap();
        assert_eq!(rescued_dirs(&p, "https://e.lan", 7, None), vec![r.clone()]);
        assert!(rescued_dirs(&p, "https://e.lan", 8, None).is_empty() && rescued_dirs(&p, "https://other", 7, None).is_empty());
        // per line: main's rescued copy is not a variant's and the other way round
        assert!(rescued_dirs(&p, "https://e.lan", 7, Some("RPI")).is_empty());
        let rv = r.with_file_name("7@RPI.rescued-20261213-210000");
        std::fs::create_dir_all(&rv).unwrap();
        assert_eq!(rescued_dirs(&p, "https://e.lan", 7, Some("RPI")), vec![rv.clone()]);
        assert_eq!(rescued_dirs(&p, "https://e.lan", 7, Some("rpi")), vec![rv.clone()]);
        assert!(rescued_dirs(&p, "https://e.lan", 7, Some("BPI")).is_empty());
        assert_eq!(rescued_dirs(&p, "https://e.lan", 7, None), vec![r.clone()]);
        assert_eq!(rescued_line(&rv), Some((7, Some("RPI".to_string()))));
        std::fs::remove_dir_all(&rv).unwrap();
        let u = unsaved(&r);
        assert_eq!((u.commits.len(), u.files.clone()), (2, vec![".notizen".to_string()]));
        let e = remove_rescued(&p, &r, false).unwrap_err();
        assert!(format!("{e}").contains("--force"), "{e}");
        assert!(r.exists());
        // never anything that is not a rescued copy below the projects folder
        assert!(remove_rescued(&p, &bare, true).is_err());
        let other = checkout_dir(&p, "https://e.lan", 9, None);
        std::fs::create_dir_all(&other).unwrap();
        assert!(remove_rescued(&p, &other, true).is_err());
        remove_rescued(&p, &r, true).unwrap();
        assert!(!r.exists() && bare.exists() && other.exists());

        // a rescued copy whose only unpushed commit sits on a detached HEAD: --force needed
        let copy = checkout_dir(&p, "https://e.lan", 7, None);
        git(d.path(), &["clone", "-q", bare.to_str().unwrap(), copy.to_str().unwrap()]);
        git(&copy, &["checkout", "-q", "--detach"]);
        std::fs::write(copy.join("N.kicad_pro"), "{\"y\": 1}").unwrap();
        git(&copy, &["commit", "-qam", "nur abgehaengt"]);
        let r = rescue(&copy).unwrap();
        assert!(format!("{}", remove_rescued(&p, &r, false).unwrap_err()).contains("--force"));
        remove_rescued(&p, &r, true).unwrap();
        // an unborn HEAD (empty clone) has nothing to lose in commits
        let empty = d.path().join("empty");
        git(d.path(), &["init", "-q", empty.to_str().unwrap()]);
        assert_eq!(unpushed_commits(&empty).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn read_only_copy_and_its_removal() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        let dir = readonly_dir(&p, "https://e.lan", 7, None);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::create_dir_all(dir.join(".git/objects")).unwrap();
        std::fs::write(dir.join("N.kicad_pro"), "{}").unwrap();
        std::fs::write(dir.join("sub/T.kicad_sch"), "x").unwrap();
        std::fs::write(dir.join(".git/objects/o"), "x").unwrap();
        make_readonly(&dir);
        assert!(std::fs::metadata(dir.join("N.kicad_pro")).unwrap().permissions().readonly());
        assert!(std::fs::metadata(dir.join("sub/T.kicad_sch")).unwrap().permissions().readonly());
        assert!(!std::fs::metadata(dir.join(".git/objects/o")).unwrap().permissions().readonly());
        // git marks its object files read-only on Windows: deleting still works
        let mut perm = std::fs::metadata(dir.join(".git/objects/o")).unwrap().permissions();
        perm.set_readonly(true);
        std::fs::set_permissions(dir.join(".git/objects/o"), perm).unwrap();
        remove_readonly(&p, &dir).unwrap();
        assert!(!dir.exists());
    }
}
