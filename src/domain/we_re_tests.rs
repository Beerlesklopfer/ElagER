// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Goods received not invoiced (WE/RE, v43) on SQLite and – through
//! `invoice::tests::server_suite` – on PostgreSQL and MariaDB: a receipt with
//! a price books once (with and without a purchase order), without a price
//! not at all, the release of an incoming document clears exactly (partial
//! delivery, partial and final invoice, price difference; by purchase order,
//! by the supplier's order number, by choice), cancelling re-opens, a receipt
//! after the invoice is matched, settling by hand, taking a receipt back
//! (full, partial, after the invoice), the backfill only books what was
//! chosen. Invented data.

use super::*;
use crate::data;
use crate::db::crud;
use crate::db::test_db;
use crate::domain::orders::{self, Receive};
use crate::domain::codes::{BEST_BESTELLT, BEST_TEILLIEFERUNG};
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

pub(crate) async fn setup(small_business: bool, from: &str) -> (tempfile::TempDir, Db) {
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

/// A supplier and a part with two places in one box.
pub(crate) struct Fx {
    pub(crate) sup: i64,
    var: i64,
    place: i64,
    place2: i64,
}

/// The next free ID of `table` (EleLa tables without automatic IDs on the
/// server databases of the invoice suite: `adr`, `projekt`).
async fn next_id(db: &Db, table: &str) -> i64 {
    count(db, &format!("SELECT COALESCE(MAX(ID), 0) + 1 FROM {table}")).await
}

async fn supplier(db: &Db, name: &str) -> i64 {
    let id = next_id(db, "adr").await;
    db.execute_raw(&format!("INSERT INTO adr (ID, Bezeichnung, Firma) VALUES ({id}, '{name}', '{name} GmbH')")).await.unwrap();
    id
}

pub(crate) async fn fx(db: &Db, a: &Actor, tag: &str) -> Fx {
    let sup = supplier(db, &format!("WE/RE Versand {tag}")).await;
    let mut tx = db.begin("t").await.unwrap();
    let typ = crud::insert(&mut tx, "tree_typ", &data! {"bezeichnung" => format!("WE/RE-Test {tag}"), "id_id" => 0}).await.unwrap();
    let kiste = crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => format!("WE/RE-Kiste {tag}"), "groesse" => "4x2"}).await.unwrap();
    let part = crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => typ, "bezeichnung" => format!("Elko 100µ {tag}")}).await.unwrap();
    let var = crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => part, "bezeichnung" => "radial"}).await.unwrap();
    tx.commit().await.unwrap();
    let place = stock::create_entry(db, a, var, kiste, Some("01".into()), None, None).await.unwrap();
    let place2 = stock::create_entry(db, a, var, kiste, Some("02".into()), None, None).await.unwrap();
    Fx { sup, var, place, place2 }
}

/// An open order line at the supplier with the supplier's order number
/// `auftrag`: `menge` packs of `vpe` pieces at `preis` per pack (None: no price).
pub(crate) async fn line_at(db: &Db, f: &Fx, menge: f64, vpe: f64, preis: Option<f64>, auftrag: &str) -> i64 {
    let mut tx = db.begin("t").await.unwrap();
    let part = crud::get_tx(&mut tx, "bauteilvariante", f.var).await.unwrap().unwrap().int("bauteil_id");
    let id = crud::insert(
        &mut tx,
        "bestellen",
        &data! {"bauteil_id" => part, "bauteilvariante_id" => f.var, "bezeichnung" => "Elko 100µ", "auftrag" => auftrag, "status" => 1, "menge" => menge,
            "uselief12" => 1, "lief1_adr_id" => f.sup, "lief1_mengevpe" => vpe, "lief1_epreis" => preis, "archiv" => 0, "bauteilkiste_id" => f.place},
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    id
}

async fn line(db: &Db, f: &Fx, menge: f64, vpe: f64, preis: Option<f64>) -> i64 {
    line_at(db, f, menge, vpe, preis, "WERE").await
}

async fn receive(db: &Db, a: &Actor, id: i64, menge: f64) -> orders::Received {
    orders::receive(db, a, id, &Receive { menge: Some(menge), ..Default::default() }).await.unwrap()
}

/// A purchase order of `lines`, marked sent (only sent ones count for WE/RE).
pub(crate) async fn order(db: &Db, a: &Actor, lines: &[i64]) -> i64 {
    db.execute_raw(&format!("UPDATE bestellen SET Status = 0 WHERE ID IN ({})", lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join(","))).await.unwrap();
    let id = po::create(db, a, &po::NewPurchaseOrder { positionen: lines.to_vec(), ..Default::default() }).await.unwrap().id;
    db.execute_raw(&format!(
        "UPDATE {} SET Status = '{}', Datei = 'test.pdf', Sha256 = '{}' WHERE ID = {id}",
        po::TABLE,
        po::SENT,
        "0".repeat(64)
    ))
    .await
    .unwrap();
    db.execute_raw(&format!("UPDATE bestellen SET Status = 1 WHERE ID IN ({})", lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join(","))).await.unwrap();
    id
}

async fn open_of(db: &Db, bid: i64) -> Decimal {
    open_list(db, &Filter { bestellung_id: Some(bid), ..Default::default() }).await.unwrap().summe
}

/// Open WE/RE of one receipt (movement).
async fn open_move_of(db: &Db, m: i64) -> Decimal {
    open_list(db, &Default::default()).await.unwrap().positionen.iter().find(|p| p.bewegung_id == m).map(|p| p.offen).unwrap_or_default()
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

/// A document without purchase order, naming the supplier's order number `auftrag`.
fn plain_doc(sup: i64, nr: &str, brutto: &str, auftrag: Option<&str>) -> Map<String, J> {
    let mut m = map(json!({ "adr_id": sup, "fremd_belegnr": nr, "belegdatum": today().to_string(), "brutto": brutto, "buchungsfall": "wareneingang" }));
    if let Some(a) = auftrag {
        m.insert("lieferant_auftrag".into(), json!(a));
    }
    m
}

/// A stock receipt of order line `l` without its WE/RE booking (as EleLa or
/// an ElagER before v43 wrote it), the movement's EPreis deliberately wrong.
async fn bare_receipt(db: &Db, a: &Actor, f: &Fx, l: i64, stueck: f64) -> i64 {
    let mut tx = db.begin_stock("t").await.unwrap();
    let b = stock::Booking { bauteilkiste_id: Some(f.place), variante_id: Some(f.var), delta: stueck, bestellen_id: Some(l), epreis: Some(99.0), ..Default::default() };
    let bk = stock::book_in_tx(&mut tx, a, &b).await.unwrap();
    tx.commit().await.unwrap();
    bk.bewegung_id
}

/// Material of project `p` in the result per project.
async fn material(db: &Db, p: i64) -> Decimal {
    crate::domain::projectresult::project(db, p, &Default::default()).await.unwrap().aufwand_nach_art.material
}

fn opts(bewegungen: Option<Vec<i64>>, schlussrechnung: bool) -> incoming::ReleaseOptions {
    incoming::ReleaseOptions { schlussrechnung, bewegungen, ..Default::default() }
}

/// The whole flow on one database (small business: gross with 19 %).
pub(crate) async fn suite(db: &Db) {
    let a = actor();
    let f = fx(db, &a, "A").await;
    let prj = next_id(db, "projekt").await;
    db.execute_raw(&format!("INSERT INTO projekt (ID, Bezeichnung) VALUES ({prj}, 'WE/RE-Projekt')")).await.unwrap();
    let ausgaben = |e: &euer::Euer| e.summe_ausgaben;
    let euer0 = euer::report(db, &Default::default()).await.unwrap();

    // no purchase order: booked under the line (supplier, order number), 1.00 net, 1.19 gross
    let l0 = line(db, &f, 1.0, 1.0, Some(1.0)).await;
    let r = receive(db, &a, l0, 1.0).await;
    assert_eq!(r.buchungen.len(), 1, "{r:?}");
    assert!(r.warnungen.is_empty(), "{r:?}");
    let m0 = r.booking.bewegung_id;
    assert_eq!(rows_of(db, m0).await[0].2, d("1.19"));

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
    let o = on_receipt(&mut tx, &a, &lr, &[Movement { bewegung_id: m1, stueck: 20.0 }], today()).await.unwrap();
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
    assert_eq!(list.positionen.len(), 3, "{:?}", list.positionen);
    assert!(list.je_bestellung.iter().any(|g| g.id == Some(bid) && g.offen == d("30.94") && g.positionen == 2), "{:?}", list.je_bestellung);
    assert!(list.je_lieferant.iter().any(|g| g.id == Some(f.sup) && g.offen == d("32.13")), "{:?}", list.je_lieferant);
    assert!(list.positionen.iter().all(|p| p.tage == Some(0)));
    assert!(list.positionen.iter().any(|p| p.bewegung_id == m0 && p.bestellung_id.is_none() && p.auftrag.as_deref() == Some("WERE")));
    // the trial balance shows the open total on the clearing account
    let tb = ledger::trial_balance(db, None, None).await.unwrap();
    let on: Decimal = tb.zeilen.iter().filter(|z| z.konto == clearing).map(|z| z.haben - z.soll).sum();
    assert!(on >= d("32.13"), "{on}");

    // a partial invoice of 20.00: cleared on the oldest receipt of the order, nothing more as expense
    let e1 = incoming::create(db, &a, &doc(f.sup, bid, "WERE-1", "20.00"), None, false).await.unwrap();
    let plan = incoming::release_plan(db, e1.id).await.unwrap();
    let c = plan.we_re.clone().expect("clearing planned");
    assert_eq!(c.regel, RULE_ORDER);
    assert_eq!((c.offen_vorher, c.verrechnet, c.aufwand, c.offen_nachher), (d("30.94"), d("20.00"), d("0.00"), d("10.94")));
    assert!(c.hinweise.iter().any(|h| h.contains("Schlussrechnung")), "{:?}", c.hinweise);
    let b1 = incoming::release(db, &a, e1.id).await.unwrap();
    assert_eq!(b1.buchungen.len(), 1, "only the clearing: {b1:?}");
    assert_eq!(b1.saldo, Some(d("20.00")), "the payable is the whole document");
    assert_eq!(open_of(db, bid).await, d("10.94"));
    assert_eq!(open_move_of(db, m0).await, d("1.19"), "the receipt without purchase order is not touched");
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
    let fin = opts(None, true);
    let c = incoming::release_plan_with(db, e3.id, &fin).await.unwrap().we_re.unwrap();
    assert_eq!((c.verrechnet, c.ausgleich, c.aufwand, c.offen_nachher), (d("40.00"), d("6.64"), d("0.00"), d("0.00")));
    let b3 = incoming::release_with(db, &a, e3.id, &fin).await.unwrap();
    assert_eq!(b3.saldo, Some(d("40.00")));
    assert!(incoming::get(db, e3.id).await.unwrap().schlussrechnung, "the final invoice is remembered");
    assert_eq!(open_of(db, bid).await, d("0.00"));
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {} AND Buchungsfall = '{ADJUST}'", e3.id)).await, 1);
    // the project bears the invoice, not the receipts
    assert_eq!(material(db, prj).await, d("40.00"));

    // invoice first, goods later: the receipt takes the expense back once and names the document
    let l4 = line(db, &f, 2.0, 1.0, Some(5.0)).await;
    let bid2 = order(db, &a, &[l4]).await;
    let e4 = incoming::create(db, &a, &doc_in(f.sup, bid2, "WERE-4", "11.90", prj), None, false).await.unwrap();
    let plan = incoming::release_plan(db, e4.id).await.unwrap();
    assert!(plan.we_re.as_ref().is_some_and(|c| c.verrechnet.is_zero() && c.hinweise.iter().any(|h| h.contains("kein Wareneingang offen"))), "{:?}", plan.we_re);
    incoming::release(db, &a, e4.id).await.unwrap();
    let r4 = receive(db, &a, l4, 2.0).await;
    assert_eq!(r4.buchungen.len(), 2, "receipt and match: {r4:?}");
    assert_eq!(r4.ausgleich.len(), 1, "{r4:?}");
    assert_eq!((r4.ausgleich[0].eingangsbeleg_id, r4.ausgleich[0].betrag), (e4.id, d("11.90")));
    assert_eq!(open_of(db, bid2).await, d("0.00"));
    assert_eq!(material(db, prj).await, d("51.90"), "the receipt after the invoice changes nothing");
    let rows = rows_of(db, r4.booking.bewegung_id).await;
    assert_eq!((rows[1].0.as_str(), rows[1].1.as_str(), rows[1].2, rows[1].3.as_str()), (clearing.as_str(), goods.as_str(), d("11.90"), ADJUST));
    // the document cancelled: the receipt is open again
    incoming::cancel(db, &a, e4.id, None).await.unwrap();
    assert_eq!(open_of(db, bid2).await, d("11.90"));
    assert_eq!(material(db, prj).await, d("40.00"));

    // backfill: a receipt without its WE/RE booking (written by EleLa), valued at the line's price
    let l5 = line_at(db, &f, 4.0, 1.0, Some(1.0), "NB-5").await;
    let m5 = bare_receipt(db, &a, &f, l5, 2.0).await;
    let seit = today() - chrono::Duration::days(1);
    let dry = backfill(db, &a, &BackfillInput { seit, dry_run: true, bewegungen: None, bestellen: None }).await.unwrap();
    let cand = dry.kandidaten.iter().find(|c| c.bewegung_id == m5).expect("listed");
    assert_eq!((cand.betrag, cand.bestellen_id, cand.gewaehlt), (Some(d("2.38")), l5, false), "the line's price, not the movement's EPreis");
    assert!(cand.pruefen.as_deref().is_some_and(|p| p.contains(&e1.belegnr) && p.contains(&e3.belegnr)), "released documents of the supplier from the receipt day on: {cand:?}");
    assert!(dry.buchungen.is_empty());
    assert!(rows_of(db, m5).await.is_empty(), "a dry run books nothing");
    assert!(!dry.kandidaten.iter().any(|c| [m0, m1, m2, m3].contains(&c.bewegung_id)), "booked receipts are not listed");
    // never everything at once
    let e = backfill(db, &a, &BackfillInput { seit, dry_run: false, bewegungen: None, bestellen: None }).await.unwrap_err();
    assert!(e.to_string().contains("ausgewählte"), "{e}");
    let done = backfill(db, &a, &BackfillInput { seit, dry_run: false, bewegungen: Some(vec![m5]), bestellen: None }).await.unwrap();
    assert_eq!(done.buchungen.len(), 1, "{done:?}");
    assert_eq!(rows_of(db, m5).await.len(), 1);
    assert_eq!(open_move_of(db, m5).await, d("2.38"));
    let again = backfill(db, &a, &BackfillInput { seit, dry_run: true, bewegungen: None, bestellen: None }).await.unwrap();
    assert!(!again.kandidaten.iter().any(|c| c.bewegung_id == m5));

    Box::pin(without_order(db, &a, &clearing, &goods)).await;
    Box::pin(reversal(db, &a, &clearing)).await;

    // DATEV: balanced, the clearing account is no creditor
    let s = datev::summary(db, &a, Some(today().with_day(1).unwrap()), Some(today())).await.unwrap();
    assert_eq!(s.summe_soll, s.summe_haben);
    assert!(s.fehler.iter().chain(s.warnungen.iter()).all(|w| !w.contains(&clearing)), "{:?} {:?}", s.fehler, s.warnungen);
}

/// Order lines without purchase order (EleLa's plain `bestellen`): cleared by
/// the supplier's order number, by choice, goods after the invoice, a final
/// invoice before the last goods, settling by hand.
async fn without_order(db: &Db, a: &Actor, clearing: &str, goods: &str) {
    let f = fx(db, a, "B").await;
    // 2 × 5.00 = 11.90 gross, 1 × 10.00 = 11.90 gross
    let la = line_at(db, &f, 2.0, 1.0, Some(5.0), "I-189846").await;
    let ma = receive(db, a, la, 2.0).await.booking.bewegung_id;
    let lb = line_at(db, &f, 1.0, 1.0, Some(10.0), "R-777").await;
    let mb = receive(db, a, lb, 1.0).await.booking.bewegung_id;
    assert_eq!((open_move_of(db, ma).await, open_move_of(db, mb).await), (d("11.90"), d("11.90")));

    // the supplier's order number (other spelling) clears its receipt, 0.60 shipping to the expense
    let e = incoming::create(db, a, &plain_doc(f.sup, "B-1", "12.50", Some("i 189846")), None, false).await.unwrap();
    let c = incoming::release_plan(db, e.id).await.unwrap().we_re.expect("planned");
    assert_eq!((c.regel, c.verrechnet, c.aufwand), (RULE_NUMBER, d("11.90"), d("0.60")));
    assert_eq!(c.kandidaten.len(), 2, "{:?}", c.kandidaten);
    let b = incoming::release(db, a, e.id).await.unwrap();
    assert_eq!(b.saldo, Some(d("12.50")));
    assert_eq!(open_move_of(db, ma).await, d("0.00"));
    assert_eq!(open_move_of(db, mb).await, d("11.90"));

    // no order number: nothing assigned, the supplier's open receipts offered
    let e = incoming::create(db, a, &plain_doc(f.sup, "B-2", "11.90", None), None, false).await.unwrap();
    let c = incoming::release_plan(db, e.id).await.unwrap().we_re.expect("offered");
    assert_eq!((c.regel, c.verrechnet), (RULE_NONE, d("0.00")));
    assert!(c.kandidaten.iter().any(|k| k.bewegung_id == mb && !k.gewaehlt), "{:?}", c.kandidaten);
    assert!(c.hinweise.iter().any(|h| h.contains("keiner ist diesem Beleg zugeordnet")), "{:?}", c.hinweise);
    // a receipt of another supplier or none open cannot be chosen
    let err = incoming::release_plan_with(db, e.id, &opts(Some(vec![ma]), false)).await.unwrap_err();
    assert!(err.to_string().contains("kein offener Wareneingang"), "{err}");
    // chosen: cleared
    let c = incoming::release_plan_with(db, e.id, &opts(Some(vec![mb]), false)).await.unwrap().we_re.unwrap();
    assert_eq!((c.regel, c.verrechnet, c.aufwand), (RULE_SELECTION, d("11.90"), d("0.00")));
    incoming::release_with(db, a, e.id, &opts(Some(vec![mb]), false)).await.unwrap();
    assert_eq!(open_move_of(db, mb).await, d("0.00"));

    // goods after the invoice: the receipt names the document and the amount
    let lc = line_at(db, &f, 1.0, 1.0, Some(4.0), "R-888").await;
    let e = incoming::create(db, a, &plain_doc(f.sup, "B-3", "4.76", Some("R-888")), None, false).await.unwrap();
    incoming::release(db, a, e.id).await.unwrap();
    let r = receive(db, a, lc, 1.0).await;
    assert_eq!(r.ausgleich.len(), 1, "{r:?}");
    assert_eq!((r.ausgleich[0].eingangsbeleg_id, r.ausgleich[0].betrag), (e.id, d("4.76")));
    assert_eq!(open_move_of(db, r.booking.bewegung_id).await, d("0.00"));

    // a final invoice before the last goods: the later receipt is cleared completely
    let ld = line_at(db, &f, 2.0, 1.0, Some(5.0), "R-999").await;
    let md1 = receive(db, a, ld, 1.0).await.booking.bewegung_id;
    let e = incoming::create(db, a, &plain_doc(f.sup, "B-4", "5.00", Some("R-999")), None, false).await.unwrap();
    let c = incoming::release_plan_with(db, e.id, &opts(None, true)).await.unwrap().we_re.unwrap();
    assert_eq!((c.verrechnet, c.ausgleich), (d("5.00"), d("0.95")));
    incoming::release_with(db, a, e.id, &opts(None, true)).await.unwrap();
    assert_eq!(open_move_of(db, md1).await, d("0.00"));
    let r = receive(db, a, ld, 1.0).await;
    assert_eq!(r.ausgleich.iter().map(|s| s.betrag).sum::<Decimal>(), d("5.95"), "{r:?}");
    assert!(r.ausgleich.iter().all(|s| s.eingangsbeleg_id == e.id));
    assert_eq!(open_move_of(db, r.booking.bewegung_id).await, d("0.00"));

    // settled by hand: no invoice will come
    let le = line_at(db, &f, 1.0, 1.0, Some(2.0), "S-1").await;
    let me = receive(db, a, le, 1.0).await.booking.bewegung_id;
    let no_reason = settle(db, a, &SettleInput { bewegungen: Some(vec![me]), ..Default::default() }).await.unwrap_err();
    assert!(no_reason.to_string().contains("Grund"), "{no_reason}");
    let s = settle(db, a, &SettleInput { bewegungen: Some(vec![me]), grund: Some("keine Rechnung mehr zu erwarten".into()), ..Default::default() }).await.unwrap();
    assert_eq!(s.positionen.len(), 1);
    assert_eq!((s.positionen[0].offen, s.positionen[0].soll.as_str(), s.positionen[0].haben.as_str()), (d("2.38"), clearing, goods));
    assert_eq!(open_move_of(db, me).await, d("0.00"));
    let twice = settle(db, a, &SettleInput { bewegungen: Some(vec![me]), grund: Some("nochmal".into()), ..Default::default() }).await.unwrap_err();
    assert!(twice.to_string().contains("kein offener Wareneingang"), "{twice}");
    // the trial balance: nothing of this supplier left on WE/RE
    let list = open_list(db, &Filter { adr_id: Some(f.sup), ..Default::default() }).await.unwrap();
    assert_eq!(list.summe, d("0.00"), "{:?}", list.positionen);
}

/// Taking receipts back: partial, full, after the invoice (credit note
/// clears the debit), not enough stock.
async fn reversal(db: &Db, a: &Actor, clearing: &str) {
    let f = fx(db, a, "C").await;
    // 4 pieces at 1.00 = 4.76 gross
    let l = line_at(db, &f, 4.0, 1.0, Some(1.0), "RV-1").await;
    let m = receive(db, a, l, 4.0).await.booking.bewegung_id;
    let r = reverse_receipt(db, a, m, &ReverseInput { stueck: Some(1.0), grund: Some("falsch gezählt".into()) }).await.unwrap();
    assert_eq!((r.stueck, r.rest, r.betrag, r.status), (1.0, 3.0, Some(d("1.19")), BEST_TEILLIEFERUNG), "{r:?}");
    assert!(r.differenz.is_none());
    assert_eq!(open_move_of(db, m).await, d("3.57"));
    let rows = rows_of(db, m).await;
    assert_eq!((rows[1].0.as_str(), rows[1].3.as_str()), (clearing, RETURN));
    let r = reverse_receipt(db, a, m, &ReverseInput::default()).await.unwrap();
    assert_eq!((r.stueck, r.rest, r.betrag, r.status, r.geliefert_vpe), (3.0, 0.0, Some(d("3.57")), BEST_BESTELLT, 0.0), "{r:?}");
    assert_eq!(open_move_of(db, m).await, d("0.00"));
    let e = reverse_receipt(db, a, m, &ReverseInput::default()).await.unwrap_err();
    assert!(e.to_string().contains("schon vollständig"), "{e}");
    let receipts = line_receipts(db, l).await.unwrap();
    assert_eq!((receipts[0].zurueck, receipts[0].rest), (4.0, 0.0));

    // after the invoice: WE/RE in debit until the supplier's credit note clears it
    let l2 = line_at(db, &f, 1.0, 1.0, Some(4.0), "RV-2").await;
    let m2 = receive(db, a, l2, 1.0).await.booking.bewegung_id;
    let e = incoming::create(db, a, &plain_doc(f.sup, "C-1", "4.76", Some("RV-2")), None, false).await.unwrap();
    incoming::release(db, a, e.id).await.unwrap();
    assert_eq!(open_move_of(db, m2).await, d("0.00"));
    let r = reverse_receipt(db, a, m2, &ReverseInput::default()).await.unwrap();
    assert_eq!((r.betrag, r.differenz), (Some(d("4.76")), Some(d("4.76"))), "{r:?}");
    assert!(r.warnungen.iter().any(|w| w.contains("Gutschrift")), "{r:?}");
    assert_eq!(open_move_of(db, m2).await, d("-4.76"));
    let mut cn = plain_doc(f.sup, "C-1G", "4.76", Some("RV-2"));
    cn.insert("belegtyp".into(), json!("381"));
    let g = incoming::create(db, a, &cn, None, false).await.unwrap();
    let c = incoming::release_plan(db, g.id).await.unwrap().we_re.expect("credit note clears");
    assert!(c.gutschrift && c.verrechnet == d("4.76"), "{c:?}");
    incoming::release(db, a, g.id).await.unwrap();
    assert_eq!(open_move_of(db, m2).await, d("0.00"));

    // not enough stock at the place: refused, nothing changed
    let l3 = line_at(db, &f, 2.0, 1.0, Some(1.0), "RV-3").await;
    let m3 = orders::receive(db, a, l3, &Receive { menge: Some(2.0), bauteilkiste_id: Some(f.place2), ..Default::default() }).await.unwrap().booking.bewegung_id;
    let mut tx = db.begin_stock("t").await.unwrap();
    stock::book_in_tx(&mut tx, a, &stock::Booking { bauteilkiste_id: Some(f.place2), delta: -1.0, ..Default::default() }).await.unwrap();
    tx.commit().await.unwrap();
    let e = reverse_receipt(db, a, m3, &ReverseInput::default()).await.unwrap_err();
    assert!(e.to_string().contains("Nicht genug Bestand"), "{e}");
    assert_eq!(open_move_of(db, m3).await, d("2.38"));
    assert_eq!(line_receipts(db, l3).await.unwrap()[0].zurueck, 0.0);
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
    let f = fx(&db, &a, "N").await;
    let l = line(&db, &f, 2.0, 1.0, Some(3.0)).await;
    order(&db, &a, &[l]).await;
    db.execute_raw("INSERT INTO elager_periode (Periode, Festgeschrieben_Am, Festgeschrieben_Von) VALUES ('2001-03', '2001-04-10 00:00:00', 'test')").await.unwrap();
    // a receipt of March 2001 without its booking: the backfill books it
    let m = bare_receipt(&db, &a, &f, l, 2.0).await;
    db.execute_raw(&format!("UPDATE bauteilbewegung SET Datum = '2001-03-10' WHERE ID = {m}")).await.unwrap();
    let seit = NaiveDate::from_ymd_opt(2001, 1, 1).unwrap();
    let r = backfill(&db, &a, &BackfillInput { seit, dry_run: false, bewegungen: None, bestellen: Some(vec![l]) }).await.unwrap();
    assert_eq!(r.buchungen.len(), 1, "{r:?}");
    let sql = format!("SELECT Periode, Text, {} FROM elager_buchung WHERE Bewegung_ID = {m}", decimal::select(db.backend, "Betrag", "betrag"));
    let rows = db.query(&sql, &[]).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text("periode").as_deref(), Some("2001-04"));
    assert!(rows[0].text("text").is_some_and(|t| t.contains("Beleg vom 10.03.2001")), "{:?}", rows[0]);
    assert_eq!(decimal::get(&rows[0], "betrag").unwrap(), Some(d("6.00")), "net, the purchase order's price");
}

/// A broken account mapping never blocks a receipt: stock booked, a warning.
#[tokio::test]
async fn misconfigured_bookkeeping_warns() {
    let (_dir, db) = setup(true, "2020-01-01").await;
    let a = actor();
    let f = fx(&db, &a, "M").await;
    db.execute_raw("UPDATE elager_konto_zuordnung SET Konto = (SELECT z.Konto FROM elager_konto_zuordnung z WHERE z.Buchungsfall = 'wareneingang' AND z.Kontenrahmen = elager_konto_zuordnung.Kontenrahmen) WHERE Buchungsfall = 'we_re_verrechnung'")
        .await
        .unwrap();
    let l = line(&db, &f, 1.0, 1.0, Some(1.0)).await;
    let r = receive(&db, &a, l, 1.0).await;
    assert!(r.buchungen.is_empty() && r.warnungen.iter().any(|w| w.contains("dasselbe Konto")), "{r:?}");
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM bauteilbewegung WHERE ID = {}", r.booking.bewegung_id)).await, 1);
    // a company version missing on the day: a warning, no booking
    let (_dir2, db2) = setup(true, "2099-01-01").await;
    let f2 = fx(&db2, &a, "M2").await;
    let l2 = line(&db2, &f2, 1.0, 1.0, Some(1.0)).await;
    let r = receive(&db2, &a, l2, 1.0).await;
    assert!(r.buchungen.is_empty() && r.warnungen.iter().any(|w| w.contains("keine Firmendaten")), "{r:?}");
}

/// A v41 database (before WE/RE) is raised to v43: the journal column, the
/// reversal table, the columns of the incoming documents and their triggers.
#[tokio::test]
async fn upgrade_v41_to_v43() {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    // back to v41: the triggers of the changed tables go first (they name the columns)
    let trig = db
        .query("SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name IN ('elager_buchung', 'elager_eingangsbeleg', 'elager_we_ruecknahme')", &[])
        .await
        .unwrap();
    let mut ddl: Vec<String> = trig.iter().map(|r| format!("DROP TRIGGER {}", r.text("name").unwrap())).collect();
    ddl.extend([
        "DROP INDEX elager_buchung_bew_ix".to_string(),
        "ALTER TABLE elager_buchung DROP COLUMN Bewegung_ID".to_string(),
        "ALTER TABLE elager_eingangsbeleg DROP COLUMN Lieferant_Auftrag".to_string(),
        "ALTER TABLE elager_eingangsbeleg DROP COLUMN Schlussrechnung".to_string(),
        "DROP TABLE elager_we_ruecknahme".to_string(),
        "UPDATE elager_meta SET val = 41 WHERE name = 'ddl_version'".to_string(),
    ]);
    db.execute_raw(&ddl.join(";\n")).await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(!available(&*db.schema().await));
    assert!(!incoming::has_order_ref(&*db.schema().await));
    assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(41));
    let schema = db.schema().await.clone();
    assert!(journal::has_movement(&schema) && schema.has_table(RETURNS) && incoming::has_order_ref(&schema));
    // the triggers are back: one receipt booking per movement, reversals append-only
    let n = count(&db, "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND tbl_name IN ('elager_buchung', 'elager_eingangsbeleg', 'elager_we_ruecknahme')").await;
    assert_eq!(n as usize, trig.len(), "{trig:?}");
    // idempotent
    assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), None);
}

/// PostgreSQL and MariaDB (company and bank account of the invoice suite).
pub(crate) async fn server_suite(db: &Db) {
    // the EleLa stock tables goods receipts write, with automatic IDs; created
    // here because the purchase order suite replaces some of them by reduced ones
    for s in crate::domain::invoice::tests::elela_stock_tables(db.backend) {
        db.execute_raw(&s).await.unwrap();
    }
    // the purchase order suite left sent purchase orders on order lines 1, 2, …:
    // new lines and movements start far above, so none of them is matched
    for t in ["bestellen", "bauteilbewegung"] {
        let s = match db.backend {
            crate::db::Backend::Postgres => format!("ALTER SEQUENCE {t}_id_seq RESTART WITH 100000"),
            _ => format!("ALTER TABLE {t} AUTO_INCREMENT = 100000"),
        };
        db.execute_raw(&s).await.unwrap();
    }
    db.reload_schema().await.unwrap();
    Box::pin(suite(db)).await;
}

/// The display state of an order line (Nutzer 19.12.2026), derived on reading
/// and never written into EleLa's column: `ab_erhalten` while ordered with a
/// received order confirmation (new or applied – not one set aside),
/// `abgeschlossen` once stored and the supplier invoice cleared against the
/// receipt is released and fully paid; a payment reversal reverts it.
#[tokio::test]
async fn order_display_states() {
    let (_dir, db) = setup(true, "2020-01-01").await;
    let a = actor();
    let f = fx(&db, &a, "S").await;
    let l = line_at(&db, &f, 2.0, 1.0, Some(5.0), "AUF-77").await;
    let other = line_at(&db, &f, 1.0, 1.0, Some(5.0), "AUF-78").await;
    let shown = |rows: &[crate::db::Row], id: i64| rows.iter().find(|r| r.int("id") == Some(id)).and_then(|r| r.text(orders::DISPLAY_KEY));
    let list = || async { orders::list(&db, &Default::default()).await.unwrap() };
    let rows = list().await;
    assert_eq!(shown(&rows, l).as_deref(), Some("bestellt"));

    // an order confirmation assigned to the line
    db.execute_raw("INSERT INTO elager_auftragsbestaetigung (Mail_Key, Status, Adr_ID) VALUES ('k1', 'neu', 1)").await.unwrap();
    let ab = count(&db, "SELECT MAX(ID) FROM elager_auftragsbestaetigung").await;
    db.execute_raw(&format!("INSERT INTO elager_auftragsbestaetigung_pos (AB_ID, Nr, Bestellen_ID) VALUES ({ab}, 1, {l})")).await.unwrap();
    let rows = list().await;
    assert_eq!((shown(&rows, l).as_deref(), shown(&rows, other).as_deref()), (Some(orders::SHOW_AB), Some("bestellt")));
    assert_eq!(count(&db, &format!("SELECT Status FROM bestellen WHERE ID = {l}")).await, 1, "EleLa's column stays");
    let only = orders::list(&db, &orders::OrderFilter { anzeige: Some(vec![orders::SHOW_AB.into()]), ..Default::default() }).await.unwrap();
    assert_eq!(only.iter().filter_map(|r| r.int("id")).collect::<Vec<_>>(), vec![l]);
    assert!(orders::list(&db, &orders::OrderFilter { anzeige: Some(vec!["unsinn".into()]), ..Default::default() }).await.is_err());
    db.execute_raw(&format!("UPDATE elager_auftragsbestaetigung SET Status = 'ignoriert' WHERE ID = {ab}")).await.unwrap();
    assert_eq!(shown(&list().await, l).as_deref(), Some("bestellt"), "set aside: no AB");
    db.execute_raw(&format!("UPDATE elager_auftragsbestaetigung SET Status = 'uebernommen' WHERE ID = {ab}")).await.unwrap();
    assert_eq!(shown(&list().await, l).as_deref(), Some(orders::SHOW_AB));

    // stored: eingelagert until its invoice is released and paid
    receive(&db, &a, l, 2.0).await;
    assert_eq!(shown(&list().await, l).as_deref(), Some("eingelagert"));
    let doc = incoming::create(&db, &a, &plain_doc(f.sup, "R-77", "11.90", Some("AUF-77")), None, false).await.unwrap();
    assert_eq!(shown(&list().await, l).as_deref(), Some("eingelagert"), "not released");
    incoming::release_with(&db, &a, doc.id, &opts(None, false)).await.unwrap();
    assert_eq!(shown(&list().await, l).as_deref(), Some("eingelagert"), "not paid");
    incoming::record_payment(&db, &a, doc.id, &incoming::PaymentInput { betrag: Some(d("5.00")), ..Default::default() }).await.unwrap();
    assert_eq!(shown(&list().await, l).as_deref(), Some("eingelagert"), "partly paid");
    let p = incoming::record_payment(&db, &a, doc.id, &Default::default()).await.unwrap();
    let rows = list().await;
    assert_eq!(shown(&rows, l).as_deref(), Some(orders::SHOW_DONE));
    assert_eq!(count(&db, &format!("SELECT Status FROM bestellen WHERE ID = {l}")).await, 3, "EleLa's column stays 3");
    let done = orders::list(&db, &orders::OrderFilter { anzeige: Some(vec![orders::SHOW_DONE.into()]), ..Default::default() }).await.unwrap();
    assert_eq!(done.iter().filter_map(|r| r.int("id")).collect::<Vec<_>>(), vec![l]);
    // the reversal of the last payment opens it again
    let head = count(&db, &format!("SELECT ID FROM elager_buchung WHERE Buchungsnr = '{}'", p.buchungen[0])).await;
    incoming::cancel_payment(&db, &a, head, None).await.unwrap();
    assert_eq!(shown(&list().await, l).as_deref(), Some("eingelagert"));
}

/// `abgeschlossen` per line, not per purchase order (review of PR #212): an
/// invoice of the purchase order covering line A does not settle line B
/// received without invoice; the order number matches like WE/RE does
/// (`norm_order`); a line without WE/RE receipt booking needs a final invoice.
#[tokio::test]
async fn order_done_per_line() {
    let (_dir, db) = setup(true, "2020-01-01").await;
    let a = actor();
    let f = fx(&db, &a, "P").await;
    let shown = |rows: &[crate::db::Row], id: i64| rows.iter().find(|r| r.int("id") == Some(id)).and_then(|r| r.text(orders::DISPLAY_KEY));
    let list = || async { orders::list(&db, &Default::default()).await.unwrap() };
    let pay = |id: i64| {
        let db = &db;
        let a = &a;
        async move { incoming::record_payment(db, a, id, &Default::default()).await.unwrap() }
    };

    // purchase order with lines A and B; only A is invoiced and paid
    let la = line(&db, &f, 1.0, 1.0, Some(5.0)).await;
    let lb = line(&db, &f, 1.0, 1.0, Some(5.0)).await;
    let bid = order(&db, &a, &[la, lb]).await;
    receive(&db, &a, la, 1.0).await;
    receive(&db, &a, lb, 1.0).await;
    let ra = incoming::create(&db, &a, &doc(f.sup, bid, "R-A", "5.95"), None, false).await.unwrap();
    incoming::release_with(&db, &a, ra.id, &opts(None, false)).await.unwrap();
    pay(ra.id).await;
    let rows = list().await;
    assert_eq!((shown(&rows, la).as_deref(), shown(&rows, lb).as_deref()), (Some(orders::SHOW_DONE), Some("eingelagert")), "B is received, not invoiced");
    // B's invoice arrives and is paid: B is done as well
    let rb = incoming::create(&db, &a, &doc(f.sup, bid, "R-B", "5.95"), None, false).await.unwrap();
    incoming::release_with(&db, &a, rb.id, &opts(None, false)).await.unwrap();
    assert_eq!(shown(&list().await, la).as_deref(), Some("eingelagert"), "an unpaid invoice of the purchase order");
    pay(rb.id).await;
    let rows = list().await;
    assert_eq!((shown(&rows, la).as_deref(), shown(&rows, lb).as_deref()), (Some(orders::SHOW_DONE), Some(orders::SHOW_DONE)));

    // the order number written differently on the invoice
    let lc = line_at(&db, &f, 1.0, 1.0, Some(5.0), "I-189846").await;
    receive(&db, &a, lc, 1.0).await;
    let rc = incoming::create(&db, &a, &plain_doc(f.sup, "R-C", "5.95", Some("i 189846")), None, false).await.unwrap();
    incoming::release_with(&db, &a, rc.id, &opts(None, false)).await.unwrap();
    pay(rc.id).await;
    assert_eq!(shown(&list().await, lc).as_deref(), Some(orders::SHOW_DONE));

    // received without WE/RE booking (EleLa): only a final invoice settles it
    let ld = line_at(&db, &f, 1.0, 1.0, Some(5.0), "AUF-D").await;
    bare_receipt(&db, &a, &f, ld, 1.0).await;
    db.execute_raw(&format!("UPDATE bestellen SET Status = 3 WHERE ID = {ld}")).await.unwrap();
    let rd = incoming::create(&db, &a, &plain_doc(f.sup, "R-D", "5.95", Some("AUF-D")), None, false).await.unwrap();
    incoming::release_with(&db, &a, rd.id, &opts(None, false)).await.unwrap();
    pay(rd.id).await;
    assert_eq!(shown(&list().await, ld).as_deref(), Some("eingelagert"), "no WE/RE, no final invoice");
    let le = line_at(&db, &f, 1.0, 1.0, Some(5.0), "AUF-E").await;
    bare_receipt(&db, &a, &f, le, 1.0).await;
    db.execute_raw(&format!("UPDATE bestellen SET Status = 3 WHERE ID = {le}")).await.unwrap();
    let re = incoming::create(&db, &a, &plain_doc(f.sup, "R-E", "5.95", Some("AUF-E")), None, false).await.unwrap();
    incoming::release_with(&db, &a, re.id, &opts(None, true)).await.unwrap();
    pay(re.id).await;
    assert_eq!(shown(&list().await, le).as_deref(), Some(orders::SHOW_DONE), "final invoice");
}
