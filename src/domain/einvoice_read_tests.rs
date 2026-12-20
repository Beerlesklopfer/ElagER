// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Prefill from e-invoices (J2): a ZUGFeRD PDF made by ElagER's own invoice
//! output, XRechnung CII and UBL as pure XML, a PDF without XML, hostile XML.
//! Invented data only.

use super::*;
use crate::domain::einvoice::{self, Bank, Doc, DocType, Line, Party};

pub(crate) fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn line(nr: i64, menge: &str, preis: &str, kat: &str, satz: &str) -> Line {
    Line { nr, bezeichnung: format!("Position {nr}"), beschreibung: String::new(), menge: d(menge), einheit: "C62".into(), einzelpreis: d(preis), kategorie: kat.into(), satz: d(satz) }
}

/// An invoice of an invented supplier (regular taxation, 19 % and 7 %) to us.
pub(crate) fn supplier_doc() -> Doc {
    let date = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
    Doc {
        art: DocType::Rechnung,
        nummer: "R-4711".into(),
        datum: date,
        leistung_von: date,
        leistung_bis: None,
        faellig: Some(NaiveDate::from_ymd_opt(2026, 12, 24).unwrap()),
        waehrung: "EUR".into(),
        verkaeufer: Party {
            name: "Bauteile Versand GmbH".into(),
            strasse: "Lagerstraße 3".into(),
            plz: "26789".into(),
            ort: "Leer".into(),
            land: "DE".into(),
            ustidnr: "DE 123456789".into(),
            ..Default::default()
        },
        banken: vec![Bank { name: "Beispielbank".into(), inhaber: "Bauteile Versand".into(), iban: "DE89 3704 0044 0532 0130 00".into(), bic: String::new() }],
        kaeufer: Party { name: "Musterwerkstatt Elektronik".into(), strasse: "Beispielweg 1".into(), plz: "12345".into(), ort: "Musterstadt".into(), land: "DE".into(), ..Default::default() },
        kleinunternehmer: false,
        positionen: vec![line(1, "10", "1.00", "S", "19"), line(2, "1", "10.00", "S", "7")],
        bezug: None,
        projekt: None,
        einleitung: einvoice::default_intro(DocType::Rechnung).into(),
        angebot: None,
        auftrag: None,
        kontakt: None,
        ansprechpartner: None,
    }
}

/// The fields `supplier_doc` must give.
fn assert_supplier(r: &Read) {
    assert_eq!(r.nummer.as_deref(), Some("R-4711"));
    assert_eq!(r.datum, NaiveDate::from_ymd_opt(2026, 12, 10));
    assert_eq!(r.faellig, NaiveDate::from_ymd_opt(2026, 12, 24));
    assert_eq!(r.lieferant_name.as_deref(), Some("Bauteile Versand GmbH"));
    assert_eq!(r.lieferant_ustid.as_deref(), Some("DE123456789"));
    assert_eq!(r.lieferant_iban.as_deref(), Some("DE89370400440532013000"));
    assert_eq!((r.lieferant_plz.as_deref(), r.lieferant_ort.as_deref()), (Some("26789"), Some("Leer")));
    assert_eq!((r.netto_19, r.ust_19), (Some(d("10.00")), Some(d("1.90"))));
    assert_eq!((r.netto_7, r.ust_7), (Some(d("10.00")), Some(d("0.70"))));
    assert_eq!(r.netto_0, None);
    assert_eq!(r.brutto, Some(d("22.60")));
    assert_eq!(r.waehrung.as_deref(), Some("EUR"));
    assert!(r.hinweise.is_empty(), "{:?}", r.hinweise);
}

#[test]
fn xrechnung_cii_prefills() {
    let xml = einvoice::cii_xml(&supplier_doc());
    let r = read("rechnung.xml", xml.as_bytes());
    assert_eq!(r.format, FMT_CII);
    assert_eq!(r.syntax.as_deref(), Some("cii"));
    assert_eq!(r.typ.as_deref(), Some("380"));
    assert_supplier(&r);
}

/// The ZUGFeRD PDF exactly as ElagER issues it (PDF/A-3 with factur-x.xml).
pub(crate) fn zugferd_pdf() -> Vec<u8> {
    let doc = supplier_doc();
    let p = crate::domain::invoicepdf::render(crate::domain::invoicepdf::DEFAULT_TEMPLATE, &einvoice::template_data(&doc), &einvoice::cii_xml(&doc), None, doc.datum).unwrap();
    assert!(p.starts_with(b"%PDF"));
    p
}

/// A PDF without XML (ElagER's plain output of the same document).
pub(crate) fn plain_pdf() -> Vec<u8> {
    let doc = supplier_doc();
    crate::domain::invoicepdf::render_plain(crate::domain::invoicepdf::DEFAULT_TEMPLATE, &einvoice::template_data(&doc), None, doc.datum).unwrap()
}

/// A small business has a tax number, no VAT id: the seller's tax number is
/// read as well (CII scheme FC, UBL tax scheme other than VAT) – the IMAP
/// fetch recognises own invoices by it.
#[test]
fn seller_tax_number_is_read() {
    let mut doc = supplier_doc();
    doc.verkaeufer.ustidnr = String::new();
    doc.verkaeufer.steuernummer = "123/456/78901".into();
    let r = read("rechnung.xml", einvoice::cii_xml(&doc).as_bytes());
    assert_eq!((r.lieferant_ustid.as_deref(), r.lieferant_steuernr.as_deref()), (None, Some("123/456/78901")));
    let ubl = UBL.replace("<cbc:CompanyID>DE987654321</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID>", "<cbc:CompanyID>123/456/78901</cbc:CompanyID><cac:TaxScheme><cbc:ID>FC</cbc:ID>");
    let r = read("rechnung.xml", ubl.as_bytes());
    assert_eq!((r.lieferant_ustid.as_deref(), r.lieferant_steuernr.as_deref()), (None, Some("123/456/78901")));
    assert_eq!(read("rechnung.xml", UBL.as_bytes()).lieferant_steuernr, None);
}

#[test]
fn zugferd_pdf_prefills_from_the_embedded_xml() {
    let r = read("R-4711.pdf", &zugferd_pdf());
    assert_eq!(r.format, FMT_ZUGFERD);
    assert_supplier(&r);
}

#[test]
fn plain_pdf_gives_the_format_only() {
    let r = read("scan.pdf", &plain_pdf());
    assert_eq!(r.format, FMT_PDF);
    assert_eq!((r.nummer.as_ref(), r.brutto), (None, None));
    assert!(r.hinweise.is_empty(), "{:?}", r.hinweise);
    // broken PDF: a hint, no panic
    let r = read("kaputt.pdf", b"%PDF-1.7\n1 0 obj << /Type /EmbeddedFile >> stream\nxx");
    assert_eq!(r.format, FMT_PDF);
    // pictures and other files
    assert_eq!(read("beleg.jpg", &[0xFF, 0xD8, 0xFF, 0xE0]).format, FMT_IMAGE);
    assert_eq!(read("notiz.txt", b"Quittung").format, FMT_OTHER);
}

/// An XRechnung in UBL syntax (small business supplier, credit transfer).
pub(crate) const UBL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<ubl:Invoice xmlns:ubl="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2"
  xmlns:cac="urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2"
  xmlns:cbc="urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2">
  <cbc:CustomizationID>urn:cen.eu:en16931:2017#compliant#urn:xeinkauf.de:kosit:xrechnung_3.0</cbc:CustomizationID>
  <cbc:ID>2026-0815</cbc:ID>
  <cbc:IssueDate>2026-12-01</cbc:IssueDate>
  <cbc:DueDate>2026-12-15</cbc:DueDate>
  <cbc:InvoiceTypeCode>380</cbc:InvoiceTypeCode>
  <cbc:DocumentCurrencyCode>EUR</cbc:DocumentCurrencyCode>
  <cac:OrderReference><cbc:ID>BE2026-0003</cbc:ID></cac:OrderReference>
  <cac:AccountingSupplierParty><cac:Party>
    <cac:PartyName><cbc:Name>Leiterplatten Schmidt</cbc:Name></cac:PartyName>
    <cac:PostalAddress><cbc:StreetName>Ätzweg 7</cbc:StreetName><cbc:CityName>Köln</cbc:CityName><cbc:PostalZone>50667</cbc:PostalZone>
      <cac:Country><cbc:IdentificationCode>DE</cbc:IdentificationCode></cac:Country></cac:PostalAddress>
    <cac:PartyTaxScheme><cbc:CompanyID>DE987654321</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:PartyTaxScheme>
  </cac:Party></cac:AccountingSupplierParty>
  <cac:PaymentMeans><cbc:PaymentMeansCode>58</cbc:PaymentMeansCode>
    <cac:PayeeFinancialAccount><cbc:ID>DE02 1203 0000 0000 2020 51</cbc:ID></cac:PayeeFinancialAccount></cac:PaymentMeans>
  <cac:TaxTotal><cbc:TaxAmount currencyID="EUR">9.50</cbc:TaxAmount>
    <cac:TaxSubtotal><cbc:TaxableAmount currencyID="EUR">50.00</cbc:TaxableAmount><cbc:TaxAmount currencyID="EUR">9.50</cbc:TaxAmount>
      <cac:TaxCategory><cbc:ID>S</cbc:ID><cbc:Percent>19</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>
    <cac:TaxSubtotal><cbc:TaxableAmount currencyID="EUR">4.90</cbc:TaxableAmount><cbc:TaxAmount currencyID="EUR">0.00</cbc:TaxAmount>
      <cac:TaxCategory><cbc:ID>Z</cbc:ID><cbc:Percent>0</cbc:Percent><cac:TaxScheme><cbc:ID>VAT</cbc:ID></cac:TaxScheme></cac:TaxCategory></cac:TaxSubtotal>
  </cac:TaxTotal>
  <cac:LegalMonetaryTotal><cbc:LineExtensionAmount currencyID="EUR">54.90</cbc:LineExtensionAmount>
    <cbc:TaxExclusiveAmount currencyID="EUR">54.90</cbc:TaxExclusiveAmount><cbc:TaxInclusiveAmount currencyID="EUR">64.40</cbc:TaxInclusiveAmount>
    <cbc:PayableAmount currencyID="EUR">64.40</cbc:PayableAmount></cac:LegalMonetaryTotal>
</ubl:Invoice>"#;

#[test]
fn xrechnung_ubl_prefills() {
    let r = read("xrechnung.xml", UBL.as_bytes());
    assert_eq!(r.format, FMT_UBL);
    assert_eq!(r.nummer.as_deref(), Some("2026-0815"));
    assert_eq!(r.datum, NaiveDate::from_ymd_opt(2026, 12, 1));
    assert_eq!(r.faellig, NaiveDate::from_ymd_opt(2026, 12, 15));
    assert_eq!(r.lieferant_name.as_deref(), Some("Leiterplatten Schmidt"));
    assert_eq!(r.lieferant_strasse.as_deref(), Some("Ätzweg 7"));
    assert_eq!(r.lieferant_ustid.as_deref(), Some("DE987654321"));
    assert_eq!(r.lieferant_iban.as_deref(), Some("DE02120300000000202051"));
    assert_eq!(r.bestellung.as_deref(), Some("BE2026-0003"));
    assert_eq!((r.netto_19, r.ust_19, r.netto_0), (Some(d("50.00")), Some(d("9.50")), Some(d("4.90"))));
    assert_eq!(r.brutto, Some(d("64.40")));
    assert!(r.hinweise.is_empty(), "{:?}", r.hinweise);
}

#[test]
fn credit_notes_odd_rates_and_currencies_are_flagged() {
    let x = UBL.replace("<cbc:InvoiceTypeCode>380", "<cbc:InvoiceTypeCode>381").replace("<cbc:Percent>19<", "<cbc:Percent>16<").replace(">EUR</cbc:DocumentCurrencyCode>", ">USD</cbc:DocumentCurrencyCode>");
    let r = read("x.xml", x.as_bytes());
    let all = r.hinweise.join(" | ");
    assert!(all.contains("381") && all.contains("16 %") && all.contains("USD") && all.contains("weicht"), "{all}");
    assert_eq!(r.netto_19, None);
}

#[test]
fn hostile_xml_is_refused() {
    // entities need a DTD: refused before anything is expanded or fetched
    let xxe = r#"<?xml version="1.0"?><!DOCTYPE r [<!ENTITY x SYSTEM "file:///etc/passwd">]><Invoice><ID>&x;</ID></Invoice>"#;
    let r = read("x.xml", xxe.as_bytes());
    assert_eq!(r.format, FMT_XML);
    assert!(r.nummer.is_none() && r.hinweise.iter().any(|h| h.contains("nicht lesbar")), "{r:?}");
    let laughs = format!(r#"<!DOCTYPE r [<!ENTITY a "{}">]><r>&a;</r>"#, "x".repeat(10));
    assert!(parse_xml(laughs.as_bytes()).is_err());
    // too large
    let big = format!("<r>{}</r>", " ".repeat(MAX_XML));
    assert!(parse_xml(big.as_bytes()).unwrap_err().contains("MB"));
    // XML, but no invoice
    assert_eq!(parse_xml(b"<html><body/></html>").unwrap(), None);
    assert_eq!(read("a.xml", b"<html/>").format, FMT_XML);
}

/// A compressed stream object that inflates to `mb` MiB of zeros (a bomb),
/// with the given dictionary entries.
pub(crate) fn bomb_object(nr: u32, dict: &str, compressed: &[u8]) -> Vec<u8> {
    let mut o = format!("{nr} 0 obj\n<< {dict} /Filter /FlateDecode /Length {} >>\nstream\n", compressed.len()).into_bytes();
    o.extend_from_slice(compressed);
    o.extend_from_slice(b"\nendstream\nendobj\n");
    o
}

/// `mb` MiB of zeros, zlib-compressed (about 1 KB per MiB).
pub(crate) fn zeros(mb: usize) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    let chunk = vec![0u8; 1 << 20];
    for _ in 0..mb {
        z.write_all(&chunk).unwrap();
    }
    z.finish().unwrap()
}

/// A PDF of compression bombs: an object stream and many embedded files
/// that each inflate to 256 MiB. Reading inflates at most the budget and
/// never loads the object stream (before: lopdf inflated it unbounded and
/// the process died of OOM).
pub(crate) fn bomb_pdf() -> Vec<u8> {
    let z = zeros(256);
    let mut p = b"%PDF-1.7\n".to_vec();
    p.extend(bomb_object(1, "/Type /ObjStm /N 1 /First 0", &z));
    for i in 0..40 {
        p.extend(bomb_object(2 + i, "/Type /EmbeddedFile /Subtype /text#2Fxml", &z));
    }
    p.extend_from_slice(b"trailer\n<< /Size 42 >>\n%%EOF\n");
    p
}

#[test]
fn compression_bombs_cost_at_most_the_budget() {
    let pdf = bomb_pdf();
    assert!(pdf.len() < 16 << 20, "{}", pdf.len());
    let r = read("bombe.pdf", &pdf);
    assert_eq!(r.format, FMT_PDF);
    assert_eq!((r.nummer.as_ref(), r.brutto), (None, None));
    // nothing found, nothing kept
    assert!(embedded_xml(&pdf).unwrap().is_empty());
    // a real ZUGFeRD invoice with bombs appended is still read
    let mut z = zugferd_pdf();
    z.extend(bomb_object(9001, "/Type /ObjStm /N 1 /First 0", &zeros(64)));
    let r = read("R-4711.pdf", &z);
    assert_eq!(r.format, FMT_ZUGFERD);
    assert_supplier(&r);
}
