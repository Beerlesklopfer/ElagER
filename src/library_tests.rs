// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tests of the library repository: setup and git smart HTTP over real HTTP
//! (in-process server, ephemeral port) with the real `git` program.

use super::*;
use crate::api::AppState;
use crate::auth::{hash_password, NewUser};
use crate::domain::Actor;
use base64::Engine;
use std::sync::Arc;

fn git_available() -> bool {
    std::process::Command::new(crate::gitrepo::program()).arg("--version").output().is_ok_and(|o| o.status.success())
}

/// The git client of a test: no user or system configuration, no credential
/// helper, never a prompt.
async fn git(home: &Path, dir: &Path, args: &[&str]) -> (bool, String) {
    let o = tokio::process::Command::new(crate::gitrepo::program())
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "credential.helper=", "-c", "protocol.version=2"])
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", home.join("gitconfig"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

fn state(db: crate::db::Db, files: crate::files::FileAccess) -> Shared {
    Arc::new(AppState {
        db,
        // a network server: login decides, not "this computer"
        loopback_only: false,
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
        auth: Arc::new(crate::auth::Auth::new(false, false)),
    })
}

/// Served like `main` does: with the peer address (loopback, so Basic is allowed over HTTP).
async fn serve(st: Shared) -> std::net::SocketAddr {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(tcp, crate::api::router(st).into_make_service_with_connect_info::<Peer>()).await });
    addr
}

async fn add_user(db: &crate::db::Db, name: &str, role: &str) {
    let h = hash_password("geheim123").unwrap();
    crate::auth::create_user(db, &Actor::new("t"), &NewUser { name: name.into(), rolle: Some(serde_json::json!(role)), ..Default::default() }, h).await.unwrap();
}

async fn get(addr: std::net::SocketAddr, path: &str, auth: Option<&str>) -> (u16, axum::http::HeaderMap, String) {
    use http_body_util::BodyExt;
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut s, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tcp)).await.unwrap();
    tokio::spawn(conn);
    let mut b = axum::http::Request::builder().method("GET").uri(path).header("host", addr.to_string());
    if let Some(user) = auth {
        b = b.header("authorization", format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:geheim123"))));
    }
    let r = s.send_request(b.body(http_body_util::Empty::<bytes::Bytes>::new()).unwrap()).await.unwrap();
    let status = r.status().as_u16();
    let headers = r.headers().clone();
    let body = r.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

struct Fixture {
    dir: tempfile::TempDir,
    lib: Library,
    addr: std::net::SocketAddr,
}

impl Fixture {
    fn home(&self) -> PathBuf {
        let h = self.dir.path().join("home");
        std::fs::create_dir_all(&h).unwrap();
        h
    }
    fn url(&self, user: &str) -> String {
        format!("http://{user}:geheim123@{}{URL_PATH}", self.addr)
    }
}

/// A library folder with files, set up, served; users Anna (entwickler: may
/// push) and Lea (lesen: may only read).
async fn fixture() -> Option<Fixture> {
    fixture_with(|_| {}).await
}

/// [`fixture`] with the served library adjusted (time limit, size limit).
async fn fixture_with(adjust: impl FnOnce(&mut Library)) -> Option<Fixture> {
    if !git_available() {
        eprintln!("git fehlt – Test übersprungen");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let libdir = dir.path().join("srv/library");
    std::fs::create_dir_all(libdir.join("3d")).unwrap();
    std::fs::write(libdir.join("README.md"), "Eigene Bibliotheken\n").unwrap();
    std::fs::write(libdir.join("3d/model.txt"), "kein echtes Modell\n").unwrap();
    std::fs::create_dir_all(libdir.join(".ssh")).unwrap();
    std::fs::write(libdir.join(".ssh/id_ed25519"), "privat").unwrap();
    std::fs::write(libdir.join(".env"), "TOKEN=x").unwrap();
    std::fs::write(libdir.join("3d/ElageR.ini"), "Token=geheim").unwrap();
    std::fs::write(libdir.join("teile.sqlite"), "db").unwrap();
    let mut lib = setup(&libdir).await.unwrap();
    adjust(&mut lib);
    let dbdir = dir.path().join("db");
    std::fs::create_dir_all(&dbdir).unwrap();
    let db = crate::db::test_db(&dbdir).await;
    add_user(&db, "Root", "admin").await;
    add_user(&db, "Anna", "entwickler").await;
    add_user(&db, "Lea", "lesen").await;
    let mut files = crate::files::FileAccess::default();
    files.library = Some(lib.clone());
    let addr = serve(state(db, files)).await;
    Some(Fixture { dir, lib, addr })
}

#[tokio::test]
async fn setup_imports_existing_files_once() {
    let Some(f) = fixture().await else { return };
    let lib = &f.lib;
    assert_eq!(lib.bare, lib.checkout.parent().unwrap().join("library.git"));
    // the files stay, and are the first commit in the bare repository
    assert_eq!(std::fs::read_to_string(lib.checkout.join("README.md")).unwrap(), "Eigene Bibliotheken\n");
    let ls = must(&lib.bare, &["ls-tree", "-r", "--name-only", "main"], None, TIMEOUT).await.unwrap().text();
    assert!(ls.lines().any(|l| l == "README.md") && ls.lines().any(|l| l == "3d/model.txt"), "{ls}");
    assert!(ls.lines().any(|l| l == ".gitignore"), "{ls}");
    // hidden entries and settings/database files are not handed out, but stay in the folder
    for p in [".ssh/id_ed25519", ".env", "3d/ElageR.ini", "teile.sqlite"] {
        assert!(!ls.lines().any(|l| l == p), "{p} must not be imported: {ls}");
        assert!(lib.checkout.join(p).is_file(), "{p} stays");
    }
    assert_eq!(must(&lib.bare, &["config", "receive.maxInputSize"], None, TIMEOUT).await.unwrap().text(), BODY_MAX.to_string());
    assert_eq!(must(&lib.checkout, &["config", "core.symlinks"], None, TIMEOUT).await.unwrap().text(), "false");
    assert_eq!(lib.status().state, "ok");
    let author = must(&lib.bare, &["log", "-1", "--format=%an", "main"], None, TIMEOUT).await.unwrap().text();
    assert_eq!(author, "ElageR");
    for k in ["receive.denyNonFastForwards", "receive.denyDeletes"] {
        assert_eq!(must(&lib.bare, &["config", k], None, TIMEOUT).await.unwrap().text(), "true", "{k}");
    }
    // a second start changes nothing and keeps a local file that is not committed
    std::fs::write(lib.checkout.join("notiz.txt"), "lokal").unwrap();
    let again = setup(&lib.checkout).await.unwrap();
    assert_eq!(again.bare, lib.bare);
    assert_eq!(must(&lib.bare, &["rev-list", "--count", "main"], None, TIMEOUT).await.unwrap().text(), "1");
    assert_eq!(std::fs::read_to_string(lib.checkout.join("notiz.txt")).unwrap(), "lokal");
}

#[tokio::test]
async fn setup_keeps_files_when_repository_exists() {
    let Some(f) = fixture().await else { return };
    // the checkout is lost (e.g. restored from a backup without .git): history
    // comes back, files there stay as they are
    std::fs::remove_dir_all(f.lib.checkout.join(".git")).unwrap();
    std::fs::remove_file(f.lib.checkout.join("3d/model.txt")).unwrap();
    std::fs::write(f.lib.checkout.join("README.md"), "geändert").unwrap();
    setup(&f.lib.checkout).await.unwrap();
    assert_eq!(std::fs::read_to_string(f.lib.checkout.join("README.md")).unwrap(), "geändert");
    assert!(f.lib.checkout.join("3d/model.txt").is_file(), "missing files are restored");
    assert_eq!(must(&f.lib.bare, &["rev-list", "--count", "main"], None, TIMEOUT).await.unwrap().text(), "1");
}

#[test]
fn only_smart_http_endpoints() {
    let g = Method::GET;
    let p = Method::POST;
    // git gets the query in its canonical form only
    assert_eq!(endpoint(&g, "/git/library.git/info/refs", Some("service=git-upload-pack")), Some(("/info/refs", "service=git-upload-pack", Service::UploadPack)));
    assert_eq!(endpoint(&g, "/git/library.git/info/refs", Some("service=git-receive-pack")), Some(("/info/refs", "service=git-receive-pack", Service::ReceivePack)));
    assert_eq!(endpoint(&p, "/git/library.git/git-upload-pack", None), Some(("/git-upload-pack", "", Service::UploadPack)));
    assert_eq!(endpoint(&p, "/git/library.git/git-receive-pack", None), Some(("/git-receive-pack", "", Service::ReceivePack)));
    for (m, path, q) in [
        (&g, "/git/library.git/info/refs", None),
        (&g, "/git/library.git/info/refs", Some("service=git-evil")),
        // repeated or extra parameters: git would read another service than the one checked
        (&g, "/git/library.git/info/refs", Some("service=git-upload-pack&service=git-receive-pack")),
        (&g, "/git/library.git/info/refs", Some("service=git-receive-pack&service=git-upload-pack")),
        (&g, "/git/library.git/info/refs", Some("service=git-upload-pack&x=1")),
        (&g, "/git/library.git/info/refs", Some("x=1&service=git-upload-pack")),
        (&p, "/git/library.git/git-upload-pack", Some("service=git-receive-pack")),
        (&g, "/git/library.git/HEAD", None),
        (&g, "/git/library.git/config", None),
        (&g, "/git/library.git/objects/info/packs", None),
        (&g, "/git/library.git/../library.git/info/refs", Some("service=git-upload-pack")),
        (&g, "/git/library.git/%2e%2e/info/refs", Some("service=git-upload-pack")),
        (&g, "/git/other.git/info/refs", Some("service=git-upload-pack")),
        (&g, "/git/library.git/git-upload-pack", None),
        (&p, "/git/library.git/info/refs", Some("service=git-upload-pack")),
        (&p, "/git/library.git/git-upload-pack/../../x", None),
    ] {
        assert_eq!(endpoint(m, path, q), None, "{m} {path} {q:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn http_auth_and_paths() {
    let Some(f) = fixture().await else { return };
    // without login: 401 with a Basic challenge, so `git clone` asks
    let (st, h, _) = get(f.addr, "/git/library.git/info/refs?service=git-upload-pack", None).await;
    assert_eq!(st, 401);
    assert!(h.get("www-authenticate").and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("Basic realm=\"ElageR\"")), "{h:?}");
    // with login: the ref advertisement
    let (st, h, body) = get(f.addr, "/git/library.git/info/refs?service=git-upload-pack", Some("Lea")).await;
    assert_eq!(st, 200, "{body}");
    assert_eq!(h.get("content-type").unwrap(), "application/x-git-upload-pack-advertisement");
    // a reader does not even get the push advertisement
    let (st, _, _) = get(f.addr, "/git/library.git/info/refs?service=git-receive-pack", Some("Lea")).await;
    assert_eq!(st, 403);
    // nothing else of the repository, nothing outside it
    for p in [
        "/git/library.git/config",
        "/git/library.git/HEAD",
        "/git/library.git/info/refs",
        "/git/library.git/../library.git/config",
        "/git/library.git/%2e%2e/%2e%2e/db/elager.sqlite",
        "/git/library/README.md",
    ] {
        let (st, _, body) = get(f.addr, p, Some("Anna")).await;
        assert_eq!(st, 404, "{p}: {body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn clone_push_rights_and_fast_forward() {
    let Some(f) = fixture().await else { return };
    let home = f.home();
    let work = f.dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    // Lea clones (read right is enough)
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Lea"), "lea"]).await;
    assert!(ok, "{out}");
    assert!(work.join("lea/README.md").is_file());
    // … but may not push
    let lea = work.join("lea");
    std::fs::write(lea.join("lea.txt"), "x").unwrap();
    git(&home, &lea, &["add", "-A"]).await;
    git(&home, &lea, &["commit", "-q", "-m", "Lea"]).await;
    let (ok, out) = git(&home, &lea, &["push", "-q", "origin", "main"]).await;
    assert!(!ok, "push without the right must fail: {out}");
    assert!(!f.lib.checkout.join("lea.txt").exists());
    // a wrong password is refused
    let bad = format!("http://Anna:falsch@{}{URL_PATH}", f.addr);
    let (ok, _) = git(&home, &work, &["clone", "-q", &bad, "bad"]).await;
    assert!(!ok);
    // Anna clones twice, pushes from the first: the server checkout follows
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Anna"), "anna"]).await;
    assert!(ok, "{out}");
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Anna"), "anna2"]).await;
    assert!(ok, "{out}");
    let anna = work.join("anna");
    std::fs::create_dir_all(anna.join("sym")).unwrap();
    std::fs::write(anna.join("sym/neu.txt"), "neues Symbol").unwrap();
    git(&home, &anna, &["add", "-A"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "Neues Symbol"]).await;
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "main"]).await;
    assert!(ok, "{out}");
    assert_eq!(std::fs::read_to_string(f.lib.checkout.join("sym/neu.txt")).unwrap(), "neues Symbol");
    // a big push (git sends it chunked, without Content-Length)
    let mut x: u64 = 0x2545_f491_4f6c_dd1d;
    let big: Vec<u8> = (0..3 * 1024 * 1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    std::fs::write(anna.join("sym/gross.bin"), &big).unwrap();
    git(&home, &anna, &["add", "-A"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "Großes Modell"]).await;
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "main"]).await;
    assert!(ok, "{out}");
    assert_eq!(std::fs::read(f.lib.checkout.join("sym/gross.bin")).unwrap(), big);
    // the push is in the reflog under Anna's name
    let log = must(&f.lib.bare, &["log", "-g", "-1", "--format=%gn", "main"], None, TIMEOUT).await.unwrap().text();
    assert_eq!(log, "Anna");
    // the second clone is behind: a forced push would throw the commit away
    let anna2 = work.join("anna2");
    std::fs::write(anna2.join("anders.txt"), "y").unwrap();
    git(&home, &anna2, &["add", "-A"]).await;
    git(&home, &anna2, &["commit", "-q", "-m", "Anders"]).await;
    let (ok, out) = git(&home, &anna2, &["push", "-q", "--force", "origin", "main"]).await;
    assert!(!ok, "non-fast-forward must be refused: {out}");
    // deleting the branch neither
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", ":main"]).await;
    assert!(!ok, "deleting main must be refused: {out}");
    assert_eq!(std::fs::read_to_string(f.lib.checkout.join("sym/neu.txt")).unwrap(), "neues Symbol");
    assert!(!f.lib.checkout.join("anders.txt").exists());
    // after pulling, the second clone may push again
    let (ok, out) = git(&home, &anna2, &["pull", "-q", "--rebase", "origin", "main"]).await;
    assert!(ok, "{out}");
    let (ok, out) = git(&home, &anna2, &["push", "-q", "origin", "main"]).await;
    assert!(ok, "{out}");
    assert!(f.lib.checkout.join("anders.txt").is_file());
}

#[tokio::test]
async fn absent_without_library() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let addr = serve(state(db, crate::files::FileAccess::default())).await;
    let (st, _, _) = get(addr, "/git/library.git/info/refs?service=git-upload-pack", None).await;
    assert_eq!(st, 404);
}

#[test]
fn refused_locations() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    for d in ["lib", "lib/sub", "proj", "home", "etc", "dav/projects"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let f = Forbidden {
        doc_roots: vec![base.join("lib"), base.join("proj")],
        project_root: Some(base.join("proj")),
        dav_writable: vec![base.join("dav/projects")],
        protected: vec![base.join("home"), base.join("etc")],
    };
    // the library may itself be a shared folder (WebDAV shows it), or a new one
    assert_eq!(check_location(&base.join("lib"), &f), Ok(()));
    assert_eq!(check_location(&base.join("neu/library"), &f), Ok(()));
    assert_eq!(check_location(&base.join("lib/sub"), &f), Ok(()));
    // never a folder that holds others, nor one in or around the writable/project folders
    for bad in [base.to_path_buf(), base.join("proj"), base.join("proj/x"), base.join("dav"), base.join("dav/projects"), base.join("dav/projects/lib"), base.join("home"), base.join("etc"), PathBuf::from("/")] {
        let e = check_location(&bad, &f).expect_err(&bad.display().to_string());
        assert!(e.starts_with("Bibliothek "), "{e}");
    }
}

#[tokio::test]
async fn failed_update_is_reported() {
    let Some(f) = fixture().await else { return };
    let home = f.home();
    let work = f.dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Anna"), "anna"]).await;
    assert!(ok, "{out}");
    let anna = work.join("anna");
    // someone put a file of the same name into the server's folder by hand
    std::fs::write(f.lib.checkout.join("konflikt.txt"), "von Hand").unwrap();
    std::fs::write(anna.join("konflikt.txt"), "gepusht").unwrap();
    git(&home, &anna, &["add", "-A"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "Konflikt"]).await;
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "main"]).await;
    assert!(ok, "the repository takes the push: {out}");
    let st = f.lib.status();
    assert_eq!(st.state, "behind");
    assert!(st.error.as_deref().is_some_and(|e| e.contains("im Weg")), "{st:?}");
    assert_eq!(std::fs::read_to_string(f.lib.checkout.join("konflikt.txt")).unwrap(), "von Hand", "nothing overwritten");
    // cleared up by hand (and a stale lock from an aborted update): the next update catches up
    std::fs::remove_file(f.lib.checkout.join("konflikt.txt")).unwrap();
    let lock = f.lib.checkout.join(".git/index.lock");
    std::fs::write(&lock, "").unwrap();
    std::fs::File::options().write(true).open(&lock).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(3600)).unwrap();
    let head = update_checkout(&f.lib).await.unwrap();
    let st = f.lib.status();
    assert_eq!((st.state, st.error.as_deref(), st.head.as_deref()), ("ok", None, Some(head.as_str())));
    assert_eq!(std::fs::read_to_string(f.lib.checkout.join("konflikt.txt")).unwrap(), "gepusht");
    assert!(!lock.exists());
}

/// Processes of this test's git http-backend (and its children): they carry its
/// GIT_PROJECT_ROOT in their environment.
#[cfg(target_os = "linux")]
fn git_processes(root: &Path) -> usize {
    let needle = format!("GIT_PROJECT_ROOT={}", root.display());
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().chars().all(|c| c.is_ascii_digit()))
        .filter(|e| std::fs::read(e.path().join("environ")).is_ok_and(|env| env.split(|b| *b == 0).any(|v| v == needle.as_bytes())))
        .count()
}

#[cfg(target_os = "linux")]
async fn wait_for(mut cond: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    cond()
}

/// A push whose body never completes: after the time limit git and receive-pack are gone.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn timeout_kills_the_whole_group() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Some(f) = fixture_with(|l| l.timeout = Duration::from_secs(2)).await else { return };
    let root = f.lib.bare.parent().unwrap().to_path_buf();
    let mut tcp = tokio::net::TcpStream::connect(f.addr).await.unwrap();
    let auth = base64::engine::general_purpose::STANDARD.encode("Anna:geheim123");
    let head = format!(
        "POST {URL_PATH}/git-receive-pack HTTP/1.1\r\nHost: {}\r\nAuthorization: Basic {auth}\r\nContent-Type: application/x-git-receive-pack-request\r\nContent-Length: 100000\r\n\r\n",
        f.addr
    );
    tcp.write_all(head.as_bytes()).await.unwrap();
    tcp.write_all(b"0000").await.unwrap();
    assert!(wait_for(|| git_processes(&root) > 0).await, "git did not start");
    // the connection stays open, the body never ends: the deadline ends it
    let mut resp = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(15), tcp.read_to_end(&mut resp)).await;
    let resp = String::from_utf8_lossy(&resp);
    assert!(resp.starts_with("HTTP/1.1 504"), "{resp}");
    assert!(wait_for(|| git_processes(&root) == 0).await, "git processes left: {}", git_processes(&root));
}

/// A push over the size limit is cut off: no new state, no processes left.
#[tokio::test(flavor = "multi_thread")]
async fn too_big_push_is_cut_off() {
    let Some(f) = fixture_with(|l| l.body_max = 1024 * 1024).await else { return };
    let home = f.home();
    let work = f.dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Anna"), "anna"]).await;
    assert!(ok, "{out}");
    let anna = work.join("anna");
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    let big: Vec<u8> = (0..3 * 1024 * 1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect();
    std::fs::write(anna.join("gross.bin"), &big).unwrap();
    git(&home, &anna, &["add", "-A"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "Zu groß"]).await;
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "main"]).await;
    assert!(!ok, "a push over the limit must fail: {out}");
    assert!(!f.lib.checkout.join("gross.bin").exists());
    assert_eq!(must(&f.lib.bare, &["rev-list", "--count", "main"], None, TIMEOUT).await.unwrap().text(), "1");
    #[cfg(target_os = "linux")]
    {
        let root = f.lib.bare.parent().unwrap().to_path_buf();
        assert!(wait_for(|| git_processes(&root) == 0).await, "git processes left");
    }
}
