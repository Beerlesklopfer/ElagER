// SPDX-FileCopyrightText: 2026 ElageR contributors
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

#[tokio::test]
async fn send_invoice_end_to_end() {
    let (_dir, db, store) = setup().await;
    let (id, nr) = issued(&db, &store, None).await;
    let st = mail::Status { configured: true, absender: Some("rechnung@example.org".into()), fehler: None, relay: false };

    // prefilled: the address's EMail, BCC the company's e-mail, rendered template
    let p = prepare(&db, st.clone(), id, Kind::Rechnung).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("erika@example.com", "adresse"));
    assert_eq!(p.bcc.as_deref(), Some("buero@example.org"));
    assert_eq!(p.betreff, format!("Rechnung {nr}"));
    assert!(p.text.contains(&nr) && p.text.contains("1.234,50 €") && p.text.contains("Musterwerkstatt Elektronik"), "{}", p.text);
    assert_eq!(p.anhang, format!("{nr}.pdf"));
    assert!(!p.schon_versendet && !p.erinnerung_moeglich);
    // the invoice e-mail of the address wins
    let row = |z: &str, e: &str| crate::domain::address_emails::AdrEmailInput { zweck: Some(z.into()), email: e.into(), ..Default::default() };
    crate::domain::address_emails::replace(&db, &actor(), 1, &[row("rechnung", "buchhaltung@example.com"), row("mahnung", "mahnung@example.com")]).await.unwrap();
    let p = prepare(&db, st.clone(), id, Kind::Rechnung).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("buchhaltung@example.com", "rechnung"));

    // company templates (v25 columns)
    db.execute_raw("UPDATE elager_firma SET Mail_Betreff_Rechnung = 'Ihre {art} {nummer} ({kundennummer})'").await.unwrap();
    let p = prepare(&db, st.clone(), id, Kind::Rechnung).await.unwrap();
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
        assert!(prepare(&db, st.clone(), draft, k).await.unwrap_err().to_string().contains("Entwurf"));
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
    let p = prepare(&db, st.clone(), od, Kind::Erinnerung).await.unwrap();
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("erika@example.com", "adresse"));
    assert_eq!(p.betreff, format!("Zahlungserinnerung zur Rechnung {nr}"));
    assert!(p.text.contains(&past.format("%d.%m.%Y").to_string()), "{}", p.text);
    send(&db, &store, Ok(cfg.clone()), &actor(), od, &req(Kind::Erinnerung)).await.unwrap();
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
    let p = prepare(&db, st.clone(), s.id, Kind::Rechnung).await.unwrap();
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
    let p = prepare(&db, mail::Status::default(), id, Kind::Rechnung).await.unwrap();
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
