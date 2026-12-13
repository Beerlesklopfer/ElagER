// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The users' own KiCad libraries under version control (server mode only).
//!
//! - The library folder (`[Dateien] Library`, `--library`) is a working checkout
//!   of a bare repository next to it: `/var/lib/elager/library` →
//!   `/var/lib/elager/library.git`. On start ElageR creates what is missing: the
//!   bare repository (branch `main`, non-fast-forward pushes and deletions
//!   refused) and the checkout; files already in the folder become the first
//!   commit (author "ElageR"), except hidden entries and settings/database files
//!   ([`crate::files::sensitive_name`]). Nothing in the folder is deleted or
//!   overwritten. A folder that holds other shared, writable or protected folders
//!   is refused ([`check_location`]).
//! - `/git/library.git` serves the bare repository over git's smart HTTP
//!   protocol through `git http-backend`, with ElageR's own authentication (like
//!   `/dav`: HTTP Basic with an ElageR user, session, token). Reading needs a
//!   login, pushing the right `projekte`. Only the smart-HTTP endpoints are
//!   passed on (`info/refs?service=…`, `git-upload-pack`, `git-receive-pack`):
//!   no other path, no dumb HTTP, nothing outside the repository. git runs in a
//!   process group of its own, killed as a whole on timeout, oversize or when the
//!   client goes away.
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
use crate::auth::{Peer, Right};
use crate::dav::text;
use crate::gitrepo::{run_env, Out, TIMEOUT, TIMEOUT_LONG};
use anyhow::{bail, Result};
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use serde::Serialize;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

/// URL path of the repository.
pub const URL_PATH: &str = "/git/library.git";
/// Largest request body (a push with all 3D models of a library).
pub const BODY_MAX: u64 = 512 * 1024 * 1024;
/// Longest one `git http-backend` call may run (clone of a big library over a slow line).
const BACKEND_TIMEOUT: Duration = Duration::from_secs(3600);
/// After the response is done or the client is gone, git gets this long to exit.
const GRACE: Duration = Duration::from_secs(2);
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

/// Environment of every git call here: no system or global configuration.
fn isolated() -> [(&'static str, &'static OsStr); 2] {
    [("GIT_CONFIG_NOSYSTEM", OsStr::new("1")), ("GIT_CONFIG_GLOBAL", OsStr::new(crate::gitrepo::NO_HOOKS))]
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

/// A path of the folder that is never imported: hidden components (`.ssh/…`,
/// `.env`; `.gitignore`/`.gitattributes` excepted) and settings/database files.
fn withheld(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    parts.iter().any(|c| c.starts_with('.') && !matches!(*c, ".gitignore" | ".gitattributes"))
        || parts.iter().any(|n| crate::files::sensitive_name(n))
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
                let listed = must(&checkout, &["ls-files", "-z"], None, TIMEOUT_LONG).await?;
                let skip: Vec<String> =
                    listed.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()).map(|p| String::from_utf8_lossy(p).into_owned()).filter(|p| withheld(p)).collect();
                for chunk in skip.chunks(200) {
                    let mut args = vec!["--literal-pathspecs", "rm", "-q", "--cached", "--ignore-unmatch", "--"];
                    args.extend(chunk.iter().map(String::as_str));
                    must(&checkout, &args, None, TIMEOUT_LONG).await?;
                }
                if !skip.is_empty() {
                    tracing::info!("Bibliothek: {} versteckte bzw. Einstellungs-/Datenbankdateien nicht übernommen (bleiben im Ordner)", skip.len());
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
async fn clear_stale_lock(checkout: &Path) {
    let lock = checkout.join(".git").join("index.lock");
    let Ok(meta) = tokio::fs::metadata(&lock).await else { return };
    if meta.modified().ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > STALE_LOCK) {
        match tokio::fs::remove_file(&lock).await {
            Ok(()) => tracing::warn!("Bibliothek: veraltete Sperrdatei {} entfernt", lock.display()),
            Err(e) => tracing::error!("Bibliothek: veraltete Sperrdatei {} lässt sich nicht entfernen: {e}", lock.display()),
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

/// What a request asks git for.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Service {
    UploadPack,
    ReceivePack,
}

/// Checks path, method and query: only git's smart-HTTP endpoints, the query
/// exactly as git sends it. Returns the path below the repository (for
/// PATH_INFO), the canonical query for git and the service.
fn endpoint(method: &Method, path: &str, query: Option<&str>) -> Option<(&'static str, &'static str, Service)> {
    let rest = path.strip_prefix(URL_PATH)?;
    let query = query.unwrap_or("");
    match (method.as_str(), rest, query) {
        ("GET", "/info/refs", "service=git-upload-pack") => Some(("/info/refs", "service=git-upload-pack", Service::UploadPack)),
        ("GET", "/info/refs", "service=git-receive-pack") => Some(("/info/refs", "service=git-receive-pack", Service::ReceivePack)),
        ("POST", "/git-upload-pack", "") => Some(("/git-upload-pack", "", Service::UploadPack)),
        ("POST", "/git-receive-pack", "") => Some(("/git-receive-pack", "", Service::ReceivePack)),
        _ => None,
    }
}

/// Every request below `/git`.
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
    if !crate::api::origin_allowed(req.headers(), st.loopback_only) {
        return text(StatusCode::FORBIDDEN, "Zugriff von fremder Herkunft (Host/Origin) abgelehnt");
    }
    if push && req.headers().contains_key(header::ORIGIN) && !crate::api::same_origin(req.headers()) {
        return text(StatusCode::FORBIDDEN, "Änderung von fremder Herkunft (Origin) abgelehnt");
    }
    let peer = req.extensions().get::<ConnectInfo<Peer>>().map(|c| c.0 .0);
    let user = match crate::dav::authorize(&st, req.headers(), peer).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    if user.via == "open" {
        return text(
            StatusCode::FORBIDDEN,
            "Die Bibliothek gibt es nur mit Anmeldung: auf diesem Server gibt es noch keine ElageR-Benutzer (elager user add <name> --role entwickler)",
        );
    }
    if push && !user.write {
        return text(StatusCode::FORBIDDEN, &format!("Keine Berechtigung: zum Hochladen in die Bibliothek fehlt das Recht „{}“", Right::Projekte.label()));
    }
    if push && user.via == "session" && !req.headers().contains_key(header::ORIGIN) {
        return text(StatusCode::FORBIDDEN, "Änderung ohne passende Herkunft (Origin) abgelehnt");
    }
    // a chunked body has no length, whatever Content-Length says
    let declared = if req.headers().contains_key(header::TRANSFER_ENCODING) {
        None
    } else {
        req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok())
    };
    if declared.is_some_and(|n| n > lib.body_max) {
        return too_big(&lib);
    }
    let ip = crate::auth::client_ip(&st.auth, req.headers(), peer);
    match backend(&lib, req, sub, query, declared, &user.name, &ip, push).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("Bibliothek (git http-backend): {e:#}");
            text(StatusCode::INTERNAL_SERVER_ERROR, &format!("Git-Fehler: {e}"))
        }
    }
}

fn too_big(lib: &Library) -> Response {
    text(StatusCode::PAYLOAD_TOO_LARGE, &format!("Anfrage zu groß (höchstens {} MiB)", lib.body_max / 1024 / 1024))
}

/// Why git was stopped.
const KILLED_TIMEOUT: u8 = 1;
const KILLED_TOO_BIG: u8 = 2;

/// Kills git http-backend and everything it started (its process group).
fn kill_group(child: &mut tokio::process::Child, pgid: Option<u32>) {
    #[cfg(unix)]
    if let Some(p) = pgid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 1) {
        // SAFETY: plain syscall; the group was created for this child (process_group(0))
        unsafe {
            libc::killpg(p, libc::SIGKILL);
        }
    }
    #[cfg(not(unix))]
    let _ = pgid;
    let _ = child.start_kill();
}

/// Runs `git http-backend` for one request (CGI) and turns its output into the response.
#[allow(clippy::too_many_arguments)]
async fn backend(lib: &Library, req: Request, sub: &str, query: &str, declared: Option<u64>, user: &str, ip: &str, push: bool) -> Result<Response> {
    let root = lib.bare.parent().unwrap_or(Path::new("/"));
    let repo = lib.bare.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (parts, body) = req.into_parts();
    let hv = |n: HeaderName| parts.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let mut cmd = tokio::process::Command::new(crate::gitrepo::program());
    cmd.arg("http-backend")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .envs(isolated())
        .env("GIT_PROJECT_ROOT", root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("GIT_HTTP_MAX_REQUEST_BUFFER", "10M")
        .env("PATH_INFO", format!("/{repo}{sub}"))
        .env("QUERY_STRING", query)
        .env("REQUEST_METHOD", parts.method.as_str())
        .env("REMOTE_USER", user)
        .env("REMOTE_ADDR", ip)
        .env("GIT_COMMITTER_NAME", user)
        .env("GIT_COMMITTER_EMAIL", format!("{user}@elager"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        // no hooks, whatever lands in the repository
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", crate::gitrepo::NO_HOOKS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // its own process group: upload-pack/receive-pack die with it
    #[cfg(unix)]
    cmd.process_group(0);
    if let Some(ct) = hv(header::CONTENT_TYPE) {
        cmd.env("CONTENT_TYPE", ct);
    }
    match declared {
        Some(n) => cmd.env("CONTENT_LENGTH", n.to_string()),
        None => cmd.env_remove("CONTENT_LENGTH"),
    };
    // git inflates a gzip request body itself
    if let Some(enc) = hv(header::CONTENT_ENCODING) {
        cmd.env("HTTP_CONTENT_ENCODING", enc);
    }
    if let Some(p) = hv(HeaderName::from_static("git-protocol")) {
        cmd.env("HTTP_GIT_PROTOCOL", p);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!("git nicht gefunden (Git installieren oder ELAGER_GIT auf das Programm setzen)"),
        Err(e) => bail!("git http-backend konnte nicht gestartet werden: {e}"),
    };
    let pgid = child.id();
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        kill_group(&mut child, pgid);
        bail!("git http-backend ohne Ein-/Ausgabe");
    };
    // why git was killed (0: it was not)
    let killed = Arc::new(AtomicU8::new(0));
    // request body → stdin, with the size limit
    let body_max = lib.body_max;
    let (big_tx, big_rx) = tokio::sync::oneshot::channel::<()>();
    let mut body = body.into_data_stream();
    let feeder = tokio::spawn(async move {
        let mut n: u64 = 0;
        while let Some(chunk) = body.next().await {
            let Ok(chunk) = chunk else { return false };
            n += chunk.len() as u64;
            if n > body_max {
                let _ = big_tx.send(());
                return false;
            }
            if stdin.write_all(&chunk).await.is_err() {
                return false;
            }
        }
        let _ = stdin.shutdown().await;
        true
    });
    let feeder_abort = feeder.abort_handle();
    let errlog = tokio::spawn(async move {
        let mut s = String::new();
        let _ = (&mut stderr).take(64 * 1024).read_to_string(&mut s).await;
        s
    });
    // The process group with one deadline over everything (headers, body, the
    // streamed response); killed as well when the body is too big or when the
    // response is dropped (client gone) and git does not end by itself.
    let (cancel_tx, cancel_rx) = tokio::sync::oneshot::channel::<()>();
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<bool>();
    let deadline = lib.timeout;
    let k = killed.clone();
    tokio::spawn(async move {
        let sleep = tokio::time::sleep(deadline);
        tokio::pin!(sleep);
        let mut big_rx = big_rx;
        let mut cancel_rx = cancel_rx;
        let mut big_open = true;
        let ok = loop {
            tokio::select! {
                s = child.wait() => {
                    let ok = s.is_ok_and(|s| s.success());
                    if !ok {
                        // leftovers of a failed http-backend
                        kill_group(&mut child, pgid);
                    }
                    break ok;
                }
                _ = &mut sleep => {
                    tracing::warn!("Bibliothek: git http-backend nach {} s abgebrochen", deadline.as_secs());
                    k.store(KILLED_TIMEOUT, Ordering::SeqCst);
                    kill_group(&mut child, pgid);
                    break false;
                }
                r = &mut big_rx, if big_open => {
                    if r.is_ok() {
                        k.store(KILLED_TOO_BIG, Ordering::SeqCst);
                        kill_group(&mut child, pgid);
                        break false;
                    }
                    // the feeder ended normally
                    big_open = false;
                }
                _ = &mut cancel_rx => {
                    // response done or client gone: a short grace, then the whole group goes
                    match tokio::time::timeout(GRACE, child.wait()).await {
                        Ok(s) => break s.is_ok_and(|s| s.success()),
                        Err(_) => {
                            kill_group(&mut child, pgid);
                            break false;
                        }
                    }
                }
            }
        };
        feeder_abort.abort();
        let _ = child.wait().await;
        let _ = done_tx.send(ok);
    });
    // dropping this (end of the response, or the request future dropped) cancels
    let guard = cancel_tx;
    // CGI headers
    let mut out = tokio::io::BufReader::new(stdout);
    let mut status = StatusCode::OK;
    let mut headers: Vec<(HeaderName, HeaderValue)> = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = out.read_line(&mut line).await?;
        if n == 0 {
            let _ = done_rx.await;
            match killed.load(Ordering::SeqCst) {
                KILLED_TOO_BIG => return Ok(too_big(lib)),
                KILLED_TIMEOUT => return Ok(text(StatusCode::GATEWAY_TIMEOUT, "Git hat zu lange gebraucht – abgebrochen")),
                _ => {}
            }
            let err = errlog.await.unwrap_or_default();
            bail!("git http-backend ohne Antwort: {}", err.trim());
        }
        let l = line.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            break;
        }
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if k.eq_ignore_ascii_case("status") {
            if let Some(code) = v.split_whitespace().next().and_then(|c| c.parse::<u16>().ok()).and_then(|c| StatusCode::from_u16(c).ok()) {
                status = code;
            }
        } else if let (Ok(k), Ok(v)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
            headers.push((k, v));
        }
    }
    let mut resp = if push && status == StatusCode::OK && sub == "/git-receive-pack" {
        // a push: the status report is small – read it all, update the checkout, then answer
        // (http-backend sends its headers before it reads the body, so a too big or too
        // slow push only shows here)
        let mut rest = Vec::new();
        let _ = out.read_to_end(&mut rest).await;
        let ok = done_rx.await.unwrap_or(false);
        let fed = feeder.await.unwrap_or(false);
        drop(guard);
        let err = errlog.await.unwrap_or_default();
        match killed.load(Ordering::SeqCst) {
            KILLED_TOO_BIG => {
                tracing::warn!("Bibliothek: Push von {user} ({ip}) zu groß – abgebrochen");
                return Ok(too_big(lib));
            }
            KILLED_TIMEOUT => {
                tracing::warn!("Bibliothek: Push von {user} ({ip}) dauerte zu lange – abgebrochen");
                return Ok(text(StatusCode::GATEWAY_TIMEOUT, "Git hat zu lange gebraucht – abgebrochen"));
            }
            _ => {}
        }
        if !err.trim().is_empty() {
            tracing::warn!("Bibliothek: git receive-pack ({user}): {}", err.trim());
        }
        if ok && fed {
            match update_checkout(lib).await {
                Ok(head) if !head.is_empty() => tracing::info!("Bibliothek: Push von {user} ({ip}) angenommen, Arbeitskopie auf {}", &head[..head.len().min(12)]),
                Ok(_) => tracing::info!("Bibliothek: Push von {user} ({ip}) angenommen"),
                // logged as error by refresh, visible in library_status
                Err(_) => {}
            }
        }
        Response::new(Body::from(rest))
    } else {
        tokio::spawn(async move {
            let _ = feeder.await;
            let _ = done_rx.await;
            let err = errlog.await.unwrap_or_default();
            if !err.trim().is_empty() {
                tracing::debug!("Bibliothek: git http-backend: {}", err.trim());
            }
        });
        // the stream owns the guard: dropping the response stops git
        let stream = tokio_util::io::ReaderStream::new(out).map(move |chunk| {
            let _ = &guard;
            chunk
        });
        Response::new(Body::from_stream(stream))
    };
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    for (k, v) in headers {
        h.append(k, v);
    }
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    Ok(resp)
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod tests;
