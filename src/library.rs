// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The users' own KiCad libraries under version control (server mode only).
//!
//! - The library folder (`[Dateien] Library`, `--library`) is a working checkout
//!   of a bare repository next to it: `/var/lib/elager/library` →
//!   `/var/lib/elager/library.git`. On start ElageR creates what is missing: the
//!   bare repository (branch `main`, non-fast-forward pushes and deletions
//!   refused) and the checkout; files already in the folder become the first
//!   commit (author "ElageR"). Nothing in the folder is deleted or overwritten.
//! - `/git/library.git` serves the bare repository over git's smart HTTP
//!   protocol through `git http-backend`, with ElageR's own authentication (like
//!   `/dav`: HTTP Basic with an ElageR user, session, token). Reading needs a
//!   login, pushing the right `projekte`. Only the smart-HTTP endpoints are
//!   passed on (`info/refs?service=…`, `git-upload-pack`, `git-receive-pack`):
//!   no other path, no dumb HTTP, nothing outside the repository.
//! - After every push the checkout is fast-forwarded, so kicad-cli and WebDAV see
//!   the current state. KiCad finds it as `${ELAGER_LIB}` ([`checkout_dir`]).
//! - In local mode (loopback server without proxy) nothing of this is set up and
//!   `/git/…` answers 404.

use crate::api::Shared;
use crate::auth::{Peer, Right};
use crate::dav::text;
use crate::gitrepo::{must_t, run_t, TIMEOUT, TIMEOUT_LONG};
use anyhow::{bail, Result};
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

/// URL path of the repository.
pub const URL_PATH: &str = "/git/library.git";
/// Largest request body (a push with all 3D models of a library).
pub const BODY_MAX: u64 = 512 * 1024 * 1024;
/// Longest one `git http-backend` call may run (clone of a big library over a slow line).
const BACKEND_TIMEOUT: Duration = Duration::from_secs(3600);
/// Name of the bare repository in the checkout's remotes.
const REMOTE: &str = "elager";
/// Identity of the commits ElageR makes itself (import of existing files).
const ELAGER_ID: (&str, &str) = ("ElageR", "elager@localhost");

/// The library: bare repository and the server's working checkout.
#[derive(Debug, Clone)]
pub struct Library {
    /// canonical library folder (working checkout, `${ELAGER_LIB}`)
    pub checkout: PathBuf,
    /// bare repository served at [`URL_PATH`]
    pub bare: PathBuf,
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

/// Serialises everything that changes the checkout (setup, update after a push).
static CHECKOUT_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Creates what is missing (folder, bare repository, checkout) and brings the
/// checkout up to date. Never deletes or overwrites files in the folder.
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
        must_t(&parent, &["init", "-q", "--bare", "-b", "main", &b], None, TIMEOUT).await?;
        tracing::info!("Bibliothek: Repository {} angelegt", bare.display());
    } else {
        let o = run_t(&bare, &["rev-parse", "--is-bare-repository"], None, TIMEOUT).await?;
        if !o.ok || o.text() != "true" {
            bail!("{} ist kein (bares) Git-Repository – bitte von Hand prüfen", bare.display());
        }
    }
    for (k, v) in [
        ("receive.denyNonFastForwards", "true"),
        ("receive.denyDeletes", "true"),
        ("receive.fsckObjects", "true"),
        ("http.receivepack", "true"),
        ("http.uploadpack", "true"),
        // who pushed what: the reflog keeps the committer set from the login
        ("core.logAllRefUpdates", "true"),
    ] {
        must_t(&bare, &["config", k, v], None, TIMEOUT).await?;
    }
    let bare_s = bare.to_string_lossy().into_owned();
    let bare_main = run_t(&bare, &["rev-parse", "-q", "--verify", "refs/heads/main"], None, TIMEOUT).await?.ok;
    // the checkout
    if tokio::fs::symlink_metadata(checkout.join(".git")).await.is_err() {
        let wrote_gi = !bare_main && !checkout.join(".gitignore").exists();
        let done = async {
            must_t(&checkout, &["init", "-q", "-b", "main"], None, TIMEOUT).await?;
            must_t(&checkout, &["remote", "add", REMOTE, &bare_s], None, TIMEOUT).await?;
            if bare_main {
                // the repository has history: take it without touching the files there
                must_t(&checkout, &["fetch", "-q", REMOTE], None, TIMEOUT_LONG).await?;
                must_t(&checkout, &["reset", "-q", "--mixed", &format!("{REMOTE}/main")], None, TIMEOUT_LONG).await?;
                // only files that are missing (existing ones stay as they are)
                let _ = run_t(&checkout, &["checkout-index", "-a"], None, TIMEOUT_LONG).await?;
            } else {
                if wrote_gi {
                    tokio::fs::write(checkout.join(".gitignore"), crate::gitrepo::KICAD_GITIGNORE).await?;
                }
                must_t(&checkout, &["add", "-A"], None, TIMEOUT_LONG).await?;
                must_t(&checkout, &["commit", "-q", "--allow-empty", "-m", "Bibliothek übernommen (ElageR)"], Some(&id()), TIMEOUT_LONG).await?;
                must_t(&checkout, &["push", "-q", REMOTE, "main:main"], None, TIMEOUT_LONG).await?;
            }
            must_t(&checkout, &["branch", "-q", "--set-upstream-to", &format!("{REMOTE}/main"), "main"], None, TIMEOUT).await?;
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
        let top = run_t(&checkout, &["rev-parse", "--show-toplevel"], None, TIMEOUT).await?;
        if !top.ok || !crate::gitrepo::same_dir(Path::new(&top.text()), &checkout) {
            bail!("{} enthält .git, ist aber kein eigenes Git-Repository – bitte von Hand prüfen", checkout.display());
        }
        let url = run_t(&checkout, &["remote", "get-url", REMOTE], None, TIMEOUT).await?;
        if !url.ok {
            must_t(&checkout, &["remote", "add", REMOTE, &bare_s], None, TIMEOUT).await?;
        } else if url.text() != bare_s {
            must_t(&checkout, &["remote", "set-url", REMOTE, &bare_s], None, TIMEOUT).await?;
        }
        if !bare_main && run_t(&checkout, &["rev-parse", "-q", "--verify", "HEAD"], None, TIMEOUT).await?.ok {
            must_t(&checkout, &["push", "-q", REMOTE, "HEAD:refs/heads/main"], None, TIMEOUT_LONG).await?;
        }
    }
    let lib = Library { checkout, bare };
    if let Err(e) = fast_forward(&lib).await {
        tracing::warn!("Bibliothek: Arbeitskopie nicht aktualisiert: {e:#}");
    }
    Ok(lib)
}

/// Fast-forwards the checkout to `main` of the bare repository; returns the new HEAD.
async fn fast_forward(lib: &Library) -> Result<String> {
    must_t(&lib.checkout, &["fetch", "-q", REMOTE], None, TIMEOUT_LONG).await?;
    let target = format!("{REMOTE}/main");
    if !run_t(&lib.checkout, &["rev-parse", "-q", "--verify", &target], None, TIMEOUT).await?.ok {
        return Ok(String::new());
    }
    let o = run_t(&lib.checkout, &["merge", "-q", "--ff-only", &target], None, TIMEOUT_LONG).await?;
    if !o.ok {
        bail!("Änderungen im Bibliotheksordner stehen dem neuen Stand im Weg ({})", o.reason());
    }
    Ok(must_t(&lib.checkout, &["rev-parse", "HEAD"], None, TIMEOUT).await?.text())
}

/// Updates the checkout after a push.
pub async fn update_checkout(lib: &Library) -> Result<String> {
    let _g = CHECKOUT_LOCK.lock().await;
    fast_forward(lib).await
}

// ---------------------------------------------------------------- smart HTTP

/// What a request asks git for.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Service {
    UploadPack,
    ReceivePack,
}

/// Checks path, method and query: only git's smart-HTTP endpoints. Returns the
/// path below the repository (for PATH_INFO) and the service.
fn endpoint(method: &Method, path: &str, query: Option<&str>) -> Option<(&'static str, Service)> {
    let rest = path.strip_prefix(URL_PATH)?;
    let service = || {
        query?.split('&').find_map(|kv| match kv {
            "service=git-upload-pack" => Some(Service::UploadPack),
            "service=git-receive-pack" => Some(Service::ReceivePack),
            _ => None,
        })
    };
    match (method.as_str(), rest) {
        ("GET", "/info/refs") => service().map(|s| ("/info/refs", s)),
        ("POST", "/git-upload-pack") => Some(("/git-upload-pack", Service::UploadPack)),
        ("POST", "/git-receive-pack") => Some(("/git-receive-pack", Service::ReceivePack)),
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
    let query = req.uri().query().map(str::to_string);
    let Some((sub, service)) = endpoint(&method, &path, query.as_deref()) else {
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
    let declared = req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
    if declared.is_some_and(|n| n > BODY_MAX) {
        return text(StatusCode::PAYLOAD_TOO_LARGE, &format!("Anfrage zu groß (höchstens {} MiB)", BODY_MAX / 1024 / 1024));
    }
    let ip = crate::auth::client_ip(&st.auth, req.headers(), peer);
    match backend(&lib, req, sub, query.as_deref().unwrap_or(""), declared, &user.name, &ip, push).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!("Bibliothek (git http-backend): {e:#}");
            text(StatusCode::INTERNAL_SERVER_ERROR, &format!("Git-Fehler: {e}"))
        }
    }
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
        .env("GIT_PROJECT_ROOT", root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("GIT_HTTP_MAX_REQUEST_BUFFER", "100M")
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
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take()) else {
        bail!("git http-backend ohne Ein-/Ausgabe");
    };
    // request body → stdin, with the size limit
    let too_big = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let tb = too_big.clone();
    let mut body = body.into_data_stream();
    let feeder = tokio::spawn(async move {
        let mut n: u64 = 0;
        while let Some(chunk) = body.next().await {
            let Ok(chunk) = chunk else { return false };
            n += chunk.len() as u64;
            if n > BODY_MAX {
                tb.store(true, std::sync::atomic::Ordering::SeqCst);
                return false;
            }
            if stdin.write_all(&chunk).await.is_err() {
                return false;
            }
        }
        let _ = stdin.shutdown().await;
        true
    });
    let errlog = tokio::spawn(async move {
        let mut s = String::new();
        let _ = (&mut stderr).take(64 * 1024).read_to_string(&mut s).await;
        s
    });
    // the process with its time limit (killed when the limit passes or the body is too big)
    let (done_tx, done_rx) = tokio::sync::oneshot::channel::<bool>();
    let tb = too_big.clone();
    tokio::spawn(async move {
        let deadline = tokio::time::sleep(BACKEND_TIMEOUT);
        tokio::pin!(deadline);
        let mut tick = tokio::time::interval(Duration::from_millis(200));
        let ok = loop {
            tokio::select! {
                s = child.wait() => break s.is_ok_and(|s| s.success()),
                _ = &mut deadline => {
                    tracing::warn!("Bibliothek: git http-backend nach {} s abgebrochen", BACKEND_TIMEOUT.as_secs());
                    let _ = child.kill().await;
                    break false;
                }
                _ = tick.tick() => {
                    if tb.load(std::sync::atomic::Ordering::SeqCst) {
                        let _ = child.kill().await;
                        break false;
                    }
                }
            }
        };
        let _ = done_tx.send(ok);
    });
    // CGI headers
    let mut out = tokio::io::BufReader::new(stdout);
    let mut status = StatusCode::OK;
    let mut headers: Vec<(HeaderName, HeaderValue)> = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = tokio::time::timeout(BACKEND_TIMEOUT, out.read_line(&mut line)).await.map_err(|_| anyhow::anyhow!("git http-backend antwortet nicht"))??;
        if n == 0 {
            if too_big.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(text(StatusCode::PAYLOAD_TOO_LARGE, &format!("Anfrage zu groß (höchstens {} MiB)", BODY_MAX / 1024 / 1024)));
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
        let mut rest = Vec::new();
        out.read_to_end(&mut rest).await?;
        let ok = done_rx.await.unwrap_or(false);
        let fed = feeder.await.unwrap_or(false);
        let err = errlog.await.unwrap_or_default();
        if !err.trim().is_empty() {
            tracing::warn!("Bibliothek: git receive-pack ({user}): {}", err.trim());
        }
        if ok && fed {
            match update_checkout(lib).await {
                Ok(head) if !head.is_empty() => tracing::info!("Bibliothek: Push von {user} ({ip}) angenommen, Arbeitskopie auf {}", &head[..head.len().min(12)]),
                Ok(_) => tracing::info!("Bibliothek: Push von {user} ({ip}) angenommen"),
                Err(e) => tracing::warn!("Bibliothek: Push von {user} angenommen, Arbeitskopie nicht aktualisiert: {e:#}"),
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
        Response::new(Body::from_stream(tokio_util::io::ReaderStream::new(out)))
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
