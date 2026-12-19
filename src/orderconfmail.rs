// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Fetching order confirmations of suppliers from the mailbox (the "AB
//! Abholer"); what happens with them: `domain::orderconf`.
//!
//! * Accounts: every active account with IMAP and the purpose
//!   `bestellungen`; when none has it, the account of the incoming invoices
//!   (`eingangsrechnungen`, `crate::incomingmail::account_of`).
//! * When: on demand (REST, MCP) and automatically after the invoice poll
//!   (`incomingmail::poll`, the run of `[Mail] Antwortabruf`); the invoice
//!   poll leaves the mails [`Classifier::is_ab`] recognises alone.
//! * Folders: the inbox of the account (`Ordner_Eingang`, else INBOX) and,
//!   on the account of the incoming invoices, also `ElageR/erfasst` (where
//!   the invoice poll put ABs before it learnt to leave them). Only read
//!   (EXAMINE, BODY.PEEK): no mail is ever moved; \Seen only after apply.
//!   The last [`SCAN_DAYS`] days, at most [`MAX_SCAN`] mails per folder,
//!   newest first; UIDs up to the last one looked at (per folder and
//!   UIDVALIDITY, in `elager_meta`) are skipped unless `alle`.
//! * A mail is looked at only when its sender maps to a supplier address
//!   (`orderconf::match_sender`) or it answers one of our purchase orders,
//!   and its subject does not name an invoice, shipping notice or newsletter
//!   (before the body is fetched); then it must look like an AB
//!   (`orderconf_parse::detect`; a reply also with a PDF). Known Message-IDs
//!   are skipped. A mail that fails is a note; the run goes on.
//! * Reading: the HTML part with its table cells (`html_to_text`), else the
//!   text part; when neither gives positions, the text of the PDF
//!   attachments (`datasheet_text`, in its child process). Head fields
//!   missing in the chosen source are taken from the others.
//! * `dry_run`: everything but storing.
//! * After an AB was applied, [`mark_read`] sets \Seen on its mail – only
//!   when folder, UIDVALIDITY, UID and Message-ID still fit.

use crate::db::Db;
use crate::domain::mail_accounts::{self, MailAccount};
use crate::domain::orderconf::{self as oc, Capture, Sender};
use crate::domain::orderconf_parse::{self as parse, Parsed};
use crate::domain::Actor;
use crate::mailapp::store::MailStore;
use crate::projectmail::{imap_date, parse_head, MAX_SCAN, SCAN_DAYS};
use anyhow::{anyhow, Result};
use rust_decimal::Decimal;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// The note when no account fits.
pub const NO_ACCOUNT: &str = "Kein aktives Mailkonto mit IMAP und Zweck „Bestellungen“ oder „Eingangsrechnungen“: Abruf übersprungen";

/// Headers fetched per request.
const CHUNK: usize = 100;

/// The accounts to look into.
pub fn accounts_of(list: &[MailAccount]) -> Vec<&MailAccount> {
    let mut v: Vec<&MailAccount> = list.iter().filter(|a| a.aktiv && !a.is_personal() && a.imap_server.is_some() && a.has_purpose(mail_accounts::BESTELLUNGEN)).collect();
    if v.is_empty() {
        v.extend(crate::incomingmail::account_of(list));
    }
    v
}

/// One AB found in a run.
#[derive(Debug, Clone, Serialize)]
pub struct Found {
    /// stored as (None: dry run)
    pub id: Option<i64>,
    pub konto: String,
    pub ordner: String,
    pub betreff: Option<String>,
    pub von: Option<String>,
    pub lieferant: String,
    pub adr_id: i64,
    pub erkannt: String,
    pub auftrag: Option<String>,
    pub bestellung_id: Option<i64>,
    pub positionen: usize,
    pub unklar: usize,
    pub summe: Option<Decimal>,
    pub versand: Option<Decimal>,
    pub zahlungsart: Option<String>,
    pub quelle: String,
    pub anhaenge: Vec<String>,
    pub hinweise: Vec<String>,
}

/// What a run did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Fetched {
    pub dry_run: bool,
    pub konten: Vec<String>,
    pub ordner: Vec<String>,
    /// mails looked at (headers)
    pub gesehen: usize,
    pub gefunden: Vec<Found>,
    /// stored now
    pub erfasst: usize,
    /// captured before (same Message-ID)
    pub schon_erfasst: usize,
    /// sender is no known supplier
    pub unbekannt: usize,
    /// from a supplier, but no order confirmation
    pub keine_ab: usize,
    /// mails that could not be read or stored (looked at again next run)
    pub fehler: usize,
    /// time used up: the rest follows in the next run
    pub unvollstaendig: bool,
    pub hinweise: Vec<String>,
}

/// The folder `ElageR/erfasst` of the invoice poll, if the server has it.
fn done_folder(list: &[crate::mailapp::store::FolderInfo]) -> Option<String> {
    list.iter()
        .find(|f| {
            let d = f.delimiter.as_deref().unwrap_or("/");
            let want = format!("{}{d}{}", crate::incomingmail::ROOT, crate::incomingmail::DONE);
            !f.noselect && (f.name == want || f.name.ends_with(&format!("{d}{want}")))
        })
        .map(|f| f.name.clone())
}

/// Text parts and PDF attachments of a mail.
struct Parts {
    subject: String,
    plain: Option<String>,
    html: Option<String>,
    files: Vec<String>,
    pdfs: Vec<(String, String, Vec<u8>)>,
}

fn parts_of(raw: &[u8]) -> Result<Parts> {
    use mail_parser::MimeHeaders;
    let m = mail_parser::MessageParser::default().parse(raw).ok_or_else(|| anyhow!("Mail ist nicht lesbar"))?;
    let plain = m.text_bodies().any(|p| !p.is_text_html()).then(|| m.body_text(0).map(|t| t.into_owned())).flatten();
    let html = m.html_bodies().any(|p| p.is_text_html()).then(|| m.body_html(0).map(|t| t.into_owned())).flatten();
    let mut files = Vec::new();
    let mut pdfs = Vec::new();
    for (i, p) in m.attachments().enumerate() {
        let name = p.attachment_name().unwrap_or("").to_string();
        let typ = p.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("")).to_ascii_lowercase()).unwrap_or_default();
        let name = if name.trim().is_empty() { format!("anhang-{}{}", i + 1, if typ.ends_with("pdf") { ".pdf" } else { "" }) } else { name };
        files.push(name.clone());
        let bytes = p.contents();
        if (typ == "application/pdf" || name.to_lowercase().ends_with(".pdf")) && !bytes.is_empty() && bytes.len() <= oc::MAX_ATTACHMENT {
            pdfs.push((name, "application/pdf".to_string(), bytes.to_vec()));
        }
    }
    Ok(Parts { subject: m.subject().unwrap_or("").to_string(), plain, html, files, pdfs })
}

/// Head fields missing in `p` taken from `other`.
fn fill(p: &mut Parsed, other: &Parsed) {
    macro_rules! take {
        ($($f:ident),*) => {$( if p.$f.is_none() { p.$f = other.$f.clone(); } )*};
    }
    take!(auftrag, bezug, datum, kunden_nr, versand, summe, zahlungsart, waehrung);
    if !p.netto && other.netto && p.positionen.is_empty() {
        p.netto = true;
    }
}

/// Time for reading one mail (PDF text in its child process included).
const READ_SECS: u64 = 60;
/// Time for one account in one run; mails not reached wait for the next run.
const ACCOUNT_SECS: u64 = 240;
/// Hard limit for one account (IMAP commands that hang).
const ACCOUNT_HARD_SECS: u64 = 300;

/// Reads the AB: (parsed, source, text read). The PDF text is read only when
/// the mail text gives no positions, and only for [`READ_SECS`].
async fn read(parts: &Parts, known: &[String]) -> (Parsed, String, String) {
    let subject = Some(parts.subject.as_str());
    let mut tries: Vec<(Parsed, &'static str, String)> = Vec::new();
    if let Some(h) = &parts.html {
        let t = parse::html_to_text(h);
        tries.push((parse::parse(subject, &t, known), "html", t));
    }
    if let Some(t) = &parts.plain {
        tries.push((parse::parse(subject, t, known), "text", t.clone()));
    }
    if !tries.iter().any(|(p, _, _)| !p.positionen.is_empty()) {
        for (name, typ, bytes) in &parts.pdfs {
            let ex = tokio::time::timeout(std::time::Duration::from_secs(READ_SECS), crate::domain::datasheet_text::extract_cached(bytes.clone(), typ, name, None)).await;
            match ex {
                Ok(Ok((ex, _))) if ex.error.is_none() => {
                    let t = ex.pages.join("\n");
                    tries.push((parse::parse(subject, &t, known), "pdf", t));
                }
                Ok(Ok((ex, _))) => tracing::info!("PDF „{name}“ der Auftragsbestätigung nicht lesbar: {}", ex.error.unwrap_or_default()),
                Ok(Err(e)) => tracing::info!("PDF „{name}“ der Auftragsbestätigung nicht lesbar: {e:#}"),
                Err(_) => tracing::info!("PDF „{name}“ der Auftragsbestätigung: Lesen nach {READ_SECS} s abgebrochen"),
            }
        }
    }
    if tries.is_empty() {
        tries.push((parse::parse(subject, "", known), "text", String::new()));
    }
    // the source with the most clear positions, then the most positions
    let best = (0..tries.len()).max_by_key(|i| (tries[*i].0.positionen.iter().filter(|l| !l.unklar).count(), tries[*i].0.positionen.len(), std::cmp::Reverse(*i))).unwrap_or(0);
    let (mut p, src, text) = tries.swap_remove(best);
    for (o, _, _) in &tries {
        fill(&mut p, o);
    }
    (p, src.to_string(), text)
}

/// What decides whether a mail is an AB, loaded once per run: the addresses
/// with their e-mails and web sites, the suppliers with open order lines and
/// the own addresses (all mail accounts, the company).
pub struct Classifier {
    keys: Vec<oc::AdrKeys>,
    open: HashSet<i64>,
    names: HashMap<i64, String>,
    own: HashSet<String>,
}

/// The supplier of a mail by its head.
pub enum Who {
    /// supplier found; with the purchase order the mail answers (ID, number)
    Supplier(Sender, Option<(i64, String)>),
    /// own address, unknown sender or none
    Unknown,
    /// several addresses fit (note)
    Ambiguous(String),
    Own,
}

impl Classifier {
    pub async fn load(db: &Db) -> Result<Classifier> {
        let keys = oc::address_keys(db).await?;
        let open = oc::suppliers_with_open_lines(db).await?;
        let names = keys.iter().map(|k| (k.adr_id, k.name.clone())).collect();
        let mut own: HashSet<String> = mail_accounts::list(db).await.unwrap_or_default().iter().map(|a| a.absender_email.trim().to_lowercase()).filter(|e| !e.is_empty()).collect();
        if db.schema().await.has_col("elager_firma", "Email") {
            for r in db.query("SELECT Email FROM elager_firma", &[]).await? {
                use crate::db::RowExt;
                if let Some(e) = r.text("email").and_then(|e| oc::email_of(&e)) {
                    own.insert(e);
                }
            }
        }
        Ok(Classifier { keys, open, names, own })
    }

    /// The supplier of a mail with head `head`.
    pub async fn who(&self, db: &Db, head: &crate::projectmail::Head) -> Result<Who> {
        let email = head.from.as_deref().and_then(oc::email_of);
        if email.as_ref().is_some_and(|e| self.own.contains(e)) {
            return Ok(Who::Own);
        }
        if let Some((po, nr, adr)) = oc::replied_po(db, &head.refs).await? {
            let s = Sender { adr_id: adr, name: self.names.get(&adr).cloned().unwrap_or_default(), erkannt: "antwort".into() };
            return Ok(Who::Supplier(s, Some((po, nr))));
        }
        let Some(e) = email else { return Ok(Who::Unknown) };
        Ok(match oc::match_sender(&e, &self.keys, &self.open) {
            Ok(Some(s)) => Who::Supplier(s, None),
            Ok(None) => Who::Unknown,
            Err(note) => Who::Ambiguous(note),
        })
    }

    /// Whether the whole mail `raw` is an AB of a known supplier (the invoice
    /// poll leaves such mails to the AB fetch).
    pub async fn is_ab(&self, db: &Db, raw: &[u8]) -> Result<bool> {
        let head = parse_head(raw);
        let reply = match self.who(db, &head).await? {
            Who::Supplier(_, po) => po.is_some(),
            _ => return Ok(false),
        };
        if !parse::subject_may_be_ab(head.subject.as_deref().unwrap_or("")) {
            return Ok(false);
        }
        let Ok(parts) = parts_of(raw) else { return Ok(false) };
        Ok(looks_like_ab(&parts, reply))
    }
}

/// Whether the mail with `parts` looks like an AB (a reply to our order also
/// with a PDF, unless it names another kind of mail).
fn looks_like_ab(parts: &Parts, reply: bool) -> bool {
    let text = parts.plain.clone().or_else(|| parts.html.as_deref().map(parse::html_to_text)).unwrap_or_default();
    let det = parse::detect_safe(&parts.subject, &text, &parts.files);
    det.is_ab() || (reply && !det.other && !parts.pdfs.is_empty())
}

/// `elager_meta.name` of the last UID looked at in `folder` of account `konto`.
fn mark_name(konto: i64, folder: &str) -> String {
    format!("ab_uid:{konto}:{}", &crate::domain::incoming::sha256(folder.as_bytes())[..16])
}

/// The last UID looked at in `folder` (only while UIDVALIDITY is the same).
async fn last_uid(db: &Db, name: &str, uidvalidity: u32) -> Result<u32> {
    if uidvalidity == 0 {
        return Ok(0);
    }
    let t = db.scalar("SELECT txt FROM elager_meta WHERE name = ?", &[crate::db::Value::Text(name.into())]).await?.to_text().unwrap_or_default();
    Ok(t.split_once(':').filter(|(v, _)| v.parse::<u32>().ok() == Some(uidvalidity)).and_then(|(_, u)| u.parse().ok()).unwrap_or(0))
}

async fn set_last_uid(db: &Db, name: &str, uidvalidity: u32, uid: u32) -> Result<()> {
    use crate::db::Value;
    let mut tx = db.begin("ElageR").await?;
    tx.execute("DELETE FROM elager_meta WHERE name = ?", &[Value::Text(name.into())]).await?;
    tx.execute("INSERT INTO elager_meta (name, val, txt) VALUES (?, 0, ?)", &[Value::Text(name.into()), Value::Text(format!("{uidvalidity}:{uid}"))]).await?;
    tx.commit().await
}

/// One run on an open store `s` of account `a`, added to `out`. `alle`:
/// also mails looked at in earlier runs.
pub async fn fetch_with<S: MailStore>(db: &Db, s: &mut S, a: &MailAccount, dry_run: bool, alle: bool, out: &mut Fetched) -> Result<()> {
    out.dry_run = dry_run;
    out.konten.push(a.kurzname.clone());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(ACCOUNT_SECS);
    let mut folders = vec![a.ordner_eingang.clone().filter(|f| !f.trim().is_empty()).unwrap_or_else(|| "INBOX".into())];
    if a.has_purpose(crate::incomingmail::PURPOSE) {
        if let Some(f) = done_folder(&s.folders().await?) {
            folders.push(f);
        }
    }
    let cls = Classifier::load(db).await?;
    let mut known_nrs: HashMap<i64, Vec<String>> = HashMap::new();
    let mut seen: HashSet<String> = HashSet::new();
    let actor = Actor::new(format!("imap:{}", a.kurzname));
    let since = chrono::Local::now().date_naive() - chrono::Duration::days(SCAN_DAYS);
    'folders: for folder in folders {
        let sel = match s.select(&folder, false).await {
            Ok(x) => x,
            Err(e) => {
                out.hinweise.push(format!("Ordner „{folder}“ von {}: {e:#}", a.kurzname));
                continue;
            }
        };
        out.ordner.push(folder.clone());
        let mark = a.id.map(|k| mark_name(k, &folder));
        let from = match (&mark, alle) {
            (Some(m), false) => last_uid(db, m, sel.uidvalidity).await?,
            _ => 0,
        };
        let mut uids: Vec<u32> = s.search(&format!("SINCE {} UNDELETED", imap_date(since))).await?.into_iter().filter(|u| *u > from).collect();
        uids.sort_unstable();
        if uids.len() > MAX_SCAN {
            uids = uids.split_off(uids.len() - MAX_SCAN);
        }
        let top = uids.last().copied();
        // UIDs not done (error or not reached): the mark stays below them
        let mut pending: std::collections::BTreeSet<u32> = uids.iter().copied().collect();
        // newest first: a long run reaches the recent confirmations first
        uids.reverse();
        for chunk in uids.chunks(CHUNK) {
            let mut heads = s.fetch_headers(chunk).await?;
            heads.sort_by_key(|x| std::cmp::Reverse(x.uid));
            for h in heads {
                if std::time::Instant::now() > deadline {
                    out.hinweise.push(format!("Mailkonto {}: Zeit für diesen Abruf aufgebraucht, der Rest folgt beim nächsten Abruf", a.kurzname));
                    out.unvollstaendig = true;
                    save_mark(db, mark.as_deref(), dry_run, sel.uidvalidity, from, top, &pending).await;
                    break 'folders;
                }
                out.gesehen += 1;
                let head = parse_head(&h.header);
                let mid = head.message_id.clone().unwrap_or_else(|| format!("sha256:{}@elager", crate::domain::incoming::sha256(&h.header)));
                let key = oc::mail_key(&mid);
                if !seen.insert(key.clone()) {
                    pending.remove(&h.uid);
                    continue;
                }
                match look_at(db, s, a, &cls, &mut known_nrs, &actor, &folder, &sel, &h, &head, &mid, &key, dry_run, out).await {
                    Ok(()) => {
                        pending.remove(&h.uid);
                    }
                    Err(e) => {
                        // one mail never stops the run; it is looked at again next time
                        tracing::warn!("Auftragsbestätigung aus Mail {mid} (UID {}): {e:#}", h.uid);
                        out.hinweise.push(format!("Mail „{}“ ({mid}): {e:#}", head.subject.as_deref().unwrap_or("")));
                        out.fehler += 1;
                    }
                }
            }
        }
        save_mark(db, mark.as_deref(), dry_run, sel.uidvalidity, from, top, &pending).await;
    }
    Ok(())
}

/// Remembers the last UID up to which every mail of the folder was looked at.
async fn save_mark(db: &Db, mark: Option<&str>, dry_run: bool, uidvalidity: u32, from: u32, top: Option<u32>, pending: &std::collections::BTreeSet<u32>) {
    let (Some(m), false, Some(top)) = (mark, dry_run || uidvalidity == 0 || db.readonly, top) else { return };
    let upto = match pending.first() {
        Some(p) => p.saturating_sub(1),
        None => top,
    };
    if upto > from {
        if let Err(e) = set_last_uid(db, m, uidvalidity, upto).await {
            tracing::warn!("Auftragsbestätigungen: Stand von {m} nicht gespeichert: {e:#}");
        }
    }
}

/// One mail: is it a new AB of a supplier? Then read and store it.
#[allow(clippy::too_many_arguments)]
async fn look_at<S: MailStore>(
    db: &Db,
    s: &mut S,
    a: &MailAccount,
    cls: &Classifier,
    known_nrs: &mut HashMap<i64, Vec<String>>,
    actor: &Actor,
    folder: &str,
    sel: &crate::mailapp::store::Selected,
    h: &crate::mailapp::store::HeaderItem,
    head: &crate::projectmail::Head,
    mid: &str,
    key: &str,
    dry_run: bool,
    out: &mut Fetched,
) -> Result<()> {
    if oc::known(db, key).await? {
        out.schon_erfasst += 1;
        return Ok(());
    }
    let (sender, reply) = match cls.who(db, head).await? {
        Who::Supplier(s, po) => (s, po),
        Who::Own => return Ok(()),
        Who::Unknown => {
            out.unbekannt += 1;
            return Ok(());
        }
        Who::Ambiguous(note) => {
            out.hinweise.push(note);
            out.unbekannt += 1;
            return Ok(());
        }
    };
    // invoices, shipping notices, newsletters: not even fetched
    if !parse::subject_may_be_ab(head.subject.as_deref().unwrap_or("")) {
        out.keine_ab += 1;
        return Ok(());
    }
    let Some(raw) = s.fetch_message(h.uid).await? else { return Ok(()) };
    let parts = parts_of(&raw)?;
    if !looks_like_ab(&parts, reply.is_some()) {
        out.keine_ab += 1;
        return Ok(());
    }
    if let std::collections::hash_map::Entry::Vacant(e) = known_nrs.entry(sender.adr_id) {
        e.insert(oc::known_numbers(db, sender.adr_id).await?);
    }
    let (parsed, quelle, text) = read(&parts, &known_nrs[&sender.adr_id]).await;
    let c = Capture {
        message_id: mid.to_string(),
        konto_id: a.id,
        konto: a.kurzname.clone(),
        ordner: folder.to_string(),
        uid: h.uid,
        uidvalidity: sel.uidvalidity,
        betreff: head.subject.clone(),
        von: head.from.clone(),
        mail_datum: head.date.clone(),
        lieferant: sender,
        bestellung_id: reply.as_ref().map(|r| r.0),
        parsed,
        quelle,
        text,
        anhang_namen: parts.pdfs.iter().map(|p| p.0.clone()).collect(),
        anhaenge: parts.pdfs,
    };
    let id = match dry_run {
        true => None,
        false => match oc::store(db, actor, &c).await? {
            Some(id) => {
                out.erfasst += 1;
                Some(id)
            }
            None => {
                out.schon_erfasst += 1;
                return Ok(());
            }
        },
    };
    out.gefunden.push(Found {
        id,
        konto: a.kurzname.clone(),
        ordner: folder.to_string(),
        betreff: c.betreff.clone(),
        von: c.von.clone(),
        lieferant: c.lieferant.name.clone(),
        adr_id: c.lieferant.adr_id,
        erkannt: c.lieferant.erkannt.clone(),
        auftrag: c.parsed.auftrag.clone(),
        bestellung_id: c.bestellung_id,
        positionen: c.parsed.positionen.len(),
        unklar: c.parsed.positionen.iter().filter(|l| l.unklar).count(),
        summe: c.parsed.summe,
        versand: c.parsed.versand,
        zahlungsart: c.parsed.zahlungsart.clone(),
        quelle: c.quelle.clone(),
        anhaenge: c.anhang_namen.clone(),
        hinweise: c.parsed.hinweise.clone(),
    });
    Ok(())
}

/// Fetches from every account that fits (REST, MCP).
pub async fn run(st: &crate::api::AppState, dry_run: bool, alle: bool) -> Result<Fetched> {
    run_with(&st.db, &st.elager_ini, dry_run, alle).await
}

/// Fetches from every account that fits, with the elager.ini at `ini` (also
/// the automatic run with the invoice poll).
pub async fn run_with(db: &Db, ini: &std::path::Path, dry_run: bool, alle: bool) -> Result<Fetched> {
    if !oc::available(&*db.schema().await) {
        return Err(crate::domain::conflict("Auftragsbestätigungen fehlen (ElagER-Erweiterung v44): ElagER einmal mit beschreibbarer Datenbank starten"));
    }
    if db.readonly && !dry_run {
        return Err(crate::domain::conflict("Die Datenbank ist schreibgeschützt: nur dry_run möglich"));
    }
    let list = mail_accounts::list(db).await?;
    let accounts: Vec<MailAccount> = accounts_of(&list).into_iter().cloned().collect();
    let mut out = Fetched { dry_run, ..Default::default() };
    if accounts.is_empty() {
        out.hinweise.push(NO_ACCOUNT.into());
        return Ok(out);
    }
    let path = ini.to_path_buf();
    let ini = tokio::task::spawn_blocking(move || crate::settings::ElagerIni::load(path)).await??;
    for a in accounts {
        let r = async {
            let settings = crate::mail::account_imap(&a, &ini)?;
            let id = a.id.ok_or_else(|| anyhow!("Mailkonto ohne ID"))?;
            let mut lease = crate::mailapp::imapstore::checkout(id, &settings).await?;
            let mut part = Fetched::default();
            match tokio::time::timeout(std::time::Duration::from_secs(ACCOUNT_HARD_SECS), fetch_with(db, &mut *lease, &a, dry_run, alle, &mut part)).await {
                Ok(Ok(())) => {
                    lease.release();
                    Ok(part)
                }
                Ok(Err(e)) => Err(e),
                Err(_) => Err(anyhow!("IMAP-Server {} antwortet nicht (Zeitüberschreitung nach {ACCOUNT_HARD_SECS} s)", settings.host)),
            }
        }
        .await;
        match r {
            Ok(p) => {
                out.konten.extend(p.konten);
                out.ordner.extend(p.ordner);
                out.gesehen += p.gesehen;
                out.gefunden.extend(p.gefunden);
                out.erfasst += p.erfasst;
                out.schon_erfasst += p.schon_erfasst;
                out.unbekannt += p.unbekannt;
                out.keine_ab += p.keine_ab;
                out.fehler += p.fehler;
                out.unvollstaendig |= p.unvollstaendig;
                out.hinweise.extend(p.hinweise);
            }
            Err(e) => out.hinweise.push(format!("Mailkonto {}: {e:#}", a.kurzname)),
        }
    }
    Ok(out)
}

/// Sets \Seen on the mail of `r` on store `s` – only when folder, UIDVALIDITY,
/// UID and Message-ID still fit (the mail may have been moved meanwhile).
pub async fn mark_read_with<S: MailStore>(s: &mut S, r: &oc::MailRef) -> Result<bool> {
    let (Some(folder), Some(uid), Some(v)) = (r.ordner.as_deref(), r.uid, r.uidvalidity) else { return Ok(false) };
    // without UIDVALIDITY (0: the server gave none) a UID proves nothing
    if v == 0 {
        return Ok(false);
    }
    let sel = s.select(folder, true).await?;
    if sel.uidvalidity == 0 || sel.uidvalidity != v {
        return Ok(false);
    }
    let Some(h) = s.fetch_headers(&[uid]).await?.into_iter().next() else { return Ok(false) };
    let mid = parse_head(&h.header).message_id;
    let want = r.message_id.as_deref().map(crate::domain::projectmail::norm_id);
    if want.is_some() && mid.as_deref().map(crate::domain::projectmail::norm_id) != want {
        return Ok(false);
    }
    s.store_flags(&[uid], true, "\\Seen").await?;
    Ok(true)
}

/// After applying AB `id`: its mail marked read. Never an error: the note says what failed.
pub async fn mark_read(st: &crate::api::AppState, id: i64) -> Option<String> {
    let r = match oc::mail_ref(&st.db, id).await {
        Ok(r) => r,
        Err(e) => return Some(format!("{e:#}")),
    };
    let Some(kid) = r.konto_id else { return Some("Mailkonto unbekannt: Mail nicht als gelesen markiert".into()) };
    let a = match mail_accounts::get(&st.db, kid).await {
        Ok(a) => a,
        Err(e) => return Some(format!("Mailkonto #{kid}: {e:#}")),
    };
    let r2 = r.clone();
    match crate::mailapp::with_store(st, &a, move |s| Box::pin(async move { mark_read_with(s, &r2).await })).await {
        Ok(true) => {
            if let Err(e) = oc::set_read(&st.db, id).await {
                tracing::warn!("Auftragsbestätigung #{id}: gelesen nicht vermerkt: {e:#}");
            }
            None
        }
        Ok(false) => Some("Die Mail liegt nicht mehr am selben Platz: nicht als gelesen markiert".into()),
        Err(e) => Some(format!("Mail nicht als gelesen markiert: {e:#}")),
    }
}

#[cfg(test)]
#[path = "orderconfmail_tests.rs"]
mod tests;
