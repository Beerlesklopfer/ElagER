// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Project revisions, compatible with EleLa's versioning (help topic
//! "Projekt Version"), plus a git tag `v<Version>-<Revision>` in the project folder.
//!
//! EleLa's model:
//! - Freezing ("Version erzeugen") inserts a `projektversion` row and stores its
//!   ID in `projekt.ProjektVersion_ID`; positions with `ProjektVersion_ID` NULL
//!   get the new ID. A frozen project and its positions cannot be changed.
//! - Unfreezing ("Version ändern") copies the project row; the copy gets
//!   `ID_ID_Version` = original ID, the original gets `ProjektVersion_ID` NULL.
//! - A position is copied only when it is changed: the copy keeps the old
//!   `ProjektVersion_ID` and gets `ID_ID_Version` = original ID; the original
//!   gets the change and `ProjektVersion_ID` NULL. Deleting sets `Geloescht` = 1
//!   the same way. `projektpos.Projekt_ID` always names the original project.
//! - The original project is the row with `ID_ID_Version` NULL; the current
//!   positions are the rows with `ID_ID_Version` NULL and not deleted.
//! - The state of version V: per position chain the row with the largest
//!   `ProjektVersion_ID` ≤ V (version IDs grow), unless that row is deleted.

use super::{conflict, invalid, not_found, Actor};
use crate::db::crud::{self, Data};
use crate::db::{Db, Row, RowExt, Tx, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// SQL condition: current (not versioned-away, not deleted) positions of alias `pp`.
pub const CURRENT_POS: &str = "pp.ID_ID_Version IS NULL AND COALESCE(pp.Geloescht, 0) = 0";

/// `projektversion.Status` (frmMain.spPVers*; order of the buttons, not yet
/// verified against an EleLa database).
pub const STATUS: &[super::codes::Code] = &[
    super::codes::u(0, "NF", "nicht freigegeben"),
    super::codes::u(1, "FA", "Freigabe aktiv"),
    super::codes::u(2, "F", "Freigabe erteilt"),
    super::codes::u(3, "P", "Prototyp"),
    super::codes::u(4, "S", "storniert"),
    super::codes::u(5, "G", "gesperrt"),
];
pub const STATUS_FREIGEGEBEN: i64 = 2;

/// Prefix of `projektversion.Info` written by ElageR: `git <tag> <commit>`.
const INFO_GIT: &str = "git ";

/// Frozen state of a project, from its row.
#[derive(Debug, Clone, Serialize)]
pub struct Frozen {
    pub version_id: i64,
    pub label: String,
}

pub fn label(v: &Row) -> String {
    let ver = v.text("version").unwrap_or_default();
    let rev = v.text("revision").unwrap_or_default();
    match (ver.is_empty(), rev.is_empty()) {
        (false, false) => format!("{ver} Rev. {rev}"),
        (false, true) => ver,
        _ => v.text("bezeichnung").unwrap_or_else(|| format!("#{}", v.int("id").unwrap_or(0))),
    }
}

/// Checks that project `id` may be changed: it exists, is the original (not a
/// version copy) and is not frozen. Takes a row lock on the project.
pub async fn ensure_editable(tx: &mut Tx, id: i64) -> Result<Row> {
    let p = crud::lock_row(tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if let Some(orig) = p.int("id_id_version") {
        return Err(conflict(format!(
            "Projekt #{id} ist ein älterer Versionsstand von Projekt #{orig} und kann nicht geändert werden"
        )));
    }
    if super::projects::trashed_tx(tx, &p).await? {
        return Err(super::projects::in_trash(id, p.text("bezeichnung")));
    }
    if let Some(vid) = p.int("projektversion_id") {
        let v = crud::get_tx(tx, "projektversion", vid).await?;
        let l = v.as_ref().map(label).unwrap_or_else(|| format!("#{vid}"));
        return Err(conflict(format!(
            "Projekt ist als Version {l} eingefroren – erst „Neue Revision beginnen“, dann ändern"
        )));
    }
    Ok(p)
}

/// The project a position belongs to, checked with [`ensure_editable`], and the locked position.
pub async fn editable_position(tx: &mut Tx, pos_id: i64) -> Result<Row> {
    let pp = crud::get_tx(tx, "projektpos", pos_id).await?.ok_or_else(|| not_found(format!("Position #{pos_id} nicht gefunden")))?;
    let pid = pp.int("projekt_id").ok_or_else(|| invalid(format!("Position #{pos_id} hat kein Projekt")))?;
    ensure_editable(tx, pid).await?;
    let pp = crud::lock_row(tx, "projektpos", pos_id).await?.ok_or_else(|| not_found(format!("Position #{pos_id} nicht gefunden")))?;
    if pp.int("id_id_version").is_some() || pp.int("geloescht").unwrap_or(0) != 0 {
        return Err(conflict(format!("Position #{pos_id} gehört zu einem älteren Versionsstand und kann nicht geändert werden")));
    }
    Ok(pp)
}

/// Inserts a copy of `row` into `table` with `overrides` applied.
async fn copy_row(tx: &mut Tx, table: &str, row: &Row, overrides: Data) -> Result<i64> {
    let mut d: Data = row.iter().filter(|(k, _)| !matches!(k.as_str(), "id" | "idguid" | "idguidt" | "aenddatum")).map(|(k, v)| (k.clone(), v.clone())).collect();
    for (k, v) in overrides {
        d.insert(k, v);
    }
    crud::insert(tx, table, &d).await
}

/// Before changing a current position: keeps its versioned state as a copy (EleLa).
/// Returns the data to merge into the change (`ProjektVersion_ID` = NULL) or nothing.
async fn preserve(tx: &mut Tx, pp: &Row) -> Result<Option<(String, Value)>> {
    if pp.int("projektversion_id").is_none() {
        return Ok(None);
    }
    let id = pp.int("id").unwrap_or(0);
    copy_row(tx, "projektpos", pp, crate::data! {"id_id_version" => id}).await?;
    Ok(Some(("projektversion_id".into(), Value::Null)))
}

/// Changes a current position (copy-on-write when it belongs to a version).
pub async fn update_position(tx: &mut Tx, pp: &Row, mut data: Data) -> Result<()> {
    for k in ["id_id_version", "projektversion_id", "geloescht", "projekt_id"] {
        data.shift_remove(k);
    }
    if data.is_empty() {
        return Ok(());
    }
    // saving without a real change must not add version copies
    let changed = data.iter().any(|(k, v)| match pp.get(k) {
        Some(old) => !same_value(old, v),
        None => tx.schema.table("projektpos").is_some_and(|t| t.col(k).is_some()),
    });
    if !changed {
        return Ok(());
    }
    if let Some((k, v)) = preserve(tx, pp).await? {
        data.insert(k, v);
    }
    crud::update(tx, "projektpos", pp.int("id").unwrap_or(0), &data).await?;
    Ok(())
}

/// Stored value and new value mean the same (numbers by value, empty text = NULL).
fn same_value(old: &Value, new: &Value) -> bool {
    let empty = |v: &Value| matches!(v, Value::Null) || v.to_text().is_some_and(|t| t.is_empty());
    if empty(old) && empty(new) {
        return true;
    }
    if let (Some(a), Some(b)) = (old.as_f64(), new.as_f64()) {
        return (a - b).abs() < 1e-12;
    }
    old.to_text() == new.to_text()
}

/// Removes a current position: deleted for good when no version knows it,
/// otherwise marked `Geloescht` = 1 (copy-on-write first when versioned).
pub async fn retire_position(tx: &mut Tx, pp: &Row) -> Result<()> {
    let id = pp.int("id").unwrap_or(0);
    let has_copies = tx
        .scalar("SELECT COUNT(*) AS n FROM projektpos WHERE ID_ID_Version = ?", &[Value::Int(id)])
        .await?
        .as_i64()
        .unwrap_or(0)
        > 0;
    if pp.int("projektversion_id").is_none() && !has_copies {
        crud::delete(tx, "projektpos", id).await?;
        return Ok(());
    }
    let mut d = crate::data! {"geloescht" => 1};
    if let Some((k, v)) = preserve(tx, pp).await? {
        d.insert(k, v);
    }
    crud::update(tx, "projektpos", id, &d).await?;
    Ok(())
}

/// Versions of a project, newest first.
pub async fn list(db: &Db, id: i64) -> Result<Vec<Row>> {
    db.query(
        "SELECT * FROM projektversion WHERE Projekt_ID = ? AND COALESCE(Geloescht, 0) = 0 ORDER BY ID DESC",
        &[Value::Int(id)],
    )
    .await
}

/// Git tag and commit ElageR stored in `projektversion.Info`.
pub fn git_ref(v: &Row) -> Option<(String, Option<String>)> {
    let info = v.text("info")?;
    let rest = info.strip_prefix(INFO_GIT)?;
    let mut it = rest.split_whitespace();
    let tag = it.next()?.to_string();
    Some((tag, it.next().map(String::from)))
}

/// Positions of project `id` as frozen in version `vid` (EleLa's rule, see module docs).
pub async fn positions_at(db: &Db, id: i64, vid: i64) -> Result<Vec<Row>> {
    super::projects::ensure_live(db, id).await?;
    let v = crud::get(db, "projektversion", vid).await?.ok_or_else(|| not_found(format!("Version #{vid} nicht gefunden")))?;
    if v.int("projekt_id") != Some(id) {
        return Err(not_found(format!("Version #{vid} gehört nicht zu Projekt #{id}")));
    }
    let rows = db
        .query(
            "SELECT pp.*, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, v.ArtikelNr AS v_artikelnr, \
             g.Bezeichnung AS v_gehause \
             FROM projektpos pp \
             LEFT JOIN bauteil b ON b.ID = pp.Bauteil_ID \
             LEFT JOIN bauteilvariante v ON v.ID = pp.BauteilVariante_ID \
             LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
             WHERE pp.Projekt_ID = ? AND pp.ProjektVersion_ID IS NOT NULL AND pp.ProjektVersion_ID <= ?",
            &[Value::Int(id), Value::Int(vid)],
        )
        .await?;
    Ok(select_at(rows))
}

/// Per chain (`COALESCE(ID_ID_Version, ID)`) the row with the largest version, without deleted ones.
fn select_at(rows: Vec<Row>) -> Vec<Row> {
    let mut best: BTreeMap<i64, Row> = BTreeMap::new();
    for r in rows {
        let key = r.int("id_id_version").or_else(|| r.int("id")).unwrap_or(0);
        let pv = r.int("projektversion_id").unwrap_or(0);
        match best.get(&key) {
            Some(b) if b.int("projektversion_id").unwrap_or(0) >= pv => {}
            _ => {
                best.insert(key, r);
            }
        }
    }
    let mut out: Vec<Row> = best.into_values().filter(|r| r.int("geloescht").unwrap_or(0) == 0).collect();
    out.sort_by_cached_key(|r| (r.int("kennz").unwrap_or(0), r.text("symbol").map(|s| super::kicad::natural(&s)), r.int("id")));
    out
}

#[derive(Debug, Default, Deserialize)]
pub struct NewRevision {
    pub version: String,
    pub revision: String,
    /// Name of the version (EleLa requires one); default "Version <v> Rev. <r>".
    pub bezeichnung: Option<String>,
    pub beschreibung: Option<String>,
    pub bearbeiter: Option<String>,
    /// `projektversion.Status`, default 2 (Freigabe erteilt).
    pub status: Option<i64>,
    /// Freeze in the database only, without a git tag (folder unavailable or no repository).
    #[serde(default)]
    pub ohne_tag: bool,
}

#[derive(Debug, Serialize)]
pub struct Released {
    pub version_id: i64,
    pub tag: Option<String>,
    pub commit: Option<String>,
    pub positionen: u64,
}

/// Checks the input and that the project can be frozen; returns the tag name.
pub async fn prepare(db: &Db, id: i64, r: &NewRevision) -> Result<String> {
    let tag = crate::gitrepo::tag_name(&r.version, &r.revision).map_err(|e| invalid(e.to_string()))?;
    if let Some(s) = r.status {
        if !STATUS.iter().any(|c| c.code == s) {
            return Err(invalid(format!("Status {s} unbekannt (0–5)")));
        }
    }
    // read-only pre-check; freeze() checks again under the row lock
    let p = super::projects::ensure_live(db, id).await?;
    if p.int("id_id_version").is_some() {
        return Err(conflict(format!("Projekt #{id} ist ein älterer Versionsstand und kann nicht freigegeben werden")));
    }
    if let Some(f) = frozen(db, &p).await? {
        return Err(conflict(format!("Projekt ist schon als Version {} eingefroren – erst „Neue Revision beginnen“", f.label)));
    }
    let same = db
        .scalar(
            "SELECT COUNT(*) AS n FROM projektversion WHERE Projekt_ID = ? AND Version = ? AND Revision = ? AND COALESCE(Geloescht, 0) = 0",
            &[Value::Int(id), Value::Text(r.version.trim().to_string()), Value::Text(r.revision.trim().to_string())],
        )
        .await?
        .as_i64()
        .unwrap_or(0);
    if same > 0 {
        return Err(conflict(format!("Version {} Rev. {} gibt es für dieses Projekt schon", r.version.trim(), r.revision.trim())));
    }
    Ok(tag)
}

/// Freezes project `id` as a new version (database part). `git` = tag and commit when tagged.
pub async fn freeze(db: &Db, actor: &Actor, id: i64, r: &NewRevision, git: Option<(&str, &str)>) -> Result<Released> {
    let mut tx = db.begin(&actor.user).await?;
    let p = ensure_editable(&mut tx, id).await?;
    let (ver, rev) = (r.version.trim().to_string(), r.revision.trim().to_string());
    let bez = r
        .bezeichnung
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| format!("Version {ver} Rev. {rev}"));
    let mut d = crate::data! {
        "projekt_id" => id,
        "bezeichnung" => bez.chars().take(100).collect::<String>(),
        "version" => ver,
        "revision" => rev,
        "status" => r.status.unwrap_or(STATUS_FREIGEGEBEN),
        "datum" => Value::Date(chrono::Local::now().date_naive()),
        "bearbeiter" => r.bearbeiter.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| actor.user.clone()).chars().take(50).collect::<String>(),
        "beschreibung" => r.beschreibung.clone(),
        "bauteil_id" => p.int("bauteil_id"),
        "bauteilvariante_id" => p.int("bauteilvariante_id"),
        "mengefertig" => p.float("mengefertig"),
        "mengeoffen" => p.float("mengeoffen"),
        "vpreis" => p.float("vpreis"),
        "handbuch" => p.text("handbuch"),
        "auftrag" => p.text("auftrag"),
        "termin" => p.get("termin").cloned().unwrap_or(Value::Null),
    };
    if let Some((tag, commit)) = git {
        d.insert("info".into(), Value::Text(format!("{INFO_GIT}{tag} {commit}")));
    }
    let vid = crud::insert(&mut tx, "projektversion", &d).await?;
    crud::update(&mut tx, "projekt", id, &crate::data! {"projektversion_id" => vid}).await?;
    // row by row, so IDGUIDT/AendDatum are stamped like any EleLa change
    let ids: Vec<i64> = tx
        .query(
            "SELECT ID FROM projektpos WHERE Projekt_ID = ? AND ProjektVersion_ID IS NULL AND ID_ID_Version IS NULL ORDER BY ID",
            &[Value::Int(id)],
        )
        .await?
        .iter()
        .filter_map(|r| r.int("id"))
        .collect();
    for pid in &ids {
        crud::update(&mut tx, "projektpos", *pid, &crate::data! {"projektversion_id" => vid}).await?;
    }
    let n = ids.len() as u64;
    tx.commit().await?;
    Ok(Released { version_id: vid, tag: git.map(|g| g.0.to_string()), commit: git.map(|g| g.1.to_string()), positionen: n })
}

/// "Version ändern": the frozen project becomes editable again; its frozen
/// row is kept as a copy (EleLa). Returns the ID of that copy.
pub async fn unfreeze(db: &Db, actor: &Actor, id: i64) -> Result<i64> {
    let mut tx = db.begin(&actor.user).await?;
    let p = crud::lock_row(&mut tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if p.int("id_id_version").is_some() {
        return Err(conflict(format!("Projekt #{id} ist ein älterer Versionsstand")));
    }
    if super::projects::trashed_tx(&mut tx, &p).await? {
        return Err(super::projects::in_trash(id, p.text("bezeichnung")));
    }
    if p.int("projektversion_id").is_none() {
        return Err(conflict("Projekt ist nicht eingefroren – es kann schon geändert werden".to_string()));
    }
    let copy = copy_row(&mut tx, "projekt", &p, crate::data! {"id_id_version" => id}).await?;
    crud::update(&mut tx, "projekt", id, &crate::data! {"projektversion_id" => Value::Null}).await?;
    tx.commit().await?;
    Ok(copy)
}

/// Metadata change of an existing version row. `None` = unchanged;
/// `beschreibung`/`bearbeiter` given as empty text are cleared.
#[derive(Debug, Default, Deserialize)]
pub struct MetaChange {
    pub bezeichnung: Option<String>,
    pub beschreibung: Option<String>,
    pub status: Option<i64>,
    pub bearbeiter: Option<String>,
}

/// Column sizes of `projektversion` (EleLa DDL): Bezeichnung VARCHAR(100),
/// Bearbeiter VARCHAR(50); Beschreibung is TEXT (MySQL: 65535 bytes).
const MAX_BEZEICHNUNG: usize = 100;
const MAX_BEARBEITER: usize = 50;
const MAX_BESCHREIBUNG_BYTES: usize = 65_535;

/// One line of text: trimmed, no control or format characters (Cc, Cf such as
/// U+202E, U+2028/U+2029), at most `max` characters.
fn one_line(field: &str, s: &str, max: usize) -> Result<String> {
    let s = s.trim();
    if s.chars().any(super::address_emails::forbidden_char) {
        return Err(invalid(format!("{field}: keine Zeilenumbrüche, Steuer- oder Formatzeichen erlaubt")));
    }
    if s.chars().count() > max {
        return Err(invalid(format!("{field}: höchstens {max} Zeichen")));
    }
    Ok(s.to_string())
}

/// Checks a status code against [`STATUS`].
fn check_status(s: i64) -> Result<()> {
    if STATUS.iter().any(|c| c.code == s) {
        return Ok(());
    }
    let allowed: Vec<String> = STATUS.iter().map(|c| format!("{} = {}", c.code, c.text)).collect();
    Err(invalid(format!("Status {s} unbekannt – erlaubt: {}", allowed.join(", "))))
}

/// Changes the metadata (Bezeichnung, Beschreibung, Status, Bearbeiter) of
/// version `vid` of project `id`. Version, revision, git tag and commit
/// (`Info`) stay as they are and nothing touches the repository, so released
/// versions and frozen projects can be described afterwards.
pub async fn update_meta(db: &Db, actor: &Actor, id: i64, vid: i64, m: &MetaChange) -> Result<Row> {
    refuse_readonly(db)?;
    let mut d = Data::new();
    if let Some(b) = &m.bezeichnung {
        let b = one_line("Bezeichnung", b, MAX_BEZEICHNUNG)?;
        if b.is_empty() {
            return Err(invalid("Bezeichnung darf nicht leer sein"));
        }
        d.insert("bezeichnung".into(), Value::Text(b));
    }
    if let Some(b) = &m.beschreibung {
        // stored as written (indentation, Markdown); only trailing blanks go
        let b = b.trim_end();
        if b.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
            return Err(invalid("Beschreibung: keine Steuerzeichen erlaubt (außer Zeilenumbruch und Tabulator)"));
        }
        if b.len() > MAX_BESCHREIBUNG_BYTES {
            return Err(invalid(format!("Beschreibung: höchstens {MAX_BESCHREIBUNG_BYTES} Bytes")));
        }
        d.insert("beschreibung".into(), if b.trim().is_empty() { Value::Null } else { Value::Text(b.to_string()) });
    }
    if let Some(s) = m.status {
        check_status(s)?;
        d.insert("status".into(), Value::Int(s));
    }
    if let Some(b) = &m.bearbeiter {
        let b = one_line("Bearbeiter", b, MAX_BEARBEITER)?;
        d.insert("bearbeiter".into(), if b.is_empty() { Value::Null } else { Value::Text(b) });
    }
    if d.is_empty() {
        return Err(invalid("Nichts zu ändern – name, description, status oder editor angeben"));
    }
    let mut tx = db.begin(&actor.user).await?;
    // the project exists and is not in the trash; frozen projects are fine
    let p = crud::lock_row(&mut tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if super::projects::trashed_tx(&mut tx, &p).await? {
        return Err(super::projects::in_trash(id, p.text("bezeichnung")));
    }
    crud::lock_row(&mut tx, "projektversion", vid)
        .await?
        .filter(|v| v.int("projekt_id") == Some(id) && v.int("geloescht").unwrap_or(0) == 0)
        .ok_or_else(|| match p.int("id_id_version").filter(|o| *o > 0) {
            // versions belong to the original project, not to its revision copies
            Some(orig) => not_found(format!(
                "Version #{vid} gehört nicht zu Projekt #{id} – das ist ein älterer Versionsstand von Projekt #{orig}, dessen Versionen dort stehen"
            )),
            None => not_found(format!("Version #{vid} gehört nicht zu Projekt #{id} oder gibt es nicht")),
        })?;
    crud::update(&mut tx, "projektversion", vid, &d).await?;
    let row = crud::get_tx(&mut tx, "projektversion", vid).await?.ok_or_else(|| not_found(format!("Version #{vid} nicht gefunden")))?;
    tx.commit().await?;
    Ok(row)
}

/// A version as `project_revisions` shows it, built from the row alone: label,
/// tag and commit; `tag_present`/`tag_moved` only when the project's repository
/// could be asked (`dir`), otherwise left out. Never fails, so a saved change
/// is never reported as failed.
pub async fn describe(v: Row, dir: Option<&std::path::Path>) -> serde_json::Value {
    let (tag, commit) = match git_ref(&v) {
        Some((t, c)) => (Some(t), c),
        None => (crate::gitrepo::tag_name(&v.text("version").unwrap_or_default(), &v.text("revision").unwrap_or_default()).ok(), None),
    };
    let mut out = serde_json::json!({"label": label(&v), "tag": tag, "commit": commit});
    // only the folder's own repository counts (not one of a parent folder)
    if let (Some(t), Some(d)) = (&tag, dir.filter(|d| d.join(".git").exists())) {
        if let Ok(found) = crate::gitrepo::tag_commit(d, t).await {
            out["tag_present"] = found.is_some().into();
            out["tag_moved"] = matches!((&found, &commit), (Some(f), Some(c)) if f != c).into();
        }
    }
    out["row"] = serde_json::to_value(v).unwrap_or_default();
    out
}

/// One version with its git tag state.
#[derive(Debug, Serialize)]
pub struct RevisionInfo {
    /// The `projektversion` row.
    pub row: Row,
    pub label: String,
    /// Tag name ElageR stored, or the one the scheme gives for version/revision.
    pub tag: Option<String>,
    /// Commit stored at release time.
    pub commit: Option<String>,
    /// The tag exists in the repository.
    pub tag_present: bool,
    /// The tag points to another commit than at release time.
    pub tag_moved: bool,
}

#[derive(Debug, Serialize)]
pub struct Overview {
    pub projekt_id: i64,
    pub frozen: Option<Frozen>,
    /// Project folder as stored (EleLa path), if any.
    pub folder: Option<String>,
    pub repo: Option<crate::gitrepo::RepoState>,
    /// Why the repository could not be read (folder not released, git missing …).
    pub repo_error: Option<String>,
    pub versions: Vec<RevisionInfo>,
    /// Revision tags in the repository without a version in the database.
    pub foreign_tags: Vec<crate::gitrepo::Tag>,
    pub status_codes: &'static [super::codes::Code],
}

/// Frozen state of project row `p`.
pub async fn frozen(db: &Db, p: &Row) -> Result<Option<Frozen>> {
    let Some(vid) = p.int("projektversion_id") else { return Ok(None) };
    let v = crud::get(db, "projektversion", vid).await?;
    Ok(Some(Frozen { version_id: vid, label: v.as_ref().map(label).unwrap_or_else(|| format!("#{vid}")) }))
}

/// Versions of project `id` next to the tags of its repository.
/// `dir`: resolved project folder, None without folder, or the reason it is unavailable.
pub async fn overview(db: &Db, id: i64, dir: std::result::Result<Option<std::path::PathBuf>, String>) -> Result<Overview> {
    let p = super::projects::ensure_live(db, id).await?;
    let (repo, repo_error) = match dir {
        Ok(Some(d)) => match crate::gitrepo::state(&d).await {
            Ok(s) => (Some(s), None),
            Err(e) => (None, Some(e.to_string())),
        },
        Ok(None) => (None, None),
        Err(e) => (None, Some(e)),
    };
    let tags = repo.as_ref().map(|r| r.tags.clone()).unwrap_or_default();
    let mut known = std::collections::HashSet::new();
    let mut versions = Vec::new();
    for v in list(db, id).await? {
        let (tag, commit) = match git_ref(&v) {
            Some((t, c)) => (Some(t), c),
            None => (crate::gitrepo::tag_name(&v.text("version").unwrap_or_default(), &v.text("revision").unwrap_or_default()).ok(), None),
        };
        let found = tag.as_ref().and_then(|t| tags.iter().find(|x| &x.name == t));
        if let Some(t) = &tag {
            known.insert(t.clone());
        }
        versions.push(RevisionInfo {
            label: label(&v),
            tag_present: found.is_some(),
            tag_moved: matches!((found, &commit), (Some(f), Some(c)) if &f.commit != c),
            tag,
            commit,
            row: v,
        });
    }
    let foreign_tags = tags.into_iter().filter(|t| !known.contains(&t.name)).collect();
    Ok(Overview {
        projekt_id: id,
        frozen: frozen(db, &p).await?,
        folder: p.text("handbuch").filter(|h| !h.trim().is_empty()),
        repo,
        repo_error,
        versions,
        foreign_tags,
        status_codes: STATUS,
    })
}

/// Releases a revision: git tag on the clean project repository (when the
/// project has a folder), then the frozen version in the database. A failed
/// database step removes the tag again.
pub async fn release(db: &Db, actor: &Actor, id: i64, r: &NewRevision, dir: Option<std::path::PathBuf>) -> Result<Released> {
    refuse_readonly(db)?;
    let tag = prepare(db, id, r).await?;
    let Some(dir) = dir.filter(|_| !r.ohne_tag) else {
        return freeze(db, actor, id, r, None).await;
    };
    let p = crud::get(db, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    let mut msg = r
        .bezeichnung
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{} – Version {} Rev. {}", p.text("bezeichnung").unwrap_or_default(), r.version.trim(), r.revision.trim()));
    if let Some(b) = r.beschreibung.as_deref().filter(|s| !s.trim().is_empty()) {
        msg.push_str("\n\n");
        msg.push_str(b.trim());
    }
    msg.push_str(&format!("\n\nElageR: Projekt #{id}"));
    let commit = crate::gitrepo::create_tag(&dir, &tag, &msg, &actor.user, &actor.computer)
        .await
        .map_err(|e| conflict(e.to_string()))?;
    match freeze(db, actor, id, r, Some((&tag, &commit))).await {
        Ok(rel) => Ok(rel),
        Err(e) => {
            if let Err(e2) = crate::gitrepo::delete_tag(&dir, &tag).await {
                tracing::warn!("Tag {tag} nach Fehler nicht entfernt: {e2}");
            }
            Err(e)
        }
    }
}

/// Creates the git repository of a project folder (first commit with all files).
pub async fn init_repo(db: &Db, actor: &Actor, id: i64, dir: &std::path::Path) -> Result<String> {
    refuse_readonly(db)?;
    let p = super::projects::ensure_live(db, id).await?;
    let msg = format!("Ausgangsstand {} (ElageR, Projekt #{id})", p.text("bezeichnung").unwrap_or_default());
    crate::gitrepo::init(dir, &actor.user, &actor.computer, &msg).await.map_err(|e| conflict(e.to_string()))
}

/// Read-only copy of the files of version `vid` (its git tag) below `cache`,
/// for opening a released state in KiCad, the 3D view or the Gerber view.
/// Built once per commit with `git archive`, never touching the repository.
pub async fn snapshot(db: &Db, id: i64, vid: i64, dir: &std::path::Path, cache: &std::path::Path) -> Result<std::path::PathBuf> {
    let v = crud::get(db, "projektversion", vid)
        .await?
        .filter(|v| v.int("projekt_id") == Some(id))
        .ok_or_else(|| not_found(format!("Version #{vid} nicht gefunden")))?;
    let (tag, stored) = git_ref(&v).ok_or_else(|| conflict(format!("Version {} hat keinen Git-Tag", label(&v))))?;
    let commit = crate::gitrepo::tag_commit(dir, &tag)
        .await
        .map_err(|e| conflict(e.to_string()))?
        .ok_or_else(|| conflict(format!("Tag {tag} gibt es im Repository nicht mehr")))?;
    if stored.as_ref().is_some_and(|c| c != &commit) {
        return Err(conflict(format!("Tag {tag} zeigt nicht mehr auf den freigegebenen Commit")));
    }
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "projekt".into());
    let key = format!("{}-{}", &commit[..commit.len().min(16)], tag);
    let base = cache.join(&key);
    let target = base.join(&name);
    if base.join("fertig").is_file() && target.is_dir() {
        return Ok(target);
    }
    // One snapshot is built at a time: a second request for the same state waits
    // and then finds the finished copy instead of replacing it (it may be open).
    static BUILD: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _building = BUILD.lock().await;
    if base.join("fertig").is_file() && target.is_dir() {
        return Ok(target);
    }
    let zip = crate::gitrepo::archive_zip(dir, &tag, &name).await.map_err(|e| conflict(e.to_string()))?;
    // unique per request: two requests for the same snapshot (double click) must not share it
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = cache.join(format!("{key}.tmp-{}-{n}", std::process::id()));
    let (tmp2, base2) = (tmp.clone(), base.clone());
    tokio::task::spawn_blocking(move || -> Result<()> {
        let built = (|| -> Result<()> {
            std::fs::create_dir_all(&tmp2)?;
            let mut ar = zip::ZipArchive::new(std::io::Cursor::new(zip))?;
            for i in 0..ar.len() {
                let mut f = ar.by_index(i)?;
                // names come from git archive; still never outside the target
                let Some(rel) = f.enclosed_name() else { continue };
                let out = tmp2.join(rel);
                if f.is_dir() {
                    std::fs::create_dir_all(&out)?;
                    continue;
                }
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut w = std::fs::File::create(&out)?;
                std::io::copy(&mut f, &mut w)?;
                drop(w);
                // a released state is not edited by accident
                let mut perm = std::fs::metadata(&out)?.permissions();
                perm.set_readonly(true);
                std::fs::set_permissions(&out, perm)?;
            }
            std::fs::write(tmp2.join("fertig"), b"")?;
            let _ = remove_tree(&base2);
            std::fs::rename(&tmp2, &base2)?;
            Ok(())
        })();
        if built.is_err() {
            // a failed attempt leaves nothing behind
            let _ = remove_tree(&tmp2);
        }
        built
    })
    .await??;
    Ok(target)
}

/// A read-only instance writes neither the database nor the project folder (git).
fn refuse_readonly(db: &Db) -> Result<()> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – keine Revisionen und kein Repository"));
    }
    Ok(())
}

/// Removes a snapshot folder whose files are read-only.
fn remove_tree(p: &std::path::Path) -> std::io::Result<()> {
    if !p.exists() {
        return Ok(());
    }
    for e in walkdir_files(p) {
        if let Ok(m) = std::fs::metadata(&e) {
            let mut perm = m.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            perm.set_readonly(false);
            let _ = std::fs::set_permissions(&e, perm);
        }
    }
    std::fs::remove_dir_all(p)
}

fn walkdir_files(p: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                let path = e.path();
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    stack.push(path);
                } else {
                    out.push(path);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data;

    async fn setup() -> (tempfile::TempDir, Db, Actor) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        (dir, db, Actor::new("tester"))
    }

    async fn ins(db: &Db, t: &str, d: Data) -> i64 {
        let mut tx = db.begin("t").await.unwrap();
        let id = crud::insert(&mut tx, t, &d).await.unwrap();
        tx.commit().await.unwrap();
        id
    }

    fn syms(rows: &[Row]) -> Vec<String> {
        rows.iter().map(|r| format!("{}={}", r.text("symbol").unwrap_or_default(), r.text("wert").unwrap_or_default())).collect()
    }

    async fn current(db: &Db, id: i64) -> Vec<String> {
        let rows = db
            .query(&format!("SELECT * FROM projektpos pp WHERE pp.Projekt_ID = ? AND {CURRENT_POS} ORDER BY pp.Symbol"), &[Value::Int(id)])
            .await
            .unwrap();
        syms(&rows)
    }

    fn rev(v: &str, r: &str) -> NewRevision {
        NewRevision { version: v.into(), revision: r.into(), ..Default::default() }
    }

    #[tokio::test]
    async fn freeze_change_view() {
        let (_d, db, a) = setup().await;
        let pj = ins(&db, "projekt", data! {"bezeichnung" => "Mic"}).await;
        let r1 = ins(&db, "projektpos", data! {"projekt_id" => pj, "symbol" => "R1", "wert" => "10k"}).await;
        let c1 = ins(&db, "projektpos", data! {"projekt_id" => pj, "symbol" => "C1", "wert" => "100p"}).await;
        ins(&db, "projektpos", data! {"projekt_id" => pj, "symbol" => "C2", "wert" => "1u"}).await;

        assert_eq!(prepare(&db, pj, &rev("1.0", "A")).await.unwrap(), "v1.0-A");
        let v1 = freeze(&db, &a, pj, &rev("1.0", "A"), Some(("v1.0-A", "abc"))).await.unwrap();
        assert_eq!(v1.positionen, 3);
        let vrow = crud::get(&db, "projektversion", v1.version_id).await.unwrap().unwrap();
        assert_eq!(git_ref(&vrow), Some(("v1.0-A".into(), Some("abc".into()))));
        assert_eq!(vrow.int("status"), Some(STATUS_FREIGEGEBEN));

        // frozen: no changes, no second freeze
        let mut tx = db.begin("t").await.unwrap();
        let e = editable_position(&mut tx, c1).await.unwrap_err().to_string();
        assert!(e.contains("eingefroren"), "{e}");
        drop(tx);
        assert!(prepare(&db, pj, &rev("1.1", "B")).await.is_err());

        let copy = unfreeze(&db, &a, pj).await.unwrap();
        assert_eq!(crud::get(&db, "projekt", copy).await.unwrap().unwrap().int("id_id_version"), Some(pj));
        assert!(unfreeze(&db, &a, pj).await.is_err());
        assert!(prepare(&db, pj, &rev("1.0", "A")).await.unwrap_err().to_string().contains("schon"));

        // change C1, delete C2, add C3
        let mut tx = db.begin("t").await.unwrap();
        let pp = editable_position(&mut tx, c1).await.unwrap();
        update_position(&mut tx, &pp, data! {"wert" => "10u"}).await.unwrap();
        let c2 = tx.scalar("SELECT ID AS n FROM projektpos WHERE Symbol = 'C2'", &[]).await.unwrap().as_i64().unwrap();
        let pp = editable_position(&mut tx, c2).await.unwrap();
        retire_position(&mut tx, &pp).await.unwrap();
        tx.commit().await.unwrap();
        // saving C1 unchanged adds no further copy
        let mut tx = db.begin("t").await.unwrap();
        let pp = editable_position(&mut tx, c1).await.unwrap();
        update_position(&mut tx, &pp, data! {"wert" => "10u", "symbol" => "C1"}).await.unwrap();
        tx.commit().await.unwrap();
        let copies = db.scalar("SELECT COUNT(*) AS n FROM projektpos WHERE ID_ID_Version = ?", &[Value::Int(c1)]).await.unwrap().as_i64();
        assert_eq!(copies, Some(1));
        let c3 = ins(&db, "projektpos", data! {"projekt_id" => pj, "symbol" => "C3", "wert" => "47n"}).await;
        assert_eq!(current(&db, pj).await, ["C1=10u", "C3=47n", "R1=10k"]);

        // a never versioned position is deleted for good
        let mut tx = db.begin("t").await.unwrap();
        let pp = editable_position(&mut tx, c3).await.unwrap();
        retire_position(&mut tx, &pp).await.unwrap();
        tx.commit().await.unwrap();
        assert!(crud::get(&db, "projektpos", c3).await.unwrap().is_none());

        let v2 = freeze(&db, &a, pj, &rev("1.1", "B"), None).await.unwrap();
        // C1 (changed) and C2 (deleted) get v2, R1 keeps v1
        assert_eq!(v2.positionen, 2);
        assert_eq!(crud::get(&db, "projektpos", r1).await.unwrap().unwrap().int("projektversion_id"), Some(v1.version_id));

        assert_eq!(syms(&positions_at(&db, pj, v1.version_id).await.unwrap()), ["C1=100p", "C2=1u", "R1=10k"]);
        assert_eq!(syms(&positions_at(&db, pj, v2.version_id).await.unwrap()), ["C1=10u", "R1=10k"]);
        assert_eq!(list(&db, pj).await.unwrap().len(), 2);
        // version copies are not current positions
        assert_eq!(current(&db, pj).await, ["C1=10u", "R1=10k"]);

        // a version copy is never editable
        let mut tx = db.begin("t").await.unwrap();
        assert!(ensure_editable(&mut tx, copy).await.unwrap_err().to_string().contains("älterer"));
    }

    #[tokio::test]
    async fn snapshot_of_a_version() {
        if !std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let (d, db, a) = setup().await;
        let dir = d.path().join("Board");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("Board.kicad_sch"), "rev A").unwrap();
        let pj = ins(&db, "projekt", data! {"bezeichnung" => "Board"}).await;
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        let mut actor = a.clone();
        actor.computer = "pc".into();
        init_repo(&db, &actor, pj, &dir).await.unwrap();
        let v1 = release(&db, &actor, pj, &rev("1.0", "A"), Some(dir.clone())).await.unwrap();
        // the answer of update_project_revision knows the tag of the folder's repository
        let row = update_meta(&db, &actor, pj, v1.version_id, &MetaChange { status: Some(3), ..Default::default() }).await.unwrap();
        let j = describe(row.clone(), Some(&dir)).await;
        assert_eq!((j["tag"].as_str(), j["tag_present"].as_bool(), j["tag_moved"].as_bool()), (Some("v1.0-A"), Some(true), Some(false)), "{j}");
        assert!(describe(row, None).await.get("tag_present").is_none());
        // work goes on in the folder
        std::fs::write(dir.join("Board.kicad_sch"), "rev B").unwrap();
        let cache = d.path().join("cache");
        let snap = snapshot(&db, pj, v1.version_id, &dir, &cache).await.unwrap();
        assert_eq!(std::fs::read_to_string(snap.join("Board.kicad_sch")).unwrap(), "rev A");
        assert!(std::fs::metadata(snap.join("Board.kicad_sch")).unwrap().permissions().readonly());
        assert_eq!(snapshot(&db, pj, v1.version_id, &dir, &cache).await.unwrap(), snap, "reused");
        // a version without tag has no files to show
        unfreeze(&db, &a, pj).await.unwrap();
        let v2 = freeze(&db, &a, pj, &rev("1.0", "B"), None).await.unwrap();
        assert!(snapshot(&db, pj, v2.version_id, &dir, &cache).await.is_err());
        remove_tree(&cache).unwrap();
    }

    /// Metadata of a released version of a frozen project can be corrected;
    /// version, revision and git reference stay as they are.
    #[tokio::test]
    async fn update_meta_of_released_version() {
        let (_d, db, a) = setup().await;
        let pj = ins(&db, "projekt", data! {"bezeichnung" => "Mic"}).await;
        let other = ins(&db, "projekt", data! {"bezeichnung" => "Andere"}).await;
        ins(&db, "projektpos", data! {"projekt_id" => pj, "symbol" => "R1", "wert" => "10k"}).await;
        let v1 = freeze(&db, &a, pj, &rev("1.0", "A"), Some(("v1.0-A", "abc123"))).await.unwrap().version_id;
        let before = crud::get(&db, "projektversion", v1).await.unwrap().unwrap();
        let m = MetaChange {
            bezeichnung: Some("  Erste Serie ".into()),
            beschreibung: Some("Zeile 1\nZeile 2".into()),
            status: Some(3),
            bearbeiter: Some("Anna".into()),
        };
        let row = update_meta(&db, &a, pj, v1, &m).await.unwrap();
        assert_eq!(row.text("bezeichnung").as_deref(), Some("Erste Serie"));
        assert_eq!(row.text("beschreibung").as_deref(), Some("Zeile 1\nZeile 2"));
        assert_eq!(row.int("status"), Some(3));
        assert_eq!(row.text("bearbeiter").as_deref(), Some("Anna"));
        for k in ["version", "revision", "info", "datum", "projekt_id", "idguid"] {
            assert_eq!(row.get(k), before.get(k), "{k}");
        }
        assert_eq!(git_ref(&row), Some(("v1.0-A".into(), Some("abc123".into()))));
        // still frozen, still the same version
        let p = crud::get(&db, "projekt", pj).await.unwrap().unwrap();
        assert_eq!(p.int("projektversion_id"), Some(v1));
        // description kept as written, only trailing blanks removed
        let row = update_meta(&db, &a, pj, v1, &MetaChange { beschreibung: Some("  - eingerückt\n".into()), ..Default::default() }).await.unwrap();
        assert_eq!(row.text("beschreibung").as_deref(), Some("  - eingerückt"));
        // clearing description and editor, only one field
        let row = update_meta(&db, &a, pj, v1, &MetaChange { beschreibung: Some(" ".into()), bearbeiter: Some(String::new()), ..Default::default() }).await.unwrap();
        assert!(row.text("beschreibung").is_none() && row.text("bearbeiter").is_none());
        assert_eq!(row.text("bezeichnung").as_deref(), Some("Erste Serie"));

        let err = |m: MetaChange, id: i64| {
            let db = db.clone();
            let a = a.clone();
            async move { update_meta(&db, &a, id, v1, &m).await.unwrap_err().to_string() }
        };
        // wrong project, unknown version
        assert!(err(MetaChange { status: Some(2), ..Default::default() }, other).await.contains("gehört nicht zu Projekt"));
        assert!(update_meta(&db, &a, pj, 9999, &MetaChange { status: Some(2), ..Default::default() }).await.is_err());
        // invalid input
        let e = err(MetaChange { status: Some(9), ..Default::default() }, pj).await;
        assert!(e.contains("Status 9 unbekannt") && e.contains("3 = Prototyp"), "{e}");
        assert!(err(MetaChange::default(), pj).await.contains("Nichts zu ändern"));
        assert!(err(MetaChange { bezeichnung: Some("a\nb".into()), ..Default::default() }, pj).await.contains("Zeilenumbrüche"));
        assert!(err(MetaChange { bezeichnung: Some(" ".into()), ..Default::default() }, pj).await.contains("leer"));
        assert!(err(MetaChange { bezeichnung: Some("x".repeat(101)), ..Default::default() }, pj).await.contains("100"));
        assert!(err(MetaChange { bearbeiter: Some("a\rb".into()), ..Default::default() }, pj).await.contains("Steuer-"));
        assert!(err(MetaChange { bearbeiter: Some("x".repeat(51)), ..Default::default() }, pj).await.contains("50"));
        assert!(err(MetaChange { beschreibung: Some("a\u{1b}b".into()), ..Default::default() }, pj).await.contains("Steuerzeichen"));
        for bad in ["a\u{202E}b", "a\u{200B}b", "a\u{FEFF}b", "a\u{2028}b", "a\u{2029}b"] {
            assert!(err(MetaChange { bezeichnung: Some(bad.into()), ..Default::default() }, pj).await.contains("Formatzeichen"), "{bad:?}");
            assert!(err(MetaChange { bearbeiter: Some(bad.into()), ..Default::default() }, pj).await.contains("Formatzeichen"), "{bad:?}");
        }
        // a revision copy of the project: the error names the original
        let copy = ins(&db, "projekt", data! {"bezeichnung" => "Mic", "id_id_version" => pj}).await;
        let e = err(MetaChange { status: Some(2), ..Default::default() }, copy).await;
        assert!(e.contains(&format!("Projekt #{pj}")), "{e}");
        // nothing of the refused calls was written
        assert_eq!(crud::get(&db, "projektversion", v1).await.unwrap().unwrap().int("status"), Some(3));
    }

    #[tokio::test]
    async fn prepare_checks_input() {
        let (_d, db, _a) = setup().await;
        let pj = ins(&db, "projekt", data! {"bezeichnung" => "X"}).await;
        assert!(prepare(&db, pj, &rev("1 0", "A")).await.is_err());
        assert!(prepare(&db, pj, &rev("1.0", "")).await.is_err());
        assert!(prepare(&db, pj, &NewRevision { status: Some(9), ..rev("1", "A") }).await.is_err());
        assert!(prepare(&db, 999, &rev("1", "A")).await.is_err());
    }
}
