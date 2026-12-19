// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Server side of the workstation client `elager-cli`.
//!
//! Workstation sessions (like a Kerberos ticket): `POST /api/cli/login` checks
//! name and password under the same limits as the browser login and hands out a
//! secret the client sends as `Authorization: Bearer`; the session ends after a
//! fixed lifetime (`[Server] CliSitzung`, default 10 h), can be renewed while
//! valid (`/api/cli/renew`, at most 7 days after the login) and revoked
//! (`/api/cli/logout`). Sessions live in memory and, with the secret only as
//! SHA-256, in `elager_cli_sitzung` (ElagER extension v20): a restart of the
//! server (package update) keeps them; expired rows are deleted at the start and
//! with every login. Without the table (read-only database, older extension)
//! they end with a restart as before and the client asks for a new login.
//!
//! Administration (`elager-cli server …`): `GET /api/admin/status` and
//! `POST /api/admin/reload` (right `einstellungen`; also the token and this
//! computer); unlocking uses `/api/folder-lock` (DELETE, `force=1`).

use crate::api::{Access, ApiError, Shared};
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value as J};

/// Code of the answer when the workstation session is unknown or over.
pub const EXPIRED: &str = "session_expired";

fn expired() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error": "Sitzung abgelaufen oder unbekannt – bitte neu anmelden (elager-cli login)", "code": EXPIRED})),
    )
        .into_response()
}

#[derive(Deserialize)]
struct LoginB {
    name: String,
    password: String,
    /// workstation label (host name), shown with folder locks and in the log
    #[serde(default)]
    client: String,
}

/// `POST /api/cli/login`: a workstation session for name and password.
pub async fn login(State(st): State<Shared>, req: axum::extract::Request) -> Response {
    let peer = req.extensions().get::<axum::extract::ConnectInfo<crate::auth::Peer>>().map(|c| c.0 .0);
    let headers = req.headers().clone();
    // the password travels only encrypted or on this machine, like WebDAV's Basic login
    if !crate::dav::basic_transport_ok(&st.auth, &headers, peer) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Anmeldung mit Kennwort nur über HTTPS: ElagER mit --tls-cert/--tls-key oder hinter einem HTTPS-Proxy ([Server] Proxy) betreiben"})),
        )
            .into_response();
    }
    let ip = crate::auth::client_ip(&st.auth, &headers, peer);
    let Ok(body) = axum::body::to_bytes(req.into_body(), 16 * 1024).await else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Anfrage zu groß"}))).into_response();
    };
    let Ok(b) = serde_json::from_slice::<LoginB>(&body) else {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Name und Kennwort erwartet"}))).into_response();
    };
    if !st.auth.login_enabled(&st.db).await {
        return (
            StatusCode::CONFLICT,
            Json(json!({"error": "Auf diesem Server gibt es noch keine ElagER-Benutzer (elager user add <name> --role admin)"})),
        )
            .into_response();
    }
    use crate::auth::LoginError;
    match st.auth.login_cli(&st.db, &b.name, &b.password, &ip, &b.client).await {
        Ok((secret, info)) => {
            tracing::info!("Anmeldung Arbeitsplatz: {} von {} ({ip}), gültig bis {}", info.user.name, info.user.client.as_deref().unwrap_or("?"), info.expires_at);
            Json(json!({"token": secret, "session": info, "version": crate::buildinfo::VERSION})).into_response()
        }
        Err(e) => {
            let (code, msg) = match e {
                LoginError::NotSetUp => (StatusCode::CONFLICT, "Anmeldung ist nicht eingerichtet (ElagER-Erweiterung v14 fehlt)".to_string()),
                LoginError::TooMany => (StatusCode::TOO_MANY_REQUESTS, crate::auth::TOO_MANY.to_string()),
                LoginError::Wait(s) => (StatusCode::TOO_MANY_REQUESTS, format!("Zu viele Fehlversuche für diesen Benutzernamen – nächster Versuch in {s} s möglich")),
                LoginError::Failed => (StatusCode::UNAUTHORIZED, crate::auth::LOGIN_FAILED.to_string()),
                LoginError::Db(e) => {
                    tracing::error!("Anmeldung Arbeitsplatz: {e}");
                    (StatusCode::INTERNAL_SERVER_ERROR, "Anmeldung gerade nicht möglich (Datenbank)".to_string())
                }
            };
            if code == StatusCode::UNAUTHORIZED || code == StatusCode::TOO_MANY_REQUESTS {
                tracing::warn!("Anmeldung Arbeitsplatz fehlgeschlagen ({ip})");
            }
            (code, Json(json!({"error": msg}))).into_response()
        }
    }
}

/// `GET /api/cli/session`: the workstation session of the bearer secret.
pub async fn session(State(st): State<Shared>, headers: HeaderMap) -> Response {
    let Some(id) = crate::api::bearer_value(&headers) else { return expired() };
    match st.auth.cli_info(&st.db, id).await {
        Some(info) => Json(json!({"session": info, "version": crate::buildinfo::VERSION})).into_response(),
        None => expired(),
    }
}

/// `POST /api/cli/renew`: extends a valid workstation session.
pub async fn renew(State(st): State<Shared>, headers: HeaderMap) -> Response {
    let Some(id) = crate::api::bearer_value(&headers) else { return expired() };
    match st.auth.renew_cli(&st.db, id).await {
        Some(info) => Json(json!({"session": info})).into_response(),
        None => expired(),
    }
}

/// `POST /api/cli/logout`: revokes the workstation session (like kdestroy).
pub async fn logout(State(st): State<Shared>, headers: HeaderMap) -> Response {
    let revoked = match crate::api::bearer_value(&headers) {
        Some(id) => st.auth.remove_cli(&st.db, id).await,
        None => false,
    };
    Json(json!({"ok": true, "revoked": revoked})).into_response()
}

/// Administration: a user with the right `einstellungen`, the token, or this computer.
fn admin_allowed(st: &crate::api::AppState, access: &Access) -> Result<(), ApiError> {
    crate::api::server_tools_allowed(st, access, &[crate::auth::Right::Einstellungen])
}

fn started() -> &'static (std::time::Instant, String) {
    static S: std::sync::OnceLock<(std::time::Instant, String)> = std::sync::OnceLock::new();
    S.get_or_init(|| (std::time::Instant::now(), chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
}

/// Notes the start time of the server (called once at the start).
pub fn mark_started() {
    let _ = started();
}

/// `GET /api/admin/status`: state of the running server for administrators.
pub async fn admin_status(State(st): State<Shared>, access: Access) -> Result<Json<J>, ApiError> {
    admin_allowed(&st, &access)?;
    let s = st.db.schema().await;
    let (browser, cli) = st.auth.session_counts(&st.db).await;
    let locks = crate::domain::folderlocks::list(&st.db, &st.files).await?;
    let (t0, since) = started();
    Ok(Json(json!({
        "app": "ElageR",
        "version": crate::buildinfo::VERSION,
        "build": crate::buildinfo::json(),
        "started_at": since,
        "uptime_s": t0.elapsed().as_secs(),
        "db": st.db.display_url,
        "backend_name": st.db.backend.name(),
        "readonly": st.db.readonly,
        "elager_ddl_version": s.elager_ddl_version,
        "login": st.auth.login_enabled(&st.db).await,
        "sessions": {"browser": browser, "cli": cli},
        "cli_lifetime_h": st.auth.cli_lifetime().as_secs() / 3600,
        "folder_locks": locks,
        "project_git": crate::projectgit::active(&st.files),
        "library_status": st.files.library.as_ref().map(|l| l.status()),
        "config": st.elager_ini.display().to_string(),
        "settings_locked": st.settings_locked,
    })))
}

/// `POST /api/admin/reload`: re-reads the configuration and applies what can
/// change while running; names the keys that need a restart.
pub async fn admin_reload(State(st): State<Shared>, access: Access) -> Result<Json<crate::reload::Outcome>, ApiError> {
    admin_allowed(&st, &access)?;
    let (auth, ini, elela) = (st.auth.clone(), st.elager_ini.clone(), st.ini_path.clone().map(std::path::PathBuf::from));
    let who = match &access {
        Access::Session(u) => u.name.clone(),
        a => a.via().to_string(),
    };
    let out = tokio::task::spawn_blocking(move || crate::reload::apply(&auth, &ini, elela.as_deref()))
        .await
        .map_err(anyhow::Error::from)?
        .map_err(|e| crate::domain::DomainError::Conflict(format!("Konfiguration nicht neu geladen: {e:#}")))?;
    tracing::info!("Konfiguration neu geladen ({who}): übernommen {:?}, Neustart nötig für {:?}", out.applied, out.restart_needed);
    Ok(Json(out))
}

#[cfg(test)]
#[path = "cliapi_tests.rs"]
mod tests;
