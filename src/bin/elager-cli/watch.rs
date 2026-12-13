// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Change notifications for a folder (the library clone): file-system events
//! through the `notify` crate (inotify on Linux, FSEvents on macOS,
//! ReadDirectoryChangesW on Windows) when a watcher can be set up, otherwise
//! the caller's poll loop (too many watches – the inotify limit –, a file
//! system without notifications, or `[Bibliothek] Beobachtung=Abfrage`).
//!
//! An event only says "look again": the caller compares its fingerprint of
//! the folder, which stays the truth (so events of its own git runs, or of a
//! file saved with the same content, change nothing). Events inside `.git`
//! and for files that are never committed (KiCad's lock files, backups,
//! hidden and settings files, [`crate::gitpaths::withheld_import`]) are
//! dropped right in the watcher's callback.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// How the folder is watched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// file-system events
    Events,
    /// no watcher: the caller polls (reason)
    Poll(String),
}

impl Mode {
    /// For the log and `library status`.
    pub fn describe(&self, poll: Duration) -> String {
        match self {
            Mode::Events => "Dateisystem-Ereignisse".to_string(),
            Mode::Poll(why) => format!("Abfrage alle {} ms ({why})", poll.as_millis()),
        }
    }
}

/// A watcher of one folder.
pub struct DirWatcher {
    pub dir: PathBuf,
    pub mode: Mode,
    /// whether it was set up with `[Bibliothek] Beobachtung=Abfrage`
    pub forced_poll: bool,
    _watcher: Option<notify::RecommendedWatcher>,
    rx: Option<tokio::sync::mpsc::UnboundedReceiver<()>>,
}

/// Whether an event for `path` matters for a commit of the folder `root`.
/// The folder itself and paths outside it do not: FSEvents (macOS) also
/// reports the watched folder when something inside changes – including
/// git's own writes to `.git` and KiCad's lock files –, and a change that
/// matters always comes with its own path (lost events come as a rescan).
pub fn relevant(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    let rel = rel.to_string_lossy().replace('\\', "/");
    if rel.is_empty() {
        return false;
    }
    if rel == ".git" || rel.starts_with(".git/") {
        return false;
    }
    !crate::gitpaths::withheld_import(&rel)
}

fn wanted(root: &Path, ev: &notify::Result<notify::Event>) -> bool {
    use notify::event::{AccessKind, AccessMode, EventKind};
    match ev {
        // an error or lost events (queue overflow): look again
        Err(_) => true,
        Ok(e) if e.need_rescan() => true,
        Ok(e) => {
            // reading a file changes nothing; closing one written does
            if let EventKind::Access(a) = e.kind {
                if a != AccessKind::Close(AccessMode::Write) {
                    return false;
                }
            }
            e.paths.is_empty() || e.paths.iter().any(|p| relevant(root, p))
        }
    }
}

impl DirWatcher {
    /// Watches `dir` (recursively) with file-system events; `force_poll`
    /// or a failure gives [`Mode::Poll`] with the reason.
    pub fn new(dir: &Path, force_poll: bool) -> DirWatcher {
        let poll = |why: String| DirWatcher { dir: dir.to_path_buf(), mode: Mode::Poll(why), forced_poll: force_poll, _watcher: None, rx: None };
        if force_poll {
            return poll("[Bibliothek] Beobachtung=Abfrage".into());
        }
        use notify::Watcher;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let root = dir.to_path_buf();
        let handler = move |ev: notify::Result<notify::Event>| {
            if wanted(&root, &ev) {
                let _ = tx.send(());
            }
        };
        let mut w = match notify::recommended_watcher(handler) {
            Ok(w) => w,
            Err(e) => return poll(format!("kein Beobachter möglich: {e}")),
        };
        if let Err(e) = w.watch(dir, notify::RecursiveMode::Recursive) {
            let why = match &e.kind {
                notify::ErrorKind::MaxFilesWatch => "Grenze der beobachtbaren Ordner erreicht (fs.inotify.max_user_watches)".to_string(),
                _ => format!("Beobachten nicht möglich: {e}"),
            };
            return poll(why);
        }
        DirWatcher { dir: dir.to_path_buf(), mode: Mode::Events, forced_poll: false, _watcher: Some(w), rx: Some(rx) }
    }

    /// Whether events arrive (else the caller polls).
    pub fn events(&self) -> bool {
        self.mode == Mode::Events
    }

    /// Waits for a relevant event or `timeout`; true when one arrived (all
    /// queued ones are taken with it). In poll mode it just sleeps and says true.
    pub async fn wait(&mut self, timeout: Duration) -> bool {
        let Some(rx) = self.rx.as_mut() else {
            tokio::time::sleep(timeout).await;
            return true;
        };
        let got = match tokio::time::timeout(timeout, rx.recv()).await {
            Ok(Some(())) => true,
            // the watcher's thread ended: from now on as if polled
            Ok(None) => {
                self.mode = Mode::Poll("Beobachter beendet".into());
                self.rx = None;
                true
            }
            Err(_) => false,
        };
        if let Some(rx) = self.rx.as_mut() {
            while rx.try_recv().is_ok() {}
        }
        got
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_counts() {
        let root = Path::new("/lib");
        assert!(relevant(root, Path::new("/lib/sym/Eigen.kicad_sym")));
        // the folder itself (FSEvents reports it along) and paths outside: nothing
        assert!(!relevant(root, Path::new("/lib")));
        assert!(!relevant(root, Path::new("/elsewhere/a.kicad_sym")));
        // as FSEvents delivers them: the root along with .git and a lock file – no reason to look;
        // a library file among them, or lost events – look again
        use notify::event::{Event, EventKind, ModifyKind};
        let ev = |paths: &[&str]| paths.iter().fold(Event::new(EventKind::Modify(ModifyKind::Any)), |e, p| e.add_path(PathBuf::from(p)));
        assert!(!wanted(root, &Ok(ev(&["/lib", "/lib/.git/index", "/lib/~a.kicad_sym.lck"]))));
        assert!(wanted(root, &Ok(ev(&["/lib", "/lib/a.kicad_sym"]))));
        assert!(wanted(root, &Ok(ev(&["/lib"]).set_flag(notify::event::Flag::Rescan))));
        for p in ["/lib/.git/index", "/lib/.git", "/lib/~Eigen.kicad_sym.lck", "/lib/x-backups/a.zip", "/lib/a.kicad_sym.bak", "/lib/.hidden"] {
            assert!(!relevant(root, Path::new(p)), "{p}");
        }
    }

    #[tokio::test]
    async fn events_and_fallback() {
        let d = tempfile::tempdir().unwrap();
        let dir = std::fs::canonicalize(d.path()).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let mut w = DirWatcher::new(&dir, false);
        assert_eq!(w.mode, Mode::Events);
        // git's folder and lock files: nothing
        std::fs::write(dir.join(".git/index"), "x").unwrap();
        std::fs::write(dir.join("~a.kicad_sym.lck"), "x").unwrap();
        assert!(!w.wait(Duration::from_millis(500)).await);
        // a saved library file: an event
        std::fs::write(dir.join("a.kicad_sym"), "x").unwrap();
        assert!(w.wait(Duration::from_secs(5)).await);
        // forced, or a folder that cannot be watched: polling, with the reason
        let p = DirWatcher::new(&dir, true);
        assert!(!p.events() && p.mode.describe(Duration::from_secs(2)).contains("Abfrage alle 2000 ms"));
        let p = DirWatcher::new(&dir.join("gibtsnicht"), false);
        assert!(matches!(p.mode, Mode::Poll(ref why) if why.contains("nicht möglich")), "{:?}", p.mode);
    }
}
