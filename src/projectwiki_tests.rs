// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tests of the project wiki: names and rendering, then over real HTTP
//! (in-process server, ephemeral port) against a project folder with git.

use super::*;
use crate::api::Shared;
use crate::domain::wiki::{relative_path, render, ProjectLinks, Resolver};
use crate::githttp::isolated;
use crate::githttp::testutil::{add_user, git_available, serve, state};
use serde_json::json;

#[test]
fn page_names() {
    for (raw, want) in [("index", "index"), ("index.md", "index"), (" Löten.MD ", "Löten"), ("Platine/Bestückung", "Platine/Bestückung"), ("a b/c-d_e (2)", "a b/c-d_e (2)")] {
        assert_eq!(clean_page(raw).unwrap(), want, "{raw}");
    }
    for bad in [
        "", ".md", "../x", "a/../b", "..", ".hidden", "a/.git/x", "/abs", "a//b", "a/", "a\\b", "C:x", "a|b", "a?b", "a#b", "a%b", "[x]", "x.", "a /b", "con", "Nul.txt", "~x",
        "bilder/x", "BILDER/x", "a/b/c/d/e/f",
    ] {
        assert!(clean_page(bad).is_err(), "{bad:?}");
    }
    assert!(clean_page(&"x".repeat(COMPONENT_MAX)).is_ok());
    assert!(clean_page(&"x".repeat(COMPONENT_MAX + 1)).is_err());
    // the page "bilder" itself is fine, only the folder is for pictures
    assert!(clean_page("bilder").is_ok());
    assert!(clean_file("bilder/a.png").is_ok());
    for bad in ["../a.png", "bilder/.x.png", "a\\b.png", "bilder//a.png", ".env"] {
        assert!(clean_file(bad).is_err(), "{bad:?}");
    }
    assert_eq!(image_mime("bilder/A.PNG"), Some("image/png"));
    assert_eq!(image_mime("x.jpeg"), Some("image/jpeg"));
    assert_eq!(image_mime("x.svg"), None);
    assert_eq!(image_mime("x.html"), None);
    assert_eq!(title_of("index"), "Start");
    assert_eq!(title_of("Platine/Bestückung"), "Bestückung");
    assert_eq!(base_of(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert!(clean_commit("abc").is_err() && clean_commit("HEAD~1").is_err() && clean_commit("0123456789ab").is_ok());
    // what the wiki writes is never left out of a commit (elager-cli: withheld_import)
    assert!(!crate::gitpaths::withheld_import("wiki/index.md") && !crate::gitpaths::withheld_import("wiki/bilder/a.png"));
}

#[test]
fn relative_paths() {
    assert_eq!(relative_path("", "Seite.md").as_deref(), Some("Seite.md"));
    assert_eq!(relative_path("a/b", "../c.md#x").as_deref(), Some("a/c.md"));
    assert_eq!(relative_path("a", "./bilder/x%20y.png").as_deref(), Some("a/bilder/x y.png"));
    for bad in ["../x.md", "/etc/passwd", "javascript:alert(1)", "https://x/y.md", "a\\b.md", "%2e%2e/%2e%2e/x", "", "#x"] {
        assert_eq!(relative_path("", bad), None, "{bad}");
    }
}

fn resolver(version: Option<i64>) -> Resolver {
    Resolver {
        project: Some(ProjectLinks { id: 7, dir: "Platine".into(), pages: vec!["index".into(), "Platine/Bestückung".into(), "Löten".into()], version, commit: None }),
        ..Default::default()
    }
}

#[test]
fn rendering_inside_the_wiki() {
    let r = render(
        "[[Löten]] [[löten|klein]] [[Fehlt]] [x](Bestückung.md) [y](../index.md#a) [z](../../raus.md) [w](javascript:alert(1)) <script>alert(1)</script>\n\n![Bild](bilder/a.png) ![b](../../../etc/x.png) ![c](https://fremd/x.png) ![d](x.svg)",
        &resolver(None),
    );
    let h = &r.html;
    assert!(h.contains(r##"data-target="Löten" href="#/projects/7?wiki=L%C3%B6ten""##), "{h}");
    // ignoring case, the label kept
    assert!(h.contains(r##"data-label="klein""##) && h.contains("?wiki=L%C3%B6ten\">klein</a>"), "{h}");
    // a missing page is marked and links to where it is created
    assert!(h.contains(r##"class="wiki missing" data-wiki="seite" data-target="Fehlt""##) && h.contains("?wiki=Fehlt"), "{h}");
    // relative links stay as written (the editor writes them back), resolved against the page's folder
    assert!(h.contains(r##"href="Bestückung.md" data-wikipage="Platine/Bestückung""##), "{h}");
    assert!(h.contains(r##"href="../index.md#a" data-wikipage="index""##), "{h}");
    // leaving wiki/ and javascript: are no links
    assert!(!h.contains("raus.md") && !h.contains("javascript:"), "{h}");
    assert!(h.contains("&lt;script&gt;") && !h.contains("<script"), "{h}");
    // pictures of the wiki load from the authenticated endpoint, others never
    assert!(h.contains(r##"<img src="/api/projects/7/wiki/files/Platine/bilder/a.png" alt="Bild""##), "{h}");
    assert!(!h.contains("etc/x.png") && !h.contains("<img src=\"https://fremd") && !h.contains("x.svg\""), "{h}");
    assert!(r.lossy.contains(&"link") && r.lossy.contains(&"image"), "{:?}", r.lossy);
    // an older state: pictures from its tag
    let h = render("![a](bilder/a.png)", &resolver(Some(3))).html;
    assert!(h.contains("/api/projects/7/wiki/files/Platine/bilder/a.png?version=3"), "{h}");
    // the knowledge base is unchanged: relative links are text there
    let h = render("[x](Seite.md) [[Löten]]", &Resolver::default()).html;
    assert!(!h.contains("Seite.md") && h.contains("#/knowledge?new="), "{h}");
}

struct Fixture {
    _dir: tempfile::TempDir,
    folder: PathBuf,
    id: i64,
    addr: std::net::SocketAddr,
    st: Shared,
}

struct Resp {
    status: u16,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Resp {
    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

async fn send(addr: std::net::SocketAddr, method: &str, path: &str, token: Option<&str>, body: Option<(Vec<u8>, &str)>) -> Resp {
    use http_body_util::BodyExt;
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut s, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tcp)).await.unwrap();
    tokio::spawn(conn);
    let mut b = axum::http::Request::builder().method(method).uri(path).header("host", addr.to_string());
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    let data = match body {
        Some((d, ct)) => {
            b = b.header("content-type", ct);
            d
        }
        None => Vec::new(),
    };
    let r = s.send_request(b.body(http_body_util::Full::new(bytes::Bytes::from(data))).unwrap()).await.unwrap();
    let status = r.status().as_u16();
    let headers = r.headers().clone();
    let body = r.into_body().collect().await.unwrap().to_bytes().to_vec();
    Resp { status, headers, body }
}

impl Fixture {
    async fn token(&self, user: &str) -> String {
        let body = json!({"name": user, "password": "geheim123", "client": "PC-T"}).to_string().into_bytes();
        let r = send(self.addr, "POST", "/api/cli/login", None, Some((body, "application/json"))).await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.json()["token"].as_str().unwrap().to_string()
    }
    async fn call(&self, method: &str, path: &str, user: &str, body: Option<serde_json::Value>) -> Resp {
        let t = self.token(user).await;
        let body = body.map(|b| (b.to_string().into_bytes(), "application/json"));
        send(self.addr, method, &format!("/api/projects/{}/wiki{path}", self.id), Some(&t), body).await
    }
    async fn get(&self, path: &str, user: &str) -> Resp {
        self.call("GET", path, user, None).await
    }
    async fn save(&self, user: &str, name: &str, md: &str, base: Option<&str>) -> Resp {
        self.call("PUT", "/page", user, Some(json!({"name": name, "markdown": md, "base": base}))).await
    }
    async fn image(&self, user: &str, name: &str, data: &[u8]) -> Resp {
        let t = self.token(user).await;
        send(self.addr, "POST", &format!("/api/projects/{}/wiki/images?name={name}", self.id), Some(&t), Some((data.to_vec(), "application/octet-stream"))).await
    }
    async fn git(&self, args: &[&str]) -> String {
        crate::gitrepo::run_env(&self.folder, args, None, crate::gitrepo::TIMEOUT, &isolated()).await.unwrap().text()
    }
    async fn init_repo(&self) {
        crate::domain::revisions::init_repo(&self.st.db, &Actor::new("t"), self.id, &self.folder).await.unwrap();
    }
}

/// A project folder `Netzteil` directly below the project root (a lockable
/// folder); users Anna and Ben (entwickler) and Lea (lesen).
async fn fixture() -> Option<Fixture> {
    if !git_available() {
        eprintln!("git fehlt – Test übersprungen");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    let folder = docs.join("projects/Netzteil");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("Netzteil.kicad_pro"), "{}").unwrap();
    let (mut files, w) = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projects")).with_dav_writable(&[]);
    assert!(w.is_empty(), "{w:?}");
    files.project_git = true;
    let folder = std::fs::canonicalize(&folder).unwrap();
    let dbdir = dir.path().join("db");
    std::fs::create_dir_all(&dbdir).unwrap();
    let db = crate::db::test_db(&dbdir).await;
    for (n, r) in [("Root", "admin"), ("Anna", "entwickler"), ("Ben", "entwickler"), ("Lea", "lesen")] {
        add_user(&db, n, r).await;
    }
    let id = crate::domain::projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Netzteil", "handbuch" => folder.to_string_lossy().into_owned()}).await.unwrap();
    let st = state(db, files);
    let addr = serve(st.clone()).await;
    Some(Fixture { _dir: dir, folder, id, addr, st })
}

/// Without repository: read-only with the hint; then pages are written,
/// changed, renamed and deleted, each as one commit by the user; a stale base
/// is refused with 409; reading needs a login, writing the right `projekte`.
#[tokio::test(flavor = "multi_thread")]
async fn write_commit_history_conflict() {
    let Some(f) = fixture().await else { return };
    let o = f.get("", "Anna").await.json();
    assert_eq!((o["folder"].as_bool(), o["repo"].as_bool(), o["writable"].as_bool(), o["can_init_repo"].as_bool()), (Some(true), Some(false), Some(false), Some(true)), "{o}");
    assert!(o["readonly"].as_str().unwrap().contains("Repository anlegen"), "{o}");
    assert_eq!(f.get("", "Lea").await.json()["can_init_repo"], false);
    let r = f.save("Anna", "index", "# Start", None).await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(!f.folder.join("wiki").exists());
    f.init_repo().await;

    // a new page
    let r = f.save("Anna", "index", "# Netzteil\n\nSiehe [[Aufbau]].", None).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = r.json();
    let c1 = v["commit"].as_str().unwrap().to_string();
    assert_eq!(std::fs::read_to_string(f.folder.join("wiki/index.md")).unwrap(), "# Netzteil\n\nSiehe [[Aufbau]].");
    assert_eq!(f.git(&["log", "-1", "--format=%an|%s"]).await, "Anna|Wiki: index angelegt");
    assert_eq!(f.git(&["rev-parse", "HEAD"]).await, c1);
    // only the page went into the commit, the tree is clean
    assert_eq!(f.git(&["show", "--name-only", "--format=", "HEAD"]).await, "wiki/index.md");
    assert!(crate::gitrepo::changes(&f.folder).await.unwrap().is_empty());

    // reading: any login; the link to the missing page is marked
    let p = f.get("/page?name=index", "Lea").await.json();
    assert_eq!(p["exists"], true);
    let base = p["base"].as_str().unwrap().to_string();
    assert_eq!(base, base_of(b"# Netzteil\n\nSiehe [[Aufbau]]."));
    assert!(p["html"].as_str().unwrap().contains("wiki missing"), "{p}");
    let r = send(f.addr, "GET", &format!("/api/projects/{}/wiki/page?name=index", f.id), None, None).await;
    assert_eq!(r.status, 401);
    // a page that is not there yet
    let p = f.get("/page?name=Aufbau", "Lea").await.json();
    assert_eq!((p["exists"].as_bool(), p["base"].is_null()), (Some(false), true), "{p}");
    // writing needs projekte
    assert_eq!(f.save("Lea", "Aufbau", "x", None).await.status, 403);

    // a new page that exists meanwhile, a stale base: 409, nothing written
    let r = f.save("Ben", "index", "fremd", None).await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains("gibt es schon"), "{}", r.text());
    let r = f.save("Ben", "index", "fremd", Some(&base_of(b"anders"))).await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains("inzwischen geändert") && r.text().contains("Anna"), "{}", r.text());
    assert!(std::fs::read_to_string(f.folder.join("wiki/index.md")).unwrap().starts_with("# Netzteil"));

    // with the right base
    let r = f.save("Ben", "index", "# Netzteil\n\nNeu.", Some(&base)).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let base2 = r.json()["base"].as_str().unwrap().to_string();
    assert_eq!(f.git(&["log", "-1", "--format=%an|%s"]).await, "Ben|Wiki: index geändert");
    // the same content again: no commit
    let r = f.save("Ben", "index", "# Netzteil\n\nNeu.", Some(&base2)).await;
    assert_eq!(r.json()["unchanged"], true, "{}", r.text());
    assert_eq!(f.git(&["log", "-1", "--format=%an|%s"]).await, "Ben|Wiki: index geändert");

    // history and an old state
    let h = f.get("/history?name=index", "Lea").await.json();
    let h = h.as_array().unwrap();
    assert_eq!(h.len(), 2, "{h:?}");
    assert_eq!((h[0]["author"].as_str(), h[1]["author"].as_str()), (Some("Ben"), Some("Anna")));
    let old = f.get(&format!("/page?name=index&commit={c1}"), "Lea").await.json();
    assert_eq!(old["markdown"], "# Netzteil\n\nSiehe [[Aufbau]].", "{old}");
    assert_eq!(f.get("/page?name=index&commit=HEAD", "Lea").await.status, 400);
    assert_eq!(f.get("/page?name=index&commit=0123456789abcdef", "Lea").await.status, 404);

    // subfolder page, rename, delete
    assert_eq!(f.save("Anna", "Platine/Aufbau", "Text", None).await.status, 200);
    let b = base_of(b"Text");
    let r = f.call("POST", "/rename", "Anna", Some(json!({"name": "Platine/Aufbau", "to": "Aufbau", "base": b}))).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(f.folder.join("wiki/Aufbau.md").is_file() && !f.folder.join("wiki/Platine/Aufbau.md").exists());
    assert_eq!(f.git(&["log", "-1", "--format=%s"]).await, "Wiki: Platine/Aufbau → Aufbau umbenannt");
    let r = f.call("POST", "/rename", "Anna", Some(json!({"name": "Aufbau", "to": "index", "base": b}))).await;
    assert_eq!(r.status, 409, "{}", r.text());
    // renaming and deleting never act blind
    let r = f.call("POST", "/rename", "Anna", Some(json!({"name": "Aufbau", "to": "Neu"}))).await;
    assert_eq!(r.status, 400, "{}", r.text());
    assert_eq!(f.call("DELETE", "/page?name=Aufbau", "Anna", None).await.status, 400);
    let pages = f.get("", "Lea").await.json();
    let names: Vec<&str> = pages["pages"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["index", "Aufbau"], "start page first");
    let r = f.call("DELETE", &format!("/page?name=Aufbau&base={}", base_of(b"x")), "Anna", None).await;
    assert_eq!(r.status, 409, "stale base: {}", r.text());
    let r = f.call("DELETE", &format!("/page?name=Aufbau&base={b}"), "Anna", None).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(!f.folder.join("wiki/Aufbau.md").exists());
    assert_eq!(f.git(&["log", "-1", "--format=%s"]).await, "Wiki: Aufbau gelöscht");
    assert!(f.git(&["ls-files", "wiki"]).await.lines().eq(["wiki/index.md"]));
    assert!(crate::gitrepo::changes(&f.folder).await.unwrap().is_empty());
}

/// Unsafe names and symlinks are refused; nothing is written outside `wiki/`.
#[tokio::test(flavor = "multi_thread")]
async fn path_safety() {
    let Some(f) = fixture().await else { return };
    f.init_repo().await;
    // the .gitignore ElagER writes keeps the wiki in (elager-cli pushes it with the project)
    for p in ["wiki/index.md", "wiki/Platine/Aufbau.md", "wiki/bilder/a.png"] {
        let o = crate::gitrepo::run_env(&f.folder, &["check-ignore", "-q", "--no-index", p], None, crate::gitrepo::TIMEOUT, &isolated()).await.unwrap();
        assert!(!o.ok, "{p} ignored");
    }
    for bad in ["../Netzteil", "../../x", ".git/config", "a/.hidden", "bilder/x", "x\\y", "a/b/c/d/e/f"] {
        let r = f.save("Anna", bad, "x", None).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.text());
    }
    assert_eq!(f.get("/page?name=../Netzteil.kicad_pro", "Lea").await.status, 400);
    assert_eq!(f.get("/files/..%2FNetzteil.kicad_pro", "Lea").await.status, 400);
    assert_eq!(f.get("/files/Netzteil.kicad_pro", "Lea").await.status, 400, "only pictures");
    #[cfg(unix)]
    {
        let outside = f.folder.parent().unwrap().join("draussen");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, f.folder.join("wiki")).unwrap();
        let r = f.save("Anna", "index", "x", None).await;
        assert_eq!(r.status, 409, "{}", r.text());
        assert!(r.text().contains("symbolischer Link"), "{}", r.text());
        assert!(std::fs::read_dir(&outside).unwrap().next().is_none(), "written through the link");
        assert_eq!(f.get("", "Lea").await.json()["pages"].as_array().map(Vec::len), Some(0));
    }
}

/// The folder's lock: someone else's → 423 naming them; the writer's own
/// (GUI, no workstation) → written; the writer's own from a workstation
/// (elager-cli checkout) → 423; without a lock it is held only during the write.
#[tokio::test(flavor = "multi_thread")]
async fn lock_rules() {
    let Some(f) = fixture().await else { return };
    f.init_repo().await;
    let (db, fa) = (&f.st.db, &f.st.files);
    folderlocks::acquire(db, fa, &f.folder, "Ben", None).await.unwrap();
    let r = f.save("Anna", "index", "x", None).await;
    assert_eq!(r.status, 423, "{}", r.text());
    assert!(r.text().contains("Ben"), "{}", r.text());
    assert!(!f.folder.join("wiki/index.md").exists());
    let o = f.get("", "Anna").await.json();
    assert_eq!(o["lock"]["user"], "Ben", "{o}");
    // Ben's own lock (no workstation): he writes, the lock stays his
    let r = f.save("Ben", "index", "von Ben", None).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(folderlocks::of_project(db, fa, f.id).await.unwrap().unwrap().user, "Ben");
    folderlocks::release(db, fa, &f.folder, &folderlocks::Releaser::Admin("t".into()), false).await.unwrap();
    // checked out by Anna on a workstation: not even she writes here
    let claim = folderlocks::Claim { user: "Anna".into(), workstation: Some("PC-3".into()), ..Default::default() };
    folderlocks::acquire_claim(db, fa, &f.folder, &claim).await.unwrap();
    let r = f.save("Anna", "index", "x", Some(&base_of(b"von Ben"))).await;
    assert_eq!(r.status, 423, "{}", r.text());
    assert!(r.text().contains("PC-3") && r.text().contains("ausgecheckt"), "{}", r.text());
    folderlocks::release(db, fa, &f.folder, &folderlocks::Releaser::Admin("t".into()), false).await.unwrap();
    // free: taken for the write, released after
    let r = f.save("Anna", "index", "von Anna", Some(&base_of(b"von Ben"))).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(folderlocks::of_project(db, fa, f.id).await.unwrap().is_none(), "lock left behind");
    // a failed write leaves no lock either
    let r = f.save("Anna", "index", "x", Some(&base_of(b"alt"))).await;
    assert_eq!(r.status, 409);
    assert!(folderlocks::of_project(db, fa, f.id).await.unwrap().is_none());
}

/// A frozen project is read-only; an older revision shows the wiki of its tag.
#[tokio::test(flavor = "multi_thread")]
async fn frozen_and_versions() {
    let Some(f) = fixture().await else { return };
    f.init_repo().await;
    assert_eq!(f.save("Anna", "index", "Stand A", None).await.status, 200);
    let png = tiny_png();
    let r = f.image("Anna", "a.png", &png).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let a = Actor::new("Anna");
    let rel = crate::domain::revisions::NewRevision { version: "1.0".into(), revision: "A".into(), ..Default::default() };
    let vid = crate::domain::revisions::release(&f.st.db, &a, f.id, &rel, Some(f.folder.clone())).await.unwrap().version_id;
    let r = f.save("Anna", "index", "x", Some(&base_of(b"Stand A"))).await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains("eingefroren"), "{}", r.text());
    assert_eq!(f.get("", "Anna").await.json()["writable"], false);
    let old_row = crate::domain::revisions::unfreeze(&f.st.db, &a, f.id).await.unwrap();
    assert_eq!(f.save("Anna", "index", "Stand B", Some(&base_of(b"Stand A"))).await.status, 200);
    std::fs::remove_file(f.folder.join("wiki/bilder/a.png")).unwrap();

    // the tag's state, read-only
    let o = f.get(&format!("?version={vid}"), "Lea").await.json();
    assert_eq!(o["version"]["tag"], "v1.0-A", "{o}");
    assert!(o["readonly"].as_str().unwrap().contains("v1.0-A"), "{o}");
    let p = f.get(&format!("/page?name=index&version={vid}"), "Lea").await.json();
    assert_eq!(p["markdown"], "Stand A", "{p}");
    assert_eq!(f.get("/page?name=index", "Lea").await.json()["markdown"], "Stand B");
    assert_eq!(f.get(&format!("/page?name=fehlt&version={vid}"), "Lea").await.status, 404);
    // the picture as tagged, also after it was removed from the folder
    let r = f.get(&format!("/files/bilder/a.png?version={vid}"), "Lea").await;
    assert_eq!((r.status, r.body.clone()), (200, png.clone()));
    assert_eq!(f.get("/files/bilder/a.png", "Lea").await.status, 404);
    // the older version row stands for its project at its version
    let t = f.token("Lea").await;
    let r = send(f.addr, "GET", &format!("/api/projects/{old_row}/wiki/page?name=index"), Some(&t), None).await;
    assert_eq!(r.json()["markdown"], "Stand A", "{}", r.text());
    let r = send(f.addr, "PUT", &format!("/api/projects/{old_row}/wiki/page"), Some(&f.token("Anna").await), Some((json!({"name": "index", "markdown": "x"}).to_string().into_bytes(), "application/json"))).await;
    assert_eq!(r.status, 409, "{}", r.text());
    // history up to the version
    let h = f.get(&format!("/history?name=index&version={vid}"), "Lea").await.json();
    assert_eq!(h.as_array().map(Vec::len), Some(1), "{h}");
}

fn tiny_png() -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89]);
    v
}

/// Pictures: committed into wiki/bilder/, never replaced, only real pictures
/// of the allowed types, size limit, served with safe headers.
#[tokio::test(flavor = "multi_thread")]
async fn images() {
    let Some(f) = fixture().await else { return };
    f.init_repo().await;
    let png = tiny_png();
    let r = f.image("Anna", "Schaltplan%20Ausschnitt.PNG", &png).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = r.json();
    assert_eq!(v["path"], "bilder/Schaltplan Ausschnitt.png", "{v}");
    assert_eq!(v["url"], format!("/api/projects/{}/wiki/files/bilder/Schaltplan%20Ausschnitt.png", f.id));
    assert_eq!(f.git(&["log", "-1", "--format=%an|%s"]).await, "Anna|Wiki: Bild bilder/Schaltplan Ausschnitt.png hinzugefügt");
    let r = f.image("Anna", "Schaltplan%20Ausschnitt.png", &png).await;
    assert_eq!(r.json()["path"], "bilder/Schaltplan Ausschnitt-2.png", "{}", r.text());
    // served
    let r = f.get("/files/bilder/Schaltplan%20Ausschnitt.png", "Lea").await;
    assert_eq!((r.status, &r.body), (200, &png));
    assert_eq!(r.headers.get("content-type").unwrap(), "image/png");
    assert_eq!(r.headers.get("x-content-type-options").unwrap(), "nosniff");
    assert!(r.headers.get("content-security-policy").unwrap().to_str().unwrap().contains("sandbox"));
    // refused: other types, content not matching, empty, too large, no right
    for (name, data) in [("x.svg", b"<svg onload=alert(1)/>".to_vec()), ("x.png", b"<html>".to_vec()), ("x.jpg", png.clone()), ("x.png", Vec::new()), (".x.png", png.clone()), ("x", png.clone())] {
        let r = f.image("Anna", name, &data).await;
        assert_eq!(r.status, 400, "{name}: {}", r.text());
    }
    let mut big = png.clone();
    big.resize(IMAGE_MAX + 1, 0);
    let r = f.image("Anna", "gross.png", &big).await;
    assert!(r.status == 400 || r.status == 413, "{} {}", r.status, r.text());
    assert_eq!(f.image("Lea", "y.png", &png).await.status, 403);
    assert_eq!(f.git(&["ls-files", "wiki/bilder"]).await.lines().count(), 2);
    // a browser with the API token: <img> shows wiki pictures with the read-only key, nothing else
    let mut s = (*f.st).clone();
    s.token = Some("api-token".into());
    let addr = serve(std::sync::Arc::new(s)).await;
    let pic = format!("/api/projects/{}/wiki/files/bilder/Schaltplan%20Ausschnitt.png", f.id);
    assert_eq!(send(addr, "GET", &format!("{pic}?token=lesekey"), None, None).await.status, 200);
    assert_eq!(send(addr, "GET", &format!("{pic}?token=falsch"), None, None).await.status, 401);
    assert_eq!(send(addr, "GET", &format!("/api/projects/{}/wiki/page?name=index&token=lesekey", f.id), None, None).await.status, 401);
}

/// An open network server (no users, no token) does not take writes.
#[tokio::test(flavor = "multi_thread")]
async fn open_network_refuses_writes() {
    if !git_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    let folder = docs.join("projects/Offen");
    std::fs::create_dir_all(&folder).unwrap();
    let (files, _) = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projects")).with_dav_writable(&[]);
    let folder = std::fs::canonicalize(&folder).unwrap();
    let dbdir = dir.path().join("db");
    std::fs::create_dir_all(&dbdir).unwrap();
    let db = crate::db::test_db(&dbdir).await;
    let id = crate::domain::projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Offen", "handbuch" => folder.to_string_lossy().into_owned()}).await.unwrap();
    crate::domain::revisions::init_repo(&db, &Actor::new("t"), id, &folder).await.unwrap();
    let st = state(db, files);
    let addr = serve(st.clone()).await;
    let r = send(addr, "GET", &format!("/api/projects/{id}/wiki"), None, None).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["writable"], false, "{}", r.text());
    let body = json!({"name": "index", "markdown": "x"}).to_string().into_bytes();
    let r = send(addr, "PUT", &format!("/api/projects/{id}/wiki/page"), None, Some((body, "application/json"))).await;
    assert!(r.status == 409 || r.status == 403 || r.status == 401, "{} {}", r.status, r.text());
    assert!(!folder.join("wiki").exists());
}

/// A wiki save of Anna holds a short lock without workstation; her elager-cli
/// takes it over meanwhile (same user): the end of the save must not release
/// the client's lock. The lock API waits for the folder's guard.
#[tokio::test(flavor = "multi_thread")]
async fn lock_taken_over_meanwhile() {
    let Some(f) = fixture().await else { return };
    f.init_repo().await;
    let (db, fa) = (&f.st.db, &f.st.files);
    let ed = Editor { actor: Actor::new("Anna"), writer: Some("Anna".into()) };
    let hold = Hold::take(&f.st, &f.folder, &ed).await.unwrap();
    let l = folderlocks::of_project(db, fa, f.id).await.unwrap().expect("lock taken for the write");
    assert_eq!((l.user.as_str(), l.workstation.as_deref()), ("Anna", None));
    // the client's claim (directly, past the guard the lock API takes)
    let claim = folderlocks::Claim { user: "Anna".into(), workstation: Some("PC-3".into()), ..Default::default() };
    let (c, new) = folderlocks::acquire_claim(db, fa, &f.folder, &claim).await.unwrap();
    assert!(!new && c.workstation.as_deref() == Some("PC-3"), "{c:?}");
    hold.let_go(&f.st).await;
    let now = folderlocks::of_project(db, fa, f.id).await.unwrap().expect("client lock released by the wiki");
    assert_eq!(now.workstation.as_deref(), Some("PC-3"));
    folderlocks::release(db, fa, &f.folder, &folderlocks::Releaser::Admin("t".into()), false).await.unwrap();

    // the lock API (elager-cli) waits while a wiki change holds the folder
    let g = folderlocks::guard(std::slice::from_ref(&f.folder)).await;
    let addr = f.addr;
    let path = format!("/api/folder-lock?project={}&workstation=PC-4", f.id);
    let post = tokio::spawn(async move { crate::githttp::testutil::request(addr, "POST", &path, Some("Anna"), &[]).await });
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    assert!(!post.is_finished(), "lock taken while the guard was held");
    drop(g);
    let (st, _, body) = post.await.unwrap();
    assert_eq!(st, 200, "{body}");
    assert_eq!(folderlocks::of_project(db, fa, f.id).await.unwrap().unwrap().workstation.as_deref(), Some("PC-4"));
}

/// Names differing only in case (pages, folders, pictures) are refused or
/// avoided: on Windows and macOS they would be the same file.
#[tokio::test(flavor = "multi_thread")]
async fn case_twins() {
    let Some(f) = fixture().await else { return };
    f.init_repo().await;
    assert_eq!(f.save("Anna", "Aufbau", "A", None).await.status, 200);
    let r = f.save("Anna", "aufbau", "B", None).await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains("Groß-/Kleinschreibung") && r.text().contains("Aufbau"), "{}", r.text());
    assert_eq!(f.save("Anna", "Platine/Teile", "T", None).await.status, 200);
    let r = f.save("Anna", "platine/Neu", "N", None).await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(!f.folder.join("wiki/platine").exists());
    // a rename may change the page's own case, but not hit another page or folder
    let r = f.call("POST", "/rename", "Anna", Some(json!({"name": "Aufbau", "to": "AUFBAU", "base": base_of(b"A")}))).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(f.folder.join("wiki/AUFBAU.md").is_file() && !f.folder.join("wiki/Aufbau.md").exists());
    let r = f.call("POST", "/rename", "Anna", Some(json!({"name": "AUFBAU", "to": "PLATINE/Aufbau", "base": base_of(b"A")}))).await;
    assert_eq!(r.status, 409, "{}", r.text());
    let r = f.call("POST", "/rename", "Anna", Some(json!({"name": "Platine/Teile", "to": "aufbau", "base": base_of(b"T")}))).await;
    assert_eq!(r.status, 409, "{}", r.text());
    // pictures: a free name ignoring case
    let png = tiny_png();
    assert_eq!(f.image("Anna", "a.png", &png).await.json()["path"], "bilder/a.png");
    let r = f.image("Anna", "A.PNG", &png).await;
    assert_eq!(r.json()["path"], "bilder/A-2.png", "{}", r.text());
}

/// "Unchanged" means as in HEAD; a failed rename leaves no empty folders.
#[tokio::test(flavor = "multi_thread")]
async fn unchanged_against_head_and_failed_rename() {
    let Some(f) = fixture().await else { return };
    f.init_repo().await;
    assert_eq!(f.save("Anna", "index", "A", None).await.status, 200);
    // changed in the folder by hand, then saved with that content: committed
    std::fs::write(f.folder.join("wiki/index.md"), "B").unwrap();
    let r = f.save("Anna", "index", "B", Some(&base_of(b"B"))).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(r.json()["commit"].is_string(), "{}", r.text());
    assert_eq!(f.git(&["show", "HEAD:wiki/index.md"]).await, "B");
    // git cannot write its index: the rename fails and leaves nothing behind
    std::fs::write(f.folder.join(".git/index.lock"), "").unwrap();
    let r = f.call("POST", "/rename", "Anna", Some(json!({"name": "index", "to": "Neu/Tief/Seite", "base": base_of(b"B")}))).await;
    assert_eq!(r.status, 409, "{}", r.text());
    std::fs::remove_file(f.folder.join(".git/index.lock")).unwrap();
    assert!(f.folder.join("wiki/index.md").is_file());
    assert!(!f.folder.join("wiki/Neu").exists(), "empty folders left behind");
}

/// Appending: creates the page, keeps every note, never overwrites a save
/// made meanwhile, follows the lock rules, needs the right projekte.
#[tokio::test(flavor = "multi_thread")]
async fn append_notes() {
    let Some(f) = fixture().await else { return };
    f.init_repo().await;
    let r = f.call("POST", "/append", "Anna", Some(json!({"text": "Erste Notiz", "title": "## Start\n  Phase"}))).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["page"], APPEND_PAGE);
    let r = f.call("POST", "/append", "Ben", Some(json!({"name": "Learnings", "text": "Zweite Notiz"}))).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let md = std::fs::read_to_string(f.folder.join("wiki/Learnings.md")).unwrap();
    assert!(md.starts_with("# Learnings\n\n## ") && md.contains(" – Start Phase\n\n*Notiert von Anna*\n\nErste Notiz\n\n## ") && md.contains("*Notiert von Ben*\n\nZweite Notiz\n"), "{md}");
    assert_eq!(f.git(&["log", "-2", "--format=%an|%s"]).await, "Ben|Wiki: Learnings ergänzt\nAnna|Wiki: Learnings angelegt");
    // a save and appends at the same time: all of them land, in some order
    let base = base_of(md.as_bytes());
    let edited = format!("{md}\nVon Hand.\n");
    let (a, b, c) = tokio::join!(
        f.save("Anna", "Learnings", &edited, Some(&base)),
        f.call("POST", "/append", "Ben", Some(json!({"text": "Parallel 1"}))),
        f.call("POST", "/append", "Ben", Some(json!({"text": "Parallel 2"}))),
    );
    assert_eq!((b.status, c.status), (200, 200), "{} {}", b.text(), c.text());
    let now = std::fs::read_to_string(f.folder.join("wiki/Learnings.md")).unwrap();
    assert!(now.contains("Parallel 1") && now.contains("Parallel 2") && now.contains("Erste Notiz"), "{now}");
    // the save either came first or got 409 (its base was stale): never overwrites a note
    assert!(a.status == 200 && now.contains("Von Hand.") || a.status == 409, "{} {}", a.status, a.text());
    assert!(crate::gitrepo::changes(&f.folder).await.unwrap().is_empty());
    // empty text, no right, someone's checkout
    assert_eq!(f.call("POST", "/append", "Anna", Some(json!({"text": "  "}))).await.status, 400);
    assert_eq!(f.call("POST", "/append", "Lea", Some(json!({"text": "x"}))).await.status, 403);
    let claim = folderlocks::Claim { user: "Ben".into(), workstation: Some("PC-B".into()), ..Default::default() };
    folderlocks::acquire_claim(&f.st.db, &f.st.files, &f.folder, &claim).await.unwrap();
    let r = f.call("POST", "/append", "Anna", Some(json!({"text": "x"}))).await;
    assert_eq!(r.status, 423, "{}", r.text());
    assert!(r.text().contains("Ben"), "{}", r.text());
    folderlocks::release(&f.st.db, &f.st.files, &f.folder, &folderlocks::Releaser::Admin("t".into()), false).await.unwrap();
    // the page would grow past the limit
    let big = "x".repeat(PAGE_MAX - 10);
    let r = f.call("POST", "/append", "Anna", Some(json!({"text": big}))).await;
    assert_eq!(r.status, 400, "{}", r.text());
    assert!(r.text().contains("zu groß"), "{}", r.text());
}
