// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Project wiki: Markdown pages in the folder `wiki/` of a project's hardware
//! repository (the project folder, see [`crate::gitrepo`]).
//!
//! - **Where:** `wiki/<Seite>.md`, subfolders allowed (`wiki/Platine/Bestückung.md`),
//!   the start page is `wiki/index.md` (page `index`). Pictures go to
//!   `wiki/bilder/`. Because the pages live in the repository, the revision tags
//!   `v<Version>-<Rev>` hold the wiki of that state, and elager-cli checkouts carry it.
//! - **Page names** are paths below `wiki/` without `.md` ([`clean_page`]): no
//!   hidden components, no `..`, no characters Windows or links cannot hold, at
//!   most [`DEPTH_MAX`] levels; `bilder/` is for pictures.
//! - **Reading** needs a login (any role). The current state comes from the files
//!   in the folder (also not yet committed ones); an older state from the tag of
//!   a `projektversion` (`?version=`) or a commit of the history (`?commit=`).
//! - **Writing** needs the right `projekte` (never open in the network without
//!   token, see [`crate::api::server_tools_allowed`]), a writable database, a
//!   project folder that is its own repository with a branch checked out, and a
//!   project that is neither frozen nor an older version row. Every change is
//!   one commit of just the files it touches, authored by the ElageR user
//!   (`Wiki: <Seite> geändert`). The folder's lock ([`folderlocks`]) is
//!   respected: held by someone else → 423 naming the holder; held by the writer
//!   from a workstation (elager-cli checkout) → 423 as well, because a commit on
//!   the server would make that checkout's push fail. Otherwise the lock is
//!   taken for the write and the commit only, and the step runs to its end in a
//!   task of its own (a client that goes away leaves no lock behind).
//! - **Optimistic concurrency:** a page is read with `base` (SHA-256 of its
//!   content); a write, rename or delete names the base it worked on and gets
//!   409 when the page changed meanwhile. A new page is written without base and
//!   gets 409 when it exists already.

use crate::api::AppState;
use crate::db::RowExt;
use crate::domain::wiki::{ProjectLinks, Rendered, Resolver};
use crate::domain::{conflict, folderlocks, invalid, not_found, Actor, DomainError};
use crate::gitrepo::{run_env, Out, TIMEOUT, TIMEOUT_LONG};
use anyhow::Result;
use serde::Serialize;
use sha2::Digest;
use std::path::{Path, PathBuf};

/// Folder of the wiki inside the project folder.
pub const DIR: &str = "wiki";
/// Start page (`wiki/index.md`).
pub const START: &str = "index";
/// Folder of the pictures (`wiki/bilder/`).
pub const IMAGE_DIR: &str = "bilder";
/// Largest page.
pub const PAGE_MAX: usize = 1 << 20;
/// Largest picture.
pub const IMAGE_MAX: usize = 10 << 20;
/// Most folder levels of a page name (`a/b/c/d/Seite`).
pub const DEPTH_MAX: usize = 5;
/// Longest component of a page name (characters).
const COMPONENT_MAX: usize = 100;
/// Most pages listed.
const PAGES_MAX: usize = 2000;
/// Most entries of a page history.
const HISTORY_MAX: usize = 200;
/// Pictures the wiki takes and serves (extension, type). No SVG: it can carry scripts.
const IMAGE_TYPES: &[(&str, &str)] = &[("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp")];
/// Names Windows keeps for devices (also with an extension).
const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

fn component(c: &str, raw: &str) -> Result<()> {
    let bad = |why: &str| invalid(format!("Name „{}“: {why}", raw.chars().take(80).collect::<String>()));
    if c.is_empty() {
        return Err(bad("leerer Teil (doppelter oder abschließender Schrägstrich)"));
    }
    if c != c.trim() {
        return Err(bad("Leerzeichen am Anfang oder Ende eines Teils"));
    }
    if c.starts_with('.') {
        return Err(bad("keine versteckten Namen und kein „..“ (Punkt am Anfang)"));
    }
    if c.chars().count() > COMPONENT_MAX {
        return Err(bad(&format!("ein Teil hat mehr als {COMPONENT_MAX} Zeichen")));
    }
    if c.chars().any(|ch| ch.is_control() || "<>:\"\\|?*#%[]".contains(ch)) {
        return Err(bad("Steuerzeichen und < > : \" \\ | ? * # % [ ] sind nicht erlaubt"));
    }
    if c.ends_with('.') {
        return Err(bad("darf nicht auf einen Punkt enden"));
    }
    let stem = c.split('.').next().unwrap_or("").trim_end().to_ascii_lowercase();
    if RESERVED.contains(&stem.as_str()) {
        return Err(bad("unter Windows reservierter Gerätename"));
    }
    Ok(())
}

/// A page name as typed (with or without `.md`) → the name below `wiki/` without
/// `.md`, or a German reason why not.
pub fn clean_page(raw: &str) -> Result<String> {
    let t = raw.trim();
    let name = match t.len().checked_sub(3).and_then(|i| t.get(i..)) {
        Some(ext) if ext.eq_ignore_ascii_case(".md") => &t[..t.len() - 3],
        _ => t,
    };
    if name.is_empty() {
        return Err(invalid("Seitenname fehlt"));
    }
    let parts: Vec<&str> = name.split('/').collect();
    if parts.len() > DEPTH_MAX {
        return Err(invalid(format!("Seitenname „{name}“: höchstens {DEPTH_MAX} Ebenen")));
    }
    for c in &parts {
        component(c, name)?;
    }
    if parts.len() > 1 && parts[0].eq_ignore_ascii_case(IMAGE_DIR) {
        return Err(invalid(format!("Seitenname „{name}“: der Ordner „{IMAGE_DIR}“ ist für Bilder")));
    }
    if crate::gitpaths::withheld_import(&format!("{DIR}/{name}.md")) {
        return Err(invalid(format!("Seitenname „{name}“: solche Dateien nimmt ElageR nie ins Repository")));
    }
    Ok(name.to_string())
}

/// A file path below `wiki/` (a picture): the same rules as a page name.
pub fn clean_file(raw: &str) -> Result<String> {
    let parts: Vec<&str> = raw.split('/').collect();
    if parts.len() > DEPTH_MAX + 1 {
        return Err(invalid(format!("Pfad „{raw}“: zu tief")));
    }
    for c in &parts {
        component(c, raw)?;
    }
    if crate::gitpaths::withheld_import(&format!("{DIR}/{raw}")) {
        return Err(invalid(format!("Pfad „{raw}“: solche Dateien gibt ElageR nicht heraus")));
    }
    Ok(raw.to_string())
}

/// Type of a picture the wiki serves, by its extension.
pub fn image_mime(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    IMAGE_TYPES.iter().find(|(e, _)| *e == ext).map(|(_, m)| *m)
}

/// Type of picture the bytes are (by their signature).
fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

/// `base` of a page: SHA-256 of its content (hex).
pub fn base_of(content: &[u8]) -> String {
    sha2::Sha256::digest(content).iter().map(|b| format!("{b:02x}")).collect()
}

/// Title shown for a page: its last component; the start page is „Start“.
pub fn title_of(name: &str) -> String {
    if name == START {
        return "Start".into();
    }
    name.rsplit('/').next().unwrap_or(name).to_string()
}

/// Folder of a page relative to `wiki/` ("" for a page at the top).
fn dir_of(name: &str) -> String {
    name.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default()
}

fn page_rel(name: &str) -> String {
    format!("{DIR}/{name}.md")
}

/// A commit named by the caller: hexadecimal, 7 to 64 characters.
fn clean_commit(c: &str) -> Result<String> {
    let c = c.trim();
    if c.len() < 7 || c.len() > 64 || !c.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid(format!("Commit „{}“: erwartet wird eine Commit-ID (hexadezimal)", c.chars().take(80).collect::<String>())));
    }
    Ok(c.to_ascii_lowercase())
}

async fn git(dir: &Path, args: &[&str]) -> Result<Out> {
    run_env(dir, args, None, TIMEOUT, &crate::githttp::isolated()).await
}

async fn must(dir: &Path, args: &[&str]) -> Result<Out> {
    let o = git(dir, args).await?;
    if !o.ok {
        anyhow::bail!("git {}: {}", args.iter().find(|a| !a.starts_with('-')).unwrap_or(&""), o.reason());
    }
    Ok(o)
}

/// An older state shown read-only.
#[derive(Debug, Clone, Serialize)]
pub struct VersionInfo {
    /// `projektversion` ID
    pub id: i64,
    pub label: String,
    pub tag: String,
}

/// The wiki of a project as a request sees it.
#[derive(Debug, Clone)]
pub struct Wiki {
    /// The current project (an older version row stands for its project).
    pub project_id: i64,
    /// The project folder (None: none stored or not usable, see `folder_error`).
    pub dir: Option<PathBuf>,
    pub folder_error: Option<String>,
    /// The folder is its own repository.
    pub repo: bool,
    pub repo_error: Option<String>,
    /// Branch checked out in the folder.
    pub branch: Option<String>,
    /// Older state shown (`?version=`, or the version an older version row was frozen as).
    pub version: Option<VersionInfo>,
    pub frozen: Option<crate::domain::revisions::Frozen>,
    pub db_readonly: bool,
}

impl Wiki {
    /// Opens the wiki of project `id` (an older version row: its project, at the
    /// version it was frozen as), at version `version` if given.
    pub async fn open(st: &AppState, id: i64, version: Option<i64>) -> Result<Wiki> {
        let db = &st.db;
        let p = crate::db::crud::get(db, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
        let (pid, version, row) = match p.int("id_id_version") {
            Some(orig) => {
                let row = crate::db::crud::get(db, "projekt", orig).await?.ok_or_else(|| not_found(format!("Projekt #{orig} (zu Versionsstand #{id}) nicht gefunden")))?;
                (orig, version.or(p.int("projektversion_id")), row)
            }
            None => (id, version, p),
        };
        if crate::domain::projects::trashed(db, &row).await? {
            return Err(crate::domain::projects::in_trash(pid, row.text("bezeichnung")));
        }
        let (dir, folder_error) = match crate::api::project_folder(st, pid).await {
            Ok(d) => (d, None),
            Err(e) => (None, Some(e.message())),
        };
        let (mut repo, mut repo_error, mut branch) = (false, None, None);
        if let Some(d) = &dir {
            match crate::gitrepo::own_repo(d, &crate::githttp::isolated()).await {
                Ok(true) => {
                    repo = true;
                    let b = git(d, &["symbolic-ref", "--short", "-q", "HEAD"]).await?;
                    branch = b.ok.then(|| b.text()).filter(|s| !s.is_empty());
                }
                Ok(false) => {
                    if let Ok(st) = crate::gitrepo::state(d).await {
                        if let Some(p) = st.parent_repo {
                            repo_error = Some(format!("Der Projektordner liegt im Repository {p}; das Wiki braucht ein eigenes Repository je Projekt"));
                        }
                    }
                }
                Err(e) => repo_error = Some(e.to_string()),
            }
        }
        let version = match version {
            None => None,
            Some(vid) => {
                let v = crate::db::crud::get(db, "projektversion", vid)
                    .await?
                    .filter(|v| v.int("projekt_id") == Some(pid))
                    .ok_or_else(|| not_found(format!("Version #{vid} gehört nicht zu Projekt #{pid}")))?;
                let label = crate::domain::revisions::label(&v);
                let tag = crate::domain::revisions::git_ref(&v)
                    .map(|g| g.0)
                    .ok_or_else(|| conflict(format!("Version {label} hat keinen Git-Tag – ihr Stand des Wikis ist nicht festgehalten")))?;
                Some(VersionInfo { id: vid, label, tag })
            }
        };
        let frozen = crate::domain::revisions::frozen(db, &row).await?;
        Ok(Wiki { project_id: pid, dir, folder_error, repo, repo_error, branch, version, frozen, db_readonly: db.readonly })
    }

    /// Why nothing can be written (None: writing is possible, rights aside).
    pub fn readonly_reason(&self) -> Option<String> {
        if let Some(v) = &self.version {
            return Some(format!("Älterer Stand {} (Tag {}) – nur lesen", v.label, v.tag));
        }
        if let Some(f) = &self.frozen {
            return Some(format!("Das Projekt ist als Version {} eingefroren – das Wiki ist schreibgeschützt; erst „Neue Revision beginnen“", f.label));
        }
        if self.db_readonly {
            return Some("Datenbank ist schreibgeschützt geöffnet – das Wiki lässt sich nicht ändern".into());
        }
        if self.dir.is_none() {
            return Some(self.folder_error.clone().unwrap_or_else(|| "Für dieses Projekt ist kein Projektordner eingetragen – das Wiki liegt im Projektordner (wiki/)".into()));
        }
        if !self.repo {
            return Some(self.repo_error.clone().unwrap_or_else(|| "Der Projektordner ist noch kein Git-Repository – zuerst „Repository anlegen“".into()));
        }
        if self.branch.is_none() {
            return Some("Im Projektordner ist kein Zweig ausgecheckt (losgelöster HEAD) – das Wiki lässt sich nicht ändern".into());
        }
        None
    }

    fn rev(&self) -> Option<String> {
        self.version.as_ref().map(|v| format!("refs/tags/{}", v.tag))
    }

    /// The folder of a state read from git (a version or a commit): must be a repository.
    fn repo_dir(&self) -> Result<&Path> {
        match (&self.dir, self.repo) {
            (Some(d), true) => Ok(d),
            _ => Err(conflict(self.readonly_reason().filter(|_| self.version.is_none()).unwrap_or_else(|| "Der Projektordner ist kein Git-Repository – ältere Stände des Wikis gibt es nur aus dem Repository".into()))),
        }
    }

    /// The pages (names without `.md`), the start page first, then by name.
    pub async fn pages(&self) -> Result<Vec<String>> {
        let mut names = match self.rev() {
            Some(rev) => {
                let d = self.repo_dir()?;
                let o = must(d, &["-c", "core.quotePath=false", "ls-tree", "-r", "-z", "--name-only", &rev, "--", &format!("{DIR}/")]).await?;
                o.stdout
                    .split(|b| *b == 0)
                    .filter_map(|f| String::from_utf8(f.to_vec()).ok())
                    .filter_map(|f| f.strip_prefix(&format!("{DIR}/")).and_then(|r| r.strip_suffix(".md")).map(str::to_string))
                    .filter(|n| clean_page(n).ok().as_deref() == Some(n.as_str()))
                    .take(PAGES_MAX)
                    .collect()
            }
            None => match &self.dir {
                None => Vec::new(),
                Some(d) => {
                    let root = d.join(DIR);
                    tokio::task::spawn_blocking(move || walk_pages(&root)).await?
                }
            },
        };
        names.sort_by(|a, b| (a != START).cmp(&(b != START)).then_with(|| a.to_lowercase().cmp(&b.to_lowercase())).then_with(|| a.cmp(b)));
        Ok(names)
    }

    /// Content of page `name` (current state, the version shown, or `commit`); None: no such page.
    pub async fn read(&self, name: &str, commit: Option<&str>) -> Result<Option<Vec<u8>>> {
        let rel = page_rel(name);
        match (commit, self.rev()) {
            (Some(c), _) => self.read_git(&clean_commit(c)?, &rel, PAGE_MAX).await,
            (None, Some(rev)) => self.read_git(&rev, &rel, PAGE_MAX).await,
            (None, None) => match &self.dir {
                None => Ok(None),
                Some(d) => read_file(d, &rel, PAGE_MAX).await,
            },
        }
    }

    /// A picture below `wiki/` (path checked by the caller).
    pub async fn read_file(&self, path: &str, commit: Option<&str>) -> Result<Option<Vec<u8>>> {
        let rel = format!("{DIR}/{path}");
        match (commit, self.rev()) {
            (Some(c), _) => self.read_git(&clean_commit(c)?, &rel, IMAGE_MAX).await,
            (None, Some(rev)) => self.read_git(&rev, &rel, IMAGE_MAX).await,
            (None, None) => match &self.dir {
                None => Ok(None),
                Some(d) => read_file(d, &rel, IMAGE_MAX).await,
            },
        }
    }

    async fn read_git(&self, rev: &str, rel: &str, max: usize) -> Result<Option<Vec<u8>>> {
        let d = self.repo_dir()?;
        let spec = format!("{rev}:{rel}");
        let t = git(d, &["cat-file", "-t", &spec]).await?;
        if !t.ok {
            // an unknown commit is the caller's mistake, a missing file just missing
            if !git(d, &["cat-file", "-e", &format!("{rev}^{{commit}}")]).await?.ok {
                return Err(not_found(format!("Stand {rev} gibt es im Repository nicht")));
            }
            return Ok(None);
        }
        if t.text() != "blob" {
            return Ok(None);
        }
        let size: usize = must(d, &["cat-file", "-s", &spec]).await?.text().parse().unwrap_or(usize::MAX);
        if size > max {
            return Err(conflict(format!("{rel} ist zu groß ({} KiB, höchstens {} KiB)", size >> 10, max >> 10)));
        }
        Ok(Some(must(d, &["cat-file", "blob", &spec]).await?.stdout))
    }

    /// The commits that changed page `name` (newest first), up to the version shown.
    pub async fn history(&self, name: &str) -> Result<Vec<HistoryEntry>> {
        let d = self.repo_dir()?;
        let rel = page_rel(name);
        let n = format!("-n{HISTORY_MAX}");
        let mut args = vec!["log", n.as_str(), "--format=%H%x1f%an%x1f%aI%x1f%s"];
        let rev = self.rev();
        if let Some(r) = &rev {
            args.push(r);
        }
        args.extend(["--", rel.as_str()]);
        let o = git(d, &args).await?;
        if !o.ok {
            // a repository without commits has no history
            return Ok(Vec::new());
        }
        Ok(o.text()
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.splitn(4, '\x1f').collect();
                (f.len() == 4).then(|| HistoryEntry { commit: f[0].into(), author: f[1].into(), date: f[2].into(), subject: f[3].into() })
            })
            .collect())
    }

    /// The links of a page of this wiki for rendering.
    pub async fn links(&self, name: &str, commit: Option<&str>) -> Result<ProjectLinks> {
        let pages = self.pages().await.unwrap_or_default();
        Ok(ProjectLinks {
            id: self.project_id,
            dir: dir_of(name),
            pages,
            version: self.version.as_ref().map(|v| v.id),
            commit: commit.map(clean_commit).transpose()?,
        })
    }

    /// Renders Markdown of page `name` (links into this wiki, pictures from it).
    pub async fn render(&self, db: &crate::db::Db, name: &str, md: &str, commit: Option<&str>) -> Result<Rendered> {
        let r = Resolver::load_project(db, md, self.links(name, commit).await?).await?;
        Ok(crate::domain::wiki::render(md, &r))
    }
}

/// The page names below `root` (`wiki/`): Markdown files with valid names, no
/// hidden entries, no symlinks, at most [`PAGES_MAX`].
fn walk_pages(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if !std::fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) {
        return out;
    }
    let mut todo = vec![(root.to_path_buf(), String::new(), 0usize)];
    while let Some((dir, prefix, depth)) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(t) = e.file_type() else { continue };
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if t.is_dir() && depth + 1 < DEPTH_MAX {
                todo.push((e.path(), rel, depth + 1));
            } else if t.is_file() {
                if let Some(page) = rel.strip_suffix(".md") {
                    if clean_page(page).ok().as_deref() == Some(page) {
                        out.push(page.to_string());
                        if out.len() >= PAGES_MAX {
                            return out;
                        }
                    }
                }
            }
        }
    }
    out
}

/// `dir/rel` with no component that is a symlink (none may lead out of the folder).
fn safe_path(dir: &Path, rel: &str) -> Result<PathBuf> {
    let mut p = dir.to_path_buf();
    for c in rel.split('/') {
        p.push(c);
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => return Err(conflict(format!("{rel}: ein Teil des Pfads ist ein symbolischer Link – ElageR folgt ihm nicht"))),
            Ok(_) => {}
            Err(_) => break,
        }
    }
    Ok(dir.join(rel))
}

/// An entry on the way to `dir/rel` that differs from it only in case
/// (`wiki/Platine/` for `wiki/platine/x.md`): its path below `dir`. Such twins
/// break checkouts on Windows and macOS (one of them silently wins there).
fn case_twin(dir: &Path, rel: &str) -> Option<String> {
    let mut p = dir.to_path_buf();
    let mut done: Vec<String> = Vec::new();
    for c in rel.split('/') {
        let entries = std::fs::read_dir(&p).ok()?;
        let low = c.to_lowercase();
        let mut exact = false;
        for e in entries.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n == c {
                exact = true;
            } else if n.to_lowercase() == low {
                done.push(n);
                return Some(done.join("/"));
            }
        }
        if !exact {
            return None;
        }
        done.push(c.to_string());
        p.push(c);
    }
    None
}

/// Refuses `rel` when an entry differing only in case exists (except `except`, a rename's source).
fn refuse_twin(dir: &Path, rel: &str, except: Option<&str>) -> Result<()> {
    match case_twin(dir, rel) {
        Some(t) if Some(t.as_str()) != except => Err(conflict(format!(
            "„{}“ gibt es schon als „{}“ (nur Groß-/Kleinschreibung anders) – unter Windows und macOS wären das dieselben Dateien; den vorhandenen Namen verwenden",
            rel.strip_prefix("wiki/").unwrap_or(rel),
            t.strip_prefix("wiki/").unwrap_or(&t)
        ))),
        _ => Ok(()),
    }
}

async fn read_file(dir: &Path, rel: &str, max: usize) -> Result<Option<Vec<u8>>> {
    let p = safe_path(dir, rel)?;
    match tokio::fs::symlink_metadata(&p).await {
        Ok(m) if m.is_file() => {
            if m.len() as usize > max {
                return Err(conflict(format!("{rel} ist zu groß ({} KiB, höchstens {} KiB)", m.len() >> 10, max >> 10)));
            }
            Ok(Some(tokio::fs::read(&p).await?))
        }
        _ => Ok(None),
    }
}

/// The pictures in `wiki/bilder/` (folder and index), lowercase.
async fn image_names(dir: &Path) -> Result<std::collections::HashSet<String>> {
    let mut out = std::collections::HashSet::new();
    let folder = safe_path(dir, &format!("{DIR}/{IMAGE_DIR}"))?;
    if let Ok(mut rd) = tokio::fs::read_dir(&folder).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            out.insert(e.file_name().to_string_lossy().to_lowercase());
        }
    }
    let o = git(dir, &["-c", "core.quotePath=false", "ls-files", "-z", "--", &format!("{DIR}/{IMAGE_DIR}/")]).await?;
    if o.ok {
        let prefix = format!("{DIR}/{IMAGE_DIR}/");
        for f in o.text().split('\0') {
            if let Some(rest) = f.strip_prefix(&prefix) {
                out.insert(rest.split('/').next().unwrap_or(rest).to_lowercase());
            }
        }
    }
    Ok(out)
}

/// One commit of a page's history.
#[derive(Debug, Clone, Serialize)]
pub struct HistoryEntry {
    pub commit: String,
    pub author: String,
    /// ISO 8601
    pub date: String,
    pub subject: String,
}

/// Who changes the wiki.
#[derive(Debug, Clone)]
pub struct Editor {
    /// Author of the commit (the ElageR user; the AI's user name over MCP).
    pub actor: Actor,
    /// The logged-in user the folder's lock is compared with (None: token, MCP).
    pub writer: Option<String>,
}

/// A change of the wiki.
#[derive(Debug, Clone)]
pub enum Op {
    /// Write page `name`; `base` None: a new page.
    Save { name: String, markdown: String, base: Option<String> },
    Rename { name: String, to: String, base: Option<String> },
    Delete { name: String, base: Option<String> },
    /// A picture into `wiki/bilder/` (a free name is chosen when taken).
    Image { name: String, bytes: Vec<u8> },
    /// A dated section at the end of page `name` (created when missing),
    /// applied to the content under the guard: never overwrites. `ai`: noted
    /// by the AI (source line and commit message say so).
    Append { name: String, text: String, title: Option<String>, ai: bool },
}

/// Default page of [`Op::Append`].
pub const APPEND_PAGE: &str = "Learnings";

/// The section [`Op::Append`] adds: `## <YYYY-MM-DD HH:MM> – <title>`, a line
/// naming who noted it, then the text.
fn append_section(text: &str, title: Option<&str>, who: &str, ai: bool, now: chrono::DateTime<chrono::Local>) -> String {
    let when = now.format("%Y-%m-%d %H:%M");
    let head = match title {
        Some(t) => format!("## {when} – {t}"),
        None => format!("## {when}"),
    };
    let src = if ai { format!("*Notiert von KI ({who})*") } else { format!("*Notiert von {who}*") };
    format!("{head}\n\n{src}\n\n{}\n", text.trim_end())
}

/// What a change did.
#[derive(Debug, Clone, Serialize, Default)]
pub struct Saved {
    /// The page written (renamed: the new name).
    pub page: Option<String>,
    /// `base` of the page now (None: deleted).
    pub base: Option<String>,
    /// The commit made (None: nothing changed, or an untracked file removed).
    pub commit: Option<String>,
    /// Content was the same: no commit.
    pub unchanged: bool,
    /// A picture: its path below `wiki/` and the address it loads from.
    pub path: Option<String>,
    pub url: Option<String>,
}

/// Renaming and deleting name the state they act on (never blind).
fn need_base(base: Option<String>, what: &str) -> Result<String> {
    base.map(|b| b.trim().to_string()).filter(|b| !b.is_empty()).ok_or_else(|| invalid(format!("{what} braucht den Stand der Seite (base) – Seite neu laden und noch einmal versuchen")))
}

/// Removes the folders of `rel` below `wiki/` that are empty now (after a
/// rename, a delete or a failed write); `wiki/` itself stays.
async fn prune_empty(dir: &Path, rel: &str) {
    let top = dir.join(DIR);
    let mut p = dir.join(rel);
    while let Some(parent) = p.parent() {
        if parent == top || !parent.starts_with(&top) {
            break;
        }
        if tokio::fs::remove_dir(parent).await.is_err() {
            break;
        }
        p = parent.to_path_buf();
    }
}

/// The file is in HEAD exactly as it is in the folder (nothing to commit).
async fn committed_as_is(dir: &Path, rel: &str) -> Result<bool> {
    let o = git(dir, &["--literal-pathspecs", "ls-tree", "--name-only", "HEAD", "--", rel]).await?;
    if !o.ok || o.text().is_empty() {
        return Ok(false);
    }
    Ok(git(dir, &["--literal-pathspecs", "diff", "--quiet", "HEAD", "--", rel]).await?.ok)
}

/// Applies `op` in a task of its own: it runs to the end (lock released) even
/// when the caller goes away.
pub async fn apply(st: &crate::api::Shared, w: &Wiki, ed: &Editor, op: Op) -> Result<Saved> {
    if let Some(why) = w.readonly_reason() {
        return Err(conflict(why));
    }
    // names and sizes are checked before anything is locked
    let op = match op {
        Op::Save { name, markdown, base } => {
            if markdown.len() > PAGE_MAX {
                return Err(invalid(format!("Die Seite ist zu groß (höchstens {} KiB)", PAGE_MAX >> 10)));
            }
            Op::Save { name: clean_page(&name)?, markdown, base }
        }
        Op::Rename { name, to, base } => Op::Rename { name: clean_page(&name)?, to: clean_page(&to)?, base: Some(need_base(base, "Umbenennen")?) },
        Op::Delete { name, base } => Op::Delete { name: clean_page(&name)?, base: Some(need_base(base, "Löschen")?) },
        Op::Append { name, text, title, ai } => {
            if text.trim().is_empty() {
                return Err(invalid("Der Text zum Ergänzen ist leer"));
            }
            if text.len() > PAGE_MAX {
                return Err(invalid(format!("Der Text ist zu groß (höchstens {} KiB)", PAGE_MAX >> 10)));
            }
            // one line, no Markdown heading markup of its own
            let title: Option<String> = title
                .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ").trim_start_matches('#').trim().chars().take(200).collect())
                .filter(|t: &String| !t.is_empty());
            Op::Append { name: clean_page(&name)?, text, title, ai }
        }
        Op::Image { name, bytes } => {
            if bytes.is_empty() {
                return Err(invalid("Das Bild ist leer"));
            }
            if bytes.len() > IMAGE_MAX {
                return Err(invalid(format!("Das Bild ist zu groß (höchstens {} MiB)", IMAGE_MAX >> 20)));
            }
            let name = crate::releasefiles::clean_name(&name)?;
            let (stem, ext) = name.rsplit_once('.').ok_or_else(|| invalid(format!("„{name}“: Bilder brauchen eine Endung (png, jpg, gif, webp)")))?;
            let ext = ext.to_ascii_lowercase();
            let want = image_mime(&format!("x.{ext}")).ok_or_else(|| invalid(format!("„{name}“: nur Bilder als PNG, JPEG, GIF oder WebP (kein SVG)")))?;
            if sniff(&bytes) != Some(want) {
                return Err(invalid(format!("„{name}“: der Inhalt ist kein {} – Endung und Bild passen nicht zusammen", want.trim_start_matches("image/").to_uppercase())));
            }
            let name = format!("{stem}.{ext}");
            component(&name, &name)?;
            Op::Image { name, bytes }
        }
    };
    let (st, w, ed) = (st.clone(), w.clone(), ed.clone());
    tokio::spawn(async move {
        let dir = w.dir.clone().ok_or_else(|| conflict("Kein Projektordner"))?;
        let hold = Hold::take(&st, &dir, &ed).await?;
        // frozen or released meanwhile: checked again under the guard
        let r = match Wiki::open(&st, w.project_id, None).await {
            Ok(now) => match now.readonly_reason() {
                Some(why) => Err(conflict(why)),
                None => run_op(&now, &ed, &dir, op).await,
            },
            Err(e) => Err(e),
        };
        hold.let_go(&st).await;
        r
    })
    .await?
}

/// The folder's guard and, when ElageR took it for this change, its lock.
struct Hold {
    _guard: Vec<tokio::sync::OwnedMutexGuard<()>>,
    /// the lock row ElageR took for this change (released by its id only)
    taken: Option<folderlocks::FolderLock>,
    user: String,
}

impl Hold {
    async fn take(st: &AppState, dir: &Path, ed: &Editor) -> Result<Hold> {
        let (db, fa) = (&st.db, &st.files);
        let key = folderlocks::key(fa, dir);
        // no push, tag or lock change in between: the project folder (the git
        // push of projectgit guards it) and the lock's folder (WebDAV, the lock API)
        let mut on = vec![dir.to_path_buf()];
        on.extend(key.clone());
        let guard = folderlocks::guard(&on).await;
        let mut hold = Hold { _guard: guard, taken: None, user: ed.actor.user.clone() };
        let Some(key) = key else { return Ok(hold) };
        if !folderlocks::available(&*db.schema().await) {
            return Ok(hold);
        }
        let mine = |l: &folderlocks::FolderLock| ed.writer.as_deref().is_some_and(|u| l.held_by(u));
        let around: Vec<PathBuf> = folderlocks::keys(fa, dir).into_iter().filter(|k| k != &key).collect();
        if let Some(l) = folderlocks::find(db, fa, &around).await? {
            if !mine(&l) {
                return Err(folderlocks::locked_error(&l));
            }
        }
        match folderlocks::find(db, fa, std::slice::from_ref(&key)).await? {
            Some(l) if !mine(&l) => Err(folderlocks::locked_error(&l)),
            Some(l) if l.workstation.is_some() => Err(DomainError::Locked(format!(
                "Du hast das Projekt auf dem Arbeitsplatz {} ausgecheckt (elager-cli, seit {}) – das Wiki dort im Ordner wiki/ bearbeiten und mit dem Projekt hochladen, oder erst KiCad schließen; eine Änderung hier würde dein Hochladen blockieren",
                l.workstation.as_deref().unwrap_or(""),
                l.since_shown()
            ))
            .into()),
            // the writer's own lock (the GUI, KiCad over WebDAV): writing into the folder is theirs
            Some(_) => Ok(hold),
            None => {
                let user = ed.writer.clone().unwrap_or_else(|| ed.actor.user.clone());
                let (l, created) = folderlocks::acquire(db, fa, &key, &user, None).await?;
                if created {
                    hold.taken = Some(l);
                    hold.user = user;
                }
                Ok(hold)
            }
        }
    }

    async fn let_go(self, st: &AppState) {
        if let Some(l) = &self.taken {
            // only the row taken here, and only while no workstation took it over
            if let Err(e) = folderlocks::release_taken(&st.db, l, &self.user).await {
                tracing::error!("Wiki: Sperre von {} nicht aufgehoben: {e:#}", l.folder.display());
            }
        }
    }
}

/// Author and committer of a wiki commit: the ElageR user.
fn identity(a: &Actor) -> (String, String) {
    let name: String = a.user.trim().chars().filter(|c| !c.is_control() && !"<>".contains(*c)).collect();
    let name = if name.trim().is_empty() { "ElageR".to_string() } else { name.trim().to_string() };
    let host = if a.computer.trim().is_empty() { "elager" } else { a.computer.trim() };
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || ".-_".contains(c) { c } else { '_' }).collect::<String>();
    (name.clone(), format!("{}@{}", clean(&name), clean(host)))
}

async fn commit(dir: &Path, a: &Actor, project: i64, msg: &str, paths: &[&str]) -> Result<String> {
    let id = identity(a);
    let full = format!("{msg}\n\nElageR: Projekt #{project}");
    let mut args = vec!["--literal-pathspecs", "commit", "-q", "--no-verify", "-m", full.as_str(), "--"];
    args.extend_from_slice(paths);
    let o = run_env(dir, &args, Some(&id), TIMEOUT_LONG, &crate::githttp::isolated()).await?;
    if !o.ok {
        anyhow::bail!("git commit: {}", o.reason());
    }
    Ok(must(dir, &["rev-parse", "HEAD"]).await?.text())
}

async fn tracked(dir: &Path, rel: &str) -> Result<bool> {
    Ok(git(dir, &["--literal-pathspecs", "ls-files", "--error-unmatch", "--", rel]).await?.ok)
}

/// Last commit of a file, for a conflict message ("von Anna am 14.12.2026 10:03").
async fn last_change(dir: &Path, rel: &str) -> String {
    match git(dir, &["--literal-pathspecs", "log", "-1", "--format=%an%x1f%aI", "--", rel]).await {
        Ok(o) if o.ok && !o.text().is_empty() => {
            let t = o.text();
            let (who, when) = t.split_once('\x1f').unwrap_or((&t, ""));
            let when = chrono::DateTime::parse_from_rfc3339(when).map(|d| d.format("%d.%m.%Y %H:%M").to_string()).unwrap_or_default();
            format!(" (zuletzt von {who} am {when})")
        }
        _ => String::new(),
    }
}

/// Checks the base the caller worked on against the content now.
async fn check_base(dir: &Path, name: &str, now: Option<&[u8]>, base: Option<&str>) -> Result<()> {
    let base = base.map(str::trim).filter(|b| !b.is_empty());
    match (now, base) {
        (None, None) => Ok(()),
        (Some(_), None) => Err(conflict(format!("Die Seite „{name}“ gibt es schon – neu laden und dann ändern"))),
        (None, Some(_)) => Err(conflict(format!("Die Seite „{name}“ gibt es nicht mehr (inzwischen gelöscht oder umbenannt) – nichts gespeichert"))),
        (Some(c), Some(b)) if !base_of(c).eq_ignore_ascii_case(b) => {
            let who = last_change(dir, &page_rel(name)).await;
            Err(conflict(format!("Die Seite „{name}“ wurde inzwischen geändert{who} – nichts gespeichert; neu laden und die Änderung noch einmal machen")))
        }
        _ => Ok(()),
    }
}

/// Creates the folders of `rel` below `dir` (none may be a symlink).
async fn make_parents(dir: &Path, rel: &str) -> Result<PathBuf> {
    let p = safe_path(dir, rel)?;
    if let Some(parent) = p.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    // created meanwhile as a link by someone else: refuse
    safe_path(dir, rel)
}

/// Writes a file in one step (temporary file, then rename).
async fn write_atomic(p: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = p.with_file_name(format!(".wiki-{}.elager-tmp", uuid::Uuid::new_v4().simple()));
    tokio::fs::write(&tmp, bytes).await?;
    if let Err(e) = tokio::fs::rename(&tmp, p).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e.into());
    }
    Ok(())
}

/// Puts a file back as it was (after a failed commit) and out of the index.
async fn restore(dir: &Path, rel: &str, old: Option<&[u8]>) {
    let p = dir.join(rel);
    let _ = match old {
        Some(b) => write_atomic(&p, b).await,
        None => tokio::fs::remove_file(&p).await.map_err(Into::into),
    };
    let _ = git(dir, &["--literal-pathspecs", "reset", "-q", "--", rel]).await;
}

async fn run_op(w: &Wiki, ed: &Editor, dir: &Path, op: Op) -> Result<Saved> {
    let pid = w.project_id;
    let fail = |e: anyhow::Error| conflict(format!("Wiki: {e}"));
    match op {
        Op::Save { name, markdown, base } => {
            let rel = page_rel(&name);
            let old = read_file(dir, &rel, PAGE_MAX * 4).await?;
            check_base(dir, &name, old.as_deref(), base.as_deref()).await?;
            if old.is_none() {
                refuse_twin(dir, &rel, None)?;
            }
            let bytes = markdown.into_bytes();
            if old.as_deref() == Some(bytes.as_slice()) && committed_as_is(dir, &rel).await? {
                return Ok(Saved { base: Some(base_of(&bytes)), page: Some(name), unchanged: true, ..Default::default() });
            }
            let p = make_parents(dir, &rel).await?;
            write_atomic(&p, &bytes).await?;
            let msg = format!("Wiki: {name} {}", if old.is_some() { "geändert" } else { "angelegt" });
            let done = async {
                must(dir, &["--literal-pathspecs", "add", "-f", "--", &rel]).await?;
                commit(dir, &ed.actor, pid, &msg, &[&rel]).await
            }
            .await;
            match done {
                Ok(c) => {
                    tracing::info!("Projekt #{pid}: {msg} von {} (Commit {})", ed.actor.user, &c[..c.len().min(12)]);
                    Ok(Saved { base: Some(base_of(&bytes)), page: Some(name), commit: Some(c), ..Default::default() })
                }
                Err(e) => {
                    restore(dir, &rel, old.as_deref()).await;
                    if old.is_none() {
                        prune_empty(dir, &rel).await;
                    }
                    Err(fail(e))
                }
            }
        }
        Op::Rename { name, to, base } => {
            let (rel, rel_to) = (page_rel(&name), page_rel(&to));
            let old = read_file(dir, &rel, PAGE_MAX * 4).await?;
            if old.is_none() {
                return Err(not_found(format!("Die Seite „{name}“ gibt es nicht")));
            }
            check_base(dir, &name, old.as_deref(), base.as_deref()).await?;
            if name != to && safe_path(dir, &rel_to).is_ok_and(|p| p.exists()) {
                return Err(conflict(format!("Die Seite „{to}“ gibt es schon")));
            }
            // a page or folder differing only in case (the page itself may change its case)
            refuse_twin(dir, &rel_to, Some(&rel))?;
            if name == to {
                return Ok(Saved { page: Some(to), base: old.as_deref().map(base_of), unchanged: true, ..Default::default() });
            }
            let was_tracked = tracked(dir, &rel).await?;
            let p_to = make_parents(dir, &rel_to).await?;
            let p_from = safe_path(dir, &rel)?;
            tokio::fs::rename(&p_from, &p_to).await?;
            let msg = format!("Wiki: {name} → {to} umbenannt");
            let done = async {
                if was_tracked {
                    must(dir, &["--literal-pathspecs", "rm", "-q", "--cached", "--", &rel]).await?;
                }
                must(dir, &["--literal-pathspecs", "add", "-f", "--", &rel_to]).await?;
                let paths: Vec<&str> = if was_tracked { vec![&rel, &rel_to] } else { vec![&rel_to] };
                commit(dir, &ed.actor, pid, &msg, &paths).await
            }
            .await;
            match done {
                Ok(c) => {
                    tracing::info!("Projekt #{pid}: {msg} von {}", ed.actor.user);
                    prune_empty(dir, &rel).await;
                    Ok(Saved { page: Some(to), base: old.as_deref().map(base_of), commit: Some(c), ..Default::default() })
                }
                Err(e) => {
                    let _ = tokio::fs::rename(&p_to, &p_from).await;
                    let _ = git(dir, &["--literal-pathspecs", "reset", "-q", "--", &rel, &rel_to]).await;
                    prune_empty(dir, &rel_to).await;
                    Err(fail(e))
                }
            }
        }
        Op::Delete { name, base } => {
            let rel = page_rel(&name);
            let old = read_file(dir, &rel, PAGE_MAX * 4).await?;
            if old.is_none() {
                return Err(not_found(format!("Die Seite „{name}“ gibt es nicht")));
            }
            check_base(dir, &name, old.as_deref(), base.as_deref()).await?;
            if !tracked(dir, &rel).await? {
                // never committed: just the file goes
                tokio::fs::remove_file(safe_path(dir, &rel)?).await?;
                prune_empty(dir, &rel).await;
                return Ok(Saved { page: Some(name), ..Default::default() });
            }
            let msg = format!("Wiki: {name} gelöscht");
            let done = async {
                must(dir, &["--literal-pathspecs", "rm", "-q", "-f", "--", &rel]).await?;
                commit(dir, &ed.actor, pid, &msg, &[&rel]).await
            }
            .await;
            match done {
                Ok(c) => {
                    tracing::info!("Projekt #{pid}: {msg} von {}", ed.actor.user);
                    prune_empty(dir, &rel).await;
                    Ok(Saved { page: Some(name), commit: Some(c), ..Default::default() })
                }
                Err(e) => {
                    let _ = git(dir, &["--literal-pathspecs", "reset", "-q", "--", &rel]).await;
                    restore(dir, &rel, old.as_deref()).await;
                    Err(fail(e))
                }
            }
        }
        Op::Append { name, text, title, ai } => {
            let rel = page_rel(&name);
            let old = read_file(dir, &rel, PAGE_MAX * 4).await?;
            if old.is_none() {
                refuse_twin(dir, &rel, None)?;
            }
            let section = append_section(&text, title.as_deref(), &ed.actor.user, ai, chrono::Local::now());
            let content = match &old {
                Some(b) => {
                    let s = String::from_utf8_lossy(b);
                    let s = s.trim_end();
                    if s.is_empty() { section } else { format!("{s}\n\n{section}") }
                }
                None => format!("# {}\n\n{section}", title_of(&name)),
            };
            if content.len() > PAGE_MAX {
                return Err(invalid(format!("Die Seite „{name}“ würde zu groß (höchstens {} KiB) – eine neue Seite nehmen", PAGE_MAX >> 10)));
            }
            let bytes = content.into_bytes();
            let p = make_parents(dir, &rel).await?;
            write_atomic(&p, &bytes).await?;
            let msg = format!("Wiki: {name} {}{}", if old.is_some() { "ergänzt" } else { "angelegt" }, if ai { " (KI)" } else { "" });
            let done = async {
                must(dir, &["--literal-pathspecs", "add", "-f", "--", &rel]).await?;
                commit(dir, &ed.actor, pid, &msg, &[&rel]).await
            }
            .await;
            match done {
                Ok(c) => {
                    tracing::info!("Projekt #{pid}: {msg} von {}", ed.actor.user);
                    Ok(Saved { base: Some(base_of(&bytes)), page: Some(name), commit: Some(c), ..Default::default() })
                }
                Err(e) => {
                    restore(dir, &rel, old.as_deref()).await;
                    if old.is_none() {
                        prune_empty(dir, &rel).await;
                    }
                    Err(fail(e))
                }
            }
        }
        Op::Image { name, bytes } => {
            let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, "png"));
            // the folder itself must not have a twin (wiki/Bilder/)
            refuse_twin(dir, &format!("{DIR}/{IMAGE_DIR}"), None)?;
            // a free name, ignoring case: never replaces a picture, no twins
            let taken = image_names(dir).await?;
            let mut file = name.clone();
            let mut n = 1;
            while taken.contains(&file.to_lowercase()) {
                n += 1;
                if n > 999 {
                    return Err(conflict(format!("Kein freier Name für „{name}“")));
                }
                file = format!("{stem}-{n}.{ext}");
            }
            let path = format!("{IMAGE_DIR}/{file}");
            let rel = format!("{DIR}/{path}");
            let p = make_parents(dir, &rel).await?;
            write_atomic(&p, &bytes).await?;
            let msg = format!("Wiki: Bild {path} hinzugefügt");
            let done = async {
                must(dir, &["--literal-pathspecs", "add", "-f", "--", &rel]).await?;
                commit(dir, &ed.actor, pid, &msg, &[&rel]).await
            }
            .await;
            match done {
                Ok(c) => {
                    tracing::info!("Projekt #{pid}: {msg} von {}", ed.actor.user);
                    let url = ProjectLinks { id: pid, ..Default::default() }.file_url(&path);
                    Ok(Saved { path: Some(path), url: Some(url), commit: Some(c), ..Default::default() })
                }
                Err(e) => {
                    restore(dir, &rel, None).await;
                    Err(fail(e))
                }
            }
        }
    }
}

/// Overview of a project's wiki.
#[derive(Debug, Serialize)]
pub struct Overview {
    pub project_id: i64,
    /// A project folder is set and usable.
    pub folder: bool,
    /// It is its own git repository.
    pub repo: bool,
    pub start: &'static str,
    pub pages: Vec<PageInfo>,
    pub version: Option<VersionInfo>,
    /// Why the wiki cannot be changed (None: it can, given the rights).
    pub readonly: Option<String>,
    /// The caller may change it now (rights and state).
    pub writable: bool,
    /// "Repository anlegen" would help (folder without repository, caller may).
    pub can_init_repo: bool,
    /// The folder's lock, if someone holds it.
    pub lock: Option<folderlocks::FolderLock>,
    pub page_max: usize,
    pub image_max: usize,
}

#[derive(Debug, Serialize)]
pub struct PageInfo {
    pub name: String,
    pub title: String,
}

pub async fn overview(st: &AppState, w: &Wiki, may_write: bool) -> Result<Overview> {
    let pages = w.pages().await?.into_iter().map(|n| PageInfo { title: title_of(&n), name: n }).collect();
    let readonly = w.readonly_reason();
    let lock = match &w.dir {
        Some(_) if w.version.is_none() => folderlocks::of_project(&st.db, &st.files, w.project_id).await.unwrap_or(None),
        _ => None,
    };
    Ok(Overview {
        project_id: w.project_id,
        folder: w.dir.is_some(),
        repo: w.repo,
        start: START,
        pages,
        version: w.version.clone(),
        writable: readonly.is_none() && may_write,
        can_init_repo: may_write && w.dir.is_some() && !w.repo && w.repo_error.is_none() && w.version.is_none() && w.frozen.is_none() && !w.db_readonly,
        readonly,
        lock,
        page_max: PAGE_MAX,
        image_max: IMAGE_MAX,
    })
}

/// A page as read.
#[derive(Debug, Serialize)]
pub struct PageView {
    pub name: String,
    pub title: String,
    pub exists: bool,
    pub markdown: String,
    pub html: String,
    pub links: Vec<crate::domain::wiki::WikiLink>,
    /// What of the Markdown the HTML does not hold (see [`Rendered::lossy`]).
    pub lossy: Vec<&'static str>,
    /// SHA-256 of the content: the base of a change (None: the page does not exist).
    pub base: Option<String>,
    pub commit: Option<String>,
    pub version: Option<VersionInfo>,
}

/// Page `name` (current, at the version shown or at `commit`). A missing page of
/// the current state comes back with `exists: false`; of an older state: 404.
pub async fn page(st: &AppState, w: &Wiki, name: &str, commit: Option<&str>) -> Result<PageView> {
    let name = clean_page(name)?;
    let raw = w.read(&name, commit).await?;
    if raw.is_none() && (commit.is_some() || w.version.is_some()) {
        return Err(not_found(format!("Die Seite „{name}“ gibt es in diesem Stand nicht")));
    }
    let base = raw.as_deref().map(base_of);
    let markdown = raw.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let r = w.render(&st.db, &name, &markdown, commit).await?;
    Ok(PageView {
        title: title_of(&name),
        exists: base.is_some(),
        name,
        markdown,
        html: r.html,
        links: r.links,
        lossy: r.lossy,
        base,
        commit: commit.map(clean_commit).transpose()?,
        version: w.version.clone(),
    })
}

pub mod http {
    //! REST endpoints below `/api/projects/{id}/wiki`: overview (GET), page
    //! (GET/PUT/DELETE `…/page`), rename (POST `…/rename`), history (GET
    //! `…/history`), preview for the editor (POST `…/preview`), pictures (POST
    //! `…/images`, GET `…/files/{*path}`). Older states with `?version=` (a
    //! `projektversion` ID) or `?commit=`.

    use super::*;
    use crate::api::{lock_writer, server_tools_allowed, Access, ApiError, Shared, User};
    use axum::extract::{Path as P, Query, State};
    use axum::http::header;
    use axum::response::{IntoResponse, Response};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde::Deserialize;

    type R<T> = std::result::Result<Json<T>, ApiError>;

    pub fn routes() -> Router<Shared> {
        Router::new()
            .route("/projects/{id}/wiki", get(overview_h))
            .route("/projects/{id}/wiki/page", get(page_h).put(save_h).delete(delete_h))
            .route("/projects/{id}/wiki/rename", post(rename_h))
            .route("/projects/{id}/wiki/append", post(append_h))
            .route("/projects/{id}/wiki/history", get(history_h))
            .route("/projects/{id}/wiki/preview", post(preview_h))
            .route("/projects/{id}/wiki/images", post(image_h).layer(axum::extract::DefaultBodyLimit::max(IMAGE_MAX + 64 * 1024)))
            .route("/projects/{id}/wiki/files/{*path}", get(file_h))
    }

    #[derive(Deserialize, Default)]
    struct Q {
        version: Option<i64>,
        name: Option<String>,
        commit: Option<String>,
        base: Option<String>,
    }

    fn may_write(st: &Shared, access: &Access) -> bool {
        server_tools_allowed(st, access, &[crate::auth::Right::Projekte]).is_ok()
    }

    fn editor(access: &Access, a: Actor) -> Editor {
        Editor { actor: a, writer: lock_writer(access) }
    }

    async fn overview_h(State(st): State<Shared>, access: Access, P(id): P<i64>, Query(q): Query<Q>) -> R<Overview> {
        let w = Wiki::open(&st, id, q.version).await?;
        Ok(Json(overview(&st, &w, may_write(&st, &access)).await?))
    }

    async fn page_h(State(st): State<Shared>, P(id): P<i64>, Query(q): Query<Q>) -> R<PageView> {
        let w = Wiki::open(&st, id, q.version).await?;
        Ok(Json(page(&st, &w, q.name.as_deref().unwrap_or(START), q.commit.as_deref()).await?))
    }

    async fn history_h(State(st): State<Shared>, P(id): P<i64>, Query(q): Query<Q>) -> R<Vec<HistoryEntry>> {
        let w = Wiki::open(&st, id, q.version).await?;
        Ok(Json(w.history(&clean_page(q.name.as_deref().unwrap_or(START))?).await?))
    }

    #[derive(Deserialize)]
    struct SaveB {
        name: String,
        markdown: String,
        base: Option<String>,
    }

    async fn save_h(State(st): State<Shared>, access: Access, User(a): User, P(id): P<i64>, Json(b): Json<SaveB>) -> R<Saved> {
        server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte])?;
        let w = Wiki::open(&st, id, None).await?;
        Ok(Json(apply(&st, &w, &editor(&access, a), Op::Save { name: b.name, markdown: b.markdown, base: b.base }).await?))
    }

    async fn delete_h(State(st): State<Shared>, access: Access, User(a): User, P(id): P<i64>, Query(q): Query<Q>) -> R<Saved> {
        server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte])?;
        let w = Wiki::open(&st, id, None).await?;
        let name = q.name.ok_or_else(|| invalid("Parameter name fehlt"))?;
        Ok(Json(apply(&st, &w, &editor(&access, a), Op::Delete { name, base: q.base }).await?))
    }

    #[derive(Deserialize)]
    struct RenameB {
        name: String,
        to: String,
        base: Option<String>,
    }

    async fn rename_h(State(st): State<Shared>, access: Access, User(a): User, P(id): P<i64>, Json(b): Json<RenameB>) -> R<Saved> {
        server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte])?;
        let w = Wiki::open(&st, id, None).await?;
        Ok(Json(apply(&st, &w, &editor(&access, a), Op::Rename { name: b.name, to: b.to, base: b.base }).await?))
    }

    #[derive(Deserialize)]
    struct AppendB {
        name: Option<String>,
        text: String,
        title: Option<String>,
    }

    async fn append_h(State(st): State<Shared>, access: Access, User(a): User, P(id): P<i64>, Json(b): Json<AppendB>) -> R<Saved> {
        server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte])?;
        let w = Wiki::open(&st, id, None).await?;
        let op = Op::Append { name: b.name.unwrap_or_else(|| APPEND_PAGE.into()), text: b.text, title: b.title, ai: false };
        Ok(Json(apply(&st, &w, &editor(&access, a), op).await?))
    }

    #[derive(Deserialize)]
    struct PreviewB {
        name: Option<String>,
        markdown: String,
    }

    async fn preview_h(State(st): State<Shared>, P(id): P<i64>, Json(b): Json<PreviewB>) -> R<Rendered> {
        if b.markdown.len() > PAGE_MAX {
            return Err(invalid(format!("Die Seite ist zu groß (höchstens {} KiB)", PAGE_MAX >> 10)).into());
        }
        let w = Wiki::open(&st, id, None).await?;
        let name = clean_page(b.name.as_deref().unwrap_or(START))?;
        Ok(Json(w.render(&st.db, &name, &b.markdown, None).await?))
    }

    #[derive(Deserialize)]
    struct ImageQ {
        name: Option<String>,
    }

    async fn image_h(State(st): State<Shared>, access: Access, User(a): User, P(id): P<i64>, Query(q): Query<ImageQ>, body: axum::body::Bytes) -> R<Saved> {
        server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte])?;
        let w = Wiki::open(&st, id, None).await?;
        let name = q.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("bild.{}", sniff(&body).map(|m| m.trim_start_matches("image/")).unwrap_or("png").replace("jpeg", "jpg")));
        Ok(Json(apply(&st, &w, &editor(&access, a), Op::Image { name, bytes: body.to_vec() }).await?))
    }

    async fn file_h(State(st): State<Shared>, P((id, path)): P<(i64, String)>, Query(q): Query<Q>) -> std::result::Result<Response, ApiError> {
        let path = clean_file(&path)?;
        let mime = image_mime(&path).ok_or_else(|| invalid("Nur Bilder (PNG, JPEG, GIF, WebP) werden ausgeliefert"))?;
        let w = Wiki::open(&st, id, q.version).await?;
        let bytes = w.read_file(&path, q.commit.as_deref()).await?.ok_or_else(|| not_found(format!("Bild {path} nicht gefunden")))?;
        Ok((
            [
                (header::CONTENT_TYPE, mime.to_string()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'".to_string()),
                (header::REFERRER_POLICY, "no-referrer".to_string()),
                (header::CACHE_CONTROL, "private, no-cache".to_string()),
            ],
            bytes,
        )
            .into_response())
    }
}

#[cfg(test)]
#[path = "projectwiki_tests.rs"]
mod tests;
