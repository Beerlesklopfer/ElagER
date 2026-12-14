// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tests of the firmware repositories and releases over real HTTP (in-process
//! server, ephemeral port) with the real `git` program.

use super::*;
use crate::domain::revisions::NewRevision;
use crate::githttp::testutil::{add_user, git, git_available, request, serve, state};
use crate::gitrepo::TIMEOUT;

struct Fixture {
    dir: tempfile::TempDir,
    id: i64,
    /// an older version row of the project (after "Neue Revision beginnen")
    old_id: i64,
    /// hardware revisions of the project
    v1: i64,
    v2: i64,
    /// a revision of another project
    foreign_v: i64,
    other_id: i64,
    addr: std::net::SocketAddr,
    st: Shared,
}

impl Fixture {
    fn home(&self) -> PathBuf {
        let h = self.dir.path().join("home");
        std::fs::create_dir_all(&h).unwrap();
        h
    }
    fn work(&self) -> PathBuf {
        let w = self.dir.path().join("work");
        std::fs::create_dir_all(&w).unwrap();
        w
    }
    fn url_of(&self, user: &str, id: i64) -> String {
        format!("http://{user}:geheim123@{}{}", self.addr, url_path(id))
    }
    fn url(&self, user: &str) -> String {
        self.url_of(user, self.id)
    }
    fn repo(&self) -> PathBuf {
        repo_dir(&self.st.files, self.id).unwrap()
    }
    async fn server_git(&self, args: &[&str]) -> String {
        crate::gitrepo::run_env(&self.repo(), args, None, TIMEOUT, &isolated()).await.unwrap().text()
    }
    /// A REST call as `user` (workstation session, bearer), with an optional JSON body.
    async fn api_body(&self, method: &str, path: &str, user: &str, body: Option<serde_json::Value>) -> (u16, serde_json::Value) {
        let (st, v) = call(self.addr, "POST", "/api/cli/login", Some(serde_json::json!({"name": user, "password": "geheim123", "client": "PC-T"})), None).await;
        assert_eq!(st, 200, "{v}");
        let token = v["token"].as_str().unwrap().to_string();
        call(self.addr, method, &format!("/api{path}"), body, Some(&token)).await
    }
    async fn api(&self, method: &str, path: &str, user: &str) -> (u16, serde_json::Value) {
        self.api_body(method, path, user, None).await
    }
    fn actor(&self) -> Actor {
        Actor::new("Anna")
    }
}

async fn call(addr: std::net::SocketAddr, method: &str, path: &str, body: Option<serde_json::Value>, token: Option<&str>) -> (u16, serde_json::Value) {
    use http_body_util::BodyExt;
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut s, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tcp)).await.unwrap();
    tokio::spawn(conn);
    let mut b = axum::http::Request::builder().method(method).uri(path).header("host", addr.to_string());
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    if body.is_some() {
        b = b.header("content-type", "application/json");
    }
    let data = body.map(|j| j.to_string()).unwrap_or_default();
    let r = s.send_request(b.body(http_body_util::Full::new(bytes::Bytes::from(data))).unwrap()).await.unwrap();
    let status = r.status().as_u16();
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
}

fn rev(version: &str, revision: &str) -> NewRevision {
    NewRevision { version: version.into(), revision: revision.into(), ohne_tag: true, ..Default::default() }
}

/// Project `Netzteil` with two hardware revisions (1.0 A, 1.0 B) and an older
/// version row; a second project with a revision of its own; users Root
/// (admin), Anna (entwickler: may push) and Lea (lesen: may only read).
async fn fixture() -> Option<Fixture> {
    if !git_available() {
        eprintln!("git fehlt – Test übersprungen");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(docs.join("projects")).unwrap();
    let (mut files, w) = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projects")).with_dav_writable(&[]);
    assert!(w.is_empty(), "{w:?}");
    files.project_git = true;
    let fw = dir.path().join("data").join(DIR_NAME);
    check_location(&fw, &files, &[]).unwrap();
    files.firmware_root = Some(setup_root(&fw).unwrap());
    // never inside the project storage or a document root holding it
    assert!(check_location(&docs.join("projects/fw"), &files, &[]).is_err());
    assert!(check_location(dir.path(), &files, &[]).is_err());
    let dbdir = dir.path().join("db");
    std::fs::create_dir_all(&dbdir).unwrap();
    let db = crate::db::test_db(&dbdir).await;
    for (n, r) in [("Root", "admin"), ("Anna", "entwickler"), ("Lea", "lesen")] {
        add_user(&db, n, r).await;
    }
    let a = Actor::new("t");
    let id = crate::domain::projects::create(&db, &a, crate::data! {"bezeichnung" => "Netzteil"}).await.unwrap();
    let v1 = crate::domain::revisions::release(&db, &a, id, &rev("1.0", "A"), None).await.unwrap().version_id;
    let old_id = crate::domain::revisions::unfreeze(&db, &a, id).await.unwrap();
    let v2 = crate::domain::revisions::release(&db, &a, id, &rev("1.0", "B"), None).await.unwrap().version_id;
    let other_id = crate::domain::projects::create(&db, &a, crate::data! {"bezeichnung" => "Anderes"}).await.unwrap();
    let foreign_v = crate::domain::revisions::release(&db, &a, other_id, &rev("2.0", "A"), None).await.unwrap().version_id;
    let st = state(db, files);
    let addr = serve(st.clone()).await;
    Some(Fixture { dir, id, old_id, v1, v2, foreign_v, other_id, addr, st })
}

#[test]
fn addresses() {
    assert_eq!(parse("/git/projects/12/firmware.git/info/refs"), Some((12, "/info/refs")));
    assert_eq!(parse("/git/projects/7/firmware.git"), Some((7, "")));
    for bad in [
        "/git/projects/0/firmware.git/info/refs",
        "/git/projects/012/firmware.git/info/refs",
        "/git/projects/-1/firmware.git/info/refs",
        "/git/projects/1a/firmware.git/info/refs",
        "/git/projects/../firmware.git/info/refs",
        "/git/projects/1/firmware.gitx/info/refs",
        "/git/projects/1/firmware/info/refs",
        "/git/projects/1/x/firmware.git/info/refs",
        "/git/projects/1.git/info/refs",
        "/git/library.git/info/refs",
    ] {
        assert_eq!(parse(bad), None, "{bad}");
    }
    assert!(matches("/git/projects/3/firmware.git/git-receive-pack"));
    assert_eq!(url_path(5), "/git/projects/5/firmware.git");
    // the hardware repository's parser does not take the firmware address
    assert_eq!(crate::projectgit::parse("/git/projects/5/firmware.git/info/refs"), None);
    // location next to the library repository, else next to ProjektRoot
    assert_eq!(default_root(Some(Path::new("/var/lib/elager/library.git")), Some(Path::new("/x/projects"))), Some(PathBuf::from("/var/lib/elager/firmware")));
    assert_eq!(default_root(None, Some(Path::new("/var/lib/elager/projects"))), Some(PathBuf::from("/var/lib/elager/firmware")));
    assert_eq!(default_root(None, None), None);
    // secrets and databases are refused, firmware settings and editor folders are fine
    for p in [".env", "src/.env", "keys/dev.pem", ".ssh/id_rsa", "a/.gnupg/x", "data/test.db", "x.sqlite", "elager.ini", "EleLa.ini", "sub/db.ini", "platformio.ini.bak", "conf/x.ini.bak"] {
        assert!(refused_path(p), "{p}");
    }
    for p in ["platformio.ini", "fw/sub/platformio.ini", ".vscode/settings.json", ".github/workflows/ci.yml", "src/main.c", ".gitignore", ".clang-format"] {
        assert!(!refused_path(p), "{p}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn created_on_demand_reads_never_create() {
    let Some(f) = fixture().await else { return };
    let (home, work) = (f.home(), f.work());
    // without login: 401
    let (st, _, _) = request(f.addr, "GET", &format!("{}/info/refs?service=git-upload-pack", url_path(f.id)), None, &[]).await;
    assert_eq!(st, 401);
    // a read never creates the repository, also not with the right `projekte`
    for u in ["Lea", "Anna"] {
        let (ok, out) = git(&home, &work, &["clone", "-q", &f.url(u), "x"]).await;
        assert!(!ok && out.contains("noch kein Firmware-Repository"), "{u}: {out}");
    }
    // neither does a push
    let (st, _, body) = request(f.addr, "GET", &format!("{}/info/refs?service=git-receive-pack", url_path(f.id)), Some("Anna"), &[]).await;
    assert_eq!(st, 404, "{body}");
    assert!(!f.repo().exists());
    // the overview says so
    let (st, v) = f.api("GET", &format!("/projects/{}/firmware", f.id), "Lea").await;
    assert_eq!((st, v["available"].as_bool(), v["repo"].as_bool()), (200, Some(true), Some(false)), "{v}");
    assert_eq!(v["clone_url"], serde_json::Value::Null);
    assert_eq!(v["hardware"].as_array().map(Vec::len), Some(2), "{v}");
    // an older version row: 404 naming the current project, over git and REST
    let (st, _, body) = request(f.addr, "GET", &format!("{}/info/refs?service=git-upload-pack", url_path(f.old_id)), Some("Lea"), &[]).await;
    assert_eq!(st, 404);
    assert!(body.contains("älterer Versionsstand") && body.contains(&format!("#{}", f.id)), "{body}");
    let (st, v) = f.api("GET", &format!("/projects/{}/firmware", f.old_id), "Lea").await;
    assert_eq!(st, 404, "{v}");
    let (st, _) = f.api("POST", &format!("/projects/{}/firmware/repo", f.old_id), "Anna").await;
    assert_eq!(st, 404);
    // a reader may not create it
    let (st, _) = f.api("POST", &format!("/projects/{}/firmware/repo", f.id), "Lea").await;
    assert_eq!(st, 403);
    assert!(!f.repo().exists());
    // Anna does
    let (st, v) = f.api("POST", &format!("/projects/{}/firmware/repo", f.id), "Anna").await;
    assert_eq!((st, v["created"].as_bool()), (200, Some(true)), "{v}");
    assert!(v["clone_url"].as_str().unwrap().ends_with(&url_path(f.id)), "{v}");
    assert_eq!(f.server_git(&["rev-parse", "--is-bare-repository"]).await, "true");
    // again: nothing changes
    let head = f.server_git(&["rev-parse", "refs/heads/main"]).await;
    let (st, v) = f.api("POST", &format!("/projects/{}/firmware/repo", f.id), "Anna").await;
    assert_eq!((st, v["created"].as_bool(), v["commit"].as_str()), (200, Some(false), Some(head.as_str())), "{v}");
    // no leftovers of the creation next to it
    let names: Vec<String> = std::fs::read_dir(f.st.files.firmware_root.as_ref().unwrap()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec![format!("{}.git", f.id)]);
    // now a reader clones: main with the .gitignore for build outputs
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Lea"), "lea"]).await;
    assert!(ok, "{out}");
    let gi = std::fs::read_to_string(work.join("lea/.gitignore")).unwrap();
    assert!(gi.contains(".pio/") && gi.contains("*.hex") && gi.contains("build/"), "{gi}");
    let (_, b) = git(&home, &work.join("lea"), &["symbolic-ref", "--short", "HEAD"]).await;
    assert_eq!(b.trim(), "main");
    let (st, v) = f.api("GET", &format!("/projects/{}/firmware", f.id), "Lea").await;
    assert_eq!((st, v["repo"].as_bool()), (200, Some(true)), "{v}");
    assert!(v["clone_url"].as_str().unwrap().ends_with("/firmware.git"), "{v}");
    // the firmware folder is never served as files
    assert!(!f.st.files.allowed(&f.repo().join("HEAD")));
    // the hardware repository of the project is untouched (no folder: still 404)
    let (st, _, _) = request(f.addr, "GET", &format!("{}/info/refs?service=git-upload-pack", crate::projectgit::url_path(f.id)), Some("Lea"), &[]).await;
    assert_eq!(st, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn push_rules() {
    let Some(f) = fixture().await else { return };
    let (home, work) = (f.home(), f.work());
    create(&f.st, &f.actor(), f.id).await.unwrap();
    for n in ["anna", "anna2", "lea"] {
        let u = if n == "lea" { "Lea" } else { "Anna" };
        let (ok, out) = git(&home, &work, &["clone", "-q", &f.url(u), n]).await;
        assert!(ok, "{out}");
    }
    let anna = work.join("anna");
    let commit = |dir: PathBuf, file: &'static str, content: &'static str| {
        let home = home.clone();
        async move {
            let p = dir.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, content).unwrap();
            git(&home, &dir, &["add", "-f", file]).await;
            let (ok, out) = git(&home, &dir, &["commit", "-q", "-m", file]).await;
            assert!(ok, "{out}");
        }
    };
    // a plain push to main, with firmware settings and editor folders
    commit(anna.clone(), "src/main.c", "int main(void) { return 0; }").await;
    commit(anna.clone(), "platformio.ini", "[env:uno]").await;
    commit(anna.clone(), ".vscode/settings.json", "{}").await;
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "main"]).await;
    assert!(ok, "{out}");
    let (_, local) = git(&home, &anna, &["rev-parse", "HEAD"]).await;
    assert_eq!(f.server_git(&["rev-parse", "refs/heads/main"]).await, local.trim());
    // the reflog names Anna
    assert_eq!(f.server_git(&["log", "-g", "-1", "--format=%gn", "refs/heads/main"]).await, "Anna");
    // a reader may not push (not even get the advertisement), nor may anyone without login
    let lea = work.join("lea");
    commit(lea.clone(), "lea.txt", "x").await;
    let (ok, out) = git(&home, &lea, &["push", "-q", "origin", "main"]).await;
    assert!(!ok && out.contains("Projekte"), "{out}");
    let (st, _, _) = request(f.addr, "GET", &format!("{}/info/refs?service=git-receive-pack", url_path(f.id)), Some("Lea"), &[]).await;
    assert_eq!(st, 403);
    let (st, _, _) = request(f.addr, "GET", &format!("{}/info/refs?service=git-receive-pack", url_path(f.id)), None, &[]).await;
    assert_eq!(st, 401);
    let main = f.server_git(&["rev-parse", "refs/heads/main"]).await;
    // no tags: those are made by ElageR ("Firmware freigeben")
    git(&home, &anna, &["tag", "-a", "fw-9.9.9", "-m", "x"]).await;
    git(&home, &anna, &["tag", "v1"]).await;
    for t in ["fw-9.9.9", "v1"] {
        let (ok, out) = git(&home, &anna, &["push", "-q", "origin", t]).await;
        assert!(!ok, "tag {t} must be refused: {out}");
    }
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "HEAD:refs/notes/x"]).await;
    assert!(!ok, "other refs must be refused: {out}");
    assert_eq!(f.server_git(&["tag", "-l"]).await, "");
    // main: fast-forward only
    let anna2 = work.join("anna2");
    commit(anna2.clone(), "anders.txt", "y").await;
    let (ok, out) = git(&home, &anna2, &["push", "-q", "--force", "origin", "main"]).await;
    assert!(!ok && out.contains("Fast-Forward"), "{out}");
    assert_eq!(f.server_git(&["rev-parse", "refs/heads/main"]).await, main);
    // main cannot be deleted
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", ":main"]).await;
    assert!(!ok && out.contains("main"), "{out}");
    assert_eq!(f.server_git(&["rev-parse", "refs/heads/main"]).await, main);
    // other branches: created, rewritten, deleted
    let (ok, out) = git(&home, &anna2, &["push", "-q", "origin", "HEAD:refs/heads/feature/x"]).await;
    assert!(ok, "{out}");
    git(&home, &anna2, &["commit", "-q", "--amend", "-m", "anders"]).await;
    let (ok, out) = git(&home, &anna2, &["push", "-q", "--force", "origin", "HEAD:refs/heads/feature/x"]).await;
    assert!(ok, "non-fast-forward on a side branch is allowed: {out}");
    let (_, local) = git(&home, &anna2, &["rev-parse", "HEAD"]).await;
    assert_eq!(f.server_git(&["rev-parse", "refs/heads/feature/x"]).await, local.trim());
    let (ok, out) = git(&home, &anna2, &["push", "-q", "origin", ":feature/x"]).await;
    assert!(ok, "{out}");
    assert_eq!(f.server_git(&["branch", "--format=%(refname:short)"]).await, "main");
    // secrets, databases, symlinks and submodules in any new commit: refused,
    // also when a later commit removes them again
    git(&home, &anna, &["tag", "-d", "fw-9.9.9", "v1"]).await;
    for (name, what) in [(".env", "TOKEN=1"), ("keys/dev.pem", "k"), ("sub/.ssh/id", "k"), ("data/x.db", "d")] {
        commit(anna.clone(), name, what).await;
        git(&home, &anna, &["rm", "-q", name]).await;
        git(&home, &anna, &["commit", "-q", "-m", "weg"]).await;
        let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "HEAD:refs/heads/geheim"]).await;
        assert!(!ok && out.contains("Geheimnisse"), "{name}: {out}");
        git(&home, &anna, &["reset", "-q", "--hard", "HEAD~2"]).await;
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("src/main.c", anna.join("link.c")).unwrap();
        git(&home, &anna, &["add", "link.c"]).await;
        git(&home, &anna, &["commit", "-q", "-m", "link"]).await;
        let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "main"]).await;
        assert!(!ok && out.contains("symbolische Links"), "{out}");
        git(&home, &anna, &["reset", "-q", "--hard", "HEAD~1"]).await;
    }
    assert_eq!(f.server_git(&["branch", "--format=%(refname:short)"]).await, "main");
    assert_eq!(f.server_git(&["rev-parse", "refs/heads/main"]).await, main);
    // after all refusals a good push still goes through
    commit(anna.clone(), "src/led.c", "void led(void) {}").await;
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "main"]).await;
    assert!(ok, "{out}");
    let (_, local) = git(&home, &anna, &["rev-parse", "HEAD"]).await;
    assert_eq!(f.server_git(&["rev-parse", "refs/heads/main"]).await, local.trim());
    // the staging repository holds nothing of its own afterwards
    let objs: Vec<_> = std::fs::read_dir(f.repo().join(STAGING).join("objects")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.len() == 2).collect();
    assert!(objs.is_empty(), "{objs:?}");
    // readers see the branches, not the staging repository
    let (_, refs) = git(&home, &lea, &["ls-remote", "origin"]).await;
    assert!(refs.contains("refs/heads/main") && !refs.contains("elager"), "{refs}");
}

#[tokio::test(flavor = "multi_thread")]
async fn releases() {
    let Some(f) = fixture().await else { return };
    let (home, work) = (f.home(), f.work());
    let a = f.actor();
    let nr = |v: &str, hw: Vec<i64>| NewRelease { version: v.into(), note: Some("Erste Freigabe".into()), commit: None, hardware: hw };
    // no repository yet
    let e = release(&f.st, &a, f.id, &nr("1.0.0", vec![])).await.unwrap_err().to_string();
    assert!(e.contains("noch kein Firmware-Repository"), "{e}");
    create(&f.st, &a, f.id).await.unwrap();
    let main = f.server_git(&["rev-parse", "refs/heads/main"]).await;
    // strict semver
    for bad in ["1.0", "1.02.0", "1.0.0-rc1", "x"] {
        let e = release(&f.st, &a, f.id, &nr(bad, vec![])).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Invalid(_))), "{bad}: {e}");
    }
    // hardware revisions of another project or unknown ones
    let e = release(&f.st, &a, f.id, &nr("1.0.0", vec![f.v1, f.foreign_v])).await.unwrap_err().to_string();
    assert!(e.contains(&format!("gehört zu Projekt #{}", f.other_id)), "{e}");
    let e = release(&f.st, &a, f.id, &nr("1.0.0", vec![999_999])).await.unwrap_err().to_string();
    assert!(e.contains("gibt es nicht"), "{e}");
    // an older version row is not the project
    let e = release(&f.st, &a, f.old_id, &nr("1.0.0", vec![])).await.unwrap_err().to_string();
    assert!(e.contains("älterer Versionsstand"), "{e}");
    assert_eq!(f.server_git(&["tag", "-l"]).await, "", "nothing tagged by the refusals");
    // released on the tip of main, compatible with both revisions
    let r = release(&f.st, &a, f.id, &nr("v1.0.0", vec![f.v1, f.v2, f.v1])).await.unwrap();
    assert_eq!((r.tag.as_str(), r.version.as_str(), r.commit.as_str()), ("fw-1.0.0", "1.0.0", main.as_str()));
    assert_eq!(r.hardware.iter().map(|h| h.id).collect::<Vec<_>>(), vec![f.v1, f.v2]);
    assert_eq!(r.hardware[0].label, "1.0 Rev. A");
    assert_eq!((r.note.as_deref(), r.created_by.as_deref()), (Some("Erste Freigabe"), Some("Anna")));
    assert_eq!(f.server_git(&["cat-file", "-t", "refs/tags/fw-1.0.0"]).await, "tag", "annotated");
    assert_eq!(f.server_git(&["rev-parse", "fw-1.0.0^{commit}"]).await, main);
    // twice: refused
    let e = release(&f.st, &a, f.id, &nr("1.0.0", vec![])).await.unwrap_err().to_string();
    assert!(e.contains("schon freigegeben"), "{e}");
    // a tag made outside ElageR is not overwritten either
    crate::gitrepo::run_env(&f.repo(), &["tag", "fw-1.1.0", "refs/heads/main"], None, TIMEOUT, &isolated()).await.unwrap();
    let e = release(&f.st, &a, f.id, &nr("1.1.0", vec![])).await.unwrap_err().to_string();
    assert!(e.contains("gibt es im Firmware-Repository schon"), "{e}");
    crate::gitrepo::run_env(&f.repo(), &["tag", "-d", "fw-1.1.0"], None, TIMEOUT, &isolated()).await.unwrap();
    // on a branch other than main, only for revision B; an unknown commit is refused
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Anna"), "anna"]).await;
    assert!(ok, "{out}");
    let anna = work.join("anna");
    std::fs::write(anna.join("b.c"), "b").unwrap();
    git(&home, &anna, &["add", "b.c"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "B"]).await;
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "HEAD:refs/heads/rev-b"]).await;
    assert!(ok, "{out}");
    let e = release(&f.st, &a, f.id, &NewRelease { version: "1.1.0".into(), commit: Some("deadbeef".into()), hardware: vec![f.v2], ..Default::default() }).await.unwrap_err().to_string();
    assert!(e.contains("gibt es im Firmware-Repository nicht"), "{e}");
    let r2 = release(&f.st, &a, f.id, &NewRelease { version: "1.1.0".into(), commit: Some("rev-b".into()), hardware: vec![f.v2], ..Default::default() }).await.unwrap();
    let (_, local) = git(&home, &anna, &["rev-parse", "HEAD"]).await;
    assert_eq!(r2.commit, local.trim());
    // clients fetch the tags
    let (ok, out) = git(&home, &anna, &["fetch", "-q", "--tags", "origin"]).await;
    assert!(ok, "{out}");
    let (_, tags) = git(&home, &anna, &["tag", "-l"]).await;
    assert_eq!(tags.split_whitespace().collect::<Vec<_>>(), vec!["fw-1.0.0", "fw-1.1.0"]);
    // the list, newest first, and per hardware revision
    let all = crate::domain::firmware::list(&f.st.db, f.id).await.unwrap();
    assert_eq!(all.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(), vec!["fw-1.1.0", "fw-1.0.0"]);
    let (st, v) = f.api("GET", &format!("/projects/{}/revisions/{}/firmware", f.id, f.v1), "Lea").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v.as_array().unwrap().iter().map(|r| r["tag"].as_str().unwrap()).collect::<Vec<_>>(), vec!["fw-1.0.0"]);
    let (st, v) = f.api("GET", &format!("/projects/{}/revisions/{}/firmware", f.id, f.v2), "Lea").await;
    assert_eq!((st, v.as_array().map(Vec::len)), (200, Some(2)), "{v}");
    let (st, _) = f.api("GET", &format!("/projects/{}/revisions/{}/firmware", f.id, f.foreign_v), "Lea").await;
    assert_eq!(st, 404);
    let (st, v) = f.api("GET", &format!("/projects/{}/firmware/releases", f.id), "Lea").await;
    assert_eq!((st, v.as_array().map(Vec::len)), (200, Some(2)), "{v}");
    // creating a release needs the right `projekte`; over REST like the dialog does
    let body = serde_json::json!({"version": "1.1.1", "note": "REST", "hardware": [f.v1]});
    let (st, _) = f.api_body("POST", &format!("/projects/{}/firmware/releases", f.id), "Lea", Some(body.clone())).await;
    assert_eq!(st, 403);
    let (st, v) = f.api_body("POST", &format!("/projects/{}/firmware/releases", f.id), "Anna", Some(body.clone())).await;
    assert_eq!((st, v["tag"].as_str(), v["hardware"][0]["id"].as_i64()), (200, Some("fw-1.1.1"), Some(f.v1)), "{v}");
    let (st, v) = f.api_body("POST", &format!("/projects/{}/firmware/releases", f.id), "Anna", Some(body)).await;
    assert_eq!(st, 409, "{v}");
    // frozen hardware does not block firmware: the project is frozen as 1.0 B now
    assert!(crate::domain::revisions::frozen(&f.st.db, &crate::db::crud::get(&f.st.db, "projekt", f.id).await.unwrap().unwrap()).await.unwrap().is_some());
    std::fs::write(anna.join("c.c"), "c").unwrap();
    git(&home, &anna, &["add", "c.c"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "C"]).await;
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "HEAD:main"]).await;
    assert!(ok, "{out}");
    release(&f.st, &a, f.id, &nr("1.2.0", vec![f.v2])).await.unwrap();
}

/// Calls an MCP tool; returns (isError, parsed or raw text).
async fn mcp(st: &Shared, name: &str, args: serde_json::Value) -> (bool, serde_json::Value) {
    let r = crate::mcp::handle(st, &serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}})).await.unwrap();
    let res = &r["result"];
    let text = res["content"][0]["text"].as_str().unwrap().to_string();
    (res["isError"].as_bool().unwrap(), serde_json::from_str(&text).unwrap_or(serde_json::Value::String(text)))
}

#[tokio::test(flavor = "multi_thread")]
async fn mcp_tools() {
    let Some(f) = fixture().await else { return };
    let (err, v) = mcp(&f.st, "firmware_releases", serde_json::json!({"project_id": f.id})).await;
    assert!(!err && v["repo"] == false && v["available"] == true, "{v}");
    let (err, v) = mcp(&f.st, "release_firmware", serde_json::json!({"project_id": f.id, "version": "1.0.0"})).await;
    assert!(err && v.to_string().contains("noch kein Firmware-Repository"), "{v}");
    let (err, v) = mcp(&f.st, "init_firmware_repo", serde_json::json!({"project_id": f.id})).await;
    assert!(!err && v["created"] == true && v["url"] == url_path(f.id), "{v}");
    let (err, v) = mcp(&f.st, "release_firmware", serde_json::json!({"project_id": f.id, "version": "0.1.0", "note": "KI", "hardware_revisions": [f.v2]})).await;
    assert!(!err && v["tag"] == "fw-0.1.0", "{v}");
    let (err, v) = mcp(&f.st, "release_firmware", serde_json::json!({"project_id": f.id, "version": "0.2.0", "hardware_revisions": [f.foreign_v]})).await;
    assert!(err && v.to_string().contains("gehört zu Projekt"), "{v}");
    let (err, v) = mcp(&f.st, "firmware_releases", serde_json::json!({"project_id": f.id, "version_id": f.v2})).await;
    assert!(!err && v.as_array().map(Vec::len) == Some(1), "{v}");
    let (err, v) = mcp(&f.st, "firmware_releases", serde_json::json!({"project_id": f.id, "version_id": f.v1})).await;
    assert!(!err && v.as_array().map(Vec::len) == Some(0), "{v}");
    let (err, v) = mcp(&f.st, "firmware_releases", serde_json::json!({"project_id": f.old_id})).await;
    assert!(err && v.to_string().contains("älterer Versionsstand"), "{v}");
    // read-only AI: no repository, no release
    let mut ro = (*f.st).clone();
    ro.ai_readonly = true;
    let ro = std::sync::Arc::new(ro);
    let (err, _) = mcp(&ro, "release_firmware", serde_json::json!({"project_id": f.id, "version": "0.3.0"})).await;
    assert!(err, "read-only");
    // a damaged repository: readers learn that, not the server's paths
    let bad = repo_dir(&f.st.files, f.other_id).unwrap();
    std::fs::write(&bad, "kein Repository").unwrap();
    let (err, v) = mcp(&f.st, "firmware_releases", serde_json::json!({"project_id": f.other_id})).await;
    let shown = v["repo_error"].as_str().unwrap_or_default().to_string();
    assert!(!err && shown.contains("nicht nutzbar"), "{v}");
    assert!(!v.to_string().contains(&bad.display().to_string()) && !v.to_string().contains(f.dir.path().to_str().unwrap()), "{v}");
    let (st, _, body) = request(f.addr, "GET", &format!("{}/info/refs?service=git-upload-pack", url_path(f.other_id)), Some("Lea"), &[]).await;
    assert_eq!(st, 409);
    assert!(!body.contains(f.dir.path().to_str().unwrap()), "{body}");
}

/// A project ID reused after a delete (EleLa on SQLite without AUTOINCREMENT):
/// the new project never gets the old project's repository or releases.
#[tokio::test(flavor = "multi_thread")]
async fn reused_project_id_is_refused() {
    let Some(f) = fixture().await else { return };
    let (home, work) = (f.home(), f.work());
    let a = f.actor();
    create(&f.st, &a, f.id).await.unwrap();
    release(&f.st, &a, f.id, &NewRelease { version: "1.0.0".into(), hardware: vec![f.v1], ..Default::default() }).await.unwrap();
    let guid = crate::domain::firmware::project_guid(&crate::db::crud::get(&f.st.db, "projekt", f.id).await.unwrap().unwrap());
    assert!(!guid.is_empty());
    assert_eq!(f.server_git(&["config", "--get", "elager.projectGuid"]).await, guid);
    // the old project is gone, a new one got its ID: same row, new IDGUID
    f.st.db.execute_raw(&format!("UPDATE projekt SET IDGUID = '{{00000000-0000-0000-0000-000000000042}}' WHERE ID = {}", f.id)).await.unwrap();
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Lea"), "x"]).await;
    assert!(!ok && out.contains("anderen Projekt"), "{out}");
    let (st, _, body) = request(f.addr, "GET", &format!("{}/info/refs?service=git-receive-pack", url_path(f.id)), Some("Anna"), &[]).await;
    assert_eq!(st, 409, "{body}");
    let (st, v) = f.api("GET", &format!("/projects/{}/firmware", f.id), "Lea").await;
    assert_eq!(st, 409, "{v}");
    assert!(v.to_string().contains("anderen Projekt"), "{v}");
    let (st, _) = f.api("GET", &format!("/projects/{}/firmware/releases", f.id), "Lea").await;
    assert_eq!(st, 409);
    let (st, _) = f.api("POST", &format!("/projects/{}/firmware/repo", f.id), "Anna").await;
    assert_eq!(st, 409);
    let e = release(&f.st, &a, f.id, &NewRelease { version: "1.1.0".into(), ..Default::default() }).await.unwrap_err().to_string();
    assert!(e.contains("anderen Projekt"), "{e}");
    let (err, v) = mcp(&f.st, "firmware_releases", serde_json::json!({"project_id": f.id})).await;
    assert!(err && v.to_string().contains("anderen Projekt"), "{v}");
    assert_eq!(f.server_git(&["tag", "-l"]).await, "fw-1.0.0", "nothing tagged");
}

/// A tag ElageR made whose database row is missing (server stopped between the
/// two steps) is taken over by a retry on the same commit, never on another.
#[tokio::test(flavor = "multi_thread")]
async fn release_retry_adopts_its_own_tag() {
    let Some(f) = fixture().await else { return };
    let a = f.actor();
    create(&f.st, &a, f.id).await.unwrap();
    let main = f.server_git(&["rev-parse", "refs/heads/main"]).await;
    let guid = crate::domain::firmware::project_guid(&crate::db::crud::get(&f.st.db, "projekt", f.id).await.unwrap().unwrap());
    let marker = format!("Netzteil – Firmware 2.0.0\n\n{}", tag_marker(f.id, &guid));
    crate::gitrepo::run_env(&f.repo(), &["-c", "user.name=Anna", "-c", "user.email=anna@elager", "tag", "-a", "fw-2.0.0", "-m", &marker, &main], None, TIMEOUT, &isolated()).await.unwrap();
    let r = release(&f.st, &a, f.id, &NewRelease { version: "2.0.0".into(), hardware: vec![f.v2], ..Default::default() }).await.unwrap();
    assert_eq!((r.tag.as_str(), r.commit.as_str()), ("fw-2.0.0", main.as_str()));
    // the same marker for another project or a lightweight tag: refused
    let other = format!("x\n\n{}", tag_marker(f.other_id, &guid));
    crate::gitrepo::run_env(&f.repo(), &["-c", "user.name=A", "-c", "user.email=a@x", "tag", "-a", "fw-2.1.0", "-m", &other, &main], None, TIMEOUT, &isolated()).await.unwrap();
    crate::gitrepo::run_env(&f.repo(), &["tag", "fw-2.2.0", &main], None, TIMEOUT, &isolated()).await.unwrap();
    for v in ["2.1.0", "2.2.0"] {
        let e = release(&f.st, &a, f.id, &NewRelease { version: v.into(), ..Default::default() }).await.unwrap_err().to_string();
        assert!(e.contains("gibt es im Firmware-Repository schon"), "{v}: {e}");
    }
}
