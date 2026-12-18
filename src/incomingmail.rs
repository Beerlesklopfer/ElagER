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

use crate::db::Db;
use crate::domain::incoming::{self, Form, MailSource, NewFile};
use crate::domain::mail_accounts::{self, MailAccount};
use crate::domain::projectmail as pm;
use crate::domain::Actor;
use crate::projectmail::{imap_date, layout, move_one, parse_head, sync_with, Ctx, Imap, Store, MAX_SCAN, SCAN_DAYS, SYNC, TIMEOUT_SECS};
use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use std::time::Duration;

/// The purpose of the account.
pub const PURPOSE: &str = "eingangsrechnungen";
/// The folder for captured mails (below the personal namespace).
pub const ROOT: &str = "ElageR";
pub const DONE: &str = "erfasst";

/// Status of a mail in `elager_eingang_mail` (besides `offen`).
const COPIED: &str = "kopiert";
const OK: &str = "ok";
const FAILED: &str = "fehler";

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
    /// mails that failed (retried next time)
    pub fehler: usize,
    /// no account with the purpose
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hinweis: Option<String>,
}

/// The note when no account has the purpose.
pub const NO_ACCOUNT: &str = "Kein aktives Mailkonto mit IMAP und Zweck „Eingangsrechnungen“: Abruf übersprungen";

/// The account for incoming invoices: active, with IMAP and the purpose.
pub fn account_of(list: &[MailAccount]) -> Option<&MailAccount> {
    list.iter().filter(|a| a.aktiv && a.imap_server.is_some() && a.has_purpose(PURPOSE)).min_by_key(|a| (!a.standard, a.id.unwrap_or(i64::MAX)))
}

fn wanted(name: &str, typ: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".pdf") || n.ends_with(".xml") || typ == "application/pdf" || typ == "application/xml" || typ == "text/xml"
}

/// The PDF and XML attachments of `raw`: (number, name, bytes).
fn attachments(raw: &[u8]) -> Result<Vec<(i64, String, Vec<u8>)>> {
    use mail_parser::MimeHeaders;
    let m = mail_parser::MessageParser::default().parse(raw).ok_or_else(|| anyhow!("Mail ist nicht lesbar"))?;
    let mut out = Vec::new();
    for (i, p) in m.attachments().enumerate() {
        let name = p.attachment_name().unwrap_or("").to_string();
        let typ = p.content_type().map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("")).to_ascii_lowercase()).unwrap_or_default();
        if !wanted(&name, &typ) {
            continue;
        }
        let bytes = p.contents().to_vec();
        if bytes.is_empty() || bytes.len() > MAX_ATTACHMENT {
            tracing::warn!("Anhang „{name}“ übersprungen ({} Bytes)", bytes.len());
            continue;
        }
        let name = if name.trim().is_empty() { format!("anhang-{}.{}", i + 1, if typ.ends_with("pdf") { "pdf" } else { "xml" }) } else { name };
        out.push((i as i64, name, bytes));
    }
    Ok(out)
}

/// The row of mail `mid` in `elager_eingang_mail`: (ID, status).
async fn row_of(db: &Db, mid: &str) -> Result<Option<(i64, String)>> {
    let r = db.query_one(&format!("SELECT ID, Status FROM {} WHERE Message_ID = ?", crate::db::ddl_incoming::MAIL_TABLE), &[crate::db::Value::Text(mid.into())]).await?;
    Ok(r.map(|r| {
        use crate::db::RowExt;
        (r.int("id").unwrap_or_default(), r.text("status").unwrap_or_default())
    }))
}

async fn finish(db: &Db, id: i64, status: &str, ziel: Option<&str>, pid: Option<i64>, error: Option<&str>) -> Result<()> {
    use crate::db::Value;
    let mut tx = db.begin("ElageR").await?;
    tx.execute(
        &format!("UPDATE {} SET Status = ?, Ziel = COALESCE(?, Ziel), Projekt_ID = COALESCE(?, Projekt_ID), Fehler = ?, Zeit = ? WHERE ID = ?", crate::db::ddl_incoming::MAIL_TABLE),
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

/// Captures the documents of one mail (once): (row ID, row status, documents
/// captured now, project of the documents).
async fn capture(db: &Db, a: &MailAccount, folder: &str, mid: &str, raw: &[u8]) -> Result<(i64, String, usize, Option<i64>)> {
    use crate::db::{RowExt, Value};
    let head = parse_head(raw);
    let actor = Actor::new(format!("imap:{}", a.kurzname));
    let table = crate::db::ddl_incoming::MAIL_TABLE;
    // the documents of this mail exist: only their project is needed
    let pids = |rows: Vec<crate::db::Row>| {
        let mut p: Vec<i64> = rows.iter().filter_map(|r| r.int("projekt_id")).collect();
        p.sort_unstable();
        p.dedup();
        match p.as_slice() {
            [one] => Some(*one),
            _ => None,
        }
    };
    let have = db.query(&format!("SELECT Projekt_ID FROM {} WHERE Message_ID = ?", incoming::TABLE), &[Value::Text(mid.into())]).await?;
    if !have.is_empty() {
        let pid = pids(have);
        let row = match row_of(db, mid).await? {
            Some(r) => r,
            None => {
                // documents without their row (should not happen: one transaction)
                let mut tx = db.begin("ElageR").await?;
                tx.execute(
                    &format!("INSERT INTO {table} (Message_ID, Konto_ID, Konto, Ordner, Status, Zeit) VALUES (?, ?, ?, ?, 'offen', ?)"),
                    &[Value::Text(mid.into()), a.id.map(Value::Int).unwrap_or(Value::NullOf(crate::db::schema::ColKind::Int)), Value::Text(a.kurzname.clone()), cut(Some(folder), 500), Value::DateTime(crate::db::value::now())],
                )
                .await?;
                tx.commit().await?;
                row_of(db, mid).await?.ok_or_else(|| anyhow!("Mail {mid} nicht vermerkt"))?
            }
        };
        return Ok((row.0, row.1, 0, pid));
    }
    // prefill outside the transaction (reads only), creditor numbers in their own
    let mut docs: Vec<(Form, NewFile, String, i64)> = Vec::new();
    for (nr, name, bytes) in attachments(raw)? {
        let p = incoming::prefill(db, &name, &bytes).await?;
        let mut f = Form::from_prefill(&p);
        let note = [head.from.as_deref().map(|v| format!("Mail von {v}")), head.subject.as_deref().map(|s| format!("Betreff: {s}"))]
            .into_iter()
            .flatten()
            .chain(p.read.hinweise.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n");
        f.bemerkung = Some(note).filter(|n| !n.is_empty());
        f.lieferant_name = f.lieferant_name.map(|n| n.chars().take(150).collect());
        f.fremd_belegnr = f.fremd_belegnr.map(|n| n.chars().take(60).collect());
        if let Some(adr) = f.adr_id {
            incoming::ensure_creditor(db, &actor, adr).await?;
        }
        docs.push((f, NewFile { name, bytes }, p.read.format.clone(), nr));
    }
    let mut p: Vec<i64> = docs.iter().filter_map(|d| d.0.projekt_id).collect();
    p.sort_unstable();
    p.dedup();
    let pid = if p.len() == 1 { Some(p[0]) } else { None };
    let mut tx = db.begin(&actor.user).await?;
    let mut n = 0;
    for (f, file, format, nr) in &docs {
        let src = MailSource { message_id: mid.into(), anhang_nr: *nr, mailkonto_id: a.id, postfach: Some(folder.into()) };
        let (_, belegnr) = incoming::insert_tx(&mut tx, &actor, f, Some((file, format.as_str())), Some(&src)).await?;
        tracing::info!("Eingangsbeleg {belegnr} aus Mail {mid} ({}) erfasst", file.name);
        n += 1;
    }
    let exists = tx.scalar(&format!("SELECT ID FROM {table} WHERE Message_ID = ?"), &[Value::Text(mid.into())]).await?.as_i64();
    let now = Value::DateTime(crate::db::value::now());
    match exists {
        Some(id) => {
            tx.execute(&format!("UPDATE {table} SET Belege = ?, Status = 'offen', Zeit = ? WHERE ID = ?"), &[Value::Int(n as i64), now, Value::Int(id)]).await?;
        }
        None => {
            tx.execute_owned(
                &format!("INSERT INTO {table} (Message_ID, Konto_ID, Konto, Ordner, Betreff, Von, Belege, Projekt_ID, Status, Zeit) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'offen', ?)"),
                vec![
                    Value::Text(mid.into()),
                    a.id.map(Value::Int).unwrap_or(Value::NullOf(crate::db::schema::ColKind::Int)),
                    Value::Text(a.kurzname.clone()),
                    cut(Some(folder), 500),
                    cut(head.subject.as_deref(), 255),
                    cut(head.from.as_deref(), 255),
                    Value::Int(n as i64),
                    pid.map(Value::Int).unwrap_or(Value::NullOf(crate::db::schema::ColKind::Int)),
                    now,
                ],
            )
            .await?;
        }
    }
    tx.commit().await?;
    let row = row_of(db, mid).await?.ok_or_else(|| anyhow!("Mail {mid} nicht vermerkt"))?;
    Ok((row.0, row.1, n, pid))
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

/// The project folder of project `pid` when its switch is on (made ready
/// when needed); None: switch off. Error: the folder is not ready.
async fn project_folder<S: Store>(db: &Db, s: &mut S, konto: &str, pid: i64) -> Result<Option<String>> {
    if !pm::available(&*db.schema().await) {
        return Ok(None);
    }
    let st = pm::state_of(db, pid).await?;
    if !st.aktiv {
        return Ok(None);
    }
    let st = match (st.status.as_deref(), &st.postfach) {
        (Some(pm::OK), Some(_)) if st.konto.as_deref().is_some_and(|k| k.eq_ignore_ascii_case(konto)) => st,
        _ => sync_with(db, s, konto, pid).await?,
    };
    match (st.status.as_deref(), st.postfach) {
        (Some(pm::OK), Some(p)) => Ok(Some(p)),
        _ => bail!("Mailordner von Projekt #{pid} nicht bereit: {}", st.fehler.unwrap_or_default()),
    }
}

/// One run on an open store `s` of account `a`.
pub async fn fetch_with<S: Store>(db: &Db, s: &mut S, a: &MailAccount) -> Result<Fetched> {
    let mut out = Fetched::default();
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
    let candidates: Vec<u32> = s.summaries(&uids).await?.into_iter().filter(|m| m.attachments.iter().any(|n| wanted(n, ""))).map(|m| m.uid).collect();
    for uid in candidates {
        // the folder may have changed (sync_with of a project): select again
        s.select(&folder, true).await?;
        let Some(raw) = s.message(uid).await? else { continue };
        out.mails += 1;
        let mid = parse_head(&raw).message_id.unwrap_or_else(|| format!("sha256:{}@elager", incoming::sha256(&raw)));
        let (row, status, n, pid) = match capture(db, a, &folder, &mid, &raw).await {
            Ok(x) => x,
            Err(e) => {
                tracing::warn!("Eingangsrechnung aus Mail {mid} (UID {uid}) nicht erfasst: {e:#}");
                out.fehler += 1;
                continue;
            }
        };
        out.erfasst += n;
        if status == OK {
            // moved before (the user put it back): leave it
            continue;
        }
        let target = match pid {
            Some(p) => match project_folder(db, s, &a.kurzname, p).await {
                Ok(Some(f)) => Ok(f),
                Ok(None) => Err(None),
                Err(e) => Err(Some(e)),
            },
            None => Err(None),
        };
        let target = match target {
            Ok(f) => f,
            Err(Some(e)) => {
                finish(db, row, if status == COPIED { COPIED } else { FAILED }, None, pid, Some(&format!("{e:#}"))).await?;
                out.fehler += 1;
                continue;
            }
            Err(None) => match &done {
                Some(f) => f.clone(),
                None => match done_folder(s).await {
                    Ok(f) => {
                        done = Some(f.clone());
                        f
                    }
                    Err(e) => {
                        finish(db, row, if status == COPIED { COPIED } else { FAILED }, None, pid, Some(&format!("{e:#}"))).await?;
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
                tracing::warn!("Mail {mid} (UID {uid}) nicht verschoben: {e:#}");
                finish(db, row, if copied { COPIED } else { FAILED }, Some(&target), pid, Some(&format!("{e:#}"))).await?;
                out.fehler += 1;
            }
        }
    }
    Ok(out)
}

/// One run: the account with the purpose, when there is one.
pub async fn poll(ctx: &Ctx) -> Result<Fetched> {
    if !incoming::available(&*ctx.db.schema().await) || ctx.db.readonly {
        return Ok(Fetched::default());
    }
    let list = mail_accounts::list(&ctx.db).await?;
    let Some(a) = account_of(&list).cloned() else { return Ok(Fetched { hinweis: Some(NO_ACCOUNT.into()), ..Default::default() }) };
    let path = ctx.ini.clone();
    let b = a.clone();
    let s = tokio::task::spawn_blocking(move || -> Result<crate::imap::Settings> { crate::mail::account_imap(&b, &crate::settings::ElagerIni::load(path)?) }).await??;
    let _g = SYNC.lock().await;
    let db = ctx.db.clone();
    match tokio::time::timeout(Duration::from_secs(TIMEOUT_SECS * 5), async {
        let mut store = Imap::connect(&s).await?;
        let r = fetch_with(&db, &mut store, &a).await;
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
