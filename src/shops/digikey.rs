// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DigiKey Product Information API v4 (developer.digikey.com).
//!
//! - Access: 2-legged OAuth 2.0 (client credentials). `POST <base>/v1/oauth2/token`
//!   with `client_id`, `client_secret`, `grant_type=client_credentials`
//!   (form-encoded) gives `access_token` and `expires_in` (seconds, 599 in the
//!   documentation's example: ten minutes). The token is kept until shortly
//!   before it expires; a 401 drops it and the call is repeated once with a new one.
//! - Calls: `POST <base>/products/v4/search/keyword` (body `Keywords`, `Limit`
//!   1–50, `Offset`) and `GET <base>/products/v4/search/{productNumber}/productdetails`,
//!   with the headers `X-DIGIKEY-Client-Id`, `Authorization: Bearer …` and the
//!   locale `X-DIGIKEY-Locale-Site: DE`, `-Language: de`, `-Currency: EUR`.
//!   Prices of digikey.de are without VAT (net).
//! - Limits: 1000 calls a day and 120 a minute per app. ElagER counts its calls
//!   per day (and keeps DigiKey's `X-RateLimit-Remaining`), refuses calls past
//!   `[DigiKey] Tageslimit`, spaces calls by [`MIN_INTERVAL`], waits once for a
//!   short `Retry-After` of a 429 (burst limit) and stops until the time given
//!   when the daily limit is reached. Answers are kept [`CACHE_TTL`] (24 h) to
//!   save calls; a refresh asks DigiKey again.
//! - Hosts: only `api.digikey.com` or `sandbox-api.digikey.com` (`[DigiKey]
//!   Sandbox`); no address of the user's choice. The client secret is never
//!   logged, never returned and never sent elsewhere.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use serde::Serialize;
use serde_json::{json, Value as J};

use super::{suggest, PriceBreak, Product, SearchResult, Variation};
use crate::domain::DomainError;
use crate::settings::ElagerIni;

pub const SHOP: &str = "digikey";
pub const PROD_BASE: &str = "https://api.digikey.com";
pub const SANDBOX_BASE: &str = "https://sandbox-api.digikey.com";
/// Locale of all calls: digikey.de, German texts, prices in euro (net).
pub const SITE: &str = "DE";
pub const LANGUAGE: &str = "de";
pub const CURRENCY: &str = "EUR";
/// DigiKey's daily limit of the Product Information API (per app).
pub const DAILY_LIMIT: u32 = 1000;
/// Time limit of one call.
pub const TIMEOUT: Duration = Duration::from_secs(20);
/// Least time between two calls: at most 100 a minute, below the burst limit of 120.
pub const MIN_INTERVAL: Duration = Duration::from_millis(600);
/// A `Retry-After` up to this long is waited for once (burst limit).
pub const MAX_WAIT: Duration = Duration::from_secs(10);
/// How long an answer is reused.
pub const CACHE_TTL: Duration = Duration::from_secs(24 * 3600);
/// Most answers kept.
const CACHE_MAX: usize = 500;
/// Most products of one search (DigiKey: `Limit` 1–50).
pub const MAX_LIMIT: usize = 50;
/// Longest search text (DigiKey: 250 characters).
pub const MAX_KEYWORDS: usize = 250;
/// Calls a nightly refresh makes at most by default (`[DigiKey] AbgleichMax`).
pub const NIGHTLY_MAX: u32 = 200;
/// Environment variables that win over the elager.ini.
pub const ENV_ID: &str = "ELAGER_DIGIKEY_CLIENT_ID";
pub const ENV_SECRET: &str = "ELAGER_DIGIKEY_CLIENT_SECRET";

/// The settings of `[DigiKey]` (the secret only inside, never serialised).
#[derive(Clone)]
pub struct Config {
    pub client_id: String,
    secret: String,
    pub sandbox: bool,
    pub base: String,
    /// own daily limit (`[DigiKey] Tageslimit`)
    pub daily_limit: u32,
    pub(crate) min_interval: Duration,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config").field("client_id", &self.client_id).field("secret", &"…").field("base", &self.base).finish()
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: the address of the mock server instead of DigiKey (never the real API).
    pub(crate) static TEST_BASE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// An environment variable (never in tests: they must not pick up real credentials).
fn env(name: &str) -> Option<String> {
    if cfg!(test) {
        return None;
    }
    std::env::var(name).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// What `[DigiKey]` says, without the secret: for the status and the nightly job.
#[derive(Debug, Clone, Serialize)]
pub struct Settings {
    pub configured: bool,
    pub client_id_set: bool,
    pub secret_set: bool,
    pub from_env: bool,
    pub sandbox: bool,
    pub daily_limit: u32,
    /// nightly refresh switched on (`[DigiKey] Abgleich`)
    pub nightly: bool,
    /// hour of the nightly refresh (local time)
    pub nightly_hour: u32,
    /// calls a nightly refresh makes at most
    pub nightly_max: u32,
}

fn num(v: Option<String>, default: u32, max: u32) -> u32 {
    v.and_then(|s| s.trim().parse::<u32>().ok()).map(|n| n.min(max)).unwrap_or(default)
}

pub fn settings(ini: &ElagerIni) -> Settings {
    let (id, secret, from_env) = credentials(ini);
    Settings {
        configured: !id.is_empty() && !secret.is_empty(),
        client_id_set: !id.is_empty(),
        secret_set: !secret.is_empty(),
        from_env,
        sandbox: ini.flag("DigiKey", "Sandbox"),
        daily_limit: num(ini.get("DigiKey", "Tageslimit"), DAILY_LIMIT, 100_000),
        nightly: ini.flag("DigiKey", "Abgleich"),
        nightly_hour: num(ini.get("DigiKey", "AbgleichStunde"), 3, 23),
        nightly_max: num(ini.get("DigiKey", "AbgleichMax"), NIGHTLY_MAX, 100_000),
    }
}

/// Client id and secret: the environment wins over the elager.ini.
fn credentials(ini: &ElagerIni) -> (String, String, bool) {
    let (eid, esec) = (env(ENV_ID), env(ENV_SECRET));
    let from_env = eid.is_some() || esec.is_some();
    let id = eid.or_else(|| ini.get("DigiKey", "ClientId")).map(|s| s.trim().to_string()).unwrap_or_default();
    let secret = esec.or_else(|| ini.get("DigiKey", "ClientSecret")).map(|s| s.trim().to_string()).unwrap_or_default();
    (id, secret, from_env)
}

/// The configuration, or None without client id and secret.
pub fn config(ini: &ElagerIni) -> Option<Config> {
    let (client_id, secret, _) = credentials(ini);
    if client_id.is_empty() || secret.is_empty() {
        return None;
    }
    let s = settings(ini);
    #[allow(unused_mut)]
    let mut base = if s.sandbox { SANDBOX_BASE } else { PROD_BASE }.to_string();
    #[allow(unused_mut)]
    let mut min_interval = MIN_INTERVAL;
    #[cfg(test)]
    if let Some(b) = TEST_BASE.with(|t| t.borrow().clone()) {
        base = b;
        min_interval = Duration::ZERO;
    }
    Some(Config { client_id, secret, sandbox: s.sandbox, base, daily_limit: s.daily_limit, min_interval })
}

/// The configuration or a clear refusal.
pub fn require(ini: &ElagerIni) -> Result<Config> {
    config(ini).ok_or_else(|| crate::domain::conflict("DigiKey ist nicht eingerichtet: Client-ID und Client-Secret unter Einstellungen → ElageR.ini → [DigiKey] eintragen (Handbuch „Händler-Schnittstellen“)"))
}

// ---------------------------------------------------------------------------
// Shared state: token, counters, cache (per API address and client id)
// ---------------------------------------------------------------------------

struct Token {
    value: String,
    valid_until: Instant,
    /// fingerprint of the secret it was issued for (a new secret drops it)
    secret: String,
}

/// Calls of the current day.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Usage {
    /// local date the counters belong to
    pub day: Option<chrono::NaiveDate>,
    /// product calls ElagER made today (each counts against DigiKey's daily limit)
    pub calls: u32,
    /// tokens fetched today (do not count against the limit)
    pub tokens: u32,
    /// DigiKey's `X-RateLimit-Remaining` of the last answer
    pub remaining: Option<i64>,
    /// DigiKey's `X-RateLimit-Limit` of the last answer
    pub limit: Option<i64>,
    /// no calls before this time (daily limit reached)
    pub blocked_until: Option<chrono::DateTime<chrono::Local>>,
    pub last_error: Option<String>,
    pub last_ok: Option<chrono::DateTime<chrono::Local>>,
}

#[derive(Default)]
struct Inner {
    token: Option<Token>,
    usage: Usage,
    cache: HashMap<String, (Instant, J)>,
    last_call: Option<Instant>,
    last_refresh: Option<super::apply::RefreshReport>,
}

type Slot = Arc<tokio::sync::Mutex<Inner>>;

fn slot(cfg: &Config) -> Slot {
    static SLOTS: OnceLock<std::sync::Mutex<HashMap<String, Slot>>> = OnceLock::new();
    let key = format!("{}|{}", cfg.base, cfg.client_id);
    SLOTS.get_or_init(Default::default).lock().unwrap().entry(key).or_default().clone()
}

/// Status for the settings page (no secret, no token).
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    #[serde(flatten)]
    pub settings: Settings,
    /// a token is held and still valid
    pub token_ok: bool,
    /// seconds the token is still valid
    pub token_valid_s: Option<u64>,
    pub usage: Usage,
    pub last_refresh: Option<super::apply::RefreshReport>,
}

pub async fn status(ini: &ElagerIni) -> Status {
    let settings = settings(ini);
    let Some(cfg) = config(ini) else {
        return Status { settings, token_ok: false, token_valid_s: None, usage: Usage::default(), last_refresh: None };
    };
    let s = slot(&cfg);
    let mut g = s.lock().await;
    roll_day(&mut g.usage);
    let fp = crate::settings::fingerprint(cfg.secret.as_bytes());
    let now = Instant::now();
    let valid = g.token.as_ref().filter(|t| t.secret == fp && t.valid_until > now).map(|t| (t.valid_until - now).as_secs());
    Status { settings, token_ok: valid.is_some(), token_valid_s: valid, usage: g.usage.clone(), last_refresh: g.last_refresh.clone() }
}

/// Keeps the report of the last refresh for the status.
pub(crate) async fn remember_refresh(cfg: &Config, r: &super::apply::RefreshReport) {
    slot(cfg).lock().await.last_refresh = Some(r.clone());
}

/// New day: the counters start again.
fn roll_day(u: &mut Usage) {
    let today = crate::domain::today();
    if u.day != Some(today) {
        *u = Usage { day: Some(today), last_ok: u.last_ok, last_error: u.last_error.clone(), blocked_until: u.blocked_until.filter(|b| *b > chrono::Local::now()), ..Usage::default() };
    }
}

/// Calls still allowed today (own limit and DigiKey's remaining count).
pub async fn calls_left(cfg: &Config) -> u32 {
    let s = slot(cfg);
    let mut g = s.lock().await;
    roll_day(&mut g.usage);
    let own = cfg.daily_limit.saturating_sub(g.usage.calls);
    match g.usage.remaining {
        Some(r) => own.min(r.max(0) as u32),
        None => own,
    }
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

pub struct Client {
    cfg: Config,
    slot: Slot,
}

/// A failed call with DigiKey's status.
#[derive(Debug)]
pub struct ApiFailure {
    pub status: u16,
    pub text: String,
}

impl std::fmt::Display for ApiFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DigiKey antwortet mit HTTP {}: {}", self.status, self.text)
    }
}

impl std::error::Error for ApiFailure {}

/// DigiKey's error text: `detail`/`title` (problem details), `ErrorMessage`/
/// `ErrorDetails`, `error_description`/`error` (OAuth), else the start of the body.
fn error_text(body: &[u8]) -> String {
    let v: Option<J> = serde_json::from_slice(body).ok();
    let pick = |v: &J| -> Option<String> {
        let parts: Vec<String> = ["ErrorMessage", "ErrorDetails", "title", "detail", "error_description", "error", "message"]
            .iter()
            .filter_map(|k| v.get(*k).and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
            .collect();
        (!parts.is_empty()).then(|| parts.join(" – "))
    };
    let t = v.as_ref().and_then(pick).unwrap_or_else(|| String::from_utf8_lossy(&body[..body.len().min(300)]).trim().to_string());
    t.chars().take(300).collect()
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim())
}

/// Percent-encoding of a path segment (everything but unreserved characters).
const SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

fn form(v: &str) -> String {
    percent_encoding::utf8_percent_encode(v, percent_encoding::NON_ALPHANUMERIC).to_string()
}

impl Client {
    pub fn new(cfg: Config) -> Client {
        let slot = slot(&cfg);
        Client { cfg, slot }
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// A fresh token (the connection test): proves client id, secret and subscription.
    pub async fn test(&self) -> Result<Duration> {
        let mut g = self.slot.lock().await;
        g.token = None;
        let r = self.token(&mut g).await;
        match &r {
            Ok(_) => g.usage.last_error = None,
            Err(e) => g.usage.last_error = Some(format!("{e:#}")),
        }
        r?;
        Ok(g.token.as_ref().map(|t| t.valid_until.saturating_duration_since(Instant::now())).unwrap_or_default())
    }

    /// The token, fetched when none is held or it expires (or the secret changed).
    async fn token(&self, g: &mut Inner) -> Result<String> {
        let fp = crate::settings::fingerprint(self.cfg.secret.as_bytes());
        if let Some(t) = g.token.as_ref().filter(|t| t.secret == fp && t.valid_until > Instant::now()) {
            return Ok(t.value.clone());
        }
        g.token = None;
        let body = format!("client_id={}&client_secret={}&grant_type=client_credentials", form(&self.cfg.client_id), form(&self.cfg.secret));
        let url = format!("{}/v1/oauth2/token", self.cfg.base);
        let headers = [("content-type".to_string(), "application/x-www-form-urlencoded".to_string()), ("accept".to_string(), "application/json".to_string())];
        let (status, _, bytes) = crate::httpc::exchange("POST", &url, &headers, body.into_bytes(), crate::httpc::Opts::timeout(TIMEOUT))
            .await
            .map_err(|e| crate::domain::conflict(format!("DigiKey nicht erreichbar (Anmeldung): {e:#}")))?;
        roll_day(&mut g.usage);
        g.usage.tokens += 1;
        if !(200..300).contains(&status) {
            let text = error_text(&bytes);
            return Err(match status {
                400 | 401 | 403 => crate::domain::conflict(format!("DigiKey lehnt die Anmeldung ab (HTTP {status}: {text}) – Client-ID und Client-Secret der App prüfen")),
                _ => ApiFailure { status, text }.into(),
            });
        }
        let v: J = serde_json::from_slice(&bytes).map_err(|_| anyhow!("DigiKey: Antwort der Anmeldung ist kein JSON"))?;
        let value = v.get("access_token").and_then(J::as_str).filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("DigiKey: Anmeldung ohne access_token"))?.to_string();
        let secs = v.get("expires_in").and_then(|e| e.as_u64().or_else(|| e.as_str().and_then(|s| s.parse().ok()))).unwrap_or(600);
        // some slack so a token does not run out on the way
        let slack = (secs / 10).min(60);
        g.token = Some(Token { value: value.clone(), valid_until: Instant::now() + Duration::from_secs(secs.saturating_sub(slack)), secret: fp });
        Ok(value)
    }

    /// One product call, counted, throttled, with token renewal (401) and the
    /// limits (429). `path` starts with `/products/v4/`.
    async fn call(&self, g: &mut Inner, method: &str, path: &str, body: Option<&J>) -> Result<J> {
        let mut renewed = false;
        let mut waited = false;
        loop {
            roll_day(&mut g.usage);
            if let Some(b) = g.usage.blocked_until.filter(|b| *b > chrono::Local::now()) {
                return Err(DomainError::Busy(format!("DigiKey: Tageslimit erreicht – wieder ab {}", b.format("%d.%m.%Y %H:%M"))).into());
            }
            if g.usage.calls >= self.cfg.daily_limit {
                return Err(DomainError::Busy(format!("DigiKey: Tageslimit von ElagER erreicht ({} Abfragen, [DigiKey] Tageslimit) – morgen wieder", self.cfg.daily_limit)).into());
            }
            if g.usage.remaining == Some(0) {
                return Err(DomainError::Busy("DigiKey: keine Abfragen mehr frei für heute (Tageslimit von DigiKey)".into()).into());
            }
            if let Some(last) = g.last_call {
                let next = last + self.cfg.min_interval;
                if next > Instant::now() {
                    tokio::time::sleep_until(next.into()).await;
                }
            }
            let token = self.token(g).await?;
            let headers = vec![
                ("x-digikey-client-id".to_string(), self.cfg.client_id.clone()),
                ("authorization".to_string(), format!("Bearer {token}")),
                ("x-digikey-locale-site".to_string(), SITE.to_string()),
                ("x-digikey-locale-language".to_string(), LANGUAGE.to_string()),
                ("x-digikey-locale-currency".to_string(), CURRENCY.to_string()),
                ("accept".to_string(), "application/json".to_string()),
                ("content-type".to_string(), "application/json".to_string()),
            ];
            let url = format!("{}{path}", self.cfg.base);
            let bytes = body.map(serde_json::to_vec).transpose()?.unwrap_or_default();
            g.last_call = Some(Instant::now());
            g.usage.calls += 1;
            let (status, head, resp) = crate::httpc::exchange(method, &url, &headers, bytes, crate::httpc::Opts::timeout(TIMEOUT)).await.map_err(|e| {
                let m = format!("DigiKey nicht erreichbar: {e:#}");
                g.usage.last_error = Some(m.clone());
                crate::domain::conflict(m)
            })?;
            if let Some(r) = header(&head, "x-ratelimit-remaining").and_then(|v| v.parse::<i64>().ok()) {
                g.usage.remaining = Some(r);
            }
            if let Some(l) = header(&head, "x-ratelimit-limit").and_then(|v| v.parse::<i64>().ok()) {
                g.usage.limit = Some(l);
            }
            match status {
                200..=299 => {
                    g.usage.last_ok = Some(chrono::Local::now());
                    g.usage.last_error = None;
                    return serde_json::from_slice(&resp).map_err(|_| anyhow!("DigiKey: Antwort ist kein JSON"));
                }
                401 if !renewed => {
                    // token expired early or revoked: once with a new one
                    renewed = true;
                    g.token = None;
                    continue;
                }
                429 => {
                    let text = error_text(&resp);
                    let after = header(&head, "retry-after").and_then(|v| v.parse::<u64>().ok()).unwrap_or(60);
                    let daily = text.to_ascii_lowercase().contains("daily") || after > 120;
                    if !daily && !waited && Duration::from_secs(after) <= MAX_WAIT {
                        waited = true;
                        tokio::time::sleep(Duration::from_secs(after.max(1))).await;
                        continue;
                    }
                    let m = if daily {
                        let until = chrono::Local::now() + chrono::Duration::seconds(after as i64);
                        g.usage.blocked_until = Some(until);
                        g.usage.remaining = Some(0);
                        format!("DigiKey: Tageslimit erreicht – wieder ab {}", until.format("%d.%m.%Y %H:%M"))
                    } else {
                        format!("DigiKey: zu viele Abfragen in kurzer Zeit – in {after} s noch einmal versuchen")
                    };
                    g.usage.last_error = Some(m.clone());
                    return Err(DomainError::Busy(m).into());
                }
                _ => {
                    let text = error_text(&resp);
                    let e = ApiFailure { status, text };
                    g.usage.last_error = Some(e.to_string());
                    return Err(match status {
                        401 | 403 => crate::domain::conflict(format!("{e} – ist die App für „Product Information V4“ freigeschaltet?")),
                        400 => crate::domain::invalid(e.to_string()),
                        404 => crate::domain::not_found(e.to_string()),
                        _ => e.into(),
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

    /// Keyword search (part number, description, manufacturer): exact matches
    /// first, at most `limit` (1–50) products. `force` asks DigiKey even when
    /// the answer is in the cache.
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
                let body = json!({"Keywords": q, "Limit": limit, "Offset": 0});
                let v = self.call(&mut g, "POST", "/products/v4/search/keyword", Some(&body)).await?;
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

    /// Details of one product by DigiKey product number (best) or manufacturer
    /// part number (one match only).
    pub async fn details(&self, number: &str, force: bool) -> Result<Product> {
        let nr = number.trim();
        if nr.is_empty() {
            return Err(crate::domain::invalid("Bestellnummer fehlt"));
        }
        if nr.chars().count() > MAX_KEYWORDS {
            return Err(crate::domain::invalid("Bestellnummer zu lang"));
        }
        let key = format!("pd|{}", nr.to_lowercase());
        let mut g = self.slot.lock().await;
        let v = match Self::cached(&g, &key).filter(|_| !force) {
            Some(v) => v,
            None => {
                let path = format!("/products/v4/search/{}/productdetails", percent_encoding::utf8_percent_encode(nr, SEGMENT));
                let v = self.call(&mut g, "GET", &path, None).await.map_err(|e| match e.downcast_ref::<DomainError>() {
                    Some(DomainError::NotFound(_)) => crate::domain::not_found(format!("DigiKey kennt „{nr}“ nicht")),
                    _ => e,
                })?;
                Self::store(&mut g, key, &v);
                v
            }
        };
        drop(g);
        let currency = locale_currency(&v);
        v.get("Product").and_then(|p| parse_product(p, &currency)).ok_or_else(|| crate::domain::not_found(format!("DigiKey liefert zu „{nr}“ kein Produkt")))
    }
}

// ---------------------------------------------------------------------------
// Parsing (field names of the v4 OpenAPI description)
// ---------------------------------------------------------------------------

fn s(v: &J, k: &str) -> Option<String> {
    v.get(k).and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

fn int(v: &J, k: &str) -> Option<i64> {
    v.get(k).and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
}

/// An address of the answer: http(s) only; DigiKey writes some as `//host/…`.
fn link(v: &J, k: &str) -> Option<String> {
    let u = s(v, k)?;
    let u = if let Some(rest) = u.strip_prefix("//") { format!("https://{rest}") } else { u };
    let lower = u.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")).then_some(u)
}

fn locale_currency(v: &J) -> String {
    v.get("SearchLocaleUsed").and_then(|l| s(l, "Currency")).unwrap_or_else(|| CURRENCY.to_string())
}

/// What a parameter (`ParameterText`, English or German) tells.
#[derive(PartialEq)]
enum Param {
    Package,
    SupplierPackage,
    Mounting,
    Other,
}

fn param_kind(text: &str) -> Param {
    let t = text.to_lowercase();
    if t == "supplier device package" || (t.contains("gehäuse") && t.contains("lieferant")) {
        Param::SupplierPackage
    } else if t == "package / case" || t.starts_with("gehäuse") {
        Param::Package
    } else if t == "mounting type" || t.starts_with("montage") || t.contains("montageart") {
        Param::Mounting
    } else {
        Param::Other
    }
}

fn mounting_smd(v: &str) -> Option<bool> {
    let v = v.to_lowercase();
    if ["surface", "oberfläche", "smd", "smt"].iter().any(|w| v.contains(w)) {
        Some(true)
    } else if ["through", "durchsteck", "tht", "durchgang"].iter().any(|w| v.contains(w)) {
        Some(false)
    } else {
        None
    }
}

/// The category path: the node and its first children down to the leaf.
fn category(v: &J) -> Option<String> {
    let mut names = Vec::new();
    let mut node = v.get("Category");
    let mut depth = 0;
    while let Some(n) = node.filter(|n| n.is_object()) {
        if let Some(name) = s(n, "Name") {
            names.push(name);
        }
        node = n.get("ChildCategories").and_then(J::as_array).and_then(|c| c.first());
        depth += 1;
        if depth > 8 {
            break;
        }
    }
    (!names.is_empty()).then(|| names.join(" › "))
}

fn variation(v: &J) -> Option<Variation> {
    let order_no = s(v, "DigiKeyProductNumber")?;
    let mut breaks: Vec<PriceBreak> = v
        .get("StandardPricing")
        .and_then(J::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|b| {
                    let qty = int(b, "BreakQuantity")?;
                    let unit_price = b.get("UnitPrice").and_then(J::as_f64)?;
                    (qty > 0 && unit_price.is_finite() && unit_price > 0.0).then_some(PriceBreak { qty, unit_price })
                })
                .collect()
        })
        .unwrap_or_default();
    breaks.sort_by_key(|b| b.qty);
    breaks.dedup_by_key(|b| b.qty);
    Some(Variation {
        order_no,
        packaging: v.get("PackageType").and_then(|p| s(p, "Name")),
        moq: int(v, "MinimumOrderQuantity").filter(|m| *m > 0).unwrap_or(1),
        standard_package: int(v, "StandardPackage").filter(|m| *m > 0),
        stock: int(v, "QuantityAvailableforPackageType"),
        breaks,
        marketplace: v.get("MarketPlace").and_then(J::as_bool).unwrap_or(false),
    })
}

/// A `Product` of the v4 API.
pub fn parse_product(v: &J, currency: &str) -> Option<Product> {
    let mpn = s(v, "ManufacturerProductNumber")?;
    let (mut package, mut supplier_package, mut smd) = (None, None, None);
    for p in v.get("Parameters").and_then(J::as_array).map(Vec::as_slice).unwrap_or_default() {
        let (Some(text), Some(value)) = (s(p, "ParameterText"), s(p, "ValueText")) else { continue };
        if value == "-" {
            continue;
        }
        match param_kind(&text) {
            Param::Package if package.is_none() => package = Some(value),
            Param::SupplierPackage if supplier_package.is_none() => supplier_package = Some(value),
            Param::Mounting if smd.is_none() => smd = mounting_smd(&value),
            _ => {}
        }
    }
    let desc = v.get("Description");
    let mut p = Product {
        shop: SHOP,
        mpn,
        manufacturer: v.get("Manufacturer").and_then(|m| s(m, "Name")),
        description: desc.and_then(|d| s(d, "ProductDescription")),
        detailed_description: desc.and_then(|d| s(d, "DetailedDescription")),
        package,
        supplier_package,
        smd,
        category: category(v),
        datasheet_url: link(v, "DatasheetUrl"),
        photo_url: link(v, "PhotoUrl"),
        product_url: link(v, "ProductUrl"),
        stock: int(v, "QuantityAvailable"),
        currency: currency.to_string(),
        net: true,
        status: v.get("ProductStatus").and_then(|st| s(st, "Status")),
        discontinued: v.get("Discontinued").and_then(J::as_bool).unwrap_or(false) || v.get("EndOfLife").and_then(J::as_bool).unwrap_or(false),
        variations: v.get("ProductVariations").and_then(J::as_array).map(|a| a.iter().filter_map(variation).collect()).unwrap_or_default(),
        suggestion: None,
    };
    p.suggestion = suggest(&p);
    Some(p)
}

/// A `KeywordResponse`: exact matches first, each product once.
pub fn parse_search(v: &J, q: &str) -> SearchResult {
    let currency = locale_currency(v);
    let mut products: Vec<Product> = Vec::new();
    for key in ["ExactMatches", "Products"] {
        for p in v.get(key).and_then(J::as_array).map(Vec::as_slice).unwrap_or_default() {
            if let Some(p) = parse_product(p, &currency) {
                let same = |o: &Product| o.mpn.eq_ignore_ascii_case(&p.mpn) && o.manufacturer == p.manufacturer;
                if !products.iter().any(same) {
                    products.push(p);
                }
            }
        }
    }
    SearchResult { shop: SHOP, query: q.to_string(), total: int(v, "ProductsCount").unwrap_or(products.len() as i64), products, cached: false }
}

// ---------------------------------------------------------------------------
// Nightly refresh
// ---------------------------------------------------------------------------

/// Checks every ten minutes whether the nightly refresh is due (`[DigiKey] Abgleich`,
/// `AbgleichStunde`) and runs it once per day with at most `AbgleichMax` calls.
pub fn spawn_nightly(db: crate::db::Db, ini_path: std::path::PathBuf) {
    tokio::spawn(async move {
        let mut last: Option<chrono::NaiveDate> = None;
        let mut every = tokio::time::interval(Duration::from_secs(600));
        loop {
            every.tick().await;
            let Ok(ini) = ElagerIni::load(ini_path.clone()) else { continue };
            let s = settings(&ini);
            let now = chrono::Local::now();
            use chrono::Timelike;
            if !s.nightly || now.hour() != s.nightly_hour || last == Some(now.date_naive()) {
                continue;
            }
            let Some(cfg) = config(&ini) else { continue };
            last = Some(now.date_naive());
            let client = Client::new(cfg);
            let actor = crate::domain::Actor::new("DigiKey-Abgleich");
            match super::apply::refresh(&db, &actor, &client, super::apply::Scope::All, s.nightly_max).await {
                Ok(r) => tracing::info!("DigiKey-Abgleich: {} Angebote geprüft, {} geändert, {} Fehler, {} Abfragen", r.checked, r.updated, r.failed.len(), r.calls),
                Err(e) => tracing::warn!("DigiKey-Abgleich: {e:#}"),
            }
        }
    });
}
