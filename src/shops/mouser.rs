// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Mouser Search API v1 (api.mouser.com, OpenAPI description
//! `https://api.mouser.com/api/docs/v1`).
//!
//! - Access: the key of the **Search API** (not the Cart/Order key) as query
//!   parameter `apiKey`. Because it travels in the address, ElagER never shows
//!   the address of a call and replaces the key in every error text
//!   ([`Client::redact`]); it is never logged and never returned.
//! - Calls: `POST <base>/api/v1/search/keyword` (body
//!   `{"SearchByKeywordRequest": {"keyword", "records" (≤ 50), "startingRecord"}}`)
//!   and `POST <base>/api/v1/search/partnumber` (body `{"SearchByPartRequest":
//!   {"mouserPartNumber", "partSearchOptions": "Exact"}}`, one number of 3–40
//!   characters; Mouser part number or manufacturer part number). Both answer
//!   `{"Errors": [...], "SearchResults": {"NumberOfResult", "Parts": [MouserPart]}}`.
//! - Prices: `PriceBreaks[]` with `Quantity`, `Price` (a text formatted in the
//!   account's locale, e.g. "0,123 €" or "$0.12"), `Currency` and, in the
//!   description, `RawPrice` (a number; not always sent). The Search API has
//!   no currency parameter: currency and country are those chosen when the key
//!   was requested. ElagER keeps the currency; offers are stored only in euro.
//! - Limits: 30 calls a minute and 1000 a day (Mouser's Search API page).
//!   Mouser sends no counters in its answers: ElagER counts its calls per day,
//!   refuses calls past `[Mouser] Tageslimit`, spaces calls by
//!   [`MIN_INTERVAL`], waits once for a short `Retry-After` of a 429 and stops
//!   until just after midnight when Mouser reports the daily limit. Answers are kept
//!   [`CACHE_TTL`] (24 h); a refresh asks Mouser again.
//! - Host: only `api.mouser.com`; no address of the user's choice.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde::Serialize;
use serde_json::{json, Value as J};

pub use super::Usage;
use super::{env, ini_num as num, roll_day, suggest, PriceBreak, Product, SearchResult, ShopClient, Variation};
use crate::domain::DomainError;
use crate::settings::ElagerIni;

pub const SHOP: &str = "mouser";
pub const BASE: &str = "https://api.mouser.com";
/// Mouser's daily limit of the Search API.
pub const DAILY_LIMIT: u32 = 1000;
/// Time limit of one call.
pub const TIMEOUT: Duration = Duration::from_secs(20);
/// Least time between two calls: below Mouser's 30 a minute.
pub const MIN_INTERVAL: Duration = Duration::from_millis(2100);
/// A `Retry-After` up to this long is waited for once.
pub const MAX_WAIT: Duration = Duration::from_secs(10);
/// How long an answer is reused.
pub const CACHE_TTL: Duration = Duration::from_secs(24 * 3600);
/// Most answers kept.
const CACHE_MAX: usize = 500;
/// Most products of one search (Mouser: 50).
pub const MAX_LIMIT: usize = 50;
/// Longest search text ElagER sends.
pub const MAX_KEYWORDS: usize = 250;
/// Length of a part number (Mouser: 3–40 characters).
pub const PART_NO_LEN: std::ops::RangeInclusive<usize> = 3..=40;
/// Calls a nightly refresh makes at most by default (`[Mouser] AbgleichMax`).
pub const NIGHTLY_MAX: u32 = 200;
/// Environment variable that wins over the elager.ini.
pub const ENV_KEY: &str = "ELAGER_MOUSER_KEY";

/// The settings of `[Mouser]` (the key only inside, never serialised).
#[derive(Clone)]
pub struct Config {
    key: String,
    pub base: String,
    /// own daily limit (`[Mouser] Tageslimit`)
    pub daily_limit: u32,
    pub(crate) min_interval: Duration,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config").field("key", &"…").field("base", &self.base).field("daily_limit", &self.daily_limit).finish()
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: the address of the mock server instead of Mouser (never the real API).
    pub(crate) static TEST_BASE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// What `[Mouser]` says, without the key: for the status and the nightly job.
#[derive(Debug, Clone, Serialize)]
pub struct Settings {
    pub configured: bool,
    pub from_env: bool,
    pub daily_limit: u32,
    /// nightly refresh switched on (`[Mouser] Abgleich`)
    pub nightly: bool,
    /// hour of the nightly refresh (local time)
    pub nightly_hour: u32,
    /// calls a nightly refresh makes at most
    pub nightly_max: u32,
}

/// The key: the environment wins over the elager.ini.
fn key(ini: &ElagerIni) -> (String, bool) {
    match env(ENV_KEY) {
        Some(k) => (k, true),
        None => (ini.get("Mouser", "ApiKey").map(|s| s.trim().to_string()).unwrap_or_default(), false),
    }
}

pub fn settings(ini: &ElagerIni) -> Settings {
    let (k, from_env) = key(ini);
    Settings {
        configured: !k.is_empty(),
        from_env,
        daily_limit: num(ini.get("Mouser", "Tageslimit"), DAILY_LIMIT, 100_000),
        nightly: ini.flag("Mouser", "Abgleich"),
        nightly_hour: num(ini.get("Mouser", "AbgleichStunde"), 3, 23),
        nightly_max: num(ini.get("Mouser", "AbgleichMax"), NIGHTLY_MAX, 100_000),
    }
}

/// The configuration, or None without a key.
pub fn config(ini: &ElagerIni) -> Option<Config> {
    let (key, _) = key(ini);
    if key.is_empty() {
        return None;
    }
    #[allow(unused_mut)]
    let mut base = BASE.to_string();
    #[allow(unused_mut)]
    let mut min_interval = MIN_INTERVAL;
    #[cfg(test)]
    if let Some(b) = TEST_BASE.with(|t| t.borrow().clone()) {
        base = b;
        min_interval = Duration::ZERO;
    }
    Some(Config { key, base, daily_limit: settings(ini).daily_limit, min_interval })
}

/// The configuration or a clear refusal.
pub fn require(ini: &ElagerIni) -> Result<Config> {
    config(ini).ok_or_else(|| crate::domain::conflict("Mouser ist nicht eingerichtet: den Schlüssel der Mouser Search API unter Einstellungen → ElageR.ini → [Mouser] ApiKey eintragen (Handbuch „Händler-Schnittstellen“)"))
}

// ---------------------------------------------------------------------------
// Shared state: counters, cache (per API address and key)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Inner {
    usage: Usage,
    cache: HashMap<String, (Instant, J)>,
    last_call: Option<Instant>,
    last_refresh: Option<super::apply::RefreshReport>,
}

type Slot = Arc<tokio::sync::Mutex<Inner>>;

/// The state of one key (by its fingerprint: the key itself is kept nowhere else).
fn slot(cfg: &Config) -> Slot {
    static SLOTS: OnceLock<std::sync::Mutex<HashMap<String, Slot>>> = OnceLock::new();
    let key = format!("{}|{}", cfg.base, crate::settings::fingerprint(cfg.key.as_bytes()));
    SLOTS.get_or_init(Default::default).lock().unwrap().entry(key).or_default().clone()
}

/// Status for the settings page (no key).
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    #[serde(flatten)]
    pub settings: Settings,
    pub usage: Usage,
    pub last_refresh: Option<super::apply::RefreshReport>,
}

pub async fn status(ini: &ElagerIni) -> Status {
    let settings = settings(ini);
    let Some(cfg) = config(ini) else {
        return Status { settings, usage: Usage::default(), last_refresh: None };
    };
    let s = slot(&cfg);
    let mut g = s.lock().await;
    roll_day(&mut g.usage);
    Status { settings, usage: g.usage.clone(), last_refresh: g.last_refresh.clone() }
}

/// Keeps the report of the last refresh for the status.
pub(crate) async fn remember_refresh(cfg: &Config, r: &super::apply::RefreshReport) {
    slot(cfg).lock().await.last_refresh = Some(r.clone());
}

/// Calls still allowed today.
pub async fn calls_left(cfg: &Config) -> u32 {
    let s = slot(cfg);
    let mut g = s.lock().await;
    roll_day(&mut g.usage);
    if g.usage.blocked_until.is_some_and(|b| b > chrono::Local::now()) {
        return 0;
    }
    cfg.daily_limit.saturating_sub(g.usage.calls)
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

pub struct Client {
    cfg: Config,
    slot: Slot,
}

/// Mouser's error texts (`Errors[].Message`, else `Code`), else the start of the body.
fn error_text(body: &[u8]) -> String {
    let v: Option<J> = serde_json::from_slice(body).ok();
    let t = v.as_ref().and_then(|v| errors_text(v)).or_else(|| v.as_ref().and_then(|v| s(v, "Message").or_else(|| s(v, "message")))).unwrap_or_else(|| String::from_utf8_lossy(&body[..body.len().min(300)]).trim().to_string());
    t.chars().take(300).collect()
}

/// The texts of `Errors` (None when there are none).
fn errors_text(v: &J) -> Option<String> {
    let parts: Vec<String> = v.get("Errors").and_then(J::as_array)?.iter().filter_map(|e| s(e, "Message").or_else(|| s(e, "Code"))).collect();
    (!parts.is_empty()).then(|| parts.join(" – "))
}

/// What an error of Mouser's means.
#[derive(Debug, PartialEq)]
enum Refusal {
    /// the key is wrong, unknown or not the Search API key
    Key,
    /// too many calls (`daily`: of the day)
    Limit { daily: bool },
    Other,
}

fn refusal(text: &str) -> Refusal {
    let t = text.to_ascii_lowercase();
    let calls = ["call", "request", "limit", "quota"].iter().any(|w| t.contains(w));
    if ["too many", "toomany", "rate limit", "ratelimit", "quota", "limit reached"].iter().any(|w| t.contains(w)) || (t.contains("exceed") && calls) {
        Refusal::Limit { daily: t.contains("day") || t.contains("daily") }
    } else if ["identifier", "api key", "apikey", "unauthori", "not authori", "invalid key", "forbidden"].iter().any(|w| t.contains(w)) {
        Refusal::Key
    } else {
        Refusal::Other
    }
}

/// `text` with every `needle` replaced, ASCII case ignored (an echo of the key
/// in other case, lower-case percent escapes).
fn replace_ci(text: &str, needle: &str, with: &str) -> String {
    if needle.is_empty() {
        return text.to_string();
    }
    let (hay, pat) = (text.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    // ASCII lower-casing keeps byte offsets, so the positions fit `text`
    for (i, _) in hay.match_indices(&pat) {
        if i < last {
            continue;
        }
        out.push_str(&text[last..i]);
        out.push_str(with);
        last = i + pat.len();
    }
    out.push_str(&text[last..]);
    out
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

fn form(v: &str) -> String {
    percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// The next local midnight (Mouser's daily limit gives no time).
fn tomorrow() -> chrono::DateTime<chrono::Local> {
    let d = crate::domain::today().succ_opt().unwrap_or_else(crate::domain::today);
    d.and_hms_opt(0, 5, 0).and_then(|t| t.and_local_timezone(chrono::Local).earliest()).unwrap_or_else(|| chrono::Local::now() + chrono::Duration::hours(24))
}

impl Client {
    pub fn new(cfg: Config) -> Client {
        let slot = slot(&cfg);
        Client { cfg, slot }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// `text` without the key (plain and percent-encoded): error texts of the
    /// connection may contain the address of the call.
    pub fn redact(&self, text: &str) -> String {
        let mut t = text.to_string();
        for k in [self.cfg.key.clone(), form(&self.cfg.key)] {
            t = replace_ci(&t, &k, "***");
        }
        t
    }

    /// The connection test: one part number search, asked fresh (counts as a
    /// call). Proves the key; answers the currency of the prices.
    pub async fn test(&self) -> Result<String> {
        let r = self.part_search("NE555P", true).await;
        let mut g = self.slot.lock().await;
        match &r {
            Ok(_) => g.usage.last_error = None,
            Err(e) => g.usage.last_error = Some(format!("{e:#}")),
        }
        drop(g);
        let v = r?;
        Ok(parts(&v).iter().filter_map(parse_part).map(|p| p.currency).find(|c| !c.is_empty()).unwrap_or_default())
    }

    /// One call, counted, throttled, with the limits (429 or Mouser's error
    /// texts). `path` starts with `/api/v1/`.
    async fn call(&self, g: &mut Inner, path: &str, body: &J) -> Result<J> {
        let mut waited = false;
        loop {
            roll_day(&mut g.usage);
            if let Some(b) = g.usage.blocked_until.filter(|b| *b > chrono::Local::now()) {
                return Err(DomainError::Busy(format!("Mouser: Tageslimit erreicht – wieder ab {}", b.format("%d.%m.%Y %H:%M"))).into());
            }
            if g.usage.calls >= self.cfg.daily_limit {
                return Err(DomainError::Busy(format!("Mouser: Tageslimit von ElagER erreicht ({} Abfragen, [Mouser] Tageslimit) – morgen wieder", self.cfg.daily_limit)).into());
            }
            if let Some(last) = g.last_call {
                let next = last + self.cfg.min_interval;
                if next > Instant::now() {
                    tokio::time::sleep_until(next.into()).await;
                }
            }
            let headers = vec![("accept".to_string(), "application/json".to_string()), ("content-type".to_string(), "application/json".to_string())];
            // the key only here, in the address of the call
            let url = format!("{}{path}?apiKey={}", self.cfg.base, form(&self.cfg.key));
            g.last_call = Some(Instant::now());
            g.usage.calls += 1;
            let r = crate::httpc::exchange("POST", &url, &headers, serde_json::to_vec(body)?, crate::httpc::Opts::timeout(TIMEOUT)).await;
            drop(url);
            let (status, head, resp) = r.map_err(|e| {
                let m = format!("Mouser nicht erreichbar: {}", self.redact(&format!("{e:#}")));
                g.usage.last_error = Some(m.clone());
                crate::domain::conflict(m)
            })?;
            let text = || self.redact(&error_text(&resp));
            let limit = |g: &mut Inner, daily: bool, after: Option<u64>, text: String| -> anyhow::Error {
                let m = if daily {
                    let until = after.filter(|a| *a > 120).map(|a| chrono::Local::now() + chrono::Duration::seconds(a as i64)).unwrap_or_else(tomorrow);
                    g.usage.blocked_until = Some(until);
                    format!("Mouser: Tageslimit erreicht ({text}) – wieder ab {}", until.format("%d.%m.%Y %H:%M"))
                } else {
                    format!("Mouser: zu viele Abfragen in kurzer Zeit ({text}) – in {} s noch einmal versuchen", after.unwrap_or(60))
                };
                g.usage.last_error = Some(m.clone());
                DomainError::Busy(m).into()
            };
            match status {
                200..=299 => {
                    let v: J = serde_json::from_slice(&resp).map_err(|_| anyhow!("Mouser: Antwort ist kein JSON"))?;
                    // Mouser answers refusals with 200 and `Errors`
                    if parts(&v).is_empty() {
                        if let Some(t) = errors_text(&v).map(|t| self.redact(&t)) {
                            let e = match refusal(&t) {
                                Refusal::Limit { daily } => limit(g, daily, None, t),
                                Refusal::Key => {
                                    let m = format!("Mouser lehnt den Schlüssel ab ({t}) – den Schlüssel der Search API eintragen, nicht den der Cart/Order API");
                                    g.usage.last_error = Some(m.clone());
                                    crate::domain::conflict(m)
                                }
                                Refusal::Other => {
                                    let m = format!("Mouser: {t}");
                                    g.usage.last_error = Some(m.clone());
                                    crate::domain::invalid(m)
                                }
                            };
                            return Err(e);
                        }
                    }
                    g.usage.last_ok = Some(chrono::Local::now());
                    g.usage.last_error = None;
                    return Ok(v);
                }
                429 => {
                    let t = text();
                    let after = header(&head, "retry-after").and_then(|v| v.parse::<u64>().ok());
                    let daily = matches!(refusal(&t), Refusal::Limit { daily: true }) || after.is_some_and(|a| a > 120);
                    if !daily && !waited && after.is_some_and(|a| Duration::from_secs(a) <= MAX_WAIT) {
                        waited = true;
                        tokio::time::sleep(Duration::from_secs(after.unwrap_or(1).max(1))).await;
                        continue;
                    }
                    return Err(limit(g, daily, after, t));
                }
                401 | 403 => {
                    let t = text();
                    let m = format!("Mouser lehnt den Schlüssel ab (HTTP {status}: {t}) – den Schlüssel der Search API eintragen, nicht den der Cart/Order API");
                    g.usage.last_error = Some(m.clone());
                    return Err(crate::domain::conflict(m));
                }
                _ => {
                    let m = format!("Mouser antwortet mit HTTP {status}: {}", text());
                    g.usage.last_error = Some(m.clone());
                    return Err(match status {
                        400 => crate::domain::invalid(m),
                        404 => crate::domain::not_found(m),
                        _ => crate::domain::conflict(m),
                    });
                }
            }
        }
    }

    /// Answer from the cache (younger than [`CACHE_TTL`]).
    fn cached(g: &Inner, key: &str) -> Option<J> {
        g.cache.get(key).filter(|(t, _)| t.elapsed() < CACHE_TTL).map(|(_, v)| v.clone())
    }

    fn store(g: &mut Inner, key: String, v: &J) {
        if g.cache.len() >= CACHE_MAX {
            g.cache.retain(|_, (t, _)| t.elapsed() < CACHE_TTL);
            while g.cache.len() >= CACHE_MAX {
                let Some(oldest) = g.cache.iter().min_by_key(|(_, (t, _))| *t).map(|(k, _)| k.clone()) else { break };
                g.cache.remove(&oldest);
            }
        }
        g.cache.insert(key, (Instant::now(), v.clone()));
    }

    /// Keyword search (part number, description, manufacturer), at most
    /// `limit` (1–50) products. `force` asks Mouser even when the answer is cached.
    pub async fn search(&self, q: &str, limit: usize, force: bool) -> Result<SearchResult> {
        let q: String = q.split_whitespace().collect::<Vec<_>>().join(" ");
        if q.is_empty() {
            return Err(crate::domain::invalid("Suchbegriff fehlt"));
        }
        if q.chars().count() > MAX_KEYWORDS {
            return Err(crate::domain::invalid(format!("Suchbegriff zu lang (höchstens {MAX_KEYWORDS} Zeichen)")));
        }
        let limit = limit.clamp(1, MAX_LIMIT);
        let key = format!("kw|{limit}|{}", q.to_lowercase());
        let mut g = self.slot.lock().await;
        let (v, cached) = match Self::cached(&g, &key).filter(|_| !force) {
            Some(v) => (v, true),
            None => {
                let body = json!({"SearchByKeywordRequest": {"keyword": q, "records": limit, "startingRecord": 0}});
                let v = self.call(&mut g, "/api/v1/search/keyword", &body).await?;
                Self::store(&mut g, key, &v);
                (v, false)
            }
        };
        drop(g);
        let mut r = parse_search(&v, &q);
        r.cached = cached;
        r.products.truncate(limit);
        Ok(r)
    }

    /// The raw answer of an exact part number search (cached unless `force`).
    async fn part_search(&self, nr: &str, force: bool) -> Result<J> {
        let key = format!("pn|{}", nr.to_lowercase());
        let mut g = self.slot.lock().await;
        if let Some(v) = Self::cached(&g, &key).filter(|_| !force) {
            return Ok(v);
        }
        let body = json!({"SearchByPartRequest": {"mouserPartNumber": nr, "partSearchOptions": "Exact"}});
        let v = self.call(&mut g, "/api/v1/search/partnumber", &body).await?;
        Self::store(&mut g, key, &v);
        Ok(v)
    }

    /// Details of one product by Mouser part number (best) or manufacturer
    /// part number (the first match).
    pub async fn details(&self, number: &str, force: bool) -> Result<Product> {
        let nr = number.trim();
        if nr.is_empty() {
            return Err(crate::domain::invalid("Bestellnummer fehlt"));
        }
        // one number: a `|` would ask for several
        if !PART_NO_LEN.contains(&nr.chars().count()) || nr.contains('|') {
            return Err(crate::domain::invalid(format!("Mouser sucht Bestellnummern mit {} bis {} Zeichen, ohne „|“", PART_NO_LEN.start(), PART_NO_LEN.end())));
        }
        let v = self.part_search(nr, force).await?;
        pick(&v, nr).ok_or_else(|| crate::domain::not_found(format!("Mouser kennt „{nr}“ nicht")))
    }
}

impl ShopClient for Client {
    fn shop(&self) -> &'static str {
        SHOP
    }
    fn name(&self) -> &'static str {
        "Mouser"
    }
    async fn details(&self, number: &str, force: bool) -> Result<Product> {
        Client::details(self, number, force).await
    }
    async fn calls_left(&self) -> u32 {
        calls_left(&self.cfg).await
    }
    async fn remember_refresh(&self, r: &super::apply::RefreshReport) {
        remember_refresh(&self.cfg, r).await
    }
}

// ---------------------------------------------------------------------------
// Parsing (field names of the v1 OpenAPI description)
// ---------------------------------------------------------------------------

fn s(v: &J, k: &str) -> Option<String> {
    v.get(k).and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// A count Mouser writes as text ("1234", "1.234", "1,234 In Stock") or number.
fn count(v: &J, k: &str) -> Option<i64> {
    let x = v.get(k)?;
    if let Some(n) = x.as_i64() {
        return Some(n);
    }
    count_text(x.as_str()?)
}

/// The leading count of a text ("1.234 auf Lager" → 1234).
fn count_text(t: &str) -> Option<i64> {
    let digits: String = t.trim().chars().take_while(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '\'' | ' ' | '\u{a0}' | '\u{202f}')).filter(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// An address of the answer: http(s) only.
fn link(v: &J, k: &str) -> Option<String> {
    let u = s(v, k)?;
    let u = if let Some(rest) = u.strip_prefix("//") { format!("https://{rest}") } else { u };
    let lower = u.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then_some(u)
}

/// The currency of a price text by its symbol.
fn symbol_currency(text: &str) -> Option<&'static str> {
    [('€', "EUR"), ('$', "USD"), ('£', "GBP"), ('¥', "JPY")].iter().find(|(c, _)| text.contains(*c)).map(|(_, n)| *n)
}

/// The digits and separators of a price text ("1.234,56 €" → "1.234,56";
/// spaces, apostrophes and symbols dropped). None without a digit or with a sign.
fn price_digits(text: &str) -> Option<String> {
    let t = text.trim();
    let first = t.find(|c: char| c.is_ascii_digit())?;
    let last = t.rfind(|c: char| c.is_ascii_digit())?;
    if t[..first].contains('-') {
        return None;
    }
    Some(t[first..=last].chars().filter(|c| c.is_ascii_digit() || *c == ',' || *c == '.').collect())
}

/// Whether a price text by itself shows its decimal separator: `Some(true)`
/// for a comma ("0,123 €", "1.234,56 €", "1.234.567"), `Some(false)` for a
/// point ("$0.12", "$1,234.56"), None when it cannot tell ("1.234 €",
/// "$1,234": one separator with exactly three digits after it, or none).
pub fn decimal_comma(text: &str) -> Option<bool> {
    let num = price_digits(text)?;
    match (num.rfind(','), num.rfind('.')) {
        (Some(c), Some(d)) => Some(c > d),
        (Some(_), None) | (None, Some(_)) => {
            let sep = if num.contains(',') { ',' } else { '.' };
            if num.matches(sep).count() > 1 {
                // a repeated separator groups thousands: the other one is the decimal
                return Some(sep == '.');
            }
            let (int, frac) = num.rsplit_once(sep)?;
            (int.trim_start_matches('0').is_empty() || frac.len() != 3).then_some(sep == ',')
        }
        (None, None) => None,
    }
}

/// A price text as Mouser formats it in the account's locale: "0,123 €",
/// "1.234,56 €", "$0.12", "$1,234.56", "€ 0,50", "CHF 1'234.50".
/// `comma` is the decimal separator of the product's other prices
/// ([`decimal_comma`]); a text that cannot tell by itself ("1.234 €") is read
/// with it and is None without it – never guessed. None for anything not a
/// positive number.
pub fn parse_price(text: &str, comma: Option<bool>) -> Option<f64> {
    let num = price_digits(text)?;
    let comma = decimal_comma(text).or(if num.contains([',', '.']) { comma } else { Some(false) })?;
    let (dec, group) = if comma { (',', '.') } else { ('.', ',') };
    let normal: String = num.chars().filter(|c| *c != group).map(|c| if c == dec { '.' } else { c }).collect();
    normal.parse::<f64>().ok().filter(|p| p.is_finite() && *p > 0.0)
}

/// One price break: quantity, price per piece, currency.
/// `RawPrice`, else the `Price` text read with the product's decimal
/// separator `comma`. None when the price cannot be read for sure.
fn price_break(b: &J, comma: Option<bool>) -> Option<(PriceBreak, String)> {
    let qty = count(b, "Quantity").filter(|q| *q > 0)?;
    let text = s(b, "Price").unwrap_or_default();
    let currency = s(b, "Currency").map(|c| c.to_ascii_uppercase()).or_else(|| symbol_currency(&text).map(str::to_string)).unwrap_or_default();
    let raw = b.get("RawPrice").and_then(|r| r.as_f64().or_else(|| r.as_str().and_then(|x| x.trim().parse().ok()))).filter(|p: &f64| p.is_finite() && *p > 0.0);
    let unit_price = raw.or_else(|| parse_price(&text, comma))?;
    Some((PriceBreak { qty, unit_price }, currency))
}

/// The decimal separator of a product's price texts: from the texts that show
/// it, None when none does or they disagree.
fn product_comma(breaks: &[J]) -> Option<bool> {
    let mut seen = breaks.iter().filter_map(|b| s(b, "Price")).filter_map(|t| decimal_comma(&t));
    let first = seen.next()?;
    seen.all(|c| c == first).then_some(first)
}

/// Surface mount from Mouser's category or description ("Dickschichtwiderstände
/// - SMD", "Thick Film Resistors - SMD", "… - Through Hole", "bedrahtet").
fn smd_of(texts: &[Option<&str>]) -> Option<bool> {
    for t in texts.iter().flatten() {
        let t = t.to_lowercase();
        let words: Vec<&str> = t.split(|c: char| !c.is_alphanumeric()).collect();
        if words.iter().any(|w| matches!(*w, "smd" | "smt")) || t.contains("surface mount") || t.contains("oberflächenmontage") {
            return Some(true);
        }
        if words.iter().any(|w| matches!(*w, "tht" | "bedrahtet" | "leaded")) || t.contains("through hole") || t.contains("durchsteck") {
            return Some(false);
        }
    }
    None
}

/// A `MouserPart` (None without manufacturer part number).
pub fn parse_part(v: &J) -> Option<Product> {
    let mpn = s(v, "ManufacturerPartNumber")?;
    let order_no = s(v, "MouserPartNumber").filter(|n| !n.eq_ignore_ascii_case("N/A"));
    let mut currency: Option<String> = None;
    let mut breaks: Vec<PriceBreak> = Vec::new();
    let raw_breaks = v.get("PriceBreaks").and_then(J::as_array).map(Vec::as_slice).unwrap_or_default();
    let comma = product_comma(raw_breaks);
    // a break whose price cannot be read for sure is left out (a smaller
    // break's higher price applies, never a price off by a factor of 1000)
    for b in raw_breaks {
        let Some((pb, cur)) = price_break(b, comma) else { continue };
        // one currency per product: a break in another one is left out
        match &currency {
            None => currency = Some(cur),
            Some(c) if *c != cur => continue,
            Some(_) => {}
        }
        breaks.push(pb);
    }
    breaks.sort_by_key(|b| b.qty);
    breaks.dedup_by_key(|b| b.qty);
    let (mut packaging, mut standard_package, mut package) = (Vec::<String>::new(), None, None);
    for a in v.get("ProductAttributes").and_then(J::as_array).map(Vec::as_slice).unwrap_or_default() {
        let (Some(name), Some(value)) = (s(a, "AttributeName"), s(a, "AttributeValue")) else { continue };
        let n = name.to_lowercase();
        if n == "packaging" || n == "verpackung" {
            if !packaging.contains(&value) {
                packaging.push(value);
            }
        } else if n == "standard pack qty" || n.starts_with("standardverpackung") || n.starts_with("werksverpackung") {
            standard_package = standard_package.or_else(|| count_text(&value).filter(|q| *q > 0));
        } else if (n == "package / case" || n.starts_with("gehäuse")) && package.is_none() {
            package = Some(value);
        }
    }
    let stock = count(v, "AvailabilityInStock").or_else(|| count(v, "Availability"));
    let description = s(v, "Description");
    let category = s(v, "Category");
    let variations = order_no
        .map(|order_no| Variation {
            order_no,
            packaging: (!packaging.is_empty()).then(|| packaging.join(", ")),
            moq: count(v, "Min").filter(|m| *m > 0).unwrap_or(1),
            standard_package,
            stock,
            breaks,
            marketplace: false,
        })
        .into_iter()
        .collect();
    let discontinued = s(v, "IsDiscontinued").is_some_and(|d| d.eq_ignore_ascii_case("true"));
    let mut p = Product {
        shop: SHOP,
        mpn,
        manufacturer: s(v, "Manufacturer"),
        smd: smd_of(&[category.as_deref(), description.as_deref()]),
        description,
        detailed_description: None,
        supplier_package: None,
        package,
        category,
        datasheet_url: link(v, "DataSheetUrl"),
        photo_url: link(v, "ImagePath"),
        product_url: link(v, "ProductDetailUrl"),
        stock,
        currency: currency.filter(|c| !c.is_empty()).unwrap_or_default(),
        // Mouser shows prices without VAT (added on the invoice); see docs/LIEFERANTEN-APIS.md
        net: true,
        status: s(v, "LifecycleStatus"),
        discontinued,
        variations,
        suggestion: None,
    };
    p.suggestion = suggest(&p);
    Some(p)
}

/// The parts of an answer.
fn parts(v: &J) -> &[J] {
    v.get("SearchResults").and_then(|r| r.get("Parts")).and_then(J::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// A `SearchResponseRoot`: each Mouser part once.
pub fn parse_search(v: &J, q: &str) -> SearchResult {
    let mut products: Vec<Product> = Vec::new();
    for p in parts(v).iter().filter_map(parse_part) {
        let same = |o: &Product| match (o.variations.first(), p.variations.first()) {
            (Some(a), Some(b)) => a.order_no.eq_ignore_ascii_case(&b.order_no),
            _ => o.mpn.eq_ignore_ascii_case(&p.mpn) && o.manufacturer == p.manufacturer,
        };
        if !products.iter().any(same) {
            products.push(p);
        }
    }
    let total = v.get("SearchResults").and_then(|r| r.get("NumberOfResult")).and_then(J::as_i64).unwrap_or(products.len() as i64);
    SearchResult { shop: SHOP, query: q.to_string(), total, products, cached: false }
}

/// The product of a part number search for `nr`: the Mouser part number
/// first, else the manufacturer part number (the first such part).
pub fn pick(v: &J, nr: &str) -> Option<Product> {
    let all: Vec<Product> = parts(v).iter().filter_map(parse_part).collect();
    let by_order = all.iter().position(|p| p.variations.iter().any(|x| x.order_no.eq_ignore_ascii_case(nr)));
    let by_mpn = || all.iter().position(|p| p.mpn.eq_ignore_ascii_case(nr));
    let i = by_order.or_else(by_mpn)?;
    all.into_iter().nth(i)
}
