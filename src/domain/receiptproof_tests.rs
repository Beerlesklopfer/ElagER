// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Late proofs on SQLite and – through `invoice::tests::server_suite` – on
//! PostgreSQL and MariaDB: a proof on a released document is stored with its
//! hash and logged, booking, amount, status and file of the document stay;
//! replacing, changing and deleting is refused by the lock triggers; the
//! invalid mark keeps the file; cancelled and discarded documents take none.
//! Invented data.

use super::*;
use crate::domain::incoming::{self as inc, NewFile, KIND_DEPOSIT};
use crate::domain::invoice::Store;
use crate::domain::ownreceipt::{self, Input, LineIn};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde_json::json;
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn nf(name: &str, bytes: &[u8]) -> NewFile {
    NewFile { name: name.into(), bytes: bytes.to_vec() }
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

/// Asserts that direct SQL is refused (by a lock trigger: `what` in the message).
async fn refused(db: &Db, sql: &str, what: &str) {
    let e = db.execute_raw(sql).await.expect_err(&format!("must be refused: {sql}"));
    let msg = format!("{e:#}");
    assert!(msg.contains(what), "{sql}: unexpected error {msg}");
}

/// Asserts that an INSERT with a bound file is refused (no blob literal works on all three databases).
async fn insert_refused(db: &Db, sql: &str, params: Vec<Value>, what: &str) {
    let mut tx = db.begin("test").await.unwrap();
    let e = tx.execute_owned(sql, params).await.err().unwrap_or_else(|| panic!("must be refused: {sql}"));
    assert!(format!("{e:#}").contains(what), "{sql}: {e:#}");
}

/// What must not change when a proof is added or marked: status, amount, file, bookings.
async fn state(db: &Db, id: i64) -> (String, Option<Decimal>, Option<String>, String, i64, Vec<u8>) {
    let g = inc::get(db, id).await.unwrap();
    let (_, _, bytes) = inc::file(db, id).await.unwrap();
    let rows = count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {id}")).await;
    (g.status, g.brutto, g.datei_sha256, g.freigegeben_am.unwrap_or_default(), rows, bytes)
}

pub(crate) async fn suite(db: &Db, store: &Store, p: i64) {
    let a = actor();
    db.execute_raw(&format!("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort) VALUES ({p}, 'Inhaber Beispiel', 'Musterweg 2', '12345', 'Musterstadt')")).await.unwrap();
    let date = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
    let input = Input {
        belegdatum: Some(date("2025-03-13")),
        adr_id: Some(p),
        positionen: vec![LineIn {
            bezeichnung: "Grafikkarte".into(),
            menge: d("1"),
            einzelpreis: d("499.00"),
            verkaeufer: Some("Versandhandel".into()),
            kaufdatum: Some(date("2025-03-13")),
            ..Default::default()
        }],
        ..Default::default()
    };
    let doc = ownreceipt::create(db, store, &a, KIND_DEPOSIT, &input, vec![nf("bestellbestaetigung.pdf", b"%PDF-1.4 bestellung")]).await.unwrap();
    // while neu a proof is allowed too; the preview writes nothing
    let pre = preview(db, doc.id, &nf("lieferschein.jpg", b"\xFF\xD8 lieferschein"), Some("  ")).await.unwrap();
    assert_eq!((pre.nachweis_nr, pre.nr, pre.bemerkung.clone(), pre.status.as_str()), (1, 2, None, inc::NEW));
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_eingangsbeleg_anhang WHERE Eingangsbeleg_ID = {}", doc.id)).await, 1);
    inc::release(db, &a, doc.id).await.unwrap();
    let before = state(db, doc.id).await;
    assert_eq!((before.0.as_str(), before.1, before.4), (inc::RELEASED, Some(d("499.00")), 1));

    // N1 on the released document: stored, hash, note, user; nothing else changed
    let rechnung = b"%PDF-1.4 rechnung vom 16.03.";
    let note = "Datum auf Rechnung 16.03., Beleg 13.03.";
    let pre = preview(db, doc.id, &nf("Rechnung Händler.pdf", rechnung), Some(note)).await.unwrap();
    assert_eq!((pre.nachweis_nr, pre.nr, pre.datei_sha256.clone(), pre.datei_groesse), (1, 2, inc::sha256(rechnung), rechnung.len()));
    let got = add(db, &a, doc.id, nf("Rechnung Händler.pdf", rechnung), Some(note)).await.unwrap();
    assert_eq!(got.anhaenge.len(), 1, "the ordinary attachment only");
    assert_eq!(got.nachweise.len(), 1);
    let n1 = &got.nachweise[0];
    assert_eq!((n1.nachweis_nr, n1.nr, n1.datei_sha256.as_str(), n1.datei_groesse), (1, 2, inc::sha256(rechnung).as_str(), Some(rechnung.len() as i64)));
    assert_eq!((n1.datei_name.as_deref(), n1.datei_typ.as_deref(), n1.erfasst_von.as_deref(), n1.bemerkung.as_deref()), (Some("Rechnung Händler.pdf"), Some("application/pdf"), Some("test"), Some(note)));
    assert!(n1.gueltig && n1.erfasst_am.is_some() && n1.ungueltig_am.is_none());
    let (name, _, bytes) = inc::attachment(db, doc.id, n1.nr).await.unwrap();
    assert_eq!((name.as_str(), inc::sha256(&bytes)), ("Rechnung Händler.pdf", inc::sha256(rechnung)));
    assert_eq!(state(db, doc.id).await, before, "booking, amount, status and the PDF stay");
    let row = db
        .scalar(&format!("SELECT ID FROM elager_eingangsbeleg_anhang WHERE Eingangsbeleg_ID = {} AND Nachweis_Nr = 1", doc.id), &[])
        .await
        .unwrap()
        .as_i64()
        .unwrap();
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_eingangsbeleg_anhang' AND op = 'I' AND row_id = {row}")).await, 1, "in the audit trail");

    // N2; refused: the same content (proof, attachment, the document's PDF), a fake PDF, empty, too long a note
    // a browser form sends line breaks as CRLF: stored as \n
    let got = add(db, &a, doc.id, nf("foto.jpg", b"\xFF\xD8 foto"), Some("Foto vom Karton\r\nzweite Zeile")).await.unwrap();
    assert_eq!(got.nachweise[1].bemerkung.as_deref(), Some("Foto vom Karton\nzweite Zeile"));
    assert!(add(db, &a, doc.id, nf("y.jpg", b"y"), Some("mit \u{7} Klingel")).await.unwrap_err().to_string().contains("Steuerzeichen"));
    assert_eq!(got.nachweise.iter().map(|n| (n.nachweis_nr, n.nr)).collect::<Vec<_>>(), vec![(1, 2), (2, 3)]);
    for (f, what) in [
        (nf("nochmal.pdf", rechnung), "schon am Beleg"),
        (nf("anhang.pdf", b"%PDF-1.4 bestellung"), "schon am Beleg"),
        (nf("beleg.pdf", &before.5), "schon am Beleg"),
        (nf("falsch.pdf", b"<html>"), "keine PDF"),
        (nf("leer.jpg", b""), "leer"),
    ] {
        let e = add(db, &a, doc.id, f, None).await.unwrap_err();
        assert!(e.to_string().contains(what), "{what}: {e}");
    }
    let e = add(db, &a, doc.id, nf("x.jpg", b"x"), Some(&"n".repeat(501))).await.unwrap_err();
    assert!(e.to_string().contains("zu lang"), "{e}");
    assert!(add(db, &a, -1, nf("x.jpg", b"x"), None).await.unwrap_err().to_string().contains("nicht gefunden"));
    // ordinary attachments stay closed after the release
    assert!(ownreceipt::add_attachments(db, &a, doc.id, vec![nf("x.jpg", b"x")]).await.unwrap_err().to_string().contains("nur bei neuen Belegen"));

    // no replace, change or delete – directly in the database either
    let t = "elager_eingangsbeleg_anhang";
    let id = doc.id;
    for set in ["Datei_SHA256 = 'abc'", "Datei_Name = 'andere.pdf'", "Bemerkung = 'anders'", "Nachweis_Nr = 9", "Groesse = 1", "Erfasst_Von = 'jemand'"] {
        refused(db, &format!("UPDATE {t} SET {set} WHERE Eingangsbeleg_ID = {id} AND Nachweis_Nr = 1"), "unveränderbar").await;
    }
    let mut tx = db.begin("test").await.unwrap();
    let e = tx.execute_owned(&format!("UPDATE {t} SET Datei = ? WHERE ID = ?"), vec![Value::Blob(b"%PDF-1.4 gefaelscht".to_vec()), Value::Int(row)]).await.err().expect("file replaced");
    assert!(format!("{e:#}").contains("unveränderbar"), "{e:#}");
    drop(tx);
    refused(db, &format!("DELETE FROM {t} WHERE ID = {row}"), "unveränderbar").await;
    refused(db, &format!("DELETE FROM {t} WHERE Eingangsbeleg_ID = {id}"), "unveränderbar").await;
    // the invalid mark: only on a proof, only with time and reason, only once
    refused(db, &format!("UPDATE {t} SET Ungueltig_Am = '2025-04-01 10:00:00', Ungueltig_Grund = 'x' WHERE Eingangsbeleg_ID = {id} AND Nr = 1"), "ungültig markiert").await;
    refused(db, &format!("UPDATE {t} SET Ungueltig_Grund = 'ohne Zeit' WHERE ID = {row}"), "ungültig markiert").await;
    refused(db, &format!("UPDATE {t} SET Ungueltig_Am = '2025-04-01 10:00:00', Ungueltig_Grund = '  ' WHERE ID = {row}"), "ungültig markiert").await;
    // INSERT: no ordinary attachment after the release, no proof with a mark or a taken number
    let ins = format!("INSERT INTO {t} (Eingangsbeleg_ID, Nr, Nachweis_Nr, Datei, Datei_SHA256, Ungueltig_Am, Ungueltig_Grund) VALUES (?, ?, ?, ?, 'x', ?, ?)");
    let blob = || Value::Blob(vec![1, 2, 3]);
    let ts = || Value::DateTime(chrono::NaiveDate::from_ymd_opt(2025, 4, 1).unwrap().and_hms_opt(10, 0, 0).unwrap());
    // typed NULLs: PostgreSQL binds a plain NULL as text
    let (no_n, no_ts, no_txt) = (Value::NullOf(crate::db::ColKind::Int), Value::NullOf(crate::db::ColKind::DateTime), Value::NullOf(crate::db::ColKind::Text));
    insert_refused(db, &ins, vec![Value::Int(id), Value::Int(20), no_n.clone(), blob(), no_ts.clone(), no_txt.clone()], "Nachweise auch an").await;
    insert_refused(db, &ins, vec![Value::Int(id), Value::Int(20), Value::Int(5), blob(), ts(), Value::Text("gleich ungültig".into())], "Nachweise auch an").await;
    insert_refused(db, &ins, vec![Value::Int(id), Value::Int(20), Value::Int(2), blob(), no_ts.clone(), no_txt.clone()], "Nachweise auch an").await;
    insert_refused(db, &ins, vec![Value::Int(id), Value::Int(3), Value::Int(9), blob(), no_ts.clone(), no_txt.clone()], "Nachweise auch an").await;
    insert_refused(db, &ins, vec![Value::Int(id), Value::Int(20), Value::Int(0), blob(), no_ts.clone(), no_txt.clone()], "Nachweise auch an").await;
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM {t} WHERE Eingangsbeleg_ID = {id}")).await, 3);

    // marked invalid: reason required, once; the file stays, listed with the mark
    assert!(mark_invalid(db, &a, id, 1, "   ").await.unwrap_err().to_string().contains("Grund fehlt"));
    assert!(mark_invalid(db, &a, id, 7, "x").await.unwrap_err().to_string().contains("nicht gefunden"));
    let got = mark_invalid(db, &a, id, 1, "Falsche Rechnung (anderer Kunde)").await.unwrap();
    let n1 = &got.nachweise[0];
    assert!(!n1.gueltig && n1.ungueltig_am.is_some());
    assert_eq!((n1.ungueltig_grund.as_deref(), n1.ungueltig_von.as_deref(), n1.datei_sha256.as_str()), (Some("Falsche Rechnung (anderer Kunde)"), Some("test"), inc::sha256(rechnung).as_str()));
    assert!(got.nachweise[1].gueltig);
    let (_, _, bytes) = inc::attachment(db, id, 2).await.unwrap();
    assert_eq!(bytes, rechnung.to_vec(), "the file stays");
    assert!(mark_invalid(db, &a, id, 1, "nochmal").await.unwrap_err().to_string().contains("schon seit"));
    refused(db, &format!("UPDATE {t} SET Ungueltig_Am = NULL, Ungueltig_Von = NULL, Ungueltig_Grund = NULL WHERE ID = {row}"), "ungültig markiert").await;
    refused(db, &format!("UPDATE {t} SET Ungueltig_Grund = 'anderer Grund' WHERE ID = {row}"), "ungültig markiert").await;
    assert!(count(db, &format!("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_eingangsbeleg_anhang' AND op = 'U' AND row_id = {row}")).await >= 1);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_eingangsbeleg_anhang' AND op = 'D'")).await, 0);
    assert_eq!(state(db, id).await, before, "the mark changes nothing of the document either");

    // cancelled: no further proof (marking stays possible); discarded: none at all
    inc::cancel(db, &a, id, None).await.unwrap();
    let e = add(db, &a, id, nf("spaet.jpg", b"\xFF\xD8 spaet"), None).await.unwrap_err();
    assert!(e.to_string().contains("storniert"), "{e}");
    let e = preview(db, id, &nf("spaet.jpg", b"\xFF\xD8 spaet"), None).await.unwrap_err();
    assert!(e.to_string().contains("storniert"), "{e}");
    insert_refused(db, &ins, vec![Value::Int(id), Value::Int(20), Value::Int(3), blob(), no_ts.clone(), no_txt.clone()], "Nachweise auch an").await;
    let got = mark_invalid(db, &a, id, 2, "Foto unscharf").await.unwrap();
    assert!(got.nachweise.iter().all(|n| !n.gueltig));
    let new = inc::create(db, &a, json!({ "brutto": "5.00", "buchungsfall": "porto" }).as_object().unwrap(), None, false).await.unwrap();
    inc::discard(db, &a, new.id).await.unwrap();
    let e = add(db, &a, new.id, nf("x.jpg", b"x"), None).await.unwrap_err();
    assert!(e.to_string().contains("verworfen"), "{e}");
}

#[tokio::test]
async fn proofs_on_sqlite() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    suite(&db, &store, 50).await;
}

pub(crate) async fn server_suite(db: &Db, store: &Store) {
    suite(db, store, 9270).await;
}

/// v52 → v53: the proof columns come to an attachment table of v37 (its rows
/// stay), the triggers name them, a second run changes nothing.
#[tokio::test]
async fn upgrade_adds_the_proof_columns() {
    use crate::db::ddl;
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    db.execute_raw("DROP TABLE elager_eingangsbeleg_anhang").await.unwrap();
    db.execute_raw(
        "CREATE TABLE elager_eingangsbeleg_anhang (ID INTEGER PRIMARY KEY AUTOINCREMENT, IDGUID VARCHAR(38), IDGUIDT REAL, AendDatum DATETIME, \
         Eingangsbeleg_ID INTEGER NOT NULL, Nr INTEGER NOT NULL, Datei BLOB NOT NULL, Datei_Name VARCHAR(250), Datei_Typ VARCHAR(100), \
         Datei_SHA256 VARCHAR(64) NOT NULL, Erfasst_Von VARCHAR(100))",
    )
    .await
    .unwrap();
    db.execute_raw("INSERT INTO elager_eingangsbeleg_anhang (Eingangsbeleg_ID, Nr, Datei, Datei_SHA256) VALUES (1, 1, x'01', 'alt')").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 52 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(!available(&*db.schema().await));
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(52));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert!(available(&*db.schema().await));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingangsbeleg_anhang WHERE Datei_SHA256 = 'alt' AND Nachweis_Nr IS NULL").await, 1);
    refused(&db, "UPDATE elager_eingangsbeleg_anhang SET Datei_SHA256 = 'neu'", "unveränderbar").await;
    refused(&db, "DELETE FROM elager_eingangsbeleg_anhang", "unveränderbar").await;
    db.execute_raw("UPDATE elager_meta SET val = 52 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(52), "idempotent");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingangsbeleg_anhang").await, 1);
}
