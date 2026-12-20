// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The content of an invoice as issued (phase R1 of `docs/ANGEBOT-RECHNUNG.md`):
//! totals with EN 16931 rounding, the checks of the mandatory content (§14 UStG,
//! small business §19 UStG) and the electronic invoice as UN/CEFACT CII XML,
//! profile EN 16931 (ZUGFeRD 2 / Factur-X). Pure functions without database;
//! `invoice` collects the data, `invoicepdf` renders the PDF/A-3.
//!
//! Rounding (EN 16931): a line's net amount is quantity × unit price rounded to
//! cents (BR-DEC-23); the VAT is computed once per category and rate on the sum
//! of its lines and rounded to cents (BR-CO-17), never per line.
//!
//! Cancellations (`Storno`) carry negative quantities in the database and on the
//! PDF (German convention: the amounts reverse the original). In the XML they
//! are a credit note (type code 381) with positive amounts: in EN 16931 the
//! document type carries the sign, and the original is named as preceding
//! invoice (BT-25/BT-26).

use chrono::NaiveDate;
use rust_decimal::{Decimal, RoundingStrategy};
use serde::Serialize;
use std::fmt::Write as _;

/// Exemption reason printed and sent for a small business (§19 UStG).
pub const SMALL_BUSINESS_REASON: &str = "Kleinunternehmer gemäß § 19 UStG";
/// Note on the PDF of a small business.
pub const SMALL_BUSINESS_NOTE: &str = super::sales_company::KLEINUNTERNEHMER_HINWEIS;

/// Kind of the document as issued.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum DocType {
    Rechnung,
    Storno,
}

impl DocType {
    /// UNTDID 1001 type code in the XML.
    pub fn type_code(self) -> &'static str {
        match self {
            DocType::Rechnung => "380",
            DocType::Storno => "381",
        }
    }
    /// Title on the PDF.
    pub fn title(self) -> &'static str {
        match self {
            DocType::Rechnung => "Rechnung",
            DocType::Storno => "Stornorechnung",
        }
    }
}

/// A party (seller or buyer) as printed and sent.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Party {
    /// the seller's id of the party: customer number of the buyer (BT-46), may be empty
    pub id: String,
    pub name: String,
    pub zusatz: String,
    pub strasse: String,
    pub plz: String,
    pub ort: String,
    /// ISO 3166-1 alpha-2
    pub land: String,
    pub steuernummer: String,
    pub ustidnr: String,
    pub telefon: String,
    pub email: String,
    pub web: String,
}

/// The seller's contact point (BG-6: BT-41 name, BT-42 phone, BT-43 e-mail):
/// the clerk of the document (`domain::clerk`).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Contact {
    pub name: String,
    pub telefon: String,
    pub email: String,
}

/// Bank account of the seller (SEPA transfer).
#[derive(Debug, Clone, Default, Serialize)]
pub struct Bank {
    pub name: String,
    pub inhaber: String,
    pub iban: String,
    pub bic: String,
}

/// One invoice line.
#[derive(Debug, Clone, Serialize)]
pub struct Line {
    pub nr: i64,
    pub bezeichnung: String,
    pub beschreibung: String,
    pub menge: Decimal,
    /// UN/ECE Rec 20 (C62, HUR …)
    pub einheit: String,
    /// net unit price, never negative (BR-27)
    pub einzelpreis: Decimal,
    /// UNCL 5305 (S, E …)
    pub kategorie: String,
    /// percent
    pub satz: Decimal,
}

impl Line {
    /// Net amount of the line: quantity × unit price, rounded to cents.
    pub fn netto(&self) -> Decimal {
        round2(self.menge * self.einzelpreis)
    }
}

/// VAT breakdown of one category and rate (BG-23).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VatGroup {
    pub kategorie: String,
    pub satz: Decimal,
    pub basis: Decimal,
    pub steuer: Decimal,
    /// exemption reason (category E)
    pub grund: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Totals {
    pub netto: Decimal,
    pub steuer: Decimal,
    pub brutto: Decimal,
    pub gruppen: Vec<VatGroup>,
}

/// Rounds an amount to cents, half away from zero (commercial rounding).
pub fn round2(d: Decimal) -> Decimal {
    d.round_dp_with_strategy(2, RoundingStrategy::MidpointAwayFromZero)
}

/// Totals of `lines`: VAT per category and rate on the sum of the lines.
pub fn totals(lines: &[Line], small_business: bool) -> Totals {
    let mut groups: Vec<VatGroup> = Vec::new();
    for l in lines {
        let rate = l.satz.normalize();
        match groups.iter_mut().find(|g| g.kategorie == l.kategorie && g.satz == rate) {
            Some(g) => g.basis += l.netto(),
            None => groups.push(VatGroup {
                kategorie: l.kategorie.clone(),
                satz: rate,
                basis: l.netto(),
                steuer: Decimal::ZERO,
                grund: (l.kategorie == "E" && small_business).then(|| SMALL_BUSINESS_REASON.to_string()),
            }),
        }
    }
    for g in &mut groups {
        g.steuer = round2(g.basis * g.satz / Decimal::ONE_HUNDRED);
    }
    let netto: Decimal = groups.iter().map(|g| g.basis).sum();
    let steuer: Decimal = groups.iter().map(|g| g.steuer).sum();
    Totals { netto, steuer, brutto: netto + steuer, gruppen: groups }
}

/// Everything an issued invoice shows: the PDF and the XML are made from this.
#[derive(Debug, Clone, Serialize)]
pub struct Doc {
    pub art: DocType,
    pub nummer: String,
    pub datum: NaiveDate,
    pub leistung_von: NaiveDate,
    pub leistung_bis: Option<NaiveDate>,
    pub faellig: Option<NaiveDate>,
    pub waehrung: String,
    pub verkaeufer: Party,
    /// bank accounts printed on the invoice; the first is the payee account in the XML
    pub banken: Vec<Bank>,
    pub kaeufer: Party,
    pub kleinunternehmer: bool,
    pub positionen: Vec<Line>,
    /// cancellation: number and date of the cancelled invoice
    pub bezug: Option<(String, NaiveDate)>,
    /// name of the project the invoice comes from (printed under the title)
    pub projekt: Option<String>,
    /// sentence before the lines ([`default_intro`] when the company sets none)
    pub einleitung: String,
    /// number of the offer the invoice comes from (printed as "Bezug: Angebot …")
    pub angebot: Option<String>,
    /// number of the order confirmation the invoice comes from (printed as
    /// "Bezug: Auftragsbestätigung …", `domain::customer_ab`)
    pub auftrag: Option<String>,
    /// the clerk (printed as "Ihr Ansprechpartner: …", seller contact in the XML)
    pub kontakt: Option<Contact>,
    /// the text after "Ihr Ansprechpartner:" (`clerk::line`, also the function)
    pub ansprechpartner: Option<String>,
}

/// Default sentence before the lines of an invoice / a cancellation invoice.
pub fn default_intro(art: DocType) -> &'static str {
    match art {
        DocType::Rechnung => super::sales_company::EINLEITUNG_STANDARD,
        DocType::Storno => "Hiermit stornieren wir die oben genannte Rechnung vollständig. Die folgenden Positionen werden gutgeschrieben:",
    }
}

/// Gross limit of a small amount invoice (§33 UStDV), euro.
pub const SMALL_AMOUNT: i64 = 250;

/// Categories ElagER can issue in R1: regular taxation with S (standard and
/// reduced rate) and the small business with E. AE, K, G, Z need further
/// mandatory content (buyer VAT id, country of delivery, notes) and follow in a
/// later phase; [`check`] refuses them instead of computing them wrongly.
/// Checks the mandatory content of `doc` (§14 Abs. 4 UStG, EN 16931 business
/// rules ElagER can break). Every problem is listed, German messages.
pub fn check(doc: &Doc) -> Vec<String> {
    let mut e = Vec::new();
    let s = &doc.verkaeufer;
    let req = |e: &mut Vec<String>, v: &str, what: &str| {
        if v.trim().is_empty() {
            e.push(format!("{what} fehlt"));
        }
    };
    req(&mut e, &s.name, "Name des eigenen Betriebs");
    req(&mut e, &s.strasse, "Straße des eigenen Betriebs");
    req(&mut e, &s.plz, "PLZ des eigenen Betriebs");
    req(&mut e, &s.ort, "Ort des eigenen Betriebs");
    if !valid_country(&s.land) {
        e.push(format!("Land des eigenen Betriebs „{}“ ist kein ISO-Ländercode (z. B. DE)", s.land));
    }
    if s.steuernummer.trim().is_empty() && s.ustidnr.trim().is_empty() {
        e.push("Steuernummer oder USt-IdNr. des eigenen Betriebs fehlt (§ 14 Abs. 4 Nr. 2 UStG)".into());
    }
    let b = &doc.kaeufer;
    let t = totals(&doc.positionen, doc.kleinunternehmer);
    req(&mut e, &b.name, "Name des Kunden");
    // full address (§14 Abs. 4 Nr. 1 UStG); a small amount invoice up to 250 €
    // gross needs only the seller's (§33 UStDV)
    if t.brutto.abs() > Decimal::from(SMALL_AMOUNT) {
        req(&mut e, &b.strasse, "Straße des Kunden (Pflicht über 250 € brutto)");
        req(&mut e, &b.plz, "PLZ des Kunden (Pflicht über 250 € brutto)");
    }
    req(&mut e, &b.ort, "Ort des Kunden");
    if b.land.trim().is_empty() {
        e.push("Land des Kunden fehlt (ISO-Ländercode, z. B. DE)".into());
    } else if !valid_country(&b.land) {
        e.push(format!("Land des Kunden „{}“ ist kein ISO-Ländercode (z. B. DE)", b.land));
    }
    // check digits: the customer's VAT id and the payee account
    // only EU VAT ids have check digits (a Swiss UID or the like stays as entered)
    let vat = b.ustidnr.trim().to_uppercase();
    if vat.get(..2).is_some_and(|cc| super::validate::VAT_PREFIXES.contains(&cc)) {
        if let Err(err) = super::validate::vat_id(&b.ustidnr) {
            e.push(err.to_string());
        }
    }
    if let Some(bank) = doc.banken.first() {
        if let Err(err) = super::validate::iban(&bank.iban) {
            e.push(format!("Bankverbindung: {err}"));
        }
        if !bank.bic.trim().is_empty() {
            if let Err(err) = super::validate::bic(&bank.bic) {
                e.push(format!("Bankverbindung: {err}"));
            }
        }
    }
    if doc.nummer.trim().is_empty() {
        e.push("Rechnungsnummer fehlt".into());
    }
    if let Some(bis) = doc.leistung_bis {
        if bis < doc.leistung_von {
            e.push("Leistungszeitraum: Ende liegt vor dem Beginn".into());
        }
    }
    if doc.positionen.is_empty() {
        e.push("Die Rechnung hat keine Positionen".into());
    } else {
        // an invoice must ask for money; a cancellation carries the negated lines
        let brutto = totals(&doc.positionen, doc.kleinunternehmer).brutto;
        let wrong = match doc.art {
            DocType::Rechnung => brutto <= Decimal::ZERO,
            DocType::Storno => brutto.is_zero(),
        };
        if wrong {
            e.push("Der Gesamtbetrag ist 0 € oder negativ – Einzelpreise prüfen".into());
        }
    }
    for l in &doc.positionen {
        let p = format!("Position {}", l.nr);
        if l.bezeichnung.trim().is_empty() {
            e.push(format!("{p}: Bezeichnung fehlt"));
        }
        if l.menge.is_zero() {
            e.push(format!("{p}: Menge ist 0"));
        }
        if l.einzelpreis.is_sign_negative() && !l.einzelpreis.is_zero() {
            e.push(format!("{p}: Einzelpreis ist negativ (für Abzüge eine negative Menge eingeben)"));
        }
        if !valid_unit(&l.einheit) {
            e.push(format!("{p}: Einheit „{}“ ist kein UN/ECE-Rec-20-Code (z. B. C62, HUR)", l.einheit));
        }
        if doc.kleinunternehmer {
            if l.kategorie != "E" || !l.satz.is_zero() {
                e.push(format!(
                    "{p}: Als Kleinunternehmer (§ 19 UStG) darf keine Umsatzsteuer ausgewiesen werden (Kategorie {} mit {} %); nur Kategorie E mit 0 %",
                    l.kategorie,
                    l.satz.normalize()
                ));
            }
        } else {
            match l.kategorie.as_str() {
                "S" if l.satz > Decimal::ZERO => {}
                "S" => e.push(format!("{p}: Kategorie S braucht einen Steuersatz über 0 %")),
                "E" => e.push(format!("{p}: Steuerbefreiung (Kategorie E) ohne Kleinunternehmerregelung ist noch nicht möglich")),
                k => e.push(format!("{p}: USt-Kategorie {k} kann ElagER noch nicht ausstellen (möglich: S, Kleinunternehmer E)")),
            }
        }
    }
    match doc.art {
        DocType::Rechnung if t.brutto.is_sign_negative() && !t.brutto.is_zero() => {
            e.push("Der Rechnungsbetrag ist negativ: dafür gibt es das Storno".into())
        }
        DocType::Storno if doc.bezug.is_none() => e.push("Storno ohne Bezug auf die Rechnung".into()),
        _ => {}
    }
    e
}

fn valid_country(c: &str) -> bool {
    c.len() == 2 && c.bytes().all(|b| b.is_ascii_uppercase())
}

/// UN/ECE Rec 20 / Rec 21 code: 1–3 upper case letters or digits.
pub fn valid_unit(u: &str) -> bool {
    (1..=3).contains(&u.len()) && u.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// German name of a country (ISO 3166-1 alpha-2) for the address; else the code.
pub fn country_name(code: &str) -> &str {
    match code {
        "DE" => "Deutschland",
        "AT" => "Österreich",
        "CH" => "Schweiz",
        "LI" => "Liechtenstein",
        "FR" => "Frankreich",
        "NL" => "Niederlande",
        "BE" => "Belgien",
        "LU" => "Luxemburg",
        "IT" => "Italien",
        "ES" => "Spanien",
        "PT" => "Portugal",
        "PL" => "Polen",
        "CZ" => "Tschechien",
        "SK" => "Slowakei",
        "HU" => "Ungarn",
        "SI" => "Slowenien",
        "HR" => "Kroatien",
        "DK" => "Dänemark",
        "SE" => "Schweden",
        "NO" => "Norwegen",
        "FI" => "Finnland",
        "IE" => "Irland",
        "GR" => "Griechenland",
        "RO" => "Rumänien",
        "BG" => "Bulgarien",
        "EE" => "Estland",
        "LV" => "Lettland",
        "LT" => "Litauen",
        "MT" => "Malta",
        "CY" => "Zypern",
        "GB" => "Vereinigtes Königreich",
        "US" => "Vereinigte Staaten",
        "CN" => "China",
        c => c,
    }
}

/// Short German name of common unit codes for the PDF (else the code).
pub fn unit_label(code: &str) -> &str {
    match code {
        "C62" | "H87" | "EA" => "Stk.",
        "HUR" => "Std.",
        "MIN" => "Min.",
        "DAY" => "Tag(e)",
        "MON" => "Monat(e)",
        "LS" => "pauschal",
        "SET" => "Satz",
        "KGM" => "kg",
        "GRM" => "g",
        "MTR" => "m",
        "MMT" => "mm",
        "LTR" => "l",
        "MTK" => "m²",
        "KMT" => "km",
        "KWH" => "kWh",
        "PR" => "Paar",
        "XPK" | "PK" => "Pck.",
        _ => code,
    }
}

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

/// German number with thousands separators and exactly `dp` decimals: `1.234,50`.
pub fn de_number(d: Decimal, dp: u32) -> String {
    let d = d.round_dp_with_strategy(dp, RoundingStrategy::MidpointAwayFromZero);
    let s = format!("{:.*}", dp as usize, d.abs());
    let (int, frac) = s.split_once('.').map(|(a, b)| (a.to_string(), Some(b.to_string()))).unwrap_or((s.clone(), None));
    let mut grouped = String::new();
    for (i, ch) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push('.');
        }
        grouped.push(ch);
    }
    let sign = if d.is_sign_negative() && !d.is_zero() { "-" } else { "" };
    match frac {
        Some(f) => format!("{sign}{grouped},{f}"),
        None => format!("{sign}{grouped}"),
    }
}

/// Amount in euro for the PDF: `1.234,50 €`.
pub fn de_money(d: Decimal, currency: &str) -> String {
    let sym = if currency == "EUR" { "€" } else { currency };
    format!("{} {sym}", de_number(d, 2))
}

/// Unit price: at least two, at most four decimals (`0,0125`).
pub fn de_price(d: Decimal) -> String {
    let dp = d.normalize().scale().clamp(2, 4);
    de_number(d, dp)
}

/// Quantity without trailing zeros: `2`, `2,5`.
pub fn de_qty(d: Decimal) -> String {
    let d = d.round_dp(4).normalize();
    de_number(d, d.scale())
}

pub fn de_date(d: NaiveDate) -> String {
    d.format("%d.%m.%Y").to_string()
}

/// Number in the XML: `.` as separator, `dp` decimals at least, `max` at most.
fn xml_num(d: Decimal, min: u32, max: u32) -> String {
    let d = d.round_dp_with_strategy(max, RoundingStrategy::MidpointAwayFromZero).normalize();
    let dp = d.scale().clamp(min, max);
    format!("{:.*}", dp as usize, d)
}

fn xml_amount(d: Decimal) -> String {
    xml_num(d, 2, 2)
}

fn xml_date(d: NaiveDate) -> String {
    d.format("%Y%m%d").to_string()
}

// ---------------------------------------------------------------------------
// CII XML (EN 16931)
// ---------------------------------------------------------------------------

/// Minimal XML writer: elements are opened and closed in order, text is escaped.
struct Xml {
    out: String,
    stack: Vec<&'static str>,
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            // control characters are not allowed in XML 1.0
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => o.push(' '),
            c => o.push(c),
        }
    }
    o
}

impl Xml {
    fn new() -> Xml {
        Xml { out: String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"), stack: Vec::new() }
    }
    fn indent(&mut self) {
        for _ in 0..self.stack.len() {
            self.out.push_str("  ");
        }
    }
    fn open(&mut self, tag: &'static str) -> &mut Self {
        self.indent();
        let _ = writeln!(self.out, "<{tag}>");
        self.stack.push(tag);
        self
    }
    fn open_attrs(&mut self, tag: &'static str, attrs: &str) -> &mut Self {
        self.indent();
        let _ = writeln!(self.out, "<{tag} {attrs}>");
        self.stack.push(tag);
        self
    }
    fn close(&mut self) -> &mut Self {
        let tag = self.stack.pop().expect("balanced XML");
        self.indent();
        let _ = writeln!(self.out, "</{tag}>");
        self
    }
    fn leaf(&mut self, tag: &str, text: &str) -> &mut Self {
        self.indent();
        let _ = writeln!(self.out, "<{tag}>{}</{tag}>", esc(text));
        self
    }
    fn leaf_attr(&mut self, tag: &str, attr: &str, val: &str, text: &str) -> &mut Self {
        self.indent();
        let _ = writeln!(self.out, "<{tag} {attr}=\"{}\">{}</{tag}>", esc(val), esc(text));
        self
    }
    /// Optional leaf: written only for a non-empty text.
    fn opt(&mut self, tag: &str, text: &str) -> &mut Self {
        if !text.trim().is_empty() {
            self.leaf(tag, text.trim());
        }
        self
    }
    fn date(&mut self, tag: &'static str, d: NaiveDate) -> &mut Self {
        self.open(tag);
        self.leaf_attr("udt:DateTimeString", "format", "102", &xml_date(d));
        self.close()
    }
}

fn party(x: &mut Xml, tag: &'static str, p: &Party, contact: Option<&Contact>) {
    x.open(tag);
    x.opt("ram:ID", &p.id);
    x.leaf("ram:Name", p.name.trim());
    // BG-6 (seller contact) comes after the name and before the address
    if let Some(c) = contact.filter(|c| !c.name.trim().is_empty()) {
        x.open("ram:DefinedTradeContact");
        x.leaf("ram:PersonName", c.name.trim());
        if !c.telefon.trim().is_empty() {
            x.open("ram:TelephoneUniversalCommunication").leaf("ram:CompleteNumber", c.telefon.trim()).close();
        }
        if !c.email.trim().is_empty() {
            x.open("ram:EmailURIUniversalCommunication").leaf("ram:URIID", c.email.trim()).close();
        }
        x.close();
    }
    x.open("ram:PostalTradeAddress");
    x.opt("ram:PostcodeCode", &p.plz);
    x.opt("ram:LineOne", &p.strasse);
    x.opt("ram:LineTwo", &p.zusatz);
    x.opt("ram:CityName", &p.ort);
    x.leaf("ram:CountryID", &p.land);
    x.close();
    if !p.email.trim().is_empty() {
        x.open("ram:URIUniversalCommunication");
        x.leaf_attr("ram:URIID", "schemeID", "EM", p.email.trim());
        x.close();
    }
    if !p.steuernummer.trim().is_empty() {
        x.open("ram:SpecifiedTaxRegistration");
        x.leaf_attr("ram:ID", "schemeID", "FC", p.steuernummer.trim());
        x.close();
    }
    if !p.ustidnr.trim().is_empty() {
        x.open("ram:SpecifiedTaxRegistration");
        x.leaf_attr("ram:ID", "schemeID", "VA", p.ustidnr.trim());
        x.close();
    }
    x.close();
}

/// The invoice as CII XML, profile EN 16931 (`factur-x.xml`).
pub fn cii_xml(doc: &Doc) -> String {
    // a cancellation is a credit note with positive amounts (see module docs)
    let sign = match doc.art {
        DocType::Rechnung => Decimal::ONE,
        DocType::Storno => Decimal::NEGATIVE_ONE,
    };
    let t = totals(&doc.positionen, doc.kleinunternehmer);
    let cur = doc.waehrung.as_str();
    let mut x = Xml::new();
    x.open_attrs(
        "rsm:CrossIndustryInvoice",
        "xmlns:rsm=\"urn:un:unece:uncefact:data:standard:CrossIndustryInvoice:100\" \
         xmlns:ram=\"urn:un:unece:uncefact:data:standard:ReusableAggregateBusinessInformationEntity:100\" \
         xmlns:qdt=\"urn:un:unece:uncefact:data:standard:QualifiedDataType:100\" \
         xmlns:udt=\"urn:un:unece:uncefact:data:standard:UnqualifiedDataType:100\"",
    );
    x.open("rsm:ExchangedDocumentContext");
    x.open("ram:GuidelineSpecifiedDocumentContextParameter").leaf("ram:ID", "urn:cen.eu:en16931:2017").close();
    x.close();

    x.open("rsm:ExchangedDocument");
    x.leaf("ram:ID", &doc.nummer);
    x.leaf("ram:TypeCode", doc.art.type_code());
    x.date("ram:IssueDateTime", doc.datum);
    if doc.kleinunternehmer {
        x.open("ram:IncludedNote").leaf("ram:Content", SMALL_BUSINESS_NOTE).close();
    }
    if let Some((nr, d)) = &doc.bezug {
        let note = format!("Storno der Rechnung {nr} vom {}", de_date(*d));
        x.open("ram:IncludedNote").leaf("ram:Content", &note).close();
    }
    x.close();

    x.open("rsm:SupplyChainTradeTransaction");
    for l in &doc.positionen {
        x.open("ram:IncludedSupplyChainTradeLineItem");
        x.open("ram:AssociatedDocumentLineDocument").leaf("ram:LineID", &l.nr.to_string()).close();
        x.open("ram:SpecifiedTradeProduct");
        x.leaf("ram:Name", l.bezeichnung.trim());
        x.opt("ram:Description", &l.beschreibung);
        x.close();
        x.open("ram:SpecifiedLineTradeAgreement");
        x.open("ram:NetPriceProductTradePrice").leaf("ram:ChargeAmount", &xml_num(l.einzelpreis, 2, 4)).close();
        x.close();
        x.open("ram:SpecifiedLineTradeDelivery");
        x.leaf_attr("ram:BilledQuantity", "unitCode", &l.einheit, &xml_num(l.menge * sign, 0, 4));
        x.close();
        x.open("ram:SpecifiedLineTradeSettlement");
        x.open("ram:ApplicableTradeTax");
        x.leaf("ram:TypeCode", "VAT");
        x.leaf("ram:CategoryCode", &l.kategorie);
        x.leaf("ram:RateApplicablePercent", &xml_num(l.satz, 0, 2));
        x.close();
        x.open("ram:SpecifiedTradeSettlementLineMonetarySummation").leaf("ram:LineTotalAmount", &xml_amount(l.netto() * sign)).close();
        x.close();
        x.close();
    }

    x.open("ram:ApplicableHeaderTradeAgreement");
    // BR-CO-26 wants BT-29, BT-30 or BT-31 for the seller. A Kleinunternehmer often has
    // no USt-IdNr.; the Steuernummer then also serves as seller identifier (BT-29).
    let mut seller = doc.verkaeufer.clone();
    if seller.id.trim().is_empty() && seller.ustidnr.trim().is_empty() {
        seller.id = seller.steuernummer.trim().to_string();
    }
    party(&mut x, "ram:SellerTradeParty", &seller, doc.kontakt.as_ref());
    party(&mut x, "ram:BuyerTradeParty", &doc.kaeufer, None);
    x.close();

    x.open("ram:ApplicableHeaderTradeDelivery");
    if doc.leistung_bis.is_none() {
        x.open("ram:ActualDeliverySupplyChainEvent");
        x.date("ram:OccurrenceDateTime", doc.leistung_von);
        x.close();
    }
    x.close();

    x.open("ram:ApplicableHeaderTradeSettlement");
    x.leaf("ram:PaymentReference", &doc.nummer);
    x.leaf("ram:InvoiceCurrencyCode", cur);
    if let Some(b) = doc.banken.iter().find(|b| !b.iban.trim().is_empty()) {
        x.open("ram:SpecifiedTradeSettlementPaymentMeans");
        // 58: SEPA credit transfer
        x.leaf("ram:TypeCode", "58");
        x.open("ram:PayeePartyCreditorFinancialAccount");
        x.leaf("ram:IBANID", &b.iban.replace(' ', "").to_uppercase());
        x.opt("ram:AccountName", &b.inhaber);
        x.close();
        if !b.bic.trim().is_empty() {
            x.open("ram:PayeeSpecifiedCreditorFinancialInstitution").leaf("ram:BICID", &b.bic.replace(' ', "").to_uppercase()).close();
        }
        x.close();
    }
    for g in &t.gruppen {
        x.open("ram:ApplicableTradeTax");
        x.leaf("ram:CalculatedAmount", &xml_amount(g.steuer * sign));
        x.leaf("ram:TypeCode", "VAT");
        if let Some(r) = &g.grund {
            x.leaf("ram:ExemptionReason", r);
        }
        x.leaf("ram:BasisAmount", &xml_amount(g.basis * sign));
        x.leaf("ram:CategoryCode", &g.kategorie);
        x.leaf("ram:RateApplicablePercent", &xml_num(g.satz, 0, 2));
        x.close();
    }
    if let Some(bis) = doc.leistung_bis {
        x.open("ram:BillingSpecifiedPeriod");
        x.date("ram:StartDateTime", doc.leistung_von);
        x.date("ram:EndDateTime", bis);
        x.close();
    }
    match (doc.art, doc.faellig, &doc.bezug) {
        (DocType::Rechnung, Some(f), _) => {
            x.open("ram:SpecifiedTradePaymentTerms");
            x.leaf("ram:Description", &format!("Zahlbar ohne Abzug bis {}", de_date(f)));
            x.date("ram:DueDateDateTime", f);
            x.close();
        }
        // BR-CO-25: a positive amount due needs payment terms (the credit of a cancellation)
        (DocType::Storno, _, Some((nr, _))) => {
            x.open("ram:SpecifiedTradePaymentTerms");
            x.leaf("ram:Description", &format!("Storno der Rechnung {nr}: bereits gezahlte Beträge werden erstattet"));
            x.close();
        }
        _ => {}
    }
    x.open("ram:SpecifiedTradeSettlementHeaderMonetarySummation");
    x.leaf("ram:LineTotalAmount", &xml_amount(t.netto * sign));
    x.leaf("ram:TaxBasisTotalAmount", &xml_amount(t.netto * sign));
    x.leaf_attr("ram:TaxTotalAmount", "currencyID", cur, &xml_amount(t.steuer * sign));
    x.leaf("ram:GrandTotalAmount", &xml_amount(t.brutto * sign));
    x.leaf("ram:DuePayableAmount", &xml_amount(t.brutto * sign));
    x.close();
    if let Some((nr, d)) = &doc.bezug {
        x.open("ram:InvoiceReferencedDocument");
        x.leaf("ram:IssuerAssignedID", nr);
        x.open("ram:FormattedIssueDateTime");
        x.leaf_attr("qdt:DateTimeString", "format", "102", &xml_date(*d));
        x.close();
        x.close();
    }
    x.close();
    x.close();
    x.close();
    debug_assert!(x.stack.is_empty());
    x.out
}

/// The data the Typst template reads (`data.json`): raw values plus the German
/// formatted texts, so the template needs no number formatting of its own.
pub fn template_data(doc: &Doc) -> serde_json::Value {
    use serde_json::json;
    let t = totals(&doc.positionen, doc.kleinunternehmer);
    let cur = doc.waehrung.as_str();
    let lines: Vec<_> = doc
        .positionen
        .iter()
        .map(|l| {
            json!({
                "nr": l.nr,
                "bezeichnung": l.bezeichnung,
                "beschreibung": l.beschreibung,
                "menge": de_qty(l.menge),
                "einheit": l.einheit,
                "einheit_text": unit_label(&l.einheit),
                "einzelpreis": de_price(l.einzelpreis),
                "gesamt": de_number(l.netto(), 2),
                "kategorie": l.kategorie,
                "satz": de_qty(l.satz),
            })
        })
        .collect();
    let groups: Vec<_> = t
        .gruppen
        .iter()
        .map(|g| {
            json!({
                "kategorie": g.kategorie,
                "satz": de_qty(g.satz),
                "basis": de_money(g.basis, cur),
                "steuer": de_money(g.steuer, cur),
                "grund": g.grund,
            })
        })
        .collect();
    let leistung = match doc.leistung_bis {
        Some(b) if b != doc.leistung_von => format!("{}–{}", de_date(doc.leistung_von), de_date(b)),
        _ => de_date(doc.leistung_von),
    };
    let mut hinweise: Vec<String> = Vec::new();
    if let Some((nr, d)) = &doc.bezug {
        hinweise.push(format!("Diese Stornorechnung hebt die Rechnung {nr} vom {} vollständig auf.", de_date(*d)));
    }
    if doc.kleinunternehmer {
        hinweise.push(SMALL_BUSINESS_NOTE.to_string());
    }
    let zahlung = match (doc.art, doc.faellig) {
        (DocType::Rechnung, Some(f)) => Some(format!("Bitte überweisen Sie den Betrag ohne Abzug bis zum {} unter Angabe der Rechnungsnummer {}.", de_date(f), doc.nummer)),
        _ => None,
    };
    json!({
        "titel": format!("{} {}", doc.art.title(), doc.nummer),
        "art": doc.art.title(),
        "storno": doc.art == DocType::Storno,
        "nummer": doc.nummer,
        "datum": de_date(doc.datum),
        "leistung": leistung,
        "leistung_zeitraum": doc.leistung_bis.is_some_and(|b| b != doc.leistung_von),
        "faellig": doc.faellig.map(de_date),
        "bezug": doc.bezug.as_ref().map(|(nr, d)| json!({"nummer": nr, "datum": de_date(*d)})),
        "verkaeufer": doc.verkaeufer,
        "banken": doc.banken,
        "kaeufer": doc.kaeufer,
        "kleinunternehmer": doc.kleinunternehmer,
        "positionen": lines,
        "gruppen": groups,
        "netto": de_money(t.netto, cur),
        "steuer": de_money(t.steuer, cur),
        "brutto": de_money(t.brutto, cur),
        "hinweise": hinweise,
        "zahlung": zahlung,
        "projekt": doc.projekt.as_deref().map(str::trim).filter(|p| !p.is_empty()),
        "einleitung": doc.einleitung.trim(),
        "angebot": doc.angebot.as_deref().map(str::trim).filter(|a| !a.is_empty()),
        "auftrag": doc.auftrag.as_deref().map(str::trim).filter(|a| !a.is_empty()),
        "ansprechpartner": doc.ansprechpartner.as_deref().map(str::trim).filter(|a| !a.is_empty()),
        "kundennr": Some(doc.kaeufer.id.trim()).filter(|k| !k.is_empty()),
        // abroad: last line of the address, country name in capitals (DIN 5008)
        "kaeufer_land": (!doc.kaeufer.land.is_empty() && doc.kaeufer.land != doc.verkaeufer.land)
            .then(|| country_name(&doc.kaeufer.land).to_uppercase()),
    })
}

#[cfg(test)]
#[path = "einvoice_tests.rs"]
mod tests;
