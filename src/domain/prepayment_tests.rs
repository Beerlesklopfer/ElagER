// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Prepayments to suppliers (Vorkasse, v49) on SQLite and – through
//! `invoice::tests::server_suite`, CI job "Verkaufstabellen" – on PostgreSQL
//! and MariaDB: a payment before the document's date is booked on its day to
//! Geleistete Anzahlungen and reclassified (Verbindlichkeiten an Geleistete
//! Anzahlungen); a prepayment on an order is taken over by the release of the
//! supplier's document (order number, purchase order); partial invoices
//! using one prepayment (at most each document's gross, the rest open),
//! one use taken back, more than the document, reversal of the prepayment
//! and of the document, discard, assignments ending with the release or a
//! change of supplier, 60-character booking texts with multibyte names,
//! lock triggers. On SQLite only: EÜR timing (as of the period's end, fixed
//! assets), bank reconciliation and suggestions, upgrade; the order list
//! without a database. Invented data.

use super::*;
use crate::db::{crud, ddl, Row, Value};
use crate::domain::bank::{self, ConfirmInput, PartInput, PrepayRef, TemplateInput};
use crate::domain::incoming::{self as inc, PaymentInput, ReleaseOptions, PAY_CREDIT, PAY_PAID, PAY_PARTLY};
use crate::domain::we_re::tests::{fx, line_at, order, setup};
use crate::domain::{euer, orders};
use serde_json::{json, Map, Value as J};
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn day(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

fn map(v: J) -> Map<String, J> {
    v.as_object().unwrap().clone()
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

/// A document of `adr` (status neu, case wareneingang).
async fn doc(db: &Db, adr: i64, nr: &str, datum: &str, brutto: &str, auftrag: Option<&str>) -> inc::IncomingDoc {
    let mut f = json!({ "adr_id": adr, "fremd_belegnr": nr, "belegdatum": datum, "brutto": brutto, "buchungsfall": "wareneingang" });
    if let Some(a) = auftrag {
        f["lieferant_auftrag"] = J::from(a);
    }
    inc::create(db, &actor(), &map(f), None, false).await.unwrap()
}

/// A booking by number: accounts, day, document, case, text.
struct B {
    soll: String,
    haben: String,
    am: NaiveDate,
    beleg: Option<i64>,
    fall: String,
    text: String,
}

fn date_of(v: Option<&Value>) -> NaiveDate {
    match v {
        Some(Value::Date(d)) => *d,
        Some(Value::DateTime(t)) => t.date(),
        Some(Value::Text(t)) => day(&t[..10]),
        other => panic!("Belegdatum {other:?}"),
    }
}

async fn booking(db: &Db, nr: &str) -> B {
    let r: Row = db
        .query_one("SELECT Soll_Konto, Haben_Konto, Belegdatum, Eingangsbeleg_ID, Buchungsfall, Text FROM elager_buchung WHERE Buchungsnr = ?", &[Value::Text(nr.into())])
        .await
        .unwrap()
        .unwrap();
    B {
        soll: r.text("soll_konto").unwrap_or_default(),
        haben: r.text("haben_konto").unwrap_or_default(),
        am: date_of(r.get("belegdatum")),
        beleg: r.int("eingangsbeleg_id"),
        fall: r.text("buchungsfall").unwrap_or_default(),
        text: r.text("text").unwrap_or_default(),
    }
}

fn input(adr: i64, auftrag: &str, am: &str, betrag: &str, konto: &str) -> Input {
    Input { adr_id: Some(adr), lieferant_auftrag: Some(auftrag.into()), am: Some(day(am)), betrag: Some(d(betrag)), konto: Some(konto.into()), ..Default::default() }
}

/// Everything that runs on every backend (`tag` keeps the data apart).
pub(crate) async fn suite(db: &Db, tag: &str) {
    // boxed: each state machine on the heap (the server suite runs on a 2 MiB test thread)
    Box::pin(early_payment_on_a_released_document(db, tag)).await;
    Box::pin(order_first_then_the_document(db, tag)).await;
    Box::pin(over_payment_and_reversals(db, tag)).await;
    Box::pin(long_multibyte_texts(db, tag)).await;
    Box::pin(partial_invoices(db, tag)).await;
    Box::pin(assignments_end(db, tag)).await;
}

/// A released document paid before its date (Reichelt: PayPal 09.12.,
/// invoice 17.12.): Geleistete Anzahlungen an PayPal on 09.12., at once
/// Verbindlichkeiten an Geleistete Anzahlungen dated the release booking.
async fn early_payment_on_a_released_document(db: &Db, tag: &str) {
    let a = actor();
    let f = fx(db, &a, &format!("VK-A{tag}")).await;
    let x = doc(db, f.sup, &format!("VA-1{tag}"), "2025-12-17", "30.00", None).await;
    inc::release(db, &a, x.id).await.unwrap();
    let p = PaymentInput { am: Some(day("2025-12-09")), betrag: Some(d("10.00")), konto: Some("paypal".into()), text: Some(" PayPal Vorkasse ".into()), ..Default::default() };
    let r = inc::record_payment(db, &a, x.id, &p).await.unwrap();
    assert_eq!((r.saldo, r.buchungen.len()), (Some(d("20.00")), 2), "{r:?}");
    let pay = booking(db, &r.buchungen[0]).await;
    assert_eq!((pay.soll.as_str(), pay.haben.as_str(), pay.am, pay.beleg, pay.fall.as_str(), pay.text.as_str()), ("1510", "1210", day("2025-12-09"), None, "paypal", "PayPal Vorkasse"));
    let re = booking(db, &r.buchungen[1]).await;
    assert_eq!((re.soll.as_str(), re.haben.as_str(), re.am, re.beleg, re.fall.as_str()), ("1600", "1510", day("2025-12-17"), Some(x.id), CASE));
    let g = inc::get(db, x.id).await.unwrap();
    assert_eq!((g.zahlstatus.as_deref(), g.letzte_zahlung_am, g.letzte_zahlung_konto.as_deref()), (Some(PAY_PARTLY), Some(day("2025-12-09")), Some("paypal")));
    assert_eq!(g.vorkasse.len(), 1);
    assert_eq!((g.vorkasse[0].status.as_str(), g.vorkasse[0].anzahlungskonto.as_str(), g.vorkasse[0].verrechnet_am), (CLEARED, "1510", Some(day("2025-12-17"))));
    // a payment on or after the date stays a normal payment
    let r = inc::record_payment(db, &a, x.id, &PaymentInput { am: Some(day("2025-12-18")), ..Default::default() }).await.unwrap();
    assert_eq!((r.saldo, r.buchungen.len()), (Some(d("0.00")), 1));
    assert_eq!(booking(db, &r.buchungen[0]).await.soll, "1600");
    assert_eq!(inc::get(db, x.id).await.unwrap().zahlstatus.as_deref(), Some(PAY_PAID));
    // reversing the prepayment through its booking: the document is open by its amount again
    let c = inc::cancel_payment(db, &a, g.vorkasse[0].buchung_id, Some(day("2025-12-20"))).await.unwrap();
    assert_eq!((c.saldo, c.buchungen.len()), (Some(d("10.00")), 2), "{c:?}");
    let g = inc::get(db, x.id).await.unwrap();
    assert_eq!((g.zahlstatus.as_deref(), g.vorkasse[0].status.as_str()), (Some(PAY_PARTLY), CANCELLED));
    assert_eq!((g.letzte_zahlung_am, g.letzte_zahlung_konto.as_deref()), (Some(day("2025-12-18")), Some("bank")));
}

/// A prepayment on an order line (JLCPCB: paid with the order) before any
/// document; the release of the supplier's document with the same order
/// number takes it over; the rest stays open, then is paid.
async fn order_first_then_the_document(db: &Db, tag: &str) {
    let a = actor();
    let f = fx(db, &a, &format!("VK-B{tag}")).await;
    let auftrag = format!("SO-4711-A{tag}");
    let line = line_at(db, &f, 2.0, 10.0, Some(5.0), &auftrag).await;
    // a reference is required
    let e = record(db, &a, &Input { adr_id: Some(f.sup), betrag: Some(d("1.00")), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("Bezug"), "{e}");
    let e = record(db, &a, &Input { bestellen_id: Some(line), adr_id: Some(f.sup + 1000), betrag: Some(d("1.00")), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("widerspricht"), "{e}");
    let rec = record(db, &a, &Input { bestellen_id: Some(line), am: Some(day("2025-11-03")), betrag: Some(d("25.00")), gebuehr: Some(d("0.35")), ..Default::default() }).await.unwrap();
    let v = &rec.vorkasse;
    assert_eq!((v.adr_id, v.lieferant_auftrag.as_deref(), v.bestellen_id, v.eingangsbeleg_id, v.status.as_str(), v.konto.as_str()), (f.sup, Some(auftrag.as_str()), Some(line), None, OPEN, "bank"));
    assert_eq!(rec.buchungen.len(), 2, "payment and fee");
    let fee = booking(db, &rec.buchungen[1]).await;
    assert_eq!((fee.soll.as_str(), fee.haben.as_str()), ("4970", "1200"));
    assert!(booking(db, &rec.buchungen[0]).await.text.starts_with("Vorkasse "));
    // the order list shows it
    let mut tx = db.begin_read().await.unwrap();
    let mut rows = vec![crud::get_tx(&mut tx, "bestellen", line).await.unwrap().unwrap()];
    drop(tx);
    orders::annotate(db, &mut rows).await.unwrap();
    assert_eq!(rows[0].text(orders::PREPAID_KEY).map(|s| d(&s)), Some(d("25.00")));
    // the document names the order number differently written: the plan takes it
    let x = doc(db, f.sup, &format!("VB-1{tag}"), "2025-11-20", "40.00", Some(&auftrag.to_lowercase().replace('-', " "))).await;
    let plan = inc::release_plan(db, x.id).await.unwrap();
    let c = plan.vorkasse.clone().expect("prepayment in the plan");
    assert_eq!((c.anzahlungen.len(), c.anzahlungen[0].regel, c.summe, c.offen_nachher), (1, RULE_NUMBER, d("25.00"), d("15.00")), "{c:?}");
    assert!(plan.warnungen.iter().any(|w| w.contains("Vorkasse 25,00")), "{:?}", plan.warnungen);
    // chosen none: nothing taken
    let none = inc::release_plan_with(db, x.id, &ReleaseOptions { anzahlungen: Some(vec![]), ..Default::default() }).await.unwrap();
    assert_eq!(none.vorkasse.map(|c| (c.anzahlungen.len(), c.offen_nachher)), Some((0, d("40.00"))));
    let r = inc::release(db, &a, x.id).await.unwrap();
    assert!(r.warnungen.iter().any(|w| w.contains("wird verrechnet")), "{:?}", r.warnungen);
    let g = inc::get(db, x.id).await.unwrap();
    assert_eq!((g.saldo, g.zahlstatus.as_deref()), (Some(d("15.00")), Some(PAY_PARTLY)));
    assert_eq!((g.vorkasse.len(), g.vorkasse[0].status.as_str(), g.vorkasse[0].verrechnet_am), (1, CLEARED, Some(day("2025-11-20"))));
    let found = list(db, &Filter { auftrag: Some(auftrag.replace('-', "")), ..Default::default() }).await.unwrap();
    assert_eq!(found.iter().map(|p| p.id).collect::<Vec<_>>(), vec![v.id]);
    assert!(list(db, &Filter { adr_id: Some(f.sup), status: Some(OPEN.into()), ..Default::default() }).await.unwrap().is_empty());
    // the rest
    let r = inc::record_payment(db, &a, x.id, &PaymentInput { am: Some(day("2025-11-25")), ..Default::default() }).await.unwrap();
    assert_eq!(r.saldo, Some(d("0.00")));
    assert_eq!(inc::get(db, x.id).await.unwrap().zahlstatus.as_deref(), Some(PAY_PAID));
}

/// More than the document (the rest stays on the prepayment, no credit),
/// the document cancelled (its use reversed, the prepayment open again,
/// taken by the corrected one), the prepayment cancelled (document open
/// again), a document discarded; the rows are locked.
async fn over_payment_and_reversals(db: &Db, tag: &str) {
    let a = actor();
    let f = fx(db, &a, &format!("VK-C{tag}")).await;
    let auftrag = format!("UE-77{tag}");
    let rec = record(db, &a, &input(f.sup, &auftrag, "2025-10-01", "50.00", "kasse")).await.unwrap();
    let id = rec.vorkasse.id;
    assert_eq!(booking(db, &rec.buchungen[0]).await.haben, "1000");
    let x = doc(db, f.sup, &format!("VC-1{tag}"), "2025-10-05", "40.00", Some(&auftrag)).await;
    let plan = inc::release_plan(db, x.id).await.unwrap();
    assert_eq!(plan.vorkasse.as_ref().map(|c| (c.summe, c.offen_nachher)), Some((d("40.00"), d("0.00"))));
    assert!(plan.warnungen.iter().any(|w| w.contains("10,00") && w.contains("offen")), "{:?}", plan.warnungen);
    inc::release(db, &a, x.id).await.unwrap();
    let g = inc::get(db, x.id).await.unwrap();
    assert_eq!((g.saldo, g.zahlstatus.as_deref()), (Some(d("0.00")), Some(PAY_PAID)));
    assert_ne!(g.zahlstatus.as_deref(), Some(PAY_CREDIT));
    let cleared = get(db, id).await.unwrap();
    assert_eq!((cleared.status.as_str(), cleared.verrechnet, cleared.rest), (PARTLY, d("40.00"), d("10.00")));
    // the document cancelled: its reclassification mirrored, the prepayment open again
    let c = inc::cancel(db, &a, x.id, Some(day("2025-10-10"))).await.unwrap();
    assert!(c.warnungen.iter().any(|w| w.contains("wieder offen")), "{:?}", c.warnungen);
    let p = get(db, id).await.unwrap();
    assert_eq!((p.status.as_str(), p.eingangsbeleg_id, p.rest), (OPEN, None, d("50.00")));
    assert!(p.verrechnungen.iter().all(|c| c.storno_id.is_some()), "{:?}", p.verrechnungen);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Storno_Von_ID = {}", cleared.verrechnungen[0].buchung_id)).await, 1);
    // a reversed use is fixed
    let u = p.verrechnungen[0].id;
    for sql in [format!("UPDATE {CLEARING} SET Storno_ID = NULL WHERE ID = {u}"), format!("UPDATE {CLEARING} SET Betrag = 1 WHERE ID = {u}"), format!("DELETE FROM {CLEARING} WHERE ID = {u}")] {
        assert!(db.execute_raw(&sql).await.is_err(), "must be refused: {sql}");
    }
    // the corrected document takes it
    let y = doc(db, f.sup, &format!("VC-2{tag}"), "2025-10-06", "50.00", Some(&auftrag)).await;
    inc::release(db, &a, y.id).await.unwrap();
    assert_eq!(inc::get(db, y.id).await.unwrap().zahlstatus.as_deref(), Some(PAY_PAID));
    // reversing the prepayment: reclassification and payment mirrored, the document open
    let e = cancel(db, &a, id, Some(day("2025-10-02"))).await.unwrap_err();
    assert!(e.to_string().contains("vor der Buchung"), "{e}");
    let r = cancel(db, &a, id, Some(day("2025-10-12"))).await.unwrap();
    assert_eq!((r.buchungen.len(), r.saldo, r.vorkasse.status.as_str(), r.eingangsbeleg_id), (2, Some(d("50.00")), CANCELLED, Some(y.id)), "{r:?}");
    let e = cancel(db, &a, id, None).await.unwrap_err();
    assert!(e.to_string().contains("schon storniert"), "{e}");
    assert_eq!(inc::get(db, y.id).await.unwrap().zahlstatus.as_deref(), Some(inc::PAY_OPEN));
    // locked: amount, delete; a cancelled row not at all
    for sql in [format!("UPDATE {TABLE} SET Betrag = 1 WHERE ID = {id}"), format!("DELETE FROM {TABLE} WHERE ID = {id}"), format!("UPDATE {TABLE} SET Eingangsbeleg_ID = {} WHERE ID = {id}", y.id)] {
        assert!(db.execute_raw(&sql).await.is_err(), "must be refused: {sql}");
    }
    // on a document still neu, which is discarded: open again, no longer assigned
    let z = doc(db, f.sup, &format!("VC-3{tag}"), "2025-10-08", "5.00", None).await;
    let r = record(db, &a, &Input { eingangsbeleg_id: Some(z.id), am: Some(day("2025-10-02")), betrag: Some(d("5.00")), ..Default::default() }).await.unwrap();
    assert_eq!((r.vorkasse.eingangsbeleg_id, r.vorkasse.status.as_str()), (Some(z.id), OPEN));
    assert_eq!(inc::get(db, z.id).await.unwrap().vorkasse.len(), 1);
    inc::discard(db, &a, z.id).await.unwrap();
    assert_eq!(get(db, r.vorkasse.id).await.unwrap().eingangsbeleg_id, None);
    cancel(db, &a, r.vorkasse.id, Some(day("2025-10-03"))).await.unwrap();
    // an unknown payment account is refused
    let n = doc(db, f.sup, &format!("VC-4{tag}"), "2025-10-09", "5.00", None).await;
    let e = record(db, &a, &Input { eingangsbeleg_id: Some(n.id), am: Some(day("2025-10-12")), betrag: Some(d("1.00")), konto: Some("sparbuch".into()), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("unbekannt"), "{e}");
}

/// Partial invoices: 1000 € prepaid on an order, invoices of 300 € and
/// 700 € – each takes what it needs, both are paid, the prepayment is used
/// up; one use taken back (its reclassification cancelled), a third invoice
/// takes part of the rest; the prepayment cancelled reverses the uses left.
async fn partial_invoices(db: &Db, tag: &str) {
    let a = actor();
    let f = fx(db, &a, &format!("VK-D{tag}")).await;
    let auftrag = format!("TEIL-1{tag}");
    let id = record(db, &a, &input(f.sup, &auftrag, "2025-08-01", "1000.00", "bank")).await.unwrap().vorkasse.id;
    let x = doc(db, f.sup, &format!("VD-1{tag}"), "2025-08-10", "300.00", Some(&auftrag)).await;
    let plan = inc::release_plan(db, x.id).await.unwrap();
    let c = plan.vorkasse.clone().expect("prepayment in the plan");
    assert_eq!((c.anzahlungen.len(), c.anzahlungen[0].betrag, c.anzahlungen[0].offen, c.summe, c.offen_nachher), (1, d("300.00"), d("1000.00"), d("300.00"), d("0.00")), "{c:?}");
    assert!(plan.warnungen.iter().any(|w| w.contains("700,00")), "{:?}", plan.warnungen);
    inc::release(db, &a, x.id).await.unwrap();
    let g = inc::get(db, x.id).await.unwrap();
    assert_eq!((g.saldo, g.zahlstatus.as_deref()), (Some(d("0.00")), Some(PAY_PAID)));
    let p = get(db, id).await.unwrap();
    assert_eq!((p.status.as_str(), p.verrechnet, p.rest, p.eingangsbeleg_id), (PARTLY, d("300.00"), d("700.00"), None));
    assert_eq!(list(db, &Filter { adr_id: Some(f.sup), status: Some(PARTLY.into()), ..Default::default() }).await.unwrap().len(), 1);
    // the second invoice takes the rest
    let y = doc(db, f.sup, &format!("VD-2{tag}"), "2025-08-20", "700.00", Some(&auftrag)).await;
    inc::release(db, &a, y.id).await.unwrap();
    assert_eq!(inc::get(db, y.id).await.unwrap().zahlstatus.as_deref(), Some(PAY_PAID));
    let p = get(db, id).await.unwrap();
    assert_eq!((p.status.as_str(), p.rest, p.verrechnungen.len()), (CLEARED, d("0.00"), 2));
    let re = booking(db, &p.verrechnungen[1].buchungsnr.clone().unwrap()).await;
    assert_eq!((re.soll.as_str(), re.haben.as_str(), re.beleg, re.am), ("1600", "1510", Some(y.id), day("2025-08-20")));
    for e in [x.id, y.id] {
        assert_eq!(inc::get(db, e).await.unwrap().vorkasse.iter().map(|p| p.id).collect::<Vec<_>>(), vec![id], "document {e}");
    }
    assert_eq!(list(db, &Filter { eingangsbeleg_id: Some(y.id), ..Default::default() }).await.unwrap().len(), 1);
    // a third invoice: nothing left
    let z = doc(db, f.sup, &format!("VD-3{tag}"), "2025-08-25", "50.00", Some(&auftrag)).await;
    assert!(inc::release_plan(db, z.id).await.unwrap().vorkasse.is_none_or(|c| c.anzahlungen.is_empty()));
    // taking back the use of the second invoice: 700 open again on both
    let use_y = p.verrechnungen.iter().find(|c| c.eingangsbeleg_id == y.id).unwrap().buchung_id;
    let e = inc::cancel_payment(db, &a, use_y, Some(day("2025-08-19"))).await.unwrap_err();
    assert!(e.to_string().contains("vor der Verrechnung"), "{e}");
    let r = inc::cancel_payment(db, &a, use_y, Some(day("2025-08-21"))).await.unwrap();
    assert_eq!((r.eingangsbeleg_id, r.saldo, r.buchungen.len()), (y.id, Some(d("700.00")), 1), "{r:?}");
    assert!(r.warnungen.iter().any(|w| w.contains("bleibt gebucht")), "{:?}", r.warnungen);
    let p = get(db, id).await.unwrap();
    assert_eq!((p.status.as_str(), p.rest), (PARTLY, d("700.00")));
    assert!(inc::cancel_payment(db, &a, use_y, Some(day("2025-08-22"))).await.unwrap_err().to_string().contains("schon storniert"));
    // the third invoice, chosen explicitly: 50 of the 700
    let o = ReleaseOptions { anzahlungen: Some(vec![id]), ..Default::default() };
    let plan = inc::release_plan_with(db, z.id, &o).await.unwrap();
    assert_eq!(plan.vorkasse.as_ref().map(|c| (c.anzahlungen[0].betrag, c.anzahlungen[0].regel)), Some((d("50.00"), RULE_CHOSEN)));
    inc::release_with(db, &a, z.id, &o).await.unwrap();
    assert_eq!(get(db, id).await.unwrap().rest, d("650.00"));
    // cancelled: the uses left (300 of x, 50 of z) reversed, both open again
    let r = cancel(db, &a, id, Some(day("2025-08-30"))).await.unwrap();
    assert_eq!((r.buchungen.len(), r.eingangsbeleg_id, r.saldo), (3, Some(z.id), Some(d("50.00"))), "{r:?}");
    assert!(r.warnungen.iter().any(|w| w.contains(&x.belegnr)), "{:?}", r.warnungen);
    assert_eq!(inc::get(db, x.id).await.unwrap().saldo, Some(d("300.00")));
    assert_eq!(inc::get(db, y.id).await.unwrap().saldo, Some(d("700.00")));
}

/// No open prepayment points to a released document: a release that does
/// not take the assigned prepayment ends the assignment (warning); another
/// supplier on the document ends it too, and takes the new address's VAT id.
async fn assignments_end(db: &Db, tag: &str) {
    let a = actor();
    let f = fx(db, &a, &format!("VK-E{tag}")).await;
    let x = doc(db, f.sup, &format!("VE-1{tag}"), "2025-07-10", "30.00", None).await;
    let p = record(db, &a, &Input { eingangsbeleg_id: Some(x.id), am: Some(day("2025-07-01")), betrag: Some(d("20.00")), ..Default::default() }).await.unwrap().vorkasse;
    assert_eq!((p.eingangsbeleg_id, p.status.as_str()), (Some(x.id), OPEN));
    let none = ReleaseOptions { anzahlungen: Some(vec![]), ..Default::default() };
    let plan = inc::release_plan_with(db, x.id, &none).await.unwrap();
    let c = plan.vorkasse.clone().unwrap();
    assert_eq!((c.anzahlungen.len(), c.freigegeben.len()), (0, 1), "{c:?}");
    let r = inc::release_with(db, &a, x.id, &none).await.unwrap();
    assert!(r.warnungen.iter().any(|w| w.contains("nicht mehr zugeordnet")), "{:?}", r.warnungen);
    let p = get(db, p.id).await.unwrap();
    assert_eq!((p.eingangsbeleg_id, p.status.as_str()), (None, OPEN));
    assert_eq!(inc::get(db, x.id).await.unwrap().saldo, Some(d("30.00")));
    let stuck = format!(
        "SELECT COUNT(*) FROM {TABLE} v JOIN elager_eingangsbeleg e ON e.ID = v.Eingangsbeleg_ID WHERE e.Status <> 'neu' AND v.Storno_ID IS NULL"
    );
    assert_eq!(count(db, &stuck).await, 0);
    // another supplier on a document with a prepayment of the old one
    let other = fx(db, &a, &format!("VK-F{tag}")).await;
    let mut form = json!({ "adr_id": f.sup, "fremd_belegnr": format!("VE-2{tag}"), "belegdatum": "2025-07-12", "brutto": "9.00", "buchungsfall": "wareneingang", "lieferant_ustidnr": "DE123456789" });
    form["lieferant_name"] = J::from("Versand alt");
    let y = inc::create(db, &a, &map(form), None, false).await.unwrap();
    assert_eq!(y.lieferant_ustidnr.as_deref(), Some("DE123456789"));
    let q = record(db, &a, &Input { eingangsbeleg_id: Some(y.id), am: Some(day("2025-07-02")), betrag: Some(d("9.00")), ..Default::default() }).await.unwrap().vorkasse;
    let g = inc::update(db, &a, y.id, &map(json!({ "adr_id": other.sup }))).await.unwrap();
    assert!(g.warnungen.iter().any(|w| w.contains("Anderer Lieferant")), "{:?}", g.warnungen);
    assert_eq!(g.lieferant_ustidnr, None, "the new address has no VAT id");
    assert_eq!(get(db, q.id).await.unwrap().eingangsbeleg_id, None);
    inc::release(db, &a, y.id).await.unwrap();
    assert_eq!(count(db, &stuck).await, 0);
    cancel(db, &a, q.id, None).await.unwrap();
    cancel(db, &a, p.id, None).await.unwrap();
}

/// Booking texts stay within 60 characters (on SQL_ASCII 60 bytes) with a
/// long supplier name with "à" (the EB2026-0034 release).
async fn long_multibyte_texts(db: &Db, tag: &str) {
    let a = actor();
    let adr = count(db, "SELECT COALESCE(MAX(ID), 0) + 1 FROM adr").await;
    db.execute_raw(&format!("INSERT INTO adr (ID, Bezeichnung, Firma) VALUES ({adr}, 'Amazon', 'Amazon EU S.à r.l., Niederlassung Deutschland')")).await.unwrap();
    let auftrag = format!("302-1234567-76{tag}");
    let rec = record(db, &a, &input(adr, &auftrag, "2025-09-08", "908.99", "paypal")).await.unwrap();
    let x = doc(db, adr, &format!("302-1234567-7654321{tag}"), "2025-09-10", "908.99", Some(&auftrag)).await;
    inc::release(db, &a, x.id).await.unwrap();
    let byte_text = db.schema().await.byte_text;
    let rows = db.query(&format!("SELECT Text FROM elager_buchung WHERE Eingangsbeleg_ID = {} OR ID = {}", x.id, rec.vorkasse.buchung_id), &[]).await.unwrap();
    assert_eq!(rows.len(), 3, "payment, release, reclassification");
    for r in &rows {
        let t = r.text("text").unwrap_or_default();
        assert!(t.chars().count() <= 60 && (!byte_text || t.len() <= 60), "{t}");
        assert!(t.contains("S.à r.l") || t.contains("Amazon EU"), "{t}");
    }
    assert!(rows.iter().any(|r| r.text("text").is_some_and(|t| t.chars().count() == 60 && t.len() > 60)) || byte_text, "a 60-character text with a two-byte character is stored whole");
    assert_eq!(inc::get(db, x.id).await.unwrap().zahlstatus.as_deref(), Some(PAY_PAID));
}

pub(crate) async fn server_suite(db: &Db) {
    suite(db, "-S").await;
}

#[tokio::test]
async fn prepayments_on_sqlite() {
    let (_dir, db) = setup(true, "2020-01-01").await;
    Box::pin(suite(&db, "")).await;
}

/// EÜR (cash principle): the expense counts in the month of the payment –
/// before a use on the prepayment account, after it on the document's
/// expense account – never at the release; the reversal reduces it in its
/// month, split as the payment was counted.
#[tokio::test]
async fn euer_counts_the_payment_month() {
    let (_dir, db) = setup(true, "2020-01-01").await;
    let a = actor();
    let f = fx(&db, &a, "EÜR").await;
    let line = |e: &euer::Euer, k: &str| e.ausgaben.iter().find(|l| l.konto == k).map(|l| (l.betrag, l.monate.keys().cloned().collect::<Vec<_>>()));
    let y = |j: i32| {
        let db = &db;
        async move { euer::report(db, &euer::Filter { jahr: Some(j), ..Default::default() }).await.unwrap() }
    };
    // used in the same year: on the document's expense account in the month of the payment
    record(&db, &a, &input(f.sup, "EU-0", "2025-03-03", "12.00", "bank")).await.unwrap();
    let w = doc(&db, f.sup, "EU-R0", "2025-03-20", "12.00", Some("EU-0")).await;
    inc::release(&db, &a, w.id).await.unwrap();
    let e = y(2025).await;
    assert_eq!((line(&e, "3200"), line(&e, "1510")), (Some((d("12.00"), vec!["2025-03".to_string()])), None), "{:?}", e.ausgaben);
    // not used in its year: on the prepayment account
    let rec = record(&db, &a, &input(f.sup, "EU-1", "2025-12-09", "30.00", "bank")).await.unwrap();
    let e = y(2025).await;
    assert_eq!(line(&e, "1510"), Some((d("30.00"), vec!["2025-12".to_string()])), "{:?}", e.ausgaben);
    assert!(e.warnungen.iter().any(|w| w.contains("nicht mit einem Beleg verrechnet")), "{:?}", e.warnungen);
    // the invoice of January takes it: 2025 stays as it was, the release in 2026 counts nothing
    let x = doc(&db, f.sup, "EU-R1", "2026-01-10", "30.00", Some("EU-1")).await;
    inc::release(&db, &a, x.id).await.unwrap();
    assert_eq!(y(2025).await.ausgaben, e.ausgaben);
    assert_eq!(y(2026).await.summe_ausgaben, d("0.00"), "the release moves no money");
    // reversed in January: less expense in January, on the account it was counted on in 2025
    cancel(&db, &a, rec.vorkasse.id, Some(day("2026-01-15"))).await.unwrap();
    let e26 = y(2026).await;
    assert_eq!((e26.summe_ausgaben, line(&e26, "1510").map(|l| l.0), line(&e26, "3200")), (d("-30.00"), Some(d("-30.00")), None), "{:?}", e26.ausgaben);
    assert_eq!(y(2025).await.summe_ausgaben, d("42.00"));
}

/// A report of a closed year never changes: the 2025 EÜR before and after
/// the uses booked in 2026 is identical. A prepayment for a fixed asset is
/// no expense, neither in the year of the payment nor at the release.
#[tokio::test]
async fn euer_of_a_past_year_stays() {
    let (_dir, db) = setup(true, "2020-01-01").await;
    let a = actor();
    let f = fx(&db, &a, "EÜR-J").await;
    let y = |j: i32| {
        let db = &db;
        async move { euer::report(db, &euer::Filter { jahr: Some(j), ..Default::default() }).await.unwrap() }
    };
    let figures = |e: &euer::Euer| serde_json::to_value((&e.einnahmen, &e.ausgaben, &e.summe_ausgaben, &e.ergebnis, &e.monate, &e.zeilen, &e.nicht_erfasst)).unwrap();
    record(&db, &a, &input(f.sup, "J-1", "2025-11-04", "1000.00", "bank")).await.unwrap();
    let asset = record(&db, &a, &Input { anlage: true, ..input(f.sup, "J-2", "2025-11-05", "500.00", "bank") }).await.unwrap().vorkasse;
    assert!(asset.anlage);
    let before = y(2025).await;
    assert_eq!(before.summe_ausgaben, d("1000.00"), "{:?}", before.ausgaben);
    assert!(before.nicht_erfasst.iter().any(|n| n.art == "anlage" && n.konto == "1510" && n.betrag == d("-500.00")), "{:?}", before.nicht_erfasst);
    // 2026: partial invoices use the prepayment, the asset is released (a fixed asset document)
    for (nr, betrag) in [("J-R1", "300.00"), ("J-R2", "700.00")] {
        let x = doc(&db, f.sup, nr, "2026-02-10", betrag, Some("J-1")).await;
        inc::release(&db, &a, x.id).await.unwrap();
    }
    let form = json!({ "adr_id": f.sup, "fremd_belegnr": "J-A1", "belegdatum": "2026-03-01", "brutto": "500.00", "buchungsfall": "anlage", "lieferant_auftrag": "J-2", "text": "Messplatz" });
    let z = inc::create(&db, &a, &map(form), None, false).await.unwrap();
    // a prepayment for an asset is not taken by a document that is no asset
    let w = doc(&db, f.sup, "J-W1", "2026-03-02", "5.00", Some("J-2")).await;
    let e = inc::release_plan_with(&db, w.id, &ReleaseOptions { anzahlungen: Some(vec![asset.id]), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("Anlage"), "{e}");
    inc::release(&db, &a, z.id).await.unwrap();
    assert_eq!(get(&db, asset.id).await.unwrap().status, CLEARED);
    let after = y(2025).await;
    assert_eq!(figures(&after), figures(&before));
    let e26 = y(2026).await;
    assert_eq!(e26.summe_ausgaben, d("0.00"), "uses and the asset's release move no money: {:?}", e26.ausgaben);
}
/// Bank reconciliation: a debit naming an order number is suggested as
/// "Vorkasse zu Auftragsnummer …", confirmed as a prepayment on the line's
/// day; unlinking reverses it; the template books it as well.
#[tokio::test]
async fn bank_line_as_prepayment() {
    use crate::domain::bank::tests::{camt, e};
    let (_dir, db) = setup(true, "2020-01-01").await;
    let a = actor();
    let f = fx(&db, &a, "Bank").await;
    line_at(&db, &f, 1.0, 5.0, Some(7.07), "JLC-998877").await;
    let today = crate::domain::today();
    let before = today - chrono::Duration::days(5);
    let file = camt(
        crate::domain::bankimport::tests::OWN_IBAN,
        "vk1",
        "100.00",
        "29.30",
        today,
        &[e("-35.35", before, None, Some("JLCPCB"), None, "Order JLC-998877 Leiterplatten"), e("-35.35", before, None, Some("JLCPCB"), None, "Nachzahlung JLC-998877")],
    );
    let r = bank::import(&db, &a, "vk1.xml", file, &bank::ImportInput { konto: Some("bank".into()), ..Default::default() }).await.unwrap();
    let mut ls = bank::lines(&db, &bank::LineFilter { auszug_id: Some(r.auszug.id), vorschlaege: true, ..Default::default() }).await.unwrap();
    ls.sort_by_key(|l| l.id);
    let s = ls[0].vorschlaege.iter().find(|s| s.art == bank::PREPAY).unwrap_or_else(|| panic!("{:?}", ls[0].vorschlaege));
    let want = PrepayRef { adr_id: Some(f.sup), lieferant_auftrag: Some("JLC-998877".into()), ..Default::default() };
    assert_eq!(s.vorkasse.as_ref(), Some(&want));
    assert!(s.grund.contains("Vorkasse zu Auftragsnummer JLC-998877"), "{}", s.grund);
    // the dry run names it, then it is booked on the line's day
    let input = ConfirmInput { teile: vec![PartInput { art: bank::PREPAY.into(), vorkasse: want.clone(), ..Default::default() }], ..Default::default() };
    let plan = bank::plan(&db, ls[0].id, &input).await.unwrap();
    assert!(plan.hinweise.iter().any(|h| h.contains("Vorkasse")), "{:?}", plan.hinweise);
    let done = bank::confirm(&db, &a, ls[0].id, &input).await.unwrap();
    let p = list(&db, &Filter { adr_id: Some(f.sup), ..Default::default() }).await.unwrap();
    assert_eq!(p.len(), 1);
    assert_eq!((p[0].am, p[0].betrag, p[0].konto.as_str(), p[0].status.as_str(), Some(p[0].buchung_id)), (Some(before), d("35.35"), "bank", OPEN, done.umsatz.buchung_id));
    // unlinking reverses the prepayment
    let u = bank::unlink(&db, &a, ls[0].id, None, None).await.unwrap();
    assert_eq!(u.umsatz.status, "offen");
    assert_eq!(get(&db, p[0].id).await.unwrap().status, CANCELLED);
    // with the template (UI "Mit Vorlage buchen")
    let t = TemplateInput { vorlage: bank::PREPAY.into(), vorkasse: want.clone(), ..Default::default() };
    bank::book_template(&db, &a, ls[1].id, &t).await.unwrap();
    assert_eq!(list(&db, &Filter { adr_id: Some(f.sup), status: Some(OPEN.into()), ..Default::default() }).await.unwrap().len(), 1);
    let e = bank::book_template(&db, &a, ls[0].id, &TemplateInput { datum: Some(before), ..t }).await.unwrap_err();
    assert!(e.to_string().contains("kommen vom Umsatz"), "{e}");
}

/// Bank suggestions for prepayments: only orders still open (a stored or
/// cancelled order line is none) without a released document; the amount
/// compared with the gross sum of the purchase order – also for a
/// Kleinunternehmer (suppliers charge VAT to it): each line's net × 1.19,
/// rounded per line, matched within a cent.
#[tokio::test]
async fn bank_suggests_open_orders_gross() {
    use crate::domain::bank::tests::{camt, e};
    // a Kleinunternehmer: the supplier's invoice still carries VAT
    let (_dir, db) = setup(true, "2020-01-01").await;
    let a = actor();
    let f = fx(&db, &a, "Brutto").await;
    let l1 = line_at(&db, &f, 1.0, 5.0, Some(10.0), "PO-OPEN-1").await;
    let l3 = line_at(&db, &f, 1.0, 5.0, Some(1.25), "PO-OPEN-1").await;
    let be = order(&db, &a, &[l1, l3]).await;
    let nummer = crate::domain::purchase_order::get(&db, be).await.unwrap().nummer;
    let l2 = line_at(&db, &f, 1.0, 5.0, Some(4.0), "AUF-DONE-2").await;
    db.execute_raw(&format!("UPDATE bestellen SET Status = {} WHERE ID = {l2}", crate::domain::codes::BEST_EINGELAGERT)).await.unwrap();
    let today = crate::domain::today();
    let before = today - chrono::Duration::days(3);
    let file = camt(
        crate::domain::bankimport::tests::OWN_IBAN,
        "vk2",
        "100.00",
        "61.72",
        today,
        // 10.00 + 1.25 net: 11.90 + 1.49 gross (per line; 13.3875 on the total)
        &[
            e("-13.40", before, None, Some("Versand"), None, &format!("Bestellung {nummer}")),
            e("-4.76", before, None, Some("Versand"), None, "Order AUF-DONE-2"),
            e("-20.12", before, None, Some("Versand"), None, &format!("Bestellung {nummer} Teil")),
        ],
    );
    let r = bank::import(&db, &a, "vk2.xml", file, &bank::ImportInput { konto: Some("bank".into()), ..Default::default() }).await.unwrap();
    let get_lines = || {
        let db = &db;
        async move {
            let mut ls = bank::lines(db, &bank::LineFilter { auszug_id: Some(r.auszug.id), vorschlaege: true, ..Default::default() }).await.unwrap();
            ls.sort_by_key(|l| l.id);
            ls
        }
    };
    let ls = get_lines().await;
    let s = ls[0].vorschlaege.iter().find(|s| s.art == bank::PREPAY).unwrap_or_else(|| panic!("{:?}", ls[0].vorschlaege));
    // 13.40 against 13.39: within a cent
    assert_eq!((s.konfidenz, s.offen), (75, d("13.39")), "{s:?}");
    assert!(s.grund.contains("Betrag stimmt"), "{}", s.grund);
    assert!(!ls[1].vorschlaege.iter().any(|s| s.art == bank::PREPAY), "stored order line: {:?}", ls[1].vorschlaege);
    // another amount: still the order, without the exact match
    let s = ls[2].vorschlaege.iter().find(|s| s.art == bank::PREPAY).unwrap_or_else(|| panic!("{:?}", ls[2].vorschlaege));
    assert_eq!((s.konfidenz, s.offen), (65, d("13.39")), "{s:?}");
    // all lines of the purchase order stored: no longer suggested
    db.execute_raw(&format!("UPDATE bestellen SET Status = {} WHERE ID IN ({l1}, {l3})", crate::domain::codes::BEST_EINGELAGERT)).await.unwrap();
    let ls = get_lines().await;
    assert!(!ls[0].vorschlaege.iter().any(|s| s.art == bank::PREPAY), "{:?}", ls[0].vorschlaege);
}

/// Gross per line at its own rate, rounded to cents; mixed rates add up line
/// by line; a payment matches within a cent.
#[test]
fn gross_per_line_and_rate() {
    use crate::domain::bank::{gross_of, same_gross};
    let lines = [(d("10.00"), d("19")), (d("10.00"), d("7")), (d("1.25"), d("19"))];
    let sum: Decimal = lines.iter().map(|(n, r)| gross_of(*n, *r)).sum();
    assert_eq!(sum, d("24.09"));
    assert!(same_gross(sum, d("24.10")) && same_gross(sum, d("24.08")));
    assert!(!same_gross(sum, d("24.11")));
}

/// The order list shows a prepayment once: on its own line, else on the
/// first line of its purchase order or order number – never on every line.
#[test]
fn order_list_counts_a_prepayment_once() {
    let p = |id: i64, betrag: &str, be: Option<i64>, line: Option<i64>, auftrag: Option<&str>| Prepayment {
        id,
        adr_id: 5,
        betrag: d(betrag),
        bestellung_id: be,
        bestellen_id: line,
        lieferant_auftrag: auftrag.map(str::to_string),
        ..Default::default()
    };
    let all = [p(1, "100.00", Some(10), None, None), p(2, "20.00", None, None, Some("a 1")), p(3, "7.00", None, Some(2), None), p(4, "9.00", None, Some(99), None), Prepayment { storno_id: Some(1), ..p(5, "1.00", Some(10), None, None) }];
    let lines = [(2, Some(5), Some("A-1".to_string()), Some(10)), (1, Some(5), Some("A-1".to_string()), Some(10)), (3, Some(5), Some("B".to_string()), None)];
    let got = of_lines(&all, &lines);
    assert_eq!(got.get(&1), Some(&d("120.00")), "{got:?}");
    assert_eq!(got.get(&2), Some(&d("7.00")), "{got:?}");
    assert_eq!(got.get(&3), None, "{got:?}");
    assert_eq!(got.values().copied().sum::<Decimal>(), d("127.00"));
}

/// Upgrade from v47: the booking case is added and SKR03 1510 renamed once;
/// a deleted case is not added again.
#[tokio::test]
async fn upgrade_adds_the_case_once() {
    let (_dir, db) = setup(true, "2020-01-01").await;
    let ledger = crate::db::ddl_ledger::TABLE;
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Buchungsfall = 'anzahlung'").await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name IN ('{}', '{}')", crate::db::ddl_vorkasse::CASES_V49, crate::db::ddl_vorkasse::NAMES_V49)).await.unwrap();
    db.execute_raw(&format!("UPDATE {ledger} SET Bezeichnung = 'Forderungen gegen Personal', Quelle = 'scka' WHERE Kontenrahmen = 'SKR03' AND Konto = '1510'")).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 47 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall = 'anzahlung'").await, 2);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR04' AND Buchungsfall = 'anzahlung' AND Konto = '1180'").await, 1);
    let name = db.scalar(&format!("SELECT Bezeichnung FROM {ledger} WHERE Kontenrahmen = 'SKR03' AND Konto = '1510'"), &[]).await.unwrap();
    assert!(name.as_str().is_some_and(|n| n.starts_with("Geleistete Anzahlungen")), "{name:?}");
    // the tax adviser flag of v48, not a suffix in the designation
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM {ledger} WHERE Kontenrahmen = 'SKR03' AND Konto = '1510' AND StB_Pruefen = 1 AND Bezeichnung = 'Geleistete Anzahlungen auf Vorräte'")).await, 1);
    // the user deletes the case and renames the account: kept
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'anzahlung'").await.unwrap();
    db.execute_raw(&format!("UPDATE {ledger} SET Bezeichnung = 'Forderungen gegen Personal' WHERE Kontenrahmen = 'SKR03' AND Konto = '1510'")).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 47 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall = 'anzahlung'").await, 1);
    let name = db.scalar(&format!("SELECT Bezeichnung FROM {ledger} WHERE Kontenrahmen = 'SKR03' AND Konto = '1510'"), &[]).await.unwrap();
    assert_eq!(name.as_str(), Some("Forderungen gegen Personal"));
    // without the case: a prepayment is refused with the reason
    let f = fx(&db, &actor(), "ohne").await;
    let e = record(&db, &actor(), &input(f.sup, "X-1234", "2025-05-05", "1.00", "bank")).await.unwrap_err();
    assert!(e.to_string().contains("anzahlung"), "{e}");
}
