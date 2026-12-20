// SPDX-FileCopyrightText: 2026 ElagER contributors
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

/// Number tokens of the code lines of `src` (comments left out).
fn number_tokens(src: &str) -> Vec<String> {
    src.lines()
        .map(|l| l.split("//").next().unwrap())
        .flat_map(|l| l.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_')).map(str::to_string).collect::<Vec<_>>())
        .filter(|t| t.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .collect()
}

#[test]
fn no_vat_rate_in_code() {
    // the rates exist only as seed rows of elager_ust_satz, never in a trigger or in Rust
    let rates = ["19", "7", "16", "19.0", "7.0", "16.0", "5.0", "19.00", "7.00", "16.00", "5.00"];
    let ddl = include_str!("../db/ddl_sales.rs");
    // everything but the seed function
    let (head, tail) = ddl.split_once("fn vat_seed").unwrap();
    let rest = tail.split_once("\n}\n").unwrap().1;
    for t in number_tokens(head).into_iter().chain(number_tokens(rest)) {
        assert!(!rates.contains(&t.as_str()), "rate {t} in ddl_sales.rs outside the seed");
    }
    let code = include_str!("sales.rs");
    for t in number_tokens(code) {
        assert!(!rates.contains(&t.as_str()) && t != "5", "rate {t} in sales.rs");
    }
    for pat in ["dec!(", "Decimal::from(", "Decimal::new(", "from_f64"] {
        assert!(!code.contains(pat), "{pat} in sales.rs");
    }
    // the check itself finds a rate
    assert!(number_tokens("let r = dec!(19); // 7").contains(&"19".to_string()));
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
    first_of_year(db).await;
    number_range_lock(db).await;
    invoice_lock(db).await;
    delivery_note_lock(db).await;
    vat_rates(db).await;
    replace_bypass(db).await;
    concurrent_issue(db).await;
    audit(db).await;
    project_location(db).await;
}

/// The v46 table of a project's compartment (`db::ddl_location`) on every
/// backend: created twice (idempotent), stamped, one row per project.
async fn project_location(db: &Db) {
    use crate::db::ddl_location::{statements, TABLE};
    let probe = match db.backend {
        Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    for _ in 0..2 {
        assert!(db.locked_unless(&[], probe, &statements(db.backend)).await.unwrap());
    }
    ok(db, &format!("DELETE FROM {TABLE} WHERE Projekt_ID = 900001")).await;
    ok(db, &format!("INSERT INTO {TABLE} (Projekt_ID, Projekt_GUID, Fach) VALUES (900001, '{{G}}', '3')")).await;
    assert_eq!(int(db, &format!("SELECT COUNT(*) FROM {TABLE} WHERE Projekt_ID = 900001 AND IDGUID IS NOT NULL AND AendDatum IS NOT NULL")).await, 1);
    assert!(exec(db, &format!("INSERT INTO {TABLE} (Projekt_ID, Fach) VALUES (900001, '4')")).await.is_err(), "one row per project");
    ok(db, &format!("DELETE FROM {TABLE} WHERE Projekt_ID = 900001")).await;
}

/// New draft invoice; returns its ID.
async fn draft(db: &Db, kunde: &str) -> i64 {
    ok(db, &format!("INSERT INTO elager_rechnung (Kunde_Name) VALUES ('{kunde}')")).await;
    int(db, "SELECT MAX(ID) FROM elager_rechnung").await
}

/// Adds line `nr` to invoice `re`; returns its ID.
async fn line(db: &Db, re: i64, nr: i64) -> i64 {
    ok(db, &format!(
        "INSERT INTO elager_rechnungpos (Rechnung_ID, Nr, Bezeichnung, Menge, Einzelpreis, USt_Satz, Netto) VALUES ({re}, {nr}, 'X', 1, 1, 19, 1)"
    ))
    .await;
    int(db, "SELECT MAX(ID) FROM elager_rechnungpos").await
}

async fn issue(db: &Db, re: i64, nummer: &str) {
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = '{nummer}' WHERE ID = {re}")).await;
}

/// The statement that replaces a row on a key conflict in this dialect:
/// SQLite `INSERT OR REPLACE` (no DELETE trigger), MySQL `REPLACE` (DELETE
/// trigger), PostgreSQL `INSERT … ON CONFLICT (key) DO UPDATE`.
fn replace(db: &Db, table: &str, key: &str, cols: &str, vals: &str) -> String {
    match db.backend {
        Backend::Sqlite => format!("INSERT OR REPLACE INTO {table} ({cols}) VALUES ({vals})"),
        Backend::MySql => format!("REPLACE INTO {table} ({cols}) VALUES ({vals})"),
        Backend::Postgres => {
            let set = cols.split(',').map(str::trim).filter(|c| !key.split(',').map(str::trim).any(|k| k.eq_ignore_ascii_case(c)))
                .map(|c| format!("{c} = EXCLUDED.{c}")).collect::<Vec<_>>().join(", ");
            format!("INSERT INTO {table} ({cols}) VALUES ({vals}) ON CONFLICT ({key}) DO UPDATE SET {set}")
        }
    }
}

/// `UPDATE OR REPLACE` on SQLite, a plain UPDATE elsewhere.
fn update_replace(db: &Db, rest: &str) -> String {
    match db.backend {
        Backend::Sqlite => format!("UPDATE OR REPLACE {rest}"),
        _ => format!("UPDATE {rest}"),
    }
}

/// H1: replacing a locked row by key conflict is refused (SQLite fires no
/// DELETE trigger for rows removed by REPLACE).
async fn replace_bypass(db: &Db) {
    let re = draft(db, "Ersatz").await;
    let l = line(db, re, 1).await;
    issue(db, re, "RE2031-9101").await;
    let d = draft(db, "Entwurf R").await;
    let ld = line(db, d, 1).await;
    let still = |re: i64| format!("SELECT COUNT(*) FROM elager_rechnung WHERE ID = {re} AND Status = 'ausgestellt' AND Nummer = 'RE2031-9101'");

    assert!(exec(db, &replace(db, "elager_rechnung", "ID", "ID, Kunde_Name", &format!("{re}, 'X'"))).await.is_err());
    assert!(exec(db, &update_replace(db, &format!("elager_rechnung SET Nummer = 'RE2031-9101' WHERE ID = {d}"))).await.is_err());
    assert!(exec(db, &update_replace(db, &format!("elager_rechnung SET ID = {re} WHERE ID = {d}"))).await.is_err());
    assert_eq!(int(db, &still(re)).await, 1, "issued invoice replaced");
    let cols = "ID, Rechnung_ID, Nr, Bezeichnung, Menge, Einzelpreis, USt_Satz, Netto";
    assert!(exec(db, &replace(db, "elager_rechnungpos", "ID", cols, &format!("{l}, {d}, 9, 'Y', 1, 1, 19, 1"))).await.is_err());
    assert!(exec(db, &update_replace(db, &format!("elager_rechnungpos SET ID = {l} WHERE ID = {ld}"))).await.is_err());
    assert_eq!(int(db, &format!("SELECT COUNT(*) FROM elager_rechnungpos WHERE ID = {l} AND Rechnung_ID = {re}")).await, 1, "locked line replaced");
    if db.backend == Backend::Sqlite {
        refused(db, &format!("INSERT OR REPLACE INTO elager_rechnung (ID, Kunde_Name) VALUES ({re}, 'X')"), "gesperrt").await;
        refused(db, &format!("INSERT OR REPLACE INTO elager_rechnung (Kunde_Name, Nummer) VALUES ('X', 'RE2031-9101')"), "gesperrt").await;
    }

    // delivery note and its line
    ok(db, "INSERT INTO elager_lieferschein (Kunde_Name) VALUES ('Ersatz')").await;
    let ls = int(db, "SELECT MAX(ID) FROM elager_lieferschein").await;
    ok(db, &format!("INSERT INTO elager_lieferscheinpos (Lieferschein_ID, Nr, Bezeichnung, Menge) VALUES ({ls}, 1, 'Z', 1)")).await;
    let lp = int(db, "SELECT MAX(ID) FROM elager_lieferscheinpos").await;
    ok(db, &format!("UPDATE elager_lieferschein SET Status = 'ausgeliefert', Nummer = 'LS2031-9101' WHERE ID = {ls}")).await;
    ok(db, "INSERT INTO elager_lieferschein (Kunde_Name) VALUES ('Ersatz-Entwurf')").await;
    let lsd = int(db, "SELECT MAX(ID) FROM elager_lieferschein").await;
    assert!(exec(db, &replace(db, "elager_lieferschein", "ID", "ID, Kunde_Name", &format!("{ls}, 'X'"))).await.is_err());
    assert!(exec(db, &update_replace(db, &format!("elager_lieferschein SET Nummer = 'LS2031-9101' WHERE ID = {lsd}"))).await.is_err());
    assert!(exec(db, &replace(db, "elager_lieferscheinpos", "ID", "ID, Lieferschein_ID, Nr, Bezeichnung, Menge", &format!("{lp}, {lsd}, 1, 'Y', 1"))).await.is_err());
    assert_eq!(int(db, &format!("SELECT COUNT(*) FROM elager_lieferschein WHERE ID = {ls} AND Status = 'ausgeliefert'")).await, 1);
    assert_eq!(int(db, &format!("SELECT COUNT(*) FROM elager_lieferscheinpos WHERE ID = {lp} AND Lieferschein_ID = {ls}")).await, 1);

    // a used VAT rate
    let used = int(db, "SELECT MIN(UstSatz_ID) FROM elager_rechnungpos WHERE UstSatz_ID IS NOT NULL").await;
    let cols = "ID, Kategorie, Stufe, Satz, Gueltig_Ab";
    assert!(exec(db, &replace(db, "elager_ust_satz", "ID", cols, &format!("{used}, 'K', 'normal', 0, '2099-01-01'"))).await.is_err());
    ok(db, "INSERT INTO elager_ust_satz (Kategorie, Stufe, Satz, Gueltig_Ab) VALUES ('G', 'normal', 0, '2023-01-01')").await;
    let free = int(db, "SELECT MAX(ID) FROM elager_ust_satz").await;
    assert!(exec(db, &update_replace(db, &format!("elager_ust_satz SET ID = {used} WHERE ID = {free}"))).await.is_err());
    assert_eq!(int(db, &format!("SELECT COUNT(*) FROM elager_ust_satz WHERE ID = {used} AND Satz = 16")).await, 1, "used rate replaced");
    if db.backend == Backend::Sqlite {
        refused(db, &format!("INSERT OR REPLACE INTO elager_ust_satz ({cols}) VALUES ({used}, 'K', 'normal', 0, '2099-01-01')"), "besteht bereits").await;
    }

    // a number range in use
    let last = int(db, "SELECT Letzte_Nr FROM elager_nummernkreis WHERE Art = 'Rechnung' AND Jahr = 2031").await;
    let cols = "Art, Jahr, Praefix, Letzte_Nr";
    assert!(exec(db, &replace(db, "elager_nummernkreis", "Art, Jahr", cols, "'Rechnung', 2031, 'AR', 0")).await.is_err());
    assert_eq!(int(db, "SELECT Letzte_Nr FROM elager_nummernkreis WHERE Art = 'Rechnung' AND Jahr = 2031").await, last);
}

/// M3: a line inserted while another transaction issues its invoice waits for
/// it and is refused afterwards.
async fn concurrent_issue(db: &Db) {
    let re = draft(db, "Parallel").await;
    line(db, re, 1).await;
    let mut tx = db.begin("tester").await.unwrap();
    tx.execute(&format!("UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = 'RE2031-9301' WHERE ID = {re}"), &[])
        .await
        .unwrap();
    let db2 = db.clone();
    let other = tokio::spawn(async move {
        db2.execute_raw(&format!(
            "INSERT INTO elager_rechnungpos (Rechnung_ID, Nr, Bezeichnung, Menge, Einzelpreis, USt_Satz, Netto) VALUES ({re}, 2, 'spät', 1, 1, 19, 1)"
        ))
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!other.is_finished(), "the line must wait for the issuing transaction");
    tx.commit().await.unwrap();
    let e = other.await.unwrap().expect_err("line in an issued invoice");
    assert!(format!("{e:#}").contains("gesperrt"), "{e:#}");
    assert_eq!(int(db, &format!("SELECT COUNT(*) FROM elager_rechnungpos WHERE Rechnung_ID = {re}")).await, 1);
}

/// L2: a number range in use only grows; prefixes of invoices and credit notes differ per year.
async fn number_range_lock(db: &Db) {
    const L: &str = "Nummernkreis";
    let w = "WHERE Art = 'Rechnung' AND Jahr = 2031";
    refused(db, &format!("UPDATE elager_nummernkreis SET Letzte_Nr = 1 {w}"), L).await;
    refused(db, &format!("UPDATE elager_nummernkreis SET Jahr = 2030 {w}"), L).await;
    refused(db, &format!("UPDATE elager_nummernkreis SET Art = 'Lieferschein' {w}"), L).await;
    refused(db, &format!("DELETE FROM elager_nummernkreis {w}"), L).await;
    ok(db, &format!("UPDATE elager_nummernkreis SET Letzte_Nr = Letzte_Nr + 1 {w}")).await;
    ok(db, &format!("UPDATE elager_nummernkreis SET Letzte_Nr = Letzte_Nr - 1 + 1 {w}")).await;
    // Rechnung 2031 has prefix AR (see `numbers`)
    const P: &str = "Präfix";
    refused(db, "UPDATE elager_nummernkreis SET Praefix = 'AR' WHERE Art = 'Gutschrift' AND Jahr = 2031", P).await;
    refused(db, "INSERT INTO elager_nummernkreis (Art, Jahr, Praefix) VALUES ('Gutschrift', 2032, 'AR')", P).await;
    // delivery notes have their own numbers
    ok(db, "INSERT INTO elager_nummernkreis (Art, Jahr, Praefix) VALUES ('Lieferschein', 2032, 'AR')").await;
    // an unused range can still go
    ok(db, "DELETE FROM elager_nummernkreis WHERE Art = 'Lieferschein' AND Jahr = 2032").await;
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
    // purchase orders (v27): their own range BE, gap-free like the others
    assert_eq!(next_number(&mut tx, DocKind::PurchaseOrder, 2031).await.unwrap(), "BE2031-0001");
    assert_eq!(next_number(&mut tx, DocKind::PurchaseOrder, 2031).await.unwrap(), "BE2031-0002");
    tx.execute("UPDATE elager_nummernkreis SET Praefix = 'AR' WHERE Art = 'Rechnung' AND Jahr = 2031", &[]).await.unwrap();
    assert_eq!(next_number(&mut tx, DocKind::Invoice, 2032).await.unwrap(), "AR2032-0001");
    assert!(next_number(&mut tx, DocKind::Invoice, 99).await.is_err());
    tx.commit().await.unwrap();
}

/// The first numbers of a year (2029: no earlier range, default prefixes),
/// taken concurrently: every transaction creates
/// two missing ranges one after the other, as issuing an invoice does
/// (`Rechnung`, then the journal's `Buchung`; here `Bestellung`, which also
/// sorts before `Rechnung`). On MySQL/MariaDB two concurrent creators used to
/// end in a deadlock (1213, see `next_number`); no retry here, so every
/// transaction must get through on its first attempt.
async fn first_of_year(db: &Db) {
    const N: usize = 8;
    let mut tasks = Vec::new();
    for _ in 0..N {
        let db = db.clone();
        tasks.push(tokio::spawn(async move {
            let mut tx = db.begin("tester").await?;
            let re = next_number(&mut tx, DocKind::Invoice, 2029).await?;
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            let be = next_number(&mut tx, DocKind::PurchaseOrder, 2029).await?;
            tx.commit().await?;
            anyhow::Ok((re, be))
        }));
    }
    let (mut res, mut bes) = (BTreeSet::new(), BTreeSet::new());
    for t in tasks {
        let (re, be) = t.await.unwrap().unwrap();
        assert!(res.insert(re.clone()), "duplicate {re}");
        assert!(bes.insert(be.clone()), "duplicate {be}");
    }
    assert_eq!(res, (1..=N as i64).map(|n| format_number("RE", 2029, n)).collect::<BTreeSet<_>>());
    assert_eq!(bes, (1..=N as i64).map(|n| format_number("BE", 2029, n)).collect::<BTreeSet<_>>());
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
    // L1: a new invoice starts as a draft; a draft with lines is not deleted
    refused(db, "INSERT INTO elager_rechnung (Status, Nummer) VALUES ('ausgestellt', 'RE2031-9999')", "Entwurf").await;
    refused(db, &format!("DELETE FROM elager_rechnung WHERE ID = {re}"), "Positionen").await;
    ok(db, &format!("UPDATE elager_rechnung SET Kunde_Zusatz = 'Mueller' WHERE ID = {re}")).await;
    // an issued invoice needs its number (CHECK)
    assert!(exec(db, &format!("UPDATE elager_rechnung SET Status = 'ausgestellt' WHERE ID = {re}")).await.is_err());
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = 'RE2031-9001', Datum = '2031-01-02' WHERE ID = {re}")).await;

    const L: &str = "gesperrt";
    refused(db, &format!("UPDATE elager_rechnung SET Kunde_Name = 'Kunde C' WHERE ID = {re}"), L).await;
    // only case, accents or trailing spaces (MySQL/MariaDB collations take them for equal)
    refused(db, &format!("UPDATE elager_rechnung SET Kunde_Name = 'KUNDE B' WHERE ID = {re}"), L).await;
    refused(db, &format!("UPDATE elager_rechnung SET Kunde_Name = 'Kunde B ' WHERE ID = {re}"), L).await;
    refused(db, &format!("UPDATE elager_rechnung SET Nummer = 're2031-9001' WHERE ID = {re}"), L).await;
    refused(db, &format!("UPDATE elager_rechnung SET Kunde_Zusatz = 'Müller' WHERE ID = {re}"), L).await;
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

    // allowed: payment, ausgestellt → bezahlt (→ ausgestellt: payment reversed, v32) → storniert
    ok(db, &format!("UPDATE elager_rechnung SET Bezahlt_Am = '2031-01-10', Bezahlt_Betrag = 37.49 WHERE ID = {re}")).await;
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'bezahlt' WHERE ID = {re}")).await;
    ok(db, &format!("UPDATE elager_rechnung SET Bezahlt_Betrag = 37.48 WHERE ID = {re}")).await;
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'ausgestellt' WHERE ID = {re}")).await;
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'bezahlt' WHERE ID = {re}")).await;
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
    // M2: only with an existing invoice that is a draft or issued
    const I: &str = "berechnet nur";
    let cancelled = int(db, "SELECT MIN(ID) FROM elager_rechnung WHERE Status = 'storniert'").await;
    refused(db, &format!("UPDATE elager_lieferschein SET Status = 'berechnet', Rechnung_ID = {cancelled} WHERE ID = {ls}"), I).await;
    refused(db, &format!("UPDATE elager_lieferschein SET Status = 'berechnet', Rechnung_ID = 999999 WHERE ID = {ls}"), I).await;
    let re = draft(db, "Sammelrechnung").await;
    line(db, re, 1).await;
    issue(db, re, "RE2031-9201").await;
    ok(db, &format!("UPDATE elager_lieferschein SET Status = 'berechnet', Rechnung_ID = {re} WHERE ID = {ls}")).await;
    refused(db, &format!("UPDATE elager_lieferschein SET Status = 'storniert', Rechnung_ID = NULL WHERE ID = {ls}"), L).await;
    // back only after the invoice was cancelled
    refused(db, &format!("UPDATE elager_lieferschein SET Status = 'ausgeliefert', Rechnung_ID = NULL WHERE ID = {ls}"), I).await;
    ok(db, &format!("UPDATE elager_rechnung SET Status = 'storniert' WHERE ID = {re}")).await;
    ok(db, &format!("UPDATE elager_lieferschein SET Status = 'ausgeliefert', Rechnung_ID = NULL WHERE ID = {ls}")).await;
    // a draft invoice may take it (R1 issues invoice and notes in one transaction)
    let d = draft(db, "Sammel-Entwurf").await;
    ok(db, &format!("UPDATE elager_lieferschein SET Status = 'berechnet', Rechnung_ID = {d} WHERE ID = {ls}")).await;
    ok(db, &format!("UPDATE elager_lieferschein SET Status = 'ausgeliefert', Rechnung_ID = NULL WHERE ID = {ls}")).await;
    ok(db, &format!("DELETE FROM elager_rechnung WHERE ID = {d}")).await;
    // L1 for delivery notes
    refused(db, "INSERT INTO elager_lieferschein (Status, Nummer) VALUES ('ausgeliefert', 'LS2031-9999')", "Entwurf").await;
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
    // L3: no real date (SQLite keeps any text in a DATE column)
    assert!(exec(db, &ins("normal", "17", "2040-13-01", "NULL")).await.is_err());
    assert!(exec(db, &ins("normal", "17", "2040-01-01", "'2040-02-30'")).await.is_err());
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
    let cancelled = int(&db, "SELECT COUNT(*) FROM elager_rechnung WHERE Status = 'storniert'").await;
    assert!(cancelled >= 2);
    ddl::uninstall(&db, true).await.unwrap();
    assert_eq!(int(&db, "SELECT COUNT(*) FROM elager_rechnung WHERE Status = 'storniert'").await, cancelled);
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

/// A database with only the ElagER base and the sales tables (no EleLa schema).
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
    let Some(url) = std::env::var("ELAGER_TEST_SALES_PG_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(std::env::var_os("ELAGER_TEST_SALES_REQUIRED").is_none(), "ELAGER_TEST_SALES_PG_URL fehlt, ELAGER_TEST_SALES_REQUIRED ist gesetzt");
        return;
    };
    let db = fresh(url).await;
    suite(&db).await;
    ddl::uninstall(&db, false).await.unwrap();
    refused(&db, "DELETE FROM elager_rechnung WHERE Status = 'storniert'", "gesperrt").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sales_mysql() {
    let Some(url) = std::env::var("ELAGER_TEST_SALES_MYSQL_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(std::env::var_os("ELAGER_TEST_SALES_REQUIRED").is_none(), "ELAGER_TEST_SALES_MYSQL_URL fehlt, ELAGER_TEST_SALES_REQUIRED ist gesetzt");
        return;
    };
    let db = fresh(url).await;
    suite(&db).await;
    ddl::uninstall(&db, false).await.unwrap();
    refused(&db, "DELETE FROM elager_rechnung WHERE Status = 'storniert'", "gesperrt").await;
}
