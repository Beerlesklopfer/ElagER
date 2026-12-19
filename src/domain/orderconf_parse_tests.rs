// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The reader of order confirmations. The Sichtboxen example rebuilds the
//! structure of a real confirmation (text made from HTML by a mail program,
//! cells glued together); names and amounts of the other lines are invented.

use super::*;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// The text of the Sichtboxen confirmation as the mail program makes it from
/// its HTML: the cells of the Warenkorb table glued together.
pub(crate) const SICHTBOXEN: &str = "Hallo Jörg Bernau,

vielen Dank für Ihre Bestellung bei Sichtboxen.com.

Bestellnummer: 90204
Bestelldatum: 18.12.2026
Kundennummer: 93143

Warenkorb
ArtnrArtikelAnzahlEinzelpreisGesamtpreis45553310St.
Quer Trennstege E3122,4000 €28,80 €45561010St.
Längs Trennstege E3101,9500 €19,50 €464660Sichtbox E3 blau, 5 St.43,9900 €15,96 €
Zwischensumme64,26 €
Versandkosten5,95 €
Gesamtsumme70,21 €
inkl. 19% MwSt.11,21 €

Zahlungsart: PayPal

Ihr Team von Sichtboxen.com";

pub(crate) const SICHTBOXEN_SUBJECT: &str = "Bestellung 90204 auf Sichtboxen";

#[test]
fn sichtboxen_head() {
    let p = parse(Some(SICHTBOXEN_SUBJECT), SICHTBOXEN, &[]);
    assert_eq!(p.auftrag.as_deref(), Some("90204"));
    assert_eq!(p.kunden_nr.as_deref(), Some("93143"));
    assert_eq!(p.datum, NaiveDate::from_ymd_opt(2026, 12, 18));
    assert_eq!(p.versand, Some(d("5.95")));
    assert_eq!(p.summe, Some(d("70.21")));
    assert_eq!(p.zahlungsart.as_deref(), Some("PayPal"));
    assert_eq!(p.waehrung.as_deref(), Some("EUR"));
    assert!(!p.netto, "inkl. MwSt: gross");
    assert_eq!(p.bezug, None);
}

/// Without known numbers: the glued article numbers are cut at the length of
/// the clear one (464660), the quantity glued to the price found by the total.
#[test]
fn sichtboxen_positions_without_known_numbers() {
    let p = parse(Some(SICHTBOXEN_SUBJECT), SICHTBOXEN, &[]);
    assert_eq!(p.positionen.len(), 3, "{:#?}", p.positionen);
    let l = &p.positionen;
    assert_eq!(l[0].artikel_nr.as_deref(), Some("455533"));
    assert_eq!(l[0].bezeichnung.as_deref(), Some("10St. Quer Trennstege E3"));
    assert_eq!((l[0].menge, l[0].einzelpreis, l[0].gesamtpreis), (Some(d("12")), Some(d("2.4")), Some(d("28.80"))));
    assert_eq!(l[1].artikel_nr.as_deref(), Some("455610"));
    assert_eq!(l[1].bezeichnung.as_deref(), Some("10St. Längs Trennstege E3"));
    assert_eq!((l[1].menge, l[1].einzelpreis), (Some(d("10")), Some(d("1.95"))));
    assert_eq!(l[2].artikel_nr.as_deref(), Some("464660"));
    assert_eq!(l[2].bezeichnung.as_deref(), Some("Sichtbox E3 blau, 5 St."));
    assert_eq!((l[2].menge, l[2].einzelpreis, l[2].gesamtpreis), (Some(d("4")), Some(d("3.99")), Some(d("15.96"))));
    assert!(l.iter().all(|x| !x.unklar));
    assert!(p.hinweise.is_empty(), "{:?}", p.hinweise);
}

/// The known order numbers of the supplier cut the glued numbers as well.
#[test]
fn sichtboxen_positions_with_known_numbers() {
    let known = vec!["455533".to_string(), "455610".to_string(), "464660".to_string()];
    // only the first row: no clear number to take the length from
    let one = SICHTBOXEN.replace("45561010St.\nLängs Trennstege E3101,9500 €19,50 €464660Sichtbox E3 blau, 5 St.43,9900 €15,96 €\n", "\n");
    let p = parse(None, &one, &known);
    assert_eq!(p.positionen.len(), 1, "{:#?}", p.positionen);
    assert_eq!(p.positionen[0].artikel_nr.as_deref(), Some("455533"));
    assert_eq!(p.positionen[0].menge, Some(d("12")));
    // without them the number cannot be cut: unklar, raw text kept
    let p = parse(None, &one, &[]);
    assert!(p.positionen[0].unklar);
    assert_eq!(p.positionen[0].artikel_nr, None);
    assert!(p.positionen[0].roh.contains("45553310St."), "{}", p.positionen[0].roh);
    assert_eq!(p.positionen[0].menge, Some(d("12")), "quantity and price stay clear");
    assert!(p.hinweise.iter().any(|h| h.contains("nicht eindeutig")));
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
    let html = "<html><head><style>td{x}</style></head><body><p>Bestellnummer: 90204</p>\
                <table><tr><th>Artnr</th><th>Artikel</th><th>Anzahl</th><th>Einzelpreis</th><th>Gesamtpreis</th></tr>\
                <tr>\n <td>455533</td><td>10St. Quer Trennstege E3</td><td>12</td><td>2,4000&nbsp;&euro;</td><td>28,80 &euro;</td></tr>\
                <tr><td>464660</td><td>Sichtbox E3 blau</td><td>4</td><td>3,9900 €</td><td>15,96 €</td></tr>\
                <tr><td></td><td>Gutschein</td><td>1</td><td>-1,00 €</td><td>-1,00 €</td></tr>\
                </table><p>Versandkosten: 5,95 &euro;<br>Gesamtsumme: 43,71 &euro;</p></body></html>";
    let text = html_to_text(html);
    assert!(text.contains("Artnr\tArtikel\tAnzahl"), "{text}");
    assert!(!text.contains("td{x}"));
    let p = parse(None, &text, &[]);
    assert_eq!(p.auftrag.as_deref(), Some("90204"));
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
    let files = vec!["auftragsbestatigung_90204.pdf".to_string()];
    assert!(detect("Bestellung 90204 auf Sichtboxen", SICHTBOXEN, &[]).is_ab());
    assert!(detect("Ihr Einkauf", "Text", &files).strong);
    assert!(detect("Auftragsbestätigung 4711", "", &[]).strong);
    assert!(detect("Order confirmation #123", "", &[]).is_ab());
    // an invoice or shipping notice that names the order is no confirmation
    assert!(!detect("Rechnung zu Bestellung 90204", "", &[]).is_ab());
    assert!(!detect("Versandbestätigung Bestellung 90204", "", &[]).is_ab());
    // unless it says so
    assert!(detect("Rechnung und Auftragsbestätigung 90204", "", &[]).is_ab());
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
