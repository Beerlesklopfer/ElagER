// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Sending invoices by e-mail on SQLite, through lettre's stub transport (no
//! network). Invented data. PostgreSQL/MariaDB: `invoice_tests::server_suite`.

use super::*;
use crate::db::test_db;
use crate::domain::invoice::{create_draft, issue, DraftPatch, LineInput, NewDraft, Store, DIR_NAME};
use chrono::Days;
use std::str::FromStr;

fn actor() -> Actor {
    Actor::new("test")
}

async fn setup() -> (tempfile::TempDir, Db, Store) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw(
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'buero@example.org', '123/456/78901', 1, 14)",
    )
    .await
    .unwrap();
    db.execute_raw(
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ('Geschäftskonto', 'Beispielbank', 'DE02120300000000202051', 'BYLADEM1001', 1, 1, 1, 1)",
    )
    .await
    .unwrap();
    db.execute_raw(
        "INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, EMail, KundNr, Kunde) VALUES \
         (1, 'Erika Mustermann', 'Hauptstraße 5', '54321', 'Beispielheim', 'DE', 'erika@example.com', 'K-7', 1)",
    )
    .await
    .unwrap();
    let store = Store { root: dir.path().join(DIR_NAME) };
    (dir, db, store)
}

fn line(name: &str, preis: &str) -> LineInput {
    LineInput {
        anlage_id: None,
        bezeichnung: name.into(),
        beschreibung: None,
        menge: Decimal::ONE,
        einheit: None,
        einzelpreis: Decimal::from_str(preis).unwrap(),
        ust_kategorie: None,
        ust_stufe: None,
        bauteilvariante_id: None,
        projektpos_id: None,
    }
}

/// An issued invoice; `due`: its due date (default: by the payment term).
async fn issued(db: &Db, store: &Store, due: Option<NaiveDate>) -> (i64, String) {
    let id = create_draft(db, &actor(), &NewDraft { adr_id: Some(1), positionen: Some(vec![line("Reparatur", "1234.50")]), ..Default::default() })
        .await
        .unwrap();
    if let Some(d) = due {
        crate::domain::invoice::update_draft(db, &actor(), id, &DraftPatch { faellig: Some(Some(d)), ..Default::default() }).await.unwrap();
    }
    let r = issue(db, store, &actor(), id).await.unwrap();
    (id, r.nummer)
}

fn req(kind: Kind) -> SendRequest {
    SendRequest { art: kind, confirm: true, ..Default::default() }
}

async fn log_rows(db: &Db, id: i64) -> Vec<LogEntry> {
    log(db, id).await.unwrap()
}

#[test]
fn templates_and_placeholders() {
    let vals = vec![("nummer", "RE2026-0001".to_string()), ("betrag", "1.234,50 €".into()), ("firma", "Werkstatt".into())];
    assert_eq!(render("Rechnung {nummer} über {betrag}", &vals), "Rechnung RE2026-0001 über 1.234,50 €");
    // unknown placeholders and lone braces stay
    assert_eq!(render("{unbekannt} {nummer} { } {", &vals), "{unbekannt} RE2026-0001 { } {");
    assert_eq!(render("{firma}{firma}", &vals), "WerkstattWerkstatt");
    // {{name}} (also with spaces inside) and the older {name}, mixed
    assert_eq!(render("Rechnung {{nummer}} über {{ betrag }}", &vals), "Rechnung RE2026-0001 über 1.234,50 €");
    assert_eq!(render("{{nummer}}/{nummer}/{{  firma\t}}", &vals), "RE2026-0001/RE2026-0001/Werkstatt");
    assert_eq!(render("{{firma}}{{firma}}", &vals), "WerkstattWerkstatt");
    // unknown, malformed and lone braces stay
    assert_eq!(render("{{unbekannt}} {{ }} {{nummer} {{ {{", &vals), "{{unbekannt}} {{ }} {RE2026-0001 {{ {{");
    assert_eq!(render("{ nummer }", &vals), "{ nummer }", "spaces only in double braces");
    // a value is never expanded again
    let tricky = vec![("kunde", "{{betrag}} {nummer}".to_string()), ("betrag", "1 €".to_string()), ("nummer", "RE-9".to_string())];
    assert_eq!(render("{{kunde}} / {kunde} / {{betrag}}", &tricky), "{{betrag}} {nummer} / {{betrag}} {nummer} / 1 €");
    assert_eq!(render_subject("{{kunde}}", &tricky), "{{betrag}} {nummer}");

    assert_eq!(de_amount(Decimal::from_str("1234.5").unwrap(), "EUR"), "1.234,50 €");
    assert_eq!(de_amount(Decimal::from_str("-232.5").unwrap(), "EUR"), "-232,50 €");
    assert_eq!(de_amount(Decimal::from_str("1000000").unwrap(), "USD"), "1.000.000,00 USD");
    assert_eq!(de_amount(Decimal::from_str("0.5").unwrap(), ""), "0,50 €");

    // empty templates: the defaults
    let t = Templates { betreff_rechnung: Some("  ".into()), ..Default::default() };
    assert_eq!(t.pick(Kind::Rechnung, false), (DEFAULT_SUBJECT_INVOICE.to_string(), DEFAULT_TEXT_INVOICE.to_string()));
    assert_eq!(t.pick(Kind::Rechnung, true).1, DEFAULT_TEXT_STORNO);
    assert_eq!(t.pick(Kind::Erinnerung, false), (DEFAULT_SUBJECT_REMINDER.to_string(), DEFAULT_TEXT_REMINDER.to_string()));
    let own = Templates { betreff_erinnerung: Some("Erinnerung {nummer}".into()), text_erinnerung: Some("Bitte zahlen: {betrag}".into()), ..Default::default() };
    assert_eq!(own.pick(Kind::Erinnerung, false), ("Erinnerung {nummer}".to_string(), "Bitte zahlen: {betrag}".to_string()));
    // every placeholder of the defaults is known
    for tpl in [DEFAULT_SUBJECT_INVOICE, DEFAULT_TEXT_INVOICE, DEFAULT_TEXT_STORNO, DEFAULT_SUBJECT_REMINDER, DEFAULT_TEXT_REMINDER] {
        let all: Vec<(&str, String)> = PLACEHOLDERS.iter().map(|(k, _)| (*k, "X".to_string())).collect();
        assert!(!render(tpl, &all).contains('{'), "{tpl}");
    }
}

#[test]
fn salutation_cases() {
    let s = |a: Option<&str>, v: Option<&str>, n: Option<&str>, du: bool| salutation(a, v, n, du);
    // formal with salutation and last name
    assert_eq!(s(Some("frau"), Some("Erika"), Some("Mustermann"), false), "Sehr geehrte Frau Mustermann,");
    assert_eq!(s(Some("herr"), None, Some("Muster"), false), "Sehr geehrter Herr Muster,");
    assert_eq!(s(Some("Herr"), None, Some(" von  Muster "), false), "Sehr geehrter Herr von Muster,");
    // neutral or no salutation, but a name
    assert_eq!(s(Some("neutral"), Some("Kim"), Some("Muster"), false), "Guten Tag Kim Muster,");
    assert_eq!(s(None, Some("Kim"), Some("Muster"), false), "Guten Tag Kim Muster,");
    assert_eq!(s(None, None, Some("Muster"), false), "Guten Tag Muster,");
    assert_eq!(s(None, Some(" Kim "), None, false), "Guten Tag Kim,");
    // frau/herr without last name: no "Frau Kim"
    assert_eq!(s(Some("frau"), Some("Erika"), None, false), "Guten Tag Erika,");
    assert_eq!(s(Some("herr"), None, None, false), SALUTATION_DEFAULT);
    // informal
    assert_eq!(s(Some("frau"), Some("Erika"), Some("Mustermann"), true), "Hallo Erika,");
    assert_eq!(s(None, None, Some("Mustermann"), true), "Hallo Mustermann,");
    assert_eq!(s(None, Some("  "), None, true), SALUTATION_DEFAULT);
    // no contact data
    assert_eq!(s(None, None, None, false), "Sehr geehrte Damen und Herren,");
    assert_eq!(s(Some("neutral"), Some(""), Some(" "), false), SALUTATION_DEFAULT);
    assert_eq!(salutation_of(None), SALUTATION_DEFAULT);
    // never a line break, even if one slipped into the database
    assert!(!s(Some("frau"), None, Some("Muster\r\nBcc: x@example.com"), false).contains(['\r', '\n']));
    // the defaults start with the salutation; the subject never gets it
    for t in [DEFAULT_TEXT_INVOICE, DEFAULT_TEXT_STORNO, DEFAULT_TEXT_REMINDER] {
        assert!(t.starts_with("{{anrede}}\n\n"), "{t}");
    }
    let vals = vec![("anrede", "Hallo Kim,".to_string()), ("nummer", "RE-1".to_string())];
    assert_eq!(render_subject("{anrede} {nummer}", &vals), "RE-1");
    assert_eq!(render_subject("Rechnung  {anrede} {nummer} ", &vals), "Rechnung RE-1");
    assert_eq!(render_subject("Rechnung  {nummer}", &vals), "Rechnung  RE-1", "without {{anrede}}: unchanged");
    assert_eq!(render_subject("{anrede}{nummer}", &[("nummer", "RE-2".to_string())]), "RE-2");
    assert_eq!(render("{anrede}\n{nummer}", &vals), "Hallo Kim,\nRE-1");
    assert_eq!(render("{{ anrede }}\n{{nummer}}", &vals), "Hallo Kim,\nRE-1");
    assert_eq!(render_subject("{{anrede}} Rechnung {{ nummer }}", &vals), "Rechnung RE-1");
    assert_eq!(render_subject("Rechnung {{ anrede }}  {{nummer}}", &vals), "Rechnung RE-1");
}

#[tokio::test]
async fn send_invoice_end_to_end() {
    let (_dir, db, store) = setup().await;
    let (id, nr) = issued(&db, &store, None).await;
    let st = mail::Status { configured: true, absender: Some("rechnung@example.org".into()), fehler: None, relay: false, ..Default::default() };

    // prefilled: the address's EMail, BCC the company's e-mail, rendered template
    let p = prepare(&db, st.clone(), &actor(), id, Kind::Rechnung).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("erika@example.com", "adresse"));
    assert_eq!(p.bcc.as_deref(), Some("buero@example.org"));
    assert_eq!(p.betreff, format!("Rechnung {nr}"));
    assert!(p.text.contains(&nr) && p.text.contains("1.234,50 €") && p.text.contains("Musterwerkstatt Elektronik"), "{}", p.text);
    assert_eq!(p.anhang, format!("{nr}.pdf"));
    assert!(!p.schon_versendet && !p.erinnerung_moeglich);
    // the invoice e-mail of the address wins
    let row = |z: &str, e: &str| crate::domain::address_emails::AdrEmailInput { zweck: Some(z.into()), email: e.into(), ..Default::default() };
    crate::domain::address_emails::replace(&db, &actor(), 1, &[row("rechnung", "buchhaltung@example.com"), row("mahnung", "mahnung@example.com")]).await.unwrap();
    let p = prepare(&db, st.clone(), &actor(), id, Kind::Rechnung).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("buchhaltung@example.com", "rechnung"));
    assert!(p.text.starts_with("Sehr geehrte Damen und Herren,\n\n"), "{}", p.text);
    // the contact person of the first recipient gives {anrede}
    let contact = |z: &str, e: &str, an: Option<&str>, v: Option<&str>, n: Option<&str>, du: bool| crate::domain::address_emails::AdrEmailInput {
        zweck: Some(z.into()),
        email: e.into(),
        anrede: an.map(Into::into),
        vorname: v.map(Into::into),
        nachname: n.map(Into::into),
        du,
        ..Default::default()
    };
    crate::domain::address_emails::replace(
        &db,
        &actor(),
        1,
        &[
            contact("rechnung", "buchhaltung@example.com", Some("frau"), Some("Erika"), Some("Beispiel"), false),
            contact("rechnung", "chef@example.com", Some("herr"), None, Some("Chef"), false),
            contact("mahnung", "mahnung@example.com", None, Some("Kim"), None, true),
        ],
    )
    .await
    .unwrap();
    let p = prepare(&db, st.clone(), &actor(), id, Kind::Rechnung).await.unwrap();
    assert_eq!(p.an, "buchhaltung@example.com, chef@example.com");
    assert!(p.text.starts_with("Sehr geehrte Frau Beispiel,\n\nanbei"), "{}", p.text);
    assert!(!p.betreff.contains("Frau"), "{}", p.betreff);
    crate::domain::address_emails::replace(&db, &actor(), 1, &[row("rechnung", "buchhaltung@example.com"), row("mahnung", "mahnung@example.com")]).await.unwrap();

    // company templates (v25 columns)
    db.execute_raw("UPDATE elager_firma SET Mail_Betreff_Rechnung = 'Ihre {art} {{nummer}} ({{ kundennummer }})'").await.unwrap();
    let p = prepare(&db, st.clone(), &actor(), id, Kind::Rechnung).await.unwrap();
    assert_eq!(p.betreff, format!("Ihre Rechnung {nr} (K-7)"));

    let (cfg, stub) = mail::Config::stub("Werkstatt <rechnung@example.org>", true);
    // without confirm: refused, nothing sent
    let e = send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { confirm: false, ..req(Kind::Rechnung) }).await.unwrap_err();
    assert!(e.to_string().contains("Bestätigung"), "{e}");
    assert!(stub.messages().await.is_empty());

    let r = send(&db, &store, Ok(cfg.clone()), &actor(), id, &req(Kind::Rechnung)).await.unwrap();
    assert_eq!(r.an, "buchhaltung@example.com");
    assert_eq!(r.bcc.as_deref(), Some("buero@example.org"));
    assert_eq!(r.anhang, format!("{nr}.pdf"));
    let msgs = stub.messages().await;
    assert_eq!(msgs.len(), 1);
    let (env, raw) = &msgs[0];
    assert!(env.to().iter().any(|a| a.to_string() == "buero@example.org"), "BCC in the envelope");
    assert!(raw.contains("To: buchhaltung@example.com"), "{raw}");
    assert!(raw.contains("From: Werkstatt <rechnung@example.org>"), "{raw}");
    assert!(!raw.contains("buero@example.org"), "BCC never in the headers");
    assert!(raw.contains(&format!("filename=\"{nr}.pdf\"")), "{raw}");
    assert!(raw.contains("Content-Type: application/pdf"));
    assert_eq!(raw.matches("Content-Disposition: attachment").count(), 1, "only the PDF (the XML is inside it)");
    assert!(raw.contains(&format!("Message-ID: {}", r.message_id)));

    // logged, shown in detail and list
    let l = log_rows(&db, id).await;
    assert_eq!(l.len(), 1);
    assert!(l[0].ok && l[0].fehler.is_none());
    assert_eq!((l[0].art.as_str(), l[0].an.as_str(), l[0].benutzer.as_deref()), ("Rechnung", "buchhaltung@example.com", Some("test")));
    assert_eq!(l[0].message_id.as_deref(), Some(r.message_id.as_str()));
    let inv = crate::domain::invoice::get(&db, id).await.unwrap();
    assert_eq!(inv.versand.len(), 1);
    let row = crate::domain::invoice::list(&db, &Default::default()).await.unwrap().into_iter().find(|r| r.id == id).unwrap();
    assert_eq!(row.versand_anzahl, 1);
    assert!(row.versendet_am.is_some());
    // the invoice row stays as issued (never updated)
    assert_eq!(inv.status, crate::domain::invoice::ISSUED);

    // again: only with erneut
    let e = send(&db, &store, Ok(cfg.clone()), &actor(), id, &req(Kind::Rechnung)).await.unwrap_err();
    assert!(e.to_string().contains("schon am"), "{e}");
    let mut again = req(Kind::Rechnung);
    again.erneut = true;
    again.an = Some("andere@example.com".into());
    again.bcc = Some(false);
    again.betreff = Some("Kopie".into());
    again.text = Some("Hallo".into());
    let r2 = send(&db, &store, Ok(cfg.clone()), &actor(), id, &again).await.unwrap();
    assert_eq!((r2.an.as_str(), r2.bcc), ("andere@example.com", None));
    let all = stub.messages().await;
    let (env, raw) = &all[1];
    assert_eq!(env.to().len(), 1);
    assert!(raw.contains("Subject: Kopie") && raw.contains("Hallo"));

    // the log is append-only
    assert!(db.execute_raw(&format!("UPDATE {TABLE} SET An = 'x@example.com'")).await.is_err());
    assert!(db.execute_raw(&format!("DELETE FROM {TABLE}")).await.is_err());

    // a failing transport: logged with the error
    let (bad, _) = mail::Config::stub("rechnung@example.org", false);
    let e = send(&db, &store, Ok(bad), &actor(), id, &again).await.unwrap_err();
    let l = log_rows(&db, id).await;
    assert_eq!(l.len(), 3);
    assert!(!l[0].ok && l[0].fehler.as_deref().is_some_and(|f| f == e.to_string()), "{:?}", l[0]);
}

#[tokio::test]
async fn refusals() {
    let (_dir, db, store) = setup().await;
    let (cfg, stub) = mail::Config::stub("rechnung@example.org", true);
    let st = mail::Status::default();

    // a draft is never sent
    let draft = create_draft(&db, &actor(), &NewDraft { adr_id: Some(1), positionen: Some(vec![line("A", "10")]), ..Default::default() }).await.unwrap();
    for k in [Kind::Rechnung, Kind::Erinnerung] {
        assert!(prepare(&db, st.clone(), &actor(), draft, k).await.unwrap_err().to_string().contains("Entwurf"));
        assert!(send(&db, &store, Ok(cfg.clone()), &actor(), draft, &req(k)).await.unwrap_err().to_string().contains("Entwurf"));
    }
    assert!(log_rows(&db, draft).await.is_empty());

    // not set up: a clear German error, nothing logged
    let (id, _) = issued(&db, &store, None).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("elager.ini"), "[Server]\nBind=127.0.0.1:1\n").unwrap();
    let ini = crate::settings::ElagerIni::load(dir.path().join("elager.ini")).unwrap();
    let e = send(&db, &store, mail::require(&ini, None), &actor(), id, &req(Kind::Rechnung)).await.unwrap_err();
    assert!(e.to_string().contains("E-Mail-Versand ist nicht eingerichtet") && e.to_string().contains("Absender fehlt"), "{e}");
    assert!(log_rows(&db, id).await.is_empty());

    // reminder: not before the due date
    let e = send(&db, &store, Ok(cfg.clone()), &actor(), id, &req(Kind::Erinnerung)).await.unwrap_err();
    assert!(e.to_string().contains("fällig"), "{e}");

    // overdue: possible, with the reminder template
    let past = crate::domain::today() - Days::new(10);
    let (od, nr) = issued(&db, &store, Some(past)).await;
    let inv = crate::domain::invoice::get(&db, od).await.unwrap();
    assert!(inv.erinnerung_moeglich);
    let p = prepare(&db, st.clone(), &actor(), od, Kind::Erinnerung).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("erika@example.com", "adresse"));
    assert_eq!(p.betreff, format!("Zahlungserinnerung zur Rechnung {nr}"));
    assert!(p.text.contains(&past.format("%d.%m.%Y").to_string()), "{}", p.text);
    // adr.EMail: no contact person
    assert!(p.text.starts_with("Sehr geehrte Damen und Herren,\n\n"), "{}", p.text);
    // reminders: the mahnung row's contact, informal
    let contact = |z: &str, e: &str, an: Option<&str>, v: Option<&str>, n: Option<&str>, du: bool| crate::domain::address_emails::AdrEmailInput {
        zweck: Some(z.into()),
        email: e.into(),
        anrede: an.map(Into::into),
        vorname: v.map(Into::into),
        nachname: n.map(Into::into),
        du,
        ..Default::default()
    };
    crate::domain::address_emails::replace(
        &db,
        &actor(),
        1,
        &[contact("mahnung", "mahnung@example.com", None, Some("Kim"), Some("Muster"), true), contact("rechnung", "chef@example.com", Some("herr"), None, Some("Chef"), false)],
    )
    .await
    .unwrap();
    let p = prepare(&db, st.clone(), &actor(), od, Kind::Erinnerung).await.unwrap();
    assert_eq!(p.an, "mahnung@example.com");
    assert!(p.text.starts_with("Hallo Kim,\n\n"), "{}", p.text);
    // sent without text: from the template, {anrede} of the (edited) first recipient
    let n0 = stub.messages().await.len();
    send(&db, &store, Ok(cfg.clone()), &actor(), od, &SendRequest { an: Some("CHEF@example.com, mahnung@example.com".into()), ..req(Kind::Erinnerung) }).await.unwrap();
    send(&db, &store, Ok(cfg.clone()), &actor(), od, &SendRequest { an: Some("fremd@example.com".into()), erneut: true, ..req(Kind::Erinnerung) }).await.unwrap();
    send(&db, &store, Ok(cfg.clone()), &actor(), od, &SendRequest { erneut: true, ..req(Kind::Erinnerung) }).await.unwrap();
    let msgs = stub.messages().await;
    assert_eq!(msgs.len(), n0 + 3);
    // chef@ is a rechnung row, the reminder resolves to mahnung: not its contact
    assert!(msgs[n0].1.contains("Sehr geehrte Damen und Herren,") && !msgs[n0].1.contains("Herr Chef"), "{}", msgs[n0].1);
    assert!(msgs[n0 + 1].1.contains("Sehr geehrte Damen und Herren,"), "{}", msgs[n0 + 1].1);
    assert!(msgs[n0 + 2].1.contains("Hallo Kim,"), "{}", msgs[n0 + 2].1);
    // adr.EMail is the recipient: a contact of another purpose with the same
    // address (or any other address) never gives the salutation
    crate::domain::address_emails::replace(
        &db,
        &actor(),
        1,
        &[contact("bestellung", "erika@example.com", Some("frau"), Some("Erika"), Some("Einkauf"), false), contact("bestellung", "einkauf@example.com", Some("herr"), None, Some("Lager"), false)],
    )
    .await
    .unwrap();
    let p = prepare(&db, st.clone(), &actor(), od, Kind::Erinnerung).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("erika@example.com", "adresse"));
    assert!(p.text.starts_with("Sehr geehrte Damen und Herren,\n\n"), "{}", p.text);
    let n0 = stub.messages().await.len();
    for an in ["Erika@example.com", "einkauf@example.com"] {
        send(&db, &store, Ok(cfg.clone()), &actor(), od, &SendRequest { an: Some(an.into()), erneut: true, ..req(Kind::Erinnerung) }).await.unwrap();
    }
    let msgs = stub.messages().await;
    for (_, raw) in &msgs[n0..] {
        assert!(raw.contains("Sehr geehrte Damen und Herren,") && !raw.contains("Einkauf,") && !raw.contains("Lager,"), "{raw}");
    }
    crate::domain::address_emails::replace(&db, &actor(), 1, &[]).await.unwrap();
    assert_eq!(log_rows(&db, od).await[0].art, "Erinnerung");
    send(&db, &store, Ok(cfg.clone()), &actor(), od, &SendRequest { erneut: true, ..req(Kind::Erinnerung) }).await.unwrap();
    assert_eq!(log_rows(&db, od).await[0].art, "Erinnerung");
    // the invoice itself was not sent yet: no erneut needed for it
    send(&db, &store, Ok(cfg.clone()), &actor(), od, &req(Kind::Rechnung)).await.unwrap();

    // paid: no reminder
    crate::domain::invoice::mark_paid(&db, &actor(), od, &Default::default()).await.unwrap();
    let e = send(&db, &store, Ok(cfg.clone()), &actor(), od, &SendRequest { erneut: true, ..req(Kind::Erinnerung) }).await.unwrap_err();
    assert!(e.to_string().contains("bezahlt"), "{e}");

    // cancelled: no reminder, the cancellation invoice is sent instead (own default text)
    let (od2, nr2) = issued(&db, &store, Some(past)).await;
    let s = crate::domain::invoice::cancel(&db, &store, &actor(), od2).await.unwrap();
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), od2, &req(Kind::Erinnerung)).await.unwrap_err().to_string().contains("storniert"));
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), od2, &req(Kind::Rechnung)).await.unwrap_err().to_string().contains("storniert"));
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), s.id, &req(Kind::Erinnerung)).await.unwrap_err().to_string().contains("Storno"));
    let p = prepare(&db, st.clone(), &actor(), s.id, Kind::Rechnung).await.unwrap();
    assert_eq!(p.betreff, format!("Stornorechnung {}", s.nummer));
    assert!(p.text.contains(&nr2), "{}", p.text);

    // a changed PDF: refused and logged
    let (hid, _) = issued(&db, &store, None).await;
    let inv = crate::domain::invoice::get(&db, hid).await.unwrap();
    let path = store.path(inv.datei.as_deref().unwrap()).unwrap();
    let mut perm = std::fs::metadata(&path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perm.set_readonly(false);
    std::fs::set_permissions(&path, perm).unwrap();
    std::fs::write(&path, b"%PDF-1.7 manipuliert").unwrap();
    let n = stub.messages().await.len();
    let e = send(&db, &store, Ok(cfg.clone()), &actor(), hid, &req(Kind::Rechnung)).await.unwrap_err();
    assert!(e.to_string().contains("SHA-256"), "{e}");
    assert_eq!(stub.messages().await.len(), n, "nothing sent");
    let l = log_rows(&db, hid).await;
    assert_eq!(l.len(), 1);
    assert!(!l[0].ok && l[0].fehler.as_deref().unwrap_or("").contains("SHA-256"));

    // no recipient
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, Kunde) VALUES (2, 'Ohne Mail', 'Weg 1', '12345', 'Ort', 'DE', 1)").await.unwrap();
    let nid = create_draft(&db, &actor(), &NewDraft { adr_id: Some(2), positionen: Some(vec![line("A", "10")]), ..Default::default() }).await.unwrap();
    issue(&db, &store, &actor(), nid).await.unwrap();
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), nid, &req(Kind::Rechnung)).await.unwrap_err().to_string().contains("Kein Empfänger"));
    // an invalid recipient typed in the dialog
    let bad = SendRequest { an: Some("kein-at".into()), ..req(Kind::Rechnung) };
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), nid, &bad).await.unwrap_err().to_string().contains("Empfänger"));
    // BCC without a company e-mail
    db.execute_raw("UPDATE elager_firma SET Email = NULL").await.unwrap();
    let r = SendRequest { an: Some("x@example.com".into()), ..req(Kind::Rechnung) };
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), nid, &r).await.unwrap_err().to_string().contains("BCC"));
}

/// Sent, but the log row fails: success with a warning, never sent twice by
/// accident; a failing log on an error keeps the original error.
#[tokio::test]
async fn log_failure_after_send() {
    let (_d, db, store) = setup().await;
    let (id, _) = issued(&db, &store, None).await;
    db.execute_raw("CREATE TRIGGER test_versand_kaputt BEFORE INSERT ON elager_rechnung_versand BEGIN SELECT RAISE(ABORT, 'Protokoll kaputt'); END")
        .await
        .unwrap();
    // error branch: the SMTP error comes back, not the log error
    let (bad, _) = mail::Config::stub("rechnung@example.org", false);
    let e = send(&db, &store, Ok(bad), &actor(), id, &req(Kind::Rechnung)).await.unwrap_err().to_string();
    assert!(e.contains("Versand fehlgeschlagen") && !e.contains("Protokoll kaputt"), "{e}");
    // success branch: Ok with a warning
    let (cfg, stub) = mail::Config::stub("rechnung@example.org", true);
    let r = send(&db, &store, Ok(cfg.clone()), &actor(), id, &req(Kind::Rechnung)).await.unwrap();
    assert!(r.ok && r.protokoll_id == 0 && r.warnung.as_deref().unwrap().contains("Versandprotokoll"), "{r:?}");
    assert_eq!(stub.messages().await.len(), 1);
    assert!(log_rows(&db, id).await.is_empty());
    // the missing row counts as sent
    let e = send(&db, &store, Ok(cfg.clone()), &actor(), id, &req(Kind::Rechnung)).await.unwrap_err().to_string();
    assert!(e.contains("erneut"), "{e}");
    assert_eq!(stub.messages().await.len(), 1);
    let p = prepare(&db, mail::Status::default(), &actor(), id, Kind::Rechnung).await.unwrap();
    assert!(p.schon_versendet);
}

/// Subject or text given but empty is refused; the text has an upper limit.
#[tokio::test]
async fn empty_or_long_text_refused() {
    let (_d, db, store) = setup().await;
    let (id, _) = issued(&db, &store, None).await;
    let (cfg, stub) = mail::Config::stub("rechnung@example.org", true);
    for (r, want) in [
        (SendRequest { text: Some("  \n".into()), ..req(Kind::Rechnung) }, "Text ist leer"),
        (SendRequest { betreff: Some(" ".into()), ..req(Kind::Rechnung) }, "Betreff ist leer"),
        (SendRequest { text: Some("x".repeat(MAX_TEXT + 1)), ..req(Kind::Rechnung) }, "höchstens"),
    ] {
        let e = send(&db, &store, Ok(cfg.clone()), &actor(), id, &r).await.unwrap_err().to_string();
        assert!(e.contains(want), "{e}");
    }
    assert!(stub.messages().await.is_empty());
}

/// The mail templates stay editable on a version that issued invoices name;
/// everything else on it stays locked.
#[tokio::test]
async fn templates_editable_on_locked_version() {
    use crate::domain::sales_company as sc;
    let (_d, db, store) = setup().await;
    issued(&db, &store, None).await;
    let c = sc::valid_on(&db, crate::domain::today()).await.unwrap().unwrap();
    let id = c.id.unwrap();
    let mut body = serde_json::to_value(&c).unwrap();
    body.as_object_mut().unwrap().retain(|k, _| sc::FIELDS.contains(&k.as_str()));
    body["id"] = serde_json::json!(id);
    body["mail_betreff_rechnung"] = serde_json::json!("Ihre {art} {nummer}");
    body["mail_text_erinnerung"] = serde_json::json!("Bitte zahlen.");
    let s = sc::save(&db, &actor(), &body).await.unwrap();
    assert_eq!((s.id, s.neu), (id, false));
    assert_eq!(s.firma.company.mail_betreff_rechnung.as_deref(), Some("Ihre {art} {nummer}"));
    assert_eq!(s.firma.company.mail_text_erinnerung.as_deref(), Some("Bitte zahlen."));
    // anything printed on the invoice: refused
    body["name"] = serde_json::json!("Andere Firma");
    let e = sc::save(&db, &actor(), &body).await.unwrap_err().to_string();
    assert!(e.contains("ausgestellten Rechnung"), "{e}");
    assert_eq!(sc::valid_on(&db, crate::domain::today()).await.unwrap().unwrap().name, c.name);
}

/// An in-memory mailbox for drafts (only INBOX: Drafts is created).
fn drafts_box() -> std::sync::Arc<tokio::sync::Mutex<crate::mailapp::store::fake::FakeStore>> {
    std::sync::Arc::new(tokio::sync::Mutex::new(crate::mailapp::store::fake::FakeStore::new(&[("INBOX", None)])))
}

/// „Als Entwurf speichern“: no confirmation needed, nothing sent or logged as
/// sent; the mail (PDF, BCC, signature, header) lies in the created Drafts
/// folder with \Draft. Sent later from the mail app, the send is entered at
/// the invoice once; the mail the app builds carries no X-ElageR header.
#[tokio::test]
async fn draft_then_sent_from_the_mail_app() {
    use crate::domain::doc_drafts;
    let (_dir, db, store) = setup().await;
    let (id, nr) = issued(&db, &store, None).await;
    let (mut cfg, stub) = mail::Config::stub("Werkstatt <rechnung@example.org>", true);
    crate::domain::mail_footer::save(&db, &actor(), Some("{{firma}}\nTel. {{telefon}}\n{{anschrift}}"), true).await.unwrap();
    let fake = drafts_box();
    cfg.drafts_stub = Some(fake.clone());
    let r = send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { art: Kind::Rechnung, entwurf: true, ..Default::default() }).await.unwrap();
    assert_eq!((r.entwurf_ordner.as_deref(), r.protokoll_id), (Some("Drafts"), 0));
    assert!(stub.messages().await.is_empty(), "nothing sent");
    assert!(log_rows(&db, id).await.is_empty(), "nothing logged as sent");
    let raw = {
        let f = fake.lock().await;
        assert!(f.log.contains(&"CREATE Drafts".to_string()), "{:?}", f.log);
        let (flags, raw) = f.folders["Drafts"].messages.values().next().unwrap().clone();
        assert!(flags.contains(&"\\Draft".to_string()), "{flags:?}");
        raw
    };
    let text = String::from_utf8_lossy(&raw).to_string();
    assert!(text.contains(&format!("filename=\"{nr}.pdf\"")), "{text}");
    assert!(text.contains("X-ElageR-Beleg: rechnung ") && text.contains("Bcc: buero@example.org"), "{text}");
    // the template with the signature (the line without a phone number left out)
    let body = crate::mailapp::parse::view(&raw, false).unwrap().text.unwrap_or_default().replace("\r\n", "\n");
    assert!(body.ends_with("\n\n-- \nMusterwerkstatt Elektronik\nBeispielweg 1, 12345 Musterstadt"), "{body}");
    assert!(!body.contains("Tel."), "{body}");
    // the dialog lists the draft; nothing counts as sent; its text has the signature
    crate::domain::mail_footer::save(&db, &actor(), Some("{{firma}}"), true).await.unwrap();
    let st = mail::Status::default();
    let p = prepare(&db, st, &actor(), id, Kind::Rechnung).await.unwrap();
    assert_eq!(p.entwuerfe.len(), 1);
    assert_eq!(p.entwuerfe[0].ordner.as_deref(), Some("Drafts"));
    assert!(!p.schon_versendet);
    assert!(p.text.ends_with("\n\n-- \nMusterwerkstatt Elektronik"), "{}", p.text);

    // the mail app sends the draft: built anew from its fields, with the PDF
    let v = crate::mailapp::parse::view(&raw, false).unwrap();
    let b = crate::mailapp::api::ComposeReq {
        konto_id: 1,
        an: "erika@example.com".into(),
        betreff: v.betreff.clone(),
        text: "Text".into(),
        original_anhaenge: v.anhaenge.iter().map(|x| x.index).collect(),
        ..Default::default()
    };
    let out = crate::mailapp::api::outgoing(&b, Some(&raw)).unwrap();
    let (msg, mid) = crate::mailapp::compose::build(&cfg.sender, &out, false).unwrap();
    let sent = String::from_utf8_lossy(&msg.formatted()).to_string();
    assert!(!sent.contains("X-ElageR"), "never goes out: {sent}");
    assert!(sent.contains(&format!("filename=\"{nr}.pdf\"")), "{sent}");
    let (beleg, bid, token) = doc_drafts::header_of(&raw).unwrap();
    assert_eq!((beleg.as_str(), bid), ("rechnung", id));
    // a header with another token links nothing
    assert!(doc_drafts::find(&db, "rechnung", id, "0000000000000000ffff", 1).await.unwrap().is_none());
    let row = doc_drafts::find(&db, &beleg, bid, &token, 1).await.unwrap().unwrap();
    let info = doc_drafts::SentInfo { message_id: mid.clone(), an: "erika@example.com".into(), bcc: None, absender: cfg.sender.to_string(), betreff: v.betreff.clone(), konto: None };
    let (projects, warn) = doc_drafts::record_send(&db, &store, &actor(), &row, &info).await.unwrap();
    assert!(warn.is_empty() && projects.is_empty(), "{warn:?}");
    let l = log_rows(&db, id).await;
    assert!(l.len() == 1 && l[0].ok && l[0].art == "Rechnung" && l[0].message_id.as_deref() == Some(mid.as_str()), "{l:?}");
    assert!(doc_drafts::find(&db, &beleg, bid, &token, 1).await.unwrap().is_none(), "entered once");
    assert!(doc_drafts::list(&db, "rechnung", id).await.unwrap()[0].versendet.is_some());
    let p = prepare(&db, mail::Status::default(), &actor(), id, Kind::Rechnung).await.unwrap();
    assert!(p.schon_versendet);
}

/// The footer of the organisation below the template text when sent
/// without the dialog's text (MCP), once.
#[tokio::test]
async fn footer_in_the_sent_text() {
    let (_dir, db, store) = setup().await;
    let (id, _) = issued(&db, &store, None).await;
    let (cfg, stub) = mail::Config::stub("rechnung@example.org", true);
    crate::domain::mail_footer::save(&db, &actor(), Some("{{firma}}\n{{email}}"), true).await.unwrap();
    send(&db, &store, Ok(cfg.clone()), &actor(), id, &req(Kind::Rechnung)).await.unwrap();
    let msgs = stub.messages().await;
    let body = crate::mailapp::parse::view(msgs[0].1.as_bytes(), false).unwrap().text.unwrap_or_default().replace("\r\n", "\n");
    assert!(body.ends_with("\n\n-- \nMusterwerkstatt Elektronik\nbuero@example.org"), "{body}");
    assert_eq!(body.matches("-- \n").count(), 1);
}

/// The mail app sends a document draft end to end: draft_ref → doc_draft_of
/// (token bound to the account) → sent without `X-ElageR` → record_doc_send;
/// not entered without the document's right or without its PDF, and only
/// once.
#[tokio::test]
async fn mail_app_sends_a_document_draft() {
    use crate::mailapp::api::{doc_draft_of, draft_ref, may_record, outgoing, record_doc_send, ComposeReq, MsgRef};
    use crate::mailapp::store::MailStore;
    let (_dir, db, store) = setup().await;
    let (id, nr) = issued(&db, &store, None).await;
    let (mut cfg, stub) = mail::Config::stub("Werkstatt <rechnung@example.org>", true);
    let fake = drafts_box();
    cfg.drafts_stub = Some(fake.clone());
    // stored through account 7
    cfg.imap = Some(Ok((7, crate::imap::Settings::new("127.0.0.1", Some(1), mail::Security::None, "u", "pw".into()))));
    send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { art: Kind::Rechnung, entwurf: true, ..Default::default() }).await.unwrap();
    let (tree, uid, uidvalidity, raw) = {
        let mut f = fake.lock().await;
        let list = f.folders().await.unwrap();
        let d = &f.folders["Drafts"];
        let (uid, (_, raw)) = d.messages.iter().next().map(|(u, m)| (*u, m.clone())).unwrap();
        (crate::mailapp::service::folder_tree(&list, None), uid, d.uidvalidity, raw)
    };
    let d = draft_ref(Some(&MsgRef { konto_id: 7, ordner: "Drafts".into(), uid, uidvalidity: Some(uidvalidity) }), 7, &tree).unwrap().unwrap();
    assert!(doc_draft_of(&db, &raw, 8).await.is_none(), "another account links nothing");
    let row = doc_draft_of(&db, &raw, d.konto_id).await.unwrap();
    assert_eq!((row.beleg.as_str(), row.beleg_id, row.konto_id), ("rechnung", id, Some(7)));
    let v = crate::mailapp::parse::view(&raw, false).unwrap();
    let with_pdf = ComposeReq {
        konto_id: 7,
        an: "erika@example.com".into(),
        betreff: v.betreff.clone(),
        text: "Text".into(),
        original_anhaenge: v.anhaenge.iter().map(|x| x.index).collect(),
        entwurf: Some(d.clone()),
        ..Default::default()
    };
    let out = outgoing(&with_pdf, Some(&raw)).unwrap();
    let (msg, mid) = crate::mailapp::compose::build(&cfg.sender, &out, false).unwrap();
    let (mid, _) = mail::send_prepared(&cfg, msg, mid, &out.subject).await.unwrap();
    let sent = stub.messages().await[0].1.clone();
    assert!(!sent.contains("X-ElageR") && sent.contains(&format!("filename=\"{nr}.pdf\"")), "{sent}");
    let sender = cfg.sender.to_string();

    // without the document's right: sent, not entered
    let (f, w) = record_doc_send(&db, Ok(store.clone()), &actor(), false, &row, &out, &mid, &sender, None).await;
    assert!(f.is_none() && w[0].contains("Recht"), "{w:?}");
    // without the PDF: not entered
    let no_pdf = outgoing(&ComposeReq { original_anhaenge: vec![], ..with_pdf.clone() }, Some(&raw)).unwrap();
    let (f, w) = record_doc_send(&db, Ok(store.clone()), &actor(), true, &row, &no_pdf, &mid, &sender, None).await;
    assert!(f.is_none() && w[0].contains("PDF"), "{w:?}");
    assert!(log_rows(&db, id).await.is_empty());
    assert!(doc_draft_of(&db, &raw, 7).await.is_some(), "still open");

    let (f, w) = record_doc_send(&db, Ok(store.clone()), &actor(), true, &row, &out, &mid, &sender, None).await;
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(f.map(|f| (f.1, f.2)), Some(("rechnung", id)));
    let l = log_rows(&db, id).await;
    assert!(l.len() == 1 && l[0].message_id.as_deref() == Some(mid.as_str()), "{l:?}");
    // the same draft once more (two sends at once): entered once only
    let (f, w) = record_doc_send(&db, Ok(store.clone()), &actor(), true, &row, &out, &mid, &sender, None).await;
    assert!(f.is_none() && w[0].contains("schon"), "{w:?}");
    assert_eq!(log_rows(&db, id).await.len(), 1);
    assert!(doc_draft_of(&db, &raw, 7).await.is_none());

    // the rights: invoices and offers like Verkauf (Einstellungen), purchase orders Bestellungen
    use crate::api::Access;
    use crate::auth::{Right, SessionUser};
    let user = |rechte: Vec<Right>| Access::Session(SessionUser { id: 1, name: "anna".into(), rolle: None, rechte, client: None });
    assert!(may_record(&user(vec![Right::Mail, Right::Einstellungen]), "rechnung"));
    assert!(!may_record(&user(vec![Right::Mail]), "rechnung"));
    assert!(!may_record(&user(vec![Right::Mail, Right::Bestellungen]), "angebot"));
    assert!(may_record(&user(vec![Right::Mail, Right::Bestellungen]), "bestellung"));
    assert!(may_record(&Access::Local, "angebot") && may_record(&Access::Token, "bestellung"));
}

/// A clerk with a profile (v45): the invoice keeps the clerk of its issue;
/// its mails answer to the clerk (Reply-To) when the sending address is
/// another one, fill the clerk placeholders and the footer, and the log
/// names the account that sent.
#[tokio::test]
async fn clerk_reply_to_footer_and_account_in_the_log() {
    let (_dir, db, store) = setup().await;
    let h = crate::auth::hash_password("geheim123").unwrap();
    let u = crate::auth::create_user(&db, &actor(), &crate::auth::NewUser { name: "test".into(), rolle: Some(serde_json::json!("admin")), ..Default::default() }, h).await.unwrap();
    let p = crate::auth::ProfilePatch {
        anzeigename: Some(Some("Anna Muster".into())),
        funktion: Some(Some("Inhaberin".into())),
        email: Some(Some("anna@example.org".into())),
        ..Default::default()
    };
    crate::auth::update_profile(&db, &actor(), u.id, &p).await.unwrap();
    let (id, _) = issued(&db, &store, None).await;
    assert_eq!(crate::domain::clerk::get(&db, "rechnung", id).await.unwrap().unwrap().name, "Anna Muster", "stored at issue");
    crate::domain::mail_footer::save(&db, &actor(), Some("{{sachbearbeiter}}\nTel. {{sachbearbeiter_telefon}}\n{{firma}}"), true).await.unwrap();
    db.execute_raw("UPDATE elager_firma SET Mail_Text_Rechnung = '{{anrede}}\nIhr Ansprechpartner: {{sachbearbeiter}} ({{sachbearbeiter_funktion}})\nTel. {{sachbearbeiter_telefon}}'").await.unwrap();
    // the dialog: the clerk, the template without the empty phone line, the footer below
    let p = prepare(&db, mail::Status::default(), &Actor::new("jemand"), id, Kind::Rechnung).await.unwrap();
    assert_eq!(p.sachbearbeiter.as_ref().map(|c| c.name.as_str()), Some("Anna Muster"), "the stored clerk, not the one who opens the dialog");
    assert!(p.text.ends_with("Ihr Ansprechpartner: Anna Muster (Inhaberin)\n\n-- \nAnna Muster\nMusterwerkstatt Elektronik"), "{}", p.text);
    assert!(!p.text.contains("Tel."), "{}", p.text);
    // a later profile change does not reach the invoice
    crate::auth::update_profile(&db, &actor(), u.id, &crate::auth::ProfilePatch { anzeigename: Some(Some("Anna Neu".into())), ..Default::default() }).await.unwrap();
    let (mut cfg, stub) = mail::Config::stub("Werkstatt <rechnung@example.org>", true);
    cfg.konto = Some("rechnung".into());
    send(&db, &store, Ok(cfg.clone()), &actor(), id, &req(Kind::Rechnung)).await.unwrap();
    let msgs = stub.messages().await;
    let raw = &msgs[0].1;
    assert!(raw.contains("Reply-To: \"Anna Muster\" <anna@example.org>"), "{raw}");
    let body = crate::mailapp::parse::view(raw.as_bytes(), false).unwrap().text.unwrap_or_default().replace("\r\n", "\n");
    assert!(body.ends_with("Ihr Ansprechpartner: Anna Muster (Inhaberin)\n\n-- \nAnna Muster\nMusterwerkstatt Elektronik"), "{body}");
    assert!(!body.contains("Anna Neu"));
    let l = log_rows(&db, id).await;
    assert_eq!((l[0].konto.as_deref(), l[0].benutzer.as_deref()), (Some("rechnung"), Some("test")));
    // a text of the dialog with the footer already: not twice
    let r = SendRequest { text: Some(p.text.clone()), erneut: true, ..req(Kind::Rechnung) };
    send(&db, &store, Ok(cfg.clone()), &actor(), id, &r).await.unwrap();
    let msgs = stub.messages().await;
    let body = crate::mailapp::parse::view(msgs[1].1.as_bytes(), false).unwrap().text.unwrap_or_default().replace("\r\n", "\n");
    assert_eq!(body.matches("-- \n").count(), 1, "{body}");
    // a text without it: the footer is added
    let r = SendRequest { text: Some("Kurz und knapp".into()), erneut: true, ..req(Kind::Rechnung) };
    send(&db, &store, Ok(cfg.clone()), &actor(), id, &r).await.unwrap();
    let msgs = stub.messages().await;
    let body = crate::mailapp::parse::view(msgs[2].1.as_bytes(), false).unwrap().text.unwrap_or_default().replace("\r\n", "\n");
    assert_eq!(body, "Kurz und knapp\n\n-- \nAnna Muster\nMusterwerkstatt Elektronik");
    // sent from the clerk's own address: no Reply-To
    let (cfg2, stub2) = mail::Config::stub("Anna Muster <anna@example.org>", true);
    send(&db, &store, Ok(cfg2), &actor(), id, &SendRequest { erneut: true, ..req(Kind::Rechnung) }).await.unwrap();
    assert!(!stub2.messages().await[0].1.contains("Reply-To:"));
}

/// An invoice sent from a personal mailbox (v45) with its BCC to the
/// company's invoice account: that copy, fetched there, is the own invoice
/// (same PDF) and never becomes an incoming document. The invoice keeps the
/// clerk stored at issue; sending stores no other one.
#[tokio::test]
async fn personal_mailbox_bcc_is_no_incoming_document() {
    let (_dir, db, store) = setup().await;
    let (id, nummer) = issued(&db, &store, None).await;
    assert!(crate::domain::clerk::get(&db, "rechnung", id).await.unwrap().is_none(), "no profile at issue: nobody named");
    let (mut cfg, stub) = mail::Config::stub("Anna Muster <anna@example.org>", true);
    cfg.konto = Some("anna".into());
    cfg.bcc = Some(mail::mailbox("rechnung@example.org").unwrap());
    cfg.bcc_archive = true;
    send(&db, &store, Ok(cfg), &actor(), id, &req(Kind::Rechnung)).await.unwrap();
    assert!(crate::domain::clerk::get(&db, "rechnung", id).await.unwrap().is_none(), "sending stores no clerk the PDF does not name");
    let msgs = stub.messages().await;
    let to: Vec<String> = msgs[0].0.to().iter().map(|a| a.to_string()).collect();
    assert!(to.contains(&"rechnung@example.org".to_string()), "{to:?}");
    // the BCC copy arrives in the invoice account and is fetched
    let account = crate::domain::mail_accounts::MailAccount {
        id: Some(1),
        kurzname: "rechnung".into(),
        absender_email: "rechnung@example.org".into(),
        imap_server: Some("imap.example.org".into()),
        zwecke: vec![crate::incomingmail::PURPOSE.into()],
        aktiv: true,
        ..Default::default()
    };
    let mut f = crate::projectmail::tests::Fake::new("/", &["INBOX"], &["MOVE"]);
    f.put("INBOX", &msgs[0].1);
    let r = crate::incomingmail::fetch_with(&db, &mut f, &account).await.unwrap();
    assert_eq!((r.erfasst, r.uebersprungen), (0, 1), "{r:?}");
    let n = db.scalar("SELECT COUNT(*) FROM elager_eingangsbeleg", &[]).await.unwrap().as_i64().unwrap();
    assert_eq!(n, 0);
    let why = db.scalar("SELECT Fehler FROM elager_eingang_mail", &[]).await.unwrap();
    assert!(format!("{why:?}").contains(&nummer), "{why:?}");
}

/// From a personal mailbox the archive copy to the company's address goes
/// out also without "BCC an mich"; from a company mailbox without the tick
/// nobody gets a BCC.
#[tokio::test]
async fn archive_bcc_also_without_the_tick() {
    let (_dir, db, store) = setup().await;
    let (id, _) = issued(&db, &store, None).await;
    let no_tick = SendRequest { bcc: Some(false), ..req(Kind::Rechnung) };
    let (mut cfg, stub) = mail::Config::stub("Anna Muster <anna@example.org>", true);
    cfg.bcc = Some(mail::mailbox("rechnung@example.org").unwrap());
    cfg.bcc_archive = true;
    let s = send(&db, &store, Ok(cfg), &actor(), id, &no_tick).await.unwrap();
    assert_eq!(s.bcc.as_deref(), Some("rechnung@example.org"));
    let to: Vec<String> = stub.messages().await[0].0.to().iter().map(|a| a.to_string()).collect();
    assert!(to.contains(&"rechnung@example.org".to_string()), "{to:?}");
    let (mut cfg, stub) = mail::Config::stub("Musterwerkstatt <rechnung@example.org>", true);
    cfg.bcc = Some(mail::mailbox("rechnung@example.org").unwrap());
    let again = SendRequest { erneut: true, ..no_tick };
    let s = send(&db, &store, Ok(cfg), &actor(), id, &again).await.unwrap();
    assert_eq!(s.bcc, None);
    let to: Vec<String> = stub.messages().await[0].0.to().iter().map(|a| a.to_string()).collect();
    assert_eq!(to, vec!["erika@example.com".to_string()]);
}

/// A clerk e-mail outside the rule (foreign domain, e.g. entered before the
/// rule) is no Reply-To: the mail goes without one and says so; an address of
/// the business is.
#[tokio::test]
async fn foreign_clerk_email_is_no_reply_to() {
    let (_dir, db, store) = setup().await;
    let (id, _) = issued(&db, &store, None).await;
    let clerk = crate::domain::clerk::Clerk { name: "Anna Muster".into(), email: Some("anna@fremd.example".into()), ..Default::default() };
    crate::domain::clerk::keep(&db, "rechnung", id, &clerk).await.unwrap();
    let (cfg, stub) = mail::Config::stub("Musterwerkstatt <rechnung@example.org>", true);
    let s = send(&db, &store, Ok(cfg), &actor(), id, &req(Kind::Rechnung)).await.unwrap();
    assert!(s.warnung.as_deref().is_some_and(|w| w.contains("Ohne Antwortadresse")), "{:?}", s.warnung);
    let raw = stub.messages().await[0].1.clone();
    assert!(!raw.contains("Reply-To"), "{raw}");

    let (id, _) = issued(&db, &store, None).await;
    let clerk = crate::domain::clerk::Clerk { name: "Anna Muster".into(), email: Some("anna@example.org".into()), ..Default::default() };
    crate::domain::clerk::keep(&db, "rechnung", id, &clerk).await.unwrap();
    let (cfg, stub) = mail::Config::stub("Musterwerkstatt <rechnung@example.org>", true);
    let s = send(&db, &store, Ok(cfg), &actor(), id, &req(Kind::Rechnung)).await.unwrap();
    assert_eq!(s.warnung, None);
    let raw = stub.messages().await[0].1.clone();
    assert!(raw.contains("Reply-To: \"Anna Muster\" <anna@example.org>"), "{raw}");
}
