// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The statement parsers on small synthetic files (invented names, IBANs
//! with valid check digits, no real bank data).

use super::*;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn day(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

pub(crate) const OWN_IBAN: &str = "DE02120300000000202051";
pub(crate) const CUSTOMER_IBAN: &str = "DE89370400440532013000";
pub(crate) const SUPPLIER_IBAN: &str = "DE70500105171234567890";

/// A CAMT.053 day statement in version `v` (02 or 08): a payment received
/// with an invoice number, a direct debit to a supplier, a bank fee and a
/// pending entry.
pub(crate) fn camt053(v: &str, invoice: &str, amount: &str) -> String {
    let party = |tag: &str, name: &str| {
        if v == "08" {
            format!("<{tag}><Pty><Nm>{name}</Nm></Pty></{tag}>")
        } else {
            format!("<{tag}><Nm>{name}</Nm></{tag}>")
        }
    };
    let sts = |s: &str| if v == "08" { format!("<Sts><Cd>{s}</Cd></Sts>") } else { format!("<Sts>{s}</Sts>") };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.{v}">
 <BkToCstmrStmt>
  <GrpHdr><MsgId>MSG-1</MsgId><CreDtTm>2009-03-31T18:00:00</CreDtTm></GrpHdr>
  <Stmt>
   <Id>STMT-2009-03</Id>
   <ElctrncSeqNb>12</ElctrncSeqNb>
   <FrToDt><FrDtTm>2009-03-01T00:00:00</FrDtTm><ToDtTm>2009-03-31T23:59:59</ToDtTm></FrToDt>
   <Acct><Id><IBAN>{OWN_IBAN}</IBAN></Id><Ccy>EUR</Ccy></Acct>
   <Bal><Tp><CdOrPrtry><Cd>OPBD</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">1000.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2009-03-01</Dt></Dt></Bal>
   <Bal><Tp><CdOrPrtry><Cd>CLBD</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">1188.40</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>2009-03-31</Dt></Dt></Bal>
   <Ntry>
    <Amt Ccy="EUR">{amount}</Amt><CdtDbtInd>CRDT</CdtDbtInd>{}
    <BookgDt><Dt>2009-03-10</Dt></BookgDt><ValDt><Dt>2009-03-11</Dt></ValDt>
    <AcctSvcrRef>BANKREF-0001</AcctSvcrRef>
    <AddtlNtryInf>SEPA-Gutschrift</AddtlNtryInf>
    <NtryDtls><TxDtls>
     <Refs><EndToEndId>E2E-77</EndToEndId></Refs>
     <RltdPties>{}<DbtrAcct><Id><IBAN>{CUSTOMER_IBAN}</IBAN></Id></DbtrAcct></RltdPties>
     <RltdAgts><DbtrAgt><FinInstnId><BIC>COBADEFFXXX</BIC></FinInstnId></DbtrAgt></RltdAgts>
     <RmtInf><Ustrd>Rechnung {invoice} vielen</Ustrd><Ustrd>Dank</Ustrd></RmtInf>
    </TxDtls></NtryDtls>
   </Ntry>
   <Ntry>
    <Amt Ccy="EUR">50.00</Amt><CdtDbtInd>DBIT</CdtDbtInd>{}
    <BookgDt><Dt>2009-03-15</Dt></BookgDt><ValDt><Dt>2009-03-15</Dt></ValDt>
    <AcctSvcrRef>NONREF</AcctSvcrRef>
    <NtryDtls><TxDtls>
     <RltdPties>{}<CdtrAcct><Id><IBAN>{SUPPLIER_IBAN}</IBAN></Id></CdtrAcct></RltdPties>
     <RmtInf><Ustrd>Kundennr 4711 Lieferung</Ustrd></RmtInf>
    </TxDtls></NtryDtls>
   </Ntry>
   <Ntry>
    <Amt Ccy="EUR">4.60</Amt><CdtDbtInd>DBIT</CdtDbtInd>{}
    <BookgDt><Dt>2009-03-31</Dt></BookgDt>
    <AcctSvcrRef>BANKREF-0003</AcctSvcrRef>
    <AddtlNtryInf>Kontoführung</AddtlNtryInf>
   </Ntry>
   <Ntry>
    <Amt Ccy="EUR">9.99</Amt><CdtDbtInd>DBIT</CdtDbtInd>{}
    <BookgDt><Dt>2009-03-31</Dt></BookgDt>
   </Ntry>
  </Stmt>
 </BkToCstmrStmt>
</Document>"#,
        sts("BOOK"),
        party("Dbtr", "Erika Mustermann"),
        sts("BOOK"),
        party("Cdtr", "Bauteilhandel Beispiel GmbH"),
        sts("BOOK"),
        sts("PDNG"),
    )
}

#[test]
fn camt053_v02_and_v08() {
    for v in ["02", "08"] {
        let st = parse("auszug.xml", camt053(v, "RE2009-0001", "243.00").as_bytes()).unwrap();
        assert_eq!(st.format, CAMT053, "{v}");
        assert_eq!(st.iban.as_deref(), Some(OWN_IBAN));
        assert_eq!(st.nummer.as_deref(), Some("12"));
        assert_eq!((st.von, st.bis), (Some(day("2009-03-01")), Some(day("2009-03-31"))));
        assert_eq!((st.anfangssaldo, st.endsaldo, st.endsaldo_datum), (Some(d("1000.00")), Some(d("1188.40")), Some(day("2009-03-31"))));
        assert_eq!(st.zeilen.len(), 3, "{v}: the pending entry is skipped");
        assert!(st.hinweise.iter().any(|h| h.contains("BOOK")), "{:?}", st.hinweise);
        let a = &st.zeilen[0];
        assert_eq!((a.buchungstag, a.valuta, a.betrag), (day("2009-03-10"), Some(day("2009-03-11")), d("243.00")));
        assert_eq!(a.gegen_name.as_deref(), Some("Erika Mustermann"), "{v}");
        assert_eq!(a.gegen_iban.as_deref(), Some(CUSTOMER_IBAN));
        assert_eq!(a.gegen_bic.as_deref(), Some("COBADEFFXXX"));
        assert_eq!(a.zweck.as_deref(), Some("Rechnung RE2009-0001 vielen Dank"));
        assert_eq!((a.referenz.as_deref(), a.end_to_end.as_deref()), (Some("BANKREF-0001"), Some("E2E-77")));
        let b = &st.zeilen[1];
        assert_eq!(b.betrag, d("-50.00"));
        assert_eq!(b.referenz, None, "NONREF is no reference");
        assert_eq!((b.gegen_name.as_deref(), b.gegen_iban.as_deref()), (Some("Bauteilhandel Beispiel GmbH"), Some(SUPPLIER_IBAN)));
        let c = &st.zeilen[2];
        assert_eq!((c.betrag, c.zweck.as_deref()), (d("-4.60"), Some("Kontoführung")));
    }
}

#[test]
fn camt052_intraday_and_batch() {
    let xml = format!(
        r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.052.001.02"><BkToCstmrAcctRpt>
<Rpt><Id>R1</Id><Acct><Id><IBAN>{OWN_IBAN}</IBAN></Id></Acct>
<Bal><Tp><CdOrPrtry><Cd>ITBD</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">80.00</Amt><CdtDbtInd>DBIT</CdtDbtInd><Dt><DtTm>2009-04-02T12:00:00</DtTm></Dt></Bal>
<Ntry><Amt Ccy="EUR">30.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Sts>BOOK</Sts><BookgDt><DtTm>2009-04-02T09:12:00</DtTm></BookgDt><AcctSvcrRef>SAMMEL-9</AcctSvcrRef>
<NtryDtls>
 <TxDtls><Amt Ccy="EUR">10.00</Amt><RmtInf><Ustrd>Teil A</Ustrd></RmtInf></TxDtls>
 <TxDtls><Amt Ccy="EUR">20.00</Amt><RmtInf><Ustrd>Teil B</Ustrd></RmtInf></TxDtls>
</NtryDtls></Ntry>
</Rpt></BkToCstmrAcctRpt></Document>"#
    );
    let st = parse("umsaetze.xml", xml.as_bytes()).unwrap();
    assert_eq!(st.format, CAMT052);
    assert_eq!((st.endsaldo, st.endsaldo_datum), (Some(d("-80.00")), Some(day("2009-04-02"))));
    assert_eq!(st.zeilen.len(), 2, "a batch with amounts per detail is split");
    assert_eq!((st.zeilen[0].betrag, st.zeilen[0].referenz.as_deref()), (d("10.00"), Some("SAMMEL-9/1")));
    assert_eq!((st.zeilen[1].betrag, st.zeilen[1].zweck.as_deref()), (d("20.00"), Some("Teil B")));
    assert_eq!((st.von, st.bis), (Some(day("2009-04-02")), Some(day("2009-04-02"))));
}

#[test]
fn camt_refusals() {
    let other = "<Document xmlns=\"urn:iso:std:iso:20022:tech:xsd:pain.001.001.03\"><CstmrCdtTrfInitn/></Document>";
    assert!(parse("x.xml", other.as_bytes()).unwrap_err().to_string().contains("CAMT"));
    let v9 = camt053("02", "X", "1.00").replace("camt.053.001.02", "camt.053.001.09");
    assert!(parse("x.xml", v9.as_bytes()).unwrap_err().to_string().contains(".001.09"));
    let two = camt053("02", "X", "1.00").replace("</Stmt>", &format!("</Stmt><Stmt><Acct><Id><IBAN>{CUSTOMER_IBAN}</IBAN></Id></Acct></Stmt>"));
    assert!(parse("x.xml", two.as_bytes()).unwrap_err().to_string().contains("mehrerer Konten"));
    let dtd = "<?xml version=\"1.0\"?><!DOCTYPE d [<!ENTITY x \"y\">]><Document/>";
    assert!(parse("x.xml", dtd.as_bytes()).is_err(), "no DTD");
    assert!(parse("leer.xml", b"  \n").unwrap_err().to_string().contains("leer"));
}

pub(crate) fn mt940_sample() -> String {
    [
        ":20:STARTUMSE",
        ":25:12030000/0000202051",
        ":28C:00005/001",
        ":60F:C090301EUR1000,00",
        ":61:0903100310CR243,00NTRFNONREF//BANK-61-1",
        ":86:166?00SEPA-GUTSCHRIFT?100001?20EREF+E2E-77 SVWZ+Rechnung RE2",
        "009-0001?21 vielen Dank?30COBADEFFXXX?3" ,
        "1DE89370400440532013000?32Erika Muster?33mann",
        ":61:0903150315DR50,00NDDTNONREF",
        ":86:105?00SEPA-LASTSCHRIFT?20Kundennr 4711?32Bauteilhandel Beispi?33el GmbH",
        ":61:0903310331D4,60NCHGNONREF//BANK-61-3",
        ":86:805?00ABSCHLUSS?20Kontofuehrung",
        ":62F:C090331EUR1188,40",
        "-",
    ]
    .join("\r\n")
}

#[test]
fn mt940_german_subfields() {
    let st = parse("auszug.sta", mt940_sample().as_bytes()).unwrap();
    assert_eq!(st.format, MT940);
    assert_eq!(st.iban, None, "BLZ/account is no IBAN");
    assert_eq!(st.konto_text.as_deref(), Some("12030000/0000202051"));
    assert_eq!(st.nummer.as_deref(), Some("00005/001"));
    assert_eq!((st.anfangssaldo, st.endsaldo, st.endsaldo_datum), (Some(d("1000.00")), Some(d("1188.40")), Some(day("2009-03-31"))));
    assert_eq!(st.zeilen.len(), 3);
    let a = &st.zeilen[0];
    assert_eq!((a.buchungstag, a.betrag, a.referenz.as_deref()), (day("2009-03-10"), d("243.00"), Some("BANK-61-1")));
    assert_eq!(a.gegen_name.as_deref(), Some("Erika Mustermann"));
    assert_eq!(a.gegen_iban.as_deref(), Some(CUSTOMER_IBAN));
    assert_eq!(a.gegen_bic.as_deref(), Some("COBADEFFXXX"));
    assert_eq!(a.buchungstext.as_deref(), Some("SEPA-GUTSCHRIFT"));
    assert_eq!(a.end_to_end.as_deref(), Some("E2E-77"));
    assert!(a.zweck.as_deref().unwrap().contains("Rechnung RE2009-0001 vielen Dank"), "{:?}", a.zweck);
    let b = &st.zeilen[1];
    assert_eq!((b.betrag, b.referenz.as_deref(), b.gegen_name.as_deref()), (d("-50.00"), None, Some("Bauteilhandel Beispiel GmbH")));
    assert_eq!(b.zweck.as_deref(), Some("Kundennr 4711"));
    assert_eq!(st.zeilen[2].betrag, d("-4.60"));
    // an IBAN in :25:, the entry date in the next year, a reversal
    let s2 = ":20:X\n:25:DE02120300000000202051EUR\n:60F:C091231EUR0,00\n:61:0912310101C5,00NTRFNONREF\n:86:Neujahr\n:61:091231RC1,00NTRFNONREF\n:62F:C100101EUR4,00\n-";
    let st = parse("b.sta", s2.as_bytes()).unwrap();
    assert_eq!(st.iban.as_deref(), Some(OWN_IBAN));
    assert_eq!(st.zeilen[0].buchungstag, day("2010-01-01"));
    assert_eq!(st.zeilen[0].zweck.as_deref(), Some("Neujahr"));
    assert_eq!((st.zeilen[1].betrag, st.zeilen[1].buchungstext.as_deref()), (d("-1.00"), Some("Rückbuchung")));
    // Windows-1252 umlauts
    let latin = encoding_rs::WINDOWS_1252.encode(":20:X\n:25:1/2\n:60F:C090101EUR0,00\n:61:090102C1,00NTRFNONREF\n:86:Gebühr zurück\n:62F:C090102EUR1,00\n-").0.into_owned();
    assert_eq!(parse("c.sta", &latin).unwrap().zeilen[0].zweck.as_deref(), Some("Gebühr zurück"));
    assert!(parse("d.sta", b":20:X\n:25:1/2\n:60F:C090101EUR0,00\n:61:kaputt\n-").unwrap_err().to_string().contains(":61:"));
}

pub(crate) fn paypal_de() -> String {
    [
        "\u{feff}\"Datum\";\"Uhrzeit\";\"Zeitzone\";\"Name\";\"Typ\";\"Status\";\"Währung\";\"Brutto\";\"Gebühr\";\"Netto\";\"Absender E-Mail-Adresse\";\"Transaktionscode\";\"Guthaben\";\"Betreff\";\"Hinweis\";\"Rechnungsnummer\";\"Zugehöriger Transaktionscode\"",
        "\"05.03.2009\";\"12:00:00\";\"CET\";\"Bauteilhandel Beispiel GmbH\";\"PayPal Express-Zahlung\";\"Abgeschlossen\";\"EUR\";\"-1.234,50\";\"0,00\";\"-1.234,50\";\"\";\"PP-0003\";\"265,50\";\"Bestellung 99\";\"\";\"\";\"\"",
        "\"04.03.2009\";\"10:00:00\";\"CET\";\"Kunde Sieben\";\"Zahlung im Einzug\";\"Ausstehend\";\"EUR\";\"10,00\";\"0,00\";\"10,00\";\"\";\"PP-0002\";\"1.500,00\";\"\";\"\";\"\";\"\"",
        "\"02.03.2009\";\"09:30:00\";\"CET\";\"Erika Mustermann\";\"Zahlung erhalten\";\"Abgeschlossen\";\"EUR\";\"500,00\";\"-10,25\";\"489,75\";\"erika@example.org\";\"PP-0001\";\"1.500,00\";\"Rechnung RE2009-0002\";\"Danke\";\"RE2009-0002\";\"\"",
        "\"01.03.2009\";\"08:00:00\";\"CET\";\"Shop USA\";\"Zahlung\";\"Abgeschlossen\";\"USD\";\"-5,00\";\"0,00\";\"-5,00\";\"\";\"PP-0000\";\"1.010,25\";\"\";\"\";\"\";\"\"",
    ]
    .join("\r\n")
}

#[test]
fn paypal_german_export() {
    let st = parse("Download.CSV", paypal_de().as_bytes()).unwrap();
    assert_eq!(st.format, PAYPAL);
    assert_eq!(st.zeilen.len(), 3, "{:?}", st.zeilen);
    // in time order: the payment, its fee, the purchase
    let (a, fee, b) = (&st.zeilen[0], &st.zeilen[1], &st.zeilen[2]);
    assert_eq!((a.betrag, a.referenz.as_deref(), a.gegen_name.as_deref()), (d("500.00"), Some("PP-0001"), Some("Erika Mustermann")));
    assert!(a.zweck.as_deref().unwrap().contains("RE2009-0002"), "{:?}", a.zweck);
    assert_eq!(a.saldo_nach, None, "the balance stands on the fee line");
    assert_eq!((fee.betrag, fee.referenz.as_deref(), fee.saldo_nach), (d("-10.25"), Some("PP-0001-GEBUEHR"), Some(d("1500.00"))));
    assert_eq!((b.betrag, b.buchungstag), (d("-1234.50"), day("2009-03-05")));
    assert_eq!((st.endsaldo, st.endsaldo_datum), (Some(d("265.50")), Some(day("2009-03-05"))));
    assert!(st.hinweise.iter().any(|h| h.contains("nicht abgeschlossen")), "{:?}", st.hinweise);
    assert!(st.hinweise.iter().any(|h| h.contains("fremder Währung")), "{:?}", st.hinweise);
    assert_eq!((st.von, st.bis), (Some(day("2009-03-02")), Some(day("2009-03-05"))));
}

#[test]
fn paypal_english_comma_any_column_order() {
    let csv = "Transaction ID,Gross,Date,Name,Status,Currency,Fee,Balance,Type\nT-1,\"1,250.00\",2009-03-02,Kunde Sieben,Completed,EUR,-2.10,\"1,247.90\",Payment\n";
    let st = parse("x.csv", csv.as_bytes()).unwrap();
    assert_eq!(st.zeilen.len(), 2);
    assert_eq!((st.zeilen[0].betrag, st.zeilen[1].betrag), (d("1250.00"), d("-2.10")));
    assert_eq!(st.endsaldo, Some(d("1247.90")));
    let slash = "Datum;Brutto;Transaktionscode\n03/02/2009;1,00;T\n";
    assert!(parse("x.csv", slash.as_bytes()).unwrap_err().to_string().contains("nicht lesbar"));
    assert!(parse("x.csv", b"a;b\n1;2\n").unwrap_err().to_string().contains("Transaktionscode"));
}

#[test]
fn amounts() {
    for (s, v) in [("1.234,56", "1234.56"), ("-12,34", "-12.34"), ("1,234.56", "1234.56"), ("12.50", "12.50"), ("7", "7"), ("0,00", "0.00")] {
        assert_eq!(csv_amount(s), Some(d(v)), "{s}");
    }
    for s in ["1.234", "abc", "", "1,2"] {
        assert_eq!(csv_amount(s), None, "{s}");
    }
}

#[test]
fn camt_batch_kept_when_details_do_not_add_up() {
    let entry = |details: &str| {
        format!(
            r#"<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.02"><BkToCstmrStmt><Stmt><Id>S</Id><Acct><Id><IBAN>{OWN_IBAN}</IBAN></Id></Acct>
<Ntry><Amt Ccy="EUR">30.00</Amt><CdtDbtInd>CRDT</CdtDbtInd><Sts>BOOK</Sts><BookgDt><Dt>2009-04-02</Dt></BookgDt><AcctSvcrRef>SAMMEL-10</AcctSvcrRef>
<NtryDtls>{details}</NtryDtls></Ntry></Stmt></BkToCstmrStmt></Document>"#
        )
    };
    // 10 + 15 is not 30: one line over the whole amount, with a note
    let short = entry(r#"<TxDtls><Amt Ccy="EUR">10.00</Amt></TxDtls><TxDtls><Amt Ccy="EUR">15.00</Amt></TxDtls>"#);
    let st = parse("a.xml", short.as_bytes()).unwrap();
    assert_eq!(st.zeilen.len(), 1);
    assert_eq!((st.zeilen[0].betrag, st.zeilen[0].referenz.as_deref()), (d("30.00"), Some("SAMMEL-10")));
    assert!(st.hinweise.iter().any(|h| h.contains("Sammelbuchung")), "{:?}", st.hinweise);
    // another currency in a detail: kept as one line as well
    let usd = entry(r#"<TxDtls><Amt Ccy="USD">10.00</Amt></TxDtls><TxDtls><Amt Ccy="EUR">20.00</Amt></TxDtls>"#);
    let st = parse("b.xml", usd.as_bytes()).unwrap();
    assert_eq!((st.zeilen.len(), st.zeilen[0].betrag), (1, d("30.00")));
}
