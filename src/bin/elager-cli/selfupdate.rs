// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The daemon picks up a new program file by itself.
//!
//! A package update replaces `elager-cli` while the daemon runs; the daemon
//! would keep running the old, deleted program (Linux: `/proc/<pid>/exe`
//! "(deleted)") and refuse links that only the new version knows. So it looks
//! at its program file every [`CHECK`]: a different file at the same path
//! (Unix: device and inode, everywhere: size and modification time; Linux
//! also: the running image was deleted), seen the same at two looks in a row
//! (an installer writing in place is done), means "replaced". When
//! `elager-cli open-url` of another version asks (`{"cmd":"restart"}`), one
//! look at a replaced file is enough.
//!
//! It restarts only at a quiet moment: no project watched (KiCad open, being
//! pushed) and no work in progress ([`busy`]: a library sync, a round of the
//! upload retries, a project being opened). Then the gate closes – work that
//! would start now waits until the process is replaced – and the daemon starts
//! the new program: Unix (Linux, macOS) by `exec` in place (same PID, so the
//! systemd user unit or the LaunchAgent sees no exit), Windows by starting the
//! new daemon detached after this one released its lock and pipe.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// Pause between two looks at the program file.
pub const CHECK: Duration = Duration::from_secs(30);

/// What identifies the program file on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileId {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: Option<SystemTime>,
}

impl FileId {
    /// The file at `path` now (`None`: not there or not readable).
    pub fn of(path: &Path) -> Option<FileId> {
        let m = std::fs::metadata(path).ok()?;
        #[cfg(unix)]
        let (dev, ino) = {
            use std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino())
        };
        #[cfg(not(unix))]
        let (dev, ino) = (0, 0);
        Some(FileId { dev, ino, len: m.len(), mtime: m.modified().ok() })
    }
}

/// Linux: the running program image was deleted (replaced by a new file).
fn image_deleted() -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link("/proc/self/exe").is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Decides from looks in a row whether the program file was replaced.
#[derive(Debug)]
pub struct Watch {
    start: FileId,
    /// a different file seen at the last look
    pending: Option<FileId>,
}

impl Watch {
    pub fn new(start: FileId) -> Watch {
        Watch { start, pending: None }
    }

    /// One look: `now` is the file at the program's path (`None`: missing, e.g.
    /// in the middle of an update or the package being removed: no restart),
    /// `deleted` whether the running image is gone. True once a replacement
    /// was seen the same at two looks in a row.
    pub fn look(&mut self, now: Option<FileId>, deleted: bool) -> bool {
        let Some(now) = now else {
            self.pending = None;
            return false;
        };
        if now == self.start && !deleted {
            self.pending = None;
            return false;
        }
        if self.pending.as_ref() == Some(&now) {
            return true;
        }
        self.pending = Some(now);
        false
    }
}

/// Work in progress and whether the gate is closed for a restart.
struct Gate {
    busy: usize,
    closed: bool,
}

impl Gate {
    /// Work may start (counted) unless the gate is closed.
    fn enter(&mut self) -> bool {
        if !self.closed {
            self.busy += 1;
        }
        !self.closed
    }

    /// Closes the gate when quiet (`watched` asked now); whether it is closed.
    fn close_if_quiet(&mut self, watched: usize) -> bool {
        if quiet(watched, self.busy) {
            self.closed = true;
        }
        self.closed
    }
}

static GATE: Mutex<Gate> = Mutex::new(Gate { busy: 0, closed: false });
static REQUESTED: AtomicBool = AtomicBool::new(false);

fn gate() -> std::sync::MutexGuard<'static, Gate> {
    GATE.lock().unwrap_or_else(|e| e.into_inner())
}

fn wakeup() -> &'static tokio::sync::Notify {
    static N: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    N.get_or_init(tokio::sync::Notify::new)
}

/// Marks work that a restart must not cut off, until dropped.
pub struct Busy(());

impl Drop for Busy {
    fn drop(&mut self) {
        let mut g = gate();
        g.busy = g.busy.saturating_sub(1);
    }
}

/// Starts work; `None` once the daemon is about to be replaced (a request
/// then fails at once instead of waiting until the process is gone).
pub fn try_busy() -> Option<Busy> {
    gate().enter().then_some(Busy(()))
}

/// Starts work in a background loop: waits for good once the daemon is about
/// to be replaced (the new program does it).
pub async fn busy() -> Busy {
    match try_busy() {
        Some(b) => b,
        None => std::future::pending().await,
    }
}

/// Answer to a request that came while the daemon restarts.
pub const RESTARTING: &str = "Daemon startet gerade neu – Link gleich noch einmal öffnen";

/// A quiet moment: nothing watched, no work in progress.
pub fn quiet(watched: usize, busy: usize) -> bool {
    watched == 0 && busy == 0
}

/// Closes the gate when the moment is quiet; true: restart now. `watched` is
/// asked under the gate's lock: work that starts later sees the gate closed.
fn close_if_quiet(watched: impl Fn() -> usize) -> bool {
    let mut g = gate();
    g.close_if_quiet(watched())
}

/// The program file as the daemon started from it.
static START: std::sync::OnceLock<(PathBuf, FileId)> = std::sync::OnceLock::new();

/// Notes the program file at the daemon's start; its path (`None`: unknown,
/// no restart then).
pub fn remember_start() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let id = FileId::of(&exe)?;
    Some(START.get_or_init(|| (exe, id)).0.clone())
}

/// The program file differs from the one the daemon started from (one look).
fn stale() -> bool {
    START.get().is_some_and(|(p, id)| FileId::of(p).is_some_and(|now| now != *id || image_deleted()))
}

/// `{"cmd":"restart"}` (a client of another version): restart at the next
/// quiet moment, if the program file was replaced – restarting the same
/// program would not help. Returns (replaced, quiet now).
pub fn request(watched: usize) -> (bool, bool) {
    if !stale() {
        return (false, false);
    }
    REQUESTED.store(true, Ordering::SeqCst);
    wakeup().notify_one();
    (true, quiet(watched, gate().busy))
}

/// Waits until the daemon should start anew (program replaced, or asked for
/// after a replacement) and the moment is quiet; the gate is closed then.
/// `watched`: the number of projects the daemon watches now.
pub async fn wait(watched: impl Fn() -> usize) -> &'static str {
    let mut w = START.get().map(|(_, id)| Watch::new(id.clone()));
    let mut told = false;
    loop {
        tokio::select! {
            _ = tokio::time::sleep(CHECK) => {}
            _ = wakeup().notified() => {}
        }
        let replaced = match (&mut w, START.get()) {
            (Some(w), Some((path, _))) => w.look(FileId::of(path), image_deleted()),
            _ => false,
        };
        let asked = REQUESTED.load(Ordering::SeqCst);
        if !(replaced || asked) {
            continue;
        }
        if close_if_quiet(&watched) {
            return if replaced { "Programmdatei wurde ersetzt (Update)" } else { "Neustart angefordert" };
        }
        if !told {
            eprintln!("elager-cli-Daemon: Neustart wartet, bis kein Projekt mehr offen ist und nichts mehr läuft");
            told = true;
        }
    }
}

/// Starts the program at `exe` as the daemon again. Unix: replaces this
/// process (returns only on failure); Windows: starts it detached, then this
/// one ends. Before: everything holding the lock and the socket/pipe dropped.
pub fn restart(exe: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = std::process::Command::new(exe).args(std::env::args_os().skip(1)).exec();
        anyhow::bail!("Neustart mit {} gescheitert: {e}", exe.display())
    }
    #[cfg(not(unix))]
    {
        let _ = exe;
        // the new daemon waits a moment for a pipe instance this one still holds
        std::env::set_var(crate::ipc::AFTER_RESTART_ENV, "1");
        crate::commands::start_daemon()
    }
}

/// How the user restarts the daemon by hand (for a daemon too old to do it).
pub fn restart_hint() -> String {
    if cfg!(target_os = "macos") {
        format!("launchctl kickstart -k gui/$(id -u)/{}", crate::desktop::MAC_LABEL)
    } else if cfg!(windows) {
        "den Prozess elager-cli.exe (Daemon) im Task-Manager beenden und neu starten: elager-cli-launch daemon".into()
    } else {
        "systemctl --user restart elager-cli".into()
    }
}

/// The daemon's version from its `ping` answer when it differs from `mine`.
pub fn other_version(pong: &serde_json::Value, mine: &str) -> Option<String> {
    match pong["version"].as_str() {
        Some(v) if v == mine => None,
        Some(v) => Some(v.to_string()),
        None => Some("unbekannt".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(ino: u64, len: u64) -> FileId {
        FileId { dev: 1, ino, len, mtime: None }
    }

    #[test]
    fn a_replaced_file_counts_once_it_is_seen_twice_the_same() {
        let mut w = Watch::new(id(10, 100));
        assert!(!w.look(Some(id(10, 100)), false), "unchanged");
        // being written: different at each look
        assert!(!w.look(Some(id(11, 50)), false));
        assert!(!w.look(Some(id(11, 90)), false));
        // the same twice: replaced, and stays so
        assert!(w.look(Some(id(11, 90)), false));
        assert!(w.look(Some(id(11, 90)), false));
    }

    #[test]
    fn a_missing_file_is_no_replacement_and_a_deleted_image_is() {
        let mut w = Watch::new(id(10, 100));
        // removed (package being removed, or between unlink and rename): wait
        assert!(!w.look(None, true));
        assert!(!w.look(None, true));
        // Linux: the running image is "(deleted)", a new file at the path
        assert!(!w.look(Some(id(12, 100)), true));
        assert!(w.look(Some(id(12, 100)), true));
        // a missing file in between starts over
        let mut w = Watch::new(id(10, 100));
        assert!(!w.look(Some(id(12, 100)), false));
        assert!(!w.look(None, false));
        assert!(!w.look(Some(id(12, 100)), false));
        assert!(w.look(Some(id(12, 100)), false));
    }

    #[test]
    fn same_inode_new_content_counts_too() {
        // Windows (no inode) or written in place: size or time differ
        let start = FileId { dev: 0, ino: 0, len: 100, mtime: Some(SystemTime::UNIX_EPOCH) };
        let later = FileId { mtime: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(5)), ..start.clone() };
        let mut w = Watch::new(start.clone());
        assert!(!w.look(Some(start), false));
        assert!(!w.look(Some(later.clone()), false));
        assert!(w.look(Some(later), false));
    }

    #[test]
    fn the_real_program_file_is_unchanged() {
        let exe = std::env::current_exe().unwrap();
        let start = FileId::of(&exe).unwrap();
        let mut w = Watch::new(start);
        assert!(!w.look(FileId::of(&exe), false));
        assert!(!w.look(FileId::of(&exe), image_deleted()));
        // a file replaced by rename (as dpkg does): another inode
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("prog");
        std::fs::write(&f, b"old").unwrap();
        let mut w = Watch::new(FileId::of(&f).unwrap());
        let tmp = d.path().join("prog.dpkg-new");
        std::fs::write(&tmp, b"new!").unwrap();
        std::fs::rename(&tmp, &f).unwrap();
        assert!(!w.look(FileId::of(&f), false));
        assert!(w.look(FileId::of(&f), false));
    }

    #[test]
    fn quiet_only_without_projects_and_work() {
        assert!(quiet(0, 0));
        assert!(!quiet(1, 0), "KiCad open or a project being pushed");
        assert!(!quiet(0, 1), "a library sync or an upload round runs");
        assert!(!quiet(2, 3));
    }

    #[test]
    fn a_closed_gate_lets_no_work_start() {
        let mut g = Gate { busy: 0, closed: false };
        assert!(g.enter());
        assert!(!g.close_if_quiet(0), "work in progress");
        g.busy -= 1;
        assert!(!g.close_if_quiet(1), "a project watched");
        assert!(g.close_if_quiet(0));
        // from now on nothing starts: a request is answered at once
        assert!(!g.enter());
        assert_eq!(g.busy, 0);
    }

    #[test]
    fn version_of_the_daemon() {
        use serde_json::json;
        assert_eq!(other_version(&json!({"ok": true, "version": "0.4.0"}), "0.4.0"), None);
        assert_eq!(other_version(&json!({"ok": true, "version": "0.3.9"}), "0.4.0"), Some("0.3.9".into()));
        assert_eq!(other_version(&json!({"ok": true}), "0.4.0"), Some("unbekannt".into()));
    }
}
