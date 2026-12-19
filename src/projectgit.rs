// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Project folders as git repositories over HTTP (server mode only), for the
//! workstation client `elager-cli`: lock the project, clone/fetch it, run KiCad,
//! commit and push, release the lock.
//!
//! - **Address:** `/git/projects/<id>.git` with the ID of the project (the
//!   original row, `ID_ID_Version` NULL). The ID stays the same over revisions
//!   ("Neue Revision beginnen" copies the old state to a new row) and over a
//!   renamed folder, and contains nothing a path could be built from; older
//!   version rows answer 404 with the current project's ID.
//! - **Repository:** the project folder itself (`projekt.Handbuch`, its own
//!   `.git`) is the repository clients fetch from, as for the revision tags
//!   `v<Version>-<Rev>` ([`crate::domain::revisions`]); WebDAV, the 3D and Gerber
//!   views see what was pushed. Only folders directly below `[Dateien] ProjektRoot`
//!   are served (the ones a lock covers, [`folder`]).
//! - **A push never touches the folder by itself:** git receives it into a
//!   staging repository inside the folder's `.git` (`elager-incoming.git`, bare,
//!   borrowing the folder's objects), set to the folder's branch before every
//!   push. Then ElageR decides ([`decide`], under the folder's
//!   [`folderlocks::guard`], to the end even when the client goes away): lock
//!   holder and frozen state checked again, fast-forward, no changed path that
//!   ElageR never hands out ([`crate::gitrepo::withheld_import`]: hidden entries,
//!   settings/database files, lock and backup files; a damaged staging
//!   repository is built again) – then it fetches the commit
//!   into the folder and fast-forwards its branch and files with
//!   `merge --ff-only --no-overwrite-ignore`: local changes, untracked or ignored
//!   files in the way refuse the push, nothing is overwritten. A refusal turns
//!   git's report into `ng <ref> <reason>` (German), the folder stays as it was.
//! - **No repository yet:** taking the project's lock (`/api/folder-lock?project=`),
//!   "Repository anlegen" or the first push of the lock holder creates it
//!   (`gitrepo::init`): KiCad `.gitignore` unless present, all files except the
//!   withheld ones, which stay in the folder. A read never creates anything: 404.
//! - **Rights:** reading (clone, fetch) needs a login; pushing the right
//!   `projekte` and the project's lock ([`crate::domain::folderlocks`]) held by
//!   the same user and, when the lock names a workstation, sent from that
//!   workstation (header `X-ElageR-Workstation`, declared by the client: it
//!   guards against mistakes, not against the same user). No project row using
//!   the folder may be frozen.
//! - **What a push may change:** only the branch checked out in the folder,
//!   fast-forward only; no deletions, no tags (those are the revisions, made by
//!   ElageR), no other branches (`receive.hideRefs`); objects are checked
//!   (`receive.fsckObjects`); symlinks and submodules are refused, as is a
//!   push while the folder has a detached HEAD. The path checks look at the
//!   final diff (folder state → pushed state), not at every commit in between. Clients see only
//!   that branch and the `v*` tags (`uploadpack.hideRefs`). All this is passed
//!   as configuration of the single call, above the repository's own;
//!   repositories with their own filter drivers are refused.
//! - **Variants** ([`crate::domain::variants`]): `/git/projects/<id>@<Name>.git`
//!   serves the branch `variante/<Name>` of the same repository (and the `v*`
//!   tags); clients clone it with `-b variante/<Name>`. A push there needs the
//!   variant's own lock (`/api/folder-lock?project=<id>&variant=<Name>`) and an
//!   unfrozen variant – the main line's lock and frozen state do not matter. It
//!   passes the same checks but only moves the branch (compare-and-swap of the
//!   ref): the folder's working tree stays on the main line.
use crate::api::Shared;
use crate::dav::text;
use crate::domain::folderlocks;
use crate::githttp::{isolated, Service};
use crate::gitrepo::{run_env, Out, TIMEOUT_LONG};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use std::path::{Path, PathBuf};

/// Start of the addresses.
pub const URL_PREFIX: &str = "/git/projects/";
/// Header a client names its workstation with (the lock's `workstation`).
pub const WORKSTATION_HEADER: &str = "x-elager-workstation";

/// Address of project `id`'s repository (path only).
pub fn url_path(id: i64) -> String {
    format!("{URL_PREFIX}{id}.git")
}

/// Address of line `variant` (None: main line) of project `id`.
pub fn line_url_path(id: i64, variant: Option<&str>) -> String {
    match variant.filter(|v| !crate::domain::variants::is_main(Some(v))) {
        Some(v) => format!("{URL_PREFIX}{id}@{v}.git"),
        None => url_path(id),
    }
}

/// Project ID and the path below the repository: `/git/projects/<id>.git/<rest>`.
/// The ID is a plain positive decimal number (no sign, no leading zero).
#[cfg(test)]
pub(crate) fn parse(path: &str) -> Option<(i64, &str)> {
    match parse_line(path)? {
        (id, None, sub) => Some((id, sub)),
        _ => None,
    }
}

/// [`parse`] with a variant: `/git/projects/<id>@<Name>.git/<rest>`; the name
/// as [`crate::domain::variants::check_name`] allows it.
pub(crate) fn parse_line(path: &str) -> Option<(i64, Option<String>, &str)> {
    let rest = path.strip_prefix(URL_PREFIX)?;
    let (head, sub) = rest.split_once(".git")?;
    let (num, variant) = match head.split_once('@') {
        Some((n, v)) => (n, Some(crate::domain::variants::check_name(v).ok().filter(|c| c == v)?)),
        None => (head, None),
    };
    if num.is_empty() || num.len() > 18 || num.starts_with('0') || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let id = num.parse::<i64>().ok().filter(|i| *i > 0)?;
    Some((id, variant, sub))
}

/// Whether project repositories are served (server mode with a `ProjektRoot`).
pub fn active(fa: &crate::files::FileAccess) -> bool {
    fa.project_git && fa.project_root.is_some()
}

type Refusal = (StatusCode, String);

fn refuse(status: StatusCode, msg: impl Into<String>) -> Refusal {
    (status, msg.into())
}

/// The project row and its folder as a repository may be served from: the
/// original project (no older version row), a folder directly below
/// `ProjektRoot` (a lock key), reachable, no document root itself.
pub async fn folder(st: &Shared, id: i64) -> Result<(PathBuf, crate::db::Row), Refusal> {
    use crate::db::RowExt;
    let db_err = |e: anyhow::Error| {
        tracing::error!("Projekt #{id} (Git): {e:#}");
        refuse(StatusCode::INTERNAL_SERVER_ERROR, "Datenbankfehler")
    };
    let p = crate::db::crud::get(&st.db, "projekt", id).await.map_err(db_err)?.ok_or_else(|| refuse(StatusCode::NOT_FOUND, format!("Projekt #{id} nicht gefunden")))?;
    if let Some(orig) = p.int("id_id_version") {
        return Err(refuse(StatusCode::NOT_FOUND, format!("Projekt #{id} ist ein älterer Versionsstand – das Repository ist das von Projekt #{orig}")));
    }
    if crate::domain::projects::trashed(&st.db, &p).await.map_err(db_err)? {
        return Err(refuse(StatusCode::NOT_FOUND, format!("Projekt #{id} liegt im Papierkorb – erst wiederherstellen")));
    }
    let Some(raw) = p.text("handbuch").filter(|h| !h.trim().is_empty()) else {
        return Err(refuse(StatusCode::NOT_FOUND, format!("Projekt #{id} hat keinen Projektordner")));
    };
    let ph = crate::domain::projects::placeholders(&st.db).await.map_err(db_err)?;
    let fa = st.files.clone();
    let checked = tokio::task::spawn_blocking(move || {
        let root = fa.project_root.clone()?;
        let real = fa.resolve(&raw, &ph)?;
        let ok = real.is_dir() && real.starts_with(&root) && real != root && !fa.roots.contains(&real) && folderlocks::key(&fa, &real).as_deref() == Some(real.as_path());
        ok.then_some(real)
    })
    .await
    .ok()
    .flatten();
    match checked {
        Some(dir) => Ok((dir, p)),
        None => Err(refuse(
            StatusCode::NOT_FOUND,
            format!("Der Projektordner von Projekt #{id} liegt nicht direkt unter [Dateien] ProjektRoot (oder ist nicht erreichbar) – nur solche Ordner gibt es über Git"),
        )),
    }
}

/// Staging repository a push is received into (inside the folder's `.git`).
const STAGING: &str = "elager-incoming.git";
/// Ref the pushed commit is fetched into before the folder moves to it.
const INCOMING_REF: &str = "refs/elager/incoming";

async fn git(dir: &Path, args: &[&str]) -> anyhow::Result<Out> {
    run_env(dir, args, None, TIMEOUT_LONG, &isolated()).await
}

async fn must(dir: &Path, args: &[&str]) -> anyhow::Result<Out> {
    let o = git(dir, args).await?;
    if !o.ok {
        anyhow::bail!("git {}: {}", args.iter().find(|a| !a.starts_with('-')).unwrap_or(&""), o.reason());
    }
    Ok(o)
}

/// Whether `dir` is a repository ElageR may serve (cheap check, no global configuration).
async fn repo_ready(id: i64, dir: &Path) -> Result<bool, Refusal> {
    crate::gitrepo::own_repo(dir, &isolated()).await.map_err(|e| refuse(StatusCode::CONFLICT, format!("Projekt #{id}: {e}")))
}

/// Creates the repository of `dir` if there is none. The caller holds the
/// folder's [`folderlocks::guard`]; refused while someone other than `writer`
/// holds the project's lock.
async fn create_repo(st: &Shared, id: i64, dir: &Path, user: &str, writer: Option<&str>) -> Result<(), Refusal> {
    if repo_ready(id, dir).await? {
        return Ok(());
    }
    if let Some(p) = crate::gitrepo::state(dir).await.ok().and_then(|s| s.parent_repo) {
        return Err(refuse(StatusCode::CONFLICT, format!("Der Projektordner von Projekt #{id} liegt in einem anderen Repository ({p}) – Git gibt es nur für ein eigenes Repository je Projekt")));
    }
    folderlocks::check_project(&st.db, &st.files, id, writer).await.map_err(|e| refuse(StatusCode::LOCKED, e.to_string()))?;
    let actor = crate::domain::Actor { user: user.to_string(), computer: "ElageR".into(), person: None };
    let commit = crate::domain::revisions::init_repo(&st.db, &actor, id, dir).await.map_err(|e| refuse(StatusCode::CONFLICT, format!("Projekt #{id}: {e}")))?;
    tracing::info!("Projekt #{id}: Repository in {} angelegt (Commit {}, für {user})", dir.display(), &commit[..commit.len().min(12)]);
    Ok(())
}

/// After `user` took the lock of project `id`: creates its repository when
/// project repositories are served and it has none. Ok(false): not served
/// (no project repositories on this server, or the project's folder does not
/// lie directly below `ProjektRoot`: such a folder is locked, never a repository).
pub async fn ensure_for_lock(st: &Shared, id: i64, user: &str) -> Result<bool, String> {
    if !active(&st.files) {
        return Ok(false);
    }
    let dir = match folder(st, id).await {
        Ok((dir, _)) => dir,
        Err((StatusCode::NOT_FOUND, _)) => return Ok(false),
        Err((_, m)) => return Err(m),
    };
    let _g = folderlocks::guard(std::slice::from_ref(&dir)).await;
    create_repo(st, id, &dir, user, Some(user)).await.map_err(|(_, m)| m)?;
    Ok(true)
}

/// The current project rows (not older version rows) whose folder is `dir`.
async fn rows_of_folder(st: &Shared, dir: &Path) -> anyhow::Result<Vec<crate::db::Row>> {
    rows_of_folder_in(&st.db, &st.files, dir).await
}

/// [`rows_of_folder`] with database and file access given.
pub(crate) async fn rows_of_folder_in(db: &crate::db::Db, fa: &crate::files::FileAccess, dir: &Path) -> anyhow::Result<Vec<crate::db::Row>> {
    use crate::db::RowExt;
    let live = crate::domain::projects::not_trashed(&*db.schema().await, "projekt");
    let rows = db.query(&format!("SELECT * FROM projekt WHERE Handbuch IS NOT NULL AND Handbuch <> '' AND ID_ID_Version IS NULL{live} ORDER BY ID"), &[]).await?;
    let ph = crate::domain::projects::placeholders(db).await?;
    let (fa, dir) = (fa.clone(), dir.to_path_buf());
    let hits = tokio::task::spawn_blocking(move || {
        rows.into_iter().filter(|r| r.text("handbuch").and_then(|h| fa.resolve(&h, &ph)).is_some_and(|p| p == dir)).collect::<Vec<_>>()
    })
    .await?;
    Ok(hits)
}

/// Checks that `writer` may push into project `id` now: logged in as a user, no
/// project row using the folder frozen, the folder's lock held by them on this
/// workstation and no lock of someone else around it.
async fn may_push(st: &Shared, id: i64, dir: &Path, variant: Option<&str>, writer: Option<&str>, workstation: Option<&str>) -> Result<(), Refusal> {
    let Some(writer) = writer else {
        return Err(refuse(StatusCode::FORBIDDEN, "Hochladen in ein Projekt nur als angemeldeter ElageR-Benutzer (Benutzername und Kennwort) mit der Sperre des Projekts – der Token hat keinen Benutzer"));
    };
    let internal = |e: anyhow::Error| {
        tracing::error!("Projekt #{id}: Prüfung vor dem Hochladen: {e:#}");
        refuse(StatusCode::INTERNAL_SERVER_ERROR, "Sperre bzw. Projekt nicht lesbar")
    };
    match variant {
        None => {
            for row in rows_of_folder(st, dir).await.map_err(internal)? {
                if let Some(f) = crate::domain::revisions::frozen(&st.db, &row).await.map_err(internal)? {
                    use crate::db::RowExt;
                    let pid = row.int("id").unwrap_or(id);
                    return Err(refuse(StatusCode::CONFLICT, format!("Projekt #{pid} (Ordner dieses Projekts) ist als Version {} eingefroren – erst „Neue Revision beginnen“, dann hochladen", f.label)));
                }
            }
        }
        // a variant: only its own frozen state counts
        Some(v) => {
            let l = crate::domain::variants::find(&st.db, id, Some(v)).await.map_err(|e| refuse(StatusCode::NOT_FOUND, e.to_string()))?;
            if let Some(f) = crate::domain::revisions::frozen_line(&st.db, &l).await.map_err(internal)? {
                return Err(refuse(StatusCode::CONFLICT, format!("Variante {} ist als Version {} eingefroren – erst „Neue Revision beginnen“, dann hochladen", l.name, f.label)));
            }
        }
    }
    let around: Vec<PathBuf> = folderlocks::keys(&st.files, dir).into_iter().filter(|k| k != dir).collect();
    if let Some(l) = folderlocks::find(&st.db, &st.files, &around).await.map_err(internal)? {
        if !l.held_by(writer) {
            return Err(refuse(StatusCode::LOCKED, l.message()));
        }
    }
    let lock = folderlocks::find_line(&st.db, &st.files, dir, variant).await.map_err(internal)?;
    let (what, param) = match variant {
        Some(v) => (format!("Variante {v} von Projekt #{id}"), format!("&variant={v}")),
        None => (format!("Projekt #{id}"), String::new()),
    };
    match lock {
        None => Err(refuse(
            StatusCode::CONFLICT,
            format!("{what} ist nicht gesperrt – vor dem Hochladen sperren (POST /api/folder-lock?project={id}{param}&workstation=<Arbeitsplatz>)"),
        )),
        Some(l) if !l.held_by(writer) => Err(refuse(StatusCode::LOCKED, l.message())),
        Some(l) if !l.on_workstation(workstation) => Err(refuse(
            StatusCode::LOCKED,
            format!(
                "Die Sperre von {what} gilt für den Arbeitsplatz {} – hochladen nur von dort (Kopfzeile X-ElageR-Workstation, gesendet: {})",
                l.workstation.as_deref().unwrap_or(""),
                workstation.filter(|w| !w.trim().is_empty()).unwrap_or("keine")
            ),
        )),
        Some(_) => Ok(()),
    }
}

/// Branch checked out in the folder (the one a push may update); None with a
/// detached HEAD (or when git cannot tell).
async fn checked_out_branch(dir: &Path) -> Option<String> {
    match git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).await {
        Ok(o) if o.ok && !o.text().is_empty() => Some(o.text()),
        _ => None,
    }
}

/// Branch shown to readers: the checked-out one, else `main`.
async fn current_branch(dir: &Path) -> String {
    checked_out_branch(dir).await.unwrap_or_else(|| "main".into())
}

/// The staging repository is usable: a bare repository whose object store
/// borrows the folder's objects (`objects/info/alternates`).
async fn staging_intact(sp: &Path) -> bool {
    let alternates = tokio::fs::read_to_string(sp.join("objects").join("info").join("alternates")).await.unwrap_or_default();
    tokio::fs::metadata(sp.join("HEAD")).await.is_ok_and(|m| m.is_file())
        && tokio::fs::metadata(sp.join("refs")).await.is_ok_and(|m| m.is_dir())
        && alternates.lines().any(|l| l.trim() == "../../objects")
}

async fn branch_head(repo: &Path, branch: &str) -> Option<String> {
    let o = git(repo, &["rev-parse", "-q", "--verify", &format!("refs/heads/{branch}^{{commit}}")]).await.ok()?;
    (o.ok && !o.text().is_empty()).then(|| o.text())
}

/// Creates the staging repository if needed and sets it to the folder's branch
/// (nothing else in it). The caller holds the folder's guard.
async fn prepare_staging(dir: &Path, branch: &str) -> anyhow::Result<PathBuf> {
    let sp = dir.join(".git").join(STAGING);
    // damaged (alternates gone, half removed): built again; it holds nothing of its own
    if tokio::fs::symlink_metadata(&sp).await.is_ok() && !staging_intact(&sp).await {
        tracing::warn!("{}: Zwischen-Repository beschädigt (z. B. alternates fehlt) – wird neu angelegt", sp.display());
        match tokio::fs::symlink_metadata(&sp).await {
            Ok(m) if m.is_dir() => tokio::fs::remove_dir_all(&sp).await?,
            _ => tokio::fs::remove_file(&sp).await?,
        }
    }
    if tokio::fs::symlink_metadata(&sp).await.is_err() {
        must(&dir.join(".git"), &["init", "-q", "--bare", STAGING]).await?;
        let info = sp.join("objects").join("info");
        tokio::fs::create_dir_all(&info).await?;
        // relative to the staging object store: the folder's objects
        tokio::fs::write(info.join("alternates"), "../../objects\n").await?;
    }
    let head = format!("refs/heads/{branch}");
    must(&sp, &["symbolic-ref", "HEAD", &head]).await?;
    let refs = must(&sp, &["for-each-ref", "--format=%(refname)"]).await?.text();
    for r in refs.lines().filter(|r| !r.is_empty() && *r != head) {
        must(&sp, &["update-ref", "-d", r]).await?;
    }
    match branch_head(dir, branch).await {
        Some(h) => {
            must(&sp, &["update-ref", &head, &h]).await?;
        }
        None => {
            let _ = git(&sp, &["update-ref", "-d", &head]).await;
        }
    }
    Ok(sp)
}

/// Removes what a push left in the staging repository's object store (taken
/// into the folder or refused); its alternates and refs stay.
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

/// Configuration of a receive call (staging repository).
fn receive_config(branch: &str, body_max: u64) -> Vec<(String, String)> {
    let mut c: Vec<(String, String)> = [
        ("receive.denyNonFastForwards", "true"),
        ("receive.denyDeletes", "true"),
        ("receive.fsckObjects", "true"),
        ("http.receivepack", "true"),
        ("core.logAllRefUpdates", "false"),
        // only the checked-out branch: no tags (revisions), no other branches
        ("receive.hideRefs", "refs/"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    c.push(("receive.hideRefs".into(), format!("!refs/heads/{branch}")));
    c.push(("receive.maxInputSize".into(), body_max.to_string()));
    c
}

/// Configuration of a fetch/clone call (the folder's repository): only the
/// branch and the revision tags `v*` are shown.
async fn upload_config(dir: &Path, branch: &str) -> Vec<(String, String)> {
    let mut c = vec![("http.uploadpack".to_string(), "true".to_string()), ("uploadpack.hideRefs".to_string(), "refs/".to_string())];
    c.push(("uploadpack.hideRefs".into(), format!("!refs/heads/{branch}")));
    // hideRefs matches whole components: every revision tag by name
    let tags = git(dir, &["for-each-ref", "--format=%(refname)", "refs/tags/v*"]).await.map(|o| o.text()).unwrap_or_default();
    for t in tags.lines().filter(|t| !t.is_empty()) {
        c.push(("uploadpack.hideRefs".into(), format!("!{t}")));
    }
    c
}

/// Everything ElageR checks and does after git took a push into the staging
/// repository; returns the report for the client (refused: `ng` with the reason).
#[allow(clippy::too_many_arguments)]
async fn decide(st: Shared, id: i64, dir: PathBuf, branch: String, variant: Option<String>, user: String, writer: Option<String>, ws: Option<String>, report: Vec<u8>) -> Vec<u8> {
    let sp = dir.join(".git").join(STAGING);
    let out = decide_inner(&st, id, &dir, &sp, &branch, variant.as_deref(), &user, writer.as_deref(), ws.as_deref()).await;
    clear_staging_objects(&sp).await;
    let _ = git(&dir, &["update-ref", "-d", INCOMING_REF]).await;
    match out {
        Ok(None) => report,
        Ok(Some(head)) => {
            tracing::info!("Projekt #{id}: Push von {user}{} angenommen, Projektordner auf {}", ws.map(|w| format!(" an {w}")).unwrap_or_default(), &head[..head.len().min(12)]);
            report
        }
        Err(reason) => {
            tracing::warn!("Projekt #{id}: Push von {user} abgelehnt: {reason}");
            crate::githttp::reject_report(&report, &reason).unwrap_or_else(|| {
                tracing::error!("Projekt #{id}: Rückmeldung von git nicht lesbar – Ablehnung nur im Log");
                report
            })
        }
    }
}

/// Ok(None): nothing to do; Ok(Some(head)): the folder is at `head`; Err: refused.
#[allow(clippy::too_many_arguments)]
async fn decide_inner(st: &Shared, id: i64, dir: &Path, sp: &Path, branch: &str, variant: Option<&str>, user: &str, writer: Option<&str>, ws: Option<&str>) -> Result<Option<String>, String> {
    let Some(new) = branch_head(sp, branch).await else { return Ok(None) };
    let old = branch_head(dir, branch).await;
    if old.as_deref() == Some(new.as_str()) {
        return Ok(None);
    }
    // lock and frozen state again, right before the branch moves
    may_push(st, id, dir, variant, writer, ws).await.map_err(|(_, m)| m)?;
    let failed = |e: anyhow::Error| format!("Prüfung fehlgeschlagen: {e}");
    // the checks below look at the change from the folder's state to the pushed
    // one as a whole (the final diff): a path added and removed again in between
    // never reaches the folder and is not looked at
    let entries = match &old {
        Some(o) => {
            if !git(sp, &["merge-base", "--is-ancestor", o, &new]).await.map_err(failed)?.ok {
                return Err("kein Fast-Forward – erst holen (git pull --rebase)".into());
            }
            raw_diff_entries(&must(sp, &["diff", "--raw", "-z", "--no-renames", "--no-abbrev", "--ignore-submodules=none", o, &new]).await.map_err(failed)?.stdout)
        }
        None => ls_tree_entries(&must(sp, &["ls-tree", "-r", "-z", &new]).await.map_err(failed)?.stdout),
    };
    // (`--ignore-submodules=none`: the git calls of ElageR hide submodules by default)
    // symlinks and submodules: the folder would get a plain file or an empty
    // directory instead, and the next revision release would stumble on it
    let links: Vec<&str> = entries.iter().filter(|(m, _)| m == "120000" || m == "160000").map(|(_, p)| p.as_str()).take(3).collect();
    if !links.is_empty() {
        return Err(format!("symbolische Links und Submodule gehören nicht in den Projektordner: {}", links.join(", ")));
    }
    let bad: Vec<String> = entries.iter().map(|(_, p)| p).filter(|p| crate::gitrepo::withheld_import(p)).cloned().collect();
    if !bad.is_empty() {
        let shown: Vec<&str> = bad.iter().take(3).map(String::as_str).collect();
        return Err(format!(
            "gesperrte Pfade (versteckt, Einstellungen/Datenbank, Sperr- oder Sicherungsdateien) gehören nicht in den Projektordner: {}{}",
            shown.join(", "),
            if bad.len() > 3 { " …" } else { "" }
        ));
    }
    crate::library::clear_stale_lock(dir).await;
    let sp_s = sp.to_string_lossy().into_owned();
    let o = git(dir, &["fetch", "-q", "--no-tags", &sp_s, &format!("+refs/heads/{branch}:{INCOMING_REF}")]).await.map_err(failed)?;
    if !o.ok {
        return Err(format!("Übernahme in den Projektordner fehlgeschlagen ({})", o.reason()));
    }
    if variant.is_some() {
        // a variant lives in the repository only: its branch moves, the folder's
        // files (the main line) stay; only from the state checked above
        let old_s = old.clone().unwrap_or_default();
        let o = git(dir, &["update-ref", "-m", &format!("ElageR: Push von {user}"), &format!("refs/heads/{branch}"), &new, &old_s]).await.map_err(failed)?;
        if !o.ok {
            return Err(format!("Zweig {branch} nicht übernommen ({}) – erst holen", o.reason()));
        }
        return Ok(Some(new));
    }
    let mut env: Vec<(&str, std::ffi::OsString)> = isolated().iter().map(|(k, v)| (*k, v.to_os_string())).collect();
    env.push(("GIT_COMMITTER_NAME", user.into()));
    env.push(("GIT_COMMITTER_EMAIL", format!("{user}@elager").into()));
    let env: Vec<(&str, &std::ffi::OsStr)> = env.iter().map(|(k, v)| (*k, v.as_os_str())).collect();
    let o = run_env(dir, &["-c", "core.symlinks=false", "merge", "-q", "--ff-only", "--no-overwrite-ignore", INCOMING_REF], None, TIMEOUT_LONG, &env).await.map_err(failed)?;
    if !o.ok {
        return Err(format!("Projektordner auf dem Server: {} – nichts geändert", o.reason()));
    }
    let head = branch_head(dir, branch).await.unwrap_or_default();
    if head != new {
        return Err("Projektordner nach der Übernahme nicht auf dem gesendeten Stand".into());
    }
    Ok(Some(head))
}

/// (new mode, path) of `git diff --raw -z --no-renames` (a deleted path has mode `000000`).
fn raw_diff_entries(out: &[u8]) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let mut it = out.split(|b| *b == 0).filter(|t| !t.is_empty());
    while let Some(head) = it.next() {
        let head = String::from_utf8_lossy(head);
        let Some(meta) = head.strip_prefix(':') else { continue };
        let mode = meta.split(' ').nth(1).unwrap_or("").to_string();
        if let Some(p) = it.next() {
            v.push((mode, String::from_utf8_lossy(p).into_owned()));
        }
    }
    v
}

/// (mode, path) of `git ls-tree -r -z`.
fn ls_tree_entries(out: &[u8]) -> Vec<(String, String)> {
    out.split(|b| *b == 0)
        .filter(|t| !t.is_empty())
        .filter_map(|t| {
            let t = String::from_utf8_lossy(t);
            let (meta, path) = t.split_once('\t')?;
            Some((meta.split(' ').next().unwrap_or("").to_string(), path.to_string()))
        })
        .collect()
}

/// Every request below `/git/projects/`.
pub async fn handle(State(st): State<Shared>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    let Some((id, variant, rest)) = parse_line(&path) else {
        return text(StatusCode::NOT_FOUND, "Nicht gefunden (Projekt-Repositories: /git/projects/<Projekt-ID>.git, Varianten /git/projects/<Projekt-ID>@<Variante>.git)");
    };
    if !active(&st.files) {
        return text(StatusCode::NOT_FOUND, "Keine Projekt-Repositories auf diesem Server (nur im Serverbetrieb mit [Dateien] ProjektRoot)");
    }
    let method = req.method().clone();
    let Some((sub, query, service)) = crate::githttp::endpoint(&method, rest, req.uri().query()) else {
        return text(StatusCode::NOT_FOUND, "Nicht gefunden (nur Git über Smart-HTTP)");
    };
    let push = service == Service::ReceivePack;
    let body_max = crate::library::BODY_MAX;
    let caller = match crate::githttp::prelude(&st, &req, push, "in ein Projekt", body_max).await {
        Ok(c) => c,
        Err(r) => return r,
    };
    let (dir, _) = match folder(&st, id).await {
        Ok(f) => f,
        Err((s, m)) => return text(s, &m),
    };
    // a variant by its name as stored (the address may differ in case)
    let line = match variant.as_deref() {
        None => None,
        Some(v) => match crate::domain::variants::find(&st.db, id, Some(v)).await {
            Ok(l) => Some(l),
            Err(e) => return text(StatusCode::NOT_FOUND, &e.to_string()),
        },
    };
    let variant = line.as_ref().map(|l| l.name.clone());
    let label = match &variant {
        Some(v) => format!("Projekt #{id} (Variante {v})"),
        None => format!("Projekt #{id}"),
    };
    if !push {
        // a read never creates anything
        match repo_ready(id, &dir).await {
            Ok(true) => {}
            Ok(false) => {
                return text(
                    StatusCode::NOT_FOUND,
                    &format!("Projekt #{id} hat noch kein Git-Repository – es entsteht, sobald jemand mit dem Recht „Projekte“ das Projekt sperrt (elager-cli) oder in ElageR „Repository anlegen“ wählt"),
                )
            }
            Err((s, m)) => return text(s, &m),
        }
        let branch = match &line {
            Some(l) => {
                if branch_head(&dir, &l.branch).await.is_none() {
                    return text(StatusCode::NOT_FOUND, &format!("{label}: den Zweig {} gibt es im Repository nicht", l.branch));
                }
                l.branch.clone()
            }
            None => current_branch(&dir).await,
        };
        let target = crate::githttp::Target {
            label: label.clone(),
            root: dir.clone(),
            repo: "/.git".into(),
            timeout: crate::library::BACKEND_TIMEOUT,
            body_max,
            config: upload_config(&dir, &branch).await,
        };
        return match crate::githttp::backend(&target, req, sub, query, &caller, false, None).await {
            Ok(r) => r,
            Err(e) => crate::githttp::failed(&label, e),
        };
    }
    let workstation = req.headers().get(WORKSTATION_HEADER).and_then(|v| v.to_str().ok()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let writer = caller.user.writer().map(str::to_string);
    // no lock change, tag or other push on this folder until ElageR decided
    let guard = folderlocks::guard(std::slice::from_ref(&dir)).await;
    if let Err((s, m)) = may_push(&st, id, &dir, variant.as_deref(), writer.as_deref(), workstation.as_deref()).await {
        return text(s, &m);
    }
    let branch = match &line {
        // a variant's branch exists in the repository since it was created
        Some(l) => {
            if branch_head(&dir, &l.branch).await.is_none() {
                return text(StatusCode::NOT_FOUND, &format!("{label}: den Zweig {} gibt es im Repository nicht", l.branch));
            }
            l.branch.clone()
        }
        None => {
            if let Err((s, m)) = create_repo(&st, id, &dir, &caller.user.name, writer.as_deref()).await {
                return text(s, &m);
            }
            // a detached HEAD (someone checked out a revision by hand): no branch a push could move
            let Some(branch) = checked_out_branch(&dir).await else {
                return text(
                    StatusCode::CONFLICT,
                    &format!("Der Projektordner von Projekt #{id} auf dem Server hat keinen Zweig ausgecheckt (detached HEAD) – dort erst wieder einen Zweig auschecken (git switch main), dann hochladen"),
                );
            };
            branch
        }
    };
    if let Err(e) = prepare_staging(&dir, &branch).await {
        return crate::githttp::failed(&label, e);
    }
    let target = crate::githttp::Target {
        label: label.clone(),
        root: dir.clone(),
        repo: format!("/.git/{STAGING}").into(),
        timeout: crate::library::BACKEND_TIMEOUT,
        body_max,
        config: receive_config(&branch, body_max),
    };
    if sub != "/git-receive-pack" {
        // the advertisement: the staging repository is set, the push itself sets it again
        drop(guard);
        return match crate::githttp::backend(&target, req, sub, query, &caller, true, None).await {
            Ok(r) => r,
            Err(e) => crate::githttp::failed(&label, e),
        };
    }
    let (st2, dir2, user) = (st.clone(), dir.clone(), caller.user.name.clone());
    let after: crate::githttp::AfterPush = Box::new(move |report| {
        Box::pin(async move {
            let fallback = report.clone();
            // runs to the end even when the client goes away; the guard goes with it
            tokio::spawn(async move {
                let _g = guard;
                decide(st2, id, dir2, branch, variant, user, writer, workstation, report).await
            })
            .await
            .unwrap_or_else(|e| {
                tracing::error!("Projekt #{id}: Übernahme des Pushs abgebrochen: {e}");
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
#[path = "projectgit_tests.rs"]
mod tests;
