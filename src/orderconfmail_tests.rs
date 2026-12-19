// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The AB fetch against the in-memory mailbox of the mail app (no mail
//! server): recognition, dry run, idempotence, unknown senders, mark read.

use super::*;
use crate::domain::orderconf::tests::seed;
use crate::domain::orderconf_parse::tests::{SICHTBOXEN, SICHTBOXEN_SUBJECT};
use crate::mailapp::store::fake::FakeStore;
use crate::mailapp::store::Special;

fn account(purposes: &[&str]) -> MailAccount {
    MailAccount {
        id: Some(1),
        kurzname: "rechnung".into(),
        absender_email: "buero@example.org".into(),
        imap_server: Some("imap.example.org".into()),
        zwecke: purposes.iter().map(|p| p.to_string()).collect(),
        aktiv: true,
        ..Default::default()
    }
}

/// A mail (CRLF) with a text body and optionally a PDF attachment.
fn mail(from: &str, mid: &str, subject: &str, body: &str, pdf: Option<&str>) -> String {
    let body = body.replace('\n', "\r\n");
    let head = format!("From: {from}\r\nTo: buero@example.org\r\nSubject: {subject}\r\nMessage-ID: {mid}\r\nDate: Fri, 18 Dec 2026 10:00:00 +0100\r\nMIME-Version: 1.0\r\n");
    match pdf {
        None => format!("{head}Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{body}\r\n"),
        Some(name) => format!(
            "{head}Content-Type: multipart/mixed; boundary=\"XX\"\r\n\r\n--XX\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n{body}\r\n\
             --XX\r\nContent-Type: application/pdf; name=\"{name}\"\r\nContent-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0xLjQgdGVzdA==\r\n--XX--\r\n"
        ),
    }
}

async fn setup() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    seed(&db, true).await;
    (dir, db)
}

fn mailbox() -> FakeStore {
    let mut s = FakeStore::new(&[("INBOX", Some(Special::Inbox)), ("ElageR/erfasst", None)]);
    s.put("INBOX", &[], &mail("Sichtboxen <noreply@sichtboxen.com>", "<ab-54321@sichtboxen.com>", SICHTBOXEN_SUBJECT, SICHTBOXEN, Some("auftragsbestatigung_54321.pdf")));
    // unknown sender, although it looks like an AB
    s.put("INBOX", &[], &mail("Fremd <info@unbekannt.org>", "<x1@unbekannt.org>", "Auftragsbestätigung 4711", "Auftragsnummer 4711", None));
    // the supplier, but a newsletter
    s.put("INBOX", &[], &mail("Sichtboxen <news@sichtboxen.com>", "<n1@sichtboxen.com>", "Neu im Shop", "Unsere Neuheiten im Dezember", None));
    // an invoice naming the order
    s.put("INBOX", &[], &mail("Sichtboxen <noreply@sichtboxen.com>", "<re1@sichtboxen.com>", "Rechnung zu Bestellung 54321", "Ihre Rechnung", Some("rechnung_54321.pdf")));
    s
}

/// Dry run first (nothing stored), then the fetch; the same Message-ID once only.
#[tokio::test]
async fn fetch_dry_run_then_once() {
    let (_dir, db) = setup().await;
    let a = account(&["rechnungsversand", "eingangsrechnungen"]);
    let mut s = mailbox();
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, true, false, &mut out).await.unwrap();
    assert_eq!(out.ordner, vec!["INBOX".to_string(), "ElageR/erfasst".to_string()], "the invoice account looks into erfasst too");
    assert_eq!(out.gefunden.len(), 1, "{out:#?}");
    let f = &out.gefunden[0];
    assert_eq!((f.id, f.adr_id, f.erkannt.as_str(), f.auftrag.as_deref(), f.positionen, f.unklar), (None, 20, "domain", Some("54321"), 3, 0));
    assert_eq!(f.quelle, "text");
    assert_eq!(f.anhaenge, vec!["auftragsbestatigung_54321.pdf".to_string()]);
    assert_eq!((out.unbekannt, out.keine_ab, out.erfasst), (1, 2, 0));
    assert!(crate::domain::orderconf::list(&db, None, None).await.unwrap().is_empty(), "dry run stores nothing");
    // read only: no flag, no move
    assert!(s.log.iter().all(|l| !l.starts_with("STORE") && !l.starts_with("MOVE") && !l.starts_with("COPY")), "{:?}", s.log);
    assert!(s.log.iter().all(|l| !l.starts_with("SELECT")), "EXAMINE only: {:?}", s.log);

    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, false, &mut out).await.unwrap();
    assert_eq!(out.erfasst, 1);
    let id = out.gefunden[0].id.expect("stored");
    let v = crate::domain::orderconf::get(&db, id).await.unwrap();
    assert_eq!((v.head.konto.as_deref(), v.head.ordner.as_deref(), v.positionen.len()), (Some("rechnung"), Some("INBOX"), 3));
    assert_eq!(v.head.anhaenge[0].name, "auftragsbestatigung_54321.pdf");

    // again, and the same mail copied into ElageR/erfasst by the invoice poll: not twice
    let raw = s.folders["INBOX"].messages[&1].1.clone();
    s.put("ElageR/erfasst", &[], &String::from_utf8(raw).unwrap());
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, false, &mut out).await.unwrap();
    assert_eq!((out.erfasst, out.schon_erfasst), (0, 1), "{out:#?}");
    assert_eq!(crate::domain::orderconf::list(&db, None, None).await.unwrap().len(), 1);
}

/// An account with the purpose Bestellungen is taken first; its own mails are no AB.
#[test]
fn accounts_and_own_mail() {
    let a = account(&["eingangsrechnungen"]);
    let mut b = account(&["bestellungen"]);
    b.id = Some(2);
    b.kurzname = "einkauf".into();
    let list = vec![a.clone(), b];
    assert_eq!(accounts_of(&list).iter().map(|x| x.kurzname.as_str()).collect::<Vec<_>>(), vec!["einkauf"]);
    assert_eq!(accounts_of(std::slice::from_ref(&a)).iter().map(|x| x.kurzname.as_str()).collect::<Vec<_>>(), vec!["rechnung"]);
    assert!(accounts_of(&[account(&["rechnungsversand"])]).is_empty());
}

/// After applying: \Seen on the mail, only where it still is.
#[tokio::test]
async fn mark_read_only_where_it_is() {
    let (_dir, db) = setup().await;
    let a = account(&["bestellungen"]);
    let mut s = mailbox();
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, false, &mut out).await.unwrap();
    assert_eq!(out.ordner, vec!["INBOX".to_string()], "no erfasst folder for an orders account");
    let id = out.gefunden[0].id.unwrap();
    let r = crate::domain::orderconf::mail_ref(&db, id).await.unwrap();
    assert_eq!((r.ordner.as_deref(), r.uid), (Some("INBOX"), Some(1)));
    // another UIDVALIDITY: the mailbox was rebuilt, nothing flagged
    let mut wrong = r.clone();
    wrong.uidvalidity = Some(1);
    assert!(!mark_read_with(&mut s, &wrong).await.unwrap());
    // another mail under that UID: nothing flagged
    let mut other = r.clone();
    other.message_id = Some("<x@y>".into());
    assert!(!mark_read_with(&mut s, &other).await.unwrap());
    assert!(mark_read_with(&mut s, &r).await.unwrap());
    assert!(s.folders["INBOX"].messages[&1].0.iter().any(|f| f == "\\Seen"));
    assert!(!s.folders["INBOX"].messages[&2].0.iter().any(|f| f == "\\Seen"));
}

/// Newest first; a later run only looks at new mails (last UID per folder),
/// `alle` at all of them again.
#[tokio::test]
async fn newest_first_and_only_new_mails() {
    let (_dir, db) = setup().await;
    let a = account(&["bestellungen"]);
    let mut s = mailbox();
    let newer = s.put("INBOX", &[], &mail("Sichtboxen <noreply@sichtboxen.com>", "<ab-54399@sichtboxen.com>", "Bestellung 54399 auf Sichtboxen", SICHTBOXEN, None));
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, false, &mut out).await.unwrap();
    assert_eq!(out.gefunden.len(), 2);
    assert_eq!(out.gefunden[0].auftrag.as_deref(), Some("54321"), "the body names 54321 either way");
    let ids: Vec<i64> = out.gefunden.iter().map(|f| f.id.unwrap()).collect();
    assert!(ids[0] < ids[1] && newer == 5, "the newest mail first: {ids:?}");
    let first = crate::domain::orderconf::mail_ref(&db, ids[0]).await.unwrap();
    assert_eq!(first.uid, Some(newer));
    // nothing new: no header, no body fetched
    s.log.clear();
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, false, &mut out).await.unwrap();
    assert_eq!((out.gesehen, out.erfasst), (0, 0), "{out:#?}");
    assert!(!s.log.iter().any(|l| l.starts_with("FETCH")), "{:?}", s.log);
    // a new mail: only that one
    s.put("INBOX", &[], &mail("Fremd <info@unbekannt.org>", "<x2@unbekannt.org>", "Hallo", "x", None));
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, false, &mut out).await.unwrap();
    assert_eq!((out.gesehen, out.unbekannt), (1, 1), "{out:#?}");
    // all again: known ones counted, nothing twice
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, true, &mut out).await.unwrap();
    assert_eq!((out.gesehen, out.schon_erfasst, out.erfasst), (6, 2, 0), "{out:#?}");
    // a dry run never moves the mark
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, true, true, &mut out).await.unwrap();
    assert_eq!(out.gesehen, 6);
}

/// A mail that cannot be stored is a note; the others are stored, and the
/// failed one is looked at again in the next run.
#[tokio::test]
async fn a_store_error_does_not_stop_the_run() {
    let (_dir, db) = setup().await;
    let a = account(&["bestellungen"]);
    let mut s = mailbox();
    s.put("INBOX", &[], &mail("Sichtboxen <noreply@sichtboxen.com>", "<ab-kaputt@sichtboxen.com>", "Auftragsbestätigung kaputt", SICHTBOXEN, None));
    db.execute_raw("CREATE TRIGGER test_no_kaputt BEFORE INSERT ON elager_auftragsbestaetigung WHEN NEW.Betreff LIKE '%kaputt%' BEGIN SELECT RAISE(ABORT, 'kaputt'); END").await.unwrap();
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, false, &mut out).await.unwrap();
    assert_eq!((out.erfasst, out.fehler), (1, 1), "{out:#?}");
    assert!(out.hinweise.iter().any(|h| h.contains("kaputt")), "{:?}", out.hinweise);
    db.execute_raw("DROP TRIGGER test_no_kaputt").await.unwrap();
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, false, &mut out).await.unwrap();
    assert_eq!((out.erfasst, out.fehler), (1, 0), "{out:#?}");
    assert_eq!(out.gefunden[0].betreff.as_deref(), Some("Auftragsbestätigung kaputt"));
}

/// Mails from an own address (any mail account, the company) are never an AB.
#[tokio::test]
async fn own_addresses() {
    let (_dir, db) = setup().await;
    db.execute_raw("INSERT INTO elager_firma (Gueltig_Ab, Name, Email) VALUES ('2026-01-01', 'Wir', 'Info@Sichtboxen.com')").await.unwrap();
    let a = account(&["bestellungen"]);
    let mut s = FakeStore::new(&[("INBOX", Some(Special::Inbox))]);
    s.put("INBOX", &[], &mail("Wir <info@sichtboxen.com>", "<own@x>", "Auftragsbestätigung 1", SICHTBOXEN, None));
    let mut out = Fetched::default();
    fetch_with(&db, &mut s, &a, false, false, &mut out).await.unwrap();
    assert_eq!((out.gesehen, out.erfasst, out.unbekannt), (1, 0, 0), "{out:#?}");
}
