// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Order confirmations on SQLite: matching, proposals, apply in one
//! transaction. PostgreSQL/MariaDB: [`server_suite`], run by
//! `invoice_tests::server_suite`. Order lines invented around the real
//! Sichtboxen confirmation (`orderconf_parse_tests::SICHTBOXEN`).

use super::*;
use crate::db::test_db;
use crate::domain::orderconf_parse::tests::{SICHTBOXEN, SICHTBOXEN_SUBJECT};

fn actor() -> Actor {
    Actor::new("test")
}

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Supplier 20 (Sichtboxen, web site sichtboxen.com), supplier 21, and order lines:
/// 101 Quer-Trennstege 10 packs offen, 102 Ersatzschublade 10 packs bestellt,
/// 103 Kleinteilmagazin 1 offen (old price), 104 Sichtbox rot bestellt (not in the AB),
/// 105 at supplier 21. Prices net per pack.
pub(crate) async fn seed(db: &Db, sqlite: bool) {
    let mut sql = vec![
        "INSERT INTO adr (ID, Bezeichnung, EMail, Kunde) VALUES (21, 'Anderer Händler', 'shop@example.net', 0)".to_string(),
        "INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (50, 1, 'Sortimentskasten Zubehör')".to_string(),
        "INSERT INTO bauteilvariante (ID, Bauteil_ID, Bezeichnung, ArtikelNr) VALUES (50, 50, 'Trennsteg', NULL)".to_string(),
    ];
    sql.insert(
        0,
        match sqlite {
            true => "INSERT INTO adr (ID, Bezeichnung, EMail, Internet, Lieferant, Kunde) VALUES (20, 'Sichtboxen', 'info@sichtboxen.com', 'https://www.sichtboxen.com/', 1, 0)".to_string(),
            // the server tables of the purchase order suite have no Internet/Lieferant
            false => "INSERT INTO adr (ID, Bezeichnung, EMail, Kunde) VALUES (20, 'Sichtboxen', 'info@sichtboxen.com', 0)".to_string(),
        },
    );
    let line = |id: i64, bez: &str, menge: &str, st: i64, adr: i64, nr: &str, ep: &str| {
        format!(
            "INSERT INTO bestellen (ID, Bauteil_ID, BauteilVariante_ID, Bezeichnung, Menge, Status, Archiv, UseLief12, Lief1_Adr_ID, Lief1_BestellNr, Lief1_MengeVPE, Lief1_EPreis, Lief1_GPreis) \
             VALUES ({id}, 50, 50, '{bez}', {menge}, {st}, 0, 1, {adr}, '{nr}', 1, {ep}, {ep} * {menge})"
        )
    };
    sql.push(line(101, "Quer Trennstege E3 (10 St.)", "10", 0, 20, "455533", "2.0168"));
    sql.push(line(102, "Ersatzschublade E3", "10", 1, 20, "455610", "0.2101"));
    sql.push(line(103, "Kleinteilmagazin PRO 53/100", "1", 0, 20, "464660", "30.00"));
    sql.push(line(104, "Sichtbox E2 rot", "2", 1, 20, "464570", "2.50"));
    sql.push(line(105, "Kleinteilmagazin PRO 53/100", "1", 0, 21, "464660", "30.00"));
    for s in sql {
        db.execute_raw(&s).await.unwrap_or_else(|e| panic!("{s}: {e}"));
    }
}

/// The Sichtboxen AB as the fetch would store it.
pub(crate) fn capture(mid: &str) -> Capture {
    let known = vec!["455533".to_string(), "455610".to_string(), "464660".to_string(), "464570".to_string()];
    Capture {
        message_id: mid.into(),
        konto_id: Some(1),
        konto: "rechnung".into(),
        ordner: "INBOX".into(),
        uid: 7,
        uidvalidity: 100,
        betreff: Some(SICHTBOXEN_SUBJECT.into()),
        von: Some("Sichtboxen <noreply@sichtboxen.com>".into()),
        mail_datum: None,
        lieferant: Sender { adr_id: 20, name: "Sichtboxen".into(), erkannt: "webseite".into() },
        bestellung_id: None,
        parsed: crate::domain::orderconf_parse::parse(Some(SICHTBOXEN_SUBJECT), SICHTBOXEN, &known),
        quelle: "text".into(),
        text: SICHTBOXEN.into(),
        anhaenge: vec![("auftragsbestatigung_54321.pdf".into(), "application/pdf".into(), b"%PDF-1.4 test".to_vec())],
        anhang_namen: vec!["auftragsbestatigung_54321.pdf".into()],
    }
}

fn keys_of(v: &View) -> Vec<String> {
    v.aenderungen.iter().map(|c| c.key.clone()).collect()
}

async fn line(db: &Db, id: i64) -> Row {
    db.query_one("SELECT * FROM bestellen WHERE ID = ?", &[Value::Int(id)]).await.unwrap().unwrap()
}

// ---------------------------------------------------------------------------
// pure
// ---------------------------------------------------------------------------

fn keys(id: i64, name: &str, emails: &[&str], web: Option<&str>, lieferant: bool) -> AdrKeys {
    AdrKeys { adr_id: id, name: name.into(), lieferant, emails: emails.iter().map(|e| e.to_string()).collect(), web: web.map(str::to_string) }
}

#[test]
fn sender_to_supplier() {
    let list = vec![
        keys(20, "Sichtboxen", &["info@sichtboxen.com"], Some("sichtboxen.com"), true),
        keys(21, "Händler", &["verkauf@haendler.de"], None, true),
        keys(22, "Kunde mit Gmail", &["kunde@gmail.com"], None, false),
        keys(23, "Zwei A", &["a@zwei.de"], None, true),
        keys(24, "Zwei B", &["b@zwei.de"], None, true),
    ];
    let none = HashSet::new();
    assert_eq!(email_of("Sichtboxen <NoReply@Sichtboxen.com>").as_deref(), Some("noreply@sichtboxen.com"));
    assert_eq!(host_of("https://www.sichtboxen.com/shop?x=1").as_deref(), Some("sichtboxen.com"));
    // domain of the stored address
    let s = match_sender("noreply@sichtboxen.com", &list, &none).unwrap().unwrap();
    assert_eq!((s.adr_id, s.erkannt.as_str()), (20, "domain"));
    // exact address
    assert_eq!(match_sender("verkauf@haendler.de", &list, &none).unwrap().unwrap().erkannt, "absender");
    // a subdomain of the web site
    let web_only = vec![keys(30, "Shop", &[], Some("shop.example"), true)];
    assert_eq!(match_sender("ab@mail.shop.example", &web_only, &none).unwrap().unwrap().erkannt, "webseite");
    // free mail: only the exact address
    assert_eq!(match_sender("jemand@gmail.com", &list, &none).unwrap(), None);
    assert_eq!(match_sender("kunde@gmail.com", &list, &none).unwrap().unwrap().adr_id, 22);
    // unknown and ambiguous
    assert_eq!(match_sender("x@unbekannt.org", &list, &none).unwrap(), None);
    assert!(match_sender("c@zwei.de", &list, &none).unwrap_err().contains("2 Adressen"));
    // the one with open lines wins
    let open: HashSet<i64> = [24].into_iter().collect();
    assert_eq!(match_sender("c@zwei.de", &list, &open).unwrap().unwrap().adr_id, 24);
    // by domain or web site only a supplier (marked, or with open order lines)
    let customer = vec![keys(40, "Kunde GmbH", &["einkauf@kunde.de"], Some("kunde.de"), false)];
    assert_eq!(match_sender("info@kunde.de", &customer, &none).unwrap(), None);
    assert_eq!(match_sender("info@kunde.de", &customer, &[40].into_iter().collect()).unwrap().unwrap().adr_id, 40);
    assert_eq!(match_sender("einkauf@kunde.de", &customer, &none).unwrap().unwrap().erkannt, "absender", "the exact address counts always");
    // marketplaces and platforms: only the exact address
    let platforms = vec![
        keys(50, "Amazon-Händler", &["shop@marketplace.amazon.de"], Some("amazon.de"), true),
        keys(51, "Ebay-Händler", &["x@ebay.de"], None, true),
        keys(52, "PayPal", &["service@paypal.de"], Some("paypal.de"), true),
    ];
    assert_eq!(match_sender("auto-confirm@amazon.de", &platforms, &none).unwrap(), None);
    assert_eq!(match_sender("other@marketplace.amazon.de", &platforms, &none).unwrap(), None);
    assert_eq!(match_sender("y@members.ebay.de", &platforms, &none).unwrap(), None);
    assert_eq!(match_sender("noreply@paypal.de", &platforms, &none).unwrap(), None);
    assert_eq!(match_sender("shop@marketplace.amazon.de", &platforms, &none).unwrap().unwrap().adr_id, 50);
    // more free mail domains
    let free = vec![keys(60, "Bastler", &["a@mail.de"], None, true)];
    assert_eq!(match_sender("b@mail.de", &free, &none).unwrap(), None);
}

fn ol(id: i64, bez: &str, nr: Option<&str>, menge: f64, vpe: f64, ep: Option<f64>, status: i64) -> OrderLine {
    OrderLine {
        id,
        bezeichnung: bez.into(),
        bestellnr: nr.map(str::to_string),
        auftrag: None,
        menge,
        vpe,
        stueck: menge * vpe,
        epreis: ep,
        rabatt: None,
        status,
        eingelagert: 0.0,
        projekt_id: None,
        match_text: bez.into(),
        slot: "lief1_",
    }
}

fn pos(nr: i64, art: Option<&str>, bez: &str, menge: &str, ep: &str) -> Pos {
    Pos { nr, artikel_nr: art.map(str::to_string), bezeichnung: Some(bez.into()), menge: Some(d(menge)), einzelpreis: Some(d(ep)), ..Default::default() }
}

#[test]
fn assignment_by_number_then_description() {
    let lines = vec![ol(1, "Quer Trennstege E3", Some("455533"), 10.0, 1.0, None, 0), ol(2, "Widerstand 10k 0603", Some("RC-10K"), 100.0, 1.0, None, 0), ol(3, "Kondensator 100n 0805", None, 50.0, 1.0, None, 0)];
    let p = vec![pos(1, Some("455533"), "10St. Quer Trennstege", "12", "1"), pos(2, None, "Kondensator 100nF 0805 X7R", "50", "0.1"), pos(3, Some("999"), "Etwas ganz anderes", "1", "1")];
    let a = assign(&p, &lines, &HashSet::new());
    assert_eq!((a[0].bestellen_id, a[0].zuordnung.as_deref()), (Some(1), Some("artikelnr")));
    assert_eq!((a[1].bestellen_id, a[1].zuordnung.as_deref()), (Some(3), Some("bezeichnung")), "{:?}", a[1]);
    assert!(a[1].aehnlichkeit.unwrap() >= MIN_SIMILARITY);
    assert_eq!(a[2].bestellen_id, None);
    // by hand wins, and its line is not taken twice
    let mut p2 = p.clone();
    p2[1].bestellen_id = Some(1);
    p2[1].zuordnung = Some(BY_HAND.into());
    let a = assign(&p2, &lines, &HashSet::new());
    assert_eq!(a[1].bestellen_id, Some(1));
    assert_eq!(a[0].bestellen_id, None, "line 1 is taken by hand");
    // two open lines with the same number: the one of our purchase order, else the same quantity, else none
    let twins = vec![ol(1, "A", Some("X1"), 5.0, 1.0, None, 0), ol(2, "A", Some("X1"), 12.0, 1.0, None, 0)];
    let p3 = vec![pos(1, Some("X-1"), "A", "12", "1")];
    assert_eq!(assign(&p3, &twins, &HashSet::new())[0].bestellen_id, Some(2));
    assert_eq!(assign(&p3, &twins, &[1].into_iter().collect())[0].bestellen_id, Some(1));
    let p4 = vec![pos(1, Some("X1"), "A", "7", "1")];
    let a = assign(&p4, &twins, &HashSet::new());
    assert_eq!(a[0].bestellen_id, None);
    assert!(a[0].hinweis.as_deref().unwrap().contains("2 offene Positionen"));
}

/// 10 → 12 packs with 10 pieces each: the quantity shows both; equal pieces are no difference.
#[test]
fn quantity_difference_packs_and_pieces() {
    let b = Basis { auftrag: Some("54321".into()), netto: false, ust_satz: Some(d("19")) };
    let l = ol(7, "Trennstege", Some("455533"), 10.0, 10.0, Some(2.0168), 0);
    let (c, notes) = changes_for(&b, &pos(1, Some("455533"), "x", "12", "2.40"), &l);
    let keys: Vec<&str> = c.iter().map(|c| c.key.as_str()).collect();
    assert_eq!(keys, vec!["auftrag:7", "status:7", "menge:7"], "{c:#?}");
    let m = &c[2];
    assert_eq!((m.alt.as_f64(), m.neu.as_f64()), (Some(10.0), Some(12.0)));
    assert_eq!(m.text, "Menge: 10 (100 St.) → 12 VPE (120 St.)");
    assert!(notes.is_empty(), "{notes:?}");
    // the AB counts the ordered pieces: confirmed, price per piece compared per pack
    let (c, notes) = changes_for(&b, &pos(1, None, "x", "100", "0.24"), &l);
    assert!(!c.iter().any(|c| c.art == "menge" || c.art == "preis"), "{c:#?}");
    assert!(notes[0].contains("zählt Stück"), "{notes:?}");
    assert!(c.iter().all(|c| c.vorgewaehlt));
    // a multiple of the pack: packs or pieces? both offered, nothing of quantity and price ticked
    let (c, notes) = changes_for(&b, &pos(1, None, "x", "120", "0.24"), &l);
    let m: Vec<(&str, Option<f64>, bool)> = c.iter().filter(|c| c.art.starts_with("menge")).map(|c| (c.key.as_str(), c.neu.as_f64(), c.vorgewaehlt)).collect();
    assert_eq!(m, vec![("menge:7", Some(120.0), false), ("menge_stueck:7", Some(12.0), false)], "{c:#?}");
    assert!(c.iter().filter(|c| c.art == "preis").all(|c| !c.vorgewaehlt), "{c:#?}");
    assert!(c.iter().filter(|c| c.art == "auftrag" || c.art == "status").all(|c| c.vorgewaehlt));
    assert!(notes.iter().any(|n| n.contains("VPE oder Stück")), "{notes:?}");
    // price: gross 3,99 = net 3,3529 against 3,00
    let l3 = ol(8, "Sichtbox", Some("464660"), 4.0, 1.0, Some(3.0), 1);
    let (c, _) = changes_for(&Basis { auftrag: None, ..b.clone() }, &pos(1, None, "x", "4", "3.99"), &l3);
    assert_eq!(c.len(), 1);
    assert_eq!((c[0].art.as_str(), c[0].neu.as_f64()), ("preis", Some(3.3529)));
    // the same price within rounding: no change; net AB: compared as is
    let (c, _) = changes_for(&b, &pos(1, None, "x", "10", "2.40"), &ol(9, "x", None, 10.0, 1.0, Some(2.0168), 1));
    assert!(!c.iter().any(|c| c.art == "preis"), "{c:#?}");
    let (c, _) = changes_for(&Basis { netto: true, ..b.clone() }, &pos(1, None, "x", "10", "2.40"), &ol(9, "x", None, 10.0, 1.0, Some(2.0168), 1));
    assert!(c.iter().any(|c| c.art == "preis"));
    // no VAT rate: gross is not compared
    let (c, notes) = changes_for(&Basis { ust_satz: None, ..b }, &pos(1, None, "x", "10", "9.99"), &ol(9, "x", None, 10.0, 1.0, Some(2.0), 1));
    assert!(!c.iter().any(|c| c.art == "preis"));
    assert!(notes.iter().any(|n| n.contains("Umsatzsteuersatz")));
}

#[test]
fn german_numbers() {
    assert_eq!(de(1234.5, 2), "1.234,5");
    assert_eq!(de(12.0, 4), "12");
    assert_eq!(de(3.35294, 4), "3,3529");
}

// ---------------------------------------------------------------------------
// SQLite
// ---------------------------------------------------------------------------

async fn setup() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    seed(&db, true).await;
    (dir, db)
}

/// Store, show, apply the ticked changes in one transaction, never twice.
pub(crate) async fn store_and_apply(db: &Db) {
    let id = store(db, &actor(), &capture("<ab-54321@sichtboxen.com>")).await.unwrap().expect("stored");
    // the same Message-ID again (with or without brackets): not stored twice
    assert_eq!(store(db, &actor(), &capture("ab-54321@sichtboxen.com")).await.unwrap(), None);
    let v = get(db, id).await.unwrap();
    assert_eq!(v.head.status, NEW);
    assert_eq!(v.head.auftrag.as_deref(), Some("54321"));
    assert_eq!(v.head.kunden_nr.as_deref(), Some("12345"));
    assert_eq!((v.head.versand, v.head.summe), (Some(d("9.79")), Some(d("83.09"))));
    assert_eq!(v.head.zahlungsart.as_deref(), Some("PayPal"));
    assert_eq!(v.head.anhaenge.len(), 1);
    assert_eq!(v.ust_satz, Some(d("19")));
    let by: Vec<Option<i64>> = v.positionen.iter().map(|p| p.assigned.bestellen_id).collect();
    assert_eq!(by, vec![Some(101), Some(102), Some(103)], "{:#?}", v.positionen);
    // 101: offen, 10 → 12; 102: bestellt, same quantity and price; 103: offen, new price
    let mut k = keys_of(&v);
    k.sort();
    assert_eq!(k, vec!["auftrag:101", "auftrag:102", "auftrag:103", "menge:101", "preis:103", "status:101", "status:103"], "{:#?}", v.aenderungen);
    let menge = v.aenderungen.iter().find(|c| c.key == "menge:101").unwrap();
    assert_eq!((menge.alt.as_f64(), menge.neu.as_f64()), (Some(10.0), Some(12.0)));
    // ordered, not confirmed: 104 (bestellt, no order number yet)
    assert_eq!(v.nicht_bestaetigt.iter().map(|l| l.id).collect::<Vec<_>>(), vec![104]);
    assert_eq!(v.nicht_bestellt, 0);
    // the list
    let l = list(db, Some(NEW), None).await.unwrap();
    assert_eq!((l.len(), l[0].positionen, l[0].aenderungen), (1, 3, 7));
    let (name, typ, bytes) = attachment(db, id, 1).await.unwrap();
    assert_eq!((name.as_str(), typ.as_str(), bytes.as_slice()), ("auftragsbestatigung_54321.pdf", "application/pdf", b"%PDF-1.4 test".as_slice()));
    // an unknown key: nothing happens
    let e = apply(db, &actor(), id, &["menge:999".into()]).await.unwrap_err();
    assert!(e.to_string().contains("nicht (mehr) vorgeschlagen"), "{e}");
    assert_eq!(line(db, 101).await.float("menge"), Some(10.0));
    // apply: quantity and order number of 101, status of 101, price of 103 – not the order number of 102
    let picked: Vec<String> = ["menge:101", "auftrag:101", "status:101", "preis:103", "auftrag:103"].iter().map(|s| s.to_string()).collect();
    let r = apply(db, &actor(), id, &picked).await.unwrap();
    assert_eq!((r.angewendet.len(), r.zugeordnet), (5, 3));
    let l101 = line(db, 101).await;
    assert_eq!((l101.float("menge"), l101.int("status"), l101.text("auftrag").as_deref()), (Some(12.0), Some(1), Some("54321")));
    assert!((l101.float("lief1_gpreis").unwrap() - 2.0168 * 12.0).abs() < 1e-9);
    assert_eq!(l101.text("sdatum").as_deref().map(|s| &s[..10]), Some(today().format("%Y-%m-%d").to_string().as_str()));
    let l103 = line(db, 103).await;
    assert_eq!((l103.float("lief1_epreis"), l103.int("status"), l103.text("auftrag").as_deref()), (Some(35.2941), Some(0), Some("54321")));
    assert!((l103.float("lief1_gpreis").unwrap() - 35.2941).abs() < 1e-9);
    assert_eq!(line(db, 102).await.text("auftrag"), None);
    let v = get(db, id).await.unwrap();
    assert_eq!(v.head.status, APPLIED);
    assert_eq!(v.head.erledigt_von.as_deref(), Some("test"));
    assert!(v.head.ergebnis.as_deref().unwrap().contains("Menge: 10 → 12 VPE"), "{:?}", v.head.ergebnis);
    assert!(v.aenderungen.is_empty());
    assert_eq!(v.positionen.iter().map(|p| p.assigned.bestellen_id).collect::<Vec<_>>(), vec![Some(101), Some(102), Some(103)]);
    // never twice
    assert!(apply(db, &actor(), id, &[]).await.unwrap_err().to_string().contains("schon uebernommen"));
    assert!(set_status(db, &actor(), id, IGNORED, None).await.is_err());
}

#[tokio::test]
async fn sqlite_store_and_apply() {
    let (_dir, db) = setup().await;
    store_and_apply(&db).await;
}

/// A failure on one line rolls back the whole apply (lines and AB).
#[tokio::test]
async fn apply_is_one_transaction() {
    let (_dir, db) = setup().await;
    let id = store(&db, &actor(), &capture("<tx@sichtboxen.com>")).await.unwrap().unwrap();
    db.execute_raw("CREATE TRIGGER test_no_103 BEFORE UPDATE ON bestellen WHEN NEW.ID = 103 BEGIN SELECT RAISE(ABORT, 'Zeile 103 gesperrt'); END").await.unwrap();
    let picked: Vec<String> = ["menge:101", "status:101", "preis:103"].iter().map(|s| s.to_string()).collect();
    let e = apply(&db, &actor(), id, &picked).await.unwrap_err();
    assert!(format!("{e:#}").contains("Zeile 103 gesperrt"), "{e:#}");
    let l101 = line(&db, 101).await;
    assert_eq!((l101.float("menge"), l101.int("status")), (Some(10.0), Some(0)), "rolled back");
    let v = get(&db, id).await.unwrap();
    assert_eq!(v.head.status, NEW);
    assert!(v.positionen.iter().all(|p| p.pos.bestellen_id.is_none()), "assignment not stored");
}

/// Reject, ignore, reopen; assign by hand.
#[tokio::test]
async fn reject_ignore_and_assign() {
    let (_dir, db) = setup().await;
    let id = store(&db, &actor(), &capture("<r@sichtboxen.com>")).await.unwrap().unwrap();
    // by hand: position 3 to line 104 (another open line of the supplier)
    let v = assign_by_hand(&db, &actor(), id, 3, Some(104)).await.unwrap();
    assert_eq!((v.positionen[2].assigned.bestellen_id, v.positionen[2].assigned.zuordnung.as_deref()), (Some(104), Some(BY_HAND)));
    assert!(v.nicht_bestaetigt.is_empty(), "104 is confirmed now");
    // a line of another supplier is refused
    assert!(assign_by_hand(&db, &actor(), id, 3, Some(105)).await.is_err());
    // back to automatic
    let v = assign_by_hand(&db, &actor(), id, 3, None).await.unwrap();
    assert_eq!(v.positionen[2].assigned.bestellen_id, Some(103));
    let h = set_status(&db, &actor(), id, REJECTED, Some("falscher Kunde")).await.unwrap();
    assert_eq!((h.status.as_str(), h.ergebnis.as_deref()), (REJECTED, Some("falscher Kunde")));
    assert!(apply(&db, &actor(), id, &[]).await.is_err());
    assert!(set_status(&db, &actor(), id, IGNORED, None).await.is_err(), "only from neu");
    assert_eq!(set_status(&db, &actor(), id, NEW, None).await.unwrap().status, NEW);
    assert_eq!(set_status(&db, &actor(), id, IGNORED, None).await.unwrap().status, IGNORED);
    assert!(set_status(&db, &actor(), id, "uebernommen", None).await.is_err());
    assert_eq!(list(&db, Some(IGNORED), None).await.unwrap().len(), 1);
    assert!(list(&db, Some("x"), None).await.is_err());
    // nothing changed on the lines
    assert_eq!(line(&db, 101).await.float("menge"), Some(10.0));
}

// ---------------------------------------------------------------------------
// PostgreSQL and MariaDB (called by invoice_tests::server_suite after the
// purchase order suite, whose bestellen/bauteil tables it uses)
// ---------------------------------------------------------------------------

pub(crate) async fn server_suite(db: &Db) {
    for s in ["DELETE FROM bestellen WHERE ID >= 100", "DELETE FROM adr WHERE ID IN (20, 21)", "DELETE FROM bauteil WHERE ID = 50", "DELETE FROM bauteilvariante WHERE ID = 50"] {
        db.execute_raw(s).await.unwrap();
    }
    seed(db, false).await;
    db.reload_schema().await.unwrap();
    store_and_apply(db).await;
}
