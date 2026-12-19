// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Company data (Einstellungen → Betrieb) and exact decimals (`db::decimal`)
//! on SQLite and – with `ELAGER_TEST_SALES_PG_URL` / `ELAGER_TEST_SALES_MYSQL_URL`
//! (disposable databases, the sales tables are dropped and recreated) – on
//! PostgreSQL and MariaDB/MySQL. Runs in the CI job of the sales tables
//! (filter `domain::sales`).

use super::*;
use crate::db::{ddl, ddl_sales, ConnectOptions};
use serde_json::json;
use std::str::FromStr;

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn day(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

#[test]
fn iban() {
    assert_eq!(normalize_iban("de89 3704 0044 0532 0130 00").unwrap(), "DE89370400440532013000");
    assert_eq!(normalize_iban("AT611904300234573201").unwrap(), "AT611904300234573201");
    assert_eq!(normalize_iban("GB82 WEST 1234 5698 7654 32").unwrap(), "GB82WEST12345698765432");
    let e = normalize_iban("DE89370400440532013001").unwrap_err().to_string();
    assert!(e.contains("Prüfziffer falsch"), "{e}");
    let e = normalize_iban("DE8937040044053201300").unwrap_err().to_string();
    assert!(e.contains("22 Stellen"), "{e}");
    assert!(normalize_iban("1234567890123456").is_err());
    assert!(normalize_iban("DE89-3704").is_err());
}

#[test]
fn bic() {
    assert_eq!(normalize_bic("cobadeffxxx").unwrap(), "COBADEFFXXX");
    assert_eq!(normalize_bic("GENODEF1M04").unwrap(), "GENODEF1M04");
    assert_eq!(normalize_bic("DEUTDEFF").unwrap(), "DEUTDEFF");
    assert!(normalize_bic("DEUTDEF").is_err());
    assert!(normalize_bic("1EUTDEFF").is_err());
    assert!(normalize_bic("DEUTDEFF50").is_err());
}

#[test]
fn vat_id_and_tax_number() {
    assert_eq!(normalize_vat_id("de 365 346 233").unwrap(), "DE365346233");
    assert!(normalize_vat_id("DE123456789").is_err(), "check digit");
    assert!(normalize_vat_id("DE12345678").is_err());
    assert!(normalize_vat_id("DE12345678X").is_err());
    assert_eq!(normalize_vat_id("ATU13585627").unwrap(), "ATU13585627");
    assert_eq!(normalize_vat_id("FR40303265045").unwrap(), "FR40303265045");
    assert_eq!(normalize_vat_id("EL123456789").unwrap(), "EL123456789");
    assert!(normalize_vat_id("US123456789").is_err());
    assert!(normalize_vat_id("GR123456789").is_err(), "Greece is EL");
    assert_eq!(check_tax_number(" 12/345/67890 ").unwrap(), "12/345/67890");
    assert_eq!(check_tax_number("2893081508152").unwrap(), "2893081508152");
    assert!(check_tax_number("12/345").is_err());
    assert!(check_tax_number("12/345/6789A").is_err());
}

#[test]
fn validation_and_invoice_fields() {
    let mut c = Company { gueltig_ab: Some(day("2026-01-01")), name: Some("Muster Elektronik".into()), ..Default::default() };
    assert!(apply(&mut c, &json!({"iban": "DE89370400440532013000"})).unwrap_err().to_string().contains("Bankkonten"));
    apply(&mut c, &json!({"strasse": "Hauptstr. 1", "plz": "1234", "ustidnr": "DE12", "email": "kein", "aufschlag": "1000", "stundensatz": -5, "kontenrahmen": "SKR 03!"})).unwrap();
    let e = validate(&mut c).unwrap_err().to_string();
    for part in ["PLZ 1234", "USt-IdNr.", "E-Mail", "Aufschlag", "Stundensatz", "Kontenrahmen"] {
        assert!(e.contains(part), "{part} in {e}");
    }
    let mut c = Company { gueltig_ab: Some(day("2026-01-01")), name: Some("Muster Elektronik".into()), ..Default::default() };
    apply(&mut c, &json!({"strasse": "Hauptstr. 1", "plz": "12345", "ort": "Berlin", "stundensatz": "65,5", "aufschlag": 20, "kleinunternehmer": true})).unwrap();
    validate(&mut c).unwrap();
    assert_eq!(c.land.as_deref(), Some("DE"));
    assert_eq!(c.kontenrahmen.as_deref(), Some("SKR03"), "default chart");
    assert_eq!(c.missing_for_invoice(), vec!["Steuernummer oder USt-IdNr.".to_string()]);
    assert!(c.check_for_invoice().is_err());
    apply(&mut c, &json!({"steuernummer": "12/345/67890"})).unwrap();
    validate(&mut c).unwrap();
    assert!(c.check_for_invoice().is_ok());
    let v = serde_json::to_value(&c).unwrap();
    assert_eq!(v["stundensatz"], "65.50");
    assert_eq!(v["aufschlag"], "20.00");
    assert_eq!(v["kleinunternehmer"], true);
    // unknown keys and wrong types are refused, null clears
    assert!(apply(&mut c, &json!({"foo": 1})).is_err());
    assert!(apply(&mut c, &json!({"kleinunternehmer": "ja"})).is_err());
    apply(&mut c, &json!({"zusatz": null, "stundensatz": ""})).unwrap();
    assert_eq!(c.stundensatz, None);
}

#[test]
fn logo_types() {
    assert_eq!(logo_type(b"\x89PNG\r\n\x1a\n....").unwrap(), "PNG");
    assert_eq!(logo_type(&[0xFF, 0xD8, 0xFF, 0xE0]).unwrap(), "JPG");
    assert_eq!(logo_type(b"<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"1\" height=\"1\"/></svg>").unwrap(), "SVG");
    assert_eq!(logo_type(b"<svg xmlns=\"http://www.w3.org/2000/svg\" font-family=\"x\"></svg>").unwrap(), "SVG");
    for bad in [
        &b"<svg><script>alert(1)</script></svg>"[..],
        b"<svg onload=\"alert(1)\"></svg>",
        b"<svg>\n<rect\nonclick = 'x'/></svg>",
        b"<svg><a href=\"javascript:alert(1)\"/></svg>",
        b"<svg><image href=\"https://example.org/x.png\"/></svg>",
        b"<svg><foreignObject/></svg>",
        b"GIF89a",
        b"%PDF-1.4",
    ] {
        assert!(logo_type(bad).is_err(), "{}", String::from_utf8_lossy(bad));
    }
}

/// Exact decimals through crud (f64 bind) and through `decimal::param`, read
/// back with `decimal::select`.
async fn decimals(db: &Db) {
    let b = db.backend;
    let money = ["0.01", "0.1", "0.3", "19.99", "-0.05", "1234567890123.45", "9999999999999.99"];
    let pct = ["0.01", "7", "19", "16.5", "999.99"];
    let qty = ["0.0001", "1.5", "0.3333", "12345678901.2345", "99999999999.9999"];
    let mut tx = db.begin("t").await.unwrap();
    for (i, m) in money.iter().enumerate() {
        let p = pct[i % pct.len()];
        // crud
        let d = crate::data! {
            "gueltig_ab" => Value::Date(day("1990-01-01") + chrono::Duration::days(i as i64)),
            "name" => "Dezimal",
            "stundensatz" => decimal::crud_value(Some(dec(m)), Scale::Money),
            "aufschlag" => decimal::crud_value(Some(dec(p)), Scale::Pct),
        };
        let id = crud::insert(&mut tx, TABLE, &d).await.unwrap();
        let sql = format!("SELECT {}, {} FROM {TABLE} WHERE ID = ?", decimal::select(b, "Stundensatz", "s"), decimal::select(b, "Aufschlag", "a"));
        let r = tx.query_one(&sql, &[Value::Int(id)]).await.unwrap().unwrap();
        assert_eq!(decimal::get(&r, "s").unwrap(), Some(dec(m)), "{b:?} crud money {m}");
        assert_eq!(decimal::get(&r, "a").unwrap(), Some(dec(p)), "{b:?} crud pct {p}");
        // own SQL with the placeholder
        tx.execute(
            &format!("UPDATE {TABLE} SET Stundensatz = {}, Aufschlag = {} WHERE ID = ?", decimal::param(Scale::Money), decimal::param(Scale::Pct)),
            &[decimal::value(Some(dec(m))), decimal::value(Some(dec(p))), Value::Int(id)],
        )
        .await
        .unwrap();
        let r = tx.query_one(&sql, &[Value::Int(id)]).await.unwrap().unwrap();
        assert_eq!(decimal::get(&r, "s").unwrap(), Some(dec(m)), "{b:?} param money {m}");
        assert_eq!(decimal::get(&r, "a").unwrap(), Some(dec(p)), "{b:?} param pct {p}");
        // the generic decoder (f64) through decimal::parse gives the same
        let raw = tx.query_one(&format!("SELECT Stundensatz FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)]).await.unwrap().unwrap();
        assert_eq!(decimal::get(&raw, "stundensatz").unwrap(), Some(dec(m)), "{b:?} decoder money {m}");
    }
    // NULL through both ways
    tx.execute(&format!("UPDATE {TABLE} SET Stundensatz = {} WHERE Name = 'Dezimal'", decimal::param(Scale::Money)), &[decimal::value(None)]).await.unwrap();
    let n = tx.scalar(&format!("SELECT COUNT(*) FROM {TABLE} WHERE Name = 'Dezimal' AND Stundensatz IS NULL"), &[]).await.unwrap().as_i64().unwrap();
    assert_eq!(n as usize, money.len());
    // quantities and unit prices: DECIMAL(15,4) in a draft invoice line
    tx.execute("INSERT INTO elager_rechnung (Kunde_Name) VALUES ('Dezimal')", &[]).await.unwrap();
    let re = tx.scalar("SELECT MAX(ID) FROM elager_rechnung", &[]).await.unwrap().as_i64().unwrap();
    for (i, q) in qty.iter().enumerate() {
        let d = crate::data! {
            "rechnung_id" => re, "nr" => i as i64 + 1, "bezeichnung" => "X",
            "menge" => decimal::crud_value(Some(dec(q)), Scale::Qty),
            "einzelpreis" => Value::Int(0), "ust_satz" => Value::Int(0), "netto" => Value::Int(0),
        };
        let id = crud::insert(&mut tx, "elager_rechnungpos", &d).await.unwrap();
        tx.execute(&format!("UPDATE elager_rechnungpos SET Einzelpreis = {} WHERE ID = ?", decimal::param(Scale::Qty)), &[decimal::value(Some(dec(q))), Value::Int(id)])
            .await
            .unwrap();
        let sql = format!("SELECT {}, {} FROM elager_rechnungpos WHERE ID = ?", decimal::select(b, "Menge", "m"), decimal::select(b, "Einzelpreis", "e"));
        let r = tx.query_one(&sql, &[Value::Int(id)]).await.unwrap().unwrap();
        assert_eq!(decimal::get(&r, "m").unwrap(), Some(dec(q)), "{b:?} crud qty {q}");
        assert_eq!(decimal::get(&r, "e").unwrap(), Some(dec(q)), "{b:?} param qty {q}");
    }
    // a value with more places is rounded commercially by the database too
    tx.execute(&format!("UPDATE {TABLE} SET Stundensatz = {} WHERE Name = 'Dezimal'", decimal::param(Scale::Money)), &[decimal::value(Some(dec("2.345")))]).await.unwrap();
    let r = tx
        .query_one(&format!("SELECT {} FROM {TABLE} WHERE Name = 'Dezimal' ORDER BY ID LIMIT 1", decimal::select(b, "Stundensatz", "s")), &[])
        .await
        .unwrap()
        .unwrap();
    let got = decimal::get(&r, "s").unwrap().unwrap();
    // SQLite keeps the REAL as given (no scale): round on reading
    assert_eq!(decimal::round(got, Scale::Money), dec("2.35"), "{b:?}");
    // leave nothing behind for the versions below
    tx.execute("DELETE FROM elager_rechnungpos WHERE Bezeichnung = 'X'", &[]).await.unwrap();
    tx.execute("DELETE FROM elager_rechnung WHERE Kunde_Name = 'Dezimal'", &[]).await.unwrap();
    tx.execute(&format!("DELETE FROM {TABLE} WHERE Name = 'Dezimal'"), &[]).await.unwrap();
    tx.commit().await.unwrap();
}

/// The account of `case` in a built-in chart (from the CSV, never a literal).
fn skr(chart: &str, case: &str) -> String {
    builtin_accounts().into_iter().find(|r| r.kontenrahmen == chart && r.buchungsfall == case).and_then(|r| r.konto).unwrap()
}

#[test]
fn builtin_charts() {
    let rows = builtin_accounts();
    for chart in ["SKR03", "SKR04"] {
        let n = rows.iter().filter(|r| r.kontenrahmen == chart).count();
        assert_eq!(n, booking_cases().len(), "{chart}: every booking case once");
    }
    for case in ["erloese_kleinunternehmer", "erloese_19", "erloese_7", "erloese_igl", "erloese_rc_inland", "erloese_rc_eu", "erloese_ausfuhr", "forderungen", "bank", "kasse", "skonto_19", "skonto_7", "skonto_kleinunternehmer", "nebenkosten_geldverkehr"] {
        assert!(booking_cases().iter().any(|c| c.0 == case), "{case}");
    }
    // the two charts differ in every revenue account
    assert_ne!(skr("SKR03", "erloese_19"), skr("SKR04", "erloese_19"));
}

#[test]
fn csv_parsing() {
    let rows = parse_accounts_csv("\u{feff}# Kommentar\nkonto,Kontenrahmen,Buchungsfall,Bezeichnung\n12345,ikr,erloese_19,\"Umsatz, 19 %\"\n,IKR,kasse,\n").unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], AccountRow { kontenrahmen: "IKR".into(), buchungsfall: "erloese_19".into(), konto: Some("12345".into()), bezeichnung: Some("Umsatz, 19 %".into()) });
    assert_eq!(rows[1].konto, None);
    assert!(parse_accounts_csv("Kontenrahmen;Konto\nX;1234").is_err());
    let e = parse_accounts_csv("Kontenrahmen;Buchungsfall;Konto\nX;a;12\n").unwrap_err().to_string();
    assert!(e.contains("Zeile 2"), "{e}");
    assert!(parse_accounts_csv("Kontenrahmen;Buchungsfall;Konto\nX;a;1234\nX;a;5678").is_err(), "twice");
    let e = parse_accounts_csv("Kontenrahmen;Buchungsfall;Konto;Bezeichnung\nIKR;bank;2800;Kreditinstitut M\u{fffd}nchen\n").unwrap_err().to_string();
    assert!(e.contains("Zeile 2") && e.contains("UTF-8"), "{e}");
}

#[test]
fn iban_masking() {
    assert_eq!(mask_iban("DE89370400440532013000"), "DE…3000");
    assert_eq!(mask_iban("DE89 3704"), "DE…3704");
    assert_eq!(mask_iban("DE1"), "…");
}

/// Seeded charts, editing and importing the mapping.
async fn charts_and_accounts(db: &Db) {
    let a = Actor::new("tester");
    assert_eq!(charts(db).await.unwrap(), vec!["SKR03".to_string(), "SKR04".to_string()]);
    let all = accounts(db, None).await.unwrap();
    assert_eq!(all.len(), builtin_accounts().len());
    let k = accounts(db, Some("skr03")).await.unwrap();
    assert_eq!(k[0].buchungsfall, booking_cases()[0].0, "in the order of the booking cases");
    assert_eq!(k.iter().find(|x| x.buchungsfall == "bank").unwrap().konto.as_deref(), Some(skr("SKR03", "bank").as_str()));
    // the seed runs once: a change survives running the DDL again
    let changed = set_account(db, &a, "SKR03", "bank", Some("1210"), None).await.unwrap();
    assert_eq!(changed.konto.as_deref(), Some("1210"));
    assert!(changed.bezeichnung.is_some(), "designation kept");
    assert!(set_account(db, &a, "SKR03", "bank", Some("12"), None).await.is_err());
    assert!(set_account(db, &a, "SKR03", "Bank Konto", Some("1210"), None).await.is_err());
    let probe = match db.backend {
        Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    assert!(db.locked_unless(&[], probe, &ddl_sales::statements(db.backend)).await.unwrap());
    assert_eq!(accounts(db, Some("SKR03")).await.unwrap().iter().find(|x| x.buchungsfall == "bank").unwrap().konto.as_deref(), Some("1210"));
    assert_eq!(accounts(db, None).await.unwrap().len(), builtin_accounts().len(), "nothing seeded twice");
    // a deleted chart is not seeded again
    for x in accounts(db, Some("SKR04")).await.unwrap() {
        delete_account(db, &a, x.id).await.unwrap();
    }
    assert!(db.locked_unless(&[], probe, &ddl_sales::statements(db.backend)).await.unwrap());
    assert_eq!(charts(db).await.unwrap(), vec!["SKR03".to_string()]);
    // importing the built-in file brings it back; a second import changes nothing
    let skr04 = CHART_FILES.iter().find(|f| f.0 == "skr04.csv").unwrap().1;
    let r = import_accounts(db, &a, skr04, false, false).await.unwrap();
    assert_eq!(r.angelegt.len(), booking_cases().len());
    let r = import_accounts(db, &a, skr04, false, false).await.unwrap();
    assert_eq!((r.angelegt.len(), r.unveraendert), (0, booking_cases().len()));
    // a new chart by import; differing rows are conflicts unless overwrite
    let ikr = "Kontenrahmen;Buchungsfall;Konto;Bezeichnung\nIKR;erloese_19;5000;Umsatzerlöse\nSKR03;bank;1200;Bank\n";
    let r = import_accounts(db, &a, ikr, false, false).await.unwrap();
    assert_eq!(r.angelegt.len(), 1);
    assert_eq!(r.konflikte.len(), 1);
    assert_eq!(r.konflikte[0].konto_alt.as_deref(), Some("1210"));
    assert_eq!(accounts(db, Some("SKR03")).await.unwrap().iter().find(|x| x.buchungsfall == "bank").unwrap().konto.as_deref(), Some("1210"), "not overwritten");
    let r = import_accounts(db, &a, ikr, true, true).await.unwrap();
    assert_eq!((r.ueberschrieben.len(), r.dry_run), (1, true));
    assert_eq!(accounts(db, Some("SKR03")).await.unwrap().iter().find(|x| x.buchungsfall == "bank").unwrap().konto.as_deref(), Some("1210"), "dry run");
    let r = import_accounts(db, &a, ikr, true, false).await.unwrap();
    assert_eq!(r.ueberschrieben.len(), 1);
    assert_eq!(accounts(db, Some("SKR03")).await.unwrap().iter().find(|x| x.buchungsfall == "bank").unwrap().konto.as_deref(), Some("1200"));
    assert_eq!(charts(db).await.unwrap(), vec!["IKR".to_string(), "SKR03".to_string(), "SKR04".to_string()]);
    assert!(import_accounts(db, &a, "Kontenrahmen;Buchungsfall;Konto\nIKR;x;12", false, false).await.is_err());
    // the IKR rows go again (no company version uses it)
    for x in accounts(db, Some("IKR")).await.unwrap() {
        delete_account(db, &a, x.id).await.unwrap();
    }
}

/// Own and customer bank accounts.
async fn bank(db: &Db, adr: i64) {
    let a = Actor::new("tester");
    let heute = today();
    let k1 = save_bank_account(db, &a, None, &json!({"bezeichnung": "Geschäftskonto", "iban": "de89 3704 0044 0532 0130 00", "bic": "cobadeffxxx", "kontoinhaber": "Muster Elektronik"})).await.unwrap();
    assert_eq!(k1.iban, "DE89370400440532013000");
    assert!(k1.standard && k1.auf_rechnung && k1.aktiv, "the first one is the default");
    assert!(save_bank_account(db, &a, None, &json!({"iban": "DE89370400440532013001"})).await.unwrap_err().to_string().contains("Prüfziffer falsch"));
    assert!(save_bank_account(db, &a, None, &json!({"iban": "DE89370400440532013000"})).await.is_err(), "twice");
    let k2 = save_bank_account(db, &a, None, &json!({"bezeichnung": "Tagesgeld", "iban": "AT611904300234573201", "auf_rechnung": false, "reihenfolge": 2})).await.unwrap();
    assert!(!k2.standard);
    let k3 = save_bank_account(db, &a, None, &json!({"bezeichnung": "Zweitbank", "iban": "GB82WEST12345698765432", "reihenfolge": 1, "gueltig_ab": "2099-01-01"})).await.unwrap();
    let ids = |v: Vec<BankAccount>| v.into_iter().map(|b| b.id.unwrap()).collect::<Vec<_>>();
    assert_eq!(ids(invoice_bank_accounts(db, heute).await.unwrap()), vec![k1.id.unwrap()]);
    assert_eq!(ids(invoice_bank_accounts(db, day("2099-06-01")).await.unwrap()), vec![k1.id.unwrap(), k3.id.unwrap()]);
    // another default
    save_bank_account(db, &a, None, &json!({"id": k3.id, "standard": true, "gueltig_ab": null})).await.unwrap();
    assert_eq!(ids(invoice_bank_accounts(db, heute).await.unwrap()), vec![k3.id.unwrap(), k1.id.unwrap()]);
    assert_eq!(bank_accounts(db, None, true).await.unwrap().iter().filter(|b| b.standard).count(), 1);
    // a second default is refused by the database too
    let e = db.execute_raw(&format!("UPDATE elager_bankkonto SET Standard = 1 WHERE ID = {}", k1.id.unwrap())).await.unwrap_err();
    assert!(format!("{e:#}").contains("Standardkonto"), "{e:#}");
    assert!(save_bank_account(db, &a, None, &json!({"id": k3.id, "aktiv": false})).await.is_err(), "the default stays active");
    save_bank_account(db, &a, None, &json!({"id": k1.id, "aktiv": false})).await.unwrap();
    assert_eq!(ids(invoice_bank_accounts(db, heute).await.unwrap()), vec![k3.id.unwrap()]);
    assert_eq!(bank_accounts(db, None, false).await.unwrap().len(), 2);
    assert_eq!(bank_accounts(db, None, true).await.unwrap().len(), 3);
    // a customer's account: never on invoices, found by IBAN
    let c = save_bank_account(db, &a, Some(adr), &json!({"iban": "DE02120300000000202051"})).await.unwrap();
    assert!(!c.standard && !c.auf_rechnung);
    assert!(save_bank_account(db, &a, Some(adr), &json!({"iban": "DE02100100100006820101", "auf_rechnung": true})).await.is_err());
    assert!(save_bank_account(db, &a, None, &json!({"id": c.id, "bezeichnung": "x"})).await.is_err(), "not the company's");
    assert!(save_bank_account(db, &a, Some(999_999), &json!({"iban": "DE02100100100006820101"})).await.is_err(), "no such address");
    assert_eq!(find_address_by_iban(db, "DE02 1203 0000 0000 2020 51").await.unwrap(), Some(adr));
    assert_eq!(find_address_by_iban(db, "DE89370400440532013000").await.unwrap(), None, "own account");
    assert!(!invoice_bank_accounts(db, heute).await.unwrap().iter().any(|b| b.adr_id.is_some()));
    assert_eq!(masked(&c)["iban"], "DE…2051");
}

/// Versions, in-place edits, the lock by issued invoices and new versions.
async fn versioning(db: &Db, logos: bool) {
    let a = Actor::new("tester");
    let heute = today();
    let morgen = heute + chrono::Duration::days(1);
    assert!(current(db).await.unwrap().is_none());
    // without id and date: a new version from today
    let s = save(db, &a, &json!({"name": "Muster Elektronik", "strasse": "Hauptstr. 1", "plz": "12345", "ort": "Berlin", "kleinunternehmer": true, "stundensatz": "65.50", "aufschlag": 20})).await.unwrap();
    assert!(s.neu);
    let v1 = s.id;
    assert_eq!(s.firma.company.gueltig_ab, Some(heute));
    assert_eq!(s.firma.company.kontenrahmen.as_deref(), Some("SKR03"));
    assert_eq!(s.firma.company.stundensatz, Some(dec("65.5")));
    assert_eq!(s.firma.fehlt, vec!["Steuernummer oder USt-IdNr.".to_string()]);
    assert!(s.firma.aktuell && !s.firma.gesperrt);
    // again without id: the current one in place
    let s = save(db, &a, &json!({"steuernummer": "12/345/67890"})).await.unwrap();
    assert!(!s.neu);
    assert_eq!(s.id, v1);
    assert!(s.firma.fehlt.is_empty());
    assert_eq!(s.firma.company.name.as_deref(), Some("Muster Elektronik"));
    // invalid data changes nothing
    assert!(save(db, &a, &json!({"id": v1, "plz": "XX"})).await.is_err());
    assert_eq!(current(db).await.unwrap().unwrap().plz.as_deref(), Some("12345"));
    // a chart without accounts is refused
    let e = save(db, &a, &json!({"id": v1, "kontenrahmen": "IKR"})).await.unwrap_err();
    assert!(e.to_string().contains("keine Konten"), "{e}");
    // move it into the past (an unreferenced version may change its start)
    save(db, &a, &json!({"id": v1, "gueltig_ab": "2025-01-01"})).await.unwrap();
    assert_eq!(valid_on(db, day("2025-06-30")).await.unwrap().unwrap().id, Some(v1));
    assert!(valid_on(db, day("2024-12-31")).await.unwrap().is_none());
    if logos {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89\0\0\0\rIDATx\x9cc\xf8\x0f\x00\x00\x01\x01\x00\x05\x18\xd8N\0\0\0\0IEND\xaeB`\x82".to_vec();
        let f = set_logo(db, &a, v1, Some((png.clone(), Some("logo.png".into())))).await.unwrap().unwrap();
        assert_eq!(get(db, v1).await.unwrap().company.logo_id, Some(f));
        let (bytes, mime) = logo(db, v1).await.unwrap().unwrap();
        assert_eq!((bytes, mime.as_str()), (png.clone(), "image/png"));
        // replaced: the old picture goes
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1 1\"><rect width=\"1\" height=\"1\"/></svg>".to_vec();
        let f2 = set_logo(db, &a, v1, Some((svg, None))).await.unwrap().unwrap();
        assert_ne!(f, f2);
        assert_eq!(db.scalar("SELECT COUNT(*) FROM foto WHERE ID = ?", &[Value::Int(f)]).await.unwrap().as_i64(), Some(0));
        assert_eq!(logo(db, v1).await.unwrap().unwrap().1, "image/svg+xml");
        assert!(set_logo(db, &a, v1, Some((b"<svg onload='x'/>".to_vec(), None))).await.is_err());
        assert!(set_logo(db, &a, v1, Some((vec![0u8; LOGO_MAX + 1], None))).await.is_err());
    }
    // an issued invoice names version 1: no change in place any more
    db.execute_raw(&format!("INSERT INTO elager_rechnung (Kunde_Name, Firma_ID) VALUES ('Kunde', {v1})")).await.unwrap();
    let re = db.scalar("SELECT MAX(ID) FROM elager_rechnung", &[]).await.unwrap().as_i64().unwrap();
    // v24 columns: free on a draft
    db.execute_raw(&format!("UPDATE elager_rechnung SET Projekt_ID = 11, Kunde_Nr = 'K-1', Einleitung = 'Hallo' WHERE ID = {re}")).await.unwrap();
    // a draft does not lock it
    save(db, &a, &json!({"telefon": "030 123456"})).await.unwrap();
    db.execute_raw(&format!("UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = 'RE2099-0001' WHERE ID = {re}")).await.unwrap();
    let v = get(db, v1).await.unwrap();
    assert!(v.gesperrt && v.rechnungen == 1);
    // the lock triggers protect the v24 columns of an issued invoice too
    for set in ["Projekt_ID = 12", "Projekt_ID = NULL", "Kunde_Nr = 'K-2'", "Einleitung = 'Hallo!'", "Einleitung = NULL"] {
        assert!(db.execute_raw(&format!("UPDATE elager_rechnung SET {set} WHERE ID = {re}")).await.is_err(), "{set}");
    }
    let kept = db.scalar(&format!("SELECT Kunde_Nr FROM elager_rechnung WHERE ID = {re}"), &[]).await.unwrap();
    assert_eq!(kept.as_str(), Some("K-1"));
    for input in [json!({"id": v1, "kleinunternehmer": false}), json!({"kleinunternehmer": false}), json!({"gueltig_ab": "2025-01-01", "name": "X"})] {
        let e = save(db, &a, &input).await.unwrap_err();
        assert!(matches!(e.downcast_ref::<crate::domain::DomainError>(), Some(crate::domain::DomainError::Conflict(_))), "{input}: {e:#}");
        assert!(e.to_string().contains("neue Version"), "{e}");
    }
    if logos {
        assert!(set_logo(db, &a, v1, None).await.is_err());
    }
    assert!(delete(db, &a, v1).await.is_err());
    // switch to Regelbesteuerung from tomorrow: a new version, copied fields
    let s = save(db, &a, &json!({"gueltig_ab": morgen.to_string(), "kleinunternehmer": false, "ustidnr": "DE365346233", "kontenrahmen": "skr04"})).await.unwrap();
    assert!(s.neu);
    let v2 = s.id;
    let c2 = s.firma.company;
    assert_eq!(c2.name.as_deref(), Some("Muster Elektronik"));
    assert_eq!(c2.telefon.as_deref(), Some("030 123456"));
    assert_eq!(c2.stundensatz, Some(dec("65.5")));
    assert_eq!(c2.aufschlag, Some(dec("20")));
    assert!(!c2.kleinunternehmer);
    assert_eq!(c2.kontenrahmen.as_deref(), Some("SKR04"));
    // the account of a booking case follows the chart of the version valid then
    assert_eq!(revenue_account(db, "erloese_kleinunternehmer", heute).await.unwrap().as_deref(), Some(skr("SKR03", "erloese_kleinunternehmer").as_str()));
    assert_eq!(revenue_account(db, "erloese_19", morgen).await.unwrap().as_deref(), Some(skr("SKR04", "erloese_19").as_str()));
    assert_eq!(revenue_account(db, "erloese_19", day("2000-01-01")).await.unwrap(), None, "no company data then");
    if logos {
        assert_eq!(c2.logo_id, get(db, v1).await.unwrap().company.logo_id, "the logo is taken over");
    }
    let c1 = current(db).await.unwrap().unwrap();
    assert_eq!(c1.id, Some(v1));
    assert!(c1.kleinunternehmer, "today the old version still applies");
    assert_eq!(valid_on(db, morgen).await.unwrap().unwrap().id, Some(v2));
    // the same start twice: refused
    let e = save(db, &a, &json!({"id": v2, "gueltig_ab": "2025-01-01"})).await.unwrap_err();
    assert!(e.to_string().contains("schon Firmendaten"), "{e}");
    let all = versions(db).await.unwrap();
    assert_eq!(all.iter().map(|v| v.company.id).collect::<Vec<_>>(), vec![Some(v2), Some(v1)]);
    assert!(all[1].aktuell && !all[0].aktuell);
    // issuing (R1) reads the version under a share lock
    let mut tx = db.begin("t").await.unwrap();
    let c = valid_on_tx(&mut tx, heute, true).await.unwrap().unwrap();
    assert_eq!(c.id, Some(v1));
    assert!(c.check_for_invoice().is_ok());
    drop(tx);
    // an unreferenced version can go; its logo stays while the other names it
    delete(db, &a, v2).await.unwrap();
    if logos {
        let f = get(db, v1).await.unwrap().company.logo_id.unwrap();
        assert_eq!(db.scalar("SELECT COUNT(*) FROM foto WHERE ID = ?", &[Value::Int(f)]).await.unwrap().as_i64(), Some(1));
    }
    assert_eq!(versions(db).await.unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn company_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    // the address bank details of EleLa were copied by the upgrade
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Bank, SWIFT, IBAN) VALUES (901, 'Kunde', 'Sparkasse', 'BYLADEM1001', 'de02 1203 0000 0000 2020 51')").await.unwrap();
    adr_migration(&db).await;
    decimals(&db).await;
    charts_and_accounts(&db).await;
    versioning(&db, true).await;
    period_lock_once(&db).await;
    bank(&db, 902).await;
    crate::domain::mail_accounts::tests::accounts(&db).await;
    crate::domain::projectmail::tests::on_server(&db).await;
}

/// Runs the address bank migration (as the v24 upgrade on an EleLa database)
/// and checks it copied address 901 once.
async fn adr_migration(db: &Db) {
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, IBAN) VALUES (902, 'Kunde 2', 'zu kurz')").await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}'", ddl_sales::ADR_BANK_MIGRATED)).await.unwrap();
    db.execute_raw("DELETE FROM elager_bankkonto").await.unwrap();
    let probe = match db.backend {
        Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    for _ in 0..2 {
        assert!(db.locked_unless(&[], probe, &ddl_sales::adr_bank_statements(db.backend)).await.unwrap());
    }
    let v = bank_accounts(db, Some(901), true).await.unwrap();
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!((v[0].iban.as_str(), v[0].bic.as_deref(), v[0].bank.as_deref()), ("DE02120300000000202051", Some("BYLADEM1001"), Some("Sparkasse")));
    assert!(!v[0].auf_rechnung && !v[0].standard && v[0].aktiv);
    assert!(bank_accounts(db, Some(902), true).await.unwrap().is_empty(), "an invalid IBAN is not copied");
    // adr stays as it was
    let iban = db.scalar("SELECT IBAN FROM adr WHERE ID = 901", &[]).await.unwrap();
    assert_eq!(iban.as_str(), Some("de02 1203 0000 0000 2020 51"));
    // deleting an address deletes its bank accounts (trigger on adr)
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung) VALUES (903, 'Weg damit')").await.unwrap();
    save_bank_account(db, &Actor::new("tester"), Some(903), &json!({"iban": "DE02100100100006820101"})).await.unwrap();
    db.execute_raw("DELETE FROM adr WHERE ID = 903").await.unwrap();
    assert!(bank_accounts(db, Some(903), true).await.unwrap().is_empty());
    assert_eq!(bank_accounts(db, Some(901), true).await.unwrap().len(), 1, "others stay");
    db.execute_raw("DELETE FROM elager_bankkonto").await.unwrap();
}

/// A database with only the ElagER base and the sales tables (no EleLa
/// schema, so no `foto`: logos are tested on SQLite).
async fn fresh(url: String) -> Db {
    let db = Db::connect(ConnectOptions { url, readonly: false, create: false }).await.unwrap();
    for t in ddl_sales::SALES_TABLES.iter().rev() {
        let s = match db.backend {
            Backend::Postgres => format!("DROP TABLE IF EXISTS {t} CASCADE"),
            _ => format!("DROP TABLE IF EXISTS {t}"),
        };
        db.execute_raw(&s).await.unwrap();
    }
    ddl::run(&db, &ddl::base_statements(db.backend, &[])).await.unwrap();
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}' OR name LIKE '{}%' OR name LIKE 'bankkonto%'", ddl_sales::VAT_SEEDED, ddl_sales::ACCOUNTS_SEEDED)).await.unwrap();
    // the columns of EleLa's adr the bank migration reads
    db.execute_raw("DROP TABLE IF EXISTS adr").await.unwrap();
    // MariaDB/MySQL: adr in another collation than the ElagER tables (an
    // EleLa database often has utf8mb4_general_ci, a new one uca1400)
    let collate = match db.backend {
        Backend::MySql => {
            let dbc = db.scalar("SELECT @@collation_database", &[]).await.unwrap();
            let other = if dbc.as_str() == Some("utf8mb4_general_ci") { "utf8mb4_unicode_ci" } else { "utf8mb4_general_ci" };
            format!(" DEFAULT CHARSET=utf8mb4 COLLATE={other}")
        }
        _ => String::new(),
    };
    db.execute_raw(&format!("CREATE TABLE adr (ID INTEGER NOT NULL PRIMARY KEY, Bezeichnung VARCHAR(100), Bank VARCHAR(40), SWIFT VARCHAR(40), IBAN VARCHAR(40)){collate}")).await.unwrap();
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Bank, SWIFT, IBAN) VALUES (901, 'Kunde', 'Sparkasse', 'BYLADEM1001', 'de02 1203 0000 0000 2020 51')").await.unwrap();
    let probe = match db.backend {
        Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    assert!(db.locked_unless(&[], probe, &ddl_sales::statements(db.backend)).await.unwrap());
    db.reload_schema().await.unwrap();
    db
}

/// The period-lock mode is chosen once; the trigger refuses any later change.
/// Runs after `versioning` (several versions exist).
async fn period_lock_once(db: &Db) {
    let a = Actor::new("tester");
    assert!(period_lock(db).await.unwrap().is_none());
    assert!(set_period_lock(db, &a, "automatisch", None).await.is_err());
    assert!(set_period_lock(db, &a, "manuell", Some(10)).await.is_err());
    assert!(set_period_lock(db, &a, "irgendwann", None).await.is_err());
    // the trigger: "automatisch" needs a period, "manuell" none
    for sql in [
        "UPDATE elager_firma SET Festschreibung_Art = 'automatisch'",
        "UPDATE elager_firma SET Festschreibung_Art = 'manuell', Festschreibung_Frist_Tage = 5",
        "UPDATE elager_firma SET Festschreibung_Frist_Tage = 5",
    ] {
        assert!(db.execute_raw(sql).await.is_err(), "trigger: {sql}");
    }
    // editing a version before the choice leaves it open
    assert!(period_lock(db).await.unwrap().is_none());
    let pl = set_period_lock(db, &a, "Automatisch", Some(30)).await.unwrap();
    assert_eq!(pl, PeriodLock { art: "automatisch".into(), frist_tage: Some(30) });
    assert_eq!(period_lock(db).await.unwrap(), Some(pl.clone()));
    let open = db.scalar("SELECT COUNT(*) FROM elager_firma WHERE Festschreibung_Art IS NULL", &[]).await.unwrap().as_i64();
    assert_eq!(open, Some(0), "every version carries it");
    // once only: domain and trigger
    assert!(set_period_lock(db, &a, "manuell", None).await.is_err());
    for sql in [
        "UPDATE elager_firma SET Festschreibung_Art = 'manuell', Festschreibung_Frist_Tage = NULL",
        "UPDATE elager_firma SET Festschreibung_Frist_Tage = 31",
        "UPDATE elager_firma SET Festschreibung_Art = NULL, Festschreibung_Frist_Tage = NULL",
    ] {
        assert!(db.execute_raw(sql).await.is_err(), "trigger: {sql}");
    }
    assert_eq!(period_lock(db).await.unwrap(), Some(pl.clone()));
    // other fields stay editable; the key cannot go in through save
    assert!(save(db, &a, &json!({"gueltig_ab": "2097-01-01", "festschreibung_art": "manuell"})).await.is_err());
    let s = save(db, &a, &json!({"gueltig_ab": "2097-01-01", "neu": true, "zusatz": "ab 2097", "einleitung": "Für Ihren Auftrag berechnen wir:", "einleitung_gutschrift": null})).await.unwrap();
    assert!(s.neu);
    assert_eq!(s.firma.company.invoice_intro(), "Für Ihren Auftrag berechnen wir:");
    assert_eq!(s.firma.company.einleitung_gutschrift, None);
    // "neu" never edits an existing version of that day
    let e = save(db, &a, &json!({"gueltig_ab": "2097-01-01", "neu": true, "zusatz": "doch nicht"})).await.unwrap_err();
    assert!(e.to_string().contains("schon eine Version"), "{e}");
    assert!(save(db, &a, &json!({"id": s.id, "neu": true})).await.is_err());
    let s2 = save(db, &a, &json!({"id": s.id, "einleitung": ""})).await.unwrap();
    assert_eq!(s2.firma.company.invoice_intro(), EINLEITUNG_STANDARD, "empty: the default");
    assert!(save(db, &a, &json!({"id": s.id, "einleitung": "x".repeat(EINLEITUNG_MAX + 1)})).await.is_err());
    let art = db.scalar("SELECT Festschreibung_Art FROM elager_firma WHERE ID = ?", &[Value::Int(s.id)]).await.unwrap();
    assert_eq!(art.as_str(), Some("automatisch"), "a new version carries it");
    delete(db, &a, s.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn company_postgres() {
    let Some(url) = std::env::var("ELAGER_TEST_SALES_PG_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(std::env::var_os("ELAGER_TEST_SALES_REQUIRED").is_none(), "ELAGER_TEST_SALES_PG_URL fehlt, ELAGER_TEST_SALES_REQUIRED ist gesetzt");
        return;
    };
    let db = fresh(url).await;
    adr_migration(&db).await;
    decimals(&db).await;
    charts_and_accounts(&db).await;
    versioning(&db, false).await;
    period_lock_once(&db).await;
    bank(&db, 902).await;
    crate::domain::mail_accounts::tests::accounts(&db).await;
    crate::domain::projectmail::tests::on_server(&db).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn company_mysql() {
    let Some(url) = std::env::var("ELAGER_TEST_SALES_MYSQL_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(std::env::var_os("ELAGER_TEST_SALES_REQUIRED").is_none(), "ELAGER_TEST_SALES_MYSQL_URL fehlt, ELAGER_TEST_SALES_REQUIRED ist gesetzt");
        return;
    };
    let db = fresh(url).await;
    adr_migration(&db).await;
    decimals(&db).await;
    charts_and_accounts(&db).await;
    versioning(&db, false).await;
    period_lock_once(&db).await;
    bank(&db, 902).await;
    crate::domain::mail_accounts::tests::accounts(&db).await;
    crate::domain::projectmail::tests::on_server(&db).await;
}
