// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Deleting a project into the trash ("Papierkorb") and restoring it.
//!
//! - **Soft delete:** EleLa's own column `projekt.Geloescht` = 1 on the original
//!   row (`ID_ID_Version` NULL); restoring sets it back to NULL (EleLa leaves it
//!   NULL as a rule). `AendDatum`/`IDGUIDT` are stamped as on every change, the
//!   audit trigger writes the change (`U`). Version copies keep their rows: they
//!   follow their project ([`super::projects::ensure_live`]). Nothing is deleted
//!   for good here; a final delete is not offered.
//! - **Hidden everywhere:** lists, tree, search, codes `EL-P…`, overview counts,
//!   the projects of a part; detail, availability, BOM, revisions, firmware,
//!   wiki, folder ZIP, locks and git answer 404 "liegt im Papierkorb".
//! - **Files are moved, never destroyed,** into a folder `.elager-trash/<key>`
//!   inside the same root (same file system: a rename, no copy), with `<key>` =
//!   `<ID>-<GUID>`: the project folder (with its own `.git`, the hardware
//!   repository) from directly below `ProjektRoot`, the firmware repository
//!   `<ID>.git` of the firmware folder, the release files `hw|fw/<GUID>` of the
//!   release folder. Dot paths are never served (files, WebDAV, git). Restoring
//!   moves them back to the same names, so repository addresses (by ID) and
//!   release files (by GUID) work again. A folder another project in use also
//!   points to (or that holds such a folder) stays where it is, as does a folder
//!   not directly below `ProjektRoot`.
//! - **Refused (409)** while the project's folder is locked (KiCad, elager-cli),
//!   while it has sub-projects not in the trash, and while it has revisions
//!   (`projektversion`) or firmware releases – the last one only without `force`.

use super::folderlocks;
use super::projects::deleted;
use super::{conflict, invalid, not_found, Actor};
use crate::db::crud;
use crate::db::{Db, Row, RowExt, Value};
use crate::files::FileAccess;
use anyhow::Result;
use serde::Serialize;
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

#[derive(Debug, Clone)]
struct Item {
    what: String,
    from: PathBuf,
    to: PathBuf,
}

fn name_of(p: &Row, id: i64) -> String {
    p.text("bezeichnung").filter(|n| !n.trim().is_empty()).unwrap_or_else(|| format!("Projekt #{id}"))
}

/// Folder name of a project in the trash: `<ID>-<GUID>` (lower case, no braces).
fn trash_key(p: &Row, id: i64) -> String {
    format!("{id}-{}", crate::releasefiles::key(&super::firmware::project_guid(p), id))
}

async fn count(db: &Db, sql: &str, id: i64) -> Result<i64> {
    Ok(db.scalar(sql, &[Value::Int(id)]).await?.as_i64().unwrap_or(0))
}

const CHILDREN_SQL: &str = "SELECT COUNT(*) AS n FROM projekt WHERE ID_ID = ? AND ID_ID_Version IS NULL AND COALESCE(Geloescht, 0) = 0";

fn refuse_readonly(db: &Db) -> Result<()> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – nichts geändert"));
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

/// Refuses while the project's folder is locked (KiCad over WebDAV, elager-cli).
async fn check_lock(db: &Db, fa: &FileAccess, id: i64, name: &str) -> Result<()> {
    if let Some(l) = folderlocks::of_project(db, fa, id).await? {
        return Err(conflict(format!(
            "Projekt „{name}“ ist ausgecheckt bzw. gesperrt von {} seit {} – erst die Sperre aufheben (elager-cli/KiCad schließen oder „Sperre aufheben“), dann löschen",
            l.holder_shown(),
            l.since_shown()
        )));
    }
    Ok(())
}

/// Revisions and firmware releases of project `id` (count each).
async fn releases(db: &Db, id: i64) -> Result<(i64, i64)> {
    let revs = count(db, "SELECT COUNT(*) AS n FROM projektversion WHERE Projekt_ID = ? AND COALESCE(Geloescht, 0) = 0", id).await?;
    let fw = match super::firmware::available(&*db.schema().await) {
        true => count(db, &format!("SELECT COUNT(*) AS n FROM {} WHERE Projekt_ID = ?", super::firmware::TABLE), id).await?,
        false => 0,
    };
    Ok((revs, fw))
}

/// Projects in use (not in the trash, an older version row: its project not in
/// the trash) other than `id` and its version rows, with a folder.
async fn other_folders(db: &Db, id: i64) -> Result<Vec<Row>> {
    db.query(
        "SELECT p.ID, p.Bezeichnung, p.Handbuch FROM projekt p LEFT JOIN projekt o ON o.ID = p.ID_ID_Version \
         WHERE p.Handbuch IS NOT NULL AND p.Handbuch <> '' AND p.ID <> ? AND COALESCE(p.ID_ID_Version, 0) <> ? \
         AND COALESCE(p.Geloescht, 0) = 0 AND COALESCE(o.Geloescht, 0) = 0",
        &[Value::Int(id), Value::Int(id)],
    )
    .await
}

/// What delete moves: (items, notes, folder to guard).
async fn delete_plan(db: &Db, fa: &FileAccess, p: &Row, id: i64) -> Result<(Vec<Item>, Vec<String>, Option<PathBuf>)> {
    let key = trash_key(p, id);
    let mut items = Vec::new();
    let mut notes = Vec::new();
    let mut guard = None;
    if let Some(raw) = p.text("handbuch").filter(|h| !h.trim().is_empty()) {
        let ph = super::projects::placeholders(db).await?;
        let others = other_folders(db, id).await?;
        let fa2 = fa.clone();
        let raw2 = raw.clone();
        let found = tokio::task::spawn_blocking(move || {
            let real = fa2.resolve(&raw2, &ph).filter(|r| r.is_dir());
            let shared = real.as_ref().and_then(|real| {
                others.iter().find_map(|o| {
                    let op = fa2.resolve(&o.text("handbuch")?, &ph)?;
                    (op == *real || op.starts_with(real)).then(|| format!("„{}“ (#{})", o.text("bezeichnung").unwrap_or_default(), o.int("id").unwrap_or(0)))
                })
            });
            (real, shared)
        })
        .await?;
        match (found, fa.project_root.as_ref()) {
            ((None, _), _) => notes.push(format!("Projektordner {raw} nicht gefunden oder nicht freigegeben – nichts verschoben")),
            ((Some(real), Some(other)), _) => notes.push(format!("Projektordner {} bleibt liegen: ihn benutzt auch Projekt {other}", real.display())),
            ((Some(real), None), Some(root)) if real.parent() == Some(root.as_path()) && !fa.roots.contains(&real) => {
                let name = real.file_name().map(|n| n.to_os_string()).unwrap_or_default();
                items.push(Item { what: "Projektordner".into(), to: root.join(TRASH_DIR).join(&key).join(name), from: real.clone() });
                guard = Some(real);
            }
            ((Some(real), None), _) => notes.push(format!("Projektordner {} bleibt liegen: er liegt nicht direkt unter [Dateien] ProjektRoot", real.display())),
        }
    }
    if let (Some(root), Some(repo)) = (fa.firmware_root.as_ref(), crate::firmwaregit::repo_dir(fa, id)) {
        if repo.exists() {
            let name = repo.file_name().map(|n| n.to_os_string()).unwrap_or_default();
            items.push(Item { what: "Firmware-Repository".into(), to: root.join(TRASH_DIR).join(&key).join(name), from: repo });
        }
    }
    if let Some(root) = fa.release_root.as_ref() {
        let pkey = crate::releasefiles::key(&super::firmware::project_guid(p), id);
        for kind in ["hw", "fw"] {
            let dir = root.join(kind).join(&pkey);
            if dir.exists() {
                items.push(Item { what: format!("Freigabe-Dateien ({kind})"), to: root.join(TRASH_DIR).join(&key).join(kind), from: dir });
            }
        }
    }
    Ok((items, notes, guard))
}

/// What restore moves back: (items, folder to guard).
fn restore_plan(fa: &FileAccess, p: &Row, id: i64) -> Result<(Vec<Item>, Option<PathBuf>)> {
    let key = trash_key(p, id);
    let mut items = Vec::new();
    let mut guard = None;
    if let Some(root) = fa.project_root.as_ref() {
        let dir = root.join(TRASH_DIR).join(&key);
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let to = root.join(e.file_name());
                guard = Some(to.clone());
                items.push(Item { what: "Projektordner".into(), from: e.path(), to });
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
        let pkey = crate::releasefiles::key(&super::firmware::project_guid(p), id);
        for kind in ["hw", "fw"] {
            let from = root.join(TRASH_DIR).join(&key).join(kind);
            if from.exists() {
                items.push(Item { what: format!("Freigabe-Dateien ({kind})"), from, to: root.join(kind).join(&pkey) });
            }
        }
    }
    Ok((items, guard))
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

/// Moves `items` (renames on the same file system); on the first failure the
/// ones moved so far go back and the error names the failing one. Targets that
/// exist refuse everything before anything moves.
async fn apply(items: Vec<Item>) -> Result<Vec<Item>> {
    tokio::task::spawn_blocking(move || {
        if let Some(i) = items.iter().find(|i| i.to.exists() || std::fs::symlink_metadata(&i.to).is_ok()) {
            return Err(conflict(format!("{}: {} gibt es schon – nichts verschoben (erst umbenennen oder wegräumen)", i.what, i.to.display())));
        }
        let mut done: Vec<Item> = Vec::new();
        for i in &items {
            let r = make_parent(&i.to).and_then(|_| std::fs::rename(&i.from, &i.to));
            if let Err(e) = r {
                undo_blocking(&done);
                return Err(conflict(format!("{} {} lässt sich nicht nach {} verschieben: {e} – nichts geändert", i.what, i.from.display(), i.to.display())));
            }
            done.push(i.clone());
        }
        Ok(done)
    })
    .await?
}

fn undo_blocking(done: &[Item]) {
    for i in done.iter().rev() {
        if let Err(e) = std::fs::rename(&i.to, &i.from) {
            tracing::error!("{} {} ließ sich nicht zurück nach {} verschieben: {e}", i.what, i.to.display(), i.from.display());
        }
    }
}

async fn undo(done: Vec<Item>) {
    let _ = tokio::task::spawn_blocking(move || undo_blocking(&done)).await;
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

/// Moves project `id` into the trash (see the module). `force` confirms
/// deleting a project with revisions or firmware releases; it never overrides
/// a lock or sub-projects.
pub async fn delete(db: &Db, fa: &FileAccess, actor: &Actor, id: i64, force: bool) -> Result<Outcome> {
    refuse_readonly(db)?;
    let p = original(db, id).await?;
    let name = name_of(&p, id);
    if deleted(&p) {
        return Err(conflict(format!("Projekt „{name}“ (#{id}) liegt bereits im Papierkorb")));
    }
    let kids = count(db, CHILDREN_SQL, id).await?;
    if kids > 0 {
        return Err(conflict(format!(
            "Projekt „{name}“ hat {kids} Unterprojekt(e) – erst diese löschen oder verschieben"
        )));
    }
    check_lock(db, fa, id, &name).await?;
    let (revs, fw) = releases(db, id).await?;
    if (revs > 0 || fw > 0) && !force {
        let msg = format!("Projekt „{name}“ hat {revs} Revision(en) und {fw} Firmware-Freigabe(n) – zum Löschen trotzdem ausdrücklich bestätigen (force)");
        return Err(NeedsForce { revisions: revs, firmware: fw, msg }.into());
    }
    let (items, notes, folder) = delete_plan(db, fa, &p, id).await?;
    let _g = folderlocks::guard(folder.as_slice()).await;
    // a lock taken meanwhile wins (the guard keeps pushes and uploads out now)
    check_lock(db, fa, id, &name).await?;
    let done = apply(items).await?;
    let saved = async {
        let mut tx = db.begin(&actor.user).await?;
        let row = crud::lock_row(&mut tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
        if deleted(&row) {
            return Err(conflict(format!("Projekt „{name}“ (#{id}) liegt bereits im Papierkorb")));
        }
        if tx.scalar(CHILDREN_SQL, &[Value::Int(id)]).await?.as_i64().unwrap_or(0) > 0 {
            return Err(conflict(format!("Projekt „{name}“ hat inzwischen Unterprojekte – nicht gelöscht")));
        }
        crud::update(&mut tx, "projekt", id, &crate::data! {"geloescht" => 1}).await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if let Err(e) = saved {
        undo(done).await;
        return Err(e);
    }
    tracing::info!("Projekt #{id} „{name}“ in den Papierkorb gelegt von {} ({} Dateiablage(n) verschoben)", actor.user, done.len());
    Ok(Outcome { id, bezeichnung: name, moved: moved(&done), notes })
}

/// Takes project `id` out of the trash and moves its files back.
pub async fn restore(db: &Db, fa: &FileAccess, actor: &Actor, id: i64) -> Result<Outcome> {
    refuse_readonly(db)?;
    let p = original(db, id).await?;
    let name = name_of(&p, id);
    if !deleted(&p) {
        return Err(conflict(format!("Projekt „{name}“ (#{id}) liegt nicht im Papierkorb")));
    }
    if let Some(parent) = p.int("id_id").filter(|x| *x > 0) {
        if let Some(pp) = crud::get(db, "projekt", parent).await?.filter(deleted) {
            return Err(conflict(format!(
                "Das übergeordnete Projekt „{}“ (#{parent}) liegt auch im Papierkorb – erst dieses wiederherstellen",
                name_of(&pp, parent)
            )));
        }
    }
    let (items, folder) = {
        let (fa2, p2) = (fa.clone(), p.clone());
        tokio::task::spawn_blocking(move || restore_plan(&fa2, &p2, id)).await??
    };
    let _g = folderlocks::guard(folder.as_slice()).await;
    let done = apply(items).await?;
    let saved = async {
        let mut tx = db.begin(&actor.user).await?;
        let row = crud::lock_row(&mut tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
        if !deleted(&row) {
            return Err(conflict(format!("Projekt „{name}“ (#{id}) liegt nicht mehr im Papierkorb")));
        }
        let null = tx.schema.coerce("projekt", "geloescht", Value::Null);
        crud::update(&mut tx, "projekt", id, &crate::data! {"geloescht" => null}).await?;
        tx.commit().await?;
        Ok(())
    }
    .await;
    if let Err(e) = saved {
        undo(done).await;
        return Err(e);
    }
    let (fa2, key) = (fa.clone(), trash_key(&p, id));
    let _ = tokio::task::spawn_blocking(move || tidy(&fa2, &key)).await;
    tracing::info!("Projekt #{id} „{name}“ aus dem Papierkorb wiederhergestellt von {}", actor.user);
    Ok(Outcome { id, bezeichnung: name, moved: moved(&done), notes: Vec::new() })
}

/// The projects in the trash, last deleted first (`aenddatum` = when; a later
/// change by EleLa moves it). `parent_geloescht`: the parent is in the trash too
/// (restore that first).
pub async fn list(db: &Db) -> Result<Vec<Row>> {
    db.query(
        "SELECT p.ID, p.ID_ID, p.Bezeichnung, p.Beschreibung, p.Auftrag, p.Handbuch, p.Typ, p.AendDatum, \
         a.Bezeichnung AS kunde, par.Bezeichnung AS parent, COALESCE(par.Geloescht, 0) AS parent_geloescht \
         FROM projekt p LEFT JOIN adr a ON a.ID = p.Adr_ID LEFT JOIN projekt par ON par.ID = p.ID_ID \
         WHERE p.ID_ID_Version IS NULL AND COALESCE(p.Geloescht, 0) <> 0 ORDER BY p.AendDatum DESC, p.Bezeichnung",
        &[],
    )
    .await
}

#[cfg(test)]
#[path = "projecttrash_tests.rs"]
mod tests;
