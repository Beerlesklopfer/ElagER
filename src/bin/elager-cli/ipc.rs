// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The daemon's single instance and its local endpoint.
//!
//! One daemon per user and workstation: it holds an exclusive lock on
//! `daemon.lock` in the runtime folder (gone with the process, also after a
//! crash) and listens next to it. The client sends one JSON line and reads one
//! JSON line back: `{"cmd":"ping"}`, `{"cmd":"status"}`, `{"cmd":"refresh"}`
//! (session changed).
//!
//! - **Unix (Linux, macOS):** `flock` on `daemon.lock` (holds the PID), a Unix
//!   socket `daemon.sock` in the folder (mode 0700: only this user). A socket
//!   address has room for 103 (macOS) or 107 (Linux) bytes; a longer path is
//!   refused with a hint instead of a cryptic error.
//! - **Windows:** `LockFileEx` on `daemon.lock` (the PID in `daemon.pid`, as
//!   the locked file cannot be read by others) and a named pipe
//!   `\\.\pipe\elager-cli-<hash of the runtime folder>`. The pipe allows only
//!   this user and SYSTEM (protected DACL), takes no remote clients, and the
//!   daemon creates its first instance exclusively (a pipe of that name that
//!   someone else created first is refused). The client checks that the server
//!   end belongs to a process of the same user before it sends anything.

use crate::paths::{private_dir, Paths};
use anyhow::Result;
use serde_json::Value as J;
use std::time::Duration;

/// Set (Windows) for a daemon that a daemon replacing itself started: the old
/// one may still hold an instance of the pipe for a moment (a connection being
/// answered), so the first instance is tried again for a few seconds.
#[cfg_attr(not(windows), allow(dead_code))]
pub const AFTER_RESTART_ENV: &str = "ELAGER_CLI_AFTER_RESTART";

/// Longest request or answer line.
const LINE_MAX: usize = 64 * 1024;

/// Room for the path in a Unix socket address (`sun_path` without the final NUL).
#[cfg(unix)]
const SUN_PATH_MAX: usize = if cfg!(target_os = "macos") { 103 } else { 107 };

#[cfg(unix)]
pub struct Claim {
    _lock: std::fs::File,
    pub listener: tokio::net::UnixListener,
    socket: std::path::PathBuf,
}

#[cfg(unix)]
impl Drop for Claim {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
    }
}

fn already_running(pid: &str) -> anyhow::Error {
    let pid = pid.trim();
    crate::CliError::AlreadyRunning(format!(
        "Der elager-cli-Daemon läuft für diesen Benutzer bereits{}",
        if pid.is_empty() { String::new() } else { format!(" (PID {pid})") }
    ))
    .into()
}

/// Becomes the one daemon of this user: lock, then socket. Err
/// [`crate::CliError::AlreadyRunning`] when another one holds the lock.
#[cfg(unix)]
pub fn claim(p: &Paths) -> Result<Claim> {
    use std::io::{Read, Seek, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    private_dir(&p.run_dir)?;
    let mut lock = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600).open(p.lock_file())?;
    // SAFETY: valid open file descriptor; flock has no other preconditions.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let mut pid = String::new();
        let _ = lock.read_to_string(&mut pid);
        return Err(already_running(&pid));
    }
    lock.set_len(0)?;
    lock.rewind()?;
    let _ = writeln!(lock, "{}", std::process::id());
    // the lock is ours: a socket left over is stale
    let socket = p.socket();
    if socket.as_os_str().len() > SUN_PATH_MAX {
        anyhow::bail!(
            "Socket-Pfad {} ist zu lang ({} Bytes, höchstens {SUN_PATH_MAX}) – einen kürzeren Ordner mit XDG_RUNTIME_DIR setzen",
            socket.display(),
            socket.as_os_str().len()
        );
    }
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket).map_err(|e| anyhow::anyhow!("Socket {} nicht anlegbar: {e}", socket.display()))?;
    Ok(Claim { _lock: lock, listener, socket })
}

#[cfg(windows)]
pub struct Claim {
    _lock: std::fs::File,
    name: String,
    /// the next pipe instance waiting for a client (taken by `serve`)
    first: std::sync::Mutex<Option<tokio::net::windows::named_pipe::NamedPipeServer>>,
    security: crate::win::SecurityDescriptor,
    pid_file: std::path::PathBuf,
}

#[cfg(windows)]
impl Drop for Claim {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.pid_file);
    }
}

/// A pipe instance of `name` that only this user (and SYSTEM) may open; `first`:
/// the very first one, refused when the name exists already.
#[cfg(windows)]
fn pipe_instance(name: &str, sd: &crate::win::SecurityDescriptor, first: bool) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    let mut sa = sd.attributes();
    let mut o = tokio::net::windows::named_pipe::ServerOptions::new();
    o.first_pipe_instance(first).reject_remote_clients(true);
    // SAFETY: `sa` and the descriptor it points to live during the call.
    unsafe { o.create_with_security_attributes_raw(name, &mut sa as *mut _ as *mut std::ffi::c_void) }
}

/// Becomes the one daemon of this user: lock, then the first instance of the
/// pipe. Err [`crate::CliError::AlreadyRunning`] when another one holds the lock.
#[cfg(windows)]
pub fn claim(p: &Paths) -> Result<Claim> {
    use std::io::Write;
    private_dir(&p.run_dir)?;
    let lock = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(p.lock_file())?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Err(already_running(&std::fs::read_to_string(p.pid_file()).unwrap_or_default())),
        Err(std::fs::TryLockError::Error(e)) => return Err(anyhow::anyhow!("{} nicht sperrbar: {e}", p.lock_file().display())),
    }
    let name = p.pipe_name();
    let security = crate::win::SecurityDescriptor::only_me(false)?;
    let until = std::time::Instant::now() + if std::env::var_os(AFTER_RESTART_ENV).is_some() { Duration::from_secs(5) } else { Duration::ZERO };
    let first = loop {
        match pipe_instance(&name, &security, true) {
            Ok(f) => {
                // not handed on to KiCad and the other programs this daemon starts
                std::env::remove_var(AFTER_RESTART_ENV);
                break f;
            }
            Err(_) if std::time::Instant::now() < until => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => {
                return Err(anyhow::anyhow!(
                    "Pipe {name} nicht anlegbar ({e}) – ein anderes Programm hat sie schon geöffnet; bitte prüfen, welcher Prozess sie hält"
                ))
            }
        }
    };
    // the PID only once the pipe is ours
    let mut f = std::fs::File::create(p.pid_file())?;
    let _ = writeln!(f, "{}", std::process::id());
    Ok(Claim { _lock: lock, name, first: std::sync::Mutex::new(Some(first)), security, pid_file: p.pid_file() })
}

#[cfg(not(any(unix, windows)))]
pub struct Claim;

#[cfg(not(any(unix, windows)))]
pub fn claim(_p: &Paths) -> Result<Claim> {
    anyhow::bail!("Der Daemon läuft auf diesem System nicht")
}

/// Reads one request from `r`, answers it through `h` on `w`.
async fn answer_one<R, W, F, Fut>(r: R, mut w: W, h: F)
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
    F: Fn(J) -> Fut,
    Fut: std::future::Future<Output = J>,
{
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let mut line = String::new();
    let mut r = BufReader::new(r).take(LINE_MAX as u64);
    let read = tokio::time::timeout(Duration::from_secs(5), r.read_line(&mut line)).await;
    let answer = match read {
        Ok(Ok(n)) if n > 0 => match serde_json::from_str::<J>(&line) {
            Ok(req) => h(req).await,
            Err(_) => serde_json::json!({"ok": false, "error": "Anfrage ist kein JSON"}),
        },
        _ => return,
    };
    let _ = w.write_all(format!("{answer}\n").as_bytes()).await;
    let _ = w.flush().await;
}

/// Answers the requests on `claim`'s socket with `handler` until the task ends.
#[cfg(unix)]
pub async fn serve<F, Fut>(claim: &Claim, handler: F)
where
    F: Fn(J) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = J> + Send,
{
    loop {
        let Ok((stream, _)) = claim.listener.accept().await else { continue };
        let h = handler.clone();
        tokio::spawn(async move {
            let (r, w) = stream.into_split();
            answer_one(r, w, h).await;
        });
    }
}

/// Answers the requests on `claim`'s pipe with `handler` until the task ends.
#[cfg(windows)]
pub async fn serve<F, Fut>(claim: &Claim, handler: F)
where
    F: Fn(J) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = J> + Send,
{
    let Some(mut server) = claim.first.lock().unwrap().take() else { return };
    loop {
        if server.connect().await.is_err() {
            // a client that went away before the connection: a fresh instance
            match pipe_instance(&claim.name, &claim.security, false) {
                Ok(s) => server = s,
                Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
            }
            continue;
        }
        // the next client gets a new instance; this one serves the connected client
        let next = loop {
            match pipe_instance(&claim.name, &claim.security, false) {
                Ok(s) => break s,
                Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        };
        let conn = std::mem::replace(&mut server, next);
        let h = handler.clone();
        tokio::spawn(async move {
            let (r, w) = tokio::io::split(conn);
            answer_one(r, w, h).await;
        });
    }
}

#[cfg(not(any(unix, windows)))]
pub async fn serve<F, Fut>(_claim: &Claim, _handler: F)
where
    F: Fn(J) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = J> + Send,
{
}

/// Sends `req` on `s` and reads the one answer line.
async fn exchange<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(mut s: S, req: &J) -> Result<J> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    s.write_all(format!("{req}\n").as_bytes()).await?;
    s.flush().await?;
    let mut line = String::new();
    BufReader::new(s).take(LINE_MAX as u64).read_line(&mut line).await?;
    Ok(serde_json::from_str(&line)?)
}

/// Asks the daemon (one line out, one line back). Err: no daemon answers.
#[cfg(unix)]
pub async fn ask(p: &Paths, req: &J, timeout: Duration) -> Result<J> {
    let socket = p.socket();
    let fut = async {
        let s = tokio::net::UnixStream::connect(&socket).await?;
        exchange(s, req).await
    };
    tokio::time::timeout(timeout, fut).await.map_err(|_| anyhow::anyhow!("Daemon antwortet nicht"))?
}

/// Asks the daemon over its pipe – only after checking that the process at
/// the other end runs as this user. Err: no daemon answers.
#[cfg(windows)]
pub async fn ask(p: &Paths, req: &J, timeout: Duration) -> Result<J> {
    use std::os::windows::io::AsRawHandle;
    let name = p.pipe_name();
    let fut = async {
        let client = loop {
            match tokio::net::windows::named_pipe::ClientOptions::new().open(&name) {
                Ok(c) => break c,
                // all instances busy: the daemon makes a new one in a moment
                Err(e) if e.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32) => tokio::time::sleep(Duration::from_millis(20)).await,
                Err(e) => return Err(anyhow::anyhow!("Kein Daemon erreichbar ({e})")),
            }
        };
        let pid = crate::win::pipe_server_pid(client.as_raw_handle() as _)?;
        if !crate::win::process_is_mine(pid)? {
            anyhow::bail!("Die Pipe {name} gehört einem Prozess eines anderen Benutzers (PID {pid}) – nichts gesendet");
        }
        exchange(client, req).await
    };
    tokio::time::timeout(timeout, fut).await.map_err(|_| anyhow::anyhow!("Daemon antwortet nicht"))?
}

#[cfg(not(any(unix, windows)))]
pub async fn ask(_p: &Paths, _req: &J, _timeout: Duration) -> Result<J> {
    anyhow::bail!("Der Daemon läuft auf diesem System nicht")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Claim, refuse a second one, answer several clients at once, release –
    /// on every system with its own endpoint (Unix socket, named pipe).
    #[tokio::test]
    async fn one_daemon_per_user_and_an_endpoint() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        let first = claim(&p).unwrap();
        // a second claim (same user and folder) is refused with exit code 6
        let e = claim(&p).err().expect("second instance refused");
        assert_eq!(crate::exit_code(&e), 6);
        assert!(e.to_string().contains(&std::process::id().to_string()), "{e}");
        let first = std::sync::Arc::new(first);
        let f2 = first.clone();
        let server = tokio::spawn(async move {
            serve(&f2, |req: J| async move { json!({"ok": true, "echo": req["cmd"]}) }).await;
        });
        let a = ask(&p, &json!({"cmd": "ping"}), Duration::from_secs(5)).await.unwrap();
        assert_eq!(a["echo"], "ping");
        // several clients at the same time, each gets its own answer
        let asks: Vec<_> = (0..8).map(|i| {
            let p = p.clone();
            tokio::spawn(async move { ask(&p, &json!({"cmd": format!("c{i}")}), Duration::from_secs(10)).await })
        }).collect();
        for (i, t) in asks.into_iter().enumerate() {
            assert_eq!(t.await.unwrap().unwrap()["echo"], format!("c{i}"));
        }
        server.abort();
        let _ = server.await;
        drop(first);
        #[cfg(unix)]
        {
            assert!(!p.socket().exists(), "socket removed with the claim");
            // a stale socket file is no obstacle for the next daemon
            std::fs::write(p.socket(), "").unwrap();
        }
        // free again: the next daemon may start
        // (a process forked meanwhile by another test may hold the descriptor until its exec)
        let mut again = claim(&p);
        for _ in 0..50 {
            if again.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            again = claim(&p);
        }
        let again = again.unwrap();
        drop(again);
        // nobody listening: the client hears so
        assert!(ask(&p, &json!({"cmd": "ping"}), Duration::from_millis(300)).await.is_err());
    }

    /// Another runtime folder (another user) has its own endpoint.
    #[tokio::test]
    async fn separate_folders_separate_daemons() {
        let (d1, d2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (p1, p2) = (Paths::below(d1.path()), Paths::below(d2.path()));
        let c1 = claim(&p1).unwrap();
        let c2 = claim(&p2).unwrap();
        #[cfg(windows)]
        assert_ne!(p1.pipe_name(), p2.pipe_name());
        drop((c1, c2));
    }

    #[cfg(unix)]
    #[test]
    fn socket_path_too_long_is_refused_clearly() {
        let d = tempfile::tempdir().unwrap();
        let mut deep = d.path().to_path_buf();
        while deep.as_os_str().len() < 120 {
            deep.push("verzeichnis");
        }
        let p = Paths::below(&deep);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let e = rt.block_on(async { claim(&p).err().expect("too long") });
        assert!(e.to_string().contains("zu lang"), "{e}");
    }

    /// A pipe of the daemon's name created by someone else first: the daemon refuses.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_pipe_taken_before_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = Paths::below(d.path());
        let squat = tokio::net::windows::named_pipe::ServerOptions::new().first_pipe_instance(true).create(p.pipe_name()).unwrap();
        let e = claim(&p).err().expect("refused");
        assert!(e.to_string().contains("nicht anlegbar"), "{e}");
        drop(squat);
        drop(claim(&p).unwrap());
    }
}
