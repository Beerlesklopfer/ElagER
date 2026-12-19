// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The IMAP side of the mail folders per project (`domain::projectmail` holds
//! the switch and what was filed):
//!
//! * [`sync_now`] / [`spawn_sync`]: creates the folder `Projekte/<Name>` of a
//!   project with the switch on, or renames it after the project was renamed
//!   (idempotent; never deletes a folder). Runs after the database work,
//!   never inside a transaction; failures are recorded in the project's row
//!   and shown in the project view (retry button).
//! * [`filer`]: files a copy of every sent invoice, offer or purchase order
//!   with a project into that project's folder, besides the copy in Gesendet;
//!   its Message-ID is recorded so replies can be matched.
//! * [`spawn_poller`]: every few minutes (`[Mail] Antwortabruf` of the
//!   elager.ini, minutes, default 5, 0 = off) looks into INBOX of the account
//!   for mails whose In-Reply-To/References name a recorded Message-ID and
//!   moves them into the project folder (MOVE, else COPY + \Deleted +
//!   UID EXPUNGE of that UID only; without UIDPLUS the original stays flagged
//!   \Deleted for the mail program). Each reply is moved at most once.
//!   In the same run the incoming invoices are fetched (`crate::incomingmail`, J2).
//! * [`list`], [`read`], [`attachment`]: the Mails tab of a project – read-only,
//!   plain text only (an HTML-only mail is shown as its text, never rendered,
//!   no remote content), attachments as download.
//!
//! The account: the active account with IMAP and purpose `projekte`, else
//! `antworten`, else `allgemein`, else the default account
//! (`mail_accounts::pick_imap`). Replies are matched only when an account
//! with IMAP has the purpose `antworten` or `projekte`. No account: the
//! project and its switch work, the folder step is skipped with a note.
//!
//! All IMAP work goes through the [`Store`] trait: [`Imap`] speaks to the
//! server with async-imap, the tests use an in-memory double.

use crate::db::Db;
use crate::domain::mail_accounts::{self, MailAccount};
use crate::domain::projectmail::{self as pm, State, Step};
use anyhow::{anyhow, bail, Result};
use futures_util::StreamExt;
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

/// Seconds for one folder step, copy or listing.
pub(crate) const TIMEOUT_SECS: u64 = 60;
/// Mails of INBOX looked at per poll (the newest).
pub(crate) const MAX_SCAN: usize = 500;
/// Days back a poll looks into INBOX.
pub(crate) const SCAN_DAYS: i64 = 30;
/// Mails listed per project folder (the newest).
const MAX_LIST: usize = 300;
/// Longest text of a mail shown (characters).
const MAX_TEXT: usize = 200_000;
/// Default poll interval in minutes.
pub const DEFAULT_POLL_MINUTES: u64 = 5;

/// What the jobs need: the database and the elager.ini (passwords).
#[derive(Clone)]
pub struct Ctx {
    pub db: Db,
    pub ini: PathBuf,
}

/// A folder as the server lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Folder {
    /// the name on the wire (modified UTF-7)
    pub name: String,
    pub delimiter: Option<String>,
}

/// A mail of a listing: header, size, attachment names.
#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub uid: u32,
    pub header: Vec<u8>,
    pub size: u32,
    pub attachments: Vec<String>,
}

/// The IMAP operations the project folders need.
#[allow(async_fn_in_trait)]
pub trait Store {
    async fn folders(&mut self) -> Result<Vec<Folder>>;
    async fn create(&mut self, name: &str) -> Result<()>;
    async fn subscribe(&mut self, name: &str) -> Result<()>;
    async fn rename(&mut self, from: &str, to: &str) -> Result<()>;
    /// appends with flag \Seen
    async fn append(&mut self, folder: &str, message: &[u8]) -> Result<()>;
    /// SELECT (`write`) or EXAMINE
    async fn select(&mut self, folder: &str, write: bool) -> Result<()>;
    async fn search(&mut self, query: &str) -> Result<Vec<u32>>;
    async fn headers(&mut self, uids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>>;
    async fn summaries(&mut self, uids: &[u32]) -> Result<Vec<Summary>>;
    async fn message(&mut self, uid: u32) -> Result<Option<Vec<u8>>>;
    async fn capable(&mut self, capability: &str) -> Result<bool>;
    async fn uid_move(&mut self, uid: u32, to: &str) -> Result<()>;
    async fn uid_copy(&mut self, uid: u32, to: &str) -> Result<()>;
    async fn uid_mark_deleted(&mut self, uid: u32) -> Result<()>;
    async fn uid_expunge(&mut self, uid: u32) -> Result<()>;
    async fn logout(&mut self);
}

// ---------------------------------------------------------------------------
// async-imap
// ---------------------------------------------------------------------------

/// A logged-in IMAP session of an account.
pub struct Imap {
    session: crate::imap::Session,
    password: String,
    caps: Option<Vec<String>>,
}

impl Imap {
    pub async fn connect(s: &crate::imap::Settings) -> Result<Imap> {
        let session = crate::imap::login(s).await.map_err(|e| anyhow!(crate::imap::clean(e, s.secret())))?;
        Ok(Imap { session, password: s.secret().to_string(), caps: None })
    }

    fn err(&self, what: &str, e: impl std::fmt::Display) -> anyhow::Error {
        anyhow!("{what}: {}", crate::imap::clean(e, &self.password))
    }
}

fn uid_set(uids: &[u32]) -> String {
    uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",")
}

impl Store for Imap {
    async fn folders(&mut self) -> Result<Vec<Folder>> {
        let mut out = Vec::new();
        let mut names = self.session.list(Some(""), Some("*")).await.map_err(|e| anyhow!("Ordnerliste: {}", crate::imap::clean(e, &self.password)))?;
        while let Some(n) = names.next().await {
            let n = n.map_err(|e| anyhow!("Ordnerliste: {}", crate::imap::clean(e, &self.password)))?;
            out.push(Folder { name: n.name().to_string(), delimiter: n.delimiter().map(str::to_string) });
        }
        Ok(out)
    }

    async fn create(&mut self, name: &str) -> Result<()> {
        self.session.create(name).await.map_err(|e| self.err(&format!("Ordner „{name}“ anlegen"), e))
    }

    async fn subscribe(&mut self, name: &str) -> Result<()> {
        self.session.subscribe(name).await.map_err(|e| self.err(&format!("Ordner „{name}“ abonnieren"), e))
    }

    async fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        self.session.rename(from, to).await.map_err(|e| self.err(&format!("Ordner „{from}“ in „{to}“ umbenennen"), e))
    }

    async fn append(&mut self, folder: &str, message: &[u8]) -> Result<()> {
        self.session.append(folder, Some("(\\Seen)"), None, message).await.map_err(|e| self.err(&format!("Ablage in „{folder}“"), e))
    }

    async fn select(&mut self, folder: &str, write: bool) -> Result<()> {
        let r = match write {
            true => self.session.select(folder).await,
            false => self.session.examine(folder).await,
        };
        r.map(|_| ()).map_err(|e| self.err(&format!("Ordner „{folder}“ öffnen"), e))
    }

    async fn search(&mut self, query: &str) -> Result<Vec<u32>> {
        let mut v: Vec<u32> = self.session.uid_search(query).await.map_err(|e| self.err("Suche", e))?.into_iter().collect();
        v.sort_unstable();
        Ok(v)
    }

    async fn headers(&mut self, uids: &[u32]) -> Result<Vec<(u32, Vec<u8>)>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let pw = self.password.clone();
        let mut out = Vec::new();
        let mut st = Box::pin(self.session.uid_fetch(uid_set(uids), "(UID BODY.PEEK[HEADER])").await.map_err(|e| anyhow!("Abruf: {}", crate::imap::clean(e, &pw)))?);
        while let Some(f) = st.next().await {
            let f = f.map_err(|e| anyhow!("Abruf: {}", crate::imap::clean(e, &pw)))?;
            if let (Some(uid), Some(h)) = (f.uid, f.header()) {
                out.push((uid, h.to_vec()));
            }
        }
        Ok(out)
    }

    async fn summaries(&mut self, uids: &[u32]) -> Result<Vec<Summary>> {
        if uids.is_empty() {
            return Ok(Vec::new());
        }
        let pw = self.password.clone();
        let mut out = Vec::new();
        let mut st = Box::pin(
            self.session
                .uid_fetch(uid_set(uids), "(UID RFC822.SIZE BODY.PEEK[HEADER] BODYSTRUCTURE)")
                .await
                .map_err(|e| anyhow!("Abruf: {}", crate::imap::clean(e, &pw)))?,
        );
        while let Some(f) = st.next().await {
            let f = f.map_err(|e| anyhow!("Abruf: {}", crate::imap::clean(e, &pw)))?;
            let Some(uid) = f.uid else { continue };
            let mut attachments = Vec::new();
            if let Some(bs) = f.bodystructure() {
                attachment_names(bs, &mut attachments);
            }
            out.push(Summary { uid, header: f.header().map(<[u8]>::to_vec).unwrap_or_default(), size: f.size.unwrap_or(0), attachments });
        }
        Ok(out)
    }

    async fn message(&mut self, uid: u32) -> Result<Option<Vec<u8>>> {
        let pw = self.password.clone();
        let mut st = Box::pin(self.session.uid_fetch(uid.to_string(), "(UID BODY.PEEK[])").await.map_err(|e| anyhow!("Abruf: {}", crate::imap::clean(e, &pw)))?);
        let mut out = None;
        while let Some(f) = st.next().await {
            let f = f.map_err(|e| anyhow!("Abruf: {}", crate::imap::clean(e, &pw)))?;
            if f.uid == Some(uid) {
                out = f.body().map(<[u8]>::to_vec);
            }
        }
        Ok(out)
    }

    async fn capable(&mut self, capability: &str) -> Result<bool> {
        if self.caps.is_none() {
            let c = self.session.capabilities().await.map_err(|e| self.err("Fähigkeiten", e))?;
            self.caps = Some(
                c.iter()
                    .filter_map(|c| match c {
                        async_imap::types::Capability::Atom(a) => Some(a.to_ascii_uppercase()),
                        _ => None,
                    })
                    .collect(),
            );
        }
        Ok(self.caps.as_ref().is_some_and(|c| c.iter().any(|x| x.eq_ignore_ascii_case(capability))))
    }

    async fn uid_move(&mut self, uid: u32, to: &str) -> Result<()> {
        self.session.uid_mv(uid.to_string(), to).await.map_err(|e| self.err(&format!("Verschieben nach „{to}“"), e))
    }

    async fn uid_copy(&mut self, uid: u32, to: &str) -> Result<()> {
        self.session.uid_copy(uid.to_string(), to).await.map_err(|e| self.err(&format!("Kopieren nach „{to}“"), e))
    }

    async fn uid_mark_deleted(&mut self, uid: u32) -> Result<()> {
        let pw = self.password.clone();
        let mut st = Box::pin(self.session.uid_store(uid.to_string(), "+FLAGS.SILENT (\\Deleted)").await.map_err(|e| anyhow!("Markieren: {}", crate::imap::clean(e, &pw)))?);
        while let Some(r) = st.next().await {
            r.map_err(|e| anyhow!("Markieren: {}", crate::imap::clean(e, &pw)))?;
        }
        Ok(())
    }

    async fn uid_expunge(&mut self, uid: u32) -> Result<()> {
        let pw = self.password.clone();
        let mut st = Box::pin(self.session.uid_expunge(uid.to_string()).await.map_err(|e| anyhow!("Entfernen: {}", crate::imap::clean(e, &pw)))?);
        while let Some(r) = st.next().await {
            r.map_err(|e| anyhow!("Entfernen: {}", crate::imap::clean(e, &pw)))?;
        }
        Ok(())
    }

    async fn logout(&mut self) {
        let _ = self.session.logout().await;
    }
}

/// The names of the attachments of a BODYSTRUCTURE: parts with disposition
/// `attachment`, and non-text parts with a file name.
pub fn attachment_names(bs: &async_imap::imap_proto::BodyStructure<'_>, out: &mut Vec<String>) {
    use async_imap::imap_proto::BodyStructure as B;
    let param = |p: &async_imap::imap_proto::BodyParams<'_>, k: &str| -> Option<String> {
        p.as_ref()?.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.to_string())
    };
    match bs {
        B::Multipart { bodies, .. } => {
            for b in bodies {
                attachment_names(b, out);
            }
        }
        B::Basic { common, .. } | B::Text { common, .. } | B::Message { common, .. } => {
            let disp = common.disposition.as_ref();
            let name = disp.and_then(|d| param(&d.params, "filename")).or_else(|| param(&common.ty.params, "name"));
            let attached = disp.is_some_and(|d| d.ty.eq_ignore_ascii_case("attachment")) || (name.is_some() && !matches!(bs, B::Text { .. }));
            if attached {
                out.push(name.map(|n| decode_words(&n)).unwrap_or_else(|| "Anhang".into()));
            }
        }
    }
}

/// Decodes RFC 2047 encoded words (`=?UTF-8?Q?…?=`) of a header value.
fn decode_words(s: &str) -> String {
    if !s.contains("=?") {
        return s.to_string();
    }
    let raw = format!("Subject: {s}\r\n\r\n");
    mail_parser::MessageParser::default().parse(raw.as_bytes()).and_then(|m| m.subject().map(str::to_string)).unwrap_or_else(|| s.to_string())
}

// ---------------------------------------------------------------------------
// Headers and messages
// ---------------------------------------------------------------------------

/// What a header says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Head {
    pub message_id: Option<String>,
    /// In-Reply-To first, then References (without angle brackets)
    pub refs: Vec<String>,
    pub subject: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub cc: Option<String>,
    pub date: Option<String>,
}

fn ids(v: &mail_parser::HeaderValue<'_>) -> Vec<String> {
    match v {
        mail_parser::HeaderValue::Text(t) => vec![pm::norm_id(t)],
        mail_parser::HeaderValue::TextList(l) => l.iter().map(|t| pm::norm_id(t)).collect(),
        _ => Vec::new(),
    }
}

fn addresses(a: Option<&mail_parser::Address<'_>>) -> Option<String> {
    let a = a?;
    let list: Vec<String> = a
        .iter()
        .map(|x| match (x.name(), x.address()) {
            (Some(n), Some(m)) => format!("{n} <{m}>"),
            (None, Some(m)) => m.to_string(),
            (Some(n), None) => n.to_string(),
            (None, None) => String::new(),
        })
        .filter(|s| !s.is_empty())
        .collect();
    (!list.is_empty()).then(|| list.join(", "))
}

fn head_of(m: &mail_parser::Message<'_>) -> Head {
    let mut refs = ids(m.in_reply_to());
    for r in ids(m.references()) {
        if !refs.contains(&r) {
            refs.push(r);
        }
    }
    Head {
        message_id: m.message_id().map(pm::norm_id).filter(|s| !s.is_empty()),
        refs: refs.into_iter().filter(|r| !r.is_empty()).collect(),
        subject: m.subject().map(str::to_string),
        from: addresses(m.from()),
        to: addresses(m.to()),
        cc: addresses(m.cc()),
        date: m.date().map(|d| d.to_rfc3339()),
    }
}

/// Parses a header (or a whole message).
pub fn parse_head(raw: &[u8]) -> Head {
    mail_parser::MessageParser::default().parse(raw).map(|m| head_of(&m)).unwrap_or_default()
}

/// An attachment of a mail as listed.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AttachmentInfo {
    /// position, for the download
    pub nr: u32,
    pub name: String,
    pub typ: String,
    pub groesse: usize,
}

/// A mail as shown: plain text only.
#[derive(Debug, Clone, Serialize)]
pub struct MailText {
    pub uid: u32,
    pub datum: Option<String>,
    pub von: Option<String>,
    pub an: Option<String>,
    pub cc: Option<String>,
    pub betreff: Option<String>,
    pub message_id: Option<String>,
    /// the text (an HTML-only mail: its text, tags removed)
    pub text: String,
    /// the mail had no plain text part, the text was made from HTML
    pub aus_html: bool,
    pub gekuerzt: bool,
    pub anhaenge: Vec<AttachmentInfo>,
}

fn content_type_of(p: &mail_parser::MessagePart<'_>) -> String {
    use mail_parser::MimeHeaders;
    p.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")).to_ascii_lowercase()).unwrap_or_else(|| "application/octet-stream".into())
}

fn attachment_label(p: &mail_parser::MessagePart<'_>, nr: u32) -> String {
    use mail_parser::MimeHeaders;
    let n = p.attachment_name().map(str::to_string).unwrap_or_else(|| format!("Anhang {}", nr + 1));
    // a file name only: no path, no control characters
    let n: String = n.rsplit(['/', '\\']).next().unwrap_or("").chars().filter(|c| !c.is_control()).collect();
    match n.trim().is_empty() {
        true => format!("Anhang {}", nr + 1),
        false => n.trim().to_string(),
    }
}

/// The text view of message `raw`.
pub fn text_of(uid: u32, raw: &[u8]) -> Result<MailText> {
    let m = mail_parser::MessageParser::default().parse(raw).ok_or_else(|| anyhow!("Mail #{uid} ist nicht lesbar"))?;
    let h = head_of(&m);
    let plain = m.text_bodies().any(|p| !p.is_text_html());
    let text = m.body_text(0).map(|t| t.into_owned()).unwrap_or_default();
    let gekuerzt = text.chars().count() > MAX_TEXT;
    let text: String = text.chars().take(MAX_TEXT).collect();
    let anhaenge = m
        .attachments()
        .enumerate()
        .map(|(i, p)| AttachmentInfo { nr: i as u32, name: attachment_label(p, i as u32), typ: content_type_of(p), groesse: p.contents().len() })
        .collect();
    Ok(MailText { uid, datum: h.date, von: h.from, an: h.to, cc: h.cc, betreff: h.subject, message_id: h.message_id, text, aus_html: !plain && m.text_body_count() > 0, gekuerzt, anhaenge })
}

/// Attachment `nr` of message `raw`: (file name, content type, bytes).
pub fn attachment_of(raw: &[u8], nr: u32) -> Result<(String, String, Vec<u8>)> {
    let m = mail_parser::MessageParser::default().parse(raw).ok_or_else(|| anyhow!("Mail ist nicht lesbar"))?;
    let p = m.attachment(nr).ok_or_else(|| crate::domain::not_found(format!("Anhang {} nicht gefunden", nr + 1)))?;
    Ok((attachment_label(p, nr), content_type_of(p), p.contents().to_vec()))
}

// ---------------------------------------------------------------------------
// Folder step
// ---------------------------------------------------------------------------

/// Where the project folders go on a server.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub delimiter: Option<String>,
    /// the personal namespace prefix (`INBOX.` on servers that keep every
    /// folder below INBOX), else empty
    pub prefix: String,
}

/// The layout of a server from its folder list: the delimiter of the first
/// folder that has one; the prefix `INBOX<delim>` when every folder besides
/// INBOX lies below INBOX (and there is at least one).
pub fn layout(folders: &[Folder]) -> Layout {
    let delimiter = folders.iter().find_map(|f| f.delimiter.clone()).filter(|d| !d.is_empty());
    let prefix = match &delimiter {
        Some(d) => {
            let below = format!("INBOX{d}");
            let others: Vec<&Folder> = folders.iter().filter(|f| !f.name.eq_ignore_ascii_case("INBOX")).collect();
            // byte-wise: folder names may hold any UTF-8 (no slicing inside a character)
            let under = |f: &&Folder| f.name.len() > below.len() && f.name.as_bytes()[..below.len()].eq_ignore_ascii_case(below.as_bytes());
            match !others.is_empty() && others.iter().all(under) {
                true => format!("{}{d}", others[0].name.get(..5).unwrap_or("INBOX")),
                false => String::new(),
            }
        }
        None => String::new(),
    };
    Layout { delimiter, prefix }
}

/// What the folder step did.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Exists,
    Created,
    Renamed { from: String },
}

/// The folder of a project after the step.
#[derive(Debug, Clone, PartialEq)]
pub struct Ensured {
    /// as shown (decoded, server's delimiter)
    pub display: String,
    /// as the server names it
    pub raw: String,
    pub action: Action,
}

/// The folder of project `pid` named `name` on a server with layout `l`:
/// (as shown, as the server names it). `own` appends ` (#<pid>)` (the plain
/// name belongs to someone else). The name is shortened until both fit their
/// columns ([`pm::ORDNER_MAX`], [`pm::POSTFACH_MAX`]).
pub fn folder_names(l: &Layout, name: &str, pid: i64, own: bool) -> Result<(String, String)> {
    let d = l.delimiter.as_deref();
    let mut base: Vec<char> = pm::segment(name, d, pid).chars().collect();
    let suffix = if own { format!(" (#{pid})") } else { String::new() };
    loop {
        let cut: String = base.iter().collect();
        let cut = cut.trim_end_matches(|c: char| c.is_whitespace() || c == '.');
        let seg = match (cut.is_empty(), own) {
            (true, false) => format!("Projekt {pid}"),
            (true, true) => format!("Projekt #{pid}"),
            (false, _) => format!("{cut}{suffix}"),
        };
        let display = format!("{}{}{seg}", pm::ROOT, d.unwrap_or("/"));
        let raw = format!("{}{}", l.prefix, crate::imaputf7::encode(&display));
        if raw.len() <= pm::POSTFACH_MAX && display.chars().count() <= pm::ORDNER_MAX {
            return Ok((display, raw));
        }
        if base.pop().is_none() {
            bail!("Projekt #{pid}: kein Ordnername passt (Präfix „{}“ zu lang)", l.prefix);
        }
    }
}

/// Makes sure the folder of project `pid` named `name` exists: nothing when
/// it does; renames `old_raw` (the folder of the old name) when that exists;
/// else creates it (and the root `Projekte`) and subscribes it. `taken`: the
/// folders other projects point to. A folder another project points to is
/// never renamed, and an existing folder that is not this project's is never
/// taken over: the project then gets `<Name> (#<pid>)`.
pub async fn ensure<S: Store>(s: &mut S, name: &str, pid: i64, old_raw: Option<&str>, taken: &[String]) -> Result<Ensured> {
    let fs = s.folders().await?;
    let l = layout(&fs);
    let exists = |n: &str| fs.iter().any(|f| f.name == n);
    let is_taken = |n: &str| taken.iter().any(|t| t == n);
    let (mut display, mut raw) = folder_names(&l, name, pid, false)?;
    if is_taken(&raw) || (exists(&raw) && old_raw != Some(raw.as_str())) {
        (display, raw) = folder_names(&l, name, pid, true)?;
        if is_taken(&raw) {
            bail!("Projekt #{pid}: der Ordner „{display}“ gehört einem anderen Projekt");
        }
    }
    let old_raw = old_raw.filter(|o| !is_taken(o));
    if exists(&raw) {
        if let Some(old) = old_raw.filter(|o| *o != raw && exists(o)) {
            let msg = format!("Projekt #{pid}: Ordner „{display}“ gibt es schon, der alte Ordner „{old}“ bleibt unverändert");
            tracing::warn!("{msg}");
        }
        return Ok(Ensured { display, raw, action: Action::Exists });
    }
    if let Some(old) = old_raw.filter(|o| *o != raw && exists(o)) {
        s.rename(old, &raw).await?;
        if let Err(e) = s.subscribe(&raw).await {
            tracing::warn!("Projekt #{pid}: {e:#}");
        }
        return Ok(Ensured { display, raw, action: Action::Renamed { from: old.to_string() } });
    }
    let root = format!("{}{}", l.prefix, crate::imaputf7::encode(pm::ROOT));
    if l.delimiter.is_some() && !exists(&root) {
        s.create(&root).await?;
        if let Err(e) = s.subscribe(&root).await {
            tracing::warn!("{e:#}");
        }
    }
    s.create(&raw).await?;
    if let Err(e) = s.subscribe(&raw).await {
        tracing::warn!("Projekt #{pid}: {e:#}");
    }
    Ok(Ensured { display, raw, action: Action::Created })
}

/// The folder step of project `pid` on an open store `s` of account `konto`;
/// records the outcome. The switch off: nothing.
pub async fn sync_with<S: Store>(db: &Db, s: &mut S, konto: &str, pid: i64) -> Result<State> {
    let st = pm::state_of(db, pid).await?;
    if !st.aktiv {
        return Ok(st);
    }
    let (_, name, _) = pm::project(db, pid).await?;
    // a folder of another account is not renamed here: it is created anew
    let old = st.postfach.as_deref().filter(|_| st.konto.as_deref().is_none_or(|k| k.eq_ignore_ascii_case(konto)));
    let taken = pm::taken_by_others(db, pid, konto).await?;
    let step = match ensure(s, &name, pid, old, &taken).await {
        Ok(e) => {
            match &e.action {
                Action::Created => tracing::info!("Mailordner „{}“ für Projekt #{pid} angelegt ({konto})", e.display),
                Action::Renamed { from } => tracing::info!("Mailordner „{from}“ von Projekt #{pid} in „{}“ umbenannt ({konto})", e.display),
                Action::Exists => {}
            }
            Step { ordner: Some(e.display), postfach: Some(e.raw), konto: Some(konto.to_string()), status: pm::OK, fehler: None }
        }
        Err(e) => {
            tracing::warn!("Mailordner von Projekt #{pid} „{name}“: {e:#}");
            Step { status: pm::FAILED, fehler: Some(format!("{e:#}")), ..Default::default() }
        }
    };
    pm::record(db, pid, &step).await?;
    pm::state_of(db, pid).await
}

/// The account for the project folders and its IMAP settings (password from
/// the elager.ini); None: no active account with IMAP.
pub async fn account(ctx: &Ctx) -> Result<Option<(MailAccount, crate::imap::Settings)>> {
    let list = mail_accounts::list(&ctx.db).await?;
    let Some(a) = mail_accounts::pick_imap(&list).cloned() else { return Ok(None) };
    let path = ctx.ini.clone();
    let b = a.clone();
    let s = tokio::task::spawn_blocking(move || -> Result<crate::imap::Settings> { crate::mail::account_imap(&b, &crate::settings::ElagerIni::load(path)?) }).await??;
    Ok(Some((a, s)))
}

/// The note when no account can hold the project folders.
pub const NO_ACCOUNT_NOTE: &str =
    "Kein aktives Mailkonto mit IMAP für die Projektordner (Zweck Projektordner, Antworten oder Allgemein, sonst das Standardkonto): Ordnerschritt übersprungen";

pub(crate) static SYNC: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn bounded<T>(what: &str, f: impl std::future::Future<Output = Result<T>>) -> Result<T> {
    match tokio::time::timeout(Duration::from_secs(TIMEOUT_SECS), f).await {
        Ok(r) => r,
        Err(_) => bail!("{what}: der IMAP-Server antwortet nicht (Zeitüberschreitung nach {TIMEOUT_SECS} s)"),
    }
}

/// The folder step of project `pid` now: creates or renames its folder when
/// the switch is on; records the outcome (no account, server down) and
/// returns the state. Errors only for the database.
pub async fn sync_now(ctx: &Ctx, pid: i64) -> Result<State> {
    let _g = SYNC.lock().await;
    let st = pm::state_of(&ctx.db, pid).await?;
    if !st.aktiv || !pm::available(&*ctx.db.schema().await) || ctx.db.readonly {
        return Ok(st);
    }
    match account(ctx).await {
        Ok(None) => {
            tracing::info!("Projekt #{pid}: {NO_ACCOUNT_NOTE}");
            pm::record(&ctx.db, pid, &Step { status: pm::NO_ACCOUNT, fehler: Some(NO_ACCOUNT_NOTE.into()), ..Default::default() }).await?;
        }
        Err(e) => {
            tracing::warn!("Mailordner von Projekt #{pid}: {e:#}");
            pm::record(&ctx.db, pid, &Step { status: pm::FAILED, fehler: Some(format!("{e:#}")), ..Default::default() }).await?;
        }
        Ok(Some((a, s))) => {
            let db = ctx.db.clone();
            let r = bounded("Mailordner", async {
                let mut store = Imap::connect(&s).await?;
                let r = sync_with(&db, &mut store, &a.kurzname, pid).await;
                store.logout().await;
                r
            })
            .await;
            if let Err(e) = r {
                tracing::warn!("Mailordner von Projekt #{pid}: {e:#}");
                pm::record(&ctx.db, pid, &Step { status: pm::FAILED, fehler: Some(format!("{e:#}")), ..Default::default() }).await?;
            }
        }
    }
    pm::state_of(&ctx.db, pid).await
}

/// [`sync_now`] in the background (after the caller's transaction); errors are logged.
pub fn spawn_sync(ctx: Ctx, pid: i64) {
    tokio::spawn(async move {
        if let Err(e) = sync_now(&ctx, pid).await {
            tracing::warn!("Mailordner von Projekt #{pid}: {e:#}");
        }
    });
}

// ---------------------------------------------------------------------------
// Sent copies
// ---------------------------------------------------------------------------

/// The [`crate::mail::Filer`] that files sent mails into project folders.
pub fn filer(ctx: Ctx) -> crate::mail::Filer {
    std::sync::Arc::new(move |f: crate::mail::Filing| {
        let ctx = ctx.clone();
        tokio::spawn(async move { file_sent(&ctx, f).await });
    })
}

/// Records the sent mail for each project with the switch on (replies are
/// matched against it even if the copy fails) and appends the copy.
pub async fn file_sent(ctx: &Ctx, f: crate::mail::Filing) {
    if !pm::available(&*ctx.db.schema().await) || ctx.db.readonly {
        return;
    }
    for pid in &f.projects {
        let pid = *pid;
        match pm::state_of(&ctx.db, pid).await {
            Ok(s) if s.aktiv => {}
            Ok(_) => continue,
            Err(e) => {
                tracing::warn!("Projekt #{pid}: {e:#}");
                continue;
            }
        }
        let n = pm::NewFiled { projekt_id: pid, art: pm::SENT, message_id: &f.message_id, beleg: Some(f.beleg), beleg_id: Some(f.beleg_id), betreff: Some(&f.subject), ..Default::default() };
        let id = match pm::claim(&ctx.db, &n).await {
            Ok((id, _)) => id,
            Err(e) => {
                tracing::warn!("{} nicht für Projekt #{pid} vermerkt: {e:#}", f.message_id);
                continue;
            }
        };
        let r = append_to_project(ctx, pid, &f.bytes).await;
        match &r {
            Ok(folder) => tracing::info!("{} im Mailordner „{folder}“ von Projekt #{pid} abgelegt", f.message_id),
            Err(e) => tracing::warn!("{} nicht im Mailordner von Projekt #{pid} abgelegt: {e:#}", f.message_id),
        }
        if let Err(e) = pm::finish(&ctx.db, id, r.err().map(|e| format!("{e:#}")).as_deref()).await {
            tracing::warn!("{e:#}");
        }
    }
}

async fn append_to_project(ctx: &Ctx, pid: i64, bytes: &[u8]) -> Result<String> {
    let st = sync_now(ctx, pid).await?;
    let (Some(pm::OK), Some(folder)) = (st.status.as_deref(), st.postfach.clone()) else {
        bail!("{}", st.fehler.unwrap_or_else(|| "Mailordner nicht angelegt".into()));
    };
    let (_, s) = account(ctx).await?.ok_or_else(|| anyhow!(NO_ACCOUNT_NOTE))?;
    bounded("Ablage", async {
        let mut store = Imap::connect(&s).await?;
        let r = store.append(&folder, bytes).await;
        store.logout().await;
        r
    })
    .await?;
    Ok(st.ordner.unwrap_or(folder))
}

// ---------------------------------------------------------------------------
// Replies
// ---------------------------------------------------------------------------

/// What a poll did.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Polled {
    /// replies moved into project folders
    pub verschoben: usize,
    /// replies that could not be moved (retried next time)
    pub fehler: usize,
}

/// IMAP date of a SEARCH (`1-Dec-2026`).
pub(crate) fn imap_date(d: chrono::NaiveDate) -> String {
    d.format("%-d-%b-%Y").to_string()
}

/// Moves `uid` of the selected folder to `to`: MOVE when the server can,
/// else COPY, \Deleted and UID EXPUNGE of that UID only (UIDPLUS); without
/// UIDPLUS the original stays flagged \Deleted (no EXPUNGE of other mails).
/// `copied`: the copy is there from an earlier poll, only the original is
/// removed. The error says whether the copy exists (never copy twice).
pub async fn move_one<S: Store>(s: &mut S, uid: u32, to: &str, copied: bool) -> std::result::Result<(), (bool, anyhow::Error)> {
    if !copied {
        if s.capable("MOVE").await.map_err(|e| (false, e))? {
            return s.uid_move(uid, to).await.map_err(|e| (false, e));
        }
        s.uid_copy(uid, to).await.map_err(|e| (false, e))?;
    }
    s.uid_mark_deleted(uid).await.map_err(|e| (true, e))?;
    if s.capable("UIDPLUS").await.map_err(|e| (true, e))? {
        s.uid_expunge(uid).await.map_err(|e| (true, e))?;
    }
    Ok(())
}

/// Looks into INBOX of `s` (account `konto`) for replies to recorded sent
/// mails and moves each into its project folder, once. A mail or project
/// that fails counts in `fehler` and is retried next time; it never stops
/// the others.
pub async fn match_replies<S: Store>(db: &Db, s: &mut S, konto: &str) -> Result<Polled> {
    let mut out = Polled::default();
    let sent = pm::sent_index(db).await?;
    if sent.is_empty() {
        return Ok(out);
    }
    s.select("INBOX", true).await?;
    let since = chrono::Local::now().date_naive() - chrono::Duration::days(SCAN_DAYS);
    // UNDELETED: originals flagged \Deleted (copied, no UIDPLUS) are done
    let mut uids = s.search(&format!("SINCE {} UNDELETED", imap_date(since))).await?;
    if uids.len() > MAX_SCAN {
        uids = uids.split_off(uids.len() - MAX_SCAN);
    }
    let active = pm::active(db).await?;
    // per project: its folder, or None after a failed folder step (not retried in this poll)
    let mut folders: HashMap<i64, Option<String>> = HashMap::new();
    for (uid, raw) in s.headers(&uids).await? {
        match reply_one(db, s, konto, uid, &raw, &sent, &active, &mut folders).await {
            Ok(true) => out.verschoben += 1,
            Ok(false) => {}
            Err(e) => {
                tracing::warn!("Antwort (UID {uid}) nicht verschoben: {e:#}");
                out.fehler += 1;
            }
        }
    }
    Ok(out)
}

/// One mail of [`match_replies`]: true when it was moved, false when it is
/// no reply to file (or filed before).
#[allow(clippy::too_many_arguments)]
async fn reply_one<S: Store>(
    db: &Db,
    s: &mut S,
    konto: &str,
    uid: u32,
    raw: &[u8],
    sent: &HashMap<String, pm::Filed>,
    active: &HashMap<i64, State>,
    folders: &mut HashMap<i64, Option<String>>,
) -> Result<bool> {
    let h = parse_head(raw);
    let Some(mid) = h.message_id.clone() else { return Ok(false) };
    let Some(orig) = h.refs.iter().find_map(|r| sent.get(r)) else { return Ok(false) };
    let pid = orig.projekt_id;
    // the switch off, or the project gone: the reply stays in INBOX
    let Some(state) = active.get(&pid) else { return Ok(false) };
    // moved once: never again (also when the user moved it back)
    let prev = pm::find(db, pm::REPLY, &mid).await?;
    if prev.as_ref().is_some_and(|f| f.status.as_deref() == Some(pm::OK)) {
        return Ok(false);
    }
    let folder = match folders.get(&pid) {
        Some(f) => f.clone(),
        None => {
            let st = match (state.status.as_deref(), &state.postfach) {
                (Some(pm::OK), Some(_)) if state.konto.as_deref().is_some_and(|k| k.eq_ignore_ascii_case(konto)) => Ok(state.clone()),
                _ => sync_with(db, s, konto, pid).await,
            };
            let f = match st {
                Ok(st) if st.status.as_deref() == Some(pm::OK) => st.postfach,
                Ok(_) => None,
                Err(e) => {
                    tracing::warn!("Mailordner von Projekt #{pid}: {e:#}");
                    None
                }
            };
            folders.insert(pid, f.clone());
            f
        }
    };
    let Some(folder) = folder else { bail!("Mailordner von Projekt #{pid} nicht bereit") };
    // copied by an earlier poll (original not removed then): only remove it now
    let copied = prev.as_ref().is_some_and(|f| f.projekt_id == pid && f.status.as_deref() == Some(pm::COPIED));
    let n = pm::NewFiled {
        projekt_id: pid,
        art: pm::REPLY,
        message_id: &mid,
        bezug: Some(&orig.message_id),
        beleg: orig.beleg.as_deref(),
        beleg_id: orig.beleg_id,
        betreff: h.subject.as_deref(),
        von: h.from.as_deref(),
    };
    let (id, _) = pm::claim(db, &n).await?;
    match move_one(s, uid, &folder, copied).await {
        Ok(()) => {
            pm::finish(db, id, None).await?;
            tracing::info!("Antwort {mid} ({}) in den Mailordner von Projekt #{pid} verschoben", h.subject.as_deref().unwrap_or(""));
            Ok(true)
        }
        Err((copied, e)) => {
            let status = if copied { pm::COPIED } else { pm::FAILED };
            pm::finish_as(db, id, status, Some(&format!("{e:#}"))).await?;
            Err(e)
        }
    }
}

/// One poll: replies of the account for the project folders, when replies
/// are switched on (purpose `antworten` or `projekte` with IMAP).
pub async fn poll_replies(ctx: &Ctx) -> Result<Polled> {
    if !pm::available(&*ctx.db.schema().await) || ctx.db.readonly {
        return Ok(Polled::default());
    }
    let list = mail_accounts::list(&ctx.db).await?;
    if !mail_accounts::replies_enabled(&list) || pm::sent_index(&ctx.db).await?.is_empty() {
        return Ok(Polled::default());
    }
    let Some((a, s)) = account(ctx).await? else { return Ok(Polled::default()) };
    let _g = SYNC.lock().await;
    let db = ctx.db.clone();
    match tokio::time::timeout(Duration::from_secs(TIMEOUT_SECS * 5), async {
        let mut store = Imap::connect(&s).await?;
        let r = match_replies(&db, &mut store, &a.kurzname).await;
        store.logout().await;
        r
    })
    .await
    {
        Ok(r) => r,
        Err(_) => bail!("Antworten abrufen: der IMAP-Server antwortet nicht (Zeitüberschreitung)"),
    }
}

/// The poll interval of the elager.ini (`[Mail] Antwortabruf`, minutes, 0 = off).
pub fn poll_minutes(ini: &crate::settings::ElagerIni) -> u64 {
    ini.get("Mail", "Antwortabruf").and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(DEFAULT_POLL_MINUTES)
}

/// Starts the reply poll (first run after one interval); the interval is
/// read anew before each run.
pub fn spawn_poller(ctx: Ctx) {
    tokio::spawn(async move {
        loop {
            let path = ctx.ini.clone();
            let mins = tokio::task::spawn_blocking(move || crate::settings::ElagerIni::load(path).map(|i| poll_minutes(&i)).unwrap_or(DEFAULT_POLL_MINUTES))
                .await
                .unwrap_or(DEFAULT_POLL_MINUTES);
            tokio::time::sleep(Duration::from_secs(60 * if mins == 0 { DEFAULT_POLL_MINUTES } else { mins })).await;
            if mins == 0 {
                continue;
            }
            match poll_replies(&ctx).await {
                Ok(p) if p == Polled::default() => {}
                Ok(p) => tracing::info!("Antworten abgerufen: {} verschoben, {} fehlgeschlagen", p.verschoben, p.fehler),
                Err(e) => tracing::warn!("Antworten abrufen: {e:#}"),
            }
            // incoming invoices (J2) in the same run
            match crate::incomingmail::poll(&ctx).await {
                Ok(f) if f.mails == 0 && f.fehler == 0 => {}
                Ok(f) => tracing::info!("Eingangsrechnungen abgerufen: {} Belege aus {} Mails, {} verschoben, {} fehlgeschlagen", f.erfasst, f.mails, f.verschoben, f.fehler),
                Err(e) => tracing::warn!("Eingangsrechnungen abrufen: {e:#}"),
            }
        }
    });
}

// ---------------------------------------------------------------------------
// The Mails tab
// ---------------------------------------------------------------------------

/// A mail of the project folder.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MailItem {
    pub uid: u32,
    pub datum: Option<String>,
    pub von: Option<String>,
    pub betreff: Option<String>,
    pub groesse: u32,
    pub anhaenge: Vec<String>,
    pub message_id: Option<String>,
    /// filed by ElagER: gesendet | antwort (None: put there by hand)
    pub art: Option<String>,
    /// the document of a filed mail: rechnung | angebot | bestellung
    pub beleg: Option<String>,
    pub beleg_id: Option<i64>,
}

/// The Mails tab of a project.
#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    pub mail: State,
    pub mails: Vec<MailItem>,
    /// more mails than listed
    pub weitere: bool,
    /// why nothing is listed (switch off, no account, folder missing, server down)
    pub hinweis: Option<String>,
}

/// The mails of folder `folder` (newest first), annotated with what ElagER filed.
pub async fn list_with<S: Store>(s: &mut S, folder: &str, filed: &[pm::Filed]) -> Result<(Vec<MailItem>, bool)> {
    s.select(folder, false).await?;
    let mut uids = s.search("ALL").await?;
    let more = uids.len() > MAX_LIST;
    if more {
        uids = uids.split_off(uids.len() - MAX_LIST);
    }
    let by_id: HashMap<&str, &pm::Filed> = filed.iter().map(|f| (f.message_id.as_str(), f)).collect();
    let mut out: Vec<MailItem> = s
        .summaries(&uids)
        .await?
        .into_iter()
        .map(|m| {
            let h = parse_head(&m.header);
            let f = h.message_id.as_deref().and_then(|id| by_id.get(id));
            MailItem {
                uid: m.uid,
                datum: h.date,
                von: h.from,
                betreff: h.subject,
                groesse: m.size,
                anhaenge: m.attachments,
                message_id: h.message_id.clone(),
                art: f.map(|f| f.art.clone()),
                beleg: f.and_then(|f| f.beleg.clone()),
                beleg_id: f.and_then(|f| f.beleg_id),
            }
        })
        .collect();
    out.sort_by(|a, b| b.uid.cmp(&a.uid));
    Ok((out, more))
}

/// The open folder of project `id`, or the note why there is none.
async fn folder_of(ctx: &Ctx, id: i64) -> Result<(State, std::result::Result<(String, crate::imap::Settings), String>)> {
    let (pid, _, _) = pm::project(&ctx.db, id).await?;
    let st = pm::state_of(&ctx.db, pid).await?;
    if !st.aktiv {
        return Ok((st, Err("Mail ist für dieses Projekt ausgeschaltet (Schalter „Mail“ im Projekt)".into())));
    }
    let Some(folder) = st.postfach.clone().filter(|_| st.status.as_deref() == Some(pm::OK)) else {
        let why = st.fehler.clone().unwrap_or_else(|| "Der Mailordner ist noch nicht angelegt".into());
        return Ok((st, Err(why)));
    };
    match account(ctx).await {
        Ok(Some((a, s))) if st.konto.as_deref().is_none_or(|k| k.eq_ignore_ascii_case(&a.kurzname)) => Ok((st, Ok((folder, s)))),
        Ok(Some((a, _))) => {
            let why = format!("Der Mailordner liegt im Mailkonto „{}“, die Projektordner jetzt im Konto „{}“: „Mailordner anlegen“ legt ihn dort an", st.konto.clone().unwrap_or_default(), a.kurzname);
            Ok((st, Err(why)))
        }
        Ok(None) => Ok((st, Err(NO_ACCOUNT_NOTE.into()))),
        Err(e) => Ok((st, Err(format!("{e:#}")))),
    }
}

/// The Mails tab of project `id`.
pub async fn list(ctx: &Ctx, id: i64) -> Result<Listing> {
    let (st, f) = folder_of(ctx, id).await?;
    let (folder, s) = match f {
        Ok(x) => x,
        Err(why) => return Ok(Listing { mail: st, mails: Vec::new(), weitere: false, hinweis: Some(why) }),
    };
    let filed = pm::filed(&ctx.db, st.projekt_id).await?;
    let r = bounded("Mails", async {
        let mut store = Imap::connect(&s).await?;
        let r = list_with(&mut store, &folder, &filed).await;
        store.logout().await;
        r
    })
    .await;
    Ok(match r {
        Ok((mails, weitere)) => Listing { mail: st, mails, weitere, hinweis: None },
        Err(e) => Listing { mail: st, mails: Vec::new(), weitere: false, hinweis: Some(format!("{e:#}")) },
    })
}

async fn fetch(ctx: &Ctx, id: i64, uid: u32) -> Result<Vec<u8>> {
    let (_, f) = folder_of(ctx, id).await?;
    let (folder, s) = f.map_err(crate::domain::invalid)?;
    bounded("Mail", async {
        let mut store = Imap::connect(&s).await?;
        let r = async {
            store.select(&folder, false).await?;
            store.message(uid).await
        }
        .await;
        store.logout().await;
        r
    })
    .await?
    .ok_or_else(|| crate::domain::not_found(format!("Mail {uid} nicht im Mailordner")))
}

/// Mail `uid` of the folder of project `id` as text.
pub async fn read(ctx: &Ctx, id: i64, uid: u32) -> Result<MailText> {
    text_of(uid, &fetch(ctx, id, uid).await?)
}

/// Attachment `nr` of mail `uid` of the folder of project `id`.
pub async fn attachment(ctx: &Ctx, id: i64, uid: u32, nr: u32) -> Result<(String, String, Vec<u8>)> {
    attachment_of(&fetch(ctx, id, uid).await?, nr)
}

#[cfg(test)]
#[path = "projectmail_tests.rs"]
pub(crate) mod tests;
