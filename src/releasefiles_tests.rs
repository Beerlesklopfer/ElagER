// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tests of the files attached to releases over real HTTP (in-process server,
//! ephemeral port).

use super::*;
use crate::api::Shared;
use crate::domain::revisions::NewRevision;
use crate::githttp::testutil::{add_user, serve, state};

struct Fixture {
    dir: tempfile::TempDir,
    id: i64,
    /// an older version row of the project
    old_id: i64,
    /// hardware revisions: v1 (older), v2 (current, the project is frozen as it)
    v1: i64,
    v2: i64,
    /// a firmware release of the project
    fw: i64,
    other_id: i64,
    foreign_v: i64,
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
    fn header(&self, k: &str) -> String {
        self.headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
    }
}

const BOUNDARY: &str = "elagerReleaseGrenze7";

/// A multipart body: (field, file name or None, content).
fn multipart(parts: &[(&str, Option<&str>, &[u8])]) -> Vec<u8> {
    let mut b = Vec::new();
    for (k, name, data) in parts {
        match name {
            Some(n) => b.extend_from_slice(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{k}\"; filename=\"{n}\"\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes()),
            None => b.extend_from_slice(format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n").as_bytes()),
        }
        b.extend_from_slice(data);
        b.extend_from_slice(b"\r\n");
    }
    b.extend_from_slice(format!("--{BOUNDARY}--\r\n").as_bytes());
    b
}

async fn send(addr: std::net::SocketAddr, method: &str, path: &str, token: Option<&str>, headers: &[(&str, &str)], body: Option<(Vec<u8>, &str)>) -> Resp {
    use http_body_util::BodyExt;
    let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut s, conn) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(tcp)).await.unwrap();
    tokio::spawn(conn);
    let mut b = axum::http::Request::builder().method(method).uri(path).header("host", addr.to_string());
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    for (k, v) in headers {
        b = b.header(*k, *v);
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
        let body = serde_json::json!({"name": user, "password": "geheim123", "client": "PC-T"}).to_string().into_bytes();
        let r = send(self.addr, "POST", "/api/cli/login", None, &[], Some((body, "application/json"))).await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.json()["token"].as_str().unwrap().to_string()
    }
    async fn get(&self, path: &str, user: &str) -> Resp {
        let t = self.token(user).await;
        send(self.addr, "GET", &format!("/api{path}"), Some(&t), &[], None).await
    }
    async fn delete(&self, path: &str, user: &str) -> Resp {
        let t = self.token(user).await;
        send(self.addr, "DELETE", &format!("/api{path}"), Some(&t), &[], None).await
    }
    async fn upload(&self, path: &str, user: &str, parts: &[(&str, Option<&str>, &[u8])]) -> Resp {
        let t = self.token(user).await;
        send(self.addr, "POST", &format!("/api{path}"), Some(&t), &[], Some((multipart(parts), &format!("multipart/form-data; boundary={BOUNDARY}")))).await
    }
    fn hw(&self, vid: i64) -> String {
        format!("/projects/{}/revisions/{vid}/files", self.id)
    }
    fn fwp(&self) -> String {
        format!("/projects/{}/firmware/releases/{}/files", self.id, self.fw)
    }
    fn root(&self) -> PathBuf {
        self.st.files.release_root.clone().unwrap()
    }
}

fn rev(version: &str, revision: &str) -> NewRevision {
    NewRevision { version: version.into(), revision: revision.into(), ohne_tag: true, ..Default::default() }
}

fn sha(b: &[u8]) -> String {
    hex(&Sha256::digest(b))
}

/// Project `Netzteil` with two hardware revisions (1.0 A, 1.0 B – frozen as B),
/// an older version row and a firmware release; another project with a revision;
/// users Root (admin), Anna (entwickler) and Lea (lesen).
async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(docs.join("projects")).unwrap();
    let (mut files, w) = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projects")).with_dav_writable(&[]);
    assert!(w.is_empty(), "{w:?}");
    files.project_git = true;
    let rel = default_root(None, files.project_root.as_deref()).unwrap();
    assert_eq!(rel, std::fs::canonicalize(&docs).unwrap().join(DIR_NAME));
    // (inside the document root here: never served as a file, see below)
    let rel = dir.path().join("data").join(DIR_NAME);
    check_location(&rel, &files, &[]).unwrap();
    files.release_root = Some(setup_root(&rel).unwrap());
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
    let guid = fwdb::project_guid(&crate::db::crud::get(&db, "projekt", id).await.unwrap().unwrap());
    let fw = fwdb::insert(&db, &a, id, &guid, "1.0.0", "fw-1.0.0", "0123456789abcdef0123456789abcdef01234567", None, &[v2]).await.unwrap();
    let other_id = crate::domain::projects::create(&db, &a, crate::data! {"bezeichnung" => "Anderes"}).await.unwrap();
    let foreign_v = crate::domain::revisions::release(&db, &a, other_id, &rev("2.0", "A"), None).await.unwrap().version_id;
    let st = state(db, files);
    let addr = serve(st.clone()).await;
    Fixture { dir, id, old_id, v1, v2, fw, other_id, foreign_v, addr, st }
}

#[test]
fn names() {
    assert_eq!(clean_name("gerber.zip").unwrap(), "gerber.zip");
    assert_eq!(clean_name("  Netzteil Rev B.pdf ").unwrap(), "Netzteil Rev B.pdf");
    assert_eq!(clean_name("../../etc/passwd").unwrap(), "passwd");
    assert_eq!(clean_name(r"C:\Users\x\firmware.uf2").unwrap(), "firmware.uf2");
    assert_eq!(clean_name("Übersicht – ä.pdf").unwrap(), "Übersicht – ä.pdf");
    for bad in ["", " ", "/", "a/", ".env", ".hidden.bin", "..", "a<b", "a:b", "a|b", "a?b", "a*b", "a\"b", "a\u{0}b", "a\nb", "x.", "CON", "con.txt", "Lpt1.hex", "nul", &"x".repeat(NAME_MAX + 1)] {
        assert!(clean_name(bad).is_err(), "{bad:?}");
    }
    assert!(clean_name(&"x".repeat(NAME_MAX)).is_ok());
    assert_eq!(key("{6F9619FF-8B86-D011-B42D-00C04FC964FF}", 3), "6f9619ff-8b86-d011-b42d-00c04fc964ff");
    assert_eq!(key("", 3), "id-3");
    assert_eq!(key("../x", 4), "id-4");
    assert_eq!(Kind::parse("FW").unwrap(), Kind::Fw);
    assert!(Kind::parse("x").is_err());
    assert_eq!(served_mime("text/html"), "application/octet-stream");
    assert_eq!(served_mime("image/svg+xml"), "application/octet-stream");
    assert_eq!(served_mime("application/pdf"), "application/pdf");
    assert_eq!(mime_for("a.pdf"), "application/pdf");
    assert_eq!(mime_for("a.hex"), mime_for("a.hex")); // whatever mime_guess says, stable
    assert_eq!(http::disposition("Größe \"1\".bin"), "attachment; filename=\"Gr__e _1_.bin\"; filename*=UTF-8''Gr%C3%B6%C3%9Fe%20%221%22%2Ebin");
}

/// Upload (two files in one request) to the frozen current revision, list,
/// download with checksum and headers, 304 on the ETag, overview.
#[tokio::test(flavor = "multi_thread")]
async fn round_trip_frozen_revision() {
    let f = fixture().await;
    let a: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let b = b"G04 Gerber*\nM02*\n".to_vec();
    let r = f.upload(&f.hw(f.v2), "Anna", &[("note", None, b"Fertigung JLC".as_slice()), ("file", Some("firmware.bin"), &a), ("file", Some("Netzteil-gerber.zip"), &b)]).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let v = r.json();
    assert_eq!(v.as_array().map(Vec::len), Some(2), "{v}");
    let bin = v.as_array().unwrap().iter().find(|x| x["name"] == "firmware.bin").unwrap().clone();
    assert_eq!(bin["size"], a.len() as u64);
    assert_eq!(bin["sha256"], sha(&a));
    assert_eq!(bin["note"], "Fertigung JLC");
    assert_eq!(bin["created_by"], "Anna");
    assert_eq!(bin["kind"], "hw");
    // stored below releases/hw/<project GUID>/<revision GUID>/, no temp file left
    let t = resolve(&f.st.db, Kind::Hw, f.id, f.v2).await.unwrap();
    let dir = t.dir(&f.root());
    assert!(dir.starts_with(f.root().join("hw")));
    assert!(!t.projekt_guid.is_empty() && dir.to_string_lossy().contains(&key(&t.projekt_guid, 0)));
    assert_eq!(std::fs::read(dir.join("firmware.bin")).unwrap(), a);
    let left: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left.len(), 2, "{left:?}");

    // reading: any login
    let r = f.get(&f.hw(f.v2), "Lea").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json().as_array().map(Vec::len), Some(2));
    let url = bin["url"].as_str().unwrap().strip_prefix("/api").unwrap().to_string();
    let r = f.get(&url, "Lea").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.body, a);
    assert_eq!(sha(&r.body), bin["sha256"].as_str().unwrap());
    assert_eq!(r.header("content-length"), a.len().to_string());
    assert_eq!(r.header("x-content-type-options"), "nosniff");
    assert_eq!(r.header("etag"), format!("\"{}\"", sha(&a)));
    assert_eq!(r.header("x-elager-sha256"), sha(&a));
    assert!(r.header("content-disposition").starts_with("attachment;") && r.header("content-disposition").contains("firmware.bin"), "{}", r.header("content-disposition"));
    assert!(!r.header("content-type").is_empty());
    let t = f.token("Lea").await;
    let r = send(f.addr, "GET", &format!("/api{url}"), Some(&t), &[("if-none-match", &format!("\"{}\"", sha(&a)))], None).await;
    assert_eq!(r.status, 304);
    assert!(r.body.is_empty());
    // without login: 401 (the server has users)
    let r = send(f.addr, "GET", &format!("/api{url}"), None, &[], None).await;
    assert_eq!(r.status, 401);
    // the project overview has them, with the limits
    let r = f.get(&format!("/projects/{}/release-files", f.id), "Lea").await;
    let v = r.json();
    assert_eq!((v["available"].as_bool(), v["table"].as_bool(), v["writable"].as_bool()), (Some(true), Some(true), Some(true)), "{v}");
    assert_eq!(v["files"].as_array().map(Vec::len), Some(2));
    assert_eq!(v["file_max"], FILE_MAX);
    assert_eq!(v["upload_allowed"], false, "Lea may not attach: {v}");
    assert_eq!(f.get(&format!("/projects/{}/release-files", f.id), "Anna").await.json()["upload_allowed"], true);
    assert_eq!(v["total_max"], TOTAL_MAX);
    // never served as a file (also if the folder were inside a document root)
    let mut fa = f.st.files.clone();
    fa.roots.push(f.dir.path().canonicalize().unwrap());
    assert!(!fa.allowed(&dir.join("firmware.bin").canonicalize().unwrap()));
    fa.release_root = None;
    assert!(fa.allowed(&dir.join("firmware.bin").canonicalize().unwrap()), "only release_root keeps it out");
}

/// Rights: `lesen` may only read; a write without users needs the token or
/// loopback; names are sanitized; duplicates refused (also in one request,
/// then nothing is stored); delete with `projekte`, journaled.
#[tokio::test(flavor = "multi_thread")]
async fn rights_names_duplicates_delete() {
    let f = fixture().await;
    let path = f.hw(f.v1);
    let r = f.upload(&path, "Lea", &[("file", Some("a.bin"), b"123")]).await;
    assert_eq!(r.status, 403, "{}", r.text());
    let r = f.upload(&path, "Anna", &[("file", Some("../../x/a.bin"), b"123")]).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()[0]["name"], "a.bin");
    for bad in [".env", "con.txt", "a:b.bin", ""] {
        let r = f.upload(&path, "Anna", &[("file", Some(bad), b"123")]).await;
        assert_eq!(r.status, 400, "{bad}: {}", r.text());
    }
    // duplicates: same name, other case, twice in one request (nothing of it stored)
    for n in ["a.bin", "A.BIN"] {
        let r = f.upload(&path, "Anna", &[("file", Some(n), b"456")]).await;
        assert_eq!(r.status, 409, "{n}: {}", r.text());
        assert!(r.text().contains("nie ersetzt"), "{}", r.text());
    }
    let r = f.upload(&path, "Anna", &[("file", Some("b.bin"), b"1"), ("file", Some("B.bin"), b"2")]).await;
    assert_eq!(r.status, 409, "{}", r.text());
    let r = f.upload(&path, "Anna", &[("note", None, b"x")]).await;
    assert_eq!(r.status, 400, "{}", r.text());
    let r = f.upload(&path, "Anna", &[("file", Some("leer.bin"), b"")]).await;
    assert_eq!(r.status, 400, "{}", r.text());
    let list = f.get(&path, "Lea").await.json();
    assert_eq!(list.as_array().map(|l| l.iter().map(|x| x["name"].as_str().unwrap().to_string()).collect::<Vec<_>>()), Some(vec!["a.bin".to_string()]));
    let t = resolve(&f.st.db, Kind::Hw, f.id, f.v1).await.unwrap();
    let dir = t.dir(&f.root());
    let on_disk: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(on_disk, vec!["a.bin".to_string()], "no temp files, nothing of the refused uploads");
    // the content stays as uploaded (never replaced)
    assert_eq!(std::fs::read(dir.join("a.bin")).unwrap(), b"123");

    // delete: Lea no, Anna yes; then gone from list and disk, download 404
    let fid = list[0]["id"].as_i64().unwrap();
    let r = f.delete(&format!("{path}/{fid}"), "Lea").await;
    assert_eq!(r.status, 403);
    let r = f.delete(&format!("{path}/{fid}?sha256={}", sha(b"anders")), "Anna").await;
    assert_eq!(r.status, 409, "another file under this ID: {}", r.text());
    let r = f.delete(&format!("{path}/{fid}?sha256={}", sha(b"123")), "Anna").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(!dir.join("a.bin").exists());
    assert_eq!(f.get(&path, "Lea").await.json().as_array().map(Vec::len), Some(0));
    assert_eq!(f.get(&format!("{path}/{fid}"), "Lea").await.status, 404);
    assert_eq!(f.delete(&format!("{path}/{fid}"), "Anna").await.status, 404);
    // the name is free again
    let r = f.upload(&path, "Anna", &[("file", Some("a.bin"), b"neu")]).await;
    assert_eq!(r.status, 200, "{}", r.text());

    // an open network server without token and users: no write at all
    let dir2 = tempfile::tempdir().unwrap();
    let db2 = crate::db::test_db(dir2.path()).await;
    let a = Actor::new("t");
    let id2 = crate::domain::projects::create(&db2, &a, crate::data! {"bezeichnung" => "X"}).await.unwrap();
    let v2 = crate::domain::revisions::release(&db2, &a, id2, &rev("1", "A"), None).await.unwrap().version_id;
    let mut fa = f.st.files.clone();
    fa.release_root = Some(setup_root(&dir2.path().join(DIR_NAME)).unwrap());
    let st2 = state(db2, fa);
    let addr2 = serve(st2).await;
    let r = send(addr2, "GET", &format!("/api/projects/{id2}/release-files"), None, &[], None).await;
    assert_eq!((r.json()["writable"].as_bool(), r.json()["upload_allowed"].as_bool()), (Some(true), Some(false)), "{}", r.text());
    let r = send(addr2, "POST", &format!("/api/projects/{id2}/revisions/{v2}/files"), None, &[], Some((multipart(&[("file", Some("a.bin"), b"1")]), &format!("multipart/form-data; boundary={BOUNDARY}")))).await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains("ohne --token"), "{}", r.text());
}

/// Size limits: per file and per release (checked while streaming), file count.
#[tokio::test(flavor = "multi_thread")]
async fn size_limits() {
    let f = fixture().await;
    let tmp = f.dir.path().join("lim");
    std::fs::create_dir_all(&tmp).unwrap();
    // per file
    let mut r = Receiver::new(&tmp, "x.bin".into(), 0).await.unwrap().limits(10, 100);
    r.write(b"12345").await.unwrap();
    let e = r.write(b"678901").await.err().unwrap().to_string();
    assert!(e.contains("zu groß"), "{e}");
    drop(r);
    // per release, counting what is there already
    let mut r = Receiver::new(&tmp, "y.bin".into(), 95).await.unwrap().limits(10, 100);
    let e = r.write(b"123456").await.err().unwrap().to_string();
    assert!(e.contains("Zu viele Daten"), "{e}");
    drop(r);
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0, "temp files removed");

    // end to end: a release already near the total limit refuses more
    let path = f.hw(f.v1);
    let r = f.upload(&path, "Anna", &[("file", Some("klein.bin"), b"1234")]).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let fid = r.json()[0]["id"].as_i64().unwrap();
    f.st.db.execute_raw(&format!("UPDATE {TABLE} SET Groesse = {} WHERE ID = {fid}", TOTAL_MAX - 10)).await.unwrap();
    let r = f.upload(&path, "Anna", &[("file", Some("mehr.bin"), &[7u8; 20])]).await;
    assert_eq!(r.status, 400, "{}", r.text());
    assert!(r.text().contains("Zu viele Daten"), "{}", r.text());
    let r = f.upload(&path, "Anna", &[("file", Some("passt.bin"), &[7u8; 5])]).await;
    assert_eq!(r.status, 200, "{}", r.text());
    // the number of files
    f.st.db.execute_raw(&format!("UPDATE {TABLE} SET Groesse = 1")).await.unwrap();
    let t = resolve(&f.st.db, Kind::Hw, f.id, f.v1).await.unwrap();
    let (pg, rg) = (t.projekt_guid.clone(), t.ref_guid.clone());
    for i in 0..(FILES_MAX - 2) {
        f.st.db
            .execute_raw(&format!(
                "INSERT INTO {TABLE} (Art, Projekt_ID, Projekt_GUID, Ref_ID, Ref_GUID, Dateiname, Groesse, Sha256, Erstellt_Am) VALUES ('hw', {}, '{pg}', {}, '{rg}', 'f{i}.bin', 1, 'x', '2026-12-14 10:00:00')",
                f.id, f.v1
            ))
            .await
            .unwrap();
    }
    let r = f.upload(&path, "Anna", &[("file", Some("zuviel.bin"), b"1")]).await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains(&format!("Höchstens {FILES_MAX} Dateien")), "{}", r.text());
}

/// Firmware releases take files too; all files of a release as one ZIP.
#[tokio::test(flavor = "multi_thread")]
async fn firmware_and_zip() {
    let f = fixture().await;
    let elf = vec![0x7fu8, b'E', b'L', b'F', 1, 2, 3];
    let r = f.upload(&f.fwp(), "Anna", &[("file", Some("netzteil.elf"), &elf), ("file", Some("netzteil.uf2"), b"UF2\n")]).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()[0]["kind"], "fw");
    let t = resolve(&f.st.db, Kind::Fw, f.id, f.fw).await.unwrap();
    assert_eq!(t.label, "fw-1.0.0");
    assert!(t.dir(&f.root()).starts_with(f.root().join("fw")));
    let r = f.get(&format!("{}/zip", f.fwp()), "Lea").await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.header("content-type"), "application/zip");
    assert_eq!(r.header("x-content-type-options"), "nosniff");
    assert!(r.header("content-disposition").contains("Netzteil-fw-1.0.0.zip"), "{}", r.header("content-disposition"));
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(r.body)).unwrap();
    let mut names: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..z.len() {
        use std::io::Read;
        let mut e = z.by_index(i).unwrap();
        let mut d = Vec::new();
        e.read_to_end(&mut d).unwrap();
        names.push((e.name().unwrap().to_string(), d));
    }
    names.sort();
    assert_eq!(names, vec![("netzteil.elf".to_string(), elf.clone()), ("netzteil.uf2".to_string(), b"UF2\n".to_vec())]);
    // a release without files: 404
    assert_eq!(f.get(&format!("{}/zip", f.hw(f.v1)), "Lea").await.status, 404);
    // a file changed outside ElageR: 409 instead of other bytes
    std::fs::write(t.dir(&f.root()).join("netzteil.uf2"), b"anders und laenger").unwrap();
    assert_eq!(f.get(&format!("{}/zip", f.fwp()), "Lea").await.status, 409);
    // the overview lists both kinds per release
    let v = f.get(&format!("/projects/{}/release-files", f.id), "Lea").await.json();
    assert!(v["files"].as_array().unwrap().iter().all(|x| x["kind"] == "fw" && x["ref_id"] == f.fw), "{v}");
}

/// Older version rows answer 404 naming the current project, foreign
/// releases 404, a reused ID (other GUID) 409 – as for the firmware.
#[tokio::test(flavor = "multi_thread")]
async fn ids_and_guids() {
    let f = fixture().await;
    let r = f.get(&format!("/projects/{}/revisions/{}/files", f.old_id, f.v1), "Lea").await;
    assert_eq!(r.status, 404, "{}", r.text());
    assert!(r.text().contains("älterer Versionsstand"), "{}", r.text());
    let r = f.upload(&format!("/projects/{}/revisions/{}/files", f.id, f.foreign_v), "Anna", &[("file", Some("a.bin"), b"1")]).await;
    assert_eq!(r.status, 404, "{}", r.text());
    let r = f.upload(&format!("/projects/{}/firmware/releases/{}/files", f.other_id, f.fw), "Anna", &[("file", Some("a.bin"), b"1")]).await;
    assert_eq!(r.status, 404, "{}", r.text());
    assert_eq!(f.get(&format!("/projects/{}/revisions/999999/files", f.id), "Lea").await.status, 404);

    // a revision ID that now names another revision (new IDGUID): the files stay hidden
    let r = f.upload(&f.hw(f.v1), "Anna", &[("file", Some("a.bin"), b"1")]).await;
    assert_eq!(r.status, 200, "{}", r.text());
    f.st.db.execute_raw(&format!("UPDATE projektversion SET IDGUID = '{{00000000-0000-0000-0000-0000000000aa}}' WHERE ID = {}", f.v1)).await.unwrap();
    let r = f.get(&f.hw(f.v1), "Lea").await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains("anderen Freigabe"), "{}", r.text());
    let v = f.get(&format!("/projects/{}/release-files", f.id), "Lea").await.json();
    assert_eq!(v["files"].as_array().map(Vec::len), Some(0), "left out of the overview: {v}");
    assert_eq!(v["conflicts"][0]["ref_id"], f.v1, "and named as conflict: {v}");
    assert!(v["conflicts"][0]["error"].as_str().unwrap_or_default().contains("anderen Freigabe"), "{v}");
    // a firmware release made for another project (GUID): 409
    f.st.db.execute_raw(&format!("UPDATE {} SET Projekt_GUID = 'fremd' WHERE ID = {}", fwdb::TABLE, f.fw)).await.unwrap();
    let r = f.get(&f.fwp(), "Lea").await;
    assert_eq!(r.status, 409, "{}", r.text());
    // the project ID reused (new project GUID): the overview refuses
    f.st.db.execute_raw(&format!("UPDATE projekt SET IDGUID = '{{00000000-0000-0000-0000-000000000042}}' WHERE ID = {}", f.id)).await.unwrap();
    let r = f.get(&format!("/projects/{}/release-files", f.id), "Lea").await;
    assert_eq!(r.status, 409, "{}", r.text());
    assert!(r.text().contains("anderen Projekt"), "{}", r.text());
}

/// Read-only database and a server without folder: uploads refused, reading fine.
#[tokio::test(flavor = "multi_thread")]
async fn not_writable() {
    let f = fixture().await;
    let mut s = (*f.st).clone();
    s.files.release_root = None;
    let st = std::sync::Arc::new(s);
    let e = prepare(&st.db, &st.files, Kind::Hw, f.id, f.v1).await.err().unwrap().to_string();
    assert!(e.contains("Keine Ablage"), "{e}");
    let ov = overview(&st.db, &st.files, f.id).await.unwrap();
    assert!(!ov.available && !ov.writable && ov.table);
    let mut ro = (*f.st).clone();
    ro.db.readonly = true;
    let e = prepare(&ro.db, &ro.files, Kind::Hw, f.id, f.v1).await.err().unwrap().to_string();
    assert!(e.contains("schreibgeschützt"), "{e}");
}

/// The folder: never inside the project storage, a WebDAV-writable folder, the
/// firmware repositories or holding HOME / a document root.
#[test]
fn location() {
    let dir = tempfile::tempdir().unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(docs.join("projects")).unwrap();
    std::fs::create_dir_all(docs.join("dav")).unwrap();
    let (mut fa, w) = crate::files::FileAccess::new(std::slice::from_ref(&docs), &[]).unwrap().with_project_root(&docs.join("projects")).with_dav_writable(&[docs.join("dav")]);
    assert!(w.is_empty(), "{w:?}");
    fa.firmware_root = Some(dir.path().join("data/firmware"));
    assert!(check_location(&dir.path().join("data/releases"), &fa, &[]).is_ok());
    assert!(check_location(&docs.join("projects/releases"), &fa, &[]).unwrap_err().contains("Projektordner-Ablage"));
    assert!(check_location(&docs.join("dav/releases"), &fa, &[]).unwrap_err().contains("WebDAV"));
    assert!(check_location(&dir.path().join("data/firmware/releases"), &fa, &[]).unwrap_err().contains("Firmware"));
    assert!(check_location(&dir.path().join("data"), &fa, &[]).unwrap_err().contains("Firmware"));
    assert!(check_location(dir.path(), &fa, &[]).is_err());
    let home = dir.path().join("data2/home");
    assert!(check_location(&dir.path().join("data2"), &fa, &[home]).unwrap_err().contains("Heimat"));
    assert_eq!(default_root(Some(Path::new("/var/lib/elager/library.git")), Some(Path::new("/srv/p"))), Some(PathBuf::from("/var/lib/elager/releases")));
    assert_eq!(default_root(None, Some(Path::new("/srv/data/projects"))), Some(PathBuf::from("/srv/data/releases")));
    assert_eq!(default_root(None, None), None);
}

/// v18 → v19 creates the table; a second upgrade and the statements themselves are harmless.
#[tokio::test]
async fn ddl_upgrade_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    assert!(available(&*db.schema().await));
    db.execute_raw(&format!("DROP TABLE {TABLE}")).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 18 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(!available(&*db.schema().await));
    assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(18));
    assert!(available(&*db.schema().await));
    assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), None);
    let v = crate::db::ddl::DDL_VERSION;
    assert_eq!(v, MIN_DDL_VERSION);
    assert_eq!(db.locked_ddl(99, &crate::db::ddl::upgrade_statements(db.backend)).await.unwrap(), Some(v));
    db.execute_raw(&format!("UPDATE elager_meta SET val = {v} WHERE name = 'ddl_version'")).await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(available(&*db.schema().await));
    for b in [crate::db::Backend::Sqlite, crate::db::Backend::Postgres, crate::db::Backend::MySql] {
        let s = crate::db::ddl::upgrade_statements(b).join(";\n");
        assert!(s.contains("CREATE TABLE IF NOT EXISTS elager_release_file"), "{b:?}");
        assert!(s.contains("elager_release_file_ref"), "{b:?}");
        let un = crate::db::ddl::uninstall_statements(b, &["bauteil".to_string()], true).join(";\n");
        assert!(!un.contains("elager_release_file"), "kept on --purge: {b:?}");
    }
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
    use base64::Engine;
    let f = fixture().await;
    let data = b"%PDF-1.4 Schaltplan".to_vec();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
    let (err, v) = mcp(&f.st, "add_release_file", serde_json::json!({"project_id": f.id, "kind": "hw", "release_id": f.v2, "name": "Schaltplan.pdf", "data_base64": b64, "note": "KI"})).await;
    assert!(!err, "{v}");
    assert_eq!(v["files"][0]["sha256"], sha(&data));
    assert_eq!(v["files"][0]["mime"], "application/pdf");
    let (err, v) = mcp(&f.st, "add_release_file", serde_json::json!({"project_id": f.id, "kind": "hw", "release_id": f.v2, "name": "schaltplan.PDF", "data_base64": b64})).await;
    assert!(err && v.to_string().contains("schon"), "{v}");
    let (err, v) = mcp(&f.st, "add_release_file", serde_json::json!({"project_id": f.id, "kind": "fw", "release_id": f.fw, "name": "fw.bin", "data_base64": format!("data:application/octet-stream;base64,{b64}")})).await;
    assert!(!err, "{v}");
    let (err, v) = mcp(&f.st, "add_release_file", serde_json::json!({"project_id": f.id, "kind": "hw", "release_id": f.v2, "name": "x.bin", "data_base64": "!!kein base64"})).await;
    assert!(err && v.to_string().contains("Base64"), "{v}");
    let big = "A".repeat((MCP_MAX / 3 + 10) * 4);
    let (err, v) = mcp(&f.st, "add_release_file", serde_json::json!({"project_id": f.id, "kind": "hw", "release_id": f.v2, "name": "gross.bin", "data_base64": big})).await;
    assert!(err && v.to_string().contains("zu groß"), "{v}");
    let (err, v) = mcp(&f.st, "add_release_file", serde_json::json!({"project_id": f.id, "kind": "hw", "release_id": f.v2, "name": ".env", "data_base64": b64})).await;
    assert!(err, "{v}");
    let (err, v) = mcp(&f.st, "release_files", serde_json::json!({"project_id": f.id, "kind": "hw", "release_id": f.v2})).await;
    assert!(!err && v["files"].as_array().map(Vec::len) == Some(1) && v["release"]["label"] == "1.0 Rev. B", "{v}");
    let (err, v) = mcp(&f.st, "release_files", serde_json::json!({"project_id": f.id})).await;
    assert!(!err && v["files"].as_array().map(Vec::len) == Some(2), "{v}");
    let (err, v) = mcp(&f.st, "release_files", serde_json::json!({"project_id": f.id, "kind": "hw"})).await;
    assert!(err, "{v}");
    let (err, v) = mcp(&f.st, "release_files", serde_json::json!({"project_id": f.old_id})).await;
    assert!(err && v.to_string().contains("älterer Versionsstand"), "{v}");
    // read-only AI: no upload
    let mut ro = (*f.st).clone();
    ro.ai_readonly = true;
    let ro = std::sync::Arc::new(ro);
    let (err, _) = mcp(&ro, "add_release_file", serde_json::json!({"project_id": f.id, "kind": "hw", "release_id": f.v1, "name": "y.bin", "data_base64": b64})).await;
    assert!(err, "read-only");
    let (err, _) = mcp(&ro, "release_files", serde_json::json!({"project_id": f.id})).await;
    assert!(!err, "listing is read-only");
}

/// A row edited by hand with a path as name is never followed (409 for
/// download, ZIP and delete); stale temporary uploads are cleared; a release
/// deleted during an upload gets nothing; IDs are not reused after a delete.
#[tokio::test(flavor = "multi_thread")]
async fn hardening() {
    let f = fixture().await;
    let path = f.hw(f.v1);
    let r = f.upload(&path, "Anna", &[("file", Some("a.bin"), b"123")]).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let fid = r.json()[0]["id"].as_i64().unwrap();
    // outside the release folder: a file that must stay untouched
    let victim = f.root().join("hw").join("geheim.txt");
    std::fs::write(&victim, b"x").unwrap();
    f.st.db.execute_raw(&format!("UPDATE {TABLE} SET Dateiname = '../geheim.txt' WHERE ID = {fid}")).await.unwrap();
    assert_eq!(f.get(&format!("{path}/{fid}"), "Lea").await.status, 409);
    assert_eq!(f.get(&format!("{path}/zip"), "Lea").await.status, 409);
    assert_eq!(f.delete(&format!("{path}/{fid}"), "Anna").await.status, 409);
    assert!(victim.exists());
    f.st.db.execute_raw(&format!("UPDATE {TABLE} SET Dateiname = 'a.bin' WHERE ID = {fid}")).await.unwrap();

    // no ID twice (SQLite AUTOINCREMENT): delete the newest, upload again
    assert_eq!(f.delete(&format!("{path}/{fid}"), "Anna").await.status, 200);
    let r = f.upload(&path, "Anna", &[("file", Some("b.bin"), b"456")]).await;
    assert!(r.json()[0]["id"].as_i64().unwrap() > fid, "{}", r.text());

    // stale temporary files go, fresh ones stay
    let t = resolve(&f.st.db, Kind::Hw, f.id, f.v1).await.unwrap();
    let dir = t.dir(&f.root());
    std::fs::write(dir.join(".upload-alt.part"), b"x").unwrap();
    std::fs::write(dir.join(".upload-neu.part"), b"x").unwrap();
    std::fs::write(dir.join(".andere"), b"x").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    std::fs::File::options().write(true).open(dir.join(".upload-alt.part")).unwrap().set_modified(old).unwrap();
    prepare(&f.st.db, &f.st.files, Kind::Hw, f.id, f.v1).await.unwrap();
    assert!(!dir.join(".upload-alt.part").exists());
    assert!(dir.join(".upload-neu.part").exists() && dir.join(".andere").exists());
    std::fs::remove_file(dir.join(".upload-neu.part")).unwrap();
    std::fs::remove_file(dir.join(".andere")).unwrap();

    // the revision gets another GUID while the upload runs: nothing is stored
    let p = prepare(&f.st.db, &f.st.files, Kind::Hw, f.id, f.v1).await.unwrap();
    let mut rc = Receiver::new(&p.dir, "c.bin".into(), p.bytes).await.unwrap();
    rc.write(b"789").await.unwrap();
    let inc = rc.finish().await.unwrap();
    f.st.db.execute_raw(&format!("UPDATE projektversion SET IDGUID = '{{00000000-0000-0000-0000-0000000000bb}}' WHERE ID = {}", f.v1)).await.unwrap();
    let e = commit(&f.st.db, &Actor::new("Anna"), &p, vec![inc], None).await.err().unwrap().to_string();
    assert!(e.contains("während des Hochladens"), "{e}");
    assert!(!p.dir.join("c.bin").exists());
    assert!(std::fs::read_dir(&p.dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with(".upload-")));
}
