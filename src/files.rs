// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Access to documents EleLa references by path (project folders, PDFs, datasheets).
//!
//! EleLa stores paths as the Windows client saw them (`\\PDC\Users\…`, `H:\…`,
//! `($P)\Projekt\`). ElagER resolves them in three steps:
//! 1. `($P)` is replaced by the project directory (`param` "VerzProjekt"),
//!    `($B)` by the parts directory ("VerzBauteil").
//! 2. `--path-map FROM=TO` rewrites prefixes (case-insensitive, `\` and `/` equal).
//! 3. The result must lie inside one of the `--doc-root` directories (after resolving
//!    symlinks and `..`). Without `--doc-root` no file is served at all.
//!
//! `($H)` stands for the manuals folder (`--manual-dir`, ElageR.ini `[Dateien] Handbuch`),
//! a local folder of the machine ElagER runs on; it is a document root by itself.
//! Clients never see local paths: they ask for the EleLa path and ElagER serves the
//! file, so `/` versus `\` is settled here, per platform. Paths chosen on the server
//! go back into the database in EleLa's form ([`FileAccess::stored`]).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct FileAccess {
    /// Canonical directories files may be served from.
    pub roots: Vec<PathBuf>,
    /// Prefix rewrites, normalised to `/` and sorted longest first.
    pub maps: Vec<(String, String)>,
    /// Read-only copies of released project revisions (ElagER's cache), served
    /// like a document root but not offered as one.
    pub snapshots: Option<PathBuf>,
    /// Canonical manuals folder that `($H)` stands for; also a document root.
    pub handbuch: Option<PathBuf>,
    /// Canonical folder uploaded project ZIPs are unpacked into (`--project-root`,
    /// `[Dateien] ProjektRoot`); inside a document root, never hidden.
    pub project_root: Option<PathBuf>,
    /// Why a configured project root is not usable (shown instead of the upload).
    pub project_root_error: Option<String>,
    /// Canonical folders WebDAV may write below (`[Dateien] DavSchreibbar`); without
    /// any, WebDAV is read-only.
    pub dav_writable: Vec<PathBuf>,
    /// The users' own KiCad libraries under git (server mode, `[Dateien] Library`):
    /// served at `/git/library.git`, checkout is `${ELAGER_LIB}`.
    pub library: Option<crate::library::Library>,
    /// Project folders below `project_root` are served as git repositories at
    /// `/git/projects/<id>.git` (server mode only, [`crate::projectgit`]).
    pub project_git: bool,
    /// Canonical folder of the projects' firmware repositories (bare,
    /// `<id>.git`), served at `/git/projects/<id>/firmware.git` (server mode
    /// only, [`crate::firmwaregit`]); never served as files, also when it lies
    /// inside a document root.
    pub firmware_root: Option<PathBuf>,
    /// Canonical folder of the files attached to releases (server mode only,
    /// [`crate::releasefiles`]); served only through their own REST endpoints
    /// (login), never as files, also when it lies inside a document root.
    pub release_root: Option<PathBuf>,
    /// Canonical folder of the issued invoices (`domain::invoice::Store`); served
    /// only through the invoice endpoints, never as files.
    pub invoice_root: Option<PathBuf>,
}

/// Directory placeholders EleLa uses at the start of a path.
#[derive(Debug, Clone, Default)]
pub struct Placeholders {
    pub projekt: Option<String>,
    pub bauteil: Option<String>,
}

fn norm(s: &str) -> String {
    s.replace('\\', "/")
}

/// A path in the separators of this platform: `\` on Windows (`//PDC/x` becomes the
/// UNC path `\\PDC\x`), `/` elsewhere.
fn native(s: &str) -> String {
    if cfg!(windows) {
        s.replace('/', "\\")
    } else {
        s.to_string()
    }
}

/// Path as text without Windows' verbatim prefix (`\\?\C:\…`, `\\?\UNC\srv\…`)
/// that `canonicalize` adds there.
pub(crate) fn plain(p: &Path) -> String {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or_else(|| s.into_owned())
}

/// Splits `FROM=TO`. Either side may hold a '=' (gvfs: `smb-share:server=…,share=…`):
/// the split is the first '=' followed by an absolute path or a placeholder, else the last.
fn split_map(m: &str) -> Option<(&str, &str)> {
    let looks_abs = |t: &str| {
        let t = t.trim_start();
        let b = t.as_bytes();
        t.starts_with('/') || t.starts_with('\\') || t.starts_with("($") || (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic())
    };
    m.match_indices('=')
        .map(|(i, _)| i)
        .find(|&i| looks_abs(&m[i + 1..]))
        .or_else(|| m.rfind('='))
        .map(|i| (&m[..i], &m[i + 1..]))
}

/// Local-side prefix match: case-insensitive on Windows only.
fn starts_with_dir_local(s: &str, prefix: &str) -> bool {
    if cfg!(windows) {
        starts_with_dir_ci(s, prefix)
    } else {
        s.starts_with(prefix) && (prefix.ends_with('/') || s.len() == prefix.len() || s[prefix.len()..].starts_with('/'))
    }
}

/// EleLa's Windows forms: UNC, drive letter, placeholder.
fn windows_form(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with("//") || p.starts_with("($") || (b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic())
}

/// Case-insensitive prefix test that never cuts inside a UTF-8 character.
fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

/// Prefix match that ends at a folder boundary (`\\PDC\Users` ≠ `\\PDC\UsersOld`).
fn starts_with_dir_ci(s: &str, prefix: &str) -> bool {
    starts_with_ci(s, prefix)
        && (prefix.ends_with('/') || s.len() == prefix.len() || s[prefix.len()..].starts_with('/'))
}

impl FileAccess {
    pub fn new(roots: &[PathBuf], maps: &[String]) -> anyhow::Result<FileAccess> {
        let mut out = FileAccess::default();
        for r in roots {
            let c = std::fs::canonicalize(r)
                .map_err(|e| anyhow::anyhow!("--doc-root {}: {e}", r.display()))?;
            if !c.is_dir() {
                anyhow::bail!("--doc-root {} ist kein Verzeichnis", r.display());
            }
            out.roots.push(c);
        }
        for m in maps {
            let (from, to) = split_map(m)
                .filter(|(f, t)| !f.trim().is_empty() && !t.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("--path-map erwartet VON=NACH, erhalten: {m}"))?;
            out.maps.push((norm(from.trim()), norm(to.trim())));
        }
        out.maps.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        Ok(out)
    }

    pub fn enabled(&self) -> bool {
        !self.roots.is_empty()
    }

    /// Sets the manuals folder `($H)` and serves it as a document root.
    pub fn with_handbuch(mut self, dir: &Path) -> anyhow::Result<FileAccess> {
        let c = std::fs::canonicalize(dir).map_err(|e| anyhow::anyhow!("--manual-dir {}: {e}", dir.display()))?;
        if !c.is_dir() {
            anyhow::bail!("--manual-dir {} ist kein Verzeichnis", dir.display());
        }
        if !self.roots.contains(&c) {
            self.roots.push(c.clone());
        }
        self.handbuch = Some(c);
        Ok(self)
    }

    /// Sets the folder project ZIPs are unpacked into. It must lie inside a document
    /// root (so the projects are served and listed) and have no hidden component
    /// below it; a missing folder is created then. Never fails: an unusable folder
    /// leaves the upload switched off, with the reason in `project_root_error`.
    pub fn with_project_root(mut self, dir: &Path) -> FileAccess {
        match self.check_project_root(dir) {
            Ok(c) => {
                self.project_root = Some(c);
                self.project_root_error = None;
            }
            Err(e) => {
                tracing::warn!("Projektordner-Ablage ausgeschaltet: {e}");
                self.project_root = None;
                self.project_root_error = Some(e);
            }
        }
        self
    }

    fn check_project_root(&self, dir: &Path) -> Result<PathBuf, String> {
        let shown = dir.display();
        let hidden = |p: &Path| p.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'));
        let below_root = |c: &Path| self.roots.iter().find_map(|r| c.strip_prefix(r).ok().map(Path::to_path_buf));
        if !dir.exists() {
            // created only where the plain path already names a place inside a root
            let abs = std::path::absolute(dir).map_err(|e| format!("ProjektRoot {shown}: {e}"))?;
            if abs.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                return Err(format!("ProjektRoot {shown} enthält „..“"));
            }
            let mut existing = abs.as_path();
            while !existing.exists() {
                existing = existing.parent().ok_or_else(|| format!("ProjektRoot {shown}: kein vorhandener Oberordner"))?;
            }
            let base = std::fs::canonicalize(existing).map_err(|e| format!("ProjektRoot {shown}: {e}"))?;
            let rest = abs.strip_prefix(existing).unwrap_or(Path::new(""));
            let full = base.join(rest);
            match below_root(&full) {
                Some(r) if !hidden(&r) => {}
                _ => return Err(format!("ProjektRoot {shown} liegt nicht in einem DocRoot-Ordner (oder ist versteckt)")),
            }
            let mut b = std::fs::DirBuilder::new();
            b.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o750);
            b.create(&full).map_err(|e| format!("ProjektRoot {shown} lässt sich nicht anlegen: {e}"))?;
        }
        let c = std::fs::canonicalize(dir).map_err(|e| format!("ProjektRoot {shown}: {e}"))?;
        if !c.is_dir() {
            return Err(format!("ProjektRoot {shown} ist kein Ordner"));
        }
        if Some(&c) == self.snapshots.as_ref() || self.snapshots.as_ref().is_some_and(|s| c.starts_with(s)) {
            return Err(format!("ProjektRoot {shown} liegt im Zwischenspeicher der Revisionen"));
        }
        match below_root(&c) {
            Some(r) if !hidden(&r) && !hidden_on_windows(&c) => Ok(c),
            Some(_) => Err(format!("ProjektRoot {shown} ist ein versteckter Ordner")),
            None => Err(format!("ProjektRoot {shown} liegt nicht in einem DocRoot-Ordner – ihn unter [Dateien] DocRoot (--doc-root) freigeben")),
        }
    }

    /// Sets the folders WebDAV may write below. Each must be an existing folder
    /// inside a document root and not hidden ([`FileAccess::allowed`]); the others are
    /// left out, with a message each (for the log).
    pub fn with_dav_writable(mut self, dirs: &[PathBuf]) -> (FileAccess, Vec<String>) {
        let mut warnings = Vec::new();
        for d in dirs {
            match std::fs::canonicalize(d) {
                Ok(c) if c.is_dir() && self.roots.iter().any(|r| c.starts_with(r)) && self.allowed(&c) => {
                    if !self.dav_writable.contains(&c) {
                        self.dav_writable.push(c);
                    }
                }
                Ok(_) => warnings.push(format!(
                    "DavSchreibbar {}: kein Ordner innerhalb eines freigegebenen Ordners (DocRoot) oder versteckt – ignoriert",
                    d.display()
                )),
                Err(e) => warnings.push(format!("DavSchreibbar {}: {e} – ignoriert", d.display())),
            }
        }
        (self, warnings)
    }

    /// Enables the revision copies below `dir` (created if missing).
    pub fn with_snapshots(mut self, dir: &Path) -> FileAccess {
        if std::fs::create_dir_all(dir).is_ok() {
            self.snapshots = std::fs::canonicalize(dir).ok();
        }
        self
    }

    /// Turns an EleLa path into a local path (no access check yet).
    pub fn translate(&self, raw: &str, ph: &Placeholders) -> Option<PathBuf> {
        let mut s = raw.trim().trim_matches('"').to_string();
        if let Some(rest) = s.strip_prefix("file://") {
            s = rest.to_string();
        }
        if starts_with_ci(&s, "($H)") {
            if let Some(h) = &self.handbuch {
                // a local path already: no --path-map applies to it
                let rest = norm(s[4..].trim_start_matches(['\\', '/']));
                let base = norm(&plain(h));
                let joined = format!("{}/{}", base.trim_end_matches('/'), rest);
                let p = PathBuf::from(native(joined.trim_end_matches('/')));
                return p.is_absolute().then_some(p);
            }
        }
        for (token, val) in [("($P)", &ph.projekt), ("($B)", &ph.bauteil)] {
            if starts_with_ci(&s, token) {
                // Without a value in EleLa's settings a --path-map for "($P)" may still apply.
                if let Some(base) = val.as_deref().filter(|v| !v.trim().is_empty()) {
                    let rest = s[token.len()..].trim_start_matches(['\\', '/']);
                    s = format!("{}/{}", base.trim_end_matches(['\\', '/']), rest);
                }
            }
        }
        let mut s = norm(&s);
        for (from, to) in &self.maps {
            if starts_with_dir_ci(&s, from) {
                s = format!("{}{}", to, &s[from.len()..]);
                break;
            }
        }
        if s.starts_with("($") {
            return None; // placeholder without value or mapping
        }
        let s = s.trim_end_matches('/').to_string() + if s == "/" { "/" } else { "" };
        let p = PathBuf::from(native(&s));
        p.is_absolute().then_some(p)
    }

    /// The form a local path is stored in the database, readable by EleLa on Windows:
    /// below the manuals folder `($H)\…`, below the project or parts folder `($P)\…` /
    /// `($B)\…`, else the path a `--path-map` maps to it (`\\PDC\Users\…`, `H:\…`).
    /// Windows forms get `\`. None when nothing applies (the caller keeps the path chosen).
    pub fn stored(&self, local: &str, ph: &Placeholders) -> Option<String> {
        let l = norm(&plain(Path::new(local.trim())));
        let rel = |base: &str| -> Option<String> {
            let b = base.trim_end_matches('/');
            (!b.is_empty() && starts_with_dir_local(&l, b)).then(|| l[b.len()..].trim_start_matches('/').to_string())
        };
        let join = |token: &str, rest: String| if rest.is_empty() { format!("{token}\\") } else { format!("{token}\\{}", rest.replace('/', "\\")) };
        if let Some(rest) = self.handbuch.as_deref().and_then(|h| rel(&norm(&plain(h)))) {
            return Some(join("($H)", rest));
        }
        for (token, val) in [("($P)", &ph.projekt), ("($B)", &ph.bauteil)] {
            let local_base = val.as_deref().filter(|v| !v.trim().is_empty()).and_then(|v| self.translate(v, &Placeholders::default()));
            if let Some(rest) = local_base.and_then(|b| rel(&norm(&plain(&b)))) {
                return Some(join(token, rest));
            }
        }
        // the longest local prefix; among equal ones a form EleLa on Windows reads
        // (placeholder, UNC, drive) before a Unix one such as a gvfs mount
        let mut maps: Vec<&(String, String)> = self.maps.iter().collect();
        maps.sort_by_key(|(from, to)| (std::cmp::Reverse(to.trim_end_matches('/').len()), !windows_form(from)));
        for (from, to) in maps {
            if let Some(rest) = rel(to) {
                if from.starts_with("($") && from.len() == 4 {
                    return Some(join(from, rest));
                }
                let out = if rest.is_empty() { from.clone() } else { format!("{}/{rest}", from.trim_end_matches('/')) };
                return Some(if windows_form(from) { out.replace('/', "\\") } else { out });
            }
        }
        None
    }

    /// Local, existing path inside a document root – or None.
    pub fn resolve(&self, raw: &str, ph: &Placeholders) -> Option<PathBuf> {
        let p = self.translate(raw, ph)?;
        let c = std::fs::canonicalize(&p).ok()?;
        self.allowed(&c).then_some(c)
    }

    /// Inside a root, no hidden component (`.git`, `.ssh`, `.env` …) below it, and
    /// not a settings or database file (EleLa.ini holds the database password,
    /// ElageR.ini the API keys).
    pub fn allowed(&self, canonical: &Path) -> bool {
        if canonical.file_name().is_some_and(|n| sensitive_name(&n.to_string_lossy())) && !canonical.is_dir() {
            return false;
        }
        if hidden_on_windows(canonical) {
            return false;
        }
        // the firmware repositories go out over git only (login, push rules)
        if self.firmware_root.as_ref().is_some_and(|f| canonical.starts_with(f)) {
            return false;
        }
        // release files go out through /api/projects/…/files only
        if self.release_root.as_ref().is_some_and(|f| canonical.starts_with(f)) {
            return false;
        }
        // invoices go out through /api/sales/invoices/…/pdf only
        if self.invoice_root.as_ref().is_some_and(|f| canonical.starts_with(f)) {
            return false;
        }
        self.roots.iter().chain(self.snapshots.iter()).any(|r| {
            canonical.strip_prefix(r).is_ok_and(|rest| {
                !rest.components().any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
            })
        })
    }
}

/// Files never served, even inside a document root: settings (with passwords and
/// keys), their backups and temp files, database files.
pub fn sensitive_name(name: &str) -> bool {
    crate::gitpaths::sensitive_name(name)
}

/// Windows: hidden or system entries and anything below `AppData` (browser
/// profiles, tokens) are never served, like dot-folders on Unix.
#[cfg(windows)]
fn hidden_on_windows(p: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    p.components().any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case("AppData"))
        || std::fs::metadata(p).is_ok_and(|m| m.file_attributes() & (HIDDEN | SYSTEM) != 0)
}
#[cfg(not(windows))]
fn hidden_on_windows(_: &Path) -> bool {
    false
}

/// Longest single file or folder name written by [`save_upload`] (characters).
const SEGMENT_MAX: usize = 120;

/// Largest document accepted by [`save_upload`].
pub const UPLOAD_MAX: usize = 64 * 1024 * 1024;

/// File types that may be uploaded into the manuals folder. No HTML or SVG: they
/// would be served from ElagER's own origin and could run script there.
const UPLOAD_EXTS: [&str; 18] = [
    "pdf", "png", "jpg", "jpeg", "gif", "webp", "txt", "csv", "md", "doc", "docx", "xls", "xlsx", "odt", "ods", "zip", "step", "stp",
];

/// One path segment safe on Windows, macOS and Linux: no separators, no characters
/// Windows forbids, no leading dot, no trailing dot or space. None if nothing is left.
fn safe_segment(s: &str) -> Option<String> {
    let cleaned: String = s
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    let mut cleaned = cleaned.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    // long names: cut the stem (keeping the extension) to stay within path limits
    if cleaned.chars().count() > SEGMENT_MAX {
        let (stem, ext) = match cleaned.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && e.chars().count() <= 8 => (s.to_string(), format!(".{e}")),
            _ => (cleaned.clone(), String::new()),
        };
        let keep = SEGMENT_MAX.saturating_sub(ext.chars().count());
        cleaned = format!("{}{ext}", stem.chars().take(keep).collect::<String>().trim_end_matches(['.', ' ']));
    }
    // Windows device names, also with trailing spaces before the extension ("CON .pdf")
    let upper = cleaned.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = |p: &str| upper.strip_prefix(p).is_some_and(|d| d.chars().count() == 1 && d.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c)));
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT");
    (!cleaned.is_empty() && !reserved).then_some(cleaned)
}

/// Stores an uploaded document below `dir` (the manuals folder) in the subfolders
/// `sub` (e.g. the part's type path), created as needed. Never overwrites: the same
/// content already there is reused, other content gets ` (2)`, ` (3)` … Returns the
/// file and whether an existing one was reused.
pub fn save_upload(dir: &Path, sub: &[String], name: &str, bytes: &[u8]) -> anyhow::Result<(PathBuf, bool)> {
    use std::io::Write;
    if bytes.is_empty() {
        anyhow::bail!("Die Datei ist leer");
    }
    if bytes.len() > UPLOAD_MAX {
        anyhow::bail!("Die Datei ist zu groß (höchstens {} MB)", UPLOAD_MAX / 1_048_576);
    }
    // only the file name, whatever path the browser sent
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let file = safe_segment(base).ok_or_else(|| anyhow::anyhow!("Ungültiger Dateiname: {name}"))?;
    let (stem, ext) = match file.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), e.to_ascii_lowercase()),
        _ => anyhow::bail!("Dateiname ohne Endung: {file}"),
    };
    if !UPLOAD_EXTS.contains(&ext.as_str()) || sensitive_name(&file) {
        anyhow::bail!("Dateityp .{ext} wird nicht abgelegt (erlaubt: {})", UPLOAD_EXTS.join(", "));
    }
    let root = std::fs::canonicalize(dir).map_err(|e| anyhow::anyhow!("Handbuch-Ordner {}: {e}", dir.display()))?;
    let mut target = root.clone();
    for s in sub.iter().filter_map(|s| safe_segment(s)) {
        target.push(s);
    }
    std::fs::create_dir_all(&target).map_err(|e| anyhow::anyhow!("Ordner {} lässt sich nicht anlegen: {e}", target.display()))?;
    // a symlinked subfolder must not lead out of the manuals folder
    let target = std::fs::canonicalize(&target)?;
    if !target.starts_with(&root) {
        anyhow::bail!("Zielordner liegt außerhalb des Handbuch-Ordners");
    }
    for n in 1..=100 {
        let candidate = target.join(if n == 1 { file.clone() } else { format!("{stem} ({n}).{ext}") });
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(mut f) => {
                // a folder swapped for a symlink after the check: the file must still be inside
                if !std::fs::canonicalize(&candidate).is_ok_and(|c| c.starts_with(&root)) {
                    drop(f);
                    let _ = std::fs::remove_file(&candidate);
                    anyhow::bail!("Zielordner liegt außerhalb des Handbuch-Ordners");
                }
                if let Err(e) = f.write_all(bytes).and_then(|_| f.sync_all()) {
                    drop(f);
                    let _ = std::fs::remove_file(&candidate);
                    anyhow::bail!("Datei lässt sich nicht schreiben: {e}");
                }
                return Ok((candidate, false));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                // same content already stored: use it instead of a copy
                let same = std::fs::symlink_metadata(&candidate).is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64)
                    && std::fs::read(&candidate).is_ok_and(|b| b == bytes);
                if same {
                    return Ok((candidate, true));
                }
            }
            Err(e) => anyhow::bail!("Datei lässt sich nicht anlegen: {e}"),
        }
    }
    anyhow::bail!("Zu viele Dateien namens {file} im Zielordner")
}

/// Rough file category for the GUI and the AI: pdf, kicad, gerber, image, cad, doc, archive, other.
pub fn classify(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "pdf" => "pdf",
        "kicad_pro" | "kicad_sch" | "kicad_pcb" | "kicad_sym" | "kicad_mod" | "kicad_prl" | "kicad_dru"
        | "kicad_wks" | "pro" | "sch" | "lib" | "net" | "dcm" => "kicad",
        "gbr" | "gbrjob" | "gtl" | "gbl" | "gto" | "gbo" | "gts" | "gbs" | "gtp" | "gbp" | "gko" | "gml"
        | "gtd" | "gbd" | "gta" | "gba" | "drl" | "xln" | "exc" => "gerber",
        // Protel: inner layers G1…, mechanical layers GM1…, planes GP1…
        e if ["g", "gm", "gp"].iter().any(|p| e.strip_prefix(p).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))) => "gerber",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" => "image",
        "step" | "stp" | "stl" | "wrl" | "3mf" | "f3d" | "fcstd" | "dxf" | "glb" | "obj" | "sc" => "cad",
        "zip" | "7z" | "rar" | "tar" | "gz" => "archive",
        "txt" | "md" | "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "csv" | "rtf" => "doc",
        _ => "other",
    }
}

/// Recursively collects files below `dir` (depth-limited, hidden entries skipped).
pub fn find_files(fa: &FileAccess, dir: &Path, max_depth: usize, limit: usize) -> Vec<(PathBuf, std::fs::Metadata)> {
    let mut out = Vec::new();
    let mut visited = std::collections::HashSet::new();
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((d, depth)) = stack.pop() {
        // each directory once (symlink loops), and not unbounded many
        if !visited.insert(d.clone()) || visited.len() > 20_000 {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(ft) = e.file_type() else { continue };
            let Ok(c) = std::fs::canonicalize(e.path()) else { continue };
            if !fa.allowed(&c) {
                continue;
            }
            let Ok(m) = std::fs::metadata(&c) else { continue };
            if m.is_dir() {
                // symlinked folders are not descended into
                if !ft.is_symlink() && depth + 1 < max_depth {
                    stack.push((c, depth + 1));
                }
            } else if out.len() < limit {
                out.push((c, m));
            } else {
                return out;
            }
        }
    }
    out
}

/// Zips all files below `dir` (paths relative to `dir`).
pub fn zip_dir(fa: &FileAccess, dir: &Path, max_bytes: u64) -> anyhow::Result<Vec<u8>> {
    let files = find_files(fa, dir, 8, 20_000);
    zip_files(dir, files, max_bytes)
}

/// Zips `files` (found below `dir`, canonical, with their metadata) with paths
/// relative to `dir`; refused when they are larger than `max_bytes` together.
pub fn zip_files(dir: &Path, files: Vec<(PathBuf, std::fs::Metadata)>, max_bytes: u64) -> anyhow::Result<Vec<u8>> {
    let total: u64 = files.iter().map(|(_, m)| m.len()).sum();
    if total > max_bytes {
        anyhow::bail!("Ordner ist zu groß für ein ZIP ({} MB)", total / 1_048_576);
    }
    let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (p, m) in files {
        let rel = p.strip_prefix(dir).unwrap_or(&p).to_string_lossy().replace('\\', "/");
        zw.start_file(rel, opts)?;
        // read no more than the size that was checked
        let mut f = std::io::Read::take(std::fs::File::open(&p)?, m.len());
        std::io::copy(&mut f, &mut zw)?;
    }
    Ok(zw.finish()?.into_inner())
}

/// Mesh formats the browser viewer reads itself.
const MESH_EXTS: [&str; 3] = ["glb", "stl", "obj"];

fn ext_lower(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// The mesh to show for a CAD file: a GLB, STL or OBJ file is its own mesh; for a
/// model the browser cannot read (SolidCraft `.sc`, FreeCAD …) a mesh of the same
/// name next to it (`Gehaeuse.sc` → `Gehaeuse.glb`). A STEP file prefers such a
/// mesh too and is otherwise triangulated in the browser (kind "step").
/// `p` is canonical.
pub fn mesh_for(fa: &FileAccess, p: &Path) -> Option<(PathBuf, &'static str)> {
    let ext = ext_lower(p);
    if let Some(m) = MESH_EXTS.iter().find(|m| **m == ext) {
        return Some((p.to_path_buf(), m));
    }
    let stem = p.file_stem()?.to_string_lossy().into_owned();
    let dir = p.parent()?;
    for m in MESH_EXTS {
        for name in [format!("{stem}.{m}"), format!("{stem}.{}", m.to_ascii_uppercase())] {
            let c = dir.join(name);
            if let Ok(c) = c.canonicalize() {
                if c.is_file() && fa.allowed(&c) {
                    return Some((c, m));
                }
            }
        }
    }
    matches!(ext.as_str(), "step" | "stp").then(|| (p.to_path_buf(), "step"))
}

fn sc_open(p: &Path) -> anyhow::Result<zip::ZipArchive<std::fs::File>> {
    let f = std::fs::File::open(p).map_err(|e| anyhow::anyhow!("Datei nicht lesbar: {e}"))?;
    zip::ZipArchive::new(f).map_err(|_| anyhow::anyhow!("keine gültige SolidCraft-Datei (ZIP beschädigt)"))
}

/// Largest member of a SolidCraft file read into memory.
const SC_MEMBER_MAX: u64 = 32 * 1024 * 1024;

fn sc_member(z: &mut zip::ZipArchive<std::fs::File>, name: &str) -> anyhow::Result<Option<Vec<u8>>> {
    let Ok(f) = z.by_name(name) else { return Ok(None) };
    if f.size() > SC_MEMBER_MAX {
        anyhow::bail!("{name} in der SolidCraft-Datei ist zu groß");
    }
    let mut buf = Vec::with_capacity(f.size() as usize);
    std::io::Read::read_to_end(&mut std::io::Read::take(f, SC_MEMBER_MAX), &mut buf)
        .map_err(|_| anyhow::anyhow!("{name} in der SolidCraft-Datei ist beschädigt"))?;
    Ok(Some(buf))
}

/// What a SolidCraft design (`.sc`, a ZIP container) holds: its features in timeline
/// order, its components and whether it carries a thumbnail. The bodies themselves are
/// stored as SolidCraft B-rep, which only SolidCraft reads.
pub fn sc_info(p: &Path) -> anyhow::Result<serde_json::Value> {
    use serde_json::{json, Value};
    // one open archive for all members
    let mut z = sc_open(p)?;
    let container = sc_member(&mut z, "container.json")?.ok_or_else(|| anyhow::anyhow!("keine SolidCraft-Datei"))?;
    let container: Value = serde_json::from_slice(&container).map_err(|_| anyhow::anyhow!("keine SolidCraft-Datei"))?;
    let format = container["format"].as_str().unwrap_or("").to_string();
    if !format.starts_with("solidcraft-container/") {
        anyhow::bail!("keine SolidCraft-Datei");
    }
    let doc: Value = match sc_member(&mut z, "document.json")? {
        Some(b) => serde_json::from_slice(&b).map_err(|_| anyhow::anyhow!("document.json der SolidCraft-Datei ist beschädigt"))?,
        None => Value::Null,
    };
    let features: Vec<Value> = doc["features"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|f| {
                    json!({
                        "name": f["name"].as_str().unwrap_or(""),
                        "type": f["type"].as_str().unwrap_or(""),
                        "suppressed": f["suppressed"].as_bool().unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let components: Vec<&str> = doc["components"]
        .as_array()
        .map(|a| a.iter().filter_map(|c| c["name"].as_str()).collect())
        .unwrap_or_default();
    let app = sc_member(&mut z, "cache/thumbnail.json")?
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v["app"].as_str().map(str::to_string));
    let thumbnail = z.by_name("cache/thumbnail.png").is_ok();
    Ok(json!({
        "format": format,
        "app": app,
        "features": features,
        "components": components,
        "thumbnail": thumbnail,
    }))
}

/// The PNG thumbnail SolidCraft stores in a design.
pub fn sc_thumbnail(p: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    sc_member(&mut sc_open(p)?, "cache/thumbnail.png")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translate_placeholders_and_maps() {
        let fa = FileAccess {
            roots: vec![],
            maps: vec![("//PDC/Users".into(), "/srv/pdc".into()), ("H:".into(), "/mnt/h".into())],
            ..Default::default()
        };
        let ph = Placeholders { projekt: Some(r"\\PDC\Users\joerg\Projekte".into()), bauteil: None };
        assert_eq!(
            fa.translate(r"($P)\Demo Unterspannungswächter\", &ph),
            Some(PathBuf::from(native("/srv/pdc/joerg/Projekte/Demo Unterspannungswächter")))
        );
        assert_eq!(fa.translate(r"h:\Joerg\x.pdf", &ph), Some(PathBuf::from(native("/mnt/h/Joerg/x.pdf"))));
        assert_eq!(fa.translate(r"//pdc/users/a.pdf", &ph), Some(PathBuf::from(native("/srv/pdc/a.pdf"))));
        // unknown or empty placeholder, relative paths → nothing
        assert_eq!(fa.translate(r"($B)\a.pdf", &ph), None);
        assert_eq!(fa.translate(r"($X)\a.pdf", &ph), None);
        assert_eq!(fa.translate("relativ/a.pdf", &ph), None);
        // umlaut right at the prefix boundary must not panic
        assert_eq!(fa.translate(r"H:\Ändern\u.txt", &ph), Some(PathBuf::from(native("/mnt/h/Ändern/u.txt"))));
        assert_eq!(fa.translate("Ä", &ph), None);
        // folder boundary
        assert_eq!(fa.translate(r"\\PDC\UsersOld\a.pdf", &ph), Some(PathBuf::from(native("//PDC/UsersOld/a.pdf"))));
        // ($P) without value, but mapped
        let fb = FileAccess { roots: vec![], maps: vec![("($P)".into(), "/srv/proj".into())], ..Default::default() };
        assert_eq!(fb.translate(r"($P)\X\a.pdf", &Placeholders::default()), Some(PathBuf::from(native("/srv/proj/X/a.pdf"))));
    }

    #[test]
    fn manuals_folder_and_stored_form() {
        let base = std::env::temp_dir().join(format!("elager-handbuch-test-{}", std::process::id()));
        let dir = base.join("Aktive Bauteile").join("74xxx");
        std::fs::create_dir_all(&dir).unwrap();
        let pdf = dir.join("sn74hct245.pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        let fa = FileAccess::default().with_handbuch(&base).unwrap();
        let h = fa.handbuch.clone().unwrap();
        assert!(fa.enabled(), "the manuals folder is a document root");
        let ph = Placeholders::default();
        let want = std::fs::canonicalize(&pdf).unwrap();
        // every form EleLa stored resolves to the same local file, on every platform
        for raw in [
            r"($H)\Aktive Bauteile\74xxx\sn74hct245.pdf",
            "($H)/Aktive Bauteile/74xxx/sn74hct245.pdf",
            r"($h)\Aktive Bauteile\74xxx\sn74hct245.pdf",
        ] {
            assert_eq!(fa.resolve(raw, &ph).as_deref(), Some(want.as_path()), "{raw}");
        }
        // a share path mapped onto ($H) needs no second mapping
        let fm = FileAccess { maps: vec![("//PDC/Users/joerg/EleLa/Bauteile".into(), norm(&plain(&h)))], ..fa.clone() };
        assert_eq!(fm.resolve(r"\\PDC\Users\joerg\EleLa\Bauteile\Aktive Bauteile\74xxx\sn74hct245.pdf", &ph).as_deref(), Some(want.as_path()));
        // back into the database: EleLa's form with backslashes
        assert_eq!(fa.stored(&want.to_string_lossy(), &ph).as_deref(), Some(r"($H)\Aktive Bauteile\74xxx\sn74hct245.pdf"));
        assert_eq!(fa.stored(&h.to_string_lossy(), &ph).as_deref(), Some(r"($H)\"));
        // nothing applies: unchanged
        assert_eq!(fa.stored("/elsewhere/x.pdf", &ph), None);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn stored_form_through_maps_and_placeholders() {
        let fa = FileAccess {
            maps: vec![
                ("//PDC/Users".into(), "/srv/pdc".into()),
                ("H:".into(), "/mnt/h".into()),
                ("/run/user/1000/gvfs/smb-share:server=pdc.local,share=users".into(), "/srv/pdc".into()),
            ],
            ..Default::default()
        };
        let ph = Placeholders { projekt: Some(r"\\PDC\Users\joerg\Projekte".into()), bauteil: None };
        assert_eq!(fa.stored("/srv/pdc/joerg/Projekte/Demo/a.pdf", &ph).as_deref(), Some(r"($P)\Demo\a.pdf"));
        assert_eq!(fa.stored("/mnt/h/Joerg/x.pdf", &ph).as_deref(), Some(r"H:\Joerg\x.pdf"));
        // the longest local prefix wins; equal length: the first map
        assert_eq!(fa.stored("/srv/pdc/anna/b.pdf", &ph).as_deref(), Some(r"\\PDC\Users\anna\b.pdf"));
        // '=' inside FROM or TO (gvfs): split before the first absolute TO
        let fg = FileAccess::new(&[], &["/run/user/1000/gvfs/smb-share:server=pdc.local,share=users=/srv/pdc".into()]).unwrap();
        assert_eq!(fg.maps, vec![("/run/user/1000/gvfs/smb-share:server=pdc.local,share=users".to_string(), "/srv/pdc".to_string())]);
        let ft = FileAccess::new(&[], &[r"\\PDC\Users=/run/user/1000/gvfs/smb-share:server=pdc,share=users".into()]).unwrap();
        assert_eq!(ft.maps, vec![("//PDC/Users".to_string(), "/run/user/1000/gvfs/smb-share:server=pdc,share=users".to_string())]);
        assert_eq!(split_map("a=b"), Some(("a", "b")));
        // an empty side would match every path
        assert!(FileAccess::new(&[], &["=/x".into()]).is_err());
        assert!(FileAccess::new(&[], &["//PDC/Users=".into()]).is_err());
        // two maps onto the same folder: the Windows form is stored, whatever the order
        let fw = FileAccess::new(&[], &["/run/user/1000/gvfs/smb-share:server=pdc.local,share=users=/srv/pdc".into(), r"\\PDC\Users=/srv/pdc".into()]).unwrap();
        assert_eq!(fw.stored("/srv/pdc/anna/b.pdf", &ph).as_deref(), Some(r"\\PDC\Users\anna\b.pdf"));
        // the local side is case-sensitive outside Windows
        if !cfg!(windows) {
            assert_eq!(fa.stored("/SRV/pdc/x.pdf", &ph), None);
        }
        // the gvfs form of a stored path resolves like the share
        assert_eq!(
            fa.translate("/run/user/1000/gvfs/smb-share:server=pdc.local,share=users/Joerg//EleLa/x.pdf", &ph),
            Some(PathBuf::from(native("/srv/pdc/Joerg//EleLa/x.pdf")))
        );
    }

    #[test]
    fn windows_forms_and_verbatim_prefix() {
        assert!(windows_form("//PDC/Users") && windows_form("H:") && windows_form("($H)"));
        assert!(!windows_form("/srv/pdc") && !windows_form("relativ"));
        assert_eq!(plain(Path::new(r"\\?\UNC\PDC\Users\x")), r"\\PDC\Users\x");
        assert_eq!(plain(Path::new(r"\\?\C:\Daten")), r"C:\Daten");
        assert_eq!(plain(Path::new("/srv/pdc")), "/srv/pdc");
        let fa = FileAccess { maps: vec![("//PDC/Users".into(), "C:/Daten".into())], ..Default::default() };
        // a Windows server: the canonical form \\?\C:\… maps back to the share
        assert_eq!(fa.stored(r"\\?\C:\Daten\joerg\a.pdf", &Placeholders::default()).as_deref(), Some(r"\\PDC\Users\joerg\a.pdf"));
        #[cfg(windows)]
        {
            let fu = FileAccess::default();
            // UNC with forward slashes becomes a real UNC path
            assert_eq!(fu.translate("//PDC/Users/a.pdf", &Placeholders::default()), Some(PathBuf::from(r"\\PDC\Users\a.pdf")));
            assert_eq!(fu.translate(r"H:\Joerg\x.pdf", &Placeholders::default()), Some(PathBuf::from(r"H:\Joerg\x.pdf")));
        }
    }

    #[test]
    fn upload_into_manuals_folder() {
        let base = std::env::temp_dir().join(format!("elager-upload-test-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let root = base.canonicalize().unwrap();
        let sub = vec!["Aktive Bauteile".to_string(), "Transceiver".to_string()];
        let (p, reused) = save_upload(&base, &sub, r"C:\fakepath\cc1101.pdf", b"%PDF-1").unwrap();
        assert_eq!(p, root.join("Aktive Bauteile").join("Transceiver").join("cc1101.pdf"));
        assert!(!reused);
        // same content: reused, no copy
        assert_eq!(save_upload(&base, &sub, "cc1101.pdf", b"%PDF-1").unwrap(), (p.clone(), true));
        // other content: never overwritten
        let (p2, _) = save_upload(&base, &sub, "cc1101.pdf", b"%PDF-2").unwrap();
        assert_eq!(p2.file_name().unwrap(), "cc1101 (2).pdf");
        assert_eq!(std::fs::read(&p).unwrap(), b"%PDF-1");
        // escaping, hidden, unsafe types, Windows names
        let (p3, _) = save_upload(&base, &["..".into(), "a/../../b".into()], "../../x.pdf", b"x").unwrap();
        assert!(p3.starts_with(&root), "{}", p3.display());
        for bad in ["evil.html", "evil.svg", "EleLa.ini", "noext", ".pdf", "CON.pdf", "a.sqlite"] {
            assert!(save_upload(&base, &[], bad, b"x").is_err(), "{bad}");
        }
        assert!(save_upload(&base, &[], "leer.pdf", b"").is_err());
        assert_eq!(safe_segment("a:b|c?.pdf. ").as_deref(), Some("a_b_c_.pdf"));
        assert_eq!(safe_segment("COM1"), None);
        assert_eq!(safe_segment("CON .pdf"), None);
        assert_eq!(safe_segment("conout$.txt"), None);
        assert_eq!(safe_segment("LPT¹.pdf"), None);
        let long = format!("{}.pdf", "x".repeat(300));
        let cut = safe_segment(&long).unwrap();
        assert!(cut.chars().count() <= SEGMENT_MAX && cut.ends_with(".pdf"), "{cut}");
        assert_eq!(safe_segment("COMPASS").as_deref(), Some("COMPASS"));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn sc_file_and_mesh_lookup() {
        use std::io::Write;
        let base = std::env::temp_dir().join(format!("elager-sc-test-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let root = base.canonicalize().unwrap();
        let sc = root.join("Gehaeuse.sc");
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&sc).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        zw.start_file("container.json", o).unwrap();
        zw.write_all(br#"{"format":"solidcraft-container/1"}"#).unwrap();
        zw.start_file("document.json", o).unwrap();
        zw.write_all(br#"{"components":[{"name":"Platine"}],"features":[{"name":"Aussenkontur","type":"box","suppressed":false}]}"#).unwrap();
        zw.start_file("cache/thumbnail.png", o).unwrap();
        zw.write_all(b"\x89PNG").unwrap();
        zw.finish().unwrap();
        let info = sc_info(&sc).unwrap();
        assert_eq!(info["features"][0]["name"], "Aussenkontur");
        assert_eq!(info["components"][0], "Platine");
        assert_eq!(info["thumbnail"], true);
        assert_eq!(sc_thumbnail(&sc).unwrap().unwrap(), b"\x89PNG");
        // a ZIP that is no SolidCraft design is refused
        let other = root.join("x.sc");
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&other).unwrap());
        zw.start_file("a.txt", o).unwrap();
        zw.finish().unwrap();
        assert!(sc_info(&other).is_err());
        // mesh: none yet, then the GLB of the same name
        let fa = FileAccess::new(std::slice::from_ref(&root), &[]).unwrap();
        assert!(mesh_for(&fa, &sc).is_none());
        std::fs::write(root.join("Gehaeuse.glb"), b"glTF").unwrap();
        let (m, kind) = mesh_for(&fa, &sc).unwrap();
        assert_eq!((m.file_name().unwrap().to_str().unwrap(), kind), ("Gehaeuse.glb", "glb"));
        assert_eq!(mesh_for(&fa, &root.join("Gehaeuse.glb")).unwrap().1, "glb");
        // a STEP file without a mesh next to it is read by the browser itself
        let step = root.join("Buchse.step");
        std::fs::write(&step, b"ISO-10303-21;").unwrap();
        assert_eq!(mesh_for(&fa, &step).unwrap().1, "step");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn classify_kicad_and_gerber() {
        assert_eq!(classify("USP.kicad_pcb"), "kicad");
        assert_eq!(classify("USP-F_Cu.GTL"), "gerber");
        assert_eq!(classify("USP-PTH.drl"), "gerber");
        for g in ["a.G1", "a.g12", "a.gm1", "a.GM13", "a.gp1", "a.gp2", "a.gta", "a.GBA", "a.gbrjob"] {
            assert_eq!(classify(g), "gerber", "{g}");
        }
        for o in ["a.g", "a.gm", "a.gp", "a.gpx", "a.g1x", "a.gif"] {
            assert_ne!(classify(o), "gerber", "{o}");
        }
        assert_eq!(classify("Handbuch.PDF"), "pdf");
        assert_eq!(classify("README"), "other");
    }

    #[test]
    fn resolve_stays_inside_roots() {
        let base = std::env::temp_dir().join(format!("elager-files-test-{}", std::process::id()));
        let root = base.join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/a.pdf"), b"%PDF").unwrap();
        std::fs::write(base.join("geheim.txt"), b"x").unwrap();
        let fa = FileAccess::new(std::slice::from_ref(&root), &[]).unwrap();
        let ph = Placeholders::default();
        assert!(fa.resolve(root.join("sub/a.pdf").to_str().unwrap(), &ph).is_some());
        // .. out of the root, and a symlink pointing outside, are refused
        assert!(fa.resolve(root.join("sub/../../geheim.txt").to_str().unwrap(), &ph).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(base.join("geheim.txt"), root.join("link.txt")).unwrap();
            assert!(fa.resolve(root.join("link.txt").to_str().unwrap(), &ph).is_none());
        }
        assert!(fa.resolve("/etc/passwd", &ph).is_none());
        // hidden files are not served even with a direct path
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/config"), b"x").unwrap();
        assert!(fa.resolve(root.join(".git/config").to_str().unwrap(), &ph).is_none());
        // symlink loop: listing terminates, each file once
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, root.join("sub/loop")).unwrap();
            let files = find_files(&fa, &std::fs::canonicalize(&root).unwrap(), 8, 1000);
            assert_eq!(files.len(), 1, "{files:?}");
        }
        std::fs::create_dir(root.join("archiv.db")).unwrap();
        std::fs::write(root.join("archiv.db/a.pdf"), "x").unwrap();
        assert!(fa.resolve(root.join("archiv.db/a.pdf").to_str().unwrap(), &ph).is_some());
        std::fs::write(root.join("Vortrag.key"), "x").unwrap();
        assert!(fa.resolve(root.join("Vortrag.key").to_str().unwrap(), &ph).is_some());
        for secret in ["EleLa.ini", "ElageR.INI", "EleLa.ini.bak", "EleLa.sq3"] {
            std::fs::write(root.join(secret), "x").unwrap();
            assert!(fa.resolve(root.join(secret).to_str().unwrap(), &ph).is_none(), "{secret}");
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
}
