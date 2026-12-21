// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The KiCad HTTP library over HTTP: JSON shape as KiCad reads it, access,
//! what is listed, stock and place fields.

use super::*;
use crate::data;
use crate::db::crud::insert;
use crate::db::Db;
use crate::domain::Actor;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Resp {
    status: u16,
    head: String,
    body: String,
}

impl Resp {
    fn json(&self) -> J {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("kein JSON ({e}): {}", self.body))
    }
}

async fn http(addr: std::net::SocketAddr, path: &str, headers: &[(&str, &str)]) -> Resp {
    http_host(addr, &addr.to_string(), path, headers).await
}

async fn http_host(addr: std::net::SocketAddr, host: &str, path: &str, headers: &[(&str, &str)]) -> Resp {
    let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    tcp.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    tcp.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).to_string();
    let status = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let (head, body) = text.split_once("\r\n\r\n").map(|(h, b)| (h.to_string(), b.to_string())).unwrap_or_default();
    Resp { status, head, body }
}

fn state(db: Db, loopback_only: bool, token: Option<&str>) -> Shared {
    state_ini(db, loopback_only, token, std::path::PathBuf::from("/nonexistent/ElageR.ini"))
}

fn state_ini(db: Db, loopback_only: bool, token: Option<&str>, elager_ini: std::path::PathBuf) -> Shared {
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
        elager_ini,
        settings_locked: None,
        ui: Default::default(),
        chats: Default::default(),
        auth: Arc::new(crate::auth::Auth::new(false, false)),
    })
}

async fn serve(st: Shared) -> std::net::SocketAddr {
    let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(tcp, crate::api::router(st)).await });
    addr
}

/// IDs of the test data.
struct Ids {
    typ_bjt: i64,
    typ_r: i64,
    v_bc547: i64,
    v_bc547_smd: i64,
    v_nosym: i64,
    v_r10k: i64,
    v_deleted: i64,
    v_scrapped: i64,
    v_locked: i64,
    sheet: i64,
}

/// Category tree Transistor > Bipolar and Widerstand; BC547 with two variants
/// (THT with symbol, stock in two places, supplier and a stored datasheet; SMD
/// with the part's symbol), a variant without any symbol, a resistor whose
/// symbol lacks a library (not listed), a deleted variant.
async fn fill(db: &Db) -> Ids {
    let mut tx = db.begin("t").await.unwrap();
    let t_tr = insert(&mut tx, "tree_typ", &data! {"bezeichnung" => "Transistor"}).await.unwrap();
    let typ_bjt = insert(&mut tx, "tree_typ", &data! {"bezeichnung" => "Bipolar", "id_id" => t_tr}).await.unwrap();
    let typ_r = insert(&mut tx, "tree_typ", &data! {"bezeichnung" => "Widerstand"}).await.unwrap();
    let maker = insert(&mut tx, "adr", &data! {"bezeichnung" => "onsemi"}).await.unwrap();
    let shop = insert(&mut tx, "adr", &data! {"bezeichnung" => "Reichelt"}).await.unwrap();
    let to92 = insert(&mut tx, "gehause", &data! {"bezeichnung" => "TO-92", "libraryref" => r#"{"F1": "Package_TO_SOT_THT:TO-92_Inline", "F2": "Package_TO_SOT_THT:TO-92"}"#}).await.unwrap();
    let sot23 = insert(&mut tx, "gehause", &data! {"bezeichnung" => "SOT-23"}).await.unwrap();
    let bc547 = insert(
        &mut tx,
        "bauteil",
        &data! {"tree_typ_id" => typ_bjt, "bezeichnung" => "BC547", "beschreibung" => "NPN-Transistor 45 V, 100 mA", "library" => "Transistor_BJT", "libraryref" => "BC847"},
    )
    .await
    .unwrap();
    let v_bc547 = insert(
        &mut tx,
        "bauteilvariante",
        &data! {"bauteil_id" => bc547, "bezeichnung" => "BC547", "gehause_id" => to92, "adr_id" => maker, "artikelnr" => "BC547BTA", "library" => "Transistor_BJT", "libraryref" => "BC547"},
    )
    .await
    .unwrap();
    let v_bc547_smd = insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => bc547, "bezeichnung" => "BC847", "gehause_id" => sot23}).await.unwrap();
    let nosym = insert(&mut tx, "bauteil", &data! {"tree_typ_id" => typ_bjt, "bezeichnung" => "Ohne Symbol"}).await.unwrap();
    let v_nosym = insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => nosym, "bezeichnung" => "Ohne Symbol"}).await.unwrap();
    let r10k = insert(&mut tx, "bauteil", &data! {"tree_typ_id" => typ_r, "bezeichnung" => "10k"}).await.unwrap();
    // a symbol name without library: not usable in KiCad
    let v_r10k = insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => r10k, "libraryref" => "R"}).await.unwrap();
    let v_deleted = insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => bc547, "bezeichnung" => "BC547 alt", "library" => "Transistor_BJT", "libraryref" => "BC547", "geloescht" => 1}).await.unwrap();
    // scrapped (6) and locked (7) variants with a symbol: hidden
    let v_scrapped = insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => bc547, "bezeichnung" => "BC547 Schrott", "library" => "Transistor_BJT", "libraryref" => "BC547", "status" => 6}).await.unwrap();
    let v_locked = insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => bc547, "bezeichnung" => "BC547 gesperrt", "library" => "Transistor_BJT", "libraryref" => "BC547", "status" => 7}).await.unwrap();
    // status 1 (Freigabe) stays listed
    insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => r10k, "bezeichnung" => "10k 0805", "library" => "Device", "libraryref" => "R", "status" => 1}).await.unwrap();
    let sorter = insert(&mut tx, "kiste", &data! {"bezeichnung" => "Sorter 5"}).await.unwrap();
    let reserve = insert(&mut tx, "kiste", &data! {"bezeichnung" => "Reserve"}).await.unwrap();
    let empty = insert(&mut tx, "kiste", &data! {"bezeichnung" => "Kiste 22"}).await.unwrap();
    insert(&mut tx, "bauteilkiste", &data! {"kiste_id" => sorter, "bauteil_id" => bc547, "bauteilvariante_id" => v_bc547, "lagernr" => "27h", "menge" => 40}).await.unwrap();
    insert(&mut tx, "bauteilkiste", &data! {"kiste_id" => reserve, "bauteil_id" => bc547, "bauteilvariante_id" => v_bc547, "menge" => 200}).await.unwrap();
    insert(&mut tx, "bauteilkiste", &data! {"kiste_id" => empty, "bauteil_id" => bc547, "bauteilvariante_id" => v_bc547, "lagernr" => "3", "menge" => 0}).await.unwrap();
    insert(&mut tx, "bauteiladr", &data! {"bauteil_id" => bc547, "bauteilvariante_id" => v_bc547, "adr_id" => shop, "bestellnr" => "BC 547B", "epmenge" => 1}).await.unwrap();
    tx.commit().await.unwrap();
    let sheet = crate::domain::datasheets::add_file(db, &Actor::new("t"), crate::domain::datasheets::Owner::Variant(v_bc547), "bc547.pdf", b"%PDF-1.4\n%test\n".to_vec(), None).await.unwrap();
    // the manufacturer's web datasheet, valid for all variants of the part
    crate::domain::datasheets::add_link(db, &Actor::new("t"), crate::domain::datasheets::Owner::Part(bc547), "https://www.onsemi.com/pdf/datasheet/bc547-d.pdf", None, None).await.unwrap();
    Ids { typ_bjt, typ_r, v_bc547, v_bc547_smd, v_nosym, v_r10k, v_deleted, v_scrapped, v_locked, sheet }
}

async fn add_user(db: &Db, name: &str) -> i64 {
    let h = crate::auth::hash_password("geheim123").unwrap();
    let u = crate::auth::create_user(db, &Actor::new("t"), &crate::auth::NewUser { name: name.into(), rolle: Some(json!("admin")), ..Default::default() }, h).await.unwrap();
    u.id
}

fn field<'a>(p: &'a J, k: &str) -> &'a J {
    &p["fields"][k]["value"]
}

/// Internal fields of a part (off by default).
const INTERNAL: [&str; 5] = ["Lagerbestand", "Lagerort", "Lieferant", "Bestellnummer", "ElagER-Link"];

#[tokio::test]
async fn json_shape_and_default_fields() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let ids = fill(&db).await;
    let addr = serve(state(db, true, None)).await;

    // the root: both keys there and not empty (KiCad checks that)
    let r = http(addr, "/kicad/v1/", &[]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = r.json();
    assert!(v["categories"].as_str().is_some_and(|s| s.ends_with("/kicad/v1/categories.json")), "{v}");
    assert!(v["parts"].as_str().is_some_and(|s| !s.is_empty()), "{v}");

    // categories: id and name as strings, only those with listed parts, by name
    let r = http(addr, "/kicad/v1/categories.json", &[]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let cats = r.json();
    let cats = cats.as_array().unwrap();
    let names: Vec<&str> = cats.iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Transistor / Bipolar", "Widerstand"], "{cats:?}");
    assert_eq!(cats[0]["id"], json!(ids.typ_bjt.to_string()));
    assert_eq!(cats[1]["id"], json!(ids.typ_r.to_string()));
    assert!(cats[0]["description"].is_string());

    // parts of the category, with all fields (KiCad needs no request per part)
    let r = http(addr, &format!("/kicad/v1/parts/category/{}.json", ids.typ_bjt), &[]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let list = r.json();
    let list = list.as_array().unwrap();
    let got: Vec<&str> = list.iter().map(|p| p["id"].as_str().unwrap()).collect();
    // without symbol, deleted, scrapped and locked variants are left out
    assert_eq!(got, vec![ids.v_bc547.to_string(), ids.v_bc547_smd.to_string()], "{list:?}");
    let p = &list[0];
    assert_eq!(p["symbolIdStr"], "Transistor_BJT:BC547");
    assert_eq!(p["name"], format!("BC547 TO-92 (EL-V{})", ids.v_bc547));
    assert_eq!(p["description"], "NPN-Transistor 45 V, 100 mA");
    for k in ["exclude_from_bom", "exclude_from_board", "exclude_from_sim"] {
        assert_eq!(p[k], "False", "{k}");
    }
    // every field: string value and string visibility
    for (k, f) in p["fields"].as_object().unwrap() {
        assert!(f["value"].is_string() && f["visible"].is_string(), "{k}: {f}");
    }
    // the default set: no internals, the web datasheet instead of the stored file
    let keys: Vec<&str> = p["fields"].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["value", "footprint", "datasheet", "description", "Hersteller", "Artikelnummer", "ElagER"], "{p}");
    for k in INTERNAL {
        assert!(p["fields"].get(k).is_none(), "{k} must not go out by default");
    }
    assert!(!r.body.contains(&addr.to_string()), "no server address by default: {}", r.body);
    assert_eq!(field(p, "value"), "BC547");
    assert_eq!(p["fields"]["value"]["visible"], "True");
    assert_eq!(field(p, "footprint"), "Package_TO_SOT_THT:TO-92_Inline");
    assert_eq!(field(p, "datasheet"), "https://www.onsemi.com/pdf/datasheet/bc547-d.pdf");
    assert_eq!(field(p, "Hersteller"), "onsemi");
    assert_eq!(field(p, "Artikelnummer"), "BC547BTA");
    assert_eq!(field(p, "ElagER"), &json!(format!("EL-V{}", ids.v_bc547)));
    assert_eq!(p["fields"]["ElagER"]["visible"], "False");
    // the SMD variant: the part's symbol, the part's web datasheet, no footprint
    let s = &list[1];
    assert_eq!(s["symbolIdStr"], "Transistor_BJT:BC847");
    assert_eq!(field(s, "datasheet"), "https://www.onsemi.com/pdf/datasheet/bc547-d.pdf");
    assert_eq!(field(s, "footprint"), "");
    assert!(s["fields"].get("Hersteller").is_none());

    // one part: the same object as in the list
    let r = http(addr, &format!("/kicad/v1/parts/{}.json", ids.v_bc547), &[]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(&r.json(), p);
    // without symbol, deleted, scrapped, locked, unknown, malformed: 404
    for id in [ids.v_nosym, ids.v_r10k, ids.v_deleted, ids.v_scrapped, ids.v_locked, 999_999] {
        assert_eq!(http(addr, &format!("/kicad/v1/parts/{id}.json"), &[]).await.status, 404, "{id}");
    }
    assert_eq!(http(addr, "/kicad/v1/parts/abc.json", &[]).await.status, 404);
    // the resistor category: only the usable variant (status 1 stays listed)
    let r = http(addr, &format!("/kicad/v1/parts/category/{}.json", ids.typ_r), &[]).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json().as_array().unwrap().len(), 1);
    // an unknown category is an empty list
    let r = http(addr, "/kicad/v1/parts/category/999999.json", &[]).await;
    assert_eq!((r.status, r.json()), (200, json!([])));
}

#[tokio::test]
async fn internal_fields_when_switched_on() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let ids = fill(&db).await;
    let ini = dir.path().join("ElageR.ini");
    std::fs::write(&ini, "[KiCad]\nHttpIntern=1\n").unwrap();
    let addr = serve(state_ini(db, true, None, ini.clone())).await;
    let r = http(addr, &format!("/kicad/v1/parts/{}.json", ids.v_bc547), &[]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let p = r.json();
    for k in INTERNAL {
        assert_eq!(p["fields"][k]["visible"], "False", "{k}: {p}");
    }
    // the stored datasheet before the web link
    assert_eq!(field(&p, "datasheet"), &json!(format!("http://{addr}/api/datasheets/{}/file", ids.sheet)));
    assert_eq!(field(&p, "Lagerbestand"), "240");
    // places with stock; the empty one is left out
    assert_eq!(field(&p, "Lagerort"), "Reserve, Sorter 5/27h");
    assert_eq!(field(&p, "Lieferant"), "Reichelt");
    assert_eq!(field(&p, "Bestellnummer"), "BC 547B");
    assert!(field(&p, "ElagER-Link").as_str().unwrap().starts_with(&format!("http://{addr}/#/parts/")), "{p}");
    // the SMD variant: no stock, no place, no supplier
    let s = http(addr, &format!("/kicad/v1/parts/{}.json", ids.v_bc547_smd), &[]).await.json();
    assert_eq!(field(&s, "Lagerbestand"), "0");
    assert_eq!(field(&s, "Lagerort"), "");
    assert!(s["fields"].get("Lieferant").is_none());
    // the GUI learns the state from the download
    let r = http(addr, "/api/kicad/httplib", &[]).await;
    assert!(r.head.to_ascii_lowercase().contains("x-elager-kicad-intern: 1"), "{}", r.head);
    // switched off again: applies without restart
    std::fs::write(&ini, "[KiCad]\nHttpIntern=0\n").unwrap();
    let p = http(addr, &format!("/kicad/v1/parts/{}.json", ids.v_bc547), &[]).await.json();
    assert!(p["fields"].get("Lagerbestand").is_none());
}

#[tokio::test]
async fn access_needs_a_key() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let ids = fill(&db).await;
    let uid = add_user(&db, "anna").await;
    // network server with token and users
    let st = state(db.clone(), false, Some("geheimertoken"));
    let addr = serve(st.clone()).await;
    let cats = "/kicad/v1/categories.json";
    // nothing, a wrong key, the read key of pictures: refused
    assert_eq!(http(addr, cats, &[]).await.status, 401);
    assert_eq!(http(addr, cats, &[("Authorization", "Token falsch")]).await.status, 401);
    assert_eq!(http(addr, cats, &[("Authorization", "Token lesekey")]).await.status, 401);
    // the API token itself is no KiCad key (it would open writing in the file)
    assert_eq!(http(addr, cats, &[("Authorization", "Token geheimertoken")]).await.status, 401);
    // but works as bearer, like everywhere
    assert_eq!(http(addr, cats, &[("Authorization", "Bearer geheimertoken")]).await.status, 200);
    // the token's KiCad key
    let tk = format!("Token {}", token_key("geheimertoken"));
    assert_eq!(http(addr, cats, &[("Authorization", &tk)]).await.status, 200);
    assert_eq!(http(addr, &format!("/kicad/v1/parts/{}.json", ids.v_bc547), &[("Authorization", &tk)]).await.status, 200);
    // the KiCad key opens nothing else: not the API, not as bearer
    assert_eq!(http(addr, "/api/overview", &[("Authorization", &tk)]).await.status, 401);
    assert_eq!(http(addr, "/api/overview", &[("Authorization", &format!("Bearer {}", token_key("geheimertoken")))]).await.status, 401);
    // a user's key: valid while the user is active and keeps the password
    let hash: String = db.scalar("SELECT Passwort_Hash FROM elager_benutzer WHERE ID = ?", &[Value::Int(uid)]).await.unwrap().to_text().unwrap();
    let uk = format!("Token {}", user_key(uid, &hash));
    assert_eq!(http(addr, cats, &[("Authorization", &uk)]).await.status, 200);
    // a logged-in user downloads the file with exactly this key (not the token's)
    let su = crate::auth::SessionUser { id: uid, name: "anna".into(), rolle: None, rechte: vec![], client: None };
    assert_eq!(key_for(&st, &Access::Session(su)).await.unwrap(), user_key(uid, &hash));
    // another user's id with this key: refused
    assert_eq!(http(addr, cats, &[("Authorization", &uk.replacen(&format!("u{uid}."), "u999.", 1))]).await.status, 401);
    // a foreign web page: refused by the Origin check
    assert_eq!(http(addr, cats, &[("Authorization", &uk), ("Origin", "http://evil.example")]).await.status, 403);
    // disabled: refused
    db.execute_raw(&format!("UPDATE elager_benutzer SET Aktiv = 0 WHERE ID = {uid}")).await.unwrap();
    assert_eq!(http(addr, cats, &[("Authorization", &uk)]).await.status, 401);
    // active again, new password: the old key is void
    db.execute_raw(&format!("UPDATE elager_benutzer SET Aktiv = 1, Passwort_Hash = 'neu' WHERE ID = {uid}")).await.unwrap();
    assert_eq!(http(addr, cats, &[("Authorization", &uk)]).await.status, 401);
}

#[tokio::test]
async fn httplib_file_per_access() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    fill(&db).await;
    // this computer without token: no key needed
    let addr = serve(state(db.clone(), true, None)).await;
    let r = http(addr, "/api/kicad/httplib", &[]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let f = r.json();
    assert_eq!(f["source"]["type"], "REST_API");
    assert_eq!(f["source"]["api_version"], "v1");
    assert_eq!(f["source"]["root_url"], json!(format!("http://{addr}/kicad")));
    assert_eq!(f["source"]["token"], "");
    assert_eq!(f["meta"]["version"], 1.0);
    // with token: the token client gets the derived key, never the token
    let addr = serve(state(db.clone(), false, Some("geheimertoken"))).await;
    let r = http(addr, "/api/kicad/httplib", &[("Authorization", "Bearer geheimertoken")]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let key = r.json()["source"]["token"].as_str().unwrap().to_string();
    assert_eq!(key, token_key("geheimertoken"));
    assert!(!key.contains("geheimertoken"));
    // and that key works for KiCad
    assert_eq!(http(addr, "/kicad/v1/categories.json", &[("Authorization", &format!("Token {key}"))]).await.status, 200);
    // without login: refused
    assert_eq!(http(addr, "/api/kicad/httplib", &[]).await.status, 401);
}

#[tokio::test]
async fn wrong_keys_are_limited_per_address() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    fill(&db).await;
    let uid = add_user(&db, "anna").await;
    let addr = serve(state(db.clone(), false, Some("geheimertoken"))).await;
    let cats = "/kicad/v1/categories.json";
    let good = format!("Token {}", token_key("geheimertoken"));
    // unknown user ids, malformed keys and wrong keys of a real user all count
    for i in 0..20 {
        let bad = match i % 3 {
            0 => format!("Token u{}.{}", 1000 + i, "0".repeat(64)),
            1 => format!("Token u{uid}.falsch{i}"),
            _ => format!("Token kaputt{i}"),
        };
        assert_eq!(http(addr, cats, &[("Authorization", &bad)]).await.status, 401, "{bad}");
    }
    // past the limit even a good key is not checked
    assert_eq!(http(addr, cats, &[("Authorization", &good)]).await.status, 429);
    // other ways in stay open (the token as bearer is not a KiCad key)
    assert_eq!(http(addr, cats, &[("Authorization", "Bearer geheimertoken")]).await.status, 200);
    // this computer without token: a stale key in the file neither counts nor blocks
    let lst = state(db.clone(), true, None);
    let local = serve(lst.clone()).await;
    for _ in 0..25 {
        assert_eq!(http(local, cats, &[("Authorization", "Token veraltet")]).await.status, 200);
    }
    assert!(!lst.auth.key_blocked("127.0.0.1"));
}

#[tokio::test]
async fn no_file_without_a_full_server_address() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    // open network server (no token, no users): the Host decides the address
    let addr = serve(state(db, false, None)).await;
    let r = http_host(addr, "kaputt host", "/api/kicad/httplib", &[]).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.json()["error"].as_str().unwrap().contains("volle Adresse"), "{}", r.body);
    // with a usable Host it works
    let r = http(addr, "/api/kicad/httplib", &[]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.head.to_ascii_lowercase().contains("x-elager-kicad-intern: 0"), "{}", r.head);
    // the file may hold a key: never cached
    assert!(r.head.to_ascii_lowercase().contains("cache-control: no-store"), "{}", r.head);
}

#[test]
fn hmac_matches_rfc4231() {
    // RFC 4231, test case 2
    assert_eq!(hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    // test case 6: key longer than a block
    assert_eq!(
        hex(&hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")),
        "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
    );
    assert_ne!(user_key(1, "h"), user_key(2, "h"));
    assert!(token_key("x").starts_with("t.") && user_key(7, "h").starts_with("u7."));
}
