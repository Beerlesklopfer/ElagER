// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The reader of order confirmations. The Sichtboxen example rebuilds the
//! structure of a real confirmation (text made from HTML by a mail program,
//! cells glued together); names and amounts of the other lines are invented.

use super::*;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// The text of a real Sichtboxen confirmation as the mail
/// program makes it from its HTML: the cells of the Warenkorb table glued
/// together, the € after each line total wrapped onto the next line. Only the
/// customer name, customer number and order number are replaced by invented
/// values (12345, 54321); item numbers, prices and layout are as received.
pub(crate) const SICHTBOXEN: &str = "Bestellung 54321 auf SichtboxenHallo Max Mustermann,
\t\tvielen Dank, wir haben Ihre Bestellung
erhalten!Ihre Auftragsdetails:
\t\t\t
Kundennummer: 12345
Bestellnummer: 54321
Name: Max Mustermann
Datum: 19.12.2026
Zahlungsweise: Paypal
Betrag: 83,09 €

\t\t\tIhre Zahlmethode: Paypal
\t
\t\tWarenkorb:
\t\t
\t\t\tArtnrArtikelAnzahlEinzelpreisGesamtpreis45553310St.
Quer Trennstege E3122,4000 €28,80
€455610Ersatzschublade E3100,2500 €2,50
€464660Kleinteilmagazin PRO 53/100142,0000
€42,00 €
\t\t\tSumme: 73,30 €
\t\t\tVersandkosten: 9,79 €
\t\t\tGESAMTSUMME: 83,09 €
\t\t\t\t
\t\t\t\tPreise inklusive Mehrwertssteuer.
";

/// The same confirmation with every € on the line of its amount (another mail
/// program, same cells).
pub(crate) const SICHTBOXEN_GLUED: &str = "Bestellung 54321 auf SichtboxenHallo Max Mustermann,
\t\tvielen Dank, wir haben Ihre Bestellung
erhalten!Ihre Auftragsdetails:
\t\t\t
Kundennummer: 12345
Bestellnummer: 54321
Name: Max Mustermann
Datum: 19.12.2026
Zahlungsweise: Paypal
Betrag: 83,09 €

\t\t\tIhre Zahlmethode: Paypal
\t
\t\tWarenkorb:
\t\t
\t\t\tArtnrArtikelAnzahlEinzelpreisGesamtpreis45553310St.
Quer Trennstege E3122,4000 €28,80 €455610Ersatzschublade E3100,2500 €2,50 €464660Kleinteilmagazin PRO 53/100142,0000 €42,00 €
\t\t\tSumme: 73,30 €
\t\t\tVersandkosten: 9,79 €
\t\t\tGESAMTSUMME: 83,09 €
\t\t\t\t
\t\t\t\tPreise inklusive Mehrwertssteuer.
";

pub(crate) const SICHTBOXEN_SUBJECT: &str = "Bestellung 54321 auf Sichtboxen";

/// The head of the real confirmation (regression: the € wrapped after a line
/// total made the reader panic, "slice index starts at 40 but ends at 39").
#[test]
fn sichtboxen_head() {
    for text in [SICHTBOXEN, SICHTBOXEN_GLUED] {
        let p = parse(Some(SICHTBOXEN_SUBJECT), text, &[]);
        assert_eq!(p.auftrag.as_deref(), Some("54321"));
        assert_eq!(p.kunden_nr.as_deref(), Some("12345"));
        assert_eq!(p.datum, NaiveDate::from_ymd_opt(2026, 12, 19));
        assert_eq!(p.versand, Some(d("9.79")));
        assert_eq!(p.summe, Some(d("83.09")));
        assert_eq!(p.zahlungsart.as_deref(), Some("PayPal"));
        assert_eq!(p.waehrung.as_deref(), Some("EUR"));
        assert!(!p.netto, "Preise inklusive Mehrwertsteuer: gross");
        assert_eq!(p.bezug, None);
    }
}

fn assert_sichtboxen_lines(p: &Parsed) {
    assert_eq!(p.positionen.len(), 3, "{:#?}", p.positionen);
    let l = &p.positionen;
    assert_eq!(l[0].artikel_nr.as_deref(), Some("455533"));
    assert_eq!(l[0].bezeichnung.as_deref(), Some("10St. Quer Trennstege E3"));
    assert_eq!((l[0].menge, l[0].einzelpreis, l[0].gesamtpreis), (Some(d("12")), Some(d("2.4")), Some(d("28.80"))));
    assert_eq!(l[1].artikel_nr.as_deref(), Some("455610"));
    assert_eq!(l[1].bezeichnung.as_deref(), Some("Ersatzschublade E3"));
    assert_eq!((l[1].menge, l[1].einzelpreis, l[1].gesamtpreis), (Some(d("10")), Some(d("0.25")), Some(d("2.50"))));
    assert_eq!(l[2].artikel_nr.as_deref(), Some("464660"));
    assert_eq!(l[2].bezeichnung.as_deref(), Some("Kleinteilmagazin PRO 53/100"));
    assert_eq!((l[2].menge, l[2].einzelpreis, l[2].gesamtpreis), (Some(d("1")), Some(d("42")), Some(d("42.00"))));
    assert!(l.iter().all(|x| !x.unklar), "{l:#?}");
}

/// Without known numbers: the glued article numbers are cut at the length of
/// the clear ones, the quantity glued to the price found by the total.
#[test]
fn sichtboxen_positions_without_known_numbers() {
    for text in [SICHTBOXEN, SICHTBOXEN_GLUED] {
        let p = parse(Some(SICHTBOXEN_SUBJECT), text, &[]);
        assert_sichtboxen_lines(&p);
        // the same with CRLF line breaks, as in the mail
        assert_sichtboxen_lines(&parse(Some(SICHTBOXEN_SUBJECT), &text.replace('\n', "\r\n"), &[]));
        assert!(p.hinweise.is_empty(), "{:?}", p.hinweise);
    }
}

/// The known order numbers of the supplier cut the glued numbers as well.
#[test]
fn sichtboxen_positions_with_known_numbers() {
    let known = vec!["455533".to_string(), "455610".to_string(), "464660".to_string()];
    assert_sichtboxen_lines(&parse(Some(SICHTBOXEN_SUBJECT), SICHTBOXEN, &known));
    // only the first row: no clear number to take the length from
    let one = "Warenkorb:\nArtnrArtikelAnzahlEinzelpreisGesamtpreis45553310St.\nQuer Trennstege E3122,4000 €28,80\n€\nSumme: 28,80 €";
    let p = parse(None, one, &known);
    assert_eq!(p.positionen.len(), 1, "{:#?}", p.positionen);
    assert_eq!(p.positionen[0].artikel_nr.as_deref(), Some("455533"));
    assert_eq!(p.positionen[0].menge, Some(d("12")));
    // without them the number cannot be cut: unklar, raw text kept
    let p = parse(None, one, &[]);
    assert!(p.positionen[0].unklar);
    assert_eq!(p.positionen[0].artikel_nr, None);
    assert!(p.positionen[0].roh.contains("45553310St."), "{}", p.positionen[0].roh);
    assert_eq!(p.positionen[0].menge, Some(d("12")), "quantity and price stay clear");
    assert!(p.hinweise.iter().any(|h| h.contains("nicht eindeutig")));
}

/// The reader never panics: cut-off and odd variants of the real text.
/// A panic in `parse` itself becomes a note.
#[test]
fn sichtboxen_variants_do_not_panic() {
    let cs: Vec<char> = SICHTBOXEN.chars().collect();
    for n in (0..cs.len()).step_by(7) {
        let t: String = cs[..n].iter().collect();
        // parse_text: without the catch_unwind of parse, a panic fails here
        let _ = parse_text(None, &t, &[]);
        let _ = parse_text(None, &t.replace('\n', ""), &[]);
        let _ = parse_text(None, &t.replace('€', "\n€\n"), &[]);
        let _ = parse_text(None, &t.replace('\t', ""), &["455533".to_string()]);
    }
}

/// Two splits of the glued digits fit the total: unklar, never a guess.
#[test]
fn ambiguous_split_is_unclear() {
    // 1 × 11,00 = 11,00 and 11 × 1,00 = 11,00
    let text = "Artnr Artikel Anzahl Einzelpreis Gesamtpreis\n123456 Kabel A111,00 €11,00 €\nSumme 11,00 €";
    let p = parse(None, text, &[]);
    assert_eq!(p.positionen.len(), 1);
    let l = &p.positionen[0];
    assert!(l.unklar, "{l:#?}");
    assert_eq!(l.menge, None);
    assert_eq!(l.gesamtpreis, Some(d("11.00")));
    assert!(l.roh.contains("Kabel A111,00"));
}

/// A plain text table with spaces (as in many PDF texts), net prices, our reference.
#[test]
fn spaced_table_net_prices() {
    let text = "Auftragsbestätigung\nAuftragsnummer: A-77812\nIhre Bestellung: BE2026-0007 vom 17.12.2026\nKunden-Nr. K 4711\nDatum: 19.12.2026\n\
                Pos. Artikelnr. Bezeichnung Menge Einzelpreis Gesamt\n\
                1 SMD-0603-10K Widerstand 10k 0603 100 St. 0,02 € 2,00 €\n\
                2 BC547B Transistor NPN 25 0,08 € 2,00 €\n\
                Nettobetrag 4,00 €\nVersand 3,50 €\nalle Preise zzgl. MwSt.\nGesamtbetrag 8,93 €";
    let p = parse(Some("Auftragsbestätigung A-77812"), text, &[]);
    assert_eq!(p.auftrag.as_deref(), Some("A-77812"));
    assert_eq!(p.bezug.as_deref(), Some("BE2026-0007"));
    assert_eq!(p.datum, NaiveDate::from_ymd_opt(2026, 12, 19));
    assert!(p.netto);
    assert_eq!(p.versand, Some(d("3.50")));
    assert_eq!(p.summe, Some(d("8.93")));
    assert_eq!(p.zahlungsart, None, "no label: no payment method guessed");
    assert_eq!(p.positionen.len(), 2, "{:#?}", p.positionen);
    assert_eq!(p.positionen[0].artikel_nr.as_deref(), Some("SMD-0603-10K"));
    assert_eq!(p.positionen[0].bezeichnung.as_deref(), Some("Widerstand 10k 0603"));
    assert_eq!(p.positionen[0].menge, Some(d("100")));
    assert_eq!(p.positionen[1].artikel_nr.as_deref(), Some("BC547B"));
    assert_eq!(p.positionen[1].menge, Some(d("25")));
}

/// The HTML of a shop mail: cells become tab separated and are read by column.
#[test]
fn html_table_by_columns() {
    let html = "<html><head><style>td{x}</style></head><body><p>Bestellnummer: 54321</p>\
                <table><tr><th>Artnr</th><th>Artikel</th><th>Anzahl</th><th>Einzelpreis</th><th>Gesamtpreis</th></tr>\
                <tr>\n <td>455533</td><td>10St. Quer Trennstege E3</td><td>12</td><td>2,4000&nbsp;&euro;</td><td>28,80 &euro;</td></tr>\
                <tr><td>464660</td><td>Sichtbox E3 blau</td><td>4</td><td>3,9900 €</td><td>15,96 €</td></tr>\
                <tr><td></td><td>Gutschein</td><td>1</td><td>-1,00 €</td><td>-1,00 €</td></tr>\
                </table><p>Versandkosten: 5,95 &euro;<br>Gesamtsumme: 43,71 &euro;</p></body></html>";
    let text = html_to_text(html);
    assert!(text.contains("Artnr\tArtikel\tAnzahl"), "{text}");
    assert!(!text.contains("td{x}"));
    let p = parse(None, &text, &[]);
    assert_eq!(p.auftrag.as_deref(), Some("54321"));
    assert_eq!(p.positionen.len(), 3, "{:#?}", p.positionen);
    assert_eq!(p.positionen[0].artikel_nr.as_deref(), Some("455533"));
    assert_eq!(p.positionen[0].bezeichnung.as_deref(), Some("10St. Quer Trennstege E3"));
    assert_eq!(p.positionen[0].menge, Some(d("12")));
    assert_eq!(p.positionen[0].einzelpreis, Some(d("2.4")));
    assert_eq!(p.positionen[1].gesamtpreis, Some(d("15.96")));
    // an empty first cell keeps the columns in place
    assert_eq!(p.positionen[2].artikel_nr, None);
    assert_eq!(p.positionen[2].bezeichnung.as_deref(), Some("Gutschein"));
    assert_eq!(p.versand, Some(d("5.95")));
    assert_eq!(p.summe, Some(d("43.71")));
}

#[test]
fn detection() {
    let files = vec!["auftragsbestatigung_54321.pdf".to_string()];
    assert!(detect("Bestellung 54321 auf Sichtboxen", SICHTBOXEN, &[]).is_ab());
    assert!(detect("Ihr Einkauf", "Text", &files).strong);
    assert!(detect("Auftragsbestätigung 4711", "", &[]).strong);
    assert!(detect("Order confirmation #123", "", &[]).is_ab());
    // an invoice or shipping notice that names the order is no confirmation
    assert!(!detect("Rechnung zu Bestellung 54321", "", &[]).is_ab());
    assert!(!detect("Versandbestätigung Bestellung 54321", "", &[]).is_ab());
    // unless it says so
    assert!(detect("Rechnung und Auftragsbestätigung 54321", "", &[]).is_ab());
    assert!(!detect("Newsletter Dezember", "Neue Produkte", &[]).is_ab());
    assert!(!detect("Bestellungen im Dezember", "", &[]).is_ab());
}

#[test]
fn amounts() {
    let c = Chars::new("1.234,56 € und 2.40 EUR, € 3,5000 und 12 Stück, 19%");
    let m = scan_money(&c.cs);
    let v: Vec<String> = m.iter().map(|x| x.value.to_string()).collect();
    assert_eq!(v, vec!["1234.56", "2.40", "3.5000"]);
    assert!(m.iter().all(|x| x.currency));
    assert!(m[0].grouped);
    assert_eq!(parse_num("12 St."), Some(d("12")));
    assert_eq!(parse_num("1.000"), Some(d("1000")));
    assert_eq!(parse_num("2,5"), Some(d("2.5")));
}

#[test]
fn dates() {
    for (t, want) in [("Datum: 18.12.2026", (2026, 12, 18)), ("Bestelldatum 2026-12-03", (2026, 12, 3)), ("Datum: 1. Dezember 2026", (2026, 12, 1)), ("Datum 05.01.27", (2027, 1, 5))] {
        assert_eq!(date_of(&Chars::new(t)), NaiveDate::from_ymd_opt(want.0, want.1, want.2), "{t}");
    }
}
