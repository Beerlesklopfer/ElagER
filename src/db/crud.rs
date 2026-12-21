// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Generische, EleLa-konforme Schreiboperationen.
//!
//! Jeder Datensatz, den EleLa schreibt, trägt `IDGUID` (Delphi-GUID),
//! `IDGUIDT` (Änderungszeit als Delphi-`TDateTime`) und `AendDatum`. Diese
//! Felder pflegt ElagER hier genauso, damit EleLa die Datensätze nicht von
//! eigenen unterscheiden kann.
//!
//! The change time (`IDGUIDT`, `AendDatum`) always comes from ElagER's clock, the
//! same one that writes `Datum` of a booking: a database server with a wrong clock
//! (seen: AendDatum in 2020 next to Datum of today) must not stamp ElagER's rows.
//! The stamp triggers of the extension fill these fields only when a writer
//! leaves them empty (other programs). `IDGUID` of a table with the trigger
//! (see `TableInfo::stamped`) still comes from the trigger; tables without one
//! (added later, extension removed) get it from the application.

use super::value::{delphi_datetime, new_guid, now};
use super::{Backend, Db, Row, RowExt, Tx, Value};
use anyhow::{anyhow, bail, Result};
use indexmap::IndexMap;

pub type Data = IndexMap<String, Value>;

/// Wandelt ein JSON-Objekt aus API/MCP in [`Data`] (Schlüssel klein geschrieben).
pub fn data_from_json(v: &serde_json::Value) -> Result<Data> {
    let obj = v.as_object().ok_or_else(|| anyhow!("JSON-Objekt erwartet"))?;
    Ok(obj
        .iter()
        .map(|(k, v)| (k.to_lowercase(), Value::from_json(v)))
        .collect())
}

/// Felder, die nie direkt vom Client gesetzt werden.
const MANAGED: &[&str] = &["id", "idguid", "idguidt", "aenddatum"];

fn check_ident(s: &str) -> Result<()> {
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("Ungültiger Bezeichner: {s}");
    }
    Ok(())
}

/// Legt einen Datensatz an und liefert die neue ID.
pub async fn insert(tx: &mut Tx, table: &str, data: &Data) -> Result<i64> {
    insert_owned(tx, table, data.clone()).await
}

/// [`insert`] taking the data: large values (BLOBs) are moved into the
/// statement instead of being copied.
pub async fn insert_owned(tx: &mut Tx, table: &str, data: Data) -> Result<i64> {
    let id = insert_row(tx, table, data).await?;
    tx.note_change(table, Some(id));
    Ok(id)
}

async fn insert_row(tx: &mut Tx, table: &str, data: Data) -> Result<i64> {
    check_ident(table)?;
    let ti = tx
        .schema
        .table(table)
        .ok_or_else(|| anyhow!("Tabelle {table} existiert nicht"))?
        .clone();
    let ts = now();
    // the stamp trigger of this table fills IDGUID, else we do (the time: always we)
    let by_app = !ti.stamped;
    let mut cols: Vec<String> = Vec::new();
    let mut vals: Vec<Value> = Vec::new();

    for (k, v) in data {
        if MANAGED.contains(&k.as_str()) {
            continue;
        }
        if let Some(c) = ti.col(&k) {
            cols.push(c.name.clone());
            vals.push(super::schema::coerce(c.kind, v));
        }
    }
    if let Some(c) = ti.col("idguid").filter(|_| by_app) {
        cols.push(c.name.clone());
        vals.push(Value::Text(new_guid()));
    }
    if let Some(c) = ti.col("idguidt") {
        cols.push(c.name.clone());
        vals.push(Value::Float(delphi_datetime(ts)));
    }
    if let Some(c) = ti.col("aenddatum") {
        cols.push(c.name.clone());
        vals.push(super::schema::coerce(c.kind, Value::DateTime(ts)));
    }

    let id_col = ti.col("id").ok_or_else(|| anyhow!("Tabelle {table} hat keine ID-Spalte"))?.clone();
    let mut explicit_id = None;
    if !id_col.auto {
        // Keine automatische ID-Vergabe in dieser Datenbank: nächste freie ID
        // innerhalb der (sperrenden) Transaktion ermitteln.
        // Concurrent writers must not compute the same MAX+1 (an uncommitted
        // row is invisible to MAX). This only serialises ElagER instances among
        // themselves; other programs writing without such a lock can still
        // collide (the insert then fails on the primary key).
        // - PostgreSQL: transaction-scoped advisory lock per table. Callers
        //   holding several of them take them in a fixed table order (see
        //   `Db::begin_stock`), otherwise two transactions could deadlock.
        // - MySQL: a transactional row lock on EleLa's `param` row 1
        //   (DB-Version): one lock for all tables, released by commit or
        //   rollback. `MAX … FOR UPDATE` alone is not enough under READ
        //   COMMITTED (no gap locks), and a `GET_LOCK` session lock would
        //   outlive a rollback-on-drop on the pooled connection.
        // - SQLite: the write lock of `BEGIN IMMEDIATE` already serialises.
        match tx.backend {
            Backend::Postgres => {
                tx.execute(
                    "SELECT pg_advisory_xact_lock(hashtext('elager.id.' || ?))",
                    &[Value::Text(ti.name.to_lowercase())],
                )
                .await?;
            }
            Backend::MySql => lock_id_param(tx).await?,
            Backend::Sqlite => {}
        }
        let max_sql = format!("SELECT COALESCE(MAX({}), 0) + 1 AS n FROM {}", id_col.name, ti.name);
        let next = tx
            .scalar(&max_sql, &[])
            .await?
            .as_i64()
            .unwrap_or(1);
        cols.insert(0, id_col.name.clone());
        vals.insert(0, Value::Int(next));
        explicit_id = Some(next);
    }

    let placeholders = vec!["?"; cols.len()].join(", ");
    let mut sql = format!("INSERT INTO {} ({}) VALUES ({})", ti.name, cols.join(", "), placeholders);
    if tx.backend == Backend::Postgres {
        sql.push_str(&format!(" RETURNING {}", id_col.name));
        let r = tx.query_owned(&sql, vals).await?.into_iter().next();
        if let Some(id) = explicit_id {
            return Ok(id);
        }
        return r
            .and_then(|r| r.into_iter().next())
            .and_then(|(_, v)| v.as_i64())
            .ok_or_else(|| anyhow!("Keine ID von INSERT erhalten"));
    }
    let r = tx.execute_quiet(&sql, vals).await?;
    if let Some(id) = explicit_id {
        return Ok(id);
    }
    r.last_insert_id.ok_or_else(|| anyhow!("Keine ID von INSERT erhalten"))
}

/// Ändert die übergebenen Felder eines Datensatzes.
pub async fn update(tx: &mut Tx, table: &str, id: i64, data: &Data) -> Result<u64> {
    check_ident(table)?;
    let ti = tx
        .schema
        .table(table)
        .ok_or_else(|| anyhow!("Tabelle {table} existiert nicht"))?
        .clone();
    let ts = now();
    let mut sets: Vec<String> = Vec::new();
    let mut vals: Vec<Value> = Vec::new();
    for (k, v) in data {
        if MANAGED.contains(&k.as_str()) {
            continue;
        }
        if let Some(c) = ti.col(k) {
            sets.push(format!("{} = ?", c.name));
            vals.push(super::schema::coerce(c.kind, v.clone()));
        }
    }
    if sets.is_empty() {
        return Ok(0);
    }
    let mut ts = ts;
    // The UPDATE triggers of MySQL/PostgreSQL take an unchanged AendDatum for "the
    // writer did not stamp" and stamp with the server's clock. A second change of the
    // same row within one second (EleLa's DATETIME keeps no fractions) would look
    // unchanged: such a stamp moves on by a second. (SQLite's trigger runs on the
    // same machine's clock.)
    if ti.stamped && !matches!(tx.backend, Backend::Sqlite) {
        if let Some(c) = ti.col("aenddatum") {
            let old = tx.query(&format!("SELECT {} AS a FROM {} WHERE ID = ?", c.name, ti.name), &[Value::Int(id)]).await?;
            if let Some(o) = old.first().and_then(|r| r.get("a")).and_then(Value::to_text).and_then(|s| super::value::parse_datetime(&s)) {
                ts = distinct_stamp(o, ts);
            }
        }
    }
    if let Some(c) = ti.col("idguidt") {
        sets.push(format!("{} = ?", c.name));
        vals.push(Value::Float(delphi_datetime(ts)));
    }
    if let Some(c) = ti.col("aenddatum") {
        sets.push(format!("{} = ?", c.name));
        vals.push(super::schema::coerce(c.kind, Value::DateTime(ts)));
    }
    vals.push(Value::Int(id));
    let sql = format!("UPDATE {} SET {} WHERE ID = ?", ti.name, sets.join(", "));
    let r = tx.execute_quiet(&sql, vals).await?;
    if r.rows_affected == 0 {
        bail!("{table} #{id} nicht gefunden");
    }
    tx.note_change(table, Some(id));
    Ok(r.rows_affected)
}

#[cfg(test)]
mod stamp_tests {
    use super::distinct_stamp;
    use crate::db::value::parse_datetime;

    #[test]
    fn stamp_differs_from_the_last_one_at_second_precision() {
        let t = |s: &str| parse_datetime(s).unwrap();
        // another second: as it is
        assert_eq!(distinct_stamp(t("2026-12-11 18:49:37.900"), t("2026-12-11 18:49:38.120")), t("2026-12-11 18:49:38.120"));
        // the same second (a DATETIME without fractions would store the same): the next one
        assert_eq!(distinct_stamp(t("2026-12-11 18:49:38.010"), t("2026-12-11 18:49:38.120")), t("2026-12-11 18:49:39"));
        // a third change in that second differs from the bumped one again
        assert_eq!(distinct_stamp(t("2026-12-11 18:49:39"), t("2026-12-11 18:49:38.300")), t("2026-12-11 18:49:38.300"));
    }
}

/// The change time for a row last stamped `old`: `ts`, or the next whole second
/// after `old` when both fall into the same second (a column without fractions
/// would store the same value, which the UPDATE trigger takes for "not stamped").
fn distinct_stamp(old: chrono::NaiveDateTime, ts: chrono::NaiveDateTime) -> chrono::NaiveDateTime {
    use chrono::Timelike;
    let sec = |d: chrono::NaiveDateTime| d.with_nanosecond(0).unwrap_or(d);
    if sec(old) == sec(ts) {
        sec(ts) + chrono::Duration::seconds(1)
    } else {
        ts
    }
}

pub async fn delete(tx: &mut Tx, table: &str, id: i64) -> Result<u64> {
    check_ident(table)?;
    if !tx.schema.has_table(table) {
        bail!("Tabelle {table} existiert nicht");
    }
    let r = tx.execute_quiet(&format!("DELETE FROM {table} WHERE ID = ?"), vec![Value::Int(id)]).await?;
    if r.rows_affected > 0 {
        tx.note_change(table, Some(id));
    }
    Ok(r.rows_affected)
}

pub async fn get(db: &Db, table: &str, id: i64) -> Result<Option<Row>> {
    check_ident(table)?;
    db.query_one(&format!("SELECT * FROM {table} WHERE ID = ?"), &[Value::Int(id)])
        .await
}

pub async fn get_tx(tx: &mut Tx, table: &str, id: i64) -> Result<Option<Row>> {
    check_ident(table)?;
    tx.query_one(&format!("SELECT * FROM {table} WHERE ID = ?"), &[Value::Int(id)])
        .await
}

/// MySQL lock of `MAX(ID)+1` (see [`insert`]): row 1 of EleLa's `param`
/// table (DB-Version), held until commit or rollback. Bookings take it right
/// after `BEGIN` (stage 0 of the lock order, `Db::begin_stock`). Without that
/// row nothing would be locked and two writers could compute the same ID, so
/// the write is refused instead.
pub async fn lock_id_param(tx: &mut Tx) -> Result<()> {
    if tx.query("SELECT ParNr FROM param WHERE ParNr = 1 FOR UPDATE", &[]).await?.is_empty() {
        bail!(
            "Tabelle param hat keine Zeile ParNr = 1 (DB-Version) – ohne sie kann ElagER \
             auf MySQL/MariaDB keine neuen IDs sicher vergeben"
        );
    }
    Ok(())
}

/// [`lock_id_param`] when an insert into `table` would need it (MySQL with
/// manual IDs). Writers that lock other rows before such an insert take it
/// first, as bookings do (stage 0 of the lock order, `Db::begin_stock`).
pub async fn lock_id_param_for(tx: &mut Tx, table: &str) -> Result<()> {
    let manual = tx.backend == Backend::MySql && tx.schema.table(table).and_then(|t| t.col("id")).is_some_and(|c| !c.auto);
    if manual {
        lock_id_param(tx).await?;
    }
    Ok(())
}

/// Checks that box (`kiste`) `id` exists and keeps it from being deleted
/// until the transaction ends (share lock: PostgreSQL `FOR KEY SHARE`, MySQL
/// `LOCK IN SHARE MODE`; SQLite holds the write lock anyway). Taken before a
/// new storage entry is created in the box; deleting a box locks it
/// exclusively before checking its references.
pub async fn lock_box(tx: &mut Tx, id: i64) -> Result<()> {
    let lock = match tx.backend {
        Backend::Sqlite => "",
        Backend::Postgres => " FOR KEY SHARE",
        Backend::MySql => " LOCK IN SHARE MODE",
    };
    if tx.query(&format!("SELECT ID FROM kiste WHERE ID = ?{lock}"), &[Value::Int(id)]).await?.is_empty() {
        return Err(crate::domain::not_found(format!("Kiste #{id} nicht gefunden")));
    }
    Ok(())
}

/// Reads a record that a new or changed row is about to point to (category,
/// parent) and keeps it from being deleted until the transaction ends (share
/// lock like [`lock_box`]): deleting it locks it exclusively first.
pub async fn lock_ref(tx: &mut Tx, table: &str, id: i64) -> Result<Option<Row>> {
    check_ident(table)?;
    let lock = match tx.backend {
        Backend::Sqlite => "",
        Backend::Postgres => " FOR KEY SHARE",
        Backend::MySql => " LOCK IN SHARE MODE",
    };
    Ok(tx.query(&format!("SELECT * FROM {table} WHERE ID = ?{lock}"), &[Value::Int(id)]).await?.into_iter().next())
}

/// Reads a record for a read → check → write sequence and locks it until the
/// end of the transaction (locking read, see [`Tx::for_update`]).
pub async fn lock_row(tx: &mut Tx, table: &str, id: i64) -> Result<Option<Row>> {
    check_ident(table)?;
    let lock = tx.for_update();
    tx.query_one(&format!("SELECT * FROM {table} WHERE ID = ?{lock}"), &[Value::Int(id)])
        .await
}

/// Locks all records of `table` matching `cond` one by one in ascending ID
/// order (a fixed lock order avoids deadlocks; a single `… ORDER BY ID FOR
/// UPDATE` does not guarantee the order on MySQL) and returns the locked rows.
/// Rows inserted after the ID lookup are not included: callers lock the parent
/// variant first, under whose lock ElagER creates new entries.
pub async fn lock_where(tx: &mut Tx, table: &str, cond: &str, params: &[Value]) -> Result<Vec<Row>> {
    check_ident(table)?;
    let ids: Vec<i64> = tx
        .query(&format!("SELECT ID FROM {table} WHERE {cond}"), params)
        .await?
        .iter()
        .filter_map(|r| r.int("id"))
        .collect();
    lock_ids(tx, table, &ids).await
}

/// Locks the given records of `table` in ascending ID order and returns the
/// locked rows (missing ones are skipped).
pub async fn lock_ids(tx: &mut Tx, table: &str, ids: &[i64]) -> Result<Vec<Row>> {
    let mut ids = ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let mut rows = Vec::with_capacity(ids.len());
    for id in ids {
        rows.extend(lock_row(tx, table, id).await?);
    }
    Ok(rows)
}

/// Hilfsmakro zum Bauen von [`Data`]: `data!{"bezeichnung" => "x", "menge" => 3}`.
#[macro_export]
macro_rules! data {
    ($($k:expr => $v:expr),* $(,)?) => {{
        let mut d = $crate::db::crud::Data::new();
        $( d.insert($k.to_string(), $crate::db::Value::from($v)); )*
        d
    }};
}
