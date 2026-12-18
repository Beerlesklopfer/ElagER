// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reading incoming e-invoices (phase J2, `domain::incoming`): what a supplier
//! invoice says, for prefilling an incoming document. The user checks it;
//! nothing here books or decides.
//!
//! * ZUGFeRD / Factur-X PDF: the embedded XML (`/Type /EmbeddedFile` stream,
//!   FlateDecode or plain) that is a CII invoice (`CrossIndustryInvoice`) or
//!   a UBL one.
//! * XRechnung as pure XML: CII (`rsm:CrossIndustryInvoice`) or UBL
//!   (`Invoice`, `CreditNote`).
//! * Anything else (a PDF without XML, a picture): format only, no fields.
//!
//! Safety: the XML parser refuses every DTD (no entities, no external
//! references, no "billion laughs"), XML and embedded files are limited in
//! size ([`MAX_XML`]), the node count is limited, the PDF parser runs under
//! `catch_unwind` (lopdf panics on some broken files) and a compressed
//! stream is inflated only up to [`MAX_XML`] bytes.
//!
//! Elements are matched by their local name, so any namespace prefix works.

use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;
use std::io::Read as _;
use std::str::FromStr;

/// Largest XML read (also an embedded one, after inflating).
pub const MAX_XML: usize = 5 * 1024 * 1024;
/// Most nodes of an XML document.
const MAX_NODES: u32 = 200_000;

/// What was recognised in a file.
pub const FMT_PDF: &str = "pdf";
pub const FMT_ZUGFERD: &str = "zugferd";
pub const FMT_CII: &str = "xrechnung_cii";
pub const FMT_UBL: &str = "xrechnung_ubl";
pub const FMT_XML: &str = "xml";
pub const FMT_IMAGE: &str = "bild";
pub const FMT_OTHER: &str = "andere";

/// What an invoice says (all optional: the user completes it).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Read {
    /// FMT_*
    pub format: String,
    /// the syntax of the XML: `cii` or `ubl` (None without XML)
    pub syntax: Option<String>,
    /// UNTDID 1001: 380 invoice, 381 credit note …
    pub typ: Option<String>,
    pub nummer: Option<String>,
    pub datum: Option<NaiveDate>,
    pub faellig: Option<NaiveDate>,
    pub waehrung: Option<String>,
    pub lieferant_name: Option<String>,
    pub lieferant_strasse: Option<String>,
    pub lieferant_plz: Option<String>,
    pub lieferant_ort: Option<String>,
    pub lieferant_land: Option<String>,
    pub lieferant_ustid: Option<String>,
    pub lieferant_iban: Option<String>,
    /// the buyer's order reference (BT-13): our purchase order number
    pub bestellung: Option<String>,
    pub brutto: Option<Decimal>,
    pub netto_19: Option<Decimal>,
    pub ust_19: Option<Decimal>,
    pub netto_7: Option<Decimal>,
    pub ust_7: Option<Decimal>,
    pub netto_0: Option<Decimal>,
    /// things the user should look at
    pub hinweise: Vec<String>,
}

/// Reads `bytes` named `name`: the format and, for an e-invoice, its fields.
pub fn read(name: &str, bytes: &[u8]) -> Read {
    let lower = name.to_ascii_lowercase();
    let head: Vec<u8> = bytes.iter().copied().skip_while(|b| b.is_ascii_whitespace() || *b == 0xEF || *b == 0xBB || *b == 0xBF).take(5).collect();
    if bytes.starts_with(b"%PDF") || (lower.ends_with(".pdf") && bytes.windows(4).take(1024).any(|w| w == b"%PDF")) {
        return read_pdf(bytes);
    }
    if head.starts_with(b"<") || lower.ends_with(".xml") {
        return read_xml_file(bytes);
    }
    let image = bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || bytes.starts_with(b"\x89PNG") || [".jpg", ".jpeg", ".png", ".heic", ".webp"].iter().any(|e| lower.ends_with(e));
    Read { format: if image { FMT_IMAGE } else { FMT_OTHER }.into(), ..Default::default() }
}

fn read_xml_file(bytes: &[u8]) -> Read {
    match parse_xml(bytes) {
        Ok(Some(mut r)) => {
            r.format = if r.syntax.as_deref() == Some("ubl") { FMT_UBL } else { FMT_CII }.into();
            r
        }
        Ok(None) => Read { format: FMT_XML.into(), hinweise: vec!["XML ist weder eine CII- noch eine UBL-Rechnung: Felder von Hand ausfüllen".into()], ..Default::default() },
        Err(e) => Read { format: FMT_XML.into(), hinweise: vec![format!("XML nicht lesbar: {e}")], ..Default::default() },
    }
}

fn read_pdf(bytes: &[u8]) -> Read {
    let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| embedded_xml(bytes)));
    let mut out = Read { format: FMT_PDF.into(), ..Default::default() };
    match found {
        Ok(Ok(xmls)) => {
            let mut last_err = None;
            for x in xmls {
                match parse_xml(&x) {
                    Ok(Some(mut r)) => {
                        r.format = FMT_ZUGFERD.into();
                        return r;
                    }
                    Ok(None) => {}
                    Err(e) => last_err = Some(e),
                }
            }
            if let Some(e) = last_err {
                out.hinweise.push(format!("Eingebettetes XML nicht lesbar: {e}"));
            }
        }
        Ok(Err(e)) => out.hinweise.push(format!("PDF nicht lesbar ({e}): Felder von Hand ausfüllen")),
        Err(_) => out.hinweise.push("PDF nicht lesbar: Felder von Hand ausfüllen".into()),
    }
    out
}

/// The embedded files of a PDF that look like XML (inflated, each at most [`MAX_XML`]).
fn embedded_xml(bytes: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    use pdf_extract::{Document, Object};
    let doc = Document::load_mem(bytes).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for obj in doc.objects.values() {
        let Object::Stream(s) = obj else { continue };
        let ty = s.dict.get(b"Type").and_then(Object::as_name).ok();
        if ty != Some(b"EmbeddedFile".as_slice()) {
            continue;
        }
        let filters: Vec<Vec<u8>> = s.filters().map(|f| f.into_iter().map(<[u8]>::to_vec).collect()).unwrap_or_default();
        let data = match filters.as_slice() {
            [] => s.content.iter().copied().take(MAX_XML + 1).collect::<Vec<u8>>(),
            [f] if f.as_slice() == b"FlateDecode" => {
                let mut v = Vec::new();
                if flate2::read::ZlibDecoder::new(s.content.as_slice()).take(MAX_XML as u64 + 1).read_to_end(&mut v).is_err() {
                    continue;
                }
                v
            }
            _ => continue,
        };
        if data.len() > MAX_XML {
            continue;
        }
        let start: Vec<u8> = data.iter().copied().skip_while(|b| b.is_ascii_whitespace() || *b == 0xEF || *b == 0xBB || *b == 0xBF).take(1).collect();
        if start == b"<" {
            out.push(data);
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// XML
// ---------------------------------------------------------------------------

type Node<'a, 'i> = roxmltree::Node<'a, 'i>;

fn children<'a, 'i>(n: Node<'a, 'i>, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> + 'a {
    n.children().filter(move |c| c.is_element() && c.tag_name().name() == name)
}

/// The first element along `path` (local names) below `n`.
fn at<'a, 'i>(n: Node<'a, 'i>, path: &[&str]) -> Option<Node<'a, 'i>> {
    let mut cur = n;
    for p in path {
        cur = cur.children().find(|c| c.is_element() && c.tag_name().name() == *p)?;
    }
    Some(cur)
}

/// The trimmed text of the element along `path` (None when empty).
fn txt(n: Node, path: &[&str]) -> Option<String> {
    at(n, path).and_then(|e| e.text()).map(|t| t.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty())
}

fn amount(n: Node, path: &[&str]) -> Option<Decimal> {
    txt(n, path).and_then(|t| Decimal::from_str(t.trim()).ok()).map(|d| crate::domain::einvoice::round2(d))
}

/// `20261218` (CII format 102) or `2026-12-18`.
fn date_of(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    NaiveDate::parse_from_str(s, "%Y%m%d").ok().or_else(|| NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok())
}

/// Parses an XML invoice: Ok(None) when it is XML but no CII/UBL invoice.
pub fn parse_xml(bytes: &[u8]) -> Result<Option<Read>, String> {
    if bytes.len() > MAX_XML {
        return Err(format!("größer als {} MB", MAX_XML >> 20));
    }
    let text = std::str::from_utf8(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)).map_err(|_| "kein UTF-8".to_string())?;
    let opt = roxmltree::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(text, opt).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    Ok(match root.tag_name().name() {
        "CrossIndustryInvoice" => Some(cii(root)),
        "Invoice" | "CreditNote" => Some(ubl(root)),
        _ => None,
    })
}

/// Adds one VAT group (category, rate, basis, tax) to the fields.
fn vat_group(r: &mut Read, cat: Option<&str>, rate: Option<Decimal>, basis: Option<Decimal>, tax: Option<Decimal>) {
    let basis = basis.unwrap_or_default();
    let tax = tax.unwrap_or_default();
    let add = |slot: &mut Option<Decimal>, v: Decimal| *slot = Some(slot.unwrap_or_default() + v);
    let rate = rate.map(|r| r.normalize());
    match (cat.unwrap_or("S"), rate) {
        ("S", Some(x)) if x == Decimal::from(19) => {
            add(&mut r.netto_19, basis);
            add(&mut r.ust_19, tax);
        }
        ("S", Some(x)) if x == Decimal::from(7) => {
            add(&mut r.netto_7, basis);
            add(&mut r.ust_7, tax);
        }
        (_, Some(x)) if x.is_zero() && tax.is_zero() => add(&mut r.netto_0, basis),
        (c, x) => r.hinweise.push(format!(
            "Steuersatz {} (Kategorie {c}) ist nicht vorgesehen (nur 19 %, 7 %, 0 %): Beträge prüfen",
            x.map(|x| format!("{x} %")).unwrap_or_else(|| "?".into())
        )),
    }
}

fn finish(r: &mut Read) {
    if let Some(t) = r.typ.as_deref() {
        if !matches!(t, "380" | "326" | "384" | "389" | "875" | "876" | "877") {
            r.hinweise.push(format!("Belegart {t} ist keine Rechnung (381 = Gutschrift): nicht als Ausgabe freigeben, ohne es zu prüfen"));
        }
    }
    if let Some(w) = r.waehrung.as_deref() {
        if w != "EUR" {
            r.hinweise.push(format!("Währung {w}: ElageR bucht nur in Euro, Betrag in EUR eintragen"));
        }
    }
    if let (Some(b), n19, u19, n7, u7, n0) = (r.brutto, r.netto_19, r.ust_19, r.netto_7, r.ust_7, r.netto_0) {
        let parts = [n19, u19, n7, u7, n0];
        if parts.iter().any(Option::is_some) {
            let sum: Decimal = parts.iter().map(|x| x.unwrap_or_default()).sum();
            if sum != b {
                r.hinweise.push(format!("Summe der Steuergruppen ({sum}) weicht vom Rechnungsbetrag ({b}) ab: prüfen"));
            }
        }
    }
    if let Some(i) = r.lieferant_iban.as_mut() {
        *i = i.replace(' ', "").to_uppercase();
    }
    if let Some(u) = r.lieferant_ustid.as_mut() {
        *u = u.replace(' ', "").to_uppercase();
    }
}

/// UN/CEFACT Cross Industry Invoice (ZUGFeRD, Factur-X, XRechnung CII).
fn cii(root: Node) -> Read {
    let mut r = Read { syntax: Some("cii".into()), ..Default::default() };
    if let Some(d) = at(root, &["ExchangedDocument"]) {
        r.nummer = txt(d, &["ID"]);
        r.typ = txt(d, &["TypeCode"]);
        r.datum = txt(d, &["IssueDateTime", "DateTimeString"]).and_then(|s| date_of(&s));
    }
    let Some(tx) = at(root, &["SupplyChainTradeTransaction"]) else { return r };
    if let Some(ag) = at(tx, &["ApplicableHeaderTradeAgreement"]) {
        if let Some(s) = at(ag, &["SellerTradeParty"]) {
            r.lieferant_name = txt(s, &["Name"]);
            r.lieferant_strasse = txt(s, &["PostalTradeAddress", "LineOne"]);
            r.lieferant_plz = txt(s, &["PostalTradeAddress", "PostcodeCode"]);
            r.lieferant_ort = txt(s, &["PostalTradeAddress", "CityName"]);
            r.lieferant_land = txt(s, &["PostalTradeAddress", "CountryID"]);
            r.lieferant_ustid = children(s, "SpecifiedTaxRegistration")
                .filter_map(|t| at(t, &["ID"]))
                .find(|i| i.attribute("schemeID") == Some("VA"))
                .and_then(|i| i.text())
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty());
        }
        r.bestellung = txt(ag, &["BuyerOrderReferencedDocument", "IssuerAssignedID"]);
    }
    if let Some(st) = at(tx, &["ApplicableHeaderTradeSettlement"]) {
        r.waehrung = txt(st, &["InvoiceCurrencyCode"]);
        r.lieferant_iban = children(st, "SpecifiedTradeSettlementPaymentMeans").find_map(|m| txt(m, &["PayeePartyCreditorFinancialAccount", "IBANID"]));
        for t in children(st, "ApplicableTradeTax") {
            let cat = txt(t, &["CategoryCode"]);
            vat_group(&mut r, cat.as_deref(), amount(t, &["RateApplicablePercent"]), amount(t, &["BasisAmount"]), amount(t, &["CalculatedAmount"]));
        }
        r.faellig = children(st, "SpecifiedTradePaymentTerms").find_map(|p| txt(p, &["DueDateDateTime", "DateTimeString"])).and_then(|s| date_of(&s));
        if let Some(m) = at(st, &["SpecifiedTradeSettlementHeaderMonetarySummation"]) {
            r.brutto = amount(m, &["GrandTotalAmount"]);
        }
    }
    finish(&mut r);
    r
}

/// OASIS UBL 2.1 Invoice / CreditNote (XRechnung UBL, Peppol BIS).
fn ubl(root: Node) -> Read {
    let mut r = Read { syntax: Some("ubl".into()), ..Default::default() };
    r.nummer = txt(root, &["ID"]);
    r.typ = txt(root, &["InvoiceTypeCode"]).or_else(|| txt(root, &["CreditNoteTypeCode"])).or_else(|| (root.tag_name().name() == "CreditNote").then(|| "381".into()));
    r.datum = txt(root, &["IssueDate"]).and_then(|s| date_of(&s));
    r.faellig = txt(root, &["DueDate"]).or_else(|| txt(root, &["PaymentMeans", "PaymentDueDate"])).and_then(|s| date_of(&s));
    r.waehrung = txt(root, &["DocumentCurrencyCode"]);
    r.bestellung = txt(root, &["OrderReference", "ID"]);
    if let Some(p) = at(root, &["AccountingSupplierParty", "Party"]) {
        r.lieferant_name = txt(p, &["PartyName", "Name"]).or_else(|| txt(p, &["PartyLegalEntity", "RegistrationName"]));
        r.lieferant_strasse = txt(p, &["PostalAddress", "StreetName"]);
        r.lieferant_plz = txt(p, &["PostalAddress", "PostalZone"]);
        r.lieferant_ort = txt(p, &["PostalAddress", "CityName"]);
        r.lieferant_land = txt(p, &["PostalAddress", "Country", "IdentificationCode"]);
        r.lieferant_ustid = children(p, "PartyTaxScheme").find(|t| txt(*t, &["TaxScheme", "ID"]).as_deref() == Some("VAT")).and_then(|t| txt(t, &["CompanyID"]));
    }
    r.lieferant_iban = children(root, "PaymentMeans").find_map(|m| txt(m, &["PayeeFinancialAccount", "ID"]));
    for tt in children(root, "TaxTotal") {
        for s in children(tt, "TaxSubtotal") {
            let cat = at(s, &["TaxCategory"]);
            let code = cat.and_then(|c| txt(c, &["ID"]));
            let rate = cat.and_then(|c| amount(c, &["Percent"]));
            vat_group(&mut r, code.as_deref(), rate, amount(s, &["TaxableAmount"]), amount(s, &["TaxAmount"]));
        }
    }
    r.brutto = amount(root, &["LegalMonetaryTotal", "TaxInclusiveAmount"]);
    finish(&mut r);
    r
}

#[cfg(test)]
#[path = "einvoice_read_tests.rs"]
pub(crate) mod tests;
