// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The working state of a variant line for the views (files, 3D, Gerber,
//! WebDAV): a read-only copy of the head of its branch `variante/<Name>`.
//!
//! - **Read from git:** the files come from the git objects of the branch
//!   head (`git archive`), never from the project folder, whose working tree
//!   stays on the main line; nothing is checked out there.
//! - **Where:** below ElageR's cache of revision copies
//!   (`<cache>/revisions/linie-p<Projekt>-<Name>-<Commit16>/<Ordner>`), served
//!   like the copies of released versions (read-only, never a document root).
//!   One copy per commit: a head that did not move reuses its copy.
//! - **Cleanup:** the age of a copy is its last use (every request for it
//!   touches its marker `fertig`). When a line's head moved, its older copies
//!   go once not used for [`REPLACED_AGE`] (a view may still read them); once
//!   a day (and at the start of ElageR) copies not used for [`UNUSED_AGE`];
//!   deleting a variant removes its copies ([`remove_line`]).
//! - **WebDAV** asks for the head of a line on every request: the commit is
//!   kept for [`HEAD_TTL`] ([`snapshot_cached`]).
//! - **Main line:** its working state is the project folder itself; released
//!   versions of any line use [`super::revisions::snapshot`] (their tag).

use super::{conflict, invalid, variants};
use crate::db::Db;
use anyhow::Result;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Start of the folder names of line copies in the cache.
const PREFIX: &str = "linie-";
/// An older copy of a line whose head moved is removed after this.
pub const REPLACED_AGE: Duration = Duration::from_secs(10 * 60);
/// Copies not touched for this long are removed at start.
pub const UNUSED_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// The copy of a line's head.
#[derive(Debug, Clone, Serialize)]
pub struct LineSnapshot {
    /// The variant's name.
    pub line: String,
    pub branch: String,
    /// Head commit the copy shows.
    pub commit: String,
    /// Local path of the copy (used like the project folder).
    pub path: String,
    /// Read-only WebDAV address of the view (set by the server when WebDAV is
    /// set up, `crate::dav::variant_location`).
    pub dav: Option<String>,
}

/// Cache key of the copy of line `name` of project `id` at `commit`.
fn key(id: i64, name: &str, commit: &str) -> String {
    format!("{PREFIX}p{id}-{name}-{}", &commit[..commit.len().min(16)])
}

/// Whether the cache entry `entry` is a copy of line `name` of project `id`
/// (any commit): `linie-p<id>-<name>-<16 hex>`, exactly; `RPI` never matches
/// the copies of `RPI-2`.
fn is_copy_of(entry: &str, id: i64, name: &str) -> bool {
    entry
        .strip_prefix(&format!("{PREFIX}p{id}-{name}-"))
        .is_some_and(|c| c.len() == 16 && c.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// How long [`snapshot_cached`] trusts a head it looked up.
pub const HEAD_TTL: Duration = Duration::from_secs(5);

type HeadCache = std::sync::Mutex<std::collections::HashMap<(i64, String), (LineSnapshot, std::time::Instant)>>;

fn heads() -> &'static HeadCache {
    static HEADS: std::sync::OnceLock<HeadCache> = std::sync::OnceLock::new();
    HEADS.get_or_init(Default::default)
}

/// [`snapshot`], reusing a copy looked up within [`HEAD_TTL`] (WebDAV clients
/// send many requests in a row); a moved head shows after at most that long.
pub async fn snapshot_cached(db: &Db, id: i64, dir: &Path, cache: &Path, name: &str) -> Result<LineSnapshot> {
    let k = (id, name.trim().to_ascii_lowercase());
    let hit = heads().lock().ok().and_then(|m| m.get(&k).filter(|(_, t)| t.elapsed() < HEAD_TTL).map(|(s, _)| s.clone()));
    if let Some(s) = hit.filter(|s| Path::new(&s.path).is_dir()) {
        return Ok(s);
    }
    let s = snapshot(db, id, dir, cache, name).await?;
    if let Ok(mut m) = heads().lock() {
        m.retain(|_, (_, t)| t.elapsed() < HEAD_TTL);
        m.insert(k, (s.clone(), std::time::Instant::now()));
    }
    Ok(s)
}

/// Read-only copy of the head of variant `name` of project `id` (repository
/// `dir`, the project folder) below `cache`.
pub async fn snapshot(db: &Db, id: i64, dir: &Path, cache: &Path, name: &str) -> Result<LineSnapshot> {
    if variants::is_main(Some(name)) {
        return Err(invalid("Die Hauptlinie ist der Projektordner selbst – keine Kopie nötig"));
    }
    let l = variants::find(db, id, Some(name)).await?;
    if !dir.join(".git").exists() {
        return Err(conflict("Der Projektordner ist kein Git-Repository – Varianten gibt es nur im Repository"));
    }
    let commit = crate::gitrepo::branch_commit(dir, &l.branch)
        .await
        .map_err(|e| conflict(e.to_string()))?
        .ok_or_else(|| conflict(format!("Den Zweig {} der Variante gibt es im Repository nicht", l.branch)))?;
    let k = key(id, &l.name, &commit);
    let had = cache.join(&k).join("fertig").is_file();
    let path = super::revisions::build_snapshot(dir, &commit, &k, cache).await?;
    let (cache2, line) = (cache.to_path_buf(), l.name.clone());
    if had {
        // in use: its age starts again
        let marker = cache.join(&k).join("fertig");
        tokio::task::spawn_blocking(move || touch(&marker));
    } else {
        // a new head: copies of earlier heads of this line go once unused long enough
        tokio::task::spawn_blocking(move || prune_line(&cache2, id, &line, &k, REPLACED_AGE));
    }
    Ok(LineSnapshot { line: l.name, branch: l.branch, commit, path: path.display().to_string(), dav: None })
}

/// The commit (its first 16 characters) of the line copy of variant `name` of
/// project `id` that `path` lies in; None outside such a copy.
pub fn commit_of_copy(path: &Path, id: i64, name: &str) -> Option<String> {
    path.ancestors().find_map(|a| {
        let n = a.file_name()?.to_string_lossy().into_owned();
        is_copy_of(&n, id, name).then(|| n.rsplit('-').next().unwrap_or_default().to_string())
    })
}

/// The root schematic of a copy: the `.kicad_sch` next to the `.kicad_pro`
/// at its top, else the only `.kicad_sch` there.
pub fn root_schematic(dir: &Path) -> Option<PathBuf> {
    if let Some(sch) = crate::domain::kicad::project_file(dir).map(|p| p.with_extension("kicad_sch")).filter(|p| p.is_file()) {
        return Some(sch);
    }
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("kicad_sch")))
        .collect();
    (all.len() == 1).then(|| all.remove(0))
}

/// Sets the modification time of the marker file `p` to now.
fn touch(p: &Path) {
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(p) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }
}

/// Time since the last use of a cache entry: of its marker `fertig` when
/// there is one (touched on every use), else of the entry itself.
fn age(p: &Path) -> Option<Duration> {
    let marker = p.join("fertig");
    let at = if marker.is_file() { marker } else { p.to_path_buf() };
    std::fs::symlink_metadata(at).ok()?.modified().ok()?.elapsed().ok()
}

/// Removes every copy of line `name` of project `id` (the variant is gone)
/// and forgets its head; returns how many.
pub fn remove_line(cache: &Path, id: i64, name: &str) -> usize {
    if let Ok(mut m) = heads().lock() {
        m.remove(&(id, name.to_ascii_lowercase()));
    }
    prune_line(cache, id, name, "", Duration::ZERO)
}

/// Removes the copies of line `name` of project `id` other than `keep` that
/// are older than `min_age`; returns how many.
fn prune_line(cache: &Path, id: i64, name: &str, keep: &str, min_age: Duration) -> usize {
    let Ok(rd) = std::fs::read_dir(cache) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let entry = e.file_name().to_string_lossy().into_owned();
        if entry == keep || !is_copy_of(&entry, id, name) || age(&e.path()).is_none_or(|a| a < min_age) {
            continue;
        }
        if super::revisions::remove_tree(&e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

/// Removes line copies (never copies of released versions) in `cache` not
/// changed for `min_age`; returns how many.
pub fn remove_unused(cache: &Path, min_age: Duration) -> usize {
    let Ok(rd) = std::fs::read_dir(cache) else { return 0 };
    let mut n = 0;
    for e in rd.flatten() {
        let entry = e.file_name().to_string_lossy().into_owned();
        // also a leftover temporary folder of a line copy (`<key>.tmp-…`)
        if !entry.starts_with(PREFIX) || age(&e.path()).is_none_or(|a| a < min_age) {
            continue;
        }
        // a symlink is never followed
        if e.file_type().is_ok_and(|t| t.is_symlink()) {
            let _ = std::fs::remove_file(e.path());
            continue;
        }
        if super::revisions::remove_tree(&e.path()).is_ok() {
            n += 1;
        }
    }
    n
}

/// Start of ElageR and once a day: line copies not used for [`UNUSED_AGE`] go.
pub fn remove_stale(cache: Option<PathBuf>) {
    let Some(cache) = cache else { return };
    let n = remove_unused(&cache, UNUSED_AGE);
    if n > 0 {
        tracing::info!("{n} alte Kopie(n) von Variantenständen aus dem Zwischenspeicher entfernt");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        let c = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(key(24, "RPI", c), "linie-p24-RPI-0123456789abcdef");
        assert!(is_copy_of("linie-p24-RPI-0123456789abcdef", 24, "RPI"));
        assert!(!is_copy_of("linie-p24-RPI-2-0123456789abcdef", 24, "RPI"));
        assert!(!is_copy_of("linie-p2-RPI-0123456789abcdef", 24, "RPI"));
        assert!(!is_copy_of("linie-p24-RPI-0123456789abcdef.tmp-1-0", 24, "RPI"));
        assert!(!is_copy_of("0123456789abcdef-v1.0-RPI-A", 24, "RPI"));
    }

    #[test]
    fn commit_of_a_copy() {
        let p = Path::new("/c/revisions/linie-p24-RPI-0123456789abcdef/Board/Board.kicad_sch");
        assert_eq!(commit_of_copy(p, 24, "RPI").as_deref(), Some("0123456789abcdef"));
        assert_eq!(commit_of_copy(p, 24, "BPI"), None);
        assert_eq!(commit_of_copy(Path::new("/projekte/Board/Board.kicad_sch"), 24, "RPI"), None);
    }

    #[test]
    fn cleanup_keeps_versions_and_fresh_copies() {
        let d = tempfile::tempdir().unwrap();
        for n in ["linie-p1-RPI-0123456789abcdef", "linie-p1-RPI-fedcba9876543210", "0123456789abcdef-v1.0-A"] {
            std::fs::create_dir_all(d.path().join(n).join("Board")).unwrap();
            std::fs::write(d.path().join(n).join("Board/a.txt"), "x").unwrap();
        }
        // nothing is old enough
        assert_eq!(prune_line(d.path(), 1, "RPI", "linie-p1-RPI-fedcba9876543210", REPLACED_AGE), 0);
        assert_eq!(remove_unused(d.path(), UNUSED_AGE), 0);
        // without an age limit: the other copy of the line goes, the kept one and the version stay
        assert_eq!(prune_line(d.path(), 1, "RPI", "linie-p1-RPI-fedcba9876543210", Duration::ZERO), 1);
        assert!(d.path().join("linie-p1-RPI-fedcba9876543210").is_dir());
        assert!(d.path().join("0123456789abcdef-v1.0-A").is_dir());
        assert_eq!(remove_unused(d.path(), Duration::ZERO), 1);
        assert!(d.path().join("0123456789abcdef-v1.0-A").is_dir());
        // the age is the last use (its marker), and a deleted variant takes its copies along
        let c = d.path().join("linie-p1-RPI-0123456789abcdef");
        std::fs::create_dir_all(c.join("Board")).unwrap();
        std::fs::write(c.join("fertig"), "").unwrap();
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        std::fs::OpenOptions::new().write(true).open(c.join("fertig")).unwrap().set_modified(old).unwrap();
        assert!(age(&c).unwrap() >= Duration::from_secs(3500));
        touch(&c.join("fertig"));
        assert!(age(&c).unwrap() < Duration::from_secs(60));
        assert_eq!(remove_line(d.path(), 1, "RPI"), 1);
        assert!(!c.exists());
    }
}
