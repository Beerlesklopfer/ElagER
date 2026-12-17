// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! The user's own KiCad libraries: a local clone of the server's
//! `/git/library.git`, kept in sync by the daemon.
//!
//! - **Where:** `[Bibliothek] Ordner` of the elager-cli.ini, default
//!   `~/.local/share/elager-cli/library`; KiCad finds it as `${ELAGER_LIB}`
//!   (set by elager-cli when it starts KiCad).
//! - **Automatic after saving:** the daemon notices saved files by
//!   file-system events ([`crate::watch`]: inotify and friends; events in
//!   `.git` and for files never committed are ignored) and then compares a
//!   fingerprint of names, sizes and modification times. When no watcher can
//!   be set up (inotify limit, a file system without notifications) or
//!   `[Bibliothek] Beobachtung=Abfrage` says so, it computes the fingerprint
//!   every couple of seconds instead; the log and `library status` name the
//!   mode. With events it still looks every `[Bibliothek] Nachsehen` seconds
//!   (default 60): events lost on network homes, or saves made while a sync
//!   ran, are found that way and then follow the quiet time as usual. After
//!   `[Bibliothek] Ruhezeit` seconds without a further change it commits
//!   (author = ElageR user, `<user>@<workstation>`, message
//!   "Bibliothek: <files> (<user>@<workstation>)"), fetches, rebases its own
//!   commits onto the server's (fast-forward when it has none) and pushes. It
//!   also fetches every `[Bibliothek] Abgleich` seconds. Lock files, backups,
//!   hidden and settings files are never committed ([`crate::gitpaths`]).
//! - **Conflict:** when the rebase does not go through, it is aborted (the
//!   files stay exactly as the user saved them, the local commit stays), the
//!   sync stops (a note in the state folder) and the user is told (desktop
//!   notification, `elager-cli status`, `elager-cli library status`). Nothing is
//!   ever overwritten or force-pushed. After resolving by hand (the server's
//!   state is already fetched: `git rebase origin/main` works offline),
//!   `elager-cli library sync` pushes and lifts the stop.

use crate::gitc::{self, Creds, Failure};
use crate::paths::{Paths, Settings};
use anyhow::{bail, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Address of the library repository on the session's server.
pub fn url(creds: &Creds) -> String {
    format!("{}/git/library.git", creds.server.trim_end_matches('/'))
}

/// Remote name in the clone.
const REMOTE: &str = "origin";
/// Branch of the server's repository.
const BRANCH: &str = "main";

/// The daemon's view of the library (shown by the status commands).
#[derive(Serialize, Clone, Debug, Default)]
pub struct LibState {
    pub dir: String,
    /// aus, nicht_angemeldet, keine_bibliothek, kein_klon, bereit, konflikt, fehler
    pub state: String,
    pub detail: Option<String>,
    /// last successful sync (local time)
    pub last_sync: Option<String>,
    /// message of the last commit made here
    pub last_commit: Option<String>,
    /// how saved files are noticed (events or polling, with the reason)
    pub watch: Option<String>,
}

/// A failed sync.
#[derive(Debug)]
pub struct SyncError {
    pub kind: Kind,
    pub msg: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// the server's commits do not fit onto the local ones: stopped, the user resolves
    Conflict,
    /// server not reached: later again
    Network,
    /// refused by the server, or a local problem
    Other,
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

fn other(e: anyhow::Error) -> SyncError {
    SyncError { kind: Kind::Other, msg: format!("{e:#}") }
}

/// What a sync did.
#[derive(Debug, Default)]
pub struct Outcome {
    pub committed: Option<String>,
    pub pulled: bool,
    pub pushed: bool,
    /// why the server's changes were not taken over this time (KiCad open,
    /// saved again meanwhile): another round follows
    pub deferred: Option<String>,
}

/// Whether `dir` is missing or an empty folder.
pub fn empty_or_missing(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(mut d) => d.next().is_none(),
        Err(_) => !dir.exists(),
    }
}

/// `git clone` of the library into `dir` (missing or empty).
pub fn clone(dir: &Path, creds: &Creds) -> Result<()> {
    let parent = dir.parent().ok_or_else(|| anyhow::anyhow!("Ungültiger Ordner {}", dir.display()))?;
    std::fs::create_dir_all(parent)?;
    // one clone at a time (the daemon and `library clone`): the second waits and
    // then finds the first one's clone
    let _lock = clone_lock(dir)?;
    if dir.join(".git").is_dir() {
        return Ok(());
    }
    if !empty_or_missing(dir) {
        bail!("{} ist nicht leer – ein Klon braucht einen leeren Ordner (vorhandene Bibliothek übernehmen: elager-cli library import <Ordner>)", dir.display());
    }
    let existed = dir.exists();
    let u = url(creds);
    let target = dir.to_string_lossy().into_owned();
    let o = gitc::run(parent, Some(creds), &["clone", "-q", "--origin", REMOTE, &u, &target], gitc::NETWORK)?;
    if !o.ok {
        // only what this clone made goes again (under the lock nobody else cloned)
        if !existed {
            let _ = std::fs::remove_dir_all(dir);
        } else if dir.join(".git").is_dir() {
            let _ = std::fs::remove_dir_all(dir.join(".git"));
        }
        bail!("Klonen der Bibliothek von {u}: {}", o.reason());
    }
    // a clone of an empty repository: on the server's branch
    if gitc::branch(dir).as_deref() != Some(BRANCH) && gitc::run(dir, None, &["rev-parse", "-q", "--verify", "HEAD"], gitc::LOCAL)?.stdout.is_empty() {
        gitc::must(dir, None, &["symbolic-ref", "HEAD", &format!("refs/heads/{BRANCH}")], gitc::LOCAL)?;
    }
    Ok(())
}

/// The lock a clone of `dir` holds while it runs (`.<name>.elager-clone.lock`
/// next to it): whoever holds it sees no clone half made.
pub fn clone_lock(dir: &Path) -> Result<std::fs::File> {
    let parent = dir.parent().ok_or_else(|| anyhow::anyhow!("Ungültiger Ordner {}", dir.display()))?;
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    lock_file(&parent.join(format!(".{name}.elager-clone.lock")))
}

/// An exclusive lock on `path` (created; `flock`, Windows `LockFileEx`), held while the file lives.
fn lock_file(path: &Path) -> Result<std::fs::File> {
    let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: valid open file descriptor.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            bail!("{} nicht sperrbar", path.display());
        }
    }
    // Windows: LockFileEx
    #[cfg(not(unix))]
    f.lock().map_err(|e| anyhow::anyhow!("{} nicht sperrbar: {e}", path.display()))?;
    Ok(f)
}

/// KiCad works with the library: a lock file in it, a process with it in its
/// command line or open files, or a running KiCad program (which may have any
/// library file loaded). Then the working tree is not updated from the server:
/// KiCad would write its stale copy back and revert the other change.
pub fn kicad_uses(dir: &Path) -> bool {
    crate::projsync::has_lock_files(dir) || !crate::projsync::processes_using(dir).is_empty() || crate::projsync::kicad_running()
}

/// Local time for the status.
pub fn now_local() -> String {
    chrono::Local::now().format("%d.%m.%Y %H:%M:%S").to_string()
}

/// Commit, fetch, rebase (or fast-forward), push. On a conflict the rebase is
/// aborted and the conflict note written; a successful sync removes the note.
/// `wait`: wait for another sync of the same clone, else Err(Other) "läuft schon".
pub fn sync(paths: &Paths, dir: &Path, creds: &Creds, wait: bool) -> std::result::Result<Outcome, SyncError> {
    if !dir.join(".git").is_dir() {
        return Err(SyncError { kind: Kind::Other, msg: format!("{} ist kein Klon der Bibliothek (elager-cli library clone)", dir.display()) });
    }
    let Some(_lock) = gitc::lock_repo(dir, wait).map_err(other)? else {
        return Err(SyncError { kind: Kind::Other, msg: "Ein Abgleich der Bibliothek läuft gerade schon".into() });
    };
    let r = sync_locked(dir, creds);
    match &r {
        Ok(_) => {
            let _ = std::fs::remove_file(paths.library_conflict_file());
        }
        Err(e) if e.kind == Kind::Conflict => {
            let _ = crate::paths::private_dir(&paths.state_dir);
            let _ = std::fs::write(paths.library_conflict_file(), format!("{} – {}\n", now_local(), e.msg));
        }
        Err(_) => {}
    }
    r
}

fn conflict(msg: String) -> SyncError {
    SyncError { kind: Kind::Conflict, msg }
}

fn sync_locked(dir: &Path, creds: &Creds) -> std::result::Result<Outcome, SyncError> {
    let mut out = Outcome::default();
    if gitc::operation_in_progress(dir) {
        return Err(conflict(format!("In {} ist ein Rebase oder Merge nicht abgeschlossen – erst beenden (git rebase --continue oder --abort)", dir.display())));
    }
    let branch = gitc::branch(dir).ok_or_else(|| conflict(format!("{}: kein Zweig ausgecheckt (losgelöster HEAD)", dir.display())))?;
    // files left with conflict markers are never committed
    let unmerged = gitc::unmerged(dir).map_err(other)?;
    if !unmerged.is_empty() {
        return Err(conflict(format!("{} Datei(en) mit ungelöstem Konflikt ({}) – erst bereinigen", unmerged.len(), gitc::files_summary(&unmerged))));
    }
    let staged = gitc::stage(dir).map_err(other)?;
    if !staged.is_empty() {
        let msg = format!("Bibliothek: {} ({}@{})", gitc::files_summary(&staged), creds.user, gitc::header_safe(&creds.workstation));
        if gitc::commit(dir, creds, &msg).map_err(other)? {
            out.committed = Some(msg);
        }
    }
    let upstream = format!("{REMOTE}/{BRANCH}");
    for attempt in 0..3 {
        let f = gitc::run(dir, Some(creds), &["fetch", "-q", REMOTE], gitc::NETWORK).map_err(other)?;
        if !f.ok {
            return Err(fail("Holen", &f));
        }
        let (ahead, behind) = match gitc::ahead_behind(dir, &upstream) {
            Some(ab) => ab,
            // the server's repository is still empty
            None => (1, 0),
        };
        if behind > 0 {
            // the working tree is only updated when nothing can get lost: saved
            // again since the commit (no autostash: a failed pop would leave
            // conflict markers to be committed), or KiCad has the library open
            let why = if gitc::dirty(dir).map_err(other)? {
                Some("seit dem Commit wieder gespeichert".to_string())
            } else if kicad_uses(dir) {
                Some("KiCad ist offen – Änderungen vom Server werden übernommen, sobald KiCad geschlossen ist".to_string())
            } else {
                None
            };
            if let Some(w) = why {
                out.deferred = Some(w);
                return Ok(out);
            }
            let ok = if ahead == 0 {
                gitc::run(dir, None, &["merge", "-q", "--ff-only", &upstream], gitc::LOCAL).map_err(other)?
            } else {
                gitc::run_as(dir, creds, &["rebase", "-q", &upstream], gitc::LOCAL).map_err(other)?
            };
            if !ok.ok {
                let stuck = gitc::operation_in_progress(dir);
                if stuck {
                    let _ = gitc::run(dir, None, &["rebase", "--abort"], gitc::LOCAL);
                    let _ = gitc::run(dir, None, &["merge", "--abort"], gitc::LOCAL);
                } else {
                    // git refused before touching anything: not a conflict of contents
                    return Err(SyncError { kind: Kind::Other, msg: format!("Übernehmen der Änderungen vom Server: {}", ok.reason()) });
                }
                return Err(conflict(format!("Änderungen auf dem Server passen nicht zu den lokalen ({}) – Abgleich angehalten, lokale Dateien unverändert", ok.reason())));
            }
            out.pulled = true;
        }
        let ahead = gitc::ahead_behind(dir, &upstream).map(|(a, _)| a).unwrap_or(1);
        if ahead == 0 {
            return Ok(out);
        }
        let refspec = format!("HEAD:refs/heads/{BRANCH}");
        let p = gitc::run(dir, Some(creds), &["push", "-q", REMOTE, &refspec], gitc::NETWORK).map_err(other)?;
        if p.ok {
            out.pushed = true;
            // keep the upstream of the branch for people using git by hand
            let _ = gitc::run(dir, None, &["branch", "-q", "--set-upstream-to", &upstream, &branch], gitc::LOCAL);
            return Ok(out);
        }
        // someone pushed in between: fetch and rebase again
        if gitc::classify(&p.stderr) == Failure::Behind && attempt < 2 {
            continue;
        }
        return Err(fail("Hochladen", &p));
    }
    Err(SyncError { kind: Kind::Other, msg: "Hochladen gelang nach drei Versuchen nicht (der Server ändert sich laufend)".into() })
}

fn fail(what: &str, o: &gitc::Out) -> SyncError {
    let kind = match gitc::classify(&o.stderr) {
        Failure::Network => Kind::Network,
        _ => Kind::Other,
    };
    SyncError { kind, msg: format!("{what}: {}", o.reason()) }
}

/// Copies the library folder `src` into the clone `dir` (hidden, lock, backup
/// and settings files left out, symlinks skipped) and syncs. Refuses when a
/// file exists in the clone with other content (nothing is copied then).
pub fn import(paths: &Paths, dir: &Path, src: &Path, creds: &Creds) -> Result<(usize, std::result::Result<Outcome, SyncError>)> {
    let src = std::fs::canonicalize(src).map_err(|e| anyhow::anyhow!("{}: {e}", src.display()))?;
    if !src.is_dir() {
        bail!("{} ist kein Ordner", src.display());
    }
    if !dir.join(".git").is_dir() {
        bail!("{} ist noch kein Klon – zuerst: elager-cli library clone", dir.display());
    }
    let clone = std::fs::canonicalize(dir)?;
    if src.starts_with(&clone) || clone.starts_with(&src) {
        bail!("Quelle und Klon dürfen nicht ineinander liegen");
    }
    let mut files = Vec::new();
    walk(&src, &src, &mut files, 0)?;
    let mut clash = Vec::new();
    let mut todo = Vec::new();
    for rel in files {
        let (from, to) = (src.join(&rel), clone.join(&rel));
        match std::fs::read(&to) {
            Ok(have) => {
                if have != std::fs::read(&from)? {
                    clash.push(rel);
                }
            }
            Err(_) => todo.push(rel),
        }
    }
    if !clash.is_empty() {
        let shown: Vec<String> = clash.iter().take(5).map(|p| p.display().to_string()).collect();
        bail!(
            "{} Datei(en) gibt es in der Bibliothek schon mit anderem Inhalt, z. B. {} – nichts übernommen (die Dateien im Klon von Hand zusammenführen)",
            clash.len(),
            shown.join(", ")
        );
    }
    for rel in &todo {
        let to = clone.join(rel);
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p)?;
        }
        std::fs::copy(src.join(rel), &to)?;
    }
    let r = sync(paths, &clone, creds, true);
    Ok((todo.len(), r))
}

/// Files below `dir` (relative to `root`) that may go into the library.
fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>, depth: usize) -> Result<()> {
    if depth > 32 {
        return Ok(());
    }
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let p = e.path();
        let rel = p.strip_prefix(root).unwrap_or(&p).to_path_buf();
        let rel_s = rel.to_string_lossy().replace('\\', "/");
        if crate::gitpaths::withheld_import(&rel_s) {
            continue;
        }
        let t = e.file_type()?;
        if t.is_dir() {
            walk(root, &p, out, depth + 1)?;
        } else if t.is_file() {
            out.push(rel);
        }
    }
    Ok(())
}

/// Fingerprint of the clone's files that may be committed (names, sizes,
/// modification times): changes when something was saved.
pub fn fingerprint(dir: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut entries = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(dir).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            if rel == ".git" || crate::gitpaths::withheld_import(&rel) {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                if depth < 32 && entries.len() < 500_000 {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
            entries.push((rel, m.len(), t));
        }
    }
    entries.sort();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    entries.hash(&mut h);
    h.finish()
}

/// The daemon's library loop: clone when there is none, watch, debounce,
/// sync, fetch now and then, stop on a conflict. Never returns.
pub async fn run_loop(paths: Paths, state: Arc<Mutex<LibState>>, notify: crate::daemon::Notifier) {
    let mut last_fp: Option<(PathBuf, u64)> = None;
    let mut changed_at: Option<Instant> = None;
    let mut last_sync: Option<Instant> = None;
    let mut told: Option<String> = None;
    let mut hinted: Option<String> = None;
    let mut clone_tried: Option<Instant> = None;
    let mut watcher: Option<crate::watch::DirWatcher> = None;
    // an event arrived since the last look (or there was no look yet)
    let mut event_seen = true;
    // last look at the clone (with events: a safety look every `Nachsehen` s)
    let mut last_look = Instant::now();
    loop {
        let settings = Settings::load(&paths);
        let dir = settings.library(&paths);
        let quiet = settings.library_quiet();
        let fetch = settings.library_fetch();
        let poll = quiet.min(Duration::from_secs(2)).max(Duration::from_millis(250));
        let set = |st: &str, detail: Option<String>| {
            let mut g = state.lock().unwrap();
            g.dir = dir.display().to_string();
            g.state = st.to_string();
            g.detail = detail;
        };
        let mut tell = |title: &str, msg: &str| {
            if told.as_deref() != Some(msg) {
                eprintln!("{title}: {msg}");
                notify(title, msg);
                told = Some(msg.to_string());
            }
        };
        // libraries KiCad does not know yet, stale entries in its tables (after a
        // clone, changes from the server or a local commit); never applied
        let mut hint_new = |p: crate::kicadsetup::Pending| {
            if p.is_empty() {
                return;
            }
            let msg = crate::kicadsetup::hint(&p);
            if hinted.as_deref() != Some(msg.as_str()) {
                eprintln!("{msg}");
                notify(if p.new.is_empty() { "ElageR: veraltete Bibliothekseinträge" } else { "ElageR: neue Bibliotheken" }, &msg);
                hinted = Some(msg);
            }
        };
        'round: {
            if !settings.library_auto() {
                set("aus", Some("[Bibliothek] Automatisch=nein".into()));
                break 'round;
            }
            let Some(creds) = crate::daemon::creds() else {
                set("nicht_angemeldet", None);
                break 'round;
            };
            if let Ok(note) = std::fs::read_to_string(paths.library_conflict_file()) {
                let note = note.trim().to_string();
                set("konflikt", Some(note.clone()));
                tell("ElageR: Bibliothek – Konflikt", &format!("{note}. Details: elager-cli library status"));
                break 'round;
            }
            if !dir.join(".git").is_dir() {
                // a watcher of a former clone in this folder sees nothing of a new one
                watcher = None;
                if !empty_or_missing(&dir) {
                    set("kein_klon", Some(format!("{} ist kein Klon – elager-cli library import <Ordner> oder [Bibliothek] Ordner ändern", dir.display())));
                    break 'round;
                }
                if clone_tried.is_some_and(|t| t.elapsed() < fetch) {
                    break 'round;
                }
                clone_tried = Some(Instant::now());
                match creds.api().raw("GET", "/api/info", None, crate::client::TIMEOUT).await {
                    Ok((200, v)) if v["library_git_url"].is_null() => {
                        set("keine_bibliothek", Some("Der Server führt keine Bibliothek ([Dateien] Library)".into()));
                        break 'round;
                    }
                    Ok((200, _)) => {}
                    Ok((code, _)) => {
                        set("fehler", Some(format!("Server antwortet mit Status {code}")));
                        break 'round;
                    }
                    Err(e) => {
                        set("fehler", Some(format!("{e:#}")));
                        break 'round;
                    }
                }
                let _busy = crate::selfupdate::busy().await;
                let (d, c) = (dir.clone(), creds.clone());
                match tokio::task::spawn_blocking(move || clone(&d, &c)).await {
                    Ok(Ok(())) => {
                        eprintln!("Bibliothek nach {} geklont", dir.display());
                        let d = dir.clone();
                        hint_new(tokio::task::spawn_blocking(move || crate::kicadsetup::pending(&d)).await.unwrap_or_default());
                        set("bereit", None);
                        state.lock().unwrap().last_sync = Some(now_local());
                        last_sync = Some(Instant::now());
                        last_fp = None;
                    }
                    Ok(Err(e)) => set("fehler", Some(format!("{e:#}"))),
                    Err(_) => {}
                }
                break 'round;
            }
            // watch the clone (again, when the folder or the setting changed)
            if watcher.as_ref().is_none_or(|w| w.dir != dir || w.forced_poll != settings.library_watch_poll) {
                let w = crate::watch::DirWatcher::new(&dir, settings.library_watch_poll);
                let how = w.mode.describe(poll);
                eprintln!("Bibliothek {}: Änderungen per {how} beobachtet", dir.display());
                state.lock().unwrap().watch = Some(how);
                watcher = Some(w);
                event_seen = true;
            }
            let by_events = watcher.as_ref().is_some_and(|w| w.events());
            // with events the folder is only looked at after one (or on the first round)
            let safety = settings.library_safety();
            let look = !by_events || event_seen || last_look.elapsed() >= safety || last_fp.as_ref().is_none_or(|(pd, _)| *pd != dir);
            event_seen = false;
            if look {
                last_look = Instant::now();
            }
            let fp = if look {
                let d = dir.clone();
                let Ok(fp) = tokio::task::spawn_blocking(move || fingerprint(&d)).await else { break 'round };
                fp
            } else {
                last_fp.as_ref().map(|(_, f)| *f).unwrap_or_default()
            };
            match &last_fp {
                Some((pd, old)) if *pd == dir => {
                    if *old != fp {
                        changed_at = Some(Instant::now());
                        last_fp = Some((dir.clone(), fp));
                    }
                }
                // first look (or another folder): whatever was saved before goes
                // up after the quiet time (a sync without changes costs nothing)
                _ => {
                    last_fp = Some((dir.clone(), fp));
                    changed_at = Some(Instant::now());
                }
            }
            let due_change = changed_at.is_some_and(|t| t.elapsed() >= quiet);
            let due_fetch = last_sync.is_none_or(|t| t.elapsed() >= fetch);
            if !(due_change || due_fetch) {
                if changed_at.is_some() {
                    set("bereit", Some("Änderung erkannt – wird nach der Ruhezeit übernommen".into()));
                }
                break 'round;
            }
            // a restart of the daemon (program updated) waits for the sync
            let _busy = crate::selfupdate::busy().await;
            let (d, c, p) = (dir.clone(), creds.clone(), paths.clone());
            let r = tokio::task::spawn_blocking(move || sync(&p, &d, &c, false)).await;
            last_sync = Some(Instant::now());
            changed_at = None;
            match r {
                Ok(Ok(o)) => {
                    told = None;
                    set("bereit", o.deferred.clone());
                    if o.deferred.is_some() {
                        // again in a little while (not every few seconds for a whole KiCad session)
                        let again = Duration::from_secs(15).max(quiet);
                        last_sync = Instant::now().checked_sub(fetch.saturating_sub(again));
                    }
                    // libraries came or went: from the server or by a local commit
                    let libs_may_differ = o.pulled || o.committed.is_some();
                    {
                        let mut g = state.lock().unwrap();
                        g.last_sync = Some(now_local());
                        if let Some(m) = o.committed {
                            eprintln!("{m}");
                            g.last_commit = Some(m);
                        }
                    }
                    if libs_may_differ {
                        let d = dir.clone();
                        hint_new(tokio::task::spawn_blocking(move || crate::kicadsetup::pending(&d)).await.unwrap_or_default());
                    }
                }
                Ok(Err(e)) if e.msg.contains("läuft gerade schon") => changed_at = Some(Instant::now()),
                Ok(Err(e)) => match e.kind {
                    Kind::Conflict => {
                        set("konflikt", Some(e.msg.clone()));
                        tell("ElageR: Bibliothek – Konflikt", &format!("{}. Details: elager-cli library status", e.msg));
                    }
                    // offline: quietly later again (the commit is made already)
                    Kind::Network => set("fehler", Some(e.msg)),
                    Kind::Other => {
                        set("fehler", Some(e.msg.clone()));
                        tell("ElageR: Bibliothek nicht abgeglichen", &e.msg);
                    }
                },
                Err(_) => {}
            }
            // what the sync itself changed (pulled files) is no change of the user
            let d = dir.clone();
            if let Ok(fp) = tokio::task::spawn_blocking(move || fingerprint(&d)).await {
                last_fp = Some((dir.clone(), fp));
            }
        }
        match watcher.as_mut().filter(|w| w.events() && w.dir == dir && dir.join(".git").is_dir()) {
            Some(w) => {
                // until an event, the end of the quiet time or the next fetch; at
                // the latest after a few seconds (session, settings, conflict note)
                let mut next = Duration::from_secs(5).min(settings.library_safety().saturating_sub(last_look.elapsed()));
                if let Some(t) = changed_at {
                    next = next.min(quiet.saturating_sub(t.elapsed()));
                }
                if let Some(t) = last_sync {
                    next = next.min(fetch.saturating_sub(t.elapsed()));
                }
                if w.wait(next.max(Duration::from_millis(100))).await {
                    event_seen = true;
                }
            }
            None => tokio::time::sleep(poll).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_sees_saved_files_only() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".git")).unwrap();
        std::fs::write(d.path().join("a.kicad_sym"), "1").unwrap();
        let a = fingerprint(d.path());
        // lock files, backups and git's own folder do not count
        std::fs::write(d.path().join("~a.kicad_sym.lck"), "x").unwrap();
        std::fs::write(d.path().join(".git/index"), "x").unwrap();
        std::fs::write(d.path().join("a.kicad_sym.bak"), "x").unwrap();
        assert_eq!(fingerprint(d.path()), a);
        std::fs::write(d.path().join("a.kicad_sym"), "22").unwrap();
        assert_ne!(fingerprint(d.path()), a);
        assert!(empty_or_missing(&d.path().join("nix")));
        assert!(!empty_or_missing(d.path()));
    }
}
