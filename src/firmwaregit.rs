// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Firmware repository of a project over HTTP (server mode only): the second
//! repository of a project next to the hardware one ([`crate::projectgit`],
//! the project folder with its revisions `v<Version>-<Rev>`).
//!
//! - **Address:** `/git/projects/<id>/firmware.git`, keyed by the original
//!   project row (`ID_ID_Version` NULL) like the hardware repository; older
//!   version rows answer 404 naming the current project.
//! - **Where:** a bare repository `<id>.git` in the firmware folder of the server
//!   ([`default_root`]: `firmware` next to the library's bare repository, else
//!   next to `ProjektRoot`, e.g. `/var/lib/elager/firmware/12.git`). The folder
//!   lies outside the project folder storage and every WebDAV-writable folder
//!   ([`check_location`]) and is never served as files
//!   ([`crate::files::FileAccess::allowed`]): only git reaches it.
//! - **Created on demand:** "Firmware-Repository anlegen" ([`create`]: branch
//!   `main` with a first commit holding a `.gitignore` for build outputs). A read
//!   or a push never creates anything: 404.
//! - **No project lock:** the normal git workflow. Reading needs a login,
//!   pushing a named user with the right `projekte` (a token has no user).
//!   Frozen hardware revisions do not matter here.
//! - **What a push may change:** branches below `refs/heads/` – create, update,
//!   delete; `main` only by fast-forward and never deleted. No tag, no other ref
//!   (`receive.hideRefs`): the tags `fw-<x.y.z>` are made by ElagER only
//!   ("Firmware freigeben", [`release`]). Objects are checked
//!   (`receive.fsckObjects`); symlinks, submodules and secret or database
//!   files ([`refused_path`]) in any new commit refuse the push.
//! - **A push is received into a staging repository** inside the bare
//!   repository (`elager-incoming.git`, borrowing its objects, holding a copy of
//!   its branches), then ElagER decides under the repository's guard, to the end
//!   even when the client goes away, and takes the branches over
//!   (`fetch --atomic --prune`) – or refuses the whole push with `ng <ref> <reason>`
//!   (German), the repository stays as it was. Hooks never run, the system and
//!   global git configuration is ignored, a repository with its own filter
//!   drivers is refused, as for the hardware repository.

use crate::api::Shared;
use crate::dav::text;
use crate::domain::firmware::{self as fwdb, NewRelease, Release};
use crate::domain::{conflict, folderlocks, invalid, Actor, DomainError};
use crate::githttp::{isolated, Service};
use crate::gitrepo::{run_env, Out, TIMEOUT_LONG};
use anyhow::Result;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Name of the repository below the project's address.
const REPO: &str = "firmware.git";
/// Name of the firmware folder next to the library repository or `ProjektRoot`.
pub const DIR_NAME: &str = "firmware";
/// The default branch: fast-forward only, never deleted.
pub const MAIN: &str = "main";
/// Staging repository a push is received into (inside the bare repository).
const STAGING: &str = "elager-incoming.git";

/// `.gitignore` of a new firmware repository: build outputs and local state of
/// the usual tool chains (PlatformIO, CMake, Arduino, STM32CubeIDE, Keil, IAR, Zephyr).
pub const FIRMWARE_GITIGNORE: &str = "\
# Firmware build outputs and local state (written by ElagER)
build/
Build/
_build/
cmake-build-*/
out/
bin/
obj/
Debug/
Release/
.pio/
.pioenvs/
.piolibdeps/
.cache/
*.o
*.obj
*.d
*.su
*.elf
*.axf
*.out
*.bin
*.hex
*.srec
*.s19
*.uf2
*.dfu
*.map
*.lst
*.list
*.dep
# Keil
*.uvguix.*
*.uvoptx
# Never versioned
.env
*.env
*.pem
.ssh/
.gnupg/
# Operating systems and editors
.DS_Store
Thumbs.db
desktop.ini
*~
*.swp
";

/// Address of project `id`'s firmware repository (path only).
pub fn url_path(id: i64) -> String {
    format!("{}{id}/{REPO}", crate::projectgit::URL_PREFIX)
}

/// Project ID and the path below the repository: `/git/projects/<id>/firmware.git/<rest>`.
fn parse(path: &str) -> Option<(i64, &str)> {
    let rest = path.strip_prefix(crate::projectgit::URL_PREFIX)?;
    let (num, sub) = rest.split_once('/')?;
    let sub = sub.strip_prefix(REPO)?;
    if !(sub.is_empty() || sub.starts_with('/')) {
        return None;
    }
    if num.is_empty() || num.len() > 18 || num.starts_with('0') || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let id = num.parse::<i64>().ok().filter(|i| *i > 0)?;
    Some((id, sub))
}

/// Whether a request path is one of a firmware repository.
pub fn matches(path: &str) -> bool {
    parse(path).is_some()
}

/// Whether firmware repositories are served (server mode with project repositories and a firmware folder).
pub fn active(fa: &crate::files::FileAccess) -> bool {
    fa.project_git && fa.firmware_root.is_some()
}

/// Firmware folder of a server: `firmware` next to the library's bare
/// repository (`/var/lib/elager/library.git` → `/var/lib/elager/firmware`),
/// else next to `ProjektRoot`.
pub fn default_root(library_bare: Option<&Path>, project_root: Option<&Path>) -> Option<PathBuf> {
    let parent = library_bare.and_then(Path::parent).or_else(|| project_root.and_then(Path::parent))?;
    Some(parent.join(DIR_NAME))
}

/// Refuses a firmware folder that overlaps the project folder storage or a
/// WebDAV-writable folder (WebDAV could write into the repositories), holds a
/// document root, or holds HOME, a configuration or database folder.
pub fn check_location(dir: &Path, fa: &crate::files::FileAccess, protected: &[PathBuf]) -> std::result::Result<(), String> {
    check_data_dir("Firmware-Ordner", dir, fa, protected)
}

/// [`check_location`] for any folder of server data that must never be
/// reachable as files (`what` names it in the messages, e.g. "Firmware-Ordner").
pub fn check_data_dir(what: &str, dir: &Path, fa: &crate::files::FileAccess, protected: &[PathBuf]) -> std::result::Result<(), String> {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()));
    let d = canon(dir);
    let shown = dir.display();
    if d.parent().is_none() {
        return Err(format!("{what} {shown}: das Wurzelverzeichnis ist kein solcher Ordner"));
    }
    let overlaps = |p: &Path| d.starts_with(p) || p.starts_with(&d);
    if let Some(p) = &fa.project_root {
        if overlaps(p) {
            return Err(format!("{what} {shown} überschneidet sich mit der Projektordner-Ablage {}", p.display()));
        }
    }
    for w in &fa.dav_writable {
        if overlaps(w) {
            return Err(format!("{what} {shown} überschneidet sich mit dem über WebDAV beschreibbaren Ordner {}", w.display()));
        }
    }
    for r in &fa.roots {
        if r.starts_with(&d) {
            return Err(format!("{what} {shown} enthält den freigegebenen Ordner {}", r.display()));
        }
    }
    if let Some(l) = &fa.library {
        if overlaps(&l.checkout) {
            return Err(format!("{what} {shown} überschneidet sich mit der Bibliothek {}", l.checkout.display()));
        }
    }
    for p in protected {
        if canon(p).starts_with(&d) {
            return Err(format!("{what} {shown} enthält {} (Heimat-, Einstellungs- oder Datenbankordner)", p.display()));
        }
    }
    Ok(())
}

/// Creates the firmware folder if needed (0750) and returns it canonical.
pub fn setup_root(dir: &Path) -> Result<PathBuf> {
    if !dir.exists() {
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o750);
        b.create(dir).map_err(|e| anyhow::anyhow!("Firmware-Ordner {} lässt sich nicht anlegen: {e}", dir.display()))?;
    }
    let c = std::fs::canonicalize(dir)?;
    if !c.is_dir() {
        anyhow::bail!("Firmware-Ordner {} ist kein Ordner", dir.display());
    }
    Ok(c)
}

/// Bare repository of project `id` (whether it exists or not).
pub fn repo_dir(fa: &crate::files::FileAccess, id: i64) -> Option<PathBuf> {
    fa.firmware_root.as_ref().map(|r| r.join(format!("{id}.git")))
}

async fn git(dir: &Path, args: &[&str]) -> Result<Out> {
    run_env(dir, args, None, TIMEOUT_LONG, &isolated()).await
}

async fn must(dir: &Path, args: &[&str]) -> Result<Out> {
    let o = git(dir, args).await?;
    if !o.ok {
        anyhow::bail!("git {}: {}", args.iter().find(|a| !a.starts_with('-')).unwrap_or(&""), o.reason());
    }
    Ok(o)
}

/// Whether the firmware repository `dir` exists and may be served: a bare
/// repository without filter drivers of its own. Ok(false): nothing there.
pub async fn repo_ready(dir: &Path) -> Result<bool> {
    match tokio::fs::symlink_metadata(dir).await {
        Err(_) => return Ok(false),
        Ok(m) if !m.is_dir() => anyhow::bail!("{} ist kein Ordner – bitte von Hand prüfen", dir.display()),
        Ok(_) => {}
    }
    let o = git(dir, &["rev-parse", "--is-bare-repository"]).await?;
    if !o.ok || o.text() != "true" {
        anyhow::bail!("{} ist kein (bares) Git-Repository – bitte von Hand prüfen", dir.display());
    }
    let o = git(dir, &["config", "--show-scope", "--includes", "--name-only", "--get-regexp", r"^filter\..*\.(clean|smudge|process)$"]).await?;
    let local: Vec<String> = o.text().lines().filter_map(|l| l.split_once('\t')).filter(|(s, _)| matches!(*s, "local" | "worktree")).map(|(_, k)| k.to_string()).collect();
    if !local.is_empty() {
        anyhow::bail!("Das Firmware-Repository definiert eigene Git-Filter ({}); aus Sicherheitsgründen arbeitet ElagER damit nicht", local.join(", "));
    }
    Ok(true)
}

/// Repository configuration key holding the `IDGUID` of the project the
/// repository was made for: a project ID reused after a delete in EleLa (SQLite
/// without AUTOINCREMENT) must not inherit another project's firmware.
const OWNER_KEY: &str = "elager.projectGuid";

fn foreign(id: i64) -> anyhow::Error {
    conflict(format!(
        "Firmware-Repository gehört zu einem anderen Projekt: Projekt #{id} ist nicht das Projekt, für das es angelegt wurde (ID nach dem Löschen neu vergeben?) – bitte von Hand prüfen"
    ))
}

/// [`repo_ready`] for a request: also checks that the repository belongs to
/// the project with `guid` ([`OWNER_KEY`]). Errors are domain conflicts with a
/// message for clients (no server paths: those go to the log only).
pub async fn check_repo(repo: &Path, id: i64, guid: &str) -> Result<bool> {
    match repo_ready(repo).await {
        Ok(false) => Ok(false),
        Err(e) => {
            tracing::error!("Projekt #{id}: Firmware-Repository nicht nutzbar: {e:#}");
            Err(conflict(format!("Das Firmware-Repository von Projekt #{id} ist nicht nutzbar (Einzelheiten im Protokoll des Servers)")))
        }
        Ok(true) => {
            let o = git(repo, &["config", "--get", OWNER_KEY]).await?;
            let have = if o.ok { o.text() } else { String::new() };
            if have != guid {
                tracing::warn!("Projekt #{id}: Firmware-Repository {} gehört zu Projekt-GUID „{have}“, nicht „{guid}“", repo.display());
                return Err(foreign(id));
            }
            Ok(true)
        }
    }
}

async fn ref_commit(repo: &Path, r: &str) -> Option<String> {
    let o = git(repo, &["rev-parse", "-q", "--verify", &format!("{r}^{{commit}}")]).await.ok()?;
    (o.ok && !o.text().is_empty()).then(|| o.text())
}

/// Branches of a repository: ref name → commit.
async fn heads(repo: &Path) -> Result<BTreeMap<String, String>> {
    let o = must(repo, &["for-each-ref", "--format=%(refname) %(objectname)", "refs/heads/"]).await?;
    Ok(o.text().lines().filter_map(|l| l.split_once(' ')).map(|(r, s)| (r.to_string(), s.to_string())).collect())
}

/// Identity of the commits and tags ElagER makes for `user`.
fn identity(user: &str) -> (String, String) {
    let user = if user.trim().is_empty() { "ElageR" } else { user.trim() };
    let local: String = user.chars().map(|c| if c.is_ascii_alphanumeric() || ".-_".contains(c) { c } else { '_' }).collect();
    (user.to_string(), format!("{local}@elager"))
}

/// Result of "Firmware-Repository anlegen".
#[derive(Debug, Serialize)]
pub struct Created {
    /// false: it was there already
    pub created: bool,
    /// tip of `main`
    pub commit: Option<String>,
    /// address (path only)
    pub url: String,
}

fn not_served() -> anyhow::Error {
    conflict("Keine Firmware-Repositories auf diesem Server (nur im Serverbetrieb mit [Dateien] ProjektRoot)")
}

/// Creates the firmware repository of project `id` unless it exists: bare,
/// branch `main` with one commit holding [`FIRMWARE_GITIGNORE`]. Built under a
/// temporary name and moved into place, so a failure leaves nothing behind;
/// runs as a task of its own, so a client that goes away does not cut it short.
pub async fn create(st: &Shared, actor: &Actor, id: i64) -> Result<Created> {
    let (st, actor) = (st.clone(), actor.clone());
    tokio::spawn(async move { create_inner(&st, &actor, id).await }).await.map_err(|e| anyhow::anyhow!("Anlegen des Firmware-Repositorys abgebrochen: {e}"))?
}

async fn create_inner(st: &Shared, actor: &Actor, id: i64) -> Result<Created> {
    let p = fwdb::original_project(&st.db, id).await?;
    let guid = fwdb::project_guid(&p);
    let (Some(root), Some(repo)) = (st.files.firmware_root.clone().filter(|_| active(&st.files)), repo_dir(&st.files, id)) else {
        return Err(not_served());
    };
    // with the project key (see projecttrash): no move into the trash meanwhile
    let _g = folderlocks::guard(&[crate::domain::projecttrash::project_guard_key(id), repo.clone()]).await;
    fwdb::original_project(&st.db, id).await?;
    if check_repo(&repo, id, &guid).await? {
        return Ok(Created { created: false, commit: ref_commit(&repo, &format!("refs/heads/{MAIN}")).await, url: url_path(id) });
    }
    let stamp = format!("{}-{}", std::process::id(), chrono::Local::now().timestamp_millis());
    let work = root.join(format!("{id}.init-{stamp}"));
    let bare = root.join(format!("{id}.git.init-{stamp}"));
    let done = async {
        tokio::fs::create_dir(&work).await?;
        must(&work, &["init", "-q", "-b", MAIN]).await?;
        tokio::fs::write(work.join(".gitignore"), FIRMWARE_GITIGNORE).await?;
        must(&work, &["add", ".gitignore"]).await?;
        let o = run_env(&work, &["commit", "-q", "-m", "Firmware-Repository angelegt (ElagER)"], Some(&identity(&actor.user)), TIMEOUT_LONG, &isolated()).await?;
        if !o.ok {
            anyhow::bail!("git commit: {}", o.reason());
        }
        let b = bare.to_string_lossy().into_owned();
        must(&root, &["init", "-q", "--bare", "-b", MAIN, &b]).await?;
        // who pushed what: the reflog keeps the committer set from the login
        must(&bare, &["config", "core.logAllRefUpdates", "true"]).await?;
        must(&bare, &["config", OWNER_KEY, &guid]).await?;
        let w = work.to_string_lossy().into_owned();
        must(&bare, &["fetch", "-q", "--no-tags", &w, &format!("refs/heads/{MAIN}:refs/heads/{MAIN}")]).await?;
        tokio::fs::rename(&bare, &repo).await?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&work).await;
    if let Err(e) = done {
        let _ = tokio::fs::remove_dir_all(&bare).await;
        tracing::error!("Projekt #{id}: Firmware-Repository nicht angelegt: {e:#}");
        return Err(conflict(format!("Firmware-Repository von Projekt #{id} nicht angelegt (Einzelheiten im Protokoll des Servers)")));
    }
    let commit = ref_commit(&repo, &format!("refs/heads/{MAIN}")).await;
    tracing::info!("Projekt #{id}: Firmware-Repository {} angelegt (für {})", repo.display(), actor.user);
    Ok(Created { created: true, commit, url: url_path(id) })
}

/// What the project view shows of the firmware.
#[derive(Debug, Serialize)]
pub struct Overview {
    pub projekt_id: i64,
    /// the server serves firmware repositories
    pub available: bool,
    /// the repository exists
    pub repo: bool,
    /// why the repository cannot be used (damaged, filter drivers …)
    pub repo_error: Option<String>,
    /// address (path only; the REST answer puts the server in front)
    pub url: Option<String>,
    pub default_branch: &'static str,
    /// tip of `main`
    pub head: Option<String>,
    /// the release table exists (extension v18)
    pub releases_available: bool,
    pub releases: Vec<Release>,
    /// hardware revisions of the project (for the release dialog)
    pub hardware: Vec<fwdb::Hardware>,
}

/// Firmware state of project `id` (the original row; an older one is 404).
pub async fn overview(st: &Shared, id: i64) -> Result<Overview> {
    let releases = fwdb::list(&st.db, id).await?;
    let guid = fwdb::project_guid(&fwdb::original_project(&st.db, id).await?);
    let available = active(&st.files);
    let (mut repo, mut repo_error, mut head) = (false, None, None);
    if let Some(dir) = repo_dir(&st.files, id).filter(|_| available) {
        match check_repo(&dir, id, &guid).await {
            Ok(true) => {
                repo = true;
                head = ref_commit(&dir, &format!("refs/heads/{MAIN}")).await;
            }
            Ok(false) => {}
            // the other project's repository: refused like every other access
            Err(e) if e.to_string() == foreign(id).to_string() => return Err(e),
            Err(e) => repo_error = Some(e.to_string()),
        }
    }
    Ok(Overview {
        projekt_id: id,
        available,
        repo,
        repo_error,
        url: repo.then(|| url_path(id)),
        default_branch: MAIN,
        head,
        releases_available: fwdb::available(&*st.db.schema().await),
        releases,
        hardware: fwdb::revisions(&st.db, id).await?,
    })
}

/// Commit of `want` in the repository (default: tip of `main`): a commit ID (hex,
/// 7 to 64 digits) or a branch; it must lie on a branch.
async fn resolve_commit(repo: &Path, want: Option<&str>) -> Result<String> {
    let want = want.map(str::trim).filter(|w| !w.is_empty());
    let sha = match want {
        None => ref_commit(repo, &format!("refs/heads/{MAIN}")).await.ok_or_else(|| conflict(format!("Der Zweig {MAIN} des Firmware-Repositorys hat noch keinen Commit")))?,
        Some(w) => {
            let hex = (7..=64).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_hexdigit());
            let branch = !w.starts_with('-') && !w.contains("..") && w.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c));
            let by_branch = if branch { ref_commit(repo, &format!("refs/heads/{w}")).await } else { None };
            let by_hex = if hex && by_branch.is_none() { ref_commit(repo, &w.to_ascii_lowercase()).await } else { None };
            by_branch.or(by_hex).ok_or_else(|| invalid(format!("Commit oder Zweig „{w}“ gibt es im Firmware-Repository nicht")))?
        }
    };
    let on = must(repo, &["for-each-ref", "--count=1", "--format=%(refname)", "--contains", &sha, "refs/heads/"]).await?;
    if on.text().is_empty() {
        return Err(invalid(format!("Commit {} liegt auf keinem Zweig des Firmware-Repositorys", &sha[..sha.len().min(12)])));
    }
    Ok(sha)
}

/// Marker line ElagER writes into the message of a release tag.
fn tag_marker(id: i64, guid: &str) -> String {
    format!("ElageR: Projekt #{id} ({guid})")
}

/// Whether the existing tag `tag` is one ElagER made for this project on
/// `commit` (annotated, with [`tag_marker`]): left behind by a release whose
/// database step never ran (server stopped), so a retry takes it over.
async fn adoptable(repo: &Path, tag: &str, id: i64, guid: &str, commit: &str) -> Result<bool> {
    let r = format!("refs/tags/{tag}");
    let kind = must(repo, &["for-each-ref", "--format=%(objecttype)", &r]).await?.text();
    if kind != "tag" {
        return Ok(false);
    }
    let body = must(repo, &["for-each-ref", "--format=%(contents)", &r]).await?.text();
    let marker = tag_marker(id, guid);
    Ok(body.lines().any(|l| l.trim() == marker) && ref_commit(repo, &r).await.as_deref() == Some(commit))
}

/// "Firmware freigeben": the annotated tag `fw-<x.y.z>` on the chosen commit
/// (default: tip of `main`) and its row in `elager_firmware_release`. Refuses a
/// version that is not strict `x.y.z`, a tag that exists (in the table, or in
/// the repository unless ElagER made it for this project on this commit and
/// only the row is missing: then it is taken over) and hardware revisions that
/// are not this project's. Runs as a task of its own (a client that goes away
/// does not leave a tag without its row); a failed database step removes the tag again.
pub async fn release(st: &Shared, actor: &Actor, id: i64, r: &NewRelease) -> Result<Release> {
    let (st, actor, r) = (st.clone(), actor.clone(), r.clone());
    tokio::spawn(async move { release_inner(&st, &actor, id, &r).await }).await.map_err(|e| anyhow::anyhow!("Firmware-Freigabe abgebrochen: {e}"))?
}

async fn release_inner(st: &Shared, actor: &Actor, id: i64, r: &NewRelease) -> Result<Release> {
    let (version, tag, hw) = fwdb::prepare(&st.db, id, r).await?;
    if !active(&st.files) {
        return Err(not_served());
    }
    let repo = repo_dir(&st.files, id).ok_or_else(not_served)?;
    let p = fwdb::original_project(&st.db, id).await?;
    let guid = fwdb::project_guid(&p);
    // no push and no second release on this repository meanwhile
    let _g = folderlocks::guard(&[crate::domain::projecttrash::project_guard_key(id), repo.clone()]).await;
    fwdb::original_project(&st.db, id).await?;
    if !check_repo(&repo, id, &guid).await? {
        return Err(conflict(format!("Projekt #{id} hat noch kein Firmware-Repository – erst „Firmware-Repository anlegen“")));
    }
    let commit = resolve_commit(&repo, r.commit.as_deref()).await?;
    let adopt = if git(&repo, &["rev-parse", "-q", "--verify", &format!("refs/tags/{tag}")]).await?.ok {
        if !adoptable(&repo, &tag, id, &guid, &commit).await? {
            return Err(conflict(format!("Tag {tag} gibt es im Firmware-Repository schon")));
        }
        tracing::warn!("Projekt #{id}: Tag {tag} ohne Freigabe-Eintrag gefunden (von ElagER, gleicher Commit) – wird übernommen");
        true
    } else {
        false
    };
    if !adopt {
        use crate::db::RowExt;
        let mut msg = format!("{} – Firmware {version}", p.text("bezeichnung").unwrap_or_else(|| format!("Projekt #{id}")));
        if let Some(n) = r.note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            msg.push_str("\n\n");
            msg.push_str(n);
        }
        msg.push_str("\n\n");
        msg.push_str(&tag_marker(id, &guid));
        let o = run_env(&repo, &["tag", "-a", &tag, "-m", &msg, &commit], Some(&identity(&actor.user)), TIMEOUT_LONG, &isolated()).await?;
        if !o.ok {
            tracing::error!("Projekt #{id}: Tag {tag} nicht angelegt: {}", o.reason());
            return Err(conflict(format!("Tag {tag} nicht angelegt (Einzelheiten im Protokoll des Servers)")));
        }
    }
    let new_id = match fwdb::insert(&st.db, actor, id, &guid, &version, &tag, &commit, r.note.as_deref(), &hw).await {
        Ok(n) => n,
        Err(e) => {
            if !adopt {
                if let Err(e2) = must(&repo, &["tag", "-d", &tag]).await {
                    tracing::warn!("Projekt #{id}: Tag {tag} nach Fehler nicht entfernt: {e2}");
                }
            }
            return Err(e);
        }
    };
    tracing::info!("Projekt #{id}: Firmware {tag} auf {} freigegeben (von {})", &commit[..commit.len().min(12)], actor.user);
    fwdb::list(&st.db, id).await?.into_iter().find(|x| x.id == new_id).ok_or_else(|| anyhow::anyhow!("Freigabe nach dem Anlegen nicht gefunden"))
}

// ---------------------------------------------------------------- push

/// A path no commit of a firmware repository may hold: secrets and database
/// files (`.env`, `*.pem`, `.ssh/`, `.gnupg/`, `*.ini` such as `EleLa.ini`,
/// SQLite files …). Unlike the project folders, PlatformIO's `platformio.ini`
/// (that exact name, in any folder) and hidden entries
/// such as `.vscode/` or `.github/` are fine: nothing here is a shared folder
/// whose files go out unasked, everything was pushed on purpose.
pub fn refused_path(path: &str) -> bool {
    path.split('/').any(|c| {
        let l = c.to_lowercase();
        matches!(l.as_str(), ".ssh" | ".gnupg") || (crate::gitpaths::sensitive_name(c) && l != "platformio.ini")
    })
}

/// (new mode, path) of `git log --raw -z` (commit IDs in between are skipped).
fn log_entries(out: &[u8]) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let mut it = out.split(|b| *b == 0);
    while let Some(tok) = it.next() {
        let head = String::from_utf8_lossy(tok);
        let Some(meta) = head.trim_start_matches(['\n', '\r']).strip_prefix(':') else { continue };
        let mode = meta.split(' ').nth(1).unwrap_or("").to_string();
        if let Some(p) = it.next() {
            v.push((mode, String::from_utf8_lossy(p).into_owned()));
        }
    }
    v
}

/// The staging repository is usable: bare, its object store borrows the
/// repository's objects.
async fn staging_intact(sp: &Path) -> bool {
    let alternates = tokio::fs::read_to_string(sp.join("objects").join("info").join("alternates")).await.unwrap_or_default();
    tokio::fs::metadata(sp.join("HEAD")).await.is_ok_and(|m| m.is_file())
        && tokio::fs::metadata(sp.join("refs")).await.is_ok_and(|m| m.is_dir())
        && alternates.lines().any(|l| l.trim() == "../../objects")
}

/// Creates the staging repository if needed and sets its branches to the
/// repository's (nothing else in it). The caller holds the repository's guard.
async fn prepare_staging(repo: &Path) -> Result<PathBuf> {
    let sp = repo.join(STAGING);
    if tokio::fs::symlink_metadata(&sp).await.is_ok() && !staging_intact(&sp).await {
        tracing::warn!("{}: Zwischen-Repository beschädigt – wird neu angelegt", sp.display());
        match tokio::fs::symlink_metadata(&sp).await {
            Ok(m) if m.is_dir() => tokio::fs::remove_dir_all(&sp).await?,
            _ => tokio::fs::remove_file(&sp).await?,
        }
    }
    if tokio::fs::symlink_metadata(&sp).await.is_err() {
        must(repo, &["init", "-q", "--bare", STAGING]).await?;
        let info = sp.join("objects").join("info");
        tokio::fs::create_dir_all(&info).await?;
        tokio::fs::write(info.join("alternates"), "../../objects\n").await?;
    }
    must(&sp, &["symbolic-ref", "HEAD", &format!("refs/heads/{MAIN}")]).await?;
    let want = heads(repo).await?;
    let have = must(&sp, &["for-each-ref", "--format=%(refname)"]).await?.text();
    for r in have.lines().filter(|r| !r.is_empty() && !want.contains_key(*r)) {
        must(&sp, &["update-ref", "-d", r]).await?;
    }
    for (r, sha) in &want {
        must(&sp, &["update-ref", r, sha]).await?;
    }
    // leftovers of a push that was cut short (server stopped before the decision)
    clear_staging_objects(&sp).await;
    Ok(sp)
}

/// Removes what a push left in the staging object store (taken over or refused).
async fn clear_staging_objects(sp: &Path) {
    let objects = sp.join("objects");
    let Ok(mut rd) = tokio::fs::read_dir(&objects).await else { return };
    while let Ok(Some(e)) = rd.next_entry().await {
        let name = e.file_name().to_string_lossy().into_owned();
        if name == "pack" || (name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit())) {
            let _ = tokio::fs::remove_dir_all(e.path()).await;
        }
    }
}

/// Configuration of a receive call (staging repository): branches only.
fn receive_config(body_max: u64) -> Vec<(String, String)> {
    let mut c: Vec<(String, String)> = [
        ("receive.denyNonFastForwards", "false"),
        ("receive.denyDeletes", "false"),
        ("receive.fsckObjects", "true"),
        ("http.receivepack", "true"),
        ("core.logAllRefUpdates", "false"),
        // no tags (the releases are ElagER's), no notes or other refs
        ("receive.hideRefs", "refs/"),
        ("receive.hideRefs", "!refs/heads/"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    c.push(("receive.maxInputSize".into(), body_max.to_string()));
    c
}

/// Configuration of a fetch/clone call: branches and tags.
fn upload_config() -> Vec<(String, String)> {
    vec![("http.uploadpack".into(), "true".into()), ("uploadpack.hideRefs".into(), "refs/elager".into())]
}

/// Ok(false): nothing changed; Ok(true): taken over; Err: refused.
async fn decide_inner(repo: &Path, sp: &Path, user: &str) -> std::result::Result<bool, String> {
    let failed = |e: anyhow::Error| format!("Prüfung fehlgeschlagen: {e}");
    let old = heads(repo).await.map_err(failed)?;
    let new = heads(sp).await.map_err(failed)?;
    if old == new {
        return Ok(false);
    }
    let main = format!("refs/heads/{MAIN}");
    if let Some(o) = old.get(&main) {
        let Some(n) = new.get(&main) else { return Err(format!("der Zweig {MAIN} lässt sich nicht löschen")) };
        if o != n && !git(sp, &["merge-base", "--is-ancestor", o, n]).await.map_err(failed)?.ok {
            return Err(format!("kein Fast-Forward auf {MAIN} – erst holen (git pull --rebase)"));
        }
    }
    // every commit new to the repository, not only the final trees: the history goes out to every reader
    let tips: Vec<&str> = new.iter().filter(|(r, s)| old.get(*r) != Some(*s)).map(|(_, s)| s.as_str()).collect();
    if !tips.is_empty() {
        let known = must(repo, &["for-each-ref", "--format=%(objectname)", "refs/heads/", "refs/tags/"]).await.map_err(failed)?.text();
        let mut args: Vec<&str> = vec!["log", "-z", "--raw", "--no-renames", "--no-abbrev", "--ignore-submodules=none", "-m", "--root", "--format=%H"];
        args.extend(tips.iter().copied());
        args.push("--not");
        args.extend(known.lines().filter(|l| !l.is_empty()));
        let out = must(sp, &args).await.map_err(failed)?;
        let entries = log_entries(&out.stdout);
        let links: Vec<&str> = entries.iter().filter(|(m, _)| m == "120000" || m == "160000").map(|(_, p)| p.as_str()).take(3).collect();
        if !links.is_empty() {
            return Err(format!("symbolische Links und Submodule gehören nicht ins Firmware-Repository: {}", links.join(", ")));
        }
        let mut bad: Vec<&str> = entries.iter().filter(|(m, p)| m != "000000" && refused_path(p)).map(|(_, p)| p.as_str()).collect();
        bad.sort_unstable();
        bad.dedup();
        if !bad.is_empty() {
            return Err(format!(
                "Geheimnisse und Datenbanken (.env, *.pem, .ssh/, *.db …) gehören nicht ins Firmware-Repository: {}{}",
                bad.iter().take(3).copied().collect::<Vec<_>>().join(", "),
                if bad.len() > 3 { " …" } else { "" }
            ));
        }
    }
    let mut env: Vec<(&str, std::ffi::OsString)> = isolated().iter().map(|(k, v)| (*k, v.to_os_string())).collect();
    let (name, mail) = identity(user);
    env.push(("GIT_COMMITTER_NAME", name.into()));
    env.push(("GIT_COMMITTER_EMAIL", mail.into()));
    let env: Vec<(&str, &std::ffi::OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
    let sp_s = sp.to_string_lossy().into_owned();
    let o = run_env(repo, &["fetch", "-q", "--atomic", "--no-tags", "--prune", "--update-head-ok", &sp_s, "+refs/heads/*:refs/heads/*"], None, TIMEOUT_LONG, &env).await.map_err(failed)?;
    if !o.ok {
        return Err(format!("Übernahme ins Firmware-Repository fehlgeschlagen ({})", o.reason()));
    }
    if heads(repo).await.map_err(failed)? != new {
        return Err("Firmware-Repository nach der Übernahme nicht auf dem gesendeten Stand".into());
    }
    Ok(true)
}

/// Everything ElagER checks and does after git took a push into the staging
/// repository; returns the report for the client (refused: `ng` with the reason).
async fn decide(id: i64, repo: PathBuf, user: String, report: Vec<u8>) -> Vec<u8> {
    let sp = repo.join(STAGING);
    let out = decide_inner(&repo, &sp, &user).await;
    clear_staging_objects(&sp).await;
    match out {
        Ok(false) => report,
        Ok(true) => {
            tracing::info!("Projekt #{id}: Firmware-Push von {user} angenommen");
            report
        }
        Err(reason) => {
            tracing::warn!("Projekt #{id}: Firmware-Push von {user} abgelehnt: {reason}");
            crate::githttp::reject_report(&report, &reason).unwrap_or_else(|| {
                tracing::error!("Projekt #{id}: Rückmeldung von git nicht lesbar – Ablehnung nur im Log");
                report
            })
        }
    }
}

/// Every request below `/git/projects/<id>/firmware.git`.
pub async fn handle(State(st): State<Shared>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    let Some((id, rest)) = parse(&path) else {
        return text(StatusCode::NOT_FOUND, "Nicht gefunden (Firmware-Repositories: /git/projects/<Projekt-ID>/firmware.git)");
    };
    if !active(&st.files) {
        return text(StatusCode::NOT_FOUND, "Keine Firmware-Repositories auf diesem Server (nur im Serverbetrieb mit [Dateien] ProjektRoot)");
    }
    let method = req.method().clone();
    let Some((sub, query, service)) = crate::githttp::endpoint(&method, rest, req.uri().query()) else {
        return text(StatusCode::NOT_FOUND, "Nicht gefunden (nur Git über Smart-HTTP)");
    };
    let push = service == Service::ReceivePack;
    let body_max = crate::library::BODY_MAX;
    let caller = match crate::githttp::prelude(&st, &req, push, "in ein Firmware-Repository", body_max).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let refused = |e: anyhow::Error| match e.downcast_ref::<DomainError>() {
        Some(DomainError::NotFound(m)) => text(StatusCode::NOT_FOUND, m),
        Some(DomainError::Conflict(m)) => text(StatusCode::CONFLICT, m),
        _ => {
            tracing::error!("Projekt #{id} (Firmware-Git): {e:#}");
            text(StatusCode::INTERNAL_SERVER_ERROR, "Datenbank- oder Git-Fehler")
        }
    };
    let guid = match fwdb::original_project(&st.db, id).await {
        Ok(p) => fwdb::project_guid(&p),
        Err(e) => return refused(e),
    };
    let (Some(root), Some(repo)) = (st.files.firmware_root.clone(), repo_dir(&st.files, id)) else {
        return text(StatusCode::NOT_FOUND, "Keine Firmware-Repositories auf diesem Server");
    };
    let label = format!("Projekt #{id} (Firmware)");
    let missing = || {
        text(
            StatusCode::NOT_FOUND,
            &format!("Projekt #{id} hat noch kein Firmware-Repository – es entsteht, wenn jemand mit dem Recht „Projekte“ in ElagER „Firmware-Repository anlegen“ wählt"),
        )
    };
    match check_repo(&repo, id, &guid).await {
        Ok(true) => {}
        Ok(false) => return missing(),
        Err(e) => return refused(e),
    }
    let repo_name = format!("/{id}.git");
    if !push {
        let target = crate::githttp::Target { label: label.clone(), root, repo: repo_name.into(), timeout: crate::library::BACKEND_TIMEOUT, body_max, config: upload_config() };
        return match crate::githttp::backend(&target, req, sub, query, &caller, false, None).await {
            Ok(r) => r,
            Err(e) => crate::githttp::failed(&label, e),
        };
    }
    let Some(writer) = caller.user.writer().map(str::to_string) else {
        return text(StatusCode::FORBIDDEN, "Hochladen in ein Firmware-Repository nur als angemeldeter ElagER-Benutzer (Benutzername und Kennwort) – der Token hat keinen Benutzer");
    };
    // no second push and no release on this repository until ElagER decided
    let guard = folderlocks::guard(&[crate::domain::projecttrash::project_guard_key(id), repo.clone()]).await;
    // (in the trash or removed meanwhile? then there is nothing to push into)
    if let Err(e) = fwdb::original_project(&st.db, id).await {
        return refused(e);
    }
    match check_repo(&repo, id, &guid).await {
        Ok(true) => {}
        Ok(false) => return missing(),
        Err(e) => return refused(e),
    }
    if let Err(e) = prepare_staging(&repo).await {
        return crate::githttp::failed(&label, e);
    }
    let target = crate::githttp::Target {
        label: label.clone(),
        root,
        repo: format!("{repo_name}/{STAGING}").into(),
        timeout: crate::library::BACKEND_TIMEOUT,
        body_max,
        config: receive_config(body_max),
    };
    if sub != "/git-receive-pack" {
        // the advertisement: the staging repository is set, the push itself sets it again
        drop(guard);
        return match crate::githttp::backend(&target, req, sub, query, &caller, true, None).await {
            Ok(r) => r,
            Err(e) => crate::githttp::failed(&label, e),
        };
    }
    let repo2 = repo.clone();
    let after: crate::githttp::AfterPush = Box::new(move |report| {
        Box::pin(async move {
            let fallback = report.clone();
            // runs to the end even when the client goes away; the guard goes with it
            tokio::spawn(async move {
                let _g = guard;
                decide(id, repo2, writer, report).await
            })
            .await
            .unwrap_or_else(|e| {
                tracing::error!("Projekt #{id}: Übernahme des Firmware-Pushs abgebrochen: {e}");
                crate::githttp::reject_report(&fallback, "Übernahme abgebrochen").unwrap_or(fallback)
            })
        })
    });
    match crate::githttp::backend(&target, req, sub, query, &caller, true, Some(after)).await {
        Ok(r) => r,
        Err(e) => crate::githttp::failed(&label, e),
    }
}

#[cfg(test)]
#[path = "firmwaregit_tests.rs"]
mod tests;
