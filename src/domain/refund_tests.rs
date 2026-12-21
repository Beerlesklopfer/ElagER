// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Open points 10, 11, 14 and 19 of docs/BUCHHALTUNG.md on SQLite and –
//! through `invoice::tests::server_suite`, CI job "Verkaufstabellen" – on
//! PostgreSQL and MariaDB: a customer's credit refunded (cancelled paid
//! invoice, over-payment) and the refund reversed; a supplier's credit note
//! (type 381) released with and without its original, refunded, refused when
//! paid privately; an over-payment to a supplier and its refund; the EÜR as
//! the difference this data makes (cash principle); credit notes and manual
//! bookings with a project in the result per project. Runs after the ledger
//! suite in a shared database: today's dates, own addresses and project.
//! Invented data.

use super::*;
use crate::domain::euer::{self, Filter as EuerFilter};
use crate::domain::incoming::{self as inc};
use crate::domain::invoice::{cancel, create_draft, issue, LineInput, NewDraft, Store};
use crate::domain::ledger::{cancel_manual, post_manual, ManualInput};
use crate::domain::projectresult::{self, Filter as ResultFilter};
use serde_json::{json, Map, Value as J};
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn map(v: J) -> Map<String, J> {
    v.as_object().unwrap().clone()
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

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

fn err<T: std::fmt::Debug>(r: Result<T>, what: &str) {
    let e = r.expect_err(&format!("must be refused: {what}"));
    assert!(e.to_string().contains(what), "{what}: {e}");
}

async fn invoice(db: &Db, store: &Store, preis: &str) -> i64 {
    let id = create_draft(db, &actor(), &NewDraft { adr_id: Some(1), positionen: Some(vec![li("Erstattungstest", preis)]), ..Default::default() }).await.unwrap();
    issue(db, store, &actor(), id).await.unwrap();
    id
}

/// Point 10: the customer's credit refunded.
async fn customer(db: &Db, store: &Store) -> Decimal {
    let a = actor();
    let today = crate::domain::today();
    // a paid, then cancelled invoice: credit 100
    let inv = invoice(db, store, "100.00").await;
    err(refund(db, &a, inv, &RefundInput::default()).await, "kein Guthaben");
    record_payment(db, &a, inv, &PaymentInput { am: Some(today), ..Default::default() }).await.unwrap();
    let gs = cancel(db, store, &a, inv).await.unwrap();
    assert_eq!(invoice_balance(db, inv).await.unwrap(), Some((d("-100.00"), d("100.00"))));
    let item = open_items(db, Some(1)).await.unwrap().into_iter().find(|o| o.rechnung_id == inv).expect("credit is an open item");
    assert_eq!(item.saldo, d("-100.00"));
    // refusals
    err(refund(db, &a, gs.id, &RefundInput::default()).await, "keine Rechnung");
    err(refund(db, &a, inv, &RefundInput { betrag: Some(d("150.00")), ..Default::default() }).await, "größer als das Guthaben");
    err(refund(db, &a, inv, &RefundInput { betrag: Some(d("-1")), ..Default::default() }).await, "größer als 0");
    err(refund(db, &a, inv, &RefundInput { am: Some(today + chrono::Days::new(1)), ..Default::default() }).await, "Zukunft");
    err(refund(db, &a, inv, &RefundInput { konto: Some("kasse".into()), bankkonto_id: Some(1), ..Default::default() }).await, "Bankkonto nur");
    err(refund(db, &a, inv, &RefundInput { konto: Some("sparstrumpf".into()), ..Default::default() }).await, "sparstrumpf");
    // partly by bank, the rest in cash
    let r = refund(db, &a, inv, &RefundInput { betrag: Some(d("40.00")), ..Default::default() }).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), (invoice::CANCELLED, d("-60.00")));
    let r = refund(db, &a, inv, &RefundInput { konto: Some("kasse".into()), ..Default::default() }).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), (invoice::CANCELLED, d("0.00")));
    assert!(!open_items(db, Some(1)).await.unwrap().iter().any(|o| o.rechnung_id == inv), "settled");
    err(refund(db, &a, inv, &RefundInput::default()).await, "kein Guthaben");
    // the refund: receivables to money, the customer's address
    let rows = invoice_bookings(db, inv).await.unwrap();
    let recv = rows.iter().find(|b| b.belegart == KIND_INVOICE).unwrap().soll_konto.clone();
    let last = rows.iter().rev().find(|b| b.belegart == KIND_PAYMENT && b.text.as_deref().is_some_and(|t| t.starts_with("Erstattung"))).unwrap().clone();
    assert_eq!((last.soll_konto.as_str(), last.buchungsfall.as_str(), last.betrag, last.adr_id), (recv.as_str(), CASH, d("60.00"), Some(1)));
    // reversed: the credit is back
    let r = cancel_payment(db, &a, last.id, None).await.unwrap();
    assert_eq!(r.saldo, d("-60.00"));
    let mirror = invoice_bookings(db, inv).await.unwrap().into_iter().find(|b| b.storno_von_id == Some(last.id)).unwrap();
    assert!(mirror.text.as_deref().unwrap_or_default().starts_with("Storno Erstattung"), "{:?}", mirror.text);
    err(cancel_payment(db, &a, last.id, None).await, "schon storniert");
    assert_eq!(invoice_balance(db, inv).await.unwrap().map(|x| x.0), Some(d("-60.00")));

    Box::pin(customer_overpayment(db, store)).await;
    // income: 100 − 40 (the 60 reversed) and 80 − 30
    d("110.00")
}

/// Point 10 with an over-payment: 80 on 50, 30 refunded; the payment reversed with a warning.
async fn customer_overpayment(db: &Db, store: &Store) {
    let a = actor();
    // an over-payment: 80 on 50, 30 back; the invoice stays paid
    let over = invoice(db, store, "50.00").await;
    let r = record_payment(db, &a, over, &PaymentInput { betrag: Some(d("80.00")), ..Default::default() }).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), (invoice::PAID, d("-30.00")));
    let r = refund(db, &a, over, &RefundInput::default()).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), (invoice::PAID, d("0.00")));
    // the payment reversed while its refund stays: a warning; then both reversed and paid again
    let rows = invoice_bookings(db, over).await.unwrap();
    let pay = rows.iter().find(|b| b.belegart == KIND_PAYMENT && b.haben_konto == rows[0].soll_konto).unwrap().id;
    let back = rows.iter().find(|b| b.belegart == KIND_PAYMENT && b.soll_konto == rows[0].soll_konto).unwrap().id;
    let r = cancel_payment(db, &a, pay, None).await.unwrap();
    assert!(r.warnungen.iter().any(|w| w.contains("Erstattung")), "{:?}", r.warnungen);
    let r = cancel_payment(db, &a, back, None).await.unwrap();
    assert!(r.warnungen.is_empty(), "{:?}", r.warnungen);
    assert_eq!(r.saldo, d("50.00"));
    let r = record_payment(db, &a, over, &PaymentInput::default()).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), (invoice::PAID, d("0.00")));
}

/// Points 11 and 14: credit notes, over-payment, refunds received. Returns
/// the change of the expenses. Split into boxed parts: one async fn this long
/// needs a stack frame of its own size in a debug build (CI: stack overflow).
async fn supplier(db: &Db, p: i64) -> Decimal {
    let (sup, other) = (p + 1, p + 2);
    db.execute_raw(&format!(
        "INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land) VALUES ({sup}, 'Bauteilhandel Gutschrift', 'Weg 1', '11111', 'Musterstadt', 'DE'), ({other}, 'Anderer Handel', 'Weg 2', '11111', 'Musterstadt', 'DE')"
    ))
    .await
    .unwrap();
    let orig = Box::pin(credit_note(db, p)).await;
    Box::pin(credit_limits(db, p, orig)).await;
    Box::pin(credit_on_open_original(db, p)).await;
    Box::pin(credit_race(db, p)).await;
    Box::pin(credit_refused_cases(db, p)).await;
    Box::pin(overpayment(db, p)).await;
    // expenses: 119 − 19, −10, 35 − 5 (reversed, then 30), 5 paid privately (counts at its release)
    d("125.00")
}

fn nr(p: i64, s: &str) -> String {
    format!("RF{p}-{s}")
}

/// A new incoming document from `fields`.
async fn doc(db: &Db, fields: J) -> inc::IncomingDoc {
    inc::create(db, &actor(), &map(fields), None, false).await.unwrap()
}

/// The original paid, a credit note with reference released and refunded; returns the original.
async fn credit_note(db: &Db, p: i64) -> i64 {
    let a = actor();
    let today = crate::domain::today();
    let (sup, other) = (p + 1, p + 2);
    // the original: material for the project, released and paid
    let orig = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "1"), "belegdatum": today, "brutto": "119.00", "buchungsfall": "wareneingang", "projekt_id": p })).await;
    let rel = inc::release(db, &a, orig.id).await.unwrap();
    assert_eq!(rel.saldo, Some(d("119.00")));
    inc::record_payment(db, &a, orig.id, &inc::PaymentInput { am: Some(today), ..Default::default() }).await.unwrap();

    // the reference: only with 381, never a credit note, never a document of another supplier
    let bad = inc::create(db, &a, &map(json!({ "adr_id": sup, "fremd_belegnr": nr(p, "X"), "brutto": "1.00", "buchungsfall": "wareneingang", "bezug_id": orig.id })), None, false).await;
    err(bad, "381");
    err(inc::create(db, &a, &map(json!({ "adr_id": sup, "belegtyp": "999", "brutto": "1.00" })), None, false).await, "380");
    let theirs = doc(db, json!({ "adr_id": other, "fremd_belegnr": nr(p, "O"), "belegdatum": today, "brutto": "5.00", "buchungsfall": "porto" })).await;
    inc::release(db, &a, theirs.id).await.unwrap();
    let bad = inc::create(db, &a, &map(json!({ "adr_id": sup, "belegtyp": "381", "brutto": "1.00", "buchungsfall": "porto", "bezug_id": theirs.id })), None, false).await;
    err(bad, "anderen Lieferanten");

    // the credit note: payables to expense, the project of the original; a credit with the supplier
    let gs = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "GS1"), "belegdatum": today, "brutto": "19.00", "buchungsfall": "wareneingang", "belegtyp": "381", "bezug_id": orig.id })).await;
    assert!(gs.gutschrift);
    assert_eq!((gs.bezug_id, gs.projekt_id), (Some(orig.id), Some(p)));
    assert_eq!(inc::get(db, gs.id).await.unwrap().bezug_belegnr.as_deref(), Some(orig.belegnr.as_str()));
    let again = inc::create(db, &a, &map(json!({ "adr_id": sup, "belegtyp": "381", "brutto": "1.00", "buchungsfall": "wareneingang", "bezug_id": gs.id })), None, false).await;
    err(again, "Gutschrift");
    let orig_rows = inc::get(db, orig.id).await.unwrap().buchungen;
    let release_of_orig = orig_rows.iter().find(|b| b.belegart == KIND_INVOICE).unwrap();
    let plan = inc::release_plan(db, gs.id).await.unwrap();
    assert!(plan.gutschrift);
    assert_eq!((plan.soll_konto.as_str(), plan.haben_konto.as_str()), (release_of_orig.haben_konto.as_str(), release_of_orig.soll_konto.as_str()));
    let b = inc::release(db, &a, gs.id).await.unwrap();
    assert_eq!(b.saldo, Some(d("-19.00")));
    let g = inc::get(db, gs.id).await.unwrap();
    assert_eq!(g.buchungen[0].belegart, KIND_CREDIT);
    let open = inc::open_payables(db, Some(sup)).await.unwrap();
    let row = open.iter().find(|o| o.eingangsbeleg_id == gs.id).expect("credit in the open payables");
    assert!(row.gutschrift && row.saldo == d("-19.00"));
    // a credit note is not paid, and its reference is fixed now
    err(inc::record_payment(db, &a, gs.id, &inc::PaymentInput::default()).await, "Gutschrift");
    assert!(inc::update(db, &a, gs.id, &map(json!({ "bezug_id": null }))).await.is_err());
    // the supplier refunds it
    err(inc::record_refund(db, &a, gs.id, &inc::RefundInput { betrag: Some(d("20.00")), ..Default::default() }).await, "größer als das Guthaben");
    err(inc::record_refund(db, &a, gs.id, &inc::RefundInput { am: Some(today + chrono::Days::new(1)), ..Default::default() }).await, "Zukunft");
    let r = inc::record_refund(db, &a, gs.id, &inc::RefundInput::default()).await.unwrap();
    assert_eq!(r.saldo, Some(d("0.00")));
    err(inc::record_refund(db, &a, gs.id, &inc::RefundInput::default()).await, "kein Guthaben");
    let refund_row = inc::get(db, gs.id).await.unwrap().buchungen.into_iter().find(|b| b.belegart == KIND_PAYMENT).unwrap();
    assert_eq!((refund_row.haben_konto.as_str(), refund_row.buchungsfall.as_str()), (release_of_orig.haben_konto.as_str(), BANK));
    // reversed and booked again
    let r = inc::cancel_payment(db, &a, refund_row.id, None).await.unwrap();
    assert_eq!(r.saldo, Some(d("-19.00")));
    let g = inc::get(db, gs.id).await.unwrap();
    assert!(g.buchungen.iter().any(|b| b.storno_von_id == Some(refund_row.id) && b.text.as_deref().is_some_and(|t| t.starts_with("Storno Erstattung"))));
    inc::record_refund(db, &a, gs.id, &inc::RefundInput { konto: Some("kasse".into()), ..Default::default() }).await.unwrap();
    assert_eq!(inc::get(db, gs.id).await.unwrap().saldo, Some(d("0.00")));
    orig.id
}

/// More credit than the original, a credit note paid privately, one refunded at once.
async fn credit_limits(db: &Db, p: i64, orig: i64) {
    let a = actor();
    let today = crate::domain::today();
    let sup = p + 1;
    // more credit than the original: refused
    let gs2 = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "GS2"), "belegdatum": today, "brutto": "101.00", "buchungsfall": "wareneingang", "belegtyp": "381", "bezug_id": orig })).await;
    err(inc::release(db, &a, gs2.id).await, "mehr als der Beleg");
    inc::discard(db, &a, gs2.id).await.unwrap();

    // paid privately: not guessed, refused
    let private = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "GSP"), "belegdatum": today, "brutto": "5.00", "buchungsfall": "buerobedarf", "belegtyp": "381", "zahlungsart": "privat", "bezahlt_am": today })).await;
    err(inc::release(db, &a, private.id).await, "Steuerberater");
    assert_eq!(inc::get(db, private.id).await.unwrap().status, inc::NEW);
    inc::discard(db, &a, private.id).await.unwrap();

    // refunded at once (paid at release): money to expense
    let cash = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "GSB"), "belegdatum": today, "brutto": "10.00", "buchungsfall": "buerobedarf", "belegtyp": "381", "zahlungsart": "bank", "bezahlt_am": today })).await;
    inc::release(db, &a, cash.id).await.unwrap();
    let g = inc::get(db, cash.id).await.unwrap();
    assert_eq!((g.saldo, g.bezahlt), (Some(d("0.00")), Some(d("-10.00"))));
    assert_eq!((g.buchungen.len(), g.buchungen[0].belegart.as_str(), g.buchungen[0].buchungsfall.as_str()), (1, KIND_CREDIT, "buerobedarf"));
    // the refund at release is no payment: no "last payment" shown
    assert_eq!((g.letzte_zahlung_am, g.letzte_zahlung_konto), (None, None));
}

/// A credit note on an open original: warning, the order taken over, the original cancelled.
async fn credit_on_open_original(db: &Db, p: i64) {
    let a = actor();
    let today = crate::domain::today();
    let sup = p + 1;
    // a credit note on an open original: a warning, nothing offset
    db.execute_raw(&format!("INSERT INTO elager_bestellung (Nummer, Status, Datum, Adr_ID) VALUES ('BE{p}-R', 'Entwurf', '2025-03-01', {sup})")).await.unwrap();
    let order = db.scalar(&format!("SELECT ID FROM elager_bestellung WHERE Nummer = 'BE{p}-R'"), &[]).await.unwrap().as_i64().unwrap();
    let orig2 = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "2"), "belegdatum": today, "brutto": "50.00", "buchungsfall": "buerobedarf", "bestellung_id": order })).await;
    inc::release(db, &a, orig2.id).await.unwrap();
    let gs3 = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "GS3"), "belegdatum": today, "brutto": "20.00", "buchungsfall": "buerobedarf", "belegtyp": "381", "bezug_id": orig2.id })).await;
    let g = inc::get(db, gs3.id).await.unwrap();
    assert!(g.warnungen.iter().any(|w| w.contains("verrechnet")), "{:?}", g.warnungen);
    inc::release(db, &a, gs3.id).await.unwrap();
    assert_eq!(inc::get(db, orig2.id).await.unwrap().saldo, Some(d("50.00")));
    assert_eq!(inc::get(db, gs3.id).await.unwrap().saldo, Some(d("-20.00")));
    assert_eq!(gs3.bestellung_id, Some(order), "the credit note takes the original's order");
    // the original cancelled: its credit notes stay, said before and after
    let o = inc::get(db, orig2.id).await.unwrap();
    assert!(o.warnungen.iter().any(|w| w.contains(&gs3.belegnr)), "{:?}", o.warnungen);
    let c = inc::cancel(db, &a, orig2.id, None).await.unwrap();
    assert!(c.warnungen.iter().any(|w| w.contains(&gs3.belegnr)), "{:?}", c.warnungen);
    assert_eq!(inc::get(db, gs3.id).await.unwrap().status, inc::RELEASED);
    // fixed after the release, also for direct SQL
    let e = db.execute_raw(&format!("UPDATE elager_eingangsbeleg SET Bezug_ID = NULL WHERE ID = {}", gs3.id)).await;
    assert!(e.is_err(), "the trigger keeps the reference");
}

/// Two credit notes released at the same time: together never more than the original.
async fn credit_race(db: &Db, p: i64) {
    let a = actor();
    let today = crate::domain::today();
    let sup = p + 1;
    // two credit notes released at the same time: together never more than the original
    let orig4 = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "4"), "belegdatum": today, "brutto": "100.00", "buchungsfall": "buerobedarf" })).await;
    inc::release(db, &a, orig4.id).await.unwrap();
    let c1 = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "GS4a"), "belegdatum": today, "brutto": "60.00", "buchungsfall": "buerobedarf", "belegtyp": "381", "bezug_id": orig4.id })).await;
    let c2 = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "GS4b"), "belegdatum": today, "brutto": "60.00", "buchungsfall": "buerobedarf", "belegtyp": "381", "bezug_id": orig4.id })).await;
    // boxed: two release futures side by side stay off the stack
    let (r1, r2) = tokio::join!(Box::pin(inc::release(db, &a, c1.id)), Box::pin(inc::release(db, &a, c2.id)));
    let won = [&r1, &r2].iter().filter(|r| r.is_ok()).count();
    assert!(won <= 1, "both released: {r1:?} {r2:?}");
    // the one left over (a lost race, or busy) is refused by the sum
    let (first, second) = if r1.is_ok() || r2.is_err() { (c1.id, c2.id) } else { (c2.id, c1.id) };
    if won == 0 {
        inc::release(db, &a, first).await.unwrap();
    }
    err(inc::release(db, &a, second).await, "mehr als der Beleg");
    let released = count(db, &format!("SELECT COUNT(*) FROM elager_eingangsbeleg WHERE Bezug_ID = {} AND Status = 'freigegeben'", orig4.id)).await;
    assert_eq!(released, 1);
}

/// A privately paid original; the type code of an e-invoice.
async fn credit_refused_cases(db: &Db, p: i64) {
    let a = actor();
    let today = crate::domain::today();
    let sup = p + 1;
    // a privately paid original: a credit note on it is not guessed
    let priv_orig = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "P"), "belegdatum": today, "brutto": "5.00", "buchungsfall": "buerobedarf", "zahlungsart": "privat", "bezahlt_am": today })).await;
    inc::release(db, &a, priv_orig.id).await.unwrap();
    let on_priv = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "GSPO"), "belegdatum": today, "brutto": "1.00", "buchungsfall": "buerobedarf", "belegtyp": "381", "bezug_id": priv_orig.id })).await;
    err(inc::release(db, &a, on_priv.id).await, "Steuerberater");
    inc::discard(db, &a, on_priv.id).await.unwrap();

    // the type code of an e-invoice stays
    let ubl = crate::domain::einvoice_read::tests::UBL.replace("2026-0815", &nr(p, "X1"));
    let e = inc::create(db, &a, &map(json!({ "belegtyp": "381" })), Some(inc::NewFile { name: "r.xml".into(), bytes: ubl.clone().into_bytes() }), true).await;
    err(e, "nicht änderbar");
    let x = inc::create(db, &a, &map(json!({})), Some(inc::NewFile { name: "r.xml".into(), bytes: ubl.into_bytes() }), true).await.unwrap();
    assert_eq!(x.belegtyp.as_deref(), Some("380"));
    err(inc::update(db, &a, x.id, &map(json!({ "belegtyp": "381" }))).await, "nicht änderbar");
    inc::discard(db, &a, x.id).await.unwrap();
}

/// Point 14: over-payment, its refund, warnings, the refund date.
async fn overpayment(db: &Db, p: i64) {
    let a = actor();
    let today = crate::domain::today();
    let sup = p + 1;
    // point 14: an over-payment only when asked for; the rest comes back
    let over = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "3"), "belegdatum": today, "brutto": "30.00", "buchungsfall": "buerobedarf" })).await;
    inc::release(db, &a, over.id).await.unwrap();
    err(inc::record_payment(db, &a, over.id, &inc::PaymentInput { betrag: Some(d("35.00")), ..Default::default() }).await, "Überzahlung");
    let r = inc::record_payment(db, &a, over.id, &inc::PaymentInput { betrag: Some(d("35.00")), ueberzahlung: true, ..Default::default() }).await.unwrap();
    assert_eq!(r.saldo, Some(d("-5.00")));
    let row = inc::open_payables(db, Some(sup)).await.unwrap().into_iter().find(|o| o.eingangsbeleg_id == over.id).expect("credit with the supplier");
    assert_eq!((row.saldo, row.bezahlt, row.gutschrift), (d("-5.00"), Some(d("35.00")), false));
    err(inc::record_payment(db, &a, over.id, &inc::PaymentInput::default()).await, "bezahlt");
    err(inc::record_payment(db, &a, over.id, &inc::PaymentInput { betrag: Some(d("1.00")), ueberzahlung: true, ..Default::default() }).await, "bezahlt");
    let r = inc::record_refund(db, &a, over.id, &inc::RefundInput::default()).await.unwrap();
    assert_eq!(r.saldo, Some(d("0.00")));
    assert_eq!(inc::get(db, over.id).await.unwrap().bezahlt, Some(d("30.00")));
    // the payment reversed while its refund stays: a warning; then both reversed and paid again
    let rows = inc::get(db, over.id).await.unwrap().buchungen;
    let v = rows[0].haben_konto.clone();
    let pay = rows.iter().find(|b| b.belegart == KIND_PAYMENT && b.soll_konto == v).unwrap().id;
    let back = rows.iter().find(|b| b.belegart == KIND_PAYMENT && b.haben_konto == v).unwrap().id;
    let r = inc::cancel_payment(db, &a, pay, None).await.unwrap();
    assert!(r.warnungen.iter().any(|w| w.contains("Erstattung")), "{:?}", r.warnungen);
    let r = inc::cancel_payment(db, &a, back, None).await.unwrap();
    assert!(r.warnungen.is_empty(), "{:?}", r.warnungen);
    assert_eq!(r.saldo, Some(d("30.00")));
    inc::record_payment(db, &a, over.id, &inc::PaymentInput::default()).await.unwrap();

    // a refund not before the document's last booking
    let early = (today - chrono::Days::new(10)).max(NaiveDate::from_ymd_opt(today.year(), 1, 1).unwrap());
    if early < today {
        let late = doc(db, json!({ "adr_id": sup, "fremd_belegnr": nr(p, "5"), "belegdatum": early, "brutto": "10.00", "buchungsfall": "porto" })).await;
        inc::release(db, &a, late.id).await.unwrap();
        inc::record_payment(db, &a, late.id, &inc::PaymentInput { betrag: Some(d("12.00")), ueberzahlung: true, ..Default::default() }).await.unwrap();
        err(inc::record_refund(db, &a, late.id, &inc::RefundInput { am: Some(early), ..Default::default() }).await, "letzten Buchung");
        inc::record_refund(db, &a, late.id, &inc::RefundInput::default()).await.unwrap();
        // cancelled as a whole: the refund is named as such
        let c = inc::cancel(db, &a, late.id, None).await.unwrap();
        assert_eq!(c.saldo, Some(d("0.00")));
        let texts: Vec<String> = inc::get(db, late.id).await.unwrap().buchungen.into_iter().filter_map(|b| b.text).collect();
        assert!(texts.iter().any(|t| t.starts_with("Storno Erstattung")), "{texts:?}");
        assert!(texts.iter().any(|t| t.starts_with("Storno Zahlung")), "{texts:?}");
    }
}

/// Point 19 and the credit note in the result per project.
async fn project_result(db: &Db, p: i64) {
    let a = actor();
    let today = crate::domain::today();
    let m = |soll: &str, haben: &str, betrag: &str, text: &str| ManualInput {
        vorlage: Some("frei".into()),
        belegdatum: Some(today),
        betrag: Some(d(betrag)),
        text: Some(text.into()),
        soll: Some(soll.into()),
        haben: Some(haben.into()),
        projekt_id: Some(p),
        ..Default::default()
    };
    let fee = post_manual(db, &a, &m("4970", "1200", "5.00", "Gebühr Projekt")).await.unwrap();
    let income = post_manual(db, &a, &m("1200", "8195", "30.00", "Anzahlung bar Projekt")).await.unwrap();
    let private = post_manual(db, &a, &m("1800", "1200", "7.00", "Privat mit Projekt")).await.unwrap();
    let r = projectresult::project(db, p, &ResultFilter::default()).await.unwrap();
    assert_eq!(r.erloese, d("30.00"));
    assert_eq!((r.aufwand_nach_art.material, r.aufwand_nach_art.sonstige), (d("100.00"), d("5.00")), "119 less the credit note 19; the fee");
    assert_eq!(r.aufwand, d("105.00"));
    let lines: Vec<(&str, i64)> = r.belege.iter().filter(|b| b.art == "buchung").map(|b| (b.art, b.id)).collect();
    assert_eq!(lines, vec![("buchung", fee.id), ("buchung", income.id)], "money and private accounts do not count");
    assert!(!r.belege.iter().any(|b| b.id == private.id && b.art == "buchung"));
    let credit = r.belege.iter().find(|b| b.art == "eingangsbeleg" && b.aufwand < Decimal::ZERO).expect("the credit note");
    assert_eq!((credit.aufwand, credit.bezahlt), (d("-19.00"), d("-19.00")));
    // the fee reversed: its reversal counts against it
    let back = cancel_manual(db, &a, fee.id, None, Some("falsches Projekt")).await.unwrap();
    let r = projectresult::project(db, p, &ResultFilter::default()).await.unwrap();
    assert_eq!((r.aufwand_nach_art.sonstige, r.aufwand), (d("0.00"), d("100.00")));
    let line = r.belege.iter().find(|b| b.art == "buchung" && b.id == fee.id).unwrap();
    assert_eq!(line.storno, vec![back.buchungsnr.clone()]);
    assert_eq!(r.ergebnis, d("-70.00"));
}

/// Everything; `p`: own project and addresses `p`, `p + 1`, `p + 2`.
pub(crate) async fn suite(db: &Db, store: &Store, p: i64) {
    let today = crate::domain::today();
    db.execute_raw(&format!("INSERT INTO projekt (ID, Bezeichnung) VALUES ({p}, 'Erstattungen')")).await.unwrap();
    let f = EuerFilter { jahr: Some(today.year()), ..Default::default() };
    let before = euer::report(db, &f).await.unwrap();
    let income = Box::pin(customer(db, store)).await;
    let after = euer::report(db, &f).await.unwrap();
    assert_eq!(after.summe_einnahmen, before.summe_einnahmen + income, "refunds reduce the income");
    assert_eq!(after.summe_ausgaben, before.summe_ausgaben);
    let expense = Box::pin(supplier(db, p)).await;
    let end = euer::report(db, &f).await.unwrap();
    assert_eq!(end.summe_ausgaben, after.summe_ausgaben + expense, "refunds reduce the expenses, credit notes without money do not count");
    assert_eq!(end.summe_einnahmen, after.summe_einnahmen);
    Box::pin(project_result(db, p)).await;
}

/// Called from `invoice::tests::server_suite` after the ledger suite.
pub(crate) async fn server_suite(db: &Db, store: &Store) {
    suite(db, store, 380).await;
}

#[tokio::test]
async fn refunds_on_sqlite() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    suite(&db, &store, 380).await;
}

/// v38 → v39: `Bezug_ID` comes to a table without it, the lock triggers with it; idempotent.
#[tokio::test]
async fn upgrade_adds_the_reference() {
    use crate::db::ddl;
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let triggers = "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'elager_eingangsbeleg'";
    let n = db.scalar(triggers, &[]).await.unwrap().as_i64().unwrap();
    assert!(n > 0);
    // a v38 table: the triggers naming the column go first
    for r in db.query("SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'elager_eingangsbeleg'", &[]).await.unwrap() {
        db.execute_raw(&format!("DROP TRIGGER {}", r.text("name").unwrap())).await.unwrap();
    }
    db.execute_raw("ALTER TABLE elager_eingangsbeleg DROP COLUMN Bezug_ID").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 38 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(!inc::has_reference(&*db.schema().await));
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(38));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert!(inc::has_reference(&*db.schema().await));
    assert_eq!(db.scalar(triggers, &[]).await.unwrap().as_i64(), Some(n));
    // again: nothing changes
    db.execute_raw("UPDATE elager_meta SET val = 38 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert!(inc::has_reference(&*db.schema().await));
    assert_eq!(db.scalar(triggers, &[]).await.unwrap().as_i64(), Some(n));
}
