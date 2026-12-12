// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Single instance: at most one ElageR process per database and per port on
//! this machine; other databases and other ports are never affected.
//!
//! * this module: a local IPC endpoint per database (`db-<hash>`) and per TCP
//!   port (`port-<port>`), owned by a `flock`; a second process can name the
//!   running one, and `elager --mcp` can talk to it instead of opening the
//!   database;
//! * `db::lock`: a SQLite file is also locked by device and inode (other
//!   spellings of the path, other run dirs);
//! * `db::guard`: the extension inside the database is protected by a version
//!   check and an upgrade marker.
//!
//! Linux/macOS: Unix domain socket `<run dir>/<name>.sock` (dir 0700, socket
//! 0600, peers must have the same UID). The run dir is `$RUNTIME_DIRECTORY`
//! (systemd `RuntimeDirectory=`), else `$XDG_RUNTIME_DIR/elager`, else
//! `/run/user/<uid>/elager`, else `run/` in the state dir. Ownership of an
//! endpoint is an exclusive `flock` on `<state dir>/locks/<name>.lock`, which
//! survives a logout that wipes `/run/user/<uid>`; the server re-creates its
//! socket when it disappears. Windows: named pipe
//! `\\.\pipe\elager-<user hash>-<name>`; creating the first instance is the lock.
//!
//! Known gap (Windows): the pipes use the default security descriptor and
//! neither side checks the process at the other end, so another local user
//! who creates the pipe first could pose as the instance. The fix needs an
//! own DACL (only the user's SID) via `create_with_security_attributes_raw`
//! and `GetNamedPipeServerProcessId`/`GetNamedPipeClientProcessId` plus a
//! token SID comparison; `windows-sys` is already in the dependency tree
//! (tokio). Not done yet because it cannot be built and tested here; until
//! then ElageR on Windows is meant for one user per machine (man page, README).
//!
//! Protocol: newline-delimited JSON. The client's first line is the request:
//! `{"op":"hello"}` → one line with [`Hello`];
//! `{"op":"mcp","readonly":bool,"ai_user":"…","user":"…"}` → `{"ok":true}` (or
//! `{"error":"…"}`), then the connection is an MCP JSON-RPC stream (one
//! message per line, as stdio MCP) served by the instance's MCP handler;
//! `{"op":"user","user":{"cmd":"add",…}}` → `{"ok":true,"result":"…"}` (or
//! `{"error":"…"}`): a user command of `elager user …` (passwords hashed by
//! the CLI), run by the instance so that no second process writes the database.

use crate::api::Shared;
use crate::mcp::LINE_LIMIT;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as J};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::watch;

/// Test-only escape hatch: `elager --mcp` opens the database itself instead of
/// talking to (or starting) the running instance.
pub const STANDALONE_ENV: &str = "ELAGER_MCP_STANDALONE";

/// Base wait for a starting instance (`ELAGER_START_WAIT` seconds, default 30).
pub fn base_wait() -> Duration {
    let secs = std::env::var("ELAGER_START_WAIT").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(30);
    Duration::from_secs(secs)
}

/// Whole wait for a start: the base wait plus the time a start may wait for an
/// upgrade of the ElageR extension running elsewhere (`db::guard::max_wait`,
/// which bounds the server's whole marker wait), plus a margin – so a
/// background start never kills a server that is still within its marker wait.
pub fn start_wait() -> Duration {
    base_wait() + crate::db::guard::max_wait() + Duration::from_secs(10)
}

/// How often a server checks that its socket still exists.
#[cfg(unix)]
const SOCKET_CHECK: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------- identity

/// FNV-1a, 64 bit. Hand-written because std's DefaultHasher is not stable
/// across Rust versions, and endpoint names must be.
pub fn fnv1a64(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn decode(s: &str) -> String {
    percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()
}

/// File of an SQLite URL as given (None for in-memory databases and other backends).
pub fn sqlite_file(url: &str) -> Option<PathBuf> {
    let rest = url.trim().strip_prefix("sqlite:")?;
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let file = decode(rest.split('?').next().unwrap_or(""));
    (!file.is_empty() && file != ":memory:").then(|| PathBuf::from(file))
}

/// Stable identity of a database without credentials:
/// `sqlite:<absolute canonical path>` or `<postgres|mysql>://<host>:<port>/<db>`.
pub fn db_key(url: &str) -> Result<String> {
    let url = url.trim();
    if url.starts_with("sqlite:") {
        let Some(p) = sqlite_file(url) else {
            // private to this process, nothing to share
            return Ok(format!("sqlite::memory:#{}", std::process::id()));
        };
        let abs = std::fs::canonicalize(&p).or_else(|_| std::path::absolute(&p)).with_context(|| format!("Pfad {} nicht auflösbar", p.display()))?;
        let s = abs.display().to_string();
        // Windows file systems ignore case
        return Ok(format!("sqlite:{}", if cfg!(windows) { s.to_lowercase() } else { s }));
    }
    let (scheme, rest) = url.split_once("://").with_context(|| format!("Unbekannte Datenbank-URL '{}'", crate::db::redact_url(url)))?;
    let (backend, default_port) = match scheme.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => ("postgres", 5432u16),
        "mysql" | "mariadb" => ("mysql", 3306),
        _ => bail!("Unbekannter Datenbanktyp in URL '{}'", crate::db::redact_url(url)),
    };
    let (rest, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (userinfo, hostport) = authority.rsplit_once('@').unwrap_or(("", authority));
    let user = decode(userinfo.split(':').next().unwrap_or(""));
    let (mut host, mut port) = if let Some(v6) = hostport.strip_prefix('[') {
        let (h, after) = v6.split_once(']').unwrap_or((v6, ""));
        (h.to_string(), after.strip_prefix(':').and_then(|p| p.parse().ok()))
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h.to_string(), p.parse().ok()),
            _ => (hostport.to_string(), None),
        }
    };
    host = decode(&host);
    let mut db = decode(path.trim_end_matches('/'));
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "host" | "socket" => host = decode(v),
            "port" => port = v.parse().ok().or(port),
            "dbname" => db = decode(v),
            _ => {}
        }
    }
    if db.is_empty() && backend == "postgres" {
        db = user; // PostgreSQL's default database is named after the user
    }
    let host = if host.is_empty() {
        "localhost".to_string()
    } else if host.starts_with('/') || host.contains('\\') {
        host.trim_end_matches('/').to_string() // socket path or directory: case matters
    } else {
        match host.to_ascii_lowercase().as_str() {
            "127.0.0.1" | "::1" => "localhost".to_string(),
            h => h.to_string(),
        }
    };
    Ok(format!("{backend}://{host}:{}/{db}", port.unwrap_or(default_port)))
}

/// 16 hex digits naming the endpoint of a database.
pub fn db_hash(key: &str) -> String {
    format!("{:016x}", fnv1a64(key.as_bytes()))
}

/// What an endpoint guards.
#[derive(Clone, Debug)]
pub enum Kind {
    Db(String),
    Port(u16),
}

impl Kind {
    pub fn db(url: &str) -> Result<Kind> {
        Ok(Kind::Db(db_hash(&db_key(url)?)))
    }
    fn name(&self) -> String {
        match self {
            Kind::Db(h) => format!("db-{h}"),
            Kind::Port(p) => format!("port-{p}"),
        }
    }
}

// ---------------------------------------------------------------- hello

/// Answer to `{"op":"hello"}`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Hello {
    pub elager: String,
    /// Commit the instance was built from ("a1b2c3d4e5[-dirty]"); empty for older builds.
    #[serde(default)]
    pub commit: String,
    pub pid: u32,
    /// Database URL without password.
    pub db: String,
    /// HTTP address (serve only).
    pub bind: Option<String>,
    /// serve | mcp | admin
    pub mode: String,
    pub readonly: bool,
    #[serde(default)]
    pub ai_readonly: bool,
    /// OS user running the instance.
    pub user: String,
    #[serde(default)]
    pub endpoint: String,
    /// connecting | ready | error: …
    #[serde(default)]
    pub state: String,
}

impl Hello {
    pub fn new(db: &str, bind: Option<std::net::SocketAddr>, mode: &str, readonly: bool, ai_readonly: bool) -> Hello {
        Hello {
            elager: env!("CARGO_PKG_VERSION").into(),
            commit: crate::buildinfo::commit(),
            pid: std::process::id(),
            db: db.into(),
            bind: bind.map(|b| b.to_string()),
            mode: mode.into(),
            readonly,
            ai_readonly,
            user: crate::domain::os_user(),
            endpoint: String::new(),
            state: "connecting".into(),
        }
    }

    /// Browser URL of the instance, if it has an HTTP server.
    pub fn url(&self) -> Option<String> {
        let b: std::net::SocketAddr = self.bind.as_deref()?.parse().ok()?;
        Some(if b.ip().is_unspecified() { format!("http://localhost:{}", b.port()) } else { format!("http://{b}") })
    }

    /// "PID 123, http://127.0.0.1:8484, Modus serve, Datenbank …"
    pub fn describe(&self) -> String {
        let at = self.url().unwrap_or_else(|| "ohne HTTP-Server".into());
        format!("PID {}, {at}, Modus {}, Datenbank {}", self.pid, self.mode, self.db)
    }
}

/// Life cycle of the instance behind an endpoint.
#[derive(Clone)]
pub enum State {
    Connecting,
    /// Still connecting, waiting for the noted reason (upgrade marker).
    Waiting(String),
    Ready(Shared),
    Failed(String),
}

impl State {
    fn label(&self) -> String {
        match self {
            State::Connecting => "connecting".into(),
            State::Waiting(note) => format!("connecting: {note}"),
            State::Ready(_) => "ready".into(),
            State::Failed(e) => format!("error: {e}"),
        }
    }
}

// ---------------------------------------------------------------- directories

fn home() -> PathBuf {
    std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

/// ElageR's state dir (survives logout and reboot): `$XDG_STATE_HOME/elager`
/// (`~/.local/state/elager`), macOS `~/Library/Application Support/ElageR`,
/// Windows `%LOCALAPPDATA%\ElageR`.
pub fn state_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ElageR")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/ElageR")
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home().join(".local/state"))
            .join("elager")
    }
}

/// Lock files (endpoint ownership, SQLite database lock).
pub fn lock_dir() -> PathBuf {
    state_dir().join("locks")
}

/// Creates a private directory (0700 on Unix).
pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("Verzeichnis {} nicht anlegbar", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("Rechte von {} nicht setzbar", dir.display()))?;
    }
    Ok(())
}

#[cfg(unix)]
fn uid() -> u32 {
    // SAFETY: getuid() has no preconditions.
    unsafe { libc::getuid() }
}

#[cfg(unix)]
fn user_run_dir() -> Option<PathBuf> {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(x) => Some(PathBuf::from(x).join("elager")),
        None => {
            let d = PathBuf::from(format!("/run/user/{}", uid()));
            d.is_dir().then(|| d.join("elager"))
        }
    }
}

/// Where this process binds its sockets.
#[cfg(unix)]
pub fn bind_dir() -> PathBuf {
    if let Some(r) = std::env::var_os("RUNTIME_DIRECTORY").filter(|v| !v.is_empty()) {
        // systemd passes a colon-separated list
        if let Some(first) = r.to_string_lossy().split(':').find(|s| !s.is_empty()) {
            return PathBuf::from(first);
        }
    }
    user_run_dir().unwrap_or_else(|| state_dir().join("run"))
}

/// A run dir only counts if it is ours and nobody else may write into it.
#[cfg(unix)]
fn dir_trusted(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match std::fs::metadata(dir) {
        Ok(m) if m.is_dir() && m.uid() == uid() && m.mode() & 0o022 == 0 => true,
        Ok(_) => {
            tracing::debug!("IPC-Verzeichnis {} gehört nicht diesem Benutzer oder ist für andere beschreibbar – ignoriert", dir.display());
            false
        }
        Err(_) => false,
    }
}

/// Run dirs where clients look for instances: own bind dir, the user's
/// runtime dir, `/run/elager` (system service with `RuntimeDirectory=elager`)
/// and the state dir fallback.
#[cfg(unix)]
pub fn lookup_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![bind_dir()];
    for d in [user_run_dir(), Some(PathBuf::from("/run/elager")), Some(state_dir().join("run"))].into_iter().flatten() {
        if !dirs.contains(&d) {
            dirs.push(d);
        }
    }
    dirs.retain(|d| dir_trusted(d));
    dirs
}

#[cfg(windows)]
fn pipe_name(kind: &Kind) -> PathBuf {
    // per user: pipes live in one global namespace
    let user = format!("{:08x}", fnv1a64(crate::domain::os_user().to_lowercase().as_bytes()) as u32);
    PathBuf::from(format!(r"\\.\pipe\elager-{user}-{}", kind.name()))
}

/// All addresses where an instance of `kind` may listen.
fn endpoints(kind: &Kind) -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        lookup_dirs().into_iter().map(|d| d.join(format!("{}.sock", kind.name()))).collect()
    }
    #[cfg(windows)]
    {
        vec![pipe_name(kind)]
    }
}

// ---------------------------------------------------------------- client side

/// Any bidirectional byte stream (Unix socket, named pipe).
pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

async fn connect(ep: &Path) -> std::io::Result<Box<dyn Io>> {
    #[cfg(unix)]
    {
        Ok(Box::new(tokio::net::UnixStream::connect(ep).await?))
    }
    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ClientOptions;
        const ERROR_PIPE_BUSY: i32 = 231;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match ClientOptions::new().open(ep) {
                Ok(c) => return Ok(Box::new(c)),
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline => {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// Result of asking an endpoint.
pub enum Probe {
    /// An instance answered.
    Running(Hello),
    /// Something listens but gave no valid answer (starting up, hanging).
    Busy,
    /// Nobody there.
    Absent,
}

/// One line of at most [`LINE_LIMIT`] bytes (None: EOF, error, too long, timeout).
async fn read_line_limited<R: AsyncBufRead + Unpin>(r: &mut R, wait: Option<Duration>) -> Option<String> {
    let mut buf = Vec::new();
    let mut limited = (&mut *r).take(LINE_LIMIT);
    let read = limited.read_until(b'\n', &mut buf);
    let n = match wait {
        Some(w) => tokio::time::timeout(w, read).await.ok()?.ok()?,
        None => read.await.ok()?,
    };
    if n == 0 || (buf.last() != Some(&b'\n') && n as u64 >= LINE_LIMIT) {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

async fn read_json_line<R: AsyncBufRead + Unpin>(r: &mut R, wait: Duration) -> Option<J> {
    serde_json::from_str(&read_line_limited(r, Some(wait)).await?).ok()
}

async fn probe_endpoint(ep: &Path) -> Probe {
    let s = match tokio::time::timeout(Duration::from_secs(2), connect(ep)).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => return Probe::Absent,
        // e.g. a socket of another user: somebody is there
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::PermissionDenied => return Probe::Busy,
        Ok(Err(_)) => return Probe::Absent,
        Err(_) => return Probe::Busy,
    };
    let (r, mut w) = tokio::io::split(s);
    if w.write_all(b"{\"op\":\"hello\"}\n").await.is_err() {
        return Probe::Busy;
    }
    let _ = w.flush().await;
    match read_json_line(&mut BufReader::new(r), Duration::from_secs(3)).await.and_then(|v| serde_json::from_value::<Hello>(v).ok()) {
        Some(mut h) => {
            if h.endpoint.is_empty() {
                h.endpoint = ep.display().to_string();
            }
            Probe::Running(h)
        }
        None => Probe::Busy,
    }
}

/// Asks every endpoint of `kind`; a running instance wins over a busy one.
pub async fn probe(kind: &Kind) -> Probe {
    let mut busy = false;
    for ep in endpoints(kind) {
        match probe_endpoint(&ep).await {
            Probe::Running(h) => return Probe::Running(h),
            Probe::Busy => busy = true,
            Probe::Absent => {}
        }
    }
    if busy {
        Probe::Busy
    } else {
        Probe::Absent
    }
}

/// The running instance of `kind`, if one answers.
pub async fn running(kind: &Kind) -> Option<Hello> {
    match probe(kind).await {
        Probe::Running(h) => Some(h),
        _ => None,
    }
}

// ---------------------------------------------------------------- claiming

/// An endpoint this process owns (not yet answering).
pub struct Claim {
    #[cfg(unix)]
    name: String,
    #[cfg(unix)]
    lock: std::fs::File,
    #[cfg(unix)]
    sock: Option<Bound>,
    #[cfg(windows)]
    endpoint: PathBuf,
    #[cfg(windows)]
    first: tokio::net::windows::named_pipe::NamedPipeServer,
}

#[cfg(unix)]
struct Bound {
    path: PathBuf,
    listener: tokio::net::UnixListener,
    ino: (u64, u64),
}

/// Binds `<bind dir>/<name>.sock`, replacing whatever is there (the caller
/// holds the endpoint lock, so a file found there is stale).
#[cfg(unix)]
fn bind_socket(name: &str) -> Result<Bound> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = bind_dir();
    ensure_private_dir(&dir).context("IPC-Verzeichnis")?;
    let path = dir.join(format!("{name}.sock"));
    if std::fs::symlink_metadata(&path).is_ok() {
        std::fs::remove_file(&path).with_context(|| format!("Veralteter IPC-Socket {} nicht entfernbar", path.display()))?;
        tracing::info!("Veralteten IPC-Socket {} entfernt", path.display());
    }
    let listener = tokio::net::UnixListener::bind(&path).with_context(|| format!("IPC-Socket {} nicht anlegbar", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let m = std::fs::metadata(&path)?;
    Ok(Bound { path, listener, ino: (m.dev(), m.ino()) })
}

/// Records who holds an endpoint lock and where it listens.
#[cfg(unix)]
fn write_lock_info(lock: &std::fs::File, endpoint: Option<&Path>) {
    use std::io::{Seek, Write};
    let mut f = lock;
    let info = json!({"pid": std::process::id(), "endpoint": endpoint.map(|p| p.display().to_string())});
    let _ = f.set_len(0);
    let _ = f.seek(std::io::SeekFrom::Start(0));
    let _ = writeln!(f, "{info}");
}

impl Claim {
    /// Claims the endpoint of `kind`. `Ok(Err(hello))`: another instance holds
    /// it (None: it does not answer). `Err`: no IPC possible here (no lock dir …).
    pub async fn acquire(kind: &Kind) -> Result<std::result::Result<Claim, Option<Hello>>> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            use std::os::unix::io::AsRawFd;
            // an instance may listen in any of the candidate dirs
            if let Probe::Running(h) = probe(kind).await {
                return Ok(Err(Some(h)));
            }
            let name = kind.name();
            let dir = lock_dir();
            ensure_private_dir(&dir)?;
            let lock_path = dir.join(format!("{name}.lock"));
            let lock = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(&lock_path)
                .with_context(|| format!("Sperrdatei {} nicht anlegbar", lock_path.display()))?;
            // SAFETY: valid open file descriptor; flock has no other preconditions.
            if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                let e = std::io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::EWOULDBLOCK) {
                    return Err(e).with_context(|| format!("Sperre {} nicht setzbar", lock_path.display()));
                }
                // the holder wrote its endpoint into the lock file; it may still be starting
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    let info: Option<J> = std::fs::read_to_string(&lock_path).ok().and_then(|s| serde_json::from_str(s.trim()).ok());
                    if let Some(ep) = info.as_ref().and_then(|i| i.get("endpoint")).and_then(|e| e.as_str()) {
                        if let Probe::Running(h) = probe_endpoint(Path::new(ep)).await {
                            return Ok(Err(Some(h)));
                        }
                    }
                    if let Probe::Running(h) = probe(kind).await {
                        return Ok(Err(Some(h)));
                    }
                    if Instant::now() > deadline {
                        return Ok(Err(None));
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
            // We own the name. Without a socket (hardened service, run dir
            // missing) the lock still counts; the server retries binding.
            let sock = match bind_socket(&name) {
                Ok(b) => Some(b),
                Err(e) => {
                    tracing::warn!("IPC vorerst aus: {e:#}");
                    None
                }
            };
            write_lock_info(&lock, sock.as_ref().map(|b| b.path.as_path()));
            Ok(Ok(Claim { name, lock, sock }))
        }
        #[cfg(windows)]
        {
            use tokio::net::windows::named_pipe::ServerOptions;
            const ERROR_ACCESS_DENIED: i32 = 5;
            const ERROR_PIPE_BUSY: i32 = 231;
            let ep = pipe_name(kind);
            match ServerOptions::new().first_pipe_instance(true).create(&ep) {
                Ok(first) => Ok(Ok(Claim { endpoint: ep, first })),
                // the pipe exists already: somebody holds it
                Err(e) if matches!(e.raw_os_error(), Some(ERROR_ACCESS_DENIED) | Some(ERROR_PIPE_BUSY)) => {
                    let deadline = Instant::now() + Duration::from_secs(3);
                    loop {
                        if let Probe::Running(h) = probe_endpoint(&ep).await {
                            return Ok(Err(Some(h)));
                        }
                        if Instant::now() > deadline {
                            return Ok(Err(None));
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
                Err(e) => Err(e).with_context(|| format!("Named Pipe {} nicht anlegbar", ep.display())),
            }
        }
    }

    /// Starts answering on the endpoint. `mcp`: this endpoint offers MCP
    /// sessions once `state` is ready.
    pub fn serve(self, hello: Hello, state: watch::Receiver<State>, mcp: bool) -> Guard {
        #[cfg(unix)]
        {
            let Claim { name, lock, sock } = self;
            let current = Arc::new(std::sync::Mutex::new(sock.as_ref().map(|b| (b.path.clone(), b.ino))));
            let shown = Arc::new(std::sync::Mutex::new(sock.as_ref().map(|b| b.path.clone())));
            let ctx = Arc::new(Ctx { hello, state, mcp, endpoint: shown.clone() });
            let cur = current.clone();
            let lock = Arc::new(lock);
            let lock2 = lock.clone();
            let task = tokio::spawn(async move {
                let mut listener = sock.map(|b| b.listener);
                let mut tick = tokio::time::interval(SOCKET_CHECK);
                tick.tick().await;
                let mut warned = false;
                loop {
                    tokio::select! {
                        acc = async { match &listener { Some(l) => l.accept().await, None => std::future::pending().await } } => match acc {
                            Ok((s, _)) => {
                                // only the same OS user may talk to us
                                match s.peer_cred() {
                                    Ok(c) if c.uid() == uid() => {
                                        tokio::spawn(handle_conn(s, ctx.clone()));
                                    }
                                    Ok(c) => tracing::warn!("IPC: Verbindung von fremder UID {} abgewiesen", c.uid()),
                                    Err(e) => tracing::warn!("IPC: Absender nicht prüfbar ({e}) – abgewiesen"),
                                }
                            }
                            Err(e) => {
                                tracing::warn!("IPC: {e}");
                                tokio::time::sleep(Duration::from_millis(200)).await;
                            }
                        },
                        _ = tick.tick() => {
                            // a logout may have wiped /run/user/<uid>, or someone removed the socket
                            let ok = cur.lock().unwrap().as_ref().is_some_and(|(p, ino)| socket_is(p, *ino));
                            if !ok {
                                match bind_socket(&name) {
                                    Ok(b) => {
                                        tracing::info!("IPC-Socket {} neu angelegt", b.path.display());
                                        write_lock_info(&lock2, Some(&b.path));
                                        *cur.lock().unwrap() = Some((b.path.clone(), b.ino));
                                        *shown.lock().unwrap() = Some(b.path.clone());
                                        listener = Some(b.listener);
                                        warned = false;
                                    }
                                    Err(e) if !warned => {
                                        tracing::warn!("IPC weiter aus: {e:#}");
                                        warned = true;
                                    }
                                    Err(_) => {}
                                }
                            }
                        }
                    }
                }
            });
            Guard { task, current, _lock: lock }
        }
        #[cfg(windows)]
        {
            let Claim { endpoint, first } = self;
            let shown = Arc::new(std::sync::Mutex::new(Some(endpoint.clone())));
            let ctx = Arc::new(Ctx { hello, state, mcp, endpoint: shown });
            let name = endpoint.clone();
            let task = tokio::spawn(async move {
                let mut server = first;
                loop {
                    if let Err(e) = server.connect().await {
                        tracing::warn!("IPC: {e}");
                        // this instance is unusable now: replace it
                        server = next_pipe(&name).await;
                        continue;
                    }
                    let next = next_pipe(&name).await;
                    let conn = std::mem::replace(&mut server, next);
                    tokio::spawn(handle_conn(conn, ctx.clone()));
                }
            });
            Guard { task, endpoint }
        }
    }
}

/// Next instance of our pipe; retries with backoff instead of giving up.
#[cfg(windows)]
async fn next_pipe(name: &Path) -> tokio::net::windows::named_pipe::NamedPipeServer {
    use tokio::net::windows::named_pipe::ServerOptions;
    let mut delay = Duration::from_millis(100);
    loop {
        match ServerOptions::new().create(name) {
            Ok(s) => return s,
            Err(e) => {
                tracing::warn!("IPC: neue Pipe-Instanz nicht anlegbar ({e}), neuer Versuch in {} ms", delay.as_millis());
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(5));
            }
        }
    }
}

#[cfg(unix)]
fn socket_is(path: &Path, ino: (u64, u64)) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path).is_ok_and(|m| (m.dev(), m.ino()) == ino)
}

#[cfg(unix)]
type CurrentSocket = Arc<std::sync::Mutex<Option<(PathBuf, (u64, u64))>>>;

/// Keeps the endpoint while alive; removes the socket on drop.
pub struct Guard {
    task: tokio::task::JoinHandle<()>,
    #[cfg(unix)]
    current: CurrentSocket,
    #[cfg(unix)]
    _lock: Arc<std::fs::File>,
    #[cfg(windows)]
    endpoint: PathBuf,
}

impl Guard {
    /// Where the endpoint currently listens (None: IPC off for now).
    pub fn endpoint(&self) -> Option<PathBuf> {
        #[cfg(unix)]
        {
            self.current.lock().unwrap().as_ref().map(|(p, _)| p.clone())
        }
        #[cfg(windows)]
        {
            Some(self.endpoint.clone())
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        self.task.abort();
        #[cfg(unix)]
        {
            // only our own socket (the lock file stays: removing it would race)
            if let Some((p, ino)) = self.current.lock().unwrap().as_ref() {
                if socket_is(p, *ino) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }
}

/// Set once the instance shuts down in order (see [`announce_shutdown`]).
fn shutdown_flag() -> &'static watch::Sender<bool> {
    static FLAG: std::sync::OnceLock<watch::Sender<bool>> = std::sync::OnceLock::new();
    FLAG.get_or_init(|| watch::channel(false).0)
}

/// Orderly shutdown (SIGTERM, Ctrl-C): every open MCP session over IPC gets
/// `{"bye":"stopped"}` and is closed, so its proxy knows the stop was meant
/// and waits for a new instance instead of reporting a crash.
pub fn announce_shutdown() {
    shutdown_flag().send_replace(true);
}

/// Turns true when the instance shuts down in order: long-lived answers (`/mcp/events`)
/// end then, so the graceful shutdown does not wait for them.
pub fn shutdown_watch() -> watch::Receiver<bool> {
    shutdown_flag().subscribe()
}

/// Serves one MCP session; its answers pass through here so that a
/// shutdown notice can be put in between whole lines.
async fn serve_mcp<R, W>(st: &Shared, session: &crate::mcp::Session, r: R, mut w: W)
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let (inner, outer) = tokio::io::duplex(64 * 1024);
    let mut outer = BufReader::new(outer);
    let serve = crate::mcp::serve_lines(st, session, r, inner);
    tokio::pin!(serve);
    let mut serving = true;
    let mut bye = shutdown_flag().subscribe();
    let mut buf = Vec::new();
    loop {
        tokio::select! {
            // ends with the client's stream; dropping the writer ends `outer` after the last answer
            res = &mut serve, if serving => {
                serving = false;
                if let Err(e) = res {
                    tracing::warn!("MCP-Sitzung über IPC: {e:#}");
                }
            }
            // cancel safe: a partly read line stays in buf
            n = outer.read_until(b'\n', &mut buf) => match n {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if w.write_all(&buf).await.is_err() || w.flush().await.is_err() {
                        break;
                    }
                    buf.clear();
                }
            },
            _ = async { let _ = bye.wait_for(|b| *b).await; } => {
                let _ = write_line(&mut w, &json!({"bye": "stopped"})).await;
                break;
            }
        }
    }
}

struct Ctx {
    hello: Hello,
    state: watch::Receiver<State>,
    mcp: bool,
    endpoint: Arc<std::sync::Mutex<Option<PathBuf>>>,
}

async fn write_line<W: AsyncWrite + Unpin>(w: &mut W, v: &J) -> std::io::Result<()> {
    w.write_all(format!("{v}\n").as_bytes()).await?;
    w.flush().await
}

async fn handle_conn<S: Io + 'static>(s: S, ctx: Arc<Ctx>) {
    let (r, mut w) = tokio::io::split(s);
    let mut r = BufReader::new(r);
    let Some(req) = read_json_line(&mut r, Duration::from_secs(10)).await else {
        let _ = write_line(&mut w, &json!({"error": "Ungültige Anfrage"})).await;
        return;
    };
    match req.get("op").and_then(|o| o.as_str()).unwrap_or("") {
        "hello" => {
            let mut h = ctx.hello.clone();
            h.state = ctx.state.borrow().label();
            if let Some(p) = ctx.endpoint.lock().unwrap().as_ref() {
                h.endpoint = p.display().to_string();
            }
            let _ = write_line(&mut w, &serde_json::to_value(&h).unwrap_or(J::Null)).await;
        }
        "mcp" => {
            if !ctx.mcp {
                let _ = write_line(&mut w, &json!({"error": format!("Diese ElageR-Instanz (Modus {}) bietet hier kein MCP an", ctx.hello.mode)})).await;
                return;
            }
            let st = match ready(&ctx).await {
                Ok(st) => st,
                Err(Some(e)) => {
                    let _ = write_line(&mut w, &json!({ "error": e })).await;
                    return;
                }
                Err(None) => return,
            };
            let session = crate::mcp::Session {
                readonly: req.get("readonly").and_then(|v| v.as_bool()).unwrap_or(false),
                ai_user: req.get("ai_user").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).map(String::from),
                user: req.get("user").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).map(String::from),
            };
            if write_line(&mut w, &json!({"ok": true})).await.is_err() {
                return;
            }
            tracing::info!("MCP-Sitzung über IPC geöffnet");
            serve_mcp(&st, &session, r, w).await;
            tracing::info!("MCP-Sitzung über IPC beendet");
        }
        "user" => {
            let op = match serde_json::from_value::<crate::auth::UserOp>(req.get("user").cloned().unwrap_or(J::Null)) {
                Ok(op) => op,
                Err(e) => {
                    let _ = write_line(&mut w, &json!({"error": format!("Ungültiger Benutzerbefehl: {e}")})).await;
                    return;
                }
            };
            let st = match ready(&ctx).await {
                Ok(st) => st,
                Err(Some(e)) => {
                    let _ = write_line(&mut w, &json!({ "error": e })).await;
                    return;
                }
                Err(None) => return,
            };
            let answer = match crate::auth::run_op(&st.db, Some(&st.auth), op).await {
                Ok(text) => json!({"ok": true, "result": text}),
                Err(e) => json!({"error": crate::db::user_error(e).to_string()}),
            };
            let _ = write_line(&mut w, &answer).await;
        }
        op => {
            let _ = write_line(&mut w, &json!({"error": format!("Unbekannte Operation '{op}'")})).await;
        }
    }
}

/// Waits until the instance is ready (Err(None): the state channel closed,
/// Err(Some): the message for the client).
async fn ready(ctx: &Ctx) -> std::result::Result<Shared, Option<String>> {
    let mut rx = ctx.state.clone();
    let wait = start_wait();
    let waited = tokio::time::timeout(wait, rx.wait_for(|s| !matches!(s, State::Connecting | State::Waiting(_))))
        .await
        .map(|r| r.map(|s| s.clone()));
    let st = match waited {
        Ok(Ok(s)) => s,
        Ok(Err(_)) => return Err(None),
        Err(_) => {
            let why = match &*ctx.state.borrow() {
                State::Waiting(note) => format!(" ({note})"),
                _ => String::new(),
            };
            return Err(Some(format!("Die ElageR-Instanz ist nach {} s noch nicht bereit{why}", wait.as_secs())));
        }
    };
    match st {
        State::Ready(st) => Ok(st),
        State::Failed(e) => Err(Some(e)),
        State::Connecting | State::Waiting(_) => unreachable!(),
    }
}

/// Sends a user command (`elager user …`) to the running instance of `kind`;
/// returns the text to print.
pub async fn user_request(kind: &Kind, op: &crate::auth::UserOp) -> Result<String> {
    let req = json!({"op": "user", "user": op});
    for ep in endpoints(kind) {
        let Ok(Ok(s)) = tokio::time::timeout(Duration::from_secs(2), connect(&ep)).await else { continue };
        let (r, mut w) = tokio::io::split(s);
        write_line(&mut w, &req).await.context("IPC zur ElageR-Instanz")?;
        let ans = read_json_line(&mut BufReader::new(r), start_wait() + Duration::from_secs(30))
            .await
            .context("Die ElageR-Instanz hat nicht geantwortet")?;
        if let Some(e) = ans.get("error").and_then(|e| e.as_str()) {
            bail!("{e}");
        }
        return Ok(ans.get("result").and_then(|v| v.as_str()).unwrap_or("").to_string());
    }
    bail!("Die laufende ElageR-Instanz ist über IPC nicht erreichbar")
}

// ---------------------------------------------------------------- MCP client

/// What `elager --mcp` needs to find or start the instance.
pub struct ProxyOpts {
    pub kind: Kind,
    /// Session restriction asked by the client (`--readonly`/`--ai-readonly`).
    pub readonly: bool,
    pub ai_user: Option<String>,
    /// Whose GUI tabs the AI steers (`--user`); None: the instance's user.
    pub user: Option<String>,
    /// Neutral options for a server started on demand; secrets in `envs`.
    pub args: Vec<std::ffi::OsString>,
    pub envs: Vec<(&'static str, String)>,
    /// Log file of a server started on demand (for messages).
    pub log: PathBuf,
    /// HTTP address a server started on demand would take (configured or default).
    pub bind: Option<std::net::SocketAddr>,
}

type Rx = tokio::io::Lines<BufReader<tokio::io::ReadHalf<Box<dyn Io>>>>;
type Tx = tokio::io::WriteHalf<Box<dyn Io>>;

/// How often the first start of a session may start a server (transient failures only).
const START_ATTEMPTS: u32 = 2;

/// Finds the running instance; at the first start of a session (and only
/// there) starts one in the background if none runs, at most
/// [`START_ATTEMPTS`] times. A lasting failure ([`crate::daemon::Lasting`],
/// told by the exit code of the start) is not retried.
pub async fn find_or_start(o: &ProxyOpts) -> Result<Hello> {
    let deadline = Instant::now() + base_wait();
    let mut attempts = 0;
    loop {
        match probe(&o.kind).await {
            Probe::Running(h) => return Ok(h),
            // locked, but not answering yet: probably just starting
            Probe::Busy if Instant::now() < deadline => tokio::time::sleep(Duration::from_millis(200)).await,
            Probe::Busy => bail!("Die ElageR-Instanz dieser Datenbank antwortet nicht auf dem IPC-Kanal"),
            Probe::Absent => {
                attempts += 1;
                tracing::info!("Keine ElageR-Instanz für diese Datenbank – starte 'elager serve' im Hintergrund");
                match spawn_serve(o).await {
                    Ok(h) => return Ok(h),
                    Err(e) if attempts < START_ATTEMPTS && e.downcast_ref::<crate::daemon::Lasting>().is_none() => {
                        tracing::warn!("{e:#} – neuer Versuch");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    Err(e) => return Err(e.context("MCP braucht eine laufende ElageR-Instanz")),
                }
            }
        }
    }
}

async fn open_session(endpoint: &str, o: &ProxyOpts) -> Result<(Rx, Tx)> {
    let s = connect(Path::new(endpoint)).await.with_context(|| format!("ElageR-Instanz unter {endpoint} nicht erreichbar"))?;
    let (r, mut w) = tokio::io::split(s);
    let mut r = BufReader::new(r);
    let mut req = json!({"op": "mcp", "readonly": o.readonly});
    if let Some(u) = &o.ai_user {
        req["ai_user"] = J::String(u.clone());
    }
    if let Some(u) = &o.user {
        req["user"] = J::String(u.clone());
    }
    write_line(&mut w, &req).await.context("Anfrage an die ElageR-Instanz fehlgeschlagen")?;
    // the instance may still be opening its database
    match read_json_line(&mut r, start_wait() + Duration::from_secs(5)).await {
        Some(v) if v.get("ok").and_then(|o| o.as_bool()) == Some(true) => Ok((r.lines(), w)),
        Some(v) => bail!("ElageR-Instanz lehnt MCP ab: {}", v.get("error").and_then(|e| e.as_str()).unwrap_or("unbekannter Grund")),
        None => bail!("ElageR-Instanz unter {endpoint} antwortet nicht"),
    }
}

const REINIT_ID: &str = "elager-proxy-reinit";

/// A request sent to the instance and not answered yet.
#[derive(Debug, PartialEq)]
struct Pending {
    id: J,
    method: String,
}

/// Notes requests (for error answers after a disconnect) and the handshake (for replay).
fn track(m: &J, pending: &mut Vec<Pending>, init: &mut Option<J>, initialized: &mut bool) {
    if let J::Array(a) = m {
        for x in a {
            track(x, pending, init, initialized);
        }
        return;
    }
    let method = m.get("method").and_then(|v| v.as_str());
    match method {
        Some("initialize") => *init = Some(m.clone()),
        Some("notifications/initialized") => *initialized = true,
        _ => {}
    }
    if let (Some(method), Some(id)) = (method, m.get("id")) {
        pending.push(Pending { id: id.clone(), method: method.into() });
    }
}

fn answered(m: &J, pending: &mut Vec<Pending>) {
    match m {
        J::Array(a) => a.iter().for_each(|x| answered(x, pending)),
        _ => {
            if let Some(id) = m.get("id") {
                pending.retain(|p| &p.id != id);
            }
        }
    }
}

/// Answer to a request the instance received but did not answer before the
/// connection broke. A tool call may already have changed the database (a
/// booking committed just before), so the client must not simply repeat it.
fn lost_message(method: &str) -> &'static str {
    if method == "tools/call" {
        "Verbindung zur ElageR-Instanz während der Ausführung verloren – Ergebnis unbekannt. Vor einer Wiederholung prüfen, \
         ob die Änderung schon ausgeführt ist (z. B. mit recent_movements oder audit_trail)."
    } else {
        "Die ElageR-Instanz wurde beendet – Anfrage bitte wiederholen, sobald sie wieder läuft"
    }
}

fn rpc_error(id: &J, msg: &str) -> J {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": msg}})
}

/// Is this line of the instance its shutdown notice (never forwarded)?
fn is_bye(m: &J) -> bool {
    m.get("bye").is_some() && m.get("jsonrpc").is_none()
}

/// Error answers to a client message no instance received (never sent, so
/// repeating it is safe). A batch gets one array, as JSON-RPC 2.0 asks.
fn refusal(line: &str, msg: &str) -> Option<J> {
    let m = serde_json::from_str::<J>(line).ok()?;
    if matches!(&m, J::Array(a) if a.is_empty()) {
        return Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32600, "message": "Invalid Request: leeres Batch"}}));
    }
    let mut ids = Vec::new();
    let (mut i, mut d) = (None, false);
    track(&m, &mut ids, &mut i, &mut d);
    let errs: Vec<J> = ids.iter().map(|p| rpc_error(&p.id, msg)).collect();
    match m {
        J::Array(_) => (!errs.is_empty()).then_some(J::Array(errs)),
        _ => errs.into_iter().next(),
    }
}

/// Answers a client message with an error while no instance is connected.
async fn refuse_line<W: AsyncWrite + Unpin>(out: &mut W, line: &str, msg: &str) -> std::io::Result<()> {
    match refusal(line, msg) {
        Some(v) => write_line(out, &v).await,
        None => Ok(()),
    }
}

/// Said to client requests while the proxy waits for an instance.
const NO_INSTANCE: &str = "Keine Verbindung zur ElageR-Instanz dieser Datenbank – sie wurde beendet oder startet neu. MCP verbindet \
     sich von selbst wieder, sobald sie läuft (z. B. nach 'elager serve' oder 'systemctl --user start elager'). Anfrage dann bitte wiederholen.";

/// Waits for an instance of the database to come back – it never starts one
/// itself (a server stopped on purpose stays stopped, and a systemd unit
/// starting at the same moment is not raced) – then replays the MCP
/// handshake. Meanwhile client requests get an error. None: stdin closed.
async fn reconnect<R, W>(o: &ProxyOpts, stdin: &mut tokio::io::Lines<R>, out: &mut W, init: &Option<J>, initialized: bool) -> Result<Option<(Rx, Tx)>>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut delay = Duration::ZERO;
    let mut said = false;
    loop {
        let wait = delay;
        let attempt = async move {
            tokio::time::sleep(wait).await;
            let h = match probe(&o.kind).await {
                Probe::Running(h) => h,
                _ => return Ok(None),
            };
            let (mut rx, mut tx) = open_session(&h.endpoint, o).await?;
            if let Some(i) = init {
                let mut i = i.clone();
                i["id"] = J::String(REINIT_ID.into());
                write_line(&mut tx, &i).await?;
                let replayed = tokio::time::timeout(base_wait(), async {
                    while let Ok(Some(l)) = rx.next_line().await {
                        if serde_json::from_str::<J>(&l).ok().and_then(|m| m.get("id").cloned()) == Some(J::String(REINIT_ID.into())) {
                            return true;
                        }
                    }
                    false
                })
                .await;
                if replayed != Ok(true) {
                    bail!("MCP-Handshake mit der neuen ElageR-Instanz fehlgeschlagen");
                }
                if initialized {
                    write_line(&mut tx, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await?;
                }
            }
            Ok::<_, anyhow::Error>(Some((h, rx, tx)))
        };
        tokio::pin!(attempt);
        let res = loop {
            tokio::select! {
                r = &mut attempt => break r,
                line = stdin.next_line() => match line {
                    Ok(Some(l)) => refuse_line(out, &l, NO_INSTANCE).await?,
                    _ => return Ok(None),
                },
            }
        };
        match res {
            Ok(Some((h, rx, tx))) => {
                tracing::info!("Wieder mit der ElageR-Instanz verbunden ({})", h.describe());
                return Ok(Some((rx, tx)));
            }
            Ok(None) => {
                if !said {
                    tracing::info!("Keine ElageR-Instanz für diese Datenbank – warte, bis eine läuft (MCP startet keine selbst neu)");
                    said = true;
                }
            }
            // e.g. the new instance failed to open the database; it ends by itself
            Err(e) => tracing::warn!("Neuverbindung fehlgeschlagen: {e:#}"),
        }
        delay = (delay * 2).clamp(Duration::from_millis(500), Duration::from_secs(5));
    }
}

/// Said to client requests that wait for the first start longer than [`base_wait`].
const STILL_STARTING: &str =
    "Die ElageR-Instanz startet noch (z. B. Warten auf ein Upgrade der Datenbank-Erweiterung) – bitte gleich noch einmal versuchen";

/// Proxies stdin/stdout to the MCP stream of the instance until stdin closes.
/// If the instance goes away, pending requests get a JSON-RPC error and the
/// proxy waits for an instance to come back (see [`reconnect`]) and replays
/// the handshake. Only the first connect may start a server.
pub async fn mcp_proxy(o: &ProxyOpts) -> Result<()> {
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();
    let (mut init, mut initialized) = (None, false);
    // the client may talk before the instance is there: its lines wait here;
    // after waiting base_wait() each gets an error instead of running into the client's timeout
    let mut early: Vec<(Instant, String)> = Vec::new();
    let first = async {
        let h = find_or_start(o).await?;
        tracing::info!("MCP über die laufende ElageR-Instanz ({}) · IPC {}", h.describe(), h.endpoint);
        open_session(&h.endpoint, o).await
    };
    tokio::pin!(first);
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut stdin_open = true;
    let first = loop {
        tokio::select! {
            r = &mut first => break r,
            line = stdin.next_line(), if stdin_open => match line {
                Ok(Some(l)) if l.trim().is_empty() => {}
                Ok(Some(l)) => early.push((Instant::now(), l)),
                _ => stdin_open = false,
            },
            _ = tick.tick(), if !early.is_empty() => {
                while early.first().is_some_and(|(t, _)| t.elapsed() >= base_wait()) {
                    let (_, l) = early.remove(0);
                    refuse_line(&mut out, &l, STILL_STARTING).await?;
                }
            }
        }
    };
    let (rx, mut tx) = match first {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("{e:#}");
            for (_, l) in early.drain(..) {
                refuse_line(&mut out, &l, &msg).await?;
            }
            return Err(e);
        }
    };
    let mut pending: Vec<Pending> = Vec::new();
    for (_, l) in early.drain(..) {
        if let Ok(m) = serde_json::from_str::<J>(&l) {
            track(&m, &mut pending, &mut init, &mut initialized);
        }
        tx.write_all(format!("{l}\n").as_bytes()).await?;
    }
    tx.flush().await?;
    if !stdin_open {
        let _ = tx.shutdown().await;
    }
    let mut conn = Some((rx, tx));
    loop {
        let (mut rx, mut tx) = match conn.take() {
            Some(c) => c,
            None => match reconnect(o, &mut stdin, &mut out, &init, initialized).await? {
                Some(c) => c,
                None => return Ok(()),
            },
        };
        let mut bye = false;
        let client_done = !stdin_open
            || loop {
                tokio::select! {
                    line = stdin.next_line() => match line {
                        Ok(Some(l)) => {
                            if l.trim().is_empty() {
                                continue;
                            }
                            if let Ok(m) = serde_json::from_str::<J>(&l) {
                                track(&m, &mut pending, &mut init, &mut initialized);
                            }
                            if tx.write_all(format!("{l}\n").as_bytes()).await.is_err() || tx.flush().await.is_err() {
                                break false;
                            }
                        }
                        _ => {
                            // stdin closed: the instance answers what is pending and then closes
                            let _ = tx.shutdown().await;
                            break true;
                        }
                    },
                    line = rx.next_line() => match line {
                        Ok(Some(l)) => {
                            let m = serde_json::from_str::<J>(&l).ok();
                            // the instance shuts down in order
                            if m.as_ref().is_some_and(is_bye) {
                                bye = true;
                                break false;
                            }
                            if let Some(m) = &m {
                                answered(m, &mut pending);
                            }
                            out.write_all(format!("{l}\n").as_bytes()).await?;
                            out.flush().await?;
                        }
                        _ => break false,
                    },
                }
            };
        if client_done {
            let _ = tokio::time::timeout(base_wait(), async {
                while let Ok(Some(l)) = rx.next_line().await {
                    if serde_json::from_str::<J>(&l).ok().is_some_and(|m| is_bye(&m)) {
                        break;
                    }
                    if out.write_all(format!("{l}\n").as_bytes()).await.is_err() {
                        break;
                    }
                    let _ = out.flush().await;
                }
            })
            .await;
            return Ok(());
        }
        if bye {
            tracing::info!("Die ElageR-Instanz wurde beendet – warte auf eine neue (MCP startet keine selbst neu)");
        } else {
            tracing::warn!("Verbindung zur ElageR-Instanz verloren – warte auf eine laufende Instanz");
        }
        for p in pending.drain(..) {
            write_line(&mut out, &rpc_error(&p.id, lost_message(&p.method))).await?;
        }
    }
}

/// Starts `elager serve` in the background (same executable) and waits until
/// it answers on the database endpoint (at most [`start_wait`]). Without an
/// explicit `--bind` and with the configured port taken (usually by the
/// instance of another database), the server runs without HTTP (`--ipc-only`).
/// A start that ends with a lasting exit code gives [`crate::daemon::Lasting`].
pub async fn spawn_serve(o: &ProxyOpts) -> Result<Hello> {
    let exe = std::env::current_exe().context("Programmpfad nicht ermittelbar")?;
    let mut cmd = tokio::process::Command::new(&exe);
    cmd.arg("serve").arg("--no-browser");
    let explicit_bind = o.args.iter().any(|a| a == "--bind");
    if let Some(b) = o.bind.filter(|b| !explicit_bind && crate::daemon::port_in_use(*b)) {
        tracing::info!("Port {} ist belegt – der Server für diese Datenbank läuft ohne HTTP, nur für MCP über IPC", b.port());
        cmd.arg("--ipc-only");
    }
    cmd.args(&o.args)
        .envs(o.envs.iter().map(|(k, v)| (*k, v.as_str())))
        // nobody sits in front of this start: no desktop notification, and an
        // old ElageR on the port does not count as "already running"
        .env(crate::daemon::MCP_SPAWN_ENV, "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().with_context(|| format!("{} serve ließ sich nicht starten", exe.display()))?;
    let wait = start_wait();
    let deadline = Instant::now() + wait;
    let mut exited_ok = false;
    loop {
        if !exited_ok {
            if let Some(status) = child.try_wait()? {
                if status.success() {
                    exited_ok = true;
                } else {
                    // perhaps another client started the server at the same moment
                    if let Some(h) = running(&o.kind).await {
                        return Ok(h);
                    }
                    let out = child.wait_with_output().await?;
                    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
                    let text: Vec<&str> = text.lines().map(|l| l.strip_prefix("Fehler: ").unwrap_or(l)).collect();
                    let msg = format!("ElageR-Server ließ sich nicht starten ({status}): {}", text.join("\n").trim());
                    return Err(match status.code() {
                        Some(code) if crate::daemon::lasting_exit(Some(code)) => crate::daemon::Lasting { code, msg }.into(),
                        _ => anyhow::anyhow!(msg),
                    });
                }
            }
        }
        // wait for the starter to finish too, so its output pipe stays open
        if exited_ok {
            if let Some(h) = running(&o.kind).await {
                return Ok(h);
            }
        }
        if Instant::now() > deadline {
            bail!("ElageR-Server antwortet nach {} s nicht auf dem IPC-Kanal (Log: {})", wait.as_secs(), o.log.display());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

// ---------------------------------------------------------------- status

/// `elager status`: lists the running instances.
pub async fn status() -> Result<()> {
    let mut eps: Vec<PathBuf> = Vec::new();
    #[cfg(unix)]
    for d in lookup_dirs() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with("db-") && n.ends_with(".sock") {
                    eps.push(e.path());
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let prefix = pipe_name(&Kind::Db(String::new())).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if let Ok(rd) = std::fs::read_dir(r"\\.\pipe\") {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with(&prefix) {
                    eps.push(PathBuf::from(r"\\.\pipe\").join(e.file_name()));
                }
            }
        }
    }
    eps.sort();
    let mut n = 0;
    for ep in eps {
        match probe_endpoint(&ep).await {
            Probe::Running(h) => {
                n += 1;
                println!("{}", h.describe());
                println!(
                    "    ElageR {}{} · Benutzer {} · Zustand {} · IPC {}{}",
                    h.elager,
                    if h.commit.is_empty() { String::new() } else { format!(" ({})", h.commit) },
                    h.user,
                    h.state,
                    ep.display(),
                    if h.readonly { " · schreibgeschützt" } else { "" }
                );
            }
            Probe::Busy => println!("{}: antwortet nicht", ep.display()),
            Probe::Absent => println!("{}: veraltet (kein Prozess)", ep.display()),
        }
    }
    if n == 0 {
        println!("Keine laufende ElageR-Instanz gefunden.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv_is_stable() {
        // published FNV-1a 64 test vectors
        assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x85944171f73967e8);
        assert_eq!(db_hash("postgres://pdc:5432/elela"), format!("{:016x}", fnv1a64(b"postgres://pdc:5432/elela")));
        assert_eq!(db_hash("").len(), 16);
    }

    #[test]
    fn sqlite_relative_and_absolute_agree() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("x.sq3");
        std::fs::write(&f, b"").unwrap();
        let abs = db_key(&format!("sqlite://{}", f.display())).unwrap();
        let canon = std::fs::canonicalize(&f).unwrap();
        assert_eq!(abs, format!("sqlite:{}", canon.display()));
        assert_eq!(db_key(&format!("sqlite:{}?mode=ro", f.display())).unwrap(), abs);
        // relative to the working directory
        let cwd = std::env::current_dir().unwrap();
        let rel = pathdiff(&canon, &cwd);
        assert_eq!(db_key(&format!("sqlite://{}", rel.display())).unwrap(), abs);
        // via a detour
        let detour = dir.path().join(".").join("x.sq3");
        assert_eq!(db_key(&format!("sqlite://{}", detour.display())).unwrap(), abs);
        assert!(db_key("sqlite::memory:").unwrap().starts_with("sqlite::memory:#"));
    }

    /// `to` relative to `from` (both absolute).
    fn pathdiff(to: &Path, from: &Path) -> PathBuf {
        let (t, f): (Vec<_>, Vec<_>) = (to.components().collect(), from.components().collect());
        let common = t.iter().zip(&f).take_while(|(a, b)| a == b).count();
        let mut p = PathBuf::new();
        for _ in common..f.len() {
            p.push("..");
        }
        for c in &t[common..] {
            p.push(c);
        }
        p
    }

    #[test]
    fn postgres_keys_ignore_credentials() {
        let k = db_key("postgres://elela:geheim@PDC.local:5432/EleLa").unwrap();
        assert_eq!(k, "postgres://pdc.local:5432/EleLa");
        assert!(!k.contains("geheim"));
        assert_eq!(db_key("postgres://elela@pdc.local/EleLa").unwrap(), k);
        assert_eq!(db_key("postgresql://other:pw@pdc.local:5432/EleLa?sslmode=require").unwrap(), k);
        assert_ne!(db_key("postgres://pdc.local:5433/EleLa").unwrap(), k);
        assert_eq!(db_key("postgres://u:p@127.0.0.1/db").unwrap(), "postgres://localhost:5432/db");
        assert_eq!(db_key("postgres://u:p@[::1]:6000/db").unwrap(), "postgres://localhost:6000/db");
        // unix socket directory, both spellings
        assert_eq!(db_key("postgres://u@%2Fvar%2Frun%2Fpostgresql/db").unwrap(), "postgres:///var/run/postgresql:5432/db");
        assert_eq!(db_key("postgres:///db?host=/var/run/postgresql/").unwrap(), "postgres:///var/run/postgresql:5432/db");
        // default database = user name
        assert_eq!(db_key("postgres://elela:pw@pdc").unwrap(), "postgres://pdc:5432/elela");
        // password with @ and :
        assert_eq!(db_key("postgres://u:a%40b:c@pdc:5432/db").unwrap(), "postgres://pdc:5432/db");
    }

    #[test]
    fn mysql_keys() {
        let k = db_key("mysql://root:pw@DB.example:3306/elela").unwrap();
        assert_eq!(k, "mysql://db.example:3306/elela");
        assert_eq!(db_key("mariadb://root@db.example/elela").unwrap(), k);
        assert_eq!(db_key("mysql://root@localhost/elela?socket=/run/mysqld/mysqld.sock").unwrap(), "mysql:///run/mysqld/mysqld.sock:3306/elela");
    }

    #[test]
    fn hello_url() {
        let mut h = Hello::new("sqlite:/x", Some("0.0.0.0:8500".parse().unwrap()), "serve", false, false);
        assert_eq!(h.url().as_deref(), Some("http://localhost:8500"));
        h.bind = Some("127.0.0.1:8484".into());
        assert_eq!(h.url().as_deref(), Some("http://127.0.0.1:8484"));
        h.bind = None;
        assert!(h.describe().contains("ohne HTTP-Server"));
    }

    #[test]
    fn proxy_tracks_requests_and_handshake() {
        let (mut p, mut i, mut d) = (Vec::new(), None, false);
        track(&json!({"jsonrpc":"2.0","id":1,"method":"initialize"}), &mut p, &mut i, &mut d);
        track(&json!({"jsonrpc":"2.0","method":"notifications/initialized"}), &mut p, &mut i, &mut d);
        track(&json!([{"jsonrpc":"2.0","id":"a","method":"tools/list"},{"jsonrpc":"2.0","id":2,"method":"tools/call"}]), &mut p, &mut i, &mut d);
        assert!(i.is_some() && d);
        let ids: Vec<&J> = p.iter().map(|p| &p.id).collect();
        assert_eq!(ids, vec![&json!(1), &json!("a"), &json!(2)]);
        answered(&json!([{"id":"a","result":{}},{"id":1,"result":{}}]), &mut p);
        assert_eq!(p, vec![Pending { id: json!(2), method: "tools/call".into() }]);
    }

    #[test]
    fn lost_tool_calls_are_not_simply_repeated() {
        // a tool call may have been committed already
        let m = lost_message("tools/call");
        assert!(m.contains("Ergebnis unbekannt") && m.contains("Vor einer Wiederholung prüfen") && !m.contains("bitte wiederholen"), "{m}");
        assert!(lost_message("tools/list").contains("bitte wiederholen"));
    }

    #[test]
    fn refusals_follow_json_rpc() {
        let one = refusal(r#"{"jsonrpc":"2.0","id":7,"method":"tools/list"}"#, "x").unwrap();
        assert_eq!(one["id"], 7);
        assert_eq!(one["error"]["message"], "x");
        // a batch gets one array; notifications get nothing
        let batch = refusal(
            r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/x"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#,
            "x",
        )
        .unwrap();
        assert_eq!(batch.as_array().map(|a| a.len()), Some(2));
        assert!(refusal(r#"[{"jsonrpc":"2.0","method":"notifications/x"}]"#, "x").is_none());
        assert!(refusal(r#"{"jsonrpc":"2.0","method":"notifications/x"}"#, "x").is_none());
        assert_eq!(refusal("[]", "x").unwrap()["error"]["code"], -32600);
    }
}
