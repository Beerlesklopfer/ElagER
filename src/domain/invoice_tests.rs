// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Invoices on SQLite: draft, issue (gap-free numbers, rollback on a failing
//! render, lock), cancellation, payment, small business rules. Invented data.
//!
//! With `ELAGER_INVOICE_FIXTURES=<dir>` the issued PDFs and their embedded XML
//! are copied there (CI validates them with the KoSIT validator and Mustang).

use super::*;
use crate::db::{test_db, Db};
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn year() -> i32 {
    crate::domain::today().year()
}

async fn setup(small_business: bool) -> (tempfile::TempDir, Db, Store) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw(&format!(
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Telefon, Email, Steuernummer, Bank, Kontoinhaber, IBAN, BIC, \
         Kleinunternehmer, Zahlungsziel_Tage, Stundensatz) VALUES ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', \
         'Musterstadt', 'DE', '01234 56789', 'rechnung@example.org', '123/456/78901', 'Beispielbank', 'Max Muster', 'DE02120300000000202051', \
         'BYLADEM1001', {}, 14, 55.00)",
        small_business as i32
    ))
    .await
    .unwrap();
    db.execute_raw(
        "INSERT INTO adr (ID, Bezeichnung, Firma, Name, Strasse, PLZ, Ort, Land, UsSTID, Kunde) VALUES \
         (1, 'Erika Mustermann', NULL, NULL, 'Hauptstraße 5', '54321', 'Beispielheim', 'Deutschland', NULL, 1), \
         (2, 'Beispiel GmbH', 'Beispiel GmbH', 'Herr Probe', 'Industriestr. 9', '65432', 'Musterhausen', '', 'DE123456789', 1), \
         (3, 'Ausland', NULL, NULL, 'Rue 1', '1000', 'Ville', 'Atlantis', NULL, 1)",
    )
    .await
    .unwrap();
    let store = Store { root: dir.path().join(DIR_NAME) };
    (dir, db, store)
}

fn li(name: &str, menge: &str, preis: &str) -> LineInput {
    LineInput {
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

async fn draft(db: &Db, adr: i64, lines: Vec<LineInput>) -> i64 {
    create_draft(db, &actor(), &NewDraft { adr_id: Some(adr), positionen: Some(lines), ..Default::default() }).await.unwrap()
}

async fn last_nr(db: &Db, art: &str) -> Option<i64> {
    db.query_one("SELECT Letzte_Nr FROM elager_nummernkreis WHERE Art = ?", &[Value::Text(art.into())]).await.unwrap().and_then(|r| r.int("letzte_nr"))
}

/// The embedded XML and the XMP of a stored invoice PDF.
fn read_pdf(bytes: &[u8]) -> (String, String) {
    let doc = pdf_extract::Document::load_mem(bytes).expect("PDF lesbar");
    let catalog = doc.catalog().unwrap();
    let meta = catalog.get(b"Metadata").unwrap().as_reference().unwrap();
    let xmp = doc.get_object(meta).unwrap().as_stream().unwrap();
    let xmp = String::from_utf8(xmp.content.clone()).unwrap();
    assert!(catalog.get(b"AF").is_ok(), "associated files in the catalog");
    let mut xml = None;
    for (_, obj) in doc.objects.iter() {
        if let Ok(s) = obj.as_stream() {
            if s.dict.get(b"Type").ok().and_then(|t| t.as_name().ok()) == Some(b"EmbeddedFile".as_slice()) {
                let c = s.decompressed_content().unwrap_or_else(|_| s.content.clone());
                xml = Some(String::from_utf8(c).unwrap());
            }
        }
    }
    let names = String::from_utf8_lossy(bytes);
    assert!(names.contains("factur-x.xml"), "attachment name");
    assert!(names.contains("/AFRelationship/Alternative"), "relationship Alternative");
    (xml.expect("embedded XML"), xmp)
}

fn fixture(name: &str, pdf: &[u8], xml: &str) {
    if let Some(dir) = std::env::var_os("ELAGER_INVOICE_FIXTURES") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.pdf")), pdf).unwrap();
        std::fs::write(dir.join(format!("{name}.xml")), xml).unwrap();
    }
}

#[tokio::test]
async fn small_business_issue_end_to_end() {
    let (_dir, db, store) = setup(true).await;
    let id = draft(&db, 1, vec![li("Reparatur Verstärker", "1", "120.00"), { let mut l = li("Arbeitszeit", "2.5", "45.00"); l.einheit = Some("HUR".into()); l }]).await;
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.status, DRAFT);
    assert!(inv.pruefung.is_empty(), "{:?}", inv.pruefung);
    assert_eq!(inv.kunde.land, "DE", "Deutschland → DE");
    assert!(inv.positionen.iter().all(|l| l.ust_kategorie == "E" && l.ust_satz.is_zero()));
    assert_eq!(inv.summen.brutto, d("232.50"));

    let r = issue(&db, &store, &actor(), id).await.unwrap();
    assert_eq!(r.nummer, format!("RE{}-0001", year()));
    assert_eq!(r.summe_brutto, d("232.50"));
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.status, ISSUED);
    assert_eq!(inv.summe_brutto, Some(d("232.50")));
    assert_eq!(inv.summe_ust, Some(Decimal::ZERO));
    assert_eq!(inv.firma_name.as_deref(), Some("Musterwerkstatt Elektronik"));
    assert!(inv.kleinunternehmer);
    assert!(inv.faellig.is_some());
    let path = store.path(inv.datei.as_deref().unwrap()).unwrap();
    assert!(path.starts_with(store.root.join(year().to_string())));
    assert!(std::fs::metadata(&path).unwrap().permissions().readonly(), "stored read-only");
    let (name, bytes) = pdf(&db, &store, id).await.unwrap();
    assert_eq!(name, format!("{}.pdf", r.nummer));
    assert_eq!(crate::domain::datasheets::sha256_hex(&bytes), r.sha256);
    assert!(bytes.starts_with(b"%PDF-"));
    let (xml, xmp) = read_pdf(&bytes);
    assert!(xmp.contains("<pdfaid:part>3</pdfaid:part>") || xmp.contains("pdfaid:part=\"3\""), "PDF/A-3: {xmp}");
    assert!(xmp.contains("<fx:ConformanceLevel>EN 16931</fx:ConformanceLevel>"));
    assert_eq!(xmp.matches("pdfaExtension:schemas>").count(), 2, "one extension schema list: {xmp}");
    assert!(xml.contains(&format!("<ram:ID>{}</ram:ID>", r.nummer)));
    assert!(xml.contains("<ram:ExemptionReason>Kleinunternehmer gemäß § 19 UStG</ram:ExemptionReason>"));
    assert!(xml.contains("<ram:GrandTotalAmount>232.50</ram:GrandTotalAmount>"));
    assert!(xml.contains("unitCode=\"HUR\""));
    let text = pdf_extract::extract_text_from_mem(&bytes).unwrap();
    for needle in ["Musterwerkstatt Elektronik", "Erika Mustermann", "Steuernummer 123/456/78901", "IBAN DE02120300000000202051", "§ 19 UStG", "232,50 €", &r.nummer] {
        assert!(text.contains(needle), "{needle} fehlt im PDF-Text:\n{text}");
    }
    fixture("kleinunternehmer-b2c", &bytes, &xml);

    // a tampered file is noticed
    make_writable(&path);
    let mut changed = bytes.clone();
    changed.push(b'\n');
    std::fs::write(&path, &changed).unwrap();
    assert!(pdf(&db, &store, id).await.unwrap_err().to_string().contains("verändert"));
}

#[tokio::test]
async fn small_business_b2b_with_vat_id() {
    let (_dir, db, store) = setup(true).await;
    let id = draft(&db, 2, vec![li("Steuerplatine Typ A", "10", "18.40"), li("Versand", "1", "6.90")]).await;
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.kunde.name, "Beispiel GmbH");
    assert_eq!(inv.kunde.zusatz, "Herr Probe");
    assert_eq!(inv.kunde.ustidnr, "DE123456789");
    assert_eq!(inv.kunde.land, "DE", "empty country → own country");
    let r = issue(&db, &store, &actor(), id).await.unwrap();
    let (_, bytes) = pdf(&db, &store, id).await.unwrap();
    let (xml, _) = read_pdf(&bytes);
    assert!(xml.contains("<ram:ID schemeID=\"VA\">DE123456789</ram:ID>"));
    assert_eq!(r.summe_brutto, d("190.90"));
    fixture("kleinunternehmer-b2b", &bytes, &xml);
}

#[tokio::test]
async fn numbers_are_gap_free_and_render_failure_uses_none() {
    let (_dir, db, store) = setup(true).await;
    let a = draft(&db, 1, vec![li("A", "1", "10")]).await;
    let b = draft(&db, 1, vec![li("B", "1", "20")]).await;
    let c = draft(&db, 1, vec![li("C", "1", "30")]).await;
    assert_eq!(issue(&db, &store, &actor(), a).await.unwrap().nummer, format!("RE{}-0001", year()));

    // a broken template: nothing issued, no number used, no file left
    let own = store.root.join("vorlage");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("rechnung.typ"), "#let x = (\n").unwrap();
    let e = issue(&db, &store, &actor(), b).await.unwrap_err();
    assert!(e.to_string().contains("Rechnungsvorlage"), "{e:#}");
    assert_eq!(last_nr(&db, "Rechnung").await, Some(1), "rollback gives the number back");
    assert_eq!(get(&db, b).await.unwrap().status, DRAFT);
    let files: Vec<_> = std::fs::read_dir(store.root.join(year().to_string())).unwrap().collect();
    assert_eq!(files.len(), 1, "only the first invoice's file");

    std::fs::remove_file(own.join("rechnung.typ")).unwrap();
    assert_eq!(issue(&db, &store, &actor(), c).await.unwrap().nummer, format!("RE{}-0002", year()));
    assert_eq!(issue(&db, &store, &actor(), b).await.unwrap().nummer, format!("RE{}-0003", year()));
    // issuing twice is refused
    assert!(issue(&db, &store, &actor(), b).await.unwrap_err().to_string().contains("ausgestellt"));
}

#[tokio::test]
async fn issued_invoice_is_immutable() {
    let (_dir, db, store) = setup(true).await;
    let id = draft(&db, 1, vec![li("A", "1", "10")]).await;
    issue(&db, &store, &actor(), id).await.unwrap();
    let p = DraftPatch { kunde_name: Some("Anders".into()), ..Default::default() };
    assert!(update_draft(&db, &actor(), id, &p).await.unwrap_err().to_string().contains("nicht mehr änderbar"));
    assert!(delete_draft(&db, &actor(), id).await.is_err());
    // direct SQL is refused by the R0 triggers
    assert!(db.execute_raw(&format!("UPDATE elager_rechnung SET Kunde_Name = 'X' WHERE ID = {id}")).await.is_err());
    assert!(db.execute_raw(&format!("UPDATE elager_rechnungpos SET Menge = 5 WHERE Rechnung_ID = {id}")).await.is_err());
    assert!(db.execute_raw(&format!("DELETE FROM elager_rechnung WHERE ID = {id}")).await.is_err());
    assert_eq!(get(&db, id).await.unwrap().kunde.name, "Erika Mustermann");
}

#[tokio::test]
async fn draft_editing() {
    let (_dir, db, _store) = setup(true).await;
    let id = draft(&db, 1, vec![li("A", "1", "10"), li("B", "2", "5")]).await;
    let p = DraftPatch {
        adr_id: Some(3),
        leistung_von: Some(Some(NaiveDate::from_ymd_opt(2026, 11, 1).unwrap())),
        leistung_bis: Some(Some(NaiveDate::from_ymd_opt(2026, 11, 30).unwrap())),
        positionen: Some(vec![li("B", "3", "5"), li("A", "1", "10.125")]),
        ..Default::default()
    };
    update_draft(&db, &actor(), id, &p).await.unwrap();
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.positionen.iter().map(|l| (l.nr, l.bezeichnung.as_str())).collect::<Vec<_>>(), vec![(1, "B"), (2, "A")]);
    assert_eq!(inv.positionen[1].netto, d("10.13"));
    assert_eq!(inv.kunde.land, "Atlantis", "unknown country is kept, not guessed");
    assert!(inv.pruefung.iter().any(|m| m.contains("Land des Kunden")), "{:?}", inv.pruefung);
    update_draft(&db, &actor(), id, &DraftPatch { kunde_land: Some("gr".into()), leistung_bis: Some(None), ..Default::default() }).await.unwrap();
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.kunde.land, "GR");
    assert_eq!(inv.leistung_bis, None);
    assert!(inv.pruefung.is_empty(), "{:?}", inv.pruefung);
    let bad = DraftPatch { positionen: Some(vec![{ let mut l = li("X", "1", "1"); l.einheit = Some("Stück".into()); l }]), ..Default::default() };
    assert!(update_draft(&db, &actor(), id, &bad).await.is_err());
    delete_draft(&db, &actor(), id).await.unwrap();
    assert!(get(&db, id).await.is_err());
}

#[tokio::test]
async fn small_business_refuses_vat() {
    let (_dir, db, _store) = setup(true).await;
    let mut l = li("A", "1", "10");
    l.ust_kategorie = Some("S".into());
    let e = create_draft(&db, &actor(), &NewDraft { adr_id: Some(1), positionen: Some(vec![l]), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("Kleinunternehmer"), "{e}");
}

#[tokio::test]
async fn cancellation_and_payment() {
    let (_dir, db, store) = setup(true).await;
    let id = draft(&db, 2, vec![li("Gerät", "2", "99.95")]).await;
    let r = issue(&db, &store, &actor(), id).await.unwrap();
    mark_paid(&db, &actor(), id, &Payment::default()).await.unwrap();
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.status, PAID);
    assert_eq!(inv.bezahlt_betrag, Some(d("199.90")));

    let s = cancel(&db, &store, &actor(), id).await.unwrap();
    assert_eq!(s.nummer, format!("GS{}-0001", year()));
    assert_eq!(s.summe_brutto, d("-199.90"));
    let orig = get(&db, id).await.unwrap();
    assert_eq!(orig.status, CANCELLED);
    assert_eq!(orig.storno_nummer.as_deref(), Some(s.nummer.as_str()));
    let st = get(&db, s.id).await.unwrap();
    assert_eq!(st.art, "Storno");
    assert_eq!(st.status, ISSUED);
    assert_eq!(st.bezug_nummer.as_deref(), Some(r.nummer.as_str()));
    assert_eq!(st.positionen[0].menge, d("-2"));
    assert!(st.kleinunternehmer);
    let (_, bytes) = pdf(&db, &store, s.id).await.unwrap();
    let (xml, _) = read_pdf(&bytes);
    assert!(xml.contains("<ram:TypeCode>381</ram:TypeCode>"));
    assert!(xml.contains(&format!("<ram:IssuerAssignedID>{}</ram:IssuerAssignedID>", r.nummer)));
    let text = pdf_extract::extract_text_from_mem(&bytes).unwrap();
    assert!(text.contains("Stornorechnung") && text.contains("-199,90"), "{text}");
    fixture("kleinunternehmer-storno", &bytes, &xml);

    // no second cancellation, no payment of a cancellation, the invoice range is untouched
    assert!(cancel(&db, &store, &actor(), id).await.is_err());
    assert!(cancel(&db, &store, &actor(), s.id).await.is_err());
    assert!(mark_paid(&db, &actor(), s.id, &Payment::default()).await.is_err());
    assert_eq!(last_nr(&db, "Rechnung").await, Some(1));
    let all = list(&db, &ListFilter::default()).await.unwrap();
    assert_eq!(all.len(), 2);
    let open = list(&db, &ListFilter { status: Some("offen".into()), ..Default::default() }).await.unwrap();
    assert!(open.is_empty());
}

#[tokio::test]
async fn turnover_limit_of_small_business() {
    let (_dir, db, store) = setup(true).await;
    let y = year();
    // an earlier invoice of this year, issued outside this test's flow
    db.execute_raw("INSERT INTO elager_rechnung (ID, Art, Status, Kunde_Name) VALUES (500, 'Rechnung', 'Entwurf', 'Alt')").await.unwrap();
    db.execute_raw(&format!(
        "UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = 'ALT-1', Datum = '{y}-01-15', Kleinunternehmer = 1, Summe_Netto = 85000, Summe_Brutto = 85000 WHERE ID = 500"
    ))
    .await
    .unwrap();
    let id = draft(&db, 1, vec![li("A", "1", "1000")]).await;
    let inv = get(&db, id).await.unwrap();
    assert!(inv.warnungen.iter().any(|w| w.contains("% der Grenze")), "{:?}", inv.warnungen);
    let r = issue(&db, &store, &actor(), id).await.unwrap();
    assert!(!r.warnungen.is_empty());
    let big = draft(&db, 1, vec![li("B", "1", "14500")]).await;
    let e = issue(&db, &store, &actor(), big).await.unwrap_err();
    assert!(e.to_string().contains("Kleinunternehmergrenze"), "{e}");
    assert_eq!(last_nr(&db, "Rechnung").await, Some(1));
}

#[tokio::test]
async fn regular_taxation_19_and_7() {
    let (_dir, db, store) = setup(false).await;
    let mut reduced = li("Fachbuch", "1", "30.00");
    reduced.ust_stufe = Some("ermaessigt".into());
    let id = draft(&db, 2, vec![li("Messgerät", "1", "249.00"), reduced]).await;
    let inv = get(&db, id).await.unwrap();
    assert!(inv.pruefung.is_empty(), "{:?}", inv.pruefung);
    assert_eq!(inv.summen.steuer, d("49.41"));
    let r = issue(&db, &store, &actor(), id).await.unwrap();
    assert_eq!(r.summe_brutto, d("328.41"));
    let inv = get(&db, id).await.unwrap();
    assert!(!inv.kleinunternehmer);
    assert_eq!(inv.summe_ust, Some(d("49.41")));
    let (_, bytes) = pdf(&db, &store, id).await.unwrap();
    let (xml, _) = read_pdf(&bytes);
    assert!(xml.contains("<ram:TaxTotalAmount currencyID=\"EUR\">49.41</ram:TaxTotalAmount>"));
    fixture("regelbesteuerung-19-7", &bytes, &xml);
    let s = cancel(&db, &store, &actor(), id).await.unwrap();
    let (_, bytes) = pdf(&db, &store, s.id).await.unwrap();
    let (xml, _) = read_pdf(&bytes);
    fixture("regelbesteuerung-storno", &bytes, &xml);
}

#[tokio::test]
async fn draft_from_project() {
    let (_dir, db, _store) = setup(true).await;
    db.execute_raw(
        "INSERT INTO projekt (ID, Bezeichnung, Variante, VPreis, Adr_ID) VALUES (7, 'Lichtsteuerung', 'Rev B', 149.5, 2); \
         INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (1, 1, 'Widerstand'); \
         INSERT INTO projektpos (ID, Projekt_ID, Bauteil_ID, Bezeichnung, Symbol, Wert, Menge, EPreis, Art) VALUES \
         (1, 7, 1, NULL, 'R1, R2', '10k', 2, 0.1, 0), (2, 7, NULL, 'Bestückung', NULL, NULL, 1.5, 0, 1), \
         (3, 7, 1, 'gelöscht', NULL, NULL, 1, 1, 0)",
    )
    .await
    .unwrap();
    db.execute_raw("UPDATE projektpos SET Geloescht = 1 WHERE ID = 3").await.unwrap();
    let id = create_draft(&db, &actor(), &NewDraft { projekt_id: Some(7), ..Default::default() }).await.unwrap();
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.adr_id, Some(2), "the project's customer");
    assert_eq!(inv.positionen.len(), 1);
    assert_eq!(inv.positionen[0].bezeichnung, "Lichtsteuerung");
    assert_eq!(inv.positionen[0].einzelpreis, d("149.5"));
    let id = create_draft(&db, &actor(), &NewDraft { adr_id: Some(1), projekt_id: Some(7), projekt_positionen: ProjectLines::Stueckliste, ..Default::default() })
        .await
        .unwrap();
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.adr_id, Some(1));
    assert_eq!(inv.positionen.len(), 2, "deleted positions are left out");
    assert_eq!(inv.positionen[0].bezeichnung, "Widerstand");
    assert_eq!(inv.positionen[0].menge, d("2"));
    assert_eq!(inv.positionen[1].einheit, "HUR");
    assert_eq!(inv.positionen[1].einzelpreis, d("55"), "labour at the hourly rate");
}

/// The columns DDL v24 brings (company settings PR), added by hand.
async fn add_v24_columns(db: &Db) {
    db.execute_raw(
        "ALTER TABLE elager_rechnung ADD COLUMN Projekt_ID INTEGER; ALTER TABLE elager_rechnung ADD COLUMN Kunde_Nr VARCHAR(30); \
         ALTER TABLE elager_rechnung ADD COLUMN Einleitung TEXT; ALTER TABLE elager_firma ADD COLUMN Einleitung TEXT; \
         ALTER TABLE elager_firma ADD COLUMN Einleitung_Gutschrift TEXT",
    )
    .await
    .unwrap();
    db.reload_schema().await.unwrap();
}

#[tokio::test]
async fn project_customer_number_and_intro() {
    let (_dir, db, store) = setup(true).await;
    db.execute_raw("INSERT INTO projekt (ID, Bezeichnung, VPreis, Adr_ID) VALUES (40, 'Gitarrenverstärker', 890, 1); UPDATE adr SET KundNr = '10000' WHERE ID = 1")
        .await
        .unwrap();
    // without the v24 columns: customer number from the address, no project in device mode, no own intro
    let id = create_draft(&db, &actor(), &NewDraft { projekt_id: Some(40), ..Default::default() }).await.unwrap();
    let inv = get(&db, id).await.unwrap();
    assert!(!inv.erweitert);
    assert_eq!(inv.kunde_nr.as_deref(), Some("10000"));
    assert_eq!(inv.projekt_id, None);
    assert_eq!(inv.einleitung_standard, crate::domain::einvoice::default_intro(DocType::Rechnung));
    let e = update_draft(&db, &actor(), id, &DraftPatch { einleitung: Some(Some("Hallo".into())), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("v24"), "{e}");
    delete_draft(&db, &actor(), id).await.unwrap();

    add_v24_columns(&db).await;
    db.execute_raw("UPDATE elager_firma SET Einleitung = 'Für Ihren Auftrag berechnen wir:', Einleitung_Gutschrift = 'Wir stornieren:'").await.unwrap();
    let id = create_draft(&db, &actor(), &NewDraft { projekt_id: Some(40), ..Default::default() }).await.unwrap();
    let inv = get(&db, id).await.unwrap();
    assert!(inv.erweitert);
    assert_eq!(inv.projekt_id, Some(40), "the project is remembered in device mode");
    assert_eq!(inv.projekt_name.as_deref(), Some("Gitarrenverstärker"));
    assert_eq!(inv.einleitung, None);
    assert_eq!(inv.einleitung_standard, "Für Ihren Auftrag berechnen wir:");
    // removed and chosen again by hand, own intro
    update_draft(&db, &actor(), id, &DraftPatch { projekt_id: Some(None), ..Default::default() }).await.unwrap();
    assert_eq!(get(&db, id).await.unwrap().projekt_id, None);
    let e = update_draft(&db, &actor(), id, &DraftPatch { projekt_id: Some(Some(99)), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("nicht gefunden"), "{e}");
    update_draft(&db, &actor(), id, &DraftPatch { projekt_id: Some(Some(40)), einleitung: Some(Some("Wie besprochen:".into())), ..Default::default() })
        .await
        .unwrap();
    let issued = issue(&db, &store, &actor(), id).await.unwrap();
    // snapshots: a later change of the address does not touch the invoice
    db.execute_raw("UPDATE adr SET KundNr = '99999' WHERE ID = 1").await.unwrap();
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.kunde_nr.as_deref(), Some("10000"));
    assert_eq!(inv.einleitung.as_deref(), Some("Wie besprochen:"));
    let (_, bytes) = pdf(&db, &store, id).await.unwrap();
    let text = pdf_extract::extract_text_from_mem(&bytes).unwrap();
    for want in ["Projekt: Gitarrenverstärker", "Kundennr.", "10000", "Wie besprochen:"] {
        assert!(text.contains(want), "{want} fehlt:\n{text}");
    }
    let (xml, _) = read_pdf(&bytes);
    assert!(xml.split_whitespace().collect::<String>().contains("<ram:BuyerTradeParty><ram:ID>10000</ram:ID>"));
    // the cancellation keeps project and customer number, takes the company's storno intro
    let st = cancel(&db, &store, &actor(), issued.id).await.unwrap();
    let inv = get(&db, st.id).await.unwrap();
    assert_eq!(inv.projekt_id, Some(40));
    assert_eq!(inv.kunde_nr.as_deref(), Some("10000"));
    assert_eq!(inv.einleitung.as_deref(), Some("Wir stornieren:"));
}

#[tokio::test]
async fn without_company_no_draft() {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    let e = create_draft(&db, &actor(), &NewDraft::default()).await.unwrap_err();
    assert!(e.to_string().contains("Betriebsdaten"), "{e}");
}

#[test]
fn country_codes() {
    assert_eq!(country_code("", "DE").as_deref(), Some("DE"));
    assert_eq!(country_code("at", "DE").as_deref(), Some("AT"));
    assert_eq!(country_code("Österreich", "DE").as_deref(), Some("AT"));
    assert_eq!(country_code("Atlantis", "DE"), None);
}
