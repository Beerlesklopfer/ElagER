// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! REST API for the GUI. Thin layer over `domain`.

use crate::db::crud::data_from_json;
use crate::db::Db;
use crate::domain::{self, codes, misc, orders, parts, projects, search, stock, Actor, DomainError};
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value as J};
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    /// Server listens on a loopback address only (enables the DNS-rebinding check).
    pub loopback_only: bool,
    /// EleLa.ini the server was started with (absolute), for the AI setup snippet.
    pub ini_path: Option<String>,
    /// Access to document files referenced by EleLa paths (`--doc-root`, `--path-map`).
    pub files: crate::files::FileAccess,
    /// Fallback user for requests without `X-ElageR-User`.
    pub default_user: String,
    /// User name the AI interface books under (shows up in movements and audit).
    pub ai_user: String,
    /// AI interface may only read.
    pub ai_readonly: bool,
    /// Optional bearer token protecting /api and /mcp.
    pub token: Option<String>,
    /// Read-only key for picture and file links (`?token=`), new on every start.
    /// Links end up in browser history; this key cannot write anything.
    pub read_token: String,
    /// ElagER's own settings file (may not exist yet).
    pub elager_ini: std::path::PathBuf,
    /// Settings files may not be written (read-only mode), with the reason.
    pub settings_locked: Option<String>,
    /// Open GUI tabs the AI may steer (`/api/ui/ws`, `ui_*` tools).
    pub ui: Arc<crate::uihub::UiHub>,
    /// Login of browser users: sessions, failed logins (`auth`).
    pub auth: Arc<crate::auth::Auth>,
    /// Chat history of the camera AI chat (own SQLite file, `aichat::store`).
    pub chats: Arc<crate::aichat::store::ChatStore>,
}

pub type Shared = Arc<AppState>;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

pub struct ApiError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        ApiError(e.into())
    }
}

impl ApiError {
    pub fn into_inner(self) -> anyhow::Error {
        self.0
    }
    /// Message as the user sees it.
    pub fn message(self) -> String {
        crate::db::user_error(self.0).to_string()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let ApiError(e) = self;
        let e = crate::db::user_error(e);
        if let Some(c) = e.downcast_ref::<stock::StockChanged>() {
            return (StatusCode::CONFLICT, Json(json!({ "error": format!("{e:#}"), "code": "stock_changed", "menge": c.menge }))).into_response();
        }
        // a card of the AI chat ran before (other tab, other workstation): its read-back
        if let Some(c) = e.downcast_ref::<crate::aichat::store::CardExecuted>() {
            return (StatusCode::CONFLICT, Json(json!({ "error": format!("{e:#}"), "code": "card_executed", "result": c.result }))).into_response();
        }
        if e.downcast_ref::<crate::aichat::store::CardRunning>().is_some() {
            return (StatusCode::CONFLICT, Json(json!({ "error": format!("{e:#}"), "code": "card_running" }))).into_response();
        }
        // a chat conversation saved meanwhile by another tab: reload and merge
        if let Some(c) = e.downcast_ref::<crate::aichat::store::ConversationChanged>() {
            return (StatusCode::CONFLICT, Json(json!({ "error": format!("{e:#}"), "code": "conversation_changed", "updated": c.updated }))).into_response();
        }
        // the shop's supplier address is missing: the GUI asks before creating it
        if e.downcast_ref::<crate::shops::apply::SupplierMissing>().is_some() {
            return (StatusCode::CONFLICT, Json(json!({ "error": format!("{e:#}"), "code": "supplier_missing" }))).into_response();
        }
        if let Some(f) = e.downcast_ref::<domain::projecttrash::NeedsForce>() {
            return (StatusCode::CONFLICT, Json(json!({ "error": format!("{e:#}"), "code": "needs_force", "revisions": f.revisions, "firmware": f.firmware }))).into_response();
        }
        let status = match e.downcast_ref::<DomainError>() {
            Some(DomainError::NotFound(_)) => StatusCode::NOT_FOUND,
            Some(DomainError::Invalid(_)) => StatusCode::BAD_REQUEST,
            Some(DomainError::Conflict(_)) => StatusCode::CONFLICT,
            Some(DomainError::Forbidden(_)) => StatusCode::FORBIDDEN,
            Some(DomainError::Locked(_)) => StatusCode::LOCKED,
            Some(DomainError::Busy(_)) => StatusCode::TOO_MANY_REQUESTS,
            None => StatusCode::INTERNAL_SERVER_ERROR,
        };
        if status == StatusCode::INTERNAL_SERVER_ERROR {
            tracing::error!("{e:#}");
        }
        (status, Json(json!({ "error": format!("{e:#}") }))).into_response()
    }
}

type R<T> = Result<Json<T>, ApiError>;

fn ok() -> Json<J> {
    Json(json!({"ok": true}))
}

// ---------------------------------------------------------------------------
// Acting user and auth
// ---------------------------------------------------------------------------

/// How a request got in (set by the `auth` middleware on every /api request).
#[derive(Clone, Debug)]
pub enum Access {
    /// loopback server without proxy and without token: this computer
    Local,
    /// valid bearer token (MCP clients, scripts, a browser with the token)
    Token,
    /// session cookie of a logged-in user
    Session(crate::auth::SessionUser),
    /// network server without token and without users (as before the login)
    Open,
}

impl Access {
    pub fn via(&self) -> &'static str {
        match self {
            Access::Local => "local",
            Access::Token => "token",
            Access::Session(_) => "session",
            Access::Open => "open",
        }
    }
}

impl FromRequestParts<Shared> for Access {
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(parts: &mut Parts, _: &Shared) -> Result<Self, Self::Rejection> {
        // without the middleware (direct calls in tests): the most restricted non-session access
        Ok(parts.extensions.get::<Access>().cloned().unwrap_or(Access::Open))
    }
}

/// The user on whose behalf a request acts: the logged-in user, else the
/// header `X-ElageR-User` (ignored for sessions), else the default user.
pub struct User(pub Actor);

impl FromRequestParts<Shared> for User {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, state: &Shared) -> Result<Self, Self::Rejection> {
        if let Some(Access::Session(u)) = parts.extensions.get::<Access>() {
            return Ok(User(Actor::new(u.name.clone())));
        }
        let name = parts
            .headers
            .get("x-elager-user")
            .and_then(|v| v.to_str().ok())
            .map(|s| {
                percent_encoding::percent_decode_str(s)
                    .decode_utf8_lossy()
                    .trim()
                    .chars()
                    .take(50)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| state.default_user.clone());
        // a name the client sends never acts as a person (mailbox, clerk):
        // see `acting`
        Ok(User(Actor::new(name).acting_as(None)))
    }
}

/// A configured token was sent as `Authorization: Bearer`.
fn bearer_ok(state: &AppState, headers: &HeaderMap) -> bool {
    state.token.is_some() && check_token(state, headers)
}

/// The value of `Authorization: Bearer …`.
pub fn bearer_value(headers: &HeaderMap) -> Option<&str> {
    headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::trim)
}

/// Who sends this request (None: nobody we let in). `cookie`: a session counts,
/// the browser's cookie or a workstation session (`elager-cli login`) as bearer
/// secret (never on /mcp).
pub async fn resolve_access(st: &AppState, headers: &HeaderMap, cookie: bool) -> Option<Access> {
    if bearer_ok(st, headers) {
        return Some(Access::Token);
    }
    if cookie {
        // a bearer that is not the token: the secret of a workstation session
        if let Some(id) = bearer_value(headers) {
            if let Some(u) = st.auth.lookup_cli(&st.db, id).await {
                return Some(Access::Session(u));
            }
        }
        if let Some(id) = crate::auth::cookie_value(headers) {
            if let Some(u) = st.auth.lookup(&st.db, &id).await {
                return Some(Access::Session(u));
            }
        }
    }
    if st.token.is_none() {
        if st.loopback_only {
            return Some(Access::Local);
        }
        if !st.auth.login_enabled(&st.db).await {
            return Some(Access::Open);
        }
    }
    None
}

/// 401 for /api: with `login: true` the GUI shows its login page.
async fn unauthorized(st: &AppState) -> Response {
    let login = st.auth.login_enabled(&st.db).await;
    let msg = if login { "Anmeldung erforderlich" } else { "Anmeldung erforderlich (Bearer-Token)" };
    (StatusCode::UNAUTHORIZED, Json(json!({"error": msg, "login": login}))).into_response()
}

pub fn check_token(state: &AppState, headers: &HeaderMap) -> bool {
    match &state.token {
        None => true,
        Some(t) => headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|v| constant_eq(v.as_bytes(), t.as_bytes()))
            .unwrap_or(false),
    }
}

/// `<img>` and links cannot send an Authorization header: pictures and files may carry
/// the read-only key as `?token=` instead (never the API token).
fn photo_token_ok(state: &AppState, req: &axum::extract::Request) -> bool {
    // the read key exists only next to a token (/api/info hands it out then)
    if state.token.is_none() {
        return false;
    }
    let t = &state.read_token;
    let path = req.uri().path();
    // picture data only (`/photos/{id}`), not the lists `/photos/{kind}/{id}`
    let picture = path
        .strip_prefix("/api/photos/")
        .or_else(|| path.strip_prefix("/photos/"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    // the file of a datasheet (`/datasheets/{id}/file`)
    let datasheet = path
        .strip_prefix("/api/datasheets/")
        .or_else(|| path.strip_prefix("/datasheets/"))
        .and_then(|rest| rest.strip_suffix("/file"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
    // a picture of a project wiki (`/projects/{id}/wiki/files/…`), shown in <img>
    let wiki_picture = path
        .strip_prefix("/api/projects/")
        .or_else(|| path.strip_prefix("/projects/"))
        .and_then(|rest| rest.split_once("/wiki/files/"))
        .is_some_and(|(id, file)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !file.is_empty());
    if req.method() != axum::http::Method::GET || !(picture || datasheet || wiki_picture || path == "/files" || path == "/api/files" || path == "/files/zip" || path == "/api/files/zip" || path == "/files/sc/thumb" || path == "/api/files/sc/thumb") {
        return false;
    }
    req.uri()
        .query()
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("token=")))
        .and_then(|v| percent_encoding::percent_decode_str(v).decode_utf8().ok())
        .map(|v| constant_eq(v.as_bytes(), t.as_bytes()))
        .unwrap_or(false)
}

/// Browser origin check for /api and /mcp (MCP spec: servers must validate Origin).
/// - Requests without Origin (CLI tools, AI clients) pass; the token still applies.
/// - A browser Origin must match the Host header (same origin) – blocks foreign web pages.
/// - Loopback-only servers also require a loopback host name, which blocks DNS rebinding
///   (a foreign domain resolving to 127.0.0.1); loopback origins on other ports
///   (e.g. the Vite dev server) are allowed there.
pub fn origin_allowed(headers: &HeaderMap, loopback_only: bool) -> bool {
    fn host_name(authority: &str) -> &str {
        if let Some(rest) = authority.strip_prefix('[') {
            return rest.split(']').next().unwrap_or("");
        }
        authority.rsplit_once(':').map(|(h, _)| h).unwrap_or(authority)
    }
    fn is_loopback(h: &str) -> bool {
        // Only real IP literals or the reserved name localhost: "127.evil.com" is a DNS name.
        let h = h.to_ascii_lowercase();
        h == "localhost" || h.ends_with(".localhost")
            || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    if loopback_only && !is_loopback(host_name(host)) {
        return false;
    }
    let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let Some(authority) = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")) else {
        return false; // "null", file://, …
    };
    let authority = authority.trim_end_matches('/');
    authority.eq_ignore_ascii_case(host) || (loopback_only && is_loopback(host_name(authority)))
}

/// Origin present and naming exactly the host the request was sent to.
pub fn same_origin(headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .and_then(|o| o.strip_prefix("http://").or_else(|| o.strip_prefix("https://")))
        .is_some_and(|a| !host.is_empty() && a.trim_end_matches('/').eq_ignore_ascii_case(host))
}

async fn guard(State(st): State<Shared>, req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let path = req.uri().path();
    if (path.starts_with("/api") || path.starts_with("/mcp") || path.starts_with(crate::kicadhttp::ROOT)) && !origin_allowed(req.headers(), st.loopback_only) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Zugriff von fremder Herkunft (Origin) abgelehnt"}))).into_response();
    }
    next.run(req).await
}

pub fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

async fn auth(
    State(st): State<Shared>,
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let Some(access) = resolve_access(&st, req.headers(), true).await else {
        if photo_token_ok(&st, &req) {
            req.extensions_mut().insert(Access::Open);
            return next.run(req).await;
        }
        return unauthorized(&st).await;
    };
    if let Access::Session(u) = &access {
        let method = req.method().clone();
        let full = req.uri().path().to_string();
        let path = full.strip_prefix("/api").unwrap_or(&full);
        // CSRF: the cookie comes along by itself, a write needs our own page as Origin
        // (a workstation session travels in the Authorization header, which no
        // browser adds by itself)
        if u.client.is_none()
            && !matches!(method, axum::http::Method::GET | axum::http::Method::HEAD)
            && !(req.headers().contains_key(header::ORIGIN) && origin_allowed(req.headers(), st.loopback_only))
        {
            return (StatusCode::FORBIDDEN, Json(json!({"error": "Änderung ohne passende Herkunft (Origin) abgelehnt"}))).into_response();
        }
        if let Some(r) = route_right(&method, path) {
            if !u.may(r) {
                return forbidden(u, r);
            }
        }
    }
    // Claude answers of this request are counted for its owner (`aichat::costs`)
    let owner = crate::aichat::store::owner(&access);
    req.extensions_mut().insert(access);
    crate::aichat::costs::scoped(owner, st.clone(), next.run(req)).await
}

fn forbidden(u: &crate::auth::SessionUser, r: crate::auth::Right) -> Response {
    let role = u.rolle.as_deref().unwrap_or("keine");
    (
        StatusCode::FORBIDDEN,
        Json(json!({"error": format!("Keine Berechtigung: dafür fehlt das Recht „{}“ (Rolle {role})", r.label()), "right": r.as_str()})),
    )
        .into_response()
}

/// The right a request needs beyond reading, for logged-in users: the one
/// place that maps endpoints to rights. A write route missing here needs
/// `einstellungen`, never nothing.
pub fn route_right(method: &axum::http::Method, path: &str) -> Option<crate::auth::Right> {
    match mapped_right(method, path) {
        Some(r) => r,
        None => Some(crate::auth::Right::Einstellungen),
    }
}

/// Some(None): reading is enough; Some(Some(r)): right r; None: not mapped.
fn mapped_right(method: &axum::http::Method, path: &str) -> Option<Option<crate::auth::Right>> {
    use crate::auth::Right::*;
    use axum::http::Method;
    let seg: Vec<&str> = path.trim_matches('/').split('/').collect();
    let num = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if matches!(*method, Method::GET | Method::HEAD) {
        // reading; settings and administration lists need their right
        return Some(match seg.as_slice() {
            ["settings"] => Some(Einstellungen),
            ["admin", ..] => Some(Einstellungen),
            // bank details of customers are sensitive
            ["addresses", _, "bank-accounts"] => Some(Einstellungen),
            // stored VAT ids and IBANs of all addresses (customers masked)
            ["validate", "report"] => Some(Einstellungen),
            // invoices (customer data, amounts): the owner's business, no own right yet
            ["sales", ..] => Some(Einstellungen),
            // purchase order documents and the send dialog (supplier mail addresses)
            ["purchase-orders", _, "pdf" | "preview" | "mail"] => Some(Bestellungen),
            // order confirmations: supplier mails, prices, PDF attachments
            ["order-confirmations", ..] => Some(Bestellungen),
            ["printers", "discover"] => Some(Benutzer),
            // mail accounts (Einstellungen → Mail): server names and users of the mailboxes
            ["mail-accounts", ..] => Some(Einstellungen),
            // the mails of a project folder (correspondence with customers and suppliers)
            ["projects", _, "mails", ..] => Some(Projekte),
            // the mail app (crate::mailapp): the mail of all accounts
            ["mail", ..] => Some(Mail),
            // the server asks the search engine: for those who maintain parts
            ["datasheets", "search"] => Some(Teile),
            // supplier interfaces: status and counters of the shop access
            ["shops", _, "status"] => Some(Einstellungen),
            // the export log of the inventory list: who downloaded what
            ["stock", "value", "exports"] => Some(Einstellungen),
            ["users", ..] | ["roles", ..] => Some(Benutzer),
            // the organization's whole Claude spending (Claude Console, Admin API key)
            ["ai", "costs", "org"] => Some(Einstellungen),
            _ => None,
        });
    }
    let r = match seg.as_slice() {
        // read-only POSTs: scans, previews, the read-only AI chat, the own password
        ["scan"] | ["scan", "resolve"] | ["deliveries", "open"] | ["deliveries", "match"] | ["knowledge", "preview"] | ["ai", "chat"] | ["ai", "ocr"] | ["ai", "store-in", "check"] | ["ai", "transfer", "check"] | ["ui", "frame"] => None,
        // the user's own chat history (own file, not the database; owner-scoped in `aichat::store`)
        ["ai", "conversations"] | ["ai", "conversations", _] => None,
        // the store-in card of the AI chat books stock (new master data: `teile` too, in the handler)
        ["ai", "store-in"] => Some(Bestand),
        // the transfer card books stock like transfer_stock
        ["ai", "transfer"] => Some(Bestand),
        ["printers", "media", id, "preview"] | ["printers", id, "preview"] if num(id) => None,
        ["me", "password"] => None,
        // the own contact data and the own mailbox: every logged-in user (the handlers check the owner)
        ["me", "profile"] | ["me", "mail-account"] | ["me", "mail-account", "password"] => None,
        // the footer of all mails: the administration right (checked in the handler too)
        ["mail-footer"] => Some(Benutzer),
        // a fresh 3D export keeps kicad-cli busy: for those who maintain projects
        ["board3d", "refresh"] => Some(Projekte),
        // parts and master data
        ["parts"] | ["parts", _] | ["parts", _, "merge"] => Some(Teile),
        ["variants", _, "cad-files"] => Some(Projekte),
        ["variants"] | ["variants", _] | ["variants", _, "move"] => Some(Teile),
        ["datasheets", ..] | ["files", "upload"] => Some(Teile),
        ["packages", "families", "rename"] | ["packages", "family"] => Some(Teile),
        ["knowledge", "topics", "rename"] | ["knowledge", "topic"] => Some(Teile),
        ["knowledge", id] if num(id) => Some(Teile),
        ["photos", ..] => Some(Teile),
        ["t", table] | ["t", table, _] => Some(generic_right(table)),
        // stock
        ["stock", ..] => Some(Bestand),
        ["orders", _, "receive"] => Some(Bestand),
        // taking back a goods receipt (stock withdrawal and its WE/RE reversal)
        ["orders", "receipts", _, "reverse"] => Some(Bestand),
        ["boxes", id, "raster"] | ["boxes", id, "reserve"] if num(id) => Some(Bestand),
        // orders, supplier offers, prices
        ["orders"] | ["orders", _] | ["orders", _, "status"] | ["orders", _, "archive"] | ["orders", _, "gerber"] => Some(Bestellungen),
        // purchase orders to suppliers (create, change, cancel, send by e-mail)
        ["purchase-orders", ..] => Some(Bestellungen),
        // order confirmations: fetch from the mailbox, assign, apply, reject
        ["order-confirmations", ..] => Some(Bestellungen),
        ["suppliers"] | ["suppliers", _] => Some(Bestellungen),
        // supplier interfaces: offers from the shop and their refresh; data of a new part; connection test
        ["shops", _, "offer"] | ["shops", _, "refresh"] => Some(Bestellungen),
        ["shops", _, "adopt"] => Some(Teile),
        ["shops", _, "test"] => Some(Einstellungen),
        ["boxes", "kinds", _, "offers"] | ["boxes", "kinds", "offers", _] => Some(Bestellungen),
        ["projects", _, "order-missing"] => Some(Bestellungen),
        // kitting moves stock into the kitting box
        ["projects", _, "kit"] => Some(Bestand),
        // projects
        ["projects", ..] | ["positions"] | ["positions", _] => Some(Projekte),
        ["cad-files", _] => Some(Projekte),
        ["open-kicad"] | ["open-gerbview"] | ["open-solidcraft"] => Some(Projekte),
        // printing
        ["printers", "print"] | ["printers", "check"] | ["labels", ..] => Some(Drucken),
        // settings and server tools
        ["printers", "media", "import"] => Some(Einstellungen),
        // the server reaches an address of the caller's choice
        // (the status of a printer set up only needs `einstellungen`: checked in the handler)
        ["printers", "status"] => Some(Einstellungen),
        ["ai", "test"] | ["ai", "models"] | ["ai", "vision-test"] => Some(Benutzer),
        ["settings", ..] => Some(Einstellungen),
        // mail accounts: create, change, delete, connection test (the handlers check more)
        ["mail-accounts", ..] => Some(Einstellungen),
        // the mail app: send, drafts, flags, move, delete, links (the handlers check more)
        ["mail", ..] => Some(Mail),
        // own company data (Einstellungen → Betrieb)
        ["company", ..] => Some(Einstellungen),
        ["addresses", _, "bank-accounts"] => Some(Einstellungen),
        // e-mail addresses per purpose: master data of the address, like adr itself
        ["addresses", _, "emails"] => Some(Teile),
        ["admin", "reload"] => Some(Einstellungen),
        ["sales", ..] => Some(Einstellungen),
        // users and roles
        ["users", ..] | ["roles", ..] => Some(Benutzer),
        _ => return None,
    };
    Some(r)
}

/// Right for the generic table endpoints (`/t/{table}`); unknown tables need `einstellungen`.
fn generic_right(table: &str) -> crate::auth::Right {
    use crate::auth::Right::*;
    match table {
        "kiste" | "elager_kistenart" => Bestand,
        "gehause" | "adr" | "wissen" | "tree_typ" | "bauteilverwandt" => Teile,
        "projektdoku" => Projekte,
        _ => Einstellungen,
    }
}

/// Server tools (settings, folder chooser, connection tests, printer address):
/// locally, with the token, or for a logged-in user with one of `rights`; never
/// on an open network server.
pub(crate) fn server_tools_allowed(st: &AppState, access: &Access, rights: &[crate::auth::Right]) -> Result<(), ApiError> {
    match access {
        Access::Session(u) => match rights.iter().any(|r| u.may(*r)) {
            true => Ok(()),
            false => Err(DomainError::Forbidden(format!(
                "Keine Berechtigung: dafür fehlt das Recht „{}“ (Rolle {})",
                rights.iter().map(|r| r.label()).collect::<Vec<_>>().join("“ oder „"),
                u.rolle.as_deref().unwrap_or("keine")
            ))
            .into()),
        },
        _ if !st.loopback_only && st.token.is_none() => {
            Err(DomainError::Conflict("Im Netzwerk ohne --token gesperrt: Einstellungen, Ordnerauswahl und Verbindungstest nur lokal oder mit Token".into()).into())
        }
        _ => Ok(()),
    }
}

/// Refusal of writing the knowledge base and the project wikis on an open network
/// server (no token, no users): only locally, with the token or logged in.
pub(crate) const OPEN_WIKI_WRITE: &str = "Im Netzwerk ohne --token gesperrt: Wissen und Wiki schreiben nur lokal, mit Token oder angemeldet";

/// Open network operation: not only on loopback, no token and no users, so every
/// client gets [`Access::Open`] (the MCP clients of that server included).
pub(crate) async fn open_network(st: &AppState) -> bool {
    crate::auth::open_without_login(st.loopback_only, st.token.is_some(), st.auth.login_enabled(&st.db).await)
}

/// Writing the knowledge base (`wissen`) refused on an open network server (409).
fn knowledge_write_allowed(access: &Access, table: &str) -> Result<(), ApiError> {
    match matches!(access, Access::Open) && table.eq_ignore_ascii_case("wissen") {
        true => Err(DomainError::Conflict(OPEN_WIKI_WRITE.into()).into()),
        false => Ok(()),
    }
}

/// Rights that open the folder chooser and the stored-path helpers.
const PATH_RIGHTS: &[crate::auth::Right] = &[crate::auth::Right::Teile, crate::auth::Right::Projekte, crate::auth::Right::Einstellungen];
const SETTINGS: &[crate::auth::Right] = &[crate::auth::Right::Einstellungen];
/// Tools that make the server reach an address of the caller's choice (AI servers,
/// printer status and search, printer connection): the administration right.
const PROBE: &[crate::auth::Right] = &[crate::auth::Right::Benutzer];

// ---------------------------------------------------------------------------
// Router
// ---------------------------------------------------------------------------

pub fn router(state: Shared) -> Router {
    let api = Router::new()
        .route("/info", get(info))
        .route("/codes", get(|| async { Json(codes::all()) }))
        .route("/overview", get(overview))
        .route("/types", get(types))
        .route("/parts", get(list_parts).post(create_part))
        .route("/parts/{id}", get(get_part).put(update_part).delete(delete_part))
        .route("/parts/{id}/cad", get(get_part_cad))
        .route("/kicad/httplib", get(crate::kicadhttp::httplib))
        .route("/parts/{id}/datasheets", get(datasheets_list))
        .route(
            "/datasheets/file",
            post(datasheet_add_file).layer(axum::extract::DefaultBodyLimit::max(domain::datasheets::MAX_BYTES + 64 * 1024)),
        )
        .route("/datasheets/link", post(datasheet_add_link))
        .route("/datasheets/fetch", post(datasheet_fetch))
        .route("/datasheets/search", get(datasheets_search))
        .route("/datasheets/import", post(datasheets_import))
        .route("/datasheets/{id}", put(datasheet_update).delete(datasheet_delete))
        .route("/datasheets/{id}/file", get(datasheet_file))
        .route("/datasheets/{id}/text", get(datasheet_text))
        .route("/parts/{id}/merge", post(merge_part))
        .route("/variants", post(create_variant))
        .route("/variants/{id}", put(update_variant).delete(delete_variant))
        .route("/variants/{id}/move", post(move_variant))
        .route("/variants/{id}/cad-files", post(link_cad_file))
        .route("/cad-files/{id}", axum::routing::delete(unlink_cad_file))
        .route("/suppliers", post(create_supplier))
        .route("/suppliers/{id}", put(update_supplier).delete(delete_supplier))
        .route("/stock/book", post(book))
        .route("/stock/count", post(count))
        .route("/stock/transfer", post(transfer))
        .route("/stock/movements", get(movements))
        .route("/stock/reservations", get(stock_reservations))
        .route("/stock/below-min", get(below_min))
        .route("/stock/value", get(stock_value))
        .route("/stock/value.csv", get(stock_value_csv))
        .route("/stock/value.xlsx", get(stock_value_xlsx))
        .route("/stock/value.pdf", get(stock_value_pdf))
        .route("/stock/value.json", get(stock_value_json))
        .route("/stock/value/exports", get(stock_value_exports))
        .route("/stock/entries", post(create_stock_entry))
        .route("/stock/split-plan", post(split_plan))
        .route("/stock/book-split", post(book_split))
        .route("/stock/{id}", put(update_stock_entry).delete(delete_stock_entry))
        .route("/stock/{id}/reserve", get(reserve_info))
        .route("/stock/{id}/reserve-label", get(reserve_label))
        .route("/stock/{id}/refill", post(reserve_refill))
        .route("/sales/invoices", get(invoices_list).post(invoice_create))
        .route("/sales/invoices/{id}", get(invoice_get).put(invoice_update).delete(invoice_delete))
        .route("/sales/invoices/{id}/issue", post(invoice_issue))
        .route("/sales/invoices/{id}/paid", post(invoice_paid))
        .route("/sales/invoices/{id}/payment", post(invoice_payment))
        .route("/sales/invoices/{id}/refund", post(invoice_refund))
        .route("/sales/payments/{booking_id}/cancel", post(payment_cancel))
        .route("/sales/journal", get(journal_list))
        .route("/sales/journal/open-items", get(journal_open_items))
        .route("/sales/journal/balance", get(journal_balance))
        .route("/sales/journal/backfill", post(journal_backfill))
        .route("/sales/journal/manual", post(journal_manual))
        .route("/sales/journal/{id}/cancel", post(journal_manual_cancel))
        .route("/sales/journal/sheet", get(journal_sheet))
        .route("/sales/journal/trial-balance", get(journal_trial_balance))
        .route("/sales/accounts", get(ledger_accounts).post(chart_account_create))
        .route("/sales/accounts/export", get(chart_export))
        .route("/sales/accounts/import", post(chart_import).layer(axum::extract::DefaultBodyLimit::max(4 * 1024 * 1024)))
        .route("/sales/accounts/sync", post(chart_sync))
        .route("/sales/accounts/{id}", get(chart_account_get).put(ledger_account_set).delete(chart_account_delete))
        .route("/sales/assets", get(assets_list))
        .route("/sales/assets/depreciation", get(depreciation_preview).post(depreciation_book))
        .route("/sales/assets/{id}/disposal/preview", post(disposal_preview))
        .route("/sales/assets/{id}/disposal", post(disposal_book).layer(axum::extract::DefaultBodyLimit::max(domain::incoming::MAX_FILE + 1024 * 1024)))
        .route("/sales/assets/disposals/{id}/file", get(disposal_file))
        .route("/sales/assets/disposals/{id}/cancel", post(disposal_cancel))
        .route("/sales/euer", get(euer_report))
        .route("/sales/euer.csv", get(euer_csv))
        .route("/sales/datev/settings", get(datev_settings).put(datev_settings_save))
        .route("/sales/datev/preview", get(datev_preview))
        .route("/sales/datev/buchungsstapel.csv", get(datev_batch))
        .route("/sales/datev/stammdaten.csv", get(datev_master))
        .route("/sales/periods", get(periods_status))
        .route("/sales/periods/{periode}/summary", get(periods_summary))
        .route("/sales/periods/lock", post(periods_lock))
        .route("/sales/periods/booking-date", get(periods_booking_date))
        .route("/sales/project-results", get(project_results))
        .route("/sales/projects/{id}/result", get(project_result))
        .route("/sales/incoming", get(incoming_list).post(incoming_create).layer(axum::extract::DefaultBodyLimit::max(domain::incoming::MAX_FILE + 1024 * 1024)))
        .route("/sales/incoming/open", get(incoming_open))
        .route("/sales/we-re", get(we_re_open))
        .route("/sales/we-re/backfill", post(we_re_backfill))
        .route("/sales/we-re/settle", post(we_re_settle))
        .route("/sales/incoming/prefill", post(incoming_prefill).layer(axum::extract::DefaultBodyLimit::max(domain::incoming::MAX_FILE + 64 * 1024)))
        .route("/sales/incoming/poll", post(incoming_poll))
        .route("/sales/incoming/mails", get(incoming_mails))
        .route("/sales/incoming/mails/{id}/retry", post(incoming_mail_retry))
        .route("/sales/incoming/payments/{booking_id}/cancel", post(incoming_payment_cancel))
        .route("/sales/prepayments", get(prepayment_list).post(prepayment_book))
        .route("/sales/prepayments/{id}/cancel", post(prepayment_cancel))
        .route("/sales/incoming/{id}", get(incoming_get).put(incoming_update))
        .route("/sales/incoming/{id}/plan", get(incoming_plan))
        .route("/sales/incoming/{id}/release", post(incoming_release))
        .route("/sales/incoming/{id}/discard", post(incoming_discard))
        .route("/sales/incoming/{id}/ki-lesen", post(incoming_ai_read))
        .route("/sales/incoming/{id}/payment", post(incoming_payment))
        .route("/sales/incoming/{id}/refund", post(incoming_refund))
        .route("/sales/incoming/{id}/cancel", post(incoming_cancel))
        .route("/sales/incoming/{id}/file", get(incoming_file))
        .route("/sales/incoming/{id}/attachments", post(incoming_add_attachments).layer(axum::extract::DefaultBodyLimit::max(domain::ownreceipt::MAX_TOTAL + 1024 * 1024)))
        .route("/sales/incoming/{id}/attachments/{nr}", get(incoming_attachment))
        .route("/sales/incoming/{id}/proofs", post(incoming_add_proof).layer(axum::extract::DefaultBodyLimit::max(domain::incoming::MAX_FILE + 1024 * 1024)))
        .route("/sales/incoming/{id}/proofs/{n}/invalid", post(incoming_proof_invalid))
        .route("/sales/incoming/own", post(incoming_own).layer(axum::extract::DefaultBodyLimit::max(domain::ownreceipt::MAX_TOTAL + 1024 * 1024)))
        .route("/sales/incoming/deposit-suggestions", get(incoming_deposit_suggestions))
        .route("/sales/bank/preview", post(bank_preview).layer(axum::extract::DefaultBodyLimit::max(domain::bankimport::MAX_FILE + 1024 * 1024)))
        .route("/sales/bank/import", post(bank_import).layer(axum::extract::DefaultBodyLimit::max(domain::bankimport::MAX_FILE + 1024 * 1024)))
        .route("/sales/bank/statements", get(bank_statements))
        .route("/sales/bank/statements/{id}", get(bank_statement))
        .route("/sales/bank/statements/{id}/balance", get(bank_balance))
        .route("/sales/bank/statements/{id}/file", get(bank_file))
        .route("/sales/bank/lines", get(bank_lines))
        .route("/sales/bank/lines/{id}", get(bank_line))
        .route("/sales/bank/lines/{id}/suggestions", get(bank_suggestions))
        .route("/sales/bank/lines/{id}/plan", post(bank_plan))
        .route("/sales/bank/lines/{id}/confirm", post(bank_confirm))
        .route("/sales/bank/lines/{id}/book", post(bank_book))
        .route("/sales/bank/lines/{id}/ignore", post(bank_ignore))
        .route("/sales/bank/lines/{id}/unlink", post(bank_unlink))
        .route("/sales/bank/ledger-accounts", get(bank_ledger_accounts))
        .route("/sales/bank/ledger-accounts/{id}", put(bank_ledger_account_set))
        .route("/sales/bank/opening", get(bank_opening_proposal).post(bank_opening))
        .route("/sales/invoices/{id}/cancel", post(invoice_cancel))
        .route("/sales/invoices/{id}/pdf", get(invoice_pdf))
        .route("/sales/invoices/{id}/preview", get(invoice_preview))
        .route("/sales/invoices/{id}/mail", get(invoice_mail_prepare))
        .route("/sales/invoices/{id}/send", post(invoice_send))
        .route("/sales/offers", get(offers_list).post(offer_create))
        .route("/sales/offers/settings", get(offer_settings).put(offer_settings_save))
        .route("/sales/offers/{id}", get(offer_get).put(offer_update).delete(offer_delete))
        .route("/sales/offers/{id}/finalize", post(offer_finalize))
        .route("/sales/offers/{id}/status", post(offer_status))
        .route("/sales/offers/{id}/version", post(offer_version))
        .route("/sales/offers/{id}/invoice", post(offer_invoice))
        .route("/sales/offers/{id}/preview", get(offer_preview))
        .route("/sales/offers/{id}/pdf", get(offer_pdf))
        .route("/sales/offers/{id}/mail", get(offer_mail_prepare))
        .route("/sales/offers/{id}/send", post(offer_send))
        .route("/sales/offers/{id}/customer-ab", post(offer_customer_ab))
        .route("/sales/customer-abs", get(customer_abs_list).post(customer_ab_create))
        .route("/sales/customer-abs/settings", get(customer_ab_settings).put(customer_ab_settings_save))
        .route("/sales/customer-abs/{id}", get(customer_ab_get).put(customer_ab_update).delete(customer_ab_delete))
        .route("/sales/customer-abs/{id}/confirm", post(customer_ab_confirm))
        .route("/sales/customer-abs/{id}/cancel", post(customer_ab_cancel))
        .route("/sales/customer-abs/{id}/invoice", post(customer_ab_invoice))
        .route("/sales/customer-abs/{id}/preview", get(customer_ab_preview))
        .route("/sales/customer-abs/{id}/pdf", get(customer_ab_pdf))
        .route("/sales/customer-abs/{id}/mail", get(customer_ab_mail_prepare))
        .route("/sales/customer-abs/{id}/send", post(customer_ab_send))
        .route("/sales/customer-abs/{id}/material", get(customer_ab_material))
        .route("/sales/customer-abs/{id}/reserve", post(customer_ab_reserve))
        .route("/sales/customer-abs/{id}/release", post(customer_ab_release))
        .route("/sales/customer-abs/{id}/order-missing", post(customer_ab_order_missing))
        .route("/orders", get(list_orders).post(create_order))
        .route("/orders/{id}", put(update_order).delete(delete_order))
        .route("/orders/{id}/status", post(order_status))
        .route("/orders/{id}/receive", post(order_receive))
        .route("/orders/{id}/receipts", get(order_receipts))
        .route("/orders/receipts/{bewegung_id}/reverse", post(order_receipt_reverse))
        .route("/deliveries", get(deliveries_list))
        .route("/deliveries/open", post(delivery_open))
        .route("/deliveries/match", post(delivery_match))
        .route("/orders/{id}/archive", post(order_archive))
        .route("/orders/{id}/gerber", put(order_gerber))
        .route("/purchase-orders", get(po_list).post(po_create))
        .route("/purchase-orders/open", get(po_open))
        .route("/purchase-orders/{id}", get(po_get).put(po_update))
        .route("/purchase-orders/{id}/cancel", post(po_cancel))
        .route("/purchase-orders/{id}/preview", get(po_preview))
        .route("/purchase-orders/{id}/pdf", get(po_pdf))
        .route("/purchase-orders/{id}/mail", get(po_mail_prepare))
        .route("/purchase-orders/{id}/send", post(po_send))
        .route("/purchase-orders/{id}/finish", post(po_finish))
        .route("/order-confirmations", get(oc_list))
        .route("/order-confirmations/fetch", post(oc_fetch))
        .route("/order-confirmations/{id}", get(oc_get))
        .route("/order-confirmations/{id}/apply", post(oc_apply))
        .route("/order-confirmations/{id}/status", post(oc_status))
        .route("/order-confirmations/{id}/positions/{nr}", put(oc_assign))
        .route("/order-confirmations/{id}/attachments/{nr}", get(oc_attachment))
        .route("/projects", get(list_projects).post(create_project))
        .route("/projects/trash", get(projects_trash))
        .route("/projects/{id}", get(get_project).put(update_project).delete(delete_project))
        .route("/projects/{id}/restore", post(restore_project))
        .route("/projects/{id}/availability", get(project_availability))
        .route("/projects/{id}/summary", get(project_summary))
        .route("/projects/{id}/produce", post(project_produce))
        .route("/projects/{id}/order-missing", post(project_order_missing))
        .route("/projects/{id}/kit", get(project_kit_preview).post(project_kit))
        .route("/projects/{id}/revisions", get(project_revisions).post(project_release))
        .route("/projects/{id}/revisions/unfreeze", post(project_unfreeze))
        .route("/projects/{id}/revisions/{vid}", put(project_revision_update))
        .route("/projects/{id}/variants", get(project_variants).post(project_variant_create))
        .route("/projects/{id}/variants/{name}", put(project_variant_update).delete(project_variant_delete))
        .route("/projects/{id}/variants/{name}/snapshot", get(project_variant_snapshot))
        .route("/projects/{id}/variants/{name}/positions", get(project_variant_positions))
        .route("/projects/{id}/variants/{name}/positions/{pos}", axum::routing::delete(project_variant_position_delete))
        .route("/projects/{id}/revisions/{vid}/positions", get(project_revision_positions))
        .route("/projects/{id}/revisions/{vid}/archive", get(project_revision_archive))
        .route("/projects/{id}/gerber-zip", get(project_gerber_zip))
        .route("/projects/{id}/gerber-zip/info", get(project_gerber_info))
        .route("/projects/{id}/gerber/regenerate", post(project_gerber_regenerate))
        .route("/projects/{id}/orders", get(project_orders))
        .route("/projects/{id}/mail", get(project_mail).put(project_mail_set))
        .route("/projects/{id}/mail/folder", post(project_mail_folder))
        .route("/projects/{id}/mails", get(project_mails))
        .route("/projects/{id}/mails/{uid}", get(project_mail_read))
        .route("/projects/{id}/mails/{uid}/attachments/{nr}", get(project_mail_attachment))
        .route("/projects/{id}/revisions/{vid}/snapshot", post(project_revision_snapshot))
        .route("/projects/{id}/repo", post(project_repo_init))
        .route("/projects/{id}/firmware", get(firmware_overview))
        .route("/projects/{id}/firmware/repo", post(firmware_repo_init))
        .route("/projects/{id}/firmware/releases", get(firmware_releases).post(firmware_release))
        .route("/projects/{id}/revisions/{vid}/firmware", get(firmware_compatible))
        // files attached to releases (hardware revisions, firmware releases)
        .merge(crate::releasefiles::http::routes())
        // the project wiki (Markdown pages in wiki/ of the project folder)
        .merge(crate::projectwiki::http::routes())
        .route("/projects/{id}/parent", put(project_move))
        .route("/projects/{id}/photo", post(project_photo).layer(axum::extract::DefaultBodyLimit::max(domain::photos::MAX_BYTES + 64 * 1024)))
        .route("/projects/{id}/folder", post(project_folder_create))
        .route(
            "/projects/{id}/folder-zip",
            post(project_folder_zip).layer(axum::extract::DefaultBodyLimit::max(domain::projectzip::UPLOAD_MAX as usize + 64 * 1024)),
        )
        .route("/open-kicad", post(open_kicad))
        .route("/open-gerbview", post(open_gerbview))
        .route("/open-solidcraft", post(open_solidcraft))
        .route("/board3d", get(board3d))
        .route("/board3d/refresh", post(board3d_refresh))
        .route("/gerbers", get(gerbers))
        .route("/projects/{id}/bom", post(project_bom).layer(axum::extract::DefaultBodyLimit::max(kicad_body_limit())))
        .route("/projects/{id}/assign", post(project_assign))
        .route("/positions", post(create_position))
        .route("/positions/{id}", put(update_position).delete(delete_position))
        .route("/search", get(do_search))
        .route("/scan/resolve", post(scan_resolve))
        .route("/scan", post(scan).layer(axum::extract::DefaultBodyLimit::max(domain::scan::MAX_BYTES)))
        .route("/boxes", get(boxes))
        .route("/boxes/kinds", get(box_kinds))
        .route("/boxes/kinds/{id}/offers", get(box_offers).post(box_offer_create))
        .route("/boxes/kinds/offers/{id}", put(box_offer_update).delete(box_offer_delete))
        .route("/boxes/{id}/contents", get(box_contents))
        .route("/boxes/{id}/projects", get(box_projects))
        .route("/boxes/{id}/raster", put(box_raster))
        .route("/boxes/{id}/reserve", put(box_reserve))
        .route("/packages", get(packages))
        .route("/packages/families", get(package_families))
        .route("/packages/families/rename", post(package_family_rename))
        .route("/packages/family", post(package_family_set))
        .route("/addresses", get(addresses))
        .route("/knowledge", get(knowledge))
        .route("/knowledge/topics", get(knowledge_topics))
        .route("/knowledge/topics/rename", post(knowledge_topic_rename))
        .route("/knowledge/topic", post(knowledge_topic_set))
        .route("/knowledge/page", get(knowledge_page_by_title))
        .route("/knowledge/preview", post(knowledge_preview))
        .route("/knowledge/{id}/html", get(knowledge_page))
        .route("/knowledge/{id}", put(knowledge_save))
        .route("/printers", get(printers_list))
        .route("/printers/media", get(printers_media))
        .route("/printers/media/import", post(printers_media_import))
        .route("/printers/discover", get(printers_discover))
        .route("/printers/status", post(printers_status))
        .route("/printers/check", post(printers_check))
        // several labels (compartments of a box) at up to 300 dpi: more than the 2 MB default
        .route("/printers/print", post(printers_print))
        .route("/printers/{id}/area", get(printers_area))
        .route("/printers/media/{id}/area", get(medium_area))
        .route("/printers/media/{id}/preview", post(medium_preview))
        .route("/printers/{id}/preview", post(printer_preview))
        .route("/labels/{table}/{id}", get(labels_list))
        .route("/labels/{table}/{id}/{art}", put(label_save).delete(label_delete))
        .route("/t/{table}", post(generic_create))
        .route("/t/{table}/{id}", get(generic_get).put(generic_update).delete(generic_delete))
        .route("/photos/{id}", get(photo).put(photo_update).delete(photo_delete))
        .route(
            "/photos/{kind}/{id}",
            get(photo_list).post(photo_add).layer(axum::extract::DefaultBodyLimit::max(domain::photos::MAX_BYTES + 64 * 1024)),
        )
        .route("/photos/{kind}/{id}/main", put(photo_main))
        .route("/files", get(files))
        .route("/files/zip", get(files_zip))
        .route("/files/stored", get(files_stored))
        .route("/files/local", get(files_local))
        .route("/files/dav", get(files_dav))
        .route("/ai/endpoints", get(ai_endpoints))
        .route("/ai/test", post(ai_test))
        .route("/ai/models", post(ai_models))
        .route("/ai/vision-test", post(ai_vision_test))
        .route("/ai/chat", post(ai_chat).layer(axum::extract::DefaultBodyLimit::max(24 * 1024 * 1024)))
        .route("/ai/ocr", post(ai_ocr).layer(axum::extract::DefaultBodyLimit::max(12 * 1024 * 1024)))
        .route("/ai/store-in", post(ai_store_in))
        .route("/ai/store-in/check", post(ai_store_in_check))
        .route("/ai/transfer", post(ai_transfer))
        .route("/ai/transfer/check", post(ai_transfer_check))
        // what ElagER spent on Claude (`aichat::costs`) and the organization's figures
        .route("/ai/costs", get(ai_costs))
        .route("/ai/costs/org", get(ai_costs_org))
        .route("/ai/conversations", get(ai_conversations).post(ai_conversation_new))
        .route("/ai/conversations/{id}", get(ai_conversation).put(ai_conversation_save).delete(ai_conversation_delete))
        .route("/camera/stream", get(camera_stream))
        .route("/camera/tabs", get(camera_tabs))
        .route("/ui/frame", post(ui_frame).layer(axum::extract::DefaultBodyLimit::max(crate::uihub::FRAME_MAX + 64 * 1024)))
        .route("/files/upload", post(files_upload).layer(axum::extract::DefaultBodyLimit::max(crate::files::UPLOAD_MAX + 64 * 1024)))
        .route("/files/model", get(files_model))
        .route("/files/sc", get(files_sc))
        .route("/files/sc/thumb", get(files_sc_thumb))
        .route("/audit", get(audit))
        .route("/admin/status", get(crate::cliapi::admin_status))
        .route("/admin/reload", post(crate::cliapi::admin_reload))
        .route("/folder-locks", get(folder_locks))
        .route("/company", get(company_get).post(company_save))
        .route("/company/versions", get(company_versions))
        .route("/company/period-lock", post(company_period_lock))
        .route("/validate", get(validate_numbers))
        .route("/validate/report", get(validate_report))
        .route("/company/accounts", get(company_accounts).post(company_account_set))
        .route("/company/accounts/import", post(company_accounts_import).layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024)))
        .route("/company/accounts/{id}", axum::routing::delete(company_account_delete))
        .route("/company/bank-accounts", get(company_banks).post(company_bank_save))
        .route("/addresses/{id}/bank-accounts", get(address_banks).post(address_bank_save))
        .route("/addresses/{id}/emails", get(address_emails).put(address_emails_save))
        .route("/company/{id}", get(company_one).delete(company_delete))
        .route(
            "/company/{id}/logo",
            get(company_logo).post(company_logo_set).delete(company_logo_delete).layer(axum::extract::DefaultBodyLimit::max(domain::sales_company::LOGO_MAX + 64 * 1024)),
        )
        .route("/settings", get(settings_get))
        .route("/settings/{file}", put(settings_put))
        .route("/settings/test-db", post(settings_test_db))
        .route("/settings/mail/test", post(settings_test_mail))
        .route("/mail-accounts", get(mail_accounts_list).post(mail_account_save))
        .route("/mail-accounts/{id}", axum::routing::delete(mail_account_delete))
        .route("/mail-accounts/{id}/test", post(mail_account_test))
        .route("/fs", get(fs_list))
        .route("/me/password", post(me_password))
        .route("/me/profile", get(me_profile).put(me_profile_save))
        .route("/me/mail-account", get(me_mail_account).put(me_mail_account_save))
        .route("/me/mail-account/password", post(me_mail_account_password))
        .route("/mail-footer", get(mail_footer_get).put(mail_footer_save))
        .route("/users", get(users_list).post(users_create))
        .route("/users/{id}", put(users_update))
        .route("/users/{id}/password", post(users_password))
        .route("/roles", get(roles_list).post(roles_create))
        .route("/roles/{id}", put(roles_update).delete(roles_delete))
        // the mail app (crate::mailapp), right `mail`
        .merge(crate::mailapp::api::routes())
        // supplier interfaces (crate::shops): DigiKey, Mouser
        .merge(crate::shops::http::routes())
        // Unknown API paths answer as JSON, not with the GUI page.
        .fallback(|| async {
            (axum::http::StatusCode::NOT_FOUND, Json(json!({"error": "Unbekannter API-Pfad"})))
        })
        .layer(axum::middleware::from_fn_with_state(state.clone(), auth))
        // before any login: these check the session themselves
        .route("/login", post(login))
        .route("/logout", post(logout))
        .route("/me", get(me))
        // workstation sessions of elager-cli (bearer secret, checked by the handlers)
        .route("/cli/login", post(crate::cliapi::login))
        .route("/cli/session", get(crate::cliapi::session))
        .route("/cli/renew", post(crate::cliapi::renew))
        .route("/cli/logout", post(crate::cliapi::logout))
        // project folder locks: own auth like /dav (HTTP Basic, session, token)
        .route("/folder-lock", axum::routing::any(crate::dav::folder_lock));
    Router::new()
        .nest("/api", api)
        // add_photo sends pictures as base64 (10 MiB → about 13.4 MiB)
        .route(
            "/mcp",
            post(crate::mcp::http_handler).get(crate::mcp::http_get).layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
        // WebSockets: the GUI tab (auth in its first message) and MCP for AI clients
        .route("/api/ui/ws", get(ui_ws))
        // live view of the workstation cameras (MJPEG in a page of its own)
        .route("/camera", get(camera_page))
        .route("/mcp/ws", get(crate::mcp::ws_handler))
        // events for AI clients (Server-Sent Events): new requests from the GUI
        .route("/mcp/events", get(crate::mcp::events_handler))
        // WebDAV on the document roots (own auth: Basic, cookie, token; streams PUT bodies itself)
        .route("/dav", axum::routing::any(crate::dav::handle).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/dav/", axum::routing::any(crate::dav::handle).layer(axum::extract::DefaultBodyLimit::disable()))
        .route("/dav/{*rest}", axum::routing::any(crate::dav::handle).layer(axum::extract::DefaultBodyLimit::disable()))
        // git smart HTTP of the library and the project folders (own auth like /dav; streams bodies itself)
        .route("/git/{*rest}", axum::routing::any(crate::githttp::dispatch).layer(axum::extract::DefaultBodyLimit::disable()))
        // KiCad HTTP library (read-only; own auth: KiCad key, token, session, local)
        .merge(crate::kicadhttp::routes())
        .fallback(crate::web::static_handler)
        .layer(axum::middleware::from_fn_with_state(state.clone(), guard))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

/// GUI tab for the AI's remote control; the token comes in the first message.
async fn ui_ws(State(st): State<Shared>, headers: HeaderMap, ws: axum::extract::ws::WebSocketUpgrade) -> Response {
    // Browser tabs only, and only from the page this instance serves itself:
    // the loopback leniency of `origin_allowed` would let any local web page in.
    if !same_origin(&headers) {
        return (StatusCode::FORBIDDEN, Json(json!({"error": "Fernsteuerung nur von der eigenen Oberfläche"}))).into_response();
    }
    // a logged-in tab needs no token in its hello and is its user's tab
    let cookie = crate::auth::cookie_value(&headers);
    let session = match &cookie {
        Some(id) => st.auth.lookup(&st.db, id).await,
        None => None,
    };
    // the session id only with a session (a passive tab ends with its logout)
    let session_id = cookie.filter(|_| session.is_some());
    // live frames come as binary messages up to 1 MiB; text stays limited in serve_tab
    ws.max_message_size(crate::uihub::WS_MESSAGE_MAX).max_frame_size(crate::uihub::WS_MESSAGE_MAX).on_upgrade(move |socket| crate::uihub::serve_tab(st, socket, session, session_id))
}

#[derive(Deserialize)]
struct FrameQ {
    /// The tab's client id (from its welcome message).
    client: u64,
    /// The snapshot command it answers.
    cmd: u64,
    /// The one-time key sent with that command.
    key: String,
}

/// A camera picture (JPEG, or PNG when asked) a GUI tab took for the AI's `camera_snapshot`.
async fn ui_frame(State(st): State<Shared>, Query(q): Query<FrameQ>, body: axum::body::Body) -> R<J> {
    crate::uihub::allowed(&st).map_err(|e| DomainError::Conflict(e.into()))?;
    // the body is read only for a pending command of that tab with its key
    st.ui.frame_expected(q.client, q.cmd, &q.key).map_err(|e| DomainError::Invalid(e.into()))?;
    let jpeg = axum::body::to_bytes(body, crate::uihub::FRAME_MAX)
        .await
        .map_err(|_| DomainError::Invalid("Bild zu groß".into()))?;
    st.ui.add_frame(q.client, q.cmd, &q.key, jpeg).map_err(|e| DomainError::Invalid(e.into()))?;
    Ok(ok())
}

#[derive(Deserialize)]
struct StreamQ {
    /// `all`: all cameras of the tab combined; or a camera index. Default: the camera the
    /// user picked as the main picture (`camera_selected`), else all.
    camera: Option<String>,
    /// The tab (default: the visible own tab used last with a camera on).
    client: Option<u64>,
}

/// Most live viewers open at once, all streams together (each holds a task; the tab uploads
/// once per stream however many watch).
const CAMERA_STREAMS: usize = 16;
/// Separates the pictures of the MJPEG answer.
const MJPEG_BOUNDARY: &str = "elagerframe";
/// A live view without a new frame this long writes the last one again (finds viewers that left).
const STREAM_HEARTBEAT: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 200 } else { 3000 });
/// A live view without any frame this long ends (the page connects again).
const STREAM_SILENCE: std::time::Duration = std::time::Duration::from_millis(if cfg!(test) { 2000 } else { 30_000 });

/// One MJPEG part as chunks: head, the picture (shared by all viewers, not copied), CRLF.
fn mjpeg_part(jpeg: axum::body::Bytes) -> Vec<axum::body::Bytes> {
    let head = format!("--{MJPEG_BOUNDARY}\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n", jpeg.len());
    vec![head.into(), jpeg, axum::body::Bytes::from_static(b"\r\n")]
}

/// Tabs with a camera on, of all users (the live page lets another station pick one).
async fn camera_tabs(State(st): State<Shared>, User(u): User) -> R<J> {
    crate::uihub::allowed(&st).map_err(|e| DomainError::Conflict(e.into()))?;
    Ok(Json(json!({"tabs": st.ui.camera_tabs(&u.user)})))
}

/// Live view of a tab's cameras as MJPEG (`multipart/x-mixed-replace`, one JPEG per
/// part), which an `<img>` shows as video. Any authenticated caller may watch any camera
/// tab (several stations at once); without `client` the caller's own camera tab comes first
/// (session user, else `X-ElageR-User` or the default user). A slow viewer only skips
/// frames itself: each keeps just the latest one. Ends when
/// the tab goes or switches the camera off, and when the instance shuts down.
async fn camera_stream(State(st): State<Shared>, User(u): User, Query(q): Query<StreamQ>) -> Response {
    if let Err(e) = crate::uihub::allowed(&st) {
        return (StatusCode::CONFLICT, Json(json!({"error": e}))).into_response();
    }
    // without camera: the one the user picked as the main picture in the camera window, else all
    let cam = match q.camera.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        None => None,
        Some(c) => match crate::uihub::StreamCam::parse(Some(c)) {
            Some(cam) => Some(cam),
            None => return (StatusCode::BAD_REQUEST, Json(json!({"error": format!("camera: all oder 0 bis {}", crate::uihub::FRAMES_MAX - 1)}))).into_response(),
        },
    };
    static STREAMS: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    let Ok(permit) = STREAMS.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(CAMERA_STREAMS))).clone().try_acquire_owned() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "Zu viele offene Kamera-Livebilder"}))).into_response();
    };
    let shutdown = crate::instance::shutdown_watch();
    if *shutdown.borrow() {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"error": "ElagER wird beendet"}))).into_response();
    }
    let viewer = match st.ui.watch_stream(q.client, &u.user, cam) {
        Ok(v) => v,
        Err(e) => return (StatusCode::NOT_FOUND, Json(json!({"error": e.to_string()}))).into_response(),
    };
    let name = match viewer.cam {
        crate::uihub::StreamCam::All => viewer.cameras.join(" | "),
        crate::uihub::StreamCam::One(i) => viewer.cameras.get(i as usize).cloned().unwrap_or_default(),
    };
    let client = viewer.client;
    let since = tokio::time::Instant::now();
    let body = futures_util::stream::unfold((viewer, shutdown, permit, since), |(mut viewer, mut shutdown, permit, mut last_frame)| async move {
        use axum::body::Bytes;
        loop {
            let chunks = tokio::select! {
                changed = viewer.rx.changed() => {
                    if changed.is_err() {
                        return None; // the tab went or switched the camera off
                    }
                    last_frame = tokio::time::Instant::now();
                    let Some(jpeg) = viewer.rx.borrow_and_update().clone() else { continue };
                    mjpeg_part(jpeg)
                }
                // the instance stops: end the answer, or the graceful shutdown waits for it
                _ = shutdown.wait_for(|stop| *stop) => return None,
                // no frame for a while (camera stalled): write anyway, so a viewer that left is
                // noticed (the write fails) and counted off; give up after a long silence
                _ = tokio::time::sleep(STREAM_HEARTBEAT) => {
                    if last_frame.elapsed() >= STREAM_SILENCE {
                        return None;
                    }
                    match viewer.rx.borrow().clone() {
                        // the last picture again: a valid part for any MJPEG reader
                        Some(jpeg) => mjpeg_part(jpeg),
                        // nothing shown yet: an empty line in the preamble, which readers skip
                        None => vec![Bytes::from_static(b"\r\n")],
                    }
                }
            };
            return Some((futures_util::stream::iter(chunks.into_iter().map(Ok::<_, std::convert::Infallible>)), (viewer, shutdown, permit, last_frame)));
        }
    });
    use futures_util::StreamExt;
    let body = body.flatten();
    let mut res = axum::body::Body::from_stream(body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, axum::http::HeaderValue::from_str(&format!("multipart/x-mixed-replace; boundary={MJPEG_BOUNDARY}")).unwrap());
    h.insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    // a reverse proxy (nginx) must pass each picture on at once instead of buffering
    h.insert("x-accel-buffering", axum::http::HeaderValue::from_static("no"));
    h.insert("x-elager-client", client.into());
    // camera names may hold any characters: percent-encoded
    let name = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC).to_string();
    if let Ok(v) = axum::http::HeaderValue::from_str(&name) {
        h.insert("x-elager-camera", v);
    }
    res
}

/// The live page (`/camera`): the MJPEG stream full-size on a dark background, for any
/// browser or VS Code's Simple Browser. With the login on, a visitor without session
/// goes to the login first; with a token, the page takes the one the GUI stored.
/// The live page is static and holds no data: it is always served. A redirect to
/// the login would fire on every link opened from outside the browser (an editor,
/// a mail), since the SameSite=Strict session cookie is not sent on such a
/// navigation; the page's own same-origin requests send it and handle a 401.
async fn camera_page() -> Response {
    (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")],
        include_str!("camera_page.html"),
    )
        .into_response()
}

async fn info(State(st): State<Shared>, access: Access, headers: HeaderMap) -> R<J> {
    // the logged-in user's personal mailbox, else the account of the purpose
    let me = person_of(&st, &access).await.unwrap_or_default();
    let mail = mail_status(&st, domain::mail_accounts::RECHNUNGSVERSAND, &me).await;
    let mail_po = mail_status(&st, domain::mail_accounts::BESTELLUNGEN, &me).await;
    let mail_an = mail_status(&st, domain::mail_accounts::ANGEBOTE, &me).await;
    let s = st.db.schema().await;
    Ok(Json(json!({
        "app": "ElageR",
        "version": env!("CARGO_PKG_VERSION"),
        "build": crate::buildinfo::json(),
        "backend": st.db.backend,
        "backend_name": st.db.backend.name(),
        "db": st.db.display_url,
        "readonly": st.db.readonly,
        "elela_db_version": s.elela_version,
        "is_elela": s.is_elela(),
        "elager_ddl_version": s.elager_ddl_version,
        "tables": s.tables.len(),
        "default_user": st.default_user,
        "ai_readonly": st.ai_readonly,
        "ini_path": st.ini_path,
        "files_enabled": st.files.enabled(),
        // a SearXNG address is set ([KI] Suche): the datasheet search can be offered
        "search_enabled": crate::settings::ElagerIni::load(st.elager_ini.clone()).is_ok_and(|i| crate::websearch::base(&i).is_ok()),
        // downloading a datasheet from an address: allowed for this caller, database writable
        "fetch_enabled": !st.db.readonly && server_tools_allowed(&st, &access, &[crate::auth::Right::Teile]).is_ok(),
        "manuals_enabled": st.files.handbuch.is_some(),
        // invoices: folder ready, font found (path) or why not
        "invoices_enabled": st.files.invoice_root.is_some(),
        // e-mail (SMTP: the mail account of the purpose, else [Mail] of elager.ini): set up,
        // and the sender; never user or password. "mail" sends invoices, "mail_bestellungen" purchase orders, "mail_angebote" offers
        "mail": {"configured": mail.configured, "relay": mail.relay, "absender": mail.absender, "konto": mail.konto},
        "mail_bestellungen": {"configured": mail_po.configured, "relay": mail_po.relay, "absender": mail_po.absender, "konto": mail_po.konto},
        "mail_angebote": {"configured": mail_an.configured, "relay": mail_an.relay, "absender": mail_an.absender, "konto": mail_an.konto},
        "invoice_font": match crate::domain::invoicepdf::font_status() {
            Ok(d) => json!({"ok": true, "ordner": d}),
            Err(e) => json!({"ok": false, "fehler": e}),
        },
        // the upload writes onto the server: locally or with a token, not read-only
        "upload_enabled": st.files.handbuch.is_some() && !st.db.readonly && server_tools_allowed(&st, &access, &[crate::auth::Right::Teile]).is_ok(),
        // project folder as ZIP: configured (ProjektRoot), and allowed for this caller
        "project_zip_configured": st.files.project_root.is_some(),
        "project_zip_enabled": st.files.project_root.is_some() && !st.db.readonly && server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte]).is_ok(),
        // why a configured ProjektRoot is unusable (None: not configured at all, or fine)
        "project_zip_reason": st.files.project_root_error,
        // project folders as git repositories at /git/projects/<id>.git (server mode with ProjektRoot)
        "project_git": crate::projectgit::active(&st.files),
        // clone URL of the users' own KiCad libraries (server mode, else null)
        "library_git_url": st.files.library.as_ref().map(|_| library_git_url(&st, &headers)),
        // state of the server checkout (ok / behind with the last error), for logged-in callers
        "library_status": st.files.library.as_ref().filter(|_| !matches!(access, Access::Open)).map(|l| l.status()),
        // ElagER runs on this machine: desktop actions (open in KiCad) make sense
        "local": st.loopback_only,
        // reachable from other machines without token and without users: the GUI warns
        "open_network": open_network(&st).await,
        // the read key (photo URLs for the AI) only for token clients: a session
        // user would keep it after logout or being disabled
        "read_token": st.token.as_ref().filter(|_| matches!(access, Access::Token)).map(|_| st.read_token.clone()),
        "exe_path": std::env::current_exe().ok().map(|p| p.display().to_string()),
    })))
}

/// Address of the library repository as the client reached ElagER (its Host;
/// behind the proxy the scheme it reports); only the path without a Host header.
fn library_git_url(st: &AppState, headers: &HeaderMap) -> String {
    server_url(st, headers, crate::library::URL_PATH)
}

/// `path` on this server as the client reached it (its Host; behind the proxy
/// the scheme it reports); only the path without a usable Host header.
pub fn server_url(st: &AppState, headers: &HeaderMap, path: &str) -> String {
    let get = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).map(|v| v.split(',').next().unwrap_or("").trim().to_string()).filter(|v| !v.is_empty());
    let proxied = st.auth.behind_proxy;
    let host = get("host");
    let https = st.auth.tls || (proxied && get("x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https")));
    let ok_host = host.filter(|h| h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']')));
    match ok_host {
        Some(h) => format!("{}://{h}{path}", if https { "https" } else { "http" }),
        None => path.to_string(),
    }
}

async fn overview(State(st): State<Shared>) -> R<misc::Overview> {
    Ok(Json(misc::overview(&st.db).await?))
}

async fn types(State(st): State<Shared>) -> R<Vec<parts::TypeNode>> {
    Ok(Json(parts::type_tree(&st.db).await?))
}

async fn list_parts(State(st): State<Shared>, Query(f): Query<parts::PartFilter>) -> R<domain::Page> {
    Ok(Json(parts::list_parts(&st.db, &f).await?))
}

async fn get_part(State(st): State<Shared>, access: Access, Path(id): Path<i64>) -> R<parts::PartDetail> {
    let mut d = parts::part_detail(&st.db, id).await?;
    if !sees_sales(&access) {
        domain::ab_reservation::redact_rows(&mut d.varianten);
    }
    Ok(Json(d))
}

/// Order confirmations and customers are sales data (`/sales` needs the right
/// `einstellungen`): a logged-in user without it sees reserved quantities only.
fn sees_sales(access: &Access) -> bool {
    !matches!(access, Access::Session(u) if !u.may(crate::auth::Right::Einstellungen))
}

#[derive(Deserialize)]
struct ReservationsQ {
    variant_id: i64,
}

/// What confirmed order confirmations reserve of a variant and what is free
/// (`null` when nothing is reserved).
async fn stock_reservations(State(st): State<Shared>, access: Access, Query(q): Query<ReservationsQ>) -> R<Option<domain::ab_reservation::VariantReservation>> {
    let mut r = domain::ab_reservation::of_variant(&st.db, q.variant_id).await?;
    if !sees_sales(&access) {
        if let Some(r) = r.as_mut() {
            r.redact();
        }
    }
    Ok(Json(r))
}

/// ECAD data per variant (symbol, footprints of its package, 3D models). The
/// local KiCad libraries are only consulted where server tools are allowed.
async fn get_part_cad(State(st): State<Shared>, access: Access, Path(id): Path<i64>) -> R<crate::domain::ecad::PartCad> {
    let resolve = server_tools_allowed(&st, &access, PATH_RIGHTS).is_ok();
    Ok(Json(crate::domain::ecad::part_cad(&st.db, &st.files, id, resolve).await?))
}

#[derive(Deserialize)]
struct LinkCad {
    path: String,
    #[serde(default)]
    bemerkung: Option<String>,
}

/// Links a CAD file (STEP, SolidCraft, GLB …) directly to a variant (`elager_cad`).
async fn link_cad_file(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<LinkCad>) -> R<J> {
    let id = crate::domain::cadfiles::link(&st.db, &a, id, &b.path, b.bemerkung.as_deref()).await?;
    Ok(Json(json!({"id": id})))
}

async fn unlink_cad_file(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    crate::domain::cadfiles::unlink(&st.db, &a, id).await?;
    Ok(ok())
}

async fn create_part(State(st): State<Shared>, User(a): User, Json(b): Json<J>) -> R<J> {
    let id = parts::create_part(&st.db, &a, data_from_json(&b)?).await?;
    Ok(Json(json!({"id": id})))
}

async fn update_part(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    parts::update_part(&st.db, &a, id, data_from_json(&b)?).await?;
    Ok(ok())
}

async fn delete_part(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    parts::delete_part(&st.db, &a, id).await?;
    Ok(ok())
}

async fn create_variant(State(st): State<Shared>, User(a): User, Json(b): Json<J>) -> R<J> {
    let id = parts::create_variant(&st.db, &a, data_from_json(&b)?).await?;
    Ok(Json(json!({"id": id})))
}

async fn update_variant(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    parts::update_variant(&st.db, &a, id, data_from_json(&b)?).await?;
    Ok(ok())
}

async fn delete_variant(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    parts::delete_variant(&st.db, &a, id).await?;
    Ok(ok())
}

#[derive(Deserialize)]
struct MoveReq {
    bauteil_id: i64,
}

async fn move_variant(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<MoveReq>) -> R<parts::Moved> {
    Ok(Json(parts::move_variant(&st.db, &a, id, b.bauteil_id).await?))
}

async fn merge_part(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<MoveReq>) -> R<Vec<parts::Moved>> {
    Ok(Json(parts::merge_part(&st.db, &a, id, b.bauteil_id).await?))
}

async fn create_supplier(State(st): State<Shared>, User(a): User, Json(b): Json<J>) -> R<J> {
    let id = parts::upsert_supplier(&st.db, &a, None, data_from_json(&b)?).await?;
    Ok(Json(json!({"id": id})))
}

async fn update_supplier(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    parts::upsert_supplier(&st.db, &a, Some(id), data_from_json(&b)?).await?;
    Ok(ok())
}

async fn delete_supplier(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    parts::delete_supplier(&st.db, &a, id).await?;
    Ok(ok())
}

async fn book(State(st): State<Shared>, User(a): User, access: Access, Json(b): Json<stock::Booking>) -> R<stock::BookingResult> {
    Ok(Json(stock::book_checked(&st.db, &a, &b, sees_sales(&access)).await?))
}

/// The split a booking in would get (home place up to its maximum, rest into the
/// reserve store), without booking.
async fn split_plan(State(st): State<Shared>, User(a): User, Json(b): Json<SplitReq>) -> R<domain::reserve::Plan> {
    Ok(Json(domain::reserve::plan(&st.db, &a, &b.booking, &b.split).await?))
}

#[derive(Deserialize)]
struct SplitReq {
    #[serde(flatten)]
    booking: stock::Booking,
    #[serde(flatten)]
    split: domain::reserve::SplitOptions,
}

/// Books in, split between home place and reserve store.
async fn book_split(State(st): State<Shared>, User(a): User, Json(b): Json<SplitReq>) -> R<domain::reserve::SplitResult> {
    Ok(Json(domain::reserve::book_split(&st.db, &a, &b.booking, &b.split).await?))
}

/// A reserve place with its home place and the suggested refill.
async fn reserve_info(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::reserve::ReserveInfo> {
    let i = domain::reserve::info(&st.db, id).await?.ok_or_else(|| domain::not_found(format!("Lagereintrag #{id} nicht gefunden")))?;
    Ok(Json(i))
}

#[derive(Deserialize)]
struct ReserveLabelQ {
    menge: Option<f64>,
}

/// The reserve label of a place as the print dialog fills it in (art, title, rows, note, code).
async fn reserve_label(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<ReserveLabelQ>) -> R<domain::render::Job> {
    Ok(Json(domain::reserve::label_job(&st.db, id, q.menge).await?))
}

#[derive(Deserialize)]
struct RefillReq {
    #[serde(default)]
    quantity: Option<f64>,
}

/// Moves pieces from a reserve place onto its home place (default: the suggestion).
async fn reserve_refill(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<RefillReq>) -> R<J> {
    let (x, y) = domain::reserve::refill(&st.db, &a, id, b.quantity).await?;
    Ok(Json(json!({"from": x, "to": y})))
}

#[derive(Deserialize)]
struct BoxReserveReq {
    reservelager: bool,
}

/// Flags a box as reserve store (or no longer).
async fn box_reserve(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<BoxReserveReq>) -> R<J> {
    domain::reserve::set_box(&st.db, &a, id, b.reservelager).await?;
    Ok(ok())
}

#[derive(Deserialize)]
struct CountReq {
    bauteilkiste_id: i64,
    quantity: f64,
    reason: Option<String>,
    /// the stock the user saw while counting: refused (409) if the place holds another now
    #[serde(default)]
    expected: Option<f64>,
}

async fn count(State(st): State<Shared>, User(a): User, Json(b): Json<CountReq>) -> R<J> {
    let r = stock::set_count_seen(&st.db, &a, b.bauteilkiste_id, b.quantity, b.reason, b.expected).await?;
    Ok(Json(json!({"booking": r})))
}

#[derive(Deserialize)]
struct TransferReq {
    from_bauteilkiste_id: i64,
    to_kiste_id: i64,
    quantity: f64,
    to_lagernr: Option<String>,
    /// the whole stock (0 too) moves the entry itself if the target has no place yet
    #[serde(default)]
    whole_place: bool,
}

async fn transfer(State(st): State<Shared>, User(a): User, Json(b): Json<TransferReq>) -> R<J> {
    let (x, y) = stock::transfer_place(&st.db, &a, b.from_bauteilkiste_id, b.to_kiste_id, b.quantity, b.to_lagernr, b.whole_place).await?;
    Ok(Json(json!({"from": x, "to": y})))
}

#[derive(Deserialize)]
struct LimitQ {
    limit: Option<i64>,
    /// also journal rows without a change (confirmed counts, PMMenge 0)
    #[serde(default)]
    with_zero: bool,
}

async fn movements(State(st): State<Shared>, Query(q): Query<LimitQ>) -> R<Vec<crate::db::Row>> {
    Ok(Json(stock::recent_movements(&st.db, q.limit.unwrap_or(200), q.with_zero).await?))
}

async fn below_min(State(st): State<Shared>) -> R<Vec<crate::db::Row>> {
    Ok(Json(stock::below_minimum(&st.db).await?))
}

/// Inventory list: `kiste` (0 = places without box), `filter` (`ohne_preis`,
/// `nicht_gezaehlt`), `seit` (cutoff date `YYYY-MM-DD` for `nicht_gezaehlt`).
#[derive(Deserialize)]
struct InventoryQ {
    kiste: Option<i64>,
    filter: Option<String>,
    seit: Option<String>,
}

async fn load_inventory(db: &Db, q: &InventoryQ) -> anyhow::Result<domain::stockvalue::Inventory> {
    use domain::stockvalue as sv;
    let since = sv::parse_since(q.seit.as_deref())?;
    sv::inventory(db, sv::Scope::from_box(q.kiste), sv::Filter::parse(q.filter.as_deref())?, since.as_deref()).await
}

async fn stock_value(State(st): State<Shared>, Query(q): Query<InventoryQ>) -> R<domain::stockvalue::Inventory> {
    Ok(Json(load_inventory(&st.db, &q).await?))
}

/// A download of the inventory list with its header of evidence; every file
/// sent is logged with its SHA-256 (`elager_inventur_export`), the hash also
/// in the header `X-ElageR-Sha256`.
async fn inventory_download(st: &AppState, method: &axum::http::Method, actor: &domain::Actor, q: &InventoryQ, format: domain::inventurnachweis::Format) -> Result<Response, ApiError> {
    use domain::stockvalue as sv;
    // HEAD (axum answers it with the GET handler) delivers no file: nothing to produce or log
    if *method == axum::http::Method::HEAD {
        return Ok(([(header::CONTENT_TYPE, format.mime())], ()).into_response());
    }
    let since = sv::parse_since(q.seit.as_deref())?;
    let filter = sv::Filter::parse(q.filter.as_deref())?;
    let f = domain::inventurnachweis::export(&st.db, actor, sv::Scope::from_box(q.kiste), filter, since.as_deref(), format).await?;
    Ok((
        [
            (header::CONTENT_TYPE, format.mime().to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{}\"", f.name)),
            (header::HeaderName::from_static("x-elager-sha256"), f.sha256.clone()),
        ],
        f.bytes,
    )
        .into_response())
}

async fn stock_value_csv(State(st): State<Shared>, method: axum::http::Method, User(a): User, Query(q): Query<InventoryQ>) -> Result<Response, ApiError> {
    inventory_download(&st, &method, &a, &q, domain::inventurnachweis::Format::Csv).await
}

async fn stock_value_xlsx(State(st): State<Shared>, method: axum::http::Method, User(a): User, Query(q): Query<InventoryQ>) -> Result<Response, ApiError> {
    inventory_download(&st, &method, &a, &q, domain::inventurnachweis::Format::Xlsx).await
}

async fn stock_value_pdf(State(st): State<Shared>, method: axum::http::Method, User(a): User, Query(q): Query<InventoryQ>) -> Result<Response, ApiError> {
    inventory_download(&st, &method, &a, &q, domain::inventurnachweis::Format::Pdf).await
}

async fn stock_value_json(State(st): State<Shared>, method: axum::http::Method, User(a): User, Query(q): Query<InventoryQ>) -> Result<Response, ApiError> {
    inventory_download(&st, &method, &a, &q, domain::inventurnachweis::Format::Json).await
}

#[derive(Deserialize)]
struct ExportsQ {
    limit: Option<i64>,
}

/// The export log of the inventory list, newest first.
async fn stock_value_exports(State(st): State<Shared>, Query(q): Query<ExportsQ>) -> R<Vec<crate::db::Row>> {
    Ok(Json(domain::inventurnachweis::exports(&st.db, q.limit.unwrap_or(100)).await?))
}

#[derive(Deserialize)]
struct NewEntry {
    variante_id: i64,
    kiste_id: i64,
    #[serde(default)]
    lagernr: Option<String>,
    #[serde(default)]
    mengemin: Option<f64>,
    #[serde(default)]
    bezeichnung: Option<String>,
}

/// Empty storage place for a variant (no booking).
async fn create_stock_entry(State(st): State<Shared>, User(a): User, Json(b): Json<NewEntry>) -> R<J> {
    let id = stock::create_entry(&st.db, &a, b.variante_id, b.kiste_id, b.lagernr, b.mengemin, b.bezeichnung).await?;
    Ok(Json(json!({"id": id})))
}

async fn delete_stock_entry(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    let (text, warnung) = stock::delete_entry(&st.db, &a, id).await?;
    Ok(Json(json!({"ok": true, "deleted": text, "warnung": warnung})))
}

async fn update_stock_entry(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    stock::update_entry(&st.db, &a, id, data_from_json(&b)?).await?;
    Ok(ok())
}

// ---------------------------------------------------------------------------
// Sales: invoices (docs/ANGEBOT-RECHNUNG.md, phase R1)
// ---------------------------------------------------------------------------

pub(crate) fn invoice_store(st: &AppState) -> Result<domain::invoice::Store, ApiError> {
    match &st.files.invoice_root {
        Some(root) => Ok(domain::invoice::Store { root: root.clone() }),
        None => Err(DomainError::Conflict("Kein Rechnungsordner eingerichtet (--invoice-dir, [Dateien] Rechnungen): Ausstellen nicht möglich".into()).into()),
    }
}

async fn invoices_list(State(st): State<Shared>, Query(f): Query<domain::invoice::ListFilter>) -> R<Vec<domain::invoice::ListRow>> {
    Ok(Json(domain::invoice::list(&st.db, &f).await?))
}

async fn invoice_create(State(st): State<Shared>, User(a): User, Json(b): Json<domain::invoice::NewDraft>) -> R<J> {
    Ok(Json(json!({"id": domain::invoice::create_draft(&st.db, &a, &b).await?})))
}

async fn invoice_get(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::invoice::Invoice> {
    Ok(Json(domain::invoice::get(&st.db, id).await?))
}

async fn invoice_update(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::invoice::DraftPatch>) -> R<domain::invoice::Invoice> {
    domain::invoice::update_draft(&st.db, &a, id, &b).await?;
    Ok(Json(domain::invoice::get(&st.db, id).await?))
}

async fn invoice_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::invoice::delete_draft(&st.db, &a, id).await?;
    Ok(ok())
}

/// Issuing and cancelling are never implicit: the request must say `confirm: true`.
#[derive(Deserialize)]
struct Confirm {
    #[serde(default)]
    confirm: bool,
}

fn confirmed(c: &Confirm, what: &str) -> Result<(), ApiError> {
    match c.confirm {
        true => Ok(()),
        false => Err(domain::invalid(format!("{what} braucht die ausdrückliche Bestätigung (confirm: true)")).into()),
    }
}

async fn invoice_issue(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(c): Json<Confirm>) -> R<domain::invoice::Issued> {
    let a = acting(&st, &access, a).await;
    confirmed(&c, "Ausstellen")?;
    let store = invoice_store(&st)?;
    Ok(Json(domain::invoice::issue(&st.db, &store, &a, id).await?))
}

async fn invoice_cancel(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(c): Json<Confirm>) -> R<domain::invoice::Issued> {
    let a = acting(&st, &access, a).await;
    confirmed(&c, "Stornieren")?;
    let store = invoice_store(&st)?;
    Ok(Json(domain::invoice::cancel(&st.db, &store, &a, id).await?))
}

/// "Bezahlt": the full open balance, nothing else (amount, cash discount and
/// fees go through `/payment`).
#[derive(Deserialize)]
struct FullPayment {
    #[serde(default)]
    confirm: bool,
    am: Option<chrono::NaiveDate>,
    konto: Option<String>,
    betrag: Option<serde_json::Value>,
    skonto: Option<serde_json::Value>,
    gebuehr: Option<serde_json::Value>,
}

async fn invoice_paid(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(p): Json<FullPayment>) -> R<domain::invoice::Invoice> {
    confirmed(&Confirm { confirm: p.confirm }, "Zahlung buchen")?;
    if p.betrag.is_some() || p.skonto.is_some() || p.gebuehr.is_some() {
        return Err(domain::invalid(domain::journal::FULL_ONLY).into());
    }
    domain::journal::record_payment(&st.db, &a, id, &domain::journal::PaymentInput::full(p.am, p.konto)).await?;
    Ok(Json(domain::invoice::get(&st.db, id).await?))
}

/// "Zahlung erfassen": amount, own account, cash discount, fees; bookings are final.
#[derive(Deserialize)]
struct PaymentBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    payment: domain::journal::PaymentInput,
}

async fn invoice_payment(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(p): Json<PaymentBody>) -> R<domain::invoice::Invoice> {
    confirmed(&Confirm { confirm: p.confirm }, "Zahlung buchen")?;
    domain::invoice::mark_paid(&st.db, &a, id, &p.payment).await?;
    Ok(Json(domain::invoice::get(&st.db, id).await?))
}

/// "Guthaben erstatten": the customer's credit back (open point 10); bookings are final.
#[derive(Deserialize)]
struct RefundBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    refund: domain::journal::RefundInput,
}

async fn invoice_refund(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(p): Json<RefundBody>) -> R<domain::invoice::Invoice> {
    confirmed(&Confirm { confirm: p.confirm }, "Guthaben erstatten")?;
    domain::journal::refund(&st.db, &a, id, &p.refund).await?;
    Ok(Json(domain::invoice::get(&st.db, id).await?))
}

#[derive(Deserialize)]
struct PaymentCancel {
    #[serde(default)]
    confirm: bool,
    am: Option<chrono::NaiveDate>,
}

/// Reverses one payment (all its bookings); answers with the invoice.
async fn payment_cancel(State(st): State<Shared>, User(a): User, Path(booking_id): Path<i64>, Json(c): Json<PaymentCancel>) -> R<domain::invoice::Invoice> {
    confirmed(&Confirm { confirm: c.confirm }, "Zahlung stornieren")?;
    let r = domain::journal::cancel_payment(&st.db, &a, booking_id, c.am).await?;
    Ok(Json(domain::invoice::get(&st.db, r.rechnung_id).await?))
}

// ---------------------------------------------------------------------------
// Journal (docs/BUCHHALTUNG.md, phase J1)
// ---------------------------------------------------------------------------

async fn journal_list(State(st): State<Shared>, Query(f): Query<domain::journal::ListFilter>) -> R<Vec<domain::journal::Booking>> {
    Ok(Json(domain::journal::list(&st.db, &f).await?))
}

#[derive(Deserialize)]
struct OpenItemsQuery {
    adr_id: Option<i64>,
}

async fn journal_open_items(State(st): State<Shared>, Query(q): Query<OpenItemsQuery>) -> R<Vec<domain::journal::OpenItem>> {
    Ok(Json(domain::journal::open_items(&st.db, q.adr_id).await?))
}

#[derive(Deserialize)]
struct BalanceQuery {
    konto: String,
    adr_id: Option<i64>,
    von: Option<chrono::NaiveDate>,
    bis: Option<chrono::NaiveDate>,
}

async fn journal_balance(State(st): State<Shared>, Query(q): Query<BalanceQuery>) -> R<domain::journal::AccountBalance> {
    Ok(Json(domain::journal::account_balance(&st.db, &q.konto, q.adr_id, q.von, q.bis).await?))
}

/// A manual booking (`domain::ledger::post_manual`) with `confirm: true`.
#[derive(Deserialize)]
struct ManualBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::ledger::ManualInput,
}

async fn journal_manual(State(st): State<Shared>, User(a): User, Json(b): Json<ManualBody>) -> R<domain::journal::Booking> {
    confirmed(&Confirm { confirm: b.confirm }, "Manuelle Buchung")?;
    Ok(Json(domain::ledger::post_manual(&st.db, &a, &b.input).await?))
}

#[derive(Deserialize)]
struct ManualCancelBody {
    #[serde(default)]
    confirm: bool,
    am: Option<chrono::NaiveDate>,
    grund: Option<String>,
}

/// Reverses a manual booking (own receipt) by a mirrored booking.
async fn journal_manual_cancel(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<ManualCancelBody>) -> R<domain::journal::Booking> {
    confirmed(&Confirm { confirm: b.confirm }, "Storno der Buchung")?;
    Ok(Json(domain::ledger::cancel_manual(&st.db, &a, id, b.am, b.grund.as_deref()).await?))
}

async fn journal_sheet(State(st): State<Shared>, Query(f): Query<domain::ledger::SheetFilter>) -> R<domain::ledger::Sheet> {
    Ok(Json(domain::ledger::account_sheet(&st.db, &f).await?))
}

#[derive(Deserialize)]
struct TrialQuery {
    periode: Option<String>,
    jahr: Option<i32>,
}

async fn journal_trial_balance(State(st): State<Shared>, Query(q): Query<TrialQuery>) -> R<domain::ledger::TrialBalance> {
    Ok(Json(domain::ledger::trial_balance(&st.db, q.periode.as_deref(), q.jahr).await?))
}

async fn ledger_accounts(State(st): State<Shared>, Query(f): Query<domain::ledger::AccountFilter>) -> R<Vec<domain::ledger::Account>> {
    Ok(Json(domain::ledger::accounts(&st.db, &f).await?))
}

/// Changes an account of the chart (J7, `domain::chart::update`): a missing
/// key stays, `null` clears.
async fn ledger_account_set(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::chart::AccountUpdate>) -> R<domain::ledger::Account> {
    Ok(Json(domain::chart::update(&st.db, &a, id, &b).await?))
}

async fn chart_account_get(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::ledger::Account> {
    Ok(Json(domain::chart::get(&st.db, id).await?))
}

/// A new own account (origin eigen).
async fn chart_account_create(State(st): State<Shared>, User(a): User, Json(b): Json<domain::chart::NewAccount>) -> R<domain::ledger::Account> {
    Ok(Json(domain::chart::create(&st.db, &a, &b).await?))
}

/// Deletes an own account without bookings (others: deactivate).
async fn chart_account_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::chart::delete(&st.db, &a, id).await?;
    Ok(Json(json!({"deleted": id})))
}

#[derive(Deserialize)]
struct ChartExportQ {
    kontenrahmen: Option<String>,
}

/// The accounts of a chart as CSV (the format of the import).
async fn chart_export(State(st): State<Shared>, Query(q): Query<ChartExportQ>) -> Result<Response, ApiError> {
    let (chart, csv) = domain::chart::export_csv(&st.db, q.kontenrahmen.as_deref()).await?;
    let name = format!("kontenrahmen-{}.csv", chart.to_lowercase().replace(|c: char| !c.is_ascii_alphanumeric(), "_"));
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        ],
        csv,
    )
        .into_response())
}

#[derive(Deserialize)]
struct ChartImportB {
    csv: String,
    #[serde(flatten)]
    o: domain::chart::ImportOptions,
}

/// Imports a chart CSV: a preview (`dry_run`, default) or the import.
async fn chart_import(State(st): State<Shared>, User(a): User, Json(b): Json<ChartImportB>) -> R<domain::chart::ImportReport> {
    Ok(Json(domain::chart::import_csv(&st.db, &a, &b.csv, &b.o).await?))
}

/// Aligns a chart with the shipped template: a preview unless `anwenden`.
async fn chart_sync(State(st): State<Shared>, User(a): User, Json(b): Json<domain::chart::SyncOptions>) -> R<domain::chart::SyncReport> {
    Ok(Json(domain::chart::sync(&st.db, &a, &b).await?))
}

async fn assets_list(State(st): State<Shared>) -> R<Vec<domain::fixedassets::Asset>> {
    Ok(Json(domain::fixedassets::list(&st.db).await?))
}

#[derive(Deserialize)]
struct DepreciationQuery {
    jahr: i32,
}

/// What the depreciation run of a year would book (nothing written).
async fn depreciation_preview(State(st): State<Shared>, Query(q): Query<DepreciationQuery>) -> R<domain::fixedassets::Depreciation> {
    Ok(Json(domain::fixedassets::preview(&st.db, q.jahr).await?))
}

#[derive(Deserialize)]
struct DepreciationBody {
    #[serde(default)]
    confirm: bool,
    jahr: i32,
}

/// Books the depreciation of a year (explicit, `confirm: true`).
async fn depreciation_book(State(st): State<Shared>, User(a): User, Json(b): Json<DepreciationBody>) -> R<domain::fixedassets::Depreciation> {
    confirmed(&Confirm { confirm: b.confirm }, "AfA buchen")?;
    Ok(Json(domain::fixedassets::book(&st.db, &a, b.jahr).await?))
}

/// What disposing of an asset would book (nothing written; JSON of `disposal::Input`).
async fn disposal_preview(State(st): State<Shared>, Path(id): Path<i64>, Json(b): Json<domain::disposal::Input>) -> R<domain::disposal::Plan> {
    Ok(Json(domain::disposal::preview(&st.db, id, &b).await?))
}

#[derive(Deserialize)]
struct DisposalBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::disposal::Input,
}

/// Books the disposal of an asset (explicit): multipart with `felder` (JSON
/// of `disposal::Input` plus `confirm: true`) and an optional file `datei`
/// (receipt, police report).
async fn disposal_book(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, mut form: axum::extract::Multipart) -> R<domain::disposal::Plan> {
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let bad = |e: axum::extract::multipart::MultipartError| DomainError::Invalid(format!("Upload abgebrochen: {}", e.body_text()));
    let (mut felder, mut file) = (None, None);
    while let Some(field) = form.next_field().await.map_err(bad)? {
        match field.name().unwrap_or("") {
            "felder" => felder = Some(field.text().await.map_err(bad)?),
            "datei" => {
                let name = field.file_name().unwrap_or("beleg").to_string();
                let bytes = field.bytes().await.map_err(bad)?;
                if !bytes.is_empty() {
                    file = Some(domain::incoming::NewFile { name, bytes: bytes.to_vec() });
                }
            }
            other => return Err(domain::invalid(format!("Unbekanntes Formularfeld „{other}“ (felder, datei)")).into()),
        }
    }
    let felder = felder.ok_or_else(|| domain::invalid("felder fehlt"))?;
    let body: DisposalBody = serde_json::from_str(&felder).map_err(|e| domain::invalid(format!("felder: {e}")))?;
    confirmed(&Confirm { confirm: body.confirm }, "Anlagenabgang buchen")?;
    Ok(Json(domain::disposal::book(&st.db, &a, id, &body.input, file).await?))
}

/// The file of a disposal (receipt, police report).
async fn disposal_file(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let (name, typ, bytes) = domain::disposal::file(&st.db, id).await?;
    stored_file(name, typ, bytes)
}

#[derive(Deserialize)]
struct DisposalCancelBody {
    #[serde(default)]
    confirm: bool,
    am: Option<chrono::NaiveDate>,
}

/// Reverses a direct disposal (explicit): the asset is active again.
async fn disposal_cancel(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<DisposalCancelBody>) -> R<domain::disposal::Disposal> {
    confirmed(&Confirm { confirm: b.confirm }, "Anlagenabgang stornieren")?;
    Ok(Json(domain::disposal::cancel(&st.db, &a, id, b.am).await?))
}

async fn euer_report(State(st): State<Shared>, Query(f): Query<domain::euer::Filter>) -> R<domain::euer::Euer> {
    Ok(Json(domain::euer::report(&st.db, &f).await?))
}

async fn euer_csv(State(st): State<Shared>, Query(f): Query<domain::euer::Filter>) -> Result<Response, ApiError> {
    let e = domain::euer::report(&st.db, &f).await?;
    let name = format!("euer-{}-bis-{}.csv", e.von, e.bis);
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\"")),
        ],
        domain::euer::csv(&e),
    )
        .into_response())
}

/// Period of the DATEV export (`JJJJ-MM-TT`; empty: the fiscal year of today).
#[derive(Deserialize)]
struct DatevQuery {
    von: Option<String>,
    bis: Option<String>,
}

impl DatevQuery {
    fn dates(&self) -> Result<(Option<chrono::NaiveDate>, Option<chrono::NaiveDate>), ApiError> {
        let d = |k: &str, v: &Option<String>| -> Result<Option<chrono::NaiveDate>, ApiError> {
            match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                None => Ok(None),
                Some(s) => chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").map(Some).map_err(|_| domain::invalid(format!("{k}: Datum JJJJ-MM-TT erwartet")).into()),
            }
        };
        Ok((d("von", &self.von)?, d("bis", &self.bis)?))
    }
}

async fn datev_settings(State(st): State<Shared>) -> R<domain::datev::Settings> {
    Ok(Json(domain::datev::settings(&st.db).await?))
}

async fn datev_settings_save(State(st): State<Shared>, User(a): User, Json(b): Json<J>) -> R<domain::datev::Settings> {
    Ok(Json(domain::datev::save_settings(&st.db, &a, &b).await?))
}

async fn datev_preview(State(st): State<Shared>, User(a): User, Query(q): Query<DatevQuery>) -> R<domain::datev::Summary> {
    let (von, bis) = q.dates()?;
    Ok(Json(domain::datev::summary(&st.db, &a, von, bis).await?))
}

/// A DATEV file: Windows-1252, as download. The content is never logged.
fn datev_file(f: domain::datev::File) -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/csv; charset=windows-1252".to_string()),
            (header::CONTENT_DISPOSITION, content_disposition("attachment", &f.name)),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        f.bytes,
    )
        .into_response()
}

async fn datev_batch(State(st): State<Shared>, User(a): User, Query(q): Query<DatevQuery>) -> Result<Response, ApiError> {
    let (von, bis) = q.dates()?;
    Ok(datev_file(domain::datev::batch(&st.db, &a, von, bis).await?))
}

async fn datev_master(State(st): State<Shared>, User(a): User, Query(q): Query<DatevQuery>) -> Result<Response, ApiError> {
    let (von, bis) = q.dates()?;
    Ok(datev_file(domain::datev::master_data(&st.db, &a, von, bis).await?))
}

async fn periods_status(State(st): State<Shared>) -> R<domain::periods::Status> {
    Ok(Json(domain::periods::status(&st.db).await?))
}

async fn periods_summary(State(st): State<Shared>, Path(periode): Path<String>) -> R<domain::periods::Summary> {
    Ok(Json(domain::periods::summary(&st.db, &periode).await?))
}

#[derive(Deserialize)]
struct BookingDateQ {
    datum: chrono::NaiveDate,
}

/// Where an automatic booking of that date lands (a locked month: the first open one).
async fn periods_booking_date(State(st): State<Shared>, Query(q): Query<BookingDateQ>) -> R<domain::periods::BookingDate> {
    Ok(Json(domain::periods::booking_date(&st.db, q.datum).await?))
}

#[derive(Deserialize)]
struct LockBody {
    #[serde(default)]
    confirm: bool,
    periode: String,
}

/// Locks a month for good (GUI only: no MCP tool, concept J3).
async fn periods_lock(State(st): State<Shared>, User(a): User, Json(b): Json<LockBody>) -> R<domain::periods::Status> {
    confirmed(&Confirm { confirm: b.confirm }, "Festschreiben")?;
    Ok(Json(domain::periods::lock(&st.db, &a, &b.periode).await?))
}

/// Period and sorting of the result per project (`domain::projectresult`).
#[derive(Deserialize)]
struct ResultQuery {
    von: Option<chrono::NaiveDate>,
    bis: Option<chrono::NaiveDate>,
    sort: Option<String>,
    aufsteigend: Option<bool>,
}

/// Result per project: all projects with documents in the period (read only, right like the bookkeeping).
async fn project_results(State(st): State<Shared>, Query(q): Query<ResultQuery>) -> R<domain::projectresult::Overview> {
    let f = domain::projectresult::Filter { von: q.von, bis: q.bis };
    let s = domain::projectresult::Sort { sort: q.sort, aufsteigend: q.aufsteigend };
    Ok(Json(domain::projectresult::overview(&st.db, &f, &s).await?))
}

/// Result of one project with its documents.
async fn project_result(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<ResultQuery>) -> R<domain::projectresult::ProjectResult> {
    let f = domain::projectresult::Filter { von: q.von, bis: q.bis };
    Ok(Json(domain::projectresult::project(&st.db, id, &f).await?))
}

/// Books what invoices issued before the journal lack; idempotent. Explicit only.
async fn journal_backfill(State(st): State<Shared>, User(a): User, Json(c): Json<Confirm>) -> R<domain::journal::BackfillReport> {
    confirmed(&c, "Nachbuchen")?;
    Ok(Json(domain::journal::backfill(&st.db, &a).await?))
}

// ---------------------------------------------------------------------------
// Incoming documents (docs/BUCHHALTUNG.md, phase J2)
// ---------------------------------------------------------------------------

async fn incoming_list(State(st): State<Shared>, Query(f): Query<domain::incoming::ListFilter>) -> R<Vec<domain::incoming::IncomingDoc>> {
    Ok(Json(domain::incoming::list(&st.db, &f).await?))
}

async fn incoming_open(State(st): State<Shared>, Query(q): Query<OpenItemsQuery>) -> R<Vec<domain::incoming::OpenPayable>> {
    Ok(Json(domain::incoming::open_payables(&st.db, q.adr_id).await?))
}

async fn incoming_get(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::incoming::IncomingDoc> {
    Ok(Json(domain::incoming::get(&st.db, id).await?))
}

async fn incoming_plan(State(st): State<Shared>, Path(id): Path<i64>, Query(o): Query<domain::incoming::ReleaseOptions>) -> R<domain::incoming::ReleasePlan> {
    Ok(Json(domain::incoming::release_plan_with(&st.db, id, &o).await?))
}

#[derive(Deserialize)]
struct IncomingFileQ {
    name: String,
}

/// What a file says (supplier, numbers, amounts) – nothing is stored.
async fn incoming_prefill(State(st): State<Shared>, Query(q): Query<IncomingFileQ>, body: axum::body::Body) -> R<domain::incoming::Prefill> {
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let max = domain::incoming::MAX_FILE;
    let bytes = axum::body::to_bytes(body, max + 1)
        .await
        .map_err(|_| DomainError::Invalid(format!("Die Datei ist zu groß (höchstens {} MB) oder die Übertragung brach ab", max >> 20)))?;
    let ocr = crate::belegocr::auto(&st.elager_ini, None).await;
    Ok(Json(domain::incoming::prefill_with(&st.db, &q.name, &bytes, ocr.as_ref()).await?))
}

/// Captures a document (status neu, nothing booked): multipart with `felder`
/// (JSON object of the fields), optionally `datei` (PDF/XML/picture) and
/// `vorbefuellen` (`true`: what the file says fills the fields not sent).
async fn incoming_create(State(st): State<Shared>, User(a): User, mut form: axum::extract::Multipart) -> R<domain::incoming::IncomingDoc> {
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let bad = |e: axum::extract::multipart::MultipartError| DomainError::Invalid(format!("Upload abgebrochen: {}", e.body_text()));
    let mut felder = serde_json::Map::new();
    let mut file = None;
    let mut prefill = false;
    while let Some(field) = form.next_field().await.map_err(bad)? {
        match field.name().unwrap_or("") {
            "felder" => {
                let t = field.text().await.map_err(bad)?;
                felder = match serde_json::from_str::<J>(&t).map_err(|e| domain::invalid(format!("felder: {e}")))? {
                    J::Object(m) => m,
                    _ => return Err(domain::invalid("felder: JSON-Objekt erwartet").into()),
                };
            }
            "vorbefuellen" => prefill = field.text().await.map_err(bad)?.trim() == "true",
            "datei" => {
                let name = field.file_name().unwrap_or("beleg").to_string();
                let bytes = field.bytes().await.map_err(bad)?;
                file = Some(domain::incoming::NewFile { name, bytes: bytes.to_vec() });
            }
            other => return Err(domain::invalid(format!("Unbekanntes Formularfeld „{other}“ (felder, datei, vorbefuellen)")).into()),
        }
    }
    let ocr = match (prefill, &file) {
        (true, Some(_)) => crate::belegocr::auto(&st.elager_ini, None).await,
        _ => None,
    };
    Ok(Json(domain::incoming::create_with(&st.db, &a, &felder, file, prefill, ocr.as_ref()).await?))
}

/// Creates an own receipt or a contribution in kind (v37) with its PDF: field
/// `felder` (JSON of `ownreceipt::Input` plus `art` = eigenbeleg |
/// einlagebeleg and `confirm: true`), files `anhang` (any number, the private
/// receipts). Status neu: nothing is booked before the release.
async fn incoming_own(State(st): State<Shared>, User(a): User, mut form: axum::extract::Multipart) -> R<domain::incoming::IncomingDoc> {
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let bad = |e: axum::extract::multipart::MultipartError| DomainError::Invalid(format!("Upload abgebrochen: {}", e.body_text()));
    let mut felder = None;
    let mut files = Vec::new();
    while let Some(field) = form.next_field().await.map_err(bad)? {
        match field.name().unwrap_or("") {
            "felder" => felder = Some(field.text().await.map_err(bad)?),
            "anhang" => {
                let name = field.file_name().unwrap_or("anhang").to_string();
                let bytes = field.bytes().await.map_err(bad)?;
                files.push(domain::incoming::NewFile { name, bytes: bytes.to_vec() });
            }
            other => return Err(domain::invalid(format!("Unbekanntes Formularfeld „{other}“ (felder, anhang)")).into()),
        }
    }
    let felder = felder.ok_or_else(|| domain::invalid("felder fehlt"))?;
    let body: OwnReceiptBody = serde_json::from_str(&felder).map_err(|e| domain::invalid(format!("felder: {e}")))?;
    confirmed(&Confirm { confirm: body.confirm }, if body.art == domain::incoming::KIND_DEPOSIT { "Einlagebeleg erstellen" } else { "Eigenbeleg erstellen" })?;
    let store = invoice_store(&st)?;
    Ok(Json(domain::ownreceipt::create(&st.db, &store, &a, &body.art, &body.input, files).await?))
}

/// Adds attachments to a new own receipt or contribution (files `anhang`,
/// any number; field `confirm` = true). The rendered PDF stays as it is.
async fn incoming_add_attachments(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, mut form: axum::extract::Multipart) -> R<domain::incoming::IncomingDoc> {
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let bad = |e: axum::extract::multipart::MultipartError| DomainError::Invalid(format!("Upload abgebrochen: {}", e.body_text()));
    let mut confirm = false;
    let mut files = Vec::new();
    while let Some(field) = form.next_field().await.map_err(bad)? {
        match field.name().unwrap_or("") {
            "confirm" => confirm = field.text().await.map_err(bad)?.trim() == "true",
            "anhang" => {
                let name = field.file_name().unwrap_or("anhang").to_string();
                let bytes = field.bytes().await.map_err(bad)?;
                files.push(domain::incoming::NewFile { name, bytes: bytes.to_vec() });
            }
            other => return Err(domain::invalid(format!("Unbekanntes Formularfeld „{other}“ (confirm, anhang)")).into()),
        }
    }
    confirmed(&Confirm { confirm }, "Anhänge hinzufügen")?;
    Ok(Json(domain::ownreceipt::add_attachments(&st.db, &a, id, files).await?))
}

/// Adds a late proof (v53) to a document that is neu or released: multipart
/// with `nachweis` (one file), optional `bemerkung` and `confirm` = true.
/// Nothing replaces or deletes a proof (no such route); a wrong one is
/// marked invalid ([`incoming_proof_invalid`]).
async fn incoming_add_proof(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, mut form: axum::extract::Multipart) -> R<domain::incoming::IncomingDoc> {
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let bad = |e: axum::extract::multipart::MultipartError| DomainError::Invalid(format!("Upload abgebrochen: {}", e.body_text()));
    let (mut confirm, mut file, mut note) = (false, None, None);
    while let Some(field) = form.next_field().await.map_err(bad)? {
        match field.name().unwrap_or("") {
            "confirm" => confirm = field.text().await.map_err(bad)?.trim() == "true",
            "bemerkung" => note = Some(field.text().await.map_err(bad)?),
            "nachweis" => {
                if file.is_some() {
                    return Err(domain::invalid("Je Aufruf ein Nachweis (Feld nachweis nur einmal)").into());
                }
                let name = field.file_name().unwrap_or("nachweis").to_string();
                let bytes = field.bytes().await.map_err(bad)?;
                file = Some(domain::incoming::NewFile { name, bytes: bytes.to_vec() });
            }
            other => return Err(domain::invalid(format!("Unbekanntes Formularfeld „{other}“ (confirm, nachweis, bemerkung)")).into()),
        }
    }
    confirmed(&Confirm { confirm }, "Nachweis nachreichen")?;
    let file = file.ok_or_else(|| domain::invalid("Keine Datei angegeben (Feld nachweis)"))?;
    Ok(Json(domain::receiptproof::add(&st.db, &a, id, file, note.as_deref()).await?))
}

#[derive(Deserialize)]
struct ProofInvalidBody {
    #[serde(default)]
    grund: String,
    #[serde(default)]
    confirm: bool,
}

/// Marks late proof N`n` of a document invalid (reason required, once; the file stays).
async fn incoming_proof_invalid(State(st): State<Shared>, User(a): User, Path((id, n)): Path<(i64, i64)>, Json(b): Json<ProofInvalidBody>) -> R<domain::incoming::IncomingDoc> {
    confirmed(&Confirm { confirm: b.confirm }, "Nachweis als ungültig markieren")?;
    Ok(Json(domain::receiptproof::mark_invalid(&st.db, &a, id, n, &b.grund).await?))
}

#[derive(Deserialize)]
struct OwnReceiptBody {
    art: String,
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::ownreceipt::Input,
}

#[derive(Deserialize)]
struct SuggestionQuery {
    projekt_id: Option<i64>,
}

/// Lines for a contribution from stock movements (see `ownreceipt::suggestions`).
async fn incoming_deposit_suggestions(State(st): State<Shared>, Query(q): Query<SuggestionQuery>) -> R<Vec<domain::ownreceipt::Suggestion>> {
    Ok(Json(domain::ownreceipt::suggestions(&st.db, q.projekt_id).await?))
}

/// Changes a document while it is neu: the keys sent (null clears).
#[derive(Deserialize)]
struct AiReadBody {
    /// also overwrite filled fields (else they are only reported)
    #[serde(default)]
    ueberschreiben: bool,
}

/// „Mit KI lesen“: the AI reads the document's file (status neu) and fills its
/// empty fields; nothing is booked.
async fn incoming_ai_read(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<AiReadBody>) -> R<crate::belegocr::Reread> {
    Ok(Json(crate::belegocr::reread(&st.db, &a, &st.elager_ini, id, b.ueberschreiben).await?))
}

async fn incoming_update(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<serde_json::Map<String, J>>) -> R<domain::incoming::IncomingDoc> {
    Ok(Json(domain::incoming::update(&st.db, &a, id, &b).await?))
}

#[derive(Deserialize)]
struct ReleaseBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    options: domain::incoming::ReleaseOptions,
}

async fn incoming_release(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<ReleaseBody>) -> R<domain::incoming::Booked> {
    confirmed(&Confirm { confirm: b.confirm }, "Eingangsbeleg freigeben und buchen")?;
    Ok(Json(domain::incoming::release_with(&st.db, &a, id, &b.options).await?))
}

// ---------------------------------------------------------------------------
// Goods received not invoiced (Wareneingang ohne Rechnung, WE/RE, v43)
// ---------------------------------------------------------------------------

async fn we_re_open(State(st): State<Shared>, Query(f): Query<domain::we_re::Filter>) -> R<domain::we_re::OpenList> {
    Ok(Json(domain::we_re::open_list(&st.db, &f).await?))
}

#[derive(Deserialize)]
struct WeReBackfillBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::we_re::BackfillInput,
}

/// Lists (dry_run, the default) or books (dry_run=false with confirm=true) the
/// WE/RE bookings past receipts lack.
async fn we_re_backfill(State(st): State<Shared>, User(a): User, Json(b): Json<WeReBackfillBody>) -> R<domain::we_re::BackfillReport> {
    if !b.input.dry_run {
        confirmed(&Confirm { confirm: b.confirm }, "WE/RE nachbuchen")?;
    }
    Ok(Json(domain::we_re::backfill(&st.db, &a, &b.input).await?))
}

#[derive(Deserialize)]
struct WeReSettleBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::we_re::SettleInput,
}

/// Clears open WE/RE of chosen receipts against their goods account (WE/RE ausgleichen).
async fn we_re_settle(State(st): State<Shared>, User(a): User, Json(b): Json<WeReSettleBody>) -> R<domain::we_re::SettleReport> {
    confirmed(&Confirm { confirm: b.confirm }, "WE/RE ausgleichen")?;
    Ok(Json(domain::we_re::settle(&st.db, &a, &b.input).await?))
}

async fn incoming_discard(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(c): Json<Confirm>) -> R<domain::incoming::IncomingDoc> {
    confirmed(&c, "Eingangsbeleg verwerfen")?;
    Ok(Json(domain::incoming::discard(&st.db, &a, id).await?))
}

#[derive(Deserialize)]
struct IncomingPaymentBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    payment: domain::incoming::PaymentInput,
}

async fn incoming_payment(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(p): Json<IncomingPaymentBody>) -> R<domain::incoming::Booked> {
    confirmed(&Confirm { confirm: p.confirm }, "Zahlung buchen")?;
    Ok(Json(domain::incoming::record_payment(&st.db, &a, id, &p.payment).await?))
}

/// "Erstattung erhalten": money back from the supplier (credit note, over-payment).
#[derive(Deserialize)]
struct IncomingRefundBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    refund: domain::incoming::RefundInput,
}

async fn incoming_refund(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(p): Json<IncomingRefundBody>) -> R<domain::incoming::Booked> {
    confirmed(&Confirm { confirm: p.confirm }, "Erstattung buchen")?;
    Ok(Json(domain::incoming::record_refund(&st.db, &a, id, &p.refund).await?))
}

async fn incoming_payment_cancel(State(st): State<Shared>, User(a): User, Path(booking_id): Path<i64>, Json(c): Json<PaymentCancel>) -> R<domain::incoming::Booked> {
    confirmed(&Confirm { confirm: c.confirm }, "Zahlung stornieren")?;
    Ok(Json(domain::incoming::cancel_payment(&st.db, &a, booking_id, c.am).await?))
}

/// Prepayments to suppliers (Vorkasse, v49).
async fn prepayment_list(State(st): State<Shared>, Query(f): Query<domain::prepayment::Filter>) -> R<Vec<domain::prepayment::Prepayment>> {
    Ok(Json(domain::prepayment::list(&st.db, &f).await?))
}

#[derive(Deserialize)]
struct PrepaymentBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::prepayment::Input,
}

/// Books a prepayment (on an order, an order number or a document).
async fn prepayment_book(State(st): State<Shared>, User(a): User, Json(p): Json<PrepaymentBody>) -> R<domain::prepayment::Recorded> {
    confirmed(&Confirm { confirm: p.confirm }, "Vorkasse buchen")?;
    Ok(Json(domain::prepayment::record(&st.db, &a, &p.input).await?))
}

/// Reverses a prepayment as a whole (its reclassification, payment and fee).
async fn prepayment_cancel(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(c): Json<PaymentCancel>) -> R<domain::prepayment::Recorded> {
    confirmed(&Confirm { confirm: c.confirm }, "Vorkasse stornieren")?;
    Ok(Json(domain::prepayment::cancel(&st.db, &a, id, c.am).await?))
}

async fn incoming_cancel(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(c): Json<PaymentCancel>) -> R<domain::incoming::Booked> {
    confirmed(&Confirm { confirm: c.confirm }, "Eingangsbeleg stornieren")?;
    Ok(Json(domain::incoming::cancel(&st.db, &a, id, c.am).await?))
}

/// The stored file: PDF inline, everything else as download (never rendered).
async fn incoming_file(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let (name, typ, bytes) = domain::incoming::file(&st.db, id).await?;
    stored_file(name, typ, bytes)
}

/// A further file of a document (v37: the private receipts of a contribution …).
async fn incoming_attachment(State(st): State<Shared>, Path((id, nr)): Path<(i64, i64)>) -> Result<Response, ApiError> {
    let (name, typ, bytes) = domain::incoming::attachment(&st.db, id, nr).await?;
    stored_file(name, typ, bytes)
}

/// A statement file from a multipart form: `datei` plus the text fields `konto`, `bankkonto_id` and `ueberspringen`.
async fn bank_form(mut form: axum::extract::Multipart) -> Result<(String, Vec<u8>, domain::bank::ImportInput), ApiError> {
    let bad = |e: axum::extract::multipart::MultipartError| DomainError::Invalid(format!("Upload abgebrochen: {}", e.body_text()));
    let (mut file, mut input) = (None, domain::bank::ImportInput::default());
    while let Some(field) = form.next_field().await.map_err(bad)? {
        match field.name().unwrap_or("") {
            "datei" => {
                let name = field.file_name().unwrap_or("kontoauszug").to_string();
                let bytes = field.bytes().await.map_err(bad)?;
                if bytes.len() > domain::bankimport::MAX_FILE {
                    return Err(domain::invalid(format!("Die Datei ist zu groß (höchstens {} MB)", domain::bankimport::MAX_FILE >> 20)).into());
                }
                file = Some((name, bytes.to_vec()));
            }
            "konto" => input.konto = Some(field.text().await.map_err(bad)?).filter(|t| !t.trim().is_empty()),
            "bankkonto_id" => {
                let t = field.text().await.map_err(bad)?;
                input.bankkonto_id = match t.trim() {
                    "" => None,
                    t => Some(t.parse().map_err(|_| domain::invalid(format!("bankkonto_id „{t}“ ist keine Zahl")))?),
                };
            }
            // places (0-based, comma separated) of possible duplicates to skip
            "ueberspringen" => {
                let t = field.text().await.map_err(bad)?;
                for x in t.split(',').map(str::trim).filter(|x| !x.is_empty()) {
                    input.ueberspringen.push(x.parse().map_err(|_| domain::invalid(format!("ueberspringen: „{x}“ ist keine Zeilennummer")))?);
                }
            }
            other => return Err(domain::invalid(format!("Unbekanntes Formularfeld „{other}“ (datei, konto, bankkonto_id, ueberspringen)")).into()),
        }
    }
    let (name, bytes) = file.ok_or_else(|| domain::invalid("datei fehlt: Kontoauszug (CAMT, MT940) oder PayPal-CSV wählen"))?;
    Ok((name, bytes, input))
}

/// What a statement file holds and which payment account fits – nothing is stored.
async fn bank_preview(State(st): State<Shared>, form: axum::extract::Multipart) -> R<domain::bank::Preview> {
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let (name, bytes, _) = bank_form(form).await?;
    Ok(Json(domain::bank::preview(&st.db, &name, &bytes).await?))
}

/// Imports a statement file (stored unchanged); lines known already are skipped.
async fn bank_import(State(st): State<Shared>, User(a): User, form: axum::extract::Multipart) -> R<domain::bank::ImportResult> {
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let (name, bytes, input) = bank_form(form).await?;
    Ok(Json(domain::bank::import(&st.db, &a, &name, bytes, &input).await?))
}

#[derive(Deserialize)]
struct BankStatementsQ {
    limit: Option<i64>,
}

async fn bank_statements(State(st): State<Shared>, Query(q): Query<BankStatementsQ>) -> R<Vec<domain::bank::StatementRow>> {
    Ok(Json(domain::bank::statements(&st.db, q.limit).await?))
}

async fn bank_statement(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::bank::StatementRow> {
    Ok(Json(domain::bank::statement(&st.db, id).await?))
}

async fn bank_balance(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::bank::BalanceCheck> {
    Ok(Json(domain::bank::balance_check(&st.db, id).await?))
}

/// The imported file as it came (always a download).
async fn bank_file(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let (name, bytes) = domain::bank::file(&st.db, id).await?;
    stored_file(name, "application/octet-stream".into(), bytes)
}

async fn bank_lines(State(st): State<Shared>, Query(f): Query<domain::bank::LineFilter>) -> R<Vec<domain::bank::LineRow>> {
    Ok(Json(domain::bank::lines(&st.db, &f).await?))
}

async fn bank_line(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::bank::LineRow> {
    Ok(Json(domain::bank::line(&st.db, id).await?))
}

async fn bank_suggestions(State(st): State<Shared>, Path(id): Path<i64>) -> R<Vec<domain::bank::Suggestion>> {
    Ok(Json(domain::bank::suggestions(&st.db, id).await?))
}

#[derive(Deserialize)]
struct BankConfirmBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::bank::ConfirmInput,
}

/// What confirming would book (nothing is written).
async fn bank_plan(State(st): State<Shared>, Path(id): Path<i64>, Json(b): Json<BankConfirmBody>) -> R<domain::bank::Plan> {
    Ok(Json(domain::bank::plan(&st.db, id, &b.input).await?))
}

async fn bank_confirm(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<BankConfirmBody>) -> R<domain::bank::Done> {
    confirmed(&Confirm { confirm: b.confirm }, "Umsatz zuordnen und buchen")?;
    Ok(Json(domain::bank::confirm(&st.db, &a, id, &b.input).await?))
}

#[derive(Deserialize)]
struct BankBookBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::bank::TemplateInput,
}

async fn bank_book(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<BankBookBody>) -> R<domain::bank::Done> {
    confirmed(&Confirm { confirm: b.confirm }, "Umsatz mit Vorlage buchen")?;
    Ok(Json(domain::bank::book_template(&st.db, &a, id, &b.input).await?))
}

#[derive(Deserialize)]
struct BankIgnoreBody {
    #[serde(default)]
    grund: String,
}

async fn bank_ignore(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<BankIgnoreBody>) -> R<domain::bank::LineRow> {
    Ok(Json(domain::bank::ignore(&st.db, &a, id, &b.grund).await?))
}

#[derive(Deserialize)]
struct BankUnlinkBody {
    #[serde(default)]
    confirm: bool,
    am: Option<chrono::NaiveDate>,
    grund: Option<String>,
}

/// Undoes a line: an ignored one is open again, a booked one is reversed (never deleted).
async fn bank_unlink(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<BankUnlinkBody>) -> R<domain::bank::Done> {
    confirmed(&Confirm { confirm: b.confirm }, "Zuordnung lösen (Buchung stornieren)")?;
    Ok(Json(domain::bank::unlink(&st.db, &a, id, b.am, b.grund.as_deref()).await?))
}

/// The ledger accounts of the own bank accounts and of PayPal (with suggestions).
async fn bank_ledger_accounts(State(st): State<Shared>) -> R<Vec<domain::bank::LedgerAccount>> {
    Ok(Json(domain::bank::ledger_accounts(&st.db).await?))
}

#[derive(Deserialize)]
struct BankLedgerBody {
    /// empty: the account of `bank` again
    konto: Option<String>,
}

async fn bank_ledger_account_set(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<BankLedgerBody>) -> R<domain::bank::LedgerAccount> {
    Ok(Json(domain::bank::set_ledger_account(&st.db, &a, id, b.konto.as_deref()).await?))
}

#[derive(Deserialize)]
struct BankOpeningQ {
    konto: String,
    bankkonto_id: Option<i64>,
}

async fn bank_opening_proposal(State(st): State<Shared>, Query(q): Query<BankOpeningQ>) -> R<domain::bank::OpeningProposal> {
    Ok(Json(domain::bank::opening_proposal(&st.db, &q.konto, q.bankkonto_id).await?))
}

#[derive(Deserialize)]
struct BankOpeningBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::bank::OpeningInput,
}

/// Books the opening balance of a payment account (once; cancel and book again to correct).
async fn bank_opening(State(st): State<Shared>, User(a): User, Json(b): Json<BankOpeningBody>) -> R<domain::journal::Booking> {
    confirmed(&Confirm { confirm: b.confirm }, "Eröffnungsbuchung buchen")?;
    Ok(Json(domain::bank::opening(&st.db, &a, &b.input).await?))
}

/// A stored document file as download: PDFs inline, anything else as attachment, sandboxed.
fn stored_file(name: String, typ: String, bytes: Vec<u8>) -> Result<Response, ApiError> {
    let pdf = typ == "application/pdf";
    let mut headers = HeaderMap::new();
    for (k, v) in [
        (header::CONTENT_TYPE, if pdf { typ.clone() } else { "application/octet-stream".to_string() }),
        (header::CONTENT_DISPOSITION, content_disposition(if pdf { "inline" } else { "attachment" }, &name)),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (header::CACHE_CONTROL, "private, no-store".to_string()),
        (header::REFERRER_POLICY, "no-referrer".to_string()),
    ] {
        headers.insert(k, v.parse().map_err(anyhow::Error::from)?);
    }
    headers.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static("sandbox"));
    Ok((headers, bytes).into_response())
}

/// `Content-Disposition` for any file name: an ASCII fallback (`filename`) and
/// the name itself percent-encoded (`filename*`, RFC 6266) – a header value
/// must be visible ASCII, `ü` would otherwise end in a 500.
fn content_disposition(disp: &str, name: &str) -> String {
    let ascii: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || " ._-()".contains(c) { c } else { '_' }).collect();
    let utf8 = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC).to_string();
    format!("{disp}; filename=\"{ascii}\"; filename*=UTF-8''{utf8}")
}

/// Mails of the incoming-invoice account that need a look (not captured, a note, a move failing).
async fn incoming_mails(State(st): State<Shared>) -> R<Vec<crate::incomingmail::MailProblem>> {
    Ok(Json(crate::incomingmail::problems(&st.db).await?))
}

/// Forgets a failed mail: the next fetch looks at it again.
async fn incoming_mail_retry(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    crate::incomingmail::retry(&st.db, &a, id).await?;
    Ok(Json(json!({"ok": true})))
}

/// Fetches incoming invoices from the mail account now (`crate::incomingmail`).
async fn incoming_poll(State(st): State<Shared>, User(_a): User) -> R<crate::incomingmail::Fetched> {
    Ok(Json(crate::incomingmail::poll(&mail_ctx(&st)).await?))
}

/// A draft rendered as PDF without number and without storing it.
async fn invoice_preview(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let a = acting(&st, &access, a).await;
    let store = invoice_store(&st)?;
    let bytes = domain::invoice::preview_as(&st.db, &store, id, a.person()).await?;
    let mut headers = HeaderMap::new();
    for (k, v) in [
        (header::CONTENT_TYPE, "application/pdf".to_string()),
        (header::CONTENT_DISPOSITION, format!("inline; filename=\"Entwurf-{id}.pdf\"")),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (header::CACHE_CONTROL, "private, no-store".to_string()),
    ] {
        headers.insert(k, v.parse().map_err(anyhow::Error::from)?);
    }
    Ok((headers, bytes).into_response())
}

/// The ID of the ElagER user `name` (case-insensitive); None without user
/// tables, without a name or without such an active user.
pub(crate) async fn user_id_of(st: &AppState, name: &str) -> Option<i64> {
    if name.trim().is_empty() || !crate::auth::available(&st.db).await {
        return None;
    }
    let r = st.db.query_one(&format!("SELECT ID FROM {} WHERE LOWER(Name) = LOWER(?) AND Aktiv <> 0", crate::auth::USERS), &[crate::db::Value::Text(name.trim().to_string())]).await;
    r.ok().flatten().and_then(|r| crate::db::RowExt::int(&r, "id"))
}

/// `[Mail] KiBenutzer` of the elager.ini: the ElagER user in whose name
/// access without a login (MCP, token, this computer) sends mail – their
/// personal mailbox and clerk data. Read on every use; None: not set.
pub(crate) const BOUND_USER: (&str, &str) = ("Mail", "KiBenutzer");

pub(crate) async fn bound_user(st: &AppState) -> Option<String> {
    let ini = load_elager_ini(st).await.ok()?;
    ini.get(BOUND_USER.0, BOUND_USER.1).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The person a request acts for in mail (v45): a session the logged-in
/// user, any other access only [`bound_user`] – never a name the client
/// sends (`X-ElageR-User`, `--user`). None: company accounts only, no clerk.
pub(crate) async fn person_of(st: &AppState, access: &Access) -> Option<String> {
    match access {
        Access::Session(u) => Some(u.name.clone()),
        _ => bound_user(st).await,
    }
}

/// `a` acting for the person of `access` ([`person_of`]).
pub(crate) async fn acting(st: &AppState, access: &Access, a: Actor) -> Actor {
    let p = person_of(st, access).await;
    a.acting_as(p)
}

/// Which account sends mail of a purpose for a user ([`mail_choice`]).
#[derive(Default)]
pub(crate) struct MailChoice {
    /// the account; None: `[Mail]` of the elager.ini
    pub konto: Option<domain::mail_accounts::MailAccount>,
    /// it is the user's personal mailbox
    pub persoenlich: bool,
    /// "BCC an mich" of a personal mailbox: the company's address (the
    /// sender of the purpose account, else the company e-mail), so the
    /// company keeps its copy (archive, FiBu) besides the personal Gesendet
    pub archiv: Option<String>,
    /// why the personal mailbox is not used (no password …)
    pub hinweis: Option<String>,
}

/// The account that sends mail of `purpose` for user `user` (the acting
/// person, see [`person_of`]): the user's active personal mailbox when it
/// can send (password set and bound), else the account of the purpose
/// (`domain::mail_accounts::pick`, never a personal one) with a note; no
/// account: `[Mail]` of the elager.ini as before.
pub(crate) async fn mail_choice(st: &AppState, purpose: &str, user: &str) -> anyhow::Result<MailChoice> {
    let list = domain::mail_accounts::list(&st.db).await?;
    let company = domain::mail_accounts::pick(&list, purpose).cloned();
    let mut hinweis = None;
    if let Some(uid) = user_id_of(st, user).await {
        if let Some(a) = domain::mail_accounts::personal(&list, uid) {
            let ini = load_elager_ini(st).await?;
            match crate::mail::Config::from_account(a, &ini, false) {
                Ok(_) => {
                    let archiv = match company.as_ref().map(|c| c.absender_email.trim().to_string()).filter(|e| !e.is_empty()) {
                        Some(e) => Some(e),
                        None => company_mail(st).await,
                    };
                    // an archive address that is the mailbox's own is no archive
                    let archiv = archiv.filter(|e| !e.eq_ignore_ascii_case(a.absender_email.trim()));
                    return Ok(MailChoice { konto: Some(a.clone()), persoenlich: true, archiv, hinweis: None });
                }
                Err(e) => {
                    let h = format!("Persönliches Postfach „{}“ kann nicht senden ({e:#}): gesendet wird über das Postfach des Betriebs", a.kurzname);
                    tracing::warn!("{h} (Benutzer {user})");
                    hinweis = Some(h);
                }
            }
        }
    }
    Ok(MailChoice { konto: company, hinweis, ..Default::default() })
}

/// The mail status for `purpose` (`domain::mail_accounts::RECHNUNGSVERSAND`,
/// `BESTELLUNGEN`) and user `user`: the personal mailbox or the chosen mail
/// account, else `[Mail]` of the elager.ini (never the password).
pub(crate) async fn mail_status(st: &AppState, purpose: &str, user: &str) -> crate::mail::Status {
    let failed = |e: String| crate::mail::Status { fehler: Some(e), ..Default::default() };
    let c = match mail_choice(st, purpose, user).await {
        Ok(c) => c,
        Err(e) => return failed(e.to_string()),
    };
    let mut s = match c.konto {
        None => ini_mail_status(st).await,
        Some(a) => {
            let path = st.elager_ini.clone();
            match tokio::task::spawn_blocking(move || crate::settings::ElagerIni::load(path).map(|i| crate::mail::status_account(&a, &i))).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => failed(e.to_string()),
                Err(e) => failed(e.to_string()),
            }
        }
    };
    if c.persoenlich {
        s.persoenlich = true;
        if c.archiv.is_some() {
            s.bcc = c.archiv;
        }
    }
    s.hinweis = c.hinweis;
    s
}

/// The mail status of `[Mail]` of elager.ini (the fallback without mail accounts; never the password).
/// The file is read off the async runtime; a PasswortDatei is only checked for existence.
pub(crate) async fn ini_mail_status(st: &AppState) -> crate::mail::Status {
    let path = st.elager_ini.clone();
    let fallback = company_mail(st).await;
    let r = tokio::task::spawn_blocking(move || crate::settings::ElagerIni::load(path).map(|i| crate::mail::status(&i, fallback.as_deref()))).await;
    let failed = |e: String| crate::mail::Status { fehler: Some(e), ..Default::default() };
    match r {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => failed(e.to_string()),
        Err(e) => failed(e.to_string()),
    }
}

/// The company e-mail valid today (Einstellungen → Betrieb): the sender when
/// `[Mail] Absender` is not set. None without sales tables or e-mail.
async fn company_mail(st: &AppState) -> Option<String> {
    crate::domain::sales_company::valid_on(&st.db, crate::domain::today()).await.ok().flatten().and_then(|c| c.email).filter(|e| !e.trim().is_empty())
}

/// The mail settings for sending mail of `purpose` as user `user` (the
/// acting person, see [`person_of`]): [`mail_choice`] – the personal
/// mailbox with "BCC an mich" to the company's address, else the account of
/// the purpose (password from `[Mail.<Kurzname>]`), else `[Mail]` of the
/// elager.ini (a German error when not set up); the ini is read off the
/// async runtime.
pub(crate) async fn mail_config(st: &AppState, purpose: &str, user: &str) -> anyhow::Result<crate::mail::Config> {
    let c = mail_choice(st, purpose, user).await?;
    let mut cfg = match c.konto {
        Some(a) => {
            let path = st.elager_ini.clone();
            tokio::task::spawn_blocking(move || crate::mail::Config::from_account(&a, &crate::settings::ElagerIni::load(path)?, true)).await??
        }
        None => ini_mail_config(st).await?,
    };
    if c.persoenlich {
        if let Some(m) = c.archiv.as_deref().and_then(|e| crate::mail::mailbox(e).ok()) {
            cfg.bcc = Some(m);
            cfg.bcc_archive = true;
        }
    }
    // copies of project-related mails go into the project's mail folder too
    if domain::projectmail::available(&*st.db.schema().await) {
        cfg.filer = Some(crate::projectmail::filer(mail_ctx(st)));
    }
    Ok(cfg)
}

/// What the project mail jobs need (`crate::projectmail`).
pub(crate) fn mail_ctx(st: &AppState) -> crate::projectmail::Ctx {
    crate::projectmail::Ctx { db: st.db.clone(), ini: st.elager_ini.clone() }
}

/// The settings of `[Mail]` in the elager.ini (the fallback).
async fn ini_mail_config(st: &AppState) -> anyhow::Result<crate::mail::Config> {
    let path = st.elager_ini.clone();
    let fallback = company_mail(st).await;
    tokio::task::spawn_blocking(move || crate::mail::require(&crate::settings::ElagerIni::load(path)?, fallback.as_deref())).await?
}

/// Refusal of sending e-mail on an open network server (no token, no users).
pub(crate) const OPEN_MAIL_SEND: &str = "Im Netzwerk ohne --token gesperrt: E-Mails versenden nur lokal, mit Token oder angemeldet";

#[derive(Deserialize)]
struct MailQ {
    art: Option<String>,
}

/// The send dialog prefilled (recipient, BCC, subject, text, log).
async fn invoice_mail_prepare(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Query(q): Query<MailQ>) -> R<domain::invoice_mail::Prepared> {
    let a = acting(&st, &access, a).await;
    let kind = domain::invoice_mail::Kind::parse(q.art.as_deref().unwrap_or(""))?;
    Ok(Json(domain::invoice_mail::prepare(&st.db, mail_status(&st, domain::mail_accounts::RECHNUNGSVERSAND, a.person()).await, &a, id, kind).await?))
}

/// Sends an issued invoice or its payment reminder (only with `confirm: true`).
/// Never on an open network server (anyone could send mail in the company's name).
async fn invoice_send(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::invoice_mail::SendRequest>) -> R<domain::invoice_mail::Sent> {
    let a = acting(&st, &access, a).await;
    if matches!(access, Access::Open) {
        return Err(DomainError::Conflict(OPEN_MAIL_SEND.into()).into());
    }
    let store = invoice_store(&st)?;
    Ok(Json(domain::invoice_mail::send(&st.db, &store, mail_config(&st, domain::mail_accounts::RECHNUNGSVERSAND, a.person()).await, &a, id, &b).await?))
}

// ---------------------------------------------------------------------------
// Sales: offers (domain::offer, kosten/kostenpos)
// ---------------------------------------------------------------------------

async fn offers_list(State(st): State<Shared>, Query(f): Query<domain::offer::ListFilter>) -> R<Vec<domain::offer::ListRow>> {
    Ok(Json(domain::offer::list(&st.db, &f).await?))
}

async fn offer_create(State(st): State<Shared>, User(a): User, Json(b): Json<domain::offer::NewOffer>) -> R<J> {
    Ok(Json(json!({"id": domain::offer::create(&st.db, &a, &b).await?})))
}

/// The defaults of new offers (Einstellungen → Betrieb) and those of the code.
async fn offer_settings(State(st): State<Shared>) -> R<J> {
    let verfuegbar = domain::offer::available(&*st.db.schema().await);
    let vorgabe = if verfuegbar { Some(domain::offer::settings(&st.db).await?) } else { None };
    Ok(Json(json!({"verfuegbar": verfuegbar, "vorgabe": vorgabe, "standard": domain::offer::defaults()})))
}

async fn offer_settings_save(State(st): State<Shared>, User(a): User, Json(b): Json<domain::offer::Settings>) -> R<domain::offer::Settings> {
    Ok(Json(domain::offer::save_settings(&st.db, &a, &b).await?))
}

async fn offer_get(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::offer::Offer> {
    Ok(Json(domain::offer::get(&st.db, id).await?))
}

async fn offer_update(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::offer::DraftPatch>) -> R<domain::offer::Offer> {
    domain::offer::update_draft(&st.db, &a, id, &b).await?;
    Ok(Json(domain::offer::get(&st.db, id).await?))
}

async fn offer_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::offer::delete_draft(&st.db, &a, id).await?;
    Ok(ok())
}

/// Finalizes a draft: number, PDF, lock (only with `confirm: true`).
async fn offer_finalize(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(c): Json<Confirm>) -> R<domain::offer::Finalized> {
    let a = acting(&st, &access, a).await;
    confirmed(&c, "Abschließen")?;
    let store = invoice_store(&st)?;
    Ok(Json(domain::offer::finalize(&st.db, &store, &a, id).await?))
}

#[derive(Deserialize)]
struct OfferStatusB {
    status: String,
    #[serde(default)]
    confirm: bool,
    /// accept a version that a finalized newer one replaces
    #[serde(default)]
    trotz_ersetzt: bool,
}

/// Status offen, angenommen, abgelehnt; `offen` on a draft finalizes it and needs `confirm: true`.
async fn offer_status(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<OfferStatusB>) -> R<domain::offer::Offer> {
    let store = invoice_store(&st).ok();
    let draft = domain::offer::get(&st.db, id).await?.status == domain::offer::DRAFT;
    if draft && !b.confirm {
        return Err(domain::invalid("Abschließen braucht die ausdrückliche Bestätigung (confirm: true)").into());
    }
    Ok(Json(domain::offer::set_status(&st.db, store.as_ref(), &a, id, &b.status, b.trotz_ersetzt).await?))
}

/// A new version (draft) of a finalized offer.
async fn offer_version(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    Ok(Json(json!({"id": domain::offer::new_version(&st.db, &a, id).await?})))
}

#[derive(Deserialize)]
struct OfferInvoiceB {
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    erneut: bool,
    /// invoice a version that a finalized newer one replaces
    #[serde(default)]
    trotz_ersetzt: bool,
}

/// Offer → invoice draft (only with `confirm: true`).
async fn offer_invoice(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<OfferInvoiceB>) -> R<J> {
    if !b.confirm {
        return Err(domain::invalid("Rechnung aus Angebot braucht die ausdrückliche Bestätigung (confirm: true)").into());
    }
    Ok(Json(json!({"rechnung_id": domain::offer::to_invoice(&st.db, &a, id, b.erneut, b.trotz_ersetzt).await?})))
}

/// A draft as PDF with "ENTWURF" across every page (nothing stored).
async fn offer_preview(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let a = acting(&st, &access, a).await;
    let store = invoice_store(&st)?;
    let bytes = domain::offer::preview_as(&st.db, &store, id, a.person()).await?;
    pdf_answer(&format!("Entwurf-Angebot-{id}.pdf"), bytes)
}

/// The stored PDF of a finalized offer (SHA-256 checked).
async fn offer_pdf(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let store = invoice_store(&st)?;
    let (name, bytes) = domain::offer::pdf(&st.db, &store, id).await?;
    pdf_answer(&name, bytes)
}

async fn offer_mail_prepare(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> R<domain::offer::Prepared> {
    let a = acting(&st, &access, a).await;
    Ok(Json(domain::offer::prepare(&st.db, mail_status(&st, domain::mail_accounts::ANGEBOTE, a.person()).await, &a, id).await?))
}

/// Sends an offer (only with `confirm: true`; a draft only with `abschliessen: true`).
/// Never on an open network server.
async fn offer_send(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::offer::SendRequest>) -> R<domain::offer::Sent> {
    let a = acting(&st, &access, a).await;
    if matches!(access, Access::Open) {
        return Err(DomainError::Conflict(OPEN_MAIL_SEND.into()).into());
    }
    let store = invoice_store(&st)?;
    Ok(Json(domain::offer::send(&st.db, &store, mail_config(&st, domain::mail_accounts::ANGEBOTE, a.person()).await, &a, id, &b).await?))
}

// ---------------------------------------------------------------------------
// Sales: order confirmations to customers (domain::customer_ab, v50)
// ---------------------------------------------------------------------------

async fn customer_abs_list(State(st): State<Shared>, Query(f): Query<domain::customer_ab::ListFilter>) -> R<Vec<domain::customer_ab::ListRow>> {
    Ok(Json(domain::customer_ab::list(&st.db, &f).await?))
}

async fn customer_ab_create(State(st): State<Shared>, User(a): User, Json(b): Json<domain::customer_ab::NewAb>) -> R<J> {
    Ok(Json(json!({"id": domain::customer_ab::create(&st.db, &a, &b).await?})))
}

/// The defaults of order confirmations (Einstellungen → Betrieb) and those of the code.
async fn customer_ab_settings(State(st): State<Shared>) -> R<J> {
    let verfuegbar = domain::customer_ab::available(&*st.db.schema().await);
    let vorgabe = if verfuegbar { Some(domain::customer_ab::settings(&st.db).await?) } else { None };
    Ok(Json(json!({"verfuegbar": verfuegbar, "vorgabe": vorgabe, "standard": domain::customer_ab::defaults()})))
}

async fn customer_ab_settings_save(State(st): State<Shared>, User(a): User, Json(b): Json<domain::customer_ab::Settings>) -> R<domain::customer_ab::Settings> {
    Ok(Json(domain::customer_ab::save_settings(&st.db, &a, &b).await?))
}

async fn customer_ab_get(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::customer_ab::CustomerAb> {
    Ok(Json(domain::customer_ab::get(&st.db, id).await?))
}

async fn customer_ab_update(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::customer_ab::DraftPatch>) -> R<domain::customer_ab::CustomerAb> {
    domain::customer_ab::update_draft(&st.db, &a, id, &b).await?;
    Ok(Json(domain::customer_ab::get(&st.db, id).await?))
}

async fn customer_ab_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::customer_ab::delete_draft(&st.db, &a, id).await?;
    Ok(ok())
}

/// Confirms a draft: number, PDF, reservation, lock (only with `confirm: true`).
async fn customer_ab_confirm(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(c): Json<Confirm>) -> R<domain::customer_ab::Confirmed> {
    let a = acting(&st, &access, a).await;
    confirmed(&c, "Bestätigen")?;
    let store = invoice_store(&st)?;
    Ok(Json(domain::customer_ab::confirm(&st.db, &store, &a, id).await?))
}

#[derive(Deserialize)]
struct CustomerAbCancelB {
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    grund: Option<String>,
}

/// Cancels a confirmed AB and releases its material (only with `confirm: true`).
async fn customer_ab_cancel(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<CustomerAbCancelB>) -> R<domain::customer_ab::CustomerAb> {
    if !b.confirm {
        return Err(domain::invalid("Stornieren braucht die ausdrückliche Bestätigung (confirm: true)").into());
    }
    Ok(Json(domain::customer_ab::cancel(&st.db, &a, id, b.grund.as_deref()).await?))
}

#[derive(Deserialize)]
struct CustomerAbInvoiceB {
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    erneut: bool,
    /// deduct the AB's down payment (default: yes when it names one)
    #[serde(default)]
    anzahlung_abziehen: Option<bool>,
}

/// AB → invoice draft (only with `confirm: true`).
async fn customer_ab_invoice(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<CustomerAbInvoiceB>) -> R<domain::customer_ab::Invoiced> {
    if !b.confirm {
        return Err(domain::invalid("Rechnung aus Auftragsbestätigung braucht die ausdrückliche Bestätigung (confirm: true)").into());
    }
    Ok(Json(domain::customer_ab::to_invoice(&st.db, &a, id, b.erneut, b.anzahlung_abziehen).await?))
}

#[derive(Deserialize)]
struct OfferCustomerAbB {
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    erneut: bool,
    #[serde(default)]
    trotz_ersetzt: bool,
}

/// Offer → AB draft (only with `confirm: true`).
async fn offer_customer_ab(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<OfferCustomerAbB>) -> R<J> {
    if !b.confirm {
        return Err(domain::invalid("Auftragsbestätigung aus Angebot braucht die ausdrückliche Bestätigung (confirm: true)").into());
    }
    Ok(Json(json!({"id": domain::customer_ab::from_offer(&st.db, &a, id, b.erneut, b.trotz_ersetzt).await?})))
}

/// A draft as PDF with "ENTWURF" across every page (nothing stored).
async fn customer_ab_preview(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let a = acting(&st, &access, a).await;
    let store = invoice_store(&st)?;
    let bytes = domain::customer_ab::preview(&st.db, &store, id, a.person()).await?;
    pdf_answer(&format!("Entwurf-Auftragsbestaetigung-{id}.pdf"), bytes)
}

/// The stored PDF of a confirmed AB (SHA-256 checked).
async fn customer_ab_pdf(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let store = invoice_store(&st)?;
    let (name, bytes) = domain::customer_ab::pdf(&st.db, &store, id).await?;
    pdf_answer(&name, bytes)
}

async fn customer_ab_mail_prepare(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> R<domain::customer_ab::Prepared> {
    let a = acting(&st, &access, a).await;
    Ok(Json(domain::customer_ab::prepare(&st.db, mail_status(&st, domain::mail_accounts::ANGEBOTE, a.person()).await, &a, id).await?))
}

/// Sends an AB (only with `confirm: true`; a draft only with `bestaetigen: true`).
/// Never on an open network server.
async fn customer_ab_send(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::customer_ab::SendRequest>) -> R<domain::customer_ab::Sent> {
    let a = acting(&st, &access, a).await;
    if matches!(access, Access::Open) {
        return Err(DomainError::Conflict(OPEN_MAIL_SEND.into()).into());
    }
    let store = invoice_store(&st)?;
    Ok(Json(domain::customer_ab::send(&st.db, &store, mail_config(&st, domain::mail_accounts::ANGEBOTE, a.person()).await, &a, id, &b).await?))
}

/// Need, stock, claims of others and what is missing.
async fn customer_ab_material(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::customer_ab::Material> {
    Ok(Json(domain::customer_ab::material(&st.db, id).await?))
}

/// Claims the material of a confirmed AB again (only with `confirm: true`).
async fn customer_ab_reserve(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(c): Json<Confirm>) -> R<domain::customer_ab::Material> {
    confirmed(&c, "Reservieren")?;
    Ok(Json(domain::customer_ab::reserve(&st.db, &a, id).await?))
}

/// Releases the material of an AB (only with `confirm: true`).
async fn customer_ab_release(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(c): Json<Confirm>) -> R<domain::customer_ab::Material> {
    confirmed(&c, "Reservierung lösen")?;
    Ok(Json(domain::customer_ab::release(&st.db, &a, id).await?))
}

#[derive(Deserialize)]
struct CustomerAbOrderB {
    #[serde(default)]
    confirm: bool,
    /// only these variants (default: all missing)
    #[serde(default)]
    varianten: Option<Vec<i64>>,
}

/// Puts the missing material on the order list (only with `confirm: true`).
async fn customer_ab_order_missing(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<CustomerAbOrderB>) -> R<J> {
    if !b.confirm {
        return Err(domain::invalid("Bestellen braucht die ausdrückliche Bestätigung (confirm: true)").into());
    }
    let created = domain::customer_ab::order_missing(&st.db, &a, id, b.varianten.as_deref()).await?;
    Ok(Json(json!({"angelegt": created})))
}

/// SMTP connection test of `[Mail]` in the elager.ini (the fallback without
/// mail accounts): connect, TLS, login, no mail (Einstellungen → Betrieb).
async fn settings_test_mail(State(st): State<Shared>, access: Access) -> R<J> {
    server_tools_allowed(&st, &access, SETTINGS)?;
    let cfg = ini_mail_config(&st).await.map_err(|e| DomainError::Invalid(e.to_string()))?;
    Ok(Json(match crate::mail::test(&cfg).await {
        Ok(m) => json!({"ok": true, "meldung": m}),
        Err(e) => json!({"ok": false, "meldung": e.to_string()}),
    }))
}

// ---------------------------------------------------------------------------
// Mail accounts (Einstellungen → Mail, domain::mail_accounts)
// ---------------------------------------------------------------------------

/// Loads the elager.ini off the async runtime.
async fn load_elager_ini(st: &AppState) -> anyhow::Result<crate::settings::ElagerIni> {
    let path = st.elager_ini.clone();
    tokio::task::spawn_blocking(move || crate::settings::ElagerIni::load(path)).await?
}

/// One account as the GUI and MCP see it: the row, whether its password is in
/// the elager.ini (never the password), the ini lines to add, and the status of
/// sending through it.
fn mail_account_view(a: &domain::mail_accounts::MailAccount, ini: &crate::settings::ElagerIni) -> J {
    let (present, pw_error) = match crate::mail::account_password_present(ini, &a.kurzname) {
        Ok(p) => (p, None),
        Err(e) => (false, Some(e.to_string())),
    };
    let mut v = serde_json::to_value(a).unwrap_or_default();
    if let Some(o) = v.as_object_mut() {
        o.insert("passwort_in_ini".into(), json!(present));
        o.insert("passwort_fehler".into(), json!(pw_error));
        o.insert("ini_abschnitt".into(), json!(crate::mail::account_section(&a.kurzname)));
        o.insert("ini_zeilen".into(), json!(crate::mail::account_ini_lines(a)));
        o.insert("versand".into(), serde_json::to_value(crate::mail::status_account(a, ini)).unwrap_or_default());
    }
    v
}

/// All mail accounts, which account sends for which purpose, and the fallback
/// `[Mail]` of the elager.ini (GUI and MCP `list_mail_accounts`; no secrets).
pub(crate) async fn mail_accounts_overview(st: &AppState) -> anyhow::Result<J> {
    use domain::mail_accounts as ma;
    let list = ma::list(&st.db).await?;
    let ini = load_elager_ini(st).await?;
    let fallback = ini_mail_status(st).await;
    // the owners a personal mailbox can have (name only, never more)
    let users: Vec<J> = match ma::has_owner(&*st.db.schema().await) && crate::auth::available(&st.db).await {
        true => crate::auth::list_users(&st.db).await?.iter().map(|u| json!({"id": u.id, "name": u.name, "anzeigename": u.anzeigename, "aktiv": u.aktiv})).collect(),
        false => Vec::new(),
    };
    Ok(json!({
        "verfuegbar": ma::available(&*st.db.schema().await),
        "schreibgeschuetzt": st.db.readonly,
        "zwecke": ma::PURPOSES.iter().map(|(k, l)| json!({"zweck": k, "bezeichnung": l})).collect::<Vec<_>>(),
        "konten": list.iter().map(|a| mail_account_view(a, &ini)).collect::<Vec<_>>(),
        // per purpose the account that is used (null: the fallback [Mail] of the elager.ini)
        // the project folders need IMAP: their own choice (`pick_imap`)
        "verwendung": ma::PURPOSES
            .iter()
            .map(|(k, _)| {
                let a = match *k {
                    ma::PROJEKTE => ma::pick_imap(&list),
                    _ => ma::pick(&list, k),
                };
                json!({"zweck": k, "konto": a.map(|a| a.kurzname.clone())})
            })
            .collect::<Vec<_>>(),
        "fallback": fallback,
        "ini_datei": st.elager_ini.display().to_string(),
        // personal mailboxes (v45): who can own one
        "persoenlich_verfuegbar": ma::has_owner(&*st.db.schema().await),
        "benutzer": users,
    }))
}

/// The footer of the organisation as Einstellungen → Mail shows it: the
/// stored template (or the default), the placeholders and a preview for
/// `user` (their clerk data).
pub(crate) async fn mail_footer_view(st: &AppState, user: &str, may_edit: bool) -> anyhow::Result<J> {
    use domain::mail_footer as mf;
    let f = mf::get(&st.db).await?;
    let clerk = domain::clerk::of_user(&st.db, user).await?;
    Ok(json!({
        "verfuegbar": mf::available(&*st.db.schema().await),
        "text": f.text,
        "aktiv": f.aktiv,
        "geaendert_von": f.geaendert_von,
        "geaendert_am": f.geaendert_am,
        "standard": mf::DEFAULT,
        "max": mf::MAX,
        "platzhalter": mf::placeholders().iter().map(|(k, v)| json!({"name": format!("{{{{{k}}}}}"), "bedeutung": v})).collect::<Vec<_>>(),
        "vorschau": mf::rendered(&st.db, clerk.as_ref()).await?,
        "darf_aendern": may_edit && !st.db.readonly,
    }))
}

/// Changing the footer: only with the administration right („Benutzer“).
fn footer_allowed(st: &AppState, access: &Access) -> Result<(), ApiError> {
    server_tools_allowed(st, access, &[crate::auth::Right::Benutzer])
}

async fn mail_footer_get(State(st): State<Shared>, access: Access, User(a): User) -> R<J> {
    let may = footer_allowed(&st, &access).is_ok();
    let a = acting(&st, &access, a).await;
    Ok(Json(mail_footer_view(&st, a.person(), may).await?))
}

#[derive(Deserialize)]
struct FooterB {
    /// None or empty: the default template
    #[serde(default)]
    text: Option<String>,
    #[serde(default = "yes")]
    aktiv: bool,
}

async fn mail_footer_save(State(st): State<Shared>, access: Access, User(a): User, Json(b): Json<FooterB>) -> R<J> {
    footer_allowed(&st, &access)?;
    domain::mail_footer::save(&st.db, &a, b.text.as_deref(), b.aktiv).await?;
    let a = acting(&st, &access, a).await;
    Ok(Json(mail_footer_view(&st, a.person(), true).await?))
}

/// The logged-in user (profile pages: only for a session).
fn session_user(access: &Access) -> Result<&crate::auth::SessionUser, ApiError> {
    match access {
        Access::Session(u) => Ok(u),
        _ => Err(DomainError::Conflict("Nur für angemeldete Benutzer".into()).into()),
    }
}

/// `GET /api/me/profile`: the own contact data and the clerk line documents show.
async fn me_profile(State(st): State<Shared>, access: Access) -> R<J> {
    let u = session_user(&access)?;
    let info = crate::auth::get_user(&st.db, u.id).await?;
    let clerk = domain::clerk::of_user(&st.db, &u.name).await?;
    Ok(Json(json!({
        "verfuegbar": crate::auth::has_profile(&*st.db.schema().await),
        "benutzer": info,
        "ansprechpartner": clerk.as_ref().map(domain::clerk::line),
    })))
}

/// `PUT /api/me/profile`: the user changes the own contact data (Anzeigename,
/// E-Mail, Telefon, Funktion; nothing else).
async fn me_profile_save(State(st): State<Shared>, access: Access, Json(b): Json<crate::auth::ProfilePatch>) -> R<J> {
    let u = session_user(&access)?.clone();
    // the own e-mail becomes Reply-To and contact on documents: without the
    // right "Benutzer" only the own mailbox's address or one of the business
    // (an address an administrator entered may stay as it is)
    if let Some(Some(e)) = &b.email {
        let e = e.trim();
        let current = crate::auth::get_user(&st.db, u.id).await?.email.unwrap_or_default();
        if !e.is_empty()
            && !e.eq_ignore_ascii_case(current.trim())
            && server_tools_allowed(&st, &access, &[crate::auth::Right::Benutzer]).is_err()
            && !domain::clerk::email_allowed(&st.db, Some(u.id), e).await?
        {
            return Err(DomainError::Invalid(domain::clerk::EMAIL_FOREIGN.into()).into());
        }
    }
    crate::auth::update_profile(&st.db, &Actor::new(u.name.clone()), u.id, &b).await?;
    me_profile(State(st), access).await
}

/// The personal mailbox of the logged-in user (any, also inactive).
async fn own_mail_account(st: &AppState, u: &crate::auth::SessionUser) -> anyhow::Result<Option<domain::mail_accounts::MailAccount>> {
    if !domain::mail_accounts::available(&*st.db.schema().await) {
        return Ok(None);
    }
    Ok(domain::mail_accounts::list(&st.db).await?.into_iter().find(|a| a.benutzer_id == Some(u.id)))
}

/// `GET /api/me/mail-account`: the own mailbox (never the password; null: none).
async fn me_mail_account(State(st): State<Shared>, access: Access) -> R<J> {
    let u = session_user(&access)?;
    let ini = load_elager_ini(&st).await?;
    let acc = own_mail_account(&st, u).await?;
    Ok(Json(json!({
        "verfuegbar": domain::mail_accounts::has_owner(&*st.db.schema().await),
        "konto": acc.as_ref().map(|a| mail_account_view(a, &ini)),
    })))
}

/// The fields of the own mailbox its owner may change: the display name of
/// the sender and the folders (and the password, own endpoint). The sender
/// address, servers, ports, security, logins, purposes, default, active and
/// owner are set by an administrator only (no sending in someone else's name).
const OWN_ACCOUNT_FIELDS: &[&str] = &["absender_name", "ordner_gesendet", "ordner_eingang"];

/// `PUT /api/me/mail-account`: the owner changes the own mailbox. A changed
/// connection needs the password again (the password lines in the
/// elager.ini are bound to the server, see `mail::check_bound`).
async fn me_mail_account_save(State(st): State<Shared>, access: Access, Json(b): Json<J>) -> R<J> {
    let u = session_user(&access)?.clone();
    let acc = own_mail_account(&st, &u).await?.ok_or_else(|| domain::not_found("Kein persönliches Postfach: das richtet ein Administrator unter Einstellungen → Mail ein"))?;
    let obj = b.as_object().ok_or_else(|| domain::invalid("Felder des Postfachs als Objekt erwartet"))?;
    if let Some(k) = obj.keys().find(|k| !OWN_ACCOUNT_FIELDS.contains(&k.as_str()) && k.as_str() != "id") {
        return Err(DomainError::Forbidden(format!("Feld {k} des Postfachs ändert nur ein Administrator (Einstellungen → Mail)")).into());
    }
    let mut input = serde_json::Map::new();
    for (k, v) in obj.iter().filter(|(k, _)| OWN_ACCOUNT_FIELDS.contains(&k.as_str())) {
        input.insert(k.clone(), v.clone());
    }
    input.insert("id".into(), json!(acc.id));
    let a = Actor::new(u.name.clone());
    let saved = domain::mail_accounts::save(&st.db, &a, &J::Object(input), |old, new| match old.is_some_and(|o| o.benutzer_id == Some(u.id)) && new.benutzer_id == Some(u.id) {
        true => Ok(()),
        false => Err(DomainError::Forbidden("Nur das eigene Postfach".into()).into()),
    })
    .await?;
    tracing::info!("Persönliches Postfach „{}“ geändert von {}", saved.kurzname, u.name);
    let ini = load_elager_ini(&st).await?;
    Ok(Json(json!({"verfuegbar": true, "konto": mail_account_view(&saved, &ini)})))
}

#[derive(Deserialize)]
struct MailboxPasswordB {
    passwort: String,
}

/// `POST /api/me/mail-account/password`: the owner sets the password of the
/// own mailbox. It goes into the elager.ini of the server (`[Mail.<Kurzname>]`,
/// bound to the server of the account), never into the database, and is
/// never sent back.
async fn me_mail_account_password(State(st): State<Shared>, access: Access, Json(b): Json<MailboxPasswordB>) -> R<J> {
    let u = session_user(&access)?.clone();
    if st.db.readonly {
        return Err(DomainError::Conflict("Datenbank ist schreibgeschützt geöffnet".into()).into());
    }
    let acc = own_mail_account(&st, &u).await?.ok_or_else(|| domain::not_found("Kein persönliches Postfach: das richtet ein Administrator unter Einstellungen → Mail ein"))?;
    // a password that is not acceptable: 400; the file not writable: 409
    crate::mail::check_mailbox_password(&b.passwort).map_err(|e| DomainError::Invalid(format!("{e:#}")))?;
    let path = st.elager_ini.clone();
    let a2 = acc.clone();
    tokio::task::spawn_blocking(move || crate::mail::write_account_password(&path, &a2, &b.passwort))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(|e| DomainError::Conflict(format!("{e:#}")))?;
    tracing::info!("Passwort des persönlichen Postfachs „{}“ gesetzt von {}", acc.kurzname, u.name);
    let ini = load_elager_ini(&st).await?;
    Ok(Json(json!({"ok": true, "konto": mail_account_view(&acc, &ini)})))
}

async fn mail_accounts_list(State(st): State<Shared>, access: Access) -> R<J> {
    server_tools_allowed(&st, &access, SETTINGS)?;
    Ok(Json(mail_accounts_overview(&st).await?))
}

/// Refusal of a connection change of an account whose password is in the ini.
const MAIL_ACCOUNT_ADMIN: &str = "Für dieses Mailkonto steht ein Passwort in der elager.ini: Server, Port, Verschlüsselung, Benutzer und Kurzname ändert nur, wer das Recht „Benutzer“ hat (sonst ließe sich das Passwort an einen anderen Server schicken)";

/// Refusal of an owner change by someone without the administration right.
const MAIL_ACCOUNT_OWNER: &str = "Wem ein persönliches Postfach gehört, legt nur fest, wer das Recht „Benutzer“ hat";

/// Refusal of a personal mailbox (change, delete, test) without the administration right.
const MAIL_ACCOUNT_PERSONAL: &str = "Persönliche Postfächer ändert, löscht und prüft nur, wer das Recht „Benutzer“ hat (der Besitzer selbst unter Einstellungen → Mein Postfach)";

/// Creates or changes a mail account (body: the fields, `id` to change; never
/// a password). Changing the connection of an account whose password is in the
/// elager.ini needs the administration right as well.
async fn mail_account_save(State(st): State<Shared>, access: Access, User(a): User, Json(b): Json<J>) -> R<J> {
    server_tools_allowed(&st, &access, SETTINGS)?;
    let ini = load_elager_ini(&st).await?;
    let admin = server_tools_allowed(&st, &access, &[crate::auth::Right::Benutzer]).is_ok();
    let saved = domain::mail_accounts::save(&st.db, &a, &b, |old, new| {
        // who owns a personal mailbox decides an administrator
        if !admin && old.and_then(|o| o.benutzer_id) != new.benutzer_id {
            return Err(DomainError::Forbidden(MAIL_ACCOUNT_OWNER.into()).into());
        }
        // a personal mailbox: only an administrator (no purposes or other
        // servers for someone's mailbox before its password is bound)
        if !admin && (old.is_some_and(|o| o.is_personal()) || new.is_personal()) {
            return Err(DomainError::Forbidden(MAIL_ACCOUNT_PERSONAL.into()).into());
        }
        let bound = crate::mail::account_password_present(&ini, &new.kurzname).unwrap_or(true)
            || old.is_some_and(|o| crate::mail::account_password_present(&ini, &o.kurzname).unwrap_or(true));
        match !admin && bound && domain::mail_accounts::connection_changed(old, new) {
            true => Err(DomainError::Forbidden(MAIL_ACCOUNT_ADMIN.into()).into()),
            false => Ok(()),
        }
    })
    .await?;
    tracing::info!("Mailkonto „{}“ gespeichert von {}", saved.kurzname, a.user);
    Ok(Json(mail_account_view(&saved, &ini)))
}

/// A personal mailbox is deleted or tested only with the administration right.
async fn personal_needs_admin(st: &AppState, access: &Access, id: i64) -> Result<(), ApiError> {
    let acc = domain::mail_accounts::get(&st.db, id).await?;
    if acc.is_personal() && server_tools_allowed(st, access, &[crate::auth::Right::Benutzer]).is_err() {
        return Err(DomainError::Forbidden(MAIL_ACCOUNT_PERSONAL.into()).into());
    }
    Ok(())
}

async fn mail_account_delete(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> R<J> {
    server_tools_allowed(&st, &access, SETTINGS)?;
    personal_needs_admin(&st, &access, id).await?;
    domain::mail_accounts::delete(&st.db, &a, id).await?;
    Ok(Json(json!({"ok": true, "geloescht": id})))
}

#[derive(Deserialize)]
struct MailTestQ {
    /// smtp | imap
    #[serde(default)]
    art: String,
}

/// Connection test of a mail account: SMTP (connect, TLS, login, no mail) or
/// IMAP (login and folder list, nothing read or changed).
async fn mail_account_test(State(st): State<Shared>, access: Access, Path(id): Path<i64>, Json(q): Json<MailTestQ>) -> R<J> {
    server_tools_allowed(&st, &access, SETTINGS)?;
    personal_needs_admin(&st, &access, id).await?;
    let acc = domain::mail_accounts::get(&st.db, id).await?;
    let ini = load_elager_ini(&st).await?;
    let invalid = |e: anyhow::Error| ApiError::from(DomainError::Invalid(format!("{e:#}")));
    Ok(Json(match q.art.trim().to_ascii_lowercase().as_str() {
        "smtp" | "" => {
            let cfg = crate::mail::Config::from_account(&acc, &ini, true).map_err(invalid)?;
            match crate::mail::test(&cfg).await {
                Ok(m) => json!({"ok": true, "meldung": m}),
                Err(e) => json!({"ok": false, "meldung": format!("{e:#}")}),
            }
        }
        "imap" => {
            let s = crate::mail::account_imap(&acc, &ini).map_err(invalid)?;
            let mut wanted = vec![];
            if let Some(f) = &acc.ordner_gesendet {
                wanted.push(("Gesendet", f.as_str()));
            }
            if let Some(f) = &acc.ordner_eingang {
                wanted.push(("Eingang", f.as_str()));
            }
            match crate::imap::test(&s, &wanted).await {
                Ok(t) => json!({"ok": t.fehlende.is_empty(), "meldung": t.meldung, "ordner": t.ordner, "fehlende": t.fehlende, "fehlende_sonderordner": t.fehlende_sonderordner}),
                Err(e) => json!({"ok": false, "meldung": format!("{e:#}")}),
            }
        }
        o => return Err(invalid(anyhow::anyhow!("Unbekannte Testart „{o}“: smtp oder imap"))),
    }))
}

async fn address_emails(State(st): State<Shared>, Path(id): Path<i64>) -> R<J> {
    Ok(Json(json!({
        "verfuegbar": domain::address_emails::available(&*st.db.schema().await),
        "zwecke": domain::address_emails::PURPOSES.iter().map(|(k, l)| json!({"zweck": k, "bezeichnung": l})).collect::<Vec<_>>(),
        "anreden": domain::address_emails::SALUTATIONS.iter().map(|(k, l)| json!({"anrede": k, "bezeichnung": l})).collect::<Vec<_>>(),
        "ansprechpartner": domain::address_emails::has_contact(&*st.db.schema().await),
        "emails": domain::address_emails::list(&st.db, id).await?,
    })))
}

/// Replaces the e-mail addresses of an address (body: the full list).
async fn address_emails_save(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<Vec<domain::address_emails::AdrEmailInput>>) -> R<J> {
    Ok(Json(json!({"emails": domain::address_emails::replace(&st.db, &a, id, &b).await?})))
}

/// The defaults of all e-mail templates (invoice, reminder, purchase order) with their placeholders.
fn mail_defaults() -> J {
    let mut d = domain::invoice_mail::defaults();
    let po = domain::purchase_order::defaults();
    if let (Some(o), Some(p)) = (d.as_object_mut(), po.as_object()) {
        for (k, v) in p {
            match k.as_str() {
                "platzhalter" => {
                    o.insert("platzhalter_bestellung".into(), v.clone());
                }
                _ => {
                    o.insert(k.clone(), v.clone());
                }
            }
        }
    }
    d
}

/// A PDF answer (shown in the browser, never cached).
fn pdf_answer(name: &str, bytes: Vec<u8>) -> Result<Response, ApiError> {
    let mut headers = HeaderMap::new();
    for (k, v) in [
        (header::CONTENT_TYPE, "application/pdf".to_string()),
        (header::CONTENT_DISPOSITION, format!("inline; filename=\"{}\"", name.replace(['"', '\\', '\r', '\n'], "_"))),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (header::CACHE_CONTROL, "private, no-store".to_string()),
    ] {
        headers.insert(k, v.parse().map_err(anyhow::Error::from)?);
    }
    Ok((headers, bytes).into_response())
}

// ---------------------------------------------------------------------------
// Purchase orders to suppliers (domain::purchase_order)
// ---------------------------------------------------------------------------

async fn po_list(State(st): State<Shared>, Query(f): Query<domain::purchase_order::ListFilter>) -> R<Vec<domain::purchase_order::ListRow>> {
    Ok(Json(domain::purchase_order::list(&st.db, &f).await?))
}

#[derive(Deserialize)]
struct PoOpenQ {
    lieferant_id: Option<i64>,
}

/// Without `lieferant_id`: the suppliers with open order lines; with it: that supplier's open lines.
async fn po_open(State(st): State<Shared>, Query(q): Query<PoOpenQ>) -> R<J> {
    Ok(Json(match q.lieferant_id {
        None => json!({"verfuegbar": domain::purchase_order::available(&*st.db.schema().await), "lieferanten": domain::purchase_order::open_suppliers(&st.db).await?}),
        Some(a) => json!({"verfuegbar": domain::purchase_order::available(&*st.db.schema().await), "positionen": domain::purchase_order::open_lines(&st.db, a).await?}),
    }))
}

async fn po_create(State(st): State<Shared>, User(a): User, Json(b): Json<domain::purchase_order::NewPurchaseOrder>) -> R<domain::purchase_order::PurchaseOrder> {
    Ok(Json(domain::purchase_order::create(&st.db, &a, &b).await?))
}

async fn po_get(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::purchase_order::PurchaseOrder> {
    Ok(Json(domain::purchase_order::get(&st.db, id).await?))
}

async fn po_update(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::purchase_order::DraftPatch>) -> R<domain::purchase_order::PurchaseOrder> {
    Ok(Json(domain::purchase_order::update_draft(&st.db, &a, id, &b).await?))
}

async fn po_cancel(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(c): Json<Confirm>) -> R<domain::purchase_order::PurchaseOrder> {
    confirmed(&c, "Stornieren")?;
    Ok(Json(domain::purchase_order::cancel(&st.db, &a, id).await?))
}

/// A draft as PDF with "ENTWURF" across every page (nothing stored).
async fn po_preview(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let a = acting(&st, &access, a).await;
    let store = invoice_store(&st)?;
    let bytes = domain::purchase_order::preview_as(&st.db, &store, id, a.person()).await?;
    pdf_answer(&format!("Entwurf-Bestellung-{id}.pdf"), bytes)
}

/// The stored PDF of a sent purchase order (SHA-256 checked).
async fn po_pdf(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let store = invoice_store(&st)?;
    let (name, bytes) = domain::purchase_order::pdf(&st.db, &store, id).await?;
    pdf_answer(&name, bytes)
}

/// The send dialog prefilled (recipients, BCC, subject, text, log).
async fn po_mail_prepare(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> R<domain::purchase_order::Prepared> {
    let a = acting(&st, &access, a).await;
    Ok(Json(domain::purchase_order::prepare(&st.db, mail_status(&st, domain::mail_accounts::BESTELLUNGEN, a.person()).await, &a, id).await?))
}

/// Sends a purchase order (only with `confirm: true`; again only with `erneut: true`).
/// Never on an open network server (anyone could send mail in the company's name).
async fn po_send(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::purchase_order::SendRequest>) -> R<domain::purchase_order::Sent> {
    let a = acting(&st, &access, a).await;
    if matches!(access, Access::Open) {
        return Err(DomainError::Conflict(OPEN_MAIL_SEND.into()).into());
    }
    let store = invoice_store(&st)?;
    Ok(Json(domain::purchase_order::send(&st.db, &store, mail_config(&st, domain::mail_accounts::BESTELLUNGEN, a.person()).await, &a, id, &b).await?))
}

#[derive(Deserialize)]
struct OcListQ {
    status: Option<String>,
    limit: Option<i64>,
}

/// Order confirmations (`domain::orderconf`), newest first; `status` neu | uebernommen | abgelehnt | ignoriert (empty: all).
async fn oc_list(State(st): State<Shared>, Query(q): Query<OcListQ>) -> R<Vec<domain::orderconf::Summary>> {
    let status = q.status.as_deref().map(str::trim).filter(|s| !s.is_empty() && *s != "alle");
    Ok(Json(domain::orderconf::list(&st.db, status, q.limit).await?))
}

#[derive(Deserialize, Default)]
struct OcFetchReq {
    #[serde(default)]
    dry_run: bool,
    /// also mails looked at in earlier runs
    #[serde(default)]
    alle: bool,
}

/// Fetches order confirmations from the mailbox now (`crate::orderconfmail`; nothing is applied).
async fn oc_fetch(State(st): State<Shared>, User(_a): User, Json(b): Json<OcFetchReq>) -> R<crate::orderconfmail::Fetched> {
    Ok(Json(crate::orderconfmail::run(&st, b.dry_run, b.alle).await?))
}

/// One order confirmation with positions, assignment and proposed changes.
async fn oc_get(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::orderconf::View> {
    Ok(Json(domain::orderconf::get(&st.db, id).await?))
}

/// Applies the ticked changes (`aenderungen`, keys `art:bestellen_id`; `confirm: true`)
/// in one transaction, then marks the mail read (a failure there is only reported).
async fn oc_apply(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::orderconf::ApplyInput>) -> R<J> {
    if !b.confirm {
        return Err(DomainError::Invalid("Übernehmen nur mit confirm: true".into()).into());
    }
    let r = domain::orderconf::apply(&st.db, &a, id, &b.aenderungen).await?;
    let mail = crate::orderconfmail::mark_read(&st, id).await;
    Ok(Json(json!({"ergebnis": r, "mail_hinweis": mail})))
}

#[derive(Deserialize)]
struct OcStatusReq {
    status: String,
    grund: Option<String>,
}

/// Rejects or ignores an order confirmation, or opens it again (status `neu`).
async fn oc_status(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<OcStatusReq>) -> R<domain::orderconf::Head> {
    Ok(Json(domain::orderconf::set_status(&st.db, &a, id, b.status.trim(), b.grund.as_deref()).await?))
}

#[derive(Deserialize)]
struct OcAssignReq {
    bestellen_id: Option<i64>,
}

/// Assigns a position by hand to an open order line of the supplier (null: automatic again).
async fn oc_assign(State(st): State<Shared>, User(a): User, Path((id, nr)): Path<(i64, i64)>, Json(b): Json<OcAssignReq>) -> R<domain::orderconf::View> {
    Ok(Json(domain::orderconf::assign_by_hand(&st.db, &a, id, nr, b.bestellen_id).await?))
}

/// A PDF attachment of an order confirmation.
async fn oc_attachment(State(st): State<Shared>, Path((id, nr)): Path<(i64, i64)>) -> Result<Response, ApiError> {
    let (name, typ, bytes) = domain::orderconf::attachment(&st.db, id, nr).await?;
    stored_file(name, typ, bytes)
}

/// Completes a draft whose e-mail went out but which was not marked sent
/// (nothing is sent again; `confirm: true`).
async fn po_finish(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(c): Json<Confirm>) -> R<domain::purchase_order::Finished> {
    confirmed(&c, "Versand abschließen")?;
    let store = invoice_store(&st)?;
    Ok(Json(domain::purchase_order::finish(&st.db, &store, &a, id).await?))
}

async fn invoice_pdf(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    let store = invoice_store(&st)?;
    let (name, bytes) = domain::invoice::pdf(&st.db, &store, id).await?;
    let mut headers = HeaderMap::new();
    for (k, v) in [
        (header::CONTENT_TYPE, "application/pdf".to_string()),
        (header::CONTENT_DISPOSITION, format!("inline; filename=\"{}\"", name.replace(['"', '\\', '\r', '\n'], "_"))),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (header::CACHE_CONTROL, "private, no-store".to_string()),
    ] {
        headers.insert(k, v.parse().map_err(anyhow::Error::from)?);
    }
    Ok((headers, bytes).into_response())
}


async fn list_orders(State(st): State<Shared>, Query(q): Query<OrderQ>) -> R<Vec<crate::db::Row>> {
    let f = orders::OrderFilter {
        archiv: q.archiv,
        status: q.status.map(|s| s.split(',').filter_map(|x| x.trim().parse().ok()).collect()),
        lieferant_id: q.lieferant_id,
        projekt_id: q.projekt_id,
        variante_id: q.variante_id,
        q: q.q,
        limit: q.limit,
        anzeige: q.anzeige.map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()),
    };
    Ok(Json(orders::list(&st.db, &f).await?))
}

#[derive(Deserialize)]
struct OrderQ {
    archiv: Option<bool>,
    /// Comma separated status codes.
    status: Option<String>,
    lieferant_id: Option<i64>,
    projekt_id: Option<i64>,
    variante_id: Option<i64>,
    q: Option<String>,
    limit: Option<i64>,
    /// Comma separated display states (`orders::DISPLAY`, e.g. ab_erhalten,abgeschlossen).
    anzeige: Option<String>,
}

async fn create_order(State(st): State<Shared>, User(a): User, Json(b): Json<orders::NewOrder>) -> R<orders::OrderCreated> {
    Ok(Json(orders::create(&st.db, &a, &b).await?))
}

async fn update_order(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    orders::update(&st.db, &a, id, data_from_json(&b)?).await?;
    Ok(ok())
}

async fn delete_order(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    orders::delete(&st.db, &a, id).await?;
    Ok(ok())
}

#[derive(Deserialize)]
struct StatusReq {
    status: i64,
}

async fn order_status(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<StatusReq>) -> R<J> {
    orders::set_status(&st.db, &a, id, b.status).await?;
    Ok(ok())
}

async fn order_receive(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<orders::Receive>) -> R<orders::Received> {
    Ok(Json(orders::receive(&st.db, &a, id, &b).await?))
}

/// The receipts of an order line (with what was taken back and their WE/RE).
async fn order_receipts(State(st): State<Shared>, Path(id): Path<i64>) -> R<Vec<domain::we_re::LineReceipt>> {
    Ok(Json(domain::we_re::line_receipts(&st.db, id).await?))
}

#[derive(Deserialize)]
struct ReverseBody {
    #[serde(default)]
    confirm: bool,
    #[serde(flatten)]
    input: domain::we_re::ReverseInput,
}

/// Takes back (part of) a goods receipt: withdrawal, order line, WE/RE reversal.
async fn order_receipt_reverse(State(st): State<Shared>, User(a): User, Path(bewegung_id): Path<i64>, Json(b): Json<ReverseBody>) -> R<domain::we_re::Reversed> {
    confirmed(&Confirm { confirm: b.confirm }, "Wareneingang zurücknehmen")?;
    Ok(Json(domain::we_re::reverse_receipt(&st.db, &a, bewegung_id, &b.input).await?))
}

/// Goods receipt: the open deliveries (supplier and order number) for the choice.
async fn deliveries_list(State(st): State<Shared>) -> R<Vec<domain::delivery::Summary>> {
    Ok(Json(domain::delivery::open_deliveries(&st.db).await?))
}

/// Goods receipt: one delivery's open lines with suggested places (only reads; POST
/// because a scanned code may be long and carry control characters).
async fn delivery_open(State(st): State<Shared>, Json(b): Json<domain::delivery::Query>) -> R<domain::delivery::Delivery> {
    if b.code.as_ref().is_some_and(|c| c.len() > 4000) {
        return Err(DomainError::Invalid("Code zu lang".into()).into());
    }
    Ok(Json(domain::delivery::open(&st.db, &b).await?))
}

/// Goods receipt: the lines of the open delivery a code read during the put-away names.
async fn delivery_match(State(st): State<Shared>, Json(b): Json<domain::delivery::Query>) -> R<domain::delivery::Match> {
    let code = b.code.clone().unwrap_or_default();
    if code.trim().is_empty() || code.len() > 4000 {
        return Err(DomainError::Invalid("Code fehlt oder ist zu lang".into()).into());
    }
    Ok(Json(domain::delivery::match_code(&st.db, &b, &code).await?))
}

#[derive(Deserialize)]
struct ArchiveReq {
    archiv: Option<bool>,
}

async fn order_archive(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<ArchiveReq>) -> R<J> {
    orders::archive(&st.db, &a, id, b.archiv.unwrap_or(true)).await?;
    Ok(ok())
}

#[derive(Deserialize)]
struct SearchQ {
    q: Option<String>,
    limit: Option<i64>,
}

async fn list_projects(State(st): State<Shared>, Query(q): Query<SearchQ>) -> R<Vec<crate::db::Row>> {
    Ok(Json(projects::list(&st.db, q.q.as_deref()).await?))
}

async fn get_project(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> R<J> {
    let mut v = project_with_lock(&st, id).await?;
    // clone address of the project folder's repository (server mode, folder below ProjektRoot)
    let git = crate::projectgit::active(&st.files) && crate::projectgit::folder(&st, id).await.is_ok();
    v["git_url"] = match git {
        true => json!(server_url(&st, &headers, &crate::projectgit::url_path(id))),
        false => J::Null,
    };
    // an empty folder directly below ProjektRoot (the default folder of a new project):
    // a ZIP upload goes into it, the GUI does not ask about replacing the link
    let h = v["projekt"]["handbuch"].as_str().unwrap_or_default().to_string();
    v["ordner_leer"] = json!(!h.trim().is_empty() && domain::projectzip::empty_root_folder(&st.files, &projects::placeholders(&st.db).await?, &h));
    // no folder yet, top level, ProjektRoot set: the folder "Projektordner anlegen" would
    // create (for the confirm dialog; the checks run on POST /api/projects/{id}/folder)
    let top = v["projekt"]["id_id"].as_i64().unwrap_or(0) == 0 && v["projekt"]["id_id_version"].is_null();
    let name = v["projekt"]["bezeichnung"].as_str().and_then(domain::projectzip::folder_name);
    v["ordner_vorschlag"] = match (&st.files.project_root, name) {
        (Some(root), Some(n)) if h.trim().is_empty() && top => json!(root.join(n).display().to_string()),
        _ => J::Null,
    };
    Ok(Json(v))
}

/// The project detail with the lock of its folder (`lock`, null when free): who
/// holds it and since when.
pub async fn project_with_lock(st: &AppState, id: i64) -> anyhow::Result<J> {
    let mut v = serde_json::to_value(projects::detail(&st.db, id).await?)?;
    // a lock that cannot be read leaves the project readable
    let lock = domain::folderlocks::of_project(&st.db, &st.files, id).await.unwrap_or_else(|e| {
        tracing::warn!("Sperre des Projektordners von #{id} nicht lesbar: {e:#}");
        None
    });
    v["lock"] = serde_json::to_value(lock)?;
    // the locks of the variant lines (elager-cli checkouts of their branches)
    let all = domain::folderlocks::of_project_all(&st.db, &st.files, id).await.unwrap_or_default();
    v["variant_locks"] = serde_json::to_value(all.into_iter().filter(|l| l.variant.is_some()).collect::<Vec<_>>())?;
    Ok(v)
}

/// All project folder locks (GUI, overview).
async fn folder_locks(State(st): State<Shared>) -> R<Vec<domain::folderlocks::FolderLock>> {
    Ok(Json(domain::folderlocks::list(&st.db, &st.files).await?))
}

/// The ElagER user writing, for folder locks: None for the token, this computer
/// and an open server (no user, never the holder of a lock).
pub fn lock_writer(access: &Access) -> Option<String> {
    match access {
        Access::Session(u) => Some(u.name.clone()),
        _ => None,
    }
}

/// Takes the switch "Mail" (`mail`: true/false) out of a project body.
fn take_mail_switch(b: &mut J) -> Result<Option<bool>, ApiError> {
    match b.as_object_mut().and_then(|o| o.remove("mail")) {
        None | Some(J::Null) => Ok(None),
        Some(J::Bool(v)) => Ok(Some(v)),
        // the GUI's form dialog sends checkboxes as 1/0
        Some(J::Number(n)) if matches!(n.as_i64(), Some(0 | 1)) => Ok(Some(n.as_i64() == Some(1))),
        Some(_) => Err(domain::invalid("mail: true oder false erwartet").into()),
    }
}

async fn create_project(State(st): State<Shared>, User(a): User, Json(mut b): Json<J>) -> R<J> {
    let mail = take_mail_switch(&mut b)?;
    let id = projects::create(&st.db, &a, data_from_json(&b)?).await?;
    // the folder and the switch after the project's transaction; never blocks the project
    let mut hinweis = domain::projectzip::default_folder_note(&st.db, &st.files, &a, id).await;
    if mail == Some(true) {
        match domain::projectmail::set_active(&st.db, &a, id, true).await {
            Ok(_) => crate::projectmail::spawn_sync(mail_ctx(&st), id),
            Err(e) => {
                let note = format!("Projekt angelegt, Mail-Schalter nicht gesetzt: {e}");
                hinweis = Some(match hinweis {
                    Some(h) => format!("{h}; {note}"),
                    None => note,
                });
            }
        }
    }
    Ok(Json(json!({"id": id, "hinweis": hinweis})))
}

async fn update_project(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(mut b): Json<J>) -> R<J> {
    let mail = take_mail_switch(&mut b)?;
    // keys are case-insensitive (data_from_json lowercases them)
    let renamed = b.as_object().is_some_and(|o| o.keys().any(|k| k.eq_ignore_ascii_case("bezeichnung")));
    if b.as_object().is_some_and(|o| !o.is_empty()) {
        projects::update(&st.db, &a, id, data_from_json(&b)?).await?;
    }
    if let Some(on) = mail {
        domain::projectmail::set_active(&st.db, &a, id, on).await?;
    }
    // a new name renames the mail folder (switch on), in the background
    if renamed || mail == Some(true) {
        crate::projectmail::spawn_sync(mail_ctx(&st), id);
    }
    Ok(ok())
}

/// The mail state of a project (switch, folder, last step) and whether an
/// account can hold project folders.
async fn project_mail(State(st): State<Shared>, Path(id): Path<i64>) -> R<J> {
    let state = domain::projectmail::get(&st.db, id).await?;
    let konto = domain::mail_accounts::list(&st.db).await.map(|l| domain::mail_accounts::pick_imap(&l).map(|a| a.kurzname.clone())).unwrap_or(None);
    Ok(Json(json!({
        "verfuegbar": domain::projectmail::available(&*st.db.schema().await),
        "mail": state,
        "konto": konto,
        "hinweis": konto.is_none().then_some(crate::projectmail::NO_ACCOUNT_NOTE),
    })))
}

#[derive(Deserialize)]
struct MailSwitch {
    aktiv: bool,
}

/// Sets the switch "Mail" of a project; on: the folder is created in the background.
async fn project_mail_set(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<MailSwitch>) -> R<domain::projectmail::State> {
    let s = domain::projectmail::set_active(&st.db, &a, id, b.aktiv).await?;
    if b.aktiv {
        crate::projectmail::spawn_sync(mail_ctx(&st), s.projekt_id);
    }
    Ok(Json(s))
}

/// "Mailordner anlegen": the folder step now (idempotent; also the retry).
async fn project_mail_folder(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::projectmail::State> {
    let s = domain::projectmail::get(&st.db, id).await?;
    if !s.aktiv {
        return Err(domain::invalid("Mail ist für dieses Projekt ausgeschaltet: erst den Schalter „Mail“ einschalten").into());
    }
    Ok(Json(crate::projectmail::sync_now(&mail_ctx(&st), s.projekt_id).await?))
}

/// The mails of the project's folder (newest first).
async fn project_mails(State(st): State<Shared>, Path(id): Path<i64>) -> R<crate::projectmail::Listing> {
    Ok(Json(crate::projectmail::list(&mail_ctx(&st), id).await?))
}

/// One mail of the project's folder as plain text.
async fn project_mail_read(State(st): State<Shared>, Path((id, uid)): Path<(i64, u32)>) -> R<crate::projectmail::MailText> {
    Ok(Json(crate::projectmail::read(&mail_ctx(&st), id, uid).await?))
}

/// An attachment of a mail of the project's folder, always as download.
async fn project_mail_attachment(State(st): State<Shared>, Path((id, uid, nr)): Path<(i64, u32, u32)>) -> Result<Response, ApiError> {
    let (name, _, bytes) = crate::projectmail::attachment(&mail_ctx(&st), id, uid, nr).await?;
    let ascii: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || " ._-()".contains(c) { c } else { '_' }).collect();
    let utf8 = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC).to_string();
    let mut headers = HeaderMap::new();
    for (k, v) in [
        // never rendered in the browser: a download of bytes
        (header::CONTENT_TYPE, "application/octet-stream".to_string()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{utf8}")),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (header::CACHE_CONTROL, "private, no-store".to_string()),
    ] {
        headers.insert(k, v.parse().map_err(anyhow::Error::from)?);
    }
    Ok((headers, bytes).into_response())
}

/// Deleting into the trash and restoring move files on the server: the right
/// `projekte` for a logged-in user (also checked by [`route_right`]), locally or
/// with the token; never on an open network server.
fn trash_allowed(access: &Access) -> Result<(), ApiError> {
    match access {
        Access::Session(u) if !u.may(crate::auth::Right::Projekte) => Err(DomainError::Forbidden(format!(
            "Keine Berechtigung: dafür fehlt das Recht „{}“ (Rolle {})",
            crate::auth::Right::Projekte.label(),
            u.rolle.as_deref().unwrap_or("keine")
        ))
        .into()),
        Access::Open => Err(DomainError::Conflict("Im Netzwerk ohne --token gesperrt: Projekte löschen und wiederherstellen nur lokal, mit Token oder angemeldet".into()).into()),
        _ => Ok(()),
    }
}

#[derive(Deserialize)]
struct DeleteProjectQ {
    /// confirms deleting a project with revisions or firmware releases
    force: Option<bool>,
}

/// "Projekt löschen": into the trash (see [`domain::projecttrash`]).
async fn delete_project(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Query(q): Query<DeleteProjectQ>) -> R<domain::projecttrash::Outcome> {
    trash_allowed(&access)?;
    Ok(Json(domain::projecttrash::delete(&st.db, &st.files, &a, id, q.force.unwrap_or(false)).await?))
}

/// "Wiederherstellen" from the trash.
async fn restore_project(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> R<domain::projecttrash::Outcome> {
    trash_allowed(&access)?;
    Ok(Json(domain::projecttrash::restore(&st.db, &st.files, &a, id).await?))
}

/// The projects in the trash and orphaned trash folders.
async fn projects_trash(State(st): State<Shared>) -> R<domain::projecttrash::Trash> {
    Ok(Json(domain::projecttrash::list(&st.db, &st.files).await?))
}

#[derive(Deserialize)]
struct QtyQ {
    quantity: Option<f64>,
    use_related: Option<bool>,
    /// `main` (default) or a variant: whose bill of materials.
    line: Option<String>,
}

#[derive(Deserialize)]
struct KitB {
    quantity: Option<f64>,
    /// Books the plan; without it only the preview.
    #[serde(default)]
    confirm: bool,
}

/// Preview of „Material in Bestückerkiste umlagern“ (nothing booked).
async fn project_kit_preview(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<QtyQ>) -> R<domain::projectlocation::KitResult> {
    Ok(Json(domain::projectlocation::kit_plan(&st.db, id, q.quantity.unwrap_or(1.0)).await?))
}

/// „Material in Bestückerkiste umlagern“: books only with `confirm: true`.
async fn project_kit(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<KitB>) -> R<domain::projectlocation::KitResult> {
    Ok(Json(domain::projectlocation::kit(&st.db, &a, id, b.quantity.unwrap_or(1.0), b.confirm).await?))
}

async fn project_availability(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<QtyQ>) -> R<projects::Availability> {
    let src = domain::linebom::source(&st.db, id, q.line.as_deref()).await?;
    Ok(Json(projects::availability_in(&st.db, id, &src, q.quantity.unwrap_or(1.0)).await?))
}

async fn project_summary(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<QtyQ>) -> R<projects::Summary> {
    let src = domain::linebom::source(&st.db, id, q.line.as_deref()).await?;
    Ok(Json(projects::summary_in(&st.db, id, &src, q.quantity.unwrap_or(1.0)).await?))
}

async fn project_produce(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(q): Json<QtyQ>) -> R<projects::ProductionResult> {
    let src = domain::linebom::source(&st.db, id, q.line.as_deref()).await?;
    Ok(Json(
        projects::produce_in(&st.db, &a, id, &src, q.quantity.unwrap_or(1.0), q.use_related.unwrap_or(false)).await?,
    ))
}

async fn project_order_missing(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(q): Json<QtyQ>) -> R<J> {
    let src = domain::linebom::source(&st.db, id, q.line.as_deref()).await?;
    let r = projects::order_missing_in(&st.db, &a, id, &src, q.quantity.unwrap_or(1.0)).await?;
    Ok(Json(json!({"created": r})))
}

async fn project_bom(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(mut b): Json<projects::BomImport>) -> R<projects::BomResult> {
    line_schematic(&st, id, &mut b).await?;
    let warnings = schematic_rows(&st, &mut b).await?;
    let mut r = projects::import_bom(&st.db, &a, id, &b).await?;
    r.warnings = warnings;
    Ok(Json(r))
}

/// The BOM import of a variant (`b.line`): without a source the root
/// schematic of the variant's branch head (its read-only copy,
/// [`domain::lineview`]); a schematic in such a copy names the commit it
/// came from. Nothing to do for the main line.
pub async fn line_schematic(st: &AppState, id: i64, b: &mut projects::BomImport) -> anyhow::Result<()> {
    if domain::variants::is_main(domain::linebom::line_param(b.line.as_deref())?) {
        return Ok(());
    }
    let given = b.schematic.as_deref().is_some_and(|p| !p.trim().is_empty()) || b.schematic_text.as_deref().is_some_and(|t| !t.trim().is_empty()) || !b.csv.trim().is_empty();
    if given {
        if let Some(p) = b.schematic.as_deref().filter(|p| !p.trim().is_empty()) {
            let name = b.line.clone().unwrap_or_default();
            b.commit = domain::lineview::commit_of_copy(std::path::Path::new(p.trim()), id, &name);
        }
        return Ok(());
    }
    let dir = project_folder(st, id).await.map_err(ApiError::into_inner)?.ok_or_else(|| domain::conflict("Für dieses Projekt ist kein Projektordner eingetragen"))?;
    let cache = st.files.snapshots.clone().ok_or_else(|| domain::conflict("Dateizugriff ist nicht eingerichtet"))?;
    let snap = domain::lineview::snapshot(&st.db, id, &dir, &cache, b.line.as_deref().unwrap_or_default()).await?;
    let root = std::path::PathBuf::from(&snap.path);
    let sch = tokio::task::spawn_blocking(move || domain::lineview::root_schematic(&root))
        .await?
        .ok_or_else(|| domain::not_found(format!("Im Stand {} der Variante {} gibt es keinen Schaltplan (.kicad_sch)", &snap.commit[..snap.commit.len().min(7)], snap.line)))?;
    b.schematic = Some(sch.display().to_string());
    b.commit = Some(snap.commit);
    Ok(())
}

/// Room for an uploaded schematic of MAX_FILE plus JSON escaping (default limit: 2 MB).
fn kicad_body_limit() -> usize {
    crate::domain::kicad::MAX_FILE as usize * 3 / 2
}

/// Reads `schematic` (path, with sub-sheets) or `schematic_text` (upload) into
/// `b.rows` for the BOM import. Returns hints for the user; nothing to do for CSV.
pub async fn schematic_rows(st: &AppState, b: &mut projects::BomImport) -> anyhow::Result<Vec<String>> {
    use crate::domain::kicad;
    let path = b.schematic.take().filter(|p| !p.trim().is_empty());
    let text = b.schematic_text.take().filter(|t| !t.trim().is_empty());
    if [path.is_some(), text.is_some(), !b.csv.trim().is_empty()].iter().filter(|x| **x).count() > 1 {
        return Err(domain::invalid("Bitte nur eine Quelle angeben: Schaltplan-Pfad, hochgeladener Schaltplan oder CSV"));
    }
    // Parsing takes memory and CPU: at most two schematic imports at a time.
    static PARSING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    if path.is_none() && text.is_none() {
        return Ok(vec![]);
    }
    let _permit = PARSING.acquire().await?;
    let sch = if let Some(path) = path {
        if !st.files.enabled() {
            return Err(domain::conflict("Dateizugriff ist nicht eingerichtet (Server mit --doc-root starten) – Schaltplan stattdessen hochladen"));
        }
        let file = resolve_blocking(st, &path)
            .await?
            .filter(|p| p.is_file())
            .ok_or_else(|| domain::not_found("Schaltplan nicht gefunden oder nicht freigegeben"))?;
        let fa = st.files.clone();
        tokio::task::spawn_blocking(move || kicad::schematic_parts(&file, &|p| fa.allowed(p))).await??
    } else if let Some(text) = text {
        tokio::task::spawn_blocking(move || kicad::schematic_text(&text)).await??
    } else {
        return Ok(vec![]);
    };
    if sch.parts.is_empty() {
        let mut msg = String::from("Im Schaltplan sind keine Bauteile für die Stückliste");
        if !sch.warnings.is_empty() {
            msg.push_str(": ");
            msg.push_str(&sch.warnings.join("; "));
        }
        return Err(domain::invalid(msg));
    }
    b.rows = Some(kicad::to_rows(&sch.parts));
    Ok(sch.warnings)
}

async fn create_position(State(st): State<Shared>, User(a): User, Json(b): Json<J>) -> R<J> {
    let id = projects::upsert_position(&st.db, &a, None, data_from_json(&b)?).await?;
    Ok(Json(json!({"id": id})))
}

async fn update_position(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    projects::upsert_position(&st.db, &a, Some(id), data_from_json(&b)?).await?;
    Ok(ok())
}

/// Links positions to a variant: `{"positions": [ids], "variante_id": id}`;
/// `"variante_id": null` removes the link (the key must be there).
async fn project_assign(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    let ids = b
        .get("positions")
        .and_then(|v| v.as_array())
        .ok_or_else(|| domain::invalid("positions: Liste von Positionsnummern"))?
        .iter()
        .map(|x| x.as_i64().ok_or_else(|| domain::invalid(format!("positions: {x} ist keine Positionsnummer"))))
        .collect::<anyhow::Result<Vec<i64>>>()?;
    let vid = match b.get("variante_id") {
        Some(serde_json::Value::Null) => None,
        Some(v) => Some(v.as_i64().ok_or_else(|| domain::invalid("variante_id: Variantennummer oder null"))?),
        None => return Err(domain::invalid("variante_id fehlt (null löst die Zuordnung)").into()),
    };
    // `line`: the positions of a variant's own BOM; given, it must be a name
    let line = match b.get("line") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(s)) => domain::linebom::line_param(Some(s))?.filter(|l| !domain::variants::is_main(Some(l))),
        Some(_) => return Err(domain::invalid("line: main oder der Name einer Variante").into()),
    };
    let n = match line {
        Some(l) => domain::linebom::assign(&st.db, &a, id, l, &ids, vid).await?,
        None => projects::assign_positions(&st.db, &a, id, &ids, vid).await?,
    };
    Ok(Json(json!({"changed": n})))
}

async fn delete_position(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    projects::delete_position(&st.db, &a, id).await?;
    Ok(ok())
}

async fn do_search(State(st): State<Shared>, Query(q): Query<SearchQ>) -> R<Vec<search::Hit>> {
    Ok(Json(search::search(&st.db, q.q.as_deref().unwrap_or(""), q.limit.unwrap_or(30)).await?))
}

async fn printers_list(State(st): State<Shared>) -> R<Vec<crate::db::Row>> {
    Ok(Json(domain::printers::printers(&st.db).await?))
}

async fn printers_media(State(st): State<Shared>) -> R<Vec<crate::db::Row>> {
    Ok(Json(domain::printers::media(&st.db).await?))
}

#[derive(Deserialize)]
struct MediaImport {
    /// CSV text; without it the catalogue shipped with ElagER
    csv: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

async fn printers_media_import(State(st): State<Shared>, User(a): User, Json(b): Json<MediaImport>) -> R<domain::printers::ImportReport> {
    Ok(Json(domain::printers::import_media(&st.db, &a, b.csv.as_deref(), b.dry_run).await?))
}

#[derive(Deserialize)]
struct DiscoverQ {
    /// How long to listen for network printers (ms, default 2500, at most 10000)
    wait: Option<u64>,
}

async fn printers_discover(State(st): State<Shared>, access: Access, Query(q): Query<DiscoverQ>) -> R<Vec<domain::printers::Found>> {
    server_tools_allowed(&st, &access, PROBE)?;
    let wait = std::time::Duration::from_millis(q.wait.unwrap_or(2500).min(10_000));
    Ok(Json(domain::printers::discover(&st.db, wait).await?))
}

#[derive(Deserialize)]
struct PrinterAddr {
    anschluss: String,
    adresse: String,
}

async fn printers_status(State(st): State<Shared>, access: Access, Json(b): Json<PrinterAddr>) -> R<domain::printers::StatusReport> {
    // a printer set up: `einstellungen` (the route's right) is enough; a free address needs `benutzer`
    if !is_known_printer(&st, &b.anschluss, &b.adresse).await {
        server_tools_allowed(&st, &access, PROBE)?;
    }
    server_tools_allowed(&st, &access, SETTINGS)?;
    Ok(Json(domain::printers::status(&st.db, &b.anschluss, &b.adresse).await?))
}

/// Is the medium needed loaded? (before a print)
async fn printers_check(State(st): State<Shared>, access: Access, Json(b): Json<domain::printers::CheckRequest>) -> R<domain::printers::CheckReport> {
    // a printer set up may be asked from anywhere, a free connection only locally
    if b.drucker_id.is_none() {
        server_tools_allowed(&st, &access, PROBE)?;
    }
    Ok(Json(domain::printers::check_loaded(&st.db, &b).await?))
}

/// Prints a label drawn by the client (after the medium check).
async fn printers_print(State(st): State<Shared>, Json(b): Json<domain::printers::PrintRequest>) -> R<domain::printers::PrintReport> {
    Ok(Json(domain::printers::print(&st.db, &b).await?))
}

/// Status of a printer set up plus the printable area of its loaded medium.
async fn printers_area(State(st): State<Shared>, Path(id): Path<i64>) -> R<J> {
    let p = misc::generic_get(&st.db, "elager_drucker", id).await?;
    let t = |k: &str| p.get(k).and_then(crate::db::Value::to_text).unwrap_or_default();
    // an office printer: no medium to report, only whether its queue takes jobs
    if domain::sheet::is_sheet_printer(&p) {
        let (ok, meldung) = domain::sheet::queue_state(&t("adresse")).await;
        return Ok(Json(json!({ "status": null, "area": null, "blatt": { "ok": ok, "meldung": meldung } })));
    }
    let rep = domain::printers::status(&st.db, &t("anschluss"), &t("adresse")).await?;
    let area = domain::printers::area_of(&rep.status).ok();
    Ok(Json(json!({ "status": rep, "area": area })))
}

async fn medium_area(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::printers::PrintArea> {
    Ok(Json(domain::printers::medium_area(&st.db, id).await?))
}

/// A label drawn by the server for a medium, as PNG pages (print preview).
async fn medium_preview(State(st): State<Shared>, Path(id): Path<i64>, Json(job): Json<domain::render::Job>) -> R<domain::printers::Preview> {
    Ok(Json(domain::printers::preview(&st.db, id, &job).await?))
}

#[derive(serde::Deserialize)]
struct PrinterPreview {
    medium_id: Option<i64>,
    etikett: domain::render::Job,
}

/// A label drawn for a printer (an office printer: on sheets; else on the
/// medium given or the printer's own), as PNG pages.
async fn printer_preview(State(st): State<Shared>, Path(id): Path<i64>, Json(b): Json<PrinterPreview>) -> R<domain::printers::Preview> {
    Ok(Json(domain::printers::preview_on(&st.db, id, b.medium_id, &b.etikett).await?))
}

async fn labels_list(State(st): State<Shared>, Path((t, id)): Path<(String, i64)>) -> R<Vec<crate::db::Row>> {
    Ok(Json(domain::printers::labels(&st.db, &t, id).await?))
}

async fn label_save(
    State(st): State<Shared>,
    User(a): User,
    Path((t, id, art)): Path<(String, i64, String)>,
    Json(b): Json<domain::printers::LabelInput>,
) -> R<J> {
    let id = domain::printers::save_label(&st.db, &a, &t, id, &art, b).await?;
    Ok(Json(serde_json::json!({ "ok": true, "id": id })))
}

async fn label_delete(State(st): State<Shared>, User(a): User, Path((t, id, art)): Path<(String, i64, String)>) -> R<J> {
    domain::printers::delete_label(&st.db, &a, &t, id, &art).await?;
    Ok(ok())
}

/// Kinds of boxes (extension v7) with how many boxes are of each.
async fn box_kinds(State(st): State<Shared>) -> R<Vec<crate::db::Row>> {
    Ok(Json(misc::box_kinds(&st.db).await?))
}

/// Supplier offers of a box template (extension v12).
async fn box_offers(State(st): State<Shared>, Path(id): Path<i64>) -> R<Vec<crate::db::Row>> {
    Ok(Json(domain::boxoffers::list(&st.db, id).await?))
}

async fn box_offer_create(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    let oid = domain::boxoffers::create(&st.db, &a, id, data_from_json(&b)?).await?;
    Ok(Json(serde_json::to_value(domain::boxoffers::get(&st.db, oid).await?)?))
}

async fn box_offer_update(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    domain::boxoffers::update(&st.db, &a, id, data_from_json(&b)?).await?;
    Ok(Json(serde_json::to_value(domain::boxoffers::get(&st.db, id).await?)?))
}

async fn box_offer_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::boxoffers::delete(&st.db, &a, id).await?;
    Ok(ok())
}

async fn boxes(State(st): State<Shared>) -> R<Vec<crate::db::Row>> {
    Ok(Json(misc::boxes(&st.db).await?))
}

#[derive(Deserialize, Default)]
struct ScanQ {
    /// `?thorough=1`: a single read on request (button), with the preprocessing ladder
    /// when the plain pass finds nothing; continuous reading leaves it off (CPU).
    #[serde(default)]
    thorough: Option<String>,
}

/// Codes in a camera frame (PNG, JPEG or PGM as body) with what they are in the inventory.
/// At most two pictures are decoded at the same time (CPU); the rest wait.
async fn scan(State(st): State<Shared>, Query(q): Query<ScanQ>, body: axum::body::Bytes) -> R<Vec<domain::scan::ScanHit>> {
    if body.is_empty() {
        return Err(DomainError::Invalid("Kein Bild geschickt".into()).into());
    }
    let thorough = q.thorough.as_deref().is_some_and(|v| matches!(v, "1" | "true"));
    // a thorough read has its own single permit: busy is answered at once (429), not queued
    let permit = if thorough { domain::scan::thorough_permit()? } else { domain::scan::GATE.clone().acquire_owned().await.map_err(anyhow::Error::from)? };
    Ok(Json(domain::scan::scan(&st.db, body, permit, thorough).await?))
}

#[derive(Deserialize)]
struct ScanResolveB {
    codes: Vec<ScanCodeB>,
}

#[derive(Deserialize)]
struct ScanCodeB {
    #[serde(default)]
    format: String,
    text: String,
}

/// Looks codes read before up again (e.g. after booking, for the new stock and places).
async fn scan_resolve(State(st): State<Shared>, Json(b): Json<ScanResolveB>) -> R<Vec<domain::scan::ScanHit>> {
    if b.codes.len() > 10 || b.codes.iter().any(|c| c.text.len() > 4000) {
        return Err(DomainError::Invalid("Zu viele oder zu lange Codes".into()).into());
    }
    let mut out = Vec::new();
    for c in b.codes {
        out.push(domain::scan::resolve(&st.db, domain::scan::Code { format: c.format, text: c.text }).await?);
    }
    Ok(Json(out))
}

async fn ai_endpoints(State(st): State<Shared>) -> R<Vec<crate::aichat::Endpoint>> {
    let ini = crate::settings::ElagerIni::load(st.elager_ini.clone())?;
    // asks each stored server once per session which models read images
    Ok(Json(crate::aichat::endpoints_checked(&ini).await))
}

#[derive(Deserialize)]
struct AiTest {
    name: String,
}

#[derive(Deserialize)]
struct AiVisionTest {
    name: String,
    #[serde(default)]
    model: Option<String>,
}

/// Image test of a model of a stored AI endpoint (button in the settings: sends a
/// tiny picture, which may load the model). Locally or with a token, like the test.
async fn ai_vision_test(State(st): State<Shared>, access: Access, Json(b): Json<AiVisionTest>) -> R<crate::aichat::TestResult> {
    server_tools_allowed(&st, &access, PROBE)?;
    let ini = crate::settings::ElagerIni::load(st.elager_ini.clone())?;
    Ok(Json(crate::aichat::vision_test(&ini, &b.name, b.model.as_deref()).await))
}

/// Connection test of a stored AI endpoint (probes a host: like the database test,
/// only locally or with a token).
async fn ai_test(State(st): State<Shared>, access: Access, Json(b): Json<AiTest>) -> R<crate::aichat::TestResult> {
    server_tools_allowed(&st, &access, PROBE)?;
    let ini = crate::settings::ElagerIni::load(st.elager_ini.clone())?;
    Ok(Json(crate::aichat::test_endpoint(&ini, &b.name).await))
}

/// Model list for the settings form (stored endpoint or the address typed in the
/// form; a typed key only comes in the body). Probes a host: locally or with a token.
/// Accepted by design: whoever may use these tools (this computer, or a token holder)
/// can make the server ask any http(s) address, like the database test; the stored
/// key only goes to the stored address (see `aichat::list_models`).
async fn ai_models(State(st): State<Shared>, access: Access, Json(b): Json<crate::aichat::ModelsReq>) -> R<crate::aichat::TestResult> {
    server_tools_allowed(&st, &access, PROBE)?;
    let ini = crate::settings::ElagerIni::load(st.elager_ini.clone())?;
    Ok(Json(crate::aichat::list_models(&ini, &b).await))
}

async fn ai_chat(State(st): State<Shared>, Json(b): Json<crate::aichat::ChatReq>) -> R<crate::aichat::ChatReply> {
    Ok(Json(crate::aichat::chat(&st, b).await?))
}

#[derive(Deserialize)]
struct StoreInB {
    card: domain::storein::Card,
    /// the user agreed to a compartment holding another variant
    #[serde(default)]
    confirm_occupied: bool,
    /// the id the server gave the card (`Proposed`): it runs once
    #[serde(default)]
    card_id: Option<String>,
}

/// Runs a store-in card of the AI chat (button „Einlagern“): one transaction as
/// the logged-in user. Booking needs `bestand` (route), creating a maker, part
/// or variant also `teile`.
async fn ai_store_in(State(st): State<Shared>, access: Access, User(a): User, Json(b): Json<StoreInB>) -> R<domain::storein::Stored> {
    if let Access::Session(u) = &access {
        if domain::storein::creates_master_data(&b.card) && !u.may(crate::auth::Right::Teile) {
            return Err(DomainError::Forbidden(format!(
                "Keine Berechtigung: für ein neues Bauteil, eine neue Variante oder einen neuen Hersteller fehlt das Recht „{}“ (Rolle {})",
                crate::auth::Right::Teile.label(),
                u.rolle.as_deref().unwrap_or("keine")
            ))
            .into());
        }
    }
    let owner = crate::aichat::store::owner(&access);
    Ok(Json(st.chats.run_card(&st, &owner, b.card_id.as_deref(), domain::storein::execute(&st.db, &a, &b.card, b.confirm_occupied)).await?))
}

/// The card again after the user edited it (names, free compartment, warnings); reads only.
async fn ai_store_in_check(State(st): State<Shared>, Json(b): Json<StoreInB>) -> R<domain::storein::CardView> {
    Ok(Json(domain::storein::check(&st.db, &b.card).await?))
}

#[derive(Deserialize)]
struct TransferB {
    card: domain::storein::TransferCard,
    /// the user agreed to a compartment holding another variant
    #[serde(default)]
    confirm_occupied: bool,
    /// the id the server gave the card (`Proposed`): it runs once
    #[serde(default)]
    card_id: Option<String>,
}

/// Runs a transfer card of the AI chat (button „Umlagern“): one booking
/// transaction as the logged-in user, journaled like `transfer_stock`; each card once.
async fn ai_transfer(State(st): State<Shared>, access: Access, User(a): User, Json(b): Json<TransferB>) -> R<domain::storein::Stored> {
    let owner = crate::aichat::store::owner(&access);
    Ok(Json(st.chats.run_card(&st, &owner, b.card_id.as_deref(), domain::storein::execute_transfer(&st.db, &a, &b.card, b.confirm_occupied)).await?))
}

/// The transfer card again after the user edited it; reads only.
async fn ai_transfer_check(State(st): State<Shared>, Json(b): Json<TransferB>) -> R<domain::storein::TransferView> {
    Ok(Json(domain::storein::check_transfer(&st.db, &b.card).await?))
}

/// May `access` see the cost split per user? With a login only the right
/// `einstellungen`; this computer, the token and an open server see everything.
fn sees_all_costs(access: &Access) -> bool {
    match access {
        Access::Session(u) => u.may(crate::auth::Right::Einstellungen),
        _ => true,
    }
}

/// Claude spending of today and of the month (header, `aichat::costs`).
async fn ai_costs(State(st): State<Shared>, access: Access) -> R<crate::aichat::costs::Summary> {
    let owner = crate::aichat::store::owner(&access);
    Ok(Json(crate::aichat::costs::summary(&st, &owner, sees_all_costs(&access)).await?))
}

/// The organization's cost from the Claude Console (Admin API key, cached; never the key).
async fn ai_costs_org(State(st): State<Shared>) -> R<crate::aichat::costs::Org> {
    let ini = crate::settings::ElagerIni::load(st.elager_ini.clone())?;
    Ok(Json(crate::aichat::costs::org(&ini).await))
}

/// The conversations of the camera chat of this user (newest first; `aichat::store`).
async fn ai_conversations(State(st): State<Shared>, access: Access) -> R<Vec<crate::aichat::store::Summary>> {
    Ok(Json(st.chats.summaries(&st, &crate::aichat::store::owner(&access)).await?))
}

/// „Neues Gespräch“ (the newest one when it is still empty).
async fn ai_conversation_new(State(st): State<Shared>, access: Access) -> R<crate::aichat::store::Summary> {
    Ok(Json(st.chats.create(&st, &crate::aichat::store::owner(&access)).await?))
}

async fn ai_conversation(State(st): State<Shared>, access: Access, Path(id): Path<i64>) -> R<crate::aichat::store::Conversation> {
    Ok(Json(st.chats.load(&st, &crate::aichat::store::owner(&access), id).await?))
}

#[derive(Deserialize)]
struct ConversationB {
    messages: Vec<J>,
    /// the `updated` the tab saw last: another one means another tab saved meanwhile (409)
    #[serde(default)]
    updated: Option<i64>,
}

/// Stores the messages of a conversation (all of them; pictures are left out).
async fn ai_conversation_save(State(st): State<Shared>, access: Access, Path(id): Path<i64>, Json(b): Json<ConversationB>) -> R<crate::aichat::store::Summary> {
    Ok(Json(st.chats.save(&st, &crate::aichat::store::owner(&access), id, &b.messages, b.updated).await?))
}

async fn ai_conversation_delete(State(st): State<Shared>, access: Access, Path(id): Path<i64>) -> R<J> {
    st.chats.delete(&st, &crate::aichat::store::owner(&access), id).await?;
    Ok(ok())
}

/// The print of a camera picture, read by the OCR model (button in the chat window).
async fn ai_ocr(State(st): State<Shared>, Json(b): Json<crate::aichat::OcrReq>) -> R<crate::aichat::OcrReply> {
    Ok(Json(crate::aichat::ocr(&st, b).await?))
}

async fn box_contents(State(st): State<Shared>, access: Access, Path(id): Path<i64>) -> R<Vec<crate::db::Row>> {
    // id 0 = entries without a box
    let mut rows = misc::box_contents(&st.db, if id == 0 { None } else { Some(id) }).await?;
    if !sees_sales(&access) {
        domain::ab_reservation::redact_rows(&mut rows);
    }
    Ok(Json(rows))
}

/// The projects that use a box as Projektkiste or Bestückerkiste.
async fn box_projects(State(st): State<Shared>, Path(id): Path<i64>) -> R<Vec<domain::projectlocation::BoxProject>> {
    Ok(Json(domain::projectlocation::projects_of_box(&st.db, id).await?))
}

async fn box_raster(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::fachraster::LayoutInput>) -> R<domain::fachraster::Layout> {
    Ok(Json(domain::fachraster::save(&st.db, &a, id, &b).await?))
}

#[derive(Deserialize)]
struct PackagesQ {
    q: Option<String>,
    /// Family path ("IC/DIP", sub-families included); "" = without family.
    family: Option<String>,
}

async fn packages(State(st): State<Shared>, Query(q): Query<PackagesQ>) -> R<Vec<crate::db::Row>> {
    Ok(Json(misc::packages(&st.db, q.q.as_deref(), q.family.as_deref()).await?))
}

async fn package_families(State(st): State<Shared>) -> R<Vec<misc::Family>> {
    Ok(Json(misc::package_families(&st.db).await?))
}

#[derive(Deserialize)]
struct FamilyRenameB {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct FamilySetB {
    ids: Vec<i64>,
    family: String,
}

async fn package_family_set(State(st): State<Shared>, User(a): User, Json(b): Json<FamilySetB>) -> R<J> {
    let n = misc::set_package_family(&st.db, &a, &b.ids, &b.family).await?;
    Ok(Json(json!({"changed": n})))
}

async fn package_family_rename(State(st): State<Shared>, User(a): User, Json(b): Json<FamilyRenameB>) -> R<J> {
    let n = misc::rename_package_family(&st.db, &a, &b.from, &b.to).await?;
    Ok(Json(json!({"changed": n})))
}

#[derive(Deserialize)]
struct AdrQ {
    q: Option<String>,
    role: Option<String>,
}

async fn addresses(State(st): State<Shared>, Query(q): Query<AdrQ>) -> R<Vec<crate::db::Row>> {
    Ok(Json(misc::addresses(&st.db, q.q.as_deref(), q.role.as_deref()).await?))
}

#[derive(Deserialize)]
struct KnowledgeQ {
    q: Option<String>,
    /// Category path ("Bauteile/Quarze", sub-categories included); "" = without category.
    topic: Option<String>,
}

async fn knowledge(State(st): State<Shared>, Query(q): Query<KnowledgeQ>) -> R<Vec<crate::db::Row>> {
    Ok(Json(misc::knowledge(&st.db, q.q.as_deref(), q.topic.as_deref()).await?))
}

/// A knowledge entry with its Markdown rendered to HTML (wiki links resolved).
async fn knowledge_page(State(st): State<Shared>, Path(id): Path<i64>) -> R<crate::domain::wiki::WikiPage> {
    Ok(Json(crate::domain::wiki::page(&st.db, Some(id), None).await?))
}

#[derive(Deserialize)]
struct KnowledgeTitleQ {
    title: String,
}

async fn knowledge_page_by_title(State(st): State<Shared>, Query(q): Query<KnowledgeTitleQ>) -> R<crate::domain::wiki::WikiPage> {
    Ok(Json(crate::domain::wiki::page(&st.db, None, Some(&q.title)).await?))
}

#[derive(Deserialize)]
struct PreviewB {
    #[serde(default)]
    markdown: String,
}

/// Live preview of the editor: renders without saving anything.
async fn knowledge_preview(State(st): State<Shared>, Json(b): Json<PreviewB>) -> R<crate::domain::wiki::Rendered> {
    Ok(Json(crate::domain::wiki::render_markdown(&st.db, &b.markdown).await?))
}

async fn knowledge_topics(State(st): State<Shared>) -> R<Vec<misc::Family>> {
    Ok(Json(misc::group_tree(&st.db, misc::KNOWLEDGE_TOPICS).await?))
}

async fn knowledge_topic_set(State(st): State<Shared>, User(a): User, Json(b): Json<FamilySetB>) -> R<J> {
    let n = misc::set_group(&st.db, &a, misc::KNOWLEDGE_TOPICS, &b.ids, &b.family).await?;
    Ok(Json(json!({"changed": n})))
}

/// The editor's save of a knowledge entry: the fields as for `PUT /t/wissen/{id}`
/// plus `base` (from `/knowledge/{id}/html`); changed meanwhile (e.g. a note of
/// the AI) → 409, nothing written.
async fn knowledge_save(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<crate::domain::knowledge::Saved> {
    knowledge_write_allowed(&access, "wissen")?;
    let mut b = b;
    let base = b.as_object_mut().and_then(|o| o.remove("base")).and_then(|v| v.as_str().map(str::to_string)).filter(|s| !s.trim().is_empty());
    let base = base.ok_or_else(|| domain::invalid("Stand der Seite (base) fehlt – Seite neu laden"))?;
    Ok(Json(crate::domain::knowledge::save_gui(&st.db, &a, id, data_from_json(&b)?, &base).await?))
}

async fn knowledge_topic_rename(State(st): State<Shared>, User(a): User, Json(b): Json<FamilyRenameB>) -> R<J> {
    let n = misc::rename_group(&st.db, &a, misc::KNOWLEDGE_TOPICS, &b.from, &b.to).await?;
    Ok(Json(json!({"changed": n})))
}

async fn generic_get(State(st): State<Shared>, Path((t, id)): Path<(String, i64)>) -> R<crate::db::Row> {
    Ok(Json(misc::generic_get(&st.db, &t, id).await?))
}

/// Connection and address of a printer decide where ElagER sends data: changed
/// only locally, with the token or with the right `benutzer` (the status request
/// trusts the table). The same values sent along again (the form sends the whole
/// row) are no change.
async fn printer_target_allowed(st: &AppState, access: &Access, t: &str, id: Option<i64>, b: &J) -> Result<(), ApiError> {
    if !t.eq_ignore_ascii_case("elager_drucker") {
        return Ok(());
    }
    let Some(o) = b.as_object() else { return Ok(()) };
    let sent: Vec<(&str, String)> = o
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("anschluss") || k.eq_ignore_ascii_case("adresse"))
        .map(|(k, v)| (if k.eq_ignore_ascii_case("anschluss") { "anschluss" } else { "adresse" }, v.as_str().map(str::trim).unwrap_or_default().to_string()))
        .collect();
    if sent.is_empty() {
        return Ok(());
    }
    if let Some(id) = id {
        use crate::db::RowExt;
        if let Ok(row) = misc::generic_get(&st.db, "elager_drucker", id).await {
            if sent.iter().all(|(k, v)| row.text(k).unwrap_or_default().trim() == v) {
                return Ok(());
            }
        }
    }
    server_tools_allowed(st, access, PROBE)
}

/// A connection and address of a printer set up (not one of the caller's choice).
async fn is_known_printer(st: &AppState, anschluss: &str, adresse: &str) -> bool {
    st.db
        .query("SELECT ID FROM elager_drucker WHERE Anschluss = ? AND Adresse = ?", &[crate::db::Value::Text(anschluss.trim().to_string()), crate::db::Value::Text(adresse.trim().to_string())])
        .await
        .is_ok_and(|r| !r.is_empty())
}

async fn generic_create(State(st): State<Shared>, access: Access, User(a): User, Path(t): Path<String>, Json(b): Json<J>) -> R<J> {
    knowledge_write_allowed(&access, &t)?;
    printer_target_allowed(&st, &access, &t, None, &b).await?;
    let id = generic_save_any(&st, &a, &t, None, data_from_json(&b)?).await?;
    Ok(Json(json!({"id": id})))
}

/// A box's template (`kistenart_id`) lives with its layout, not in `kiste`: see [`misc::save_box`].
async fn generic_save_any(st: &Shared, a: &domain::Actor, t: &str, id: Option<i64>, data: crate::db::crud::Data) -> anyhow::Result<i64> {
    if t == "kiste" {
        misc::save_box(&st.db, a, id, data).await
    } else {
        misc::generic_save(&st.db, a, t, id, data).await
    }
}

async fn generic_update(State(st): State<Shared>, access: Access, User(a): User, Path((t, id)): Path<(String, i64)>, Json(b): Json<J>) -> R<J> {
    knowledge_write_allowed(&access, &t)?;
    printer_target_allowed(&st, &access, &t, Some(id), &b).await?;
    generic_save_any(&st, &a, &t, Some(id), data_from_json(&b)?).await?;
    Ok(ok())
}

async fn generic_delete(State(st): State<Shared>, access: Access, User(a): User, Path((t, id)): Path<(String, i64)>) -> R<J> {
    knowledge_write_allowed(&access, &t)?;
    misc::generic_delete(&st.db, &a, &t, id).await?;
    Ok(ok())
}

async fn photo(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    match misc::photo(&st.db, id).await? {
        Some((bytes, mime)) => Ok(picture_response(bytes, mime)),
        None => Ok(StatusCode::NOT_FOUND.into_response()),
    }
}

/// A stored picture; an SVG (company logo) opened directly may run nothing and
/// load nothing (sandbox, no sources).
fn picture_response(bytes: Vec<u8>, mime: String) -> Response {
    let mut r = ([(header::CONTENT_TYPE, mime.clone()), (header::CACHE_CONTROL, "private, max-age=300".to_string())], bytes).into_response();
    if mime == "image/svg+xml" {
        let h = r.headers_mut();
        h.insert(header::CONTENT_SECURITY_POLICY, axum::http::HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox"));
        h.insert(header::X_CONTENT_TYPE_OPTIONS, axum::http::HeaderValue::from_static("nosniff"));
    }
    r
}

// ---------------------------------------------------------------------------
// Own company (Einstellungen → Betrieb, table elager_firma)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct CompanyQ {
    /// the version valid on this date (YYYY-MM-DD), default today
    date: Option<String>,
}

/// The version valid today (or on `?date=`), all versions, and whether the
/// table exists.
async fn company_get(State(st): State<Shared>, Query(q): Query<CompanyQ>) -> R<J> {
    use domain::sales_company as sc;
    if !sc::available(&*st.db.schema().await) {
        return Ok(Json(json!({"available": false, "firma": null, "versionen": []})));
    }
    let date = match q.date.as_deref().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => crate::db::value::parse_date(d).ok_or_else(|| DomainError::Invalid(format!("date: „{d}“ ist kein Datum (JJJJ-MM-TT)")))?,
        None => domain::today(),
    };
    Ok(Json(json!({
        "available": true,
        "datum": date,
        "heute": domain::today(),
        "firma": sc::view_on(&st.db, date).await?,
        "versionen": sc::versions(&st.db).await?,
        "kontenrahmen": sc::charts(&st.db).await?,
        "buchungsfaelle": sc::booking_cases().into_iter().map(|(k, l)| json!({"buchungsfall": k, "bezeichnung": l})).collect::<Vec<_>>(),
        "konten": sc::accounts(&st.db, None).await?,
        "bankkonten": sc::bank_accounts(&st.db, None, true).await?,
        "kleinunternehmer_hinweis": sc::KLEINUNTERNEHMER_HINWEIS,
        "logo_max": sc::LOGO_MAX,
        "festschreibung": sc::period_lock(&st.db).await?,
        // e-mail templates: stored (v25), their defaults and placeholders; mail status (no secrets)
        "mail_vorlagen": sc::has_mail_templates(&*st.db.schema().await),
        "mail_standard": mail_defaults(),
        // the purchase order template (v27)
        "mail_vorlagen_bestellung": sc::has_order_mail_templates(&*st.db.schema().await),
        // the fallback [Mail] of the elager.ini; mail accounts: Einstellungen → Mail
        "mail": ini_mail_status(&st).await,
        // only a hint in the company form: a broken list must not stop it
        "mailkonten": domain::mail_accounts::list(&st.db).await.map(|l| l.len()).unwrap_or_else(|e| {
            tracing::warn!("Mailkonten nicht lesbar: {e:#}");
            0
        }),
    })))
}

#[derive(Deserialize)]
struct ValidateQ {
    vat_id: Option<String>,
    /// addresses: a VAT id outside the EU only warns
    #[serde(default)]
    foreign: bool,
    iban: Option<String>,
    bic: Option<String>,
}

/// Checks typed numbers without saving (form hints): per given key
/// `{wert, warnung}` or `{fehler}` (`domain::validate`).
async fn validate_numbers(Query(q): Query<ValidateQ>) -> R<J> {
    use domain::validate as v;
    let res = |r: anyhow::Result<v::Checked>| match r {
        Ok(c) => json!({"wert": c.wert, "warnung": c.warnung}),
        Err(e) => json!({"fehler": e.to_string()}),
    };
    let plain = |r: anyhow::Result<String>| res(r.map(|wert| v::Checked { wert, warnung: None }));
    let mut out = serde_json::Map::new();
    if let Some(s) = q.vat_id.as_deref().filter(|s| !s.trim().is_empty()) {
        out.insert("vat_id".into(), res(if q.foreign { v::vat_id_foreign_ok(s) } else { v::vat_id(s) }));
    }
    if let Some(s) = q.iban.as_deref().filter(|s| !s.trim().is_empty()) {
        out.insert("iban".into(), plain(v::iban(s)));
    }
    if let Some(s) = q.bic.as_deref().filter(|s| !s.trim().is_empty()) {
        out.insert("bic".into(), plain(v::bic(s)));
    }
    Ok(Json(J::Object(out)))
}

#[derive(Deserialize)]
struct ReportQ {
    #[serde(default)]
    warnings: bool,
}

/// Stored VAT ids, IBANs and BICs that fail the check (read-only; customer IBANs masked).
async fn validate_report(State(st): State<Shared>, Query(q): Query<ReportQ>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::validate::report(&st.db, q.warnings).await?)?))
}

#[derive(Deserialize)]
struct PeriodLockB {
    art: String,
    #[serde(default)]
    frist_tage: Option<i64>,
}

/// Chooses the period-lock mode of the journal, once (`domain::sales_company::set_period_lock`).
async fn company_period_lock(State(st): State<Shared>, User(a): User, Json(b): Json<PeriodLockB>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::sales_company::set_period_lock(&st.db, &a, &b.art, b.frist_tage).await?)?))
}

async fn company_versions(State(st): State<Shared>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::sales_company::versions(&st.db).await?)?))
}

async fn company_one(State(st): State<Shared>, Path(id): Path<i64>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::sales_company::get(&st.db, id).await?)?))
}

/// Saves company data (rules: `domain::sales_company::save`).
async fn company_save(State(st): State<Shared>, User(a): User, Json(b): Json<J>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::sales_company::save(&st.db, &a, &b).await?)?))
}

async fn company_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::sales_company::delete(&st.db, &a, id).await?;
    Ok(Json(json!({"deleted": id})))
}

async fn company_logo(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    match domain::sales_company::logo(&st.db, id).await? {
        Some((bytes, mime)) => Ok(picture_response(bytes, mime)),
        None => Ok(StatusCode::NOT_FOUND.into_response()),
    }
}

#[derive(Deserialize)]
struct LogoQ {
    file: Option<String>,
}

/// Upload of the logo: the raw picture (PNG, JPG, SVG) as request body.
async fn company_logo_set(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Query(q): Query<LogoQ>, body: axum::body::Bytes) -> R<J> {
    let f = domain::sales_company::set_logo(&st.db, &a, id, Some((body.to_vec(), q.file))).await?;
    Ok(Json(json!({"logo_id": f, "firma": domain::sales_company::get(&st.db, id).await?})))
}

#[derive(Deserialize)]
struct ChartQ {
    chart: Option<String>,
}

async fn company_accounts(State(st): State<Shared>, Query(q): Query<ChartQ>) -> R<J> {
    use domain::sales_company as sc;
    Ok(Json(json!({
        "kontenrahmen": sc::charts(&st.db).await?,
        "konten": sc::accounts(&st.db, q.chart.as_deref()).await?,
        "buchungsfaelle": sc::booking_cases().into_iter().map(|(k, l)| json!({"buchungsfall": k, "bezeichnung": l})).collect::<Vec<_>>(),
        "aktuell": domain::ledger::current_chart(&st.db).await?,
    })))
}

#[derive(Deserialize)]
struct AccountB {
    kontenrahmen: String,
    buchungsfall: String,
    konto: Option<String>,
    bezeichnung: Option<String>,
}

async fn company_account_set(State(st): State<Shared>, User(a): User, Json(b): Json<AccountB>) -> R<J> {
    let r = domain::sales_company::set_account(&st.db, &a, &b.kontenrahmen, &b.buchungsfall, b.konto.as_deref(), b.bezeichnung.as_deref()).await?;
    Ok(Json(serde_json::to_value(r)?))
}

async fn company_account_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::sales_company::delete_account(&st.db, &a, id).await?;
    Ok(Json(json!({"deleted": id})))
}

#[derive(Deserialize)]
struct ImportB {
    csv: String,
    #[serde(default)]
    overwrite: bool,
    #[serde(default)]
    dry_run: bool,
}

/// Imports an account CSV (a further chart): conflicts are reported, not
/// overwritten unless `overwrite`.
async fn company_accounts_import(State(st): State<Shared>, User(a): User, Json(b): Json<ImportB>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::sales_company::import_accounts(&st.db, &a, &b.csv, b.overwrite, b.dry_run).await?)?))
}

#[derive(Deserialize)]
struct BankQ {
    #[serde(default)]
    all: bool,
}

async fn company_banks(State(st): State<Shared>, Query(q): Query<BankQ>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::sales_company::bank_accounts(&st.db, None, q.all).await?)?))
}

async fn company_bank_save(State(st): State<Shared>, User(a): User, Json(b): Json<J>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::sales_company::save_bank_account(&st.db, &a, None, &b).await?)?))
}

/// Bank accounts of an address (customer): only with the right `einstellungen`.
async fn address_banks(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<BankQ>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::sales_company::bank_accounts(&st.db, Some(id), q.all).await?)?))
}

async fn address_bank_save(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::sales_company::save_bank_account(&st.db, &a, Some(id), &b).await?)?))
}

async fn company_logo_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::sales_company::set_logo(&st.db, &a, id, None).await?;
    Ok(Json(json!({"logo_id": null, "firma": domain::sales_company::get(&st.db, id).await?})))
}

#[derive(Deserialize)]
struct PhotoAddQ {
    name: Option<String>,
    file: Option<String>,
    main: Option<bool>,
}

/// Upload of a picture: the raw image bytes as request body.
async fn photo_add(
    State(st): State<Shared>,
    User(a): User,
    Path((kind, id)): Path<(String, i64)>,
    Query(q): Query<PhotoAddQ>,
    body: axum::body::Bytes,
) -> R<J> {
    let p = domain::photos::NewPhoto { bytes: body.to_vec(), name: q.name, file: q.file, main: q.main };
    let fid = domain::photos::add(&st.db, &a, &kind, id, p).await?;
    Ok(Json(json!({"photo_id": fid, "photos": domain::photos::list(&st.db, &kind, id).await?})))
}

async fn photo_list(State(st): State<Shared>, Path((kind, id)): Path<(String, i64)>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::photos::list(&st.db, &kind, id).await?)?))
}

#[derive(Deserialize)]
struct PhotoMainB {
    photo_id: Option<i64>,
}

async fn photo_main(State(st): State<Shared>, User(a): User, Path((kind, id)): Path<(String, i64)>, Json(b): Json<PhotoMainB>) -> R<J> {
    domain::photos::assign(&st.db, &a, &kind, id, b.photo_id).await?;
    Ok(Json(serde_json::to_value(domain::photos::list(&st.db, &kind, id).await?)?))
}

/// Changes the caption of a picture: body `{"bezeichnung": "…"}` (required;
/// empty or null clears it). Answers with the picture's row (without image data).
async fn photo_update(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<J>) -> R<J> {
    let caption = match b.get("bezeichnung") {
        Some(J::String(s)) => Some(s.clone()),
        Some(J::Null) => None,
        Some(_) => return Err(domain::invalid("bezeichnung muss ein Text sein").into()),
        None => return Err(domain::invalid("bezeichnung fehlt (leer oder null entfernt die Bildunterschrift)").into()),
    };
    domain::photos::set_caption(&st.db, &a, id, caption).await?;
    let r = st.db.query_one("SELECT ID, Bezeichnung, BildTyp, BildDatei FROM foto WHERE ID = ?", &[crate::db::Value::Int(id)]).await?;
    Ok(Json(serde_json::to_value(r)?))
}

async fn photo_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::photos::delete(&st.db, &a, id).await?;
    Ok(ok())
}

#[derive(Deserialize)]
struct FilesQ {
    path: String,
    /// List all files below the directory (depth-limited) instead of one level.
    #[serde(default)]
    find: bool,
}

#[derive(Deserialize)]
struct StoredQ {
    path: String,
}

/// WebDAV address (`/dav/<root>/<rel>/`) of a project folder or file given in EleLa's
/// form; `path: null` when it is not inside a document root. `writable`: below a
/// folder of `[Dateien] DavSchreibbar`. `project`: WebDAV address of the KiCad project
/// file (the folder's `.kicad_pro`; a stored schematic or board path gives its
/// `.kicad_pro` if there is one, else the file itself), for the link helper
/// (`elager://kicad?url=…`); null when there is none.
async fn files_dav(State(st): State<Shared>, Query(q): Query<StoredQ>) -> R<J> {
    if !st.files.enabled() {
        return Ok(Json(json!({ "path": null, "writable": false, "project": null })));
    }
    let local = resolve_blocking(&st, &q.path).await?;
    let fa = st.files.clone();
    let (loc, writable, project) = tokio::task::spawn_blocking(move || match local {
        Some(p) => {
            let loc = crate::dav::location(&fa, &p);
            let project = loc
                .as_ref()
                .and_then(|_| crate::domain::kicad::project_file(&p))
                .and_then(|f| std::fs::canonicalize(f).ok())
                .filter(|f| fa.allowed(f))
                .and_then(|f| crate::dav::location(&fa, &f));
            (loc, crate::dav::writable(&fa, &p), project)
        }
        None => (None, false, None),
    })
    .await
    .map_err(anyhow::Error::from)?;
    Ok(Json(json!({ "path": loc, "writable": writable, "project": project })))
}

/// EleLa form of a path chosen on the server (`($H)\…`, `\\PDC\…`), for the database.
async fn files_stored(State(st): State<Shared>, access: Access, Query(q): Query<StoredQ>) -> R<J> {
    server_tools_allowed(&st, &access, PATH_RIGHTS)?;
    let ph = projects::placeholders(&st.db).await?;
    let fa = st.files.clone();
    let stored = tokio::task::spawn_blocking(move || {
        // canonical for the comparison only; nothing applies → the path as chosen
        let local = std::fs::canonicalize(&q.path).map(|c| c.to_string_lossy().into_owned());
        local.ok().and_then(|l| fa.stored(&l, &ph)).or_else(|| fa.stored(&q.path, &ph)).unwrap_or(q.path)
    })
    .await
    .map_err(anyhow::Error::from)?;
    Ok(Json(json!({ "stored": stored })))
}

/// Local path of a stored EleLa path (`($H)\…`, `\\PDC\…`), where the folder chooser
/// opens; the path as given when nothing translates it.
async fn files_local(State(st): State<Shared>, access: Access, Query(q): Query<StoredQ>) -> R<J> {
    server_tools_allowed(&st, &access, PATH_RIGHTS)?;
    let ph = projects::placeholders(&st.db).await?;
    let local = st.files.translate(&q.path, &ph).map(|p| p.to_string_lossy().into_owned()).unwrap_or(q.path);
    Ok(Json(json!({ "local": local })))
}

/// EleLa's `Handbuch` columns are VARCHAR(250).
const HANDBUCH_MAX: usize = 250;
/// Uploads stored at the same time (each may hold up to 64 MB in memory).
pub(crate) static UPLOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Deserialize)]
struct UploadQ {
    /// File name as the browser knows it.
    name: String,
    /// Link the file as datasheet of this part …
    part_id: Option<i64>,
    /// … or of this variant (stored below its part's type path).
    variant_id: Option<i64>,
}

/// Stores a document in the manuals folder below the part's type path
/// (`($H)\Aktive Bauteile\Transceiver\…`) and links it as datasheet of the part or
/// variant. Never overwrites a file; the same content is reused.
async fn files_upload(State(st): State<Shared>, access: Access, User(a): User, Query(q): Query<UploadQ>, body: axum::body::Bytes) -> R<J> {
    use crate::db::RowExt;
    let Some(dir) = st.files.handbuch.clone() else {
        return Err(DomainError::Conflict(
            "Kein Handbuch-Ordner eingerichtet: unter Einstellungen → ElageR.ini → Dokumente → Handbuch-Ordner eintragen und ElagER neu starten".into(),
        )
        .into());
    };
    if st.db.readonly {
        return Err(DomainError::Conflict("Datenbank ist schreibgeschützt geöffnet – es wird nichts abgelegt".into()).into());
    }
    // writes bytes onto the server: only locally or with a token, like the folder chooser
    server_tools_allowed(&st, &access, &[crate::auth::Right::Teile])?;
    if q.part_id.is_some() == q.variant_id.is_some() {
        return Err(domain::invalid("Genau eines von part_id oder variant_id angeben – die Datei wird dort als Datenblatt eingetragen").into());
    }
    // the part whose type path names the subfolder
    let part_id = match (q.part_id, q.variant_id) {
        (Some(p), _) => Some(p),
        (None, Some(v)) => Some(
            crate::db::crud::get(&st.db, "bauteilvariante", v)
                .await?
                .and_then(|r| r.int("bauteil_id"))
                .ok_or_else(|| DomainError::NotFound(format!("Variante #{v} nicht gefunden")))?,
        ),
        _ => None,
    };
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let sub: Vec<String> = match part_id {
        Some(p) => {
            let b = crate::db::crud::get(&st.db, "bauteil", p).await?.ok_or_else(|| DomainError::NotFound(format!("Bauteil #{p} nicht gefunden")))?;
            match b.int("tree_typ_id") {
                Some(t) => parts::type_path(&st.db, t).await?.split(" > ").map(str::to_string).collect(),
                None => vec![],
            }
        }
        None => vec![],
    };
    let name = q.name.clone();
    let (path, reused) = tokio::task::spawn_blocking(move || crate::files::save_upload(&dir, &sub, &name, &body))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(|e| DomainError::Invalid(e.to_string()))?;
    let ph = projects::placeholders(&st.db).await?;
    let local = path.to_string_lossy().into_owned();
    let stored = st.files.stored(&local, &ph).unwrap_or(local);
    // a new file that cannot be linked is removed again (a reused one stays)
    let discard = |msg: String| {
        if !reused {
            let _ = std::fs::remove_file(&path);
        }
        msg
    };
    if stored.chars().count() > HANDBUCH_MAX {
        return Err(DomainError::Invalid(discard(format!(
            "Pfad zu lang für EleLa ({} von höchstens {HANDBUCH_MAX} Zeichen): {stored} – Datei mit kürzerem Namen hochladen",
            stored.chars().count()
        )))
        .into());
    }
    let data = data_from_json(&json!({ "handbuch": stored }))?;
    let linked = match (q.variant_id, q.part_id) {
        (Some(v), _) => parts::update_variant(&st.db, &a, v, data).await,
        (None, Some(p)) => parts::update_part(&st.db, &a, p, data).await,
        _ => Ok(()),
    };
    if let Err(e) = linked {
        discard(String::new());
        return Err(e.into());
    }
    Ok(Json(json!({ "stored": stored, "reused": reused })))
}

/// Resolves an EleLa path off the async workers (slow network shares).
pub async fn resolve_blocking(st: &AppState, raw: &str) -> anyhow::Result<Option<std::path::PathBuf>> {
    let ph = projects::placeholders(&st.db).await?;
    let fa = st.files.clone();
    let raw = raw.to_string();
    Ok(tokio::task::spawn_blocking(move || fa.resolve(&raw, &ph)).await?)
}

/// Largest file delivered in one piece.
const MAX_FILE: u64 = 256 * 1024 * 1024;
/// Largest STEP file the 3D viewer triangulates in the browser (also in Model3D.svelte).
const MAX_STEP: u64 = 50 * 1024 * 1024;

/// Types a browser may show inline; everything else (HTML, SVG, …) is a download,
/// so files from the document folders can never run script on the API's origin.
fn inline_safe(mime: &str) -> bool {
    matches!(mime, "application/pdf" | "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp" | "text/plain")
}

/// File or directory listing for a path as EleLa stores it (`($P)\…`, `\\PDC\…`, local).
async fn files(State(st): State<Shared>, Query(q): Query<FilesQ>) -> Result<Response, ApiError> {
    let not_found = |msg: &str| (StatusCode::NOT_FOUND, Json(json!({"error": msg}))).into_response();
    if !st.files.enabled() {
        return Ok(not_found("Dateizugriff ist nicht eingerichtet (Server mit --doc-root starten)"));
    }
    let Some(p) = resolve_blocking(&st, &q.path).await? else {
        return Ok(not_found("Datei nicht gefunden oder nicht freigegeben"));
    };
    let meta = tokio::fs::metadata(&p).await.map_err(anyhow::Error::from)?;
    if meta.is_dir() && q.find {
        let fa = st.files.clone();
        let root = p.clone();
        let found = tokio::task::spawn_blocking(move || crate::files::find_files(&fa, &root, 6, 5000))
            .await
            .map_err(anyhow::Error::from)?;
        let mut entries: Vec<J> = found
            .into_iter()
            .map(|(f, m)| {
                let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let modified = m.modified().ok().map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string());
                json!({
                    "kind": crate::files::classify(&name),
                    "rel": f.strip_prefix(&p).unwrap_or(&f).display().to_string(),
                    "name": name,
                    "path": f.display().to_string(),
                    "is_dir": false,
                    "size": m.len(),
                    "modified": modified,
                })
            })
            .collect();
        entries.sort_by(|a, b| a["rel"].as_str().unwrap_or("").to_lowercase().cmp(&b["rel"].as_str().unwrap_or("").to_lowercase()));
        return Ok(Json(json!({ "path": p.display().to_string(), "entries": entries })).into_response());
    }
    if meta.is_dir() {
        let mut entries = Vec::new();
        let mut rd = tokio::fs::read_dir(&p).await.map_err(anyhow::Error::from)?;
        while let Some(e) = rd.next_entry().await.map_err(anyhow::Error::from)? {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let c = match tokio::fs::canonicalize(e.path()).await {
                Ok(c) if st.files.allowed(&c) => c,
                _ => continue, // symlink leading outside the document roots
            };
            let Ok(m) = tokio::fs::metadata(&c).await else { continue };
            let modified = m.modified().ok().map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d %H:%M").to_string());
            entries.push(json!({
                "kind": if m.is_dir() { "dir" } else { crate::files::classify(&name) },
                "name": name,
                "path": e.path().display().to_string(),
                "is_dir": m.is_dir(),
                "size": if m.is_file() { Some(m.len()) } else { None },
                "modified": modified,
            }));
        }
        entries.sort_by(|a, b| {
            (!a["is_dir"].as_bool().unwrap_or(false), a["name"].as_str().unwrap_or("").to_lowercase())
                .cmp(&(!b["is_dir"].as_bool().unwrap_or(false), b["name"].as_str().unwrap_or("").to_lowercase()))
        });
        let parent = p.parent().filter(|pp| st.files.allowed(pp)).map(|pp| pp.display().to_string());
        return Ok(Json(json!({ "path": p.display().to_string(), "parent": parent, "entries": entries })).into_response());
    }
    if meta.len() > MAX_FILE {
        return Ok((StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error": "Datei ist zu groß"}))).into_response());
    }
    let file = tokio::fs::File::open(&p).await.map_err(anyhow::Error::from)?;
    let len = meta.len();
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(tokio::io::AsyncReadExt::take(file, len)));
    let mime = mime_guess::from_path(&p).first_or_octet_stream().essence_str().to_string();
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let enc = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC).to_string();
    let (ctype, disp) = if inline_safe(&mime) {
        (mime, "inline")
    } else {
        ("application/octet-stream".to_string(), "attachment")
    };
    Ok((
        [
            (header::CONTENT_TYPE, ctype),
            (header::CONTENT_DISPOSITION, format!("{disp}; filename*=UTF-8''{enc}")),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, "private, max-age=60".to_string()),
            (header::REFERRER_POLICY, "no-referrer".to_string()),
            (header::CONTENT_LENGTH, len.to_string()),
        ],
        body,
    )
        .into_response())
}

/// A document path that must name an existing file (not a folder).
async fn resolve_file(st: &AppState, raw: &str) -> Result<Result<std::path::PathBuf, Response>, ApiError> {
    if !st.files.enabled() {
        return Ok(Err((StatusCode::NOT_FOUND, Json(json!({"error": "Dateizugriff ist nicht eingerichtet (Server mit --doc-root starten)"}))).into_response()));
    }
    match resolve_blocking(st, raw).await?.filter(|p| p.is_file()) {
        Some(p) => Ok(Ok(p)),
        None => Ok(Err((StatusCode::NOT_FOUND, Json(json!({"error": "Datei nicht gefunden oder nicht freigegeben"}))).into_response())),
    }
}

/// The mesh the 3D viewer shows for a CAD file (see `files::mesh_for`); the format
/// is in `X-ElageR-Mesh` (glb, stl, obj, step), the file it came from in `X-ElageR-Mesh-File`.
async fn files_model(State(st): State<Shared>, Query(q): Query<FilesQ>) -> Result<Response, ApiError> {
    let p = match resolve_file(&st, &q.path).await? {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let fa = st.files.clone();
    let src = p.clone();
    let Some((mesh, kind)) = tokio::task::spawn_blocking(move || crate::files::mesh_for(&fa, &src)).await.map_err(anyhow::Error::from)? else {
        let stem = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return Ok((
            StatusCode::NOT_FOUND,
            Json(json!({"error": format!("Kein 3D-Netz zu dieser Datei. Lege daneben ein „{stem}.glb“ (oder .stl/.obj) ab, z. B. als Export aus SolidCraft.")})),
        )
            .into_response());
    };
    let len = tokio::fs::metadata(&mesh).await.map_err(anyhow::Error::from)?.len();
    if len > MAX_FILE {
        return Ok((StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error": "3D-Netz ist zu groß"}))).into_response());
    }
    // STEP is triangulated in the browser: its memory need is a multiple of the file size
    if kind == "step" && len > MAX_STEP {
        let stem = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        return Ok((
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({"error": format!(
                "STEP-Datei ist mit {} MB zu groß für die Anzeige im Browser (höchstens {} MB). Lege daneben ein „{stem}.glb“ ab (Export aus dem CAD-Programm), dann zeigt ElagER dieses.",
                len.div_ceil(1024 * 1024),
                MAX_STEP / (1024 * 1024)
            )})),
        )
            .into_response());
    }
    let bytes = tokio::fs::read(&mesh).await.map_err(anyhow::Error::from)?;
    let name = mesh.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let enc = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC).to_string();
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, "private, max-age=60".to_string()),
            (header::HeaderName::from_static("x-elager-mesh"), kind.to_string()),
            (header::HeaderName::from_static("x-elager-mesh-file"), enc),
        ],
        bytes,
    )
        .into_response())
}

/// Features, components and thumbnail flag of a SolidCraft design (`.sc`).
async fn files_sc(State(st): State<Shared>, Query(q): Query<FilesQ>) -> Result<Response, ApiError> {
    let p = match resolve_file(&st, &q.path).await? {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let fa = st.files.clone();
    let res = tokio::task::spawn_blocking(move || {
        let mut info = crate::files::sc_info(&p)?;
        info["mesh"] = json!(crate::files::mesh_for(&fa, &p).map(|(m, _)| m.file_name().map(|n| n.to_string_lossy().into_owned())));
        anyhow::Ok(info)
    })
    .await
    .map_err(anyhow::Error::from)?;
    match res {
        Ok(info) => Ok(Json(info).into_response()),
        Err(e) => Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": e.to_string()}))).into_response()),
    }
}

/// The thumbnail SolidCraft keeps in a design.
async fn files_sc_thumb(State(st): State<Shared>, Query(q): Query<FilesQ>) -> Result<Response, ApiError> {
    let p = match resolve_file(&st, &q.path).await? {
        Ok(p) => p,
        Err(r) => return Ok(r),
    };
    let png = tokio::task::spawn_blocking(move || crate::files::sc_thumbnail(&p)).await.map_err(anyhow::Error::from)?;
    match png {
        Ok(Some(b)) => Ok((
            [
                (header::CONTENT_TYPE, "image/png".to_string()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                (header::CACHE_CONTROL, "private, max-age=60".to_string()),
            ],
            b,
        )
            .into_response()),
        Ok(None) => Ok((StatusCode::NOT_FOUND, Json(json!({"error": "Die Datei hat kein Vorschaubild"}))).into_response()),
        Err(e) => Ok((StatusCode::UNPROCESSABLE_ENTITY, Json(json!({"error": e.to_string()}))).into_response()),
    }
}

/// Directory as ZIP download (e.g. the Gerber folder for the board house).
async fn files_zip(State(st): State<Shared>, Query(q): Query<FilesQ>) -> Result<Response, ApiError> {
    let Some(p) = resolve_blocking(&st, &q.path).await?.filter(|p| p.is_dir()) else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({"error": "Ordner nicht gefunden oder nicht freigegeben"}))).into_response());
    };
    // at most two archives in memory at a time
    static ZIPS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let _permit = ZIPS.acquire().await.map_err(anyhow::Error::from)?;
    let fa = st.files.clone();
    let dir = p.clone();
    let bytes = match tokio::task::spawn_blocking(move || crate::files::zip_dir(&fa, &dir, MAX_FILE)).await.map_err(anyhow::Error::from)? {
        Ok(b) => b,
        Err(e) => return Ok((StatusCode::PAYLOAD_TOO_LARGE, Json(json!({"error": e.to_string()}))).into_response()),
    };
    let name = format!("{}.zip", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "ordner".into()));
    let enc = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC).to_string();
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{enc}")),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::REFERRER_POLICY, "no-referrer".to_string()),
        ],
        bytes,
    )
        .into_response())
}

/// Project folder resolved inside the document roots, or the reason why not.
async fn project_dir(st: &AppState, raw: &str) -> Result<std::path::PathBuf, ApiError> {
    if !st.files.enabled() {
        return Err(DomainError::Conflict(
            "Der Projektordner ist nicht freigegeben: unter Einstellungen → ElageR.ini → Dateien → DocRoot den Ordner eintragen (z. B. ~/Nextcloud/KiCAD) und ElagER neu starten".into(),
        )
        .into());
    }
    Ok(resolve_blocking(st, raw)
        .await?
        .ok_or_else(|| DomainError::NotFound("Projektordner nicht gefunden oder nicht freigegeben".into()))?)
}

/// Folder of project `id`: None when none is stored, an error when it cannot be used.
pub async fn project_folder(st: &AppState, id: i64) -> Result<Option<std::path::PathBuf>, ApiError> {
    use crate::db::RowExt;
    // a project in the trash has no folder to show (snapshots, archives, wiki)
    let p = projects::ensure_live(&st.db, id).await?;
    let Some(raw) = p.text("handbuch").filter(|h| !h.trim().is_empty()) else { return Ok(None) };
    let dir = project_dir(st, &raw).await?;
    if !dir.is_dir() {
        return Err(DomainError::NotFound(format!("Projektordner {raw} ist kein Ordner")).into());
    }
    Ok(Some(dir))
}

async fn project_revisions(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::revisions::Overview> {
    let dir = project_folder(&st, id).await.map_err(ApiError::message);
    Ok(Json(domain::revisions::overview(&st.db, id, dir).await?))
}

async fn project_release(
    State(st): State<Shared>,
    access: Access,
    User(a): User,
    Path(id): Path<i64>,
    Json(b): Json<domain::revisions::NewRevision>,
) -> R<domain::revisions::Released> {
    let dir = if b.ohne_tag { None } else { project_folder(&st, id).await? };
    // no push into the folder's repository and no lock change while the tag is made
    let _g = match &dir {
        Some(d) => domain::folderlocks::guard(&[domain::folderlocks::key(&st.files, d).unwrap_or_else(|| d.clone())]).await,
        None => Vec::new(),
    };
    if dir.is_some() {
        // the tag is written into the folder's repository (on a variant: its branch)
        check_line_lock(&st, id, b.variante.as_deref(), lock_writer(&access).as_deref()).await?;
        check_kicad_closed(&st, id, b.variante.as_deref()).await?;
    }
    Ok(Json(domain::revisions::release(&st.db, &a, id, &b, dir).await?))
}

/// Refuses a release while line `variant` of project `id` is locked at all,
/// also by the releasing user: the lock means KiCad has the project open (an
/// elager-cli checkout or KiCad over WebDAV), and KiCad would write the old
/// text variables back when saving ([`crate::kicadvars`]).
pub async fn check_kicad_closed(st: &AppState, id: i64, variant: Option<&str>) -> anyhow::Result<()> {
    let name = match domain::variants::is_main(variant) {
        true => None,
        false => Some(domain::variants::find(&st.db, id, variant).await?.name),
    };
    match domain::folderlocks::of_line(&st.db, &st.files, id, name.as_deref()).await? {
        Some(lk) => Err(domain::conflict(format!("Projekt in KiCad schließen, dann freigeben (Sperre {} von {} seit {})", lk.shown(), lk.holder_shown(), lk.since_shown()))),
        None => Ok(()),
    }
}

/// Refuses a release on line `variant` (None: main line) of project `id`
/// while someone other than `writer` holds that line's lock.
pub async fn check_line_lock(st: &AppState, id: i64, variant: Option<&str>, writer: Option<&str>) -> anyhow::Result<()> {
    if domain::variants::is_main(variant) {
        return domain::folderlocks::check_project(&st.db, &st.files, id, writer).await;
    }
    let l = domain::variants::find(&st.db, id, variant).await?;
    match domain::folderlocks::of_line(&st.db, &st.files, id, Some(&l.name)).await? {
        Some(lk) if !writer.is_some_and(|w| lk.held_by(w)) => Err(domain::folderlocks::locked_error(&lk)),
        _ => Ok(()),
    }
}

#[derive(Deserialize, Default)]
struct LineQ {
    #[serde(default)]
    variant: Option<String>,
}

async fn project_unfreeze(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Query(q): Query<LineQ>) -> R<J> {
    if let Some(v) = q.variant.filter(|v| !domain::variants::is_main(Some(v))) {
        let vid = domain::revisions::unfreeze_variant(&st.db, &a, id, &v).await?;
        return Ok(Json(json!({"ok": true, "variant": v, "was_frozen_at": vid})));
    }
    let copy = domain::revisions::unfreeze(&st.db, &a, id).await?;
    Ok(Json(json!({"ok": true, "copy_id": copy})))
}

/// The lines of a project (main and variants) with the lock of each.
async fn project_variants(State(st): State<Shared>, Path(id): Path<i64>) -> R<J> {
    let lines = domain::variants::list(&st.db, id).await?;
    let locks = domain::folderlocks::of_project_all(&st.db, &st.files, id).await.unwrap_or_default();
    let out: Vec<J> = lines
        .into_iter()
        .map(|l| {
            let lock = locks.iter().find(|k| k.variant.as_deref().map(str::to_lowercase) == l.variant().map(str::to_lowercase));
            let mut v = serde_json::to_value(&l).unwrap_or_default();
            v["lock"] = serde_json::to_value(lock).unwrap_or_default();
            v
        })
        .collect();
    Ok(Json(json!({"lines": out, "available": domain::variants::available(&*st.db.schema().await)})))
}

/// Creates a variant: its branch in the project's repository (under the
/// folder's guard: no push in between), then its row.
pub async fn create_line_variant(st: &AppState, actor: &domain::Actor, id: i64, nv: &domain::variants::NewVariant) -> Result<domain::variants::Line, ApiError> {
    let dir = project_folder(st, id)
        .await?
        .ok_or_else(|| DomainError::Conflict("Für dieses Projekt ist kein Projektordner eingetragen – Varianten brauchen sein Git-Repository".into()))?;
    let _g = domain::folderlocks::guard(&[domain::folderlocks::key(&st.files, &dir).unwrap_or_else(|| dir.clone())]).await;
    Ok(domain::variants::create(&st.db, actor, id, &dir, nv).await?)
}

/// Deletes a variant (its branch kept as a ref, see [`domain::variants::delete`]).
pub async fn delete_line_variant(st: &AppState, actor: &domain::Actor, id: i64, name: &str) -> Result<domain::variants::Deleted, ApiError> {
    // an unreachable folder is an error, not "no folder": the branch must be
    // checked and kept, never left behind (variants::delete refuses without it)
    let dir = project_folder(st, id).await?;
    let _g = match &dir {
        Some(d) => domain::folderlocks::guard(&[domain::folderlocks::key(&st.files, d).unwrap_or_else(|| d.clone())]).await,
        None => Vec::new(),
    };
    Ok(domain::variants::delete(&st.db, &st.files, actor, id, dir.as_deref(), name).await?)
}

async fn project_variant_create(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::variants::NewVariant>) -> R<domain::variants::Line> {
    Ok(Json(create_line_variant(&st, &a, id, &b).await?))
}

#[derive(Deserialize)]
struct VariantUpdate {
    #[serde(default)]
    display_name: Option<String>,
}

async fn project_variant_update(State(st): State<Shared>, User(a): User, Path((id, name)): Path<(i64, String)>, Json(b): Json<VariantUpdate>) -> R<domain::variants::Line> {
    Ok(Json(domain::variants::set_display_name(&st.db, &a, id, Some(&name), b.display_name.as_deref()).await?))
}

async fn project_variant_delete(State(st): State<Shared>, User(a): User, Path((id, name)): Path<(i64, String)>) -> R<domain::variants::Deleted> {
    Ok(Json(delete_line_variant(&st, &a, id, &name).await?))
}

/// Metadata (Bezeichnung, Beschreibung, Status, Bearbeiter) of an existing
/// version, like the MCP tool update_project_revision: frozen projects too,
/// version, revision, tag and repository untouched. Answered like one version
/// of the revisions overview.
async fn project_revision_update(State(st): State<Shared>, User(a): User, Path((id, vid)): Path<(i64, i64)>, Json(m): Json<domain::revisions::MetaChange>) -> R<J> {
    let row = domain::revisions::update_meta(&st.db, &a, id, vid, &m).await?;
    // saved: the answer is built from the row; without folder no tag state
    let dir = project_folder(&st, id).await.ok().flatten();
    let line = domain::variants::line_of_version(&st.db, vid).await.unwrap_or(None);
    // the line's frozen state afterwards: "storniert" may have moved it
    let frozen = domain::revisions::line_frozen(&st.db, id, line.as_deref()).await.ok().flatten();
    let mut j = domain::revisions::describe(row, line, dir.as_deref()).await;
    j["line_frozen"] = serde_json::to_value(frozen).unwrap_or_default();
    Ok(Json(j))
}

async fn project_revision_positions(State(st): State<Shared>, Path((id, vid)): Path<(i64, i64)>) -> R<Vec<crate::db::Row>> {
    Ok(Json(domain::revisions::positions_at(&st.db, id, vid).await?))
}

/// Read-only copy of a released version's files: its path is used like the project folder.
async fn project_revision_snapshot(State(st): State<Shared>, Path((id, vid)): Path<(i64, i64)>) -> R<J> {
    let dir = project_folder(&st, id)
        .await?
        .ok_or_else(|| DomainError::Conflict("Für dieses Projekt ist kein Projektordner eingetragen".into()))?;
    let cache = st.files.snapshots.clone().ok_or_else(|| DomainError::Conflict("Dateizugriff ist nicht eingerichtet".into()))?;
    let path = domain::revisions::snapshot(&st.db, id, vid, &dir, &cache).await?;
    Ok(Json(json!({"path": path.display().to_string()})))
}

/// Read-only copy of the head of a variant's branch: its path is used like the
/// project folder (files, 3D, Gerber view); reading the project is enough.
async fn project_variant_snapshot(State(st): State<Shared>, Path((id, name)): Path<(i64, String)>) -> R<domain::lineview::LineSnapshot> {
    let dir = project_folder(&st, id)
        .await?
        .ok_or_else(|| DomainError::Conflict("Für dieses Projekt ist kein Projektordner eingetragen".into()))?;
    let cache = st.files.snapshots.clone().ok_or_else(|| DomainError::Conflict("Dateizugriff ist nicht eingerichtet".into()))?;
    let mut snap = domain::lineview::snapshot(&st.db, id, &dir, &cache, &name).await?;
    if !crate::dav::roots(&st.files).is_empty() {
        snap.dav = Some(crate::dav::variant_location(id, &snap.line));
    }
    Ok(Json(snap))
}

/// The bill of materials of a variant (its own positions).
async fn project_variant_positions(State(st): State<Shared>, Path((id, name)): Path<(i64, String)>) -> R<Vec<crate::db::Row>> {
    Ok(Json(domain::linebom::positions(&st.db, id, &name).await?))
}

async fn project_variant_position_delete(State(st): State<Shared>, User(a): User, Path((id, name, pos)): Path<(i64, String, i64)>) -> R<J> {
    domain::linebom::delete_position(&st.db, &a, id, &name, pos).await?;
    Ok(ok())
}

/// Files of a released revision as ZIP (`git archive` of its tag).
async fn project_revision_archive(State(st): State<Shared>, Path((id, vid)): Path<(i64, i64)>) -> Result<Response, ApiError> {
    use crate::db::RowExt;
    let v = crate::db::crud::get(&st.db, "projektversion", vid)
        .await?
        .filter(|v| v.int("projekt_id") == Some(id))
        .ok_or_else(|| DomainError::NotFound(format!("Version #{vid} nicht gefunden")))?;
    let tag = domain::revisions::git_ref(&v)
        .map(|g| g.0)
        .ok_or_else(|| DomainError::Conflict("Diese Version hat keinen Git-Tag".into()))?;
    let dir = project_folder(&st, id)
        .await?
        .ok_or_else(|| DomainError::Conflict("Für dieses Projekt ist kein Projektordner eingetragen".into()))?;
    let base = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "projekt".into());
    let prefix = format!("{base}-{tag}");
    static ZIPS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let _permit = ZIPS.acquire().await.map_err(anyhow::Error::from)?;
    let bytes = crate::gitrepo::archive_zip(&dir, &tag, &prefix).await.map_err(|e| DomainError::Conflict(e.to_string()))?;
    let enc = percent_encoding::utf8_percent_encode(&format!("{prefix}.zip"), percent_encoding::NON_ALPHANUMERIC).to_string();
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{enc}")),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::REFERRER_POLICY, "no-referrer".to_string()),
        ],
        bytes,
    )
        .into_response())
}

/// State of a Gerber ZIP: `version` = that release's git tag; without it the
/// head of `line` (default main) – the "Arbeitsstand" of the project view.
#[derive(Deserialize, Default)]
struct GerberQ {
    version: Option<i64>,
    line: Option<String>,
}

async fn gerber_plan(st: &AppState, id: i64, q: &GerberQ) -> Result<domain::gerberzip::Plan, ApiError> {
    let dir = project_folder(st, id)
        .await?
        .ok_or_else(|| DomainError::Conflict("Für dieses Projekt ist kein Projektordner eingetragen".into()))?;
    let line = domain::linebom::line_param(q.line.as_deref())?;
    Ok(domain::gerberzip::plan(&st.db, &st.files, id, &dir, q.version, line).await?)
}

/// Name and files of the Gerber ZIP of a state (nothing packed).
async fn project_gerber_info(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<GerberQ>) -> R<domain::gerberzip::Plan> {
    Ok(Json(gerber_plan(&st, id, &q).await?))
}

#[derive(Deserialize, Default)]
struct RegenerateB {
    line: Option<String>,
}

/// "Gerber neu erzeugen": Gerber and drill files of the head of a line made
/// again with kicad-cli and committed to its branch ([`crate::gerberregen`]).
async fn project_gerber_regenerate(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, b: Option<Json<RegenerateB>>) -> R<crate::gerberregen::Regenerated> {
    let line = b.and_then(|Json(b)| b.line);
    domain::linebom::line_param(line.as_deref())?;
    Ok(Json(crate::gerberregen::regenerate_project(&st, a, id, line).await?))
}

/// "Gerber als ZIP": only the Gerber, drill and job files of the state, read
/// from its git tag (see [`domain::gerberzip`]); 404 when it has none.
async fn project_gerber_zip(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<GerberQ>) -> Result<Response, ApiError> {
    let plan = gerber_plan(&st, id, &q).await?;
    if plan.files.is_empty() {
        return Ok((StatusCode::NOT_FOUND, Json(json!({"error": domain::gerberzip::NONE}))).into_response());
    }
    static ZIPS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let _permit = ZIPS.acquire().await.map_err(anyhow::Error::from)?;
    let bytes = domain::gerberzip::build(&plan, MAX_FILE).await?;
    let enc = percent_encoding::utf8_percent_encode(&plan.name, percent_encoding::NON_ALPHANUMERIC).to_string();
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_string()),
            (header::CONTENT_DISPOSITION, format!("attachment; filename*=UTF-8''{enc}")),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::REFERRER_POLICY, "no-referrer".to_string()),
            (header::HeaderName::from_static("x-elager-file"), enc),
        ],
        bytes,
    )
        .into_response())
}

/// Order history of a project (tab "Bestellungen").
async fn project_orders(State(st): State<Shared>, Path(id): Path<i64>) -> R<domain::projectorders::History> {
    Ok(Json(domain::projectorders::history(&st.db, id).await?))
}

#[derive(Deserialize)]
struct OrderGerberB {
    /// None: remove the Gerber ZIP from the line
    project_id: Option<i64>,
    version_id: Option<i64>,
    line: Option<String>,
}

/// The Gerber ZIP (file name only) of an order line: printed in the purchase
/// order and its e-mail; nothing is attached.
async fn order_gerber(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<OrderGerberB>) -> R<J> {
    let name = match b.project_id {
        None => None,
        Some(pid) => {
            let plan = gerber_plan(&st, pid, &GerberQ { version: b.version_id, line: b.line.clone() }).await?;
            if plan.files.is_empty() {
                return Err(DomainError::NotFound(domain::gerberzip::NONE.into()).into());
            }
            Some(plan.name)
        }
    };
    orders::set_gerber(&st.db, &a, id, name.as_deref(), b.project_id).await?;
    Ok(Json(json!({"ok": true, "gerber": name})))
}

#[derive(Deserialize)]
struct MoveQ {
    parent_id: Option<i64>,
}

async fn project_move(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<MoveQ>) -> R<J> {
    projects::move_to(&st.db, &a, id, b.parent_id).await?;
    Ok(ok())
}

/// "Als Projektbild verwenden": the raw image bytes as request body become the
/// project's main picture (right `projekte`, see [`projects::set_photo`]).
/// Answers with the project the picture went to and its pictures.
async fn project_photo(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Query(q): Query<PhotoAddQ>, body: axum::body::Bytes) -> R<J> {
    let (pid, fid) = projects::set_photo(&st.db, &a, id, body.to_vec(), q.name, q.file).await?;
    Ok(Json(json!({"project_id": pid, "photo_id": fid, "photos": domain::photos::list(&st.db, "project", pid).await?})))
}

/// Removes a ZIP whose upload did not reach the unpacking job (that job removes it then).
struct ZipTemp(Option<std::path::PathBuf>);

impl Drop for ZipTemp {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// "Projektordner anlegen" (right `projekte`, like the ZIP upload): the default
/// folder below the project root for an existing top-level project without a folder,
/// with the rules of a new project; 409 with the reason otherwise.
async fn project_folder_create(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> R<J> {
    // writes onto the server: locally, with the token or with the right, never open in the network
    server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte])?;
    let handbuch = domain::projectzip::create_later_folder(&st.db, &st.files, &a, id).await?;
    let project = projects::detail(&st.db, id).await?;
    Ok(Json(json!({"project": project, "handbuch": handbuch})))
}

/// A KiCad project folder as ZIP (multipart: `file`, optional `name`, `replace_link`):
/// unpacked below the project root and set as the project's folder.
async fn project_folder_zip(
    State(st): State<Shared>,
    access: Access,
    User(a): User,
    Path(id): Path<i64>,
    mut form: axum::extract::Multipart,
) -> R<J> {
    use domain::projectzip as pz;
    use tokio::io::AsyncWriteExt;
    // writes onto the server: locally, with the token or with the right, never open in the network
    server_tools_allowed(&st, &access, &[crate::auth::Right::Projekte])?;
    // refuse before the upload is read where that is already clear
    let (root, _) = pz::precheck(&st.db, &st.files, id, None).await?;
    let writer = lock_writer(&access);
    pz::check_locks(&st.db, &st.files, id, None, writer.as_deref()).await?;
    let slot = pz::SLOTS.acquire().await.map_err(anyhow::Error::from)?;
    let bad = |e: axum::extract::multipart::MultipartError| DomainError::Invalid(format!("Upload abgebrochen: {}", e.body_text()));
    let path = root.join(format!(".upload-{}.zip", uuid::Uuid::new_v4().simple()));
    let mut tmp = ZipTemp(Some(path.clone()));
    let (mut name, mut replace_link, mut got_file) = (None, false, false);
    while let Some(mut field) = form.next_field().await.map_err(bad)? {
        let key = field.name().unwrap_or("").to_string();
        match key.as_str() {
            "file" => {
                if got_file {
                    return Err(DomainError::Invalid("Mehr als eine Datei im Feld „file“ – je Upload genau ein ZIP".into()).into());
                }
                let mut out = tokio::fs::OpenOptions::new().write(true).create_new(true).open(&path).await?;
                let mut n = 0u64;
                while let Some(chunk) = field.chunk().await.map_err(bad)? {
                    n += chunk.len() as u64;
                    if n > pz::UPLOAD_MAX {
                        return Err(DomainError::Invalid(format!("Die ZIP-Datei ist zu groß (höchstens {} MiB)", pz::UPLOAD_MAX >> 20)).into());
                    }
                    out.write_all(&chunk).await?;
                }
                out.flush().await?;
                if n == 0 {
                    return Err(DomainError::Invalid("Die ZIP-Datei ist leer".into()).into());
                }
                got_file = true;
            }
            k @ ("name" | "replace_link") => {
                let mut v = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(bad)? {
                    v.extend_from_slice(&chunk);
                    if v.len() > 1024 {
                        return Err(DomainError::Invalid(format!("Feld {k} ist zu lang")).into());
                    }
                }
                let v = String::from_utf8_lossy(&v).trim().to_string();
                if k == "name" {
                    name = Some(v).filter(|v| !v.is_empty());
                } else {
                    replace_link = matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "on" | "ja");
                }
            }
            _ => while field.chunk().await.map_err(bad)?.is_some() {},
        }
    }
    if !got_file {
        return Err(DomainError::Invalid("Keine ZIP-Datei im Feld „file“ erhalten".into()).into());
    }
    // from here on a job of its own: a client that goes away does not stop it halfway
    tmp.0 = None;
    let opts = pz::Options { name, replace_link, writer };
    let r = pz::store_detached(st.db.clone(), st.files.clone(), a, id, pz::Source::File(path), opts, slot).await?;
    Ok(Json(serde_json::to_value(r)?))
}

/// A whole document root (e.g. the home folder) is never put under version control.
pub fn refuse_doc_root(st: &AppState, dir: &std::path::Path) -> Result<(), ApiError> {
    if st.files.roots.iter().any(|r| std::fs::canonicalize(dir).is_ok_and(|d| &d == r)) {
        return Err(DomainError::Conflict(
            "Der Projektordner ist ein ganzer freigegebener Dokumentordner – ein Repository legt ElagER nur in einem Projektordner an".into(),
        )
        .into());
    }
    Ok(())
}

async fn project_repo_init(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> R<J> {
    let dir = project_folder(&st, id)
        .await?
        .ok_or_else(|| DomainError::Conflict("Für dieses Projekt ist kein Projektordner eingetragen".into()))?;
    refuse_doc_root(&st, &dir)?;
    let _g = domain::folderlocks::guard(&[domain::folderlocks::key(&st.files, &dir).unwrap_or_else(|| dir.clone())]).await;
    domain::folderlocks::check_project(&st.db, &st.files, id, lock_writer(&access).as_deref()).await?;
    let commit = domain::revisions::init_repo(&st.db, &a, id, &dir).await?;
    Ok(Json(json!({"ok": true, "commit": commit, "folder": dir.display().to_string()})))
}

/// Firmware of a project: repository (clone address), releases, hardware revisions.
async fn firmware_overview(State(st): State<Shared>, headers: HeaderMap, Path(id): Path<i64>) -> R<J> {
    let ov = crate::firmwaregit::overview(&st, id).await?;
    let clone_url = ov.url.as_deref().map(|u| server_url(&st, &headers, u));
    let mut v = serde_json::to_value(ov)?;
    v["clone_url"] = json!(clone_url);
    Ok(Json(v))
}

/// "Firmware-Repository anlegen" (right `projekte`; no project lock).
async fn firmware_repo_init(State(st): State<Shared>, headers: HeaderMap, User(a): User, Path(id): Path<i64>) -> R<J> {
    let c = crate::firmwaregit::create(&st, &a, id).await?;
    let clone_url = server_url(&st, &headers, &c.url);
    let mut v = serde_json::to_value(c)?;
    v["clone_url"] = json!(clone_url);
    Ok(Json(v))
}

async fn firmware_releases(State(st): State<Shared>, Path(id): Path<i64>) -> R<Vec<domain::firmware::Release>> {
    Ok(Json(domain::firmware::list(&st.db, id).await?))
}

/// "Firmware freigeben": tag `fw-<x.y.z>` and its row (right `projekte`).
async fn firmware_release(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<domain::firmware::NewRelease>) -> R<domain::firmware::Release> {
    Ok(Json(crate::firmwaregit::release(&st, &a, id, &b).await?))
}

/// Firmware releases that name hardware revision `vid` as compatible.
async fn firmware_compatible(State(st): State<Shared>, Path((id, vid)): Path<(i64, i64)>) -> R<Vec<domain::firmware::Release>> {
    Ok(Json(domain::firmware::compatible(&st.db, id, vid).await?))
}

/// 3D model of the project's board as GLB (exported by kicad-cli, cached until the board changes).
/// Header `X-ElageR-Missing-Models`: designators without a 3D model, comma-separated.
/// The board file of a project folder (shared by the 3D view's endpoints).
async fn board_pcb(st: &Shared, path: &str) -> Result<std::path::PathBuf, ApiError> {
    let dir = project_dir(st, path).await?;
    let fa = st.files.clone();
    Ok(tokio::task::spawn_blocking(move || crate::kicadapp::pcb_file(&dir).filter(|f| fa.allowed(f)))
        .await
        .map_err(anyhow::Error::from)?
        .ok_or_else(|| DomainError::NotFound("Keine Platine (.kicad_pcb) im Projektordner".into()))?)
}

async fn board3d(State(st): State<Shared>, Query(q): Query<FilesQ>) -> Result<Response, ApiError> {
    let pcb = board_pcb(&st, &q.path).await?;
    let b = crate::kicadapp::board_glb(&pcb, false).await.map_err(|e| DomainError::Conflict(format!("3D-Export fehlgeschlagen: {e}")))?;
    let bytes = tokio::fs::read(&b.glb).await.map_err(anyhow::Error::from)?;
    Ok((
        [
            (header::CONTENT_TYPE, "model/gltf-binary".to_string()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (header::HeaderName::from_static("x-elager-missing-models"), b.missing.join(",")),
            (header::HeaderName::from_static("x-elager-board"), percent_encoding::utf8_percent_encode(&pcb.file_name().unwrap_or_default().to_string_lossy(), percent_encoding::NON_ALPHANUMERIC).to_string()),
        ],
        bytes,
    )
        .into_response())
}

/// "Neu erzeugen": exports the board anew past the cache (e.g. after 3D models
/// were installed), then the view loads it with `GET /board3d`. A POST, so a
/// foreign page cannot start exports (Origin check); right `projekte`. One
/// export runs at a time; an export of the same board that started after this
/// request came in, or one younger than a minute with board and model folders
/// unchanged (`recent`), is taken instead of starting another.
async fn board3d_refresh(State(st): State<Shared>, Query(q): Query<FilesQ>) -> R<J> {
    let pcb = board_pcb(&st, &q.path).await?;
    let b = crate::kicadapp::board_glb(&pcb, true).await.map_err(|e| DomainError::Conflict(format!("3D-Export fehlgeschlagen: {e}")))?;
    Ok(Json(json!({"missing": b.missing, "recent": b.recent})))
}

/// The Gerber set of a project folder (directory with the most Gerber/drill files).
async fn gerbers(State(st): State<Shared>, Query(q): Query<FilesQ>) -> R<J> {
    let root = project_dir(&st, &q.path).await?;
    let fa = st.files.clone();
    let set = tokio::task::spawn_blocking(move || crate::kicadapp::gerber_set(&fa, &root)).await.map_err(anyhow::Error::from)?;
    let Some((dir, files)) = set else {
        return Ok(Json(json!({ "dir": null, "files": [] })));
    };
    let files: Vec<J> = files
        .iter()
        .map(|f| json!({ "name": f.file_name().map(|n| n.to_string_lossy().into_owned()), "path": f.display().to_string() }))
        .collect();
    Ok(Json(json!({ "dir": dir.display().to_string(), "files": files })))
}

/// Open the project's Gerber set in KiCad's GerbView on this machine.
async fn open_gerbview(State(st): State<Shared>, Json(b): Json<OpenKicad>) -> R<J> {
    if !st.loopback_only {
        return Err(DomainError::Conflict("GerbView öffnen geht nur, wenn ElagER auf diesem Rechner läuft (--bind 127.0.0.1)".into()).into());
    }
    let root = project_dir(&st, &b.path).await?;
    let fa = st.files.clone();
    let (dir, files) = tokio::task::spawn_blocking(move || crate::kicadapp::gerber_set(&fa, &root))
        .await
        .map_err(anyhow::Error::from)?
        .ok_or_else(|| DomainError::NotFound("Keine Gerber-Dateien im Projektordner".into()))?;
    let n = files.len();
    let how = tokio::task::spawn_blocking(move || crate::kicadapp::launch(crate::kicadapp::Tool::Gerbview, &files))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(|e| anyhow::anyhow!("GerbView nicht startbar: {e}"))?;
    tracing::info!("GerbView geöffnet ({how}): {} Dateien aus {}", n, dir.display());
    Ok(Json(json!({ "opened": n })))
}

#[derive(Deserialize)]
struct AuditQ {
    table: Option<String>,
    row_id: Option<i64>,
    limit: Option<i64>,
}

async fn audit(State(st): State<Shared>, Query(q): Query<AuditQ>) -> R<Vec<crate::db::Row>> {
    Ok(Json(misc::audit(&st.db, q.table.as_deref(), q.row_id, q.limit.unwrap_or(200)).await?))
}

// ---------------------------------------------------------------------------
// Login, users and roles
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct LoginB {
    name: String,
    password: String,
}

/// `POST /api/login {name, password}`: session cookie for the GUI.
async fn login(State(st): State<Shared>, req: axum::extract::Request) -> Response {
    let peer = req.extensions().get::<axum::extract::ConnectInfo<crate::auth::Peer>>().map(|c| c.0 .0);
    let headers = req.headers().clone();
    let ip = crate::auth::client_ip(&st.auth, &headers, peer);
    let Ok(body) = axum::body::to_bytes(req.into_body(), 16 * 1024).await else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Anfrage zu groß"}))).into_response();
    };
    let Ok(b) = serde_json::from_slice::<LoginB>(&body) else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Name und Kennwort erwartet"}))).into_response();
    };
    use crate::auth::LoginError;
    match st.auth.login(&st.db, &b.name, &b.password, &ip).await {
        Ok((sid, user)) => {
            tracing::info!("Anmeldung: {} ({ip})", user.name);
            let cookie = crate::auth::set_cookie(&st.auth, &headers, Some(&sid));
            ([(header::SET_COOKIE, cookie)], Json(crate::auth::me_json("session", Some(&user), true))).into_response()
        }
        Err(e) => {
            let (code, msg) = match e {
                LoginError::NotSetUp => (StatusCode::CONFLICT, "Anmeldung ist nicht eingerichtet (ElagER-Erweiterung v14 fehlt)".to_string()),
                LoginError::TooMany => (StatusCode::TOO_MANY_REQUESTS, crate::auth::TOO_MANY.to_string()),
                LoginError::Wait(s) => (StatusCode::TOO_MANY_REQUESTS, format!("Zu viele Fehlversuche für diesen Benutzernamen – nächster Versuch in {s} s möglich")),
                LoginError::Failed => (StatusCode::UNAUTHORIZED, crate::auth::LOGIN_FAILED.to_string()),
                LoginError::Db(e) => {
                    tracing::error!("Anmeldung: {e}");
                    (StatusCode::INTERNAL_SERVER_ERROR, "Anmeldung gerade nicht möglich (Datenbank)".to_string())
                }
            };
            if code == StatusCode::UNAUTHORIZED || code == StatusCode::TOO_MANY_REQUESTS {
                tracing::warn!("Anmeldung fehlgeschlagen ({ip})");
            }
            (code, Json(json!({"error": msg, "login": true}))).into_response()
        }
    }
}

/// `POST /api/logout`: ends the session and removes the cookie.
async fn logout(State(st): State<Shared>, headers: HeaderMap) -> Response {
    if let Some(id) = crate::auth::cookie_value(&headers) {
        st.auth.remove(&id);
    }
    let cookie = crate::auth::set_cookie(&st.auth, &headers, None);
    ([(header::SET_COOKIE, cookie)], Json(json!({"ok": true}))).into_response()
}

/// `GET /api/me`: who the browser is (always 200; `authenticated: false` and
/// `login: true` when the login page is needed).
async fn me(State(st): State<Shared>, headers: HeaderMap) -> Json<J> {
    let login = st.auth.login_enabled(&st.db).await;
    Json(match resolve_access(&st, &headers, true).await {
        Some(Access::Session(u)) => crate::auth::me_json("session", Some(&u), login),
        Some(a) => crate::auth::me_json(a.via(), None, login),
        None => crate::auth::me_json("none", None, login),
    })
}

#[derive(Deserialize)]
struct OwnPasswordB {
    old: String,
    new: String,
}

/// `POST /api/me/password`: a logged-in user changes the own password; other sessions end.
async fn me_password(State(st): State<Shared>, access: Access, headers: HeaderMap, Json(b): Json<OwnPasswordB>) -> Result<Response, ApiError> {
    let Access::Session(u) = access else {
        return Err(DomainError::Conflict("Nur für angemeldete Benutzer".into()).into());
    };
    crate::auth::check_password(&b.new)?;
    // the old password like a login: counted against the rate limit
    if !st.auth.check_own_password(&st.db, &u, &b.old).await {
        return Err(DomainError::Invalid("Das bisherige Kennwort stimmt nicht".into()).into());
    }
    let hash = crate::auth::hash_blocking(b.new).await?;
    crate::auth::set_password(&st.db, &Actor::new(u.name.clone()), u.id, hash).await?;
    st.auth.end_user(u.id);
    // a fresh session for this browser
    let sid = st.auth.create(u.clone());
    let cookie = crate::auth::set_cookie(&st.auth, &headers, Some(&sid));
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({"ok": true}))).into_response())
}

/// Users and roles: a logged-in user with the right `benutzer`, locally or with the token.
fn users_allowed(st: &AppState, access: &Access) -> Result<(), ApiError> {
    server_tools_allowed(st, access, &[crate::auth::Right::Benutzer])
}

async fn users_list(State(st): State<Shared>, access: Access) -> R<Vec<crate::auth::UserInfo>> {
    users_allowed(&st, &access)?;
    Ok(Json(crate::auth::list_users(&st.db).await?))
}

async fn users_create(State(st): State<Shared>, access: Access, User(a): User, Json(b): Json<crate::auth::NewUser>) -> R<crate::auth::UserInfo> {
    users_allowed(&st, &access)?;
    let pw = b.password.clone().ok_or_else(|| domain::invalid("Benutzer: Kennwort fehlt"))?;
    let hash = crate::auth::hash_blocking(pw).await?;
    let u = crate::auth::create_user(&st.db, &a, &b, hash).await?;
    st.auth.changed();
    Ok(Json(u))
}

async fn users_update(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(b): Json<crate::auth::UserPatch>) -> R<crate::auth::UserInfo> {
    users_allowed(&st, &access)?;
    let u = crate::auth::update_user(&st.db, &a, id, &b).await?;
    if !u.aktiv {
        st.auth.end_user(id);
    }
    st.auth.changed();
    Ok(Json(u))
}

#[derive(Deserialize)]
struct PasswordB {
    password: String,
}

/// An admin sets a new password; the user's sessions end.
async fn users_password(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(b): Json<PasswordB>) -> R<J> {
    users_allowed(&st, &access)?;
    let hash = crate::auth::hash_blocking(b.password).await?;
    crate::auth::set_password(&st.db, &a, id, hash).await?;
    st.auth.end_user(id);
    Ok(ok())
}

async fn roles_list(State(st): State<Shared>, access: Access) -> R<Vec<crate::auth::RoleInfo>> {
    users_allowed(&st, &access)?;
    Ok(Json(crate::auth::list_roles(&st.db).await?))
}

async fn roles_create(State(st): State<Shared>, access: Access, User(a): User, Json(b): Json<crate::auth::RoleInput>) -> R<crate::auth::RoleInfo> {
    users_allowed(&st, &access)?;
    Ok(Json(crate::auth::create_role(&st.db, &a, &b).await?))
}

async fn roles_update(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>, Json(b): Json<crate::auth::RoleInput>) -> R<crate::auth::RoleInfo> {
    users_allowed(&st, &access)?;
    let r = crate::auth::update_role(&st.db, &a, id, &b).await?;
    st.auth.changed();
    Ok(Json(r))
}

async fn roles_delete(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<i64>) -> R<J> {
    users_allowed(&st, &access)?;
    crate::auth::delete_role(&st.db, &a, id).await?;
    st.auth.changed();
    Ok(ok())
}

#[cfg(test)]
mod stored_file_tests {
    use super::*;

    /// A file name with umlauts gives a valid header (no 500): ASCII fallback plus `filename*`.
    #[test]
    fn non_ascii_file_name() {
        for (typ, disp) in [("image/jpeg", "attachment"), ("application/pdf", "inline")] {
            let r = stored_file("Quittung_Bäcker.jpg".into(), typ.into(), vec![1, 2, 3]).unwrap_or_else(|_| panic!("{typ}"));
            let h = r.headers().get(header::CONTENT_DISPOSITION).unwrap().to_str().unwrap().to_string();
            assert_eq!(h, format!("{disp}; filename=\"Quittung_B_cker.jpg\"; filename*=UTF-8''Quittung%5FB%C3%A4cker%2Ejpg"));
        }
        let h = content_disposition("attachment", "a\"b\r\n.pdf");
        assert!(h.parse::<header::HeaderValue>().is_ok(), "{h}");
        assert!(h.starts_with("attachment; filename=\"a_b__.pdf\""), "{h}");
    }
}

#[cfg(test)]
mod scan_tests {
    use super::*;

    /// POST /api/scan: a QR code `EL-K<box>` as PGM comes back read and resolved to its box.
    #[tokio::test]
    async fn scan_reads_box_code() {
        use crate::data;
        use rxing::Writer;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let mut tx = db.begin("t").await.unwrap();
        let k = crate::db::crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Kiste 22"}).await.unwrap();
        let proj = crate::db::crud::insert(&mut tx, "projekt", &data! {"bezeichnung" => "PiZero-Audio"}).await.unwrap();
        // an older version row of it ("Neue Revision beginnen" keeps the old state in a new row)
        let old = crate::db::crud::insert(&mut tx, "projekt", &data! {"bezeichnung" => "PiZero-Audio (alt)", "id_id_version" => proj}).await.unwrap();
        // a version row whose original is gone
        let orphan = crate::db::crud::insert(&mut tx, "projekt", &data! {"bezeichnung" => "Waise", "id_id_version" => 888_888}).await.unwrap();
        tx.commit().await.unwrap();
        let st: Shared = Arc::new(AppState {
            db,
            loopback_only: true,
            ini_path: None,
            files: Default::default(),
            default_user: "tester".into(),
            ai_user: "KI-Test".into(),
            ai_readonly: false,
            token: None,
            read_token: "x".into(),
            elager_ini: std::path::PathBuf::from("/nonexistent/ElageR.ini"),
            settings_locked: None,
            ui: Default::default(),
            chats: Default::default(),
            auth: Default::default(),
        });
        let m = rxing::MultiFormatWriter.encode(&format!("EL-K{k}"), &rxing::BarcodeFormat::QR_CODE, 240, 240).unwrap();
        let (w, h) = (m.getWidth() + 40, m.getHeight() + 40);
        let mut body = format!("P5\n{w} {h}\n255\n").into_bytes();
        for y in 0..h {
            for x in 0..w {
                let dark = x >= 20 && y >= 20 && x < w - 20 && y < h - 20 && m.get(x - 20, y - 20);
                body.push(if dark { 0 } else { 255 });
            }
        }
        let Json(hits) = scan(State(st.clone()), Query(ScanQ::default()), axum::body::Bytes::from(body)).await.unwrap_or_else(|e| panic!("{}", e.message()));
        let v = serde_json::to_value(&hits).unwrap();
        assert_eq!(v[0]["format"], "qrcode", "{v}");
        assert_eq!(v[0]["meaning"], json!({"kind": "box", "id": k}));
        assert_eq!(v[0]["box"]["bezeichnung"], "Kiste 22");
        // no picture, a broken JPEG: refused with a message
        let e = scan(State(st.clone()), Query(ScanQ::default()), axum::body::Bytes::new()).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::BAD_REQUEST);
        let e = scan(State(st.clone()), Query(ScanQ::default()), axum::body::Bytes::from_static(&[0xff, 0xd8, 0xff])).await.err().unwrap();
        assert!(e.message().contains("JPEG"));
        // the edge-filtered microscope frame of an LCSC label (JPEG): only the thorough read finds it
        let jpeg = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/qr/qr-lcsc-ws2812s-kantenfilter.jpg")).unwrap();
        let Json(hits) = scan(State(st.clone()), Query(ScanQ::default()), axum::body::Bytes::from(jpeg.clone())).await.unwrap_or_else(|e| panic!("{}", e.message()));
        assert!(hits.is_empty());
        let thorough = ScanQ { thorough: Some("1".into()) };
        let Json(hits) = scan(State(st.clone()), Query(thorough), axum::body::Bytes::from(jpeg)).await.unwrap_or_else(|e| panic!("{}", e.message()));
        let v = serde_json::to_value(&hits).unwrap();
        assert_eq!((v[0]["meaning"]["kind"].as_str(), v[0]["meaning"]["supplier_pn"].as_str(), v[0]["meaning"]["mpn"].as_str()), (Some("label"), Some("C114584"), Some("WS2812S")), "{v}");
        // looking a code up again without a picture
        let Json(hits) = scan_resolve(State(st.clone()), Json(ScanResolveB { codes: vec![ScanCodeB { format: "qrcode".into(), text: format!("EL-K{k}") }] }))
            .await
            .unwrap_or_else(|e| panic!("{}", e.message()));
        assert_eq!(hits[0].box_.as_ref().map(|b| b.id), Some(k));
        // a project label EL-P<id>: the project with its page; an older version row
        // leads to the current project; an unknown one to nothing
        let codes = [proj, old, 999_999, orphan].iter().map(|p| ScanCodeB { format: "qrcode".into(), text: format!("EL-P{p}") }).collect();
        let Json(hits) = scan_resolve(State(st.clone()), Json(ScanResolveB { codes })).await.unwrap_or_else(|e| panic!("{}", e.message()));
        let v = serde_json::to_value(&hits).unwrap();
        assert_eq!(v[0]["meaning"], json!({"kind": "project", "id": proj}));
        assert_eq!(v[0]["project"], json!({"id": proj, "bezeichnung": "PiZero-Audio", "link": format!("#/projects/{proj}")}));
        assert_eq!(v[1]["meaning"], json!({"kind": "project", "id": old}));
        assert_eq!(v[1]["project"]["id"], json!(proj));
        assert!(v[2]["project"].is_null(), "{v}");
        assert_eq!((v[3]["project"]["id"].as_i64(), v[3]["project"]["bezeichnung"].as_str()), (Some(orphan), Some("Waise")), "{v}");
        // typed by a scanner into the search: the project first
        let found = domain::search::search(&st.db, &format!("EL-P{old}"), 12).await.unwrap();
        assert_eq!((found[0].kind, found[0].id), ("projekt", proj));
    }
}

#[cfg(test)]
mod stock_place_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// One HTTP/1.1 request over a fresh connection; returns status and body.
    async fn http(addr: std::net::SocketAddr, method: &str, path: &str, headers: &[(&str, &str)]) -> (u16, J) {
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: 0\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        tcp.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        tcp.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).to_string();
        let status = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let body = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        (status, serde_json::from_str(body).unwrap_or(J::Null))
    }

    /// DELETE /api/stock/{id} over the real router: token and origin like every write
    /// route; refused with stock, a reservation or an open order line; journal rows stay.
    #[tokio::test]
    async fn delete_empty_storage_place() {
        use crate::data;
        use crate::db::{crud, RowExt};
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("tester");
        let mut tx = db.begin("t").await.unwrap();
        let p = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "BC547"}).await.unwrap();
        let v = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => p, "bezeichnung" => "TO-92"}).await.unwrap();
        let k = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Kiste 5"}).await.unwrap();
        tx.commit().await.unwrap();
        let place = stock::create_entry(&db, &a, v, k, Some("03".into()), None, None).await.unwrap();
        stock::book(&db, &a, &stock::Booking { bauteilkiste_id: Some(place), delta: 5.0, ..Default::default() }).await.unwrap();

        let st: Shared = Arc::new(AppState {
            db: db.clone(),
            loopback_only: true,
            ini_path: None,
            files: Default::default(),
            default_user: "tester".into(),
            ai_user: "KI-Test".into(),
            ai_readonly: false,
            token: Some("geheim".into()),
            read_token: "x".into(),
            elager_ini: std::path::PathBuf::from("/nonexistent/ElageR.ini"),
            settings_locked: None,
            ui: Default::default(),
            chats: Default::default(),
            auth: Default::default(),
        });
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(tcp, router(st)).await });
        let path = format!("/api/stock/{place}");
        let auth = ("Authorization", "Bearer geheim");

        // without token, or from a foreign page: refused before anything happens
        assert_eq!(http(addr, "DELETE", &path, &[]).await.0, 401);
        assert_eq!(http(addr, "DELETE", &path, &[auth, ("Origin", "http://evil.example")]).await.0, 403);
        // stock left: refused
        let (code, b) = http(addr, "DELETE", &path, &[auth]).await;
        assert_eq!(code, 409, "{b}");
        assert!(b["error"].as_str().unwrap().contains("noch 5 Stück"), "{b}");
        stock::book(&db, &a, &stock::Booking { bauteilkiste_id: Some(place), delta: -5.0, ..Default::default() }).await.unwrap();
        // reserved: refused
        let mut tx = db.begin("t").await.unwrap();
        crud::update(&mut tx, "bauteilkiste", place, &data! {"mengeres" => 2.0}).await.unwrap();
        tx.commit().await.unwrap();
        let (code, b) = http(addr, "DELETE", &path, &[auth]).await;
        assert!(code == 409 && b["error"].as_str().unwrap().contains("reserviert"), "{code} {b}");
        let mut tx = db.begin("t").await.unwrap();
        crud::update(&mut tx, "bauteilkiste", place, &data! {"mengeres" => 0.0}).await.unwrap();
        // an open order line that will be stored there: refused
        let o = crud::insert(&mut tx, "bestellen", &data! {"bauteil_id" => p, "bauteilvariante_id" => v, "bauteilkiste_id" => place, "status" => 1}).await.unwrap();
        tx.commit().await.unwrap();
        let (code, b) = http(addr, "DELETE", &path, &[auth]).await;
        assert!(code == 409 && b["error"].as_str().unwrap().contains("offenen Bestellposition"), "{code} {b}");
        let mut tx = db.begin("t").await.unwrap();
        crud::delete(&mut tx, "bestellen", o).await.unwrap();
        tx.commit().await.unwrap();
        // empty: deleted, the journal rows stay
        let (code, b) = http(addr, "DELETE", &path, &[auth]).await;
        assert_eq!(code, 200, "{b}");
        assert!(b["deleted"].as_str().unwrap().contains("Fach 03"), "{b}");
        assert!(crud::get(&db, "bauteilkiste", place).await.unwrap().is_none());
        let n = db.query("SELECT COUNT(*) AS n FROM bauteilbewegung", &[]).await.unwrap();
        assert_eq!(n[0].int("n"), Some(2));
        // gone: not found
        assert_eq!(http(addr, "DELETE", &path, &[auth]).await.0, 404);
    }
}

#[cfg(test)]
mod compartment_name_tests {
    use super::*;
    use crate::db::RowExt;

    /// `PUT /boxes/{id}/raster` with `namen` stores a drawer's designation,
    /// `GET /boxes` returns it as `fachnamen`; a refused one names the reason.
    #[tokio::test]
    async fn names_through_the_raster_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let k = misc::generic_save(&db, &Actor::new("t"), "kiste", None, data_from_json(&json!({"bezeichnung": "Allit Sorter 2", "groesse": "8x6"})).unwrap()).await.unwrap();
        let st: Shared = Arc::new(AppState {
            db,
            loopback_only: true,
            ini_path: None,
            files: Default::default(),
            default_user: "tester".into(),
            ai_user: "KI-Test".into(),
            ai_readonly: false,
            token: None,
            read_token: "x".into(),
            elager_ini: std::path::PathBuf::from("/nonexistent/ElageR.ini"),
            settings_locked: None,
            ui: Default::default(),
            chats: Default::default(),
            auth: Default::default(),
        });
        let user = || User(Actor::new("tester"));
        let input = |v: J| Json(serde_json::from_value::<domain::fachraster::LayoutInput>(v).unwrap());
        let Json(l) = box_raster(State(st.clone()), user(), Path(k), input(json!({"geteilt": "43", "namen": {"43v": "ESP 8266 ESP32"}}))).await.unwrap_or_else(|e| panic!("{}", e.message()));
        assert_eq!(serde_json::to_value(&l).unwrap()["namen"], json!({"43": "ESP 8266 ESP32"}));
        // renamed; the layout given before stays
        box_raster(State(st.clone()), user(), Path(k), input(json!({"namen": {"43": "ESP-Module"}}))).await.unwrap_or_else(|e| panic!("{}", e.message()));
        let Json(bx) = boxes(State(st.clone())).await.unwrap_or_else(|e| panic!("{}", e.message()));
        let b = serde_json::to_value(bx.iter().find(|r| r.int("id") == Some(k)).unwrap()).unwrap();
        assert_eq!((b["geteilt"].as_str(), &b["fachnamen"]), (Some("43"), &json!({"43": "ESP-Module"})));
        let e = box_raster(State(st.clone()), user(), Path(k), input(json!({"namen": {"99": "x"}}))).await.unwrap_err().message().to_string();
        assert!(e.contains("Fach 99 gibt es nicht"), "{e}");
    }
}

#[cfg(test)]
mod box_offer_tests {
    use super::*;

    /// The REST endpoints of the supplier offers of a box template: add, list,
    /// change, refuse, delete; the routes fit into the router.
    #[tokio::test]
    async fn offers_endpoints() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("t");
        let save = |t: &'static str, v: J| {
            let (db, a) = (db.clone(), a.clone());
            async move { misc::generic_save(&db, &a, t, None, data_from_json(&v).unwrap()).await.unwrap() }
        };
        let sup = save("adr", json!({"bezeichnung": "Reichelt", "lieferant": 1})).await;
        let tpl = save("elager_kistenart", json!({"bezeichnung": "Sortimentsbox"})).await;
        let st: Shared = Arc::new(AppState {
            db,
            loopback_only: true,
            ini_path: None,
            files: Default::default(),
            default_user: "tester".into(),
            ai_user: "KI-Test".into(),
            ai_readonly: false,
            token: None,
            read_token: "x".into(),
            elager_ini: std::path::PathBuf::from("/nonexistent/ElageR.ini"),
            settings_locked: None,
            ui: Default::default(),
            chats: Default::default(),
            auth: Default::default(),
        });
        let _ = router(st.clone());
        let err = |e: ApiError| e.message().to_string();
        let user = || User(Actor::new("tester"));

        let Json(o) = box_offer_create(State(st.clone()), user(), Path(tpl), Json(json!({"lieferant_id": sup, "bestellnr": "SK 1", "url": "https://example.org/sk", "preis": 3.5})))
            .await
            .unwrap_or_else(|e| panic!("{}", err(e)));
        let id = o["id"].as_i64().unwrap();
        assert_eq!((o["lieferant"].as_str(), o["bestellnr"].as_str()), (Some("Reichelt"), Some("SK 1")));
        let Json(o) = box_offer_update(State(st.clone()), user(), Path(id), Json(json!({"preis": 2.0, "vpe": 4})))
            .await
            .unwrap_or_else(|e| panic!("{}", err(e)));
        assert_eq!((o["preis"].as_f64(), o["vpe"].as_f64(), o["url"].as_str()), (Some(2.0), Some(4.0), Some("https://example.org/sk")));
        let Json(l) = box_offers(State(st.clone()), Path(tpl)).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert_eq!(l.len(), 1);
        // the template list carries the offers
        let Json(k) = box_kinds(State(st.clone())).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert_eq!(serde_json::to_value(&k[0]).unwrap()["angebote"][0]["bestellnr"], "SK 1");
        // pictures of the template (kind box_kind, extension v13): the list carries the main picture
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\x0f\x00\x00\x01\x01\x00\x05\x18\xd8N\0\0\0\0IEND\xaeB`\x82";
        let q = || Query(PhotoAddQ { name: None, file: None, main: None });
        let Json(p) = photo_add(State(st.clone()), user(), Path(("box_kind".into(), tpl)), q(), axum::body::Bytes::from_static(PNG))
            .await
            .unwrap_or_else(|e| panic!("{}", err(e)));
        let fid = p["photo_id"].as_i64().unwrap();
        let Json(k) = box_kinds(State(st.clone())).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert_eq!(serde_json::to_value(&k[0]).unwrap()["foto_id"].as_i64(), Some(fid));
        let Json(l) = photo_list(State(st.clone()), Path(("box_kind".into(), tpl))).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert_eq!(l[0]["main"], true);
        // caption: set (trimmed), cleared; unknown picture 404, too long 400
        let cap = |id: i64, v: J| photo_update(State(st.clone()), user(), Path(id), Json(v));
        let Json(r) = cap(fid, json!({"bezeichnung": "  Deckel  "})).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert_eq!(r["bezeichnung"], "Deckel");
        let Json(l) = photo_list(State(st.clone()), Path(("box_kind".into(), tpl))).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert_eq!((l[0]["bezeichnung"].as_str(), l[0]["main"].as_bool()), (Some("Deckel"), Some(true)));
        let Json(r) = cap(fid, json!({"bezeichnung": ""})).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert!(r["bezeichnung"].is_null(), "{r}");
        let Json(r) = cap(fid, json!({"bezeichnung": "x"})).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert_eq!(r["bezeichnung"], "x");
        let Json(r) = cap(fid, json!({"bezeichnung": null})).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert!(r["bezeichnung"].is_null(), "{r}");
        // the key is required: a body without it (or with another one) changes nothing
        let _ = cap(fid, json!({"bezeichnung": "y"})).await.unwrap_or_else(|e| panic!("{}", err(e)));
        for body in [json!({}), json!({"caption": "x"}), json!({"bezeichnung": 5})] {
            let e = cap(fid, body).await.err().unwrap();
            assert_eq!(e.into_response().status(), StatusCode::BAD_REQUEST);
        }
        let Json(l) = photo_list(State(st.clone()), Path(("box_kind".into(), tpl))).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert_eq!(l[0]["bezeichnung"], "y");
        let e = cap(99999, json!({"bezeichnung": "x"})).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::NOT_FOUND);
        let e = cap(fid, json!({"bezeichnung": "x".repeat(5000)})).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::BAD_REQUEST);
        // the image data stays
        assert_eq!(misc::photo(&st.db, fid).await.unwrap().unwrap().0, PNG);
        // a caption is a change under the parts right
        assert_eq!(route_right(&axum::http::Method::PUT, "/photos/12"), Some(crate::auth::Right::Teile));

        // unknown template, unknown offer: 404; a bad price: 400
        let e = box_offer_create(State(st.clone()), user(), Path(9999), Json(json!({}))).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::NOT_FOUND);
        let e = box_offers(State(st.clone()), Path(9999)).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::NOT_FOUND);
        let e = box_offer_create(State(st.clone()), user(), Path(tpl), Json(json!({"bestellnr": ""}))).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::BAD_REQUEST);
        let e = box_offer_update(State(st.clone()), user(), Path(9999), Json(json!({"preis": 1}))).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::NOT_FOUND);
        let e = box_offer_update(State(st.clone()), user(), Path(id), Json(json!({"preis": -1}))).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::BAD_REQUEST);

        box_offer_delete(State(st.clone()), user(), Path(id)).await.unwrap_or_else(|e| panic!("{}", err(e)));
        let Json(l) = box_offers(State(st.clone()), Path(tpl)).await.unwrap_or_else(|e| panic!("{}", err(e)));
        assert!(l.is_empty());
        let e = box_offer_delete(State(st), user(), Path(id)).await.err().unwrap();
        assert_eq!(e.into_response().status(), StatusCode::NOT_FOUND);
    }
}

#[cfg(test)]
mod origin_tests {
    use super::*;

    fn h(host: &str, origin: Option<&str>) -> HeaderMap {
        let mut m = HeaderMap::new();
        m.insert(header::HOST, host.parse().unwrap());
        if let Some(o) = origin {
            m.insert(header::ORIGIN, o.parse().unwrap());
        }
        m
    }

    #[test]
    fn same_origin_and_tools_pass() {
        assert!(origin_allowed(&h("127.0.0.1:8484", Some("http://127.0.0.1:8484")), true));
        assert!(origin_allowed(&h("localhost:8484", None), true));
        assert!(origin_allowed(&h("lager.lan:8484", Some("http://lager.lan:8484")), false));
        // Vite dev server proxying to a loopback server
        assert!(origin_allowed(&h("127.0.0.1:8484", Some("http://localhost:5173")), true));
        assert!(origin_allowed(&h("[::1]:8484", Some("http://[::1]:8484")), true));
    }

    #[test]
    fn foreign_pages_and_rebinding_are_blocked() {
        assert!(!origin_allowed(&h("127.0.0.1:8484", Some("https://evil.example")), true));
        assert!(!origin_allowed(&h("lager.lan:8484", Some("http://evil.example")), false));
        assert!(!origin_allowed(&h("127.0.0.1:8484", Some("null")), true));
        // DNS rebinding: evil.example resolves to 127.0.0.1, same "origin" as Host
        assert!(!origin_allowed(&h("evil.example:8484", Some("http://evil.example:8484")), true));
        assert!(!origin_allowed(&h("evil.example:8484", None), true));
        assert!(!origin_allowed(&h("127.evil.com:8484", Some("http://127.evil.com:8484")), true));
        assert!(!origin_allowed(&h("127.0.0.1.nip.io:8484", None), true));
        assert!(origin_allowed(&h("127.1.2.3:8484", None), true));
    }
}

// ---------------------------------------------------------------------------
// Settings files (EleLa.ini, ElageR.ini) and the server-side path chooser
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct OpenKicad {
    /// Project folder or KiCad file as stored (EleLa form, placeholders allowed).
    path: String,
}

/// Opens the KiCad project of a folder/file with the desktop's default program.
/// Only when ElagER listens on loopback (a remote browser would start KiCad on the
/// server, not on its own machine) and only inside the released document folders.
async fn open_kicad(State(st): State<Shared>, Json(b): Json<OpenKicad>) -> R<J> {
    if !st.loopback_only {
        return Err(DomainError::Conflict("KiCad öffnen geht nur, wenn ElagER auf diesem Rechner läuft (--bind 127.0.0.1)".into()).into());
    }
    if !st.files.enabled() {
        return Err(DomainError::Conflict(
            "Der Projektordner ist nicht freigegeben: unter Einstellungen → ElageR.ini → Dateien → DocRoot den Ordner eintragen (z. B. ~/Nextcloud/KiCAD) und ElagER neu starten".into(),
        )
        .into());
    }
    let path = resolve_blocking(&st, &b.path)
        .await?
        .ok_or_else(|| DomainError::NotFound("Projektordner nicht gefunden oder nicht freigegeben".into()))?;
    let fa = st.files.clone();
    let file = tokio::task::spawn_blocking(move || crate::domain::kicad::project_file(&path).filter(|f| fa.allowed(f)))
        .await
        .map_err(anyhow::Error::from)?
        .ok_or_else(|| DomainError::NotFound("Kein KiCad-Projekt (.kicad_pro) im Projektordner".into()))?;
    let how = tokio::task::spawn_blocking({
        let file = file.clone();
        move || {
            // not the desktop's default handler: `.kicad_pro` is JSON and would open in a
            // text editor. Only a schematic or board without project falls back to it.
            let pro = file.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("kicad_pro"));
            crate::kicadapp::launch(crate::kicadapp::Tool::Kicad, std::slice::from_ref(&file)).or_else(|e| {
                if pro {
                    Err(e.to_string())
                } else {
                    open::that_detached(&file).map(|_| "Standardprogramm".to_string()).map_err(|e| e.to_string())
                }
            })
        }
    })
    .await
    .map_err(anyhow::Error::from)?
    .map_err(|e| DomainError::Conflict(format!("KiCad nicht startbar: {e} (Pfad mit ELAGER_KICAD setzen)")))?;
    tracing::info!("KiCad geöffnet ({how}): {}", file.display());
    Ok(Json(json!({ "opened": file.file_name().map(|n| n.to_string_lossy().to_string()), "how": how })))
}

/// Opens a SolidCraft design (`.sc`) or a STEP file in SolidCraft. Like KiCad only
/// when ElagER and the browser are on the same computer, and only inside the released
/// document folders.
async fn open_solidcraft(State(st): State<Shared>, Json(b): Json<OpenKicad>) -> R<J> {
    if !st.loopback_only {
        return Err(DomainError::Conflict("SolidCraft öffnen geht nur, wenn ElagER auf diesem Rechner läuft (--bind 127.0.0.1)".into()).into());
    }
    let file = resolve_blocking(&st, &b.path)
        .await?
        .filter(|p| p.is_file())
        .ok_or_else(|| DomainError::NotFound("Datei nicht gefunden oder nicht freigegeben".into()))?;
    let ext = file.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if !matches!(ext.as_str(), "sc" | "step" | "stp") {
        return Err(DomainError::Conflict("SolidCraft öffnet hier nur .sc- und STEP-Dateien".into()).into());
    }
    let how = tokio::task::spawn_blocking({
        let file = file.clone();
        move || crate::kicadapp::launch(crate::kicadapp::Tool::SolidCraft, std::slice::from_ref(&file))
    })
    .await
    .map_err(anyhow::Error::from)?
    .map_err(|_| DomainError::NotFound("SolidCraft ist auf diesem Rechner nicht installiert (oder ELAGER_SOLIDCRAFT setzen)".into()))?;
    tracing::info!("SolidCraft geöffnet ({how}): {}", file.display());
    Ok(Json(json!({ "opened": file.file_name().map(|n| n.to_string_lossy().to_string()) })))
}

// ---------------------------------------------------------------------------
// Datasheets (elager_datenblatt)
// ---------------------------------------------------------------------------

async fn datasheets_list(State(st): State<Shared>, Path(id): Path<i64>) -> R<J> {
    Ok(Json(serde_json::to_value(domain::datasheets::list(&st.db, id).await?)?))
}

#[derive(Deserialize)]
struct DatasheetFileQ {
    part_id: Option<i64>,
    variant_id: Option<i64>,
    /// file name as the browser knows it
    name: String,
    bezeichnung: Option<String>,
}

/// Upload of a datasheet into the database: the raw file as request body.
async fn datasheet_add_file(State(st): State<Shared>, User(a): User, Query(q): Query<DatasheetFileQ>, body: axum::body::Body) -> R<J> {
    let owner = domain::datasheets::Owner::from_ids(q.part_id, q.variant_id)?;
    datasheets_ready(&st, true).await?;
    // each upload may hold up to 64 MB in memory: the slot is taken before the body is read
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let max = domain::datasheets::MAX_BYTES;
    let bytes = axum::body::to_bytes(body, max + 1).await.map_err(|_| {
        DomainError::Invalid(format!("Die Datei ist zu groß (höchstens {} MB) oder die Übertragung brach ab", max >> 20))
    })?;
    // no copy while the buffer is not shared
    let id = domain::datasheets::add_file(&st.db, &a, owner, &q.name, Vec::from(bytes), q.bezeichnung).await?;
    Ok(Json(serde_json::to_value(domain::datasheets::get(&st.db, id).await?)?))
}

#[derive(Deserialize)]
struct DatasheetLinkB {
    part_id: Option<i64>,
    variant_id: Option<i64>,
    url: String,
    bezeichnung: Option<String>,
    info: Option<String>,
}

async fn datasheet_add_link(State(st): State<Shared>, User(a): User, Json(b): Json<DatasheetLinkB>) -> R<J> {
    let owner = domain::datasheets::Owner::from_ids(b.part_id, b.variant_id)?;
    let id = domain::datasheets::add_link(&st.db, &a, owner, &b.url, b.bezeichnung, b.info).await?;
    Ok(Json(serde_json::to_value(domain::datasheets::get(&st.db, id).await?)?))
}

/// Targets in internal networks (loopback, private, link-local …) only for
/// callers that may make the server reach any address: the administration
/// right (`PROBE`), a token or this computer.
fn may_reach_internal(access: &Access) -> bool {
    match access {
        Access::Session(u) => PROBE.iter().any(|r| u.may(*r)),
        Access::Local | Access::Token => true,
        Access::Open => false,
    }
}

/// Downloads the file at an http(s) address and stores it like an upload; the
/// address stays in `url` as its source. The server reaches an address of the
/// caller's choice: like the import only locally, with a token or for a
/// logged-in user with the parts right.
async fn datasheet_fetch(State(st): State<Shared>, access: Access, User(a): User, Json(b): Json<DatasheetLinkB>) -> R<J> {
    let owner = domain::datasheets::Owner::from_ids(b.part_id, b.variant_id)?;
    server_tools_allowed(&st, &access, &[crate::auth::Right::Teile])?;
    datasheets_ready(&st, true).await?;
    // the download is held in memory like an upload: same slots
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let f = domain::datasheets::fetch(&b.url, domain::datasheets::MAX_BYTES, domain::datasheets::FETCH_TIMEOUT, may_reach_internal(&access)).await?;
    let id = domain::datasheets::add_fetched(&st.db, &a, owner, f, b.bezeichnung, b.info).await?;
    Ok(Json(serde_json::to_value(domain::datasheets::get(&st.db, id).await?)?))
}

#[derive(Deserialize)]
struct DatasheetSearchQ {
    /// own search words; else built from the part
    q: Option<String>,
    part_id: Option<i64>,
    limit: Option<usize>,
}

/// Datasheet candidates from the configured SearXNG ([KI] Suche): for `q` or,
/// without it, the name and article numbers of part `part_id`; PDF addresses first.
async fn datasheets_search(State(st): State<Shared>, Query(q): Query<DatasheetSearchQ>) -> R<J> {
    let ini = crate::settings::ElagerIni::load(st.elager_ini.clone())?;
    let base = crate::websearch::base(&ini)?;
    let query = match (q.q.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()), q.part_id) {
        (Some(s), _) => s,
        (None, Some(id)) => domain::datasheets::search_query(&st.db, id).await?,
        (None, None) => return Err(DomainError::Invalid("Suchbegriff (q) oder Bauteil (part_id) angeben".into()).into()),
    };
    let hits = crate::websearch::search(&base, &query, q.limit.unwrap_or(10), true).await?;
    Ok(Json(json!({"query": query, "results": hits})))
}

#[derive(Deserialize)]
struct DatasheetUpdateB {
    bezeichnung: Option<String>,
    info: Option<String>,
}

async fn datasheet_update(State(st): State<Shared>, User(a): User, Path(id): Path<i64>, Json(b): Json<DatasheetUpdateB>) -> R<J> {
    domain::datasheets::update(&st.db, &a, id, b.bezeichnung, b.info).await?;
    Ok(Json(serde_json::to_value(domain::datasheets::get(&st.db, id).await?)?))
}

async fn datasheet_delete(State(st): State<Shared>, User(a): User, Path(id): Path<i64>) -> R<J> {
    domain::datasheets::delete(&st.db, &a, id).await?;
    Ok(ok())
}

/// Text of a stored datasheet (PDF text layer, text, CSV, HTML) as MCP
/// `read_datasheet` returns it: `?pages=1-5`, `?query=…`, `?max_chars=…`,
/// `?offset=…`. Reading is enough, like the download; the read-only `?token=`
/// key is not taken here (no link or picture needs it).
async fn datasheet_text(State(st): State<Shared>, Path(id): Path<i64>, Query(q): Query<domain::datasheet_text::Request>) -> R<J> {
    datasheets_ready(&st, false).await?;
    Ok(Json(domain::datasheet_text::read(&st.db, id, &q, domain::datasheet_text::default_cache().as_deref()).await?))
}

/// The stored file: shown in the browser only for PDF, common pictures and plain
/// text, else as download; sandboxed and never sniffed.
async fn datasheet_file(State(st): State<Shared>, Path(id): Path<i64>) -> Result<Response, ApiError> {
    datasheets_ready(&st, false).await?;
    // each download holds its file in memory until it is sent
    let slot = DOWNLOADS.acquire().await.map_err(anyhow::Error::from)?;
    let f = domain::datasheets::get_file(&st.db, id).await?;
    let d = domain::datasheets::delivery(&f.mime, &f.name);
    let len = f.bytes.len();
    let mut headers = HeaderMap::new();
    for (k, v) in [
        (header::CONTENT_TYPE, d.content_type),
        (header::CONTENT_DISPOSITION, d.disposition),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        (header::CACHE_CONTROL, "private, max-age=60".to_string()),
        (header::REFERRER_POLICY, "no-referrer".to_string()),
        (header::CONTENT_LENGTH, len.to_string()),
    ] {
        headers.insert(k, v.parse().map_err(anyhow::Error::from)?);
    }
    if d.sandbox {
        headers.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static("sandbox"));
    }
    // streamed from the buffer; the slot is released once the body is done
    let reader = HeldReader { inner: std::io::Cursor::new(f.bytes), _slot: slot };
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::with_capacity(reader, 256 * 1024));
    Ok((headers, body).into_response())
}

/// Downloads of stored datasheets at the same time (each holds its file in memory).
static DOWNLOADS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

/// A reader that keeps a semaphore slot until it is dropped (end of the response body).
struct HeldReader {
    inner: std::io::Cursor<Vec<u8>>,
    _slot: tokio::sync::SemaphorePermit<'static>,
}

impl tokio::io::AsyncRead for HeldReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

/// The datasheet table is there (extension v11) and, for a write, the database is writable.
async fn datasheets_ready(st: &AppState, write: bool) -> Result<(), ApiError> {
    if !domain::datasheets::available(&*st.db.schema().await) {
        return Err(DomainError::Conflict(format!(
            "Datenblätter brauchen die ElagER-Erweiterung v{} (Tabelle {})",
            domain::datasheets::MIN_DDL_VERSION,
            domain::datasheets::TABLE
        ))
        .into());
    }
    if write && st.db.readonly {
        return Err(DomainError::Conflict("Datenbank ist schreibgeschützt geöffnet – es wird nichts gespeichert".into()).into());
    }
    Ok(())
}

#[derive(Deserialize)]
struct DatasheetImportB {
    /// default: only check, write nothing
    #[serde(default = "yes")]
    dry_run: bool,
}

fn yes() -> bool {
    true
}

/// Copies the files named by EleLa's `Handbuch` fields into the database (the
/// fields stay unchanged). Reads files on the server: only locally or with a token.
async fn datasheets_import(State(st): State<Shared>, access: Access, User(a): User, Json(b): Json<DatasheetImportB>) -> R<J> {
    server_tools_allowed(&st, &access, &[crate::auth::Right::Teile])?;
    // a dry run only reads: allowed on a read-only database too
    datasheets_ready(&st, !b.dry_run).await?;
    let _slot = UPLOADS.acquire().await.map_err(anyhow::Error::from)?;
    Ok(Json(serde_json::to_value(domain::datasheets::import_handbuch(&st.db, &a, &st.files, b.dry_run).await?)?))
}

/// Settings, folder browser and connection test only for this computer, or with a
/// token: otherwise anyone in the network could rewrite the settings, look around
/// the server or probe hosts.
fn settings_file(st: &AppState, id: &str) -> Result<(Option<std::path::PathBuf>, &'static [crate::settings::Param], bool), ApiError> {
    match id {
        "elela" => Ok((st.ini_path.as_ref().map(std::path::PathBuf::from), crate::settings::ELELA, false)),
        "elager" => Ok((Some(st.elager_ini.clone()), crate::settings::ELAGER, true)),
        _ => Err(DomainError::NotFound(format!("Unbekannte Einstellungsdatei {id}")).into()),
    }
}

async fn settings_get(State(st): State<Shared>, access: Access) -> R<J> {
    server_tools_allowed(&st, &access, SETTINGS)?;
    let st2 = st.clone();
    let (elela, elager) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let (p, schema, _) = settings_file(&st2, "elela").map_err(|e| e.0)?;
        let elela = crate::settings::view("elela", p.as_deref(), schema, st2.settings_locked.clone())?;
        let (p, schema, _) = settings_file(&st2, "elager").map_err(|e| e.0)?;
        let elager = crate::settings::view("elager", p.as_deref(), schema, st2.settings_locked.clone())?;
        Ok((elela, elager))
    })
    .await??;
    // Path translation for the folder chooser: EleLa.ini must get the paths the
    // EleLa clients see (\\PDC\…), not the server's (/mnt/pdc/…).
    let maps: Vec<_> = st.files.maps.iter().map(|(from, to)| json!({ "from": from, "to": to })).collect();
    Ok(Json(json!({ "elela": elela, "elager": elager, "path_maps": maps })))
}

/// Sections of elager.ini a session user with `einstellungen` may change: the
/// shop API keys. Everything else is admin work (`benutzer`): [Server] holds the
/// token, [EleLa]/EleLa.ini the database, [Dateien] the readable folders, [KI …]
/// the endpoints the stored AI keys are sent to.
const SETTINGS_SHOPS: &[&str] = &["DigiKey", "Farnell", "LCSC", "Mouser", "TME"];

/// The right a settings write needs from a session user.
fn settings_right(id: &str, b: &crate::settings::Save) -> crate::auth::Right {
    let shops_only = id == "elager" && b.renames.is_empty() && b.changes.iter().all(|c| SETTINGS_SHOPS.iter().any(|s| s.eq_ignore_ascii_case(c.section.trim())));
    if shops_only {
        crate::auth::Right::Einstellungen
    } else {
        crate::auth::Right::Benutzer
    }
}

/// Behind a reverse proxy (server service) the browser may change only the AI
/// and shop sections of elager.ini. [Server] (token, bind address), [Dateien]
/// (readable folders) and [EleLa] (database file) stay root's work: with them
/// an admin could expose /etc/elager (database password) or bypass nginx.
fn settings_proxy_allowed(id: &str, b: &crate::settings::Save) -> bool {
    id == "elager"
        && b.changes.iter().all(|c| {
            let s = c.section.trim();
            // where the chat history lies is root's choice (a file the service writes)
            let chat_file = s.eq_ignore_ascii_case("KI") && c.key.trim().eq_ignore_ascii_case(crate::aichat::store::KEY_FILE);
            !chat_file && (s.eq_ignore_ascii_case("KI") || crate::settings::ki_endpoint_name(s).is_some() || SETTINGS_SHOPS.iter().any(|x| x.eq_ignore_ascii_case(s)))
        })
}

/// Passwords of the mail accounts are never taken over the network.
const MAIL_PASSWORD_UI: &str = "Passwörter der Mailkonten ([Mail.<Kurzname>] Passwort/PasswortDatei) nimmt ElagER nicht über die Oberfläche an: direkt in der elager.ini des Servers eintragen (z. B. sudoedit)";

async fn settings_put(State(st): State<Shared>, access: Access, User(a): User, Path(id): Path<String>, Json(b): Json<crate::settings::Save>) -> R<J> {
    server_tools_allowed(&st, &access, SETTINGS)?;
    server_tools_allowed(&st, &access, &[settings_right(&id, &b)])?;
    if let Some(why) = &st.settings_locked {
        return Err(DomainError::Conflict(why.clone()).into());
    }
    if st.auth.behind_proxy && !settings_proxy_allowed(&id, &b) {
        return Err(DomainError::Forbidden("Hinter einem Reverse-Proxy sind im Browser nur KI-Server, Websuche und Shop-Zugänge änderbar; alles andere per sudoedit an der Datei".into()).into());
    }
    if id == "elager" && b.changes.iter().any(|c| c.value.is_some() && crate::mail::is_account_section(&c.section) && ["passwort", "passwortdatei"].contains(&c.key.trim().to_ascii_lowercase().as_str())) {
        return Err(DomainError::Forbidden(MAIL_PASSWORD_UI.into()).into());
    }
    let (path, schema, private) = settings_file(&st, &id)?;
    let Some(path) = path else {
        return Err(DomainError::Invalid("Keine EleLa.ini: ElagER wurde mit --db gestartet".into()).into());
    };
    let shown = path.display().to_string();
    let keys: Vec<String> = b.changes.iter().map(|c| format!("[{}] {}", c.section, c.key)).collect();
    let roots = st.files.roots.clone();
    let n = tokio::task::spawn_blocking(move || crate::settings::save(&path, schema, &b, private, &roots)).await??;
    // Names only: values may be secrets.
    tracing::info!("Einstellungen {shown} geändert von {}: {}", a.user, keys.join(", "));
    Ok(Json(json!({ "ok": true, "changed": n })))
}

#[derive(Deserialize)]
struct TestDb {
    protocol: Option<String>,
    hostname: Option<String>,
    port: Option<String>,
    database: Option<String>,
    user: Option<String>,
    /// None: use the password stored in the EleLa.ini.
    password: Option<String>,
}

/// Tries a read-only connection with the values from the form (nothing is saved).
async fn settings_test_db(State(st): State<Shared>, access: Access, Json(b): Json<TestDb>) -> R<J> {
    // the database connection is admin work (see SETTINGS_SHOPS)
    server_tools_allowed(&st, &access, &[crate::auth::Right::Benutzer])?;
    let mut ini = match &st.ini_path {
        Some(p) => crate::config::EleLaIni::load(std::path::Path::new(p)).unwrap_or_else(|_| crate::config::EleLaIni { path: p.into(), ..Default::default() }),
        None => crate::config::EleLaIni::default(),
    };
    let db = ini.sections.entry("db".into()).or_default();
    // The stored password only goes to the stored server: otherwise anyone with
    // access to the GUI could send it to a host of their choice.
    if b.password.is_none() && db.get("password").is_some_and(|p| !p.trim().is_empty()) {
        let same = |k: &str, v: &Option<String>| v.as_deref().is_none_or(|v| v.trim().eq_ignore_ascii_case(db.get(k).map(|s| s.trim()).unwrap_or("")));
        if !(same("protocol", &b.protocol) && same("hostname", &b.hostname) && same("port", &b.port) && same("user", &b.user)) {
            return Err(DomainError::Invalid("Server oder Benutzer geändert: bitte das Passwort für den Test eingeben".into()).into());
        }
    }
    for (k, v) in [("protocol", b.protocol), ("hostname", b.hostname), ("port", b.port), ("database", b.database), ("user", b.user), ("password", b.password)] {
        if let Some(v) = v {
            db.insert(k.into(), v);
        }
    }
    let url = ini.db_url().map_err(|e| DomainError::Invalid(format!("{e:#}")))?;
    let opts = crate::db::ConnectOptions { url, readonly: true, create: false };
    let res = tokio::time::timeout(std::time::Duration::from_secs(10), crate::db::Db::connect(opts)).await;
    let msg = match res {
        Err(_) => return Ok(Json(json!({ "ok": false, "message": "Keine Antwort nach 10 s" }))),
        Ok(Err(e)) => return Ok(Json(json!({ "ok": false, "message": format!("{e:#}") }))),
        Ok(Ok(db)) => {
            let s = db.schema().await;
            if s.is_elela() {
                format!("Verbunden: {} · EleLa {}", db.display_url, s.elela_version.as_deref().unwrap_or("?"))
            } else {
                return Ok(Json(json!({ "ok": false, "message": format!("Verbunden mit {}, aber das ist keine EleLa-Datenbank", db.display_url) })));
            }
        }
    };
    Ok(Json(json!({ "ok": true, "message": msg })))
}

#[derive(Deserialize)]
struct FsQ {
    path: Option<String>,
    #[serde(default)]
    files: bool,
    #[serde(default)]
    ext: String,
}

async fn fs_list(State(st): State<Shared>, access: Access, Query(q): Query<FsQ>) -> R<crate::settings::FsListing> {
    server_tools_allowed(&st, &access, PATH_RIGHTS)?;
    // A session user without `einstellungen` only browses the shared folders
    // (Dateien roots, manuals), not the whole file system of the server.
    let path = match &access {
        Access::Session(u) if !u.may(crate::auth::Right::Einstellungen) => Some(fs_path_in_roots(&st, q.path.as_deref())?),
        _ => q.path,
    };
    let l = tokio::task::spawn_blocking(move || crate::settings::list_dir(path.as_deref(), q.files, &q.ext)).await??;
    Ok(Json(l))
}

/// The folder to list for a restricted user: inside a root of the file access
/// (no path: the first root), else 403.
fn fs_path_in_roots(st: &AppState, path: Option<&str>) -> Result<String, ApiError> {
    let denied = || -> ApiError { DomainError::Forbidden("Ordner außerhalb der freigegebenen Verzeichnisse".into()).into() };
    let roots: Vec<&std::path::PathBuf> = st.files.roots.iter().chain(st.files.handbuch.iter()).collect();
    let dir = match path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => std::path::PathBuf::from(p),
        None => roots.first().map(|r| r.to_path_buf()).ok_or_else(denied)?,
    };
    let canon = std::fs::canonicalize(&dir).map_err(|_| denied())?;
    let inside = roots.iter().any(|r| std::fs::canonicalize(r).is_ok_and(|r| canon.starts_with(r)));
    if !inside {
        return Err(denied());
    }
    Ok(canon.display().to_string())
}

#[cfg(test)]
mod login_tests {
    use super::*;
    use crate::auth::{hash_password, NewUser};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct Resp {
        status: u16,
        head: String,
        body: String,
    }

    impl Resp {
        fn json(&self) -> J {
            serde_json::from_str(&self.body).unwrap_or(J::Null)
        }
        fn cookie(&self) -> Option<String> {
            self.head
                .lines()
                .find_map(|l| l.strip_prefix("set-cookie: ").or_else(|| l.strip_prefix("Set-Cookie: ")))
                .map(String::from)
        }
    }

    async fn http(addr: std::net::SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Resp {
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
        if !body.is_empty() {
            req.push_str("Content-Type: application/json\r\n");
        }
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(body);
        tcp.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        tcp.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).to_string();
        let status = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        // chunked answers: take the JSON between the first '{' or '[' and the end
        let body = match body.find(['{', '[']) {
            Some(i) if !body.starts_with(['{', '[']) => body[i..].lines().next().unwrap_or("").to_string(),
            _ => body.to_string(),
        };
        Resp { status, head: head.to_string(), body }
    }

    fn state(db: Db, loopback_only: bool, token: Option<&str>) -> Shared {
        Arc::new(AppState {
            db,
            loopback_only,
            ini_path: None,
            files: Default::default(),
            default_user: "tester".into(),
            ai_user: "KI-Test".into(),
            ai_readonly: false,
            token: token.map(String::from),
            read_token: "lesekey".into(),
            elager_ini: std::path::PathBuf::from("/nonexistent/ElageR.ini"),
            settings_locked: None,
            ui: Default::default(),
            chats: Default::default(),
            auth: Arc::new(crate::auth::Auth::new(true, false)),
        })
    }

    /// A project with the switch "Mail" on is created even when no account
    /// can hold its folder; the switch goes through REST, off by default.
    #[tokio::test]
    async fn project_mail_switch_never_blocks_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let st = state(db.clone(), true, None);
        let Json(r) = create_project(State(st.clone()), User(Actor::new("t")), Json(json!({"bezeichnung": "Mit Mail", "mail": true}))).await.unwrap_or_else(|e| panic!("{}", e.0));
        let id = r["id"].as_i64().unwrap();
        assert!(r["hinweis"].is_null());
        assert!(domain::projectmail::state_of(&db, id).await.unwrap().aktiv);
        // the folder step: no account, a note, never an error
        let s = crate::projectmail::sync_now(&mail_ctx(&st), id).await.unwrap();
        assert_eq!(s.status.as_deref(), Some(domain::projectmail::NO_ACCOUNT));
        let Json(m) = project_mail(State(st.clone()), Path(id)).await.unwrap_or_else(|e| panic!("{}", e.0));
        assert!(m["mail"]["aktiv"].as_bool().unwrap() && m["konto"].is_null() && m["hinweis"].is_string());
        // without the flag: off
        let Json(r) = create_project(State(st.clone()), User(Actor::new("t")), Json(json!({"bezeichnung": "Ohne"}))).await.unwrap_or_else(|e| panic!("{}", e.0));
        let other = r["id"].as_i64().unwrap();
        assert!(!domain::projectmail::state_of(&db, other).await.unwrap().aktiv);
        let Json(s) = project_mail_set(State(st.clone()), User(Actor::new("t")), Path(other), Json(MailSwitch { aktiv: true })).await.unwrap_or_else(|e| panic!("{}", e.0));
        assert!(s.aktiv);
        // a rename with the switch on is only a background step for the project
        let _ = update_project(State(st.clone()), User(Actor::new("t")), Path(other), Json(json!({"bezeichnung": "Umbenannt", "mail": false}))).await.unwrap_or_else(|e| panic!("{}", e.0));
        assert!(!domain::projectmail::state_of(&db, other).await.unwrap().aktiv);
        assert!(project_mail_folder(State(st.clone()), Path(other)).await.is_err(), "switch off: no folder step");
        let Json(l) = project_mails(State(st.clone()), Path(other)).await.unwrap_or_else(|e| panic!("{}", e.0));
        assert!(l.mails.is_empty() && l.hinweis.unwrap().contains("ausgeschaltet"));
        assert!(create_project(State(st), User(Actor::new("t")), Json(json!({"bezeichnung": "X", "mail": "ja"}))).await.is_err());
        assert_eq!(route_right(&axum::http::Method::GET, "/projects/3/mails"), Some(crate::auth::Right::Projekte));
        assert_eq!(route_right(&axum::http::Method::PUT, "/projects/3/mail"), Some(crate::auth::Right::Projekte));
    }

    /// The SMTP password of elager.ini never shows up in any answer (info,
    /// company, settings, connection test, address e-mails); writing the
    /// addresses needs the right `teile`, the test `einstellungen`.
    #[tokio::test]
    async fn mail_password_never_in_answers() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        db.execute_raw("INSERT INTO adr (ID, Bezeichnung, EMail, Kunde) VALUES (5, 'Kunde', 'k@example.com', 1)").await.unwrap();
        let ini = dir.path().join("elager.ini");
        // port 9 (discard) on loopback: refused at once, nothing leaves the machine
        std::fs::write(&ini, "[Mail]\nServer=127.0.0.1\nPort=9\nSicherheit=tls\nBenutzer=werkstatt-login\nPasswort=Sehr-Geheim-42\nAbsender=rechnung@example.org\n").unwrap();
        let st = state(db, true, Some("tok"));
        let st = Arc::new(AppState { elager_ini: ini, ..Arc::try_unwrap(st).ok().unwrap() });
        let addr = serve(st).await;
        let auth = [("Authorization", "Bearer tok")];
        let mut seen = String::new();
        for (m, p, body) in [
            ("GET", "/api/info", ""),
            ("GET", "/api/company", ""),
            ("GET", "/api/settings", ""),
            ("POST", "/api/settings/mail/test", "{}"),
            ("PUT", "/api/addresses/5/emails", r#"[{"zweck": "rechnung", "email": "buchhaltung@example.com", "bemerkung": "Frau X"}]"#),
            ("GET", "/api/addresses/5/emails", ""),
        ] {
            let r = http(addr, m, p, &auth, body).await;
            assert_eq!(r.status, 200, "{m} {p}: {}", r.body);
            seen.push_str(&r.body);
        }
        assert!(!seen.contains("Sehr-Geheim-42"), "{seen}");
        let info = http(addr, "GET", "/api/info", &auth, "").await.json();
        assert_eq!(info["mail"], json!({"configured": true, "relay": false, "absender": "rechnung@example.org", "konto": null}));
        assert!(!info.to_string().contains("werkstatt-login"));
        let e = http(addr, "GET", "/api/addresses/5/emails", &auth, "").await.json();
        assert_eq!(e["emails"][0]["email"], "buchhaltung@example.com");
        let t = http(addr, "POST", "/api/settings/mail/test", &auth, "{}").await.json();
        assert_eq!(t["ok"], false, "{t}");
        assert_eq!(route_right(&axum::http::Method::PUT, "/addresses/5/emails"), Some(crate::auth::Right::Teile));
        assert_eq!(route_right(&axum::http::Method::POST, "/sales/invoices/5/send"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&axum::http::Method::GET, "/sales/invoices/5/mail"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&axum::http::Method::POST, "/settings/mail/test"), Some(crate::auth::Right::Einstellungen));
        // offers: the right of invoices, also for reading
        for m in [axum::http::Method::GET, axum::http::Method::POST, axum::http::Method::PUT, axum::http::Method::DELETE] {
            for p in [
                "/sales/offers",
                "/sales/offers/5",
                "/sales/offers/5/send",
                "/sales/offers/5/pdf",
                "/sales/offers/settings",
                "/sales/offers/5/customer-ab",
                "/sales/customer-abs",
                "/sales/customer-abs/5",
                "/sales/customer-abs/5/confirm",
                "/sales/customer-abs/5/send",
                "/sales/customer-abs/5/material",
                "/sales/customer-abs/5/order-missing",
                "/sales/customer-abs/settings",
            ] {
                assert_eq!(route_right(&m, p), Some(crate::auth::Right::Einstellungen), "{m} {p}");
            }
        }
    }

    /// Mail accounts (Einstellungen → Mail): the password stays in the ini and
    /// never shows up; a user with `einstellungen` edits the account but not its
    /// connection while a password is in the ini; the generic ini editor refuses
    /// account passwords; sending picks the account by purpose. No real mail
    /// server: the tests connect to port 9 on loopback (refused at once).
    #[tokio::test]
    async fn mail_accounts_rights_and_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let ini = dir.path().join("elager.ini");
        std::fs::write(&ini, "[Mail.blacksmith]\nServer=127.0.0.1\nPasswort=Konto-Geheim-7\n").unwrap();
        let a = Actor::new("t");
        crate::auth::create_role(&db, &a, &crate::auth::RoleInput { name: Some("Buero".into()), rechte: Some(vec!["einstellungen".into()]), info: None }).await.unwrap();
        add_user(&db, "chef", "admin").await;
        add_user(&db, "buero", "Buero").await;
        add_user(&db, "leser", "lesen").await;
        let st = state(db, true, None);
        let st = Arc::new(AppState { elager_ini: ini.clone(), ..Arc::try_unwrap(st).ok().unwrap() });
        let addr = serve(st).await;
        let origin = format!("http://{addr}");
        let chef = login(addr, "chef").await;
        let chef = [("Cookie", chef.as_str()), ("Origin", origin.as_str())];
        let body = json!({"kurzname": "blacksmith", "absender_email": "blacksmith@example.org", "absender_name": "Schmiede", "smtp_server": "127.0.0.1", "smtp_port": 9,
            "smtp_sicherheit": "tls", "smtp_benutzer": "blacksmith@example.org", "imap_server": "127.0.0.1", "imap_port": 9, "zwecke": ["rechnungsversand"]});
        let r = http(addr, "POST", "/api/mail-accounts", &chef, &body.to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let k = r.json();
        let id = k["id"].as_i64().unwrap();
        assert_eq!(k["passwort_in_ini"], true, "{k}");
        assert_eq!(k["ini_zeilen"][0], "[Mail.blacksmith]");
        assert_eq!(k["ini_zeilen"][1], "Server=127.0.0.1", "the password is bound to the server");
        assert_eq!(k["ini_zeilen"][2], "Port=9");
        assert_eq!(k["ini_zeilen"][3], "TLS=tls");
        assert_eq!(k["standard"], false, "never the default by itself");
        // a password is never taken
        let r = http(addr, "POST", "/api/mail-accounts", &chef, &json!({"id": id, "passwort": "neu"}).to_string()).await;
        assert_eq!(r.status, 400, "{}", r.body);
        let r = http(addr, "PUT", "/api/settings/elager", &chef, &json!({"fingerprint": "", "changes": [{"section": "Mail.blacksmith", "key": "Passwort", "value": "neu"}]}).to_string()).await;
        assert_eq!(r.status, 403, "{}", r.body);
        assert!(std::fs::read_to_string(&ini).unwrap().contains("Konto-Geheim-7"), "ini unchanged");
        // sending of invoices uses the account (its purpose); purchase orders stay with the ini (no default)
        let info = http(addr, "GET", "/api/info", &chef, "").await.json();
        assert_eq!(info["mail"]["konto"], "blacksmith", "{info}");
        assert_eq!(info["mail"]["configured"], true, "{info}");
        assert_eq!(info["mail"]["absender"], "Schmiede <blacksmith@example.org>");
        assert_eq!(info["mail_bestellungen"]["konto"], json!(null), "{info}");
        // the office: reads and edits, but not the connection
        let buero = login(addr, "buero").await;
        let buero = [("Cookie", buero.as_str()), ("Origin", origin.as_str())];
        let r = http(addr, "GET", "/api/mail-accounts", &buero, "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        let all = r.json();
        assert_eq!(all["verwendung"][0], json!({"zweck": "rechnungsversand", "konto": "blacksmith"}));
        let r = http(addr, "POST", "/api/mail-accounts", &buero, &json!({"id": id, "bezeichnung": "Versand", "zwecke": ["rechnungsversand", "bestellungen"]}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let info = http(addr, "GET", "/api/info", &chef, "").await.json();
        assert_eq!(info["mail_bestellungen"]["konto"], "blacksmith", "{info}");
        let r = http(addr, "POST", "/api/mail-accounts", &buero, &json!({"id": id, "smtp_server": "mail.example.com"}).to_string()).await;
        assert_eq!(r.status, 403, "{}", r.body);
        assert!(r.body.contains("Benutzer"), "{}", r.body);
        let r = http(addr, "POST", "/api/mail-accounts", &buero, &json!({"kurzname": "BLACKSMITH2", "absender_email": "x@example.org"}).to_string()).await;
        assert_eq!(r.status, 200, "a new account without a password in the ini: {}", r.body);
        let neu = r.json()["id"].as_i64().unwrap();
        let r = http(addr, "POST", "/api/mail-accounts", &buero, &json!({"id": neu, "kurzname": "blacksmith"}).to_string()).await;
        assert_eq!(r.status, 409, "the name is taken: {}", r.body);
        // connection tests: refused port, a clear answer without the password
        for art in ["smtp", "imap"] {
            let r = http(addr, "POST", &format!("/api/mail-accounts/{id}/test"), &buero, &json!({"art": art}).to_string()).await;
            assert_eq!(r.status, 200, "{art}: {}", r.body);
            assert_eq!(r.json()["ok"], false, "{art}: {}", r.body);
        }
        let r = http(addr, "DELETE", &format!("/api/mail-accounts/{neu}"), &buero, "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        // reading only: no access to the accounts
        let leser = login(addr, "leser").await;
        let r = http(addr, "GET", "/api/mail-accounts", &[("Cookie", leser.as_str())], "").await;
        assert_eq!(r.status, 403, "{}", r.body);
        let mut seen = String::new();
        for p in ["/api/mail-accounts", "/api/info", "/api/company", "/api/settings"] {
            seen.push_str(&http(addr, "GET", p, &chef, "").await.body);
        }
        assert!(!seen.contains("Konto-Geheim-7"), "{seen}");
        assert_eq!(route_right(&axum::http::Method::GET, "/mail-accounts"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&axum::http::Method::POST, "/mail-accounts/3/test"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&axum::http::Method::DELETE, "/mail-accounts/3"), Some(crate::auth::Right::Einstellungen));
    }

    /// Personal mailbox, profile and footer (v45): an administrator links a
    /// mailbox to a user, nobody else, and only an administrator changes,
    /// deletes or tests it; it has no purposes and is never the default; the
    /// owner sends through it (the others through the purpose account),
    /// changes only display name and folders, sets its password into the
    /// elager.ini (never shown, never in an answer; a file that cannot be
    /// written is a 409) and the own contact data; someone else's mailbox
    /// stays closed in the mail app; access without a login acts only for
    /// `[Mail] KiBenutzer`, never for a name it sends; only the
    /// administration right changes the footer.
    #[tokio::test]
    async fn personal_mailbox_profile_and_footer() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        db.execute_raw("INSERT INTO elager_firma (Gueltig_Ab, Name, Kleinunternehmer) VALUES ('2020-01-01', 'Musterwerkstatt Elektronik', 0)").await.unwrap();
        let conf = dir.path().join("conf");
        std::fs::create_dir(&conf).unwrap();
        let ini = conf.join("elager.ini");
        std::fs::write(&ini, "; ElagER\n[Mail.rechnung]\nServer=127.0.0.1\nPasswort=Firma-Geheim-1\n").unwrap();
        let a = Actor::new("t");
        crate::auth::create_role(&db, &a, &crate::auth::RoleInput { name: Some("Buero".into()), rechte: Some(vec!["einstellungen".into(), "mail".into()]), info: None }).await.unwrap();
        add_user(&db, "chef", "admin").await;
        add_user(&db, "anna", "Buero").await;
        add_user(&db, "buero", "Buero").await;
        add_user(&db, "bernd", "Buero").await;
        let anna_id = crate::auth::list_users(&db).await.unwrap().iter().find(|u| u.name == "anna").unwrap().id;
        let bernd_id = crate::auth::list_users(&db).await.unwrap().iter().find(|u| u.name == "bernd").unwrap().id;
        let st = state(db, true, None);
        let st = Arc::new(AppState { elager_ini: ini.clone(), ..Arc::try_unwrap(st).ok().unwrap() });
        let st2 = st.clone();
        let addr = serve(st).await;
        let origin = format!("http://{addr}");
        let (chef, anna, buero) = (login(addr, "chef").await, login(addr, "anna").await, login(addr, "buero").await);
        let chef = [("Cookie", chef.as_str()), ("Origin", origin.as_str())];
        let anna = [("Cookie", anna.as_str()), ("Origin", origin.as_str())];
        let buero = [("Cookie", buero.as_str()), ("Origin", origin.as_str())];
        let mut seen = String::new();
        let company = json!({"kurzname": "rechnung", "absender_email": "rechnung@example.org", "smtp_server": "127.0.0.1", "smtp_port": 9, "smtp_sicherheit": "tls", "zwecke": ["rechnungsversand"]});
        let r = http(addr, "POST", "/api/mail-accounts", &chef, &company.to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let company_id = r.json()["id"].as_i64().unwrap();
        // a user without the administration right links no mailbox
        let own = json!({"kurzname": "anna", "absender_email": "anna@example.org", "smtp_server": "127.0.0.1", "smtp_port": 9, "smtp_sicherheit": "tls", "benutzer_id": anna_id});
        let r = http(addr, "POST", "/api/mail-accounts", &buero, &own.to_string()).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "POST", "/api/mail-accounts", &buero, &json!({"id": company_id, "benutzer_id": anna_id, "zwecke": []}).to_string()).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "POST", "/api/mail-accounts", &chef, &own.to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let anna_acc = r.json()["id"].as_i64().unwrap();
        let r = http(addr, "POST", "/api/mail-accounts", &chef, &json!({"id": company_id, "benutzer_id": anna_id, "zwecke": []}).to_string()).await;
        assert_eq!(r.status, 409, "one per user: {}", r.body);
        // a personal mailbox serves only its owner: no purposes, never the default
        for bad in [json!({"id": anna_acc, "zwecke": ["rechnungsversand"]}), json!({"id": anna_acc, "standard": true})] {
            let r = http(addr, "POST", "/api/mail-accounts", &chef, &bad.to_string()).await;
            assert_eq!(r.status, 400, "{bad}: {}", r.body);
            assert!(r.body.contains("persönliches Postfach"), "{}", r.body);
        }
        // only the administration right changes, deletes or tests it
        let r = http(addr, "POST", "/api/mail-accounts", &buero, &json!({"id": anna_acc, "smtp_server": "mail.evil.example"}).to_string()).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "POST", "/api/mail-accounts", &buero, &json!({"id": anna_acc, "bezeichnung": "Anna"}).to_string()).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "POST", &format!("/api/mail-accounts/{anna_acc}/test"), &buero, r#"{"art": "smtp"}"#).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "DELETE", &format!("/api/mail-accounts/{anna_acc}"), &buero, "").await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "POST", "/api/mail-accounts", &buero, &json!({"id": company_id, "bezeichnung": "Rechnungen"}).to_string()).await;
        assert_eq!(r.status, 200, "a company account stays the office's: {}", r.body);
        let all = http(addr, "GET", "/api/mail-accounts", &chef, "").await.json();
        assert!(all["benutzer"].as_array().unwrap().iter().any(|u| u["name"] == "anna"), "{all}");
        assert!(!all.to_string().contains("passwort_hash") && !all.to_string().contains("$argon2"), "{all}");
        // the sender: anna's own mailbox, the others the purpose account
        let info = http(addr, "GET", "/api/info", &anna, "").await.json();
        assert_eq!(info["mail"]["konto"], "anna", "{info}");
        let ms = mail_status(&st2, domain::mail_accounts::RECHNUNGSVERSAND, "anna").await;
        assert_eq!((ms.persoenlich, ms.bcc.as_deref()), (true, Some("rechnung@example.org")), "the company keeps its copy (BCC to the purpose account): {ms:?}");
        let cfg = mail_config(&st2, domain::mail_accounts::RECHNUNGSVERSAND, "anna").await.unwrap();
        assert_eq!((cfg.bcc.as_ref().map(|m| m.email.to_string()), cfg.bcc_archive), (Some("rechnung@example.org".into()), true));
        let info = http(addr, "GET", "/api/info", &buero, "").await.json();
        assert_eq!(info["mail"]["konto"], "rechnung", "{info}");
        // a personal mailbox that cannot send (no password yet): the purpose account, with a note
        let bernd_box = json!({"kurzname": "bernd", "absender_email": "bernd@example.org", "smtp_server": "127.0.0.1", "smtp_port": 9, "smtp_sicherheit": "tls", "smtp_benutzer": "bernd", "benutzer_id": bernd_id});
        let r = http(addr, "POST", "/api/mail-accounts", &chef, &bernd_box.to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let bernd = login(addr, "bernd").await;
        let info = http(addr, "GET", "/api/info", &[("Cookie", bernd.as_str())], "").await.json();
        assert_eq!(info["mail"]["konto"], "rechnung", "{info}");
        let ms = mail_status(&st2, domain::mail_accounts::RECHNUNGSVERSAND, "bernd").await;
        assert!(ms.hinweis.as_deref().unwrap_or("").contains("Persönliches Postfach „bernd“ kann nicht senden"), "{ms:?}");
        assert!(!ms.persoenlich && ms.konto.as_deref() == Some("rechnung"), "{ms:?}");
        // the own profile
        let p = json!({"anzeigename": "Anna Muster", "funktion": "Inhaberin", "telefon": "0123 456789", "email": "anna@example.org"});
        let r = http(addr, "PUT", "/api/me/profile", &anna, &p.to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["ansprechpartner"], "Anna Muster, Inhaberin, Tel. 0123 456789, E-Mail anna@example.org");
        let r = http(addr, "PUT", "/api/me/profile", &anna, r#"{"email": "keine adresse"}"#).await;
        assert_eq!(r.status, 400, "{}", r.body);
        // the own e-mail (Reply-To and contact on documents): the own mailbox's
        // address or one of the business; any other only by an administrator
        let r = http(addr, "PUT", "/api/me/profile", &anna, r#"{"email": "anna@fremd.example"}"#).await;
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("Absenderadresse des eigenen Postfachs"), "{}", r.body);
        let r = http(addr, "PUT", "/api/me/profile", &anna, r#"{"email": "a.muster@example.org"}"#).await;
        assert_eq!(r.status, 200, "a business address: {}", r.body);
        let r = http(addr, "PUT", "/api/me/profile", &anna, r#"{"email": "anna@example.org"}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let r = http(addr, "PUT", "/api/me/profile", &chef, r#"{"anzeigename": "Chef", "email": "chef@privat.example"}"#).await;
        assert_eq!(r.status, 200, "the right „Benutzer“ enters any: {}", r.body);
        let bernd_s = login(addr, "bernd").await;
        let bernd_h = [("Cookie", bernd_s.as_str()), ("Origin", origin.as_str())];
        let r = http(addr, "PUT", &format!("/api/users/{bernd_id}"), &chef, r#"{"email": "bernd@privat.example"}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let r = http(addr, "PUT", "/api/me/profile", &bernd_h, r#"{"anzeigename": "Bernd", "email": "bernd@privat.example"}"#).await;
        assert_eq!(r.status, 200, "an address the administrator entered stays: {}", r.body);
        let r = http(addr, "PUT", "/api/me/profile", &bernd_h, r#"{"email": "bernd@anders.example"}"#).await;
        assert_eq!(r.status, 400, "{}", r.body);
        let r = http(addr, "PUT", "/api/me/profile", &[], r#"{"anzeigename": "X"}"#).await;
        assert_eq!(r.status, 409, "only for a session: {}", r.body);
        // the administrator sees and edits the contact data too
        let r = http(addr, "GET", "/api/users", &chef, "").await;
        assert!(r.body.contains("\"anzeigename\":\"Anna Muster\""), "{}", r.body);
        assert!(!r.body.contains("argon2"), "{}", r.body);
        // the own mailbox: connection and password, nothing else
        let r = http(addr, "GET", "/api/me/mail-account", &anna, "").await;
        assert_eq!((r.json()["konto"]["kurzname"].as_str(), r.json()["konto"]["passwort_in_ini"].as_bool()), (Some("anna"), Some(false)), "{}", r.body);
        assert!(http(addr, "GET", "/api/me/mail-account", &buero, "").await.json()["konto"].is_null());
        // no sending in someone else's name: address and servers are the administrator's
        for bad in [
            json!({"zwecke": ["rechnungsversand"]}), json!({"benutzer_id": null}), json!({"kurzname": "x"}), json!({"standard": true}),
            json!({"absender_email": "chef@example.org"}), json!({"smtp_server": null}), json!({"smtp_server": "mail.evil.example"}), json!({"smtp_port": 25}), json!({"smtp_benutzer": "x"}),
        ] {
            let r = http(addr, "PUT", "/api/me/mail-account", &anna, &bad.to_string()).await;
            assert_eq!(r.status, 403, "{bad}: {}", r.body);
        }
        let r = http(addr, "PUT", "/api/me/mail-account", &anna, r#"{"absender_name": "Anna Muster"}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["konto"]["absender_name"], "Anna Muster");
        let r = http(addr, "PUT", "/api/me/mail-account", &buero, r#"{"absender_name": "X"}"#).await;
        assert_eq!(r.status, 404, "{}", r.body);
        let r = http(addr, "POST", "/api/me/mail-account/password", &anna, r#"{"passwort": "Anna-Geheim-9"}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        seen.push_str(&r.body);
        assert_eq!(r.json()["konto"]["passwort_in_ini"], true, "{}", r.body);
        let text = std::fs::read_to_string(&ini).unwrap();
        assert!(text.starts_with("; ElagER\n[Mail.rechnung]\nServer=127.0.0.1\nPasswort=Firma-Geheim-1\n"), "the rest stays: {text}");
        assert!(text.contains("[Mail.anna]\nServer=127.0.0.1\nPort=9\nTLS=tls\nPasswort=Anna-Geheim-9"), "{text}");
        let r = http(addr, "POST", "/api/me/mail-account/password", &anna, r#"{"passwort": "zwei\nzeilen"}"#).await;
        assert_eq!(r.status, 400, "{}", r.body);
        let r = http(addr, "POST", "/api/me/mail-account/password", &buero, r#"{"passwort": "x"}"#).await;
        assert_eq!(r.status, 404, "no mailbox, no password: {}", r.body);
        // the elager.ini cannot be written (here: not even read): a clear 409, nothing changed
        let keep = conf.join("elager.ini.keep");
        std::fs::rename(&ini, &keep).unwrap();
        std::fs::create_dir(&ini).unwrap();
        let r = http(addr, "POST", "/api/me/mail-account/password", &anna, r#"{"passwort": "Anna-Neu-10"}"#).await;
        std::fs::remove_dir(&ini).unwrap();
        std::fs::rename(&keep, &ini).unwrap();
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("nicht lesbar"), "{}", r.body);
        assert!(std::fs::read_to_string(&ini).unwrap().contains("Passwort=Anna-Geheim-9"));
        // the mail app: anna starts with her mailbox; nobody else opens it
        let m = http(addr, "GET", "/api/mail/accounts", &anna, "").await.json();
        assert_eq!(m["vorgabe"], anna_acc, "{m}");
        assert_eq!(m["fusszeile"], "Anna Muster\nInhaberin\nTel. 0123 456789\nanna@example.org\n\nMusterwerkstatt Elektronik", "{m}");
        let m = http(addr, "GET", "/api/mail/accounts", &buero, "").await.json();
        assert!(m["konten"].as_array().unwrap().iter().all(|k| k["id"] != anna_acc), "{m}");
        assert_eq!(m["vorgabe"], company_id, "{m}");
        let r = http(addr, "GET", &format!("/api/mail/accounts/{anna_acc}/folders"), &buero, "").await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "POST", "/api/mail/send", &buero, &json!({"konto_id": anna_acc, "an": "x@example.com", "betreff": "x", "text": "x"}).to_string()).await;
        assert_eq!(r.status, 403, "{}", r.body);
        // access without a login (this computer, a token, MCP): a name it sends never acts
        let claims = [("X-ElageR-User", "anna")];
        let info = http(addr, "GET", "/api/info", &claims, "").await.json();
        assert_eq!(info["mail"]["konto"], "rechnung", "{info}");
        let m = http(addr, "GET", "/api/mail/accounts", &claims, "").await.json();
        assert!(m["konten"].as_array().unwrap().iter().all(|k| k["id"] != anna_acc), "{m}");
        let r = http(addr, "GET", &format!("/api/mail/accounts/{anna_acc}/folders"), &claims, "").await;
        assert_eq!(r.status, 403, "{}", r.body);
        let f = http(addr, "GET", "/api/mail-footer", &claims, "").await.json();
        assert!(!f["vorschau"].as_str().unwrap_or("").contains("Anna"), "no clerk without a bound user: {f}");
        // the AI's mail tools (MCP) neither
        let ai = Actor::new("KI-Test").acting_as(bound_user(&st2).await);
        let v = crate::mailapp::mcp::call(&st2, None, &ai, "mail_folders", &json!({})).await.unwrap();
        assert!(v["konten"].as_array().unwrap().iter().all(|k| k["id"] != anna_acc), "{v}");
        let e = crate::mailapp::mcp::call(&st2, None, &ai, "mail_list", &json!({"account": "anna"})).await.unwrap_err().to_string();
        assert!(e.contains("nicht gefunden"), "{e}");
        // bound by the server's elager.ini: then in anna's name
        let mut text = std::fs::read_to_string(&ini).unwrap();
        text.push_str("\n[Mail]\nKiBenutzer=anna\n");
        std::fs::write(&ini, text).unwrap();
        let info = http(addr, "GET", "/api/info", &[], "").await.json();
        assert_eq!(info["mail"]["konto"], "anna", "{info}");
        let m = http(addr, "GET", "/api/mail/accounts", &[], "").await.json();
        assert_eq!(m["vorgabe"], anna_acc, "{m}");
        assert!(m["fusszeile"].as_str().unwrap().starts_with("Anna Muster"), "{m}");
        let ai = Actor::new("KI-Test").acting_as(bound_user(&st2).await);
        assert_eq!(ai.person(), "anna");
        let v = crate::mailapp::mcp::call(&st2, None, &ai, "mail_folders", &json!({})).await.unwrap();
        assert!(v["konten"].as_array().unwrap().iter().any(|k| k["id"] == anna_acc), "{v}");
        // the footer: everyone reads it, only the administration right changes it
        let f = http(addr, "GET", "/api/mail-footer", &anna, "").await.json();
        assert_eq!((f["darf_aendern"].as_bool(), f["text"].is_null()), (Some(false), true), "{f}");
        assert!(f["vorschau"].as_str().unwrap().starts_with("Anna Muster\nInhaberin"), "{f}");
        for who in [&anna, &buero] {
            let r = http(addr, "PUT", "/api/mail-footer", who, r#"{"text": "Gehackt"}"#).await;
            assert_eq!(r.status, 403, "{}", r.body);
        }
        let r = http(addr, "PUT", "/api/mail-footer", &chef, r#"{"text": "{{sachbearbeiter}}\n{{firma}}"}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["darf_aendern"], true);
        let f = http(addr, "GET", "/api/mail-footer", &anna, "").await.json();
        assert_eq!((f["text"].as_str(), f["vorschau"].as_str()), (Some("{{sachbearbeiter}}\n{{firma}}"), Some("Anna Muster\nMusterwerkstatt Elektronik")), "{f}");
        for (who, p) in [(&chef, "/api/mail-accounts"), (&anna, "/api/me/mail-account"), (&chef, "/api/users"), (&anna, "/api/info"), (&anna, "/api/mail/accounts"), (&anna, "/api/me/profile")] {
            seen.push_str(&http(addr, "GET", p, who, "").await.body);
        }
        assert!(!seen.contains("Anna-Geheim-9") && !seen.contains("Firma-Geheim-1"), "{seen}");
        assert_eq!(route_right(&axum::http::Method::PUT, "/mail-footer"), Some(crate::auth::Right::Benutzer));
        assert_eq!(route_right(&axum::http::Method::PUT, "/me/profile"), None);
        assert_eq!(route_right(&axum::http::Method::POST, "/me/mail-account/password"), None);
    }

    /// Without [Mail] the local relay with the company e-mail as sender.
    #[tokio::test]
    async fn mail_relay_with_company_sender() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let addr = serve(state(db.clone(), true, None)).await;
        let info = http(addr, "GET", "/api/info", &[], "").await.json();
        assert_eq!(info["mail"]["configured"], false, "{info}");
        db.execute_raw("INSERT INTO elager_firma (Gueltig_Ab, Name, Email) VALUES ('2020-01-01', 'Werkstatt', 'buero@example.org')").await.unwrap();
        let info = http(addr, "GET", "/api/info", &[], "").await.json();
        assert_eq!(info["mail"], json!({"configured": true, "relay": true, "absender": "buero@example.org", "konto": null}));
    }

    /// No e-mail from an open network server (no token, no users).
    #[tokio::test]
    async fn mail_send_refused_on_open_network() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(crate::db::test_db(dir.path()).await, false, None);
        let addr = serve(st).await;
        let r = http(addr, "POST", "/api/sales/invoices/1/send", &[], r#"{"art": "Rechnung", "confirm": true}"#).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("E-Mails versenden nur lokal"), "{}", r.body);
    }

    /// Refunds book money: never without confirm: true; bookkeeping right.
    #[tokio::test]
    async fn refunds_need_confirm() {
        let dir = tempfile::tempdir().unwrap();
        let addr = serve(state(crate::db::test_db(dir.path()).await, true, None)).await;
        for path in ["/api/sales/invoices/1/refund", "/api/sales/incoming/1/refund"] {
            for body in ["{}", r#"{"confirm": false, "betrag": "1.00"}"#] {
                let r = http(addr, "POST", path, &[], body).await;
                assert_eq!(r.status, 400, "{path}: {}", r.body);
                assert!(r.body.contains("confirm: true"), "{path}: {}", r.body);
            }
            assert_eq!(route_right(&axum::http::Method::POST, path.trim_start_matches("/api")), Some(crate::auth::Right::Einstellungen), "{path}");
        }
    }

    /// Late proofs over REST (v53): only with confirm, stored with the hash;
    /// no route replaces or deletes an attachment or proof (405/404, nothing
    /// changed); the invalid mark needs a reason.
    #[tokio::test]
    async fn proofs_over_rest_append_only() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        for sql in [
            "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
             ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'rechnung@example.org', '123/456/78901', 1, 14)",
            "INSERT INTO adr (ID, Bezeichnung, Ort) VALUES (60, 'Bauteile Versand', 'Berlin')",
        ] {
            db.execute_raw(sql).await.unwrap();
        }
        let a = Actor::new("test");
        let input = json!({ "adr_id": 60, "fremd_belegnr": "R-16", "belegdatum": "2025-03-13", "brutto": "12.50", "buchungsfall": "porto" });
        let doc = domain::incoming::create(&db, &a, input.as_object().unwrap(), None, false).await.unwrap();
        domain::incoming::release(&db, &a, doc.id).await.unwrap();
        let addr = serve(state(db.clone(), true, None)).await;
        let path = format!("/api/sales/incoming/{}/proofs", doc.id);
        let file = b"%PDF-1.4 rechnung";
        let form = |confirm: &str| {
            let b = "elagerNachweis7";
            let mut body = format!("--{b}\r\nContent-Disposition: form-data; name=\"confirm\"\r\n\r\n{confirm}\r\n");
            body.push_str(&format!("--{b}\r\nContent-Disposition: form-data; name=\"bemerkung\"\r\n\r\nDatum auf Rechnung 16.03.\r\n"));
            body.push_str(&format!("--{b}\r\nContent-Disposition: form-data; name=\"nachweis\"; filename=\"rechnung.pdf\"\r\nContent-Type: application/pdf\r\n\r\n"));
            body.push_str(std::str::from_utf8(file).unwrap());
            body.push_str(&format!("\r\n--{b}--\r\n"));
            (format!("multipart/form-data; boundary={b}"), body)
        };
        let raw = |method: &'static str, path: String, ct: String, body: String| async move {
            let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
            let req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\nContent-Type: {ct}\r\n\r\n{body}", body.len());
            tcp.write_all(req.as_bytes()).await.unwrap();
            let mut buf = Vec::new();
            tcp.read_to_end(&mut buf).await.unwrap();
            let text = String::from_utf8_lossy(&buf).to_string();
            let status: u16 = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
            (status, text)
        };
        let (ct, body) = form("false");
        let (status, text) = raw("POST", path.clone(), ct, body).await;
        assert!(status == 400 && text.contains("confirm: true"), "{text}");
        assert_eq!(db.scalar("SELECT COUNT(*) FROM elager_eingangsbeleg_anhang", &[]).await.unwrap().as_i64(), Some(0));
        let (ct, body) = form("true");
        let (status, text) = raw("POST", path.clone(), ct, body).await;
        assert_eq!(status, 200, "{text}");
        let sha = domain::incoming::sha256(file);
        assert!(text.contains(&sha) && text.contains("\"nachweis_nr\":1") && text.contains("Datum auf Rechnung 16.03."), "{text}");
        // replace or delete: no route takes it
        for (m, p) in [
            ("PUT", format!("/api/sales/incoming/{}/attachments/1", doc.id)),
            ("DELETE", format!("/api/sales/incoming/{}/attachments/1", doc.id)),
            ("PATCH", format!("/api/sales/incoming/{}/attachments/1", doc.id)),
            ("PUT", format!("/api/sales/incoming/{}/proofs/1", doc.id)),
            ("DELETE", format!("/api/sales/incoming/{}/proofs/1", doc.id)),
            ("PUT", path.clone()),
            ("DELETE", path.clone()),
        ] {
            let (ct, body) = form("true");
            let (status, text) = raw(m, p.clone(), ct, body).await;
            assert!(status == 404 || status == 405, "{m} {p}: {text}");
        }
        assert_eq!(db.scalar("SELECT COUNT(*) FROM elager_eingangsbeleg_anhang", &[]).await.unwrap().as_i64(), Some(1));
        let (_, _, bytes) = domain::incoming::attachment(&db, doc.id, 1).await.unwrap();
        assert_eq!(bytes, file.to_vec());
        // invalid: reason and confirm required
        let inv = format!("{path}/1/invalid");
        let r = http(addr, "POST", &inv, &[], r#"{"grund": "falsch", "confirm": false}"#).await;
        assert_eq!(r.status, 400, "{}", r.body);
        let r = http(addr, "POST", &inv, &[], r#"{"grund": " ", "confirm": true}"#).await;
        assert!(r.status == 400 && r.body.contains("Grund"), "{}", r.body);
        let r = http(addr, "POST", &inv, &[], r#"{"grund": "falsche Rechnung", "confirm": true}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["nachweise"][0]["gueltig"], json!(false));
        assert_eq!(r.json()["nachweise"][0]["datei_sha256"].as_str(), Some(sha.as_str()));
    }

    async fn serve(st: Shared) -> std::net::SocketAddr {
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(tcp, router(st)).await });
        addr
    }

    async fn add_user(db: &Db, name: &str, role: &str) {
        let h = hash_password("geheim123").unwrap();
        crate::auth::create_user(db, &Actor::new("t"), &NewUser { name: name.into(), rolle: Some(json!(role)), ..Default::default() }, h).await.unwrap();
    }

    async fn login(addr: std::net::SocketAddr, name: &str) -> String {
        let r = http(addr, "POST", "/api/login", &[], &json!({"name": name, "password": "geheim123"}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let c = r.cookie().unwrap();
        c.split(';').next().unwrap().to_string()
    }

    /// Multipart POST with a file field (raw bytes) and text fields.
    async fn post_multipart(addr: std::net::SocketAddr, path: &str, headers: &[(&str, &str)], file: &[u8], fields: &[(&str, &str)]) -> Resp {
        let b = "elagerTestGrenze42";
        let mut body = Vec::new();
        for (k, v) in fields {
            body.extend_from_slice(format!("--{b}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
        }
        body.extend_from_slice(format!("--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"p.zip\"\r\nContent-Type: application/zip\r\n\r\n").as_bytes());
        body.extend_from_slice(file);
        body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
        let mut req = format!(
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Length: {}\r\nContent-Type: multipart/form-data; boundary={b}\r\n",
            body.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        tcp.write_all(req.as_bytes()).await.unwrap();
        tcp.write_all(&body).await.unwrap();
        let mut buf = Vec::new();
        tcp.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).to_string();
        let status = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let body = match body.find(['{', '[']) {
            Some(i) if !body.starts_with(['{', '[']) => body[i..].lines().next().unwrap_or("").to_string(),
            _ => body.to_string(),
        };
        Resp { status, head: head.to_string(), body }
    }

    /// A project folder locked by another user refuses the ZIP upload (423), for a
    /// session and for the token; the holder uploads. The lock shows in the project.
    #[tokio::test]
    async fn project_folder_zip_refused_while_locked() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(docs.join("projekte/Alt")).unwrap();
        std::fs::create_dir_all(docs.join("projekte/Ziel")).unwrap();
        let mut s = (*state(db.clone(), false, Some("tok"))).clone();
        let (fa, w) = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[])
            .unwrap()
            .with_project_root(&docs.join("projekte"))
            .with_dav_writable(&[docs.join("projekte")]);
        assert!(w.is_empty(), "{w:?}");
        s.files = fa.clone();
        let st = Arc::new(s);
        let addr = serve(st.clone()).await;
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Ben", "entwickler").await;
        st.auth.changed();
        let alt = std::fs::canonicalize(docs.join("projekte/Alt")).unwrap();
        let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Netzteil", "handbuch" => alt.to_string_lossy().into_owned()})
            .await
            .unwrap();
        let other = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Anderes"}).await.unwrap();
        domain::folderlocks::acquire(&db, &fa, &alt, "Ben", None).await.unwrap();
        let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zw.start_file("Netzteil.kicad_pro", zip::write::SimpleFileOptions::default()).unwrap();
        zw.write_all(b"{}").unwrap();
        let z = zw.finish().unwrap().into_inner();
        let origin = format!("http://{addr}");
        let path = format!("/api/projects/{id}/folder-zip");
        let fields = [("name", "Neu"), ("replace_link", "true")];

        // the project shows who holds the lock
        let r = http(addr, "GET", &format!("/api/projects/{id}"), &[("Authorization", "Bearer tok")], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["lock"]["user"].as_str(), Some("Ben"));
        let r = http(addr, "GET", &format!("/api/projects/{other}"), &[("Authorization", "Bearer tok")], "").await;
        assert!(r.json()["lock"].is_null(), "{}", r.body);

        // an administrator and the token: 423 naming Ben, nothing unpacked
        let anna = login(addr, "Anna").await;
        let r = post_multipart(addr, &path, &[("Cookie", anna.as_str()), ("Origin", origin.as_str())], &z, &fields).await;
        assert_eq!(r.status, 423, "{}", r.body);
        assert!(r.body.contains("Ben"), "{}", r.body);
        let r = post_multipart(addr, &path, &[("Authorization", "Bearer tok")], &z, &fields).await;
        assert_eq!(r.status, 423, "{}", r.body);
        assert!(!docs.join("projekte/Neu").exists());
        // the target folder locked: refused too
        let ziel = std::fs::canonicalize(docs.join("projekte/Ziel")).unwrap();
        domain::folderlocks::acquire(&db, &fa, &ziel, "Ben", None).await.unwrap();
        let r = post_multipart(addr, &format!("/api/projects/{other}/folder-zip"), &[("Authorization", "Bearer tok")], &z, &[("name", "Ziel")]).await;
        assert_eq!(r.status, 423, "{}", r.body);
        assert!(std::fs::read_dir(&ziel).unwrap().next().is_none());
        // the holder uploads
        let ben = login(addr, "Ben").await;
        let r = post_multipart(addr, &path, &[("Cookie", ben.as_str()), ("Origin", origin.as_str())], &z, &fields).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(docs.join("projekte/Neu/Netzteil.kicad_pro").is_file());
    }

    /// POST /api/projects without a folder: a top-level project gets an empty folder
    /// below ProjektRoot (no note; the detail marks it empty), a sub-project none; a
    /// name a project in the trash owns, an existing folder and a name without a
    /// valid folder name give a note, the project is created all the same.
    #[tokio::test]
    async fn create_project_default_folder_over_rest() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(docs.join("projekte")).unwrap();
        let mut s = (*state(db.clone(), false, None)).clone();
        s.files = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projekte"));
        let st = Arc::new(s);
        let addr = serve(st.clone()).await;
        let root = st.files.project_root.clone().unwrap();
        let post = |b: J| async move { http(addr, "POST", "/api/projects", &[], &b.to_string()).await };

        let r = post(json!({"bezeichnung": "Mini"})).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.json()["hinweis"].is_null(), "{}", r.body);
        let mini = r.json()["id"].as_i64().unwrap();
        assert!(root.join("Mini").is_dir());
        let d = http(addr, "GET", &format!("/api/projects/{mini}"), &[], "").await.json();
        assert!(d["projekt"]["handbuch"].as_str().unwrap_or_default().ends_with("Mini"), "{d}");
        assert_eq!(d["ordner_leer"], json!(true), "{d}");
        // once something is in it, the folder is a folder to replace
        std::fs::write(root.join("Mini/Mini.kicad_pro"), "{}").unwrap();
        let d = http(addr, "GET", &format!("/api/projects/{mini}"), &[], "").await.json();
        assert_eq!(d["ordner_leer"], json!(false), "{d}");

        // a sub-project (or device) gets no folder
        let r = post(json!({"bezeichnung": "Teilplatine", "id_id": mini})).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.json()["hinweis"].is_null(), "{}", r.body);
        let sub = r.json()["id"].as_i64().unwrap();
        assert!(!root.join("Teilplatine").exists());
        let d = http(addr, "GET", &format!("/api/projects/{sub}"), &[], "").await.json();
        assert!(d["projekt"]["handbuch"].as_str().unwrap_or_default().is_empty(), "{d}");
        assert_eq!(d["ordner_leer"], json!(false), "{d}");

        // an existing folder of that name is not taken over
        std::fs::create_dir(root.join("Belegt")).unwrap();
        let r = post(json!({"bezeichnung": "Belegt"})).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let h = r.json()["hinweis"].as_str().unwrap_or_default().to_string();
        assert!(h.contains("Projektordner nicht angelegt") && h.contains("ProjektRoot") && h.contains("„Belegt“"), "{h}");

        // a name a project in the trash owns: the note names the trash
        let alt = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Alt"}).await.unwrap();
        domain::projectzip::create_default_folder(&db, &st.files, &Actor::new("t"), alt, "Alt").await.unwrap();
        domain::projecttrash::delete(&db, &st.files, &Actor::new("t"), alt, false).await.unwrap();
        assert!(!root.join("Alt").exists(), "moved to the trash");
        let r = post(json!({"bezeichnung": "Alt"})).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let h = r.json()["hinweis"].as_str().unwrap_or_default().to_string();
        assert!(h.contains("Papierkorb"), "{h}");
        assert!(!root.join("Alt").exists());

        // no valid folder name: a note, the project exists
        let r = post(json!({"bezeichnung": "???"})).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.json()["id"].as_i64().is_some());
        assert!(r.json()["hinweis"].as_str().unwrap_or_default().contains("keinen gültigen Ordnernamen"), "{}", r.body);
    }

    /// POST /api/projects/{id}/folder ("Projektordner anlegen"): an existing project
    /// without folder gets the empty default folder (750, linked, detail updated); a
    /// project with a folder, a sub-project, a taken name, a frozen project and a
    /// server without ProjektRoot get 409 with the reason and nothing is created.
    #[tokio::test]
    async fn create_folder_later_over_rest() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(docs.join("projekte")).unwrap();
        let a = Actor::new("t");
        // projects as they were before the default folder: none of them has a folder
        let old = projects::create(&db, &a, crate::data! {"bezeichnung" => "Altprojekt"}).await.unwrap();
        let sub = projects::create(&db, &a, crate::data! {"bezeichnung" => "Teil", "id_id" => old}).await.unwrap();
        let taken = projects::create(&db, &a, crate::data! {"bezeichnung" => "Belegt"}).await.unwrap();
        let frozen = projects::create(&db, &a, crate::data! {"bezeichnung" => "Fest"}).await.unwrap();
        let rev = domain::revisions::NewRevision { version: "1.0".into(), revision: "A".into(), ohne_tag: true, ..Default::default() };
        domain::revisions::release(&db, &a, frozen, &rev, None).await.unwrap();

        // open network server (no token, no logins): writes onto the server are refused
        let addr = serve(state(db.clone(), false, None)).await;
        let r = http(addr, "POST", &format!("/api/projects/{old}/folder"), &[], "").await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("ohne --token"), "{}", r.body);

        // without ProjektRoot: 409, no suggestion in the detail
        let addr = serve(state(db.clone(), true, None)).await;
        let d = http(addr, "GET", &format!("/api/projects/{old}"), &[], "").await.json();
        assert!(d["ordner_vorschlag"].is_null(), "{d}");
        let r = http(addr, "POST", &format!("/api/projects/{old}/folder"), &[], "").await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("ProjektRoot"), "{}", r.body);

        let mut s = (*state(db.clone(), true, None)).clone();
        s.files = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projekte"));
        let st = Arc::new(s);
        let addr = serve(st.clone()).await;
        let root = st.files.project_root.clone().unwrap();
        let post = |id: i64| async move { http(addr, "POST", &format!("/api/projects/{id}/folder"), &[], "").await };

        // the detail names the folder for the confirm dialog
        let d = http(addr, "GET", &format!("/api/projects/{old}"), &[], "").await.json();
        assert_eq!(d["ordner_vorschlag"].as_str(), Some(root.join("Altprojekt").display().to_string().as_str()), "{d}");
        let r = post(old).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(root.join("Altprojekt").is_dir());
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(root.join("Altprojekt")).unwrap().permissions()) & 0o777, 0o750);
        assert!(r.json()["handbuch"].as_str().unwrap_or_default().ends_with("Altprojekt"), "{}", r.body);
        assert!(r.json()["project"]["projekt"]["handbuch"].as_str().unwrap_or_default().ends_with("Altprojekt"), "{}", r.body);
        let d = http(addr, "GET", &format!("/api/projects/{old}"), &[], "").await.json();
        assert_eq!(d["ordner_leer"], json!(true), "{d}");
        assert!(d["ordner_vorschlag"].is_null(), "{d}");

        // now it has a folder: refused, nothing changes
        let r = post(old).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("schon einen Projektordner"), "{}", r.body);

        // a sub-project gets none
        let d = http(addr, "GET", &format!("/api/projects/{sub}"), &[], "").await.json();
        assert!(d["ordner_vorschlag"].is_null(), "{d}");
        let r = post(sub).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("Unterprojekte"), "{}", r.body);
        assert!(!root.join("Teil").exists());

        // an existing folder of that name is never taken over
        std::fs::create_dir(root.join("Belegt")).unwrap();
        std::fs::write(root.join("Belegt/fremd.txt"), "x").unwrap();
        let r = post(taken).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("schon einen Ordner „Belegt“"), "{}", r.body);
        let d = http(addr, "GET", &format!("/api/projects/{taken}"), &[], "").await.json();
        assert!(d["projekt"]["handbuch"].as_str().unwrap_or_default().is_empty(), "{d}");

        // a name another project links (here: stored, the folder itself is gone)
        std::fs::remove_dir_all(root.join("Belegt")).unwrap();
        projects::update(&db, &a, sub, crate::data! {"handbuch" => root.join("Belegt").display().to_string()}).await.unwrap();
        let r = post(taken).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("gehört schon zu Projekt „Teil“") && r.body.contains(&format!("(#{sub})")), "{}", r.body);
        assert!(!root.join("Belegt").exists());

        // in the trash: refused as the ZIP upload (404, restore first)
        let gone = projects::create(&db, &a, crate::data! {"bezeichnung" => "Weg"}).await.unwrap();
        domain::projecttrash::delete(&db, &st.files, &a, gone, false).await.unwrap();
        let r = post(gone).await;
        assert_eq!(r.status, 404, "{}", r.body);
        assert!(r.body.contains("Papierkorb"), "{}", r.body);
        assert!(!root.join("Weg").exists());

        // frozen as a revision: as the ZIP upload
        let r = post(frozen).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("eingefroren"), "{}", r.body);
        assert!(!root.join("Fest").exists());
    }

    /// Project folder as ZIP over REST: `lesen` gets 403, a write without Origin is
    /// refused (CSRF), `projekte` unpacks and links; the folder name is taken then.
    /// Writing the knowledge base over REST: refused on an open network server
    /// (generic endpoint and the editor's save); logged in it needs `teile` and
    /// the base; with the token and locally it works.
    #[tokio::test]
    async fn knowledge_write_open_network_and_rights() {
        use crate::db::RowExt;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let s = crate::domain::knowledge::append(&db, &Actor::new("KI-Test"), None, Some("Pixel-LEDs"), "Notiz", None, None, true).await.unwrap();
        let st = state(db.clone(), false, None);
        let addr = serve(st.clone()).await;
        let put = json!({"beschreibung": "neu", "base": s.base}).to_string();
        // open network operation (no token, no users): reading yes, writing no
        let r = http(addr, "GET", &format!("/api/knowledge/{}/html", s.id), &[], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        for (m, path, body) in [
            ("POST", "/api/t/wissen".to_string(), json!({"bezeichnung": "Neu"}).to_string()),
            ("PUT", format!("/api/t/wissen/{}", s.id), json!({"beschreibung": "neu"}).to_string()),
            ("DELETE", format!("/api/t/wissen/{}", s.id), String::new()),
            ("PUT", format!("/api/knowledge/{}", s.id), put.clone()),
        ] {
            let r = http(addr, m, &path, &[], &body).await;
            assert_eq!(r.status, 409, "{m} {path}: {}", r.body);
            assert!(r.body.contains("Im Netzwerk ohne --token gesperrt"), "{}", r.body);
        }
        // other generic tables stay as they were
        let r = http(addr, "POST", "/api/t/gehause", &[], &json!({"bezeichnung": "SOT-23"}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(crate::db::crud::get(&db, "wissen", s.id).await.unwrap().unwrap().text("beschreibung").unwrap().contains("Notiz"));

        // with users: `lesen` may not, `lager` (teile) may with the base
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lena", "lager").await;
        add_user(&db, "Lea", "lesen").await;
        st.auth.changed();
        let origin = format!("http://{addr}");
        let (lena, lea) = (login(addr, "Lena").await, login(addr, "Lea").await);
        let path = format!("/api/knowledge/{}", s.id);
        let r = http(addr, "PUT", &path, &[("Cookie", lea.as_str()), ("Origin", origin.as_str())], &put).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "PUT", &path, &[("Cookie", lena.as_str()), ("Origin", origin.as_str())], &json!({"beschreibung": "neu"}).to_string()).await;
        assert_eq!(r.status, 400, "base required: {}", r.body);
        let r = http(addr, "PUT", &path, &[("Cookie", lena.as_str()), ("Origin", origin.as_str())], &put).await;
        assert_eq!(r.status, 200, "{}", r.body);
        // the old base again: 409 with the editor's message
        let r = http(addr, "PUT", &path, &[("Cookie", lena.as_str()), ("Origin", origin.as_str())], &put).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("Die Seite wurde inzwischen geändert"), "{}", r.body);

        // with the token on the network
        std::fs::create_dir(dir.path().join("b")).unwrap();
        let db2 = crate::db::test_db(&dir.path().join("b")).await;
        let st2 = state(db2, false, Some("geheim"));
        let addr2 = serve(st2).await;
        let r = http(addr2, "POST", "/api/t/wissen", &[("Authorization", "Bearer geheim")], &json!({"bezeichnung": "Mit Token"}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }

    /// PUT /api/projects/{id}/revisions/{vid}: metadata of a released version of
    /// a frozen project (the project stays frozen, version and tag unchanged);
    /// invalid status, nothing to change and a foreign project are refused;
    /// writing needs the right `projekte`.
    #[tokio::test]
    async fn revision_metadata_over_rest() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let st = state(db.clone(), true, None);
        let addr = serve(st.clone()).await;
        let r = http(addr, "POST", "/api/projects", &[], &json!({"bezeichnung": "Mini"}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let id = r.json()["id"].as_i64().unwrap();
        let r = http(addr, "POST", "/api/projects", &[], &json!({"bezeichnung": "Andere"}).to_string()).await;
        let other = r.json()["id"].as_i64().unwrap();
        let r = http(addr, "POST", &format!("/api/projects/{id}/revisions"), &[], &json!({"version": "1.0", "revision": "A", "ohne_tag": true}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let vid = r.json()["version_id"].as_i64().unwrap();
        let path = format!("/api/projects/{id}/revisions/{vid}");
        let body = json!({"bezeichnung": "Serie 1", "beschreibung": "Zeile 1\nZeile 2", "status": 3, "bearbeiter": "Anna"}).to_string();
        let r = http(addr, "PUT", &path, &[], &body).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let j = r.json();
        assert_eq!((j["row"]["bezeichnung"].as_str(), j["row"]["status"].as_i64(), j["row"]["bearbeiter"].as_str()), (Some("Serie 1"), Some(3), Some("Anna")), "{j}");
        assert_eq!(j["row"]["beschreibung"], "Zeile 1\nZeile 2");
        assert_eq!((j["row"]["version"].as_str(), j["row"]["revision"].as_str(), j["tag"].as_str()), (Some("1.0"), Some("A"), Some("v1.0-A")), "{j}");
        // still frozen at that version, the overview shows the change
        let ov = http(addr, "GET", &format!("/api/projects/{id}/revisions"), &[], "").await.json();
        assert_eq!(ov["frozen"]["version_id"].as_i64(), Some(vid), "{ov}");
        assert!(ov["versions"].as_array().unwrap().iter().any(|v| v["row"]["status"] == 3 && v["row"]["bezeichnung"] == "Serie 1"), "{ov}");
        // empty editor clears it
        let r = http(addr, "PUT", &path, &[], &json!({"bearbeiter": ""}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.json()["row"]["bearbeiter"].is_null(), "{}", r.body);
        // refused: invalid status, nothing to change, empty name, foreign project
        let r = http(addr, "PUT", &path, &[], &json!({"status": 7}).to_string()).await;
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("Status 7 unbekannt"), "{}", r.body);
        let r = http(addr, "PUT", &path, &[], "{}").await;
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("Nichts zu ändern"), "{}", r.body);
        let r = http(addr, "PUT", &path, &[], &json!({"bezeichnung": "  "}).to_string()).await;
        assert_eq!(r.status, 400, "{}", r.body);
        let r = http(addr, "PUT", &format!("/api/projects/{other}/revisions/{vid}"), &[], &json!({"status": 2}).to_string()).await;
        assert_eq!(r.status, 404, "{}", r.body);
        assert!(r.body.contains("gehört nicht zu Projekt"), "{}", r.body);
        // with users: `lager` lacks the right `projekte`, `entwickler` has it
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lena", "lager").await;
        add_user(&db, "Ben", "entwickler").await;
        st.auth.changed();
        let origin = format!("http://{addr}");
        let (lena, ben) = (login(addr, "Lena").await, login(addr, "Ben").await);
        let r = http(addr, "PUT", &path, &[("Cookie", lena.as_str()), ("Origin", origin.as_str())], &json!({"status": 2}).to_string()).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "PUT", &path, &[("Cookie", ben.as_str()), ("Origin", origin.as_str())], &json!({"status": 2}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["row"]["status"], 2);
        assert_eq!(r.json()["line_frozen"]["version_id"].as_i64(), Some(vid), "{}", r.body);
        // cancelling the only (frozen) version: listed with `cancelled`, the project no longer frozen
        let r = http(addr, "PUT", &path, &[("Cookie", ben.as_str()), ("Origin", origin.as_str())], &json!({"status": 4}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.json()["line_frozen"].is_null(), "{}", r.body);
        let ov = http(addr, "GET", &format!("/api/projects/{id}/revisions"), &[("Cookie", ben.as_str())], "").await.json();
        assert!(ov["frozen"].is_null(), "{ov}");
        assert_eq!(ov["versions"][0]["cancelled"], true, "{ov}");
    }

    /// Datasheet download over REST: locked in an open network without token;
    /// with users the parts right, internal targets only with the administration
    /// right; the search needs the parts right; /api/info tells the GUI.
    #[tokio::test]
    async fn datasheet_fetch_rights_and_internal_targets() {
        use crate::domain::datasheets::tests::{part_with_variants, test_server};
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let (b, _, _) = part_with_variants(&db, "NE555").await;
        let srv = test_server().await;
        let st = state(db.clone(), false, None);
        let addr = serve(st.clone()).await;
        let body = json!({"part_id": b, "url": format!("{srv}/files/ne555.pdf")}).to_string();

        // open network operation (no token, no users): refused
        let r = http(addr, "POST", "/api/datasheets/fetch", &[], &body).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("ohne --token"), "{}", r.body);
        let r = http(addr, "GET", "/api/info", &[], "").await;
        assert_eq!(r.json()["fetch_enabled"].as_bool(), Some(false));

        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lena", "lager").await;
        add_user(&db, "Lea", "lesen").await;
        st.auth.changed();
        let origin = format!("http://{addr}");
        let (anna, lena, lea) = (login(addr, "Anna").await, login(addr, "Lena").await, login(addr, "Lea").await);
        // parts right but no administration right: the test server on 127.0.0.1 is internal
        let r = http(addr, "POST", "/api/datasheets/fetch", &[("Cookie", lena.as_str()), ("Origin", origin.as_str())], &body).await;
        assert_eq!(r.status, 403, "{}", r.body);
        assert!(r.body.contains("Adressen im internen Netz darf nur die Verwaltung abrufen"), "{}", r.body);
        let r = http(addr, "GET", "/api/info", &[("Cookie", lena.as_str())], "").await;
        assert_eq!(r.json()["fetch_enabled"].as_bool(), Some(true));
        // no parts right at all
        let r = http(addr, "POST", "/api/datasheets/fetch", &[("Cookie", lea.as_str()), ("Origin", origin.as_str())], &body).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "GET", "/api/datasheets/search?q=NE555", &[("Cookie", lea.as_str())], "").await;
        assert_eq!(r.status, 403, "{}", r.body);
        let r = http(addr, "GET", "/api/info", &[("Cookie", lea.as_str())], "").await;
        assert_eq!(r.json()["fetch_enabled"].as_bool(), Some(false));
        // parts right: may search (no search engine set up here)
        let r = http(addr, "GET", "/api/datasheets/search?q=NE555", &[("Cookie", lena.as_str())], "").await;
        assert!(r.body.contains("Keine Suchmaschine eingerichtet"), "{}", r.body);
        // the administrator may fetch from the internal network
        let r = http(addr, "POST", "/api/datasheets/fetch", &[("Cookie", anna.as_str()), ("Origin", origin.as_str())], &body).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let v = r.json();
        assert_eq!((v["art"].as_str(), v["url"].as_str()), (Some("datei"), Some(format!("{srv}/files/ne555.pdf").as_str())));
        // the same address as link: already there (the downloaded file keeps it as source)
        let link = json!({"part_id": b, "url": format!("{srv}/files/ne555.pdf")}).to_string();
        let r = http(addr, "POST", "/api/datasheets/link", &[("Cookie", anna.as_str()), ("Origin", origin.as_str())], &link).await;
        assert_eq!(r.status, 409, "{}", r.body);
    }

    /// Datasheet upload as the GUI sends it (raw file body with its own type, owner and
    /// name in the query): stored in the table, listed in the part detail
    /// (`datenblaetter`, what the header and the tab show) and served back unchanged.
    #[tokio::test]
    async fn datasheet_upload_round_trip() {
        use crate::domain::datasheets::tests::{part_with_variants, PDF};
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let (b, v1, _) = part_with_variants(&db, "NE555").await;
        let addr = serve(state(db.clone(), false, None)).await;
        let post = |path: String| async move {
            let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
            let head = format!(
                "POST {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nContent-Type: application/pdf\r\nContent-Length: {}\r\n\r\n",
                PDF.len()
            );
            tcp.write_all(head.as_bytes()).await.unwrap();
            tcp.write_all(PDF).await.unwrap();
            let mut buf = Vec::new();
            tcp.read_to_end(&mut buf).await.unwrap();
            let text = String::from_utf8_lossy(&buf).to_string();
            let status: u16 = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
            (status, text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
        };

        let (status, body) = post(format!("/api/datasheets/file?part_id={b}&name=NE555%20Datenblatt.pdf")).await;
        assert_eq!(status, 200, "{body}");
        let row: J = serde_json::from_str(&body).unwrap();
        assert_eq!((row["art"].as_str(), row["dateiname"].as_str()), (Some("datei"), Some("NE555 Datenblatt.pdf")));
        // the same file again for the part: refused, nothing doubled
        let (status, body) = post(format!("/api/datasheets/file?part_id={b}&name=x.pdf")).await;
        assert_eq!(status, 409, "{body}");
        // for a variant it may be stored once more
        let (status, body) = post(format!("/api/datasheets/file?variant_id={v1}&name=dip.pdf")).await;
        assert_eq!(status, 200, "{body}");

        let r = http(addr, "GET", &format!("/api/parts/{b}"), &[], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        let sheets = r.json()["datenblaetter"].as_array().cloned().unwrap_or_default();
        assert_eq!(sheets.len(), 2, "{}", r.body);
        assert!(sheets[0]["variante_id"].is_null() && sheets[1]["variante_id"].as_i64() == Some(v1), "{}", r.body);

        let id = row["id"].as_i64().unwrap();
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        tcp.write_all(format!("GET /api/datasheets/{id}/file HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        tcp.read_to_end(&mut buf).await.unwrap();
        assert!(buf.starts_with(b"HTTP/1.1 200"), "{}", String::from_utf8_lossy(&buf));
        assert!(buf.ends_with(PDF), "{}", String::from_utf8_lossy(&buf));
    }

    /// Text of a stored datasheet: login required (reading is enough, like the
    /// download), the read-only `?token=` key is not taken; pages and query.
    #[tokio::test]
    async fn datasheet_text_rights_and_pages() {
        use crate::domain::datasheets::{add_file, add_link, tests::part_with_variants, Owner};
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let (b, _, _) = part_with_variants(&db, "TPS560200").await;
        let a = Actor::new("t");
        let pdf = crate::domain::datasheet_text::tests::datasheet_pdf();
        let id = add_file(&db, &a, Owner::Part(b), "tps560200.pdf", pdf, None).await.unwrap();
        let link = add_link(&db, &a, Owner::Part(b), "https://example.com/tps.pdf", None, None).await.unwrap();
        let st = state(db.clone(), false, Some("api-token"));
        let addr = serve(st.clone()).await;
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lea", "lesen").await;
        st.auth.changed();
        let path = format!("/api/datasheets/{id}/text");

        let r = http(addr, "GET", &path, &[], "").await;
        assert_eq!(r.status, 401, "{}", r.body);
        // the read key opens the file for links and pictures, not the text
        let r = http(addr, "GET", &format!("/api/datasheets/{id}/file?token=lesekey"), &[], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        let r = http(addr, "GET", &format!("{path}?token=lesekey"), &[], "").await;
        assert_eq!(r.status, 401, "{}", r.body);

        // reading right only: allowed
        let lea = login(addr, "Lea").await;
        let r = http(addr, "GET", &format!("{path}?pages=2-3"), &[("Cookie", lea.as_str())], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        let v = r.json();
        assert_eq!((v["total_pages"].as_i64(), v["returned_pages"].as_str()), (Some(4), Some("2-3")));
        assert!(v["pages"][0]["text"].as_str().unwrap().contains("Absolute Maximum Ratings"), "{v}");
        let r = http(addr, "GET", &format!("{path}?query=Pin%202"), &[("Authorization", "Bearer api-token")], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["matches"][0]["page"], 3, "{}", r.body);
        // a page that does not exist, a link, an unknown id
        let r = http(addr, "GET", &format!("{path}?pages=9"), &[("Cookie", lea.as_str())], "").await;
        assert_eq!(r.status, 400, "{}", r.body);
        let r = http(addr, "GET", &format!("/api/datasheets/{link}/text"), &[("Cookie", lea.as_str())], "").await;
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("Verweis"), "{}", r.body);
        let r = http(addr, "GET", "/api/datasheets/999999/text", &[("Cookie", lea.as_str())], "").await;
        assert_eq!(r.status, 404, "{}", r.body);
    }

    #[tokio::test]
    async fn project_folder_zip_rights_and_round_trip() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let docs = dir.path().join("docs");
        std::fs::create_dir(&docs).unwrap();
        let mut s = (*state(db.clone(), false, None)).clone();
        s.files = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projekte"));
        let st = Arc::new(s);
        let addr = serve(st.clone()).await;
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lea", "lesen").await;
        st.auth.changed();
        let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Netzteil 5V"}).await.unwrap();
        let mut zw = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zw.start_file("Netzteil/Netzteil.kicad_pro", zip::write::SimpleFileOptions::default()).unwrap();
        zw.write_all(b"{}").unwrap();
        let z = zw.finish().unwrap().into_inner();
        let origin = format!("http://{addr}");
        let path = format!("/api/projects/{id}/folder-zip");

        let lea = login(addr, "Lea").await;
        let r = post_multipart(addr, &path, &[("Cookie", lea.as_str()), ("Origin", origin.as_str())], &z, &[]).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let anna = login(addr, "Anna").await;
        let r = post_multipart(addr, &path, &[("Cookie", anna.as_str())], &z, &[]).await;
        assert_eq!(r.status, 403, "no Origin: {}", r.body);
        assert!(!docs.join("projekte/Netzteil 5V").exists());
        let h = [("Cookie", anna.as_str()), ("Origin", origin.as_str())];
        let r = post_multipart(addr, &path, &h, &z, &[]).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let v = r.json();
        assert_eq!(v["extracted"]["files"], 1);
        assert!(docs.join("projekte/Netzteil 5V/Netzteil.kicad_pro").is_file());
        assert_eq!(v["project"]["projekt"]["handbuch"], v["handbuch"]);
        // the same name again: 409; a project with a folder needs replace_link
        let other = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Netzteil 5V"}).await.unwrap();
        let r = post_multipart(addr, &format!("/api/projects/{other}/folder-zip"), &h, &z, &[]).await;
        assert_eq!(r.status, 409, "{}", r.body);
        let r = post_multipart(addr, &path, &h, &z, &[("name", "Netzteil 5V Rev B")]).await;
        assert_eq!(r.status, 409, "{}", r.body);
        let r = post_multipart(addr, &path, &h, &z, &[("name", "Netzteil 5V Rev B"), ("replace_link", "true")]).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(docs.join("projekte/Netzteil 5V Rev B/Netzteil.kicad_pro").is_file());
        // two files in one upload: 400
        let r = post_multipart(addr, &format!("/api/projects/{other}/folder-zip"), &h, &z, &[("file", "erste"), ("name", "Zwei Dateien")]).await;
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("Mehr als eine Datei"), "{}", r.body);
        assert!(!docs.join("projekte/Zwei Dateien").exists());
        // the GUI learns whether to offer it
        let r = http(addr, "GET", "/api/info", &[("Cookie", anna.as_str())], "").await;
        assert_eq!((r.json()["project_zip_enabled"].as_bool(), r.json()["project_zip_configured"].as_bool()), (Some(true), Some(true)));
        let r = http(addr, "GET", "/api/info", &[("Cookie", lea.as_str())], "").await;
        assert_eq!(r.json()["project_zip_enabled"].as_bool(), Some(false));
        // no temp files left in the project root
        let left: Vec<String> = std::fs::read_dir(docs.join("projekte")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert!(left.iter().all(|n| !n.starts_with('.')), "{left:?}");
    }

    #[test]
    fn settings_behind_proxy_only_ai_and_shops() {
        let save = |sec: &str| crate::settings::Save {
            fingerprint: String::new(),
            changes: vec![crate::settings::Change { section: sec.into(), key: "X".into(), value: Some("y".into()) }],
            renames: vec![],
        };
        for ok in ["KI", "KI Eliezer", "ki  lokal", "Mouser", "LCSC"] {
            assert!(settings_proxy_allowed("elager", &save(ok)), "{ok}");
        }
        for no in ["Server", "Dateien", "EleLa", "KI-Schnittstelle", "Etiketten"] {
            assert!(!settings_proxy_allowed("elager", &save(no)), "{no}");
        }
        assert!(!settings_proxy_allowed("elela", &save("KI")), "EleLa.ini never");
        // the place of the chat history file stays root's; its retention may be set
        let key = |k: &str| crate::settings::Save { fingerprint: String::new(), changes: vec![crate::settings::Change { section: "KI".into(), key: k.into(), value: Some("/var/lib/elager/docs/x.sqlite".into()) }], renames: vec![] };
        assert!(!settings_proxy_allowed("elager", &key("ChatDatei")));
        assert!(!settings_proxy_allowed("elager", &key(" chatdatei")));
        assert!(settings_proxy_allowed("elager", &key("ChatTage")));
    }

    /// `einstellungen` without `benutzer`: a printer set up can be edited (the form sends
    /// the whole row) and asked for its status; a new address or a free probe needs `benutzer`.
    #[tokio::test]
    async fn settings_right_keeps_printers_but_no_free_addresses() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let st = state(db.clone(), false, None);
        let addr = serve(st.clone()).await;
        add_user(&db, "Anna", "admin").await;
        crate::auth::create_role(&db, &Actor::new("t"), &crate::auth::RoleInput { name: Some("einsteller".into()), rechte: Some(vec!["einstellungen".into()]), info: None }).await.unwrap();
        add_user(&db, "Erik", "einsteller").await;
        st.auth.changed();
        let id = misc::generic_save(&db, &Actor::new("t"), "elager_drucker", None, data_from_json(&json!({"bezeichnung": "QL", "serie": "QL", "anschluss": "netz", "adresse": "127.0.0.1:9"})).unwrap()).await.unwrap();
        let erik = login(addr, "Erik").await;
        let origin = format!("http://{addr}");
        let h: Vec<(&str, &str)> = vec![("Cookie", erik.as_str()), ("Origin", origin.as_str())];
        let row = json!({"bezeichnung": "QL neu", "serie": "QL", "anschluss": "netz", "adresse": "127.0.0.1:9"});
        let r = http(addr, "PUT", &format!("/api/t/elager_drucker/{id}"), &h, &row.to_string()).await;
        assert_eq!(r.status, 200, "same address sent along: {}", r.body);
        let r = http(addr, "PUT", &format!("/api/t/elager_drucker/{id}"), &h, &json!({"adresse": "10.0.0.1:9100"}).to_string()).await;
        assert_eq!(r.status, 403, "a new address: {}", r.body);
        let r = http(addr, "POST", "/api/t/elager_drucker", &h, &json!({"bezeichnung": "X", "serie": "QL", "anschluss": "netz", "adresse": "10.0.0.2"}).to_string()).await;
        assert_eq!(r.status, 403, "a new printer with an address: {}", r.body);
        let r = http(addr, "POST", "/api/printers/status", &h, &json!({"anschluss": "netz", "adresse": "127.0.0.1:9"}).to_string()).await;
        assert!(r.status != 403 && r.status != 401, "status of a printer set up: {} {}", r.status, r.body);
        let r = http(addr, "POST", "/api/printers/status", &h, &json!({"anschluss": "netz", "adresse": "10.9.9.9:9100"}).to_string()).await;
        assert_eq!(r.status, 403, "a free address: {}", r.body);
        for p in ["/api/ai/test", "/api/ai/models"] {
            assert_eq!(http(addr, "POST", p, &h, "{}").await.status, 403, "{p}");
        }
    }

    /// Behind a proxy without a token: login, rights per role, CSRF, logout;
    /// the hash never goes out; the cookie does not open /mcp.
    #[tokio::test]
    async fn login_roles_and_cookie_rules() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let st = state(db.clone(), false, None);
        let addr = serve(st.clone()).await;
        // no users yet: open as before
        assert_eq!(http(addr, "GET", "/api/overview", &[], "").await.status, 200);
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lea", "lesen").await;
        add_user(&db, "Lars", "lager").await;
        st.auth.changed();

        // now the login is needed, and the answer says so
        let r = http(addr, "GET", "/api/overview", &[], "").await;
        assert_eq!(r.status, 401, "{}", r.body);
        assert_eq!(r.json()["login"], true);
        let me = http(addr, "GET", "/api/me", &[], "").await.json();
        assert_eq!((me["authenticated"].as_bool(), me["login"].as_bool()), (Some(false), Some(true)), "{me}");

        // wrong password and unknown user: the same message
        let wrong = http(addr, "POST", "/api/login", &[], r#"{"name":"Anna","password":"falsch123"}"#).await;
        let unknown = http(addr, "POST", "/api/login", &[], r#"{"name":"Otto","password":"geheim123"}"#).await;
        assert_eq!((wrong.status, unknown.status), (401, 401));
        assert_eq!(wrong.json()["error"], unknown.json()["error"]);

        // login: cookie with the right flags (Secure behind the proxy), no hash in the answer
        let r = http(addr, "POST", "/api/login", &[], r#"{"name":"lea","password":"geheim123"}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let set = r.cookie().unwrap();
        for flag in ["HttpOnly", "SameSite=Strict", "Path=/", "Secure"] {
            assert!(set.contains(flag), "{set}");
        }
        assert!(!r.body.contains("argon2"), "{}", r.body);
        assert_eq!(r.json()["user"]["name"], "Lea");
        let lea = set.split(';').next().unwrap().to_string();
        let origin = format!("http://{addr}");
        let lea_hdr: Vec<(&str, &str)> = vec![("Cookie", lea.as_str()), ("Origin", origin.as_str())];
        assert_eq!(http(addr, "GET", "/api/overview", &lea_hdr, "").await.status, 200);
        // reserved quantities are for every reader (ABs and customers only with the right, see sees_sales)
        let r = http(addr, "GET", "/api/stock/reservations?variant_id=1", &lea_hdr, "").await;
        assert_eq!((r.status, r.body.as_str()), (200, "null"));
        for (m, p) in [("POST", "/api/stock/book"), ("PUT", "/api/parts/1"), ("POST", "/api/orders"), ("POST", "/api/printers/print"), ("PUT", "/api/settings/elager")] {
            let r = http(addr, m, p, &lea_hdr, "{}").await;
            assert_eq!(r.status, 403, "{m} {p}: {}", r.body);
            assert!(r.json()["error"].as_str().unwrap().contains("Keine Berechtigung"), "{}", r.body);
        }
        let me = http(addr, "GET", "/api/me", &lea_hdr, "").await.json();
        assert_eq!((me["via"].as_str(), me["user"]["name"].as_str()), (Some("session"), Some("Lea")), "{me}");
        assert_eq!(me["rechte"], json!([]));

        // lager: books, but no server tools, no settings, no users
        let lars = login(addr, "Lars").await;
        let lars_hdr: Vec<(&str, &str)> = vec![("Cookie", lars.as_str()), ("Origin", origin.as_str())];
        let r = http(addr, "POST", "/api/stock/book", &lars_hdr, "{}").await;
        assert!(r.status != 401 && r.status != 403, "{} {}", r.status, r.body);
        for (m, p) in [("GET", "/api/settings"), ("POST", "/api/settings/test-db"), ("GET", "/api/users"), ("POST", "/api/ai/test"), ("POST", "/api/t/elager_drucker")] {
            let r = http(addr, m, p, &lars_hdr, "{}").await;
            assert_eq!(r.status, 403, "{m} {p}: {}", r.body);
        }
        // server tools checked in the handler too (fs: needs teile, projekte or einstellungen:
        // lager has teile, but only inside the shared folders, and there are none here)
        assert_eq!(http(addr, "GET", "/api/fs", &lars_hdr, "").await.status, 403);
        assert_eq!(http(addr, "GET", "/api/fs?path=/", &lars_hdr, "").await.status, 403);

        // CSRF: a cookie POST without Origin, or from a foreign page, is refused
        let r = http(addr, "POST", "/api/stock/book", &[("Cookie", lars.as_str())], "{}").await;
        assert_eq!(r.status, 403, "{}", r.body);
        assert!(r.body.contains("Origin"), "{}", r.body);
        let r = http(addr, "POST", "/api/stock/book", &[("Cookie", lars.as_str()), ("Origin", "http://evil.example")], "{}").await;
        assert_eq!(r.status, 403);

        // the cookie never opens /mcp
        let rpc = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        assert_eq!(http(addr, "POST", "/mcp", &[("Cookie", lars.as_str())], rpc).await.status, 401);
        assert_eq!(http(addr, "POST", "/mcp", &[], rpc).await.status, 401);

        // admin: users without hash, a new one, password reset
        let anna = login(addr, "Anna").await;
        let anna_hdr: Vec<(&str, &str)> = vec![("Cookie", anna.as_str()), ("Origin", origin.as_str())];
        let r = http(addr, "GET", "/api/users", &anna_hdr, "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.body.contains("Lars") && !r.body.contains("argon2") && !r.body.to_lowercase().contains("passwort"), "{}", r.body);
        let r = http(addr, "POST", "/api/users", &anna_hdr, r#"{"name":"Erik","password":"erik12345","rolle":"entwickler"}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(!r.body.contains("argon2"));
        let erik = r.json()["id"].as_i64().unwrap();
        let r = http(addr, "GET", "/api/roles", &anna_hdr, "").await;
        assert!(r.status == 200 && r.body.contains("buchhaltung"), "{}", r.body);
        // disabling Lars ends his session at once
        let lars_id = crate::auth::list_users(&db).await.unwrap().into_iter().find(|u| u.name == "Lars").unwrap().id;
        let r = http(addr, "PUT", &format!("/api/users/{lars_id}"), &anna_hdr, r#"{"aktiv":false}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(http(addr, "GET", "/api/overview", &lars_hdr, "").await.status, 401);
        let r = http(addr, "POST", &format!("/api/users/{erik}/password"), &anna_hdr, r#"{"password":"kurz"}"#).await;
        assert_eq!(r.status, 400, "{}", r.body);

        // the own password: the old one is checked, other sessions end, this browser stays in
        let r = http(addr, "POST", "/api/login", &[], r#"{"name":"Erik","password":"erik12345"}"#).await;
        let erik_old = r.cookie().unwrap().split(';').next().unwrap().to_string();
        let erik_hdr: Vec<(&str, &str)> = vec![("Cookie", erik_old.as_str()), ("Origin", origin.as_str())];
        let r = http(addr, "POST", "/api/me/password", &erik_hdr, r#"{"old":"falsch123","new":"neu123456"}"#).await;
        assert_eq!(r.status, 400, "{}", r.body);
        let r = http(addr, "POST", "/api/me/password", &erik_hdr, r#"{"old":"erik12345","new":"neu123456"}"#).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let erik_new = r.cookie().unwrap().split(';').next().unwrap().to_string();
        assert_eq!(http(addr, "GET", "/api/overview", &erik_hdr, "").await.status, 401);
        assert_eq!(http(addr, "GET", "/api/overview", &[("Cookie", erik_new.as_str())], "").await.status, 200);

        // logout: the cookie is cleared and the session is gone
        let r = http(addr, "POST", "/api/logout", &anna_hdr, "").await;
        assert!(r.cookie().unwrap().contains("Max-Age=0"));
        assert_eq!(http(addr, "GET", "/api/overview", &anna_hdr, "").await.status, 401);
    }

    /// The next text message of a WebSocket (pings skipped), within 5 s.
    async fn ws_text<S>(ws: &mut S) -> J
    where
        S: futures_util::Stream<Item = Result<tokio_tungstenite::tungstenite::Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        use futures_util::StreamExt;
        loop {
            let m = tokio::time::timeout(std::time::Duration::from_secs(5), ws.next()).await.expect("a message in time").expect("socket open").unwrap();
            if let tokio_tungstenite::tungstenite::Message::Text(t) = m {
                return serde_json::from_str(&t).unwrap();
            }
        }
    }

    /// Passive tabs (live refresh, no remote control) on a network server: without
    /// token only with a login; each hears only what its rights let it read; after the
    /// logout it hears nothing more. With a token, a tab without login needs it.
    #[tokio::test]
    async fn passive_tabs_hear_changes_by_their_rights() {
        use futures_util::SinkExt;
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let st = state(db.clone(), false, None);
        let addr = serve(st.clone()).await;
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lars", "lager").await;
        let origin = format!("http://{addr}");
        let req = |addr: std::net::SocketAddr, cookie: Option<&str>| {
            let mut r = format!("ws://{addr}/api/ui/ws").into_client_request().unwrap();
            r.headers_mut().insert("Origin", format!("http://{addr}").parse().unwrap());
            if let Some(c) = cookie {
                r.headers_mut().insert("Cookie", c.parse().unwrap());
            }
            r
        };
        let hello = |token: &str| Message::text(json!({"type": "hello", "passive": true, "token": token}).to_string());
        // no login, no token: refused
        let (mut nobody, _) = tokio_tungstenite::connect_async(req(addr, None)).await.unwrap();
        nobody.send(hello("")).await.unwrap();
        assert_eq!(ws_text(&mut nobody).await["code"], "network");
        // logged in: welcome as passive tab
        let anna = login(addr, "Anna").await;
        let lars = login(addr, "Lars").await;
        let (mut a, _) = tokio_tungstenite::connect_async(req(addr, Some(&anna))).await.unwrap();
        a.send(hello("")).await.unwrap();
        assert_eq!(ws_text(&mut a).await, json!({"type": "welcome", "client_id": null, "passive": true}));
        let (mut l, _) = tokio_tungstenite::connect_async(req(addr, Some(&lars))).await.unwrap();
        l.send(hello("")).await.unwrap();
        assert_eq!(ws_text(&mut l).await["passive"], true);
        // a box and an order change: the admin hears both, the store keeper (no `bestellungen`) only the box
        let mut tx = db.begin("t").await.unwrap();
        let k = crate::db::crud::insert(&mut tx, "kiste", &crate::data! {"bezeichnung" => "ESP Module"}).await.unwrap();
        tx.execute("DELETE FROM bestellen WHERE ID = -1", &[]).await.unwrap();
        tx.commit().await.unwrap();
        let m = ws_text(&mut a).await;
        let kinds: Vec<&str> = m["changes"].as_array().unwrap().iter().map(|c| c["kind"].as_str().unwrap()).collect();
        assert!(kinds.contains(&"box") && kinds.contains(&"order"), "{m}");
        let m = ws_text(&mut l).await;
        assert_eq!(m["changes"], json!([{"kind": "box", "table": "kiste", "id": k}]), "{m}");
        // an order change alone: nothing at all for the store keeper
        let mut tx = db.begin("t").await.unwrap();
        tx.execute("DELETE FROM bestellen WHERE ID = -2", &[]).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(ws_text(&mut a).await["changes"][0]["kind"], "order");
        // logout: the next change closes the store keeper's tab instead of reaching it
        let r = http(addr, "POST", "/api/logout", &[("Cookie", lars.as_str()), ("Origin", origin.as_str())], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        let mut tx = db.begin("t").await.unwrap();
        crate::db::crud::update(&mut tx, "kiste", k, &crate::data! {"bezeichnung" => "ESP"}).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(ws_text(&mut l).await["code"], "session");
        assert_eq!(ws_text(&mut a).await["changes"][0]["kind"], "box", "the other session goes on");

        // with a token: a tab without login needs it
        let dir2 = tempfile::tempdir().unwrap();
        let st2 = state(crate::db::test_db(dir2.path()).await, false, Some("geheim"));
        let addr2 = serve(st2).await;
        let (mut t, _) = tokio_tungstenite::connect_async(req(addr2, None)).await.unwrap();
        t.send(hello("falsch")).await.unwrap();
        assert_eq!(ws_text(&mut t).await["code"], "token");
        let (mut t, _) = tokio_tungstenite::connect_async(req(addr2, None)).await.unwrap();
        t.send(hello("geheim")).await.unwrap();
        assert_eq!(ws_text(&mut t).await["passive"], true);
    }

    /// The chat history over REST: user B neither lists, reads, saves nor deletes
    /// A's conversation (404, as if it did not exist); a stale save is refused (409);
    /// a card without id does not run.
    #[tokio::test]
    async fn chat_history_is_per_user_over_rest() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let ini = dir.path().join("elager.ini");
        std::fs::write(&ini, "[KI]\nChatDatei=chat/chat.sqlite\n").unwrap();
        let st = state(db.clone(), false, None);
        let st = Arc::new(AppState { elager_ini: ini, ..Arc::try_unwrap(st).ok().unwrap() });
        let addr = serve(st).await;
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lars", "lager").await;
        let origin = format!("http://{addr}");
        let (anna, lars) = (login(addr, "Anna").await, login(addr, "Lars").await);
        let ah: Vec<(&str, &str)> = vec![("Cookie", anna.as_str()), ("Origin", origin.as_str())];
        let lh: Vec<(&str, &str)> = vec![("Cookie", lars.as_str()), ("Origin", origin.as_str())];
        let r = http(addr, "POST", "/api/ai/conversations", &ah, "{}").await;
        assert_eq!(r.status, 200, "{}", r.body);
        let (id, v0) = (r.json()["id"].as_i64().unwrap(), r.json()["updated"].as_i64().unwrap());
        let path = format!("/api/ai/conversations/{id}");
        let body = json!({"messages": [{"role": "user", "content": "Geheimes Projekt"}], "updated": v0}).to_string();
        let r = http(addr, "PUT", &path, &ah, &body).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let v1 = r.json()["updated"].as_i64().unwrap();
        // Lars: not there for him
        for (m, b) in [("GET", ""), ("PUT", body.as_str()), ("DELETE", "")] {
            let r = http(addr, m, &path, &lh, b).await;
            assert_eq!(r.status, 404, "{m}: {}", r.body);
        }
        let r = http(addr, "GET", "/api/ai/conversations", &lh, "").await;
        assert!(r.status == 200 && !r.body.contains("Geheimes"), "{}", r.body);
        // Anna's other tab saves with the old version: refused, with the current one
        let r = http(addr, "PUT", &path, &ah, &body).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert_eq!((r.json()["code"].as_str(), r.json()["updated"].as_i64()), (Some("conversation_changed"), Some(v1)));
        let r = http(addr, "GET", &path, &ah, "").await;
        assert!(r.status == 200 && r.body.contains("Geheimes"), "{}", r.body);
        // a card without its id is not run
        let r = http(addr, "POST", "/api/ai/transfer", &ah, r#"{"card":{"from_place_id":1,"box_id":1,"quantity":1}}"#).await;
        assert_eq!(r.status, 400, "{}", r.body);
        assert!(r.body.contains("Kennung"), "{}", r.body);
    }

    /// After the review: `einstellungen` is no admin, fs stays in the shared
    /// folders, the read key only for the token, 404 for a missing user.
    #[tokio::test]
    async fn review_rights() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(root.join("projekte")).unwrap();
        let mut s = Arc::try_unwrap(state(db.clone(), false, Some("geheim"))).ok().unwrap();
        s.files.roots = vec![root.clone()];
        let st = Arc::new(s);
        let addr = serve(st.clone()).await;
        add_user(&db, "Anna", "admin").await;
        crate::auth::create_role(&db, &Actor::new("t"), &crate::auth::RoleInput { name: Some("Werkstatt".into()), rechte: Some(vec!["einstellungen".into()]), info: None }).await.unwrap();
        add_user(&db, "Wera", "Werkstatt").await;
        add_user(&db, "Lars", "lager").await;
        st.auth.changed();
        let origin = format!("http://{addr}");
        let hdr = |c: &str| vec![("Cookie".to_string(), c.to_string()), ("Origin".to_string(), origin.clone())];
        let wera = login(addr, "Wera").await;
        let wera_h = hdr(&wera);
        let wera_hdr: Vec<(&str, &str)> = wera_h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

        // settings: shop keys yes, server/DB/files/AI and EleLa.ini only with `benutzer`
        let save = |section: &str| json!({"fingerprint": "", "changes": [{"section": section, "key": "X", "value": "1"}]}).to_string();
        for section in ["Server", "Dateien", "EleLa", "KI Eliezer"] {
            let r = http(addr, "PUT", "/api/settings/elager", &wera_hdr, &save(section)).await;
            assert_eq!(r.status, 403, "{section}: {}", r.body);
        }
        assert_eq!(http(addr, "PUT", "/api/settings/elela", &wera_hdr, &save("Programm")).await.status, 403);
        assert_ne!(http(addr, "PUT", "/api/settings/elager", &wera_hdr, &save("Mouser")).await.status, 403);
        assert_eq!(http(addr, "POST", "/api/settings/test-db", &wera_hdr, "{}").await.status, 403);
        // with `einstellungen` the whole file system, as the folder chooser of the settings needs it
        assert_eq!(http(addr, "GET", "/api/fs?path=/", &wera_hdr, "").await.status, 200);

        // teile without einstellungen: inside the shared folders only
        let lars = login(addr, "Lars").await;
        let lars_h = hdr(&lars);
        let lars_hdr: Vec<(&str, &str)> = lars_h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(http(addr, "GET", "/api/fs", &lars_hdr, "").await.status, 200);
        let inside = format!("/api/fs?path={}", root.join("projekte").display());
        assert_eq!(http(addr, "GET", &inside, &lars_hdr, "").await.status, 200);
        let up = format!("/api/fs?path={}/projekte/../..", root.display());
        assert_eq!(http(addr, "GET", &up, &lars_hdr, "").await.status, 403);
        assert_eq!(http(addr, "GET", "/api/fs?path=/etc", &lars_hdr, "").await.status, 403);

        // the read key: for the token, not for a session
        let r = http(addr, "GET", "/api/info", &[("Authorization", "Bearer geheim")], "").await;
        assert_eq!(r.json()["read_token"], "lesekey", "{}", r.body);
        let r = http(addr, "GET", "/api/info", &lars_hdr, "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.json()["read_token"].is_null(), "{}", r.body);

        // password of a user that does not exist: 404
        let anna = login(addr, "Anna").await;
        let anna_h = hdr(&anna);
        let anna_hdr: Vec<(&str, &str)> = anna_h.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let r = http(addr, "POST", "/api/users/9999/password", &anna_hdr, r#"{"password":"neu123456"}"#).await;
        assert_eq!(r.status, 404, "{}", r.body);
    }

    /// With a token: the token works as before (also next to users), and the
    /// cookie is no way around it for /mcp.
    #[tokio::test]
    async fn token_path_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        add_user(&db, "Anna", "admin").await;
        let st = state(db, true, Some("geheim"));
        let addr = serve(st).await;
        let bearer = ("Authorization", "Bearer geheim");
        assert_eq!(http(addr, "GET", "/api/overview", &[], "").await.status, 401);
        assert_eq!(http(addr, "GET", "/api/overview", &[bearer], "").await.status, 200);
        assert_eq!(http(addr, "GET", "/api/settings", &[bearer], "").await.status, 200);
        let rpc = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        assert_eq!(http(addr, "POST", "/mcp", &[bearer], rpc).await.status, 200);
        let anna = login(addr, "Anna").await;
        assert_eq!(http(addr, "GET", "/api/overview", &[("Cookie", anna.as_str())], "").await.status, 200);
        assert_eq!(http(addr, "POST", "/mcp", &[("Cookie", anna.as_str())], rpc).await.status, 401);
        // the read key still opens pictures only
        assert_eq!(http(addr, "GET", "/api/overview?token=lesekey", &[], "").await.status, 401);
    }

    /// The logged-in user acts; the header X-ElageR-User is ignored then.
    #[tokio::test]
    async fn session_user_wins_over_header() {
        let dir = tempfile::tempdir().unwrap();
        let st = state(crate::db::test_db(dir.path()).await, false, None);
        let (mut parts, _) = axum::http::Request::builder().header("x-elager-user", "Mallory").body(()).unwrap().into_parts();
        let User(a) = User::from_request_parts(&mut parts, &st).await.unwrap_or_else(|_| panic!());
        assert_eq!(a.user, "Mallory");
        parts.extensions.insert(Access::Session(crate::auth::SessionUser { id: 1, name: "Anna".into(), rolle: None, rechte: vec![], client: None }));
        let User(a) = User::from_request_parts(&mut parts, &st).await.unwrap_or_else(|_| panic!());
        assert_eq!(a.user, "Anna");
    }

    /// The Claude costs: the split per user only with `einstellungen` (or without a
    /// login); the Admin API key never in an answer.
    #[tokio::test]
    async fn claude_costs_split_per_user_and_no_admin_key() {
        use crate::auth::{Right, SessionUser};
        let session = |rechte: Vec<Right>| Access::Session(SessionUser { id: 1, name: "Anna".into(), rolle: None, rechte, client: None });
        assert!(!sees_all_costs(&session(vec![Right::Bestand])));
        assert!(sees_all_costs(&session(vec![Right::Einstellungen])));
        assert!(sees_all_costs(&Access::Local) && sees_all_costs(&Access::Token));
        // the organization's figures need `einstellungen`, the own count only a login
        assert_eq!(route_right(&axum::http::Method::GET, "/ai/costs/org"), Some(Right::Einstellungen));
        assert_eq!(route_right(&axum::http::Method::GET, "/ai/costs"), None);
        let dir = tempfile::tempdir().unwrap();
        let ini = dir.path().join("ElageR.ini");
        std::fs::write(&ini, format!("[KI]\nAdminKey=sk-ant-admin-geheim\nMonatslimit=10\nChatDatei={}\n[KI Claude]\nTyp=Anthropic\nUrl=http://127.0.0.1:9\nApiKey=sk-ant-api-geheim\nModell1=claude-opus-5-5\n", dir.path().join("chat.sqlite").display())).unwrap();
        let mut st = state(crate::db::test_db(dir.path()).await, false, None);
        Arc::get_mut(&mut st).unwrap().elager_ini = ini;
        let Json(s) = ai_costs(State(st.clone()), session(vec![])).await.unwrap_or_else(|_| panic!());
        let shown = serde_json::to_value(&s).unwrap();
        assert_eq!(shown["configured"], true);
        assert_eq!(shown["admin_key"], true);
        assert_eq!(shown["limit"], 10.0);
        assert!(shown["by_user"].is_null(), "{shown}");
        assert!(!shown.to_string().contains("geheim"), "{shown}");
        let Json(s) = ai_costs(State(st.clone()), session(vec![Right::Einstellungen])).await.unwrap_or_else(|_| panic!());
        assert!(s.by_user.is_some());
    }

    /// Every write route of the router has an explicit right (or is read-only
    /// on purpose); an unknown write route needs `einstellungen`.
    #[test]
    fn every_write_route_is_mapped() {
        use axum::http::Method;
        let src = include_str!("api.rs");
        let start = src.find("pub fn router(").unwrap();
        let end = start + src[start..].find("\n}\n").unwrap();
        let mut n = 0;
        // a route's path and methods may span lines: join the router body first
        let body = src[start..end].replace('\n', " ");
        for chunk in body.split(".route(").skip(1) {
            let Some(path) = chunk.split('"').nth(1) else { continue };
            let Some(rel) = path.strip_prefix('/') else { continue };
            if path.starts_with("/api/") || path.starts_with("/mcp") || ["login", "logout", "me"].contains(&rel) || rel.starts_with("cli/") {
                continue; // outside the auth layer
            }
            let concrete = path.replace("{table}", "kiste").replace(|c: char| c == '{' || c == '}', "");
            let concrete: String = concrete.split('/').map(|s| if ["id", "vid", "kind", "art", "file"].contains(&s) { "1" } else { s }).collect::<Vec<_>>().join("/");
            let methods = chunk.split(".route(").next().unwrap();
            for (m, name) in [(Method::POST, "post("), (Method::PUT, "put("), (Method::DELETE, "delete(")] {
                if methods.contains(name) {
                    n += 1;
                    assert!(mapped_right(&m, &concrete).is_some(), "{m} {path} has no right in mapped_right");
                }
            }
        }
        assert!(n > 80, "only {n} write routes found");
        assert_eq!(route_right(&Method::POST, "/unbekannt"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::POST, "/company"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::POST, "/company/3/logo"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::DELETE, "/company/3"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::GET, "/company"), None, "reading needs no right");
        assert_eq!(route_right(&Method::GET, "/addresses/5/bank-accounts"), Some(crate::auth::Right::Einstellungen), "customer bank details");
        assert_eq!(route_right(&Method::POST, "/addresses/5/bank-accounts"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::GET, "/validate/report"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::GET, "/validate"), None);
        assert_eq!(route_right(&Method::POST, "/company/period-lock"), Some(crate::auth::Right::Einstellungen));
        for (m, p) in [
            (Method::POST, "/sales/periods/lock"),
            (Method::POST, "/sales/journal/manual"),
            (Method::POST, "/sales/journal/7/cancel"),
            (Method::PUT, "/sales/accounts/7"),
            (Method::GET, "/sales/euer"),
            (Method::GET, "/sales/assets"),
            (Method::GET, "/sales/assets/depreciation"),
            (Method::POST, "/sales/assets/depreciation"),
            (Method::POST, "/sales/assets/7/disposal/preview"),
            (Method::POST, "/sales/assets/7/disposal"),
            (Method::GET, "/sales/assets/disposals/7/file"),
            (Method::POST, "/sales/assets/disposals/7/cancel"),
            (Method::GET, "/sales/datev/preview"),
            (Method::GET, "/sales/datev/settings"),
            (Method::PUT, "/sales/datev/settings"),
            (Method::GET, "/sales/datev/buchungsstapel.csv"),
            (Method::GET, "/sales/datev/stammdaten.csv"),
            (Method::GET, "/sales/journal/sheet"),
            (Method::POST, "/sales/incoming/7/attachments"),
            (Method::POST, "/sales/incoming/7/proofs"),
            (Method::POST, "/sales/incoming/7/proofs/1/invalid"),
            (Method::GET, "/sales/prepayments"),
            (Method::POST, "/sales/prepayments"),
            (Method::POST, "/sales/prepayments/7/cancel"),
            (Method::POST, "/sales/bank/import"),
            (Method::GET, "/sales/bank/lines"),
            (Method::POST, "/sales/bank/lines/7/confirm"),
            (Method::POST, "/sales/bank/lines/7/unlink"),
            (Method::GET, "/sales/bank/ledger-accounts"),
            (Method::PUT, "/sales/bank/ledger-accounts/7"),
            (Method::POST, "/sales/bank/opening"),
        ] {
            assert_eq!(route_right(&m, p), Some(crate::auth::Right::Einstellungen), "{m} {p}");
        }
        assert_eq!(route_right(&Method::POST, "/company/accounts/import"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::DELETE, "/t/geheim/1"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::GET, "/parts"), None);
        assert_eq!(route_right(&Method::POST, "/stock/book"), Some(crate::auth::Right::Bestand));
        // the inventory downloads need reading only, their export log the settings right
        assert_eq!(route_right(&Method::GET, "/stock/value.pdf"), None);
        assert_eq!(route_right(&Method::GET, "/stock/value/exports"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::POST, "/variants/3/cad-files"), Some(crate::auth::Right::Projekte));
        assert_eq!(route_right(&Method::POST, "/orders/3/receive"), Some(crate::auth::Right::Bestand));
        assert_eq!(route_right(&Method::POST, "/orders/receipts/12/reverse"), Some(crate::auth::Right::Bestand));
        // order confirmations (supplier mails, prices, PDFs): reading needs Bestellungen too
        for p in ["/order-confirmations", "/order-confirmations/3", "/order-confirmations/3/attachments/1"] {
            assert_eq!(route_right(&Method::GET, p), Some(crate::auth::Right::Bestellungen), "{p}");
        }
        for p in ["/order-confirmations/fetch", "/order-confirmations/3/apply", "/order-confirmations/3/status"] {
            assert_eq!(route_right(&Method::POST, p), Some(crate::auth::Right::Bestellungen), "{p}");
        }
        assert_eq!(route_right(&Method::PUT, "/order-confirmations/3/positions/1"), Some(crate::auth::Right::Bestellungen));
        assert_eq!(route_right(&Method::POST, "/purchase-orders"), Some(crate::auth::Right::Bestellungen));
        assert_eq!(route_right(&Method::POST, "/purchase-orders/3/send"), Some(crate::auth::Right::Bestellungen));
        assert_eq!(route_right(&Method::PUT, "/purchase-orders/3"), Some(crate::auth::Right::Bestellungen));
        assert_eq!(route_right(&Method::POST, "/purchase-orders/3/finish"), Some(crate::auth::Right::Bestellungen));
        for p in ["/purchase-orders/3/pdf", "/purchase-orders/3/preview", "/purchase-orders/3/mail"] {
            assert_eq!(route_right(&Method::GET, p), Some(crate::auth::Right::Bestellungen), "{p}");
        }
        assert_eq!(route_right(&Method::GET, "/purchase-orders"), None);
        assert_eq!(route_right(&Method::PUT, "/t/elager_drucker/2"), Some(crate::auth::Right::Einstellungen));
        assert_eq!(route_right(&Method::POST, "/ai/models"), Some(crate::auth::Right::Benutzer), "the server reaches a chosen address");
        assert_eq!(route_right(&Method::POST, "/ai/store-in"), Some(crate::auth::Right::Bestand), "the store-in card books stock");
        assert_eq!(route_right(&Method::POST, "/ai/store-in/check"), None, "checking a card only reads");
        assert_eq!(route_right(&Method::POST, "/ai/transfer"), Some(crate::auth::Right::Bestand), "the transfer card books stock");
        assert_eq!(route_right(&Method::POST, "/ai/transfer/check"), None);
        for m in [Method::POST, Method::PUT, Method::DELETE] {
            assert_eq!(route_right(&m, "/ai/conversations/7"), None, "the own chat history: no right needed");
        }
        assert_eq!(route_right(&Method::POST, "/ai/conversations"), None);
        assert_eq!(route_right(&Method::POST, "/printers/status"), Some(crate::auth::Right::Einstellungen), "a free address: benutzer, in the handler");
        assert_eq!(route_right(&Method::GET, "/printers/discover"), Some(crate::auth::Right::Benutzer));
        assert_eq!(route_right(&Method::POST, "/board3d/refresh"), Some(crate::auth::Right::Projekte), "a 3D export keeps kicad-cli busy");
        // a variant's views and BOM: reading is enough to look, changing needs projekte
        assert_eq!(mapped_right(&Method::GET, "/projects/3/variants/RPI/snapshot"), Some(None));
        assert_eq!(mapped_right(&Method::GET, "/projects/3/variants/RPI/positions"), Some(None));
        assert_eq!(route_right(&Method::DELETE, "/projects/3/variants/RPI/positions/7"), Some(crate::auth::Right::Projekte));
        assert_eq!(route_right(&Method::POST, "/projects/3/order-missing"), Some(crate::auth::Right::Bestellungen));
        assert_eq!(route_right(&Method::GET, "/board3d"), None);
    }

    /// The newest release has no Gerber files, the head of the line has:
    /// without a version (or with `line=main`) info and ZIP give the head; the
    /// release asked for explicitly stays empty and its ZIP is 404.
    #[tokio::test]
    async fn gerber_zip_without_version_packs_the_head() {
        if !crate::githttp::testutil::git_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let docs = dir.path().join("docs");
        let folder = docs.join("projekte/Audio");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Audio.kicad_pcb"), "(kicad_pcb)").unwrap();
        let folder = std::fs::canonicalize(&folder).unwrap();
        crate::gitrepo::init(&folder, "Test", "host", "Start").await.unwrap();
        let c = crate::gitrepo::create_tag(&folder, "v1.0-B", "Rev B", "Test", "host").await.unwrap();
        std::fs::write(folder.join("Audio-F_Cu.gbr"), "G04*").unwrap();
        crate::gitrepo::must_t(&folder, &["add", "-A"], None, crate::gitrepo::TIMEOUT).await.unwrap();
        crate::gitrepo::must_t(&folder, &["-c", "user.name=T", "-c", "user.email=t@x", "commit", "-q", "-m", "Gerber"], None, crate::gitrepo::TIMEOUT).await.unwrap();
        let mut s = (*state(db.clone(), true, None)).clone();
        s.files = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap();
        let addr = serve(Arc::new(s)).await;
        let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Audio", "handbuch" => folder.to_string_lossy().into_owned()})
            .await
            .unwrap();
        db.execute_raw(&format!(
            "INSERT INTO projektversion (Projekt_ID, Version, Revision, Bezeichnung, Info) VALUES ({id}, '1.0', 'B', 'Version 1.0 Rev. B', 'git v1.0-B {c}')"
        ))
        .await
        .unwrap();
        let vid = db.scalar("SELECT MAX(ID) FROM projektversion", &[]).await.unwrap().as_i64().unwrap();
        for q in ["", "?line=main"] {
            let r = http(addr, "GET", &format!("/api/projects/{id}/gerber-zip/info{q}"), &[], "").await;
            assert_eq!(r.status, 200, "{}", r.body);
            assert_eq!((r.json()["source"].clone(), r.json()["files"].clone()), (json!("head"), json!(["Audio-F_Cu.gbr"])), "{}", r.body);
            let r = http(addr, "GET", &format!("/api/projects/{id}/gerber-zip{q}"), &[], "").await;
            assert_eq!(r.status, 200, "{}", r.head);
            assert!(r.head.to_lowercase().contains("audio%2dmain%2d"), "{}", r.head);
        }
        let r = http(addr, "GET", &format!("/api/projects/{id}/gerber-zip/info?version={vid}"), &[], "").await;
        assert_eq!((r.json()["source"].clone(), r.json()["tag"].clone(), r.json()["files"].clone()), (json!("tag"), json!("v1.0-B"), json!([])), "{}", r.body);
        let r = http(addr, "GET", &format!("/api/projects/{id}/gerber-zip?version={vid}"), &[], "").await;
        assert_eq!(r.status, 404, "{}", r.body);
    }

    /// "Gerber neu erzeugen" over REST: `lesen` gets 403, `projekte` reaches
    /// the handler (a folder without repository: 409 before any kicad-cli).
    #[tokio::test]
    async fn gerber_regenerate_rights() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let docs = dir.path().join("docs");
        let folder = docs.join("projekte/Amp");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Amp.kicad_pcb"), "(kicad_pcb)").unwrap();
        let folder = std::fs::canonicalize(&folder).unwrap();
        let mut s = (*state(db.clone(), false, None)).clone();
        s.files = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap();
        let st = Arc::new(s);
        let addr = serve(st.clone()).await;
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lea", "lesen").await;
        st.auth.changed();
        let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Amp", "handbuch" => folder.to_string_lossy().into_owned()})
            .await
            .unwrap();
        let origin = format!("http://{addr}");
        let path = format!("/api/projects/{id}/gerber/regenerate");
        let body = json!({"line": "main"}).to_string();
        let lea = login(addr, "Lea").await;
        let r = http(addr, "POST", &path, &[("Cookie", lea.as_str()), ("Origin", origin.as_str())], &body).await;
        assert_eq!(r.status, 403, "{}", r.body);
        let anna = login(addr, "Anna").await;
        let r = http(addr, "POST", &path, &[("Cookie", anna.as_str()), ("Origin", origin.as_str())], &body).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("kein Git-Repository"), "{}", r.body);
        assert!(!folder.join("gerber").exists());
    }

    /// A project folder (no repository) with only KiCad files: the Gerber ZIP
    /// is 404 with the German message; with Gerber files beside them only those go in.
    #[tokio::test]
    async fn gerber_zip_404_without_gerbers() {
        use crate::db::RowExt;
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let docs = dir.path().join("docs");
        let folder = docs.join("projekte/Netzteil");
        std::fs::create_dir_all(folder.join("Netzteil-backups")).unwrap();
        std::fs::write(folder.join("Netzteil.kicad_pcb"), "(kicad_pcb)").unwrap();
        std::fs::write(folder.join("Netzteil.kicad_sch"), "(kicad_sch)").unwrap();
        std::fs::write(folder.join("Netzteil-backups/Netzteil-F_Cu.gbr"), "alt").unwrap();
        let mut s = (*state(db.clone(), true, None)).clone();
        s.files = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap();
        let addr = serve(Arc::new(s)).await;
        let folder = std::fs::canonicalize(&folder).unwrap();
        let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Netzteil", "handbuch" => folder.to_string_lossy().into_owned()})
            .await
            .unwrap();
        let r = http(addr, "GET", &format!("/api/projects/{id}/gerber-zip"), &[], "").await;
        assert_eq!(r.status, 404, "{}", r.body);
        assert_eq!(r.json()["error"], "Keine Gerber-Dateien in diesem Stand");
        let r = http(addr, "GET", &format!("/api/projects/{id}/gerber-zip/info"), &[], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["files"], json!([]));
        // an order line cannot name a state without Gerber files
        db.execute_raw("INSERT INTO bestellen (ID, Bezeichnung, Menge, Status) VALUES (7, 'Platine', 1, 0)").await.unwrap();
        let r = http(addr, "PUT", "/api/orders/7/gerber", &[], &json!({"project_id": id}).to_string()).await;
        assert_eq!(r.status, 404, "{}", r.body);

        std::fs::write(folder.join("Netzteil-F_Cu.gbr"), "G04*").unwrap();
        std::fs::write(folder.join("Netzteil-job.gbrjob"), "{}").unwrap();
        let r = http(addr, "GET", &format!("/api/projects/{id}/gerber-zip/info"), &[], "").await;
        assert_eq!(r.json()["files"], json!(["Netzteil-F_Cu.gbr", "Netzteil-job.gbrjob"]), "{}", r.body);
        assert_eq!(r.json()["name"], "Netzteil-gerber.zip");
        let r = http(addr, "GET", &format!("/api/projects/{id}/gerber-zip"), &[], "").await;
        assert_eq!(r.status, 200, "{}", r.head);
        assert!(r.head.to_lowercase().contains("filename*=utf-8''netzteil%2dgerber%2ezip"), "{}", r.head);
        // the order line names the ZIP in its note and gets the project
        let r = http(addr, "PUT", "/api/orders/7/gerber", &[], &json!({"project_id": id}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let o = crate::db::crud::get(&db, "bestellen", 7).await.unwrap().unwrap();
        assert_eq!(o.text("bemerkung").as_deref(), Some("Gerber: Netzteil-gerber.zip"));
        assert_eq!(o.int("projekt_id"), Some(id));
        let r = http(addr, "PUT", "/api/orders/7/gerber", &[], &json!({"project_id": null}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(crate::db::crud::get(&db, "bestellen", 7).await.unwrap().unwrap().text("bemerkung").filter(|b| !b.is_empty()), None);
        // a user's own "Gerber:" line stays as it is, the reference goes below it
        db.execute_raw("UPDATE bestellen SET Bemerkung = 'eilig\r\nGerber: 1,6 mm, HASL' WHERE ID = 7").await.unwrap();
        let r = http(addr, "PUT", "/api/orders/7/gerber", &[], &json!({"project_id": id}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let note = || async { crate::db::crud::get(&db, "bestellen", 7).await.unwrap().unwrap().text("bemerkung").unwrap_or_default() };
        assert_eq!(note().await, "eilig\r\nGerber: 1,6 mm, HASL\r\nGerber: Netzteil-gerber.zip");
        let r = http(addr, "PUT", "/api/orders/7/gerber", &[], &json!({"project_id": null}).to_string()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(note().await, "eilig\r\nGerber: 1,6 mm, HASL");
        // a line of another project: 409, nothing changes
        let other = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Anderes", "handbuch" => folder.to_string_lossy().into_owned()})
            .await
            .unwrap();
        let r = http(addr, "PUT", "/api/orders/7/gerber", &[], &json!({"project_id": other}).to_string()).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.json()["error"].as_str().unwrap_or("").contains(&format!("gehört zu Projekt #{id}")), "{}", r.body);
        assert_eq!(note().await, "eilig\r\nGerber: 1,6 mm, HASL");
        // a line of a draft may change; once its e-mail went out (or it was sent) no more
        db.execute_raw("INSERT INTO adr (ID, Bezeichnung) VALUES (5, 'Platinenhaus')").await.unwrap();
        db.execute_raw("INSERT INTO bestellen (ID, Bezeichnung, Menge, Status, Lief1_Adr_ID, Lief1_EPreis, Lief1_MengeVPE) VALUES (8, 'Platine', 5, 0, 5, 2, 1)").await.unwrap();
        let po = domain::purchase_order::create(&db, &Actor::new("t"), &domain::purchase_order::NewPurchaseOrder { lieferant_id: Some(5), positionen: vec![8], bemerkung: None })
            .await
            .unwrap();
        let r = http(addr, "PUT", "/api/orders/8/gerber", &[], &json!({"project_id": id}).to_string()).await;
        assert_eq!(r.status, 200, "draft: {}", r.body);
        let doc = domain::purchase_order::get(&db, po.id).await.unwrap();
        assert_eq!(doc.positionen[0].gerber.as_deref(), Some("Netzteil-gerber.zip"));
        assert!(doc.positionen[0].beschreibung.contains("Gerber: Netzteil-gerber.zip"), "{}", doc.positionen[0].beschreibung);
        db.execute_raw(&format!("INSERT INTO elager_bestellung_versand (Bestellung_ID, Zeit, An, Ok) VALUES ({}, '2026-03-01 10:00:00', 'best@example.com', 1)", po.id))
            .await
            .unwrap();
        let r = http(addr, "PUT", "/api/orders/8/gerber", &[], &json!({"project_id": null}).to_string()).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.json()["error"].as_str().unwrap_or("").contains(&po.nummer), "{}", r.body);
        assert_eq!(route_right(&axum::http::Method::PUT, "/orders/7/gerber"), Some(crate::auth::Right::Bestellungen));
        assert_eq!(route_right(&axum::http::Method::GET, "/projects/7/gerber-zip"), None);
    }

    /// The order history of a project: readable with the right to read,
    /// sums per revision (Gerber ZIP) and "ohne Revision", net and gross.
    #[tokio::test]
    async fn project_orders_rights_and_sums() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let st = state(db.clone(), false, None);
        let addr = serve(st.clone()).await;
        add_user(&db, "Anna", "admin").await;
        add_user(&db, "Lea", "lesen").await;
        st.auth.changed();
        let id = projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Netzteil"}).await.unwrap();
        db.execute_raw("INSERT INTO adr (ID, Bezeichnung) VALUES (5, 'Platinenhaus')").await.unwrap();
        db.execute_raw(&format!(
            "INSERT INTO bestellen (ID, Projekt_ID, Bezeichnung, Menge, Status, SDatum, Lief1_Adr_ID, Lief1_EPreis, Lief1_MengeVPE, Bemerkung) VALUES \
             (1, {id}, 'Platine', 2, 1, '2026-03-01', 5, 10, 1, 'eilig\nGerber: Netzteil-v1.0-A-gerber.zip'), \
             (2, {id}, 'Widerstand', 1, 2, '2026-03-02', 5, 5, 1, NULL), \
             (3, {id}, 'Kondensator', 1, 0, NULL, 5, 3, 1, NULL), \
             (4, {id}, 'Storniert', 1, 6, '2026-03-03', 5, 100, 1, NULL), \
             (5, {id}, 'Ohne Preis', 1, 1, '2026-03-03', 5, NULL, 1, NULL), \
             (6, {} , 'Fremd', 1, 1, '2026-03-03', 5, 99, 1, NULL), \
             (8, {id}, 'Platine roh', 1, 2, '2026-03-04', 5, 1, 1, 'eilig\r\nGerber: 1,6 mm, HASL')",
            id + 1
        ))
        .await
        .unwrap();
        let path = format!("/api/projects/{id}/orders");
        let r = http(addr, "GET", &path, &[], "").await;
        assert_eq!(r.status, 401, "login required: {}", r.body);
        let lea = login(addr, "Lea").await;
        let r = http(addr, "GET", &path, &[("Cookie", lea.as_str())], "").await;
        assert_eq!(r.status, 200, "{}", r.body);
        let v = r.json();
        assert_eq!(v["positionen"].as_array().unwrap().len(), 6, "{v}");
        let boards = v["leiterplatten"].as_array().unwrap();
        assert_eq!(boards.len(), 1);
        assert_eq!(boards[0]["stand"], "v1.0-A");
        assert_eq!(boards[0]["gerber"], "Netzteil-v1.0-A-gerber.zip");
        assert_eq!(boards[0]["lieferant"], "Platinenhaus");
        let dec = |x: &J| x.as_str().map(String::from).unwrap_or_else(|| x.to_string());
        let sums = v["summen"].as_array().unwrap();
        assert_eq!(sums.len(), 2, "{v}");
        assert_eq!((dec(&sums[0]["stand"]), dec(&sums[0]["netto"]), dec(&sums[0]["brutto"])), ("v1.0-A".into(), "20".into(), "23.80".into()));
        assert!(sums[1]["stand"].is_null(), "ohne Revision last: {v}");
        // the user's own "Gerber: 1,6 mm, HASL" is no reference: ohne Revision
        assert_eq!((dec(&sums[1]["netto"]), dec(&sums[1]["brutto"]), sums[1]["ohne_preis"].as_i64()), ("6".into(), "7.14".into(), Some(1)));
        assert_eq!(dec(&sums[1]["geplant_netto"]), "3");
        assert_eq!((dec(&v["gesamt"]["netto"]), dec(&v["gesamt"]["brutto"]), v["gesamt"]["positionen"].as_i64()), ("26".into(), "30.94".into(), Some(4)));
        // without any VAT rate the gross sums are empty, not 0
        db.execute_raw("DELETE FROM elager_ust_satz").await.unwrap();
        let v = http(addr, "GET", &path, &[("Cookie", lea.as_str())], "").await.json();
        assert!(v["gesamt"]["brutto"].is_null() && v["summen"][0]["brutto"].is_null(), "{v}");
        assert_eq!(v["gesamt"]["ohne_ust"].as_i64(), Some(3));
        // writing the Gerber reference needs the right `bestellungen`
        let origin = format!("http://{addr}");
        let r = http(addr, "PUT", "/api/orders/2/gerber", &[("Cookie", lea.as_str()), ("Origin", origin.as_str())], &json!({"project_id": null}).to_string()).await;
        assert_eq!(r.status, 403, "{}", r.body);
        assert_eq!(route_right(&axum::http::Method::GET, "/projects/3/orders"), None);
    }
}

#[cfg(test)]
mod project_photo_tests {
    use super::*;
    use crate::db::RowExt;

    /// "Als Projektbild verwenden": the picture becomes projekt.Foto_ID, a
    /// second one replaces it and keeps the first in the group, a version copy
    /// stands for its project, a frozen project takes it, the right is `projekte`.
    #[tokio::test]
    async fn project_photo_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let save = |t: &'static str, v: J| {
            let db = db.clone();
            async move {
                let mut tx = db.begin("t").await.unwrap();
                let id = crate::db::crud::insert(&mut tx, t, &data_from_json(&v).unwrap()).await.unwrap();
                tx.commit().await.unwrap();
                id
            }
        };
        let pid = save("projekt", json!({"bezeichnung": "Verstärker"})).await;
        let st: Shared = Arc::new(AppState {
            db: db.clone(),
            loopback_only: true,
            ini_path: None,
            files: Default::default(),
            default_user: "tester".into(),
            ai_user: "KI-Test".into(),
            ai_readonly: false,
            token: None,
            read_token: "x".into(),
            elager_ini: std::path::PathBuf::from("/nonexistent/ElageR.ini"),
            settings_locked: None,
            ui: Default::default(),
            chats: Default::default(),
            auth: Default::default(),
        });
        let _ = router(st.clone());
        let err = |e: ApiError| e.message().to_string();
        let user = || User(Actor::new("tester"));
        let q = || Query(PhotoAddQ { name: Some("3D-Ansicht".into()), file: Some("verstaerker-3d.png".into()), main: None });
        const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\x0f\x00\x00\x01\x01\x00\x05\x18\xd8N\0\0\0\0IEND\xaeB`\x82";
        let foto_id = |id: i64| {
            let db = db.clone();
            async move { db.query_one("SELECT Foto_ID FROM projekt WHERE ID = ?", &[crate::db::Value::Int(id)]).await.unwrap().unwrap().int("foto_id") }
        };

        // first picture: stored and set as the project's picture
        let Json(r) = project_photo(State(st.clone()), user(), Path(pid), q(), axum::body::Bytes::from_static(PNG)).await.unwrap_or_else(|e| panic!("{}", err(e)));
        let f1 = r["photo_id"].as_i64().unwrap();
        assert_eq!(r["project_id"].as_i64(), Some(pid));
        assert_eq!(foto_id(pid).await, Some(f1));
        let row = db.query_one("SELECT Tabelle, BildTyp, Bezeichnung, BildDatei, ID_ID FROM foto WHERE ID = ?", &[crate::db::Value::Int(f1)]).await.unwrap().unwrap();
        assert_eq!((row.text("tabelle").as_deref(), row.text("bildtyp").as_deref()), (Some("projekt"), Some("PNG")));
        assert_eq!((row.text("bezeichnung").as_deref(), row.text("bilddatei").as_deref()), (Some("3D-Ansicht"), Some("verstaerker-3d.png")));
        assert_eq!(row.int("id_id"), None);
        assert_eq!(misc::photo(&db, f1).await.unwrap().unwrap().0, PNG);

        // a second picture replaces it; the old one is kept as a further picture
        let Json(r) = project_photo(State(st.clone()), user(), Path(pid), q(), axum::body::Bytes::from_static(PNG)).await.unwrap_or_else(|e| panic!("{}", err(e)));
        let f2 = r["photo_id"].as_i64().unwrap();
        assert_ne!(f1, f2);
        assert_eq!(foto_id(pid).await, Some(f2));
        let old = db.query_one("SELECT ID_ID FROM foto WHERE ID = ?", &[crate::db::Value::Int(f1)]).await.unwrap().unwrap();
        assert_eq!(old.int("id_id"), Some(f2), "the old picture hangs below the new main picture");
        // the project view lists both, the new main picture first in Foto_ID
        let detail = projects::detail(&db, pid).await.unwrap();
        let ids: Vec<i64> = detail.fotos.iter().filter_map(|f| f.int("id")).collect();
        assert_eq!(ids, vec![f1, f2]);
        assert_eq!(detail.projekt.int("foto_id"), Some(f2));

        // frozen project (ProjektVersion_ID set): the picture is still accepted
        let sql = |q: &'static str, p: Vec<crate::db::Value>| {
            let db = db.clone();
            async move {
                let mut tx = db.begin("t").await.unwrap();
                tx.execute(q, &p).await.unwrap();
                tx.commit().await.unwrap();
            }
        };
        let vid = {
            let mut tx = db.begin("t").await.unwrap();
            let v = crate::db::crud::insert(&mut tx, "projektversion", &crate::data! {"bezeichnung" => "1.0"}).await.unwrap();
            tx.commit().await.unwrap();
            v
        };
        sql("UPDATE projekt SET ProjektVersion_ID = ? WHERE ID = ?", vec![crate::db::Value::Int(vid), crate::db::Value::Int(pid)]).await;
        let Json(r) = project_photo(State(st.clone()), user(), Path(pid), q(), axum::body::Bytes::from_static(PNG)).await.unwrap_or_else(|e| panic!("{}", err(e)));
        let f3 = r["photo_id"].as_i64().unwrap();
        assert_eq!(foto_id(pid).await, Some(f3));

        // a version copy (ID_ID_Version = original): the picture goes to the original
        let copy = save("projekt", json!({"bezeichnung": "Verstärker"})).await;
        sql("UPDATE projekt SET ID_ID_Version = ?, ProjektVersion_ID = ? WHERE ID = ?", vec![crate::db::Value::Int(pid), crate::db::Value::Int(vid), crate::db::Value::Int(copy)]).await;
        let Json(r) = project_photo(State(st.clone()), user(), Path(copy), q(), axum::body::Bytes::from_static(PNG)).await.unwrap_or_else(|e| panic!("{}", err(e)));
        let f4 = r["photo_id"].as_i64().unwrap();
        assert_eq!(r["project_id"].as_i64(), Some(pid));
        assert_eq!(foto_id(pid).await, Some(f4));
        assert_eq!(foto_id(copy).await, None, "the version copy stays as it was");

        // refused: no picture, empty body, unknown project; nothing changes
        for (id, body) in [(pid, &b"kein Bild"[..]), (pid, &b""[..]), (999_999, PNG)] {
            let e = project_photo(State(st.clone()), user(), Path(id), q(), axum::body::Bytes::copy_from_slice(body)).await.err().expect("refused");
            assert!(!err(e).is_empty());
        }
        assert_eq!(foto_id(pid).await, Some(f4));

        // the right: projekte (not teile, as for the generic picture routes)
        assert_eq!(route_right(&axum::http::Method::POST, "/projects/1/photo"), Some(crate::auth::Right::Projekte));
    }
}
