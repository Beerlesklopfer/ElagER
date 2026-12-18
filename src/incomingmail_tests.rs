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
    assert_eq!(r, Fetched { mails: 1, erfasst: 2, verschoben: 1, fehler: 0, hinweis: None });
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
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_eingang_mail WHERE Status = 'fehler'").await, 1);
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
    f.put("INBOX", &mail("r4@schmidt", "Rechnung 2026-0815", &[("2026-0815.xml", "application/xml", UBL.as_bytes())]));
    let r = fetch_with(&db, &mut f, &account()).await.unwrap();
    assert_eq!((r.erfasst, r.verschoben, r.fehler), (1, 1, 0));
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
