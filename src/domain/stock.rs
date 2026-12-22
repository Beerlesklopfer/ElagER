// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Lagerbuchungen: jede Mengenänderung in `bauteilkiste` erzeugt eine Zeile
//! in `bauteilbewegung` – genau wie EleLa (PMMenge = Buchungsmenge, Menge =
//! Bestand nach der Buchung).

use super::{conflict, invalid, not_found, Actor};
use crate::db::crud::{self, Data};
use crate::db::value::now;
use crate::db::{lock_failure, LockFailure, Db, Row, RowExt, Tx, Value, BUSY_MSG};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct Booking {
    /// Lagereintrag (bauteilkiste.ID). Alternativ Variante (+ Kiste).
    pub bauteilkiste_id: Option<i64>,
    pub variante_id: Option<i64>,
    pub kiste_id: Option<i64>,
    /// Positiv = Zugang, negativ = Entnahme.
    pub delta: f64,
    pub reason: Option<String>,
    pub bestellen_id: Option<i64>,
    pub projekt_id: Option<i64>,
    pub projektpos_id: Option<i64>,
    pub epreis: Option<f64>,
    pub fracht: Option<String>,
    /// Neuen Lagereintrag anlegen, wenn für Variante/Kiste keiner existiert.
    #[serde(default)]
    pub anlegen: bool,
    /// With `variante_id` and no `kiste_id`: only the variant's place without a box
    /// counts (created if missing), never one in a box. Without it a booking that
    /// names no box goes to the variant's only place, wherever it is (MCP book_stock).
    #[serde(default)]
    pub ohne_kiste: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BookingResult {
    pub bauteilkiste_id: i64,
    pub bewegung_id: i64,
    pub menge_vorher: f64,
    pub menge_nachher: f64,
    /// a withdrawal that took material reserved for confirmed order
    /// confirmations (booked anyway, see `domain::ab_reservation`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnung: Option<String>,
}

/// Readable name of box `kid` for messages: „Allit Sorter 3“ (or `#id`).
pub(crate) async fn box_name(tx: &mut Tx, kid: Option<i64>) -> String {
    let Some(k) = kid else { return "ohne Kiste".into() };
    let name = tx
        .query("SELECT Bezeichnung AS name FROM kiste WHERE ID = ?", &[Value::Int(k)])
        .await
        .ok()
        .and_then(|r| r.first().and_then(|r| r.text("name")));
    match name {
        Some(n) => format!("Kiste „{n}“"),
        None => format!("Kiste #{k}"),
    }
}

/// „Kiste „Allit Sorter 3“, Fach 16 (10 µF)“: box, compartment and its content
/// label (`bauteilkiste.Bezeichnung`, EleLa's label of the place).
pub(crate) async fn place_text(tx: &mut Tx, kid: Option<i64>, fach: &Option<String>, label: Option<String>) -> String {
    let mut s = box_name(tx, kid).await;
    if let Some(f) = fach {
        s.push_str(&format!(", Fach {f}"));
    }
    if let Some(l) = label.map(|l| l.trim().to_string()).filter(|l| !l.is_empty()) {
        s.push_str(&format!(" ({l})"));
    }
    s
}

/// Readable name of variant `vid`: „10µF“ D4.0mm (or `#id`).
pub(crate) async fn variant_name(tx: &mut Tx, vid: i64) -> String {
    let row = tx
        .query(
            "SELECT b.Bezeichnung AS teil, v.Bezeichnung AS var, g.Bezeichnung AS geh FROM bauteilvariante v \
             JOIN bauteil b ON b.ID = v.Bauteil_ID LEFT JOIN gehause g ON g.ID = v.Gehause_ID WHERE v.ID = ?",
            &[Value::Int(vid)],
        )
        .await
        .ok()
        .and_then(|r| r.into_iter().next());
    let Some(r) = row else { return format!("Variante #{vid}") };
    let mut s = format!("„{}“", r.text("teil").unwrap_or_default());
    for k in ["var", "geh"] {
        if let Some(x) = r.text(k).filter(|x| !x.trim().is_empty()) {
            s.push(' ');
            s.push_str(x.trim());
        }
    }
    s
}

/// Text of a storage entry for messages: `#id Kiste „…“, Fach … (…)`.
async fn entry_text(tx: &mut Tx, e: &Row) -> String {
    let p = place_text(tx, e.int("kiste_id"), &norm_fach(e.text("lagernr")), e.text("bezeichnung")).await;
    format!("#{} {p}", e.int("id").unwrap_or(0))
}

/// Findet (oder legt an) den Lagereintrag, auf den gebucht wird, und liefert
/// seine ID. Lock order everywhere: bestellen → bauteilvariante → bauteilkiste
/// (ascending ID), so transactions locking several rows cannot deadlock.
pub(crate) async fn resolve_entry(tx: &mut Tx, b: &Booking) -> Result<i64> {
    if let Some(id) = b.bauteilkiste_id {
        return Ok(id);
    }
    let vid = b
        .variante_id
        .ok_or_else(|| invalid("bauteilkiste_id oder variante_id angeben"))?;
    // Locking the variant serialises "look for an entry, create one if none":
    // two bookings cannot both see no entry and create two.
    let variante = crud::lock_row(tx, "bauteilvariante", vid)
        .await?
        .ok_or_else(|| not_found(format!("Variante #{vid} nicht gefunden")))?;
    let mut entries = tx
        .query(
            "SELECT * FROM bauteilkiste WHERE BauteilVariante_ID = ? ORDER BY ID",
            &[Value::Int(vid)],
        )
        .await?;
    if b.kiste_id.is_none() && b.ohne_kiste {
        entries.retain(|e| matches!(e.int("kiste_id"), None | Some(0)));
    }
    if let Some(kid) = b.kiste_id {
        entries.retain(|e| e.int("kiste_id") == Some(kid));
        // Several places in the chosen box (e.g. an extra place with a
        // compartment): a booking into "the box" goes to its one place
        // without compartment, if there is exactly one.
        if entries.len() > 1 {
            let plain: Vec<Row> = entries
                .iter()
                .filter(|e| e.text("lagernr").is_none_or(|s| s.trim().is_empty()))
                .cloned()
                .collect();
            if plain.len() == 1 {
                entries = plain;
            }
        }
    }
    match entries.len() {
        1 => Ok(entries[0].int("id").unwrap_or(0)),
        0 => {
            if b.delta < 0.0 {
                let wo = match b.kiste_id {
                    Some(k) => format!(" in {}", box_name(tx, Some(k)).await),
                    None => String::new(),
                };
                return Err(conflict(format!(
                    "{} hat keinen Lagerplatz{wo} – Entnahme nicht möglich",
                    variant_name(tx, vid).await
                )));
            }
            if !b.anlegen && b.kiste_id.is_none() {
                // EleLa legt bei Zugang ohne Lagerplatz automatisch einen Eintrag an.
            }
            let mut d = crate::data! {
                "bauteil_id" => variante.int("bauteil_id"),
                "bauteilvariante_id" => vid,
                "menge" => 0.0,
                "status" => 0,
            };
            if let Some(k) = b.kiste_id {
                crud::lock_box(tx, k).await?;
                d.insert("kiste_id".into(), Value::Int(k));
            }
            crud::insert(tx, "bauteilkiste", &d).await
        }
        n => {
            let mut list = Vec::new();
            for e in &entries {
                list.push(format!("{}, Menge {}", entry_text(tx, e).await, e.float("menge").unwrap_or(0.0)));
            }
            Err(invalid(format!(
                "{} liegt an {n} Lagerplätzen – bitte Lagerplatz (bauteilkiste_id) wählen: {}",
                variant_name(tx, vid).await,
                list.join("; ")
            )))
        }
    }
}

/// Bucht innerhalb einer bestehenden Transaktion. Die Transaktion muss mit
/// [`Db::begin_stock`] geöffnet sein.
pub async fn book_in_tx(tx: &mut Tx, actor: &Actor, b: &Booking) -> Result<BookingResult> {
    if !tx.holds_stock_lock() {
        // Programming error: a booking path opened its transaction with `begin`.
        anyhow::bail!("Interner Fehler: Lagerbuchung ohne Buchungssperre (Db::begin_stock verwenden)");
    }
    if !b.delta.is_finite() || b.delta == 0.0 {
        return Err(invalid("Buchungsmenge muss ungleich 0 sein"));
    }
    let kid = resolve_entry(tx, b).await?;
    // Read under the row lock: the quantity is only valid from here on.
    let entry = lock_entry(tx, kid).await?;
    if let Some(vid) = b.variante_id {
        if entry.int("bauteilvariante_id") != Some(vid) {
            return Err(invalid(format!("Lagereintrag #{kid} gehört nicht zu Variante #{vid}")));
        }
    }
    let vorher = entry.float("menge").unwrap_or(0.0);
    let nachher = vorher + b.delta;
    if nachher < -1e-9 {
        return Err(conflict(format!(
            "Nicht genug Bestand in {}: vorhanden {vorher}, Entnahme {}",
            entry_text(tx, &entry).await,
            -b.delta
        )));
    }
    let nachher = if nachher.abs() < 1e-9 { 0.0 } else { nachher };
    crud::update(tx, "bauteilkiste", kid, &crate::data! {"menge" => nachher}).await?;

    let mut d: Data = crate::data! {
        "bauteil_id" => entry.int("bauteil_id"),
        "bauteilvariante_id" => entry.int("bauteilvariante_id"),
        "bauteilkiste_id" => kid,
        "username" => actor.user.clone(),
        "computername" => actor.computer.clone(),
        "pmmenge" => b.delta,
        "menge" => nachher,
        "datum" => now(),
    };
    for (k, v) in [
        ("bestellen_id", b.bestellen_id),
        ("projekt_id", b.projekt_id),
        ("projektpos_id", b.projektpos_id),
    ] {
        if let Some(v) = v {
            d.insert(k.into(), Value::Int(v));
        }
    }
    if let Some(p) = b.epreis {
        d.insert("epreis".into(), Value::Float(p));
    }
    if let Some(f) = &b.fracht {
        d.insert("fracht".into(), Value::Text(f.clone()));
    }
    if let Some(g) = &b.reason {
        d.insert("grund".into(), Value::Text(g.chars().take(200).collect()));
    }
    let bewegung_id = crud::insert(tx, "bauteilbewegung", &d).await?;
    Ok(BookingResult {
        bauteilkiste_id: kid,
        bewegung_id,
        menge_vorher: vorher,
        menge_nachher: nachher,
        warnung: None,
    })
}

/// Locks a storage entry for a read → check → write sequence, its variant
/// first (lock order, see [`Db::begin_stock`]). With foreign keys from the
/// journal to variant and entry (EleLa option), locking the variant first also
/// keeps MySQL's shared FK locks in the same order.
pub(crate) async fn lock_entry(tx: &mut Tx, id: i64) -> Result<Row> {
    let missing = || not_found(format!("Lagereintrag #{id} nicht gefunden"));
    let peek = crud::get_tx(tx, "bauteilkiste", id).await?.ok_or_else(missing)?;
    let vid = peek.int("bauteilvariante_id");
    if let Some(v) = vid {
        crud::lock_row(tx, "bauteilvariante", v).await?;
    }
    let entry = crud::lock_row(tx, "bauteilkiste", id).await?.ok_or_else(missing)?;
    if entry.int("bauteilvariante_id") != vid {
        // Moved to another variant between the two reads: try again later.
        return Err(conflict(BUSY_MSG));
    }
    Ok(entry)
}

/// Attempts of a booking transaction that the database aborted as deadlock victim.
const ATTEMPTS: usize = 3;

/// Number of deadlock retries so far (for tests).
pub(crate) static DEADLOCK_RETRIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Runs a whole booking transaction (`op` opens it with [`Db::begin_stock`]
/// and commits it). Lock timeouts and deadlocks become a 409 conflict with
/// [`BUSY_MSG`]; a deadlock is retried up to two times first.
pub async fn retrying<T, F, Fut>(mut op: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut attempt = 1;
    loop {
        let e = match op().await {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        match lock_failure(&e) {
            Some(LockFailure::Deadlock) if attempt < ATTEMPTS => {
                attempt += 1;
                DEADLOCK_RETRIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tracing::info!("Buchung nach Deadlock wiederholt (Versuch {attempt}): {e:#}");
            }
            Some(_) => {
                tracing::warn!("Buchung wegen Sperre abgebrochen: {e:#}");
                return Err(conflict(BUSY_MSG));
            }
            None => return Err(e),
        }
    }
}

/// Books one change. A withdrawal that takes the free quantity of the variant
/// (available less what confirmed order confirmations reserve) below zero is
/// booked all the same and carries a `warnung` naming the ABs; ABs of the
/// booking's project are not warned about (the withdrawal consumes their
/// reservation).
pub async fn book(db: &Db, actor: &Actor, b: &Booking) -> Result<BookingResult> {
    book_checked(db, actor, b, true).await
}

/// [`book`]; `details`: the warning names ABs and customers (else only quantities).
pub async fn book_checked(db: &Db, actor: &Actor, b: &Booking, details: bool) -> Result<BookingResult> {
    // the reservations before (only for a withdrawal; a failed check never stops the booking).
    // Read outside the booking transaction like the state after it: a booking at the same
    // time can make the warning miss or come once too often – it only advises, never blocks.
    let mut before = None;
    if b.delta < 0.0 {
        let v = match (b.bauteilkiste_id, b.variante_id) {
            (Some(k), _) => super::ab_reservation::variant_of_place(db, k).await.ok().flatten(),
            (None, v) => v,
        };
        if let Some(v) = v {
            before = super::ab_reservation::of_variant(db, v).await.ok().flatten().map(|r| (v, r));
        }
    }
    let mut r = retrying(|| async {
        let mut tx = db.begin_stock(&actor.user).await?;
        let r = book_in_tx(&mut tx, actor, b).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await?;
    if let Some((v, res)) = before {
        r.warnung = super::ab_reservation::withdrawal_warning(db, v, b.projekt_id, Some(&res), details).await.unwrap_or_else(|e| {
            tracing::warn!("Reservierungsprüfung nach der Entnahme: {e:#}");
            None
        });
    }
    Ok(r)
}

/// Inventur: setzt den Bestand eines Lagereintrags auf einen Zählwert.
/// Journaled with reason "Inventur" (a given reason follows after a colon
/// unless it starts with "Inventur"), also when the count matches the stock
/// (PMMenge 0), so the inventory list knows when a place was last counted.
#[allow(dead_code)] // the plain count (tests, callers without a shown stock)
pub async fn set_count(db: &Db, actor: &Actor, bauteilkiste_id: i64, menge: f64, grund: Option<String>) -> Result<Option<BookingResult>> {
    set_count_seen(db, actor, bauteilkiste_id, menge, grund, None).await
}

/// A count against a stock the place no longer holds (409 with `code`
/// `stock_changed` and the current `menge`, see `api::ApiError`): unlike a busy
/// lock (also 409) the client learns the stock to show and to count against.
#[derive(Debug, thiserror::Error)]
#[error("{msg}")]
pub struct StockChanged {
    pub msg: String,
    pub menge: f64,
}

/// [`set_count`] for a count made against a shown stock: `seen` is the stock the
/// user saw when counting. If the place holds another quantity now (booked
/// meanwhile, or the screen was stale), nothing is booked and the conflict names
/// the current stock, so an old number is never written back over a newer one.
pub async fn set_count_seen(
    db: &Db,
    actor: &Actor,
    bauteilkiste_id: i64,
    menge: f64,
    grund: Option<String>,
    seen: Option<f64>,
) -> Result<Option<BookingResult>> {
    if !menge.is_finite() || menge < 0.0 {
        return Err(invalid("Menge darf nicht negativ sein"));
    }
    if seen.is_some_and(|s| !s.is_finite()) {
        return Err(invalid("Angezeigter Bestand ist keine Zahl"));
    }
    retrying(|| set_count_once(db, actor, bauteilkiste_id, menge, grund.clone(), seen)).await
}

async fn set_count_once(
    db: &Db,
    actor: &Actor,
    bauteilkiste_id: i64,
    menge: f64,
    grund: Option<String>,
    seen: Option<f64>,
) -> Result<Option<BookingResult>> {
    let mut tx = db.begin_stock(&actor.user).await?;
    let e = lock_entry(&mut tx, bauteilkiste_id).await?;
    let vorher = e.float("menge").unwrap_or(0.0);
    if let Some(s) = seen {
        if (s - vorher).abs() > 1e-9 {
            let text = entry_text(&mut tx, &e).await;
            return Err(StockChanged {
                msg: format!(
                    "Der Bestand von {text} hat sich geändert: jetzt {vorher}, angezeigt waren {s} – nichts gebucht, bitte die gezählte Menge noch einmal bestätigen"
                ),
                menge: vorher,
            }
            .into());
        }
    }
    let delta = menge - vorher;
    let reason = count_reason(grund);
    if delta.abs() < 1e-9 {
        // the count confirms the stock: journaled without a change
        let d: Data = crate::data! {
            "bauteil_id" => e.int("bauteil_id"),
            "bauteilvariante_id" => e.int("bauteilvariante_id"),
            "bauteilkiste_id" => bauteilkiste_id,
            "username" => actor.user.clone(),
            "computername" => actor.computer.clone(),
            "pmmenge" => 0.0,
            "menge" => vorher,
            "datum" => now(),
            "grund" => reason,
        };
        let bewegung_id = crud::insert(&mut tx, "bauteilbewegung", &d).await?;
        tx.commit().await?;
        return Ok(Some(BookingResult { bauteilkiste_id, bewegung_id, menge_vorher: vorher, menge_nachher: vorher, warnung: None }));
    }
    let r = book_in_tx(
        &mut tx,
        actor,
        &Booking {
            bauteilkiste_id: Some(bauteilkiste_id),
            delta,
            reason: Some(reason),
            ..Default::default()
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Some(r))
}

/// Booking reason of a count: "Inventur", a given reason after it.
fn count_reason(grund: Option<String>) -> String {
    let inv = super::stockvalue::INVENTUR;
    let r: String = match grund.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
        None => inv.into(),
        Some(g) if g.starts_with(inv) => g.into(),
        Some(g) => format!("{inv}: {g}"),
    };
    r.chars().take(200).collect()
}

/// Compartment as compared and stored: trimmed, empty = none.
pub(crate) fn norm_fach(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Another storage place of variant `vid` in box `kid` with the same
/// compartment (normalised), apart from `exclude`. The variant must be locked.
async fn place_taken(tx: &mut Tx, vid: i64, kid: i64, fach: &Option<String>, exclude: Option<i64>) -> Result<Option<i64>> {
    let rows = tx
        .query(
            "SELECT ID, LagerNr FROM bauteilkiste WHERE BauteilVariante_ID = ? AND Kiste_ID = ?",
            &[Value::Int(vid), Value::Int(kid)],
        )
        .await?;
    Ok(rows
        .iter()
        .filter(|e| e.int("id") != exclude)
        .find(|e| norm_fach(e.text("lagernr")) == *fach)
        .and_then(|e| e.int("id")))
}

async fn place_conflict(tx: &mut Tx, vid: i64, kid: i64, fach: &Option<String>, other: i64) -> anyhow::Error {
    let label = match crud::get_tx(tx, "bauteilkiste", other).await {
        Ok(Some(e)) => e.text("bezeichnung"),
        _ => None,
    };
    let wo = place_text(tx, Some(kid), fach, label).await;
    conflict(format!("{} hat in {wo} schon einen Lagerplatz (#{other})", variant_name(tx, vid).await))
}

fn check_fach_len(tx: &Tx, fach: &Option<String>) -> Result<()> {
    if let Some(f) = fach {
        if let Some((_, max)) = super::misc::too_long(&tx.schema, "bauteilkiste", "lagernr", &Value::Text(f.clone())) {
            return Err(invalid(format!("Fach: höchstens {max} Zeichen")));
        }
    }
    Ok(())
}

/// The place of variant `vid` (of part `bauteil_id`) in box `kid` at compartment
/// `lagernr`: the one it has there already, else a new empty one, checked like
/// [`create_entry`] (length, blocked or joined compartment). The variant must be
/// locked (lock order variant → box). Used by the goods receipt
/// (`orders::receive` with box and compartment), inside the booking transaction.
pub(crate) async fn place_in_box_tx(tx: &mut Tx, vid: i64, bauteil_id: Option<i64>, kid: i64, lagernr: Option<String>) -> Result<i64> {
    let lagernr = norm_fach(lagernr);
    if let Some(id) = place_taken(tx, vid, kid, &lagernr, None).await? {
        return Ok(id);
    }
    crud::lock_box(tx, kid).await?;
    check_fach_len(tx, &lagernr)?;
    super::fachraster::check_place(tx, kid, lagernr.as_deref()).await?;
    let mut d = crate::data! {
        "bauteil_id" => bauteil_id,
        "bauteilvariante_id" => vid,
        "kiste_id" => kid,
        "menge" => 0.0,
        "status" => 0,
    };
    if let Some(f) = lagernr {
        d.insert("lagernr".into(), Value::Text(f));
    }
    crud::insert(tx, "bauteilkiste", &d).await
}

/// Legt einen leeren Lagerplatz (bauteilkiste, Menge 0) für eine Variante an,
/// ohne Buchung. Abgelehnt, wenn die Variante in dieser Kiste schon einen
/// Eintrag mit demselben Fach hat.
pub async fn create_entry(
    db: &Db,
    actor: &Actor,
    variante_id: i64,
    kiste_id: i64,
    lagernr: Option<String>,
    mengemin: Option<f64>,
    bezeichnung: Option<String>,
) -> Result<i64> {
    retrying(|| create_entry_once(db, actor, variante_id, kiste_id, lagernr.clone(), mengemin, bezeichnung.clone(), None)).await
}

/// Like [`create_entry`] for the place of a project's material (kitting box):
/// the new empty place carries `Projekt_ID` (EleLa: reserved for the project).
pub async fn create_project_entry(db: &Db, actor: &Actor, variante_id: i64, kiste_id: i64, lagernr: Option<String>, projekt_id: i64) -> Result<i64> {
    retrying(|| create_entry_once(db, actor, variante_id, kiste_id, lagernr.clone(), None, None, Some(projekt_id))).await
}

#[allow(clippy::too_many_arguments)]
async fn create_entry_once(
    db: &Db,
    actor: &Actor,
    variante_id: i64,
    kiste_id: i64,
    lagernr: Option<String>,
    mengemin: Option<f64>,
    bezeichnung: Option<String>,
    projekt_id: Option<i64>,
) -> Result<i64> {
    let lagernr = norm_fach(lagernr);
    let bezeichnung = norm_fach(bezeichnung);
    if let Some(m) = mengemin {
        if !m.is_finite() || m < 0.0 {
            return Err(invalid("Mindestmenge muss eine Zahl ≥ 0 sein"));
        }
    }
    // Same lock order as a booking that creates an entry: variant, then box.
    let mut tx = db.begin_stock(&actor.user).await?;
    let variante = crud::lock_row(&mut tx, "bauteilvariante", variante_id)
        .await?
        .ok_or_else(|| not_found(format!("Variante #{variante_id} nicht gefunden")))?;
    crud::lock_box(&mut tx, kiste_id).await?;
    check_fach_len(&tx, &lagernr)?;
    super::fachraster::check_place(&mut tx, kiste_id, lagernr.as_deref()).await?;
    if let Some(other) = place_taken(&mut tx, variante_id, kiste_id, &lagernr, None).await? {
        return Err(place_conflict(&mut tx, variante_id, kiste_id, &lagernr, other).await);
    }
    let fach = lagernr.as_ref().map(|s| Value::Text(s.clone()));
    let mut d = crate::data! {
        "bauteil_id" => variante.int("bauteil_id"),
        "bauteilvariante_id" => variante_id,
        "kiste_id" => kiste_id,
        "menge" => 0.0,
        "status" => 0,
    };
    if let Some(v) = fach {
        d.insert("lagernr".into(), v);
    }
    if let Some(m) = mengemin {
        d.insert("mengemin".into(), Value::Float(m));
    }
    if let Some(p) = projekt_id {
        d.insert("projekt_id".into(), Value::Int(p));
    }
    if let Some(b) = bezeichnung {
        let v = Value::Text(b);
        if let Some((_, max)) = super::misc::too_long(&tx.schema, "bauteilkiste", "bezeichnung", &v) {
            return Err(invalid(format!("Inhalt: höchstens {max} Zeichen")));
        }
        d.insert("bezeichnung".into(), v);
    }
    let id = crud::insert(&mut tx, "bauteilkiste", &d).await?;
    tx.commit().await?;
    Ok(id)
}

/// Umlagern: Entnahme an einem Platz, Zugang an einem anderen (eine Transaktion).
pub async fn transfer(
    db: &Db,
    actor: &Actor,
    von_bauteilkiste_id: i64,
    nach_kiste_id: i64,
    menge: f64,
    nach_lagernr: Option<String>,
) -> Result<(BookingResult, BookingResult)> {
    transfer_place(db, actor, von_bauteilkiste_id, nach_kiste_id, menge, nach_lagernr, false).await
}

/// Like [`transfer`]; with `whole_place` the whole stock of a place (also none:
/// `menge` 0) moves the entry itself when the variant has no place at the target
/// yet – box and compartment change, the stock goes along unbooked.
pub async fn transfer_place(
    db: &Db,
    actor: &Actor,
    von_bauteilkiste_id: i64,
    nach_kiste_id: i64,
    menge: f64,
    nach_lagernr: Option<String>,
    whole_place: bool,
) -> Result<(BookingResult, BookingResult)> {
    // 0 only moves a place without stock (checked against the source below)
    if !(menge > 0.0 || (whole_place && menge == 0.0)) {
        return Err(invalid("Menge muss positiv sein"));
    }
    retrying(|| transfer_once(db, actor, von_bauteilkiste_id, nach_kiste_id, menge, nach_lagernr.clone(), whole_place)).await
}

async fn transfer_once(
    db: &Db,
    actor: &Actor,
    von_bauteilkiste_id: i64,
    nach_kiste_id: i64,
    menge: f64,
    nach_lagernr: Option<String>,
    whole_place: bool,
) -> Result<(BookingResult, BookingResult)> {
    let mut tx = db.begin_stock(&actor.user).await?;
    let r = transfer_in_tx(&mut tx, actor, von_bauteilkiste_id, nach_kiste_id, menge, nach_lagernr, whole_place).await?;
    tx.commit().await?;
    Ok(r)
}

/// The transfer of [`transfer_place`] inside the booking transaction `tx`
/// (opened with [`Db::begin_stock`]); the caller commits. Also used by the
/// transfer card of the AI chat, which checks more in the same transaction.
pub async fn transfer_in_tx(
    tx: &mut Tx,
    actor: &Actor,
    von_bauteilkiste_id: i64,
    nach_kiste_id: i64,
    menge: f64,
    nach_lagernr: Option<String>,
    whole_place: bool,
) -> Result<(BookingResult, BookingResult)> {
    if !(menge > 0.0 || (whole_place && menge == 0.0)) {
        return Err(invalid("Menge muss positiv sein"));
    }
    let mut tx = tx;
    let missing = || not_found(format!("Lagereintrag #{von_bauteilkiste_id} nicht gefunden"));
    let peek = crud::get_tx(&mut tx, "bauteilkiste", von_bauteilkiste_id).await?.ok_or_else(missing)?;
    let vid = peek
        .int("bauteilvariante_id")
        .ok_or_else(|| invalid(format!("Lagereintrag #{von_bauteilkiste_id} hat keine Variante")))?;
    // Lock order: the variant (guards creating the target entry), then all its
    // storage entries in ascending ID order – source and possible targets are
    // among them, and the target search below reads the locked rows.
    crud::lock_row(&mut tx, "bauteilvariante", vid).await?;
    let entries = crud::lock_where(&mut tx, "bauteilkiste", "BauteilVariante_ID = ?", &[Value::Int(vid)]).await?;
    let src = entries
        .iter()
        .find(|e| e.int("id") == Some(von_bauteilkiste_id))
        // moved to another variant meanwhile
        .ok_or_else(|| conflict(BUSY_MSG))?;
    // The target box must exist and may not be deleted meanwhile (lock order:
    // after the entries, before the ID locks).
    crud::lock_box(&mut tx, nach_kiste_id).await?;
    // Zielplatz: vorhandener Eintrag gleicher Variante in der Zielkiste (und Fach), sonst neu.
    let nach_lagernr = norm_fach(nach_lagernr);
    check_fach_len(&tx, &nach_lagernr)?;
    super::fachraster::check_place(&mut tx, nach_kiste_id, nach_lagernr.as_deref()).await?;
    // Target: chosen among *all* places of the variant in the target box,
    // the source included, so that "same place" is decided by the same rule.
    let in_box: Vec<&Row> = entries.iter().filter(|t| t.int("kiste_id") == Some(nach_kiste_id)).collect();
    let is_src = |t: &Row| t.int("id") == Some(von_bauteilkiste_id);
    let same = |t: &Row| norm_fach(t.text("lagernr")) == nach_lagernr;
    // matching places, another one than the source first (that also merges
    // duplicates, e.g. "9" and "9 " from EleLa)
    let mut matching: Vec<&Row> = in_box.iter().copied().filter(|t| same(t)).collect();
    matching.sort_by_key(|t| is_src(t));
    let target = match (matching.first(), &nach_lagernr) {
        (Some(t), _) => Some(*t),
        (None, Some(_)) => None,
        // no compartment given, no place without one: the only place, else ask
        (None, None) => match in_box.len() {
            0 => None,
            1 => Some(in_box[0]),
            _ => {
                let mut faecher = Vec::new();
                for e in &in_box {
                    let f = norm_fach(e.text("lagernr")).unwrap_or_else(|| "ohne Fach".into());
                    faecher.push(match e.text("bezeichnung").map(|l| l.trim().to_string()).filter(|l| !l.is_empty()) {
                        Some(l) => format!("{f} ({l})"),
                        None => f,
                    });
                }
                return Err(invalid(format!(
                    "{} liegt in {} in mehreren Fächern ({}) – bitte Zielfach angeben",
                    variant_name(&mut tx, vid).await,
                    box_name(&mut tx, Some(nach_kiste_id)).await,
                    faecher.join(", ")
                )));
            }
        },
    };
    if target.is_some_and(is_src) {
        return Err(invalid("Ziel ist derselbe Lagerplatz wie die Quelle"));
    }
    let existing = target.and_then(|t| t.int("id"));
    // The whole stock of the place (also none at all): with no place of the variant
    // at the target the entry itself moves – box and compartment change, its grid
    // position (that of the old box) is cleared, the stock goes along unbooked.
    let stock = src.float("menge").unwrap_or(0.0);
    let whole = whole_place && (menge - stock).abs() < 1e-9;
    if menge == 0.0 && !whole {
        return Err(invalid("Menge muss positiv sein"));
    }
    if whole && existing.is_none() {
        let mut d = crate::data! { "kiste_id" => nach_kiste_id };
        let lagernr = match &nach_lagernr {
            Some(l) => Value::Text(l.clone()),
            None => tx.schema.coerce("bauteilkiste", "lagernr", Value::Null),
        };
        d.insert("lagernr".into(), lagernr);
        for c in ["lagerposx", "lagerposy", "lagerposz"] {
            if tx.schema.has_col("bauteilkiste", c) {
                let v = tx.schema.coerce("bauteilkiste", c, Value::Null);
                d.insert(c.into(), v);
            }
        }
        crud::update(&mut tx, "bauteilkiste", von_bauteilkiste_id, &d).await?;
        let r = BookingResult { bauteilkiste_id: von_bauteilkiste_id, bewegung_id: 0, menge_vorher: stock, menge_nachher: stock, warnung: None };
        return Ok((r.clone(), r));
    }
    if menge == 0.0 {
        let wo = place_text(&mut tx, Some(nach_kiste_id), &nach_lagernr, None).await;
        return Err(invalid(format!(
            "{} hat in {wo} schon einen Lagerplatz – den leeren Eintrag löschen statt umlagern",
            variant_name(&mut tx, vid).await
        )));
    }
    // Create a new target *before* booking the source: the ID locks of
    // `MAX(ID)+1` are then taken in table order bauteilkiste → bauteilbewegung,
    // like in every other booking path.
    let target_id = match existing {
        Some(id) => id,
        None => {
            let mut d = crate::data! {
                "bauteil_id" => src.int("bauteil_id"),
                "bauteilvariante_id" => vid,
                "kiste_id" => nach_kiste_id,
                "menge" => 0.0,
                "status" => 0,
            };
            if let Some(l) = &nach_lagernr {
                d.insert("lagernr".into(), Value::Text(l.clone()));
            }
            crud::insert(&mut tx, "bauteilkiste", &d).await?
        }
    };
    // journal texts without the content label: Grund holds 200 characters
    let quell_text = place_text(&mut tx, src.int("kiste_id"), &norm_fach(src.text("lagernr")), None).await;
    let ziel_text = place_text(&mut tx, Some(nach_kiste_id), &nach_lagernr, None).await;
    let a = book_in_tx(
        &mut tx,
        actor,
        &Booking {
            bauteilkiste_id: Some(von_bauteilkiste_id),
            delta: -menge,
            reason: Some(format!("Umlagerung nach {ziel_text}")),
            ..Default::default()
        },
    )
    .await?;
    let b = book_in_tx(
        &mut tx,
        actor,
        &Booking {
            bauteilkiste_id: Some(target_id),
            delta: menge,
            reason: Some(format!("Umlagerung von {quell_text}")),
            ..Default::default()
        },
    )
    .await?;
    Ok((a, b))
}

/// Deletes an empty storage place. Refused while it holds or reserves stock, or
/// while an order line that is not finished yet will be stored there. Journal
/// rows and finished order lines stay; their reference to the place is cleared
/// (EleLa may have foreign keys on it). Returns the place text for messages and a
/// warning when reserve places lost their home place with it.
pub async fn delete_entry(db: &Db, actor: &Actor, id: i64) -> Result<(String, Option<String>)> {
    retrying(|| delete_entry_once(db, actor, id)).await
}

async fn delete_entry_once(db: &Db, actor: &Actor, id: i64) -> Result<(String, Option<String>)> {
    // Stock lock and the variant first, like a booking: no booking can slip in
    // between the check and the delete.
    let mut tx = db.begin_stock(&actor.user).await?;
    let p = [Value::Int(id)];
    // order lines first (lock order of Db::begin_stock: bestellen → variant → entry)
    let orders = if tx.schema.has_col("bestellen", "BauteilKiste_ID") {
        crud::lock_where(&mut tx, "bestellen", "BauteilKiste_ID = ?", &p).await?
    } else {
        Vec::new()
    };
    let entry = lock_entry(&mut tx, id).await?;
    // An order line being created holds a key-share lock on the place
    // (crud::lock_ref) that lock_entry's row lock does not wait for on
    // PostgreSQL: lock it exclusively, then look at the order lines again. A
    // line that appeared since the snapshot above refuses the delete as busy
    // (try again): the lines must be locked before the place (lock order).
    if tx.backend != crate::db::Backend::Sqlite {
        tx.query("SELECT ID FROM bauteilkiste WHERE ID = ? FOR UPDATE", &p).await?;
    }
    let orders = if tx.schema.has_col("bestellen", "BauteilKiste_ID") {
        let fresh = tx.query("SELECT ID, Status, Archiv FROM bestellen WHERE BauteilKiste_ID = ? ORDER BY ID", &p).await?;
        let ids = |rows: &[crate::db::Row]| rows.iter().filter_map(|r| r.int("id")).collect::<Vec<_>>();
        let (mut a, mut b) = (ids(&orders), ids(&fresh));
        a.sort_unstable();
        b.sort_unstable();
        // lines that appeared meanwhile and are open refuse below with their
        // own message; anything else changed means: try again
        if a != b && !fresh.iter().any(|o| o.int("status").is_some_and(super::codes::best_einzulagern) && o.int("archiv").unwrap_or(0) == 0) {
            return Err(conflict(crate::db::BUSY_MSG));
        }
        fresh
    } else {
        orders
    };
    let text = entry_text(&mut tx, &entry).await;
    let menge = entry.float("menge").unwrap_or(0.0);
    if menge.abs() > 1e-9 {
        return Err(conflict(format!("{text} hat noch {menge} Stück Bestand – erst ausbuchen oder umlagern")));
    }
    let res = entry.float("mengeres").unwrap_or(0.0);
    if res.abs() > 1e-9 {
        return Err(conflict(format!("{text} hat {res} Stück reserviert – erst die Reservierung lösen")));
    }
    // open, ordered, delivered, partly delivered or "later": still to be stored there
    let open = orders
        .iter()
        .filter(|o| o.int("status").is_some_and(super::codes::best_einzulagern) && o.int("archiv").unwrap_or(0) == 0)
        .count();
    if open > 0 {
        return Err(conflict(format!(
            "{text} ist Ziel von {open} offenen Bestellposition(en) – erst dort einen anderen Lagerplatz wählen"
        )));
    }
    // Kept history: clear the reference row by row (stamped and audited).
    for t in ["bauteilbewegung", "bestellen"] {
        if !tx.schema.has_col(t, "BauteilKiste_ID") {
            continue;
        }
        let rows = crud::lock_where(&mut tx, t, "BauteilKiste_ID = ?", &p).await?;
        for r in rows {
            if let Some(rid) = r.int("id") {
                let null = tx.schema.coerce(t, "bauteilkiste_id", Value::Null);
                crud::update(&mut tx, t, rid, &crate::data! {"bauteilkiste_id" => null}).await?;
            }
        }
    }
    if crud::delete(&mut tx, "bauteilkiste", id).await? == 0 {
        return Err(not_found(format!("Lagereintrag #{id} nicht gefunden")));
    }
    // ElagER's data of the place (maximum, reserve link) goes with it
    let orphans = super::reserve::forget_place(&mut tx, id).await?;
    let warnung = (!orphans.is_empty()).then(|| {
        let list: Vec<String> = orphans.iter().map(|o| format!("#{o}")).collect();
        format!("Reserveplatz {} hat keinen Stammplatz mehr – Bestand dort prüfen und einem anderen Lagerplatz zuordnen", list.join(", "))
    });
    tx.commit().await?;
    Ok((text, warnung))
}

/// Lagerplatz-Stammdaten (Kiste, Fach, Mindestmenge …) ändern – ohne Mengenänderung.
/// ElagER's own fields of the place go to its table (`domain::reserve`):
/// `hoechstmenge` (maximum quantity, empty = none) and `stammplatz_id` (the home
/// place a reserve place refills, empty = none).
pub async fn update_entry(db: &Db, actor: &Actor, id: i64, mut data: Data) -> Result<()> {
    if data.shift_remove("menge").is_some() {
        return Err(invalid("Menge nur über Buchung/Inventur ändern (für lückenloses Journal)"));
    }
    let max = data.shift_remove("hoechstmenge").map(|v| super::reserve::parse_max(&v)).transpose()?;
    let home = match data.shift_remove("stammplatz_id") {
        None => None,
        Some(Value::Null | Value::NullOf(_)) => Some(None),
        Some(Value::Text(t)) if t.trim().is_empty() => Some(None),
        Some(v) => Some(Some(v.as_i64().ok_or_else(|| invalid("stammplatz_id muss eine Lagerplatznummer sein"))?)),
    };
    let extra = super::reserve::ExtraChange { hoechstmenge: max, stammplatz_id: home };
    if !data.is_empty() {
        return update_fields(db, actor, id, data, &extra).await;
    }
    // ElagER's fields only: one transaction, checked before anything is written
    let mut tx = db.begin(&actor.user).await?;
    if extra.is_empty() {
        crud::get_tx(&mut tx, "bauteilkiste", id).await?.ok_or_else(|| not_found(format!("Lagereintrag #{id} nicht gefunden")))?;
    }
    super::reserve::apply_tx(&mut tx, id, &extra).await?;
    tx.commit().await
}

/// EleLa's fields of a place and ElagER's (`extra`) in one transaction.
async fn update_fields(db: &Db, actor: &Actor, id: i64, data: Data, extra: &super::reserve::ExtraChange) -> Result<()> {
    // Moving an entry to another variant/part would bypass the booking locks
    // (they lock the variant first) and break the journal: refused like menge.
    if ["bauteilvariante_id", "bauteil_id"].iter().any(|k| data.contains_key(*k)) {
        return Err(invalid(
            "Variante/Bauteil eines Lagereintrags lassen sich nicht ändern – Bestand umbuchen \
             und einen neuen Lagereintrag anlegen",
        ));
    }
    if let Some(v) = data.get("mengemin") {
        let ok = match v {
            Value::Null | Value::NullOf(_) => true,
            Value::Text(t) if t.trim().is_empty() => true,
            _ => v.as_f64().is_some_and(|m| m.is_finite() && m >= 0.0),
        };
        if !ok {
            return Err(invalid("Mindestmenge muss eine Zahl ≥ 0 sein"));
        }
    }
    {
        let schema = db.schema().await;
        if let Some((col, max)) = data.iter().find_map(|(k, v)| super::misc::too_long(&schema, "bauteilkiste", k, v)) {
            return Err(invalid(format!("{col}: höchstens {max} Zeichen")));
        }
    }
    if !data.contains_key("kiste_id") && !data.contains_key("lagernr") {
        let mut tx = db.begin(&actor.user).await?;
        super::reserve::apply_tx(&mut tx, id, extra).await?;
        crud::update(&mut tx, "bauteilkiste", id, &data).await?;
        tx.commit().await?;
        return Ok(());
    }
    // Box or compartment may change: same locks as creating a place (variant,
    // then box), so no second place with the same compartment can appear.
    retrying(|| update_place_once(db, actor, id, data.clone(), extra)).await
}

async fn update_place_once(db: &Db, actor: &Actor, id: i64, mut data: Data, extra: &super::reserve::ExtraChange) -> Result<()> {
    let mut tx = db.begin_stock(&actor.user).await?;
    let entry = lock_entry(&mut tx, id).await?;
    let kiste = match data.get("kiste_id") {
        Some(Value::Null) => None,
        Some(Value::Text(t)) if t.trim().is_empty() => None,
        Some(v) => Some(v.as_i64().ok_or_else(|| invalid("kiste_id muss eine Zahl sein"))?),
        None => entry.int("kiste_id"),
    };
    let fach = match data.get("lagernr") {
        Some(Value::Text(s)) => norm_fach(Some(s.clone())),
        Some(Value::Int(n)) => Some(n.to_string()),
        Some(Value::Float(f)) => Some(f.to_string()),
        Some(Value::Null) => None,
        Some(_) => return Err(invalid("lagernr muss Text sein")),
        None => norm_fach(entry.text("lagernr")),
    };
    if matches!(data.get("kiste_id"), Some(Value::Text(_))) {
        let v = match kiste {
            Some(k) => Value::Int(k),
            None => tx.schema.coerce("bauteilkiste", "kiste_id", Value::Null),
        };
        data.insert("kiste_id".into(), v);
    }
    if data.contains_key("lagernr") {
        check_fach_len(&tx, &fach)?;
        let v = match &fach {
            Some(f) => Value::Text(f.clone()),
            None => tx.schema.coerce("bauteilkiste", "lagernr", Value::Null),
        };
        data.insert("lagernr".into(), v);
    }
    if let Some(k) = kiste {
        let moved = Some(k) != entry.int("kiste_id") || fach != norm_fach(entry.text("lagernr"));
        if data.contains_key("kiste_id") || moved {
            crud::lock_box(&mut tx, k).await?;
        }
        if moved {
            super::fachraster::check_place(&mut tx, k, fach.as_deref()).await?;
        }
        if let (true, Some(vid)) = (moved, entry.int("bauteilvariante_id")) {
            if let Some(other) = place_taken(&mut tx, vid, k, &fach, Some(id)).await? {
                return Err(place_conflict(&mut tx, vid, k, &fach, other).await);
            }
        }
    }
    super::reserve::apply_tx(&mut tx, id, extra).await?;
    crud::update(&mut tx, "bauteilkiste", id, &data).await?;
    tx.commit().await?;
    Ok(())
}

/// Letzte Lagerbewegungen (alle Bauteile). Without `with_zero` the journal rows
/// without a change (a count confirming the stock, PMMenge 0) are left out.
pub async fn recent_movements(db: &Db, limit: i64, with_zero: bool) -> Result<Vec<Row>> {
    let cond = if with_zero { "" } else { "WHERE COALESCE(w.PMMenge, 0) <> 0 " };
    db.query(
        &format!(
            "SELECT w.*, b.Bezeichnung AS bauteil, v.Bezeichnung AS variante, x.Bezeichnung AS kiste \
             FROM bauteilbewegung w \
             LEFT JOIN bauteil b ON b.ID = w.Bauteil_ID \
             LEFT JOIN bauteilvariante v ON v.ID = w.BauteilVariante_ID \
             LEFT JOIN bauteilkiste k ON k.ID = w.BauteilKiste_ID \
             LEFT JOIN kiste x ON x.ID = k.Kiste_ID \
             {cond}ORDER BY w.Datum DESC, w.ID DESC LIMIT {}",
            limit.clamp(1, 2000)
        ),
        &[],
    )
    .await
}

/// Lagereinträge mit unterschrittener Mindestmenge (EleLa: MengeMin >= Menge, MengeMin > 0).
pub async fn below_minimum(db: &Db) -> Result<Vec<Row>> {
    db.query(
        &format!(
            "SELECT k.ID AS bauteilkiste_id, k.Bauteil_ID, k.BauteilVariante_ID, b.Bezeichnung AS bauteil, \
             v.Bezeichnung AS variante, g.Bezeichnung AS gehause, x.Bezeichnung AS kiste, k.Lagernr, \
             k.Menge, k.MengeMin, v.MengeBestellen, \
             (SELECT COALESCE(SUM(o.Menge), 0) FROM bestellen o WHERE o.BauteilVariante_ID = k.BauteilVariante_ID \
                AND o.Status IN {} AND (o.Archiv = 0 OR o.Archiv IS NULL)) AS menge_bestellt \
             FROM bauteilkiste k \
             LEFT JOIN bauteil b ON b.ID = k.Bauteil_ID \
             LEFT JOIN bauteilvariante v ON v.ID = k.BauteilVariante_ID \
             LEFT JOIN gehause g ON g.ID = v.Gehause_ID \
             LEFT JOIN kiste x ON x.ID = k.Kiste_ID \
             WHERE k.MengeMin > 0 AND k.MengeMin >= COALESCE(k.Menge, 0) \
             ORDER BY b.Bezeichnung, v.Bezeichnung",
            super::codes::BEST_OFFEN_SET
        ),
        &[],
    )
    .await
}

#[cfg(test)]
mod tests {
    //! Concurrency of stock bookings: no lost booking, no gap in the journal
    //! (`bauteilbewegung.Menge` = running stock), no duplicate storage entry,
    //! no duplicate ID, no deadlock. Several `Db` objects on one database stand
    //! for several processes; within one `Db` the process mutex applies.
    //!
    //! Every scenario runs in its own task; the objects it created are removed
    //! afterwards even if it panicked (see [`guarded`]).
    use super::*;
    use crate::db::ConnectOptions;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    const N: usize = 40;
    const START: f64 = 100.0;
    /// User name of all test writes; the cleanup removes their audit rows.
    const USER: &str = "mutex-test";

    /// Delta of booking `i`: alternating receipts and withdrawals.
    fn delta(i: usize) -> f64 {
        if i.is_multiple_of(2) {
            5.0
        } else {
            -2.0
        }
    }

    fn actor() -> Actor {
        Actor::new(USER)
    }

    async fn scratch_sqlite(dir: &std::path::Path) -> String {
        let path = dir.join("stock.sq3");
        let url = format!("sqlite://{}", path.display());
        let db = Db::connect(ConnectOptions { url: url.clone(), readonly: false, create: true })
            .await
            .unwrap();
        db.execute_raw(include_str!("../../reference/elela_v4_schema_sqlite.sql"))
            .await
            .unwrap();
        url
    }

    async fn connect(url: &str) -> Db {
        Db::connect(ConnectOptions { url: url.into(), readonly: false, create: false })
            .await
            .unwrap()
    }

    async fn sqlite_dbs(dir: &std::path::Path, n: usize) -> Vec<Db> {
        let url = scratch_sqlite(dir).await;
        let mut dbs = Vec::new();
        for _ in 0..n {
            dbs.push(connect(&url).await);
        }
        dbs
    }

    // ---------------------------------------------------------------- fixtures

    /// Everything a scenario created; removed by [`cleanup`].
    #[derive(Default)]
    struct Scratch {
        bauteile: Vec<i64>,
        varianten: Vec<i64>,
        kisten: Vec<i64>,
        bestellungen: Vec<i64>,
        projekte: Vec<i64>,
    }
    type S = Arc<Mutex<Scratch>>;

    async fn insert(db: &Db, table: &str, d: Data) -> i64 {
        let mut tx = db.begin(USER).await.unwrap();
        let id = crud::insert(&mut tx, table, &d).await.unwrap();
        tx.commit().await.unwrap();
        id
    }

    /// Part with one variant; returns (bauteil, variante).
    async fn part(db: &Db, s: &S, tag: &str) -> (i64, i64) {
        let b = insert(db, "bauteil", crate::data! {"tree_typ_id" => 0, "bezeichnung" => tag}).await;
        s.lock().unwrap().bauteile.push(b);
        let v = insert(
            db,
            "bauteilvariante",
            crate::data! {"bauteil_id" => b, "bezeichnung" => tag, "smd" => 0, "status" => 0},
        )
        .await;
        s.lock().unwrap().varianten.push(v);
        (b, v)
    }

    async fn kiste(db: &Db, s: &S, tag: &str) -> i64 {
        let k = insert(db, "kiste", crate::data! {"bezeichnung" => tag}).await;
        s.lock().unwrap().kisten.push(k);
        k
    }

    /// Storage entry (removed with its variant).
    async fn entry(db: &Db, (b, v): (i64, i64), k: i64, menge: f64) -> i64 {
        insert(
            db,
            "bauteilkiste",
            crate::data! {"bauteil_id" => b, "bauteilvariante_id" => v, "kiste_id" => k, "menge" => menge, "status" => 0},
        )
        .await
    }

    async fn cleanup(db: &Db, s: &Scratch) {
        fn del(sql: &'static str, ids: &[i64]) -> Vec<(&'static str, i64)> {
            ids.iter().map(|id| (sql, *id)).collect()
        }
        let mut steps = Vec::new();
        steps.extend(del("DELETE FROM projektpos WHERE Projekt_ID = ?", &s.projekte));
        steps.extend(del("DELETE FROM projekt WHERE ID = ?", &s.projekte));
        steps.extend(del("DELETE FROM bestellen WHERE ID = ?", &s.bestellungen));
        // By part as well: variants created inside a scenario (and orphans of
        // a failed one) are not listed in `varianten`.
        steps.extend(del("DELETE FROM bauteilbewegung WHERE Bauteil_ID = ?", &s.bauteile));
        steps.extend(del("DELETE FROM bauteilkiste WHERE Bauteil_ID = ?", &s.bauteile));
        steps.extend(del("DELETE FROM bauteilvariante WHERE Bauteil_ID = ?", &s.bauteile));
        steps.extend(del("DELETE FROM bauteilbewegung WHERE BauteilVariante_ID = ?", &s.varianten));
        steps.extend(del("DELETE FROM bauteilkiste WHERE BauteilVariante_ID = ?", &s.varianten));
        steps.extend(del("DELETE FROM bauteilvariante WHERE ID = ?", &s.varianten));
        steps.extend(del("DELETE FROM bauteil WHERE ID = ?", &s.bauteile));
        steps.extend(del("DELETE FROM kiste WHERE ID = ?", &s.kisten));
        // Retried, so a transient lock problem does not leave test data behind.
        let mut last = None;
        for _ in 0..3 {
            match cleanup_once(db, &steps).await {
                Ok(()) => return,
                Err(e) => last = Some(e),
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        panic!("cleanup failed, test data left behind: {:#}", last.unwrap());
    }

    async fn cleanup_once(db: &Db, steps: &[(&'static str, i64)]) -> Result<()> {
        let mut tx = db.begin(USER).await?;
        for (sql, id) in steps {
            tx.execute(sql, &[Value::Int(*id)]).await?;
        }
        // Audit rows of the test writes (only if the ElagER DDL is installed).
        if tx.schema.has_table("elager_audit") {
            tx.execute("DELETE FROM elager_audit WHERE username = ?", &[Value::Text(USER.into())])
                .await?;
        }
        tx.commit().await
    }

    /// Runs `scenario` in its own task, then removes what it created – also
    /// when it panicked (the panic is passed on afterwards).
    async fn guarded<F, Fut>(db: &Db, scenario: F) -> Vec<String>
    where
        F: FnOnce(S) -> Fut,
        Fut: std::future::Future<Output = Vec<String>> + Send + 'static,
    {
        let s: S = Arc::default();
        let r = tokio::spawn(scenario(s.clone())).await;
        let scratch = std::mem::take(&mut *s.lock().unwrap_or_else(|e| e.into_inner()));
        cleanup(db, &scratch).await;
        match r {
            Ok(problems) => problems,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }

    // ----------------------------------------------------------------- checks

    async fn stock_of(db: &Db, entry: i64) -> f64 {
        db.scalar("SELECT Menge FROM bauteilkiste WHERE ID = ?", &[Value::Int(entry)])
            .await
            .unwrap()
            .as_f64()
            .unwrap_or(f64::NAN)
    }

    async fn entries_of(db: &Db, v: i64) -> Vec<Row> {
        db.query("SELECT * FROM bauteilkiste WHERE BauteilVariante_ID = ? ORDER BY ID", &[Value::Int(v)])
            .await
            .unwrap()
    }

    /// Journal of `entry`: `n` rows (if given), each `Menge` the running stock
    /// from `start`, ending at the entry's current stock.
    async fn check_journal(db: &Db, tag: &str, entry: i64, start: f64, n: Option<usize>, p: &mut Vec<String>) {
        let journal = db
            .query(
                "SELECT PMMenge, Menge FROM bauteilbewegung WHERE BauteilKiste_ID = ? ORDER BY ID",
                &[Value::Int(entry)],
            )
            .await
            .unwrap();
        if let Some(n) = n {
            if journal.len() != n {
                p.push(format!("{tag}: entry #{entry} has {} journal rows, expected {n}", journal.len()));
            }
        }
        let mut running = start;
        for (i, r) in journal.iter().enumerate() {
            running += r.float("pmmenge").unwrap_or(0.0);
            if r.float("menge") != Some(running) {
                p.push(format!("{tag}: entry #{entry} journal row {i}: Menge {:?}, running stock {running}", r.float("menge")));
            }
        }
        let now = stock_of(db, entry).await;
        if running != now {
            p.push(format!("{tag}: entry #{entry} journal ends at {running}, stock is {now}"));
        }
    }

    async fn results<T>(tasks: Vec<tokio::task::JoinHandle<Result<T>>>) -> Vec<Result<T, String>> {
        let mut out = Vec::new();
        for t in tasks {
            out.push(t.await.unwrap().map_err(|e| format!("{e:#}")));
        }
        out
    }

    fn unexpected<T>(tag: &str, r: &[Result<T, String>], allowed: &[&str], p: &mut Vec<String>) {
        for e in r.iter().filter_map(|r| r.as_ref().err()) {
            if !allowed.iter().any(|a| e.contains(a)) {
                p.push(format!("{tag}: unexpected error: {e}"));
            }
        }
    }

    // -------------------------------------------------------------- scenarios

    /// `N` parallel bookings; task `i` uses `dbs[i % dbs.len()]` and storage
    /// entry `i % entries` (with two `Db` and two entries every process books
    /// its own entry: only the ID generation is shared).
    async fn s_bookings(dbs: Vec<Db>, tag: String, entries: usize, s: S) -> Vec<String> {
        let db = &dbs[0];
        let mut ids = Vec::new();
        for e in 0..entries {
            let pv = part(db, &s, &format!("{tag}-{e}")).await;
            let k = kiste(db, &s, &format!("{tag}-{e}")).await;
            ids.push(entry(db, pv, k, START).await);
        }
        let mut tasks = Vec::new();
        for i in 0..N {
            let db = dbs[i % dbs.len()].clone();
            let e = ids[i % entries];
            tasks.push(tokio::spawn(async move {
                let b = Booking { bauteilkiste_id: Some(e), delta: delta(i), ..Default::default() };
                book(&db, &actor(), &b).await
            }));
        }
        let r = results(tasks).await;
        let mut p = Vec::new();
        unexpected(&tag, &r, &[], &mut p);
        for (e, id) in ids.iter().enumerate() {
            let mine: Vec<usize> = (0..N).filter(|i| i % entries == e).collect();
            let expected = START + mine.iter().map(|i| delta(*i)).sum::<f64>();
            let menge = stock_of(db, *id).await;
            if menge != expected {
                p.push(format!("{tag}: entry #{id} final stock {menge}, expected {expected} (lost bookings)"));
            }
            check_journal(db, &tag, *id, START, Some(mine.len()), &mut p).await;
        }
        p
    }

    /// `N` parallel `receive` (rest quantity) of the same order line of 10
    /// packs × VPE 2: exactly one succeeds, the stock grows by 20 once.
    async fn s_receive(dbs: Vec<Db>, tag: String, s: S) -> Vec<String> {
        let db = &dbs[0];
        let pv = part(db, &s, &tag).await;
        let k = kiste(db, &s, &tag).await;
        let e = entry(db, pv, k, START).await;
        let o = insert(
            db,
            "bestellen",
            crate::data! {"bauteil_id" => pv.0, "bauteilvariante_id" => pv.1, "bauteilkiste_id" => e,
            "menge" => 10.0, "lief1_mengevpe" => 2.0, "uselief12" => 1, "status" => 1},
        )
        .await;
        s.lock().unwrap().bestellungen.push(o);
        let mut tasks = Vec::new();
        for i in 0..N {
            let db = dbs[i % dbs.len()].clone();
            tasks.push(tokio::spawn(async move {
                super::super::orders::receive(&db, &actor(), o, &Default::default()).await
            }));
        }
        let r = results(tasks).await;
        let mut p = Vec::new();
        let ok = r.iter().filter(|r| r.is_ok()).count();
        if ok != 1 {
            p.push(format!("{tag}: {ok} receives succeeded, expected exactly 1"));
        }
        unexpected(&tag, &r, &["nichts mehr offen"], &mut p);
        let menge = stock_of(db, e).await;
        if menge != START + 20.0 {
            p.push(format!("{tag}: final stock {menge}, expected {}", START + 20.0));
        }
        let summe = db
            .scalar("SELECT Lager_MengeVPESum FROM bestellen WHERE ID = ?", &[Value::Int(o)])
            .await
            .unwrap()
            .as_f64();
        if summe != Some(10.0) {
            p.push(format!("{tag}: Lager_MengeVPESum {summe:?}, expected 10"));
        }
        check_journal(db, &tag, e, START, Some(1), &mut p).await;
        // A target entry of another variant is refused.
        let other = part(db, &s, &format!("{tag}-other")).await;
        let foreign = entry(db, other, k, 0.0).await;
        let o2 = insert(
            db,
            "bestellen",
            crate::data! {"bauteil_id" => pv.0, "bauteilvariante_id" => pv.1, "menge" => 1.0, "uselief12" => 1, "status" => 1},
        )
        .await;
        s.lock().unwrap().bestellungen.push(o2);
        let rcv = super::super::orders::Receive { bauteilkiste_id: Some(foreign), ..Default::default() };
        match super::super::orders::receive(db, &actor(), o2, &rcv).await {
            Err(e) if e.to_string().contains("gehört nicht zu Variante") => {}
            other => p.push(format!("{tag}: receive into an entry of another variant: {:?}", other.map(|r| r.stueck))),
        }
        p
    }

    /// `N` parallel receipts by `variante_id` on a variant without storage
    /// entry: exactly one entry is created and holds all pieces.
    async fn s_new_entry(dbs: Vec<Db>, tag: String, s: S) -> Vec<String> {
        let db = &dbs[0];
        let (_, v) = part(db, &s, &tag).await;
        let mut tasks = Vec::new();
        for i in 0..N {
            let db = dbs[i % dbs.len()].clone();
            tasks.push(tokio::spawn(async move {
                let b = Booking { variante_id: Some(v), delta: 1.0, anlegen: true, ..Default::default() };
                book(&db, &actor(), &b).await
            }));
        }
        let r = results(tasks).await;
        let mut p = Vec::new();
        unexpected(&tag, &r, &[], &mut p);
        let entries = entries_of(db, v).await;
        if entries.len() != 1 {
            p.push(format!("{tag}: {} storage entries created, expected 1", entries.len()));
        } else {
            let id = entries[0].int("id").unwrap();
            if entries[0].float("menge") != Some(N as f64) {
                p.push(format!("{tag}: stock {:?}, expected {N}", entries[0].float("menge")));
            }
            check_journal(db, &tag, id, 0.0, Some(N), &mut p).await;
        }
        p
    }

    /// Transfers in opposite directions between two entries (A → box of B,
    /// B → box of A): no deadlock, nothing lost, no new entry.
    async fn s_transfer_cross(dbs: Vec<Db>, tag: String, s: S) -> Vec<String> {
        let db = &dbs[0];
        let pv = part(db, &s, &tag).await;
        let (k1, k2) = (kiste(db, &s, &format!("{tag}-1")).await, kiste(db, &s, &format!("{tag}-2")).await);
        let (a, b) = (entry(db, pv, k1, START).await, entry(db, pv, k2, START).await);
        let mut tasks = Vec::new();
        for i in 0..N {
            let db = dbs[i % dbs.len()].clone();
            let (from, to) = if i.is_multiple_of(2) { (a, k2) } else { (b, k1) };
            tasks.push(tokio::spawn(async move { transfer(&db, &actor(), from, to, 1.0, None).await }));
        }
        let r = results(tasks).await;
        let mut p = Vec::new();
        unexpected(&tag, &r, &[], &mut p);
        for e in [a, b] {
            let m = stock_of(db, e).await;
            if m != START {
                p.push(format!("{tag}: entry #{e} stock {m}, expected {START}"));
            }
            check_journal(db, &tag, e, START, Some(N), &mut p).await;
        }
        let n = entries_of(db, pv.1).await.len();
        if n != 2 {
            p.push(format!("{tag}: {n} storage entries, expected 2"));
        }
        p
    }

    /// Productions (1 piece each) against transfers that move the stock into a
    /// new entry in a third box. The stock is tight but always sufficient, so
    /// no production may fail with "reicht nicht".
    async fn s_produce_transfer(dbs: Vec<Db>, tag: String, s: S) -> Vec<String> {
        let db = &dbs[0];
        let pv = part(db, &s, &tag).await;
        let (k1, k3) = (kiste(db, &s, &format!("{tag}-1")).await, kiste(db, &s, &format!("{tag}-3")).await);
        let start = N as f64;
        let a = entry(db, pv, k1, start).await;
        let pj = insert(db, "projekt", crate::data! {"bezeichnung" => tag.clone()}).await;
        s.lock().unwrap().projekte.push(pj);
        insert(
            db,
            "projektpos",
            crate::data! {"projekt_id" => pj, "bauteil_id" => pv.0, "bauteilvariante_id" => pv.1, "menge" => 1.0},
        )
        .await;
        let mut tasks = Vec::new();
        let mut produces = 0;
        for i in 0..N {
            let db = dbs[i % dbs.len()].clone();
            if i.is_multiple_of(2) {
                produces += 1;
                tasks.push(tokio::spawn(async move {
                    super::super::projects::produce(&db, &actor(), pj, 1.0, false).await.map(|_| ())
                }));
            } else {
                tasks.push(tokio::spawn(async move { transfer(&db, &actor(), a, k3, 1.0, None).await.map(|_| ()) }));
            }
        }
        let r = results(tasks).await;
        let mut p = Vec::new();
        // A transfer may legitimately find A empty (productions took from it).
        unexpected(&tag, &r, &["Nicht genug Bestand in"], &mut p);
        for (i, x) in r.iter().enumerate() {
            if i.is_multiple_of(2) && x.is_err() {
                p.push(format!("{tag}: production {i} failed: {}", x.as_ref().err().unwrap()));
            }
        }
        let entries = entries_of(db, pv.1).await;
        if entries.len() > 2 {
            p.push(format!("{tag}: {} storage entries, expected at most 2", entries.len()));
        }
        let total: f64 = entries.iter().filter_map(|e| e.float("menge")).sum();
        if total != start - produces as f64 {
            p.push(format!("{tag}: total stock {total}, expected {}", start - produces as f64));
        }
        for e in &entries {
            let id = e.int("id").unwrap();
            check_journal(db, &tag, id, if id == a { start } else { 0.0 }, None, &mut p).await;
        }
        p
    }

    /// `delete_variant` against receipts on its (empty) entry: the variant is
    /// either deleted with no successful receipt, or kept with all of them.
    async fn s_delete_vs_book(dbs: Vec<Db>, tag: String, s: S) -> Vec<String> {
        let mut p = Vec::new();
        for round in 0..5 {
            let tag = format!("{tag}-r{round}");
            let db = &dbs[0];
            let pv = part(db, &s, &tag).await;
            let k = kiste(db, &s, &tag).await;
            let e = entry(db, pv, k, 0.0).await;
            let mut tasks = Vec::new();
            for i in 0..N / 4 {
                let db = dbs[i % dbs.len()].clone();
                tasks.push(tokio::spawn(async move {
                    let b = Booking { bauteilkiste_id: Some(e), delta: 1.0, ..Default::default() };
                    book(&db, &actor(), &b).await.map(|_| ())
                }));
            }
            let del_db = dbs[dbs.len() - 1].clone();
            let del = tokio::spawn(async move { super::super::parts::delete_variant(&del_db, &actor(), pv.1).await });
            let r = results(tasks).await;
            let deleted = del.await.unwrap();
            let ok = r.iter().filter(|x| x.is_ok()).count();
            unexpected(&tag, &r, &["nicht gefunden"], &mut p);
            match deleted {
                Ok(()) => {
                    let left = db
                        .scalar("SELECT COUNT(*) FROM bauteilbewegung WHERE BauteilVariante_ID = ?", &[Value::Int(pv.1)])
                        .await
                        .unwrap()
                        .as_i64()
                        .unwrap_or(-1)
                        + entries_of(db, pv.1).await.len() as i64;
                    if ok > 0 || left != 0 {
                        p.push(format!("{tag}: variant deleted although {ok} receipts succeeded ({left} rows left)"));
                    }
                }
                Err(err) => {
                    if !err.to_string().contains("Bestand") {
                        p.push(format!("{tag}: delete failed unexpectedly: {err:#}"));
                    }
                    let m = stock_of(db, e).await;
                    if m != ok as f64 {
                        p.push(format!("{tag}: stock {m}, but {ok} receipts succeeded"));
                    }
                    check_journal(db, &tag, e, 0.0, Some(ok), &mut p).await;
                }
            }
        }
        p
    }

    /// Transfers into new boxes (insert of a storage entry, then journal)
    /// against receipts by variant that create an entry (same insert order):
    /// the ID locks of `MAX(ID)+1` must not deadlock.
    async fn s_id_locks(dbs: Vec<Db>, tag: String, s: S) -> Vec<String> {
        let db = &dbs[0];
        let pv = part(db, &s, &tag).await;
        let k0 = kiste(db, &s, &format!("{tag}-src")).await;
        let a = entry(db, pv, k0, START).await;
        let mut targets = Vec::new();
        let mut fresh = Vec::new();
        for i in 0..N / 2 {
            targets.push(kiste(db, &s, &format!("{tag}-k{i}")).await);
            fresh.push(part(db, &s, &format!("{tag}-w{i}")).await.1);
        }
        let mut tasks = Vec::new();
        for i in 0..N {
            let db = dbs[i % dbs.len()].clone();
            let (k, w) = (targets[i / 2], fresh[i / 2]);
            tasks.push(tokio::spawn(async move {
                if i.is_multiple_of(2) {
                    transfer(&db, &actor(), a, k, 1.0, None).await.map(|_| ())
                } else {
                    let b = Booking { variante_id: Some(w), delta: 1.0, anlegen: true, ..Default::default() };
                    book(&db, &actor(), &b).await.map(|_| ())
                }
            }));
        }
        let r = results(tasks).await;
        let mut p = Vec::new();
        unexpected(&tag, &r, &[], &mut p);
        let m = stock_of(db, a).await;
        if m != START - (N / 2) as f64 {
            p.push(format!("{tag}: source stock {m}, expected {}", START - (N / 2) as f64));
        }
        if entries_of(db, pv.1).await.len() != 1 + N / 2 {
            p.push(format!("{tag}: expected {} storage entries of the transferred variant", 1 + N / 2));
        }
        for w in fresh {
            let e = entries_of(db, w).await;
            if e.len() != 1 || e[0].float("menge") != Some(1.0) {
                p.push(format!("{tag}: variant #{w} has {} entries", e.len()));
            }
        }
        p
    }

    /// `delete_part` against `create_variant` (with an empty storage entry in a
    /// box) of the same part: afterwards either the part is gone together with
    /// every variant and entry, or it exists with all successfully created
    /// variants. A variant created while the delete ran must not be left
    /// behind without its part.
    async fn s_delete_part_vs_variant(dbs: Vec<Db>, tag: String, s: S) -> Vec<String> {
        let mut p = Vec::new();
        for round in 0..8 {
            let tag = format!("{tag}-r{round}");
            let db = &dbs[0];
            let (b, _) = part(db, &s, &tag).await;
            let k = kiste(db, &s, &tag).await;
            let mut tasks = Vec::new();
            for i in 0..N / 4 {
                let db = dbs[i % dbs.len()].clone();
                let tag = format!("{tag}-v{i}");
                tasks.push(tokio::spawn(async move {
                    let d = crate::data! {"bauteil_id" => b, "bezeichnung" => tag, "kiste_id" => k};
                    super::super::parts::create_variant(&db, &actor(), d).await
                }));
            }
            let del_db = dbs[dbs.len() - 1].clone();
            let del = tokio::spawn(async move { super::super::parts::delete_part(&del_db, &actor(), b).await });
            let r = results(tasks).await;
            let deleted = del.await.unwrap();
            unexpected(&tag, &r, &["nicht gefunden"], &mut p);
            let count = |sql: &'static str| async move {
                db.scalar(sql, &[Value::Int(b)]).await.unwrap().as_i64().unwrap_or(-1)
            };
            let parts = count("SELECT COUNT(*) FROM bauteil WHERE ID = ?").await;
            let variants = count("SELECT COUNT(*) FROM bauteilvariante WHERE Bauteil_ID = ?").await;
            let entries = count("SELECT COUNT(*) FROM bauteilkiste WHERE Bauteil_ID = ?").await;
            match deleted {
                Ok(()) => {
                    if parts != 0 || variants != 0 || entries != 0 {
                        p.push(format!(
                            "{tag}: part deleted, but {parts} part / {variants} variants / {entries} entries left (orphans)"
                        ));
                    }
                }
                Err(e) => p.push(format!("{tag}: delete_part failed: {e:#}")),
            }
        }
        p
    }

    /// `cadfiles::link` against `delete_variant` (needs the ElagER extension
    /// with `elager_cad`, skipped without): afterwards either the variant is
    /// gone together with all its CAD links, or it exists with every link that
    /// succeeded. A link committed while the delete ran must not be left
    /// behind without its variant.
    async fn s_link_vs_delete_variant(dbs: Vec<Db>, tag: String, s: S) -> Vec<String> {
        let mut p = Vec::new();
        let db = &dbs[0];
        if !super::super::cadfiles::available(db).await {
            return p;
        }
        for round in 0..8 {
            let tag = format!("{tag}-r{round}");
            let (_, v) = part(db, &s, &tag).await;
            let guid = db
                .scalar("SELECT IDGUID FROM bauteilvariante WHERE ID = ?", &[Value::Int(v)])
                .await
                .unwrap()
                .to_text()
                .unwrap_or_default();
            let mut tasks = Vec::new();
            for i in 0..N / 4 {
                let db = dbs[i % dbs.len()].clone();
                let path = format!("/elager-mutex-test/{tag}-{i}.step");
                tasks.push(tokio::spawn(async move {
                    super::super::cadfiles::link(&db, &actor(), v, &path, None).await.map(|_| ())
                }));
            }
            let del_db = dbs[dbs.len() - 1].clone();
            let del = tokio::spawn(async move { super::super::parts::delete_variant(&del_db, &actor(), v).await });
            let r = results(tasks).await;
            let deleted = del.await.unwrap();
            let ok = r.iter().filter(|x| x.is_ok()).count() as i64;
            unexpected(&tag, &r, &["nicht gefunden"], &mut p);
            let links = db
                .scalar("SELECT COUNT(*) FROM elager_cad WHERE variante_guid = ?", &[Value::Text(guid.clone())])
                .await
                .unwrap()
                .as_i64()
                .unwrap_or(-1);
            match deleted {
                Ok(()) if links != 0 => p.push(format!("{tag}: variant deleted, but {links} CAD links left (orphans)")),
                Ok(()) => {}
                Err(e) => p.push(format!("{tag}: delete_variant failed ({links} links of {ok}): {e:#}")),
            }
            // links are keyed by IDGUID: remove what is left (orphans of a failed round too)
            let mut tx = db.begin(USER).await.unwrap();
            tx.execute("DELETE FROM elager_cad WHERE variante_guid = ?", &[Value::Text(guid)])
                .await
                .unwrap();
            tx.commit().await.unwrap();
        }
        p
    }

    /// Deleting a box (`misc::generic_delete`, exclusive lock before the
    /// reference check) against transfers and receipts by variant into that
    /// box (share lock via `crud::lock_box`): afterwards either the box is gone
    /// and no storage entry points to it, or it was refused because entries
    /// exist.
    async fn s_delete_box_vs_new_entry(dbs: Vec<Db>, tag: String, s: S) -> Vec<String> {
        let mut p = Vec::new();
        for round in 0..8 {
            let tag = format!("{tag}-r{round}");
            let db = &dbs[0];
            let pv = part(db, &s, &tag).await;
            let k0 = kiste(db, &s, &format!("{tag}-src")).await;
            let a = entry(db, pv, k0, START).await;
            let k = kiste(db, &s, &tag).await;
            let fresh = part(db, &s, &format!("{tag}-w")).await.1;
            let mut tasks = Vec::new();
            for i in 0..N / 4 {
                let db = dbs[i % dbs.len()].clone();
                tasks.push(tokio::spawn(async move {
                    if i.is_multiple_of(2) {
                        transfer(&db, &actor(), a, k, 1.0, None).await.map(|_| ())
                    } else {
                        let b = Booking { variante_id: Some(fresh), kiste_id: Some(k), delta: 1.0, anlegen: true, ..Default::default() };
                        book(&db, &actor(), &b).await.map(|_| ())
                    }
                }));
            }
            let del_db = dbs[dbs.len() - 1].clone();
            let del = tokio::spawn(async move { super::super::misc::generic_delete(&del_db, &actor(), "kiste", k).await });
            let r = results(tasks).await;
            let deleted = del.await.unwrap();
            unexpected(&tag, &r, &["nicht gefunden"], &mut p);
            let in_box = db
                .scalar("SELECT COUNT(*) FROM bauteilkiste WHERE Kiste_ID = ?", &[Value::Int(k)])
                .await
                .unwrap()
                .as_i64()
                .unwrap_or(-1);
            match deleted {
                Ok(()) if in_box != 0 => p.push(format!("{tag}: box deleted, but {in_box} storage entries point to it")),
                Ok(()) => {}
                Err(e) if e.to_string().contains("Wird noch verwendet") && in_box > 0 => {}
                Err(e) => p.push(format!("{tag}: delete of the box failed ({in_box} entries): {e:#}")),
            }
        }
        p
    }

    /// All scenarios with one and with two `Db`; problems of all are collected.
    async fn all_scenarios(dbs_for: impl Fn(usize) -> Vec<Db>, prefix: &str) -> Vec<String> {
        let mut p = Vec::new();
        for n in [1, 2] {
            let dbs = dbs_for(n);
            let db = dbs[0].clone();
            let t = |x: &str| format!("{prefix}-{n}db-{x}");
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_bookings(d, t("book"), 1, s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_bookings(d, t("book2"), 2, s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_receive(d, t("receive"), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_new_entry(d, t("new-entry"), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_transfer_cross(d, t("transfer-cross"), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_produce_transfer(d, t("produce-transfer"), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_delete_vs_book(d, t("delete-vs-book"), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_id_locks(d, t("id-locks"), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_delete_part_vs_variant(d, t("delete-part-vs-variant"), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_link_vs_delete_variant(d, t("link-vs-delete-variant"), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_delete_box_vs_new_entry(d, t("delete-box-vs-new-entry"), s)).await);
        }
        p
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn parallel_bookings_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let url = scratch_sqlite(dir.path()).await;
        let mut pool = Vec::new();
        for _ in 0..2 {
            pool.push(connect(&url).await);
        }
        let p = all_scenarios(|n| pool[..n].to_vec(), "sqlite").await;
        assert!(p.is_empty(), "{}", p.join("\n"));
    }

    /// A booking transaction opened without the stock lock is refused.
    #[tokio::test]
    async fn book_in_tx_needs_stock_lock() {
        let dir = tempfile::tempdir().unwrap();
        let db = &sqlite_dbs(dir.path(), 1).await[0];
        let s: S = Arc::default();
        let pv = part(db, &s, "no-lock").await;
        let k = kiste(db, &s, "no-lock").await;
        let e = entry(db, pv, k, START).await;
        let mut tx = db.begin(USER).await.unwrap();
        let b = Booking { bauteilkiste_id: Some(e), delta: 1.0, ..Default::default() };
        let err = book_in_tx(&mut tx, &actor(), &b).await.unwrap_err();
        assert!(err.to_string().contains("ohne Buchungssperre"), "{err:#}");
        drop(tx);
        assert_eq!(stock_of(db, e).await, START);
    }

    /// Clear refusals: moving an entry to another variant, a target box that
    /// does not exist.
    #[tokio::test]
    async fn entry_refusals() {
        let dir = tempfile::tempdir().unwrap();
        let db = &sqlite_dbs(dir.path(), 1).await[0];
        let s: S = Arc::default();
        let pv = part(db, &s, "refuse").await;
        let other = part(db, &s, "refuse-other").await;
        let k = kiste(db, &s, "refuse").await;
        let e = entry(db, pv, k, START).await;
        for key in ["bauteilvariante_id", "bauteil_id"] {
            let mut d = Data::new();
            d.insert(key.into(), Value::Int(other.1));
            let err = update_entry(db, &actor(), e, d).await.unwrap_err();
            assert!(err.to_string().contains("lassen sich nicht ändern"), "{err:#}");
        }
        let err = update_entry(db, &actor(), e, crate::data! {"kiste_id" => 999_999}).await.unwrap_err();
        assert_eq!(err.to_string(), "Kiste #999999 nicht gefunden");
        update_entry(db, &actor(), e, crate::data! {"lagernr" => "A1"}).await.unwrap();

        let err = transfer(db, &actor(), e, 999_999, 1.0, None).await.unwrap_err();
        assert_eq!(err.to_string(), "Kiste #999999 nicht gefunden");
        assert_eq!(stock_of(db, e).await, START);
        let b = Booking { variante_id: Some(other.1), kiste_id: Some(999_999), delta: 1.0, ..Default::default() };
        let err = book(db, &actor(), &b).await.unwrap_err();
        assert_eq!(err.to_string(), "Kiste #999999 nicht gefunden");
        // (An entry without variant – old data – cannot be built here: the v4
        // schema has BauteilVariante_ID NOT NULL.)
    }

    /// Lock failures outside a booking reach the user as German 409.
    #[test]
    fn user_error_maps_lock_failures() {
        use crate::domain::DomainError;
        let e = crate::db::user_error(conflict("x"));
        assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Conflict(m)) if m == "x"));
        let e = crate::db::user_error(anyhow::anyhow!("anything else"));
        assert_eq!(e.to_string(), "anything else");
    }

    /// While a booking transaction is open, a second one of the same process
    /// waits for the mutex and gives up after `stock_wait` with a clear message
    /// (without the mutex it would hang in the SQLite busy loop for 15 s).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stock_mutex_serialises() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = sqlite_dbs(dir.path(), 1).await.remove(0);
        db.stock_wait = Duration::from_millis(200);
        let first = db.begin_stock(USER).await.unwrap();
        let t = std::time::Instant::now();
        let err = db.begin_stock(USER).await.err().expect("second booking must wait");
        assert!(t.elapsed() < Duration::from_secs(5), "waited {:?}", t.elapsed());
        assert_eq!(err.to_string(), BUSY_MSG);
        drop(first);
        db.begin_stock(USER).await.expect("free again after the first booking");
    }

    fn pg_url() -> Option<String> {
        std::env::var("ELAGER_TEST_PG_URL").ok().filter(|u| !u.is_empty())
    }

    /// PostgreSQL lock timeout and deadlock are recognised (and mapped to the
    /// busy message / retried by `retrying`).
    async fn pg_lock_errors(url: &str) -> Vec<String> {
        let (db1, db2) = (connect(url).await, connect(url).await);
        let s: S = Arc::default();
        let mut p = Vec::new();
        let x = part(&db1, &s, "lockerr-x").await.1;
        let y = part(&db1, &s, "lockerr-y").await.1;
        // lock timeout
        let mut t1 = db1.begin(USER).await.unwrap();
        crud::lock_row(&mut t1, "bauteilvariante", x).await.unwrap();
        let mut t2 = db2.begin(USER).await.unwrap();
        t2.execute("SET LOCAL lock_timeout = '100ms'", &[]).await.unwrap();
        let e = crud::lock_row(&mut t2, "bauteilvariante", x).await.unwrap_err();
        if lock_failure(&e) != Some(LockFailure::Busy) {
            p.push(format!("lock timeout not recognised: {e:#}"));
        }
        let shown = crate::db::user_error(e);
        if shown.to_string() != crate::db::LOCKED_MSG {
            p.push(format!("lock timeout shown to the user as: {shown:#}"));
        }
        drop((t1, t2));
        // deadlock: x then y against y then x
        let mut t1 = db1.begin(USER).await.unwrap();
        let mut t2 = db2.begin(USER).await.unwrap();
        crud::lock_row(&mut t1, "bauteilvariante", x).await.unwrap();
        crud::lock_row(&mut t2, "bauteilvariante", y).await.unwrap();
        let a = tokio::spawn(async move { crud::lock_row(&mut t1, "bauteilvariante", y).await.map(|_| t1) });
        let b = tokio::spawn(async move { crud::lock_row(&mut t2, "bauteilvariante", x).await.map(|_| t2) });
        let (a, b) = (a.await.unwrap(), b.await.unwrap());
        match (&a, &b) {
            (Err(e), Ok(_)) | (Ok(_), Err(e)) => {
                if lock_failure(e) != Some(LockFailure::Deadlock) {
                    p.push(format!("deadlock not recognised: {e:#}"));
                }
            }
            _ => p.push("expected exactly one deadlock victim".into()),
        }
        drop((a, b));
        let scratch = std::mem::take(&mut *s.lock().unwrap());
        cleanup(&db1, &scratch).await;
        p
    }

    /// Temporary foreign keys like EleLa's "Erzeuge Foreign Keys" option.
    const TEST_FKS: &[(&str, &str)] = &[
        ("elager_test_fk_bew_var", "bauteilbewegung (BauteilVariante_ID) REFERENCES bauteilvariante (ID)"),
        ("elager_test_fk_bew_kiste", "bauteilbewegung (BauteilKiste_ID) REFERENCES bauteilkiste (ID)"),
        ("elager_test_fk_kiste_var", "bauteilkiste (BauteilVariante_ID) REFERENCES bauteilvariante (ID)"),
    ];

    async fn drop_test_fks(db: &Db) {
        for (name, def) in TEST_FKS {
            let table = def.split_whitespace().next().unwrap();
            db.execute_raw(&format!("ALTER TABLE {table} DROP CONSTRAINT IF EXISTS {name}"))
                .await
                .unwrap();
        }
    }

    /// Optional: `ELAGER_TEST_PG_URL` names a disposable PostgreSQL with the
    /// EleLa schema. It has no ID sequences (EleLa itself creates SERIAL
    /// columns), so it also exercises the `MAX(ID)+1` path. Afterwards the
    /// database holds exactly what it held before (except sequence counters).
    #[tokio::test(flavor = "multi_thread", worker_threads = 8)]
    async fn parallel_bookings_pg() {
        let Some(url) = pg_url() else { return };
        let retries = DEADLOCK_RETRIES.load(Ordering::Relaxed);
        let mut pool = Vec::new();
        for _ in 0..2 {
            pool.push(connect(&url).await);
        }
        let mut p = all_scenarios(|n| pool[..n].to_vec(), "pg").await;
        p.extend(pg_lock_errors(&url).await);

        // Once more with foreign keys; they are removed even after a panic.
        let admin = pool[0].clone();
        for (name, def) in TEST_FKS {
            let table = def.split_whitespace().next().unwrap();
            admin
                .execute_raw(&format!("ALTER TABLE {table} ADD CONSTRAINT {name} FOREIGN KEY {}", &def[table.len()..]))
                .await
                .unwrap();
        }
        let dbs = pool.clone();
        let fk = tokio::spawn(async move {
            let db = dbs[0].clone();
            let mut p = Vec::new();
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_bookings(d, "pg-fk-book2".into(), 2, s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_receive(d, "pg-fk-receive".into(), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_new_entry(d, "pg-fk-new-entry".into(), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_transfer_cross(d, "pg-fk-transfer-cross".into(), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_produce_transfer(d, "pg-fk-produce-transfer".into(), s)).await);
            let d = dbs.clone();
            p.extend(guarded(&db, |s| s_delete_vs_book(d, "pg-fk-delete-vs-book".into(), s)).await);
            p
        })
        .await;
        drop_test_fks(&admin).await;
        match fk {
            Ok(x) => p.extend(x),
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }

        let retried = DEADLOCK_RETRIES.load(Ordering::Relaxed) - retries;
        if retried > 0 {
            p.push(format!("{retried} deadlock(s) occurred (retried) – lock order violated"));
        }
        assert!(p.is_empty(), "{}", p.join("\n"));
    }
}

#[cfg(test)]
mod entry_tests {
    use super::*;
    use crate::data;

    /// A count made against a shown stock books only while the place still holds
    /// that stock: a stale screen (the scan result, a list not reloaded) never
    /// writes an old number back over a newer one (journal 30 → 0 on a PDC).
    #[tokio::test]
    async fn count_against_a_stale_stock_books_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let mut tx = db.begin("t").await.unwrap();
        let part = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "USB-C Buchse"}).await.unwrap();
        let var = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => part}).await.unwrap();
        let kiste = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "USB Stecker/Buchse"}).await.unwrap();
        tx.commit().await.unwrap();
        let place = create_entry(&db, &a, var, kiste, Some("01".into()), None, None).await.unwrap();
        // the screen showed 0, then 30 were put away elsewhere
        book(&db, &a, &Booking { bauteilkiste_id: Some(place), delta: 30.0, ..Default::default() }).await.unwrap();
        let journal = || async {
            db.query("SELECT PMMenge, Menge FROM bauteilbewegung WHERE BauteilKiste_ID = ? ORDER BY ID", &[Value::Int(place)]).await.unwrap().len()
        };
        let before = journal().await;
        let err = set_count_seen(&db, &a, place, 0.0, None, Some(0.0)).await.unwrap_err();
        // told apart from a busy lock (also 409): the client gets the stock to show
        assert_eq!(err.downcast_ref::<StockChanged>().map(|c| c.menge), Some(30.0));
        let e = err.to_string();
        assert!(e.contains("jetzt 30") && e.contains("nichts gebucht"), "{e}");
        assert_eq!(crud::get(&db, "bauteilkiste", place).await.unwrap().unwrap().float("menge"), Some(30.0));
        assert_eq!(journal().await, before, "no journal row for a refused count");
        // against the current stock it books
        let r = set_count_seen(&db, &a, place, 28.0, None, Some(30.0)).await.unwrap().unwrap();
        assert_eq!((r.menge_vorher, r.menge_nachher), (30.0, 28.0));
        // without a shown stock (MCP, old clients) as before
        let r = set_count(&db, &a, place, 28.0, None).await.unwrap().unwrap();
        assert_eq!((r.menge_vorher, r.menge_nachher), (28.0, 28.0));
        assert!(set_count_seen(&db, &a, place, f64::NAN, None, None).await.is_err());
        assert!(set_count_seen(&db, &a, place, 1.0, None, Some(f64::INFINITY)).await.is_err());
    }

    #[tokio::test]
    async fn booking_without_box_only_takes_the_place_without_box() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let mut tx = db.begin("t").await.unwrap();
        let part = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "R"}).await.unwrap();
        let var = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => part}).await.unwrap();
        let kiste = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Sorter"}).await.unwrap();
        tx.commit().await.unwrap();
        let boxed = create_entry(&db, &a, var, kiste, Some("3".into()), None, None).await.unwrap();

        // without the flag a booking naming no box goes to the only place (in the box)
        let r = book(&db, &a, &Booking { variante_id: Some(var), delta: 1.0, anlegen: true, ..Default::default() }).await.unwrap();
        assert_eq!(r.bauteilkiste_id, boxed);
        // with it a place without box is created instead of booking into the box
        let r = book(&db, &a, &Booking { variante_id: Some(var), delta: 2.0, anlegen: true, ohne_kiste: true, ..Default::default() }).await.unwrap();
        assert_ne!(r.bauteilkiste_id, boxed);
        let loose = r.bauteilkiste_id;
        let e = crud::get(&db, "bauteilkiste", loose).await.unwrap().unwrap();
        assert_eq!(e.int("kiste_id"), None);
        assert_eq!(e.float("menge"), Some(2.0));
        // and the next one finds that place (two places in all: no "several places" error)
        let r = book(&db, &a, &Booking { variante_id: Some(var), delta: 3.0, anlegen: true, ohne_kiste: true, ..Default::default() }).await.unwrap();
        assert_eq!(r.bauteilkiste_id, loose);
        assert_eq!(r.menge_nachher, 5.0);
        // the place in the box is untouched
        assert_eq!(crud::get(&db, "bauteilkiste", boxed).await.unwrap().unwrap().float("menge"), Some(1.0));
        // a withdrawal without box place is refused, not taken from the box
        let mut tx = db.begin("t").await.unwrap();
        let var2 = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => part}).await.unwrap();
        tx.commit().await.unwrap();
        let only = create_entry(&db, &a, var2, kiste, None, None, None).await.unwrap();
        book(&db, &a, &Booking { bauteilkiste_id: Some(only), delta: 4.0, ..Default::default() }).await.unwrap();
        assert!(book(&db, &a, &Booking { variante_id: Some(var2), delta: -1.0, ohne_kiste: true, ..Default::default() }).await.is_err());
    }

    #[tokio::test]
    async fn create_entry_without_booking() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let mut tx = db.begin("t").await.unwrap();
        let part = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "10µF"}).await.unwrap();
        let var = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => part}).await.unwrap();
        let kiste = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Sorter 3"}).await.unwrap();
        tx.commit().await.unwrap();

        let id = create_entry(&db, &a, var, kiste, Some(" 16 ".into()), Some(5.0), Some(" 10 µF ".into())).await.unwrap();
        let e = crud::get(&db, "bauteilkiste", id).await.unwrap().unwrap();
        assert_eq!(e.int("bauteil_id"), Some(part));
        assert_eq!(e.int("kiste_id"), Some(kiste));
        assert_eq!(e.text("lagernr").as_deref(), Some("16"));
        assert_eq!(e.float("menge"), Some(0.0));
        assert_eq!(e.float("mengemin"), Some(5.0));
        assert_eq!(e.text("bezeichnung").as_deref(), Some("10 µF"));
        // no journal row
        let n = db.query("SELECT COUNT(*) AS n FROM bauteilbewegung", &[]).await.unwrap();
        assert_eq!(n[0].int("n"), Some(0));

        // same variant, box and compartment: refused; other compartment: fine
        assert!(create_entry(&db, &a, var, kiste, Some("16".into()), None, None).await.is_err());
        assert!(create_entry(&db, &a, var, kiste, Some("17".into()), None, None).await.is_ok());
        // unknown variant / box, negative minimum
        assert!(create_entry(&db, &a, 999_999, kiste, None, None, None).await.is_err());
        assert!(create_entry(&db, &a, var, 999_999, None, None, None).await.is_err());
        assert!(create_entry(&db, &a, var, kiste, Some("18".into()), Some(-1.0), None).await.is_err());
        // booking into the box picks the one place without compartment
        let plain = create_entry(&db, &a, var, kiste, None, None, None).await.unwrap();
        let r = book(&db, &a, &Booking { variante_id: Some(var), kiste_id: Some(kiste), delta: 2.0, ..Default::default() }).await.unwrap();
        assert_eq!(r.bauteilkiste_id, plain);
        // the new entry takes bookings
        let r = book(&db, &a, &Booking { bauteilkiste_id: Some(id), delta: 3.0, ..Default::default() }).await.unwrap();
        assert_eq!(r.menge_nachher, 3.0);
    }

    #[tokio::test]
    async fn transfer_of_whole_place_moves_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let mut tx = db.begin("t").await.unwrap();
        let part = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "MAR 1050"}).await.unwrap();
        let var = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => part}).await.unwrap();
        let k1 = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Rot 3"}).await.unwrap();
        let k2 = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Sorter 9"}).await.unwrap();
        tx.commit().await.unwrap();
        let place = |id: i64| {
            let db = db.clone();
            async move {
                let e = crud::get(&db, "bauteilkiste", id).await.unwrap().unwrap();
                (e.int("kiste_id"), e.text("lagernr"), e.float("menge").unwrap_or(0.0), e.int("lagerposx"))
            }
        };
        let count = || {
            let db = db.clone();
            async move { db.query("SELECT ID FROM bauteilkiste", &[]).await.unwrap().len() }
        };
        // an empty place without compartment, with a grid position of its old box
        let empty = create_entry(&db, &a, var, k1, None, None, None).await.unwrap();
        update_entry(&db, &a, empty, data! {"lagerposx" => 3}).await.unwrap();
        // 0 pieces of an empty place: the entry moves into compartment 7
        let (from, to) = transfer_place(&db, &a, empty, k1, 0.0, Some("7".into()), true).await.unwrap();
        assert_eq!((from.bauteilkiste_id, to.bauteilkiste_id), (empty, empty));
        assert_eq!(place(empty).await, (Some(k1), Some("7".into()), 0.0, None));
        // 0 pieces of a place with stock is refused
        let full = create_entry(&db, &a, var, k2, Some("1".into()), None, None).await.unwrap();
        book(&db, &a, &Booking { bauteilkiste_id: Some(full), delta: 5.0, ..Default::default() }).await.unwrap();
        assert!(transfer_place(&db, &a, full, k1, 0.0, Some("8".into()), true).await.is_err());
        // the whole stock into a free compartment: the entry moves, no new place
        let n = count().await;
        transfer_place(&db, &a, full, k1, 5.0, Some("8".into()), true).await.unwrap();
        assert_eq!(place(full).await, (Some(k1), Some("8".into()), 5.0, None));
        assert_eq!(count().await, n);
        // onto an existing place the stock is booked over as before
        transfer_place(&db, &a, full, k1, 5.0, Some("7".into()), true).await.unwrap();
        assert_eq!(place(empty).await.2, 5.0);
        assert_eq!(place(full).await.2, 0.0);
        // an empty place onto an existing one is refused (delete it instead)
        let err = transfer_place(&db, &a, full, k1, 0.0, Some("7".into()), true).await.unwrap_err().to_string();
        assert!(err.contains("schon einen Lagerplatz"), "{err}");
        // without the switch the whole stock is booked over into a new place
        let n = count().await;
        transfer(&db, &a, empty, k2, 5.0, Some("9".into())).await.unwrap();
        assert_eq!(count().await, n + 1);
        assert_eq!(place(empty).await.2, 0.0);
        // no compartment given and two places in the box: asks for one, no duplicate
        let other = create_entry(&db, &a, var, k2, Some("2".into()), None, None).await.unwrap();
        assert!(transfer_place(&db, &a, other, k1, 0.0, None, true).await.is_err());
    }

    #[tokio::test]
    async fn compartment_check_on_update_and_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let mut tx = db.begin("t").await.unwrap();
        let part = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "47µF"}).await.unwrap();
        let var = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => part}).await.unwrap();
        let k1 = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Sorter 3"}).await.unwrap();
        let k2 = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Sorter 4"}).await.unwrap();
        tx.commit().await.unwrap();
        let fach = |id: i64| {
            let db = db.clone();
            async move {
                let e = crud::get(&db, "bauteilkiste", id).await.unwrap().unwrap();
                (e.int("kiste_id"), e.text("lagernr"))
            }
        };
        let e16 = create_entry(&db, &a, var, k1, Some("16".into()), None, None).await.unwrap();
        let e17 = create_entry(&db, &a, var, k1, Some("17".into()), None, None).await.unwrap();
        book(&db, &a, &Booking { bauteilkiste_id: Some(e16), delta: 10.0, ..Default::default() }).await.unwrap();

        // update: onto an occupied compartment (also untrimmed) is refused,
        // the message names box, compartment and its content label
        update_entry(&db, &a, e16, data! {"bezeichnung" => "Elkos 47 µF"}).await.unwrap();
        let err = update_entry(&db, &a, e17, data! {"lagernr" => " 16"}).await.unwrap_err().to_string();
        assert_eq!(err, format!("„47µF“ hat in Kiste „Sorter 3“, Fach 16 (Elkos 47 µF) schon einen Lagerplatz (#{e16})"));
        // unchanged place and other fields pass; the compartment is stored trimmed
        update_entry(&db, &a, e17, data! {"lagernr" => "17", "mengemin" => 2.0}).await.unwrap();
        assert!(update_entry(&db, &a, e17, data! {"mengemin" => -1.0}).await.is_err());
        assert!(update_entry(&db, &a, e17, data! {"mengemin" => "zehn"}).await.is_err());
        assert!(update_entry(&db, &a, e17, data! {"bezeichnung" => "x".repeat(101)}).await.is_err());
        update_entry(&db, &a, e17, data! {"lagernr" => " 18 "}).await.unwrap();
        assert_eq!(fach(e17).await, (Some(k1), Some("18".into())));
        // into another box with the same compartment is fine
        update_entry(&db, &a, e17, data! {"kiste_id" => k2, "lagernr" => "16"}).await.unwrap();
        assert_eq!(fach(e17).await, (Some(k2), Some("16".into())));
        // and back onto the occupied place is not
        assert!(update_entry(&db, &a, e17, data! {"kiste_id" => k1}).await.is_err());

        // transfer onto itself is refused
        assert!(transfer(&db, &a, e16, k1, 1.0, Some(" 16".into())).await.is_err());
        // into the box with an untrimmed compartment finds the existing place
        let (_, to) = transfer(&db, &a, e16, k2, 3.0, Some(" 16 ".into())).await.unwrap();
        assert_eq!(to.bauteilkiste_id, e17);
        // a new compartment creates a trimmed place
        let (_, to) = transfer(&db, &a, e16, k2, 1.0, Some(" 20 ".into())).await.unwrap();
        assert_eq!(fach(to.bauteilkiste_id).await, (Some(k2), Some("20".into())));
        // no compartment, two places with compartments in the target box: ask
        assert!(transfer(&db, &a, e16, k2, 1.0, None).await.is_err());
        // also when the source is one of them (dialog default: own box, empty compartment)
        let _e19 = create_entry(&db, &a, var, k1, Some("19".into()), None, None).await.unwrap();
        assert!(transfer(&db, &a, e16, k1, 1.0, None).await.is_err());
        // the source as only place of the box, no compartment: same place
        let k3 = {
            let mut tx = db.begin("t").await.unwrap();
            let k = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Sorter 5"}).await.unwrap();
            tx.commit().await.unwrap();
            k
        };
        let solo = create_entry(&db, &a, var, k3, Some("5".into()), None, None).await.unwrap();
        book(&db, &a, &Booking { bauteilkiste_id: Some(solo), delta: 2.0, ..Default::default() }).await.unwrap();
        assert!(transfer(&db, &a, solo, k3, 1.0, None).await.is_err());
        // EleLa duplicates "9" / "9 " are merged by transferring onto the other one
        let (d1, d2) = {
            let mut tx = db.begin("t").await.unwrap();
            let mk = |f: &'static str| data! {"bauteil_id" => part, "bauteilvariante_id" => var, "kiste_id" => k3, "lagernr" => f, "menge" => 0.0, "status" => 0};
            let d1 = crud::insert(&mut tx, "bauteilkiste", &mk("9")).await.unwrap();
            let d2 = crud::insert(&mut tx, "bauteilkiste", &mk("9 ")).await.unwrap();
            tx.commit().await.unwrap();
            (d1, d2)
        };
        book(&db, &a, &Booking { bauteilkiste_id: Some(d1), delta: 4.0, ..Default::default() }).await.unwrap();
        let (_, to) = transfer(&db, &a, d1, k3, 4.0, Some("9".into())).await.unwrap();
        assert_eq!(to.bauteilkiste_id, d2);
        // update: empty box id string clears the box like null
        update_entry(&db, &a, solo, data! {"kiste_id" => ""}).await.unwrap();
        assert_eq!(fach(solo).await.0, None);
    }

    #[tokio::test]
    async fn delete_empty_place_and_move_variant() {
        use super::super::parts;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let mut tx = db.begin("t").await.unwrap();
        let p1 = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "SMA420561KX2"}).await.unwrap();
        let p2 = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "SMA420561KX-2 doppelt"}).await.unwrap();
        let v = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => p2, "bezeichnung" => "KX-2"}).await.unwrap();
        let v2 = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => p2, "bezeichnung" => "KX-4"}).await.unwrap();
        let k = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Koffer"}).await.unwrap();
        tx.commit().await.unwrap();

        // --- delete a storage place
        let full = create_entry(&db, &a, v, k, Some("23".into()), None, None).await.unwrap();
        book(&db, &a, &Booking { bauteilkiste_id: Some(full), delta: 24.0, ..Default::default() }).await.unwrap();
        let e = delete_entry(&db, &a, full).await.unwrap_err().to_string();
        assert!(e.contains("noch 24 Stück"), "{e}");
        let empty = create_entry(&db, &a, v, k, Some("11".into()), None, None).await.unwrap();
        book(&db, &a, &Booking { bauteilkiste_id: Some(empty), delta: 2.0, ..Default::default() }).await.unwrap();
        transfer(&db, &a, empty, k, 2.0, Some("13".into())).await.unwrap();
        // reserved stock refuses
        crud_update(&db, empty, data! {"mengeres" => 1.0}).await;
        assert!(delete_entry(&db, &a, empty).await.unwrap_err().to_string().contains("reserviert"));
        crud_update(&db, empty, data! {"mengeres" => 0.0}).await;
        // an open order line that will be stored there refuses, a finished one not
        let mut tx = db.begin("t").await.unwrap();
        let o = crud::insert(&mut tx, "bestellen", &data! {"bauteil_id" => p2, "bauteilvariante_id" => v, "bauteilkiste_id" => empty, "status" => 1}).await.unwrap();
        tx.commit().await.unwrap();
        assert!(delete_entry(&db, &a, empty).await.unwrap_err().to_string().contains("offenen Bestellposition"));
        let mut tx = db.begin("t").await.unwrap();
        crud::update(&mut tx, "bestellen", o, &data! {"status" => 3}).await.unwrap();
        tx.commit().await.unwrap();
        let (text, _) = delete_entry(&db, &a, empty).await.unwrap();
        assert!(text.contains("Fach 11"), "{text}");
        assert!(crud::get(&db, "bauteilkiste", empty).await.unwrap().is_none());
        // history stays, without the link to the place
        // its receipt (+2) and the transfer out (−2) lost the link; the transfer in kept its own
        let j = db.query("SELECT PMMenge AS d FROM bauteilbewegung WHERE BauteilKiste_ID IS NULL ORDER BY ID", &[]).await.unwrap();
        assert_eq!(j.iter().map(|r| r.float("d").unwrap()).collect::<Vec<_>>(), vec![2.0, -2.0]);
        let n = db.query("SELECT COUNT(*) AS n FROM bauteilbewegung", &[]).await.unwrap();
        assert_eq!(n[0].int("n"), Some(4));
        assert_eq!(crud::get(&db, "bestellen", o).await.unwrap().unwrap().int("bauteilkiste_id"), None);
        assert!(delete_entry(&db, &a, empty).await.is_err());

        // --- move a variant: everything naming it follows
        let e = parts::update_variant(&db, &a, v, data! {"bauteil_id" => p1}).await.unwrap_err().to_string();
        assert!(e.contains("Variante verschieben"), "{e}");
        let m = parts::move_variant(&db, &a, v, p1).await.unwrap();
        assert_eq!((m.from_bauteil_id, m.to_bauteil_id), (p2, p1));
        assert_eq!(m.rows.get("bauteilkiste"), Some(&2));
        assert!(m.rows.get("bauteilbewegung").is_some_and(|n| *n >= 3));
        assert_eq!(m.rows.get("bestellen"), Some(&1));
        for t in ["bauteilkiste", "bauteilbewegung", "bestellen"] {
            let n = db.query(&format!("SELECT COUNT(*) AS n FROM {t} WHERE BauteilVariante_ID = ? AND Bauteil_ID <> ?"), &[Value::Int(v), Value::Int(p1)]).await.unwrap();
            assert_eq!(n[0].int("n"), Some(0), "{t}");
        }
        assert_eq!(crud::get(&db, "bauteilvariante", v).await.unwrap().unwrap().int("bauteil_id"), Some(p1));
        // bookings keep working on the moved place
        let r = book(&db, &a, &Booking { variante_id: Some(v), kiste_id: Some(k), delta: -1.0, bauteilkiste_id: Some(full), ..Default::default() }).await.unwrap();
        assert_eq!(r.menge_nachher, 23.0);
        assert!(parts::move_variant(&db, &a, v, p1).await.is_err());
        assert!(parts::move_variant(&db, &a, v, 999_999).await.is_err());

        // --- merge: the rest of p2 moves, p2 stays empty and can be deleted
        let mut tx = db.begin("t").await.unwrap();
        let loose = crud::insert(&mut tx, "bestellen", &data! {"bauteil_id" => p2, "status" => 0, "bezeichnung" => "ohne Variante"}).await.unwrap();
        // a journal row of a variant that is gone (old EleLa data) goes with the part
        let orphan = crud::insert(&mut tx, "bauteilbewegung", &data! {"bauteil_id" => p2, "bauteilvariante_id" => 999_999, "pmmenge" => 0.0, "menge" => 0.0}).await.unwrap();
        // "later" (4) counts as still to be stored
        let open_v2 = crud::insert(&mut tx, "bestellen", &data! {"bauteil_id" => p2, "bauteilvariante_id" => v2, "status" => 4}).await.unwrap();
        // EleLa's pictures: main picture = bauteil.Foto_ID (ID_ID NULL), further
        // ones point to the main picture's ID. Pictures of other rows first, so
        // picture and part numbers differ.
        for _ in 0..3 {
            crud::insert(&mut tx, "foto", &data! {"tabelle" => "kiste", "bildtyp" => "PNG"}).await.unwrap();
        }
        let f1 = crud::insert(&mut tx, "foto", &data! {"tabelle" => "bauteil", "bildtyp" => "PNG"}).await.unwrap();
        crud::update(&mut tx, "bauteil", p1, &data! {"foto_id" => f1}).await.unwrap();
        let f2 = crud::insert(&mut tx, "foto", &data! {"tabelle" => "bauteil", "bildtyp" => "PNG"}).await.unwrap();
        let e2 = crud::insert(&mut tx, "foto", &data! {"tabelle" => "bauteil", "id_id" => f2, "bildtyp" => "PNG"}).await.unwrap();
        crud::update(&mut tx, "bauteil", p2, &data! {"foto_id" => f2}).await.unwrap();
        // a picture of another group whose head has the part's number
        assert!(![f1, f2, e2].contains(&p2));
        let other = crud::insert(&mut tx, "foto", &data! {"tabelle" => "bauteil", "id_id" => p2, "bildtyp" => "PNG"}).await.unwrap();
        tx.commit().await.unwrap();
        // a variant with an open order line is not deleted
        assert!(parts::delete_variant(&db, &a, v2).await.unwrap_err().to_string().contains("offene Bestellposition"));
        let moved = parts::merge_part(&db, &a, p2, p1).await.unwrap();
        assert_eq!(crud::get(&db, "bestellen", loose).await.unwrap().unwrap().int("bauteil_id"), Some(p1));
        assert_eq!(crud::get(&db, "bauteilbewegung", orphan).await.unwrap().unwrap().int("bauteil_id"), Some(p1));
        assert_eq!(crud::get(&db, "bestellen", open_v2).await.unwrap().unwrap().int("bauteil_id"), Some(p1));
        // the target keeps its main picture and takes the source's group under it
        assert_eq!(crud::get(&db, "bauteil", p1).await.unwrap().unwrap().int("foto_id"), Some(f1));
        assert_eq!(crud::get(&db, "bauteil", p2).await.unwrap().unwrap().int("foto_id").filter(|f| *f > 0), None);
        for f in [f2, e2] {
            assert_eq!(crud::get(&db, "foto", f).await.unwrap().unwrap().int("id_id"), Some(f1));
        }
        assert_eq!(crud::get(&db, "foto", f1).await.unwrap().unwrap().int("id_id"), None);
        assert_eq!(crud::get(&db, "foto", other).await.unwrap().unwrap().int("id_id"), Some(p2));
        assert_eq!(moved.iter().map(|m| m.variante_id).collect::<Vec<_>>(), vec![v2]);
        // the part with the open ("later") line is not deleted
        assert!(parts::delete_part(&db, &a, p1).await.unwrap_err().to_string().contains("offene Bestellposition"));
        assert!(parts::merge_part(&db, &a, p1, p1).await.is_err());
        // a stale row (moved variant, old part id) is not deleted with the old part
        let mut tx = db.begin("t").await.unwrap();
        let stale = crud::insert(&mut tx, "bauteilbewegung", &data! {"bauteil_id" => p2, "bauteilvariante_id" => v, "pmmenge" => 0.0, "menge" => 23.0}).await.unwrap();
        tx.commit().await.unwrap();
        parts::delete_part(&db, &a, p2).await.unwrap();
        assert!(crud::get(&db, "bauteilbewegung", stale).await.unwrap().is_some());
        let n = db.query("SELECT COUNT(*) AS n FROM bauteilvariante WHERE Bauteil_ID = ?", &[Value::Int(p1)]).await.unwrap();
        assert_eq!(n[0].int("n"), Some(2));
    }

    async fn crud_update(db: &Db, id: i64, d: Data) {
        let mut tx = db.begin("t").await.unwrap();
        crud::update(&mut tx, "bauteilkiste", id, &d).await.unwrap();
        tx.commit().await.unwrap();
    }
}
