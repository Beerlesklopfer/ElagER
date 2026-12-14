// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tests of the project trash: hidden everywhere, files moved and back,
//! refusals, shared folders, rights and read-only access.

use super::*;
use crate::domain::projects;
use std::path::PathBuf;

struct Env {
    _dir: tempfile::TempDir,
    db: Db,
    fa: FileAccess,
    /// canonical `ProjektRoot`
    root: PathBuf,
    url: String,
}

/// A database plus `docs/projects` as `ProjektRoot`, firmware and release
/// folders outside the document root.
async fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(docs.join("projects")).unwrap();
    let (mut fa, w) = FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projects")).with_dav_writable(&[]);
    assert!(w.is_empty(), "{w:?}");
    fa.project_git = true;
    fa.firmware_root = Some(crate::firmwaregit::setup_root(&dir.path().join("data/firmware")).unwrap());
    fa.release_root = Some(crate::releasefiles::setup_root(&dir.path().join("data/releases")).unwrap());
    let root = fa.project_root.clone().unwrap();
    let dbdir = dir.path().join("db");
    std::fs::create_dir_all(&dbdir).unwrap();
    let db = crate::db::test_db(&dbdir).await;
    let url = format!("sqlite://{}", dbdir.join("test.sq3").display());
    Env { _dir: dir, db, fa, root, url }
}

fn actor() -> Actor {
    Actor::new("Anna")
}

/// A project with a folder `<root>/<folder>` (a file and a `.git` inside).
async fn project(e: &Env, name: &str, folder: Option<&str>) -> i64 {
    let mut d = crate::data! {"bezeichnung" => name};
    if let Some(f) = folder {
        let p = e.root.join(f);
        std::fs::create_dir_all(p.join(".git")).unwrap();
        std::fs::write(p.join("Board.kicad_pro"), "{}").unwrap();
        d.insert("handbuch".into(), Value::Text(p.display().to_string()));
    }
    projects::create(&e.db, &actor(), d).await.unwrap()
}

fn status(e: &anyhow::Error) -> &'static str {
    match e.downcast_ref::<super::super::DomainError>() {
        Some(super::super::DomainError::NotFound(_)) => "404",
        Some(super::super::DomainError::Conflict(_)) => "409",
        Some(super::super::DomainError::Invalid(_)) => "400",
        Some(super::super::DomainError::Locked(_)) => "423",
        _ if e.downcast_ref::<NeedsForce>().is_some() => "409",
        _ => "other",
    }
}

async fn guid(e: &Env, id: i64) -> String {
    crate::releasefiles::key(&super::super::firmware::project_guid(&crud::get(&e.db, "projekt", id).await.unwrap().unwrap()), id)
}

/// Delete hides the project in lists, tree, search, codes, overview, the
/// projects of a part and every by-id call; files move into the trash and
/// come back on restore; the trash lists it meanwhile.
#[tokio::test]
async fn delete_hides_and_restore_brings_back() {
    let e = env().await;
    let id = project(&e, "Dublette", Some("Dublette")).await;
    let keep = project(&e, "Bleibt", Some("Bleibt")).await;
    let g = guid(&e, id).await;
    let fw = crate::firmwaregit::repo_dir(&e.fa, id).unwrap();
    std::fs::create_dir_all(fw.join("refs")).unwrap();
    let rel = e.fa.release_root.clone().unwrap().join("hw").join(&g).join("rev");
    std::fs::create_dir_all(&rel).unwrap();
    std::fs::write(rel.join("gerber.zip"), "x").unwrap();
    // a part used in the project's BOM
    let mut tx = e.db.begin("t").await.unwrap();
    let typ = crud::insert(&mut tx, "tree_typ", &crate::data! {"bezeichnung" => "R"}).await.unwrap();
    let part = crud::insert(&mut tx, "bauteil", &crate::data! {"bezeichnung" => "R 1k", "tree_typ_id" => typ}).await.unwrap();
    crud::insert(&mut tx, "projektpos", &crate::data! {"projekt_id" => id, "bauteil_id" => part, "menge" => 1}).await.unwrap();
    tx.commit().await.unwrap();
    let before = super::super::misc::overview(&e.db).await.unwrap().projekte;

    let out = delete(&e.db, &e.fa, &actor(), id, false).await.unwrap();
    assert_eq!(out.moved.len(), 3, "{out:?}");
    assert!(out.notes.is_empty(), "{out:?}");
    let key = format!("{id}-{g}");
    let trash = e.root.join(TRASH_DIR).join(&key).join("Dublette");
    assert!(trash.join("Board.kicad_pro").is_file() && trash.join(".git").is_dir());
    assert!(!e.root.join("Dublette").exists());
    assert!(!fw.exists() && e.fa.firmware_root.as_ref().unwrap().join(TRASH_DIR).join(&key).join(format!("{id}.git/refs")).is_dir());
    assert!(e.fa.release_root.as_ref().unwrap().join(TRASH_DIR).join(&key).join("hw/rev/gerber.zip").is_file());
    // the trash is a dot path: never served
    assert!(!e.fa.allowed(&trash.join("Board.kicad_pro")));

    let ids = |rows: Vec<Row>| rows.iter().filter_map(|r| r.int("id")).collect::<Vec<_>>();
    assert_eq!(ids(projects::list(&e.db, None).await.unwrap()), vec![keep]);
    assert!(ids(projects::list(&e.db, Some("Dublette")).await.unwrap()).is_empty());
    assert!(!super::super::search::search(&e.db, "Dublette", 20).await.unwrap().iter().any(|h| h.kind == "projekt"));
    assert!(super::super::search::search(&e.db, &format!("EL-P{id}"), 20).await.unwrap().is_empty());
    assert_eq!(super::super::misc::overview(&e.db).await.unwrap().projekte, before - 1);
    assert!(super::super::parts::part_detail(&e.db, part).await.unwrap().projekte.is_empty());
    for r in [
        projects::detail(&e.db, id).await.err(),
        projects::availability(&e.db, id, 1.0).await.err(),
        projects::update(&e.db, &actor(), id, crate::data! {"info" => "x"}).await.err(),
        projects::move_to(&e.db, &actor(), id, Some(keep)).await.err(),
        projects::move_to(&e.db, &actor(), keep, Some(id)).await.err(),
        super::super::firmware::original_project(&e.db, id).await.err(),
        folderlocks::project_key(&e.db, &e.fa, id).await.err(),
    ] {
        let err = r.expect("refused");
        assert!(err.to_string().contains("Papierkorb"), "{err:#}");
    }
    // the trash flag only through delete/restore
    projects::update(&e.db, &actor(), keep, crate::data! {"geloescht" => 1}).await.unwrap();
    assert!(projects::detail(&e.db, keep).await.is_ok());
    let t = list(&e.db).await.unwrap();
    assert_eq!(ids(t.clone()), vec![id]);
    assert_eq!(t[0].text("bezeichnung").as_deref(), Some("Dublette"));
    assert!(status(&delete(&e.db, &e.fa, &actor(), id, false).await.unwrap_err()) == "409");

    let back = restore(&e.db, &e.fa, &actor(), id).await.unwrap();
    assert_eq!(back.moved.len(), 3, "{back:?}");
    assert!(e.root.join("Dublette/Board.kicad_pro").is_file() && e.root.join("Dublette/.git").is_dir());
    assert!(fw.join("refs").is_dir() && rel.join("gerber.zip").is_file());
    assert!(!e.root.join(TRASH_DIR).exists(), "emptied trash folders are removed");
    assert_eq!(projects::detail(&e.db, id).await.unwrap().projekt.int("geloescht"), None);
    assert_eq!(ids(projects::list(&e.db, None).await.unwrap()).len(), 2);
    assert!(list(&e.db).await.unwrap().is_empty());
    assert_eq!(status(&restore(&e.db, &e.fa, &actor(), id).await.unwrap_err()), "409");
    // the change is in the audit trail (UPDATE trigger)
    let n = e.db.scalar("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'projekt' AND row_id = ? AND op = 'U'", &[Value::Int(id)]).await.unwrap().as_i64().unwrap_or(0);
    assert!(n >= 2, "audit rows: {n}");
}

/// Sub-projects, a lock and releases refuse the delete (releases only without force).
#[tokio::test]
async fn refusals() {
    let e = env().await;
    let parent = project(&e, "Gruppe", None).await;
    let child = projects::create(&e.db, &actor(), crate::data! {"bezeichnung" => "Kind", "id_id" => parent}).await.unwrap();
    let err = delete(&e.db, &e.fa, &actor(), parent, true).await.unwrap_err();
    assert!(status(&err) == "409" && err.to_string().contains("Unterprojekt"), "{err:#}");
    delete(&e.db, &e.fa, &actor(), child, false).await.unwrap();
    assert_eq!(projects::detail(&e.db, parent).await.unwrap().kinder.len(), 0);
    delete(&e.db, &e.fa, &actor(), parent, false).await.unwrap();
    // a child comes back only after its parent; a new sub-project of a project in the trash is refused
    let err = restore(&e.db, &e.fa, &actor(), child).await.unwrap_err();
    assert!(status(&err) == "409" && err.to_string().contains("übergeordnete"), "{err:#}");
    assert!(projects::create(&e.db, &actor(), crate::data! {"bezeichnung" => "Neu", "id_id" => parent}).await.is_err());
    restore(&e.db, &e.fa, &actor(), parent).await.unwrap();
    restore(&e.db, &e.fa, &actor(), child).await.unwrap();

    // a lock (KiCad, elager-cli): refused even with force, nothing moved
    let locked = project(&e, "Gesperrt", Some("Gesperrt")).await;
    folderlocks::acquire(&e.db, &e.fa, &e.root.join("Gesperrt"), "Lea", None).await.unwrap();
    let err = delete(&e.db, &e.fa, &actor(), locked, true).await.unwrap_err();
    assert!(status(&err) == "409" && err.to_string().contains("Lea"), "{err:#}");
    assert!(e.root.join("Gesperrt/Board.kicad_pro").is_file());

    // revisions: only with force
    let rel = project(&e, "Freigegeben", Some("Freigegeben")).await;
    let r = crate::domain::revisions::NewRevision { version: "1.0".into(), revision: "A".into(), ohne_tag: true, ..Default::default() };
    crate::domain::revisions::release(&e.db, &actor(), rel, &r, None).await.unwrap();
    let err = delete(&e.db, &e.fa, &actor(), rel, false).await.unwrap_err();
    assert!(status(&err) == "409" && err.to_string().contains("1 Revision"), "{err:#}");
    assert!(e.root.join("Freigegeben").is_dir());
    // an older version row is not deleted on its own
    let old = crate::domain::revisions::unfreeze(&e.db, &actor(), rel).await.unwrap();
    assert_eq!(status(&delete(&e.db, &e.fa, &actor(), old, true).await.unwrap_err()), "400");
    delete(&e.db, &e.fa, &actor(), rel, true).await.unwrap();
    assert!(!e.root.join("Freigegeben").exists());
    // ... and follows its project into the trash
    assert!(projects::detail(&e.db, old).await.unwrap_err().to_string().contains("Papierkorb"));
    assert!(super::super::search::search(&e.db, &format!("EL-P{old}"), 5).await.unwrap().is_empty());

    // restore refuses while a folder of the same name exists again; nothing moves
    std::fs::create_dir_all(e.root.join("Freigegeben")).unwrap();
    let err = restore(&e.db, &e.fa, &actor(), rel).await.unwrap_err();
    assert!(status(&err) == "409" && err.to_string().contains("gibt es schon"), "{err:#}");
    assert!(projects::detail(&e.db, rel).await.is_err());
    std::fs::remove_dir(e.root.join("Freigegeben")).unwrap();
    restore(&e.db, &e.fa, &actor(), rel).await.unwrap();
    assert!(e.root.join("Freigegeben/Board.kicad_pro").is_file());
}

/// A folder another project in use points to stays; a folder outside
/// `ProjektRoot` stays too. The last project using it takes it along.
#[tokio::test]
async fn shared_folder_stays() {
    let e = env().await;
    let a = project(&e, "Import 1", Some("Gemeinsam")).await;
    let b = projects::create(&e.db, &actor(), crate::data! {"bezeichnung" => "Import 2", "handbuch" => e.root.join("Gemeinsam").display().to_string()}).await.unwrap();
    let out = delete(&e.db, &e.fa, &actor(), a, false).await.unwrap();
    assert!(out.moved.is_empty(), "{out:?}");
    assert!(out.notes[0].contains("Import 2"), "{out:?}");
    assert!(e.root.join("Gemeinsam/Board.kicad_pro").is_file());
    assert!(projects::detail(&e.db, b).await.is_ok());
    // b is the last one in use: its delete moves the folder
    let out = delete(&e.db, &e.fa, &actor(), b, false).await.unwrap();
    assert_eq!(out.moved.len(), 1, "{out:?}");
    assert!(!e.root.join("Gemeinsam").exists());
    restore(&e.db, &e.fa, &actor(), b).await.unwrap();
    assert!(e.root.join("Gemeinsam/Board.kicad_pro").is_file());

    // a sub-folder project: the folder holding another project's folder stays
    let outer = project(&e, "Außen", Some("Außen")).await;
    project(&e, "Innen", Some("Außen/Innen")).await;
    let out = delete(&e.db, &e.fa, &actor(), outer, false).await.unwrap();
    assert!(out.moved.is_empty() && out.notes[0].contains("Innen"), "{out:?}");
    // not directly below ProjektRoot: stays where it is
    let deep = project(&e, "Tief", Some("Ordner/Tief")).await;
    let out = delete(&e.db, &e.fa, &actor(), deep, false).await.unwrap();
    assert!(out.moved.is_empty() && out.notes[0].contains("nicht direkt"), "{out:?}");
    assert!(e.root.join("Ordner/Tief/Board.kicad_pro").is_file());
}

/// A database opened read-only changes nothing.
#[tokio::test]
async fn read_only_database() {
    let e = env().await;
    let id = project(&e, "Nur lesen", Some("NurLesen")).await;
    let ro = Db::connect(crate::db::ConnectOptions { url: e.url.clone(), readonly: true, create: false }).await.unwrap();
    let err = delete(&ro, &e.fa, &actor(), id, false).await.unwrap_err();
    assert!(status(&err) == "409" && err.to_string().contains("schreibgeschützt"), "{err:#}");
    assert!(e.root.join("NurLesen/Board.kicad_pro").is_file());
    assert!(restore(&ro, &e.fa, &actor(), id).await.is_err());
}

/// Optional: the same round trip on a disposable PostgreSQL / MySQL database
/// with the EleLa schema (`ELAGER_TEST_PG_URL`, `ELAGER_TEST_MYSQL_URL`);
/// skipped otherwise. The test row is removed afterwards.
#[tokio::test]
async fn other_dialects() {
    for var in ["ELAGER_TEST_PG_URL", "ELAGER_TEST_MYSQL_URL"] {
        let Some(url) = std::env::var(var).ok().filter(|u| !u.is_empty()) else { continue };
        let db = Db::connect(crate::db::ConnectOptions { url, readonly: false, create: false }).await.unwrap();
        let fa = FileAccess::default();
        let id = projects::create(&db, &actor(), crate::data! {"bezeichnung" => "elager-test Papierkorb"}).await.unwrap();
        let r = async {
            delete(&db, &fa, &actor(), id, false).await?;
            anyhow::ensure!(!projects::list(&db, Some("elager-test Papierkorb")).await?.iter().any(|r| r.int("id") == Some(id)), "{var}: still listed");
            anyhow::ensure!(list(&db).await?.iter().any(|r| r.int("id") == Some(id)), "{var}: not in the trash");
            restore(&db, &fa, &actor(), id).await?;
            projects::detail(&db, id).await?;
            Ok(())
        }
        .await;
        let mut tx = db.begin("t").await.unwrap();
        tx.execute("DELETE FROM projekt WHERE ID = ?", &[Value::Int(id)]).await.unwrap();
        tx.commit().await.unwrap();
        r.unwrap();
    }
}

/// One request against the in-process server (optional bearer token).
async fn send(addr: std::net::SocketAddr, method: &str, path: &str, token: Option<&str>, body: Option<String>) -> (u16, serde_json::Value) {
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
    let r = s.send_request(b.body(http_body_util::Full::new(bytes::Bytes::from(body.unwrap_or_default()))).unwrap()).await.unwrap();
    let status = r.status().as_u16();
    let bytes = r.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
}

async fn login(addr: std::net::SocketAddr, user: &str) -> String {
    let body = serde_json::json!({"name": user, "password": "geheim123", "client": "PC-T"}).to_string();
    let (s, v) = send(addr, "POST", "/api/cli/login", None, Some(body)).await;
    assert_eq!(s, 200, "{v}");
    v["token"].as_str().unwrap().to_string()
}

/// REST: the right `projekte` (Lea with "lesen" gets 403), force for releases,
/// the trash list, restore; an open network server refuses.
#[tokio::test(flavor = "multi_thread")]
async fn rest_rights() {
    use crate::githttp::testutil::{add_user, serve, state};
    let e = env().await;
    let id = project(&e, "Über REST", Some("UeberRest")).await;
    let r = crate::domain::revisions::NewRevision { version: "1".into(), revision: "A".into(), ohne_tag: true, ..Default::default() };
    crate::domain::revisions::release(&e.db, &actor(), id, &r, None).await.unwrap();

    // open network server (no users, no token): refused
    let open = serve(state(e.db.clone(), e.fa.clone())).await;
    let (s, v) = send(open, "DELETE", &format!("/api/projects/{id}?force=true"), None, None).await;
    assert_eq!(s, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("ohne --token"), "{v}");

    add_user(&e.db, "Root", "admin").await;
    add_user(&e.db, "Anna", "entwickler").await;
    add_user(&e.db, "Lea", "lesen").await;
    let addr = serve(state(e.db.clone(), e.fa.clone())).await;
    let (anna, lea) = (login(addr, "Anna").await, login(addr, "Lea").await);
    let (s, v) = send(addr, "DELETE", &format!("/api/projects/{id}?force=true"), Some(&lea), None).await;
    assert_eq!(s, 403, "{v}");
    let (s, v) = send(addr, "DELETE", &format!("/api/projects/{id}"), Some(&anna), None).await;
    assert_eq!(s, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("Revision") && v["code"] == "needs_force" && v["revisions"] == 1, "{v}");
    let (s, v) = send(addr, "DELETE", &format!("/api/projects/{id}?force=true"), Some(&anna), None).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["moved"][0]["what"], "Projektordner", "{v}");
    let (s, _) = send(addr, "GET", &format!("/api/projects/{id}"), Some(&lea), None).await;
    assert_eq!(s, 404);
    let (s, v) = send(addr, "GET", "/api/projects", Some(&lea), None).await;
    assert_eq!((s, v.as_array().map(Vec::len)), (200, Some(0)), "{v}");
    let (s, v) = send(addr, "GET", "/api/projects/trash", Some(&lea), None).await;
    assert_eq!(s, 200);
    assert_eq!(v[0]["id"].as_i64(), Some(id), "{v}");
    let (s, _) = send(addr, "POST", &format!("/api/projects/{id}/restore"), Some(&lea), Some("{}".into())).await;
    assert_eq!(s, 403);
    let (s, v) = send(addr, "POST", &format!("/api/projects/{id}/restore"), Some(&anna), Some("{}".into())).await;
    assert_eq!(s, 200, "{v}");
    assert!(e.root.join("UeberRest/Board.kicad_pro").is_file());
    let (s, _) = send(addr, "GET", &format!("/api/projects/{id}"), Some(&lea), None).await;
    assert_eq!(s, 200);
}
