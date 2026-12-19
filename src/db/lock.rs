// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Local instance lock for SQLite databases: one ElagER process per database
//! file and OS user on this machine, whatever path (symlink, hard link, other
//! run dir) it is opened through. The lock is a file in the user's ElagER state
//! dir named after the device and inode of the database file; nothing is
//! created next to the database (that is EleLa's folder). Two OS users on the
//! same file do not lock each other out (multi-user operation is no goal).
//! Windows has no inode here: the key is the hash of the canonical path, so a
//! hard link or another share path counts as another database.
//!
//! PostgreSQL and MySQL need no lock here: one instance per database and per
//! port is ensured by the IPC endpoints (see `instance`), and the extension
//! upgrade is guarded in the database itself (see `guard`). Other databases
//! and other ports are never affected.

use anyhow::{Context, Result};

/// Held for the life of the process (None: nothing to lock).
pub struct DbLock {
    _file: Option<std::fs::File>,
}

/// Takes the local lock of the database at `url` (SQLite only).
pub fn acquire(url: &str, display_url: &str) -> Result<DbLock> {
    let none = DbLock { _file: None };
    let Some(file) = crate::instance::sqlite_file(url) else {
        return Ok(none); // other backend or in-memory
    };
    // a missing file is reported by the connect that follows
    let Ok(meta) = std::fs::metadata(&file) else {
        return Ok(none);
    };
    #[cfg(unix)]
    let key = {
        use std::os::unix::fs::MetadataExt;
        format!("sqlite-{:x}-{:x}", meta.dev(), meta.ino())
    };
    #[cfg(windows)]
    let key = {
        let _ = &meta;
        let p = std::fs::canonicalize(&file).unwrap_or(file.clone());
        format!("sqlite-{:016x}", crate::instance::fnv1a64(p.display().to_string().to_lowercase().as_bytes()))
    };
    let dir = crate::instance::lock_dir();
    crate::instance::ensure_private_dir(&dir).context("Sperrverzeichnis für SQLite-Datenbanken")?;
    let path = dir.join(format!("{key}.lock"));
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(0); // exclusive while open
    }
    // Windows opens the lock file exclusively (share mode 0), so the holder is
    // also written next to it, where others can read it
    let info = path.with_extension("info");
    let busy = |f: &std::path::Path| {
        let read = |p: &std::path::Path| std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let who = read(f).or_else(|| read(&info));
        crate::daemon::Lasting::taken(format!(
            "Die Datenbank {display_url} wird bereits von einem anderen ElagER-Prozess benutzt ({}; Sperre {}). \
             Es darf nur ein ElagER-Prozess je Datenbank laufen.",
            who.unwrap_or_else(|| "Halter unbekannt".into()),
            f.display()
        ))
    };
    let f = match opts.open(&path) {
        Ok(f) => f,
        #[cfg(windows)]
        Err(e) if e.raw_os_error() == Some(32) => return Err(busy(&path)), // sharing violation
        Err(e) => return Err(e).with_context(|| format!("Sperrdatei {} nicht anlegbar", path.display())),
    };
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: valid open file descriptor.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
                return Err(busy(&path));
            }
            return Err(e).with_context(|| format!("Sperre {} nicht setzbar", path.display()));
        }
    }
    {
        use std::io::{Seek, Write};
        let holder = format!(
            "PID {}, Benutzer {}, seit {}, Datei {}",
            std::process::id(),
            crate::domain::os_user(),
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            file.display()
        );
        let mut w = &f;
        let _ = w.set_len(0);
        let _ = w.seek(std::io::SeekFrom::Start(0));
        let _ = writeln!(w, "{holder}");
        if cfg!(windows) {
            let _ = std::fs::write(&info, format!("{holder}\n"));
        }
    }
    Ok(DbLock { _file: Some(f) })
}
