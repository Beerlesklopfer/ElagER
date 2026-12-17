// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Variants of a KiCad project: git branches that live side by side in the
//! project's repository (extension v28).
//!
//! - **Lines:** the main line is the branch checked out in the project folder
//!   (`main`), with the tags `v<Version>-<Rev>`, EleLa's frozen state
//!   (`projekt.ProjektVersion_ID`) and the folder lock – all as before. It may
//!   get a display name ("BPI"), kept in a row named `main`. A **variant** has a
//!   name (`RPI`: letters, digits, `-`, `_`, 1–32 characters, starting with a
//!   letter or digit, not `main`, unique per project without regard to case), the
//!   branch `variante/<Name>` and the tags `v<Version>-<Name>-<Rev>`
//!   (`v1.0-RPI-A`); its revisions count on their own.
//! - **Storage:** `elager_projektlinie` (one row per variant, plus `main` for its
//!   display name) and `elager_projektversion_linie` (the line of a
//!   `projektversion` row; none: main line). EleLa's tables get no column.
//! - **Creating** a variant only creates its branch on the server's repository,
//!   from a tag (`v1.0-A`) or from the head of a line; nothing is copied. The
//!   folder's working tree stays on the main line: a variant lives in the
//!   repository only and is edited in checkouts (`elager-cli`).
//! - **Frozen per line:** a variant release tags the variant's head, records a
//!   `projektversion` row and freezes only that variant
//!   (`elager_projektlinie.ProjektVersion_ID`); EleLa's frozen state of the
//!   project and the BOM positions stay as they are (the BOM in the database is
//!   the main line's; a variant has its own BOM, [`super::linebom`]).
//! - **Deleting** a variant is refused while it has versions or tags or a lock.
//!   Its branch is not destroyed: the head moves to
//!   `refs/elager/varianten-geloescht/<Name>-<time>` (never served, kept by
//!   `git gc`), so no commit is lost and the name can be used again.

use super::{conflict, invalid, not_found, Actor};
use crate::db::{Db, Row, RowExt, Tx, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

pub const TABLE: &str = "elager_projektlinie";
pub const VERSION_TABLE: &str = "elager_projektversion_linie";
/// Extension version that brings the tables.
pub const MIN_DDL_VERSION: i64 = 28;
/// Name of the main line.
pub const MAIN: &str = "main";
/// Branch prefix of a variant.
pub const BRANCH_PREFIX: &str = "variante/";
/// Where the head of a deleted variant is kept.
pub const RETIRED_PREFIX: &str = "refs/elager/varianten-geloescht/";
const MAX_NAME: usize = 32;
const MAX_DISPLAY: usize = 50;

/// Whether the tables exist (extension v28).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.elager_ddl_version.is_some_and(|v| v >= MIN_DDL_VERSION) && schema.has_table(TABLE) && schema.has_table(VERSION_TABLE)
}

fn unavailable() -> anyhow::Error {
    conflict(format!("Projektvarianten brauchen die ElageR-Erweiterung v{MIN_DDL_VERSION} – ElageR einmal mit beschreibbarer Datenbank starten"))
}

/// The main line: no name, empty or `main` (any case).
pub fn is_main(name: Option<&str>) -> bool {
    name.map(str::trim).is_none_or(|n| n.is_empty() || n.eq_ignore_ascii_case(MAIN))
}

/// Windows device names (`CON`, `NUL`, `COM1` …, any case): the name becomes
/// part of folder names on workstations (`<id>@<Name>`, rescued copies), so
/// they are refused on every system.
pub fn reserved_device_name(n: &str) -> bool {
    let u = n.to_ascii_uppercase();
    matches!(u.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((u.starts_with("COM") || u.starts_with("LPT")) && u.len() == 4 && matches!(u.as_bytes()[3], b'1'..=b'9'))
}

/// Checks a new variant name: ASCII letters, digits, `-`, `_`, 1–32
/// characters, starting with a letter or digit, not `main`, no Windows
/// device name.
pub fn check_name(raw: &str) -> Result<String> {
    let n = raw.trim();
    if n.is_empty() {
        return Err(invalid("Name der Variante fehlt"));
    }
    if n.chars().count() > MAX_NAME {
        return Err(invalid(format!("Name der Variante: höchstens {MAX_NAME} Zeichen")));
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(invalid(format!("Name der Variante „{n}“: nur Buchstaben (ohne Umlaute), Ziffern, - und _")));
    }
    if !n.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return Err(invalid(format!("Name der Variante „{n}“ muss mit einem Buchstaben oder einer Ziffer beginnen")));
    }
    if n.eq_ignore_ascii_case(MAIN) {
        return Err(invalid("„main“ ist die Hauptlinie und kein Variantenname"));
    }
    if reserved_device_name(n) {
        return Err(invalid(format!("„{n}“ ist unter Windows ein Gerätename und als Variantenname nicht erlaubt")));
    }
    Ok(n.to_string())
}

/// Git branch of variant `name`.
pub fn branch(name: &str) -> String {
    format!("{BRANCH_PREFIX}{name}")
}

/// Tag of a revision: `v<Version>-<Rev>` on the main line,
/// `v<Version>-<Name>-<Rev>` on a variant.
pub fn tag_name(version: &str, revision: &str, variant: Option<&str>) -> Result<String> {
    let t = crate::gitrepo::tag_name(version, revision)?;
    match variant.filter(|v| !is_main(Some(v))) {
        None => Ok(t),
        Some(v) => {
            // version and revision never contain '-' (gitrepo::tag_name)
            let (ver, rev) = t.split_once('-').ok_or_else(|| invalid(format!("Tag {t} unerwartet")))?;
            Ok(format!("{ver}-{v}-{rev}"))
        }
    }
}

/// Splits a revision tag into version, variant (None: main line) and revision:
/// `v1.0-A` → ("1.0", None, "A"), `v1.0-RPI-2-A` → ("1.0", Some("RPI-2"), "A").
pub fn parse_tag(tag: &str) -> Option<(String, Option<String>, String)> {
    let rest = tag.strip_prefix('v')?;
    let (ver, tail) = rest.split_once('-')?;
    match tail.rsplit_once('-') {
        None => Some((ver.into(), None, tail.into())),
        Some((var, rev)) if !var.is_empty() && !rev.is_empty() => Some((ver.into(), Some(var.into()), rev.into())),
        _ => None,
    }
}

/// A line of a project as the API shows it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Line {
    /// Row in `elager_projektlinie` (None: main line without display name).
    pub id: Option<i64>,
    /// `main` or the variant's name.
    pub name: String,
    pub main: bool,
    pub display_name: Option<String>,
    /// Git branch: `variante/<Name>`; for the main line the folder's branch
    /// (filled in by the caller when known, else `main`).
    pub branch: String,
    /// What the variant was created from (a tag or a line) and its commit.
    pub base: Option<String>,
    pub base_commit: Option<String>,
    /// Version the variant is frozen at (main line: see `projekt.ProjektVersion_ID`).
    pub frozen_version_id: Option<i64>,
    pub created_by: Option<String>,
    pub created_at: Option<String>,
}

impl Line {
    fn main_line(id: Option<i64>, display_name: Option<String>) -> Line {
        Line {
            id,
            name: MAIN.into(),
            main: true,
            display_name,
            branch: MAIN.into(),
            base: None,
            base_commit: None,
            frozen_version_id: None,
            created_by: None,
            created_at: None,
        }
    }

    /// Variant name (None: main line).
    pub fn variant(&self) -> Option<&str> {
        (!self.main).then_some(self.name.as_str())
    }
}

fn stamp(r: &Row, col: &str) -> Option<String> {
    match r.get(col) {
        Some(Value::DateTime(d)) => Some(d.format("%Y-%m-%d %H:%M:%S").to_string()),
        Some(Value::Null) | Some(Value::NullOf(_)) | None => None,
        Some(v) => v.to_text().map(|s| s.chars().take(19).collect::<String>().replace('T', " ")),
    }
}

fn from_row(r: &Row) -> Line {
    let name = r.text("name").unwrap_or_default();
    let opt = |c: &str| r.text(c).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if name.eq_ignore_ascii_case(MAIN) {
        return Line::main_line(r.int("id"), opt("anzeigename"));
    }
    Line {
        id: r.int("id"),
        branch: branch(&name),
        name,
        main: false,
        display_name: opt("anzeigename"),
        base: opt("basis"),
        base_commit: opt("basis_commit"),
        frozen_version_id: r.int("projektversion_id"),
        created_by: opt("erstellt_von"),
        created_at: stamp(r, "erstellt_am"),
    }
}

fn guid(p: &Row) -> String {
    p.text("idguid").map(|g| g.trim().to_string()).unwrap_or_default()
}

/// The original project `id` (not an older version row, not in the trash).
pub async fn project(db: &Db, id: i64) -> Result<Row> {
    let p = super::projects::ensure_live(db, id).await?;
    if let Some(orig) = p.int("id_id_version").filter(|o| *o > 0) {
        return Err(conflict(format!("Projekt #{id} ist ein älterer Versionsstand – Varianten gehören zu Projekt #{orig}")));
    }
    Ok(p)
}

/// Join condition: line `l` belongs to the project row with its ID *and* its
/// GUID (a re-used EleLa ID inherits no variants).
const SAME_PROJECT: &str = "JOIN projekt pj ON pj.ID = l.Projekt_ID AND COALESCE(TRIM(pj.IDGUID), '') = COALESCE(l.Projekt_GUID, '')";

/// Removes the rows a former project with the same ID but another GUID left
/// behind: they are never shown, but would block names in the unique index.
async fn purge_stale(tx: &mut Tx, id: i64, guid: &str) -> Result<()> {
    let args = [Value::Int(id), Value::Text(guid.to_string())];
    let ids: Vec<i64> = tx
        .query("SELECT ID FROM elager_projektlinie WHERE Projekt_ID = ? AND COALESCE(Projekt_GUID, '') <> ?", &args)
        .await?
        .iter()
        .filter_map(|r| r.int("id"))
        .collect();
    for row in &ids {
        super::linebom::remove_line(tx, *row).await?;
        tx.execute("DELETE FROM elager_projektversion_linie WHERE Linie_ID = ?", &[Value::Int(*row)]).await?;
        tx.execute("DELETE FROM elager_projektlinie WHERE ID = ?", &[Value::Int(*row)]).await?;
    }
    if !ids.is_empty() {
        tracing::warn!("Projekt #{id}: {} Linie(n) eines früheren Projekts mit derselben ID entfernt", ids.len());
    }
    Ok(())
}

/// A unique index refused the row (someone created it meanwhile): a conflict
/// with `msg`, other errors unchanged.
fn unique_violation(e: anyhow::Error, msg: impl Into<String>) -> anyhow::Error {
    let hit = e.chain().any(|c| match c.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::Database(d)) => d.kind() == sqlx::error::ErrorKind::UniqueViolation,
        _ => false,
    });
    if hit { conflict(msg.into()) } else { e }
}

const ROWS: &str = "SELECT * FROM elager_projektlinie WHERE Projekt_ID = ? AND COALESCE(Projekt_GUID, '') = ? ORDER BY Name_Klein";

async fn rows(db: &Db, p: &Row) -> Result<Vec<Line>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let id = p.int("id").unwrap_or(0);
    Ok(db.query(ROWS, &[Value::Int(id), Value::Text(guid(p))]).await?.iter().map(from_row).collect())
}

/// The lines of project `id`: the main line first, then the variants by name.
pub async fn list(db: &Db, id: i64) -> Result<Vec<Line>> {
    let p = project(db, id).await?;
    let all = rows(db, &p).await?;
    let main = all.iter().find(|l| l.main).cloned().unwrap_or_else(|| Line::main_line(None, None));
    let mut out = vec![main];
    out.extend(all.into_iter().filter(|l| !l.main));
    Ok(out)
}

/// The line named `name` of project `id` (main for None/empty/`main`), its
/// name found without regard to case.
pub async fn find(db: &Db, id: i64, name: Option<&str>) -> Result<Line> {
    let lines = list(db, id).await?;
    if is_main(name) {
        return Ok(lines.into_iter().next().unwrap_or_else(|| Line::main_line(None, None)));
    }
    let n = name.unwrap_or_default().trim();
    lines
        .into_iter()
        .find(|l| !l.main && l.name.eq_ignore_ascii_case(n))
        .ok_or_else(|| not_found(format!("Variante „{n}“ gibt es bei Projekt #{id} nicht")))
}

/// The variant `name` (None for the main line).
pub async fn variant(db: &Db, id: i64, name: Option<&str>) -> Result<Option<Line>> {
    if is_main(name) {
        return Ok(None);
    }
    find(db, id, name).await.map(Some)
}

/// Variant name of each version of project `id` that belongs to a variant.
pub async fn version_lines(db: &Db, id: i64) -> Result<HashMap<i64, String>> {
    if !available(&*db.schema().await) {
        return Ok(HashMap::new());
    }
    let rows = db
        .query(
            &format!(
                "SELECT vl.ProjektVersion_ID AS vid, l.Name AS name FROM elager_projektversion_linie vl \
                 JOIN elager_projektlinie l ON l.ID = vl.Linie_ID {SAME_PROJECT} WHERE vl.Projekt_ID = ?"
            ),
            &[Value::Int(id)],
        )
        .await?;
    Ok(rows.iter().filter_map(|r| Some((r.int("vid")?, r.text("name")?))).collect())
}

/// Variant of version `vid` (None: main line).
pub async fn line_of_version(db: &Db, vid: i64) -> Result<Option<String>> {
    if !available(&*db.schema().await) {
        return Ok(None);
    }
    Ok(db
        .query_one(
            &format!(
                "SELECT l.Name AS name FROM elager_projektversion_linie vl JOIN elager_projektlinie l ON l.ID = vl.Linie_ID {SAME_PROJECT} \
                 JOIN projektversion pv ON pv.ID = vl.ProjektVersion_ID AND pv.Projekt_ID = l.Projekt_ID WHERE vl.ProjektVersion_ID = ?"
            ),
            &[Value::Int(vid)],
        )
        .await?
        .and_then(|r| r.text("name")))
}

/// Records that version `vid` belongs to the variant with row `line_id`.
pub async fn record_version(tx: &mut Tx, vid: i64, line_id: i64, project_id: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO elager_projektversion_linie (ProjektVersion_ID, Linie_ID, Projekt_ID) VALUES (?, ?, ?)",
        &[Value::Int(vid), Value::Int(line_id), Value::Int(project_id)],
    )
    .await?;
    Ok(())
}

/// Sets (Some) or clears (None) the frozen version of the variant row `line_id`.
pub async fn set_frozen(tx: &mut Tx, line_id: i64, vid: Option<i64>) -> Result<()> {
    tx.execute(
        "UPDATE elager_projektlinie SET ProjektVersion_ID = ?, AendDatum = ? WHERE ID = ?",
        &[vid.map(Value::Int).unwrap_or(Value::NullOf(crate::db::ColKind::Int)), Value::DateTime(crate::db::value::now()), Value::Int(line_id)],
    )
    .await?;
    Ok(())
}

/// Locks the variant row `line_id` and returns it.
pub async fn lock(tx: &mut Tx, line_id: i64) -> Result<Line> {
    let r = crate::db::crud::lock_row(tx, TABLE, line_id).await?.ok_or_else(|| not_found("Die Variante gibt es nicht mehr"))?;
    Ok(from_row(&r))
}

/// One line of text: trimmed, no control or format characters.
fn display_name(raw: Option<&str>) -> Result<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None) };
    if s.chars().any(super::address_emails::forbidden_char) {
        return Err(invalid("Anzeigename: keine Zeilenumbrüche, Steuer- oder Formatzeichen erlaubt"));
    }
    if s.chars().count() > MAX_DISPLAY {
        return Err(invalid(format!("Anzeigename: höchstens {MAX_DISPLAY} Zeichen")));
    }
    Ok(Some(s.to_string()))
}

fn refuse_readonly(db: &Db) -> Result<()> {
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet – keine Varianten"));
    }
    Ok(())
}

/// Input of [`create`].
#[derive(Debug, Default, Deserialize)]
pub struct NewVariant {
    /// Name of the variant (`RPI`).
    pub name: String,
    /// Starting point: a revision tag (`v1.0-A`) or a line (`main`, a variant
    /// name); default `main` (its head).
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub display_name: Option<String>,
}

/// Commit of the head of line `l` in repository `dir`.
pub async fn head(dir: &Path, l: &Line) -> Result<Option<String>> {
    if l.main {
        let b = crate::gitrepo::checked_out_branch(dir).await?.unwrap_or_else(|| MAIN.into());
        return crate::gitrepo::branch_commit(dir, &b).await;
    }
    crate::gitrepo::branch_commit(dir, &l.branch).await
}

/// Creates variant `nv.name` of project `id` whose repository is `dir`: its
/// branch from a tag or a line head, then its row.
pub async fn create(db: &Db, actor: &Actor, id: i64, dir: &Path, nv: &NewVariant) -> Result<Line> {
    refuse_readonly(db)?;
    if !available(&*db.schema().await) {
        return Err(unavailable());
    }
    let p = project(db, id).await?;
    let name = check_name(&nv.name)?;
    let shown = display_name(nv.display_name.as_deref())?;
    let lines = list(db, id).await?;
    if let Some(l) = lines.iter().find(|l| !l.main && l.name.eq_ignore_ascii_case(&name)) {
        return Err(conflict(format!("Die Variante „{}“ gibt es bei diesem Projekt schon", l.name)));
    }
    let base = nv.base.as_deref().map(str::trim).filter(|b| !b.is_empty()).unwrap_or(MAIN).to_string();
    // a revision tag of the repository, else the head of a line
    let tag = if base.starts_with('v') { crate::gitrepo::tag_commit(dir, &base).await.map_err(|e| conflict(e.to_string()))? } else { None };
    let commit = match tag {
        Some(c) => c,
        None => {
            let l = lines
                .iter()
                .find(|l| if is_main(Some(&base)) { l.main } else { !l.main && l.name.eq_ignore_ascii_case(&base) })
                .ok_or_else(|| not_found(format!("Ausgangsstand „{base}“: weder ein Tag im Repository noch eine Linie (main oder Variante) dieses Projekts")))?;
            head(dir, l)
                .await
                .map_err(|e| conflict(e.to_string()))?
                .ok_or_else(|| conflict(format!("Die Linie {} hat noch keinen Commit", l.name)))?
        }
    };
    let br = branch(&name);
    crate::gitrepo::create_branch(dir, &br, &commit).await.map_err(|e| conflict(e.to_string()))?;
    let now = crate::db::value::now();
    let text = |v: Option<String>| v.map(Value::Text).unwrap_or(Value::NullOf(crate::db::ColKind::Text));
    let inserted = async {
        let mut tx = db.begin(&actor.user).await?;
        purge_stale(&mut tx, id, &guid(&p)).await?;
        tx.execute(
            "INSERT INTO elager_projektlinie (AendDatum, Projekt_ID, Projekt_GUID, Name, Name_Klein, Anzeigename, Basis, Basis_Commit, Erstellt_Von, Erstellt_Am) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                Value::DateTime(now),
                Value::Int(id),
                Value::Text(guid(&p)),
                Value::Text(name.clone()),
                Value::Text(name.to_lowercase()),
                text(shown.clone()),
                Value::Text(base.chars().take(100).collect()),
                Value::Text(commit.clone()),
                Value::Text(actor.user.chars().take(100).collect()),
                Value::DateTime(now),
            ],
        )
        .await?;
        tx.commit().await
    }
    .await;
    if let Err(e) = inserted {
        // the branch was made just now at an existing commit: nothing is lost
        if let Err(e2) = crate::gitrepo::retire_branch(dir, &br, &format!("{RETIRED_PREFIX}{name}-abgebrochen-{}", now.format("%Y%m%d%H%M%S%3f"))).await {
            tracing::warn!("Zweig {br} nach Fehler nicht zurückgenommen: {e2}");
        }
        return Err(unique_violation(e, format!("Die Variante „{name}“ wurde gerade angelegt – bitte neu laden")));
    }
    tracing::info!("Projekt #{id}: Variante {name} angelegt aus {base} ({}) von {}", &commit[..commit.len().min(12)], actor.user);
    find(db, id, Some(&name)).await
}

/// Sets or clears (empty) the display name of a line (`main` or a variant).
pub async fn set_display_name(db: &Db, actor: &Actor, id: i64, name: Option<&str>, shown: Option<&str>) -> Result<Line> {
    refuse_readonly(db)?;
    if !available(&*db.schema().await) {
        return Err(unavailable());
    }
    let p = project(db, id).await?;
    let shown = display_name(shown)?;
    let l = find(db, id, name).await?;
    let text = shown.clone().map(Value::Text).unwrap_or(Value::NullOf(crate::db::ColKind::Text));
    let now = crate::db::value::now();
    let mut tx = db.begin(&actor.user).await?;
    purge_stale(&mut tx, id, &guid(&p)).await?;
    match l.id {
        Some(row) => {
            tx.execute("UPDATE elager_projektlinie SET Anzeigename = ?, AendDatum = ? WHERE ID = ?", &[text, Value::DateTime(now), Value::Int(row)]).await?;
        }
        None => {
            // the main line gets its row with the first display name
            tx.execute(
                "INSERT INTO elager_projektlinie (AendDatum, Projekt_ID, Projekt_GUID, Name, Name_Klein, Anzeigename, Erstellt_Von, Erstellt_Am) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                &[
                    Value::DateTime(now),
                    Value::Int(id),
                    Value::Text(guid(&p)),
                    Value::Text(MAIN.into()),
                    Value::Text(MAIN.into()),
                    text,
                    Value::Text(actor.user.chars().take(100).collect()),
                    Value::DateTime(now),
                ],
            )
            .await
            .map_err(|e| unique_violation(e, "Der Anzeigename der Hauptlinie wurde gerade von jemand anderem gesetzt – bitte neu laden"))?;
        }
    }
    tx.commit().await.map_err(|e| unique_violation(e, "Der Anzeigename der Hauptlinie wurde gerade von jemand anderem gesetzt – bitte neu laden"))?;
    find(db, id, name).await
}

/// What [`delete`] did.
#[derive(Debug, Serialize)]
pub struct Deleted {
    pub name: String,
    /// Head of the branch when it was taken away.
    pub head: Option<String>,
    /// Ref the head is kept under (never served).
    pub kept_as: Option<String>,
}

/// Deletes variant `name` of project `id`: refused while it has versions,
/// tags in the repository `dir` or a lock. Its branch is kept as a ref below
/// [`RETIRED_PREFIX`] (no commit is lost), then removed.
pub async fn delete(db: &Db, fa: &crate::files::FileAccess, actor: &Actor, id: i64, dir: Option<&Path>, name: &str) -> Result<Deleted> {
    refuse_readonly(db)?;
    if is_main(Some(name)) {
        return Err(invalid("Die Hauptlinie (main) lässt sich nicht löschen"));
    }
    let p = project(db, id).await?;
    let l = find(db, id, Some(name)).await?;
    let row = l.id.ok_or_else(|| not_found("Die Variante hat keinen Eintrag"))?;
    // the branch lives in the folder's repository: without it neither tags nor
    // the branch could be checked or kept, and the branch would stay behind
    let has_folder = p.text("handbuch").is_some_and(|h| !h.trim().is_empty());
    let dir = dir.filter(|d| d.join(".git").exists());
    if has_folder && dir.is_none() {
        return Err(conflict(format!("Das Repository des Projektordners ist nicht erreichbar – die Variante {} bleibt", l.name)));
    }
    // versions deleted meanwhile (Geloescht, or the row gone) no longer count
    let versions = db
        .scalar(
            "SELECT COUNT(*) AS n FROM elager_projektversion_linie vl JOIN projektversion pv ON pv.ID = vl.ProjektVersion_ID \
             WHERE vl.Linie_ID = ? AND COALESCE(pv.Geloescht, 0) = 0",
            &[Value::Int(row)],
        )
        .await?
        .as_i64()
        .unwrap_or(0);
    if versions > 0 {
        return Err(conflict(format!("Die Variante {} hat {versions} freigegebene Revision(en) – sie bleibt", l.name)));
    }
    if let Some(lk) = super::folderlocks::of_line(db, fa, id, Some(&l.name)).await? {
        return Err(conflict(format!("Die Variante {} ist gesperrt von {} – erst freigeben", l.name, lk.holder_shown())));
    }
    let mut out = Deleted { name: l.name.clone(), head: None, kept_as: None };
    if let Some(dir) = dir {
        let tags = crate::gitrepo::tags(dir).await.map_err(|e| conflict(e.to_string()))?;
        let own: Vec<String> = tags
            .into_iter()
            .filter(|t| parse_tag(&t.name).and_then(|(_, v, _)| v).is_some_and(|v| v.eq_ignore_ascii_case(&l.name)))
            .map(|t| t.name)
            .collect();
        if !own.is_empty() {
            return Err(conflict(format!("Die Variante {} hat Tags im Repository ({}) – sie bleibt", l.name, own.join(", "))));
        }
        let keep = format!("{RETIRED_PREFIX}{}-{}", l.name, chrono::Local::now().format("%Y%m%d-%H%M%S%3f"));
        out.head = crate::gitrepo::retire_branch(dir, &l.branch, &keep).await.map_err(|e| conflict(e.to_string()))?;
        if out.head.is_some() {
            out.kept_as = Some(keep);
        }
    }
    // (a frozen variant has a version, refused above; a second delete after a
    // failed one finds no branch any more and only removes the row)
    let mut tx = db.begin(&actor.user).await?;
    // mappings of deleted versions go with it (else a new variant of the same
    // name would never get them, but they would linger)
    tx.execute("DELETE FROM elager_projektversion_linie WHERE Linie_ID = ?", &[Value::Int(row)]).await?;
    // its own bill of materials goes with it
    super::linebom::remove_line(&mut tx, row).await?;
    tx.execute("DELETE FROM elager_projektlinie WHERE ID = ?", &[Value::Int(row)]).await?;
    tx.commit().await?;
    // its read-only copies of the branch head (views, WebDAV) go too
    if let Some(cache) = fa.snapshots.clone() {
        let name = l.name.clone();
        tokio::task::spawn_blocking(move || super::lineview::remove_line(&cache, id, &name));
    }
    tracing::info!("Projekt #{id}: Variante {} gelöscht von {} (Zweig aufbewahrt als {:?})", l.name, actor.user, out.kept_as);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for ok in ["RPI", "rpi-2", "B_PI", "1x", "a"] {
            assert_eq!(check_name(&format!(" {ok} ")).unwrap(), ok);
        }
        assert!(check_name(&"x".repeat(32)).is_ok());
        // only the exact device names: COM0, COM10, CONSOLE, NUL1 are fine
        for ok in ["COM0", "COM10", "LPT0", "CONSOLE", "NUL1", "AUX-2", "CON_"] {
            assert!(check_name(ok).is_ok(), "{ok}");
        }
        for bad in ["", " ", "main", "MAIN", "Main", "-x", "_x", "a b", "a/b", "a.b", "Ä", "x".repeat(33).as_str(), "a\u{202E}b", "CON", "con", "Prn", "aux", "NUL", "COM1", "com9", "LPT1", "lpt9"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        assert!(is_main(None) && is_main(Some("")) && is_main(Some(" Main ")) && !is_main(Some("RPI")));
        assert_eq!(branch("RPI"), "variante/RPI");
    }

    #[test]
    fn tags() {
        assert_eq!(tag_name("1.0", "A", None).unwrap(), "v1.0-A");
        assert_eq!(tag_name("1.0", "A", Some("main")).unwrap(), "v1.0-A");
        assert_eq!(tag_name("v1.0", "A", Some("RPI")).unwrap(), "v1.0-RPI-A");
        assert_eq!(tag_name("1.0", "B", Some("RPI-2")).unwrap(), "v1.0-RPI-2-B");
        assert!(tag_name("1 0", "A", Some("RPI")).is_err());
        assert_eq!(parse_tag("v1.0-A"), Some(("1.0".into(), None, "A".into())));
        assert_eq!(parse_tag("v1.0-RPI-A"), Some(("1.0".into(), Some("RPI".into()), "A".into())));
        assert_eq!(parse_tag("v1.0-RPI-2-B"), Some(("1.0".into(), Some("RPI-2".into()), "B".into())));
        assert_eq!(parse_tag("x1.0-A"), None);
        assert_eq!(parse_tag("v1.0"), None);
    }
}
