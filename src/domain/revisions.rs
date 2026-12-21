// SPDX-FileCopyrightText: 2026 ElagER contributors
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
//!
//! Variants ([`super::variants`]): a release on a variant line tags the head
//! of its branch `v<Version>-<Name>-<Rev>`, inserts a `projektversion` row
//! (linked to the line in `elager_projektversion_linie`) and freezes only that
//! line. EleLa's frozen state (`projekt.ProjektVersion_ID`) and the BOM
//! positions belong to the main line and are not touched; a variant's version
//! has no BOM state of its own ([`positions_at`] refuses it).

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
/// `projektversion.Status` "storniert": kept in the database and git, hidden in
/// the GUI by default; a frozen line never stays on such a version.
pub const STATUS_STORNIERT: i64 = 4;

/// Prefix of `projektversion.Info` written by ElagER: `git <tag> <commit>`.
const INFO_GIT: &str = "git ";

/// Frozen state of a project, from its row.
#[derive(Debug, Clone, Serialize)]
pub struct Frozen {
    pub version_id: i64,
    pub label: String,
    /// The version is cancelled (status 4): data from before the rule that
    /// moves the freeze back; setting status 4 again on it applies the rule.
    pub cancelled: bool,
}

impl Frozen {
    fn of(vid: i64, v: Option<&Row>) -> Frozen {
        Frozen {
            version_id: vid,
            label: v.map(label).unwrap_or_else(|| format!("#{vid}")),
            cancelled: v.and_then(|v| v.int("status")) == Some(STATUS_STORNIERT),
        }
    }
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
    let p = ensure_renamable(tx, id).await?;
    if let Some(vid) = p.int("projektversion_id") {
        let v = crud::get_tx(tx, "projektversion", vid).await?;
        let l = v.as_ref().map(label).unwrap_or_else(|| format!("#{vid}"));
        return Err(conflict(format!(
            "Projekt ist als Version {l} eingefroren – erst „Neue Revision beginnen“, dann ändern"
        )));
    }
    Ok(p)
}

/// Checks that project `id` may get a new name, subtitle or description: like
/// [`ensure_editable`], but a frozen project passes. These texts are
/// organisation, not content of the release (as the tree position): the BOM,
/// the version and the released files stay as they are. An older version row
/// (version copy) and a project in the trash are still refused. Takes a row
/// lock on the project.
pub async fn ensure_renamable(tx: &mut Tx, id: i64) -> Result<Row> {
    let p = crud::lock_row(tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if let Some(orig) = p.int("id_id_version") {
        return Err(conflict(format!(
            "Projekt #{id} ist ein älterer Versionsstand von Projekt #{orig} und kann nicht geändert werden"
        )));
    }
    if super::projects::trashed_tx(tx, &p).await? {
        return Err(super::projects::in_trash(id, p.text("bezeichnung")));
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

/// Git tag and commit ElagER stored in `projektversion.Info`.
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
    if let Some(name) = super::variants::line_of_version(db, vid).await? {
        return Err(conflict(format!(
            "Version {} gehört zur Variante {name} – Varianten haben in der Datenbank keine eigene Stückliste (die Stückliste ist die der Hauptlinie)",
            label(&v)
        )));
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
    /// Line of the release: None or `main` for the main line, else the name of
    /// a variant ([`super::variants`]).
    #[serde(default, alias = "variant")]
    pub variante: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Released {
    pub version_id: i64,
    pub tag: Option<String>,
    pub commit: Option<String>,
    pub positionen: u64,
}

/// Checks the input and that the line (the project, or a variant) can be
/// frozen; returns the tag name.
pub async fn prepare(db: &Db, id: i64, r: &NewRevision) -> Result<String> {
    let line = super::variants::variant(db, id, r.variante.as_deref()).await?;
    let tag = super::variants::tag_name(&r.version, &r.revision, line.as_ref().and_then(|l| l.variant())).map_err(|e| invalid(e.to_string()))?;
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
    match &line {
        None => {
            if let Some(f) = frozen(db, &p).await? {
                return Err(conflict(format!("Projekt ist schon als Version {} eingefroren – erst „Neue Revision beginnen“", f.label)));
            }
        }
        Some(l) => {
            if let Some(f) = frozen_line(db, l).await? {
                return Err(conflict(format!("Variante {} ist schon als Version {} eingefroren – erst „Neue Revision beginnen“", l.name, f.label)));
            }
        }
    }
    // revisions count per line: the same version/revision may exist on another line
    let mut params = vec![Value::Int(id), Value::Text(r.version.trim().to_string()), Value::Text(r.revision.trim().to_string())];
    let of_line = if super::variants::available(&*db.schema().await) {
        match &line {
            None => " AND NOT EXISTS (SELECT 1 FROM elager_projektversion_linie vl WHERE vl.ProjektVersion_ID = projektversion.ID)".to_string(),
            Some(l) => {
                params.push(Value::Int(l.id.unwrap_or(0)));
                " AND EXISTS (SELECT 1 FROM elager_projektversion_linie vl WHERE vl.ProjektVersion_ID = projektversion.ID AND vl.Linie_ID = ?)".to_string()
            }
        }
    } else {
        String::new()
    };
    let same = db
        .scalar(
            &format!("SELECT COUNT(*) AS n FROM projektversion WHERE Projekt_ID = ? AND Version = ? AND Revision = ? AND COALESCE(Geloescht, 0) = 0{of_line}"),
            &params,
        )
        .await?
        .as_i64()
        .unwrap_or(0);
    if same > 0 {
        let on = line.as_ref().map(|l| format!(" (Variante {})", l.name)).unwrap_or_default();
        return Err(conflict(format!("Version {} Rev. {}{on} gibt es für dieses Projekt schon", r.version.trim(), r.revision.trim())));
    }
    Ok(tag)
}

/// The frozen state of variant line `l`.
pub async fn frozen_line(db: &Db, l: &super::variants::Line) -> Result<Option<Frozen>> {
    let Some(vid) = l.frozen_version_id else { return Ok(None) };
    let v = crud::get(db, "projektversion", vid).await?;
    Ok(Some(Frozen::of(vid, v.as_ref())))
}

/// The `projektversion` row of a release of project row `p`.
fn version_data(p: &Row, actor: &Actor, r: &NewRevision, line: Option<&str>, git: Option<(&str, &str)>) -> Data {
    let id = p.int("id").unwrap_or(0);
    let (ver, rev) = (r.version.trim().to_string(), r.revision.trim().to_string());
    let on = line.map(|l| format!(" ({l})")).unwrap_or_default();
    let bez = r
        .bezeichnung
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| format!("Version {ver} Rev. {rev}{on}"));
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
    d
}

/// Freezes variant line `l` of project `id` as a new version: a `projektversion`
/// row linked to the line, the line frozen at it. The project row, its EleLa
/// frozen state and the BOM positions stay as they are (main line).
pub async fn freeze_variant(db: &Db, actor: &Actor, id: i64, l: &super::variants::Line, r: &NewRevision, git: Option<(&str, &str)>) -> Result<Released> {
    let row = l.id.ok_or_else(|| not_found(format!("Variante {} nicht gefunden", l.name)))?;
    let mut tx = db.begin(&actor.user).await?;
    let p = crud::lock_row(&mut tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if p.int("id_id_version").is_some() {
        return Err(conflict(format!("Projekt #{id} ist ein älterer Versionsstand und kann nicht freigegeben werden")));
    }
    if super::projects::trashed_tx(&mut tx, &p).await? {
        return Err(super::projects::in_trash(id, p.text("bezeichnung")));
    }
    let now = super::variants::lock(&mut tx, row).await?;
    if now.frozen_version_id.is_some() {
        return Err(conflict(format!("Variante {} ist schon eingefroren – erst „Neue Revision beginnen“", l.name)));
    }
    let vid = crud::insert(&mut tx, "projektversion", &version_data(&p, actor, r, Some(&l.name), git)).await?;
    super::variants::record_version(&mut tx, vid, row, id).await?;
    super::variants::set_frozen(&mut tx, row, Some(vid)).await?;
    tx.commit().await?;
    Ok(Released { version_id: vid, tag: git.map(|g| g.0.to_string()), commit: git.map(|g| g.1.to_string()), positionen: 0 })
}

/// "Neue Revision beginnen" on variant `name`: the line becomes editable again
/// (pushes to its branch are accepted). Returns the version it was frozen at.
pub async fn unfreeze_variant(db: &Db, actor: &Actor, id: i64, name: &str) -> Result<i64> {
    refuse_readonly(db)?;
    let l = super::variants::find(db, id, Some(name)).await?;
    let row = l.id.ok_or_else(|| not_found(format!("Variante {name} nicht gefunden")))?;
    let mut tx = db.begin(&actor.user).await?;
    let now = super::variants::lock(&mut tx, row).await?;
    let Some(vid) = now.frozen_version_id else {
        return Err(conflict(format!("Variante {} ist nicht eingefroren – sie kann schon geändert werden", l.name)));
    };
    super::variants::set_frozen(&mut tx, row, None).await?;
    tx.commit().await?;
    Ok(vid)
}

/// Freezes project `id` as a new version (database part). `git` = tag and commit when tagged.
pub async fn freeze(db: &Db, actor: &Actor, id: i64, r: &NewRevision, git: Option<(&str, &str)>) -> Result<Released> {
    let mut tx = db.begin(&actor.user).await?;
    let p = ensure_editable(&mut tx, id).await?;
    let d = version_data(&p, actor, r, None, git);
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
    if m.status == Some(STATUS_STORNIERT) {
        refreeze_after_cancel(&mut tx, &p, vid).await?;
    }
    let row = crud::get_tx(&mut tx, "projektversion", vid).await?.ok_or_else(|| not_found(format!("Version #{vid} nicht gefunden")))?;
    tx.commit().await?;
    Ok(row)
}

/// Version `vid` of project row `p` was set to "storniert": when its line
/// (main line or variant) is frozen at it, the freeze moves back to the newest
/// other non-cancelled version of the same line; without one the line is no
/// longer frozen (main line: like "Neue Revision beginnen", with EleLa's copy of
/// the project row). Database only: git tags, commits, positions and files stay.
async fn refreeze_after_cancel(tx: &mut Tx, p: &Row, vid: i64) -> Result<()> {
    let id = p.int("id").unwrap_or(0);
    let lines = super::variants::available(&tx.schema);
    let line_id = if lines {
        tx.query(&format!("SELECT Linie_ID AS l FROM {} WHERE ProjektVersion_ID = ?", super::variants::VERSION_TABLE), &[Value::Int(vid)])
            .await?
            .first()
            .and_then(|r| r.int("l"))
    } else {
        None
    };
    let back_sql = |of_line: &str| {
        format!(
            "SELECT ID FROM projektversion WHERE Projekt_ID = ? AND ID <> ? AND COALESCE(Geloescht, 0) = 0 \
             AND COALESCE(Status, 0) <> {STATUS_STORNIERT}{of_line} ORDER BY ID DESC LIMIT 1"
        )
    };
    match line_id {
        None => {
            if p.int("projektversion_id") != Some(vid) {
                return Ok(());
            }
            let of_main = if lines {
                format!(" AND NOT EXISTS (SELECT 1 FROM {} vl WHERE vl.ProjektVersion_ID = projektversion.ID)", super::variants::VERSION_TABLE)
            } else {
                String::new()
            };
            let back = tx.query(&back_sql(&of_main), &[Value::Int(id), Value::Int(vid)]).await?.first().and_then(|r| r.int("id"));
            match back {
                Some(b) => {
                    crud::update(tx, "projekt", id, &crate::data! {"projektversion_id" => b}).await?;
                }
                None => {
                    copy_row(tx, "projekt", p, crate::data! {"id_id_version" => id}).await?;
                    crud::update(tx, "projekt", id, &crate::data! {"projektversion_id" => Value::Null}).await?;
                }
            }
        }
        Some(l) => {
            if super::variants::lock(tx, l).await?.frozen_version_id != Some(vid) {
                return Ok(());
            }
            let of_line = format!(" AND EXISTS (SELECT 1 FROM {} vl WHERE vl.ProjektVersion_ID = projektversion.ID AND vl.Linie_ID = ?)", super::variants::VERSION_TABLE);
            let back = tx.query(&back_sql(&of_line), &[Value::Int(id), Value::Int(vid), Value::Int(l)]).await?.first().and_then(|r| r.int("id"));
            super::variants::set_frozen(tx, l, back).await?;
        }
    }
    Ok(())
}

/// Frozen state of line `line` (None/`main`: main line) of project `id` after a change.
pub async fn line_frozen(db: &Db, id: i64, line: Option<&str>) -> Result<Option<Frozen>> {
    match super::variants::variant(db, id, line).await? {
        Some(l) => frozen_line(db, &l).await,
        None => match crud::get(db, "projekt", id).await? {
            Some(p) => frozen(db, &p).await,
            None => Ok(None),
        },
    }
}

/// A version as `project_revisions` shows it, built from the row alone: label,
/// tag and commit; `tag_present`/`tag_moved` only when the project's repository
/// could be asked (`dir`), otherwise left out. Never fails, so a saved change
/// is never reported as failed.
pub async fn describe(v: Row, line: Option<String>, dir: Option<&std::path::Path>) -> serde_json::Value {
    let (tag, commit) = tag_of(&v, line.as_deref());
    let mut out = serde_json::json!({"label": line_label(&v, line.as_deref()), "tag": tag, "commit": commit, "line": line.as_deref().unwrap_or(super::variants::MAIN)});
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

/// Tag and commit of version `v` on line `line` (None: main): the ones ElagER
/// stored, else the tag the scheme gives.
pub fn tag_of(v: &Row, line: Option<&str>) -> (Option<String>, Option<String>) {
    match git_ref(v) {
        Some((t, c)) => (Some(t), c),
        None => (super::variants::tag_name(&v.text("version").unwrap_or_default(), &v.text("revision").unwrap_or_default(), line).ok(), None),
    }
}

/// [`label`] with the variant in front: `RPI 1.0 Rev. A`.
pub fn line_label(v: &Row, line: Option<&str>) -> String {
    match line {
        Some(l) => format!("{l} {}", label(v)),
        None => label(v),
    }
}

/// One version with its git tag state.
#[derive(Debug, Serialize)]
pub struct RevisionInfo {
    /// The `projektversion` row.
    pub row: Row,
    pub label: String,
    /// `main` or the name of the variant the version belongs to.
    pub line: String,
    /// Status 4 (storniert): listed, but hidden in the GUI by default.
    pub cancelled: bool,
    /// Tag name ElagER stored, or the one the scheme gives for version/revision.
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
    /// The lines: main first, then the variants ([`super::variants`]).
    pub lines: Vec<LineInfo>,
    /// Revision tags in the repository without a version in the database.
    pub foreign_tags: Vec<crate::gitrepo::Tag>,
    pub status_codes: &'static [super::codes::Code],
}

/// A line with its head and frozen state.
#[derive(Debug, Serialize)]
pub struct LineInfo {
    #[serde(flatten)]
    pub line: super::variants::Line,
    /// Commit of the branch head (when the repository could be read).
    pub head: Option<String>,
    /// Frozen at a version (main line: EleLa's frozen state of the project).
    pub frozen: Option<Frozen>,
}

/// Frozen state of project row `p`.
pub async fn frozen(db: &Db, p: &Row) -> Result<Option<Frozen>> {
    let Some(vid) = p.int("projektversion_id") else { return Ok(None) };
    let v = crud::get(db, "projektversion", vid).await?;
    Ok(Some(Frozen::of(vid, v.as_ref())))
}

/// Versions of project `id` next to the tags of its repository.
/// `dir`: resolved project folder, None without folder, or the reason it is unavailable.
pub async fn overview(db: &Db, id: i64, dir: std::result::Result<Option<std::path::PathBuf>, String>) -> Result<Overview> {
    let p = super::projects::ensure_live(db, id).await?;
    let folder_dir = dir.as_ref().ok().cloned().flatten();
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
    let of_line = super::variants::version_lines(db, id).await?;
    for v in list(db, id).await? {
        let line = v.int("id").and_then(|vid| of_line.get(&vid)).map(String::as_str);
        let (tag, commit) = tag_of(&v, line);
        let found = tag.as_ref().and_then(|t| tags.iter().find(|x| &x.name == t));
        if let Some(t) = &tag {
            known.insert(t.clone());
        }
        versions.push(RevisionInfo {
            label: line_label(&v, line),
            line: line.unwrap_or(super::variants::MAIN).to_string(),
            cancelled: v.int("status") == Some(STATUS_STORNIERT),
            tag_present: found.is_some(),
            tag_moved: matches!((found, &commit), (Some(f), Some(c)) if &f.commit != c),
            tag,
            commit,
            row: v,
        });
    }
    let foreign_tags = tags.into_iter().filter(|t| !known.contains(&t.name)).collect();
    let main_frozen = frozen(db, &p).await?;
    let mut lines = Vec::new();
    // versions belong to the original project; an older version row has no lines
    if p.int("id_id_version").is_none() {
        let repo_dir = folder_dir.filter(|_| repo.as_ref().is_some_and(|r| r.repo));
        for mut l in super::variants::list(db, id).await? {
            let (head, fr) = if l.main {
                if let Some(b) = repo.as_ref().and_then(|r| r.branch.clone()) {
                    l.branch = b;
                }
                (repo.as_ref().and_then(|r| r.head.clone()), main_frozen.clone())
            } else {
                let head = match &repo_dir {
                    Some(d) => crate::gitrepo::branch_commit(d, &l.branch).await.ok().flatten(),
                    None => None,
                };
                (head, frozen_line(db, &l).await?)
            };
            lines.push(LineInfo { line: l, head, frozen: fr });
        }
    }
    Ok(Overview {
        projekt_id: id,
        lines,
        frozen: main_frozen,
        folder: p.text("handbuch").filter(|h| !h.trim().is_empty()),
        repo,
        repo_error,
        versions,
        foreign_tags,
        status_codes: STATUS,
    })
}

/// Releases a revision: the KiCad text variables of the release committed
/// into the `.kicad_pro` files ([`crate::kicadvars`]; refused while KiCad has
/// the project open), git tag on that commit of the clean project repository
/// (when the project has a folder), then the frozen version in the database.
/// A failed step takes the tag and the commit back again.
pub async fn release(db: &Db, actor: &Actor, id: i64, r: &NewRevision, dir: Option<std::path::PathBuf>) -> Result<Released> {
    refuse_readonly(db)?;
    let tag = prepare(db, id, r).await?;
    if let Some(l) = super::variants::variant(db, id, r.variante.as_deref()).await? {
        return release_variant(db, actor, id, &l, r, &tag, dir).await;
    }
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
    let head = crate::gitrepo::check_taggable(&dir, &tag).await.map_err(|e| conflict(e.to_string()))?;
    // KiCad text variables first: the tagged commit holds them
    crate::kicadvars::ensure_closed(&dir).await?;
    let moved = write_text_vars(actor, id, r, &tag, &dir, None, &head).await?;
    let expected = moved.as_ref().map(|m| m.commit().to_string()).unwrap_or_else(|| head.clone());
    let commit = match crate::gitrepo::create_tag(&dir, &tag, &msg, &actor.user, &actor.computer).await {
        Ok(c) if c == expected => c,
        // HEAD moved meanwhile (outside ElagER): that commit must not carry the tag
        Ok(c) => {
            if let Err(e2) = crate::gitrepo::delete_tag(&dir, &tag).await {
                tracing::warn!("Tag {tag} nach Fehler nicht entfernt: {e2}");
            }
            let note = undo_vars(&dir, &moved).await;
            return Err(conflict(format!("Der Projektordner hat sich während der Freigabe geändert (HEAD {} statt {}){note}", &c[..c.len().min(12)], &expected[..expected.len().min(12)])));
        }
        Err(e) => {
            let note = undo_vars(&dir, &moved).await;
            return Err(conflict(format!("{e}{note}")));
        }
    };
    match freeze(db, actor, id, r, Some((&tag, &commit))).await {
        Ok(rel) => Ok(rel),
        Err(e) => {
            if let Err(e2) = crate::gitrepo::delete_tag(&dir, &tag).await {
                tracing::warn!("Tag {tag} nach Fehler nicht entfernt: {e2}");
            }
            undo_vars(&dir, &moved).await;
            Err(e)
        }
    }
}

/// Writes the KiCad text variables of the release into the `.kicad_pro`
/// files of the line at `base` (`branch` None: the folder's HEAD) and moves
/// the line to that commit ([`crate::kicadvars`]); None when nothing changed.
async fn write_text_vars(actor: &Actor, id: i64, r: &NewRevision, tag: &str, dir: &std::path::Path, branch: Option<&str>, base: &str) -> Result<Option<crate::kicadvars::Moved>> {
    let vars = crate::kicadvars::vars(&r.version, &r.revision, tag, chrono::Local::now().date_naive(), id);
    let who = crate::projectwiki::identity(actor);
    let msg = format!("ElagER: Textvariablen für {tag}");
    let Some((new, files)) = crate::kicadvars::commit(dir, base, &vars, &msg, &who)
        .await
        .map_err(|e| conflict(format!("KiCad-Textvariablen nicht geschrieben: {e:#}")))?
    else {
        return Ok(None);
    };
    let m = crate::kicadvars::advance(dir, branch, base, &new)
        .await
        .map_err(|e| conflict(format!("KiCad-Textvariablen nicht übernommen: {e:#}")))?;
    tracing::info!("Projekt #{id}: KiCad-Textvariablen für {tag} in {} geschrieben (Commit {})", files.join(", "), &new[..new.len().min(12)]);
    Ok(Some(m))
}

/// Takes the commit of [`write_text_vars`] back after a failed release; a
/// note for the error message when it stays (also logged).
async fn undo_vars(dir: &std::path::Path, moved: &Option<crate::kicadvars::Moved>) -> String {
    match moved {
        Some(m) => crate::kicadvars::undo(dir, m).await.unwrap_or_default(),
        None => String::new(),
    }
}

/// [`release`] on variant line `l`: tag on the head of its branch (the
/// folder's working tree does not matter), then the version and the line frozen.
async fn release_variant(db: &Db, actor: &Actor, id: i64, l: &super::variants::Line, r: &NewRevision, tag: &str, dir: Option<std::path::PathBuf>) -> Result<Released> {
    let Some(dir) = dir.filter(|_| !r.ohne_tag) else {
        return freeze_variant(db, actor, id, l, r, None).await;
    };
    let commit = crate::gitrepo::branch_commit(&dir, &l.branch)
        .await
        .map_err(|e| conflict(e.to_string()))?
        .ok_or_else(|| conflict(format!("Den Zweig {} der Variante gibt es im Repository nicht", l.branch)))?;
    let p = crud::get(db, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    let mut msg = r.bezeichnung.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
        format!("{} – Version {} Rev. {} (Variante {})", p.text("bezeichnung").unwrap_or_default(), r.version.trim(), r.revision.trim(), l.name)
    });
    if let Some(b) = r.beschreibung.as_deref().filter(|s| !s.trim().is_empty()) {
        msg.push_str("\n\n");
        msg.push_str(b.trim());
    }
    msg.push_str(&format!("\n\nElageR: Projekt #{id}, Variante {}", l.name));
    if crate::gitrepo::tag_commit(&dir, tag).await?.is_some() {
        return Err(conflict(format!("Tag {tag} gibt es im Repository schon")));
    }
    // the variant's branch checked out in the folder: its working tree changes too
    if crate::gitrepo::checked_out_branch(&dir).await?.as_deref() == Some(l.branch.as_str()) {
        crate::kicadvars::ensure_closed(&dir).await?;
    }
    let moved = write_text_vars(actor, id, r, tag, &dir, Some(&l.branch), &commit).await?;
    let commit = moved.as_ref().map(|m| m.commit().to_string()).unwrap_or(commit);
    if let Err(e) = crate::gitrepo::create_tag_on(&dir, tag, &commit, &msg, &actor.user, &actor.computer).await {
        let note = undo_vars(&dir, &moved).await;
        return Err(conflict(format!("{e}{note}")));
    }
    match freeze_variant(db, actor, id, l, r, Some((tag, &commit))).await {
        Ok(rel) => Ok(rel),
        Err(e) => {
            if let Err(e2) = crate::gitrepo::delete_tag(&dir, tag).await {
                tracing::warn!("Tag {tag} nach Fehler nicht entfernt: {e2}");
            }
            undo_vars(&dir, &moved).await;
            Err(e)
        }
    }
}

/// Creates the git repository of a project folder (first commit with all files).
pub async fn init_repo(db: &Db, actor: &Actor, id: i64, dir: &std::path::Path) -> Result<String> {
    refuse_readonly(db)?;
    let p = super::projects::ensure_live(db, id).await?;
    let msg = format!("Ausgangsstand {} (ElagER, Projekt #{id})", p.text("bezeichnung").unwrap_or_default());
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
    let key = format!("{}-{}", &commit[..commit.len().min(16)], tag);
    build_snapshot(dir, &format!("refs/tags/{tag}"), &key, cache).await
}

/// Builds (once) the read-only copy of the files of git revision `rev` of the
/// repository `dir` below `cache/<key>/<folder name>` and returns that path.
/// `key` names one state for good (it contains the commit): a finished copy
/// is reused, never rebuilt.
pub(crate) async fn build_snapshot(dir: &std::path::Path, rev: &str, key: &str, cache: &std::path::Path) -> Result<std::path::PathBuf> {
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "projekt".into());
    let base = cache.join(key);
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
    let zip = crate::gitrepo::archive_rev_zip(dir, rev, &name).await.map_err(|e| conflict(e.to_string()))?;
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
pub(crate) fn remove_tree(p: &std::path::Path) -> std::io::Result<()> {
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
        let j = describe(row.clone(), None, Some(&dir)).await;
        assert_eq!((j["tag"].as_str(), j["tag_present"].as_bool(), j["tag_moved"].as_bool()), (Some("v1.0-A"), Some(true), Some(false)), "{j}");
        assert!(describe(row, None, None).await.get("tag_present").is_none());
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

    /// "storniert" on the version a line is frozen at moves the freeze back to
    /// the newest non-cancelled version of that line (main line and variant),
    /// else the line is unfrozen; status back from 4 moves nothing; tags stay.
    #[tokio::test]
    async fn cancel_moves_freeze_back() {
        let (_d, db, a) = setup().await;
        let pj = ins(&db, "projekt", data! {"bezeichnung" => "Pi"}).await;
        ins(&db, "projektpos", data! {"projekt_id" => pj, "symbol" => "R1", "wert" => "10k"}).await;
        let cancel = MetaChange { status: Some(STATUS_STORNIERT), ..Default::default() };
        let pv = |db: &Db| {
            let db = db.clone();
            async move { crud::get(&db, "projekt", pj).await.unwrap().unwrap().int("projektversion_id") }
        };
        let v1 = freeze(&db, &a, pj, &rev("1.0", "A"), Some(("v1.0-A", "c1"))).await.unwrap().version_id;
        unfreeze(&db, &a, pj).await.unwrap();
        let v2 = freeze(&db, &a, pj, &rev("1.1", "B"), Some(("v1.1-B", "c2"))).await.unwrap().version_id;
        unfreeze(&db, &a, pj).await.unwrap();
        let v3 = freeze(&db, &a, pj, &rev("1.2", "B"), Some(("v1.2-B", "c3"))).await.unwrap().version_id;

        // a variant line frozen at its own version, untouched by the main line
        let mut tx = db.begin("t").await.unwrap();
        tx.execute(
            "INSERT INTO elager_projektlinie (Projekt_ID, Projekt_GUID, Name, Name_Klein) \
             SELECT ID, NULLIF(TRIM(IDGUID), ''), 'RPI', 'rpi' FROM projekt WHERE ID = ?",
            &[Value::Int(pj)],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let line = super::super::variants::find(&db, pj, Some("RPI")).await.unwrap();
        let w1 = freeze_variant(&db, &a, pj, &line, &rev("1.0", "A"), Some(("v1.0-RPI-A", "d1"))).await.unwrap().version_id;
        unfreeze_variant(&db, &a, pj, "RPI").await.unwrap();
        let w2 = freeze_variant(&db, &a, pj, &line, &rev("1.1", "A"), None).await.unwrap().version_id;

        // a version the line is not frozen at: nothing moves
        update_meta(&db, &a, pj, v1, &cancel).await.unwrap();
        assert_eq!(pv(&db).await, Some(v3));
        update_meta(&db, &a, pj, v1, &MetaChange { status: Some(2), ..Default::default() }).await.unwrap();
        // existing data: frozen at a cancelled version is reported as such
        let mut tx = db.begin("t").await.unwrap();
        crud::update(&mut tx, "projektversion", v3, &data! {"status" => STATUS_STORNIERT}).await.unwrap();
        tx.commit().await.unwrap();
        let ov = overview(&db, pj, Ok(None)).await.unwrap();
        assert!(ov.frozen.as_ref().is_some_and(|f| f.version_id == v3 && f.cancelled), "{:?}", ov.frozen);
        assert!(ov.versions.iter().any(|v| v.row.int("id") == Some(v3) && v.cancelled));
        // cancelling it (again) repairs: back to 1.1 Rev. B, tag and commit stay
        let row = update_meta(&db, &a, pj, v3, &cancel).await.unwrap();
        assert_eq!(git_ref(&row), Some(("v1.2-B".into(), Some("c3".into()))));
        assert_eq!(pv(&db).await, Some(v2));
        let f = line_frozen(&db, pj, None).await.unwrap().unwrap();
        assert_eq!((f.version_id, f.label.as_str(), f.cancelled), (v2, "1.1 Rev. B", false));
        // the variant stays frozen at its own version
        assert_eq!(line_frozen(&db, pj, Some("RPI")).await.unwrap().map(|f| f.version_id), Some(w2));
        // status back from 4 moves nothing
        update_meta(&db, &a, pj, v3, &MetaChange { status: Some(2), ..Default::default() }).await.unwrap();
        assert_eq!(pv(&db).await, Some(v2));
        // v3 cancelled again (not frozen there: nothing moves), then v2: back to v1
        update_meta(&db, &a, pj, v3, &cancel).await.unwrap();
        update_meta(&db, &a, pj, v2, &cancel).await.unwrap();
        assert_eq!(pv(&db).await, Some(v1));
        // the last one: the main line is no longer frozen (EleLa copy of the project row)
        let copies = |db: &Db| {
            let db = db.clone();
            async move { db.scalar("SELECT COUNT(*) AS n FROM projekt WHERE ID_ID_Version = ?", &[Value::Int(pj)]).await.unwrap().as_i64().unwrap() }
        };
        let before = copies(&db).await;
        update_meta(&db, &a, pj, v1, &cancel).await.unwrap();
        assert_eq!(pv(&db).await, None);
        assert_eq!(copies(&db).await, before + 1);
        // the positions are untouched
        assert_eq!(current(&db, pj).await, ["R1=10k"]);
        // the variant: back to its older version, then unfrozen; the main line stays
        update_meta(&db, &a, pj, w2, &cancel).await.unwrap();
        assert_eq!(line_frozen(&db, pj, Some("RPI")).await.unwrap().map(|f| f.version_id), Some(w1));
        update_meta(&db, &a, pj, w1, &cancel).await.unwrap();
        assert!(line_frozen(&db, pj, Some("RPI")).await.unwrap().is_none());
        assert_eq!(pv(&db).await, None);
        let w1row = crud::get(&db, "projektversion", w1).await.unwrap().unwrap();
        assert_eq!(git_ref(&w1row), Some(("v1.0-RPI-A".into(), Some("d1".into()))));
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

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let o = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@x", "-c", "core.hooksPath=/dev/null"])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    /// A commit on branch `branch` of the server repository `dir` from a
    /// second clone (the folder's working tree stays on main).
    fn commit_on(dir: &std::path::Path, work: &std::path::Path, branch: &str, text: &str) -> String {
        if !work.exists() {
            git(dir.parent().unwrap(), &["clone", "-q", dir.to_str().unwrap(), work.to_str().unwrap()]);
        }
        git(work, &["fetch", "-q", "origin"]);
        git(work, &["checkout", "-q", "-B", branch, &format!("origin/{branch}")]);
        std::fs::write(work.join("Board.kicad_sch"), text).unwrap();
        git(work, &["commit", "-q", "-am", text]);
        git(work, &["push", "-q", "origin", &format!("HEAD:refs/heads/{branch}")]);
        git(work, &["rev-parse", "HEAD"])
    }

    const PRO: &str = "{\n  \"meta\": {\n    \"filename\": \"Board.kicad_pro\",\n    \"version\": 1\n  },\n  \"net_settings\": {\n    \"classes\": [\n      {\n        \"clearance\": 0.2,\n        \"track_width\": 0.25\n      }\n    ]\n  },\n  \"text_variables\": {\n    \"BOARD\": \"Mic\"\n  }\n}\n";

    fn pro_vars(text: &str) -> serde_json::Value {
        serde_json::from_str::<serde_json::Value>(text).unwrap()["text_variables"].clone()
    }

    /// KiCad text variables at a release: written and committed before the
    /// tag, refused while KiCad has the project open, nothing left when it fails.
    #[tokio::test]
    async fn release_writes_kicad_text_variables() {
        if !std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        let (d, db, a) = setup().await;
        let dir = d.path().join("Board");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("Board.kicad_pro"), PRO).unwrap();
        std::fs::write(dir.join("Board.kicad_pcb"), "(kicad_pcb (gr_text \"${ELAGER_TAG}\" (layer \"B.SilkS\")))").unwrap();
        std::fs::write(dir.join("sub").join("Panel.kicad_pro"), "{\n  \"meta\": {\n    \"version\": 1\n  }\n}\n").unwrap();
        let pj = ins(&db, "projekt", data! {"bezeichnung" => "Board"}).await;
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        let mut actor = a.clone();
        actor.computer = "pc".into();
        init_repo(&db, &actor, pj, &dir).await.unwrap();
        let first = git(&dir, &["rev-parse", "HEAD"]);

        // KiCad has the project open: refused, nothing written, tagged or frozen
        std::fs::write(dir.join("~Board.kicad_pro.lck"), "{}").unwrap();
        let e = release(&db, &actor, pj, &rev("1.0", "A"), Some(dir.clone())).await.unwrap_err();
        assert!(e.to_string().contains("Projekt in KiCad schließen, dann freigeben"), "{e}");
        assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::Conflict(_))), "409: {e}");
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]), first);
        assert_eq!(std::fs::read_to_string(dir.join("Board.kicad_pro")).unwrap(), PRO);
        assert!(crate::gitrepo::tag_commit(&dir, "v1.0-A").await.unwrap().is_none());
        assert!(list(&db, pj).await.unwrap().is_empty());
        std::fs::remove_file(dir.join("~Board.kicad_pro.lck")).unwrap();

        // a .kicad_pro that is no JSON: the release fails, nothing tagged or frozen
        std::fs::write(dir.join("sub").join("Panel.kicad_pro"), "{kaputt").unwrap();
        git(&dir, &["commit", "-q", "-am", "kaputt"]);
        let broken = git(&dir, &["rev-parse", "HEAD"]);
        let e = release(&db, &actor, pj, &rev("1.0", "A"), Some(dir.clone())).await.unwrap_err().to_string();
        assert!(e.contains("Textvariablen") && e.contains("Panel.kicad_pro"), "{e}");
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]), broken);
        assert!(crate::gitrepo::tag_commit(&dir, "v1.0-A").await.unwrap().is_none());
        assert!(list(&db, pj).await.unwrap().is_empty());
        let p = crud::get(&db, "projekt", pj).await.unwrap().unwrap();
        assert!(frozen(&db, &p).await.unwrap().is_none());
        std::fs::write(dir.join("sub").join("Panel.kicad_pro"), "{\n  \"meta\": {\n    \"version\": 1\n  }\n}\n").unwrap();
        git(&dir, &["commit", "-q", "-am", "heil"]);
        let base = git(&dir, &["rev-parse", "HEAD"]);

        // release: one commit with the variables, tagged; the folder follows
        let today = chrono::Local::now().date_naive().format("%Y-%m-%d").to_string();
        let r1 = release(&db, &actor, pj, &rev("1.0", "A"), Some(dir.clone())).await.unwrap();
        let tagged = crate::gitrepo::tag_commit(&dir, "v1.0-A").await.unwrap().unwrap();
        assert_eq!(r1.commit.as_deref(), Some(tagged.as_str()));
        assert_ne!(tagged, base);
        assert_eq!(git(&dir, &["rev-parse", "HEAD^"]), base, "one commit on top");
        assert_eq!(git(&dir, &["log", "-1", "--format=%s", "v1.0-A"]), "ElagER: Textvariablen für v1.0-A");
        assert_eq!(git(&dir, &["diff", "--name-only", &base, "v1.0-A"]), "Board.kicad_pro\nsub/Panel.kicad_pro");
        assert_eq!(git(&dir, &["status", "--porcelain"]), "", "folder clean");
        let tv = pro_vars(&git(&dir, &["show", "v1.0-A:Board.kicad_pro"]));
        let want = serde_json::json!({"BOARD": "Mic", "ELAGER_CODE": format!("EL-P{pj}"), "ELAGER_DATE": today, "ELAGER_REV": "A", "ELAGER_TAG": "v1.0-A", "ELAGER_VERSION": "1.0"});
        assert_eq!(tv, want);
        assert_eq!(pro_vars(&git(&dir, &["show", "v1.0-A:sub/Panel.kicad_pro"]))["ELAGER_TAG"], "v1.0-A");
        let on_disk = std::fs::read_to_string(dir.join("Board.kicad_pro")).unwrap();
        assert_eq!(pro_vars(&on_disk), want);
        // other keys byte for byte, the board untouched
        assert!(on_disk.starts_with(&PRO[..PRO.find("  \"text_variables\"").unwrap()]), "{on_disk}");
        assert!(std::fs::read_to_string(dir.join("Board.kicad_pcb")).unwrap().contains("${ELAGER_TAG}"));
        // unchanged values: no further commit
        let vars = crate::kicadvars::vars("1.0", "A", "v1.0-A", chrono::Local::now().date_naive(), pj);
        assert!(crate::kicadvars::commit(&dir, &tagged, &vars, "x", &("t".into(), "t@x".into())).await.unwrap().is_none());

        // next revision: only the changed values
        unfreeze(&db, &actor, pj).await.unwrap();
        let r2 = release(&db, &actor, pj, &rev("1.1", "B"), Some(dir.clone())).await.unwrap();
        let tv = pro_vars(&git(&dir, &["show", "v1.1-B:Board.kicad_pro"]));
        assert_eq!((tv["ELAGER_TAG"].as_str(), tv["ELAGER_VERSION"].as_str(), tv["ELAGER_REV"].as_str(), tv["BOARD"].as_str()), (Some("v1.1-B"), Some("1.1"), Some("B"), Some("Mic")));
        assert_eq!(r2.commit, crate::gitrepo::tag_commit(&dir, "v1.1-B").await.unwrap());
        let diff = git(&dir, &["diff", "v1.0-A", "v1.1-B", "--", "Board.kicad_pro"]);
        assert_eq!(diff.lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")).count(), 3, "{diff}");

        // rollback of the commit (as after a failed database step)
        let head = git(&dir, &["rev-parse", "HEAD"]);
        unfreeze(&db, &actor, pj).await.unwrap();
        let vars = crate::kicadvars::vars("2.0", "A", "v2.0-A", chrono::Local::now().date_naive(), pj);
        let (new, _) = crate::kicadvars::commit(&dir, &head, &vars, "x", &("t".into(), "t@x".into())).await.unwrap().unwrap();
        let m = crate::kicadvars::advance(&dir, None, &head, &new).await.unwrap();
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]), new);
        assert!(crate::kicadvars::undo(&dir, &m).await.is_none());
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]), head);
        assert_eq!(git(&dir, &["status", "--porcelain"]), "");
        assert_eq!(pro_vars(&std::fs::read_to_string(dir.join("Board.kicad_pro")).unwrap())["ELAGER_TAG"], "v1.1-B");
    }

    /// A variant line gets its own values on its branch; the folder (main) stays.
    #[tokio::test]
    async fn variant_release_writes_text_variables_on_its_branch() {
        if !std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        use super::super::variants::{self, NewVariant};
        let (d, db, a) = setup().await;
        let dir = d.path().join("Board");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("Board.kicad_pro"), PRO).unwrap();
        std::fs::write(dir.join("Board.kicad_sch"), "rev A").unwrap();
        let pj = ins(&db, "projekt", data! {"bezeichnung" => "Board"}).await;
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        let mut actor = a.clone();
        actor.computer = "pc".into();
        init_repo(&db, &actor, pj, &dir).await.unwrap();
        let main_head = git(&dir, &["rev-parse", "HEAD"]);
        let nv = NewVariant { name: "RPI".into(), base: Some("main".into()), display_name: None };
        variants::create(&db, &actor, pj, &dir, &nv).await.unwrap();
        let work = d.path().join("work");
        let head = commit_on(&dir, &work, "variante/RPI", "RPI 1");
        // KiCad lock files in the folder belong to the main line's working tree
        std::fs::write(dir.join("~Board.kicad_pro.lck"), "{}").unwrap();
        let r = NewRevision { variante: Some("RPI".into()), ..rev("1.0", "A") };
        let rel = release(&db, &actor, pj, &r, Some(dir.clone())).await.unwrap();
        let tagged = crate::gitrepo::tag_commit(&dir, "v1.0-RPI-A").await.unwrap().unwrap();
        assert_eq!(rel.commit.as_deref(), Some(tagged.as_str()));
        assert_eq!(crate::gitrepo::branch_commit(&dir, "variante/RPI").await.unwrap(), Some(tagged.clone()));
        assert_eq!(git(&dir, &["rev-parse", &format!("{tagged}^")]), head);
        let tv = pro_vars(&git(&dir, &["show", "v1.0-RPI-A:Board.kicad_pro"]));
        assert_eq!((tv["ELAGER_TAG"].as_str(), tv["ELAGER_REV"].as_str(), tv["ELAGER_CODE"].as_str()), (Some("v1.0-RPI-A"), Some("A"), Some(format!("EL-P{pj}").as_str())));
        // the folder stays on main, untouched
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]), main_head);
        assert_eq!(std::fs::read_to_string(dir.join("Board.kicad_pro")).unwrap(), PRO);
        // rollback of a branch move
        let vars = crate::kicadvars::vars("2.0", "A", "v2.0-RPI-A", chrono::Local::now().date_naive(), pj);
        let (new, _) = crate::kicadvars::commit(&dir, &tagged, &vars, "x", &("t".into(), "t@x".into())).await.unwrap().unwrap();
        let m = crate::kicadvars::advance(&dir, Some("variante/RPI"), &tagged, &new).await.unwrap();
        assert_eq!(crate::gitrepo::branch_commit(&dir, "variante/RPI").await.unwrap().as_deref(), Some(new.as_str()));
        assert!(crate::kicadvars::undo(&dir, &m).await.is_none());
        assert_eq!(crate::gitrepo::branch_commit(&dir, "variante/RPI").await.unwrap(), Some(tagged));
    }

    /// Variants: a branch from a tag, releases per line with their own tags,
    /// revision letters and frozen state; the main line keeps its behaviour.
    #[tokio::test]
    async fn variants_release_per_line() {
        if !std::process::Command::new("git").arg("--version").output().is_ok_and(|o| o.status.success()) {
            return;
        }
        use super::super::variants::{self, NewVariant};
        let (d, db, a) = setup().await;
        let dir = d.path().join("Board");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("Board.kicad_sch"), "rev A").unwrap();
        let pj = ins(&db, "projekt", data! {"bezeichnung" => "Board"}).await;
        ins(&db, "projektpos", data! {"projekt_id" => pj, "symbol" => "R1", "wert" => "10k"}).await;
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        let mut actor = a.clone();
        actor.computer = "pc".into();
        init_repo(&db, &actor, pj, &dir).await.unwrap();
        // main line as before: v1.0-A, project frozen
        let m1 = release(&db, &actor, pj, &rev("1.0", "A"), Some(dir.clone())).await.unwrap();
        assert_eq!(m1.tag.as_deref(), Some("v1.0-A"));
        assert_eq!(m1.positionen, 1);
        let tag_a = crate::gitrepo::tag_commit(&dir, "v1.0-A").await.unwrap().unwrap();
        // main moves on in the folder
        std::fs::write(dir.join("Board.kicad_sch"), "rev B").unwrap();
        git(&dir, &["commit", "-q", "-am", "B"]);

        // RPI from the tag v1.0-A: only a branch, nothing copied
        let nv = |name: &str, base: Option<&str>| NewVariant { name: name.into(), base: base.map(String::from), display_name: None };
        let rpi = variants::create(&db, &actor, pj, &dir, &nv("RPI", Some("v1.0-A"))).await.unwrap();
        assert_eq!((rpi.name.as_str(), rpi.branch.as_str(), rpi.base_commit.as_deref()), ("RPI", "variante/RPI", Some(tag_a.as_str())));
        assert_eq!(crate::gitrepo::branch_commit(&dir, "variante/RPI").await.unwrap(), Some(tag_a.clone()));
        assert_eq!(git(&dir, &["symbolic-ref", "--short", "HEAD"]), "main", "the folder stays on main");
        assert_eq!(std::fs::read_to_string(dir.join("Board.kicad_sch")).unwrap(), "rev B");
        // names: unique without case, never main, unknown bases refused
        for (n, base, want) in [("rpi", None, "schon"), ("main", None, "Hauptlinie"), ("a b", None, "Buchstaben"), ("X", Some("v9.9-Z"), "weder")] {
            let e = variants::create(&db, &actor, pj, &dir, &nv(n, base)).await.unwrap_err().to_string();
            assert!(e.contains(want), "{n}: {e}");
        }
        // a variant from the head of another line
        let bpi2 = variants::create(&db, &actor, pj, &dir, &nv("BPI-2", Some("main"))).await.unwrap();
        assert_eq!(bpi2.base_commit, crate::gitrepo::branch_commit(&dir, "main").await.unwrap());
        let shown = variants::set_display_name(&db, &actor, pj, None, Some("BPI")).await.unwrap();
        assert!(shown.main && shown.display_name.as_deref() == Some("BPI"));
        let names: Vec<String> = variants::list(&db, pj).await.unwrap().into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["main", "BPI-2", "RPI"]);

        // work on RPI, release it: own tag on its head, only RPI frozen
        let work = d.path().join("work");
        let head = commit_on(&dir, &work, "variante/RPI", "RPI 1");
        let mut r = rev("1.0", "A");
        r.variante = Some("rpi".into());
        assert_eq!(prepare(&db, pj, &r).await.unwrap(), "v1.0-RPI-A");
        let v1 = release(&db, &actor, pj, &r, Some(dir.clone())).await.unwrap();
        assert_eq!((v1.tag.as_deref(), v1.commit.as_deref(), v1.positionen), (Some("v1.0-RPI-A"), Some(head.as_str()), 0));
        assert_eq!(crate::gitrepo::tag_commit(&dir, "v1.0-RPI-A").await.unwrap(), Some(head.clone()));
        assert_eq!(variants::line_of_version(&db, v1.version_id).await.unwrap().as_deref(), Some("RPI"));
        let p = crud::get(&db, "projekt", pj).await.unwrap().unwrap();
        assert_eq!(p.int("projektversion_id"), Some(m1.version_id), "main stays frozen at its own version");
        // RPI frozen: no second release; BPI-2 is not
        let e = prepare(&db, pj, &NewRevision { variante: Some("RPI".into()), ..rev("1.0", "B") }).await.unwrap_err().to_string();
        assert!(e.contains("Variante RPI") && e.contains("eingefroren"), "{e}");
        assert_eq!(prepare(&db, pj, &NewRevision { variante: Some("BPI-2".into()), ..rev("1.0", "A") }).await.unwrap(), "v1.0-BPI-2-A");
        // a variant version has no BOM of its own
        assert!(positions_at(&db, pj, v1.version_id).await.unwrap_err().to_string().contains("Variante RPI"));
        assert_eq!(syms(&positions_at(&db, pj, m1.version_id).await.unwrap()), ["R1=10k"]);

        // the overview: lines with heads and frozen state, versions with their line
        let ov = overview(&db, pj, Ok(Some(dir.clone()))).await.unwrap();
        let lines: Vec<(String, Option<i64>)> = ov.lines.iter().map(|l| (l.line.name.clone(), l.frozen.as_ref().map(|f| f.version_id))).collect();
        assert_eq!(lines, [("main".into(), Some(m1.version_id)), ("BPI-2".into(), None), ("RPI".into(), Some(v1.version_id))]);
        assert_eq!(ov.lines[2].head.as_deref(), Some(head.as_str()));
        assert_eq!(ov.lines[0].line.display_name.as_deref(), Some("BPI"));
        let vs: Vec<(String, String, Option<String>, bool)> = ov.versions.iter().map(|v| (v.line.clone(), v.label.clone(), v.tag.clone(), v.tag_present)).collect();
        assert_eq!(vs, [("RPI".into(), "RPI 1.0 Rev. A".into(), Some("v1.0-RPI-A".into()), true), ("main".into(), "1.0 Rev. A".into(), Some("v1.0-A".into()), true)]);
        assert!(ov.foreign_tags.is_empty(), "{:?}", ov.foreign_tags);
        let row = crud::get(&db, "projektversion", v1.version_id).await.unwrap().unwrap();
        let j = describe(row, Some("RPI".into()), Some(&dir)).await;
        assert_eq!((j["line"].as_str(), j["tag"].as_str(), j["tag_present"].as_bool()), (Some("RPI"), Some("v1.0-RPI-A"), Some(true)), "{j}");

        // "Neue Revision beginnen" on RPI only, then Rev. B there
        assert_eq!(unfreeze_variant(&db, &actor, pj, "RPI").await.unwrap(), v1.version_id);
        assert!(unfreeze_variant(&db, &actor, pj, "RPI").await.is_err());
        let head2 = commit_on(&dir, &work, "variante/RPI", "RPI 2");
        let v2 = release(&db, &actor, pj, &NewRevision { variante: Some("RPI".into()), ..rev("1.0", "B") }, Some(dir.clone())).await.unwrap();
        assert_eq!((v2.tag.as_deref(), v2.commit.as_deref()), (Some("v1.0-RPI-B"), Some(head2.as_str())));
        // revisions count per line: main may release 1.0 B, RPI not 1.0 A again
        unfreeze(&db, &actor, pj).await.unwrap();
        let m2 = release(&db, &actor, pj, &rev("1.0", "B"), Some(dir.clone())).await.unwrap();
        assert_eq!(m2.tag.as_deref(), Some("v1.0-B"));
        unfreeze_variant(&db, &actor, pj, "RPI").await.unwrap();
        let e = prepare(&db, pj, &NewRevision { variante: Some("RPI".into()), ..rev("1.0", "A") }).await.unwrap_err().to_string();
        assert!(e.contains("Variante RPI") && e.contains("schon"), "{e}");
        assert!(prepare(&db, pj, &NewRevision { variante: Some("Gibts".into()), ..rev("2.0", "A") }).await.unwrap_err().to_string().contains("Gibts"));

        // delete: refused with versions; a fresh variant goes, its head is kept
        let fa = crate::files::FileAccess::default();
        assert!(variants::delete(&db, &fa, &actor, pj, Some(&dir), "RPI").await.unwrap_err().to_string().contains("Revision"));
        assert!(variants::delete(&db, &fa, &actor, pj, Some(&dir), "main").await.is_err());
        let gone = variants::delete(&db, &fa, &actor, pj, Some(&dir), "bpi-2").await.unwrap();
        let kept = gone.kept_as.unwrap();
        assert!(kept.starts_with("refs/elager/varianten-geloescht/BPI-2-"), "{kept}");
        assert_eq!(git(&dir, &["rev-parse", &kept]), gone.head.unwrap());
        assert_eq!(crate::gitrepo::branch_commit(&dir, "variante/BPI-2").await.unwrap(), None);
        assert_eq!(variants::list(&db, pj).await.unwrap().len(), 2);
        // the name is free again
        variants::create(&db, &actor, pj, &dir, &nv("BPI-2", Some("v1.0-B"))).await.unwrap();
        // plain statements on the test database
        async fn exec(db: &Db, sql: &str, params: &[Value]) -> Result<()> {
            let mut tx = db.begin("t").await?;
            tx.execute(sql, params).await?;
            tx.commit().await
        }
        // deleting twice within one second keeps both heads (milliseconds in the ref)
        let g2 = variants::delete(&db, &fa, &actor, pj, Some(&dir), "BPI-2").await.unwrap();
        variants::create(&db, &actor, pj, &dir, &nv("BPI-2", Some("v1.0-A"))).await.unwrap();
        let g3 = variants::delete(&db, &fa, &actor, pj, Some(&dir), "BPI-2").await.unwrap();
        assert_ne!(g2.kept_as, g3.kept_as);
        assert_eq!(git(&dir, &["rev-parse", g3.kept_as.as_deref().unwrap()]), tag_a);

        // a project with a folder whose repository is not reachable: nothing is deleted
        variants::create(&db, &actor, pj, &dir, &nv("BPI-3", None)).await.unwrap();
        exec(&db, "UPDATE projekt SET Handbuch = ? WHERE ID = ?", &[Value::Text("/weg/Board".into()), Value::Int(pj)]).await.unwrap();
        let e = variants::delete(&db, &fa, &actor, pj, None, "BPI-3").await.unwrap_err().to_string();
        assert!(e.contains("nicht erreichbar"), "{e}");
        let e = variants::delete(&db, &fa, &actor, pj, Some(&d.path().join("ohne-git")), "BPI-3").await.unwrap_err().to_string();
        assert!(e.contains("nicht erreichbar"), "{e}");
        assert!(crate::gitrepo::branch_commit(&dir, "variante/BPI-3").await.unwrap().is_some());
        exec(&db, "UPDATE projekt SET Handbuch = NULL WHERE ID = ?", &[Value::Int(pj)]).await.unwrap();
        variants::delete(&db, &fa, &actor, pj, Some(&dir), "BPI-3").await.unwrap();

        // versions deleted meanwhile (Geloescht) no longer keep a variant
        exec(&db, 
            "UPDATE projektversion SET Geloescht = 1 WHERE ID IN (SELECT ProjektVersion_ID FROM elager_projektversion_linie WHERE Projekt_ID = ?)",
            &[Value::Int(pj)],
        )
        .await
        .unwrap();
        for t in ["v1.0-RPI-A", "v1.0-RPI-B"] {
            git(&dir, &["tag", "-d", t]);
        }
        variants::delete(&db, &fa, &actor, pj, Some(&dir), "RPI").await.unwrap();
        assert_eq!(db.scalar("SELECT COUNT(*) AS n FROM elager_projektversion_linie WHERE Projekt_ID = ?", &[Value::Int(pj)]).await.unwrap().as_i64(), Some(0));

        // rows of a former project with the same ID but another GUID: never
        // shown, and they do not block the name (removed on create)
        exec(&db, 
            "INSERT INTO elager_projektlinie (Projekt_ID, Projekt_GUID, Name, Name_Klein) VALUES (?, '{ALT}', 'Alt', 'alt')",
            &[Value::Int(pj)],
        )
        .await
        .unwrap();
        assert!(!variants::list(&db, pj).await.unwrap().iter().any(|l| l.name == "Alt"));
        let alt = variants::create(&db, &actor, pj, &dir, &nv("ALT", None)).await.unwrap();
        assert_eq!(alt.name, "ALT");
        assert_eq!(db.scalar("SELECT COUNT(*) AS n FROM elager_projektlinie WHERE Projekt_GUID = '{ALT}'", &[]).await.unwrap().as_i64(), Some(0));
        // a version mapped to a stale line counts as main
        exec(&db, "INSERT INTO elager_projektlinie (Projekt_ID, Projekt_GUID, Name, Name_Klein) VALUES (?, '{ALT}', 'Alt2', 'alt2')", &[Value::Int(pj)]).await.unwrap();
        let stale = db.scalar("SELECT ID FROM elager_projektlinie WHERE Name_Klein = 'alt2'", &[]).await.unwrap().as_i64().unwrap();
        exec(&db, "INSERT INTO elager_projektversion_linie (ProjektVersion_ID, Linie_ID, Projekt_ID) VALUES (?, ?, ?)", &[Value::Int(m1.version_id), Value::Int(stale), Value::Int(pj)])
            .await
            .unwrap();
        assert_eq!(variants::line_of_version(&db, m1.version_id).await.unwrap(), None);
        assert!(variants::version_lines(&db, pj).await.unwrap().is_empty());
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
