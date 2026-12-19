// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Purchase orders on SQLite, sending through lettre's stub transport (no
//! network). Invented data. PostgreSQL/MariaDB: [`server_suite`], run by
//! `invoice_tests::server_suite`.

use super::*;
use crate::db::{test_db, Backend};
use crate::domain::invoice::DIR_NAME;

fn actor() -> Actor {
    Actor::new("test")
}

fn year() -> i32 {
    crate::domain::today().year()
}

fn nr(n: i64) -> String {
    format!("BE{}-{n:04}", year())
}

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Company, two suppliers (10, 11; 12 is also a customer) and order lines:
/// 1, 2, 5 open at supplier 10 (5 through supplier 2), 3 open at 11, 4 already
/// ordered at 10, 6 open at 12.
async fn seed(db: &Db) {
    let mut sql = vec![
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'buero@example.org', '123/456/78901', 1, 14)"
            .to_string(),
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ('Geschäftskonto', 'Beispielbank', 'DE02120300000000202051', 'BYLADEM1001', 1, 1, 1, 1)"
            .to_string(),
        "INSERT INTO adr (ID, Bezeichnung, Firma, Strasse, PLZ, Ort, Land, EMail, KundNr, Kunde) VALUES \
         (10, 'Bauteilversand', 'Bauteilversand GmbH', 'Lagerstraße 3', '98765', 'Teilstadt', 'Deutschland', 'shop@example.com', 'K-4711', 0)"
            .to_string(),
        "INSERT INTO adr (ID, Bezeichnung, EMail, Kunde) VALUES (11, 'Anderer Händler', 'info@example.net', 0)".to_string(),
        "INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, EMail, KundNr, Kunde) VALUES (12, 'Kunde und Lieferant', 'Weg 1', '11111', 'Wien', 'AT', 'k@example.at', 'C-1', 1)"
            .to_string(),
    ];
    {
        sql.push("INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (1, 1, 'Widerstand 10k')".into());
        sql.push("INSERT INTO bauteilvariante (ID, Bauteil_ID, Bezeichnung, ArtikelNr) VALUES (1, 1, '0603 1 %', 'RC0603FR-0710KL')".into());
        sql.push("INSERT INTO bauteiladr (ID, Bauteil_ID, Adr_ID, BauteilVariante_ID, BestellNr) VALUES (7, 1, 10, 1, 'SMD-0603-10K')".into());
    }
    let line = |id: i64, st: i64, use12: i64, l1: i64, l2: &str, extra: &str| {
        format!(
            "INSERT INTO bestellen (ID, Bauteil_ID, BauteilVariante_ID, Bezeichnung, Menge, Status, Archiv, UseLief12, Lief1_Adr_ID, Lief2_Adr_ID{}) VALUES \
             ({id}, {}, {}, 'Zeile {id}', 2, {st}, 0, {use12}, {l1}, {l2}{})",
            if extra.is_empty() { "" } else { ", Lief1_BauteilAdr_ID, Lief1_MengeVPE, Lief1_EPreis, Lief1_Rabatt, Lief1_GPreis" },
            if id == 1 { "1" } else { "NULL" },
            if id == 1 { "1" } else { "NULL" },
            extra
        )
    };
    sql.push(line(1, 0, 1, 10, "NULL", ", 7, 100, 1.5, 10, 2.7"));
    sql.push(line(2, 0, 1, 10, "NULL", ""));
    sql.push(line(3, 0, 1, 11, "NULL", ""));
    sql.push(line(4, 1, 1, 10, "NULL", ""));
    sql.push(line(5, 0, 2, 11, "10", ""));
    sql.push(line(6, 0, 1, 12, "NULL", ""));
    sql.push("UPDATE bestellen SET Lief2_BestellNr = 'L2-5', Lief2_EPreis = 4, Lief2_MengeVPE = 1 WHERE ID = 5".into());
    for s in sql {
        db.execute_raw(&s).await.unwrap_or_else(|e| panic!("{s}: {e}"));
    }
}

async fn setup() -> (tempfile::TempDir, Db, Store) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    seed(&db).await;
    let store = Store { root: dir.path().join(DIR_NAME) };
    (dir, db, store)
}

fn new(ids: &[i64]) -> NewPurchaseOrder {
    NewPurchaseOrder { positionen: ids.to_vec(), ..Default::default() }
}

fn req() -> SendRequest {
    SendRequest { confirm: true, ..Default::default() }
}

async fn line_state(db: &Db, id: i64) -> (i64, Option<String>, Option<String>) {
    let r = db.query_one("SELECT Status, Auftrag, SDatum FROM bestellen WHERE ID = ?", &[Value::Int(id)]).await.unwrap().unwrap();
    (r.int("status").unwrap_or(-1), r.text("auftrag"), date_of(&r, "sdatum").map(|d| d.to_string()))
}

#[test]
fn texts_and_units() {
    assert_eq!(unit_text(Decimal::ONE), "Stk");
    assert_eq!(unit_text(d("100")), "VPE à 100 Stk");
    let lines = vec![
        Line {
            nr: 1,
            bestellen_id: 1,
            bezeichnung: "Widerstand 10k / 0603".into(),
            beschreibung: String::new(),
            artikelnr: "SMD-10K".into(),
            menge: d("2"),
            vpe: d("100"),
            einheit: unit_text(d("100")),
            einzelpreis: Some(d("1.5")),
            rabatt: Some(d("10")),
            gesamt: Some(d("2.70")),
            status: Some(0),
            projekt: None,
            projekt_id: None,
            gerber: None,
            auftrag: None,
        },
        Line { nr: 2, bestellen_id: 2, bezeichnung: "Kabel".into(), artikelnr: String::new(), einzelpreis: None, rabatt: None, gesamt: None, menge: d("1"), vpe: Decimal::ONE, einheit: "Stk".into(), beschreibung: "Gerber: PiZero-v1.0-B-gerber.zip".into(), status: Some(0), projekt: None, projekt_id: None, gerber: Some("PiZero-v1.0-B-gerber.zip".into()), auftrag: None },
        Line { nr: 3, bestellen_id: 3, bezeichnung: "Kleinteil".into(), artikelnr: String::new(), einzelpreis: Some(d("0.0123")), rabatt: None, gesamt: Some(d("1.23")), menge: d("100"), vpe: Decimal::ONE, einheit: "Stk".into(), beschreibung: String::new(), status: Some(0), projekt: None, projekt_id: None, gerber: None, auftrag: None },
    ];
    let t = lines_text(&lines);
    assert!(t.starts_with("1) Widerstand 10k / 0603\n   Art.-Nr. SMD-10K · Menge 2 VPE à 100 Stk · Preis laut Angebot 1,50 € · abzgl. 10 % Rabatt · Gesamt 2,70 €"), "{t}");
    // the Gerber ZIP by name in the mail table (no attachment)
    assert!(t.contains("2) Kabel\n   Menge 1 Stk\n   Gerber: PiZero-v1.0-B-gerber.zip\n"), "{t}");
    assert_eq!(gerber_of_description("Herst.-Nr. X · Gerber: PiZero-v1.0-B-gerber.zip").as_deref(), Some("PiZero-v1.0-B-gerber.zip"));
    assert_eq!(gerber_of_description("Herst.-Nr. X"), None);
    // unit prices with up to four decimals, totals with two
    assert!(t.contains("3) Kleinteil\n   Menge 100 Stk · Preis laut Angebot 0,0123 € · Gesamt 1,23 €"), "{t}");
    assert!(t.ends_with("Summe der Positionen mit Preis laut Angebot: 3,93 €"), "{t}");
    assert!(!t.contains("MwSt") && !t.contains("netto") && !t.contains("USt"), "no tax statements: {t}");
    assert_eq!((unit_price(d("0.0123")), unit_price(d("1.5")), unit_price(d("2.12345"))), ("0,0123 €".into(), "1,50 €".into(), "2,1235 €".into()));
    assert_eq!(sum(&lines), Some(d("3.93")));
    assert_eq!(sum(&lines[1..2]), None);
    assert!(!lines_text(&lines[1..2]).contains("Summe"));
    // the default text with the shared render; old single braces still work
    let po = PurchaseOrder {
        id: 1,
        nummer: "BE2026-0007".into(),
        status: DRAFT.into(),
        datum: None,
        adr_id: 10,
        lieferant: "Bauteilversand GmbH".into(),
        kunde_nr: None,
        bemerkung: None,
        summe: None,
        datei: None,
        sha256: None,
        erstellt_von: None,
        versendet_von: None,
        versendet_am: None,
        positionen: lines,
        probleme: vec![],
        hinweise: vec![],
        abschluss_offen: false,
        versand: vec![],
        entwuerfe: vec![],
    };
    let vals = values(&po, NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(), Some("K-4711"), "Musterwerkstatt", "Sehr geehrte Frau Muster,");
    let text = render(DEFAULT_TEXT, &vals);
    assert!(text.starts_with("Sehr geehrte Frau Muster,\n\nhiermit bestellen wir:\n\n1) Widerstand"), "{text}");
    assert!(text.contains("Die Bestellung BE2026-0007 vom 15.12.2026") && text.ends_with("Musterwerkstatt"), "{text}");
    assert_eq!(render_subject("{{anrede}} Bestellung {nummer} – Kd. {{kundennummer}}", &vals), "Bestellung BE2026-0007 – Kd. K-4711");
    // a list of several lines never goes into the subject
    assert_eq!(render_subject("Bestellung {{nummer}} {{positionen}} ({{lieferant}})", &vals), "Bestellung BE2026-0007 (Bauteilversand GmbH)");
    assert!(DEFAULT_TEXT.starts_with("{{anrede}}"));
    let def = defaults();
    assert_eq!(def["mail_betreff_bestellung"], DEFAULT_SUBJECT);
    assert!(def["platzhalter"].as_array().unwrap().iter().any(|p| p["name"] == "{{positionen}}"));
}

#[tokio::test]
async fn create_numbers_and_refusals() {
    let (_d, db, _store) = setup().await;
    // supplier taken from the lines; line 5 is ordered from supplier 2 = 10
    let a = create(&db, &actor(), &NewPurchaseOrder { bemerkung: Some(" Bitte schnell liefern ".into()), ..new(&[2, 1, 5]) }).await.unwrap();
    assert_eq!((a.nummer.as_str(), a.status.as_str(), a.adr_id), (nr(1).as_str(), DRAFT, 10));
    assert_eq!(a.lieferant, "Bauteilversand GmbH");
    assert_eq!(a.bemerkung.as_deref(), Some("Bitte schnell liefern"));
    let ids: Vec<i64> = a.positionen.iter().map(|l| l.bestellen_id).collect();
    assert_eq!(ids, [2, 1, 5], "print order as given");
    let l1 = &a.positionen[1];
    assert_eq!((l1.nr, l1.bezeichnung.as_str(), l1.artikelnr.as_str(), l1.einheit.as_str()), (2, "Widerstand 10k / 0603 1 %", "SMD-0603-10K", "VPE à 100 Stk"));
    assert_eq!((l1.einzelpreis, l1.rabatt, l1.gesamt), (Some(d("1.5")), Some(d("10")), Some(d("2.7"))));
    assert!(l1.beschreibung.contains("Herst.-Nr. RC0603FR-0710KL") && l1.beschreibung.contains("10 % Rabatt"), "{}", l1.beschreibung);
    let l5 = &a.positionen[2];
    assert_eq!((l5.artikelnr.as_str(), l5.einzelpreis, l5.gesamt), ("L2-5", Some(d("4")), Some(d("8"))));
    assert_eq!(a.summe, Some(d("10.7")));
    assert!(a.probleme.is_empty(), "{:?}", a.probleme);

    for (ids, lief, want) in [
        (vec![1], None, "Bestellung BE"),
        (vec![3, 2], None, "verschiedenen Lieferanten"),
        (vec![4], None, "nicht mehr offen"),
        (vec![3], Some(10), "nicht bei diesem Lieferanten"),
        (vec![], None, "Keine Bestellpositionen"),
        (vec![2, 2], None, "doppelt"),
        (vec![999], None, "nicht gefunden"),
    ] {
        let e = create(&db, &actor(), &NewPurchaseOrder { lieferant_id: lief, ..new(&ids) }).await.unwrap_err().to_string();
        assert!(e.contains(want), "{ids:?}: {e}");
    }
    // refusals take no number: the next one is 0002
    let b = create(&db, &actor(), &new(&[3])).await.unwrap();
    assert_eq!(b.nummer, nr(2));
    // a blocked supplier
    db.execute_raw("UPDATE adr SET Gesperrt = 1 WHERE ID = 12").await.unwrap();
    assert!(create(&db, &actor(), &new(&[6])).await.unwrap_err().to_string().contains("gesperrt"));
    db.execute_raw("UPDATE adr SET Gesperrt = 0 WHERE ID = 12").await.unwrap();

    // change a draft: lines and note; a line of another draft is refused
    let a2 = update_draft(&db, &actor(), a.id, &DraftPatch { positionen: Some(vec![1]), bemerkung: Some(None) }).await.unwrap();
    assert_eq!((a2.positionen.len(), a2.bemerkung.as_deref()), (1, None));
    assert!(update_draft(&db, &actor(), a.id, &DraftPatch { positionen: Some(vec![3]), ..Default::default() }).await.unwrap_err().to_string().contains("nicht bei diesem"));
    // the lines left out are free again
    let c = create(&db, &actor(), &new(&[2, 5])).await.unwrap();
    assert_eq!(c.nummer, nr(3));
    // cancel: the number stays used, the lines are free, nothing changes afterwards
    let x = cancel(&db, &actor(), c.id).await.unwrap();
    assert_eq!(x.status, CANCELLED);
    assert!(cancel(&db, &actor(), c.id).await.unwrap_err().to_string().contains("storniert"));
    assert!(update_draft(&db, &actor(), c.id, &DraftPatch { bemerkung: Some(Some("x".into())), ..Default::default() }).await.is_err());
    assert_eq!(create(&db, &actor(), &new(&[2, 5])).await.unwrap().nummer, nr(4));
    // documents are never deleted, numbers never change (triggers)
    assert!(db.execute_raw(&format!("DELETE FROM elager_bestellung WHERE ID = {}", b.id)).await.is_err());
    assert!(db.execute_raw(&format!("UPDATE elager_bestellung SET Nummer = 'BE1999-0001' WHERE ID = {}", b.id)).await.is_err());
    assert!(db.execute_raw(&format!("UPDATE elager_bestellung SET Bemerkung = 'x' WHERE ID = {}", c.id)).await.is_err(), "cancelled: locked");
    assert!(db.execute_raw(&format!("DELETE FROM elager_bestellungpos WHERE Bestellung_ID = {}", c.id)).await.is_err(), "lines locked");
    assert!(db.execute_raw("INSERT INTO elager_bestellung (Nummer, Status, Adr_ID) VALUES ('BE1999-0002', 'versendet', 10)").await.is_err());
    let l = list(&db, &ListFilter::default()).await.unwrap();
    assert_eq!(l.len(), 4);
    assert_eq!(l.iter().find(|r| r.id == a.id).unwrap().positionen, 1);
    assert!(l.iter().find(|r| r.id == a.id).unwrap().vorlaeufig && !l.iter().find(|r| r.id == c.id).unwrap().vorlaeufig);
    assert_eq!(list(&db, &ListFilter { status: Some(CANCELLED.into()), ..Default::default() }).await.unwrap().len(), 1);

    // open lines per supplier, with the draft they are in
    let s = open_suppliers(&db).await.unwrap();
    let ten = s.iter().find(|x| x.adr_id == 10).unwrap();
    assert_eq!(ten.anzahl, 3);
    let o = open_lines(&db, 10).await.unwrap();
    assert_eq!(o.iter().map(|x| x.id).collect::<Vec<_>>(), [1, 2, 5]);
    assert_eq!(o[0].in_bestellung.as_deref(), Some(nr(1).as_str()));
}

#[tokio::test]
async fn preview_and_template_data() {
    let (_d, db, store) = setup().await;
    let a = create(&db, &actor(), &new(&[1, 2])).await.unwrap();
    let pdf = preview(&db, &store, a.id).await.unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(!store.root.exists() || std::fs::read_dir(&store.root).unwrap().next().is_none(), "a preview stores nothing");
    let v = view(&db, &a, NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()).await.unwrap();
    let data = template_data(&v);
    assert_eq!(data["titel"], format!("Bestellung {}", nr(1)));
    assert_eq!(data["kundennr"], "K-4711");
    assert_eq!(data["lieferant"]["name"], "Bauteilversand GmbH");
    assert_eq!(data["lieferant_land"], serde_json::Value::Null, "same country: no country line");
    assert_eq!(data["lieferanschrift"]["strasse"], "Beispielweg 1");
    assert_eq!(data["positionen"][0]["einzelpreis"], "1,50 €");
    assert_eq!(data["positionen"][1]["einzelpreis"], serde_json::Value::Null);
    let mut small = view(&db, &a, NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()).await.unwrap();
    small.lines[1].einzelpreis = Some(d("0.0123"));
    assert_eq!(template_data(&small)["positionen"][1]["einzelpreis"], "0,0123 €");
    assert_eq!(data["summe_text"], "Summe der Positionen mit Preis laut Angebot");
    assert_eq!(data["datum"], "15.12.2026");
    // a supplier that is also a customer: KundNr is their number with us, left out; abroad: country line
    let c = create(&db, &actor(), &new(&[6])).await.unwrap();
    let data = template_data(&view(&db, &c, super::super::today()).await.unwrap());
    assert_eq!(data["kundennr"], serde_json::Value::Null);
    assert_eq!(data["lieferant_land"], "ÖSTERREICH");
    // the plain final PDF renders too (no watermark, no PDF/A)
    let bytes = render_pdf(&store, &v, false).await.unwrap();
    assert!(bytes.starts_with(b"%PDF-"));
    // without company address: refused
    db.execute_raw("UPDATE elager_firma SET Strasse = NULL").await.unwrap();
    assert!(preview(&db, &store, a.id).await.unwrap_err().to_string().contains("Betriebsdaten unvollständig"));
}

#[tokio::test]
async fn recipients_by_purpose() {
    use crate::domain::address_emails::{replace, AdrEmailInput};
    let (_d, db, _store) = setup().await;
    let a = create(&db, &actor(), &new(&[1])).await.unwrap();
    let p = prepare(&db, mail::Status::default(), &actor(), a.id).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("shop@example.com", "adresse"));
    assert!(p.text.starts_with("Sehr geehrte Damen und Herren,"), "{}", p.text);
    assert_eq!(p.betreff, format!("Bestellung {}", nr(1)));
    assert_eq!(p.bcc.as_deref(), Some("buero@example.org"));
    assert!(!p.schon_versendet);
    let row = |z: &str, e: &str, n: Option<&str>| AdrEmailInput {
        zweck: Some(z.into()),
        email: e.into(),
        anrede: n.map(|_| "frau".into()),
        nachname: n.map(str::to_string),
        ..Default::default()
    };
    replace(&db, &actor(), 10, &[row("allgemein", "zentrale@example.com", None), row("rechnung", "buchhaltung@example.com", None)]).await.unwrap();
    let p = prepare(&db, mail::Status::default(), &actor(), a.id).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("zentrale@example.com", "allgemein"));
    replace(
        &db,
        &actor(),
        10,
        &[row("allgemein", "zentrale@example.com", None), row("bestellung", "einkauf@example.com", Some("Muster")), row("bestellung", "lager@example.com", None)],
    )
    .await
    .unwrap();
    let p = prepare(&db, mail::Status::default(), &actor(), a.id).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("einkauf@example.com, lager@example.com", "bestellung"));
    assert!(p.text.starts_with("Sehr geehrte Frau Muster,"), "{}", p.text);
    // the company's own template
    db.execute_raw("UPDATE elager_firma SET Mail_Betreff_Bestellung = 'Auftrag {{nummer}} von {{firma}}', Mail_Text_Bestellung = '{{anrede}} Kd. {{kundennummer}}: {{summe}}'")
        .await
        .unwrap();
    let p = prepare(&db, mail::Status::default(), &actor(), a.id).await.unwrap();
    assert_eq!(p.betreff, format!("Auftrag {} von Musterwerkstatt Elektronik", nr(1)));
    // below it the default footer of the organisation (no clerk: the company part only)
    assert_eq!(
        p.text,
        "Sehr geehrte Frau Muster, Kd. K-4711: 2,70 €\n\n-- \nMusterwerkstatt Elektronik\nBeispielweg 1, 12345 Musterstadt\nSteuernummer 123/456/78901\nGemäß § 19 UStG wird keine Umsatzsteuer berechnet."
    );
}

#[tokio::test]
async fn send_end_to_end() {
    let (_d, db, store) = setup().await;
    let a = create(&db, &actor(), &new(&[1, 5])).await.unwrap();
    // the lines are in the text
    let p = prepare(&db, mail::Status::default(), &actor(), a.id).await.unwrap();
    assert!(p.text.contains("1) Widerstand 10k / 0603 1 %\n   Art.-Nr. SMD-0603-10K · Menge 2 VPE à 100 Stk") && p.text.contains("Summe laut Angebot: 10,70 €"), "{}", p.text);
    let (cfg, stub) = mail::Config::stub("einkauf@example.org", true);
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), a.id, &SendRequest::default()).await.unwrap_err().to_string().contains("confirm"));
    let r = send(&db, &store, Ok(cfg.clone()), &actor(), a.id, &req()).await.unwrap();
    assert!(r.ok && r.protokoll_id > 0 && r.warnung.is_none(), "{r:?}");
    assert_eq!((r.an.as_str(), r.bcc.as_deref(), r.anhang.as_str(), r.positionen_bestellt), ("shop@example.com", Some("buero@example.org"), format!("{}.pdf", nr(1)).as_str(), 2));
    let msgs = stub.messages().await;
    assert_eq!(msgs.len(), 1);
    let (env, raw) = &msgs[0];
    let to: Vec<String> = env.to().iter().map(|x| x.to_string()).collect();
    assert!(to.contains(&"shop@example.com".to_string()) && to.contains(&"buero@example.org".to_string()), "{to:?}");
    assert!(raw.contains(&format!("Subject: Bestellung {}", nr(1))), "{raw}");
    assert!(raw.contains(&format!("filename=\"{}.pdf\"", nr(1))), "{raw}");
    // the document: sent, locked, file stored read-only with its hash
    let po = get(&db, a.id).await.unwrap();
    assert_eq!(po.status, SENT);
    assert_eq!(po.datum, Some(crate::domain::today()));
    assert_eq!(po.kunde_nr.as_deref(), Some("K-4711"));
    assert_eq!(po.summe, Some(d("10.70")));
    let rel = po.datei.clone().unwrap();
    assert_eq!(rel, format!("{SUBDIR}/{}/{}.pdf", year(), nr(1)));
    let (name, bytes) = pdf(&db, &store, a.id).await.unwrap();
    assert_eq!(name, format!("{}.pdf", nr(1)));
    assert_eq!(po.sha256.as_deref(), Some(crate::domain::datasheets::sha256_hex(&bytes).as_str()));
    assert!(std::fs::metadata(store.path(&rel).unwrap()).unwrap().permissions().readonly());
    // the order lines: ordered, with the number and the send date
    let today = crate::domain::today().to_string();
    for id in [1, 5] {
        assert_eq!(line_state(&db, id).await, (1, Some(nr(1)), Some(today.clone())));
    }
    assert_eq!(line_state(&db, 2).await.0, 0, "other lines untouched");
    // the snapshot stays when the order line changes later, with its small print
    db.execute_raw("UPDATE bestellen SET Menge = 9 WHERE ID = 1").await.unwrap();
    let snap = get(&db, a.id).await.unwrap();
    assert_eq!(snap.positionen[0].menge, d("2"));
    assert!(snap.positionen[0].beschreibung.contains("Herst.-Nr. RC0603FR-0710KL"), "{}", snap.positionen[0].beschreibung);
    assert!(db.execute_raw(&format!("UPDATE elager_bestellung SET Bemerkung = 'x' WHERE ID = {}", a.id)).await.is_err());
    assert!(db.execute_raw(&format!("UPDATE elager_bestellungpos SET Menge = 3 WHERE Bestellung_ID = {}", a.id)).await.is_err());
    assert!(update_draft(&db, &actor(), a.id, &DraftPatch { bemerkung: Some(None), ..Default::default() }).await.is_err());
    assert!(cancel(&db, &actor(), a.id).await.is_err());
    assert!(preview(&db, &store, a.id).await.is_err());
    // again only with erneut: the stored PDF, the lines untouched
    let e = send(&db, &store, Ok(cfg.clone()), &actor(), a.id, &req()).await.unwrap_err().to_string();
    assert!(e.contains("erneut"), "{e}");
    let p = prepare(&db, mail::Status::default(), &actor(), a.id).await.unwrap();
    assert!(p.schon_versendet);
    let r2 = send(&db, &store, Ok(cfg), &actor(), a.id, &SendRequest { erneut: true, an: Some("einkauf@example.com".into()), bcc: Some(false), ..req() }).await.unwrap();
    assert_eq!((r2.an.as_str(), r2.bcc, r2.positionen_bestellt), ("einkauf@example.com", None, 0));
    let msgs = stub.messages().await;
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[1].0.to().len(), 1);
    let l = log(&db, a.id).await.unwrap();
    assert_eq!(l.len(), 2);
    assert!(l.iter().all(|e| e.ok && e.message_id.is_some()));
    assert!(db.execute_raw("UPDATE elager_bestellung_versand SET An = 'x@example.com'").await.is_err(), "append-only");
    assert!(db.execute_raw("DELETE FROM elager_bestellung_versand").await.is_err(), "append-only");
    let row = list(&db, &ListFilter::default()).await.unwrap().into_iter().find(|x| x.id == a.id).unwrap();
    assert_eq!((row.versand_anzahl, row.status.as_str()), (2, SENT));
    // a line that is not open any more stops the send of a draft
    let b = create(&db, &actor(), &new(&[2])).await.unwrap();
    db.execute_raw("UPDATE bestellen SET Status = 4 WHERE ID = 2").await.unwrap();
    let (cfg, stub) = mail::Config::stub("einkauf@example.org", true);
    let e = send(&db, &store, Ok(cfg), &actor(), b.id, &req()).await.unwrap_err().to_string();
    assert!(e.contains("nicht mehr offen"), "{e}");
    assert!(stub.messages().await.is_empty());
}

#[tokio::test]
async fn failed_send_changes_nothing() {
    let (_d, db, store) = setup().await;
    let a = create(&db, &actor(), &new(&[1])).await.unwrap();
    let (bad, _) = mail::Config::stub("einkauf@example.org", false);
    let e = send(&db, &store, Ok(bad), &actor(), a.id, &req()).await.unwrap_err().to_string();
    assert!(e.contains("fehlgeschlagen"), "{e}");
    let po = get(&db, a.id).await.unwrap();
    assert_eq!((po.status.as_str(), po.datei.as_deref()), (DRAFT, None));
    assert_eq!(line_state(&db, 1).await.0, 0);
    assert!(!store.path(&format!("{SUBDIR}/{}/{}.pdf", year(), nr(1))).unwrap().exists(), "the file goes again");
    let l = log(&db, a.id).await.unwrap();
    assert_eq!(l.len(), 1);
    assert!(!l[0].ok && l[0].fehler.is_some());
    // mail not set up: refused before anything is written
    let e = send(&db, &store, Err(anyhow!("nicht eingerichtet")), &actor(), a.id, &req()).await.unwrap_err().to_string();
    assert!(e.contains("nicht eingerichtet"), "{e}");
    assert_eq!(log(&db, a.id).await.unwrap().len(), 1);
    // empty subject or text, a cancelled document
    let (cfg, stub) = mail::Config::stub("einkauf@example.org", true);
    for (r, want) in [
        (SendRequest { text: Some(" ".into()), ..req() }, "Text ist leer"),
        (SendRequest { betreff: Some("".into()), ..req() }, "Betreff ist leer"),
        (SendRequest { an: Some("kein-at".into()), ..req() }, "Empfänger"),
    ] {
        let e = send(&db, &store, Ok(cfg.clone()), &actor(), a.id, &r).await.unwrap_err().to_string();
        assert!(e.contains(want), "{e}");
    }
    cancel(&db, &actor(), a.id).await.unwrap();
    assert!(send(&db, &store, Ok(cfg), &actor(), a.id, &req()).await.unwrap_err().to_string().contains("storniert"));
    assert!(stub.messages().await.is_empty());
}

/// The log row cannot be written after the mail went out: Ok with a
/// warning, and the send counts (no second send without `erneut`).
#[tokio::test]
async fn log_failure_after_send() {
    let (_d, db, store) = setup().await;
    let a = create(&db, &actor(), &new(&[1])).await.unwrap();
    db.execute_raw("CREATE TRIGGER test_bv_kaputt BEFORE INSERT ON elager_bestellung_versand BEGIN SELECT RAISE(ABORT, 'Protokoll kaputt'); END")
        .await
        .unwrap();
    let (cfg, stub) = mail::Config::stub("einkauf@example.org", true);
    let r = send(&db, &store, Ok(cfg.clone()), &actor(), a.id, &req()).await.unwrap();
    assert!(r.ok && r.protokoll_id == 0 && r.warnung.as_deref().unwrap().contains("Versandprotokoll"), "{r:?}");
    assert_eq!(get(&db, a.id).await.unwrap().status, SENT);
    let e = send(&db, &store, Ok(cfg), &actor(), a.id, &req()).await.unwrap_err().to_string();
    assert!(e.contains("erneut"), "{e}");
    assert_eq!(stub.messages().await.len(), 1);
}

/// M1/M2: an order number already in a line stays (hint on the draft,
/// warning after sending); lines no longer open when the document is marked
/// sent are left out and never set back to "bestellt".
#[tokio::test]
async fn kept_order_numbers_and_changed_lines() {
    let (_d, db, store) = setup().await;
    let a = create(&db, &actor(), &new(&[1, 5])).await.unwrap();
    db.execute_raw("UPDATE bestellen SET Auftrag = 'LIEF-99' WHERE ID = 1").await.unwrap();
    let po = get(&db, a.id).await.unwrap();
    assert!(po.probleme.is_empty(), "a hint, no blocker: {:?}", po.probleme);
    assert!(po.hinweise.len() == 1 && po.hinweise[0].contains("„LIEF-99“"), "{:?}", po.hinweise);
    assert!(prepare(&db, mail::Status::default(), &actor(), a.id).await.unwrap().hinweise[0].contains("LIEF-99"));
    assert_eq!(open_lines(&db, 10).await.unwrap()[0].line.auftrag.as_deref(), Some("LIEF-99"));
    let (cfg, _stub) = mail::Config::stub("einkauf@example.org", true);
    let r = send(&db, &store, Ok(cfg), &actor(), a.id, &req()).await.unwrap();
    assert_eq!(r.positionen_bestellt, 2);
    assert!(r.warnung.as_deref().unwrap().contains("„LIEF-99“ bleibt stehen"), "{r:?}");
    let today = crate::domain::today().to_string();
    assert_eq!(line_state(&db, 1).await, (1, Some("LIEF-99".into()), Some(today.clone())));
    assert_eq!(line_state(&db, 5).await, (1, Some(nr(1)), Some(today)));

    // a line delivered, one archived and one deleted after the check: left out
    let b = create(&db, &actor(), &new(&[2])).await.unwrap();
    db.execute_raw("INSERT INTO bestellen (ID, Bezeichnung, Menge, Status, Archiv, UseLief12, Lief1_Adr_ID) VALUES (7, 'Zeile 7', 1, 0, 0, 1, 10), (8, 'Zeile 8', 1, 0, 0, 1, 10)")
        .await
        .unwrap();
    let b = update_draft(&db, &actor(), b.id, &DraftPatch { positionen: Some(vec![2, 7, 8]), ..Default::default() }).await.unwrap();
    let v = view(&db, &b, crate::domain::today()).await.unwrap();
    db.execute_raw("UPDATE bestellen SET Status = 2 WHERE ID = 2").await.unwrap();
    db.execute_raw("UPDATE bestellen SET Archiv = 1 WHERE ID = 7").await.unwrap();
    db.execute_raw("DELETE FROM bestellen WHERE ID = 8").await.unwrap();
    let (n, w) = mark_sent(&db, &actor(), &b, &v, "bestellungen/x.pdf", "00").await.unwrap();
    assert_eq!(n, 0);
    let w = w.join("; ");
    assert!(w.contains("#2") && w.contains("nicht mehr offen") && w.contains("#7") && w.contains("archiviert") && w.contains("#8 wurde inzwischen gelöscht"), "{w}");
    assert_eq!(line_state(&db, 2).await.0, 2, "delivered stays delivered");
    assert_eq!(get(&db, b.id).await.unwrap().status, SENT);
}

/// M4: no change or cancellation while sending; a draft whose mail went out
/// but was not marked sent is completed without a second mail; a file left
/// by an aborted attempt does not block the order.
#[tokio::test]
async fn sending_lock_and_recovery() {
    let (_d, db, store) = setup().await;
    let a = create(&db, &actor(), &new(&[1])).await.unwrap();
    {
        let _g = SendingGuard::take(&db, a.id).unwrap();
        assert!(cancel(&db, &actor(), a.id).await.unwrap_err().to_string().contains("gerade versendet"));
        let e = update_draft(&db, &actor(), a.id, &DraftPatch { bemerkung: Some(None), ..Default::default() }).await.unwrap_err();
        assert!(e.to_string().contains("gerade versendet"), "{e}");
        assert!(finish(&db, &store, &actor(), a.id).await.unwrap_err().to_string().contains("gerade versendet"));
    }
    assert!(finish(&db, &store, &actor(), a.id).await.unwrap_err().to_string().contains("noch nicht erfolgreich versendet"));

    // the mail goes out, marking it sent fails (the order lines refuse)
    db.execute_raw("CREATE TRIGGER test_best_kaputt BEFORE UPDATE ON bestellen BEGIN SELECT RAISE(ABORT, 'Zeile kaputt'); END").await.unwrap();
    let (cfg, stub) = mail::Config::stub("einkauf@example.org", true);
    let r = send(&db, &store, Ok(cfg.clone()), &actor(), a.id, &req()).await.unwrap();
    assert!(r.warnung.as_deref().unwrap().contains("Versand abschließen"), "{r:?}");
    db.execute_raw("DROP TRIGGER test_best_kaputt").await.unwrap();
    // as after a restart: only the log knows
    UNLOGGED.lock().unwrap().retain(|k| *k != key(&db, a.id));
    let po = get(&db, a.id).await.unwrap();
    assert!(po.status == DRAFT && po.abschluss_offen, "{po:?}");
    assert!(prepare(&db, mail::Status::default(), &actor(), a.id).await.unwrap().abschluss_offen);
    for rq in [req(), SendRequest { erneut: true, ..req() }] {
        let e = send(&db, &store, Ok(cfg.clone()), &actor(), a.id, &rq).await.unwrap_err().to_string();
        assert!(e.contains("Versand abschließen"), "{e}");
    }
    assert!(cancel(&db, &actor(), a.id).await.unwrap_err().to_string().contains("Versand abschließen"));
    let f = finish(&db, &store, &actor(), a.id).await.unwrap();
    assert_eq!((f.nummer.as_str(), f.positionen_bestellt), (nr(1).as_str(), 1));
    assert_eq!(stub.messages().await.len(), 1, "nothing sent again");
    let po = get(&db, a.id).await.unwrap();
    assert_eq!(po.status, SENT);
    assert!(pdf(&db, &store, a.id).await.is_ok(), "the PDF that went out, hash stored");
    assert_eq!(line_state(&db, 1).await.0, 1);

    // a file of an aborted attempt (no successful send): set aside, sent anew
    let b = create(&db, &actor(), &new(&[2])).await.unwrap();
    let path = store.path(&final_rel(&b.nummer, crate::domain::today())).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"%PDF-alt").unwrap();
    send(&db, &store, Ok(cfg), &actor(), b.id, &req()).await.unwrap();
    assert_eq!(get(&db, b.id).await.unwrap().status, SENT);
    assert!(std::fs::read(&path).unwrap().len() > 8, "the new PDF");
    let aside = std::fs::read_dir(path.parent().unwrap()).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().contains(".pdf.verworfen-"));
    assert!(aside, "the old file is kept aside");
    // a blocked supplier: no send
    let c = create(&db, &actor(), &new(&[5])).await.unwrap();
    db.execute_raw("UPDATE adr SET Gesperrt = 1 WHERE ID = 10").await.unwrap();
    let (cfg, stub) = mail::Config::stub("einkauf@example.org", true);
    assert!(send(&db, &store, Ok(cfg), &actor(), c.id, &req()).await.unwrap_err().to_string().contains("gesperrt"));
    assert!(stub.messages().await.is_empty());
}

/// The order mail template stays editable on a company version that issued
/// invoices name (like the invoice templates).
#[tokio::test]
async fn template_editable_on_locked_version() {
    use crate::domain::sales_company as sc;
    let (_d, db, _store) = setup().await;
    let c = sc::valid_on(&db, crate::domain::today()).await.unwrap().unwrap();
    let id = c.id.unwrap();
    // an issued invoice names the version
    db.execute_raw(&format!(
        "INSERT INTO elager_rechnung (Nummer, Status, Firma_ID) VALUES ('RE1999-0001', 'Entwurf', {id}); UPDATE elager_rechnung SET Status = 'ausgestellt' WHERE Nummer = 'RE1999-0001'"
    ))
    .await
    .unwrap();
    let mut body = serde_json::to_value(&c).unwrap();
    body.as_object_mut().unwrap().retain(|k, _| sc::FIELDS.contains(&k.as_str()));
    body["id"] = serde_json::json!(id);
    body["mail_betreff_bestellung"] = serde_json::json!("Bestellung {{nummer}}");
    body["mail_text_bestellung"] = serde_json::json!("{{anrede}}\n{{positionen}}");
    let s = sc::save(&db, &actor(), &body).await.unwrap();
    assert_eq!((s.id, s.neu), (id, false));
    assert_eq!(s.firma.company.mail_text_bestellung.as_deref(), Some("{{anrede}}\n{{positionen}}"));
    body["name"] = serde_json::json!("Andere Firma");
    assert!(sc::save(&db, &actor(), &body).await.is_err());
}

// ---------------------------------------------------------------------------
// PostgreSQL and MariaDB (called by invoice_tests::server_suite on a fresh
// database with the sales tables, adr and projekt)
// ---------------------------------------------------------------------------

/// The few EleLa tables purchase orders read and write.
async fn server_tables(db: &Db) {
    for t in ["bestellen", "bauteil", "bauteilvariante", "bauteiladr"] {
        db.execute_raw(&format!("DROP TABLE IF EXISTS {t}")).await.unwrap();
    }
    let f = if db.backend == Backend::Postgres { "DOUBLE PRECISION" } else { "DOUBLE" };
    for s in [
        "CREATE TABLE bauteil (ID INTEGER NOT NULL PRIMARY KEY, tree_typ_ID INTEGER, Bezeichnung VARCHAR(100))".to_string(),
        "CREATE TABLE bauteilvariante (ID INTEGER NOT NULL PRIMARY KEY, Bauteil_ID INTEGER, Bezeichnung VARCHAR(100), ArtikelNr VARCHAR(50))".to_string(),
        "CREATE TABLE bauteiladr (ID INTEGER NOT NULL PRIMARY KEY, Bauteil_ID INTEGER, Adr_ID INTEGER, BauteilVariante_ID INTEGER, BestellNr VARCHAR(50))".to_string(),
        format!(
            "CREATE TABLE bestellen (ID INTEGER NOT NULL PRIMARY KEY, Bauteil_ID INTEGER, BauteilVariante_ID INTEGER, Projekt_ID INTEGER, Bezeichnung VARCHAR(100), \
             Auftrag VARCHAR(50), Menge {f}, Status INTEGER, SDatum DATE, Archiv INTEGER, Bemerkung TEXT, UseLief12 INTEGER, Lief_MengeVPE {f}, \
             Lief1_Adr_ID INTEGER, Lief1_BauteilAdr_ID INTEGER, Lief1_BestellNr VARCHAR(50), Lief1_MengeVPE {f}, Lief1_EPreis {f}, Lief1_GPreis {f}, Lief1_Rabatt {f}, \
             Lief2_Adr_ID INTEGER, Lief2_BauteilAdr_ID INTEGER, Lief2_BestellNr VARCHAR(50), Lief2_MengeVPE {f}, Lief2_EPreis {f}, Lief2_GPreis {f}, Lief2_Rabatt {f})"
        ),
    ] {
        db.execute_raw(&s).await.unwrap();
    }
    db.reload_schema().await.unwrap();
}

pub(crate) async fn server_suite(db: &Db, store: &Store) {
    server_tables(db).await;
    // adr 10–12 (the invoice suite uses 1 and 7); the company exists already
    for s in [
        "INSERT INTO adr (ID, Bezeichnung, Firma, Strasse, PLZ, Ort, Land, EMail, KundNr, Kunde) VALUES \
         (10, 'Bauteilversand', 'Bauteilversand GmbH', 'Lagerstraße 3', '98765', 'Teilstadt', 'Deutschland', 'shop@example.com', 'K-4711', 0)",
        "INSERT INTO adr (ID, Bezeichnung, EMail, Kunde) VALUES (11, 'Anderer Händler', 'info@example.net', 0)",
        "INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, EMail, KundNr, Kunde) VALUES (12, 'Kunde und Lieferant', 'Weg 1', '11111', 'Wien', 'AT', 'k@example.at', 'C-1', 1)",
    ] {
        db.execute_raw(s).await.unwrap();
    }
    seed_lines(db).await;
    let who = actor();
    // two documents at the same time: two numbers, no gap, no twin
    let (na, nb) = (new(&[1, 5]), new(&[3]));
    let (a, b) = tokio::join!(create(db, &who, &na), create(db, &who, &nb));
    let (a, b) = (a.unwrap(), b.unwrap());
    let mut nums = vec![a.nummer.clone(), b.nummer.clone()];
    nums.sort();
    assert_eq!(nums, [nr(1), nr(2)]);
    // the same line in two documents at once: exactly one wins
    let (nx, ny) = (new(&[2]), new(&[2]));
    let (x, y) = tokio::join!(create(db, &who, &nx), create(db, &who, &ny));
    assert!(x.is_ok() != y.is_ok(), "{x:?} {y:?}");
    let loser = x.as_ref().err().or(y.as_ref().err()).unwrap().to_string();
    assert!(loser.contains("steht schon in der Bestellung"), "{loser}");
    let winner = x.ok().or(y.ok()).unwrap();
    assert_eq!(winner.nummer, nr(3));
    assert_eq!(a.positionen[0].gesamt, Some(d("2.70")));
    // send: lines ordered, document locked; an order number already set stays
    db.execute_raw("UPDATE bestellen SET Auftrag = 'LIEF-5' WHERE ID = 5").await.unwrap();
    let (cfg, stub) = mail::Config::stub("einkauf@example.org", true);
    let r = send(db, store, Ok(cfg.clone()), &who, a.id, &req()).await.unwrap();
    assert_eq!((r.positionen_bestellt, stub.messages().await.len()), (2, 1));
    assert!(r.warnung.as_deref().is_some_and(|w| w.contains("LIEF-5")), "{r:?}");
    // created at the same time as b: either number
    for (id, want) in [(1, a.nummer.clone()), (5, "LIEF-5".to_string())] {
        let (st, auftrag, sdatum) = line_state(db, id).await;
        assert_eq!((st, auftrag), (1, Some(want)));
        assert_eq!(sdatum, Some(crate::domain::today().to_string()));
    }
    let po = get(db, a.id).await.unwrap();
    assert_eq!((po.status.as_str(), po.summe, po.kunde_nr.as_deref()), (SENT, Some(d("10.70")), Some("K-4711")));
    assert!(pdf(db, store, a.id).await.unwrap().1.starts_with(b"%PDF-"));
    assert!(send(db, store, Ok(cfg.clone()), &who, a.id, &req()).await.unwrap_err().to_string().contains("erneut"));
    let (bad, _) = mail::Config::stub("einkauf@example.org", false);
    assert!(send(db, store, Ok(bad), &who, a.id, &SendRequest { erneut: true, ..req() }).await.is_err());
    let l = log(db, a.id).await.unwrap();
    assert_eq!(l.len(), 2);
    assert!(!l[0].ok && l[1].ok, "{l:?}");
    // triggers
    for sql in [
        format!("UPDATE elager_bestellung SET Bemerkung = 'x' WHERE ID = {}", a.id),
        format!("UPDATE elager_bestellung SET Nummer = 'BE1999-0001' WHERE ID = {}", b.id),
        format!("DELETE FROM elager_bestellung WHERE ID = {}", b.id),
        format!("UPDATE elager_bestellungpos SET Menge = 3 WHERE Bestellung_ID = {}", a.id),
        format!("DELETE FROM elager_bestellungpos WHERE Bestellung_ID = {}", a.id),
        "UPDATE elager_bestellung_versand SET An = 'x@example.com'".to_string(),
        "DELETE FROM elager_bestellung_versand".to_string(),
        "INSERT INTO elager_bestellung (Nummer, Status, Adr_ID) VALUES ('BE1999-0002', 'versendet', 10)".to_string(),
    ] {
        assert!(db.execute_raw(&sql).await.is_err(), "not refused: {sql}");
    }
    // a draft is changed and cancelled; its number stays
    let b2 = update_draft(db, &who, b.id, &DraftPatch { bemerkung: Some(Some("Bitte mit Lieferschein".into())), ..Default::default() }).await.unwrap();
    assert_eq!(b2.bemerkung.as_deref(), Some("Bitte mit Lieferschein"));
    assert_eq!(cancel(db, &who, b.id).await.unwrap().status, CANCELLED);
    assert_eq!(create(db, &who, &new(&[3])).await.unwrap().nummer, nr(4));
    assert_eq!(list(db, &ListFilter::default()).await.unwrap().len(), 4);
    assert!(open_lines(db, 10).await.unwrap().iter().any(|l| l.id == 2 && l.in_bestellung.is_some()));
}

/// Order lines as in [`seed`] (without parts on the server tables).
async fn seed_lines(db: &Db) {
    for s in [
        "INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (1, 1, 'Widerstand 10k')",
        "INSERT INTO bauteilvariante (ID, Bauteil_ID, Bezeichnung, ArtikelNr) VALUES (1, 1, '0603 1 %', 'RC0603FR-0710KL')",
        "INSERT INTO bauteiladr (ID, Bauteil_ID, Adr_ID, BauteilVariante_ID, BestellNr) VALUES (7, 1, 10, 1, 'SMD-0603-10K')",
        "INSERT INTO bestellen (ID, Bauteil_ID, BauteilVariante_ID, Bezeichnung, Menge, Status, Archiv, UseLief12, Lief1_Adr_ID, Lief1_BauteilAdr_ID, Lief1_MengeVPE, Lief1_EPreis, Lief1_Rabatt, Lief1_GPreis) \
         VALUES (1, 1, 1, 'Zeile 1', 2, 0, 0, 1, 10, 7, 100, 1.5, 10, 2.7)",
        "INSERT INTO bestellen (ID, Bezeichnung, Menge, Status, Archiv, UseLief12, Lief1_Adr_ID) VALUES (2, 'Zeile 2', 2, 0, 0, 1, 10)",
        "INSERT INTO bestellen (ID, Bezeichnung, Menge, Status, Archiv, UseLief12, Lief1_Adr_ID) VALUES (3, 'Zeile 3', 2, 0, 0, 1, 11)",
        "INSERT INTO bestellen (ID, Bezeichnung, Menge, Status, Archiv, UseLief12, Lief1_Adr_ID, Lief2_Adr_ID, Lief2_BestellNr, Lief2_EPreis, Lief2_MengeVPE) \
         VALUES (5, 'Zeile 5', 2, 0, 0, 2, 11, 10, 'L2-5', 4, 1)",
    ] {
        db.execute_raw(s).await.unwrap_or_else(|e| panic!("{s}: {e}"));
    }
}

/// A first mail stored as draft: the order stays a draft (lines untouched),
/// its final PDF is stored with the draft; sent from the mail app, the order
/// is marked sent with that PDF and the send is logged. The signature is in
/// the dialog's text.
#[tokio::test]
async fn draft_of_a_first_mail_then_sent_from_the_mail_app() {
    use crate::domain::doc_drafts;
    let (_d, db, store) = setup().await;
    let a = create(&db, &actor(), &new(&[1, 5])).await.unwrap();
    crate::domain::mail_footer::save(&db, &actor(), Some("{{firma}}\n{{email}}"), true).await.unwrap();
    let st = mail::Status::default();
    let p = prepare(&db, st, &actor(), a.id).await.unwrap();
    assert!(p.text.ends_with("\n\n-- \nMusterwerkstatt Elektronik\nbuero@example.org"), "{}", p.text);
    let (mut cfg, stub) = mail::Config::stub("einkauf@example.org", true);
    let fake = std::sync::Arc::new(tokio::sync::Mutex::new(crate::mailapp::store::fake::FakeStore::new(&[("INBOX", None), ("Entw&APw-rfe", None)])));
    cfg.drafts_stub = Some(fake.clone());
    let r = send(&db, &store, Ok(cfg.clone()), &actor(), a.id, &SendRequest { entwurf: true, text: Some(p.text.clone()), ..Default::default() }).await.unwrap();
    assert_eq!(r.entwurf_ordner.as_deref(), Some("Entwürfe"), "the existing folder without attribute");
    assert!(stub.messages().await.is_empty());
    let po = get(&db, a.id).await.unwrap();
    assert_eq!(po.status, DRAFT);
    assert!(po.versand.is_empty());
    assert_eq!(line_state(&db, 1).await.0, 0, "lines not ordered yet");
    let raw = fake.lock().await.folders["Entw&APw-rfe"].messages.values().next().unwrap().1.clone();
    assert!(String::from_utf8_lossy(&raw).contains(&format!("filename=\"{}.pdf\"", nr(1))));
    let (beleg, bid, token) = doc_drafts::header_of(&raw).unwrap();
    let row = doc_drafts::find(&db, &beleg, bid, &token, 1).await.unwrap().unwrap();
    assert!(row.datei.is_some() && row.sha256.is_some() && row.stand.is_some());
    let info = doc_drafts::SentInfo { message_id: "<b@example.org>".into(), an: "shop@example.com".into(), bcc: None, absender: "einkauf@example.org".into(), betreff: format!("Bestellung {}", nr(1)), konto: None };
    let (_, warn) = doc_drafts::record_send(&db, &store, &actor(), &row, &info).await.unwrap();
    assert!(warn.is_empty(), "{warn:?}");
    let po = get(&db, a.id).await.unwrap();
    assert_eq!(po.status, SENT);
    assert_eq!(po.datei, row.datei);
    assert!(po.versand.len() == 1 && po.versand[0].ok);
    assert_eq!(line_state(&db, 1).await.0, crate::domain::codes::BEST_BESTELLT);
}

/// Changed lines after the draft: sent, but not marked sent (warning).
#[tokio::test]
async fn draft_with_changed_lines_is_not_completed() {
    use crate::domain::doc_drafts;
    let (_d, db, store) = setup().await;
    let a = create(&db, &actor(), &new(&[1, 5])).await.unwrap();
    let (mut cfg, _stub) = mail::Config::stub("einkauf@example.org", true);
    let fake = std::sync::Arc::new(tokio::sync::Mutex::new(crate::mailapp::store::fake::FakeStore::new(&[("INBOX", None)])));
    cfg.drafts_stub = Some(fake.clone());
    send(&db, &store, Ok(cfg.clone()), &actor(), a.id, &SendRequest { entwurf: true, ..Default::default() }).await.unwrap();
    db.execute_raw("UPDATE bestellen SET Menge = 7 WHERE ID = 1").await.unwrap();
    let raw = fake.lock().await.folders["Drafts"].messages.values().next().unwrap().1.clone();
    let (beleg, bid, token) = doc_drafts::header_of(&raw).unwrap();
    let row = doc_drafts::find(&db, &beleg, bid, &token, 1).await.unwrap().unwrap();
    let info = doc_drafts::SentInfo { message_id: "<c@example.org>".into(), an: "shop@example.com".into(), ..Default::default() };
    let (_, warn) = doc_drafts::record_send(&db, &store, &actor(), &row, &info).await.unwrap();
    assert!(warn.iter().any(|w| w.contains("nicht als versendet abgeschlossen")), "{warn:?}");
    let po = get(&db, a.id).await.unwrap();
    assert_eq!(po.status, DRAFT);
    assert!(po.abschluss_offen, "the send is logged: „Versand abschließen“ follows");
}

/// The clerk of a purchase order (v45): stored only once its final PDF went
/// out (or was kept with a draft) – a failed send stores nobody, and the
/// PDF names the same person as the stored snapshot.
#[tokio::test]
async fn clerk_only_after_a_successful_send() {
    let (_d, db, store) = setup().await;
    let h = crate::auth::hash_password("geheim123").unwrap();
    let new_user = |name: &str| crate::auth::NewUser { name: name.into(), rolle: Some(serde_json::json!("admin")), ..Default::default() };
    let anna = crate::auth::create_user(&db, &actor(), &new_user("anna"), h.clone()).await.unwrap();
    let bernd = crate::auth::create_user(&db, &actor(), &new_user("bernd"), h).await.unwrap();
    for (u, name) in [(anna.id, "Anna Muster"), (bernd.id, "Bernd Beispiel")] {
        crate::auth::update_profile(&db, &actor(), u, &crate::auth::ProfilePatch { anzeigename: Some(Some(name.into())), ..Default::default() }).await.unwrap();
    }
    let a = create(&db, &actor(), &new(&[1])).await.unwrap();
    // anna's send fails: nobody stored
    let (bad, _) = mail::Config::stub("einkauf@example.org", false);
    assert!(send(&db, &store, Ok(bad), &Actor::new("anna"), a.id, &req()).await.is_err());
    assert!(crate::domain::clerk::get(&db, "bestellung", a.id).await.unwrap().is_none(), "a failed send stores no clerk");
    // bernd sends it: bernd is stored and printed
    let (cfg, stub) = mail::Config::stub("einkauf@example.org", true);
    send(&db, &store, Ok(cfg.clone()), &Actor::new("bernd"), a.id, &req()).await.unwrap();
    assert_eq!(crate::domain::clerk::get(&db, "bestellung", a.id).await.unwrap().unwrap().name, "Bernd Beispiel");
    let po = get(&db, a.id).await.unwrap();
    let pdf = std::fs::read(store.path(po.datei.as_deref().unwrap()).unwrap()).unwrap();
    let text = pdf_extract::extract_text_from_mem(&pdf).unwrap().replace('\u{a0}', " ");
    assert!(text.contains("Bernd Beispiel"), "{text}");
    // sent again by anna: bernd stays
    send(&db, &store, Ok(cfg), &Actor::new("anna"), a.id, &SendRequest { erneut: true, ..req() }).await.unwrap();
    assert_eq!(crate::domain::clerk::get(&db, "bestellung", a.id).await.unwrap().unwrap().name, "Bernd Beispiel");
    assert_eq!(stub.messages().await.len(), 2);
}
