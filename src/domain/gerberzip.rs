// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! "Gerber als ZIP": the fabrication files (Gerber, drill, job file) of one
//! state of a project, for the board house.
//!
//! - **Which files:** every file of kind `gerber` ([`crate::files::classify`],
//!   `.gbr`, `.gbrjob`, `.drl`, the Protel extensions …) anywhere in the
//!   project, loose in the root or in a subfolder; never `*-backups`, dot paths
//!   or other files ElagER does not hand out ([`crate::gitpaths::withheld_import`]).
//! - **Which state:** a version given: the files of its git tag (main line
//!   `v<V>-<Rev>`, variant `v<V>-<Name>-<Rev>`). No version ("Arbeitsstand"
//!   in the project view): the head of the line given (default main; branch
//!   `variante/<Name>` for a variant) – what the Gerber view shows, also when
//!   the newest release came before the Gerber files. Always read from the
//!   git objects, never from the working tree. A folder without its own
//!   repository: the files on disk.
//! - **Inside the ZIP:** flat, no folders, as fabs expect it ([`flat_names`]);
//!   a KiCad job file follows renamed Gerber files ([`job_renamed`]).
//! - **File name:** `<Projekt>-<Tag>-gerber.zip`, without a tag
//!   `<Projekt>-<Linie>-<Commit7>-gerber.zip`, without a repository
//!   `<Projekt>-gerber.zip`.
//! - **Order lines** carry the file name as a line `Gerber: <Datei>-gerber.zip`
//!   in EleLa's free-text note `bestellen.Bemerkung` ([`note_of`],
//!   [`with_note`]); other lines of the note, even ones starting with
//!   `Gerber:`, are the user's and stay untouched.

use super::{conflict, invalid, not_found};
use crate::db::{crud, Db, RowExt};
use crate::files::FileAccess;
use anyhow::Result;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Answer when a state has no Gerber files.
pub const NONE: &str = "Keine Gerber-Dateien in diesem Stand";
/// Start of the line in `bestellen.Bemerkung` that names the Gerber ZIP.
pub const NOTE_PREFIX: &str = "Gerber:";
/// Suffix of every Gerber ZIP name.
pub const SUFFIX: &str = "-gerber.zip";

/// A file (path relative to the project folder) that goes into the Gerber ZIP.
pub fn is_gerber(rel: &str) -> bool {
    let rel = rel.replace('\\', "/");
    let name = rel.rsplit('/').next().unwrap_or("");
    crate::files::classify(name) == "gerber" && !crate::gitpaths::withheld_import(&rel)
}

/// ASCII for names sent to a fab: German umlauts and ß spelled out
/// (`Fräslift` → `Fraeslift`), any other non-ASCII character `_` (runs
/// collapsed). JLCPCB support asks to remove "special characters" from
/// Gerber file names, so nothing else goes into the ZIP.
pub fn ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let rep = match c {
            'ä' => "ae",
            'ö' => "oe",
            'ü' => "ue",
            'Ä' => "Ae",
            'Ö' => "Oe",
            'Ü' => "Ue",
            'ß' => "ss",
            c if c.is_ascii() => {
                out.push(c);
                continue;
            }
            _ => "_",
        };
        if rep == "_" && out.ends_with('_') {
            continue;
        }
        out.push_str(rep);
    }
    out
}

/// A part of a file name: whitespace and characters file systems refuse
/// become `_` (runs collapsed), no dots at the ends, ASCII only ([`ascii`]);
/// never empty.
pub fn file_part(s: &str) -> String {
    let out = ascii(&file_part_raw(s));
    let out = out.trim_matches(|c| c == '.' || c == '_').to_string();
    if out.is_empty() { "projekt".into() } else { out }
}

/// [`file_part`] as it was before ASCII names: ZIP names in older order notes.
fn file_part_raw(s: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in s.trim().chars() {
        let bad = c.is_whitespace()
            || c.is_control()
            || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '·')
            || super::address_emails::forbidden_char(c);
        if bad {
            gap = true;
            continue;
        }
        if gap && !out.is_empty() {
            out.push('_');
        }
        gap = false;
        out.push(c);
    }
    let out = out.trim_matches('.').to_string();
    if out.is_empty() { "projekt".into() } else { out }
}

/// Name of the ZIP: `<Projekt>-<tag>-gerber.zip`; without tag
/// `<Projekt>-<line>-<commit7>-gerber.zip`; without both `<Projekt>-gerber.zip`.
pub fn zip_name(project: &str, tag: Option<&str>, line: &str, commit: Option<&str>) -> String {
    let p = file_part(project);
    match (tag, commit) {
        (Some(t), _) => format!("{p}-{}{SUFFIX}", file_part(t)),
        (None, Some(c)) => format!("{p}-{}-{}{SUFFIX}", file_part(line), c.chars().take(7).collect::<String>()),
        (None, None) => format!("{p}{SUFFIX}"),
    }
}

/// The state a ZIP name of project `project` stands for (`v1.0-B`,
/// `RPI-1a2b3c4`); None when the name is not one of that project.
pub fn state_of(project: &str, name: &str) -> Option<String> {
    let rest = name
        .strip_prefix(&format!("{}-", file_part(project)))
        .or_else(|| name.strip_prefix(&format!("{}-", file_part_raw(project))))?;
    rest.strip_suffix(SUFFIX).filter(|s| !s.is_empty()).map(String::from)
}

/// The ZIP name of a note line `Gerber: <name>-gerber.zip` (None for any other
/// line, e.g. a user's own "Gerber: 1,6 mm, HASL").
fn reference(line: &str) -> Option<&str> {
    let n = line.trim().strip_prefix(NOTE_PREFIX)?.trim();
    (n.len() > SUFFIX.len() && n.ends_with(SUFFIX) && !n.contains(char::is_whitespace)).then_some(n)
}

/// The Gerber ZIP named in an order line's note (its last reference line).
pub fn note_of(bemerkung: &str) -> Option<String> {
    bemerkung.lines().rev().find_map(reference).map(String::from)
}

/// The note with its reference line replaced by `name` (None: removed) – only
/// that line; every other line, the line endings (`\r\n` stays `\r\n`) and what
/// follows stay as they are. Without a reference line `name` is appended as
/// the last line. None when nothing is left.
pub fn with_note(bemerkung: Option<&str>, name: Option<&str>) -> Option<String> {
    let b = bemerkung.unwrap_or("");
    let nl = if b.contains("\r\n") { "\r\n" } else { "\n" };
    let new_line = name.map(str::trim).filter(|n| !n.is_empty()).map(|n| format!("{NOTE_PREFIX} {n}"));
    // pieces split at '\n'; a piece keeps its '\r'
    let mut parts: Vec<String> = b.split('\n').map(String::from).collect();
    let at = parts.iter().rposition(|p| reference(p).is_some());
    let out = match (at, new_line) {
        (Some(i), Some(l)) => {
            parts[i] = if parts[i].ends_with('\r') { format!("{l}\r") } else { l };
            parts.join("\n")
        }
        (Some(i), None) => {
            parts.remove(i);
            // it was the last line: the separator before it goes with it
            if i == parts.len() {
                if let Some(last) = parts.last_mut() {
                    if last.ends_with('\r') {
                        last.pop();
                    }
                }
            }
            parts.join("\n")
        }
        (None, Some(l)) if b.is_empty() => l,
        (None, Some(l)) if b.ends_with('\n') => format!("{b}{l}"),
        (None, Some(l)) => format!("{b}{nl}{l}"),
        (None, None) => b.to_string(),
    };
    Some(out).filter(|s| !s.trim().is_empty())
}

/// What a Gerber ZIP of one state contains and where it comes from.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    /// File name of the ZIP.
    pub name: String,
    /// `main` or the variant's name.
    pub line: String,
    /// The released version packed (None: head of the line or the folder).
    pub version_id: Option<i64>,
    pub tag: Option<String>,
    pub commit: Option<String>,
    /// `tag`, `head` (branch head, no release) or `folder` (no repository).
    pub source: &'static str,
    /// Paths relative to the project folder.
    pub files: Vec<String>,
    /// Names of `files` in the ZIP, same order ([`flat_names`]).
    pub entries: Vec<String>,
    /// Size of the files together.
    pub bytes: u64,
    #[serde(skip)]
    dir: PathBuf,
    /// git revision the files are read from (None: the folder).
    #[serde(skip)]
    rev: Option<String>,
    #[serde(skip)]
    found: Vec<(PathBuf, std::fs::Metadata)>,
}

/// The Gerber files of a git revision, sorted.
pub async fn git_files(dir: &Path, rev: &str) -> Result<Vec<(String, u64)>> {
    let mut v: Vec<(String, u64)> = crate::gitrepo::tree_files(dir, rev).await?.into_iter().filter(|(p, _)| is_gerber(p)).collect();
    v.sort();
    Ok(v)
}

/// Which state of project `id` (folder `dir`, resolved) a Gerber ZIP packs
/// and which files; see the module documentation.
pub async fn plan(db: &Db, fa: &FileAccess, id: i64, dir: &Path, version: Option<i64>, line: Option<&str>) -> Result<Plan> {
    use super::variants::{self, MAIN};
    let p = super::projects::ensure_live(db, id).await?;
    let project = p.text("bezeichnung").unwrap_or_default();
    // only the folder's own repository counts (not one of a parent folder)
    let repo = dir.join(".git").exists();
    let (line_name, version_id, tag, commit) = match version {
        Some(vid) => {
            let v = crud::get(db, "projektversion", vid)
                .await?
                .filter(|v| v.int("projekt_id") == Some(id) && v.int("geloescht").unwrap_or(0) == 0)
                .ok_or_else(|| not_found(format!("Version #{vid} nicht gefunden")))?;
            let of = variants::line_of_version(db, vid).await?;
            // a line given must be the version's line (main included)
            if let Some(want) = line.map(str::trim).filter(|l| !l.is_empty()) {
                let same = match (&of, variants::is_main(Some(want))) {
                    (None, main) => main,
                    (Some(o), _) => o.eq_ignore_ascii_case(want),
                };
                if !same {
                    return Err(conflict(format!("Version #{vid} gehört nicht zur Linie {want}")));
                }
            }
            let tag = super::revisions::tag_of(&v, of.as_deref()).0.ok_or_else(|| conflict("Diese Version hat keinen Git-Tag"))?;
            if !repo {
                return Err(conflict("Der Projektordner ist kein Git-Repository – der Stand einer Revision lässt sich nicht lesen"));
            }
            let c = crate::gitrepo::tag_commit(dir, &tag).await?.ok_or_else(|| conflict(format!("Tag {tag} gibt es im Repository nicht")))?;
            (of.unwrap_or_else(|| MAIN.into()), Some(vid), Some(tag), Some(c))
        }
        None => {
            let l = match variants::is_main(line) {
                true => None,
                false => Some(variants::find(db, id, line).await?),
            };
            let name = l.as_ref().map(|l| l.name.clone()).unwrap_or_else(|| MAIN.into());
            if !repo {
                if l.is_some() {
                    return Err(conflict("Der Projektordner ist kein Git-Repository – Varianten gibt es nur im Repository"));
                }
                return folder_plan(fa, &project, dir).await;
            }
            // the head of the line, never an older release
            let head = match &l {
                Some(l) => crate::gitrepo::branch_commit(dir, &l.branch).await?,
                None => main_head(dir).await?,
            };
            let c = head.ok_or_else(|| conflict(format!("Die Linie {name} hat noch keinen Commit")))?;
            (name, None, None, Some(c))
        }
    };
    let rev = match &tag {
        Some(t) => format!("refs/tags/{t}"),
        None => commit.clone().unwrap_or_default(),
    };
    let files = git_files(dir, &rev).await?;
    let paths: Vec<String> = files.iter().map(|f| f.0.clone()).collect();
    Ok(Plan {
        name: zip_name(&project, tag.as_deref(), &line_name, commit.as_deref()),
        line: line_name,
        version_id,
        source: if tag.is_some() { "tag" } else { "head" },
        tag,
        commit,
        bytes: files.iter().map(|f| f.1).sum(),
        entries: flat_names(&paths),
        files: paths,
        dir: dir.to_path_buf(),
        rev: Some(rev),
        found: Vec::new(),
    })
}

/// Branch of the main line: `main`, else `master`, else the checked-out branch
/// unless it is a variant's (`variante/…`) – never whatever happens to be
/// checked out in the project folder. None: no such branch.
pub async fn main_branch(dir: &Path) -> Result<Option<String>> {
    for b in ["main", "master"] {
        if crate::gitrepo::branch_commit(dir, b).await?.is_some() {
            return Ok(Some(b.to_string()));
        }
    }
    Ok(crate::gitrepo::checked_out_branch(dir).await?.filter(|b| !b.starts_with(super::variants::BRANCH_PREFIX)))
}

/// Head of the main line ([`main_branch`]).
async fn main_head(dir: &Path) -> Result<Option<String>> {
    match main_branch(dir).await? {
        Some(b) => crate::gitrepo::branch_commit(dir, &b).await,
        None => Ok(None),
    }
}

/// The Gerber files on disk of a folder without repository.
async fn folder_plan(fa: &FileAccess, project: &str, dir: &Path) -> Result<Plan> {
    let (fa, d) = (fa.clone(), dir.to_path_buf());
    let mut found: Vec<(PathBuf, std::fs::Metadata)> = tokio::task::spawn_blocking(move || {
        crate::files::find_files(&fa, &d, 8, 20_000)
            .into_iter()
            .filter(|(p, _)| p.strip_prefix(&d).is_ok_and(|r| is_gerber(&r.to_string_lossy())))
            .collect()
    })
    .await?;
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let rel = |p: &Path| p.strip_prefix(dir).unwrap_or(p).to_string_lossy().replace('\\', "/");
    let files: Vec<String> = found.iter().map(|(p, _)| rel(p)).collect();
    Ok(Plan {
        name: zip_name(project, None, super::variants::MAIN, None),
        line: super::variants::MAIN.into(),
        version_id: None,
        tag: None,
        commit: None,
        source: "folder",
        entries: flat_names(&files),
        files,
        bytes: found.iter().map(|(_, m)| m.len()).sum(),
        dir: dir.to_path_buf(),
        rev: None,
        found,
    })
}

/// The ZIP of `plan`: 404 without files, refused above `max_bytes`.
pub async fn build(plan: &Plan, max_bytes: u64) -> Result<Vec<u8>> {
    if plan.files.is_empty() {
        return Err(not_found(NONE));
    }
    if plan.bytes > max_bytes {
        return Err(invalid(format!("Die Gerber-Dateien sind zu groß für ein ZIP ({} MB)", plan.bytes / 1_048_576)));
    }
    let nested = match &plan.rev {
        Some(rev) => crate::gitrepo::archive_paths_zip(&plan.dir, rev, &plan.files).await?,
        None => {
            let (dir, found) = (plan.dir.clone(), plan.found.clone());
            tokio::task::spawn_blocking(move || crate::files::zip_files(&dir, found, max_bytes)).await??
        }
    };
    let paths = plan.files.clone();
    tokio::task::spawn_blocking(move || flatten(&nested, &paths)).await?
}

/// Flat names for the ZIP, one per path of `paths` (same order): fabs
/// (JLCPCB) expect every Gerber and drill file at the top
/// of the archive, not in `gerber/`. A file keeps its own name; only when
/// two files would get the same name (case ignored, as on Windows) are the
/// folders put in front (`a/b/x.gbr` → `a_b_x.gbr`). Should such a name be
/// taken as well (`a_x.gbr` beside `a/x.gbr`), a number goes before the
/// extension (`a_x-2.gbr`). Plain names win; the result depends only on
/// `paths` and never repeats a name. Every name is ASCII ([`ascii`]).
pub fn flat_names(paths: &[String]) -> Vec<String> {
    let paths: Vec<String> = paths.iter().map(|p| p.split('/').map(ascii).collect::<Vec<_>>().join("/")).collect();
    let paths = &paths;
    let base = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    let key = |s: &str| s.to_lowercase();
    let mut count = std::collections::HashMap::new();
    for p in paths {
        *count.entry(key(&base(p))).or_insert(0) += 1;
    }
    let plain = |p: &str| count[&key(&base(p))] == 1;
    let mut used: std::collections::HashSet<String> = paths.iter().filter(|p| plain(p)).map(|p| key(&base(p))).collect();
    paths
        .iter()
        .map(|p| {
            if plain(p) {
                return base(p);
            }
            let joined = p.replace('/', "_");
            let (stem, ext) = match joined.rfind('.') {
                Some(i) if i > 0 => joined.split_at(i),
                _ => (joined.as_str(), ""),
            };
            let mut name = joined.clone();
            let mut n = 2;
            while !used.insert(key(&name)) {
                name = format!("{stem}-{n}{ext}");
                n += 1;
            }
            name
        })
        .collect()
}

/// A KiCad job file (`.gbrjob`) names its Gerber files in
/// `FilesAttributes[].Path`, relative to its own folder. The job file `job`
/// (path in the project) with those paths changed to the flat names of
/// `flat` (project path → name); None when nothing changes or it is no
/// JSON KiCad would write (it then goes in as it is).
fn job_renamed(job: &str, text: &[u8], flat: &std::collections::HashMap<&str, &str>) -> Option<Vec<u8>> {
    let mut v: serde_json::Value = serde_json::from_slice(text).ok()?;
    let folder = job.rsplit_once('/').map(|(d, _)| d);
    let mut changed = false;
    for f in v.get_mut("FilesAttributes")?.as_array_mut()? {
        let Some(path) = f.get("Path").and_then(|p| p.as_str()) else { continue };
        let rel = path.replace('\\', "/");
        if rel.split('/').any(|c| c == ".." || c == ".") || rel.starts_with('/') {
            continue;
        }
        let full = match folder {
            Some(d) => format!("{d}/{rel}"),
            None => rel,
        };
        if let Some(name) = flat.get(full.as_str()) {
            if *name != path {
                f["Path"] = serde_json::Value::String((*name).to_string());
                changed = true;
            }
        }
    }
    changed.then(|| serde_json::to_vec_pretty(&v).ok()).flatten()
}

/// Rewrites a ZIP of the project paths `paths` with flat entry names
/// ([`flat_names`]); folder entries are dropped, the compressed data is
/// copied as is. A job file whose Gerber files were renamed is written
/// anew with the new names ([`job_renamed`]).
fn flatten(bytes: &[u8], paths: &[String]) -> Result<Vec<u8>> {
    use std::io::{Read, Write};
    let names = flat_names(paths);
    let flat: std::collections::HashMap<&str, &str> = paths.iter().map(String::as_str).zip(names.iter().map(String::as_str)).collect();
    let mut src = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(anyhow::Error::from)?;
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..src.len() {
        let (orig, name) = {
            let f = src.by_index_raw(i).map_err(anyhow::Error::from)?;
            if f.is_dir() {
                continue;
            }
            let orig = f.name().map_err(anyhow::Error::from)?.replace('\\', "/");
            let name = flat.get(orig.as_str()).ok_or_else(|| anyhow::anyhow!("Unerwartete Datei im Gerber-ZIP: {orig}"))?.to_string();
            (orig, name)
        };
        if orig.to_ascii_lowercase().ends_with(".gbrjob") {
            let mut text = Vec::new();
            src.by_index(i).map_err(anyhow::Error::from)?.read_to_end(&mut text)?;
            if let Some(job) = job_renamed(&orig, &text, &flat) {
                let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
                out.start_file(name, opts).map_err(anyhow::Error::from)?;
                out.write_all(&job)?;
                continue;
            }
        }
        let f = src.by_index_raw(i).map_err(anyhow::Error::from)?;
        out.raw_copy_file_rename(f, &name).map_err(anyhow::Error::from)?;
    }
    Ok(out.finish().map_err(anyhow::Error::from)?.into_inner())
}

#[cfg(test)]
#[path = "gerberzip_tests.rs"]
mod tests;
