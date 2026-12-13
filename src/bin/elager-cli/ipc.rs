// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The daemon's single instance and its local socket.
//!
//! One daemon per user and workstation: it holds an exclusive `flock` on
//! `daemon.lock` in the runtime folder (gone with the process, also after a
//! crash) and listens on `daemon.sock` next to it (folder mode 0700: only this
//! user). The client sends one JSON line and reads one JSON line back:
//! `{"cmd":"ping"}`, `{"cmd":"status"}`, `{"cmd":"refresh"}` (session changed).
//! Unix only for now; Windows/macOS get their own endpoints later.

use crate::paths::{private_dir, Paths};
use anyhow::Result;
use serde_json::Value as J;
use std::time::Duration;

/// Longest request or answer line.
const LINE_MAX: usize = 64 * 1024;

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
        let pid = pid.trim();
        return Err(crate::CliError::AlreadyRunning(format!(
            "Der elager-cli-Daemon läuft für diesen Benutzer bereits{}",
            if pid.is_empty() { String::new() } else { format!(" (PID {pid})") }
        ))
        .into());
    }
    lock.set_len(0)?;
    lock.rewind()?;
    let _ = writeln!(lock, "{}", std::process::id());
    // the lock is ours: a socket left over is stale
    let socket = p.socket();
    let _ = std::fs::remove_file(&socket);
    let listener = tokio::net::UnixListener::bind(&socket).map_err(|e| anyhow::anyhow!("Socket {} nicht anlegbar: {e}", socket.display()))?;
    Ok(Claim { _lock: lock, listener, socket })
}

#[cfg(not(unix))]
pub struct Claim;

#[cfg(not(unix))]
pub fn claim(_p: &Paths) -> Result<Claim> {
    anyhow::bail!("Der Daemon läuft bisher nur unter Linux")
}

/// Answers the requests on `claim`'s socket with `handler` until the task ends.
#[cfg(unix)]
pub async fn serve<F, Fut>(claim: &Claim, handler: F)
where
    F: Fn(J) -> Fut + Clone + Send + Sync + 'static,
    Fut: std::future::Future<Output = J> + Send,
{
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    loop {
        let Ok((stream, _)) = claim.listener.accept().await else { continue };
        let h = handler.clone();
        tokio::spawn(async move {
            let (r, mut w) = stream.into_split();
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
        });
    }
}

/// Asks the daemon (one line out, one line back). Err: no daemon answers.
#[cfg(unix)]
pub async fn ask(p: &Paths, req: &J, timeout: Duration) -> Result<J> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    let socket = p.socket();
    let fut = async {
        let mut s = tokio::net::UnixStream::connect(&socket).await?;
        s.write_all(format!("{req}\n").as_bytes()).await?;
        let mut line = String::new();
        BufReader::new(s).take(LINE_MAX as u64).read_line(&mut line).await?;
        Ok::<_, anyhow::Error>(serde_json::from_str(&line)?)
    };
    tokio::time::timeout(timeout, fut).await.map_err(|_| anyhow::anyhow!("Daemon antwortet nicht"))?
}

#[cfg(not(unix))]
pub async fn ask(_p: &Paths, _req: &J, _timeout: Duration) -> Result<J> {
    anyhow::bail!("Daemon bisher nur unter Linux")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn one_daemon_per_user_and_a_socket() {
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
        let a = ask(&p, &json!({"cmd": "ping"}), Duration::from_secs(2)).await.unwrap();
        assert_eq!(a["echo"], "ping");
        server.abort();
        let _ = server.await;
        drop(first);
        assert!(!p.socket().exists(), "socket removed with the claim");
        // free again: the next daemon may start; a stale socket file is no obstacle
        std::fs::write(p.socket(), "").unwrap();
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
}
