// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Project storage location: own and inherited values, update and clear,
//! the box's projects, search by box, the v46 upgrade, and the kitting
//! (preview vs. booking, shortfall, target place, journal).

use super::*;
use crate::data;
use crate::domain::projects;
use crate::domain::stock::{self, Booking};

struct Fx {
    _dir: tempfile::TempDir,
    db: Db,
    a: Actor,
    regal: i64,
    sorter: i64,
    kitting: i64,
}

async fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let mut tx = db.begin("t").await.unwrap();
    let regal = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Projektregal 1", "lagerort" => "Keller"}).await.unwrap();
    let sorter = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Allit Sorter 5"}).await.unwrap();
    let kitting = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Bestückerkiste A"}).await.unwrap();
    tx.commit().await.unwrap();
    Fx { _dir: dir, db, a: Actor::new("tester"), regal, sorter, kitting }
}

async fn project(f: &Fx, name: &str, parent: Option<i64>) -> i64 {
    let mut d = data! {"bezeichnung" => name};
    if let Some(p) = parent {
        d.insert("id_id".into(), Value::Int(p));
    }
    projects::create(&f.db, &f.a, d).await.unwrap()
}

fn input(kiste: Option<Option<i64>>, fach: Option<Option<&str>>, bkiste: Option<Option<i64>>) -> LocationInput {
    LocationInput { kiste_id: kiste, fach: fach.map(|f| f.map(str::to_string)), bkiste_id: bkiste }
}

#[tokio::test]
async fn own_and_inherited_locations() {
    let f = fx().await;
    let (db, a) = (&f.db, &f.a);
    let fraeslift = project(&f, "Fräslift", None).await;
    let anzeige = project(&f, "Anzeigeplatine", Some(fraeslift)).await;
    let taster = project(&f, "Tasterplatine", Some(anzeige)).await;

    // nothing set anywhere
    let l = get(db, taster).await.unwrap();
    assert_eq!(l, Locations::default());
    assert_eq!(l.label_line(), "");

    set(db, a, fraeslift, &input(Some(Some(f.regal)), Some(Some(" 3 ")), Some(Some(f.kitting)))).await.unwrap();
    let own = get(db, fraeslift).await.unwrap();
    let pk = own.projektkiste.eigen.clone().unwrap();
    assert_eq!((pk.kiste_id, pk.kiste.as_deref(), pk.fach.as_deref(), pk.text.as_str()), (f.regal, Some("Projektregal 1"), Some("3"), "Projektregal 1 Fach 3"));
    assert_eq!((pk.code, pk.kiste_lagerort.as_deref()), (format!("EL-K{}", f.regal), Some("Keller")));
    assert_eq!(own.projektkiste.wirksam, own.projektkiste.eigen);
    assert!(own.projektkiste.ueber.is_none() && own.bestueckerkiste.ueber.is_none());
    assert_eq!(own.label_line(), "Lagerort: Projektregal 1 Fach 3");

    // the grandchild inherits both, over the root project (per field)
    let l = get(db, taster).await.unwrap();
    assert!(l.projektkiste.eigen.is_none() && l.bestueckerkiste.eigen.is_none());
    assert_eq!(l.projektkiste.wirksam.as_ref().unwrap().text, "Projektregal 1 Fach 3");
    assert_eq!(l.projektkiste.ueber, Some(Via { projekt_id: fraeslift, bezeichnung: "Fräslift".into() }));
    assert_eq!(l.bestueckerkiste.wirksam.as_ref().unwrap().kiste_id, f.kitting);
    assert_eq!(l.bestueckerkiste.ueber.as_ref().unwrap().projekt_id, fraeslift);

    // the middle project gets its own Projektkiste (no compartment): the
    // grandchild now inherits that one over it, the kitting box still from the root
    set(db, a, anzeige, &input(Some(Some(f.sorter)), None, None)).await.unwrap();
    let l = get(db, taster).await.unwrap();
    let w = l.projektkiste.wirksam.unwrap();
    assert_eq!((w.kiste_id, w.fach, l.projektkiste.ueber.unwrap().projekt_id), (f.sorter, None, anzeige));
    assert_eq!(l.bestueckerkiste.ueber.unwrap().projekt_id, fraeslift);

    // the detail (REST, MCP get_project) carries it
    let d = projects::detail(db, taster).await.unwrap();
    assert_eq!(d.lagerort.projektkiste.wirksam.unwrap().kiste_id, f.sorter);

    // EleLa's BKisteStatus is shown, never written
    db.execute_raw(&format!("UPDATE projekt SET BKisteStatus = 2 WHERE ID = {fraeslift}")).await.unwrap();
    assert_eq!(get(db, taster).await.unwrap().bestueckerkiste.wirksam.unwrap().status, Some(2));
    let e = projects::update(db, a, fraeslift, data! {"bkistestatus" => 5}).await.unwrap_err().to_string();
    assert!(e.contains("BKisteStatus"), "{e}");
    assert_eq!(db.scalar(&format!("SELECT BKisteStatus FROM projekt WHERE ID = {fraeslift}"), &[]).await.unwrap().as_i64(), Some(2));

    // a cycle in the data does not hang
    db.execute_raw(&format!("UPDATE projekt SET ID_ID = {taster}, Kiste_ID = NULL, BKiste_ID = NULL WHERE ID = {fraeslift}")).await.unwrap();
    db.execute_raw(&format!("UPDATE projekt SET Kiste_ID = NULL WHERE ID = {anzeige}")).await.unwrap();
    assert_eq!(get(db, taster).await.unwrap(), Locations::default());
}

#[tokio::test]
async fn update_and_clear_through_the_project_update() {
    let f = fx().await;
    let (db, a) = (&f.db, &f.a);
    let p = project(&f, "Mikrofonverstärker", None).await;
    // the project edit endpoint: kiste_id, kiste_fach, bkiste_id
    projects::update(db, a, p, data! {"kiste_id" => f.regal, "kiste_fach" => "12", "bkiste_id" => f.kitting}).await.unwrap();
    let l = get(db, p).await.unwrap();
    assert_eq!(l.projektkiste.eigen.as_ref().unwrap().fach.as_deref(), Some("12"));
    assert_eq!(l.bestueckerkiste.eigen.as_ref().unwrap().kiste_id, f.kitting);
    let row = db.query_one(&format!("SELECT Projekt_GUID, Fach FROM {TABLE} WHERE Projekt_ID = ?"), &[Value::Int(p)]).await.unwrap().unwrap();
    let guid = db.scalar("SELECT IDGUID FROM projekt WHERE ID = ?", &[Value::Int(p)]).await.unwrap().to_text().unwrap();
    assert_eq!(row.text("projekt_guid").as_deref(), Some(guid.trim()));

    // only the compartment changes; the boxes stay
    projects::update(db, a, p, data! {"kiste_fach" => "13"}).await.unwrap();
    assert_eq!(get(db, p).await.unwrap().projektkiste.eigen.unwrap().fach.as_deref(), Some("13"));
    // the same box again keeps the compartment, another box drops it
    projects::update(db, a, p, data! {"kiste_id" => f.regal}).await.unwrap();
    assert_eq!(get(db, p).await.unwrap().projektkiste.eigen.unwrap().fach.as_deref(), Some("13"));
    projects::update(db, a, p, data! {"kiste_id" => f.sorter}).await.unwrap();
    let pk = get(db, p).await.unwrap().projektkiste.eigen.unwrap();
    assert_eq!((pk.kiste_id, pk.fach), (f.sorter, None));
    // a box together with a compartment
    set(db, a, p, &input(Some(Some(f.regal)), Some(Some("4")), None)).await.unwrap();
    assert_eq!(get(db, p).await.unwrap().projektkiste.eigen.unwrap().text, "Projektregal 1 Fach 4");

    // refusals: unknown box, too long, invalid id, compartment without box
    let e = set(db, a, p, &input(None, None, Some(Some(9999)))).await.unwrap_err().to_string();
    assert!(e.contains("Kiste #9999 nicht gefunden"), "{e}");
    let e = set(db, a, p, &input(None, Some(Some(&"x".repeat(41))), None)).await.unwrap_err().to_string();
    assert!(e.contains("höchstens 40"), "{e}");
    let e = projects::update(db, a, p, data! {"bkiste_id" => "abc"}).await.unwrap_err().to_string();
    assert!(e.contains("Kisten-ID"), "{e}");
    let q = project(&f, "Ohne Kiste", None).await;
    let e = set(db, a, q, &input(None, Some(Some("1")), None)).await.unwrap_err().to_string();
    assert!(e.contains("eigene Projektkiste"), "{e}");

    // clearing: null clears the box and its compartment
    projects::update(db, a, p, data! {"kiste_id" => Value::Null, "bkiste_id" => Value::Null}).await.unwrap();
    assert_eq!(get(db, p).await.unwrap(), Locations::default());
    assert_eq!(db.scalar(&format!("SELECT COUNT(*) FROM {TABLE} WHERE Projekt_ID = {p}"), &[]).await.unwrap().as_i64(), Some(0));

    // a compartment row of a project deleted elsewhere never shows at a new project with the same ID
    set(db, a, q, &input(Some(Some(f.regal)), Some(Some("7")), None)).await.unwrap();
    db.execute_raw(&format!("UPDATE projekt SET IDGUID = '{{00000000-0000-0000-0000-000000000000}}' WHERE ID = {q}")).await.unwrap();
    assert_eq!(get(db, q).await.unwrap().projektkiste.eigen.unwrap().fach, None);

    // a new project may come with a location
    let n = projects::create(db, a, data! {"bezeichnung" => "Neu", "kiste_id" => f.regal, "kiste_fach" => "2"}).await.unwrap();
    assert_eq!(get(db, n).await.unwrap().projektkiste.eigen.unwrap().text, "Projektregal 1 Fach 2");
}

#[tokio::test]
async fn frozen_projects_can_change_their_location() {
    let f = fx().await;
    let (db, a) = (&f.db, &f.a);
    let p = project(&f, "Freigegeben", None).await;
    // a frozen project (ProjektVersion_ID set) refuses content, not the location
    let mut tx = db.begin("t").await.unwrap();
    let v = crud::insert(&mut tx, "projektversion", &data! {"projekt_id" => p, "bezeichnung" => "V1", "version" => "1", "revision" => "0"}).await.unwrap();
    tx.commit().await.unwrap();
    db.execute_raw(&format!("UPDATE projekt SET ProjektVersion_ID = {v} WHERE ID = {p}")).await.unwrap();
    assert!(projects::update(db, a, p, data! {"auftrag" => "neu"}).await.is_err());
    projects::update(db, a, p, data! {"kiste_id" => f.regal}).await.unwrap();
    assert_eq!(get(db, p).await.unwrap().projektkiste.eigen.unwrap().kiste_id, f.regal);
}

#[tokio::test]
async fn box_lists_its_projects_and_search_finds_them() {
    let f = fx().await;
    let (db, a) = (&f.db, &f.a);
    let p = project(&f, "Fräslift", None).await;
    let c = project(&f, "Anzeigeplatine", Some(p)).await;
    set(db, a, p, &input(Some(Some(f.regal)), Some(Some("3")), Some(Some(f.kitting)))).await.unwrap();
    set(db, a, c, &input(None, None, Some(Some(f.regal)))).await.unwrap();
    let l = projects_of_box(db, f.regal).await.unwrap();
    assert_eq!(l.len(), 2);
    assert_eq!((l[0].projekt_id, l[0].rolle, l[0].fach.as_deref(), l[0].erben), (p, "projektkiste", Some("3"), 1));
    assert_eq!((l[1].projekt_id, l[1].rolle, l[1].erben), (c, "bestueckerkiste", 0));
    let k = projects_of_box(db, f.kitting).await.unwrap();
    // the child has its own kitting box: nobody inherits the root's
    assert_eq!((k.len(), k[0].erben), (1, 0));
    assert!(projects_of_box(db, f.sorter).await.unwrap().is_empty());

    // search: the box code leads to the box and its projects, the box name to the projects
    let hits = crate::domain::search::search(db, &format!("EL-K{}", f.regal), 50).await.unwrap();
    assert!(hits.iter().any(|h| h.kind == "kiste" && h.id == f.regal));
    assert!(hits.iter().any(|h| h.kind == "projekt" && h.id == p && h.subtitle == "Projektkiste · Fach 3"), "{hits:?}");
    assert!(hits.iter().any(|h| h.kind == "projekt" && h.id == c && h.subtitle == "Bestückerkiste"));
    let hits = crate::domain::search::search(db, "bestückerkiste a", 50).await.unwrap();
    assert!(hits.iter().any(|h| h.kind == "projekt" && h.id == p && h.subtitle == "Bestückerkiste Bestückerkiste A"), "{hits:?}");
}

/// v45 → v46 adds the compartment table; `--purge` keeps it (user data).
#[tokio::test]
async fn upgrade_v45_to_v46_adds_the_table() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    assert!(available(&*db.schema().await));
    let trig = db.query(&format!("SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name = '{TABLE}'"), &[]).await.unwrap();
    assert!(!trig.is_empty());
    let mut back: Vec<String> = trig.iter().map(|r| format!("DROP TRIGGER {}", r.text("name").unwrap())).collect();
    back.push(format!("DROP TABLE {TABLE}"));
    back.push("UPDATE elager_meta SET val = 45 WHERE name = 'ddl_version'".into());
    db.execute_raw(&back.join(";\n")).await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(!available(&*db.schema().await));

    // before v46: boxes work, the compartment is refused, reads show none
    let a = Actor::new("t");
    let mut tx = db.begin("t").await.unwrap();
    let k = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "K"}).await.unwrap();
    tx.commit().await.unwrap();
    let p = projects::create(&db, &a, data! {"bezeichnung" => "P"}).await.unwrap();
    set(&db, &a, p, &input(Some(Some(k)), None, Some(Some(k)))).await.unwrap();
    let e = set(&db, &a, p, &input(None, Some(Some("1")), None)).await.unwrap_err().to_string();
    assert!(e.contains("v46"), "{e}");
    assert_eq!(get(&db, p).await.unwrap().projektkiste.eigen.unwrap().fach, None);
    assert_eq!(projects_of_box(&db, k).await.unwrap().len(), 2);

    assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(45));
    assert!(available(&*db.schema().await));
    assert_eq!(db.schema().await.elager_ddl_version, Some(crate::db::ddl::DDL_VERSION));
    let n = db.query(&format!("SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name = '{TABLE}'"), &[]).await.unwrap().len();
    assert_eq!(n, trig.len());
    assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), None);
    set(&db, &a, p, &input(None, Some(Some("1")), None)).await.unwrap();
    assert_eq!(get(&db, p).await.unwrap().projektkiste.eigen.unwrap().text, "K Fach 1");
    // stamped and audited like the other tables of ElagER
    assert_eq!(db.scalar(&format!("SELECT COUNT(*) FROM {TABLE} WHERE IDGUID IS NULL OR AendDatum IS NULL"), &[]).await.unwrap().as_i64(), Some(0));
    assert!(db.scalar(&format!("SELECT COUNT(*) FROM elager_audit WHERE tabelle = '{TABLE}'"), &[]).await.unwrap().as_i64().unwrap() > 0);
    // one row per project
    assert!(db.execute_raw(&format!("INSERT INTO {TABLE} (Projekt_ID, Fach) VALUES ({p}, '2')")).await.is_err());
    for b in [crate::db::Backend::Sqlite, crate::db::Backend::Postgres, crate::db::Backend::MySql] {
        let s = crate::db::ddl::upgrade_statements(b).join(";\n");
        assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {TABLE}")) && s.contains("elager_projekt_lagerort_ux"), "{b:?}");
        let purge = crate::db::ddl::uninstall_statements(b, &[], true).join(";\n");
        assert!(!purge.contains(&format!("DROP TABLE IF EXISTS {TABLE}")), "{b:?}");
    }
    crate::db::ddl::uninstall(&db, true).await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(available(&*db.schema().await));
}

// ---------------------------------------------------------------------------
// kitting
// ---------------------------------------------------------------------------

struct Kit {
    f: Fx,
    p: i64,
    r: i64,
    c: i64,
    ic: i64,
    /// R in the sorter (100) and in a second box (5)
    r_a: i64,
    r_b: i64,
    /// C: only 3 in stock
    c_a: i64,
}

async fn variant(f: &Fx, name: &str) -> i64 {
    let mut tx = f.db.begin("t").await.unwrap();
    let b = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => name}).await.unwrap();
    let v = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => b, "bezeichnung" => "0805"}).await.unwrap();
    tx.commit().await.unwrap();
    v
}

async fn place(f: &Fx, var: i64, kiste: i64, fach: &str, n: f64) -> i64 {
    let fach = (!fach.is_empty()).then(|| fach.to_string());
    let id = stock::create_entry(&f.db, &f.a, var, kiste, fach, None, None).await.unwrap();
    if n > 0.0 {
        stock::book(&f.db, &f.a, &Booking { bauteilkiste_id: Some(id), delta: n, reason: Some("Lieferung".into()), ..Default::default() }).await.unwrap();
    }
    id
}

async fn pos(f: &Fx, p: i64, var: Option<i64>, symbol: &str, menge: f64) {
    let mut d = data! {"projekt_id" => p, "symbol" => symbol, "menge" => menge};
    if let Some(v) = var {
        d.insert("bauteilvariante_id".into(), Value::Int(v));
    }
    projects::upsert_position(&f.db, &f.a, None, d).await.unwrap();
}

async fn kit_fixture() -> Kit {
    let f = fx().await;
    let p = project(&f, "Anzeigeplatine", None).await;
    let r = variant(&f, "R 10k").await;
    let c = variant(&f, "C 100n").await;
    let ic = variant(&f, "LM358").await;
    let r_a = place(&f, r, f.sorter, "1", 100.0).await;
    let mut tx = f.db.begin("t").await.unwrap();
    let other = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Restekiste"}).await.unwrap();
    // a project box of another project (EleLa status 5): its stock is not available
    let projbox = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Projektkiste X", "status" => 5}).await.unwrap();
    tx.commit().await.unwrap();
    let r_b = place(&f, r, other, "", 5.0).await;
    place(&f, r, projbox, "", 50.0).await;
    let c_a = place(&f, c, f.sorter, "2", 3.0).await;
    // the IC: already 2 in the kitting box for this project
    let ic_t = stock::create_project_entry(&f.db, &f.a, ic, f.kitting, Some("9".into()), p).await.unwrap();
    stock::book(&f.db, &f.a, &Booking { bauteilkiste_id: Some(ic_t), delta: 2.0, ..Default::default() }).await.unwrap();
    pos(&f, p, Some(r), "R1", 2.0).await;
    pos(&f, p, Some(r), "R2", 1.0).await;
    pos(&f, p, Some(c), "C1", 1.0).await;
    pos(&f, p, Some(ic), "U1", 1.0).await;
    pos(&f, p, None, "J1", 1.0).await;
    Kit { f, p, r, c, ic, r_a, r_b, c_a }
}

async fn menge(db: &Db, place: i64) -> f64 {
    crud::get(db, "bauteilkiste", place).await.unwrap().unwrap().float("menge").unwrap()
}

#[tokio::test]
async fn kitting_preview_books_nothing_and_lists_shortfalls() {
    let k = kit_fixture().await;
    let (db, a) = (&k.f.db, &k.f.a);
    // without a kitting box: refused
    let e = kit(db, a, k.p, 2.0, false).await.unwrap_err().to_string();
    assert!(e.contains("keine Bestückerkiste"), "{e}");
    assert!(kit_plan(db, k.p, 0.0).await.is_err());
    // inherited from a parent: used, and named
    let parent = project(&k.f, "Fräslift", None).await;
    projects::move_to(db, a, k.p, Some(parent)).await.unwrap();
    set(db, a, parent, &input(None, None, Some(Some(k.f.kitting)))).await.unwrap();

    let journal = db.scalar("SELECT COUNT(*) FROM bauteilbewegung", &[]).await.unwrap().as_i64().unwrap();
    let plan = kit(db, a, k.p, 40.0, false).await.unwrap();
    assert!(!plan.gebucht && !plan.complete);
    assert_eq!((plan.kiste_id, plan.ueber.as_ref().map(|v| v.projekt_id)), (k.f.kitting, Some(parent)));
    assert_eq!(plan.unlinked.len(), 1);
    let line = |v: i64| plan.lines.iter().find(|l| l.variante_id == v).unwrap();
    // R: 3 × 40 = 120 needed, 100 + 5 available (the project box with status 5 does not count)
    let r = line(k.r);
    assert_eq!((r.bedarf, r.schon_da, r.umlagern, r.fehlt), (120.0, 0.0, 105.0, 15.0));
    assert_eq!(r.moves.iter().map(|m| (m.von_bauteilkiste_id, m.menge)).collect::<Vec<_>>(), vec![(k.r_a, 100.0), (k.r_b, 5.0)]);
    assert_eq!(r.moves[0].von, "Allit Sorter 5 Fach 1");
    assert!(r.ziel_bauteilkiste_id.is_none() && r.problem.is_none());
    assert_eq!(r.designators, vec!["R1".to_string(), "R2".to_string()]);
    // C: 40 needed, 3 there
    let c = line(k.c);
    assert_eq!((c.umlagern, c.fehlt), (3.0, 37.0));
    // the IC: 2 already in the kitting box, 38 missing, nothing to move from
    let ic = line(k.ic);
    assert_eq!((ic.schon_da, ic.umlagern, ic.fehlt, ic.ziel_fach.as_deref()), (2.0, 0.0, 38.0, Some("9")));
    assert_eq!(plan.umlagerungen, 3);
    // nothing booked
    assert_eq!(db.scalar("SELECT COUNT(*) FROM bauteilbewegung", &[]).await.unwrap().as_i64().unwrap(), journal);
    assert_eq!((menge(db, k.r_a).await, menge(db, k.c_a).await), (100.0, 3.0));
}

#[tokio::test]
async fn kitting_books_transfers_with_journal_and_target_place() {
    let k = kit_fixture().await;
    let (db, a) = (&k.f.db, &k.f.a);
    set(db, a, k.p, &input(None, None, Some(Some(k.f.kitting)))).await.unwrap();
    let before = db.scalar("SELECT COUNT(*) FROM bauteilbewegung", &[]).await.unwrap().as_i64().unwrap();
    // 2 boards: R 6 (from the fullest place), C 2, IC 2 (already there)
    let r = kit(db, a, k.p, 2.0, true).await.unwrap();
    assert!(r.gebucht);
    assert_eq!(r.umlagerungen, 2);
    let line = |v: i64| r.lines.iter().find(|l| l.variante_id == v).unwrap();
    assert_eq!((line(k.r).umlagern, line(k.r).fehlt), (6.0, 0.0));
    assert_eq!((line(k.c).umlagern, line(k.c).fehlt), (2.0, 0.0));
    assert_eq!((line(k.ic).umlagern, line(k.ic).schon_da), (0.0, 2.0));
    // the J1 position without a variant keeps it incomplete
    assert!(!r.complete && r.unlinked.len() == 1);
    assert_eq!((menge(db, k.r_a).await, menge(db, k.r_b).await, menge(db, k.c_a).await), (94.0, 5.0, 1.0));
    // the target place was created in the kitting box for the project
    let t = line(k.r).ziel_bauteilkiste_id.unwrap();
    let tp = crud::get(db, "bauteilkiste", t).await.unwrap().unwrap();
    assert_eq!((tp.int("kiste_id"), tp.int("projekt_id"), tp.float("menge")), (Some(k.f.kitting), Some(k.p), Some(6.0)));
    // two journal rows per transfer, as the usual transfer writes them
    let after = db.scalar("SELECT COUNT(*) FROM bauteilbewegung", &[]).await.unwrap().as_i64().unwrap();
    assert_eq!(after - before, 4);
    let j = db.query("SELECT PMMenge, Menge, Grund FROM bauteilbewegung WHERE BauteilKiste_ID = ?", &[Value::Int(t)]).await.unwrap();
    assert_eq!(j.len(), 1);
    assert_eq!((j[0].float("pmmenge"), j[0].float("menge")), (Some(6.0), Some(6.0)));
    assert!(j[0].text("grund").unwrap().starts_with("Umlagerung von Kiste „Allit Sorter 5“"), "{:?}", j[0].text("grund"));
    let out = db.query("SELECT PMMenge, Grund FROM bauteilbewegung WHERE BauteilKiste_ID = ? AND PMMenge < 0", &[Value::Int(k.r_a)]).await.unwrap();
    assert_eq!(out.len(), 1);
    assert!(out[0].text("grund").unwrap().contains("Bestückerkiste A"));

    // kitting again: the material is there, nothing more to move
    let again = kit(db, a, k.p, 2.0, false).await.unwrap();
    assert_eq!(again.umlagerungen, 0);
    let rl = again.lines.iter().find(|l| l.variante_id == k.r).unwrap();
    assert_eq!((rl.schon_da, rl.umlagern, rl.ziel_bauteilkiste_id), (6.0, 0.0, Some(t)));
    // more boards: only the difference, into the same place
    let more = kit(db, a, k.p, 3.0, true).await.unwrap();
    assert_eq!(more.lines.iter().find(|l| l.variante_id == k.r).unwrap().umlagern, 3.0);
    assert_eq!(menge(db, t).await, 9.0);

    // the variant has a place in the kitting box for another project: a problem, skipped
    let other = project(&k.f, "Andere Platine", None).await;
    set(db, a, other, &input(None, None, Some(Some(k.f.kitting)))).await.unwrap();
    pos(&k.f, other, Some(k.r), "R9", 1.0).await;
    let o = kit(db, a, other, 1.0, true).await.unwrap();
    let ol = o.lines.iter().find(|l| l.variante_id == k.r).unwrap();
    assert!(ol.problem.as_deref().unwrap().contains(&format!("Projekt #{}", k.p)), "{:?}", ol.problem);
    assert_eq!((ol.umlagern, o.umlagerungen), (0.0, 0));
    assert_eq!(menge(db, t).await, 9.0);
}

/// Review of #216: never take material already kitted for another project;
/// a free target place becomes the project's when booking (no second project
/// counts it); two places with the target's compartment are a problem, as
/// the transfer could not tell them apart.
#[tokio::test]
async fn kitting_respects_other_kits_and_ambiguous_targets() {
    let f = fx().await;
    let (db, a) = (&f.db, &f.a);
    let r = variant(&f, "R 1k").await;
    let src = place(&f, r, f.sorter, "1", 10.0).await;
    // project A collects its material in its own kitting box
    let mut tx = db.begin("t").await.unwrap();
    let kit_a = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Bestückerkiste B"}).await.unwrap();
    tx.commit().await.unwrap();
    let pa = project(&f, "Platine A", None).await;
    set(db, a, pa, &input(None, None, Some(Some(kit_a)))).await.unwrap();
    pos(&f, pa, Some(r), "R1", 4.0).await;
    let ra = kit(db, a, pa, 1.0, true).await.unwrap();
    assert_eq!(ra.umlagerungen, 1);
    assert_eq!(menge(db, src).await, 6.0);
    // project B (other kitting box) needs 10: only the 6 left in the sorter, never A's 4
    let pb = project(&f, "Platine B", None).await;
    set(db, a, pb, &input(None, None, Some(Some(f.kitting)))).await.unwrap();
    pos(&f, pb, Some(r), "R1", 10.0).await;
    let free = place(&f, r, f.kitting, "", 0.0).await;
    let plan = kit(db, a, pb, 1.0, false).await.unwrap();
    let l = &plan.lines[0];
    assert_eq!((l.umlagern, l.fehlt, l.ziel_bauteilkiste_id), (6.0, 4.0, Some(free)));
    assert_eq!(l.moves.iter().map(|m| m.von_bauteilkiste_id).collect::<Vec<_>>(), vec![src]);
    // booking assigns the free place to B
    kit(db, a, pb, 1.0, true).await.unwrap();
    let fp = crud::get(db, "bauteilkiste", free).await.unwrap().unwrap();
    assert_eq!((fp.int("projekt_id"), fp.float("menge")), (Some(pb), Some(6.0)));
    // a third project sharing B's kitting box does not count B's material
    let pc = project(&f, "Platine C", None).await;
    set(db, a, pc, &input(None, None, Some(Some(f.kitting)))).await.unwrap();
    pos(&f, pc, Some(r), "R1", 1.0).await;
    let c = kit(db, a, pc, 1.0, false).await.unwrap();
    assert!(c.lines[0].problem.as_deref().unwrap().contains(&format!("Projekt #{pb}")), "{:?}", c.lines[0].problem);
    assert_eq!(c.lines[0].schon_da, 0.0);

    // B's own place and a second place with the same compartment: target unclear
    let s2 = place(&f, r, f.regal, "", 3.0).await;
    // (EleLa allows such duplicates; ElagER itself would refuse to create one)
    let bid = crud::get(db, "bauteilkiste", free).await.unwrap().unwrap().int("bauteil_id");
    let mut tx = db.begin("t").await.unwrap();
    crud::insert(&mut tx, "bauteilkiste", &data! {"bauteil_id" => bid, "bauteilvariante_id" => r, "kiste_id" => f.kitting, "menge" => 0.0, "status" => 0}).await.unwrap();
    tx.commit().await.unwrap();
    let p = kit(db, a, pb, 1.0, false).await.unwrap();
    assert!(p.lines[0].problem.as_deref().unwrap().contains("mehrfach"), "{:?}", p.lines[0].problem);
    let b = kit(db, a, pb, 1.0, true).await.unwrap();
    assert_eq!((b.umlagerungen, menge(db, s2).await), (0, 3.0));
}
