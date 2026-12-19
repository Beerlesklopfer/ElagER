// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! KiCad HTTP library (KiCad 8+): the stock as a read-only symbol library.
//!
//! A `.kicad_httplib` file points KiCad at `<root_url>`; KiCad appends `/`,
//! the API version and `/` and asks
//! - `GET /kicad/v1/` – the endpoints (both keys must be non-empty),
//! - `GET /kicad/v1/categories.json` – the categories,
//! - `GET /kicad/v1/parts/category/{id}.json` – the parts of a category, with
//!   all their fields (so KiCad needs no request per part),
//! - `GET /kicad/v1/parts/{id}.json` – one part.
//!
//! Every value is a string, as the spec asks. What is listed: see
//! [`crate::domain::kicadlib`].
//!
//! **Access.** KiCad sends `Authorization: Token <key>` and cannot log in, so
//! these routes have their own check and are outside `/api`:
//! - everything the rest of ElageR lets in for reading (this computer, the
//!   open network server, the API token as bearer, a session), and
//! - a **KiCad key** (`Token <key>`), which opens nothing but these routes
//!   (read-only, no write route accepts it). It is derived, so nothing new is
//!   stored:
//!   - `u<id>.<hex>`: of a user, HMAC-SHA256 keyed with the user's password
//!     hash – void once the password changes or the user is disabled;
//!   - `t.<hex>`: of the server token (`--token`), HMAC-SHA256 keyed with it –
//!     void once the token changes.
//!
//! The Origin check of `/api` applies here too (see `api::guard`).

use crate::api::{resolve_access, server_url, Access, AppState, Shared};
use crate::db::{RowExt, Value};
use crate::domain::kicadlib::{self, LibPart, Links};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Map, Value as J};
use sha2::{Digest, Sha256};

/// Path of the library on the server (`root_url` of the `.kicad_httplib`).
pub const ROOT: &str = "/kicad";
/// The API version KiCad supports (`api_version`).
pub const API_VERSION: &str = "v1";
/// What the key is for (HMAC message), so a key of another purpose never fits.
const PURPOSE: &str = "elager-kicad-httplib-v1";

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/kicad/v1", get(root))
        .route("/kicad/v1/", get(root))
        .route("/kicad/v1/categories.json", get(categories))
        .route("/kicad/v1/parts/category/{file}", get(category_parts))
        .route("/kicad/v1/parts/{file}", get(part))
}

// ------------------------------------------------------------------ keys

/// HMAC-SHA256 (RFC 2104).
fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let pad = |b: u8| k.iter().map(|x| x ^ b).collect::<Vec<u8>>();
    let inner = Sha256::new().chain_update(pad(0x36)).chain_update(msg).finalize();
    Sha256::new().chain_update(pad(0x5c)).chain_update(inner).finalize().into()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The KiCad key of the server token.
pub fn token_key(token: &str) -> String {
    format!("t.{}", hex(&hmac_sha256(token.as_bytes(), PURPOSE.as_bytes())))
}

/// The KiCad key of user `id` with password hash `hash`.
pub fn user_key(id: i64, hash: &str) -> String {
    format!("u{id}.{}", hex(&hmac_sha256(hash.as_bytes(), format!("{PURPOSE}:{id}").as_bytes())))
}

/// Password hash of an active user (None: unknown, disabled, no password, no
/// user tables).
async fn active_hash(st: &AppState, id: i64) -> Option<String> {
    if !crate::auth::available(&st.db).await {
        return None;
    }
    let r = st
        .db
        .query_one(&format!("SELECT Passwort_Hash, Aktiv FROM {} WHERE ID = ?", crate::auth::USERS), &[Value::Int(id)])
        .await
        .ok()??;
    (r.int("aktiv").unwrap_or(0) != 0).then(|| r.text("passwort_hash")).flatten().filter(|h| !h.is_empty())
}

/// Whether `key` is a valid KiCad key of this server.
pub async fn key_ok(st: &AppState, key: &str) -> bool {
    let key = key.trim();
    if let Some(t) = &st.token {
        if key.starts_with("t.") && crate::api::constant_eq(key.as_bytes(), token_key(t).as_bytes()) {
            return true;
        }
    }
    let Some((id, _)) = key.strip_prefix('u').and_then(|r| r.split_once('.')) else { return false };
    let Ok(id) = id.parse::<i64>() else { return false };
    match active_hash(st, id).await {
        Some(h) => crate::api::constant_eq(key.as_bytes(), user_key(id, &h).as_bytes()),
        None => false,
    }
}

/// The key the caller may put into its `.kicad_httplib`: its own user key, the
/// token's key for a token client, none where KiCad needs none (this computer,
/// the open network server).
pub async fn key_for(st: &AppState, access: &Access) -> Result<String, String> {
    match access {
        Access::Session(u) => match active_hash(st, u.id).await {
            Some(h) => Ok(user_key(u.id, &h)),
            None => Err(format!("Für Benutzer {} lässt sich kein KiCad-Schlüssel bilden (kein Passwort gesetzt)", u.name)),
        },
        Access::Token => Ok(st.token.as_deref().map(token_key).unwrap_or_default()),
        Access::Local | Access::Open => Ok(String::new()),
    }
}

/// The `.kicad_httplib` file for `access`.
pub async fn httplib_file(st: &AppState, headers: &HeaderMap, access: &Access) -> Result<J, String> {
    let token = key_for(st, access).await?;
    Ok(json!({
        "meta": {"version": 1.0},
        "name": "ElageR",
        "description": "Bauteile aus dem ElageR-Lager (mit Lagerbestand und Lagerort)",
        "source": {
            "type": "REST_API",
            "api_version": API_VERSION,
            "root_url": server_url(st, headers, ROOT),
            "token": token,
            "timeout_parts_seconds": 60,
            "timeout_categories_seconds": 600
        }
    }))
}

// ------------------------------------------------------------------ handlers

/// `GET /api/kicad/httplib`: the `.kicad_httplib` file for the caller (behind
/// the `/api` login; reading is enough).
pub async fn httplib(State(st): State<Shared>, headers: HeaderMap, access: Access) -> Response {
    match httplib_file(&st, &headers, &access).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => deny(StatusCode::CONFLICT, &e),
    }
}

fn deny(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"error": msg}))).into_response()
}

/// Lets in the KiCad key and whatever may read in ElageR.
async fn check(st: &AppState, headers: &HeaderMap) -> Result<(), Response> {
    let kicad = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Token "))
        .map(str::trim)
        .filter(|k| !k.is_empty());
    if let Some(k) = kicad {
        if key_ok(st, k).await {
            return Ok(());
        }
    }
    if resolve_access(st, headers, true).await.is_some() {
        return Ok(());
    }
    Err(deny(StatusCode::UNAUTHORIZED, "KiCad-Bibliothek: Schlüssel fehlt oder gilt nicht mehr – .kicad_httplib neu herunterladen"))
}

fn links(st: &AppState, headers: &HeaderMap) -> Links {
    Links { base: server_url(st, headers, "") }
}

/// `12.json` → 12
fn json_id(file: &str) -> Option<i64> {
    file.strip_suffix(".json")?.parse().ok()
}

fn flag(b: bool) -> J {
    J::String(if b { "True" } else { "False" }.into())
}

fn part_json(p: &LibPart) -> J {
    let mut fields = Map::new();
    for (k, f) in &p.fields {
        fields.insert(k.clone(), json!({"value": f.value, "visible": flag(f.visible)}));
    }
    json!({
        "id": p.id,
        "name": p.name,
        "symbolIdStr": p.symbol,
        "description": p.description,
        "keywords": p.keywords,
        "exclude_from_bom": flag(false),
        "exclude_from_board": flag(false),
        "exclude_from_sim": flag(false),
        "fields": fields,
    })
}

fn failed(e: anyhow::Error) -> Response {
    let e = crate::db::user_error(e);
    tracing::error!("KiCad-Bibliothek: {e:#}");
    deny(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}"))
}

async fn root(State(st): State<Shared>, headers: HeaderMap) -> Response {
    if let Err(r) = check(&st, &headers).await {
        return r;
    }
    let base = server_url(&st, &headers, &format!("{ROOT}/{API_VERSION}"));
    Json(json!({"categories": format!("{base}/categories.json"), "parts": format!("{base}/parts/")})).into_response()
}

async fn categories(State(st): State<Shared>, headers: HeaderMap) -> Response {
    if let Err(r) = check(&st, &headers).await {
        return r;
    }
    match kicadlib::categories(&st.db).await {
        Ok(c) => {
            if c.skipped > 0 {
                tracing::debug!("KiCad-Bibliothek: {} Variante(n) ohne KiCad-Symbol (Bibliothek:Symbol) nicht aufgeführt", c.skipped);
            }
            Json(json!(c.list)).into_response()
        }
        Err(e) => failed(e),
    }
}

async fn category_parts(State(st): State<Shared>, headers: HeaderMap, Path(file): Path<String>) -> Response {
    if let Err(r) = check(&st, &headers).await {
        return r;
    }
    let Some(id) = json_id(&file) else { return deny(StatusCode::NOT_FOUND, "Unbekannte Kategorie") };
    match kicadlib::parts_in_category(&st.db, id, &links(&st, &headers)).await {
        Ok((parts, skipped)) => {
            if skipped > 0 {
                tracing::debug!("KiCad-Bibliothek: Kategorie {id}: {skipped} Variante(n) ohne KiCad-Symbol nicht aufgeführt");
            }
            Json(J::Array(parts.iter().map(part_json).collect())).into_response()
        }
        Err(e) => failed(e),
    }
}

async fn part(State(st): State<Shared>, headers: HeaderMap, Path(file): Path<String>) -> Response {
    if let Err(r) = check(&st, &headers).await {
        return r;
    }
    let Some(id) = json_id(&file) else { return deny(StatusCode::NOT_FOUND, "Unbekanntes Bauteil") };
    match kicadlib::part(&st.db, id, &links(&st, &headers)).await {
        Ok(Some(p)) => Json(part_json(&p)).into_response(),
        Ok(None) => deny(StatusCode::NOT_FOUND, &format!("Variante {id} nicht gefunden oder ohne KiCad-Symbol")),
        Err(e) => failed(e),
    }
}

#[cfg(test)]
#[path = "kicadhttp_tests.rs"]
mod tests;
