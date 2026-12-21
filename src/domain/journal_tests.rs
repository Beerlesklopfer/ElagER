// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Journal (J1) on SQLite and – through `invoice::tests::server_suite`, CI job
//! "Verkaufstabellen" – on PostgreSQL and MariaDB: the journal cannot be
//! changed (UPDATE, DELETE, REPLACE), the balance per invoice is right for
//! full, partial and over-payment and cancellation, the backfill is
//! idempotent, issuing is refused with an incomplete account mapping.
//! Invented data.

use super::*;
use crate::db::{test_db, Backend};
use crate::domain::invoice::{self, create_draft, get, issue, LineInput, NewDraft, Store, DIR_NAME};
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn year() -> i32 {
    super::super::today().year()
}

async fn setup(small_business: bool) -> (tempfile::TempDir, Db, Store) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw(&format!(
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'rechnung@example.org', '123/456/78901', {}, 14)",
        small_business as i32
    ))
    .await
    .unwrap();
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, KundNr, Kunde) VALUES (1, 'Erika Mustermann', 'Hauptstraße 5', '54321', 'Beispielheim', 'Deutschland', '10001', 1)")
        .await
        .unwrap();
    db.execute_raw(
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ('Geschäftskonto', 'Beispielbank', 'DE02120300000000202051', 'BYLADEM1001', 1, 1, 1, 1)",
    )
    .await
    .unwrap();
    let store = Store { root: dir.path().join(DIR_NAME) };
    (dir, db, store)
}

fn li(name: &str, menge: &str, preis: &str) -> LineInput {
    LineInput {
        anlage_id: None,
        bezeichnung: name.into(),
        beschreibung: None,
        menge: d(menge),
        einheit: None,
        einzelpreis: d(preis),
        ust_kategorie: None,
        ust_stufe: None,
        bauteilvariante_id: None,
        projektpos_id: None,
    }
}

async fn draft(db: &Db, lines: Vec<LineInput>) -> i64 {
    create_draft(db, &actor(), &NewDraft { adr_id: Some(1), positionen: Some(lines), ..Default::default() }).await.unwrap()
}

fn pay(betrag: Option<&str>) -> PaymentInput {
    PaymentInput { betrag: betrag.map(d), ..Default::default() }
}

async fn saldo(db: &Db, id: i64) -> Decimal {
    invoice_balance(db, id).await.unwrap().expect("bookings").0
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

/// A booking written with direct SQL.
fn row(nr: &str, belegdatum: &str, betrag: &str, soll: &str, haben: &str, storno: Option<i64>) -> String {
    let periode = &belegdatum[..7];
    let st = storno.map(|s| s.to_string()).unwrap_or_else(|| "NULL".into());
    format!(
        "INSERT INTO elager_buchung (Buchungsnr, Belegdatum, Erfasst_Am, Soll_Konto, Haben_Konto, Kontenrahmen, Betrag, Buchungsfall, Belegart, Periode, Storno_Von_ID) \
         VALUES ('{nr}', '{belegdatum}', '2026-01-01 10:00:00', '{soll}', '{haben}', 'SKR03', {betrag}, 'bank', 'Eigenbeleg', '{periode}', {st})"
    )
}

/// The statement that replaces a row on a key conflict in this dialect.
fn replace(db: &Db, cols: &str, vals: &str) -> String {
    match db.backend {
        Backend::Sqlite => format!("INSERT OR REPLACE INTO elager_buchung ({cols}) VALUES ({vals})"),
        Backend::MySql => format!("REPLACE INTO elager_buchung ({cols}) VALUES ({vals})"),
        Backend::Postgres => format!("INSERT INTO elager_buchung ({cols}) VALUES ({vals}) ON CONFLICT (ID) DO UPDATE SET Betrag = EXCLUDED.Betrag"),
    }
}

/// The journal refuses every change: UPDATE, DELETE, REPLACE, amounts ≤ 0,
/// a period that does not match, a locked period, a reversal that does not
/// mirror. Runs on every database (`server_suite`).
pub(crate) async fn immutable(db: &Db) {
    db.execute_raw(&row("TEST-0001", "2001-03-10", "12.50", "1200", "1400", None)).await.unwrap();
    let id = count(db, "SELECT ID FROM elager_buchung WHERE Buchungsnr = 'TEST-0001'").await;
    // stamped and audited like every ElagER table
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE ID = {id} AND IDGUID IS NOT NULL AND AendDatum IS NOT NULL")).await, 1);
    assert!(count(db, "SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_buchung'").await > 0);
    const U: &str = "unveränderbar";
    refused(db, &format!("UPDATE elager_buchung SET Betrag = 13 WHERE ID = {id}"), U).await;
    refused(db, &format!("UPDATE elager_buchung SET Text = 'x' WHERE ID = {id}"), U).await;
    refused(db, &format!("UPDATE elager_buchung SET AendDatum = '2030-01-01 00:00:00' WHERE ID = {id}"), U).await;
    refused(db, &format!("DELETE FROM elager_buchung WHERE ID = {id}"), U).await;
    refused(db, "DELETE FROM elager_buchung", U).await;
    // REPLACE in every dialect: the row stays as it was
    let cols = "ID, Buchungsnr, Belegdatum, Erfasst_Am, Soll_Konto, Haben_Konto, Kontenrahmen, Betrag, Buchungsfall, Belegart, Periode";
    assert!(db
        .execute_raw(&replace(db, cols, &format!("{id}, 'TEST-0009', '2001-03-10', '2026-01-01 10:00:00', '1200', '1400', 'SKR03', 99, 'bank', 'Eigenbeleg', '2001-03'")))
        .await
        .is_err());
    if db.backend == Backend::Sqlite {
        refused(db, &row("TEST-0001", "2001-03-11", "1", "1200", "1400", None).replacen("INSERT", "INSERT OR REPLACE", 1), "vergeben").await;
        db.execute_raw(&row("TEST-0002", "2001-03-11", "1", "1200", "1400", None)).await.unwrap();
        let other = count(db, "SELECT ID FROM elager_buchung WHERE Buchungsnr = 'TEST-0002'").await;
        refused(db, &format!("UPDATE OR REPLACE elager_buchung SET ID = {id} WHERE ID = {other}"), U).await;
    } else {
        db.execute_raw(&row("TEST-0002", "2001-03-11", "1", "1200", "1400", None)).await.unwrap();
    }
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE ID = {id} AND Buchungsnr = 'TEST-0001' AND Betrag = 12.5")).await, 1, "replaced");
    // a number twice
    assert!(db.execute_raw(&row("TEST-0001", "2001-03-12", "1", "1200", "1400", None)).await.is_err());
    // amounts ≤ 0, a period that does not match the date
    assert!(db.execute_raw(&row("TEST-0003", "2001-03-12", "0", "1200", "1400", None)).await.is_err());
    assert!(db.execute_raw(&row("TEST-0004", "2001-03-12", "-5", "1200", "1400", None)).await.is_err());
    refused(db, &row("TEST-0005", "2001-03-12", "5", "1200", "1400", None).replace("'2001-03', NULL", "'2001-04', NULL"), "Periode").await;
    // a reversal mirrors its booking
    refused(db, &row("TEST-0006", "2001-03-12", "12.50", "1200", "1400", Some(id)), "spiegeln").await;
    refused(db, &row("TEST-0006", "2001-03-12", "12.49", "1400", "1200", Some(id)), "spiegeln").await;
    db.execute_raw(&row("TEST-0006", "2001-03-12", "12.50", "1400", "1200", Some(id))).await.unwrap();
    // … only once
    assert!(db.execute_raw(&row("TEST-0007", "2001-03-13", "12.50", "1400", "1200", Some(id))).await.is_err());
    if db.backend == Backend::Sqlite {
        // INSERT OR REPLACE on the unique Storno_Von_ID would delete the
        // reversal without a DELETE trigger: refused, the reversal stays
        refused(db, &row("TEST-0007", "2001-03-13", "12.50", "1400", "1200", Some(id)).replacen("INSERT", "INSERT OR REPLACE", 1), "storniert").await;
        assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Buchungsnr = 'TEST-0006' AND Storno_Von_ID = {id}")).await, 1);
    }
    if db.backend == Backend::Postgres {
        refused(db, "TRUNCATE elager_buchung", "unveränderbar").await;
        refused(db, "TRUNCATE elager_periode", "unveränderbar").await;
    }

    // a locked period: no booking dated in it, the lock itself is final
    db.execute_raw("INSERT INTO elager_periode (Periode, Festgeschrieben_Am, Festgeschrieben_Von) VALUES ('2001-02', '2001-03-10 00:00:00', 'test')")
        .await
        .unwrap();
    refused(db, &row("TEST-0008", "2001-02-27", "5", "1200", "1400", None), "festgeschrieben").await;
    refused(db, "UPDATE elager_periode SET Festgeschrieben_Von = 'x'", "endgültig").await;
    refused(db, "DELETE FROM elager_periode", "endgültig").await;
    refused(db, "INSERT INTO elager_periode (Periode, Festgeschrieben_Am) VALUES ('2001-02', '2001-03-11 00:00:00')", "festgeschrieben oder ungültig").await;
    refused(db, "INSERT INTO elager_periode (Periode, Festgeschrieben_Am) VALUES ('2001-13', '2001-03-11 00:00:00')", "ungültig").await;
    db.execute_raw(&row("TEST-0008", "2001-03-27", "5", "1200", "1400", None)).await.unwrap();
}

#[tokio::test]
async fn journal_is_immutable() {
    let (_dir, db, _store) = setup(true).await;
    immutable(&db).await;
    // uninstall keeps the journal and its lock triggers
    crate::db::ddl::uninstall(&db, true).await.unwrap();
    refused(&db, "DELETE FROM elager_buchung", "unveränderbar").await;
    assert!(count(&db, "SELECT COUNT(*) FROM elager_buchung").await >= 4);
}

/// Issue, partial, full and over-payment, cancellation (small business);
/// `store` keeps the PDFs. Runs on every database.
pub(crate) async fn balances_suite(db: &Db, store: &Store, adr: i64) {
    let mk = |lines: Vec<LineInput>| async move { create_draft(db, &actor(), &NewDraft { adr_id: Some(adr), positionen: Some(lines), ..Default::default() }).await.unwrap() };
    // issue: one booking receivables (1400) to revenue small business (8195)
    let a = mk(vec![li("Reparatur", "1", "100.00")]).await;
    let ra = issue(db, store, &actor(), a).await.unwrap();
    let rows = invoice_bookings(db, a).await.unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let b0 = &rows[0];
    assert!(b0.buchungsnr.starts_with(&format!("BU{}-", year())) && b0.buchungsnr.len() == 13, "{}", b0.buchungsnr);
    assert_eq!((b0.soll_konto.as_str(), b0.haben_konto.as_str(), b0.betrag), ("1400", "8195", d("100.00")));
    assert_eq!((b0.belegart.as_str(), b0.belegnr.as_deref(), b0.buchungsfall.as_str()), ("Rechnung", Some(ra.nummer.as_str()), "erloese_kleinunternehmer"));
    assert_eq!(b0.adr_id, Some(adr));
    assert_eq!(saldo(db, a).await, d("100.00"));

    // partial payment: stays open
    let r = record_payment(db, &actor(), a, &pay(Some("30"))).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), ("ausgestellt", d("70.00")));
    let inv = get(db, a).await.unwrap();
    assert_eq!((inv.status.as_str(), inv.saldo, inv.bezahlt_betrag), ("ausgestellt", Some(d("70.00")), Some(d("30.00"))));
    assert!(open_items(db, None).await.unwrap().iter().any(|o| o.rechnung_id == a && o.saldo == d("70.00")));
    // the rest by default: paid, balance 0
    let r = record_payment(db, &actor(), a, &PaymentInput::default()).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), ("bezahlt", d("0.00")));
    assert!(!open_items(db, None).await.unwrap().iter().any(|o| o.rechnung_id == a));
    // nothing open: a payment needs its amount
    assert!(record_payment(db, &actor(), a, &PaymentInput::default()).await.unwrap_err().to_string().contains("ausgeglichen"));
    // over-payment: credit of the customer
    let r = record_payment(db, &actor(), a, &pay(Some("5.55"))).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), ("bezahlt", d("-5.55")));
    let inv = get(db, a).await.unwrap();
    assert_eq!((inv.bezahlt_betrag, inv.bezahlt_summe), (Some(d("105.55")), Some(d("105.55"))));
    assert!(open_items(db, Some(adr)).await.unwrap().iter().any(|o| o.rechnung_id == a && o.saldo == d("-5.55")));
    let pays: Vec<_> = invoice_bookings(db, a).await.unwrap().into_iter().filter(|b| b.belegart == "Zahlung").collect();
    assert_eq!(pays.len(), 3);
    assert!(pays.iter().all(|b| b.soll_konto == "1200" && b.haben_konto == "1400" && b.bankkonto_id.is_some()));

    // a wrong payment is reversed as a whole and the invoice is open again
    let c = mk(vec![li("Netzteil", "1", "50.00")]).await;
    issue(db, store, &actor(), c).await.unwrap();
    // cash discount bounded by what is open, no negative amounts
    let e = record_payment(db, &actor(), c, &PaymentInput { skonto: Some(d("60")), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("größer als der offene Betrag"), "{e}");
    let e = record_payment(db, &actor(), c, &PaymentInput { betrag: Some(d("49.50")), skonto: Some(d("1")), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("Guthaben"), "{e}");
    for bad in [PaymentInput { betrag: Some(d("-5")), ..Default::default() }, PaymentInput { skonto: Some(d("-1")), ..Default::default() }, PaymentInput { gebuehr: Some(d("-0.10")), ..Default::default() }] {
        assert!(record_payment(db, &actor(), c, &bad).await.is_err(), "{bad:?}");
    }
    assert!(invoice_bookings(db, c).await.unwrap().len() == 1, "refused payments book nothing");
    let r = record_payment(db, &actor(), c, &PaymentInput { betrag: Some(d("49.00")), skonto: Some(d("1")), gebuehr: Some(d("0.20")), ..Default::default() }).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo, r.buchungen.len()), ("bezahlt", d("0.00"), 3));
    let head = invoice_bookings(db, c).await.unwrap().into_iter().find(|b| b.belegart == "Zahlung" && b.buchungsfall == "bank").unwrap();
    let r = cancel_payment(db, &actor(), head.id, None).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo, r.buchungen.len()), ("ausgestellt", d("50.00"), 3));
    let rows = invoice_bookings(db, c).await.unwrap();
    let back: Vec<_> = rows.iter().filter(|b| b.belegart == "Zahlungsstorno").collect();
    assert_eq!(back.len(), 3);
    for b in &back {
        let orig = rows.iter().find(|o| Some(o.id) == b.storno_von_id).expect("reversed booking");
        assert_eq!((b.soll_konto.as_str(), b.haben_konto.as_str(), b.betrag), (orig.haben_konto.as_str(), orig.soll_konto.as_str(), orig.betrag));
    }
    let inv = get(db, c).await.unwrap();
    assert_eq!((inv.status.as_str(), inv.saldo, inv.bezahlt_betrag, inv.bezahlt_am), ("ausgestellt", Some(d("50.00")), None, None));
    // once only, and only a payment head
    assert!(cancel_payment(db, &actor(), head.id, None).await.unwrap_err().to_string().contains("schon storniert"));
    assert!(cancel_payment(db, &actor(), back[0].id, None).await.unwrap_err().to_string().contains("keine Zahlung"));
    assert!(cancel_payment(db, &actor(), rows[0].id, None).await.unwrap_err().to_string().contains("keine Zahlung"));
    // the full payment ("Bezahlt") settles it again
    let r = record_payment(db, &actor(), c, &PaymentInput::full(None, Some("kasse".into()))).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), ("bezahlt", d("0.00")));
    assert_eq!(get(db, c).await.unwrap().bezahlt_betrag, Some(d("50.00")));

    // cancelling the unpaid invoice b: its issue booking reversed, balance 0
    let b = mk(vec![li("Gerät", "2", "99.95")]).await;
    issue(db, store, &actor(), b).await.unwrap();
    assert_eq!(saldo(db, b).await, d("199.90"));
    let s = invoice::cancel(db, store, &actor(), b).await.unwrap();
    let rows = invoice_bookings(db, b).await.unwrap();
    assert_eq!(rows.len(), 2);
    let rev = &rows[1];
    assert_eq!((rev.soll_konto.as_str(), rev.haben_konto.as_str(), rev.betrag), ("8195", "1400", d("199.90")));
    assert_eq!((rev.belegart.as_str(), rev.belegnr.as_deref(), rev.storno_von_id), ("Storno", Some(s.nummer.as_str()), Some(rows[0].id)));
    assert_eq!(saldo(db, b).await, d("0.00"));
    assert!(record_payment(db, &actor(), b, &PaymentInput::default()).await.is_err(), "no payment of a cancelled invoice");
    // the cancellation invoice shows the reversal
    let st = get(db, s.id).await.unwrap();
    assert_eq!(st.buchungen.len(), 1);

    // cancelling the paid invoice a: the payments stay, the customer has a credit
    invoice::cancel(db, store, &actor(), a).await.unwrap();
    assert_eq!(saldo(db, a).await, d("-105.55"));
    // the journal of the period lists all of it, newest first
    let all = list(db, &ListFilter { periode: Some(period(super::super::today())), ..Default::default() }).await.unwrap();
    assert!(all.len() >= 7, "{}", all.len());
    // the debtor's account equals the sum of its open items
    let k = account_balance(db, "1400", Some(adr), None, None).await.unwrap();
    let open: Decimal = open_items(db, Some(adr)).await.unwrap().iter().map(|o| o.saldo).sum();
    assert_eq!(k.saldo, open);
}

#[tokio::test]
async fn balances_on_sqlite() {
    let (_dir, db, store) = setup(true).await;
    balances_suite(&db, &store, 1).await;
}

#[tokio::test]
async fn cash_discount_and_bank_fees() {
    let (_dir, db, store) = setup(true).await;
    let a = draft(&db, vec![li("Platine", "1", "200.00")]).await;
    issue(&db, &store, &actor(), a).await.unwrap();
    // cash: no bank fee, no bank account
    let e = record_payment(&db, &actor(), a, &PaymentInput { konto: Some("kasse".into()), gebuehr: Some(d("1")), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("Barzahlung"), "{e}");
    assert!(record_payment(&db, &actor(), a, &PaymentInput { konto: Some("tresor".into()), ..Default::default() }).await.is_err());
    // 2 % cash discount by default amount: 196 + 4 settle it, the fee goes to 4970/1200
    let r = record_payment(&db, &actor(), a, &PaymentInput { skonto: Some(d("4")), gebuehr: Some(d("0.35")), ..Default::default() }).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo, r.buchungen.len()), ("bezahlt", d("0.00"), 3));
    let rows = invoice_bookings(&db, a).await.unwrap();
    let find = |fall: &str| rows.iter().find(|b| b.buchungsfall == fall).unwrap_or_else(|| panic!("{fall}: {rows:?}")).clone();
    let (bank, skonto, fee) = (find("bank"), find("skonto_kleinunternehmer"), find("nebenkosten_geldverkehr"));
    assert_eq!((bank.soll_konto.as_str(), bank.haben_konto.as_str(), bank.betrag), ("1200", "1400", d("196.00")));
    assert_eq!((skonto.soll_konto.as_str(), skonto.haben_konto.as_str(), skonto.betrag), ("8730", "1400", d("4.00")));
    assert_eq!((fee.soll_konto.as_str(), fee.haben_konto.as_str(), fee.betrag, fee.adr_id), ("4970", "1200", d("0.35"), None));
    assert_eq!(get(&db, a).await.unwrap().bezahlt_betrag, Some(d("196.00")));
    // cash payment of another invoice
    let b = draft(&db, vec![li("Kabel", "1", "12.00")]).await;
    issue(&db, &store, &actor(), b).await.unwrap();
    record_payment(&db, &actor(), b, &PaymentInput { konto: Some("kasse".into()), ..Default::default() }).await.unwrap();
    let c = invoice_bookings(&db, b).await.unwrap().into_iter().find(|x| x.belegart == "Zahlung").unwrap();
    assert_eq!((c.soll_konto.as_str(), c.buchungsfall.as_str(), c.bankkonto_id), ("1000", "kasse", None));
    // the fee account summed in the database
    let k = account_balance(&db, "4970", None, None, None).await.unwrap();
    assert_eq!((k.soll, k.haben, k.saldo, k.buchungen), (d("0.35"), d("0.00"), d("0.35"), 1));
}

/// Payments use the chart of the invoice's issue bookings, even when the
/// company changed its chart since; an incomplete mapping of that chart
/// refuses the payment.
#[tokio::test]
async fn payment_uses_the_chart_of_the_invoice() {
    let (_dir, db, store) = setup(true).await;
    let a = draft(&db, vec![li("Bausatz", "1", "40.00")]).await;
    issue(&db, &store, &actor(), a).await.unwrap();
    assert_eq!(invoice_bookings(&db, a).await.unwrap()[0].kontenrahmen, "SKR03");
    db.execute_raw("UPDATE elager_firma SET Kontenrahmen = 'SKR04'").await.unwrap();
    crate::domain::sales_company::set_account(&db, &actor(), "SKR03", "bank", None, None).await.unwrap();
    let e = record_payment(&db, &actor(), a, &PaymentInput::default()).await.unwrap_err();
    assert!(e.to_string().contains("Kontenzuordnung unvollständig") && e.to_string().contains("SKR03"), "{e}");
    crate::domain::sales_company::set_account(&db, &actor(), "SKR03", "bank", Some("1200"), None).await.unwrap();
    record_payment(&db, &actor(), a, &PaymentInput::default()).await.unwrap();
    let p = invoice_bookings(&db, a).await.unwrap().into_iter().find(|b| b.belegart == "Zahlung").unwrap();
    assert_eq!((p.kontenrahmen.as_str(), p.soll_konto.as_str(), p.haben_konto.as_str()), ("SKR03", "1200", "1400"));
}

/// The account sums come from SQL (no row limit): many bookings add up exactly.
#[tokio::test]
async fn account_balance_sums_every_booking() {
    let (_dir, db, _store) = setup(true).await;
    db.execute_raw(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1500) \
         INSERT INTO elager_buchung (Buchungsnr, Belegdatum, Erfasst_Am, Soll_Konto, Haben_Konto, Kontenrahmen, Betrag, Buchungsfall, Belegart, Periode) \
         SELECT 'T-' || i, '2001-03-10', '2026-01-01 10:00:00', '1200', '1400', 'SKR03', 0.1, 'bank', 'Eigenbeleg', '2001-03' FROM n",
    )
    .await
    .unwrap();
    let k = account_balance(&db, "1200", None, None, None).await.unwrap();
    assert_eq!((k.soll, k.haben, k.saldo, k.buchungen), (d("150.00"), d("0.00"), d("150.00"), 1500));
    let k = account_balance(&db, "1400", None, Some(NaiveDate::from_ymd_opt(2001, 3, 10).unwrap()), None).await.unwrap();
    assert_eq!((k.haben, k.saldo, k.buchungen), (d("150.00"), d("-150.00"), 1500));
}

#[tokio::test]
async fn regular_taxation_books_net_and_vat_per_rate() {
    let (_dir, db, store) = setup(false).await;
    let mut reduced = li("Fachbuch", "1", "30.00");
    reduced.ust_stufe = Some("ermaessigt".into());
    let id = draft(&db, vec![li("Messgerät", "1", "249.00"), reduced]).await;
    issue(&db, &store, &actor(), id).await.unwrap();
    let rows = invoice_bookings(&db, id).await.unwrap();
    let got: Vec<(&str, &str, &str, Decimal)> = rows.iter().map(|b| (b.buchungsfall.as_str(), b.soll_konto.as_str(), b.haben_konto.as_str(), b.betrag)).collect();
    assert_eq!(
        got,
        vec![
            ("erloese_19", "1400", "8400", d("249.00")),
            ("umsatzsteuer_19", "1400", "1776", d("47.31")),
            ("erloese_7", "1400", "8300", d("30.00")),
            ("umsatzsteuer_7", "1400", "1771", d("2.10")),
        ]
    );
    assert_eq!(saldo(&db, id).await, d("328.41"));
    // cash discount with VAT is not released yet
    let e = record_payment(&db, &actor(), id, &PaymentInput { skonto: Some(d("5")), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("Regelbesteuerung"), "{e}");
    record_payment(&db, &actor(), id, &PaymentInput::default()).await.unwrap();
    assert_eq!(saldo(&db, id).await, d("0.00"));
    invoice::cancel(&db, &store, &actor(), id).await.unwrap();
    // four reversals; the payment stays
    assert_eq!(invoice_bookings(&db, id).await.unwrap().iter().filter(|b| b.storno_von_id.is_some()).count(), 4);
    assert_eq!(saldo(&db, id).await, d("-328.41"));
}

#[tokio::test]
async fn incomplete_mapping_refuses_issue() {
    let (_dir, db, store) = setup(true).await;
    crate::domain::sales_company::set_account(&db, &actor(), "SKR03", "forderungen", None, None).await.unwrap();
    let id = draft(&db, vec![li("A", "1", "10")]).await;
    let inv = get(&db, id).await.unwrap();
    assert!(inv.pruefung.iter().any(|m| m.contains("Kontenzuordnung unvollständig") && m.contains("forderungen")), "{:?}", inv.pruefung);
    let e = issue(&db, &store, &actor(), id).await.unwrap_err();
    assert!(e.to_string().contains("Kontenzuordnung unvollständig"), "{e}");
    // nothing taken: no number, no booking, still a draft
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_nummernkreis WHERE Letzte_Nr > 0").await, 0);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_buchung").await, 0);
    assert_eq!(get(&db, id).await.unwrap().status, invoice::DRAFT);
    // with the account set again it goes through
    crate::domain::sales_company::set_account(&db, &actor(), "SKR03", "forderungen", Some("1400"), None).await.unwrap();
    issue(&db, &store, &actor(), id).await.unwrap();
    assert_eq!(saldo(&db, id).await, d("10.00"));
}

/// An invoice issued (and cancelled, paid) before J1: written with direct SQL,
/// like the old versions did, without bookings. Returns its ID.
async fn legacy(db: &Db, id: i64, nummer: &str, datum: &str, netto: &str, paid_on: Option<&str>) -> i64 {
    db.execute_raw(&format!("INSERT INTO elager_rechnung (ID, Art, Status, Adr_ID, Kunde_Name, Kleinunternehmer) VALUES ({id}, 'Rechnung', 'Entwurf', 1, 'Erika Mustermann', 1)"))
        .await
        .unwrap();
    db.execute_raw(&format!(
        "INSERT INTO elager_rechnungpos (Rechnung_ID, Nr, Bezeichnung, Menge, Einzelpreis, USt_Satz, USt_Kategorie, Netto) VALUES ({id}, 1, 'Alt', 1, {netto}, 0, 'E', {netto})"
    ))
    .await
    .unwrap();
    db.execute_raw(&format!(
        "UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = '{nummer}', Datum = '{datum}', Summe_Netto = {netto}, Summe_USt = 0, Summe_Brutto = {netto} WHERE ID = {id}"
    ))
    .await
    .unwrap();
    if let Some(p) = paid_on {
        db.execute_raw(&format!("UPDATE elager_rechnung SET Status = 'bezahlt', Bezahlt_Am = '{p}', Bezahlt_Betrag = {netto} WHERE ID = {id}")).await.unwrap();
    }
    id
}

/// The cancellation of legacy invoice `orig` as the old versions wrote it.
async fn legacy_cancel(db: &Db, id: i64, orig: i64, nummer: &str, datum: &str, netto: &str) {
    db.execute_raw(&format!("INSERT INTO elager_rechnung (ID, Art, Status, Adr_ID, Kunde_Name, Kleinunternehmer, Bezug_ID) VALUES ({id}, 'Storno', 'Entwurf', 1, 'Erika Mustermann', 1, {orig})"))
        .await
        .unwrap();
    db.execute_raw(&format!(
        "INSERT INTO elager_rechnungpos (Rechnung_ID, Nr, Bezeichnung, Menge, Einzelpreis, USt_Satz, USt_Kategorie, Netto) VALUES ({id}, 1, 'Alt', -1, {netto}, 0, 'E', -{netto})"
    ))
    .await
    .unwrap();
    db.execute_raw(&format!(
        "UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = '{nummer}', Datum = '{datum}', Summe_Netto = -{netto}, Summe_USt = 0, Summe_Brutto = -{netto} WHERE ID = {id}"
    ))
    .await
    .unwrap();
    db.execute_raw(&format!("UPDATE elager_rechnung SET Status = 'storniert' WHERE ID = {orig}")).await.unwrap();
}

/// The backfill books legacy invoices once: RE-1 cancelled by GS-1 (issue and
/// reversal), RE-2 open (issue), RE-3 paid (issue and payment). Runs on every
/// database; `base` keeps the invented IDs and numbers apart.
pub(crate) async fn backfill_suite(db: &Db, base: i64) {
    let y = year() - 1;
    let n = |p: &str, k: i64| format!("{p}{y}-9{base}{k}");
    let r1 = legacy(db, base + 1, &n("RE", 1), &format!("{y}-03-02"), "150.00", None).await;
    legacy_cancel(db, base + 2, r1, &n("GS", 1), &format!("{y}-03-20"), "150.00").await;
    let r2 = legacy(db, base + 3, &n("RE", 2), &format!("{y}-04-01"), "80.00", None).await;
    let r3 = legacy(db, base + 4, &n("RE", 3), &format!("{y}-05-01"), "42.00", Some(&format!("{y}-05-09"))).await;
    for r in [r1, r2, r3] {
        assert!(invoice_bookings(db, r).await.unwrap().is_empty());
    }
    let rep = backfill(db, &actor()).await.unwrap();
    assert!(rep.fehler.is_empty(), "{:?}", rep.fehler);
    assert_eq!(rep.buchungen.len(), 5, "{rep:?}");
    assert!(rep.buchungen.iter().all(|b| b.starts_with(&format!("BU{y}-"))), "dated in the invoices' year: {:?}", rep.buchungen);
    assert_eq!(saldo(db, r1).await, d("0.00"));
    assert_eq!(saldo(db, r2).await, d("80.00"));
    assert_eq!(saldo(db, r3).await, d("0.00"));
    let rev = invoice_bookings(db, r1).await.unwrap();
    assert_eq!(rev[1].belegnr.as_deref(), Some(n("GS", 1).as_str()));
    assert_eq!(rev[1].belegdatum, NaiveDate::from_ymd_opt(y, 3, 20));
    let p3 = invoice_bookings(db, r3).await.unwrap();
    assert_eq!((p3[1].belegart.as_str(), p3[1].belegdatum, p3[1].betrag), ("Zahlung", NaiveDate::from_ymd_opt(y, 5, 9), d("42.00")));
    // idempotent: the second run books nothing
    let total = count(db, "SELECT COUNT(*) FROM elager_buchung").await;
    let again = backfill(db, &actor()).await.unwrap();
    assert!(again.buchungen.is_empty() && again.fehler.is_empty(), "{again:?}");
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_buchung").await, total);
    // a payment of the legacy open invoice settles it
    let r = record_payment(db, &actor(), r2, &PaymentInput::default()).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), ("bezahlt", d("0.00")));
}

#[tokio::test]
async fn backfill_is_idempotent() {
    let (_dir, db, store) = setup(true).await;
    // an invoice issued with J1 is left alone
    let a = draft(&db, vec![li("Neu", "1", "10")]).await;
    issue(&db, &store, &actor(), a).await.unwrap();
    backfill_suite(&db, 700).await;
    assert_eq!(invoice_bookings(&db, a).await.unwrap().len(), 1);
}

#[test]
fn periods_and_texts() {
    assert_eq!(period(NaiveDate::from_ymd_opt(2026, 3, 9).unwrap()), "2026-03");
    assert_eq!(check_period("2026-12").unwrap(), "2026-12");
    assert!(check_period("2026-13").is_err() && check_period("26-1").is_err());
    assert_eq!(rate_key(d("19.00")), "19");
    assert_eq!(rate_key(d("5.5")), "5_5");
    assert_eq!(booking_text(&"x".repeat(80)).chars().count(), 60);
}

/// Everything above on PostgreSQL/MariaDB (called from `invoice::tests::server_suite`
/// with the company, address 1 and the bank account set up there).
pub(crate) async fn server_suite(db: &Db, store: &Store) {
    immutable(db).await;
    balances_suite(db, store, 1).await;
    backfill_suite(db, 800).await;
}

/// v31 → v32: the journal tables come, the new booking cases are added once
/// to a chart seeded before (a user's deletion afterwards stays).
#[tokio::test]
async fn upgrade_adds_journal_and_cases() {
    use crate::db::{ddl, ddl_journal};
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    // a database seeded by v24..v31: without the new cases and the marker
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Buchungsfall IN ('umsatzsteuer_19', 'umsatzsteuer_7')").await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}'", ddl_journal::CASES_V32)).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 31 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(31));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall = 'umsatzsteuer_19'").await, 2);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR04' AND Buchungsfall = 'umsatzsteuer_7' AND Konto = '3801'").await, 1);
    // deleted by the user: a later upgrade does not bring it back
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'umsatzsteuer_7'").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 31 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Kontenrahmen = 'SKR03' AND Buchungsfall = 'umsatzsteuer_7'").await, 0);
    assert!(available(&*db.schema().await));
}

#[test]
fn late_date_from_the_note() {
    let d = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
    assert_eq!(late_date("Zahlung EB2025-0001 (Beleg vom 20.11.2025)", d("2025-12-01")), Some(d("2025-11-20")));
    assert_eq!(late_date("Zahlung EB2025-0001", d("2025-12-01")), None);
    assert_eq!(late_date("Zahlung (Beleg vom 20.11.2025) Rest", d("2025-12-01")), None, "only at the end");
    assert_eq!(late_date("x (Beleg vom 02.12.2025)", d("2025-12-01")), None, "not after the booking day");
}
