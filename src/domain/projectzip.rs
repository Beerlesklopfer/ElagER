// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! A project folder from a ZIP ("Projektordner hochladen"): the archive of a KiCad
//! project folder is unpacked below the project root (`[Dateien] ProjektRoot`,
//! `--project-root`) and the project's folder (`projekt.Handbuch`) points to it, so
//! the file views, the BOM import and WebDAV work on it right away.
//!
//! The archive comes from a user and is treated as hostile: no entry may leave the
//! target folder (absolute paths, drive letters, `..`, backslashes, NUL), links and
//! special files are skipped, hidden entries (`.git`, `__MACOSX`) and settings or
//! database files too; sizes are capped as declared and as actually read (zip bombs).
//! Everything is unpacked into a hidden folder first and renamed into place at
//! the end, so a failed upload leaves nothing behind.

use super::{conflict, invalid, not_found, projects, Actor};
use crate::db::{Db, RowExt};
use crate::files::FileAccess;
use anyhow::Result;
use serde::Serialize;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

/// Largest ZIP accepted over REST (bytes).
pub const UPLOAD_MAX: u64 = 256 * 1024 * 1024;
/// Largest ZIP accepted over MCP (decoded base64, bytes): its base64 text must fit
/// into the 16 MiB body limit of `/mcp` together with the JSON-RPC envelope.
pub const MCP_MAX: usize = 11 * 1024 * 1024;
/// Largest sum of the unpacked files.
pub const TOTAL_MAX: u64 = 1024 * 1024 * 1024;
/// Most entries an archive may have (directories and skipped ones included).
pub const ENTRIES_MAX: usize = 20_000;
/// Highest compression ratio of one entry above [`RATIO_FROM`] bytes: KiCad files
/// compress well, but not by a factor of hundreds; zip bombs do.
const RATIO_MAX: u64 = 250;
const RATIO_FROM: u64 = 1024 * 1024;
/// Largest central directory read (bytes): 20 000 entries with long names fit easily.
const CD_MAX: u64 = 16 * 1024 * 1024;
/// Longest folder name (characters).
const NAME_MAX: usize = 100;
/// EleLa's `Handbuch` columns are VARCHAR(250).
const HANDBUCH_MAX: usize = 250;
/// Skipped entries named in the answer (the count is complete).
const SKIPPED_LISTED: usize = 50;

/// Uploads unpacked at the same time (REST streams the ZIP to disk inside the slot).
pub static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// Why the upload is unavailable, for the user.
pub fn not_configured(fa: &FileAccess) -> String {
    let base = "Projektordner-Ablage ist nicht eingerichtet: in der ElageR.ini unter [Dateien] ProjektRoot \
                (oder --project-root) einen Ordner innerhalb eines DocRoot eintragen und ElagER neu starten";
    match &fa.project_root_error {
        Some(e) => format!("{base} ({e})"),
        None => base.to_string(),
    }
}

/// Folder name from a project name: letters (umlauts too), digits and `-_ .`;
/// everything else becomes `_`. No leading dot, at most 100 characters.
pub fn folder_name(raw: &str) -> Option<String> {
    let mapped: String = raw.trim().chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.') { c } else { '_' }).collect();
    let cut: String = mapped.trim_start_matches(['.', ' ']).chars().take(NAME_MAX).collect();
    // Windows drops trailing dots and spaces: a share must show the same name
    let name = cut.trim_end_matches(['.', ' ']).to_string();
    if name.is_empty() || name.chars().all(|c| c == '_') {
        return None;
    }
    let upper = name.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = |p: &str| upper.strip_prefix(p).is_some_and(|d| d.len() == 1 && d.bytes().all(|b| b.is_ascii_digit()));
    if matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        return Some(format!("_{name}"));
    }
    Some(name)
}

#[derive(Debug, Serialize)]
pub struct Extracted {
    /// Final folder on the server.
    pub folder: String,
    /// Files written.
    pub files: u64,
    /// Bytes written.
    pub bytes: u64,
    /// Entries left out (hidden, links, settings files), the first few by name.
    pub skipped: Vec<String>,
    pub skipped_count: u64,
}

#[derive(Debug, Serialize)]
pub struct Stored {
    /// The project as it is now (folder set).
    pub project: projects::ProjectDetail,
    /// What was unpacked.
    pub extracted: Extracted,
    /// The value stored in `projekt.Handbuch`.
    pub handbuch: String,
}

#[derive(Debug, Default, Clone)]
pub struct Options {
    /// Folder name below the project root (default: from the project name).
    pub name: Option<String>,
    /// The project already has a folder with content: link the new one anyway
    /// (the old folder stays untouched).
    pub replace_link: bool,
    /// The logged-in ElagER user uploading (None: token or this computer, no
    /// user): a project folder locked by anyone else refuses the upload.
    pub writer: Option<String>,
}

/// Refuses the upload while someone other than `writer` holds the lock of the
/// project's current folder or of the folder the ZIP would be unpacked into
/// (`target`, when known) – see [`super::folderlocks`].
pub async fn check_locks(db: &Db, fa: &FileAccess, id: i64, target: Option<&Path>, writer: Option<&str>) -> Result<()> {
    use super::folderlocks as fl;
    if fa.dav_writable.is_empty() || !fl::available(&*db.schema().await) {
        return Ok(());
    }
    fl::check_project(db, fa, id, writer).await?;
    if let Some(t) = target {
        // where it really lands (an existing empty folder may be a symlink)
        let t = t.to_path_buf();
        let real = tokio::task::spawn_blocking(move || std::fs::canonicalize(&t).unwrap_or(t)).await?;
        fl::check_write(db, fa, &fl::keys(fa, &real), writer).await?;
    }
    Ok(())
}

/// Checks that can run before the archive is read: configured, writable, the
/// project exists and is editable. With `replace_link` None the existing-folder
/// check is left for later (its flag is not known yet).
pub async fn precheck(db: &Db, fa: &FileAccess, id: i64, replace_link: Option<bool>) -> Result<(PathBuf, crate::db::Row)> {
    let root = fa.project_root.clone().ok_or_else(|| conflict(not_configured(fa)))?;
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – es wird nichts abgelegt"));
    }
    let p = crate::db::crud::get(db, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if let Some(orig) = p.int("id_id_version") {
        return Err(conflict(format!("Projekt #{id} ist ein älterer Versionsstand von Projekt #{orig} und kann nicht geändert werden")));
    }
    if super::projects::trashed(db, &p).await? {
        return Err(super::projects::in_trash(id, p.text("bezeichnung")));
    }
    if let Some(f) = super::revisions::frozen(db, &p).await? {
        return Err(conflict(format!(
            "Projekt ist als Version {} eingefroren – erst „Neue Revision beginnen“, dann den Projektordner hochladen oder anlegen",
            f.label
        )));
    }
    if replace_link == Some(false) {
        // any stored folder counts, even one that cannot be resolved here
        if let Some(h) = p.text("handbuch").filter(|h| !h.trim().is_empty()) {
            // an empty folder directly below the project root (the default folder of a
            // new project) holds nothing to replace
            let ph = projects::placeholders(db).await?;
            if empty_root_folder(fa, &ph, &h) {
                return Ok((root, p));
            }
            return Err(conflict(format!(
                "Das Projekt hat schon einen Projektordner ({h}). Mit „Verknüpfung ersetzen“ (replace_link) \
                 zeigt es auf den neuen Ordner; der alte bleibt unverändert liegen"
            )));
        }
    }
    Ok((root, p))
}

/// Where the ZIP of one upload comes from.
pub enum Source {
    /// A file in the project root (REST); removed when the job ends.
    File(PathBuf),
    /// Decoded bytes (MCP).
    Bytes(Vec<u8>),
}

/// Removes the uploaded ZIP when the job ends, whatever happened.
struct ZipFileGuard(Option<PathBuf>);

impl Drop for ZipFileGuard {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Runs [`store`] as a task of its own that holds the upload slot and the ZIP:
/// a caller that goes away (client disconnect) does not stop it halfway, so
/// unpacking and linking finish (or are cleaned up) and the slot stays taken
/// until then.
pub async fn store_detached(
    db: Db,
    fa: FileAccess,
    actor: Actor,
    id: i64,
    src: Source,
    opts: Options,
    slot: tokio::sync::SemaphorePermit<'static>,
) -> Result<Stored> {
    let job = tokio::spawn(async move {
        let _slot = slot;
        match src {
            Source::File(path) => {
                let _guard = ZipFileGuard(Some(path.clone()));
                let zip = std::fs::File::open(&path)?;
                store(&db, &fa, &actor, id, zip, &opts).await
            }
            Source::Bytes(b) => store(&db, &fa, &actor, id, std::io::Cursor::new(b), &opts).await,
        }
    });
    job.await?
}

/// Unpacks `zip` into a new folder below the project root and makes it the
/// project's folder. Callers hold a [`SLOTS`] permit; use [`store_detached`]
/// where the caller may be cancelled.
pub async fn store<R: Read + Seek + Send + 'static>(db: &Db, fa: &FileAccess, actor: &Actor, id: i64, zip: R, opts: &Options) -> Result<Stored> {
    let (root, p) = precheck(db, fa, id, Some(opts.replace_link)).await?;
    let raw = opts.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).or_else(|| p.text("bezeichnung")).unwrap_or_default();
    let name = folder_name(&raw).ok_or_else(|| invalid(format!("„{raw}“ ergibt keinen gültigen Ordnernamen – einen Namen angeben")))?;
    let dir = root.join(&name);
    // the project's folder and the target are not locked by someone else
    check_locks(db, fa, id, Some(&dir), opts.writer.as_deref()).await?;
    // before anything is unpacked: the value fits EleLa's column, no other project links it
    let ph = projects::placeholders(db).await?;
    let value = handbuch_value(fa, &ph, &dir);
    check_length(&value)?;
    if let Some(other) = linked_elsewhere(db, fa, &ph, id, &dir).await? {
        return Err(conflict(format!(
            "Projekt {other} verweist schon auf den Ordner „{name}“ – einen anderen Namen wählen"
        )));
    }
    let (root2, name2) = (root.clone(), name.clone());
    let extracted = tokio::task::spawn_blocking(move || extract(zip, &root2, &name2)).await??;
    let handbuch = link(db, fa, actor, id, &dir).await?;
    let project = projects::detail(db, id).await?;
    Ok(Stored { project, extracted, handbuch })
}

/// Whether the stored folder `h` is an existing, empty folder directly below the
/// project root (the default folder of a new project, nothing unpacked yet). An
/// empty folder elsewhere (an unmounted share's mount point) does not count.
pub fn empty_root_folder(fa: &FileAccess, ph: &crate::files::Placeholders, h: &str) -> bool {
    let Some(root) = fa.project_root.as_deref() else { return false };
    let Some(t) = fa.translate(h, ph) else { return false };
    let Ok(c) = std::fs::canonicalize(&t) else { return false };
    c.parent().is_some_and(|p| same_path(p, root)) && c.is_dir() && empty_dir(&c)
}

/// Same path, as text (no file system access: the folder may not exist yet).
/// Windows' verbatim prefix (`\\?\`, from canonicalize) does not count.
fn same_path(a: &Path, b: &Path) -> bool {
    let t = |p: &Path| crate::files::plain(p).replace('\\', "/").trim_end_matches('/').to_string();
    if cfg!(windows) {
        t(a).eq_ignore_ascii_case(&t(b))
    } else {
        t(a) == t(b)
    }
}

/// The value stored for folder `dir`: EleLa's form (`\\PDC\…` via PathMap,
/// `($P)\…`) where it leads back to the same folder, else the local path.
fn handbuch_value(fa: &FileAccess, ph: &crate::files::Placeholders, dir: &Path) -> String {
    let local = dir.to_string_lossy().into_owned();
    fa.stored(&local, ph).filter(|s| fa.translate(s, ph).is_some_and(|t| same_path(&t, dir))).unwrap_or(local)
}

fn check_length(value: &str) -> Result<()> {
    if value.chars().count() > HANDBUCH_MAX {
        return Err(invalid(format!(
            "Pfad zu lang für EleLa ({} von höchstens {HANDBUCH_MAX} Zeichen): {value} – kürzeren Ordnernamen wählen",
            value.chars().count()
        )));
    }
    Ok(())
}

/// Another project whose folder is `dir` (in any stored form), as „Name“ (#id).
async fn linked_elsewhere(db: &Db, fa: &FileAccess, ph: &crate::files::Placeholders, id: i64, dir: &Path) -> Result<Option<String>> {
    let rows = db
        .query(
            &format!(
                "SELECT p.ID, p.Bezeichnung, p.Handbuch, CASE WHEN 1 = 1{} THEN 0 ELSE 1 END AS papierkorb FROM projekt p \
                 WHERE p.Handbuch IS NOT NULL AND p.Handbuch <> '' AND p.ID <> ?",
                projects::not_trashed(&*db.schema().await, "p")
            ),
            &[crate::db::Value::Int(id)],
        )
        .await?;
    Ok(rows.iter().find_map(|r| {
        let h = r.text("handbuch")?;
        let t = fa.translate(&h, ph)?;
        // a project in the trash still owns its folder name: restoring brings the folder back there
        let trash = if r.int("papierkorb").unwrap_or(0) != 0 { " im Papierkorb" } else { "" };
        same_path(&t, dir).then(|| format!("„{}“ (#{}{trash})", r.text("bezeichnung").unwrap_or_default(), r.int("id").unwrap_or(0)))
    }))
}

/// Sets the project's folder to `dir`; when that fails the folder is removed again
/// (it was created by this upload).
pub async fn link(db: &Db, fa: &FileAccess, actor: &Actor, id: i64, dir: &Path) -> Result<String> {
    let r = set_folder(db, fa, actor, id, dir).await;
    if r.is_err() {
        let d = dir.to_path_buf();
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(d)).await;
    }
    r
}

/// Stores `dir` as the project's folder (EleLa's form where possible).
async fn set_folder(db: &Db, fa: &FileAccess, actor: &Actor, id: i64, dir: &Path) -> Result<String> {
    let ph = projects::placeholders(db).await?;
    let stored = handbuch_value(fa, &ph, dir);
    check_length(&stored)?;
    projects::update(db, actor, id, crate::data! {"handbuch" => stored.clone()}).await?;
    Ok(stored)
}

/// Message for a folder name already taken below the project root.
fn default_exists_message(folder: &str) -> anyhow::Error {
    conflict(format!(
        "In der Projektordner-Ablage (ProjektRoot) gibt es schon einen Ordner „{folder}“ – \
         den Projektordner von Hand eintragen oder das Projekt anders benennen"
    ))
}

/// The folder [`create_default_folder`] would create, with its checks and nothing
/// created: project root configured, a valid folder name, no file or folder of that
/// name yet, the value fits EleLa's column, no other project owns the name (also one
/// in the trash: restoring brings the folder back there).
pub async fn default_folder_target(db: &Db, fa: &FileAccess, id: i64, name: &str) -> Result<PathBuf> {
    let root = fa.project_root.clone().ok_or_else(|| conflict(not_configured(fa)))?;
    let folder = folder_name(name).ok_or_else(|| invalid(format!("„{name}“ ergibt keinen gültigen Ordnernamen")))?;
    let dir = root.join(&folder);
    if dir.symlink_metadata().is_ok() {
        return Err(default_exists_message(&folder));
    }
    let ph = projects::placeholders(db).await?;
    check_length(&handbuch_value(fa, &ph, &dir))?;
    if let Some(other) = linked_elsewhere(db, fa, &ph, id, &dir).await? {
        return Err(conflict(format!("Der Ordner „{folder}“ gehört schon zu Projekt {other}")));
    }
    Ok(dir)
}

/// "Projektordner anlegen" for an existing project (created before projects got a
/// default folder): the checks of the ZIP upload (configured, writable, current
/// version, not in the trash, not frozen), no folder stored yet and a top-level
/// project (sub-projects and devices get none). Returns the project row.
pub async fn later_folder_check(db: &Db, fa: &FileAccess, id: i64) -> Result<crate::db::Row> {
    let (_, p) = precheck(db, fa, id, None).await?;
    if let Some(h) = p.text("handbuch").filter(|h| !h.trim().is_empty()) {
        return Err(conflict(format!("Das Projekt hat schon einen Projektordner ({h})")));
    }
    if p.int("id_id").unwrap_or(0) != 0 {
        return Err(conflict("Unterprojekte und Geräte bekommen keinen eigenen Projektordner – nur Projekte der obersten Ebene"));
    }
    Ok(p)
}

/// The folder "Projektordner anlegen" would create for project `id` (preview, nothing
/// created), with all checks of [`create_later_folder`].
pub async fn later_folder_plan(db: &Db, fa: &FileAccess, id: i64) -> Result<PathBuf> {
    let p = later_folder_check(db, fa, id).await?;
    default_folder_target(db, fa, id, &p.text("bezeichnung").unwrap_or_default()).await
}

/// "Projektordner anlegen": the default folder for an existing project, with the
/// same rules as at creation ([`create_default_folder`]). Returns the stored folder.
pub async fn create_later_folder(db: &Db, fa: &FileAccess, actor: &Actor, id: i64) -> Result<String> {
    let p = later_folder_check(db, fa, id).await?;
    create_default_folder(db, fa, actor, id, &p.text("bezeichnung").unwrap_or_default()).await
}

/// A new, empty folder below the project root, named after the project, linked as
/// the project's folder. For a project created without a folder: an existing folder
/// of that name is never taken over.
pub async fn create_default_folder(db: &Db, fa: &FileAccess, actor: &Actor, id: i64, name: &str) -> Result<String> {
    let dir = default_folder_target(db, fa, id, name).await?;
    let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let d = dir.clone();
    let made = tokio::task::spawn_blocking(move || {
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o750);
        b.create(&d)?;
        // the mode above is reduced by the umask: set it as the other project folders
        #[cfg(unix)]
        std::fs::set_permissions(&d, std::os::unix::fs::PermissionsExt::from_mode(0o750))?;
        Ok::<_, std::io::Error>(())
    })
    .await?;
    match made {
        Ok(()) => {}
        // created by someone else in the meantime: not ours to take over
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(default_exists_message(&folder)),
        Err(e) => {
            // only our own empty folder goes again, never anything inside it
            let d = dir.clone();
            let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir(d)).await;
            return Err(e.into());
        }
    }
    // a folder stored in the meantime (ZIP upload, by hand) is never overwritten:
    // read again right before linking (for an existing project the window is open)
    let r = match crate::db::crud::get(db, "projekt", id).await {
        Ok(Some(p)) if p.text("handbuch").is_some_and(|h| !h.trim().is_empty()) => {
            Err(conflict(format!("Das Projekt hat inzwischen einen Projektordner ({})", p.text("handbuch").unwrap_or_default())))
        }
        _ => set_folder(db, fa, actor, id, &dir).await,
    };
    if r.is_err() {
        // remove_dir fails on a folder someone filled in the meantime: it stays
        let d = dir.clone();
        let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir(d)).await;
    }
    r
}

/// After a project was created: the default folder below the project root for a
/// top-level project without a folder. Sub-projects and devices (with a parent) get
/// none, nor does anything happen without a project root (no note). A failure is a
/// note for the caller, never an error: the project exists.
pub async fn default_folder_note(db: &Db, fa: &FileAccess, actor: &Actor, id: i64) -> Option<String> {
    fa.project_root.as_ref()?;
    let r = async {
        let p = crate::db::crud::get(db, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
        let has_folder = p.text("handbuch").is_some_and(|h| !h.trim().is_empty());
        if has_folder || p.int("id_id").unwrap_or(0) != 0 {
            return Ok(());
        }
        create_default_folder(db, fa, actor, id, &p.text("bezeichnung").unwrap_or_default()).await.map(|_| ())
    }
    .await;
    r.err().map(|e: anyhow::Error| format!("Projekt angelegt, Projektordner nicht angelegt: {e}"))
}

/// Reads the end-of-central-directory records (classic and Zip64) from the file's
/// tail and refuses archives that announce more entries than allowed or a huge
/// central directory, before the zip crate allocates and parses it.
fn check_directory<R: Read + Seek>(r: &mut R, entries_max: usize) -> Result<()> {
    use std::io::SeekFrom;
    let unreadable = || invalid("Keine lesbare ZIP-Datei (Verzeichnisende fehlt)");
    let len = r.seek(SeekFrom::End(0))?;
    let tail_len = len.min(22 + 65_535 + 20);
    r.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    r.read_exact(&mut tail)?;
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as u64;
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as u64;
    let u64_at = |b: &[u8], i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let too_many = |n: u64| invalid(format!("Das ZIP kündigt {n} Einträge an – höchstens {entries_max} sind erlaubt"));
    let too_big = || invalid(format!("Das Inhaltsverzeichnis des ZIP ist größer als {} MiB", CD_MAX >> 20));
    let mut found = false;
    // every candidate counts: the zip crate may settle on any of them
    for i in (0..tail.len().saturating_sub(21)).rev() {
        if tail[i..i + 4] != [0x50, 0x4b, 0x05, 0x06] {
            continue;
        }
        found = true;
        let (entries, cd_size) = (u16_at(&tail, i + 10).max(u16_at(&tail, i + 8)), u32_at(&tail, i + 12));
        if entries != 0xFFFF && entries as usize > entries_max {
            return Err(too_many(entries));
        }
        if cd_size != 0xFFFF_FFFF && cd_size > CD_MAX {
            return Err(too_big());
        }
        // Zip64: the locator sits right before the classic record
        let tail_start = len - tail_len;
        let Some(loc) = i.checked_sub(20) else { continue };
        if tail[loc..loc + 4] != [0x50, 0x4b, 0x06, 0x07] {
            if entries == 0xFFFF {
                return Err(too_many(entries));
            }
            continue;
        }
        let at = u64_at(&tail, loc + 8);
        if at + 56 > tail_start + loc as u64 {
            return Err(unreadable());
        }
        let mut rec = [0u8; 56];
        r.seek(SeekFrom::Start(at))?;
        r.read_exact(&mut rec)?;
        if rec[0..4] != [0x50, 0x4b, 0x06, 0x06] {
            return Err(unreadable());
        }
        let (n64, size64) = (u64_at(&rec, 24).max(u64_at(&rec, 32)), u64_at(&rec, 40));
        if n64 > entries_max as u64 {
            return Err(too_many(n64));
        }
        if size64 > CD_MAX {
            return Err(too_big());
        }
    }
    if !found {
        return Err(unreadable());
    }
    r.seek(SeekFrom::Start(0))?;
    Ok(())
}

/// What to do with one archive entry.
#[derive(Debug, PartialEq)]
enum Entry {
    Keep(Vec<String>),
    Skip,
}

/// Path components of an entry name, or why it is refused. Backslashes count as
/// separators (archives made on Windows), so `..\x` is caught like `../x`.
fn entry_path(name: &str) -> std::result::Result<Entry, String> {
    if name.contains('\0') || name.chars().any(char::is_control) {
        return Err("Steuerzeichen im Namen".into());
    }
    let n = name.replace('\\', "/");
    if n.starts_with('/') {
        return Err("absoluter Pfad".into());
    }
    let mut out = Vec::new();
    let mut hidden = false;
    for c in n.split('/') {
        match c {
            "" | "." => continue,
            ".." => return Err("„..“ im Pfad".into()),
            _ if c.contains(':') => return Err("Laufwerksbuchstabe oder „:“ im Namen".into()),
            _ if c.starts_with('.') || c.eq_ignore_ascii_case("__MACOSX") => hidden = true,
            _ => {}
        }
        out.push(c.to_string());
    }
    if hidden || out.is_empty() {
        return Ok(Entry::Skip);
    }
    Ok(Entry::Keep(out))
}

struct Item {
    index: usize,
    parts: Vec<String>,
    dir: bool,
    size: u64,
}

/// Removes the temporary folder unless the upload went through.
struct TempDir(Option<PathBuf>);

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Some(d) = self.0.take() {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

fn mkdir(p: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o750);
    b.create(p)
}

fn new_file(p: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o640);
    o.open(p)
}

fn sync_dir(p: &Path) {
    #[cfg(unix)]
    if let Ok(f) = std::fs::File::open(p) {
        let _ = f.sync_all();
    }
    #[cfg(not(unix))]
    let _ = p;
}

/// Short, printable form of an entry name for messages.
fn shown(name: &str) -> String {
    let s: String = name.escape_debug().collect();
    if s.chars().count() > 120 {
        format!("{}…", s.chars().take(120).collect::<String>())
    } else {
        s
    }
}

fn empty_dir(p: &Path) -> bool {
    std::fs::read_dir(p).is_ok_and(|mut r| r.next().is_none())
}

fn exists_message(name: &str) -> anyhow::Error {
    conflict(format!(
        "Den Ordner „{name}“ gibt es in der Projektordner-Ablage schon. Einen anderen Namen wählen – \
         ein vorhandener Projektordner wird über WebDAV aktualisiert, nicht per ZIP überschrieben"
    ))
}

/// Caps of one upload (smaller ones in tests).
#[derive(Clone, Copy)]
struct Limits {
    total: u64,
    entries: usize,
}

/// Unpacks the archive into `root/name` (which must not exist or be empty).
pub fn extract<R: Read + Seek>(zip: R, root: &Path, name: &str) -> Result<Extracted> {
    extract_limited(zip, root, name, Limits { total: TOTAL_MAX, entries: ENTRIES_MAX })
}

fn too_big(lim: Limits) -> anyhow::Error {
    if lim.total >= 1 << 30 {
        invalid(format!("Entpackt wäre das ZIP größer als {} GiB", lim.total >> 30))
    } else {
        invalid(format!("Entpackt wäre das ZIP größer als {} Bytes", lim.total))
    }
}

fn extract_limited<R: Read + Seek>(mut zip: R, root: &Path, name: &str, lim: Limits) -> Result<Extracted> {
    let target = root.join(name);
    if target.symlink_metadata().is_ok() && !(target.is_dir() && empty_dir(&target)) {
        return Err(exists_message(name));
    }
    check_directory(&mut zip, lim.entries)?;
    let mut ar = zip::ZipArchive::new(zip).map_err(|e| invalid(format!("Keine lesbare ZIP-Datei: {e}")))?;
    if ar.len() > lim.entries {
        return Err(invalid(format!("Das ZIP hat {} Einträge – höchstens {} sind erlaubt", ar.len(), lim.entries)));
    }
    // 1. plan from the central directory: refuse unsafe names, skip what is not wanted
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    let mut skipped_count = 0u64;
    let mut declared = 0u64;
    for i in 0..ar.len() {
        let f = ar.by_index_raw(i).map_err(|e| invalid(format!("ZIP-Eintrag {i} nicht lesbar: {e}")))?;
        let raw = f.name().map_err(|e| invalid(format!("ZIP-Eintrag {i}: Name nicht lesbar: {e}")))?.into_owned();
        let parts = match entry_path(&raw) {
            Err(why) => return Err(invalid(format!("Unsicherer Eintrag im ZIP abgelehnt ({why}): {}", shown(&raw)))),
            Ok(Entry::Skip) => None,
            Ok(Entry::Keep(p)) => Some(p),
        };
        let kind = f.unix_mode().map(|m| m & 0o170_000).unwrap_or(0);
        let dir = f.is_dir() || kind == 0o040_000;
        let special = f.is_symlink() || !matches!(kind, 0 | 0o100_000 | 0o040_000);
        let sensitive = !dir && parts.as_ref().and_then(|p| p.last()).is_some_and(|n| crate::files::sensitive_name(n));
        let Some(parts) = parts.filter(|_| !special && !sensitive) else {
            skipped_count += 1;
            if skipped.len() < SKIPPED_LISTED {
                skipped.push(shown(&raw));
            }
            continue;
        };
        if f.encrypted() {
            return Err(invalid(format!("Verschlüsselte ZIP-Einträge werden nicht entpackt: {}", shown(&raw))));
        }
        let size = if dir { 0 } else { f.size() };
        if size > RATIO_FROM && size / f.compressed_size().max(1) > RATIO_MAX {
            return Err(invalid(format!("Verdächtig stark gepackter Eintrag (ZIP-Bombe?): {}", shown(&raw))));
        }
        declared = declared.saturating_add(size);
        if declared > lim.total {
            return Err(too_big(lim));
        }
        items.push(Item { index: i, parts, dir, size });
    }
    // 2. one folder around everything (the usual "zip the folder"): its content is the project
    if let Some(top) = items.first().map(|it| it.parts[0].clone()) {
        if items.iter().all(|it| it.parts[0] == top && (it.dir || it.parts.len() > 1)) {
            for it in &mut items {
                it.parts.remove(0);
            }
            items.retain(|it| !it.parts.is_empty());
        }
    }
    if !items.iter().any(|it| !it.dir) {
        return Err(invalid("Das ZIP enthält keine Dateien, die entpackt würden"));
    }
    // 3. unpack into a hidden folder next to the target (never served, same file system)
    let tmp = root.join(format!(".upload-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&tmp)?;
    let mut guard = TempDir(Some(tmp.clone()));
    #[cfg(unix)]
    std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o750))?;
    let (mut files, mut bytes) = (0u64, 0u64);
    for it in &items {
        let rel: PathBuf = it.parts.iter().collect();
        let path = tmp.join(&rel);
        let fail = |e: std::io::Error| invalid(format!("ZIP-Eintrag {} lässt sich nicht anlegen: {e}", shown(&rel.to_string_lossy())));
        if it.dir {
            mkdir(&path).map_err(fail)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            mkdir(parent).map_err(fail)?;
        }
        let mut entry = ar.by_index(it.index).map_err(|e| invalid(format!("ZIP-Eintrag {} nicht lesbar: {e}", shown(&rel.to_string_lossy()))))?;
        let mut out = new_file(&path).map_err(fail)?;
        // never more than declared: a lying header stops here, not at the disk's end
        let n = std::io::copy(&mut (&mut entry).take(it.size + 1), &mut out)
            .map_err(|e| invalid(format!("ZIP-Eintrag {} beschädigt: {e}", shown(&rel.to_string_lossy()))))?;
        if n != it.size {
            return Err(invalid(format!("ZIP-Eintrag {}: Größe stimmt nicht mit der Angabe überein", shown(&rel.to_string_lossy()))));
        }
        bytes += n;
        if bytes > lim.total {
            return Err(too_big(lim));
        }
        out.flush()?;
        out.sync_all()?;
        files += 1;
    }
    sync_dir(&tmp);
    // 4. into place in one step; an empty folder of that name may be replaced
    if target.is_dir() && empty_dir(&target) {
        let _ = std::fs::remove_dir(&target);
    }
    if target.symlink_metadata().is_ok() {
        return Err(exists_message(name));
    }
    std::fs::rename(&tmp, &target).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::DirectoryNotEmpty => exists_message(name),
        _ => anyhow::Error::new(e).context(format!("Ordner {} nicht anlegbar", target.display())),
    })?;
    guard.0 = None;
    sync_dir(root);
    Ok(Extracted { folder: target.display().to_string(), files, bytes, skipped, skipped_count })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;

    /// A ZIP from (name, content) pairs; a name ending in '/' is a folder.
    pub(crate) fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zw = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (n, data) in entries {
            if let Some(d) = n.strip_suffix('/') {
                zw.add_directory(d, opts).unwrap();
            } else {
                zw.start_file(*n, opts).unwrap();
                zw.write_all(data).unwrap();
            }
        }
        zw.finish().unwrap().into_inner()
    }

    fn root() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let r = d.path().join("projekte");
        std::fs::create_dir(&r).unwrap();
        (d, r)
    }

    /// Nothing but the target appeared in the root (no temp folder left over).
    fn only(root: &Path, names: &[&str]) {
        let mut got: Vec<String> = std::fs::read_dir(root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        got.sort();
        assert_eq!(got, names);
    }

    #[test]
    fn names() {
        assert_eq!(folder_name("MCP230-232 Rev. A").as_deref(), Some("MCP230-232 Rev. A"));
        assert_eq!(folder_name("Gerät/Ü: x*y").as_deref(), Some("Gerät_Ü_ x_y"));
        assert_eq!(folder_name("..versteckt").as_deref(), Some("versteckt"));
        assert_eq!(folder_name(" . "), None);
        assert_eq!(folder_name("///"), None);
        assert_eq!(folder_name("con").as_deref(), Some("_con"));
        assert_eq!(folder_name(&"x".repeat(300)).unwrap().chars().count(), 100);
        assert_eq!(folder_name("../../etc").as_deref(), Some("_.._etc"));
    }

    #[test]
    fn entry_names() {
        for bad in ["../x", "/abs", "C:\\x", "C:/x", "a/../../x", "a\\..\\..\\x", "\\\\srv\\x", "a\0b", "x/y:z"] {
            assert!(entry_path(bad).is_err(), "{bad}");
        }
        for hidden in [".git/config", ".local/share/x", "__MACOSX/._a", "proj/.git/HEAD", "./", ""] {
            assert_eq!(entry_path(hidden).unwrap(), Entry::Skip, "{hidden}");
        }
        assert_eq!(entry_path("p/a.kicad_sch").unwrap(), Entry::Keep(vec!["p".into(), "a.kicad_sch".into()]));
        assert_eq!(entry_path("p\\sub\\b.txt").unwrap(), Entry::Keep(vec!["p".into(), "sub".into(), "b.txt".into()]));
    }

    #[test]
    fn zip_slip_refused_and_nothing_left() {
        for bad in ["../x", "/abs", "C:\\x", "a/../../x"] {
            let (_d, r) = root();
            let z = make_zip(&[("ok.txt", b"1"), (bad, b"boese")]);
            let e = extract(Cursor::new(z), &r, "P").unwrap_err().to_string();
            assert!(e.contains("Unsicherer Eintrag"), "{bad}: {e}");
            only(&r, &[]);
            assert!(!_d.path().join("x").exists() && !_d.path().join("abs").exists());
        }
    }

    #[test]
    fn strips_top_folder_and_skips_hidden_and_settings() {
        let (_d, r) = root();
        let z = make_zip(&[
            ("Board/", b""),
            ("Board/Board.kicad_pro", b"{}"),
            ("Board/Board.kicad_sch", b"(kicad_sch)"),
            ("Board/lib/fp.pretty/", b""),
            ("Board/.git/config", b"[core]"),
            ("Board/.local/share/x", b"x"),
            ("__MACOSX/Board/._Board.kicad_pro", b"x"),
            ("Board/EleLa.ini", b"Passwort=x"),
            ("Board/teile.sqlite", b"x"),
        ]);
        let ex = extract(Cursor::new(z), &r, "Board").unwrap();
        assert_eq!((ex.files, ex.bytes), (2, 13));
        assert_eq!(ex.skipped_count, 5, "{:?}", ex.skipped);
        let t = r.join("Board");
        assert!(t.join("Board.kicad_pro").is_file() && t.join("Board.kicad_sch").is_file());
        assert!(t.join("lib/fp.pretty").is_dir());
        assert!(!t.join("Board").exists(), "top folder stripped");
        assert!(!t.join(".git").exists() && !t.join(".local").exists() && !t.join("EleLa.ini").exists());
        only(&r, &["Board"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(t.join("Board.kicad_pro")).unwrap().permissions().mode();
            assert_eq!(m & 0o7027, 0, "no setuid, nothing for others: {m:o}");
        }
        // a second upload of the same name is refused, the first one stays
        let z = make_zip(&[("a.txt", b"neu")]);
        let e = extract(Cursor::new(z), &r, "Board").unwrap_err();
        assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::Conflict(_))), "{e}");
        assert!(e.to_string().contains("WebDAV"));
        assert_eq!(std::fs::read(t.join("Board.kicad_pro")).unwrap(), b"{}");
        only(&r, &["Board"]);
        // an empty folder of that name is taken
        std::fs::create_dir(r.join("Leer")).unwrap();
        extract(Cursor::new(make_zip(&[("a.txt", b"1")])), &r, "Leer").unwrap();
        assert!(r.join("Leer/a.txt").is_file());
        // files at the top: nothing is stripped
        let ex = extract(Cursor::new(make_zip(&[("a/x.txt", b"1"), ("b.txt", b"2")])), &r, "Flach").unwrap();
        assert_eq!(ex.files, 2);
        assert!(r.join("Flach/a/x.txt").is_file() && r.join("Flach/b.txt").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_skipped() {
        let (_d, r) = root();
        let mut zw = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = SimpleFileOptions::default();
        zw.add_symlink("p/link", "/etc/passwd", opts).unwrap();
        zw.start_file("p/a.txt", opts).unwrap();
        zw.write_all(b"a").unwrap();
        let z = zw.finish().unwrap().into_inner();
        let ex = extract(Cursor::new(z), &r, "P").unwrap();
        assert_eq!((ex.files, ex.skipped_count), (1, 1));
        assert!(r.join("P/a.txt").is_file());
        assert!(r.join("P/link").symlink_metadata().is_err());
    }

    #[test]
    fn bombs_and_limits() {
        // 20 MiB of zeros pack to a few KiB: ratio refused
        let (_d, r) = root();
        let zeros = vec![0u8; 20 * 1024 * 1024];
        let z = make_zip(&[("p/zero.bin", &zeros)]);
        let e = extract(Cursor::new(z), &r, "P").unwrap_err().to_string();
        assert!(e.contains("ZIP-Bombe"), "{e}");
        only(&r, &[]);
        // too many entries
        let names: Vec<String> = (0..=ENTRIES_MAX).map(|i| format!("p/{i}.txt")).collect();
        let entries: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), b"" as &[u8])).collect();
        let z = make_zip(&entries);
        let e = extract(Cursor::new(z), &r, "P").unwrap_err().to_string();
        assert!(e.contains("Einträge"), "{e}");
        only(&r, &[]);
        // declared total above the cap (small cap here; 1 GiB in use)
        let lim = Limits { total: 1000, entries: ENTRIES_MAX };
        let z = make_zip(&[("p/a.txt", &[b'a'; 600]), ("p/b.txt", &[b'b'; 600])]);
        let e = extract_limited(Cursor::new(z), &r, "P", lim).unwrap_err().to_string();
        assert!(e.contains("größer als 1000"), "{e}");
        only(&r, &[]);
        let z = make_zip(&[("p/a.txt", &[b'a'; 600])]);
        extract_limited(Cursor::new(z), &r, "P", lim).unwrap();
        only(&r, &["P"]);
        std::fs::remove_dir_all(r.join("P")).unwrap();
        // a header that understates the size: only the declared bytes are read, then refused
        let z = make_zip(&[("p/a.txt", b"abcdef")]);
        let mut z2 = z.clone();
        patch_sizes32(&mut z2, 3);
        let e = extract(Cursor::new(z2), &r, "P").unwrap_err().to_string();
        assert!(e.contains("ZIP-Eintrag a.txt beschädigt"), "{e}");
        only(&r, &[]);
        assert!(extract(Cursor::new(b"kein zip".to_vec()), &r, "P").is_err());
        only(&r, &[]);
    }

    /// The end records are read before the zip crate parses the directory: an
    /// archive announcing more entries (classic or Zip64) or a huge directory is
    /// refused without allocating for it.
    #[test]
    fn central_directory_announcements() {
        let (_d, r) = root();
        let eocd = |entries: u16, cd_size: u32| {
            let mut e = vec![0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0];
            e.extend_from_slice(&entries.to_le_bytes());
            e.extend_from_slice(&entries.to_le_bytes());
            e.extend_from_slice(&cd_size.to_le_bytes());
            e.extend_from_slice(&0u32.to_le_bytes());
            e.extend_from_slice(&0u16.to_le_bytes());
            e
        };
        // a real ZIP whose end record claims 60 000 entries
        let mut z = make_zip(&[("p/a.txt", b"a")]);
        let n = z.len();
        z[n - 22 + 8..n - 22 + 12].copy_from_slice(&[0x60, 0xea, 0x60, 0xea]);
        let e = extract(Cursor::new(z), &r, "P").unwrap_err().to_string();
        assert!(e.contains("kündigt 60000 Einträge an"), "{e}");
        // a central directory of 1 GiB announced
        let e = extract(Cursor::new(eocd(3, 1 << 30)), &r, "P").unwrap_err().to_string();
        assert!(e.contains("Inhaltsverzeichnis"), "{e}");
        // Zip64: 5 million entries behind 0xFFFF
        let mut z = Vec::new();
        let mut rec = vec![0x50, 0x4b, 0x06, 0x06];
        rec.extend_from_slice(&44u64.to_le_bytes());
        rec.extend_from_slice(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        rec.extend_from_slice(&5_000_000u64.to_le_bytes());
        rec.extend_from_slice(&5_000_000u64.to_le_bytes());
        rec.extend_from_slice(&1000u64.to_le_bytes());
        rec.extend_from_slice(&0u64.to_le_bytes());
        assert_eq!(rec.len(), 56);
        z.extend_from_slice(&rec);
        z.extend_from_slice(&[0x50, 0x4b, 0x06, 0x07, 0, 0, 0, 0]);
        z.extend_from_slice(&0u64.to_le_bytes());
        z.extend_from_slice(&1u32.to_le_bytes());
        z.extend_from_slice(&eocd(0xFFFF, 0xFFFF_FFFF));
        let e = extract(Cursor::new(z), &r, "P").unwrap_err().to_string();
        assert!(e.contains("kündigt 5000000 Einträge an"), "{e}");
        // no end record at all
        let e = extract(Cursor::new(vec![0u8; 100]), &r, "P").unwrap_err().to_string();
        assert!(e.contains("Verzeichnisende fehlt"), "{e}");
        // an ordinary ZIP passes
        extract(Cursor::new(make_zip(&[("p/a.txt", b"a")])), &r, "P").unwrap();
        only(&r, &["P"]);
    }

    /// precheck without replace_link: only an empty folder directly below the project
    /// root (the default folder) is passed; an empty folder elsewhere (the mount point
    /// of an unmounted share), a nested one and a filled one still give 409.
    #[tokio::test]
    async fn precheck_empty_folder_only_below_root() {
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(docs.join("projekte/Leer/innen")).unwrap();
        std::fs::create_dir_all(docs.join("projekte/Voll")).unwrap();
        std::fs::write(docs.join("projekte/Voll/a.kicad_pro"), "{}").unwrap();
        std::fs::create_dir_all(docs.join("cifs-mount")).unwrap();
        let fa = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projekte"));
        let root = fa.project_root.clone().unwrap();
        let mk = |name: &str, h: PathBuf| {
            let (db, a, name) = (db.clone(), a.clone(), name.to_string());
            async move { projects::create(&db, &a, data! {"bezeichnung" => name, "handbuch" => h.display().to_string()}).await.unwrap() }
        };
        let fresh = projects::create(&db, &a, data! {"bezeichnung" => "Frisch"}).await.unwrap();
        create_default_folder(&db, &fa, &a, fresh, "Frisch").await.unwrap();
        assert!(precheck(&db, &fa, fresh, Some(false)).await.is_ok());
        let mount = mk("Mount", docs.join("cifs-mount")).await;
        let nested = mk("Innen", root.join("Leer/innen")).await;
        let full = mk("Voll", root.join("Voll")).await;
        let gone = mk("Weg", root.join("Fehlt")).await;
        for id in [mount, nested, full, gone] {
            let e = precheck(&db, &fa, id, Some(false)).await.unwrap_err();
            assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::Conflict(_))), "{e}");
            assert!(e.to_string().contains("schon einen Projektordner"), "{e}");
        }
    }

    /// create_default_folder: the name check before anything is created, a path
    /// too long for EleLa leaves no folder, a link failure removes only the empty
    /// folder; the folder is 750.
    #[tokio::test]
    async fn default_folder_checks_first() {
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let docs = dir.path().join("docs");
        std::fs::create_dir(&docs).unwrap();
        let fa = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projekte"));
        let root = fa.project_root.clone().unwrap();
        let p = projects::create(&db, &a, data! {"bezeichnung" => "Lang"}).await.unwrap();
        // 100 characters of name below a deep root: longer than EleLa's 250
        let deep = docs.join("x".repeat(80)).join("y".repeat(80));
        std::fs::create_dir_all(&deep).unwrap();
        let fa_deep = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&deep);
        let long = "L".repeat(100);
        let e = create_default_folder(&db, &fa_deep, &a, p, &long).await.unwrap_err().to_string();
        assert!(e.contains("Pfad zu lang"), "{e}");
        assert!(!deep.join(&long).exists(), "nothing created");
        // a project that does not exist: the link fails, the empty folder goes again
        let e = create_default_folder(&db, &fa, &a, 99_999, "Geist").await;
        assert!(e.is_err());
        assert!(!root.join("Geist").exists());
        // a later one of the same name works (nothing left behind)
        assert!(create_default_folder(&db, &fa, &a, p, "Geist").await.is_ok());
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(root.join("Geist")).unwrap().permissions()) & 0o777, 0o750);
    }

    /// The caller goes away (client disconnect) right after the job started: the
    /// job still unpacks, links and removes the uploaded ZIP.
    #[tokio::test]
    async fn detached_job_survives_a_dropped_caller() {
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let docs = dir.path().join("docs");
        std::fs::create_dir(&docs).unwrap();
        let fa = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projekte"));
        let root = fa.project_root.clone().unwrap();
        let p = projects::create(&db, &a, data! {"bezeichnung" => "Abgebrochen"}).await.unwrap();
        let upload = root.join(".upload-test.zip");
        std::fs::write(&upload, make_zip(&[("x/a.kicad_sch", b"(kicad_sch)")])).unwrap();
        let slot = SLOTS.acquire().await.unwrap();
        let fut = store_detached(db.clone(), fa.clone(), a.clone(), p, Source::File(upload.clone()), Options::default(), slot);
        // polled once (the job is spawned), then dropped like a request future
        assert!(tokio::time::timeout(std::time::Duration::ZERO, fut).await.is_err());
        let mut linked = None;
        for _ in 0..250 {
            linked = crate::db::crud::get(&db, "projekt", p).await.unwrap().unwrap().text("handbuch");
            if linked.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(linked.unwrap().ends_with("Abgebrochen"));
        assert!(root.join("Abgebrochen/a.kicad_sch").is_file());
        for _ in 0..50 {
            if !upload.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(!upload.exists(), "uploaded ZIP removed by the job");
    }

    /// Refused before anything is unpacked: a stored folder without replace_link
    /// (even one that does not resolve), a folder another project links, a path too
    /// long for EleLa's column.
    #[tokio::test]
    async fn refused_before_unpacking() {
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let docs = dir.path().join("docs");
        std::fs::create_dir(&docs).unwrap();
        let fa = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projekte"));
        let root = fa.project_root.clone().unwrap();
        let z = make_zip(&[("x/a.txt", b"1")]);
        // stored folder that does not exist: still needs replace_link
        let p = projects::create(&db, &a, data! {"bezeichnung" => "Alt", "handbuch" => "\\\\PDC\\weg\\Alt"}).await.unwrap();
        let e = store(&db, &fa, &a, p, Cursor::new(z.clone()), &Options::default()).await.unwrap_err();
        assert!(e.to_string().contains("schon einen Projektordner"), "{e}");
        // another project links the (not yet existing) target folder
        let target = root.join("Ziel");
        projects::create(&db, &a, data! {"bezeichnung" => "Andere", "handbuch" => target.display().to_string()}).await.unwrap();
        let q = projects::create(&db, &a, data! {"bezeichnung" => "Ziel"}).await.unwrap();
        let e = store(&db, &fa, &a, q, Cursor::new(z.clone()), &Options::default()).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::Conflict(_))));
        assert!(e.to_string().contains("„Andere“"), "{e}");
        assert!(!target.exists());
        // too long for EleLa's VARCHAR(250): refused, nothing unpacked
        let deep = docs.join("t".repeat(150));
        std::fs::create_dir(&deep).unwrap();
        let fl = FileAccess::new(std::slice::from_ref(&deep), &[]).unwrap().with_project_root(&deep.join("projekte"));
        let e = store(&db, &fl, &a, q, Cursor::new(z.clone()), &Options { name: Some("n".repeat(100)), ..Default::default() }).await.unwrap_err();
        assert!(e.to_string().contains("Pfad zu lang"), "{e}");
        assert_eq!(std::fs::read_dir(deep.join("projekte")).unwrap().count(), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let m = std::fs::metadata(deep.join("projekte")).unwrap().permissions().mode();
            assert_eq!(m & 0o007, 0, "ProjektRoot created without access for others: {m:o}");
        }
    }

    /// Sets the 32-bit uncompressed size in the local and central headers.
    fn patch_sizes32(z: &mut [u8], size: u32) {
        let sig = |z: &[u8], i: usize, s: [u8; 4]| z[i..i + 4] == s;
        for i in 0..z.len().saturating_sub(46) {
            if sig(z, i, [0x50, 0x4b, 0x03, 0x04]) {
                z[i + 22..i + 26].copy_from_slice(&size.to_le_bytes());
            }
            if sig(z, i, [0x50, 0x4b, 0x01, 0x02]) {
                z[i + 24..i + 28].copy_from_slice(&size.to_le_bytes());
            }
        }
    }

    /// Store, link, frozen and existing-folder rules and the cleanup on a failed link.
    #[tokio::test]
    async fn store_round_trip() {
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let docs = dir.path().join("docs");
        std::fs::create_dir(&docs).unwrap();
        let fa = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap();
        // not configured: refused with the hint
        let p = projects::create(&db, &a, data! {"bezeichnung" => "Lüfter/Steuerung"}).await.unwrap();
        let z = make_zip(&[("x/a.kicad_sch", b"(kicad_sch)"), ("x/a.kicad_pro", b"{}")]);
        let e = store(&db, &fa, &a, p, Cursor::new(z.clone()), &Options::default()).await.unwrap_err().to_string();
        assert!(e.contains("Projektordner-Ablage ist nicht eingerichtet"), "{e}");
        let fa = fa.with_project_root(&docs.join("projekte"));
        assert!(fa.project_root.is_some(), "{:?}", fa.project_root_error);

        let s = store(&db, &fa, &a, p, Cursor::new(z.clone()), &Options::default()).await.unwrap();
        assert_eq!(s.extracted.files, 2);
        let target = std::fs::canonicalize(docs.join("projekte/Lüfter_Steuerung")).unwrap();
        assert_eq!(s.handbuch, target.display().to_string());
        assert_eq!(s.project.projekt.text("handbuch").as_deref(), Some(s.handbuch.as_str()));
        // the file views find the files
        let found = crate::files::find_files(&fa, &fa.resolve(&s.handbuch, &Default::default()).unwrap(), 6, 100);
        let mut names: Vec<String> = found.iter().map(|(f, _)| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["a.kicad_pro", "a.kicad_sch"]);

        // a folder with content is linked already: only with replace_link, old folder stays
        let e = store(&db, &fa, &a, p, Cursor::new(z.clone()), &Options { name: Some("Neu".into()), replace_link: false, writer: None }).await.unwrap_err();
        assert!(e.to_string().contains("schon einen Projektordner"), "{e}");
        let s2 = store(&db, &fa, &a, p, Cursor::new(z.clone()), &Options { name: Some("Neu".into()), replace_link: true, writer: None }).await.unwrap();
        assert!(s2.handbuch.ends_with("Neu"));
        assert!(target.join("a.kicad_sch").is_file(), "old folder untouched");

        // the same name for another project: 409, nothing new
        let q = projects::create(&db, &a, data! {"bezeichnung" => "Neu"}).await.unwrap();
        let e = store(&db, &fa, &a, q, Cursor::new(z.clone()), &Options::default()).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::Conflict(_))));

        // frozen projects are refused before anything is unpacked
        super::super::revisions::freeze(&db, &a, q, &super::super::revisions::NewRevision { version: "1".into(), revision: "A".into(), ..Default::default() }, None)
            .await
            .unwrap();
        let e = store(&db, &fa, &a, q, Cursor::new(z.clone()), &Options { name: Some("Frei".into()), ..Default::default() }).await.unwrap_err();
        assert!(e.to_string().contains("eingefroren"), "{e}");
        assert!(!docs.join("projekte/Frei").exists());

        // linking fails (project gone): the folder is removed again
        let orphan = docs.join("projekte/Waise");
        std::fs::create_dir(&orphan).unwrap();
        std::fs::write(orphan.join("a.txt"), b"1").unwrap();
        assert!(link(&db, &fa, &a, 99_999, &orphan).await.is_err());
        assert!(!orphan.exists());
        let mut left: Vec<String> = std::fs::read_dir(docs.join("projekte")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["Lüfter_Steuerung", "Neu"]);
    }

    #[test]
    fn project_root_must_be_inside_a_doc_root() {
        let d = tempfile::tempdir().unwrap();
        let docs = d.path().join("docs");
        let other = d.path().join("anderswo");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let fa = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap();
        let off = fa.clone().with_project_root(&other);
        assert!(off.project_root.is_none());
        assert!(not_configured(&off).contains("DocRoot"), "{}", not_configured(&off));
        let hidden = fa.clone().with_project_root(&docs.join(".versteckt"));
        assert!(hidden.project_root.is_none());
        assert!(!docs.join(".versteckt").exists(), "not created");
        let escape = fa.clone().with_project_root(&docs.join("../anderswo/x"));
        assert!(escape.project_root.is_none());
        assert!(!other.join("x").exists());
        let none = FileAccess::default().with_project_root(&docs);
        assert!(none.project_root.is_none(), "no doc roots at all");
        let ok = fa.clone().with_project_root(&docs.join("projekte"));
        assert_eq!(ok.project_root, Some(std::fs::canonicalize(docs.join("projekte")).unwrap()));
        assert!(fa.with_project_root(&docs).project_root.is_some(), "the doc root itself");
    }
}
