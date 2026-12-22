// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The Claude API (Anthropic Messages API) as an AI server of the chat:
//! sections `[KI <Name>]` with `Typ=Anthropic`, `ApiKey`, optional `Url`
//! (default [`DEFAULT_URL`]) and the numbered models (`Modell<N>`, `.Name`,
//! `.Kann`, `.Rollen`, `.Effort`).
//!
//! Requests go through the official `anthropic` SDK with ElagER's own HTTP client
//! (`crate::httpc`, rustls with ring, Mozilla roots plus `CA`) as its transport.
//!
//! * Adaptive thinking (`thinking: {type: "adaptive"}`), never a thinking budget;
//!   effort only when `Modell<N>.Effort` is set (else the model's default; Claude
//!   Opus 5.5 and Haiku 5.5 default to `medium`, Sonnet 5.5 to `high`). No
//!   temperature, no prefill, `tool_choice` auto (`none` in the last round).
//! * The system prompt and the tool list stay byte-identical (no timestamps):
//!   an explicit cache breakpoint on the system prompt plus automatic caching of
//!   the growing conversation. Within one question the model's content blocks
//!   (thinking included) are sent back unchanged.
//! * Refusal fallbacks of the server (`fallbacks: "default"`, beta
//!   `server-side-fallback-2026-07-01`) for Claude Opus 5.5 and Sonnet 5.5;
//!   thinking and tool calls before the last `fallback` block are not sent back.
//! * Stop reasons: `refusal` (German message with the category), `max_tokens`
//!   (cut answer with a note), `pause_turn` (continued), `tool_use` (all results
//!   of a turn in one user message, `is_error` for failures), `end_turn`.
//! * The key never shows: errors go through `aichat::masked`.
//! * Every answer is counted with its `usage` (`aichat::costs`).

use std::path::PathBuf;
use std::time::Duration;

use anthropic::transport::{http, AttemptOptions, Body, HttpClient, TransportError};
use anthropic::types::beta::messages::{
    BetaCacheControl, BetaContentBlock, BetaEffortLevel, BetaFallbacksParam, BetaMessage, BetaMessageParam, BetaOutputConfig, BetaStopReason, BetaTextBlockParam, BetaThinkingConfigAdaptive, BetaThinkingConfigParam, BetaToolChoice,
    BetaToolChoiceNone, BetaToolResultBlockParam, BetaToolUnion, MessageCreateParams, MessageCreateSystem,
};
use anthropic::Client;
use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value as J};

use super::{masked, ChatReply, Endpoint, TurnError, MAX_ROUNDS, STOCK_TOOLS, SYSTEM};
use crate::api::Shared;
use crate::settings::ElagerIni;

/// Address of the Claude API when the section names none.
pub const DEFAULT_URL: &str = "https://api.anthropic.com";
/// Answer limit of one request (thinking counts towards it).
pub(crate) const MAX_TOKENS: i64 = 16000;
/// Beta header of the server-side refusal fallbacks (`fallbacks: "default"`).
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// Effort levels a model may be set to (`Modell<N>.Effort`).
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
/// Our own tools with small schemas strict tool use accepts (`strict: true`); the
/// inventory tools and the store-in card (many optional parameters, checked by
/// `domain::storein`) stay without.
const STRICT_TOOLS: [&str; 3] = ["web_search", "ask_user", "free_compartments"];

/// Models that get the server-side refusal fallbacks (Claude Haiku 5.5 has none).
pub(crate) fn uses_fallbacks(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    ["claude-opus-5-5", "claude-sonnet-5-5"].iter().any(|p| m == *p || m.starts_with(&format!("{p}-")))
}

/// `Modell<N>.Effort` as the API names it (`None`: not set or not a known level).
pub(crate) fn effort_of(ep: &Endpoint, model: &str) -> Option<BetaEffortLevel> {
    let e = ep.models.iter().find(|m| m.id.eq_ignore_ascii_case(model))?.effort.as_deref()?;
    Some(match e {
        "low" => BetaEffortLevel::Low,
        "medium" => BetaEffortLevel::Medium,
        "high" => BetaEffortLevel::High,
        "xhigh" => BetaEffortLevel::XHigh,
        "max" => BetaEffortLevel::Max,
        _ => return None,
    })
}

/// The SDK's transport: ElagER's HTTP client (one connection per request, the
/// endpoint's CA). Never follows redirects itself (the SDK is told not to either).
struct Transport {
    ca: Option<PathBuf>,
    timeout: Duration,
}

impl HttpClient for Transport {
    async fn send(&self, request: http::Request<Body>, options: AttemptOptions) -> Result<http::Response<Body>, TransportError> {
        let (parts, body) = request.into_parts();
        let body = body.bytes().await.map_err(TransportError::other)?;
        // the body is read whole (no compression: httpc does not inflate)
        let headers: Vec<(String, String)> = parts
            .headers
            .iter()
            .filter(|(k, _)| !k.as_str().eq_ignore_ascii_case("accept-encoding"))
            .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();
        let timeout = options.timeout.unwrap_or(self.timeout).min(self.timeout);
        let opts = crate::httpc::Opts { timeout, ca: self.ca.as_deref() };
        let (status, head, bytes) = crate::httpc::exchange(parts.method.as_str(), &parts.uri.to_string(), &headers, body.to_vec(), opts)
            .await
            .map_err(|e| TransportError::connect(format!("{e:#}")))?;
        let mut resp = http::Response::builder().status(status);
        for (k, v) in head {
            resp = resp.header(k, v);
        }
        resp.body(Body::from(bytes)).map_err(TransportError::other)
    }
}

/// A client for the endpoint (its key, address and CA); `timeout` per request.
pub(crate) fn client(ep: &Endpoint, timeout: Duration) -> Result<Client> {
    let key = ep.key.as_deref().map(str::trim).filter(|k| !k.is_empty()).ok_or_else(|| anyhow!("KI „{}“: kein API-Schlüssel eingetragen (Einstellungen → KI)", ep.name))?;
    client_for(&ep.url, key, ep.ca.clone(), timeout)
}

/// The key goes as `authorization: Bearer` (the SDK's way since API version
/// 2026-10-21; the Claude API takes an API key there as well as in `x-api-key`).
pub(crate) fn client_for(url: &str, key: &str, ca: Option<PathBuf>, timeout: Duration) -> Result<Client> {
    Client::builder()
        .api_key(key)
        .base_url(url.trim_end_matches('/'))
        .http_client(Transport { ca, timeout })
        .timeout(timeout)
        .max_retries(2)
        .max_redirects(0)
        .build()
        .map_err(|e| anyhow!(masked(format!("Claude-Client nicht einrichtbar: {e}"), Some(key))))
}

/// The model ids the key may use (Models API, `GET /v1/models`), sorted.
pub(crate) async fn list_models(url: &str, key: &str, ca: Option<PathBuf>, timeout: Duration) -> Result<Vec<String>> {
    let c = client_for(url, key, ca, timeout)?;
    let page = c.models().list(anthropic::types::models::ModelListParams::new().limit(1000)).await.map_err(|e| anyhow!(masked(format!("{e}"), Some(key))))?;
    let mut ids: Vec<String> = page.data.into_iter().map(|m| m.id).collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

/// A picture data URL (`data:image/png;base64,…`) as an image block.
fn image_block(url: &str) -> Option<J> {
    let rest = url.strip_prefix("data:")?;
    let (media, data) = rest.split_once(";base64,")?;
    matches!(media, "image/jpeg" | "image/png" | "image/webp" | "image/gif").then(|| json!({"type": "image", "source": {"type": "base64", "media_type": media, "data": data.trim()}}))
}

/// One part of an OpenAI message as a content block (text, picture); `None` for an empty text.
fn block_of(part: &J) -> Result<Option<J>> {
    match part["type"].as_str() {
        Some("text") => Ok(part["text"].as_str().filter(|t| !t.trim().is_empty()).map(|t| json!({"type": "text", "text": t}))),
        Some("image_url") => {
            let u = part.pointer("/image_url/url").and_then(J::as_str).unwrap_or("");
            image_block(u).map(Some).ok_or_else(|| anyhow!("Bild ist keine JPEG/PNG/WebP-Daten-URL"))
        }
        _ => Ok(None),
    }
}

/// The conversation as the chat builds it (OpenAI form, `aichat::build_messages`)
/// as Claude messages: the system message is left out (it goes as `system`),
/// pictures become base64 image blocks, messages of the same role in a row are
/// joined and the conversation starts with a question.
pub(crate) fn to_claude(messages: &[J]) -> Result<Vec<J>> {
    let mut out: Vec<J> = Vec::new();
    for m in messages {
        let role = match m["role"].as_str() {
            Some("system") => continue,
            Some(r @ ("user" | "assistant")) => r,
            Some(r) => bail!("Unbekannte Rolle: {r}"),
            None => bail!("Nachricht ohne Rolle"),
        };
        let blocks: Vec<J> = match &m["content"] {
            J::String(s) if s.trim().is_empty() => vec![],
            J::String(s) => vec![json!({"type": "text", "text": s})],
            J::Array(parts) => parts.iter().map(block_of).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect(),
            _ => vec![],
        };
        if blocks.is_empty() {
            continue;
        }
        if out.is_empty() && role == "assistant" {
            continue;
        }
        match out.last_mut() {
            Some(last) if last["role"] == role => last["content"].as_array_mut().expect("content is a list").extend(blocks),
            _ => out.push(json!({"role": role, "content": blocks})),
        }
    }
    if out.last().is_none_or(|m| m["role"] != "user") {
        bail!("Keine Frage gestellt");
    }
    Ok(out)
}

/// The chat's tools as Claude tool definitions: the inventory tools as they are,
/// our own ones strict (no other properties than the listed ones).
pub(crate) fn tool_defs() -> Vec<J> {
    let mut tools = crate::mcp::chat_tools(STOCK_TOOLS);
    tools.extend(super::own_tools());
    tools
        .into_iter()
        .map(|t| {
            let f = &t["function"];
            let name = f["name"].as_str().unwrap_or("").to_string();
            let mut schema = f["parameters"].clone();
            if !schema.is_object() {
                schema = json!({"type": "object", "properties": {}});
            }
            let mut def = json!({"name": name, "description": f["description"], "input_schema": schema});
            if STRICT_TOOLS.contains(&name.as_str()) {
                def["input_schema"]["additionalProperties"] = json!(false);
                def["strict"] = json!(true);
            }
            def
        })
        .collect()
}

/// The request of one question: system prompt and tool list byte-stable, adaptive
/// thinking, effort if set, fallbacks for the models that have them.
fn base_params(ep: &Endpoint, model: &str, messages: Vec<J>, with_tools: bool) -> Result<MessageCreateParams> {
    let msgs = messages.into_iter().map(BetaMessageParam::try_from).collect::<std::result::Result<Vec<_>, _>>().map_err(|e| anyhow!("Nachricht für Claude nicht umsetzbar: {e}"))?;
    let mut p = MessageCreateParams::new(model.to_string(), msgs, MAX_TOKENS).thinking(BetaThinkingConfigParam::Adaptive(BetaThinkingConfigAdaptive::new()));
    if with_tools {
        let system = BetaTextBlockParam::new(SYSTEM).cache_control(BetaCacheControl::ephemeral());
        let tools = tool_defs().into_iter().map(BetaToolUnion::try_from).collect::<std::result::Result<Vec<_>, _>>().map_err(|e| anyhow!("Werkzeugliste für Claude nicht umsetzbar: {e}"))?;
        p = p.system(MessageCreateSystem::Blocks(vec![system])).tools(tools).cache_control(BetaCacheControl::ephemeral());
    }
    if let Some(e) = effort_of(ep, model) {
        p = p.output_config(BetaOutputConfig::new().effort(e));
    }
    if uses_fallbacks(model) {
        p = p.add_beta(FALLBACK_BETA).fallbacks(BetaFallbacksParam::Default);
    }
    Ok(p)
}

/// The reply as it may go back: empty texts out, and after a fallback the
/// thinking and tool calls of the refusing model (before the last `fallback`
/// block) out; the `fallback` block stays where it was.
fn replayable(reply: &mut BetaMessage) {
    let boundary = reply.content.iter().rposition(|b| matches!(b, BetaContentBlock::Fallback(_)));
    let content = std::mem::take(&mut reply.content);
    reply.content = content
        .into_iter()
        .enumerate()
        .filter(|(i, b)| match b {
            BetaContentBlock::Text(t) => !t.text.is_empty(),
            _ => boundary.is_none_or(|k| *i >= k),
        })
        .map(|(_, b)| b)
        .collect();
}

/// The text blocks of a reply.
fn text_of(reply: &BetaMessage) -> String {
    reply.content.iter().filter_map(|b| if let BetaContentBlock::Text(t) = b { Some(t.text.as_str()) } else { None }).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// German name of a refusal category (`stop_details.category`).
fn category_text(c: &str) -> String {
    match c {
        "cyber" => "Cybersicherheit".into(),
        "bio" => "Biologie".into(),
        "reasoning_extraction" => "Offenlegung des Denkprozesses".into(),
        "" => "ohne Kategorie".into(),
        c => c.to_string(),
    }
}

/// The German message for a refused request.
fn refusal_text(ep: &Endpoint, model: &str, reply: &BetaMessage) -> String {
    let details = reply.stop_details.as_ref().and_then(|d| serde_json::to_value(d).ok()).unwrap_or(J::Null);
    let cat = details["category"].as_str().unwrap_or("");
    format!(
        "KI „{}“: Claude ({model}) hat die Frage abgelehnt (Kategorie: {}). Bitte anders formulieren oder ein anderes Modell wählen.",
        ep.name,
        category_text(cat)
    )
}

/// The model that answered (after a fallback another one than asked), if not `model`.
fn served_by(reply: &BetaMessage, model: &str) -> Option<String> {
    let served = serde_json::to_value(&reply.model).ok()?.as_str()?.to_string();
    (!served.eq_ignore_ascii_case(model)).then_some(served)
}

fn call_error(ep: &Endpoint, e: impl std::fmt::Display) -> TurnError {
    TurnError::Other(anyhow!(masked(format!("KI „{}“: {e}", ep.name), ep.key.as_deref())))
}

/// One turn of the chat with Claude: tool rounds until it answers.
/// `messages` in the chat's OpenAI form (see [`to_claude`]).
pub(super) async fn model_turn(st: &Shared, ini: &ElagerIni, ep: &Endpoint, model: &str, messages: Vec<J>) -> std::result::Result<ChatReply, TurnError> {
    let c = client(ep, super::DEADLINE)?;
    let mut params = base_params(ep, model, to_claude(&messages)?, true)?;
    let mut steps = Vec::new();
    let mut proposals = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    for round in 0..=MAX_ROUNDS {
        if round == MAX_ROUNDS {
            // last round: no more tools, the model must answer
            params = params.tool_choice(BetaToolChoice::None(BetaToolChoiceNone::new()));
        }
        let mut reply = c.beta().messages().create(&params).await.map_err(|e| call_error(ep, e))?;
        super::costs::note(&reply.model, &reply.usage, "chat").await;
        if let Some(s) = served_by(&reply, model) {
            let n = format!("Antwort vom Ersatzmodell „{s}“ (Claude-Rückfall nach einer Ablehnung durch „{model}“).");
            if !notes.contains(&n) {
                notes.push(n);
            }
        }
        let done = |reply: String, question: bool, steps, proposals, notes: &Vec<String>| ChatReply {
            reply,
            question,
            cards: proposals,
            steps,
            endpoint: ep.name.clone(),
            model: model.to_string(),
            image_dropped: false,
            notice: (!notes.is_empty()).then(|| notes.join("\n")),
        };
        match reply.stop_reason {
            Some(BetaStopReason::Refusal) => return Err(TurnError::Other(anyhow!(refusal_text(ep, model, &reply)))),
            Some(BetaStopReason::MaxTokens) => {
                // a tool call may be cut: none is run
                let text = text_of(&reply);
                if text.is_empty() {
                    return Err(TurnError::Other(anyhow!(
                        "KI „{}“: Claude hat das Limit von {MAX_TOKENS} Tokens erreicht, ohne zu antworten – bitte kürzer fragen oder eine niedrigere Effort-Stufe einstellen.",
                        ep.name
                    )));
                }
                notes.push(format!("Antwort abgeschnitten (Limit von {MAX_TOKENS} Tokens erreicht)."));
                return Ok(done(text, false, steps, proposals, &notes));
            }
            Some(BetaStopReason::PauseTurn) => {
                replayable(&mut reply);
                params = params.add_message(reply);
                continue;
            }
            Some(BetaStopReason::ToolUse) => {}
            _ => {
                let text = text_of(&reply);
                let question = text.ends_with('?');
                return Ok(done(text, question, steps, proposals, &notes));
            }
        }
        replayable(&mut reply);
        let calls: Vec<_> = reply.tool_uses().cloned().collect();
        if calls.is_empty() {
            let text = text_of(&reply);
            return Ok(done(text.clone(), text.ends_with('?'), steps, proposals, &notes));
        }
        let mut results: Vec<BetaToolResultBlockParam> = Vec::new();
        for call in &calls {
            let args: J = serde_json::to_value(&call.input).unwrap_or(J::Null);
            steps.push(json!({"tool": call.name, "args": super::short(&args)}));
            if !args.is_object() {
                results.push(call.error_result("Fehler: Eingabe ist kein JSON-Objekt"));
                continue;
            }
            if call.name == "ask_user" {
                let q = args.get("question").and_then(J::as_str).unwrap_or("").trim().to_string();
                let text = text_of(&reply);
                let reply_text = match (text.is_empty(), q.is_empty()) {
                    (false, false) if !text.contains(&q) => format!("{text}\n\n{q}"),
                    (false, _) => text,
                    (true, _) => q,
                };
                return Ok(done(reply_text, true, steps, proposals, &notes));
            }
            match super::run_tool(st, ini, &call.name, &args, &mut proposals).await {
                Ok(v) => results.push(call.result(super::cut(v.to_string()))),
                Err(e) => results.push(call.error_result(format!("Fehler: {e:#}"))),
            }
        }
        // all results of this turn in one user message
        params = params.add_message(reply).add_message(BetaMessageParam::user(results));
    }
    Err(TurnError::Other(anyhow!("KI „{}“ hat nach {MAX_ROUNDS} Werkzeugrunden nicht geantwortet", ep.name)))
}

/// What a single question (no tools, no conversation) gave.
#[derive(Debug)]
pub(crate) struct Answer {
    pub text: String,
    /// stopped at the token limit
    pub cut: bool,
}

/// One question with pictures (data URLs) to `model`: OCR, the image test and the
/// reading of scanned documents (`belegocr`). `timeout` per request; `purpose`
/// names it in the cost rows (`aichat::costs`).
pub(crate) async fn ask_once(ep: &Endpoint, model: &str, prompt: &str, images: &[String], timeout: Duration, purpose: &str) -> Result<Answer> {
    let c = client(ep, timeout)?;
    let mut content = vec![json!({"type": "text", "text": prompt})];
    for u in images {
        content.push(image_block(u).ok_or_else(|| anyhow!("Bild ist keine JPEG/PNG/WebP-Daten-URL"))?);
    }
    let params = base_params(ep, model, vec![json!({"role": "user", "content": content})], false)?;
    let reply = c.beta().messages().create(&params).await.map_err(|e| anyhow!(masked(format!("{e}"), ep.key.as_deref())))?;
    super::costs::note(&reply.model, &reply.usage, purpose).await;
    match reply.stop_reason {
        Some(BetaStopReason::Refusal) => bail!(refusal_text(ep, model, &reply)),
        Some(BetaStopReason::MaxTokens) => Ok(Answer { text: text_of(&reply), cut: true }),
        _ => Ok(Answer { text: text_of(&reply), cut: false }),
    }
}


#[cfg(test)]
mod tests {
    use super::super::tests::{chat_state, ini};
    use super::super::{chat, endpoints, list_models, tiny_png, ChatReq, ModelsReq, Msg};
    use super::*;
    use std::sync::{Arc, Mutex};

    /// What the stand-in Claude API saw: path, headers (lower case) and body.
    #[derive(Debug, Clone)]
    struct Seen {
        path: String,
        headers: Vec<(String, String)>,
        body: J,
    }

    impl Seen {
        fn header(&self, k: &str) -> Option<&str> {
            self.headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
        }
    }

    /// A stand-in for the Claude API on 127.0.0.1: `POST /v1/messages` answers the
    /// queued replies in turn (status, JSON); `GET /v1/models` lists two models when
    /// the key is `richtig`, else 401 echoing the key (like a careless server).
    async fn claude_server(replies: Vec<(u16, J)>) -> (String, Arc<Mutex<Vec<Seen>>>) {
        use axum::{body::Bytes, extract::OriginalUri, http::HeaderMap, http::StatusCode, routing::{get, post}, Json, Router};
        let seen: Arc<Mutex<Vec<Seen>>> = Default::default();
        let queue = Arc::new(Mutex::new(std::collections::VecDeque::from(replies)));
        let (s1, s2) = (seen.clone(), seen.clone());
        let headers_of = |h: &HeaderMap| h.iter().map(|(k, v)| (k.as_str().to_ascii_lowercase(), v.to_str().unwrap_or("").to_string())).collect::<Vec<_>>();
        let app = Router::new()
            .route(
                "/v1/messages",
                post(move |uri: OriginalUri, h: HeaderMap, body: Bytes| {
                    let (seen, queue) = (s1.clone(), queue.clone());
                    async move {
                        let body: J = serde_json::from_slice(&body).unwrap_or(J::Null);
                        seen.lock().unwrap().push(Seen { path: uri.0.path().to_string(), headers: headers_of(&h), body });
                        let (status, reply) = queue.lock().unwrap().pop_front().unwrap_or((500, json!({"type": "error", "error": {"type": "api_error", "message": "keine Antwort mehr"}})));
                        (StatusCode::from_u16(status).unwrap(), Json(reply))
                    }
                }),
            )
            .route(
                "/v1/models",
                get(move |uri: OriginalUri, h: HeaderMap| {
                    let seen = s2.clone();
                    async move {
                        seen.lock().unwrap().push(Seen { path: uri.0.path().to_string(), headers: headers_of(&h), body: J::Null });
                        let key = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("").trim_start_matches("Bearer ").to_string();
                        if key != "richtig" {
                            return (StatusCode::UNAUTHORIZED, Json(json!({"type": "error", "error": {"type": "authentication_error", "message": format!("invalid x-api-key {key}")}})));
                        }
                        (StatusCode::OK, Json(json!({"data": [
                            {"type": "model", "id": "claude-sonnet-5-5", "display_name": "Claude Sonnet 5.5", "created_at": "2026-01-01T00:00:00Z"},
                            {"type": "model", "id": "claude-opus-5-5", "display_name": "Claude Opus 5.5", "created_at": "2026-01-01T00:00:00Z"}
                        ], "has_more": false, "first_id": "claude-sonnet-5-5", "last_id": "claude-opus-5-5"})))
                    }
                }),
            );
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let prefix = format!("/c{}", SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let app = Router::new().nest(&prefix, app);
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        (format!("http://127.0.0.1:{port}{prefix}"), seen)
    }

    fn message(model: &str, content: J, stop: &str) -> (u16, J) {
        (200, json!({"id": "msg_1", "type": "message", "role": "assistant", "model": model, "content": content, "stop_reason": stop, "stop_sequence": null, "usage": {"input_tokens": 10, "output_tokens": 5}}))
    }

    fn ask() -> ChatReq {
        ChatReq { endpoint: None, model: None, messages: vec![Msg { role: "user".into(), content: "Was ist das?".into(), images: vec![tiny_png()] }], codes: None }
    }

    #[test]
    fn sections_with_typ_anthropic_are_claude_servers() {
        let i = ini("[KI Claude]\nTyp=Anthropic\nApiKey=sk-geheim\nModell1=claude-opus-5-5\nModell1.Rollen=chat\nModell1.Effort=High\nModell2=claude-haiku-5-5\nModell2.Effort=turbo\n\
            [KI Eigene]\nTyp=anthropic\nUrl=https://proxy.example/v1/\nApiKey=k\n[KI Lokal]\nUrl=http://a/v1\nModell=m\n[KI Leer]\nTyp=OpenAI\nModell=x\n");
        let e = endpoints(&i);
        assert_eq!(e.len(), 3, "an OpenAI section without Url is still left out");
        let c = e.iter().find(|e| e.name == "Claude").unwrap();
        assert_eq!(c.typ, super::super::ApiKind::Anthropic);
        assert_eq!(c.url, DEFAULT_URL, "no Url: the Claude API");
        assert_eq!(c.model, "claude-opus-5-5");
        assert_eq!(c.model_vision, Some(true), "Claude models read images");
        assert_eq!(c.vision_of("claude-haiku-5-5"), Some(true));
        assert_eq!(c.models[0].effort.as_deref(), Some("high"));
        assert_eq!(c.models[1].effort, None, "an unknown level is not sent");
        assert!(matches!(effort_of(c, "claude-opus-5-5"), Some(BetaEffortLevel::High)));
        assert_eq!(e.iter().find(|e| e.name == "Eigene").unwrap().url, "https://proxy.example", "the SDK adds /v1 itself");
        assert_eq!(e.iter().find(|e| e.name == "Lokal").unwrap().typ, super::super::ApiKind::Openai);
        let shown = serde_json::to_string(&e).unwrap();
        assert!(!shown.contains("sk-geheim") && shown.contains("\"typ\":\"anthropic\"") && shown.contains("\"effort\":\"high\""), "{shown}");
    }

    #[test]
    fn fallbacks_only_for_opus_and_sonnet_5_5() {
        assert!(uses_fallbacks("claude-opus-5-5") && uses_fallbacks("Claude-Sonnet-5-5") && uses_fallbacks("claude-opus-5-5-20261201"));
        assert!(!uses_fallbacks("claude-haiku-5-5") && !uses_fallbacks("claude-opus-5") && !uses_fallbacks("claude-opus-5-50"));
    }

    #[test]
    fn the_conversation_becomes_claude_messages() {
        let png = tiny_png();
        let m = vec![
            json!({"role": "system", "content": "s"}),
            json!({"role": "assistant", "content": "Hallo"}),
            json!({"role": "user", "content": "erste"}),
            json!({"role": "assistant", "content": ""}),
            json!({"role": "user", "content": [{"type": "text", "text": "Was ist das?"}, {"type": "image_url", "image_url": {"url": png}}, {"type": "text", "text": "[Codes]"}]}),
        ];
        let c = to_claude(&m).unwrap();
        assert_eq!(c.len(), 1, "a leading answer and an empty one are left out, two questions in a row joined: {c:?}");
        let parts = c[0]["content"].as_array().unwrap();
        assert_eq!(parts[0], json!({"type": "text", "text": "erste"}));
        assert_eq!(parts[2]["type"], "image");
        assert_eq!(parts[2]["source"]["type"], "base64");
        assert_eq!(parts[2]["source"]["media_type"], "image/png");
        assert_eq!(format!("data:image/png;base64,{}", parts[2]["source"]["data"].as_str().unwrap()), png);
        assert_eq!(parts[3]["text"], "[Codes]");
        assert!(to_claude(&[json!({"role": "user", "content": [{"type": "image_url", "image_url": {"url": "data:text/html;base64,AAAA"}}]})]).is_err());
        assert!(to_claude(&[json!({"role": "assistant", "content": "x"})]).is_err(), "no question");
    }

    #[test]
    fn own_tools_are_strict_and_the_list_is_byte_stable() {
        let a = tool_defs();
        assert_eq!(serde_json::to_string(&a).unwrap(), serde_json::to_string(&tool_defs()).unwrap(), "same bytes every time (prompt cache)");
        let get = |n: &str| a.iter().find(|t| t["name"] == n).unwrap_or_else(|| panic!("{n} missing"));
        for n in STRICT_TOOLS {
            assert_eq!(get(n)["strict"], true, "{n}");
            assert_eq!(get(n)["input_schema"]["additionalProperties"], false, "{n}");
        }
        assert!(get("search").get("strict").is_none());
        assert_eq!(get("search")["input_schema"]["type"], "object");
        for t in &a {
            BetaToolUnion::try_from(t.clone()).unwrap_or_else(|e| panic!("{t}: {e}"));
        }
    }

    #[test]
    fn thinking_and_tool_calls_before_a_fallback_are_not_sent_back() {
        let mut m: BetaMessage = serde_json::from_value(json!({"id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5", "stop_reason": "tool_use", "stop_sequence": null,
            "usage": {"input_tokens": 1, "output_tokens": 1},
            "content": [
                {"type": "thinking", "thinking": "", "signature": "a"},
                {"type": "text", "text": "Ich schaue nach."},
                {"type": "tool_use", "id": "t1", "name": "search", "input": {"query": "x"}},
                {"type": "text", "text": ""},
                {"type": "fallback", "from": {"model": "claude-opus-5-5"}, "to": {"model": "claude-opus-5"}, "trigger": {"type": "refusal", "category": "cyber"}},
                {"type": "thinking", "thinking": "", "signature": "b"},
                {"type": "tool_use", "id": "t2", "name": "search", "input": {"query": "y"}}
            ]}))
        .unwrap();
        replayable(&mut m);
        let kinds: Vec<&str> = m.content.iter().map(|b| b.kind()).collect();
        assert_eq!(kinds, ["text", "fallback", "thinking", "tool_use"]);
        assert_eq!(m.tool_uses().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["t2"]);
        assert_eq!(served_by(&m, "claude-opus-5-5").as_deref(), Some("claude-opus-5"));
        assert_eq!(served_by(&m, "claude-opus-5"), None);
    }

    #[tokio::test]
    async fn a_question_with_a_picture_runs_the_tool_loop() {
        let thinking = json!({"type": "thinking", "thinking": "", "signature": "sig-1"});
        let (url, seen) = claude_server(vec![
            message("claude-opus-5-5", json!([thinking, {"type": "tool_use", "id": "toolu_1", "name": "search", "input": {"query": "LM358"}}, {"type": "tool_use", "id": "toolu_2", "name": "gibtsnicht", "input": {}}]), "tool_use"),
            message("claude-opus-5-5", json!([{"type": "text", "text": "Ein **LM358**."}]), "end_turn"),
        ])
        .await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI Claude]\nTyp=Anthropic\nUrl={url}\nApiKey=sk-test-123\nModell1=claude-opus-5-5\nModell1.Effort=low\n")).await;
        let r = chat(&st, ask()).await.unwrap();
        assert_eq!(r.reply, "Ein **LM358**.");
        assert_eq!(r.model, "claude-opus-5-5");
        assert!(!r.image_dropped && r.notice.is_none(), "{:?}", r.notice);
        assert_eq!(r.steps.len(), 2);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        let first = &seen[0];
        assert!(first.path.ends_with("/v1/messages"), "{}", first.path);
        // the SDK (API version 2026-10-21) sends the API key as a bearer token, which the
        // Claude API takes for API keys like `x-api-key`; exactly one credential header
        assert_eq!(first.header("authorization"), Some("Bearer sk-test-123"), "{:?}", first.headers);
        assert_eq!(first.header("anthropic-version"), Some(anthropic::Client::API_VERSION));
        assert!(first.header("x-api-key").is_none() && first.header("api-key").is_none(), "{:?}", first.headers);
        assert!(first.header("anthropic-beta").is_some_and(|v| v.contains(FALLBACK_BETA)), "{:?}", first.headers);
        let b = &first.body;
        assert_eq!(b["model"], "claude-opus-5-5");
        assert_eq!(b["max_tokens"], MAX_TOKENS);
        assert_eq!(b["thinking"], json!({"type": "adaptive"}));
        assert_eq!(b["output_config"], json!({"effort": "low"}));
        assert_eq!(b["fallbacks"], "default");
        assert_eq!(b["cache_control"], json!({"type": "ephemeral"}), "automatic caching of the conversation");
        assert_eq!(b["system"][0]["cache_control"], json!({"type": "ephemeral"}), "breakpoint on the stable system prompt");
        assert_eq!(b["system"][0]["text"], SYSTEM);
        assert!(b.get("temperature").is_none() && b.get("top_p").is_none() && b.get("tool_choice").is_none(), "{b}");
        assert_eq!(b["tools"], J::Array(tool_defs()));
        let user = &b["messages"][0];
        assert_eq!(user["role"], "user");
        assert_eq!(user["content"][0]["text"], "Was ist das?");
        assert_eq!(user["content"][1]["type"], "image");
        assert_eq!(user["content"][1]["source"]["media_type"], "image/png");
        // second request: the answer replayed unchanged (thinking included), both results in one message
        let m = seen[1].body["messages"].as_array().unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[1]["role"], "assistant");
        assert_eq!(m[1]["content"][0], thinking);
        assert_eq!(m[2]["role"], "user");
        let results = m[2]["content"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["type"], "tool_result");
        assert_eq!(results[0]["tool_use_id"], "toolu_1");
        assert!(results[0].get("is_error").is_none_or(|e| e == false), "{}", results[0]);
        assert_eq!(results[1]["tool_use_id"], "toolu_2");
        assert_eq!(results[1]["is_error"], true);
        assert_eq!(seen[1].body["system"], b["system"], "system prompt byte-stable");
        assert_eq!(seen[1].body["tools"], b["tools"], "tool list byte-stable");
    }

    #[tokio::test]
    async fn ask_user_ends_the_turn_and_haiku_has_no_fallbacks() {
        let (url, seen) = claude_server(vec![message("claude-haiku-5-5", json!([{"type": "tool_use", "id": "t", "name": "ask_user", "input": {"question": "Wie viele Stück?"}}]), "tool_use")]).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI Claude]\nTyp=Anthropic\nUrl={url}\nApiKey=k-123\nModell1=claude-haiku-5-5\n")).await;
        let r = chat(&st, ChatReq { messages: vec![Msg { role: "user".into(), content: "Einlagern".into(), images: vec![] }], ..ask() }).await.unwrap();
        assert!(r.question && r.reply == "Wie viele Stück?", "{r:?}");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].body.get("fallbacks").is_none() && seen[0].body.get("output_config").is_none(), "{}", seen[0].body);
        assert!(seen[0].header("anthropic-beta").is_none_or(|v| !v.contains("server-side-fallback")));
    }

    #[tokio::test]
    async fn a_store_in_card_reaches_the_chat_column() {
        let card = json!({"part_name": "Wannenstecker 24-polig", "variant_name": "RM 2,54 (unsicher)", "quantity": 20, "compartment": "7"});
        let (url, seen) = claude_server(vec![
            message("claude-opus-5-5", json!([{"type": "tool_use", "id": "t1", "name": "propose_store_in", "input": card}, {"type": "tool_use", "id": "t2", "name": "propose_transfer", "input": {"from_place_id": 30, "box_id": 6}}]), "tool_use"),
            message("claude-opus-5-5", json!([{"type": "text", "text": "Karte vorgeschlagen."}]), "end_turn"),
        ])
        .await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI Claude]\nTyp=Anthropic\nUrl={url}\nApiKey=k-123\nModell1=claude-opus-5-5\n")).await;
        let r = chat(&st, ChatReq { messages: vec![Msg { role: "user".into(), content: "24 Pol, 20 Stk, bitte einlagern".into(), images: vec![] }], ..ask() }).await.unwrap();
        assert_eq!(r.cards.len(), 2);
        let crate::domain::storein::Proposal::StoreIn(c) = &r.cards[0].proposal else { panic!("{:?}", r.cards[0]) };
        // every card has its own id (it runs once)
        assert_eq!(r.cards[0].card_id.len(), 32);
        assert_ne!(r.cards[0].card_id, r.cards[1].card_id);
        assert_eq!(serde_json::to_value(&r.cards[0]).unwrap()["card_id"], r.cards[0].card_id.as_str());
        assert_eq!(c.card.quantity, Some(20.0));
        assert_eq!(c.card.compartment.as_deref(), Some("07"));
        // the transfer card: shown with its kind (the place does not exist here: a warning)
        let t = serde_json::to_value(&r.cards[1]).unwrap();
        assert_eq!(t["kind"], "transfer");
        assert!(t["from_place_id"].is_null(), "an unknown place is dropped: {t}");
        assert!(t["warnings"].to_string().contains("#30"), "{t}");
        assert_eq!(serde_json::to_value(&r.cards[0]).unwrap()["kind"], "store_in");
        let seen = seen.lock().unwrap().clone();
        let result = &seen[1].body["messages"][2]["content"][0];
        assert_eq!(result["tool_use_id"], "t1");
        assert!(result["content"].to_string().contains("shown_to_user"), "{result}");
    }

    #[tokio::test]
    async fn a_refusal_is_said_in_german_with_its_category() {
        let mut refused = message("claude-opus-5-5", json!([]), "refusal");
        refused.1["stop_details"] = json!({"type": "refusal", "category": "cyber", "explanation": null});
        let (url, _) = claude_server(vec![refused]).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI Claude]\nTyp=Anthropic\nUrl={url}\nApiKey=k-123\nModell1=claude-opus-5-5\n")).await;
        let e = format!("{:#}", chat(&st, ask()).await.unwrap_err());
        assert!(e.contains("abgelehnt") && e.contains("Cybersicherheit"), "{e}");
    }

    #[tokio::test]
    async fn a_cut_answer_and_a_pause_are_handled() {
        let (url, seen) = claude_server(vec![
            message("claude-sonnet-5-5", json!([{"type": "thinking", "thinking": "", "signature": "p"}]), "pause_turn"),
            message("claude-sonnet-5-5", json!([{"type": "text", "text": "Teil der Antw"}]), "max_tokens"),
        ])
        .await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI Claude]\nTyp=Anthropic\nUrl={url}\nApiKey=k-123\nModell1=claude-sonnet-5-5\n")).await;
        let r = chat(&st, ask()).await.unwrap();
        assert_eq!(r.reply, "Teil der Antw");
        assert!(r.notice.as_deref().is_some_and(|n| n.contains("abgeschnitten")), "{:?}", r.notice);
        let seen = seen.lock().unwrap().clone();
        let m = seen[1].body["messages"].as_array().unwrap();
        assert_eq!(m.len(), 2, "pause_turn: the paused answer goes back as it is, nothing else");
        assert_eq!(m[1]["content"][0]["signature"], "p");
    }

    #[tokio::test]
    async fn every_answer_is_counted_for_the_asking_user() {
        let round = || {
            let tool = message("claude-opus-5-5", json!([{"type": "tool_use", "id": "t1", "name": "search", "input": {"query": "LM358"}}]), "tool_use");
            let mut answer = message("claude-opus-5-5", json!([{"type": "text", "text": "Ein LM358."}]), "end_turn");
            answer.1["usage"] = json!({"input_tokens": 1000, "output_tokens": 500, "cache_creation_input_tokens": 2000, "cache_read_input_tokens": 3000});
            [tool, answer]
        };
        let (url, _) = claude_server(round().into_iter().chain(round()).collect()).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI]\nChatDatei={}\n[KI Claude]\nTyp=Anthropic\nUrl={url}\nApiKey=k-123\nModell1=claude-opus-5-5\n", dir.path().join("chat.sqlite").display())).await;
        let mut changes = st.db.subscribe_changes();
        // outside a request (and without a server state): not counted
        chat(&st, ask()).await.unwrap();
        assert!(changes.try_recv().is_err());
        let r = super::super::costs::scoped("user:anna".into(), st.clone(), chat(&st, ask())).await.unwrap();
        assert_eq!(r.reply, "Ein LM358.");
        let s = super::super::costs::summary(&st, "user:anna", true).await.unwrap();
        assert!(s.configured);
        // both rounds: 10 in + 5 out, then 1000 in + 500 out + 2000 written + 3000 read (Opus 5.5)
        let want = (10.0 * 4.0 + 5.0 * 20.0 + 1000.0 * 4.0 + 500.0 * 20.0 + 2000.0 * 5.0 + 3000.0 * 0.20) / 1e6;
        assert!((s.total.today - want).abs() < 1e-12, "{s:?}");
        assert!((s.own.month - want).abs() < 1e-12, "{s:?}");
        assert_eq!(s.total.tokens_today, 15 + 6500);
        assert_eq!(s.by_user.as_ref().unwrap()[0].name, "anna");
        assert_eq!(s.by_model[0].name, "claude-opus-5-5");
        // another user sees the totals, not anna's share
        let other = super::super::costs::summary(&st, "user:bert", false).await.unwrap();
        assert!((other.total.month - want).abs() < 1e-12 && other.own.month == 0.0 && other.by_user.is_none());
        // the open tabs hear of it (names only)
        let b = changes.try_recv().unwrap();
        assert_eq!(b[0].kind, super::super::costs::CHANGE_KIND);
    }

    #[tokio::test]
    async fn the_key_never_shows_and_models_come_from_the_models_api() {
        let (url, seen) = claude_server(vec![(401, json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key sk-falsch-999"}}))]).await;
        let dir = tempfile::tempdir().unwrap();
        let st = chat_state(dir.path(), &format!("[KI Claude]\nTyp=Anthropic\nUrl={url}\nApiKey=sk-falsch-999\nModell1=claude-opus-5-5\n")).await;
        let e = format!("{:#}", chat(&st, ask()).await.unwrap_err());
        assert!(!e.contains("sk-falsch-999") && e.contains("KI „Claude“"), "{e}");
        // Models API with the stored key; a wrong one is masked in the message
        let i = ini(&format!("[KI Claude]\nTyp=Anthropic\nUrl={url}\nApiKey=richtig\n[KI Falsch]\nTyp=Anthropic\nUrl={url}\nApiKey=sk-falsch-999\n"));
        let r = list_models(&i, &ModelsReq { name: Some("claude".into()), ..Default::default() }).await;
        assert!(r.ok, "{}", r.message);
        assert_eq!(r.models, ["claude-opus-5-5", "claude-sonnet-5-5"]);
        assert_eq!(r.vision.get("claude-opus-5-5"), Some(&true));
        let r = list_models(&i, &ModelsReq { name: Some("Falsch".into()), ..Default::default() }).await;
        assert!(!r.ok && !r.message.contains("sk-falsch-999"), "{}", r.message);
        // without a key: entered by hand
        let r = list_models(&i, &ModelsReq { url: Some(url.clone()), typ: Some("anthropic".into()), ..Default::default() }).await;
        assert!(!r.ok && r.message.contains("von Hand"), "{}", r.message);
        // the stored key does not go to another address
        let other = url.replace("127.0.0.1", "localhost");
        let before = seen.lock().unwrap().len();
        let r = list_models(&i, &ModelsReq { name: Some("claude".into()), url: Some(other), typ: Some("anthropic".into()), ..Default::default() }).await;
        assert!(!r.ok, "{}", r.message);
        assert!(seen.lock().unwrap()[before..].iter().all(|s| s.header("authorization").is_none()), "no key sent to another host");
        let t = super::super::test_endpoint(&i, "Claude").await;
        assert!(t.message.contains("2 Modelle"), "{}", t.message);
    }
}
