// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Mails assigned to a project, an invoice or a purchase order
//! (`elager_mail_link`, extension v34; the mail app, `crate::mailapp`).
//!
//! A link names the mail by its Message-ID within a mail account (the stable
//! key) and keeps where it was seen (folder, UID, UIDVALIDITY) plus subject,
//! sender and date as a snapshot, so a list of a project's mails needs no IMAP.
//! [`list_for_target`] is what other views use (e.g. a project's tab "Mails").

use super::{conflict, invalid, not_found, Actor};
use crate::db::{crud, Db, Row, RowExt, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};

pub const TABLE: &str = "elager_mail_link";

/// Target kinds (`Ziel_Art`) and the table of their ID.
pub const TARGETS: &[(&str, &str, &str)] = &[("projekt", "projekt", "Projekt"), ("rechnung", "elager_rechnung", "Rechnung"), ("bestellung", "elager_bestellung", "Bestellung")];

/// One link.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct MailLink {
    pub id: i64,
    pub konto_id: i64,
    pub konto: Option<String>,
    pub ordner: Option<String>,
    pub uid: Option<i64>,
    pub uidvalidity: Option<i64>,
    pub message_id: String,
    pub betreff: Option<String>,
    pub absender: Option<String>,
    pub datum: Option<String>,
    pub ziel_art: String,
    pub ziel_id: i64,
    pub erstellt_von: Option<String>,
}

/// A new link (GUI, REST).
#[derive(Debug, Clone, Deserialize, Default)]
pub struct NewLink {
    pub konto_id: i64,
    #[serde(default)]
    pub konto: Option<String>,
    #[serde(default)]
    pub ordner: Option<String>,
    #[serde(default)]
    pub uid: Option<i64>,
    #[serde(default)]
    pub uidvalidity: Option<i64>,
    pub message_id: String,
    #[serde(default)]
    pub betreff: Option<String>,
    #[serde(default)]
    pub absender: Option<String>,
    #[serde(default)]
    pub datum: Option<String>,
    pub ziel_art: String,
    pub ziel_id: i64,
}

const COLS: &str = "ID, Konto_ID, Konto, Ordner, Uid, Uidvalidity, Message_ID, Betreff, Absender, Datum, Ziel_Art, Ziel_ID, Erstellt_Von";

/// The table exists (extension v34).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE)
}

fn of(r: &Row) -> MailLink {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    MailLink {
        id: r.int("id").unwrap_or_default(),
        konto_id: r.int("konto_id").unwrap_or_default(),
        konto: t("konto"),
        ordner: t("ordner"),
        uid: r.int("uid"),
        uidvalidity: r.int("uidvalidity"),
        message_id: t("message_id").unwrap_or_default(),
        betreff: t("betreff"),
        absender: t("absender"),
        datum: t("datum"),
        ziel_art: t("ziel_art").unwrap_or_default(),
        ziel_id: r.int("ziel_id").unwrap_or_default(),
        erstellt_von: t("erstellt_von"),
    }
}

/// The table of target kind `art`, or an error naming the kinds.
fn target_table(art: &str) -> Result<&'static str> {
    TARGETS
        .iter()
        .find(|(k, _, _)| *k == art)
        .map(|(_, t, _)| *t)
        .ok_or_else(|| invalid(format!("Unbekannte Zuordnung „{art}“ (möglich: {})", TARGETS.iter().map(|t| t.0).collect::<Vec<_>>().join(", "))))
}

/// The mails of a project, an invoice or a purchase order, newest first
/// (empty before v34).
pub async fn list_for_target(db: &Db, art: &str, id: i64) -> Result<Vec<MailLink>> {
    target_table(art)?;
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let rows = db.query(&format!("SELECT {COLS} FROM {TABLE} WHERE Ziel_Art = ? AND Ziel_ID = ? ORDER BY Datum DESC, ID DESC"), &[Value::Text(art.into()), Value::Int(id)]).await?;
    Ok(rows.iter().map(of).collect())
}

/// The links of one mail (all accounts if `konto_id` is None).
pub async fn list_for_message(db: &Db, konto_id: Option<i64>, message_id: &str) -> Result<Vec<MailLink>> {
    if !available(&*db.schema().await) || message_id.trim().is_empty() {
        return Ok(Vec::new());
    }
    let rows = match konto_id {
        Some(k) => db.query(&format!("SELECT {COLS} FROM {TABLE} WHERE Konto_ID = ? AND Message_ID = ? ORDER BY ID"), &[Value::Int(k), Value::Text(message_id.trim().into())]).await?,
        None => db.query(&format!("SELECT {COLS} FROM {TABLE} WHERE Message_ID = ? ORDER BY ID"), &[Value::Text(message_id.trim().into())]).await?,
    };
    Ok(rows.iter().map(of).collect())
}

/// A text cut to `max` characters (None when empty).
fn cut(s: Option<String>, max: usize) -> Option<String> {
    s.map(|s| s.replace(['\r', '\n'], " ").trim().chars().take(max).collect::<String>()).filter(|s| !s.is_empty())
}

/// Assigns a mail; the target must exist, the same mail is assigned to the
/// same target only once.
pub async fn add(db: &Db, actor: &Actor, n: &NewLink) -> Result<MailLink> {
    if !available(&*db.schema().await) {
        return Err(invalid("Mails zuordnen braucht die ElagER-Erweiterung v34 (ElagER einmal mit beschreibbarer Datenbank starten)"));
    }
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet: Zuordnungen lassen sich nicht speichern"));
    }
    let art = n.ziel_art.trim().to_lowercase();
    let table = target_table(&art)?;
    let mid = n.message_id.trim();
    if mid.is_empty() || mid.len() > 250 || mid.chars().any(char::is_control) {
        return Err(invalid("Message-ID fehlt oder ist ungültig"));
    }
    let mut tx = db.begin(&actor.user).await?;
    if tx.query_one(&format!("SELECT ID FROM {table} WHERE ID = ?"), &[Value::Int(n.ziel_id)]).await?.is_none() {
        let label = TARGETS.iter().find(|t| t.0 == art).map(|t| t.2).unwrap_or("Ziel");
        return Err(not_found(format!("{label} #{} nicht gefunden", n.ziel_id)));
    }
    let dup = tx
        .query_one(
            &format!("SELECT ID FROM {TABLE} WHERE Konto_ID = ? AND Message_ID = ? AND Ziel_Art = ? AND Ziel_ID = ?"),
            &[Value::Int(n.konto_id), Value::Text(mid.into()), Value::Text(art.clone()), Value::Int(n.ziel_id)],
        )
        .await?;
    let id = match dup.and_then(|r| r.int("id")) {
        Some(id) => id,
        None => {
            let t = |v: Option<String>| v.map(Value::Text).unwrap_or(Value::Null);
            let i = |v: Option<i64>| v.map(Value::Int).unwrap_or(Value::Null);
            let d = crate::data! {
                "konto_id" => n.konto_id, "konto" => t(cut(n.konto.clone(), 32)), "ordner" => t(cut(n.ordner.clone(), 250)),
                "uid" => i(n.uid), "uidvalidity" => i(n.uidvalidity), "message_id" => mid.to_string(),
                "betreff" => t(cut(n.betreff.clone(), 250)), "absender" => t(cut(n.absender.clone(), 250)), "datum" => t(cut(n.datum.clone(), 40)),
                "ziel_art" => art.clone(), "ziel_id" => n.ziel_id, "erstellt_von" => t(cut(Some(actor.user.clone()), 100)),
            };
            crud::insert(&mut tx, TABLE, &d).await?
        }
    };
    let r = tx.query_one(&format!("SELECT {COLS} FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)]).await?.ok_or_else(|| not_found("Zuordnung verschwunden"))?;
    tx.commit().await?;
    Ok(of(&r))
}

/// Removes a link.
pub async fn delete(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    if !available(&*db.schema().await) {
        return Err(not_found(format!("Zuordnung #{id} nicht gefunden")));
    }
    let mut tx = db.begin(&actor.user).await?;
    if crud::lock_row(&mut tx, TABLE, id).await?.is_none() {
        return Err(not_found(format!("Zuordnung #{id} nicht gefunden")));
    }
    crud::delete(&mut tx, TABLE, id).await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn link_list_unlink() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        db.execute_raw("INSERT INTO projekt (ID, Bezeichnung) VALUES (7, 'Testprojekt')").await.unwrap();
        let a = Actor::new("Anna");
        let n = NewLink { konto_id: 1, konto: Some("haupt".into()), ordner: Some("INBOX".into()), uid: Some(42), uidvalidity: Some(9), message_id: "<a@b>".into(), betreff: Some("Platine\r\nRev B".into()), ziel_art: "projekt".into(), ziel_id: 7, ..Default::default() };
        let l = add(&db, &a, &n).await.unwrap();
        assert_eq!((l.ziel_art.as_str(), l.ziel_id, l.betreff.as_deref(), l.erstellt_von.as_deref()), ("projekt", 7, Some("Platine  Rev B"), Some("Anna")));
        // the same mail twice: one link
        let again = add(&db, &a, &n).await.unwrap();
        assert_eq!(again.id, l.id);
        assert_eq!(list_for_target(&db, "projekt", 7).await.unwrap().len(), 1);
        assert_eq!(list_for_message(&db, Some(1), "<a@b>").await.unwrap().len(), 1);
        assert!(list_for_message(&db, Some(2), "<a@b>").await.unwrap().is_empty());
        // unknown target, unknown kind
        let e = add(&db, &a, &NewLink { ziel_id: 8, ..n.clone() }).await.unwrap_err().to_string();
        assert!(e.contains("Projekt #8"), "{e}");
        let e = add(&db, &a, &NewLink { ziel_art: "kunde".into(), ..n.clone() }).await.unwrap_err().to_string();
        assert!(e.contains("Unbekannte Zuordnung"), "{e}");
        delete(&db, &a, l.id).await.unwrap();
        assert!(list_for_target(&db, "projekt", 7).await.unwrap().is_empty());
    }
}
