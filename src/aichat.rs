// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! AI chat of the camera window: ElagER itself asks a language model
//! (OpenAI-compatible endpoint, e.g. a local server) about the pictures of the
//! microscope. The model may only read the inventory (the read-only MCP tools),
//! search the web (SearXNG), ask the user back and propose a place to put the
//! part away; booking stays with the user.
//!
//! Endpoints are sections `[KI <name>]` of ElagER's settings with `Url` (base,
//! e.g. `http://host:1234/v1`), `ApiKey` and `Modell`; `[KI] Standard` names the
//! default one, `[KI] Suche` the SearXNG address. Read on every request.
//! `Typ=Anthropic` makes a section a Claude API server (Anthropic Messages API,
//! [`claude`]; `Url` optional, default `https://api.anthropic.com`); absent or any
//! other value = OpenAI-compatible as before. `Modell<N>.Effort` (low, medium,
//! high, xhigh, max) sets the effort of a Claude model.
//!
//! Models of a server: numbered keys in its section, `Modell<N>=<model id>` with
//! `Modell<N>.Name` (shown name), `Modell<N>.Kann` (capabilities `text,bild,ocr`;
//! missing or `auto` = as the server says: LM Studio `/api/v0/models`, else
//! `/api/v1/models` (e.g. Eliezer), Ollama `/api/show`, or learned from a refusal) and `Modell<N>.Rollen` (`chat`, `bild`,
//! `ocr`, `suche`; one model per role and server, the first one wins). The old
//! single key `Modell` stays readable: it is the chat model when no numbered model
//! has the role `chat` (the settings keep it equal to the chat model, for older
//! versions).
//!
//! A question with a picture goes, in this order, to the chat model if it reads
//! images, else to the image model (role `bild`), else the OCR model (role `ocr`)
//! reads the print and the chat model gets that text, else only the codes read by
//! ElagER itself (rxing) go along as text.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as J};

use crate::api::Shared;
use crate::settings::ElagerIni;

pub(crate) mod claude;
pub mod costs;
pub mod store;

/// Rounds of tool calls in one turn before the model must answer.
const MAX_ROUNDS: usize = 8;
/// A tool result is cut to this many characters (small local models, context).
const MAX_TOOL_CHARS: usize = 6000;
/// Characters of datasheet text per read_datasheet call in the chat (below
/// [`MAX_TOOL_CHARS`], room for escaping, page numbers and the hint; the rest
/// of a longer page follows with `offset`, as the hint says).
const DATASHEET_CHARS: usize = 4000;
/// Earlier messages kept.
const MAX_HISTORY: usize = 30;
/// One request to the model may take this long.
const DEADLINE: Duration = Duration::from_secs(300);
/// The whole question (all models tried, OCR, tool rounds, searches) ends after this.
const TURN_DEADLINE: Duration = Duration::from_secs(600);
/// Longest text of one message taken from the browser.
const MAX_TEXT: usize = 4000;

/// The inventory tools the model gets (all read-only MCP tools).
const STOCK_TOOLS: &[&str] = &["search", "get_part", "box_contents", "list_boxes", "list_packages", "list_parts", "list_types", "knowledge_page", "list_datasheets", "read_datasheet"];

/// Kind of API a server speaks (`Typ` of its section).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ApiKind {
    /// OpenAI-compatible `/chat/completions` (LM Studio, Ollama, vLLM, …)
    #[default]
    Openai,
    /// Claude API (Anthropic Messages API)
    Anthropic,
}

impl ApiKind {
    /// `Anthropic` (or `Claude`), any case; everything else is OpenAI-compatible.
    pub fn parse(v: Option<&str>) -> ApiKind {
        match v.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("anthropic" | "claude") => ApiKind::Anthropic,
            _ => ApiKind::Openai,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Endpoint {
    pub name: String,
    /// API of the server (`Typ`)
    pub typ: ApiKind,
    /// not shown: may name internal hosts or carry a key in its query
    #[serde(skip)]
    pub url: String,
    pub model: String,
    #[serde(skip)]
    pub key: Option<String>,
    /// extra trusted CA (PEM file) for an https endpoint with an own certificate
    #[serde(skip)]
    pub ca: Option<std::path::PathBuf>,
    pub default: bool,
    /// The models set up for this server (numbered keys, the old `Modell` included).
    pub models: Vec<ModelCfg>,
    /// model with the role `bild`: for questions with a picture (may be empty)
    pub image_model: String,
    /// model with the role `ocr`: reads the print off a picture (may be empty)
    pub ocr_model: String,
    /// model with the role `suche` (stored for searching; may be empty)
    pub search_model: String,
    /// What is known now about `model` reading images (setting, else detected or
    /// learned in this session); `None` = unknown (tried).
    pub model_vision: Option<bool>,
}

/// Role of a model on its server; one model per role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Chat,
    Bild,
    Ocr,
    Suche,
}

impl Role {
    pub const ALL: [Role; 4] = [Role::Chat, Role::Bild, Role::Ocr, Role::Suche];

    fn parse(s: &str) -> Option<Role> {
        match s.trim().to_ascii_lowercase().as_str() {
            "chat" => Some(Role::Chat),
            "bild" | "image" | "vision" => Some(Role::Bild),
            "ocr" => Some(Role::Ocr),
            "suche" | "search" => Some(Role::Suche),
            _ => None,
        }
    }
}

/// Capabilities of a model set by hand (`Modell<N>.Kann`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
pub struct Caps {
    pub text: bool,
    pub bild: bool,
    pub ocr: bool,
}

impl Caps {
    /// `text,bild,ocr` (any separator); empty or `auto` = not set (`None`).
    pub fn parse(v: Option<&str>) -> Option<Caps> {
        let v = v.map(str::trim).filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("auto"))?;
        let mut c = Caps::default();
        for w in v.split(|ch: char| ch == ',' || ch == ';' || ch.is_whitespace()).filter(|w| !w.is_empty()) {
            match w.to_ascii_lowercase().as_str() {
                "text" => c.text = true,
                "bild" | "image" | "vision" => c.bild = true,
                "ocr" => c.ocr = true,
                _ => {}
            }
        }
        Some(c)
    }
}

/// One model of a server.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ModelCfg {
    /// number N of the keys `Modell<N>…`; `None` = only the old key `Modell`
    pub num: Option<u32>,
    pub id: String,
    /// shown name (may be empty)
    pub name: String,
    /// set by hand; `None` = automatic
    pub caps: Option<Caps>,
    pub roles: Vec<Role>,
    /// effort of a Claude model (`Modell<N>.Effort`: low … max); `None` = the model's default
    pub effort: Option<String>,
}

/// `Modell<N>.Effort` if it is a known level (lower case), else `None`.
fn parse_effort(v: Option<String>) -> Option<String> {
    let v = v?.trim().to_ascii_lowercase();
    claude::EFFORTS.contains(&v.as_str()).then_some(v)
}

/// The models of section `sec`: numbered keys in number order, the old `Modell`
/// as chat model if no numbered model has that role; each role kept by its first model.
pub fn parse_models(ini: &ElagerIni, sec: &str) -> Vec<ModelCfg> {
    let mut nums: Vec<u32> = ini
        .keys(sec)
        .iter()
        .filter_map(|k| {
            let k = k.trim();
            let rest = k.get(..6).filter(|h| h.eq_ignore_ascii_case("modell")).map(|_| &k[6..])?;
            (!rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())).then(|| rest.parse().ok()).flatten()
        })
        .collect();
    nums.sort_unstable();
    nums.dedup();
    let mut out: Vec<ModelCfg> = Vec::new();
    for n in nums {
        let Some(id) = ini.get(sec, &format!("Modell{n}")) else { continue };
        if out.iter().any(|m| m.id.eq_ignore_ascii_case(&id)) {
            continue;
        }
        let mut roles: Vec<Role> = Vec::new();
        for r in ini.get(sec, &format!("Modell{n}.Rollen")).unwrap_or_default().split([',', ';', ' ']).filter_map(Role::parse) {
            if !roles.contains(&r) {
                roles.push(r);
            }
        }
        out.push(ModelCfg {
            num: Some(n),
            id,
            name: ini.get(sec, &format!("Modell{n}.Name")).unwrap_or_default(),
            caps: Caps::parse(ini.get(sec, &format!("Modell{n}.Kann")).as_deref()),
            roles,
            effort: parse_effort(ini.get(sec, &format!("Modell{n}.Effort"))),
        });
    }
    if let Some(legacy) = ini.get(sec, "Modell") {
        if !out.iter().any(|m| m.roles.contains(&Role::Chat)) {
            match out.iter_mut().find(|m| m.id.eq_ignore_ascii_case(&legacy)) {
                Some(m) => m.roles.insert(0, Role::Chat),
                None => out.insert(0, ModelCfg { num: None, id: legacy, name: String::new(), caps: None, roles: vec![Role::Chat], effort: None }),
            }
        }
    }
    for r in Role::ALL {
        let mut seen = false;
        for m in out.iter_mut() {
            if m.roles.contains(&r) {
                if seen {
                    m.roles.retain(|x| *x != r);
                }
                seen = true;
            }
        }
    }
    out
}

/// The model of `role` (empty if none); the chat model falls back to the first model.
fn role_model(models: &[ModelCfg], role: Role) -> String {
    models
        .iter()
        .find(|m| m.roles.contains(&role))
        .or_else(|| (role == Role::Chat).then(|| models.first()).flatten())
        .map(|m| m.id.clone())
        .unwrap_or_default()
}

/// What this session knows about models reading images: (address, model) → yes/no
/// and since when, from the servers' model lists, an image test or a refusal.
static KNOWN: LazyLock<Mutex<HashMap<(String, String), (bool, Instant)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// "Cannot read images" is forgotten after this (the model may have been swapped on the server).
const FORGET_NO_IMAGES: Duration = Duration::from_secs(30 * 60);
/// Addresses whose model list was already asked (and answered) for capabilities in this session.
static PROBED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Context windows (tokens) known in this session: from the model list or learned
/// from a refusal ("does not fit the context window").
/// A learned (halved) value carries its time and is forgotten after `FORGET_NO_IMAGES`
/// (a misjudged refusal or a model reloaded with a larger window).
static CONTEXT: LazyLock<Mutex<HashMap<(String, String), (usize, Option<Instant>)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// Models that refused the `temperature` parameter (e.g. OpenAI reasoning models).
static NO_TEMPERATURE: LazyLock<Mutex<HashSet<(String, String)>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Known context window: the learned one while fresh, else the one from the model list.
fn known_context(url: &str, model: &str) -> Option<usize> {
    let key = known_key(url, model);
    let c = CONTEXT.lock().unwrap_or_else(|e| e.into_inner());
    let listed = c.get(&(key.0.clone(), format!("{}#list", key.1))).map(|v| v.0);
    match c.get(&key) {
        Some((n, Some(at))) if at.elapsed() < FORGET_NO_IMAGES => Some(*n),
        _ => listed,
    }
}

/// The window named by the server's model list.
fn remember_context(url: &str, model: &str, tokens: usize) {
    if !model.trim().is_empty() {
        let (u, m) = known_key(url, model);
        CONTEXT.lock().unwrap_or_else(|e| e.into_inner()).insert((u, format!("{m}#list")), (tokens, None));
    }
}

/// A smaller window learned from a refusal (for a while).
fn learn_context(url: &str, model: &str, tokens: usize) {
    if !model.trim().is_empty() {
        CONTEXT.lock().unwrap_or_else(|e| e.into_inner()).insert(known_key(url, model), (tokens, Some(Instant::now())));
    }
}

fn known_key(url: &str, model: &str) -> (String, String) {
    (url.trim_end_matches('/').to_lowercase(), model.trim().to_lowercase())
}

/// Known image capability of `model` on the server at `url` (session knowledge).
pub fn known_vision(url: &str, model: &str) -> Option<bool> {
    known_vision_at(url, model, Instant::now())
}

/// Like `known_vision`, as seen at `now`: a "no" older than `FORGET_NO_IMAGES` counts as unknown.
fn known_vision_at(url: &str, model: &str, now: Instant) -> Option<bool> {
    let (can, at) = *KNOWN.lock().unwrap_or_else(|e| e.into_inner()).get(&known_key(url, model))?;
    (can || now.saturating_duration_since(at) < FORGET_NO_IMAGES).then_some(can)
}

pub(crate) fn remember_vision(url: &str, model: &str, can: bool) {
    if !model.trim().is_empty() {
        KNOWN.lock().unwrap_or_else(|e| e.into_inner()).insert(known_key(url, model), (can, Instant::now()));
    }
}

impl Endpoint {
    /// `model` reads images: as set by hand (`Kann`), else what is known.
    pub(crate) fn vision_of(&self, model: &str) -> Option<bool> {
        if let Some(c) = self.models.iter().find(|m| m.id.eq_ignore_ascii_case(model)).and_then(|m| m.caps) {
            return Some(c.bild);
        }
        if self.typ == ApiKind::Anthropic {
            // Claude models read images
            return Some(true);
        }
        known_vision(&self.url, model)
    }

    /// The same endpoint with `model` as chat model (choice of the chat window).
    fn with_chat_model(&self, model: &str) -> Endpoint {
        let mut e = self.clone();
        e.model = model.trim().to_string();
        e.model_vision = e.vision_of(&e.model);
        e
    }

    /// Asks the server once per session which of its models read images (short
    /// timeout, errors ignored), unless everything needed is known already.
    pub(crate) async fn probe_once(&self) {
        // the Claude API has no LM Studio/Ollama lists to ask (and the key stays out of them)
        if self.typ == ApiKind::Anthropic {
            return;
        }
        let mut wanted: Vec<String> = self.models.iter().filter(|m| m.caps.is_none()).map(|m| m.id.clone()).collect();
        if !self.model.is_empty() && !self.models.iter().any(|m| m.id.eq_ignore_ascii_case(&self.model)) {
            wanted.push(self.model.clone());
        }
        // the chat model's context window is wanted even when its capabilities are set by hand
        let ctx_known = self.model.is_empty() || known_context(&self.url, &self.model).is_some();
        if ctx_known && wanted.iter().all(|m| known_vision(&self.url, m).is_some()) {
            return;
        }
        if PROBED.lock().unwrap_or_else(|e| e.into_inner()).contains(&self.url.to_lowercase()) {
            return;
        }
        // only a server that answered counts as asked (one that was down is asked again)
        let (_, answered) = probe(&self.url, self.key.as_deref(), self.ca.as_deref(), &wanted).await;
        if answered {
            PROBED.lock().unwrap_or_else(|e| e.into_inner()).insert(self.url.to_lowercase());
        }
    }
}

/// Time one capability query may take (it must not hold up the chat).
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// Models asked one by one (Ollama `/api/show`) at most.
const MAX_PROBE_MODELS: usize = 40;

/// What one entry of a server's model list says: the model id, whether it reads
/// images and whether it is an OCR model (`None` = the entry does not say).
#[derive(Debug, PartialEq)]
struct ListedCaps {
    id: String,
    vision: Option<bool>,
    ocr: Option<bool>,
    /// context window in tokens (loaded size before the largest possible one)
    ctx: Option<usize>,
}

/// The context window an entry of a model list names: LM Studio `loaded_context_length`
/// (or `loaded_instances[0].config.context_length`), `context_length`, `context_window`
/// or `n_ctx`; `max_context_length` only up to `DEFAULT_CONTEXT`.
fn listed_context(m: &J) -> Option<usize> {
    let num = |v: Option<&J>| v.and_then(J::as_u64).filter(|n| *n >= 256).map(|n| n as usize);
    num(m.get("loaded_context_length"))
        .or_else(|| num(m.pointer("/loaded_instances/0/config/context_length")))
        .or_else(|| num(m.get("context_length")))
        .or_else(|| num(m.get("context_window")))
        .or_else(|| num(m.get("n_ctx")))
        // not loaded: the largest possible window, but it may load with a much smaller one
        .or_else(|| num(m.get("max_context_length")).map(|n| n.min(DEFAULT_CONTEXT)))
}

/// Reads a model list of LM Studio (`GET /api/v0/models`: `data`, `type` vlm/llm,
/// `capabilities` as array) or of the newer form (`GET /api/v1/models`, e.g. the
/// Eliezer server or LM Studio's REST v1: `data` or `models`, id in `id`, `key` or
/// `model`, `capabilities` as object like `{"vision": true, "ocr": true}`).
/// In an object, `vision` decides over `type`; OCR only counts where it is named
/// (an array entry "ocr" or `ocr: true|false`); an object with `ocr: true` but
/// without `vision` leaves vision unknown. An empty `data` falls back to `models`.
fn parse_model_list(r: &J) -> Vec<ListedCaps> {
    let nonempty = |k: &str| r.get(k).and_then(J::as_array).filter(|a| !a.is_empty());
    let list = nonempty("data").or_else(|| nonempty("models")).or_else(|| r.as_array());
    let named = |c: &[J], what: &str| c.iter().any(|x| x.as_str().is_some_and(|x| x.eq_ignore_ascii_case(what)));
    let mut out = Vec::new();
    for m in list.into_iter().flatten() {
        let Some(id) = ["id", "key", "model"].iter().find_map(|k| m.get(*k).and_then(J::as_str)).map(str::trim).filter(|s| !s.is_empty()) else { continue };
        let caps = m.get("capabilities");
        let (caps_vision, said_vision, ocr) = match caps {
            Some(J::Array(c)) => (named(c, "vision"), None, named(c, "ocr").then_some(true)),
            Some(J::Object(o)) => (false, o.get("vision").and_then(J::as_bool), o.get("ocr").and_then(J::as_bool)),
            _ => (false, None, None),
        };
        // an object naming OCR but not vision says nothing about images: unknown, not "no"
        let ocr_only = matches!(caps, Some(J::Object(_))) && said_vision.is_none() && ocr == Some(true);
        let vision = said_vision.or(match m.get("type").and_then(J::as_str) {
            _ if ocr_only => None,
            Some("vlm") => Some(true),
            Some("llm") => Some(caps_vision),
            _ if caps_vision => Some(true),
            _ => None,
        });
        out.push(ListedCaps { id: id.to_string(), vision, ocr, ctx: listed_context(m) });
    }
    out
}

/// What the server says about its models: reads images (`vision`) and OCR model (`ocr`).
#[derive(Debug, Default)]
pub struct Probed {
    pub vision: BTreeMap<String, bool>,
    pub ocr: BTreeMap<String, bool>,
}

/// Which models of the server at `base` (`…/v1`) read images, as far as the server
/// says: LM Studio's `GET /api/v0/models` (`type` vlm/llm, `capabilities`), else
/// `GET /api/v1/models` (capabilities as object, e.g. the Eliezer server), else
/// Ollama's `POST /api/show` per model of `models` (`capabilities` with "vision").
/// A plain OpenAI server says nothing: empty map. Errors are ignored. The results
/// are remembered for this session.
#[cfg(test)]
pub async fn probe_vision(base: &str, key: Option<&str>, ca: Option<&std::path::Path>, models: &[String]) -> BTreeMap<String, bool> {
    probe(base, key, ca, models).await.0.vision
}

/// `probe_vision` with the OCR capability too.
pub async fn probe_caps(base: &str, key: Option<&str>, ca: Option<&std::path::Path>, models: &[String]) -> Probed {
    probe(base, key, ca, models).await.0
}

/// `probe_caps`, and whether the server answered at all (any HTTP status).
async fn probe(base: &str, key: Option<&str>, ca: Option<&std::path::Path>, models: &[String]) -> (Probed, bool) {
    let answered_by = |r: &Result<J>| match r {
        Ok(_) => true,
        Err(e) => e.chain().any(|c| c.downcast_ref::<crate::httpc::HttpStatus>().is_some()),
    };
    let mut answered = false;
    let base = base.trim_end_matches('/');
    let root = match base.len().checked_sub(3).filter(|&i| base.is_char_boundary(i) && base[i..].eq_ignore_ascii_case("/v1")) {
        Some(i) => &base[..i],
        None => base,
    };
    let headers: Vec<(&str, String)> = key.iter().map(|k| ("authorization", format!("Bearer {k}"))).collect();
    let opts = crate::httpc::Opts { timeout: PROBE_TIMEOUT, ca };
    let mut out = BTreeMap::new();
    let mut ocr = BTreeMap::new();
    // LM Studio (v0), else the newer list (v1: Eliezer, LM Studio REST v1)
    for path in ["api/v0/models", "api/v1/models"] {
        let r = crate::httpc::get_json(&format!("{root}/{path}"), &headers, opts).await;
        // no HTTP answer at all (timeout, refused): the other questions would only
        // wait as long again, so a silent server costs one timeout, not three
        if !answered_by(&r) {
            return (Probed { vision: out, ocr }, answered);
        }
        answered = true;
        if let Ok(r) = r {
            for m in parse_model_list(&r) {
                if let Some(n) = m.ctx {
                    remember_context(base, &m.id, n);
                }
                if let Some(can) = m.vision {
                    out.insert(m.id.clone(), can);
                }
                if let Some(o) = m.ocr {
                    ocr.insert(m.id, o);
                }
            }
        }
        if !out.is_empty() || !ocr.is_empty() {
            break;
        }
    }
    // Ollama: one question per model; a model it does not know (404 naming the model)
    // is skipped, any other error ends it (not an Ollama server, or unreachable)
    if out.is_empty() {
        for m in models.iter().filter(|m| !m.trim().is_empty()).take(MAX_PROBE_MODELS) {
            let r = crate::httpc::post_json(&format!("{root}/api/show"), &headers, &json!({"model": m}), opts).await;
            answered |= answered_by(&r);
            let r = match r {
                Ok(r) => r,
                Err(e) => {
                    let unknown_model = e.chain().filter_map(|c| c.downcast_ref::<crate::httpc::HttpStatus>()).any(|h| h.status == 404 && h.text.to_lowercase().contains(&m.to_lowercase()));
                    if unknown_model {
                        continue;
                    }
                    break;
                }
            };
            let Some(caps) = r.get("capabilities").and_then(J::as_array) else { break };
            out.insert(m.clone(), caps.iter().any(|x| x.as_str().is_some_and(|x| x.eq_ignore_ascii_case("vision"))));
        }
    }
    for (m, can) in &out {
        remember_vision(base, m, *can);
    }
    (Probed { vision: out, ocr }, answered)
}

/// Endpoints like `endpoints`, after asking servers not asked yet in this session
/// which models read images (all at once, short timeout).
pub async fn endpoints_checked(ini: &ElagerIni) -> Vec<Endpoint> {
    let mut set = tokio::task::JoinSet::new();
    for e in endpoints(ini) {
        set.spawn(async move { e.probe_once().await });
    }
    while set.join_next().await.is_some() {}
    endpoints(ini)
}

/// Endpoints of the settings, the default one first. A section header written
/// twice (also in other case) is one endpoint: the first value of each key wins,
/// like EleLa's TIniFile reads it; the settings writer rewrites every occurrence.
pub fn endpoints(ini: &ElagerIni) -> Vec<Endpoint> {
    let default = ini.get("KI", "Standard");
    let mut out: Vec<Endpoint> = ini
        .sections()
        .into_iter()
        .filter_map(|sec| {
            let name = crate::settings::ki_endpoint_name(&sec)?.to_string();
            let typ = ApiKind::parse(ini.get(&sec, "Typ").as_deref());
            let url = match ini.get(&sec, "Url").map(|u| u.trim().to_string()).filter(|u| !u.is_empty()) {
                Some(u) => u,
                None if typ == ApiKind::Anthropic => claude::DEFAULT_URL.to_string(),
                None => return None,
            };
            let mut url = url.trim_end_matches('/').to_string();
            if typ == ApiKind::Anthropic {
                // the SDK adds /v1 itself
                if let Some(i) = url.len().checked_sub(3).filter(|&i| url.is_char_boundary(i) && url[i..].eq_ignore_ascii_case("/v1")) {
                    url.truncate(i);
                }
            }
            let models = parse_models(ini, &sec);
            let model = role_model(&models, Role::Chat);
            let model_vision = match models.iter().find(|m| m.id.eq_ignore_ascii_case(&model)).and_then(|m| m.caps) {
                Some(c) => Some(c.bild),
                None if typ == ApiKind::Anthropic => Some(true),
                None => known_vision(&url, &model),
            };
            Some(Endpoint {
                typ,
                default: default.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(&name)),
                model,
                key: ini.get(&sec, "ApiKey"),
                ca: ini.get(&sec, "CA").map(std::path::PathBuf::from),
                url,
                name,
                image_model: role_model(&models, Role::Bild),
                ocr_model: role_model(&models, Role::Ocr),
                search_model: role_model(&models, Role::Suche),
                models,
                model_vision,
            })
        })
        .collect();
    if !out.iter().any(|e| e.default) {
        if let Some(e) = out.first_mut() {
            e.default = true;
        }
    }
    out.sort_by_key(|e| !e.default);
    out
}

/// Result of a connection test or a model query.
#[derive(Debug, Serialize)]
pub struct TestResult {
    pub ok: bool,
    pub message: String,
    /// Models the server offers (`GET <Url>/models`).
    pub models: Vec<String>,
    /// Which of them read images (true) or only text (false), as far as known.
    pub vision: BTreeMap<String, bool>,
    /// Which of them the server calls OCR models (only where it says so).
    pub ocr: BTreeMap<String, bool>,
}

/// Time a connection test may take.
const TEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Model query from the settings form: a stored endpoint by `name`, or the address
/// typed in the form (`url`, with `key`/`ca` from the form) before it is saved.
#[derive(Debug, Default, Deserialize)]
pub struct ModelsReq {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    /// typed in the form (request body only); empty = the stored one, if allowed
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub ca: Option<String>,
    /// `Typ` chosen in the form (`anthropic`; empty = the stored one, else OpenAI-compatible)
    #[serde(default)]
    pub typ: Option<String>,
}

/// An error text with the key replaced by `***` (a server may echo it back).
pub(crate) fn masked(text: String, key: Option<&str>) -> String {
    match key.map(str::trim).filter(|k| k.len() >= 3) {
        Some(k) => text.replace(k, "***"),
        None => text,
    }
}

/// `GET <base>/models` (OpenAI format): the model ids, sorted.
async fn fetch_models(base: &str, key: Option<&str>, ca: Option<&std::path::Path>) -> Result<Vec<String>> {
    let headers: Vec<(&str, String)> = key.iter().map(|k| ("authorization", format!("Bearer {k}"))).collect();
    let opts = crate::httpc::Opts { timeout: TEST_TIMEOUT, ca };
    let r = crate::httpc::get_json(&format!("{}/models", base.trim_end_matches('/')), &headers, opts).await?;
    let mut models: Vec<String> = r
        .get("data")
        .and_then(J::as_array)
        .map(|a| a.iter().filter_map(|m| m.get("id").and_then(J::as_str).map(str::to_string)).collect())
        .unwrap_or_default();
    models.sort();
    models.dedup();
    models.truncate(500);
    Ok(models)
}

/// Asks the stored endpoint `name` for its models with its key and CA, and checks
/// that its model is offered. Only stored endpoints: the key never goes to an
/// address from the request.
pub async fn test_endpoint(ini: &ElagerIni, name: &str) -> TestResult {
    let name = name.trim();
    let eps = endpoints(ini);
    let Some(ep) = eps.iter().find(|e| e.name.eq_ignore_ascii_case(name)) else {
        return TestResult { ok: false, message: format!("KI-Server „{name}“ ist nicht eingerichtet (erst speichern)"), models: vec![], vision: BTreeMap::new(), ocr: BTreeMap::new() };
    };
    let fetched = if ep.typ == ApiKind::Anthropic {
        match ep.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            Some(k) => claude::list_models(&ep.url, k, ep.ca.clone(), TEST_TIMEOUT).await,
            None => Err(anyhow!("kein API-Schlüssel eingetragen")),
        }
    } else {
        fetch_models(&ep.url, ep.key.as_deref(), ep.ca.as_deref()).await
    };
    let models = match fetched {
        Ok(m) => m,
        Err(e) => return TestResult { ok: false, message: masked(format!("Keine Verbindung zu „{}“: {e:#}", ep.name), ep.key.as_deref()), models: vec![], vision: BTreeMap::new(), ocr: BTreeMap::new() },
    };
    let offered = models.is_empty() || models.iter().any(|m| m.eq_ignore_ascii_case(&ep.model));
    let message = if ep.model.is_empty() {
        format!("Verbunden, {} Modelle; kein Modell eingestellt", models.len())
    } else if offered {
        format!("Verbunden, {} Modelle; Modell „{}“ ist bereit", models.len(), ep.model)
    } else {
        format!("Verbunden, {} Modelle, aber Modell „{}“ ist nicht dabei", models.len(), ep.model)
    };
    let Probed { mut vision, ocr } = if ep.typ == ApiKind::Anthropic {
        // Claude models read images
        Probed { vision: models.iter().map(|m| (m.clone(), true)).collect(), ocr: BTreeMap::new() }
    } else {
        probe_caps(&ep.url, ep.key.as_deref(), ep.ca.as_deref(), &models).await
    };
    // the session's knowledge (an image test, a refusal) fills the gaps
    for m in &models {
        if let (false, Some(v)) = (vision.contains_key(m), known_vision(&ep.url, m)) {
            vision.insert(m.clone(), v);
        }
    }
    let message = match ep.vision_of(&ep.model).or_else(|| vision.get(&ep.model).copied()) {
        Some(false) if !ep.model.is_empty() => format!("{message}; es kann keine Bilder lesen"),
        Some(true) if !ep.model.is_empty() => format!("{message}; es kann Bilder lesen"),
        _ => message,
    };
    TestResult { ok: !ep.model.is_empty() && offered, message, models, vision, ocr }
}

/// The model list for the settings form. With `url`, that address is asked; the
/// stored key (and CA) of endpoint `name` is only sent along if `url` is the
/// stored address (like the database password: a stored secret never goes to
/// another host). A key typed in the form is used as given.
pub async fn list_models(ini: &ElagerIni, req: &ModelsReq) -> TestResult {
    let mut key = None;
    match list_models_inner(ini, req, &mut key).await {
        Ok((models, Probed { vision, ocr })) => TestResult { ok: true, message: format!("{} Modelle gefunden", models.len()), models, vision, ocr },
        Err(e) => TestResult { ok: false, message: masked(format!("{e:#}"), key.as_deref()), models: vec![], vision: BTreeMap::new(), ocr: BTreeMap::new() },
    }
}

/// `used_key`: the key sent, so the caller can mask it in an error text.
async fn list_models_inner(ini: &ElagerIni, req: &ModelsReq, used_key: &mut Option<String>) -> Result<(Vec<String>, Probed)> {
    let nonempty = |o: &Option<String>| o.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let eps = endpoints(ini);
    let stored = nonempty(&req.name).and_then(|n| eps.into_iter().find(|e| e.name.eq_ignore_ascii_case(&n)));
    let typ = match nonempty(&req.typ) {
        Some(t) => ApiKind::parse(Some(&t)),
        None => stored.as_ref().map(|e| e.typ).unwrap_or_default(),
    };
    // the Claude API's default address when the form names none
    let req_url = nonempty(&req.url).or_else(|| (typ == ApiKind::Anthropic && stored.is_none()).then(|| claude::DEFAULT_URL.to_string()));
    let (url, key, ca) = match req_url {
        Some(url) => {
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                bail!("Adresse muss mit http:// oder https:// beginnen");
            }
            let url = url.trim_end_matches('/').to_string();
            let same = stored.as_ref().filter(|e| e.url.eq_ignore_ascii_case(&url));
            let key = nonempty(&req.key).or_else(|| same.and_then(|e| e.key.clone()));
            let ca = nonempty(&req.ca).map(std::path::PathBuf::from).or_else(|| same.and_then(|e| e.ca.clone()));
            (url, key, ca)
        }
        None => {
            let e = stored.ok_or_else(|| anyhow!("Keine Adresse angegeben"))?;
            (e.url, nonempty(&req.key).or(e.key), e.ca)
        }
    };
    used_key.clone_from(&key);
    if typ == ApiKind::Anthropic {
        let mut url = url.trim_end_matches('/').to_string();
        if url.to_ascii_lowercase().ends_with("/v1") {
            url.truncate(url.len() - 3);
        }
        let key = key.as_deref().map(str::trim).filter(|k| !k.is_empty()).ok_or_else(|| anyhow!("Modelle nicht abrufbar: kein API-Schlüssel eingetragen – Modell-IDs bitte von Hand eintragen"))?;
        let models = claude::list_models(&url, key, ca, TEST_TIMEOUT).await.map_err(|e| anyhow!("Modelle nicht abrufbar: {e:#}"))?;
        let vision = models.iter().map(|m| (m.clone(), true)).collect();
        return Ok((models, Probed { vision, ocr: BTreeMap::new() }));
    }
    let models = fetch_models(&url, key.as_deref(), ca.as_deref()).await.map_err(|e| anyhow!("Modelle nicht abrufbar: {e:#}"))?;
    let mut caps = probe_caps(&url, key.as_deref(), ca.as_deref(), &models).await;
    for m in &models {
        if let (false, Some(v)) = (caps.vision.contains_key(m), known_vision(&url, m)) {
            caps.vision.insert(m.clone(), v);
        }
    }
    Ok((models, caps))
}

/// A tiny picture (8 × 8, grey) for the image test.
fn tiny_png() -> String {
    use base64::Engine;
    let mut buf = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut buf, 8, 8);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().expect("png header");
        w.write_image_data(&[200u8; 64]).expect("png data");
    }
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(buf))
}

/// Image test from the settings (button only: it may load the model on the server):
/// sends a tiny picture to `model` (empty = the chat model) of the stored endpoint
/// `name` and remembers the answer for this session.
pub async fn vision_test(ini: &ElagerIni, name: &str, model: Option<&str>) -> TestResult {
    let name = name.trim();
    let eps = endpoints(ini);
    let Some(ep) = eps.iter().find(|e| e.name.eq_ignore_ascii_case(name)) else {
        return TestResult { ok: false, message: format!("KI-Server „{name}“ ist nicht eingerichtet (erst speichern)"), models: vec![], vision: BTreeMap::new(), ocr: BTreeMap::new() };
    };
    let model = model.map(str::trim).filter(|m| !m.is_empty()).unwrap_or(&ep.model).to_string();
    if model.is_empty() {
        return TestResult { ok: false, message: "Kein Modell eingestellt".into(), models: vec![], vision: BTreeMap::new(), ocr: BTreeMap::new() };
    }
    if ep.typ == ApiKind::Anthropic {
        let mut vision = BTreeMap::new();
        return match claude::ask_once(ep, &model, "Antworte nur mit OK.", &[tiny_png()], Duration::from_secs(120), "test").await {
            Ok(_) => {
                vision.insert(model.clone(), true);
                TestResult { ok: true, message: format!("Modell „{model}“ kann Bilder lesen"), models: vec![], vision, ocr: BTreeMap::new() }
            }
            Err(e) => TestResult { ok: false, message: masked(format!("Bildeingabe nicht prüfbar: {e:#}"), ep.key.as_deref()), models: vec![], vision, ocr: BTreeMap::new() },
        };
    }
    let headers: Vec<(&str, String)> = ep.key.iter().map(|k| ("authorization", format!("Bearer {k}"))).collect();
    let body = json!({"model": model, "temperature": 0, "max_tokens": 8, "messages": [{"role": "user", "content": [
        {"type": "text", "text": "Antworte nur mit OK."},
        {"type": "image_url", "image_url": {"url": tiny_png()}},
    ]}]});
    let opts = crate::httpc::Opts { timeout: Duration::from_secs(120), ca: ep.ca.as_deref() };
    let mut vision = BTreeMap::new();
    match crate::httpc::post_json(&format!("{}/chat/completions", ep.url), &headers, &body, opts).await {
        Ok(_) => {
            remember_vision(&ep.url, &model, true);
            vision.insert(model.clone(), true);
            TestResult { ok: true, message: format!("Modell „{model}“ kann Bilder lesen"), models: vec![], vision, ocr: BTreeMap::new() }
        }
        Err(e) if is_image_refusal(&e) => {
            remember_vision(&ep.url, &model, false);
            vision.insert(model.clone(), false);
            TestResult { ok: false, message: masked(format!("Modell „{model}“ kann keine Bilder lesen ({e:#})"), ep.key.as_deref()), models: vec![], vision, ocr: BTreeMap::new() }
        }
        Err(e) => TestResult { ok: false, message: masked(format!("Bildeingabe nicht prüfbar: {e:#}"), ep.key.as_deref()), models: vec![], vision, ocr: BTreeMap::new() },
    }
}

/// The server refused a request because the model cannot read images
/// (LM Studio: "Model does not support image input", llama.cpp: "image input is
/// not supported", vLLM: "… is not a multimodal model", Ollama: "… does not support images").
pub fn is_image_refusal(e: &anyhow::Error) -> bool {
    let Some(h) = e.chain().find_map(|c| c.downcast_ref::<crate::httpc::HttpStatus>()) else { return false };
    // a client error only: a 500 may be anything (overload, crash) and must not mark the model
    if !(400..500).contains(&h.status) {
        return false;
    }
    let t = h.text.to_lowercase();
    [
        "does not support image",
        "doesn't support image",
        "does not support vision",
        "image input is not supported",
        "image input not supported",
        "images are not supported",
        "image_url is not supported",
        "vision is not supported",
        "not a multimodal",
        "mmproj",
        "no vision",
    ]
    .iter()
    .any(|p| t.contains(p))
}

/// One message of the conversation as the browser keeps it.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Msg {
    /// user | assistant
    pub role: String,
    #[serde(default)]
    pub content: String,
    /// Pictures as data URLs (JPEG/PNG), only on user messages.
    #[serde(default)]
    pub images: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct ChatReq {
    /// Endpoint name; empty = the default one.
    #[serde(default)]
    pub endpoint: Option<String>,
    pub messages: Vec<Msg>,
    /// Chat model chosen in the chat window (this session only); empty = the server's chat model.
    #[serde(default)]
    pub model: Option<String>,
    /// Codes the browser read from the picture of the latest message (rxing,
    /// `/api/scan`); `None` = not read (ElagER reads PNG pictures itself).
    #[serde(default)]
    pub codes: Option<Vec<ChatCode>>,
}

/// A code read from the picture.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct ChatCode {
    #[serde(default)]
    pub format: String,
    pub text: String,
}

/// Codes taken along as text at most, and characters of each.
const MAX_CODES: usize = 10;
const MAX_CODE_CHARS: usize = 500;

impl ChatCode {
    /// The code with format and text cut to `MAX_CODE_CHARS` characters.
    fn clipped(&self) -> ChatCode {
        let cut = |s: &str| if s.chars().count() > MAX_CODE_CHARS { format!("{}…", s.chars().take(MAX_CODE_CHARS).collect::<String>()) } else { s.to_string() };
        ChatCode { format: cut(&self.format), text: cut(&self.text) }
    }
}

#[derive(Debug, Serialize)]
pub struct ChatReply {
    pub reply: String,
    /// The model asks the user something (answer in the next message).
    pub question: bool,
    /// cards the model proposed (`propose_store_in`, `propose_transfer`); the user edits and runs them
    pub cards: Vec<crate::domain::storein::Proposed>,
    /// Tools used, for the user to follow: name and a short argument text.
    pub steps: Vec<J>,
    pub endpoint: String,
    pub model: String,
    /// The picture did not go to the model as a picture (only text derived from it).
    pub image_dropped: bool,
    /// What happened to the picture, for the user (German), e.g. the OCR text.
    pub notice: Option<String>,
}

const SYSTEM: &str = "Du bist der Bauteil-Assistent von ElagER, der Werkstatt- und Verkaufsverwaltung für Elektrotechnik. Der Benutzer zeigt dir Elektronikbauteile unter dem Mikroskop oder der Kamera \
(Bilder sind oft schwarz-weiß und kontrastverstärkt, damit der Aufdruck lesbar wird). Deine Aufgaben: \
1. Bauteil bestimmen: Gehäuse (Pinzahl, Bauform, z. B. SOT-23, SOIC-8, TSSOP-16, 0805), Aufdruck lesen, Hersteller-Logo erkennen. \
SMD-Codes und Aufdrucke mit web_search nachschlagen (z. B. „SMD code A7 SOT-23“ oder die Teilenummer mit „datasheet“). \
2. Im Bestand suchen (search, get_part, list_parts) und sagen, ob und wo es liegt (Kiste, Fach, Menge). \
ElagERs eigene Codes: EL-V<Nr> Kanban-Karte einer Variante, EL-K<Nr> Kistenetikett, EL-P<Nr> Projektetikett (Seite #/projects/<Nr>), EL-R<Nr> Etikett eines Beutels im Reservelager (Lagerplatz <Nr>, Nachfüllen per Umbuchung auf den Stammplatz) – search findet sie. \
3. Einlagern: Ziel ist, das Bauteil in möglichst wenigen Schritten einzulagern. Suche zuerst mit search im Bestand (auch Varianten, Artikel- und Herstellernummern); \
nimm ein passendes vorhandenes Bauteil bzw. eine vorhandene Variante, nur sonst ein neues (Typ aus list_types, Gehäuse aus list_packages). \
Platz: passende Kiste (list_boxes, box_contents), freie Fächer mit free_compartments. Dann sofort propose_store_in aufrufen – mit sinnvollen Vorgaben, der Benutzer kann jedes Feld \
in der Karte ändern und lagert per Knopf ein. Du schreibst und buchst nie selbst. \
4. Umlagern: Hat die Variante schon Bestand an einem Lagerplatz (get_part zeigt die Plätze mit bauteilkiste_id und Menge) und soll das Bauteil nur an einen anderen Platz, \
schlage mit propose_transfer eine Umlagerung von diesem Platz vor (from_place_id = bauteilkiste_id) – NIE ein zweites propose_store_in, das würde den Bestand verdoppeln. \
propose_store_in nur für Stück, die noch nicht im Bestand gebucht sind. \
Nutze alles, was der Benutzer schon gesagt hat (Pinzahl, Menge, Platz, Hersteller) und frage nie etwas erneut, das beantwortet ist. \
Frage höchstens EINE kurze Frage mit ask_user und nur, wenn ein Pflichtfeld (Bauteil, Menge) wirklich unbekannt ist; sonst schlage die Karte vor. \
Unklare Details (z. B. Rastermaß 0,5 oder 1,0 mm) schreibst du mit „unsicher“ in Variantenname oder Info, statt deshalb nachzufragen. \
Ein Ergebnis „Eingelagert: …“ im Gespräch heißt: der Benutzer hat die Karte ausgeführt. \
Wenn du ein Bauteil nur bestimmen sollst und dir nicht sicher bist (Aufdruck unlesbar, mehrere Kandidaten), frag mit ask_user nach, statt zu raten — z. B. „Bitte schräg beleuchten“. \
Antworte kurz und auf Deutsch. Nenne Unsicherheit offen. Erfinde keine Lagerplätze oder Bestände: nur, was die Werkzeuge liefern.";

fn own_tools() -> Vec<J> {
    vec![
        json!({"type": "function", "function": {"name": "web_search", "description": "Web search (SearXNG): datasheets, SMD marking codes, manufacturer logos. Returns title, url and snippet of the best hits.", "parameters": {"type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]}}}),
        json!({"type": "function", "function": {"name": "ask_user", "description": "Ask the user a question and end your turn (e.g. better light, another angle, quantity, which candidate). The answer comes as the next message.", "parameters": {"type": "object", "properties": {"question": {"type": "string"}}, "required": ["question"]}}}),
        json!({"type": "function", "function": {"name": "free_compartments", "description": "Free compartments of a box (grid of the box without blocked, joined and occupied ones; split ones as 15v/15h). Empty list: the box has no grid, any compartment text is fine.", "parameters": {"type": "object", "properties": {"box_id": {"type": "integer"}}, "required": ["box_id"]}}}),
        json!({"type": "function", "function": {"name": "propose_store_in", "description": "Propose to store a part (store-in card). The user sees the card in the chat, may edit every field and runs it with a button; nothing is written by this call. Part: part_id of an existing part, or part_name + type_id (+ part_info) for a new one. Variant: variant_id of an existing variant, or variant_name, package_id, manufacturer_id or manufacturer_name, article_no for a new one. Place: box_id and compartment (empty = the first free one). quantity in pieces. Search the inventory before proposing anything new. Only for pieces not booked yet: pieces that already have stock at a place are moved with propose_transfer, a store-in would count them twice. Returns the card as shown (names, free compartments, warnings such as an occupied compartment).", "parameters": {"type": "object", "properties": {
            "part_id": {"type": "integer"}, "part_name": {"type": "string"}, "type_id": {"type": "integer"}, "part_info": {"type": "string"},
            "variant_id": {"type": "integer"}, "variant_name": {"type": "string", "description": "e.g. \"24-polig RM 2,54 (Rastermaß unsicher)\""}, "package_id": {"type": "integer"},
            "manufacturer_id": {"type": "integer"}, "manufacturer_name": {"type": "string"}, "article_no": {"type": "string"},
            "box_id": {"type": "integer"}, "compartment": {"type": "string", "description": "compartment number like \"07\" or \"15v\""},
            "quantity": {"type": "number", "description": "pieces"}, "datasheet_url": {"type": "string"}, "reason": {"type": "string", "description": "short reason for the user"}
        }, "required": ["quantity"]}}}),
        json!({"type": "function", "function": {"name": "propose_transfer", "description": "Propose to move pieces that are already in stock (transfer card, booked like transfer_stock: out at the source place, in at the target, both journaled). Use it instead of propose_store_in when the variant already has stock at a place and only its place changes. from_place_id: bauteilkiste_id of the source place (from get_part or box_contents). Target: box_id and compartment (empty = the variant's place in that box, else the first free one). quantity in pieces (empty = the whole stock of the source). The user sees the card, may edit it and runs it with a button; nothing is written by this call. Returns the card as shown (source, stock there, free compartments, warnings).", "parameters": {"type": "object", "properties": {
            "from_place_id": {"type": "integer", "description": "bauteilkiste_id of the source place"},
            "box_id": {"type": "integer"}, "compartment": {"type": "string", "description": "compartment number like \"07\" or \"15v\""},
            "quantity": {"type": "number", "description": "pieces; empty = all at the source"}, "reason": {"type": "string", "description": "short reason for the user"}
        }, "required": ["from_place_id", "box_id"]}}}),
    ]
}

fn short(v: &J) -> String {
    let s = v.to_string();
    if s.chars().count() > 120 { format!("{}…", s.chars().take(120).collect::<String>()) } else { s }
}

fn cut(s: String) -> String {
    if s.chars().count() <= MAX_TOOL_CHARS {
        return s;
    }
    format!("{}… (gekürzt)", s.chars().take(MAX_TOOL_CHARS).collect::<String>())
}

/// Context window assumed when the server does not name it (a refusal teaches the real one).
const DEFAULT_CONTEXT: usize = 32768;
/// Smallest context window assumed after refusals.
const MIN_CONTEXT: usize = 2048;
/// Tokens counted for one picture (vision models need about 256–1500).
const IMAGE_TOKENS: usize = 1200;
/// Characters an older assistant answer keeps when the conversation must shrink.
const OLD_ANSWER_CHARS: usize = 600;

/// Rough token count of a request part: text about 3 characters a token (German,
/// JSON), a picture `IMAGE_TOKENS`, a message 4 more.
fn est_tokens(v: &J) -> usize {
    match v {
        J::String(s) => s.chars().count() / 3 + 1,
        J::Array(a) => a.iter().map(est_tokens).sum(),
        J::Object(o) if o.get("type").and_then(J::as_str) == Some("image_url") => IMAGE_TOKENS,
        J::Object(o) => o.iter().map(|(k, v)| k.chars().count() / 3 + 1 + est_tokens(v)).sum::<usize>() + if o.contains_key("role") { 4 } else { 0 },
        _ => 1,
    }
}

/// Longer than `n` by more than the "… (gekürzt)" a clipped text carries.
fn too_long(s: &str, n: usize) -> bool {
    s.chars().count() > n + 20
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}… (gekürzt)", s.chars().take(n).collect::<String>()) }
}

/// Shrinks `messages` (system first) to about `budget` tokens: older answers cut short,
/// then the oldest messages dropped (the latest question stays), then tool results
/// cut, then pictures beyond the first. Returns what was done (German) or `None`.
fn fit(messages: &mut Vec<J>, budget: usize) -> Option<String> {
    let total = |m: &[J]| m.iter().map(est_tokens).sum::<usize>();
    if total(messages) <= budget {
        return None;
    }
    let last_user = |m: &[J]| m.iter().rposition(|x| x["role"] == "user").unwrap_or(0);
    let mut done = Vec::new();
    // 1. older answers short
    let lu = last_user(messages);
    let mut cut_answers = false;
    for m in messages[1..lu].iter_mut().filter(|m| m["role"] == "assistant") {
        if let Some(t) = m["content"].as_str().filter(|t| too_long(t, OLD_ANSWER_CHARS)) {
            m["content"] = json!(clip(t, OLD_ANSWER_CHARS));
            cut_answers = true;
        }
    }
    if cut_answers {
        done.push("ältere Antworten gekürzt".to_string());
    }
    // 2. oldest messages out
    let mut dropped = 0;
    while total(messages) > budget && last_user(messages) > 1 {
        messages.remove(1);
        dropped += 1;
    }
    // the conversation must start with a question (strict templates: roles alternate)
    while messages.len() > 2 && messages[1]["role"] == "assistant" && last_user(messages) > 1 {
        messages.remove(1);
        dropped += 1;
    }
    if dropped > 0 {
        done.push(format!("{dropped} ältere Nachricht(en) weggelassen"));
    }
    // 3. tool results shorter
    for cap in [1500, 400] {
        if total(messages) <= budget {
            break;
        }
        let mut any = false;
        for m in messages.iter_mut().filter(|m| m["role"] == "tool") {
            if let Some(t) = m["content"].as_str().filter(|t| too_long(t, cap)) {
                m["content"] = json!(clip(t, cap));
                any = true;
            }
        }
        if any && !done.iter().any(|d| d.starts_with("Werkzeug")) {
            done.push("Werkzeugergebnisse gekürzt".to_string());
        }
    }
    // 4. one picture only
    if total(messages) > budget {
        let lu = last_user(messages);
        if let Some(parts) = messages[lu]["content"].as_array_mut() {
            let mut seen = 0;
            let before = parts.len();
            parts.retain(|p| p["type"] != "image_url" || { seen += 1; seen == 1 });
            if parts.len() < before {
                done.push("nur das erste Bild mitgeschickt".to_string());
            }
        }
    }
    (!done.is_empty()).then(|| done.join(", "))
}

/// The server refused a request that does not fit the model's context window.
pub fn is_context_refusal(e: &anyhow::Error) -> bool {
    let Some(h) = e.chain().find_map(|c| c.downcast_ref::<crate::httpc::HttpStatus>()) else { return false };
    if !(400..500).contains(&h.status) {
        return false;
    }
    let t = h.text.to_lowercase();
    (t.contains("context") && ["window", "length", "exceed", "fit", "size"].iter().any(|w| t.contains(w)))
        || ["n_ctx", "too many tokens", "prompt is too long", "tokens to keep", "maximum number of tokens"].iter().any(|w| t.contains(w))
}

/// The server refused the `temperature` parameter (only the default allowed).
pub fn is_temperature_refusal(e: &anyhow::Error) -> bool {
    let Some(h) = e.chain().find_map(|c| c.downcast_ref::<crate::httpc::HttpStatus>()) else { return false };
    let t = h.text.to_lowercase();
    (400..500).contains(&h.status) && t.contains("temperature") && ["unsupported", "not support", "does not support", "only the default"].iter().any(|w| t.contains(w))
}

/// Picture data URL check: only images, so nothing else is passed on.
pub(crate) fn image_ok(u: &str) -> bool {
    ["data:image/jpeg;base64,", "data:image/png;base64,", "data:image/webp;base64,"].iter().any(|p| u.starts_with(p))
}

/// The conversation as OpenAI messages; pictures only with the latest user message.
/// With `instead`, its pictures stay out and this text goes along in their place.
fn build_messages(history: &[Msg], instead: Option<&str>) -> Result<Vec<J>> {
    let hist = &history[history.len().saturating_sub(MAX_HISTORY)..];
    let last_user = hist.iter().rposition(|m| m.role == "user");
    let mut out = vec![json!({"role": "system", "content": SYSTEM})];
    for (i, m) in hist.iter().enumerate() {
        if m.content.chars().count() > MAX_TEXT {
            bail!("Nachricht zu lang (höchstens {MAX_TEXT} Zeichen)");
        }
        match m.role.as_str() {
            "assistant" => out.push(json!({"role": "assistant", "content": m.content})),
            "user" => {
                if let (true, false, Some(note)) = (Some(i) == last_user, m.images.is_empty(), instead) {
                    for img in &m.images {
                        if !image_ok(img) {
                            bail!("Bild ist keine JPEG/PNG/WebP-Daten-URL");
                        }
                    }
                    let q = if m.content.trim().is_empty() { "Was ist das?" } else { m.content.as_str() };
                    out.push(json!({"role": "user", "content": format!("{q}\n\n{note}")}));
                } else if Some(i) == last_user && !m.images.is_empty() {
                    let mut parts = vec![json!({"type": "text", "text": if m.content.trim().is_empty() { "Was ist das?" } else { m.content.as_str() }})];
                    for img in m.images.iter().take(4) {
                        if !image_ok(img) {
                            bail!("Bild ist keine JPEG/PNG/WebP-Daten-URL");
                        }
                        parts.push(json!({"type": "image_url", "image_url": {"url": img}}));
                    }
                    out.push(json!({"role": "user", "content": parts}));
                } else {
                    let note = if m.images.is_empty() { "" } else { " [Bild]" };
                    out.push(json!({"role": "user", "content": format!("{}{note}", m.content)}));
                }
            }
            r => bail!("Unbekannte Rolle: {r}"),
        }
    }
    if last_user.is_none() {
        bail!("Keine Frage gestellt");
    }
    Ok(out)
}

async fn web_search(ini: &ElagerIni, q: &str) -> Result<J> {
    let base = crate::websearch::base(ini)?;
    let hits = crate::websearch::search(&base, q, 6, false).await?;
    let hits: Vec<J> = hits.into_iter().map(|h| json!({"title": h.title, "url": h.url, "snippet": h.content})).collect();
    Ok(json!({"results": hits}))
}

pub async fn chat(st: &Shared, req: ChatReq) -> Result<ChatReply> {
    match tokio::time::timeout(TURN_DEADLINE, chat_turn(st, req)).await {
        Ok(r) => r,
        Err(_) => Err(anyhow!("Die KI hat nicht innerhalb von {} Minuten geantwortet – Frage abgebrochen. Bitte kürzer fragen oder ein schnelleres Modell wählen.", TURN_DEADLINE.as_secs() / 60)),
    }
}

/// The endpoint named in a request (empty = the default one, the first).
pub(crate) fn pick_endpoint<'a>(eps: &'a [Endpoint], name: Option<&str>) -> Result<&'a Endpoint> {
    if eps.is_empty() {
        bail!("Keine KI eingerichtet: in den Einstellungen (ElagER) einen Abschnitt [KI <Name>] mit Url, ApiKey und Modell anlegen");
    }
    match name.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => eps.iter().find(|e| e.name.eq_ignore_ascii_case(n)).ok_or_else(|| anyhow!("KI-Endpunkt „{n}“ ist nicht eingerichtet")),
        None => Ok(&eps[0]),
    }
}

/// Reading the print of one camera picture (button in the chat window).
#[derive(Debug, Deserialize)]
pub struct OcrReq {
    /// Endpoint name; empty = the default one.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// The picture as data URL (JPEG/PNG/WebP).
    pub image: String,
}

#[derive(Debug, Serialize)]
pub struct OcrReply {
    /// The text read (empty = nothing readable).
    pub text: String,
    pub endpoint: String,
    pub model: String,
}

/// The print of a picture, read by the endpoint's OCR model; the browser sends the
/// text on to the chat as a question.
pub async fn ocr(st: &Shared, req: OcrReq) -> Result<OcrReply> {
    let ini = ElagerIni::load(st.elager_ini.clone())?;
    let eps = endpoints(&ini);
    let ep = pick_endpoint(&eps, req.endpoint.as_deref())?;
    if ep.ocr_model.is_empty() {
        bail!("KI-Endpunkt „{}“: kein OCR-Modell eingestellt (Einstellungen → KI: Modell mit der Rolle OCR)", ep.name);
    }
    if !image_ok(&req.image) {
        bail!("Bild ist keine JPEG/PNG/WebP-Daten-URL");
    }
    let text = ocr_read(ep, std::slice::from_ref(&req.image))
        .await
        .map_err(|e| anyhow!(masked(format!("Das OCR-Modell „{}“ konnte den Aufdruck nicht lesen: {e:#}", ep.ocr_model), ep.key.as_deref())))?;
    Ok(OcrReply { text, endpoint: ep.name.clone(), model: ep.ocr_model.clone() })
}

async fn chat_turn(st: &Shared, req: ChatReq) -> Result<ChatReply> {
    let ini = ElagerIni::load(st.elager_ini.clone())?;
    let eps = endpoints(&ini);
    let ep = pick_endpoint(&eps, req.endpoint.as_deref())?;
    let chosen = match req.model.as_deref().map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) if m.chars().count() > 200 => bail!("Modellname zu lang"),
        Some(m) => ep.with_chat_model(m),
        None => ep.clone(),
    };
    let ep = &chosen;
    if ep.model.is_empty() {
        bail!("KI-Endpunkt „{}“: kein Chat-Modell eingestellt (Einstellungen → KI: Modell mit der Rolle Chat)", ep.name);
    }
    let last = req.messages.iter().rposition(|m| m.role == "user");
    let images: Vec<String> = last.map(|i| req.messages[i].images.iter().take(4).cloned().collect()).unwrap_or_default();
    // capabilities and context windows, once per session
    ep.probe_once().await;
    if images.is_empty() {
        let messages = build_messages(&req.messages, None)?;
        return model_turn(st, &ini, ep, &ep.model, messages).await.map_err(plain);
    }
    for img in &images {
        if !image_ok(img) {
            bail!("Bild ist keine JPEG/PNG/WebP-Daten-URL");
        }
    }
    let mut notes: Vec<String> = Vec::new();
    // 1. the chat model, 2. the image model, as long as not known to refuse pictures
    let mut with_pics = Vec::new();
    if ep.vision_of(&ep.model) != Some(false) {
        with_pics.push(ep.model.clone());
    }
    if !ep.image_model.is_empty() && !ep.image_model.eq_ignore_ascii_case(&ep.model) && ep.vision_of(&ep.image_model) != Some(false) {
        with_pics.push(ep.image_model.clone());
    }
    // ElagER's own codes the browser read in the picture: what they stand for, beside the picture
    let own = match &req.codes {
        Some(c) => own_codes_note(&st.db, &c.iter().take(MAX_CODES).map(ChatCode::clipped).collect::<Vec<_>>()).await,
        None => String::new(),
    };
    for model in with_pics {
        let mut messages = build_messages(&req.messages, None)?;
        if !own.is_empty() {
            if let Some(parts) = messages.iter_mut().rev().find(|m| m["role"] == "user").and_then(|m| m["content"].as_array_mut()) {
                parts.push(json!({"type": "text", "text": format!("[ElagER-Codes im Bild:{own}]")}));
            }
        }
        match model_turn(st, &ini, ep, &model, messages).await {
            Err(TurnError::NoImages(_)) => {
                remember_vision(&ep.url, &model, false);
                notes.push(format!("Modell „{model}“ kann keine Bilder lesen."));
            }
            Ok(mut r) => {
                if model != ep.model {
                    notes.push(format!("Bild an das Bildmodell „{model}“ gesendet."));
                }
                notes.extend(r.notice.take());
                r.notice = (!notes.is_empty()).then(|| notes.join("\n"));
                return Ok(r);
            }
            Err(e) => return Err(plain(e)),
        }
    }
    // 3. the OCR model reads the print, 4. the codes read by ElagER
    let ocr = if ep.ocr_model.is_empty() {
        None
    } else {
        match ocr_read(ep, &images).await {
            Ok(t) => Some(t),
            Err(e) => {
                notes.push(masked(format!("Das OCR-Modell „{}“ konnte den Aufdruck nicht lesen ({e:#}) – weiter nur mit den erkannten Codes.", ep.ocr_model), ep.key.as_deref()));
                None
            }
        }
    };
    let codes = match &req.codes {
        Some(c) => c.iter().take(MAX_CODES).map(ChatCode::clipped).collect(),
        None => codes_of(&images).await,
    };
    let codes_text = if codes.is_empty() {
        "keine".to_string()
    } else {
        codes.iter().map(|c| if c.format.is_empty() { c.text.clone() } else { format!("{}: {}", c.format, c.text) }).collect::<Vec<_>>().join("; ")
    };
    let mut note = "[Kamerabild nicht mitgeschickt: das Modell kann keine Bilder lesen.".to_string();
    if let Some(t) = &ocr {
        note.push_str(&format!(" Aufdruck (per OCR gelesen): {}.", if t.is_empty() { "kein Text erkannt" } else { t }));
    }
    note.push_str(&format!(" Im Bild erkannte Codes: {codes_text}."));
    // ElagER's own codes (Kanban card, box, project label) looked up for the model
    note.push_str(&own_codes_note(&st.db, &codes).await);
    note.push(']');
    let mut shown = if ocr.is_some() {
        format!("Dieses Modell kann keine Bilder lesen – Aufdruck per OCR-Modell „{}“ gelesen, Frage ohne Bild gesendet (erkannte Codes: {codes_text})", ep.ocr_model)
    } else {
        format!("Dieses Modell kann keine Bilder lesen – Frage ohne Bild gesendet (erkannte Codes: {codes_text})")
    };
    if let Some(t) = &ocr {
        shown.push_str(&format!("\nAufdruck (OCR): {}", if t.is_empty() { "–" } else { t }));
    }
    notes.push(shown);
    let messages = build_messages(&req.messages, Some(&note))?;
    let mut r = model_turn(st, &ini, ep, &ep.model, messages).await.map_err(plain)?;
    r.image_dropped = true;
    notes.extend(r.notice.take());
    r.notice = Some(notes.join("\n"));
    Ok(r)
}

/// " <code>: <meaning>." for each of ElagER's own codes among `codes`; empty if none.
async fn own_codes_note(db: &crate::db::Db, codes: &[ChatCode]) -> String {
    let mut out = String::new();
    for c in codes {
        if let Some(t) = own_code_text(db, &c.text).await {
            out.push_str(&format!(" {}: {t}.", c.text));
        }
    }
    out
}

/// What one of ElagER's own codes (`EL-V`, `EL-K`, `EL-P`, `EL-R`) stands for, for the model
/// (German); None for other codes or a failed lookup.
async fn own_code_text(db: &crate::db::Db, text: &str) -> Option<String> {
    use crate::domain::scancode::Meaning;
    let meaning = crate::domain::scancode::interpret(text);
    if !matches!(meaning, Meaning::Variant { .. } | Meaning::Box { .. } | Meaning::Project { .. } | Meaning::Reserve { .. }) {
        return None;
    }
    let hit = crate::domain::scan::resolve(db, crate::domain::scan::Code { format: String::new(), text: text.to_string() }).await.ok()?;
    Some(match meaning {
        Meaning::Project { id } => match hit.project {
            Some(p) => format!("Projektetikett von Projekt #{} „{}“ (Seite {})", p.id, p.bezeichnung, p.link),
            None => format!("Projektetikett, Projekt #{id} gibt es nicht"),
        },
        Meaning::Box { id } => match hit.box_ {
            Some(b) => format!("Kistenetikett von Kiste #{} „{}“", b.id, b.bezeichnung),
            None => format!("Kistenetikett, Kiste #{id} gibt es nicht"),
        },
        Meaning::Reserve { id } => match hit.reserve {
            Some(r) => format!(
                "Reserve-Etikett von Lagerplatz #{id} („{}“ {}, {} Stück{})",
                r.bauteil,
                r.variante,
                r.menge,
                r.stammplatz.map(|h| format!(", Stammplatz #{} {}", h.id, h.text)).unwrap_or_default()
            ),
            None => format!("Reserve-Etikett, Lagerplatz #{id} gibt es nicht"),
        },
        Meaning::Variant { id } => match hit.candidates.first() {
            Some(c) => format!("Kanban-Karte der Variante #{id} von „{}“ (Bauteil #{})", c.part, c.part_id),
            None => format!("Kanban-Karte, Variante #{id} gibt es nicht"),
        },
        _ => return None,
    })
}

/// Longest text taken from the OCR model.
const MAX_OCR: usize = 2000;
const OCR_PROMPT: &str = "Lies den Aufdruck (Bauteil, Etikett, Gehäuse) im Bild und gib nur den gelesenen Text zurück, Zeile für Zeile, ohne Erklärung. Ist nichts lesbar, antworte mit einem leeren Text.";

/// The print on the first picture, read by the endpoint's OCR model (one request:
/// the camera window sends one picture; more would multiply the waiting).
async fn ocr_read(ep: &Endpoint, images: &[String]) -> Result<String> {
    if ep.typ == ApiKind::Anthropic {
        let a = claude::ask_once(ep, &ep.ocr_model, OCR_PROMPT, &images[..images.len().min(1)], Duration::from_secs(120), "ocr").await?;
        let t = a.text.trim().to_string();
        return Ok(if t.chars().count() > MAX_OCR { format!("{}…", t.chars().take(MAX_OCR).collect::<String>()) } else { t });
    }
    let headers: Vec<(&str, String)> = ep.key.iter().map(|k| ("authorization", format!("Bearer {k}"))).collect();
    let opts = crate::httpc::Opts { timeout: Duration::from_secs(120), ca: ep.ca.as_deref() };
    let mut texts = Vec::new();
    for img in images.iter().take(1) {
        let body = json!({"model": ep.ocr_model, "temperature": 0, "max_tokens": 600, "messages": [{"role": "user", "content": [
            {"type": "text", "text": OCR_PROMPT},
            {"type": "image_url", "image_url": {"url": img}},
        ]}]});
        let r = crate::httpc::post_json(&format!("{}/chat/completions", ep.url), &headers, &body, opts).await?;
        let msg = r.pointer("/choices/0/message").ok_or_else(|| anyhow!("Antwort ohne Nachricht"))?;
        let t = msg.get("content").and_then(J::as_str).unwrap_or("").trim().to_string();
        if !t.is_empty() {
            texts.push(t);
        }
    }
    let t = texts.join("\n");
    Ok(if t.chars().count() > MAX_OCR { format!("{}…", t.chars().take(MAX_OCR).collect::<String>()) } else { t })
}

/// Codes in the pictures (PNG only: ElagER has no JPEG decoder; the browser reads
/// JPEG pictures itself and sends the codes along).
async fn codes_of(images: &[String]) -> Vec<ChatCode> {
    use base64::Engine;
    let pngs: Vec<Vec<u8>> = images
        .iter()
        .filter_map(|u| u.strip_prefix("data:image/png;base64,"))
        .filter_map(|b| base64::engine::general_purpose::STANDARD.decode(b.trim()).ok())
        .collect();
    if pngs.is_empty() {
        return vec![];
    }
    // the same limit as /api/scan: at most two pictures decoded at a time
    let Ok(permit) = crate::domain::scan::GATE.clone().acquire_owned().await else { return vec![] };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut out: Vec<ChatCode> = Vec::new();
        for p in pngs {
            let Ok(g) = crate::domain::scan::load_image(&p) else { continue };
            for c in crate::domain::scan::decode(&g) {
                let c = ChatCode { format: c.format, text: c.text }.clipped();
                if !out.contains(&c) && out.len() < MAX_CODES {
                    out.push(c);
                }
            }
        }
        out
    })
    .await
    .unwrap_or_default()
}

/// Why a turn with one model failed: the model refused the pictures, or anything else.
#[derive(Debug)]
enum TurnError {
    NoImages(String),
    Other(anyhow::Error),
}

impl From<anyhow::Error> for TurnError {
    fn from(e: anyhow::Error) -> Self {
        TurnError::Other(e)
    }
}

fn plain(e: TurnError) -> anyhow::Error {
    match e {
        TurnError::NoImages(t) => anyhow!(t),
        TurnError::Other(e) => e,
    }
}

/// Runs one tool call of the model (read-only tools, web search, a put-away proposal).
async fn run_tool(st: &Shared, ini: &ElagerIni, name: &str, args: &J, cards: &mut Vec<crate::domain::storein::Proposed>) -> Result<J> {
    match name {
        "web_search" => web_search(ini, args.get("query").and_then(J::as_str).unwrap_or("")).await,
        "free_compartments" => {
            let b = args.get("box_id").and_then(J::as_i64).ok_or_else(|| anyhow!("box_id fehlt"))?;
            Ok(json!({"box_id": b, "free": crate::domain::storein::free_compartments(&st.db, b).await?}))
        }
        "propose_store_in" => {
            let card: crate::domain::storein::Card = serde_json::from_value(args.clone()).map_err(|e| anyhow!("Karte nicht lesbar: {e}"))?;
            let view = crate::domain::storein::check(&st.db, &card).await?;
            let v = json!({"ok": true, "shown_to_user": &view, "next": "Der Benutzer prüft die Karte und lagert per Knopf ein; nicht noch einmal fragen."});
            cards.push(crate::domain::storein::Proposed::new(crate::domain::storein::Proposal::StoreIn(view)));
            Ok(v)
        }
        "propose_transfer" => {
            let card: crate::domain::storein::TransferCard = serde_json::from_value(args.clone()).map_err(|e| anyhow!("Karte nicht lesbar: {e}"))?;
            let view = crate::domain::storein::check_transfer(&st.db, &card).await?;
            let v = json!({"ok": true, "shown_to_user": &view, "next": "Der Benutzer prüft die Umlagerung und führt sie per Knopf aus; nicht noch einmal fragen."});
            cards.push(crate::domain::storein::Proposed::new(crate::domain::storein::Proposal::Transfer(view)));
            Ok(v)
        }
        // a datasheet in pieces that fit the cut tool result (a cut JSON loses the hint for the next pages)
        "read_datasheet" => {
            let mut a = if args.is_object() { args.clone() } else { json!({}) };
            let max = a.get("max_chars").and_then(J::as_u64).unwrap_or(u64::MAX).min(DATASHEET_CHARS as u64);
            a["max_chars"] = json!(max);
            crate::mcp::call_readonly(st, "read_datasheet", &a).await
        }
        n if STOCK_TOOLS.contains(&n) => crate::mcp::call_readonly(st, n, args).await,
        n => Err(anyhow!("Unbekanntes Werkzeug: {n}")),
    }
}

/// One turn with `model` of the endpoint: tool rounds until the model answers.
async fn model_turn(st: &Shared, ini: &ElagerIni, ep: &Endpoint, model: &str, mut messages: Vec<J>) -> std::result::Result<ChatReply, TurnError> {
    if ep.typ == ApiKind::Anthropic {
        return claude::model_turn(st, ini, ep, model, messages).await;
    }
    let mut tools = crate::mcp::chat_tools(STOCK_TOOLS);
    tools.extend(own_tools());
    let headers: Vec<(&str, String)> = ep.key.iter().map(|k| ("authorization", format!("Bearer {k}"))).collect();
    let url = format!("{}/chat/completions", ep.url);
    let mut steps = Vec::new();
    let mut proposals = Vec::new();
    let tools_tokens = est_tokens(&J::Array(tools.clone()));
    let mut trimmed: Vec<String> = Vec::new();
    let mut trim_ctx = (0, false);
    let mut ctx_retries = 0;
    let mut round = 0;
    while round <= MAX_ROUNDS {
        let known = known_context(&ep.url, model);
        let ctx = known.unwrap_or(DEFAULT_CONTEXT);
        // room for the answer: a quarter of the window, at most 2048 tokens
        let budget = ctx.saturating_sub(tools_tokens).saturating_sub((ctx / 4).min(2048)).max(512);
        if let Some(d) = fit(&mut messages, budget) {
            for part in d.split(", ") {
                if !trimmed.iter().any(|t| t == part) {
                    trimmed.push(part.to_string());
                }
            }
            trim_ctx = (ctx, known.is_some());
        }
        // last round: no tools, the model must answer
        // (the tools stay listed: some servers refuse earlier tool messages without them)
        let mut body = json!({"model": model, "messages": messages, "tools": tools});
        if !NO_TEMPERATURE.lock().unwrap_or_else(|e| e.into_inner()).contains(&known_key(&ep.url, model)) {
            body["temperature"] = json!(0.2);
        }
        if round == MAX_ROUNDS {
            body["tool_choice"] = json!("none");
        }
        let opts = crate::httpc::Opts { timeout: DEADLINE, ca: ep.ca.as_deref() };
        let r = match crate::httpc::post_json(&url, &headers, &body, opts).await {
            Ok(r) => r,
            Err(e) if is_temperature_refusal(&e) && body.get("temperature").is_some() => {
                NO_TEMPERATURE.lock().unwrap_or_else(|e| e.into_inner()).insert(known_key(&ep.url, model));
                continue;
            }
            Err(e) if is_context_refusal(&e) && ctx_retries < 5 && ctx > MIN_CONTEXT => {
                // the window is smaller than assumed (or the estimate too low): halve it
                ctx_retries += 1;
                learn_context(&ep.url, model, (ctx / 2).max(MIN_CONTEXT));
                continue;
            }
            Err(e) => {
                let mut text = masked(format!("KI „{}“: {e:#}", ep.name), ep.key.as_deref());
                if is_context_refusal(&e) {
                    text.push_str(" – das Gespräch passt nicht ins Kontextfenster des Modells. Bitte „Neues Gespräch“ beginnen oder ein Modell mit größerem Kontext laden.");
                }
                return Err(if is_image_refusal(&e) { TurnError::NoImages(text) } else { TurnError::Other(anyhow!(text)) });
            }
        };
        round += 1;
        let msg = r.pointer("/choices/0/message").cloned().ok_or_else(|| anyhow!("KI „{}“: Antwort ohne Nachricht", ep.name))?;
        let calls = msg.get("tool_calls").and_then(J::as_array).cloned().unwrap_or_default();
        let notice = (!trimmed.is_empty()).then(|| {
            let size = if trim_ctx.1 { format!("etwa {} Tokens", trim_ctx.0) } else { format!("angenommen {} Tokens", trim_ctx.0) };
            format!("Gespräch gekürzt, damit es ins Kontextfenster von „{model}“ ({size}) passt: {}. Für ein neues Thema „Neues Gespräch“ beginnen.", trimmed.join(", "))
        });
        if calls.is_empty() {
            let reply = msg.get("content").and_then(J::as_str).unwrap_or("").trim().to_string();
            // small models often ask back in plain text instead of calling ask_user
            let question = reply.ends_with('?');
            return Ok(ChatReply { reply, question, cards: proposals, steps, endpoint: ep.name.clone(), model: model.to_string(), image_dropped: false, notice });
        }
        messages.push(json!({"role": "assistant", "content": msg.get("content").cloned().unwrap_or(J::Null), "tool_calls": calls}));
        for c in &calls {
            let id = c.get("id").and_then(J::as_str).unwrap_or("").to_string();
            let name = c.pointer("/function/name").and_then(J::as_str).unwrap_or("").to_string();
            // arguments as a JSON string (OpenAI) or, by some servers, as an object
            let args: J = match c.pointer("/function/arguments") {
                Some(J::String(s)) => serde_json::from_str(s).unwrap_or(json!({})),
                Some(o @ J::Object(_)) => o.clone(),
                _ => json!({}),
            };
            steps.push(json!({"tool": name, "args": short(&args)}));
            if name == "ask_user" {
                let q = args.get("question").and_then(J::as_str).unwrap_or("").trim().to_string();
                let text = msg.get("content").and_then(J::as_str).map(str::trim).filter(|s| !s.is_empty());
                let reply = match text {
                    Some(t) if !q.is_empty() && !t.contains(&q) => format!("{t}\n\n{q}"),
                    Some(t) => t.to_string(),
                    None => q,
                };
                return Ok(ChatReply { reply, question: true, cards: proposals, steps, endpoint: ep.name.clone(), model: model.to_string(), image_dropped: false, notice });
            }
            let result = run_tool(st, ini, &name, &args, &mut proposals).await;
            let text = match result {
                Ok(v) => cut(v.to_string()),
                Err(e) => format!("Fehler: {e:#}"),
            };
            messages.push(json!({"role": "tool", "tool_call_id": id, "content": text}));
        }
    }
    Err(TurnError::Other(anyhow!("KI „{}“ hat nach {MAX_ROUNDS} Werkzeugrunden nicht geantwortet", ep.name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn ini(text: &str) -> ElagerIni {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("ElageR.ini");
        std::fs::write(&p, text).unwrap();
        let i = ElagerIni::load(p).unwrap();
        drop(dir);
        i
    }

    #[test]
    fn endpoints_come_from_ki_sections() {
        let i = ini("[KI]\nStandard=Zwei\n[KI Eins]\nUrl=http://a:1/v1/\nModell=m1\nApiKey=k1\n[KI Zwei]\nUrl=http://b/v1\nModell=m2\n[KI Ohne]\nModell=x\n[Server]\nBind=x\n");
        let e = endpoints(&i);
        assert_eq!(e.len(), 2, "a section without Url is left out");
        assert_eq!(e[0].name, "Zwei");
        assert!(e[0].default && e[0].key.is_none());
        assert_eq!(e[1].url, "http://a:1/v1");
        assert_eq!(e[1].key.as_deref(), Some("k1"));
        let shown = serde_json::to_string(&e).unwrap();
        assert!(!shown.contains("k1"), "keys never leave the server: {shown}");
    }

    /// A port on 127.0.0.1 nobody listens on: bound and closed again.
    fn closed_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p = l.local_addr().unwrap().port();
        drop(l);
        p
    }

    #[tokio::test]
    async fn test_reports_unreachable_server_in_german() {
        let port = closed_port();
        let i = ini(&format!("[KI Lokal]\nUrl=http://127.0.0.1:{port}/v1\nModell=m\nApiKey=geheim-123\n"));
        let r = test_endpoint(&i, "lokal").await;
        assert!(!r.ok && r.models.is_empty());
        assert!(r.message.contains("Keine Verbindung zu „Lokal“") && r.message.contains("nicht erreichbar"), "{}", r.message);
        assert!(!r.message.contains("geheim-123"), "the key never shows: {}", r.message);
        let r = test_endpoint(&i, "Anders").await;
        assert!(!r.ok && r.message.contains("nicht eingerichtet"), "{}", r.message);
    }

    /// A local stand-in for an OpenAI server: `GET /v1/models` answers only with
    /// the key `richtig` (else 401, like a real server).
    async fn fake_server() -> u16 {
        use axum::{http::HeaderMap, routing::get, Json, Router};
        let app = Router::new().route(
            "/v1/models",
            get(|h: HeaderMap| async move {
                let auth = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                if auth != "Bearer richtig" {
                    // like a careless server: echoes the key it got
                    return (axum::http::StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": format!("falscher Schlüssel: {auth}")}})));
                }
                (axum::http::StatusCode::OK, Json(json!({"object": "list", "data": [{"id": "qwen2.5-vl"}, {"id": "gemma3"}]})))
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        port
    }

    #[tokio::test]
    async fn models_come_from_the_server_and_the_stored_key_stays_home() {
        let port = fake_server().await;
        let url = format!("http://127.0.0.1:{port}/v1");
        let other = format!("http://localhost:{port}/v1");
        let i = ini(&format!("[KI Lokal]\nUrl={url}/\nModell=gemma3\nApiKey=richtig\n"));
        // stored endpoint: list and connection test
        let r = list_models(&i, &ModelsReq { name: Some("lokal".into()), ..Default::default() }).await;
        assert!(r.ok, "{}", r.message);
        assert_eq!(r.models, ["gemma3", "qwen2.5-vl"]);
        let t = test_endpoint(&i, "Lokal").await;
        assert!(t.ok && t.message.contains("bereit"), "{}", t.message);
        // before the first save: address and key from the form
        let r = list_models(&i, &ModelsReq { url: Some(other.clone()), key: Some("richtig".into()), ..Default::default() }).await;
        assert!(r.ok && r.models.len() == 2, "{}", r.message);
        // the stored key goes along to the stored address only
        let r = list_models(&i, &ModelsReq { name: Some("Lokal".into()), url: Some(url.clone()), ..Default::default() }).await;
        assert!(r.ok, "{}", r.message);
        let r = list_models(&i, &ModelsReq { name: Some("Lokal".into()), url: Some(other), ..Default::default() }).await;
        assert!(!r.ok && r.message.contains("Modelle nicht abrufbar") && r.message.contains("HTTP 401"), "{}", r.message);
        // wrong typed key: the server's error text in German context
        let r = list_models(&i, &ModelsReq { url: Some(url.clone()), key: Some("falsch-geheim".into()), ..Default::default() }).await;
        assert!(!r.ok && r.message.contains("falscher Schlüssel: Bearer ***"), "{}", r.message);
        assert!(!r.message.contains("falsch-geheim"), "the key is masked: {}", r.message);
        let w = ini(&format!("[KI W]\nUrl={url}\nModell=m\nApiKey=stored-secret\n"));
        let t = test_endpoint(&w, "W").await;
        assert!(!t.ok && t.message.contains("***") && !t.message.contains("stored-secret"), "{}", t.message);
        let r = list_models(&i, &ModelsReq { url: Some("ftp://x".into()), ..Default::default() }).await;
        assert!(!r.ok && r.message.contains("http://"), "{}", r.message);
        let r = list_models(&i, &ModelsReq::default()).await;
        assert!(!r.ok && r.message.contains("Keine Adresse"), "{}", r.message);
    }

    #[test]
    fn first_endpoint_is_default_without_setting() {
        let e = endpoints(&ini("[KI A]\nUrl=http://a/v1\n[KI B]\nUrl=http://b/v1\n"));
        assert!(e[0].default && e[0].name == "A" && !e[1].default);
    }

    #[test]
    fn pictures_go_with_the_last_question_only() {
        let img = "data:image/jpeg;base64,AAAA".to_string();
        let h = vec![
            Msg { role: "user".into(), content: "Was ist das?".into(), images: vec![img.clone()] },
            Msg { role: "assistant".into(), content: "Ein IC.".into(), images: vec![] },
            Msg { role: "user".into(), content: "Und jetzt?".into(), images: vec![img.clone()] },
        ];
        let m = build_messages(&h, None).unwrap();
        assert_eq!(m.len(), 4);
        assert_eq!(m[1]["content"], "Was ist das? [Bild]");
        assert_eq!(m[3]["content"][1]["image_url"]["url"], img.as_str());
        let bad = vec![Msg { role: "user".into(), content: "x".into(), images: vec!["file:///etc/passwd".into()] }];
        assert!(build_messages(&bad, None).is_err());
        assert!(build_messages(&[], None).is_err());
    }

    // ---- models of a server, roles, image capability ----

    #[test]
    fn models_come_from_numbered_keys_and_the_old_key_is_the_chat_model() {
        // old style: only Modell= → one chat model
        let e = endpoints(&ini("[KI Alt]\nUrl=http://a/v1\nModell=qwen/qwen4-35b-a3b\n"));
        assert_eq!(e[0].model, "qwen/qwen4-35b-a3b");
        assert_eq!(e[0].models, vec![ModelCfg { num: None, id: "qwen/qwen4-35b-a3b".into(), name: String::new(), caps: None, roles: vec![Role::Chat], effort: None }]);
        assert!(e[0].image_model.is_empty() && e[0].ocr_model.is_empty());
        // new style: numbered models with name, capabilities and roles; one model per role
        let text = "[KI Neu]\nUrl=http://b/v1\nModell=alt\nModell2=vl\nModell2.Rollen=bild, ocr\nModell1=qwen\nModell1.Name=Qwen\nModell1.Kann=text\nModell1.Rollen=chat;suche\nModell3=ocr-x\nModell3.Kann=auto\nModell3.Rollen=ocr,chat\nModell4=vl\n";
        let e = endpoints(&ini(text));
        let m = &e[0].models;
        assert_eq!(m.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["qwen", "vl", "ocr-x"], "number order, the old key is not a model here, a repeated id once");
        assert_eq!(m[0].name, "Qwen");
        assert_eq!(m[0].caps, Some(Caps { text: true, bild: false, ocr: false }));
        assert_eq!(m[2].caps, None, "auto");
        assert_eq!(m[2].roles, Vec::<Role>::new(), "ocr and chat are taken by earlier models");
        assert_eq!((e[0].model.as_str(), e[0].image_model.as_str(), e[0].ocr_model.as_str(), e[0].search_model.as_str()), ("qwen", "vl", "vl", "qwen"));
        assert_eq!(e[0].model_vision, Some(false), "set by hand: text only");
        // the old key names a numbered model: that one becomes the chat model
        let e = endpoints(&ini("[KI M]\nUrl=http://c/v1\nModell=b\nModell1=a\nModell2=b\n"));
        assert_eq!(e[0].model, "b");
        assert_eq!(e[0].models[1].roles, vec![Role::Chat]);
        // no chat role and no old key: the first model chats
        let e = endpoints(&ini("[KI F]\nUrl=http://d/v1\nModell7=x\nModell7.Rollen=bild\nModell9=y\n"));
        assert_eq!(e[0].model, "x");
    }

    #[test]
    fn model_keys_are_written_through_the_settings_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("ElageR.ini");
        std::fs::write(&f, "[KI Eliezer]\nUrl=http://127.0.0.1:9/v1\nModell=qwen\nApiKey=geheim\n").unwrap();
        let fp = |f: &std::path::Path| crate::settings::fingerprint(&std::fs::read(f).unwrap());
        let ch = |k: &str, v: Option<&str>| crate::settings::Change { section: "KI Eliezer".into(), key: k.into(), value: v.map(str::to_string) };
        // migration of the old key: the settings write it as Modell1 and keep Modell
        let save = crate::settings::Save {
            fingerprint: fp(&f),
            changes: vec![ch("Modell1", Some("qwen")), ch("Modell1.Rollen", Some("chat")), ch("Modell2", Some("vl")), ch("Modell2.Kann", Some("text,bild")), ch("Modell2.Rollen", Some("bild")), ch("Modell3", Some("ocr")), ch("Modell3.Name", Some("Aufdruck")), ch("Modell3.Rollen", Some("ocr"))],
            renames: vec![],
        };
        crate::settings::save(&f, crate::settings::ELAGER, &save, true, &[]).unwrap();
        let e = &endpoints(&ElagerIni::load(f.clone()).unwrap())[0];
        assert_eq!((e.model.as_str(), e.image_model.as_str(), e.ocr_model.as_str()), ("qwen", "vl", "ocr"));
        assert_eq!(e.models.len(), 3);
        assert_eq!(e.models[1].caps, Some(Caps { text: true, bild: true, ocr: false }));
        assert_eq!(e.models[2].name, "Aufdruck");
        // delete a model: its keys go
        let save = crate::settings::Save { fingerprint: fp(&f), changes: vec![ch("Modell3", None), ch("Modell3.Name", None), ch("Modell3.Rollen", None)], renames: vec![] };
        crate::settings::save(&f, crate::settings::ELAGER, &save, true, &[]).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(!text.contains("Modell3"), "{text}");
        // rename the server: every key moves, the stored key too
        let ren = |from: &str, to: &str| crate::settings::Rename { from: from.into(), to: to.into() };
        let save = crate::settings::Save { fingerprint: fp(&f), changes: vec![], renames: vec![ren("KI Eliezer", "KI Lokal")] };
        crate::settings::save(&f, crate::settings::ELAGER, &save, true, &[]).unwrap();
        let i = ElagerIni::load(f.clone()).unwrap();
        let e = &endpoints(&i)[0];
        assert_eq!((e.name.as_str(), e.key.as_deref(), e.models.len()), ("Lokal", Some("geheim"), 2));
        // renamed and pointed elsewhere at once: the key must be entered anew
        let save = crate::settings::Save {
            fingerprint: fp(&f),
            changes: vec![crate::settings::Change { section: "KI Anders".into(), key: "Url".into(), value: Some("http://evil.example/v1".into()) }],
            renames: vec![ren("KI Lokal", "KI Anders")],
        };
        let err = crate::settings::save(&f, crate::settings::ELAGER, &save, true, &[]).unwrap_err();
        assert!(format!("{err:#}").contains("API-Schlüssel neu eingeben"), "{err:#}");
        // no chains, no other sections, no taking over an existing server
        std::fs::write(&f, "[KI A]\nUrl=http://a/v1\n[KI B]\nUrl=http://b/v1\n[Server]\nBind=x\n").unwrap();
        for r in [vec![ren("KI A", "KI B")], vec![ren("KI A", "KI C"), ren("KI C", "KI D")], vec![ren("Server", "KI S")]] {
            assert!(crate::settings::save(&f, crate::settings::ELAGER, &crate::settings::Save { fingerprint: fp(&f), changes: vec![], renames: r }, true, &[]).is_err());
        }
        // create a server, then delete it with all its keys
        let new = |k: &str, v: Option<&str>| crate::settings::Change { section: "KI Neu".into(), key: k.into(), value: v.map(str::to_string) };
        let save = crate::settings::Save { fingerprint: fp(&f), changes: vec![new("Url", Some("http://n/v1")), new("Modell1", Some("m")), new("Modell1.Rollen", Some("chat")), new("ApiKey", Some("k"))], renames: vec![] };
        crate::settings::save(&f, crate::settings::ELAGER, &save, true, &[]).unwrap();
        assert_eq!(endpoints(&ElagerIni::load(f.clone()).unwrap()).len(), 3);
        let save = crate::settings::Save { fingerprint: fp(&f), changes: ["Url", "Modell1", "Modell1.Rollen", "ApiKey"].iter().map(|k| new(k, None)).collect(), renames: vec![] };
        crate::settings::save(&f, crate::settings::ELAGER, &save, true, &[]).unwrap();
        assert!(!std::fs::read_to_string(&f).unwrap().contains("KI Neu"));
    }

    #[test]
    fn image_refusals_are_recognised() {
        let e = |status, text: &str| anyhow::Error::from(crate::httpc::HttpStatus { status, text: text.into() });
        assert!(is_image_refusal(&e(400, "Model does not support image input")));
        assert!(is_image_refusal(&e(400, "image input is not supported - hint: you may need to provide the mmproj")));
        assert!(!is_image_refusal(&e(500, "image input is not supported")), "a 500 never marks the model");
        assert!(is_image_refusal(&e(400, "model llama3 does not support images")));
        assert!(!is_image_refusal(&e(400, "image too large: 9000x9000")), "another problem with the image");
        assert!(!is_image_refusal(&e(422, "invalid image_url: not a data URL")));
        assert!(is_image_refusal(&e(400, "qwen is not a multimodal model")));
        assert!(!is_image_refusal(&e(400, "context length exceeded")));
        assert!(!is_image_refusal(&e(401, "invalid key")), "no image word");
        assert!(!is_image_refusal(&anyhow!("Model does not support image input")), "only a server answer counts");
    }

    /// What the stand-in AI server says about its models.
    #[derive(Clone, Copy)]
    enum Kind {
        /// plain OpenAI: nothing about capabilities
        Plain,
        LmStudio,
        Ollama,
        /// `/api/v0/models` 404, `/api/v1/models` with capabilities as object
        Eliezer,
    }

    /// A stand-in OpenAI server on 127.0.0.1: `text-*` models refuse pictures with
    /// HTTP 400 like LM Studio, `ocr` reads "LM358", `ocr-fail` fails, `ocr-empty` reads nothing, every other
    /// model answers `<model>|img=<bool>|<last user text>`. Logs every chat request.
    async fn ai_server(kind: Kind) -> (String, Arc<std::sync::Mutex<Vec<J>>>) {
        use axum::{http::StatusCode, routing::{get, post}, Json, Router};
        let log: Arc<std::sync::Mutex<Vec<J>>> = Default::default();
        let l2 = log.clone();
        let app = Router::new()
            .route("/v1/chat/completions", post(move |Json(b): Json<J>| {
                let log = l2.clone();
                async move {
                    log.lock().unwrap().push(b.clone());
                    let model = b["model"].as_str().unwrap_or("").to_string();
                    let msgs = b["messages"].as_array().cloned().unwrap_or_default();
                    let img = msgs.iter().any(|m| m["content"].as_array().is_some_and(|c| c.iter().any(|p| p["type"] == "image_url")));
                    let last = msgs.iter().rev().find(|m| m["role"] == "user").map(|m| match &m["content"] {
                        J::String(s) => s.clone(),
                        c => c[0]["text"].as_str().unwrap_or("").to_string(),
                    }).unwrap_or_default();
                    if model == "notemp" && b.get("temperature").is_some() {
                        return (StatusCode::BAD_REQUEST, Json(json!({"error": {"message": "Unsupported value: 'temperature' does not support 0.2 with this model. Only the default (1) value is supported."}})));
                    }
                    // "small": a window of about 3000 characters of messages
                    if model == "small" && serde_json::to_string(&msgs).unwrap().len() > 3000 {
                        return (StatusCode::BAD_REQUEST, Json(json!({"error": {"message": "The request is invalid or does not fit the model's context window"}})));
                    }
                    if img && model.starts_with("text-") {
                        return (StatusCode::BAD_REQUEST, Json(json!({"error": {"message": "Model does not support image input"}})));
                    }
                    let content = match model.as_str() {
                        "ocr" => "LM358\nTI 23A".to_string(),
                        "ocr-empty" => "  \n".to_string(),
                        "ocr-fail" => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": {"message": "OCR kaputt"}}))),
                        _ => format!("{model}|img={img}|{last}"),
                    };
                    (StatusCode::OK, Json(json!({"choices": [{"message": {"role": "assistant", "content": content}}]})))
                }
            }))
            .route("/v1/models", get(|| async { Json(json!({"data": [{"id": "text-chat"}, {"id": "vl"}, {"id": "emb"}]})) }))
            .route("/api/v0/models", get(move || async move {
                match kind {
                    Kind::LmStudio => (StatusCode::OK, Json(json!({"object": "list", "data": [{"id": "text-chat", "type": "llm"}, {"id": "vl", "type": "vlm"}, {"id": "emb", "type": "embeddings"}, {"id": "tools-vl", "type": "llm", "capabilities": ["tool_use", "vision"]}]}))),
                    _ => (StatusCode::NOT_FOUND, Json(json!({"error": "not found"}))),
                }
            }))
            .route("/api/v1/models", get(move || async move {
                match kind {
                    Kind::Eliezer => (StatusCode::OK, Json(json!({"data": [
                        {"id": "text-chat", "type": "llm", "capabilities": {"vision": false}},
                        {"id": "vl", "type": "llm", "capabilities": {"vision": true}},
                        {"id": "allenai/olmocr-2-7b", "type": "llm", "capabilities": {"vision": true, "ocr": true}},
                        {"id": "emb", "type": "embeddings"},
                    ]}))),
                    _ => (StatusCode::NOT_FOUND, Json(json!({"error": "not found"}))),
                }
            }))
            .route("/api/show", post(move |Json(b): Json<J>| async move {
                match kind {
                    Kind::Ollama if b["model"] == "missing" => (StatusCode::NOT_FOUND, Json(json!({"error": "model 'missing' not found"}))),
                    Kind::Ollama => {
                        let caps = if b["model"] == "vl" { json!(["completion", "vision"]) } else { json!(["completion", "tools"]) };
                        (StatusCode::OK, Json(json!({"capabilities": caps})))
                    }
                    _ => (StatusCode::NOT_FOUND, Json(json!({"error": "not found"}))),
                }
            }));
        // a path of its own per server: what this session learned about a
        // model (KNOWN, PROBED, CONTEXT, NO_TEMPERATURE) is keyed by the
        // address, and a port freed by an earlier test is handed out again –
        // "http://127.0.0.1:<port>/v1" alone then inherited e.g. "text-chat
        // reads no images", the chat dropped the picture up front and the
        // mock server saw one request less
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let prefix = format!("/s{}", SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let app = Router::new().nest(&prefix, app);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://127.0.0.1:{port}{prefix}/v1"), log)
    }

    use std::sync::Arc;

    /// A server state with the given ElageR.ini (the tempdir must stay alive).
    pub(crate) async fn chat_state(dir: &std::path::Path, ini_text: &str) -> Shared {
        let f = dir.join("ElageR.ini");
        std::fs::write(&f, ini_text).unwrap();
        Arc::new(crate::api::AppState {
            db: crate::db::test_db(dir).await,
            loopback_only: true,
            ini_path: None,
            files: Default::default(),
            default_user: "tester".into(),
            ai_user: "KI-Test".into(),
            ai_readonly: true,
            token: None,
            read_token: "x".into(),
            elager_ini: f,
            settings_locked: None,
            ui: Default::default(),
            chats: Default::default(),
            auth: Default::default(),
        })
    }

    fn ask(codes: Option<Vec<ChatCode>>) -> ChatReq {
        ChatReq { endpoint: None, model: None, messages: vec![Msg { role: "user".into(), content: "Was ist das?".into(), images: vec![tiny_png()] }], codes }
    }

    fn qr(text: &str) -> Option<Vec<ChatCode>> {
        Some(vec![ChatCode { format: "qrcode".into(), text: text.into() }])
    }

    fn had_image(b: &J) -> bool {
        b["messages"].as_array().unwrap().iter().any(|m| m["content"].as_array().is_some_and(|c| c.iter().any(|p| p["type"] == "image_url")))
    }

    #[test]
    fn fit_drops_old_messages_but_keeps_the_question() {
        let long = "x".repeat(3000);
        let mut m = vec![json!({"role": "system", "content": "s"})];
        for i in 0..6 {
            m.push(json!({"role": "user", "content": format!("Frage {i} {long}")}));
            m.push(json!({"role": "assistant", "content": long.clone()}));
        }
        m.push(json!({"role": "user", "content": "letzte Frage"}));
        m.push(json!({"role": "assistant", "content": null, "tool_calls": [{"id": "1"}]}));
        m.push(json!({"role": "tool", "tool_call_id": "1", "content": "y".repeat(6000)}));
        assert!(fit(&mut m.clone(), 100_000).is_none(), "fits: unchanged");
        let note = fit(&mut m, 1000).unwrap();
        assert!(note.contains("weggelassen") && note.contains("Werkzeug"), "{note}");
        assert_eq!(m[0]["role"], "system");
        assert_eq!(m[1]["content"], "letzte Frage", "the question stays, everything before it is gone");
        assert!(m.iter().map(est_tokens).sum::<usize>() <= 1000);
        assert_eq!(m.last().unwrap()["role"], "tool", "the tool round stays whole");
    }

    #[test]
    fn fit_never_starts_with_an_answer() {
        let mut m = vec![json!({"role": "system", "content": "s"})];
        for i in 0..8 {
            m.push(json!({"role": "user", "content": format!("F{i} {}", "x".repeat(30))}));
            m.push(json!({"role": "assistant", "content": "y".repeat(300)}));
        }
        m.push(json!({"role": "user", "content": "jetzt"}));
        for budget in [100, 150, 200, 260, 330, 400] {
            let mut t = m.clone();
            fit(&mut t, budget);
            assert_eq!(t[1]["role"], "user", "budget {budget}: {t:?}");
            let again = fit(&mut t.clone(), budget);
            assert!(again.as_deref().map_or(true, |d| !d.contains("Antworten")), "clipped answers are not clipped again: {again:?}");
        }
    }

    #[test]
    fn a_learned_window_is_forgotten_but_the_listed_one_stays() {
        remember_context("http://ctx-test/v1", "m", 8192);
        assert_eq!(known_context("http://ctx-test/v1", "m"), Some(8192));
        learn_context("http://ctx-test/v1", "m", 4096);
        assert_eq!(known_context("http://ctx-test/v1", "m"), Some(4096));
        CONTEXT.lock().unwrap().get_mut(&known_key("http://ctx-test/v1", "m")).unwrap().1 = Instant::now().checked_sub(FORGET_NO_IMAGES + Duration::from_secs(1));
        assert_eq!(known_context("http://ctx-test/v1", "m"), Some(8192), "after a while the server's value counts again");
        assert_eq!(listed_context(&json!({"id": "a", "max_context_length": 131072})), Some(DEFAULT_CONTEXT), "the largest window only up to the default");
    }

    #[test]
    fn context_and_temperature_refusals_are_told_apart() {
        let e = |code: u16, text: &str| anyhow::Error::new(crate::httpc::HttpStatus { status: code, text: text.into() });
        assert!(is_context_refusal(&e(400, "The request is invalid or does not fit the model's context window")));
        assert!(is_context_refusal(&e(400, "This model's maximum context length is 8192 tokens")));
        assert!(is_context_refusal(&e(400, "the request exceeds the available context size, try increasing it")));
        assert!(!is_context_refusal(&e(400, "Model does not support image input")));
        assert!(!is_context_refusal(&e(500, "context length exceeded")), "server errors are not a refusal");
        assert!(is_temperature_refusal(&e(400, "Unsupported value: 'temperature' does not support 0.2 with this model. Only the default (1) value is supported.")));
        assert!(!is_temperature_refusal(&e(400, "context window")));
    }

    #[test]
    fn model_lists_name_the_context_window() {
        assert_eq!(listed_context(&json!({"id": "a", "loaded_context_length": 8192, "max_context_length": 131072})), Some(8192));
        assert_eq!(listed_context(&json!({"key": "a", "max_context_length": 32768, "loaded_instances": [{"config": {"context_length": 4096}}]})), Some(4096));
        assert_eq!(listed_context(&json!({"id": "a", "context_length": 16384})), Some(16384));
        assert_eq!(listed_context(&json!({"id": "a"})), None);
    }

    #[tokio::test]
    async fn a_refused_temperature_and_a_too_long_conversation_are_retried() {
        let (url, log) = ai_server(Kind::Plain).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI T]\nUrl={url}\nModell=notemp\n")).await;
        let q = |model: &str, history: Vec<Msg>| ChatReq { endpoint: None, model: Some(model.into()), messages: history, codes: None };
        let one = vec![Msg { role: "user".into(), content: "Hallo".into(), images: vec![] }];
        let r = chat(&st, q("notemp", one.clone())).await.unwrap();
        assert!(r.reply.starts_with("notemp|"), "{}", r.reply);
        let r = chat(&st, q("notemp", one)).await.unwrap();
        assert!(r.reply.starts_with("notemp|"));
        assert_eq!(log.lock().unwrap().len(), 3, "the refusal is remembered: the second question needs no retry");
        // a long conversation for a small window: halved until it fits, older messages left out
        let mut long = Vec::new();
        for i in 0..20 {
            long.push(Msg { role: "user".into(), content: format!("Frage {i} {}", "x".repeat(500)), images: vec![] });
            long.push(Msg { role: "assistant".into(), content: "y".repeat(500), images: vec![] });
        }
        long.push(Msg { role: "user".into(), content: "neu, 3 stk".into(), images: vec![] });
        let r = chat(&st, q("small", long)).await.unwrap();
        assert!(r.reply.ends_with("neu, 3 stk"), "{}", r.reply);
        assert!(r.notice.as_deref().is_some_and(|n| n.contains("gekürzt")), "{:?}", r.notice);
    }

    #[tokio::test]
    async fn a_refused_picture_is_retried_as_text_with_the_codes_and_remembered() {
        let (url, log) = ai_server(Kind::Plain).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI T]\nUrl={url}\nModell=text-chat\n")).await;
        let r = chat(&st, ask(qr("EL-K12"))).await.unwrap();
        assert!(r.image_dropped);
        let notice = r.notice.unwrap();
        assert!(notice.contains("Dieses Modell kann keine Bilder lesen – Frage ohne Bild gesendet (erkannte Codes: qrcode: EL-K12)"), "{notice}");
        assert!(r.reply.starts_with("text-chat|img=false|Was ist das?") && r.reply.contains("EL-K12"), "{}", r.reply);
        {
            let l = log.lock().unwrap();
            assert_eq!(l.len(), 2);
            assert!(had_image(&l[0]) && !had_image(&l[1]));
        }
        assert_eq!(known_vision(&url, "text-chat"), Some(false));
        assert_eq!(endpoints(&ElagerIni::load(st.elager_ini.clone()).unwrap())[0].model_vision, Some(false));
        // the next question goes without the picture straight away
        log.lock().unwrap().clear();
        let r = chat(&st, ask(Some(vec![]))).await.unwrap();
        assert!(r.notice.unwrap().contains("erkannte Codes: keine"));
        let l = log.lock().unwrap();
        assert_eq!(l.len(), 1);
        assert!(!had_image(&l[0]));
    }

    /// ElagER's own codes read in the picture reach the model with what they stand for:
    /// beside the picture for a model that reads images, in the text for one that does not.
    #[tokio::test]
    async fn own_codes_are_looked_up_for_the_model() {
        use crate::data;
        let (url, log) = ai_server(Kind::Plain).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI T]\nUrl={url}\nModell1=vl\nModell1.Kann=text,bild\nModell1.Rollen=chat\n[KI Text]\nUrl={url}\nModell=text-chat\n")).await;
        let mut tx = st.db.begin("t").await.unwrap();
        let p = crate::db::crud::insert(&mut tx, "projekt", &data! {"bezeichnung" => "PiZero-Audio"}).await.unwrap();
        tx.commit().await.unwrap();
        let r = chat(&st, ask(qr(&format!("EL-P{p}")))).await.unwrap();
        assert!(r.reply.starts_with("vl|img=true"), "{}", r.reply);
        let sent = log.lock().unwrap().last().cloned().unwrap();
        let parts = sent["messages"].as_array().unwrap().iter().rev().find(|m| m["role"] == "user").unwrap()["content"].clone();
        let want = format!("Projektetikett von Projekt #{p} „PiZero-Audio“ (Seite #/projects/{p})");
        assert!(parts.as_array().unwrap().iter().any(|x| x["text"].as_str().is_some_and(|t| t.contains(&want))), "{parts}");
        // a plain code adds nothing beside the picture
        chat(&st, ask(qr("4016138112238"))).await.unwrap();
        let sent = log.lock().unwrap().last().cloned().unwrap();
        assert!(!sent.to_string().contains("ElagER-Codes im Bild"), "{sent}");
        // a model without images: in the text sent instead of the picture
        let mut q = ask(qr(&format!("EL-P{p}")));
        q.endpoint = Some("Text".into());
        let r = chat(&st, q).await.unwrap();
        assert!(r.reply.starts_with("text-chat|img=false") && r.reply.contains(&want), "{}", r.reply);
    }

    #[tokio::test]
    async fn the_picture_goes_to_the_image_model_then_the_ocr_model() {
        // chat model refuses → image model with the picture
        let (url, log) = ai_server(Kind::Plain).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI T]\nUrl={url}\nModell1=text-chat\nModell1.Rollen=chat\nModell2=vl\nModell2.Rollen=bild\n")).await;
        let r = chat(&st, ask(None)).await.unwrap();
        assert_eq!(r.model, "vl");
        assert!(!r.image_dropped && r.reply.starts_with("vl|img=true"), "{}", r.reply);
        assert!(r.notice.unwrap().contains("Bildmodell „vl“"));
        assert_eq!(log.lock().unwrap().len(), 2);

        // no image model, an OCR model: the picture to the OCR model, its text to the chat model
        let (url, log) = ai_server(Kind::Plain).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI T]\nUrl={url}\nModell1=text-chat\nModell1.Kann=text\nModell1.Rollen=chat\nModell2=ocr\nModell2.Rollen=ocr\n")).await;
        let r = chat(&st, ask(qr("EL-K3"))).await.unwrap();
        assert!(r.image_dropped);
        let notice = r.notice.unwrap();
        assert!(notice.contains("Aufdruck (OCR): LM358") && notice.contains("OCR-Modell „ocr“") && notice.contains("EL-K3"), "{notice}");
        assert!(r.reply.contains("LM358") && r.reply.contains("EL-K3") && r.reply.starts_with("text-chat|img=false"), "{}", r.reply);
        let l = log.lock().unwrap();
        assert_eq!(l.len(), 2, "set by hand as text only: no try with the picture");
        assert_eq!(l[0]["model"], "ocr");
        assert!(had_image(&l[0]) && !had_image(&l[1]));
        assert_eq!(l[1]["model"], "text-chat");
    }

    #[tokio::test]
    async fn a_failing_ocr_model_is_reported_and_the_codes_still_go() {
        let (url, _log) = ai_server(Kind::Plain).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI T]\nUrl={url}\nModell1=text-chat\nModell1.Kann=text\nModell1.Rollen=chat\nModell2=ocr-fail\nModell2.Rollen=ocr\n")).await;
        let r = chat(&st, ask(qr("EL-K4"))).await.unwrap();
        let notice = r.notice.unwrap();
        assert!(notice.contains("Das OCR-Modell „ocr-fail“ konnte den Aufdruck nicht lesen") && notice.contains("OCR kaputt"), "{notice}");
        assert!(notice.contains("Frage ohne Bild gesendet (erkannte Codes: qrcode: EL-K4)") && !notice.contains("Aufdruck (OCR)"), "{notice}");
        assert!(r.reply.contains("EL-K4"), "{}", r.reply);
    }

    #[tokio::test]
    async fn the_ocr_button_reads_the_print_with_the_ocr_model_only() {
        let (url, log) = ai_server(Kind::Plain).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI T]\nUrl={url}\nModell1=text-chat\nModell1.Rollen=chat\nModell2=ocr\nModell2.Rollen=ocr\n[KI Ohne]\nUrl={url}\nModell=text-chat\n[KI Kaputt]\nUrl={url}\nModell1=text-chat\nModell1.Rollen=chat\nModell2=ocr-fail\nModell2.Rollen=ocr\n[KI Leer]\nUrl={url}\nModell1=text-chat\nModell1.Rollen=chat\nModell2=ocr-empty\nModell2.Rollen=ocr\n")).await;
        let r = ocr(&st, OcrReq { endpoint: None, image: tiny_png() }).await.unwrap();
        assert_eq!((r.text.as_str(), r.model.as_str(), r.endpoint.as_str()), ("LM358\nTI 23A", "ocr", "T"));
        {
            let l = log.lock().unwrap();
            assert_eq!(l.len(), 1, "only the OCR model is asked");
            assert_eq!(l[0]["model"], "ocr");
            assert!(had_image(&l[0]));
        }
        // nothing readable: an empty text, not an error (the browser then sends nothing)
        let r = ocr(&st, OcrReq { endpoint: Some("Leer".into()), image: tiny_png() }).await.unwrap();
        assert_eq!((r.text.as_str(), r.model.as_str()), ("", "ocr-empty"));
        let e = ocr(&st, OcrReq { endpoint: Some("Ohne".into()), image: tiny_png() }).await.unwrap_err().to_string();
        assert!(e.contains("kein OCR-Modell eingestellt"), "{e}");
        let e = ocr(&st, OcrReq { endpoint: Some("Kaputt".into()), image: tiny_png() }).await.unwrap_err().to_string();
        assert!(e.contains("Das OCR-Modell „ocr-fail“ konnte den Aufdruck nicht lesen") && e.contains("OCR kaputt"), "{e}");
        let e = ocr(&st, OcrReq { endpoint: None, image: "http://example.invalid/x.png".into() }).await.unwrap_err().to_string();
        assert!(e.contains("Daten-URL"), "{e}");
        let e = ocr(&st, OcrReq { endpoint: Some("Fehlt".into()), image: tiny_png() }).await.unwrap_err().to_string();
        assert!(e.contains("„Fehlt“ ist nicht eingerichtet"), "{e}");
        assert_eq!(log.lock().unwrap().len(), 3, "no request without an OCR model or with a bad picture");
    }

    #[tokio::test]
    async fn capabilities_set_by_hand_decide_and_the_chat_window_may_choose_a_model() {
        let (url, log) = ai_server(Kind::Plain).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI T]\nUrl={url}\nModell1=vl\nModell1.Kann=text,bild\nModell1.Rollen=chat\nModell2=text-chat\n")).await;
        let r = chat(&st, ask(None)).await.unwrap();
        assert!(r.reply.starts_with("vl|img=true") && r.notice.is_none(), "{}", r.reply);
        // the model chosen in the chat window (session only) is used instead
        let mut q = ask(qr("X"));
        q.model = Some("text-chat".into());
        let r = chat(&st, q).await.unwrap();
        assert_eq!(r.model, "text-chat");
        assert!(r.image_dropped);
        assert_eq!(log.lock().unwrap().len(), 3);
        // a question without picture: nothing about pictures
        let r = chat(&st, ChatReq { endpoint: None, model: None, messages: vec![Msg { role: "user".into(), content: "Hallo".into(), images: vec![] }], codes: None }).await.unwrap();
        assert!(!r.image_dropped && r.notice.is_none() && r.reply == "vl|img=false|Hallo", "{}", r.reply);
    }

    #[tokio::test]
    async fn capabilities_come_from_lm_studio_or_ollama_or_not_at_all() {
        let all = ["text-chat".to_string(), "vl".to_string(), "emb".to_string()];
        let (url, _) = ai_server(Kind::LmStudio).await;
        let v = probe_vision(&url, None, None, &all).await;
        assert_eq!(v, BTreeMap::from([("text-chat".into(), false), ("vl".into(), true), ("tools-vl".into(), true)]));
        assert_eq!(known_vision(&url, "VL"), Some(true));
        let (url, _) = ai_server(Kind::Ollama).await;
        let v = probe_vision(&url, None, None, &all).await;
        assert_eq!(v, BTreeMap::from([("text-chat".into(), false), ("vl".into(), true), ("emb".into(), false)]));
        let (url, _) = ai_server(Kind::Plain).await;
        assert!(probe_vision(&url, None, None, &all).await.is_empty());
        assert_eq!(known_vision(&url, "vl"), None);
        // the model list of the settings carries them
        let (url, log) = ai_server(Kind::LmStudio).await;
        let i = ini(&format!("[KI L]\nUrl={url}\nModell=text-chat\n"));
        let r = list_models(&i, &ModelsReq { name: Some("L".into()), ..Default::default() }).await;
        assert!(r.ok, "{}", r.message);
        assert_eq!(r.vision.get("text-chat"), Some(&false));
        assert_eq!(r.vision.get("vl"), Some(&true));
        // detected as text only: the chat sends no picture at all
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI L]\nUrl={url}\nModell=text-chat\n")).await;
        let r = chat(&st, ask(qr("Y"))).await.unwrap();
        assert!(r.image_dropped);
        assert_eq!(log.lock().unwrap().len(), 1);
        // the image test asks with a tiny picture and remembers the answer
        let (url, _) = ai_server(Kind::Plain).await;
        let i = ini(&format!("[KI P]\nUrl={url}\nModell=text-other\nModell2=vl2\n"));
        let t = vision_test(&i, "P", None).await;
        assert!(!t.ok && t.message.contains("kann keine Bilder lesen"), "{}", t.message);
        assert_eq!(known_vision(&url, "text-other"), Some(false));
        let t = vision_test(&i, "P", Some("vl2")).await;
        assert!(t.ok && t.vision.get("vl2") == Some(&true), "{}", t.message);
    }

    #[test]
    fn model_lists_of_lm_studio_and_eliezer_are_read() {
        let l = |id: &str, vision: Option<bool>, ocr: Option<bool>| ListedCaps { id: id.into(), vision, ocr, ctx: None };
        // LM Studio v0: type vlm/llm, capabilities as array
        let v0 = json!({"object": "list", "data": [
            {"id": "a", "type": "vlm"},
            {"id": "b", "type": "llm"},
            {"id": "c", "type": "llm", "capabilities": ["tool_use", "vision"]},
            {"id": "d", "type": "embeddings"},
            {"id": "e", "type": "llm", "capabilities": ["vision", "OCR"]},
            {"type": "llm"},
        ]});
        assert_eq!(parse_model_list(&v0), vec![l("a", Some(true), None), l("b", Some(false), None), l("c", Some(true), None), l("d", None, None), l("e", Some(true), Some(true))]);
        // Eliezer v1: no "vlm", capabilities as object; vision decides over type
        let v1 = json!({"data": [
            {"id": "allenai/olmocr-2-7b", "type": "llm", "capabilities": {"vision": true, "ocr": true}},
            {"id": "qwen3", "type": "llm", "capabilities": {"vision": false, "ocr": false}},
            {"id": "odd", "type": "vlm", "capabilities": {"vision": false}},
            {"id": "plain", "type": "llm", "capabilities": {}},
        ]});
        assert_eq!(parse_model_list(&v1), vec![l("allenai/olmocr-2-7b", Some(true), Some(true)), l("qwen3", Some(false), Some(false)), l("odd", Some(false), None), l("plain", Some(false), None)]);
        // LM Studio REST v1: list in "models", id in "key"; "model" as last resort
        let v1b = json!({"models": [{"type": "llm", "key": "gemma-3", "capabilities": {"vision": true, "trained_for_tool_use": true}}, {"model": "m", "capabilities": {"ocr": true}}]});
        assert_eq!(parse_model_list(&v1b), vec![l("gemma-3", Some(true), None), l("m", None, Some(true))]);
        // OCR named without vision: images unknown, also with type llm
        let ocr_only = json!({"data": [{"id": "o", "type": "llm", "capabilities": {"ocr": true}}, {"id": "p", "type": "llm", "capabilities": {"ocr": false}}]});
        assert_eq!(parse_model_list(&ocr_only), vec![l("o", None, Some(true)), l("p", Some(false), Some(false))]);
        // an empty "data" falls back to "models"
        let both = json!({"data": [], "models": [{"key": "k", "capabilities": {"vision": true}}]});
        assert_eq!(parse_model_list(&both), vec![l("k", Some(true), None)]);
        // nothing usable
        assert!(parse_model_list(&json!({"error": "not found"})).is_empty());
        assert!(parse_model_list(&json!({"data": "x"})).is_empty());
    }

    #[tokio::test]
    async fn a_silent_server_costs_one_timeout_only() {
        // accepts connections (backlog) but never answers
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
        let t0 = Instant::now();
        let (p, answered) = probe(&url, None, None, &["a".to_string(), "b".to_string()]).await;
        let took = t0.elapsed();
        drop(l);
        assert!(p.vision.is_empty() && p.ocr.is_empty() && !answered);
        assert!(took < PROBE_TIMEOUT * 2, "v1 and Ollama must not be asked after a timeout: {took:?}");
    }

    #[tokio::test]
    async fn eliezer_answers_on_api_v1_with_vision_and_ocr() {
        let all = ["text-chat".to_string(), "vl".to_string(), "emb".to_string()];
        let (url, _) = ai_server(Kind::Eliezer).await;
        let p = probe_caps(&url, None, None, &all).await;
        assert_eq!(p.vision, BTreeMap::from([("text-chat".into(), false), ("vl".into(), true), ("allenai/olmocr-2-7b".into(), true)]));
        assert_eq!(p.ocr, BTreeMap::from([("allenai/olmocr-2-7b".into(), true)]));
        assert_eq!(known_vision(&url, "VL"), Some(true));
        // LM Studio v0 still wins and v1 is not needed; Ollama and plain OpenAI say no OCR
        let (url, _) = ai_server(Kind::LmStudio).await;
        assert!(probe_caps(&url, None, None, &all).await.ocr.is_empty());
        let (url, _) = ai_server(Kind::Ollama).await;
        let p = probe_caps(&url, None, None, &all).await;
        assert_eq!(p.vision.get("vl"), Some(&true));
        assert!(p.ocr.is_empty());
        // the model list of the settings carries both
        let (url, _) = ai_server(Kind::Eliezer).await;
        let i = ini(&format!("[KI E]\nUrl={url}\nModell=text-chat\n"));
        let r = list_models(&i, &ModelsReq { name: Some("E".into()), ..Default::default() }).await;
        assert!(r.ok, "{}", r.message);
        assert_eq!(r.vision.get("vl"), Some(&true));
        assert_eq!(r.ocr.get("allenai/olmocr-2-7b"), Some(&true));
        let j = serde_json::to_value(&r).unwrap();
        assert_eq!(j["ocr"]["allenai/olmocr-2-7b"], true);
        let t = test_endpoint(&i, "E").await;
        assert!(t.ok && t.message.contains("kann keine Bilder lesen"), "{}", t.message);
        assert_eq!(t.ocr.get("allenai/olmocr-2-7b"), Some(&true));
    }

    #[tokio::test]
    async fn ollama_skips_unknown_models_and_only_answering_servers_count_as_asked() {
        let (url, _) = ai_server(Kind::Ollama).await;
        let v = probe_vision(&url, None, None, &["missing".to_string(), "vl".to_string()]).await;
        assert_eq!(v, BTreeMap::from([("vl".into(), true)]), "an unknown model does not end the questions");
        // a server that is down is asked again next time; one that answered is not
        let down = format!("http://127.0.0.1:{}/v1", closed_port());
        let i = ini(&format!("[KI Aus]\nUrl={down}\nModell=m\n"));
        endpoints_checked(&i).await;
        assert!(!PROBED.lock().unwrap().contains(&down.to_lowercase()));
        let (up, _) = ai_server(Kind::Plain).await;
        let i = ini(&format!("[KI An]\nUrl={up}\nModell=m\n"));
        endpoints_checked(&i).await;
        assert!(PROBED.lock().unwrap().contains(&up.to_lowercase()), "a plain server answered (404): asked");
    }

    #[test]
    fn cannot_read_images_is_forgotten_after_a_while() {
        let url = "http://forget.test/v1";
        remember_vision(url, "t", false);
        remember_vision(url, "v", true);
        let later = Instant::now() + FORGET_NO_IMAGES + Duration::from_secs(1);
        assert_eq!(known_vision(url, "t"), Some(false));
        assert_eq!(known_vision_at(url, "t", later), None, "the model may have been swapped meanwhile");
        assert_eq!(known_vision_at(url, "v", later), Some(true));
    }

    #[test]
    fn codes_are_cut() {
        let c = ChatCode { format: "qrcode".into(), text: "x".repeat(2000) }.clipped();
        assert_eq!(c.text.chars().count(), MAX_CODE_CHARS + 1);
        assert!(c.text.ends_with('…'));
    }
}
