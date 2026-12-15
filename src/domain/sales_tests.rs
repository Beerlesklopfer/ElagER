// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Sales R0: number allocation, lock triggers and VAT rates on SQLite and –
//! when `ELAGER_TEST_SALES_PG_URL` / `ELAGER_TEST_SALES_MYSQL_URL` name a
//! disposable database – on PostgreSQL and MariaDB/MySQL. Those databases need
//! no EleLa schema: the test drops and recreates the sales tables there.

use super::*;
use crate::db::{ddl, ddl_sales, ConnectOptions, Db};
use std::collections::BTreeSet;

fn d(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

#[test]
fn number_format() {
    assert_eq!(format_number("RE", 2026, 1), "RE2026-0001");
    assert_eq!(format_number("LS", 2026, 42), "LS2026-0042");
    assert_eq!(format_number("GS", 2027, 12345), "GS2027-12345");
}

#[test]
fn no_vat_rate_in_code() {
    // the rates exist only as seed rows of elager_ust_satz, never in a trigger
    let src = include_str!("../db/ddl_sales.rs");
    let triggers: String = src.split("fn vat_seed").next().unwrap().to_string();
    for rate in ["19.00", "7.00", "16.00", "5.00"] {
        assert!(!triggers.contains(rate), "rate {rate} outside the seed");
    }
    assert!(!include_str!("sales.rs").contains("19.00"));
}

/// Runs the sales DDL once more (as an upgrade would) on `db`.
async fn rerun_ddl(db: &Db) {
    let probe = match db.backend {
        Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    assert!(db.locked_unless(&[], probe, &ddl_sales::statements(db.backend)).await.unwrap());
}

async fn exec(db: &Db, sql: &str) -> Result<()> {
    db.execute_raw(sql).await
}

async fn int(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

/// Asserts that direct SQL is refused by a lock trigger.
async fn refused(db: &Db, sql: &str, what: &str) {
    let e = exec(db, sql).await.expect_err(&format!("must be refused: {sql}"));
    let msg = format!("{e:#}");
    assert!(msg.contains(what), "{sql}: unexpected error {msg}");
}

async fn ok(db: &Db, sql: &str) {
    exec(db, sql).await.unwrap_or_else(|e| panic!("{sql}: {e:#}"));
}

async fn rate(db: &Db, level: &str, date: &str) -> Option<String> {
    let mut tx = db.begin("tester").await.unwrap();
    let r = vat_rate(&mut tx, "S", level, d(date)).await.unwrap();
    r.map(|r| r.rate.to_string())
}

/// The whole suite on one database (sequential: the cases share tables).
async fn suite(db: &Db) {
    numbers(db).await;
    invoice_lock(db).await;
    delivery_note_lock(db).await;
    vat_rates(db).await;
    audit(db).await;
}

async fn numbers(db: &Db) {
    const N: usize = 24;
    let mut tasks = Vec::new();
    for _ in 0..N {
        let db = db.clone();
        tasks.push(tokio::spawn(async move {
            let mut tx = db.begin("tester").await?;
            let nr = next_number(&mut tx, DocKind::Invoice, 2031).await?;
            // keep the lock a moment so the others really queue
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            tx.commit().await?;
            anyhow::Ok(nr)
        }));
    }
    let mut got = BTreeSet::new();
    for t in tasks {
        let nr = t.await.unwrap().unwrap();
        assert!(got.insert(nr.clone()), "duplicate {nr}");
    }
    let want: BTreeSet<String> = (1..=N as i64).map(|n| format_number("RE", 2031, n)).collect();
    assert_eq!(got, want, "no gap, no duplicate");
    assert_eq!(int(db, "SELECT Letzte_Nr FROM elager_nummernkreis WHERE Art = 'Rechnung' AND Jahr = 2031").await, N as i64);

    // a rolled back transaction gives its number back
    let mut tx = db.begin("tester").await.unwrap();
    assert_eq!(next_number(&mut tx, DocKind::Invoice, 2031).await.unwrap(), format_number("RE", 2031, N as i64 + 1));
    drop(tx);
    let mut tx = db.begin("tester").await.unwrap();
    assert_eq!(next_number(&mut tx, DocKind::Invoice, 2031).await.unwrap(), format_number("RE", 2031, N as i64 + 1));
    // own ranges per kind; a new year keeps the prefix of the latest year
    assert_eq!(next_number(&mut tx, DocKind::DeliveryNote, 2031).await.unwrap(), "LS2031-0001");
    assert_eq!(next_number(&mut tx, DocKind::CreditNote, 2031).await.unwrap(), "GS2031-0001");
    tx.execute("UPDATE elager_nummernkreis SET Praefix = 'AR' WHERE Art = 'Rechnung' AND Jahr = 2031", &[]).await.unwrap();
    assert_eq!(next_number(&mut tx, DocKind::Invoice, 2032).await.unwrap(), "AR2032-0001");
    assert!(next_number(&mut tx, DocKind::Invoice, 99).await.is_err());
    tx.commit().await.unwrap();
}

async fn invoice_lock(db: &Db) {
    ok(db, "INSERT INTO elager_rechnung (Kunde_Name) VALUES ('Kunde A')").await;
    let re = int(db, "SELECT MAX(ID) FROM elager_rechnung").await;
    let pos = |nr: i64| {
        format!(
            "INSERT INTO elager_rechnungpos (Rechnung_ID, Nr, Bezeichnung, Menge, Einzelpreis, USt_Satz, Netto) \
             VALUES ({re}, {nr}, 'Gerät', 2, 10.5, 19, 21)"
        )
    };
    // a draft is freely editable
    ok(db, &pos(1)).await;
    ok(db, &pos(2)).await;
    ok(db, &format!("UPDATE elager_rechnungpos SET Menge = 3, Netto = 31.5 WHERE Rechnung_ID = {re} AND Nr = 1")).await;
    ok(db, &format!("DELETE FROM elager_rechnungpos WHERE Rechnung_ID = {re} AND Nr = 2")).await;
    ok(db, &format!("UPDATE elager_rechnung SET Kunde_Name = 'Kunde B', Summe_Netto = 31.5 WHERE ID = {re}")).await;
    // an issued invoice needs its number (CHECK)
    assert!(exec(db, &format!("UPDATE elager_rechnung SET Status = 'ausgestellt' WHERE ID = {re}")).await.is_err());
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = 'RE2031-9001', Datum = '2031-01-02' WHERE ID = {re}")).await;

    const L: &str = "gesperrt";
    refused(db, &format!("UPDATE elager_rechnung SET Kunde_Name = 'Kunde C' WHERE ID = {re}"), L).await;
    refused(db, &format!("UPDATE elager_rechnung SET Nummer = 'RE2031-9002' WHERE ID = {re}"), L).await;
    refused(db, &format!("UPDATE elager_rechnung SET Summe_Netto = 1 WHERE ID = {re}"), L).await;
    refused(db, &format!("UPDATE elager_rechnung SET Status = 'Entwurf' WHERE ID = {re}"), L).await;
    refused(db, &format!("UPDATE elager_rechnung SET Status = 'bezahlt', Datum = '2031-01-03' WHERE ID = {re}"), L).await;
    refused(db, &format!("DELETE FROM elager_rechnung WHERE ID = {re}"), L).await;
    refused(db, &format!("UPDATE elager_rechnungpos SET Menge = 1 WHERE Rechnung_ID = {re}"), L).await;
    refused(db, &format!("DELETE FROM elager_rechnungpos WHERE Rechnung_ID = {re}"), L).await;
    refused(db, &pos(3), L).await;
    // moving a line of a draft into the issued invoice
    ok(db, "INSERT INTO elager_rechnung (Kunde_Name) VALUES ('Entwurf')").await;
    let draft = int(db, "SELECT MAX(ID) FROM elager_rechnung").await;
    ok(db, &format!(
        "INSERT INTO elager_rechnungpos (Rechnung_ID, Nr, Bezeichnung, Menge, Einzelpreis, USt_Satz, Netto) VALUES ({draft}, 1, 'X', 1, 1, 19, 1)"
    ))
    .await;
    refused(db, &format!("UPDATE elager_rechnungpos SET Rechnung_ID = {re} WHERE Rechnung_ID = {draft}"), L).await;
    ok(db, &format!("DELETE FROM elager_rechnungpos WHERE Rechnung_ID = {draft}")).await;
    ok(db, &format!("DELETE FROM elager_rechnung WHERE ID = {draft}")).await;
    assert_eq!(int(db, &format!("SELECT COUNT(*) FROM elager_rechnungpos WHERE Rechnung_ID = {re}")).await, 1);

    // allowed: payment, ausgestellt → bezahlt → storniert
    ok(db, &format!("UPDATE elager_rechnung SET Bezahlt_Am = '2031-01-10', Bezahlt_Betrag = 37.49 WHERE ID = {re}")).await;
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'bezahlt' WHERE ID = {re}")).await;
    ok(db, &format!("UPDATE elager_rechnung SET Bezahlt_Betrag = 37.48 WHERE ID = {re}")).await;
    refused(db, &format!("UPDATE elager_rechnung SET Status = 'ausgestellt' WHERE ID = {re}"), L).await;
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'storniert' WHERE ID = {re}")).await;
    refused(db, &format!("UPDATE elager_rechnung SET Bezahlt_Am = '2031-01-11' WHERE ID = {re}"), L).await;
    refused(db, &format!("UPDATE elager_rechnung SET Status = 'bezahlt' WHERE ID = {re}"), L).await;
    refused(db, &format!("DELETE FROM elager_rechnung WHERE ID = {re}"), L).await;
    assert_eq!(int(db, &format!("SELECT COUNT(*) FROM elager_rechnung WHERE ID = {re} AND Kunde_Name = 'Kunde B'")).await, 1);

    // ausgestellt → storniert directly
    ok(db, "INSERT INTO elager_rechnung (Kunde_Name) VALUES ('Kunde D')").await;
    let re2 = int(db, "SELECT MAX(ID) FROM elager_rechnung").await;
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = 'RE2031-9003' WHERE ID = {re2}")).await;
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'storniert' WHERE ID = {re2}")).await;
    // numbers are unique
    ok(db, "INSERT INTO elager_rechnung (Kunde_Name) VALUES ('Kunde E')").await;
    let re3 = int(db, "SELECT MAX(ID) FROM elager_rechnung").await;
    assert!(exec(db, &format!("UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = 'RE2031-9003' WHERE ID = {re3}")).await.is_err());
}

async fn delivery_note_lock(db: &Db) {
    ok(db, "INSERT INTO elager_lieferschein (Kunde_Name, Datum) VALUES ('Kunde A', '2031-02-01')").await;
    let ls = int(db, "SELECT MAX(ID) FROM elager_lieferschein").await;
    let pos = |nr: i64| {
        format!(
            "INSERT INTO elager_lieferscheinpos (Lieferschein_ID, Nr, Art, Bezeichnung, Menge) VALUES ({ls}, {nr}, 'Bauteil', 'BC547', 10)"
        )
    };
    ok(db, &pos(1)).await;
    ok(db, &pos(2)).await;
    ok(db, &format!("UPDATE elager_lieferscheinpos SET Menge = 12 WHERE Lieferschein_ID = {ls} AND Nr = 1")).await;
    ok(db, &format!("DELETE FROM elager_lieferscheinpos WHERE Lieferschein_ID = {ls} AND Nr = 2")).await;
    ok(db, &format!("UPDATE elager_lieferschein SET Status = 'ausgeliefert', Nummer = 'LS2031-9001' WHERE ID = {ls}")).await;

    const L: &str = "gesperrt";
    refused(db, &format!("UPDATE elager_lieferschein SET Datum = '2031-02-02' WHERE ID = {ls}"), L).await;
    refused(db, &format!("UPDATE elager_lieferschein SET Status = 'Entwurf' WHERE ID = {ls}"), L).await;
    refused(db, &format!("DELETE FROM elager_lieferschein WHERE ID = {ls}"), L).await;
    refused(db, &format!("UPDATE elager_lieferscheinpos SET Menge = 1 WHERE Lieferschein_ID = {ls}"), L).await;
    refused(db, &format!("DELETE FROM elager_lieferscheinpos WHERE Lieferschein_ID = {ls}"), L).await;
    refused(db, &pos(3), L).await;
    // invoiced with its invoice, released again by the invoice's cancellation
    assert!(exec(db, &format!("UPDATE elager_lieferschein SET Status = 'berechnet' WHERE ID = {ls}")).await.is_err());
    ok(db, &format!("UPDATE elager_lieferschein SET Status = 'berechnet', Rechnung_ID = 1 WHERE ID = {ls}")).await;
    refused(db, &format!("UPDATE elager_lieferschein SET Status = 'storniert', Rechnung_ID = NULL WHERE ID = {ls}"), L).await;
    ok(db, &format!("UPDATE elager_lieferschein SET Status = 'ausgeliefert', Rechnung_ID = NULL WHERE ID = {ls}")).await;
    ok(db, &format!("UPDATE elager_lieferschein SET Status = 'storniert' WHERE ID = {ls}")).await;
    refused(db, &format!("UPDATE elager_lieferschein SET Status = 'ausgeliefert' WHERE ID = {ls}"), L).await;
    refused(db, &format!("DELETE FROM elager_lieferschein WHERE ID = {ls}"), L).await;
    // a draft can be deleted
    ok(db, "INSERT INTO elager_lieferschein (Kunde_Name) VALUES ('weg')").await;
    ok(db, "DELETE FROM elager_lieferschein WHERE Kunde_Name = 'weg'").await;
}

async fn vat_rates(db: &Db) {
    // seeded: 19 % since 2007-01-01, 7 % since 1983-07-01, both open-ended
    assert_eq!(int(db, "SELECT COUNT(*) FROM elager_ust_satz WHERE Gueltig_Bis IS NULL").await, 2);
    assert_eq!(rate(db, LEVEL_NORMAL, "2020-08-15").await.as_deref(), Some("19"));
    assert_eq!(rate(db, LEVEL_REDUCED, "1990-01-01").await.as_deref(), Some("7"));
    assert_eq!(rate(db, LEVEL_NORMAL, "2006-12-31").await, None);
    assert_eq!(rate(db, LEVEL_REDUCED, "1983-06-30").await, None);

    // a temporary rate overlapping the open 19 % row is refused …
    const O: &str = "überschneidet";
    let ins = |stufe: &str, satz: &str, ab: &str, bis: &str| {
        format!(
            "INSERT INTO elager_ust_satz (Kategorie, Stufe, Satz, Gueltig_Ab, Gueltig_Bis) VALUES ('S', '{stufe}', {satz}, '{ab}', {bis})"
        )
    };
    refused(db, &ins("normal", "16", "2020-07-01", "'2020-12-31'"), O).await;
    // … the old row is closed and the new rates follow as new rows
    ok(db, "UPDATE elager_ust_satz SET Gueltig_Bis = '2020-06-30' WHERE Stufe = 'normal' AND Gueltig_Ab = '2007-01-01'").await;
    ok(db, &ins("normal", "16", "2020-07-01", "'2020-12-31'")).await;
    ok(db, &ins("normal", "19", "2021-01-01", "NULL")).await;
    ok(db, "UPDATE elager_ust_satz SET Gueltig_Bis = '2020-06-30' WHERE Stufe = 'ermaessigt' AND Gueltig_Ab = '1983-07-01'").await;
    ok(db, &ins("ermaessigt", "5", "2020-07-01", "'2020-12-31'")).await;
    ok(db, &ins("ermaessigt", "7", "2021-01-01", "NULL")).await;
    assert_eq!(rate(db, LEVEL_NORMAL, "2020-06-30").await.as_deref(), Some("19"));
    assert_eq!(rate(db, LEVEL_NORMAL, "2020-07-01").await.as_deref(), Some("16"));
    assert_eq!(rate(db, LEVEL_NORMAL, "2020-08-15").await.as_deref(), Some("16"));
    assert_eq!(rate(db, LEVEL_NORMAL, "2020-12-31").await.as_deref(), Some("16"));
    assert_eq!(rate(db, LEVEL_NORMAL, "2021-01-01").await.as_deref(), Some("19"));
    assert_eq!(rate(db, LEVEL_NORMAL, "2031-05-05").await.as_deref(), Some("19"));
    assert_eq!(rate(db, LEVEL_REDUCED, "2020-08-15").await.as_deref(), Some("5"));
    assert_eq!(rate(db, LEVEL_REDUCED, "2021-03-01").await.as_deref(), Some("7"));
    // overlaps are refused on insert and update; another category is independent
    refused(db, &ins("normal", "18", "2020-12-01", "'2021-02-01'"), O).await;
    refused(db, &ins("normal", "19", "2030-01-01", "NULL"), O).await;
    refused(db, "UPDATE elager_ust_satz SET Gueltig_Bis = '2021-01-05' WHERE Satz = 16", O).await;
    refused(db, "UPDATE elager_ust_satz SET Gueltig_Ab = '2020-06-01' WHERE Satz = 16", O).await;
    ok(db, "INSERT INTO elager_ust_satz (Kategorie, Stufe, Satz, Gueltig_Ab) VALUES ('Z', 'normal', 0, '2023-01-01')").await;
    // the end before the start (CHECK)
    assert!(exec(db, &ins("normal", "17", "2040-01-02", "'2040-01-01'")).await.is_err());

    // a rate used by an invoice line keeps its values
    let id16 = int(db, "SELECT ID FROM elager_ust_satz WHERE Satz = 16").await;
    ok(db, "INSERT INTO elager_rechnung (Kunde_Name) VALUES ('USt')").await;
    let re = int(db, "SELECT MAX(ID) FROM elager_rechnung").await;
    ok(db, &format!(
        "INSERT INTO elager_rechnungpos (Rechnung_ID, Nr, Bezeichnung, Menge, Einzelpreis, USt_Satz, UstSatz_ID, Netto) \
         VALUES ({re}, 1, 'Dienst', 1, 100, 16, {id16}, 100)"
    ))
    .await;
    const U: &str = "verwendet";
    refused(db, &format!("UPDATE elager_ust_satz SET Satz = 15 WHERE ID = {id16}"), U).await;
    refused(db, &format!("UPDATE elager_ust_satz SET Gueltig_Ab = '2020-07-02' WHERE ID = {id16}"), U).await;
    refused(db, &format!("DELETE FROM elager_ust_satz WHERE ID = {id16}"), U).await;
    ok(db, &format!("UPDATE elager_ust_satz SET Bezeichnung = 'befristet (Corona)' WHERE ID = {id16}")).await;
    // the line keeps its snapshot of the rate
    assert_eq!(int(db, &format!("SELECT COUNT(*) FROM elager_rechnungpos WHERE UstSatz_ID = {id16} AND USt_Satz = 16")).await, 1);

    // an upgrade does not seed again, the user's rows stay as they are
    let before = int(db, "SELECT COUNT(*) FROM elager_ust_satz").await;
    ok(db, "DELETE FROM elager_ust_satz WHERE Kategorie = 'Z'").await;
    rerun_ddl(db).await;
    assert_eq!(int(db, "SELECT COUNT(*) FROM elager_ust_satz").await, before - 1);
    assert_eq!(int(db, "SELECT COUNT(*) FROM elager_ust_satz WHERE Kategorie = 'S' AND Gueltig_Bis IS NULL").await, 2);
    assert_eq!(rate(db, LEVEL_NORMAL, "2020-08-15").await.as_deref(), Some("16"));
    // the triggers survive the rerun
    refused(db, &format!("DELETE FROM elager_ust_satz WHERE ID = {id16}"), U).await;
}

async fn audit(db: &Db) {
    // IDGUID and AendDatum are stamped, changes are in elager_audit
    let missing = int(db, "SELECT COUNT(*) FROM elager_rechnung WHERE IDGUID IS NULL OR AendDatum IS NULL").await;
    assert_eq!(missing, 0);
    let n = int(db, "SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_rechnung'").await;
    assert!(n > 0, "audit of elager_rechnung");
    assert!(int(db, "SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_nummernkreis'").await > 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sales_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    suite(&db).await;
    // uninstall keeps tables and lock triggers, purge too
    ddl::uninstall(&db, true).await.unwrap();
    assert_eq!(int(&db, "SELECT COUNT(*) FROM elager_rechnung WHERE Status = 'storniert'").await, 2);
    refused(&db, "DELETE FROM elager_rechnung WHERE Status = 'storniert'", "gesperrt").await;
    ok(&db, "INSERT INTO elager_rechnung (Kunde_Name) VALUES ('nach Purge')").await;
    // installing again after purge (marker gone, rates kept) seeds nothing
    let rates = int(&db, "SELECT COUNT(*) FROM elager_ust_satz").await;
    db.reload_schema().await.unwrap();
    ddl::install(&db).await.unwrap();
    assert_eq!(int(&db, "SELECT COUNT(*) FROM elager_ust_satz").await, rates);
    assert_eq!(rate(&db, LEVEL_NORMAL, "2020-08-15").await.as_deref(), Some("16"));
    refused(&db, "DELETE FROM elager_rechnung WHERE Status = 'storniert'", "gesperrt").await;
}

/// A database with only the ElageR base and the sales tables (no EleLa schema).
async fn fresh(url: String) -> Db {
    let db = Db::connect(ConnectOptions { url, readonly: false, create: false }).await.unwrap();
    let mut drop = vec![];
    for t in ddl_sales::SALES_TABLES.iter().rev() {
        drop.push(match db.backend {
            Backend::Postgres => format!("DROP TABLE IF EXISTS {t} CASCADE"),
            _ => format!("DROP TABLE IF EXISTS {t}"),
        });
    }
    for s in drop {
        db.execute_raw(&s).await.unwrap();
    }
    ddl::run(&db, &ddl::base_statements(db.backend, &[])).await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}'", ddl_sales::VAT_SEEDED)).await.unwrap();
    rerun_ddl(&db).await;
    db.reload_schema().await.unwrap();
    db
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sales_postgres() {
    let Some(url) = std::env::var("ELAGER_TEST_SALES_PG_URL").ok().filter(|u| !u.is_empty()) else { return };
    let db = fresh(url).await;
    suite(&db).await;
    ddl::uninstall(&db, false).await.unwrap();
    refused(&db, "DELETE FROM elager_rechnung WHERE Status = 'storniert'", "gesperrt").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sales_mysql() {
    let Some(url) = std::env::var("ELAGER_TEST_SALES_MYSQL_URL").ok().filter(|u| !u.is_empty()) else { return };
    let db = fresh(url).await;
    suite(&db).await;
    ddl::uninstall(&db, false).await.unwrap();
    refused(&db, "DELETE FROM elager_rechnung WHERE Status = 'storniert'", "gesperrt").await;
}
