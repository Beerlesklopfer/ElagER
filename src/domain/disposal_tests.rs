// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Disposals of fixed assets (v51) on SQLite and – through
//! `invoice::tests::server_suite` – on PostgreSQL and MariaDB: each kind
//! with preview and booking, book value 0 and above 0, the sale by invoice
//! and its cancellation, the direct sale and its reversal in the journal,
//! the withdrawal with the Teilwert in the EÜR, the depreciation run skipping
//! a disposed asset, the refusal while an earlier year's AfA is missing, no
//! second disposal, the upgrade adding the cases once. Invented data.

use super::*;
use crate::db::test_db;
use crate::domain::euer;
use crate::domain::fixedassets as fa;
use crate::domain::incoming as inc;
use crate::domain::invoice::{self, LineInput, NewDraft, Store};
use serde_json::{json, Map, Value as J};
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

fn map(v: J) -> Map<String, J> {
    v.as_object().unwrap().clone()
}

/// A fixed asset bought from supplier `adr` on `datum`, paid at once by bank: its register id.
async fn asset(db: &Db, adr: i64, nr: &str, datum: &str, brutto: &str, name: &str) -> i64 {
    let f = map(json!({ "adr_id": adr, "fremd_belegnr": nr, "belegdatum": datum, "brutto": brutto, "buchungsfall": "anlage", "text": name,
        "zahlungsart": "bank", "bezahlt_am": datum }));
    let doc = inc::create(db, &actor(), &f, None, false).await.unwrap();
    inc::release(db, &actor(), doc.id).await.unwrap();
    fa::list(db).await.unwrap().into_iter().find(|x| x.eingangsbeleg_id == doc.id).unwrap().id
}

async fn get(db: &Db, id: i64) -> Asset {
    fa::list(db).await.unwrap().into_iter().find(|x| x.id == id).unwrap()
}

fn input(art: &str) -> Input {
    Input { art: art.into(), ..Default::default() }
}

/// The journal row with `cond` (one).
async fn booking(db: &Db, cond: &str) -> Booking {
    let mut tx = db.begin_read().await.unwrap();
    let sql = format!("{} WHERE {cond}", journal::select_for(tx.backend, &tx.schema));
    let r = tx.query_one(&sql, &[]).await.unwrap().unwrap_or_else(|| panic!("{cond}"));
    journal::booking_of(&r).unwrap()
}

/// The journal row `nr`: (debit, credit, amount, case).
async fn row(db: &Db, nr: &str) -> (String, String, Decimal, String) {
    let b = booking(db, &format!("Buchungsnr = '{nr}'")).await;
    (b.soll_konto, b.haben_konto, b.betrag, b.buchungsfall)
}

fn line(name: &str, preis: &str, anlage: Option<i64>) -> LineInput {
    LineInput {
        bezeichnung: name.into(),
        beschreibung: None,
        menge: d("1"),
        einheit: None,
        einzelpreis: d(preis),
        ust_kategorie: None,
        ust_stufe: None,
        bauteilvariante_id: None,
        projektpos_id: None,
        anlage_id: anlage,
    }
}

fn euer_line(e: &euer::Euer, konto: &str, income: bool) -> Decimal {
    let list = if income { &e.einnahmen } else { &e.ausgaben };
    list.iter().filter(|l| l.konto == konto).map(|l| l.betrag).sum()
}

/// Supplier `p` (new on the database), customer 1 (setup); the chart is SKR03, small business.
pub(crate) async fn suite(db: &Db, store: &Store, p: i64) {
    let a = actor();
    db.execute_raw(&format!("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land) VALUES ({p}, 'Rechnerhaus', 'Bitweg 1', '10115', 'Berlin', 'DE')")).await.unwrap();
    let today = crate::domain::today();
    let y = today.year();
    let prev = y - 1;
    let nr = |s: &str| format!("D{p}-{s}");
    let year = euer::Filter { jahr: Some(y), ..Default::default() };

    // A: bought last year and depreciated in full (book value 0)
    let a_id = asset(db, p, &nr("A"), &format!("{prev}-03-01"), "900.00", "Drucker alt").await;
    fa::book(db, &a, prev).await.unwrap();
    assert_eq!(get(db, a_id).await.restbuchwert, d("0.00"));
    // C: bought last year after the run, part of the year's AfA booked by hand (book value 400)
    let c_id = asset(db, p, &nr("C"), &format!("{prev}-06-01"), "1000.00", "Messplatz").await;
    {
        let mut tx = db.begin("test").await.unwrap();
        let end = NaiveDate::from_ymd_opt(prev, 12, 31).unwrap();
        fa::post_afa_tx(&mut tx, &a, c_id, prev, end, ("4830", "0490", "SKR03"), d("600.00"), "AfA Teil".into()).await.unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(get(db, c_id).await.restbuchwert, d("400.00"));
    // E: bought last year, its AfA missing
    let e_id = asset(db, p, &nr("E"), &format!("{prev}-09-01"), "300.00", "Tablet").await;
    // D: bought this year, its AfA not booked yet
    let d_id = asset(db, p, &nr("D"), &format!("{y}-01-01"), "500.00", "Oszilloskop").await;

    // --- Verschrottung, book value 0: only recorded, no booking
    let before = count(db, "SELECT COUNT(*) FROM elager_buchung").await;
    let pv = preview(db, a_id, &input(SCRAP)).await.unwrap();
    assert_eq!((pv.restbuchwert, pv.buchungen.len(), pv.afa.is_none()), (d("0.00"), 0, true), "{pv:?}");
    assert!(pv.hinweise.iter().any(|h| h.contains("Restbuchwert 0")), "{pv:?}");
    assert!(preview(db, a_id, &Input { betrag: Some(d("5")), ..input(SCRAP) }).await.unwrap_err().to_string().contains("Schrotterlös"));
    let done = book(db, &a, a_id, &input(SCRAP), None).await.unwrap();
    assert!(done.abgang_id.is_some() && done.belegnr.is_none());
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_buchung").await, before, "nothing booked");
    let got = get(db, a_id).await;
    assert_eq!((got.status.as_str(), got.abgang_am, got.abgaenge.len()), (fa::DISPOSED, Some(today), 1));
    // a second disposal is refused
    let e = book(db, &a, a_id, &input(SCRAP), None).await.unwrap_err().to_string();
    assert!(e.contains("schon abgegangen"), "{e}");
    // the row is fixed (GoBD)
    let did = done.abgang_id.unwrap();
    assert!(db.execute_raw(&format!("UPDATE {TABLE} SET Art = 'verkauf' WHERE ID = {did}")).await.is_err());
    assert!(db.execute_raw(&format!("DELETE FROM {TABLE} WHERE ID = {did}")).await.is_err());
    // reversed: active again, then a second reversal is refused
    let x = cancel(db, &a, did, None).await.unwrap();
    assert_eq!(x.storno_am, Some(today));
    assert_eq!(get(db, a_id).await.status, fa::ACTIVE);
    assert!(cancel(db, &a, did, None).await.unwrap_err().to_string().contains("schon storniert"));

    // --- an earlier year's AfA missing: refused, pointing to "AfA buchen"
    let e = preview(db, e_id, &input(SCRAP)).await.unwrap_err().to_string();
    assert!(e.contains(&format!("AfA {prev}")) && e.contains("AfA buchen"), "{e}");

    // --- the disposal year's AfA goes with the disposal (D, bought this year)
    let pv = preview(db, d_id, &input(SCRAP)).await.unwrap();
    assert_eq!((pv.afa_jahr, pv.afa.as_ref().map(|b| b.betrag), pv.restbuchwert), (Some(y), Some(d("500.00")), d("0.00")), "{pv:?}");
    assert!(pv.hinweise.iter().any(|h| h.contains(&format!("AfA {y}")) && h.contains("mit dem Abgang")), "{pv:?}");
    let done = book(db, &a, d_id, &input(SCRAP), None).await.unwrap();
    let afa_nr = done.afa.as_ref().and_then(|b| b.buchungsnr.clone()).unwrap();
    assert_eq!(row(db, &afa_nr).await, ("4830".into(), "0490".into(), d("500.00"), fa::AFA_CASE.into()));
    let got = get(db, d_id).await;
    assert_eq!((got.restbuchwert, got.afa.len(), got.status.as_str()), (d("0.00"), 1, fa::DISPOSED));
    // the AfA of a disposed asset is not reversed alone
    let e = crate::domain::ledger::cancel_manual(db, &a, got.afa[0].buchung_id, None, None).await.unwrap_err().to_string();
    assert!(e.contains("zuerst den Abgang stornieren"), "{e}");

    // --- sale by invoice (C, book value 400): revenue on 8829, write-off 2310 an 0490
    let two = LineInput { menge: d("2"), ..line("Messplatz", "250.00", Some(c_id)) };
    let e = invoice::create_draft(db, &a, &NewDraft { adr_id: Some(1), positionen: Some(vec![two]), ..Default::default() }).await.unwrap_err().to_string();
    assert!(e.contains("Menge 1"), "{e}");
    let lines = vec![line("Einweisung", "50.00", None), line("Messplatz gebraucht", "250.00", Some(c_id))];
    let inv = invoice::create_draft(db, &a, &NewDraft { adr_id: Some(1), positionen: Some(lines), ..Default::default() }).await.unwrap();
    assert_eq!(invoice::get(db, inv).await.unwrap().positionen[1].anlage_id, Some(c_id));
    // the small-business turnover (§ 19 UStG) leaves the asset sale out
    let turnover = |db: &Db| {
        let db = db.clone();
        async move {
            let mut tx = db.begin_read().await.unwrap();
            invoice::turnover(&mut tx, y).await.unwrap()
        }
    };
    let t0 = turnover(db).await;
    let issued = invoice::issue(db, store, &a, inv).await.unwrap();
    assert_eq!(turnover(db).await - t0, d("50.00"), "only the line without asset counts");
    let b = journal::invoice_bookings(db, inv).await.unwrap();
    let rev: Vec<(&str, Decimal)> = b.iter().map(|x| (x.haben_konto.as_str(), x.betrag)).collect();
    assert!(rev.contains(&("8195", d("50.00"))) && rev.contains(&("8829", d("250.00"))), "{rev:?}");
    let got = get(db, c_id).await;
    assert_eq!(got.status, fa::DISPOSED);
    let dsp = got.abgaenge.last().unwrap().clone();
    assert_eq!((dsp.art.as_str(), dsp.betrag, dsp.restbuchwert), (SALE, Some(d("250.00")), d("400.00")));
    assert_eq!((dsp.rechnung_nr.as_deref(), dsp.belegnr.as_deref(), dsp.konto.as_deref()), (Some(issued.nummer.as_str()), Some(issued.nummer.as_str()), Some(RECEIVABLE)));
    let wo = booking(db, &format!("ID = {}", dsp.abgang_buchung_id.unwrap())).await;
    assert_eq!((wo.soll_konto.as_str(), wo.haben_konto.as_str(), wo.betrag), ("2310", "0490", d("400.00")));
    // the write-off is reversed only with the invoice
    let e = crate::domain::ledger::cancel_manual(db, &a, wo.id, None, None).await.unwrap_err().to_string();
    assert!(e.contains("über die Rechnung"), "{e}");
    assert!(cancel(db, &a, dsp.id, None).await.unwrap_err().to_string().contains("über die Rechnung"));
    // paid: the EÜR counts the proceeds on 8829 and the book value on 2310
    invoice::mark_paid(db, &a, inv, &invoice::Payment::full(None, None)).await.unwrap();
    let e1 = euer::report(db, &year).await.unwrap();
    assert_eq!(euer_line(&e1, "8829", true), d("250.00"), "{:?}", e1.einnahmen);
    assert!(euer_line(&e1, "2310", false) >= d("400.00"), "{:?}", e1.ausgaben);
    let l8829 = e1.einnahmen.iter().find(|l| l.konto == "8829").unwrap();
    assert_eq!(l8829.euer_zeile.as_deref(), Some(crate::db::ddl_abgang::SALE_EUER_LINE));
    // the invoice cancelled: the disposal reversed, the asset active again
    invoice::cancel(db, store, &a, inv).await.unwrap();
    assert_eq!(turnover(db).await, t0, "the cancellation takes back only what counted");
    let got = get(db, c_id).await;
    assert_eq!((got.status.as_str(), got.restbuchwert), (fa::ACTIVE, d("400.00")));
    assert!(got.abgaenge.last().unwrap().storno_am.is_some());
    let e2 = euer::report(db, &year).await.unwrap();
    assert_eq!(euer_line(&e2, "2310", false), euer_line(&e1, "2310", false) - d("400.00"));

    // --- direct sale (C): Bank an 8829, 2310 an 0490; reversed through the journal
    assert!(preview(db, c_id, &input(SALE)).await.unwrap_err().to_string().contains("Erlös fehlt"));
    let sale = Input { betrag: Some(d("250.00")), grund: Some("Privatverkauf mit Quittung".into()), ..input(SALE) };
    let pv = preview(db, c_id, &sale).await.unwrap();
    assert_eq!(pv.buchungen.len(), 2, "{pv:?}");
    assert_eq!((pv.buchungen[0].soll_konto.as_str(), pv.buchungen[0].haben_konto.as_str(), pv.buchungen[0].betrag), ("1200", "8829", d("250.00")));
    assert_eq!((pv.buchungen[1].soll_konto.as_str(), pv.buchungen[1].haben_konto.as_str(), pv.buchungen[1].betrag), ("2310", "0490", d("400.00")));
    let receipt = inc::NewFile { name: "quittung.pdf".into(), bytes: b"%PDF-1.4 Quittung".to_vec() };
    let done = book(db, &a, c_id, &sale, Some(receipt)).await.unwrap();
    let nrs: Vec<String> = done.buchungen.iter().filter_map(|b| b.buchungsnr.clone()).collect();
    assert_eq!(nrs.len(), 2);
    assert_eq!(done.belegnr.as_deref(), Some(nrs[0].as_str()), "one document number");
    assert_eq!(booking(db, &format!("Buchungsnr = '{}'", nrs[1])).await.belegnr.as_deref(), Some(nrs[0].as_str()));
    let (name, _, bytes) = file(db, done.abgang_id.unwrap()).await.unwrap();
    assert_eq!((name.as_str(), bytes.len()), ("quittung.pdf", 17));
    let e3 = euer::report(db, &year).await.unwrap();
    assert_eq!(euer_line(&e3, "8829", true) - euer_line(&e2, "8829", true), d("250.00"));
    // the depreciation run skips the disposed asset
    assert!(!fa::preview(db, y).await.unwrap().positionen.iter().any(|l| l.anlage_id == c_id));
    // storno of one booking in the journal reverses the whole disposal
    let wo = booking(db, &format!("Buchungsnr = '{}'", nrs[1])).await;
    crate::domain::ledger::cancel_manual(db, &a, wo.id, None, Some("falsch erfasst")).await.unwrap();
    let got = get(db, c_id).await;
    assert_eq!((got.status.as_str(), got.restbuchwert), (fa::ACTIVE, d("400.00")));
    assert!(got.abgaenge.last().unwrap().storno_am.is_some());
    let reversed = count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Storno_Von_ID IN (SELECT ID FROM elager_buchung WHERE Buchungsnr IN ('{}', '{}'))", nrs[0], nrs[1])).await;
    assert_eq!(reversed, 2, "both bookings reversed");
    let e4 = euer::report(db, &year).await.unwrap();
    assert_eq!(euer_line(&e4, "8829", true), euer_line(&e2, "8829", true));

    // --- Verlust/Defekt (C): reason required, AfaA 4840 an 0490, compensation Kasse an 2742
    let e = preview(db, c_id, &input(LOSS)).await.unwrap_err().to_string();
    assert!(e.contains("Grund fehlt"), "{e}");
    // lost yesterday, the insurance paid today: the compensation is booked on its own day
    let lost = today.pred_opt().unwrap();
    let loss = Input {
        am: Some(lost),
        grund: Some("Diebstahl aus dem Firmenwagen, Anzeige liegt bei".into()),
        entschaedigung: Some(d("100.00")),
        entschaedigung_am: Some(today),
        konto: Some("kasse".into()),
        ..input(LOSS)
    };
    let e = preview(db, c_id, &Input { entschaedigung_am: Some(lost.pred_opt().unwrap()), ..loss.clone() }).await.unwrap_err().to_string();
    assert!(e.contains("vor dem Abgang"), "{e}");
    let e = preview(db, c_id, &Input { entschaedigung: None, konto: None, ..loss.clone() }).await.unwrap_err().to_string();
    assert!(e.contains("nur mit einer Entschädigung"), "{e}");
    let pv = preview(db, c_id, &loss).await.unwrap();
    assert_eq!((pv.entschaedigung_am, pv.buchungen[0].belegdatum, pv.buchungen[1].belegdatum), (Some(today), None, Some(today)), "{pv:?}");
    let done = book(db, &a, c_id, &loss, None).await.unwrap();
    let nrs: Vec<String> = done.buchungen.iter().filter_map(|b| b.buchungsnr.clone()).collect();
    assert_eq!(row(db, &nrs[0]).await, ("4840".into(), "0490".into(), d("400.00"), CASE_UNSCHEDULED.into()));
    assert_eq!(row(db, &nrs[1]).await, ("1000".into(), "2742".into(), d("100.00"), CASE_COMPENSATION.into()));
    assert_eq!(booking(db, &format!("Buchungsnr = '{}'", nrs[0])).await.belegdatum, Some(lost));
    assert_eq!(booking(db, &format!("Buchungsnr = '{}'", nrs[1])).await.belegdatum, Some(today));
    assert!(!fa::preview(db, y).await.unwrap().positionen.iter().any(|l| l.anlage_id == c_id));
    cancel(db, &a, done.abgang_id.unwrap(), None).await.unwrap();
    assert_eq!(get(db, c_id).await.status, fa::ACTIVE);

    // --- Entnahme (C) with the Teilwert: 1800 an 8905 (EÜR income), 2310 an 0490
    assert!(preview(db, c_id, &input(WITHDRAWAL)).await.unwrap_err().to_string().contains("Teilwert fehlt"));
    let before = euer::report(db, &year).await.unwrap();
    let w = Input { betrag: Some(d("300.00")), ..input(WITHDRAWAL) };
    let done = book(db, &a, c_id, &w, None).await.unwrap();
    let nrs: Vec<String> = done.buchungen.iter().filter_map(|b| b.buchungsnr.clone()).collect();
    assert_eq!(row(db, &nrs[0]).await, ("1800".into(), "8905".into(), d("300.00"), CASE_WITHDRAWAL.into()));
    assert_eq!(row(db, &nrs[1]).await, ("2310".into(), "0490".into(), d("400.00"), CASE_BOOK_VALUE.into()));
    let after = euer::report(db, &year).await.unwrap();
    assert_eq!(euer_line(&after, "8905", true) - euer_line(&before, "8905", true), d("300.00"), "{:?}", after.einnahmen);
    assert_eq!(euer_line(&after, "2310", false) - euer_line(&before, "2310", false), d("400.00"));
    assert!(after.zeilen.iter().any(|z| z.zeile == crate::db::ddl_abgang::BOOK_VALUE_EUER_LINE));
    let got = get(db, c_id).await;
    assert_eq!((got.status.as_str(), got.abgaenge.len()), (fa::DISPOSED, 4));

    // the incoming document of a disposed asset is not cancelled before the disposal
    let e = inc::cancel(db, &a, got.eingangsbeleg_id, None).await.unwrap_err().to_string();
    assert!(e.contains("abgegangen") && e.contains("zuerst den Abgang stornieren"), "{e}");

    // concurrency guards (MySQL/MariaDB snapshot): a plan read before another
    // transaction disposed of the asset is not written; a reversal finds the asset changed
    {
        // F: a fresh asset bought this year
        let f_id = asset(db, p, &nr("F"), &format!("{y}-01-01"), "200.00", "Netzteil").await;
        let mut tx = db.begin("test").await.unwrap();
        let mut plan = plan_tx(&mut tx, f_id, &input(SCRAP), Source::Direct, false).await.unwrap();
        tx.execute(&format!("UPDATE {} SET Status = 'abgegangen' WHERE ID = ?", fa::TABLE), &[Value::Int(f_id)]).await.unwrap();
        let e = write_tx(&mut tx, &a, &mut plan, None, None, None).await.unwrap_err().to_string();
        assert!(e.contains("inzwischen abgegangen"), "{e}");
        drop(tx);
        assert_eq!(get(db, f_id).await.status, fa::ACTIVE, "rolled back");

        // a sale by invoice after a change of the chart is refused
        let mut tx = db.begin("test").await.unwrap();
        tx.execute(&format!("UPDATE {} SET Kontenrahmen = 'SKR04' WHERE ID = ?", fa::TABLE), &[Value::Int(f_id)]).await.unwrap();
        let e = plan_tx(&mut tx, f_id, &input(SALE), Source::Invoice("RE-TEST"), true).await.unwrap_err().to_string();
        assert!(e.contains("Kontenrahmen SKR04") && e.contains("direkt buchen"), "{e}");
        drop(tx);

        let did = got.abgaenge.last().unwrap().id;
        let mut tx = db.begin("test").await.unwrap();
        tx.execute(&format!("UPDATE {} SET Status = 'aktiv' WHERE ID = ?", fa::TABLE), &[Value::Int(c_id)]).await.unwrap();
        let e = revert_tx(&mut tx, &a, did, today).await.unwrap_err().to_string();
        assert!(e.contains("nicht mehr abgegangen"), "{e}");
        drop(tx);
        assert_eq!(get(db, c_id).await.status, fa::DISPOSED, "rolled back");
    }
}

#[tokio::test]
async fn disposals_on_sqlite() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    suite(&db, &store, 75).await;
}

/// On PostgreSQL/MariaDB (called from `invoice::tests::server_suite`).
pub(crate) async fn server_suite(db: &Db, store: &Store) {
    suite(db, store, 275).await;
}

#[test]
fn kinds() {
    assert_eq!(kind("Verkauf").unwrap().0, SALE);
    assert_eq!(kind("defekt").unwrap().0, LOSS);
    assert_eq!(kind("privatentnahme").unwrap().0, WITHDRAWAL);
    assert!(kind("schenkung").is_err());
}

/// v50 → v51: the table, the invoice line column, the cases once (a user's
/// deletion stays), flag and EÜR lines of their accounts once.
#[tokio::test]
async fn upgrade_adds_disposals() {
    use crate::db::{ddl, ddl_abgang};
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    let cases = ddl_abgang::NEW_CASES_V51.iter().map(|c| format!("'{c}'")).collect::<Vec<_>>().join(", ");
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall IN ({cases})")).await, 10);
    db.execute_raw(&format!("DELETE FROM elager_konto_zuordnung WHERE Buchungsfall IN ({cases})")).await.unwrap();
    db.execute_raw("UPDATE elager_konto SET EUER_Zeile = NULL, StB_Pruefen = 0 WHERE Kontenrahmen = 'SKR04' AND Konto IN ('4849', '6895', '4970')").await.unwrap();
    // an installation from before v51: the accounts of ElagER's SKR03 rows do not exist yet
    db.execute_raw("DELETE FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto IN ('8829', '2310', '4840', '8905', '2742')").await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name IN ('{}', '{}')", ddl_abgang::CASES_V51, ddl_abgang::LINES_V51)).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 50 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(50));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall IN ({cases})")).await, 10);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR04' AND Buchungsfall = 'anlage_erloes' AND Konto = '4849'").await, 1);
    let sale = format!("SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR04' AND Konto = '4849' AND StB_Pruefen = 1 AND EUER_Zeile = '{}'", ddl_abgang::SALE_EUER_LINE);
    assert_eq!(count(&db, &sale).await, 1);
    let rbw = format!("SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR04' AND Konto = '6895' AND EUER_Zeile = '{}'", ddl_abgang::BOOK_VALUE_EUER_LINE);
    assert_eq!(count(&db, &rbw).await, 1);
    // every account of the new cases exists with the flag and its EÜR line
    for (chart, konto, line) in [
        ("SKR03", "8829", Some(ddl_abgang::SALE_EUER_LINE)),
        ("SKR03", "2310", Some(ddl_abgang::BOOK_VALUE_EUER_LINE)),
        ("SKR03", "4840", Some(crate::db::ddl_anlage::AFA_EUER_LINE)),
        ("SKR03", "8905", Some(ddl_abgang::SALE_EUER_LINE)),
        ("SKR03", "2742", Some(ddl_abgang::COMPENSATION_EUER_LINE)),
        ("SKR04", "4970", Some(ddl_abgang::COMPENSATION_EUER_LINE)),
    ] {
        let r = db
            .query_one(&format!("SELECT StB_Pruefen, EUER_Zeile FROM elager_konto WHERE Kontenrahmen = '{chart}' AND Konto = '{konto}'"), &[])
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("{chart} {konto} fehlt nach dem Upgrade"));
        assert_eq!(r.int("stb_pruefen"), Some(1), "{chart} {konto}");
        assert_eq!(r.text("euer_zeile").as_deref(), line, "{chart} {konto}");
    }
    // once: a case the user deleted and an own line stay when the upgrade runs again
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'anlage_erloes'").await.unwrap();
    db.execute_raw("UPDATE elager_konto SET EUER_Zeile = 'Eigene Zeile' WHERE Kontenrahmen = 'SKR04' AND Konto = '6895'").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 50 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'anlage_erloes'").await, 0);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR04' AND Konto = '6895' AND EUER_Zeile = 'Eigene Zeile'").await, 1);
    assert!(available(&*db.schema().await) && has_line_column(&*db.schema().await));
}
