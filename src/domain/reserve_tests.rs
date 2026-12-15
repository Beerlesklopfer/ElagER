// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reserve stock: split, reserve place, label, code, refill and the v22 tables.

use super::*;
use crate::data;
use crate::domain::scancode::{interpret, Meaning};

#[test]
fn split_fills_the_place_up_to_its_maximum() {
    // no maximum: everything onto the place
    assert_eq!(split(80.0, None, 50.0), (50.0, 0.0));
    // room for 20
    assert_eq!(split(80.0, Some(100.0), 50.0), (20.0, 30.0));
    // fits completely
    assert_eq!(split(10.0, Some(100.0), 50.0), (50.0, 0.0));
    // exactly full afterwards
    assert_eq!(split(50.0, Some(100.0), 50.0), (50.0, 0.0));
    // already full or over the maximum: all into the reserve
    assert_eq!(split(100.0, Some(100.0), 7.0), (0.0, 7.0));
    assert_eq!(split(120.0, Some(100.0), 7.0), (0.0, 7.0));
    // a negative stock counts as empty
    assert_eq!(split(-5.0, Some(10.0), 15.0), (10.0, 5.0));
    // fractions: only the cut part is rounded, the reserve is the rest
    assert_eq!(split(0.1, Some(0.4), 0.5), (0.3, 0.5 - 0.3));
    let (h, r) = split(0.0, Some(1.0 / 3.0), 1.0);
    assert_eq!((h, h + r), (0.333, 1.0));
    // no maximum or room enough: the quantity as booked
    assert_eq!(split(0.0, None, 0.1234), (0.1234, 0.0));
    assert_eq!(split(0.0, Some(1.0), 0.1234), (0.1234, 0.0));
    // a withdrawal is never split
    assert_eq!(split(10.0, Some(5.0), -3.0), (-3.0, 0.0));
    // a broken maximum is ignored
    assert_eq!(split(10.0, Some(f64::NAN), 5.0), (5.0, 0.0));
    assert_eq!(split(10.0, Some(-1.0), 5.0), (5.0, 0.0));
}

#[test]
fn refill_suggestion() {
    assert_eq!(suggest_refill(30.0, 20.0, Some(100.0)), 30.0);
    assert_eq!(suggest_refill(300.0, 20.0, Some(100.0)), 80.0);
    assert_eq!(suggest_refill(30.0, 120.0, Some(100.0)), 0.0);
    assert_eq!(suggest_refill(30.0, 20.0, None), 30.0);
    assert_eq!(suggest_refill(-2.0, 0.0, None), 0.0);
}

#[test]
fn reserve_code_is_understood() {
    assert_eq!(code(31), "EL-R31");
    assert_eq!(interpret("EL-R31"), Meaning::Reserve { id: 31 });
    assert_eq!(interpret(" el-r7 "), Meaning::Reserve { id: 7 });
    // a German keyboard layout types ß for -
    assert_eq!(interpret("ELßR7"), Meaning::Reserve { id: 7 });
    // the other prefixes stay as they were
    assert_eq!(interpret("EL-K3"), Meaning::Box { id: 3 });
    assert!(matches!(interpret("EL-RX"), Meaning::Plain { .. }));
    assert_eq!(short_place(Some("Allit Sorter 5"), Some(" 27h ")), "Allit Sorter 5 · Fach 27h");
    assert_eq!(short_place(None, None), "ohne Kiste");
}

/// v21 → v22 adds both tables (all backends get them, MySQL with its TRY index);
/// `--purge` keeps them (user data).
#[tokio::test]
async fn upgrade_adds_the_reserve_tables() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    assert!(db.schema().await.has_table(PLACES) && db.schema().await.has_table(BOXES));
    db.execute_raw(&format!("DROP TABLE {PLACES}")).await.unwrap();
    db.execute_raw(&format!("DROP TABLE {BOXES}")).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 21 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(21));
    assert!(db.schema().await.has_table(PLACES) && db.schema().await.has_table(BOXES));
    assert_eq!(db.schema().await.elager_ddl_version, Some(crate::db::ddl::DDL_VERSION));
    assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), None);
    for b in [crate::db::Backend::Sqlite, crate::db::Backend::Postgres, crate::db::Backend::MySql] {
        let s = crate::db::ddl::upgrade_statements(b).join(";\n");
        assert!(s.contains("CREATE TABLE IF NOT EXISTS elager_lagerplatz") && s.contains("elager_lagerplatz_ux"), "{b:?}");
        assert!(s.contains("CREATE TABLE IF NOT EXISTS elager_reservekiste") && s.contains("elager_reservekiste_ux"), "{b:?}");
        let purge = crate::db::ddl::uninstall_statements(b, &[], true).join(";\n");
        assert!(!purge.contains(PLACES) && !purge.contains(BOXES), "{b:?}");
    }
    // EleLa's tables are not touched: bauteilkiste and kiste keep their columns
    let schema = db.schema().await;
    assert!(!schema.has_col("bauteilkiste", "hoechstmenge") && !schema.has_col("kiste", "reservelager"));
}

struct Fixture {
    _dir: tempfile::TempDir,
    db: Db,
    actor: Actor,
    part: i64,
    var: i64,
    home_box: i64,
    reserve_box: i64,
    home: i64,
}

async fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let actor = Actor::new("tester");
    let mut tx = db.begin("t").await.unwrap();
    let part = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "1N4148"}).await.unwrap();
    let var = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => part, "bezeichnung" => "DO-35"}).await.unwrap();
    let home_box = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Allit Sorter 5"}).await.unwrap();
    let reserve_box = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Massenlager 1"}).await.unwrap();
    tx.commit().await.unwrap();
    let home = stock::create_entry(&db, &actor, var, home_box, Some("27h".into()), None, None).await.unwrap();
    Fixture { _dir: dir, db, actor, part, var, home_box, reserve_box, home }
}

fn booking(place: i64, n: f64) -> Booking {
    Booking { bauteilkiste_id: Some(place), delta: n, reason: Some("Lieferung".into()), ..Default::default() }
}

async fn menge(db: &Db, place: i64) -> f64 {
    crud::get(db, "bauteilkiste", place).await.unwrap().unwrap().float("menge").unwrap()
}

#[tokio::test]
async fn split_booking_creates_and_reuses_the_reserve_place() {
    let f = fixture().await;
    let (db, a) = (&f.db, &f.actor);
    stock::book(db, a, &booking(f.home, 80.0)).await.unwrap();
    // the maximum goes through the place's update (ElageR's own table)
    stock::update_entry(db, a, f.home, data! {"hoechstmenge" => "100"}).await.unwrap();
    assert!(stock::update_entry(db, a, f.home, data! {"hoechstmenge" => -1.0}).await.is_err());

    // the plan proposes the split, books nothing
    let p = plan(db, a, &booking(f.home, 50.0), &SplitOptions::default()).await.unwrap();
    assert_eq!((p.home_qty, p.reserve_qty, p.hoechstmenge), (20.0, 30.0, Some(100.0)));
    assert!(p.reserve_place.is_none() && p.reserve_boxes.is_empty() && !p.new_place);
    assert_eq!(p.home.text, "Allit Sorter 5 · Fach 27h");
    assert_eq!(menge(db, f.home).await, 80.0);

    // no reserve box yet: refused, nothing booked
    let e = book_split(db, a, &booking(f.home, 50.0), &SplitOptions::default()).await.unwrap_err().to_string();
    assert!(e.contains("keine Kiste ist als Reservelager markiert"), "{e}");
    // a box not flagged is refused
    let o = SplitOptions { reserve_kiste_id: Some(f.home_box), ..Default::default() };
    let e = book_split(db, a, &booking(f.home, 50.0), &o).await.unwrap_err().to_string();
    assert!(e.contains("nicht als Reservelager markiert"), "{e}");
    assert_eq!(menge(db, f.home).await, 80.0);

    set_box(db, a, f.reserve_box, true).await.unwrap();
    let e = book_split(db, a, &booking(f.home, 50.0), &SplitOptions::default()).await.unwrap_err().to_string();
    assert!(e.contains("Reservelager wählen") && e.contains("Massenlager 1"), "{e}");

    // into the reserve box, compartment 3: the place is created and linked
    let o = SplitOptions { reserve_kiste_id: Some(f.reserve_box), reserve_lagernr: Some(" 3 ".into()), ..Default::default() };
    let r = book_split(db, a, &booking(f.home, 50.0), &o).await.unwrap();
    assert_eq!((r.home_qty, r.reserve_qty, r.reserve_created), (20.0, 30.0, true));
    let rid = r.reserve_place_id.unwrap();
    assert_eq!((menge(db, f.home).await, menge(db, rid).await), (100.0, 30.0));
    let rp = crud::get(db, "bauteilkiste", rid).await.unwrap().unwrap();
    assert_eq!((rp.int("kiste_id"), rp.text("lagernr").as_deref(), rp.int("bauteilvariante_id")), (Some(f.reserve_box), Some("3"), Some(f.var)));
    assert!(r.meldung.contains("20 Stück") && r.meldung.contains("30 Stück ins Reservelager"), "{}", r.meldung);
    // both bookings are journaled; the reserve's reason names the home place
    let j = db.query("SELECT PMMenge, Grund FROM bauteilbewegung WHERE BauteilKiste_ID = ?", &[Value::Int(rid)]).await.unwrap();
    assert_eq!(j.len(), 1);
    let why = j[0].text("grund").unwrap();
    assert!(why.starts_with("Lieferung – Reservelager für Kiste „Allit Sorter 5“, Fach 27h"), "{why}");

    // the place lists show maximum and reserve
    let d = crate::domain::parts::part_detail(db, f.part).await.unwrap();
    let h = d.lager.iter().find(|e| e.int("id") == Some(f.home)).unwrap();
    assert_eq!((h.float("hoechstmenge"), h.float("reserve_menge")), (Some(100.0), Some(30.0)));
    let res = d.lager.iter().find(|e| e.int("id") == Some(rid)).unwrap();
    assert_eq!(res.int("stammplatz_id"), Some(f.home));
    let boxes = crate::domain::misc::boxes(db).await.unwrap();
    let flag = |id: i64| boxes.iter().find(|b| b.int("id") == Some(id)).and_then(|b| b.get("reservelager").cloned());
    assert_eq!((flag(f.reserve_box), flag(f.home_box)), (Some(Value::Bool(true)), Some(Value::Bool(false))));

    // the place is full: the next delivery goes into the existing reserve place
    let r = book_split(db, a, &booking(f.home, 10.0), &SplitOptions::default()).await.unwrap();
    assert_eq!((r.home_qty, r.reserve_qty, r.reserve_place_id, r.reserve_created), (0.0, 10.0, Some(rid), false));
    assert!(r.home.is_none() && r.main_booking().is_some());
    assert_eq!(menge(db, rid).await, 40.0);
    // the user's own split wins
    let o = SplitOptions { home_qty: Some(0.0), ..Default::default() };
    stock::book(db, a, &booking(f.home, -15.0)).await.unwrap();
    let r = book_split(db, a, &booking(f.home, 5.0), &o).await.unwrap();
    assert_eq!((r.home_qty, r.reserve_qty), (0.0, 5.0));
    assert!(book_split(db, a, &booking(f.home, 5.0), &SplitOptions { home_qty: Some(6.0), ..Default::default() }).await.is_err());
    // a withdrawal is never split
    assert!(book_split(db, a, &booking(f.home, -1.0), &SplitOptions::default()).await.is_err());
    // without a maximum all of it goes onto the place
    stock::update_entry(db, a, f.home, data! {"hoechstmenge" => ""}).await.unwrap();
    let r = book_split(db, a, &booking(f.home, 7.0), &SplitOptions::default()).await.unwrap();
    assert_eq!((r.home_qty, r.reserve_qty, r.reserve_place_id), (7.0, 0.0, None));
}

#[tokio::test]
async fn reserve_label_scan_and_refill() {
    let f = fixture().await;
    let (db, a) = (&f.db, &f.actor);
    set_box(db, a, f.reserve_box, true).await.unwrap();
    stock::update_entry(db, a, f.home, data! {"hoechstmenge" => 100.0}).await.unwrap();
    let o = SplitOptions { reserve_kiste_id: Some(f.reserve_box), ..Default::default() };
    let r = book_split(db, a, &booking(f.home, 130.0), &o).await.unwrap();
    let rid = r.reserve_place_id.unwrap();
    assert_eq!((r.home_qty, r.reserve_qty), (100.0, 30.0));

    // the label: part, variant, quantity, date, home place, hint, QR code EL-R<id>
    let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
    let (i, home) = need_info(db, rid).await.unwrap();
    let job = job_of(&i, &home, 30.0, day);
    let Layout::Reserve { title, rows, note, note_short, code: c } = &job.layout else { panic!("{:?}", job.layout) };
    assert_eq!((title.as_str(), c.as_str(), note.as_str(), note_short.as_str()), ("1N4148", format!("EL-R{rid}").as_str(), HINT, HINT_SHORT));
    // by priority: home place and quantity first
    let vals: Vec<&str> = rows.iter().map(|r| r.1.as_str()).collect();
    assert_eq!(vals, ["Allit Sorter 5 · Fach 27h", "30 Stück", "DO-35", "15.12.2026", "Massenlager 1"]);
    assert_eq!(job.layout.art(), "reserve");
    // drawn on a 62 mm endless tape and on a narrow PT tape
    for g in [
        crate::domain::render::Geometry { serie: "QL", dots: 696, length: None, dpi: 300 },
        crate::domain::render::Geometry { serie: "PT", dots: 128, length: None, dpi: 180 },
    ] {
        let out = crate::domain::render::render(&job, g, 0).unwrap();
        assert!(out.send.iter().any(|m| m.m.iter().any(|&b| b != 0)), "{}", g.serie);
    }
    // as the print dialog posts it back
    let back: Job = serde_json::from_value(serde_json::to_value(&job).unwrap()).unwrap();
    assert_eq!(back.layout.art(), "reserve");
    // a place without home place has no reserve label
    assert!(label_job(db, f.home, None).await.unwrap_err().to_string().contains("kein Reserveplatz"));

    // the scanned code resolves to the reserve place with its home place
    let hit = crate::domain::scan::resolve(db, crate::domain::scan::Code { format: "qrcode".into(), text: format!("EL-R{rid}") }).await.unwrap();
    let info = hit.reserve.unwrap();
    assert_eq!((info.id, info.menge, info.stammplatz.as_ref().map(|h| h.id), info.vorschlag), (rid, 30.0, Some(f.home), 0.0));
    let hits = crate::domain::search::search(db, &format!("EL-R{rid}"), 10).await.unwrap();
    assert_eq!(hits.first().map(|h| (h.kind, h.id)), Some(("reserve", rid)));

    // the home place is full: nothing to refill
    assert!(refill(db, a, rid, None).await.is_err());
    // 25 taken out: the suggestion is 25, the refill a journaled transfer
    stock::book(db, a, &booking(f.home, -25.0)).await.unwrap();
    assert_eq!(info_vorschlag(db, rid).await, 25.0);
    let (from, to) = refill(db, a, rid, None).await.unwrap();
    assert_eq!((from.bauteilkiste_id, from.menge_nachher, to.bauteilkiste_id, to.menge_nachher), (rid, 5.0, f.home, 100.0));
    let j = db.query("SELECT Grund FROM bauteilbewegung WHERE BauteilKiste_ID = ? ORDER BY ID DESC", &[Value::Int(f.home)]).await.unwrap();
    assert!(j[0].text("grund").unwrap().starts_with("Umlagerung von Kiste „Massenlager 1“"), "{:?}", j[0]);
    // a given quantity beyond the reserve is refused
    assert!(refill(db, a, rid, Some(6.0)).await.unwrap_err().to_string().contains("nur 5 Stück"));
    // the refill goes onto the home place itself, even with a second place of the
    // variant in the same compartment (left by EleLa)
    let mut tx = db.begin("t").await.unwrap();
    let twin = crud::insert(&mut tx, "bauteilkiste", &data! {"bauteil_id" => f.part, "bauteilvariante_id" => f.var, "kiste_id" => f.home_box, "lagernr" => "27h ", "menge" => 0.0, "status" => 0})
        .await
        .unwrap();
    tx.commit().await.unwrap();
    stock::book(db, a, &booking(f.home, -3.0)).await.unwrap();
    let (_, to) = refill(db, a, rid, Some(2.0)).await.unwrap();
    assert_eq!((to.bauteilkiste_id, menge(db, twin).await), (f.home, 0.0));
    // a search hit EL-R… only for a real reserve place
    let hits = crate::domain::search::search(db, &format!("EL-R{}", f.home), 10).await.unwrap();
    assert!(!hits.iter().any(|h| h.kind == "reserve"), "{:?}", hits.iter().map(|h| h.kind).collect::<Vec<_>>());
}

/// On PT tape the label leaves out rows from the end and takes the short hint;
/// whatever is cut is reported. On 62 mm QL everything fits.
#[test]
fn reserve_label_on_narrow_tapes() {
    use crate::domain::render::{render, Geometry};
    let i = ReserveInfo {
        id: 12,
        variante_id: Some(1),
        bauteil_id: Some(1),
        bauteil: "1N4148".into(),
        variante: "DO-35".into(),
        kiste_id: Some(2),
        kiste: Some("Massenlager 1".into()),
        lagernr: Some("3".into()),
        menge: 30.0,
        stammplatz: None,
        hoechstmenge: Some(100.0),
        vorschlag: 0.0,
    };
    let home = PlaceRef { id: 1, kiste_id: Some(1), kiste: Some("Allit Sorter 5".into()), lagernr: Some("27h".into()), menge: 100.0, text: "Allit Sorter 5 · Fach 27h".into() };
    let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
    let job = job_of(&i, &home, 30.0, day);
    let ql = render(&job, Geometry { serie: "QL", dots: 696, length: None, dpi: 300 }, 0).unwrap();
    assert_eq!(ql.warn, None);
    // 24 mm: the QR code fits, not all rows: reported
    let pt24 = render(&job, Geometry { serie: "PT", dots: 128, length: None, dpi: 180 }, 0).unwrap();
    assert_eq!(pt24.warn, Some("text"));
    // 12 mm: neither the code nor all rows
    let pt12 = render(&job, Geometry { serie: "PT", dots: 70, length: None, dpi: 180 }, 0).unwrap();
    assert_eq!(pt12.warn, Some("qr_text"));
    // never longer than 80 mm
    for r in [&pt24, &pt12] {
        assert!(r.shown.iter().all(|m| m.w <= crate::domain::render::dots(80.0, 180)), "{:?}", r.shown.iter().map(|m| m.w).collect::<Vec<_>>());
    }
    // what fits is drawn with the highest rows first: home place and quantity
    // stay on 24 mm (drawing with just those two and the short hint fits)
    let mut few = job.clone();
    if let Layout::Reserve { rows, note, .. } = &mut few.layout {
        rows.truncate(2);
        *note = HINT_SHORT.into();
    }
    let r = render(&few, Geometry { serie: "PT", dots: 128, length: None, dpi: 180 }, 0).unwrap();
    assert_eq!(r.warn, None);
    // the full label is drawn at least that long, to show the same
    assert!(pt24.shown[0].w >= r.shown[0].w, "{} {}", pt24.shown[0].w, r.shown[0].w);
    // a label that fits keeps the length asked for
    let mut tiny = few.clone();
    if let Layout::Reserve { rows, note, .. } = &mut tiny.layout {
        // just the quantity: fits beside the code at the default 40 mm
        rows.remove(0);
        rows.truncate(1);
        note.clear();
    }
    let t = render(&tiny, Geometry { serie: "PT", dots: 128, length: None, dpi: 180 }, 0).unwrap();
    let asked = render(&tiny, Geometry { serie: "PT", dots: 128, length: Some(t.shown[0].w), dpi: 180 }, 0).unwrap();
    assert_eq!((t.warn, t.shown[0].w), (None, asked.shown[0].w));
    assert_eq!(t.shown[0].w, crate::domain::render::dots(40.0, 180) - 2 * crate::domain::printers::raster::PT_MARGIN);
}

async fn info_vorschlag(db: &Db, id: i64) -> f64 {
    info(db, id).await.unwrap().unwrap().vorschlag
}

#[tokio::test]
async fn home_link_rules_and_forgetting_a_place() {
    let f = fixture().await;
    let (db, a) = (&f.db, &f.actor);
    let other = stock::create_entry(db, a, f.var, f.reserve_box, None, None, None).await.unwrap();
    // link by hand (update_storage_place home_place_id)
    stock::update_entry(db, a, other, data! {"stammplatz_id" => f.home}).await.unwrap();
    assert_eq!(info(db, other).await.unwrap().unwrap().stammplatz.map(|h| h.id), Some(f.home));
    // not onto itself, not onto a reserve place, not across variants
    assert!(stock::update_entry(db, a, other, data! {"stammplatz_id" => other}).await.is_err());
    assert!(stock::update_entry(db, a, f.home, data! {"stammplatz_id" => other}).await.is_err());
    // a home place with reserves cannot become a reserve place itself
    let third = stock::create_entry(db, a, f.var, f.home_box, Some("28".into()), None, None).await.unwrap();
    let e = stock::update_entry(db, a, f.home, data! {"stammplatz_id" => third}).await.unwrap_err().to_string();
    assert!(e.contains("selbst Stammplatz"), "{e}");
    // all or nothing: a refused link leaves the other fields as they were
    assert!(stock::update_entry(db, a, third, data! {"bezeichnung" => "neu", "stammplatz_id" => other}).await.is_err());
    assert_eq!(crud::get(db, "bauteilkiste", third).await.unwrap().unwrap().text("bezeichnung"), None);
    // a reserve place belongs to one home place: a split from another refuses it
    set_box(db, a, f.reserve_box, true).await.unwrap();
    let o = SplitOptions { reserve_place_id: Some(other), home_qty: Some(1.0), ..Default::default() };
    let e = book_split(db, a, &booking(third, 3.0), &o).await.unwrap_err().to_string();
    assert!(e.contains("schon Reserveplatz von"), "{e}");
    // the dry run checks the options like the booking and books nothing
    let e = plan(db, a, &booking(third, 3.0), &o).await.unwrap_err().to_string();
    assert!(e.contains("schon Reserveplatz von"), "{e}");
    let o = SplitOptions { reserve_kiste_id: Some(f.reserve_box), reserve_lagernr: Some("9".into()), home_qty: Some(1.0), ..Default::default() };
    let p = plan(db, a, &booking(third, 3.0), &o).await.unwrap();
    assert_eq!((p.home_qty, p.reserve_qty, p.new_reserve_place), (1.0, 2.0, true));
    assert_eq!(menge(db, third).await, 0.0);
    let n = db.query("SELECT COUNT(*) AS n FROM bauteilkiste WHERE Lagernr = '9'", &[]).await.unwrap();
    assert_eq!(n[0].int("n"), Some(0));
    // booking into a reserve place with split is refused
    let e = book_split(db, a, &booking(other, 3.0), &SplitOptions::default()).await.unwrap_err().to_string();
    assert!(e.contains("selbst ein Reserveplatz"), "{e}");
    set_box(db, a, f.reserve_box, false).await.unwrap();
    let mut tx = db.begin("t").await.unwrap();
    let v2 = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => f.part, "bezeichnung" => "SOD-323"}).await.unwrap();
    tx.commit().await.unwrap();
    let foreign = stock::create_entry(db, a, v2, f.home_box, Some("1".into()), None, None).await.unwrap();
    assert!(stock::update_entry(db, a, other, data! {"stammplatz_id" => foreign}).await.is_err());
    // the maximum and the link live side by side
    stock::update_entry(db, a, other, data! {"hoechstmenge" => 500.0}).await.unwrap();
    let mut rows = vec![data! {"id" => other}];
    annotate_places(db, &mut rows).await.unwrap();
    assert_eq!((rows[0].float("hoechstmenge"), rows[0].int("stammplatz_id")), (Some(500.0), Some(f.home)));
    // the home place deleted (empty): the reserve place no longer refills anything
    let (_, warnung) = stock::delete_entry(db, a, f.home).await.unwrap();
    assert!(warnung.is_some_and(|w| w.contains(&format!("#{other}"))));
    assert!(info(db, other).await.unwrap().unwrap().stammplatz.is_none());
    let n = db.query(&format!("SELECT COUNT(*) AS n FROM {PLACES} WHERE Stammplatz_ID IS NOT NULL"), &[]).await.unwrap();
    assert_eq!(n[0].int("n"), Some(0));
    // a row left behind by a place deleted elsewhere (EleLa) is not taken for a new one
    db.execute_raw(&format!("UPDATE {PLACES} SET Bauteilkiste_GUID = '{{00000000-0000-4000-8000-000000000000}}'")).await.unwrap();
    let mut rows = vec![data! {"id" => other}];
    annotate_places(db, &mut rows).await.unwrap();
    assert_eq!(rows[0].float("hoechstmenge"), None);
    // unflagging a box
    set_box(db, a, f.reserve_box, true).await.unwrap();
    assert_eq!(reserve_boxes(db).await.unwrap(), vec![BoxRef { id: f.reserve_box, bezeichnung: "Massenlager 1".into() }]);
    set_box(db, a, f.reserve_box, false).await.unwrap();
    assert!(reserve_boxes(db).await.unwrap().is_empty());
    assert!(set_box(db, a, 9999, true).await.is_err());
}

#[tokio::test]
async fn order_receipt_with_split() {
    let f = fixture().await;
    let (db, a) = (&f.db, &f.actor);
    set_box(db, a, f.reserve_box, true).await.unwrap();
    stock::update_entry(db, a, f.home, data! {"hoechstmenge" => 50.0}).await.unwrap();
    let mut tx = db.begin("t").await.unwrap();
    let o = crud::insert(&mut tx, "bestellen", &data! {"bauteil_id" => f.part, "bauteilvariante_id" => f.var, "bauteilkiste_id" => f.home, "menge" => 80.0, "uselief12" => 1, "status" => 1})
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let rcv = crate::domain::orders::Receive {
        split_reserve: true,
        split: SplitOptions { reserve_kiste_id: Some(f.reserve_box), reserve_lagernr: Some("12".into()), ..Default::default() },
        ..Default::default()
    };
    let r = crate::domain::orders::receive(db, a, o, &rcv).await.unwrap();
    let sp = r.split.unwrap();
    assert_eq!((r.stueck, sp.home_qty, sp.reserve_qty), (80.0, 50.0, 30.0));
    assert_eq!(r.booking.bauteilkiste_id, f.home);
    let rid = sp.reserve_place_id.unwrap();
    // both journal rows belong to the order line; the line keeps its home place
    let j = db.query("SELECT BauteilKiste_ID FROM bauteilbewegung WHERE Bestellen_ID = ? ORDER BY ID", &[Value::Int(o)]).await.unwrap();
    assert_eq!(j.iter().map(|r| r.int("bauteilkiste_id")).collect::<Vec<_>>(), vec![Some(f.home), Some(rid)]);
    let line = crud::get(db, "bestellen", o).await.unwrap().unwrap();
    assert_eq!((line.int("bauteilkiste_id"), line.int("status")), (Some(f.home), Some(crate::domain::codes::BEST_EINGELAGERT)));
}
