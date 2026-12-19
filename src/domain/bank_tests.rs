// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Bank reconciliation on SQLite and – through `invoice::tests::server_suite`,
//! CI job "Verkaufstabellen" – on PostgreSQL and MariaDB: import with
//! de-duplication, suggestions (number before IBAN, partial amounts),
//! confirmation through the existing payment functions, template bookings,
//! ignore, unlink (reversal, never a deletion), the period lock and the
//! balance check. Invented data, IBANs with valid check digits.

use super::*;
use crate::domain::incoming as inc;
use crate::domain::invoice::{self, create_draft, issue, LineInput, NewDraft, Store};
use crate::domain::periods;
use serde_json::{json, Map, Value as J};
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

fn map(v: J) -> Map<String, J> {
    v.as_object().unwrap().clone()
}

fn err<T: std::fmt::Debug>(r: Result<T>, needle: &str) {
    let e = r.expect_err(needle).to_string();
    assert!(e.contains(needle), "„{needle}“ fehlt in: {e}");
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

/// A customer's IBAN of this suite (nobody else in the shared database uses it).
const CUSTOMER: &str = "DE29100100100987654321";
const SUPPLIER: &str = "DE18200411330012345678";
/// The own account of the suite (the SQLite setup's default account is DE02…2051).
const OWN: &str = "DE44760100850001122334";

/// One booked entry of a CAMT.053 file.
pub(crate) struct E<'a> {
    amount: &'a str,
    day: NaiveDate,
    reference: Option<&'a str>,
    name: Option<&'a str>,
    iban: Option<&'a str>,
    purpose: &'a str,
}

pub(crate) fn e<'a>(amount: &'a str, day: NaiveDate, reference: Option<&'a str>, name: Option<&'a str>, iban: Option<&'a str>, purpose: &'a str) -> E<'a> {
    E { amount, day, reference, name, iban, purpose }
}

/// A CAMT.053.001.08 statement of `iban` with `entries` (signed amounts).
pub(crate) fn camt(iban: &str, nr: &str, opening: &str, closing: &str, closing_day: NaiveDate, entries: &[E]) -> Vec<u8> {
    let mut x = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Document xmlns="urn:iso:std:iso:20022:tech:xsd:camt.053.001.08"><BkToCstmrStmt><GrpHdr><MsgId>M-{nr}</MsgId></GrpHdr><Stmt><Id>S-{nr}</Id><ElctrncSeqNb>{nr}</ElctrncSeqNb>
<Acct><Id><IBAN>{iban}</IBAN></Id><Ccy>EUR</Ccy></Acct>
<Bal><Tp><CdOrPrtry><Cd>OPBD</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">{opening}</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>{}</Dt></Dt></Bal>
<Bal><Tp><CdOrPrtry><Cd>CLBD</Cd></CdOrPrtry></Tp><Amt Ccy="EUR">{closing}</Amt><CdtDbtInd>CRDT</CdtDbtInd><Dt><Dt>{closing_day}</Dt></Dt></Bal>
"#,
        entries.first().map(|e| e.day).unwrap_or(closing_day)
    );
    for e in entries {
        let credit = !e.amount.starts_with('-');
        let (side, acct) = if credit { ("Dbtr", "DbtrAcct") } else { ("Cdtr", "CdtrAcct") };
        let name = e.name.map(|n| format!("<{side}><Pty><Nm>{n}</Nm></Pty></{side}>")).unwrap_or_default();
        let iban = e.iban.map(|i| format!("<{acct}><Id><IBAN>{i}</IBAN></Id></{acct}>")).unwrap_or_default();
        x.push_str(&format!(
            "<Ntry><Amt Ccy=\"EUR\">{}</Amt><CdtDbtInd>{}</CdtDbtInd><Sts><Cd>BOOK</Cd></Sts><BookgDt><Dt>{}</Dt></BookgDt><ValDt><Dt>{}</Dt></ValDt>{}\
             <NtryDtls><TxDtls><RltdPties>{name}{iban}</RltdPties><RmtInf><Ustrd>{}</Ustrd></RmtInf></TxDtls></NtryDtls></Ntry>\n",
            e.amount.trim_start_matches('-'),
            if credit { "CRDT" } else { "DBIT" },
            e.day,
            e.day,
            e.reference.map(|r| format!("<AcctSvcrRef>{r}</AcctSvcrRef>")).unwrap_or_default(),
            e.purpose
        ));
    }
    x.push_str("</Stmt></BkToCstmrStmt></Document>");
    x.into_bytes()
}

fn li(name: &str, preis: &str) -> LineInput {
    LineInput {
        bezeichnung: name.into(),
        beschreibung: None,
        menge: d("1"),
        einheit: None,
        einzelpreis: d(preis),
        ust_kategorie: None,
        ust_stufe: None,
        bauteilvariante_id: None,
        projektpos_id: None,
    }
}

/// An issued invoice of `adr`: (id, number, open amount).
pub(crate) async fn issued(db: &Db, store: &Store, adr: i64, preis: &str) -> (i64, String, Decimal) {
    let a = actor();
    let id = create_draft(db, &a, &NewDraft { adr_id: Some(adr), positionen: Some(vec![li("Reparatur", preis)]), ..Default::default() }).await.unwrap();
    issue(db, store, &a, id).await.unwrap();
    let nr = invoice::get(db, id).await.unwrap().nummer.unwrap();
    (id, nr, open_invoice(db, id).await)
}

async fn open_invoice(db: &Db, id: i64) -> Decimal {
    journal::invoice_balance(db, id).await.unwrap().map(|b| b.0).unwrap_or_default()
}

async fn open_doc(db: &Db, id: i64) -> Decimal {
    inc::open_payables(db, None).await.unwrap().iter().find(|o| o.eingangsbeleg_id == id).map(|o| o.saldo).unwrap_or_default()
}

/// A released incoming document of `sup`.
async fn released(db: &Db, fields: J) -> inc::IncomingDoc {
    let doc = inc::create(db, &actor(), &map(fields), None, false).await.unwrap();
    inc::release(db, &actor(), doc.id).await.unwrap();
    inc::get(db, doc.id).await.unwrap()
}

/// The lines of statement `auszug` in file order.
async fn lines_of(db: &Db, auszug: i64) -> Vec<LineRow> {
    let mut v = lines(db, &LineFilter { auszug_id: Some(auszug), vorschlaege: true, ..Default::default() }).await.unwrap();
    v.sort_by_key(|l| l.id);
    v
}

async fn booking_day(db: &Db, booking: i64) -> NaiveDate {
    let v = db.scalar("SELECT Belegdatum FROM elager_buchung WHERE ID = ?", &[Value::Int(booking)]).await.unwrap();
    match v {
        Value::Date(d) => d,
        Value::DateTime(t) => t.date(),
        Value::Text(t) => date(&t[..10]),
        other => panic!("Belegdatum {other:?}"),
    }
}

/// Everything on one database (`p`: address ids, new there).
pub(crate) async fn suite(db: &Db, store: &Store, p: i64) {
    let a = actor();
    let today = crate::domain::today();
    let (cust, sup) = (p, p + 1);
    db.execute_raw(&format!(
        "INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, KundNr, Kunde) VALUES \
         ({cust}, 'Kundin Bankabgleich', 'Hauptstraße 5', '54321', 'Beispielheim', 'Deutschland', '{}', 1), \
         ({sup}, 'Bauteilhandel Beispiel', 'Weg 3', '11111', 'Musterstadt', 'DE', NULL, 0)",
        20000 + p
    ))
    .await
    .unwrap();
    db.execute_raw(&format!(
        "INSERT INTO elager_bankkonto (Adr_ID, Bezeichnung, Bank, Kontoinhaber, IBAN, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ({cust}, 'Giro', 'Beispielbank', 'Kundin Bankabgleich', '{CUSTOMER}', 0, 1, 1, 1), \
         (NULL, 'Bankabgleich', 'Zweite Beispielbank', NULL, '{OWN}', 0, 0, 1, 9)"
    ))
    .await
    .unwrap();
    let own_id = db.scalar(&format!("SELECT ID FROM elager_bankkonto WHERE IBAN = '{OWN}'"), &[]).await.unwrap().as_i64().unwrap();

    let (inv_a, _nr_a, open_a) = issued(db, store, cust, "100.00").await;
    let (inv_b, nr_b, open_b) = issued(db, store, cust, "243.00").await;
    let fremd = format!("LS-{p}-77");
    let x = released(db, json!({ "adr_id": sup, "fremd_belegnr": fremd, "belegdatum": today, "brutto": "50.00", "buchungsfall": "wareneingang", "lieferant_iban": SUPPLIER })).await;
    let fee_ref = format!("FEE-{p}");
    let (r1, r2) = (format!("R1-{p}"), format!("R2-{p}"));
    let purpose_b = format!("Rechnung {nr_b} vielen Dank");
    let purpose_x = format!("Rechnung {fremd}");
    let file = camt(
        OWN,
        "7",
        "0.00",
        "0.00",
        today,
        &[
            e(&open_b.to_string(), today, Some(&r1), Some("Kundin Bankabgleich"), Some(CUSTOMER), &purpose_b),
            e("40.00", today, Some(&r2), Some("Kundin Bankabgleich"), Some(CUSTOMER), "Abschlag"),
            e("-50.00", today, None, Some("Bauteilhandel Beispiel GmbH"), Some(SUPPLIER), &purpose_x),
            e("-4.60", today, Some(&fee_ref), None, None, "Kontofuehrung"),
            e("-100.00", today, None, None, None, "Privat"),
            e("30.00", today, None, None, None, "Einzahlung aus der Kasse"),
        ],
    );

    // preview: the own account by the IBAN
    let pv = preview(db, "auszug.xml", &file).await.unwrap();
    assert_eq!((pv.format.as_str(), pv.konto.as_deref(), pv.bankkonto_id), (bankimport::CAMT053, Some(BANK), Some(own_id)));
    assert_eq!((pv.zeilen, pv.bekannt, pv.schon_importiert), (6, 0, None));

    // wrong account kinds are refused
    err(import(db, &a, "auszug.xml", file.clone(), &ImportInput { konto: Some("paypal".into()), bankkonto_id: None }).await, "Zahlungskonto Bank");
    err(import(db, &a, "auszug.xml", file.clone(), &ImportInput { konto: Some("kasse".into()), bankkonto_id: None }).await, "nicht zur Kasse");
    let default_id = db.scalar("SELECT ID FROM elager_bankkonto WHERE Adr_ID IS NULL AND IBAN <> ? ORDER BY ID", &[Value::Text(OWN.into())]).await.unwrap().as_i64();
    if let Some(other) = default_id {
        err(import(db, &a, "auszug.xml", file.clone(), &ImportInput { konto: Some("bank".into()), bankkonto_id: Some(other) }).await, "gehört zu IBAN");
    }

    // import: six lines, the file is kept unchanged
    let r = import(db, &a, "auszug.xml", file.clone(), &ImportInput { konto: Some("bank".into()), bankkonto_id: None }).await.unwrap();
    assert_eq!((r.neu, r.doppelt), (6, 0));
    assert_eq!((r.auszug.bankkonto_id, r.auszug.konto.as_str()), (Some(own_id), BANK));
    assert_eq!(r.auszug.auszug_iban.as_deref(), Some(OWN));
    let auszug = r.auszug.id;
    assert_eq!(file_of(db, auszug).await, file);
    assert!(db.execute_raw(&format!("UPDATE elager_kontoauszug SET Endsaldo = 1 WHERE ID = {auszug}")).await.is_err(), "statement is immutable");
    assert!(db.execute_raw(&format!("DELETE FROM elager_kontoauszug WHERE ID = {auszug}")).await.is_err());
    assert!(db.execute_raw(&format!("DELETE FROM elager_bankumsatz WHERE Auszug_ID = {auszug}")).await.is_err(), "lines are never deleted");
    assert!(db.execute_raw(&format!("UPDATE elager_bankumsatz SET Betrag = 1 WHERE Auszug_ID = {auszug}")).await.is_err(), "amount is fixed");

    // the same file again: refused; an overlapping statement: only the new line
    err(import(db, &a, "nochmal.xml", file.clone(), &ImportInput { konto: Some("bank".into()), bankkonto_id: None }).await, "schon importiert");
    assert_eq!(preview(db, "nochmal.xml", &file).await.unwrap().schon_importiert, Some(auszug));
    let overlap = camt(
        OWN,
        "8",
        "0.00",
        "0.00",
        today,
        &[
            e(&open_b.to_string(), today, Some(&r1), Some("Kundin Bankabgleich"), Some(CUSTOMER), &purpose_b),
            e("-4.60", today, Some(&fee_ref), None, None, "Kontofuehrung"),
            e("-1.00", today, None, None, None, "Porto Kontoauszug"),
        ],
    );
    assert_eq!(preview(db, "neu.xml", &overlap).await.unwrap().bekannt, 2);
    let r2_import = import(db, &a, "neu.xml", overlap, &ImportInput { konto: Some("bank".into()), bankkonto_id: Some(own_id) }).await.unwrap();
    assert_eq!((r2_import.neu, r2_import.doppelt), (1, 2));
    let porto = lines_of(db, r2_import.auszug.id).await;
    assert_eq!(porto.len(), 1);

    let ls = lines_of(db, auszug).await;
    assert_eq!(ls.len(), 6);
    assert!(ls.iter().all(|l| l.status == OPEN && l.bankkonto_id == Some(own_id)));
    let (l_b, l_part, l_x, l_fee, l_priv, l_cash) = (&ls[0], &ls[1], &ls[2], &ls[3], &ls[4], &ls[5]);

    // suggestions: the number wins over the IBAN; the other invoice of the payer comes after it
    let s = &l_b.vorschlaege;
    assert_eq!((s[0].art.as_str(), s[0].id, s[0].konfidenz, s[0].teilzahlung), (INVOICE, inv_b, 100, false), "{s:?}");
    assert!(s[0].grund.contains("Rechnungsnummer") && s[0].grund.contains(&nr_b), "{}", s[0].grund);
    let other = s.iter().find(|v| v.id == inv_a).expect("IBAN suggestion for the other invoice");
    assert!(other.konfidenz < 100 && other.grund.contains("IBAN"), "{other:?}");
    // an amount below the open one: a partial suggestion by IBAN
    let pa = l_part.vorschlaege.iter().find(|v| v.id == inv_a).expect("partial");
    assert!(pa.teilzahlung && pa.konfidenz <= 50 && pa.grund.contains("Teilbetrag"), "{pa:?}");
    // the supplier's number in the purpose
    let sx = &l_x.vorschlaege[0];
    assert_eq!((sx.art.as_str(), sx.id, sx.aktion.as_str(), sx.konfidenz), (INCOMING, x.id, PAYMENT, 95), "{:?}", l_x.vorschlaege);
    // the fee has nothing to match
    assert!(l_fee.vorschlaege.is_empty(), "{:?}", l_fee.vorschlaege);
    assert_eq!(suggestions(db, l_b.id).await.unwrap(), l_b.vorschlaege);

    // the dry run writes nothing
    let before = count(db, "SELECT COUNT(*) FROM elager_buchung").await;
    let pl = plan(db, l_b.id, &ConfirmInput { art: INVOICE.into(), id: inv_b, ueberzahlung: false }).await.unwrap();
    assert_eq!((pl.aktion.as_str(), pl.offen_vorher, pl.offen_nachher, pl.gebucht_am), (PAYMENT, open_b, d("0.00"), today));
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_buchung").await, before);

    // confirm: the payment is booked by the journal, the line linked
    let done = confirm(db, &a, l_b.id, &ConfirmInput { art: "Rechnung".into(), id: inv_b, ueberzahlung: false }).await.unwrap();
    assert!(!done.buchungen.is_empty());
    assert_eq!((done.umsatz.status.as_str(), done.umsatz.rechnung_id, done.umsatz.rechnung_nr.as_deref()), (LINKED, Some(inv_b), Some(nr_b.as_str())));
    assert_eq!(open_invoice(db, inv_b).await, d("0.00"));
    let head = journal::invoice_bookings(db, inv_b).await.unwrap().into_iter().find(|b| Some(b.id) == done.umsatz.buchung_id).unwrap();
    assert_eq!((head.bankkonto_id, head.betrag, head.belegdatum), (Some(own_id), open_b, Some(today)));
    assert!(head.gegen_bankkonto_id.is_some(), "the customer's account by the IBAN");
    err(confirm(db, &a, l_b.id, &ConfirmInput { art: INVOICE.into(), id: inv_b, ueberzahlung: false }).await, "nur offene");
    // the linked invoice is no suggestion any more
    assert!(lines_of(db, auszug).await[1].vorschlaege.iter().all(|v| v.id != inv_b));

    // a partial payment
    confirm(db, &a, l_part.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ueberzahlung: false }).await.unwrap();
    assert_eq!(open_invoice(db, inv_a).await, open_a - d("40.00"));

    // the incoming document; the wrong direction is refused
    err(confirm(db, &a, l_x.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ueberzahlung: false }).await, "");
    let dx = confirm(db, &a, l_x.id, &ConfirmInput { art: INCOMING.into(), id: x.id, ueberzahlung: false }).await.unwrap();
    assert_eq!((dx.umsatz.eingangsbeleg_id, dx.umsatz.eingangsbeleg_nr.as_deref()), (Some(x.id), Some(x.belegnr.as_str())));
    assert_eq!(open_doc(db, x.id).await, d("0.00"));

    // templates: direction checks, the fee, a private withdrawal, money in transit
    err(book_template(db, &a, l_fee.id, &TemplateInput { vorlage: "privateinlage".into(), ..Default::default() }).await, "nur für Gutschriften");
    err(book_template(db, &a, l_cash.id, &TemplateInput { vorlage: "nebenkosten".into(), ..Default::default() }).await, "nur für Abbuchungen");
    err(book_template(db, &a, l_cash.id, &TemplateInput { vorlage: "frei".into(), ..Default::default() }).await, "unbekannt");
    err(book_template(db, &a, l_cash.id, &TemplateInput { vorlage: "geldtransit".into(), ..Default::default() }).await, "gegenkonto");
    let fee = book_template(db, &a, l_fee.id, &TemplateInput { vorlage: "nebenkosten".into(), ..Default::default() }).await.unwrap();
    assert_eq!((fee.umsatz.status.as_str(), fee.umsatz.vorlage.as_deref()), (LINKED, Some("nebenkosten")));
    let fb = fee.umsatz.buchung_id.unwrap();
    let text = db.scalar("SELECT Text FROM elager_buchung WHERE ID = ?", &[Value::Int(fb)]).await.unwrap();
    assert!(matches!(&text, Value::Text(t) if t.starts_with("Gebühr Kontofuehrung")), "{text:?}");
    let cash = book_template(db, &a, l_cash.id, &TemplateInput { vorlage: "geldtransit".into(), gegenkonto: Some("kasse".into()), ..Default::default() }).await.unwrap();
    assert_eq!(cash.umsatz.vorlage.as_deref(), Some("geldtransit"));

    // ignore: a reason is required; unlinking makes it open again
    err(ignore(db, &a, l_priv.id, "  ").await, "Grund fehlt");
    let ig = ignore(db, &a, l_priv.id, "privat, bucht der Steuerberater").await.unwrap();
    assert_eq!((ig.status.as_str(), ig.grund.as_deref()), (IGNORED, Some("privat, bucht der Steuerberater")));
    err(confirm(db, &a, l_priv.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ueberzahlung: false }).await, "nur offene");
    let n = count(db, "SELECT COUNT(*) FROM elager_buchung").await;
    let un = unlink(db, &a, l_priv.id, None, None).await.unwrap();
    assert!(un.umsatz.status == OPEN && un.buchungen.is_empty());
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_buchung").await, n, "nothing booked");
    let pe = book_template(db, &a, l_priv.id, &TemplateInput { vorlage: "privatentnahme".into(), text: Some("Privat".into()), ..Default::default() }).await.unwrap();
    assert_eq!(pe.umsatz.vorlage.as_deref(), Some("privatentnahme"));
    err(unlink(db, &a, porto[0].id, None, None).await, "nichts zu lösen");

    // unlink a payment: reversed by the journal, the invoice open again, nothing deleted
    let n = count(db, "SELECT COUNT(*) FROM elager_buchung").await;
    let un = unlink(db, &a, l_b.id, None, None).await.unwrap();
    assert!(!un.buchungen.is_empty());
    assert_eq!((un.umsatz.status.as_str(), un.umsatz.buchung_id, un.umsatz.rechnung_id), (OPEN, None, None));
    assert_eq!(open_invoice(db, inv_b).await, open_b);
    assert!(count(db, "SELECT COUNT(*) FROM elager_buchung").await > n);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Storno_Von_ID = {}", head.id)).await, 1);
    // and linked again
    confirm(db, &a, l_b.id, &ConfirmInput { art: INVOICE.into(), id: inv_b, ueberzahlung: false }).await.unwrap();
    assert_eq!(open_invoice(db, inv_b).await, d("0.00"));
    // unlink a template booking and an incoming payment
    let un = unlink(db, &a, l_fee.id, None, Some("falsche Vorlage")).await.unwrap();
    assert_eq!(un.buchungen.len(), 1);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Storno_Von_ID = {fb}")).await, 1);
    let un = unlink(db, &a, l_x.id, None, None).await.unwrap();
    assert!(!un.buchungen.is_empty());
    assert_eq!(open_doc(db, x.id).await, d("50.00"));
    // a booking reversed elsewhere: only the link is undone
    let fee = book_template(db, &a, l_fee.id, &TemplateInput { vorlage: "nebenkosten".into(), ..Default::default() }).await.unwrap();
    crate::domain::ledger::cancel_manual(db, &a, fee.umsatz.buchung_id.unwrap(), None, Some("von Hand")).await.unwrap();
    let un = unlink(db, &a, l_fee.id, None, None).await.unwrap();
    assert!(un.buchungen.is_empty() && un.warnungen.iter().any(|w| w.contains("schon storniert")), "{:?}", un.warnungen);

    // filter and counts
    let mut open: Vec<i64> = lines(db, &LineFilter { status: Some(OPEN.into()), auszug_id: Some(auszug), ..Default::default() }).await.unwrap().iter().map(|l| l.id).collect();
    open.sort();
    assert_eq!(open, vec![l_x.id, l_fee.id]);
    err(lines(db, &LineFilter { status: Some("kaputt".into()), ..Default::default() }).await, "");
    let c = counts(db).await.unwrap();
    assert!(c.get(LINKED).copied().unwrap_or(0) >= 4, "{c:?}");
    assert!(statements(db, None).await.unwrap().iter().any(|s| s.id == auszug && s.offen == 2));

    // the balance check on this statement: closing 0.00 against the journal of the bank account
    let bc = balance_check(db, auszug).await.unwrap();
    assert_eq!((bc.saldo_auszug, bc.datum), (Some(d("0.00")), Some(today)));
    let j = bc.saldo_journal.expect("journal balance");
    assert_eq!(bc.differenz, Some(d("0.00") - j));
    assert_eq!(bc.stimmt, j.is_zero());
    assert!(bc.warnungen.iter().any(|w| w.contains("eigenen Bankkonten")), "{:?}", bc.warnungen);

    Box::pin(locked_months(db, p + 2, own_id)).await;
}

/// A line in a locked month: a payment is shifted as by hand, a template refused unless dated in an open month.
async fn locked_months(db: &Db, sup: i64, own_id: i64) {
    let a = actor();
    if count(db, "SELECT COUNT(*) FROM elager_firma WHERE Gueltig_Ab <= '2009-01-01'").await == 0 {
        db.execute_raw(
            "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
             ('2008-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'rechnung@example.org', '123/456/78901', 1, 14)",
        )
        .await
        .unwrap();
    }
    db.execute_raw(&format!("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land) VALUES ({sup}, 'Altlieferant', 'Weg 9', '11111', 'Musterstadt', 'DE')")).await.unwrap();
    let y = released(db, json!({ "adr_id": sup, "fremd_belegnr": format!("ALT-{sup}"), "belegdatum": "2009-03-02", "brutto": "20.00", "buchungsfall": "porto" })).await;
    let file = camt(
        OWN,
        "2009-3",
        "0.00",
        "0.00",
        date("2009-03-31"),
        &[e("-20.00", date("2009-03-20"), None, Some("Altlieferant"), None, &format!("Beleg {}", y.belegnr)), e("-3.00", date("2009-03-31"), None, None, None, "Entgelt")],
    );
    let r = import(db, &a, "alt.xml", file, &ImportInput { konto: Some("bank".into()), bankkonto_id: Some(own_id) }).await.unwrap();
    let ls = lines_of(db, r.auszug.id).await;
    let (pay, fee) = (&ls[0], &ls[1]);
    assert_eq!((ls[0].vorschlaege[0].id, ls[0].vorschlaege[0].konfidenz), (y.id, 100), "the own EB number");

    // lock everything through 2009
    if periods::status(db).await.unwrap().art.is_none() {
        crate::domain::sales_company::set_period_lock(db, &a, "manuell", None).await.unwrap();
    }
    loop {
        let st = periods::status(db).await.unwrap();
        let Some(n) = st.naechste else { break };
        if n.as_str() > "2009-12" {
            break;
        }
        periods::lock(db, &a, &n).await.unwrap();
    }

    // the payment: booked on the first day of the first open month, as the journal does
    let pl = plan(db, pay.id, &ConfirmInput { art: INCOMING.into(), id: y.id, ueberzahlung: false }).await.unwrap();
    assert!(pl.gebucht_am > date("2009-12-31") && !pl.hinweise.is_empty(), "{pl:?}");
    let done = confirm(db, &a, pay.id, &ConfirmInput { art: INCOMING.into(), id: y.id, ueberzahlung: false }).await.unwrap();
    assert_eq!(booking_day(db, done.umsatz.buchung_id.unwrap()).await, pl.gebucht_am);
    // a template is a manual booking: refused in the locked month, fine with an open date
    err(book_template(db, &a, fee.id, &TemplateInput { vorlage: "nebenkosten".into(), ..Default::default() }).await, "festgeschrieben");
    assert_eq!(lines_of(db, r.auszug.id).await[1].status, OPEN, "nothing changed");
    let t = book_template(db, &a, fee.id, &TemplateInput { vorlage: "nebenkosten".into(), datum: Some(pl.gebucht_am), ..Default::default() }).await.unwrap();
    assert_eq!(booking_day(db, t.umsatz.buchung_id.unwrap()).await, pl.gebucht_am);
    // unlinking reverses with today's date (an open month)
    let un = unlink(db, &a, pay.id, None, None).await.unwrap();
    assert!(!un.buchungen.is_empty());
    assert_eq!(open_doc(db, y.id).await, d("20.00"));
}

async fn file_of(db: &Db, id: i64) -> Vec<u8> {
    file(db, id).await.unwrap().1
}

/// The DDL of v41 runs twice without harm and keeps the rows.
async fn ddl_twice(db: &Db) {
    let probe = match db.backend {
        crate::db::Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
        _ => "SELECT 1 WHERE 1 = 0",
    };
    let before = count(db, "SELECT COUNT(*) FROM elager_bankumsatz").await;
    for _ in 0..2 {
        assert!(db.locked_unless(&[], probe, &crate::db::ddl_bank::statements(db.backend)).await.unwrap());
    }
    db.reload_schema().await.unwrap();
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_bankumsatz").await, before);
}

pub(crate) async fn server_suite(db: &Db, store: &Store) {
    Box::pin(suite(db, store, 400)).await;
    ddl_twice(db).await;
}

#[tokio::test]
async fn bank_on_sqlite() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    Box::pin(suite(&db, &store, 400)).await;
    ddl_twice(&db).await;
}

/// The balance check on its own: the difference is a warning until the lines are booked.
#[tokio::test]
async fn balance_matches_after_booking() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    let a = actor();
    let today = crate::domain::today();
    let (inv, nr, open) = issued(&db, &store, 1, "243.00").await;
    let own = bankimport::tests::OWN_IBAN;
    let file = camt(own, "1", "0.00", "238.40", today, &[e("243.00", today, None, Some("Erika Mustermann"), None, &nr), e("-4.60", today, None, None, None, "Kontofuehrung")]);
    // without a choice: the account by the statement's IBAN
    let r = import(&db, &a, "a.xml", file, &ImportInput { konto: Some("bank".into()), bankkonto_id: None }).await.unwrap();
    assert_eq!(r.auszug.bankkonto_id, Some(1));
    assert!(!r.saldo.stimmt);
    assert_eq!((r.saldo.saldo_journal, r.saldo.differenz, r.saldo.offene_umsaetze), (Some(d("0.00")), Some(d("238.40")), 2));
    assert!(r.saldo.warnungen.iter().any(|w| w.contains("Differenz 238,40") && w.contains("noch offen")), "{:?}", r.saldo.warnungen);
    let ls = lines_of(&db, r.auszug.id).await;
    assert_eq!(ls[0].vorschlaege[0].id, inv);
    confirm(&db, &a, ls[0].id, &ConfirmInput { art: INVOICE.into(), id: inv, ueberzahlung: false }).await.unwrap();
    book_template(&db, &a, ls[1].id, &TemplateInput { vorlage: "nebenkosten".into(), ..Default::default() }).await.unwrap();
    let bc = balance_check(&db, r.auszug.id).await.unwrap();
    assert!(bc.stimmt && bc.warnungen.is_empty(), "{bc:?}");
    assert_eq!((bc.saldo_journal, bc.differenz, bc.offene_umsaetze), (Some(d("238.40")), Some(d("0.00")), 0));
    assert_eq!(open_invoice(&db, inv).await, open - d("243.00"));
}

/// PayPal and MT940 end to end: the account kind, the fee as its own line,
/// the MT940 account by bank code and account number.
#[tokio::test]
async fn paypal_and_mt940_import() {
    let (_dir, db, _store) = crate::domain::projectresult::tests::setup().await;
    let a = actor();
    let pp = bankimport::tests::paypal_de().into_bytes();
    let pv = preview(&db, "Download.CSV", &pp).await.unwrap();
    assert_eq!((pv.konto.as_deref(), pv.bankkonto_id), (Some(PAYPAL), None));
    err(import(&db, &a, "Download.CSV", pp.clone(), &ImportInput { konto: Some("bank".into()), bankkonto_id: None }).await, "PayPal");
    let r = import(&db, &a, "Download.CSV", pp, &ImportInput { konto: Some("paypal".into()), bankkonto_id: None }).await.unwrap();
    assert_eq!((r.neu, r.auszug.konto.as_str(), r.auszug.endsaldo), (3, PAYPAL, Some(d("265.50"))));
    let ls = lines_of(&db, r.auszug.id).await;
    assert_eq!((ls[1].betrag, ls[1].referenz.as_deref()), (d("-10.25"), Some("PP-0001-GEBUEHR")));
    assert!(r.auszug.hinweise.iter().any(|h| h.contains("fremder Währung")), "{:?}", r.auszug.hinweise);

    let mt = bankimport::tests::mt940_sample().into_bytes();
    let pv = preview(&db, "auszug.sta", &mt).await.unwrap();
    assert_eq!((pv.konto.as_deref(), pv.bankkonto_id), (Some(BANK), Some(1)), "BLZ 12030000, account 202051");
    let r = import(&db, &a, "auszug.sta", mt, &ImportInput { konto: Some("bank".into()), bankkonto_id: None }).await.unwrap();
    assert_eq!((r.neu, r.auszug.format.as_str(), r.auszug.bankkonto_id), (3, bankimport::MT940, Some(1)));
    assert_eq!(statements(&db, None).await.unwrap().len(), 2);
}

/// Upgrade v40 → v41 on SQLite: the two tables come, a second run changes nothing.
#[tokio::test]
async fn upgrade_adds_the_bank_tables() {
    use crate::db::ddl;
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    for t in crate::db::ddl_bank::BANK_TABLES.iter().rev() {
        db.execute_raw(&format!("DROP TABLE {t}")).await.unwrap();
    }
    db.execute_raw("UPDATE elager_meta SET val = 40 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert!(!available(&*db.schema().await));
    assert!(statements(&db, None).await.unwrap().is_empty(), "no tables: an empty list");
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(40));
    assert!(available(&*db.schema().await));
    db.execute_raw("UPDATE elager_meta SET val = 40 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert!(available(&*db.schema().await));
}

#[test]
fn numbers_in_the_purpose() {
    assert!(has_own_number(&compact("Rechnung RE 2026-0012 danke"), &compact("RE2026-0012")));
    assert!(!has_own_number(&compact("RE2026-00123"), &compact("RE2026-0012")), "followed by a digit");
    assert!(has_foreign_number("Rg. LS-77/2026 Zahlung", "LS-77/2026"));
    assert!(!has_foreign_number("LS-77/20261", "LS-77/2026"));
    assert!(has_foreign_number("Rg 2026 12345", "2026-12345"), "long numbers also without separators");
    assert!(!has_foreign_number("Rechnung 123", "123"), "too short");
    assert!(same_name("Bauteilhandel Beispiel GmbH", "BAUTEILHANDEL BEISPIEL"));
    assert!(!same_name("GmbH", "Andere GmbH"));
}
