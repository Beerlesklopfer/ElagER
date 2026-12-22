// SPDX-FileCopyrightText: 2026 ElagER contributors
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
         (2, 'Beispiel GmbH', 'Beispiel GmbH', 'Herr Probe', 'Industriestr. 9', '65432', 'Musterhausen', '', 'DE123456788', 1), \
         (3, 'Ausland', NULL, NULL, 'Rue 1', '1000', 'Ville', 'Atlantis', NULL, 1)",
    )
    .await
    .unwrap();
    // the payee account (DDL v24: elager_bankkonto, the default first)
    db.execute_raw(
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, Kontoinhaber, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ('Geschäftskonto', 'Beispielbank', 'Max Muster', 'DE02120300000000202051', 'BYLADEM1001', 1, 1, 1, 1)",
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

/// A user with a profile (v45): the issued invoice names the clerk in the
/// PDF header and as seller contact (BG-6: BT-41/42/43) of the e-invoice;
/// the snapshot stays when the profile changes later. The fixture goes
/// through Mustang in CI.
#[tokio::test]
async fn issue_with_clerk_names_the_contact() {
    let (_dir, db, store) = setup(true).await;
    let h = crate::auth::hash_password("geheim123").unwrap();
    let u = crate::auth::create_user(&db, &actor(), &crate::auth::NewUser { name: "test".into(), rolle: Some(serde_json::json!("admin")), ..Default::default() }, h).await.unwrap();
    let p = crate::auth::ProfilePatch {
        anzeigename: Some(Some("Anna Muster".into())),
        funktion: Some(Some("Inhaberin".into())),
        telefon: Some(Some("0123 456789".into())),
        email: Some(Some("anna@example.org".into())),
    };
    crate::auth::update_profile(&db, &actor(), u.id, &p).await.unwrap();
    let id = draft(&db, 2, vec![li("Steuerplatine Typ A", "2", "18.40")]).await;
    // the preview names who would be the clerk, nothing stored yet
    assert!(crate::domain::clerk::get(&db, "rechnung", id).await.unwrap().is_none());
    let r = issue(&db, &store, &actor(), id).await.unwrap();
    let (_, bytes) = pdf(&db, &store, id).await.unwrap();
    let (xml, _) = read_pdf(&bytes);
    let flat: String = xml.lines().map(str::trim).collect();
    assert!(
        flat.contains(
            "<ram:DefinedTradeContact><ram:PersonName>Anna Muster</ram:PersonName><ram:TelephoneUniversalCommunication><ram:CompleteNumber>0123 456789</ram:CompleteNumber></ram:TelephoneUniversalCommunication><ram:EmailURIUniversalCommunication><ram:URIID>anna@example.org</ram:URIID></ram:EmailURIUniversalCommunication></ram:DefinedTradeContact><ram:PostalTradeAddress>"
        ),
        "{xml}"
    );
    // only the seller has a contact
    assert_eq!(xml.matches("DefinedTradeContact>").count(), 2, "{xml}");
    let text = pdf_extract::extract_text_from_mem(&bytes).unwrap();
    assert!(text.contains("Ihr Ansprechpartner: Anna Muster, Inhaberin, Tel. 0123 456789, E-Mail anna@example.org"), "{text}");
    fixture("kleinunternehmer-ansprechpartner", &bytes, &xml);
    // a later profile change leaves the invoice's clerk as it was
    let p = crate::auth::ProfilePatch { anzeigename: Some(Some("Anna Neu".into())), ..Default::default() };
    crate::auth::update_profile(&db, &actor(), u.id, &p).await.unwrap();
    let c = crate::domain::clerk::get(&db, "rechnung", id).await.unwrap().unwrap();
    assert_eq!((c.name.as_str(), c.benutzer_id), ("Anna Muster", Some(u.id)));
    assert_eq!(r.nummer, get(&db, id).await.unwrap().nummer.unwrap());
}

#[tokio::test]
async fn small_business_b2b_with_vat_id() {
    let (_dir, db, store) = setup(true).await;
    let id = draft(&db, 2, vec![li("Steuerplatine Typ A", "10", "18.40"), li("Versand", "1", "6.90")]).await;
    let inv = get(&db, id).await.unwrap();
    assert_eq!(inv.kunde.name, "Beispiel GmbH");
    assert_eq!(inv.kunde.zusatz, "Herr Probe");
    assert_eq!(inv.kunde.ustidnr, "DE123456788");
    assert_eq!(inv.kunde.land, "DE", "empty country → own country");
    let r = issue(&db, &store, &actor(), id).await.unwrap();
    let (_, bytes) = pdf(&db, &store, id).await.unwrap();
    let (xml, _) = read_pdf(&bytes);
    assert!(xml.contains("<ram:ID schemeID=\"VA\">DE123456788</ram:ID>"));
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
async fn only_customers_are_invoiced() {
    let (_dir, db, _store) = setup(true).await;
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, Kunde, Lieferant) VALUES (50, 'Lieferant GmbH', 'Weg 1', '12345', 'Ort', 'DE', 0, 1)")
        .await
        .unwrap();
    let e = create_draft(&db, &actor(), &NewDraft { adr_id: Some(50), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("nicht als Kunde markiert"), "{e}");
    // a blocked customer is refused as well
    db.execute_raw("UPDATE adr SET Kunde = 1, Gesperrt = 1 WHERE ID = 50").await.unwrap();
    let e = create_draft(&db, &actor(), &NewDraft { adr_id: Some(50), ..Default::default() }).await.unwrap_err();
    assert!(e.to_string().contains("gesperrt"), "{e}");
    // a customer works
    create_draft(&db, &actor(), &NewDraft { adr_id: Some(1), ..Default::default() }).await.unwrap();
}

#[tokio::test]
async fn draft_preview_and_zero_total() {
    let (_dir, db, store) = setup(true).await;
    let id = draft(&db, 1, vec![li("Gerät", "1", "0")]).await;
    let inv = get(&db, id).await.unwrap();
    assert!(inv.pruefung.iter().any(|m| m.contains("Gesamtbetrag ist 0")), "{:?}", inv.pruefung);
    assert!(issue(&db, &store, &actor(), id).await.is_err());
    // the preview renders the draft without taking a number or storing a file
    let pdf = preview_as(&db, &store, id, "").await.unwrap();
    let text = pdf_extract::extract_text_from_mem(&pdf).unwrap();
    assert!(text.contains("ENTWURF"), "{text}");
    // no electronic invoice attached: a saved preview cannot be read in as an invoice
    assert!(!pdf.windows(crate::domain::invoicepdf::XML_NAME.len()).any(|w| w == crate::domain::invoicepdf::XML_NAME.as_bytes()));
    assert_eq!(get(&db, id).await.unwrap().status, DRAFT);
    assert!(get(&db, id).await.unwrap().nummer.is_none());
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
    assert_eq!(inv.kunde.land, "", "unknown country is left empty, not guessed");
    assert!(inv.pruefung.iter().any(|m| m.contains("Land des Kunden fehlt")), "{:?}", inv.pruefung);
    assert!(inv.pruefung.iter().any(|m| m.contains("„Atlantis“")), "{:?}", inv.pruefung);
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
    let text = pdf_extract::extract_text_from_mem(&bytes).unwrap().split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(text.contains("Einzelpreis USt % Gesamt") && text.contains("Messgerät 1 Stk. 249,00 19 249,00"), "VAT rate per line: {text}");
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

#[tokio::test]
async fn project_customer_number_and_intro() {
    let (_dir, db, store) = setup(true).await;
    db.execute_raw("INSERT INTO projekt (ID, Bezeichnung, VPreis, Adr_ID) VALUES (40, 'Gitarrenverstärker', 890, 1); UPDATE adr SET KundNr = '10000' WHERE ID = 1")
        .await
        .unwrap();
    db.execute_raw("UPDATE elager_firma SET Einleitung = 'Für Ihren Auftrag berechnen wir:', Einleitung_Gutschrift = 'Wir stornieren:'").await.unwrap();
    let id = create_draft(&db, &actor(), &NewDraft { projekt_id: Some(40), ..Default::default() }).await.unwrap();
    let inv = get(&db, id).await.unwrap();
    assert!(inv.erweitert);
    assert_eq!(inv.kunde_nr.as_deref(), Some("10000"), "stored with the draft");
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
    assert!(issued.warnungen.iter().any(|w| w.contains("Leistungsdatum")), "{:?}", issued.warnungen);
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

#[tokio::test]
async fn existing_pdf_is_never_replaced() {
    let (_dir, db, store) = setup(true).await;
    let id = draft(&db, 1, vec![li("A", "1", "10")]).await;
    // a file under the number the next invoice would get (other folder, number range reset …)
    let path = store.path(&format!("{}/RE{}-0001.pdf", year(), year())).unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"fremd").unwrap();
    let e = issue(&db, &store, &actor(), id).await.unwrap_err();
    assert!(e.to_string().contains("existiert bereits im Rechnungsordner"), "{e:#}");
    assert_eq!(std::fs::read(&path).unwrap(), b"fremd", "kept, neither replaced nor removed");
    assert_eq!(last_nr(&db, "Rechnung").await, None, "no number used");
    assert_eq!(get(&db, id).await.unwrap().status, DRAFT);
}

#[tokio::test]
async fn customer_address_and_check_digits() {
    let (_dir, db, store) = setup(true).await;
    db.execute_raw("UPDATE adr SET Strasse = NULL, PLZ = NULL WHERE ID = 1").await.unwrap();
    // up to 250 € gross the customer's street may be missing (§33 UStDV)
    let small = draft(&db, 1, vec![li("Kleinteil", "1", "250.00")]).await;
    assert!(get(&db, small).await.unwrap().pruefung.is_empty());
    let big = draft(&db, 1, vec![li("Gerät", "1", "250.01")]).await;
    let p = get(&db, big).await.unwrap().pruefung;
    assert!(p.iter().any(|m| m.contains("Straße des Kunden")) && p.iter().any(|m| m.contains("PLZ des Kunden")), "{p:?}");
    assert!(issue(&db, &store, &actor(), big).await.unwrap_err().to_string().contains("Straße des Kunden"));
    // a wrong check digit of the customer's VAT id blocks issuing
    let p = DraftPatch { kunde_strasse: Some("Weg 1".into()), kunde_plz: Some("12345".into()), kunde_ustidnr: Some("DE123456789".into()), ..Default::default() };
    update_draft(&db, &actor(), big, &p).await.unwrap();
    assert!(get(&db, big).await.unwrap().pruefung.iter().any(|m| m.contains("Prüfziffer")));
    // as does a wrong IBAN of the payee account
    update_draft(&db, &actor(), big, &DraftPatch { kunde_ustidnr: Some(String::new()), ..Default::default() }).await.unwrap();
    db.execute_raw("UPDATE elager_bankkonto SET IBAN = 'DE02120300000000202052'").await.unwrap();
    assert!(get(&db, big).await.unwrap().pruefung.iter().any(|m| m.contains("Bankverbindung")));
}

#[tokio::test]
async fn bank_accounts_on_the_invoice() {
    let (_dir, db, store) = setup(true).await;
    db.execute_raw(
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge, Gueltig_Bis) VALUES \
         ('Zweitkonto', 'Zweite Beispielbank', 'DE89370400440532013000', 'COBADEFFXXX', 1, 0, 1, 2, NULL), \
         ('Altkonto', 'Alte Bank', 'DE75512108001245126199', NULL, 1, 0, 1, 3, '2020-12-31'), \
         ('Intern', 'Interne Bank', 'DE91100000000123456789', NULL, 0, 0, 1, 4, NULL), \
         ('Zu', 'Geschlossene Bank', 'DE12500105170648489890', NULL, 1, 0, 0, 5, NULL)",
    )
    .await
    .unwrap();
    // the default account comes first even with a higher Reihenfolge
    db.execute_raw("UPDATE elager_bankkonto SET Reihenfolge = 9 WHERE Bezeichnung = 'Geschäftskonto'").await.unwrap();
    let id = draft(&db, 1, vec![li("A", "1", "10")]).await;
    issue(&db, &store, &actor(), id).await.unwrap();
    let (_, bytes) = pdf(&db, &store, id).await.unwrap();
    let text = pdf_extract::extract_text_from_mem(&bytes).unwrap().replace('\u{a0}', " ");
    assert!(text.contains("Beispielbank") && text.contains("Zweite Beispielbank"), "{text}");
    for gone in ["Alte Bank", "Interne Bank", "Geschlossene Bank"] {
        assert!(!text.contains(gone), "{gone} gehört nicht auf die Rechnung");
    }
    let (xml, _) = read_pdf(&bytes);
    assert_eq!(xml.matches("<ram:IBANID>").count(), 1, "one payee account in the CII");
    assert!(xml.contains("<ram:IBANID>DE02120300000000202051</ram:IBANID>"), "the default account");
}

#[tokio::test]
async fn payment_checks() {
    let (_dir, db, store) = setup(true).await;
    let id = draft(&db, 1, vec![li("A", "1", "10")]).await;
    issue(&db, &store, &actor(), id).await.unwrap();
    let today = crate::domain::today();
    let pay = |am: Option<NaiveDate>, betrag: Option<&str>| Payment { am, betrag: betrag.map(d), ..Default::default() };
    for (p, want) in [
        (pay(None, Some("0")), "größer als 0"),
        (pay(None, Some("-10")), "größer als 0"),
        (pay(Some(today + chrono::Days::new(1)), None), "Zukunft"),
        (pay(Some(today - chrono::Days::new(1)), None), "vor dem Rechnungsdatum"),
    ] {
        let e = mark_paid(&db, &actor(), id, &p).await.unwrap_err();
        assert!(e.to_string().contains(want), "{want}: {e}");
    }
    assert_eq!(get(&db, id).await.unwrap().status, ISSUED);
    // partial payments (J1): the invoice stays open until the balance is 0
    let r = mark_paid(&db, &actor(), id, &pay(Some(today), Some("9.99"))).await.unwrap();
    assert_eq!((r.status.as_str(), r.saldo), (ISSUED, d("0.01")));
    mark_paid(&db, &actor(), id, &pay(Some(today), None)).await.unwrap();
    let inv = get(&db, id).await.unwrap();
    assert_eq!((inv.status.as_str(), inv.bezahlt_betrag, inv.saldo), (PAID, Some(d("10.00")), Some(d("0.00"))));
}

#[tokio::test]
async fn previous_year_over_the_limit_blocks() {
    let (_dir, db, store) = setup(true).await;
    let y = year() - 1;
    db.execute_raw("INSERT INTO elager_rechnung (ID, Art, Status, Kunde_Name) VALUES (500, 'Rechnung', 'Entwurf', 'Alt')").await.unwrap();
    db.execute_raw(&format!(
        "UPDATE elager_rechnung SET Status = 'ausgestellt', Nummer = 'ALT-1', Datum = '{y}-06-15', Kleinunternehmer = 1, Summe_Netto = 25000.01, Summe_Brutto = 25000.01 WHERE ID = 500"
    ))
    .await
    .unwrap();
    let id = draft(&db, 1, vec![li("A", "1", "10")]).await;
    let inv = get(&db, id).await.unwrap();
    assert!(inv.pruefung.iter().any(|m| m.contains("Vorjahr")), "{:?}", inv.pruefung);
    assert!(issue(&db, &store, &actor(), id).await.unwrap_err().to_string().contains("Vorjahr"));
    assert_eq!(last_nr(&db, "Rechnung").await, None);
}

// ---------------------------------------------------------------------------
// PostgreSQL and MariaDB (CI job "Verkaufstabellen"): issue, cancel and pay
// with the v24 snapshots, row locks and parameters instead of subselects
// ---------------------------------------------------------------------------

/// The EleLa tables a goods receipt reads and writes (part, variant, box,
/// place, movement, order line, offer), with the columns of EleLa v4 that
/// ElagER uses; automatic IDs (no `param` row needed on MariaDB).
pub(crate) fn elela_stock_tables(b: Backend) -> Vec<String> {
    let (id, dbl, ts) = match b {
        Backend::Postgres => ("ID SERIAL PRIMARY KEY", "DOUBLE PRECISION", "TIMESTAMP"),
        _ => ("ID INTEGER NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE", "DATETIME"),
    };
    let stamp = format!("AendDatum {ts}, IDGUID CHAR(38), IDGUIDT {dbl}, Geloescht INTEGER");
    let tables = ["bestellen", "bauteilbewegung", "bauteilkiste", "bauteiladr", "kiste", "bauteilvariante", "gehause", "bauteil", "tree_typ"];
    let mut v: Vec<String> = tables
        .iter()
        .map(|t| match b {
            Backend::Postgres => format!("DROP TABLE IF EXISTS {t} CASCADE"),
            _ => format!("DROP TABLE IF EXISTS {t}"),
        })
        .collect();
    v.extend([
        format!("CREATE TABLE tree_typ ({id}, ID_ID INTEGER, Foto_ID INTEGER, Bezeichnung VARCHAR(100) NOT NULL, BarFormat VARCHAR(40), Bemerkung TEXT, {stamp})"),
        format!("CREATE TABLE bauteil ({id}, tree_typ_ID INTEGER NOT NULL, Foto_ID INTEGER, Bezeichnung VARCHAR(100) NOT NULL, Beschreibung TEXT, Info VARCHAR(255), {stamp})"),
        format!("CREATE TABLE gehause ({id}, Foto_ID INTEGER, Bezeichnung VARCHAR(100) NOT NULL, SMD INTEGER, {stamp})"),
        format!(
            "CREATE TABLE bauteilvariante ({id}, Bauteil_ID INTEGER NOT NULL, Gehause_ID INTEGER, Adr_ID INTEGER, Foto_ID INTEGER, Bezeichnung VARCHAR(100), \
             ArtikelNr VARCHAR(40), SMD INTEGER NOT NULL DEFAULT 0, SMD_Text VARCHAR(50), EPreis {dbl}, VPreis {dbl}, Barcode VARCHAR(30), Art INTEGER, \
             Einheit VARCHAR(40), MengeBestellen {dbl}, Status INTEGER NOT NULL DEFAULT 0, {stamp})"
        ),
        format!("CREATE TABLE kiste ({id}, Foto_ID INTEGER, Bezeichnung VARCHAR(100) NOT NULL, Nummer INTEGER, Lagerort VARCHAR(100), Groesse VARCHAR(100), Bemerkung TEXT, Barcode VARCHAR(30), ID_ID INTEGER, Status INTEGER, {stamp})"),
        format!(
            "CREATE TABLE bauteilkiste ({id}, Bauteil_ID INTEGER NOT NULL, BauteilVariante_ID INTEGER NOT NULL, Kiste_ID INTEGER, Foto_ID INTEGER, Projekt_ID INTEGER, \
             Bezeichnung VARCHAR(100), Menge {dbl}, MengeRes {dbl}, MengeV {dbl}, MengeMin {dbl}, Status INTEGER NOT NULL DEFAULT 0, Lagernr VARCHAR(40), \
             BWare INTEGER, Bemerkung TEXT, Barcode VARCHAR(30), Einzel INTEGER, {stamp})"
        ),
        format!(
            "CREATE TABLE bauteilbewegung ({id}, Bauteil_ID INTEGER NOT NULL, BauteilVariante_ID INTEGER NOT NULL, Bestellen_ID INTEGER, Projekt_ID INTEGER, \
             ProjektPos_ID INTEGER, UserName VARCHAR(50), ComputerName VARCHAR(50), Grund VARCHAR(200), PMMenge {dbl}, Menge {dbl}, Datum {ts}, \
             BauteilKiste_ID INTEGER, Fracht VARCHAR(50), EPreis {dbl}, {stamp})"
        ),
        format!(
            "CREATE TABLE bauteiladr ({id}, Bauteil_ID INTEGER NOT NULL, Adr_ID INTEGER NOT NULL, BauteilVariante_ID INTEGER, BestellNr VARCHAR(50), \
             EPreis {dbl}, EPMenge INTEGER, VPEMenge {dbl}, DivMenge {dbl}, Rabatt {dbl}, EPreisM {dbl}, MengeEP {dbl}, {stamp})"
        ),
        format!(
            "CREATE TABLE bestellen ({id}, Bauteil_ID INTEGER, BauteilVariante_ID INTEGER, Foto_ID INTEGER, Projekt_ID INTEGER, Bezeichnung VARCHAR(100), \
             Auftrag VARCHAR(50), Menge {dbl}, Status INTEGER, SDatum DATE, Termin1 DATE, Termin2 DATE, Archiv INTEGER, Bemerkung TEXT, Info VARCHAR(255), \
             UseLief12 INTEGER, Lief_MengeVPE {dbl}, Lief_MengeVPESum {dbl}, Lager_MengeVPESum {dbl}, \
             Lief1_Adr_ID INTEGER, Lief1_BauteilAdr_ID INTEGER, Lief1_BestellNr VARCHAR(50), Lief1_MengeVPE {dbl}, Lief1_EPreis {dbl}, Lief1_GPreis {dbl}, Lief1_Rabatt {dbl}, \
             Lief2_Adr_ID INTEGER, Lief2_BauteilAdr_ID INTEGER, Lief2_BestellNr VARCHAR(50), Lief2_MengeVPE {dbl}, Lief2_EPreis {dbl}, Lief2_GPreis {dbl}, Lief2_Rabatt {dbl}, \
             Kennz INTEGER, Prio INTEGER, BauteilKiste_ID INTEGER, Fracht VARCHAR(50), {stamp})"
        ),
    ]);
    v
}

/// A database with the ElagER base, the sales tables and the few EleLa
/// columns invoices read (`adr`, `projekt`).
async fn fresh_server_db(url: String) -> Db {
    use crate::db::{ddl, ddl_ab, ddl_abgang, ddl_anlage, ddl_bank, ddl_vorkasse, ddl_datev, ddl_incoming, ddl_journal, ddl_ledger, ddl_offers, ddl_orderconf, ddl_sales, ConnectOptions};
    let db = Db::connect(ConnectOptions { url, readonly: false, create: false }).await.unwrap();
    let incoming = ddl_incoming::INCOMING_TABLES.iter().rev().chain(std::iter::once(&ddl_incoming::MAIL_TABLE));
    for t in std::iter::once(&ddl_abgang::TABLE).chain(ddl_ab::TABLES.iter().rev()).chain(ddl_vorkasse::TABLES.iter().rev()).chain(ddl_anlage::TABLES.iter().rev()).chain(ddl_orderconf::TABLES.iter().rev()).chain(ddl_bank::BANK_TABLES.iter().rev()).chain([&ddl_datev::TABLE, &ddl_ledger::TABLE]).chain(incoming).chain(ddl_journal::JOURNAL_TABLES.iter().rev()).chain(ddl_offers::OFFER_TABLES.iter().rev()).chain(ddl_sales::SALES_TABLES.iter().rev()) {
        let s = match db.backend {
            Backend::Postgres => format!("DROP TABLE IF EXISTS {t} CASCADE"),
            _ => format!("DROP TABLE IF EXISTS {t}"),
        };
        db.execute_raw(&s).await.unwrap();
    }
    ddl::run(&db, &ddl::base_statements(db.backend, &[])).await.unwrap();
    db.execute_raw(&format!(
        "DELETE FROM elager_meta WHERE name = '{}' OR name LIKE '{}%' OR name LIKE 'bankkonto%'",
        ddl_sales::VAT_SEEDED,
        ddl_sales::ACCOUNTS_SEEDED
    ))
    .await
    .unwrap();
    for t in ["adr", "projekt"] {
        db.execute_raw(&format!("DROP TABLE IF EXISTS {t}")).await.unwrap();
    }
    db.execute_raw(
        "CREATE TABLE adr (ID INTEGER NOT NULL PRIMARY KEY, Bezeichnung VARCHAR(100), Firma VARCHAR(100), Name VARCHAR(100), \
         Strasse VARCHAR(100), PLZ VARCHAR(20), Ort VARCHAR(100), Land VARCHAR(40), UsSTID VARCHAR(40), EMail VARCHAR(100), \
         KundNr VARCHAR(30), Kunde SMALLINT, Gesperrt SMALLINT, Bank VARCHAR(40), SWIFT VARCHAR(40), IBAN VARCHAR(40))",
    )
    .await
    .unwrap();
    db.execute_raw("CREATE TABLE projekt (ID INTEGER NOT NULL PRIMARY KEY, Bezeichnung VARCHAR(100))").await.unwrap();
    let probe = match db.backend {
        Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    assert!(db.locked_unless(&[], probe, &ddl_sales::statements(db.backend)).await.unwrap());
    // the cleanup triggers on adr (bank accounts, e-mail addresses; v25)
    ddl::run(&db, &ddl_sales::adr_bank_statements(db.backend)).await.unwrap();
    // the offer tables (v31)
    assert!(db.locked_unless(&[], probe, &ddl_offers::statements(db.backend)).await.unwrap());
    // the journal (v32)
    assert!(db.locked_unless(&[], probe, &ddl_journal::statements(db.backend)).await.unwrap());
    // the incoming documents (v35)
    assert!(db.locked_unless(&[], probe, &ddl_incoming::statements(db.backend)).await.unwrap());
    // the full charts (v38)
    assert!(db.locked_unless(&[], probe, &ddl_ledger::statements(db.backend)).await.unwrap());
    // the DATEV settings (v40)
    assert!(db.locked_unless(&[], probe, &ddl_datev::statements(db.backend)).await.unwrap());
    // the bank reconciliation (v41)
    assert!(db.locked_unless(&[], probe, &ddl_bank::statements(db.backend)).await.unwrap());
    // the order confirmations (v44)
    assert!(db.locked_unless(&[], probe, &ddl_orderconf::statements(db.backend)).await.unwrap());
    // the fixed assets (v47)
    assert!(db.locked_unless(&[], probe, &ddl_anlage::statements(db.backend)).await.unwrap());
    // the prepayments (v49)
    assert!(db.locked_unless(&[], probe, &ddl_vorkasse::statements(db.backend)).await.unwrap());
    // the order confirmations to customers (v50)
    assert!(db.locked_unless(&[], probe, &ddl_ab::statements(db.backend)).await.unwrap());
    // the disposals of fixed assets (v51)
    assert!(db.locked_unless(&[], probe, &ddl_abgang::statements(db.backend)).await.unwrap());
    db.reload_schema().await.unwrap();
    db
}

/// The sub-suites are boxed: their state lives on the heap, not on the test
/// thread's stack (2 MiB; one inlined state machine overflowed it).
async fn server_suite(db: &Db) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store { root: dir.path().join(DIR_NAME) };
    for sql in [
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'rechnung@example.org', '123/456/78901', 1, 14)",
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ('Geschäftskonto', 'Beispielbank', 'DE02120300000000202051', 'BYLADEM1001', 1, 1, 1, 1)",
        "INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, KundNr, Kunde) VALUES (1, 'Erika Mustermann', 'Hauptstraße 5', '54321', 'Beispielheim', 'Deutschland', 'K-7', 1)",
        "INSERT INTO projekt (ID, Bezeichnung) VALUES (40, 'Gitarrenverstärker')",
    ] {
        db.execute_raw(sql).await.unwrap();
    }
    let a = draft(db, 1, vec![li("Reparatur", "1", "120.00"), li("Arbeitszeit", "2.5", "45.00")]).await;
    let b = draft(db, 1, vec![li("Gerät", "2", "99.95")]).await;
    update_draft(db, &actor(), a, &DraftPatch { projekt_id: Some(Some(40)), ..Default::default() }).await.unwrap();
    let inv = get(db, a).await.unwrap();
    assert_eq!(inv.kunde_nr.as_deref(), Some("K-7"));
    assert_eq!(inv.summen.brutto, d("232.50"));
    // issued at the same time: the row locks give two numbers, no gap, no twin
    let who = actor();
    let (ra, rb) = tokio::join!(issue(db, &store, &who, a), issue(db, &store, &who, b));
    let (ra, rb) = (ra.unwrap(), rb.unwrap());
    let mut nums = vec![ra.nummer.clone(), rb.nummer.clone()];
    nums.sort();
    assert_eq!(nums, vec![format!("RE{}-0001", year()), format!("RE{}-0002", year())]);
    // the v24 snapshots went in with the status (one UPDATE before the lock)
    let inv = get(db, a).await.unwrap();
    assert_eq!(inv.status, ISSUED);
    assert_eq!(inv.summe_brutto, Some(d("232.50")));
    assert_eq!(inv.kunde_nr.as_deref(), Some("K-7"));
    assert_eq!(inv.projekt_id, Some(40));
    assert_eq!(inv.einleitung.as_deref(), Some(crate::domain::einvoice::default_intro(DocType::Rechnung)));
    assert!(db.execute_raw(&format!("UPDATE elager_rechnung SET Kunde_Nr = 'X' WHERE ID = {a}")).await.is_err(), "locked");
    // cancellation: own GS number, project and customer number taken over
    let s = cancel(db, &store, &actor(), a).await.unwrap();
    assert_eq!(s.nummer, format!("GS{}-0001", year()));
    assert_eq!(s.summe_brutto, d("-232.50"));
    let st = get(db, s.id).await.unwrap();
    assert_eq!((st.projekt_id, st.kunde_nr.as_deref(), st.status.as_str()), (Some(40), Some("K-7"), ISSUED));
    assert_eq!(get(db, a).await.unwrap().status, CANCELLED);
    // payment
    mark_paid(db, &actor(), b, &Payment::default()).await.unwrap();
    let inv = get(db, b).await.unwrap();
    assert_eq!((inv.status.as_str(), inv.bezahlt_betrag), (PAID, Some(d("199.90"))));
    let (_, bytes) = pdf(db, &store, b).await.unwrap();
    assert!(bytes.starts_with(b"%PDF-"));

    // e-mail (v25): addresses per purpose, sending through the stub, send log
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, EMail, Kunde) VALUES (7, 'Kunde Sieben', 'info@example.com', 1)").await.unwrap();
    Box::pin(crate::domain::address_emails::tests::suite(db)).await;
    let to = crate::domain::address_emails::AdrEmailInput { zweck: Some("rechnung".into()), email: "erika@example.com".into(), ..Default::default() };
    crate::domain::address_emails::replace(db, &actor(), 1, &[to]).await.unwrap();
    use crate::domain::invoice_mail::{self as im, Kind, SendRequest};
    let (cfg, stub) = crate::mail::Config::stub("rechnung@example.org", true);
    let req = SendRequest { art: Kind::Rechnung, confirm: true, ..Default::default() };
    let r = im::send(db, &store, Ok(cfg.clone()), &actor(), b, &req).await.unwrap();
    assert_eq!(r.an, "erika@example.com");
    assert_eq!(stub.messages().await.len(), 1);
    let (bad, _) = crate::mail::Config::stub("rechnung@example.org", false);
    assert!(im::send(db, &store, Ok(bad), &actor(), b, &SendRequest { erneut: true, ..req.clone() }).await.is_err());
    let l = im::log(db, b).await.unwrap();
    assert_eq!(l.len(), 2);
    assert!(!l[0].ok && l[0].fehler.is_some() && l[1].ok && l[1].message_id.is_some(), "{l:?}");
    let row = list(db, &Default::default()).await.unwrap().into_iter().find(|x| x.id == b).unwrap();
    assert_eq!(row.versand_anzahl, 1);
    assert!(row.versendet_am.is_some());
    assert!(db.execute_raw("UPDATE elager_rechnung_versand SET An = 'x@example.com'").await.is_err(), "append-only");
    assert!(db.execute_raw("DELETE FROM elager_rechnung_versand").await.is_err(), "append-only");
    // a draft is never sent, a paid invoice gets no reminder
    let c = draft(db, 1, vec![li("X", "1", "1")]).await;
    assert!(im::send(db, &store, Ok(cfg.clone()), &actor(), c, &req).await.unwrap_err().to_string().contains("Entwurf"));
    assert!(im::send(db, &store, Ok(cfg), &actor(), b, &SendRequest { art: Kind::Erinnerung, ..req }).await.unwrap_err().to_string().contains("bezahlt"));

    // purchase orders to suppliers (v27): numbers, locks, sending
    Box::pin(crate::domain::purchase_order::tests::server_suite(db, &store)).await;

    // offers on kosten/kostenpos (v31): drafts, locks, versions, invoice, sending
    Box::pin(crate::domain::offer::tests::server_suite(db, &store)).await;
    Box::pin(crate::domain::customer_ab::tests::server_suite(db, &store)).await;

    // the journal (v32): immutable, balances, backfill
    Box::pin(crate::domain::journal::tests::server_suite(db, &store)).await;

    // the incoming documents (v35): no booking before the release, locks, creditors, balances
    Box::pin(crate::domain::incoming::tests::server_suite(db)).await;

    // the result per project: revenue less expense from the journal
    Box::pin(crate::domain::projectresult::tests::server_suite(db, &store)).await;

    // own receipts and contributions in kind (v37): PDF, attachments, release
    Box::pin(crate::domain::ownreceipt::tests::server_suite(db, &store)).await;
    // v53: late proofs on released documents, append-only, invalid mark
    Box::pin(crate::domain::receiptproof::tests::server_suite(db, &store)).await;

    // J3 (v38): chart, manual bookings, sheet, trial balance, EÜR, period lock
    Box::pin(crate::domain::ledger::tests::server_suite(db, &store)).await;

    // open points 10, 11, 14, 19 (v39): refunds, credit notes, over-payment, manual bookings per project
    Box::pin(crate::domain::journal::refund_tests::server_suite(db, &store)).await;

    // J5 (v40): the DATEV export
    Box::pin(crate::domain::datev::tests::server_suite(db)).await;

    // J4 (v41): the bank reconciliation
    Box::pin(crate::domain::bank::tests::server_suite(db, &store)).await;

    // v43: goods received not invoiced (WE/RE)
    Box::pin(crate::domain::we_re::tests::server_suite(db)).await;

    // v44: order confirmations (uses the bestellen tables of the purchase order suite)
    Box::pin(crate::domain::orderconf::tests::server_suite(db)).await;

    // v47: fixed assets and the yearly depreciation run
    Box::pin(crate::domain::fixedassets::tests::server_suite(db, &store)).await;

    // v51: disposals of fixed assets (sale by invoice and directly, scrapping, loss, withdrawal)
    Box::pin(crate::domain::disposal::tests::server_suite(db, &store)).await;

    // v48: the chart administration (rename, own accounts, deactivate, sync, CSV)
    Box::pin(crate::domain::chart::tests::server_suite(db)).await;
    // v49: prepayments to suppliers (Vorkasse), 60-character texts with multibyte names
    Box::pin(crate::domain::prepayment::tests::server_suite(db)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invoices_postgres() {
    let Some(url) = std::env::var("ELAGER_TEST_SALES_PG_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(std::env::var_os("ELAGER_TEST_SALES_REQUIRED").is_none(), "ELAGER_TEST_SALES_PG_URL fehlt, ELAGER_TEST_SALES_REQUIRED ist gesetzt");
        return;
    };
    Box::pin(server_suite(&fresh_server_db(url).await)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invoices_mysql() {
    let Some(url) = std::env::var("ELAGER_TEST_SALES_MYSQL_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(std::env::var_os("ELAGER_TEST_SALES_REQUIRED").is_none(), "ELAGER_TEST_SALES_MYSQL_URL fehlt, ELAGER_TEST_SALES_REQUIRED ist gesetzt");
        return;
    };
    Box::pin(server_suite(&fresh_server_db(url).await)).await;
}
