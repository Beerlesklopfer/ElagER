// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Deleting a project into the trash ("Papierkorb") and restoring it.
//!
//! - **Own table, not EleLa's flag:** a project is in the trash while a row of
//!   `elager_projekt_papierkorb` (extension v21) names its ID and GUID, with when
//!   and by whom it was deleted. EleLa's `projekt.Geloescht` is the tombstone of
//!   EleLa's sync (EleLa may delete such rows physically) and stays untouched;
//!   the project row and its BOM are not changed at all. Older version rows
//!   follow their project ([`super::projects::ensure_live`]). A final delete is
//!   not offered.
//! - **Hidden everywhere:** lists, tree, search, codes `EL-P…`, overview counts,
//!   the projects of a part; detail, availability, BOM, revisions, firmware,
//!   wiki, folder ZIP, labels, pictures, orders, locks and git answer 404 "liegt
//!   im Papierkorb". Releasing a lock of a project in the trash still works.
//! - **Files are moved, never destroyed,** into `.elager-trash/<key>` inside the
//!   same root (same file system: a rename, no copy), `<key>` = `<ID>-<GUID>`:
//!   the project folder (with its own `.git`, the hardware repository) from
//!   directly below `ProjektRoot`, the firmware repository `<ID>.git`, the
//!   release files `hw|fw/<GUID>`. Dot paths are never served (files, WebDAV,
//!   git). Restoring moves them back under the same names, so repository
//!   addresses (by ID) and release files (by GUID) work again.
//! - **A folder stays where it is** when anything else may use it: another
//!   project (also one in the trash, also an older version row of another
//!   project) or a part, variant or address whose `Handbuch` points to it or
//!   into it. A `Handbuch` that cannot be resolved here (a UNC path or a drive
//!   letter without `--path-map`) counts when its last component is the folder
//!   name or it passes through it. A folder not directly below `ProjektRoot`
//!   stays too. The answer says why (`notes`).
//! - **Order:** the trash row is committed first, then the files move; when a
//!   move fails, the moved ones go back and the row is removed again. A crash in
//!   between leaves "in the trash, files still in place", which restore handles
//!   (it moves what it finds, missing trash folders are fine).
//! - **Guards:** delete and restore hold [`project_guard_key`] and the guards
//!   of every path they may move (one call, sorted: the project key first); the
//!   writers of release files and firmware take the project key together with
//!   their own path and check again under it that the project is not in the trash.
//! - **Refused (409)** while the project's folder is locked (KiCad, elager-cli),
//!   while it has sub-projects not in the trash, and while it has revisions
//!   (`projektversion`) or firmware releases – the last one only without `force`.

use super::folderlocks;
use super::projects::{not_trashed, trash_available, trashed, trashed_tx, TRASH_TABLE};
use super::{conflict, invalid, not_found, Actor};
use crate::db::crud;
use crate::db::{Db, Row, RowExt, Value};
use crate::files::FileAccess;
use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Name of the trash folder inside each root (a dot path: never served).
pub const TRASH_DIR: &str = ".elager-trash";

/// Refusal of a delete that needs `force`: the project has revisions or
/// firmware releases (409 with code `needs_force` and the counts).
#[derive(Debug, thiserror::Error)]
#[error("{msg}")]
pub struct NeedsForce {
    pub revisions: i64,
    pub firmware: i64,
    msg: String,
}

/// A file or folder moved into the trash or back.
#[derive(Debug, Clone, Serialize)]
pub struct Moved {
    /// "Projektordner", "Firmware-Repository", "Freigabe-Dateien (hw)" …
    pub what: String,
    pub from: String,
    pub to: String,
}

/// What [`delete`] or [`restore`] did.
#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    pub id: i64,
    pub bezeichnung: String,
    pub moved: Vec<Moved>,
    /// Files left where they are, and why (German).
    pub notes: Vec<String>,
}

/// A folder in `.elager-trash` without a trash row (left by a crash, a project
/// row deleted in EleLa, a restore by hand): listed so nothing is invisible.
#[derive(Debug, Clone, Serialize)]
pub struct Orphan {
    pub key: String,
    pub paths: Vec<String>,
}

/// The trash: its projects and the orphaned trash folders.
#[derive(Debug, Clone, Serialize)]
pub struct Trash {
    /// id, bezeichnung, geloescht_am, geloescht_von, notiz, schluessel, kunde,
    /// parent, parent_im_papierkorb, fehlt (the project row is gone from the database)
    pub projekte: Vec<Row>,
    pub verwaist: Vec<Orphan>,
}

#[derive(Debug, Clone)]
struct Item {
    what: String,
    from: PathBuf,
    to: PathBuf,
}

/// Guard key of a project as a whole (see [`folderlocks::guard`]): taken by
/// delete/restore and by the writers of the project's firmware and release
/// files, always in the same call as their paths. It sorts before every real
/// path, so it is always taken first.
pub fn project_guard_key(id: i64) -> PathBuf {
    PathBuf::from(format!("//elager-project/{id}"))
}

fn name_of(p: &Row, id: i64) -> String {
    p.text("bezeichnung").filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("Projekt #{id}"))
}

fn guid_of(p: &Row) -> String {
    super::firmware::project_guid(p)
}

/// Folder name of a project in the trash: `<ID>-<GUID>` (lower case, no braces).
fn trash_key(p: &Row, id: i64) -> String {
    format!("{id}-{}", crate::releasefiles::key(&guid_of(p), id))
}

fn refuse_readonly(db: &Db) -> Result<()> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – nichts geändert"));
    }
    Ok(())
}

async fn require_table(db: &Db) -> Result<()> {
    if !trash_available(&*db.schema().await) {
        return Err(conflict(format!(
            "Die Tabelle {TRASH_TABLE} fehlt (ElageR-Erweiterung v21 nicht installiert) – ElageR einmal mit beschreibbarer Datenbank starten"
        )));
    }
    Ok(())
}

/// The original project row `id`, refused for an older version row.
async fn original(db: &Db, id: i64) -> Result<Row> {
    let p = crud::get(db, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if let Some(orig) = p.int("id_id_version").filter(|o| *o > 0) {
        return Err(invalid(format!("Projekt #{id} ist ein älterer Versionsstand von Projekt #{orig} – gelöscht und wiederhergestellt wird nur das Projekt selbst")));
    }
    Ok(p)
}

async fn children_sql(db: &Db) -> String {
    format!("SELECT COUNT(*) AS n FROM projekt c WHERE c.ID_ID = ? AND c.ID_ID_Version IS NULL{}", not_trashed(&*db.schema().await, "c"))
}

/// Refuses while the project's folder is locked (KiCad over WebDAV, elager-cli).
async fn check_lock(db: &Db, fa: &FileAccess, id: i64, name: &str) -> Result<()> {
    // the main line's lock and those of its variants (elager-cli checkouts)
    if let Some(l) = folderlocks::of_project_all(db, fa, id).await?.into_iter().next() {
        let what = l.variant.as_deref().map(|v| format!(" (Variante {v})")).unwrap_or_default();
        return Err(conflict(format!(
            "Projekt „{name}“{what} ist ausgecheckt bzw. gesperrt von {} seit {} – erst die Sperre aufheben (elager-cli/KiCad schließen oder „Sperre aufheben“), dann löschen",
            l.holder_shown(),
            l.since_shown()
        )));
    }
    Ok(())
}

const REVISIONS_SQL: &str = "SELECT COUNT(*) AS n FROM projektversion WHERE Projekt_ID = ? AND COALESCE(Geloescht, 0) = 0";

fn needs_force(name: &str, revs: i64, fw: i64) -> anyhow::Error {
    let msg = format!("Projekt „{name}“ hat {revs} Revision(en) und {fw} Firmware-Freigabe(n) – zum Löschen trotzdem ausdrücklich bestätigen (force)");
    NeedsForce { revisions: revs, firmware: fw, msg }.into()
}

fn firmware_sql() -> String {
    format!("SELECT COUNT(*) AS n FROM {} WHERE Projekt_ID = ?", super::firmware::TABLE)
}

/// Revisions and firmware releases of project `id`, counted inside `tx`.
async fn releases_tx(tx: &mut crate::db::Tx, id: i64) -> Result<(i64, i64)> {
    let revs = tx.scalar(REVISIONS_SQL, &[Value::Int(id)]).await?.as_i64().unwrap_or(0);
    let fw = match super::firmware::available(&tx.schema) {
        true => tx.scalar(&firmware_sql(), &[Value::Int(id)]).await?.as_i64().unwrap_or(0),
        false => 0,
    };
    Ok((revs, fw))
}

async fn releases(db: &Db, id: i64) -> Result<(i64, i64)> {
    let revs = db.scalar(REVISIONS_SQL, &[Value::Int(id)]).await?.as_i64().unwrap_or(0);
    let fw = match super::firmware::available(&*db.schema().await) {
        true => db.scalar(&firmware_sql(), &[Value::Int(id)]).await?.as_i64().unwrap_or(0),
        false => 0,
    };
    Ok((revs, fw))
}

/// A row that may use a folder: what it is ("Projekt „X“ (#3)"), its `Handbuch`,
/// whether it is a project in use (not in the trash).
#[derive(Debug, Clone)]
struct Use {
    label: String,
    raw: String,
    live_project: bool,
}

/// Everything with a `Handbuch` naming `name` somewhere, other than project
/// `id` and its version rows: projects (also in the trash), parts, variants,
/// addresses. Whether it really points into the folder decides [`uses_folder`].
async fn possible_users(db: &Db, id: i64, name: &str) -> Result<Vec<Use>> {
    let lname = name.to_lowercase();
    let mut out = Vec::new();
    let (trash, has) = {
        let schema = db.schema().await;
        let trash = match trash_available(&schema) {
            // the project the row stands for: an older version row stands for its original
            true => format!(
                "CASE WHEN 1 = 1{} THEN 0 ELSE 1 END",
                super::projects::not_trashed_expr(&schema, "COALESCE(o.ID, p.ID)", "CASE WHEN o.ID IS NULL THEN p.IDGUID ELSE o.IDGUID END")
            ),
            false => "0".into(),
        };
        let has: Vec<bool> = ["bauteil", "bauteilvariante", "adr"].iter().map(|t| schema.has_col(t, "Handbuch")).collect();
        (trash, has)
    };
    let rows = db
        .query(
            &format!(
                "SELECT p.ID, p.Bezeichnung, p.Handbuch, {trash} AS papierkorb FROM projekt p LEFT JOIN projekt o ON o.ID = p.ID_ID_Version \
                 WHERE p.Handbuch IS NOT NULL AND p.Handbuch <> '' AND p.ID <> ? AND COALESCE(p.ID_ID_Version, 0) <> ?"
            ),
            &[Value::Int(id), Value::Int(id)],
        )
        .await?;
    for r in rows {
        let Some(raw) = r.text("handbuch").filter(|h| h.to_lowercase().contains(&lname)) else { continue };
        let in_trash = r.int("papierkorb").unwrap_or(0) != 0;
        let t = if in_trash { ", im Papierkorb" } else { "" };
        out.push(Use { label: format!("Projekt „{}“ (#{}{t})", r.text("bezeichnung").unwrap_or_default(), r.int("id").unwrap_or(0)), raw, live_project: !in_trash });
    }
    for ((table, what), has) in [("bauteil", "Bauteil"), ("bauteilvariante", "Variante"), ("adr", "Adresse")].into_iter().zip(has) {
        if !has {
            continue;
        }
        let rows = db.query(&format!("SELECT ID, Bezeichnung, Handbuch FROM {table} WHERE Handbuch IS NOT NULL AND Handbuch <> ''"), &[]).await?;
        for r in rows {
            let Some(raw) = r.text("handbuch").filter(|h| h.to_lowercase().contains(&lname)) else { continue };
            out.push(Use { label: format!("{what} „{}“ (#{})", r.text("bezeichnung").unwrap_or_default(), r.int("id").unwrap_or(0)), raw, live_project: false });
        }
    }
    Ok(out)
}

/// A `Handbuch` as lower-case `/` path without a trailing separator.
fn plain(raw: &str) -> String {
    raw.trim().trim_matches('"').replace('\\', "/").to_lowercase().trim_end_matches('/').to_string()
}

/// Whether a `Handbuch` that cannot be resolved here may still name the folder
/// `name`: its last component is the name, or it passes through it (any case,
/// `\` or `/`).
fn may_name(raw: &str, name: &str) -> bool {
    let n = name.to_lowercase();
    let p = plain(raw);
    p.rsplit('/').next() == Some(n.as_str()) || p.contains(&format!("/{n}/"))
}

/// Whether `raw` points to the folder `real` (named `name`) or into it.
/// Conservative: a path that cannot be resolved counts by [`may_name`].
fn uses_folder(fa: &FileAccess, ph: &crate::files::Placeholders, raw: &str, real: &Path, name: &str) -> bool {
    match fa.resolve(raw, ph) {
        Some(p) => p == real || p.starts_with(real),
        None => may_name(raw, name),
    }
}

/// The paths a delete or restore of `p` may touch (existing or not): guarded
/// before the plan is made.
fn candidate_paths(fa: &FileAccess, p: &Row, id: i64, folder: Option<&Path>) -> Vec<PathBuf> {
    let key = trash_key(p, id);
    let mut v = vec![project_guard_key(id)];
    if let Some(root) = fa.project_root.as_ref() {
        if let Some(f) = folder {
            v.push(f.to_path_buf());
            if let Some(n) = f.file_name() {
                v.push(root.join(TRASH_DIR).join(&key).join(n));
            }
        }
        // restore: whatever lies in the trash folder goes back below the root
        if let Ok(rd) = std::fs::read_dir(root.join(TRASH_DIR).join(&key)) {
            for e in rd.flatten() {
                v.push(e.path());
                v.push(root.join(e.file_name()));
            }
        }
    }
    if let (Some(root), Some(repo)) = (fa.firmware_root.as_ref(), crate::firmwaregit::repo_dir(fa, id)) {
        if let Some(n) = repo.file_name() {
            v.push(root.join(TRASH_DIR).join(&key).join(n));
        }
        v.push(repo);
    }
    if let Some(root) = fa.release_root.as_ref() {
        let pkey = crate::releasefiles::key(&guid_of(p), id);
        for kind in ["hw", "fw"] {
            v.push(root.join(kind).join(&pkey));
            v.push(root.join(TRASH_DIR).join(&key).join(kind));
        }
    }
    v
}

/// The project folder of `p` as it resolves here (a directory), if any.
async fn resolved_folder(db: &Db, fa: &FileAccess, p: &Row) -> Result<Option<PathBuf>> {
    let Some(raw) = p.text("handbuch").filter(|h| !h.trim().is_empty()) else { return Ok(None) };
    let ph = super::projects::placeholders(db).await?;
    let fa2 = fa.clone();
    Ok(tokio::task::spawn_blocking(move || fa2.resolve(&raw, &ph).filter(|r| r.is_dir())).await?)
}

/// What delete moves: (items, notes). Runs under the guards.
async fn delete_plan(db: &Db, fa: &FileAccess, p: &Row, id: i64) -> Result<(Vec<Item>, Vec<String>)> {
    let key = trash_key(p, id);
    let mut items = Vec::new();
    let mut notes = Vec::new();
    if let Some(raw) = p.text("handbuch").filter(|h| !h.trim().is_empty()) {
        match (resolved_folder(db, fa, p).await?, fa.project_root.as_ref()) {
            (None, _) => notes.push(format!("Projektordner {raw} nicht gefunden oder nicht freigegeben – nichts verschoben")),
            (Some(real), Some(root)) if real.parent() == Some(root.as_path()) && !fa.roots.contains(&real) => {
                let name = real.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let users = possible_users(db, id, &name).await?;
                let ph = super::projects::placeholders(db).await?;
                let (fa2, real2, name2) = (fa.clone(), real.clone(), name.clone());
                let using: Vec<String> = tokio::task::spawn_blocking(move || {
                    users.into_iter().filter(|u| uses_folder(&fa2, &ph, &u.raw, &real2, &name2)).map(|u| u.label).collect()
                })
                .await?;
                if using.is_empty() {
                    items.push(Item { what: "Projektordner".into(), to: root.join(TRASH_DIR).join(&key).join(&name), from: real });
                } else {
                    let more = if using.len() > 3 { format!(" und {} weitere", using.len() - 3) } else { String::new() };
                    notes.push(format!(
                        "Projektordner {} bleibt liegen: ihn benutzt womöglich auch {}{more}",
                        real.display(),
                        using.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
                    ));
                }
            }
            (Some(real), root) => {
                if let Some(root) = root.filter(|r| std::fs::canonicalize(r).ok().as_deref() != Some(r.as_path())) {
                    tracing::warn!("ProjektRoot {} ist kein kanonischer Pfad – Projektordner darunter werden womöglich nicht erkannt", root.display());
                }
                notes.push(format!("Projektordner {} bleibt liegen: er liegt nicht direkt unter [Dateien] ProjektRoot", real.display()));
            }
        }
    }
    if let (Some(root), Some(repo)) = (fa.firmware_root.as_ref(), crate::firmwaregit::repo_dir(fa, id)) {
        if repo.exists() {
            let name = repo.file_name().map(|n| n.to_os_string()).unwrap_or_default();
            items.push(Item { what: "Firmware-Repository".into(), to: root.join(TRASH_DIR).join(&key).join(name), from: repo });
        }
    }
    if let Some(root) = fa.release_root.as_ref() {
        let pkey = crate::releasefiles::key(&guid_of(p), id);
        for kind in ["hw", "fw"] {
            let dir = root.join(kind).join(&pkey);
            if dir.exists() {
                items.push(Item { what: format!("Freigabe-Dateien ({kind})"), to: root.join(TRASH_DIR).join(&key).join(kind), from: dir });
            }
        }
    }
    Ok((items, notes))
}

/// What restore moves back (missing trash folders are fine). Runs under the guards.
fn restore_plan(fa: &FileAccess, p: &Row, id: i64) -> Vec<Item> {
    let key = trash_key(p, id);
    let mut items = Vec::new();
    if let Some(root) = fa.project_root.as_ref() {
        if let Ok(rd) = std::fs::read_dir(root.join(TRASH_DIR).join(&key)) {
            for e in rd.flatten() {
                items.push(Item { what: "Projektordner".into(), from: e.path(), to: root.join(e.file_name()) });
            }
        }
    }
    if let (Some(root), Some(repo)) = (fa.firmware_root.as_ref(), crate::firmwaregit::repo_dir(fa, id)) {
        let name = repo.file_name().map(|n| n.to_os_string()).unwrap_or_default();
        let from = root.join(TRASH_DIR).join(&key).join(name);
        if from.exists() {
            items.push(Item { what: "Firmware-Repository".into(), from, to: repo });
        }
    }
    if let Some(root) = fa.release_root.as_ref() {
        let pkey = crate::releasefiles::key(&guid_of(p), id);
        for kind in ["hw", "fw"] {
            let from = root.join(TRASH_DIR).join(&key).join(kind);
            if from.exists() {
                items.push(Item { what: format!("Freigabe-Dateien ({kind})"), from, to: root.join(kind).join(&pkey) });
            }
        }
    }
    items
}

/// Same path, ignoring `.` components and a trailing separator.
fn same_place(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect::<PathBuf>();
    norm(a) == norm(b)
}

/// Refuses a restore whose folder another project in use now names as its folder.
async fn check_restore_targets(db: &Db, fa: &FileAccess, id: i64, items: &[Item]) -> Result<()> {
    let ph = super::projects::placeholders(db).await?;
    for i in items.iter().filter(|i| i.what == "Projektordner") {
        let name = i.to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let users = possible_users(db, id, &name).await?;
        let (fa2, ph2, to, n2) = (fa.clone(), ph.clone(), i.to.clone(), name.to_lowercase());
        let hit = tokio::task::spawn_blocking(move || {
            users.into_iter().filter(|u| u.live_project).find(|u| match fa2.translate(&u.raw, &ph2) {
                Some(t) => same_place(&t, &to),
                // not translatable here (UNC, drive letter): the same last component counts
                None => plain(&u.raw).rsplit('/').next() == Some(n2.as_str()),
            })
        })
        .await?;
        if let Some(u) = hit {
            return Err(conflict(format!("{} {} ist inzwischen der Ordner von {} – nichts verschoben", i.what, i.to.display(), u.label)));
        }
    }
    Ok(())
}

fn make_parent(p: &Path) -> std::io::Result<()> {
    let Some(parent) = p.parent() else { return Ok(()) };
    if parent.is_dir() {
        return Ok(());
    }
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o750);
    b.create(parent)
}

/// Moves items back (newest first); returns what could not go back, as text.
fn undo_blocking(done: &[Item]) -> Vec<String> {
    let mut left = Vec::new();
    for i in done.iter().rev() {
        if let Err(e) = std::fs::rename(&i.to, &i.from) {
            tracing::error!("{} {} ließ sich nicht zurück nach {} verschieben: {e}", i.what, i.to.display(), i.from.display());
            left.push(format!("{} liegt noch in {} (gehört nach {})", i.what, i.to.display(), i.from.display()));
        }
    }
    left
}

async fn undo(done: Vec<Item>) -> Vec<String> {
    tokio::task::spawn_blocking(move || undo_blocking(&done)).await.unwrap_or_else(|e| vec![format!("Zurückschieben abgebrochen: {e}")])
}

/// Moves `items` (renames on the same file system). Targets that exist refuse
/// everything before anything moves; on the first failure the ones moved so
/// far go back, and the error says whether that worked.
async fn apply(items: Vec<Item>) -> Result<Vec<Item>> {
    tokio::task::spawn_blocking(move || {
        if let Some(i) = items.iter().find(|i| std::fs::symlink_metadata(&i.to).is_ok()) {
            return Err(conflict(format!("{}: {} gibt es schon – nichts verschoben (erst umbenennen oder wegräumen)", i.what, i.to.display())));
        }
        let mut done: Vec<Item> = Vec::new();
        for i in &items {
            if let Err(e) = make_parent(&i.to).and_then(|_| std::fs::rename(&i.from, &i.to)) {
                let left = undo_blocking(&done);
                let state = match left.is_empty() {
                    true => "nichts verschoben".to_string(),
                    false => format!("Zurückschieben gescheitert: {}", left.join("; ")),
                };
                return Err(conflict(format!("{} {} lässt sich nicht nach {} verschieben: {e} – {state}", i.what, i.from.display(), i.to.display())));
            }
            done.push(i.clone());
        }
        Ok(done)
    })
    .await?
}

/// Removes the emptied trash folders `<root>/.elager-trash/<key>` (and the
/// trash folder itself when empty); best effort.
fn tidy(fa: &FileAccess, key: &str) {
    for root in [&fa.project_root, &fa.firmware_root, &fa.release_root].into_iter().flatten() {
        let t = root.join(TRASH_DIR);
        let _ = std::fs::remove_dir(t.join(key));
        let _ = std::fs::remove_dir(&t);
    }
}

fn moved(items: &[Item]) -> Vec<Moved> {
    items.iter().map(|i| Moved { what: i.what.clone(), from: i.from.display().to_string(), to: i.to.display().to_string() }).collect()
}

async fn remove_row(db: &Db, actor: &Actor, p: &Row, id: i64) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    tx.execute(
        &format!("DELETE FROM {TRASH_TABLE} WHERE Projekt_ID = ? AND COALESCE(Projekt_GUID, '') = ?"),
        &[Value::Int(id), Value::Text(guid_of(p))],
    )
    .await?;
    tx.commit().await
}

/// Moves project `id` into the trash (see the module). `force` confirms
/// deleting a project with revisions or firmware releases; it never overrides
/// a lock or sub-projects.
pub async fn delete(db: &Db, fa: &FileAccess, actor: &Actor, id: i64, force: bool) -> Result<Outcome> {
    refuse_readonly(db)?;
    require_table(db).await?;
    let p = original(db, id).await?;
    let name = name_of(&p, id);
    if trashed(db, &p).await? {
        return Err(conflict(format!("Projekt „{name}“ (#{id}) liegt bereits im Papierkorb")));
    }
    let kids_sql = children_sql(db).await;
    let kids = db.scalar(&kids_sql, &[Value::Int(id)]).await?.as_i64().unwrap_or(0);
    if kids > 0 {
        return Err(conflict(format!("Projekt „{name}“ hat {kids} Unterprojekt(e) – erst diese löschen oder verschieben")));
    }
    check_lock(db, fa, id, &name).await?;
    let (revs, fw) = releases(db, id).await?;
    if (revs > 0 || fw > 0) && !force {
        return Err(needs_force(&name, revs, fw));
    }
    let folder = resolved_folder(db, fa, &p).await?;
    let keys = {
        let (fa2, p2) = (fa.clone(), p.clone());
        tokio::task::spawn_blocking(move || candidate_paths(&fa2, &p2, id, folder.as_deref())).await?
    };
    let _g = folderlocks::guard(&keys).await;
    // under the guards: a lock taken meanwhile wins, the plan sees the files as they are
    check_lock(db, fa, id, &name).await?;
    let (items, notes) = delete_plan(db, fa, &p, id).await?;
    let key = trash_key(&p, id);
    // the trash row first: a crash later leaves "in the trash, files still in place"
    let mut tx = db.begin(&actor.user).await?;
    let row = crud::lock_row(&mut tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if trashed_tx(&mut tx, &row).await? {
        return Err(conflict(format!("Projekt „{name}“ (#{id}) liegt bereits im Papierkorb")));
    }
    if tx.scalar(&kids_sql, &[Value::Int(id)]).await?.as_i64().unwrap_or(0) > 0 {
        return Err(conflict(format!("Projekt „{name}“ hat inzwischen Unterprojekte – nicht gelöscht")));
    }
    // counted again: a release made before the guard was taken
    let (revs, fw) = releases_tx(&mut tx, id).await?;
    if (revs > 0 || fw > 0) && !force {
        return Err(needs_force(&name, revs, fw));
    }
    let note = notes.join("\n").chars().take(2000).collect::<String>();
    crud::insert(
        &mut tx,
        TRASH_TABLE,
        &crate::data! {
            "projekt_id" => id,
            "projekt_guid" => guid_of(&p),
            "bezeichnung" => name.chars().take(100).collect::<String>(),
            "schluessel" => key.clone(),
            "geloescht_am" => Value::DateTime(crate::db::value::now()),
            "geloescht_von" => actor.user.chars().take(100).collect::<String>(),
            "notiz" => if note.is_empty() { Value::Null } else { Value::Text(note) },
        },
    )
    .await?;
    tx.commit().await?;
    let done = match apply(items).await {
        Ok(d) => d,
        Err(e) => {
            // the files are back where they were (or the message names what is where): out of the trash again
            if let Err(e2) = remove_row(db, actor, &p, id).await {
                tracing::error!("Projekt #{id}: Papierkorb-Eintrag nach Fehler nicht entfernt: {e2:#}");
                return Err(conflict(format!("{e} – das Projekt bleibt im Papierkorb (Eintrag ließ sich nicht entfernen: {e2})")));
            }
            return Err(e);
        }
    };
    tracing::info!("Projekt #{id} „{name}“ in den Papierkorb gelegt von {} ({} Dateiablage(n) verschoben)", actor.user, done.len());
    Ok(Outcome { id, bezeichnung: name, moved: moved(&done), notes })
}

/// Takes project `id` out of the trash and moves back what lies in its trash folders.
pub async fn restore(db: &Db, fa: &FileAccess, actor: &Actor, id: i64) -> Result<Outcome> {
    refuse_readonly(db)?;
    require_table(db).await?;
    let p = original(db, id).await?;
    let name = name_of(&p, id);
    if !trashed(db, &p).await? {
        return Err(conflict(format!("Projekt „{name}“ (#{id}) liegt nicht im Papierkorb")));
    }
    if let Some(parent) = p.int("id_id").filter(|x| *x > 0) {
        if let Some(pp) = crud::get(db, "projekt", parent).await? {
            if trashed(db, &pp).await? {
                return Err(conflict(format!(
                    "Das übergeordnete Projekt „{}“ (#{parent}) liegt auch im Papierkorb – erst dieses wiederherstellen",
                    name_of(&pp, parent)
                )));
            }
        }
    }
    let keys = {
        let (fa2, p2) = (fa.clone(), p.clone());
        tokio::task::spawn_blocking(move || candidate_paths(&fa2, &p2, id, None)).await?
    };
    let _g = folderlocks::guard(&keys).await;
    let items = {
        let (fa2, p2) = (fa.clone(), p.clone());
        tokio::task::spawn_blocking(move || restore_plan(&fa2, &p2, id)).await?
    };
    check_restore_targets(db, fa, id, &items).await?;
    let done = apply(items).await?;
    if let Err(e) = remove_row(db, actor, &p, id).await {
        let left = undo(done).await;
        let state = match left.is_empty() {
            true => "Dateien wieder im Papierkorb".to_string(),
            false => format!("Zurückschieben gescheitert: {}", left.join("; ")),
        };
        return Err(e.context(format!("Projekt #{id} nicht wiederhergestellt – {state}")));
    }
    let (fa2, key) = (fa.clone(), trash_key(&p, id));
    let _ = tokio::task::spawn_blocking(move || tidy(&fa2, &key)).await;
    tracing::info!("Projekt #{id} „{name}“ aus dem Papierkorb wiederhergestellt von {}", actor.user);
    Ok(Outcome { id, bezeichnung: name, moved: moved(&done), notes: Vec::new() })
}

/// The trash folders `<root>/.elager-trash/<key>` without a row in `keys`.
fn orphans(fa: &FileAccess, keys: &BTreeSet<String>) -> Vec<Orphan> {
    let mut found: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for root in [&fa.project_root, &fa.firmware_root, &fa.release_root].into_iter().flatten() {
        let Ok(rd) = std::fs::read_dir(root.join(TRASH_DIR)) else { continue };
        for e in rd.flatten() {
            let k = e.file_name().to_string_lossy().into_owned();
            if !keys.contains(&k) {
                found.entry(k).or_default().push(e.path().display().to_string());
            }
        }
    }
    found.into_iter().map(|(key, paths)| Orphan { key, paths }).collect()
}

/// The projects in the trash, last deleted first, and the orphaned trash folders.
pub async fn list(db: &Db, fa: &FileAccess) -> Result<Trash> {
    let sql = {
        let schema = db.schema().await;
        trash_available(&schema).then(|| {
            let par = not_trashed(&schema, "par");
            format!(
                "SELECT t.Projekt_ID AS id, COALESCE(p.Bezeichnung, t.Bezeichnung) AS bezeichnung, t.Geloescht_Am, t.Geloescht_Von, \
                 t.Notiz, t.Schluessel, p.ID_ID, p.Beschreibung, p.Handbuch, a.Bezeichnung AS kunde, par.Bezeichnung AS parent, \
                 CASE WHEN par.ID IS NULL THEN 0 WHEN 1 = 1{par} THEN 0 ELSE 1 END AS parent_im_papierkorb, \
                 CASE WHEN p.ID IS NULL THEN 1 ELSE 0 END AS fehlt \
                 FROM {TRASH_TABLE} t \
                 LEFT JOIN projekt p ON p.ID = t.Projekt_ID AND TRIM(COALESCE(p.IDGUID, '')) = COALESCE(t.Projekt_GUID, '') \
                 LEFT JOIN adr a ON a.ID = p.Adr_ID LEFT JOIN projekt par ON par.ID = p.ID_ID \
                 ORDER BY t.Geloescht_Am DESC, t.ID DESC"
            )
        })
    };
    let projekte = match sql {
        Some(sql) => db.query(&sql, &[]).await?,
        None => Vec::new(),
    };
    let keys: BTreeSet<String> = projekte.iter().filter_map(|r| r.text("schluessel")).collect();
    let fa2 = fa.clone();
    let verwaist = tokio::task::spawn_blocking(move || orphans(&fa2, &keys)).await?;
    Ok(Trash { projekte, verwaist })
}

#[cfg(test)]
#[path = "projecttrash_tests.rs"]
mod tests;
