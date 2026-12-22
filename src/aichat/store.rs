// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Chat history of the camera AI chat: the conversations are kept on the
//! server in an OWN SQLite file, never in the EleLa database, so a reload (F5)
//! or another workstation shows them again.
//!
//! * File: `[KI] ChatDatei` (relative to the elager.ini), else
//!   `$CACHE_DIRECTORY/chat.sqlite` (systemd `CacheDirectory=elager` of the
//!   server service: `/var/cache/elager/chat.sqlite`), else `chat.sqlite` in
//!   ElagER's per-user cache folder. A path with `..`, inside a served folder
//!   (DocRoot, Handbuch, project root; symlinks resolved, checked again after
//!   the folder is created) or the EleLa database file itself is refused. Read
//!   once when the file is opened (a change needs a restart).
//! * One process per file: it is opened with SQLite's exclusive locking mode
//!   and kept open; a second ElagER on the same file gets no history (its chat
//!   still works).
//! * Owner: the logged-in user (`user:<name>`, lower case) on every
//!   workstation; without a login one fixed owner per kind of access
//!   (`@local` this computer, `@token` the bearer token, `@open` an open
//!   network server). The header `X-ElageR-User` does not count: anybody can
//!   send it.
//! * Kept: role, text, tool steps, the cards with their state ('' proposed,
//!   `stored` executed, `discarded`), model, notices – never pictures:
//!   messages are rebuilt from a list of known fields and every text that is a
//!   data or blob URL is dropped.
//! * Also in the file: the Claude cost rows (`aichat::costs`, table
//!   `claude_cost`, kept 400 days).
//! * Retention: `[KI] ChatTage` days (default 30) since the last change; the
//!   server purges older conversations at start and once a day. At most
//!   [`MAX_CONVERSATIONS`] per owner (a new one drops the oldest beyond), and
//!   no save once the file holds more than [`MAX_FILE_BYTES`].
//! * `updated` is the conversation's version too: every save raises it by at
//!   least one, and a save naming another `updated` than the stored one is
//!   refused ([`ConversationChanged`], 409) – the tab reloads and merges.
//! * Cards run once: every proposed card has a server-issued `card_id`; the
//!   store-in and transfer endpoints claim it in `executed_card` (owner +
//!   card id) before booking, so a second run (other tab, another workstation,
//!   a lost save) is refused with [`CardExecuted`] (409). A failed booking
//!   frees the claim again. Saved and loaded conversations show such cards as
//!   executed whatever the tab sent.

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Map, Value as J};
use sqlx::sqlite::{SqliteConnectOptions, SqliteLockingMode, SqlitePool, SqlitePoolOptions};
use sqlx::Row as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::settings::ElagerIni;

/// Key of the chat file in [KI] (never set from the browser behind the proxy).
pub const KEY_FILE: &str = "ChatDatei";
/// File name in the cache folder.
pub const FILE_NAME: &str = "chat.sqlite";
/// Days a conversation is kept after its last change: default and range.
pub const DEFAULT_DAYS: i64 = 30;
pub const MAX_DAYS: i64 = 3650;
/// Messages kept per conversation (the oldest go first).
pub const MAX_MESSAGES: usize = 400;
/// Characters kept of one message text.
pub const MAX_CONTENT: usize = 20_000;
/// Largest stored extra data (steps, cards) of one message, as JSON.
pub const MAX_EXTRA: usize = 64 * 1024;
/// Conversations listed.
const MAX_LIST: i64 = 100;
/// Conversations kept per owner (the oldest beyond go when a new one is made).
pub const MAX_CONVERSATIONS: i64 = 200;
/// Size of the chat file (used pages) above which nothing more is saved.
pub const MAX_FILE_BYTES: i64 = 200 * 1024 * 1024;
/// How often the server purges old conversations.
pub const PURGE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// One conversation in the list.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Summary {
    pub id: i64,
    pub title: String,
    /// Unix seconds.
    pub created: i64,
    pub updated: i64,
    pub messages: i64,
}

/// One conversation with its messages (as the chat column shows them).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Conversation {
    #[serde(flatten)]
    pub summary: Summary,
    pub messages: Vec<J>,
}

/// The owner of the conversations of a request (see the module text).
pub fn owner(access: &crate::api::Access) -> String {
    match access {
        crate::api::Access::Session(u) => format!("user:{}", u.name.trim().to_lowercase()),
        a => format!("@{}", a.via()),
    }
}

/// Retention in days (`[KI] ChatTage`, 1 … 3650, default 30).
pub fn days(ini: &ElagerIni) -> i64 {
    ini.get("KI", "ChatTage").and_then(|v| v.trim().parse::<i64>().ok()).map(|d| d.clamp(1, MAX_DAYS)).unwrap_or(DEFAULT_DAYS)
}

/// The chat file: `[KI] ChatDatei`, else the service's cache folder, else the user's.
pub fn path(ini: &ElagerIni) -> PathBuf {
    match ini.get("KI", "ChatDatei").map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        Some(p) => {
            let p = PathBuf::from(p);
            if p.is_relative() {
                ini.path.parent().map(|d| d.join(&p)).unwrap_or(p)
            } else {
                p
            }
        }
        None => default_path(std::env::var_os("CACHE_DIRECTORY").as_deref()),
    }
}

/// `chat.sqlite` in systemd's cache folder (first of `CACHE_DIRECTORY`), else in ElagER's cache folder.
fn default_path(cache_directory: Option<&std::ffi::OsStr>) -> PathBuf {
    // systemd only (a Windows path has a colon of its own)
    let systemd = cache_directory.filter(|_| cfg!(unix)).map(|v| v.to_string_lossy().split(':').next().unwrap_or("").to_string()).filter(|v| !v.is_empty()).map(PathBuf::from);
    systemd.unwrap_or_else(crate::kicadprog::cache_dir).join(FILE_NAME)
}

/// `p` with symlinks resolved as far as it exists: the nearest existing
/// ancestor canonicalized, the rest appended. None: `p` has a `..` component.
fn resolved(p: &Path) -> Option<PathBuf> {
    if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return None;
    }
    let mut base = p.to_path_buf();
    let mut rest = Vec::new();
    loop {
        if let Ok(c) = std::fs::canonicalize(&base) {
            return Some(rest.iter().rev().fold(c, |acc: PathBuf, n: &std::ffi::OsString| acc.join(n)));
        }
        match (base.file_name().map(|n| n.to_os_string()), base.parent().map(Path::to_path_buf)) {
            (Some(n), Some(parent)) => {
                rest.push(n);
                base = if parent.as_os_str().is_empty() { PathBuf::from(".") } else { parent };
            }
            _ => return Some(p.to_path_buf()),
        }
    }
}

/// Why `p` may not be the chat file, None: it may. Refused: a `..` in the
/// path, a place inside a folder ElagER serves (DocRoot, Handbuch, project
/// root – all canonicalized, symlinks resolved) and the EleLa database file
/// (`db_file`, with its journal files).
fn forbidden(files: &crate::files::FileAccess, db_file: Option<&Path>, p: &Path) -> Option<String> {
    let Some(file) = resolved(p) else {
        return Some(format!("Chatverlauf: {} enthält „..“ – [KI] ChatDatei ohne „..“ angeben", p.display()));
    };
    let canon = |x: &Path| resolved(x).unwrap_or_else(|| x.to_path_buf());
    if files.roots.iter().chain(files.handbuch.iter()).chain(files.project_root.iter()).map(|r| canon(r)).any(|r| file.starts_with(&r)) {
        return Some(format!("Chatverlauf: {} liegt in einem freigegebenen Ordner (DocRoot) – [KI] ChatDatei woandershin legen", p.display()));
    }
    if let Some(db) = db_file.map(canon) {
        let same = |suffix: &str| {
            let mut s = db.clone().into_os_string();
            s.push(suffix);
            PathBuf::from(s) == file
        };
        if ["", "-journal", "-wal", "-shm"].into_iter().any(same) {
            return Some(format!("Chatverlauf: {} ist die EleLa-Datenbank – [KI] ChatDatei auf eine eigene Datei setzen", p.display()));
        }
    }
    None
}

/// The chat history of this server (opened on first use, then kept open).
#[derive(Default)]
pub struct ChatStore {
    pool: tokio::sync::Mutex<Slot>,
}

#[derive(Default)]
struct Slot {
    pool: Option<SqlitePool>,
    /// the last failed opening: not tried again before [`RETRY_OPEN`] (a file locked
    /// by another ElagER would make every request wait for the busy timeout)
    failed: Option<(std::time::Instant, String)>,
}

/// How long a failed opening is not tried again.
const RETRY_OPEN: Duration = Duration::from_secs(60);

impl ChatStore {
    /// The open file, opened now if needed.
    pub(crate) async fn pool(&self, st: &crate::api::AppState) -> Result<SqlitePool> {
        let mut g = self.pool.lock().await;
        if let Some(p) = g.pool.as_ref() {
            return Ok(p.clone());
        }
        if let Some((at, e)) = &g.failed {
            if at.elapsed() < RETRY_OPEN {
                bail!("{e}");
            }
        }
        let r = async {
            let ini = ElagerIni::load(st.elager_ini.clone())?;
            let file = path(&ini);
            let db_file = crate::instance::sqlite_file(&st.db.display_url);
            if let Some(e) = forbidden(&st.files, db_file.as_deref(), &file) {
                bail!("{e}");
            }
            create_dir(&file)?;
            // again with the folder there: a symlink on the way is resolved now
            if let Some(e) = forbidden(&st.files, db_file.as_deref(), &file) {
                bail!("{e}");
            }
            let p = open(&file).await.with_context(|| format!("Chatverlauf {} nicht nutzbar (von einem anderen ElagER geöffnet?)", file.display()))?;
            tracing::info!("Chatverlauf der KI in {}", file.display());
            Ok(p)
        }
        .await;
        match r {
            Ok(p) => {
                g.pool = Some(p.clone());
                g.failed = None;
                Ok(p)
            }
            Err(e) => {
                g.failed = Some((std::time::Instant::now(), format!("{e:#}")));
                Err(e)
            }
        }
    }

    pub async fn summaries(&self, st: &crate::api::AppState, owner: &str) -> Result<Vec<Summary>> {
        summaries(&self.pool(st).await?, owner).await
    }

    pub async fn create(&self, st: &crate::api::AppState, owner: &str) -> Result<Summary> {
        create(&self.pool(st).await?, owner).await
    }

    pub async fn load(&self, st: &crate::api::AppState, owner: &str, id: i64) -> Result<Conversation> {
        load(&self.pool(st).await?, owner, id).await
    }

    pub async fn save(&self, st: &crate::api::AppState, owner: &str, id: i64, messages: &[J], expect: Option<i64>) -> Result<Summary> {
        save(&self.pool(st).await?, owner, id, messages, expect).await
    }

    /// Runs the card `card_id` of `owner` once (see [`run_card`]); refused when the
    /// chat file is not usable (no protection against a second run without it).
    pub async fn run_card<F>(&self, st: &crate::api::AppState, owner: &str, card_id: Option<&str>, run: F) -> Result<crate::domain::storein::Stored>
    where
        F: std::future::Future<Output = Result<crate::domain::storein::Stored>>,
    {
        let card_id = card_key(card_id)?;
        let pool = self.pool(st).await.context("Karte nicht ausführbar: der Chatverlauf (Schutz vor doppeltem Ausführen) ist nicht nutzbar")?;
        run_card(&pool, owner, card_id, run).await
    }

    pub async fn delete(&self, st: &crate::api::AppState, owner: &str, id: i64) -> Result<()> {
        delete(&self.pool(st).await?, owner, id).await
    }

    /// Drops the conversations older than `[KI] ChatTage`; the number dropped.
    pub async fn purge(&self, st: &crate::api::AppState) -> Result<u64> {
        let ini = ElagerIni::load(st.elager_ini.clone())?;
        let pool = self.pool(st).await?;
        if let Err(e) = super::costs::purge(&pool, now()).await {
            tracing::warn!("Claude-Kosten: alte Einträge nicht gelöscht: {e:#}");
        }
        purge(&pool, days(&ini), now()).await
    }
}

/// Purges at start and then once a day (server only).
pub async fn purge_loop(st: crate::api::Shared) {
    loop {
        match st.chats.purge(&st).await {
            Ok(0) => {}
            Ok(n) => tracing::info!("Chatverlauf: {n} alte Gespräche gelöscht"),
            Err(e) => tracing::warn!("{e:#}"),
        }
        tokio::time::sleep(PURGE_EVERY).await;
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The folder of the chat file, created for the owner only if missing.
fn create_dir(file: &Path) -> Result<()> {
    if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
        if !dir.exists() {
            std::fs::create_dir_all(dir).with_context(|| format!("Ordner {} nicht anlegbar", dir.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
        }
    }
    Ok(())
}

/// Opens (creates) the chat file: folder and file for the owner only, exclusive lock.
pub async fn open(file: &Path) -> Result<SqlitePool> {
    create_dir(file)?;
    let o = SqliteConnectOptions::new()
        .filename(file)
        .create_if_missing(true)
        .foreign_keys(true)
        .locking_mode(SqliteLockingMode::Exclusive)
        .busy_timeout(Duration::from_secs(2));
    // one connection, never closed: it holds the lock for the life of the process
    let pool = SqlitePoolOptions::new().max_connections(1).min_connections(1).idle_timeout(None).max_lifetime(None).connect_with(o).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600));
    }
    for sql in [
        "CREATE TABLE IF NOT EXISTS conversation (id INTEGER PRIMARY KEY AUTOINCREMENT, owner TEXT NOT NULL, title TEXT NOT NULL DEFAULT '', created INTEGER NOT NULL, updated INTEGER NOT NULL)",
        "CREATE INDEX IF NOT EXISTS conversation_owner ON conversation (owner, updated)",
        "CREATE TABLE IF NOT EXISTS message (conversation_id INTEGER NOT NULL REFERENCES conversation (id) ON DELETE CASCADE, pos INTEGER NOT NULL, role TEXT NOT NULL, content TEXT NOT NULL, extra TEXT NOT NULL DEFAULT '{}', PRIMARY KEY (conversation_id, pos))",
        // cards run once (store-in, transfer): 'running' while booking, then 'done' with the read-back
        "CREATE TABLE IF NOT EXISTS executed_card (owner TEXT NOT NULL, card_id TEXT NOT NULL, state TEXT NOT NULL, result TEXT NOT NULL DEFAULT '', at INTEGER NOT NULL, PRIMARY KEY (owner, card_id))",
    ] {
        sqlx::query(sql).execute(&pool).await?;
    }
    // what ElagER spends on the Claude API (`aichat::costs`)
    for sql in super::costs::DDL {
        sqlx::query(sql).execute(&pool).await?;
    }
    // the exclusive lock is taken with the first write: take it now
    sqlx::query("PRAGMA user_version = 1").execute(&pool).await?;
    Ok(pool)
}

fn not_found(id: i64) -> anyhow::Error {
    anyhow!(crate::domain::DomainError::NotFound(format!("Gespräch #{id} nicht gefunden")))
}

fn summary(r: &sqlx::sqlite::SqliteRow) -> Summary {
    Summary { id: r.get("id"), title: r.get("title"), created: r.get("created"), updated: r.get("updated"), messages: r.get("n") }
}

const SUMMARY_SQL: &str = "SELECT c.id, c.title, c.created, c.updated, (SELECT COUNT(*) FROM message m WHERE m.conversation_id = c.id) AS n FROM conversation c";

pub async fn summaries(pool: &SqlitePool, owner: &str) -> Result<Vec<Summary>> {
    let rows = sqlx::query(&format!("{SUMMARY_SQL} WHERE c.owner = ? ORDER BY c.updated DESC, c.id DESC LIMIT ?")).bind(owner).bind(MAX_LIST).fetch_all(pool).await?;
    Ok(rows.iter().map(summary).collect())
}

async fn one(pool: &SqlitePool, owner: &str, id: i64) -> Result<Summary> {
    let r = sqlx::query(&format!("{SUMMARY_SQL} WHERE c.owner = ? AND c.id = ?")).bind(owner).bind(id).fetch_optional(pool).await?;
    r.as_ref().map(summary).ok_or_else(|| not_found(id))
}

/// A new conversation – or the newest one when it is still empty ("Neues Gespräch" twice).
/// Beyond [`MAX_CONVERSATIONS`] of the owner the oldest go.
pub async fn create(pool: &SqlitePool, owner: &str) -> Result<Summary> {
    if let Some(s) = summaries(pool, owner).await?.into_iter().next().filter(|s| s.messages == 0) {
        return Ok(s);
    }
    ensure_room(pool, MAX_FILE_BYTES).await?;
    let mut tx = pool.begin().await?;
    // the new one is the newest of the owner, also when others carry a later time (a clock
    // set back, `updated + 1` of quick saves): else the cap below could drop it at once
    let t: i64 = sqlx::query("SELECT MAX(?, COALESCE(MAX(updated), 0) + 1) FROM conversation WHERE owner = ?").bind(now()).bind(owner).fetch_one(&mut *tx).await?.get(0);
    let id: i64 = sqlx::query("INSERT INTO conversation (owner, title, created, updated) VALUES (?, '', ?, ?) RETURNING id").bind(owner).bind(t).bind(t).fetch_one(&mut *tx).await?.get(0);
    // the oldest beyond the cap go, never the new one (it counts as one of the cap)
    let old = "SELECT id FROM conversation WHERE owner = ? AND id <> ? ORDER BY updated DESC, id DESC LIMIT -1 OFFSET ?";
    sqlx::query(&format!("DELETE FROM message WHERE conversation_id IN ({old})")).bind(owner).bind(id).bind(MAX_CONVERSATIONS - 1).execute(&mut *tx).await?;
    sqlx::query(&format!("DELETE FROM conversation WHERE id IN ({old})")).bind(owner).bind(id).bind(MAX_CONVERSATIONS - 1).execute(&mut *tx).await?;
    tx.commit().await?;
    one(pool, owner, id).await
}

/// Refuses to write more once the chat file holds more than `max` bytes (used pages).
async fn ensure_room(pool: &SqlitePool, max: i64) -> Result<()> {
    let r = sqlx::query("SELECT (p.page_count - f.freelist_count) * s.page_size FROM pragma_page_count() p, pragma_freelist_count() f, pragma_page_size() s").fetch_one(pool).await?;
    let used: i64 = r.get(0);
    if used > max {
        bail!(crate::domain::DomainError::Invalid(format!(
            "Chatverlauf ist voll ({} MB, höchstens {} MB) – alte Gespräche löschen oder [KI] ChatTage verkürzen",
            used / (1024 * 1024),
            max / (1024 * 1024)
        )));
    }
    Ok(())
}

/// The cards of `owner` executed so far: card id → read-back.
async fn executed(pool: &SqlitePool, owner: &str) -> Result<std::collections::HashMap<String, String>> {
    let rows = sqlx::query("SELECT card_id, result FROM executed_card WHERE owner = ? AND state = 'done'").bind(owner).fetch_all(pool).await?;
    Ok(rows.iter().map(|r| (r.get::<String, _>(0), r.get::<String, _>(1))).collect())
}

/// Marks the cards in `extra` (a message's extra data) that were executed as such.
fn mark_executed(extra: &mut J, done: &std::collections::HashMap<String, String>) {
    let Some(cards) = extra.get_mut("cards").and_then(J::as_array_mut) else { return };
    for c in cards {
        let Some(text) = c.get("card_id").and_then(J::as_str).and_then(|id| done.get(id)).cloned() else { continue };
        c["state"] = json!("stored");
        if c.get("result").and_then(J::as_str).is_none_or(str::is_empty) {
            c["result"] = json!(text);
        }
    }
}

pub async fn load(pool: &SqlitePool, owner: &str, id: i64) -> Result<Conversation> {
    let summary = one(pool, owner, id).await?;
    let done = executed(pool, owner).await?;
    let rows = sqlx::query("SELECT role, content, extra FROM message WHERE conversation_id = ? ORDER BY pos").bind(id).fetch_all(pool).await?;
    let messages = rows
        .iter()
        .map(|r| {
            let mut m = serde_json::from_str::<J>(r.get::<&str, _>("extra")).ok().filter(J::is_object).unwrap_or_else(|| json!({}));
            mark_executed(&mut m, &done);
            m["role"] = json!(r.get::<String, _>("role"));
            m["content"] = json!(r.get::<String, _>("content"));
            m
        })
        .collect();
    Ok(Conversation { summary, messages })
}

/// The conversation was saved meanwhile (another tab): its `updated` now.
#[derive(Debug)]
pub struct ConversationChanged {
    pub updated: i64,
}

impl std::fmt::Display for ConversationChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Gespräch wurde inzwischen anderswo geändert – neu geladen")
    }
}

impl std::error::Error for ConversationChanged {}

/// The card ran already: its read-back.
#[derive(Debug)]
pub struct CardExecuted {
    pub result: String,
}

impl std::fmt::Display for CardExecuted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Karte wurde bereits ausgeführt")
    }
}

impl std::error::Error for CardExecuted {}

/// The card is being run right now (another tab or workstation).
#[derive(Debug)]
pub struct CardRunning;

impl std::fmt::Display for CardRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Karte wird gerade anderswo ausgeführt")
    }
}

impl std::error::Error for CardRunning {}

/// The card id sent by the tab: 8 … 64 letters, digits, `-` or `_`.
fn card_key(id: Option<&str>) -> Result<&str> {
    let id = id.map(str::trim).unwrap_or("");
    if !(8..=64).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        bail!(crate::domain::DomainError::Invalid("Karte ohne gültige Kennung – die KI die Karte bitte neu vorschlagen lassen".into()));
    }
    Ok(id)
}

/// Claims card `card_id` of `owner` for one run; refused when claimed before.
pub async fn claim_card(pool: &SqlitePool, owner: &str, card_id: &str) -> Result<()> {
    let n = sqlx::query("INSERT INTO executed_card (owner, card_id, state, at) VALUES (?, ?, 'running', ?) ON CONFLICT (owner, card_id) DO NOTHING")
        .bind(owner)
        .bind(card_id)
        .bind(now())
        .execute(pool)
        .await?
        .rows_affected();
    if n == 1 {
        return Ok(());
    }
    let r = sqlx::query("SELECT state, result FROM executed_card WHERE owner = ? AND card_id = ?").bind(owner).bind(card_id).fetch_optional(pool).await?;
    match r {
        Some(r) if r.get::<String, _>(0) == "running" => Err(CardRunning.into()),
        Some(r) => Err(CardExecuted { result: r.get(1) }.into()),
        None => bail!("Karte {card_id}: Kennung nicht vermerkbar"),
    }
}

/// The claimed card ran: kept as executed with its read-back.
pub async fn finish_card(pool: &SqlitePool, owner: &str, card_id: &str, result: &str) -> Result<()> {
    sqlx::query("UPDATE executed_card SET state = 'done', result = ?, at = ? WHERE owner = ? AND card_id = ?").bind(clip(result, 2000)).bind(now()).bind(owner).bind(card_id).execute(pool).await?;
    Ok(())
}

/// The claimed card failed: free for another try.
pub async fn release_card(pool: &SqlitePool, owner: &str, card_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM executed_card WHERE owner = ? AND card_id = ? AND state = 'running'").bind(owner).bind(card_id).execute(pool).await?;
    Ok(())
}

/// Runs card `card_id` of `owner` once: claimed before `run`, freed again
/// when `run` fails, kept as executed with its read-back when it succeeds. A
/// card claimed before: [`CardExecuted`] / [`CardRunning`], `run` not started.
pub async fn run_card<F>(pool: &SqlitePool, owner: &str, card_id: &str, run: F) -> Result<crate::domain::storein::Stored>
where
    F: std::future::Future<Output = Result<crate::domain::storein::Stored>>,
{
    claim_card(pool, owner, card_id).await?;
    match run.await {
        Ok(s) => {
            if let Err(e) = finish_card(pool, owner, card_id, &s.text).await {
                tracing::warn!("Karte {card_id}: Ausführung nicht vermerkt: {e:#}");
            }
            Ok(s)
        }
        Err(e) => {
            if let Err(e) = release_card(pool, owner, card_id).await {
                tracing::warn!("Karte {card_id}: nicht wieder freigegeben: {e:#}");
            }
            Err(e)
        }
    }
}

/// Replaces the messages of conversation `id` (the chat column sends all of them).
/// `expect`: the `updated` the tab last saw; another one is refused ([`ConversationChanged`]).
pub async fn save(pool: &SqlitePool, owner: &str, id: i64, messages: &[J], expect: Option<i64>) -> Result<Summary> {
    let skip = messages.len().saturating_sub(MAX_MESSAGES);
    let mut rows = Vec::new();
    for m in &messages[skip..] {
        rows.push(clean_message(m)?);
    }
    // executed cards stay executed, whatever the tab sent (a stale tab never resets one)
    let done = executed(pool, owner).await?;
    for (_, _, extra) in rows.iter_mut() {
        let mut e = J::Object(std::mem::take(extra));
        mark_executed(&mut e, &done);
        if let J::Object(o) = e {
            *extra = o;
        }
    }
    ensure_room(pool, MAX_FILE_BYTES).await?;
    let title = rows.iter().find(|(role, content, extra)| role == "user" && extra.get("note").is_none() && !content.trim().is_empty()).map(|(_, c, _)| title_of(c)).unwrap_or_default();
    let mut tx = pool.begin().await?;
    let current: Option<i64> = sqlx::query("SELECT updated FROM conversation WHERE id = ? AND owner = ?").bind(id).bind(owner).fetch_optional(&mut *tx).await?.map(|r| r.get(0));
    let Some(current) = current else {
        return Err(not_found(id));
    };
    if let Some(e) = expect {
        if e != current {
            return Err(ConversationChanged { updated: current }.into());
        }
    }
    // a new version every time, even twice in one second
    let n = sqlx::query("UPDATE conversation SET title = ?, updated = MAX(?, updated + 1) WHERE id = ? AND owner = ?").bind(&title).bind(now()).bind(id).bind(owner).execute(&mut *tx).await?.rows_affected();
    if n == 0 {
        return Err(not_found(id));
    }
    sqlx::query("DELETE FROM message WHERE conversation_id = ?").bind(id).execute(&mut *tx).await?;
    for (pos, (role, content, extra)) in rows.iter().enumerate() {
        sqlx::query("INSERT INTO message (conversation_id, pos, role, content, extra) VALUES (?, ?, ?, ?, ?)")
            .bind(id)
            .bind(pos as i64)
            .bind(role)
            .bind(content)
            .bind(J::Object(extra.clone()).to_string())
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    one(pool, owner, id).await
}

pub async fn delete(pool: &SqlitePool, owner: &str, id: i64) -> Result<()> {
    let n = sqlx::query("DELETE FROM conversation WHERE id = ? AND owner = ?").bind(id).bind(owner).execute(pool).await?.rows_affected();
    if n == 0 {
        return Err(not_found(id));
    }
    sqlx::query("DELETE FROM message WHERE conversation_id = ?").bind(id).execute(pool).await?;
    Ok(())
}

/// Drops conversations last changed more than `days` days before `now` (unix seconds).
pub async fn purge(pool: &SqlitePool, days: i64, now: i64) -> Result<u64> {
    let before = now - days.clamp(1, MAX_DAYS) * 86_400;
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM message WHERE conversation_id IN (SELECT id FROM conversation WHERE updated < ?)").bind(before).execute(&mut *tx).await?;
    let n = sqlx::query("DELETE FROM conversation WHERE updated < ?").bind(before).execute(&mut *tx).await?.rows_affected();
    // what a card did is kept as long as a conversation could still show it
    sqlx::query("DELETE FROM executed_card WHERE at < ?").bind(before).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(n)
}

/// The title of a conversation: the first line of its first question, 80 characters.
fn title_of(s: &str) -> String {
    let line = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if line.chars().count() > 80 {
        format!("{}…", line.chars().take(80).collect::<String>())
    } else {
        line.to_string()
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        s.chars().take(max).collect()
    } else {
        s.to_string()
    }
}

/// A picture as text: data or blob URL (never stored).
fn is_picture(s: &str) -> bool {
    let t = s.trim_start().to_ascii_lowercase();
    t.starts_with("data:") || t.starts_with("blob:")
}

/// `v` without pictures: strings that are data/blob URLs become "", keys naming pictures go.
fn without_pictures(v: &J) -> J {
    match v {
        J::String(s) if is_picture(s) => J::String(String::new()),
        J::Array(a) => J::Array(a.iter().map(without_pictures).collect()),
        J::Object(o) => J::Object(o.iter().filter(|(k, _)| !matches!(k.as_str(), "images" | "pics" | "image" | "picture")).map(|(k, v)| (k.clone(), without_pictures(v))).collect()),
        v => v.clone(),
    }
}

/// Card states kept ('' proposed, executed, discarded).
const CARD_STATES: [&str; 3] = ["", "stored", "discarded"];

/// The message as stored: role, text and the known extra fields, no pictures.
fn clean_message(m: &J) -> Result<(String, String, Map<String, J>)> {
    let role = m.get("role").and_then(J::as_str).unwrap_or("");
    if role != "user" && role != "assistant" {
        bail!(crate::domain::DomainError::Invalid(format!("Unbekannte Rolle: {role}")));
    }
    let content = m.get("content").and_then(J::as_str).unwrap_or("");
    let content = if is_picture(content) { String::new() } else { clip(content, MAX_CONTENT) };
    let mut extra = Map::new();
    for k in ["question", "error", "note"] {
        if m.get(k).and_then(J::as_bool) == Some(true) {
            extra.insert(k.into(), J::Bool(true));
        }
    }
    for k in ["model", "endpoint", "notice"] {
        if let Some(s) = m.get(k).and_then(J::as_str).filter(|s| !s.is_empty() && !is_picture(s)) {
            extra.insert(k.into(), J::String(clip(s, 2000)));
        }
    }
    if let Some(n) = m.get("about").and_then(J::as_i64) {
        extra.insert("about".into(), json!(n));
    }
    // how many pictures went with the question (shown as a placeholder), not the pictures
    let pictures = m.get("pictures").and_then(J::as_u64).or_else(|| m.get("pics").and_then(J::as_array).map(|a| a.len() as u64)).unwrap_or(0);
    if pictures > 0 {
        extra.insert("pictures".into(), json!(pictures.min(16)));
    }
    if let Some(steps) = m.get("steps").and_then(J::as_array) {
        let steps: Vec<J> = steps
            .iter()
            .take(50)
            .map(|s| json!({"tool": clip(s.get("tool").and_then(J::as_str).unwrap_or(""), 100), "args": clip(s.get("args").and_then(J::as_str).filter(|a| !is_picture(a)).unwrap_or(""), 300)}))
            .collect();
        if !steps.is_empty() {
            extra.insert("steps".into(), J::Array(steps));
        }
    }
    if let Some(cards) = m.get("cards").and_then(J::as_array) {
        let cards: Vec<J> = cards
            .iter()
            .filter(|c| c.is_object())
            .take(10)
            .map(|c| {
                let mut c = without_pictures(c);
                let st = c.get("state").and_then(J::as_str).unwrap_or("");
                c["state"] = json!(if CARD_STATES.contains(&st) { st } else { "" });
                c
            })
            .collect();
        if !cards.is_empty() {
            extra.insert("cards".into(), J::Array(cards));
        }
    }
    if J::Object(extra.clone()).to_string().len() > MAX_EXTRA {
        bail!(crate::domain::DomainError::Invalid("Nachricht zu groß für den Chatverlauf".into()));
    }
    Ok((role.to_string(), content, extra))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pool(dir: &Path) -> SqlitePool {
        open(&dir.join("sub/chat.sqlite")).await.unwrap()
    }

    fn msgs() -> Vec<J> {
        vec![
            json!({"role": "user", "content": "Was ist das?\nzweite Zeile", "images": ["data:image/jpeg;base64,AAAA"], "pics": ["blob:http://localhost/1"]}),
            json!({"role": "assistant", "content": "Ein nanoESP32-C6.", "model": "qwen", "steps": [{"tool": "search", "args": "{\"query\":\"esp\"}"}],
                "cards": [{"kind": "transfer", "from_place_id": 30, "box_id": 6, "state": "stored", "result": "umgelagert", "photo": "data:image/png;base64,BBBB"}, {"kind": "store_in", "state": "hacked"}]}),
        ]
    }

    #[tokio::test]
    async fn conversations_belong_to_their_owner() {
        let d = tempfile::tempdir().unwrap();
        let p = pool(d.path()).await;
        let a = create(&p, "user:anna").await.unwrap();
        assert_eq!(create(&p, "user:anna").await.unwrap().id, a.id, "an empty conversation is reused");
        let b = create(&p, "user:bert").await.unwrap();
        assert_ne!(a.id, b.id);
        save(&p, "user:anna", a.id, &msgs(), None).await.unwrap();
        // bert neither sees, reads, changes nor deletes anna's conversation
        assert!(summaries(&p, "user:bert").await.unwrap().iter().all(|s| s.id != a.id));
        assert!(load(&p, "user:bert", a.id).await.is_err());
        assert!(save(&p, "user:bert", a.id, &[], None).await.is_err());
        assert!(delete(&p, "user:bert", a.id).await.is_err());
        assert!(load(&p, "@token", a.id).await.is_err(), "the token is another owner");
        let c = load(&p, "user:anna", a.id).await.unwrap();
        assert_eq!(c.summary.title, "Was ist das?");
        assert_eq!(c.summary.messages, 2);
        assert_eq!(c.messages[1]["content"], "Ein nanoESP32-C6.");
        assert_eq!(c.messages[1]["steps"][0]["tool"], "search");
        assert_eq!(c.messages[1]["cards"][0]["state"], "stored");
        assert_eq!(c.messages[1]["cards"][1]["state"], "", "unknown states become proposed");
        // the newest first; after a new one anna has two
        let n = create(&p, "user:anna").await.unwrap();
        assert_ne!(n.id, a.id);
        assert_eq!(summaries(&p, "user:anna").await.unwrap().len(), 2);
        delete(&p, "user:anna", a.id).await.unwrap();
        assert_eq!(summaries(&p, "user:anna").await.unwrap().iter().map(|s| s.id).collect::<Vec<_>>(), vec![n.id]);
        assert_eq!(summaries(&p, "user:bert").await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn no_pictures_are_stored() {
        let d = tempfile::tempdir().unwrap();
        let p = pool(d.path()).await;
        let a = create(&p, "user:anna").await.unwrap();
        save(&p, "user:anna", a.id, &msgs(), None).await.unwrap();
        let c = load(&p, "user:anna", a.id).await.unwrap();
        assert_eq!(c.messages[0]["pictures"], 1, "only how many");
        assert!(c.messages[0].get("images").is_none() && c.messages[0].get("pics").is_none());
        drop(p);
        // nothing of a picture anywhere in the file
        let raw = std::fs::read(d.path().join("sub/chat.sqlite")).unwrap();
        let text = String::from_utf8_lossy(&raw);
        assert!(!text.contains("data:image") && !text.contains("blob:") && !text.contains("AAAA") && !text.contains("BBBB"));
        assert!(text.contains("nanoESP32-C6"));
    }

    #[tokio::test]
    async fn a_new_conversation_survives_the_cap_when_others_are_dated_later() {
        let d = tempfile::tempdir().unwrap();
        let p = pool(d.path()).await;
        let later = now() + 1000;
        for i in 0..MAX_CONVERSATIONS {
            let id: i64 = sqlx::query("INSERT INTO conversation (owner, title, created, updated) VALUES ('user:anna', ?, ?, ?) RETURNING id")
                .bind(format!("alt {i}"))
                .bind(later)
                .bind(later)
                .fetch_one(&p)
                .await
                .unwrap()
                .get(0);
            sqlx::query("INSERT INTO message (conversation_id, pos, role, content) VALUES (?, 0, 'user', 'x')").bind(id).execute(&p).await.unwrap();
        }
        let n = create(&p, "user:anna").await.unwrap();
        assert!(n.updated > later, "the new one is the newest");
        let list = summaries(&p, "user:anna").await.unwrap();
        assert_eq!(list[0].id, n.id, "first in the list");
        assert!(load(&p, "user:anna", n.id).await.is_ok(), "the cap did not drop it");
        let count: i64 = sqlx::query("SELECT COUNT(*) FROM conversation WHERE owner = 'user:anna'").fetch_one(&p).await.unwrap().get(0);
        assert_eq!(count, MAX_CONVERSATIONS);
        let orphans: i64 = sqlx::query("SELECT COUNT(*) FROM message WHERE conversation_id NOT IN (SELECT id FROM conversation)").fetch_one(&p).await.unwrap().get(0);
        assert_eq!(orphans, 0, "the dropped one's messages went too");
        // still empty: "Neues Gespräch" again gives the same one
        assert_eq!(create(&p, "user:anna").await.unwrap().id, n.id);
    }

    #[tokio::test]
    async fn old_conversations_are_purged() {
        let d = tempfile::tempdir().unwrap();
        let p = pool(d.path()).await;
        let old = create(&p, "user:anna").await.unwrap();
        save(&p, "user:anna", old.id, &msgs(), None).await.unwrap();
        let fresh = create(&p, "user:anna").await.unwrap();
        save(&p, "user:anna", fresh.id, &msgs(), None).await.unwrap();
        let t = now();
        sqlx::query("UPDATE conversation SET updated = ? WHERE id = ?").bind(t - 31 * 86_400).bind(old.id).execute(&p).await.unwrap();
        assert_eq!(purge(&p, 30, t).await.unwrap(), 1);
        assert!(load(&p, "user:anna", old.id).await.is_err());
        let left: i64 = sqlx::query("SELECT COUNT(*) FROM message WHERE conversation_id = ?").bind(old.id).fetch_one(&p).await.unwrap().get(0);
        assert_eq!(left, 0, "its messages went too");
        assert_eq!(load(&p, "user:anna", fresh.id).await.unwrap().messages.len(), 2);
        // a shorter retention takes the rest
        assert_eq!(purge(&p, 1, t + 2 * 86_400).await.unwrap(), 1);
    }

    #[tokio::test]
    async fn bad_messages_are_refused_and_long_ones_cut() {
        let d = tempfile::tempdir().unwrap();
        let p = pool(d.path()).await;
        let a = create(&p, "user:anna").await.unwrap();
        assert!(save(&p, "user:anna", a.id, &[json!({"role": "system", "content": "x"})], None).await.is_err());
        let many: Vec<J> = (0..MAX_MESSAGES + 5).map(|i| json!({"role": "user", "content": format!("{i} {}", "x".repeat(MAX_CONTENT))})).collect();
        let s = save(&p, "user:anna", a.id, &many, None).await.unwrap();
        assert_eq!(s.messages as usize, MAX_MESSAGES);
        let c = load(&p, "user:anna", a.id).await.unwrap();
        assert!(c.messages[0]["content"].as_str().unwrap().starts_with("5 "), "the oldest went");
        assert_eq!(c.messages[0]["content"].as_str().unwrap().chars().count(), MAX_CONTENT);
    }

    #[tokio::test]
    async fn one_process_per_file() {
        let d = tempfile::tempdir().unwrap();
        let _p = pool(d.path()).await;
        // a second opener (another ElagER) is locked out while the first one runs
        assert!(open(&d.path().join("sub/chat.sqlite")).await.is_err());
    }

    fn stored(text: &str) -> crate::domain::storein::Stored {
        crate::domain::storein::Stored { part_id: 1, variant_id: 2, bauteilkiste_id: 3, before: 0.0, after: 1.0, text: text.into() }
    }

    /// A card runs once per owner: a second run (other tab, other workstation) is
    /// refused with its read-back, a failed run frees the card again, and a stale
    /// tab saving the card as proposed never resets it.
    #[tokio::test]
    async fn a_card_runs_only_once() {
        let d = tempfile::tempdir().unwrap();
        let p = pool(d.path()).await;
        let id = "0123456789abcdef";
        claim_card(&p, "user:anna", id).await.unwrap();
        // while it runs: refused as running
        assert!(claim_card(&p, "user:anna", id).await.unwrap_err().downcast_ref::<CardRunning>().is_some());
        // a failed booking frees it
        release_card(&p, "user:anna", id).await.unwrap();
        claim_card(&p, "user:anna", id).await.unwrap();
        finish_card(&p, "user:anna", id, "Bauteil X: 0 → 1").await.unwrap();
        let e = claim_card(&p, "user:anna", id).await.unwrap_err();
        assert_eq!(e.downcast_ref::<CardExecuted>().map(|c| c.result.as_str()), Some("Bauteil X: 0 → 1"));
        assert_eq!(format!("{e:#}"), "Karte wurde bereits ausgeführt");
        // release after done changes nothing
        release_card(&p, "user:anna", id).await.unwrap();
        assert!(claim_card(&p, "user:anna", id).await.is_err());
        // another owner's card of the same id is another card
        claim_card(&p, "user:bert", id).await.unwrap();
        // a stale tab sends the card as proposed: stored and loaded as executed
        let a = create(&p, "user:anna").await.unwrap();
        let m = vec![json!({"role": "assistant", "content": "Karte", "cards": [{"kind": "store_in", "card_id": id, "state": ""}, {"kind": "transfer", "card_id": "ffffffffffffffff", "state": ""}]})];
        save(&p, "user:anna", a.id, &m, None).await.unwrap();
        let c = load(&p, "user:anna", a.id).await.unwrap();
        assert_eq!(c.messages[0]["cards"][0]["state"], "stored");
        assert_eq!(c.messages[0]["cards"][0]["result"], "Bauteil X: 0 → 1");
        assert_eq!(c.messages[0]["cards"][1]["state"], "", "a card not run stays proposed");
        let raw: String = sqlx::query("SELECT extra FROM message WHERE conversation_id = ?").bind(a.id).fetch_one(&p).await.unwrap().get(0);
        assert!(raw.contains("\"stored\""), "kept as executed in the file too: {raw}");
        // card ids are checked
        assert!(card_key(None).is_err() && card_key(Some("kurz")).is_err() && card_key(Some("0123456789abcdef'; --")).is_err());
        assert_eq!(card_key(Some(" 0123456789abcdef ")).unwrap(), id);
    }

    #[tokio::test]
    async fn run_card_frees_the_card_when_the_booking_fails() {
        let d = tempfile::tempdir().unwrap();
        let p = pool(d.path()).await;
        let id = "abcdefabcdefabcd";
        let e = run_card(&p, "@local", id, async { Err(anyhow!("Am Quellplatz liegen nur 4 Stück")) }).await.unwrap_err();
        assert!(format!("{e:#}").contains("nur 4"));
        let s = run_card(&p, "@local", id, async { Ok(stored("umgelagert")) }).await.unwrap();
        assert_eq!(s.text, "umgelagert");
        let ran = std::sync::atomic::AtomicBool::new(false);
        let e = run_card(&p, "@local", id, async {
            ran.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(stored("doppelt"))
        })
        .await
        .unwrap_err();
        assert_eq!(e.downcast_ref::<CardExecuted>().unwrap().result, "umgelagert");
        assert!(!ran.load(std::sync::atomic::Ordering::SeqCst), "the second run is refused, not booked");
    }

    /// Two tabs on one conversation: the save of the tab that did not see the
    /// other's save is refused; every save is a new version, even in one second.
    #[tokio::test]
    async fn a_save_over_a_newer_one_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = pool(d.path()).await;
        let a = create(&p, "user:anna").await.unwrap();
        let first = save(&p, "user:anna", a.id, &msgs(), Some(a.updated)).await.unwrap();
        assert!(first.updated > a.updated);
        let second = save(&p, "user:anna", a.id, &msgs(), Some(first.updated)).await.unwrap();
        assert!(second.updated > first.updated, "a new version within the same second");
        let e = save(&p, "user:anna", a.id, &[], Some(first.updated)).await.unwrap_err();
        assert_eq!(e.downcast_ref::<ConversationChanged>().unwrap().updated, second.updated);
        assert_eq!(load(&p, "user:anna", a.id).await.unwrap().messages.len(), 2, "nothing overwritten");
        // without a version (old tab): saved
        save(&p, "user:anna", a.id, &[], None).await.unwrap();
    }

    #[tokio::test]
    async fn conversations_and_the_file_are_capped() {
        let d = tempfile::tempdir().unwrap();
        let p = pool(d.path()).await;
        let mut ids = Vec::new();
        for _ in 0..MAX_CONVERSATIONS + 3 {
            let c = create(&p, "user:anna").await.unwrap();
            save(&p, "user:anna", c.id, &msgs(), None).await.unwrap();
            ids.push(c.id);
        }
        let n: i64 = sqlx::query("SELECT COUNT(*) FROM conversation WHERE owner = 'user:anna'").fetch_one(&p).await.unwrap().get(0);
        assert_eq!(n, MAX_CONVERSATIONS, "the oldest beyond the cap went");
        assert!(load(&p, "user:anna", ids[0]).await.is_err());
        assert!(load(&p, "user:anna", *ids.last().unwrap()).await.is_ok());
        let orphans: i64 = sqlx::query("SELECT COUNT(*) FROM message WHERE conversation_id NOT IN (SELECT id FROM conversation)").fetch_one(&p).await.unwrap().get(0);
        assert_eq!(orphans, 0);
        // the file full: refused with a clear message
        let e = ensure_room(&p, 1).await.unwrap_err();
        assert!(format!("{e:#}").contains("Chatverlauf ist voll"), "{e:#}");
        assert!(ensure_room(&p, MAX_FILE_BYTES).await.is_ok());
    }

    /// `..`, a symlink into the DocRoot (also below a folder not yet there) and the
    /// EleLa database itself are refused as chat file.
    #[cfg(unix)]
    #[test]
    fn the_chat_file_stays_out_of_served_folders() {
        let d = tempfile::tempdir().unwrap();
        let docs = d.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        std::fs::create_dir_all(d.path().join("cache")).unwrap();
        let files = crate::files::FileAccess { roots: vec![docs.clone()], ..Default::default() };
        // `..` out of a harmless-looking folder
        assert!(forbidden(&files, None, &d.path().join("cache/../docs/chat.sqlite")).unwrap().contains(".."));
        assert!(forbidden(&files, None, &d.path().join("cache/neu/../../docs/chat.sqlite")).is_some());
        // a symlink to the DocRoot, the folders below it not there yet
        std::os::unix::fs::symlink(&docs, d.path().join("link")).unwrap();
        assert!(forbidden(&files, None, &d.path().join("link/neu/tief/chat.sqlite")).unwrap().contains("freigegeben"));
        // the DocRoot given through a symlink in the settings
        let files2 = crate::files::FileAccess { roots: vec![d.path().join("link")], ..Default::default() };
        assert!(forbidden(&files2, None, &docs.join("chat.sqlite")).is_some());
        // the chat file itself a symlink into the DocRoot
        std::os::unix::fs::symlink(docs.join("x.sqlite"), d.path().join("cache/chat.sqlite")).unwrap();
        std::fs::write(docs.join("x.sqlite"), b"").unwrap();
        assert!(forbidden(&files, None, &d.path().join("cache/chat.sqlite")).is_some());
        // the EleLa database and its journal
        let db = d.path().join("elela.db");
        std::fs::write(&db, b"").unwrap();
        assert!(forbidden(&files, Some(&db), &db).unwrap().contains("EleLa"));
        assert!(forbidden(&files, Some(&db), &d.path().join("elela.db-wal")).is_some());
        assert!(forbidden(&files, Some(&db), &d.path().join("cache/neu/chat.sqlite")).is_none());
    }

    /// The server packages keep the chat file outside the document root, for the
    /// service user only, and purge removes only it.
    #[cfg(unix)]
    #[test]
    fn packages_keep_the_chat_file_in_var_cache() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |p: &str| std::fs::read_to_string(root.join(p)).unwrap();
        let unit = read("packaging/linux/elager-server.service");
        assert!(unit.contains("\nCacheDirectory=elager\n") && unit.contains(" -/var/cache/elager "), "{unit}");
        for p in ["packaging/debian/postinst", "packaging/rpm/build-rpm.sh"] {
            assert!(read(p).contains("install -d -m 0700 -o elager -g elager /var/cache/elager\n"), "{p}");
        }
        let postrm = read("packaging/debian/postrm");
        assert!(postrm.contains("rm -f /var/cache/elager/chat.sqlite /var/cache/elager/chat.sqlite-journal\n"));
        assert!(!postrm.contains("rm -rf /var/cache"), "never the folder with what else is in it");
    }

    #[test]
    fn file_and_days_from_the_settings() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("elager.ini");
        std::fs::write(&f, "[KI]\nChatDatei=verlauf/chat.sqlite\nChatTage=9999\n").unwrap();
        let ini = ElagerIni::load(f.clone()).unwrap();
        assert_eq!(path(&ini), d.path().join("verlauf/chat.sqlite"));
        assert_eq!(days(&ini), MAX_DAYS);
        std::fs::write(&f, "[KI]\nChatTage=x\n").unwrap();
        assert_eq!(days(&ElagerIni::load(f).unwrap()), DEFAULT_DAYS);
        #[cfg(unix)]
        assert_eq!(default_path(Some(std::ffi::OsStr::new("/var/cache/elager:/var/cache/other"))), PathBuf::from("/var/cache/elager/chat.sqlite"));
        assert_eq!(default_path(None), crate::kicadprog::cache_dir().join(FILE_NAME));
        // never inside a served folder
        let files = crate::files::FileAccess { roots: vec![d.path().join("docs")], ..Default::default() };
        std::fs::create_dir_all(d.path().join("docs/x")).unwrap();
        assert!(forbidden(&files, None, &d.path().join("docs/x/chat.sqlite")).is_some());
        assert!(forbidden(&files, None, &d.path().join("cache/chat.sqlite")).is_none());
    }
}
