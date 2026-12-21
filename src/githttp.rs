// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Git's smart HTTP protocol through `git http-backend` (server mode only),
//! shared by the library ([`crate::library`], `/git/library.git`) and the
//! project repositories ([`crate::projectgit`], `/git/projects/<id>.git`) and
//! the projects' firmware repositories ([`crate::firmwaregit`],
//! `/git/projects/<id>/firmware.git`).
//!
//! - Only the smart-HTTP endpoints are passed on (`info/refs?service=…` with the
//!   query exactly as git sends it, `git-upload-pack`, `git-receive-pack`): no
//!   other path, no dumb HTTP, nothing outside the repository ([`endpoint`]).
//! - Authentication like `/dav` ([`crate::dav::authorize`]): HTTP Basic with an
//!   ElagER user, session (changes only with our own page as `Origin`), token.
//!   A server without users and token hands nothing out ([`prelude`]).
//! - git runs in a process group of its own with one deadline over the whole
//!   request, killed as a whole on timeout, oversize or when the client goes
//!   away ([`backend`]). Hooks never run (`core.hooksPath` to nowhere) and the
//!   system and global git configuration is ignored ([`isolated`]).

use crate::api::Shared;
use crate::auth::{Peer, Right};
use crate::dav::{text, DavUser};
use anyhow::{bail, Result};
use axum::body::Body;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use std::ffi::{OsStr, OsString};
use std::future::Future;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

/// After the response is done or the client is gone, git gets this long to exit.
const GRACE: Duration = Duration::from_secs(2);

/// Environment of every git call on ElagER's repositories: no system or global configuration.
pub fn isolated() -> [(&'static str, &'static OsStr); 2] {
    [("GIT_CONFIG_NOSYSTEM", OsStr::new("1")), ("GIT_CONFIG_GLOBAL", OsStr::new(crate::gitrepo::NO_HOOKS))]
}

/// Every request below `/git`: the library or a project repository.
pub async fn dispatch(st: State<Shared>, req: Request) -> Response {
    let path = req.uri().path();
    if path.starts_with(crate::library::URL_PATH) {
        crate::library::handle(st, req).await
    } else if crate::firmwaregit::matches(path) {
        crate::firmwaregit::handle(st, req).await
    } else if path.starts_with(crate::projectgit::URL_PREFIX) {
        crate::projectgit::handle(st, req).await
    } else {
        text(StatusCode::NOT_FOUND, "Nicht gefunden (nur Git über Smart-HTTP: /git/library.git, /git/projects/<Projekt-ID>.git, /git/projects/<Projekt-ID>/firmware.git)")
    }
}

/// What a request asks git for.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Service {
    UploadPack,
    ReceivePack,
}

/// Checks the path below the repository, method and query: only git's
/// smart-HTTP endpoints, the query exactly as git sends it. Returns the path
/// below the repository (for PATH_INFO), the canonical query for git and the service.
pub fn endpoint(method: &Method, rest: &str, query: Option<&str>) -> Option<(&'static str, &'static str, Service)> {
    let query = query.unwrap_or("");
    match (method.as_str(), rest, query) {
        ("GET", "/info/refs", "service=git-upload-pack") => Some(("/info/refs", "service=git-upload-pack", Service::UploadPack)),
        ("GET", "/info/refs", "service=git-receive-pack") => Some(("/info/refs", "service=git-receive-pack", Service::ReceivePack)),
        ("POST", "/git-upload-pack", "") => Some(("/git-upload-pack", "", Service::UploadPack)),
        ("POST", "/git-receive-pack", "") => Some(("/git-receive-pack", "", Service::ReceivePack)),
        _ => None,
    }
}

/// A request that passed [`prelude`].
pub struct Caller {
    pub user: DavUser,
    /// Body length as declared (None: chunked or not given).
    pub declared: Option<u64>,
    /// Client address for the log.
    pub ip: String,
}

/// The checks every git request goes through before the repository is looked
/// at: origin, login, the right to push (`what`: "in die Bibliothek"), body size.
pub fn prelude<'a>(st: &'a Shared, req: &Request, push: bool, what: &'a str, body_max: u64) -> impl Future<Output = std::result::Result<Caller, Response>> + Send + 'a {
    // the request itself is not Sync: only a copy of its headers crosses the awaits
    let headers = req.headers().clone();
    let peer = req.extensions().get::<ConnectInfo<Peer>>().map(|c| c.0 .0);
    async move { prelude_headers(st, &headers, peer, push, what, body_max).await }
}

async fn prelude_headers(st: &Shared, headers: &axum::http::HeaderMap, peer: Option<std::net::SocketAddr>, push: bool, what: &str, body_max: u64) -> std::result::Result<Caller, Response> {
    if !crate::api::origin_allowed(headers, st.loopback_only) {
        return Err(text(StatusCode::FORBIDDEN, "Zugriff von fremder Herkunft (Host/Origin) abgelehnt"));
    }
    if push && headers.contains_key(header::ORIGIN) && !crate::api::same_origin(headers) {
        return Err(text(StatusCode::FORBIDDEN, "Änderung von fremder Herkunft (Origin) abgelehnt"));
    }
    let user = crate::dav::authorize(st, headers, peer).await?;
    if user.via == "open" {
        return Err(text(
            StatusCode::FORBIDDEN,
            "Git gibt es nur mit Anmeldung: auf diesem Server gibt es noch keine ElagER-Benutzer (elager user add <name> --role entwickler)",
        ));
    }
    if push && !user.write {
        return Err(text(StatusCode::FORBIDDEN, &format!("Keine Berechtigung: zum Hochladen {what} fehlt das Recht „{}“", Right::Projekte.label())));
    }
    if push && user.via == "session" && !headers.contains_key(header::ORIGIN) {
        return Err(text(StatusCode::FORBIDDEN, "Änderung ohne passende Herkunft (Origin) abgelehnt"));
    }
    // a chunked body has no length, whatever Content-Length says
    let declared = if headers.contains_key(header::TRANSFER_ENCODING) {
        None
    } else {
        headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok())
    };
    if declared.is_some_and(|n| n > body_max) {
        return Err(too_big(body_max));
    }
    let ip = crate::auth::client_ip(&st.auth, headers, peer);
    Ok(Caller { user, declared, ip })
}

pub fn too_big(body_max: u64) -> Response {
    text(StatusCode::PAYLOAD_TOO_LARGE, &format!("Anfrage zu groß (höchstens {} MiB)", body_max / 1024 / 1024))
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

/// Work done after a push git took (git ended well, the whole body was read),
/// before the client gets the answer: gets git's status report and returns the
/// one to send (e.g. with the update refused, [`reject_report`]).
pub type AfterPush = Box<dyn FnOnce(Vec<u8>) -> Pin<Box<dyn Future<Output = Vec<u8>> + Send>> + Send>;

/// The repository one request goes to.
pub struct Target {
    /// for the log: "Bibliothek", "Projekt #12"
    pub label: String,
    /// `GIT_PROJECT_ROOT`
    pub root: std::path::PathBuf,
    /// path of the repository below `root`, with leading `/` (`/library.git`, `/.git`)
    pub repo: OsString,
    /// longest the whole request may run
    pub timeout: Duration,
    /// largest request body
    pub body_max: u64,
    /// configuration for this call only (command scope: above the repository's own)
    pub config: Vec<(String, String)>,
}

/// Runs `git http-backend` for one request (CGI) and turns its output into the
/// response. `after_push` runs when a push was taken (git ended well, the whole
/// body was read), before the answer goes out, and may change git's report.
pub async fn backend(t: &Target, req: Request, sub: &str, query: &str, caller: &Caller, push: bool, after_push: Option<AfterPush>) -> Result<Response> {
    let (user, ip, declared) = (caller.user.name.as_str(), caller.ip.as_str(), caller.declared);
    let label = t.label.as_str();
    let (parts, body) = req.into_parts();
    let hv = |n: HeaderName| parts.headers.get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
    let mut path_info = t.repo.clone();
    path_info.push(sub);
    let mut cmd = tokio::process::Command::new(crate::gitrepo::program());
    cmd.arg("http-backend")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .envs(isolated())
        .env("GIT_PROJECT_ROOT", &t.root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("GIT_HTTP_MAX_REQUEST_BUFFER", "10M")
        .env("PATH_INFO", path_info)
        .env("QUERY_STRING", query)
        .env("REQUEST_METHOD", parts.method.as_str())
        .env("REMOTE_USER", user)
        .env("REMOTE_ADDR", ip)
        .env("GIT_COMMITTER_NAME", user)
        .env("GIT_COMMITTER_EMAIL", format!("{user}@elager"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // no hooks, no file-system monitor, whatever lands in the repository; then the target's own
    let mut config: Vec<(String, String)> = vec![("core.hooksPath".into(), crate::gitrepo::NO_HOOKS.into()), ("core.fsmonitor".into(), "false".into())];
    config.extend(t.config.iter().cloned());
    cmd.env("GIT_CONFIG_COUNT", config.len().to_string());
    for (i, (k, v)) in config.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{i}"), k).env(format!("GIT_CONFIG_VALUE_{i}"), v);
    }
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
    let body_max = t.body_max;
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
    let deadline = t.timeout;
    let k = killed.clone();
    let wlabel = t.label.clone();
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
                    tracing::warn!("{wlabel}: git http-backend nach {} s abgebrochen", deadline.as_secs());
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
                KILLED_TOO_BIG => return Ok(too_big(t.body_max)),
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
        // a push: the status report is small – read it all, run the follow-up, then answer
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
                tracing::warn!("{label}: Push von {user} ({ip}) zu groß – abgebrochen");
                return Ok(too_big(t.body_max));
            }
            KILLED_TIMEOUT => {
                tracing::warn!("{label}: Push von {user} ({ip}) dauerte zu lange – abgebrochen");
                return Ok(text(StatusCode::GATEWAY_TIMEOUT, "Git hat zu lange gebraucht – abgebrochen"));
            }
            _ => {}
        }
        if !err.trim().is_empty() {
            tracing::warn!("{label}: git receive-pack ({user}): {}", err.trim());
        }
        let rest = match after_push {
            Some(f) if ok && fed => f(rest).await,
            _ => rest,
        };
        Response::new(Body::from(rest))
    } else {
        let wlabel = t.label.clone();
        tokio::spawn(async move {
            let _ = feeder.await;
            let _ = done_rx.await;
            let err = errlog.await.unwrap_or_default();
            if !err.trim().is_empty() {
                tracing::debug!("{wlabel}: git http-backend: {}", err.trim());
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

/// pkt-lines of `b` (None: flush); None when `b` is not a pkt-line stream.
fn pkt_parse(mut b: &[u8]) -> Option<Vec<Option<Vec<u8>>>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let n = usize::from_str_radix(std::str::from_utf8(b.get(..4)?).ok()?, 16).ok()?;
        match n {
            0 => {
                out.push(None);
                b = &b[4..];
            }
            1..=3 => return None,
            n => {
                out.push(Some(b.get(4..n)?.to_vec()));
                b = &b[n..];
            }
        }
    }
    Some(out)
}

fn pkt_push(out: &mut Vec<u8>, data: Option<&[u8]>) {
    match data {
        None => out.extend_from_slice(b"0000"),
        Some(d) => {
            out.extend_from_slice(format!("{:04x}", d.len() + 4).as_bytes());
            out.extend_from_slice(d);
        }
    }
}

/// Rewrites receive-pack's status report so every updated ref reads as refused
/// with `reason` (`ok <ref>` → `ng <ref> <reason>`), with the reason also as a
/// progress message (`remote: …`) when side-band is on. None when the report
/// cannot be read.
pub fn reject_report(report: &[u8], reason: &str) -> Option<Vec<u8>> {
    let reason: String = reason.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let outer = pkt_parse(report)?;
    let sideband = outer.iter().flatten().next().is_some_and(|p| matches!(p.first(), Some(1..=3)));
    let inner_bytes: Vec<u8> = if sideband { outer.iter().flatten().filter(|p| p.first() == Some(&1)).flat_map(|p| p[1..].to_vec()).collect() } else { report.to_vec() };
    let inner = pkt_parse(&inner_bytes)?;
    let mut new_inner = Vec::new();
    for p in &inner {
        match p {
            Some(l) if l.starts_with(b"ok ") => {
                let name = String::from_utf8_lossy(&l[3..]).trim().to_string();
                pkt_push(&mut new_inner, Some(format!("ng {name} {reason}\n").as_bytes()));
            }
            // report-status-v2 options belong to the ref that is now refused
            Some(l) if l.starts_with(b"option ") => {}
            other => pkt_push(&mut new_inner, other.as_deref()),
        }
    }
    if !sideband {
        return Some(new_inner);
    }
    let mut out = Vec::new();
    for p in outer.iter().flatten().filter(|p| p.first() == Some(&2)) {
        pkt_push(&mut out, Some(p));
    }
    let mut msg = vec![2u8];
    msg.extend_from_slice(format!("{reason}\n").as_bytes());
    pkt_push(&mut out, Some(&msg));
    for chunk in new_inner.chunks(65000) {
        let mut d = vec![1u8];
        d.extend_from_slice(chunk);
        pkt_push(&mut out, Some(&d));
    }
    pkt_push(&mut out, None);
    Some(out)
}

/// Turns a backend failure into a 500 with the reason (logged).
pub fn failed(label: &str, e: anyhow::Error) -> Response {
    tracing::error!("{label} (git http-backend): {e:#}");
    text(StatusCode::INTERNAL_SERVER_ERROR, &format!("Git-Fehler: {e}"))
}


/// Helpers of the tests of the git repositories (library, projects): the real
/// `git` program against the server in this process, on an ephemeral port.
#[cfg(test)]
pub mod testutil {
    use crate::api::{AppState, Shared};
    use crate::auth::{hash_password, NewUser, Peer};
    use crate::domain::Actor;
    use base64::Engine;
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::Arc;

    pub fn git_available() -> bool {
        std::process::Command::new(crate::gitrepo::program()).arg("--version").output().is_ok_and(|o| o.status.success())
    }

    /// The git client of a test: no user or system configuration, no credential
    /// helper, never a prompt.
    pub async fn git(home: &Path, dir: &Path, args: &[&str]) -> (bool, String) {
        let o = tokio::process::Command::new(crate::gitrepo::program())
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "credential.helper=", "-c", "protocol.version=2"])
            .args(args)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("SSH_ASKPASS", "")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .await
            .unwrap();
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    }

    pub fn state(db: crate::db::Db, files: crate::files::FileAccess) -> Shared {
        Arc::new(AppState {
            db,
            // a network server: login decides, not "this computer"
            loopback_only: false,
            ini_path: None,
            files,
            default_user: "tester".into(),
            ai_user: "KI-Test".into(),
            ai_readonly: false,
            token: None,
            read_token: "lesekey".into(),
            elager_ini: PathBuf::from("/nonexistent/ElageR.ini"),
            settings_locked: None,
            ui: Default::default(),
            chats: Default::default(),
            auth: Arc::new(crate::auth::Auth::new(false, false)),
        })
    }

    /// Served like `main` does: with the peer address (loopback, so Basic is allowed over HTTP).
    pub async fn serve(st: Shared) -> std::net::SocketAddr {
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(tcp, crate::api::router(st).into_make_service_with_connect_info::<Peer>()).await });
        addr
    }

    /// A user with the password `geheim123`.
    pub async fn add_user(db: &crate::db::Db, name: &str, role: &str) {
        let h = hash_password("geheim123").unwrap();
        crate::auth::create_user(db, &Actor::new("t"), &NewUser { name: name.into(), rolle: Some(serde_json::json!(role)), ..Default::default() }, h).await.unwrap();
    }

    /// One HTTP request, with Basic for `auth` (password `geheim123`) and extra headers.
    pub async fn request(addr: std::net::SocketAddr, method: &str, path: &str, auth: Option<&str>, headers: &[(&str, &str)]) -> (u16, axum::http::HeaderMap, String) {
        use http_body_util::BodyExt;
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (mut s, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tcp)).await.unwrap();
        tokio::spawn(conn);
        let mut b = axum::http::Request::builder().method(method).uri(path).header("host", addr.to_string());
        if let Some(user) = auth {
            b = b.header("authorization", format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:geheim123"))));
        }
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let r = s.send_request(b.body(http_body_util::Empty::<bytes::Bytes>::new()).unwrap()).await.unwrap();
        let status = r.status().as_u16();
        let headers = r.headers().clone();
        let body = r.into_body().collect().await.unwrap().to_bytes();
        (status, headers, String::from_utf8_lossy(&body).into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkts(lines: &[Option<&[u8]>]) -> Vec<u8> {
        let mut out = Vec::new();
        for l in lines {
            pkt_push(&mut out, *l);
        }
        out
    }

    #[test]
    fn report_rewritten_to_refused() {
        // without side-band
        let plain = pkts(&[Some(b"unpack ok\n"), Some(b"ok refs/heads/main\n"), Some(b"option refname refs/heads/main\n"), None]);
        let r = reject_report(&plain, "nein\nwirklich").unwrap();
        assert_eq!(r, pkts(&[Some(b"unpack ok\n"), Some(b"ng refs/heads/main nein wirklich\n"), None]));
        // with side-band: the report in band 1, the reason also in band 2
        let mut band1 = vec![1u8];
        band1.extend_from_slice(&plain);
        let sb = pkts(&[Some(&band1), None]);
        let r = reject_report(&sb, "nein").unwrap();
        let outer = pkt_parse(&r).unwrap();
        assert!(outer.iter().flatten().any(|p| p == b"\x02nein\n"));
        let inner: Vec<u8> = outer.iter().flatten().filter(|p| p[0] == 1).flat_map(|p| p[1..].to_vec()).collect();
        assert_eq!(inner, pkts(&[Some(b"unpack ok\n"), Some(b"ng refs/heads/main nein\n"), None]));
        assert_eq!(reject_report(b"kaputt", "x"), None);
    }
}
