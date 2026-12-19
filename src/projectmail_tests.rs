// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Project mail folders against an in-memory IMAP double ([`Fake`]); no
//! real mail server is contacted (the "server down" test uses a closed
//! local port).

use super::*;
use crate::domain::{projectmail as pm, Actor};
use std::collections::BTreeMap;

/// An IMAP server in memory: folders with their mails, capabilities, and
/// the commands it saw.
#[derive(Default)]
pub(crate) struct Fake {
    pub(crate) delimiter: Option<String>,
    pub(crate) boxes: BTreeMap<String, Vec<(u32, Vec<u8>, bool)>>,
    pub(crate) caps: Vec<&'static str>,
    pub(crate) selected: Option<String>,
    pub(crate) next_uid: u32,
    pub(crate) log: Vec<String>,
    /// STORE fails this many times
    pub(crate) fail_store: usize,
    /// CREATE of these folders fails
    pub(crate) fail_create: Vec<String>,
}

impl Fake {
    pub(crate) fn new(delimiter: &str, folders: &[&str], caps: &[&'static str]) -> Fake {
        let mut f = Fake { delimiter: Some(delimiter.into()), caps: caps.to_vec(), next_uid: 100, ..Default::default() };
        for n in folders {
            f.boxes.insert(n.to_string(), Vec::new());
        }
        f
    }

    pub(crate) fn put(&mut self, folder: &str, raw: &str) -> u32 {
        self.next_uid += 1;
        let uid = self.next_uid;
        self.boxes.get_mut(folder).unwrap().push((uid, raw.as_bytes().to_vec(), false));
        uid
    }

    pub(crate) fn uids(&self, folder: &str) -> Vec<u32> {
        self.boxes[folder].iter().filter(|m| !m.2).map(|m| m.0).collect()
    }

    fn cur(&mut self) -> &mut Vec<(u32, Vec<u8>, bool)> {
        let s = self.selected.clone().expect("selected");
        self.boxes.get_mut(&s).unwrap()
    }

    fn take(&mut self, uid: u32) -> Result<Vec<u8>> {
        self.cur().iter().find(|m| m.0 == uid).map(|m| m.1.clone()).ok_or_else(|| anyhow!("NO no such uid"))
    }

    fn deliver(&mut self, to: &str, raw: Vec<u8>) -> Result<()> {
        self.next_uid += 1;
        let uid = self.next_uid;
        self.boxes.get_mut(to).ok_or_else(|| anyhow!("NO [TRYCREATE] {to}"))?.push((uid, raw, false));
        Ok(())
    }
}

impl Store for Fake {
    async fn folders(&mut self) -> Result<Vec<Folder>> {
        self.log.push("LIST".into());
        Ok(self.boxes.keys().map(|n| Folder { name: n.clone(), delimiter: self.delimiter.clone() }).collect())
    }
    async fn create(&mut self, name: &str) -> Result<()> {
        self.log.push(format!("CREATE {name}"));
        if self.fail_create.iter().any(|f| f == name) {
            bail!("NO [CANNOT] {name}");
        }
        if self.boxes.contains_key(name) {
            bail!("NO exists");
        }
        self.boxes.insert(name.into(), Vec::new());
        Ok(())
    }
    async fn subscribe(&mut self, name: &str) -> Result<()> {
        self.log.push(format!("SUBSCRIBE {name}"));
        Ok(())
    }
    async fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        self.log.push(format!("RENAME {from} {to}"));
        let v = self.boxes.remove(from).ok_or_else(|| anyhow!("NO missing"))?;
        self.boxes.insert(to.into(), v);
        Ok(())
    }
    async fn append(&mut self, folder: &str, message: &[u8]) -> Result<()> {
        self.log.push(format!("APPEND {folder}"));
        self.deliver(folder, message.to_vec())
    }
    async fn select(&mut self, folder: &str, write: bool) -> Result<()> {
        self.log.push(format!("{} {folder}", if write { "SELECT" } else { "EXAMINE" }));
        if !self.boxes.contains_key(folder) {
            bail!("NO no such folder");
        }
        self.selected = Some(folder.into());
        Ok(())
    }
    async fn search(&mut self, query: &str) -> Result<Vec<u32>> {
        self.log.push(format!("SEARCH {query}"));
        Ok(self.cur().iter().filter(|m| !m.2).map(|m| m.0).collect())
    }
    async fn headers(&mut self, uids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>> {
        let mut out = Vec::new();
        for u in uids {
            let raw = self.take(*u)?;
            let end = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4).unwrap_or(raw.len());
            out.push((*u, raw[..end].to_vec()));
        }
        Ok(out)
    }
    async fn summaries(&mut self, uids: &[u32]) -> Result<Vec<Summary>> {
        let mut out = Vec::new();
        for (uid, header) in self.headers(uids).await? {
            let raw = self.take(uid)?;
            let m = mail_parser::MessageParser::default().parse(&raw).unwrap();
            let attachments = m.attachments().enumerate().map(|(i, p)| attachment_label(p, i as u32)).collect();
            out.push(Summary { uid, header, size: raw.len() as u32, attachments });
        }
        Ok(out)
    }
    async fn message(&mut self, uid: u32) -> Result<Option<Vec<u8>>> {
        Ok(self.take(uid).ok())
    }
    async fn capable(&mut self, capability: &str) -> Result<bool> {
        Ok(self.caps.iter().any(|c| c.eq_ignore_ascii_case(capability)))
    }
    async fn uid_move(&mut self, uid: u32, to: &str) -> Result<()> {
        self.log.push(format!("MOVE {uid} {to}"));
        let raw = self.take(uid)?;
        self.cur().retain(|m| m.0 != uid);
        self.deliver(to, raw)
    }
    async fn uid_copy(&mut self, uid: u32, to: &str) -> Result<()> {
        self.log.push(format!("COPY {uid} {to}"));
        let raw = self.take(uid)?;
        self.deliver(to, raw)
    }
    async fn uid_mark_deleted(&mut self, uid: u32) -> Result<()> {
        self.log.push(format!("STORE {uid} +\\Deleted"));
        if self.fail_store > 0 {
            self.fail_store -= 1;
            bail!("NO STORE failed");
        }
        for m in self.cur().iter_mut().filter(|m| m.0 == uid) {
            m.2 = true;
        }
        Ok(())
    }
    async fn uid_expunge(&mut self, uid: u32) -> Result<()> {
        self.log.push(format!("UID EXPUNGE {uid}"));
        self.cur().retain(|m| !(m.0 == uid && m.2));
        Ok(())
    }
    async fn logout(&mut self) {
        self.log.push("LOGOUT".into());
    }
}

fn mail(mid: &str, refs: &str, subject: &str) -> String {
    format!("From: Kunde <kunde@example.org>\r\nTo: ich@example.org\r\nSubject: {subject}\r\nDate: Fri, 18 Dec 2026 10:00:00 +0100\r\nMessage-ID: <{mid}>\r\n{refs}\r\nHallo\r\n")
}

#[tokio::test]
async fn folder_create_is_idempotent() {
    let mut f = Fake::new("/", &["INBOX", "Sent"], &[]);
    let e = ensure(&mut f, "Netzteil 5V", 1, None, &[]).await.unwrap();
    assert_eq!(e, Ensured { display: "Projekte/Netzteil 5V".into(), raw: "Projekte/Netzteil 5V".into(), action: Action::Created });
    assert_eq!(f.log, ["LIST", "CREATE Projekte", "SUBSCRIBE Projekte", "CREATE Projekte/Netzteil 5V", "SUBSCRIBE Projekte/Netzteil 5V"]);
    f.log.clear();
    let e = ensure(&mut f, "Netzteil 5V", 1, Some("Projekte/Netzteil 5V"), &[]).await.unwrap();
    assert_eq!(e.action, Action::Exists);
    assert_eq!(f.log, ["LIST"], "nothing created twice");
    // a second project: the root is there already
    f.log.clear();
    ensure(&mut f, "Lüfter", 2, None, &[]).await.unwrap();
    assert_eq!(f.log, ["LIST", "CREATE Projekte/L&APw-fter", "SUBSCRIBE Projekte/L&APw-fter"]);
}

#[tokio::test]
async fn folder_rename_and_umlauts() {
    let mut f = Fake::new(".", &["INBOX", "INBOX.Sent", "INBOX.Projekte", "INBOX.Projekte.Alt"], &[]);
    assert_eq!(layout(&f.folders().await.unwrap()), Layout { delimiter: Some(".".into()), prefix: "INBOX.".into() });
    f.log.clear();
    let e = ensure(&mut f, "Größe/Maß v1.2", 5, Some("INBOX.Projekte.Alt"), &[]).await.unwrap();
    assert_eq!(e.display, "Projekte.Größe-Maß v1-2", "delimiter and slash replaced");
    assert_eq!(e.raw, "INBOX.Projekte.Gr&APYA3w-e-Ma&AN8- v1-2");
    assert_eq!(e.action, Action::Renamed { from: "INBOX.Projekte.Alt".into() });
    assert_eq!(f.log, ["LIST", "RENAME INBOX.Projekte.Alt INBOX.Projekte.Gr&APYA3w-e-Ma&AN8- v1-2", "SUBSCRIBE INBOX.Projekte.Gr&APYA3w-e-Ma&AN8- v1-2"]);
    assert_eq!(crate::imaputf7::decode(&e.raw).unwrap(), "INBOX.Projekte.Größe-Maß v1-2");
    // the next step (new name recorded) creates nothing anew
    f.log.clear();
    ensure(&mut f, "Größe/Maß v1.2", 5, Some(e.raw.as_str()), &[]).await.unwrap();
    assert_eq!(f.log, ["LIST"]);
    // flat servers: no prefix when other folders lie beside INBOX
    assert_eq!(layout(&[Folder { name: "INBOX".into(), delimiter: Some("/".into()) }, Folder { name: "Sent".into(), delimiter: Some("/".into()) }]).prefix, "");
}

async fn project_with_mail(db: &Db, name: &str) -> i64 {
    let a = Actor::new("t");
    let pid = crate::domain::projects::create(db, &a, crate::data! {"bezeichnung" => name}).await.unwrap();
    pm::set_active(db, &a, pid, true).await.unwrap();
    pid
}

async fn sent(db: &Db, pid: i64, mid: &str, beleg_id: i64) {
    let (id, _) = pm::claim(db, &pm::NewFiled { projekt_id: pid, art: pm::SENT, message_id: mid, beleg: Some("rechnung"), beleg_id: Some(beleg_id), ..Default::default() }).await.unwrap();
    pm::finish(db, id, None).await.unwrap();
}

#[tokio::test]
async fn sync_records_and_renames_with_project() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let a = Actor::new("t");
    let pid = crate::domain::projects::create(&db, &a, crate::data! {"bezeichnung" => "Netzteil"}).await.unwrap();
    let mut f = Fake::new("/", &["INBOX"], &[]);
    // switch off: nothing on the server
    let st = sync_with(&db, &mut f, "haupt", pid).await.unwrap();
    assert!(!st.aktiv && st.status.is_none());
    assert!(f.log.is_empty());
    pm::set_active(&db, &a, pid, true).await.unwrap();
    let st = sync_with(&db, &mut f, "haupt", pid).await.unwrap();
    assert_eq!((st.status.as_deref(), st.ordner.as_deref(), st.konto.as_deref()), (Some(pm::OK), Some("Projekte/Netzteil"), Some("haupt")));
    crate::domain::projects::update(&db, &a, pid, crate::data! {"bezeichnung" => "Netzteil Ü"}).await.unwrap();
    f.log.clear();
    let st = sync_with(&db, &mut f, "haupt", pid).await.unwrap();
    assert_eq!(st.ordner.as_deref(), Some("Projekte/Netzteil Ü"));
    assert_eq!(f.log[1], "RENAME Projekte/Netzteil Projekte/Netzteil &ANw-");
    assert!(!f.boxes.contains_key("Projekte/Netzteil"));
    // switch off: the folder stays, nothing renamed any more
    pm::set_active(&db, &a, pid, false).await.unwrap();
    crate::domain::projects::update(&db, &a, pid, crate::data! {"bezeichnung" => "Anders"}).await.unwrap();
    f.log.clear();
    sync_with(&db, &mut f, "haupt", pid).await.unwrap();
    assert!(f.log.is_empty());
    assert!(f.boxes.contains_key("Projekte/Netzteil &ANw-"));
}

#[tokio::test]
async fn replies_move_once_and_only_matching() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let pid = project_with_mail(&db, "Verstärker").await;
    let off = crate::domain::projects::create(&db, &Actor::new("t"), crate::data! {"bezeichnung" => "Aus"}).await.unwrap();
    sent(&db, pid, "<r1@me.example>", 7).await;
    sent(&db, off, "<r9@me.example>", 9).await;
    let mut f = Fake::new("/", &["INBOX"], &["MOVE"]);
    let a = f.put("INBOX", &mail("a1@kunde", "In-Reply-To: <r1@me.example>", "Re: Rechnung"));
    let other = f.put("INBOX", &mail("x@spam", "", "Werbung"));
    let b = f.put("INBOX", &mail("a2@kunde", "References: <foo@bar> <r1@me.example>", "AW: Rechnung"));
    let unknown = f.put("INBOX", &mail("a3@kunde", "In-Reply-To: <unbekannt@me.example>", "Re: was anderes"));
    let switched_off = f.put("INBOX", &mail("a4@kunde", "In-Reply-To: <r9@me.example>", "Re: Aus"));
    let p = match_replies(&db, &mut f, "haupt").await.unwrap();
    assert_eq!(p, Polled { verschoben: 2, fehler: 0 });
    let folder = "Projekte/Verst&AOQ-rker";
    assert_eq!(f.uids("INBOX"), [other, unknown, switched_off], "only the matching replies left INBOX");
    assert_eq!(f.boxes[folder].len(), 2);
    assert!(f.log.contains(&format!("MOVE {a} {folder}")) && f.log.contains(&format!("MOVE {b} {folder}")));
    let filed = pm::filed(&db, pid).await.unwrap();
    let r = filed.iter().find(|x| x.message_id == "a1@kunde").unwrap();
    assert_eq!((r.art.as_str(), r.bezug.as_deref(), r.beleg_id, r.status.as_deref()), (pm::REPLY, Some("r1@me.example"), Some(7), Some(pm::OK)));
    // the user moves a reply back: it stays in INBOX
    let raw = f.boxes[folder][0].1.clone();
    f.boxes.get_mut("INBOX").unwrap().push((900, raw, false));
    f.log.clear();
    let p = match_replies(&db, &mut f, "haupt").await.unwrap();
    assert_eq!(p, Polled::default());
    assert!(!f.log.iter().any(|l| l.starts_with("MOVE")), "{:?}", f.log);

    // the listing knows what ElagER filed
    let (items, more) = list_with(&mut f, folder, &pm::filed(&db, pid).await.unwrap()).await.unwrap();
    assert!(!more);
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i.art.as_deref() == Some(pm::REPLY) && i.beleg_id == Some(7)));
    assert!(items[0].uid > items[1].uid, "newest first");
    assert_eq!(items[0].von.as_deref(), Some("Kunde <kunde@example.org>"));
}

#[tokio::test]
async fn replies_without_move_copy_and_expunge_that_uid_only() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let pid = project_with_mail(&db, "Netzteil").await;
    sent(&db, pid, "<r1@me.example>", 1).await;
    // UIDPLUS: COPY, \Deleted, UID EXPUNGE of that UID
    let mut f = Fake::new("/", &["INBOX"], &["UIDPLUS"]);
    let flagged = f.put("INBOX", &mail("old@x", "", "schon gelöscht"));
    f.boxes.get_mut("INBOX").unwrap()[0].2 = true;
    let a = f.put("INBOX", &mail("a1@kunde", "In-Reply-To: <r1@me.example>", "Re")).to_string();
    match_replies(&db, &mut f, "haupt").await.unwrap();
    assert!(f.log.contains(&format!("COPY {a} Projekte/Netzteil")));
    assert!(f.log.contains(&format!("STORE {a} +\\Deleted")));
    assert!(f.log.contains(&format!("UID EXPUNGE {a}")));
    assert!(f.boxes["INBOX"].iter().any(|m| m.0 == flagged), "another mail flagged \\Deleted is not expunged");
    // without UIDPLUS: COPY and \Deleted, no EXPUNGE at all
    let dir2 = tempfile::tempdir().unwrap();
    let db2 = crate::db::test_db(dir2.path()).await;
    let pid2 = project_with_mail(&db2, "Netzteil").await;
    sent(&db2, pid2, "<r1@me.example>", 1).await;
    let mut f = Fake::new("/", &["INBOX"], &[]);
    let a = f.put("INBOX", &mail("a1@kunde", "In-Reply-To: <r1@me.example>", "Re"));
    assert_eq!(match_replies(&db2, &mut f, "haupt").await.unwrap().verschoben, 1);
    assert!(!f.log.iter().any(|l| l.contains("EXPUNGE")), "{:?}", f.log);
    assert!(f.boxes["INBOX"].iter().any(|m| m.0 == a && m.2), "the original stays flagged for the mail program");
}

#[tokio::test]
async fn project_survives_imap_down_and_missing_account() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let ini = dir.path().join("elager.ini");
    std::fs::write(&ini, "").unwrap();
    let ctx = Ctx { db: db.clone(), ini: ini.clone() };
    let a = Actor::new("t");
    // no account at all: the project and its switch work, the step is skipped with a note
    let pid = project_with_mail(&db, "Ohne Konto").await;
    let st = sync_now(&ctx, pid).await.unwrap();
    assert_eq!(st.status.as_deref(), Some(pm::NO_ACCOUNT));
    assert!(st.fehler.unwrap().contains("Kein aktives Mailkonto"));
    // an account whose server is down: recorded as failed, the project stays
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    crate::domain::mail_accounts::save(
        &db,
        &a,
        &serde_json::json!({"kurzname": "proj", "absender_email": "ich@example.org", "imap_server": "127.0.0.1", "imap_port": port, "imap_sicherheit": "tls", "zwecke": ["projekte"]}),
        |_, _| Ok(()),
    )
    .await
    .unwrap();
    std::fs::write(&ini, "[Mail.proj]\nPasswort=geheim\nServer=127.0.0.1\n").unwrap();
    let pid2 = project_with_mail(&db, "Server weg").await;
    let st = sync_now(&ctx, pid2).await.unwrap();
    assert_eq!(st.status.as_deref(), Some(pm::FAILED));
    assert!(!st.fehler.clone().unwrap().contains("geheim"), "{:?}", st.fehler);
    assert!(crate::domain::projects::detail(&db, pid2).await.is_ok());
    // the Mails tab explains instead of failing
    let l = list(&ctx, pid2).await.unwrap();
    assert!(l.mails.is_empty() && l.hinweis.is_some());
    // a sent copy for that project is recorded (replies still match), the copy failed
    file_sent(&ctx, crate::mail::Filing { bytes: b"x".to_vec(), message_id: "<s1@x>".into(), subject: "R".into(), projects: vec![pid2], beleg: "rechnung", beleg_id: 3 }).await;
    let e = pm::find(&db, pm::SENT, "s1@x").await.unwrap().unwrap();
    assert_eq!((e.status.as_deref(), e.beleg_id), (Some(pm::FAILED), Some(3)));
    // the poll: nothing to do without an account for replies (projekte has IMAP: on, but the server is down)
    assert!(poll_replies(&ctx).await.is_err());
}

#[test]
fn text_only_and_attachments() {
    let raw = "From: =?UTF-8?Q?J=C3=B6rg?= <j@example.org>\r\nTo: a@example.org\r\nSubject: =?UTF-8?Q?Pr=C3=BCfung?=\r\nMessage-ID: <m@x>\r\nMIME-Version: 1.0\r\n\
               Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
               <p>Hallo <b>Welt</b><img src=\"https://tracker.example/x.png\"></p>\r\n--b\r\n\
               Content-Type: application/pdf; name=\"../../R 1.pdf\"\r\nContent-Disposition: attachment; filename=\"../../R 1.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\nSGFsbG8=\r\n--b--\r\n";
    let t = text_of(4, raw.as_bytes()).unwrap();
    assert_eq!(t.betreff.as_deref(), Some("Prüfung"));
    assert_eq!(t.von.as_deref(), Some("Jörg <j@example.org>"));
    assert!(t.text.contains("Hallo") && t.text.contains("Welt"), "{}", t.text);
    assert!(!t.text.contains('<') && !t.text.contains("tracker"), "no HTML, no remote content: {}", t.text);
    assert!(t.aus_html);
    assert_eq!(t.anhaenge, [AttachmentInfo { nr: 0, name: "R 1.pdf".into(), typ: "application/pdf".into(), groesse: 5 }]);
    let (n, ct, bytes) = attachment_of(raw.as_bytes(), 0).unwrap();
    assert_eq!((n.as_str(), ct.as_str(), bytes.as_slice()), ("R 1.pdf", "application/pdf", b"Hallo".as_slice()));
    assert!(attachment_of(raw.as_bytes(), 1).is_err());
    let h = parse_head(b"Message-ID: <a@b>\r\nIn-Reply-To: <x@y>\r\nReferences: <p@q> <x@y>\r\n\r\n");
    assert_eq!(h.message_id.as_deref(), Some("a@b"));
    assert_eq!(h.refs, ["x@y", "p@q"]);
}

#[test]
fn bodystructure_attachment_names() {
    use async_imap::imap_proto::{BodyContentCommon as C, BodyContentSinglePart as P, BodyStructure as B, ContentDisposition as D, ContentEncoding as E, ContentType as T};
    use std::borrow::Cow;
    let part = |ty: &'static str, sub: &'static str, params: Option<Vec<(Cow<'static, str>, Cow<'static, str>)>>, disp: Option<D<'static>>| C {
        ty: T { ty: ty.into(), subtype: sub.into(), params },
        disposition: disp,
        language: None,
        location: None,
    };
    let single = || P { id: None, md5: None, description: None, transfer_encoding: E::Base64, octets: 10 };
    let bs = B::Multipart {
        common: part("MULTIPART", "MIXED", None, None),
        bodies: vec![
            B::Text { common: part("TEXT", "PLAIN", Some(vec![("CHARSET".into(), "utf-8".into())]), None), other: single(), lines: 1, extension: None },
            B::Basic {
                common: part("APPLICATION", "PDF", None, Some(D { ty: "ATTACHMENT".into(), params: Some(vec![("FILENAME".into(), "=?UTF-8?Q?Pr=C3=BCfung.pdf?=".into())]) })),
                other: single(),
                extension: None,
            },
            B::Basic { common: part("IMAGE", "PNG", Some(vec![("NAME".into(), "bild.png".into())]), None), other: single(), extension: None },
            B::Basic { common: part("APPLICATION", "OCTET-STREAM", None, Some(D { ty: "attachment".into(), params: None })), other: single(), extension: None },
        ],
        extension: None,
    };
    let mut out = Vec::new();
    attachment_names(&bs, &mut out);
    assert_eq!(out, ["Prüfung.pdf", "bild.png", "Anhang"]);
}

#[test]
fn poll_interval_from_ini() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("elager.ini");
    std::fs::write(&p, "[Mail]\nAntwortabruf=0\n").unwrap();
    assert_eq!(poll_minutes(&crate::settings::ElagerIni::load(p.clone()).unwrap()), 0);
    std::fs::write(&p, "[Mail]\n").unwrap();
    assert_eq!(poll_minutes(&crate::settings::ElagerIni::load(p).unwrap()), DEFAULT_POLL_MINUTES);
    assert_eq!(imap_date(chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()), "1-Dec-2026");
}

#[tokio::test]
async fn shared_names_never_share_a_folder() {
    let mut f = Fake::new("/", &["INBOX", "Projekte", "Projekte/Fremd"], &[]);
    // project 1 gets "A"; project 2 with the same name (or A/B vs A-B) gets "A (#2)"
    let a = ensure(&mut f, "A-B", 1, None, &[]).await.unwrap();
    assert_eq!(a.raw, "Projekte/A-B");
    let taken = vec![a.raw.clone()];
    let b = ensure(&mut f, "A/B", 2, None, &taken).await.unwrap();
    assert_eq!((b.raw.as_str(), &b.action), ("Projekte/A-B (#2)", &Action::Created));
    // a rename of project 2 onto a folder of project 1: never RENAME it away, never adopt it
    f.log.clear();
    let b2 = ensure(&mut f, "A-B", 2, Some("Projekte/A-B (#2)"), &taken).await.unwrap();
    assert_eq!((b2.raw.as_str(), &b2.action), ("Projekte/A-B (#2)", &Action::Exists));
    assert!(!f.log.iter().any(|l| l.starts_with("RENAME") || l.starts_with("CREATE")), "{:?}", f.log);
    // project 2 stored project 1's folder as old (it must not rename it)
    f.log.clear();
    let c = ensure(&mut f, "Neu", 2, Some("Projekte/A-B"), &taken).await.unwrap();
    assert_eq!(c.action, Action::Created);
    assert!(f.boxes.contains_key("Projekte/A-B"), "the folder of project 1 stays");
    // an existing folder no project of ours made: not taken over
    let d = ensure(&mut f, "Fremd", 3, None, &[]).await.unwrap();
    assert_eq!((d.raw.as_str(), &d.action), ("Projekte/Fremd (#3)", &Action::Created));
}

#[test]
fn layout_with_non_ascii_names_and_long_names() {
    let fs = |names: &[&str]| names.iter().map(|n| Folder { name: n.to_string(), delimiter: Some(".".into()) }).collect::<Vec<_>>();
    // no panic on multi-byte names shorter or around the prefix length
    assert_eq!(layout(&fs(&["INBOX", "ÄÖÜ", "INBOX.Sent"])).prefix, "");
    assert_eq!(layout(&fs(&["INBOX", "INBÖX.x", "INBOX.Sent"])).prefix, "");
    assert_eq!(layout(&fs(&["INBOX", "inbox.Sent", "INBOX.Ä"])).prefix, "inbox.");
    // a name whose encoding is longer than the column is shortened, also with the suffix
    let l = Layout { delimiter: Some("/".into()), prefix: String::new() };
    let long = "😀".repeat(200);
    for own in [false, true] {
        let (display, raw) = folder_names(&l, &long, 9, own).unwrap();
        assert!(raw.len() <= pm::POSTFACH_MAX && display.chars().count() <= pm::ORDNER_MAX, "{}", raw.len());
        assert_eq!(crate::imaputf7::decode(&raw).unwrap(), display);
        assert_eq!(display.ends_with(" (#9)"), own);
    }
    let (display, _) = folder_names(&l, "Kurz", 9, false).unwrap();
    assert_eq!(display, "Projekte/Kurz");
}

#[tokio::test]
async fn poll_goes_on_past_dead_and_failing_projects() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let good = project_with_mail(&db, "Gut").await;
    let dead = project_with_mail(&db, "Tot").await;
    let broken = project_with_mail(&db, "Kaputt").await;
    sent(&db, good, "<g@me>", 1).await;
    sent(&db, dead, "<d@me>", 2).await;
    sent(&db, broken, "<b@me>", 3).await;
    db.execute_raw(&format!("DELETE FROM projekt WHERE ID = {dead}")).await.unwrap();
    let mut f = Fake::new("/", &["INBOX", "Projekte"], &["MOVE"]);
    f.fail_create = vec!["Projekte/Kaputt".into()];
    let to_dead = f.put("INBOX", &mail("rd@kunde", "In-Reply-To: <d@me>", "Re: tot"));
    let to_broken = f.put("INBOX", &mail("rb@kunde", "In-Reply-To: <b@me>", "Re: kaputt"));
    let to_broken2 = f.put("INBOX", &mail("rb2@kunde", "In-Reply-To: <b@me>", "Re: kaputt 2"));
    let to_good = f.put("INBOX", &mail("rg@kunde", "In-Reply-To: <g@me>", "Re: gut"));
    let p = match_replies(&db, &mut f, "haupt").await.unwrap();
    assert_eq!(p, Polled { verschoben: 1, fehler: 2 });
    assert_eq!(f.uids("INBOX"), [to_dead, to_broken, to_broken2]);
    assert!(f.boxes["Projekte/Gut"].len() == 1 && !f.log.contains(&format!("MOVE {to_good} Projekte/Kaputt")));
    assert_eq!(f.log.iter().filter(|l| l.as_str() == "CREATE Projekte/Kaputt").count(), 1, "one folder try per project and poll");
}

#[tokio::test]
async fn copy_fallback_never_copies_twice() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let pid = project_with_mail(&db, "Netzteil").await;
    sent(&db, pid, "<r1@me.example>", 1).await;
    let mut f = Fake::new("/", &["INBOX"], &["UIDPLUS"]);
    f.fail_store = 1;
    let a = f.put("INBOX", &mail("a1@kunde", "In-Reply-To: <r1@me.example>", "Re"));
    assert_eq!(match_replies(&db, &mut f, "haupt").await.unwrap(), Polled { verschoben: 0, fehler: 1 });
    assert_eq!(pm::find(&db, pm::REPLY, "a1@kunde").await.unwrap().unwrap().status.as_deref(), Some(pm::COPIED));
    assert_eq!(f.boxes["Projekte/Netzteil"].len(), 1);
    // next poll: only \Deleted and EXPUNGE, no second copy
    f.log.clear();
    assert_eq!(match_replies(&db, &mut f, "haupt").await.unwrap(), Polled { verschoben: 1, fehler: 0 });
    assert!(!f.log.iter().any(|l| l.starts_with("COPY")), "{:?}", f.log);
    assert!(f.log.contains(&format!("UID EXPUNGE {a}")));
    assert_eq!(f.boxes["Projekte/Netzteil"].len(), 1);
    assert!(f.log.iter().any(|l| l.starts_with("SEARCH SINCE ") && l.ends_with(" UNDELETED")), "{:?}", f.log);
    assert_eq!(pm::find(&db, pm::REPLY, "a1@kunde").await.unwrap().unwrap().status.as_deref(), Some(pm::OK));
}
