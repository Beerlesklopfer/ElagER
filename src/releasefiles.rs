// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Files attached to releases (server mode only): build outputs such as
//! firmware images (`.bin`, `.hex`, `.elf`, `.uf2`), Gerber ZIPs, drill and
//! pick-and-place files, BOM exports or schematic PDFs never go into a
//! repository – they are attached to a release and kept by ElageR.
//!
//! - **Releases:** a hardware revision (`projektversion` row, tag
//!   `v<Version>-<Rev>` in the project folder, [`crate::domain::revisions`]) –
//!   Art `hw` – or a firmware release (`elager_firmware_release`, tag
//!   `fw-<x.y.z>`, [`crate::domain::firmware`]) – Art `fw`. Both belong to the
//!   original project (`ID_ID_Version` NULL); an older version row answers 404
//!   naming the current project, as for the firmware.
//! - **Where:** below the folder `releases` next to the library's bare
//!   repository, else next to `ProjektRoot` ([`default_root`], a sibling of the
//!   firmware repositories): `releases/hw/<project GUID>/<revision GUID>/<name>`
//!   and `releases/fw/<project GUID>/<release GUID>/<name>`. Keyed by the
//!   `IDGUID`s, so a numeric ID reused after a delete never meets old files;
//!   the rows of `elager_release_file` (extension v19) keep both GUIDs as well
//!   and a mismatch answers 409. The folder must not overlap the project folder
//!   storage, a WebDAV-writable folder, the library, the firmware repositories,
//!   nor hold a document root, HOME, a settings or database folder
//!   ([`check_location`]); it is never served as files
//!   ([`crate::files::FileAccess::allowed`]).
//! - **Upload** (right `projekte`): one or more files per request, each at most
//!   [`FILE_MAX`], all files of a release together at most [`TOTAL_MAX`],
//!   at most [`FILES_MAX`] files. Streamed into a temporary file next to its
//!   place while the SHA-256 is computed; names are sanitized ([`clean_name`]:
//!   no folders, no hidden names, no characters Windows refuses) and unique per
//!   release (case-insensitive: a duplicate is refused, never overwritten).
//!   An upload is all or nothing. Frozen hardware revisions take files too –
//!   that is the point: the Gerber of exactly that revision.
//! - **Immutable:** a file is never replaced. Deleting is allowed with the right
//!   `projekte` (a wrong file must be correctable) and journaled in the log with
//!   user, name, size and SHA-256.
//! - **Download** (any login): streamed, `Content-Disposition: attachment`,
//!   `X-Content-Type-Options: nosniff`, `Content-Length`, the SHA-256 as ETag;
//!   all files of a release as one ZIP, streamed.

use crate::db::{Db, Row, RowExt, Value};
use crate::domain::firmware as fwdb;
use crate::domain::{conflict, folderlocks, invalid, not_found, Actor};
use crate::files::FileAccess;
use anyhow::Result;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const TABLE: &str = "elager_release_file";
/// Extension version that brings the table.
pub const MIN_DDL_VERSION: i64 = 19;
/// Name of the folder next to the library repository or `ProjektRoot`.
pub const DIR_NAME: &str = "releases";
/// Largest single file (like a project ZIP upload).
pub const FILE_MAX: u64 = crate::domain::projectzip::UPLOAD_MAX;
/// All files of one release together.
pub const TOTAL_MAX: u64 = 1024 * 1024 * 1024;
/// Most files of one release.
pub const FILES_MAX: usize = 100;
/// Largest file over MCP (decoded; the whole MCP request is limited to 16 MiB).
pub const MCP_MAX: usize = crate::domain::projectzip::MCP_MAX;
/// Longest file name (characters; the column holds 200).
pub const NAME_MAX: usize = 180;
/// Longest note.
pub const NOTE_MAX: usize = 500;
/// Uploads streamed at the same time.
pub static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// Whether the table exists (extension v19).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.elager_ddl_version.is_some_and(|v| v >= MIN_DDL_VERSION) && schema.has_table(TABLE)
}

/// Kind of release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// hardware revision (`projektversion`)
    Hw,
    /// firmware release (`elager_firmware_release`)
    Fw,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Hw => "hw",
            Kind::Fw => "fw",
        }
    }
    pub fn parse(s: &str) -> Result<Kind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "hw" | "hardware" => Ok(Kind::Hw),
            "fw" | "firmware" => Ok(Kind::Fw),
            other => Err(invalid(format!("Art „{other}“ unbekannt: hw (Hardware-Revision) oder fw (Firmware-Freigabe)"))),
        }
    }
}

/// The folder of a server: `releases` next to the library's bare repository
/// (`/var/lib/elager/library.git` → `/var/lib/elager/releases`), else next to `ProjektRoot`.
pub fn default_root(library_bare: Option<&Path>, project_root: Option<&Path>) -> Option<PathBuf> {
    let parent = library_bare.and_then(Path::parent).or_else(|| project_root.and_then(Path::parent))?;
    Some(parent.join(DIR_NAME))
}

/// Refuses a folder that overlaps the project folder storage, a WebDAV-writable
/// folder, the library or the firmware repositories, or holds a document root,
/// HOME, a settings or database folder.
pub fn check_location(dir: &Path, fa: &FileAccess, protected: &[PathBuf]) -> std::result::Result<(), String> {
    const WHAT: &str = "Ordner der Freigabe-Dateien";
    crate::firmwaregit::check_data_dir(WHAT, dir, fa, protected)?;
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()));
    let d = canon(dir);
    let overlaps = |p: &Path| {
        let p = canon(p);
        d.starts_with(&p) || p.starts_with(&d)
    };
    if let Some(f) = fa.firmware_root.as_deref().filter(|f| overlaps(f)) {
        return Err(format!("{WHAT} {} überschneidet sich mit den Firmware-Repositories {}", dir.display(), f.display()));
    }
    if let Some(l) = fa.library.as_ref().filter(|l| overlaps(&l.bare)) {
        return Err(format!("{WHAT} {} überschneidet sich mit dem Bibliotheks-Repository {}", dir.display(), l.bare.display()));
    }
    Ok(())
}

/// Creates the folder if needed (0750) and returns it canonical.
pub fn setup_root(dir: &Path) -> Result<PathBuf> {
    make_dir(dir)?;
    let c = std::fs::canonicalize(dir)?;
    if !c.is_dir() {
        anyhow::bail!("{} ist kein Ordner", dir.display());
    }
    Ok(c)
}

fn make_dir(dir: &Path) -> Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o750);
    b.create(dir).map_err(|e| anyhow::anyhow!("Ordner {} lässt sich nicht anlegen: {e}", dir.display()))
}

/// Whether release files can be stored on this server.
pub fn active(fa: &FileAccess) -> bool {
    fa.release_root.is_some()
}

/// Folder name for a GUID (braces dropped, lower case), or `id-<id>` for a row without one.
pub(crate) fn key(guid: &str, id: i64) -> String {
    let g = guid.trim().trim_start_matches('{').trim_end_matches('}').to_ascii_lowercase();
    if !g.is_empty() && g.len() <= 64 && g.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        g
    } else {
        format!("id-{id}")
    }
}

fn guid_of(r: &Row) -> String {
    r.text("idguid").map(|g| g.trim().to_string()).unwrap_or_default()
}

/// A release files are attached to.
#[derive(Debug, Clone, Serialize)]
pub struct Target {
    pub kind: Kind,
    pub projekt_id: i64,
    #[serde(skip)]
    pub projekt_guid: String,
    pub ref_id: i64,
    #[serde(skip)]
    pub ref_guid: String,
    /// "1.0 Rev. A" or "fw-1.2.0"
    pub label: String,
    #[serde(skip)]
    pub projekt_name: String,
}

impl Target {
    /// Its folder below the release root.
    pub fn dir(&self, root: &Path) -> PathBuf {
        root.join(self.kind.as_str()).join(key(&self.projekt_guid, self.projekt_id)).join(key(&self.ref_guid, self.ref_id))
    }
}

/// Resolves release `ref_id` of kind `kind` in project `id`: the project is the
/// original row (an older version row: 404 naming the current one), the
/// release belongs to it (else 404), a firmware release was made for this very
/// project (GUID, else 409). Frozen revisions are fine.
pub async fn resolve(db: &Db, kind: Kind, id: i64, ref_id: i64) -> Result<Target> {
    let p = fwdb::original_project(db, id).await?;
    let projekt_guid = fwdb::project_guid(&p);
    let projekt_name = p.text("bezeichnung").unwrap_or_else(|| format!("Projekt {id}"));
    match kind {
        Kind::Hw => {
            let v = crate::db::crud::get(db, "projektversion", ref_id)
                .await?
                .filter(|v| v.int("projekt_id") == Some(id) && v.int("geloescht").unwrap_or(0) == 0)
                .ok_or_else(|| not_found(format!("Hardware-Revision #{ref_id} gehört nicht zu Projekt #{id}")))?;
            Ok(Target { kind, projekt_id: id, projekt_guid, ref_id, ref_guid: guid_of(&v), label: crate::domain::revisions::label(&v), projekt_name })
        }
        Kind::Fw => {
            if !fwdb::available(&*db.schema().await) {
                return Err(not_found(format!("Firmware-Freigabe #{ref_id} nicht gefunden (Tabelle {} fehlt)", fwdb::TABLE)));
            }
            let r = crate::db::crud::get(db, fwdb::TABLE, ref_id)
                .await?
                .filter(|r| r.int("projekt_id") == Some(id))
                .ok_or_else(|| not_found(format!("Firmware-Freigabe #{ref_id} gehört nicht zu Projekt #{id}")))?;
            if r.text("projekt_guid").map(|g| g.trim().to_string()).unwrap_or_default() != projekt_guid {
                return Err(conflict(format!(
                    "Firmware-Freigabe #{ref_id} gehört zu einem anderen Projekt (ID nach dem Löschen neu vergeben?) – bitte von Hand prüfen"
                )));
            }
            Ok(Target { kind, projekt_id: id, projekt_guid, ref_id, ref_guid: guid_of(&r), label: r.text("tag").unwrap_or_default(), projekt_name })
        }
    }
}

/// One attached file.
#[derive(Debug, Clone, Serialize)]
pub struct ReleaseFile {
    pub id: i64,
    pub kind: Kind,
    pub projekt_id: i64,
    /// `projektversion.ID` (hw) or `elager_firmware_release.ID` (fw)
    pub ref_id: i64,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub mime: String,
    pub note: Option<String>,
    pub created_by: Option<String>,
    pub created_at: Option<String>,
    /// download address (path only, below `/api`)
    pub url: String,
}

fn base_path(kind: Kind, id: i64, ref_id: i64) -> String {
    match kind {
        Kind::Hw => format!("/projects/{id}/revisions/{ref_id}/files"),
        Kind::Fw => format!("/projects/{id}/firmware/releases/{ref_id}/files"),
    }
}

fn to_file(r: &Row, kind: Kind, id: i64, ref_id: i64) -> ReleaseFile {
    let fid = r.int("id").unwrap_or(0);
    ReleaseFile {
        id: fid,
        kind,
        projekt_id: id,
        ref_id,
        name: r.text("dateiname").unwrap_or_default(),
        size: r.int("groesse").unwrap_or(0).max(0) as u64,
        sha256: r.text("sha256").unwrap_or_default(),
        mime: r.text("mime").filter(|m| !m.is_empty()).unwrap_or_else(|| "application/octet-stream".into()),
        note: r.text("notiz").filter(|s| !s.is_empty()),
        created_by: r.text("erstellt_von"),
        created_at: r.text("erstellt_am"),
        url: format!("/api{}/{fid}", base_path(kind, id, ref_id)),
    }
}

fn foreign_files(t: &Target) -> anyhow::Error {
    conflict(format!(
        "Dateien unter {} #{} von Projekt #{} gehören zu einer anderen Freigabe (ID nach dem Löschen neu vergeben?) – bitte von Hand prüfen",
        if t.kind == Kind::Hw { "Hardware-Revision" } else { "Firmware-Freigabe" },
        t.ref_id,
        t.projekt_id
    ))
}

/// Files of a release, by name. Rows left by another project or release under
/// the same IDs (GUIDs differ) refuse the list (409).
pub async fn list(db: &Db, t: &Target) -> Result<Vec<ReleaseFile>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let rows = db
        .query(
            &format!("SELECT * FROM {TABLE} WHERE Art = ? AND Projekt_ID = ? AND Ref_ID = ? ORDER BY Dateiname, ID"),
            &[Value::Text(t.kind.as_str().into()), Value::Int(t.projekt_id), Value::Int(t.ref_id)],
        )
        .await?;
    let g = |r: &Row, k: &str| r.text(k).map(|g| g.trim().to_string()).unwrap_or_default();
    if rows.iter().any(|r| g(r, "projekt_guid") != t.projekt_guid || g(r, "ref_guid") != t.ref_guid) {
        return Err(foreign_files(t));
    }
    Ok(rows.iter().map(|r| to_file(r, t.kind, t.projekt_id, t.ref_id)).collect())
}

/// What the project view shows: every file of the project's current releases.
#[derive(Debug, Serialize)]
pub struct Overview {
    pub projekt_id: i64,
    /// the server stores release files (server mode with a `releases` folder)
    pub available: bool,
    /// the table exists (extension v19)
    pub table: bool,
    /// uploads possible (folder, table, database writable)
    pub writable: bool,
    /// this caller may attach and delete (right `projekte`; on a network
    /// server never without login or token) – set by the REST handler
    pub upload_allowed: bool,
    pub file_max: u64,
    pub total_max: u64,
    pub files_max: usize,
    pub files: Vec<ReleaseFile>,
    /// releases whose stored files belong to another release with the same ID
    /// (GUID differs): their files are hidden, nothing can be attached
    pub conflicts: Vec<Conflict>,
}

/// A release whose file rows do not match it (ID reused after a delete).
#[derive(Debug, Serialize)]
pub struct Conflict {
    pub kind: Kind,
    pub ref_id: i64,
    pub error: String,
}

/// Files of all releases of project `id` (original row). Rows whose project
/// GUID differs refuse it (409); rows of a release that is gone or whose GUID
/// differs are left out (logged).
pub async fn overview(db: &Db, fa: &FileAccess, id: i64) -> Result<Overview> {
    let p = fwdb::original_project(db, id).await?;
    let guid = fwdb::project_guid(&p);
    let table = available(&*db.schema().await);
    let mut files = Vec::new();
    let mut conflicts: Vec<Conflict> = Vec::new();
    if table {
        let rows = db.query(&format!("SELECT * FROM {TABLE} WHERE Projekt_ID = ? ORDER BY Art, Ref_ID, Dateiname, ID"), &[Value::Int(id)]).await?;
        let g = |r: &Row, k: &str| r.text(k).map(|g| g.trim().to_string()).unwrap_or_default();
        if rows.iter().any(|r| g(r, "projekt_guid") != guid) {
            return Err(conflict(format!("Freigabe-Dateien unter Projekt #{id} gehören zu einem anderen Projekt (ID nach dem Löschen neu vergeben?) – bitte von Hand prüfen")));
        }
        // GUIDs of the current releases
        let mut refs: std::collections::HashMap<(Kind, i64), String> = Default::default();
        for v in crate::domain::revisions::list(db, id).await? {
            refs.insert((Kind::Hw, v.int("id").unwrap_or(0)), guid_of(&v));
        }
        if fwdb::available(&*db.schema().await) {
            for r in db.query(&format!("SELECT ID, IDGUID FROM {} WHERE Projekt_ID = ?", fwdb::TABLE), &[Value::Int(id)]).await? {
                refs.insert((Kind::Fw, r.int("id").unwrap_or(0)), guid_of(&r));
            }
        }
        for r in &rows {
            let Ok(kind) = Kind::parse(&r.text("art").unwrap_or_default()) else { continue };
            let ref_id = r.int("ref_id").unwrap_or(0);
            match refs.get(&(kind, ref_id)) {
                Some(rg) if *rg == g(r, "ref_guid") => files.push(to_file(r, kind, id, ref_id)),
                Some(rg) => {
                    if !conflicts.iter().any(|c| c.kind == kind && c.ref_id == ref_id) {
                        tracing::warn!("Projekt #{id}: Freigabe-Datei #{} gehört zu {} #{ref_id} mit anderer GUID als „{rg}“", r.int("id").unwrap_or(0), kind.as_str());
                        let t = Target { kind, projekt_id: id, projekt_guid: guid.clone(), ref_id, ref_guid: rg.clone(), label: String::new(), projekt_name: String::new() };
                        conflicts.push(Conflict { kind, ref_id, error: foreign_files(&t).to_string() });
                    }
                }
                None => tracing::warn!("Projekt #{id}: Freigabe-Datei #{} gehört zu keiner aktuellen Freigabe ({} #{ref_id}) – ausgelassen", r.int("id").unwrap_or(0), kind.as_str()),
            }
        }
    }
    Ok(Overview {
        projekt_id: id,
        available: active(fa),
        table,
        writable: active(fa) && table && !db.readonly,
        file_max: FILE_MAX,
        total_max: TOTAL_MAX,
        files_max: FILES_MAX,
        files,
        conflicts,
        upload_allowed: false,
    })
}

/// Windows device names (also with an extension: `CON.txt`).
const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8",
    "lpt9",
];

/// The stored name for an uploaded file name: the last path component (a
/// browser or tool may send a path), trimmed. Refuses empty, hidden (leading
/// dot) or too long names, control characters, characters Windows refuses in
/// names (`<>:"/\|?*`), a trailing dot or blank and Windows device names.
pub fn clean_name(raw: &str) -> Result<String> {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let bad = |why: &str| invalid(format!("Dateiname „{}“: {why}", raw.chars().take(80).collect::<String>()));
    if last.is_empty() {
        return Err(bad("leer"));
    }
    if last.starts_with('.') {
        return Err(bad("versteckte Namen (mit Punkt am Anfang) sind nicht erlaubt"));
    }
    if last.chars().count() > NAME_MAX || last.len() > 240 {
        return Err(bad(&format!("zu lang (höchstens {NAME_MAX} Zeichen)")));
    }
    if last.chars().any(|c| c.is_control() || "<>:\"|?*".contains(c)) {
        return Err(bad("Steuerzeichen und < > : \" | ? * sind nicht erlaubt"));
    }
    if last.ends_with('.') || last.ends_with(' ') {
        return Err(bad("darf nicht auf Punkt oder Leerzeichen enden"));
    }
    let stem = last.split('.').next().unwrap_or("").trim_end().to_ascii_lowercase();
    if RESERVED.contains(&stem.as_str()) {
        return Err(bad("unter Windows reservierter Gerätename"));
    }
    Ok(last.to_string())
}

/// Type stored for a file name (served as attachment; active types such as
/// HTML or SVG are served as `application/octet-stream`, see [`served_mime`]).
pub fn mime_for(name: &str) -> String {
    let m = mime_guess::from_path(name).first_or_octet_stream().essence_str().to_string();
    if m.len() > 100 {
        "application/octet-stream".into()
    } else {
        m
    }
}

/// The type a download is sent with: never one a browser would run or render
/// as a page of this origin.
pub fn served_mime(stored: &str) -> &str {
    let l = stored.to_ascii_lowercase();
    let active = l.starts_with("text/html")
        || l.contains("xml")
        || l.contains("javascript")
        || l.contains("ecmascript")
        || l.starts_with("image/svg")
        || l.starts_with("multipart/")
        || l.contains("x-shockwave");
    if active || l.is_empty() {
        "application/octet-stream"
    } else {
        stored
    }
}

/// A temporary file, removed when dropped unless taken.
pub struct TempFile(Option<PathBuf>);

impl TempFile {
    fn take(&mut self) -> Option<PathBuf> {
        self.0.take()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// A file received (in a temporary file, checksum computed).
pub struct Incoming {
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub tmp: TempFile,
}

/// Writes one upload into a temporary file in the release folder, hashing on the way.
pub struct Receiver {
    name: String,
    out: tokio::fs::File,
    hash: Sha256,
    size: u64,
    /// size of the files already received in this request plus the stored ones
    before: u64,
    tmp: TempFile,
    file_max: u64,
    total_max: u64,
}

impl Receiver {
    /// Starts receiving file `name` (already cleaned) into `dir`. `before`: bytes
    /// of the release so far (stored and earlier files of this request).
    pub async fn new(dir: &Path, name: String, before: u64) -> Result<Receiver> {
        let path = dir.join(format!(".upload-{}.part", uuid::Uuid::new_v4().simple()));
        let out = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&path).await?;
        Ok(Receiver { name, out, hash: Sha256::new(), size: 0, before, tmp: TempFile(Some(path)), file_max: FILE_MAX, total_max: TOTAL_MAX })
    }

    /// Smaller limits (tests).
    #[cfg(test)]
    pub fn limits(mut self, file_max: u64, total_max: u64) -> Receiver {
        (self.file_max, self.total_max) = (file_max, total_max);
        self
    }

    pub async fn write(&mut self, chunk: &[u8]) -> Result<()> {
        use tokio::io::AsyncWriteExt;
        self.size += chunk.len() as u64;
        if self.size > self.file_max {
            return Err(invalid(format!("Datei „{}“ ist zu groß (höchstens {} MiB je Datei)", self.name, self.file_max >> 20)));
        }
        if self.before + self.size > self.total_max {
            return Err(invalid(format!("Zu viele Daten für eine Freigabe (höchstens {} MiB zusammen)", self.total_max >> 20)));
        }
        self.hash.update(chunk);
        self.out.write_all(chunk).await?;
        Ok(())
    }

    pub async fn finish(mut self) -> Result<Incoming> {
        use tokio::io::AsyncWriteExt;
        self.out.flush().await?;
        self.out.sync_all().await?;
        drop(self.out);
        if self.size == 0 {
            return Err(invalid(format!("Datei „{}“ ist leer", self.name)));
        }
        Ok(Incoming { name: self.name, size: self.size, sha256: hex(&self.hash.finalize()), tmp: self.tmp })
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Where an upload goes: the release, its folder (created) and what it holds.
pub struct Prepared {
    pub target: Target,
    pub dir: PathBuf,
    /// names already there (lower case)
    pub names: Vec<String>,
    pub count: usize,
    pub bytes: u64,
}

/// Checks before an upload is read: database writable, table and folder there,
/// release resolved; creates the release folder.
pub async fn prepare(db: &Db, fa: &FileAccess, kind: Kind, id: i64, ref_id: i64) -> Result<Prepared> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – keine Freigabe-Dateien"));
    }
    if !available(&*db.schema().await) {
        return Err(conflict(format!("Die Tabelle {TABLE} fehlt (ElageR-Erweiterung v{MIN_DDL_VERSION} nicht installiert) – ElageR einmal mit beschreibbarer Datenbank starten")));
    }
    let root = fa.release_root.clone().ok_or_else(|| conflict("Keine Ablage für Freigabe-Dateien auf diesem Server (nur im Serverbetrieb mit [Dateien] ProjektRoot)"))?;
    let target = resolve(db, kind, id, ref_id).await?;
    let have = list(db, &target).await?;
    if have.len() >= FILES_MAX {
        return Err(conflict(format!("Höchstens {FILES_MAX} Dateien je Freigabe")));
    }
    let dir = target.dir(&root);
    let d = dir.clone();
    tokio::task::spawn_blocking(move || {
        make_dir(&d)?;
        remove_stale_parts(&d, STALE_PART);
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    Ok(Prepared {
        target,
        dir,
        names: have.iter().map(|f| f.name.to_lowercase()).collect(),
        count: have.len(),
        bytes: have.iter().map(|f| f.size).sum(),
    })
}

/// Age after which a temporary upload file is left over (server stopped mid-upload).
const STALE_PART: std::time::Duration = std::time::Duration::from_secs(3600);

/// Removes temporary upload files (`.upload-*.part`) older than `age` in `dir`.
fn remove_stale_parts(dir: &Path, age: std::time::Duration) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !(n.starts_with(".upload-") && n.ends_with(".part")) {
            continue;
        }
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|el| el >= age);
        if old {
            match std::fs::remove_file(e.path()) {
                Ok(()) => tracing::info!("Liegengebliebene Upload-Datei {} entfernt", e.path().display()),
                Err(er) => tracing::warn!("Upload-Datei {} nicht entfernt: {er}", e.path().display()),
            }
        }
    }
}

/// Checks a name against the release and the files of this request (case-insensitive).
pub fn check_new_name(p: &Prepared, taken: &[String], name: &str) -> Result<()> {
    let l = name.to_lowercase();
    if p.names.contains(&l) || taken.contains(&l) {
        return Err(conflict(format!("Datei „{name}“ gibt es an dieser Freigabe schon – Dateien werden nie ersetzt (erst löschen oder anders benennen)")));
    }
    if p.count + taken.len() >= FILES_MAX {
        return Err(conflict(format!("Höchstens {FILES_MAX} Dateien je Freigabe")));
    }
    Ok(())
}

/// Stores received files: under the release folder's guard the limits and
/// names are checked again (another upload may have come in meanwhile), the
/// files are moved into place and their rows written in one transaction.
/// All or nothing: on an error no file and no row stays.
pub async fn commit(db: &Db, actor: &Actor, p: &Prepared, mut items: Vec<Incoming>, note: Option<&str>) -> Result<Vec<ReleaseFile>> {
    if items.is_empty() {
        return Err(invalid("Keine Datei erhalten (Feld „file“)"));
    }
    let note = note.map(str::trim).filter(|n| !n.is_empty());
    if note.is_some_and(|n| n.chars().count() > NOTE_MAX) {
        return Err(invalid(format!("Notiz: höchstens {NOTE_MAX} Zeichen")));
    }
    let t = &p.target;
    // with the project key (see projecttrash): no move into the trash meanwhile
    let _g = folderlocks::guard(&[crate::domain::projecttrash::project_guard_key(t.projekt_id), p.dir.clone()]).await;
    // the release (or its project, into the trash) may have gone (or its ID been given to another) during the upload
    let now = resolve(db, t.kind, t.projekt_id, t.ref_id).await?;
    if now.projekt_guid != t.projekt_guid || now.ref_guid != t.ref_guid {
        return Err(conflict(format!("{} #{} hat sich während des Hochladens geändert – nichts angehängt", if t.kind == Kind::Hw { "Hardware-Revision" } else { "Firmware-Freigabe" }, t.ref_id)));
    }
    let have = list(db, t).await?;
    let mut names: Vec<String> = have.iter().map(|f| f.name.to_lowercase()).collect();
    if have.len() + items.len() > FILES_MAX {
        return Err(conflict(format!("Höchstens {FILES_MAX} Dateien je Freigabe")));
    }
    let total: u64 = have.iter().map(|f| f.size).sum::<u64>() + items.iter().map(|i| i.size).sum::<u64>();
    if total > TOTAL_MAX {
        return Err(invalid(format!("Zu viele Daten für eine Freigabe (höchstens {} MiB zusammen)", TOTAL_MAX >> 20)));
    }
    for i in &items {
        let l = i.name.to_lowercase();
        if names.contains(&l) {
            return Err(conflict(format!("Datei „{}“ gibt es an dieser Freigabe schon – Dateien werden nie ersetzt (erst löschen oder anders benennen)", i.name)));
        }
        names.push(l);
    }
    // into place (a file without row – left by a crash – is replaced)
    let mut placed: Vec<PathBuf> = Vec::new();
    let undo = |placed: &[PathBuf]| {
        for f in placed {
            let _ = std::fs::remove_file(f);
        }
    };
    for i in items.iter_mut() {
        let dest = p.dir.join(&i.name);
        let Some(src) = i.tmp.take() else { continue };
        if let Err(e) = tokio::fs::rename(&src, &dest).await {
            let _ = std::fs::remove_file(&src);
            undo(&placed);
            tracing::error!("Projekt #{}: Freigabe-Datei {} nicht abgelegt: {e}", t.projekt_id, dest.display());
            return Err(conflict(format!("Datei „{}“ nicht abgelegt (Einzelheiten im Protokoll des Servers)", i.name)));
        }
        placed.push(dest);
    }
    let rows = async {
        let mut tx = db.begin(&actor.user).await?;
        let mut ids = Vec::new();
        for i in &items {
            let data = crate::data! {
                "art" => t.kind.as_str().to_string(),
                "projekt_id" => t.projekt_id,
                "projekt_guid" => t.projekt_guid.clone(),
                "ref_id" => t.ref_id,
                "ref_guid" => t.ref_guid.clone(),
                "dateiname" => i.name.clone(),
                "groesse" => i.size as i64,
                "sha256" => i.sha256.clone(),
                "mime" => mime_for(&i.name),
                "notiz" => note.map(|n| Value::Text(n.to_string())).unwrap_or(Value::Null),
                "erstellt_von" => actor.user.clone(),
                "erstellt_am" => Value::DateTime(crate::db::value::now()),
            };
            ids.push(crate::db::crud::insert(&mut tx, TABLE, &data).await?);
        }
        tx.commit().await?;
        Ok::<_, anyhow::Error>(ids)
    }
    .await;
    let ids = match rows {
        Ok(ids) => ids,
        Err(e) => {
            undo(&placed);
            return Err(e);
        }
    };
    for i in &items {
        tracing::info!(
            "Projekt #{}: Datei „{}“ ({} Bytes, SHA-256 {}) an {} {} angehängt (von {})",
            t.projekt_id,
            i.name,
            i.size,
            i.sha256,
            if t.kind == Kind::Hw { "Hardware-Revision" } else { "Firmware-Freigabe" },
            t.label,
            actor.user
        );
    }
    Ok(list(db, t).await?.into_iter().filter(|f| ids.contains(&f.id)).collect())
}

/// The path of a stored file. The name comes from the database: a row edited
/// by hand (`../x`, a hidden or otherwise unclean name) is refused (409), never
/// followed outside the release folder.
fn stored_path(t: &Target, dir: &Path, f: &ReleaseFile) -> Result<PathBuf> {
    if clean_name(&f.name).ok().as_deref() != Some(f.name.as_str()) {
        tracing::error!("Projekt #{}: Freigabe-Datei #{} hat den unzulässigen Namen {:?} in {TABLE} – bitte von Hand prüfen", t.projekt_id, f.id, f.name);
        return Err(conflict(format!("Datei #{} hat einen unzulässigen Namen in der Datenbank – bitte von Hand prüfen", f.id)));
    }
    Ok(dir.join(&f.name))
}

/// One stored file, with its path on disk. The file must be there with the
/// stored size (else 409: changed or lost outside ElageR).
pub async fn locate(db: &Db, fa: &FileAccess, t: &Target, fid: i64) -> Result<(ReleaseFile, PathBuf)> {
    let f = list(db, t).await?.into_iter().find(|f| f.id == fid).ok_or_else(|| not_found(format!("Datei #{fid} gehört nicht zu dieser Freigabe")))?;
    let root = fa.release_root.as_deref().ok_or_else(|| conflict("Keine Ablage für Freigabe-Dateien auf diesem Server"))?;
    let path = stored_path(t, &t.dir(root), &f)?;
    match tokio::fs::symlink_metadata(&path).await {
        Ok(m) if m.is_file() && m.len() == f.size => Ok((f, path)),
        Ok(_) | Err(_) => {
            tracing::error!("Projekt #{}: Freigabe-Datei {} fehlt oder hat nicht {} Bytes", t.projekt_id, path.display(), f.size);
            Err(conflict(format!("Datei „{}“ fehlt in der Ablage oder wurde verändert – bitte von Hand prüfen", f.name)))
        }
    }
}

/// Deletes a file (row, then file) and journals it in the log. `expect_sha256`:
/// the checksum the caller saw – a different file under the same ID (reused
/// after a delete, a stale page) is refused (409).
pub async fn delete(db: &Db, fa: &FileAccess, actor: &Actor, t: &Target, fid: i64, expect_sha256: Option<&str>) -> Result<ReleaseFile> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet"));
    }
    let root = fa.release_root.clone().ok_or_else(|| conflict("Keine Ablage für Freigabe-Dateien auf diesem Server"))?;
    let dir = t.dir(&root);
    let _g = folderlocks::guard(&[crate::domain::projecttrash::project_guard_key(t.projekt_id), dir.clone()]).await;
    crate::domain::projects::ensure_live(db, t.projekt_id).await?;
    let f = list(db, t).await?.into_iter().find(|f| f.id == fid).ok_or_else(|| not_found(format!("Datei #{fid} gehört nicht zu dieser Freigabe")))?;
    if let Some(want) = expect_sha256.map(str::trim).filter(|w| !w.is_empty()) {
        if !want.eq_ignore_ascii_case(&f.sha256) {
            return Err(conflict(format!("Datei #{fid} ist inzwischen eine andere („{}“) – Liste neu laden", f.name)));
        }
    }
    let path = stored_path(t, &dir, &f)?;
    let mut tx = db.begin(&actor.user).await?;
    crate::db::crud::delete(&mut tx, TABLE, fid).await?;
    tx.commit().await?;
    if let Err(e) = tokio::fs::remove_file(&path).await {
        tracing::warn!("Projekt #{}: Freigabe-Datei {} nicht entfernt: {e}", t.projekt_id, path.display());
    }
    tracing::info!(
        "Projekt #{}: Datei „{}“ ({} Bytes, SHA-256 {}) von {} {} gelöscht (von {})",
        t.projekt_id,
        f.name,
        f.size,
        f.sha256,
        if t.kind == Kind::Hw { "Hardware-Revision" } else { "Firmware-Freigabe" },
        t.label,
        actor.user
    );
    Ok(f)
}

/// Name of the ZIP with all files of a release: `<project>-<release>.zip`, safe characters only.
pub fn zip_name(t: &Target) -> String {
    let raw = format!("{}-{}", t.projekt_name, t.label);
    let s: String = raw.chars().map(|c| if c.is_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    let s = s.trim_matches(['_', '.']).chars().take(120).collect::<String>();
    format!("{}.zip", if s.is_empty() { "freigabe".into() } else { s })
}

/// Writes the files into a ZIP (stored, no compression: build outputs are
/// mostly compressed already) on a non-seekable writer; flushes it at the end
/// and gives it back.
pub fn write_zip<W: std::io::Write>(out: W, files: &[(String, PathBuf)]) -> Result<W> {
    let mut z = zip::ZipWriter::new_stream(out);
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored).large_file(false);
    for (name, path) in files {
        z.start_file(name.as_str(), opts)?;
        let mut f = std::fs::File::open(path)?;
        std::io::copy(&mut f, &mut z)?;
    }
    let mut w = z.finish()?.into_inner();
    w.flush()?;
    Ok(w)
}

// ---------------------------------------------------------------- HTTP

pub mod http {
    //! REST endpoints below `/api/projects/{id}`: `release-files` (all files of
    //! the project), `revisions/{vid}/files…` (hardware) and
    //! `firmware/releases/{rid}/files…` (firmware): list (GET), upload (POST,
    //! multipart, field `file` once or more, optional `note`), one file
    //! (GET/DELETE `…/files/{fid}`), all as ZIP (GET `…/files/zip`). Writing needs
    //! the right `projekte` ([`crate::api::route_right`]), locally, with the
    //! token or a session – never open in the network; reading a login.

    use super::*;
    use crate::api::{server_tools_allowed, Access, ApiError, Shared, User};
    use crate::domain::DomainError;
    use axum::body::Body;
    use axum::extract::{Multipart, Path as P, Query, State};
    use axum::http::{header, HeaderMap, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::get;
    use axum::{Json, Router};

    type R<T> = std::result::Result<Json<T>, ApiError>;

    /// Routes, merged into the `/api` router (inside its login layer). Bodies up
    /// to [`TOTAL_MAX`] for the uploads.
    pub fn routes() -> Router<Shared> {
        let limit = || axum::extract::DefaultBodyLimit::max(TOTAL_MAX as usize + 1024 * 1024);
        Router::new()
            .route("/projects/{id}/release-files", get(overview_h))
            .route("/projects/{id}/revisions/{vid}/files", get(hw_list).post(hw_upload).layer(limit()))
            .route("/projects/{id}/revisions/{vid}/files/zip", get(hw_zip))
            .route("/projects/{id}/revisions/{vid}/files/{fid}", get(hw_get).delete(hw_delete))
            .route("/projects/{id}/firmware/releases/{rid}/files", get(fw_list).post(fw_upload).layer(limit()))
            .route("/projects/{id}/firmware/releases/{rid}/files/zip", get(fw_zip))
            .route("/projects/{id}/firmware/releases/{rid}/files/{fid}", get(fw_get).delete(fw_delete))
    }

    async fn overview_h(State(st): State<Shared>, access: Access, P(id): P<i64>) -> R<Overview> {
        let mut o = overview(&st.db, &st.files, id).await?;
        o.upload_allowed = o.writable && server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte]).is_ok();
        Ok(Json(o))
    }

    /// Longest pause between two pieces of an upload: a client that stalls
    /// does not hold a slot ([`SLOTS`]) for ever.
    const IDLE: std::time::Duration = std::time::Duration::from_secs(60);

    async fn next_chunk(field: &mut axum::extract::multipart::Field<'_>) -> std::result::Result<Option<bytes::Bytes>, ApiError> {
        match tokio::time::timeout(IDLE, field.chunk()).await {
            Err(_) => Err(DomainError::Invalid(format!("Upload abgebrochen: {} s lang kamen keine Daten", IDLE.as_secs())).into()),
            Ok(r) => r.map_err(|e| DomainError::Invalid(format!("Upload abgebrochen: {}", e.body_text())).into()),
        }
    }

    async fn hw_list(State(st): State<Shared>, P((id, vid)): P<(i64, i64)>) -> R<Vec<ReleaseFile>> {
        list_h(&st, Kind::Hw, id, vid).await
    }
    async fn fw_list(State(st): State<Shared>, P((id, rid)): P<(i64, i64)>) -> R<Vec<ReleaseFile>> {
        list_h(&st, Kind::Fw, id, rid).await
    }
    async fn list_h(st: &Shared, kind: Kind, id: i64, rid: i64) -> R<Vec<ReleaseFile>> {
        let t = resolve(&st.db, kind, id, rid).await?;
        Ok(Json(list(&st.db, &t).await?))
    }

    async fn hw_upload(State(st): State<Shared>, access: Access, User(a): User, P((id, vid)): P<(i64, i64)>, form: Multipart) -> R<Vec<ReleaseFile>> {
        upload(st, access, a, Kind::Hw, id, vid, form).await
    }
    async fn fw_upload(State(st): State<Shared>, access: Access, User(a): User, P((id, rid)): P<(i64, i64)>, form: Multipart) -> R<Vec<ReleaseFile>> {
        upload(st, access, a, Kind::Fw, id, rid, form).await
    }

    /// Streams every `file` field into a temporary file (checksum on the way,
    /// limits checked while reading), then stores them all in a task of its own
    /// (a client that goes away does not leave half of it).
    async fn upload(st: Shared, access: Access, a: Actor, kind: Kind, id: i64, rid: i64, mut form: Multipart) -> R<Vec<ReleaseFile>> {
        server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte])?;
        let _slot = SLOTS.acquire().await.map_err(anyhow::Error::from)?;
        let p = prepare(&st.db, &st.files, kind, id, rid).await?;
        let bad = |e: axum::extract::multipart::MultipartError| DomainError::Invalid(format!("Upload abgebrochen: {}", e.body_text()));
        let (mut items, mut taken, mut note): (Vec<Incoming>, Vec<String>, Option<String>) = (Vec::new(), Vec::new(), None);
        let mut bytes = p.bytes;
        loop {
            let next = tokio::time::timeout(IDLE, form.next_field()).await.map_err(|_| DomainError::Invalid(format!("Upload abgebrochen: {} s lang kamen keine Daten", IDLE.as_secs())))?;
            let Some(mut field) = next.map_err(bad)? else { break };
            match field.name().unwrap_or("") {
                "file" => {
                    let name = clean_name(field.file_name().unwrap_or(""))?;
                    check_new_name(&p, &taken, &name)?;
                    let mut r = Receiver::new(&p.dir, name.clone(), bytes).await?;
                    while let Some(chunk) = next_chunk(&mut field).await? {
                        r.write(&chunk).await?;
                    }
                    let inc = r.finish().await?;
                    bytes += inc.size;
                    taken.push(name.to_lowercase());
                    items.push(inc);
                }
                "note" => {
                    let mut v = Vec::new();
                    while let Some(chunk) = next_chunk(&mut field).await? {
                        v.extend_from_slice(&chunk);
                        if v.len() > NOTE_MAX * 4 {
                            return Err(DomainError::Invalid(format!("Notiz: höchstens {NOTE_MAX} Zeichen")).into());
                        }
                    }
                    note = Some(String::from_utf8_lossy(&v).into_owned());
                }
                _ => while next_chunk(&mut field).await?.is_some() {},
            }
        }
        let db = st.db.clone();
        let files = tokio::spawn(async move { commit(&db, &a, &p, items, note.as_deref()).await }).await.map_err(anyhow::Error::from)??;
        Ok(Json(files))
    }

    async fn hw_get(State(st): State<Shared>, headers: HeaderMap, P((id, vid, fid)): P<(i64, i64, i64)>) -> std::result::Result<Response, ApiError> {
        download(&st, &headers, Kind::Hw, id, vid, fid).await
    }
    async fn fw_get(State(st): State<Shared>, headers: HeaderMap, P((id, rid, fid)): P<(i64, i64, i64)>) -> std::result::Result<Response, ApiError> {
        download(&st, &headers, Kind::Fw, id, rid, fid).await
    }

    /// `Content-Disposition: attachment` with an ASCII fallback and the UTF-8 name.
    pub fn disposition(name: &str) -> String {
        let ascii: String = name.chars().map(|c| if c.is_ascii_graphic() && c != '"' && c != '\\' && c != '%' || c == ' ' { c } else { '_' }).collect();
        let enc = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC);
        format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{enc}")
    }

    fn security_headers(r: &mut Response) {
        let h = r.headers_mut();
        h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
        h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
        h.insert(header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'".parse().unwrap());
        h.insert(header::CACHE_CONTROL, "private, no-cache".parse().unwrap());
    }

    async fn download(st: &Shared, headers: &HeaderMap, kind: Kind, id: i64, rid: i64, fid: i64) -> std::result::Result<Response, ApiError> {
        let t = resolve(&st.db, kind, id, rid).await?;
        let (f, path) = locate(&st.db, &st.files, &t, fid).await?;
        let etag = format!("\"{}\"", f.sha256);
        let matches = headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(',').any(|e| e.trim().trim_start_matches("W/") == etag || e.trim() == "*"));
        if matches {
            let mut r = StatusCode::NOT_MODIFIED.into_response();
            r.headers_mut().insert(header::ETAG, etag.parse().map_err(anyhow::Error::from)?);
            security_headers(&mut r);
            return Ok(r);
        }
        let file = tokio::fs::File::open(&path).await?;
        let body = Body::from_stream(tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024));
        let mut r = Response::new(body);
        {
            let h = r.headers_mut();
            h.insert(header::CONTENT_TYPE, served_mime(&f.mime).parse().unwrap_or(header::HeaderValue::from_static("application/octet-stream")));
            h.insert(header::CONTENT_LENGTH, f.size.into());
            h.insert(header::CONTENT_DISPOSITION, disposition(&f.name).parse().map_err(anyhow::Error::from)?);
            h.insert(header::ETAG, etag.parse().map_err(anyhow::Error::from)?);
            h.insert("x-elager-sha256", f.sha256.parse().map_err(anyhow::Error::from)?);
        }
        security_headers(&mut r);
        Ok(r)
    }

    /// `?sha256=…`: the checksum of the file the caller means (recommended).
    #[derive(serde::Deserialize)]
    struct DelQ {
        sha256: Option<String>,
    }

    async fn hw_delete(State(st): State<Shared>, access: Access, User(a): User, P((id, vid, fid)): P<(i64, i64, i64)>, Query(q): Query<DelQ>) -> R<ReleaseFile> {
        delete_h(&st, &access, &a, Kind::Hw, id, vid, fid, q.sha256.as_deref()).await
    }
    async fn fw_delete(State(st): State<Shared>, access: Access, User(a): User, P((id, rid, fid)): P<(i64, i64, i64)>, Query(q): Query<DelQ>) -> R<ReleaseFile> {
        delete_h(&st, &access, &a, Kind::Fw, id, rid, fid, q.sha256.as_deref()).await
    }
    #[allow(clippy::too_many_arguments)]
    async fn delete_h(st: &Shared, access: &Access, a: &Actor, kind: Kind, id: i64, rid: i64, fid: i64, sha: Option<&str>) -> R<ReleaseFile> {
        server_tools_allowed(st, access, &[crate::auth::Right::Projekte])?;
        let t = resolve(&st.db, kind, id, rid).await?;
        Ok(Json(delete(&st.db, &st.files, a, &t, fid, sha).await?))
    }

    async fn hw_zip(State(st): State<Shared>, P((id, vid)): P<(i64, i64)>) -> std::result::Result<Response, ApiError> {
        zip_h(&st, Kind::Hw, id, vid).await
    }
    async fn fw_zip(State(st): State<Shared>, P((id, rid)): P<(i64, i64)>) -> std::result::Result<Response, ApiError> {
        zip_h(&st, Kind::Fw, id, rid).await
    }

    /// Hands what the ZIP writer (a blocking thread) writes to the response body
    /// in pieces of 64 KiB; a client that goes away stops the writer.
    struct ChanWriter {
        tx: tokio::sync::mpsc::Sender<std::io::Result<bytes::Bytes>>,
        buf: Vec<u8>,
    }

    impl ChanWriter {
        fn send(&mut self) -> std::io::Result<()> {
            if self.buf.is_empty() {
                return Ok(());
            }
            let chunk = bytes::Bytes::from(std::mem::replace(&mut self.buf, Vec::with_capacity(64 * 1024)));
            self.tx.blocking_send(Ok(chunk)).map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Client hat abgebrochen"))
        }
    }

    impl std::io::Write for ChanWriter {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.buf.extend_from_slice(b);
            if self.buf.len() >= 64 * 1024 {
                self.send()?;
            }
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.send()
        }
    }

    async fn zip_h(st: &Shared, kind: Kind, id: i64, rid: i64) -> std::result::Result<Response, ApiError> {
        let t = resolve(&st.db, kind, id, rid).await?;
        let files = list(&st.db, &t).await?;
        if files.is_empty() {
            return Err(DomainError::NotFound(format!("{} hat keine Dateien", t.label)).into());
        }
        // every file there with its size before the first byte goes out
        let mut entries = Vec::with_capacity(files.len());
        for f in &files {
            entries.push((f.name.clone(), locate(&st.db, &st.files, &t, f.id).await?.1));
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel::<std::io::Result<bytes::Bytes>>(8);
        let label = format!("Projekt #{id} {}", t.label);
        tokio::task::spawn_blocking(move || {
            let w = ChanWriter { tx: tx.clone(), buf: Vec::with_capacity(64 * 1024) };
            if let Err(e) = write_zip(w, &entries) {
                tracing::warn!("{label}: ZIP der Freigabe-Dateien abgebrochen: {e:#}");
                // the client sees a broken transfer, not a ZIP that only looks complete
                let _ = tx.blocking_send(Err(std::io::Error::other(e.to_string())));
            }
        });
        let stream = futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx));
        let mut r = Response::new(Body::from_stream(stream));
        {
            let h = r.headers_mut();
            h.insert(header::CONTENT_TYPE, header::HeaderValue::from_static("application/zip"));
            h.insert(header::CONTENT_DISPOSITION, disposition(&zip_name(&t)).parse().map_err(anyhow::Error::from)?);
        }
        security_headers(&mut r);
        Ok(r)
    }
}

#[cfg(test)]
#[path = "releasefiles_tests.rs"]
mod tests;
