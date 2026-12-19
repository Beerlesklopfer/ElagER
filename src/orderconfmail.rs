// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Fetching order confirmations of suppliers from the mailbox (the "AB
//! Abholer"); what happens with them: `domain::orderconf`.
//!
//! * Accounts: every active account with IMAP and the purpose
//!   `bestellungen`; when none has it, the account of the incoming invoices
//!   (`eingangsrechnungen`, `crate::incomingmail::account_of`).
//! * Folders: the inbox of the account (`Ordner_Eingang`, else INBOX) and,
//!   on the account of the incoming invoices, also `ElageR/erfasst`: the
//!   invoice poll moves every mail with a PDF there, an AB with its PDF too.
//!   Only read (EXAMINE, BODY.PEEK): no mail is moved, flagged or marked read
//!   by the fetch. The last [`SCAN_DAYS`] days, at most [`MAX_SCAN`] mails
//!   per folder.
//! * A mail is looked at only when its sender maps to a supplier address
//!   (`orderconf::match_sender`) or it answers one of our purchase orders;
//!   then it must look like an AB (`orderconf_parse::detect`; a reply also
//!   with a PDF or positions). Known Message-IDs are skipped before the body
//!   is fetched.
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
    let mut v: Vec<&MailAccount> = list.iter().filter(|a| a.aktiv && a.imap_server.is_some() && a.has_purpose(mail_accounts::BESTELLUNGEN)).collect();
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

/// Reads the AB: (parsed, source, text read).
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
            match crate::domain::datasheet_text::extract_cached(bytes.clone(), typ, name, None).await {
                Ok((ex, _)) if ex.error.is_none() => {
                    let t = ex.pages.join("\n");
                    tries.push((parse::parse(subject, &t, known), "pdf", t));
                }
                Ok((ex, _)) => tracing::info!("PDF „{name}“ der Auftragsbestätigung nicht lesbar: {}", ex.error.unwrap_or_default()),
                Err(e) => tracing::info!("PDF „{name}“ der Auftragsbestätigung nicht lesbar: {e:#}"),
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

/// One run on an open store `s` of account `a`, added to `out`.
pub async fn fetch_with<S: MailStore>(db: &Db, s: &mut S, a: &MailAccount, dry_run: bool, out: &mut Fetched) -> Result<()> {
    out.dry_run = dry_run;
    out.konten.push(a.kurzname.clone());
    let own: HashSet<String> = [Some(a.absender_email.to_lowercase())].into_iter().flatten().filter(|e| !e.is_empty()).collect();
    let mut folders = vec![a.ordner_eingang.clone().filter(|f| !f.trim().is_empty()).unwrap_or_else(|| "INBOX".into())];
    if a.has_purpose(crate::incomingmail::PURPOSE) {
        if let Some(f) = done_folder(&s.folders().await?) {
            folders.push(f);
        }
    }
    let keys = oc::address_keys(db).await?;
    let open = oc::suppliers_with_open_lines(db).await?;
    let names: HashMap<i64, String> = keys.iter().map(|k| (k.adr_id, k.name.clone())).collect();
    let mut known_nrs: HashMap<i64, Vec<String>> = HashMap::new();
    let mut seen: HashSet<String> = HashSet::new();
    let actor = Actor::new(format!("imap:{}", a.kurzname));
    let since = chrono::Local::now().date_naive() - chrono::Duration::days(SCAN_DAYS);
    for folder in folders {
        let sel = match s.select(&folder, false).await {
            Ok(x) => x,
            Err(e) => {
                out.hinweise.push(format!("Ordner „{folder}“ von {}: {e:#}", a.kurzname));
                continue;
            }
        };
        out.ordner.push(folder.clone());
        let mut uids = s.search(&format!("SINCE {} UNDELETED", imap_date(since))).await?;
        uids.sort_unstable();
        if uids.len() > MAX_SCAN {
            uids = uids.split_off(uids.len() - MAX_SCAN);
        }
        for chunk in uids.chunks(CHUNK) {
            let heads = s.fetch_headers(chunk).await?;
            for h in heads {
                out.gesehen += 1;
                let head = parse_head(&h.header);
                let mid = head.message_id.clone().unwrap_or_else(|| format!("sha256:{}@elager", crate::domain::incoming::sha256(&h.header)));
                let key = oc::mail_key(&mid);
                if !seen.insert(key.clone()) {
                    continue;
                }
                if oc::known(db, &key).await? {
                    out.schon_erfasst += 1;
                    continue;
                }
                let email = head.from.as_deref().and_then(oc::email_of);
                if email.as_ref().is_some_and(|e| own.contains(e)) {
                    continue;
                }
                let reply = oc::replied_po(db, &head.refs).await?;
                let sender = match (&reply, email.as_deref()) {
                    (Some((_, _, adr)), _) => Sender { adr_id: *adr, name: names.get(adr).cloned().unwrap_or_default(), erkannt: "antwort".into() },
                    (None, Some(e)) => match oc::match_sender(e, &keys, &open) {
                        Ok(Some(x)) => x,
                        Ok(None) => {
                            out.unbekannt += 1;
                            continue;
                        }
                        Err(note) => {
                            out.hinweise.push(note);
                            out.unbekannt += 1;
                            continue;
                        }
                    },
                    (None, None) => {
                        out.unbekannt += 1;
                        continue;
                    }
                };
                let Some(raw) = s.fetch_message(h.uid).await? else { continue };
                let parts = match parts_of(&raw) {
                    Ok(p) => p,
                    Err(e) => {
                        out.hinweise.push(format!("Mail {mid}: {e:#}"));
                        continue;
                    }
                };
                let text_for_detect = parts.plain.clone().or_else(|| parts.html.as_deref().map(parse::html_to_text)).unwrap_or_default();
                let det = parse::detect_safe(&parts.subject, &text_for_detect, &parts.files);
                if !det.is_ab() && !(reply.is_some() && !det.other && !parts.pdfs.is_empty()) {
                    out.keine_ab += 1;
                    continue;
                }
                if !known_nrs.contains_key(&sender.adr_id) {
                    known_nrs.insert(sender.adr_id, oc::known_numbers(db, sender.adr_id).await?);
                }
                let (parsed, quelle, text) = read(&parts, &known_nrs[&sender.adr_id]).await;
                let c = Capture {
                    message_id: mid.clone(),
                    konto_id: a.id,
                    konto: a.kurzname.clone(),
                    ordner: folder.clone(),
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
                    false => match oc::store(db, &actor, &c).await? {
                        Some(id) => {
                            out.erfasst += 1;
                            Some(id)
                        }
                        None => {
                            out.schon_erfasst += 1;
                            continue;
                        }
                    },
                };
                out.gefunden.push(Found {
                    id,
                    konto: a.kurzname.clone(),
                    ordner: folder.clone(),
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
            }
        }
    }
    Ok(())
}

/// Fetches from every account that fits (REST, MCP).
pub async fn run(st: &crate::api::AppState, dry_run: bool) -> Result<Fetched> {
    let db = st.db.clone();
    if !oc::available(&*db.schema().await) {
        return Err(crate::domain::conflict("Auftragsbestätigungen fehlen (ElageR-Erweiterung v44): ElageR einmal mit beschreibbarer Datenbank starten"));
    }
    if db.readonly && !dry_run {
        return Err(crate::domain::conflict("Die Datenbank ist schreibgeschützt: nur dry_run möglich"));
    }
    let list = mail_accounts::list(&db).await?;
    let accounts: Vec<MailAccount> = accounts_of(&list).into_iter().cloned().collect();
    let mut out = Fetched { dry_run, ..Default::default() };
    if accounts.is_empty() {
        out.hinweise.push(NO_ACCOUNT.into());
        return Ok(out);
    }
    for a in accounts {
        let (db2, a2) = (db.clone(), a.clone());
        let r = crate::mailapp::with_store(st, &a, move |s| {
            Box::pin(async move {
                let mut part = Fetched::default();
                fetch_with(&db2, s, &a2, dry_run, &mut part).await.map(|_| part)
            })
        })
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
    let sel = s.select(folder, true).await?;
    if sel.uidvalidity != v {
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
