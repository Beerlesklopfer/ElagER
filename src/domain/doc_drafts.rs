// SPDX-FileCopyrightText: 2026 ElageR contributors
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
//!   row, so only a draft ElageR made links back to a document.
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
    pub datum: Option<chrono::NaiveDate>,
    pub datei: Option<String>,
    pub sha256: Option<String>,
    pub stand: Option<String>,
    pub versendet: bool,
}

const COLS: &str = "ID, Beleg, Beleg_ID, Art, Token, Zeit, Konto, Ordner, An, Betreff, Benutzer, Datum, Datei, Sha256, Stand, Versendet, Versand_Message_ID";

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

/// The value of the header of a raw message, if it carries a valid one.
pub fn header_line(raw: &[u8]) -> Option<String> {
    let head_end = raw.windows(4).position(|w| w == b"\r\n\r\n").or_else(|| raw.windows(2).position(|w| w == b"\n\n")).unwrap_or(raw.len());
    let head = String::from_utf8_lossy(&raw[..head_end]);
    let prefix = format!("{}:", mail::DOC_HEADER.to_ascii_lowercase());
    let line = head.lines().find(|l| l.to_ascii_lowercase().starts_with(&prefix))?;
    let value = line[prefix.len()..].trim().to_string();
    parse(&value).map(|_| value)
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

/// The open (not yet sent) draft row of `token` for document `beleg` #`id`.
pub async fn find(db: &Db, beleg: &str, id: i64, token: &str) -> Result<Option<Row>> {
    if !available(&*db.schema().await) {
        return Ok(None);
    }
    let r = db
        .query_one(&format!("SELECT {COLS} FROM {TABLE} WHERE Token = ? AND Beleg = ? AND Beleg_ID = ?"), &[Value::Text(token.into()), Value::Text(beleg.into()), Value::Int(id)])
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
    /// fingerprint of its lines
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
        return Err(invalid("Als Entwurf speichern braucht die ElageR-Erweiterung v36 (ElageR einmal mit beschreibbarer Datenbank starten)"));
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
    d.insert("sha256".into(), opt(info.sha256.as_deref(), 64));
    d.insert("stand".into(), opt(info.stand.as_deref(), 64));
    let id = match crud::insert(&mut tx, TABLE, &d).await {
        Ok(id) => id,
        Err(e) => {
            tracing::error!("Entwurf zu {beleg} #{beleg_id} in „{folder}“ abgelegt, aber nicht vermerkt: {e}");
            return Err(anyhow!("Der Entwurf liegt in „{}“, ließ sich aber nicht am Beleg vermerken ({e}): wird er gesendet, trägt ElageR den Versand nicht ein", crate::imaputf7::display(&folder)));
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
}

/// After the mail app sent the draft `r`: the send log of the document gets
/// its row (and a purchase order still in draft status is marked sent with
/// the PDF stored with the draft), the draft row is marked sent. Returns the
/// projects for the copy into their mail folders and warnings.
pub async fn record_send(db: &Db, store: &super::invoice::Store, actor: &Actor, r: &Row, sent: &SentInfo) -> Result<(Vec<i64>, Vec<String>)> {
    let (projects, warnings) = match r.beleg.as_str() {
        "rechnung" => super::invoice_mail::log_from_draft(db, actor, r, sent).await?,
        "angebot" => super::offer::log_from_draft(db, actor, r, sent).await?,
        "bestellung" => super::purchase_order::log_from_draft(db, store, actor, r, sent).await?,
        o => return Err(invalid(format!("Unbekannter Beleg {o}"))),
    };
    let mut tx = db.begin(&actor.user).await?;
    let d = crate::data! {"versendet" => Value::DateTime(crate::db::value::now()), "versand_message_id" => cut(&sent.message_id, 255)};
    crud::update(&mut tx, TABLE, r.id, &d).await?;
    tx.commit().await?;
    Ok((projects, warnings))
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
    }
}
