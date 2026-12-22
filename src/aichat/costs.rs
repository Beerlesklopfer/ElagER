// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! What ElagER spends on the Claude API, counted by ElagER itself, and the
//! organization's figures from the Claude Console.
//!
//! * Every answer of a server with `Typ=Anthropic` (chat "KI fragen", OCR, the
//!   image test, reading scanned documents) is one row in `claude_cost` of the
//!   chat file (`aichat::store`, never the EleLa database): time, owner (as the
//!   chat history names it: `user:<name>`, `@local`, `@token`, `@open`;
//!   `@system` for work without a request, e.g. the mail fetch), model,
//!   purpose, the four token counts of `usage` and the price in USD after
//!   [`PRICES`] (list prices of [`PRICE_LIST_DATE`]). An unknown model is
//!   counted with its tokens, its price stays empty ("unbekannt") and the log
//!   warns once per model.
//! * The owner comes from the request ([`scoped`], set by the API's auth
//!   middleware); without one the server's own state ([`set_server`]) takes
//!   the row as `@system`. Nothing is counted outside a server (tests, CLI).
//! * Days and months are those of Europe/Berlin (CET/CEST, own rule: last
//!   Sunday of March and October at 01:00 UTC).
//! * `[KI] Monatslimit` (USD, empty = none): from 80 % the header turns
//!   yellow, from 100 % red; asking stays allowed.
//! * `[KI] AdminKey` (an Admin API key `sk-ant-admin…`, a secret like
//!   `ApiKey`): the organization's cost of today and of the month from the
//!   Usage and Cost Analytics API (`GET /v1/organizations/analytics/cost`,
//!   beta, through the SDK, only to `https://api.anthropic.com`), by model,
//!   cached for [`ORG_CACHE`] (and per day). Its data is
//!   4 to 24 hours old (`data_refreshed_at`). The key never leaves the server.
//! * Rows older than [`KEEP_DAYS`] go with the chat history's daily purge.

use std::collections::{BTreeMap, HashSet};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use serde::Serialize;
use serde_json::Value as J;
use sqlx::sqlite::SqlitePool;
use sqlx::Row as _;

use crate::api::Shared;
use crate::settings::ElagerIni;

/// Date of the price list in [`PRICES`].
pub const PRICE_LIST_DATE: &str = "2026-12-22";
/// Rows kept (days).
pub const KEEP_DAYS: i64 = 400;
/// How long the organization's figures are kept before the Console is asked again.
pub const ORG_CACHE: Duration = Duration::from_secs(60 * 60);
/// How long a failed Console request is not repeated.
const ORG_ERROR_CACHE: Duration = Duration::from_secs(5 * 60);
/// Timeout of one Console request.
const ORG_TIMEOUT: Duration = Duration::from_secs(20);
/// Owner of rows without a request.
pub const SYSTEM_OWNER: &str = "@system";
/// The change kind the open tabs hear after a new row (`db::changes`).
pub const CHANGE_KIND: &str = "ai_cost";

/// List price of one model in USD per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    /// cache write, 5-minute TTL
    pub write_5m: f64,
    /// cache write, 1-hour TTL
    pub write_1h: f64,
}

/// Prompts above this many input tokens (cache included) cost the `long` price
/// where a model has one.
pub const LONG_PROMPT: i64 = 100_000;

/// One model of the price list: id, price, price above [`LONG_PROMPT`].
pub struct Listed {
    pub id: &'static str,
    pub price: Price,
    pub long: Option<Price>,
}

const fn pr(input: f64, output: f64, cache_read: f64, write_5m: f64, write_1h: f64) -> Price {
    Price { input, output, cache_read, write_5m, write_1h }
}

/// List prices (USD per MTok) as of [`PRICE_LIST_DATE`], from the Claude API docs
/// (models and prompt caching): cache writes 1.25× (5 min) and 2× (1 h) of the
/// input price unless the docs name them, cache reads as the docs name them,
/// else 0.1× of the input price.
pub const PRICES: &[Listed] = &[
    Listed { id: "claude-opus-5-5", price: pr(4.0, 20.0, 0.20, 5.0, 8.0), long: None },
    Listed { id: "claude-sonnet-5-5", price: pr(2.0, 10.0, 0.10, 2.5, 4.0), long: None },
    // above 100K prompt tokens 0.50 / 2.50; cache prices scaled the same way (5×)
    Listed { id: "claude-haiku-5-5", price: pr(0.10, 0.50, 0.01, 0.125, 0.20), long: Some(pr(0.50, 2.50, 0.05, 0.625, 1.0)) },
    Listed { id: "claude-fable-5-2", price: pr(8.0, 40.0, 0.20, 10.0, 16.0), long: None },
    Listed { id: "claude-fable-5-1", price: pr(10.0, 50.0, 0.25, 12.5, 20.0), long: None },
    Listed { id: "claude-fable-5", price: pr(10.0, 50.0, 1.0, 12.5, 20.0), long: None },
    Listed { id: "claude-mythos-5", price: pr(10.0, 50.0, 1.0, 12.5, 20.0), long: None },
    Listed { id: "claude-opus-5", price: pr(5.0, 25.0, 0.50, 6.25, 10.0), long: None },
    Listed { id: "claude-sonnet-5", price: pr(2.0, 10.0, 0.20, 2.5, 4.0), long: None },
    // a fallback target of the server-side refusal fallbacks (Opus 5 is priced like it)
    Listed { id: "claude-opus-4-8", price: pr(5.0, 25.0, 0.50, 6.25, 10.0), long: None },
];

/// The list entry of `model`: its id, or its id with a date (`claude-opus-5-5-20261201`).
pub fn listed(model: &str) -> Option<&'static Listed> {
    let m = model.trim().to_ascii_lowercase();
    PRICES.iter().find(|l| {
        m == l.id
            || m.strip_prefix(l.id).and_then(|r| r.strip_prefix('-')).is_some_and(|d| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Tokens of one answer (`usage` of the Messages API).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Usage {
    /// input not read from or written to the cache
    pub input: i64,
    pub output: i64,
    /// written to the cache, 5-minute TTL (all writes when the reply does not split them)
    pub write_5m: i64,
    /// written to the cache, 1-hour TTL
    pub write_1h: i64,
    pub cache_read: i64,
}

impl Usage {
    /// From the reply's `usage` object (missing fields count 0).
    pub fn from_json(u: &J) -> Usage {
        let n = |p: &str| u.pointer(p).and_then(J::as_i64).unwrap_or(0).max(0);
        let written = n("/cache_creation_input_tokens");
        let (w5, w1) = (n("/cache_creation/ephemeral_5m_input_tokens"), n("/cache_creation/ephemeral_1h_input_tokens"));
        // the split when it is there and adds up, else every write as 5 minutes
        let (write_5m, write_1h) = if w5 + w1 > 0 && (written == 0 || w5 + w1 == written) { (w5, w1) } else { (written, 0) };
        Usage { input: n("/input_tokens"), output: n("/output_tokens"), write_5m, write_1h, cache_read: n("/cache_read_input_tokens") }
    }

    /// All input tokens of the prompt (cache included).
    pub fn prompt(&self) -> i64 {
        self.input + self.write_5m + self.write_1h + self.cache_read
    }
}

/// The price of `usage` on `model` in USD; None: the model is not in [`PRICES`].
pub fn cost_usd(model: &str, usage: &Usage) -> Option<f64> {
    let l = listed(model)?;
    let p = match l.long {
        Some(long) if usage.prompt() > LONG_PROMPT => long,
        _ => l.price,
    };
    let t = |n: i64, per_m: f64| n as f64 * per_m;
    Some((t(usage.input, p.input) + t(usage.output, p.output) + t(usage.write_5m, p.write_5m) + t(usage.write_1h, p.write_1h) + t(usage.cache_read, p.cache_read)) / 1_000_000.0)
}

// ---------------------------------------------------------------------------
// Europe/Berlin
// ---------------------------------------------------------------------------

fn last_sunday(year: i32, month: u32) -> NaiveDate {
    let next = if month == 12 { NaiveDate::from_ymd_opt(year + 1, 1, 1) } else { NaiveDate::from_ymd_opt(year, month + 1, 1) };
    let last = next.and_then(|d| d.pred_opt()).expect("valid date");
    last - chrono::Duration::days(last.weekday().num_days_from_sunday() as i64)
}

/// The offset of Europe/Berlin from UTC at `t` in seconds (3600 CET, 7200 CEST).
pub fn berlin_offset(t: DateTime<Utc>) -> i64 {
    let y = t.year();
    let at = |d: NaiveDate| Utc.from_utc_datetime(&d.and_hms_opt(1, 0, 0).expect("01:00"));
    if t >= at(last_sunday(y, 3)) && t < at(last_sunday(y, 10)) {
        7200
    } else {
        3600
    }
}

/// The Berlin date of `t`.
pub fn berlin_date(t: DateTime<Utc>) -> NaiveDate {
    (t + chrono::Duration::seconds(berlin_offset(t))).date_naive()
}

/// Unix seconds of Berlin midnight starting `d` (midnight is never in a switch hour).
pub fn berlin_midnight(d: NaiveDate) -> i64 {
    let local = d.and_hms_opt(0, 0, 0).expect("midnight").and_utc();
    let guess = local - chrono::Duration::hours(1);
    local.timestamp() - berlin_offset(guess)
}

/// Unix seconds of the start of today and of this month (Berlin) at `now`.
pub fn periods(now: DateTime<Utc>) -> (i64, i64) {
    let d = berlin_date(now);
    (berlin_midnight(d), berlin_midnight(d.with_day(1).expect("first day")))
}

// ---------------------------------------------------------------------------
// Who pays: the request's owner
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Scope {
    owner: String,
    st: Shared,
}

tokio::task_local! {
    static SCOPE: Scope;
}

/// The server's state for answers outside a request (mail fetch, MCP).
static SERVER: OnceLock<Shared> = OnceLock::new();

/// Answers without a request are counted in this server's chat file (as `@system`).
pub fn set_server(st: &Shared) {
    let _ = SERVER.set(st.clone());
}

/// Runs `f` with answers counted for `owner` in `st`'s chat file.
pub async fn scoped<F: std::future::Future>(owner: String, st: Shared, f: F) -> F::Output {
    SCOPE.scope(Scope { owner, st }, f).await
}

fn current() -> Option<(String, Shared)> {
    SCOPE.try_with(|s| (s.owner.clone(), s.st.clone())).ok().or_else(|| SERVER.get().map(|st| (SYSTEM_OWNER.to_string(), st.clone())))
}

/// Models already warned about (unknown price).
static WARNED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

fn warn_unknown(model: &str) {
    let first = WARNED.lock().map(|mut w| w.insert(model.to_ascii_lowercase())).unwrap_or(false);
    if first {
        tracing::warn!("Claude-Kosten: kein Listenpreis für das Modell „{model}“ (Preisliste vom {PRICE_LIST_DATE}) – Tokens werden gezählt, Kosten „unbekannt“");
    }
}

/// The attempts of one answer: (model, tokens). With a server-side refusal
/// fallback `usage.iterations` is the per-attempt record (each attempt at its
/// own model's price, the refused one included); without it the top-level
/// `usage` with the reply's `model`.
pub fn attempts(model: &str, usage: &J) -> Vec<(String, Usage)> {
    let its: Vec<(String, Usage)> = usage["iterations"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|i| i.is_object())
                .map(|i| (i["model"].as_str().filter(|m| !m.trim().is_empty()).unwrap_or(model).to_string(), Usage::from_json(i)))
                .collect()
        })
        .unwrap_or_default();
    if its.is_empty() {
        vec![(model.to_string(), Usage::from_json(usage))]
    } else {
        its
    }
}

/// One answer of the Claude API (the reply's `model` and `usage`): counted for
/// the request's owner, one row per attempt ([`attempts`]). A failure is only logged.
pub async fn note(model: &impl Serialize, usage: &impl Serialize, purpose: &str) {
    let Some((owner, st)) = current() else { return };
    let model = serde_json::to_value(model).ok().and_then(|m| m.as_str().map(str::to_string)).unwrap_or_default();
    let usage = serde_json::to_value(usage).unwrap_or(J::Null);
    let rows: Vec<(String, Usage, Option<f64>)> = attempts(&model, &usage)
        .into_iter()
        .map(|(m, u)| {
            let usd = cost_usd(&m, &u);
            if usd.is_none() {
                warn_unknown(&m);
            }
            (m, u, usd)
        })
        .collect();
    let r = async {
        let pool = st.chats.pool(&st).await?;
        let at = Utc::now().timestamp();
        for (m, u, usd) in &rows {
            record(&pool, at, &owner, m, purpose, u, *usd).await?;
        }
        anyhow::Ok(())
    }
    .await;
    match r {
        Ok(()) => st.db.announce(CHANGE_KIND, "claude_cost"),
        Err(e) => tracing::warn!("Claude-Kosten nicht gespeichert: {e:#}"),
    }
}

/// The table in the chat file (created by `store::open`).
pub const DDL: [&str; 2] = [
    "CREATE TABLE IF NOT EXISTS claude_cost (id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, owner TEXT NOT NULL, model TEXT NOT NULL, purpose TEXT NOT NULL, \
     input INTEGER NOT NULL DEFAULT 0, output INTEGER NOT NULL DEFAULT 0, write_5m INTEGER NOT NULL DEFAULT 0, write_1h INTEGER NOT NULL DEFAULT 0, cache_read INTEGER NOT NULL DEFAULT 0, usd REAL)",
    "CREATE INDEX IF NOT EXISTS claude_cost_at ON claude_cost (at)",
];

/// Stores one row.
pub async fn record(pool: &SqlitePool, at: i64, owner: &str, model: &str, purpose: &str, u: &Usage, usd: Option<f64>) -> Result<()> {
    sqlx::query("INSERT INTO claude_cost (at, owner, model, purpose, input, output, write_5m, write_1h, cache_read, usd) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
        .bind(at)
        .bind(owner)
        .bind(model)
        .bind(purpose)
        .bind(u.input)
        .bind(u.output)
        .bind(u.write_5m)
        .bind(u.write_1h)
        .bind(u.cache_read)
        .bind(usd)
        .execute(pool)
        .await?;
    Ok(())
}

/// Drops the rows older than [`KEEP_DAYS`] before `now`.
pub async fn purge(pool: &SqlitePool, now: i64) -> Result<u64> {
    Ok(sqlx::query("DELETE FROM claude_cost WHERE at < ?").bind(now - KEEP_DAYS * 86_400).execute(pool).await?.rows_affected())
}

// ---------------------------------------------------------------------------
// Figures
// ---------------------------------------------------------------------------

/// USD and tokens of today and of the month.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Sums {
    pub today: f64,
    pub month: f64,
    pub tokens_today: i64,
    pub tokens_month: i64,
    /// answers of a model without a list price (not in the USD)
    pub unknown_today: i64,
    pub unknown_month: i64,
}

/// One line of a split (model or user).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub name: String,
    #[serde(flatten)]
    pub sums: Sums,
}

/// What the header and its panel show.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    /// a server with `Typ=Anthropic` is set up (else the header shows nothing)
    pub configured: bool,
    #[serde(flatten)]
    pub total: Sums,
    /// the asking user's own share
    pub own: Sums,
    pub by_model: Vec<Line>,
    /// per user: only with the right `einstellungen` (else None)
    pub by_user: Option<Vec<Line>>,
    /// `[KI] Monatslimit` in USD
    pub limit: Option<f64>,
    /// ok, warn (from 80 %), over (from 100 %)
    pub level: &'static str,
    pub price_list: &'static str,
    /// an Admin API key is stored (the key itself never)
    pub admin_key: bool,
    /// start of today and of the month (unix seconds, Europe/Berlin)
    pub today_from: i64,
    pub month_from: i64,
}

/// `[KI] Monatslimit`: a positive amount in USD (`12,50` or `12.50`), else none.
pub fn limit(ini: &ElagerIni) -> Option<f64> {
    let v = ini.get("KI", "Monatslimit")?;
    let x: f64 = v.trim().trim_end_matches('$').trim().replace(',', ".").parse().ok()?;
    (x.is_finite() && x > 0.0).then_some(x)
}

/// The colour of the header: ok, warn from 80 % of the limit, over from 100 %.
pub fn level(month: f64, limit: Option<f64>) -> &'static str {
    match limit {
        Some(l) if l > 0.0 && month >= l => "over",
        Some(l) if l > 0.0 && month >= 0.8 * l => "warn",
        _ => "ok",
    }
}

/// The stored Admin API key (`[KI] AdminKey`), trimmed, if any.
pub fn admin_key(ini: &ElagerIni) -> Option<String> {
    ini.get("KI", "AdminKey").map(|k| k.trim().to_string()).filter(|k| !k.is_empty())
}

/// The name a split shows for an owner: the user name, or the access (`@local` …).
pub fn owner_label(owner: &str) -> String {
    owner.strip_prefix("user:").unwrap_or(owner).to_string()
}

fn sums_of(r: &sqlx::sqlite::SqliteRow) -> Sums {
    Sums {
        today: r.get::<Option<f64>, _>("today").unwrap_or(0.0),
        month: r.get::<Option<f64>, _>("month").unwrap_or(0.0),
        tokens_today: r.get::<Option<i64>, _>("tt").unwrap_or(0),
        tokens_month: r.get::<Option<i64>, _>("tm").unwrap_or(0),
        unknown_today: r.get::<Option<i64>, _>("ut").unwrap_or(0),
        unknown_month: r.get::<Option<i64>, _>("um").unwrap_or(0),
    }
}

/// The sums of the month from `month_from` (today from `today_from`), grouped by
/// `group` (a column name of ours, never input) or all in one line.
async fn grouped(pool: &SqlitePool, today_from: i64, month_from: i64, group: Option<&'static str>, owner: Option<&str>) -> Result<Vec<Line>> {
    let tokens = "(input + output + write_5m + write_1h + cache_read)";
    let (sel, by) = match group {
        Some(g) => (g, format!(" GROUP BY {g} ORDER BY month DESC, {g}")),
        None => ("''", String::new()),
    };
    let sql = format!(
        "SELECT {sel} AS name, SUM(CASE WHEN at >= ?1 THEN usd END) AS today, SUM(usd) AS month, SUM(CASE WHEN at >= ?1 THEN {tokens} END) AS tt, SUM({tokens}) AS tm, \
         SUM(CASE WHEN at >= ?1 AND usd IS NULL THEN 1 ELSE 0 END) AS ut, SUM(CASE WHEN usd IS NULL THEN 1 ELSE 0 END) AS um \
         FROM claude_cost WHERE at >= ?2 AND (?3 IS NULL OR owner = ?3){by}"
    );
    let rows = sqlx::query(&sql).bind(today_from).bind(month_from).bind(owner).fetch_all(pool).await?;
    Ok(rows.iter().map(|r| Line { name: r.get::<Option<String>, _>("name").unwrap_or_default(), sums: sums_of(r) }).collect())
}

/// The figures of the month at `now` for `owner`; the split per user only `with_users`.
pub async fn summary_at(pool: &SqlitePool, now: DateTime<Utc>, owner: &str, with_users: bool, limit: Option<f64>) -> Result<Summary> {
    let (today_from, month_from) = periods(now);
    let total = grouped(pool, today_from, month_from, None, None).await?.into_iter().next().map(|l| l.sums).unwrap_or_default();
    let own = grouped(pool, today_from, month_from, None, Some(owner)).await?.into_iter().next().map(|l| l.sums).unwrap_or_default();
    let by_model = grouped(pool, today_from, month_from, Some("model"), None).await?;
    let by_user = if with_users {
        Some(grouped(pool, today_from, month_from, Some("owner"), None).await?.into_iter().map(|l| Line { name: owner_label(&l.name), sums: l.sums }).collect())
    } else {
        None
    };
    Ok(Summary { configured: true, level: level(total.month, limit), total, own, by_model, by_user, limit, price_list: PRICE_LIST_DATE, admin_key: false, today_from, month_from })
}

/// Is a server with `Typ=Anthropic` set up?
pub fn configured(ini: &ElagerIni) -> bool {
    super::endpoints(ini).iter().any(|e| e.typ == super::ApiKind::Anthropic)
}

/// The figures for the header (`GET /api/ai/costs`).
pub async fn summary(st: &Shared, owner: &str, with_users: bool) -> Result<Summary> {
    let ini = ElagerIni::load(st.elager_ini.clone())?;
    let lim = limit(&ini);
    let (today_from, month_from) = periods(Utc::now());
    if !configured(&ini) {
        return Ok(Summary {
            configured: false,
            total: Sums::default(),
            own: Sums::default(),
            by_model: vec![],
            by_user: None,
            limit: lim,
            level: "ok",
            price_list: PRICE_LIST_DATE,
            admin_key: false,
            today_from,
            month_from,
        });
    }
    let pool = st.chats.pool(st).await?;
    let mut s = summary_at(&pool, Utc::now(), owner, with_users, lim).await?;
    s.admin_key = admin_key(&ini).is_some();
    Ok(s)
}

// ---------------------------------------------------------------------------
// The organization (Claude Console, Usage and Cost Analytics API)
// ---------------------------------------------------------------------------

/// The organization's cost as the Console reports it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Org {
    /// an Admin API key is stored
    pub available: bool,
    pub today: f64,
    pub month: f64,
    /// by model (month, today), largest first
    pub by_model: Vec<OrgLine>,
    /// where complete data ends (`data_refreshed_at`, unix seconds); None: no data yet
    pub refreshed_at: Option<i64>,
    /// when ElagER asked (unix seconds)
    pub fetched_at: Option<i64>,
    /// German message when the Console could not be asked (never the key)
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OrgLine {
    pub name: String,
    pub today: f64,
    pub month: f64,
}

struct Cached {
    at: Instant,
    /// key and address it was asked with (a new key asks again)
    ident: String,
    org: Org,
}

static ORG: LazyLock<Mutex<Option<Cached>>> = LazyLock::new(|| Mutex::new(None));

/// A short fingerprint of key and address (the cache never holds the key).
fn ident(url: &str, key: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(format!("{url}\n{key}").as_bytes());
    h.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Serializes the Console requests: tabs opening the panel at once share one answer.
static ORG_FETCH: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// The organization's figures (cached [`ORG_CACHE`], a failure [`ORG_ERROR_CACHE`]).
/// The Admin API key only goes to the Claude API itself ([`super::claude::DEFAULT_URL`]),
/// never to the address of a configured server (that may be a proxy).
pub async fn org(ini: &ElagerIni) -> Org {
    org_at(ini, super::claude::DEFAULT_URL).await
}

async fn org_at(ini: &ElagerIni, url: &str) -> Org {
    let Some(key) = admin_key(ini) else { return Org::default() };
    let _one = ORG_FETCH.lock().await;
    let now = Utc::now();
    // a new day (Berlin) or another key asks again
    let id = format!("{}:{}", ident(url, &key), periods(now).0);
    if let Some(c) = ORG.lock().ok().and_then(|g| g.as_ref().filter(|c| c.ident == id).map(|c| (c.at, c.org.clone()))) {
        let keep = if c.1.error.is_some() { ORG_ERROR_CACHE } else { ORG_CACHE };
        if c.0.elapsed() < keep {
            return c.1;
        }
    }
    let mut o = match fetch_org(url, &key, None, now).await {
        Ok(o) => o,
        Err(e) => Org { error: Some(super::masked(format!("Claude Console nicht abrufbar: {e:#}"), Some(&key))), ..Default::default() },
    };
    o.available = true;
    o.fetched_at = Some(Utc::now().timestamp());
    if let Ok(mut g) = ORG.lock() {
        *g = Some(Cached { at: Instant::now(), ident: id, org: o.clone() });
    }
    o
}

/// The cost of the organization from `from` on by model: (model → USD, data_refreshed_at).
async fn cost_by_model(c: &anthropic::Client, from: i64) -> Result<(BTreeMap<String, f64>, Option<i64>)> {
    use anthropic::types::beta::organization::analytics::cost::{CostListGroupByItem, CostListParams};
    let start = anthropic::Timestamp::from(std::time::UNIX_EPOCH + Duration::from_secs(from.max(0) as u64));
    let mut out: BTreeMap<String, f64> = BTreeMap::new();
    let mut refreshed = None;
    let mut cursor: Option<String> = None;
    // at most a few pages (1000 rows each): models are few
    for _ in 0..10 {
        let mut p = CostListParams::builder().starting_at(start).build().group_by(vec![CostListGroupByItem::from("model")]).limit(1000);
        if let Some(c) = cursor.take() {
            p = p.page(c);
        }
        let page = c.beta().organization().analytics().cost().list(p).await.map_err(|e| anyhow!("{e}"))?;
        refreshed = refreshed.or_else(|| page.data_refreshed_at().and_then(|t| t.to_system_time()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64));
        for item in page.iter() {
            // cents as a decimal string; a row we cannot read is left out, not guessed
            let Ok(cents) = item.cost.amount.trim().parse::<f64>() else { continue };
            if !cents.is_finite() {
                continue;
            }
            let model = item.group.model.clone().unwrap_or_else(|| "–".to_string());
            *out.entry(model).or_default() += cents / 100.0;
        }
        match page.next_cursor() {
            Some(n) => cursor = Some(n.to_string()),
            None => break,
        }
    }
    Ok((out, refreshed))
}

/// Asks the Console for today and the month (Berlin) at `now`.
pub async fn fetch_org(url: &str, key: &str, ca: Option<std::path::PathBuf>, now: DateTime<Utc>) -> Result<Org> {
    let c = super::claude::client_for(url, key, ca, ORG_TIMEOUT)?;
    let (today_from, month_from) = periods(now);
    // without a bucket width the Console rounds both ends down to the hour: a range
    // younger than an hour is empty, not asked (0 so far)
    let young = |from: i64| now.timestamp() - from < 3600;
    let (month, refreshed) = if young(month_from) { (BTreeMap::new(), None) } else { cost_by_model(&c, month_from).await? };
    let (today, _) = if young(today_from) { (BTreeMap::new(), None) } else { cost_by_model(&c, today_from).await? };
    let mut by_model: Vec<OrgLine> = month.iter().map(|(m, v)| OrgLine { name: m.clone(), month: *v, today: today.get(m).copied().unwrap_or(0.0) }).collect();
    for (m, v) in &today {
        if !month.contains_key(m) {
            by_model.push(OrgLine { name: m.clone(), month: 0.0, today: *v });
        }
    }
    by_model.sort_by(|a, b| b.month.total_cmp(&a.month).then_with(|| a.name.cmp(&b.name)));
    Ok(Org {
        available: true,
        today: today.values().sum(),
        month: month.values().sum(),
        by_model,
        refreshed_at: refreshed,
        fetched_at: None,
        error: None,
    })
}

#[cfg(test)]
pub(crate) fn clear_org_cache() {
    if let Ok(mut g) = ORG.lock() {
        *g = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn utc(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn prices_per_model_with_cache_tokens() {
        let u = Usage { input: 1_000_000, output: 1_000_000, write_5m: 1_000_000, write_1h: 1_000_000, cache_read: 1_000_000 };
        assert!(close(cost_usd("claude-opus-5-5", &u).unwrap(), 4.0 + 20.0 + 5.0 + 8.0 + 0.20));
        assert!(close(cost_usd("claude-sonnet-5-5", &u).unwrap(), 2.0 + 10.0 + 2.5 + 4.0 + 0.10));
        // Haiku: 5 MTok prompt is above 100K, the long price
        assert!(close(cost_usd("claude-haiku-5-5", &u).unwrap(), 0.5 + 2.5 + 0.625 + 1.0 + 0.05));
        let small = Usage { input: 40_000, output: 2_000, write_5m: 50_000, write_1h: 0, cache_read: 10_000 };
        assert_eq!(small.prompt(), 100_000);
        assert!(close(cost_usd("claude-haiku-5-5", &small).unwrap(), (40_000.0 * 0.10 + 2_000.0 * 0.50 + 50_000.0 * 0.125 + 10_000.0 * 0.01) / 1e6), "exactly 100K: the normal price");
        // a dated id is the same model, a longer name is not
        assert!(close(cost_usd("Claude-Opus-5-5-20261201", &u).unwrap(), cost_usd("claude-opus-5-5", &u).unwrap()));
        assert!(close(cost_usd("claude-opus-5", &Usage { input: 1_000_000, ..Default::default() }).unwrap(), 5.0), "Opus 5 is not Opus 5.5");
        assert!(cost_usd("claude-opus-5-50", &u).is_none());
        assert!(cost_usd("claude-opus-5-5-x", &u).is_none());
        assert!(cost_usd("gpt-4o", &u).is_none(), "unknown: no price");
        assert!(close(cost_usd("claude-opus-5-5", &Usage::default()).unwrap(), 0.0));
    }

    #[test]
    fn usage_from_the_reply() {
        let u = Usage::from_json(&json!({"input_tokens": 10, "output_tokens": 5, "cache_creation_input_tokens": 300, "cache_read_input_tokens": 7,
            "cache_creation": {"ephemeral_5m_input_tokens": 100, "ephemeral_1h_input_tokens": 200}}));
        assert_eq!(u, Usage { input: 10, output: 5, write_5m: 100, write_1h: 200, cache_read: 7 });
        let u = Usage::from_json(&json!({"input_tokens": 10, "output_tokens": 5, "cache_creation_input_tokens": 300}));
        assert_eq!((u.write_5m, u.write_1h), (300, 0), "no split: all as 5 minutes");
        let u = Usage::from_json(&json!({"input_tokens": 1, "output_tokens": 1, "cache_creation_input_tokens": 300, "cache_creation": {"ephemeral_5m_input_tokens": 1, "ephemeral_1h_input_tokens": 1}}));
        assert_eq!((u.write_5m, u.write_1h), (300, 0), "a split that does not add up is not trusted");
        assert_eq!(Usage::from_json(&J::Null), Usage::default());
        assert_eq!(Usage::from_json(&json!({"input_tokens": -3})).input, 0);
    }

    #[test]
    fn a_fallback_counts_every_attempt_at_its_own_price() {
        let u = json!({"input_tokens": 100, "output_tokens": 50, "iterations": [
            {"type": "message", "model": "claude-opus-5-5", "input_tokens": 100, "output_tokens": 20},
            {"type": "fallback_message", "model": "claude-opus-4-8", "input_tokens": 100, "output_tokens": 50}
        ]});
        let a = attempts("claude-opus-4-8", &u);
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].0, "claude-opus-5-5");
        assert_eq!(a[0].1.output, 20);
        assert!(close(cost_usd(&a[1].0, &a[1].1).unwrap(), (100.0 * 5.0 + 50.0 * 25.0) / 1e6));
        // without iterations: the top-level usage with the reply's model
        let a = attempts("claude-sonnet-5-5", &json!({"input_tokens": 7, "output_tokens": 3}));
        assert_eq!(a, vec![("claude-sonnet-5-5".to_string(), Usage { input: 7, output: 3, ..Default::default() })]);
        // an iteration without a model is the reply's
        assert_eq!(attempts("m", &json!({"iterations": [{"input_tokens": 1}]}))[0].0, "m");
    }

    #[test]
    fn berlin_days_and_months() {
        // winter: CET
        assert_eq!(berlin_offset(utc("2026-01-15T12:00:00Z")), 3600);
        // summer: CEST, switches on the last Sundays (2026-03-29, 2026-10-25) at 01:00 UTC
        assert_eq!(berlin_offset(utc("2026-03-29T00:59:59Z")), 3600);
        assert_eq!(berlin_offset(utc("2026-03-29T01:00:00Z")), 7200);
        assert_eq!(berlin_offset(utc("2026-10-25T00:59:59Z")), 7200);
        assert_eq!(berlin_offset(utc("2026-10-25T01:00:00Z")), 3600);
        // 23:30 UTC on 31 December is already the new year in Berlin
        let (day, month) = periods(utc("2026-12-31T23:30:00Z"));
        assert_eq!(day, utc("2026-12-31T23:00:00Z").timestamp());
        assert_eq!(month, utc("2026-12-31T23:00:00Z").timestamp());
        // summer day, month started in summer time
        let (day, month) = periods(utc("2026-07-10T10:00:00Z"));
        assert_eq!(day, utc("2026-07-09T22:00:00Z").timestamp());
        assert_eq!(month, utc("2026-06-30T22:00:00Z").timestamp());
        // the day after the switch back; the month started in summer time
        let (day, month) = periods(utc("2026-10-26T08:00:00Z"));
        assert_eq!(day, utc("2026-10-25T23:00:00Z").timestamp());
        assert_eq!(month, utc("2026-09-30T22:00:00Z").timestamp());
        // the switch day itself starts in summer time
        assert_eq!(periods(utc("2026-10-25T12:00:00Z")).0, utc("2026-10-24T22:00:00Z").timestamp());
    }

    #[test]
    fn threshold_colours() {
        assert_eq!(level(100.0, None), "ok");
        assert_eq!(level(7.99, Some(10.0)), "ok");
        assert_eq!(level(8.0, Some(10.0)), "warn");
        assert_eq!(level(9.99, Some(10.0)), "warn");
        assert_eq!(level(10.0, Some(10.0)), "over");
        assert_eq!(level(25.0, Some(10.0)), "over");
        assert_eq!(level(5.0, Some(0.0)), "ok");
    }

    fn ini(text: &str) -> ElagerIni {
        super::super::tests::ini(text)
    }

    #[test]
    fn limit_and_admin_key_from_the_settings() {
        assert_eq!(limit(&ini("[KI]\nMonatslimit=12,50\n")), Some(12.5));
        assert_eq!(limit(&ini("[KI]\nMonatslimit= 30 $\n")), Some(30.0));
        assert_eq!(limit(&ini("[KI]\nMonatslimit=\n")), None);
        assert_eq!(limit(&ini("[KI]\nMonatslimit=0\n")), None);
        assert_eq!(limit(&ini("[KI]\nMonatslimit=viel\n")), None);
        assert_eq!(admin_key(&ini("[KI]\nAdminKey= sk-ant-admin-x \n")).as_deref(), Some("sk-ant-admin-x"));
        assert_eq!(admin_key(&ini("[KI]\nAdminKey=\n")), None);
        assert!(!configured(&ini("[KI Lokal]\nUrl=http://a/v1\nModell=m\n")));
        assert!(configured(&ini("[KI Claude]\nTyp=Anthropic\nApiKey=k\nModell1=claude-opus-5-5\n")));
    }

    async fn pool(dir: &std::path::Path) -> SqlitePool {
        super::super::store::open(&dir.join("chat.sqlite")).await.unwrap()
    }

    #[tokio::test]
    async fn today_and_month_in_berlin_time() {
        let dir = tempfile::tempdir().unwrap();
        let p = pool(dir.path()).await;
        let now = utc("2026-12-01T10:00:00Z");
        let u = Usage { input: 1_000_000, ..Default::default() };
        let at = |s: &str| utc(s).timestamp();
        // 30 Nov 23:30 Berlin (22:30 UTC): last month
        record(&p, at("2026-11-30T22:30:00Z"), "user:anna", "claude-opus-5-5", "chat", &u, Some(4.0)).await.unwrap();
        // 1 Dec 00:30 Berlin (23:30 UTC on 30 Nov): today and this month
        record(&p, at("2026-11-30T23:30:00Z"), "user:anna", "claude-opus-5-5", "chat", &u, Some(4.0)).await.unwrap();
        record(&p, at("2026-12-01T09:00:00Z"), "user:bert", "claude-sonnet-5-5", "beleg", &u, Some(2.0)).await.unwrap();
        record(&p, at("2026-12-01T09:30:00Z"), "@system", "claude-neu-9", "beleg", &u, None).await.unwrap();
        let s = summary_at(&p, now, "user:anna", true, Some(7.0)).await.unwrap();
        assert!(close(s.total.today, 6.0) && close(s.total.month, 6.0), "{s:?}");
        assert_eq!(s.total.tokens_today, 3_000_000);
        assert_eq!((s.total.unknown_today, s.total.unknown_month), (1, 1));
        assert!(close(s.own.today, 4.0) && close(s.own.month, 4.0));
        assert_eq!(s.level, "warn", "6 of 7 USD");
        assert_eq!(s.by_model.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["claude-opus-5-5", "claude-sonnet-5-5", "claude-neu-9"]);
        let users = s.by_user.unwrap();
        assert_eq!(users.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["anna", "bert", "@system"]);
        // later in the month: today is empty, the month keeps them
        let s = summary_at(&p, utc("2026-12-20T10:00:00Z"), "user:anna", false, None).await.unwrap();
        assert!(close(s.total.today, 0.0) && close(s.total.month, 6.0));
        assert!(s.by_user.is_none());
        assert_eq!(s.level, "ok");
        // rows older than KEEP_DAYS go, the others stay
        assert_eq!(purge(&p, at("2026-11-30T23:00:00Z") + KEEP_DAYS * 86_400).await.unwrap(), 1);
        assert!(close(summary_at(&p, now, "user:anna", false, None).await.unwrap().total.month, 6.0));
    }

    /// A stand-in for the Console's cost report: rows by model; the first page
    /// points to a second one; records the query and the credential it got.
    async fn console(seen: std::sync::Arc<Mutex<Vec<(String, String)>>>) -> String {
        use axum::{extract::RawQuery, http::HeaderMap, routing::get, Json, Router};
        let row = |model: &str, cents: &str| {
            json!({"starting_at": "2026-12-01T00:00:00Z", "ending_at": "2026-12-22T10:00:00Z",
                "group": {"model": model, "actor": null, "actor_type": null, "agent_id": null, "api_key_id": null, "claude_project_id": null, "claude_tag_category": null,
                    "claude_tag_user_id": null, "context_window": null, "cost_type": null, "deployment_id": null, "environment_id": null, "inference_geo": null,
                    "organization_id": null, "product": null, "rbac_group_id": null, "service_tier": null, "session_id": null, "slack_channel_id": null, "speed": null,
                    "tags": null, "token_type": null, "user_profile_id": null, "workspace_id": null},
                "cost": {"amount": cents, "currency": "USD", "list_amount": cents, "requests": 3}})
        };
        let app = Router::new().route(
            "/v1/organizations/analytics/cost",
            get(move |RawQuery(q): RawQuery, h: HeaderMap| {
                let seen = seen.clone();
                let (r1, r2, r3) = (row("claude-opus-5-5", "1234.5"), row("claude-haiku-5-5", "50"), row("claude-opus-5-5", "100"));
                async move {
                    let q = q.unwrap_or_default();
                    let auth = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                    seen.lock().unwrap().push((q.clone(), auth));
                    let today = q.contains("starting_at=2026-12-21T23");
                    Json(if today {
                        json!({"data": [r3], "has_more": false, "next_page": null, "data_refreshed_at": "2026-12-22T06:00:00Z"})
                    } else if q.contains("page=p2") {
                        json!({"data": [r2], "has_more": false, "next_page": null, "data_refreshed_at": "2026-12-22T06:00:00Z"})
                    } else {
                        json!({"data": [r1], "has_more": true, "next_page": "p2", "data_refreshed_at": "2026-12-22T06:00:00Z"})
                    })
                }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        format!("http://127.0.0.1:{port}")
    }

    #[tokio::test]
    async fn the_organization_from_the_console_mock() {
        let seen: std::sync::Arc<Mutex<Vec<(String, String)>>> = Default::default();
        let url = console(seen.clone()).await;
        let o = fetch_org(&url, "sk-ant-admin-test", None, utc("2026-12-22T10:00:00Z")).await.unwrap();
        assert!(close(o.month, 12.345 + 0.5), "{o:?}");
        assert!(close(o.today, 1.0), "{o:?}");
        assert_eq!(o.by_model[0].name, "claude-opus-5-5");
        assert!(close(o.by_model[0].today, 1.0));
        assert_eq!(o.refreshed_at, Some(utc("2026-12-22T06:00:00Z").timestamp()));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 3, "two pages for the month, one for today: {seen:?}");
        // month from 1 Dec 00:00 Berlin, today from 22 Dec 00:00 Berlin, grouped by model
        assert!(seen[0].0.contains("starting_at=2026-11-30T23"), "{}", seen[0].0);
        assert!(seen[0].0.contains("model"), "{}", seen[0].0);
        assert!(seen.iter().all(|(_, a)| a == "Bearer sk-ant-admin-test"));
    }

    #[tokio::test]
    async fn the_admin_key_never_shows() {
        // a Console that refuses and echoes the key
        use axum::{http::StatusCode, routing::get, Json, Router};
        let app = Router::new().route(
            "/v1/organizations/analytics/cost",
            get(|| async { (StatusCode::UNAUTHORIZED, Json(json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid key sk-ant-admin-geheim"}}))) }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        clear_org_cache();
        let i = ini(&format!("[KI]\nAdminKey=sk-ant-admin-geheim\n[KI Claude]\nTyp=Anthropic\nUrl=http://127.0.0.1:{port}\nApiKey=k\nModell1=claude-opus-5-5\n"));
        let o = org_at(&i, &format!("http://127.0.0.1:{port}")).await;
        let shown = serde_json::to_string(&o).unwrap();
        assert!(o.available && o.error.is_some(), "{shown}");
        assert!(!shown.contains("sk-ant-admin-geheim"), "{shown}");
        // without a key: nothing asked, not available
        assert!(!org(&ini("[KI Claude]\nTyp=Anthropic\nApiKey=k\n")).await.available);
        clear_org_cache();
    }
}
