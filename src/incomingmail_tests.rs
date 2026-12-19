// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The IMAP fetch of incoming invoices against the in-memory double of the
//! project mail folders (`projectmail::tests::Fake`); no mail server.

use super::*;
use crate::db::test_db;
use crate::domain::einvoice_read::tests::{zugferd_pdf, UBL};
use crate::projectmail::tests::Fake;
use base64::Engine;

fn account() -> MailAccount {
    MailAccount { id: Some(3), kurzname: "belege".into(), absender_email: "belege@example.org".into(), imap_server: Some("imap.example.org".into()), zwecke: vec![PURPOSE.into()], aktiv: true, ..Default::default() }
}

/// A mail with the attachments (name, content type, bytes).
fn mail(mid: &str, subject: &str, parts: &[(&str, &str, &[u8])]) -> String {
    let b64 = |b: &[u8]| {
        let s = base64::engine::general_purpose::STANDARD.encode(b);
        s.as_bytes().chunks(76).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("\r\n")
    };
    let mut m = format!(
        "From: Bauteile Versand <rechnung@lieferant.example>\r\nTo: belege@example.org\r\nSubject: {subject}\r\nDate: Fri, 18 Dec 2026 10:00:00 +0100\r\n\
         Message-ID: <{mid}>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"XX\"\r\n\r\n--XX\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nAnbei die Rechnung.\r\n"
    );
    for (name, typ, bytes) in parts {
        m.push_str(&format!("--XX\r\nContent-Type: {typ}; name=\"{name}\"\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n", b64(bytes)));
    }
    m.push_str("--XX--\r\n");
    m
}

async fn setup() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Firma, UsSTID) VALUES (60, 'Bauteile Versand', 'Bauteile Versand GmbH', 'DE123456789')").await.unwrap();
    (dir, db)
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

#[tokio::test]
async fn every_attachment_once_and_the_mail_moved() {
    let (_dir, db) = setup().await;
    let pdf = zugferd_pdf();
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    let two = f.put("INBOX", &mail("r1@lieferant", "Rechnung R-4711", &[("R-4711.pdf", "application/pdf", &pdf), ("R-4711.xml", "application/xml", UBL.as_bytes()), ("agb.txt", "text/plain", b"AGB")]));
    let plain = f.put("INBOX", &mail("n1@lieferant", "Newsletter", &[]));
    let only_text = f.put("INBOX", &mail("n2@lieferant", "Liste", &[("liste.txt", "text/plain", b"x")]));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!(r, Fetched { mails: 1, erfasst: 2, verschoben: 1, fehler: 0, zu_pruefen: 0, uebersprungen: 0, hinweis: None, ..Default::default() });
    assert_eq!(f.uids("INBOX"), vec![plain, only_text], "the others stay");
    assert_eq!(f.uids("ElageR/erfasst").len(), 1);
    assert!(f.log.contains(&"CREATE ElageR".to_string()) && f.log.contains(&format!("MOVE {two} ElageR/erfasst")));
    // the documents: neu, source imap, prefilled, nothing booked
    let docs = incoming::list(&db, &Default::default()).await.unwrap();
    assert_eq!(docs.len(), 2);
    for d in &docs {
        assert_eq!((d.status.as_str(), d.quelle.as_str(), d.message_id.as_deref(), d.mailkonto_id, d.postfach.as_deref()), ("neu", "imap", Some("r1@lieferant"), Some(3), Some("INBOX")));
    }
    let pdf_doc = docs.iter().find(|d| d.anhang_nr == Some(0)).unwrap();
    assert_eq!((pdf_doc.adr_id, pdf_doc.fremd_belegnr.as_deref(), pdf_doc.kreditor_nr), (Some(60), Some("R-4711"), Some(70000)));
    assert!(pdf_doc.bemerkung.as_deref().unwrap().contains("Rechnung R-4711"));
    assert_eq!(docs.iter().find(|d| d.anhang_nr == Some(1)).unwrap().format.as_deref(), Some(crate::domain::einvoice_read::FMT_UBL));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_buchung").await, 0);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail WHERE Status = 'ok' AND Ziel = 'ElageR/erfasst' AND Belege = 2").await, 1);
    // a second run: nothing new; the user puts the mail back: not captured again
    assert_eq!(fetch_with(&db, &mut f, &account()).await.unwrap(), Fetched::default());
    let raw = f.boxes["ElageR/erfasst"][0].1.clone();
    f.boxes.get_mut("INBOX").unwrap().push((900, raw, false));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.mails, r.erfasst, r.verschoben), (1, 0, 0));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingangsbeleg").await, 2);
}

#[tokio::test]
async fn without_uidplus_never_expunge_and_copy_only_once() {
    let (_dir, db) = setup().await;
    let mut f = Fake::new(".", &["INBOX", "INBOX.Sent"], &[]);
    let uid = f.put("INBOX", &mail("r2@lieferant", "Rechnung", &[("r.xml", "text/xml", UBL.as_bytes())]));
    // STORE fails once: the copy is there, recorded as kopiert
    f.fail_store = 1;
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.verschoben, r.fehler), (1, 0, 1));
    assert!(f.log.contains(&"CREATE INBOX.ElageR".to_string()));
    assert_eq!(f.uids("INBOX.ElageR.erfasst").len(), 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail WHERE Status = 'kopiert'").await, 1);
    // the next run: no second copy, no second document; only \Deleted, never EXPUNGE
    f.log.clear();
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.verschoben, r.fehler), (0, 1, 0));
    assert!(!f.log.iter().any(|l| l.starts_with("COPY")), "{:?}", f.log);
    assert!(!f.log.iter().any(|l| l.contains("EXPUNGE")), "{:?}", f.log);
    assert!(f.log.contains(&format!("STORE {uid} +\\Deleted")));
    assert_eq!(f.uids("INBOX.ElageR.erfasst").len(), 1);
    assert!(f.uids("INBOX").is_empty(), "flagged \\Deleted");
    assert_eq!(f.boxes["INBOX"].len(), 1, "still there for the mail program");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingangsbeleg").await, 1);
}

#[tokio::test]
async fn captured_but_not_moved_is_not_captured_twice() {
    let (_dir, db) = setup().await;
    let mut f = Fake::new("/", &["INBOX"], &["UIDPLUS"]);
    f.fail_create = vec!["ElageR".into()];
    let uid = f.put("INBOX", &mail("r3@lieferant", "Rechnung", &[("r.pdf", "application/pdf", &zugferd_pdf())]));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.verschoben, r.fehler), (1, 0, 1));
    assert_eq!(f.uids("INBOX"), vec![uid]);
    // documents exist: the move is tried again next run (not a failed mail)
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail WHERE Status = 'offen' AND Fehler IS NOT NULL").await, 1);
    f.fail_create.clear();
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.verschoben, r.fehler), (0, 1, 0));
    assert!(f.log.contains(&format!("UID EXPUNGE {uid}")), "with UIDPLUS only that UID");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingangsbeleg").await, 1);
    // a mail without Message-ID gets one from its content (same mail = same ID)
    let raw = mail("x", "Ohne ID", &[("o.xml", "application/xml", UBL.as_bytes())]).replace("Message-ID: <x>\r\n", "");
    f.put("INBOX", &raw);
    f.put("INBOX", &raw);
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.mails, r.erfasst), (2, 1));
    let mid = db.scalar("SELECT Message_ID FROM elager_eingangsbeleg WHERE Belegnr LIKE '%-0002'", &[]).await.unwrap().to_text().unwrap();
    assert!(mid.starts_with("sha256:") && mid.ends_with("@elager"), "{mid}");
}

#[tokio::test]
async fn order_of_a_project_with_mail_goes_into_its_folder() {
    let (_dir, db) = setup().await;
    let a = Actor::new("t");
    let pid = crate::domain::projects::create(&db, &a, crate::data! {"bezeichnung" => "Gitarrenverstärker"}).await.unwrap();
    pm::set_active(&db, &a, pid, true).await.unwrap();
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Firma) VALUES (61, 'Leiterplatten Schmidt', 'Leiterplatten Schmidt')").await.unwrap();
    db.execute_raw(&format!("INSERT INTO bestellen (ID, Projekt_ID, Bezeichnung, Menge) VALUES (900, {pid}, 'Platine', 1)")).await.unwrap();
    db.execute_raw("INSERT INTO elager_bestellung (Nummer, Status, Datum, Adr_ID) VALUES ('BE2026-0003', 'Entwurf', '2025-03-01', 61)").await.unwrap();
    let bid = count(&db, "SELECT ID FROM elager_bestellung").await;
    db.execute_raw(&format!("INSERT INTO elager_bestellungpos (Bestellung_ID, Nr, Bestellen_ID, Bezeichnung, Menge) VALUES ({bid}, 1, 900, 'Platine', 1)")).await.unwrap();
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    // the project folder is made by the reply poll on the same account
    crate::projectmail::sync_with(&db, &mut f, "belege", pid).await.unwrap();
    f.log.clear();
    f.put("INBOX", &mail("r4@schmidt", "Rechnung 2026-0815", &[("2026-0815.xml", "application/xml", UBL.as_bytes())]));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.verschoben, r.fehler), (1, 1, 0));
    assert!(!f.log.iter().any(|l| l.starts_with("CREATE")), "{:?}", f.log);
    let folder = "Projekte/Gitarrenverst&AOQ-rker";
    assert_eq!(f.uids(folder).len(), 1, "{:?}", f.boxes.keys().collect::<Vec<_>>());
    assert!(!f.boxes.contains_key("ElageR/erfasst"));
    let d = &incoming::list(&db, &Default::default()).await.unwrap()[0];
    assert_eq!((d.bestellung_id, d.projekt_id), (Some(bid), Some(pid)));
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM elager_eingang_mail WHERE Projekt_ID = {pid} AND Status = 'ok'")).await, 1);
}

#[test]
fn the_account_needs_the_purpose_and_imap() {
    let mut other = account();
    other.zwecke = vec!["projekte".into()];
    other.standard = true;
    assert!(account_of(&[other.clone()]).is_none(), "no fallback");
    let mut off = account();
    off.aktiv = false;
    assert!(account_of(&[off]).is_none());
    let mut no_imap = account();
    no_imap.imap_server = None;
    assert!(account_of(&[no_imap]).is_none());
    assert_eq!(account_of(&[other, account()]).map(|a| a.kurzname.as_str()), Some("belege"));
}

/// Project with mail switch on, the order BE2026-0003 of one of its lines.
async fn project_order(db: &Db) -> i64 {
    let a = Actor::new("t");
    let pid = crate::domain::projects::create(db, &a, crate::data! {"bezeichnung" => "Gitarrenverstärker"}).await.unwrap();
    pm::set_active(db, &a, pid, true).await.unwrap();
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Firma) VALUES (61, 'Leiterplatten Schmidt', 'Leiterplatten Schmidt')").await.unwrap();
    db.execute_raw(&format!("INSERT INTO bestellen (ID, Projekt_ID, Bezeichnung, Menge) VALUES (900, {pid}, 'Platine', 1)")).await.unwrap();
    db.execute_raw("INSERT INTO elager_bestellung (Nummer, Status, Datum, Adr_ID) VALUES ('BE2026-0003', 'Entwurf', '2025-03-01', 61)").await.unwrap();
    let bid = count(db, "SELECT ID FROM elager_bestellung").await;
    db.execute_raw(&format!("INSERT INTO elager_bestellungpos (Bestellung_ID, Nr, Bestellen_ID, Bezeichnung, Menge) VALUES ({bid}, 1, 900, 'Platine', 1)")).await.unwrap();
    pid
}

#[tokio::test]
async fn project_folder_of_another_account_is_not_touched() {
    let (_dir, db) = setup().await;
    let pid = project_order(&db).await;
    // the project's folder lives on the account "projekte" (another server)
    let mut other = Fake::new("/", &["INBOX"], &["MOVE"]);
    crate::projectmail::sync_with(&db, &mut other, "projekte", pid).await.unwrap();
    let before = pm::state_of(&db, pid).await.unwrap();
    assert_eq!(before.konto.as_deref(), Some("projekte"));
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    f.put("INBOX", &mail("r5@schmidt", "Rechnung 2026-0815", &[("2026-0815.xml", "application/xml", UBL.as_bytes())]));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.verschoben, r.fehler), (1, 1, 0));
    assert_eq!(f.uids("ElageR/erfasst").len(), 1, "not into a folder of another account");
    assert!(!f.log.iter().any(|l| l.starts_with("CREATE Projekte")), "{:?}", f.log);
    // the project's state is left as it was (no folder step from here)
    let after = pm::state_of(&db, pid).await.unwrap();
    assert_eq!((after.konto, after.postfach, after.status), (before.konto, before.postfach, before.status));
    // switch on, but no folder yet: also ElageR/erfasst, nothing made
    let (_dir2, db2) = setup().await;
    project_order(&db2).await;
    let mut g = Fake::new("/", &["INBOX"], &["MOVE"]);
    g.put("INBOX", &mail("r6@schmidt", "Rechnung 2026-0815", &[("2026-0815.xml", "application/xml", UBL.as_bytes())]));
    let r = fetch_with(&db2, &mut g, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.verschoben), (1, 1));
    assert_eq!(g.uids("ElageR/erfasst").len(), 1);
    assert!(!g.boxes.keys().any(|k| k.starts_with("Projekte")), "{:?}", g.boxes.keys().collect::<Vec<_>>());
}

#[tokio::test]
async fn a_mail_without_a_usable_attachment_is_a_failure_left_in_the_inbox() {
    let (_dir, db) = setup().await;
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    let uid = f.put("INBOX", &mail("leer@lieferant", "Rechnung", &[("r.pdf", "application/pdf", b"")]));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.mails, r.erfasst, r.verschoben, r.zu_pruefen), (1, 0, 0, 1));
    assert_eq!(f.uids("INBOX"), vec![uid], "not moved");
    assert!(!f.log.iter().any(|l| l.starts_with("MOVE") || l.starts_with("CREATE")), "{:?}", f.log);
    let p = problems(&db).await.unwrap();
    assert_eq!((p.len(), p[0].status.as_str()), (1, "fehler"));
    assert!(p[0].fehler.as_deref().unwrap().contains("leer"), "{:?}", p[0].fehler);
    // not tried again on its own: no endless error
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.fehler, r.zu_pruefen), (0, 0, 1));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail").await, 1);
    // the user asks for a retry: the row goes, the next run looks again
    let a = Actor::new("t");
    retry(&db, &a, p[0].id).await.unwrap();
    assert!(retry(&db, &a, p[0].id).await.is_err());
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!(r.zu_pruefen, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingangsbeleg").await, 0);
}

#[tokio::test]
async fn a_file_that_cannot_be_read_still_becomes_a_document() {
    let (_dir, db) = setup().await;
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    f.put("INBOX", &mail("kaputt@lieferant", "Rechnung", &[("r.pdf", "application/pdf", b"%PDF-1.7 kaputt"), ("r.xml", "application/xml", b"<?xml version=\"1.0\"?><!DOCTYPE x [<!ENTITY e SYSTEM \"file:///etc/passwd\">]><x>&e;</x>")]));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.verschoben, r.fehler), (2, 1, 0));
    for d in incoming::list(&db, &Default::default()).await.unwrap() {
        assert_eq!((d.status.as_str(), d.adr_id, d.brutto), ("neu", None, None));
    }
}

#[tokio::test]
async fn same_message_id_with_other_content_is_captured_again_with_a_note() {
    let (_dir, db) = setup().await;
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    f.put("INBOX", &mail("gleich@lieferant", "Rechnung", &[("r.xml", "application/xml", UBL.as_bytes())]));
    assert_eq!(fetch_with(&db, &mut f, &account()).await.unwrap().erfasst, 1);
    // a sender reuses the Message-ID for another invoice
    let other = UBL.replace("2026-0815", "2026-0816");
    assert_ne!(other, UBL);
    f.put("INBOX", &mail("gleich@lieferant", "Rechnung", &[("r.xml", "application/xml", other.as_bytes())]));
    // and the first one again (same content): not again
    let raw = f.boxes["ElageR/erfasst"][0].1.clone();
    f.boxes.get_mut("INBOX").unwrap().push((990, raw, false));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.mails, r.erfasst), (2, 1));
    let docs = incoming::list(&db, &Default::default()).await.unwrap();
    assert_eq!(docs.len(), 2);
    assert!(docs[0].bemerkung.as_deref().unwrap().contains("Gleiche Message-ID"), "{:?}", docs[0].bemerkung);
    assert!(!docs[1].bemerkung.as_deref().unwrap_or("").contains("Gleiche Message-ID"));
    assert_eq!(count(&db, "SELECT COUNT(DISTINCT Mail_Key) FROM elager_eingang_mail").await, 1);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail").await, 2);
}

/// J3 and review #191: an attachment that is an own issued PDF (same
/// SHA-256 as an own invoice, e.g. its BCC copy) and an invoice whose seller
/// is the own company (own VAT id or own IBAN) give no incoming document; the
/// mail is logged as `uebersprungen` with the reason and stays in the inbox.
/// The sender alone decides nothing: a supplier invoice forwarded from an own
/// address is captured. A skipped mail can be retried.
#[tokio::test]
async fn own_documents_are_skipped_not_own_senders() {
    let (_dir, db) = setup().await;
    // the own company: VAT id DE987654321 (the seller of the UBL fixture), bank DE89… (the IBAN of the ZUGFeRD fixture)
    db.execute_raw(
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Land, UStIdNr, Kleinunternehmer) VALUES ('2020-01-01', 'Musterwerkstatt', 'DE', 'de 987.654-321', 1)",
    )
    .await
    .unwrap();
    // an own invoice with its PDF
    let own_pdf = b"%PDF-1.4\n% eigene Rechnung RE2026-0002\n%%EOF\n".to_vec();
    db.execute_raw(&format!("INSERT INTO elager_rechnung (Nummer, Art, Status, Sha256) VALUES ('RE2026-0002', 'Rechnung', 'Entwurf', '{}')", incoming::sha256(&own_pdf)))
        .await
        .unwrap();
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    let from_own = |m: String| m.replace("From: Bauteile Versand <rechnung@lieferant.example>", "From: Musterwerkstatt <Belege@Example.org>");
    // the BCC copy of the own invoice, sent from the own account
    let bcc = f.put("INBOX", &from_own(mail("re2026-0002@example.org", "Rechnung RE2026-0002", &[("RE2026-0002.pdf", "application/pdf", &own_pdf)])));
    // an invoice of the own company sent from elsewhere (seller VAT id = own)
    let ustid = f.put("INBOX", &mail("eigen@weiter.example", "Weitergeleitet", &[("r.xml", "application/xml", UBL.as_bytes())]));
    // a supplier's invoice forwarded from the own address: captured
    f.put("INBOX", &from_own(mail("fw-r9@example.org", "WG: Rechnung R-4711", &[("R-4711.pdf", "application/pdf", &zugferd_pdf())])));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.mails, r.erfasst, r.verschoben, r.uebersprungen), (3, 1, 1, 2), "{r:?}");
    assert_eq!(f.uids("INBOX"), vec![bcc, ustid], "skipped mails stay");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingangsbeleg").await, 1);
    let p = problems(&db).await.unwrap();
    let skipped: Vec<_> = p.iter().filter(|m| m.status == SKIPPED).collect();
    assert_eq!(skipped.len(), 2, "{p:?}");
    assert!(skipped.iter().any(|m| m.fehler.as_deref().unwrap().contains("gleiche Datei wie eigene(s) Rechnung RE2026-0002")), "{skipped:?}");
    assert!(skipped.iter().any(|m| m.fehler.as_deref().unwrap().contains("USt-IdNr. DE987654321")), "{skipped:?}");
    // the next run: logged once, still no document
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.uebersprungen), (0, 2));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail WHERE Status = 'uebersprungen'").await, 2);
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingangsbeleg").await, 1);

    // a skipped mail can be retried: the row goes, the next run looks again
    let a = Actor::new("tester");
    let id = skipped.iter().find(|m| m.fehler.as_deref().unwrap().contains("RE2026-0002")).unwrap().id;
    retry(&db, &a, id).await.unwrap();
    assert!(retry(&db, &a, id).await.is_err());
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail WHERE Status = 'uebersprungen'").await, 1);
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.uebersprungen), (0, 2));
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail WHERE Status = 'uebersprungen'").await, 2);

    // the own IBAN: an own bank account makes the ZUGFeRD fixture an own invoice
    db.execute_raw("INSERT INTO elager_bankkonto (Bezeichnung, IBAN, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES ('Geschäft', 'DE89-3704-0044-0532-0130-00', 1, 1, 1, 1)")
        .await
        .unwrap();
    f.put("INBOX", &mail("iban@lieferant", "Rechnung", &[("x.pdf", "application/pdf", &zugferd_pdf())]));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.uebersprungen), (0, 3));
    assert!(problems(&db).await.unwrap().iter().any(|m| m.fehler.as_deref().unwrap_or("").contains("IBAN …3000")));
}

#[test]
fn ids_are_compared_without_separators() {
    assert_eq!(norm_id(" de 987.654-321 "), "DE987654321");
    assert_eq!(norm_id("DE89 3704-0044.0532 0130 00"), "DE89370400440532013000");
}

/// An order confirmation of a supplier (with its PDF) is no incoming
/// document: left in the inbox for the AB fetch, never moved, not looked at again.
#[tokio::test]
async fn order_confirmation_is_left_to_the_ab_fetch() {
    let (_dir, db) = setup().await;
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, EMail, Lieferant) VALUES (61, 'Teileshop', 'verkauf@teileshop.example', 1)").await.unwrap();
    let pdf = zugferd_pdf();
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    let ab = mail("ab1@teileshop", "Auftragsbestätigung 4711", &[("auftragsbestaetigung_4711.pdf", "application/pdf", &pdf)]).replace("From: Bauteile Versand <rechnung@lieferant.example>", "From: Teileshop <noreply@teileshop.example>");
    let ab = f.put("INBOX", &ab);
    // an invoice of the same supplier is still captured
    let inv = mail("re1@teileshop", "Rechnung 4711 zur Bestellung", &[("R-4711.pdf", "application/pdf", &pdf)]).replace("From: Bauteile Versand <rechnung@lieferant.example>", "From: Teileshop <noreply@teileshop.example>");
    f.put("INBOX", &inv);
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.auftragsbestaetigungen, r.erfasst, r.verschoben), (1, 1, 1), "{r:?}");
    assert_eq!(f.uids("INBOX"), vec![ab], "the AB stays in the inbox");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail WHERE Status = 'ab'").await, 1);
    let p = problems(&db).await.unwrap();
    assert!(!p.iter().any(|m| m.status == ORDER_CONF), "an AB is no problem: {p:?}");
    // the next run: nothing new
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.auftragsbestaetigungen, r.erfasst, r.verschoben), (0, 0, 0), "{r:?}");
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingangsbeleg").await, 1);
}

/// Case EB2026-0001 (Nutzer 18.12.2026): the BCC copy of an own invoice in the
/// inbox of the invoice account. A mail from the exact address of an own mail
/// account that is not addressed to the invoice account is a copy of an own
/// outgoing mail: skipped with the reason, whatever its PDF is. A mail an own
/// address sends straight to the invoice account (a scan of the office
/// scanner, a forwarded supplier invoice) and a sender of the same domain
/// that is no own account are captured. A small business's own invoice is
/// recognised by its tax number.
#[tokio::test]
async fn own_outgoing_copies_are_skipped_scans_are_not() {
    let (_dir, db) = setup().await;
    db.execute_raw("INSERT INTO elager_firma (Gueltig_Ab, Name, Land, Steuernummer, Kleinunternehmer) VALUES ('2020-01-01', 'Musterwerkstatt', 'DE', '123/456/78901', 1)").await.unwrap();
    db.execute_raw("INSERT INTO elager_mailkonto (Kurzname, Absender_Email, Zwecke) VALUES ('verkauf', 'Verkauf@Example.org', 'rechnungen')").await.unwrap();
    // PDFs without text or XML, like a scan or a regenerated own invoice
    let pdf = |n: &str| format!("%PDF-1.4\n% Bild {n}\n%%EOF\n").into_bytes();
    let from = |m: String, f: &str, to: &str| m.replace("From: Bauteile Versand <rechnung@lieferant.example>", &format!("From: {f}")).replace("To: belege@example.org", &format!("To: {to}"));
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    // the BCC copy of an own invoice sent from the invoice account itself (RE2026-0002)
    let bcc = f.put("INBOX", &from(mail("re2026-0002@example.org", "Rechnung RE2026-0002", &[("RE2026-0002.pdf", "application/pdf", &pdf("1"))]), "\"Musterwerkstatt\" <Belege@Example.org>", "Kunde <kunde@kunde.example>"));
    // another own account (a personal mailbox) forwards a supplier invoice with the invoice account in Bcc
    f.put("INBOX", &from(mail("fw-1@example.org", "WG: Rechnung", &[("fw.pdf", "application/pdf", &pdf("2"))]), "Verkauf <verkauf@example.org>", "kollege@example.org"));
    // a scan sent by the scanner as the sales account, to the invoice account
    f.put("INBOX", &from(mail("scan-1@example.org", "Scan", &[("scan.pdf", "application/pdf", &pdf("3"))]), "Verkauf <verkauf@example.org>", "belege@example.org"));
    // a scan from the scanner's own address of the same domain (no own account)
    f.put("INBOX", &from(mail("scan-2@example.org", "Scan", &[("scan2.pdf", "application/pdf", &pdf("4"))]), "scanner@example.org", "kunde@kunde.example"));
    // the invoice account's address only in the quoted display name of a portal
    f.put("INBOX", &from(mail("portal-1@example.org", "Rechnung", &[("portal.pdf", "application/pdf", &pdf("5"))]), "\"belege@example.org via Portal\" <noreply@portal.example>", "kunde@kunde.example"));
    // an own invoice (seller tax number = own) sent from elsewhere
    let ubl = UBL.replace("<cbc:CompanyID>DE987654321</cbc:CompanyID><cac:TaxScheme><cbc:ID>VAT</cbc:ID>", "<cbc:CompanyID>12345678901</cbc:CompanyID><cac:TaxScheme><cbc:ID>FC</cbc:ID>");
    let taxno = f.put("INBOX", &mail("eigen-fc@weiter.example", "Weitergeleitet", &[("r.xml", "application/xml", ubl.as_bytes())]));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.mails, r.erfasst, r.uebersprungen), (6, 4, 2), "{r:?}");
    assert_eq!(f.uids("INBOX"), vec![bcc, taxno], "skipped mails stay");
    let p = problems(&db).await.unwrap();
    let why = |p: &[MailProblem], needle: &str| p.iter().find(|m| m.status == SKIPPED && m.fehler.as_deref().unwrap_or("").contains(needle)).map(|m| m.id);
    let copy = why(&p, "Rechnungs-Postfach selbst (belege@example.org) an kunde@kunde.example").unwrap_or_else(|| panic!("{p:?}"));
    assert!(why(&p, "eigene Steuernummer").is_some(), "{p:?}");
    let docs = incoming::list(&db, &Default::default()).await.unwrap();
    let names: Vec<_> = docs.iter().filter_map(|d| d.datei_name.clone()).collect();
    for n in ["fw.pdf", "scan.pdf", "scan2.pdf", "portal.pdf"] {
        assert!(names.contains(&n.to_string()), "{n}: {names:?}");
    }

    // the user asks for a retry of the skipped copy: the next run captures it
    let a = Actor::new("tester");
    retry(&db, &a, copy).await.unwrap();
    assert!(retry(&db, &a, copy).await.is_err(), "marked once");
    assert!(problems(&db).await.unwrap().iter().any(|m| m.id == copy && m.status == RETRY));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.uebersprungen), (1, 1), "{r:?}");
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM elager_eingang_mail WHERE Status = '{RETRY}'")).await, 0, "the mark gave way");
    assert!(incoming::list(&db, &Default::default()).await.unwrap().iter().any(|d| d.datei_name.as_deref() == Some("RE2026-0002.pdf")));
}

#[test]
fn addresses_of_headers() {
    assert_eq!(addresses_of("\"Bernau, J.\" <A@B.example>, c@d.example"), vec!["a@b.example", "c@d.example"]);
    assert_eq!(addresses_of("x@y.example"), vec!["x@y.example"]);
    assert!(addresses_of("Unbekannt").is_empty());
    // quoted display names and comments are not addresses
    assert_eq!(addresses_of("\"rechnung@forgeiec.io via Portal\" <noreply@portal.example>"), vec!["noreply@portal.example"]);
    assert_eq!(addresses_of("\"a@b.example, c@d.example\" <e@f.example>, g@h.example (x@y.example)"), vec!["e@f.example", "g@h.example"]);
    assert_eq!(addresses_of("\"Mustermann, Max\" <MAX@Example.org>; Verkauf <v@example.org>"), vec!["max@example.org", "v@example.org"]);
    assert_eq!(norm_tax_no("123/456/78901").as_deref(), Some("12345678901"));
    assert_eq!(norm_tax_no("12/3"), None);
}
