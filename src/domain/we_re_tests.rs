// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Goods received not invoiced (WE/RE, v43) on SQLite and – through
//! `invoice::tests::server_suite` – on PostgreSQL and MariaDB: a receipt with
//! a price books once, without a price not at all, the release of an incoming
//! document clears exactly (partial delivery, partial and final invoice, price
//! difference), cancelling re-opens, a receipt after the invoice is matched,
//! the backfill lists first. Invented data.

use super::*;
use crate::data;
use crate::db::crud;
use crate::db::test_db;
use crate::domain::orders::{self, Receive};
use crate::domain::{datev, euer, ledger, stock};
use chrono::Datelike;
use serde_json::{json, Map, Value as J};

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn map(v: J) -> Map<String, J> {
    v.as_object().unwrap().clone()
}

fn today() -> NaiveDate {
    crate::domain::today()
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

async fn setup(small_business: bool, from: &str) -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw(&format!(
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('{from}', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'rechnung@example.org', '123/456/78901', {}, 14)",
        small_business as i32
    ))
    .await
    .unwrap();
    db.execute_raw(
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ('Geschäftskonto', 'Beispielbank', 'DE02120300000000202051', 'BYLADEM1001', 1, 1, 1, 1)",
    )
    .await
    .unwrap();
    (dir, db)
}

/// A supplier and a part with one place.
struct Fx {
    sup: i64,
    var: i64,
    place: i64,
}

async fn fx(db: &Db, a: &Actor) -> Fx {
    let mut tx = db.begin("t").await.unwrap();
    let typ = crud::insert(&mut tx, "tree_typ", &data! {"bezeichnung" => "WE/RE-Test", "id_id" => 0}).await.unwrap();
    let sup = crud::insert(&mut tx, "adr", &data! {"bezeichnung" => "WE/RE Versand", "firma" => "WE/RE Versand GmbH"}).await.unwrap();
    let kiste = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "WE/RE-Kiste", "groesse" => "4x2"}).await.unwrap();
    let part = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => typ, "bezeichnung" => "Elko 100µ"}).await.unwrap();
    let var = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => part, "bezeichnung" => "radial"}).await.unwrap();
    tx.commit().await.unwrap();
    let place = stock::create_entry(db, a, var, kiste, Some("01".into()), None, None).await.unwrap();
    Fx { sup, var, place }
}

/// An open order line at the supplier: `menge` packs of `vpe` pieces at `preis` per pack (None: no price).
async fn line(db: &Db, f: &Fx, menge: f64, vpe: f64, preis: Option<f64>) -> i64 {
    let mut tx = db.begin("t").await.unwrap();
    let part = crud::get_tx(&mut tx, "bauteilvariante", f.var).await.unwrap().unwrap().int("bauteil_id");
    let id = crud::insert(
        &mut tx,
        "bestellen",
        &data! {"bauteil_id" => part, "bauteilvariante_id" => f.var, "bezeichnung" => "Elko 100µ", "auftrag" => "WERE", "status" => 0, "menge" => menge,
            "uselief12" => 1, "lief1_adr_id" => f.sup, "lief1_mengevpe" => vpe, "lief1_epreis" => preis, "archiv" => 0, "bauteilkiste_id" => f.place},
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    id
}

async fn receive(db: &Db, a: &Actor, id: i64, menge: f64) -> orders::Received {
    orders::receive(db, a, id, &Receive { menge: Some(menge), ..Default::default() }).await.unwrap()
}

async fn order(db: &Db, a: &Actor, lines: &[i64]) -> i64 {
    po::create(db, a, &po::NewPurchaseOrder { positionen: lines.to_vec(), ..Default::default() }).await.unwrap().id
}

async fn open_of(db: &Db, bid: i64) -> Decimal {
    open_list(db, &Filter { bestellung_id: Some(bid), ..Default::default() }).await.unwrap().summe
}

/// (Soll, Haben, Betrag, Buchungsfall) of the bookings naming movement `m`.
async fn rows_of(db: &Db, m: i64) -> Vec<(String, String, Decimal, String)> {
    let sql = format!(
        "SELECT Soll_Konto, Haben_Konto, {}, Buchungsfall FROM elager_buchung WHERE Bewegung_ID = {m} ORDER BY ID",
        decimal::select(db.backend, "Betrag", "betrag")
    );
    db.query(&sql, &[])
        .await
        .unwrap()
        .iter()
        .map(|r| {
            let t = |k: &str| r.text(k).unwrap_or_default().trim().to_string();
            (t("soll_konto"), t("haben_konto"), decimal::get(r, "betrag").unwrap().unwrap_or_default(), t("buchungsfall"))
        })
        .collect()
}

fn doc(sup: i64, bid: i64, nr: &str, brutto: &str) -> Map<String, J> {
    map(json!({ "adr_id": sup, "fremd_belegnr": nr, "belegdatum": today().to_string(), "brutto": brutto, "buchungsfall": "wareneingang", "bestellung_id": bid }))
}

fn doc_in(sup: i64, bid: i64, nr: &str, brutto: &str, projekt: i64) -> Map<String, J> {
    let mut m = doc(sup, bid, nr, brutto);
    m.insert("projekt_id".into(), json!(projekt));
    m
}

/// Material of project `p` in the result per project.
async fn material(db: &Db, p: i64) -> Decimal {
    crate::domain::projectresult::project(db, p, &Default::default()).await.unwrap().aufwand_nach_art.material
}

/// The whole flow on one database (small business: gross with 19 %).
pub(crate) async fn suite(db: &Db) {
    let a = actor();
    let f = fx(db, &a).await;
    let mut tx = db.begin("t").await.unwrap();
    let prj = crud::insert(&mut tx, "projekt", &data! {"bezeichnung" => "WE/RE-Projekt"}).await.unwrap();
    tx.commit().await.unwrap();
    let ausgaben = |e: &euer::Euer| e.summe_ausgaben;
    let euer0 = euer::report(db, &Default::default()).await.unwrap();

    // no purchase order: no booking, a warning
    let l0 = line(db, &f, 1.0, 1.0, Some(1.0)).await;
    let r = receive(db, &a, l0, 1.0).await;
    assert!(r.buchungen.is_empty() && r.warnungen.iter().any(|w| w.contains("keinem Bestellschein")), "{r:?}");
    assert!(rows_of(db, r.booking.bewegung_id).await.is_empty());

    // 5 packs of 10 at 10.00 (1.00 a piece), 3 × 2.00, one without a price
    let l1 = line(db, &f, 5.0, 10.0, Some(10.0)).await;
    let l2 = line(db, &f, 3.0, 1.0, Some(2.0)).await;
    let l3 = line(db, &f, 1.0, 1.0, None).await;
    let bid = order(db, &a, &[l1, l2, l3]).await;
    // no price: no booking
    let r = receive(db, &a, l3, 1.0).await;
    assert!(r.buchungen.is_empty() && r.warnungen.iter().any(|w| w.contains("ohne Preis – keine WE/RE-Buchung")), "{r:?}");
    assert!(rows_of(db, r.booking.bewegung_id).await.is_empty());

    // partial delivery: 2 packs = 20 pieces, 20.00 net, 23.80 gross
    let r1 = receive(db, &a, l1, 2.0).await;
    assert_eq!(r1.buchungen.len(), 1, "{r1:?}");
    let m1 = r1.booking.bewegung_id;
    let rows = rows_of(db, m1).await;
    assert_eq!(rows.len(), 1);
    let (goods, clearing, betrag, case) = rows[0].clone();
    assert_eq!((betrag, case.as_str()), (d("23.80"), CASE));
    assert!(["5200", "3200"].contains(&goods.as_str()) && ["1792", "3630"].contains(&clearing.as_str()), "{rows:?}");
    // the receipt is no expense in the EÜR (it counts when paid)
    assert_eq!(ausgaben(&euer::report(db, &Default::default()).await.unwrap()), ausgaben(&euer0));
    // idempotent: once more for the same movement books nothing, a second row is refused
    let mut tx = db.begin("t").await.unwrap();
    let lr = crud::get_tx(&mut tx, "bestellen", l1).await.unwrap().unwrap();
    let o = on_receipt(&mut tx, &a, &lr, &[Movement { bewegung_id: m1, stueck: 20.0 }], Some(1.0), today()).await.unwrap();
    assert!(o.buchungen.is_empty(), "{o:?}");
    tx.commit().await.unwrap();
    let chart = db.query(&format!("SELECT Kontenrahmen FROM elager_buchung WHERE Bewegung_ID = {m1}"), &[]).await.unwrap()[0].text("kontenrahmen").unwrap_or_default();
    let e = db
        .execute_raw(&format!(
            "INSERT INTO elager_buchung (Buchungsnr, Belegdatum, Erfasst_Am, Soll_Konto, Haben_Konto, Kontenrahmen, Betrag, Buchungsfall, Belegart, Periode, Bewegung_ID) \
             VALUES ('WERE-SQL-1', '{}', '2026-01-01 10:00:00', '{goods}', '{clearing}', '{}', 1, 'we_re_verrechnung', 'Rechnung', '{}', {m1})",
            today(),
            chart.trim(),
            journal::period(today())
        ))
        .await
        .expect_err("a second receipt booking of the movement");
    assert!(format!("{e:#}").contains("schon gebucht"), "{e:#}");
    assert_eq!(rows_of(db, m1).await.len(), 1);

    // 3 × 2.00 = 6.00 net, 7.14 gross
    let r2 = receive(db, &a, l2, 3.0).await;
    let m2 = r2.booking.bewegung_id;
    assert_eq!(rows_of(db, m2).await[0].2, d("7.14"));
    assert_eq!(open_of(db, bid).await, d("30.94"));
    let list = open_list(db, &Filter { adr_id: Some(f.sup), ..Default::default() }).await.unwrap();
    assert_eq!(list.positionen.len(), 2, "{:?}", list.positionen);
    assert!(list.je_bestellung.iter().any(|g| g.id == Some(bid) && g.offen == d("30.94") && g.positionen == 2), "{:?}", list.je_bestellung);
    assert!(list.positionen.iter().all(|p| p.tage == Some(0) && p.bestellung_id == Some(bid)));
    // the trial balance shows the open total on the clearing account
    let tb = ledger::trial_balance(db, None, None).await.unwrap();
    let on: Decimal = tb.zeilen.iter().filter(|z| z.konto == clearing).map(|z| z.haben - z.soll).sum();
    assert!(on >= d("30.94"), "{on}");

    // a partial invoice of 20.00: cleared on the oldest receipt, nothing more as expense
    let e1 = incoming::create(db, &a, &doc(f.sup, bid, "WERE-1", "20.00"), None, false).await.unwrap();
    let plan = incoming::release_plan(db, e1.id).await.unwrap();
    let c = plan.we_re.clone().expect("clearing planned");
    assert_eq!((c.offen_vorher, c.verrechnet, c.aufwand, c.offen_nachher), (d("30.94"), d("20.00"), d("0.00"), d("10.94")));
    assert!(c.hinweise.iter().any(|h| h.contains("Schlussrechnung")), "{:?}", c.hinweise);
    let b1 = incoming::release(db, &a, e1.id).await.unwrap();
    assert_eq!(b1.buchungen.len(), 1, "only the clearing: {b1:?}");
    assert_eq!(b1.saldo, Some(d("20.00")), "the payable is the whole document");
    assert_eq!(open_of(db, bid).await, d("10.94"));
    let rows = rows_of(db, m1).await;
    assert_eq!((rows[1].0.as_str(), rows[1].2), (clearing.as_str(), d("20.00")));
    // paid: the EÜR shows the 20.00 as goods expense
    incoming::record_payment(db, &a, e1.id, &Default::default()).await.unwrap();
    assert_eq!(ausgaben(&euer::report(db, &Default::default()).await.unwrap()) - ausgaben(&euer0), d("20.00"));

    // the rest of line 1: 30 pieces, 35.70
    let r3 = receive(db, &a, l1, 3.0).await;
    let m3 = r3.booking.bewegung_id;
    assert_eq!(rows_of(db, m3).await[0].2, d("35.70"));
    assert_eq!(open_of(db, bid).await, d("46.64"));

    // an invoice above the receipts: all cleared, 3.36 price difference to the expense
    let e2 = incoming::create(db, &a, &doc(f.sup, bid, "WERE-2", "50.00"), None, false).await.unwrap();
    let b2 = incoming::release(db, &a, e2.id).await.unwrap();
    assert_eq!(b2.buchungen.len(), 4, "three clearings and the difference: {b2:?}");
    assert_eq!(open_of(db, bid).await, d("0.00"));
    let sql = format!("SELECT {} FROM elager_buchung WHERE Eingangsbeleg_ID = {} AND Bewegung_ID IS NULL", decimal::select(db.backend, "Betrag", "betrag"), e2.id);
    let diff = db.query(&sql, &[]).await.unwrap();
    assert_eq!(diff.len(), 1);
    assert_eq!(decimal::get(&diff[0], "betrag").unwrap(), Some(d("3.36")));
    assert_eq!(rows_of(db, m1).await.iter().filter(|r| r.0 == clearing).map(|r| r.2).sum::<Decimal>(), d("23.80"), "never more than open");
    // cancelled: the receipts are open again
    incoming::cancel(db, &a, e2.id, None).await.unwrap();
    assert_eq!(open_of(db, bid).await, d("46.64"));

    // a final invoice below the receipts: the rest cleared against the expense
    let e3 = incoming::create(db, &a, &doc_in(f.sup, bid, "WERE-3", "40.00", prj), None, false).await.unwrap();
    let fin = incoming::ReleaseOptions { schlussrechnung: true };
    let c = incoming::release_plan_with(db, e3.id, &fin).await.unwrap().we_re.unwrap();
    assert_eq!((c.verrechnet, c.ausgleich, c.aufwand, c.offen_nachher), (d("40.00"), d("6.64"), d("0.00"), d("0.00")));
    let b3 = incoming::release_with(db, &a, e3.id, &fin).await.unwrap();
    assert_eq!(b3.saldo, Some(d("40.00")));
    assert_eq!(open_of(db, bid).await, d("0.00"));
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {} AND Buchungsfall = '{ADJUST}'", e3.id)).await, 1);
    // the project bears the invoice, not the receipts
    assert_eq!(material(db, prj).await, d("40.00"));

    // invoice first, goods later: the receipt takes the expense back once
    let l4 = line(db, &f, 2.0, 1.0, Some(5.0)).await;
    let bid2 = order(db, &a, &[l4]).await;
    let e4 = incoming::create(db, &a, &doc_in(f.sup, bid2, "WERE-4", "11.90", prj), None, false).await.unwrap();
    let plan = incoming::release_plan(db, e4.id).await.unwrap();
    assert!(plan.we_re.as_ref().is_some_and(|c| c.verrechnet.is_zero() && c.hinweise.iter().any(|h| h.contains("kein Wareneingang offen"))), "{:?}", plan.we_re);
    incoming::release(db, &a, e4.id).await.unwrap();
    let r4 = receive(db, &a, l4, 2.0).await;
    assert_eq!(r4.buchungen.len(), 2, "receipt and match: {r4:?}");
    assert_eq!(open_of(db, bid2).await, d("0.00"));
    assert_eq!(material(db, prj).await, d("51.90"), "the receipt after the invoice changes nothing");
    let rows = rows_of(db, r4.booking.bewegung_id).await;
    assert_eq!((rows[1].0.as_str(), rows[1].1.as_str(), rows[1].2, rows[1].3.as_str()), (clearing.as_str(), goods.as_str(), d("11.90"), ADJUST));
    // the document cancelled: the receipt is open again
    incoming::cancel(db, &a, e4.id, None).await.unwrap();
    assert_eq!(open_of(db, bid2).await, d("11.90"));
    assert_eq!(material(db, prj).await, d("40.00"));

    // backfill: a receipt before its purchase order existed
    let l5 = line(db, &f, 4.0, 1.0, Some(1.0)).await;
    let r5 = receive(db, &a, l5, 2.0).await;
    assert!(r5.buchungen.is_empty());
    let m5 = r5.booking.bewegung_id;
    db.execute_raw(&format!("UPDATE bestellen SET Status = 0 WHERE ID = {l5}")).await.unwrap();
    let bid3 = order(db, &a, &[l5]).await;
    let seit = today() - chrono::Duration::days(1);
    let dry = backfill(db, &a, &BackfillInput { seit, dry_run: true }).await.unwrap();
    let cand = dry.kandidaten.iter().find(|c| c.bewegung_id == m5).expect("listed");
    assert_eq!((cand.betrag, cand.bestellen_id), (Some(d("2.38")), l5));
    assert!(dry.buchungen.is_empty());
    assert!(rows_of(db, m5).await.is_empty(), "a dry run books nothing");
    assert!(!dry.kandidaten.iter().any(|c| [m1, m2, m3].contains(&c.bewegung_id)), "booked receipts are not listed");
    let done = backfill(db, &a, &BackfillInput { seit, dry_run: false }).await.unwrap();
    assert!(!done.buchungen.is_empty(), "{done:?}");
    assert_eq!(rows_of(db, m5).await.len(), 1);
    assert_eq!(open_of(db, bid3).await, d("2.38"));
    let again = backfill(db, &a, &BackfillInput { seit, dry_run: true }).await.unwrap();
    assert!(!again.kandidaten.iter().any(|c| c.bewegung_id == m5));

    // DATEV: balanced, the clearing account is no creditor
    let s = datev::summary(db, &a, Some(today().with_day(1).unwrap()), Some(today())).await.unwrap();
    assert_eq!(s.summe_soll, s.summe_haben);
    assert!(s.fehler.iter().chain(s.warnungen.iter()).all(|w| !w.contains(&clearing)), "{:?} {:?}", s.fehler, s.warnungen);
}

#[tokio::test]
async fn goods_received_not_invoiced() {
    let (_dir, db) = setup(true, "2020-01-01").await;
    Box::pin(suite(&db)).await;
}

/// Regular taxation (net) and a receipt in a locked month: booked on the
/// first day of the first open month, the text names the receipt date.
#[tokio::test]
async fn locked_month_and_net() {
    let (_dir, db) = setup(false, "2001-01-01").await;
    let a = actor();
    let f = fx(&db, &a).await;
    let l = line(&db, &f, 2.0, 1.0, Some(3.0)).await;
    order(&db, &a, &[l]).await;
    db.execute_raw("INSERT INTO elager_periode (Periode, Festgeschrieben_Am, Festgeschrieben_Von) VALUES ('2001-03', '2001-04-10 00:00:00', 'test')").await.unwrap();
    // a receipt of March 2001 without its booking: the backfill books it
    let mut tx = db.begin_stock("t").await.unwrap();
    let b = stock::Booking { bauteilkiste_id: Some(f.place), variante_id: Some(f.var), delta: 2.0, bestellen_id: Some(l), epreis: Some(3.0), ..Default::default() };
    let bk = stock::book_in_tx(&mut tx, &a, &b).await.unwrap();
    tx.execute(&format!("UPDATE bauteilbewegung SET Datum = '2001-03-10' WHERE ID = {}", bk.bewegung_id), &[]).await.unwrap();
    tx.commit().await.unwrap();
    let seit = NaiveDate::from_ymd_opt(2001, 1, 1).unwrap();
    let r = backfill(&db, &a, &BackfillInput { seit, dry_run: false }).await.unwrap();
    assert_eq!(r.buchungen.len(), 1, "{r:?}");
    let sql = format!("SELECT Periode, Text, {} FROM elager_buchung WHERE Bewegung_ID = {}", decimal::select(db.backend, "Betrag", "betrag"), bk.bewegung_id);
    let rows = db.query(&sql, &[]).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text("periode").as_deref(), Some("2001-04"));
    assert!(rows[0].text("text").is_some_and(|t| t.contains("Beleg vom 10.03.2001")), "{:?}", rows[0]);
    assert_eq!(decimal::get(&rows[0], "betrag").unwrap(), Some(d("6.00")), "net");
}

/// PostgreSQL and MariaDB (company and bank account of the invoice suite).
pub(crate) async fn server_suite(db: &Db) {
    Box::pin(suite(db)).await;
}
