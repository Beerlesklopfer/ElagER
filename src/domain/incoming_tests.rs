// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Incoming documents (J2) on SQLite and – through `invoice::tests::server_suite`,
//! CI job "Verkaufstabellen" – on PostgreSQL and MariaDB: nothing is booked
//! before the release, a released document is locked (UPDATE, DELETE,
//! REPLACE), creditor numbers are unique and in 70000–99999, the open
//! payable is right with partial and full payment and cancellation.
//! Invented data.

use super::*;
use crate::db::{test_db, Backend};
use crate::domain::einvoice_read::tests::{zugferd_pdf, UBL};
use serde_json::json;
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

async fn bookings(db: &Db, id: i64) -> i64 {
    count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {id}")).await
}

/// Asserts that direct SQL is refused (by a lock trigger: `what` in the message).
async fn refused(db: &Db, sql: &str, what: &str) {
    let e = db.execute_raw(sql).await.expect_err(&format!("must be refused: {sql}"));
    let msg = format!("{e:#}");
    assert!(msg.contains(what), "{sql}: unexpected error {msg}");
}

/// Company (small business), bank account and the address 1 – what the
/// server suite of the invoices has set up already.
async fn setup(small_business: bool) -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw(&format!(
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'rechnung@example.org', '123/456/78901', {}, 14)",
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

/// Two suppliers: 60 (the seller of the ZUGFeRD fixture), 61 (of the UBL fixture).
async fn suppliers(db: &Db) {
    for sql in [
        "INSERT INTO adr (ID, Bezeichnung, Firma, Strasse, PLZ, Ort, Land, UsSTID, IBAN) VALUES \
         (60, 'Bauteile Versand', 'Bauteile Versand GmbH', 'Lagerweg 3', '10115', 'Berlin', 'DE', 'DE123456789', NULL)",
        "INSERT INTO adr (ID, Bezeichnung, Firma, Strasse, PLZ, Ort, Land, UsSTID, IBAN) VALUES \
         (61, 'Leiterplatten Schmidt', 'Leiterplatten Schmidt', 'Platinenstraße 1', '70173', 'Stuttgart', 'DE', NULL, NULL)",
    ] {
        db.execute_raw(sql).await.unwrap();
    }
}

fn form(adr: i64, nr: &str, brutto: &str, case: &str) -> Map<String, J> {
    map(json!({ "adr_id": adr, "fremd_belegnr": nr, "belegdatum": "2025-03-10", "brutto": brutto, "buchungsfall": case }))
}

/// The whole life of incoming documents on one database (SQLite here, the
/// servers through `server_suite`).
pub(crate) async fn suite(db: &Db) {
    suppliers(db).await;
    let a = actor();
    let year = super::super::today().year();

    // prefill from a ZUGFeRD PDF: supplier by VAT id, numbers and amounts
    let pdf = zugferd_pdf();
    let p = prefill(db, "rechnung.pdf", &pdf).await.unwrap();
    assert_eq!(p.read.format, einvoice_read::FMT_ZUGFERD);
    assert_eq!((p.adr_id, p.treffer.as_deref()), (Some(60), Some("ustid")));
    assert_eq!(p.read.nummer.as_deref(), Some("R-4711"));
    assert_eq!(p.read.brutto, Some(d("22.60")));
    // UBL: supplier by name
    let p = prefill(db, "rechnung.xml", UBL.as_bytes()).await.unwrap();
    assert_eq!(p.read.format, einvoice_read::FMT_UBL);
    assert_eq!((p.adr_id, p.treffer.as_deref()), (Some(61), Some("name")));

    // capture from the file: number EB<year>-0001, status neu, no booking, creditor 70000
    let doc = create(db, &a, &map(json!({ "buchungsfall": "wareneingang" })), Some(NewFile { name: "rechnung.pdf".into(), bytes: pdf.clone() }), true).await.unwrap();
    assert_eq!(doc.belegnr, format!("EB{year}-0001"));
    assert_eq!((doc.status.as_str(), doc.quelle.as_str()), (NEW, SOURCE_MANUAL));
    assert_eq!((doc.adr_id, doc.kreditor_nr), (Some(60), Some(70000)));
    assert_eq!((doc.fremd_belegnr.as_deref(), doc.brutto, doc.netto_19, doc.netto_7), (Some("R-4711"), Some(d("22.60")), Some(d("10.00")), Some(d("10.00"))));
    assert_eq!(doc.datei_sha256.as_deref(), Some(sha256(&pdf).as_str()));
    assert_eq!(doc.format.as_deref(), Some(einvoice_read::FMT_ZUGFERD));
    assert_eq!(bookings(db, doc.id).await, 0, "nothing booked before the release");
    let (name, typ, bytes) = file(db, doc.id).await.unwrap();
    assert_eq!((name.as_str(), typ.as_str(), bytes.len()), ("rechnung.pdf", "application/pdf", pdf.len()));
    // the file and the source are fixed even while neu; no delete
    refused(db, &format!("UPDATE elager_eingangsbeleg SET Datei_Name = 'x.pdf' WHERE ID = {}", doc.id), "unveränderbar").await;
    refused(db, &format!("UPDATE elager_eingangsbeleg SET Quelle = 'imap' WHERE ID = {}", doc.id), "unveränderbar").await;
    refused(db, &format!("DELETE FROM elager_eingangsbeleg WHERE ID = {}", doc.id), "nicht gelöscht").await;
    refused(db, "INSERT INTO elager_eingangsbeleg (Belegnr, Status, Eingang_Am) VALUES ('EB1999-0001', 'freigegeben', '1999-01-01')", "Status neu").await;
    // the same supplier keeps its number, the next one gets 70001
    assert_eq!(ensure_creditor(db, &a, 60).await.unwrap(), 70000);
    assert_eq!(ensure_creditor(db, &a, 61).await.unwrap(), 70001);
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_kreditor WHERE Adr_ID = 60").await, 1);
    refused(db, "UPDATE elager_kreditor SET Kreditor_Nr = 70005 WHERE Adr_ID = 60", "fest").await;
    refused(db, "DELETE FROM elager_kreditor WHERE Adr_ID = 60", "fest").await;
    refused(db, "INSERT INTO elager_kreditor (Adr_ID, Kreditor_Nr) VALUES (1, 69999)", "70000").await;
    refused(db, "INSERT INTO elager_kreditor (Adr_ID, Kreditor_Nr) VALUES (1, 100000)", "70000").await;
    refused(db, "INSERT INTO elager_kreditor (Adr_ID, Kreditor_Nr) VALUES (1, 70000)", "70000").await;

    // changes while neu; checks at the release
    let doc = update(db, &a, doc.id, &map(json!({ "belegdatum": "2025-03-10", "text": "Widerstände" }))).await.unwrap();
    assert_eq!(doc.belegdatum, Some(date("2025-03-10")));
    let e = update(db, &a, doc.id, &map(json!({ "buchungsfall": "erloese_kleinunternehmer" }))).await.unwrap_err();
    assert!(e.to_string().contains("kein Aufwand"), "{e}");
    let e = update(db, &a, doc.id, &map(json!({ "unbekannt": 1 }))).await.unwrap_err();
    assert!(e.to_string().contains("unbekannt"), "{e}");
    update(db, &a, doc.id, &map(json!({ "brutto": "22.50" }))).await.unwrap();
    let e = release(db, &a, doc.id).await.unwrap_err();
    assert!(e.to_string().contains("ergeben 22,60"), "{e}");
    assert_eq!(bookings(db, doc.id).await, 0);
    update(db, &a, doc.id, &map(json!({ "brutto": "22.60" }))).await.unwrap();

    // release: expense to payables, locked
    let plan = release_plan(db, doc.id).await.unwrap();
    assert_eq!((plan.soll_konto.as_str(), plan.haben_konto.as_str(), plan.betrag), ("3200", "1600", d("22.60")));
    let r = release(db, &a, doc.id).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), (RELEASED, Some(d("22.60"))));
    assert_eq!(bookings(db, doc.id).await, 1);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {} AND Soll_Konto = '3200' AND Haben_Konto = '1600' AND Adr_ID = 60 AND Belegart = 'Rechnung'", doc.id)).await, 1);
    assert!(release(db, &a, doc.id).await.is_err(), "twice");
    assert!(update(db, &a, doc.id, &map(json!({ "text": "x" }))).await.is_err());
    assert!(discard(db, &a, doc.id).await.is_err());
    const L: &str = "gesperrt";
    refused(db, &format!("UPDATE elager_eingangsbeleg SET Brutto = 1 WHERE ID = {}", doc.id), L).await;
    refused(db, &format!("UPDATE elager_eingangsbeleg SET Buchungsfall = 'porto' WHERE ID = {}", doc.id), L).await;
    refused(db, &format!("UPDATE elager_eingangsbeleg SET Status = 'neu' WHERE ID = {}", doc.id), L).await;
    refused(db, &format!("UPDATE elager_eingangsbeleg SET Status = 'verworfen' WHERE ID = {}", doc.id), L).await;
    refused(db, &format!("DELETE FROM elager_eingangsbeleg WHERE ID = {}", doc.id), "nicht gelöscht").await;
    let nr = format!("EB{year}-0001");
    let replace = match db.backend {
        Backend::Sqlite => format!("INSERT OR REPLACE INTO elager_eingangsbeleg (ID, Belegnr, Status, Eingang_Am, Brutto) VALUES ({}, '{nr}', 'neu', '2025-03-11', 1)", doc.id),
        Backend::MySql => format!("REPLACE INTO elager_eingangsbeleg (ID, Belegnr, Status, Eingang_Am, Brutto) VALUES ({}, '{nr}', 'neu', '2025-03-11', 1)", doc.id),
        Backend::Postgres => format!(
            "INSERT INTO elager_eingangsbeleg (ID, Belegnr, Status, Eingang_Am, Brutto) VALUES ({}, '{nr}', 'neu', '2025-03-11', 1) ON CONFLICT (ID) DO UPDATE SET Brutto = EXCLUDED.Brutto",
            doc.id
        ),
    };
    assert!(db.execute_raw(&replace).await.is_err(), "replace");
    if db.backend == Backend::Sqlite {
        let other = create(db, &a, &map(json!({})), None, false).await.unwrap();
        refused(db, &format!("UPDATE OR REPLACE elager_eingangsbeleg SET ID = {} WHERE ID = {}", doc.id, other.id), "vergeben").await;
        discard(db, &a, other.id).await.unwrap();
    }
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_eingangsbeleg WHERE ID = {} AND Status = 'freigegeben' AND Brutto = 22.6", doc.id)).await, 1, "replaced");

    // payments: too much, partial, the rest, no more
    let e = record_payment(db, &a, doc.id, &PaymentInput { betrag: Some(d("30")), am: Some(date("2025-03-20")), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("größer als der offene"), "{e}");
    let e = record_payment(db, &a, doc.id, &PaymentInput { gebuehr: Some(d("0.35")), konto: Some("kasse".into()), am: Some(date("2025-03-20")), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("nicht bar"), "{e}");
    let p1 = record_payment(db, &a, doc.id, &PaymentInput { betrag: Some(d("10.00")), am: Some(date("2025-03-20")), ..Default::default() }).await.unwrap();
    assert_eq!(p1.saldo, Some(d("12.60")));
    let p2 = record_payment(db, &a, doc.id, &PaymentInput { konto: Some("paypal".into()), gebuehr: Some(d("0.35")), am: Some(date("2025-03-21")), ..Default::default() }).await.unwrap();
    assert_eq!((p2.saldo, p2.buchungen.len()), (Some(d("0.00")), 2));
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {} AND Soll_Konto = '1600' AND Haben_Konto = '1210' AND Betrag = 12.6", doc.id)).await, 1);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {} AND Buchungsfall = 'nebenkosten_geldverkehr' AND Haben_Konto = '1210'", doc.id)).await, 1);
    assert!(record_payment(db, &a, doc.id, &PaymentInput::default()).await.unwrap_err().to_string().contains("bezahlt"));
    let g = get(db, doc.id).await.unwrap();
    assert_eq!((g.saldo, g.bezahlt), (Some(d("0.00")), Some(d("22.60"))));
    assert_eq!((g.zahlstatus.as_deref(), g.letzte_zahlung_am, g.letzte_zahlung_konto.as_deref()), (Some(PAY_PAID), Some(date("2025-03-21")), Some("paypal")));
    assert_eq!(g.zahlungsart, None, "zahlungsart keeps meaning paid at release");
    assert!(open_payables(db, None).await.unwrap().iter().all(|o| o.eingangsbeleg_id != doc.id));

    // payment storno: the PayPal payment with its fee comes back as open
    let head = g.buchungen.iter().find(|b| b.buchungsfall == "paypal").unwrap().id;
    let s = cancel_payment(db, &a, head, Some(date("2025-03-22"))).await.unwrap();
    assert_eq!((s.saldo, s.buchungen.len()), (Some(d("12.60")), 2));
    assert!(cancel_payment(db, &a, head, None).await.is_err(), "twice");
    let fee = g.buchungen.iter().find(|b| b.buchungsfall == "nebenkosten_geldverkehr").unwrap().id;
    assert!(cancel_payment(db, &a, fee, None).await.is_err(), "only whole payments");
    let open = open_payables(db, Some(60)).await.unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!((open[0].saldo, open[0].bezahlt, open[0].kreditor_nr), (d("12.60"), Some(d("10.00")), Some(70000)));
    assert_eq!(list(db, &ListFilter { status: Some("offen".into()), ..Default::default() }).await.unwrap().len(), 1);

    // cancellation: every booking not reversed yet is mirrored, balance 0
    let c = cancel(db, &a, doc.id, None).await.unwrap();
    assert_eq!((c.status.as_str(), c.saldo, c.buchungen.len()), (CANCELLED, Some(d("0.00")), 2));
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {} AND Storno_Von_ID IS NOT NULL", doc.id)).await, 4);
    assert!(cancel(db, &a, doc.id, None).await.is_err());
    refused(db, &format!("UPDATE elager_eingangsbeleg SET Status = 'freigegeben' WHERE ID = {}", doc.id), L).await;
    assert!(open_payables(db, None).await.unwrap().is_empty());

    // released as paid already (cash): one booking expense to cash, nothing open
    let paid = create(db, &a, &map(json!({ "adr_id": 61, "fremd_belegnr": "Q-1", "belegdatum": "2025-04-02", "brutto": "4.95", "buchungsfall": "porto", "zahlungsart": "kasse", "bezahlt_am": "2025-04-02" })), None, false).await.unwrap();
    let r = release(db, &a, paid.id).await.unwrap();
    assert_eq!(r.saldo, Some(d("0.00")));
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {} AND Soll_Konto = '4910' AND Haben_Konto = '1000'", paid.id)).await, 1);
    assert!(record_payment(db, &a, paid.id, &PaymentInput::default()).await.unwrap_err().to_string().contains("schon als bezahlt"));
    let g = get(db, paid.id).await.unwrap();
    assert_eq!(g.bezahlt, Some(d("4.95")));
    assert_eq!((g.zahlstatus.as_deref(), g.letzte_zahlung_am, g.letzte_zahlung_konto.as_deref()), (Some(PAY_PAID), Some(date("2025-04-02")), Some("kasse")));

    // the same invoice twice is refused at the release; GWG over 800 € net
    let dup = create(db, &a, &form(61, "Q-1", "4.95", "porto"), None, false).await.unwrap();
    assert!(release(db, &a, dup.id).await.unwrap_err().to_string().contains("doppelt"));
    let v = discard(db, &a, dup.id).await.unwrap();
    assert_eq!(v.status, DISCARDED);
    let gwg = create(db, &a, &map(json!({ "adr_id": 61, "belegdatum": "2025-04-03", "brutto": "1190.00", "netto_19": "1000.00", "ust_19": "190.00", "buchungsfall": "gwg" })), None, false).await.unwrap();
    assert!(release(db, &a, gwg.id).await.unwrap_err().to_string().contains("GWG-Grenze"));
    update(db, &a, gwg.id, &map(json!({ "brutto": "952.00", "netto_19": "800.00", "ust_19": "152.00" }))).await.unwrap();
    release(db, &a, gwg.id).await.unwrap();
    // incomplete: no supplier, no case
    let bare = create(db, &a, &map(json!({ "brutto": "1" })), None, false).await.unwrap();
    assert!(release(db, &a, bare.id).await.unwrap_err().to_string().contains("Lieferant"));
    assert_eq!(bookings(db, bare.id).await, 0);
    // direct SQL: released only with its booking, a new one is never cancelled
    refused(db, &format!("UPDATE elager_eingangsbeleg SET Status = 'freigegeben' WHERE ID = {}", bare.id), "Buchung").await;
    refused(db, &format!("UPDATE elager_eingangsbeleg SET Status = 'storniert' WHERE ID = {}", bare.id), "nicht storniert").await;
    // the receipt date stays in the year of the number
    let e = update(db, &a, bare.id, &map(json!({ "eingang_am": format!("{}-06-30", year - 1) }))).await.unwrap_err();
    assert!(e.to_string().contains("Jahr der Belegnummer"), "{e}");
    update(db, &a, bare.id, &map(json!({ "eingang_am": format!("{year}-01-02") }))).await.unwrap();
    // a credit note is taken as such (its release is tested in refund_tests)
    let credit = UBL.replace("<cbc:InvoiceTypeCode>380", "<cbc:InvoiceTypeCode>381").replace("2026-0815", "GS-1");
    let gs = create(db, &a, &map(json!({ "buchungsfall": "wareneingang" })), Some(NewFile { name: "gutschrift.xml".into(), bytes: credit.into_bytes() }), true).await.unwrap();
    assert_eq!((gs.belegtyp.as_deref(), gs.zuordnung.as_deref()), (Some("381"), Some("name")));
    assert!(gs.gutschrift && gs.bezug_id.is_none());
    assert!(!gs.warnungen.iter().any(|w| w.contains("Gutschrift")), "{:?}", gs.warnungen);
    // found by name only, the invoice's IBAN unknown at the supplier: said before the release
    assert!(gs.warnungen.iter().any(|w| w.contains("nur über den Namen")), "{:?}", gs.warnungen);
    assert!(gs.warnungen.iter().any(|w| w.contains("keine IBAN hinterlegt")), "{:?}", gs.warnungen);
    // another IBAN at the supplier: a mismatch; chosen by hand: no name warning
    db.execute_raw("UPDATE adr SET IBAN = 'DE89 3704 0044 0532 0130 00' WHERE ID = 61").await.unwrap();
    let g = get(db, gs.id).await.unwrap();
    assert!(g.warnungen.iter().any(|w| w.contains("weicht")), "{:?}", g.warnungen);
    let g = update(db, &a, gs.id, &map(json!({ "adr_id": 60 }))).await.unwrap();
    assert_eq!(g.zuordnung.as_deref(), Some("manuell"));
    assert!(!g.warnungen.iter().any(|w| w.contains("Namen")), "{:?}", g.warnungen);
    assert_eq!(g.lieferant_iban.as_deref(), Some("DE02120300000000202051"), "the invoice's IBAN is kept, the address is not changed");
    assert_eq!(count(db, "SELECT COUNT(*) FROM adr WHERE ID = 61 AND IBAN = 'DE89 3704 0044 0532 0130 00'").await, 1);
    discard(db, &a, gs.id).await.unwrap();
    db.execute_raw("UPDATE adr SET IBAN = NULL WHERE ID = 61").await.unwrap();
    // the GUI sends the reviewed fields itself (no server prefill): the match by name still shows
    let gui = create(db, &a, &map(json!({ "adr_id": 61, "buchungsfall": "porto" })), Some(NewFile { name: "r.xml".into(), bytes: UBL.as_bytes().to_vec() }), false).await.unwrap();
    assert_eq!((gui.zuordnung.as_deref(), gui.belegtyp.as_deref(), gui.brutto), (Some("name"), Some("380"), None));
    discard(db, &a, gui.id).await.unwrap();
    // numbers without a gap
    let n: Vec<String> = list(db, &ListFilter::default()).await.unwrap().into_iter().map(|d| d.belegnr).collect();
    let mut want: Vec<String> = (1..=n.len()).map(|i| format!("EB{year}-{i:04}")).collect();
    want.reverse();
    assert_eq!(n, want);
}

#[tokio::test]
async fn incoming_documents_on_sqlite() {
    let (_dir, db) = setup(true).await;
    suite(&db).await;
}

/// Everything on PostgreSQL/MariaDB (called from `invoice::tests::server_suite`
/// with company and bank account set up there).
pub(crate) async fn server_suite(db: &Db) {
    suite(db).await;
}

#[tokio::test]
async fn regular_taxation_refuses_the_release() {
    let (_dir, db) = setup(false).await;
    suppliers(&db).await;
    let doc = create(&db, &actor(), &form(60, "R-1", "11.90", "buerobedarf"), None, false).await.unwrap();
    let e = release(&db, &actor(), doc.id).await.unwrap_err();
    assert!(e.to_string().contains("Regelbesteuerung"), "{e}");
    assert_eq!((get(&db, doc.id).await.unwrap().status.as_str(), bookings(&db, doc.id).await), (NEW, 0));
}

#[tokio::test]
async fn creditor_numbers_run_out() {
    let (_dir, db) = setup(true).await;
    suppliers(&db).await;
    db.execute_raw("INSERT INTO elager_kreditor (Adr_ID, Kreditor_Nr) VALUES (1, 99999)").await.unwrap();
    let e = ensure_creditor(&db, &actor(), 60).await.unwrap_err();
    assert!(e.to_string().contains("aufgebraucht"), "{e}");
    assert!(ensure_creditor(&db, &actor(), 4711).await.is_err(), "no address");
}

#[tokio::test]
async fn concurrent_creditors_get_distinct_numbers() {
    let (_dir, db) = setup(true).await;
    suppliers(&db).await;
    let a = actor();
    let (x, y) = tokio::join!(ensure_creditor(&db, &a, 60), ensure_creditor(&db, &a, 61));
    let (x, y) = (x.unwrap(), y.unwrap());
    assert_ne!(x, y);
    assert!((70000..=70001).contains(&x) && (70000..=70001).contains(&y));
}

#[tokio::test]
async fn order_and_project_are_found() {
    let (_dir, db) = setup(true).await;
    suppliers(&db).await;
    for sql in [
        "INSERT INTO projekt (ID, Bezeichnung) VALUES (40, 'Gitarrenverstärker')",
        "INSERT INTO bestellen (ID, Projekt_ID, Bezeichnung, Menge) VALUES (900, 40, 'Platine', 1)",
        "INSERT INTO elager_bestellung (Nummer, Status, Datum, Adr_ID) VALUES ('BE2026-0003', 'Entwurf', '2025-03-01', 61)",
    ] {
        db.execute_raw(sql).await.unwrap();
    }
    let bid = count(&db, "SELECT ID FROM elager_bestellung WHERE Nummer = 'BE2026-0003'").await;
    db.execute_raw(&format!("INSERT INTO elager_bestellungpos (Bestellung_ID, Nr, Bestellen_ID, Bezeichnung, Menge) VALUES ({bid}, 1, 900, 'Platine', 1)")).await.unwrap();
    let p = prefill(&db, "ubl.xml", UBL.as_bytes()).await.unwrap();
    assert_eq!((p.bestellung_id, p.projekt_id), (Some(bid), Some(40)));
    let doc = create(&db, &actor(), &map(json!({ "buchungsfall": "fremdleistung" })), Some(NewFile { name: "ubl.xml".into(), bytes: UBL.as_bytes().to_vec() }), true).await.unwrap();
    assert_eq!((doc.bestellung_id, doc.projekt_id, doc.bestellung_nr.as_deref()), (Some(bid), Some(40), Some("BE2026-0003")));
    assert_eq!((doc.netto_19, doc.netto_0, doc.brutto), (Some(d("50.00")), Some(d("4.90")), Some(d("64.40"))));
    assert_eq!(doc.datei_typ.as_deref(), Some("application/xml"));
}

/// v34 → v35: tables and journal column come, the new booking cases are
/// added once (a user's deletion afterwards stays).
#[tokio::test]
async fn upgrade_adds_incoming_documents() {
    use crate::db::{ddl, ddl_incoming};
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Buchungsfall IN ('paypal', 'wareneingang')").await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}'", ddl_incoming::CASES_V35)).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 34 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(34));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall = 'paypal'").await, 2);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR04' AND Buchungsfall = 'wareneingang' AND Konto = '5200'").await, 1);
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'paypal'").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 34 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'paypal'").await, 0);
    assert!(available(&*db.schema().await));
}

#[test]
fn file_types_and_names() {
    assert_eq!(mime_of("x.PDF", b"abc"), "application/pdf");
    assert_eq!(mime_of("x", b"  <?xml"), "application/xml");
    assert_eq!(mime_of("scan.jpg", b""), "image/jpeg");
    assert_eq!(clean_name("../../etc/passwd"), "passwd");
    assert_eq!(clean_name("C:\\tmp\\a.pdf"), "a.pdf");
    assert_eq!(clean_name(""), "beleg");
    assert!(check_case("Porto").is_ok() && check_case("aufwand_miete").is_ok() && check_case("bank").is_err());
}

/// Paid privately by the owner (Privateinlage, v37): expense to private
/// deposits at the document date, no payable, no payment, the cancellation
/// mirrors it; stored as `Zahlung_Privat` with `Zahlungsart` NULL.
#[tokio::test]
async fn private_deposit() {
    let (_dir, db) = setup(true).await;
    suppliers(&db).await;
    let a = actor();
    let mut f = form(60, "AE-1", "36.20", "wareneingang");
    f.insert("zahlungsart".into(), json!("Privat"));
    let doc = create(&db, &a, &f, None, false).await.unwrap();
    assert_eq!((doc.zahlungsart.as_deref(), doc.bezahlt_am), (Some(PRIVATE), Some(date("2025-03-10"))), "the document date");
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM elager_eingangsbeleg WHERE ID = {} AND Zahlungsart IS NULL AND Zahlung_Privat = 1", doc.id)).await, 1);
    // no own bank account with it
    let e = update(&db, &a, doc.id, &map(json!({ "zahlungskonto_id": 1 }))).await.unwrap_err();
    assert!(e.to_string().contains("nur bei Zahlungsart bank"), "{e}");
    let plan = release_plan(&db, doc.id).await.unwrap();
    assert_eq!((plan.gegen_buchungsfall.as_str(), plan.haben_konto.as_str(), plan.belegdatum), (PRIVATE_DEPOSIT, "1890", date("2025-03-10")));
    let b = release(&db, &a, doc.id).await.unwrap();
    assert_eq!(b.saldo, Some(d("0.00")));
    let got = get(&db, doc.id).await.unwrap();
    assert_eq!((got.bezahlt, got.buchungen.len()), (Some(d("36.20")), 1));
    assert_eq!((got.buchungen[0].soll_konto.as_str(), got.buchungen[0].haben_konto.as_str()), ("3200", "1890"));
    assert!(open_payables(&db, None).await.unwrap().is_empty(), "no open payable");
    let e = record_payment(&db, &a, doc.id, &PaymentInput::default()).await.unwrap_err();
    assert!(e.to_string().contains("schon als bezahlt"), "{e}");
    // locked like any released document
    refused(&db, &format!("UPDATE elager_eingangsbeleg SET Zahlung_Privat = NULL WHERE ID = {}", doc.id), "gesperrt").await;
    cancel(&db, &a, doc.id, None).await.unwrap();
    let got = get(&db, doc.id).await.unwrap();
    assert_eq!((got.status.as_str(), got.bezahlt, got.buchungen.len()), (CANCELLED, Some(d("0.00")), 2));
    assert_eq!((got.buchungen[1].soll_konto.as_str(), got.buchungen[1].haben_konto.as_str()), ("1890", "3200"));
    // a user's own date counts; an unknown kind is refused
    let mut f = form(60, "AE-2", "10.00", "porto");
    f.insert("zahlungsart".into(), json!("privat"));
    f.insert("bezahlt_am".into(), json!("2025-03-12"));
    let doc = create(&db, &a, &f, None, false).await.unwrap();
    assert_eq!(release_plan(&db, doc.id).await.unwrap().belegdatum, date("2025-03-12"));
    let mut f = form(60, "AE-3", "10.00", "porto");
    f.insert("zahlungsart".into(), json!("tausch"));
    assert!(create(&db, &a, &f, None, false).await.unwrap_err().to_string().contains("privat"));
}

/// v36 → v37: the booking case privateinlage comes once (a user's deletion stays).
#[tokio::test]
async fn upgrade_adds_private_deposit() {
    use crate::db::{ddl, ddl_incoming};
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR04' AND Buchungsfall = 'privateinlage' AND Konto = '2180'").await, 1);
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Buchungsfall = 'privateinlage'").await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}'", ddl_incoming::CASES_V37)).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 36 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(36));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall = 'privateinlage'").await, 2);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'privateinlage' AND Konto = '1890'").await, 1);
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'privateinlage'").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 36 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'privateinlage'").await, 0);
    assert!(has_private(&*db.schema().await));
}

/// Prepayment (Vorkasse, Nutzer 19./20.12.2026): an invoice of 17.12. paid by
/// PayPal on 09.12. is booked on the payment date with its own text to
/// Geleistete Anzahlungen (v49) and reclassified at once; a date in a locked
/// month moves to the first open one. The payment state follows the
/// bookings (partial, paid, back to open after a reversal) and so do the date
/// and account of the last payment; the list filters by it.
#[tokio::test]
async fn prepayment_and_payment_state() {
    let (_dir, db) = setup(true).await;
    suppliers(&db).await;
    let a = actor();
    let doc = create(&db, &a, &map(json!({ "adr_id": 60, "fremd_belegnr": "V-17", "belegdatum": "2025-12-17", "brutto": "30.00", "buchungsfall": "wareneingang" })), None, false).await.unwrap();
    assert_eq!(doc.zahlstatus, None, "not released: no payment state");
    release(&db, &a, doc.id).await.unwrap();
    let g = get(&db, doc.id).await.unwrap();
    assert_eq!((g.zahlstatus.as_deref(), g.letzte_zahlung_am), (Some(PAY_OPEN), None));

    // too long a text is refused, nothing booked
    let long = "x".repeat(61);
    let e = record_payment(&db, &a, doc.id, &PaymentInput { am: Some(date("2025-12-09")), text: Some(long), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("zu lang"), "{e}");
    // part of it before the invoice date: allowed, dated the payment, own text
    let p = PaymentInput { am: Some(date("2025-12-09")), betrag: Some(d("10.00")), konto: Some("paypal".into()), text: Some(" PayPal Vorkasse Bestellung 4711 ".into()), ..Default::default() };
    let r = record_payment(&db, &a, doc.id, &p).await.unwrap();
    assert_eq!(r.saldo, Some(d("20.00")));
    let n = count(&db, "SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID IS NULL AND Belegdatum = '2025-12-09' AND Text = 'PayPal Vorkasse Bestellung 4711' AND Buchungsfall = 'paypal' AND Soll_Konto = '1510'").await;
    assert_eq!(n, 1, "Geleistete Anzahlungen an PayPal");
    let n = count(&db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Eingangsbeleg_ID = {} AND Buchungsfall = 'anzahlung' AND Soll_Konto = '1600' AND Haben_Konto = '1510'", doc.id)).await;
    assert_eq!(n, 1, "reclassified with the document");
    let g = get(&db, doc.id).await.unwrap();
    assert_eq!((g.zahlstatus.as_deref(), g.letzte_zahlung_am, g.letzte_zahlung_konto.as_deref()), (Some(PAY_PARTLY), Some(date("2025-12-09")), Some("paypal")));
    let part = list(&db, &ListFilter { status: Some(PAY_PARTLY.into()), ..Default::default() }).await.unwrap();
    assert_eq!(part.iter().map(|d| d.id).collect::<Vec<_>>(), vec![doc.id]);
    assert!(list(&db, &ListFilter { status: Some(PAY_PAID.into()), ..Default::default() }).await.unwrap().is_empty());

    // November locked: a payment of 20.11. is booked on 01.12. with the note, standard text
    db.execute_raw("INSERT INTO elager_periode (Periode, Festgeschrieben_Am, Festgeschrieben_Von) VALUES ('2025-11', '2025-12-05 00:00:00', 'test')").await.unwrap();
    let r = record_payment(&db, &a, doc.id, &PaymentInput { am: Some(date("2025-11-20")), ..Default::default() }).await.unwrap();
    assert_eq!(r.saldo, Some(d("0.00")));
    let rows = db.query(&format!("SELECT Belegdatum, Text FROM elager_buchung WHERE Buchungsnr = '{}'", r.buchungen[0]), &[]).await.unwrap();
    assert_eq!(rows[0].text("belegdatum").as_deref().map(|s| &s[..10]), Some("2025-12-01"));
    let text = rows[0].text("text").unwrap_or_default();
    assert!(text.starts_with(&format!("Vorkasse {}", doc.belegnr)) && text.contains("Beleg vom 20.11.2025"), "{text}");
    let g = get(&db, doc.id).await.unwrap();
    assert_eq!((g.zahlstatus.as_deref(), g.letzte_zahlung_am, g.letzte_zahlung_konto.as_deref()), (Some(PAY_PAID), Some(date("2025-12-09")), Some("paypal")), "the newest payment date");
    assert_eq!(list(&db, &ListFilter { status: Some(PAY_PAID.into()), ..Default::default() }).await.unwrap().len(), 1);
    assert!(list(&db, &ListFilter { status: Some("offen".into()), ..Default::default() }).await.unwrap().is_empty());

    // reversing the PayPal payment: partly paid again, the last payment is the other one
    // the reclassification of the PayPal prepayment (the document's row) takes back that use
    let pp = g.vorkasse.iter().find(|p| p.konto == "paypal").unwrap();
    let head = g.buchungen.iter().find(|b| pp.verrechnungen.iter().any(|c| c.buchung_id == b.id)).unwrap().id;
    cancel_payment(&db, &a, head, None).await.unwrap();
    let g = get(&db, doc.id).await.unwrap();
    assert_eq!((g.saldo, g.zahlstatus.as_deref(), g.letzte_zahlung_am, g.letzte_zahlung_konto.as_deref()), (Some(d("10.00")), Some(PAY_PARTLY), Some(date("2025-11-20")), Some("bank")), "the real payment day, not the booking day 01.12.");
    // cancelled: no payment state, no last payment
    cancel(&db, &a, doc.id, None).await.unwrap();
    let g = get(&db, doc.id).await.unwrap();
    assert_eq!((g.zahlstatus, g.letzte_zahlung_am), (None, None));

    // over-paid: a credit with the supplier – `guthaben`, not `offen`
    let o = create(&db, &a, &map(json!({ "adr_id": 60, "fremd_belegnr": "V-18", "belegdatum": "2025-12-17", "brutto": "5.00", "buchungsfall": "wareneingang" })), None, false).await.unwrap();
    release(&db, &a, o.id).await.unwrap();
    record_payment(&db, &a, o.id, &PaymentInput { am: Some(date("2025-12-18")), betrag: Some(d("8.00")), ueberzahlung: true, ..Default::default() }).await.unwrap();
    assert_eq!(get(&db, o.id).await.unwrap().zahlstatus.as_deref(), Some(PAY_CREDIT));
    let ids = |st: &str| {
        let db = &db;
        let st = st.to_string();
        async move { list(db, &ListFilter { status: Some(st), ..Default::default() }).await.unwrap().iter().map(|d| d.id).collect::<Vec<_>>() }
    };
    assert_eq!(ids(PAY_CREDIT).await, vec![o.id]);
    assert!(!ids("offen").await.contains(&o.id), "a credit is nothing to pay");
    assert!(open_payables(&db, None).await.unwrap().iter().any(|p| p.eingangsbeleg_id == o.id), "open items still show the credit");
}

/// The VAT id of the address fills an empty `lieferant_ustidnr` (also when
/// the address stays the same); one given by the caller is kept; another
/// address brings its own (also none).
#[tokio::test]
async fn vat_id_from_the_address() {
    let (_dir, db) = setup(true).await;
    suppliers(&db).await;
    let a = actor();
    // the caller sends its own name (no snapshot): the VAT id still comes from the address
    let doc = create(&db, &a, &map(json!({ "adr_id": 60, "lieferant_name": "Bauteile Versand" })), None, false).await.unwrap();
    assert_eq!(doc.lieferant_ustidnr.as_deref(), Some("DE123456789"));
    // an older document without it: an update naming the same address fills it
    db.execute_raw(&format!("UPDATE elager_eingangsbeleg SET Lieferant_UStIdNr = NULL WHERE ID = {}", doc.id)).await.unwrap();
    let g = update(&db, &a, doc.id, &map(json!({ "adr_id": 60 }))).await.unwrap();
    assert_eq!(g.lieferant_ustidnr.as_deref(), Some("DE123456789"));
    // an explicit value wins, also over the snapshot of a newly chosen address
    let g = update(&db, &a, doc.id, &map(json!({ "lieferant_ustidnr": "ATU12345678" }))).await.unwrap();
    assert_eq!(g.lieferant_ustidnr.as_deref(), Some("ATU12345678"));
    let other = create(&db, &a, &map(json!({ "adr_id": 61 })), None, false).await.unwrap();
    assert_eq!(other.lieferant_ustidnr, None, "the address has none");
    let g = update(&db, &a, other.id, &map(json!({ "adr_id": 60, "lieferant_ustidnr": "ATU12345678" }))).await.unwrap();
    assert_eq!(g.lieferant_ustidnr.as_deref(), Some("ATU12345678"));
    let g = update(&db, &a, other.id, &map(json!({ "adr_id": 61 }))).await.unwrap();
    assert_eq!(g.lieferant_ustidnr, None, "another address: its VAT id, also when it has none");
    // an empty string clears it even with the address set; null fills it again
    let g = update(&db, &a, doc.id, &map(json!({ "adr_id": 60, "lieferant_ustidnr": "" }))).await.unwrap();
    assert_eq!(g.lieferant_ustidnr, None, "cleared on purpose");
    let g = update(&db, &a, doc.id, &map(json!({ "lieferant_ustidnr": null }))).await.unwrap();
    assert_eq!(g.lieferant_ustidnr.as_deref(), Some("DE123456789"), "null: from the address");
    let empty = create(&db, &a, &map(json!({ "adr_id": 60, "lieferant_ustidnr": " " })), None, false).await.unwrap();
    assert_eq!(empty.lieferant_ustidnr, None);
}
