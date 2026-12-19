// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Document mails stored as drafts (v36, `elager_beleg_entwurf`): the send
//! dialog of an invoice, offer or purchase order can put the finished mail
//! (recipients, BCC, subject, text, PDF, sender = the account) into the
//! Drafts folder of the sending account instead of sending it.
//!
//! * The draft goes in by IMAP APPEND with `\Draft \Seen`; a missing Drafts
//!   folder is created (`mailapp::service::ensure_special`).
//! * It carries the header `X-ElageR-Beleg: <beleg> <id> <art> <token>`
//!   ([`crate::mail::DocHeader`]); the token is random and stored in the
//!   row, so only a draft ElagER made links back to a document.
//! * Storing writes no send log row ("versendet"), only this row ("als
//!   Entwurf abgelegt", time, folder). When the mail app sends the draft
//!   (`mailapp::api::send_mail`), [`record_send`] writes the send log of the
//!   document like the dialog does (and, for a purchase order still in draft
//!   status, marks it sent with the PDF stored with the draft); the copies
//!   into Gesendet and the project folders follow as today. The mail app
//!   builds the sent mail anew, so `X-ElageR-…` never goes out.

use super::{conflict, invalid, Actor};
use crate::db::ddl_drafts::TABLE;
use crate::db::{crud, Db, RowExt, Value};
use crate::mail;
use crate::mailapp::store::MailStore;
use anyhow::{anyhow, Result};
use serde::Serialize;

/// The table exists (extension v36).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE)
}

/// One stored draft, as listed with its document.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Entry {
    pub id: i64,
    pub art: Option<String>,
    pub zeit: Option<String>,
    pub konto: Option<String>,
    pub ordner: Option<String>,
    pub an: Option<String>,
    pub betreff: Option<String>,
    pub benutzer: Option<String>,
    /// sent from the mail app (time)
    pub versendet: Option<String>,
    pub versand_message_id: Option<String>,
}

/// A row with what [`record_send`] needs.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub id: i64,
    pub beleg: String,
    pub beleg_id: i64,
    pub art: Option<String>,
    pub token: String,
    /// the account that stored it (None: unknown, any account may send it)
    pub konto_id: Option<i64>,
    pub datum: Option<chrono::NaiveDate>,
    pub datei: Option<String>,
    pub sha256: Option<String>,
    pub stand: Option<String>,
    pub versendet: bool,
}

const COLS: &str = "ID, Beleg, Beleg_ID, Art, Token, Zeit, Konto_ID, Konto, Ordner, An, Betreff, Benutzer, Datum, Datei, Sha256, Stand, Versendet, Versand_Message_ID";

fn entry(r: &crate::db::Row) -> Entry {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Entry {
        id: r.int("id").unwrap_or_default(),
        art: t("art"),
        zeit: t("zeit"),
        konto: t("konto"),
        ordner: t("ordner").map(|o| crate::imaputf7::display(&o)),
        an: t("an"),
        betreff: t("betreff"),
        benutzer: t("benutzer"),
        versendet: t("versendet"),
        versand_message_id: t("versand_message_id"),
    }
}

fn row(r: &crate::db::Row) -> Row {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Row {
        id: r.int("id").unwrap_or_default(),
        beleg: t("beleg").unwrap_or_default(),
        beleg_id: r.int("beleg_id").unwrap_or_default(),
        art: t("art"),
        token: t("token").unwrap_or_default(),
        konto_id: r.int("konto_id"),
        datum: t("datum").and_then(|d| chrono::NaiveDate::parse_from_str(d.get(..10).unwrap_or(&d), "%Y-%m-%d").ok()),
        datei: t("datei"),
        sha256: t("sha256"),
        stand: t("stand"),
        versendet: t("versendet").is_some(),
    }
}

/// The drafts of document `beleg` #`id`, newest first (empty before v36).
pub async fn list(db: &Db, beleg: &str, id: i64) -> Result<Vec<Entry>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let rows = db.query(&format!("SELECT {COLS} FROM {TABLE} WHERE Beleg = ? AND Beleg_ID = ? ORDER BY Zeit DESC, ID DESC"), &[Value::Text(beleg.into()), Value::Int(id)]).await?;
    Ok(rows.iter().map(entry).collect())
}

/// The value of the header: `<beleg> <id> <art> <token>` (`-` without art).
pub fn header_value(beleg: &str, id: i64, art: Option<&str>, token: &str) -> String {
    format!("{beleg} {id} {} {token}", art.filter(|a| !a.is_empty()).unwrap_or("-"))
}

/// Where the header of a raw message ends (the empty line; the whole
/// message without one).
fn head_end(raw: &[u8]) -> usize {
    let crlf = raw.windows(4).position(|w| w == b"\r\n\r\n");
    let lf = raw.windows(2).position(|w| w == b"\n\n");
    match (crlf, lf) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => a.or(b).unwrap_or(raw.len()),
    }
}

/// The header fields of a raw message with their byte ranges: (name, value
/// unfolded, start, end incl. the line break). A field folded over several
/// lines (RFC 5322 2.2.3, continuation lines start with space or tab) is one.
fn fields(raw: &[u8]) -> Vec<(String, String, usize, usize)> {
    let end = head_end(raw);
    let mut out: Vec<(String, String, usize, usize)> = Vec::new();
    let mut pos = 0;
    while pos < end {
        let nl = raw[pos..].iter().position(|&b| b == b'\n').map(|i| pos + i + 1).unwrap_or(raw.len());
        let line = String::from_utf8_lossy(&raw[pos..nl.min(end)]).trim_end_matches(['\r', '\n']).to_string();
        match (line.starts_with([' ', '\t']), out.last_mut()) {
            (true, Some(f)) => {
                f.1.push(' ');
                f.1.push_str(line.trim());
                f.3 = nl;
            }
            _ => {
                if let Some((name, value)) = line.split_once(':') {
                    out.push((name.trim().to_ascii_lowercase(), value.trim().to_string(), pos, nl));
                }
            }
        }
        pos = nl;
    }
    out
}

/// The value of the header of a raw message, if it carries a valid one
/// (also folded over several lines).
pub fn header_line(raw: &[u8]) -> Option<String> {
    let name = mail::DOC_HEADER.to_ascii_lowercase();
    let value = fields(raw).into_iter().find(|f| f.0 == name)?.1;
    parse(&value).map(|_| value)
}

/// `raw` without the fields that must not leave the house: `X-ElageR-Beleg`
/// (the token of a document draft) and `Bcc` (a draft keeps it) – for a
/// message forwarded as attachment. Only the top header; the body stays.
pub fn without_private_headers(raw: &[u8]) -> Vec<u8> {
    let name = mail::DOC_HEADER.to_ascii_lowercase();
    let drop: Vec<(usize, usize)> = fields(raw).into_iter().filter(|f| f.0 == name || f.0 == "bcc").map(|f| (f.2, f.3)).collect();
    if drop.is_empty() {
        return raw.to_vec();
    }
    let mut out = Vec::with_capacity(raw.len());
    let mut pos = 0;
    for (a, b) in drop {
        out.extend_from_slice(&raw[pos..a]);
        pos = b;
    }
    out.extend_from_slice(&raw[pos..]);
    out
}

/// SHA-256 of `bytes` (hex).
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The document's PDF stored with draft `r` goes out with `attachments`
/// (same SHA-256); false when the draft row knows no PDF.
pub fn carries_pdf(r: &Row, attachments: &[mail::Attachment]) -> bool {
    match &r.sha256 {
        Some(sha) => attachments.iter().any(|a| sha256_hex(&a.bytes).eq_ignore_ascii_case(sha)),
        None => false,
    }
}

fn parse(value: &str) -> Option<(String, i64, String)> {
    let v: Vec<&str> = value.split_whitespace().collect();
    match v.as_slice() {
        [beleg, id, _art, token] if crate::db::ddl_drafts::KINDS.contains(beleg) && token.len() >= 16 && token.chars().all(|c| c.is_ascii_alphanumeric()) => {
            Some((beleg.to_string(), id.parse().ok()?, token.to_string()))
        }
        _ => None,
    }
}

/// The header of a raw message, if it carries one: (beleg, id, token).
pub fn header_of(raw: &[u8]) -> Option<(String, i64, String)> {
    parse(&header_line(raw)?)
}

/// The open (not yet sent) draft row of `token` for document `beleg` #`id`,
/// stored through mail account `konto_id` (the token is bound to it: a copy
/// of the draft in another account links nothing).
pub async fn find(db: &Db, beleg: &str, id: i64, token: &str, konto_id: i64) -> Result<Option<Row>> {
    if !available(&*db.schema().await) {
        return Ok(None);
    }
    let r = db
        .query_one(
            &format!("SELECT {COLS} FROM {TABLE} WHERE Token = ? AND Beleg = ? AND Beleg_ID = ? AND (Konto_ID = ? OR Konto_ID IS NULL)"),
            &[Value::Text(token.into()), Value::Text(beleg.into()), Value::Int(id), Value::Int(konto_id)],
        )
        .await?;
    Ok(r.as_ref().map(row).filter(|r| !r.versendet))
}

/// What is stored with a draft besides the mail.
#[derive(Debug, Clone, Default)]
pub struct Info {
    pub an: String,
    pub bcc: Option<String>,
    pub absender: String,
    pub betreff: String,
    /// purchase order in draft status: date, file and hash of the stored PDF,
    /// fingerprint of its lines (the hash of the attached PDF for any other
    /// document, see [`store`])
    pub datum: Option<chrono::NaiveDate>,
    pub datei: Option<String>,
    pub sha256: Option<String>,
    pub stand: Option<String>,
}

/// Result of [`store`].
#[derive(Debug, Clone, Serialize)]
pub struct Stored {
    pub ok: bool,
    pub entwurf: bool,
    /// the Drafts folder (as shown)
    pub ordner: String,
    pub konto: Option<String>,
    pub message_id: String,
    pub an: String,
    pub bcc: Option<String>,
    pub anhang: String,
    pub entwurf_id: i64,
}

fn cut(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Puts `message` into the Drafts folder of `s` (created when missing).
pub async fn append_draft<S: MailStore>(s: &mut S, message: &[u8]) -> Result<String> {
    let list = s.folders().await?;
    let tree = crate::mailapp::service::folder_tree(&list, None);
    crate::mailapp::service::save_draft(s, &tree, message, None).await
}

/// Stores the document mail `out` of `cfg`'s account as a draft (header,
/// APPEND into Drafts, row). `beleg`: rechnung | angebot | bestellung; `art`:
/// Rechnung | Erinnerung for invoices.
#[allow(clippy::too_many_arguments)]
pub async fn store(db: &Db, cfg: &mail::Config, actor: &Actor, beleg: &str, beleg_id: i64, art: Option<&str>, out: &mail::Outgoing, info: &Info) -> Result<Stored> {
    if !available(&*db.schema().await) {
        return Err(invalid("Als Entwurf speichern braucht die ElagER-Erweiterung v36 (ElagER einmal mit beschreibbarer Datenbank starten)"));
    }
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet: kein Entwurf"));
    }
    let token = uuid::Uuid::new_v4().simple().to_string();
    let mail::Built { mut message, message_id } = mail::build(cfg, out)?;
    message.headers_mut().set(mail::DocHeader(header_value(beleg, beleg_id, art, &token)));
    // the draft remembers the blind copy (as the mail app's drafts do)
    let bytes = with_bcc(message.formatted(), out);
    let konto = cfg.konto.clone();
    let folder = append(cfg, &bytes).await?;
    let mut tx = db.begin(&actor.user).await?;
    let opt = |s: Option<&str>, n: usize| s.map(|s| Value::Text(cut(s, n))).unwrap_or(Value::Null);
    let mut d = crud::Data::new();
    d.insert("beleg".into(), Value::Text(beleg.into()));
    d.insert("beleg_id".into(), Value::Int(beleg_id));
    d.insert("art".into(), opt(art, 12));
    d.insert("token".into(), Value::Text(token));
    d.insert("zeit".into(), Value::DateTime(crate::db::value::now()));
    d.insert("konto_id".into(), cfg.imap.as_ref().and_then(|r| r.as_ref().ok()).map(|(id, _)| Value::Int(*id)).unwrap_or(Value::Null));
    d.insert("konto".into(), opt(konto.as_deref(), 32));
    d.insert("ordner".into(), Value::Text(cut(&folder, 250)));
    d.insert("an".into(), Value::Text(cut(&info.an, 500)));
    d.insert("bcc".into(), opt(info.bcc.as_deref(), 250));
    d.insert("absender".into(), Value::Text(cut(&info.absender, 250)));
    d.insert("betreff".into(), Value::Text(cut(&info.betreff, 255)));
    d.insert("message_id".into(), Value::Text(cut(&message_id, 255)));
    d.insert("benutzer".into(), Value::Text(cut(&actor.user, 100)));
    d.insert("datum".into(), info.datum.map(Value::Date).unwrap_or(Value::Null));
    d.insert("datei".into(), opt(info.datei.as_deref(), 250));
    // the PDF that must go out with the draft (checked when the mail app sends it)
    let sha = info.sha256.clone().or_else(|| out.attachments.first().map(|a| sha256_hex(&a.bytes)));
    d.insert("sha256".into(), opt(sha.as_deref(), 64));
    d.insert("stand".into(), opt(info.stand.as_deref(), 64));
    let id = match crud::insert(&mut tx, TABLE, &d).await {
        Ok(id) => id,
        Err(e) => {
            tracing::error!("Entwurf zu {beleg} #{beleg_id} in „{folder}“ abgelegt, aber nicht vermerkt: {e}");
            return Err(anyhow!("Der Entwurf liegt in „{}“, ließ sich aber nicht am Beleg vermerken ({e}): wird er gesendet, trägt ElagER den Versand nicht ein", crate::imaputf7::display(&folder)));
        }
    };
    tx.commit().await?;
    tracing::info!("{beleg} #{beleg_id}: Mail als Entwurf in „{}“ abgelegt von {}", crate::imaputf7::display(&folder), actor.user);
    Ok(Stored {
        ok: true,
        entwurf: true,
        ordner: crate::imaputf7::display(&folder),
        konto,
        message_id,
        an: info.an.clone(),
        bcc: info.bcc.clone(),
        anhang: out.attachments.first().map(|a| a.name.clone()).unwrap_or_default(),
        entwurf_id: id,
    })
}

/// lettre leaves Bcc out of the formatted message: a draft keeps it.
fn with_bcc(bytes: Vec<u8>, out: &mail::Outgoing) -> Vec<u8> {
    if out.bcc.is_empty() {
        return bytes;
    }
    let list = out.bcc.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", ");
    if list.contains(['\r', '\n']) {
        return bytes;
    }
    let mut v = format!("Bcc: {list}\r\n").into_bytes();
    v.extend(bytes);
    v
}

/// APPEND into the Drafts folder of the account of `cfg`.
async fn append(cfg: &mail::Config, bytes: &[u8]) -> Result<String> {
    #[cfg(test)]
    if let Some(stub) = &cfg.drafts_stub {
        let mut s = stub.lock().await;
        return append_draft(&mut *s, bytes).await;
    }
    let (konto_id, settings) = match &cfg.imap {
        None => return Err(invalid("Als Entwurf speichern braucht ein Mailkonto mit IMAP (Einstellungen → Mail)")),
        Some(Err(e)) => return Err(conflict(format!("Entwurf nicht möglich: {e}"))),
        Some(Ok(x)) => x.clone(),
    };
    let run = async {
        let mut s = crate::mailapp::imapstore::ImapStore::connect(&settings).await?;
        let r = append_draft(&mut s, bytes).await;
        s.logout().await;
        r
    };
    let r = tokio::time::timeout(std::time::Duration::from_secs(60), run)
        .await
        .map_err(|_| anyhow!("IMAP-Server {} antwortet nicht (Zeitüberschreitung nach 60 s)", settings.host))?;
    // the mail app's tree knows a newly created Drafts folder after this
    crate::mailapp::forget_tree(konto_id);
    r
}

/// What the mail app sent (for the send log of the document).
#[derive(Debug, Clone, Default)]
pub struct SentInfo {
    pub message_id: String,
    pub an: String,
    pub bcc: Option<String>,
    pub absender: String,
    pub betreff: String,
    /// the mail account that sent (short name)
    pub konto: Option<String>,
}

/// After the mail app sent the draft `r`: the draft row is marked sent –
/// only if it was not yet (two sends of the same draft enter one) – then the
/// send log of the document gets its row (and a purchase order still in
/// draft status is marked sent with the PDF stored with the draft). Returns
/// the projects for the copy into their mail folders and warnings.
pub async fn record_send(db: &Db, store: &super::invoice::Store, actor: &Actor, r: &Row, sent: &SentInfo) -> Result<(Vec<i64>, Vec<String>)> {
    if !crate::db::ddl_drafts::KINDS.contains(&r.beleg.as_str()) {
        return Err(invalid(format!("Unbekannter Beleg {}", r.beleg)));
    }
    let mut tx = db.begin(&actor.user).await?;
    let n = tx
        .execute(
            &format!("UPDATE {TABLE} SET Versendet = ?, Versand_Message_ID = ? WHERE ID = ? AND Versendet IS NULL"),
            &[Value::DateTime(crate::db::value::now()), Value::Text(cut(&sent.message_id, 255)), Value::Int(r.id)],
        )
        .await?
        .rows_affected;
    tx.commit().await?;
    if n != 1 {
        return Err(conflict(format!("Der Entwurf zu {} #{} ist schon als versendet eingetragen: nicht noch einmal", r.beleg, r.beleg_id)));
    }
    let logged = match r.beleg.as_str() {
        "rechnung" => super::invoice_mail::log_from_draft(db, actor, r, sent).await,
        "angebot" => super::offer::log_from_draft(db, actor, r, sent).await,
        _ => super::purchase_order::log_from_draft(db, store, actor, r, sent).await,
    };
    if logged.is_err() {
        // not entered: the draft row counts as open again
        let undo = async {
            let mut tx = db.begin(&actor.user).await?;
            tx.execute(&format!("UPDATE {TABLE} SET Versendet = NULL, Versand_Message_ID = NULL WHERE ID = ?"), &[Value::Int(r.id)]).await?;
            tx.commit().await
        };
        if let Err(e) = undo.await {
            tracing::error!("Belegentwurf #{}: Versendet nicht zurückgesetzt: {e:#}", r.id);
        }
    }
    logged
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trip() {
        let v = header_value("rechnung", 42, Some("Rechnung"), "0123456789abcdef0123456789abcdef");
        let raw = format!("From: a@b\r\n{}: {v}\r\nSubject: x\r\n\r\nText\r\n", mail::DOC_HEADER);
        assert_eq!(header_of(raw.as_bytes()), Some(("rechnung".into(), 42, "0123456789abcdef0123456789abcdef".into())));
        // only in the header, only known documents, only a real token
        assert_eq!(header_of(format!("Subject: x\r\n\r\n{}: {v}\r\n", mail::DOC_HEADER).as_bytes()), None);
        assert_eq!(header_of(b"X-ElageR-Beleg: kiste 1 - 0123456789abcdef0123\r\n\r\n"), None);
        assert_eq!(header_of(b"X-ElageR-Beleg: rechnung 1 - kurz\r\n\r\n"), None);
        // folded over lines (RFC 5322), also with LF only
        let folded = "From: a@b\r\nX-ElageR-Beleg: rechnung 42\r\n Rechnung\r\n\t0123456789abcdef0123456789abcdef\r\nSubject: x\r\n\r\nText\r\n";
        assert_eq!(header_of(folded.as_bytes()), Some(("rechnung".into(), 42, "0123456789abcdef0123456789abcdef".into())));
        assert_eq!(header_of(folded.replace("\r\n", "\n").as_bytes()).map(|h| h.1), Some(42));
    }

    /// A message forwarded as attachment loses the token and the Bcc of the
    /// draft (also folded), nothing else.
    #[test]
    fn private_headers_removed() {
        let raw = "Bcc: buero@example.org,\r\n chef@example.org\r\nFrom: a@b\r\nX-ElageR-Beleg: rechnung 42 Rechnung\r\n 0123456789abcdef0123456789abcdef\r\nSubject: x\r\n\r\nBcc: im Text bleibt\r\n";
        let out = String::from_utf8(without_private_headers(raw.as_bytes())).unwrap();
        assert_eq!(out, "From: a@b\r\nSubject: x\r\n\r\nBcc: im Text bleibt\r\n");
        assert_eq!(without_private_headers(b"From: a@b\r\n\r\nx"), b"From: a@b\r\n\r\nx");
    }
}
