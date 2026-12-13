// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The users' own KiCad libraries under version control (server mode only).
//!
//! - The library folder (`[Dateien] Library`, `--library`) is a working checkout
//!   of a bare repository next to it: `/var/lib/elager/library` →
//!   `/var/lib/elager/library.git`. On start ElageR creates what is missing: the
//!   bare repository (branch `main`, non-fast-forward pushes and deletions
//!   refused) and the checkout; files already in the folder become the first
//!   commit (author "ElageR"), except hidden entries, lock and backup files and
//!   settings/database files ([`crate::gitrepo::withheld_import`]). Nothing in the folder is deleted or
//!   overwritten. A folder that holds other shared, writable or protected folders
//!   is refused ([`check_location`]).
//! - `/git/library.git` serves the bare repository over git's smart HTTP
//!   protocol through `git http-backend` ([`crate::githttp`]: ElageR's own
//!   authentication like `/dav`, only the smart-HTTP endpoints, a process group
//!   killed as a whole on timeout, oversize or when the client goes away).
//!   Reading needs a login, pushing the right `projekte`.
//! - After every push the checkout is fast-forwarded, so kicad-cli and WebDAV see
//!   the current state ([`Library::status`] says whether that worked). KiCad finds
//!   it as `${ELAGER_LIB}` ([`checkout_dir`]).
//! - Every git call of this module ignores the system and global git
//!   configuration (`GIT_CONFIG_NOSYSTEM`, `GIT_CONFIG_GLOBAL`): the repositories
//!   are ElageR's own, and nothing configured for people (aliases, hooks paths,
//!   default branch, credential helpers) should change what happens to them.
//! - In local mode (loopback server without proxy) nothing of this is set up and
//!   `/git/…` answers 404.

use crate::api::Shared;
use crate::dav::text;
use crate::githttp::{isolated, Service};
use crate::gitrepo::{run_env, Out, TIMEOUT, TIMEOUT_LONG};
use anyhow::{bail, Result};
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::Response;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// URL path of the repository.
pub const URL_PATH: &str = "/git/library.git";
/// Largest request body (a push with all 3D models of a library).
pub const BODY_MAX: u64 = 512 * 1024 * 1024;
/// Longest one `git http-backend` call may run (clone of a big library over a slow line).
pub const BACKEND_TIMEOUT: Duration = Duration::from_secs(3600);
/// An `index.lock` older than this in the checkout is left over from an aborted update.
const STALE_LOCK: Duration = Duration::from_secs(300);
/// Name of the bare repository in the checkout's remotes.
const REMOTE: &str = "elager";
/// Identity of the commits ElageR makes itself (import of existing files).
const ELAGER_ID: (&str, &str) = ("ElageR", "elager@localhost");

/// State of the server checkout after the last update.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    /// "ok": at `main` of the repository; "behind": the last update failed
    pub state: &'static str,
    /// commit of the checkout (after the last successful update)
    pub head: Option<String>,
    /// why the last update failed
    pub error: Option<String>,
    /// time of the last update attempt (RFC 3339)
    pub checked: String,
}

/// The library: bare repository and the server's working checkout.
#[derive(Debug, Clone)]
pub struct Library {
    /// canonical library folder (working checkout, `${ELAGER_LIB}`)
    pub checkout: PathBuf,
    /// bare repository served at [`URL_PATH`]
    pub bare: PathBuf,
    /// longest one git call over HTTP may run ([`BACKEND_TIMEOUT`])
    pub timeout: Duration,
    /// largest request body ([`BODY_MAX`])
    pub body_max: u64,
    status: Arc<std::sync::Mutex<Status>>,
}

impl Library {
    /// State of the checkout after the last update.
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}

static CHECKOUT: OnceLock<PathBuf> = OnceLock::new();

/// Library checkout of this server (`${ELAGER_LIB}` for KiCad), once set up.
pub fn checkout_dir() -> Option<&'static Path> {
    CHECKOUT.get().map(PathBuf::as_path)
}

/// Remembers the checkout for [`checkout_dir`] (once per process).
pub fn set_checkout_dir(dir: &Path) {
    let _ = CHECKOUT.set(dir.to_path_buf());
}

/// Bare repository belonging to a library folder: `<parent>/<name>.git`.
pub fn bare_for(checkout: &Path) -> Option<PathBuf> {
    let name = checkout.file_name()?.to_string_lossy().into_owned();
    Some(checkout.parent()?.join(format!("{name}.git")))
}

fn id() -> (String, String) {
    (ELAGER_ID.0.to_string(), ELAGER_ID.1.to_string())
}

async fn run(dir: &Path, args: &[&str], identity: Option<&(String, String)>, timeout: Duration) -> Result<Out> {
    run_env(dir, args, identity, timeout, &isolated()).await
}

async fn must(dir: &Path, args: &[&str], identity: Option<&(String, String)>, timeout: Duration) -> Result<Out> {
    let o = run(dir, args, identity, timeout).await?;
    if !o.ok {
        bail!("git {}: {}", args.iter().find(|a| !a.starts_with('-')).unwrap_or(&""), o.reason());
    }
    Ok(o)
}

// ---------------------------------------------------------------- location

/// Folders the library must stay clear of (all canonical where they exist).
#[derive(Debug, Default)]
pub struct Forbidden {
    /// document roots (`DocRoot`): the library may be one of them, never hold one
    pub doc_roots: Vec<PathBuf>,
    /// project folder storage (`ProjektRoot`)
    pub project_root: Option<PathBuf>,
    /// folders WebDAV writes below (`DavSchreibbar`)
    pub dav_writable: Vec<PathBuf>,
    /// HOME, configuration and database folders: never the library or inside it
    pub protected: Vec<PathBuf>,
}

/// Canonical path, or the absolute one for a path that does not exist (yet).
fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()))
}

/// Refuses a library folder whose import or clone would hand out more than the
/// libraries: one that holds another shared folder, the project storage, a
/// WebDAV-writable folder (or lies in one), HOME or a configuration/database folder.
pub fn check_location(dir: &Path, f: &Forbidden) -> std::result::Result<(), String> {
    let lib = canon(dir);
    let shown = dir.display();
    let holds = |p: &Path| p.starts_with(&lib);
    if lib.parent().is_none() {
        return Err(format!("Bibliothek {shown}: das Wurzelverzeichnis ist kein Bibliotheksordner"));
    }
    for r in &f.doc_roots {
        let r = canon(r);
        if r != lib && holds(&r) {
            return Err(format!("Bibliothek {shown} enthält den freigegebenen Ordner {} – einen eigenen Unterordner wählen", r.display()));
        }
    }
    if let Some(p) = &f.project_root {
        let p = canon(p);
        if holds(&p) || lib.starts_with(&p) {
            return Err(format!("Bibliothek {shown} überschneidet sich mit der Projektordner-Ablage {}", p.display()));
        }
    }
    for d in &f.dav_writable {
        let d = canon(d);
        if holds(&d) || lib.starts_with(&d) {
            return Err(format!("Bibliothek {shown} überschneidet sich mit dem über WebDAV beschreibbaren Ordner {}", d.display()));
        }
    }
    for p in &f.protected {
        let p = canon(p);
        if holds(&p) {
            return Err(format!("Bibliothek {shown} enthält {} (Heimat-, Einstellungs- oder Datenbankordner)", p.display()));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- setup

/// Serialises everything that changes the checkout (setup, update after a push).
static CHECKOUT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Creates what is missing (folder, bare repository, checkout) and brings the
/// checkout up to date. Never deletes or overwrites files in the folder.
/// The caller checks the location first ([`check_location`]).
pub async fn setup(dir: &Path) -> Result<Library> {
    let _g = CHECKOUT_LOCK.lock().await;
    if !dir.exists() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o750);
        b.create(dir).map_err(|e| anyhow::anyhow!("Bibliotheksordner {} lässt sich nicht anlegen: {e}", dir.display()))?;
    }
    let checkout = std::fs::canonicalize(dir)?;
    if !checkout.is_dir() {
        bail!("Bibliothek {} ist kein Ordner", dir.display());
    }
    let Some(bare) = bare_for(&checkout) else { bail!("Bibliothek {}: kein Oberordner für das Repository", dir.display()) };
    let parent = bare.parent().unwrap_or(Path::new("/")).to_path_buf();
    // the bare repository
    if !bare.exists() {
        let b = bare.to_string_lossy().into_owned();
        must(&parent, &["init", "-q", "--bare", "-b", "main", &b], None, TIMEOUT).await?;
        tracing::info!("Bibliothek: Repository {} angelegt", bare.display());
    } else {
        let o = run(&bare, &["rev-parse", "--is-bare-repository"], None, TIMEOUT).await?;
        if !o.ok || o.text() != "true" {
            bail!("{} ist kein (bares) Git-Repository – bitte von Hand prüfen", bare.display());
        }
    }
    let max_input = BODY_MAX.to_string();
    for (k, v) in [
        ("receive.denyNonFastForwards", "true"),
        ("receive.denyDeletes", "true"),
        ("receive.fsckObjects", "true"),
        ("receive.maxInputSize", max_input.as_str()),
        ("http.receivepack", "true"),
        ("http.uploadpack", "true"),
        // who pushed what: the reflog keeps the committer set from the login
        ("core.logAllRefUpdates", "true"),
    ] {
        must(&bare, &["config", k, v], None, TIMEOUT).await?;
    }
    let bare_s = bare.to_string_lossy().into_owned();
    let bare_main = run(&bare, &["rev-parse", "-q", "--verify", "refs/heads/main"], None, TIMEOUT).await?.ok;
    // the checkout
    if tokio::fs::symlink_metadata(checkout.join(".git")).await.is_err() {
        let wrote_gi = !bare_main && !checkout.join(".gitignore").exists();
        let done = async {
            must(&checkout, &["init", "-q", "-b", "main"], None, TIMEOUT).await?;
            // a pushed symlink must not point the server's checkout elsewhere
            must(&checkout, &["config", "core.symlinks", "false"], None, TIMEOUT).await?;
            must(&checkout, &["remote", "add", REMOTE, &bare_s], None, TIMEOUT).await?;
            if bare_main {
                // the repository has history: take it without touching the files there
                must(&checkout, &["fetch", "-q", REMOTE], None, TIMEOUT_LONG).await?;
                must(&checkout, &["reset", "-q", "--mixed", &format!("{REMOTE}/main")], None, TIMEOUT_LONG).await?;
                // only files that are missing (existing ones stay as they are)
                let _ = run(&checkout, &["checkout-index", "-a"], None, TIMEOUT_LONG).await?;
            } else {
                if wrote_gi {
                    tokio::fs::write(checkout.join(".gitignore"), crate::gitrepo::KICAD_GITIGNORE).await?;
                }
                must(&checkout, &["add", "-A"], None, TIMEOUT_LONG).await?;
                // never hand out hidden entries and settings/database files to every login
                let skipped = crate::gitrepo::unstage_withheld(&checkout, &isolated()).await?;
                if skipped > 0 {
                    tracing::info!("Bibliothek: {skipped} versteckte, Sperr-/Sicherungs- bzw. Einstellungs-/Datenbankdateien nicht übernommen (bleiben im Ordner)");
                }
                must(&checkout, &["commit", "-q", "--allow-empty", "-m", "Bibliothek übernommen (ElageR)"], Some(&id()), TIMEOUT_LONG).await?;
                must(&checkout, &["push", "-q", REMOTE, "main:main"], None, TIMEOUT_LONG).await?;
            }
            must(&checkout, &["branch", "-q", "--set-upstream-to", &format!("{REMOTE}/main"), "main"], None, TIMEOUT).await?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        if let Err(e) = done {
            // leave the folder as it was: a half-made checkout blocks the next start
            let _ = tokio::fs::remove_dir_all(checkout.join(".git")).await;
            if wrote_gi {
                let _ = tokio::fs::remove_file(checkout.join(".gitignore")).await;
            }
            return Err(e);
        }
        tracing::info!("Bibliothek: Arbeitskopie {} eingerichtet", checkout.display());
    } else {
        let top = run(&checkout, &["rev-parse", "--show-toplevel"], None, TIMEOUT).await?;
        if !top.ok || !crate::gitrepo::same_dir(Path::new(&top.text()), &checkout) {
            bail!("{} enthält .git, ist aber kein eigenes Git-Repository – bitte von Hand prüfen", checkout.display());
        }
        must(&checkout, &["config", "core.symlinks", "false"], None, TIMEOUT).await?;
        let url = run(&checkout, &["remote", "get-url", REMOTE], None, TIMEOUT).await?;
        if !url.ok {
            must(&checkout, &["remote", "add", REMOTE, &bare_s], None, TIMEOUT).await?;
        } else if url.text() != bare_s {
            must(&checkout, &["remote", "set-url", REMOTE, &bare_s], None, TIMEOUT).await?;
        }
        if !bare_main && run(&checkout, &["rev-parse", "-q", "--verify", "HEAD"], None, TIMEOUT).await?.ok {
            must(&checkout, &["push", "-q", REMOTE, "HEAD:refs/heads/main"], None, TIMEOUT_LONG).await?;
        }
    }
    let status = Status { state: "ok", head: None, error: None, checked: now() };
    let lib = Library { checkout, bare, timeout: BACKEND_TIMEOUT, body_max: BODY_MAX, status: Arc::new(std::sync::Mutex::new(status)) };
    let _ = refresh(&lib).await;
    Ok(lib)
}

fn now() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// Removes an `index.lock` left over from an update that was aborted (crash, kill).
pub(crate) async fn clear_stale_lock(checkout: &Path) {
    let lock = checkout.join(".git").join("index.lock");
    let Ok(meta) = tokio::fs::metadata(&lock).await else { return };
    if meta.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE_LOCK) {
        match tokio::fs::remove_file(&lock).await {
            Ok(()) => tracing::warn!("Veraltete Git-Sperrdatei {} entfernt", lock.display()),
            Err(e) => tracing::error!("Veraltete Git-Sperrdatei {} lässt sich nicht entfernen: {e}", lock.display()),
        }
    }
}

/// Fast-forwards the checkout to `main` of the bare repository; returns the new HEAD.
async fn fast_forward(lib: &Library) -> Result<String> {
    clear_stale_lock(&lib.checkout).await;
    must(&lib.checkout, &["fetch", "-q", REMOTE], None, TIMEOUT_LONG).await?;
    let target = format!("{REMOTE}/main");
    if !run(&lib.checkout, &["rev-parse", "-q", "--verify", &target], None, TIMEOUT).await?.ok {
        return Ok(String::new());
    }
    let o = run(&lib.checkout, &["merge", "-q", "--ff-only", &target], None, TIMEOUT_LONG).await?;
    if !o.ok {
        bail!("Änderungen im Bibliotheksordner stehen dem neuen Stand im Weg ({})", o.reason());
    }
    Ok(must(&lib.checkout, &["rev-parse", "HEAD"], None, TIMEOUT).await?.text())
}

/// [`fast_forward`] and record the outcome in the status (a failure is logged as error).
async fn refresh(lib: &Library) -> Result<String> {
    let r = fast_forward(lib).await;
    let mut st = lib.status.lock().unwrap();
    st.checked = now();
    match &r {
        Ok(head) => {
            st.state = "ok";
            st.error = None;
            if !head.is_empty() {
                st.head = Some(head.clone());
            }
        }
        Err(e) => {
            tracing::error!("Bibliothek: Arbeitskopie {} nicht aktualisiert, sie bleibt auf dem alten Stand: {e:#}", lib.checkout.display());
            st.state = "behind";
            st.error = Some(format!("{e:#}"));
        }
    }
    r
}

/// Updates the checkout after a push. Runs as a task of its own: a client that
/// goes away meanwhile does not cut the update short (no half merge, no stale lock).
pub async fn update_checkout(lib: &Library) -> Result<String> {
    let lib = lib.clone();
    tokio::spawn(async move {
        let _g = CHECKOUT_LOCK.lock().await;
        refresh(&lib).await
    })
    .await
    .map_err(|e| anyhow::anyhow!("Aktualisierung abgebrochen: {e}"))?
}

// ---------------------------------------------------------------- smart HTTP

/// Checks path, method and query of a library request ([`crate::githttp::endpoint`]).
fn endpoint(method: &Method, path: &str, query: Option<&str>) -> Option<(&'static str, &'static str, Service)> {
    crate::githttp::endpoint(method, path.strip_prefix(URL_PATH)?, query)
}

/// Every request below `/git/library.git`.
pub async fn handle(State(st): State<Shared>, req: Request) -> Response {
    let Some(lib) = st.files.library.clone() else {
        return text(StatusCode::NOT_FOUND, "Kein Bibliotheks-Repository auf diesem Server ([Dateien] Library, nur im Serverbetrieb)");
    };
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let Some((sub, query, service)) = endpoint(&method, &path, req.uri().query()) else {
        return text(StatusCode::NOT_FOUND, "Nicht gefunden (nur Git über Smart-HTTP)");
    };
    let push = service == Service::ReceivePack;
    let caller = match crate::githttp::prelude(&st, &req, push, "in die Bibliothek", lib.body_max).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let target = crate::githttp::Target {
        label: "Bibliothek".into(),
        root: lib.bare.parent().unwrap_or(Path::new("/")).to_path_buf(),
        repo: {
            let mut r = std::ffi::OsString::from("/");
            r.push(lib.bare.file_name().unwrap_or_default());
            r
        },
        timeout: lib.timeout,
        body_max: lib.body_max,
        config: Vec::new(),
    };
    let (user, ip) = (caller.user.name.clone(), caller.ip.clone());
    let after: crate::githttp::AfterPush = Box::new(move |report| {
        Box::pin(async move {
            match update_checkout(&lib).await {
                Ok(head) if !head.is_empty() => tracing::info!("Bibliothek: Push von {user} ({ip}) angenommen, Arbeitskopie auf {}", &head[..head.len().min(12)]),
                Ok(_) => tracing::info!("Bibliothek: Push von {user} ({ip}) angenommen"),
                // logged as error by refresh, visible in library_status
                Err(_) => {}
            }
            report
        })
    });
    match crate::githttp::backend(&target, req, sub, query, &caller, push, Some(after)).await {
        Ok(r) => r,
        Err(e) => crate::githttp::failed("Bibliothek", e),
    }
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod tests;
