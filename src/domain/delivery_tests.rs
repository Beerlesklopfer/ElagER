// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Goods receipt: delivery by order number or code, place suggestions, booking
//! through `orders::receive` (partial and over delivery, new place in a compartment).

use super::*;
use crate::data;
use crate::db::crud;
use crate::domain::codes::{BEST_EINGELAGERT, BEST_TEILLIEFERUNG};
use crate::domain::orders::{self, Receive};
use crate::domain::{stock, Actor};

#[test]
fn compartments_and_numbers() {
    assert_eq!(compartment_text(3, None, 4, 2), "03");
    assert_eq!(compartment_text(7, Some('v'), 10, 12), "007v");
    // 4 × 2: 1 blocked, 2-3 joined (3 covered), 6 split; 4 and 6h hold something
    let layout = Layout::parse(Some("1"), Some("2-3"), Some("6")).unwrap();
    let b = BoxGrid { id: 9, name: "S".into(), cols: 4, rows: 2, layout };
    let at = |id: i64, f: &str| PlaceInfo { id, box_id: Some(9), compartment: Some(f.into()), ..Default::default() };
    let elsewhere = PlaceInfo { id: 3, box_id: Some(8), compartment: Some("05".into()), ..Default::default() };
    let free = free_compartments(&b, &[at(1, "04"), at(2, "6h"), elsewhere]);
    assert_eq!(free, vec![(2, None), (5, None), (6, Some('v')), (7, None), (8, None)]);
}

#[test]
fn article_numbers_match_loosely() {
    assert_eq!(squeeze(" 1N 4148 "), "1n4148");
    assert_eq!(squeeze("296-1234-1-ND"), "29612341nd");
    let lines = vec![(1, Some("1N 4148".to_string()), Some("1N4148-T".to_string())), (2, Some("KERKO 100N".to_string()), Some("C0805C104".to_string()))];
    assert_eq!(match_numbers(&lines, &["1n4148".into()]), (vec![1], Some("supplier_pn")));
    assert_eq!(match_numbers(&lines, &["C0805C104".into()]), (vec![2], Some("mpn")));
    assert_eq!(match_numbers(&lines, &["nichts".into()]), (vec![], None));
    // too short to mean anything
    assert_eq!(match_numbers(&lines, &["1n".into()]), (vec![], None));
}

struct Fx {
    _dir: tempfile::TempDir,
    db: Db,
    a: Actor,
    reichelt: i64,
    sorter: i64,
    sorter2: i64,
    massen: i64,
    /// ceramic capacitor 100n, variant with a place in sorter 03
    kerko_var: i64,
    kerko_place: i64,
    /// another variant of the same part, no place
    kerko_var2: i64,
    /// another ceramic capacitor (same category), no place at all
    kerko22_var: i64,
    /// a third one (same category)
    kerko47_var: i64,
    /// an electrolytic capacitor (sibling category), no place
    elko_var: i64,
    /// a resistor in SOT-23 (same package as the transistor in sorter2)
    widerstand_var: i64,
}

async fn part(tx: &mut crate::db::Tx, name: &str, typ: i64) -> i64 {
    crud::insert(tx, "bauteil", &data! {"tree_typ_id" => typ, "bezeichnung" => name}).await.unwrap()
}

async fn var(tx: &mut crate::db::Tx, p: i64, name: &str, g: Option<i64>) -> i64 {
    crud::insert(tx, "bauteilvariante", &data! {"bauteil_id" => p, "bezeichnung" => name, "gehause_id" => g}).await.unwrap()
}

async fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let a = Actor::new("tester");
    let mut tx = db.begin("t").await.unwrap();
    let kond = crud::insert(&mut tx, "tree_typ", &data! {"bezeichnung" => "Kondensatoren", "id_id" => 0}).await.unwrap();
    let keramik = crud::insert(&mut tx, "tree_typ", &data! {"bezeichnung" => "Keramik", "id_id" => kond}).await.unwrap();
    let elko_t = crud::insert(&mut tx, "tree_typ", &data! {"bezeichnung" => "Elko", "id_id" => kond}).await.unwrap();
    let wid_t = crud::insert(&mut tx, "tree_typ", &data! {"bezeichnung" => "Widerstände", "id_id" => 0}).await.unwrap();
    let trans_t = crud::insert(&mut tx, "tree_typ", &data! {"bezeichnung" => "Transistoren", "id_id" => 0}).await.unwrap();
    let sot23 = crud::insert(&mut tx, "gehause", &data! {"bezeichnung" => "SOT-23"}).await.unwrap();
    let reichelt = crud::insert(&mut tx, "adr", &data! {"bezeichnung" => "Reichelt"}).await.unwrap();
    let sorter = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Allit Sorter 1", "groesse" => "4x2 Einschübe"}).await.unwrap();
    let sorter2 = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Allit Sorter 2", "groesse" => "4x2"}).await.unwrap();
    let massen = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Massenlager", "groesse" => "4x2"}).await.unwrap();
    let kerko = part(&mut tx, "Kerko 100n", keramik).await;
    let kerko22 = part(&mut tx, "Kerko 22p", keramik).await;
    let kerko47 = part(&mut tx, "Kerko 47p", keramik).await;
    let elko = part(&mut tx, "Elko 100µ", elko_t).await;
    let wid = part(&mut tx, "10k", wid_t).await;
    let bc = part(&mut tx, "BC847", trans_t).await;
    let kerko_var = var(&mut tx, kerko, "0805", None).await;
    let kerko_var2 = var(&mut tx, kerko, "THT", None).await;
    let kerko22_var = var(&mut tx, kerko22, "0805", None).await;
    let kerko47_var = var(&mut tx, kerko47, "0805", None).await;
    let elko_var = var(&mut tx, elko, "radial", None).await;
    let widerstand_var = var(&mut tx, wid, "SOT-23", Some(sot23)).await;
    let bc_var = var(&mut tx, bc, "SOT-23", Some(sot23)).await;
    tx.commit().await.unwrap();
    let kerko_place = stock::create_entry(&db, &a, kerko_var, sorter, Some("03".into()), None, None).await.unwrap();
    // 01 is taken by something else, 02 and 04 are free next to 03
    stock::create_entry(&db, &a, elko_var, sorter, Some("01".into()), None, None).await.unwrap();
    crate::domain::stock::delete_entry(&db, &a, stock::create_entry(&db, &a, elko_var, sorter, Some("08".into()), None, None).await.unwrap()).await.unwrap();
    stock::create_entry(&db, &a, bc_var, sorter2, Some("05".into()), None, None).await.unwrap();
    crate::domain::reserve::set_box(&db, &a, massen, true).await.unwrap();
    Fx { _dir: dir, db, a, reichelt, sorter, sorter2, massen, kerko_var, kerko_place, kerko_var2, kerko22_var, kerko47_var, elko_var, widerstand_var }
}

async fn line(f: &Fx, var: i64, auftrag: &str, status: i64, menge: f64) -> i64 {
    let mut tx = f.db.begin("t").await.unwrap();
    let part = crud::get_tx(&mut tx, "bauteilvariante", var).await.unwrap().unwrap().int("bauteil_id");
    let id = crud::insert(
        &mut tx,
        "bestellen",
        &data! {"bauteil_id" => part, "bauteilvariante_id" => var, "auftrag" => auftrag, "status" => status, "menge" => menge,
            "uselief12" => 1, "lief1_adr_id" => f.reichelt, "lief1_mengevpe" => 10.0, "lief1_bestellnr" => format!("RN {var}"), "lief1_epreis" => 1.0, "archiv" => 0},
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    id
}

fn by_id(d: &Delivery, id: i64) -> &Line {
    d.lines.iter().find(|l| l.id == id).unwrap()
}

#[tokio::test]
async fn suggestions_rank_variant_part_category_package() {
    let f = fx().await;
    let l_var = line(&f, f.kerko_var, "I-189846", 1, 2.0).await;
    let l_part = line(&f, f.kerko_var2, "I-189846", 1, 1.0).await;
    let l_cat = line(&f, f.kerko22_var, "I-189846", 1, 1.0).await;
    let l_cat2 = line(&f, f.kerko47_var, "I-189846", 1, 1.0).await;
    let l_sib = line(&f, f.elko_var, "I-189846", 1, 1.0).await;
    let l_pkg = line(&f, f.widerstand_var, "I-189846", 1, 1.0).await;
    let d = open(&f.db, &Query { order: Some("I-189846".into()), ..Default::default() }).await.unwrap();

    // 1. the variant's own place
    let s = &by_id(&d, l_var).suggestions;
    assert_eq!((s[0].kind, s[0].place_id, s[0].text.as_str()), ("variant", Some(f.kerko_place), "Allit Sorter 1 · Fach 03"));
    // 2. where the other variant of the part lies: a new place there
    let s = &by_id(&d, l_part).suggestions;
    assert_eq!((s[0].kind, s[0].place_id, s[0].box_id, s[0].compartment.as_deref()), ("part", None, Some(f.sorter), Some("03")));
    // 3. a free compartment next to the ceramic capacitor (02 and 04 equally near: 02);
    //    the next line of the same category gets another one
    let s = &by_id(&d, l_cat).suggestions;
    assert_eq!((s[0].kind, s[0].box_id, s[0].compartment.as_deref()), ("category", Some(f.sorter), Some("02")));
    let s2 = &by_id(&d, l_cat2).suggestions;
    assert_eq!((s2[0].kind, s2[0].compartment.as_deref()), ("category", Some("04")));
    // the electrolytic capacitor lies in 01 already (its own place) – its variant place wins
    let s = &by_id(&d, l_sib).suggestions;
    assert_eq!(s[0].kind, "variant");
    // the resistor: no place, no category in any box, but the transistor's package in sorter 2
    let s = &by_id(&d, l_pkg).suggestions;
    assert_eq!((s[0].kind, s[0].box_id), ("package", Some(f.sorter2)));
    assert_eq!(s[0].compartment.as_deref(), Some("01"), "nearest to 05 is 01 (same column)");
    // the reserve store is never suggested
    assert!(d.lines.iter().flat_map(|l| &l.suggestions).all(|s| s.box_id != Some(f.massen)));
    // the line's own target place comes before other places of the variant
    let other = stock::create_entry(&f.db, &f.a, f.kerko_var, f.sorter2, Some("08".into()), None, None).await.unwrap();
    let mut tx = f.db.begin("t").await.unwrap();
    crud::update(&mut tx, "bestellen", l_var, &data! {"bauteilkiste_id" => other}).await.unwrap();
    tx.commit().await.unwrap();
    let d = open(&f.db, &Query { order: Some("I-189846".into()), ..Default::default() }).await.unwrap();
    let s = &by_id(&d, l_var).suggestions;
    assert_eq!((s[0].kind, s[0].place_id), ("order", Some(other)));
    assert_eq!((s[1].kind, s[1].place_id), ("variant", Some(f.kerko_place)));
}

#[test]
fn sibling_category_counts_when_nothing_closer() {
    let mut s = Stock::default();
    s.parent.extend([(2, 1), (3, 1)]);
    s.boxes.push(BoxGrid { id: 5, name: "B".into(), cols: 2, rows: 2, layout: Layout::default() });
    s.places.push(PlaceInfo { id: 1, part: Some(10), variant: Some(11), box_id: Some(5), compartment: Some("01".into()), typ: Some(3), ..Default::default() });
    let w = Want { variant: 20, part: Some(21), typ: Some(2), ..Default::default() };
    let out = suggest(&s, &w, &mut HashSet::new());
    assert_eq!((out[0].kind, out[0].compartment.as_deref()), ("category", Some("02")));
    // a reserve box holds nothing to suggest
    s.reserve_boxes.insert(5);
    assert!(suggest(&s, &w, &mut HashSet::new()).is_empty());
}

#[tokio::test]
async fn delivery_by_order_number_and_code() {
    let f = fx().await;
    let open_ids = [
        line(&f, f.kerko_var, "I-189846", 0, 1.0).await,
        line(&f, f.kerko22_var, "I-189846", 1, 1.0).await,
        line(&f, f.kerko47_var, " i-189846 ", 2, 1.0).await,
        line(&f, f.elko_var, "I-189846", 4, 1.0).await,
        line(&f, f.widerstand_var, "I-189846", 5, 3.0).await,
    ];
    line(&f, f.kerko_var2, "I-189846", 3, 1.0).await; // stored
    line(&f, f.kerko_var2, "I-189846", 6, 1.0).await; // cancelled
    let archived = line(&f, f.kerko_var2, "I-189846", 1, 1.0).await;
    let mut tx = f.db.begin("t").await.unwrap();
    crud::update(&mut tx, "bestellen", archived, &data! {"archiv" => 1}).await.unwrap();
    tx.commit().await.unwrap();
    let other = line(&f, f.kerko_var, "I-200000", 1, 1.0).await;

    let d = open(&f.db, &Query { order: Some(" I-189846".into()), ..Default::default() }).await.unwrap();
    let mut ids: Vec<i64> = d.lines.iter().map(|l| l.id).collect();
    ids.sort();
    assert_eq!(ids, open_ids.to_vec());
    assert_eq!((d.order.as_deref(), d.supplier.as_deref(), d.supplier_id), (Some("I-189846"), Some("Reichelt"), Some(f.reichelt)));
    // packs × pack size; a partial delivery counts only what is still open
    let mut tx = f.db.begin("t").await.unwrap();
    crud::update(&mut tx, "bestellen", open_ids[4], &data! {"lager_mengevpesum" => 1.0}).await.unwrap();
    tx.commit().await.unwrap();
    let d = open(&f.db, &Query { order: Some("I-189846".into()), ..Default::default() }).await.unwrap();
    let l = by_id(&d, open_ids[4]);
    assert_eq!((l.ordered, l.received, l.open, l.pack_size, l.pieces), (3.0, 1.0, 2.0, 10.0, 20.0));

    // the choice list: one row per order number
    let all = open_deliveries(&f.db).await.unwrap();
    let mine: Vec<(&str, usize)> = all.iter().map(|s| (s.order.as_deref().unwrap_or(""), s.lines)).collect();
    assert!(mine.contains(&("I-189846", 5)) && mine.contains(&("I-200000", 1)), "{mine:?}");

    // a delivery note's number opens it, so does the supplier number of a bag (Reichelt
    // article number) – and names its line
    let d = open(&f.db, &Query { code: Some("i-189846".into()), ..Default::default() }).await.unwrap();
    assert_eq!(d.lines.len(), 5);
    assert!(d.matched.is_empty());
    let d = open(&f.db, &Query { code: Some(format!("RN{}", f.widerstand_var)), ..Default::default() }).await.unwrap();
    assert_eq!((d.order.as_deref(), d.matched.clone()), (Some("I-189846"), vec![open_ids[4]]));
    // a part open in two deliveries: the user chooses
    let e = open(&f.db, &Query { code: Some(format!("RN {}", f.kerko_var)), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("I-200000"), "{e}");
    let e = open(&f.db, &Query { code: Some("gibt es nicht".into()), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("keine offene Lieferung"), "{e}");
    // within the delivery: a Kanban card and a bag label name the line
    let q = Query { order: Some("I-189846".into()), ..Default::default() };
    let m = match_code(&f.db, &q, &format!("EL-V{}", f.kerko22_var)).await.unwrap();
    assert_eq!((m.line_ids, m.how), (vec![open_ids[1]], Some("variant")));
    let m = match_code(&f.db, &q, &format!("rn {}", f.kerko47_var)).await.unwrap();
    assert_eq!(m.line_ids, vec![open_ids[2]]);
    // by supplier: all its open lines; without order number: none here
    let d = open(&f.db, &Query { supplier_id: Some(f.reichelt), ..Default::default() }).await.unwrap();
    assert_eq!((d.lines.len(), d.order.clone()), (6, None));
    assert!(d.lines.iter().any(|l| l.id == other));
    let d = open(&f.db, &Query { supplier_id: Some(f.reichelt), without_order: true, ..Default::default() }).await.unwrap();
    assert!(d.lines.is_empty());
    assert!(open(&f.db, &Query::default()).await.is_err());
}

#[tokio::test]
async fn receive_partial_over_and_into_a_new_compartment() {
    let f = fx().await;
    let id = line(&f, f.kerko22_var, "I-189846", 1, 3.0).await;
    // the suggested free compartment: a new place made in the booking itself
    let d = open(&f.db, &Query { order: Some("I-189846".into()), ..Default::default() }).await.unwrap();
    let s = by_id(&d, id).suggestions[0].clone();
    assert_eq!((s.box_id, s.compartment.as_deref()), (Some(f.sorter), Some("02")));
    let r = orders::receive(&f.db, &f.a, id, &Receive { menge: Some(1.0), kiste_id: s.box_id, lagernr: s.compartment.clone(), ..Default::default() }).await.unwrap();
    assert_eq!((r.stueck, r.status), (10.0, BEST_TEILLIEFERUNG));
    let place = crud::get(&f.db, "bauteilkiste", r.booking.bauteilkiste_id).await.unwrap().unwrap();
    assert_eq!((place.int("kiste_id"), place.text("lagernr").as_deref(), place.float("menge")), (Some(f.sorter), Some("02"), Some(10.0)));
    // the line stays open with the rest, now with its place first
    let d = open(&f.db, &Query { order: Some("I-189846".into()), ..Default::default() }).await.unwrap();
    let l = by_id(&d, id);
    assert_eq!((l.open, l.pieces, l.suggestions[0].kind, l.suggestions[0].place_id), (2.0, 20.0, "order", Some(r.booking.bauteilkiste_id)));
    // more than ordered: booked (the window asks first), the line is stored and leaves the delivery
    let r2 = orders::receive(&f.db, &f.a, id, &Receive { menge: Some(4.0), kiste_id: Some(f.sorter), lagernr: Some("02".into()), ..Default::default() }).await.unwrap();
    assert_eq!((r2.status, r2.booking.bauteilkiste_id, r2.booking.menge_nachher), (BEST_EINGELAGERT, r.booking.bauteilkiste_id, 50.0));
    let line_row = crud::get(&f.db, "bestellen", id).await.unwrap().unwrap();
    assert_eq!(line_row.float("lager_mengevpesum"), Some(5.0));
    let d = open(&f.db, &Query { order: Some("I-189846".into()), ..Default::default() }).await.unwrap();
    assert!(d.lines.iter().all(|l| l.id != id));
    // weighted price as before: 1.0 per pack of 10 = 0.1 per piece
    let v = crud::get(&f.db, "bauteilvariante", f.kerko22_var).await.unwrap().unwrap();
    assert!((v.float("epreis").unwrap() - 0.1).abs() < 1e-9);

    // a compartment needs a box; a blocked one is refused
    let id2 = line(&f, f.elko_var, "I-189846", 1, 1.0).await;
    let e = orders::receive(&f.db, &f.a, id2, &Receive { lagernr: Some("05".into()), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("Kiste"), "{e}");
    crate::domain::fachraster::save(&f.db, &f.a, f.sorter2, &serde_json::from_value(serde_json::json!({"gesperrt": "6"})).unwrap()).await.unwrap();
    let e = orders::receive(&f.db, &f.a, id2, &Receive { kiste_id: Some(f.sorter2), lagernr: Some("06".into()), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("gesperrt"), "{e}");
    let row = crud::get(&f.db, "bestellen", id2).await.unwrap().unwrap();
    assert_eq!(row.float("lager_mengevpesum").unwrap_or(0.0), 0.0);
}
