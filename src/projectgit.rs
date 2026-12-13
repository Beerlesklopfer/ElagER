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
//! - **Repository:** the project folder itself (`projekt.Handbuch`) is the
//!   repository, as the revision tags `v<Version>-<Rev>` already are
//!   ([`crate::domain::revisions`]): the client fetches them, WebDAV, the 3D and
//!   Gerber views see what was pushed. Only folders directly below
//!   `[Dateien] ProjektRoot` are served (the ones a lock covers, [`folder`]).
//!   A push updates the folder's files in the same step
//!   (`receive.denyCurrentBranch=updateInstead`): git refuses the push when the
//!   folder has uncommitted changes or untracked files in the way, so nothing in
//!   the folder is overwritten.
//! - **No repository yet:** the first git access of a user with the right
//!   `projekte` creates it (the same as "Repository anlegen", `gitrepo::init`):
//!   KiCad `.gitignore` unless present, all files except hidden entries, lock and
//!   backup files and settings/database files ([`crate::gitrepo::withheld_import`]),
//!   which stay in the folder. Not while someone else holds the project's lock.
//! - **Rights:** reading (clone, fetch) needs a login; pushing the right
//!   `projekte` and the project's lock ([`crate::domain::folderlocks`]) held by
//!   the same user and, when the lock names a workstation, sent from that
//!   workstation (header `X-ElageR-Workstation`). A frozen project takes no push.
//! - **What a push may change:** only the branch checked out in the folder,
//!   fast-forward only; no deletions, no tags (those are the revisions, made by
//!   ElageR), no other branches (`receive.hideRefs`). Symlinks arrive as plain
//!   files (`core.symlinks=false`), objects are checked (`receive.fsckObjects`).
//!   All this is passed as configuration of the single call, above whatever the
//!   repository's own configuration says; repositories with their own filter
//!   drivers are refused ([`crate::gitrepo::state`]).

use crate::api::Shared;
use crate::dav::text;
use crate::domain::folderlocks;
use crate::githttp::{isolated, Service};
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

/// Project ID and the path below the repository: `/git/projects/<id>.git/<rest>`.
/// The ID is a plain positive decimal number (no sign, no leading zero).
fn parse(path: &str) -> Option<(i64, &str)> {
    let rest = path.strip_prefix(URL_PREFIX)?;
    let (num, sub) = rest.split_once(".git")?;
    if num.is_empty() || num.len() > 18 || num.starts_with('0') || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let id = num.parse::<i64>().ok().filter(|i| *i > 0)?;
    Some((id, sub))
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

/// Makes sure `dir` is a repository ElageR may serve; creates it when there is
/// none and the caller may (`creator`: user for the first commit and the lock check).
async fn ensure_repo(st: &Shared, id: i64, dir: &Path, creator: Option<(&str, Option<&str>)>) -> Result<(), Refusal> {
    let conflict = |e: anyhow::Error| refuse(StatusCode::CONFLICT, format!("Projekt #{id}: {e}"));
    let state = crate::gitrepo::state(dir).await.map_err(conflict)?;
    if state.repo {
        return Ok(());
    }
    if let Some(p) = state.parent_repo {
        return Err(refuse(StatusCode::CONFLICT, format!("Der Projektordner von Projekt #{id} liegt in einem anderen Repository ({p}) – Git gibt es nur für ein eigenes Repository je Projekt")));
    }
    let Some((user, writer)) = creator else {
        return Err(refuse(
            StatusCode::NOT_FOUND,
            format!("Projekt #{id} hat noch kein Git-Repository – es entsteht beim ersten Zugriff eines Benutzers mit dem Recht „Projekte“ (oder über „Repository anlegen“)"),
        ));
    };
    // one at a time per folder; the second request finds the repository made
    let _g = folderlocks::guard(&[dir.to_path_buf()]).await;
    if crate::gitrepo::state(dir).await.map_err(conflict)?.repo {
        return Ok(());
    }
    folderlocks::check_project(&st.db, &st.files, id, writer).await.map_err(|e| refuse(StatusCode::LOCKED, e.to_string()))?;
    let actor = crate::domain::Actor { user: user.to_string(), computer: "ElageR".into() };
    let commit = crate::domain::revisions::init_repo(&st.db, &actor, id, dir).await.map_err(conflict)?;
    tracing::info!("Projekt #{id}: Repository in {} angelegt (Commit {}, beim ersten Git-Zugriff von {user})", dir.display(), &commit[..commit.len().min(12)]);
    Ok(())
}

/// Checks that `user` may push into project `id` now: logged in as a user, the
/// project not frozen, its lock held by them on this workstation.
async fn may_push(st: &Shared, id: i64, dir: &Path, project: &crate::db::Row, writer: Option<&str>, workstation: Option<&str>) -> Result<(), Refusal> {
    let Some(writer) = writer else {
        return Err(refuse(StatusCode::FORBIDDEN, "Hochladen in ein Projekt nur als angemeldeter ElageR-Benutzer (Benutzername und Kennwort) mit der Sperre des Projekts – der Token hat keinen Benutzer"));
    };
    if let Some(f) = crate::domain::revisions::frozen(&st.db, project).await.map_err(|e| refuse(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))? {
        return Err(refuse(StatusCode::CONFLICT, format!("Projekt #{id} ist als Version {} eingefroren – erst „Neue Revision beginnen“, dann hochladen", f.label)));
    }
    let lock = folderlocks::find(&st.db, &st.files, &[dir.to_path_buf()]).await.map_err(|e| {
        tracing::error!("Projekt #{id}: Sperre nicht lesbar: {e:#}");
        refuse(StatusCode::INTERNAL_SERVER_ERROR, "Sperre des Projekts nicht lesbar")
    })?;
    match lock {
        None => Err(refuse(
            StatusCode::CONFLICT,
            format!("Projekt #{id} ist nicht gesperrt – vor dem Hochladen sperren (POST /api/folder-lock?project={id}&workstation=<Arbeitsplatz>)"),
        )),
        Some(l) if !l.held_by(writer) => Err(refuse(StatusCode::LOCKED, l.message())),
        Some(l) if !l.on_workstation(workstation) => Err(refuse(
            StatusCode::LOCKED,
            format!(
                "Die Sperre von Projekt #{id} gilt für den Arbeitsplatz {} – hochladen nur von dort (Kopfzeile X-ElageR-Workstation, gesendet: {})",
                l.workstation.as_deref().unwrap_or(""),
                workstation.filter(|w| !w.trim().is_empty()).unwrap_or("keine")
            ),
        )),
        Some(_) => Ok(()),
    }
}

/// Branch checked out in the folder (the one a push may update).
async fn current_branch(dir: &Path) -> String {
    match crate::gitrepo::run_env(dir, &["symbolic-ref", "--short", "-q", "HEAD"], None, crate::gitrepo::TIMEOUT, &isolated()).await {
        Ok(o) if o.ok && !o.text().is_empty() => o.text(),
        _ => "main".into(),
    }
}

/// Configuration of one call into a project repository (command scope: above
/// the repository's own).
fn config(branch: &str, body_max: u64) -> Vec<(String, String)> {
    let mut c: Vec<(String, String)> = [
        // a push updates the folder's files, refused when they have changes
        ("receive.denyCurrentBranch", "updateInstead"),
        ("receive.denyNonFastForwards", "true"),
        ("receive.denyDeletes", "true"),
        ("receive.fsckObjects", "true"),
        ("http.receivepack", "true"),
        ("http.uploadpack", "true"),
        ("core.logAllRefUpdates", "true"),
        // a pushed symlink must not point the server's folder elsewhere
        ("core.symlinks", "false"),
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

/// Every request below `/git/projects/`.
pub async fn handle(State(st): State<Shared>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    let Some((id, rest)) = parse(&path) else {
        return text(StatusCode::NOT_FOUND, "Nicht gefunden (Projekt-Repositories: /git/projects/<Projekt-ID>.git)");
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
    let (dir, project) = match folder(&st, id).await {
        Ok(f) => f,
        Err((s, m)) => return text(s, &m),
    };
    let workstation = req.headers().get(WORKSTATION_HEADER).and_then(|v| v.to_str().ok()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let writer = caller.user.writer().map(str::to_string);
    if push {
        if let Err((s, m)) = may_push(&st, id, &dir, &project, writer.as_deref(), workstation.as_deref()).await {
            return text(s, &m);
        }
    }
    let creator = caller.user.write.then(|| (caller.user.name.as_str(), writer.as_deref()));
    if let Err((s, m)) = ensure_repo(&st, id, &dir, creator).await {
        return text(s, &m);
    }
    let branch = current_branch(&dir).await;
    let target = crate::githttp::Target {
        label: format!("Projekt #{id}"),
        root: dir.clone(),
        repo: "/.git".into(),
        timeout: crate::library::BACKEND_TIMEOUT,
        body_max,
        config: config(&branch, body_max),
    };
    let (user, ip, ws) = (caller.user.name.clone(), caller.ip.clone(), workstation.clone());
    let after: crate::githttp::AfterPush = Box::pin(async move {
        let head = crate::gitrepo::run_env(&dir, &["rev-parse", "-q", "--verify", "HEAD"], None, crate::gitrepo::TIMEOUT, &isolated()).await.map(|o| o.text()).unwrap_or_default();
        tracing::info!(
            "Projekt #{id}: Push von {user}{} ({ip}) angenommen, Projektordner auf {}",
            ws.map(|w| format!(" an {w}")).unwrap_or_default(),
            &head[..head.len().min(12)]
        );
    });
    match crate::githttp::backend(&target, req, sub, query, &caller, push, Some(after)).await {
        Ok(r) => r,
        Err(e) => crate::githttp::failed(&format!("Projekt #{id}"), e),
    }
}

#[cfg(test)]
#[path = "projectgit_tests.rs"]
mod tests;
