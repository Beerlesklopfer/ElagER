// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Own receipts and contributions in kind on SQLite and – through
//! `invoice::tests::server_suite` – on PostgreSQL and MariaDB: the PDF is
//! rendered and stored with its SHA-256, required fields, the release books
//! to private deposits or the chosen payment, the attachments are locked
//! after the release, lines are proposed from stock movements, the project
//! result counts a contribution. Invented data.

use super::*;
use crate::domain::incoming::{self as inc, IncomingDoc, NewFile};
use crate::domain::projectresult::{self, Filter};
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

fn line(name: &str, menge: &str, preis: &str) -> LineIn {
    LineIn { bezeichnung: name.into(), menge: d(menge), einzelpreis: d(preis), ..Default::default() }
}

/// Asserts that direct SQL is refused (by a lock trigger: `what` in the message).
async fn refused(db: &Db, sql: &str, what: &str) {
    let e = db.execute_raw(sql).await.expect_err(&format!("must be refused: {sql}"));
    let msg = format!("{e:#}");
    assert!(msg.contains(what), "{sql}: unexpected error {msg}");
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

fn is_pdf_with_sha(doc: &IncomingDoc, bytes: &[u8]) {
    assert!(bytes.starts_with(b"%PDF"), "a PDF");
    assert_eq!(doc.datei_sha256.as_deref(), Some(inc::sha256(bytes).as_str()));
    assert_eq!(doc.datei_typ.as_deref(), Some("application/pdf"));
}

/// Project `p` and the owner's address `p` (both new on the database).
pub(crate) async fn suite(db: &Db, store: &Store, p: i64) {
    let a = actor();
    db.execute_raw(&format!("INSERT INTO projekt (ID, Bezeichnung) VALUES ({p}, 'Grundaufbau Bewässerung')")).await.unwrap();
    db.execute_raw(&format!("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort) VALUES ({p}, 'Inhaber Mustermann', 'Beispielweg 1', '12345', 'Musterstadt')")).await.unwrap();

    // own receipt: required fields
    let ok = Input {
        belegdatum: Some(date("2025-03-12")),
        name: Some("Wochenmarkt-Stand".into()),
        positionen: vec![line("Schlauchschellen", "4", "1.25"), line("Kabelbinder", "1", "2.50")],
        grund: Some("Barkauf ohne Quittung".into()),
        buchungsfall: Some("wareneingang".into()),
        zahlungsart: Some("kasse".into()),
        projekt_id: Some(p),
        ..Default::default()
    };
    for (bad, what) in [
        (Input { grund: None, ..ok.clone() }, "Grund"),
        (Input { positionen: vec![], ..ok.clone() }, "Position"),
        (Input { positionen: vec![line("X", "0", "1")], ..ok.clone() }, "Menge"),
        (Input { name: None, ..ok.clone() }, "Verkäufer"),
        (Input { belegdatum: None, ..ok.clone() }, "Datum"),
        (Input { belegdatum: Some(crate::domain::today() + chrono::Days::new(2)), ..ok.clone() }, "Zukunft"),
        (Input { brutto: Some(d("7.00")), ..ok.clone() }, "passt nicht"),
        (Input { buchungsfall: None, ..ok.clone() }, "Buchungsfall"),
    ] {
        let e = create(db, store, &a, KIND_OWN, &bad, vec![]).await.unwrap_err();
        assert!(e.to_string().contains(what), "{what}: {e}");
    }
    assert!(create(db, store, &a, "quittung", &ok, vec![]).await.unwrap_err().to_string().contains("unbekannt"));

    // created: PDF stored with its SHA, status neu, nothing booked
    let own = create(db, store, &a, KIND_OWN, &Input { brutto: Some(d("7.50")), ..ok.clone() }, vec![]).await.unwrap();
    assert_eq!((own.status.as_str(), own.art.as_deref(), own.brutto, own.buchungen.len()), (inc::NEW, Some(KIND_OWN), Some(d("7.50")), 0));
    assert_eq!((own.zahlungsart.as_deref(), own.bezahlt_am, own.projekt_id), (Some("kasse"), Some(date("2025-03-12")), Some(p)));
    assert_eq!(own.positionen.as_ref().and_then(|v| v.as_array()).map(Vec::len), Some(2));
    assert!(own.bemerkung.as_deref().is_some_and(|b| b.contains("Barkauf ohne Quittung")));
    let (_, _, pdf) = inc::file(db, own.id).await.unwrap();
    is_pdf_with_sha(&own, &pdf);
    assert!(own.warnungen.iter().any(|w| w.contains("nur in Ausnahmefällen")), "{:?}", own.warnungen);
    // what the PDF shows is fixed; what it does not show (text, due date) is not
    for change in [
        json!({ "brutto": "8.00" }),
        json!({ "belegdatum": "2025-03-11" }),
        json!({ "buchungsfall": "porto" }),
        json!({ "projekt_id": null }),
        json!({ "zahlungsart": "bank" }),
        json!({ "zahlungsart": null }),
        json!({ "bezahlt_am": "2025-03-13" }),
        json!({ "bemerkung": "anderer Grund" }),
        json!({ "lieferant_name": "Anderer Stand" }),
    ] {
        let e = inc::update(db, &a, own.id, change.as_object().unwrap()).await.unwrap_err();
        assert!(e.to_string().contains("nicht änderbar") && e.to_string().contains("neu erstellen"), "{change}: {e}");
    }
    inc::update(db, &a, own.id, json!({ "text": "Schellen vom Markt", "faellig": "2025-03-20" }).as_object().unwrap()).await.unwrap();
    // the form sends everything again: unchanged values pass
    let same = inc::get(db, own.id).await.unwrap();
    inc::update(db, &a, own.id, json!({ "brutto": "7.50", "belegdatum": "2025-03-12", "buchungsfall": "wareneingang", "projekt_id": p, "zahlungsart": "kasse", "bezahlt_am": "2025-03-12", "bemerkung": same.bemerkung }).as_object().unwrap()).await.unwrap();
    // no name: released only with an address – one whose name is the name in the PDF
    let plan = inc::release_plan(db, own.id).await;
    assert!(plan.is_err(), "free name: no creditor");
    let e = inc::update(db, &a, own.id, json!({ "adr_id": p }).as_object().unwrap()).await.unwrap_err();
    assert!(e.to_string().contains("passt nicht zum Namen im PDF") && e.to_string().contains("verwerfen"), "{e}");
    db.execute_raw(&format!("INSERT INTO adr (ID, Bezeichnung, Ort) VALUES ({}, 'wochenmarkt-stand', 'Musterstadt')", p + 1)).await.unwrap();
    let got = inc::update(db, &a, own.id, json!({ "adr_id": p + 1 }).as_object().unwrap()).await.unwrap();
    assert_eq!((got.adr_id, got.lieferant_name.as_deref()), (Some(p + 1), Some("Wochenmarkt-Stand")), "the name of the PDF stays");
    let e = inc::update(db, &a, own.id, json!({ "adr_id": p }).as_object().unwrap()).await.unwrap_err();
    assert!(e.to_string().contains("nicht änderbar"), "{e}");
    let plan = inc::release_plan(db, own.id).await.unwrap();
    assert!(plan.warnungen.iter().any(|w| w.contains("nur in Ausnahmefällen")));
    inc::release(db, &a, own.id).await.unwrap();
    let own = inc::get(db, own.id).await.unwrap();
    assert_eq!((own.status.as_str(), own.bezahlt, own.saldo), (inc::RELEASED, Some(d("7.50")), Some(d("0.00"))));

    // contribution: two private receipts as attachments, always private deposits
    let files = vec![
        NewFile { name: "kassenbon-baumarkt.pdf".into(), bytes: b"%PDF-1.4 bon".to_vec() },
        NewFile { name: "online.jpg".into(), bytes: vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3] },
    ];
    let dep_in = Input {
        belegdatum: Some(date("2025-03-15")),
        adr_id: Some(p),
        projekt_id: Some(p),
        positionen: vec![
            LineIn { verkaeufer: Some("Baumarkt".into()), kaufdatum: Some(date("2025-03-01")), ..line("Magnetventil 24 V", "2", "18.90") },
            LineIn { verkaeufer: Some("Versandhandel".into()), kaufdatum: Some(date("2025-03-02")), ..line("Tropfschlauch 25 m", "1", "29.99") },
        ],
        ..Default::default()
    };
    let e = create(db, store, &a, KIND_DEPOSIT, &Input { adr_id: None, ..dep_in.clone() }, vec![]).await.unwrap_err();
    assert!(e.to_string().contains("Inhabers"), "{e}");
    let e = create(db, store, &a, KIND_OWN, &Input { grund: Some("x".repeat(501)), ..ok.clone() }, vec![]).await.unwrap_err();
    assert!(e.to_string().contains("zu lang"), "{e}");
    let e = create(db, store, &a, KIND_OWN, &Input { name: Some("n".repeat(151)), ..ok.clone() }, vec![]).await.unwrap_err();
    assert!(e.to_string().contains("zu lang"), "{e}");
    let e = create(db, store, &a, KIND_DEPOSIT, &Input { zahlungsart: Some("bank".into()), ..dep_in.clone() }, vec![]).await.unwrap_err();
    assert!(e.to_string().contains("Privateinlagen"), "{e}");
    let e = create(db, store, &a, KIND_DEPOSIT, &Input { positionen: vec![line("Ohne Wert", "1", "0")], ..dep_in.clone() }, vec![]).await.unwrap_err();
    assert!(e.to_string().contains("Wert"), "{e}");
    let dep = create(db, store, &a, KIND_DEPOSIT, &dep_in, files).await.unwrap();
    assert_eq!((dep.art.as_deref(), dep.zahlungsart.as_deref(), dep.buchungsfall.as_deref(), dep.brutto), (Some(KIND_DEPOSIT), Some(inc::PRIVATE), Some("wareneingang"), Some(d("67.79"))));
    assert_eq!(dep.anhaenge.len(), 2);
    assert_eq!((dep.anhaenge[0].nr, dep.anhaenge[0].datei_sha256.clone()), (1, inc::sha256(b"%PDF-1.4 bon")));
    let (name, typ, bytes) = inc::attachment(db, dep.id, 2).await.unwrap();
    assert_eq!((name.as_str(), typ.as_str(), bytes.len()), ("online.jpg", "image/jpeg", 7));
    let (_, _, pdf) = inc::file(db, dep.id).await.unwrap();
    is_pdf_with_sha(&dep, &pdf);
    // private payment can not be changed away
    let e = inc::update(db, &a, dep.id, json!({ "zahlungsart": "bank" }).as_object().unwrap()).await.unwrap_err();
    assert!(e.to_string().contains("zahlungsart"), "{e}");
    // attachments: added while neu, never changed or removed
    refused(db, &format!("UPDATE elager_eingangsbeleg_anhang SET Datei_Name = 'x' WHERE Eingangsbeleg_ID = {}", dep.id), "Anh").await;
    refused(db, &format!("DELETE FROM elager_eingangsbeleg_anhang WHERE Eingangsbeleg_ID = {}", dep.id), "Anh").await;
    // attachments added later (while neu): numbered on, SHA-256, umlaut names kept
    let nf = |name: &str, bytes: &[u8]| NewFile { name: name.into(), bytes: bytes.to_vec() };
    let got = add_attachments(db, &a, dep.id, vec![nf("Quittung Gärtnerei.pdf", b"%PDF-1.4 gaertnerei")]).await.unwrap();
    assert_eq!(got.anhaenge.len(), 3);
    assert_eq!((got.anhaenge[2].nr, got.anhaenge[2].datei_sha256.clone()), (3, inc::sha256(b"%PDF-1.4 gaertnerei")));
    let (name, typ, _) = inc::attachment(db, dep.id, 3).await.unwrap();
    assert_eq!((name.as_str(), typ.as_str()), ("Quittung Gärtnerei.pdf", "application/pdf"));
    // twice the same content (stored or in one upload), a fake PDF, nothing, empty
    let e = add_attachments(db, &a, dep.id, vec![nf("nochmal.pdf", b"%PDF-1.4 bon")]).await.unwrap_err();
    assert!(e.to_string().contains("schon am Beleg"), "{e}");
    let e = add_attachments(db, &a, dep.id, vec![nf("a.png", b"\x89PNG a"), nf("b.png", b"\x89PNG a")]).await.unwrap_err();
    assert!(e.to_string().contains("schon am Beleg"), "{e}");
    let e = add_attachments(db, &a, dep.id, vec![nf("falsch.pdf", b"<html>")]).await.unwrap_err();
    assert!(e.to_string().contains("keine PDF"), "{e}");
    assert!(add_attachments(db, &a, dep.id, vec![]).await.is_err());
    assert!(add_attachments(db, &a, dep.id, vec![nf("leer.jpg", b"")]).await.unwrap_err().to_string().contains("leer"));
    // at most 20 per document: 3 stored + 18 is one too many, 17 fit
    let many = |n: usize| (0..n).map(|i| nf(&format!("bon-{i}.jpg"), format!("\u{FF}bon {i}").as_bytes())).collect::<Vec<_>>();
    let e = add_attachments(db, &a, dep.id, many(18)).await.unwrap_err();
    assert!(e.to_string().contains("Höchstens 20"), "{e}");
    assert_eq!(add_attachments(db, &a, dep.id, many(17)).await.unwrap().anhaenge.len(), 20);
    assert!(add_attachments(db, &a, dep.id, vec![nf("x.jpg", b"x")]).await.unwrap_err().to_string().contains("Höchstens 20"));
    // only own receipts and contributions
    let e = add_attachments(db, &a, -1, vec![nf("x.jpg", b"x")]).await.unwrap_err();
    assert!(e.to_string().contains("nicht gefunden"), "{e}");
    let plan = inc::release_plan(db, dep.id).await.unwrap();
    assert_eq!((plan.gegen_buchungsfall.as_str(), plan.belegdatum), (inc::PRIVATE_DEPOSIT, date("2025-03-15")));
    inc::release(db, &a, dep.id).await.unwrap();
    let got = inc::get(db, dep.id).await.unwrap();
    assert_eq!((got.bezahlt, got.saldo, got.buchungen.len()), (Some(d("67.79")), Some(d("0.00")), 1));
    assert_eq!(got.buchungen[0].haben_konto, "1890", "SKR03 private deposits");
    // no further attachment after the release (bound blob: no literal works on all three databases)
    let mut tx = db.begin("test").await.unwrap();
    let e = tx
        .execute(
            "INSERT INTO elager_eingangsbeleg_anhang (Eingangsbeleg_ID, Nr, Datei, Datei_SHA256) VALUES (?, 21, ?, 'x')",
            &[Value::Int(dep.id), Value::Blob(vec![0])],
        )
        .await
        .err()
        .expect("attachment after the release");
    assert!(format!("{e:#}").contains("Anh"), "{e:#}");
    drop(tx);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_eingangsbeleg_anhang WHERE Eingangsbeleg_ID = {}", dep.id)).await, 20);
    // after the release: refused with a clear message (the released own receipt as well)
    let e = add_attachments(db, &a, dep.id, vec![nf("spaet.jpg", b"spaet")]).await.unwrap_err();
    assert!(e.to_string().contains("nur bei neuen Belegen"), "{e}");
    let e = add_attachments(db, &a, own.id, vec![nf("spaet.jpg", b"spaet")]).await.unwrap_err();
    assert!(e.to_string().contains("nur bei neuen Belegen"), "{e}");

    // both count for the project
    let r = projectresult::project(db, p, &Filter::default()).await.unwrap();
    assert_eq!((r.aufwand_nach_art.material, r.aufwand_bezahlt, r.aufwand_offen), (d("75.29"), d("75.29"), d("0.00")));
}

#[tokio::test]
async fn own_receipts_on_sqlite() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    suite(&db, &store, 40).await;
}

pub(crate) async fn server_suite(db: &Db, store: &Store) {
    suite(db, store, 240).await;
}

/// Lines from stock movements: receipts naming a contribution as a word (of
/// the project: its Projekt_ID first, else „Projekt <n>“ as a whole number),
/// withdrawals for the project without such a receipt of the same part;
/// movements in a contribution are marked and taken only once.
#[tokio::test]
async fn suggestions_from_stock_movements() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    for sql in [
        "INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (1, 1, 'Magnetventil'), (2, 1, 'Schlauch'), (3, 1, 'Tropfer')",
        "INSERT INTO projekt (ID, Bezeichnung) VALUES (40, 'Bewässerung')",
        "INSERT INTO bauteilbewegung (ID, Bauteil_ID, BauteilVariante_ID, PMMenge, Menge, Datum, Grund, Projekt_ID) VALUES \
         (1, 1, 1, 2, 2, '2025-03-01 10:00:00', 'Wareneingang privat (Einlage), Projekt 40', NULL), \
         (2, 2, 2, 1, 1, '2025-03-02 10:00:00', 'Einlage', 41), \
         (3, 2, 2, 5, 6, '2025-03-03 10:00:00', 'Wareneingang', NULL), \
         (4, 1, 1, -1, 1, '2025-03-04 10:00:00', 'Entnahme', 40), \
         (5, 2, 2, -2, 4, '2025-03-05 10:00:00', 'Entnahme', 41), \
         (6, 3, 3, 1, 1, '2025-03-06 10:00:00', 'Einlage Projekt 4', NULL), \
         (7, 3, 3, 3, 4, '2025-03-07 10:00:00', 'Einlagerung Projekt 40', NULL), \
         (8, 3, 3, -1, 3, '2025-03-08 10:00:00', 'Entnahme', 40), \
         (9, 1, 1, 1, 2, '2025-03-09 10:00:00', 'Sacheinlage Projekt 40', 41)",
    ] {
        db.execute_raw(sql).await.unwrap();
    }
    let ids = |v: &[Suggestion]| v.iter().map(|s| s.bewegung_id).collect::<Vec<_>>();
    assert_eq!(ids(&suggestions(&db, None).await.unwrap()), vec![9, 6, 2, 1], "receipts naming a contribution, not Einlagerung");
    let p40 = suggestions(&db, Some(40)).await.unwrap();
    assert_eq!(p40.iter().map(|s| (s.bewegung_id, s.art)).collect::<Vec<_>>(), vec![(8, "abgang"), (1, "zugang")], "4 is the withdrawal of 1; 9 belongs to 41");
    assert_eq!((p40[1].bezeichnung.as_str(), p40[1].menge, p40[1].epreis, p40[1].datum.as_deref()), ("Magnetventil", d("2"), None, Some("2025-03-01")));
    assert_eq!(p40[0].menge, d("1"), "withdrawals as positive quantity");
    assert_eq!(ids(&suggestions(&db, Some(4)).await.unwrap()), vec![6], "Projekt 4 is not 40");
    assert_eq!(ids(&suggestions(&db, Some(41)).await.unwrap()), vec![9, 2], "the movement's project before the text");

    // taken into a contribution: marked, and not twice
    let input = Input {
        belegdatum: Some(date("2025-03-15")),
        adr_id: Some(1),
        projekt_id: Some(40),
        positionen: vec![LineIn { bewegung_id: Some(1), ..line("Magnetventil", "2", "18.90") }],
        ..Default::default()
    };
    let doc = create(&db, &store, &actor(), KIND_DEPOSIT, &input, vec![]).await.unwrap();
    assert_eq!(doc.positionen.unwrap()[0]["bewegung_id"], 1);
    let p40 = suggestions(&db, Some(40)).await.unwrap();
    assert_eq!(p40[1].eingelegt.as_deref(), Some(doc.belegnr.as_str()));
    assert!(p40[0].eingelegt.is_none());
    let e = create(&db, &store, &actor(), KIND_DEPOSIT, &input, vec![]).await.unwrap_err();
    assert!(e.to_string().contains("schon im Einlagebeleg"), "{e}");
    // discarded: free again
    crate::domain::incoming::discard(&db, &actor(), doc.id).await.unwrap();
    assert!(suggestions(&db, Some(40)).await.unwrap()[1].eingelegt.is_none());
}

#[test]
fn words_and_projects() {
    assert!(names_deposit("Wareneingang privat (Einlage), Projekt 40"));
    assert!(names_deposit("Privateinlage"));
    assert!(!names_deposit("Einlagerung"));
    assert!(!names_deposit("einlagern ins Regal"));
    assert!(names_project("Projekt 40", 40) && names_project("Projekt40, Einlage", 40));
    assert!(!names_project("Projekt 4", 40) && !names_project("Projekt 400", 40) && !names_project("Unterprojekt 40", 40));
}
