// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Settings files: the EleLa.ini (shared with EleLa) and ElagER's own
//! ElageR.ini. Both are edited in place: comments, order, unknown entries,
//! BOM, encoding and line endings stay as they are. Secret values (database
//! password, API keys, token) never leave the server; the GUI only learns
//! whether they are set.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Format-preserving INI document
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct IniDoc {
    lines: Vec<String>,
    bom: bool,
    crlf: bool,
    /// File was not valid UTF-8 (EleLa "ANSI" = Windows-1252); written back the same way.
    ansi: bool,
}

fn header(line: &str) -> Option<&str> {
    let l = line.trim();
    (l.starts_with('[') && l.ends_with(']') && l.len() >= 2).then(|| l[1..l.len() - 1].trim())
}

fn key_value(line: &str) -> Option<(&str, &str)> {
    let l = line.trim_start();
    if l.is_empty() || l.starts_with(';') || l.starts_with('#') || header(line).is_some() {
        return None;
    }
    // Values are kept verbatim (EleLa does not trim them either).
    l.split_once('=').map(|(k, v)| (k.trim(), v))
}

impl IniDoc {
    pub fn parse(bytes: &[u8]) -> IniDoc {
        let (text, ansi) = match std::str::from_utf8(bytes) {
            Ok(s) => (s.to_string(), false),
            Err(_) => (encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(), true),
        };
        let bom = text.starts_with('\u{feff}');
        let text = text.trim_start_matches('\u{feff}');
        let crlf = text.contains("\r\n") || (text.is_empty() && cfg!(windows));
        let lines = text.lines().map(|l| l.trim_end_matches('\r').to_string()).collect();
        IniDoc { lines, bom, crlf, ansi }
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let nl = if self.crlf { "\r\n" } else { "\n" };
        let mut text = String::new();
        if self.bom {
            text.push('\u{feff}');
        }
        for l in &self.lines {
            text.push_str(l);
            text.push_str(nl);
        }
        if self.ansi {
            let (b, _, bad) = encoding_rs::WINDOWS_1252.encode(&text);
            if bad {
                bail!("Die INI-Datei ist ANSI-codiert; ein Wert enthält Zeichen, die darin nicht darstellbar sind");
            }
            Ok(b.into_owned())
        } else {
            Ok(text.into_bytes())
        }
    }

    /// All entries in file order: (section as written, key as written, value).
    pub fn entries(&self) -> Vec<(String, String, String)> {
        let mut sec = String::new();
        let mut out = Vec::new();
        for l in &self.lines {
            if let Some(h) = header(l) {
                sec = h.to_string();
            } else if let Some((k, v)) = key_value(l) {
                out.push((sec.clone(), k.to_string(), v.to_string()));
            }
        }
        out
    }

    /// First value of `key` in `section` (case-insensitive), like EleLa's TIniFile reads it.
    pub fn get(&self, section: &str, key: &str) -> Option<String> {
        self.entries()
            .into_iter()
            .find(|(s, k, _)| s.eq_ignore_ascii_case(section) && k.eq_ignore_ascii_case(key))
            .map(|(_, _, v)| v)
    }

    /// Sets (Some) or removes (None) a value. Existing lines are rewritten in place,
    /// a new key goes to the end of its section, a new section to the end of the file.
    pub fn set(&mut self, section: &str, key: &str, value: Option<&str>) -> Result<()> {
        check_name(section, "Abschnitt")?;
        check_name(key, "Schlüssel")?;
        if let Some(v) = value {
            if v.contains(['\r', '\n']) {
                bail!("Der Wert für {key} darf keinen Zeilenumbruch enthalten");
            }
        }
        let mut sec = String::new();
        let mut found = false;
        let mut last_in_section: Option<usize> = None;
        let mut i = 0;
        while i < self.lines.len() {
            let line = self.lines[i].clone();
            if let Some(h) = header(&line) {
                sec = h.to_string();
                if sec.eq_ignore_ascii_case(section) {
                    last_in_section = Some(i);
                }
            } else if sec.eq_ignore_ascii_case(section) {
                if let Some((k, _)) = key_value(&line) {
                    if k.eq_ignore_ascii_case(key) {
                        found = true;
                        match value {
                            Some(v) => {
                                let indent = &line[..line.len() - line.trim_start().len()];
                                self.lines[i] = format!("{indent}{k}={v}");
                            }
                            None => {
                                self.lines.remove(i);
                                continue;
                            }
                        }
                    }
                    last_in_section = Some(i);
                }
            }
            i += 1;
        }
        let Some(v) = value else { return Ok(()) };
        if found {
            return Ok(());
        }
        match last_in_section {
            Some(at) => self.lines.insert(at + 1, format!("{key}={v}")),
            None => {
                if self.lines.last().is_some_and(|l| !l.trim().is_empty()) {
                    self.lines.push(String::new());
                }
                self.lines.push(format!("[{section}]"));
                self.lines.push(format!("{key}={v}"));
            }
        }
        Ok(())
    }

    /// Section names as their headers are written, each once (case-insensitive).
    /// Note: a section that appears twice (two headers) is one section here, as for
    /// `get`/`set`, which read the first value and rewrite every occurrence.
    pub fn section_names(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for l in &self.lines {
            if let Some(h) = header(l) {
                if !out.iter().any(|s| s.eq_ignore_ascii_case(h)) {
                    out.push(h.to_string());
                }
            }
        }
        out
    }

    /// Renames every header of `from` (case-insensitive) to `to`.
    pub fn rename_section(&mut self, from: &str, to: &str) -> Result<()> {
        check_name(to, "Abschnitt")?;
        let mut found = false;
        for l in self.lines.iter_mut() {
            if header(l).is_some_and(|h| h.eq_ignore_ascii_case(from)) {
                *l = format!("[{to}]");
                found = true;
            }
        }
        if !found {
            bail!("Abschnitt [{from}] gibt es nicht");
        }
        Ok(())
    }

    /// Removes the header of `section` if nothing but blank lines follow it up
    /// to the next section (a comment or an entry keeps it).
    pub fn remove_section_if_empty(&mut self, section: &str) {
        let Some(at) = self.lines.iter().position(|l| header(l).is_some_and(|h| h.eq_ignore_ascii_case(section))) else { return };
        let end = self.lines[at + 1..].iter().position(|l| header(l).is_some()).map(|i| at + 1 + i).unwrap_or(self.lines.len());
        if self.lines[at + 1..end].iter().any(|l| !l.trim().is_empty()) {
            return;
        }
        self.lines.drain(at..end);
        if at == self.lines.len() {
            while self.lines.last().is_some_and(|l| l.trim().is_empty()) {
                self.lines.pop();
            }
        }
    }
}

fn check_name(s: &str, what: &str) -> Result<()> {
    if s.trim().is_empty() || s != s.trim() || s.contains(['=', '[', ']', '\r', '\n', ';', '#']) {
        bail!("Ungültiger {what}: „{s}“");
    }
    Ok(())
}

/// Short fingerprint of the file content: detects changes by EleLa or an editor
/// between loading the settings page and saving.
pub fn fingerprint(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// One save at a time: read, compare fingerprint and write must not interleave.
static SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Runs `f` (read, change, write of a settings file) while no other save runs.
pub fn with_save_lock<R>(f: impl FnOnce() -> R) -> R {
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

/// Reads a settings file while no save of this process runs. A save may
/// write in place (truncate, then write: the service's elager.ini in a folder
/// owned by root), so a reader without the lock could see an empty or half
/// written file – and, say, send a document mail from the wrong mailbox.
/// Never call it from inside [`with_save_lock`] (the lock is not reentrant).
pub fn read_locked(path: &Path) -> std::io::Result<Vec<u8>> {
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::read(path)
}

/// Creates a new file that is never more readable than `mode` (Unix), not even briefly.
/// `exact`: set exactly `mode` (copy of an existing file); otherwise the umask applies.
fn create_with_mode(path: &Path, mode: u32, exact: bool) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(mode);
    }
    #[cfg(not(unix))]
    let _ = mode;
    let f = o.open(path)?;
    #[cfg(unix)]
    if exact {
        use std::os::unix::fs::PermissionsExt;
        // the umask may have taken bits away; set exactly what the original had
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
    }
    #[cfg(not(unix))]
    let _ = exact;
    Ok(f)
}

/// Where the previous content of a settings file goes when it is written in
/// place (its folder is not writable, e.g. /etc/elager owned by root).
#[derive(Debug, Clone)]
pub struct Backup {
    pub dir: PathBuf,
    /// copies kept per original file (the oldest beyond go)
    pub keep: usize,
    /// folders a backup must never lie in: the document roots ([Dateien]
    /// DocRoot), served over HTTP/WebDAV
    pub forbidden: Vec<PathBuf>,
}

/// Copies of a settings file kept in the backup folder.
pub const KEEP_BACKUPS: usize = 10;

/// Backup folder of a package installation on Linux, created by the package
/// (elager:elager, 0700). A subfolder of its own: /var/backups/elager also
/// holds database dumps (`elager db backup`, owned by postgres/mysql/root)
/// that neither the service user may control nor a purge may delete.
pub const SYSTEM_BACKUP_DIR: &str = "/var/backups/elager/ini";

/// UTC, fixed width: the name order is the time order.
const BACKUP_STAMP: &str = "%Y%m%d-%H%M%S-%9f";

impl Backup {
    /// The backup folder of this process (see [`backup_dir_from`]).
    pub fn new(forbidden: &[PathBuf]) -> Backup {
        let fallback = crate::daemon::default_log().with_file_name("backup");
        let system = cfg!(target_os = "linux").then(|| Path::new(SYSTEM_BACKUP_DIR));
        Backup { dir: backup_dir_from(system, fallback), keep: KEEP_BACKUPS, forbidden: forbidden.to_vec() }
    }

    /// Refuses a backup folder inside a document root: copies of the
    /// settings carry secrets and must never be served.
    fn refuse_inside_doc_root(&self) -> Result<()> {
        let dir = resolve_existing_prefix(&self.dir);
        for r in &self.forbidden {
            // resolved the same way: a root given through a symlink or not
            // created yet must not slip by
            let root = resolve_existing_prefix(r);
            if dir.starts_with(&root) {
                bail!(crate::domain::DomainError::Invalid(format!(
                    "Sicherungsordner {} liegt im freigegebenen Ordner {} (DocRoot): dorthin legt ElagER keine Kopie der Einstellungen (sie enthält Zugangsdaten). \
                     Bei einer Paketinstallation das Paket neu konfigurieren (legt {SYSTEM_BACKUP_DIR} an, elager:elager, 0700; der Dienst muss den Ordner erreichen), sonst XDG_STATE_HOME außerhalb setzen.",
                    self.dir.display(),
                    root.display()
                )));
            }
        }
        Ok(())
    }
}

/// Package installation (Linux): `system` exists as a folder and this process
/// may write there – then it is the backup folder. Otherwise (developer runs,
/// other users, Windows, macOS) `fallback`, the user's state folder.
fn backup_dir_from(system: Option<&Path>, fallback: PathBuf) -> PathBuf {
    match system {
        Some(s) if s.is_dir() && dir_is_writable(s) => s.to_path_buf(),
        _ => fallback,
    }
}

/// `path` resolved as far as it exists (symlinks, `..`); parts that do not
/// exist yet are applied as they will be created (`..` goes up one). A folder
/// not created yet is judged by where it will be.
fn resolve_existing_prefix(path: &Path) -> PathBuf {
    use std::path::Component;
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut cur = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => cur.push(c.as_os_str()),
            Component::CurDir => {}
            _ => {
                let next = cur.join(c.as_os_str());
                match std::fs::canonicalize(&next) {
                    Ok(r) => cur = r,
                    Err(_) if c == Component::ParentDir => {
                        cur.pop();
                    }
                    Err(_) => cur = next,
                }
            }
        }
    }
    cur
}

/// Creates the folder (and missing parents) readable by the owner only.
fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}

/// Keeps the newest `keep` backups `<prefix><stamp>.bak`; older ones go.
/// Other files (also the single `<name>.<tag>.bak` of earlier versions) stay.
fn prune_backups(dir: &Path, prefix: &str, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut found: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            n.strip_prefix(prefix)
                .and_then(|r| r.strip_suffix(".bak"))
                .is_some_and(|stamp| stamp.len() == 25 && stamp.bytes().enumerate().all(|(i, c)| if i == 8 || i == 15 { c == b'-' } else { c.is_ascii_digit() }))
        })
        .collect();
    found.sort();
    let n = found.len().saturating_sub(keep);
    for old in &found[..n] {
        let _ = std::fs::remove_file(dir.join(old));
    }
}

/// Writes the settings file safely:
/// - normally next to the original (temp file, fsync, rename), the previous
///   content as `<name>.bak`, permissions and (best effort) owner kept;
/// - if only the file but not its folder is writable (e.g. /opt/EleLa owned by
///   root), in place; the backup then goes to the backup folder (see
///   [`Backup`]): timestamped, readable by the owner only, the last
///   `keep` copies per original file.
///
/// New files with secrets (ElageR.ini) are created readable only by the owner.
/// `backup` None: no backup at all (neither `<name>.bak` nor in a backup
/// folder) – for writing a password, whose file copy would spread every
/// secret of the file; in place the previous content is then only kept in
/// memory and written back if the new one cannot be written completely.
pub fn write_file(path: &Path, bytes: &[u8], private: bool, backup: Option<&Backup>) -> Result<()> {
    use std::io::Write;
    let backup_dir = backup.map(|b| b.dir.as_path());
    let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = target.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "settings.ini".into());
    let existing = std::fs::metadata(&target).ok();
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        existing.as_ref().map(|m| m.permissions().mode() & 0o7777).unwrap_or(if private { 0o600 } else { 0o666 })
    };
    let exact = existing.is_some() || private;
    #[cfg(not(unix))]
    let mode = 0u32;
    if existing.is_none() {
        std::fs::create_dir_all(&dir).with_context(|| format!("Verzeichnis {} nicht anlegbar", dir.display()))?;
    }
    // A file owned by someone else (shared EleLa.ini) keeps owner and group only if
    // written in place: after a rename it would belong to us.
    #[cfg(unix)]
    let foreign = existing.as_ref().is_some_and(|m| {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: plain libc call without arguments.
        let me = unsafe { libc::geteuid() };
        me != 0 && m.uid() != me
    });
    #[cfg(not(unix))]
    let foreign = false;
    if dir_is_writable(&dir) && !foreign {
        let tmp = dir.join(format!(".{name}.{}.elager-tmp", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let written = (|| -> Result<()> {
            let mut f = create_with_mode(&tmp, mode, exact)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            #[cfg(unix)]
            if let Some(m) = &existing {
                use std::os::unix::fs::MetadataExt;
                // root keeps the owner; otherwise at least the (shared) group, if we belong to it
                if std::os::unix::fs::fchown(&f, Some(m.uid()), Some(m.gid())).is_err() {
                    let _ = std::os::unix::fs::fchown(&f, None, Some(m.gid()));
                }
            }
            Ok(())
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.context(format!("{} nicht schreibbar", dir.display())));
        }
        if existing.is_some() && backup_dir.is_some() {
            let _ = std::fs::copy(&target, dir.join(format!("{name}.bak")));
        }
        if let Err(e) = std::fs::rename(&tmp, &target) {
            let _ = std::fs::remove_file(&tmp);
            bail!("{} nicht ersetzbar: {e}", target.display());
        }
        #[cfg(unix)]
        if let Ok(d) = std::fs::File::open(&dir) {
            let _ = d.sync_all();
        }
        Ok(())
    } else if existing.is_some() && backup_dir.is_none() {
        let old = std::fs::read(&target)?;
        let open = || std::fs::OpenOptions::new().write(true).truncate(true).open(&target);
        let mut f = open().with_context(|| format!("{} nicht schreibbar", target.display()))?;
        if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
            drop(f);
            let back = open().and_then(|mut f| f.write_all(&old).and_then(|_| f.sync_all()));
            return Err(anyhow::Error::from(e).context(match back {
                Ok(()) => format!("{} nicht geschrieben – der vorige Inhalt ist wiederhergestellt", target.display()),
                Err(_) => format!("{} unvollständig geschrieben und der vorige Inhalt nicht wiederherstellbar", target.display()),
            }));
        }
        Ok(())
    } else if let (Some(backup), true) = (backup, existing.is_some()) {
        backup.refuse_inside_doc_root()?;
        create_private_dir(&backup.dir).with_context(|| format!("Sicherungsordner {} nicht anlegbar", backup.dir.display()))?;
        // own copies per original file (two EleLa.ini from different folders do not collide)
        let tag = &fingerprint(dir.as_os_str().to_string_lossy().as_bytes())[..8];
        let prefix = format!("{name}.{tag}.");
        let old = std::fs::read(&target)?;
        let (bak, mut b) = loop {
            let stamp = chrono::Utc::now().format(BACKUP_STAMP);
            let bak = backup.dir.join(format!("{prefix}{stamp}.bak"));
            match create_with_mode(&bak, 0o600, true) {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => std::thread::sleep(std::time::Duration::from_millis(1)),
                r => break (bak.clone(), r.with_context(|| format!("Sicherung {} nicht schreibbar", bak.display()))?),
            }
        };
        b.write_all(&old)?;
        b.sync_all()?;
        prune_backups(&backup.dir, &prefix, backup.keep);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&target)
            .with_context(|| format!("{} nicht schreibbar", target.display()))?;
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .with_context(|| format!("{} unvollständig geschrieben – der vorige Inhalt liegt in {}", target.display(), bak.display()))?;
        Ok(())
    } else {
        bail!("{} ist nicht beschreibbar", dir.display())
    }
}

// ---------------------------------------------------------------------------
// Parameter schema
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Kind {
    Text,
    Int { min: i64, max: i64 },
    /// 0 / 1
    Bool,
    /// Fixed values (value, shown as is)
    Choice { values: &'static [&'static str] },
    /// Free text with suggestions
    Suggest { values: &'static [&'static str] },
    Dir,
    /// Several directories separated by `;`
    Dirs,
    File { ext: &'static str },
    /// Never sent to the GUI; empty input keeps the stored value.
    Secret,
    /// Written by the program itself, shown only.
    Auto,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Param {
    pub section: &'static str,
    pub key: &'static str,
    #[serde(flatten)]
    pub kind: Kind,
    pub default: &'static str,
    /// ElagER itself evaluates the value (changes need a restart of ElagER).
    pub elager: bool,
}

const fn p(section: &'static str, key: &'static str, kind: Kind, default: &'static str) -> Param {
    Param { section, key, kind, default, elager: false }
}
const fn pe(section: &'static str, key: &'static str, kind: Kind, default: &'static str) -> Param {
    Param { section, key, kind, default, elager: true }
}

const BOOL: Kind = Kind::Bool;
const TEXT: Kind = Kind::Text;
const DIR: Kind = Kind::Dir;
const SECRET: Kind = Kind::Secret;
const ANY_FILE: Kind = Kind::File { ext: "" };

/// Parameters of the EleLa.ini as documented in the EleLa help ("INI Datei Parameter").
pub const ELELA: &[Param] = &[
    p("Programm", "Version", Kind::Auto, ""),
    p("Programm", "Caption", TEXT, ""),
    p("Programm", "LogInFile", BOOL, "0"),
    p("Programm", "LanguageFile", Kind::File { ext: "txt" }, "Lang_DE.txt"),
    p("Programm", "LanguageFile2", Kind::File { ext: "txt" }, ""),
    p("Programm", "LanguageFileLCL", Kind::File { ext: "po" }, ""),
    p("Programm", "TableFile", Kind::File { ext: "txt" }, "Tables.txt"),
    p("Programm", "TableSaveSort", BOOL, "0"),
    p("Programm", "StartCopy", Kind::File { ext: "sq3" }, ""),
    p("Programm", "StartRun", ANY_FILE, ""),
    p("Programm", "VorlageDir", DIR, ".\\Vorlage"),
    p("Programm", "TempDir", DIR, "."),
    p("Programm", "BildDir", DIR, ""),
    p("Programm", "IniLocation", Kind::File { ext: "ini" }, ""),
    p("Programm", "IniLocationOnly", BOOL, "0"),
    p("Programm", "StartRO", Kind::Choice { values: &["0", "1", "2"] }, "0"),
    p("Programm", "QueryCancel", BOOL, "0"),
    p("Programm", "Codierung", Kind::Choice { values: &["ANSI", "UTF8"] }, "ANSI"),
    p("Programm", "VersionCheck", BOOL, "0"),
    p("Programm", "ISO9001Konform", Kind::Choice { values: &["0", "1", "2"] }, "0"),
    p("Programm", "Dll", ANY_FILE, ""),
    p("Programm", "COMPort", TEXT, ""),
    p("Programm", "DruckInfoEtikettAdd", Kind::Int { min: 0, max: 1000 }, "1"),
    p("Programm", "HilfeLink", TEXT, ""),
    p("Programm", "ScaleFormular", Kind::Int { min: 100, max: 150 }, "100"),
    pe("DB", "Protocol", Kind::Suggest { values: &["sqlite-3", "postgresql", "mysql-5", "mariadb"] }, "sqlite-3"),
    pe("DB", "HostName", TEXT, ""),
    pe("DB", "Port", Kind::Int { min: 0, max: 65535 }, ""),
    pe("DB", "Database", Kind::File { ext: "sq3" }, "EleLa.sq3"),
    pe("DB", "User", TEXT, ""),
    pe("DB", "Password", SECRET, ""),
    p("DB", "LibraryLocation", ANY_FILE, ""),
    p("Bauteil", "DefHandbuchDir", DIR, ".\\Handbuch"),
    p("Bauteil", "DefLibDir", DIR, ""),
    p("Projekt", "DefHandbuchDir", DIR, ".\\Projekt"),
    p("Projekt", "GeraetDefHandbuchDir", DIR, ".\\Gerät"),
    p("Projekt", "DokuDefHandbuchDir", DIR, ".\\Doku"),
    p("KiCAD", "Symbols", Kind::Dirs, ""),
    p("KiCAD", "Footprints", Kind::Dirs, ""),
    p("Telefon", "Port", TEXT, "COM1"),
    p("Telefon", "ATStart", TEXT, "ATX3"),
    p("Telefon", "DialPrefix", TEXT, ""),
    p("Linux", "ComboItemHeight", Kind::Int { min: 0, max: 99 }, "9"),
    p("Linux", "FontHeight", Kind::Int { min: 0, max: 99 }, "11"),
    p("Debug", "Mode", Kind::Choice { values: &["0", "1", "2"] }, "0"),
];

/// ElagER's own settings. Command line and environment take precedence.
pub const ELAGER: &[Param] = &[
    pe("EleLa", "Ini", Kind::File { ext: "ini" }, ""),
    pe("Server", "Bind", TEXT, "127.0.0.1:8484"),
    pe("Server", "User", TEXT, ""),
    pe("Server", "AiUser", TEXT, "KI-Agent"),
    pe("Server", "AiReadonly", BOOL, "0"),
    pe("Server", "Readonly", BOOL, "0"),
    pe("Server", "Token", SECRET, ""),
    pe("Server", "Proxy", BOOL, "0"),
    // lifetime of workstation sessions (`elager-cli login`) in hours; applied by a reload
    pe("Server", "CliSitzung", Kind::Int { min: 1, max: 168 }, "10"),
    pe("Dateien", "DocRoot", Kind::Dirs, ""),
    pe("Dateien", "PathMap", TEXT, ""),
    pe("Dateien", "Handbuch", DIR, ""),
    pe("Dateien", "ProjektRoot", DIR, ""),
    pe("Dateien", "DavSchreibbar", Kind::Dirs, ""),
    pe("Dateien", "Library", DIR, ""),
    // issued invoices (PDF/A-3, read-only; default next to the server's data)
    pe("Dateien", "Rechnungen", DIR, ""),
    // folder of the invoice font Liberation Sans (default: the package folders)
    pe("Rechnung", "Schriftordner", DIR, ""),
    // default folder of `elager db backup` (on the database server for PostgreSQL/MySQL)
    pe("Backup", "Ordner", DIR, ""),
    // e-mail (SMTP) for invoices (src/mail.rs); read on every use, the password never leaves the server
    pe("Mail", "Server", TEXT, ""),
    pe("Mail", "Port", Kind::Int { min: 1, max: 65535 }, ""),
    pe("Mail", "Sicherheit", Kind::Choice { values: &["starttls", "tls", "none"] }, "starttls"),
    pe("Mail", "Benutzer", TEXT, ""),
    pe("Mail", "Passwort", SECRET, ""),
    pe("Mail", "PasswortDatei", ANY_FILE, ""),
    pe("Mail", "Absender", TEXT, ""),
    pe("Mail", "Antwort_An", TEXT, ""),
    // the ElagER user in whose name access without a login (MCP/AI, token,
    // this computer) sends mail: personal mailbox and clerk (v45); read on every use
    pe("Mail", "KiBenutzer", TEXT, ""),
    // link helper (`elager open-url`): servers whose elager://kicad links open KiCad here
    pe("KiCad", "Server", TEXT, ""),
    // KiCad HTTP library: also send stock, places, supplier, ElagER link and the stored datasheet
    pe("KiCad", "HttpIntern", BOOL, "0"),
    pe("Mouser", "ApiKey", SECRET, ""),
    // calls per day ElagER allows itself, nightly refresh of the offers (crate::shops::mouser)
    pe("Mouser", "Tageslimit", Kind::Int { min: 0, max: 100_000 }, "1000"),
    pe("Mouser", "Abgleich", BOOL, "0"),
    pe("Mouser", "AbgleichStunde", Kind::Int { min: 0, max: 23 }, "3"),
    pe("Mouser", "AbgleichMax", Kind::Int { min: 0, max: 100_000 }, "200"),
    pe("DigiKey", "ClientId", TEXT, ""),
    pe("DigiKey", "ClientSecret", SECRET, ""),
    pe("DigiKey", "Sandbox", BOOL, "0"),
    // calls per day ElagER allows itself, nightly refresh of the offers (crate::shops::digikey)
    pe("DigiKey", "Tageslimit", Kind::Int { min: 0, max: 100_000 }, "1000"),
    pe("DigiKey", "Abgleich", BOOL, "0"),
    pe("DigiKey", "AbgleichStunde", Kind::Int { min: 0, max: 23 }, "3"),
    pe("DigiKey", "AbgleichMax", Kind::Int { min: 0, max: 100_000 }, "200"),
    pe("Farnell", "ApiKey", SECRET, ""),
    pe("Farnell", "Store", TEXT, "de.farnell.com"),
    pe("TME", "Token", SECRET, ""),
    pe("TME", "Secret", SECRET, ""),
    pe("LCSC", "Key", SECRET, ""),
    pe("LCSC", "Secret", SECRET, ""),
    // AI chat in the camera window: endpoints are sections [KI <name>] with
    // Typ, Url, ApiKey, Modell, CA and the models Modell<N>[.Name|.Kann|.Rollen|.Effort] (read on every request)
    pe("KI", "Standard", TEXT, ""),
    pe("KI", "Suche", TEXT, ""),
    // reading scanned incoming invoices by AI (crate::belegocr): off unless 1; server
    // (empty = Standard) and model (empty = the server's image model, else its chat model)
    pe("KI", "Belege", BOOL, ""),
    pe("KI", "BelegeServer", TEXT, ""),
    pe("KI", "BelegeModell", TEXT, ""),
    pe("KI", "BelegeSeiten", Kind::Int { min: 1, max: 5 }, ""),
    pe("KI", "BelegeKontext", Kind::Int { min: 4096, max: 1048576 }, ""),
    // chat history of the camera chat (crate::aichat::store): days kept; its file ([KI] ChatDatei) only in the file
    pe("KI", "ChatTage", Kind::Int { min: 1, max: 3650 }, ""),
    // Claude costs (crate::aichat::costs): monthly limit in USD (header yellow/red, no block) and
    // the Admin API key of the Claude Console (organization's cost; never shown)
    pe("KI", "Monatslimit", TEXT, ""),
    pe("KI", "AdminKey", SECRET, ""),
];

/// Section of an AI chat endpoint (`[KI <name>]`): its name.
pub fn ki_endpoint_name(section: &str) -> Option<&str> {
    let s = section.trim();
    let head = s.get(..3)?;
    if !head.eq_ignore_ascii_case("KI ") {
        return None;
    }
    Some(s[3..].trim()).filter(|n| !n.is_empty())
}

/// The endpoint a section stands for, compared loosely: name lower case with runs
/// of blanks as one (`[KI A  B]` and `[ki a b]` are the same server).
fn ki_identity(section: &str) -> Option<String> {
    ki_endpoint_name(section).map(|n| n.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase())
}

/// A model key of an endpoint section: `modell<N>` or `modell<N>.name|kann|rollen|effort` (lower case).
fn is_model_key(k: &str) -> bool {
    let Some(rest) = k.strip_prefix("modell") else { return false };
    let (num, field) = rest.split_once('.').unwrap_or((rest, ""));
    !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) && matches!(field, "" | "name" | "kann" | "rollen" | "effort")
}

/// Kind of the known keys of an endpoint section `[KI <name>]` (the section
/// name is free, so they are not in the static schema).
fn ki_kind(section: &str, key: &str) -> Option<Kind> {
    ki_endpoint_name(section)?;
    match key.to_ascii_lowercase().as_str() {
        "url" | "modell" | "typ" => Some(TEXT),
        k if is_model_key(k) => Some(TEXT),
        "apikey" => Some(SECRET),
        "ca" => Some(ANY_FILE),
        _ => None,
    }
}

/// A real secret (schema `Secret` or an endpoint's `ApiKey`): empty input keeps it.
/// Unlike `is_secret` not by the name heuristic, so keys like `Hotkey` or
/// `KeyFormat` can still be cleared.
fn is_real_secret(schema: &[Param], section: &str, key: &str) -> bool {
    find_param(schema, section, key).map(|p| p.kind).or_else(|| ki_kind(section, key)).is_some_and(|k| matches!(k, Kind::Secret))
}

/// The value of `[section] key` is never shown (real secret or a name that looks like one).
fn is_secret(schema: &[Param], section: &str, key: &str) -> bool {
    find_param(schema, section, key)
        .map(|p| p.kind)
        .or_else(|| ki_kind(section, key))
        .map(|k| matches!(k, Kind::Secret))
        .unwrap_or_else(|| looks_secret(key))
}

fn find_param(schema: &[Param], section: &str, key: &str) -> Option<Param> {
    schema
        .iter()
        .find(|p| p.section.eq_ignore_ascii_case(section) && p.key.eq_ignore_ascii_case(key))
        .copied()
}

/// Keys that hold secrets even where the schema does not know them
/// (e.g. `[DB_Properties]`): never shown.
fn looks_secret(key: &str) -> bool {
    let k = key.to_lowercase();
    ["pass", "secret", "token", "apikey", "api_key", "key"].iter().any(|s| k.contains(s))
}

fn validate(p: &Param, v: &str) -> Result<()> {
    if v.is_empty() {
        return Ok(());
    }
    match p.kind {
        Kind::Int { min, max } => {
            let n: i64 = v.trim().parse().map_err(|_| anyhow::anyhow!("{}: „{v}“ ist keine ganze Zahl", p.key))?;
            if n < min || n > max {
                bail!("{}: {n} liegt nicht zwischen {min} und {max}", p.key);
            }
        }
        Kind::Bool if v != "0" && v != "1" => bail!("{}: erlaubt sind 0 und 1", p.key),
        Kind::Choice { values } if !values.contains(&v) => bail!("{}: erlaubt sind {}", p.key, values.join(", ")),
        Kind::Auto => bail!("{} wird vom Programm selbst geschrieben", p.key),
        _ => {}
    }
    if p.section == "Server" && p.key == "Bind" {
        v.parse::<std::net::SocketAddr>().map_err(|_| anyhow::anyhow!("Bind: „{v}“ ist keine Adresse wie 127.0.0.1:8484"))?;
    }
    if p.section == crate::linkhelper::ALLOW_SECTION && p.key == crate::linkhelper::ALLOW_KEY {
        for h in v.split(';').map(str::trim).filter(|h| !h.is_empty()) {
            if crate::linkhelper::allow_entry(h).is_none() {
                bail!("Server: „{h}“ ist kein Servername wie elager.example.org oder elager.example.org:8443");
            }
        }
    }
    if p.section == "Dateien" && p.key == "PathMap" {
        for m in v.split(';').filter(|m| !m.trim().is_empty()) {
            if !m.contains('=') {
                bail!("PathMap: „{m}“ hat nicht die Form VON=NACH");
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// View for the GUI and changes from it
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct Entry {
    pub section: String,
    pub key: String,
    /// None for secrets.
    pub value: Option<String>,
    pub set: bool,
    pub secret: bool,
}

#[derive(Debug, Serialize)]
pub struct FileView {
    /// "elela" or "elager"
    pub id: &'static str,
    pub path: Option<String>,
    pub exists: bool,
    pub writable: bool,
    /// Why it cannot be written (read-only mode, no file …).
    pub locked: Option<String>,
    pub fingerprint: String,
    pub ansi: bool,
    pub schema: &'static [Param],
    /// Every entry in the file, known or not.
    pub entries: Vec<Entry>,
}

#[derive(Debug, Deserialize)]
pub struct Change {
    pub section: String,
    pub key: String,
    /// None removes the entry.
    pub value: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Save {
    pub fingerprint: String,
    pub changes: Vec<Change>,
    /// AI endpoint sections renamed before the changes are applied (`[KI a]` → `[KI b]`):
    /// every key moves along, the stored API key too (it never reaches the GUI).
    #[serde(default)]
    pub renames: Vec<Rename>,
}

#[derive(Debug, Deserialize)]
pub struct Rename {
    pub from: String,
    pub to: String,
}

/// The file can be saved: it is writable itself (written in place if the folder is
/// not), or it does not exist yet and can be created.
fn can_write(path: &Path) -> bool {
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    match std::fs::metadata(path) {
        Ok(_) => is_writable(path),
        Err(_) => {
            // Not there yet: the nearest existing ancestor must be writable.
            let mut d = Some(dir);
            while let Some(x) = d {
                if x.exists() {
                    return is_writable(x);
                }
                d = x.parent();
            }
            false
        }
    }
}

/// Why `path` cannot be saved, for the user: the file or the folder, its owner
/// and permissions and the user ElagER runs as.
fn why_not_writable(path: &Path) -> String {
    let who = whoami::username();
    #[cfg(unix)]
    let detail = |p: &Path| -> String {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: plain libc call without arguments.
        let me = unsafe { libc::geteuid() };
        match std::fs::metadata(p) {
            Ok(m) => format!("Eigentümer Benutzer-ID {}, Rechte {:o}; ElagER läuft als {who} (Benutzer-ID {me})", m.uid(), m.mode() & 0o7777),
            Err(e) => format!("{e}"),
        }
    };
    #[cfg(not(unix))]
    let detail = |_: &Path| -> String { format!("schreibgeschützt; ElagER läuft als {who}") };
    if path.exists() {
        return format!("Keine Schreibrechte für die Datei {} ({})", path.display(), detail(path));
    }
    let mut d = path.parent();
    while let Some(x) = d {
        if x.exists() {
            return format!("Datei {} fehlt und der Ordner {} ist nicht beschreibbar ({})", path.display(), x.display(), detail(x));
        }
        d = x.parent();
    }
    format!("Keine Schreibrechte für {}", path.display())
}

fn dir_is_writable(dir: &Path) -> bool {
    is_writable(dir)
}

fn is_writable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        if let Ok(c) = CString::new(path.as_os_str().as_bytes()) {
            // SAFETY: plain libc call with a valid NUL-terminated path.
            return unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0;
        }
        false
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path).map(|m| !m.permissions().readonly()).unwrap_or(false)
    }
}

pub fn view(id: &'static str, path: Option<&Path>, schema: &'static [Param], locked: Option<String>) -> Result<FileView> {
    let Some(path) = path else {
        return Ok(FileView {
            id,
            path: None,
            exists: false,
            writable: false,
            locked: locked.or_else(|| Some("Keine Datei: ElagER wurde mit --db gestartet".into())),
            fingerprint: fingerprint(b""),
            ansi: false,
            schema,
            entries: vec![],
        });
    };
    let bytes = match read_locked(path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => bail!("{} nicht lesbar: {e}", path.display()),
    };
    let doc = bytes.as_deref().map(IniDoc::parse).unwrap_or_default();
    let entries = doc
        .entries()
        .into_iter()
        .map(|(section, key, value)| {
            let secret = is_secret(schema, &section, &key);
            Entry { set: !value.trim().is_empty(), value: (!secret).then_some(value), secret, section, key }
        })
        .collect();
    let writable = can_write(path);
    Ok(FileView {
        id,
        path: Some(path.display().to_string()),
        exists: bytes.is_some(),
        writable: writable && locked.is_none(),
        locked: locked.or_else(|| (!writable).then(|| why_not_writable(path))),
        fingerprint: fingerprint(bytes.as_deref().unwrap_or(b"")),
        ansi: doc.ansi,
        schema,
        entries,
    })
}

/// The stored database password may only stay if the server it belongs to stays.
/// Compares the document before and after all changes (so repeated or reordered
/// changes in one request cannot sneak past).
fn check_password_kept(before: &IniDoc, after: &IniDoc) -> Result<()> {
    let val = |d: &IniDoc, k: &str| d.get("DB", k).map(|v| v.trim().to_string()).unwrap_or_default();
    let pw = val(before, "Password");
    if pw.is_empty() || val(after, "Password") != pw {
        return Ok(()); // nothing stored, or replaced/removed in this save
    }
    // SQLite (before and after) sends the password nowhere
    let sqlite = |p: String| p.is_empty() || p.to_lowercase().starts_with("sqlite");
    if sqlite(val(before, "Protocol")) && sqlite(val(after, "Protocol")) {
        return Ok(());
    }
    let moved = ["Protocol", "HostName", "Port", "User"].iter().any(|k| !val(before, k).eq_ignore_ascii_case(&val(after, k)));
    if moved {
        bail!(crate::domain::DomainError::Invalid(
            "Datenbanktyp, Server, Port oder Benutzer geändert: bitte das Passwort neu eingeben (oder entfernen), \
             damit das gespeicherte nicht an einen anderen Server geht"
                .into()
        ));
    }
    Ok(())
}

/// Scheme, host and port of an address (lower case, default port filled in):
/// what decides where a request, and the key with it, goes.
fn url_origin(url: &str) -> Option<String> {
    let u = url.trim().to_ascii_lowercase();
    let (scheme, rest) = u.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let has_port = match authority.rfind(':') {
        Some(i) => !authority[i..].contains(']'),
        None => false,
    };
    let default = match scheme {
        "https" => "443",
        "http" => "80",
        _ => "",
    };
    Some(if has_port || default.is_empty() { format!("{scheme}://{authority}") } else { format!("{scheme}://{authority}:{default}") })
}

/// The stored API key of an AI endpoint may only stay if its address keeps its
/// origin (scheme, host, port): otherwise the key would go to the new host
/// (like the database password, compared before and after all changes).
fn check_ki_keys_kept(before: &IniDoc, after: &IniDoc, renames: &[Rename]) -> Result<()> {
    let val = |d: &IniDoc, s: &str, k: &str| d.get(s, k).map(|v| v.trim().to_string()).unwrap_or_default();
    for sec in after.section_names().iter().filter(|s| ki_endpoint_name(s).is_some()) {
        // a renamed section is compared with its old self
        let old_sec = renames.iter().rev().find(|r| r.to.trim().eq_ignore_ascii_case(sec)).map(|r| r.from.trim()).unwrap_or(sec);
        let key = val(after, sec, "ApiKey");
        if key.is_empty() || val(before, old_sec, "ApiKey") != key {
            continue; // no key, or entered anew in this save
        }
        // where the key goes: the address, or for the Claude API without one its default
        let target = |d: &IniDoc, s: &str| match val(d, s, "Url") {
            u if !u.is_empty() => u,
            _ if crate::aichat::ApiKind::parse(Some(&val(d, s, "Typ"))) == crate::aichat::ApiKind::Anthropic => crate::aichat::claude::DEFAULT_URL.to_string(),
            _ => String::new(),
        };
        let new_url = target(after, sec);
        if new_url.is_empty() {
            continue; // no address: the key goes nowhere
        }
        let old_url = target(before, old_sec);
        let old = (!old_url.is_empty()).then(|| url_origin(&old_url)).flatten();
        if old.is_none() || old != url_origin(&new_url) {
            bail!(crate::domain::DomainError::Invalid(format!("[{sec}] Adresse geändert: bitte den API-Schlüssel neu eingeben (oder entfernen)")));
        }
    }
    Ok(())
}

/// Writes the default of every parameter with a non-empty default that is
/// missing or empty in `doc`.
fn fill_defaults(doc: &mut IniDoc, schema: &[Param]) -> Result<()> {
    for p in schema.iter().filter(|p| !p.default.is_empty() && !matches!(p.kind, Kind::Auto)) {
        if doc.get(p.section, p.key).is_none_or(|v| v.trim().is_empty()) {
            doc.set(p.section, p.key, Some(p.default)).map_err(|e| crate::domain::DomainError::Invalid(format!("{e:#}")))?;
        }
    }
    Ok(())
}

/// Applies the changes; returns the number of entries changed.
///
/// `doc_roots`: the served document roots; a backup is never written inside one.
pub fn save(path: &Path, schema: &[Param], s: &Save, private: bool, doc_roots: &[PathBuf]) -> Result<usize> {
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => bail!("{} nicht lesbar: {e}", path.display()),
    };
    if fingerprint(&bytes) != s.fingerprint {
        bail!(crate::domain::DomainError::Conflict(format!(
            "{} wurde inzwischen geändert (von EleLa oder einem Editor). Seite neu laden und noch einmal versuchen.",
            path.display()
        )));
    }
    let mut doc = if bytes.is_empty() {
        IniDoc { crlf: cfg!(windows), ..Default::default() }
    } else {
        IniDoc::parse(&bytes)
    };
    // A secret is never sent to the GUI, so an empty field means "keep it";
    // only an explicit removal (None) deletes it.
    // A documented parameter left empty is removed, so EleLa falls back to its
    // default (an existing empty key would be read as "", not as the default).
    let changes: Vec<Change> = s
        .changes
        .iter()
        .filter(|c| !(is_real_secret(schema, &c.section, &c.key) && c.value.as_deref().is_some_and(|v| v.trim().is_empty())))
        .map(|c| Change {
            section: c.section.clone(),
            key: c.key.clone(),
            value: c.value.clone().filter(|v| !(v.trim().is_empty() && find_param(schema, &c.section, &c.key).is_some())),
        })
        .collect();
    let before = doc.clone();
    let mut n = 0;
    // each section at most once (no chains: the key check compares with the old name)
    let mut named: Vec<String> = Vec::new();
    for r in &s.renames {
        let (from, to) = (r.from.trim(), r.to.trim());
        for x in [from.to_lowercase(), to.to_lowercase()].into_iter().collect::<std::collections::BTreeSet<_>>() {
            if named.contains(&x) {
                bail!(crate::domain::DomainError::Invalid(format!("[{x}] mehrfach umbenannt")));
            }
            named.push(x);
        }
        if ki_endpoint_name(from).is_none() || ki_endpoint_name(to).is_none() {
            bail!(crate::domain::DomainError::Invalid(format!("Nur KI-Server können umbenannt werden: [{from}] → [{to}]")));
        }
        if to.split_whitespace().collect::<Vec<_>>().join(" ") != to {
            bail!(crate::domain::DomainError::Invalid(format!("[{to}]: keine doppelten Leerzeichen im Namen")));
        }
        if !from.eq_ignore_ascii_case(to) && doc.section_names().iter().any(|w| !w.eq_ignore_ascii_case(from) && ki_identity(w) == ki_identity(to)) {
            bail!(crate::domain::DomainError::Invalid(format!("KI-Server [{to}] gibt es schon")));
        }
        doc.rename_section(from, to).map_err(|e| crate::domain::DomainError::Invalid(format!("{e:#}")))?;
        n += 1;
    }
    // sections as written in the file, after renaming (an endpoint section spelled
    // differently would silently take over the existing one and its key)
    let written = doc.section_names();
    for c in &changes {
        let url_key = (ki_endpoint_name(&c.section).is_some() && c.key.eq_ignore_ascii_case("url")) || (c.section.eq_ignore_ascii_case("KI") && c.key.eq_ignore_ascii_case("Suche"));
        if let (true, Some(v)) = (url_key, &c.value) {
            let v = v.trim();
            if !v.is_empty() && !(v.starts_with("http://") || v.starts_with("https://")) {
                bail!(crate::domain::DomainError::Invalid(format!("[{}] {}: „{v}“ muss mit http:// oder https:// beginnen", c.section, c.key)));
            }
        }
        if ki_endpoint_name(&c.section).is_some() {
            if let Some(w) = written.iter().find(|w| ki_identity(w) == ki_identity(&c.section) && w.as_str() != c.section.trim()) {
                bail!(crate::domain::DomainError::Invalid(format!("KI-Server [{}] gibt es schon als [{w}] (Groß-/Kleinschreibung und mehrfache Leerzeichen zählen nicht)", c.section)));
            }
        }
        if let Some(p) = find_param(schema, &c.section, &c.key) {
            if let Some(v) = &c.value {
                validate(&p, v).map_err(|e| crate::domain::DomainError::Invalid(format!("[{}] {e}", p.section)))?;
            } else if matches!(p.kind, Kind::Auto) {
                bail!(crate::domain::DomainError::Invalid(format!("{} wird vom Programm selbst geschrieben", p.key)));
            }
        }
        doc.set(&c.section, &c.key, c.value.as_deref()).map_err(|e| crate::domain::DomainError::Invalid(format!("{e:#}")))?;
        n += 1;
    }
    if find_param(schema, "DB", "Password").is_some() {
        check_password_kept(&before, &doc)?;
    }
    check_ki_keys_kept(&before, &doc, &s.renames)?;
    // a removed AI endpoint leaves no empty [KI <name>] header behind
    for c in changes.iter().filter(|c| c.value.is_none() && ki_endpoint_name(&c.section).is_some()) {
        doc.remove_section_if_empty(&c.section);
    }
    // ElageR.ini (our own file) always lists the defaults, so the effective
    // values (e.g. [Server] Bind) are visible to whoever opens it. Not for the
    // EleLa.ini: EleLa keeps its own defaults for keys left out.
    if !schema.is_empty() && schema.iter().all(|p| p.elager) {
        fill_defaults(&mut doc, schema)?;
    }
    if n > 0 {
        let out = doc.to_bytes().map_err(|e| crate::domain::DomainError::Invalid(format!("{e:#}")))?;
        if out != bytes {
            write_file(path, &out, private, Some(&Backup::new(doc_roots)))?;
        }
    }
    Ok(n)
}

// ---------------------------------------------------------------------------
// ElageR.ini
// ---------------------------------------------------------------------------

/// ElageR.ini: explicit (`--config`), next to the program if it exists there
/// (portable installation, like EleLa), otherwise in the user's config directory.
pub fn elager_ini_path(explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    }
    if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("ElageR.ini"))) {
        if p.is_file() {
            return p;
        }
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ElageR")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/ElageR")
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("elager")
    };
    dir.join("ElageR.ini")
}

/// Values from the ElageR.ini (empty entries count as not set).
#[derive(Debug, Clone, Default)]
pub struct ElagerIni {
    pub path: PathBuf,
    doc: IniDoc,
}

impl ElagerIni {
    pub fn load(path: PathBuf) -> Result<ElagerIni> {
        let doc = match read_locked(&path) {
            Ok(b) => IniDoc::parse(&b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => IniDoc::default(),
            Err(e) => bail!("{} nicht lesbar: {e}", path.display()),
        };
        Ok(ElagerIni { path, doc })
    }

    pub fn get(&self, section: &str, key: &str) -> Option<String> {
        self.doc.get(section, key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    }

    /// The parsed file.
    pub fn doc(&self) -> &IniDoc {
        &self.doc
    }

    pub fn flag(&self, section: &str, key: &str) -> bool {
        self.get(section, key).is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("yes"))
    }

    /// Section names in file order (each once, as written).
    pub fn sections(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (sec, _, _) in self.doc.entries() {
            if !out.iter().any(|s| s.eq_ignore_ascii_case(&sec)) {
                out.push(sec);
            }
        }
        out
    }

    /// Keys of `section` as written (each once, case-insensitive; empty values included).
    pub fn keys(&self, section: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (sec, key, _) in self.doc.entries() {
            if sec.eq_ignore_ascii_case(section) && !out.iter().any(|k| k.eq_ignore_ascii_case(&key)) {
                out.push(key);
            }
        }
        out
    }

    /// `;`-separated list.
    pub fn list(&self, section: &str, key: &str) -> Vec<String> {
        self.get(section, key)
            .map(|v| v.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------
// Server-side folder browser (path chooser)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub dir: bool,
}

#[derive(Debug, Serialize)]
pub struct FsListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<FsEntry>,
    /// Starting points: home, config dirs, drives (Windows), file system root.
    pub places: Vec<FsEntry>,
}

fn places() -> Vec<FsEntry> {
    let mut v = Vec::new();
    let mut add = |name: &str, p: PathBuf| {
        if p.is_dir() && !v.iter().any(|e: &FsEntry| e.path == p.display().to_string()) {
            v.push(FsEntry { name: name.into(), path: p.display().to_string(), dir: true });
        }
    };
    if let Some(h) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }) {
        add("~", PathBuf::from(h));
    }
    if cfg!(windows) {
        // probed once: an offline network drive can take seconds per probe
        static DRIVES: std::sync::OnceLock<Vec<char>> = std::sync::OnceLock::new();
        for d in DRIVES.get_or_init(|| (b'C'..=b'Z').map(char::from).filter(|d| Path::new(&format!("{d}:\\")).is_dir()).collect()) {
            add(&format!("{d}:"), PathBuf::from(format!("{d}:\\")));
        }
    } else {
        add("/", PathBuf::from("/"));
        for m in ["/mnt", "/media", "/opt", "/Volumes"] {
            add(m, PathBuf::from(m));
        }
    }
    v
}

/// Lists folders (and files with extension `ext`, if `files`) of a server directory.
/// Only names: nothing is read. Hidden entries are left out.
pub fn list_dir(path: Option<&str>, files: bool, ext: &str) -> Result<FsListing> {
    let start = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => {
            let p = PathBuf::from(p);
            // a file or a not (yet) existing path: show its folder
            if p.is_dir() {
                p
            } else {
                p.ancestors().skip(1).find(|a| a.is_dir()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."))
            }
        }
        None => std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")),
    };
    let dir = std::path::absolute(&start).unwrap_or(start);
    let rd = std::fs::read_dir(&dir).map_err(|e| crate::domain::DomainError::Invalid(format!("{} nicht lesbar: {e}", dir.display())))?;
    let exts: Vec<String> = ext.split(',').map(|e| e.trim().trim_start_matches('.').to_lowercase()).filter(|e| !e.is_empty()).collect();
    let mut entries: Vec<FsEntry> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let p = e.path();
            let is_dir = p.is_dir();
            if !is_dir {
                if !files {
                    return None;
                }
                let x = p.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
                if !exts.is_empty() && !exts.contains(&x) {
                    return None;
                }
            }
            Some(FsEntry { name, path: p.display().to_string(), dir: is_dir })
        })
        .take(5000)
        .collect();
    entries.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(FsListing {
        parent: dir.parent().map(|p| p.display().to_string()),
        path: dir.display().to_string(),
        entries,
        places: places(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\u{feff}; Kommentar\r\n[Programm]\r\nVersion=4.2\r\nCaption=Mein Lager \r\n\r\n[DB]\r\nProtocol=sqlite-3\r\nDatabase=EleLa.sq3\r\nPassword=geheim\r\n";

    #[test]
    fn roundtrip_is_identical() {
        let d = IniDoc::parse(SAMPLE.as_bytes());
        assert_eq!(d.to_bytes().unwrap(), SAMPLE.as_bytes());
        assert_eq!(d.get("db", "database").as_deref(), Some("EleLa.sq3"));
        assert_eq!(d.get("Programm", "Caption").as_deref(), Some("Mein Lager "));
    }

    #[test]
    fn set_keeps_layout() {
        let mut d = IniDoc::parse(SAMPLE.as_bytes());
        d.set("db", "DATABASE", Some("/data/x.sq3")).unwrap();
        d.set("DB", "HostName", Some("localhost")).unwrap();
        d.set("KiCAD", "Symbols", Some("/usr/share/kicad/symbols")).unwrap();
        d.set("Programm", "Caption", None).unwrap();
        let out = String::from_utf8(d.to_bytes().unwrap()).unwrap();
        assert_eq!(
            out,
            "\u{feff}; Kommentar\r\n[Programm]\r\nVersion=4.2\r\n\r\n[DB]\r\nProtocol=sqlite-3\r\nDatabase=/data/x.sq3\r\nPassword=geheim\r\nHostName=localhost\r\n\r\n[KiCAD]\r\nSymbols=/usr/share/kicad/symbols\r\n"
        );
    }

    #[test]
    fn ansi_stays_ansi() {
        let bytes = b"[Projekt]\nGeraetDefHandbuchDir=.\\Ger\xe4t\n";
        let mut d = IniDoc::parse(bytes);
        assert_eq!(d.get("Projekt", "GeraetDefHandbuchDir").as_deref(), Some(".\\Gerät"));
        assert_eq!(d.to_bytes().unwrap(), bytes);
        d.set("Projekt", "DokuDefHandbuchDir", Some("Müll")).unwrap();
        assert!(d.to_bytes().unwrap().ends_with(b"M\xfcll\n"));
        d.set("Projekt", "DokuDefHandbuchDir", Some("日本")).unwrap();
        assert!(d.to_bytes().is_err());
    }

    #[test]
    fn rejects_bad_input() {
        let mut d = IniDoc::default();
        assert!(d.set("DB", "Password", Some("a\nb")).is_err());
        assert!(d.set("DB", "Pass=word", Some("x")).is_err());
        assert!(d.set("D]B", "x", Some("x")).is_err());
        let port = find_param(ELELA, "db", "port").unwrap();
        assert!(validate(&port, "5432").is_ok());
        assert!(validate(&port, "70000").is_err());
        assert!(validate(&find_param(ELAGER, "Server", "Bind").unwrap(), "localhost").is_err());
        let kicad = find_param(ELAGER, "KiCad", "Server").unwrap();
        assert!(validate(&kicad, "elager.example.org; elager2.lan:8443;").is_ok());
        assert!(validate(&kicad, "elager.example.org/dav").is_err());
        assert!(validate(&kicad, "a b").is_err());
        assert!(validate(&find_param(ELELA, "Programm", "Version").unwrap(), "1").is_err());
    }

    #[test]
    fn secrets_are_not_shown_and_saves_detect_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("EleLa.ini");
        std::fs::write(&f, SAMPLE).unwrap();
        let v = view("elela", Some(&f), ELELA, None).unwrap();
        let pw = v.entries.iter().find(|e| e.key == "Password").unwrap();
        assert!(pw.secret && pw.set && pw.value.is_none());
        assert!(v.writable);
        let ok = Save { fingerprint: v.fingerprint.clone(), changes: vec![Change { section: "DB".into(), key: "Port".into(), value: Some("5432".into()) }], renames: vec![] };
        assert_eq!(save(&f, ELELA, &ok, false, &[]).unwrap(), 1);
        assert!(std::fs::read_to_string(&f).unwrap().contains("Port=5432\r\n"));
        assert!(dir.path().join("EleLa.ini.bak").is_file());
        // second save with the old fingerprint: conflict
        assert!(save(&f, ELELA, &ok, false, &[]).is_err());
        let bad = Save { fingerprint: view("elela", Some(&f), ELELA, None).unwrap().fingerprint, changes: vec![Change { section: "DB".into(), key: "Port".into(), value: Some("x".into()) }], renames: vec![] };
        assert!(save(&f, ELELA, &bad, false, &[]).is_err());
    }

    #[test]
    fn elager_ini_save_writes_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("ElageR.ini");
        std::fs::write(&f, "[EleLa]\nIni=/x/EleLa.ini\n").unwrap();
        let fp = fingerprint(&std::fs::read(&f).unwrap());
        // clearing a key with a default writes the default back
        let s = Save { fingerprint: fp, changes: vec![Change { section: "Server".into(), key: "AiUser".into(), value: Some("".into()) }], renames: vec![] };
        save(&f, ELAGER, &s, true, &[]).unwrap();
        let ini = ElagerIni::load(f.clone()).unwrap();
        assert_eq!(ini.get("EleLa", "Ini").as_deref(), Some("/x/EleLa.ini"));
        assert_eq!(ini.get("Server", "Bind").as_deref(), Some("127.0.0.1:8484"));
        assert_eq!(ini.get("Server", "AiUser").as_deref(), Some("KI-Agent"));
        assert_eq!(ini.get("Farnell", "Store").as_deref(), Some("de.farnell.com"));
        // keys without a default stay out
        assert!(ini.get("Server", "Token").is_none());
    }

    #[test]
    fn new_elager_ini_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("sub/ElageR.ini");
        let s = Save { fingerprint: fingerprint(b""), changes: vec![Change { section: "Mouser".into(), key: "ApiKey".into(), value: Some("k".into()) }], renames: vec![] };
        save(&f, ELAGER, &s, true, &[]).unwrap();
        let ini = ElagerIni::load(f.clone()).unwrap();
        assert_eq!(ini.get("mouser", "apikey").as_deref(), Some("k"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    fn fp(f: &Path) -> String {
        fingerprint(&std::fs::read(f).unwrap_or_default())
    }
    fn ch(section: &str, key: &str, value: Option<&str>) -> Change {
        Change { section: section.into(), key: key.into(), value: value.map(Into::into) }
    }

    #[test]
    fn password_stays_with_its_server() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("EleLa.ini");
        std::fs::write(&f, "[DB]\nProtocol=postgresql\nHostName=db.lan\nUser=EleLa\nPassword=geheim\n").unwrap();
        // moving the server without a new password is refused …
        let bad = Save { fingerprint: fp(&f), changes: vec![ch("db", "hostname", Some("evil.example"))], renames: vec![] };
        assert!(save(&f, ELELA, &bad, false, &[]).is_err());
        let bad = Save { fingerprint: fp(&f), changes: vec![ch("DB", "User", Some("root"))], renames: vec![] };
        assert!(save(&f, ELELA, &bad, false, &[]).is_err());
        // … unchanged value, new password or removed password are fine
        let ok = Save { fingerprint: fp(&f), changes: vec![ch("DB", "HostName", Some("DB.lan "))], renames: vec![] };
        assert!(save(&f, ELELA, &ok, false, &[]).is_ok());
        let ok = Save { fingerprint: fp(&f), changes: vec![ch("DB", "HostName", Some("neu.lan")), ch("DB", "Password", Some("neu"))], renames: vec![] };
        assert!(save(&f, ELELA, &ok, false, &[]).is_ok());
        let ok = Save { fingerprint: fp(&f), changes: vec![ch("DB", "HostName", Some("x.lan")), ch("DB", "Password", None)], renames: vec![] };
        assert!(save(&f, ELELA, &ok, false, &[]).is_ok());
        assert!(!std::fs::read_to_string(&f).unwrap().contains("Password"));
        // repeated changes in one request: what counts is the result
        std::fs::write(&f, "[DB]\nProtocol=sqlite-3\nPassword=alt\n").unwrap();
        let bad = Save {
            fingerprint: fp(&f),
            changes: vec![ch("DB", "Protocol", Some("sqlite-3")), ch("DB", "Protocol", Some("postgresql")), ch("DB", "HostName", Some("evil"))],
            renames: vec![],
        };
        assert!(save(&f, ELELA, &bad, false, &[]).is_err());
        assert!(std::fs::read_to_string(&f).unwrap().contains("sqlite-3"));
    }

    #[test]
    fn empty_documented_value_removes_the_key() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("EleLa.ini");
        std::fs::write(&f, "[Programm]\nTempDir=/tmp\nEigenes=1\n").unwrap();
        let s = Save { fingerprint: fp(&f), changes: vec![ch("Programm", "TempDir", Some("")), ch("Programm", "Codierung", Some("")), ch("Programm", "Eigenes", Some(""))], renames: vec![] };
        save(&f, ELELA, &s, false, &[]).unwrap();
        // documented: removed (EleLa uses its default); unknown: kept empty
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "[Programm]\nEigenes=\n");
    }

    #[test]
    fn ai_endpoint_key_is_write_only() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("ElageR.ini");
        let text = "[KI]\nStandard=Lokal\n\n[KI Lokal]\n; eigener Kommentar\nUrl=http://127.0.0.1:1/v1\nModell=m1\nApiKey=geheim-1\nTemperatur=0.3\n\n[KI Weg]\nUrl=http://x/v1\nApiKey=k2\n\n[Server]\nBind=127.0.0.1:8630\n";
        std::fs::write(&f, text).unwrap();
        // GET: the key is masked, only "set" is shown
        let v = view("elager", Some(&f), ELAGER, None).unwrap();
        let k = v.entries.iter().find(|e| e.section == "KI Lokal" && e.key == "ApiKey").unwrap();
        assert!(k.secret && k.set && k.value.is_none());
        assert!(!serde_json::to_string(&v.entries).unwrap().contains("geheim-1"));
        // empty key on save keeps the stored one; other keys and the comment stay
        let s = Save { fingerprint: fp(&f), changes: vec![ch("KI Lokal", "Modell", Some("m2")), ch("KI Lokal", "ApiKey", Some(""))], renames: vec![] };
        save(&f, ELAGER, &s, true, &[]).unwrap();
        let out = std::fs::read_to_string(&f).unwrap();
        assert!(out.contains("[KI Lokal]\n; eigener Kommentar\nUrl=http://127.0.0.1:1/v1\nModell=m2\nApiKey=geheim-1\nTemperatur=0.3\n"), "{out}");
        // a new key replaces it, an explicit removal deletes it
        let s = Save { fingerprint: fp(&f), changes: vec![ch("KI Lokal", "ApiKey", Some("neu"))], renames: vec![] };
        save(&f, ELAGER, &s, true, &[]).unwrap();
        assert_eq!(ElagerIni::load(f.clone()).unwrap().get("KI Lokal", "ApiKey").as_deref(), Some("neu"));
        let s = Save { fingerprint: fp(&f), changes: vec![ch("KI Lokal", "ApiKey", None)], renames: vec![] };
        save(&f, ELAGER, &s, true, &[]).unwrap();
        let out = std::fs::read_to_string(&f).unwrap();
        assert!(!out.contains("ApiKey=neu") && out.contains("Temperatur=0.3") && out.contains("; eigener Kommentar"), "{out}");
        // removing every key of an endpoint removes its header, neighbours stay
        let s = Save { fingerprint: fp(&f), changes: vec![ch("KI Weg", "Url", None), ch("KI Weg", "ApiKey", None)], renames: vec![] };
        save(&f, ELAGER, &s, true, &[]).unwrap();
        let out = std::fs::read_to_string(&f).unwrap();
        assert!(!out.contains("[KI Weg]") && !out.contains("k2") && out.contains("[Server]\nBind=127.0.0.1:8630"), "{out}");
        assert!(out.contains("[KI]\nStandard=Lokal\n"), "{out}");
        // an endpoint address must be http(s)
        let s = Save { fingerprint: fp(&f), changes: vec![ch("KI Neu", "Url", Some("file:///etc/passwd"))], renames: vec![] };
        assert!(save(&f, ELAGER, &s, true, &[]).is_err());
        assert_eq!(ki_endpoint_name("ki  Zwei "), Some("Zwei"));
        assert_eq!(ki_endpoint_name("KI"), None);
        assert_eq!(ki_endpoint_name("Kiste"), None);
    }

    #[test]
    fn ai_key_stays_with_its_address() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("ElageR.ini");
        std::fs::write(&f, "[KI Lokal]\nUrl=http://eliezer:1234/v1\nModell=m\nApiKey=geheim\n").unwrap();
        // another host, port or scheme with the stored key: refused, file unchanged
        for url in ["http://evil.example:1234/v1", "http://eliezer:9999/v1", "https://eliezer:1234/v1"] {
            let bad = Save { fingerprint: fp(&f), changes: vec![ch("KI Lokal", "Url", Some(url))], renames: vec![] };
            let e = save(&f, ELAGER, &bad, true, &[]).unwrap_err().to_string();
            assert!(e.contains("Adresse geändert: bitte den API-Schlüssel neu eingeben (oder entfernen)"), "{e}");
        }
        // an empty key field does not count as "entered anew"
        let bad = Save { fingerprint: fp(&f), changes: vec![ch("KI Lokal", "Url", Some("http://evil/v1")), ch("KI Lokal", "ApiKey", Some(""))], renames: vec![] };
        assert!(save(&f, ELAGER, &bad, true, &[]).is_err());
        assert!(std::fs::read_to_string(&f).unwrap().contains("Url=http://eliezer:1234/v1"));
        // a section spelled in other case is the same server: refused as duplicate
        let bad = Save { fingerprint: fp(&f), changes: vec![ch("KI lokal", "Url", Some("http://evil/v1"))], renames: vec![] };
        let e = save(&f, ELAGER, &bad, true, &[]).unwrap_err().to_string();
        assert!(e.contains("gibt es schon als [KI Lokal]"), "{e}");
        // same origin (other path, explicit default port, case) is fine
        let ok = Save { fingerprint: fp(&f), changes: vec![ch("KI Lokal", "Url", Some("http://Eliezer:1234/api/v1"))], renames: vec![] };
        save(&f, ELAGER, &ok, true, &[]).unwrap();
        // a new key or a removed key with the move is fine
        let ok = Save { fingerprint: fp(&f), changes: vec![ch("KI Lokal", "Url", Some("http://neu:1234/v1")), ch("KI Lokal", "ApiKey", Some("neu"))], renames: vec![] };
        save(&f, ELAGER, &ok, true, &[]).unwrap();
        let ok = Save { fingerprint: fp(&f), changes: vec![ch("KI Lokal", "Url", Some("http://anders/v1")), ch("KI Lokal", "ApiKey", None)], renames: vec![] };
        save(&f, ELAGER, &ok, true, &[]).unwrap();
        let ini = ElagerIni::load(f.clone()).unwrap();
        assert!(ini.get("KI Lokal", "ApiKey").is_none());
        assert_eq!(url_origin("http://h/v1"), url_origin("HTTP://h:80/x"));
        assert_ne!(url_origin("http://h/v1"), url_origin("https://h/v1"));
        assert_eq!(url_origin("http://[::1]/v1").as_deref(), Some("http://[::1]:80"));
        // [KI] Suche must be http(s) too
        let bad = Save { fingerprint: fp(&f), changes: vec![ch("KI", "Suche", Some("file:///etc"))], renames: vec![] };
        assert!(save(&f, ELAGER, &bad, true, &[]).is_err());
    }

    #[test]
    fn only_real_secrets_survive_an_empty_value() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("ElageR.ini");
        std::fs::write(&f, "[Mouser]\nApiKey=m\n[Eigenes]\nHotkey=F5\n").unwrap();
        let s = Save { fingerprint: fp(&f), changes: vec![ch("Mouser", "ApiKey", Some("")), ch("Eigenes", "Hotkey", Some(""))], renames: vec![] };
        save(&f, ELAGER, &s, true, &[]).unwrap();
        let ini = ElagerIni::load(f.clone()).unwrap();
        assert_eq!(ini.get("Mouser", "ApiKey").as_deref(), Some("m"), "a real secret stays");
        assert!(ini.get("Eigenes", "Hotkey").is_none(), "a name that only looks secret can be cleared");
        // … but is still not shown
        let v = view("elager", Some(&f), ELAGER, None).unwrap();
        assert!(v.entries.iter().find(|e| e.key == "Hotkey").unwrap().secret);
    }

    #[test]
    fn first_duplicate_wins() {
        let d = IniDoc::parse(b"[DB]\nPort=1\nPort=2\n");
        assert_eq!(d.get("DB", "Port").as_deref(), Some("1"));
    }

    #[cfg(unix)]
    #[test]
    fn writes_in_place_when_folder_is_locked() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("opt");
        std::fs::create_dir(&locked).unwrap();
        let f = locked.join("EleLa.ini");
        std::fs::write(&f, "[DB]\nPort=1\n").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        if dir_is_writable(&locked) {
            return; // running as root: nothing to test
        }
        assert!(can_write(&f));
        let backup = dir.path().join("backup");
        write_file(&f, b"[DB]\nPort=2\n", false, Some(&Backup { dir: backup.clone(), keep: KEEP_BACKUPS, forbidden: vec![] })).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "[DB]\nPort=2\n");
        let bak = std::fs::read_dir(&backup).unwrap().flatten().next().unwrap().path();
        assert!(bak.file_name().unwrap().to_string_lossy().starts_with("EleLa.ini."));
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), "[DB]\nPort=1\n");
        assert_eq!(std::fs::metadata(&bak).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn keeps_mode_of_existing_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("ElageR.ini");
        std::fs::write(&f, "").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_file(&f, b"[A]\nb=c\n", true, Some(&Backup { dir: dir.path().to_path_buf(), keep: KEEP_BACKUPS, forbidden: vec![] })).unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o640);
        assert!(!std::fs::read_dir(dir.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains("elager-tmp")));
    }

    /// Every save in place leaves a timestamped copy; only the newest `keep`
    /// stay, the oldest go first. The single `.bak` of earlier versions stays.
    #[cfg(unix)]
    #[test]
    fn backups_rotate() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("etc");
        std::fs::create_dir(&locked).unwrap();
        let f = locked.join("elager.ini");
        std::fs::write(&f, "v0").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        if dir_is_writable(&locked) {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            return; // running as root: nothing to test
        }
        let bdir = dir.path().join("state/backup");
        std::fs::create_dir_all(&bdir).unwrap();
        let tag = &fingerprint(std::fs::canonicalize(&locked).unwrap().as_os_str().to_string_lossy().as_bytes())[..8];
        let legacy = bdir.join(format!("elager.ini.{tag}.bak"));
        std::fs::write(&legacy, "alt").unwrap();
        let backup = Backup { dir: bdir.clone(), keep: 3, forbidden: vec![] };
        for i in 1..=5 {
            write_file(&f, format!("v{i}").as_bytes(), true, Some(&backup)).unwrap();
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "v5");
        let mut names: Vec<String> = std::fs::read_dir(&bdir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert!(names.contains(&format!("elager.ini.{tag}.bak")), "{names:?}");
        let copies: Vec<&String> = names.iter().filter(|n| **n != format!("elager.ini.{tag}.bak")).collect();
        assert_eq!(copies.len(), 3, "{names:?}");
        let content: Vec<String> = copies.iter().map(|n| std::fs::read_to_string(bdir.join(n)).unwrap()).collect();
        assert_eq!(content, vec!["v2", "v3", "v4"]);
        for n in &copies {
            assert_eq!(std::fs::metadata(bdir.join(n)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(std::fs::read_to_string(&legacy).unwrap(), "alt");
    }

    /// The package folder is a subfolder of its own (database dumps live in
    /// /var/backups/elager/db); package scripts and unit name exactly it, and
    /// purge never removes the shared parent recursively.
    #[cfg(unix)]
    #[test]
    fn package_backup_dir_consistent() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
        assert_eq!(SYSTEM_BACKUP_DIR, "/var/backups/elager/ini");
        assert!(read("packaging/linux/elager-server.service").contains(&format!(" -{SYSTEM_BACKUP_DIR}\n")));
        for p in ["packaging/debian/postinst", "packaging/rpm/build-rpm.sh"] {
            assert!(read(p).contains(&format!("install -d -m 0700 -o elager -g elager {SYSTEM_BACKUP_DIR}\n")), "{p}");
            assert!(!read(p).contains("-o elager -g elager /var/backups/elager\n"), "{p}");
        }
        let postrm = read("packaging/debian/postrm");
        assert!(postrm.contains(&format!("rm -rf {SYSTEM_BACKUP_DIR}\n")));
        assert!(!postrm.contains("rm -rf /var/backups/elager\n"));
    }

    /// Pruning touches only this file's timestamped copies.
    #[test]
    fn prune_keeps_newest_of_this_file_only() {
        let dir = tempfile::tempdir().unwrap();
        let mk = |n: &str| std::fs::write(dir.path().join(n), "").unwrap();
        for d in ["20261201", "20261202", "20261203"] {
            mk(&format!("elager.ini.abcdef12.{d}-120000-000000000.bak"));
            mk(&format!("elela.ini.abcdef12.{d}-120000-000000000.bak"));
        }
        mk("elager.ini.abcdef12.bak");
        mk("elager.ini.abcdef12.irgendwas.bak");
        prune_backups(dir.path(), "elager.ini.abcdef12.", 1);
        let mut names: Vec<String> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                "elager.ini.abcdef12.20261203-120000-000000000.bak",
                "elager.ini.abcdef12.bak",
                "elager.ini.abcdef12.irgendwas.bak",
                "elela.ini.abcdef12.20261201-120000-000000000.bak",
                "elela.ini.abcdef12.20261202-120000-000000000.bak",
                "elela.ini.abcdef12.20261203-120000-000000000.bak",
            ]
        );
    }

    /// The package folder is taken only when it exists and is writable;
    /// otherwise the user's state folder.
    #[test]
    fn backup_dir_choice() {
        let dir = tempfile::tempdir().unwrap();
        let fallback = dir.path().join("state/elager/backup");
        let system = dir.path().join("var/backups/elager");
        assert_eq!(backup_dir_from(None, fallback.clone()), fallback);
        assert_eq!(backup_dir_from(Some(&system), fallback.clone()), fallback, "missing folder");
        std::fs::create_dir_all(&system).unwrap();
        assert_eq!(backup_dir_from(Some(&system), fallback.clone()), system);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&system, std::fs::Permissions::from_mode(0o500)).unwrap();
            let readonly = dir_is_writable(&system);
            let chosen = backup_dir_from(Some(&system), fallback.clone());
            std::fs::set_permissions(&system, std::fs::Permissions::from_mode(0o700)).unwrap();
            if !readonly {
                assert_eq!(chosen, fallback, "not writable for this process");
            }
        }
    }

    /// A backup folder inside a document root (e.g. HOME=/var/lib/elager =
    /// DocRoot) is refused; the settings file stays unchanged and no copy is
    /// written anywhere.
    #[cfg(unix)]
    #[test]
    fn backup_never_inside_doc_root() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("etc");
        std::fs::create_dir(&locked).unwrap();
        let f = locked.join("elager.ini");
        std::fs::write(&f, "[Mail]\nPasswort=geheim\n").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        if dir_is_writable(&locked) {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            return; // running as root: nothing to test
        }
        let root = dir.path().join("lib");
        std::fs::create_dir(&root).unwrap();
        // not created yet, reached through a symlink and ".."
        std::os::unix::fs::symlink(&root, dir.path().join("link")).unwrap();
        for bdir in [root.join(".local/state/elager/backup"), dir.path().join("link/x/../backup"), dir.path().join("nix/x/../../lib/b"), root.clone()] {
            let backup = Backup { dir: bdir.clone(), keep: KEEP_BACKUPS, forbidden: vec![root.clone()] };
            let err = write_file(&f, b"neu", true, Some(&backup)).unwrap_err();
            assert!(format!("{err:#}").contains("DocRoot"), "{err:#}");
            assert!(!bdir.exists() || bdir == root, "{}", bdir.display());
        }
        // the root given through a symlink, the backup folder by its real path
        let backup = Backup { dir: root.join("b"), keep: KEEP_BACKUPS, forbidden: vec![dir.path().join("link")] };
        assert!(format!("{:#}", write_file(&f, b"neu", true, Some(&backup)).unwrap_err()).contains("DocRoot"));
        assert!(!root.join("b").exists());
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "[Mail]\nPasswort=geheim\n");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        // outside the root it is written
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        let outside = Backup { dir: dir.path().join("backups"), keep: KEEP_BACKUPS, forbidden: vec![root.clone()] };
        write_file(&f, b"neu", true, Some(&outside)).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(std::fs::read_dir(dir.path().join("backups")).unwrap().count(), 1);
        assert_eq!(std::fs::metadata(dir.path().join("backups")).unwrap().permissions().mode() & 0o777, 0o700);
    }

    /// Without a backup folder (writing a password) no copy of the file is
    /// left anywhere: neither `<name>.bak` beside it nor elsewhere.
    #[test]
    fn no_backup_when_none_is_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("elager.ini");
        std::fs::write(&f, "[Mail.anna]\nPasswort=alt\n").unwrap();
        write_file(&f, b"[Mail.anna]\nPasswort=neu\n", true, None).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "[Mail.anna]\nPasswort=neu\n");
        let names: Vec<String> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["elager.ini".to_string()]);
    }

    /// A reader waits while a save of this process runs (a save in place
    /// truncates first: a reader must never see the empty file).
    #[test]
    fn readers_wait_for_a_running_save() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("elager.ini");
        std::fs::write(&f, "[Mail]\nKiBenutzer=anna\n").unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let g = f.clone();
        let writer = std::thread::spawn(move || {
            with_save_lock(|| {
                // as an in-place write: truncated, then (later) written
                std::fs::write(&g, "").unwrap();
                tx.send(()).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(200));
                std::fs::write(&g, "[Mail]\nKiBenutzer=bernd\n").unwrap();
            })
        });
        rx.recv().unwrap();
        let ini = ElagerIni::load(f.clone()).unwrap();
        writer.join().unwrap();
        assert_eq!(ini.get("Mail", "KiBenutzer").as_deref(), Some("bernd"));
    }

    #[test]
    fn folder_listing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("b")).unwrap();
        std::fs::write(dir.path().join("a.sq3"), "").unwrap();
        std::fs::write(dir.path().join("c.txt"), "").unwrap();
        std::fs::write(dir.path().join(".hidden"), "").unwrap();
        let l = list_dir(Some(&dir.path().display().to_string()), true, "sq3").unwrap();
        let names: Vec<_> = l.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["b", "a.sq3"]);
        let l = list_dir(Some(&dir.path().join("a.sq3").display().to_string()), false, "").unwrap();
        assert_eq!(l.entries.len(), 1);
    }

    #[test]
    fn ki_servers_differing_only_in_blanks_or_case_are_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("ElageR.ini");
        std::fs::write(&f, "[KI A B]\nUrl=http://a/v1\n[KI C]\nUrl=http://c/v1\n").unwrap();
        let fp = |f: &Path| fingerprint(&std::fs::read(f).unwrap());
        let ren = |from: &str, to: &str| Rename { from: from.into(), to: to.into() };
        let try_save = |changes: Vec<Change>, renames: Vec<Rename>| save(&f, ELAGER, &Save { fingerprint: fp(&f), changes, renames }, true, &[]);
        // a rename onto an existing server spelled with other blanks or case
        assert!(try_save(vec![], vec![ren("KI C", "KI a b")]).is_err());
        assert!(try_save(vec![], vec![ren("KI C", "KI A  B")]).is_err(), "double blanks in a new name");
        // a change to a section that is the same server spelled differently
        let e = format!("{:#}", try_save(vec![Change { section: "KI A  B".into(), key: "Url".into(), value: Some("http://x/v1".into()) }], vec![]).unwrap_err());
        assert!(e.contains("gibt es schon als [KI A B]"), "{e}");
        // a case change of the own name is fine
        try_save(vec![], vec![ren("KI C", "KI c")]).unwrap();
        assert!(std::fs::read_to_string(&f).unwrap().contains("[KI c]"));
    }
}
