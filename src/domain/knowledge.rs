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
use crate::db::{Backend, Db, Row, RowExt, Tx, Value};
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

/// Largest text in bytes the column `wissen.Beschreibung` of this database
/// holds, at most [`TEXT_MAX`]: EleLa's `TEXT` ends at 64 KiB on MySQL (strict
/// mode refuses more, otherwise MySQL cuts it off).
pub fn text_limit(backend: Backend, schema: &crate::db::Schema) -> usize {
    let ty = schema.table(TABLE).and_then(|t| t.col("beschreibung")).map(|c| c.sql_type.to_lowercase()).unwrap_or_default();
    let col = match (backend, ty.as_str()) {
        (Backend::MySql, "tinytext") => 255,
        (Backend::MySql, "text") => 65_535,
        (Backend::MySql, "mediumtext") => 16_777_215,
        _ => usize::MAX,
    };
    col.min(TEXT_MAX)
}

fn limit_text(limit: usize) -> String {
    match limit < TEXT_MAX {
        true => format!("höchstens {limit} Bytes – mehr nimmt die Spalte Beschreibung in dieser Datenbank nicht auf"),
        false => format!("höchstens {} KiB", limit >> 10),
    }
}

fn check_size(text: &str, limit: usize, what: &str) -> Result<()> {
    if text.len() > limit {
        return Err(invalid(format!("{what} ist zu groß ({})", limit_text(limit))));
    }
    Ok(())
}

/// The id of the page with this title among `rows` (case-insensitive; the oldest of equal ones).
fn pick_title(rows: &[Row], title: &str, except: Option<i64>) -> Option<i64> {
    let k = super::wiki::title_key(title);
    rows.iter()
        .filter(|r| r.int("id") != except)
        .find(|r| super::wiki::title_key(&r.text("bezeichnung").unwrap_or_default()) == k)
        .and_then(|r| r.int("id"))
}

const TITLES: &str = "SELECT ID, Bezeichnung FROM wissen ORDER BY ID";

async fn find_title(tx: &mut Tx, title: &str, except: Option<i64>) -> Result<Option<i64>> {
    Ok(pick_title(&tx.query(TITLES, &[]).await?, title, except))
}

/// The page by id or title, locked until the end of the transaction. None: no page
/// of that title (a missing id is an error).
async fn locate(tx: &mut Tx, id: Option<i64>, title: Option<&str>) -> Result<Option<Row>> {
    let title = title.map(str::trim).filter(|t| !t.is_empty());
    let id = match (id, title) {
        (Some(id), _) => id,
        (None, Some(t)) => match find_title(tx, t, None).await? {
            Some(id) => id,
            None => return Ok(None),
        },
        (None, None) => return Err(invalid("Id oder Titel des Wissenseintrags fehlt")),
    };
    let row = crud::lock_row(tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Wissenseintrag #{id} nicht gefunden")))?;
    // both given: they must name the same page (a rename is new_title)
    if let Some(t) = title {
        let name = row.text("bezeichnung").unwrap_or_default();
        if super::wiki::title_key(t) != super::wiki::title_key(&name) {
            return Err(invalid(format!("Id #{id} ist der Wissenseintrag „{name}“, nicht „{t}“ – nur eins angeben (umbenennen: new_title)")));
        }
    }
    Ok(Some(row))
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

/// Re-reads the page, checks that the database kept the text `written` as it was
/// sent (no column cut it off; otherwise rolled back) and commits.
async fn finish(mut tx: Tx, id: i64, created: bool, unchanged: bool, written: Option<&str>) -> Result<Saved> {
    let row = crud::lock_row(&mut tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Wissenseintrag #{id} nicht gefunden")))?;
    if let Some(w) = written {
        if row.text("beschreibung").as_deref() != Some(w) {
            // dropping the transaction rolls it back
            return Err(invalid("Die Datenbank hat den Text nicht vollständig gespeichert (Spalte Beschreibung zu klein?) – nichts gespeichert"));
        }
    }
    tx.commit().await?;
    Ok(Saved { id, title: row.text("bezeichnung").unwrap_or_default(), base: base_of(&row), created, unchanged })
}

/// Creates a page or changes title, category and text of one. An existing page
/// needs the base it was read with; changed meanwhile → conflict, nothing written.
pub async fn write(db: &Db, actor: &Actor, w: Write) -> Result<Saved> {
    if let Some(m) = &w.markdown {
        check_size(m, TEXT_MAX, "Der Text")?;
    }
    if w.new_title.is_none() && w.topic.is_none() && w.markdown.is_none() {
        return Err(invalid("Nichts zu ändern: markdown, new_title oder topic angeben"));
    }
    let new_title = w.new_title.as_deref().map(clean_title).transpose()?;
    let _one = WRITE_LOCK.lock().await;
    let mut tx = db.begin(&actor.user).await?;
    if let Some(m) = &w.markdown {
        check_size(m, text_limit(tx.backend, &tx.schema), "Der Text")?;
    }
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
            let written = w.markdown.filter(|m| Some(m) != row.text("beschreibung").as_ref());
            if let Some(m) = &written {
                data.insert("beschreibung".into(), Value::Text(m.clone()));
            }
            let unchanged = data.is_empty();
            if !unchanged {
                store(&mut tx, Some(id), data).await?;
            }
            finish(tx, id, false, unchanged, written.as_deref()).await
        }
        None => {
            let title = w.title.as_deref().map(clean_title).transpose()?.ok_or_else(|| invalid("Titel des neuen Wissenseintrags fehlt"))?;
            if expected.is_some() {
                return Err(conflict(format!("Den Wissenseintrag „{title}“ gibt es nicht (mehr) – ohne expected_base neu anlegen oder neu suchen; nichts gespeichert")));
            }
            if new_title.is_some() {
                return Err(not_found(format!("Den Wissenseintrag „{title}“ gibt es nicht – new_title benennt nur vorhandene Seiten um; eine neue Seite mit title anlegen")));
            }
            if let Some(other) = find_title(&mut tx, &title, None).await? {
                return Err(conflict(format!("Einen Wissenseintrag „{title}“ gibt es schon (#{other})")));
            }
            let markdown = w.markdown.ok_or_else(|| invalid("Parameter markdown fehlt (Text der neuen Seite)"))?;
            let mut data = crate::data! {"bezeichnung" => title, "beschreibung" => markdown.clone()};
            if let Some(Some(t)) = &w.topic {
                let v = topic_value(&tx, Some(t));
                if v.to_text().is_some() {
                    data.insert("thema".into(), v);
                }
            }
            let id = store(&mut tx, None, data).await?;
            finish(tx, id, true, false, Some(&markdown)).await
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
    check_size(text, TEXT_MAX, "Der Text")?;
    let heading = heading.and_then(super::wiki::note_title);
    let section = super::wiki::note_section(text, heading.as_deref(), &actor.user, ai, chrono::Local::now());
    let _one = WRITE_LOCK.lock().await;
    let mut tx = db.begin(&actor.user).await?;
    let limit = text_limit(tx.backend, &tx.schema);
    match locate(&mut tx, id, title).await? {
        Some(row) => {
            let id = row.int("id").unwrap_or(0);
            let name = row.text("bezeichnung").unwrap_or_default();
            if matches!(row.get("beschreibung"), Some(Value::Blob(_))) {
                return Err(invalid(format!("Der Text von „{name}“ ist binär gespeichert, nicht als Text – nichts ergänzt")));
            }
            let old = row.text("beschreibung").unwrap_or_default();
            let old = old.trim_end();
            let content = if old.is_empty() { section } else { format!("{old}\n\n{section}") };
            if content.len() > limit {
                return Err(invalid(format!("Der Wissenseintrag „{name}“ würde zu groß ({}) – einen neuen Eintrag nehmen", limit_text(limit))));
            }
            store(&mut tx, Some(id), crate::data! {"beschreibung" => content.clone()}).await?;
            finish(tx, id, false, false, Some(&content)).await
        }
        None => {
            let title = clean_title(title.unwrap_or_default())?;
            check_size(&section, limit, "Der Text")?;
            let mut data = crate::data! {"bezeichnung" => title, "beschreibung" => section.clone()};
            let v = topic_value(&tx, topic);
            if v.to_text().is_some() {
                data.insert("thema".into(), v);
            }
            let id = store(&mut tx, None, data).await?;
            finish(tx, id, true, false, Some(&section)).await
        }
    }
}

/// A save from the GUI's dialog (`PUT /api/knowledge/{id}`): the fields of the
/// generic endpoint, but only while the page is still in the state `base` it
/// was read in – otherwise conflict, nothing written (no AI note is lost).
pub async fn save_gui(db: &Db, actor: &Actor, id: i64, mut data: Data, base: &str) -> Result<Saved> {
    misc::prepare_generic(TABLE, Some(id), &mut data)?;
    let _one = WRITE_LOCK.lock().await;
    let mut tx = db.begin(&actor.user).await?;
    let row = crud::lock_row(&mut tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Wissenseintrag #{id} nicht gefunden")))?;
    if base.trim() != base_of(&row) {
        let when = row.text("aenddatum").map(|d| format!(" (zuletzt am {d})")).unwrap_or_default();
        return Err(conflict(format!("Die Seite wurde inzwischen geändert{when} – neu laden; nichts gespeichert")));
    }
    if data.is_empty() {
        return finish(tx, id, false, true, None).await;
    }
    let written = data.get("beschreibung").and_then(Value::to_text);
    if let Some(t) = &written {
        check_size(t, text_limit(tx.backend, &tx.schema), "Der Text")?;
    }
    misc::generic_save_tx(&mut tx, TABLE, Some(id), &mut data).await?;
    finish(tx, id, false, false, written.as_deref()).await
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
        (None, Some(t)) => pick_title(&db.query(TITLES, &[]).await?, t, None).ok_or_else(|| not_found(format!("Wissenseintrag '{t}' nicht gefunden")))?,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::schema::{ColKind, ColumnInfo, TableInfo};
    use crate::db::Schema;

    fn schema(ty: &str) -> Schema {
        let mut columns = indexmap::IndexMap::new();
        columns.insert("beschreibung".to_string(), ColumnInfo { name: "Beschreibung".into(), sql_type: ty.into(), kind: ColKind::Text, auto: false, max_len: None });
        let mut s = Schema::default();
        s.tables.insert("wissen".into(), TableInfo { name: "wissen".into(), columns, stamped: false });
        s
    }

    /// EleLa's TEXT holds 64 KiB on MySQL; elsewhere (and wider MySQL types) 1 MiB.
    #[test]
    fn text_limit_per_backend() {
        assert_eq!(text_limit(Backend::MySql, &schema("text")), 65_535);
        assert_eq!(text_limit(Backend::MySql, &schema("TINYTEXT")), 255);
        assert_eq!(text_limit(Backend::MySql, &schema("mediumtext")), TEXT_MAX);
        assert_eq!(text_limit(Backend::MySql, &schema("longtext")), TEXT_MAX);
        assert_eq!(text_limit(Backend::Postgres, &schema("text")), TEXT_MAX);
        assert_eq!(text_limit(Backend::Sqlite, &schema("TEXT")), TEXT_MAX);
        assert!(limit_text(65_535).contains("65535 Bytes"));
    }

    /// The GUI's save names the base it opened the page with: a note appended
    /// meanwhile is not overwritten (conflict), a fresh base saves; no change: unchanged.
    #[tokio::test]
    async fn gui_save_with_base() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let anna = Actor::new("anna");
        let ki = Actor::new("KI-Test");
        let s = append(&db, &ki, None, Some("Pixel-LEDs"), "erste Notiz", None, None, true).await.unwrap();
        let page = super::super::wiki::page(&db, Some(s.id), None).await.unwrap();
        assert_eq!(page.base, s.base);
        // the AI notes something while Anna edits
        append(&db, &ki, Some(s.id), None, "zweite Notiz", None, None, true).await.unwrap();
        let e = save_gui(&db, &anna, s.id, crate::data! {"beschreibung" => "Annas Fassung"}, &page.base).await.unwrap_err();
        assert!(e.to_string().starts_with("Die Seite wurde inzwischen geändert"), "{e}");
        assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::Conflict(_))));
        let now = super::super::wiki::page(&db, Some(s.id), None).await.unwrap();
        assert!(now.row.text("beschreibung").unwrap().contains("zweite Notiz"));
        // with the fresh base it saves; an empty change is no write
        let r = save_gui(&db, &anna, s.id, crate::data! {"beschreibung" => "Annas Fassung", "thema" => "Bauteile"}, &now.base).await.unwrap();
        assert!(!r.unchanged && r.base != now.base);
        let r2 = save_gui(&db, &anna, s.id, Data::new(), &r.base).await.unwrap();
        assert!(r2.unchanged && r2.base == r.base);
        // the GUI refuses a second page of the same title, also through the generic endpoint
        let e = misc::generic_save(&db, &anna, "wissen", None, crate::data! {"bezeichnung" => "pixel-leds"}).await.unwrap_err();
        assert!(e.to_string().contains("existiert bereits"), "{e}");
        let e = save_gui(&db, &anna, 999_999, Data::new(), "x").await.unwrap_err();
        assert!(e.to_string().contains("nicht gefunden"), "{e}");
    }

    /// Duplicates that exist already (EleLa data) stay editable; only a new name is checked.
    #[tokio::test]
    async fn existing_duplicates_stay_editable() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let mut tx = db.begin("t").await.unwrap();
        let a = crud::insert(&mut tx, "wissen", &crate::data! {"bezeichnung" => "Doppelt"}).await.unwrap();
        crud::insert(&mut tx, "wissen", &crate::data! {"bezeichnung" => "Doppelt"}).await.unwrap();
        tx.commit().await.unwrap();
        let anna = Actor::new("anna");
        misc::generic_save(&db, &anna, "wissen", Some(a), crate::data! {"bezeichnung" => "Doppelt", "beschreibung" => "x"}).await.unwrap();
        misc::generic_save(&db, &anna, "wissen", Some(a), crate::data! {"bezeichnung" => "Einzeln"}).await.unwrap();
        let e = misc::generic_save(&db, &anna, "wissen", Some(a), crate::data! {"bezeichnung" => "DOPPELT"}).await.unwrap_err();
        assert!(e.to_string().contains("existiert bereits"), "{e}");
    }

    /// 20 notes at once on one page: all there; 10 notes at once creating the same
    /// new page: exactly one page with all ten.
    #[tokio::test]
    async fn concurrent_appends() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let ki = Actor::new("KI-Test");
        let s = append(&db, &ki, None, Some("Viele"), "Start", None, None, true).await.unwrap();
        let tasks: Vec<_> = (0..20)
            .map(|i| {
                let (db, ki) = (db.clone(), ki.clone());
                tokio::spawn(async move { append(&db, &ki, Some(s.id), None, &format!("Notiz-{i:02}"), None, None, true).await })
            })
            .collect();
        for t in tasks {
            t.await.unwrap().unwrap();
        }
        let text = crud::get(&db, "wissen", s.id).await.unwrap().unwrap().text("beschreibung").unwrap();
        for i in 0..20 {
            assert_eq!(text.matches(&format!("Notiz-{i:02}")).count(), 1, "{i}: {text}");
        }
        let tasks: Vec<_> = (0..10)
            .map(|i| {
                let (db, ki) = (db.clone(), ki.clone());
                tokio::spawn(async move { append(&db, &ki, None, Some("Neu und gleich"), &format!("Neu-{i}"), None, None, true).await })
            })
            .collect();
        let mut created = 0;
        for t in tasks {
            created += t.await.unwrap().unwrap().created as usize;
        }
        assert_eq!(created, 1);
        let rows = db.query("SELECT Beschreibung FROM wissen WHERE Bezeichnung = 'Neu und gleich'", &[]).await.unwrap();
        assert_eq!(rows.len(), 1);
        let t = rows[0].text("beschreibung").unwrap();
        assert!((0..10).all(|i| t.contains(&format!("Neu-{i}"))), "{t}");
    }

    /// A text the database does not keep as sent (here a trigger cuts it, as
    /// non-strict MySQL does with TEXT) is rolled back with an error.
    #[tokio::test]
    async fn truncated_text_is_rolled_back() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let ki = Actor::new("KI-Test");
        let s = append(&db, &ki, None, Some("Kurz"), "Start", None, None, true).await.unwrap();
        let before = crud::get(&db, "wissen", s.id).await.unwrap().unwrap().text("beschreibung").unwrap();
        db.execute_raw("CREATE TRIGGER elager_test_cut AFTER UPDATE OF Beschreibung ON wissen WHEN length(NEW.Beschreibung) > 60 BEGIN UPDATE wissen SET Beschreibung = substr(NEW.Beschreibung, 1, 60) WHERE ID = NEW.ID; END").await.unwrap();
        db.reload_schema().await.unwrap();
        let e = append(&db, &ki, Some(s.id), None, "eine längere Notiz", None, None, true).await.unwrap_err();
        assert!(e.to_string().contains("nicht vollständig gespeichert"), "{e}");
        assert_eq!(crud::get(&db, "wissen", s.id).await.unwrap().unwrap().text("beschreibung").unwrap(), before);
    }

    /// A text stored as binary is not appended to.
    #[tokio::test]
    async fn blob_text_refused() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let ki = Actor::new("KI-Test");
        let s = append(&db, &ki, None, Some("Binär"), "Start", None, None, true).await.unwrap();
        db.execute_raw(&format!("UPDATE wissen SET Beschreibung = X'414243' WHERE ID = {}", s.id)).await.unwrap();
        let e = append(&db, &ki, Some(s.id), None, "x", None, None, true).await.unwrap_err();
        assert!(e.to_string().contains("binär gespeichert"), "{e}");
    }
}
