// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Phase J3 on SQLite and – through `invoice::tests::server_suite`, CI job
//! "Verkaufstabellen" – on PostgreSQL and MariaDB: the full chart (seeded,
//! idempotent, editable type and EÜR line), manual bookings of every
//! template with their refusals and reversal, the account sheet, the trial
//! balance, the EÜR from test data (cash principle: invoices count when paid,
//! private and transit not at all, a contribution in kind at its release) and
//! the period lock (gap-free forwards, final, manual bookings in a locked
//! month refused, automatic ones moved to the first open month). The server suite shares one database
//! with the other suites: the EÜR is checked as the difference its own data
//! makes. Invented data.

use super::*;
use crate::db::Backend;
use crate::domain::euer::{self, Filter as EuerFilter, IN, OUT};
use crate::domain::incoming::{self as inc, NewFile};
use crate::domain::invoice::{create_draft, issue, LineInput, NewDraft, Store};
use crate::domain::{ownreceipt, periods};
use serde_json::{json, Map, Value as J};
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

fn map(v: J) -> Map<String, J> {
    v.as_object().unwrap().clone()
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

/// Asserts that direct SQL is refused (by a trigger: `what` in the message).
async fn refused(db: &Db, sql: &str, what: &str) {
    let e = db.execute_raw(sql).await.expect_err(&format!("must be refused: {sql}"));
    let msg = format!("{e:#}");
    assert!(msg.contains(what), "{sql}: unexpected error {msg}");
}

fn manual(vorlage: &str, datum: NaiveDate, betrag: &str, text: &str) -> ManualInput {
    ManualInput { vorlage: Some(vorlage.into()), belegdatum: Some(datum), betrag: Some(d(betrag)), text: Some(text.into()), ..Default::default() }
}

/// Amount of account `konto` (SKR03) on side `art` of the EÜR.
fn amount(e: &euer::Euer, art: &str, konto: &str) -> Decimal {
    e.einnahmen.iter().chain(&e.ausgaben).filter(|l| l.art == art && l.konto == konto && l.kontenrahmen == "SKR03").map(|l| l.betrag).sum()
}

fn neutral(e: &euer::Euer, art: &str) -> Decimal {
    e.nicht_erfasst.iter().filter(|n| n.art == art).map(|n| n.betrag).sum()
}

fn li(name: &str, preis: &str) -> LineInput {
    LineInput {
        anlage_id: None,
        bezeichnung: name.into(),
        beschreibung: None,
        menge: d("1"),
        einheit: None,
        einzelpreis: d(preis),
        ust_kategorie: None,
        ust_stufe: None,
        bauteilvariante_id: None,
        projektpos_id: None,
    }
}

/// The chart: seeded from the built-in CSVs, unchanged by a second run,
/// type and EÜR line editable, number and designation not.
async fn chart(db: &Db) {
    let a = actor();
    let n = count(db, "SELECT COUNT(*) FROM elager_konto").await;
    assert!(n >= builtin_chart().len() as i64, "{n} accounts");
    let porto = accounts(db, &AccountFilter { kontenrahmen: Some("SKR03".into()), q: Some("4910".into()), ..Default::default() }).await.unwrap();
    let porto = porto.iter().find(|x| x.konto == "4910").expect("4910 in SKR03");
    assert_eq!((porto.bezeichnung.as_deref(), porto.buchungsfaelle.clone()), (Some("Porto"), vec!["porto".to_string()]));
    // existing accounts of the mapping keep their designation (8195, 1890, 1210)
    let k = accounts(db, &AccountFilter { kontenrahmen: Some("SKR03".into()), q: Some("Kleinunternehmer".into()), ..Default::default() }).await.unwrap();
    assert!(k.iter().any(|x| x.konto == "8195"), "{k:?}");
    let skr04 = accounts(db, &AccountFilter { kontenrahmen: Some("SKR04".into()), q: Some("2180".into()), ..Default::default() }).await.unwrap();
    assert!(skr04.iter().any(|x| x.konto == "2180" && x.buchungsfaelle.contains(&"privateinlage".to_string())));
    // type and line editable; bad type refused
    assert!(crate::domain::chart::update(db, &a, porto.id, &crate::domain::chart::AccountUpdate { typ: Some(Some("irgendwas".into())), euer_zeile: None, ..Default::default() }).await.is_err());
    assert!(crate::domain::chart::update(db, &a, porto.id, &crate::domain::chart::AccountUpdate { typ: None, euer_zeile: None, ..Default::default() }).await.is_err());
    let got = crate::domain::chart::update(db, &a, porto.id, &crate::domain::chart::AccountUpdate { typ: Some(Some("aufwand".into())), euer_zeile: Some(Some("Porto".into())), ..Default::default() }).await.unwrap();
    assert_eq!((got.typ.as_deref(), got.euer_zeile.as_deref(), got.bezeichnung.as_deref()), (Some("aufwand"), Some("Porto"), Some("Porto")));
    // a second install run adds nothing and changes nothing
    let probe = match db.backend {
        Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    assert!(db.locked_unless(&[], probe, &crate::db::ddl_ledger::statements(db.backend)).await.unwrap());
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_konto").await, n);
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto = '4910' AND EUER_Zeile = 'Porto'").await, 1);
    // the new case of the mapping is there exactly once
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall = 'privatentnahme'").await, 2);
}

/// Manual bookings: templates, refusals, reversal.
async fn manual_bookings(db: &Db, p: i64) -> (String, i64) {
    let a = actor();
    let today = crate::domain::today();
    // refusals
    for (bad, what) in [
        (ManualInput { betrag: Some(d("0")), ..manual("frei", today, "1", "x") }, "Betrag"),
        (ManualInput { betrag: None, ..manual("frei", today, "1", "x") }, "Betrag"),
        (manual("frei", today, "1", "  "), "Buchungstext"),
        (manual("frei", today, "1", &"x".repeat(61)), "höchstens 60"),
        (manual("frei", today + chrono::Days::new(1), "1", "x"), "Zukunft"),
        (manual("irgendwas", today, "1", "x"), "Vorlage"),
        (ManualInput { soll: Some("4970".into()), haben: Some("1400".into()), ..manual("frei", today, "1", "x") }, "Sammelkonto"),
        (ManualInput { soll: Some("1600".into()), haben: Some("1200".into()), ..manual("frei", today, "1", "x") }, "Sammelkonto"),
        (ManualInput { soll: Some("12345678".into()), haben: Some("1200".into()), ..manual("frei", today, "1", "x") }, "gibt es im Kontenrahmen"),
        (ManualInput { soll: Some("1200".into()), haben: Some("1200".into()), ..manual("frei", today, "1", "x") }, "gleich"),
        (ManualInput { soll: Some("4970".into()), haben: Some("1200".into()), projekt_id: Some(-5), ..manual("frei", today, "1", "x") }, "Projekt"),
        (ManualInput { von: Some("bank".into()), nach: Some("bank".into()), ..manual("geldtransit", today, "1", "x") }, "dasselbe"),
        (ManualInput { von: Some("bank".into()), ..manual("geldtransit", today, "1", "x") }, "nach"),
        (ManualInput { konto: Some("sparbuch".into()), ..manual("privatentnahme", today, "1", "x") }, "sparbuch"),
        (ManualInput { soll: Some("4910".into()), haben: Some("8195".into()), bezug: Some("BU-X".into()), ..manual("korrektur", today, "1", "x") }, "zwei Aufwandskonten"),
        (ManualInput { soll: Some("4910".into()), haben: Some("4930".into()), ..manual("korrektur", today, "1", "x") }, "Bezug"),
        (ManualInput { soll: Some("4910".into()), haben: Some("4930".into()), bezug: Some("GIBTESNICHT".into()), ..manual("korrektur", today, "1", "x") }, "keine Buchungs"),
    ] {
        let e = post_manual(db, &a, &bad).await.unwrap_err();
        assert!(e.to_string().contains(what), "{what}: {e}");
    }
    // a free booking: own receipt, number = document number, project kept
    let fee = post_manual(db, &a, &ManualInput { soll: Some("4970".into()), haben: Some("1200".into()), projekt_id: Some(p), ..manual("frei", today, "5.00", "Kontoführung Quartal") })
        .await
        .unwrap();
    assert_eq!((fee.belegart.as_str(), fee.belegnr.as_deref(), fee.buchungsfall.as_str(), fee.projekt_id), ("Eigenbeleg", Some(fee.buchungsnr.as_str()), "manuell", Some(p)));
    assert_eq!((fee.soll_konto.as_str(), fee.haben_konto.as_str(), fee.betrag, fee.kontenrahmen.as_str()), ("4970", "1200", d("5.00"), "SKR03"));
    // templates take their accounts from the mapping
    let w = post_manual(db, &a, &manual("privatentnahme", today, "100.00", "Privatentnahme Dezember")).await.unwrap();
    assert_eq!((w.soll_konto.as_str(), w.haben_konto.as_str(), w.buchungsfall.as_str()), ("1800", "1200", "privatentnahme"));
    let dep = post_manual(db, &a, &ManualInput { konto: Some("kasse".into()), ..manual("privateinlage", today, "200.00", "Bareinlage") }).await.unwrap();
    assert_eq!((dep.soll_konto.as_str(), dep.haben_konto.as_str()), ("1000", "1890"));
    let tr = post_manual(db, &a, &ManualInput { von: Some("bank".into()), nach: Some("kasse".into()), ..manual("geldtransit", today, "30.00", "Bargeld abgehoben") }).await.unwrap();
    assert_eq!((tr.soll_konto.as_str(), tr.haben_konto.as_str(), tr.buchungsfall.as_str()), ("1000", "1200", "geldtransit"));
    // a wrong free booking, reversed
    let wrong = post_manual(db, &a, &ManualInput { soll: Some("4970".into()), haben: Some("1000".into()), ..manual("frei", today, "1.00", "Tippfehler") }).await.unwrap();
    let st = cancel_manual(db, &a, wrong.id, None, Some("falscher Betrag")).await.unwrap();
    assert_eq!((st.belegart.as_str(), st.soll_konto.as_str(), st.haben_konto.as_str(), st.storno_von_id), ("Storno", "1000", "4970", Some(wrong.id)));
    assert!(st.text.as_deref().is_some_and(|t| t.contains("falscher Betrag")));
    assert!(cancel_manual(db, &a, wrong.id, None, None).await.unwrap_err().to_string().contains("schon storniert"));
    assert!(cancel_manual(db, &a, st.id, None, None).await.is_err(), "a reversal is not reversed");
    assert!(cancel_manual(db, &a, fee.id, Some(today + chrono::Days::new(1)), None).await.unwrap_err().to_string().contains("Zukunft"));
    // never changed by SQL
    refused(db, &format!("UPDATE elager_buchung SET Text = 'x' WHERE ID = {}", fee.id), "unveränderbar").await;
    (fee.buchungsnr, fee.id)
}

/// The EÜR from test data, as the difference to before.
async fn euer_from_data(db: &Db, store: &Store, p: i64) {
    let a = actor();
    let today = crate::domain::today();
    let f = EuerFilter { jahr: Some(today.year()), ..Default::default() };
    let before = euer::report(db, &f).await.unwrap();
    let sup = p + 1;
    let owner = p + 2;
    db.execute_raw(&format!("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land) VALUES ({sup}, 'Bürohandel J3', 'Weg 3', '11111', 'Musterstadt', 'DE'), ({owner}, 'Inhaber J3', 'Weg 4', '11111', 'Musterstadt', 'DE')"))
        .await
        .unwrap();

    // an invoice: issued (nothing), paid partly with a fee, the rest with a cash discount
    let inv = create_draft(db, &a, &NewDraft { adr_id: Some(1), positionen: Some(vec![li("Reparatur J3", "100.00")]), ..Default::default() }).await.unwrap();
    issue(db, store, &a, inv).await.unwrap();
    let mid = euer::report(db, &f).await.unwrap();
    assert_eq!(mid.summe_einnahmen, before.summe_einnahmen, "a receivable is no income yet");
    let sheet0 = account_sheet(db, &SheetFilter { konto: "1400".into(), adr_id: Some(1), ..Default::default() }).await.unwrap();
    journal::record_payment(db, &a, inv, &journal::PaymentInput { am: Some(today), betrag: Some(d("60.00")), gebuehr: Some(d("1.50")), ..Default::default() }).await.unwrap();
    journal::record_payment(db, &a, inv, &journal::PaymentInput { am: Some(today), betrag: Some(d("38.00")), skonto: Some(d("2.00")), ..Default::default() }).await.unwrap();
    // personal account of the customer: the invoice is settled, running balance
    let sheet = account_sheet(db, &SheetFilter { konto: "1400".into(), adr_id: Some(1), ..Default::default() }).await.unwrap();
    assert_eq!(sheet.endsaldo, sheet0.endsaldo - d("100.00"));
    assert_eq!(sheet.adr_name.as_deref(), Some("Erika Mustermann"));
    assert_eq!(sheet.zeilen.last().map(|z| z.saldo), Some(sheet.endsaldo));
    assert_eq!(sheet.anfangssaldo + sheet.summe_soll - sheet.summe_haben, sheet.endsaldo);

    // incoming: released open and paid later; paid by bank at release; paid privately
    let open = inc::create(db, &a, &map(json!({ "adr_id": sup, "fremd_belegnr": format!("J3-{p}-1"), "belegdatum": today, "brutto": "50.00", "buchungsfall": "wareneingang" })), None, false)
        .await
        .unwrap();
    inc::release(db, &a, open.id).await.unwrap();
    let mid = euer::report(db, &f).await.unwrap();
    assert_eq!(mid.summe_ausgaben, before.summe_ausgaben + d("1.50"), "a payable is no expense yet (only the fee)");
    inc::record_payment(db, &a, open.id, &inc::PaymentInput { am: Some(today), ..Default::default() }).await.unwrap();
    let paid = inc::create(
        db,
        &a,
        &map(json!({ "adr_id": sup, "fremd_belegnr": format!("J3-{p}-2"), "belegdatum": today, "brutto": "7.00", "buchungsfall": "porto", "zahlungsart": "bank", "bezahlt_am": today })),
        None,
        false,
    )
    .await
    .unwrap();
    inc::release(db, &a, paid.id).await.unwrap();
    let private = inc::create(
        db,
        &a,
        &map(json!({ "adr_id": sup, "fremd_belegnr": format!("J3-{p}-3"), "belegdatum": today, "brutto": "12.34", "buchungsfall": "buerobedarf", "zahlungsart": "privat" })),
        None,
        false,
    )
    .await
    .unwrap();
    let booked = inc::release(db, &a, private.id).await.unwrap();
    // a contribution in kind: an expense at its release, no money flows
    let input = ownreceipt::Input {
        belegdatum: Some(today),
        adr_id: Some(owner),
        positionen: vec![ownreceipt::LineIn { bezeichnung: "Lötzinn J3".into(), menge: d("1"), einzelpreis: d("20.00"), ..Default::default() }],
        ..Default::default()
    };
    let files = vec![NewFile { name: "bon.pdf".into(), bytes: format!("%PDF-1.4 J3 {p}").into_bytes() }];
    let dep = ownreceipt::create(db, store, &a, inc::KIND_DEPOSIT, &input, files).await.unwrap();
    inc::release(db, &a, dep.id).await.unwrap();

    // manual: fee, private withdrawal and deposit, transit, a reversed slip, a correction
    let (fee_nr, _) = manual_bookings(db, p).await;
    let corr = post_manual(
        db,
        &a,
        &ManualInput { soll: Some("4910".into()), haben: Some("4930".into()), bezug: Some(booked.buchungen[0].clone()), ..manual("korrektur", today, "2.00", "Briefmarken") },
    )
    .await
    .unwrap();
    assert_eq!((corr.buchungsfall.as_str(), corr.text.as_deref()), ("korrektur", Some(format!("Korr. {}: Briefmarken", booked.buchungen[0]).as_str())));
    assert!(post_manual(db, &a, &ManualInput { soll: Some("4910".into()), haben: Some("4930".into()), bezug: Some(fee_nr.clone()), ..manual("korrektur", today, "1", &"x".repeat(55)) })
        .await
        .unwrap_err()
        .to_string()
        .contains("kürzen"));

    let e = euer::report(db, &f).await.unwrap();
    let delta = |art: &str, k: &str| amount(&e, art, k) - amount(&before, art, k);
    // income: what was paid (60 + 38), not the discount
    assert_eq!(delta(IN, "8195"), d("98.00"));
    assert_eq!(e.summe_einnahmen - before.summe_einnahmen, d("98.00"));
    // expense: 50 goods + 20 contribution, 7 + 2 postage, 12.34 − 2 office, fees 1.50 + 5
    assert_eq!(delta(OUT, "3200"), d("70.00"));
    assert_eq!(delta(OUT, "4910"), d("9.00"));
    assert_eq!(delta(OUT, "4930"), d("10.34"));
    assert_eq!(delta(OUT, "4970"), d("6.50"));
    assert_eq!(e.summe_ausgaben - before.summe_ausgaben, d("95.84"));
    assert_eq!(e.ergebnis, e.summe_einnahmen - e.summe_ausgaben);
    // private (+200 − 100) and transit are no income or expense
    assert_eq!(neutral(&e, "privat") - neutral(&before, "privat"), d("100.00"));
    assert!(e.nicht_erfasst.iter().any(|n| n.art == "geldtransit"));
    // the month of today carries the difference
    let m = journal::period(today);
    let mon = |x: &euer::Euer| x.monate.iter().find(|y| y.periode == m).map(|y| (y.einnahmen, y.ausgaben)).unwrap();
    assert_eq!((mon(&e).0 - mon(&before).0, mon(&e).1 - mon(&before).1), (d("98.00"), d("95.84")));
    // lines of the Anlage EÜR: by name, the tax adviser checks
    assert_eq!(e.hinweis, NOT_ADVICE);
    let porto = e.zeilen.iter().find(|z| z.zeile == "Porto" && z.art == OUT).map(|z| z.betrag);
    assert_eq!(porto, Some(amount(&e, OUT, "4910")));
    let small = e.zeilen.iter().find(|z| z.zeile.contains("Kleinunternehmer")).map(|z| z.betrag);
    assert_eq!(small, Some(amount(&e, IN, "8195")));
    let csv = euer::csv(&e);
    assert!(csv.starts_with('\u{feff}') && csv.contains(NOT_ADVICE) && csv.contains(";Porto;") && csv.contains("Summe Betriebseinnahmen"), "{csv}");

    // account sheet and trial balance
    let s = account_sheet(db, &SheetFilter { konto: "1800".into(), kontenrahmen: Some("SKR03".into()), ..Default::default() }).await.unwrap();
    assert_eq!((s.summe_soll, s.summe_haben, s.endsaldo, s.zeilen.len()), (d("100.00"), d("0.00"), d("100.00"), 1));
    let s = account_sheet(db, &SheetFilter { konto: "1800".into(), von: Some(today + chrono::Days::new(1)), ..Default::default() }).await.unwrap();
    assert_eq!((s.anfangssaldo, s.zeilen.len()), (d("100.00"), 0));
    assert!(account_sheet(db, &SheetFilter { konto: "1800".into(), von: Some(today), bis: Some(today - chrono::Days::new(1)), ..Default::default() }).await.is_err());
    let t = trial_balance(db, Some(m.as_str()), None).await.unwrap();
    assert_eq!(t.summe_soll, t.summe_haben, "double entry");
    let r = t.zeilen.iter().find(|r| r.konto == "1800" && r.kontenrahmen == "SKR03").unwrap();
    assert_eq!((r.anfangssaldo, r.soll, r.haben, r.endsaldo), (d("0.00"), d("100.00"), d("0.00"), d("100.00")));
    for r in &t.zeilen {
        assert_eq!(r.anfangssaldo + r.soll - r.haben, r.endsaldo, "{r:?}");
    }
    assert!(trial_balance(db, Some("2026-13"), None).await.is_err());
}

/// The period lock: gap-free forwards, final; a manual booking dated in a
/// locked month refused, an automatic one (late release) moved to the first
/// day of the first open month. Uses 2001 (the server suite locked 2001-02 in
/// `journal::tests::immutable`).
async fn period_lock(db: &Db, sup: i64) {
    let a = actor();
    // bookings in 2001-03 while open: a revenue (P&L) and a deposit
    let old = post_manual(db, &a, &ManualInput { soll: Some("4970".into()), haben: Some("1000".into()), ..manual("frei", date("2001-03-10"), "5.00", "Altbuchung") }).await.unwrap();
    post_manual(db, &a, &manual("privateinlage", date("2001-03-11"), "50.00", "Einlage alt")).await.unwrap();
    // revenue and expense start each year at 0, balance accounts carry
    let t = trial_balance(db, None, Some(2002)).await.unwrap();
    assert!(!t.zeilen.iter().any(|r| r.konto == "4970" && r.kontenrahmen == "SKR03"), "P&L starts at 0");
    assert!(t.zeilen.iter().any(|r| r.konto == "1890" && r.kontenrahmen == "SKR03" && r.anfangssaldo <= d("-50.00")));
    // the account sheet the same way (S3): from January 1 of the von year
    let sheet = |konto: &str, von: &str| SheetFilter { konto: konto.into(), kontenrahmen: Some("SKR03".into()), von: Some(date(von)), bis: Some(date("2002-12-31")), ..Default::default() };
    let s = account_sheet(db, &sheet("4970", "2002-03-01")).await.unwrap();
    assert_eq!((s.saldo_ab, s.anfangssaldo, s.endsaldo), (Some(date("2002-01-01")), d("0.00"), d("0.00")), "P&L starts at 0");
    let s = account_sheet(db, &sheet("4970", "2001-04-01")).await.unwrap();
    assert!(s.saldo_ab == Some(date("2001-01-01")) && s.anfangssaldo >= d("5.00"), "{s:?}");
    let s = account_sheet(db, &sheet("1890", "2002-03-01")).await.unwrap();
    assert!(s.saldo_ab.is_none() && s.anfangssaldo <= d("-50.00"), "balance accounts carry: {s:?}");
    let t = trial_balance(db, Some("2001-03"), None).await.unwrap();
    assert!(t.zeilen.iter().any(|r| r.konto == "4970" && r.soll >= d("5.00")));

    // the mode first
    let e = periods::lock(db, &a, "2001-03").await.unwrap_err();
    assert!(e.to_string().contains("Art der Festschreibung"), "{e}");
    let st = periods::status(db).await.unwrap();
    assert_eq!(st.naechste.as_deref(), Some("2001-03"));
    assert!(st.warnung.as_deref().is_some_and(|w| w.contains("Einstellungen")), "{:?}", st.warnung);
    sales_company::set_period_lock(db, &a, "manuell", None).await.unwrap();
    let st = periods::status(db).await.unwrap();
    assert!(st.naechste_moeglich);
    assert!(st.warnung.as_deref().is_some_and(|w| w.contains("älter als 2 Monate")), "{:?}", st.warnung);
    assert_eq!(st.offen_alt.first().map(String::as_str), Some("2001-03"));
    // summary before: what it means
    let s = periods::summary(db, "2001-03").await.unwrap();
    assert!(s.moeglich && s.buchungen >= 2 && s.summe >= d("55.00"), "{s:?}");
    assert!(!periods::summary(db, "2001-04").await.unwrap().moeglich);
    assert!(periods::summary(db, "2001-3").await.is_err());
    // the trigger: no gap, not forwards past the next
    refused(db, "INSERT INTO elager_periode (Periode, Festgeschrieben_Am, Festgeschrieben_Von) VALUES ('2001-04', '2001-05-01 00:00:00', 'test')", "lückenlos").await;
    let now = journal::period(crate::domain::today());
    let e = periods::lock(db, &a, &now).await.unwrap_err();
    assert!(e.to_string().contains("lückenlos") || e.to_string().contains("nicht abgelaufen"), "{e}");
    // locked
    let st = periods::lock(db, &a, "2001-03").await.unwrap();
    assert_eq!((st.letzte.as_deref(), st.naechste.as_deref()), (Some("2001-03"), Some("2001-04")));
    assert!(periods::lock(db, &a, "2001-03").await.unwrap_err().to_string().contains("schon festgeschrieben"));
    assert!(periods::lock(db, &a, "2001-06").await.unwrap_err().to_string().contains("lückenlos"));
    // no manual booking dated in it or before, no manual reversal dated in it
    let e = post_manual(db, &a, &manual("privateinlage", date("2001-03-20"), "1.00", "zu spät")).await.unwrap_err();
    assert!(e.to_string().contains("festgeschrieben"), "{e}");
    let e = post_manual(db, &a, &manual("privateinlage", date("2000-12-20"), "1.00", "zu spät")).await.unwrap_err();
    assert!(e.to_string().contains("festgeschrieben"), "{e}");
    let e = cancel_manual(db, &a, old.id, Some(date("2001-03-25")), None).await.unwrap_err();
    assert!(e.to_string().contains("festgeschrieben"), "{e}");
    // a late document (B1): released, booked on the first day of the first open month
    let late = inc::create(db, &a, &map(json!({ "adr_id": sup, "fremd_belegnr": format!("J3-{sup}-alt"), "belegdatum": "2001-03-05", "brutto": "3.00", "buchungsfall": "porto", "zahlungsart": "kasse", "bezahlt_am": "2001-03-05" })), None, false)
        .await
        .unwrap();
    let plan = inc::release_plan(db, late.id).await.unwrap();
    assert!(plan.warnungen.iter().any(|w| w.contains("festgeschriebenen Periode") && w.contains("01.04.2001") && w.contains("Beleg vom 05.03.2001")), "{:?}", plan.warnungen);
    let bd = periods::booking_date(db, date("2001-03-05")).await.unwrap();
    assert!(bd.gebucht_am == date("2001-04-01") && bd.hinweis.is_some(), "{bd:?}");
    assert!(periods::booking_date(db, date("2001-04-05")).await.unwrap().hinweis.is_none());
    let f2001 = EuerFilter { jahr: Some(2001), ..Default::default() };
    let before = euer::report(db, &f2001).await.unwrap();
    inc::release(db, &a, late.id).await.unwrap();
    let got = inc::get(db, late.id).await.unwrap();
    assert_eq!((got.status.as_str(), got.belegdatum), ("freigegeben", Some(date("2001-03-05"))), "the document keeps its date");
    let rows = db.query(&format!("SELECT Belegdatum, Text, Periode FROM elager_buchung WHERE Eingangsbeleg_ID = {}", late.id), &[]).await.unwrap();
    assert!(!rows.is_empty(), "booked");
    for r in &rows {
        assert_eq!(r.text("periode").as_deref(), Some("2001-04"));
        assert!(r.text("text").is_some_and(|t| t.contains("(Beleg vom 05.03.2001)") && t.chars().count() <= TEXT_MAX), "{r:?}");
    }
    // the EÜR counts the booking date: April, not the locked March
    let after = euer::report(db, &f2001).await.unwrap();
    let mon = |x: &euer::Euer, m: &str| x.monate.iter().find(|y| y.periode == m).map(|y| y.ausgaben).unwrap_or_default();
    assert_eq!(mon(&after, "2001-04") - mon(&before, "2001-04"), d("3.00"));
    assert_eq!(mon(&after, "2001-03"), mon(&before, "2001-03"));
    refused(
        db,
        "INSERT INTO elager_buchung (Buchungsnr, Belegdatum, Erfasst_Am, Soll_Konto, Haben_Konto, Kontenrahmen, Betrag, Buchungsfall, Belegart, Periode) \
         VALUES ('J3-SQL-1', '2001-03-28', '2026-01-01 10:00:00', '1000', '1890', 'SKR03', 1, 'privateinlage', 'Eigenbeleg', '2001-03')",
        "festgeschrieben",
    )
    .await;
    refused(db, "DELETE FROM elager_periode", "endgültig").await;
    // the month after is open
    post_manual(db, &a, &manual("privateinlage", date("2001-04-02"), "1.00", "Einlage April")).await.unwrap();
    // manual mode: nothing locks by itself; the mode is fixed
    assert!(periods::auto_lock_on(db, crate::domain::today()).await.unwrap().is_empty());
    assert!(sales_company::set_period_lock(db, &a, "automatisch", Some(10)).await.is_err());
}

/// A company version valid from 2000 (the suites set up one from 2020): the
/// period lock is tested in 2001.
async fn company_from_2000(db: &Db) {
    db.execute_raw(
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('2000-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'rechnung@example.org', '123/456/78901', 1, 14)",
    )
    .await
    .unwrap();
}

/// Everything on one database (`p`: project and address ids, new there).
pub(crate) async fn suite(db: &Db, store: &Store, p: i64) {
    company_from_2000(db).await;
    db.execute_raw(&format!("INSERT INTO projekt (ID, Bezeichnung) VALUES ({p}, 'Buchhaltung J3')")).await.unwrap();
    chart(db).await;
    euer_from_data(db, store, p).await;
    period_lock(db, p + 1).await;
}

pub(crate) async fn server_suite(db: &Db, store: &Store) {
    suite(db, store, 340).await;
}

#[tokio::test]
async fn ledger_on_sqlite() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    suite(&db, &store, 340).await;
}

/// Automatic mode (S1 of the review of #191): nothing before a first month is
/// locked by hand; then every month whose deadline has passed, in order, up
/// to a month with an incoming document still `neu` (the status says why).
#[tokio::test]
async fn automatic_period_lock() {
    let (_dir, db, _store) = crate::domain::projectresult::tests::setup().await;
    let a = actor();
    company_from_2000(&db).await;
    sales_company::set_period_lock(&db, &a, "automatisch", Some(10)).await.unwrap();
    post_manual(&db, &a, &manual("privateinlage", date("2001-02-10"), "5.00", "Einlage")).await.unwrap();
    post_manual(&db, &a, &manual("privateinlage", date("2001-03-10"), "5.00", "Einlage")).await.unwrap();
    // no month locked by hand yet: nothing, and the status says so
    assert!(periods::auto_lock_on(&db, date("2001-05-15")).await.unwrap().is_empty(), "not before a manual lock");
    let st = periods::status(&db).await.unwrap();
    assert!(st.auto_hinweis.as_deref().is_some_and(|h| h.contains("von Hand")), "{:?}", st.auto_hinweis);
    // the first month by hand, then the automatic run
    periods::lock(&db, &a, "2001-02").await.unwrap();
    assert_eq!(periods::auto_lock_on(&db, date("2001-05-15")).await.unwrap(), vec!["2001-03".to_string(), "2001-04".to_string()]);
    assert!(periods::auto_lock_on(&db, date("2001-05-15")).await.unwrap().is_empty());
    let e = post_manual(&db, &a, &manual("privateinlage", date("2001-04-30"), "5.00", "Einlage")).await.unwrap_err();
    assert!(e.to_string().contains("festgeschrieben"), "{e}");
    let locked = count(&db, "SELECT COUNT(*) FROM elager_periode WHERE Festgeschrieben_Von = 'ElageR (automatisch)'").await;
    assert_eq!(locked, 2);
    // an incoming document still new in 2001-05 stops the run there
    let doc = inc::create(&db, &a, &map(json!({ "lieferant_name": "Bürohandel", "belegdatum": "2001-05-20", "brutto": "4.00", "buchungsfall": "porto" })), None, false).await.unwrap();
    assert!(periods::auto_lock_on(&db, date("2001-07-15")).await.unwrap().is_empty(), "blocked by the new document");
    let st = periods::status(&db).await.unwrap();
    assert!(st.auto_hinweis.as_deref().is_some_and(|h| h.contains("2001-05") && h.contains("neu")), "{:?}", st.auto_hinweis);
    // done with it: the run goes on
    inc::discard(&db, &a, doc.id).await.unwrap();
    assert_eq!(periods::auto_lock_on(&db, date("2001-07-15")).await.unwrap(), vec!["2001-05".to_string(), "2001-06".to_string()]);
}

/// The import of a mapping CSV puts an account the chart lacks into it (K5).
#[tokio::test]
async fn mapping_import_adds_the_account_to_the_chart() {
    let (_dir, db, _store) = crate::domain::projectresult::tests::setup().await;
    let a = actor();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto = '49999'").await, 0);
    let csv = "Kontenrahmen;Buchungsfall;Konto;Bezeichnung\nSKR03;gwg;49999;GWG Sonderkonto\n";
    sales_company::import_accounts(&db, &a, csv, true, false).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto = '49999' AND Quelle = 'zuordnung'").await, 1);
    // again: nothing twice
    sales_company::import_accounts(&db, &a, csv, true, false).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto = '49999'").await, 1);
}

#[test]
fn chart_csv_parses_and_refuses() {
    let rows = parse_chart_csv("# x\nKontenrahmen;Konto;Bezeichnung;Typ;Klasse;EUER_Zeile;Quelle\nSKR03;4910;Porto;aufwand;4;;gnucash\n").unwrap();
    assert_eq!(rows[0].typ.as_deref(), Some("aufwand"));
    assert!(parse_chart_csv("Kontenrahmen;Konto\nSKR03;4910\nSKR03;4910\n").is_err(), "twice");
    assert!(parse_chart_csv("Kontenrahmen;Konto;Typ\nSKR03;4910;teuer\n").is_err(), "type");
    assert!(parse_chart_csv("Kontenrahmen;Konto\nSKR03;49x\n").is_err(), "number");
    // the built-in charts: the accounts of the mapping are in, with the mapping's designation
    let all = builtin_chart();
    let get = |c: &str, k: &str| all.iter().find(|r| r.kontenrahmen == c && r.konto == k).and_then(|r| r.bezeichnung.clone());
    assert_eq!(get("SKR03", "1210").as_deref(), Some("PayPal (eigenes Finanzkonto wie ein Bankkonto)"));
    assert_eq!(get("SKR04", "1810").map(|b| b.starts_with("PayPal")), Some(true));
    assert!(get("SKR03", "8195").is_some() && get("SKR04", "4185").is_some());
    assert!(get("SKR03", "1890").is_some() && get("SKR04", "2180").is_some());
    assert!(all.iter().filter(|r| r.kontenrahmen == "SKR04").count() > 1000);
}

#[test]
fn period_ranges() {
    assert_eq!(period_range(Some("2024-02"), None).unwrap(), (date("2024-02-01"), date("2024-02-29")));
    assert_eq!(period_range(None, Some(2023)).unwrap(), (date("2023-01-01"), date("2023-12-31")));
    assert!(period_range(Some("2024-2"), None).is_err());
    assert_eq!(month_end(date("2023-12-05")), date("2023-12-31"));
}

/// Upgrade v37 → v38 on SQLite: the chart table comes with the built-in
/// accounts and the case `privatentnahme` once; a second upgrade adds what is
/// missing and never changes an existing account.
#[tokio::test]
async fn upgrade_adds_the_chart() {
    use crate::db::{ddl, ddl_ledger};
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    db.execute_raw("DROP TABLE elager_konto").await.unwrap();
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Buchungsfall = 'privatentnahme'").await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}'", ddl_ledger::CASES_V38)).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 37 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(37));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    let n = count(&db, "SELECT COUNT(*) FROM elager_konto").await;
    assert_eq!(n, builtin_chart().len() as i64);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall = 'privatentnahme'").await, 2);
    // again: a removed account comes back, a changed one stays, a removed case does not
    db.execute_raw("UPDATE elager_konto SET EUER_Zeile = 'Porto' WHERE Kontenrahmen = 'SKR03' AND Konto = '4910'").await.unwrap();
    db.execute_raw("DELETE FROM elager_konto WHERE Kontenrahmen = 'SKR04' AND Konto = '1810'").await.unwrap();
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'privatentnahme'").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 37 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto").await, n);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto = '4910' AND EUER_Zeile = 'Porto'").await, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall = 'privatentnahme'").await, 1, "the user's removal stays");
    assert!(journal::has_project(&*db.schema().await));
}
