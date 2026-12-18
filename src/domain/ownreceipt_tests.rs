// SPDX-FileCopyrightText: 2026 ElageR contributors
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
    // what the PDF shows is fixed
    let e = inc::update(db, &a, own.id, json!({ "brutto": "8.00" }).as_object().unwrap()).await.unwrap_err();
    assert!(e.to_string().contains("nicht änderbar"), "{e}");
    // no name: released only with an address
    let plan = inc::release_plan(db, own.id).await;
    assert!(plan.is_err(), "free name: no creditor");
    inc::update(db, &a, own.id, json!({ "adr_id": p }).as_object().unwrap()).await.unwrap();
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
    assert!(e.to_string().contains("privat"), "{e}");
    // attachments: added while neu, never changed or removed
    refused(db, &format!("UPDATE elager_eingangsbeleg_anhang SET Datei_Name = 'x' WHERE Eingangsbeleg_ID = {}", dep.id), "Anh").await;
    refused(db, &format!("DELETE FROM elager_eingangsbeleg_anhang WHERE Eingangsbeleg_ID = {}", dep.id), "Anh").await;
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
            "INSERT INTO elager_eingangsbeleg_anhang (Eingangsbeleg_ID, Nr, Datei, Datei_SHA256) VALUES (?, 3, ?, 'x')",
            &[Value::Int(dep.id), Value::Blob(vec![0])],
        )
        .await
        .err()
        .expect("attachment after the release");
    assert!(format!("{e:#}").contains("Anh"), "{e:#}");
    drop(tx);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_eingangsbeleg_anhang WHERE Eingangsbeleg_ID = {}", dep.id)).await, 2);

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

/// Lines from stock movements: receipts named a contribution (of the
/// project), withdrawals for the project; nothing else.
#[tokio::test]
async fn suggestions_from_stock_movements() {
    let (_dir, db, _store) = crate::domain::projectresult::tests::setup().await;
    for sql in [
        "INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (1, 1, 'Magnetventil'), (2, 1, 'Schlauch')",
        "INSERT INTO bauteilbewegung (ID, Bauteil_ID, BauteilVariante_ID, PMMenge, Menge, Datum, Grund, Projekt_ID) VALUES \
         (1, 1, 1, 2, 2, '2025-03-01 10:00:00', 'Wareneingang privat (Einlage), Projekt 40', NULL), \
         (2, 2, 2, 1, 1, '2025-03-02 10:00:00', 'Einlage', 41), \
         (3, 2, 2, 5, 6, '2025-03-03 10:00:00', 'Wareneingang', NULL), \
         (4, 1, 1, -1, 1, '2025-03-04 10:00:00', 'Entnahme', 40), \
         (5, 2, 2, -2, 4, '2025-03-05 10:00:00', 'Entnahme', 41)",
    ] {
        db.execute_raw(sql).await.unwrap();
    }
    let all = suggestions(&db, None).await.unwrap();
    assert_eq!(all.iter().map(|s| s.bewegung_id).collect::<Vec<_>>(), vec![2, 1], "contribution receipts only");
    let p40 = suggestions(&db, Some(40)).await.unwrap();
    assert_eq!(p40.iter().map(|s| (s.bewegung_id, s.art)).collect::<Vec<_>>(), vec![(4, "abgang"), (1, "zugang")]);
    assert_eq!((p40[1].bezeichnung.as_str(), p40[1].menge, p40[1].epreis, p40[1].datum.as_deref()), ("Magnetventil", d("2"), None, Some("2025-03-01")));
    assert_eq!(p40[0].menge, d("1"), "withdrawals as positive quantity");
}
