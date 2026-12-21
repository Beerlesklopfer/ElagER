// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DATEV export (J5) on SQLite and – through `invoice::tests::server_suite`,
//! CI job "Verkaufstabellen" – on PostgreSQL and MariaDB: settings, the
//! header, field count per line, Windows-1252, decimal comma, personal
//! accounts (debtor = customer number, creditor = creditor number),
//! Festschreibung per locked month, the fiscal-year boundary, the refusal
//! without consultant/client number or with an unsuitable customer number,
//! reversals and texts with semicolons, quotes and umlauts. The server suite
//! shares its database with the other suites: it books in 2005 (and 2007),
//! years no other suite uses. Invented data.

use super::*;
use crate::domain::incoming as inc;
use crate::domain::ledger::{cancel_manual, post_manual, ManualInput};
use crate::domain::periods;
use serde_json::{json, Map};
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

/// Splits a CSV line at `;` outside quotes; quotes are kept.
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut q = false;
    for c in line.chars() {
        match c {
            '"' => {
                q = !q;
                out.last_mut().unwrap().push(c);
            }
            ';' if !q => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// Windows-1252 bytes back to text (for the assertions).
fn decode(b: &[u8]) -> String {
    encoding_rs::WINDOWS_1252.decode(b).0.into_owned()
}

fn head(festgeschrieben: bool) -> Head {
    Head {
        settings: Settings { beraternummer: Some(29098), mandantennummer: Some(55003), sachkontenlaenge: 4, wj_beginn_monat: 1 },
        wj_beginn: date("2005-01-01"),
        von: date("2005-01-01"),
        bis: date("2005-12-31"),
        erzeugt: date("2005-12-31").and_hms_milli_opt(14, 4, 40, 439).unwrap(),
        benutzer: "Jörg".into(),
        kontenrahmen: Some("SKR03".into()),
        festgeschrieben,
    }
}

#[test]
fn header_line() {
    let h = header(&head(false), Kind::Batch);
    let f = fields(&h);
    assert_eq!(f.len(), 31, "{h}");
    assert!(h.starts_with("\"EXTF\";700;21;\"Buchungsstapel\";13;20051231140440439;;\"RE\";\"Jörg\";\"\";29098;55003;20050101;4;20050101;20051231;"), "{h}");
    assert_eq!(f[18], "1", "Buchungstyp Finanzbuchführung");
    assert_eq!(f[20], "0", "not every row locked");
    assert_eq!(f[21], "\"EUR\"");
    assert_eq!(f[26], "\"03\"", "SKR");
    assert_eq!(fields(&header(&head(true), Kind::Batch))[20], "1");
    let m = header(&head(false), Kind::Master);
    let f = fields(&m);
    assert_eq!(f.len(), 31);
    assert!(m.starts_with("\"EXTF\";700;16;\"Debitoren/Kreditoren\";5;"), "{m}");
    assert_eq!((f[14].as_str(), f[15].as_str(), f[18].as_str()), ("", "", ""), "no period, no booking type for master data");
    assert_eq!(skr_code("SKR04").as_deref(), Some("04"));
    assert_eq!(skr_code("Eigener"), None);
}

#[test]
fn batch_lines_encoding_and_amounts() {
    assert_eq!(BATCH_COLUMNS.len(), 125);
    assert_eq!(BATCH_COLUMNS[113], "Festschreibung");
    assert_eq!(MASTER_COLUMNS.len(), 51);
    let rows = vec![
        Row { betrag: d("1234.5"), konto: "10001".into(), gegenkonto: "8195".into(), belegdatum: date("2005-03-07"), belegfeld1: "RE2005-0001".into(), text: "Reparatur; \"Verstärker\" – Größe €".into(), festgeschrieben: true },
        Row { betrag: d("0.01"), konto: "1200".into(), gegenkonto: "1890".into(), belegdatum: date("2005-12-31"), belegfeld1: "BU2005-000002".into(), text: "Zeile\r\nzwei ✓".into(), festgeschrieben: false },
    ];
    let (bytes, bad) = render_batch(&head(false), &rows);
    assert_eq!(bad, 1, "✓ is not in Windows-1252");
    // Windows-1252: ä = E4, € = 80, – = 96; no UTF-8 multi-byte sequences
    assert!(bytes.contains(&0xE4) && bytes.contains(&0x80) && bytes.contains(&0x96));
    assert!(std::str::from_utf8(&bytes).is_err(), "not UTF-8");
    let text = decode(&bytes);
    assert!(text.ends_with("\r\n"));
    let lines: Vec<&str> = text.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), 4, "header, column names, two rows");
    assert_eq!(fields(lines[1]).len(), 125);
    for l in &lines[2..] {
        assert_eq!(fields(l).len(), 125, "{l}");
    }
    let r = fields(lines[2]);
    assert_eq!((r[0].as_str(), r[1].as_str(), r[2].as_str()), ("1234,50", "\"S\"", "\"EUR\""));
    assert_eq!((r[6].as_str(), r[7].as_str(), r[8].as_str(), r[9].as_str()), ("10001", "8195", "", "0703"));
    assert_eq!(r[10], "\"RE2005-0001\"");
    assert_eq!(r[13], "\"Reparatur; \"\"Verstärker\"\" – Größe €\"");
    assert_eq!(r[113], "1");
    let r = fields(lines[3]);
    assert_eq!((r[0].as_str(), r[9].as_str(), r[113].as_str()), ("0,01", "3112", "0"));
    assert_eq!(r[13], "\"Zeile  zwei ?\"", "line breaks become spaces");
    assert_eq!(amount(d("7")), "7,00");
    assert_eq!(amount(d("1000000.456")), "1000000,46");
}

#[test]
fn master_lines() {
    let p = vec![
        Person { konto: 10001, name: "Erika Mustermann".into(), strasse: "Hauptstraße 5".into(), plz: "54321".into(), ort: "Beispielheim".into(), land: "DE".into(), iban: "DE89370400440532013000".into(), bic: "COBADEFFXXX".into(), ..Default::default() },
        Person { konto: 70001, firma: "Müller; \"Bauteile\" GmbH".into(), name: "Müller".into(), ustidnr: "DE 123 456 789".into(), ..Default::default() },
    ];
    let (bytes, bad) = render_master(&head(false), &p);
    assert_eq!(bad, 0);
    let text = decode(&bytes);
    let lines: Vec<&str> = text.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), 4);
    for l in &lines[1..] {
        assert_eq!(fields(l).len(), 51, "{l}");
    }
    let a = fields(lines[2]);
    assert_eq!((a[0].as_str(), a[5].as_str(), a[6].as_str()), ("10001", "\"Erika Mustermann\"", "0"));
    assert_eq!((a[14].as_str(), a[15].as_str(), a[17].as_str(), a[18].as_str(), a[19].as_str()), ("\"STR\"", "\"Hauptstraße 5\"", "\"54321\"", "\"Beispielheim\"", "\"DE\""));
    assert_eq!((a[43].as_str(), a[44].as_str(), a[46].as_str(), a[48].as_str()), ("\"DE\"", "\"DE89370400440532013000\"", "\"COBADEFFXXX\"", "1"));
    let b = fields(lines[3]);
    assert_eq!((b[1].as_str(), b[6].as_str()), ("\"Müller; \"\"Bauteile\"\" GmbH\"", "2"));
    assert_eq!((b[8].as_str(), b[9].as_str()), ("\"DE\"", "\"123456789\""));
    assert_eq!((b[14].as_str(), b[44].as_str()), ("", ""), "no address, no bank");
}

#[test]
fn fiscal_years() {
    assert_eq!(check_period(date("2005-01-01"), date("2005-12-31"), 1).unwrap(), date("2005-01-01"));
    let e = check_period(date("2005-12-01"), date("2006-01-31"), 1).unwrap_err().to_string();
    assert!(e.contains("Wirtschaftsjahr"), "{e}");
    assert!(check_period(date("2005-03-01"), date("2005-02-01"), 1).unwrap_err().to_string().contains("nach bis"));
    // fiscal year from 1 July
    assert_eq!(check_period(date("2005-12-01"), date("2006-01-31"), 7).unwrap(), date("2005-07-01"));
    assert!(check_period(date("2005-06-01"), date("2005-07-31"), 7).is_err());
    assert_eq!(fiscal_year_end(date("2005-07-01")), date("2006-06-30"));
    assert_eq!(period_or_default(Some(date("2005-08-03")), None, 7), (date("2005-08-03"), date("2006-06-30")));
}

#[test]
fn settings_ranges_and_belegfeld() {
    let mut s = Settings::default();
    assert_eq!(s.missing().len(), 2);
    apply(&mut s, &json!({"beraternummer": "29098", "mandantennummer": 55003})).unwrap();
    assert!(s.missing().is_empty());
    for (bad, what) in [
        (json!({"beraternummer": 1000}), "Beraternummer"),
        (json!({"beraternummer": 10_000_000}), "Beraternummer"),
        (json!({"mandantennummer": 0}), "Mandantennummer"),
        (json!({"mandantennummer": 100_000}), "Mandantennummer"),
        (json!({"sachkontenlaenge": 3}), "Sachkontenlänge"),
        (json!({"sachkontenlaenge": 9}), "Sachkontenlänge"),
        (json!({"wj_beginn_monat": 13}), "Wirtschaftsjahr"),
        (json!({"beraternummer": "12a"}), "keine ganze Zahl"),
    ] {
        let e = apply(&mut s.clone(), &bad).unwrap_err().to_string();
        assert!(e.contains(what), "{bad}: {e}");
    }
    apply(&mut s, &json!({"beraternummer": null})).unwrap();
    assert_eq!(s.beraternummer, None);
    assert_eq!(belegfeld("RE2005-0001"), ("RE2005-0001".to_string(), false));
    assert_eq!(belegfeld("A_B ä"), ("A-B--".to_string(), true));
    assert_eq!(belegfeld(&"X".repeat(40)).0.len(), BELEGFELD_MAX);
}

/// Counts of the shared database.
async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

/// Locks every month up to `last` (gap-free from the next one).
async fn lock_through(db: &Db, last: &str) {
    let a = actor();
    if periods::status(db).await.unwrap().art.is_none() {
        crate::domain::sales_company::set_period_lock(db, &a, "manuell", None).await.unwrap();
    }
    loop {
        let st = periods::status(db).await.unwrap();
        let Some(n) = st.naechste else { break };
        if n.as_str() > last {
            break;
        }
        periods::lock(db, &a, &n).await.unwrap();
    }
}

fn map(v: J) -> Map<String, J> {
    v.as_object().unwrap().clone()
}

/// Everything on one database (`p`: address ids, new there).
pub(crate) async fn suite(db: &Db, p: i64) {
    let a = actor();
    // a company version valid in 2005 (the other suites start in 2000 or 2020)
    if count(db, "SELECT COUNT(*) FROM elager_firma WHERE Gueltig_Ab <= '2005-01-01'").await == 0 {
        db.execute_raw(
            "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
             ('2004-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'rechnung@example.org', '123/456/78901', 1, 14)",
        )
        .await
        .unwrap();
    }
    let (cust, sup, bad) = (p, p + 1, p + 2);
    let kundnr = 10000 + p;
    db.execute_raw(&format!(
        "INSERT INTO adr (ID, Bezeichnung, Firma, Strasse, PLZ, Ort, Land, UsSTID, KundNr, Kunde) VALUES \
         ({cust}, 'Erika Musterfrau', NULL, 'Hauptstraße 5', '54321', 'Beispielheim', 'Deutschland', NULL, '{kundnr}', 1), \
         ({sup}, 'Müller Bauteile', 'Müller; \"Bauteile\" GmbH', 'Weg 3', '11111', 'Musterstadt', 'DE', 'DE123456789', NULL, 0), \
         ({bad}, 'Kunde ohne Nummer', NULL, 'Weg 4', '11111', 'Musterstadt', 'DE', NULL, 'K-7', 1)"
    ))
    .await
    .unwrap();
    db.execute_raw(&format!(
        "INSERT INTO elager_bankkonto (Adr_ID, Bezeichnung, Bank, Kontoinhaber, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ({cust}, 'Giro', 'Beispielbank', 'Erika Musterfrau', 'DE89370400440532013000', 'COBADEFFXXX', 0, 1, 1, 1)"
    ))
    .await
    .unwrap();

    // without consultant and client number: preview says so, the files are refused
    db.execute_raw("DELETE FROM elager_datev").await.unwrap();
    let s = summary(db, &a, Some(date("2005-01-01")), Some(date("2005-12-31"))).await.unwrap();
    assert!(!s.exportierbar && s.fehler.iter().any(|f| f.contains("Beraternummer fehlt")) && s.fehler.iter().any(|f| f.contains("Mandantennummer fehlt")), "{:?}", s.fehler);
    let e = batch(db, &a, Some(date("2005-01-01")), Some(date("2005-12-31"))).await.unwrap_err().to_string();
    assert!(e.contains("Beraternummer fehlt"), "{e}");
    assert!(master_data(db, &a, Some(date("2005-01-01")), Some(date("2005-12-31"))).await.is_err());
    let st = save_settings(db, &a, &json!({"beraternummer": 29098, "mandantennummer": 55003})).await.unwrap();
    assert_eq!((st.sachkontenlaenge, st.wj_beginn_monat), (4, 1));
    // saved again: still one row
    save_settings(db, &a, &json!({"mandantennummer": "55003"})).await.unwrap();
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_datev").await, 1);
    assert_eq!(settings(db).await.unwrap().beraternummer, Some(29098));
    assert!(save_settings(db, &a, &json!({"beraternummer": 5})).await.is_err());

    // the bookings of 2005
    let text = "Einlage; \"Kasse\" äöü €";
    post_manual(db, &a, &ManualInput { vorlage: Some("privateinlage".into()), belegdatum: Some(date("2005-01-15")), betrag: Some(d("500.00")), text: Some(text.into()), ..Default::default() }).await.unwrap();
    let doc = inc::create(db, &a, &map(json!({ "adr_id": sup, "fremd_belegnr": format!("DATEV-{p}"), "belegdatum": "2005-02-10", "brutto": "119.00", "buchungsfall": "wareneingang" })), None, false)
        .await
        .unwrap();
    inc::release(db, &a, doc.id).await.unwrap();
    inc::record_payment(db, &a, doc.id, &inc::PaymentInput { am: Some(date("2005-03-05")), ..Default::default() }).await.unwrap();
    let kred = inc::creditor_of(db, sup).await.unwrap().expect("creditor number");
    let wrong = post_manual(
        db,
        &a,
        &ManualInput { soll: Some("4970".into()), haben: Some("1200".into()), belegdatum: Some(date("2005-04-10")), betrag: Some(d("3.50")), text: Some("Kontoführung".into()), ..Default::default() },
    )
    .await
    .unwrap();
    cancel_manual(db, &a, wrong.id, Some(date("2005-04-11")), Some("doppelt")).await.unwrap();
    // an invoice booking of 2005 (invoices are issued today, so written directly)
    let ins = |nr: &str, datum: &str, adr: i64| {
        format!(
            "INSERT INTO elager_buchung (Buchungsnr, Belegdatum, Erfasst_Am, Erfasst_Von, Soll_Konto, Haben_Konto, Kontenrahmen, Betrag, Waehrung, Buchungsfall, Belegart, Belegnr, Rechnung_ID, Adr_ID, Text, Periode) \
             VALUES ('{nr}', '{datum}', '{datum} 10:00:00', 'test', '1400', '8195', 'SKR03', 250.00, 'EUR', 'erloese_kleinunternehmer', 'Rechnung', 'RE{nr}', {}, {adr}, 'Rechnung Reparatur', '{}')",
            900_000 + adr,
            &datum[..7]
        )
    };
    db.execute_raw(&ins(&format!("DT{p}-1"), "2005-05-02", cust)).await.unwrap();
    lock_through(db, "2005-02").await;

    // preview
    let s = summary(db, &a, Some(date("2005-01-01")), Some(date("2005-12-31"))).await.unwrap();
    assert!(s.exportierbar, "{:?}", s.fehler);
    assert_eq!((s.buchungen, s.festgeschrieben, s.debitoren, s.kreditoren), (6, 2, 1, 1));
    assert_eq!((s.summe_soll, s.summe_haben), (d("500.00") + d("119.00") * d("2") + d("7.00") + d("250.00"), s.summe_soll));
    assert_eq!(s.offene_monate, vec!["2005-03", "2005-04", "2005-05"]);
    assert!(s.warnungen.iter().any(|w| w.contains("Nicht festgeschriebene Monate")), "{:?}", s.warnungen);
    assert_eq!(s.datei_buchungsstapel, "EXTF_Buchungsstapel_20050101_20051231.csv");
    assert_eq!(s.kontenrahmen.as_deref(), Some("SKR03"));
    let mcp = serde_json::to_string(&s).unwrap();
    assert!(!mcp.contains("DE8937") && !mcp.contains("Hauptstraße"), "no person data in the summary");

    // the batch
    let f = batch(db, &a, Some(date("2005-01-01")), Some(date("2005-12-31"))).await.unwrap();
    assert_eq!(f.name, "EXTF_Buchungsstapel_20050101_20051231.csv");
    assert!(std::str::from_utf8(&f.bytes).is_err(), "Windows-1252, not UTF-8");
    let text_all = decode(&f.bytes);
    let lines: Vec<&str> = text_all.split("\r\n").filter(|l| !l.is_empty()).collect();
    assert_eq!(lines.len(), 8);
    let h = fields(lines[0]);
    assert_eq!((h[10].as_str(), h[11].as_str(), h[12].as_str(), h[13].as_str(), h[14].as_str(), h[15].as_str(), h[20].as_str()), ("29098", "55003", "20050101", "4", "20050101", "20051231", "0"));
    let rows: Vec<Vec<String>> = lines[2..].iter().map(|l| fields(l)).collect();
    assert!(rows.iter().all(|r| r.len() == 125));
    let k = kred.to_string();
    let key = |r: &Vec<String>| (r[0].clone(), r[6].clone(), r[7].clone(), r[9].clone(), r[113].clone());
    assert_eq!(key(&rows[0]), ("500,00".into(), "1200".into(), "1890".into(), "1501".into(), "1".into()));
    assert_eq!(rows[0][13], "\"Einlage; \"\"Kasse\"\" äöü €\"");
    assert_eq!(key(&rows[1]), ("119,00".into(), "3200".into(), k.clone(), "1002".into(), "1".into()), "creditor instead of 1600");
    assert_eq!(key(&rows[2]), ("119,00".into(), k, "1200".into(), "0503".into(), "0".into()));
    assert_eq!(key(&rows[3]), ("3,50".into(), "4970".into(), "1200".into(), "1004".into(), "0".into()));
    assert_eq!(key(&rows[4]), ("3,50".into(), "1200".into(), "4970".into(), "1104".into(), "0".into()), "the reversal: accounts swapped");
    assert_eq!(key(&rows[5]), ("250,00".into(), kundnr.to_string(), "8195".into(), "0205".into(), "0".into()), "debtor instead of 1400");
    assert_eq!(rows[5][10], format!("\"REDT{p}-1\""));

    // master data: only the two personal accounts booked
    let m = master_data(db, &a, Some(date("2005-01-01")), Some(date("2005-12-31"))).await.unwrap();
    assert_eq!(m.name, "EXTF_Stammdaten_Debitoren_Kreditoren_20050101_20051231.csv");
    let mt = decode(&m.bytes);
    let ml: Vec<Vec<String>> = mt.split("\r\n").filter(|l| !l.is_empty()).skip(2).map(fields).collect();
    assert_eq!(ml.len(), 2);
    assert_eq!((ml[0][0].clone(), ml[0][5].clone(), ml[0][44].clone()), (kundnr.to_string(), "\"Erika Musterfrau\"".into(), "\"DE89370400440532013000\"".into()));
    assert_eq!((ml[0][19].as_str(), ml[1][0].clone()), ("\"DE\"", kred.to_string()));
    assert_eq!((ml[1][1].as_str(), ml[1][9].as_str(), ml[1][44].as_str()), ("\"Müller; \"\"Bauteile\"\" GmbH\"", "\"123456789\"", ""));

    // S2 of the review of #193: the mapping of the receivables changes after
    // bookings exist – the booking on the former collective account still
    // goes out on the debtor, with a warning
    crate::domain::sales_company::set_account(db, &a, "SKR03", "forderungen", Some("1410"), None).await.unwrap();
    let s = summary(db, &a, Some(date("2005-01-01")), Some(date("2005-12-31"))).await.unwrap();
    assert!(s.exportierbar, "{:?}", s.fehler);
    assert!(s.warnungen.iter().any(|w| w.contains("wurde geändert") && w.contains("1400") && w.contains("1410")), "{:?}", s.warnungen);
    let f = batch(db, &a, Some(date("2005-01-01")), Some(date("2005-12-31"))).await.unwrap();
    let last = decode(&f.bytes).split("\r\n").filter(|l| !l.is_empty()).last().map(fields).unwrap();
    assert_eq!(last[6], kundnr.to_string(), "still the debtor");
    crate::domain::sales_company::set_account(db, &a, "SKR03", "forderungen", Some("1400"), None).await.unwrap();

    // a period over the fiscal year is refused; with the fiscal year from July it is one
    assert!(summary(db, &a, Some(date("2005-12-01")), Some(date("2006-01-31"))).await.unwrap_err().to_string().contains("Wirtschaftsjahr"));
    save_settings(db, &a, &json!({"wj_beginn_monat": 7})).await.unwrap();
    let s = summary(db, &a, Some(date("2005-07-01")), Some(date("2006-06-30"))).await.unwrap();
    assert_eq!(s.wj_beginn, date("2005-07-01"));
    let f = batch(db, &a, Some(date("2005-07-01")), Some(date("2006-06-30"))).await.unwrap();
    assert!(decode(&f.bytes).starts_with("\"EXTF\";700;21;\"Buchungsstapel\";13;"));
    assert_eq!(fields(decode(&f.bytes).lines().next().unwrap())[12], "20050701");
    save_settings(db, &a, &json!({"wj_beginn_monat": 1})).await.unwrap();

    // a customer number that is no debtor number: refused, the address named
    db.execute_raw(&ins(&format!("DT{p}-2"), "2007-03-02", bad)).await.unwrap();
    let s = summary(db, &a, Some(date("2007-01-01")), Some(date("2007-12-31"))).await.unwrap();
    assert!(!s.exportierbar && s.fehler.iter().any(|f| f.contains("Kunde ohne Nummer") && f.contains("K-7")), "{:?}", s.fehler);
    assert!(batch(db, &a, Some(date("2007-01-01")), Some(date("2007-12-31"))).await.unwrap_err().to_string().contains("K-7"));
    // another account length: the accounts no longer fit
    save_settings(db, &a, &json!({"sachkontenlaenge": 5})).await.unwrap();
    let s = summary(db, &a, Some(date("2005-01-01")), Some(date("2005-12-31"))).await.unwrap();
    assert!(s.fehler.iter().any(|f| f.contains("Sachkontenlänge 5")), "{:?}", s.fehler);
    save_settings(db, &a, &json!({"sachkontenlaenge": 4})).await.unwrap();
}

/// The DDL of v40 runs twice without harm and keeps the settings (also on
/// PostgreSQL and MariaDB through the server suite).
async fn ddl_twice(db: &Db) {
    let probe = match db.backend {
        crate::db::Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    let before = settings(db).await.unwrap();
    for _ in 0..2 {
        assert!(db.locked_unless(&[], probe, &crate::db::ddl_datev::statements(db.backend)).await.unwrap());
    }
    db.reload_schema().await.unwrap();
    assert_eq!(settings(db).await.unwrap(), before);
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_datev").await, 1);
}

pub(crate) async fn server_suite(db: &Db) {
    // the refund suite (#192) ran before on this database
    no_money_as_collective(db).await;
    suite(db, 360).await;
    ddl_twice(db).await;
}

/// No bank, cash, PayPal, revenue or expense account and nothing mapped to
/// another booking case counts as a collective account, whatever the journal holds.
async fn no_money_as_collective(db: &Db) {
    let mut tx = db.begin_read().await.unwrap();
    let info = ChartInfo::load(&mut tx).await.unwrap();
    let charts: BTreeSet<String> = ["SKR03".to_string(), "SKR04".to_string()].into();
    let m = collective_accounts(&mut tx, &info, &charts).await.unwrap();
    for ((chart, debtor), set) in &m {
        let own = if *debtor { journal::RECEIVABLES } else { ledger::PAYABLES };
        for k in set {
            assert!(!info.money(chart).contains(k), "{chart} {k}: Geldkonto als Sammelkonto");
            assert!(info.cases_of(chart, k).iter().all(|c| c == own), "{chart} {k}: {:?}", info.cases_of(chart, k));
            assert!(!matches!(info.typ(chart, k), Some(t) if t == ledger::INCOME || t == ledger::EXPENSE), "{chart} {k}");
        }
    }
}

#[tokio::test]
async fn datev_on_sqlite() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    // as in the server suite: refunds, credit notes and over-payments (#192) are in the
    // same journal first – none of their accounts may count as a collective account
    Box::pin(crate::domain::journal::refund_tests::suite(&db, &store, 380)).await;
    no_money_as_collective(&db).await;
    suite(&db, 360).await;
    ddl_twice(&db).await;
}

/// S1 of the review of #193: a debtor that is also a creditor, and a customer
/// number that differs from the one on the address's invoices, are warned about.
#[tokio::test]
async fn debtor_warnings() {
    use crate::domain::invoice::{create_draft, issue, LineInput, NewDraft};
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    let a = actor();
    save_settings(&db, &a, &json!({"beraternummer": 1001, "mandantennummer": 1})).await.unwrap();
    let line = LineInput {
        anlage_id: None,
        bezeichnung: "Reparatur".into(),
        beschreibung: None,
        menge: d("1"),
        einheit: None,
        einzelpreis: d("80.00"),
        ust_kategorie: None,
        ust_stufe: None,
        bauteilvariante_id: None,
        projektpos_id: None,
    };
    let inv = create_draft(&db, &a, &NewDraft { adr_id: Some(1), positionen: Some(vec![line]), ..Default::default() }).await.unwrap();
    issue(&db, &store, &a, inv).await.unwrap();
    let s = summary(&db, &a, None, None).await.unwrap();
    assert!(s.exportierbar && s.debitoren == 1, "{:?}", s.fehler);
    assert!(!s.warnungen.iter().any(|w| w.contains("Kreditor") || w.contains("weicht")), "{:?}", s.warnungen);
    // the address gets a creditor number and another customer number
    inc::ensure_creditor(&db, &a, 1).await.unwrap();
    db.execute_raw("UPDATE adr SET KundNr = '10002' WHERE ID = 1").await.unwrap();
    let s = summary(&db, &a, None, None).await.unwrap();
    assert!(s.exportierbar, "{:?}", s.fehler);
    assert!(s.warnungen.iter().any(|w| w.contains("zugleich Kreditor")), "{:?}", s.warnungen);
    assert!(s.warnungen.iter().any(|w| w.contains("10002") && w.contains("weicht") && w.contains("10001")), "{:?}", s.warnungen);
}

/// Upgrade v38 → v40 on SQLite: the settings table comes, a second run changes nothing.
#[tokio::test]
async fn upgrade_adds_the_settings_table() {
    use crate::db::ddl;
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    db.execute_raw("DROP TABLE elager_datev").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 38 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(!available(&*db.schema().await));
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(38));
    assert!(available(&*db.schema().await));
    save_settings(&db, &actor(), &json!({"beraternummer": 1001, "mandantennummer": 1})).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 38 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(settings(&db).await.unwrap().beraternummer, Some(1001), "kept");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_datev").await, 1);
}

/// v39 → v40: a database at v39 (with `elager_eingangsbeleg.Bezug_ID` and a reference in use)
/// gets `elager_datev`; the reference stays untouched. Idempotent.
#[tokio::test]
async fn upgrade_from_v39_keeps_the_reference() {
    use crate::db::ddl;
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    db.execute_raw("INSERT INTO elager_eingangsbeleg (Belegnr, Eingang_Am) VALUES ('EB-1', '2026-01-02')").await.unwrap();
    let first = count(&db, "SELECT MAX(ID) FROM elager_eingangsbeleg").await;
    db.execute_raw(&format!(
        "INSERT INTO elager_eingangsbeleg (Belegnr, Eingang_Am, Bezug_ID) VALUES ('EB-2', '2026-01-03', {first})"
    ))
    .await
    .unwrap();
    let reference = "SELECT Bezug_ID FROM elager_eingangsbeleg WHERE Belegnr = 'EB-2'";
    // the state of v39: no DATEV table yet
    db.execute_raw("DROP TABLE elager_datev").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 39 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(!available(&*db.schema().await));
    assert!(inc::has_reference(&*db.schema().await));
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(39));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert!(available(&*db.schema().await));
    assert!(inc::has_reference(&*db.schema().await), "Bezug_ID stays");
    assert_eq!(count(&db, reference).await, first, "the reference stays");
    // again: nothing changes
    db.execute_raw("UPDATE elager_meta SET val = 39 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert!(available(&*db.schema().await));
    assert_eq!(count(&db, reference).await, first);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_datev").await, 0);
}
