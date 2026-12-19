// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Storage location of a project, two kinds:
//!
//! * **Projektkiste** – where the project lives (boards, samples, housing):
//!   EleLa's `projekt.Kiste_ID`, with an optional compartment (`Fach`) that
//!   EleLa has no column for (`elager_projekt_lagerort`, extension v46).
//! * **Bestückerkiste** – the kitting box, where the material for building the
//!   project is collected: EleLa's `projekt.BKiste_ID`. Its status
//!   `projekt.BKisteStatus` is EleLa's; its values are not documented, so
//!   ElagER shows it and never writes it.
//!
//! A sub-project without an own value inherits each of the two from the
//! nearest parent that has one (`projekt.ID_ID`, walked up). An older version
//! row (`ID_ID_Version`) stands for its project.
//!
//! Kitting ([`kit`]): the material of the BOM for N boards is moved from the
//! storage places into the kitting box with the usual transfer
//! ([`super::stock::transfer`]), so every move is journaled like any other.
//! Preview first; booked only on request.

use super::projects::{ensure_live, not_trashed, Source};
use super::stock;
use super::{invalid, not_found, Actor};
use crate::db::crud;
use crate::db::ddl_location::{FACH_MAX, TABLE};
use crate::db::{Db, Row, RowExt, Schema, Tx, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// Deepest project tree followed when inheriting (guards against cycles).
const MAX_DEPTH: usize = 64;

/// Whether the compartment table exists (extension v46).
pub fn available(schema: &Schema) -> bool {
    schema.has_table(TABLE)
}

/// The project a parent inherits from (shown as „über <Projekt>“).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Via {
    pub projekt_id: i64,
    pub bezeichnung: String,
}

/// One storage location: box, compartment (Projektkiste only), EleLa's status
/// (Bestückerkiste only) and a readable text.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Spot {
    pub kiste_id: i64,
    /// Name of the box (None: the box no longer exists).
    pub kiste: Option<String>,
    /// `kiste.Lagerort` of the box (where the box stands).
    pub kiste_lagerort: Option<String>,
    /// QR code of the box label.
    pub code: String,
    pub fach: Option<String>,
    /// `projekt.BKisteStatus` (Bestückerkiste only), read only.
    pub status: Option<i64>,
    /// „Kiste 12 Fach 3“
    pub text: String,
}

/// A location of a project: its own value, the one in effect (own or
/// inherited) and the project it is inherited from.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Place {
    pub eigen: Option<Spot>,
    pub wirksam: Option<Spot>,
    /// Set when `wirksam` comes from a parent project.
    pub ueber: Option<Via>,
}

/// Both locations of a project.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Locations {
    pub projektkiste: Place,
    pub bestueckerkiste: Place,
}

impl Locations {
    /// One line for the project label: the Projektkiste in effect („Lagerort:
    /// Kiste 12 Fach 3“), empty without one.
    pub fn label_line(&self) -> String {
        self.projektkiste.wirksam.as_ref().map(|s| format!("Lagerort: {}", s.text)).unwrap_or_default()
    }
}

fn spot_text(kiste_id: i64, kiste: &Option<String>, fach: &Option<String>) -> String {
    let k = kiste.as_ref().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).unwrap_or_else(|| format!("Kiste #{kiste_id}"));
    match fach {
        Some(f) => format!("{k} Fach {f}"),
        None => k,
    }
}

fn box_id(v: Option<i64>) -> Option<i64> {
    v.filter(|k| *k > 0)
}

/// The project rows the locations are read from: `p` with box names and the
/// compartment (when the table exists).
fn row_sql(schema: &Schema) -> String {
    let (fach, join) = match available(schema) {
        true => (
            "l.Fach AS kiste_fach",
            format!(" LEFT JOIN {TABLE} l ON l.Projekt_ID = p.ID AND COALESCE(l.Projekt_GUID, '') = TRIM(COALESCE(p.IDGUID, ''))"),
        ),
        false => ("NULL AS kiste_fach", String::new()),
    };
    format!(
        "SELECT p.ID, p.ID_ID, p.ID_ID_Version, p.Bezeichnung, p.Kiste_ID, p.BKiste_ID, p.BKisteStatus, \
         k.Bezeichnung AS kiste, k.Lagerort AS kiste_lagerort, b.Bezeichnung AS bkiste, b.Lagerort AS bkiste_lagerort, {fach} \
         FROM projekt p LEFT JOIN kiste k ON k.ID = p.Kiste_ID LEFT JOIN kiste b ON b.ID = p.BKiste_ID{join} WHERE p.ID = ?"
    )
}

fn project_spot(r: &Row) -> Option<Spot> {
    let id = box_id(r.int("kiste_id"))?;
    let kiste = r.text("kiste");
    let fach = stock::norm_fach(r.text("kiste_fach"));
    Some(Spot { kiste_id: id, text: spot_text(id, &kiste, &fach), kiste, kiste_lagerort: r.text("kiste_lagerort"), code: format!("EL-K{id}"), fach, status: None })
}

fn kitting_spot(r: &Row) -> Option<Spot> {
    let id = box_id(r.int("bkiste_id"))?;
    let kiste = r.text("bkiste");
    Some(Spot {
        kiste_id: id,
        text: spot_text(id, &kiste, &None),
        kiste,
        kiste_lagerort: r.text("bkiste_lagerort"),
        code: format!("EL-K{id}"),
        fach: None,
        status: r.int("bkistestatus"),
    })
}

/// The project whose locations project `id` uses: an older version row
/// stands for its original.
async fn owner_id(db: &Db, id: i64) -> Result<i64> {
    let p = ensure_live(db, id).await?;
    Ok(p.int("id_id_version").filter(|o| *o > 0).unwrap_or(id))
}

/// Both locations of project `id`, own and in effect (inherited from the
/// nearest parent with a value, per kind).
pub async fn get(db: &Db, id: i64) -> Result<Locations> {
    let id = owner_id(db, id).await?;
    let sql = row_sql(&*db.schema().await);
    let mut out = Locations::default();
    let mut seen = Vec::new();
    let mut next = Some(id);
    while let Some(pid) = next {
        if seen.len() >= MAX_DEPTH || seen.contains(&pid) {
            break;
        }
        seen.push(pid);
        let Some(r) = db.query_one(&sql, &[Value::Int(pid)]).await? else { break };
        let via = (pid != id).then(|| Via { projekt_id: pid, bezeichnung: r.text("bezeichnung").unwrap_or_default() });
        if pid == id {
            out.projektkiste.eigen = project_spot(&r);
            out.bestueckerkiste.eigen = kitting_spot(&r);
        }
        if out.projektkiste.wirksam.is_none() {
            if let Some(s) = project_spot(&r) {
                out.projektkiste.wirksam = Some(s);
                out.projektkiste.ueber = via.clone();
            }
        }
        if out.bestueckerkiste.wirksam.is_none() {
            if let Some(s) = kitting_spot(&r) {
                out.bestueckerkiste.wirksam = Some(s);
                out.bestueckerkiste.ueber = via;
            }
        }
        if out.projektkiste.wirksam.is_some() && out.bestueckerkiste.wirksam.is_some() {
            break;
        }
        next = box_id(r.int("id_id"));
    }
    Ok(out)
}

/// Changes of the locations: an absent field stays, `null` clears it.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct LocationInput {
    /// Projektkiste (`projekt.Kiste_ID`); a new box clears the compartment
    /// unless one is given.
    #[serde(default, deserialize_with = "present")]
    pub kiste_id: Option<Option<i64>>,
    /// Compartment in the Projektkiste (needs a Projektkiste of the project itself).
    #[serde(default, deserialize_with = "present")]
    pub fach: Option<Option<String>>,
    /// Bestückerkiste (`projekt.BKiste_ID`).
    #[serde(default, deserialize_with = "present")]
    pub bkiste_id: Option<Option<i64>>,
}

impl LocationInput {
    pub fn is_empty(&self) -> bool {
        self.kiste_id.is_none() && self.fach.is_none() && self.bkiste_id.is_none()
    }
}

/// A present field (also `null`) becomes `Some(..)`, an absent one stays `None`.
fn present<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(d: D) -> std::result::Result<Option<Option<T>>, D::Error> {
    Ok(Some(<Option<T> as serde::Deserialize>::deserialize(d)?))
}

/// Sets the locations of project `id` (an older version row: of its project).
/// The location is organisation, not content of a version: allowed on frozen
/// projects too (like moving it in the tree).
pub async fn set(db: &Db, actor: &Actor, id: i64, input: &LocationInput) -> Result<()> {
    if input.is_empty() {
        return Ok(());
    }
    let id = owner_id(db, id).await?;
    let mut tx = db.begin(&actor.user).await?;
    set_in_tx(&mut tx, id, input).await?;
    tx.commit().await
}

/// [`set`] inside a transaction (project `id` is an original row).
pub async fn set_in_tx(tx: &mut Tx, id: i64, input: &LocationInput) -> Result<()> {
    if input.is_empty() {
        return Ok(());
    }
    let p = crud::lock_row(tx, "projekt", id).await?.ok_or_else(|| not_found(format!("Projekt #{id} nicht gefunden")))?;
    if super::projects::trashed_tx(tx, &p).await? {
        return Err(super::projects::in_trash(id, p.text("bezeichnung")));
    }
    let mut data = crud::Data::new();
    for (key, v) in [("kiste_id", input.kiste_id), ("bkiste_id", input.bkiste_id)] {
        let Some(v) = v else { continue };
        match v {
            Some(k) if k > 0 => {
                crud::lock_box(tx, k).await?;
                data.insert(key.into(), Value::Int(k));
            }
            Some(_) => return Err(invalid("Kiste: eine gültige Kisten-ID angeben (oder null zum Leeren)")),
            None => {
                let v = tx.schema.coerce("projekt", key, Value::Null);
                data.insert(key.into(), v);
            }
        }
    }
    let old_box = box_id(p.int("kiste_id"));
    let new_box = match input.kiste_id {
        Some(v) => v,
        None => old_box,
    };
    // the compartment belongs to the box: a new or cleared box takes it along
    let fach: Option<Option<String>> = match (&input.fach, input.kiste_id) {
        (Some(f), _) => Some(stock::norm_fach(f.clone())),
        (None, Some(_)) if new_box != old_box || new_box.is_none() => Some(None),
        (None, _) => None,
    };
    if let Some(Some(f)) = &fach {
        let Some(k) = new_box else {
            return Err(invalid("Ein Fach braucht eine eigene Projektkiste des Projekts"));
        };
        if f.chars().count() > FACH_MAX as usize {
            return Err(invalid(format!("Fach: höchstens {FACH_MAX} Zeichen")));
        }
        if !available(&tx.schema) {
            return Err(invalid("Das Fach der Projektkiste braucht die ElagER-Erweiterung v46 (ElagER einmal mit beschreibbarer Datenbank starten)"));
        }
        super::fachraster::check_place(tx, k, Some(f)).await?;
    }
    if !data.is_empty() {
        crud::update(tx, "projekt", id, &data).await?;
    }
    if let Some(f) = fach {
        if available(&tx.schema) {
            tx.execute(&format!("DELETE FROM {TABLE} WHERE Projekt_ID = ?"), &[Value::Int(id)]).await?;
            if let Some(f) = f {
                let guid = p.text("idguid").map(|g| g.trim().to_string()).unwrap_or_default();
                tx.execute(
                    &format!("INSERT INTO {TABLE} (Projekt_ID, Projekt_GUID, Fach) VALUES (?, ?, ?)"),
                    &[Value::Int(id), Value::Text(guid), Value::Text(f)],
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// A project that uses a box as Projektkiste or Bestückerkiste (own value).
#[derive(Debug, Clone, Serialize)]
pub struct BoxProject {
    pub projekt_id: i64,
    pub bezeichnung: String,
    /// `projektkiste` or `bestueckerkiste`
    pub rolle: &'static str,
    pub fach: Option<String>,
    /// `projekt.BKisteStatus` (Bestückerkiste only)
    pub status: Option<i64>,
    /// Number of direct sub-projects without an own value of this kind, which
    /// inherit it.
    pub erben: i64,
}

/// The projects that use box `kiste_id` as Projektkiste or Bestückerkiste
/// (their own value; projects in the trash and older version rows left out).
pub async fn projects_of_box(db: &Db, kiste_id: i64) -> Result<Vec<BoxProject>> {
    let schema = db.schema().await.clone();
    let (fach, join) = match available(&schema) {
        true => (
            "l.Fach AS fach",
            format!(" LEFT JOIN {TABLE} l ON l.Projekt_ID = p.ID AND COALESCE(l.Projekt_GUID, '') = TRIM(COALESCE(p.IDGUID, ''))"),
        ),
        false => ("NULL AS fach", String::new()),
    };
    let live = not_trashed(&schema, "p");
    let ct = not_trashed(&schema, "c");
    let mut out = Vec::new();
    for (rolle, col) in [("projektkiste", "Kiste_ID"), ("bestueckerkiste", "BKiste_ID")] {
        let rows = db
            .query(
                &format!(
                    "SELECT p.ID, p.Bezeichnung, p.BKisteStatus, {fach}, \
                     (SELECT COUNT(*) FROM projekt c WHERE c.ID_ID = p.ID AND c.ID_ID_Version IS NULL AND (c.{col} IS NULL OR c.{col} <= 0){ct}) AS erben \
                     FROM projekt p{join} WHERE p.{col} = ? AND p.ID_ID_Version IS NULL{live} ORDER BY p.Bezeichnung"
                ),
                &[Value::Int(kiste_id)],
            )
            .await?;
        for r in rows {
            out.push(BoxProject {
                projekt_id: r.int("id").unwrap_or(0),
                bezeichnung: r.text("bezeichnung").unwrap_or_default(),
                rolle,
                fach: if rolle == "projektkiste" { stock::norm_fach(r.text("fach")) } else { None },
                status: if rolle == "bestueckerkiste" { r.int("bkistestatus") } else { None },
                erben: r.int("erben").unwrap_or(0),
            });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Kitting: material into the Bestückerkiste
// ---------------------------------------------------------------------------

/// One planned move from a storage place into the kitting box.
#[derive(Debug, Clone, Serialize)]
pub struct KitMove {
    pub von_bauteilkiste_id: i64,
    pub von_kiste_id: Option<i64>,
    /// „Kiste 3 Fach 12“ / „ohne Kiste“
    pub von: String,
    pub menge: f64,
}

/// One BOM line (per variant) of the kitting.
#[derive(Debug, Clone, Serialize)]
pub struct KitLine {
    pub variante_id: i64,
    pub bauteil_id: Option<i64>,
    pub bezeichnung: String,
    pub designators: Vec<String>,
    /// Pieces needed for the boards.
    pub bedarf: f64,
    /// Already in the project's place in the kitting box.
    pub schon_da: f64,
    /// Pieces to move (planned, or moved when booked).
    pub umlagern: f64,
    /// Pieces that are not in stock anywhere else (never invented).
    pub fehlt: f64,
    /// Target place in the kitting box (None: created when booking).
    pub ziel_bauteilkiste_id: Option<i64>,
    pub ziel_fach: Option<String>,
    /// The target is a place without a project: it is assigned to the
    /// project when booking, so no other project counts its material.
    #[serde(skip)]
    ziel_frei: bool,
    pub moves: Vec<KitMove>,
    /// Why the line cannot be kitted (it is skipped when booking).
    pub problem: Option<String>,
    /// When booked: the error that stopped this line (moves before it are booked).
    pub fehler: Option<String>,
}

/// Result of [`kit`]: the plan (preview) or what was booked.
#[derive(Debug, Clone, Serialize)]
pub struct KitResult {
    pub projekt_id: i64,
    pub boards: f64,
    pub kiste_id: i64,
    pub kiste: String,
    /// The kitting box is inherited from this project.
    pub ueber: Option<Via>,
    pub gebucht: bool,
    pub lines: Vec<KitLine>,
    /// Positions without a linked variant (cannot be kitted).
    pub unlinked: Vec<Row>,
    /// Nothing missing, no problem, no unlinked position.
    pub complete: bool,
    /// Number of transfers (planned or booked).
    pub umlagerungen: usize,
}

fn place_text(kiste_id: Option<i64>, kiste: Option<String>, fach: Option<String>) -> String {
    match kiste_id {
        None => match fach {
            Some(f) => format!("ohne Kiste Fach {f}"),
            None => "ohne Kiste".into(),
        },
        Some(k) => spot_text(k, &kiste, &fach),
    }
}

/// Plans the kitting of project `id` for `boards` boards (main BOM): per
/// variant need = Σ quantity × boards, less what the project's place in the
/// kitting box already holds; the rest comes from the variant's available
/// places (EleLa's rules: not from entries with status 1/4, not from boxes
/// with status 5–8; never from the kitting box itself nor from any project's
/// kitting box, whose material is already kitted), the fullest first.
pub async fn kit_plan(db: &Db, id: i64, boards: f64) -> Result<KitResult> {
    if !(boards.is_finite() && boards > 0.0) {
        return Err(invalid("Anzahl Platinen muss größer 0 sein"));
    }
    let id = owner_id(db, id).await?;
    let loc = get(db, id).await?;
    let Some(bk) = loc.bestueckerkiste.wirksam.clone() else {
        return Err(invalid(format!("Projekt #{id} hat keine Bestückerkiste (auch nicht über ein übergeordnetes Projekt) – erst eine festlegen")));
    };
    if bk.kiste.is_none() {
        return Err(not_found(format!("Die Bestückerkiste #{} gibt es nicht mehr", bk.kiste_id)));
    }
    let need = super::projects::availability_in(db, id, &Source::Main, boards).await?;
    let mut lines = Vec::new();
    for n in need.lines {
        let Some(vid) = n.variante_id else { continue };
        let mut line = KitLine {
            variante_id: vid,
            bauteil_id: n.bauteil_id,
            bezeichnung: n.bezeichnung.clone(),
            designators: n.designators.clone(),
            bedarf: n.need,
            schon_da: 0.0,
            umlagern: 0.0,
            fehlt: 0.0,
            ziel_bauteilkiste_id: None,
            ziel_fach: None,
            ziel_frei: false,
            moves: vec![],
            problem: None,
            fehler: None,
        };
        // the target: the project's place of the variant in the kitting box,
        // else its only place there without a project, else a new one
        let places = db
            .query(
                "SELECT ID, Lagernr, Menge, Projekt_ID FROM bauteilkiste WHERE BauteilVariante_ID = ? AND Kiste_ID = ? ORDER BY ID",
                &[Value::Int(vid), Value::Int(bk.kiste_id)],
            )
            .await?;
        let own: Vec<&Row> = places.iter().filter(|r| r.int("projekt_id") == Some(id)).collect();
        let free: Vec<&Row> = places.iter().filter(|r| box_id(r.int("projekt_id")).is_none()).collect();
        let target = match (own.first(), free.len()) {
            (Some(t), _) => Some(*t),
            (None, 1) => Some(free[0]),
            (None, 0) if places.is_empty() => None,
            _ => {
                let others: Vec<String> = places
                    .iter()
                    .filter_map(|r| box_id(r.int("projekt_id")).filter(|p| *p != id).map(|p| format!("#{p}")))
                    .collect();
                line.problem = Some(match others.is_empty() {
                    true => "liegt in der Bestückerkiste in mehreren Fächern ohne Projekt – Zielplatz unklar, bitte von Hand umlagern".to_string(),
                    false => format!("hat in der Bestückerkiste schon einen Platz für Projekt {} – Zielplatz unklar, bitte von Hand umlagern", others.join(", ")),
                });
                lines.push(line);
                continue;
            }
        };
        if let Some(t) = target {
            let fach = stock::norm_fach(t.text("lagernr"));
            // the transfer finds its target by box and compartment: another place
            // of the variant with the same compartment would take the material
            // (and the next run would count the target as empty again)
            if places.iter().any(|r| r.int("id") != t.int("id") && stock::norm_fach(r.text("lagernr")) == fach) {
                line.problem = Some(format!(
                    "liegt in der Bestückerkiste mehrfach im Fach „{}“ – Zielplatz unklar, bitte von Hand umlagern",
                    fach.as_deref().unwrap_or("ohne Fach")
                ));
                lines.push(line);
                continue;
            }
            line.ziel_bauteilkiste_id = t.int("id");
            line.ziel_fach = fach;
            line.ziel_frei = box_id(t.int("projekt_id")).is_none();
            line.schon_da = t.float("menge").unwrap_or(0.0).max(0.0);
        }
        let mut rest = (line.bedarf - line.schon_da).max(0.0);
        let sources = db
            .query(
                &format!(
                    "SELECT e.ID, e.Kiste_ID, e.Lagernr, e.Menge, o.Bezeichnung AS kiste FROM bauteilkiste e LEFT JOIN kiste o ON o.ID = e.Kiste_ID \
                     WHERE e.BauteilVariante_ID = ? AND e.Menge > 0 AND (e.Kiste_ID IS NULL OR e.Kiste_ID <> ?) \
                     AND (e.Kiste_ID IS NULL OR e.Kiste_ID NOT IN (SELECT q.BKiste_ID FROM projekt q WHERE q.BKiste_ID IS NOT NULL)) \
                     AND (e.Status IS NULL OR e.Status NOT IN {}) AND (o.Status IS NULL OR o.Status NOT IN {}) \
                     ORDER BY e.Menge DESC, e.ID",
                    super::codes::KISTE_EINTRAG_NICHT_VERFUEGBAR,
                    super::codes::KISTE_NICHT_VERFUEGBAR
                ),
                &[Value::Int(vid), Value::Int(bk.kiste_id)],
            )
            .await?;
        for s in sources {
            if rest <= 1e-9 {
                break;
            }
            let have = s.float("menge").unwrap_or(0.0);
            let take = have.min(rest);
            if take <= 1e-9 {
                continue;
            }
            let kid = box_id(s.int("kiste_id"));
            line.moves.push(KitMove {
                von_bauteilkiste_id: s.int("id").unwrap_or(0),
                von_kiste_id: kid,
                von: place_text(kid, s.text("kiste"), stock::norm_fach(s.text("lagernr"))),
                menge: take,
            });
            line.umlagern += take;
            rest -= take;
        }
        line.fehlt = if rest > 1e-9 { rest } else { 0.0 };
        lines.push(line);
    }
    let umlagerungen = lines.iter().map(|l| l.moves.len()).sum();
    let complete = need.unlinked.is_empty() && lines.iter().all(|l| l.fehlt <= 0.0 && l.problem.is_none());
    Ok(KitResult {
        projekt_id: id,
        boards,
        kiste_id: bk.kiste_id,
        kiste: bk.text.clone(),
        ueber: loc.bestueckerkiste.ueber.clone(),
        gebucht: false,
        lines,
        unlinked: need.unlinked,
        complete,
        umlagerungen,
    })
}

/// Kitting of project `id` for `boards` boards: without `confirm` only the
/// plan ([`kit_plan`], nothing booked). With `confirm` the plan is made again
/// from the current stock and booked: per line the target place is created
/// when missing (in the kitting box, `Projekt_ID` = the project) and each move
/// is a transfer ([`stock::transfer`], journaled as usual). Lines with a
/// problem are skipped; shortfalls stay listed; an error stops only its line
/// (moves booked before it stay booked and are listed).
pub async fn kit(db: &Db, actor: &Actor, id: i64, boards: f64, confirm: bool) -> Result<KitResult> {
    let mut plan = kit_plan(db, id, boards).await?;
    if !confirm {
        return Ok(plan);
    }
    let bk = plan.kiste_id;
    let pid = plan.projekt_id;
    let mut booked = 0usize;
    for line in plan.lines.iter_mut() {
        if line.problem.is_some() || line.moves.is_empty() {
            continue;
        }
        if let (true, Some(t)) = (line.ziel_frei, line.ziel_bauteilkiste_id) {
            // the free place becomes the project's (only while still free)
            if let Err(e) = claim_place(db, actor, t, pid).await {
                line.fehler = Some(format!("Zielplatz nicht dem Projekt zugeordnet: {e}"));
                line.fehlt += line.umlagern;
                line.umlagern = 0.0;
                line.moves.clear();
                continue;
            }
        }
        if line.ziel_bauteilkiste_id.is_none() {
            match stock::create_project_entry(db, actor, line.variante_id, bk, None, pid).await {
                Ok(t) => line.ziel_bauteilkiste_id = Some(t),
                Err(e) => {
                    line.fehler = Some(format!("Zielplatz nicht angelegt: {e}"));
                    line.fehlt += line.umlagern;
                    line.umlagern = 0.0;
                    line.moves.clear();
                    continue;
                }
            }
        }
        let mut done = Vec::new();
        let mut moved = 0.0;
        for m in std::mem::take(&mut line.moves) {
            match stock::transfer(db, actor, m.von_bauteilkiste_id, bk, m.menge, line.ziel_fach.clone()).await {
                Ok(_) => {
                    moved += m.menge;
                    done.push(m);
                }
                Err(e) => {
                    line.fehler = Some(format!("Umlagern von {} abgebrochen: {e}", m.von));
                    break;
                }
            }
        }
        // what was not moved counts as missing in the result
        line.fehlt += line.umlagern - moved;
        line.umlagern = moved;
        booked += done.len();
        line.moves = done;
    }
    plan.gebucht = true;
    plan.umlagerungen = booked;
    plan.complete = plan.unlinked.is_empty() && plan.lines.iter().all(|l| l.fehlt <= 1e-9 && l.problem.is_none() && l.fehler.is_none());
    Ok(plan)
}

/// Assigns the free place `id` (no `Projekt_ID`) to project `pid`; refused
/// when another project took it meanwhile.
async fn claim_place(db: &Db, actor: &Actor, id: i64, pid: i64) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    let r = crud::lock_row(&mut tx, "bauteilkiste", id).await?.ok_or_else(|| not_found(format!("Lagereintrag #{id} nicht gefunden")))?;
    match box_id(r.int("projekt_id")) {
        Some(p) if p == pid => {}
        Some(p) => return Err(super::conflict(format!("Lagereintrag #{id} gehört inzwischen zu Projekt #{p}"))),
        None => {
            crud::update(&mut tx, "bauteilkiste", id, &crate::data! {"projekt_id" => pid}).await?;
        }
    }
    tx.commit().await
}

#[cfg(test)]
#[path = "projectlocation_tests.rs"]
mod tests;
