// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Writing the knowledge base (EleLa table `wissen`) for the AI: list, write
//! with optimistic concurrency, append notes, history from the audit trail.
//!
//! The storage is the GUI's: one row of `wissen` per page (`Bezeichnung` =
//! title, `Thema` = category path, `Beschreibung` = Markdown), written through
//! the same checks as the generic endpoints (`/t/wissen`, [`misc::generic_save_tx`]:
//! names trimmed and not empty, column lengths of the schema) with the EleLa
//! stamps (`IDGUID`, `IDGUIDT`, `AendDatum`) filled by [`crate::db::crud`].
//! Other columns (`Status`, `Handbuch`, `TecData`, …) are never touched.
//!
//! - **Base:** SHA-256 of title, category and text ([`base_of`]). A write of an
//!   existing page names the base it worked on and is refused (conflict) when
//!   the page changed meanwhile – by the GUI, EleLa or another AI.
//! - **Append** needs no base: the note is added to the text as it is under the
//!   row lock, so nothing written meanwhile is lost.
//! - Titles compare trimmed and case-insensitively, as wiki links resolve them
//!   (`[[Title]]`); a second page with the same title is refused.
//! - **History:** the ElageR extension's audit trail (`elager_audit`) records who
//!   changed a page when; earlier texts are not kept.

use super::{conflict, invalid, misc, not_found, Actor};
use crate::db::crud::{self, Data};
use crate::db::{Db, Row, RowExt, Tx, Value};
use anyhow::Result;
use serde::Serialize;
use sha2::Digest;

const TABLE: &str = "wissen";

/// Largest text of a page in bytes. The GUI has no limit of its own beyond its
/// request size (2 MiB of JSON); 1 MiB as for the pages of a project wiki.
pub const TEXT_MAX: usize = 1 << 20;

/// Knowledge writes of this process one after another: two notes creating the
/// same page must not create it twice (`wissen` has no unique index on the title).
static WRITE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// State of a page that a change names: SHA-256 (hex) of title, category and text.
pub fn base_of(row: &Row) -> String {
    let mut h = sha2::Sha256::new();
    for (i, k) in ["bezeichnung", "thema", "beschreibung"].iter().enumerate() {
        if i > 0 {
            h.update([0u8]);
        }
        h.update(row.text(k).unwrap_or_default().as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A page in the list (no text).
#[derive(Debug, Serialize)]
pub struct Entry {
    pub id: i64,
    pub title: String,
    pub topic: Option<String>,
    /// Length of the text in characters
    pub chars: usize,
    pub changed: Option<serde_json::Value>,
}

/// Pages, optionally filtered: `q` searches title, category and text, `topic`
/// is a category path (sub-categories included, "" = without category).
pub async fn list(db: &Db, q: Option<&str>, topic: Option<&str>, limit: usize) -> Result<Vec<Entry>> {
    let rows = misc::knowledge(db, q, topic).await?;
    Ok(rows
        .iter()
        .take(limit)
        .map(|r| Entry {
            id: r.int("id").unwrap_or(0),
            title: r.text("bezeichnung").unwrap_or_default(),
            topic: r.text("thema").filter(|t| !t.trim().is_empty()),
            chars: r.text("beschreibung").map(|t| t.chars().count()).unwrap_or(0),
            changed: r.get("aenddatum").map(Value::to_json),
        })
        .collect())
}

/// What a change did.
#[derive(Debug, Serialize)]
pub struct Saved {
    pub id: i64,
    pub title: String,
    /// The base of the page now (for the next write).
    pub base: String,
    pub created: bool,
    /// Nothing differed: nothing written (the change date stays).
    pub unchanged: bool,
}

/// A write of [`write`]: the page by `id`, else by `title` (missing: created).
#[derive(Debug, Default)]
pub struct Write {
    pub id: Option<i64>,
    pub title: Option<String>,
    /// Rename an existing page.
    pub new_title: Option<String>,
    /// Some(None): clear the category; None: keep it.
    pub topic: Option<Option<String>>,
    /// The whole new text; None: keep it.
    pub markdown: Option<String>,
    /// The base the change worked on; required for an existing page.
    pub expected_base: Option<String>,
}

fn clean_title(t: &str) -> Result<String> {
    let t = t.trim();
    if t.is_empty() {
        return Err(invalid("Der Titel des Wissenseintrags darf nicht leer sein"));
    }
    Ok(t.to_string())
}

fn check_size(text: &str, what: &str) -> Result<()> {
    if text.len() > TEXT_MAX {
        return Err(invalid(format!("{what} ist zu groß (höchstens {} KiB)", TEXT_MAX >> 10)));
    }
    Ok(())
}

/// The id of the page with this title (case-insensitive; the oldest of equal ones).
async fn find_title(tx: &mut Tx, title: &str, except: Option<i64>) -> Result<Option<i64>> {
    let k = super::wiki::title_key(title);
    let rows = tx.query("SELECT ID, Bezeichnung FROM wissen ORDER BY ID", &[]).await?;
    Ok(rows
        .iter()
        .filter(|r| r.int("id") != except)
        .find(|r| super::wiki::title_key(&r.text("bezeichnung").unwrap_or_default()) == k)
        .and_then(|r| r.int("id")))
}

/// The page by id or title, locked until the end of the transaction. None: no page
/// of that title (a missing id is an error).
async fn locate(tx: &mut Tx, id: Option<i64>, title: Option<&str>) -> Result<Option<Row>> {
    let id = match (id, title.map(str::trim).filter(|t| !t.is_empty())) {
        (Some(id), _) => id,
        (None, Some(t)) => match find_title(tx, t, None).await? {
            Some(id) => id,
            None => return Ok(None),
        },
        (None, None) => return Err(invalid("Id oder Titel des Wissenseintrags fehlt")),
    };
    match crud::lock_row(tx, TABLE, id).await? {
        Some(r) => Ok(Some(r)),
        None => Err(not_found(format!("Wissenseintrag #{id} nicht gefunden"))),
    }
}

fn topic_value(tx: &Tx, topic: Option<&str>) -> Value {
    let path = misc::family_path(topic.unwrap_or_default()).join("/");
    if path.is_empty() {
        tx.schema.coerce(TABLE, "thema", Value::Null)
    } else {
        Value::Text(path)
    }
}

/// Stores `data` through the checks of the generic endpoints; returns the id.
async fn store(tx: &mut Tx, id: Option<i64>, mut data: Data) -> Result<i64> {
    misc::prepare_generic(TABLE, id, &mut data)?;
    misc::generic_save_tx(tx, TABLE, id, &mut data).await
}

async fn finish(mut tx: Tx, id: i64, created: bool, unchanged: bool) -> Result<Saved> {
    let row = crud::lock_row(&mut tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Wissenseintrag #{id} nicht gefunden")))?;
    tx.commit().await?;
    Ok(Saved { id, title: row.text("bezeichnung").unwrap_or_default(), base: base_of(&row), created, unchanged })
}

/// Creates a page or changes title, category and text of one. An existing page
/// needs the base it was read with; changed meanwhile → conflict, nothing written.
pub async fn write(db: &Db, actor: &Actor, w: Write) -> Result<Saved> {
    if let Some(m) = &w.markdown {
        check_size(m, "Der Text")?;
    }
    if w.new_title.is_none() && w.topic.is_none() && w.markdown.is_none() {
        return Err(invalid("Nichts zu ändern: markdown, new_title oder topic angeben"));
    }
    let new_title = w.new_title.as_deref().map(clean_title).transpose()?;
    let _one = WRITE_LOCK.lock().await;
    let mut tx = db.begin(&actor.user).await?;
    let expected = w.expected_base.as_deref().map(str::trim).filter(|b| !b.is_empty());
    match locate(&mut tx, w.id, w.title.as_deref()).await? {
        Some(row) => {
            let id = row.int("id").unwrap_or(0);
            let title = row.text("bezeichnung").unwrap_or_default();
            let Some(expected) = expected else {
                return Err(conflict(format!(
                    "Den Wissenseintrag „{title}“ (#{id}) gibt es schon – erst mit knowledge_page lesen und dessen base als expected_base mitgeben; nichts gespeichert"
                )));
            };
            if expected != base_of(&row) {
                let when = row.text("aenddatum").map(|d| format!(" (zuletzt geändert am {d})")).unwrap_or_default();
                return Err(conflict(format!(
                    "Der Wissenseintrag „{title}“ wurde inzwischen geändert{when} – neu lesen und noch einmal versuchen; nichts gespeichert"
                )));
            }
            let mut data = Data::new();
            if let Some(t) = new_title.filter(|t| *t != title) {
                if let Some(other) = find_title(&mut tx, &t, Some(id)).await? {
                    return Err(conflict(format!("Einen Wissenseintrag „{t}“ gibt es schon (#{other})")));
                }
                data.insert("bezeichnung".into(), Value::Text(t));
            }
            if let Some(topic) = &w.topic {
                let v = topic_value(&tx, topic.as_deref());
                if v.to_text().unwrap_or_default() != row.text("thema").unwrap_or_default().trim() {
                    data.insert("thema".into(), v);
                }
            }
            if let Some(m) = w.markdown.filter(|m| Some(m) != row.text("beschreibung").as_ref()) {
                data.insert("beschreibung".into(), Value::Text(m));
            }
            let unchanged = data.is_empty();
            if !unchanged {
                store(&mut tx, Some(id), data).await?;
            }
            finish(tx, id, false, unchanged).await
        }
        None => {
            let title = w.title.as_deref().map(clean_title).transpose()?.ok_or_else(|| invalid("Titel des neuen Wissenseintrags fehlt"))?;
            if expected.is_some() {
                return Err(conflict(format!("Den Wissenseintrag „{title}“ gibt es nicht (mehr) – ohne expected_base neu anlegen oder neu suchen; nichts gespeichert")));
            }
            let title = new_title.unwrap_or(title);
            if let Some(other) = find_title(&mut tx, &title, None).await? {
                return Err(conflict(format!("Einen Wissenseintrag „{title}“ gibt es schon (#{other})")));
            }
            let markdown = w.markdown.ok_or_else(|| invalid("Parameter markdown fehlt (Text der neuen Seite)"))?;
            let mut data = crate::data! {"bezeichnung" => title, "beschreibung" => markdown};
            if let Some(Some(t)) = &w.topic {
                let v = topic_value(&tx, Some(t));
                if v.to_text().is_some() {
                    data.insert("thema".into(), v);
                }
            }
            let id = store(&mut tx, None, data).await?;
            finish(tx, id, true, false).await
        }
    }
}

/// Appends a note (`## <YYYY-MM-DD HH:MM> – <heading>`, who noted it, the text)
/// to the page by `id` or `title`, creating a page of that title (in `topic`)
/// when there is none. No base: applied to the text as it is under the row lock.
pub async fn append(db: &Db, actor: &Actor, id: Option<i64>, title: Option<&str>, text: &str, heading: Option<&str>, topic: Option<&str>, ai: bool) -> Result<Saved> {
    if text.trim().is_empty() {
        return Err(invalid("Der Text zum Ergänzen ist leer"));
    }
    check_size(text, "Der Text")?;
    let heading = heading.and_then(super::wiki::note_title);
    let section = super::wiki::note_section(text, heading.as_deref(), &actor.user, ai, chrono::Local::now());
    let _one = WRITE_LOCK.lock().await;
    let mut tx = db.begin(&actor.user).await?;
    match locate(&mut tx, id, title).await? {
        Some(row) => {
            let id = row.int("id").unwrap_or(0);
            let name = row.text("bezeichnung").unwrap_or_default();
            let old = row.text("beschreibung").unwrap_or_default();
            let old = old.trim_end();
            let content = if old.is_empty() { section } else { format!("{old}\n\n{section}") };
            if content.len() > TEXT_MAX {
                return Err(invalid(format!("Der Wissenseintrag „{name}“ würde zu groß (höchstens {} KiB) – einen neuen Eintrag nehmen", TEXT_MAX >> 10)));
            }
            store(&mut tx, Some(id), crate::data! {"beschreibung" => content}).await?;
            finish(tx, id, false, false).await
        }
        None => {
            let title = clean_title(title.unwrap_or_default())?;
            let mut data = crate::data! {"bezeichnung" => title, "beschreibung" => section};
            let v = topic_value(&tx, topic);
            if v.to_text().is_some() {
                data.insert("thema".into(), v);
            }
            let id = store(&mut tx, None, data).await?;
            finish(tx, id, true, false).await
        }
    }
}

/// One change of a page in the audit trail.
#[derive(Debug, Serialize)]
pub struct Change {
    pub ts: serde_json::Value,
    pub user: Option<String>,
    /// angelegt, geändert, gelöscht
    pub action: &'static str,
}

#[derive(Debug, Serialize)]
pub struct History {
    pub id: i64,
    /// None: the page is gone (deleted)
    pub title: Option<String>,
    /// The audit trail exists (ElageR extension installed).
    pub available: bool,
    pub changes: Vec<Change>,
    pub note: &'static str,
}

/// Who changed a page when, newest first (audit trail of the ElageR extension).
/// By id also for a deleted page.
pub async fn history(db: &Db, id: Option<i64>, title: Option<&str>, limit: i64) -> Result<History> {
    let id = match (id, title.map(str::trim).filter(|t| !t.is_empty())) {
        (Some(id), _) => id,
        (None, Some(t)) => super::wiki::page(db, None, Some(t)).await?.row.int("id").unwrap_or(0),
        (None, None) => return Err(invalid("Id oder Titel des Wissenseintrags fehlt")),
    };
    let title = db.query_one("SELECT Bezeichnung FROM wissen WHERE ID = ?", &[Value::Int(id)]).await?.and_then(|r| r.text("bezeichnung"));
    let available = db.schema().await.has_table("elager_audit");
    let changes: Vec<Change> = misc::audit(db, Some(TABLE), Some(id), limit)
        .await?
        .iter()
        .map(|r| Change {
            ts: r.get("ts").map(Value::to_json).unwrap_or(serde_json::Value::Null),
            user: r.text("username"),
            action: match r.text("op").as_deref().map(str::trim) {
                Some("I") => "angelegt",
                Some("D") => "gelöscht",
                _ => "geändert",
            },
        })
        .collect();
    if title.is_none() && changes.is_empty() {
        return Err(not_found(format!("Wissenseintrag #{id} nicht gefunden")));
    }
    let note = if available {
        "Nur wer wann geändert hat – frühere Texte speichert die Wissensdatenbank nicht"
    } else {
        "Kein Änderungsprotokoll: die ElageR-Erweiterung ist nicht installiert"
    };
    Ok(History { id, title, available, changes, note })
}
