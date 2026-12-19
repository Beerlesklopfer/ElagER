// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Protection of the ElagER extension in the database (the "ORM" part shared by
//! all ElagER installations working on it, possibly on several machines):
//!
//! * **Version check** (at start only): a database whose extension is newer
//!   than this program knows ([`DDL_VERSION`]) is refused with a clear message
//!   – an older ElagER must not work on (or "repair") a newer schema. The
//!   program version that last raised the extension is kept in `elager_meta`
//!   (`elager_version`).
//! * **Upgrade marker**: an ElagER that installs, upgrades or removes the
//!   extension first adds a column `upgrade_v<target>_<host>_<id>_<pid>`
//!   (removal: `uninstall_v…`) to the helper table `elager_temp` (committed at
//!   once, visible to everybody), does its work and drops the column again.
//!   Another ElagER starting meanwhile sees the marker, waits until it is gone
//!   and checks the version again. A marker that stays names host and PID.
//!   `<id>` identifies the PID space (machine id plus PID namespace, see
//!   [`Identity`]); only a marker of the same PID space can be judged an
//!   orphan (its process is gone, or it bears our own name but was not set by
//!   this process – a PID reused after a crash) and is removed automatically.
//!   The transactional lock of [`Db::locked_ddl`] remains as a second layer.

use super::ddl::DDL_VERSION;
use super::{Backend, Db, RowExt};
use anyhow::{bail, Context, Result};
use std::path::Path;
use std::time::{Duration, Instant};

const TABLE: &str = "elager_temp";
const CREATE: &str = "CREATE TABLE IF NOT EXISTS elager_temp (id INTEGER PRIMARY KEY)";

/// Receives "waiting for …" notes (the IPC state of a starting instance).
pub type Notify<'a> = &'a dyn Fn(String);

/// A [`Notify`] that ignores everything.
pub fn quiet(_: String) {}

/// How long a start waits for a foreign upgrade in all (`ELAGER_UPGRADE_WAIT`
/// seconds, default 120).
pub fn max_wait() -> Duration {
    let secs = std::env::var("ELAGER_UPGRADE_WAIT").ok().and_then(|s| s.trim().parse().ok()).unwrap_or(120);
    Duration::from_secs(secs)
}

/// Host name as it may appear in a column name: `[a-z0-9_]`, at most 20 chars.
pub fn host_tag() -> String {
    let h = whoami::fallible::hostname().unwrap_or_else(|_| "unbekannt".into()).to_lowercase();
    let t: String = h.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(20).collect();
    if t.is_empty() {
        "unbekannt".into()
    } else {
        t
    }
}

/// The first 8 characters, if they are hex digits.
fn hex8(s: &str) -> Option<String> {
    let h = s.trim().get(..8)?;
    h.chars().all(|c| c.is_ascii_hexdigit()).then(|| h.to_ascii_lowercase())
}

/// Machine id (8 hex chars) from the first readable of `system` files
/// (`/etc/machine-id`), else a random id kept as `machine-id` in `state_dir`
/// (created on first use; per OS user). None if neither works (e.g. the folder
/// is not writable) – then no marker is ever judged an orphan.
pub fn machine_id_in(system: &[&Path], state_dir: &Path) -> Option<String> {
    for f in system {
        if let Some(h) = std::fs::read_to_string(f).ok().as_deref().and_then(hex8) {
            return Some(h);
        }
    }
    let f = state_dir.join("machine-id");
    if let Some(h) = std::fs::read_to_string(&f).ok().as_deref().and_then(hex8) {
        return Some(h);
    }
    let new = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
    std::fs::create_dir_all(state_dir).ok()?;
    // create_new: two first starts at once agree on the file's id
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&f) {
        Ok(mut file) => {
            std::io::Write::write_all(&mut file, format!("{new}\n").as_bytes()).ok()?;
            Some(new)
        }
        Err(_) => std::fs::read_to_string(&f).ok().as_deref().and_then(hex8),
    }
}

/// Inode of a PID namespace link (`pid:[4026531836]`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_pid_ns(link: &str) -> Option<u64> {
    link.trim().strip_prefix("pid:[")?.strip_suffix(']')?.parse().ok()
}

/// PID namespace of this process (Linux); None where unknown.
fn pid_namespace() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link("/proc/self/ns/pid").ok().as_deref().and_then(|l| l.to_str()).and_then(parse_pid_ns)
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Who sets a marker: the id names the PID space (machine and PID namespace),
/// in which a marker's PID means something.
#[derive(Debug, Clone, PartialEq)]
pub struct Identity {
    /// 8 hex chars in the marker name.
    pub id: String,
    /// May markers bearing this id be judged orphans? Only if both machine id
    /// and PID namespace are known; otherwise the id is random and nothing is
    /// ever removed automatically (other starters only wait).
    pub judge: bool,
}

/// Forms the [`Identity`] from machine id and PID namespace inode.
pub fn compose_identity(machine: Option<&str>, pid_ns: Option<u64>) -> Identity {
    match (machine, pid_ns) {
        (Some(m), Some(ns)) => {
            let h = crate::instance::fnv1a64(format!("{m}:{ns}").as_bytes());
            Identity { id: format!("{:08x}", (h ^ (h >> 32)) as u32), judge: true }
        }
        _ => Identity { id: uuid::Uuid::new_v4().simple().to_string()[..8].to_string(), judge: false },
    }
}

/// Identity of this process (computed once).
fn identity() -> &'static Identity {
    static ID: std::sync::OnceLock<Identity> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let ns = pid_namespace();
        let machine = ns.and_then(|_| {
            let system = [Path::new("/etc/machine-id"), Path::new("/var/lib/dbus/machine-id")];
            machine_id_in(&system, &crate::instance::state_dir())
        });
        compose_identity(machine.as_deref(), ns)
    })
}

/// Marker columns this process has set and not yet dropped.
static SET_BY_ME: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn set_by_me(column: &str) -> bool {
    SET_BY_ME.lock().unwrap().iter().any(|c| c.eq_ignore_ascii_case(column))
}

/// What a marker announces.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Op {
    /// Installation or upgrade to the target version.
    Upgrade,
    /// Removal of the extension.
    Uninstall,
}

impl Op {
    fn prefix(self) -> &'static str {
        match self {
            Op::Upgrade => "upgrade_v",
            Op::Uninstall => "uninstall_v",
        }
    }
}

/// A marker column, parsed from its name.
#[derive(Debug, PartialEq)]
pub struct Marker {
    pub column: String,
    pub op: Op,
    pub target: i64,
    pub host: String,
    /// [`Identity::id`] of the setter (None: marker of an older ElagER).
    pub id: Option<String>,
    pub pid: u32,
}

impl Marker {
    fn named(op: Op, target: i64, host: &str, id: &str, pid: u32) -> Marker {
        Marker { column: format!("{}{target}_{host}_{id}_{pid}", op.prefix()), op, target, host: host.into(), id: Some(id.into()), pid }
    }

    fn own(op: Op, target: i64) -> Marker {
        Marker::named(op, target, &host_tag(), &identity().id, std::process::id())
    }

    /// `<op>_v<target>_<host>_<id>_<pid>`; the host may itself contain `_`.
    pub fn parse(column: &str) -> Option<Marker> {
        let lower = column.to_ascii_lowercase();
        let (op, rest) = [Op::Upgrade, Op::Uninstall].into_iter().find_map(|op| lower.strip_prefix(op.prefix()).map(|r| (op, r)))?;
        let (target, rest) = rest.split_once('_')?;
        let (rest, pid) = rest.rsplit_once('_')?;
        let (host, id) = match rest.rsplit_once('_') {
            Some((h, m)) if !h.is_empty() && m.len() == 8 && m.chars().all(|c| c.is_ascii_hexdigit()) => (h.to_string(), Some(m.to_string())),
            _ => (rest.to_string(), None),
        };
        if host.is_empty() {
            return None;
        }
        Some(Marker { column: column.to_string(), op, target: target.parse().ok()?, host, id, pid: pid.parse().ok()? })
    }

    /// Set in our PID space (same id and host)?
    fn same_pid_space(&self) -> bool {
        let Some(id) = &self.id else { return false };
        *id == identity().id && self.host == host_tag()
    }

    /// Ours, set by this very process and still needed.
    fn active_own(&self) -> bool {
        self.same_pid_space() && self.pid == std::process::id() && set_by_me(&self.column)
    }

    /// Left behind in our PID space: its process is gone, or it bears this
    /// process's name without having been set by it (PID reused after a crash,
    /// e.g. PID 1 in a restarted container). Never for a random identity.
    fn orphan(&self) -> bool {
        if self.id.is_none() || !identity().judge || !self.same_pid_space() {
            return false;
        }
        if self.pid == std::process::id() {
            !set_by_me(&self.column)
        } else {
            cfg!(unix) && !crate::daemon::alive(self.pid)
        }
    }

    /// "Upgrade der ElagER-Erweiterung auf v2 (Rechner pc, PID 12)"
    pub fn describe(&self) -> String {
        let what = match self.op {
            Op::Upgrade => format!("Upgrade der ElagER-Erweiterung auf v{}", self.target),
            Op::Uninstall => "Entfernen der ElagER-Erweiterung".to_string(),
        };
        format!("{what} (Rechner {}, PID {})", self.host, self.pid)
    }
}

/// Does `elager_temp` exist? Asked the database, not the schema cache (another
/// process may just have created it).
async fn table_exists(db: &Db) -> Result<bool> {
    let sql = match db.backend {
        Backend::Sqlite => format!("SELECT name AS t FROM sqlite_master WHERE type = 'table' AND name = '{TABLE}'"),
        Backend::Postgres => format!("SELECT to_regclass('{TABLE}')::text AS t"),
        Backend::MySql => format!("SELECT TABLE_NAME AS t FROM information_schema.TABLES WHERE TABLE_NAME = '{TABLE}' AND TABLE_SCHEMA = DATABASE()"),
    };
    let rows = db.query(&sql, &[]).await.context("Tabelle elager_temp nicht prüfbar")?;
    Ok(rows.iter().any(|r| r.text("t").is_some()))
}

/// Columns of `elager_temp`; `only_markers`: all but `id`.
fn columns_sql(backend: Backend, only_markers: bool) -> String {
    let (col, extra) = match backend {
        Backend::Sqlite => ("name", " AND name <> 'id'"),
        Backend::Postgres => ("column_name", " AND column_name <> 'id'"),
        Backend::MySql => ("COLUMN_NAME", " AND COLUMN_NAME <> 'id'"),
    };
    let extra = if only_markers { extra } else { "" };
    match backend {
        Backend::Sqlite => format!("SELECT {col} AS col FROM pragma_table_info('{TABLE}') WHERE 1 = 1{extra}"),
        Backend::Postgres => format!(
            "SELECT {col}::text AS col FROM information_schema.columns WHERE table_name = '{TABLE}' AND table_schema = current_schema(){extra}"
        ),
        Backend::MySql => format!("SELECT {col} AS col FROM information_schema.COLUMNS WHERE TABLE_NAME = '{TABLE}' AND TABLE_SCHEMA = DATABASE(){extra}"),
    }
}

/// All columns of `elager_temp` (empty without the table).
async fn columns(db: &Db) -> Result<Vec<String>> {
    if !table_exists(db).await? {
        return Ok(Vec::new());
    }
    let rows = db.query(&columns_sql(db.backend, false), &[]).await.context("Upgrade-Marker nicht lesbar")?;
    Ok(rows.iter().filter_map(|r| r.text("col")).collect())
}

async fn markers(db: &Db) -> Result<Vec<Marker>> {
    Ok(columns(db).await?.iter().filter_map(|c| Marker::parse(c)).collect())
}

/// Creates the marker table; another starter doing the same at this moment
/// is fine (PostgreSQL may then report 23505/42P07 although `IF NOT EXISTS`).
async fn create_table(db: &Db) -> Result<()> {
    match db.execute_bounded(CREATE).await {
        Ok(()) => Ok(()),
        Err(e) if table_exists(db).await.unwrap_or(false) => {
            tracing::debug!("{TABLE} gleichzeitig von einem anderen ElagER angelegt: {e:#}");
            Ok(())
        }
        Err(e) => Err(e).context("Tabelle elager_temp nicht anlegbar"),
    }
}

/// Drops a marker column. A column already gone (another starter removed the
/// same orphan) counts as success.
async fn drop_column(db: &Db, column: &str) -> Result<()> {
    let sql = match db.backend {
        Backend::Postgres => format!("ALTER TABLE {TABLE} DROP COLUMN IF EXISTS {column}"),
        _ => format!("ALTER TABLE {TABLE} DROP COLUMN {column}"),
    };
    let Err(mut e) = db.execute_bounded(&sql).await else { return Ok(()) };
    let present = |cols: Vec<String>| cols.iter().any(|c| c.eq_ignore_ascii_case(column));
    if !present(columns(db).await?) {
        return Ok(());
    }
    // SQLite: the pooled connection may still hold the schema from before
    // another process added this column ("no such column" although it is
    // there) – re-read the schema and try exactly once more
    if db.backend == Backend::Sqlite && format!("{e:#}").contains("no such column") {
        match db.execute_fresh_schema(&sql).await {
            Ok(()) => return Ok(()),
            Err(again) if !present(columns(db).await?) => {
                tracing::debug!("Upgrade-Marker {TABLE}.{column} inzwischen von anderer Seite entfernt: {again:#}");
                return Ok(());
            }
            Err(again) => e = again,
        }
    }
    if db.backend == Backend::Sqlite {
        // sqlx brings its own SQLite (≥ 3.35); only an unusual build lacks DROP COLUMN
        let v = db.scalar("SELECT sqlite_version() AS v", &[]).await.ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        let mut parts = v.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        if (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) < (3, 35) {
            bail!(
                "SQLite {v} kennt kein ALTER TABLE … DROP COLUMN (erst ab 3.35): Upgrade-Marker {TABLE}.{column} bitte von Hand \
                 entfernen (Tabelle {TABLE} löschen, solange kein ElagER sie benutzt)"
            );
        }
    }
    Err(e).with_context(|| format!("Upgrade-Marker {TABLE}.{column} nicht entfernbar"))
}

/// PostgreSQL keeps dropped columns until the table is rewritten, and a table
/// has at most 1600 columns: re-create `elager_temp` once it has seen many
/// markers – only while none is set (checked under the lock).
async fn compact(db: &Db) -> Result<()> {
    if db.backend != Backend::Postgres {
        return Ok(());
    }
    let n = db.scalar(&format!("SELECT max(attnum)::bigint AS n FROM pg_attribute WHERE attrelid = to_regclass('{TABLE}')"), &[]).await?;
    if n.as_i64().unwrap_or(0) <= 1000 {
        return Ok(());
    }
    let pre = [format!("LOCK TABLE {TABLE} IN ACCESS EXCLUSIVE MODE")];
    let renew = [format!("DROP TABLE {TABLE}"), CREATE.to_string()];
    if db.locked_unless(&pre, &columns_sql(db.backend, true), &renew).await.context("elager_temp nicht neu anlegbar")? {
        tracing::info!("Tabelle {TABLE} neu angelegt (viele gelöschte Marker-Spalten)");
    }
    Ok(())
}

/// Removes an orphan of this PID space (read-only: only reports it).
async fn clear_orphan(db: &Db, m: &Marker, reported: &mut Vec<String>) -> Result<()> {
    if db.readonly {
        if !reported.contains(&m.column) {
            tracing::warn!(
                "Verwaister Upgrade-Marker {TABLE}.{} dieses Rechners (PID {}) – mit --readonly nicht entfernt",
                m.column,
                m.pid
            );
            reported.push(m.column.clone());
        }
        return Ok(());
    }
    drop_column(db, &m.column).await?;
    let why = if m.pid == std::process::id() { "PID inzwischen neu vergeben" } else { "Prozess läuft nicht mehr" };
    tracing::warn!("Verwaisten Upgrade-Marker {TABLE}.{} dieses Rechners entfernt (PID {}, {why})", m.column, m.pid);
    Ok(())
}

/// Waits until no foreign marker is left (removing orphans of this PID
/// space), then re-reads the schema. Fails at `deadline` naming the marker.
async fn wait_for_markers(db: &Db, notify: Notify<'_>, deadline: Instant) -> Result<()> {
    let mut said: Option<Instant> = None;
    let mut reported = Vec::new();
    loop {
        let mut pending = Vec::new();
        for m in markers(db).await? {
            if m.orphan() {
                clear_orphan(db, &m, &mut reported).await?;
            } else if !m.active_own() {
                pending.push(m);
            }
        }
        let Some(m) = pending.first() else {
            db.reload_schema().await?;
            return Ok(());
        };
        if Instant::now() >= deadline {
            // lasting: a new start would wait and fail the same way
            return Err(crate::daemon::Lasting::unusable(format!(
                "{} ist nach {} s Wartezeit nicht abgeschlossen (Markerspalte {TABLE}.{}). Läuft dort kein ElagER mehr, ist der \
                 Vorgang abgebrochen: die Spalte von Hand entfernen (ALTER TABLE {TABLE} DROP COLUMN {}) und ElagER neu starten.",
                m.describe(),
                max_wait().as_secs(),
                m.column,
                m.column
            )));
        }
        if said.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            tracing::info!("Warte auf das laufende {} …", m.describe());
            notify(format!("warte auf Upgrade-Marker ({}) …", m.describe()));
            said = Some(Instant::now());
        }
        tokio::time::sleep(Duration::from_millis(500).min(deadline.saturating_duration_since(Instant::now()))).await;
    }
}

/// Program version that last raised the extension (if recorded).
async fn last_program(db: &Db) -> Option<String> {
    db.query("SELECT txt FROM elager_meta WHERE name = 'elager_version'", &[]).await.ok()?.first()?.text("txt")
}

/// Refuses a database whose extension is newer than this program knows.
pub async fn check_version(db: &Db) -> Result<()> {
    let Some(v) = db.schema().await.elager_ddl_version else { return Ok(()) };
    if v > DDL_VERSION {
        let by = last_program(db).await.map(|p| format!(" (zuletzt aktualisiert von ElagER {p})")).unwrap_or_default();
        return Err(crate::daemon::Lasting::unusable(format!(
            "Die Datenbank hat ElagER-Schema v{v}{by}, diese ElagER-Version ({}) kennt nur bis v{DDL_VERSION} – bitte ElagER aktualisieren.",
            env!("CARGO_PKG_VERSION")
        )));
    }
    Ok(())
}

/// Start check of every process that works on the database: wait for a
/// running upgrade elsewhere (at most [`max_wait`]), then refuse a too new
/// extension.
pub async fn check(db: &Db, notify: Notify<'_>) -> Result<()> {
    // tests only: a marker with this process's name it did not set (as left
    // by a crashed predecessor with the same PID)
    #[cfg(debug_assertions)]
    if std::env::var_os("ELAGER_TEST_PRESET_OWN_MARKER").is_some() && !db.readonly {
        create_table(db).await?;
        db.execute_bounded(&format!("ALTER TABLE {TABLE} ADD COLUMN {} INTEGER", Marker::own(Op::Upgrade, DDL_VERSION).column)).await?;
    }
    wait_for_markers(db, notify, Instant::now() + max_wait()).await?;
    check_version(db).await
}

/// A random pause of 300–1000 ms (concurrent starters must not meet again).
fn jitter() -> Duration {
    Duration::from_millis(300 + (uuid::Uuid::new_v4().as_u128() % 700) as u64)
}

/// Runs `work` (install, upgrade, uninstall of the extension) under a marker.
/// Only one ElagER at a time gets to set its marker: if another one shows up
/// right after ours, ours is taken back and we wait. Waiting and backing off
/// take at most [`max_wait`] in all.
pub async fn with_marker<T, F, Fut>(db: &Db, op: Op, target: i64, notify: Notify<'_>, work: F) -> Result<T>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    if db.readonly {
        bail!("Datenbank ist schreibgeschützt geöffnet");
    }
    let own = Marker::own(op, target);
    let deadline = Instant::now() + max_wait();
    loop {
        // also removes a marker with our name we did not set (reused PID)
        wait_for_markers(db, notify, deadline).await?;
        check_version(db).await?;
        create_table(db).await?;
        // a separate, auto-committed statement: visible to everybody at once
        if let Err(e) = db.execute_bounded(&format!("ALTER TABLE {TABLE} ADD COLUMN {} INTEGER", own.column)).await {
            if !table_exists(db).await? && Instant::now() < deadline {
                continue; // re-created by another starter (compact) meanwhile
            }
            return Err(e).context("Upgrade-Marker nicht anlegbar");
        }
        SET_BY_ME.lock().unwrap().push(own.column.clone());
        let others: Vec<Marker> = markers(db).await?.into_iter().filter(|m| m.column != own.column && !m.orphan()).collect();
        let Some(other) = others.first() else { break };
        // somebody else started at the same moment: back off, try again
        drop_column(db, &own.column).await?;
        SET_BY_ME.lock().unwrap().retain(|c| c != &own.column);
        if Instant::now() >= deadline {
            bail!("{} läuft gleichzeitig – nach {} s aufgegeben, bitte später erneut versuchen.", other.describe(), max_wait().as_secs());
        }
        tokio::time::sleep(jitter().min(deadline.saturating_duration_since(Instant::now()))).await;
    }
    db.reload_schema().await?;
    tracing::info!("Upgrade-Marker {TABLE}.{} gesetzt", own.column);
    // tests only: hold the marker a while, so concurrent starters meet it
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("ELAGER_TEST_MARKER_HOLD_MS").ok().and_then(|v| v.parse().ok()) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
    // tests only: hold the marker while this file exists (at most 60 s), so a
    // test releases it once the concurrent starter has been seen waiting –
    // a fixed hold races with a slow start of the other process
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("ELAGER_TEST_MARKER_HOLD_WHILE") {
        let until = Instant::now() + Duration::from_secs(60);
        while std::path::Path::new(&path).exists() && Instant::now() < until {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    let res = work().await;
    let dropped = drop_column(db, &own.column).await;
    if dropped.is_ok() {
        SET_BY_ME.lock().unwrap().retain(|c| c != &own.column);
    }
    db.reload_schema().await?;
    let v = res?;
    dropped?;
    tracing::info!("Upgrade-Marker {TABLE}.{} entfernt", own.column);
    if let Err(e) = compact(db).await {
        tracing::warn!("{e:#}");
    }
    Ok(v)
}

/// After `db uninstall --purge`: removes `elager_temp` too, unless a marker
/// is set – checked under the DDL lock in the same transaction (PostgreSQL
/// also locks the table; MySQL/MariaDB only serializes ElagER processes).
pub async fn drop_table_if_unused(db: &Db) -> Result<bool> {
    if !table_exists(db).await? {
        return Ok(true);
    }
    let pre: Vec<String> = match db.backend {
        Backend::Postgres => vec![format!("LOCK TABLE {TABLE} IN ACCESS EXCLUSIVE MODE")],
        _ => Vec::new(),
    };
    let dropped = db.locked_unless(&pre, &columns_sql(db.backend, true), &[format!("DROP TABLE {TABLE}")]).await?;
    db.reload_schema().await?;
    Ok(dropped)
}

/// Records which program version raised the extension.
pub async fn record_program(db: &Db) -> Result<()> {
    let ver = env!("CARGO_PKG_VERSION");
    let head = format!("INSERT INTO elager_meta (name, val, txt) VALUES ('elager_version', {DDL_VERSION}, '{ver}')");
    let sql = match db.backend {
        Backend::Sqlite => format!("{head} ON CONFLICT(name) DO UPDATE SET val = excluded.val, txt = excluded.txt"),
        Backend::Postgres => format!("{head} ON CONFLICT (name) DO UPDATE SET val = EXCLUDED.val, txt = EXCLUDED.txt"),
        Backend::MySql => format!("{head} ON DUPLICATE KEY UPDATE val = VALUES(val), txt = VALUES(txt)"),
    };
    db.execute_raw(&sql).await
}

/// Upgrade at start (GUI server): raises an older extension under a marker.
/// Returns the previous version if it upgraded.
/// Upper bound for the extension DDL itself (not the wait for other markers).
const UPGRADE_TIMEOUT: Duration = Duration::from_secs(60);

pub async fn upgrade(db: &Db, notify: Notify<'_>) -> Result<Option<i64>> {
    let needs = |v: Option<i64>| v.is_some_and(|v| v < DDL_VERSION);
    if db.readonly || !needs(db.schema().await.elager_ddl_version) {
        return Ok(None);
    }
    with_marker(db, Op::Upgrade, DDL_VERSION, notify, || async {
        // somebody else may have done it while we waited
        if !needs(db.schema().await.elager_ddl_version) {
            tracing::info!("ElagER-Erweiterung wurde inzwischen von einem anderen ElagER aktualisiert");
            return Ok(None);
        }
        // bounded: the DDL transaction rolls back when dropped (MySQL: the detached
        // connection closes), with_marker then removes the marker as usual
        let r = tokio::time::timeout(UPGRADE_TIMEOUT, super::ddl::upgrade(db))
            .await
            .map_err(|_| anyhow::anyhow!("Aktualisierung nach {} s abgebrochen, nächster Versuch beim nächsten Start", UPGRADE_TIMEOUT.as_secs()))??;
        if r.is_some() {
            record_program(db).await?;
        }
        Ok(r)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    // These tests never call `identity()`: it would create the machine-id
    // file in the real state dir.

    #[test]
    fn marker_names() {
        let m = Marker::parse("upgrade_v2_pc_werkstatt_0a1b2c3d_4711").unwrap();
        assert_eq!((m.op, m.target, m.host.as_str(), m.id.as_deref(), m.pid), (Op::Upgrade, 2, "pc_werkstatt", Some("0a1b2c3d"), 4711));
        let m = Marker::parse("uninstall_v0_host_deadbeef_1").unwrap();
        assert_eq!((m.op, m.host.as_str()), (Op::Uninstall, "host"));
        // older form without id: never an orphan (decided before the identity is asked)
        let m = Marker::parse("UPGRADE_V3_host_1").unwrap();
        assert_eq!((m.host.as_str(), m.id.as_deref()), ("host", None));
        assert!(!m.orphan());
        assert!(Marker::parse("id").is_none());
        assert!(Marker::parse("upgrade_vx_host_1").is_none());
        let named = Marker::named(Op::Upgrade, 2, "pc", "0123abcd", 99);
        assert_eq!(Marker::parse(&named.column), Some(named));
        assert!(host_tag().chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        // PostgreSQL identifiers: at most 63 bytes, also with the longest PID
        let longest = Marker::named(Op::Uninstall, 999, &"h".repeat(20), "ffffffff", u32::MAX).column;
        assert!(longest.len() <= 63, "{longest}");
    }

    #[test]
    fn identity_from_machine_and_pid_namespace() {
        assert_eq!(parse_pid_ns("pid:[4026531836]"), Some(4026531836));
        assert_eq!(parse_pid_ns("net:[1]"), None);
        let a = compose_identity(Some("0a1b2c3d"), Some(4026531836));
        assert!(a.judge && a.id.len() == 8 && a.id.chars().all(|c| c.is_ascii_hexdigit()));
        // stable for the same space, different in another PID namespace or on another machine
        assert_eq!(a, compose_identity(Some("0a1b2c3d"), Some(4026531836)));
        assert_ne!(a.id, compose_identity(Some("0a1b2c3d"), Some(4026533928)).id);
        assert_ne!(a.id, compose_identity(Some("ffffffff"), Some(4026531836)).id);
        // namespace or machine unknown: random, never judged
        let b = compose_identity(Some("0a1b2c3d"), None);
        assert!(!b.judge && b.id.len() == 8);
        assert!(!compose_identity(None, Some(1)).judge);
    }

    #[test]
    fn machine_id_sources() {
        let dir = tempfile::tempdir().unwrap();
        let sys = dir.path().join("machine-id-system");
        // hex8: the first 8 characters must be hex
        std::fs::write(&sys, "0A1B2C3D4e5f\n").unwrap();
        assert_eq!(machine_id_in(&[&sys], &dir.path().join("state")).as_deref(), Some("0a1b2c3d"));
        std::fs::write(&sys, "xyz12345678\n").unwrap();
        let state = dir.path().join("state");
        let first = machine_id_in(&[&sys], &state).expect("Ersatz-ID");
        assert_eq!(std::fs::read_to_string(state.join("machine-id")).unwrap().trim(), first);
        assert_eq!(machine_id_in(&[&sys], &state), Some(first));
        // state dir not writable: None (no orphans are judged then)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro = dir.path().join("ro");
            std::fs::create_dir(&ro).unwrap();
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o500)).unwrap();
            let none = machine_id_in(&[], &ro.join("state"));
            std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(none, None);
        }
    }

    /// Two processes on one SQLite file: the other one adds a marker column
    /// after this process's connections have read the schema. Dropping it must
    /// not fail with "no such column" on a stale connection schema (seen in CI:
    /// the loser of two concurrent starts could not back off and started
    /// without waiting).
    #[tokio::test]
    async fn sqlite_drops_a_column_added_by_another_process() {
        use crate::db::ConnectOptions;
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", dir.path().join("g.sq3").display());
        let me = Db::connect(ConnectOptions { url: url.clone(), readonly: false, create: true }).await.unwrap();
        let other = Db::connect(ConnectOptions { url, readonly: false, create: false }).await.unwrap();
        create_table(&me).await.unwrap();
        for round in 0..3 {
            let col = format!("upgrade_v9_pc_0a1b2c3d_{round}");
            // warm every pooled connection of `me` with the current schema
            let sql = format!("SELECT * FROM {TABLE}");
            let q = || me.query(&sql, &[]);
            let (a, b, c, d) = tokio::join!(q(), q(), q(), q());
            for r in [a, b, c, d] {
                r.unwrap();
            }
            other.execute_bounded(&format!("ALTER TABLE {TABLE} ADD COLUMN {col} INTEGER")).await.unwrap();
            drop_column(&me, &col).await.unwrap();
            assert!(!columns(&other).await.unwrap().contains(&col), "round {round}");
        }
    }
}
