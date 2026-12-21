// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Totals, checks and XML of `einvoice` (invented data only).

use super::*;
use std::str::FromStr;

pub(crate) fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

pub(crate) fn line(nr: i64, menge: &str, preis: &str, kat: &str, satz: &str) -> Line {
    Line {
        nr,
        bezeichnung: format!("Position {nr}"),
        beschreibung: String::new(),
        menge: d(menge),
        einheit: "C62".into(),
        einzelpreis: d(preis),
        kategorie: kat.into(),
        satz: d(satz),
    }
}

/// A complete invoice of an invented small business to an invented customer.
pub(crate) fn sample(small_business: bool) -> Doc {
    let date = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
    Doc {
        art: DocType::Rechnung,
        nummer: "RE2026-0001".into(),
        datum: date,
        leistung_von: NaiveDate::from_ymd_opt(2026, 12, 10).unwrap(),
        leistung_bis: None,
        faellig: Some(NaiveDate::from_ymd_opt(2026, 12, 30).unwrap()),
        waehrung: "EUR".into(),
        verkaeufer: Party {
            name: "Musterwerkstatt Elektronik".into(),
            strasse: "Beispielweg 1".into(),
            plz: "12345".into(),
            ort: "Musterstadt".into(),
            land: "DE".into(),
            steuernummer: "123/456/78901".into(),
            email: "rechnung@example.org".into(),
            ..Default::default()
        },
        banken: vec![Bank { name: "Beispielbank".into(), inhaber: "Musterwerkstatt".into(), iban: "DE02 1203 0000 0000 2020 51".into(), bic: "BYLADEM1001".into() }],
        kaeufer: Party { name: "Erika Mustermann".into(), strasse: "Hauptstraße 5".into(), plz: "54321".into(), ort: "Beispielheim".into(), land: "DE".into(), ..Default::default() },
        kleinunternehmer: small_business,
        positionen: if small_business {
            vec![line(1, "1", "249.00", "E", "0"), line(2, "2.5", "45.00", "E", "0")]
        } else {
            vec![line(1, "1", "249.00", "S", "19"), line(2, "3", "4.99", "S", "7")]
        },
        bezug: None,
        projekt: None,
        einleitung: default_intro(DocType::Rechnung).into(),
        angebot: None,
        auftrag: None,
        kontakt: None,
        ansprechpartner: None,
    }
}

#[test]
fn line_rounding_half_away_from_zero() {
    assert_eq!(line(1, "3", "0.335", "E", "0").netto(), d("1.01"));
    assert_eq!(line(1, "1", "0.005", "E", "0").netto(), d("0.01"));
    assert_eq!(line(1, "-1", "0.005", "E", "0").netto(), d("-0.01"));
    assert_eq!(line(1, "1000", "0.0125", "E", "0").netto(), d("12.50"));
}

#[test]
fn vat_on_group_sum_not_per_line() {
    // three lines of 0.05: on the sum 0.15 × 19 % = 0.0285 → 0.03
    let lines = vec![line(1, "1", "0.05", "S", "19"), line(2, "1", "0.05", "S", "19"), line(3, "1", "0.05", "S", "19")];
    let t = totals(&lines, false);
    assert_eq!(t.gruppen.len(), 1);
    assert_eq!(t.netto, d("0.15"));
    assert_eq!(t.steuer, d("0.03"));
    // a case where per line and per group differ: 7 lines of 0.07 at 19 %
    // per line 0.0133 → 0.01 × 7 = 0.07; on the sum 0.49 × 0.19 = 0.0931 → 0.09
    let lines: Vec<_> = (1..=7).map(|n| line(n, "1", "0.07", "S", "19")).collect();
    let t = totals(&lines, false);
    assert_eq!(t.steuer, d("0.09"));
    assert_eq!(t.brutto, d("0.58"));
}

#[test]
fn groups_per_category_and_rate() {
    let doc = sample(false);
    let t = totals(&doc.positionen, false);
    assert_eq!(t.gruppen.len(), 2);
    assert_eq!(t.gruppen[0].basis, d("249.00"));
    assert_eq!(t.gruppen[0].steuer, d("47.31"));
    assert_eq!(t.gruppen[1].basis, d("14.97"));
    assert_eq!(t.gruppen[1].steuer, d("1.05"));
    assert_eq!(t.netto, d("263.97"));
    assert_eq!(t.steuer, d("48.36"));
    assert_eq!(t.brutto, d("312.33"));
}

#[test]
fn small_business_totals_without_vat() {
    let doc = sample(true);
    assert!(check(&doc).is_empty(), "{:?}", check(&doc));
    let t = totals(&doc.positionen, true);
    assert_eq!(t.steuer, Decimal::ZERO);
    assert_eq!(t.brutto, d("361.50"));
    assert_eq!(t.gruppen[0].grund.as_deref(), Some(SMALL_BUSINESS_REASON));
}

#[test]
fn small_business_refuses_vat_rate() {
    let mut doc = sample(true);
    doc.positionen[1].kategorie = "S".into();
    doc.positionen[1].satz = d("19");
    let e = check(&doc);
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].contains("Kleinunternehmer"), "{e:?}");
    // category E with a rate is refused as well
    let mut doc = sample(true);
    doc.positionen[0].satz = d("7");
    assert!(check(&doc).iter().any(|m| m.contains("§ 19")));
}

#[test]
fn regular_taxation_checks() {
    let doc = sample(false);
    assert!(check(&doc).is_empty(), "{:?}", check(&doc));
    let mut doc = sample(false);
    doc.positionen[0].kategorie = "AE".into();
    doc.positionen[0].satz = Decimal::ZERO;
    assert!(check(&doc).iter().any(|m| m.contains("AE")), "unsupported categories are refused, not computed wrongly");
    let mut doc = sample(false);
    doc.positionen[0].satz = Decimal::ZERO;
    assert!(check(&doc).iter().any(|m| m.contains("über 0")));
}

#[test]
fn mandatory_fields() {
    let mut doc = sample(true);
    doc.verkaeufer.steuernummer.clear();
    doc.verkaeufer.ustidnr.clear();
    doc.kaeufer.name.clear();
    doc.kaeufer.land = "Deutschland".into();
    doc.positionen[0].einheit = "Stück".into();
    doc.positionen[1].menge = Decimal::ZERO;
    let e = check(&doc).join("\n");
    assert!(e.contains("Steuernummer oder USt-IdNr."), "{e}");
    assert!(e.contains("Name des Kunden"), "{e}");
    assert!(e.contains("Land des Kunden"), "{e}");
    assert!(e.contains("Einheit"), "{e}");
    assert!(e.contains("Menge ist 0"), "{e}");
    let mut doc = sample(true);
    doc.positionen.clear();
    assert!(check(&doc).iter().any(|m| m.contains("keine Positionen")));
    let mut doc = sample(true);
    doc.positionen[0].einzelpreis = d("-1");
    assert!(check(&doc).iter().any(|m| m.contains("negativ")));
}

#[test]
fn german_formatting() {
    assert_eq!(de_number(d("1234567.5"), 2), "1.234.567,50");
    assert_eq!(de_number(d("-0.5"), 2), "-0,50");
    assert_eq!(de_number(d("999"), 2), "999,00");
    assert_eq!(de_money(d("12"), "EUR"), "12,00 €");
    assert_eq!(de_price(d("0.0125")), "0,0125");
    assert_eq!(de_price(d("4.5")), "4,50");
    assert_eq!(de_qty(d("2.5000")), "2,5");
    assert_eq!(de_qty(d("1000")), "1.000");
}

/// The elements of the XML in document order (tags only), for a structural snapshot.
fn tags(xml: &str) -> Vec<String> {
    xml.lines().filter_map(|l| l.trim().strip_prefix('<')).filter(|l| !l.starts_with('/') && !l.starts_with('?')).map(|l| l.split(['>', ' ']).next().unwrap().to_string()).collect()
}

#[test]
fn cii_small_business_structure() {
    let xml = cii_xml(&sample(true));
    let t = tags(&xml);
    let pos = |tag: &str| t.iter().position(|x| x == tag).unwrap_or_else(|| panic!("{tag} fehlt in\n{xml}"));
    // order of the CII schema
    let order = [
        "rsm:ExchangedDocumentContext",
        "rsm:ExchangedDocument",
        "rsm:SupplyChainTradeTransaction",
        "ram:IncludedSupplyChainTradeLineItem",
        "ram:ApplicableHeaderTradeAgreement",
        "ram:SellerTradeParty",
        "ram:BuyerTradeParty",
        "ram:ApplicableHeaderTradeDelivery",
        "ram:ApplicableHeaderTradeSettlement",
        "ram:PaymentReference",
        "ram:InvoiceCurrencyCode",
        "ram:SpecifiedTradeSettlementPaymentMeans",
        "ram:SpecifiedTradePaymentTerms",
        "ram:SpecifiedTradeSettlementHeaderMonetarySummation",
    ];
    for w in order.windows(2) {
        assert!(pos(w[0]) < pos(w[1]), "{} vor {}", w[0], w[1]);
    }
    for needle in [
        "<ram:ID>urn:cen.eu:en16931:2017</ram:ID>",
        "<ram:TypeCode>380</ram:TypeCode>",
        "<udt:DateTimeString format=\"102\">20261216</udt:DateTimeString>",
        "<ram:CategoryCode>E</ram:CategoryCode>",
        "<ram:RateApplicablePercent>0</ram:RateApplicablePercent>",
        "<ram:ExemptionReason>Kleinunternehmer gemäß § 19 UStG</ram:ExemptionReason>",
        "<ram:BilledQuantity unitCode=\"C62\">2.5</ram:BilledQuantity>",
        "<ram:ChargeAmount>45.00</ram:ChargeAmount>",
        "<ram:LineTotalAmount>112.50</ram:LineTotalAmount>",
        "<ram:ID schemeID=\"FC\">123/456/78901</ram:ID>",
        "<ram:IBANID>DE02120300000000202051</ram:IBANID>",
        "<ram:BICID>BYLADEM1001</ram:BICID>",
        "<ram:TaxTotalAmount currencyID=\"EUR\">0.00</ram:TaxTotalAmount>",
        "<ram:GrandTotalAmount>361.50</ram:GrandTotalAmount>",
        "<ram:DuePayableAmount>361.50</ram:DuePayableAmount>",
        "<ram:OccurrenceDateTime>",
    ] {
        assert!(xml.contains(needle), "{needle} fehlt in\n{xml}");
    }
    assert!(!xml.contains("schemeID=\"VA\""), "no VAT id given, none invented");
}

#[test]
fn cii_regular_and_period() {
    let mut doc = sample(false);
    doc.leistung_bis = Some(NaiveDate::from_ymd_opt(2026, 12, 12).unwrap());
    doc.kaeufer.name = "Firma <Muster> & Söhne".into();
    let xml = cii_xml(&doc);
    assert!(xml.contains("<ram:Name>Firma &lt;Muster&gt; &amp; Söhne</ram:Name>"));
    assert!(xml.contains("<ram:BillingSpecifiedPeriod>"));
    assert!(!xml.contains("<ram:OccurrenceDateTime>"), "a period replaces the single date");
    assert!(xml.contains("<ram:CalculatedAmount>47.31</ram:CalculatedAmount>"));
    assert!(xml.contains("<ram:RateApplicablePercent>19</ram:RateApplicablePercent>"));
    assert!(xml.contains("<ram:TaxTotalAmount currencyID=\"EUR\">48.36</ram:TaxTotalAmount>"));
    assert!(xml.contains("<ram:GrandTotalAmount>312.33</ram:GrandTotalAmount>"));
    assert!(!xml.contains("ExemptionReason"));
}

#[test]
fn cii_cancellation_is_credit_note_with_positive_amounts() {
    let mut doc = sample(true);
    doc.art = DocType::Storno;
    doc.nummer = "GS2026-0001".into();
    doc.faellig = None;
    doc.bezug = Some(("RE2026-0001".into(), NaiveDate::from_ymd_opt(2026, 12, 16).unwrap()));
    for l in &mut doc.positionen {
        l.menge = -l.menge;
    }
    assert!(check(&doc).is_empty(), "{:?}", check(&doc));
    assert_eq!(totals(&doc.positionen, true).brutto, d("-361.50"));
    let xml = cii_xml(&doc);
    assert!(xml.contains("<ram:TypeCode>381</ram:TypeCode>"));
    assert!(xml.contains("<ram:GrandTotalAmount>361.50</ram:GrandTotalAmount>"));
    assert!(xml.contains("<ram:BilledQuantity unitCode=\"C62\">2.5</ram:BilledQuantity>"));
    assert!(xml.contains("<ram:IssuerAssignedID>RE2026-0001</ram:IssuerAssignedID>"));
    assert!(xml.contains("<ram:SpecifiedTradePaymentTerms>"), "BR-CO-25");
    assert!(!xml.contains(">-"), "no negative amounts in a credit note");
}

#[test]
fn template_data_is_formatted() {
    let v = template_data(&sample(true));
    assert_eq!(v["brutto"], "361,50 €");
    assert_eq!(v["positionen"][1]["menge"], "2,5");
    assert_eq!(v["positionen"][1]["einheit_text"], "Stk.");
    assert_eq!(v["leistung"], "10.12.2026");
    assert!(v["hinweise"][0].as_str().unwrap().contains("§ 19 UStG"));
}

/// The layout sample: small business, two accounts, project, customer number
/// and enough lines for a second page.
fn layout_sample() -> Doc {
    let mut doc = sample(true);
    doc.banken.push(Bank { name: "Zweite Beispielbank".into(), inhaber: String::new(), iban: "DE89 3704 0044 0532 0130 00".into(), bic: "COBADEFFXXX".into() });
    doc.kaeufer.id = "10000".into();
    doc.kaeufer.zusatz = "z. Hd. Frau Mustermann".into();
    doc.projekt = Some("Röhrenverstärker Beispiel 2×EL84".into());
    doc.leistung_bis = Some(NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
    let items = [
        ("Gehäuse fräsen und bohren", "1", "C62", "180.00", "Aluminium 3 mm, eloxiert schwarz; Ausbrüche für Röhrenfassungen, Übertrager, Netzbuchse, Lautsprecherklemmen und Potis nach Zeichnung vom 02.12.2026; Beschriftung graviert"),
        ("Netztrafo 2×250 V", "1", "C62", "89.50", "Ringkern 120 VA, Sekundär 2×250 V / 0,2 A und 6,3 V / 3 A, mit Schirmwicklung und Thermosicherung"),
        ("Röhrensatz EL84, gematcht", "1", "SET", "64.00", "2 Stück, im Paar ausgemessen (Anodenstrom und Steilheit bei 250 V), mit Messblatt"),
        ("Platine bestücken", "1", "C62", "75.00", "THT, bleifrei gelötet, Sichtprüfung und Reinigung; Elkos 105 °C Markenware, Koppelkondensatoren Folie"),
        ("Verdrahtung und Inbetriebnahme", "6.5", "HUR", "45.00", "Freiverdrahtung der Röhrenfassungen, Abgleich des Ruhestroms, Brummabgleich, Dauertest über 8 Stunden mit Lastwiderstand"),
        ("Messprotokoll", "1", "LS", "40.00", "Frequenzgang 20 Hz – 20 kHz, Klirrfaktor bei 1 W und Nennleistung, Brummabstand, Ausgangsleistung an 4 und 8 Ohm"),
        ("Kleinteile", "1", "LS", "23.80", "Schrauben, Lötösen, Kabel, Schrumpfschlauch, Gummifüße, Sicherungen"),
        ("Versand versichert", "1", "LS", "16.90", "Paket bis 10 kg, versichert bis 1.000 €, Doppelkarton mit Polsterung"),
    ];
    doc.positionen = items
        .iter()
        .enumerate()
        .map(|(i, (name, m, u, p, desc))| Line {
            nr: i as i64 + 1,
            bezeichnung: (*name).into(),
            beschreibung: (*desc).into(),
            menge: d(m),
            einheit: (*u).into(),
            einzelpreis: d(p),
            kategorie: "E".into(),
            satz: Decimal::ZERO,
        })
        .collect();
    doc
}

#[test]
fn customer_number_project_and_intro() {
    let doc = layout_sample();
    assert!(check(&doc).is_empty(), "{:?}", check(&doc));
    let xml = cii_xml(&doc);
    let buyer = &xml[xml.find("<ram:BuyerTradeParty>").unwrap()..];
    let flat = |s: &str| s.split_whitespace().collect::<String>();
    assert!(flat(buyer).starts_with("<ram:BuyerTradeParty><ram:ID>10000</ram:ID><ram:Name>"), "{}", &buyer[..120]);
    let seller = &xml[xml.find("<ram:SellerTradeParty>").unwrap()..];
    // BR-CO-26: without USt-IdNr. the Steuernummer identifies the seller (BT-29)
    assert!(flat(seller).starts_with("<ram:SellerTradeParty><ram:ID>123/456/78901</ram:ID><ram:Name>"), "{}", &seller[..120]);
    let mut with_vat_id = layout_sample();
    with_vat_id.verkaeufer.ustidnr = "DE999999999".into();
    let xml = cii_xml(&with_vat_id);
    let seller = &xml[xml.find("<ram:SellerTradeParty>").unwrap()..];
    assert!(flat(seller).starts_with("<ram:SellerTradeParty><ram:Name>"), "BT-31 is enough, no BT-29");
    let v = template_data(&doc);
    assert_eq!(v["kundennr"], "10000");
    assert_eq!(v["projekt"], "Röhrenverstärker Beispiel 2×EL84");
    assert_eq!(v["einleitung"], default_intro(DocType::Rechnung));
    assert_eq!(v["banken"].as_array().unwrap().len(), 2);
    let plain = template_data(&sample(true));
    assert!(plain["kundennr"].is_null() && plain["projekt"].is_null());
}

/// Renders the layout sample (needs Liberation Sans); with
/// `ELAGER_INVOICE_FIXTURES` set it writes `beispiel-layout.pdf` there.
#[test]
fn layout_sample_renders_two_pages() {
    let doc = layout_sample();
    let pdf = crate::domain::invoicepdf::render(crate::domain::invoicepdf::DEFAULT_TEMPLATE, &template_data(&doc), &cii_xml(&doc), None, doc.datum).unwrap();
    if let Some(dir) = std::env::var_os("ELAGER_INVOICE_FIXTURES") {
        let dir = std::path::PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("beispiel-layout.pdf"), &pdf).unwrap();
    }
    // the IBAN is set with non-breaking spaces
    let text = pdf_extract::extract_text_from_mem(&pdf).unwrap().replace('\u{a0}', " ");
    for want in ["Projekt: Röhrenverstärker", "Kundennr.", "10000", "Vielen Dank für Ihren Auftrag", "DE89 3704 0044 0532 0130 00", "Seite 2 von 2"] {
        assert!(text.contains(want), "{want} fehlt:\n{text}");
    }
    // the last line goes with the total onto page 2, under the table header again
    assert_eq!(text.matches("Einzelpreis").count(), 2, "{text}");
}

#[test]
fn foreign_country_in_capitals() {
    let mut doc = sample(true);
    assert!(template_data(&doc)["kaeufer_land"].is_null(), "domestic: no country line");
    doc.kaeufer.land = "AT".into();
    assert_eq!(template_data(&doc)["kaeufer_land"], "ÖSTERREICH");
    doc.kaeufer.land = "JP".into();
    assert_eq!(template_data(&doc)["kaeufer_land"], "JP", "unknown name: the code");
    let pdf = crate::domain::invoicepdf::render(crate::domain::invoicepdf::DEFAULT_TEMPLATE, &template_data(&sample_at()), &cii_xml(&sample_at()), None, sample_at().datum).unwrap();
    let text = pdf_extract::extract_text_from_mem(&pdf).unwrap();
    assert!(text.contains("ÖSTERREICH"), "{text}");
    assert!(!text.split_whitespace().collect::<Vec<_>>().join(" ").contains("USt %"), "no VAT column for a small business");
}

fn sample_at() -> Doc {
    let mut doc = sample(true);
    doc.kaeufer.land = "AT".into();
    doc
}
