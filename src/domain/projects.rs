// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Projects and bills of material (`projekt`, `projektpos`): availability
//! check, production booking, ordering missing parts, KiCad BOM import.

use super::codes;
use super::parts::avail_sql;
use super::stock::{book_in_tx, Booking};
use super::{conflict, invalid, not_found, Actor};
use crate::db::crud::{self, Data};
use crate::db::{Db, Row, RowExt, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub async fn list(db: &Db, query: Option<&str>) -> Result<Vec<Row>> {
    let mut sql = "SELECT p.ID, p.ID_ID, p.Bezeichnung, p.Beschreibung, p.Termin, p.MengeFertig, p.MengeOffen, \
                   p.Status, p.Auftrag, p.Foto_ID, p.AendDatum, a.Bezeichnung AS kunde, \
                   p.ProjektVersion_ID, p.Typ, \
                   (SELECT COUNT(*) FROM projektpos pp WHERE pp.Projekt_ID = p.ID AND pp.ID_ID_Version IS NULL AND COALESCE(pp.Geloescht, 0) = 0) AS positionen \
                   FROM projekt p LEFT JOIN adr a ON a.ID = p.Adr_ID WHERE p.ID_ID_Version IS NULL"
        .to_string();
    sql.push_str(&not_trashed(&*db.schema().await, "p"));
    let mut params = Vec::new();
    if let Some(q) = query.filter(|q| !q.trim().is_empty()) {
        sql.push_str(" AND (LOWER(p.Bezeichnung) LIKE ? OR LOWER(p.Beschreibung) LIKE ? OR LOWER(p.Auftrag) LIKE ?)");
        for _ in 0..3 {
            params.push(super::like(q));
        }
    }
    sql.push_str(" ORDER BY p.Bezeichnung");
    db.query(&sql, &params).await
}

#[derive(Debug, Serialize)]
pub struct ProjectDetail {
    pub projekt: Row,
    pub positionen: Vec<Row>,
    /// Documents (`projektdoku`), not deleted.
    pub dokumente: Vec<Row>,
    /// Photos of the project itself (metadata only, image via /api/photos/{id}).
    pub fotos: Vec<Row>,
    /// Set while the project is frozen as a version (no changes possible).
    pub frozen: Option<super::revisions::Frozen>,
    /// Parent projects from the root down (project tree, `projekt.ID_ID`).
    pub pfad: Vec<Row>,
    /// Direct sub-projects.
    pub kinder: Vec<Row>,
    /// Storage locations (Projektkiste, Bestückerkiste): own and in effect
    /// (inherited from a parent), see [`super::projectlocation`].
    pub lagerort: super::projectlocation::Locations,
}

/// Directory placeholders `($P)`/`($B)` from `param` (VerzProjekt / VerzBauteil).
pub async fn placeholders(db: &Db) -> Result<crate::files::Placeholders> {
    let rows = db
        .query("SELECT ParName, ValText, ValMemo FROM param WHERE ParName IN ('VerzProjekt', 'VerzBauteil')", &[])
        .await?;
    let mut ph = crate::files::Placeholders::default();
    for r in rows {
        let v = r.text("valtext").filter(|v| !v.trim().is_empty()).or_else(|| r.text("valmemo"));
        match r.text("parname").as_deref() {
            Some("VerzProjekt") => ph.projekt = v,
            Some("VerzBauteil") => ph.bauteil = v,
            _ => {}
        }
    }
    Ok(ph)
}

/// ElagER's own table of the projects in the trash ([`super::projecttrash`],
/// extension v21). EleLa's `projekt.Geloescht` is its sync tombstone, never used.
pub const TRASH_TABLE: &str = "elager_projekt_papierkorb";

/// Whether the trash table exists (extension v21).
pub fn trash_available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TRASH_TABLE)
}

/// SQL condition, with a leading " AND ", that the project with ID expression
/// `id` and GUID expression `guid` is not in the trash; empty without the table.
/// A trash row counts only while ID and GUID both match.
pub fn not_trashed_expr(schema: &crate::db::Schema, id: &str, guid: &str) -> String {
    match trash_available(schema) {
        true => format!(
            " AND NOT EXISTS (SELECT 1 FROM {TRASH_TABLE} pk WHERE pk.Projekt_ID = {id} AND COALESCE(pk.Projekt_GUID, '') = TRIM(COALESCE({guid}, '')))"
        ),
        false => String::new(),
    }
}

/// [`not_trashed_expr`] for the project rows of alias (or table name) `a`.
pub fn not_trashed(schema: &crate::db::Schema, a: &str) -> String {
    not_trashed_expr(schema, &format!("{a}.ID"), &format!("{a}.IDGUID"))
}

fn guid_value(p: &Row) -> Value {
    Value::Text(p.text("idguid").map(|g| g.trim().to_string()).unwrap_or_default())
}

const TRASHED_SQL: &str = "SELECT COUNT(*) AS n FROM elager_projekt_papierkorb WHERE Projekt_ID = ? AND COALESCE(Projekt_GUID, '') = ?";

/// Whether project row `p` (an original row) lies in the trash.
pub async fn trashed(db: &Db, p: &Row) -> Result<bool> {
    if !trash_available(&*db.schema().await) {
        return Ok(false);
    }
    let id = p.int("id").unwrap_or(0);
    Ok(db.scalar(TRASHED_SQL, &[Value::Int(id), guid_value(p)]).await?.as_i64().unwrap_or(0) > 0)
}

/// [`trashed`] inside a transaction.
pub async fn trashed_tx(tx: &mut crate::db::Tx, p: &Row) -> Result<bool> {
    if !trash_available(&tx.schema) {
        return Ok(false);
    }
    let id = p.int("id").unwrap_or(0);
    Ok(tx.scalar(TRASHED_SQL, &[Value::Int(id), guid_value(p)]).await?.as_i64().unwrap_or(0) > 0)
}

/// The refusal for a project in the trash: it is not shown nor changed until restored.
pub fn in_trash(id: i64, name: Option<String>) -> anyhow::Error {
    match name.filter(|n| !n.trim().is_empty()) {
        Some(n) => not_found(format!("Projekt #{id} „{n}“ liegt im Papierkorb – erst wiederherstellen")),
        None => not_found(format!("Projekt #{id} liegt im Papierkorb – erst wiederherstellen")),
    }
}

/// Project row `id`; refused when it does not exist or lies in the trash (an
/// older version row: when its project does).
pub async fn ensure_live(db: &Db, id: i64) -> Result<Row> {
    let p = crud::get(db, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    match p.int("id_id_version").filter(|o| *o > 0) {
        None if trashed(db, &p).await? => return Err(in_trash(id, p.text("bezeichnung"))),
        None => {}
        Some(orig) => {
            if let Some(o) = crud::get(db, "projekt", orig).await? {
                if trashed(db, &o).await? {
                    return Err(in_trash(orig, o.text("bezeichnung")));
                }
            }
        }
    }
    Ok(p)
}

pub async fn detail(db: &Db, id: i64) -> Result<ProjectDetail> {
    ensure_live(db, id).await?;
    let projekt = db
        .query_one(
            "SELECT p.*, a.Bezeichnung AS kunde, k.Bezeichnung AS kiste FROM projekt p \
             LEFT JOIN adr a ON a.ID = p.Adr_ID LEFT JOIN kiste k ON k.ID = p.Kiste_ID WHERE p.ID = ?",
            &[Value::Int(id)],
        )
        .await?
        .ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    let positionen = db
        .query(
            &format!(
                "SELECT pp.*, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, v.ArtikelNr AS v_artikelnr, \
                 g.Bezeichnung AS v_gehause, {} AS verfuegbar, \
                 b.Foto_ID AS bauteil_foto_id, v.Foto_ID AS variante_foto_id, g.Foto_ID AS gehause_foto_id \
                 FROM projektpos pp \
                 LEFT JOIN bauteil b ON b.ID = pp.Bauteil_ID \
                 LEFT JOIN bauteilvariante v ON v.ID = pp.BauteilVariante_ID \
                 LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
                 WHERE pp.Projekt_ID = ? AND {} ORDER BY pp.Kennz, pp.Symbol, pp.ID",
                avail_sql("pp.BauteilVariante_ID"),
                super::revisions::CURRENT_POS
            ),
            &[Value::Int(id)],
        )
        .await?;
    let dokumente = db
        .query(
            "SELECT d.*, v.Bezeichnung AS version_bez FROM projektdoku d \
             LEFT JOIN projektversion v ON v.ID = d.ProjektVersion_ID \
             WHERE d.Projekt_ID = ? AND COALESCE(d.Geloescht, 0) = 0 \
             ORDER BY d.Nr, d.Datum DESC, d.Bezeichnung",
            &[Value::Int(id)],
        )
        .await?;
    // EleLa: the main picture is projekt.Foto_ID, further pictures point to it via ID_ID.
    let fotos = match projekt.int("foto_id") {
        Some(fid) => {
            db.query(
                "SELECT ID, Bezeichnung, BildTyp, CASE WHEN Bild IS NULL THEN 0 ELSE 1 END AS hat_bild \
                 FROM foto WHERE ID = ? OR (ID_ID = ? AND Tabelle = 'projekt') ORDER BY ID",
                &[Value::Int(fid), Value::Int(fid)],
            )
            .await?
        }
        None => vec![],
    };
    let frozen = super::revisions::frozen(db, &projekt).await?;
    let pfad = ancestors(db, projekt.int("id_id")).await?;
    let (kt, pt) = {
        let schema = db.schema().await;
        (not_trashed(&schema, "c"), not_trashed(&schema, "p"))
    };
    let kinder = db
        .query(
            &format!("SELECT p.ID, p.Bezeichnung, p.Beschreibung, p.ProjektVersion_ID, \
             (SELECT COUNT(*) FROM projekt c WHERE c.ID_ID = p.ID AND c.ID_ID_Version IS NULL{kt}) AS kinder, \
             (SELECT COUNT(*) FROM projektpos pp WHERE pp.Projekt_ID = p.ID AND pp.ID_ID_Version IS NULL AND COALESCE(pp.Geloescht, 0) = 0) AS positionen \
             FROM projekt p WHERE p.ID_ID = ? AND p.ID_ID_Version IS NULL{pt} ORDER BY p.Bezeichnung"),
            &[Value::Int(id)],
        )
        .await?;
    let lagerort = super::projectlocation::get(db, id).await?;
    Ok(ProjectDetail { projekt, positionen, dokumente, fotos, frozen, pfad, kinder, lagerort })
}

/// Stores `bytes` (JPG/PNG/GIF/BMP, see [`super::photos::sniff`]) as the main
/// picture of project `id` (`projekt.Foto_ID`). A version copy (`ID_ID_Version`
/// set) stands for its project: the picture goes to the original row, which is
/// the one the project view and EleLa show. Frozen projects are not refused:
/// the picture is presentation, not content of the version (like moving the
/// project in the tree). The previous main picture is kept: it stays in the
/// project's picture group as a further picture (EleLa: `ID_ID` = new main
/// picture). Returns (project id the picture went to, picture id).
pub async fn set_photo(db: &Db, actor: &Actor, id: i64, bytes: Vec<u8>, name: Option<String>, file: Option<String>) -> Result<(i64, i64)> {
    let p = ensure_live(db, id).await?;
    let target = p.int("id_id_version").filter(|o| *o > 0).unwrap_or(id);
    let photo = super::photos::NewPhoto { bytes, name, file, main: Some(true) };
    let fid = super::photos::add(db, actor, "project", target, photo).await?;
    Ok((target, fid))
}

/// Deepest project tree EleLa data is followed into (guards against cycles in the data).
const MAX_DEPTH: usize = 64;

/// Projects from the root down to `parent` (inclusive).
async fn ancestors(db: &Db, mut parent: Option<i64>) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    while let Some(pid) = parent {
        if out.len() >= MAX_DEPTH || out.iter().any(|r: &Row| r.int("id") == Some(pid)) {
            break;
        }
        let Some(r) = db.query_one("SELECT ID, ID_ID, Bezeichnung FROM projekt WHERE ID = ?", &[Value::Int(pid)]).await? else { break };
        parent = r.int("id_id");
        out.push(r);
    }
    out.reverse();
    Ok(out)
}

/// Checks that `parent` can take project `id` (None = new project): it exists, is
/// an original (no version copy), is in the same tree (EleLa: projects and devices,
/// `Typ`) and is neither the project itself nor one of its sub-projects.
async fn check_parent(tx: &mut crate::db::Tx, id: Option<i64>, typ: Option<i64>, parent: i64) -> Result<()> {
    // ancestors are locked: two crossing moves (A under B, B under A) cannot
    // both pass on PostgreSQL/MySQL; one waits or is rolled back
    let p = crud::lock_row(tx, "projekt", parent).await?.ok_or_else(|| not_found(format!("Übergeordnetes Projekt #{parent} nicht gefunden")))?;
    if p.int("id_id_version").is_some() {
        return Err(invalid(format!("Projekt #{parent} ist ein älterer Versionsstand und kann keine Unterprojekte haben")));
    }
    if trashed_tx(tx, &p).await? {
        return Err(conflict(format!("Das übergeordnete Projekt #{parent} liegt im Papierkorb")));
    }
    if p.int("typ").unwrap_or(0) != typ.unwrap_or(0) {
        return Err(invalid("Projekte und Geräte haben getrennte Bäume: das übergeordnete Projekt muss vom selben Typ sein"));
    }
    let Some(id) = id else { return Ok(()) };
    let mut cur = Some(parent);
    let mut seen = 0;
    while let Some(c) = cur {
        if c == id {
            return Err(invalid("Ein Projekt kann nicht unter sich selbst oder eines seiner Unterprojekte verschoben werden"));
        }
        seen += 1;
        if seen > MAX_DEPTH {
            return Err(invalid("Projektbaum ist zu tief oder enthält einen Kreis"));
        }
        cur = crud::lock_row(tx, "projekt", c).await?.and_then(|r| r.int("id_id")).filter(|p| *p > 0);
    }
    Ok(())
}

/// Moves project `id` under `parent` (None = top level). Organises only, so
/// frozen projects can be moved too (EleLa: drag & drop in the project tree).
pub async fn move_to(db: &Db, actor: &Actor, id: i64, parent: Option<i64>) -> Result<()> {
    // EleLa stores the top level as NULL or 0
    let parent = parent.filter(|p| *p != 0);
    let mut tx = db.begin(&actor.user).await?;
    move_in_tx(&mut tx, id, parent).await?;
    tx.commit().await?;
    Ok(())
}

async fn move_in_tx(tx: &mut crate::db::Tx, id: i64, parent: Option<i64>) -> Result<()> {
    let p = crud::lock_row(tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if p.int("id_id_version").is_some() {
        return Err(conflict(format!("Projekt #{id} ist ein älterer Versionsstand und wird mit seinem Projekt verschoben")));
    }
    if trashed_tx(tx, &p).await? {
        return Err(in_trash(id, p.text("bezeichnung")));
    }
    if p.int("id_id") == parent {
        return Ok(());
    }
    if let Some(parent) = parent {
        check_parent(tx, Some(id), p.int("typ"), parent).await?;
    }
    let v = match parent {
        Some(p) => Value::Int(p),
        None => tx.schema.coerce("projekt", "id_id", Value::Null),
    };
    crud::update(tx, "projekt", id, &crate::data! {"id_id" => v.clone()}).await?;
    // version copies keep the tree position of their project
    let copies: Vec<i64> = tx
        .query("SELECT ID FROM projekt WHERE ID_ID_Version = ?", &[Value::Int(id)])
        .await?
        .iter()
        .filter_map(|r| r.int("id"))
        .collect();
    for c in copies {
        crud::update(tx, "projekt", c, &crate::data! {"id_id" => v.clone()}).await?;
    }
    Ok(())
}

/// Parent given in `id_id`: NULL or 0 = top level (EleLa stores both), a
/// number = that project, anything else is refused.
fn whole_number(v: &Value) -> Option<i64> {
    match v {
        Value::Int(_) | Value::Text(_) => v.as_i64(),
        Value::Float(f) if f.fract() == 0.0 && f.abs() < 9e15 => Some(*f as i64),
        _ => None,
    }
}

fn parent_arg(v: &Value) -> Result<Option<i64>> {
    match v {
        Value::Null | Value::NullOf(_) => Ok(None),
        // whole numbers only: 2.7 or true are no project number
        v => match whole_number(v) {
            Some(0) => Ok(None),
            Some(p) if p > 0 => Ok(Some(p)),
            _ => Err(invalid("Übergeordnetes Projekt (id_id) muss eine Projektnummer oder leer sein")),
        },
    }
}

/// One line of the availability check, aggregated per variant.
#[derive(Debug, Serialize, Clone)]
pub struct NeedLine {
    pub variante_id: Option<i64>,
    pub bauteil_id: Option<i64>,
    pub bezeichnung: String,
    pub designators: Vec<String>,
    pub position_ids: Vec<i64>,
    pub need: f64,
    pub available: f64,
    /// Stock of related variants (same BauteilVerwandt_ID), usable when allowed.
    pub related_available: f64,
    pub related_allowed: bool,
    pub missing: f64,
    pub art: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct Availability {
    pub projekt_id: i64,
    pub quantity: f64,
    pub lines: Vec<NeedLine>,
    pub complete: bool,
    /// Positions without a linked variant (cannot be checked).
    pub unlinked: Vec<Row>,
}

/// Where the positions of a bill of materials come from: the main line's
/// EleLa table `projektpos`, or a variant's `elager_linienpos`
/// ([`super::linebom`]); both read with the same column names (alias `pp`).
#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    Main,
    /// A variant: its row in `elager_projektlinie`, its name, and whether it
    /// is frozen (released, positions not to be changed).
    Line { row: i64, name: String, frozen: bool },
}

impl Source {
    /// Table with alias `pp`.
    pub(crate) fn table(&self) -> &'static str {
        match self {
            Source::Main => "projektpos pp",
            Source::Line { .. } => "elager_linienpos pp",
        }
    }

    /// Condition of the current positions; one `?`, bound to [`Source::arg`].
    pub(crate) fn current(&self) -> String {
        match self {
            Source::Main => format!("pp.Projekt_ID = ? AND {}", super::revisions::CURRENT_POS),
            Source::Line { .. } => "pp.Linie_ID = ?".to_string(),
        }
    }

    /// Value for the `?` of [`Source::current`] (project `id` or the line row).
    pub(crate) fn arg(&self, id: i64) -> Value {
        match self {
            Source::Main => Value::Int(id),
            Source::Line { row, .. } => Value::Int(*row),
        }
    }

    /// Condition leaving out positions without need (EleLa status 3/5/6;
    /// a variant's positions have no status).
    fn with_need(&self) -> String {
        match self {
            Source::Main => format!(" AND (pp.Status IS NULL OR pp.Status NOT IN {})", codes::PPOS_OHNE_BEDARF),
            Source::Line { .. } => String::new(),
        }
    }

    /// The variant's name (None: main line).
    pub fn variant(&self) -> Option<&str> {
        match self {
            Source::Main => None,
            Source::Line { name, .. } => Some(name),
        }
    }
}

/// [`availability_in`] of the main line.
#[cfg(test)]
pub async fn availability(db: &Db, id: i64, quantity: f64) -> Result<Availability> {
    availability_in(db, id, &Source::Main, quantity).await
}

/// EleLa "Prüfe Menge für Produktion" for the BOM `src` (main line or a
/// variant): need = Σ Menge × quantity per variant, ignoring positions with
/// status 3/5/6, against available stock.
pub async fn availability_in(db: &Db, id: i64, src: &Source, quantity: f64) -> Result<Availability> {
    if quantity <= 0.0 {
        return Err(invalid("Anzahl muss größer 0 sein"));
    }
    ensure_live(db, id).await?;
    let positions = db
        .query(
            &format!(
                "SELECT pp.ID, pp.Bauteil_ID, pp.BauteilVariante_ID, pp.Symbol, pp.Menge, pp.Verwandt, pp.Art, \
                 pp.Bezeichnung, pp.Wert, pp.Gehause, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, \
                 v.BauteilVerwandt_ID AS verwandt_id \
                 FROM {} \
                 LEFT JOIN bauteil b ON b.ID = pp.Bauteil_ID \
                 LEFT JOIN bauteilvariante v ON v.ID = pp.BauteilVariante_ID \
                 WHERE {}{}",
                src.table(),
                src.current(),
                src.with_need()
            ),
            &[src.arg(id)],
        )
        .await?;
    let mut lines: BTreeMap<i64, NeedLine> = BTreeMap::new();
    let mut unlinked = Vec::new();
    for p in positions {
        // Work time and test points do not consume stock.
        if matches!(p.int("art"), Some(1) | Some(3)) {
            continue;
        }
        let Some(vid) = p.int("bauteilvariante_id") else {
            unlinked.push(p);
            continue;
        };
        let line = lines.entry(vid).or_insert_with(|| NeedLine {
            variante_id: Some(vid),
            bauteil_id: p.int("bauteil_id"),
            bezeichnung: format!(
                "{}{}",
                p.text("bauteil").unwrap_or_default(),
                p.text("variante").map(|v| format!(" / {v}")).unwrap_or_default()
            ),
            designators: vec![],
            position_ids: vec![],
            need: 0.0,
            available: 0.0,
            related_available: 0.0,
            related_allowed: true,
            missing: 0.0,
            art: p.int("art"),
        });
        line.need += p.float("menge").unwrap_or(1.0) * quantity;
        if let Some(s) = p.text("symbol") {
            line.designators.push(s);
        }
        if let Some(pid) = p.int("id") {
            line.position_ids.push(pid);
        }
        // Verwandt defaults to 1 in EleLa; one position forbidding it forbids it for the line.
        if p.int("verwandt") == Some(0) {
            line.related_allowed = false;
        }
    }
    for (vid, line) in lines.iter_mut() {
        line.available = db
            .scalar(&format!("SELECT {} AS n", avail_sql("?")), &[Value::Int(*vid)])
            .await?
            .as_f64()
            .unwrap_or(0.0);
        line.related_available = db
            .scalar(
                &format!(
                    "SELECT COALESCE(SUM({}), 0) AS n FROM bauteilvariante r \
                     WHERE r.ID <> ? AND r.BauteilVerwandt_ID IS NOT NULL \
                     AND r.BauteilVerwandt_ID = (SELECT BauteilVerwandt_ID FROM bauteilvariante WHERE ID = ?)",
                    avail_sql("r.ID")
                ),
                &[Value::Int(*vid), Value::Int(*vid)],
            )
            .await?
            .as_f64()
            .unwrap_or(0.0);
        let usable = line.available + if line.related_allowed { line.related_available } else { 0.0 };
        line.missing = (line.need - usable).max(0.0);
    }
    let lines: Vec<NeedLine> = lines.into_values().collect();
    let complete = lines.iter().all(|l| l.missing <= 0.0) && unlinked.is_empty();
    Ok(Availability {
        projekt_id: id,
        quantity,
        lines,
        complete,
        unlinked,
    })
}

/// One line of the summed bill of materials (Summenstückliste).
#[derive(Debug, Serialize)]
pub struct SumLine {
    pub variante_id: Option<i64>,
    pub bauteil_id: Option<i64>,
    pub bauteil: String,
    pub variante: Option<String>,
    pub gehause: Option<String>,
    /// Distinct values of the positions (KiCad "Value"), e.g. "10 uF / 25V".
    pub werte: Vec<String>,
    pub designators: Vec<String>,
    pub per_board: f64,
    pub need: f64,
    pub available: f64,
    pub missing: f64,
    /// Cheapest supplier offer for the missing pieces (none when nothing is missing).
    pub lieferant: Option<String>,
    pub bestellnr: Option<String>,
    pub piece_price: Option<f64>,
    /// Pieces to order: packs × pack size.
    pub order_qty: f64,
    pub cost: Option<f64>,
    /// Positions of a line without variant, to link them all at once.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub positions: Vec<i64>,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub projekt_id: i64,
    pub quantity: f64,
    pub lines: Vec<SumLine>,
    /// Sum of `cost`; lines without an offer are not included (see `without_offer`).
    pub total_cost: f64,
    pub without_offer: usize,
}

/// Summed bill of materials for `quantity` boards: one line per variant with
/// designators, quantities, stock, shortfall and the cheapest offer for it;
/// positions without a variant are grouped by value and footprint.
#[cfg(test)]
pub async fn summary(db: &Db, id: i64, quantity: f64) -> Result<Summary> {
    summary_in(db, id, &Source::Main, quantity).await
}

/// The summed BOM (see above) of `src` (main line or a variant).
pub async fn summary_in(db: &Db, id: i64, src: &Source, quantity: f64) -> Result<Summary> {
    let avail = availability_in(db, id, src, quantity).await?;
    // values per variant from the positions
    let pos = db
        .query(&format!("SELECT pp.BauteilVariante_ID, pp.Wert FROM {} WHERE {}", src.table(), src.current()), &[src.arg(id)])
        .await?;
    let mut werte: BTreeMap<i64, Vec<String>> = BTreeMap::new();
    for p in &pos {
        if let (Some(v), Some(w)) = (p.int("bauteilvariante_id"), p.text("wert").filter(|w| !w.trim().is_empty())) {
            let e = werte.entry(v).or_default();
            if !e.contains(&w) {
                e.push(w);
            }
        }
    }
    let mut lines = Vec::new();
    for l in &avail.lines {
        let Some(vid) = l.variante_id else { continue };
        let names = db
            .query(
                "SELECT b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, g.Bezeichnung AS gehause FROM bauteilvariante v \
                 LEFT JOIN bauteil b ON b.ID = v.Bauteil_ID LEFT JOIN gehause g ON g.ID = v.Gehause_ID WHERE v.ID = ?",
                &[Value::Int(vid)],
            )
            .await?;
        let n = names.first();
        let mut line = SumLine {
            variante_id: Some(vid),
            bauteil_id: l.bauteil_id,
            bauteil: n.and_then(|r| r.text("bauteil")).unwrap_or_else(|| l.bezeichnung.clone()),
            variante: n.and_then(|r| r.text("variante")),
            gehause: n.and_then(|r| r.text("gehause")),
            werte: werte.remove(&vid).unwrap_or_default(),
            designators: l.designators.clone(),
            per_board: l.need / quantity,
            need: l.need,
            available: l.available,
            missing: l.missing,
            lieferant: None,
            bestellnr: None,
            piece_price: None,
            order_qty: 0.0,
            cost: None,
            positions: vec![],
        };
        if l.missing > 0.0 {
            if let Some((o, packs)) = super::parts::best_offer(db, vid, l.missing).await? {
                let pack = super::parts::pack_size(&o);
                let price = super::parts::piece_price(&o);
                line.lieferant = o.text("lieferant");
                line.bestellnr = o.text("bestellnr");
                line.piece_price = Some(price);
                line.order_qty = packs * pack;
                line.cost = Some(price * packs * pack);
            } else {
                line.order_qty = l.missing.ceil();
            }
        }
        lines.push(line);
    }
    // positions without a variant: grouped by value + footprint
    let mut loose: BTreeMap<(String, String), SumLine> = BTreeMap::new();
    for p in &avail.unlinked {
        let wert = p.text("wert").or_else(|| p.text("bezeichnung")).unwrap_or_default();
        let geh = p.text("gehause").unwrap_or_default();
        let menge = p.float("menge").unwrap_or(1.0);
        let e = loose.entry((wert.clone(), geh.clone())).or_insert_with(|| SumLine {
            variante_id: None,
            bauteil_id: p.int("bauteil_id"),
            bauteil: p.text("bauteil").unwrap_or_else(|| wert.clone()),
            variante: None,
            gehause: Some(geh.clone()).filter(|g| !g.is_empty()),
            werte: Some(wert.clone()).filter(|w| !w.is_empty()).into_iter().collect(),
            designators: vec![],
            per_board: 0.0,
            need: 0.0,
            available: 0.0,
            missing: 0.0,
            lieferant: None,
            bestellnr: None,
            piece_price: None,
            order_qty: 0.0,
            cost: None,
            positions: vec![],
        });
        e.per_board += menge;
        e.need += menge * quantity;
        e.missing = e.need;
        e.order_qty = e.need.ceil();
        if let Some(s) = p.text("symbol") {
            e.designators.push(s);
        }
        e.positions.extend(p.int("id"));
    }
    lines.extend(loose.into_values());
    for l in &mut lines {
        l.designators.sort_by_cached_key(|d| super::kicad::natural(d));
    }
    lines.sort_by_cached_key(|l| l.designators.first().map(|d| super::kicad::natural(d)));
    let total_cost = lines.iter().filter_map(|l| l.cost).fold(0.0, |a, c| a + c); // sum() of nothing is -0.0
    let without_offer = lines.iter().filter(|l| l.missing > 0.0 && l.cost.is_none()).count();
    Ok(Summary { projekt_id: id, quantity, lines, total_cost, without_offer })
}

#[derive(Debug, Serialize)]
pub struct ProductionResult {
    pub bookings: Vec<super::stock::BookingResult>,
    pub quantity: f64,
}

/// Books all parts for `quantity` boards out of stock (one transaction).
/// Takes from the variant's own available stock first, largest entry first;
/// related variants are only used when `use_related` is set and allowed.
#[cfg(test)]
pub async fn produce(db: &Db, actor: &Actor, id: i64, quantity: f64, use_related: bool) -> Result<ProductionResult> {
    produce_in(db, actor, id, &Source::Main, quantity, use_related).await
}

/// Production booking (see above) with the BOM `src` (main line or a variant).
pub async fn produce_in(db: &Db, actor: &Actor, id: i64, src: &Source, quantity: f64, use_related: bool) -> Result<ProductionResult> {
    let avail = availability_in(db, id, src, quantity).await?;
    let blocking: Vec<&NeedLine> = avail
        .lines
        .iter()
        .filter(|l| {
            let usable = l.available + if use_related && l.related_allowed { l.related_available } else { 0.0 };
            usable + 1e-9 < l.need
        })
        .collect();
    if !blocking.is_empty() {
        let list: Vec<String> = blocking
            .iter()
            .map(|l| format!("{} (Bedarf {}, verfügbar {})", l.bezeichnung, l.need, l.available))
            .collect();
        return Err(conflict(format!(
            "Bestand reicht nicht für {quantity} Stück: {}",
            list.join("; ")
        )));
    }
    super::stock::retrying(|| produce_once(db, actor, id, src, quantity, use_related, &avail.lines)).await
}

async fn produce_once(
    db: &Db,
    actor: &Actor,
    id: i64,
    src: &Source,
    quantity: f64,
    use_related: bool,
    lines: &[NeedLine],
) -> Result<ProductionResult> {
    // a variant's positions are no `projektpos` rows: the movement names the variant instead
    let reason = match src.variant() {
        None => format!("Produktion {quantity} Stück"),
        Some(v) => format!("Produktion {quantity} Stück (Variante {v})"),
    };
    let mut tx = db.begin_stock(&actor.user).await?;
    // Phase 1: variants each line may draw from.
    let mut plan: Vec<(&NeedLine, Vec<i64>)> = Vec::new();
    for line in lines {
        let Some(vid) = line.variante_id else { continue };
        let mut variants = vec![vid];
        if use_related && line.related_allowed {
            let rel = tx
                .query(
                    "SELECT r.ID FROM bauteilvariante r WHERE r.ID <> ? AND r.BauteilVerwandt_ID IS NOT NULL \
                     AND r.BauteilVerwandt_ID = (SELECT BauteilVerwandt_ID FROM bauteilvariante WHERE ID = ?) \
                     ORDER BY r.VerwandtPrio",
                    &[Value::Int(vid), Value::Int(vid)],
                )
                .await?;
            variants.extend(rel.iter().filter_map(|r| r.int("id")));
        }
        plan.push((line, variants));
    }
    // Lock order (see Db::begin_stock): all variants ascending, then all their
    // storage entries ascending. New entries of a variant are only created
    // under its lock, so the entry set cannot change until commit.
    let all_variants: Vec<i64> = plan.iter().flat_map(|(_, v)| v.iter().copied()).collect();
    crud::lock_ids(&mut tx, "bauteilvariante", &all_variants).await?;
    let mut entry_ids = Vec::new();
    for v in &all_variants {
        let rows = tx
            .query("SELECT ID FROM bauteilkiste WHERE BauteilVariante_ID = ?", &[Value::Int(*v)])
            .await?;
        entry_ids.extend(rows.iter().filter_map(|r| r.int("id")));
    }
    // Quantities come from the locked rows.
    let mut stock: std::collections::HashMap<i64, f64> = crud::lock_ids(&mut tx, "bauteilkiste", &entry_ids)
        .await?
        .iter()
        .filter_map(|e| Some((e.int("id")?, e.float("menge").unwrap_or(0.0))))
        .collect();
    // Phase 2: book, largest entry first.
    let mut bookings = Vec::new();
    for (line, variants) in plan {
        let mut remaining = line.need;
        for v in variants {
            if remaining <= 1e-9 {
                break;
            }
            // Which entries are available (entry and box status); quantities from `stock`.
            let usable = tx
                .query(
                    &format!(
                        "SELECT k.ID FROM bauteilkiste k LEFT JOIN kiste o ON o.ID = k.Kiste_ID \
                         WHERE k.BauteilVariante_ID = ? \
                         AND (k.Status IS NULL OR k.Status NOT IN {}) AND (o.Status IS NULL OR o.Status NOT IN {})",
                        codes::KISTE_EINTRAG_NICHT_VERFUEGBAR,
                        codes::KISTE_NICHT_VERFUEGBAR
                    ),
                    &[Value::Int(v)],
                )
                .await?;
            let mut entries: Vec<(i64, f64)> = usable
                .iter()
                .filter_map(|r| r.int("id"))
                .filter_map(|k| Some((k, *stock.get(&k)?)))
                .filter(|(_, m)| *m > 0.0)
                .collect();
            entries.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
            for (k, menge) in entries {
                if remaining <= 1e-9 {
                    break;
                }
                let take = remaining.min(menge);
                bookings.push(
                    book_in_tx(
                        &mut tx,
                        actor,
                        &Booking {
                            bauteilkiste_id: Some(k),
                            delta: -take,
                            reason: Some(reason.clone()),
                            projekt_id: Some(id),
                            projektpos_id: if *src == Source::Main { line.position_ids.first().copied() } else { None },
                            ..Default::default()
                        },
                    )
                    .await?,
                );
                remaining -= take;
                // two lines may draw from the same (related) entry
                if let Some(m) = stock.get_mut(&k) {
                    *m -= take;
                }
            }
        }
        if remaining > 1e-9 {
            return Err(conflict(format!("Bestand für {} reicht nicht (Rest {remaining})", line.bezeichnung)));
        }
    }
    tx.commit().await?;
    Ok(ProductionResult { bookings, quantity })
}

/// Creates order lines for all parts the BOM `src` (main line or a
/// variant) misses for `quantity` boards (packs rounded up to the VPE).
pub async fn order_missing_in(db: &Db, actor: &Actor, id: i64, src: &Source, quantity: f64) -> Result<Vec<super::orders::OrderCreated>> {
    let avail = availability_in(db, id, src, quantity).await?;
    let mut created = Vec::new();
    for l in avail.lines.iter().filter(|l| l.missing > 0.0) {
        let Some(vid) = l.variante_id else { continue };
        // Choose the supplier on the piece count, then order that supplier's packs.
        let (lieferant_id, packs) = match super::parts::best_offer(db, vid, l.missing).await? {
            Some((o, packs)) => (o.int("adr_id"), packs),
            None => (None, l.missing.ceil()),
        };
        let r = super::orders::create(
            db,
            actor,
            &super::orders::NewOrder {
                variante_id: vid,
                quantity: Some(packs),
                lieferant_id,
                projekt_id: Some(id),
                allow_duplicate: true,
                ..Default::default()
            },
        )
        .await?;
        created.push(r);
    }
    Ok(created)
}

pub async fn create(db: &Db, actor: &Actor, mut data: Data) -> Result<i64> {
    if data.get("bezeichnung").and_then(Value::to_text).map(|s| s.trim().is_empty()).unwrap_or(true) {
        return Err(invalid("Bezeichnung fehlt"));
    }
    // EleLa's sync tombstone `Geloescht` is not ElagER's to set (the trash is projecttrash)
    for k in ["id_id_version", "projektversion_id", "geloescht"] {
        data.shift_remove(k);
    }
    let parent = match data.shift_remove("id_id") {
        Some(v) => parent_arg(&v)?,
        None => None,
    };
    let location = location_input(&mut data)?;
    let mut tx = db.begin(&actor.user).await?;
    if let Some(parent) = parent {
        // a sub-project without its own type joins the parent's tree
        if !data.contains_key("typ") {
            if let Some(t) = crud::get_tx(&mut tx, "projekt", parent).await?.and_then(|r| r.int("typ")) {
                data.insert("typ".into(), Value::Int(t));
            }
        }
        check_parent(&mut tx, None, data.get("typ").and_then(Value::as_i64), parent).await?;
        data.insert("id_id".into(), Value::Int(parent));
    }
    let id = crud::insert(&mut tx, "projekt", &data).await?;
    super::projectlocation::set_in_tx(&mut tx, id, &location).await?;
    tx.commit().await?;
    Ok(id)
}

/// The columns a frozen project may still change: name (Bezeichnung),
/// subtitle (Info) and description (Beschreibung).
pub const RENAMABLE: [&str; 3] = ["bezeichnung", "info", "beschreibung"];

pub async fn update(db: &Db, actor: &Actor, id: i64, mut data: Data) -> Result<()> {
    // the name may be left out (partial update) but not emptied (EleLa: Bezeichnung NOT NULL)
    if let Some(v) = data.get("bezeichnung") {
        if v.to_text().map(|s| s.trim().is_empty()).unwrap_or(true) {
            return Err(invalid("Bezeichnung fehlt"));
        }
    }
    // versioning columns only change through freezing/unfreezing; EleLa's sync
    // tombstone `Geloescht` is not ElagER's to set (the trash is projecttrash)
    for k in ["id_id_version", "projektversion_id", "geloescht"] {
        data.shift_remove(k);
    }
    // the tree position is organisation, not content: allowed when frozen
    let parent = match data.shift_remove("id_id") {
        Some(v) => Some(parent_arg(&v)?),
        None => None,
    };
    // the storage location too (Projektkiste with compartment, Bestückerkiste)
    let location = location_input(&mut data)?;
    let mut tx = db.begin(&actor.user).await?;
    if let Some(t) = data.get("typ") {
        // the type decides the tree (projects / devices): changed only with EleLa
        let stored = crud::get_tx(&mut tx, "projekt", id).await?.and_then(|r| r.int("typ")).unwrap_or(0);
        if t.as_i64().unwrap_or(0) != stored {
            return Err(invalid("Der Typ eines Projekts lässt sich hier nicht ändern"));
        }
    }
    if let Some(parent) = parent {
        move_in_tx(&mut tx, id, parent).await?;
    }
    if !location.is_empty() {
        // an older version row stands for its project
        let owner = crud::get_tx(&mut tx, "projekt", id).await?.and_then(|r| r.int("id_id_version")).filter(|o| *o > 0).unwrap_or(id);
        super::projectlocation::set_in_tx(&mut tx, owner, &location).await?;
    }
    if !data.is_empty() {
        // name, subtitle and description are organisation too: a frozen project
        // may be renamed (user decision 2026-12-21); everything else stays locked.
        // The project folder (Handbuch), the git repository, its tags and the
        // released files keep their names: nothing on disk follows the name.
        if data.keys().all(|k| RENAMABLE.contains(&k.as_str())) {
            super::revisions::ensure_renamable(&mut tx, id).await?;
        } else {
            super::revisions::ensure_editable(&mut tx, id).await?;
        }
        crud::update(&mut tx, "projekt", id, &data).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Takes the storage location out of a project body: `kiste_id`
/// (Projektkiste), `kiste_fach` (its compartment), `bkiste_id`
/// (Bestückerkiste); null clears. EleLa's `bkistestatus` is never written.
fn location_input(data: &mut Data) -> Result<super::projectlocation::LocationInput> {
    if data.shift_remove("bkistestatus").is_some() {
        return Err(invalid("Den Status der Bestückerkiste (BKisteStatus) ändert ElagER nicht – er gehört EleLa"));
    }
    let id_of = |v: Value, what: &str| -> Result<Option<i64>> {
        match v {
            Value::Null => Ok(None),
            Value::Text(t) if t.trim().is_empty() => Ok(None),
            v => match v.as_i64().or_else(|| v.to_text().and_then(|t| t.trim().parse().ok())) {
                Some(k) if k > 0 => Ok(Some(k)),
                _ => Err(invalid(format!("{what}: Kisten-ID erwartet"))),
            },
        }
    };
    let mut l = super::projectlocation::LocationInput::default();
    if let Some(v) = data.shift_remove("kiste_id") {
        l.kiste_id = Some(id_of(v, "Projektkiste")?);
    }
    if let Some(v) = data.shift_remove("bkiste_id") {
        l.bkiste_id = Some(id_of(v, "Bestückerkiste")?);
    }
    if let Some(v) = data.shift_remove("kiste_fach") {
        l.fach = Some(v.to_text());
    }
    Ok(l)
}

pub async fn upsert_position(db: &Db, actor: &Actor, id: Option<i64>, mut data: Data) -> Result<i64> {
    for k in ["id_id_version", "projektversion_id", "geloescht"] {
        data.shift_remove(k);
    }
    let mut tx = db.begin(&actor.user).await?;
    crud::lock_id_param_for(&mut tx, "projektpos").await?;
    // Bauteil_ID always follows the variant so EleLa's joins work; clearing the
    // variant clears the part as well.
    match data.get("bauteilvariante_id") {
        Some(x) if x.is_null() => {
            data.insert("bauteil_id".into(), Value::Null);
        }
        Some(x) => {
            let vid = x.as_i64().ok_or_else(|| invalid("bauteilvariante_id: Variantennummer erwartet"))?;
            let v = crud::lock_ref(&mut tx, "bauteilvariante", vid).await?.ok_or_else(|| not_found(format!("Variante #{vid} nicht gefunden")))?;
            data.insert("bauteil_id".into(), Value::from(v.int("bauteil_id")));
        }
        None => {}
    }
    let id = match id {
        Some(id) => {
            let pp = super::revisions::editable_position(&mut tx, id).await?;
            if data.get("projekt_id").and_then(Value::as_i64).is_some_and(|p| Some(p) != pp.int("projekt_id")) {
                return Err(invalid("Eine Position kann nicht in ein anderes Projekt verschoben werden"));
            }
            super::revisions::update_position(&mut tx, &pp, data).await?;
            id
        }
        None => {
            let Some(pid) = data.get("projekt_id").and_then(Value::as_i64) else {
                return Err(invalid("projekt_id fehlt"));
            };
            super::revisions::ensure_editable(&mut tx, pid).await?;
            data.entry("verwandt".into()).or_insert(Value::Int(1));
            data.entry("menge".into()).or_insert(Value::Float(1.0));
            crud::insert(&mut tx, "projektpos", &data).await?
        }
    };
    tx.commit().await?;
    Ok(id)
}

/// Links BOM positions `ids` of project `project_id` to variant `variant_id`
/// (and its part), or removes the link with `None`. All or nothing; positions
/// already linked that way stay untouched. Returns the number changed.
pub async fn assign_positions(db: &Db, actor: &Actor, project_id: i64, ids: &[i64], variant_id: Option<i64>) -> Result<i64> {
    if ids.is_empty() {
        return Err(invalid("Keine Positionen ausgewählt"));
    }
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let mut tx = db.begin(&actor.user).await?;
    crud::lock_id_param_for(&mut tx, "projektpos").await?;
    let part_id = match variant_id {
        Some(vid) => {
            let v = crud::lock_ref(&mut tx, "bauteilvariante", vid).await?.ok_or_else(|| not_found(format!("Variante #{vid} nicht gefunden")))?;
            v.int("bauteil_id")
        }
        None => None,
    };
    super::revisions::ensure_editable(&mut tx, project_id).await?;
    let mut n = 0;
    for id in ids {
        // foreign positions are refused before their own project is looked at
        let pp = crud::get_tx(&mut tx, "projektpos", id).await?.ok_or_else(|| not_found(format!("Position #{id} nicht gefunden")))?;
        if pp.int("projekt_id") != Some(project_id) {
            return Err(invalid(format!("Position #{id} gehört nicht zu Projekt #{project_id}")));
        }
        let pp = super::revisions::editable_position(&mut tx, id).await?;
        if pp.int("bauteilvariante_id") == variant_id && pp.int("bauteil_id") == part_id {
            continue;
        }
        let data = crate::data! {"bauteilvariante_id" => Value::from(variant_id), "bauteil_id" => Value::from(part_id)};
        super::revisions::update_position(&mut tx, &pp, data).await?;
        n += 1;
    }
    tx.commit().await?;
    Ok(n)
}

pub async fn delete_position(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    let pp = super::revisions::editable_position(&mut tx, id).await?;
    super::revisions::retire_position(&mut tx, &pp).await?;
    tx.commit().await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// KiCad BOM import
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
pub struct BomImport {
    /// CSV/TSV text as exported by KiCad (BOM or position file).
    #[serde(default)]
    pub csv: String,
    /// KiCad schematic by path (project folder, needs --doc-root); sub-sheets are read too.
    pub schematic: Option<String>,
    /// KiCad schematic content (uploaded file); only this sheet.
    pub schematic_text: Option<String>,
    /// Lines read from a schematic (set by the server, never from the request):
    /// designators stay as they are, no CSV splitting.
    #[serde(skip)]
    pub rows: Option<Vec<BomRow>>,
    /// Remove existing positions of the project first.
    #[serde(default)]
    pub replace: bool,
    /// Column mapping overrides (header names, case-insensitive).
    pub col_reference: Option<String>,
    pub col_value: Option<String>,
    pub col_footprint: Option<String>,
    pub col_quantity: Option<String>,
    pub col_mpn: Option<String>,
    /// Only report what would be imported.
    #[serde(default)]
    pub dry_run: bool,
    /// Line whose BOM is imported: `main` (default, EleLa's `projektpos`) or
    /// a variant's name (its own positions, [`super::linebom`]).
    #[serde(default)]
    pub line: Option<String>,
    /// Commit the schematic was read from (set by the server for a variant).
    #[serde(skip)]
    pub commit: Option<String>,
}

/// One BOM line before matching: all designators of one part type.
#[derive(Debug, Clone, Default)]
pub struct BomRow {
    pub refs: Vec<String>,
    pub value: String,
    pub footprint: String,
    pub mpn: String,
}

#[derive(Debug, Serialize)]
pub struct BomLine {
    pub symbol: String,
    pub wert: String,
    pub gehause: String,
    pub mpn: String,
    pub variante_id: Option<i64>,
    pub bauteil_id: Option<i64>,
    pub match_by: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct BomResult {
    /// Hints from reading a schematic (DNP parts, missing sub-sheets …).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    pub lines: Vec<BomLine>,
    pub imported: usize,
    pub matched: usize,
}

fn find_col(headers: &[String], wanted: Option<&str>, candidates: &[&str]) -> Option<usize> {
    let norm = |s: &str| s.trim().trim_matches('"').to_lowercase();
    if let Some(w) = wanted {
        return headers.iter().position(|h| norm(h) == norm(w));
    }
    candidates
        .iter()
        .find_map(|c| headers.iter().position(|h| norm(h) == *c))
}

/// Splits "C1,C2, C5-C7" style reference lists into single designators.
fn split_refs(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in s.split([',', ' ', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        if let Some((a, b)) = part.split_once('-') {
            let prefix: String = a.chars().take_while(|c| c.is_alphabetic()).collect();
            let na: Option<u32> = a[prefix.len()..].parse().ok();
            let nb: Option<u32> = b.trim_start_matches(prefix.as_str()).parse().ok();
            if let (Some(na), Some(nb)) = (na, nb) {
                if nb >= na && nb - na < 1000 {
                    for n in na..=nb {
                        out.push(format!("{prefix}{n}"));
                    }
                    continue;
                }
            }
        }
        out.push(part.to_string());
    }
    out
}

/// Lines of a KiCad BOM export (CSV/TSV/semicolon).
fn csv_rows(imp: &BomImport) -> Result<Vec<BomRow>> {
    let delim = if imp.csv.lines().next().map(|l| l.contains('\t')).unwrap_or(false) {
        b'\t'
    } else if imp.csv.lines().next().map(|l| l.matches(';').count() > l.matches(',').count()).unwrap_or(false) {
        b';'
    } else {
        b','
    };
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delim)
        .flexible(true)
        .from_reader(imp.csv.as_bytes());
    let headers: Vec<String> = rdr.headers()?.iter().map(|s| s.to_string()).collect();
    let c_ref = find_col(&headers, imp.col_reference.as_deref(), &["reference", "references", "ref", "designator", "refs"])
        .ok_or_else(|| invalid(format!("Spalte für Referenzen nicht gefunden (Spalten: {})", headers.join(", "))))?;
    let c_val = find_col(&headers, imp.col_value.as_deref(), &["value", "val", "wert"]);
    let c_fp = find_col(&headers, imp.col_footprint.as_deref(), &["footprint", "package", "gehäuse", "gehause"]);
    let c_qty = find_col(&headers, imp.col_quantity.as_deref(), &["qty", "quantity", "menge", "anzahl"]);
    let c_mpn = find_col(&headers, imp.col_mpn.as_deref(), &["mpn", "manufacturer_part_number", "manufacturer_pn", "mfr_pn", "mfr. part #", "artikelnr", "part number", "mfr part"]);

    let mut rows = Vec::new();
    for rec in rdr.records() {
        let rec = rec?;
        let get = |c: Option<usize>| c.and_then(|c| rec.get(c)).unwrap_or("").trim().to_string();
        let _ = get(c_qty); // quantity is implied by the number of designators
        rows.push(BomRow {
            refs: split_refs(&get(Some(c_ref))),
            value: get(c_val),
            footprint: get(c_fp).rsplit(':').next().unwrap_or("").to_string(),
            mpn: get(c_mpn),
        });
    }
    Ok(rows)
}

pub async fn import_bom(db: &Db, actor: &Actor, id: i64, imp: &BomImport) -> Result<BomResult> {
    ensure_live(db, id).await?;
    let src = super::linebom::source(db, id, imp.line.as_deref()).await?;
    let rows = match &imp.rows {
        Some(r) => r.clone(),
        None => csv_rows(imp)?,
    };
    let stock = super::bommatch::Stock::load(db).await?;
    let mut lines = Vec::new();
    for BomRow { refs, value, footprint, mpn } in rows {
        // MPN against article numbers, else electrical value / part number + package.
        let hit = stock.find(&value, &footprint, &mpn, refs.first().map(String::as_str).unwrap_or(""));
        let match_by = hit.as_ref().map(|h| h.by.to_string());
        for r in refs {
            lines.push(BomLine {
                symbol: r,
                wert: value.clone(),
                gehause: footprint.clone(),
                mpn: mpn.clone(),
                variante_id: hit.as_ref().and_then(|h| h.variant_id),
                bauteil_id: hit.as_ref().map(|h| h.part_id),
                match_by: match_by.clone(),
            });
        }
    }
    lines.sort_by_cached_key(|l| super::kicad::natural(&l.symbol));
    let matched = lines.iter().filter(|l| l.bauteil_id.is_some()).count();
    if imp.dry_run {
        return Ok(BomResult { warnings: vec![], lines, imported: 0, matched });
    }
    if let Source::Line { .. } = &src {
        super::linebom::store(db, actor, id, &src, &lines, imp.replace, imp.commit.as_deref()).await?;
        return Ok(BomResult { warnings: vec![], imported: lines.len(), matched, lines });
    }
    let mut tx = db.begin(&actor.user).await?;
    super::revisions::ensure_editable(&mut tx, id).await?;
    if imp.replace {
        let current = tx
            .query(
                &format!("SELECT * FROM projektpos pp WHERE pp.Projekt_ID = ? AND {}", super::revisions::CURRENT_POS),
                &[Value::Int(id)],
            )
            .await?;
        for pp in &current {
            super::revisions::retire_position(&mut tx, pp).await?;
        }
    }
    for (i, l) in lines.iter().enumerate() {
        let mut d = crate::data! {
            "projekt_id" => id,
            "symbol" => l.symbol.clone(),
            "wert" => l.wert.clone(),
            "gehause" => l.gehause.chars().take(50).collect::<String>(),
            "bezeichnung" => if l.wert.is_empty() { l.symbol.clone() } else { l.wert.clone() },
            "artikelnr" => if l.mpn.is_empty() { None } else { Some(l.mpn.clone()) },
            "menge" => 1.0,
            "kennz" => (i + 1) as i64,
            "verwandt" => 1,
            "art" => 0,
        };
        if let Some(v) = l.variante_id {
            d.insert("bauteilvariante_id".into(), Value::Int(v));
        }
        if let Some(b) = l.bauteil_id {
            d.insert("bauteil_id".into(), Value::Int(b));
        }
        crud::insert(&mut tx, "projektpos", &d).await?;
    }
    tx.commit().await?;
    Ok(BomResult {
        warnings: vec![],
        imported: lines.len(),
        matched,
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::split_refs;

    #[tokio::test]
    async fn assign() {
        use super::*;
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let ins = |t: &'static str, d: Data| {
            let db = db.clone();
            async move {
                let mut tx = db.begin("t").await.unwrap();
                let id = crud::insert(&mut tx, t, &d).await.unwrap();
                tx.commit().await.unwrap();
                id
            }
        };
        let r10k = ins("bauteil", data! {"tree_typ_id" => 0, "bezeichnung" => "R 10 KOhm"}).await;
        let other = ins("bauteil", data! {"tree_typ_id" => 0, "bezeichnung" => "R 1 KOhm"}).await;
        let v0805 = ins("bauteilvariante", data! {"bauteil_id" => r10k, "bezeichnung" => "0805"}).await;
        let v1k = ins("bauteilvariante", data! {"bauteil_id" => other, "bezeichnung" => "0805"}).await;
        let p = create(&db, &a, data! {"bezeichnung" => "Water Coolant"}).await.unwrap();
        let q = create(&db, &a, data! {"bezeichnung" => "Anderes"}).await.unwrap();
        let r5 = upsert_position(&db, &a, None, data! {"projekt_id" => p, "symbol" => "R5", "wert" => "10k", "gehause" => "R_0805"}).await.unwrap();
        let r6 = upsert_position(&db, &a, None, data! {"projekt_id" => p, "symbol" => "R6", "wert" => "10k", "gehause" => "R_0805"}).await.unwrap();
        let qx = upsert_position(&db, &a, None, data! {"projekt_id" => q, "symbol" => "R1", "wert" => "10k"}).await.unwrap();
        let link = |id: i64| {
            let db = db.clone();
            async move {
                let r = crud::get(&db, "projektpos", id).await.unwrap().unwrap();
                (r.int("bauteilvariante_id"), r.int("bauteil_id"))
            }
        };

        // the loose line of the summary names its positions
        let s = summary(&db, p, 1.0).await.unwrap();
        assert_eq!(s.lines.len(), 1);
        let mut ids = s.lines[0].positions.clone();
        ids.sort_unstable();
        assert_eq!(ids, [r5, r6]);

        assert_eq!(assign_positions(&db, &a, p, &ids, Some(v0805)).await.unwrap(), 2);
        assert_eq!(link(r5).await, (Some(v0805), Some(r10k)));
        assert_eq!(assign_positions(&db, &a, p, &[r5, r6, r5], Some(v0805)).await.unwrap(), 0);
        let s = summary(&db, p, 1.0).await.unwrap();
        assert_eq!((s.lines.len(), s.lines[0].variante_id), (1, Some(v0805)));
        assert!(s.lines[0].positions.is_empty());

        // all or nothing: a position of another project or a missing variant changes nothing
        assert!(assign_positions(&db, &a, p, &[r5, qx], Some(v1k)).await.unwrap_err().to_string().contains("gehört nicht"));
        assert_eq!(link(r5).await, (Some(v0805), Some(r10k)));
        assert!(assign_positions(&db, &a, p, &[r5], Some(9999)).await.is_err());
        assert!(assign_positions(&db, &a, p, &[], Some(v0805)).await.is_err());

        // null removes the link, part included
        assert_eq!(assign_positions(&db, &a, p, &[r6], None).await.unwrap(), 1);
        assert_eq!(link(r6).await, (None, None));

        // editing a position: the part follows the variant, a missing variant is refused
        upsert_position(&db, &a, Some(r6), data! {"bauteilvariante_id" => v1k, "bauteil_id" => r10k}).await.unwrap();
        assert_eq!(link(r6).await, (Some(v1k), Some(other)));
        assert!(upsert_position(&db, &a, Some(r6), data! {"bauteilvariante_id" => 9999}).await.is_err());
        upsert_position(&db, &a, Some(r6), data! {"bauteilvariante_id" => Value::Null}).await.unwrap();
        assert_eq!(link(r6).await, (None, None));

        // frozen projects cannot be changed
        super::super::revisions::freeze(&db, &a, p, &super::super::revisions::NewRevision { version: "1".into(), revision: "A".into(), ..Default::default() }, None).await.unwrap();
        assert!(assign_positions(&db, &a, p, &[r5], None).await.is_err());
    }

    #[tokio::test]
    async fn update_partial_and_name_required() {
        use super::*;
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let p = create(&db, &a, data! {"bezeichnung" => "Netzteil", "beschreibung" => "alt", "auftrag" => "A-1"}).await.unwrap();
        // only the description (inline editing of the header): the other fields stay
        update(&db, &a, p, data! {"beschreibung" => "Zeile 1\nZeile 2"}).await.unwrap();
        let r = crud::get(&db, "projekt", p).await.unwrap().unwrap();
        assert_eq!(r.text("beschreibung").as_deref(), Some("Zeile 1\nZeile 2"));
        assert_eq!(r.text("bezeichnung").as_deref(), Some("Netzteil"));
        assert_eq!(r.text("auftrag").as_deref(), Some("A-1"));
        // the name cannot be emptied: blank, whitespace or null is refused, nothing changes
        for v in [Value::from("".to_string()), Value::from("   ".to_string()), Value::Null] {
            let e = update(&db, &a, p, data! {"bezeichnung" => v, "beschreibung" => "neu"}).await.unwrap_err();
            assert!(e.to_string().contains("Bezeichnung fehlt"), "{e}");
        }
        let r = crud::get(&db, "projekt", p).await.unwrap().unwrap();
        assert_eq!((r.text("bezeichnung").as_deref(), r.text("beschreibung").as_deref()), (Some("Netzteil"), Some("Zeile 1\nZeile 2")));
        update(&db, &a, p, data! {"bezeichnung" => "Netzteil 2"}).await.unwrap();
        assert_eq!(crud::get(&db, "projekt", p).await.unwrap().unwrap().text("bezeichnung").as_deref(), Some("Netzteil 2"));
    }

    #[tokio::test]
    async fn rename_frozen() {
        use super::*;
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let p = create(&db, &a, data! {"bezeichnung" => "Abraham Box", "info" => "alt", "auftrag" => "A-1", "handbuch" => "/srv/projekte/Abraham Box"}).await.unwrap();
        super::super::revisions::freeze(&db, &a, p, &super::super::revisions::NewRevision { version: "2.0".into(), revision: "C".into(), ..Default::default() }, None).await.unwrap();
        let audits = || async {
            db.scalar("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'projekt' AND op = 'U' AND row_id = ? AND username = 'tester'", &[Value::Int(p)]).await.unwrap().as_i64().unwrap()
        };
        let before = audits().await;

        // name, subtitle and description change although frozen; the change is in the audit
        update(&db, &a, p, data! {"bezeichnung" => "PiZero-Audio", "info" => "Netzwerk-Lautsprecher", "beschreibung" => "Zeile 1\nZeile 2"}).await.unwrap();
        let r = crud::get(&db, "projekt", p).await.unwrap().unwrap();
        assert_eq!(r.text("bezeichnung").as_deref(), Some("PiZero-Audio"));
        assert_eq!(r.text("info").as_deref(), Some("Netzwerk-Lautsprecher"));
        assert_eq!(r.text("beschreibung").as_deref(), Some("Zeile 1\nZeile 2"));
        assert!(audits().await > before, "rename of a frozen project is in the audit");
        // still frozen, the folder keeps its name
        assert!(r.int("projektversion_id").is_some());
        assert_eq!(r.text("handbuch").as_deref(), Some("/srv/projekte/Abraham Box"));
        assert!(detail(&db, p).await.unwrap().frozen.is_some());

        // the same validation as a normal rename: the name cannot be emptied
        let e = update(&db, &a, p, data! {"bezeichnung" => "  "}).await.unwrap_err();
        assert!(e.to_string().contains("Bezeichnung fehlt"), "{e}");
        let e = update(&db, &a, p, data! {"bezeichnung" => Value::Null}).await.unwrap_err();
        assert!(e.to_string().contains("Bezeichnung fehlt"), "{e}");
        // the subtitle may be cleared
        update(&db, &a, p, data! {"info" => Value::Null}).await.unwrap();
        assert_eq!(crud::get(&db, "projekt", p).await.unwrap().unwrap().text("info"), None);

        // everything else stays locked, also mixed with a new name (nothing changes then)
        for d in [data! {"auftrag" => "A-2"}, data! {"handbuch" => "/srv/x"}, data! {"bezeichnung" => "Neu", "termin" => "2027-01-01"}] {
            let e = update(&db, &a, p, d).await.unwrap_err();
            assert!(e.to_string().contains("eingefroren"), "{e}");
        }
        let r = crud::get(&db, "projekt", p).await.unwrap().unwrap();
        assert_eq!((r.text("bezeichnung").as_deref(), r.text("auftrag").as_deref()), (Some("PiZero-Audio"), Some("A-1")));

        // an older version row (version copy) cannot be renamed
        let copy = super::super::revisions::unfreeze(&db, &a, p).await.unwrap();
        let e = update(&db, &a, copy, data! {"bezeichnung" => "Alt"}).await.unwrap_err();
        assert!(e.to_string().contains("älterer Versionsstand"), "{e}");

        // a project in the trash cannot be renamed
        let guid = crud::get(&db, "projekt", p).await.unwrap().unwrap().text("idguid").unwrap_or_default();
        let mut tx = db.begin("tester").await.unwrap();
        tx.execute(
            "INSERT INTO elager_projekt_papierkorb (Projekt_ID, Projekt_GUID, Bezeichnung, Schluessel, Geloescht_Am) VALUES (?, ?, 'PiZero-Audio', 'k', '2026-12-21 10:00:00')",
            &[Value::Int(p), Value::Text(guid)],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let e = update(&db, &a, p, data! {"bezeichnung" => "Papierkorb"}).await.unwrap_err();
        assert!(e.to_string().contains("Papierkorb"), "{e}");
        assert_eq!(crud::get(&db, "projekt", p).await.unwrap().unwrap().text("bezeichnung").as_deref(), Some("PiZero-Audio"));
    }

    #[tokio::test]
    async fn tree() {
        use super::*;
        use crate::data;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let esp = create(&db, &a, data! {"bezeichnung" => "ESP32"}).await.unwrap();
        let s3 = create(&db, &a, data! {"bezeichnung" => "S3-Board", "id_id" => esp}).await.unwrap();
        let mini = create(&db, &a, data! {"bezeichnung" => "Mini"}).await.unwrap();
        let dev = create(&db, &a, data! {"bezeichnung" => "Gerät", "typ" => 1}).await.unwrap();
        assert!(create(&db, &a, data! {"bezeichnung" => "X", "id_id" => 999}).await.is_err());
        assert!(create(&db, &a, data! {"bezeichnung" => "Y", "id_id" => "abc"}).await.is_err());
        // id_id 0 = top level, as EleLa stores it
        let top = create(&db, &a, data! {"bezeichnung" => "Oben", "id_id" => 0}).await.unwrap();
        assert_eq!(crud::get(&db, "projekt", top).await.unwrap().unwrap().int("id_id"), None);
        assert!(update(&db, &a, top, data! {"id_id" => "abc"}).await.is_err());
        // a sub-project of a device becomes a device (same tree)
        let dev = create(&db, &a, data! {"bezeichnung" => "Gerät", "typ" => 1}).await.unwrap();
        let sub = create(&db, &a, data! {"bezeichnung" => "Gerät-Teil", "id_id" => dev}).await.unwrap();
        assert_eq!(crud::get(&db, "projekt", sub).await.unwrap().unwrap().int("typ"), Some(1));

        move_to(&db, &a, mini, Some(s3)).await.unwrap();
        let d = detail(&db, mini).await.unwrap();
        let path: Vec<_> = d.pfad.iter().map(|r| r.text("bezeichnung").unwrap()).collect();
        assert_eq!(path, ["ESP32", "S3-Board"]);
        assert_eq!(detail(&db, esp).await.unwrap().kinder.len(), 1);
        assert_eq!(detail(&db, s3).await.unwrap().kinder[0].int("id"), Some(mini));

        // no cycles, no other tree
        assert!(move_to(&db, &a, esp, Some(mini)).await.unwrap_err().to_string().contains("Unterprojekte"));
        assert!(move_to(&db, &a, esp, Some(esp)).await.is_err());
        assert!(move_to(&db, &a, mini, Some(dev)).await.unwrap_err().to_string().contains("Typ"));

        // frozen projects can be moved, but not edited
        super::super::revisions::freeze(&db, &a, mini, &super::super::revisions::NewRevision { version: "1".into(), revision: "A".into(), ..Default::default() }, None).await.unwrap();
        move_to(&db, &a, mini, None).await.unwrap();
        update(&db, &a, mini, data! {"id_id" => esp}).await.unwrap();
        assert!(update(&db, &a, mini, data! {"auftrag" => "x"}).await.is_err());
        assert_eq!(crud::get(&db, "projekt", mini).await.unwrap().unwrap().int("id_id"), Some(esp));

        // version copies are not listed and cannot be parents
        let copy = super::super::revisions::unfreeze(&db, &a, mini).await.unwrap();
        assert!(list(&db, None).await.unwrap().iter().all(|r| r.int("id") != Some(copy)));
        assert!(move_to(&db, &a, s3, Some(copy)).await.is_err());
        assert!(move_to(&db, &a, copy, None).await.is_err());
    }

    #[test]
    fn parent_numbers() {
        use super::parent_arg;
        use crate::db::Value;
        assert_eq!(parent_arg(&Value::Int(3)).unwrap(), Some(3));
        assert_eq!(parent_arg(&Value::Float(4.0)).unwrap(), Some(4));
        assert_eq!(parent_arg(&Value::Int(0)).unwrap(), None);
        assert_eq!(parent_arg(&Value::Null).unwrap(), None);
        assert!(parent_arg(&Value::Float(2.7)).is_err());
        assert!(parent_arg(&Value::Bool(true)).is_err());
        assert!(parent_arg(&Value::Int(-1)).is_err());
    }

    #[test]
    fn refs() {
        assert_eq!(split_refs("C1, C2,C5-C7"), vec!["C1", "C2", "C5", "C6", "C7"]);
        assert_eq!(split_refs("R1 R2"), vec!["R1", "R2"]);
    }
}
