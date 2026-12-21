// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tests of the WebDAV endpoint over real HTTP (in-process server, ephemeral port).

use super::*;
use crate::api::AppState;
use crate::auth::{hash_password, NewUser};
use crate::domain::Actor;
use base64::Engine;
use http_body_util::BodyExt;

struct Resp {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Resp {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

async fn call(addr: std::net::SocketAddr, method: &str, path: &str, headers: &[(&str, String)], body: &[u8]) -> Resp {
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut s, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tcp)).await.unwrap();
    tokio::spawn(conn);
    let mut b = axum::http::Request::builder().method(Method::from_bytes(method.as_bytes()).unwrap()).uri(path);
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        b = b.header("host", addr.to_string());
    }
    for (k, v) in headers {
        b = b.header(*k, v.as_str());
    }
    let r = s.send_request(b.body(http_body_util::Full::new(bytes::Bytes::copy_from_slice(body))).unwrap()).await.unwrap();
    let status = r.status().as_u16();
    let headers = r.headers().clone();
    let body = r.into_body().collect().await.unwrap().to_bytes().to_vec();
    Resp { status, headers, body }
}

fn basic(name: &str) -> (&'static str, String) {
    ("authorization", format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{name}:geheim123"))))
}

fn bad_basic() -> (&'static str, String) {
    ("authorization", format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("Anna:falsch!!")))
}

fn state(db: crate::db::Db, files: crate::files::FileAccess, loopback_only: bool) -> Shared {
    Arc::new(AppState {
        db,
        loopback_only,
        ini_path: None,
        files,
        default_user: "tester".into(),
        ai_user: "KI-Test".into(),
        ai_readonly: false,
        token: None,
        read_token: "lesekey".into(),
        elager_ini: PathBuf::from("/nonexistent/ElageR.ini"),
        settings_locked: None,
        ui: Default::default(),
        chats: Default::default(),
        auth: Arc::new(crate::auth::Auth::new(false, false)),
    })
}

/// Served like `main` does: with the peer address (here loopback).
async fn serve(st: Shared) -> std::net::SocketAddr {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(tcp, crate::api::router(st).into_make_service_with_connect_info::<Peer>()).await });
    addr
}

/// Served without the peer address: the client counts as a network client.
async fn serve_remote(st: Shared) -> std::net::SocketAddr {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(tcp, crate::api::router(st)).await });
    addr
}

async fn add_user(db: &crate::db::Db, name: &str, role: &str) {
    let h = hash_password("geheim123").unwrap();
    crate::auth::create_user(db, &Actor::new("t"), &NewUser { name: name.into(), rolle: Some(serde_json::json!(role)), ..Default::default() }, h).await.unwrap();
}

/// Root `proj` with a file, a repository, a hidden `.local` (like the service's
/// HOME with its settings backups), a project folder with its own repository and
/// a symlink leading outside.
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    outside: PathBuf,
    db: crate::db::Db,
    files: crate::files::FileAccess,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("proj");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".git/config"), "[core]").unwrap();
    std::fs::create_dir_all(root.join(".local/state/elager/backup")).unwrap();
    std::fs::write(root.join(".local/state/elager/backup/ElageR.ini"), "Token=geheim").unwrap();
    std::fs::write(root.join(".local/note.txt"), "privat").unwrap();
    std::fs::write(root.join("a.txt"), "alt").unwrap();
    std::fs::create_dir_all(root.join("board/.git")).unwrap();
    std::fs::write(root.join("board/plan.txt"), "x").unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.txt"), "geheim").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, root.join("out")).unwrap();
    let dbdir = dir.path().join("db");
    std::fs::create_dir_all(&dbdir).unwrap();
    let db = crate::db::test_db(&dbdir).await;
    // the whole root writable unless a test says otherwise
    let (files, warnings) = crate::files::FileAccess::new(std::slice::from_ref(&root), &[]).unwrap().with_dav_writable(std::slice::from_ref(&root));
    assert!(warnings.is_empty(), "{warnings:?}");
    let root = std::fs::canonicalize(&root).unwrap();
    let outside = std::fs::canonicalize(&outside).unwrap();
    Fixture { _dir: dir, root, outside, db, files }
}

#[test]
fn root_names_and_locations() {
    let dir = tempfile::tempdir().unwrap();
    let rel = ["a/Projekte", "b/projekte", "c/KiCad Sachen"];
    for p in rel {
        std::fs::create_dir_all(dir.path().join(p).join("Platine 1")).unwrap();
    }
    let roots_in: Vec<PathBuf> = rel.iter().map(|p| dir.path().join(p)).collect();
    let fa = crate::files::FileAccess::new(&roots_in, &[]).unwrap();
    let names: Vec<String> = roots(&fa).into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, vec!["Projekte", "projekte-2", "KiCad Sachen"]);
    let p = std::fs::canonicalize(dir.path().join("c/KiCad Sachen/Platine 1")).unwrap();
    assert_eq!(location(&fa, &p).as_deref(), Some("/dav/KiCad%20Sachen/Platine%201/"));
    assert_eq!(location(&fa, Path::new("/nowhere")), None);
}

#[test]
fn windows_segments() {
    for bad in ["a:b", "datei.txt:stream", "name.", "name ", "PROGRA~1", "GIT~1", "x~9y"] {
        assert!(windows_bad_segment(bad), "{bad}");
    }
    for ok in ["Platine 1", "~lock.lck", "plan.kicad_sch", "a~b", "v1.2"] {
        assert!(!windows_bad_segment(ok), "{ok}");
    }
    assert!(hidden(".git") && hidden(".DS_Store") && hidden("x.ini") && !hidden("a.txt"));
}

#[test]
fn writable_folders_inside_roots_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    for d in ["root/projects", "root/.local", "other"] {
        std::fs::create_dir_all(dir.path().join(d)).unwrap();
    }
    let fa = crate::files::FileAccess::new(std::slice::from_ref(&root), &[]).unwrap();
    let wanted = [root.join("projects"), root.join(".local"), dir.path().join("other"), root.join("missing")];
    let (fa, warnings) = fa.with_dav_writable(&wanted);
    assert_eq!(fa.dav_writable, vec![std::fs::canonicalize(root.join("projects")).unwrap()]);
    assert_eq!(warnings.len(), 3, "{warnings:?}");
}

#[test]
fn recursive_checks_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("r");
    std::fs::create_dir_all(root.join("p")).unwrap();
    let (fa, _) = crate::files::FileAccess::new(std::slice::from_ref(&root), &[]).unwrap().with_dav_writable(std::slice::from_ref(&root));
    let root = std::fs::canonicalize(&root).unwrap();
    // a path that cannot be located is refused, a missing one has nothing to remove
    assert!(refuse_recursive(&fa, &root, &[".git".into()], Removal::Delete).is_some());
    assert!(refuse_recursive(&fa, &root, &["p".into(), "..".into()], Removal::Delete).is_some());
    assert!(refuse_recursive(&fa, &root, &["neu".into()], Removal::Delete).is_none());
    assert!(refuse_recursive(&fa, &root, &["p".into()], Removal::Delete).is_none());
    assert!(refuse_recursive(&fa, &root, &[], Removal::Delete).is_some());
}

#[test]
fn destination_read_like_dav_server() {
    assert_eq!(destination_segments("/dav/proj/a.txt"), Some(vec!["dav".into(), "proj".into(), "a.txt".into()]).map(|v: Vec<String>| v[1..].to_vec()));
    assert_eq!(destination_segments("http://h/dav/proj/b%20c.txt").unwrap(), vec!["proj".to_string(), "b c.txt".into()]);
    // backslashes, dot segments and encoded dots: the url crate normalises them away
    for d in [
        r"http://h/dav/proj/x\..\..\anders/a.txt",
        "http://h/dav/proj/%2E%2e/%2e%2e/anders/a.txt",
        "http://h/dav/proj/./a.txt",
        "http://h/dav/proj/%2e%2e/anders/a.txt",
        "http://h/dav/proj/x/../../anders/a.txt",
        "/dav/proj/../anders/a.txt",
        "/dav/proj/.git/a",
    ] {
        assert_eq!(destination_segments(d), None, "{d}");
    }
}

#[test]
fn basic_only_encrypted_or_local() {
    use crate::auth::Auth;
    let h = HeaderMap::new();
    let far = Some("192.0.2.9:5000".parse().unwrap());
    let near = Some("127.0.0.1:5000".parse().unwrap());
    assert!(!basic_transport_ok(&Auth::new(false, false), &h, far));
    assert!(!basic_transport_ok(&Auth::new(false, false), &h, None));
    assert!(basic_transport_ok(&Auth::new(false, false), &h, near));
    assert!(basic_transport_ok(&Auth::new(false, true), &h, far));
    // behind the proxy: only through it, and only when it reports https
    assert!(!basic_transport_ok(&Auth::new(true, false), &h, far));
    let mut plain = HeaderMap::new();
    plain.insert("x-forwarded-proto", HeaderValue::from_static("http"));
    assert!(!basic_transport_ok(&Auth::new(true, false), &plain, near));
    // a proxy that says nothing does not count as HTTPS
    assert!(!basic_transport_ok(&Auth::new(true, false), &h, near));
    let mut secure = HeaderMap::new();
    secure.insert("x-forwarded-proto", HeaderValue::from_static("https"));
    assert!(basic_transport_ok(&Auth::new(true, false), &secure, near));
}

#[tokio::test]
async fn no_doc_root_no_dav() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let addr = serve(state(db, Default::default(), true)).await;
    assert_eq!(call(addr, "PROPFIND", "/dav/", &[], b"").await.status, 404);
    assert_eq!(call(addr, "GET", "/dav/x/y", &[], b"").await.status, 404);
}

#[tokio::test]
async fn auth_per_mode_and_right() {
    let f = fixture().await;
    let st = state(f.db.clone(), f.files.clone(), false);
    let addr = serve(st.clone()).await;
    // no users on a network server: reading open as in the API, never writing
    assert_eq!(call(addr, "GET", "/dav/proj/a.txt", &[], b"").await.status, 200);
    let r = call(addr, "PUT", "/dav/proj/x.txt", &[], b"x").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(!f.root.join("x.txt").exists());

    add_user(&f.db, "Root", "admin").await;
    add_user(&f.db, "Anna", "entwickler").await;
    add_user(&f.db, "Lea", "lesen").await;
    st.auth.changed();
    let r = call(addr, "PROPFIND", "/dav/proj/", &[], b"").await;
    assert_eq!(r.status, 401);
    assert!(r.headers.get("www-authenticate").is_some_and(|v| v.to_str().unwrap().starts_with("Basic")), "{:?}", r.headers);
    let r = call(addr, "PROPFIND", "/dav/proj/", &[bad_basic()], b"").await;
    assert_eq!(r.status, 401);
    assert!(r.headers.contains_key("www-authenticate"));
    // read-only role: reads, cannot write
    assert_eq!(call(addr, "GET", "/dav/proj/a.txt", &[basic("Lea")], b"").await.status, 200);
    for (m, p) in [("PUT", "/dav/proj/x.txt"), ("MKCOL", "/dav/proj/neu"), ("DELETE", "/dav/proj/a.txt"), ("LOCK", "/dav/proj/a.txt")] {
        let r = call(addr, m, p, &[basic("Lea")], b"x").await;
        assert_eq!(r.status, 403, "{m} {p}: {}", r.text());
    }
    assert!(f.root.join("a.txt").exists() && !f.root.join("x.txt").exists() && !f.root.join("neu").exists());
    // the right `projekte` writes
    assert_eq!(call(addr, "PUT", "/dav/proj/x.txt", &[basic("Anna")], b"neu").await.status, 201);
    assert_eq!(std::fs::read(f.root.join("x.txt")).unwrap(), b"neu");

    // Basic over plain HTTP from the network: refused with a reason
    let far = serve_remote(st.clone()).await;
    let r = call(far, "GET", "/dav/proj/a.txt", &[basic("Anna")], b"").await;
    assert_eq!(r.status, 403);
    assert!(r.text().contains("HTTPS"), "{}", r.text());
}

#[tokio::test]
async fn local_server_writes_without_login() {
    let f = fixture().await;
    let addr = serve(state(f.db.clone(), f.files.clone(), true)).await;
    assert_eq!(call(addr, "PUT", "/dav/proj/lokal.txt", &[], b"ok").await.status, 201);
    let r = call(addr, "PROPFIND", "/dav/", &[("depth", "1".into())], b"").await;
    assert_eq!(r.status, 207);
    assert!(r.text().contains("<D:href>/dav/proj/</D:href>"), "{}", r.text());
    // the top level itself takes no writes
    assert_eq!(call(addr, "MKCOL", "/dav/neu", &[], b"").await.status, 404);
}

#[tokio::test]
async fn round_trip_put_get_propfind_move_delete() {
    let f = fixture().await;
    let st = state(f.db.clone(), f.files.clone(), false);
    add_user(&f.db, "Root", "admin").await;
    add_user(&f.db, "Anna", "entwickler").await;
    let addr = serve(st).await;
    let a = || vec![basic("Anna")];
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let r = call(addr, "PUT", "/dav/proj/board/neu.bin", &a(), &data).await;
    assert_eq!(r.status, 201, "{}", r.text());
    let r = call(addr, "GET", "/dav/proj/board/neu.bin", &a(), b"").await;
    assert_eq!((r.status, r.body == data), (200, true));
    assert_eq!(r.headers.get("x-content-type-options").unwrap(), "nosniff");

    // overwrite: atomic, permissions kept, no temporary file left
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(f.root.join("a.txt"), std::fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(call(addr, "PUT", "/dav/proj/a.txt", &a(), b"neu").await.status, 204);
        assert_eq!(std::fs::read(f.root.join("a.txt")).unwrap(), b"neu");
        assert_eq!(std::fs::metadata(f.root.join("a.txt")).unwrap().permissions().mode() & 0o777, 0o640);
    }
    let leftovers: Vec<_> = std::fs::read_dir(&f.root).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("elager-tmp")).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    let r = call(addr, "PROPFIND", "/dav/proj/", &[basic("Anna"), ("depth", "1".into())], b"").await;
    assert_eq!(r.status, 207);
    let t = r.text();
    assert!(t.contains("/dav/proj/a.txt") && t.contains("/dav/proj/board/"), "{t}");
    assert!(!t.contains(".git") && !t.contains(".local") && !t.contains("elager-tmp"), "{t}");

    let dest = format!("http://{addr}/dav/proj/board/umbenannt.bin");
    let r = call(addr, "MOVE", "/dav/proj/board/neu.bin", &[basic("Anna"), ("destination", dest)], b"").await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert!(!f.root.join("board/neu.bin").exists() && f.root.join("board/umbenannt.bin").exists());
    let r = call(addr, "COPY", "/dav/proj/a.txt", &[basic("Anna"), ("destination", "/dav/proj/b.txt".into())], b"").await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(call(addr, "MKCOL", "/dav/proj/neuer%20Ordner", &a(), b"").await.status, 201);
    assert!(f.root.join("neuer Ordner").is_dir());
    assert_eq!(call(addr, "DELETE", "/dav/proj/board/umbenannt.bin", &a(), b"").await.status, 204);
    assert_eq!(call(addr, "GET", "/dav/proj/board/umbenannt.bin", &a(), b"").await.status, 404);
    // fake locks for Windows and macOS
    let lock = r#"<?xml version="1.0"?><D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>"#;
    assert_eq!(call(addr, "LOCK", "/dav/proj/a.txt", &a(), lock.as_bytes()).await.status, 200);
    let r = call(addr, "OPTIONS", "/dav/proj/", &a(), b"").await;
    assert!(r.headers.get("dav").is_some_and(|v| v.to_str().unwrap().contains('2')), "{:?}", r.headers);
}

#[tokio::test]
async fn paths_stay_inside_and_hidden_stays_hidden() {
    let f = fixture().await;
    let st = state(f.db.clone(), f.files.clone(), false);
    add_user(&f.db, "Anna", "admin").await;
    let addr = serve(st).await;
    let a = || vec![basic("Anna")];
    // `..`, encoded or not, and hidden entries do not exist for reading
    for p in [
        "/dav/proj/../outside/secret.txt",
        "/dav/proj/%2e%2e/outside/secret.txt",
        "/dav/proj/.git/config",
        "/dav/proj/.local/note.txt",
        "/dav/proj/.local/state/elager/backup/ElageR.ini",
        "/dav/proj/board/.git",
    ] {
        let r = call(addr, "GET", p, &a(), b"").await;
        assert_eq!(r.status, 404, "{p}: {}", r.text());
        assert_eq!(call(addr, "PROPFIND", p, &a(), b"").await.status, 404, "{p}");
    }
    // … and refuse writing
    for (m, p) in [
        ("PUT", "/dav/proj/.git/config"),
        ("PUT", "/dav/proj/.git/hooks/post-checkout"),
        ("PUT", "/dav/proj/.local/x.txt"),
        ("PUT", "/dav/proj/.DS_Store"),
        ("PUT", "/dav/proj/._a.txt"),
        ("MKCOL", "/dav/proj/.hidden"),
        ("DELETE", "/dav/proj/.local"),
        ("DELETE", "/dav/proj/.git"),
        ("PUT", "/dav/proj/../outside/x.txt"),
        ("PUT", "/dav/proj/einstellungen.ini"),
    ] {
        let r = call(addr, m, p, &a(), b"x").await;
        assert_eq!(r.status, 403, "{m} {p}: {}", r.text());
    }
    assert_eq!(std::fs::read_to_string(f.root.join(".git/config")).unwrap(), "[core]");
    assert!(f.root.join(".local/note.txt").exists() && !f.root.join(".DS_Store").exists());
    // the root itself cannot be removed, nothing in it is touched
    assert_eq!(call(addr, "DELETE", "/dav/proj/", &a(), b"").await.status, 403);
    assert_eq!(call(addr, "DELETE", "/dav/proj", &a(), b"").await.status, 403);
    assert!(f.root.join("a.txt").exists());
    // a folder holding a repository (released revisions) is neither moved, deleted nor overwritten
    let r = call(addr, "MOVE", "/dav/proj/board/", &[basic("Anna"), ("destination", "/dav/proj/board2/".into())], b"").await;
    assert_eq!(r.status, 403, "{}", r.text());
    let r = call(addr, "DELETE", "/dav/proj/board/", &a(), b"").await;
    assert_eq!(r.status, 403, "{}", r.text());
    std::fs::create_dir_all(f.root.join("leer")).unwrap();
    let r = call(addr, "COPY", "/dav/proj/leer/", &[basic("Anna"), ("destination", "/dav/proj/board/".into())], b"").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(f.root.join("board/.git").is_dir() && f.root.join("board/plan.txt").exists());
    // Destination outside the root, into another root, hidden, or the top level
    for d in [
        "/dav/proj/../outside/a.txt".to_string(),
        "/dav/anders/a.txt".to_string(),
        "/dav/proj/.git/a.txt".to_string(),
        "/dav/proj/.local/a.txt".to_string(),
        format!("http://{addr}/dav/proj/%2e%2e/a.txt"),
        "/dav/".to_string(),
    ] {
        for m in ["MOVE", "COPY"] {
            let r = call(addr, m, "/dav/proj/a.txt", &[basic("Anna"), ("destination", d.clone())], b"").await;
            assert_eq!(r.status, 403, "{m} → {d}: {}", r.text());
        }
    }
    #[cfg(unix)]
    {
        // a symlink to a folder outside: neither readable nor writable, also as target
        assert_eq!(call(addr, "GET", "/dav/proj/out/secret.txt", &a(), b"").await.status, 404);
        let r = call(addr, "PUT", "/dav/proj/out/evil.txt", &a(), b"x").await;
        assert!(r.status == 403 || r.status == 409, "{}", r.status);
        let r = call(addr, "COPY", "/dav/proj/a.txt", &[basic("Anna"), ("destination", "/dav/proj/out/a.txt".into())], b"").await;
        assert!(!(200..300).contains(&r.status), "{}", r.status);
        let r = call(addr, "PROPFIND", "/dav/proj/out/", &[basic("Anna"), ("depth", "1".into())], b"").await;
        assert_eq!(r.status, 404);
        assert!(!f.outside.join("evil.txt").exists() && !f.outside.join("a.txt").exists());
    }
    assert!(f.root.join("a.txt").exists());
}

/// DNS rebinding: a loopback server takes only loopback Host names; a write with a
/// foreign Origin is refused in every mode.
#[tokio::test]
async fn foreign_host_and_origin_refused() {
    let f = fixture().await;
    let addr = serve(state(f.db.clone(), f.files.clone(), true)).await;
    for m in ["GET", "PROPFIND", "PUT", "DELETE"] {
        let r = call(addr, m, "/dav/proj/a.txt", &[("host", "evil.example:80".into())], b"x").await;
        assert_eq!(r.status, 403, "{m}: {}", r.text());
    }
    let r = call(addr, "PUT", "/dav/proj/a.txt", &[("origin", "http://evil.example".into())], b"x").await;
    assert_eq!(r.status, 403, "{}", r.text());
    // a loopback page on another port may read (like /api), never write
    let r = call(addr, "DELETE", "/dav/proj/a.txt", &[("origin", "http://127.0.0.1:1".into())], b"").await;
    assert_eq!(r.status, 403);
    assert_eq!(std::fs::read(f.root.join("a.txt")).unwrap(), b"alt");
    // the own page writes
    let r = call(addr, "PUT", "/dav/proj/a.txt", &[("origin", format!("http://{addr}"))], b"neu").await;
    assert_eq!(r.status, 204, "{}", r.text());
}

/// The session cookie of the GUI writes only with the own page as Origin.
#[tokio::test]
async fn session_cookie_needs_origin_to_write() {
    let f = fixture().await;
    let st = state(f.db.clone(), f.files.clone(), false);
    add_user(&f.db, "Root", "admin").await;
    add_user(&f.db, "Anna", "entwickler").await;
    let addr = serve(st).await;
    let r = call(addr, "POST", "/api/login", &[("content-type", "application/json".into())], br#"{"name":"Anna","password":"geheim123"}"#).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let cookie = r.headers.get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    assert_eq!(call(addr, "GET", "/dav/proj/a.txt", &[("cookie", cookie.clone())], b"").await.status, 200);
    let r = call(addr, "PUT", "/dav/proj/a.txt", &[("cookie", cookie.clone())], b"x").await;
    assert_eq!(r.status, 403, "{}", r.text());
    let r = call(addr, "PUT", "/dav/proj/a.txt", &[("cookie", cookie), ("origin", format!("http://{addr}"))], b"x").await;
    assert_eq!(r.status, 204, "{}", r.text());
}

/// Writing only below `[Dateien] DavSchreibbar`; without it WebDAV is read-only.
#[tokio::test]
async fn writes_only_below_writable_folders() {
    let f = fixture().await;
    let ro = crate::files::FileAccess::new(std::slice::from_ref(&f.root), &[]).unwrap();
    let addr = serve(state(f.db.clone(), ro, true)).await;
    assert_eq!(call(addr, "GET", "/dav/proj/a.txt", &[], b"").await.status, 200);
    let r = call(addr, "PUT", "/dav/proj/a.txt", &[], b"x").await;
    assert_eq!(r.status, 403);
    assert!(r.text().contains("DavSchreibbar"), "{}", r.text());

    let (board, _) = crate::files::FileAccess::new(std::slice::from_ref(&f.root), &[]).unwrap().with_dav_writable(&[f.root.join("board")]);
    let addr = serve(state(f.db.clone(), board, true)).await;
    assert_eq!(call(addr, "PUT", "/dav/proj/board/neu.txt", &[], b"x").await.status, 201);
    for (m, p, d) in [
        ("PUT", "/dav/proj/x.txt", None),
        ("MKCOL", "/dav/proj/neu", None),
        ("DELETE", "/dav/proj/a.txt", None),
        // the writable folder itself is not removed
        ("DELETE", "/dav/proj/board/", None),
        // moving deletes the source: outside it stays
        ("MOVE", "/dav/proj/a.txt", Some("/dav/proj/board/a.txt")),
        // the target counts
        ("MOVE", "/dav/proj/board/neu.txt", Some("/dav/proj/neu.txt")),
        ("COPY", "/dav/proj/board/neu.txt", Some("/dav/proj/neu.txt")),
    ] {
        let mut h = vec![];
        if let Some(d) = d {
            h.push(("destination", d.to_string()));
        }
        let r = call(addr, m, p, &h, b"x").await;
        assert_eq!(r.status, 403, "{m} {p}: {}", r.text());
        assert!(r.text().contains("nur lesbar") || r.text().contains("Ordner (DavSchreibbar) selbst") || r.text().contains("Repository"), "{m} {p}: {}", r.text());
    }
    assert!(f.root.join("a.txt").exists() && !f.root.join("x.txt").exists() && !f.root.join("neu.txt").exists());
    // copying from a read-only place into the writable folder is fine
    let r = call(addr, "COPY", "/dav/proj/a.txt", &[("destination", "/dav/proj/board/kopie.txt".into())], b"").await;
    assert_eq!(r.status, 201, "{}", r.text());
}

/// Listings leave out symlinks leading outside; DELETE refuses folders with hidden files.
#[tokio::test]
async fn listing_and_delete_with_hidden_entries() {
    let f = fixture().await;
    #[cfg(unix)]
    std::os::unix::fs::symlink(f.root.join("board"), f.root.join("innen")).unwrap();
    std::fs::create_dir_all(f.root.join("mac")).unwrap();
    std::fs::write(f.root.join("mac/teil.txt"), "x").unwrap();
    std::fs::write(f.root.join("mac/.DS_Store"), "x").unwrap();
    let addr = serve(state(f.db.clone(), f.files.clone(), true)).await;
    let r = call(addr, "PROPFIND", "/dav/proj/", &[("depth", "1".into())], b"").await;
    assert_eq!(r.status, 207);
    let t = r.text();
    assert!(!t.contains("/dav/proj/out"), "{t}");
    #[cfg(unix)]
    assert!(t.contains("/dav/proj/innen"), "{t}");
    let r = call(addr, "DELETE", "/dav/proj/mac/", &[], b"").await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains("versteckte"), "{}", r.text());
    assert!(f.root.join("mac/teil.txt").exists() && f.root.join("mac/.DS_Store").exists());
    // overwriting such a folder by MOVE/COPY: refused the same way
    std::fs::create_dir_all(f.root.join("leer")).unwrap();
    let r = call(addr, "COPY", "/dav/proj/leer/", &[("destination", "/dav/proj/mac/".into())], b"").await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(f.root.join("mac/teil.txt").exists());
}

/// A symlink in a read-only folder that leads into a writable one: the link itself
/// is the entry that would change, so it is neither deleted, replaced nor moved.
#[cfg(unix)]
#[tokio::test]
async fn symlink_in_readonly_folder_stays() {
    let f = fixture().await;
    std::fs::create_dir_all(f.root.join("geraete")).unwrap();
    std::os::unix::fs::symlink(f.root.join("board"), f.root.join("geraete/Projekt")).unwrap();
    std::os::unix::fs::symlink(f.root.join("board/plan.txt"), f.root.join("geraete/plan.txt")).unwrap();
    let (fa, _) = crate::files::FileAccess::new(std::slice::from_ref(&f.root), &[]).unwrap().with_dav_writable(&[f.root.join("board")]);
    let addr = serve(state(f.db.clone(), fa, true)).await;
    for (m, p, d) in [
        ("DELETE", "/dav/proj/geraete/Projekt", None),
        ("DELETE", "/dav/proj/geraete/plan.txt", None),
        ("PUT", "/dav/proj/geraete/plan.txt", None),
        ("MOVE", "/dav/proj/geraete/plan.txt", Some("/dav/proj/board/weg.txt")),
        ("MOVE", "/dav/proj/geraete/Projekt", Some("/dav/proj/board/weg")),
    ] {
        let mut h = vec![];
        if let Some(d) = d {
            h.push(("destination", d.to_string()));
        }
        let r = call(addr, m, p, &h, b"neu").await;
        assert_eq!(r.status, 403, "{m} {p}: {}", r.text());
    }
    assert_eq!(std::fs::read_link(f.root.join("geraete/Projekt")).unwrap(), f.root.join("board"));
    assert_eq!(std::fs::read_link(f.root.join("geraete/plan.txt")).unwrap(), f.root.join("board/plan.txt"));
    assert_eq!(std::fs::read(f.root.join("board/plan.txt")).unwrap(), b"x");
    // no temporary file left in the read-only folder
    let names: Vec<String> = std::fs::read_dir(f.root.join("geraete")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    // through the linked folder the writable folder itself is reached: allowed
    assert_eq!(call(addr, "PUT", "/dav/proj/geraete/Projekt/neu.txt", &[], b"x").await.status, 201);
    assert!(f.root.join("board/neu.txt").exists());
}

/// DELETE refuses a folder holding an entry DAV hides (here a symlink leading
/// outside) before removing anything; the listing leaves that entry out.
#[cfg(unix)]
#[tokio::test]
async fn delete_refuses_folder_with_link_outside() {
    let f = fixture().await;
    std::fs::create_dir_all(f.root.join("mix")).unwrap();
    std::fs::write(f.root.join("mix/keep.txt"), "x").unwrap();
    std::os::unix::fs::symlink(&f.outside, f.root.join("mix/raus")).unwrap();
    let addr = serve(state(f.db.clone(), f.files.clone(), true)).await;
    let r = call(addr, "PROPFIND", "/dav/proj/mix/", &[("depth", "1".into())], b"").await;
    assert!(r.text().contains("keep.txt") && !r.text().contains("raus"), "{}", r.text());
    let r = call(addr, "DELETE", "/dav/proj/mix/", &[], b"").await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(f.root.join("mix/keep.txt").exists() && f.outside.join("secret.txt").exists());
}

/// A network server: a foreign Origin cannot write even with valid Basic credentials.
#[tokio::test]
async fn foreign_origin_with_basic_refused() {
    let f = fixture().await;
    add_user(&f.db, "Root", "admin").await;
    add_user(&f.db, "Anna", "entwickler").await;
    let addr = serve(state(f.db.clone(), f.files.clone(), false)).await;
    let evil = ("origin", "https://evil.example".to_string());
    let r = call(addr, "PUT", "/dav/proj/fremd.txt", &[basic("Anna"), evil.clone()], b"x").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(!f.root.join("fremd.txt").exists());
    // a foreign page does not read either (as for /api); without Origin the user writes
    assert_eq!(call(addr, "GET", "/dav/proj/a.txt", &[basic("Anna"), evil], b"").await.status, 403);
    assert_eq!(call(addr, "PUT", "/dav/proj/fremd.txt", &[basic("Anna")], b"x").await.status, 201);
}

fn lock_url(path: &str) -> String {
    format!("/api/folder-lock?path={}", utf8_percent_encode(path, percent_encoding::NON_ALPHANUMERIC))
}

fn json(r: &Resp) -> serde_json::Value {
    serde_json::from_slice(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.text()))
}

/// Project folder locks: taken, shown and released over `/api/folder-lock` with
/// the DAV credentials (Basic); while held, every DAV write into the folder by
/// anyone else answers 423 with the holder – also with the token.
#[tokio::test]
async fn folder_locks_over_api_and_dav() {
    let f = fixture().await;
    std::fs::create_dir_all(f.root.join("Netzteil/sub")).unwrap();
    std::fs::write(f.root.join("Netzteil/a.kicad_pcb"), "alt").unwrap();
    std::fs::create_dir_all(f.root.join("Frei")).unwrap();
    let mut s = (*state(f.db.clone(), f.files.clone(), false)).clone();
    s.token = Some("tok".into());
    let st = Arc::new(s);
    add_user(&f.db, "Root", "admin").await;
    add_user(&f.db, "Anna", "entwickler").await;
    add_user(&f.db, "Ben", "entwickler").await;
    add_user(&f.db, "Lea", "lesen").await;
    st.auth.changed();
    let addr = serve(st).await;
    let token = ("authorization", "Bearer tok".to_string());
    let url = lock_url("/dav/proj/Netzteil/");

    // free at first; no credentials: 401 with the Basic challenge, as JSON
    let r = call(addr, "GET", &url, &[basic("Ben")], b"").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!((json(&r)["locked"].as_bool(), json(&r)["path"].as_str()), (Some(false), Some("/dav/proj/Netzteil/")));
    let r = call(addr, "POST", &url, &[], b"").await;
    assert_eq!(r.status, 401);
    assert!(r.headers.contains_key("www-authenticate") && json(&r)["error"].is_string(), "{}", r.text());
    // only users with the right `projekte` take a lock; the token has no user
    assert_eq!(call(addr, "POST", &url, &[basic("Lea")], b"").await.status, 403);
    assert_eq!(call(addr, "POST", &url, &[token.clone()], b"").await.status, 403);

    // Anna locks (a path inside the folder counts for the folder); again: the same lock
    let r = call(addr, "POST", &lock_url("/dav/proj/Netzteil/sub"), &[basic("Anna")], b"").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = json(&r);
    assert_eq!((v["new"].as_bool(), v["lock"]["user"].as_str(), v["lock"]["path"].as_str()), (Some(true), Some("Anna"), Some("/dav/proj/Netzteil/")));
    let r = call(addr, "POST", &url, &[basic("Anna")], b"").await;
    assert_eq!((r.status, json(&r)["new"].as_bool()), (200, Some(false)), "{}", r.text());
    // Ben: 423 with the holder
    let r = call(addr, "POST", &url, &[basic("Ben")], b"").await;
    assert_eq!(r.status, 423, "{}", r.text());
    assert_eq!(json(&r)["lock"]["user"].as_str(), Some("Anna"));
    assert!(json(&r)["error"].as_str().unwrap().contains("Anna"), "{}", r.text());
    let r = call(addr, "GET", &url, &[basic("Ben")], b"").await;
    assert_eq!((json(&r)["locked"].as_bool(), json(&r)["mine"].as_bool(), json(&r)["may_release"].as_bool()), (Some(true), Some(false), Some(false)));

    // every DAV write into the folder by Ben or the token: 423 naming Anna
    let lockinfo = r#"<?xml version="1.0"?><D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>"#;
    let proppatch = r#"<?xml version="1.0"?><D:propertyupdate xmlns:D="DAV:"><D:set><D:prop><x:a xmlns:x="urn:x">1</x:a></D:prop></D:set></D:propertyupdate>"#;
    let dest = |p: &str| ("destination", format!("http://{addr}{p}"));
    let writes: Vec<(&str, &str, Option<(&str, String)>, &[u8])> = vec![
        ("PUT", "/dav/proj/Netzteil/a.kicad_pcb", None, b"neu"),
        ("PUT", "/dav/proj/Netzteil/sub/neu.txt", None, b"neu"),
        ("MKCOL", "/dav/proj/Netzteil/neu", None, b""),
        ("DELETE", "/dav/proj/Netzteil/a.kicad_pcb", None, b""),
        ("DELETE", "/dav/proj/Netzteil", None, b""),
        ("PROPPATCH", "/dav/proj/Netzteil/a.kicad_pcb", None, proppatch.as_bytes()),
        ("LOCK", "/dav/proj/Netzteil/a.kicad_pcb", None, lockinfo.as_bytes()),
        ("MOVE", "/dav/proj/Netzteil/a.kicad_pcb", Some(dest("/dav/proj/Frei/a.kicad_pcb")), b""),
        ("MOVE", "/dav/proj/Netzteil", Some(dest("/dav/proj/Frei/Netzteil")), b""),
        ("MOVE", "/dav/proj/Frei", Some(dest("/dav/proj/Netzteil/Frei")), b""),
        ("COPY", "/dav/proj/a.txt", Some(dest("/dav/proj/Netzteil/a.txt")), b""),
    ];
    for who in [basic("Ben"), token.clone()] {
        for (m, p, d, body) in &writes {
            let mut h = vec![who.clone()];
            h.extend(d.clone());
            let r = call(addr, m, p, &h, body).await;
            assert_eq!(r.status, 423, "{m} {p} by {}: {}", who.1, r.text());
            assert!(r.text().contains("Anna"), "{}", r.text());
        }
    }
    assert_eq!(std::fs::read(f.root.join("Netzteil/a.kicad_pcb")).unwrap(), b"alt");
    assert!(!f.root.join("Netzteil/neu").exists() && !f.root.join("Netzteil/sub/neu.txt").exists() && f.root.join("Frei").is_dir());
    // reading stays open, also copying out; other folders stay writable
    assert_eq!(call(addr, "GET", "/dav/proj/Netzteil/a.kicad_pcb", &[basic("Ben")], b"").await.status, 200);
    let r = call(addr, "COPY", "/dav/proj/Netzteil/a.kicad_pcb", &[basic("Ben"), dest("/dav/proj/Frei/kopie.kicad_pcb")], b"").await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(call(addr, "PUT", "/dav/proj/Frei/b.txt", &[basic("Ben")], b"b").await.status, 201);
    // the holder writes
    assert_eq!(call(addr, "PUT", "/dav/proj/Netzteil/a.kicad_pcb", &[basic("Anna")], b"anna").await.status, 204);

    // release: not Ben; Anna yes; again: nothing to release
    let r = call(addr, "DELETE", &url, &[basic("Ben")], b"").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(json(&r)["error"].as_str().unwrap().contains("Anna"));
    let r = call(addr, "DELETE", &url, &[basic("Anna")], b"").await;
    assert_eq!((r.status, json(&r)["released"].as_bool()), (200, Some(true)), "{}", r.text());
    let r = call(addr, "DELETE", &url, &[basic("Anna")], b"").await;
    assert_eq!((r.status, json(&r)["released"].as_bool()), (200, Some(false)), "{}", r.text());
    assert_eq!(call(addr, "PUT", "/dav/proj/Netzteil/a.kicad_pcb", &[basic("Ben")], b"ben").await.status, 204);

    // an administrator and the token release someone else's lock
    assert_eq!(call(addr, "POST", &url, &[basic("Ben")], b"").await.status, 200);
    let r = call(addr, "GET", &url, &[basic("Root")], b"").await;
    assert_eq!(json(&r)["may_release"].as_bool(), Some(true));
    let r = call(addr, "DELETE", &url, &[basic("Root")], b"").await;
    assert_eq!((r.status, json(&r)["released"].as_bool()), (200, Some(true)), "{}", r.text());
    assert_eq!(call(addr, "POST", &url, &[basic("Ben")], b"").await.status, 200);
    let r = call(addr, "DELETE", &url, &[token.clone()], b"").await;
    assert_eq!((r.status, json(&r)["released"].as_bool()), (200, Some(true)), "{}", r.text());

    // the list for the GUI
    assert_eq!(call(addr, "POST", &url, &[basic("Anna")], b"").await.status, 200);
    let r = call(addr, "GET", "/api/folder-locks", &[token.clone()], b"").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(json(&r).as_array().map(|a| a.len()), Some(1));

    // paths that are no project folder
    for (p, status) in [("/dav/proj/", 409), ("/dav/", 409), ("/dav/proj/fehlt", 404), ("/dav/proj/.git", 404), ("/api/x", 400)] {
        let r = call(addr, "GET", &lock_url(p), &[basic("Anna")], b"").await;
        assert_eq!(r.status, status, "{p}: {}", r.text());
    }
    assert_eq!(call(addr, "GET", "/api/folder-lock", &[basic("Anna")], b"").await.status, 400);
    // PUT refreshes the holder's lock; other methods are not offered
    assert_eq!(call(addr, "PUT", &url, &[basic("Anna")], b"").await.status, 200);
    assert_eq!(call(addr, "PATCH", &url, &[basic("Anna")], b"").await.status, 405);
}

/// KiCad on a mounted share takes the lock with its lock files `~<file>.lck` and
/// gives it back when the last one is gone; others (also their KiCad) get 423;
/// the holder's client keeps working (LOCK/UNLOCK, PROPPATCH, temp file + MOVE);
/// a release in ElagER removes stale lock files.
#[tokio::test]
async fn kicad_lock_files_take_and_release_the_lock() {
    let f = fixture().await;
    std::fs::create_dir_all(f.root.join("Netzteil/sub")).unwrap();
    std::fs::write(f.root.join("Netzteil/Netzteil.kicad_pcb"), "alt").unwrap();
    let mut s = (*state(f.db.clone(), f.files.clone(), false)).clone();
    s.token = Some("tok".into());
    let st = Arc::new(s);
    add_user(&f.db, "Root", "admin").await;
    add_user(&f.db, "Anna", "entwickler").await;
    add_user(&f.db, "Ben", "entwickler").await;
    st.auth.changed();
    let addr = serve(st).await;
    let token = ("authorization", "Bearer tok".to_string());
    let url = lock_url("/dav/proj/Netzteil/");
    let holder = |r: &Resp| json(r)["lock"]["user"].as_str().map(str::to_string);
    let dest = |p: &str| ("destination", format!("http://{addr}{p}"));
    let pro = "/dav/proj/Netzteil/~Netzteil.kicad_pro.lck";
    let sch = "/dav/proj/Netzteil/sub/~Netzteil.kicad_sch.lck";
    let pcb = "/dav/proj/Netzteil/~Netzteil.kicad_pcb.lck";
    let body = br#"{"hostname":"werkbank","username":"anna"}"#;

    // a lock file that is not written (precondition fails) leaves no lock
    let r = call(addr, "PUT", pro, &[basic("Anna"), ("if-match", "\"gibt-es-nicht\"".into())], body).await;
    assert_eq!(r.status, 412, "{}", r.text());
    assert_eq!(json(&call(addr, "GET", &url, &[basic("Anna")], b"").await)["locked"].as_bool(), Some(false));

    // KiCad opens the project: the lock files lock the folder for Anna (again: the same lock)
    assert_eq!(call(addr, "PUT", pro, &[basic("Anna")], body).await.status, 201);
    let r = call(addr, "GET", &url, &[basic("Ben")], b"").await;
    assert_eq!((holder(&r).as_deref(), json(&r)["mine"].as_bool()), (Some("Anna"), Some(false)), "{}", r.text());
    assert_eq!(call(addr, "PUT", sch, &[basic("Anna")], body).await.status, 201);

    // Ben's KiCad (and the token) cannot create a lock file or write: 423 naming Anna
    let lockinfo = r#"<?xml version="1.0"?><D:lockinfo xmlns:D="DAV:"><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockinfo>"#;
    for who in [basic("Ben"), token.clone()] {
        for (m, p, extra, b) in [
            ("PUT", pcb, None, &body[..]),
            ("LOCK", pcb, None, lockinfo.as_bytes()),
            ("PUT", "/dav/proj/Netzteil/Netzteil.kicad_pcb", None, b"ben"),
            ("DELETE", pro, None, b""),
            ("COPY", "/dav/proj/a.txt", Some(dest(pcb)), b""),
        ] {
            let mut h = vec![who.clone()];
            h.extend(extra);
            let r = call(addr, m, p, &h, b).await;
            assert_eq!(r.status, 423, "{m} {p} by {}: {}", who.1, r.text());
            assert!(r.text().contains("Anna"), "{}", r.text());
        }
    }
    assert!(!f.root.join("Netzteil/~Netzteil.kicad_pcb.lck").exists());
    assert!(f.root.join("Netzteil/~Netzteil.kicad_pro.lck").exists());

    // Anna's mount keeps working: LOCK/UNLOCK, PROPPATCH, temp file renamed over the board
    let r = call(addr, "LOCK", "/dav/proj/Netzteil/Netzteil.kicad_pcb", &[basic("Anna")], lockinfo.as_bytes()).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let token_hdr = r.headers.get("lock-token").map(|v| v.to_str().unwrap().to_string()).unwrap();
    let r = call(addr, "UNLOCK", "/dav/proj/Netzteil/Netzteil.kicad_pcb", &[basic("Anna"), ("lock-token", token_hdr)], b"").await;
    assert_eq!(r.status, 204, "{}", r.text());
    let proppatch = r#"<?xml version="1.0"?><D:propertyupdate xmlns:D="DAV:"><D:set><D:prop><x:a xmlns:x="urn:x">1</x:a></D:prop></D:set></D:propertyupdate>"#;
    // (dead properties are not stored on this file system: 501, as without a lock)
    let r = call(addr, "PROPPATCH", "/dav/proj/Netzteil/Netzteil.kicad_pcb", &[basic("Anna")], proppatch.as_bytes()).await;
    assert_ne!(r.status, 423, "{}", r.text());
    assert_eq!(call(addr, "PUT", "/dav/proj/Netzteil/Netzteil.kicad_pcb-tmp", &[basic("Anna")], b"neu").await.status, 201);
    let r = call(
        addr,
        "MOVE",
        "/dav/proj/Netzteil/Netzteil.kicad_pcb-tmp",
        &[basic("Anna"), dest("/dav/proj/Netzteil/Netzteil.kicad_pcb"), ("overwrite", "T".into())],
        b"",
    )
    .await;
    assert_eq!(r.status, 204, "{}", r.text());
    assert_eq!(std::fs::read(f.root.join("Netzteil/Netzteil.kicad_pcb")).unwrap(), b"neu");
    // a lock file renamed into place (MOVE target) counts as created
    assert_eq!(call(addr, "PUT", "/dav/proj/Netzteil/lck-tmp", &[basic("Anna")], body).await.status, 201);
    assert_eq!(call(addr, "MOVE", "/dav/proj/Netzteil/lck-tmp", &[basic("Anna"), dest(pcb)], b"").await.status, 201);

    // KiCad closes: the lock stays while a lock file is left, and goes with the last
    assert_eq!(call(addr, "DELETE", pro, &[basic("Anna")], b"").await.status, 204);
    assert_eq!(call(addr, "DELETE", pcb, &[basic("Anna")], b"").await.status, 204);
    assert_eq!(holder(&call(addr, "GET", &url, &[basic("Anna")], b"").await).as_deref(), Some("Anna"));
    let r = call(addr, "MOVE", sch, &[basic("Anna"), dest("/dav/proj/Netzteil/sub/alt.txt")], b"").await;
    assert_eq!(r.status, 201, "{}", r.text());
    assert_eq!(json(&call(addr, "GET", &url, &[basic("Anna")], b"").await)["locked"].as_bool(), Some(false));

    // now Ben's KiCad gets it; Anna writing is refused
    assert_eq!(call(addr, "PUT", pcb, &[basic("Ben")], body).await.status, 201);
    assert_eq!(call(addr, "PUT", "/dav/proj/Netzteil/Netzteil.kicad_pcb", &[basic("Anna")], b"x").await.status, 423);
    // Ben's KiCad crashes: the administrator releases, the stale lock file goes too
    std::fs::write(f.root.join("Netzteil/sub/~Netzteil.kicad_sch.lck"), body).unwrap();
    let r = call(addr, "DELETE", &url, &[basic("Root")], b"").await;
    assert_eq!((r.status, json(&r)["released"].as_bool()), (200, Some(true)), "{}", r.text());
    assert!(!f.root.join("Netzteil/~Netzteil.kicad_pcb.lck").exists() && !f.root.join("Netzteil/sub/~Netzteil.kicad_sch.lck").exists());
    assert!(f.root.join("Netzteil/Netzteil.kicad_pcb").exists() && f.root.join("Netzteil/sub/alt.txt").exists());
    assert_eq!(call(addr, "PUT", "/dav/proj/Netzteil/Netzteil.kicad_pcb", &[basic("Anna")], b"anna").await.status, 204);

    // the token's lock file locks nothing (no user)
    assert_eq!(call(addr, "PUT", pro, &[token.clone()], body).await.status, 201);
    assert_eq!(json(&call(addr, "GET", &url, &[basic("Anna")], b"").await)["locked"].as_bool(), Some(false));
}

/// A locked folder below a nested writable folder is not removed or moved with a
/// parent, nor written through a symlink from a free folder; Basic over plain
/// HTTP from the network is refused for the lock API too.
#[tokio::test]
async fn folder_lock_nested_symlink_and_transport() {
    let f = fixture().await;
    std::fs::create_dir_all(f.root.join("x/y/P")).unwrap();
    std::fs::write(f.root.join("x/y/P/a.txt"), "alt").unwrap();
    std::fs::create_dir_all(f.root.join("Frei")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(f.root.join("x/y/P"), f.root.join("Frei/link")).unwrap();
    let (files, w) = f.files.clone().with_dav_writable(&[f.root.join("x/y")]);
    assert!(w.is_empty(), "{w:?}");
    let st = state(f.db.clone(), files, false);
    add_user(&f.db, "Root", "admin").await;
    add_user(&f.db, "Anna", "entwickler").await;
    add_user(&f.db, "Ben", "entwickler").await;
    let addr = serve(st.clone()).await;
    let r = call(addr, "POST", &lock_url("/dav/proj/x/y/P"), &[basic("Anna")], b"").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(json(&r)["lock"]["path"].as_str(), Some("/dav/proj/x/y/P/"));
    let r = call(addr, "DELETE", "/dav/proj/x", &[basic("Ben")], b"").await;
    assert_eq!(r.status, 423, "{}", r.text());
    let r = call(addr, "MOVE", "/dav/proj/x", &[basic("Ben"), ("destination", format!("http://{addr}/dav/proj/Frei/x"))], b"").await;
    assert_eq!(r.status, 423, "{}", r.text());
    #[cfg(unix)]
    {
        let r = call(addr, "PUT", "/dav/proj/Frei/link/neu.txt", &[basic("Ben")], b"x").await;
        assert_eq!(r.status, 423, "{}", r.text());
        assert!(!f.root.join("x/y/P/neu.txt").exists());
    }
    assert!(f.root.join("x/y/P/a.txt").exists());
    // KiCad lock files of the nested project P do not count for the outer folder x
    assert_eq!(call(addr, "PUT", "/dav/proj/x/y/P/~P.kicad_pro.lck", &[basic("Anna")], b"{}").await.status, 201);
    assert_eq!(call(addr, "PUT", "/dav/proj/x/~x.kicad_pro.lck", &[basic("Ben")], b"{}").await.status, 201);
    assert_eq!(json(&call(addr, "GET", &lock_url("/dav/proj/x"), &[basic("Ben")], b"").await)["lock"]["user"].as_str(), Some("Ben"));
    assert_eq!(call(addr, "DELETE", "/dav/proj/x/~x.kicad_pro.lck", &[basic("Ben")], b"").await.status, 204);
    assert_eq!(json(&call(addr, "GET", &lock_url("/dav/proj/x"), &[basic("Ben")], b"").await)["locked"].as_bool(), Some(false));
    // a release of x would not touch P's lock file either
    assert_eq!(call(addr, "POST", &lock_url("/dav/proj/x"), &[basic("Ben")], b"").await.status, 200);
    assert_eq!(call(addr, "DELETE", &lock_url("/dav/proj/x"), &[basic("Root")], b"").await.status, 200);
    assert!(f.root.join("x/y/P/~P.kicad_pro.lck").exists());
    // a lock file directly in a writable folder locks nothing
    assert_eq!(call(addr, "PUT", "/dav/proj/~frei.lck", &[basic("Ben")], b"{}").await.status, 201);
    let all = crate::domain::folderlocks::list(&st.db, &st.files).await.unwrap();
    assert_eq!(all.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), vec!["P"]);
    // Basic over plain HTTP from the network: refused before anything else
    let far = serve_remote(st).await;
    let r = call(far, "POST", &lock_url("/dav/proj/x/y/P"), &[basic("Ben")], b"").await;
    assert_eq!(r.status, 403, "{}", r.text());
    assert!(json(&r)["error"].as_str().unwrap().contains("HTTPS"), "{}", r.text());
}

/// The lock API with a session: a change needs the page's own Origin (CSRF).
#[tokio::test]
async fn folder_lock_session_needs_origin() {
    let f = fixture().await;
    std::fs::create_dir_all(f.root.join("Netzteil")).unwrap();
    let st = state(f.db.clone(), f.files.clone(), false);
    add_user(&f.db, "Root", "admin").await;
    add_user(&f.db, "Anna", "entwickler").await;
    let addr = serve(st).await;
    let r = call(addr, "POST", "/api/login", &[("content-type", "application/json".into())], br#"{"name":"Anna","password":"geheim123"}"#).await;
    let cookie = r.headers.get("set-cookie").unwrap().to_str().unwrap().split(';').next().unwrap().to_string();
    let url = lock_url("/dav/proj/Netzteil");
    assert_eq!(call(addr, "POST", &url, &[("cookie", cookie.clone())], b"").await.status, 403);
    assert_eq!(call(addr, "POST", &url, &[("cookie", cookie.clone()), ("origin", "https://evil.example".into())], b"").await.status, 403);
    let r = call(addr, "POST", &url, &[("cookie", cookie.clone()), ("origin", format!("http://{addr}"))], b"").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let r = call(addr, "GET", &url, &[("cookie", cookie.clone())], b"").await;
    assert_eq!((json(&r)["mine"].as_bool(), json(&r)["may_release"].as_bool()), (Some(true), Some(true)));
    // released from the GUI (session with its own Origin)
    assert_eq!(call(addr, "DELETE", &url, &[("cookie", cookie.clone())], b"").await.status, 403);
    let r = call(addr, "DELETE", &url, &[("cookie", cookie), ("origin", format!("http://{addr}"))], b"").await;
    assert_eq!((r.status, json(&r)["released"].as_bool()), (200, Some(true)), "{}", r.text());
}

/// `/api/files/dav` names the project file for the link helper (`elager://kicad?url=…`).
#[tokio::test]
async fn files_dav_names_the_project_file() {
    let f = fixture().await;
    let dir = f.root.join("Mein Netzteil");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Netzteil.kicad_sch"), "(kicad_sch)").unwrap();
    std::fs::write(dir.join("Netzteil.kicad_pro"), "{}").unwrap();
    std::fs::write(dir.join("~Netzteil.kicad_pro.lck"), "").unwrap();
    let addr = serve(state(f.db.clone(), f.files.clone(), true)).await;
    let q = |p: &Path| format!("/api/files/dav?path={}", url::form_urlencoded::byte_serialize(p.to_string_lossy().as_bytes()).collect::<String>());
    let r = call(addr, "GET", &q(&dir), &[], b"").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(json(&r)["path"], "/dav/proj/Mein%20Netzteil/");
    assert_eq!(json(&r)["project"], "/dav/proj/Mein%20Netzteil/Netzteil.kicad_pro");
    // a folder without KiCad project
    let r = call(addr, "GET", &q(&f.root.join("board")), &[], b"").await;
    assert_eq!((json(&r)["path"].as_str(), json(&r)["project"].as_str()), (Some("/dav/proj/board/"), None));
    // outside the shared folders: nothing
    let r = call(addr, "GET", &q(&f.outside), &[], b"").await;
    assert!(json(&r)["path"].is_null() && json(&r)["project"].is_null(), "{}", r.text());
}

/// A variant is served read-only at `/dav/@varianten/<id>/<Name>/`: the head
/// of its branch, never the project folder (main line); every write is
/// refused, also where the folder itself is writable; the project view gets
/// the path and the address from `/api/projects/<id>/variants/<Name>/snapshot`.
#[tokio::test]
async fn variant_view_read_only() {
    if !crate::githttp::testutil::git_available() {
        return;
    }
    std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    let f = fixture().await;
    let git = |dir: &Path, args: &[&str]| {
        let o = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=T", "-c", "user.email=t@x"]).args(args).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    };
    let folder = f.root.join("Amp");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("liesmich.txt"), "Hauptlinie").unwrap();
    crate::gitrepo::init(&folder, "Test", "host", "Start").await.unwrap();
    let id = crate::domain::projects::create(&f.db, &Actor::new("t"), crate::data! {"bezeichnung" => "Amp", "handbuch" => folder.to_string_lossy().into_owned()})
        .await
        .unwrap();
    let nv = crate::domain::variants::NewVariant { name: "RPI".into(), base: None, display_name: None };
    crate::domain::variants::create(&f.db, &Actor::new("t"), id, &folder, &nv).await.unwrap();
    let clone = f.outside.join("klon");
    git(&f.outside, &["clone", "-q", &folder.to_string_lossy(), &clone.to_string_lossy()]);
    git(&clone, &["checkout", "-q", "variante/RPI"]);
    std::fs::write(clone.join("liesmich.txt"), "Variante RPI").unwrap();
    git(&clone, &["commit", "-qam", "RPI"]);
    git(&clone, &["push", "-q", "origin", "variante/RPI"]);
    let files = f.files.clone().with_snapshots(&f.outside.join("cache"));
    let addr = serve(state(f.db.clone(), files, true)).await;

    let r = call(addr, "GET", &format!("/api/projects/{id}/variants/rpi/snapshot"), &[], b"").await;
    assert_eq!(r.status, 200, "{}", r.text());
    let j: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
    assert_eq!(j["line"], "RPI");
    assert_eq!(j["dav"], format!("/dav/@varianten/{id}/RPI/"));
    let path = PathBuf::from(j["path"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(path.join("liesmich.txt")).unwrap(), "Variante RPI");

    let base = format!("/dav/@varianten/{id}/RPI");
    let r = call(addr, "GET", &format!("{base}/liesmich.txt"), &[], b"").await;
    assert_eq!((r.status, r.text()), (200, "Variante RPI".to_string()));
    // `@` percent-encoded, the name in another case
    let r = call(addr, "GET", &format!("/dav/%40varianten/{id}/rpi/liesmich.txt"), &[], b"").await;
    assert_eq!((r.status, r.text()), (200, "Variante RPI".to_string()));
    let r = call(addr, "PROPFIND", &format!("{base}/"), &[("depth", "1".into())], b"").await;
    assert_eq!(r.status, 207, "{}", r.text());
    assert!(r.text().contains("liesmich.txt"), "{}", r.text());
    // the main line stays the folder's
    let r = call(addr, "GET", "/dav/proj/Amp/liesmich.txt", &[], b"").await;
    assert_eq!(r.text(), "Hauptlinie");
    for (m, p) in [("PUT", format!("{base}/neu.txt")), ("DELETE", format!("{base}/liesmich.txt")), ("MKCOL", format!("{base}/x")), ("LOCK", format!("{base}/liesmich.txt"))] {
        let r = call(addr, m, &p, &[], b"x").await;
        assert_eq!(r.status, 403, "{m} {p}: {}", r.text());
    }
    assert!(!path.join("neu.txt").exists());
    for p in [format!("/dav/@varianten/{id}/BPI/"), "/dav/@varianten/".to_string(), format!("/dav/@varianten/{id}/RPI/.git/config"), "/dav/@varianten/9999/RPI/".to_string()] {
        assert_eq!(call(addr, "GET", &p, &[], b"").await.status, 404, "{p}");
    }
}
