// SPDX-FileCopyrightText: 2026 ElagER contributors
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
        anlage_id: None,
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
    err(import(db, &a, "auszug.xml", file.clone(), &ImportInput { konto: Some("paypal".into()), bankkonto_id: None, ..Default::default() }).await, "Zahlungskonto Bank");
    err(import(db, &a, "auszug.xml", file.clone(), &ImportInput { konto: Some("kasse".into()), bankkonto_id: None, ..Default::default() }).await, "nicht zur Kasse");
    let default_id = db.scalar("SELECT ID FROM elager_bankkonto WHERE Adr_ID IS NULL AND IBAN <> ? ORDER BY ID", &[Value::Text(OWN.into())]).await.unwrap().as_i64();
    if let Some(other) = default_id {
        err(import(db, &a, "auszug.xml", file.clone(), &ImportInput { konto: Some("bank".into()), bankkonto_id: Some(other), ..Default::default() }).await, "gehört zu IBAN");
    }

    // import: six lines, the file is kept unchanged
    let r = import(db, &a, "auszug.xml", file.clone(), &ImportInput { konto: Some("bank".into()), bankkonto_id: None, ..Default::default() }).await.unwrap();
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
    err(import(db, &a, "nochmal.xml", file.clone(), &ImportInput { konto: Some("bank".into()), bankkonto_id: None, ..Default::default() }).await, "schon importiert");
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
    let r2_import = import(db, &a, "neu.xml", overlap, &ImportInput { konto: Some("bank".into()), bankkonto_id: Some(own_id), ..Default::default() }).await.unwrap();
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
    let pl = plan(db, l_b.id, &ConfirmInput { art: INVOICE.into(), id: inv_b, ueberzahlung: false, ..Default::default() }).await.unwrap();
    let pt = &pl.teile[0];
    assert_eq!((pl.teile.len(), pt.aktion.as_str(), pt.offen_vorher, pt.offen_nachher, pl.gebucht_am), (1, PAYMENT, Some(open_b), Some(d("0.00")), today));
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_buchung").await, before);

    // confirm: the payment is booked by the journal, the line linked
    let done = confirm(db, &a, l_b.id, &ConfirmInput { art: "Rechnung".into(), id: inv_b, ueberzahlung: false, ..Default::default() }).await.unwrap();
    assert!(!done.buchungen.is_empty());
    assert_eq!((done.umsatz.status.as_str(), done.umsatz.rechnung_id, done.umsatz.rechnung_nr.as_deref()), (LINKED, Some(inv_b), Some(nr_b.as_str())));
    assert_eq!(open_invoice(db, inv_b).await, d("0.00"));
    let head = journal::invoice_bookings(db, inv_b).await.unwrap().into_iter().find(|b| Some(b.id) == done.umsatz.buchung_id).unwrap();
    assert_eq!((head.bankkonto_id, head.betrag, head.belegdatum), (Some(own_id), open_b, Some(today)));
    assert!(head.gegen_bankkonto_id.is_some(), "the customer's account by the IBAN");
    err(confirm(db, &a, l_b.id, &ConfirmInput { art: INVOICE.into(), id: inv_b, ueberzahlung: false, ..Default::default() }).await, "nur offene");
    // the linked invoice is no suggestion any more
    assert!(lines_of(db, auszug).await[1].vorschlaege.iter().all(|v| v.id != inv_b));

    // a partial payment
    confirm(db, &a, l_part.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ueberzahlung: false, ..Default::default() }).await.unwrap();
    assert_eq!(open_invoice(db, inv_a).await, open_a - d("40.00"));

    // the incoming document; the wrong direction is refused
    err(confirm(db, &a, l_x.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ueberzahlung: false, ..Default::default() }).await, "");
    let dx = confirm(db, &a, l_x.id, &ConfirmInput { art: INCOMING.into(), id: x.id, ueberzahlung: false, ..Default::default() }).await.unwrap();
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
    err(confirm(db, &a, l_priv.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ueberzahlung: false, ..Default::default() }).await, "nur offene");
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
    confirm(db, &a, l_b.id, &ConfirmInput { art: INVOICE.into(), id: inv_b, ueberzahlung: false, ..Default::default() }).await.unwrap();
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
    assert_eq!(bc.sachkonto, mapped(db, BANK).await);
    assert!(bc.warnungen.iter().any(|w| w.contains("weitere eigene Bankkonten")), "{:?}", bc.warnungen);

    Box::pin(locked_months(db, p + 2, own_id)).await;
    Box::pin(collective_and_accounts(db, store, p + 3, own_id)).await;
}

/// The account of booking case `case` in the chart valid today.
async fn mapped(db: &Db, case: &str) -> Option<String> {
    let mut tx = db.begin_read().await.unwrap();
    Accounts::on(&mut tx, crate::domain::today()).await.unwrap().get(case).ok()
}

const CUSTOMER2: &str = "DE26500105175566778899";
const SUPPLIER2: &str = "DE39370400441122330001";
const OWN2: &str = "DE14100100107788990011";

/// Collective payments (with a template for the rest, unlinked in one go),
/// the overpayment guard, refunds to a customer and from a supplier, a
/// ledger account per bank account with the balance check per account, the
/// opening booking (once, not in a locked month), transfers between own
/// accounts (linked, never booked twice), the reference reused in a file and
/// on another day, possible duplicates (`p`: address ids, new there).
async fn collective_and_accounts(db: &Db, store: &Store, p: i64, own_id: i64) {
    let a = actor();
    let today = crate::domain::today();
    let (cust, sup) = (p, p + 1);
    db.execute_raw(&format!(
        "INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, KundNr, Kunde) VALUES \
         ({cust}, 'Sammelkunde Beispiel', 'Ring 7', '54321', 'Beispielheim', 'Deutschland', '{}', 1), \
         ({sup}, 'Erstattungshandel Beispiel', 'Weg 4', '11111', 'Musterstadt', 'DE', NULL, 0)",
        20000 + p
    ))
    .await
    .unwrap();
    db.execute_raw(&format!(
        "INSERT INTO elager_bankkonto (Adr_ID, Bezeichnung, Bank, Kontoinhaber, IBAN, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ({cust}, 'Giro', 'Beispielbank', 'Sammelkunde Beispiel', '{CUSTOMER2}', 0, 1, 1, 1), \
         (NULL, 'Tagesgeld', 'Dritte Beispielbank', NULL, '{OWN2}', 0, 0, 1, 10)"
    ))
    .await
    .unwrap();
    let own2 = db.scalar(&format!("SELECT ID FROM elager_bankkonto WHERE IBAN = '{OWN2}'"), &[]).await.unwrap().as_i64().unwrap();
    let bank = |own: i64| ImportInput { konto: Some(BANK.into()), bankkonto_id: Some(own), ..Default::default() };
    let rf = |s: &str| format!("{s}-{p}");
    let part = |art: &str, id: i64, b: Decimal| PartInput { art: art.into(), id: Some(id), betrag: Some(b), ..Default::default() };

    let (inv_a, nr_a, open_a) = issued(db, store, cust, "30.00").await;
    let (inv_b, nr_b, open_b) = issued(db, store, cust, "20.00").await;
    let total = open_a + open_b;
    let file = camt(
        OWN2,
        "21",
        "0.00",
        "0.00",
        today,
        &[
            e(&total.to_string(), today, Some(&rf("S1")), Some("Sammelkunde Beispiel"), Some(CUSTOMER2), &format!("Rechnungen {nr_a} und {nr_b}")),
            e(&(total + d("7.00")).to_string(), today, Some(&rf("S2")), Some("Sammelkunde Beispiel"), Some(CUSTOMER2), &format!("{nr_a}, {nr_b} plus Trinkgeld")),
            e(&total.to_string(), today, Some(&rf("S3")), Some("Sammelkunde Beispiel"), Some(CUSTOMER2), "Danke"),
            // the bank's reference twice on one day with the same amount, and on another day
            e("1.00", today, Some(&rf("DUP")), None, None, "Zins"),
            e("1.00", today, Some(&rf("DUP")), None, None, "Zins"),
            e("1.00", today - chrono::Days::new(1), Some(&rf("DUP")), None, None, "Zins"),
        ],
    );
    let r = import(db, &a, "sammel.xml", file, &ImportInput { konto: Some(BANK.into()), ..Default::default() }).await.unwrap();
    assert_eq!((r.neu, r.doppelt, r.auszug.bankkonto_id), (6, 0, Some(own2)), "a reused reference is no duplicate");
    let ls = lines_of(db, r.auszug.id).await;
    let (l1, l2, l3) = (&ls[0], &ls[1], &ls[2]);

    // several numbers in the purpose: a combination with exactly the amount
    let k = l1.vorschlaege.iter().find(|s| s.art == COMBINATION).expect("combination");
    assert_eq!((k.konfidenz, k.teile.len()), (98, 2), "{k:?}");
    // the amount is the sum of the payer's open items: a combination without numbers
    let k3 = l3.vorschlaege.iter().find(|s| s.art == COMBINATION).expect("sum of open items");
    assert_eq!((k3.konfidenz, k3.teile.len()), (75, 2), "{k3:?}");
    // the parts must add up to the line
    err(confirm(db, &a, l1.id, &ConfirmInput { teile: vec![part(INVOICE, inv_a, open_a)], ..Default::default() }).await, "genau stimmen");
    let teile: Vec<PartInput> = k.teile.iter().map(|t| part(&t.art, t.id, t.betrag)).collect();
    let done = confirm(db, &a, l1.id, &ConfirmInput { teile, ..Default::default() }).await.unwrap();
    assert_eq!(done.umsatz.teile.len(), 2);
    assert_eq!((open_invoice(db, inv_a).await, open_invoice(db, inv_b).await), (d("0.00"), d("0.00")));
    // a paid invoice is refused unless the user agreed to an over-payment
    err(confirm(db, &a, l2.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ..Default::default() }).await, "ist bezahlt");
    // the dry run shows such an over-payment only with consent
    err(plan(db, l2.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ..Default::default() }).await, "keinen offenen Betrag");
    let pl = plan(db, l2.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ueberzahlung: true, ..Default::default() }).await.unwrap();
    assert_eq!((pl.teile[0].offen_vorher, pl.teile[0].offen_nachher), (Some(d("0.00")), Some(-l2.betrag)), "{pl:?}");
    assert!(pl.hinweise.iter().any(|h| h.contains("Überzahlung")) && !pl.hinweise.iter().any(|h| h.contains("Richtung")), "{:?}", pl.hinweise);
    // unlinking reverses every part in one go
    let un = unlink(db, &a, l1.id, None, None).await.unwrap();
    assert!(un.buchungen.len() >= 2 && un.umsatz.teile.is_empty(), "{:?}", un.buchungen);
    assert_eq!((open_invoice(db, inv_a).await, open_invoice(db, inv_b).await), (open_a, open_b));
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_bankumsatz_teil WHERE Umsatz_ID = {} AND Geloest_Am IS NOT NULL", l1.id)).await, 2);
    assert!(db.execute_raw(&format!("DELETE FROM elager_bankumsatz_teil WHERE Umsatz_ID = {}", l1.id)).await.is_err(), "parts are never deleted");
    assert!(db.execute_raw(&format!("UPDATE elager_bankumsatz_teil SET Geloest_Am = NULL WHERE Umsatz_ID = {}", l1.id)).await.is_err(), "undone once");
    assert!(db.execute_raw(&format!("UPDATE elager_bankumsatz_teil SET Betrag = 1 WHERE Umsatz_ID = {}", l1.id)).await.is_err(), "amount fixed");

    // both invoices and the rest with a template
    let mut teile = vec![part(INVOICE, inv_a, open_a), part(INVOICE, inv_b, open_b)];
    teile.push(PartInput { art: TEMPLATE.into(), betrag: Some(d("7.00")), vorlage: Some("privateinlage".into()), ..Default::default() });
    let pl = plan(db, l2.id, &ConfirmInput { teile: teile.clone(), ..Default::default() }).await.unwrap();
    assert_eq!(pl.teile.len(), 3);
    let done = confirm(db, &a, l2.id, &ConfirmInput { teile, ..Default::default() }).await.unwrap();
    assert_eq!(done.umsatz.teile.iter().map(|t| t.art.as_str()).collect::<Vec<_>>(), vec![INVOICE, INVOICE, TEMPLATE]);
    let reversals = "SELECT COUNT(*) FROM elager_buchung WHERE Storno_Von_ID IS NOT NULL";
    let n = count(db, reversals).await;
    let un = unlink(db, &a, l2.id, None, None).await.unwrap();
    assert!(count(db, reversals).await >= n + 3, "{:?}", un.buchungen);
    assert_eq!((open_invoice(db, inv_a).await, open_invoice(db, inv_b).await), (open_a, open_b));

    // over-payment only with consent; the credit is paid back by a line out (customer refund)
    err(confirm(db, &a, l2.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ..Default::default() }).await, "nur ausdrücklich");
    confirm(db, &a, l2.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ueberzahlung: true, ..Default::default() }).await.unwrap();
    let credit = open_a - l2.betrag;
    assert_eq!(open_invoice(db, inv_a).await, credit);
    let y = released(db, json!({ "adr_id": sup, "fremd_belegnr": format!("ER-{p}"), "belegdatum": today, "brutto": "50.00", "buchungsfall": "wareneingang", "lieferant_iban": SUPPLIER2 })).await;
    let file2 = camt(
        OWN2,
        "22",
        "0.00",
        "0.00",
        today,
        &[
            e(&format!("-{}", -credit), today, Some(&rf("RF")), Some("Sammelkunde Beispiel"), Some(CUSTOMER2), &format!("Erstattung Guthaben {nr_a}")),
            e("-60.00", today, Some(&rf("EP")), Some("Erstattungshandel Beispiel"), Some(SUPPLIER2), &format!("Rechnung ER-{p}")),
            e("10.00", today, Some(&rf("ER")), Some("Erstattungshandel Beispiel"), Some(SUPPLIER2), &format!("Gutschrift zu ER-{p}")),
        ],
    );
    let r2 = import(db, &a, "erstattung.xml", file2, &bank(own2)).await.unwrap();
    let ls2 = lines_of(db, r2.auszug.id).await;
    let (l_rf, l_ep, l_er) = (&ls2[0], &ls2[1], &ls2[2]);
    let s = l_rf.vorschlaege.iter().find(|s| s.id == inv_a).expect("refund suggestion");
    assert_eq!(s.aktion, REFUND);
    confirm(db, &a, l_rf.id, &ConfirmInput { art: INVOICE.into(), id: inv_a, ..Default::default() }).await.unwrap();
    assert_eq!(open_invoice(db, inv_a).await, d("0.00"));
    let un = unlink(db, &a, l_rf.id, None, None).await.unwrap();
    assert!(!un.buchungen.is_empty());
    assert_eq!(open_invoice(db, inv_a).await, credit);
    // supplier: 60.00 paid for 50.00 with consent, its refund of 10.00 comes in
    err(confirm(db, &a, l_ep.id, &ConfirmInput { art: INCOMING.into(), id: y.id, ..Default::default() }).await, "ueberzahlung");
    confirm(db, &a, l_ep.id, &ConfirmInput { art: INCOMING.into(), id: y.id, ueberzahlung: true, ..Default::default() }).await.unwrap();
    assert_eq!(open_doc(db, y.id).await, d("-10.00"));
    assert!(lines_of(db, r2.auszug.id).await[2].vorschlaege.iter().any(|s| s.id == y.id && s.aktion == REFUND));
    confirm(db, &a, l_er.id, &ConfirmInput { art: INCOMING.into(), id: y.id, ..Default::default() }).await.unwrap();
    assert_eq!(open_doc(db, y.id).await, d("0.00"));
    let un = unlink(db, &a, l_er.id, None, None).await.unwrap();
    assert!(!un.buchungen.is_empty());
    assert_eq!(open_doc(db, y.id).await, d("-10.00"));

    // a ledger account per bank account: a free number is suggested and confirmed
    let la = ledger_accounts(db).await.unwrap();
    let mine = la.iter().find(|l| l.bankkonto_id == Some(own_id)).unwrap();
    assert!(mine.sachkonto.is_none() && !mine.geteilt_mit.is_empty(), "{mine:?}");
    // the standard account (or the first one) is suggested the account of `bank`, the others a free number
    let bank_k = mapped(db, BANK).await;
    let k = la.iter().filter_map(|l| l.vorschlag.clone()).find(|v| Some(v) != bank_k.as_ref()).expect("a free number");
    assert!(la.iter().filter(|l| l.konto == BANK && l.sachkonto.is_none()).all(|l| l.vorschlag.is_some()), "{la:?}");
    err(set_ledger_account(db, &a, own_id, mapped(db, CASH).await.as_deref()).await, "schon dem Buchungsfall");
    let year = crate::domain::euer::Filter { jahr: Some(chrono::Datelike::year(&today)), ..Default::default() };
    let euer = |r: crate::domain::euer::Euer| (r.summe_einnahmen, r.summe_ausgaben, r.ergebnis, r.einnahmen, r.ausgaben);
    let before = euer(crate::domain::euer::report(db, &year).await.unwrap());
    let set = set_ledger_account(db, &a, own_id, Some(&k)).await.unwrap();
    assert_eq!((set.sachkonto.as_deref(), set.wirksam.as_deref(), set.geteilt_mit.len()), (Some(k.as_str()), Some(k.as_str()), 0));
    // the first mapping leaves the EÜR as it was
    assert_eq!(euer(crate::domain::euer::report(db, &year).await.unwrap()), before);
    // the account has bookings of this bank account (on the account of `bank`): fixed now
    err(set_ledger_account(db, &a, own_id, bank_k.as_deref()).await, "nicht mehr ändern");
    err(set_ledger_account(db, &a, own_id, None).await, "nicht mehr ändern");
    assert_eq!(set_ledger_account(db, &a, own_id, Some(&k)).await.unwrap().sachkonto.as_deref(), Some(k.as_str()), "the same account is no change");
    // remapping `bank` itself: the journal's earlier bank account stays a money account in the EÜR
    let chart = ledger::current_chart(db).await.unwrap();
    let base: u32 = bank_k.as_deref().unwrap().parse().unwrap();
    let mut spare = None;
    for n in (base + 1..base + 99).rev() {
        let c = n.to_string();
        let free = count(db, &format!("SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Konto = '{c}'")).await == 0
            && count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Soll_Konto = '{c}' OR Haben_Konto = '{c}'")).await == 0
            && count(db, &format!("SELECT COUNT(*) FROM elager_konto WHERE Konto = '{c}' AND Typ IS NOT NULL AND Typ <> 'aktiv'")).await == 0;
        if free && c != k {
            spare = Some(c);
            break;
        }
    }
    let spare = spare.expect("a spare bank number");
    crate::domain::sales_company::set_account(db, &a, &chart, BANK, Some(&spare), None).await.unwrap();
    let after = euer(crate::domain::euer::report(db, &year).await.unwrap());
    crate::domain::sales_company::set_account(db, &a, &chart, BANK, bank_k.as_deref(), None).await.unwrap();
    assert_eq!(after, before, "a remapped bank account is still money");

    // the opening booking: proposed from the first statement, not in a locked month, once per account
    let op = opening_proposal(db, BANK, Some(own_id)).await.unwrap();
    assert_eq!((op.datum, op.betrag, op.sachkonto.as_deref(), op.buchungsnr.as_deref()), (Some(date("2009-03-20")), Some(d("0.00")), Some(k.as_str()), None), "{op:?}");
    let oi = |datum: NaiveDate, betrag: &str| OpeningInput { konto: BANK.into(), bankkonto_id: Some(own_id), datum, betrag: d(betrag), gegen: None, text: None };
    err(opening(db, &a, &oi(date("2009-06-30"), "500.00")).await, "festgeschrieben");
    let ob = opening(db, &a, &oi(today, "500.00")).await.unwrap();
    assert_eq!((ob.soll_konto.as_str(), ob.buchungsfall.as_str()), (k.as_str(), ledger::OPENING));
    assert_eq!(Some(ob.haben_konto.clone()), mapped(db, ledger::OPENING_BALANCES).await);
    err(opening(db, &a, &oi(today, "1.00")).await, "schon die Eröffnungsbuchung");
    assert_eq!(opening_proposal(db, BANK, Some(own_id)).await.unwrap().buchungsnr, Some(ob.buchungsnr.clone()));
    // reversed, it may be booked again: an overdraft against Saldenvorträge, never as a private deposit
    ledger::cancel_manual(db, &a, ob.id, None, Some("Betrag falsch")).await.unwrap();
    err(opening(db, &a, &OpeningInput { gegen: Some("privateinlage".into()), ..oi(today, "-50.00") }).await, "keine Privateinlage");
    let neg = opening(db, &a, &oi(today, "-50.00")).await.unwrap();
    assert_eq!(neg.haben_konto, k);
    ledger::cancel_manual(db, &a, neg.id, None, None).await.unwrap();
    opening(db, &a, &oi(today, "500.00")).await.unwrap();

    // the balance check compares this account's own ledger account
    let file3 = camt(OWN, "23", "500.00", "512.00", today, &[e("12.00", today, Some(&rf("EIN")), None, None, "Einlage")]);
    let r3 = import(db, &a, "eigen.xml", file3, &bank(own_id)).await.unwrap();
    let l_in = lines_of(db, r3.auszug.id).await[0].clone();
    book_template(db, &a, l_in.id, &TemplateInput { vorlage: "privateinlage".into(), ..Default::default() }).await.unwrap();
    let bc = balance_check(db, r3.auszug.id).await.unwrap();
    assert_eq!((bc.sachkonto.as_deref(), bc.saldo_journal, bc.stimmt), (Some(k.as_str()), Some(d("512.00")), true), "{bc:?}");
    assert!(!bc.warnungen.iter().any(|w| w.contains("weitere")), "{:?}", bc.warnungen);

    // a transfer between two own accounts: booked from one side, linked from the other
    let r4 = import(db, &a, "umbuchung.xml", camt(OWN2, "24", "0.00", "0.00", today, &[e("-25.00", today, Some(&rf("TR1")), None, None, "Umbuchung")]), &bank(own2)).await.unwrap();
    let t1 = lines_of(db, r4.auszug.id).await[0].clone();
    let tb = book_template(db, &a, t1.id, &TemplateInput { vorlage: "geldtransit".into(), gegenkonto: Some(BANK.into()), gegen_bankkonto_id: Some(own_id), ..Default::default() }).await.unwrap();
    let tb_id = tb.umsatz.buchung_id.unwrap();
    let r5 = import(db, &a, "umbuchung2.xml", camt(OWN, "25", "512.00", "537.00", today, &[e("25.00", today, Some(&rf("TR2")), None, None, "Umbuchung")]), &bank(own_id)).await.unwrap();
    let t2 = lines_of(db, r5.auszug.id).await[0].clone();
    let sg = t2.vorschlaege.iter().find(|s| s.art == TRANSIT).expect("the transfer is booked already");
    assert_eq!((sg.id, sg.aktion.as_str()), (tb_id, LINK));
    let again = TemplateInput { vorlage: "geldtransit".into(), gegenkonto: Some(BANK.into()), gegen_bankkonto_id: Some(own2), ..Default::default() };
    err(book_template(db, &a, t2.id, &again).await, "schon gebucht");
    let n = count(db, "SELECT COUNT(*) FROM elager_buchung").await;
    let link_it = TemplateInput { vorlage: "geldtransit".into(), buchung_id: Some(tb_id), ..Default::default() };
    let li = book_template(db, &a, t2.id, &link_it).await.unwrap();
    assert!(li.buchungen.is_empty() && li.umsatz.teile[0].fremdbuchung, "{li:?}");
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_buchung").await, n, "nothing booked");
    assert!(balance_check(db, r5.auszug.id).await.unwrap().stimmt);
    // unlinking the linked side only releases the link
    let un = unlink(db, &a, t2.id, None, None).await.unwrap();
    assert!(un.buchungen.is_empty() && un.warnungen.iter().any(|w| w.contains("Verknüpfung")), "{:?}", un.warnungen);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Storno_Von_ID = {tb_id}")).await, 0);
    book_template(db, &a, t2.id, &link_it).await.unwrap();
    // unlinking the booking side reverses it and names the linked line
    let un = unlink(db, &a, t1.id, None, None).await.unwrap();
    assert!(un.warnungen.iter().any(|w| w.contains(&format!("Umsatz {}", t2.id))), "{:?}", un.warnungen);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_buchung WHERE Storno_Von_ID = {tb_id}")).await, 1);
    // … and releases the linked line in the same transaction
    let t2_now = lines_of(db, r5.auszug.id).await[0].clone();
    assert!(t2_now.status == OPEN && t2_now.teile.is_empty(), "{t2_now:?}");
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_bankumsatz_teil WHERE Umsatz_ID = {} AND Geloest_Am IS NULL", t2.id)).await, 0);

    // a possible duplicate (same day, amount and counterparty, another reference): the user decides
    let file6 = camt(
        OWN2,
        "26",
        "0.00",
        "0.00",
        today,
        &[e(&total.to_string(), today, Some(&rf("S1-052")), Some("Sammelkunde Beispiel"), Some(CUSTOMER2), "Rechnungen"), e("2.00", today, None, None, None, "Neu")],
    );
    let pv = preview(db, "dup.xml", &file6).await.unwrap();
    assert_eq!(pv.moegliche_duplikate.iter().map(|x| x.index).collect::<Vec<_>>(), vec![0], "{:?}", pv.moegliche_duplikate);
    err(import(db, &a, "dup.xml", file6.clone(), &ImportInput { ueberspringen: vec![1], ..bank(own2) }).await, "kein mögliches Duplikat");
    let r6 = import(db, &a, "dup.xml", file6, &ImportInput { ueberspringen: vec![0], ..bank(own2) }).await.unwrap();
    assert_eq!((r6.neu, r6.uebersprungen, r6.moegliche_duplikate), (1, 1, 0));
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
    let y2 = released(db, json!({ "adr_id": sup, "fremd_belegnr": format!("ALT2-{sup}"), "belegdatum": "2009-03-05", "brutto": "30.00", "buchungsfall": "porto" })).await;
    let file = camt(
        OWN,
        "2009-3",
        "0.00",
        "0.00",
        date("2009-03-31"),
        &[
            e("-20.00", date("2009-03-20"), None, Some("Altlieferant"), None, &format!("Beleg {}", y.belegnr)),
            e("-3.00", date("2009-03-31"), None, None, None, "Entgelt"),
            e("-33.00", date("2009-03-25"), None, Some("Altlieferant"), None, &format!("Beleg {} mit Gebuehr", y2.belegnr)),
        ],
    );
    let r = import(db, &a, "alt.xml", file, &ImportInput { konto: Some("bank".into()), bankkonto_id: Some(own_id), ..Default::default() }).await.unwrap();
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
    let pl = plan(db, pay.id, &ConfirmInput { art: INCOMING.into(), id: y.id, ueberzahlung: false, ..Default::default() }).await.unwrap();
    assert!(pl.gebucht_am > date("2009-12-31") && !pl.hinweise.is_empty(), "{pl:?}");
    let done = confirm(db, &a, pay.id, &ConfirmInput { art: INCOMING.into(), id: y.id, ueberzahlung: false, ..Default::default() }).await.unwrap();
    assert_eq!(booking_day(db, done.umsatz.buchung_id.unwrap()).await, pl.gebucht_am);
    // a template is a manual booking: refused in the locked month, fine with an open date
    err(book_template(db, &a, fee.id, &TemplateInput { vorlage: "nebenkosten".into(), ..Default::default() }).await, "festgeschrieben");
    assert_eq!(lines_of(db, r.auszug.id).await[1].status, OPEN, "nothing changed");
    let t = book_template(db, &a, fee.id, &TemplateInput { vorlage: "nebenkosten".into(), datum: Some(pl.gebucht_am), ..Default::default() }).await.unwrap();
    assert_eq!(booking_day(db, t.umsatz.buchung_id.unwrap()).await, pl.gebucht_am);
    // a split payment in the locked month: the payment part and the template part both move to
    // the first open month in one transaction, the template's text keeps the line's date
    let split = lines_of(db, r.auszug.id).await[2].clone();
    let teile = vec![
        PartInput { art: INCOMING.into(), id: Some(y2.id), betrag: Some(d("30.00")), ..Default::default() },
        PartInput { art: TEMPLATE.into(), betrag: Some(d("3.00")), vorlage: Some("nebenkosten".into()), ..Default::default() },
    ];
    let sp = plan(db, split.id, &ConfirmInput { teile: teile.clone(), ..Default::default() }).await.unwrap();
    assert_eq!(sp.gebucht_am, pl.gebucht_am, "the dry run shows the moved date");
    assert!(sp.hinweise.iter().any(|h| h.contains("festgeschriebenen")), "{:?}", sp.hinweise);
    let n_before = count(db, "SELECT COUNT(*) FROM elager_buchung").await;
    let done = confirm(db, &a, split.id, &ConfirmInput { teile, ..Default::default() }).await.unwrap();
    assert_eq!(done.umsatz.teile.len(), 2);
    for t in &done.umsatz.teile {
        assert_eq!(booking_day(db, t.buchung_id).await, pl.gebucht_am, "{t:?}");
    }
    let fee_part = done.umsatz.teile.iter().find(|t| t.art == TEMPLATE).unwrap();
    let fee_text = db.scalar("SELECT Text FROM elager_buchung WHERE ID = ?", &[Value::Int(fee_part.buchung_id)]).await.unwrap();
    assert!(fee_text.as_str().is_some_and(|t| t.contains("Umsatz vom 25.03.2009")), "{fee_text:?}");
    assert_eq!(open_doc(db, y2.id).await, d("0.00"));
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_buchung").await, n_before + 2);
    let bank_k = mapped(db, BANK).await.unwrap();
    let out_sum = count(
        db,
        &format!("SELECT COUNT(*) FROM elager_buchung WHERE Haben_Konto = '{bank_k}' AND ID IN ({}, {}) AND Bankkonto_ID = {own_id}", done.umsatz.teile[0].buchung_id, done.umsatz.teile[1].buchung_id),
    )
    .await;
    assert_eq!(out_sum, 2, "both parts leave the bank account");
    assert_eq!(fee_part.betrag + done.umsatz.teile.iter().find(|t| t.art == INCOMING).unwrap().betrag, d("33.00"));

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
    let r = import(&db, &a, "a.xml", file, &ImportInput { konto: Some("bank".into()), bankkonto_id: None, ..Default::default() }).await.unwrap();
    assert_eq!(r.auszug.bankkonto_id, Some(1));
    assert!(!r.saldo.stimmt);
    assert_eq!((r.saldo.saldo_journal, r.saldo.differenz, r.saldo.offene_umsaetze), (Some(d("0.00")), Some(d("238.40")), 2));
    assert!(r.saldo.warnungen.iter().any(|w| w.contains("Differenz 238,40") && w.contains("noch offen")), "{:?}", r.saldo.warnungen);
    let ls = lines_of(&db, r.auszug.id).await;
    assert_eq!(ls[0].vorschlaege[0].id, inv);
    confirm(&db, &a, ls[0].id, &ConfirmInput { art: INVOICE.into(), id: inv, ueberzahlung: false, ..Default::default() }).await.unwrap();
    book_template(&db, &a, ls[1].id, &TemplateInput { vorlage: "nebenkosten".into(), ..Default::default() }).await.unwrap();
    let bc = balance_check(&db, r.auszug.id).await.unwrap();
    assert!(bc.stimmt && bc.warnungen.is_empty(), "{bc:?}");
    assert_eq!((bc.saldo_journal, bc.differenz, bc.offene_umsaetze), (Some(d("238.40")), Some(d("0.00")), 0));
    assert_eq!(open_invoice(&db, inv).await, open - d("243.00"));
}

/// The opening booking: never after another booking of the account, and only
/// one even when two are posted at the same time.
#[tokio::test]
async fn opening_before_all_bookings_and_once() {
    let (_dir, db, _store) = crate::domain::projectresult::tests::setup().await;
    let a = actor();
    let today = crate::domain::today();
    let day = |n: u64| today - chrono::Days::new(n);
    let deposit = ledger::ManualInput {
        vorlage: Some("privateinlage".into()),
        belegdatum: Some(day(10)),
        betrag: Some(d("40.00")),
        text: Some("Einlage Kasse".into()),
        konto: Some(CASH.into()),
        ..Default::default()
    };
    ledger::post_manual(&db, &a, &deposit).await.unwrap();
    let oi = |datum: NaiveDate, konto: &str| OpeningInput { konto: konto.into(), bankkonto_id: None, datum, betrag: d("100.00"), gegen: None, text: None };
    err(opening(&db, &a, &oi(day(5), CASH)).await, "vor allen Buchungen");
    opening(&db, &a, &oi(day(10), CASH)).await.unwrap();
    // two at once on PayPal: one is booked, the other refused
    let pp = oi(day(3), PAYPAL);
    let (x, y) = tokio::join!(opening(&db, &a, &pp), opening(&db, &a, &pp));
    assert_eq!([x.is_ok(), y.is_ok()].iter().filter(|o| **o).count(), 1, "{x:?} {y:?}");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_buchung WHERE Buchungsfall = 'eroeffnung'").await, 2);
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
    err(import(&db, &a, "Download.CSV", pp.clone(), &ImportInput { konto: Some("bank".into()), bankkonto_id: None, ..Default::default() }).await, "PayPal");
    let r = import(&db, &a, "Download.CSV", pp, &ImportInput { konto: Some("paypal".into()), bankkonto_id: None, ..Default::default() }).await.unwrap();
    assert_eq!((r.neu, r.auszug.konto.as_str(), r.auszug.endsaldo), (3, PAYPAL, Some(d("265.50"))));
    let ls = lines_of(&db, r.auszug.id).await;
    assert_eq!((ls[1].betrag, ls[1].referenz.as_deref()), (d("-10.25"), Some("PP-0001-GEBUEHR")));
    assert!(r.auszug.hinweise.iter().any(|h| h.contains("fremder Währung")), "{:?}", r.auszug.hinweise);

    let mt = bankimport::tests::mt940_sample().into_bytes();
    let pv = preview(&db, "auszug.sta", &mt).await.unwrap();
    assert_eq!((pv.konto.as_deref(), pv.bankkonto_id), (Some(BANK), Some(1)), "BLZ 12030000, account 202051");
    let r = import(&db, &a, "auszug.sta", mt, &ImportInput { konto: Some("bank".into()), bankkonto_id: None, ..Default::default() }).await.unwrap();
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
    db.execute_raw("DELETE FROM elager_konto_zuordnung WHERE Buchungsfall = 'saldenvortrag'").await.unwrap();
    db.execute_raw("DELETE FROM elager_meta WHERE name = 'konto_cases_v41'").await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(40));
    assert!(available(&*db.schema().await));
    assert!(count(&db, "SELECT COUNT(*) FROM elager_konto_zuordnung WHERE Buchungsfall = 'saldenvortrag' AND Konto = '9000'").await >= 1, "the case comes once");
    db.execute_raw("UPDATE elager_meta SET val = 40 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert!(available(&*db.schema().await));
}

#[test]
fn numbers_in_the_purpose() {
    assert!(has_own_number("Rechnung RE 2026-0012 danke", "RE2026-0012"));
    assert!(has_own_number("RE2026-0012, 49,90 EUR", "RE2026-0012"), "an amount after it");
    assert!(!has_own_number("RE2026-00123", "RE2026-0012"), "followed by a digit");
    assert!(!has_own_number("Ref 120260012", "20260012"), "inside a longer number");
    assert!(!has_own_number("XRE2026-0012", "RE2026-0012"), "a letter before");
    assert!(has_own_number("Zahlung Ü1234567 und Ü123456", "Ü123456"), "non-ASCII first letter, no panic");
    assert!(!has_own_number("ÜÜ123456", "Ü123456"));
    assert!(!has_own_number("Ü1234567", "Ü123456"));
    assert!(has_foreign_number("Rg. LS-77/2026 Zahlung", "LS-77/2026"));
    assert!(!has_foreign_number("LS-77/20261", "LS-77/2026"));
    assert!(has_foreign_number("Rg 2026 12345", "2026-12345"), "long numbers also without separators");
    assert!(!has_foreign_number("Rechnung 123", "123"), "too short");
    assert!(same_name("Bauteilhandel Beispiel GmbH", "BAUTEILHANDEL BEISPIEL"));
    assert!(!same_name("GmbH", "Andere GmbH"));
}

/// Vorkasse (Nutzer 19.12.2026): a payment to a supplier dated before the
/// incoming document is suggested without the prepayment note and booked on
/// the line's day; an invoice of the own business still gets the note.
#[tokio::test]
async fn prepayment_of_an_incoming_document() {
    let (_dir, db, store) = crate::domain::projectresult::tests::setup().await;
    let a = actor();
    let today = crate::domain::today();
    let before = today - chrono::Duration::days(8);
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land) VALUES (77, 'Vorkasse-Shop', 'Weg 1', '11111', 'Musterstadt', 'DE')").await.unwrap();
    let y = released(&db, json!({ "adr_id": 77, "fremd_belegnr": "VK-1", "belegdatum": today.to_string(), "brutto": "12.00", "buchungsfall": "porto" })).await;
    // two more of the shop, paid in advance with one transfer (collective payment)
    let y2 = released(&db, json!({ "adr_id": 77, "fremd_belegnr": "VK-2", "belegdatum": today.to_string(), "brutto": "3.00", "buchungsfall": "porto" })).await;
    let y3 = released(&db, json!({ "adr_id": 77, "fremd_belegnr": "VK-3", "belegdatum": today.to_string(), "brutto": "4.00", "buchungsfall": "porto" })).await;
    let (inv, nr, _) = issued(&db, &store, 1, "50.00").await;
    let own = bankimport::tests::OWN_IBAN;
    let file = camt(
        own,
        "vk",
        "0.00",
        "31.00",
        today,
        &[
            e("-12.00", before, None, Some("Vorkasse-Shop"), None, &format!("Beleg {}", y.belegnr)),
            e("50.00", before, None, None, None, &nr),
            e("-7.00", before, None, Some("Vorkasse-Shop"), None, &format!("Belege {} und {}", y2.belegnr, y3.belegnr)),
        ],
    );
    let r = import(&db, &a, "vk.xml", file, &ImportInput { konto: Some("bank".into()), bankkonto_id: None, ..Default::default() }).await.unwrap();
    let ls = lines_of(&db, r.auszug.id).await;
    let s = ls[0].vorschlaege.iter().find(|s| s.id == y.id).unwrap();
    assert_eq!(s.hinweis, None, "{s:?}");
    let si = ls[1].vorschlaege.iter().find(|s| s.id == inv).unwrap();
    assert!(si.hinweis.as_deref().is_some_and(|h| h.contains("Vorauszahlung")), "{si:?}");
    let c = ls[2].vorschlaege.iter().find(|s| s.art == COMBINATION).unwrap_or_else(|| panic!("{:?}", ls[2].vorschlaege));
    assert!(c.konfidenz >= 90 && c.teile.len() == 2, "{c:?}");
    let done = confirm(&db, &a, ls[0].id, &ConfirmInput { art: INCOMING.into(), id: y.id, ueberzahlung: false, ..Default::default() }).await.unwrap();
    assert_eq!(booking_day(&db, done.umsatz.buchung_id.unwrap()).await, before);
    assert_eq!(open_doc(&db, y.id).await, d("0.00"));
}
