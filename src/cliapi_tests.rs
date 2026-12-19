// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Workstation sessions and the administration endpoints over real HTTP
//! (in-process server on an ephemeral port).

use crate::githttp::testutil::{add_user, serve, state};
use serde_json::{json, Value as J};

/// One request with an optional JSON body and extra headers.
async fn call(addr: std::net::SocketAddr, method: &str, path: &str, body: Option<J>, headers: &[(&str, String)]) -> (u16, J) {
    use http_body_util::BodyExt;
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut s, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tcp)).await.unwrap();
    tokio::spawn(conn);
    let mut b = axum::http::Request::builder().method(method).uri(path).header("host", addr.to_string());
    for (k, v) in headers {
        b = b.header(*k, v.as_str());
    }
    let data = body.map(|j| {
        b = std::mem::take(&mut b).header("content-type", "application/json");
        j.to_string()
    });
    let r = s.send_request(b.body(http_body_util::Full::new(bytes::Bytes::from(data.unwrap_or_default()))).unwrap()).await.unwrap();
    let status = r.status().as_u16();
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(J::Null))
}

fn bearer(t: &str) -> Vec<(&'static str, String)> {
    vec![("authorization", format!("Bearer {t}"))]
}

async fn setup() -> (tempfile::TempDir, std::net::SocketAddr) {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    add_user(&db, "Root", "admin").await;
    add_user(&db, "Lea", "lesen").await;
    let files = crate::files::FileAccess::new(&[], &[]).unwrap();
    let addr = serve(state(db, files)).await;
    (dir, addr)
}

async fn login(addr: std::net::SocketAddr, name: &str) -> String {
    let (st, v) = call(addr, "POST", "/api/cli/login", Some(json!({"name": name, "password": "geheim123", "client": "PC-A"})), &[]).await;
    assert_eq!(st, 200, "{v}");
    v["token"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_login_session_renew_logout() {
    let (_d, addr) = setup().await;
    // wrong password, missing fields
    let (st, v) = call(addr, "POST", "/api/cli/login", Some(json!({"name": "Root", "password": "falsch!!", "client": "PC-A"})), &[]).await;
    assert_eq!(st, 401, "{v}");
    assert_eq!(v["error"], crate::auth::LOGIN_FAILED);
    let (st, _) = call(addr, "POST", "/api/cli/login", Some(json!({"name": "Root"})), &[]).await;
    assert_eq!(st, 400);
    // a good login: secret, user, lifetime
    let (st, v) = call(addr, "POST", "/api/cli/login", Some(json!({"name": "root", "password": "geheim123", "client": "PC-A\n"})), &[]).await;
    assert_eq!(st, 200, "{v}");
    let token = v["token"].as_str().unwrap().to_string();
    assert_eq!(token.len(), 64);
    assert_eq!(v["session"]["user"]["name"], "Root");
    assert_eq!(v["session"]["user"]["client"], "PC-A", "label cleaned");
    let left = v["session"]["expires_in"].as_u64().unwrap();
    assert!((crate::auth::CLI_LIFETIME.as_secs() - 5..=crate::auth::CLI_LIFETIME.as_secs()).contains(&left), "{v}");
    assert!(v["session"]["expires_at"].as_str().unwrap().ends_with('Z'));
    // the session as bearer: info, /api/me, an API read
    let (st, v) = call(addr, "GET", "/api/cli/session", None, &bearer(&token)).await;
    assert_eq!((st, v["session"]["user"]["name"].as_str()), (200, Some("Root")), "{v}");
    let (_, me) = call(addr, "GET", "/api/me", None, &bearer(&token)).await;
    assert_eq!((me["via"].as_str(), me["user"]["client"].as_str()), (Some("session"), Some("PC-A")), "{me}");
    let (st, _) = call(addr, "GET", "/api/info", None, &bearer(&token)).await;
    assert_eq!(st, 200);
    // never as a cookie
    let (_, me) = call(addr, "GET", "/api/me", None, &[("cookie", format!("elager_session={token}"))]).await;
    assert_eq!(me["authenticated"], false, "{me}");
    // never for /mcp (the AI interface takes only the token)
    let rpc = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    let (st, _) = call(addr, "POST", "/mcp", Some(rpc), &bearer(&token)).await;
    assert_eq!(st, 401, "a workstation session opens no MCP");
    // renew: still valid, not shorter
    let (st, v) = call(addr, "POST", "/api/cli/renew", None, &bearer(&token)).await;
    assert_eq!(st, 200, "{v}");
    assert!(v["session"]["expires_in"].as_u64().unwrap() >= left - 5);
    // logout revokes it on the server
    let (st, v) = call(addr, "POST", "/api/cli/logout", None, &bearer(&token)).await;
    assert_eq!((st, v["revoked"].as_bool()), (200, Some(true)), "{v}");
    let (st, v) = call(addr, "GET", "/api/cli/session", None, &bearer(&token)).await;
    assert_eq!((st, v["code"].as_str()), (401, Some(crate::cliapi::EXPIRED)), "{v}");
    let (st, _) = call(addr, "POST", "/api/cli/renew", None, &bearer(&token)).await;
    assert_eq!(st, 401);
    let (st, _) = call(addr, "GET", "/api/info", None, &bearer(&token)).await;
    assert_eq!(st, 401, "a network server with users needs a login");
    let (_, v) = call(addr, "POST", "/api/cli/logout", None, &bearer(&token)).await;
    assert_eq!(v["revoked"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_session_is_no_bearer() {
    let (_d, addr) = setup().await;
    // the cookie value of a browser login
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut s, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tcp)).await.unwrap();
    tokio::spawn(conn);
    let req = axum::http::Request::builder()
        .method("POST")
        .uri("/api/login")
        .header("host", addr.to_string())
        .header("content-type", "application/json")
        .body(http_body_util::Full::new(bytes::Bytes::from(json!({"name": "Root", "password": "geheim123"}).to_string())))
        .unwrap();
    let r = s.send_request(req).await.unwrap();
    let cookie = r.headers().get("set-cookie").unwrap().to_str().unwrap().to_string();
    let sid = cookie.trim_start_matches("elager_session=").split(';').next().unwrap().to_string();
    assert_eq!(sid.len(), 64);
    let (st, _) = call(addr, "GET", "/api/cli/session", None, &bearer(&sid)).await;
    assert_eq!(st, 401);
    let (_, me) = call(addr, "GET", "/api/me", None, &bearer(&sid)).await;
    assert_eq!(me["authenticated"], false, "{me}");
    // a browser logout does not end a workstation session
    let token = login(addr, "Root").await;
    let (st, _) = call(addr, "POST", "/api/logout", None, &[("cookie", format!("elager_session={token}"))]).await;
    assert_eq!(st, 200);
    assert_eq!(call(addr, "GET", "/api/cli/session", None, &bearer(&token)).await.0, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn admin_status_and_reload_need_the_settings_right() {
    let (_d, addr) = setup().await;
    let root = login(addr, "Root").await;
    let lea = login(addr, "Lea").await;
    // a write over a workstation session needs no Origin (no browser sends the header by itself)
    let (st, v) = call(addr, "POST", "/api/admin/reload", None, &bearer(&root)).await;
    assert_eq!(st, 200, "{v}");
    assert!(v["applied"][0].as_str().unwrap().contains("CliSitzung"), "{v}");
    assert!(v["live"].as_array().is_some_and(|a| !a.is_empty()), "{v}");
    assert!(v["restart_needed"].is_array());
    let (st, v) = call(addr, "GET", "/api/admin/status", None, &bearer(&root)).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["sessions"]["cli"], 2);
    assert_eq!(v["cli_lifetime_h"], 10);
    assert!(v["folder_locks"].is_array());
    // a reader may not
    let (st, v) = call(addr, "POST", "/api/admin/reload", None, &bearer(&lea)).await;
    assert_eq!(st, 403, "{v}");
    assert!(v["error"].as_str().unwrap().contains("Einstellungen"), "{v}");
    assert_eq!(call(addr, "GET", "/api/admin/status", None, &bearer(&lea)).await.0, 403);
    // without a login nothing
    assert_eq!(call(addr, "GET", "/api/admin/status", None, &[]).await.0, 401);
    assert_eq!(call(addr, "POST", "/api/admin/reload", None, &bearer(&"0".repeat(64))).await.0, 401);
}
