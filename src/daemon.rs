// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Background operation: `elager serve` restarts itself detached from the
//! terminal (Unix: new session, Windows: detached process) with `--foreground`,
//! waits until the server answers and returns. Output of the background process
//! goes to a log file. `-f/--foreground` skips all of this (systemd, debugging).

use anyhow::{bail, Context, Result};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Set in the background process so it does not detach again.
const CHILD_ENV: &str = "ELAGER_DAEMON_CHILD";

pub fn is_child() -> bool {
    std::env::var_os(CHILD_ENV).is_some()
}

/// Default log file: XDG state dir (Linux), ~/Library/Logs (macOS), %LOCALAPPDATA% (Windows).
pub fn default_log() -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ElageR")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Logs/ElageR")
    } else {
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/state")).join("elager")
    };
    dir.join("elager.log")
}

/// Starts the background process and waits until it is ready: it accepts
/// connections on `bind` and is verifiably our child (its IPC hello or the
/// PID file it writes names its PID). `envs` carries secrets (database URL,
/// token): they never go into the child's argv, which every local user can
/// read. `open_browser`: if an older ElagER (without IPC) already runs on the
/// port, open its page instead of failing (the desktop launcher calls
/// `elager serve` on every click). `ipc_only`: no HTTP server, ready once the
/// IPC hello of the child says so.
pub async fn detach(
    bind: SocketAddr,
    ipc_only: bool,
    log: &Path,
    open_browser: bool,
    envs: &[(&str, String)],
    kind: &crate::instance::Kind,
) -> Result<()> {
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("Log-Verzeichnis {} nicht anlegbar", dir.display()))?;
    }
    let out = std::fs::OpenOptions::new().create(true).append(true).open(log).with_context(|| format!("Logdatei {}", log.display()))?;
    let start_len = out.metadata().map(|m| m.len()).unwrap_or(0);
    let probe = probe_addr(bind);
    if bind.port() == 0 && !ipc_only {
        bail!("Im Hintergrund wird ein fester Port gebraucht (--bind …:8484); mit Port 0 nur zusammen mit -f");
    }
    if !ipc_only && TcpStream::connect_timeout(&probe, Duration::from_millis(300)).is_ok() {
        // ElagER instances of this user were already asked over IPC (see instance.rs)
        // never join (or open the browser on) the server of another OS user
        check_port_owner(bind)?;
        if is_elager(probe) && spawned_by_mcp() {
            // an ElagER without IPC (older version): its database is unknown
            return Err(Lasting::taken(format!(
                "Port {} ist von einem ElagER ohne IPC-Kanal belegt (ältere Version?) – ob es dieselbe Datenbank bedient, ist \
                 unklar. Dieses ElagER beenden oder für --mcp mit --bind einen freien Port angeben.",
                bind.port()
            )));
        }
        if is_elager(probe) {
            let url = browser_url(bind);
            if open_browser {
                match open::that_detached(&url) {
                    Ok(()) => println!("ElagER läuft bereits: {url} (im Browser geöffnet)"),
                    Err(e) => println!("ElagER läuft bereits: {url} (Browser ließ sich nicht öffnen: {e})"),
                }
            } else {
                println!("ElagER läuft bereits: {url}");
            }
            return Ok(());
        }
        return Err(Lasting::taken(format!(
            "Port {} ist bereits belegt (ein anderes Programm oder ElagER eines anderen Benutzers). \
             Das Programm beenden oder mit --bind einen anderen Port wählen.",
            bind.port()
        )));
    }
    let exe = std::env::current_exe().context("Programmpfad nicht ermittelbar")?;
    let mut cmd = Command::new(exe);
    cmd.args(without_secrets(std::env::args_os().skip(1)))
        .arg("--foreground")
        .envs(envs.iter().map(|(k, v)| (*k, v.as_str())))
        .env(CHILD_ENV, "1")
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid() is async-signal-safe and touches no Rust state.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    let mut child = cmd.spawn().context("Hintergrundprozess nicht startbar")?;
    let pid = child.id();
    // a start may wait for an upgrade of the extension running elsewhere
    let wait = crate::instance::start_wait();
    let deadline = Instant::now() + wait;
    loop {
        if let Some(status) = child.try_wait()? {
            let msg = format!("ElagER hat sich gleich wieder beendet ({status}).\n{}", log_tail(log, start_len));
            // the child's exit code tells a lasting failure (see main)
            return Err(match status.code() {
                Some(code) if lasting_exit(Some(code)) => Lasting { code, msg }.into(),
                _ => anyhow::anyhow!(msg),
            });
        }
        if ipc_only {
            if crate::instance::running(kind).await.is_some_and(|h| h.pid == pid && h.state == "ready") && child.try_wait()?.is_none() {
                break;
            }
        } else if TcpStream::connect_timeout(&probe, Duration::from_millis(300)).is_ok() {
            // make sure it is our process that answers, not a foreign one
            let ours = crate::instance::running(kind).await.is_some_and(|h| h.pid == pid)
                || read_pid(&pid_file(log)) == Some(pid);
            if ours && child.try_wait()?.is_none() {
                break;
            }
        }
        if Instant::now() > deadline {
            // what the instance was busy with (e.g. waiting for an upgrade marker)
            let why = match crate::instance::running(kind).await {
                Some(h) if h.pid == pid && h.state.starts_with("connecting: ") => format!(" ({})", &h.state["connecting: ".len()..]),
                _ => String::new(),
            };
            let _ = child.kill();
            bail!(
                "ElagER antwortet nach {} s nicht auf {probe}{why} und wurde wieder beendet (PID {pid}).\n{}",
                wait.as_secs(),
                log_tail(log, start_len)
            );
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let url = if ipc_only { "ohne HTTP-Server, nur MCP über IPC".to_string() } else { browser_url(bind) };
    let stop = if cfg!(windows) { format!("taskkill /F /PID {pid}") } else { format!("kill {pid}") };
    println!("ElagER läuft im Hintergrund (PID {pid}): {url}");
    println!("Log: {}  ·  Beenden: {stop}  ·  Im Vordergrund starten: -f/--foreground", log.display());
    Ok(())
}

/// The command line without `--db`/`--token` and their values: the parent
/// hands them to the child through the environment instead.
fn without_secrets(args: impl Iterator<Item = std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let mut out = Vec::new();
    let mut skip_value = false;
    for a in args {
        if std::mem::take(&mut skip_value) {
            continue;
        }
        let s = a.to_string_lossy();
        if s == "--db" || s == "--token" {
            skip_value = true;
        } else if !(s.starts_with("--db=") || s.starts_with("--token=")) {
            out.push(a);
        }
    }
    out
}

fn read_pid(f: &Path) -> Option<u32> {
    std::fs::read_to_string(f).ok()?.trim().parse().ok()
}

/// Is a process with this PID alive? (Windows: unknown, assume not.)
pub fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: signal 0 only checks for existence and permission.
        let r = unsafe { libc::kill(pid as libc::pid_t, 0) };
        r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

/// The background server records its PID next to the log, unless the file
/// names another live process.
pub fn write_pid_file(log: &Path) {
    let f = pid_file(log);
    match read_pid(&f) {
        Some(p) if p != std::process::id() && alive(p) => {
            tracing::info!("{} nennt den laufenden Prozess {p} – nicht überschrieben", f.display());
        }
        _ => {
            let _ = std::fs::write(&f, format!("{}\n", std::process::id()));
        }
    }
}

/// Where to reach a server bound to `bind` locally (loopback for 0.0.0.0/::).
fn probe_addr(bind: SocketAddr) -> SocketAddr {
    match bind.ip() {
        std::net::IpAddr::V4(ip) if ip.is_unspecified() => SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), bind.port()),
        std::net::IpAddr::V6(ip) if ip.is_unspecified() => SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), bind.port()),
        _ => bind,
    }
}

/// Whether ElagER of this OS user already answers on the port of `bind`.
pub fn elager_running(bind: SocketAddr) -> bool {
    bind.port() != 0 && !matches!(listener_owner(bind.port()), Owner::Foreign(_)) && is_elager(probe_addr(bind))
}

/// Exit code when the port is held by a program of another OS user (sysexits
/// EX_NOPERM): the systemd unit neither restarts nor fails on it
/// (RestartPreventExitStatus/SuccessExitStatus), and nothing joins that instance.
pub const EXIT_FOREIGN_PORT: i32 = 77;

/// Error marker: the port belongs to another OS user, mapped to [`EXIT_FOREIGN_PORT`].
#[derive(Debug)]
pub struct ForeignPort {
    pub port: u16,
    pub uid: u32,
}

impl std::fmt::Display for ForeignPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Port {} gehört einem Programm eines anderen Benutzers (UID {}). ElagER verbindet sich nie mit der Instanz \
             eines anderen Benutzers – mit --bind bzw. [Server] Bind in der ElageR.ini einen eigenen Port wählen.",
            self.port, self.uid
        )
    }
}

impl std::error::Error for ForeignPort {}

/// Who listens on a TCP port of this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// At least one listening socket belongs to this user.
    Own,
    /// Only other users listen (first foreign UID).
    Foreign(u32),
    /// Nobody listens, or it cannot be told (not Linux, /proc unreadable).
    Unknown,
}

/// Owner of the listening sockets on `port` (Linux: UID column of /proc/net/tcp and tcp6).
pub fn listener_owner(port: u16) -> Owner {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        let mut uids = Vec::new();
        for f in ["/proc/net/tcp", "/proc/net/tcp6"] {
            if let Ok(text) = std::fs::read_to_string(f) {
                uids.extend(listening_uids(&text, port));
            }
        }
        owner_of(&uids, me)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = port;
        Owner::Unknown
    }
}

fn owner_of(uids: &[u32], me: u32) -> Owner {
    if uids.contains(&me) {
        Owner::Own
    } else {
        uids.first().map_or(Owner::Unknown, |u| Owner::Foreign(*u))
    }
}

/// UIDs of the sockets in LISTEN state on `port` in a /proc/net/tcp{,6} table.
fn listening_uids(text: &str, port: u16) -> Vec<u32> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            // sl local_address rem_address st tx_queue:rx_queue tr:tm->when retrnsmt uid ...
            let (local, st, uid) = (f.get(1)?, f.get(3)?, f.get(7)?);
            let p = u16::from_str_radix(local.rsplit(':').next()?, 16).ok()?;
            (p == port && *st == "0A").then(|| uid.parse().ok()).flatten()
        })
        .collect()
}

/// Fails with [`ForeignPort`] when only another OS user listens on the port of `bind`.
pub fn check_port_owner(bind: SocketAddr) -> Result<()> {
    if bind.port() == 0 {
        return Ok(());
    }
    match listener_owner(bind.port()) {
        Owner::Foreign(uid) => Err(ForeignPort { port: bind.port(), uid }.into()),
        _ => Ok(()),
    }
}

/// Exit code for "no database configured" (sysexits EX_CONFIG); the systemd
/// unit does not restart on it (RestartPreventExitStatus).
pub const EXIT_CONFIG: i32 = 78;

/// Error marker for a missing database configuration, mapped to [`EXIT_CONFIG`].
#[derive(Debug)]
pub struct NoDatabase;

impl std::fmt::Display for NoDatabase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Keine Datenbank angegeben: EleLa.ini nicht gefunden. Mit --ini <Pfad> oder --db <URL> starten \
             (oder 'elager new-db EleLa.sq3' für eine neue Datenbank).",
        )
    }
}

impl std::error::Error for NoDatabase {}

/// Exit code when the database or the port is already held by another ElagER
/// instance of this user (IPC claim, SQLite inode lock, port taken). Lasting: a
/// new start would fail the same way. The systemd unit neither restarts on it
/// nor turns failed (another start of the same database runs already).
pub const EXIT_TAKEN: i32 = 79;

/// Exit code when the database refuses this ElagER until somebody acts
/// (sysexits EX_DATAERR): extension newer than this program, upgrade marker
/// left behind, no EleLa database, SQLite file not openable. No restart.
pub const EXIT_UNUSABLE: i32 = 65;

/// Whether a start that ended with `code` would fail the same way again.
pub fn lasting_exit(code: Option<i32>) -> bool {
    matches!(code, Some(EXIT_TAKEN | EXIT_UNUSABLE | EXIT_FOREIGN_PORT | EXIT_CONFIG))
}

/// Error marker for failures a new start would hit again; `code` is the exit code.
#[derive(Debug)]
pub struct Lasting {
    pub code: i32,
    pub msg: String,
}

impl Lasting {
    pub fn taken(msg: impl Into<String>) -> anyhow::Error {
        Lasting { code: EXIT_TAKEN, msg: msg.into() }.into()
    }
    pub fn unusable(msg: impl Into<String>) -> anyhow::Error {
        Lasting { code: EXIT_UNUSABLE, msg: msg.into() }.into()
    }
}

impl std::fmt::Display for Lasting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Lasting {}

/// Exit code for an error: the typed markers above, else 1.
pub fn exit_code(e: &anyhow::Error) -> i32 {
    if e.downcast_ref::<NoDatabase>().is_some() {
        EXIT_CONFIG
    } else if e.downcast_ref::<ForeignPort>().is_some() {
        EXIT_FOREIGN_PORT
    } else if let Some(l) = e.downcast_ref::<Lasting>() {
        l.code
    } else {
        1
    }
}

/// Set by `elager --mcp` for the server it starts: nobody sits in front of that
/// start, so a failure is never shown as a desktop notification (the proxy
/// reports it to the MCP client instead), and an ElagER without IPC on the
/// port is no "already running" (it may serve another database).
pub const MCP_SPAWN_ENV: &str = "ELAGER_MCP_SPAWNED";

fn spawned_by_mcp() -> bool {
    std::env::var_os(MCP_SPAWN_ENV).is_some_and(|v| v == "1")
}

/// Whether something accepts connections on the port of `bind` (locally).
pub fn port_in_use(bind: SocketAddr) -> bool {
    bind.port() != 0 && TcpStream::connect_timeout(&probe_addr(bind), Duration::from_millis(300)).is_ok()
}

static TLS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The server speaks HTTPS (`--tls-cert`): URLs start with https://.
pub fn set_tls(on: bool) {
    TLS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Address for the browser: `localhost` for an unspecified bind address, so that
/// every start opens the same origin (local storage, saved settings).
pub fn browser_url(bind: SocketAddr) -> String {
    let scheme = if TLS.load(std::sync::atomic::Ordering::Relaxed) { "https" } else { "http" };
    if bind.ip().is_unspecified() {
        format!("{scheme}://localhost:{}", bind.port())
    } else {
        format!("{scheme}://{bind}")
    }
}

/// Shows a failed background start as a desktop notification when nobody sees
/// stderr (started from the desktop launcher). Best effort, Linux/BSD only.
pub fn notify_failure(err: &anyhow::Error) {
    use std::io::IsTerminal;
    if cfg!(any(windows, target_os = "macos")) || std::io::stderr().is_terminal() || spawned_by_mcp() {
        return;
    }
    let first = format!("{err:#}");
    let body: String = first.lines().take(6).collect::<Vec<_>>().join("\n");
    let _ = Command::new("notify-send")
        .args(["--app-name=ElagER", "--icon=elager", "--urgency=critical", "ElagER startet nicht"])
        .arg(body)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Whether the server on `addr` is ElagER: its start page carries `<title>ElagER</title>`
/// (`<title>ElageR</title>` before the rename, so a running older version is still found).
fn has_elager_title(page: &str) -> bool {
    page.contains("<title>ElagER</title>") || page.contains("<title>ElageR</title>")
}

/// Whether the server on `addr` is ElagER, see [`has_elager_title`].
fn is_elager(addr: SocketAddr) -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    if s.write_all(format!("GET / HTTP/1.0\r\nHost: {addr}\r\n\r\n").as_bytes()).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    let _ = s.take(256 * 1024).read_to_end(&mut buf);
    if has_elager_title(&String::from_utf8_lossy(&buf)) {
        return true;
    }
    // no HTTP answer: maybe ElagER with --tls-cert (a TLS server answers plain text
    // with an alert record, 0x15, or closes)
    (buf.is_empty() || buf[0] == 0x15) && crate::tls::probe(addr).is_some_and(|p| has_elager_title(&p))
}

/// What the background process wrote since it was started (last 20 lines).
fn log_tail(log: &Path, from: u64) -> String {
    let text = std::fs::read(log).unwrap_or_default();
    let new = String::from_utf8_lossy(text.get(from as usize..).unwrap_or(&[]));
    let lines: Vec<&str> = new.lines().collect();
    let tail = lines[lines.len().saturating_sub(20)..].join("\n");
    if tail.trim().is_empty() {
        format!("Log: {}", log.display())
    } else {
        format!("Aus {}:\n{tail}", log.display())
    }
}

/// PID file of the background server: next to the log file, named after it
/// (`elager.log` → `elager.pid`), so instances logging into the same folder
/// keep separate PID files.
pub fn pid_file(log: &Path) -> PathBuf {
    log.with_extension("pid")
}

/// Removes the PID file when the background server stops (only if it is still ours).
pub fn remove_pid_file(log: &Path) {
    let f = pid_file(log);
    if std::fs::read_to_string(&f).ok().and_then(|s| s.trim().parse::<u32>().ok()) == Some(std::process::id()) {
        let _ = std::fs::remove_file(f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_uids_from_proc_table() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:2124 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1001        0 1 1 0000000000000000 100 0 0 10 0\n\
   1: 0100007F:2124 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1002        0 2 1 0000000000000000 20 4 30 10 -1\n\
   2: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 3 1 0000000000000000 100 0 0 10 0\n";
        assert_eq!(listening_uids(t, 8484), vec![1001]);
        assert_eq!(listening_uids(t, 8080), vec![0]);
        assert!(listening_uids(t, 9999).is_empty());
        assert_eq!(owner_of(&[1001], 1001), Owner::Own);
        assert_eq!(owner_of(&[1001, 1002], 1002), Owner::Own);
        assert_eq!(owner_of(&[1001], 1002), Owner::Foreign(1001));
        assert_eq!(owner_of(&[], 1002), Owner::Unknown);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn own_listener_is_recognised() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(listener_owner(port), Owner::Own);
        assert!(check_port_owner(l.local_addr().unwrap()).is_ok());
    }

    #[test]
    fn secrets_stay_out_of_the_child_argv() {
        let args = ["serve", "--db", "postgres://u:pw@h/db", "--token=geheim", "--bind", "127.0.0.1:8490", "--token", "t2", "--db=x"];
        let out = without_secrets(args.iter().map(std::ffi::OsString::from));
        assert_eq!(out, ["serve", "--bind", "127.0.0.1:8490"].map(std::ffi::OsString::from));
    }

    #[test]
    fn lasting_exit_codes() {
        for c in [EXIT_TAKEN, EXIT_UNUSABLE, EXIT_FOREIGN_PORT, EXIT_CONFIG] {
            assert!(lasting_exit(Some(c)), "{c}");
        }
        assert!(!lasting_exit(Some(1)) && !lasting_exit(None) && !lasting_exit(Some(0)));
        assert_eq!(exit_code(&Lasting::taken("x").context("y")), EXIT_TAKEN);
        assert_eq!(exit_code(&anyhow::anyhow!("x")), 1);
    }

    #[test]
    fn browser_url_uses_localhost_for_unspecified() {
        assert_eq!(browser_url("0.0.0.0:8484".parse().unwrap()), "http://localhost:8484");
        assert_eq!(browser_url("[::]:8484".parse().unwrap()), "http://localhost:8484");
        assert_eq!(browser_url("127.0.0.1:8485".parse().unwrap()), "http://127.0.0.1:8485");
        assert_eq!(browser_url("[::1]:8485".parse().unwrap()), "http://[::1]:8485");
    }

    #[test]
    fn pid_file_follows_log_name() {
        assert_eq!(pid_file(Path::new("/var/log/elager.log")), PathBuf::from("/var/log/elager.pid"));
        assert_eq!(pid_file(Path::new("/tmp/prod-ro.log")), PathBuf::from("/tmp/prod-ro.pid"));
        assert_eq!(pid_file(Path::new("/tmp/server")), PathBuf::from("/tmp/server.pid"));
        assert_ne!(pid_file(Path::new("/tmp/a.log")), pid_file(Path::new("/tmp/b.log")));
    }
}
