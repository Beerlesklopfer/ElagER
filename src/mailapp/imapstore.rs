// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! [`MailStore`] over IMAP (`async-imap`, login through `crate::imap`), and
//! a small pool of logged-in connections per account.
//!
//! * A connection is used by one request at a time ([`Lease`]); at most
//!   [`PER_ACCOUNT`] per account at once, further requests wait.
//! * A returned connection is kept for [`IDLE_KEEP`]; one that rested longer
//!   than [`NOOP_AFTER`] is checked with NOOP before use, a broken one is
//!   replaced by a new login. A connection whose request failed or timed out
//!   is dropped, never returned.
//! * The key is the account and its connection (server, port, user): a
//!   changed account never reuses an old login.
//! * Lists fetch headers only; a message body only when it is opened.

use super::store::{FolderInfo, HeaderItem, MailStore, Selected, Special};
use crate::imap::{clean, Session, Settings};
use anyhow::{anyhow, bail, Result};
use async_imap::types::{Flag, NameAttribute};
use futures_util::StreamExt;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Connections per account at the same time.
pub const PER_ACCOUNT: usize = 3;
/// How long an unused connection is kept.
const IDLE_KEEP: Duration = Duration::from_secs(240);
/// A connection that rested longer is checked with NOOP first.
const NOOP_AFTER: Duration = Duration::from_secs(30);
/// Seconds for connecting and logging in.
const CONNECT_SECS: u64 = 20;
/// Largest message opened (bytes).
pub const MAX_MESSAGE: u32 = 50 * 1024 * 1024;
/// Most folders asked for their counts (STATUS).
const MAX_STATUS: usize = 300;

/// One logged-in IMAP connection.
pub struct ImapStore {
    session: Session,
    secret: String,
    has_move: bool,
    has_uidplus: bool,
    /// the folder selected last, and whether read-write
    selected: Option<(String, bool)>,
}

impl ImapStore {
    pub async fn connect(s: &Settings) -> Result<ImapStore> {
        let run = async {
            let mut session = crate::imap::login(s).await?;
            let caps = session.capabilities().await.map_err(|e| anyhow!("CAPABILITY: {}", clean(e, s.secret())))?;
            Ok::<_, anyhow::Error>(ImapStore { has_move: caps.has_str("MOVE"), has_uidplus: caps.has_str("UIDPLUS"), session, secret: s.secret().to_string(), selected: None })
        };
        match tokio::time::timeout(Duration::from_secs(CONNECT_SECS), run).await {
            Ok(r) => r.map_err(|e| anyhow!(clean(e, s.secret()))),
            Err(_) => bail!("IMAP-Server {}:{} antwortet nicht (Zeitüberschreitung nach {CONNECT_SECS} s)", s.host, s.port),
        }
    }

    fn err(&self, what: &str, e: impl std::fmt::Display) -> anyhow::Error {
        anyhow!("{what}: {}", clean(e, &self.secret))
    }

    async fn noop(&mut self) -> Result<()> {
        self.session.noop().await.map_err(|e| self.err("NOOP", e))
    }
}

/// A set of UIDs for a command (`1,5,7`).
fn uid_set(uids: &[u32]) -> String {
    uids.iter().map(|u| u.to_string()).collect::<Vec<_>>().join(",")
}

fn flag_text(f: &Flag<'_>) -> String {
    match f {
        Flag::Seen => "\\Seen".into(),
        Flag::Answered => "\\Answered".into(),
        Flag::Flagged => "\\Flagged".into(),
        Flag::Deleted => "\\Deleted".into(),
        Flag::Draft => "\\Draft".into(),
        Flag::Recent => "\\Recent".into(),
        Flag::MayCreate => "\\*".into(),
        Flag::Custom(c) => c.to_string(),
    }
}

/// A folder name sent to the server: no line breaks (async-imap quotes it).
fn check_name(n: &str) -> Result<()> {
    if n.is_empty() || n.len() > 1000 || n.chars().any(char::is_control) {
        bail!("Ungültiger Ordnername");
    }
    Ok(())
}

impl MailStore for ImapStore {
    async fn folders(&mut self) -> Result<Vec<FolderInfo>> {
        let mut out = Vec::new();
        {
            let mut names = self.session.list(Some(""), Some("*")).await.map_err(|e| anyhow!("Ordnerliste: {}", clean(e, &self.secret)))?;
            while let Some(n) = names.next().await {
                let n = n.map_err(|e| anyhow!("Ordnerliste: {}", clean(e, &self.secret)))?;
                let mut special = None;
                let mut noselect = false;
                for a in n.attributes() {
                    match a {
                        NameAttribute::NoSelect => noselect = true,
                        NameAttribute::Sent => special = Some(Special::Sent),
                        NameAttribute::Drafts => special = Some(Special::Drafts),
                        NameAttribute::Trash => special = Some(Special::Trash),
                        NameAttribute::Junk => special = Some(Special::Junk),
                        NameAttribute::Archive => special = Some(Special::Archive),
                        NameAttribute::All => special = Some(Special::All),
                        NameAttribute::Flagged => special = Some(Special::Flagged),
                        NameAttribute::Extension(x) if x.eq_ignore_ascii_case("\\NonExistent") => noselect = true,
                        _ => {}
                    }
                }
                if out.len() < 2000 {
                    out.push(FolderInfo { name: n.name().to_string(), delimiter: n.delimiter().map(str::to_string), special, noselect, total: None, unseen: None });
                }
            }
        }
        for f in out.iter_mut().filter(|f| !f.noselect).take(MAX_STATUS) {
            // a folder the server will not count is still listed
            if let Ok(m) = self.session.status(&f.name, "(MESSAGES UNSEEN)").await {
                f.total = Some(m.exists);
                f.unseen = m.unseen;
            }
        }
        Ok(out)
    }

    async fn select(&mut self, folder: &str, write: bool) -> Result<Selected> {
        check_name(folder)?;
        let r = match write {
            true => self.session.select(folder).await,
            false => self.session.examine(folder).await,
        };
        let m = r.map_err(|e| anyhow!("Ordner „{}“ nicht zu öffnen: {}", super::utf7::decode(folder), clean(e, &self.secret)))?;
        self.selected = Some((folder.to_string(), write));
        Ok(Selected { uidvalidity: m.uid_validity.unwrap_or(0), exists: m.exists })
    }

    async fn search(&mut self, criteria: &str) -> Result<Vec<u32>> {
        if criteria.contains(['\r', '\n']) {
            bail!("Ungültige Suche");
        }
        let set = self.session.uid_search(criteria).await.map_err(|e| anyhow!("Suche: {}", clean(e, &self.secret)))?;
        Ok(set.into_iter().collect())
    }

    async fn fetch_headers(&mut self, uids: &[u32]) -> Result<Vec<HeaderItem>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let secret = self.secret.clone();
        let mut out = Vec::new();
        let mut s = self.session.uid_fetch(uid_set(uids), "(UID FLAGS RFC822.SIZE BODY.PEEK[HEADER])").await.map_err(|e| anyhow!("Abruf: {}", clean(e, &secret)))?;
        while let Some(f) = s.next().await {
            let f = f.map_err(|e| anyhow!("Abruf: {}", clean(e, &secret)))?;
            let Some(uid) = f.uid else { continue };
            out.push(HeaderItem { uid, flags: f.flags().map(|x| flag_text(&x)).collect(), size: f.size.unwrap_or(0), header: f.header().unwrap_or_default().to_vec() });
        }
        Ok(out)
    }

    async fn fetch_message(&mut self, uid: u32) -> Result<Option<Vec<u8>>> {
        let secret = self.secret.clone();
        let mut size = None;
        {
            let mut s = self.session.uid_fetch(uid.to_string(), "(UID RFC822.SIZE)").await.map_err(|e| anyhow!("Abruf: {}", clean(e, &secret)))?;
            while let Some(f) = s.next().await {
                let f = f.map_err(|e| anyhow!("Abruf: {}", clean(e, &secret)))?;
                if f.uid == Some(uid) {
                    size = Some(f.size.unwrap_or(0));
                }
            }
        }
        match size {
            None => return Ok(None),
            Some(n) if n > MAX_MESSAGE => bail!("Nachricht zu groß ({} MB, höchstens {} MB)", n >> 20, MAX_MESSAGE >> 20),
            _ => {}
        }
        let mut body = None;
        let mut s = self.session.uid_fetch(uid.to_string(), "(UID BODY.PEEK[])").await.map_err(|e| anyhow!("Abruf: {}", clean(e, &secret)))?;
        while let Some(f) = s.next().await {
            let f = f.map_err(|e| anyhow!("Abruf: {}", clean(e, &secret)))?;
            if f.uid == Some(uid) {
                body = f.body().map(<[u8]>::to_vec);
            }
        }
        Ok(body)
    }

    async fn store_flags(&mut self, uids: &[u32], add: bool, flags: &str) -> Result<()> {
        if flags.contains(['\r', '\n', '(', ')']) {
            bail!("Ungültige Markierung");
        }
        let secret = self.secret.clone();
        let q = format!("{}FLAGS.SILENT ({flags})", if add { "+" } else { "-" });
        let s = self.session.uid_store(uid_set(uids), q).await.map_err(|e| anyhow!("Markieren: {}", clean(e, &secret)))?;
        let mut s = std::pin::pin!(s);
        while let Some(r) = s.next().await {
            r.map_err(|e| anyhow!("Markieren: {}", clean(e, &secret)))?;
        }
        Ok(())
    }

    async fn move_to(&mut self, uids: &[u32], target: &str) -> Result<()> {
        check_name(target)?;
        if self.has_move {
            return self.session.uid_mv(uid_set(uids), target).await.map_err(|e| anyhow!("Verschieben nach „{}“: {}", super::utf7::decode(target), clean(e, &self.secret)));
        }
        // without MOVE: copy, then delete exactly these from the source
        self.session.uid_copy(uid_set(uids), target).await.map_err(|e| anyhow!("Kopieren nach „{}“: {}", super::utf7::decode(target), clean(e, &self.secret)))?;
        self.expunge(uids).await
    }

    async fn expunge(&mut self, uids: &[u32]) -> Result<()> {
        self.store_flags(uids, true, "\\Deleted").await?;
        let secret = self.secret.clone();
        if self.has_uidplus {
            let s = self.session.uid_expunge(uid_set(uids)).await.map_err(|e| anyhow!("Löschen: {}", clean(e, &secret)))?;
            let mut s = std::pin::pin!(s);
            while let Some(r) = s.next().await {
                r.map_err(|e| anyhow!("Löschen: {}", clean(e, &secret)))?;
            }
        } else {
            // no UIDPLUS: EXPUNGE removes every message marked \Deleted in the folder
            let s = self.session.expunge().await.map_err(|e| anyhow!("Löschen: {}", clean(e, &secret)))?;
            let mut s = std::pin::pin!(s);
            while let Some(r) = s.next().await {
                r.map_err(|e| anyhow!("Löschen: {}", clean(e, &secret)))?;
            }
        }
        Ok(())
    }

    async fn append(&mut self, folder: &str, flags: &str, message: &[u8]) -> Result<()> {
        check_name(folder)?;
        self.session
            .append(folder, Some(flags), None, message)
            .await
            .map_err(|e| anyhow!("Ablage in „{}“: {}", super::utf7::decode(folder), clean(e, &self.secret)))
    }
}

// ---------------------------------------------------------------------------
// Pool
// ---------------------------------------------------------------------------

type Key = (i64, String, u16, String);

struct Slot {
    idle: Vec<(Instant, ImapStore)>,
    permits: Arc<tokio::sync::Semaphore>,
}

fn pool() -> &'static Mutex<HashMap<Key, Slot>> {
    static P: OnceLock<Mutex<HashMap<Key, Slot>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

/// A connection lent to one request: [`Lease::release`] gives it back after
/// success; dropped otherwise (the connection closes).
pub struct Lease {
    key: Key,
    store: Option<ImapStore>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}

impl std::ops::Deref for Lease {
    type Target = ImapStore;
    fn deref(&self) -> &ImapStore {
        self.store.as_ref().expect("lease in use")
    }
}

impl std::ops::DerefMut for Lease {
    fn deref_mut(&mut self) -> &mut ImapStore {
        self.store.as_mut().expect("lease in use")
    }
}

impl Lease {
    pub fn release(mut self) {
        if let Some(s) = self.store.take() {
            let mut p = pool().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(slot) = p.get_mut(&self.key) {
                slot.idle.push((Instant::now(), s));
            }
        }
    }
}

/// A connection for account `account_id` with settings `s`: an idle one of
/// the pool (checked when it rested), else a new login.
pub async fn checkout(account_id: i64, s: &Settings) -> Result<Lease> {
    let key: Key = (account_id, s.host.to_ascii_lowercase(), s.port, s.user.clone());
    let permits = {
        let mut p = pool().lock().unwrap_or_else(|e| e.into_inner());
        // connections of a changed account (other key) are closed
        p.retain(|k, _| k.0 != account_id || *k == key);
        let slot = p.entry(key.clone()).or_insert_with(|| Slot { idle: Vec::new(), permits: Arc::new(tokio::sync::Semaphore::new(PER_ACCOUNT)) });
        slot.idle.retain(|(t, _)| t.elapsed() < IDLE_KEEP);
        slot.permits.clone()
    };
    let permit = tokio::time::timeout(Duration::from_secs(CONNECT_SECS), permits.acquire_owned())
        .await
        .map_err(|_| anyhow!("Postfach ist gerade beschäftigt – bitte gleich noch einmal versuchen"))?
        .map_err(|_| anyhow!("Postfach geschlossen"))?;
    let idle = {
        let mut p = pool().lock().unwrap_or_else(|e| e.into_inner());
        p.get_mut(&key).and_then(|slot| slot.idle.pop())
    };
    if let Some((t, mut store)) = idle {
        let fresh = t.elapsed() < NOOP_AFTER || tokio::time::timeout(Duration::from_secs(5), store.noop()).await.is_ok_and(|r| r.is_ok());
        if fresh {
            store.selected = None;
            return Ok(Lease { key, store: Some(store), _permit: permit });
        }
    }
    let store = ImapStore::connect(s).await?;
    Ok(Lease { key, store: Some(store), _permit: permit })
}

/// Closes all idle connections of an account (after it was changed or deleted).
#[allow(dead_code)]
pub fn forget(account_id: i64) {
    pool().lock().unwrap_or_else(|e| e.into_inner()).retain(|k, _| k.0 != account_id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mail::Security;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// An IMAP server in this process speaking just enough for the store:
    /// LOGIN, CAPABILITY (MOVE, UIDPLUS), LIST with special-use, STATUS,
    /// EXAMINE/SELECT, UID SEARCH/FETCH/STORE/MOVE/EXPUNGE, NOOP, LOGOUT.
    async fn fake() -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (sock, _) = l.accept().await.unwrap();
            let (r, mut w) = sock.into_split();
            let mut r = BufReader::new(r);
            w.write_all(b"* OK fake\r\n").await.unwrap();
            let mut seen = Vec::new();
            let mut line = String::new();
            let msg = "From: Anna <anna@example.com>\r\nSubject: =?UTF-8?Q?Gr=C3=BC=C3=9Fe?=\r\nMessage-ID: <x@y>\r\n\r\nHallo\r\n";
            while r.read_line(&mut line).await.unwrap() > 0 {
                let l = line.trim_end().to_string();
                line.clear();
                let (tag, rest) = l.split_once(' ').unwrap_or((&l, ""));
                seen.push(rest.to_string());
                let up = rest.to_ascii_uppercase();
                if up.starts_with("LOGIN") {
                    w.write_all(format!("{tag} OK done\r\n").as_bytes()).await.unwrap();
                } else if up.starts_with("CAPABILITY") {
                    w.write_all(format!("* CAPABILITY IMAP4rev1 MOVE UIDPLUS SPECIAL-USE\r\n{tag} OK done\r\n").as_bytes()).await.unwrap();
                } else if up.starts_with("LIST") {
                    let mut out = String::new();
                    for (attr, name) in [("\\HasNoChildren", "INBOX"), ("\\HasNoChildren \\Trash", "M&APw-ll"), ("\\HasNoChildren \\Sent", "Sent"), ("\\Noselect \\HasChildren", "Projekte")] {
                        out.push_str(&format!("* LIST ({attr}) \"/\" \"{name}\"\r\n"));
                    }
                    w.write_all(format!("{out}{tag} OK done\r\n").as_bytes()).await.unwrap();
                } else if up.starts_with("STATUS") {
                    let name = rest.split('"').nth(1).unwrap_or("INBOX").to_string();
                    w.write_all(format!("* STATUS \"{name}\" (MESSAGES 2 UNSEEN 1)\r\n{tag} OK done\r\n").as_bytes()).await.unwrap();
                } else if up.starts_with("EXAMINE") || up.starts_with("SELECT") {
                    w.write_all(format!("* 2 EXISTS\r\n* OK [UIDVALIDITY 77] ok\r\n{tag} OK done\r\n").as_bytes()).await.unwrap();
                } else if up.starts_with("UID SEARCH") {
                    w.write_all(format!("* SEARCH 4 9\r\n{tag} OK done\r\n").as_bytes()).await.unwrap();
                } else if up.starts_with("UID FETCH") && up.contains("HEADER") {
                    let h = msg.split("\r\n\r\n").next().unwrap().to_string() + "\r\n\r\n";
                    w.write_all(format!("* 1 FETCH (UID 9 FLAGS (\\Seen) RFC822.SIZE 120 BODY[HEADER] {{{}}}\r\n{h})\r\n{tag} OK done\r\n", h.len()).as_bytes()).await.unwrap();
                } else if up.starts_with("UID FETCH") && up.contains("BODY.PEEK[]") {
                    w.write_all(format!("* 1 FETCH (UID 9 BODY[] {{{}}}\r\n{msg})\r\n{tag} OK done\r\n", msg.len()).as_bytes()).await.unwrap();
                } else if up.starts_with("UID FETCH") {
                    w.write_all(format!("* 1 FETCH (UID 9 RFC822.SIZE {})\r\n{tag} OK done\r\n", msg.len()).as_bytes()).await.unwrap();
                } else if up.starts_with("UID STORE") || up.starts_with("UID MOVE") || up.starts_with("UID EXPUNGE") || up.starts_with("NOOP") {
                    w.write_all(format!("{tag} OK done\r\n").as_bytes()).await.unwrap();
                } else if up.starts_with("LOGOUT") {
                    w.write_all(format!("* BYE\r\n{tag} OK done\r\n").as_bytes()).await.unwrap();
                    break;
                } else {
                    w.write_all(format!("{tag} BAD unknown\r\n").as_bytes()).await.unwrap();
                }
            }
            seen
        });
        (port, h)
    }

    #[tokio::test]
    async fn imap_store_against_fake_server() {
        let (port, h) = fake().await;
        let s = Settings::new("127.0.0.1", Some(port), Security::None, "u", "pw-geheim".into());
        let mut st = ImapStore::connect(&s).await.unwrap();
        assert!(st.has_move && st.has_uidplus);
        let f = st.folders().await.unwrap();
        let tree = super::super::service::folder_tree(&f, None);
        let trash = super::super::service::find_special(&tree, Special::Trash).unwrap();
        assert_eq!((trash.name.as_str(), trash.pfad.as_str()), ("M&APw-ll", "Müll"));
        assert!(tree.iter().any(|x| x.pfad == "Projekte" && x.noselect && x.total.is_none()));
        assert_eq!(tree.iter().find(|x| x.pfad == "INBOX").unwrap().unseen, Some(1));
        let p = super::super::service::list_page(&mut st, "INBOX", None, 50, None).await.unwrap();
        assert_eq!(p.uidvalidity, 77);
        assert_eq!(p.nachrichten.len(), 1);
        assert_eq!(p.nachrichten[0].betreff, "Grüße");
        assert!(p.nachrichten[0].gelesen);
        let (_, raw) = super::super::service::read(&mut st, "INBOX", 9, false).await.unwrap();
        assert!(String::from_utf8_lossy(&raw).contains("Hallo"));
        super::super::service::delete(&mut st, &tree, "INBOX", &[9], false, false).await.unwrap();
        super::super::service::delete(&mut st, &tree, "M&APw-ll", &[9], true, true).await.unwrap();
        let _ = st.session.logout().await;
        let seen = h.await.unwrap();
        assert!(seen.iter().any(|c| c.starts_with("EXAMINE \"INBOX\"")), "{seen:?}");
        assert!(seen.iter().any(|c| c == "UID MOVE 9 \"M&APw-ll\""), "{seen:?}");
        assert!(seen.iter().any(|c| c.starts_with("UID STORE 9 +FLAGS.SILENT (\\Deleted)")), "{seen:?}");
        assert!(seen.iter().any(|c| c == "UID EXPUNGE 9"), "{seen:?}");
        assert!(seen.iter().all(|c| !c.contains("BODY[]") || c.contains("PEEK")), "never marks read by fetching: {seen:?}");
    }
}
