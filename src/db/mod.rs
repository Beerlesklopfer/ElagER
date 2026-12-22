// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Datenbankschicht: ein Pool für SQLite, PostgreSQL oder MySQL/MariaDB mit
//! einheitlicher Abfrage-Schnittstelle auf Basis von [`Value`]/[`Row`].
//!
//! SQL wird mit `?`-Platzhaltern geschrieben; für PostgreSQL werden diese
//! automatisch in `$1, $2, …` übersetzt. Bezeichner bleiben unquotiert, so wie
//! EleLa (Zeos) sie anlegt.

pub mod backup;
pub mod changes;
pub mod crud;
pub mod decimal;
pub mod ddl;
pub mod ddl_ab;
pub mod ddl_abgang;
pub mod ddl_anlage;
pub mod ddl_backup;
pub mod ddl_bank;
pub mod ddl_datev;
pub mod ddl_orderconf;
pub mod ddl_journal;
pub mod ddl_konten;
pub mod ddl_inventur;
pub mod ddl_location;
pub mod ddl_ledger;
pub mod ddl_drafts;
pub mod ddl_incoming;
pub mod ddl_mail;
pub mod ddl_projectmail;
pub mod ddl_offers;
pub mod ddl_sales;
pub mod ddl_sender;
pub mod ddl_vorkasse;
pub mod guard;
pub mod lock;
pub mod schema;
pub mod value;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{NaiveDate, NaiveDateTime};
use sqlx::mysql::{MySql, MySqlArguments, MySqlConnectOptions, MySqlPool, MySqlPoolOptions, MySqlRow};
use sqlx::postgres::{PgArguments, PgConnectOptions, PgPool, PgPoolOptions, PgRow, Postgres};
use sqlx::query::Query;
use sqlx::sqlite::{
    Sqlite, SqliteArguments, SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions,
    SqliteRow,
};
use sqlx::{Column, Row as _, Transaction, TypeInfo, ValueRef};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

pub use schema::{ColKind, Schema};
pub use value::{Row, RowExt, Value};

/// Message for every "stock is locked" situation (mutex wait, lock timeout,
/// deadlock, SQLite busy).
pub const BUSY_MSG: &str = "Lager ist gerade durch eine andere Buchung belegt – bitte erneut versuchen";

/// Kind of a database lock failure, see [`lock_failure`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockFailure {
    /// The database aborted the transaction to resolve a deadlock (worth a retry).
    Deadlock,
    /// Lock wait timed out / database busy.
    Busy,
}

/// Recognises lock timeouts and deadlocks of all three backends in an error
/// chain: PostgreSQL 40P01 (deadlock), 40001 (serialisation), 55P03 (lock
/// timeout); MySQL 1213 (deadlock), 1205 (lock wait timeout); SQLite
/// SQLITE_BUSY / SQLITE_LOCKED ("database is locked").
pub fn lock_failure(e: &anyhow::Error) -> Option<LockFailure> {
    for cause in e.chain() {
        let Some(sqlx::Error::Database(d)) = cause.downcast_ref::<sqlx::Error>() else {
            continue;
        };
        if let Some(my) = d.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>() {
            return match my.number() {
                1213 => Some(LockFailure::Deadlock),
                1205 => Some(LockFailure::Busy),
                _ => None,
            };
        }
        if d.try_downcast_ref::<sqlx::sqlite::SqliteError>().is_some() {
            let code: i64 = d.code().and_then(|c| c.parse().ok()).unwrap_or(0);
            return matches!(code & 0xff, 5 | 6).then_some(LockFailure::Busy);
        }
        return match d.code().as_deref() {
            Some("40P01") | Some("40001") => Some(LockFailure::Deadlock),
            Some("55P03") => Some(LockFailure::Busy),
            _ => None,
        };
    }
    None
}

/// Attempts of a write transaction the database aborted as deadlock victim,
/// see [`retry_deadlock`].
const DEADLOCK_ATTEMPTS: usize = 3;

/// Runs a whole write transaction (`op` begins and commits it) again when the
/// database aborted it as deadlock victim (MySQL 1213, PostgreSQL 40P01 /
/// 40001), up to two more times. The aborted attempt was rolled back
/// entirely, including a document number it took (`sales::next_number`), so
/// the retry takes the same number again: no gap. Lock timeouts and all other
/// errors pass unchanged ([`user_error`] maps them). Stock bookings use
/// `stock::retrying` instead (lock failures become [`BUSY_MSG`]).
pub async fn retry_deadlock<T, F, Fut>(mut op: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut attempt = 1;
    loop {
        match op().await {
            Err(e) if attempt < DEADLOCK_ATTEMPTS && lock_failure(&e) == Some(LockFailure::Deadlock) => {
                attempt += 1;
                tracing::info!("Transaktion nach Deadlock wiederholt (Versuch {attempt}): {e:#}");
            }
            r => return r,
        }
    }
}

/// Message for a lock timeout or deadlock outside a booking (bookings use
/// [`BUSY_MSG`] via `stock::retrying`).
pub const LOCKED_MSG: &str = "Datensatz ist gerade durch eine andere Änderung gesperrt – bitte erneut versuchen";

/// MySQL error number of a database error in the chain, if any.
fn mysql_error(e: &anyhow::Error) -> Option<u16> {
    e.chain().find_map(|c| match c.downcast_ref::<sqlx::Error>() {
        Some(sqlx::Error::Database(d)) => d.try_downcast_ref::<sqlx::mysql::MySqlDatabaseError>().map(|m| m.number()),
        _ => None,
    })
}

/// Last step before an error reaches the user (REST, MCP): a lock timeout
/// or deadlock that no booking retry handled (e.g. MySQL 1213/1205 in
/// `create_order` or a master-data save) becomes a 409 conflict with
/// [`LOCKED_MSG`] instead of the raw database text; MySQL 1665 (READ
/// COMMITTED with `binlog_format=STATEMENT`) gets a German hint. Domain
/// errors pass unchanged.
pub fn user_error(e: anyhow::Error) -> anyhow::Error {
    if e.downcast_ref::<crate::domain::DomainError>().is_some() {
        return e;
    }
    if lock_failure(&e).is_some() {
        tracing::warn!("Sperre/Deadlock außerhalb einer Buchung: {e:#}");
        return crate::domain::conflict(LOCKED_MSG);
    }
    if mysql_error(&e) == Some(1665) {
        return e.context(
            "MySQL/MariaDB: ElagER schreibt mit READ COMMITTED; bei eingeschaltetem Binärlog \
             muss binlog_format ROW oder MIXED sein (nicht STATEMENT)",
        );
    }
    e
}

/// Longest wait for the process-local stock mutex.
const STOCK_WAIT: Duration = Duration::from_secs(30);
/// Longest wait for a row lock (PostgreSQL `lock_timeout`, MySQL
/// `innodb_lock_wait_timeout`); same as the SQLite busy timeout.
const LOCK_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Sqlite,
    Postgres,
    MySql,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::Sqlite => "SQLite",
            Backend::Postgres => "PostgreSQL",
            Backend::MySql => "MySQL/MariaDB",
        }
    }
}

#[derive(Clone)]
enum Pool {
    Sqlite(SqlitePool),
    Pg(PgPool),
    My(MySqlPool),
}

/// Geteilter Datenbankzugang inkl. Schema-Cache.
#[derive(Clone)]
pub struct Db {
    pool: Pool,
    pub backend: Backend,
    pub readonly: bool,
    /// Verbindungs-URL ohne Passwort, für Anzeige.
    pub display_url: String,
    schema: Arc<RwLock<Schema>>,
    /// Process-local mutex that queues the stock bookings of *this* process
    /// (web requests, MCP calls) one after another, so they wait in a fair
    /// in-memory queue instead of piling up on database locks (PostgreSQL /
    /// MySQL row locks, SQLite busy loop). It does not protect against other
    /// processes or computers: that is the job of the database locks taken in
    /// the booking transaction (`BEGIN IMMEDIATE`, `SELECT … FOR UPDATE`, see
    /// [`Db::begin_stock`] and [`crud::lock_row`]).
    stock_lock: Arc<tokio::sync::Mutex<()>>,
    /// How long [`Db::begin_stock`] waits for `stock_lock`.
    pub(crate) stock_wait: Duration,
    /// Committed changes of watched tables (stock, boxes, parts, …) for the open GUIs
    /// ([`changes`]); every write transaction of this process reports here.
    changes: changes::Sender,
}

pub struct ConnectOptions {
    pub url: String,
    pub readonly: bool,
    pub create: bool,
}

/// Entfernt das Passwort aus einer URL für Log/Anzeige.
pub fn redact_url(url: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (url, None),
    };
    let mut out = match base.split_once("://") {
        Some((scheme, rest)) => match rest.rsplit_once('@') {
            Some((cred, host)) => format!("{scheme}://{}:***@{host}", cred.split(':').next().unwrap_or("")),
            None => base.to_string(),
        },
        None => base.to_string(),
    };
    if let Some(q) = query {
        // secrets may also come as query parameters (libpq/sqlx and MySQL spellings)
        let pairs: Vec<String> = q
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((k, _)) if SECRET_PARAMS.contains(&k.to_ascii_lowercase().replace('-', "_").as_str()) => format!("{k}=***"),
                _ => pair.to_string(),
            })
            .collect();
        out.push('?');
        out.push_str(&pairs.join("&"));
    }
    out
}

/// Query parameters of a database URL whose value is never shown (`-` counts as `_`).
const SECRET_PARAMS: &[&str] = &["password", "passwd", "pwd", "sslpassword", "sslkey", "ssl_key", "ssl_password"];

/// Server-side time zone of the PostgreSQL session, as PostgreSQL itself would choose it
/// without a client override: `ALTER ROLE/DATABASE … SET timezone` (role+database,
/// role, database), else the server's own setting. sqlx sends `TimeZone=UTC` in the
/// startup packet, which hides postgresql.conf's `timezone`; `log_timezone` is not
/// overridden by clients and initdb sets both to the same zone.
const PG_SERVER_TZ: &str = "SELECT COALESCE(\
    (SELECT substring(c FROM 10) FROM pg_db_role_setting s, unnest(s.setconfig) AS c \
     WHERE c ILIKE 'timezone=%' \
       AND s.setdatabase IN (0, (SELECT oid FROM pg_database WHERE datname = current_database())) \
       AND s.setrole IN (0, (SELECT oid FROM pg_roles WHERE rolname = current_user)) \
     ORDER BY (s.setrole <> 0) DESC, (s.setdatabase <> 0) DESC LIMIT 1), \
    current_setting('log_timezone'))";

/// Gives a new PostgreSQL connection the server's time zone, so trigger time stamps
/// (`localtimestamp`) follow the RDBMS setting like EleLa's sessions do.
async fn set_pg_server_timezone(conn: &mut sqlx::PgConnection) -> std::result::Result<(), sqlx::Error> {
    let tz: String = sqlx::query_scalar(PG_SERVER_TZ).fetch_one(&mut *conn).await?;
    sqlx::query("SELECT set_config('TimeZone', $1, false)").bind(tz).execute(&mut *conn).await?;
    Ok(())
}

/// How long a start waits for the ElagER DDL lock of another session (PostgreSQL).
const PG_DDL_LOCK_WAIT: Duration = Duration::from_secs(20);

/// Takes the transaction-scoped ElagER DDL lock, trying for at most
/// [`PG_DDL_LOCK_WAIT`] instead of waiting without limit.
async fn pg_ddl_lock(c: &mut sqlx::PgConnection) -> Result<()> {
    let until = std::time::Instant::now() + PG_DDL_LOCK_WAIT;
    loop {
        // fixed key for all ElagER DDL ("ELAGER" in ASCII)
        let got: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(76698571698082)").fetch_one(&mut *c).await?;
        if got {
            return Ok(());
        }
        if std::time::Instant::now() >= until {
            bail!(
                "Sperre für die ElagER-Erweiterung nach {} s nicht erhalten – läuft gerade „elager db install“ oder hält eine andere Sitzung sie?",
                PG_DDL_LOCK_WAIT.as_secs()
            );
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// One statement of a DDL list on connection `$c`: plain SQL, a statement that may
/// fail ([`ddl::TRY`]) or the fill of `elager_cad.path_hash` ([`ddl::FILL_PATH_HASH`]).
macro_rules! ddl_step {
    ($self:ident, $c:ident, $s:expr, $decode:ident) => {{
        let s: &str = $s;
        if s == ddl::FILL_PATH_HASH {
            let rows: Vec<Row> = sqlx::query("SELECT ID, variante_guid, path, path_hash FROM elager_cad ORDER BY ID")
                .fetch_all(&mut *$c)
                .await?
                .iter()
                .map($decode)
                .collect();
            // existing keys first; among rows without key the oldest wins
            let mut seen: std::collections::HashSet<(String, String)> = rows
                .iter()
                .filter_map(|r| Some((r.text("variante_guid")?, r.text("path_hash")?)))
                .collect();
            for r in rows.iter().filter(|r| r.text("path_hash").is_none()) {
                let Some(id) = r.int("id") else { continue };
                let h = crate::domain::cadfiles::path_hash(&r.text("path").unwrap_or_default());
                if seen.insert((r.text("variante_guid").unwrap_or_default(), h.clone())) {
                    let sql = $self.prepare_sql("UPDATE elager_cad SET path_hash = ? WHERE ID = ?");
                    sqlx::query(&sql).bind(h).bind(id).execute(&mut *$c).await.context("elager_cad.path_hash nicht füllbar")?;
                } else {
                    let sql = $self.prepare_sql("DELETE FROM elager_cad WHERE ID = ?");
                    sqlx::query(&sql).bind(id).execute(&mut *$c).await.context("elager_cad: Doppel nicht entfernbar")?;
                }
            }
        } else if let Some(sql) = s.strip_prefix(ddl::TRY) {
            let _ = sqlx::raw_sql(sql).execute(&mut *$c).await;
        } else if let Some((msg, sql)) = s.strip_prefix(ddl::CHECK).and_then(|r| r.split_once('\n')) {
            // a TRY step above may have failed for another reason than "exists":
            // stop before the version is raised
            if let Err(e) = sqlx::raw_sql(sql).execute(&mut *$c).await {
                tracing::error!("{msg}: {e}");
                anyhow::bail!("{msg}: {e}");
            }
        } else {
            sqlx::raw_sql(s).execute(&mut *$c).await.with_context(|| format!("DDL-Fehler: {s}"))?;
        }
    }};
}

impl Db {
    pub async fn connect(opts: ConnectOptions) -> Result<Db> {
        let url = opts.url.trim();
        let display_url = redact_url(url);
        let (pool, backend) = if url.starts_with("sqlite:") {
            let o = SqliteConnectOptions::from_str(url)?
                .create_if_missing(opts.create)
                // EleLa/Zeos aktiviert keine Fremdschlüssel-Prüfung und nutzt das
                // klassische Journal; beides bleibt unverändert, damit EleLa und
                // ElagER parallel auf derselben Datei arbeiten können.
                .foreign_keys(false)
                .journal_mode(SqliteJournalMode::Delete)
                .busy_timeout(LOCK_TIMEOUT)
                .read_only(opts.readonly);
            let p = SqlitePoolOptions::new()
                .max_connections(4)
                .connect_with(o)
                .await
                // lasting for `--mcp`: a new start would fail the same way
                .map_err(|e| crate::daemon::Lasting::unusable(format!("SQLite-Datenbank {display_url} lässt sich nicht öffnen: {e}")))?;
            (Pool::Sqlite(p), Backend::Sqlite)
        } else if url.starts_with("postgres:") || url.starts_with("postgresql:") {
            let o = PgConnectOptions::from_str(url)?.application_name("ElageR");
            // a TimeZone given in the URL (options=-c TimeZone=…) wins
            let tz_in_url = url.to_ascii_lowercase().contains("timezone");
            let p = PgPoolOptions::new()
                .max_connections(8)
                .acquire_timeout(Duration::from_secs(10))
                // sqlx starts every session with TimeZone=UTC; trigger time stamps
                // (localtimestamp) must follow the server's setting.
                .after_connect(move |conn, _| {
                    Box::pin(async move {
                        if tz_in_url {
                            return Ok(());
                        }
                        set_pg_server_timezone(conn).await
                    })
                })
                .connect_with(o)
                .await
                .with_context(|| format!("PostgreSQL {display_url} nicht erreichbar"))?;
            (Pool::Pg(p), Backend::Postgres)
        } else if url.starts_with("mysql:") || url.starts_with("mariadb:") {
            let url = url.replacen("mariadb:", "mysql:", 1);
            // sqlx defaults to time_zone '+00:00'; None keeps the server's time_zone,
            // so NOW() in triggers follows the RDBMS setting.
            let o = MySqlConnectOptions::from_str(&url)?.charset("utf8mb4").timezone(None);
            let p = MySqlPoolOptions::new()
                .max_connections(8)
                .acquire_timeout(Duration::from_secs(10))
                // Bounded row-lock waits (default 50 s) for every connection of the pool.
                .after_connect(|c, _| {
                    Box::pin(async move {
                        sqlx::query(&format!(
                            "SET SESSION innodb_lock_wait_timeout = {}",
                            LOCK_TIMEOUT.as_secs()
                        ))
                        .execute(c)
                        .await
                        .map(|_| ())
                    })
                })
                .connect_with(o)
                .await
                .with_context(|| format!("MySQL/MariaDB {display_url} nicht erreichbar"))?;
            (Pool::My(p), Backend::MySql)
        } else {
            bail!("Unbekannter Datenbanktyp in URL '{display_url}' (erwartet sqlite:, postgres:, mysql:)");
        };
        let db = Db {
            pool,
            backend,
            readonly: opts.readonly,
            display_url,
            schema: Arc::new(RwLock::new(Schema::default())),
            stock_lock: Arc::new(tokio::sync::Mutex::new(())),
            stock_wait: STOCK_WAIT,
            changes: changes::channel(),
        };
        db.reload_schema().await?;
        Ok(db)
    }

    pub async fn reload_schema(&self) -> Result<()> {
        let s = schema::load(self).await?;
        *self.schema.write().await = s;
        Ok(())
    }

    pub async fn schema(&self) -> tokio::sync::RwLockReadGuard<'_, Schema> {
        self.schema.read().await
    }

    pub async fn query(&self, sql: &str, params: &[Value]) -> Result<Vec<Row>> {
        let sql = self.prepare_sql(sql);
        let r = match &self.pool {
            Pool::Sqlite(p) => {
                let q = bind_all_sqlite(sqlx::query(&sql), params.iter().cloned());
                q.fetch_all(p).await.map(|rs| rs.iter().map(decode_sqlite).collect())
            }
            Pool::Pg(p) => {
                let q = bind_all_pg(sqlx::query(&sql), params.iter().cloned());
                q.fetch_all(p).await.map(|rs| rs.iter().map(decode_pg).collect())
            }
            Pool::My(p) => {
                let q = bind_all_my(sqlx::query(&sql), params.iter().cloned());
                q.fetch_all(p).await.map(|rs| rs.iter().map(decode_my).collect())
            }
        };
        r.with_context(|| format!("SQL-Fehler: {sql}"))
    }

    pub async fn query_one(&self, sql: &str, params: &[Value]) -> Result<Option<Row>> {
        Ok(self.query(sql, params).await?.into_iter().next())
    }

    pub async fn scalar(&self, sql: &str, params: &[Value]) -> Result<Value> {
        Ok(self
            .query_one(sql, params)
            .await?
            .and_then(|r| r.into_iter().next().map(|(_, v)| v))
            .unwrap_or(Value::Null))
    }

    /// Runs DDL `statements` under a database-wide lock if the stored extension
    /// version (`elager_meta.ddl_version`), re-read under the lock, is below `target`.
    /// Returns the previous version if it ran. Concurrent starts thus never run the
    /// DDL twice at the same time.
    /// - SQLite: one `BEGIN IMMEDIATE` transaction on one connection.
    /// - PostgreSQL: one transaction with `pg_advisory_xact_lock` (DDL is transactional).
    /// - MySQL/MariaDB: `GET_LOCK` on one connection; DDL commits implicitly there, so
    ///   the statements must be idempotent and set the version last.
    pub async fn locked_ddl(&self, target: i64, statements: &[String]) -> Result<Option<i64>> {
        self.locked(Some(target), &[], None, statements).await
    }

    /// Runs `statements` under the same database-wide lock as
    /// [`Db::locked_ddl`] unless `probe`, asked under the lock after `pre`,
    /// returns a row. True if they ran. MySQL/MariaDB: DDL commits implicitly,
    /// so only the `GET_LOCK` serializes ElagER processes there.
    pub async fn locked_unless(&self, pre: &[String], probe: &str, statements: &[String]) -> Result<bool> {
        Ok(self.locked(None, pre, Some(probe), statements).await?.is_some())
    }

    async fn locked(&self, target: Option<i64>, pre: &[String], probe: Option<&str>, statements: &[String]) -> Result<Option<i64>> {
        if self.readonly {
            bail!("Datenbank ist schreibgeschützt geöffnet");
        }
        // without a target no version is read (elager_meta may not exist)
        let version_sql = |no_row: &'static str| if target.is_some() { "SELECT val FROM elager_meta WHERE name = 'ddl_version'" } else { no_row };
        const NO_ROW: &str = "SELECT 0 AS val WHERE 1 = 0";
        const NO_ROW_MY: &str = "SELECT 0 AS val FROM DUAL WHERE 1 = 0";
        let version = |r: Option<Row>| r.and_then(|r| r.get("val").and_then(Value::as_i64));
        let skip = |v: Option<i64>, probed: bool| probed || target.is_some_and(|t| v.is_some_and(|v| v >= t));
        match &self.pool {
            Pool::Sqlite(p) => {
                let mut c = p.begin_with("BEGIN IMMEDIATE").await?;
                for s in pre {
                    sqlx::raw_sql(s).execute(&mut *c).await.with_context(|| format!("DDL-Fehler: {s}"))?;
                }
                let v = version(sqlx::query(version_sql(NO_ROW)).fetch_optional(&mut *c).await?.as_ref().map(decode_sqlite));
                let probed = match probe {
                    Some(q) => sqlx::query(q).fetch_optional(&mut *c).await?.is_some(),
                    None => false,
                };
                if skip(v, probed) {
                    return Ok(None);
                }
                for s in statements {
                    ddl_step!(self, c, s, decode_sqlite);
                }
                c.commit().await?;
                Ok(Some(v.unwrap_or(0)))
            }
            Pool::Pg(p) => {
                let mut c = p.begin().await?;
                // bounded: a hanging `db install` or an open transaction elsewhere must not
                // block the start forever; lock_timeout also covers the DDL's table locks
                sqlx::raw_sql("SET LOCAL lock_timeout = '5s'").execute(&mut *c).await?;
                pg_ddl_lock(&mut c).await?;
                for s in pre {
                    sqlx::raw_sql(s).execute(&mut *c).await.with_context(|| format!("DDL-Fehler: {s}"))?;
                }
                let v = version(sqlx::query(version_sql(NO_ROW)).fetch_optional(&mut *c).await?.as_ref().map(decode_pg));
                let probed = match probe {
                    Some(q) => sqlx::query(q).fetch_optional(&mut *c).await?.is_some(),
                    None => false,
                };
                if skip(v, probed) {
                    return Ok(None);
                }
                for s in statements {
                    ddl_step!(self, c, s, decode_pg);
                }
                c.commit().await?;
                Ok(Some(v.unwrap_or(0)))
            }
            Pool::My(p) => {
                // detached from the pool: if this future is dropped (shutdown), the
                // connection closes and the server releases GET_LOCK with it
                let mut conn = p.acquire().await?.detach();
                let c = &mut conn;
                let got: Option<i64> = sqlx::query_scalar("SELECT GET_LOCK('elager_ddl', 10)").fetch_one(&mut *c).await?;
                if got != Some(1) {
                    bail!("Sperre elager_ddl nicht erhalten – läuft gerade eine andere ElagER-Installation?");
                }
                let res: Result<Option<i64>> = async {
                    for s in pre {
                        sqlx::raw_sql(s).execute(&mut *c).await.with_context(|| format!("DDL-Fehler: {s}"))?;
                    }
                    let v = version(sqlx::query(version_sql(NO_ROW_MY)).fetch_optional(&mut *c).await?.as_ref().map(decode_my));
                    let probed = match probe {
                        Some(q) => sqlx::query(q).fetch_optional(&mut *c).await?.is_some(),
                        None => false,
                    };
                    if skip(v, probed) {
                        return Ok(None);
                    }
                    for s in statements {
                        ddl_step!(self, c, s, decode_my);
                    }
                    Ok(Some(v.unwrap_or(0)))
                }
                .await;
                let _ = sqlx::raw_sql("DO RELEASE_LOCK('elager_ddl')").execute(&mut *c).await;
                let _ = sqlx::Connection::close(conn).await;
                res
            }
        }
    }

    /// Like [`Db::execute_raw`] for one DDL statement, but waits at most a few
    /// seconds for table locks: an open transaction of another program on the
    /// table (pgAdmin, a hanging client) must not block a start without limit.
    /// PostgreSQL: `SET LOCAL lock_timeout` in its own transaction; MySQL/MariaDB:
    /// `lock_wait_timeout` for this one statement; SQLite: the busy timeout.
    /// SQLite: runs a DDL statement on one connection after making that
    /// connection re-read the schema. SQLite compiles `ALTER TABLE` against the
    /// schema the connection has cached and only notices a change by another
    /// process once it reads the database again, so a column just added
    /// elsewhere is "no such column" there. Other backends: [`Self::execute_bounded`].
    pub async fn execute_fresh_schema(&self, sql: &str) -> Result<()> {
        let Pool::Sqlite(p) = &self.pool else { return self.execute_bounded(sql).await };
        if self.readonly {
            bail!("Datenbank ist schreibgeschützt geöffnet");
        }
        let mut c = p.acquire().await?;
        // reading sqlite_master checks the schema cookie and reloads a stale schema
        sqlx::raw_sql("SELECT count(*) FROM sqlite_master").execute(&mut *c).await?;
        sqlx::raw_sql(sql).execute(&mut *c).await?;
        Ok(())
    }

    pub async fn execute_bounded(&self, sql: &str) -> Result<()> {
        if self.readonly {
            bail!("Datenbank ist schreibgeschützt geöffnet");
        }
        match &self.pool {
            Pool::Sqlite(p) => {
                sqlx::raw_sql(sql).execute(p).await?;
            }
            Pool::Pg(p) => {
                let mut c = p.begin().await?;
                sqlx::raw_sql("SET LOCAL lock_timeout = '5s'").execute(&mut *c).await?;
                sqlx::raw_sql(sql).execute(&mut *c).await?;
                c.commit().await?;
            }
            Pool::My(p) => {
                let mut c = p.acquire().await?;
                sqlx::raw_sql("SET SESSION lock_wait_timeout = 5").execute(&mut *c).await?;
                let r = sqlx::raw_sql(sql).execute(&mut *c).await;
                // back to the server default before the connection returns to the pool
                if sqlx::raw_sql("SET SESSION lock_wait_timeout = DEFAULT").execute(&mut *c).await.is_err() {
                    c.detach();
                }
                r?;
            }
        }
        Ok(())
    }

    /// Ausführung außerhalb einer Transaktion (nur für Verwaltungsbefehle wie DDL).
    pub async fn execute_raw(&self, sql: &str) -> Result<()> {
        if self.readonly {
            bail!("Datenbank ist schreibgeschützt geöffnet");
        }
        match &self.pool {
            Pool::Sqlite(p) => {
                sqlx::raw_sql(sql).execute(p).await?;
            }
            Pool::Pg(p) => {
                sqlx::raw_sql(sql).execute(p).await?;
            }
            Pool::My(p) => {
                sqlx::raw_sql(sql).execute(p).await?;
            }
        }
        Ok(())
    }

    /// Startet eine Schreib-Transaktion. Der Benutzername wird für die
    /// Audit-Trigger (siehe `ddl`) an die Sitzung übergeben.
    ///
    /// MySQL: every write transaction runs with READ COMMITTED instead of
    /// InnoDB's default REPEATABLE READ, so plain `SELECT`s after a lock (row
    /// lock, `param` lock of `MAX(ID)+1`) see the latest committed data, as on
    /// PostgreSQL, instead of the snapshot of the transaction's first read.
    /// With the binary log on this needs `binlog_format` ROW or MIXED (error
    /// 1665 with STATEMENT, see [`user_error`]).
    pub async fn begin(&self, user: &str) -> Result<Tx> {
        if self.readonly {
            bail!("Datenbank ist schreibgeschützt geöffnet (--readonly)");
        }
        let has_session = self.schema().await.has_table("elager_session");
        let inner = match &self.pool {
            Pool::Sqlite(p) => {
                // BEGIN IMMEDIATE verhindert Deadlocks bei parallelem Schreiben.
                let mut c = p.begin_with("BEGIN IMMEDIATE").await?;
                if has_session {
                    sqlx::query("UPDATE elager_session SET username = ?")
                        .bind(user.to_string())
                        .execute(&mut *c)
                        .await?;
                }
                TxInner::Sqlite(c)
            }
            Pool::Pg(p) => {
                let mut c = p.begin().await?;
                sqlx::query("SELECT set_config('elager.user', $1, true)")
                    .bind(user.to_string())
                    .execute(&mut *c)
                    .await?;
                TxInner::Pg(c)
            }
            Pool::My(p) => {
                // SET TRANSACTION (without SESSION) applies to the next transaction only.
                let mut conn = p.acquire().await?;
                sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                    .execute(&mut *conn)
                    .await?;
                let mut c = Transaction::begin(conn, None).await?;
                sqlx::query("SET @elager_user = ?")
                    .bind(user.to_string())
                    .execute(&mut *c)
                    .await?;
                TxInner::My(c)
            }
        };
        Ok(Tx {
            inner: Some(inner),
            backend: self.backend,
            schema: self.schema.read().await.clone(),
            has_session,
            user: user.to_string(),
            stock_guard: None,
            changes: Some(self.changes.clone()),
            touched: Vec::new(),
        })
    }

    /// Starts a transaction for reading only (one consistent view over several
    /// queries; SQLite: deferred, takes no write lock). Also on a read-only
    /// database; nothing is meant to be written in it.
    pub async fn begin_read(&self) -> Result<Tx> {
        let inner = match &self.pool {
            Pool::Sqlite(p) => TxInner::Sqlite(p.begin().await?),
            Pool::Pg(p) => TxInner::Pg(p.begin().await?),
            Pool::My(p) => TxInner::My(p.begin().await?),
        };
        Ok(Tx {
            inner: Some(inner),
            backend: self.backend,
            schema: self.schema.read().await.clone(),
            has_session: false,
            user: String::new(),
            stock_guard: None,
            changes: None,
            touched: Vec::new(),
        })
    }

    /// Starts a write transaction for stock bookings: takes the process-local
    /// stock mutex *before* `BEGIN` and keeps it inside the [`Tx`] until the
    /// transaction ends, so bookings of this process run one after another.
    /// Every path that reads a stock quantity and writes it back must use this
    /// (enforced in `stock::book_in_tx`).
    ///
    /// Other processes and computers are kept out by the database only:
    /// `BEGIN IMMEDIATE` on SQLite; on PostgreSQL and MySQL the booking code
    /// reads every row it changes with a locking read ([`crud::lock_row`]).
    /// That protects against a second ElagER and any program that locks the
    /// same rows; whether EleLa does is unverified. On MySQL the transaction
    /// runs with READ COMMITTED (see [`Db::begin`]).
    ///
    /// Lock order of every booking transaction (deadlock-free by order):
    /// 0. MySQL without automatic IDs: the `param` row of the `MAX(ID)+1`
    ///    lock ([`crud::lock_id_param`]), taken right here after `BEGIN`.
    ///    Non-booking transactions take it in `crud::insert` and may hold
    ///    foreign-key share locks on variants by then; taking it first here
    ///    keeps bookings from waiting for `param` while holding a variant,
    /// 1. order line (`bestellen`; moving a variant and deleting a storage
    ///    place lock the lines they touch here),
    /// 2. part (`bauteil`: deleting a part against creating a variant; moving
    ///    a variant locks both parts in ascending ID; a new order line
    ///    share-locks the part of its variant, deleting a part locks it
    ///    exclusively),
    /// 3. variants (`bauteilvariante`, ascending ID),
    /// 4. storage entries (`bauteilkiste`, ascending ID),
    /// 5. target box (`kiste`, share lock, [`crud::lock_box`]) before a new
    ///    storage entry is created in it,
    /// 6. ID locks of `MAX(ID)+1` inserts ([`crud::insert`]), PostgreSQL in
    ///    table order `bauteilvariante` → `bauteilkiste` → `bauteilbewegung`.
    ///
    /// Waiting is bounded: the mutex for `stock_wait`, row locks by
    /// `lock_timeout` (PostgreSQL, per transaction) or
    /// `innodb_lock_wait_timeout` (MySQL, per connection), SQLite by its
    /// busy timeout – all 15 s. Run the whole transaction through
    /// `stock::retrying`, which maps lock timeouts and deadlocks to
    /// [`BUSY_MSG`] and retries deadlocks.
    pub async fn begin_stock(&self, user: &str) -> Result<Tx> {
        if self.readonly {
            bail!("Datenbank ist schreibgeschützt geöffnet (--readonly)");
        }
        let guard = tokio::time::timeout(self.stock_wait, self.stock_lock.clone().lock_owned())
            .await
            .map_err(|_| crate::domain::conflict(BUSY_MSG))?;
        let mut tx = self.begin(user).await?;
        match self.backend {
            Backend::Postgres => {
                tx.execute(&format!("SET LOCAL lock_timeout = '{}s'", LOCK_TIMEOUT.as_secs()), &[])
                    .await?;
            }
            Backend::MySql => {
                // Stage 0 of the lock order, only needed when booking tables
                // get their IDs by MAX(ID)+1.
                let manual_ids = ["bauteilvariante", "bauteilkiste", "bauteilbewegung"].iter().any(|t| {
                    tx.schema.table(t).and_then(|ti| ti.col("id")).is_some_and(|c| !c.auto)
                });
                if manual_ids {
                    crud::lock_id_param(&mut tx).await?;
                }
            }
            Backend::Sqlite => {}
        }
        tx.stock_guard = Some(guard);
        Ok(tx)
    }

    fn prepare_sql(&self, sql: &str) -> String {
        prepare_sql(self.backend, sql)
    }

    /// Committed changes of watched tables from now on (see [`changes`]).
    pub fn subscribe_changes(&self) -> changes::Receiver {
        self.changes.subscribe()
    }

    /// Tells the open GUIs that something outside the database changed (`kind`,
    /// e.g. the Claude cost rows of the chat file): names only, never data.
    pub fn announce(&self, kind: &'static str, table: &str) {
        changes::send(&self.changes, vec![changes::Change { kind, table: table.to_string(), id: None }]);
    }
}

fn prepare_sql(backend: Backend, sql: &str) -> String {
    if backend != Backend::Postgres {
        return sql.to_string();
    }
    // `?` außerhalb von String-Literalen in `$n` übersetzen.
    let mut out = String::with_capacity(sql.len() + 8);
    let mut n = 0;
    let mut in_str = false;
    for c in sql.chars() {
        match c {
            '\'' => {
                in_str = !in_str;
                out.push(c);
            }
            '?' if !in_str => {
                n += 1;
                out.push('$');
                out.push_str(&n.to_string());
            }
            _ => out.push(c),
        }
    }
    out
}

enum TxInner {
    Sqlite(Transaction<'static, Sqlite>),
    Pg(Transaction<'static, Postgres>),
    My(Transaction<'static, MySql>),
}

/// Schreib-Transaktion. Ohne `commit()` wird beim Verwerfen zurückgerollt.
pub struct Tx {
    inner: Option<TxInner>,
    pub backend: Backend,
    pub schema: Schema,
    has_session: bool,
    pub user: String,
    /// Stock mutex of [`Db::begin_stock`]. On `commit()` it is released after
    /// the commit has completed. On drop (error path) sqlx only *queues* the
    /// rollback: the connection goes back to the pool in a spawned task that
    /// flushes the `ROLLBACK` before the connection is reused, so the mutex can
    /// be free a moment before the rollback has really run. That is harmless:
    /// the rolled-back booking changed nothing visible, and its database locks
    /// (SQLite write lock, PostgreSQL/MySQL row locks) stay until the rollback
    /// is done, so the next booking waits for them in the database.
    stock_guard: Option<tokio::sync::OwnedMutexGuard<()>>,
    /// Where committed changes are reported (None: a read transaction).
    changes: Option<changes::Sender>,
    /// Watched tables written in this transaction, reported on `commit()` only.
    touched: Vec<changes::Change>,
}

pub struct ExecResult {
    pub rows_affected: u64,
    pub last_insert_id: Option<i64>,
}

impl Tx {
    fn inner(&mut self) -> Result<&mut TxInner> {
        self.inner.as_mut().ok_or_else(|| anyhow!("Transaktion bereits beendet"))
    }

    /// True if this transaction was opened with [`Db::begin_stock`].
    pub fn holds_stock_lock(&self) -> bool {
        self.stock_guard.is_some()
    }

    /// Row-lock suffix for a `SELECT`. PostgreSQL: `FOR NO KEY UPDATE` – it
    /// blocks other writers but not the `KEY SHARE` locks of foreign-key
    /// checks (EleLa can create foreign keys), so inserting a journal row that
    /// references a locked variant does not wait. MySQL: `FOR UPDATE`. SQLite
    /// has no row locks; `BEGIN IMMEDIATE` already holds the database write
    /// lock for the whole transaction.
    pub fn for_update(&self) -> &'static str {
        match self.backend {
            Backend::Sqlite => "",
            Backend::Postgres => " FOR NO KEY UPDATE",
            Backend::MySql => " FOR UPDATE",
        }
    }

    pub async fn query(&mut self, sql: &str, params: &[Value]) -> Result<Vec<Row>> {
        self.query_owned(sql, params.to_vec()).await
    }

    /// [`Tx::query`] taking its parameters: large values (BLOBs) are moved into
    /// the statement, not copied.
    pub async fn query_owned(&mut self, sql: &str, params: Vec<Value>) -> Result<Vec<Row>> {
        let sql = prepare_sql(self.backend, sql);
        let r = match self.inner()? {
            TxInner::Sqlite(c) => bind_all_sqlite(sqlx::query(&sql), params)
                .fetch_all(&mut **c)
                .await
                .map(|rs| rs.iter().map(decode_sqlite).collect()),
            TxInner::Pg(c) => bind_all_pg(sqlx::query(&sql), params)
                .fetch_all(&mut **c)
                .await
                .map(|rs| rs.iter().map(decode_pg).collect()),
            TxInner::My(c) => bind_all_my(sqlx::query(&sql), params)
                .fetch_all(&mut **c)
                .await
                .map(|rs| rs.iter().map(decode_my).collect()),
        };
        r.with_context(|| format!("SQL-Fehler: {sql}"))
    }

    pub async fn query_one(&mut self, sql: &str, params: &[Value]) -> Result<Option<Row>> {
        Ok(self.query(sql, params).await?.into_iter().next())
    }

    pub async fn scalar(&mut self, sql: &str, params: &[Value]) -> Result<Value> {
        Ok(self
            .query_one(sql, params)
            .await?
            .and_then(|r| r.into_iter().next().map(|(_, v)| v))
            .unwrap_or(Value::Null))
    }

    pub async fn execute(&mut self, sql: &str, params: &[Value]) -> Result<ExecResult> {
        self.execute_owned(sql, params.to_vec()).await
    }

    /// [`Tx::execute`] taking its parameters (BLOBs are moved, not copied).
    /// A write to a watched table is noted (without the row: [`changes::written_table`]).
    pub async fn execute_owned(&mut self, sql: &str, params: Vec<Value>) -> Result<ExecResult> {
        if let Some(t) = changes::written_table(sql) {
            self.note_change(&t, None);
        }
        self.execute_quiet(sql, params).await
    }

    /// Notes a change of `table` (row `id`, None: any row) for the report on commit.
    pub fn note_change(&mut self, table: &str, id: Option<i64>) {
        if self.changes.is_some() {
            changes::note(&mut self.touched, table, id);
        }
    }

    /// Runs a statement without noting a change (`crud` notes the row itself).
    pub(crate) async fn execute_quiet(&mut self, sql: &str, params: Vec<Value>) -> Result<ExecResult> {
        let sql = prepare_sql(self.backend, sql);
        let r = match self.inner()? {
            TxInner::Sqlite(c) => bind_all_sqlite(sqlx::query(&sql), params)
                .execute(&mut **c)
                .await
                .map(|r| ExecResult {
                    rows_affected: r.rows_affected(),
                    last_insert_id: Some(r.last_insert_rowid()),
                }),
            TxInner::Pg(c) => bind_all_pg(sqlx::query(&sql), params)
                .execute(&mut **c)
                .await
                .map(|r| ExecResult {
                    rows_affected: r.rows_affected(),
                    last_insert_id: None,
                }),
            TxInner::My(c) => bind_all_my(sqlx::query(&sql), params)
                .execute(&mut **c)
                .await
                .map(|r| ExecResult {
                    rows_affected: r.rows_affected(),
                    last_insert_id: Some(r.last_insert_id() as i64),
                }),
        };
        r.with_context(|| format!("SQL-Fehler: {sql}"))
    }

    pub async fn commit(mut self) -> Result<()> {
        // Sitzungsbenutzer zurücksetzen, damit spätere Schreibzugriffe anderer
        // Programme (z. B. EleLa) nicht unter diesem Namen protokolliert werden.
        if self.has_session && self.backend == Backend::Sqlite {
            self.execute("UPDATE elager_session SET username = NULL", &[]).await?;
        }
        if self.backend == Backend::MySql {
            self.execute("SET @elager_user = NULL", &[]).await?;
        }
        match self.inner.take() {
            Some(TxInner::Sqlite(c)) => c.commit().await?,
            Some(TxInner::Pg(c)) => c.commit().await?,
            Some(TxInner::My(c)) => c.commit().await?,
            None => {}
        }
        // only what is committed reaches the GUIs
        if let Some(tx) = self.changes.take() {
            changes::send(&tx, std::mem::take(&mut self.touched));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Binden von Parametern
// ---------------------------------------------------------------------------

fn bind_all_sqlite<'q>(
    mut q: Query<'q, Sqlite, SqliteArguments<'q>>,
    params: impl IntoIterator<Item = Value>,
) -> Query<'q, Sqlite, SqliteArguments<'q>> {
    for p in params {
        q = match p {
            Value::Null | Value::NullOf(_) => q.bind(None::<String>),
            Value::Bool(b) => q.bind(b as i64),
            Value::Int(i) => q.bind(i),
            Value::Float(f) => q.bind(f),
            Value::Text(s) => q.bind(s),
            Value::Blob(b) => q.bind(b),
            // In SQLite exakt im EleLa-Textformat ablegen.
            Value::Date(d) => q.bind(d.format(value::ELELA_DATE_FMT).to_string()),
            Value::DateTime(d) => q.bind(d.format(value::ELELA_DATETIME_FMT).to_string()),
            Value::Json(j) => q.bind(j.to_string()),
        };
    }
    q
}

fn bind_all_pg<'q>(mut q: Query<'q, Postgres, PgArguments>, params: impl IntoIterator<Item = Value>) -> Query<'q, Postgres, PgArguments> {
    use schema::ColKind;
    for p in params {
        q = match p {
            Value::Null => q.bind(None::<String>),
            // Typed NULL: int8/float8/date/timestamp are assignment-compatible with
            // EleLa's integer/numeric/date columns, text is not.
            Value::NullOf(ColKind::Int) => q.bind(None::<i64>),
            // ColKind::Bool only comes from real `boolean` columns
            Value::NullOf(ColKind::Bool) => q.bind(None::<bool>),
            Value::NullOf(ColKind::Float) => q.bind(None::<f64>),
            Value::NullOf(ColKind::Date) => q.bind(None::<chrono::NaiveDate>),
            Value::NullOf(ColKind::DateTime) => q.bind(None::<chrono::NaiveDateTime>),
            Value::NullOf(ColKind::Blob) => q.bind(None::<Vec<u8>>),
            Value::NullOf(ColKind::Json) => q.bind(None::<sqlx::types::Json<serde_json::Value>>),
            Value::NullOf(ColKind::Text) => q.bind(None::<String>),
            Value::Bool(b) => q.bind(b),
            Value::Int(i) => q.bind(i),
            Value::Float(f) => q.bind(f),
            Value::Text(s) => q.bind(s),
            Value::Blob(b) => q.bind(b),
            Value::Date(d) => q.bind(d),
            Value::DateTime(d) => q.bind(d),
            Value::Json(j) => q.bind(sqlx::types::Json(j)),
        };
    }
    q
}

fn bind_all_my<'q>(mut q: Query<'q, MySql, MySqlArguments>, params: impl IntoIterator<Item = Value>) -> Query<'q, MySql, MySqlArguments> {
    for p in params {
        q = match p {
            Value::Null | Value::NullOf(_) => q.bind(None::<String>),
            Value::Bool(b) => q.bind(b as i64),
            Value::Int(i) => q.bind(i),
            Value::Float(f) => q.bind(f),
            Value::Text(s) => q.bind(s),
            Value::Blob(b) => q.bind(b),
            Value::Date(d) => q.bind(d),
            Value::DateTime(d) => q.bind(d),
            Value::Json(j) => q.bind(j.to_string()),
        };
    }
    q
}

// ---------------------------------------------------------------------------
// Dekodieren von Zeilen
// ---------------------------------------------------------------------------

fn decode_sqlite(row: &SqliteRow) -> Row {
    let mut out = Row::with_capacity(row.columns().len());
    for (i, col) in row.columns().iter().enumerate() {
        let name = col.name().to_lowercase();
        let v = match row.try_get_raw(i) {
            Ok(raw) if raw.is_null() => Value::Null,
            Ok(raw) => {
                let t = raw.type_info().name().to_uppercase();
                match t.as_str() {
                    "INTEGER" | "INT" | "BOOLEAN" => row.try_get::<i64, _>(i).map(Value::Int).unwrap_or(Value::Null),
                    "REAL" | "DOUBLE" | "FLOAT" | "NUMERIC" => {
                        row.try_get::<f64, _>(i).map(Value::Float).unwrap_or(Value::Null)
                    }
                    "BLOB" => row.try_get::<Vec<u8>, _>(i).map(Value::Blob).unwrap_or(Value::Null),
                    _ => row
                        .try_get::<String, _>(i)
                        .map(Value::Text)
                        .or_else(|_| row.try_get::<i64, _>(i).map(Value::Int))
                        .or_else(|_| row.try_get::<f64, _>(i).map(Value::Float))
                        .or_else(|_| row.try_get::<Vec<u8>, _>(i).map(Value::Blob))
                        .unwrap_or(Value::Null),
                }
            }
            Err(_) => Value::Null,
        };
        out.insert(name, v);
    }
    out
}

fn decode_pg(row: &PgRow) -> Row {
    let mut out = Row::with_capacity(row.columns().len());
    for (i, col) in row.columns().iter().enumerate() {
        let name = col.name().to_lowercase();
        let t = col.type_info().name().to_uppercase();
        let v = match t.as_str() {
            "INT2" => row.try_get::<Option<i16>, _>(i).ok().flatten().map(|v| Value::Int(v as i64)),
            "INT4" => row.try_get::<Option<i32>, _>(i).ok().flatten().map(|v| Value::Int(v as i64)),
            "INT8" | "OID" => row.try_get::<Option<i64>, _>(i).ok().flatten().map(Value::Int),
            "FLOAT4" => row.try_get::<Option<f32>, _>(i).ok().flatten().map(|v| Value::Float(v as f64)),
            "FLOAT8" => row.try_get::<Option<f64>, _>(i).ok().flatten().map(Value::Float),
            "NUMERIC" => row
                .try_get::<Option<rust_decimal::Decimal>, _>(i)
                .ok()
                .flatten()
                .map(|d| Value::Float(d.to_string().parse().unwrap_or(0.0))),
            "BOOL" => row.try_get::<Option<bool>, _>(i).ok().flatten().map(|b| Value::Int(b as i64)),
            "DATE" => row.try_get::<Option<NaiveDate>, _>(i).ok().flatten().map(Value::Date),
            "TIMESTAMP" => row.try_get::<Option<NaiveDateTime>, _>(i).ok().flatten().map(Value::DateTime),
            "TIMESTAMPTZ" => row
                .try_get::<Option<chrono::DateTime<chrono::Utc>>, _>(i)
                .ok()
                .flatten()
                .map(|d| Value::DateTime(d.with_timezone(&chrono::Local).naive_local())),
            "JSON" | "JSONB" => row
                .try_get::<Option<serde_json::Value>, _>(i)
                .ok()
                .flatten()
                .map(Value::Json),
            "BYTEA" => row.try_get::<Option<Vec<u8>>, _>(i).ok().flatten().map(Value::Blob),
            _ => row.try_get::<Option<String>, _>(i).ok().flatten().map(Value::Text),
        };
        out.insert(name, v.unwrap_or(Value::Null));
    }
    out
}

fn decode_my(row: &MySqlRow) -> Row {
    let mut out = Row::with_capacity(row.columns().len());
    for (i, col) in row.columns().iter().enumerate() {
        let name = col.name().to_lowercase();
        let t = col.type_info().name().to_uppercase();
        let v = if t.contains("INT") || t == "BOOLEAN" || t == "YEAR" {
            row.try_get::<Option<i64>, _>(i)
                .ok()
                .flatten()
                .map(Value::Int)
                .or_else(|| row.try_get::<Option<u64>, _>(i).ok().flatten().map(|v| Value::Int(v as i64)))
                .or_else(|| row.try_get::<Option<i32>, _>(i).ok().flatten().map(|v| Value::Int(v as i64)))
                .or_else(|| row.try_get::<Option<i8>, _>(i).ok().flatten().map(|v| Value::Int(v as i64)))
                .or_else(|| row.try_get::<Option<bool>, _>(i).ok().flatten().map(|v| Value::Int(v as i64)))
        } else if t == "FLOAT" {
            row.try_get::<Option<f32>, _>(i).ok().flatten().map(|v| Value::Float(v as f64))
        } else if t == "DOUBLE" {
            row.try_get::<Option<f64>, _>(i).ok().flatten().map(Value::Float)
        } else if t == "DECIMAL" {
            row.try_get::<Option<rust_decimal::Decimal>, _>(i)
                .ok()
                .flatten()
                .map(|d| Value::Float(d.to_string().parse().unwrap_or(0.0)))
        } else if t == "DATE" {
            row.try_get::<Option<NaiveDate>, _>(i).ok().flatten().map(Value::Date)
        } else if t == "DATETIME" || t == "TIMESTAMP" {
            row.try_get::<Option<NaiveDateTime>, _>(i).ok().flatten().map(Value::DateTime)
        } else if t.contains("BLOB") || t.contains("BINARY") {
            row.try_get::<Option<Vec<u8>>, _>(i).ok().flatten().map(Value::Blob)
        } else if t == "JSON" {
            row.try_get::<Option<serde_json::Value>, _>(i).ok().flatten().map(Value::Json)
        } else {
            row.try_get::<Option<String>, _>(i).ok().flatten().map(Value::Text).or_else(|| {
                row.try_get::<Option<Vec<u8>>, _>(i)
                    .ok()
                    .flatten()
                    .map(|b| Value::Text(String::from_utf8_lossy(&b).into_owned()))
            })
        };
        out.insert(name, v.unwrap_or(Value::Null));
    }
    out
}

/// New, empty EleLa database (reference schema + ElagER triggers) in `dir`, for tests.
#[cfg(test)]
pub async fn test_db(dir: &std::path::Path) -> Db {
    let url = format!("sqlite://{}", dir.join("test.sq3").display());
    let db = Db::connect(ConnectOptions { url, readonly: false, create: true }).await.unwrap();
    db.execute_raw(include_str!("../../reference/elela_v4_schema_sqlite.sql")).await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::install(&db).await.unwrap();
    db
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pg_placeholders() {
        assert_eq!(
            prepare_sql(Backend::Postgres, "SELECT ? , '?' FROM t WHERE a=? AND b=?"),
            "SELECT $1 , '?' FROM t WHERE a=$2 AND b=$3"
        );
        assert_eq!(prepare_sql(Backend::Sqlite, "a=?"), "a=?");
    }

    #[test]
    fn redacts() {
        assert_eq!(redact_url("postgres://u:geheim@h:5432/db"), "postgres://u:***@h:5432/db");
        assert_eq!(
            redact_url("postgres://u@h/db?password=geheim&sslmode=require&SSLPassword=x&sslkey=/k.pem"),
            "postgres://u:***@h/db?password=***&sslmode=require&SSLPassword=***&sslkey=***"
        );
        assert_eq!(redact_url("postgres:///db?host=/run/pg&password=geheim"), "postgres:///db?host=/run/pg&password=***");
        assert_eq!(redact_url("mysql://h/db?ssl-key=/k.pem&pwd=x"), "mysql://h/db?ssl-key=***&pwd=***");
        // an @ in the query is not taken for the credentials
        assert_eq!(redact_url("postgres://h/db?application_name=a@b"), "postgres://h/db?application_name=a@b");
        assert_eq!(redact_url("sqlite:///tmp/a.sq3"), "sqlite:///tmp/a.sq3");
    }
}
