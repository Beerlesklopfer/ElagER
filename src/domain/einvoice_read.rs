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
//! size ([`MAX_XML`]), the node count is limited. A PDF is never loaded
//! with a full parser: its raw bytes are scanned for embedded-file streams,
//! each inflated only up to [`MAX_XML`] bytes and all together up to
//! [`MAX_INFLATED`] (a compression bomb, also in an object stream, costs no
//! more); the scan runs under `catch_unwind`. Callers on the async runtime
//! run [`read`] in `spawn_blocking`.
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
    /// the seller's tax number (BT-32, CII scheme FC; a small business has no VAT id)
    pub lieferant_steuernr: Option<String>,
    /// the buyer's order reference (BT-13): our purchase order number
    pub bestellung: Option<String>,
    /// the supplier's own order number (only read from scans, `crate::belegocr`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lieferant_auftrag: Option<String>,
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

/// Most streams of a PDF looked at.
const MAX_STREAMS: usize = 20_000;
/// Most embedded-file candidates inflated per PDF.
const MAX_CANDIDATES: usize = 16;
/// All bytes inflated for one PDF together.
const MAX_INFLATED: usize = 4 * MAX_XML;
/// Bytes before `stream` searched for the object's dictionary.
const DICT_WINDOW: usize = 4096;

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

/// A direct `/Length n` of a stream dictionary (None when missing or indirect).
fn direct_length(dict: &[u8]) -> Option<usize> {
    let p = rfind(dict, b"/Length")? + 7;
    let rest = &dict[p..];
    let rest = &rest[rest.iter().position(|b| !b.is_ascii_whitespace())?..];
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let n: usize = std::str::from_utf8(&rest[..digits]).ok()?.parse().ok()?;
    // `12 0 R`: an indirect length
    let after = &rest[digits..];
    let t: Vec<&[u8]> = after.split(|b| b.is_ascii_whitespace()).filter(|x| !x.is_empty()).take(2).collect();
    if t.len() == 2 && t[0].iter().all(u8::is_ascii_digit) && t[1].starts_with(b"R") {
        return None;
    }
    Some(n)
}

/// The embedded files of a PDF that look like XML (inflated, each at most
/// [`MAX_XML`]). The raw bytes are scanned for stream objects marked as
/// embedded file (`/EmbeddedFile`, or an XML subtype); nothing else is
/// loaded or inflated (no object streams), every inflate is capped and all
/// of them together stay below [`MAX_INFLATED`] – a compression bomb costs
/// at most that.
fn embedded_xml(bytes: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let mut out = Vec::new();
    let mut budget = MAX_INFLATED;
    let mut candidates = 0;
    let mut pos = 0;
    let mut streams = 0;
    while let Some(k) = find(bytes, b"stream", pos) {
        pos = k + 6;
        // `endstream` contains `stream` too
        if k >= 3 && &bytes[k - 3..k] == b"end" {
            continue;
        }
        streams += 1;
        if streams > MAX_STREAMS {
            return Err("zu viele Datenströme".into());
        }
        let data_start = match bytes.get(pos..pos + 2) {
            Some([b'\r', b'\n']) => pos + 2,
            Some([b'\n', _]) | Some([b'\r', _]) => pos + 1,
            _ => continue,
        };
        let before = &bytes[k.saturating_sub(DICT_WINDOW)..k];
        let Some(o) = rfind(before, b"obj") else { continue };
        let dict = &before[o..];
        let trimmed: Vec<u8> = dict.iter().rev().skip_while(|b| b.is_ascii_whitespace()).take(2).copied().collect();
        if trimmed != b">>" {
            continue;
        }
        let embedded = find(dict, b"/EmbeddedFile", 0).is_some() || find(dict, b"xml", 0).is_some();
        if !embedded || find(dict, b"/ObjStm", 0).is_some() || find(dict, b"/XRef", 0).is_some() {
            continue;
        }
        let end = match direct_length(dict) {
            Some(n) if data_start + n <= bytes.len() => data_start + n,
            _ => match find(bytes, b"endstream", data_start) {
                Some(e) => e,
                None => continue,
            },
        };
        pos = pos.max(end);
        candidates += 1;
        if candidates > MAX_CANDIDATES || budget == 0 {
            break;
        }
        let raw = &bytes[data_start..end];
        let flate = find(dict, b"/FlateDecode", 0).is_some() || find(dict, b"/Fl ", 0).is_some();
        let other_filter = find(dict, b"/Filter", 0).is_some() && !flate;
        if other_filter {
            continue;
        }
        let cap = (MAX_XML + 1).min(budget);
        let data = if flate {
            let mut v = Vec::new();
            let r = flate2::read::ZlibDecoder::new(raw).take(cap as u64).read_to_end(&mut v);
            budget = budget.saturating_sub(v.len());
            if r.is_err() {
                continue;
            }
            v
        } else {
            let v: Vec<u8> = raw.iter().copied().take(cap).collect();
            budget = budget.saturating_sub(v.len());
            v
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
        if t == "381" {
            // booked as a supplier's credit note (payables to expense) at the release
            r.hinweise.push("Gutschrift (Belegtyp 381): die Freigabe bucht sie als Lieferantengutschrift (Verbindlichkeiten an Aufwand) – ursprünglichen Beleg als Bezug angeben".to_string());
        } else if !matches!(t, "380" | "326" | "384" | "389" | "875" | "876" | "877") {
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
            r.lieferant_steuernr = children(s, "SpecifiedTaxRegistration")
                .filter_map(|t| at(t, &["ID"]))
                .find(|i| i.attribute("schemeID") == Some("FC"))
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
        r.lieferant_steuernr = children(p, "PartyTaxScheme").find(|t| txt(*t, &["TaxScheme", "ID"]).as_deref() != Some("VAT")).and_then(|t| txt(t, &["CompanyID"]));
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
