// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Fixed assets (v47) on SQLite and – through `invoice::tests::server_suite`
//! – on PostgreSQL and MariaDB: the release with the case `anlage` books the
//! asset account (supplier's invoice and Einlagebeleg) and writes the asset
//! register, the yearly depreciation run previews and books once per asset
//! and year, a reversal lets it book again, the EÜR counts the depreciation
//! and not the purchase, a document with booked depreciation is not
//! cancelled, a GWG over 800 € points to the new case, the upgrade adds the
//! cases once. Invented data.

use super::*;
use crate::db::test_db;
use crate::domain::euer;
use crate::domain::incoming::{self as inc, ReleaseOptions};
use crate::domain::incoming::KIND_DEPOSIT;
use crate::domain::ownreceipt::{self, LineIn};
use crate::domain::invoice::Store;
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

fn doc(adr: i64, nr: &str, datum: &str, brutto: &str, case: &str, text: &str) -> Map<String, J> {
    map(json!({ "adr_id": adr, "fremd_belegnr": nr, "belegdatum": datum, "brutto": brutto, "buchungsfall": case, "text": text }))
}

fn mine(list: &[Asset], ids: &[i64]) -> Vec<Asset> {
    list.iter().filter(|a| ids.contains(&a.eingangsbeleg_id)).cloned().collect()
}

/// Supplier `p`, owner `p + 1` (new on the database); the chart is SKR03.
pub(crate) async fn suite(db: &Db, store: &Store, p: i64) {
    let a = actor();
    for sql in [
        format!("INSERT INTO adr (ID, Bezeichnung, Firma, Strasse, PLZ, Ort, Land) VALUES ({p}, 'Rechnerhaus', 'Rechnerhaus GmbH', 'Bitweg 1', '10115', 'Berlin', 'DE')"),
        format!("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort) VALUES ({}, 'Inhaber Mustermann', 'Beispielweg 1', '12345', 'Musterstadt')", p + 1),
    ] {
        db.execute_raw(&sql).await.unwrap();
    }
    let nr = |s: &str| format!("A{p}-{s}");

    // a GWG over 800 € net is refused and points to the new case
    let gwg = inc::create(db, &a, &doc(p, &nr("G"), "2025-04-01", "1000.00", "gwg", "Rechner"), None, false).await.unwrap();
    let e = inc::release(db, &a, gwg.id).await.unwrap_err().to_string();
    assert!(e.contains("GWG-Grenze") && e.contains("Buchungsfall anlage") && e.contains("AfA buchen"), "{e}");
    inc::discard(db, &a, gwg.id).await.unwrap();

    // supplier's invoice as fixed asset: the plan shows the register entry, no expense
    let laptop = inc::create(db, &a, &doc(p, &nr("L"), "2025-04-10", "1299.00", "anlage", "Laptop Werkstatt"), None, false).await.unwrap();
    assert_eq!(laptop.buchungsfall.as_deref(), Some(ASSET_CASE));
    let e = inc::release_plan_with(db, laptop.id, &ReleaseOptions { afa_methode: Some("linear".into()), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("digital_1j"), "{e}");
    let plan = inc::release_plan(db, laptop.id).await.unwrap();
    assert_eq!((plan.soll_konto.as_str(), plan.haben_konto.as_str(), plan.buchungsfall.as_str()), ("0490", "1600", ASSET_CASE));
    let ap = plan.anlage.clone().expect("register entry");
    assert_eq!((ap.bezeichnung.as_str(), ap.afa_methode.as_str(), ap.nutzungsdauer_monate, ap.anschaffungskosten), ("Laptop Werkstatt", DIGITAL, 12, d("1299.00")));
    assert!(plan.we_re.is_none());
    let b = inc::release(db, &a, laptop.id).await.unwrap();
    assert_eq!((b.buchungen.len(), b.saldo), (1, Some(d("1299.00"))));
    let got = inc::get(db, laptop.id).await.unwrap();
    assert_eq!((got.buchungen[0].soll_konto.as_str(), got.buchungen[0].haben_konto.as_str()), ("0490", "1600"));
    inc::record_payment(db, &a, laptop.id, &inc::PaymentInput { am: Some(date("2025-04-20")), ..Default::default() }).await.unwrap();

    // Einlagebeleg (contribution in kind) as fixed asset: asset account to private deposits
    let input = ownreceipt::Input {
        belegdatum: Some(date("2025-06-01")),
        adr_id: Some(p + 1),
        buchungsfall: Some(ASSET_CASE.into()),
        positionen: vec![LineIn {
            bezeichnung: "Monitor 27 Zoll".into(),
            menge: d("1"),
            einzelpreis: d("450.00"),
            verkaeufer: Some("Elektromarkt".into()),
            kaufdatum: Some(date("2025-05-20")),
            ..Default::default()
        }],
        ..Default::default()
    };
    let dep = ownreceipt::create(db, store, &a, KIND_DEPOSIT, &input, vec![]).await.unwrap();
    let plan = inc::release_plan(db, dep.id).await.unwrap();
    assert_eq!((plan.soll_konto.as_str(), plan.haben_konto.as_str()), ("0490", "1890"));
    assert_eq!(plan.anlage.as_ref().map(|x| x.bezeichnung.as_str()), Some("Monitor 27 Zoll"), "the first line");
    inc::release(db, &a, dep.id).await.unwrap();

    // the register: both, cost booked, book value = cost
    let ids = [laptop.id, dep.id];
    let list = mine(&list(db).await.unwrap(), &ids);
    assert_eq!(list.len(), 2);
    assert_eq!((list[0].bezeichnung.as_str(), list[0].anschaffungsdatum, list[0].anschaffungskosten, list[0].restbuchwert), ("Laptop Werkstatt", Some(date("2025-04-10")), d("1299.00"), d("1299.00")));
    assert_eq!((list[0].konto.as_str(), list[0].status.as_str(), list[0].belegnr.as_deref()), ("0490", ACTIVE, Some(laptop.belegnr.as_str())));
    assert_eq!((list[1].bezeichnung.as_str(), list[1].anschaffungskosten), ("Monitor 27 Zoll", d("450.00")));
    // one entry per document (unique index)
    let raw = format!("INSERT INTO {TABLE} (Bezeichnung, Anschaffungsdatum, Anschaffungskosten, Eingangsbeleg_ID, Kontenrahmen, Konto, AfA_Methode, Nutzungsdauer_Monate) VALUES ('x', '2025-01-01', 1, {}, 'SKR03', '0490', 'digital_1j', 12)", laptop.id);
    assert!(db.execute_raw(&raw).await.is_err(), "one asset per document");

    // EÜR 2025 before the depreciation: the purchase is no expense
    let e = euer::report(db, &euer::Filter { jahr: Some(2025), ..Default::default() }).await.unwrap();
    assert!(!e.ausgaben.iter().any(|l| l.konto == "0490"), "{:?}", e.ausgaben);
    let n = e.nicht_erfasst.iter().find(|n| n.art == "anlage" && n.konto == "0490").expect("the payment of the asset");
    assert_eq!(n.betrag, d("-1299.00"));
    assert!(!e.ausgaben.iter().any(|l| l.konto == "4830"));

    // preview of the year: both assets in full (digital, 1 year), nothing written
    assert!(preview(db, super::super::today().year() + 1).await.is_err(), "no future year");
    let before = count(db, "SELECT COUNT(*) FROM elager_buchung").await;
    let pv = preview(db, 2025).await.unwrap();
    let pos: Vec<&DepreciationLine> = pv.positionen.iter().filter(|l| list.iter().any(|x| x.id == l.anlage_id)).collect();
    assert_eq!(pos.len(), 2, "{pv:?}");
    assert_eq!((pv.belegdatum, pos[0].betrag, pos[1].betrag), (date("2025-12-31"), d("1299.00"), d("450.00")));
    assert_eq!((pos[0].soll_konto.as_str(), pos[0].haben_konto.as_str(), pos[0].restbuchwert_nachher), ("4830", "0490", d("0.00")));
    assert!(!pv.gesperrt && pv.schon_gebucht.is_empty());
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_buchung").await, before, "a preview writes nothing");
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM {AFA_TABLE}")).await, 0);
    assert!(preview(db, 2024).await.unwrap().positionen.iter().all(|l| !list.iter().any(|x| x.id == l.anlage_id)), "acquired 2025");

    // book: AfA an Anlagekonto, one own receipt per asset
    let done = book(db, &a, 2025).await.unwrap();
    assert_eq!(done.buchungen.len(), pv.positionen.len());
    let r = db.query(&format!("SELECT Soll_Konto, Haben_Konto, Belegart, Buchungsfall, Text FROM elager_buchung WHERE Buchungsnr = '{}'", done.buchungen[0]), &[]).await.unwrap();
    assert_eq!((r[0].text("soll_konto").as_deref(), r[0].text("haben_konto").as_deref()), (Some("4830"), Some("0490")));
    assert_eq!((r[0].text("belegart").as_deref(), r[0].text("buchungsfall").as_deref()), (Some("Eigenbeleg"), Some(AFA_CASE)));
    assert!(r[0].text("text").unwrap_or_default().starts_with("AfA 2025 "), "{:?}", r[0].text("text"));
    let list = mine(&super::list(db).await.unwrap(), &ids);
    assert_eq!((list[0].afa_bisher, list[0].restbuchwert, list[1].restbuchwert), (d("1299.00"), d("0.00"), d("0.00")));
    assert_eq!((list[0].afa.len(), list[0].afa[0].jahr, list[0].afa[0].storniert), (1, 2025, false));

    // idempotent: a second run of the year books nothing
    let n = count(db, "SELECT COUNT(*) FROM elager_buchung").await;
    let again = book(db, &a, 2025).await.unwrap();
    assert!(again.buchungen.is_empty() && again.positionen.is_empty(), "{again:?}");
    assert!(again.schon_gebucht.iter().any(|s| s.anlage_id == list[0].id && s.betrag == d("1299.00")));
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_buchung").await, n);

    // EÜR 2025: the depreciation is an expense on the AfA line, the asset account none
    let e = euer::report(db, &euer::Filter { jahr: Some(2025), ..Default::default() }).await.unwrap();
    let afa = e.ausgaben.iter().find(|l| l.konto == "4830").expect("AfA");
    assert_eq!((afa.betrag, afa.euer_zeile.as_deref()), (d("1749.00"), Some(crate::db::ddl_anlage::AFA_EUER_LINE)));
    assert!(!e.ausgaben.iter().any(|l| l.konto == "0490"));
    assert!(e.zeilen.iter().any(|z| z.zeile == crate::db::ddl_anlage::AFA_EUER_LINE && z.betrag == d("1749.00")));

    // the document is not cancelled while its depreciation is booked
    let e = inc::cancel(db, &a, laptop.id, None).await.unwrap_err().to_string();
    assert!(e.contains("AfA") && e.contains("stornieren"), "{e}");
    assert_eq!(inc::get(db, laptop.id).await.unwrap().status, inc::RELEASED);

    // storno through the existing reversal of manual bookings: the run books it again
    let bid = list[0].afa[0].buchung_id;
    crate::domain::ledger::cancel_manual(db, &a, bid, None, Some("falsches Jahr")).await.unwrap();
    let list = mine(&super::list(db).await.unwrap(), &ids);
    assert_eq!((list[0].afa_bisher, list[0].restbuchwert, list[0].afa[0].storniert), (d("0.00"), d("1299.00"), true));
    let pv = preview(db, 2025).await.unwrap();
    assert!(pv.positionen.iter().any(|l| l.anlage_id == list[0].id && l.betrag == d("1299.00")));
    assert!(!pv.schon_gebucht.iter().any(|s| s.anlage_id == list[0].id));
    let re = book(db, &a, 2025).await.unwrap();
    assert!(re.positionen.iter().any(|l| l.anlage_id == list[0].id && l.buchungsnr.is_some()));
    let list = mine(&super::list(db).await.unwrap(), &ids);
    assert_eq!((list[0].afa.len(), list[0].restbuchwert), (2, d("0.00")));

    // a later year: nothing left; an asset of 2025 not depreciated yet is named
    let late = inc::create(db, &a, &doc(p, &nr("T"), "2025-09-01", "300.00", "anlage", "Tablet"), None, false).await.unwrap();
    inc::release(db, &a, late.id).await.unwrap();
    let pv = preview(db, 2026).await.unwrap();
    assert!(!pv.positionen.iter().any(|l| [list[0].id, list[1].id].contains(&l.anlage_id)));
    assert!(pv.hinweise.iter().any(|h| h.contains("Tablet") && h.contains("2025")), "{pv:?}");

    // a document without depreciation is cancelled with its asset
    inc::cancel(db, &a, late.id, None).await.unwrap();
    let t = super::list(db).await.unwrap().into_iter().find(|x| x.eingangsbeleg_id == late.id).unwrap();
    assert_eq!((t.status.as_str(), t.restbuchwert), (CANCELLED, d("0.00")));
    assert!(!preview(db, 2025).await.unwrap().positionen.iter().any(|l| l.anlage_id == t.id), "cancelled");

    // a credit note on an asset is refused (disposal / reduction not built)
    let mut f = doc(p, &nr("C"), "2025-10-01", "50.00", "anlage", "Gutschrift Laptop");
    f.insert("belegtyp".into(), json!("381"));
    let cn = inc::create(db, &a, &f, None, false).await.unwrap();
    assert!(inc::release(db, &a, cn.id).await.unwrap_err().to_string().contains("Gutschrift zu einer Anlage"));
    inc::discard(db, &a, cn.id).await.unwrap();
    // … and so is a credit note with another case referring to an asset's document
    let mut f = doc(p, &nr("C2"), "2025-10-02", "50.00", "gwg", "Gutschrift Laptop");
    f.insert("belegtyp".into(), json!("381"));
    f.insert("bezug_id".into(), json!(laptop.id));
    let cn = inc::create(db, &a, &f, None, false).await.unwrap();
    let e = inc::release(db, &a, cn.id).await.unwrap_err().to_string();
    assert!(e.contains("Gutschrift zu Anlagevermögen") && e.contains("PLAN.md"), "{e}");
    inc::discard(db, &a, cn.id).await.unwrap();

    // invoice of December, paid in January: the asset is booked in January,
    // its depreciation follows that year (never before the asset booking)
    let mut f = doc(p, &nr("J"), "2025-12-15", "800.00", "anlage", "Drucker");
    f.insert("zahlungsart".into(), json!("privat"));
    f.insert("bezahlt_am".into(), json!("2026-01-10"));
    let jan = inc::create(db, &a, &f, None, false).await.unwrap();
    inc::release(db, &a, jan.id).await.unwrap();
    let x = super::list(db).await.unwrap().into_iter().find(|x| x.eingangsbeleg_id == jan.id).unwrap();
    assert_eq!((x.anschaffungsdatum, x.buchungsdatum), (Some(date("2025-12-15")), Some(date("2026-01-10"))));
    assert!(!preview(db, 2025).await.unwrap().positionen.iter().any(|l| l.anlage_id == x.id), "not before the asset booking");
    assert!(preview(db, 2026).await.unwrap().positionen.iter().any(|l| l.anlage_id == x.id && l.betrag == d("800.00")));
    inc::cancel(db, &a, jan.id, None).await.unwrap();
}

#[tokio::test]
async fn fixed_assets_on_sqlite() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    suite(&db, &store, 70).await;
}

/// On PostgreSQL/MariaDB (called from `invoice::tests::server_suite`).
pub(crate) async fn server_suite(db: &Db, store: &Store) {
    suite(db, store, 270).await;
}

/// The run of a year whose 31.12. lies in a locked period: preview marks
/// it, booking is refused.
#[tokio::test]
async fn locked_year_is_refused() {
    let (_dir, db, _store) = crate::domain::projectresult::tests::setup().await;
    let a = actor();
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land) VALUES (80, 'Rechnerhaus', 'Bitweg 1', '10115', 'Berlin', 'DE')").await.unwrap();
    let x = inc::create(&db, &a, &doc(80, "L-9", "2025-03-01", "999.00", "anlage", "Notebook"), None, false).await.unwrap();
    inc::release(&db, &a, x.id).await.unwrap();
    // every month up to December 2025, gap-free from the first booking
    crate::domain::sales_company::set_period_lock(&db, &a, "manuell", None).await.unwrap();
    loop {
        let Some(n) = crate::domain::periods::status(&db).await.unwrap().naechste else { break };
        if n.as_str() > "2025-12" {
            break;
        }
        crate::domain::periods::lock(&db, &a, &n).await.unwrap();
    }
    let pv = preview(&db, 2025).await.unwrap();
    assert!(pv.gesperrt && pv.hinweise[0].contains("festgeschrieben"), "{pv:?}");
    let e = book(&db, &a, 2025).await.unwrap_err().to_string();
    assert!(e.contains("festgeschrieben"), "{e}");
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM {AFA_TABLE}")).await, 0);

    // no dead end: the run of the next open year books what 2025 could not
    // (with a note), and a document of December 2025 released after the lock
    // (booked in January 2026) is depreciated in 2026
    let y = inc::create(&db, &a, &doc(80, "L-10", "2025-12-15", "700.00", "anlage", "Server"), None, false).await.unwrap();
    inc::release(&db, &a, y.id).await.unwrap();
    let list = super::list(&db).await.unwrap();
    let (nb, sv) = (list.iter().find(|l| l.eingangsbeleg_id == x.id).unwrap(), list.iter().find(|l| l.eingangsbeleg_id == y.id).unwrap());
    assert_eq!((sv.anschaffungsdatum, sv.buchungsdatum), (Some(date("2025-12-15")), Some(date("2026-01-01"))));
    let pv = preview(&db, 2026).await.unwrap();
    assert!(!pv.gesperrt, "{pv:?}");
    assert!(pv.positionen.iter().any(|l| l.anlage_id == nb.id && l.betrag == d("999.00")), "{pv:?}");
    assert!(pv.positionen.iter().any(|l| l.anlage_id == sv.id && l.betrag == d("700.00")), "{pv:?}");
    assert!(pv.hinweise.iter().any(|h| h.contains("Notebook") && h.contains("nachgeholt")), "{pv:?}");
    assert!(!pv.hinweise.iter().any(|h| h.contains("Server")), "{pv:?}");
    let done = book(&db, &a, 2026).await.unwrap();
    assert_eq!(done.buchungen.len(), 2);
    assert!(super::list(&db).await.unwrap().iter().all(|l| l.restbuchwert == d("0.00")));
}

/// v46 → v47: tables, the cases anlage/afa once (a user's deletion stays),
/// the EÜR line of the AfA account once and only where it is empty.
#[tokio::test]
async fn upgrade_adds_fixed_assets() {
    use crate::db::{ddl, ddl_anlage};
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR04' AND Buchungsfall = 'afa' AND Konto = '6220'").await, 1);
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Buchungsfall IN ('anlage', 'afa')").await.unwrap();
    db.execute_raw("UPDATE elager_konto SET EUER_Zeile = NULL WHERE Konto IN ('4830', '6220')").await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name IN ('{}', '{}', '{}')", ddl_anlage::CASES_V47, ddl_anlage::AFA_LINE_V47, ddl_anlage::NAMES_V47)).await.unwrap();
    // an older seed: SKR03 0490/4830 with the old scka names
    for (k, old, _) in ddl_anlage::RENAMED_V47 {
        db.execute_raw(&format!("UPDATE elager_konto SET Bezeichnung = '{old}', Quelle = 'scka' WHERE Kontenrahmen = 'SKR03' AND Konto = '{k}'")).await.unwrap();
    }
    db.execute_raw("UPDATE elager_meta SET val = 46 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(46));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall IN ('anlage', 'afa')").await, 4);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'anlage' AND Konto = '0490'").await, 1);
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM elager_konto WHERE Konto IN ('4830', '6220') AND EUER_Zeile = '{}'", ddl_anlage::AFA_EUER_LINE)).await, 2);
    for (k, _, new) in ddl_anlage::RENAMED_V47 {
        assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto = '{k}' AND Bezeichnung = '{new}' AND Quelle = 'elager'")).await, 1, "{k}");
    }
    // a name the user changed stays (even when the upgrade runs again without its marker)
    db.execute_raw("UPDATE elager_konto SET Bezeichnung = 'Mein Anlagekonto' WHERE Kontenrahmen = 'SKR03' AND Konto = '0490'").await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}'", ddl_anlage::NAMES_V47)).await.unwrap();
    // the user's changes stay: a deleted case, an own EÜR line
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'anlage'").await.unwrap();
    db.execute_raw("UPDATE elager_konto SET EUER_Zeile = 'Eigene Zeile' WHERE Kontenrahmen = 'SKR03' AND Konto = '4830'").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 46 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'anlage'").await, 0);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto = '4830' AND EUER_Zeile = 'Eigene Zeile'").await, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto = '0490' AND Bezeichnung = 'Mein Anlagekonto'").await, 1);
    assert!(available(&*db.schema().await));
}

#[test]
fn methods_and_cases() {
    assert_eq!(method(None).unwrap().0, DIGITAL);
    assert_eq!(method(Some("DIGITAL_1J")).unwrap().2, 12);
    assert!(method(Some("linear")).is_err());
    assert!(inc::check_case("Anlage").is_ok());
    assert_eq!(inc::case_label("anlage"), ASSET_LABEL);
    assert_eq!(inc::case_label("porto"), "Porto");
}
