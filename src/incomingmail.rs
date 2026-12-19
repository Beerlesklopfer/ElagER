// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Incoming invoices by mail (J2): the account with the purpose
//! `eingangsrechnungen` (active, with IMAP; no fallback to another account)
//! is looked into in the same run as the reply poll (`projectmail`,
//! `[Mail] Antwortabruf`) and on demand (REST, button in the GUI).
//!
//! * Every mail of its inbox folder (`Ordner_Eingang`, else INBOX; the last
//!   30 days, not flagged \Deleted) with a PDF or XML attachment gives one
//!   incoming document per such attachment: status `neu`, source `imap`
//!   with Message-ID, attachment number, account and folder, prefilled from
//!   the e-invoice like an upload. Nothing is booked.
//! * Idempotent, also after a crash: the documents of a mail and its row in
//!   `elager_eingang_mail` go in in one transaction; a mail whose documents
//!   exist is never captured again (unique Message-ID + attachment).
//! * Then the mail is moved into `ElageR/erfasst` (created when missing) –
//!   or into the project folder when its documents name a purchase order of
//!   exactly one project whose mail switch is on. Two steps like the reply
//!   poll: MOVE, else COPY + \Deleted + UID EXPUNGE of that UID only (only
//!   with UIDPLUS; without it the original stays flagged \Deleted, never an
//!   EXPUNGE). A copy made before a failure is recorded (`kopiert`) and never
//!   made twice.
//! * Own documents are skipped (J3, review #191): an attachment whose seller
//!   is the own company (same VAT id as `elager_firma`, or the IBAN of an own
//!   bank account), or whose SHA-256 equals the PDF of an own invoice, credit
//!   note, offer or purchase order (e.g. the BCC copy of an own invoice), or
//!   whose seller has the own tax number (a small business has no VAT id).
//!   A copy of an own outgoing mail is skipped as a whole (FiBu-Nachzug,
//!   19.12.2026; case RE2026-0002 → EB2026-0001): sent from the exact address
//!   of an own mail account and not addressed (To/Cc) to the invoice account.
//!   Otherwise the sender decides nothing: a supplier invoice forwarded from
//!   an own address, or a scan the office scanner sends to the invoice
//!   account as an own address, is captured. A mail with only own documents gets a row with
//!   status `uebersprungen` and the reason, no document, and stays in the
//!   inbox; [`retry`] lets it be looked at again.
//! * Scans (a PDF without text layer, a picture) are read by the AI when
//!   `[KI] Belege=1` (`crate::belegocr`): prefill only, within
//!   `belegocr::RUN_BUDGET` per run; a failure is a note in the remark.
//! * Order confirmations of suppliers (`orderconfmail::Classifier`: sender
//!   is a supplier or the mail answers an own purchase order, and it looks
//!   like an AB) are left alone: no incoming document, no move; a row with
//!   status `ab` keeps the poll from looking at them again. [`poll`] then runs
//!   the AB fetch (`orderconfmail::run_with`), which stores them.

use crate::db::Db;
use crate::domain::incoming::{self, Form, MailSource, NewFile};
use crate::domain::mail_accounts::{self, MailAccount};
use crate::domain::projectmail as pm;
use crate::domain::Actor;
use crate::db::ddl_incoming::MAIL_TABLE;
use crate::projectmail::{imap_date, layout, move_one, parse_head, Ctx, Imap, Store, MAX_SCAN, SCAN_DAYS, SYNC, TIMEOUT_SECS};
use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::time::Duration;

/// The purpose of the account.
pub const PURPOSE: &str = "eingangsrechnungen";
/// The folder for captured mails (below the personal namespace).
pub const ROOT: &str = "ElageR";
pub const DONE: &str = "erfasst";

/// Status of a mail in `elager_eingang_mail` (besides `offen`).
const OPEN: &str = "offen";
const COPIED: &str = "kopiert";
const OK: &str = "ok";
const FAILED: &str = "fehler";
/// only own documents: no incoming document (J3)
pub const SKIPPED: &str = "uebersprungen";
/// an order confirmation of a supplier: left to the AB fetch (`crate::orderconfmail`),
/// no incoming document, not moved
pub const ORDER_CONF: &str = "ab";
/// asked to look again ([`retry`]): the next run reads the mail as new, without
/// the own-copy check ([`Own::own_copy`]); its row gives way to the result
pub const RETRY: &str = "erneut";

/// Attachments larger than this are skipped (with a note in the log).
const MAX_ATTACHMENT: usize = incoming::MAX_FILE;

/// What a run did.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Fetched {
    /// mails looked at (with a PDF/XML attachment)
    pub mails: usize,
    /// incoming documents captured
    pub erfasst: usize,
    /// mails moved away
    pub verschoben: usize,
    /// mails whose capture or move failed in this run
    pub fehler: usize,
    /// mails left in the inbox without a document (see [`problems`])
    pub zu_pruefen: usize,
    /// mails with only own documents, not captured (status `uebersprungen`)
    pub uebersprungen: usize,
    /// order confirmations of suppliers: no incoming document, left in the inbox (status `ab`)
    pub auftragsbestaetigungen: usize,
    /// the AB fetch in the same run (`crate::orderconfmail`): stored, notes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ab_abruf: Option<AbRun>,
    /// no account with the purpose
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hinweis: Option<String>,
}

/// The note when no account has the purpose.
pub const NO_ACCOUNT: &str = "Kein aktives Mailkonto mit IMAP und Zweck „Eingangsrechnungen“: Abruf übersprungen";

/// The account for incoming invoices: active, with IMAP and the purpose.
pub fn account_of(list: &[MailAccount]) -> Option<&MailAccount> {
    list.iter().filter(|a| a.aktiv && !a.is_personal() && a.imap_server.is_some() && a.has_purpose(PURPOSE)).min_by_key(|a| (!a.standard, a.id.unwrap_or(i64::MAX)))
}

fn wanted(name: &str, typ: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".pdf") || n.ends_with(".xml") || typ == "application/pdf" || typ == "application/xml" || typ == "text/xml"
}

/// The PDF and XML attachments of `raw`.
#[derive(Debug, Default)]
struct Attachments {
    /// (number, name, bytes)
    taken: Vec<(i64, String, Vec<u8>)>,
    /// why a wanted attachment was not taken (empty, too large)
    skipped: Vec<String>,
}

fn attachments(raw: &[u8]) -> Result<Attachments> {
    use mail_parser::MimeHeaders;
    let m = mail_parser::MessageParser::default().parse(raw).ok_or_else(|| anyhow!("Mail ist nicht lesbar"))?;
    let mut out = Attachments::default();
    for (i, p) in m.attachments().enumerate() {
        let name = p.attachment_name().unwrap_or("").to_string();
        let typ = p.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("")).to_ascii_lowercase()).unwrap_or_default();
        if !wanted(&name, &typ) {
            continue;
        }
        let name = if name.trim().is_empty() { format!("anhang-{}.{}", i + 1, if typ.ends_with("pdf") { "pdf" } else { "xml" }) } else { name };
        let bytes = p.contents();
        if bytes.is_empty() {
            out.skipped.push(format!("Anhang „{name}“ ist leer"));
            continue;
        }
        if bytes.len() > MAX_ATTACHMENT {
            out.skipped.push(format!("Anhang „{name}“ ist zu groß ({} MB, höchstens {} MB)", bytes.len() >> 20, MAX_ATTACHMENT >> 20));
            continue;
        }
        out.taken.push((i as i64, name, bytes.to_vec()));
    }
    Ok(out)
}

/// The keys of a mail: SHA-256 of its Message-ID and of its content (the
/// hashes of the attachments taken, else the whole mail). The same
/// Message-ID with another content is another mail (captured anew, with a
/// note).
fn keys(mid: &str, raw: &[u8], taken: &[(i64, String, Vec<u8>)]) -> (String, String) {
    let content = match taken.is_empty() {
        true => incoming::sha256(raw),
        false => incoming::sha256(taken.iter().map(|(nr, _, b)| format!("{nr}:{}\n", incoming::sha256(b))).collect::<String>().as_bytes()),
    };
    (incoming::sha256(mid.as_bytes()), content)
}

/// What identifies the own business: the VAT ids of the company versions,
/// the IBANs of the own bank accounts (normalized by [`norm_id`]) and the
/// SHA-256 of the own issued PDFs (invoices and credit notes, offers,
/// purchase orders) with what they are.
#[derive(Debug, Default, Clone)]
pub(crate) struct Own {
    pub(crate) ustids: Vec<String>,
    /// tax numbers of the company versions, digits only (a small business has no VAT id)
    pub(crate) steuernrs: Vec<String>,
    pub(crate) ibans: Vec<String>,
    pub(crate) pdfs: std::collections::HashMap<String, String>,
}

/// A tax number for comparison: its digits (none below 10 digits: too short to tell).
pub(crate) fn norm_tax_no(s: &str) -> Option<String> {
    Some(s.chars().filter(char::is_ascii_digit).collect::<String>()).filter(|d| d.len() >= 10)
}

/// The bare addresses of an address header ("Name <a@b>, c@d"), lower case.
/// Quoted display names (`"rechnung@x via Portal" <noreply@portal>`) and
/// comments in parentheses are never addresses; an entry with `<…>` gives only
/// that address, bare words only count in an entry without `<…>`.
pub(crate) fn addresses_of(h: &str) -> Vec<String> {
    // split into entries at commas/semicolons outside quotes, <…> and (…)
    let mut entries: Vec<(String, Option<String>)> = Vec::new();
    let (mut bare, mut angle) = (String::new(), None::<String>);
    let (mut quoted, mut depth) = (false, 0usize);
    let mut it = h.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' if quoted => {
                it.next();
            }
            '"' if depth == 0 => quoted = !quoted,
            _ if quoted => {}
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            '<' => {
                let a: String = it.by_ref().take_while(|c| *c != '>').collect();
                angle.get_or_insert(a);
            }
            ',' | ';' => entries.push((std::mem::take(&mut bare), angle.take())),
            c => bare.push(c),
        }
    }
    entries.push((bare, angle));
    let mut out = Vec::new();
    for (bare, angle) in entries {
        match angle {
            Some(a) => out.push(a.trim().to_lowercase()),
            None => out.extend(bare.split_whitespace().filter(|w| w.contains('@') && !w.starts_with('@') && !w.ends_with('@')).map(str::to_lowercase)),
        }
    }
    out.retain(|a| a.contains('@'));
    out
}

/// A VAT id or IBAN for comparison: without spaces, hyphens and dots, upper case.
pub(crate) fn norm_id(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && *c != '-' && *c != '.').collect::<String>().to_uppercase()
}

impl Own {
    /// Only the VAT ids and IBANs (no PDF hashes).
    pub(crate) async fn ids(db: &Db) -> Result<Own> {
        use crate::db::RowExt;
        let mut own = Own::default();
        let schema = db.schema().await.clone();
        if schema.has_col("elager_firma", "UStIdNr") {
            own.ustids = db.query("SELECT UStIdNr FROM elager_firma", &[]).await?.iter().filter_map(|r| r.text("ustidnr")).map(|s| norm_id(&s)).filter(|s| !s.is_empty()).collect();
        }
        if schema.has_col("elager_firma", "Steuernummer") {
            own.steuernrs = db.query("SELECT Steuernummer FROM elager_firma", &[]).await?.iter().filter_map(|r| r.text("steuernummer")).filter_map(|s| norm_tax_no(&s)).collect();
        }
        if schema.has_table("elager_bankkonto") {
            own.ibans = db.query("SELECT IBAN FROM elager_bankkonto WHERE Adr_ID IS NULL", &[]).await?.iter().filter_map(|r| r.text("iban")).map(|s| norm_id(&s)).filter(|s| !s.is_empty()).collect();
        }
        Ok(own)
    }

    pub(crate) async fn load(db: &Db) -> Result<Own> {
        use crate::db::RowExt;
        let mut own = Own::ids(db).await?;
        let schema = db.schema().await.clone();
        // invoices and credit notes share elager_rechnung (column Art)
        for (table, what) in [("elager_rechnung", "Rechnung"), ("elager_angebot", "Angebot"), ("elager_bestellung", "Bestellung")] {
            if !schema.has_col(table, "Sha256") {
                continue;
            }
            let art = if schema.has_col(table, "Art") { "Art" } else { "NULL" };
            for r in db.query(&format!("SELECT Nummer, Sha256, {art} AS Art FROM {table} WHERE Sha256 IS NOT NULL"), &[]).await? {
                let Some(sha) = r.text("sha256").map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()) else { continue };
                let what = r.text("art").filter(|a| !a.is_empty()).unwrap_or_else(|| what.to_string());
                own.pdfs.insert(sha, format!("{what} {}", r.text("nummer").unwrap_or_default()).trim().to_string());
            }
        }
        Ok(own)
    }

    /// Why the attachment is an own issued PDF, if it is (same SHA-256).
    pub(crate) fn pdf(&self, bytes: &[u8]) -> Option<String> {
        self.pdfs.get(&incoming::sha256(bytes)).map(|d| format!("gleiche Datei wie eigene(s) {d}"))
    }

    /// Why the seller of a prefilled document is the own company, if it is.
    pub(crate) fn seller(&self, r: &crate::domain::einvoice_read::Read) -> Option<String> {
        if let Some(u) = r.lieferant_ustid.as_deref().map(norm_id).filter(|u| self.ustids.contains(u)) {
            return Some(format!("Verkäufer ist der eigene Betrieb (USt-IdNr. {u})"));
        }
        if let Some(i) = r.lieferant_iban.as_deref().map(norm_id).filter(|i| self.ibans.contains(i)) {
            return Some(format!("Verkäufer ist der eigene Betrieb (IBAN …{} eines eigenen Bankkontos)", &i[i.len().saturating_sub(4)..]));
        }
        if r.lieferant_steuernr.as_deref().and_then(norm_tax_no).is_some_and(|n| self.steuernrs.contains(&n)) {
            return Some("Verkäufer ist der eigene Betrieb (eigene Steuernummer)".into());
        }
        None
    }

    /// Why mail `m` is a copy of an own outgoing mail, if it is: sent from
    /// the exact sender address of the fetched account itself (not another
    /// own account, not just the same domain) and not addressed (To/Cc) to
    /// that account – the BCC copy of an own invoice sent from it. Mails of
    /// other own addresses (a supplier invoice forwarded from a personal
    /// mailbox with the account in Bcc, aliases and distribution lists
    /// delivering into it, the office scanner) are captured as before.
    pub(crate) fn own_copy(&self, m: &Mail<'_>) -> Option<String> {
        let own = m.account.absender_email.trim();
        if !own.contains('@') {
            return None;
        }
        let from = m.head.from.as_deref().map(addresses_of).unwrap_or_default();
        let sender = from.into_iter().find(|a| a.eq_ignore_ascii_case(own))?;
        let mut ours = vec![m.account.absender_email.trim().to_lowercase(), m.account.imap_user().trim().to_lowercase()];
        ours.retain(|a| a.contains('@'));
        let to: Vec<String> = [m.head.to.as_deref(), m.head.cc.as_deref()].into_iter().flatten().flat_map(addresses_of).collect();
        if to.iter().any(|a| ours.contains(a)) {
            return None;
        }
        Some(format!(
            "Übersprungen: Mail vom Rechnungs-Postfach selbst ({sender}) an {} – Kopie einer eigenen ausgehenden Mail (z. B. BCC einer eigenen Rechnung), kein Eingangsbeleg",
            if to.is_empty() { "(kein Empfänger)".to_string() } else { to.join(", ") }
        ))
    }
}

/// The user asked to look at mail `m` again ([`retry`]).
async fn retried(db: &Db, m: &Mail<'_>) -> Result<bool> {
    use crate::db::Value;
    let sql = format!("SELECT ID FROM {MAIL_TABLE} WHERE Mail_Key = ? AND Inhalt_SHA256 = ? AND Status = '{RETRY}'");
    Ok(db.query_one(&sql, &[Value::Text(m.key.clone()), Value::Text(m.content.clone())]).await?.is_some())
}

/// The row of a mail in `elager_eingang_mail`: (ID, status, project).
async fn row_of(db: &Db, key: &str, content: &str) -> Result<Option<(i64, String, Option<i64>)>> {
    use crate::db::{RowExt, Value};
    let r = db
        .query_one(&format!("SELECT ID, Status, Projekt_ID FROM {MAIL_TABLE} WHERE Mail_Key = ? AND Inhalt_SHA256 = ? AND Status <> '{RETRY}'"), &[Value::Text(key.into()), Value::Text(content.into())])
        .await?;
    Ok(r.map(|r| (r.int("id").unwrap_or_default(), r.text("status").unwrap_or_default(), r.int("projekt_id"))))
}

async fn finish(db: &Db, id: i64, status: &str, ziel: Option<&str>, pid: Option<i64>, error: Option<&str>) -> Result<()> {
    use crate::db::Value;
    let mut tx = db.begin("ElageR").await?;
    tx.execute(
        &format!("UPDATE {MAIL_TABLE} SET Status = ?, Ziel = COALESCE(?, Ziel), Projekt_ID = COALESCE(?, Projekt_ID), Fehler = ?, Zeit = ? WHERE ID = ?"),
        &[
            Value::Text(status.into()),
            ziel.map(|z| Value::Text(z.into())).unwrap_or(Value::Null),
            pid.map(Value::Int).unwrap_or(Value::NullOf(crate::db::schema::ColKind::Int)),
            error.map(|e| Value::Text(e.chars().take(500).collect())).unwrap_or(Value::Null),
            Value::DateTime(crate::db::value::now()),
            Value::Int(id),
        ],
    )
    .await?;
    tx.commit().await
}

fn cut(s: Option<&str>, n: usize) -> crate::db::Value {
    s.map(|s| crate::db::Value::Text(s.chars().take(n).collect())).unwrap_or(crate::db::Value::Null)
}

/// One mail as fetched.
pub(crate) struct Mail<'a> {
    account: &'a MailAccount,
    folder: &'a str,
    mid: String,
    key: String,
    content: String,
    head: crate::projectmail::Head,
}

/// Inserts the row of `m` in `tx` (status, documents, project, note).
async fn insert_row(tx: &mut crate::db::Tx, m: &Mail<'_>, status: &str, belege: usize, pid: Option<i64>, note: Option<&str>) -> Result<()> {
    use crate::db::Value;
    // the mark of a retry gives way to what the new look found
    tx.execute(&format!("DELETE FROM {MAIL_TABLE} WHERE Mail_Key = ? AND Inhalt_SHA256 = ? AND Status = '{RETRY}'"), &[Value::Text(m.key.clone()), Value::Text(m.content.clone())]).await?;
    tx.execute_owned(
        &format!(
            "INSERT INTO {MAIL_TABLE} (Message_ID, Mail_Key, Inhalt_SHA256, Konto_ID, Konto, Ordner, Betreff, Von, Belege, Projekt_ID, Status, Fehler, Zeit) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
        ),
        vec![
            Value::Text(m.mid.chars().take(255).collect()),
            Value::Text(m.key.clone()),
            Value::Text(m.content.clone()),
            m.account.id.map(Value::Int).unwrap_or(Value::NullOf(crate::db::schema::ColKind::Int)),
            Value::Text(m.account.kurzname.clone()),
            cut(Some(m.folder), 500),
            cut(m.head.subject.as_deref(), 255),
            cut(m.head.from.as_deref(), 255),
            Value::Int(belege as i64),
            pid.map(Value::Int).unwrap_or(Value::NullOf(crate::db::schema::ColKind::Int)),
            Value::Text(status.into()),
            cut(note, 500),
            Value::DateTime(crate::db::value::now()),
        ],
    )
    .await?;
    Ok(())
}

/// Records mail `m` as failed (left in the inbox, shown in the GUI, not
/// tried again until the user asks for it).
async fn record_failure(db: &Db, m: &Mail<'_>, why: &str) -> Result<()> {
    let mut tx = db.begin("ElageR").await?;
    insert_row(&mut tx, m, FAILED, 0, None, Some(why)).await?;
    tx.commit().await
}

/// Captures the documents of one mail (once): (row ID, row status,
/// documents captured now, project of the documents).
async fn capture(db: &Db, m: &Mail<'_>, atts: Attachments, own: &Own, ocr: Option<&crate::belegocr::Auto>) -> Result<(i64, String, usize, Option<i64>)> {
    use crate::db::Value;
    if let Some((id, st, pid)) = row_of(db, &m.key, &m.content).await? {
        return Ok((id, st, 0, pid));
    }
    // a copy of an own outgoing mail (the BCC of an own invoice): never an
    // incoming document – unless the user asked to look at it again
    if !retried(db, m).await? {
        if let Some(why) = own.own_copy(m) {
            return skip(db, m, &why).await;
        }
    }
    if atts.taken.is_empty() {
        let why = match atts.skipped.is_empty() {
            true => "Kein PDF- oder XML-Anhang lesbar".to_string(),
            false => atts.skipped.join("; "),
        };
        record_failure(db, m, &format!("Kein Beleg erfasst: {why}")).await?;
        let (id, st, pid) = row_of(db, &m.key, &m.content).await?.ok_or_else(|| anyhow!("Mail {} nicht vermerkt", m.mid))?;
        return Ok((id, st, 0, pid));
    }
    let actor = Actor::new(format!("imap:{}", m.account.kurzname));
    // another mail with this Message-ID (other content): capture, but say so
    let twin = db.scalar(&format!("SELECT ID FROM {MAIL_TABLE} WHERE Mail_Key = ?"), &[Value::Text(m.key.clone())]).await?.as_i64().is_some();
    // prefill outside the transaction (reads only), creditor numbers in their own
    let mut docs: Vec<(Form, NewFile, String, i64)> = Vec::new();
    let mut own_docs: Vec<String> = Vec::new();
    for (nr, name, bytes) in atts.taken {
        let taken = db
            .scalar(
                &format!("SELECT ID FROM {} WHERE Mail_Key = ? AND Anhang_Nr = ? AND Datei_SHA256 = ?", incoming::TABLE),
                &[Value::Text(m.key.clone()), Value::Int(nr), Value::Text(incoming::sha256(&bytes))],
            )
            .await?
            .as_i64()
            .is_some();
        if taken {
            continue;
        }
        // an own issued PDF (e.g. the BCC copy of an own invoice): no incoming document
        if let Some(why) = own.pdf(&bytes) {
            own_docs.push(format!("{name}: {why}"));
            continue;
        }
        let mut notes: Vec<String> = [m.head.from.as_deref().map(|v| format!("Mail von {v}")), m.head.subject.as_deref().map(|s| format!("Betreff: {s}"))].into_iter().flatten().collect();
        if twin {
            notes.push("Gleiche Message-ID wie eine früher erfasste Mail, aber anderer Inhalt: auf Doppel prüfen".into());
        }
        // a file that cannot be read still becomes a document, without prefill
        // a scan is read by the AI when that is switched on (prefill only, never an error)
        let (mut f, format) = match incoming::prefill_with(db, &name, &bytes, ocr).await {
            Ok(p) => {
                // an own invoice (seller = own company): no incoming document; a VAT id
                // or IBAN of the own business read by the AI is already dropped
                // (belegocr::drop_own), so a direct-debit text cannot hide a supplier invoice
                if let Some(why) = own.seller(&p.read) {
                    own_docs.push(format!("{name}: {why}"));
                    continue;
                }
                if let Some(k) = &p.ki {
                    notes.push(k.vermerk.clone());
                }
                notes.extend(p.read.hinweise.iter().cloned());
                (Form::from_prefill(&p), p.read.format.clone())
            }
            Err(e) => {
                notes.push(format!("Nicht vorbefüllt: {e:#}"));
                (Form::default(), String::new())
            }
        };
        f.bemerkung = Some(notes.join("\n")).filter(|n| !n.is_empty());
        f.lieferant_name = f.lieferant_name.map(|n| n.chars().take(150).collect());
        f.fremd_belegnr = f.fremd_belegnr.map(|n| n.chars().take(60).collect());
        if let Some(adr) = f.adr_id {
            incoming::ensure_creditor(db, &actor, adr).await?;
        }
        docs.push((f, NewFile { name, bytes }, format, nr));
    }
    if docs.is_empty() && !own_docs.is_empty() {
        return skip(db, m, &format!("Übersprungen: {}", own_docs.join("; "))).await;
    }
    let mut p: Vec<i64> = docs.iter().filter_map(|d| d.0.projekt_id).collect();
    p.sort_unstable();
    p.dedup();
    let pid = if p.len() == 1 { Some(p[0]) } else { None };
    let mut tx = db.begin(&actor.user).await?;
    let mut n = 0;
    for (f, file, format, nr) in &docs {
        let src = MailSource { message_id: m.mid.clone(), mail_key: m.key.clone(), anhang_nr: *nr, mailkonto_id: m.account.id, postfach: Some(m.folder.into()) };
        let (_, belegnr) = incoming::insert_tx(&mut tx, &actor, f, Some((file, format.as_str())), Some(&src)).await?;
        tracing::info!("Eingangsbeleg {belegnr} aus Mail {} ({}) erfasst", m.mid, file.name);
        n += 1;
    }
    let mut skipped = atts.skipped.clone();
    skipped.extend(own_docs.iter().map(|o| format!("übersprungen: {o}")));
    let note = Some(skipped.join("; ")).filter(|s| !s.is_empty());
    insert_row(&mut tx, m, OPEN, n, pid, note.as_deref()).await?;
    tx.commit().await?;
    let (id, st, _) = row_of(db, &m.key, &m.content).await?.ok_or_else(|| anyhow!("Mail {} nicht vermerkt", m.mid))?;
    Ok((id, st, n, pid))
}

/// Records mail `m` as skipped (own mail or own invoice): no document, it
/// stays in the inbox and is not looked at again.
async fn skip(db: &Db, m: &Mail<'_>, why: &str) -> Result<(i64, String, usize, Option<i64>)> {
    let mut tx = db.begin("ElageR").await?;
    insert_row(&mut tx, m, SKIPPED, 0, None, Some(why)).await?;
    tx.commit().await?;
    tracing::info!("Mail {} übersprungen: {why}", m.mid);
    let (id, st, pid) = row_of(db, &m.key, &m.content).await?.ok_or_else(|| anyhow!("Mail {} nicht vermerkt", m.mid))?;
    Ok((id, st, 0, pid))
}

/// The folder `ElageR/erfasst` on `s` (created and subscribed when missing).
pub async fn done_folder<S: Store>(s: &mut S) -> Result<String> {
    let fs = s.folders().await?;
    let l = layout(&fs);
    let d = l.delimiter.clone().unwrap_or_else(|| "/".into());
    let root = format!("{}{ROOT}", l.prefix);
    let target = format!("{root}{d}{DONE}");
    let exists = |n: &str| fs.iter().any(|f| f.name == n);
    if exists(&target) {
        return Ok(target);
    }
    if l.delimiter.is_some() && !exists(&root) {
        s.create(&root).await?;
        if let Err(e) = s.subscribe(&root).await {
            tracing::warn!("{e:#}");
        }
    }
    s.create(&target).await?;
    if let Err(e) = s.subscribe(&target).await {
        tracing::warn!("{e:#}");
    }
    tracing::info!("Mailordner „{target}“ für erfasste Eingangsrechnungen angelegt");
    Ok(target)
}

/// The project folder of project `pid` – only when its mail switch is on,
/// its folder is ready and lives on account `konto` (the account of the
/// incoming invoices). The project folder is never made or changed from
/// here (that is the reply poll's job); otherwise None: `ElageR/erfasst`.
async fn project_folder(db: &Db, konto: &str, pid: i64) -> Result<Option<String>> {
    if !pm::available(&*db.schema().await) {
        return Ok(None);
    }
    let st = pm::state_of(db, pid).await?;
    Ok(match (st.aktiv, st.status.as_deref(), st.postfach, st.konto.as_deref()) {
        (true, Some(pm::OK), Some(p), Some(k)) if k.eq_ignore_ascii_case(konto) => Some(p),
        _ => None,
    })
}

/// One run on an open store `s` of account `a`.
#[cfg(test)]
pub async fn fetch_with<S: Store>(db: &Db, s: &mut S, a: &MailAccount) -> Result<Fetched> {
    fetch_with_ocr(db, s, a, None).await
}

/// Like [`fetch_with`]; with `ocr` scans are read by the AI (`crate::belegocr`).
pub async fn fetch_with_ocr<S: Store>(db: &Db, s: &mut S, a: &MailAccount, ocr: Option<&crate::belegocr::Auto>) -> Result<Fetched> {
    let mut out = Fetched::default();
    // order confirmations are the AB fetch's (only when it can store them: v44)
    let ab = match crate::domain::orderconf::available(&*db.schema().await) {
        true => crate::orderconfmail::Classifier::load(db).await.map_err(|e| tracing::warn!("Erkennung der Auftragsbestätigungen nicht geladen: {e:#}")).ok(),
        false => None,
    };
    let folder = a.ordner_eingang.clone().filter(|f| !f.trim().is_empty()).unwrap_or_else(|| "INBOX".into());
    let mut done: Option<String> = None;
    s.select(&folder, true).await?;
    let since = chrono::Local::now().date_naive() - chrono::Duration::days(SCAN_DAYS);
    let mut uids = s.search(&format!("SINCE {} UNDELETED", imap_date(since))).await?;
    if uids.len() > MAX_SCAN {
        uids = uids.split_off(uids.len() - MAX_SCAN);
    }
    if uids.is_empty() {
        return Ok(out);
    }
    let own = Own::load(db).await?;
    let candidates: Vec<u32> = s.summaries(&uids).await?.into_iter().filter(|m| m.attachments.iter().any(|n| wanted(n, ""))).map(|m| m.uid).collect();
    for uid in candidates {
        s.select(&folder, true).await?;
        let Some(raw) = s.message(uid).await? else { continue };
        out.mails += 1;
        let head = parse_head(&raw);
        let mid = head.message_id.clone().unwrap_or_else(|| format!("sha256:{}@elager", incoming::sha256(&raw)));
        let atts = match attachments(&raw) {
            Ok(x) => x,
            Err(e) => Attachments { skipped: vec![format!("{e:#}")], ..Default::default() },
        };
        let (key, content) = keys(&mid, &raw, &atts.taken);
        let m = Mail { account: a, folder: &folder, mid, key, content, head };
        if let Some(cls) = &ab {
            if row_of(db, &m.key, &m.content).await?.is_none() && cls.is_ab(db, &raw).await.unwrap_or(false) {
                let mut tx = db.begin("ElageR").await?;
                insert_row(&mut tx, &m, ORDER_CONF, 0, None, Some("Auftragsbestätigung eines Lieferanten: kein Eingangsbeleg, bleibt für den AB-Abholer im Posteingang")).await?;
                tx.commit().await?;
                tracing::info!("Mail {} ist eine Auftragsbestätigung: kein Eingangsbeleg", m.mid);
                out.auftragsbestaetigungen += 1;
                continue;
            }
        }
        let (row, status, n, pid) = match capture(db, &m, atts, &own, ocr).await {
            Ok(x) => x,
            Err(e) => {
                // never an endless error: the mail is recorded as failed and left alone
                tracing::warn!("Eingangsrechnung aus Mail {} (UID {uid}) nicht erfasst: {e:#}", m.mid);
                if let Err(e2) = record_failure(db, &m, &format!("Nicht erfasst: {e:#}")).await {
                    tracing::warn!("Mail {} nicht als Fehler vermerkt: {e2:#}", m.mid);
                }
                out.fehler += 1;
                continue;
            }
        };
        out.erfasst += n;
        match status.as_str() {
            // moved before (the user put it back): leave it
            OK => continue,
            // no document: left in the inbox until the user retries it
            FAILED => {
                out.zu_pruefen += 1;
                continue;
            }
            // own mail or own invoice: logged, left alone
            SKIPPED => {
                out.uebersprungen += 1;
                continue;
            }
            // an order confirmation (an earlier run): left alone
            ORDER_CONF => continue,
            _ => {}
        }
        let target = match pid {
            Some(p) => project_folder(db, &a.kurzname, p).await.unwrap_or_else(|e| {
                tracing::warn!("Projektordner von Projekt #{p}: {e:#}");
                None
            }),
            None => None,
        };
        let target = match target {
            Some(f) => f,
            None => match &done {
                Some(f) => f.clone(),
                None => match done_folder(s).await {
                    Ok(f) => {
                        done = Some(f.clone());
                        f
                    }
                    Err(e) => {
                        // tried again next run (the documents exist)
                        finish(db, row, if status == COPIED { COPIED } else { OPEN }, None, pid, Some(&format!("{e:#}"))).await?;
                        out.fehler += 1;
                        continue;
                    }
                },
            },
        };
        s.select(&folder, true).await?;
        match move_one(s, uid, &target, status == COPIED).await {
            Ok(()) => {
                finish(db, row, OK, Some(&target), pid, None).await?;
                out.verschoben += 1;
            }
            Err((copied, e)) => {
                tracing::warn!("Mail {} (UID {uid}) nicht verschoben: {e:#}", m.mid);
                finish(db, row, if copied { COPIED } else { OPEN }, Some(&target), pid, Some(&format!("{e:#}"))).await?;
                out.fehler += 1;
            }
        }
    }
    Ok(out)
}

/// A mail that needs a look: not captured (`fehler`), or captured with a
/// note or a move that failed so far.
#[derive(Debug, Clone, Serialize)]
pub struct MailProblem {
    pub id: i64,
    pub message_id: String,
    pub konto: Option<String>,
    pub ordner: Option<String>,
    pub betreff: Option<String>,
    pub von: Option<String>,
    pub belege: Option<i64>,
    pub status: String,
    pub fehler: Option<String>,
    pub zeit: Option<String>,
}

/// The mails with a problem, newest first (at most 200).
pub async fn problems(db: &Db) -> Result<Vec<MailProblem>> {
    use crate::db::RowExt;
    if !incoming::available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT ID, Message_ID, Konto, Ordner, Betreff, Von, Belege, Status, Fehler, Zeit FROM {MAIL_TABLE} \
         WHERE Status <> '{ORDER_CONF}' AND (Status <> 'ok' OR Fehler IS NOT NULL) ORDER BY ID DESC LIMIT 200"
    );
    Ok(db
        .query(&sql, &[])
        .await?
        .iter()
        .map(|r| MailProblem {
            id: r.int("id").unwrap_or_default(),
            message_id: r.text("message_id").unwrap_or_default(),
            konto: r.text("konto"),
            ordner: r.text("ordner"),
            betreff: r.text("betreff"),
            von: r.text("von"),
            belege: r.int("belege"),
            status: r.text("status").unwrap_or_default(),
            fehler: r.text("fehler"),
            zeit: r.text("zeit"),
        })
        .collect())
}

/// Marks failed or skipped mail `id` (status `fehler` or `uebersprungen`) for
/// a new look ([`RETRY`]): the next run reads it again, and a mail the user
/// asked for is never skipped as an own copy again (the PDF and seller checks
/// still apply).
pub async fn retry(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    use crate::db::Value;
    let mut tx = db.begin(&actor.user).await?;
    let n = tx
        .execute(&format!("UPDATE {MAIL_TABLE} SET Status = '{RETRY}', Fehler = NULL WHERE ID = ? AND Status IN ('fehler', 'uebersprungen')"), &[Value::Int(id)])
        .await?
        .rows_affected;
    if n == 0 {
        return Err(crate::domain::conflict(format!("Mail {id} ist weder als Fehler noch als übersprungen vermerkt")));
    }
    tx.commit().await?;
    tracing::info!("Eingangsrechnungs-Mail {id} wird erneut abgerufen ({})", actor.user);
    Ok(())
}

/// The AB fetch of a run, in short.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AbRun {
    pub erfasst: usize,
    pub hinweise: Vec<String>,
}

/// One run: the account with the purpose, when there is one; then the AB
/// fetch (`crate::orderconfmail`, its own accounts) in the same run.
pub async fn poll(ctx: &Ctx) -> Result<Fetched> {
    let r = poll_invoices(ctx).await;
    if ctx.db.readonly || !crate::domain::orderconf::available(&*ctx.db.schema().await) {
        return r;
    }
    // after the invoices: their poll has left the ABs where they were
    let ab = match crate::orderconfmail::run_with(&ctx.db, &ctx.ini, false, false).await {
        Ok(f) => {
            if f.erfasst > 0 || f.fehler > 0 {
                tracing::info!("Auftragsbestätigungen abgerufen: {} erfasst, {} fehlgeschlagen", f.erfasst, f.fehler);
            }
            let notes = f.hinweise.into_iter().filter(|h| h != crate::orderconfmail::NO_ACCOUNT).collect();
            AbRun { erfasst: f.erfasst, hinweise: notes }
        }
        Err(e) => {
            tracing::warn!("Auftragsbestätigungen abrufen: {e:#}");
            AbRun { erfasst: 0, hinweise: vec![format!("Auftragsbestätigungen: {e:#}")] }
        }
    };
    let mut f = r?;
    f.ab_abruf = Some(ab);
    Ok(f)
}

async fn poll_invoices(ctx: &Ctx) -> Result<Fetched> {
    if !incoming::available(&*ctx.db.schema().await) || ctx.db.readonly {
        return Ok(Fetched::default());
    }
    let list = mail_accounts::list(&ctx.db).await?;
    let Some(a) = account_of(&list).cloned() else { return Ok(Fetched { hinweis: Some(NO_ACCOUNT.into()), ..Default::default() }) };
    let path = ctx.ini.clone();
    let b = a.clone();
    let s = tokio::task::spawn_blocking(move || -> Result<crate::imap::Settings> { crate::mail::account_imap(&b, &crate::settings::ElagerIni::load(path)?) }).await??;
    // reading scans by AI (when switched on) gets its own time on top of the fetch's
    let mut ocr = crate::belegocr::auto(&ctx.ini, Some(crate::belegocr::RUN_BUDGET)).await;
    let limit = Duration::from_secs(TIMEOUT_SECS * 5) + if ocr.is_some() { crate::belegocr::RUN_BUDGET } else { Duration::ZERO };
    let _g = SYNC.lock().await;
    if let Some(o) = ocr.as_mut() {
        o.until = Some(std::time::Instant::now() + crate::belegocr::RUN_BUDGET);
    }
    let db = ctx.db.clone();
    match tokio::time::timeout(limit, async {
        let mut store = Imap::connect(&s).await?;
        let r = fetch_with_ocr(&db, &mut store, &a, ocr.as_ref()).await;
        store.logout().await;
        r
    })
    .await
    {
        Ok(r) => r,
        Err(_) => bail!("Eingangsrechnungen abrufen: der IMAP-Server antwortet nicht (Zeitüberschreitung)"),
    }
}

#[cfg(test)]
#[path = "incomingmail_tests.rs"]
mod tests;
