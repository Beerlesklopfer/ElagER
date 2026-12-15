// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reserve stock (Reservelager, Massenlager): when a compartment cannot hold all
//! pieces of a part, the rest goes into a bag in a bulk store.
//!
//! - Every storage place (`bauteilkiste`) may carry a maximum quantity
//!   (`elager_lagerplatz.Hoechstmenge`). A booking in with split fills the place up
//!   to it and books the rest onto the variant's reserve place.
//! - Any box can be flagged as reserve store (`elager_reservekiste`); several are
//!   possible. A reserve place remembers its home place (`Stammplatz_ID`), the
//!   place it refills. Without a reserve place yet the split creates one in the
//!   reserve box chosen.
//! - The bag in the bulk store gets a label (art `reserve`): part, variant,
//!   quantity, booking date, home place, a hint and the QR code `EL-R<reserve
//!   place>` that opens the transfer reserve → home place with a suggested quantity.
//! - Refilling is an ordinary transfer (journaled, `stock::transfer`).
//!
//! The data lives in ElageR's own tables (extension v22); EleLa's tables stay as
//! they are. A row counts only while the GUIDs it stores match its owners (a place
//! or box deleted elsewhere never hands its data to a new row with the same ID).

use super::render::{Job, KanbanRow, Layout};
use super::stock::{self, Booking, BookingResult};
use super::{conflict, invalid, not_found, Actor};
use crate::db::{crud, Db, Row, RowExt, Tx, Value, BUSY_MSG};
use anyhow::Result;
use serde::{Deserialize, Serialize};

/// ElageR's data of a storage place: maximum quantity, home place of a reserve place.
pub const PLACES: &str = "elager_lagerplatz";
/// Boxes flagged as reserve store.
pub const BOXES: &str = "elager_reservekiste";
/// Prefix of the code on a reserve label: `EL-R<reserve place id>`.
pub const CODE_PREFIX: &str = "EL-R";
/// The hint printed on every reserve label.
pub const HINT: &str = "Reserve – Entnahme nur per Umbuchung auf den Stammplatz, nicht als Verbrauch buchen";

const EPS: f64 = 1e-9;

/// A place row of `elager_lagerplatz` (alias `l`) joined with its place `k` counts
/// only while the stored GUID matches.
const VALID_PLACE: &str = "(l.Bauteilkiste_GUID IS NULL OR TRIM(l.Bauteilkiste_GUID) = TRIM(k.IDGUID))";
/// Its home place `h` likewise.
const VALID_HOME: &str = "(l.Stammplatz_GUID IS NULL OR TRIM(l.Stammplatz_GUID) = TRIM(h.IDGUID))";

/// Quantities rounded to thousandths: no 0.30000000000000004 in the journal.
fn round(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Splits `n` pieces booked into a place holding `stock`, with the maximum `max`:
/// (onto the place, into the reserve). Without a maximum everything goes onto the
/// place; a place already full sends everything into the reserve.
pub fn split(stock: f64, max: Option<f64>, n: f64) -> (f64, f64) {
    if !n.is_finite() || n <= 0.0 {
        return (n, 0.0);
    }
    let Some(m) = max.filter(|m| m.is_finite() && *m >= 0.0) else { return (n, 0.0) };
    let room = (m - stock.max(0.0)).max(0.0);
    let home = round(n.min(room));
    (home, round(n - home))
}

/// The quantity a refill should move from a reserve holding `reserve` onto a home
/// place holding `home` with the maximum `max`: what fits, at most what the reserve has.
pub fn suggest_refill(reserve: f64, home: f64, max: Option<f64>) -> f64 {
    let have = reserve.max(0.0);
    round(match max.filter(|m| m.is_finite() && *m >= 0.0) {
        Some(m) => have.min((m - home.max(0.0)).max(0.0)),
        None => have,
    })
}

/// The code on a reserve label.
pub fn code(reserve_place_id: i64) -> String {
    format!("{CODE_PREFIX}{reserve_place_id}")
}

/// „Allit Sorter 5 · Fach 27h“: a place as printed on a label.
pub fn short_place(kiste: Option<&str>, lagernr: Option<&str>) -> String {
    let b = kiste.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("ohne Kiste");
    match lagernr.map(str::trim).filter(|s| !s.is_empty()) {
        Some(f) => format!("{b} · Fach {f}"),
        None => b.to_string(),
    }
}

fn tables_missing() -> anyhow::Error {
    invalid("Die Tabellen des Reservelagers fehlen (ElageR-Erweiterung v22 nicht installiert: elager db install bzw. Neustart von serve)")
}

fn need_tables(schema: &crate::db::Schema) -> Result<()> {
    if schema.has_table(PLACES) && schema.has_table(BOXES) {
        Ok(())
    } else {
        Err(tables_missing())
    }
}

/// ElageR's data of one place.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extra {
    pub hoechstmenge: Option<f64>,
    pub stammplatz_id: Option<i64>,
}

async fn extra_tx(tx: &mut Tx, place: i64) -> Result<Extra> {
    if !tx.schema.has_table(PLACES) {
        return Ok(Extra::default());
    }
    let r = tx
        .query_one(
            &format!(
                "SELECT l.Hoechstmenge AS hoechst, CASE WHEN h.ID IS NOT NULL AND {VALID_HOME} THEN h.ID END AS stamm \
                 FROM {PLACES} l JOIN bauteilkiste k ON k.ID = l.Bauteilkiste_ID LEFT JOIN bauteilkiste h ON h.ID = l.Stammplatz_ID \
                 WHERE l.Bauteilkiste_ID = ? AND {VALID_PLACE}"
            ),
            &[Value::Int(place)],
        )
        .await?;
    Ok(r.map(|r| Extra { hoechstmenge: r.float("hoechst"), stammplatz_id: r.int("stamm") }).unwrap_or_default())
}

async fn guid_of(tx: &mut Tx, table: &str, id: i64) -> Result<Option<String>> {
    Ok(tx
        .query_one(&format!("SELECT IDGUID AS g FROM {table} WHERE ID = ?"), &[Value::Int(id)])
        .await?
        .and_then(|r| r.text("g"))
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty()))
}

/// Replaces the row of `place` (also an invalid one left behind) by `e`; nothing set: no row.
async fn write_extra(tx: &mut Tx, place: i64, e: &Extra) -> Result<()> {
    need_tables(&tx.schema)?;
    tx.execute(&format!("DELETE FROM {PLACES} WHERE Bauteilkiste_ID = ?"), &[Value::Int(place)]).await?;
    if e.hoechstmenge.is_none() && e.stammplatz_id.is_none() {
        return Ok(());
    }
    let pg = guid_of(tx, "bauteilkiste", place).await?;
    let hg = match e.stammplatz_id {
        Some(h) => guid_of(tx, "bauteilkiste", h).await?,
        None => None,
    };
    let c = |col: &str, v: Value| tx.schema.coerce(PLACES, col, v);
    let params = [
        c("bauteilkiste_id", Value::Int(place)),
        c("bauteilkiste_guid", Value::from(pg)),
        c("hoechstmenge", Value::from(e.hoechstmenge)),
        c("stammplatz_id", Value::from(e.stammplatz_id)),
        c("stammplatz_guid", Value::from(hg)),
    ];
    tx.execute(
        &format!("INSERT INTO {PLACES} (Bauteilkiste_ID, Bauteilkiste_GUID, Hoechstmenge, Stammplatz_ID, Stammplatz_GUID) VALUES (?, ?, ?, ?, ?)"),
        &params,
    )
    .await?;
    Ok(())
}

/// A place leaves (deleted by ElageR): its own row goes, reserve places that
/// refilled it lose their home place.
pub(crate) async fn forget_place(tx: &mut Tx, place: i64) -> Result<()> {
    if !tx.schema.has_table(PLACES) {
        return Ok(());
    }
    let p = [Value::Int(place)];
    tx.execute(&format!("DELETE FROM {PLACES} WHERE Bauteilkiste_ID = ?"), &p).await?;
    tx.execute(&format!("DELETE FROM {PLACES} WHERE Stammplatz_ID = ? AND Hoechstmenge IS NULL"), &p).await?;
    let null_id = tx.schema.coerce(PLACES, "stammplatz_id", Value::Null);
    let null_guid = tx.schema.coerce(PLACES, "stammplatz_guid", Value::Null);
    tx.execute(&format!("UPDATE {PLACES} SET Stammplatz_ID = ?, Stammplatz_GUID = ? WHERE Stammplatz_ID = ?"), &[null_id, null_guid, Value::Int(place)])
        .await?;
    Ok(())
}

/// A quantity as entered: a number ≥ 0, empty/null = none.
pub fn parse_max(v: &Value) -> Result<Option<f64>> {
    let bad = || invalid("Höchstmenge muss eine Zahl ≥ 0 sein (leer = ohne Grenze)");
    let n = match v {
        Value::Null | Value::NullOf(_) => return Ok(None),
        Value::Text(t) if t.trim().is_empty() => return Ok(None),
        Value::Text(t) => t.trim().replace(',', ".").parse::<f64>().map_err(|_| bad())?,
        v => v.as_f64().ok_or_else(bad)?,
    };
    if !n.is_finite() || n < 0.0 {
        return Err(bad());
    }
    Ok(Some(n))
}

/// Sets (Some) or clears (None) the maximum quantity of a place.
pub async fn set_max(db: &Db, actor: &Actor, place: i64, max: Option<f64>) -> Result<()> {
    if max.is_some_and(|m| !m.is_finite() || m < 0.0) {
        return Err(invalid("Höchstmenge muss eine Zahl ≥ 0 sein (leer = ohne Grenze)"));
    }
    let mut tx = db.begin(&actor.user).await?;
    need_tables(&tx.schema)?;
    crud::get_tx(&mut tx, "bauteilkiste", place).await?.ok_or_else(|| not_found(format!("Lagereintrag #{place} nicht gefunden")))?;
    let mut e = extra_tx(&mut tx, place).await?;
    e.hoechstmenge = max;
    write_extra(&mut tx, place, &e).await?;
    tx.commit().await
}

/// Makes `place` the reserve place of `home` (None: no longer a reserve place).
/// Both must be places of the same variant; a home place cannot itself be a reserve place.
pub async fn set_home(db: &Db, actor: &Actor, place: i64, home: Option<i64>) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    need_tables(&tx.schema)?;
    let p = crud::get_tx(&mut tx, "bauteilkiste", place).await?.ok_or_else(|| not_found(format!("Lagereintrag #{place} nicht gefunden")))?;
    if let Some(h) = home {
        check_home(&mut tx, &p, h).await?;
    }
    let mut e = extra_tx(&mut tx, place).await?;
    e.stammplatz_id = home;
    write_extra(&mut tx, place, &e).await?;
    tx.commit().await
}

async fn check_home(tx: &mut Tx, place: &Row, home: i64) -> Result<()> {
    let id = place.int("id").unwrap_or(0);
    if home == id {
        return Err(invalid("Stammplatz und Reserveplatz sind derselbe Lagerplatz"));
    }
    let h = crud::get_tx(tx, "bauteilkiste", home).await?.ok_or_else(|| not_found(format!("Stammplatz #{home} nicht gefunden")))?;
    if h.int("bauteilvariante_id") != place.int("bauteilvariante_id") {
        return Err(invalid(format!("Stammplatz #{home} gehört zu einer anderen Variante als Lagerplatz #{id}")));
    }
    if extra_tx(tx, home).await?.stammplatz_id.is_some() {
        return Err(invalid(format!("Lagerplatz #{home} ist selbst ein Reserveplatz und kann kein Stammplatz sein")));
    }
    Ok(())
}

/// Whether box `kid` is flagged as reserve store.
pub(crate) async fn is_reserve_box_tx(tx: &mut Tx, kid: i64) -> Result<bool> {
    if !tx.schema.has_table(BOXES) {
        return Ok(false);
    }
    Ok(tx
        .query_one(
            &format!("SELECT r.ID FROM {BOXES} r JOIN kiste x ON x.ID = r.Kiste_ID WHERE r.Kiste_ID = ? AND (r.Kiste_GUID IS NULL OR TRIM(r.Kiste_GUID) = TRIM(x.IDGUID))"),
            &[Value::Int(kid)],
        )
        .await?
        .is_some())
}

/// A box with its name.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BoxRef {
    pub id: i64,
    pub bezeichnung: String,
}

const RESERVE_BOXES_SQL: &str = "SELECT x.ID AS id, x.Bezeichnung AS bezeichnung FROM elager_reservekiste r JOIN kiste x ON x.ID = r.Kiste_ID \
     WHERE r.Kiste_GUID IS NULL OR TRIM(r.Kiste_GUID) = TRIM(x.IDGUID) ORDER BY x.Bezeichnung, x.ID";

fn box_refs(rows: Vec<Row>) -> Vec<BoxRef> {
    rows.into_iter().map(|r| BoxRef { id: r.int("id").unwrap_or(0), bezeichnung: r.text("bezeichnung").unwrap_or_default() }).collect()
}

/// The boxes flagged as reserve store.
pub async fn reserve_boxes(db: &Db) -> Result<Vec<BoxRef>> {
    if !db.schema().await.has_table(BOXES) {
        return Ok(Vec::new());
    }
    Ok(box_refs(db.query(RESERVE_BOXES_SQL, &[]).await?))
}

async fn reserve_boxes_tx(tx: &mut Tx) -> Result<Vec<BoxRef>> {
    if !tx.schema.has_table(BOXES) {
        return Ok(Vec::new());
    }
    Ok(box_refs(tx.query(RESERVE_BOXES_SQL, &[]).await?))
}

/// Flags box `kid` as reserve store (or no longer).
pub async fn set_box(db: &Db, actor: &Actor, kid: i64, on: bool) -> Result<()> {
    let mut tx = db.begin(&actor.user).await?;
    need_tables(&tx.schema)?;
    crud::get_tx(&mut tx, "kiste", kid).await?.ok_or_else(|| not_found(format!("Kiste #{kid} nicht gefunden")))?;
    tx.execute(&format!("DELETE FROM {BOXES} WHERE Kiste_ID = ?"), &[Value::Int(kid)]).await?;
    if on {
        let g = guid_of(&mut tx, "kiste", kid).await?;
        let params = [tx.schema.coerce(BOXES, "kiste_id", Value::Int(kid)), tx.schema.coerce(BOXES, "kiste_guid", Value::from(g))];
        tx.execute(&format!("INSERT INTO {BOXES} (Kiste_ID, Kiste_GUID) VALUES (?, ?)"), &params).await?;
    }
    tx.commit().await
}

/// Adds `reservelager` (true/false) to rows of boxes (`id`).
pub async fn annotate_boxes(db: &Db, rows: &mut [Row]) -> Result<()> {
    let flagged: Vec<i64> = reserve_boxes(db).await?.into_iter().map(|b| b.id).collect();
    for r in rows.iter_mut() {
        let on = r.int("id").is_some_and(|id| flagged.contains(&id));
        r.insert("reservelager".into(), Value::Bool(on));
    }
    Ok(())
}

/// Adds the reserve data to rows of storage places (`id`): `hoechstmenge`,
/// `stammplatz_id` and `stammplatz` ({id, kiste_id, kiste, lagernr}) of a reserve
/// place, and for a home place its reserve places (`reserve`: [{id, kiste_id, kiste,
/// lagernr, menge}]) with their stock together (`reserve_menge`).
pub async fn annotate_places(db: &Db, rows: &mut [Row]) -> Result<()> {
    if !db.schema().await.has_table(PLACES) {
        return Ok(());
    }
    let all = db
        .query(
            &format!(
                "SELECT l.Bauteilkiste_ID AS platz, l.Hoechstmenge AS hoechst, CASE WHEN h.ID IS NOT NULL AND {VALID_HOME} THEN h.ID END AS stamm, \
                 k.Menge AS menge, k.Kiste_ID AS kiste_id, k.Lagernr AS lagernr, x.Bezeichnung AS kiste, \
                 h.Kiste_ID AS h_kiste_id, h.Lagernr AS h_lagernr, hx.Bezeichnung AS h_kiste \
                 FROM {PLACES} l JOIN bauteilkiste k ON k.ID = l.Bauteilkiste_ID LEFT JOIN kiste x ON x.ID = k.Kiste_ID \
                 LEFT JOIN bauteilkiste h ON h.ID = l.Stammplatz_ID LEFT JOIN kiste hx ON hx.ID = h.Kiste_ID \
                 WHERE {VALID_PLACE} ORDER BY l.Bauteilkiste_ID"
            ),
            &[],
        )
        .await?;
    for r in rows.iter_mut() {
        let Some(id) = r.int("id") else { continue };
        let own = all.iter().find(|a| a.int("platz") == Some(id));
        r.insert("hoechstmenge".into(), Value::from(own.and_then(|o| o.float("hoechst"))));
        let home = own.filter(|o| o.int("stamm").is_some());
        r.insert("stammplatz_id".into(), Value::from(home.and_then(|o| o.int("stamm"))));
        r.insert(
            "stammplatz".into(),
            match home {
                Some(o) => Value::Json(serde_json::json!({
                    "id": o.int("stamm"), "kiste_id": o.int("h_kiste_id"), "kiste": o.text("h_kiste"), "lagernr": o.text("h_lagernr"),
                })),
                None => Value::Null,
            },
        );
        let reserves: Vec<&Row> = all.iter().filter(|a| a.int("stamm") == Some(id)).collect();
        let sum: f64 = reserves.iter().filter_map(|a| a.float("menge")).sum();
        let list: Vec<serde_json::Value> = reserves
            .iter()
            .map(|a| serde_json::json!({"id": a.int("platz"), "kiste_id": a.int("kiste_id"), "kiste": a.text("kiste"), "lagernr": a.text("lagernr"), "menge": a.float("menge").unwrap_or(0.0)}))
            .collect();
        r.insert("reserve_menge".into(), Value::Float(round(sum)));
        r.insert("reserve".into(), Value::Json(serde_json::Value::Array(list)));
    }
    Ok(())
}

/// A storage place in a plan or an answer.
#[derive(Debug, Clone, Serialize)]
pub struct PlaceRef {
    pub id: i64,
    pub kiste_id: Option<i64>,
    pub kiste: Option<String>,
    pub lagernr: Option<String>,
    pub menge: f64,
    /// „Allit Sorter 5 · Fach 27h“
    pub text: String,
}

const PLACE_SQL: &str = "SELECT k.ID AS id, k.Kiste_ID AS kiste_id, k.Lagernr AS lagernr, k.Menge AS menge, x.Bezeichnung AS kiste \
     FROM bauteilkiste k LEFT JOIN kiste x ON x.ID = k.Kiste_ID WHERE k.ID = ?";

fn place_ref(r: &Row) -> PlaceRef {
    let (kiste, lagernr) = (r.text("kiste"), stock::norm_fach(r.text("lagernr")));
    PlaceRef {
        id: r.int("id").unwrap_or(0),
        kiste_id: r.int("kiste_id"),
        text: short_place(kiste.as_deref(), lagernr.as_deref()),
        kiste,
        lagernr,
        menge: r.float("menge").unwrap_or(0.0),
    }
}

async fn place_ref_tx(tx: &mut Tx, id: i64) -> Result<PlaceRef> {
    let r = tx.query_one(PLACE_SQL, &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Lagereintrag #{id} nicht gefunden")))?;
    Ok(place_ref(&r))
}

/// The valid reserve places of `home`, by ID.
async fn reserves_of_tx(tx: &mut Tx, home: i64) -> Result<Vec<i64>> {
    if !tx.schema.has_table(PLACES) {
        return Ok(Vec::new());
    }
    let rows = tx
        .query(
            &format!(
                "SELECT k.ID AS id FROM {PLACES} l JOIN bauteilkiste k ON k.ID = l.Bauteilkiste_ID JOIN bauteilkiste h ON h.ID = l.Stammplatz_ID \
                 WHERE l.Stammplatz_ID = ? AND {VALID_PLACE} AND {VALID_HOME} ORDER BY k.ID"
            ),
            &[Value::Int(home)],
        )
        .await?;
    Ok(rows.iter().filter_map(|r| r.int("id")).collect())
}

/// What a booking in with split would do: the home place, its maximum, the split
/// and the reserve place it goes to (or the reserve boxes to create one in).
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub home: PlaceRef,
    pub hoechstmenge: Option<f64>,
    pub quantity: f64,
    pub home_qty: f64,
    pub reserve_qty: f64,
    /// The home's existing reserve place (the first one), if any.
    pub reserve_place: Option<PlaceRef>,
    /// The boxes flagged as reserve store.
    pub reserve_boxes: Vec<BoxRef>,
    /// The home place would be created by the booking (no place of the variant yet).
    pub new_place: bool,
}

async fn plan_tx(tx: &mut Tx, home_id: i64, n: f64) -> Result<Plan> {
    let home = place_ref_tx(tx, home_id).await?;
    let extra = extra_tx(tx, home_id).await?;
    let (home_qty, reserve_qty) = split(home.menge, extra.hoechstmenge, n);
    let reserve_place = match reserves_of_tx(tx, home_id).await?.first() {
        Some(&r) => Some(place_ref_tx(tx, r).await?),
        None => None,
    };
    Ok(Plan { home, hoechstmenge: extra.hoechstmenge, quantity: n, home_qty, reserve_qty, reserve_place, reserve_boxes: reserve_boxes_tx(tx).await?, new_place: false })
}

/// The split a booking in of `b.delta` pieces would get, without booking anything.
pub async fn plan(db: &Db, actor: &Actor, b: &Booking) -> Result<Plan> {
    if !b.delta.is_finite() || b.delta <= 0.0 {
        return Err(invalid("Aufteilen ins Reservelager nur beim Zugang (Menge > 0)"));
    }
    let existed = b.bauteilkiste_id.is_some();
    // the place is found by the booking's own rules; a place it would create is
    // rolled back with the transaction
    let mut p = stock::retrying(|| async {
        let mut tx = db.begin_stock(&actor.user).await?;
        let home = stock::resolve_entry(&mut tx, b).await?;
        let p = plan_tx(&mut tx, home, b.delta).await?;
        drop(tx);
        Ok(p)
    })
    .await?;
    if !existed {
        p.new_place = crud::get(db, "bauteilkiste", p.home.id).await?.is_none_or(|r| r.int("bauteilvariante_id") != b.variante_id);
    }
    Ok(p)
}

/// How a booking in is split, as the user confirmed it.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct SplitOptions {
    /// Pieces onto the home place; the rest goes into the reserve (default: up to the maximum).
    #[serde(default)]
    pub home_qty: Option<f64>,
    /// The reserve place to book onto (a place of the same variant; it is linked to the home place).
    #[serde(default)]
    pub reserve_place_id: Option<i64>,
    /// A reserve box: the variant's place there (compartment `reserve_lagernr`) or a new one.
    #[serde(default)]
    pub reserve_kiste_id: Option<i64>,
    #[serde(default)]
    pub reserve_lagernr: Option<String>,
}

/// A booking in split between home place and reserve.
#[derive(Debug, Clone, Serialize)]
pub struct SplitResult {
    pub home_place_id: i64,
    pub reserve_place_id: Option<i64>,
    pub home_qty: f64,
    pub reserve_qty: f64,
    pub hoechstmenge: Option<f64>,
    pub home: Option<BookingResult>,
    pub reserve: Option<BookingResult>,
    /// The reserve place was created by this booking.
    pub reserve_created: bool,
    pub meldung: String,
}

impl SplitResult {
    /// The booking to report where one is expected: the home place's, else the reserve's.
    pub fn main_booking(&self) -> Option<&BookingResult> {
        self.home.as_ref().or(self.reserve.as_ref())
    }
}

/// The reserve place `n` pieces of `vid` go to: the one asked for, the variant's
/// place in the reserve box asked for (created if missing), else the home place's
/// own reserve place. Returns it and whether it was created. The variant and all
/// its places (`entries`) must be locked.
async fn reserve_target(tx: &mut Tx, vid: i64, home: &Row, entries: &[Row], o: &SplitOptions) -> Result<(i64, bool)> {
    let home_id = home.int("id").unwrap_or(0);
    if let Some(rid) = o.reserve_place_id {
        let r = entries.iter().find(|e| e.int("id") == Some(rid)).ok_or_else(|| invalid(format!("Lagerplatz #{rid} gehört nicht zu dieser Variante")))?;
        if rid == home_id {
            return Err(invalid("Reserveplatz und Stammplatz sind derselbe Lagerplatz"));
        }
        link(tx, r, home_id).await?;
        return Ok((rid, false));
    }
    if let Some(k) = o.reserve_kiste_id {
        if !is_reserve_box_tx(tx, k).await? {
            return Err(invalid(format!("{} ist nicht als Reservelager markiert", stock::box_name(tx, Some(k)).await)));
        }
        let fach = stock::norm_fach(o.reserve_lagernr.clone());
        if let Some(e) = entries.iter().find(|e| e.int("kiste_id") == Some(k) && stock::norm_fach(e.text("lagernr")) == fach) {
            let id = e.int("id").unwrap_or(0);
            if id == home_id {
                return Err(invalid("Reserveplatz und Stammplatz sind derselbe Lagerplatz"));
            }
            link(tx, e, home_id).await?;
            return Ok((id, false));
        }
        crud::lock_box(tx, k).await?;
        if let Some(f) = &fach {
            if let Some((_, max)) = super::misc::too_long(&tx.schema, "bauteilkiste", "lagernr", &Value::Text(f.clone())) {
                return Err(invalid(format!("Fach: höchstens {max} Zeichen")));
            }
        }
        super::fachraster::check_place(tx, k, fach.as_deref()).await?;
        let mut d = crate::data! {
            "bauteil_id" => home.int("bauteil_id"),
            "bauteilvariante_id" => vid,
            "kiste_id" => k,
            "menge" => 0.0,
            "status" => 0,
        };
        if let Some(f) = fach {
            d.insert("lagernr".into(), Value::Text(f));
        }
        let id = crud::insert(tx, "bauteilkiste", &d).await?;
        write_extra(tx, id, &Extra { hoechstmenge: None, stammplatz_id: Some(home_id) }).await?;
        return Ok((id, true));
    }
    if let Some(&id) = reserves_of_tx(tx, home_id).await?.first() {
        return Ok((id, false));
    }
    let boxes = reserve_boxes_tx(tx).await?;
    let what = stock::variant_name(tx, vid).await;
    Err(invalid(if boxes.is_empty() {
        format!("{what} hat noch keinen Reserveplatz, und keine Kiste ist als Reservelager markiert – erst eine Kiste als Reservelager markieren")
    } else {
        let list: Vec<String> = boxes.iter().map(|b| format!("#{} „{}“", b.id, b.bezeichnung)).collect();
        format!("{what} hat noch keinen Reserveplatz – Reservelager wählen (reserve_box_id): {}", list.join(", "))
    }))
}

/// Links reserve place `r` to `home` (keeps its maximum, if any).
async fn link(tx: &mut Tx, r: &Row, home: i64) -> Result<()> {
    let id = r.int("id").unwrap_or(0);
    let mut e = extra_tx(tx, id).await?;
    if e.stammplatz_id == Some(home) {
        return Ok(());
    }
    check_home(tx, r, home).await?;
    e.stammplatz_id = Some(home);
    write_extra(tx, id, &e).await
}

/// Books `b.delta` pieces in, split between the home place (up to its maximum,
/// or `o.home_qty`) and the reserve place. Both bookings carry the booking's order,
/// project and price; the reserve's reason names the home place. The transaction
/// must be opened with [`Db::begin_stock`].
pub async fn book_split_in_tx(tx: &mut Tx, actor: &Actor, b: &Booking, o: &SplitOptions) -> Result<SplitResult> {
    if !b.delta.is_finite() || b.delta <= 0.0 {
        return Err(invalid("Aufteilen ins Reservelager nur beim Zugang (Menge > 0)"));
    }
    need_tables(&tx.schema)?;
    let home_id = stock::resolve_entry(tx, b).await?;
    let peek = crud::get_tx(tx, "bauteilkiste", home_id).await?.ok_or_else(|| not_found(format!("Lagereintrag #{home_id} nicht gefunden")))?;
    let vid = peek.int("bauteilvariante_id").ok_or_else(|| invalid(format!("Lagereintrag #{home_id} hat keine Variante")))?;
    if b.variante_id.is_some_and(|v| v != vid) {
        return Err(invalid(format!("Lagereintrag #{home_id} gehört nicht zu Variante #{}", b.variante_id.unwrap_or(0))));
    }
    // lock order: the variant, then all its places by ascending ID (as a transfer)
    crud::lock_row(tx, "bauteilvariante", vid).await?;
    let entries = crud::lock_where(tx, "bauteilkiste", "BauteilVariante_ID = ?", &[Value::Int(vid)]).await?;
    let home = entries.iter().find(|e| e.int("id") == Some(home_id)).cloned().ok_or_else(|| conflict(BUSY_MSG))?;
    let extra = extra_tx(tx, home_id).await?;
    let n = b.delta;
    let (home_qty, reserve_qty) = match o.home_qty {
        Some(h) if !h.is_finite() || h < -EPS || h > n + EPS => return Err(invalid(format!("Menge für den Stammplatz: 0 bis {n}"))),
        Some(h) => {
            let h = round(h.clamp(0.0, n));
            (h, round(n - h))
        }
        None => split(home.float("menge").unwrap_or(0.0), extra.hoechstmenge, n),
    };
    let (reserve_place, reserve_created) = if reserve_qty > EPS {
        let (id, c) = reserve_target(tx, vid, &home, &entries, o).await?;
        (Some(id), c)
    } else {
        (None, false)
    };
    let home_text = stock::place_text(tx, home.int("kiste_id"), &stock::norm_fach(home.text("lagernr")), None).await;
    let part = |id: i64, delta: f64, reason: Option<String>| Booking {
        bauteilkiste_id: Some(id),
        delta,
        reason,
        bestellen_id: b.bestellen_id,
        projekt_id: b.projekt_id,
        projektpos_id: b.projektpos_id,
        epreis: b.epreis,
        fracht: b.fracht.clone(),
        ..Default::default()
    };
    let home_r = if home_qty > EPS { Some(stock::book_in_tx(tx, actor, &part(home_id, home_qty, b.reason.clone())).await?) } else { None };
    let mut meldung = format!("{} Stück auf {home_text}", super::kanban::qty(home_qty));
    let reserve_r = match reserve_place {
        Some(rid) => {
            let why = format!("{} – Reservelager für {home_text}", b.reason.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("Zugang"));
            let r = stock::book_in_tx(tx, actor, &part(rid, reserve_qty, Some(why))).await?;
            let rp = place_ref_tx(tx, rid).await?;
            meldung.push_str(&format!(", {} Stück ins Reservelager ({}){}", super::kanban::qty(reserve_qty), rp.text, if reserve_created { " – Reserveplatz neu angelegt" } else { "" }));
            Some(r)
        }
        None => None,
    };
    Ok(SplitResult {
        home_place_id: home_id,
        reserve_place_id: reserve_place,
        home_qty,
        reserve_qty,
        hoechstmenge: extra.hoechstmenge,
        home: home_r,
        reserve: reserve_r,
        reserve_created,
        meldung,
    })
}

/// [`book_split_in_tx`] in a booking transaction of its own.
pub async fn book_split(db: &Db, actor: &Actor, b: &Booking, o: &SplitOptions) -> Result<SplitResult> {
    stock::retrying(|| async {
        let mut tx = db.begin_stock(&actor.user).await?;
        let r = book_split_in_tx(&mut tx, actor, b, o).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await
}

/// A reserve place with its home place, as a scanned `EL-R` code shows it.
#[derive(Debug, Clone, Serialize)]
pub struct ReserveInfo {
    pub id: i64,
    pub variante_id: Option<i64>,
    pub bauteil_id: Option<i64>,
    pub bauteil: String,
    pub variante: String,
    pub kiste_id: Option<i64>,
    pub kiste: Option<String>,
    pub lagernr: Option<String>,
    pub menge: f64,
    /// The place the reserve refills (None: the place is no reserve place, or its home is gone).
    pub stammplatz: Option<PlaceRef>,
    pub hoechstmenge: Option<f64>,
    /// Pieces to move onto the home place: what fits there, at most the reserve's stock.
    pub vorschlag: f64,
}

/// The reserve place `id` (None: no such place).
pub async fn info(db: &Db, id: i64) -> Result<Option<ReserveInfo>> {
    let Some(r) = db
        .query_one(
            "SELECT k.ID AS id, k.Bauteil_ID AS bauteil_id, k.BauteilVariante_ID AS variante_id, k.Kiste_ID AS kiste_id, k.Lagernr AS lagernr, \
             k.Menge AS menge, x.Bezeichnung AS kiste, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, g.Bezeichnung AS gehause \
             FROM bauteilkiste k LEFT JOIN kiste x ON x.ID = k.Kiste_ID LEFT JOIN bauteil b ON b.ID = k.Bauteil_ID \
             LEFT JOIN bauteilvariante v ON v.ID = k.BauteilVariante_ID LEFT JOIN gehause g ON g.ID = v.Gehause_ID WHERE k.ID = ?",
            &[Value::Int(id)],
        )
        .await?
    else {
        return Ok(None);
    };
    let mut rows = vec![crate::data! {"id" => id}];
    annotate_places(db, &mut rows).await?;
    let home_id = rows[0].int("stammplatz_id");
    let (stammplatz, hoechstmenge) = match home_id {
        Some(h) => {
            let mut hr = vec![crate::data! {"id" => h}];
            annotate_places(db, &mut hr).await?;
            match db.query_one(PLACE_SQL, &[Value::Int(h)]).await? {
                Some(p) => (Some(place_ref(&p)), hr[0].float("hoechstmenge")),
                None => (None, None),
            }
        }
        None => (None, None),
    };
    let menge = r.float("menge").unwrap_or(0.0);
    let vorschlag = match &stammplatz {
        Some(h) => suggest_refill(menge, h.menge, hoechstmenge),
        None => 0.0,
    };
    let gehause = r.text("gehause").filter(|g| Some(g) != r.text("variante").as_ref());
    let variante = [r.text("variante"), gehause].into_iter().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    Ok(Some(ReserveInfo {
        id,
        variante_id: r.int("variante_id"),
        bauteil_id: r.int("bauteil_id"),
        bauteil: r.text("bauteil").unwrap_or_default(),
        variante,
        kiste_id: r.int("kiste_id"),
        kiste: r.text("kiste"),
        lagernr: stock::norm_fach(r.text("lagernr")),
        menge,
        stammplatz,
        hoechstmenge,
        vorschlag,
    }))
}

async fn need_info(db: &Db, id: i64) -> Result<(ReserveInfo, PlaceRef)> {
    let i = info(db, id).await?.ok_or_else(|| not_found(format!("Lagereintrag #{id} nicht gefunden")))?;
    let home = i.stammplatz.clone().ok_or_else(|| invalid(format!("Lagerplatz #{id} ist kein Reserveplatz (kein Stammplatz eingetragen)")))?;
    Ok((i, home))
}

/// Moves `menge` pieces (default: the suggestion) from reserve place `id` onto its
/// home place: an ordinary transfer, journaled on both places.
pub async fn refill(db: &Db, actor: &Actor, id: i64, menge: Option<f64>) -> Result<(BookingResult, BookingResult)> {
    let (i, home) = need_info(db, id).await?;
    let n = menge.unwrap_or(i.vorschlag);
    if !n.is_finite() || n <= 0.0 {
        return Err(invalid("Nichts umzubuchen: der Stammplatz ist voll oder die Reserve leer – Menge angeben"));
    }
    let kid = home.kiste_id.ok_or_else(|| invalid(format!("Stammplatz #{} liegt in keiner Kiste – bitte von Hand umlagern", home.id)))?;
    stock::transfer(db, actor, id, kid, n, home.lagernr.clone()).await
}

/// The label of the bag on reserve place `id`: `menge` pieces (default: its stock), booked today.
pub async fn label_job(db: &Db, id: i64, menge: Option<f64>) -> Result<Job> {
    let (i, home) = need_info(db, id).await?;
    Ok(job_of(&i, &home, menge.unwrap_or(i.menge), super::today()))
}

/// The reserve label: part, variant, quantity, date, home place, the reserve place
/// itself, the hint and the QR code `EL-R<id>`.
pub fn job_of(i: &ReserveInfo, home: &PlaceRef, menge: f64, date: chrono::NaiveDate) -> Job {
    let row = |l: &str, v: String, s: &str| KanbanRow(l.into(), v, Some(s.into()));
    let rows = vec![
        row("Variante", i.variante.clone(), "Var."),
        row("Menge", format!("{} Stück", super::kanban::qty(menge)), "Menge"),
        row("Datum", date.format("%d.%m.%Y").to_string(), "Datum"),
        row("Stammplatz", home.text.clone(), "Stamm"),
        row("Reserve", short_place(i.kiste.as_deref(), i.lagernr.as_deref()), "Res."),
    ];
    Job {
        layout: Layout::Reserve { title: i.bauteil.clone(), rows, note: HINT.into(), code: code(i.id) },
        umriss: None,
        laenge: None,
        ausrichtung: None,
        breite: None,
        hoehe: None,
    }
}

/// Printer and medium for a reserve label: like a Kanban card (the variant's saved
/// label of kind `reserve`, the printer meant for it); with no printer meant for
/// reserve labels, the one meant for Kanban cards.
async fn setup(db: &Db, vid: i64, printer: Option<i64>, medium: Option<i64>, job: &mut Job) -> Result<super::kanban::Setup> {
    match super::kanban::setup(db, "bauteilvariante", vid, printer, medium, job).await {
        Ok(s) => Ok(s),
        Err(e) if printer.is_none() => {
            let all = super::printers::printers(db).await?;
            if all.iter().any(|p| p.int("aktiv") != Some(0) && super::printers::meant_for(p, "reserve")) {
                return Err(e);
            }
            let Ok(p) = super::printers::target(&all, "kanban", None, medium) else { return Err(e) };
            super::kanban::setup(db, "bauteilvariante", vid, Some(p), medium, job).await
        }
        Err(e) => Err(e),
    }
}

async fn job_and_setup(db: &Db, id: i64, menge: Option<f64>, printer: Option<i64>, medium: Option<i64>) -> Result<(Job, super::kanban::Setup)> {
    let mut job = label_job(db, id, menge).await?;
    let vid = info(db, id).await?.and_then(|i| i.variante_id).ok_or_else(|| invalid(format!("Lagereintrag #{id} hat keine Variante")))?;
    let s = setup(db, vid, printer, medium, &mut job).await?;
    Ok((job, s))
}

/// Prints the label of reserve place `id`.
pub async fn print_label(db: &Db, id: i64, menge: Option<f64>, printer: Option<i64>, medium: Option<i64>, copies: Option<i64>) -> Result<super::printers::PrintReport> {
    let (job, s) = job_and_setup(db, id, menge, printer, medium).await?;
    super::kanban::print_job(db, &s, job, copies).await
}

/// The label of reserve place `id` drawn for its medium, without printing.
pub async fn preview(db: &Db, id: i64, menge: Option<f64>, printer: Option<i64>, medium: Option<i64>) -> Result<super::printers::Preview> {
    let (job, s) = job_and_setup(db, id, menge, printer, medium).await?;
    super::kanban::preview_job(db, &s, &job).await
}

#[cfg(test)]
#[path = "reserve_tests.rs"]
mod tests;
