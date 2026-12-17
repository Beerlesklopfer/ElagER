// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! `elager-cli daemon`: one per user and workstation (systemd user unit
//! `elager-cli.service`). It keeps the session alive – renews it with the
//! server while that is allowed, notices when it ended (logout elsewhere,
//! server restart, password change) and tells the user once – and answers the
//! client on its socket. With a valid session ([`hooks`] hand it on as
//! [`creds`]) it keeps the library clone in sync ([`crate::libsync`]), opens
//! projects in KiCad from a git checkout and pushes them when KiCad ends
//! ([`crate::projsync`]).

use crate::client::Server;
use crate::paths::{Paths, Settings};
use crate::store::{Cached, Session, Store};
use anyhow::Result;
use serde::Serialize;
use serde_json::{json, Value as J};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Pause between two looks at the session.
const TICK: Duration = Duration::from_secs(60);
/// The server is asked whether it still knows the session this often.
const VERIFY_EVERY: Duration = Duration::from_secs(10 * 60);

/// What the daemon knows about the session (shown by `elager-cli status`).
#[derive(Serialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    #[default]
    NotLoggedIn,
    Valid,
    /// over, revoked, or unknown to the server: a new login is needed
    Expired,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct State {
    pub pid: u32,
    pub version: &'static str,
    pub since: String,
    pub session: SessionState,
    pub server: Option<String>,
    pub user: Option<String>,
    pub expires_at: Option<String>,
    /// last successful renewal (local time)
    pub renewed: Option<String>,
    /// last error talking to the server
    pub last_error: Option<String>,
    /// the user was told the session ended (once per session)
    #[serde(skip)]
    told: bool,
    #[serde(skip)]
    verified: Option<std::time::Instant>,
}

fn now_local() -> String {
    chrono::Local::now().format("%d.%m.%Y %H:%M:%S").to_string()
}

/// The session for the sync tasks: set while it is valid, None otherwise.
fn creds_cell() -> &'static Mutex<Option<crate::gitc::Creds>> {
    static C: std::sync::OnceLock<Mutex<Option<crate::gitc::Creds>>> = std::sync::OnceLock::new();
    C.get_or_init(|| Mutex::new(None))
}

/// The valid session of the daemon (None: not logged in, expired).
pub fn creds() -> Option<crate::gitc::Creds> {
    creds_cell().lock().unwrap().clone()
}

/// Hook points of the sync: they hand the session to the library loop and the
/// project tasks ([`creds`]).
pub mod hooks {
    use crate::paths::Settings;
    use crate::store::Session;

    fn set(s: &Session, token: &str, settings: &Settings) {
        *super::creds_cell().lock().unwrap() = Some(crate::gitc::Creds {
            server: s.server.clone(),
            token: token.to_string(),
            user: s.user.clone(),
            workstation: s.client.clone(),
            ca: settings.ca.clone(),
            ca_http: settings.ca_file(),
        });
    }

    /// After every look at the session, while it is valid.
    pub async fn tick(s: &Session, token: &str, settings: &Settings) {
        set(s, token, settings);
    }

    /// The session became valid (login, daemon start with a valid session):
    /// leftover project copies are pushed right away.
    pub async fn session_started(s: &Session, token: &str, settings: &Settings) {
        set(s, token, settings);
        crate::projsync::retry_now().notify_one();
    }

    /// The session ended (logout, expiry): stop talking to the server.
    pub async fn session_ended() {
        *super::creds_cell().lock().unwrap() = None;
    }
}

/// How the daemon tells the user something (desktop notification; tests record).
pub type Notifier = fn(&str, &str);

/// One look at the session: renew when due, ask the server now and then
/// whether it still knows it, update `state`. `cache` keeps the secret between
/// looks (the key store is asked again only when the session file changed or
/// `force` is set, i.e. after a refresh from the client).
pub async fn check(store: &Store, settings: &Settings, state: &Mutex<State>, cache: &mut Option<Cached>, force: bool, notify: Notifier) {
    let force_verify = force;
    let Some((s, token)) = store.load_cached(cache, force) else {
        let was = std::mem::take(&mut state.lock().unwrap().session);
        set_session(state, None, SessionState::NotLoggedIn);
        if was == SessionState::Valid {
            hooks::session_ended().await;
        }
        return;
    };
    let server = Server::new(&s.server, settings.ca_file()).with_token(&token);
    if !s.valid() {
        expired(state, &s, "Sitzung abgelaufen", notify).await;
        return;
    }
    let was_valid = state.lock().unwrap().session == SessionState::Valid;
    if s.renew_due() {
        match server.raw("POST", "/api/cli/renew", None, crate::client::TIMEOUT).await {
            Ok((200, v)) => {
                let info = &v["session"];
                let (e, r) = (info["expires_at"].as_str().unwrap_or(&s.expires_at), info["renew_until"].as_str().unwrap_or(&s.renew_until));
                // only while the file still holds the renewed session (a login meanwhile wins)
                if let Ok(true) = store.update_times(&s, e, r, s.lifetime_s) {
                    store.recache(cache);
                }
                let mut st = state.lock().unwrap();
                st.renewed = Some(now_local());
                st.last_error = None;
                st.verified = Some(std::time::Instant::now());
            }
            Ok((401, _)) => return expired(state, &s, "Der Server kennt die Sitzung nicht mehr", notify).await,
            Ok((code, v)) => state.lock().unwrap().last_error = Some(format!("Verlängern: {}", v["error"].as_str().map(String::from).unwrap_or_else(|| format!("Status {code}")))),
            Err(e) => state.lock().unwrap().last_error = Some(format!("{e:#}")),
        }
    } else {
        let due = force_verify || state.lock().unwrap().verified.is_none_or(|t| t.elapsed() >= VERIFY_EVERY);
        if due {
            match server.raw("GET", "/api/cli/session", None, crate::client::TIMEOUT).await {
                Ok((200, _)) => {
                    let mut st = state.lock().unwrap();
                    st.verified = Some(std::time::Instant::now());
                    st.last_error = None;
                }
                Ok((401, _)) => return expired(state, &s, "Der Server kennt die Sitzung nicht mehr (Neustart, Abmeldung oder neues Kennwort)", notify).await,
                Ok((code, _)) => state.lock().unwrap().last_error = Some(format!("Server antwortet mit Status {code}")),
                // not reachable: the session may still be fine, try again later
                Err(e) => state.lock().unwrap().last_error = Some(format!("{e:#}")),
            }
        }
    }
    let s = store.meta().unwrap_or(s);
    set_session(state, Some(&s), SessionState::Valid);
    if !was_valid {
        hooks::session_started(&s, &token, settings).await;
    }
    hooks::tick(&s, &token, settings).await;
}

fn set_session(state: &Mutex<State>, s: Option<&Session>, st: SessionState) {
    let mut g = state.lock().unwrap();
    if st == SessionState::Valid {
        g.told = false;
    }
    g.session = st;
    g.server = s.map(|s| s.server.clone());
    g.user = s.map(|s| s.user.clone());
    g.expires_at = s.map(|s| s.expires_at.clone());
}

async fn expired(state: &Mutex<State>, s: &Session, why: &str, notify: Notifier) {
    let (tell, was_valid) = {
        let mut g = state.lock().unwrap();
        let tell = !g.told;
        g.told = true;
        (tell, g.session == SessionState::Valid)
    };
    set_session(state, Some(s), SessionState::Expired);
    state.lock().unwrap().last_error = Some(why.to_string());
    if tell {
        tracing_line(&format!("{why} – neu anmelden mit: elager-cli login"));
        notify("ElageR: Anmeldung abgelaufen", &format!("{why}. Neu anmelden mit: elager-cli login"));
    }
    if was_valid {
        hooks::session_ended().await;
    }
}

/// A line for the journal (stderr of the user service).
fn tracing_line(msg: &str) {
    eprintln!("{msg}");
}

/// Desktop notification (best effort; the session of a user service usually
/// has one): notify-send, macOS notification centre, Windows message box.
pub fn desktop_notify(title: &str, body: &str) {
    crate::desktop::notify(title, body, false, false);
}

/// What the answers of the daemon look at.
pub struct Ctx {
    pub paths: Paths,
    pub state: Arc<Mutex<State>>,
    pub library: Arc<Mutex<crate::libsync::LibState>>,
    pub wake: Arc<tokio::sync::Notify>,
    pub notify: Notifier,
}

/// The answer to one request of the client.
pub async fn answer(req: J, ctx: &Ctx) -> J {
    match req["cmd"].as_str() {
        Some("ping") => json!({"ok": true, "pid": std::process::id(), "version": crate::buildinfo::VERSION}),
        Some("status") => json!({"ok": true, "state": *ctx.state.lock().unwrap(), "library": *ctx.library.lock().unwrap(), "projects": crate::projsync::active_list()}),
        Some("refresh") => {
            ctx.wake.notify_one();
            json!({"ok": true})
        }
        Some("open_project") => {
            // a restart waits until the project is handed over (watched from then on);
            // once it is decided, the request fails at once
            let Some(_busy) = crate::selfupdate::try_busy() else {
                return json!({"ok": false, "error": crate::selfupdate::RESTARTING});
            };
            open_project(req["link"].as_str().unwrap_or(""), req["readonly"] == true, ctx).await
        }
        // `elager-cli open-url` of another version: start the installed program
        Some("restart") => {
            let (replaced, quiet) = crate::selfupdate::request(crate::projsync::active_list().len());
            json!({"ok": true, "replaced": replaced, "quiet": quiet, "version": crate::buildinfo::VERSION})
        }
        _ => json!({"ok": false, "error": "Unbekannter Befehl"}),
    }
}

/// `{"cmd":"open_project","link":"elager://kicad?url=…&project=<id>","readonly":false}`
/// from `elager-cli open-url`: checked again here (the socket is this user's
/// only, but the session's secret is at stake), then [`crate::projsync::open`].
/// Read-only when the link says `readonly=1` or the request `readonly` (the
/// user confirmed it at the command line); a lock held by someone else is
/// answered with `kind: locked` and the holder in the message.
async fn open_project(link: &str, readonly: bool, ctx: &Ctx) -> J {
    let l = match crate::linkhelper::parse_link(link) {
        Ok(l) if l.project.is_some() => l,
        Ok(_) => return json!({"ok": false, "error": "Der Link nennt kein Projekt"}),
        Err(e) => return json!({"ok": false, "error": format!("{e:#}")}),
    };
    // a daemon started just now for this link looks at the session first
    if creds().is_none() {
        ctx.wake.notify_one();
        for _ in 0..50 {
            if creds().is_some() || ctx.state.lock().unwrap().session != SessionState::NotLoggedIn {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    let Some(creds) = creds() else {
        return json!({"ok": false, "kind": "login", "error": "Nicht angemeldet oder Sitzung abgelaufen – bitte: elager-cli login"});
    };
    match crate::projsync::open(&ctx.paths, &creds, &l, readonly, ctx.notify).await {
        Ok(msg) => json!({"ok": true, "message": msg}),
        Err(crate::projsync::OpenError::Locked(m)) => json!({"ok": false, "kind": "locked", "error": m}),
        Err(crate::projsync::OpenError::NoGit(m)) => json!({"ok": false, "kind": "nogit", "error": m}),
        Err(crate::projsync::OpenError::Other(e)) => {
            let kind = match crate::exit_code(&e) {
                crate::exit::NOT_LOGGED_IN => "login",
                crate::exit::FORBIDDEN => "forbidden",
                crate::exit::UNREACHABLE => "unreachable",
                _ => "error",
            };
            json!({"ok": false, "kind": kind, "error": format!("{e:#}")})
        }
    }
}

/// `elager-cli daemon`: runs until SIGTERM/Ctrl-C.
pub async fn run(paths: Paths) -> Result<()> {
    let claim = Arc::new(crate::ipc::claim(&paths)?);
    // Windows without a console (launcher, autostart): the log goes to a file,
    // only now that this is the one daemon of the user (no second one rotates it)
    #[cfg(windows)]
    if crate::win::without_console() {
        crate::win::log_to(&paths.run_dir.join("daemon.log"));
    }
    let state = Arc::new(Mutex::new(State { pid: std::process::id(), version: crate::buildinfo::VERSION, since: now_local(), ..Default::default() }));
    let wake = Arc::new(tokio::sync::Notify::new());
    let library = Arc::new(Mutex::new(crate::libsync::LibState::default()));
    #[cfg(windows)]
    let endpoint = format!("Pipe {}", paths.pipe_name());
    #[cfg(not(windows))]
    let endpoint = format!("Socket {}", paths.socket().display());
    eprintln!("elager-cli-Daemon läuft (PID {}, {endpoint})", std::process::id());
    // the program file as started: a package update replaces it (see selfupdate)
    let exe = crate::selfupdate::remember_start();
    let ctx = Arc::new(Ctx { paths: paths.clone(), state: state.clone(), library: library.clone(), wake: wake.clone(), notify: desktop_notify });
    let server = {
        let (c, ctx) = (claim.clone(), ctx.clone());
        tokio::spawn(async move {
            crate::ipc::serve(&c, move |req| {
                let ctx = ctx.clone();
                async move { answer(req, &ctx).await }
            })
            .await
        })
    };
    tokio::spawn(crate::libsync::run_loop(paths.clone(), library, desktop_notify));
    tokio::spawn(crate::projsync::retry_loop(paths.clone(), desktop_notify));
    let store = Store::open(&paths);
    let looping = async {
        let mut force = true;
        let mut cache = None;
        loop {
            let settings = Settings::load(&paths);
            check(&store, &settings, &state, &mut cache, force, desktop_notify).await;
            force = tokio::select! {
                _ = tokio::time::sleep(TICK) => false,
                _ = wake.notified() => true,
            };
        }
    };
    let restart = tokio::select! {
        _ = looping => false,
        _ = shutdown() => {
            eprintln!("elager-cli-Daemon beendet");
            false
        }
        why = crate::selfupdate::wait(|| crate::projsync::active_list().len()) => {
            eprintln!("elager-cli-Daemon {}: {why} – startet neu", crate::buildinfo::VERSION);
            true
        }
    };
    if !restart {
        drop(claim);
        return Ok(());
    }
    // the answer to a `restart` request still goes out
    tokio::time::sleep(Duration::from_millis(300)).await;
    // lock and socket/pipe free for the new program: the server task holds the other reference
    server.abort();
    let _ = server.await;
    drop(claim);
    match exe {
        Some(path) => crate::selfupdate::restart(&path),
        None => Ok(()),
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
    }
    // Windows: Ctrl-C/Ctrl-Break in a terminal, its window closed, logoff and
    // shutdown (a daemon without console – autostart – simply ends with the session)
    #[cfg(windows)]
    {
        use tokio::signal::windows as w;
        let (Ok(mut brk), Ok(mut close), Ok(mut logoff), Ok(mut down)) = (w::ctrl_break(), w::ctrl_close(), w::ctrl_logoff(), w::ctrl_shutdown()) else {
            let _ = tokio::signal::ctrl_c().await;
            return;
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = brk.recv() => {}
            _ = close.recv() => {}
            _ = logoff.recv() => {}
            _ = down.recv() => {}
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::session;

    static TOLD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn record(_title: &str, body: &str) {
        assert!(body.contains("elager-cli login"));
        TOLD.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    #[tokio::test]
    async fn states_without_a_server() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        let store = Store::with(&p, None);
        let state = Mutex::new(State::default());
        let settings = Settings::default();
        let mut cache = None;
        check(&store, &settings, &state, &mut cache, false, record).await;
        assert_eq!(state.lock().unwrap().session, SessionState::NotLoggedIn);
        // over locally: expired, without asking anybody
        store.save(&session(-5, 36000), "x").unwrap();
        check(&store, &settings, &state, &mut cache, false, record).await;
        let s = state.lock().unwrap().clone();
        assert_eq!(s.session, SessionState::Expired);
        assert!(s.told && s.last_error.unwrap().contains("abgelaufen"));
        // told once, not on every look
        check(&store, &settings, &state, &mut cache, false, record).await;
        assert_eq!(TOLD.load(std::sync::atomic::Ordering::SeqCst), 1);
        // valid, server not reachable: stays valid, the error is noted
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut s = session(5 * 3600, 36000);
        s.server = format!("http://127.0.0.1:{port}");
        store.save(&s, "x").unwrap();
        check(&store, &settings, &state, &mut cache, true, record).await;
        let st = state.lock().unwrap().clone();
        assert_eq!(st.session, SessionState::Valid);
        assert!(st.last_error.is_some() && !st.told);
        // the client's requests
        let ctx = Ctx { paths: p.clone(), state: Arc::new(Mutex::new(st)), library: Default::default(), wake: Default::default(), notify: record };
        assert_eq!(answer(json!({"cmd": "ping"}), &ctx).await["ok"], true);
        assert_eq!(answer(json!({"cmd": "status"}), &ctx).await["state"]["session"], "valid");
        assert_eq!(answer(json!({"cmd": "x"}), &ctx).await["ok"], false);
        // a link without project, or a foreign one, opens nothing here
        assert_eq!(answer(json!({"cmd": "open_project", "link": "elager://kicad?url=x"}), &ctx).await["ok"], false);
        let a = answer(json!({"cmd": "open_project", "link": "elager://kicad?url=https%3A%2F%2Fe.lan%2Fdav%2Fp%2FN%2FN.kicad_pro&project=3"}), &ctx).await;
        assert_eq!(a["ok"], false, "{a}");
    }
}
