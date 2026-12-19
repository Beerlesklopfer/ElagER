// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! WebDAV access to the document roots (`/dav/`), so KiCad on the users' PCs can
//! open and save the project folders that live on the server (GVfs/davfs2,
//! Windows network drive, macOS Finder).
//!
//! - Every `--doc-root` is one top-level folder `/dav/<name>/` (last path component,
//!   `-2`, `-3` … when names repeat). Without a document root `/dav/` answers 404.
//! - Paths are confined to their root for every operation, including the targets of
//!   MOVE/COPY: the real path (symlinks resolved) must stay inside, and no component
//!   may start with `.` (`.git` with the released revisions, `.local`, `.ssh` …) or be
//!   a settings or database file ([`crate::files::sensitive_name`]). Such entries are
//!   left out of listings, read as 404 and refuse writing with 403.
//! - Reading needs any access to ElagER; writing needs the right `projekte`
//!   (project folders belong to the projects), or local/token access. An open
//!   network server (no users, no token) is read-only here. Writing is possible
//!   only below the folders of `[Dateien] DavSchreibbar` (`--dav-writable`).
//! - Host and Origin are checked like for /api (DNS rebinding); a write with a
//!   foreign Origin is refused in every mode.
//! - PUT streams into a temporary file in the target folder and renames it over the
//!   target when complete (atomic, permissions of a replaced file kept).
//! - WebDAV locks are faked (Windows and macOS need LOCK to mount writable). Real
//!   locks are ElagER's project folder locks ([`crate::domain::folderlocks`]):
//!   while another user holds the lock of a project folder, every write into it
//!   (PUT, DELETE, MKCOL, PROPPATCH, LOCK, MOVE source and target, COPY target)
//!   answers 423 Locked with the holder's name – also with the token or from this
//!   computer (no user). KiCad takes them: a user creating a KiCad lock file
//!   `~<file>.lck` in a project folder (PUT, LOCK, COPY/MOVE target) locks the
//!   folder before the file is written; when the holder removes the last of these
//!   files (DELETE, MOVE away), the lock is released. Besides, they can be taken
//!   and released over `/api/folder-lock` ([`folder_lock`]), with the same
//!   credentials as `/dav` (HTTP Basic).
//! - Variants of a project (git branches `variante/<Name>`) are read-only at
//!   `/dav/@varianten/<Projekt-ID>/<Name>/`: the files at the head of the
//!   branch, from the read-only copy of [`crate::domain::lineview`] (never the
//!   project folder, which stays on the main line). Every write there answers
//!   403; variants are changed with `elager-cli` (git). A document root named
//!   `@varianten` is listed as `@varianten-2`.

use crate::api::{Access, Shared};
use crate::auth::{LoginError, Peer, Right};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use dav_server::davpath::DavPath;
use dav_server::fakels::FakeLs;
use dav_server::fs::{DavDirEntry, DavFile, DavFileSystem, DavMetaData, FsError, FsFuture, FsResult, FsStream, OpenOptions, ReadDirMeta};
use dav_server::localfs::LocalFs;
use dav_server::{DavConfig, DavHandler};
use futures_util::StreamExt;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, CONTROLS};
use std::io::SeekFrom;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Largest file accepted by PUT (KiCad boards with 3D models stay far below).
pub const PUT_MAX: u64 = 256 * 1024 * 1024;

/// Top-level name of the read-only variant views (`/dav/@varianten/<id>/<Name>/`).
pub const VARIANTS: &str = "@varianten";

/// URL path of the read-only WebDAV view of variant `name` of project `id`.
pub fn variant_location(id: i64, name: &str) -> String {
    format!("/dav/{VARIANTS}/{id}/{}/", enc(name))
}

/// Characters escaped in a path segment of a `/dav/` URL.
const SEGMENT: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'\\')
    .add(b'^')
    .add(b'|')
    .add(b'[')
    .add(b']');

fn enc(s: &str) -> String {
    utf8_percent_encode(s, SEGMENT).to_string()
}

/// Never shown or written over DAV: hidden entries and settings/database files.
fn hidden(name: &str) -> bool {
    name.starts_with('.') || crate::files::sensitive_name(name)
}

/// Names Windows treats specially: alternate data streams (`a:b`), names it trims
/// (trailing `.` or space) and 8.3 short names (`PROGRA~1`) that could reach a
/// hidden entry by another name. Checked on every platform in the tests, applied
/// on Windows servers.
fn windows_bad_segment(name: &str) -> bool {
    let b = name.as_bytes();
    name.contains(':') || name.ends_with('.') || name.ends_with(' ') || b.windows(2).any(|w| w[0] == b'~' && w[1].is_ascii_digit())
}

/// A path segment that is not reachable over DAV.
fn bad_segment(name: &str) -> bool {
    hidden(name) || (cfg!(windows) && windows_bad_segment(name))
}

/// The top-level folders: (name in the URL, canonical document root).
pub fn roots(fa: &crate::files::FileAccess) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for r in &fa.roots {
        let base = r
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty() && !bad_segment(n))
            .unwrap_or_else(|| "root".into());
        let mut name = base.clone();
        let mut n = 2;
        // the variant views own their name
        while out.iter().any(|(x, _)| x.eq_ignore_ascii_case(&name)) || name.eq_ignore_ascii_case(VARIANTS) {
            name = format!("{base}-{n}");
            n += 1;
        }
        out.push((name, r.clone()));
    }
    out
}

/// URL path (`/dav/<root>/<rel>/`) of a canonical local folder or file inside a
/// document root; None outside or below a hidden entry.
pub fn location(fa: &crate::files::FileAccess, local: &Path) -> Option<String> {
    // the most specific root (roots may be nested)
    let (name, root) = roots(fa).into_iter().filter(|(_, r)| local.starts_with(r)).max_by_key(|(_, r)| r.components().count())?;
    let rest = local.strip_prefix(&root).ok()?;
    let mut url = format!("/dav/{}/", enc(&name));
    for c in rest.components() {
        let s = c.as_os_str().to_string_lossy();
        if bad_segment(&s) {
            return None;
        }
        url.push_str(&enc(&s));
        url.push('/');
    }
    if !local.is_dir() {
        url.pop();
    }
    Some(url)
}

/// Decoded `/dav/…` path of a canonical local folder or file ([`location`] without
/// percent-encoding), e.g. `/dav/projects/Verstärker/`.
pub fn dav_path(fa: &crate::files::FileAccess, local: &Path) -> Option<String> {
    location(fa, local).map(|u| percent_decode_str(&u).decode_utf8_lossy().into_owned())
}

/// A canonical path lies below a folder WebDAV may write to (`[Dateien] DavSchreibbar`).
pub fn writable(fa: &crate::files::FileAccess, real: &Path) -> bool {
    fa.dav_writable.iter().any(|w| real.starts_with(w))
}

// ---------------------------------------------------------------- confinement

#[derive(Clone, Copy, PartialEq, Debug)]
enum Op {
    Read,
    Write,
    /// delete or move away: never the root or a writable folder itself
    Remove,
}

/// Where `rel` below `root` really is: (local path, real location with symlinks
/// resolved). Refused when the real location leaves the root, passes a hidden entry
/// or is not served by [`crate::files::FileAccess::allowed`] (Windows: hidden and
/// system entries, AppData). Reading such a path answers "not found", writing
/// "forbidden". Writability is not checked here.
fn locate(fa: &crate::files::FileAccess, root: &Path, rel: &Path, op: Op) -> FsResult<(PathBuf, PathBuf)> {
    let deny = if op == Op::Read { FsError::NotFound } else { FsError::Forbidden };
    let mut full = root.to_path_buf();
    for c in rel.components() {
        match c {
            Component::Normal(n) => {
                if bad_segment(&n.to_string_lossy()) {
                    return Err(deny);
                }
                full.push(n);
            }
            Component::CurDir => {}
            _ => return Err(deny),
        }
    }
    if op == Op::Remove && full == root {
        return Err(FsError::Forbidden);
    }
    // the path itself, else its nearest existing ancestor (new files and folders)
    let (existing, real) = if std::fs::symlink_metadata(&full).is_ok() {
        // a dangling symlink could make a write land anywhere
        let c = std::fs::canonicalize(&full).map_err(|_| deny)?;
        (c.clone(), c)
    } else {
        let mut a = full.parent();
        let anc = loop {
            match a {
                Some(p) if std::fs::symlink_metadata(p).is_ok() => break p,
                Some(p) => a = p.parent(),
                None => return Err(deny),
            }
        };
        let c = std::fs::canonicalize(anc).map_err(|_| deny)?;
        let missing = full.strip_prefix(anc).map_err(|_| deny)?;
        let real = c.join(missing);
        (c, real)
    };
    let rest = real.strip_prefix(root).map_err(|_| deny)?;
    if rest.components().any(|c| bad_segment(&c.as_os_str().to_string_lossy())) {
        return Err(deny);
    }
    if !fa.allowed(&existing) {
        return Err(deny);
    }
    Ok((full, real))
}

/// [`locate`], and for writing: the real location lies below a writable folder
/// (removing: strictly below it).
fn confine(fa: &crate::files::FileAccess, root: &Path, rel: &Path, op: Op) -> FsResult<PathBuf> {
    let (full, real) = locate(fa, root, rel, op)?;
    if op == Op::Read {
        return Ok(full);
    }
    // the directory entry that changes (a symlink is deleted, replaced or moved
    // itself, and PUT puts its temporary file next to it) and what it leads to
    let entry = match (full.parent(), full.file_name()) {
        (Some(parent), Some(name)) if full != root => real_of(parent).ok_or(FsError::Forbidden)?.join(name),
        _ => real.clone(),
    };
    for p in [&entry, &real] {
        if !writable(fa, p) || (op == Op::Remove && fa.dav_writable.contains(p)) {
            return Err(FsError::Forbidden);
        }
    }
    Ok(full)
}

/// Real location of `p`: canonical path of its nearest existing ancestor (itself if
/// it exists) with the missing rest appended.
fn real_of(p: &Path) -> Option<PathBuf> {
    let mut a = Some(p);
    while let Some(x) = a {
        if std::fs::symlink_metadata(x).is_ok() {
            let c = std::fs::canonicalize(x).ok()?;
            return Some(c.join(p.strip_prefix(x).ok()?));
        }
        a = x.parent();
    }
    None
}

/// An entry of a folder that DAV does not show: a name it does not reach, or a real
/// location (symlinks resolved) outside the root, below a hidden entry or not
/// served ([`crate::files::FileAccess::allowed`]: on Windows hidden and system
/// entries, AppData). Listings leave these out; recursive removal refuses folders
/// holding them, since it could not remove them.
fn entry_hidden(fa: &crate::files::FileAccess, root: &Path, path: &Path) -> bool {
    if path.file_name().is_none_or(|n| bad_segment(&n.to_string_lossy())) {
        return true;
    }
    match std::fs::canonicalize(path) {
        Ok(real) => {
            !real.strip_prefix(root).is_ok_and(|rest| !rest.components().any(|c| bad_segment(&c.as_os_str().to_string_lossy()))) || !fa.allowed(&real)
        }
        // dangling symlink or unreadable
        Err(_) => true,
    }
}

/// What a folder below `dir` (or `dir` itself) holds: a git repository (a project
/// with released revisions), any entry DAV does not show ([`entry_hidden`]).
/// Symlinks are not followed; a tree too large to look through counts as holding both.
fn scan(fa: &crate::files::FileAccess, root: &Path, dir: &Path) -> (bool, bool) {
    let (mut repo, mut hidden_entry) = (false, false);
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            // unreadable: whatever is inside cannot be checked
            return (true, true);
        };
        for e in rd {
            let Ok(e) = e else { return (true, true) };
            seen += 1;
            if seen > 50_000 {
                return (true, true);
            }
            let name = e.file_name();
            if name == ".git" {
                repo = true;
            }
            if entry_hidden(fa, root, &e.path()) {
                hidden_entry = true;
            }
            if repo && hidden_entry {
                return (true, true);
            }
            let Ok(ft) = e.file_type() else { return (true, true) };
            if ft.is_dir() {
                stack.push(e.path());
            }
        }
    }
    (repo, hidden_entry)
}

/// What a recursive operation does to a path below the root.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Removal {
    /// DELETE, or the target of COPY/MOVE that is overwritten: removed item by item
    Delete,
    /// the source of MOVE: renamed as a whole
    MoveAway,
}

/// DELETE and the overwriting or moving parts of MOVE/COPY act recursively, item by
/// item: refused as a whole before anything is removed when the path is the root
/// or a writable folder itself, holds a repository, or (for item-wise removal)
/// holds entries DAV cannot see and so could not remove. Fails closed.
fn refuse_recursive(fa: &crate::files::FileAccess, root: &Path, rel: &[String], how: Removal) -> Option<(StatusCode, &'static str)> {
    const ROOT: &str = "Der freigegebene Ordner selbst kann über WebDAV nicht gelöscht, verschoben oder überschrieben werden";
    if rel.is_empty() {
        return Some((StatusCode::FORBIDDEN, ROOT));
    }
    let rel: PathBuf = rel.iter().collect();
    let Ok((full, real)) = locate(fa, root, &rel, Op::Remove) else {
        return Some((StatusCode::FORBIDDEN, "Dieser Pfad ist über WebDAV gesperrt"));
    };
    if fa.dav_writable.contains(&real) {
        return Some((StatusCode::FORBIDDEN, ROOT));
    }
    let m = match std::fs::symlink_metadata(&full) {
        Ok(m) => m,
        // nothing there: nothing is removed
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some((StatusCode::FORBIDDEN, "Dieser Pfad lässt sich nicht prüfen")),
    };
    if !m.is_dir() {
        return None;
    }
    let (repo, hidden_entry) = scan(fa, root, &full);
    if repo {
        return Some((
            StatusCode::FORBIDDEN,
            "Der Ordner enthält ein Git-Repository (freigegebene Revisionen) – über WebDAV nicht löschbar, verschiebbar oder überschreibbar",
        ));
    }
    if hidden_entry && how == Removal::Delete {
        return Some((
            StatusCode::CONFLICT,
            "Der Ordner enthält versteckte Dateien oder Ordner (z. B. .DS_Store, .ini) – über WebDAV nicht löschbar oder überschreibbar, bitte direkt auf dem Server aufräumen",
        ));
    }
    None
}

/// A local filesystem confined to one document root.
#[derive(Clone)]
struct GuardedFs {
    inner: LocalFs,
    root: Arc<PathBuf>,
    fa: Arc<crate::files::FileAccess>,
}

impl GuardedFs {
    fn new(fa: &crate::files::FileAccess, root: &Path) -> GuardedFs {
        // public: new files and folders get 666/777 minus the umask, like other tools
        GuardedFs { inner: *LocalFs::new(root, true, false, false), root: Arc::new(root.to_path_buf()), fa: Arc::new(fa.clone()) }
    }

    async fn check(&self, path: &DavPath, op: Op) -> FsResult<PathBuf> {
        let (fa, root) = (self.fa.clone(), self.root.clone());
        let rel = path.as_rel_ospath().to_path_buf();
        tokio::task::spawn_blocking(move || confine(&fa, &root, &rel, op)).await.map_err(|_| FsError::GeneralFailure)?
    }
}

impl DavFileSystem for GuardedFs {
    fn open<'a>(&'a self, path: &'a DavPath, options: OpenOptions) -> FsFuture<'a, Box<dyn DavFile>> {
        Box::pin(async move {
            let writing = options.write || options.append || options.create || options.create_new;
            let full = self.check(path, if writing { Op::Write } else { Op::Read }).await?;
            if options.write && options.truncate && !options.append {
                // a whole new content (PUT): temporary file, renamed when complete
                return Ok(Box::new(AtomicFile::open(full, &options).await?) as Box<dyn DavFile>);
            }
            DavFileSystem::open(&self.inner, path, options).await
        })
    }

    fn read_dir<'a>(&'a self, path: &'a DavPath, meta: ReadDirMeta) -> FsFuture<'a, FsStream<Box<dyn DavDirEntry>>> {
        Box::pin(async move {
            let dir = self.check(path, Op::Read).await?;
            let entries = DavFileSystem::read_dir(&self.inner, path, meta).await?;
            let (fa, root) = (self.fa.clone(), self.root.clone());
            let visible = entries.filter_map(move |e| {
                let (fa, root, dir) = (fa.clone(), root.clone(), dir.clone());
                async move {
                    let e = match e {
                        Ok(e) => e,
                        Err(x) => return Some(Err(x)),
                    };
                    let name = String::from_utf8_lossy(&e.name()).into_owned();
                    if bad_segment(&name) {
                        return None;
                    }
                    // also symlinks leading outside (their target's metadata would show)
                    let path = dir.join(&name);
                    if tokio::task::spawn_blocking(move || entry_hidden(&fa, &root, &path)).await.unwrap_or(true) {
                        return None;
                    }
                    Some(Ok(e))
                }
            });
            Ok(Box::pin(visible) as FsStream<Box<dyn DavDirEntry>>)
        })
    }

    fn metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        Box::pin(async move {
            self.check(path, Op::Read).await?;
            DavFileSystem::metadata(&self.inner, path).await
        })
    }

    fn symlink_metadata<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, Box<dyn DavMetaData>> {
        Box::pin(async move {
            self.check(path, Op::Read).await?;
            DavFileSystem::symlink_metadata(&self.inner, path).await
        })
    }

    fn create_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            self.check(path, Op::Write).await?;
            DavFileSystem::create_dir(&self.inner, path).await
        })
    }

    fn remove_dir<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            self.check(path, Op::Remove).await?;
            DavFileSystem::remove_dir(&self.inner, path).await
        })
    }

    fn remove_file<'a>(&'a self, path: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            self.check(path, Op::Remove).await?;
            DavFileSystem::remove_file(&self.inner, path).await
        })
    }

    fn rename<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            let src = self.check(from, Op::Remove).await?;
            self.check(to, Op::Remove).await?;
            // a project folder with its repository (released revisions) stays where it is
            let (fa, root) = (self.fa.clone(), self.root.clone());
            if tokio::task::spawn_blocking(move || src.is_dir() && scan(&fa, &root, &src).0).await.unwrap_or(true) {
                return Err(FsError::Forbidden);
            }
            DavFileSystem::rename(&self.inner, from, to).await
        })
    }

    fn copy<'a>(&'a self, from: &'a DavPath, to: &'a DavPath) -> FsFuture<'a, ()> {
        Box::pin(async move {
            self.check(from, Op::Read).await?;
            self.check(to, Op::Write).await?;
            DavFileSystem::copy(&self.inner, from, to).await
        })
    }

    fn set_accessed<'a>(&'a self, path: &'a DavPath, tm: std::time::SystemTime) -> FsFuture<'a, ()> {
        Box::pin(async move {
            self.check(path, Op::Write).await?;
            DavFileSystem::set_accessed(&self.inner, path, tm).await
        })
    }

    fn set_modified<'a>(&'a self, path: &'a DavPath, tm: std::time::SystemTime) -> FsFuture<'a, ()> {
        Box::pin(async move {
            self.check(path, Op::Write).await?;
            DavFileSystem::set_modified(&self.inner, path, tm).await
        })
    }

    fn set_created<'a>(&'a self, path: &'a DavPath, tm: std::time::SystemTime) -> FsFuture<'a, ()> {
        Box::pin(async move {
            self.check(path, Op::Write).await?;
            DavFileSystem::set_created(&self.inner, path, tm).await
        })
    }

    fn get_quota(&self) -> FsFuture<'_, (u64, Option<u64>)> {
        DavFileSystem::get_quota(&self.inner)
    }
}

#[derive(Debug, Clone)]
struct Meta(std::fs::Metadata);

impl DavMetaData for Meta {
    fn len(&self) -> u64 {
        self.0.len()
    }
    fn modified(&self) -> FsResult<std::time::SystemTime> {
        self.0.modified().map_err(FsError::from)
    }
    fn is_dir(&self) -> bool {
        self.0.is_dir()
    }
    fn is_symlink(&self) -> bool {
        false
    }
}

/// New content of a file: written to a temporary file next to it, renamed over the
/// target by `flush` once all announced bytes arrived; removed when dropped before.
#[derive(Debug)]
struct AtomicFile {
    file: Option<tokio::fs::File>,
    tmp: PathBuf,
    target: PathBuf,
    /// Content-Length of the PUT, if sent
    expect: Option<u64>,
    written: u64,
    done: bool,
}

impl AtomicFile {
    async fn open(target: PathBuf, o: &OpenOptions) -> FsResult<AtomicFile> {
        let existing = tokio::fs::metadata(&target).await.ok();
        match &existing {
            Some(m) if m.is_dir() => return Err(FsError::Forbidden),
            Some(_) if o.create_new => return Err(FsError::Exists),
            None if !o.create && !o.create_new => return Err(FsError::NotFound),
            _ => {}
        }
        if o.size.is_some_and(|s| s > PUT_MAX) {
            return Err(FsError::TooLarge);
        }
        let (Some(dir), Some(name)) = (target.parent(), target.file_name()) else { return Err(FsError::Forbidden) };
        if !tokio::fs::metadata(dir).await.is_ok_and(|m| m.is_dir()) {
            return Err(FsError::NotFound);
        }
        // hidden by name (dot, `.elager-tmp`): never listed nor reachable over DAV
        let tmp = dir.join(format!(".~{}.{}.elager-tmp", name.to_string_lossy(), uuid::Uuid::new_v4().simple()));
        let mut oo = tokio::fs::OpenOptions::new();
        oo.write(true).create_new(true);
        #[cfg(unix)]
        oo.mode(0o666);
        let file = oo.open(&tmp).await?;
        if let Some(m) = existing {
            // the replaced file keeps its permissions
            let _ = tokio::fs::set_permissions(&tmp, m.permissions()).await;
        }
        Ok(AtomicFile { file: Some(file), tmp, target, expect: o.size, written: 0, done: false })
    }

    async fn write(&mut self, b: &[u8]) -> FsResult<()> {
        use tokio::io::AsyncWriteExt;
        self.written += b.len() as u64;
        if self.written > PUT_MAX {
            return Err(FsError::TooLarge);
        }
        self.file.as_mut().ok_or(FsError::GeneralFailure)?.write_all(b).await.map_err(FsError::from)
    }
}

impl DavFile for AtomicFile {
    fn metadata(&mut self) -> FsFuture<'_, Box<dyn DavMetaData>> {
        Box::pin(async move { Ok(Box::new(Meta(tokio::fs::metadata(&self.tmp).await?)) as Box<dyn DavMetaData>) })
    }

    fn write_buf(&mut self, mut buf: Box<dyn bytes::Buf + Send>) -> FsFuture<'_, ()> {
        Box::pin(async move {
            while buf.has_remaining() {
                let chunk = buf.chunk().to_vec();
                self.write(&chunk).await?;
                buf.advance(chunk.len());
            }
            Ok(())
        })
    }

    fn write_bytes(&mut self, buf: bytes::Bytes) -> FsFuture<'_, ()> {
        Box::pin(async move { self.write(&buf).await })
    }

    fn read_bytes(&mut self, _count: usize) -> FsFuture<'_, bytes::Bytes> {
        Box::pin(std::future::ready(Err(FsError::NotImplemented)))
    }

    fn seek(&mut self, pos: SeekFrom) -> FsFuture<'_, u64> {
        let r = match pos {
            SeekFrom::Start(0) if self.written == 0 => Ok(0),
            _ => Err(FsError::NotImplemented),
        };
        Box::pin(std::future::ready(r))
    }

    fn flush(&mut self) -> FsFuture<'_, ()> {
        Box::pin(async move {
            use tokio::io::AsyncWriteExt;
            if self.done {
                return Ok(());
            }
            let Some(mut f) = self.file.take() else { return Err(FsError::GeneralFailure) };
            f.flush().await?;
            f.sync_all().await?;
            drop(f);
            // fewer bytes than announced: the upload broke off, the old file stays
            if self.expect.is_some_and(|e| e != self.written) {
                return Err(FsError::GeneralFailure);
            }
            tokio::fs::rename(&self.tmp, &self.target).await?;
            self.done = true;
            Ok(())
        })
    }
}

impl Drop for AtomicFile {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

// ---------------------------------------------------------------- auth

/// Who sends a DAV request and whether they may write.
#[derive(Debug, Clone)]
pub(crate) struct DavUser {
    pub(crate) name: String,
    pub(crate) write: bool,
    pub(crate) via: &'static str,
    /// ElagER user id (Basic, session)
    pub(crate) id: Option<i64>,
    /// may release any folder lock: the right `benutzer`, the token, this computer
    pub(crate) admin: bool,
}

impl DavUser {
    /// The ElagER user writing, for folder locks: None for the token and this
    /// computer (no user), which never hold a lock.
    pub(crate) fn writer(&self) -> Option<&str> {
        matches!(self.via, "basic" | "session" | "cli").then_some(self.name.as_str())
    }
}

pub(crate) fn text(status: StatusCode, msg: &str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], format!("{msg}\n")).into_response()
}

/// 401 that makes DAV clients ask for name and password.
pub(crate) fn challenge(msg: &str) -> Response {
    let mut r = text(StatusCode::UNAUTHORIZED, msg);
    r.headers_mut().insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Basic realm=\"ElageR\", charset=\"UTF-8\""));
    r
}

/// Name and password of `Authorization: Basic …`.
fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    use base64::Engine;
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, b64) = v.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let raw = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    let s = String::from_utf8(raw).ok()?;
    let (n, p) = s.split_once(':')?;
    Some((n.to_string(), p.to_string()))
}

/// A password may travel in Basic auth only encrypted or on this machine: the server
/// speaks TLS itself, or a reverse proxy on this machine forwards it and reports
/// `X-Forwarded-Proto: https`, or the client is this machine (without a proxy).
pub(crate) fn basic_transport_ok(auth: &crate::auth::Auth, headers: &HeaderMap, peer: Option<std::net::SocketAddr>) -> bool {
    let loopback = peer.is_some_and(|p| p.ip().is_loopback());
    if auth.tls {
        return true;
    }
    if auth.behind_proxy && loopback {
        // only a proxy that says so encrypted the way in
        let proto = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()).map(|v| v.trim().to_ascii_lowercase());
        return proto.as_deref() == Some("https");
    }
    loopback
}

pub(crate) async fn authorize(st: &Shared, headers: &HeaderMap, peer: Option<std::net::SocketAddr>) -> Result<DavUser, Response> {
    if let Some((name, pw)) = basic_credentials(headers) {
        if !basic_transport_ok(&st.auth, headers, peer) {
            return Err(text(
                StatusCode::FORBIDDEN,
                "Anmeldung mit Benutzername und Passwort nur über HTTPS: ElagER mit --tls-cert/--tls-key oder hinter einem HTTPS-Proxy ([Server] Proxy) betreiben – über unverschlüsseltes HTTP wird das Passwort nicht angenommen",
            ));
        }
        if st.auth.login_enabled(&st.db).await {
            let ip = crate::auth::client_ip(&st.auth, headers, peer);
            return match st.auth.login_basic(&st.db, &name, &pw, &ip).await {
                Ok(u) => Ok(DavUser { write: u.may(Right::Projekte), admin: u.may(Right::Benutzer), id: Some(u.id), name: u.name, via: "basic" }),
                Err(LoginError::Failed) | Err(LoginError::NotSetUp) => Err(challenge("Benutzername oder Passwort falsch")),
                Err(LoginError::TooMany) => Err(text(StatusCode::TOO_MANY_REQUESTS, crate::auth::TOO_MANY)),
                Err(LoginError::Wait(s)) => {
                    let mut r = text(StatusCode::TOO_MANY_REQUESTS, &format!("Zu viele Fehlversuche – nächster Versuch in {s} s"));
                    if let Ok(v) = HeaderValue::from_str(&s.to_string()) {
                        r.headers_mut().insert(header::RETRY_AFTER, v);
                    }
                    Err(r)
                }
                Err(LoginError::Db(e)) => {
                    tracing::error!("WebDAV-Anmeldung: {e}");
                    Err(text(StatusCode::INTERNAL_SERVER_ERROR, "Anmeldung derzeit nicht möglich (Datenbank)"))
                }
            };
        }
        // no users: name and password mean nothing, the mode of the server decides
    }
    match crate::api::resolve_access(st, headers, true).await {
        Some(Access::Token) => Ok(DavUser { name: st.default_user.clone(), write: true, via: "token", id: None, admin: true }),
        Some(Access::Local) => Ok(DavUser { name: st.default_user.clone(), write: true, via: "local", id: None, admin: true }),
        // a workstation session (bearer secret of `elager-cli login`) needs no Origin: no browser sends it by itself
        Some(Access::Session(u)) => {
            let via = if u.client.is_some() { "cli" } else { "session" };
            Ok(DavUser { write: u.may(Right::Projekte), admin: u.may(Right::Benutzer), id: Some(u.id), name: u.name, via })
        }
        // network server without users and token: reading as before, never anonymous writes
        Some(Access::Open) => Ok(DavUser { name: "anonym".into(), write: false, via: "open", id: None, admin: false }),
        None => Err(challenge("Anmeldung erforderlich (ElagER-Benutzer)")),
    }
}

fn is_write(m: &Method) -> bool {
    !matches!(m.as_str(), "GET" | "HEAD" | "OPTIONS" | "PROPFIND")
}

// ---------------------------------------------------------------- requests

/// Decoded segments of a path below `/dav`; None when not under `/dav` or not UTF-8.
fn segments(path: &str) -> Option<Vec<String>> {
    let rest = path.strip_prefix("/dav")?;
    if !(rest.is_empty() || rest.starts_with('/')) {
        return None;
    }
    rest.split('/').filter(|s| !s.is_empty()).map(|s| percent_decode_str(s).decode_utf8().ok().map(|c| c.into_owned())).collect()
}

/// Decoded segments of a `Destination` header, read the way dav-server reads it
/// (an absolute path as it is, else the path of the URL after the `url` crate's
/// normalisation, then dav-server's own `..` resolution). None when the raw or the
/// normalised form has a segment DAV does not reach, or the two differ.
fn destination_segments(v: &str) -> Option<Vec<String>> {
    let v = v.trim();
    // dot segments the URL parser would resolve away (also `\` and `%2e`) count as given
    if v.split(['/', '\\']).any(|seg| percent_decode_str(seg).decode_utf8_lossy().starts_with('.')) {
        return None;
    }
    let p = if v.starts_with('/') { v.to_string() } else { v.parse::<url::Url>().ok()?.path().to_string() };
    let raw = segments(&p)?;
    let norm = DavPath::new(&p).ok()?;
    let norm = String::from_utf8(norm.with_prefix().as_bytes().to_vec()).ok()?;
    let norm: Vec<String> = norm.strip_prefix("/dav")?.split('/').filter(|s| !s.is_empty()).map(str::to_string).collect();
    (raw == norm && !raw.iter().any(|s| bad_segment(s))).then_some(raw)
}

/// Every request below `/dav`.
pub async fn handle(State(st): State<Shared>, req: Request) -> Response {
    let mut resp = serve(st, req).await;
    // files come from ElagER's own origin: never run them as a page there
    let h = resp.headers_mut();
    h.insert("x-content-type-options", HeaderValue::from_static("nosniff"));
    h.insert("content-security-policy", HeaderValue::from_static("sandbox; default-src 'none'"));
    resp
}

async fn serve(st: Shared, req: Request) -> Response {
    let roots = roots(&st.files);
    if roots.is_empty() {
        return text(StatusCode::NOT_FOUND, "WebDAV ist nicht eingerichtet: der Server braucht mindestens einen freigegebenen Ordner (--doc-root)");
    }
    let method = req.method().clone();
    let write = is_write(&method);
    // DNS rebinding and foreign pages: on a loopback server only a loopback Host,
    // a browser Origin must be this server – for every write without exception
    if !crate::api::origin_allowed(req.headers(), st.loopback_only) {
        return text(StatusCode::FORBIDDEN, "Zugriff von fremder Herkunft (Host/Origin) abgelehnt");
    }
    if write && req.headers().contains_key(header::ORIGIN) && !crate::api::same_origin(req.headers()) {
        return text(StatusCode::FORBIDDEN, "Änderung von fremder Herkunft (Origin) abgelehnt");
    }
    let peer = req.extensions().get::<ConnectInfo<Peer>>().map(|c| c.0 .0);
    let user = match authorize(&st, req.headers(), peer).await {
        Ok(u) => u,
        Err(r) => return r,
    };
    if write && !user.write {
        let msg = if user.via == "open" {
            "Schreiben über WebDAV nur mit Anmeldung: auf diesem Server gibt es noch keine ElagER-Benutzer (elager user add <name> --role entwickler)".to_string()
        } else {
            format!("Keine Berechtigung: zum Schreiben im Projektordner fehlt das Recht „{}“", Right::Projekte.label())
        };
        return text(StatusCode::FORBIDDEN, &msg);
    }
    // a cookie comes along by itself: a write needs our own page as origin (checked above)
    if write && user.via == "session" && !req.headers().contains_key(header::ORIGIN) {
        return text(StatusCode::FORBIDDEN, "Änderung ohne passende Herkunft (Origin) abgelehnt");
    }
    let path = req.uri().path().to_string();
    let Some(segs) = segments(&path) else { return text(StatusCode::BAD_REQUEST, "Ungültiger Pfad") };
    // `.`, `..` and hidden entries (`.git`, `.local` …) are not there
    if segs.iter().any(|s| bad_segment(s)) {
        return if write { text(StatusCode::FORBIDDEN, "Versteckte Ordner und Dateien sind über WebDAV gesperrt") } else { text(StatusCode::NOT_FOUND, "Nicht gefunden") };
    }
    let Some(first) = segs.first() else { return top(&method, req.headers(), &roots) };
    if first == VARIANTS {
        return variant_view(&st, req, &segs, write, &user).await;
    }
    let Some((name, root)) = roots.iter().find(|(n, _)| n == first).cloned() else {
        return text(StatusCode::NOT_FOUND, "Kein freigegebener Ordner dieses Namens");
    };
    let mut dest_shown = None;
    // paths a recursive operation could remove, and paths written to
    let mut removed: Vec<(Vec<String>, Removal)> = Vec::new();
    let mut written: Vec<(Vec<String>, Op)> = Vec::new();
    if write {
        let how = match method.as_str() {
            "DELETE" => {
                removed.push((segs[1..].to_vec(), Removal::Delete));
                Op::Remove
            }
            "MOVE" => {
                removed.push((segs[1..].to_vec(), Removal::MoveAway));
                Op::Remove
            }
            // COPY only reads its source
            "COPY" => Op::Read,
            _ => Op::Write,
        };
        if how != Op::Read {
            written.push((segs[1..].to_vec(), how));
        }
    }
    if matches!(method.as_str(), "COPY" | "MOVE") {
        let Some(dest) = req.headers().get("destination").and_then(|v| v.to_str().ok()).map(str::to_string) else {
            return text(StatusCode::BAD_REQUEST, "Destination fehlt");
        };
        match destination_segments(&dest) {
            Some(ds) if ds.len() >= 2 && ds[0] == name => {
                removed.push((ds[1..].to_vec(), Removal::Delete));
                written.push((ds[1..].to_vec(), Op::Write));
            }
            _ => return text(StatusCode::FORBIDDEN, "Ziel liegt außerhalb dieses freigegebenen Ordners oder ist versteckt"),
        }
        dest_shown = Some(dest);
    }
    // KiCad lock files `~<file>.lck` created (PUT, LOCK, COPY/MOVE target) and
    // removed (DELETE, MOVE source): they take and release the folder lock
    let lck = |rel: &[String]| rel.last().is_some_and(|n| crate::domain::folderlocks::is_lock_file(n));
    let mut lck_new: Vec<Vec<String>> = Vec::new();
    let mut lck_gone: Vec<Vec<String>> = Vec::new();
    match method.as_str() {
        "PUT" | "LOCK" if lck(&segs[1..]) => lck_new.push(segs[1..].to_vec()),
        "DELETE" | "MOVE" if lck(&segs[1..]) => lck_gone.push(segs[1..].to_vec()),
        _ => {}
    }
    if matches!(method.as_str(), "COPY" | "MOVE") {
        if let Some((rel, _)) = written.last().filter(|(rel, _)| lck(rel)) {
            lck_new.push(rel.clone());
        }
    }
    // the project folders a write reaches (their locks are checked below)
    let mut lock_keys: Vec<PathBuf> = Vec::new();
    let mut removed_dirs: Vec<PathBuf> = Vec::new();
    let mut lck_new_keys: Vec<PathBuf> = Vec::new();
    let mut lck_gone_keys: Vec<PathBuf> = Vec::new();
    if !removed.is_empty() || !written.is_empty() {
        let (r, fa) = (root.clone(), st.files.clone());
        let refused = tokio::task::spawn_blocking(move || {
            // the project folder of a lock file (its directory entry, not where a symlink leads)
            let lck_key = |rel: &Vec<String>| {
                let full = r.join(rel.iter().collect::<PathBuf>());
                let entry = real_of(full.parent()?)?.join(full.file_name()?);
                // a lock file directly in a writable folder belongs to no project folder
                crate::domain::folderlocks::key(&fa, &entry).filter(|k| *k != entry)
            };
            let lck_keys = |list: &[Vec<String>]| {
                let mut out: Vec<PathBuf> = Vec::new();
                for k in list.iter().filter_map(lck_key) {
                    if !out.contains(&k) {
                        out.push(k);
                    }
                }
                out
            };
            let lck_new_keys = lck_keys(&lck_new);
            let lck_gone_keys = lck_keys(&lck_gone);
            let mut keys: Vec<PathBuf> = Vec::new();
            for (rel, op) in &written {
                let p: PathBuf = rel.iter().collect();
                if confine(&fa, &r, &p, *op).is_ok() {
                    // the entry that changes and where it leads (a symlink into a locked folder)
                    if let Ok((full, real)) = locate(&fa, &r, &p, *op) {
                        let entry = match (full.parent(), full.file_name()) {
                            (Some(parent), Some(name)) => real_of(parent).map(|e| e.join(name)),
                            _ => None,
                        };
                        for k in std::iter::once(real).chain(entry).flat_map(|x| crate::domain::folderlocks::keys(&fa, &x)) {
                            if !keys.contains(&k) {
                                keys.push(k);
                            }
                        }
                    }
                } else {
                    let real = locate(&fa, &r, &p, *op).ok().map(|(_, real)| real);
                    let readonly = real.as_ref().is_some_and(|real| !writable(&fa, real));
                    let itself = *op == Op::Remove && real.as_ref().is_some_and(|real| fa.dav_writable.contains(real));
                    return Err((
                        StatusCode::FORBIDDEN,
                        if itself {
                            "Ein beschreibbarer Ordner (DavSchreibbar) selbst kann über WebDAV nicht gelöscht oder verschoben werden"
                        } else if fa.dav_writable.is_empty() {
                            "Über WebDAV ist auf diesem Server nichts beschreibbar: die Projektordner unter [Dateien] DavSchreibbar (--dav-writable) eintragen"
                        } else if readonly {
                            "Dieser Ordner ist über WebDAV nur lesbar (beschreibbar sind nur die Ordner unter [Dateien] DavSchreibbar)"
                        } else {
                            "Dieser Pfad ist über WebDAV gesperrt"
                        },
                    ));
                }
            }
            if let Some(x) = removed.iter().find_map(|(rel, how)| refuse_recursive(&fa, &r, rel, *how)) {
                return Err(x);
            }
            // what a recursive removal takes away as a whole: also locked folders deeper inside
            let gone: Vec<PathBuf> = removed
                .iter()
                .filter_map(|(rel, _)| locate(&fa, &r, &rel.iter().collect::<PathBuf>(), Op::Remove).ok().map(|(_, real)| real))
                .collect();
            Ok((keys, gone, lck_new_keys, lck_gone_keys))
        })
        .await
        .unwrap_or(Err((StatusCode::FORBIDDEN, "Prüfung fehlgeschlagen")));
        match refused {
            Ok((k, g, n, o)) => {
                lock_keys = k;
                removed_dirs = g;
                lck_new_keys = n;
                lck_gone_keys = o;
            }
            Err((status, msg)) => {
                tracing::warn!("WebDAV {method} {path} von {} ({}) abgelehnt: {msg}", user.name, user.via);
                return text(status, msg);
            }
        }
    }
    // a project folder locked by someone else: nothing is written into it (UNLOCK changes nothing)
    if (!lock_keys.is_empty() || !removed_dirs.is_empty()) && method.as_str() != "UNLOCK" {
        use crate::domain::folderlocks as fl;
        let checked = match fl::check_write(&st.db, &st.files, &lock_keys, user.writer()).await {
            Ok(()) => fl::check_remove(&st.db, &st.files, &removed_dirs, user.writer()).await,
            e => e,
        };
        if let Err(e) = checked {
            return match e.downcast_ref::<crate::domain::DomainError>() {
                Some(crate::domain::DomainError::Locked(msg)) => {
                    tracing::warn!("WebDAV {method} {path} von {} ({}) abgelehnt: {msg}", user.name, user.via);
                    text(StatusCode::LOCKED, msg)
                }
                _ => {
                    tracing::error!("WebDAV {method} {path}: Ordnersperre nicht prüfbar: {e:#}");
                    text(StatusCode::SERVICE_UNAVAILABLE, "Die Sperre des Projektordners lässt sich gerade nicht prüfen (Datenbank) – bitte später erneut versuchen")
                }
            };
        }
    }
    // a KiCad lock file locks its project folder for the user, before it is
    // written: of two users opening the same project only one gets it. Taking,
    // writing and the check after a removal run one at a time per folder.
    let _lck_guard = if lck_new_keys.is_empty() && lck_gone_keys.is_empty() || user.writer().is_none() {
        Vec::new()
    } else {
        let mut all = lck_new_keys.clone();
        all.extend(lck_gone_keys.iter().cloned());
        crate::domain::folderlocks::guard(&all).await
    };
    let mut taken: Vec<PathBuf> = Vec::new();
    if let Some(holder) = user.writer().filter(|_| !lck_new_keys.is_empty()) {
        use crate::domain::folderlocks as fl;
        if fl::usable(&st.db).await {
            for k in &lck_new_keys {
                match fl::acquire(&st.db, &st.files, k, holder, user.id).await {
                    Ok((_, new)) => {
                        if new {
                            tracing::info!("WebDAV {method} {path}: KiCad-Sperrdatei sperrt den Projektordner für {holder}");
                            taken.push(k.clone());
                        }
                    }
                    Err(e) => {
                        release_taken(&st, &taken, holder).await;
                        return match e.downcast_ref::<crate::domain::DomainError>() {
                            Some(crate::domain::DomainError::Locked(msg)) => {
                                tracing::warn!("WebDAV {method} {path} von {} ({}) abgelehnt: {msg}", user.name, user.via);
                                text(StatusCode::LOCKED, msg)
                            }
                            _ => {
                                tracing::error!("WebDAV {method} {path}: Ordnersperre nicht setzbar: {e:#}");
                                text(StatusCode::SERVICE_UNAVAILABLE, "Der Projektordner lässt sich gerade nicht sperren (Datenbank) – bitte später erneut versuchen")
                            }
                        };
                    }
                }
            }
        }
    }
    if method == Method::PUT {
        let len = req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<u64>().ok());
        if len.is_some_and(|l| l > PUT_MAX) {
            if let Some(holder) = user.writer() {
                release_taken(&st, &taken, holder).await;
            }
            return text(StatusCode::PAYLOAD_TOO_LARGE, &format!("Datei zu groß (höchstens {} MB)", PUT_MAX / 1_048_576));
        }
    }
    let (parts, body) = req.into_parts();
    let body = http_body_util::BodyExt::map_err(http_body_util::Limited::new(body, PUT_MAX as usize), std::io::Error::other);
    let req = Request::from_parts(parts, body);
    let handler = DavHandler::builder()
        .filesystem(Box::new(GuardedFs::new(&st.files, &root)))
        .locksystem(FakeLs::new())
        .strip_prefix(format!("/dav/{name}"))
        .build_handler();
    let resp = handler.handle_with(DavConfig::new().principal(user.name.clone()), req).await;
    let status = resp.status();
    if let Some(holder) = user.writer() {
        if !status.is_success() {
            // the lock file was not created: no lock from it
            release_taken(&st, &taken, holder).await;
        } else if !lck_gone_keys.is_empty() {
            release_without_lock_files(&st, &lck_gone_keys, holder).await;
        }
    }
    if write {
        // files are not in the database journal: the log says who changed what
        let dest = dest_shown.map(|d| format!(" → {d}")).unwrap_or_default();
        if status.is_success() {
            tracing::info!("WebDAV {method} {path}{dest} von {} ({}): {}", user.name, user.via, status.as_u16());
        } else {
            tracing::warn!("WebDAV {method} {path}{dest} von {} ({}) abgelehnt: {}", user.name, user.via, status.as_u16());
        }
    }
    resp.map(axum::body::Body::new)
}

/// `/dav/@varianten/<id>/<Name>/…`: the head of a variant's branch, read-only.
async fn variant_view(st: &Shared, req: Request, segs: &[String], write: bool, user: &DavUser) -> Response {
    let method = req.method().clone();
    if write {
        tracing::warn!("WebDAV {method} {} von {} ({}) abgelehnt: Variante nur lesbar", req.uri().path(), user.name, user.via);
        return text(StatusCode::FORBIDDEN, "Varianten sind über WebDAV nur lesbar – geändert werden sie mit elager-cli (Git-Zweig der Variante)");
    }
    let (Some(id), Some(name)) = (segs.get(1).and_then(|s| s.parse::<i64>().ok()).filter(|i| *i > 0), segs.get(2)) else {
        return text(StatusCode::NOT_FOUND, "Variantenansicht: /dav/@varianten/<Projekt-ID>/<Variante>/");
    };
    let dir = match crate::api::project_folder(st, id).await {
        Ok(Some(d)) => d,
        Ok(None) => return text(StatusCode::NOT_FOUND, "Für dieses Projekt ist kein Projektordner eingetragen"),
        Err(e) => return text(StatusCode::NOT_FOUND, &e.message()),
    };
    let Some(cache) = st.files.snapshots.clone() else { return text(StatusCode::NOT_FOUND, "Dateizugriff ist nicht eingerichtet") };
    let snap = match crate::domain::lineview::snapshot_cached(&st.db, id, &dir, &cache, name).await {
        Ok(s) => s,
        Err(e) => {
            let msg = crate::db::user_error(e).to_string();
            return text(StatusCode::NOT_FOUND, &msg);
        }
    };
    // dav-server compares the decoded path (`%40` is `@`) with the prefix
    let prefix = format!("/dav/{VARIANTS}/{}/{name}", segs[1]);
    let handler = DavHandler::builder()
        .filesystem(Box::new(GuardedFs::new(&st.files, std::path::Path::new(&snap.path))))
        .locksystem(FakeLs::new())
        .strip_prefix(prefix)
        .build_handler();
    let (parts, body) = req.into_parts();
    let body = http_body_util::BodyExt::map_err(http_body_util::Limited::new(body, 64 * 1024), std::io::Error::other);
    let req = Request::from_parts(parts, body);
    handler.handle_with(DavConfig::new().principal(user.name.clone()), req).await.map(axum::body::Body::new)
}

// ---------------------------------------------------------------- folder locks

/// Gives back the locks a KiCad lock file took in this request when it was not
/// created after all.
async fn release_taken(st: &Shared, taken: &[PathBuf], holder: &str) {
    use crate::domain::folderlocks as fl;
    for k in taken {
        if let Err(e) = fl::release(&st.db, &st.files, k, &fl::Releaser::User(holder.to_string()), false).await {
            tracing::error!("Ordnersperre {} nicht zurückgenommen: {e:#}", k.display());
        }
    }
}

/// After `holder` removed a KiCad lock file: releases their lock on each folder
/// in `keys` that has no KiCad lock file left (KiCad closed the project); never
/// a lock bound to a workstation (taken by a client, released by it).
async fn release_without_lock_files(st: &Shared, keys: &[PathBuf], holder: &str) {
    use crate::domain::folderlocks as fl;
    for k in keys {
        match fl::find(&st.db, &st.files, std::slice::from_ref(k)).await {
            // a lock a client took for a workstation (elager-cli) is not KiCad's over
            // WebDAV: deleting a lock file does not end it
            Ok(Some(l)) if l.held_by(holder) && l.workstation.is_none() => {}
            Ok(_) => continue,
            Err(e) => {
                tracing::error!("Ordnersperre {} nicht lesbar: {e:#}", k.display());
                continue;
            }
        }
        let dir = k.clone();
        let fa = st.files.clone();
        // an incomplete scan counts as lock files left: the lock stays
        let left = tokio::task::spawn_blocking(move || fl::lock_files(&fa, &dir).is_none_or(|v| !v.is_empty())).await.unwrap_or(true);
        if left {
            continue;
        }
        match fl::release(&st.db, &st.files, k, &fl::Releaser::User(holder.to_string()), false).await {
            Ok(Some(_)) => tracing::info!("Projektordner {} freigegeben: letzte KiCad-Sperrdatei von {holder} gelöscht", k.display()),
            Ok(None) => {}
            Err(e) => tracing::error!("Ordnersperre {} nicht freigegeben: {e:#}", k.display()),
        }
    }
}

fn json_answer(status: StatusCode, body: serde_json::Value) -> Response {
    (status, axum::Json(body)).into_response()
}

fn json_error(status: StatusCode, msg: &str) -> Response {
    json_answer(status, serde_json::json!({ "error": msg }))
}

/// A refusal of [`authorize`] (plain text) as JSON, keeping status and the
/// headers a client acts on (`WWW-Authenticate`, `Retry-After`).
async fn as_json(r: Response) -> Response {
    let (parts, body) = r.into_parts();
    let msg = axum::body::to_bytes(body, 64 * 1024).await.map(|b| String::from_utf8_lossy(&b).trim().to_string()).unwrap_or_default();
    let mut out = json_error(parts.status, &msg);
    for h in [header::WWW_AUTHENTICATE, header::RETRY_AFTER] {
        if let Some(v) = parts.headers.get(&h) {
            out.headers_mut().insert(h, v.clone());
        }
    }
    out
}

/// The project folder (canonical, a [`crate::domain::folderlocks::key`]) that a
/// decoded `/dav/…` path lies in; it must exist and be reachable over DAV. A full
/// URL is taken by its (percent-decoded) path.
fn lock_folder(fa: &crate::files::FileAccess, raw: &str) -> Result<PathBuf, (StatusCode, &'static str)> {
    const NOT_FOUND: (StatusCode, &str) = (StatusCode::NOT_FOUND, "Ordner über WebDAV nicht gefunden");
    const BAD_URL: (StatusCode, &str) = (StatusCode::BAD_REQUEST, "Ungültige Adresse im Parameter path");
    let raw = raw.trim();
    let path = if raw.starts_with("http://") || raw.starts_with("https://") {
        let u = raw.parse::<url::Url>().map_err(|_| BAD_URL)?;
        percent_decode_str(u.path()).decode_utf8().map_err(|_| BAD_URL)?.into_owned()
    } else {
        raw.to_string()
    };
    let Some(rest) = path.strip_prefix("/dav").filter(|r| r.is_empty() || r.starts_with('/')) else {
        return Err((StatusCode::BAD_REQUEST, "Der Parameter path muss ein Pfad unter /dav/ sein (z. B. /dav/projects/Verstärker/)"));
    };
    let segs: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).collect();
    if segs.iter().any(|s| bad_segment(s)) {
        return Err(NOT_FOUND);
    }
    let Some((first, rel)) = segs.split_first() else {
        return Err((StatusCode::CONFLICT, "Die oberste Ebene von /dav/ lässt sich nicht sperren – einen Projektordner wählen"));
    };
    let Some((_, root)) = roots(fa).into_iter().find(|(n, _)| n == first) else { return Err(NOT_FOUND) };
    let rel: PathBuf = rel.iter().collect();
    let (full, real) = locate(fa, &root, &rel, Op::Read).map_err(|_| NOT_FOUND)?;
    if std::fs::symlink_metadata(&full).is_err() {
        return Err(NOT_FOUND);
    }
    match crate::domain::folderlocks::key(fa, &real) {
        Some(k) => Ok(k),
        None if writable(fa, &real) => Err((StatusCode::CONFLICT, "Der beschreibbare Ordner (DavSchreibbar) selbst lässt sich nicht sperren – einen Projektordner darin wählen")),
        None => Err((StatusCode::CONFLICT, "Sperren lassen sich nur Projektordner unter [Dateien] DavSchreibbar (--dav-writable)")),
    }
}

/// `/api/folder-lock?path=/dav/<root>/<folder>/…` or `?project=<id>`: the lock
/// of a project folder (the one the path lies in, or the project's folder). GET
/// shows it, POST takes it for the user (idempotent; 423 with the holder when
/// someone else has it), PUT refreshes it, DELETE releases it (the holder, an
/// administrator, the token or this computer).
///
/// A client (`elager-cli`) names its workstation (`workstation=` or the header
/// `X-ElageR-Workstation`) and optionally itself (`client_id=`): the lock then
/// belongs to that workstation; taking it from another workstation of the same
/// user fails with 423, a release from another workstation with 409 unless
/// `force=1` ([`crate::domain::folderlocks::acquire_claim`]).
///
/// With `project=` a client may name a line: `variant=<Name>` (a variant of the
/// project, [`crate::domain::variants`]; `main` or none: the main line). A
/// variant's lock is its own; `git_url` then names the variant's address.
///
/// Authenticates like `/dav` itself ([`authorize`]): HTTP Basic with an ElagER
/// user (only over HTTPS or on this machine, with the login lockout), else the
/// session cookie, the token, or this computer. Only users take locks: the token
/// and this computer have no user to hold one. Answers JSON (`error` on failure).
pub async fn folder_lock(State(st): State<Shared>, req: Request) -> Response {
    use crate::domain::folderlocks as fl;
    use crate::domain::DomainError;
    let method = req.method().clone();
    let write = !matches!(method, Method::GET | Method::HEAD);
    if !matches!(method, Method::GET | Method::HEAD | Method::POST | Method::PUT | Method::DELETE) {
        let mut r = json_error(StatusCode::METHOD_NOT_ALLOWED, "Erlaubt sind GET, POST, PUT und DELETE");
        r.headers_mut().insert(header::ALLOW, HeaderValue::from_static("GET, HEAD, POST, PUT, DELETE"));
        return r;
    }
    if !crate::api::origin_allowed(req.headers(), st.loopback_only) {
        return json_error(StatusCode::FORBIDDEN, "Zugriff von fremder Herkunft (Host/Origin) abgelehnt");
    }
    if write && req.headers().contains_key(header::ORIGIN) && !crate::api::same_origin(req.headers()) {
        return json_error(StatusCode::FORBIDDEN, "Änderung von fremder Herkunft (Origin) abgelehnt");
    }
    let peer = req.extensions().get::<ConnectInfo<Peer>>().map(|c| c.0 .0);
    let user = match authorize(&st, req.headers(), peer).await {
        Ok(u) => u,
        Err(r) => return as_json(r).await,
    };
    // a cookie comes along by itself: a change needs our own page as origin
    if write && user.via == "session" && !req.headers().contains_key(header::ORIGIN) {
        return json_error(StatusCode::FORBIDDEN, "Änderung ohne passende Herkunft (Origin) abgelehnt");
    }
    let params: Vec<(String, String)> =
        req.uri().query().map(|q| url::form_urlencoded::parse(q.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect()).unwrap_or_default();
    let param = |name: &str| params.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let workstation = param("workstation")
        .or_else(|| req.headers().get(crate::projectgit::WORKSTATION_HEADER).and_then(|v| v.to_str().ok()).map(str::to_string))
        .map(|w| w.trim().to_string())
        .filter(|w| !w.is_empty());
    let client_id = param("client_id");
    let force = param("force").is_some_and(|v| matches!(v.as_str(), "1" | "true" | "ja"));
    let project = match param("project") {
        None => None,
        Some(v) => match v.trim().parse::<i64>() {
            Ok(id) if id > 0 => Some(id),
            _ => return json_error(StatusCode::BAD_REQUEST, "Parameter project: Projekt-ID (Zahl) erwartet"),
        },
    };
    let variant = param("variant").map(|v| v.trim().to_string()).filter(|v| !crate::domain::variants::is_main(Some(v)));
    if variant.is_some() && project.is_none() {
        return json_error(StatusCode::BAD_REQUEST, "Parameter variant nur zusammen mit project=<Projekt-ID>");
    }
    let folder = match (project, param("path")) {
        (Some(id), None) => match fl::project_key(&st.db, &st.files, id).await {
            Ok(f) => f,
            Err(e) => {
                return match e.downcast_ref::<DomainError>() {
                    Some(DomainError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
                    Some(DomainError::Conflict(m)) => json_error(StatusCode::CONFLICT, m),
                    _ => {
                        tracing::error!("Ordnersperre von Projekt #{id}: {e:#}");
                        json_error(StatusCode::INTERNAL_SERVER_ERROR, "Ordnersperre: Datenbankfehler")
                    }
                }
            }
        },
        (None, Some(raw)) => {
            let fa = st.files.clone();
            match tokio::task::spawn_blocking(move || lock_folder(&fa, &raw)).await {
                Ok(Ok(f)) => f,
                Ok(Err((status, msg))) => return json_error(status, msg),
                Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Prüfung fehlgeschlagen"),
            }
        }
        (Some(_), Some(_)) => return json_error(StatusCode::BAD_REQUEST, "Entweder path oder project angeben, nicht beides"),
        (None, None) => return json_error(StatusCode::BAD_REQUEST, "Parameter path fehlt (Pfad des Projektordners unter /dav/, oder project=<Projekt-ID>)"),
    };
    // the variant by its stored name (404 for an unknown one). Reading and
    // releasing also work for a variant that no longer exists: a lock taken
    // while it was deleted must stay releasable (the lock is keyed by the name
    // without regard to case).
    let variant = match (project, variant) {
        (Some(id), Some(v)) => match crate::domain::variants::find(&st.db, id, Some(&v)).await {
            Ok(l) => Some(l.name),
            Err(e) => match e.downcast_ref::<DomainError>() {
                Some(DomainError::NotFound(_)) if !matches!(method, Method::POST | Method::PUT) && crate::domain::variants::check_name(&v).is_ok() => Some(v),
                Some(DomainError::NotFound(m)) => return json_error(StatusCode::NOT_FOUND, m),
                Some(DomainError::Conflict(m)) => return json_error(StatusCode::CONFLICT, m),
                _ => {
                    tracing::error!("Variante {v} von Projekt #{id}: {e:#}");
                    return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Ordnersperre: Datenbankfehler");
                }
            },
        },
        _ => None,
    };
    let db_error = |e: anyhow::Error| match e.downcast_ref::<DomainError>() {
        Some(DomainError::Forbidden(m)) => json_error(StatusCode::FORBIDDEN, m),
        Some(DomainError::Conflict(m)) => json_error(StatusCode::CONFLICT, m),
        Some(DomainError::Invalid(m)) => json_error(StatusCode::BAD_REQUEST, m),
        Some(DomainError::NotFound(m)) => json_error(StatusCode::NOT_FOUND, m),
        _ => {
            tracing::error!("Ordnersperre {}: {e:#}", folder.display());
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "Ordnersperre: Datenbankfehler")
        }
    };
    // 423 with the lock that is in the way
    let locked = |e: anyhow::Error| {
        let st = st.clone();
        let folder = folder.clone();
        let variant = variant.clone();
        async move {
            match e.downcast_ref::<DomainError>() {
                Some(DomainError::Locked(m)) => {
                    let lock = fl::find_line(&st.db, &st.files, &folder, variant.as_deref()).await.ok().flatten();
                    json_answer(StatusCode::LOCKED, serde_json::json!({ "error": m, "lock": lock }))
                }
                _ => db_error(e),
            }
        }
    };
    let git_url = project.filter(|_| crate::projectgit::active(&st.files)).map(|id| crate::projectgit::line_url_path(id, variant.as_deref()));
    match method {
        Method::POST | Method::PUT => {
            let Some(holder) = user.writer() else {
                return json_error(
                    StatusCode::FORBIDDEN,
                    "Sperren kann nur ein angemeldeter ElagER-Benutzer (Benutzername und Passwort) – Token und dieser Rechner haben keinen Benutzer",
                );
            };
            if !user.write {
                return json_error(StatusCode::FORBIDDEN, &format!("Keine Berechtigung: zum Sperren fehlt das Recht „{}“", Right::Projekte.label()));
            }
            let claim = match fl::clean_claim(fl::Claim { user: holder.to_string(), user_id: user.id, workstation, client_id }) {
                Ok(c) => c,
                Err(e) => return db_error(e),
            };
            // one lock change at a time on this folder: a wiki commit of the same
            // user holds a short lock without workstation that this claim could take over
            let g = fl::guard(std::slice::from_ref(&folder)).await;
            if method == Method::PUT {
                let r = fl::refresh_line(&st.db, &st.files, &folder, variant.as_deref(), &claim).await;
                drop(g);
                return match r {
                    Ok(l) => json_answer(StatusCode::OK, serde_json::json!({ "ok": true, "lock": l, "mine": true, "git_url": git_url })),
                    Err(e) => locked(e).await,
                };
            }
            // the variant may have been deleted since it was looked up: under the
            // guard (deleting holds it too) it must still exist, else a lock
            // would be left for a line nobody can see
            if let (Some(id), Some(v)) = (project, &variant) {
                if let Err(e) = crate::domain::variants::find(&st.db, id, Some(v)).await {
                    drop(g);
                    return db_error(e);
                }
            }
            let r = fl::acquire_line(&st.db, &st.files, &folder, variant.as_deref(), &claim).await;
            // ensure_for_lock takes the guard itself
            drop(g);
            match r {
                Ok((l, new)) => {
                    // the project's repository, created with the lock when there is none yet
                    let repo_error = match (project, &variant) {
                        (Some(id), None) => crate::projectgit::ensure_for_lock(&st, id, &claim.user).await.err(),
                        _ => None,
                    };
                    json_answer(StatusCode::OK, serde_json::json!({ "ok": true, "new": new, "lock": l, "mine": true, "git_url": git_url, "repo_error": repo_error }))
                }
                Err(e) => locked(e).await,
            }
        }
        Method::DELETE => {
            let by = if user.admin {
                fl::Releaser::Admin(user.name.clone())
            } else if let Some(n) = user.writer() {
                fl::Releaser::User(n.to_string())
            } else {
                return json_error(StatusCode::FORBIDDEN, "Sperren aufheben nur mit Anmeldung");
            };
            match fl::release_from_line(&st.db, &st.files, &folder, variant.as_deref(), &by, workstation.as_deref(), client_id.as_deref(), force).await {
                Ok(l) => json_answer(StatusCode::OK, serde_json::json!({ "ok": true, "released": l.is_some(), "lock": l })),
                Err(e) => db_error(e),
            }
        }
        _ => match fl::find_line(&st.db, &st.files, &folder, variant.as_deref()).await {
            Ok(l) => {
                let mine = l.as_ref().is_some_and(|l| user.writer().is_some_and(|w| l.held_by(w)));
                let may_release = l.is_some() && (mine || user.admin);
                let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                json_answer(
                    StatusCode::OK,
                    serde_json::json!({
                        "path": dav_path(&st.files, &folder),
                        "name": name,
                        "locked": l.is_some(),
                        "lock": l,
                        "mine": mine,
                        "may_release": may_release,
                        "user": user.writer(),
                        "project_id": project,
                        "variant": variant,
                        "git_url": git_url,
                    }),
                )
            }
            Err(e) => db_error(e),
        },
    }
}

/// `/dav/` itself: a read-only collection of the document roots.
fn top(method: &Method, headers: &HeaderMap, roots: &[(String, PathBuf)]) -> Response {
    match method.as_str() {
        "OPTIONS" => (
            StatusCode::OK,
            [("dav", "1, 2"), ("ms-author-via", "DAV"), ("allow", "OPTIONS, GET, HEAD, PROPFIND")],
        )
            .into_response(),
        "PROPFIND" => {
            let depth0 = headers.get("depth").and_then(|v| v.to_str().ok()).is_some_and(|d| d.trim() == "0");
            let entry = |href: &str, name: &str, modified: Option<std::time::SystemTime>| {
                let lm = modified
                    .map(|t| format!("<D:getlastmodified>{}</D:getlastmodified>", chrono::DateTime::<chrono::Utc>::from(t).format("%a, %d %b %Y %H:%M:%S GMT")))
                    .unwrap_or_default();
                format!(
                    "<D:response><D:href>{}</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype><D:displayname>{}</D:displayname>{lm}</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
                    xml_escape(href),
                    xml_escape(name)
                )
            };
            let mut body = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><D:multistatus xmlns:D=\"DAV:\">");
            body.push_str(&entry("/dav/", "ElagER", None));
            if !depth0 {
                for (n, r) in roots {
                    body.push_str(&entry(&format!("/dav/{}/", enc(n)), n, std::fs::metadata(r).and_then(|m| m.modified()).ok()));
                }
            }
            body.push_str("</D:multistatus>");
            (StatusCode::MULTI_STATUS, [(header::CONTENT_TYPE, "application/xml; charset=utf-8")], body).into_response()
        }
        "GET" | "HEAD" => {
            let mut html = String::from("<!DOCTYPE html><meta charset=\"utf-8\"><title>ElagER WebDAV</title><h1>ElagER WebDAV</h1><ul>");
            for (n, _) in roots {
                html.push_str(&format!("<li><a href=\"/dav/{}/\">{}</a></li>", enc(n), xml_escape(n)));
            }
            html.push_str("</ul>");
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
        }
        _ => text(StatusCode::FORBIDDEN, "Die oberste Ebene von /dav/ ist schreibgeschützt – bitte in einem der Ordner arbeiten"),
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
#[path = "dav_tests.rs"]
mod tests;
