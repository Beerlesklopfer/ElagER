// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tests of the project repositories and the client lock API over real HTTP
//! (in-process server, ephemeral port) with the real `git` program.

use super::*;
use crate::domain::Actor;
use crate::githttp::testutil::{add_user, git, git_available, request, serve, state};
use crate::gitrepo::TIMEOUT;

struct Fixture {
    dir: tempfile::TempDir,
    /// the project folder (canonical)
    folder: PathBuf,
    id: i64,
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
    fn url(&self, user: &str) -> String {
        format!("http://{user}:geheim123@{}{}", self.addr, url_path(self.id))
    }
    async fn lock(&self, method: &str, user: &str, query: &str) -> (u16, serde_json::Value) {
        let (st, _, body) = request(self.addr, method, &format!("/api/folder-lock?project={}{query}", self.id), Some(user), &[]).await;
        (st, serde_json::from_str(&body).unwrap_or(serde_json::Value::Null))
    }
    async fn server_git(&self, args: &[&str]) -> String {
        crate::gitrepo::run_env(&self.folder, args, None, TIMEOUT, &isolated()).await.unwrap().text()
    }
}

/// A project folder `Netzteil` directly below the project root, with files
/// that must never be committed; users Root (admin), Anna and Ben (entwickler:
/// may push) and Lea (lesen: may only read).
async fn fixture() -> Option<Fixture> {
    if !git_available() {
        eprintln!("git fehlt – Test übersprungen");
        return None;
    }
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    let folder = docs.join("projects/Netzteil");
    std::fs::create_dir_all(folder.join("Netzteil-backups")).unwrap();
    std::fs::create_dir_all(docs.join("anderswo/Fremd")).unwrap();
    for (n, c) in [
        ("Netzteil.kicad_pro", "{}"),
        ("Netzteil.kicad_sch", "(kicad_sch)"),
        ("notiz.txt", "Notiz"),
        ("~Netzteil.kicad_pro.lck", "{}"),
        ("Netzteil-backups/Netzteil-2026.zip", "zip"),
        ("notiz.txt~", "alt"),
        (".env", "TOKEN=x"),
        ("EleLa.ini", "Password=x"),
        ("fp-info-cache", "cache"),
    ] {
        std::fs::write(folder.join(n), c).unwrap();
    }
    let (mut files, w) = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projects")).with_dav_writable(&[docs.join("projects")]);
    assert!(w.is_empty(), "{w:?}");
    assert!(files.project_root.is_some(), "{:?}", files.project_root_error);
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
    Some(Fixture { dir, folder, id, addr, st })
}

#[test]
fn addresses() {
    assert_eq!(parse("/git/projects/12.git/info/refs"), Some((12, "/info/refs")));
    assert_eq!(parse("/git/projects/7.git/git-receive-pack"), Some((7, "/git-receive-pack")));
    for bad in [
        "/git/projects/0.git/info/refs",
        "/git/projects/012.git/info/refs",
        "/git/projects/-1.git/info/refs",
        "/git/projects/+1.git/info/refs",
        "/git/projects/1a.git/info/refs",
        "/git/projects/%31.git/info/refs",
        "/git/projects/../1.git/info/refs",
        "/git/projects/.git/info/refs",
        "/git/projects/99999999999999999999.git/info/refs",
        "/git/projects/Netzteil.git/info/refs",
        "/git/library.git/info/refs",
    ] {
        assert_eq!(parse(bad), None, "{bad}");
    }
    // what follows the ID only passes as one of the smart-HTTP endpoints
    let (_, rest) = parse("/git/projects/1.git/../2.git/info/refs").unwrap();
    assert_eq!(crate::githttp::endpoint(&axum::http::Method::GET, rest, Some("service=git-upload-pack")), None);
    let (_, rest) = parse("/git/projects/1.git.git/info/refs").unwrap();
    assert_eq!(crate::githttp::endpoint(&axum::http::Method::GET, rest, Some("service=git-upload-pack")), None);
    assert_eq!(url_path(5), "/git/projects/5.git");
}

#[tokio::test(flavor = "multi_thread")]
async fn first_access_imports_with_filter() {
    let Some(f) = fixture().await else { return };
    let (home, work) = (f.home(), f.work());
    // without login: 401, so git asks
    let (st, _, _) = request(f.addr, "GET", &format!("{}/info/refs?service=git-upload-pack", url_path(f.id)), None, &[]).await;
    assert_eq!(st, 401);
    // a read never creates the repository, also not with the right `projekte`
    for u in ["Lea", "Anna"] {
        let (ok, out) = git(&home, &work, &["clone", "-q", &f.url(u), "x"]).await;
        assert!(!ok && out.contains("noch kein Git-Repository"), "{u}: {out}");
    }
    assert!(!f.folder.join(".git").exists());
    // taking the lock does
    let (st, v) = f.lock("POST", "Anna", "&workstation=PC-A").await;
    assert_eq!((st, &v["repo_error"]), (200, &serde_json::Value::Null), "{v}");
    assert!(f.folder.join(".git").is_dir());
    f.lock("DELETE", "Anna", "&workstation=PC-A").await;
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Anna"), "anna"]).await;
    assert!(ok, "{out}");
    let ls = f.server_git(&["ls-tree", "-r", "--name-only", "HEAD"]).await;
    for p in ["Netzteil.kicad_pro", "Netzteil.kicad_sch", "notiz.txt", ".gitignore"] {
        assert!(ls.lines().any(|l| l == p), "{p} missing: {ls}");
    }
    for p in ["~Netzteil.kicad_pro.lck", "Netzteil-backups/Netzteil-2026.zip", "notiz.txt~", ".env", "EleLa.ini", "fp-info-cache"] {
        assert!(!ls.lines().any(|l| l == p), "{p} must not be committed: {ls}");
        // (the release of the lock removed the KiCad lock file, as every release in ElagER does)
        assert!(p.ends_with(".lck") || f.folder.join(p).is_file(), "{p} stays in the folder");
    }
    assert!(work.join("anna/Netzteil.kicad_pro").is_file());
    assert!(!work.join("anna/EleLa.ini").exists());
    // now a reader may clone
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Lea"), "lea"]).await;
    assert!(ok, "{out}");
    // the withheld files left in the folder do not block a release tag
    crate::gitrepo::create_tag(&f.folder, "v1.0-A", "Rev A", "T", "pc").await.unwrap();
    let (ok, out) = git(&home, &work.join("lea"), &["fetch", "-q", "--tags", "origin"]).await;
    assert!(ok, "{out}");
    let (_, tags) = git(&home, &work.join("lea"), &["tag", "-l"]).await;
    assert_eq!(tags.trim(), "v1.0-A");
    // only the branch and the revision tags are shown
    let (_, refs) = git(&home, &work.join("lea"), &["ls-remote", "origin"]).await;
    assert!(!refs.contains("refs/elager") && !refs.contains("incoming"), "{refs}");
    // a reader does not even get the push advertisement
    let (st, _, _) = request(f.addr, "GET", &format!("{}/info/refs?service=git-receive-pack", url_path(f.id)), Some("Lea"), &[]).await;
    assert_eq!(st, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn push_needs_the_lock_of_the_pusher() {
    let Some(f) = fixture().await else { return };
    let (home, work) = (f.home(), f.work());
    // the repository comes with the first lock
    f.lock("POST", "Anna", "").await;
    f.lock("DELETE", "Anna", "").await;
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Anna"), "anna"]).await;
    assert!(ok, "{out}");
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Anna"), "anna2"]).await;
    assert!(ok, "{out}");
    let anna = work.join("anna");
    std::fs::write(anna.join("neu.txt"), "von Anna").unwrap();
    git(&home, &anna, &["add", "-A"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "Neu"]).await;
    // without the lock
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "HEAD"]).await;
    assert!(!ok, "push without lock must fail: {out}");
    assert!(out.contains("nicht gesperrt"), "{out}");
    assert!(!f.folder.join("neu.txt").exists());
    // with the lock held by Ben
    let (st, v) = f.lock("POST", "Ben", "&workstation=PC-B").await;
    assert_eq!(st, 200, "{v}");
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "HEAD"]).await;
    assert!(!ok, "push under Ben's lock must fail: {out}");
    assert!(out.contains("Ben"), "{out}");
    assert!(!f.folder.join("neu.txt").exists());
    let (st, v) = f.lock("DELETE", "Ben", "&workstation=PC-B").await;
    assert_eq!((st, v["released"].as_bool()), (200, Some(true)), "{v}");
    // Anna's lock on workstation PC-A: only from there
    let (st, v) = f.lock("POST", "Anna", "&workstation=PC-A&client_id=c-1").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["git_url"], url_path(f.id));
    let (ok, out) = git(&home, &anna, &["push", "-q", "origin", "HEAD"]).await;
    assert!(!ok, "push without workstation must fail: {out}");
    assert!(out.contains("PC-A"), "{out}");
    let (ok, out) = git(&home, &anna, &["-c", "http.extraHeader=X-ElageR-Workstation: PC-B", "push", "-q", "origin", "HEAD"]).await;
    assert!(!ok, "push from another workstation must fail: {out}");
    let ws = ["-c", "http.extraHeader=X-ElageR-Workstation: PC-A"];
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD"]].concat()).await;
    assert!(ok, "{out}");
    // the folder follows the push
    assert_eq!(std::fs::read_to_string(f.folder.join("neu.txt")).unwrap(), "von Anna");
    assert_eq!(f.server_git(&["status", "--porcelain", "--untracked-files=no"]).await, "");
    // and the reflog names Anna
    assert_eq!(f.server_git(&["log", "-g", "-1", "--format=%gn", "HEAD@{0}"]).await.lines().next().unwrap_or(""), "Anna");
    // the second clone is behind: a forced push would throw the commit away
    let anna2 = work.join("anna2");
    std::fs::write(anna2.join("anders.txt"), "y").unwrap();
    git(&home, &anna2, &["add", "-A"]).await;
    git(&home, &anna2, &["commit", "-q", "-m", "Anders"]).await;
    let (ok, out) = git(&home, &anna2, &[&ws[..], &["push", "-q", "--force", "origin", "HEAD"]].concat()).await;
    assert!(!ok, "non-fast-forward must be refused: {out}");
    assert!(!f.folder.join("anders.txt").exists());
    let branch = f.server_git(&["symbolic-ref", "--short", "HEAD"]).await;
    // no deletion, no tags (revisions are ElagER's), no other branches
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", &format!(":{branch}")]].concat()).await;
    assert!(!ok, "deleting the branch must be refused: {out}");
    git(&home, &anna, &["tag", "v9-Z"]).await;
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "v9-Z"]].concat()).await;
    assert!(!ok, "tags must be refused: {out}");
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD:refs/heads/neben"]].concat()).await;
    assert!(!ok, "other branches must be refused: {out}");
    assert_eq!(f.server_git(&["tag", "-l"]).await, "");
    assert_eq!(f.server_git(&["branch", "--format=%(refname:short)"]).await, branch);
    // a change in the server's folder that is not committed: the push is refused, nothing overwritten
    std::fs::write(f.folder.join("notiz.txt"), "auf dem Server geändert").unwrap();
    std::fs::write(anna.join("notiz.txt"), "vom Client").unwrap();
    git(&home, &anna, &["commit", "-q", "-am", "Notiz"]).await;
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD"]].concat()).await;
    assert!(!ok, "push into a changed folder must fail: {out}");
    assert_eq!(std::fs::read_to_string(f.folder.join("notiz.txt")).unwrap(), "auf dem Server geändert");
    // the backups stay where they are
    assert!(f.folder.join("Netzteil-backups/Netzteil-2026.zip").is_file());
    std::fs::write(f.folder.join("notiz.txt"), "Notiz").unwrap();
    git(&home, &anna, &["reset", "-q", "--hard", "HEAD~1"]).await;
    let head = f.server_git(&["rev-parse", "HEAD"]).await;
    // a pushed file over an ignored one on the server: refused, the server's file stays
    std::fs::write(anna.join("fp-info-cache"), "vom Client").unwrap();
    git(&home, &anna, &["add", "-f", "fp-info-cache"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "Cache"]).await;
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD"]].concat()).await;
    assert!(!ok, "push over an ignored server file must fail: {out}");
    assert!(out.contains("Projektordner auf dem Server"), "{out}");
    assert_eq!(std::fs::read_to_string(f.folder.join("fp-info-cache")).unwrap(), "cache");
    assert_eq!(f.server_git(&["rev-parse", "HEAD"]).await, head, "branch did not move");
    git(&home, &anna, &["reset", "-q", "--hard", "HEAD~1"]).await;
    // withheld paths never reach the folder: settings, hidden entries, backups
    for (name, what) in [("EleLa.ini", "Password=client"), (".env", "X=1"), ("Netzteil-backups", "Datei statt Ordner"), ("sub/.ssh/id", "k")] {
        let p = anna.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, what).unwrap();
        git(&home, &anna, &["add", "-f", name]).await;
        git(&home, &anna, &["commit", "-q", "-m", name]).await;
        let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD"]].concat()).await;
        assert!(!ok && out.contains("gesperrte Pfade"), "{name}: {out}");
        assert_eq!(f.server_git(&["rev-parse", "HEAD"]).await, head, "{name}: branch did not move");
        git(&home, &anna, &["reset", "-q", "--hard", "HEAD~1"]).await;
        std::fs::remove_file(&p).ok();
    }
    assert_eq!(std::fs::read_to_string(f.folder.join("EleLa.ini")).unwrap(), "Password=x");
    assert!(f.folder.join("Netzteil-backups/Netzteil-2026.zip").is_file());
    // after all refusals a good push still goes through
    std::fs::write(anna.join("gut.txt"), "ok").unwrap();
    git(&home, &anna, &["add", "gut.txt"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "Gut"]).await;
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD"]].concat()).await;
    assert!(ok, "{out}");
    assert!(f.folder.join("gut.txt").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn lock_api_acquire_conflict_refresh_release() {
    let Some(f) = fixture().await else { return };
    // GET: free
    let (st, v) = f.lock("GET", "Lea", "").await;
    assert_eq!((st, v["locked"].as_bool()), (200, Some(false)), "{v}");
    // a reader may not lock
    let (st, _) = f.lock("POST", "Lea", "&workstation=PC-L").await;
    assert_eq!(st, 403);
    // Anna takes it on PC-A
    let (st, v) = f.lock("POST", "Anna", "&workstation=PC-A&client_id=c-1").await;
    assert_eq!((st, v["new"].as_bool()), (200, Some(true)), "{v}");
    assert_eq!((v["lock"]["user"].as_str(), v["lock"]["workstation"].as_str(), v["lock"]["client_id"].as_str()), (Some("Anna"), Some("PC-A"), Some("c-1")));
    assert_eq!(v["lock"]["project_id"].as_i64(), Some(f.id));
    // again from there: kept (refresh)
    let (st, v) = f.lock("POST", "Anna", "&workstation=pc-a").await;
    assert_eq!((st, v["new"].as_bool()), (200, Some(false)), "{v}");
    // Ben: 423 with the holder and workstation
    let (st, v) = f.lock("POST", "Ben", "&workstation=PC-B").await;
    assert_eq!(st, 423, "{v}");
    assert_eq!((v["lock"]["user"].as_str(), v["lock"]["workstation"].as_str()), (Some("Anna"), Some("PC-A")));
    assert!(v["error"].as_str().unwrap().contains("Anna (Arbeitsplatz PC-A)"), "{v}");
    // Anna on another workstation: 423 as well
    let (st, _) = f.lock("POST", "Anna", "&workstation=PC-X").await;
    assert_eq!(st, 423);
    // refresh: the holder on the workstation; not Ben, not another workstation
    let (st, v) = f.lock("PUT", "Anna", "&workstation=PC-A").await;
    assert_eq!(st, 200, "{v}");
    assert!(v["lock"]["refreshed"].as_str().is_some_and(|s| s.len() == 19), "{v}");
    assert_eq!(f.lock("PUT", "Ben", "&workstation=PC-B").await.0, 423);
    assert_eq!(f.lock("PUT", "Anna", "&workstation=PC-X").await.0, 423);
    // the project shows it (GUI), with the workstation
    let shown = crate::api::project_with_lock(&f.st, f.id).await.unwrap();
    assert_eq!(shown["lock"]["workstation"].as_str(), Some("PC-A"));
    // release: not from another workstation unless forced, not by Ben; the admin may
    let (st, v) = f.lock("DELETE", "Anna", "&workstation=PC-X").await;
    assert_eq!(st, 409, "{v}");
    let (st, _) = f.lock("DELETE", "Ben", "").await;
    assert_eq!(st, 403);
    let (st, v) = f.lock("DELETE", "Root", "").await;
    assert_eq!((st, v["released"].as_bool()), (200, Some(true)), "{v}");
    // forced release by the holder from elsewhere
    f.lock("POST", "Anna", "&workstation=PC-A").await;
    let (st, v) = f.lock("DELETE", "Anna", "&workstation=PC-X&force=1").await;
    assert_eq!((st, v["released"].as_bool()), (200, Some(true)), "{v}");
    // refresh without a lock
    assert_eq!(f.lock("PUT", "Anna", "&workstation=PC-A").await.0, 409);
    // a lock without workstation (KiCad over WebDAV, the GUI) is taken over by the holder's client
    crate::domain::folderlocks::acquire(&f.st.db, &f.st.files, &f.folder, "Anna", None).await.unwrap();
    let (st, v) = f.lock("POST", "Anna", "&workstation=PC-A").await;
    assert_eq!((st, v["new"].as_bool(), v["lock"]["workstation"].as_str()), (200, Some(false), Some("PC-A")), "{v}");
    // bad input
    let (st, _, _) = request(f.addr, "GET", "/api/folder-lock?project=abc", Some("Anna"), &[]).await;
    assert_eq!(st, 400);
    let (st, _, _) = request(f.addr, "GET", "/api/folder-lock?project=99999", Some("Anna"), &[]).await;
    assert_eq!(st, 404);
    let long = "x".repeat(101);
    assert_eq!(f.lock("POST", "Ben", &format!("&workstation={long}")).await.0, 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_project_folders_below_the_root() {
    let Some(f) = fixture().await else { return };
    let db = &f.st.db;
    let actor = Actor::new("t");
    // a project whose folder lies elsewhere, one with a subfolder of a project folder
    let elsewhere = std::fs::canonicalize(f.dir.path().join("docs/anderswo/Fremd")).unwrap();
    let other = crate::domain::projects::create(db, &actor, crate::data! {"bezeichnung" => "Fremd", "handbuch" => elsewhere.to_string_lossy().into_owned()}).await.unwrap();
    std::fs::create_dir_all(f.folder.join("sub")).unwrap();
    let sub = crate::domain::projects::create(db, &actor, crate::data! {"bezeichnung" => "Sub", "handbuch" => f.folder.join("sub").to_string_lossy().into_owned()}).await.unwrap();
    let none = crate::domain::projects::create(db, &actor, crate::data! {"bezeichnung" => "Ohne"}).await.unwrap();
    for id in [other, sub, none, 999_999] {
        let (st, _, body) = request(f.addr, "GET", &format!("/git/projects/{id}.git/info/refs?service=git-upload-pack"), Some("Anna"), &[]).await;
        assert_eq!(st, 404, "#{id}: {body}");
    }
    assert!(!elsewhere.join(".git").exists() && !f.folder.join("sub/.git").exists());
    // nothing but the smart-HTTP endpoints, nothing outside the repository
    for p in [
        format!("/git/projects/{}.git/config", f.id),
        format!("/git/projects/{}.git/HEAD", f.id),
        format!("/git/projects/{}.git/info/refs", f.id),
        format!("/git/projects/{}.git/../../library.git/info/refs?service=git-upload-pack", f.id),
        format!("/git/projects/{}.git/%2e%2e/%2e%2e/db/test.sq3", f.id),
        "/git/projects/%2e%2e/library.git/info/refs?service=git-upload-pack".to_string(),
        "/git/projects/Netzteil.git/info/refs?service=git-upload-pack".to_string(),
        "/git/projects/".to_string(),
    ] {
        let (st, _, body) = request(f.addr, "GET", &p, Some("Anna"), &[]).await;
        assert_eq!(st, 404, "{p}: {body}");
    }
    // an older version row points at the current project
    let old = crate::domain::projects::create(db, &actor, crate::data! {"bezeichnung" => "Netzteil alt", "handbuch" => f.folder.to_string_lossy().into_owned()}).await.unwrap();
    db.execute_raw(&format!("UPDATE projekt SET ID_ID_Version = {} WHERE ID = {old}", f.id)).await.unwrap();
    let (st, _, body) = request(f.addr, "GET", &format!("/git/projects/{old}.git/info/refs?service=git-upload-pack"), Some("Anna"), &[]).await;
    assert_eq!(st, 404, "{body}");
    assert!(body.contains(&format!("Projekt #{}", f.id)), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn absent_in_local_mode() {
    let Some(f) = fixture().await else { return };
    let mut files = f.st.files.clone();
    files.project_git = false;
    let dbdir = f.dir.path().join("db2");
    std::fs::create_dir_all(&dbdir).unwrap();
    let db = crate::db::test_db(&dbdir).await;
    let addr = serve(state(db, files)).await;
    let (st, _, _) = request(addr, "GET", &format!("{}/info/refs?service=git-upload-pack", url_path(f.id)), None, &[]).await;
    assert_eq!(st, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn project_detail_has_git_url() {
    let Some(f) = fixture().await else { return };
    let mut s = std::sync::Arc::try_unwrap(state(f.st.db.clone(), f.st.files.clone())).ok().unwrap();
    s.token = Some("tok".into());
    let addr = serve(std::sync::Arc::new(s)).await;
    let bearer = [("authorization", "Bearer tok")];
    let (st, _, body) = request(addr, "GET", &format!("/api/projects/{}", f.id), None, &bearer).await;
    assert_eq!(st, 200, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["git_url"].as_str(), Some(format!("http://{addr}/git/projects/{}.git", f.id).as_str()), "{v}");
    let (_, _, body) = request(addr, "GET", "/api/info", None, &bearer).await;
    assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap()["project_git"], true);
    // a project without folder has none
    let none = crate::domain::projects::create(&f.st.db, &Actor::new("t"), crate::data! {"bezeichnung" => "Ohne"}).await.unwrap();
    let (_, _, body) = request(addr, "GET", &format!("/api/projects/{none}"), None, &bearer).await;
    assert!(serde_json::from_str::<serde_json::Value>(&body).unwrap()["git_url"].is_null(), "{body}");
}

/// Deleting a KiCad lock file over WebDAV does not end a lock a client took for
/// its workstation (only locks that came from lock files end that way).
#[tokio::test(flavor = "multi_thread")]
async fn lock_file_removal_keeps_a_client_lock() {
    let Some(f) = fixture().await else { return };
    let lck = "/dav/docs/projects/Netzteil/~Netzteil.kicad_sch.lck";
    let (st, v) = f.lock("POST", "Anna", "&workstation=PC-A").await;
    assert_eq!(st, 200, "{v}");
    let (st, _, body) = request(f.addr, "PUT", lck, Some("Anna"), &[]).await;
    assert!((200..300).contains(&st), "{st} {body}");
    let (st, _, body) = request(f.addr, "DELETE", lck, Some("Anna"), &[]).await;
    assert!((200..300).contains(&st), "{st} {body}");
    let (_, v) = f.lock("GET", "Anna", "").await;
    assert_eq!((v["locked"].as_bool(), v["lock"]["workstation"].as_str()), (Some(true), Some("PC-A")), "{v}");
    // a lock taken by a lock file still ends with it
    f.lock("DELETE", "Anna", "&workstation=PC-A").await;
    request(f.addr, "PUT", lck, Some("Anna"), &[]).await;
    assert_eq!(f.lock("GET", "Anna", "").await.1["locked"].as_bool(), Some(true));
    request(f.addr, "DELETE", lck, Some("Anna"), &[]).await;
    assert_eq!(f.lock("GET", "Anna", "").await.1["locked"].as_bool(), Some(false));
}

/// Follow-ups of the #132 review: symlinks and submodules are refused, a
/// detached HEAD on the server refuses the push, a damaged staging repository
/// is rebuilt, new folders holding only withheld files are no change.
#[tokio::test(flavor = "multi_thread")]
async fn push_refuses_links_and_detached_head_and_repairs_staging() {
    let Some(f) = fixture().await else { return };
    let (home, work) = (f.home(), f.work());
    let (st, v) = f.lock("POST", "Anna", "&workstation=PC-A").await;
    assert_eq!(st, 200, "{v}");
    let (ok, out) = git(&home, &work, &["clone", "-q", &f.url("Anna"), "anna"]).await;
    assert!(ok, "{out}");
    let anna = work.join("anna");
    let ws = ["-c", "http.extraHeader=X-ElageR-Workstation: PC-A"];
    let head = f.server_git(&["rev-parse", "HEAD"]).await;
    // a symlink (made in the index: works on every system)
    std::fs::write(anna.join("ziel.txt"), "/etc/passwd").unwrap();
    let (_, sha) = git(&home, &anna, &["hash-object", "-w", "ziel.txt"]).await;
    std::fs::remove_file(anna.join("ziel.txt")).unwrap();
    git(&home, &anna, &["update-index", "--add", "--cacheinfo", &format!("120000,{},link", sha.trim())]).await;
    git(&home, &anna, &["commit", "-q", "-m", "Link"]).await;
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD"]].concat()).await;
    assert!(!ok && out.contains("symbolische Links"), "{out}");
    assert_eq!(f.server_git(&["rev-parse", "HEAD"]).await, head);
    git(&home, &anna, &["reset", "-q", "--hard", "HEAD~1"]).await;
    // a submodule entry
    let (ok, out) = git(&home, &anna, &["update-index", "--add", "--cacheinfo", &format!("160000,{},modul", head.trim())]).await;
    assert!(ok, "{out}");
    let (ok, out) = git(&home, &anna, &["commit", "-q", "-m", "Modul"]).await;
    assert!(ok, "{out}");
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD"]].concat()).await;
    assert!(!ok && out.contains("Submodule"), "{out}");
    assert_eq!(f.server_git(&["rev-parse", "HEAD"]).await, head);
    git(&home, &anna, &["reset", "-q", "--hard", "HEAD~1"]).await;
    // a detached HEAD on the server: refused before anything is received
    let branch = f.server_git(&["symbolic-ref", "--short", "HEAD"]).await;
    f.server_git(&["checkout", "-q", "--detach"]).await;
    std::fs::write(anna.join("neu.txt"), "x").unwrap();
    git(&home, &anna, &["add", "neu.txt"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "Neu"]).await;
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD"]].concat()).await;
    assert!(!ok && out.contains("detached HEAD"), "{out}");
    assert!(!f.folder.join("neu.txt").exists());
    f.server_git(&["checkout", "-q", &branch]).await;
    // the staging repository lost its alternates: rebuilt, the push goes through
    let alternates = f.folder.join(".git/elager-incoming.git/objects/info/alternates");
    assert!(alternates.is_file(), "staging exists after the advertisement");
    std::fs::remove_file(&alternates).unwrap();
    let (ok, out) = git(&home, &anna, &[&ws[..], &["push", "-q", "origin", "HEAD"]].concat()).await;
    assert!(ok, "{out}");
    assert!(f.folder.join("neu.txt").is_file());
    assert!(alternates.is_file());
    // a new folder with only a backup file in it: no change that blocks a release
    std::fs::create_dir_all(f.folder.join("Neu")).unwrap();
    std::fs::write(f.folder.join("Neu/notiz.txt~"), "alt").unwrap();
    assert_eq!(crate::gitrepo::changes(&f.folder).await.unwrap(), Vec::<String>::new());
    std::fs::write(f.folder.join("Neu/echt.txt"), "neu").unwrap();
    assert_eq!(crate::gitrepo::changes(&f.folder).await.unwrap(), vec!["?? Neu/echt.txt".to_string()]);
}

/// A lock on a project folder that is writable over WebDAV but does not lie
/// below ProjektRoot: the lock works, no repository, no repo_error.
#[tokio::test(flavor = "multi_thread")]
async fn lock_outside_the_root_has_no_repo_error() {
    let Some(f) = fixture().await else { return };
    let docs = f.dir.path().join("docs");
    let (mut files, w) = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[])
        .unwrap()
        .with_project_root(&docs.join("projects"))
        .with_dav_writable(&[docs.join("projects"), docs.join("anderswo")]);
    assert!(w.is_empty(), "{w:?}");
    files.project_git = true;
    let elsewhere = std::fs::canonicalize(docs.join("anderswo/Fremd")).unwrap();
    let other = crate::domain::projects::create(&f.st.db, &Actor::new("t"), crate::data! {"bezeichnung" => "Fremd", "handbuch" => elsewhere.to_string_lossy().into_owned()}).await.unwrap();
    let addr = serve(state(f.st.db.clone(), files)).await;
    let (st, _, body) = request(addr, "POST", &format!("/api/folder-lock?project={other}&workstation=PC-A"), Some("Anna"), &[]).await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
    assert_eq!(st, 200, "{body}");
    assert!(v["repo_error"].is_null(), "{v}");
    assert!(!elsewhere.join(".git").exists());
}

/// A variant over HTTP: its own address and lock, clone with -b, a push moves
/// only its branch (the folder stays on main), the main line's lock and
/// frozen state do not matter, its own frozen state does.
#[tokio::test(flavor = "multi_thread")]
async fn variant_lines_push_side_by_side() {
    let Some(f) = fixture().await else { return };
    let (home, work) = (f.home(), f.work());
    assert_eq!(parse_line("/git/projects/12@RPI-2.git/info/refs"), Some((12, Some("RPI-2".into()), "/info/refs")));
    for bad in ["/git/projects/12@.git/info/refs", "/git/projects/12@main.git/x", "/git/projects/12@a.b.git/x", "/git/projects/12@-x.git/x", "/git/projects/@RPI.git/x"] {
        assert_eq!(parse_line(bad), None, "{bad}");
    }
    assert_eq!(line_url_path(5, Some("RPI")), "/git/projects/5@RPI.git");
    assert_eq!(line_url_path(5, Some("main")), "/git/projects/5.git");
    // the repository comes with the first lock; then the variant RPI from main
    f.lock("POST", "Anna", "&workstation=PC-A").await;
    let actor = Actor::new("Anna");
    let nv = crate::domain::variants::NewVariant { name: "RPI".into(), base: None, display_name: None };
    crate::domain::variants::create(&f.st.db, &actor, f.id, &f.folder, &nv).await.unwrap();
    let main_head = f.server_git(&["rev-parse", "HEAD"]).await;
    // an unknown variant: 404 for git and the lock
    let (st, _) = f.lock("POST", "Ben", "&variant=XYZ&workstation=PC-B").await;
    assert_eq!(st, 404);
    let url = format!("http://Ben:geheim123@{}{}", f.addr, line_url_path(f.id, Some("RPI")));
    let (ok, out) = git(&home, &work, &["clone", "-q", "-b", "variante/RPI", &url, "ben"]).await;
    assert!(ok, "{out}");
    let ben = work.join("ben");
    // Ben's lock on RPI while Anna holds main (in any case of the name)
    let (st, v) = f.lock("POST", "Ben", "&variant=rpi&workstation=PC-B").await;
    assert_eq!(st, 200, "{v}");
    assert_eq!((v["lock"]["variant"].as_str(), v["git_url"].as_str()), (Some("RPI"), Some(line_url_path(f.id, Some("RPI")).as_str())));
    std::fs::write(ben.join("rpi.txt"), "Raspberry").unwrap();
    git(&home, &ben, &["add", "rpi.txt"]).await;
    git(&home, &ben, &["commit", "-q", "-m", "RPI"]).await;
    let ws = ["-c", "http.extraHeader=X-ElageR-Workstation: PC-B"];
    let (ok, out) = git(&home, &ben, &[&ws[..], &["push", "-q", "origin", "HEAD:refs/heads/variante/RPI"]].concat()).await;
    assert!(ok, "{out}");
    let pushed = git(&home, &ben, &["rev-parse", "HEAD"]).await.1.trim().to_string();
    assert_eq!(f.server_git(&["rev-parse", "refs/heads/variante/RPI"]).await, pushed);
    // the folder stays on main, untouched
    assert_eq!(f.server_git(&["rev-parse", "HEAD"]).await, main_head);
    assert_eq!(f.server_git(&["symbolic-ref", "--short", "HEAD"]).await, "main");
    assert!(!f.folder.join("rpi.txt").exists());
    // the variant's address takes nothing but its branch
    let (ok, out) = git(&home, &ben, &[&ws[..], &["push", "-q", "origin", "HEAD:refs/heads/main"]].concat()).await;
    assert!(!ok, "main over the variant address must be refused: {out}");
    // Anna holds main, not RPI: her push to RPI is refused
    let url_anna = format!("http://Anna:geheim123@{}{}", f.addr, line_url_path(f.id, Some("RPI")));
    let (ok, out) = git(&home, &work, &["clone", "-q", "-b", "variante/RPI", &url_anna, "anna"]).await;
    assert!(ok, "{out}");
    let anna = work.join("anna");
    std::fs::write(anna.join("a.txt"), "x").unwrap();
    git(&home, &anna, &["add", "a.txt"]).await;
    git(&home, &anna, &["commit", "-q", "-m", "A"]).await;
    let (ok, out) = git(&home, &anna, &["-c", "http.extraHeader=X-ElageR-Workstation: PC-A", "push", "-q", "origin", "HEAD:refs/heads/variante/RPI"]).await;
    assert!(!ok && out.contains("Ben"), "{out}");
    // frozen main does not stop RPI, frozen RPI does
    let r = crate::domain::revisions::NewRevision { version: "1.0".into(), revision: "A".into(), ohne_tag: true, ..Default::default() };
    crate::domain::revisions::release(&f.st.db, &actor, f.id, &r, None).await.unwrap();
    std::fs::write(ben.join("rpi.txt"), "Raspberry 2").unwrap();
    git(&home, &ben, &["commit", "-q", "-am", "RPI 2"]).await;
    let (ok, out) = git(&home, &ben, &[&ws[..], &["push", "-q", "origin", "HEAD:refs/heads/variante/RPI"]].concat()).await;
    assert!(ok, "main frozen, RPI not: {out}");
    let rv = crate::domain::revisions::NewRevision { variante: Some("RPI".into()), ohne_tag: false, ..r };
    let rel = crate::domain::revisions::release(&f.st.db, &actor, f.id, &rv, Some(f.folder.clone())).await.unwrap();
    assert_eq!(rel.tag.as_deref(), Some("v1.0-RPI-A"));
    std::fs::write(ben.join("rpi.txt"), "Raspberry 3").unwrap();
    git(&home, &ben, &["commit", "-q", "-am", "RPI 3"]).await;
    let (ok, out) = git(&home, &ben, &[&ws[..], &["push", "-q", "origin", "HEAD:refs/heads/variante/RPI"]].concat()).await;
    assert!(!ok && out.contains("Variante RPI") && out.contains("eingefroren"), "{out}");
    // the variant's tag is fetched with it
    let (ok, out) = git(&home, &ben, &["fetch", "-q", "--tags", "origin"]).await;
    assert!(ok, "{out}");
    assert!(git(&home, &ben, &["tag", "-l"]).await.1.contains("v1.0-RPI-A"));
    // the project detail names the variant's lock; release over the API
    let d = crate::api::project_with_lock(&f.st, f.id).await.unwrap();
    assert_eq!(d["variant_locks"][0]["variant"], "RPI", "{d}");
    // a locked line means KiCad is open: no release, also not for the holder (409)
    let e = crate::api::check_kicad_closed(&f.st, f.id, Some("rpi")).await.unwrap_err();
    assert!(e.to_string().contains("Projekt in KiCad schließen, dann freigeben") && e.to_string().contains("Ben"), "{e}");
    assert!(matches!(e.downcast_ref::<crate::domain::DomainError>(), Some(crate::domain::DomainError::Conflict(_))), "{e}");
    let e = crate::api::check_kicad_closed(&f.st, f.id, None).await.unwrap_err().to_string();
    assert!(e.contains("Projekt in KiCad schließen") && e.contains("Anna"), "{e}");
    let (st, v) = f.lock("DELETE", "Ben", "&variant=RPI&workstation=PC-B").await;
    assert_eq!((st, v["released"].as_bool()), (200, Some(true)), "{v}");
    crate::api::check_kicad_closed(&f.st, f.id, Some("RPI")).await.unwrap();
    let (st, v) = f.lock("GET", "Ben", "").await;
    assert_eq!((st, v["lock"]["user"].as_str()), (200, Some("Anna")), "main lock stays: {v}");

    // a variant that vanished while (or after) its lock was taken: no new lock
    // for it, but the lock left behind can still be seen and released
    let nv = crate::domain::variants::NewVariant { name: "Weg".into(), base: None, display_name: None };
    crate::domain::variants::create(&f.st.db, &actor, f.id, &f.folder, &nv).await.unwrap();
    let (st, v) = f.lock("POST", "Ben", "&variant=Weg&workstation=PC-B").await;
    assert_eq!(st, 200, "{v}");
    {
        let mut tx = f.st.db.begin("t").await.unwrap();
        tx.execute("DELETE FROM elager_projektlinie WHERE Name_Klein = 'weg'", &[]).await.unwrap();
        tx.commit().await.unwrap();
    }
    let (st, v) = f.lock("POST", "Ben", "&variant=Weg&workstation=PC-B").await;
    assert_eq!(st, 404, "no lock for a variant that does not exist: {v}");
    let (st, v) = f.lock("GET", "Ben", "&variant=weg").await;
    assert_eq!((st, v["lock"]["variant"].as_str()), (200, Some("Weg")), "{v}");
    let (st, v) = f.lock("DELETE", "Ben", "&variant=WEG&workstation=PC-B").await;
    assert_eq!((st, v["released"].as_bool()), (200, Some(true)), "{v}");
    assert!(crate::domain::folderlocks::of_project_all(&f.st.db, &f.st.files, f.id).await.unwrap().iter().all(|l| l.variant.is_none()));
}
