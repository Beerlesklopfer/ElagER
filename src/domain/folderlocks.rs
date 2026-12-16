// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Locks of project folders against concurrent editing (`elager_ordnersperre`).
//!
//! - A lock covers one project folder: the top-level folder below a folder of
//!   `[Dateien] DavSchreibbar` (`--dav-writable`) or below `[Dateien] ProjektRoot`,
//!   with everything inside it.
//! - A client (`elager-cli`, "open in KiCad" on a workstation) takes it through
//!   `/api/folder-lock?project=<id>` with its workstation name (and a client id);
//!   then only that workstation may push into the project's repository
//!   ([`crate::projectgit`]). The client refreshes it while KiCad runs and releases
//!   it after the last push; a release naming another workstation is refused
//!   unless forced. Workstation, client id and refresh time are kept in the
//!   columns `Arbeitsplatz`, `Client_ID`, `Erneuert` (extension v17); without them
//!   (older database opened read-only) locks work as before, without workstation.
//! - KiCad takes it: a user who creates a KiCad lock file `~<file>.lck` (e.g.
//!   `~Board.kicad_pro.lck`, `~Board.kicad_sch.lck`, `~Board.kicad_pcb.lck`) in a
//!   project folder over WebDAV locks the folder; a mounted share (gvfs, rclone,
//!   davfs2) does that when KiCad opens the project. When the holder removes the
//!   last of these files, the lock is released ([`crate::dav`]).
//! - It belongs to one ElageR user and stays until then, or until the holder or an
//!   administrator releases it in ElageR; there is no expiry. Such a release also
//!   removes the `~*.lck` files left in the folder (a crashed KiCad).
//! - While a folder is locked, every write into it by anyone else is refused
//!   (WebDAV with 423 Locked, the project ZIP upload), also writes with the token
//!   or from this computer, which have no user.
//! - Locking is idempotent for the holder; a folder locked by someone else
//!   answers with the holder ([`DomainError::Locked`], 423).
//!
//! - A project with variants ([`super::variants`], extension v28) has one lock
//!   per line: the folder's lock above is the main line's; a variant's lock is a
//!   row with the same `Ordner` and the variant's name in `Variante` (its
//!   `Ordner_Hash` covers the name), taken by `elager-cli` with `variant=` for a
//!   checkout of that branch. Variant locks never guard writes into the folder
//!   (WebDAV, ZIP upload: the working tree is the main line's), only pushes to
//!   the variant's branch; removing the folder waits for them like for any lock.
//!
//! Without the table (extension older than v15, not installed) nothing is
//! locked and writes pass as before; taking a lock then fails with a message.

use super::{conflict, DomainError};
use crate::db::{Db, RowExt, Value};
use crate::files::FileAccess;
use anyhow::Result;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const TABLE: &str = "elager_ordnersperre";
/// Extension version that brings the table.
pub const MIN_DDL_VERSION: i64 = 15;

/// Whether the lock table exists (extension v15).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.elager_ddl_version.is_some_and(|v| v >= MIN_DDL_VERSION) && schema.has_table(TABLE)
}

/// The lockable folders that contain the canonical path `real` (or are it): for
/// every `DavSchreibbar` folder (and the `ProjektRoot`) strictly above it, the
/// folder directly below that one on the way to `real`. The most specific comes
/// first; empty outside these folders and for one of them itself.
pub fn keys(fa: &FileAccess, real: &Path) -> Vec<PathBuf> {
    let mut ws: Vec<&PathBuf> = fa.dav_writable.iter().chain(fa.project_root.iter()).filter(|w| real.starts_with(w) && real != w.as_path()).collect();
    ws.sort_by_key(|w| std::cmp::Reverse(w.components().count()));
    let mut out: Vec<PathBuf> = Vec::new();
    for w in ws {
        if let Some(first) = real.strip_prefix(w).ok().and_then(|rest| rest.components().next()) {
            let k = w.join(first.as_os_str());
            if !out.contains(&k) {
                out.push(k);
            }
        }
    }
    out
}

/// A KiCad lock file: `~<name>.lck` (KiCad's `LOCKFILE`: prefix `~`, the file's
/// full name, extension `lck`).
pub fn is_lock_file(name: &str) -> bool {
    crate::gitpaths::is_lock_file(name)
}

/// Most entries [`lock_files`] looks at (a project folder is far smaller).
const SCAN_MAX: usize = 50_000;

/// The KiCad lock files of the project folder `folder` (a [`key`]): in it and
/// below, without hidden folders (not reachable over WebDAV), without following
/// symlinks and without nested `DavSchreibbar` folders (their project folders
/// have locks of their own). None when the scan is incomplete (a folder not
/// readable, too many entries) or `folder` is no real project folder (any more).
pub fn lock_files(fa: &FileAccess, folder: &Path) -> Option<Vec<PathBuf>> {
    if !std::fs::symlink_metadata(folder).is_ok_and(|m| m.is_dir()) || key(fa, folder).as_deref() != Some(folder) {
        return None;
    }
    let mut out = Vec::new();
    let mut todo = vec![folder.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = todo.pop() {
        for e in std::fs::read_dir(&dir).ok()? {
            let e = e.ok()?;
            seen += 1;
            if seen > SCAN_MAX {
                return None;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let t = e.file_type().ok()?;
            if t.is_dir() && !name.starts_with('.') && !fa.dav_writable.contains(&e.path()) && fa.project_root.as_ref() != Some(&e.path()) {
                todo.push(e.path());
            } else if t.is_file() && is_lock_file(&name) {
                out.push(e.path());
            }
        }
    }
    Some(out)
}

/// Serializes the steps that take or give back a lock with KiCad lock files on
/// one project folder (take → write the file → check what is left), so that a
/// lock file written meanwhile is never left without its lock. One mutex per
/// folder: a slow upload holds up only its own folder.
pub async fn guard(folders: &[PathBuf]) -> Vec<tokio::sync::OwnedMutexGuard<()>> {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};
    static MAP: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut keys: Vec<PathBuf> = folders.to_vec();
    // always in the same order: no deadlock between two requests on two folders
    keys.sort();
    keys.dedup();
    let mutexes: Vec<Arc<tokio::sync::Mutex<()>>> = {
        let mut map = MAP.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        keys.into_iter().map(|k| map.entry(k).or_default().clone()).collect()
    };
    let mut out = Vec::with_capacity(mutexes.len());
    for m in mutexes {
        out.push(m.lock_owned().await);
    }
    out
}

/// Whether locks can be taken at all (table there, database writable).
pub async fn usable(db: &Db) -> bool {
    !db.readonly && available(&*db.schema().await)
}

/// The folder a lock on `real` covers (the most specific of [`keys`]).
pub fn key(fa: &FileAccess, real: &Path) -> Option<PathBuf> {
    keys(fa, real).into_iter().next()
}

/// One lock as the API and the tools show it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FolderLock {
    pub id: i64,
    /// Canonical local folder (not sent out: the server's paths stay inside).
    #[serde(skip)]
    pub folder: PathBuf,
    /// Folder name (last path component).
    pub name: String,
    /// Path below `/dav/` (decoded, with trailing `/`); None when DAV does not reach it.
    pub path: Option<String>,
    /// Holder (ElageR user name).
    pub user: String,
    pub user_id: Option<i64>,
    /// Taken at (local time, `YYYY-MM-DD HH:MM:SS`).
    pub since: String,
    /// Project whose folder it is (found when the lock was taken).
    pub project_id: Option<i64>,
    /// Workstation the lock was taken from by a client (None: KiCad over WebDAV, the GUI).
    pub workstation: Option<String>,
    /// Client instance that took it (free text of the client, e.g. a UUID).
    pub client_id: Option<String>,
    /// Last refresh by the client (local time, `YYYY-MM-DD HH:MM:SS`).
    pub refreshed: Option<String>,
    /// Variant line the lock belongs to (None: the main line, the folder itself).
    pub variant: Option<String>,
}

impl FolderLock {
    /// User names are unique without regard to case (as the login checks them).
    pub fn held_by(&self, user: &str) -> bool {
        self.user.to_lowercase() == user.trim().to_lowercase()
    }

    /// `since` the way a German reader expects it (`11.12.2026 14:03`).
    pub fn since_shown(&self) -> String {
        chrono::NaiveDateTime::parse_from_str(&self.since, "%Y-%m-%d %H:%M:%S")
            .map(|t| t.format("%d.%m.%Y %H:%M").to_string())
            .unwrap_or_else(|_| self.since.clone())
    }

    /// Whether the lock belongs to workstation `ws` (case-insensitive), or to none.
    pub fn on_workstation(&self, ws: Option<&str>) -> bool {
        match (&self.workstation, ws.map(str::trim).filter(|w| !w.is_empty())) {
            (None, _) => true,
            (Some(own), Some(w)) => own.to_lowercase() == w.to_lowercase(),
            (Some(_), None) => false,
        }
    }

    /// The holder, with the workstation when there is one ("Anna (Arbeitsplatz PC-3)").
    pub fn holder_shown(&self) -> String {
        match &self.workstation {
            Some(w) => format!("{} (Arbeitsplatz {w})", self.user),
            None => self.user.clone(),
        }
    }

    /// Folder name with the variant: `Netzteil` or `Netzteil (Variante RPI)`.
    pub fn shown(&self) -> String {
        match &self.variant {
            Some(v) => format!("{} (Variante {v})", self.name),
            None => self.name.clone(),
        }
    }

    /// Why a write is refused, naming the holder.
    pub fn message(&self) -> String {
        format!(
            "Der Projektordner „{}“ ist gesperrt von {} seit {} – Änderungen sind erst möglich, wenn {} die Sperre freigibt (oder ein Administrator sie aufhebt)",
            self.shown(),
            self.holder_shown(),
            self.since_shown(),
            self.user
        )
    }
}

/// 423 Locked with the holder's name.
pub fn locked_error(l: &FolderLock) -> anyhow::Error {
    DomainError::Locked(l.message()).into()
}

fn hash(folder: &Path) -> String {
    hash_line(folder, None)
}

/// Key of a lock: SHA-256 of the folder, for a variant line together with its
/// (lower case) name – a folder name can never produce it (no newline in it).
fn hash_line(folder: &Path, variant: Option<&str>) -> String {
    use sha2::Digest;
    let mut text = folder_text(folder);
    if let Some(v) = variant {
        text.push_str("\n@variante:");
        text.push_str(&v.to_lowercase());
    }
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// A line name as locks keep it: None for the main line.
fn line(variant: Option<&str>) -> Option<&str> {
    variant.map(str::trim).filter(|v| !super::variants::is_main(Some(v)))
}

fn folder_text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

const COLUMNS: &str = "ID, Ordner, Benutzer, Benutzer_ID, Seit, Projekt_ID";
/// With the client columns of v17.
const COLUMNS_V17: &str = "ID, Ordner, Benutzer, Benutzer_ID, Seit, Projekt_ID, Arbeitsplatz, Client_ID, Erneuert";
/// With the variant column of v28.
const COLUMNS_V28: &str = "ID, Ordner, Benutzer, Benutzer_ID, Seit, Projekt_ID, Arbeitsplatz, Client_ID, Erneuert, Variante";

/// Whether the table has the variant column (extension v28).
fn has_variant_column(schema: &crate::db::Schema) -> bool {
    schema.has_col(TABLE, "variante")
}

/// Whether the table has the client columns (extension v17).
fn has_client_columns(schema: &crate::db::Schema) -> bool {
    ["arbeitsplatz", "client_id", "erneuert"].iter().all(|c| schema.has_col(TABLE, c))
}

async fn columns(db: &Db) -> &'static str {
    let schema = db.schema().await;
    if has_client_columns(&schema) && has_variant_column(&schema) {
        COLUMNS_V28
    } else if has_client_columns(&schema) {
        COLUMNS_V17
    } else {
        COLUMNS
    }
}

fn stamp(r: &crate::db::Row, col: &str) -> Option<String> {
    match r.get(col) {
        Some(Value::DateTime(d)) => Some(d.format("%Y-%m-%d %H:%M:%S").to_string()),
        Some(Value::Null) | Some(Value::NullOf(_)) | None => None,
        Some(v) => v.to_text().map(|s| s.chars().take(19).collect::<String>().replace('T', " ")),
    }
}

fn from_row(fa: &FileAccess, r: &crate::db::Row) -> FolderLock {
    let folder = PathBuf::from(r.text("ordner").unwrap_or_default());
    let since = stamp(r, "seit").unwrap_or_default();
    let opt = |c: &str| r.text(c).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    FolderLock {
        id: r.int("id").unwrap_or(0),
        name: folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        path: crate::dav::dav_path(fa, &folder),
        folder,
        user: r.text("benutzer").unwrap_or_default(),
        user_id: r.int("benutzer_id"),
        since,
        project_id: r.int("projekt_id"),
        workstation: opt("arbeitsplatz"),
        client_id: opt("client_id"),
        refreshed: stamp(r, "erneuert"),
        variant: opt("variante"),
    }
}

/// The first lock on one of `folders` (none without the table).
pub async fn find(db: &Db, fa: &FileAccess, folders: &[PathBuf]) -> Result<Option<FolderLock>> {
    if folders.is_empty() || !available(&*db.schema().await) {
        return Ok(None);
    }
    let marks = vec!["?"; folders.len()].join(", ");
    let params: Vec<Value> = folders.iter().map(|f| Value::Text(hash(f))).collect();
    let cols = columns(db).await;
    let rows = db.query(&format!("SELECT {cols} FROM {TABLE} WHERE Ordner_Hash IN ({marks}) ORDER BY ID"), &params).await?;
    // in the order asked (the most specific folder first)
    let locks: Vec<FolderLock> = rows.iter().map(|r| from_row(fa, r)).collect();
    Ok(folders.iter().find_map(|f| locks.iter().find(|l| &l.folder == f).cloned()).or_else(|| locks.into_iter().next()))
}

/// The lock of line `variant` (None: the main line) of `folder`.
pub async fn find_line(db: &Db, fa: &FileAccess, folder: &Path, variant: Option<&str>) -> Result<Option<FolderLock>> {
    let Some(v) = line(variant) else { return find(db, fa, &[folder.to_path_buf()]).await };
    if !available(&*db.schema().await) || !has_variant_column(&*db.schema().await) {
        return Ok(None);
    }
    let cols = columns(db).await;
    let rows = db.query(&format!("SELECT {cols} FROM {TABLE} WHERE Ordner_Hash = ?"), &[Value::Text(hash_line(folder, Some(v)))]).await?;
    Ok(rows.iter().map(|r| from_row(fa, r)).find(|l| l.folder == folder))
}

/// All locks, oldest first (empty without the table).
pub async fn list(db: &Db, fa: &FileAccess) -> Result<Vec<FolderLock>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let cols = columns(db).await;
    let rows = db.query(&format!("SELECT {cols} FROM {TABLE} ORDER BY Seit, ID"), &[]).await?;
    Ok(rows.iter().map(|r| from_row(fa, r)).collect())
}

/// Refuses a write into `folders` (the [`keys`] of every path written) by
/// `writer` (None: token or this computer, no user) while someone else holds a
/// lock on one of them.
pub async fn check_write(db: &Db, fa: &FileAccess, folders: &[PathBuf], writer: Option<&str>) -> Result<()> {
    match find(db, fa, folders).await? {
        Some(l) if !writer.is_some_and(|w| l.held_by(w)) => Err(locked_error(&l)),
        _ => Ok(()),
    }
}

/// Refuses removing or moving away `dirs` (canonical) while someone other than
/// `writer` holds a lock on a folder inside one of them (with nested
/// `DavSchreibbar` folders a project folder can lie deeper than the key of the
/// path removed).
pub async fn check_remove(db: &Db, fa: &FileAccess, dirs: &[PathBuf], writer: Option<&str>) -> Result<()> {
    if dirs.is_empty() || !available(&*db.schema().await) {
        return Ok(());
    }
    let held = list(db, fa).await?.into_iter().find(|l| dirs.iter().any(|d| l.folder.starts_with(d)) && !writer.is_some_and(|w| l.held_by(w)));
    match held {
        Some(l) => Err(locked_error(&l)),
        None => Ok(()),
    }
}

/// Refuses a server-side write into the folder of project `id` (ZIP upload,
/// repository, release tag) while someone other than `writer` holds its lock.
pub async fn check_project(db: &Db, fa: &FileAccess, id: i64, writer: Option<&str>) -> Result<()> {
    match of_project(db, fa, id).await? {
        Some(l) if !writer.is_some_and(|w| l.held_by(w)) => Err(locked_error(&l)),
        _ => Ok(()),
    }
}

/// The project whose folder (`projekt.Handbuch`) is `folder` itself; the current
/// working copy before older version rows.
pub async fn project_of(db: &Db, fa: &FileAccess, folder: &Path) -> Result<Option<i64>> {
    let rows = db
        .query(
            &format!(
                "SELECT p.ID, p.Handbuch, p.ID_ID_Version FROM projekt p LEFT JOIN projekt o ON o.ID = p.ID_ID_Version \
                 WHERE p.Handbuch IS NOT NULL AND p.Handbuch <> ''{} ORDER BY p.ID",
                super::projects::not_trashed_expr(&*db.schema().await, "COALESCE(o.ID, p.ID)", "CASE WHEN o.ID IS NULL THEN p.IDGUID ELSE o.IDGUID END")
            ),
            &[],
        )
        .await?;
    let ph = super::projects::placeholders(db).await?;
    let cand: Vec<(i64, String, bool)> = rows.iter().filter_map(|r| Some((r.int("id")?, r.text("handbuch")?, r.int("id_id_version").is_some()))).collect();
    let (fa, folder) = (fa.clone(), folder.to_path_buf());
    let found = tokio::task::spawn_blocking(move || {
        let mut hits: Vec<(bool, i64)> = cand.into_iter().filter(|(_, h, _)| fa.resolve(h, &ph).is_some_and(|p| p == folder)).map(|(id, _, old)| (old, id)).collect();
        hits.sort();
        hits.first().map(|(_, id)| *id)
    })
    .await?;
    Ok(found)
}

/// Who takes a lock: the ElageR user, and for a client its workstation and id.
#[derive(Debug, Clone, Default)]
pub struct Claim {
    pub user: String,
    pub user_id: Option<i64>,
    /// Workstation name (elager-cli); None for KiCad lock files and the GUI.
    pub workstation: Option<String>,
    /// Client instance (free text, e.g. a UUID).
    pub client_id: Option<String>,
}

impl Claim {
    pub fn user(user: &str, user_id: Option<i64>) -> Claim {
        Claim { user: user.to_string(), user_id, ..Default::default() }
    }
}

/// Longest workstation name and client id kept (column widths).
const WORKSTATION_MAX: usize = 100;
const CLIENT_ID_MAX: usize = 64;

/// Checks and trims workstation name and client id (printable, no control characters).
pub fn clean_claim(mut c: Claim) -> Result<Claim> {
    fn field(v: Option<String>, max: usize, what: &str) -> Result<Option<String>> {
        let Some(v) = v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else { return Ok(None) };
        if v.chars().count() > max || v.chars().any(char::is_control) {
            return Err(super::invalid(format!("{what}: höchstens {max} Zeichen, keine Steuerzeichen")));
        }
        Ok(Some(v))
    }
    c.workstation = field(c.workstation, WORKSTATION_MAX, "Arbeitsplatz")?;
    c.client_id = field(c.client_id, CLIENT_ID_MAX, "Client-Kennung")?;
    Ok(c)
}

/// Locks `folder` (a [`key`]) for `user`. Returns the lock and whether it is new;
/// a lock the user already holds is kept as it is.
pub async fn acquire(db: &Db, fa: &FileAccess, folder: &Path, user: &str, user_id: Option<i64>) -> Result<(FolderLock, bool)> {
    acquire_claim(db, fa, folder, &Claim::user(user, user_id)).await
}

/// Locks `folder` (a [`key`]) for a claim. Returns the lock and whether it is new.
///
/// - free: taken, with workstation and client id when given;
/// - held by the same user without workstation (KiCad over WebDAV, the GUI): a
///   claim with workstation takes it over for that workstation;
/// - held by the same user on the same workstation (or a claim without one):
///   kept, a client claim refreshes it;
/// - held by someone else, or by the same user on another workstation: 423 with the holder.
pub async fn acquire_claim(db: &Db, fa: &FileAccess, folder: &Path, claim: &Claim) -> Result<(FolderLock, bool)> {
    acquire_line(db, fa, folder, None, claim).await
}

/// [`acquire_claim`] for line `variant` of `folder` (None: the main line).
/// A variant's lock is independent of the main line's (another user may
/// edit the main line meanwhile); a lock on a folder around this one held by
/// someone else still refuses it.
pub async fn acquire_line(db: &Db, fa: &FileAccess, folder: &Path, variant: Option<&str>, claim: &Claim) -> Result<(FolderLock, bool)> {
    let variant = line(variant);
    if !available(&*db.schema().await) {
        return Err(conflict(format!(
            "Sperren von Projektordnern sind nicht verfügbar: die Tabelle {TABLE} fehlt (ElageR-Erweiterung v{MIN_DDL_VERSION} nicht installiert)"
        )));
    }
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – es lässt sich nichts sperren"));
    }
    let client_cols = has_client_columns(&*db.schema().await);
    if variant.is_some() && !has_variant_column(&*db.schema().await) {
        return Err(conflict(format!(
            "Sperren von Varianten brauchen die ElageR-Erweiterung v{} (Spalte Variante in {TABLE}) – ElageR einmal mit beschreibbarer Datenbank starten",
            super::variants::MIN_DDL_VERSION
        )));
    }
    if claim.workstation.is_some() && !client_cols {
        return Err(conflict(format!(
            "Sperren mit Arbeitsplatz brauchen die ElageR-Erweiterung v17 (Spalte Arbeitsplatz in {TABLE}) – ElageR einmal mit beschreibbarer Datenbank starten"
        )));
    }
    let user = claim.user.as_str();
    let held = |l: FolderLock| async move {
        if !l.held_by(user) {
            return Err(locked_error(&l));
        }
        match (&l.workstation, &claim.workstation) {
            // a claim without workstation (KiCad lock file, GUI): the user's lock is enough
            (_, None) => Ok((l, false)),
            (Some(_), Some(w)) if !l.on_workstation(Some(w)) => Err(locked_error(&l)),
            // the same workstation refreshes; a lock without workstation is taken over
            _ => Ok((touch(db, fa, &l, claim).await?, false)),
        }
    };
    // a lock on a folder around this one (nested DavSchreibbar/ProjektRoot) held by someone else
    let around: Vec<PathBuf> = keys(fa, folder).into_iter().filter(|k| k != folder).collect();
    if let Some(l) = find(db, fa, &around).await? {
        if !l.held_by(user) {
            return Err(locked_error(&l));
        }
    }
    if let Some(l) = find_line(db, fa, folder, variant).await? {
        return held(l).await;
    }
    let project = project_of(db, fa, folder).await.unwrap_or_else(|e| {
        tracing::warn!("Ordnersperre: Projekt zu {} nicht ermittelbar: {e:#}", folder.display());
        None
    });
    let now = crate::db::value::now();
    let name: String = user.trim().chars().take(50).collect();
    let null_int = || Value::NullOf(crate::db::ColKind::Int);
    let opt_text = |v: &Option<String>| v.clone().map(Value::Text).unwrap_or(Value::NullOf(crate::db::ColKind::Text));
    let mut params = vec![
        Value::DateTime(now),
        Value::Text(folder_text(folder)),
        Value::Text(hash_line(folder, variant)),
        Value::Text(name.clone()),
        claim.user_id.map(Value::Int).unwrap_or_else(null_int),
        Value::DateTime(now),
        project.map(Value::Int).unwrap_or_else(null_int),
    ];
    let sql = if let (true, Some(v)) = (client_cols, variant) {
        params.push(opt_text(&claim.workstation));
        params.push(opt_text(&claim.client_id));
        params.push(if claim.workstation.is_some() { Value::DateTime(now) } else { Value::NullOf(crate::db::ColKind::DateTime) });
        params.push(Value::Text(v.to_string()));
        format!("INSERT INTO {TABLE} (AendDatum, Ordner, Ordner_Hash, Benutzer, Benutzer_ID, Seit, Projekt_ID, Arbeitsplatz, Client_ID, Erneuert, Variante) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
    } else if client_cols {
        params.push(opt_text(&claim.workstation));
        params.push(opt_text(&claim.client_id));
        params.push(if claim.workstation.is_some() { Value::DateTime(now) } else { Value::NullOf(crate::db::ColKind::DateTime) });
        format!("INSERT INTO {TABLE} (AendDatum, Ordner, Ordner_Hash, Benutzer, Benutzer_ID, Seit, Projekt_ID, Arbeitsplatz, Client_ID, Erneuert) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
    } else {
        format!("INSERT INTO {TABLE} (AendDatum, Ordner, Ordner_Hash, Benutzer, Benutzer_ID, Seit, Projekt_ID) VALUES (?, ?, ?, ?, ?, ?, ?)")
    };
    let mut tx = db.begin(&name).await?;
    let ins = tx.execute(&sql, &params).await;
    match ins {
        Ok(_) => tx.commit().await?,
        Err(e) => {
            drop(tx);
            // taken at the same moment by another request: whoever won holds it
            if let Some(l) = find_line(db, fa, folder, variant).await? {
                return held(l).await;
            }
            return Err(e);
        }
    }
    let l = find_line(db, fa, folder, variant).await?.ok_or_else(|| anyhow::anyhow!("Sperre nach dem Anlegen nicht gefunden"))?;
    tracing::info!("Projektordner {} gesperrt von {}", l.shown(), l.holder_shown());
    Ok((l, true))
}

/// Sets workstation (if the lock has none yet), client id and refresh time of
/// lock `l` from a client claim; returns the lock as it is now.
async fn touch(db: &Db, fa: &FileAccess, l: &FolderLock, claim: &Claim) -> Result<FolderLock> {
    if !has_client_columns(&*db.schema().await) || claim.workstation.is_none() {
        return Ok(l.clone());
    }
    let now = crate::db::value::now();
    let ws = l.workstation.clone().or_else(|| claim.workstation.clone());
    let client = claim.client_id.clone().or_else(|| l.client_id.clone());
    let text = |v: Option<String>| v.map(Value::Text).unwrap_or(Value::NullOf(crate::db::ColKind::Text));
    let mut tx = db.begin(&claim.user).await?;
    tx.execute(
        &format!("UPDATE {TABLE} SET AendDatum = ?, Arbeitsplatz = ?, Client_ID = ?, Erneuert = ? WHERE ID = ?"),
        &[Value::DateTime(now), text(ws), text(client), Value::DateTime(now), Value::Int(l.id)],
    )
    .await?;
    tx.commit().await?;
    if l.workstation.is_none() {
        tracing::info!("Sperre des Projektordners {} von {} jetzt für Arbeitsplatz {}", l.folder.display(), l.user, claim.workstation.as_deref().unwrap_or(""));
    }
    find_line(db, fa, &l.folder, l.variant.as_deref()).await?.ok_or_else(|| super::not_found("Die Sperre gibt es nicht mehr"))
}

/// Refreshes the lock on `folder` for a client: it must exist and be held by the
/// claim's user (on its workstation, when the lock has one).
/// Line `variant` (None: the main line).
pub async fn refresh_line(db: &Db, fa: &FileAccess, folder: &Path, variant: Option<&str>, claim: &Claim) -> Result<FolderLock> {
    let Some(l) = find_line(db, fa, folder, line(variant)).await? else {
        return Err(conflict("Der Projektordner ist nicht gesperrt – erst sperren (POST)"));
    };
    if !l.held_by(&claim.user) || !l.on_workstation(claim.workstation.as_deref()) {
        return Err(locked_error(&l));
    }
    touch(db, fa, &l, claim).await
}

/// Who releases a lock.
#[derive(Debug, Clone)]
pub enum Releaser {
    /// administrator, the token or this computer: any lock
    Admin(String),
    /// a user without the administration right: only their own lock
    User(String),
}

/// Releases the lock on `folder`. Ok(None): there was none. With `clean` it
/// takes the folder's [`guard`] (no push, tag or lock file in between); without,
/// the caller holds it already (WebDAV). `clean`: also remove
/// the KiCad lock files left in it, so that the next KiCad does not report the
/// folder as open (a release in ElageR after a crashed or forgotten KiCad).
pub async fn release(db: &Db, fa: &FileAccess, folder: &Path, by: &Releaser, clean: bool) -> Result<Option<FolderLock>> {
    release_line(db, fa, folder, None, by, clean).await
}

/// [`release`] of line `variant` (None: the main line). A variant's lock has
/// no KiCad lock files in the folder: `clean` only takes the guard.
pub async fn release_line(db: &Db, fa: &FileAccess, folder: &Path, variant: Option<&str>, by: &Releaser, clean: bool) -> Result<Option<FolderLock>> {
    if !available(&*db.schema().await) {
        return Ok(None);
    }
    let variant = line(variant);
    let Some(l) = find_line(db, fa, folder, variant).await? else { return Ok(None) };
    let who = match by {
        Releaser::Admin(n) => n,
        Releaser::User(n) if l.held_by(n) => n,
        Releaser::User(_) => {
            return Err(DomainError::Forbidden(format!(
                "Die Sperre des Projektordners „{}“ hält {} (seit {}) – aufheben kann sie nur {} oder ein Administrator",
                l.shown(),
                l.user,
                l.since_shown(),
                l.user
            ))
            .into())
        }
    };
    // lock files go while the lock still keeps others out, and no KiCad of the
    // next holder can create one in between ([`guard`])
    let _g = if clean { guard(std::slice::from_ref(&l.folder)).await } else { Vec::new() };
    if clean && variant.is_none() {
        let (f, fa) = (folder.to_path_buf(), fa.clone());
        let removed = tokio::task::spawn_blocking(move || {
            let mut n = Vec::new();
            for p in lock_files(&fa, &f).unwrap_or_default() {
                match std::fs::remove_file(&p) {
                    Ok(()) => n.push(p),
                    Err(e) => tracing::warn!("KiCad-Sperrdatei {} nicht löschbar: {e}", p.display()),
                }
            }
            n
        })
        .await
        .unwrap_or_default();
        for p in &removed {
            tracing::info!("KiCad-Sperrdatei {} entfernt (Sperre aufgehoben durch {who})", p.display());
        }
    }
    let mut tx = db.begin(who).await?;
    tx.execute(&format!("DELETE FROM {TABLE} WHERE ID = ?"), &[Value::Int(l.id)]).await?;
    tx.commit().await?;
    tracing::info!("Sperre des Projektordners {} (von {}) aufgehoben durch {who}", l.shown(), l.user);
    Ok(Some(l))
}

/// Releases exactly the lock `l` that the caller took without workstation (a
/// short write by ElageR itself): only that row, and only while it still has
/// no workstation. A client of the same user that took it over meanwhile
/// ([`acquire_claim`]) keeps it. Ok(false): nothing released.
pub async fn release_taken(db: &Db, l: &FolderLock, who: &str) -> Result<bool> {
    if !available(&*db.schema().await) {
        return Ok(false);
    }
    let sql = if has_client_columns(&*db.schema().await) {
        format!("DELETE FROM {TABLE} WHERE ID = ? AND Arbeitsplatz IS NULL")
    } else {
        format!("DELETE FROM {TABLE} WHERE ID = ?")
    };
    let mut tx = db.begin(who).await?;
    let n = tx.execute(&sql, &[Value::Int(l.id)]).await?.rows_affected;
    tx.commit().await?;
    if n > 0 {
        tracing::info!("Sperre des Projektordners {} (von {}) aufgehoben durch {who}", l.folder.display(), l.user);
    } else {
        tracing::info!("Sperre des Projektordners {} bleibt: inzwischen von einem Arbeitsplatz übernommen oder schon aufgehoben", l.folder.display());
    }
    Ok(n > 0)
}

/// [`release`] by a client: a lock taken on another workstation than
/// `workstation` stays (a client that ends late must not release the lock its
/// user took meanwhile elsewhere), unless `force`. A client that names its
/// instance (`client_id`, elager-cli after KiCad) releases only its own lock:
/// held by the releasing user, on that workstation, with that client id (or
/// none) – an administrator is no holder here, and a lock without workstation
/// (KiCad over WebDAV, the GUI) is not the client's.
/// Line `variant` (None: the main line).
#[allow(clippy::too_many_arguments)]
pub async fn release_from_line(
    db: &Db,
    fa: &FileAccess,
    folder: &Path,
    variant: Option<&str>,
    by: &Releaser,
    workstation: Option<&str>,
    client_id: Option<&str>,
    force: bool,
) -> Result<Option<FolderLock>> {
    let variant = line(variant);
    if let (false, Some(cid)) = (force, client_id.map(str::trim).filter(|c| !c.is_empty())) {
        if let Some(l) = find_line(db, fa, folder, variant).await? {
            let who = match by {
                Releaser::Admin(n) | Releaser::User(n) => n,
            };
            let own = l.held_by(who)
                && l.workstation.is_some()
                && l.on_workstation(workstation)
                && l.client_id.as_deref().is_none_or(|c| c == cid);
            if !own {
                return Err(conflict(format!(
                    "Die Sperre des Projektordners „{}“ gehört zu {} (nicht zu diesem Client) – nicht aufgehoben (erzwingen mit force=1)",
                    l.shown(),
                    l.holder_shown()
                )));
            }
        }
    }
    if !force && workstation.is_some_and(|w| !w.trim().is_empty()) {
        if let Some(l) = find_line(db, fa, folder, variant).await? {
            if l.workstation.is_some() && !l.on_workstation(workstation) {
                return Err(conflict(format!(
                    "Die Sperre des Projektordners „{}“ gehört zu {} – nicht aufgehoben (erzwingen mit force=1)",
                    l.shown(),
                    l.holder_shown()
                )));
            }
        }
    }
    release_line(db, fa, folder, variant, by, true).await
}

/// The lockable folders of project `id`'s folder (its `Handbuch`), most specific first.
async fn project_keys(db: &Db, fa: &FileAccess, id: i64) -> Result<Vec<PathBuf>> {
    let Some(p) = crate::db::crud::get(db, "projekt", id).await? else { return Ok(Vec::new()) };
    let Some(raw) = p.text("handbuch").filter(|h| !h.trim().is_empty()) else { return Ok(Vec::new()) };
    let ph = super::projects::placeholders(db).await?;
    let fa2 = fa.clone();
    Ok(tokio::task::spawn_blocking(move || fa2.resolve(&raw, &ph).map(|real| keys(&fa2, &real)).unwrap_or_default()).await?)
}

/// The folder a lock of project `id` covers: its project folder must itself be
/// lockable (directly below `DavSchreibbar` or `ProjektRoot`).
pub async fn project_key(db: &Db, fa: &FileAccess, id: i64) -> Result<PathBuf> {
    // a project in the trash is not locked (nor checked out)
    let p = super::projects::ensure_live(db, id).await?;
    let Some(raw) = p.text("handbuch").filter(|h| !h.trim().is_empty()) else {
        return Err(conflict(format!("Projekt #{id} hat keinen Projektordner")));
    };
    let ph = super::projects::placeholders(db).await?;
    let fa2 = fa.clone();
    let found = tokio::task::spawn_blocking(move || fa2.resolve(&raw, &ph).map(|real| (key(&fa2, &real), real))).await?;
    match found {
        None => Err(super::not_found(format!("Der Projektordner von Projekt #{id} ist nicht erreichbar (nicht freigegeben oder nicht vorhanden)"))),
        Some((Some(k), real)) if k == real => Ok(k),
        Some(_) => Err(conflict(format!(
            "Der Projektordner von Projekt #{id} lässt sich nicht sperren: nur Ordner direkt unter [Dateien] ProjektRoot oder DavSchreibbar"
        ))),
    }
}

/// The lock of line `variant` (None: main line, the same as [`of_project`]) of project `id`.
pub async fn of_line(db: &Db, fa: &FileAccess, id: i64, variant: Option<&str>) -> Result<Option<FolderLock>> {
    let Some(v) = line(variant) else { return of_project(db, fa, id).await };
    if !available(&*db.schema().await) || (fa.dav_writable.is_empty() && fa.project_root.is_none()) {
        return Ok(None);
    }
    match project_keys(db, fa, id).await?.first() {
        Some(k) => find_line(db, fa, k, Some(v)).await,
        None => Ok(None),
    }
}

/// All locks of project `id`'s folder: the main line's and the variants'.
pub async fn of_project_all(db: &Db, fa: &FileAccess, id: i64) -> Result<Vec<FolderLock>> {
    if !available(&*db.schema().await) || (fa.dav_writable.is_empty() && fa.project_root.is_none()) {
        return Ok(Vec::new());
    }
    let keys = project_keys(db, fa, id).await?;
    Ok(list(db, fa).await?.into_iter().filter(|l| keys.first() == Some(&l.folder) || (l.variant.is_none() && keys.contains(&l.folder))).collect())
}

/// The lock on the folder of project `id` (its `Handbuch`), if any.
pub async fn of_project(db: &Db, fa: &FileAccess, id: i64) -> Result<Option<FolderLock>> {
    if !available(&*db.schema().await) || (fa.dav_writable.is_empty() && fa.project_root.is_none()) {
        return Ok(None);
    }
    let keys = project_keys(db, fa, id).await?;
    find(db, fa, &keys).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, FileAccess, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(docs.join("projekte/Netzteil/sub")).unwrap();
        std::fs::create_dir_all(docs.join("projekte/Verstärker")).unwrap();
        let (fa, w) = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_dav_writable(&[docs.join("projekte")]);
        assert!(w.is_empty(), "{w:?}");
        let root = std::fs::canonicalize(docs.join("projekte")).unwrap();
        (dir, fa, root)
    }

    #[test]
    fn keys_are_the_top_folders_below_dav_writable() {
        let (_d, fa, root) = setup();
        assert_eq!(key(&fa, &root.join("Netzteil/sub/a.kicad_pcb")), Some(root.join("Netzteil")));
        assert_eq!(key(&fa, &root.join("Netzteil")), Some(root.join("Netzteil")));
        assert_eq!(key(&fa, &root), None, "the writable folder itself");
        assert_eq!(key(&fa, root.parent().unwrap()), None, "outside");
    }

    #[test]
    fn kicad_lock_file_names() {
        for n in ["~MCP230-232.kicad_pro.lck", "~MCP230-232.kicad_sch.lck", "~a.kicad_pcb.LCK"] {
            assert!(is_lock_file(n), "{n}");
        }
        for n in ["MCP230-232.kicad_pro", "~.lck", "a.lck", "~a.kicad_pcb", "~a.lck.bak"] {
            assert!(!is_lock_file(n), "{n}");
        }
    }

    #[tokio::test]
    async fn lock_idempotent_refused_released() {
        let (d, fa, root) = setup();
        let db = crate::db::test_db(d.path()).await;
        let f = root.join("Netzteil");
        let id = super::super::projects::create(&db, &super::super::Actor::new("t"), crate::data! {"bezeichnung" => "Netzteil", "handbuch" => f.to_string_lossy().into_owned()})
            .await
            .unwrap();
        let (l, new) = acquire(&db, &fa, &f, "Anna", Some(7)).await.unwrap();
        assert!(new);
        assert_eq!((l.user.as_str(), l.user_id, l.project_id, l.name.as_str()), ("Anna", Some(7), Some(id), "Netzteil"));
        assert_eq!(l.path.as_deref(), Some("/dav/docs/projekte/Netzteil/"));
        assert_eq!(l.since.len(), 19, "{}", l.since);
        // idempotent for the holder (any case)
        let (l2, new) = acquire(&db, &fa, &f, "anna", None).await.unwrap();
        assert!(!new);
        assert_eq!(l2.id, l.id);
        // someone else: 423 with the holder
        let e = acquire(&db, &fa, &f, "Ben", None).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Locked(m)) if m.contains("Anna")), "{e}");
        // writes: the holder yes, others and the token (no user) no; another folder is free
        let inner = keys(&fa, &f.join("sub/x.txt"));
        check_write(&db, &fa, &inner, Some("ANNA")).await.unwrap();
        assert!(check_write(&db, &fa, &inner, Some("Ben")).await.is_err());
        assert!(check_write(&db, &fa, &inner, None).await.is_err());
        check_write(&db, &fa, &keys(&fa, &root.join("Verstärker/a")), Some("Ben")).await.unwrap();
        // shown at the project
        assert_eq!(of_project(&db, &fa, id).await.unwrap().map(|l| l.id), Some(l.id));
        assert_eq!(list(&db, &fa).await.unwrap().len(), 1);
        // only the holder or an administrator releases it
        let e = release(&db, &fa, &f, &Releaser::User("Ben".into()), true).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Forbidden(_))), "{e}");
        assert!(release(&db, &fa, &f, &Releaser::User("anna".into()), false).await.unwrap().is_some());
        assert!(release(&db, &fa, &f, &Releaser::User("Anna".into()), false).await.unwrap().is_none(), "already free");
        acquire(&db, &fa, &f, "Ben", None).await.unwrap();
        // a release in ElageR removes the KiCad lock files left behind, nothing else
        for n in ["~Netzteil.kicad_pro.lck", "sub/~Netzteil.kicad_sch.lck", "Netzteil.kicad_pcb"] {
            std::fs::write(f.join(n), b"{}").unwrap();
        }
        assert_eq!(lock_files(&fa, &f).map(|v| v.len()), Some(2));
        assert_eq!(lock_files(&fa, &f.join("sub")), None, "no project folder");
        assert!(release(&db, &fa, &f, &Releaser::Admin("Chef".into()), true).await.unwrap().is_some());
        assert!(list(&db, &fa).await.unwrap().is_empty());
        assert_eq!(lock_files(&fa, &f), Some(Vec::new()));
        assert!(f.join("Netzteil.kicad_pcb").exists());
    }

    /// One lock per line: a variant's lock is independent of the main line's
    /// and of other variants, guards no write into the folder, but keeps the
    /// folder from being removed.
    #[tokio::test]
    async fn locks_per_line() {
        let (d, fa, root) = setup();
        let db = crate::db::test_db(d.path()).await;
        let f = root.join("Netzteil");
        let id = super::super::projects::create(&db, &super::super::Actor::new("t"), crate::data! {"bezeichnung" => "Netzteil", "handbuch" => f.to_string_lossy().into_owned()})
            .await
            .unwrap();
        let claim = |u: &str, ws: &str| Claim { user: u.into(), user_id: None, workstation: Some(ws.into()), client_id: Some(format!("{u}-{ws}")) };
        // main by Anna, RPI by Ben at the same time, BPI by Anna on a second workstation
        let (main, _) = acquire_line(&db, &fa, &f, None, &claim("Anna", "PC-1")).await.unwrap();
        let (rpi, new) = acquire_line(&db, &fa, &f, Some("RPI"), &claim("Ben", "PC-2")).await.unwrap();
        assert!(new && rpi.variant.as_deref() == Some("RPI") && rpi.project_id == Some(id) && rpi.folder == f);
        assert!(main.variant.is_none() && rpi.id != main.id);
        let (bpi, _) = acquire_line(&db, &fa, &f, Some("BPI"), &claim("Anna", "PC-3")).await.unwrap();
        // "main" is the main line; idempotent for the holder on its workstation
        assert_eq!(acquire_line(&db, &fa, &f, Some("main"), &claim("Anna", "PC-1")).await.unwrap().0.id, main.id);
        assert_eq!(acquire_line(&db, &fa, &f, Some("RPI"), &claim("Ben", "PC-2")).await.unwrap().0.id, rpi.id);
        // someone else on a held line: 423 naming the variant
        let e = acquire_line(&db, &fa, &f, Some("RPI"), &claim("Anna", "PC-1")).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Locked(m)) if m.contains("Ben") && m.contains("Variante RPI")), "{e}");
        // the line's lock as found; the main line's as before
        assert_eq!(find_line(&db, &fa, &f, Some("rpi")).await.unwrap().map(|l| l.id), Some(rpi.id));
        assert_eq!(find(&db, &fa, std::slice::from_ref(&f)).await.unwrap().map(|l| l.id), Some(main.id));
        assert_eq!(of_project(&db, &fa, id).await.unwrap().map(|l| l.id), Some(main.id));
        assert_eq!(of_line(&db, &fa, id, Some("BPI")).await.unwrap().map(|l| l.id), Some(bpi.id));
        assert_eq!(of_project_all(&db, &fa, id).await.unwrap().len(), 3);
        // writes into the folder follow the main line's lock only
        let inner = keys(&fa, &f.join("a.kicad_pcb"));
        check_write(&db, &fa, &inner, Some("Anna")).await.unwrap();
        assert!(check_write(&db, &fa, &inner, Some("Ben")).await.is_err());
        // removing the folder waits for every line's lock
        release_line(&db, &fa, &f, None, &Releaser::Admin("Chef".into()), true).await.unwrap();
        check_write(&db, &fa, &inner, Some("Ben")).await.unwrap();
        let e = check_remove(&db, &fa, std::slice::from_ref(&f), Some("Anna")).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Locked(m)) if m.contains("Ben")), "{e}");
        // release by the client: only its own line, refresh likewise
        assert!(refresh_line(&db, &fa, &f, Some("RPI"), &claim("Anna", "PC-1")).await.is_err());
        refresh_line(&db, &fa, &f, Some("RPI"), &claim("Ben", "PC-2")).await.unwrap();
        assert!(release_from_line(&db, &fa, &f, Some("RPI"), &Releaser::User("Ben".into()), Some("PC-9"), None, false).await.is_err());
        let gone = release_from_line(&db, &fa, &f, Some("RPI"), &Releaser::User("Ben".into()), Some("PC-2"), Some("Ben-PC-2"), false).await.unwrap();
        assert_eq!(gone.map(|l| l.id), Some(rpi.id));
        let left: Vec<Option<String>> = list(&db, &fa).await.unwrap().into_iter().map(|l| l.variant).collect();
        assert_eq!(left, [Some("BPI".to_string())]);
    }
}
