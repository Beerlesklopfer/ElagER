// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Mail folder per project (extension v33, `db::ddl_projectmail`): the switch
//! "Mail" of a project, the state of its IMAP folder `Projekte/<Name>` and
//! what ElageR filed there. The IMAP side (create, rename, copies, replies,
//! reading) is `crate::projectmail`; this module only touches the database.
//!
//! * The switch is off unless set ([`DEFAULT_ON`]); without a row it is off.
//! * Turning it off keeps the row, the folder and its mails: ElageR only
//!   stops filing new mails. Mail folders are never deleted.
//! * Folder names: [`segment`] turns the project name into one level below
//!   [`ROOT`] (no delimiter of the server, no wildcards, no control
//!   characters); the server name is that in modified UTF-7
//!   (`crate::imaputf7`).

use super::{conflict, invalid, Actor};
use crate::db::crud;
use crate::db::{Db, RowExt, Value};
use anyhow::Result;
use serde::Serialize;
use std::collections::HashMap;

pub const TABLE: &str = "elager_projekt_mail";
pub const ABLAGE: &str = "elager_mail_ablage";

/// The switch of a project that never set it (new and existing projects).
pub const DEFAULT_ON: bool = false;

/// The folder all project folders live under.
pub const ROOT: &str = "Projekte";

/// Longest folder level made from a project name (characters).
const SEGMENT_MAX: usize = 120;

/// Column widths: the folder as shown (`Ordner`, characters) and as the
/// server names it (`Postfach`, modified UTF-7 is ASCII); folder names are
/// shortened to fit before the folder is created.
pub const ORDNER_MAX: usize = 255;
pub const POSTFACH_MAX: usize = 500;

/// Longest Message-ID kept (`elager_mail_ablage.Message_ID`, characters);
/// [`norm_id`] cuts every ID to it, so inserts and lookups agree.
pub const MID_MAX: usize = 255;

/// Kinds of filed mails (`elager_mail_ablage.Art`).
pub const SENT: &str = "gesendet";
pub const REPLY: &str = "antwort";

/// States of a folder step (`elager_projekt_mail.Status`) and of a filed mail.
pub const OK: &str = "ok";
pub const FAILED: &str = "fehler";
pub const NO_ACCOUNT: &str = "kein_konto";
pub const PENDING: &str = "offen";
/// A reply copied into the project folder whose original could not yet be
/// removed from INBOX: the next poll only removes it, never copies again.
pub const COPIED: &str = "kopiert";

/// The mail state of a project.
#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct State {
    pub projekt_id: i64,
    /// the switch "Mail"
    pub aktiv: bool,
    /// the folder as shown, e.g. `Projekte/Netzteil` (after the first folder step)
    pub ordner: Option<String>,
    /// the folder as the server names it (delimiter of the server, modified UTF-7)
    pub postfach: Option<String>,
    /// the mail account holding it (short name)
    pub konto: Option<String>,
    /// ok | fehler | kein_konto (None: no folder step yet)
    pub status: Option<String>,
    pub fehler: Option<String>,
    pub geprueft: Option<String>,
}

/// The tables exist (extension v33).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE) && schema.has_table(ABLAGE)
}

fn need(db: &Db, schema: &crate::db::Schema) -> Result<()> {
    if !available(schema) {
        return Err(invalid("Mailordner je Projekt brauchen die ElageR-Erweiterung v33 (ElageR einmal mit beschreibbarer Datenbank starten)"));
    }
    if db.readonly {
        return Err(conflict("Datenbank ist schreibgeschützt geöffnet: der Mail-Schalter lässt sich nicht ändern"));
    }
    Ok(())
}

const COLS: &str = "ID, Projekt_ID, Aktiv, Ordner, Postfach, Konto, Status, Fehler, Geprueft";

fn of(r: &crate::db::Row, pid: i64) -> State {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    State {
        projekt_id: pid,
        aktiv: r.int("aktiv").unwrap_or(0) != 0,
        ordner: t("ordner"),
        postfach: t("postfach"),
        konto: t("konto"),
        status: t("status"),
        fehler: t("fehler"),
        geprueft: t("geprueft"),
    }
}

/// The project a mail folder belongs to: a version copy stands for its
/// original. Refused for a missing project or one in the trash.
pub async fn project(db: &Db, id: i64) -> Result<(i64, String, Option<String>)> {
    let p = super::projects::ensure_live(db, id).await?;
    let orig = p.int("id_id_version").filter(|o| *o > 0).unwrap_or(id);
    let p = match orig == id {
        true => p,
        false => super::projects::ensure_live(db, orig).await?,
    };
    Ok((orig, p.text("bezeichnung").unwrap_or_default().trim().to_string(), p.text("idguid")))
}

/// The mail state of project `id` (the switch off without a row or table).
pub async fn get(db: &Db, id: i64) -> Result<State> {
    let (pid, _, _) = project(db, id).await?;
    state_of(db, pid).await
}

/// [`get`] without checking the project (it was checked before).
pub async fn state_of(db: &Db, pid: i64) -> Result<State> {
    if !available(&*db.schema().await) {
        return Ok(State { projekt_id: pid, aktiv: DEFAULT_ON, ..Default::default() });
    }
    Ok(match db.query_one(&format!("SELECT {COLS} FROM {TABLE} WHERE Projekt_ID = ?"), &[Value::Int(pid)]).await? {
        Some(r) => of(&r, pid),
        None => State { projekt_id: pid, aktiv: DEFAULT_ON, ..Default::default() },
    })
}

/// Writes `fields` into the row of `pid` (created when missing).
async fn upsert(db: &Db, user: &str, pid: i64, guid: Option<String>, fields: crud::Data) -> Result<()> {
    let mut tx = db.begin(user).await?;
    let lock = tx.for_update();
    let row = tx.query_one(&format!("SELECT ID FROM {TABLE} WHERE Projekt_ID = ?{lock}"), &[Value::Int(pid)]).await?;
    match row.and_then(|r| r.int("id")) {
        Some(id) => {
            crud::update(&mut tx, TABLE, id, &fields).await?;
        }
        None => {
            let mut d = fields;
            d.insert("projekt_id".into(), Value::Int(pid));
            d.insert("projekt_guid".into(), guid.map(Value::Text).unwrap_or(Value::Null));
            if !d.contains_key("aktiv") {
                d.insert("aktiv".into(), Value::Int(DEFAULT_ON as i64));
            }
            crud::insert(&mut tx, TABLE, &d).await?;
        }
    }
    tx.commit().await
}

/// Sets the switch "Mail" of project `id`; returns the new state. Turning it
/// on asks the caller to run the folder step (`crate::projectmail::spawn_sync`).
pub async fn set_active(db: &Db, actor: &Actor, id: i64, on: bool) -> Result<State> {
    need(db, &*db.schema().await)?;
    let (pid, name, guid) = project(db, id).await?;
    upsert(db, &actor.user, pid, guid, crate::data! {"aktiv" => on as i64}).await?;
    tracing::info!("Mail-Schalter von Projekt #{pid} „{name}“ {} von {}", if on { "an" } else { "aus" }, actor.user);
    state_of(db, pid).await
}

/// The outcome of a folder step, written into the project's row.
#[derive(Debug, Clone, Default)]
pub struct Step {
    pub ordner: Option<String>,
    pub postfach: Option<String>,
    pub konto: Option<String>,
    pub status: &'static str,
    pub fehler: Option<String>,
}

/// Records the outcome of a folder step (keeps the folder names when the
/// step failed without new ones).
pub async fn record(db: &Db, pid: i64, step: &Step) -> Result<()> {
    if !available(&*db.schema().await) || db.readonly {
        return Ok(());
    }
    let mut d = crate::data! {
        "status" => step.status.to_string(),
        "fehler" => step.fehler.clone().map(|f| Value::Text(f.chars().take(500).collect())).unwrap_or(Value::Null),
        "geprueft" => Value::DateTime(crate::db::value::now()),
    };
    for (k, v) in [("ordner", &step.ordner), ("postfach", &step.postfach), ("konto", &step.konto)] {
        if let Some(v) = v {
            d.insert(k.into(), Value::Text(v.clone()));
        }
    }
    upsert(db, "ElageR", pid, None, d).await
}

/// One folder level made from project name `name`: the server's delimiter,
/// `/`, wildcards (`*`, `%`), quotes, backslash and control characters become
/// `-`, runs of spaces one space, trimmed (also of dots), at most
/// [`SEGMENT_MAX`] characters; empty: `Projekt <id>`.
pub fn segment(name: &str, delimiter: Option<&str>, pid: i64) -> String {
    let delim: Vec<char> = delimiter.map(|d| d.chars().collect()).unwrap_or_default();
    let mut out = String::new();
    for c in name.chars() {
        let c = match c {
            c if delim.contains(&c) => '-',
            '/' | '*' | '%' | '"' | '\\' => '-',
            c if c.is_control() => ' ',
            c => c,
        };
        if c.is_whitespace() && out.ends_with(' ') {
            continue;
        }
        out.push(if c.is_whitespace() { ' ' } else { c });
    }
    let s: String = out.trim().trim_matches('.').trim().chars().take(SEGMENT_MAX).collect();
    match s.trim().is_empty() {
        true => format!("Projekt {pid}"),
        false => s.trim().to_string(),
    }
}

/// The folder of project `name` as shown, with the server's delimiter.
pub fn display_name(name: &str, delimiter: Option<&str>, pid: i64) -> String {
    let d = delimiter.unwrap_or("/");
    format!("{ROOT}{d}{}", segment(name, delimiter, pid))
}

/// The live projects with the switch on and their state; projects in the
/// trash or deleted are left out (their folders stay, nothing is filed).
pub async fn active(db: &Db) -> Result<HashMap<i64, State>> {
    let mut m = HashMap::new();
    if !available(&*db.schema().await) {
        return Ok(m);
    }
    for r in db.query(&format!("SELECT {COLS} FROM {TABLE} WHERE Aktiv = 1"), &[]).await? {
        let Some(pid) = r.int("projekt_id") else { continue };
        match project(db, pid).await {
            Ok(_) => {
                m.insert(pid, of(&r, pid));
            }
            Err(e) => tracing::debug!("Mailordner von Projekt #{pid} übergangen: {e:#}"),
        }
    }
    Ok(m)
}

/// The server folder names other projects point to (in account `konto`, or
/// without an account recorded): a project never takes over or renames them.
pub async fn taken_by_others(db: &Db, pid: i64, konto: &str) -> Result<Vec<String>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let rows = db.query(&format!("SELECT Postfach, Konto FROM {TABLE} WHERE Projekt_ID <> ? AND Postfach IS NOT NULL"), &[Value::Int(pid)]).await?;
    Ok(rows
        .iter()
        .filter(|r| r.text("konto").map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).is_none_or(|k| k.eq_ignore_ascii_case(konto)))
        .filter_map(|r| r.text("postfach").map(|p| p.trim().to_string()).filter(|p| !p.is_empty()))
        .collect())
}

/// A Message-ID without angle brackets and spaces, cut to [`MID_MAX`]
/// characters (how both sides compare and how it is stored).
pub fn norm_id(s: &str) -> String {
    s.trim().trim_start_matches('<').trim_end_matches('>').trim().chars().take(MID_MAX).collect()
}

/// What ElageR filed for a project (newest first).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Filed {
    pub id: i64,
    pub projekt_id: i64,
    pub art: String,
    pub message_id: String,
    pub bezug: Option<String>,
    pub beleg: Option<String>,
    pub beleg_id: Option<i64>,
    pub betreff: Option<String>,
    pub von: Option<String>,
    pub zeit: Option<String>,
    pub status: Option<String>,
    pub fehler: Option<String>,
}

const ABLAGE_COLS: &str = "ID, Projekt_ID, Art, Message_ID, Bezug, Beleg, Beleg_ID, Betreff, Von, Zeit, Status, Fehler";

fn filed_of(r: &crate::db::Row) -> Filed {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Filed {
        id: r.int("id").unwrap_or(0),
        projekt_id: r.int("projekt_id").unwrap_or(0),
        art: t("art").unwrap_or_default(),
        message_id: t("message_id").unwrap_or_default(),
        bezug: t("bezug"),
        beleg: t("beleg"),
        beleg_id: r.int("beleg_id"),
        betreff: t("betreff"),
        von: t("von"),
        zeit: t("zeit"),
        status: t("status"),
        fehler: t("fehler"),
    }
}

/// The filed mails of project `pid`.
pub async fn filed(db: &Db, pid: i64) -> Result<Vec<Filed>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    Ok(db.query(&format!("SELECT {ABLAGE_COLS} FROM {ABLAGE} WHERE Projekt_ID = ? ORDER BY ID DESC"), &[Value::Int(pid)]).await?.iter().map(filed_of).collect())
}

/// The entry of kind `art` for Message-ID `mid` (any project).
pub async fn find(db: &Db, art: &str, mid: &str) -> Result<Option<Filed>> {
    if !available(&*db.schema().await) {
        return Ok(None);
    }
    let r = db.query_one(&format!("SELECT {ABLAGE_COLS} FROM {ABLAGE} WHERE Art = ? AND Message_ID = ? ORDER BY ID"), &[Value::Text(art.into()), Value::Text(norm_id(mid))]).await?;
    Ok(r.as_ref().map(filed_of))
}

/// The sent mails replies are matched against: Message-ID → entry.
pub async fn sent_index(db: &Db) -> Result<HashMap<String, Filed>> {
    let mut m = HashMap::new();
    if !available(&*db.schema().await) {
        return Ok(m);
    }
    for r in db.query(&format!("SELECT {ABLAGE_COLS} FROM {ABLAGE} WHERE Art = ? ORDER BY ID"), &[Value::Text(SENT.into())]).await? {
        let f = filed_of(&r);
        m.entry(f.message_id.clone()).or_insert(f);
    }
    Ok(m)
}

/// A new entry of `elager_mail_ablage`.
#[derive(Debug, Clone, Default)]
pub struct NewFiled<'a> {
    pub projekt_id: i64,
    pub art: &'a str,
    pub message_id: &'a str,
    pub bezug: Option<&'a str>,
    pub beleg: Option<&'a str>,
    pub beleg_id: Option<i64>,
    pub betreff: Option<&'a str>,
    pub von: Option<&'a str>,
}

/// Records `n` (state `offen`) unless the same (kind, Message-ID, project)
/// is there; returns the entry's ID and whether it is new.
pub async fn claim(db: &Db, n: &NewFiled<'_>) -> Result<(i64, bool)> {
    need(db, &*db.schema().await)?;
    let mid = norm_id(n.message_id);
    let mut tx = db.begin("ElageR").await?;
    let key = [Value::Text(n.art.into()), Value::Text(mid.clone()), Value::Int(n.projekt_id)];
    if let Some(id) = tx.query_one(&format!("SELECT ID FROM {ABLAGE} WHERE Art = ? AND Message_ID = ? AND Projekt_ID = ?"), &key).await?.and_then(|r| r.int("id")) {
        return Ok((id, false));
    }
    let cut = |s: Option<&str>| s.map(|s| Value::Text(s.chars().take(255).collect())).unwrap_or(Value::Null);
    let d = crate::data! {
        "projekt_id" => n.projekt_id, "art" => n.art.to_string(), "message_id" => mid.clone(),
        "bezug" => cut(n.bezug.map(norm_id).as_deref()), "beleg" => cut(n.beleg), "beleg_id" => n.beleg_id.map(Value::Int).unwrap_or(Value::Null),
        "betreff" => cut(n.betreff), "von" => cut(n.von),
        "zeit" => Value::DateTime(crate::db::value::now()), "status" => PENDING.to_string(),
    };
    let id = crud::insert(&mut tx, ABLAGE, &d).await?;
    tx.commit().await?;
    Ok((id, true))
}

/// Sets the state of entry `id` (ok, or fehler with the reason).
pub async fn finish(db: &Db, id: i64, error: Option<&str>) -> Result<()> {
    finish_as(db, id, if error.is_some() { FAILED } else { OK }, error).await
}

/// Sets state `status` (with the reason, if any) of entry `id`.
pub async fn finish_as(db: &Db, id: i64, status: &str, error: Option<&str>) -> Result<()> {
    let mut tx = db.begin("ElageR").await?;
    let d = crate::data! {
        "status" => status.to_string(),
        "fehler" => error.map(|e| Value::Text(e.chars().take(500).collect())).unwrap_or(Value::Null),
    };
    crud::update(&mut tx, ABLAGE, id, &d).await?;
    tx.commit().await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The v33 tables on PostgreSQL / MariaDB (from the company tests with
    /// `ELAGER_TEST_SALES_*_URL`): created anew, switch row upsert, filed mails once.
    pub(crate) async fn on_server(db: &Db) {
        use crate::db::{ddl_projectmail, Backend};
        for t in ddl_projectmail::PROJECT_MAIL_TABLES {
            db.execute_raw(&format!("DROP TABLE IF EXISTS {t}")).await.unwrap();
        }
        let probe = match db.backend {
            Backend::MySql => "SELECT 1 FROM DUAL WHERE 1 = 0",
            _ => "SELECT 1 WHERE 1 = 0",
        };
        assert!(db.locked_unless(&[], probe, &ddl_projectmail::statements(db.backend)).await.unwrap());
        db.reload_schema().await.unwrap();
        assert!(available(&*db.schema().await));
        assert!(!state_of(db, 5).await.unwrap().aktiv);
        upsert(db, "t", 5, Some("{GUID}".into()), crate::data! {"aktiv" => 1i64}).await.unwrap();
        record(db, 5, &Step { ordner: Some("Projekte/Lüfter".into()), postfach: Some("Projekte/L&APw-fter".into()), konto: Some("k".into()), status: OK, fehler: None }).await.unwrap();
        record(db, 5, &Step { status: FAILED, fehler: Some("x".repeat(900)), ..Default::default() }).await.unwrap();
        let s = state_of(db, 5).await.unwrap();
        assert!(s.aktiv && s.ordner.as_deref() == Some("Projekte/Lüfter") && s.fehler.unwrap().chars().count() == 500);
        // project #5 need not exist here (left out then): the queries run on every backend
        assert!(active(db).await.unwrap().len() <= 1);
        assert_eq!(taken_by_others(db, 6, "K").await.unwrap(), ["Projekte/L&APw-fter"]);
        assert!(taken_by_others(db, 5, "k").await.unwrap().is_empty());
        let n = NewFiled { projekt_id: 5, art: SENT, message_id: "<m@x>", beleg: Some("bestellung"), beleg_id: Some(2), betreff: Some(&"b".repeat(400)), ..Default::default() };
        let (id, new) = claim(db, &n).await.unwrap();
        assert!(new && !claim(db, &n).await.unwrap().1);
        finish(db, id, None).await.unwrap();
        assert_eq!(sent_index(db).await.unwrap()["m@x"].beleg.as_deref(), Some("bestellung"));
        // the unique key holds against a second row of the same mail
        let dup = format!("INSERT INTO {ABLAGE} (Projekt_ID, Art, Message_ID) VALUES (5, 'gesendet', 'm@x')");
        assert!(db.execute_raw(&dup).await.is_err());
    }

    #[test]
    fn segments() {
        assert_eq!(segment("Netzteil 5V", Some("/"), 1), "Netzteil 5V");
        assert_eq!(segment("Lüfter/Steuerung", Some("/"), 1), "Lüfter-Steuerung");
        assert_eq!(segment("Lüfter.Steuerung", Some("."), 1), "Lüfter-Steuerung", "the server's delimiter");
        assert_eq!(segment("a/b.c", Some("."), 1), "a-b-c", "a slash never makes a level");
        assert_eq!(segment("  Stern*  und %Prozent\t\"x\"\\ ", None, 1), "Stern- und -Prozent -x--");
        assert_eq!(segment("..versteckt..", Some("/"), 1), "versteckt");
        assert_eq!(segment(" / ", Some("/"), 7), "-");
        assert_eq!(segment("   ", Some("/"), 7), "Projekt 7");
        assert_eq!(segment(&"x".repeat(300), Some("/"), 7).chars().count(), SEGMENT_MAX);
        assert_eq!(display_name("Größe/Maß", Some("."), 3), "Projekte.Größe-Maß");
        assert_eq!(crate::imaputf7::encode(&display_name("Lüfter", Some("/"), 1)), "Projekte/L&APw-fter");
    }

    #[test]
    fn message_ids() {
        assert_eq!(norm_id(" <abc@example.org> "), "abc@example.org");
        assert_eq!(norm_id("abc@example.org"), "abc@example.org");
        let long = format!("<{}@x>", "ä".repeat(400));
        assert_eq!(norm_id(&long).chars().count(), MID_MAX);
        assert_eq!(norm_id(&norm_id(&long)), norm_id(&long), "cutting twice changes nothing");
    }

    #[tokio::test]
    async fn switch_defaults_off_and_records() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        assert!(available(&*db.schema().await));
        let a = Actor::new("t");
        let pid = super::super::projects::create(&db, &a, crate::data! {"bezeichnung" => "Netzteil"}).await.unwrap();
        let s = get(&db, pid).await.unwrap();
        assert_eq!(s.aktiv, DEFAULT_ON);
        assert!(!s.aktiv, "off by default");
        let s = set_active(&db, &a, pid, true).await.unwrap();
        assert!(s.aktiv && s.status.is_none());
        record(&db, pid, &Step { ordner: Some("Projekte/Netzteil".into()), postfach: Some("Projekte/Netzteil".into()), konto: Some("haupt".into()), status: OK, fehler: None }).await.unwrap();
        record(&db, pid, &Step { status: FAILED, fehler: Some("weg".into()), ..Default::default() }).await.unwrap();
        let s = set_active(&db, &a, pid, false).await.unwrap();
        assert!(!s.aktiv);
        assert_eq!(s.postfach.as_deref(), Some("Projekte/Netzteil"), "names stay when a step fails or the switch goes off");
        assert_eq!(s.status.as_deref(), Some(FAILED));
        assert!(active(&db).await.unwrap().is_empty());
        assert!(get(&db, 99999).await.is_err());

        let n = NewFiled { projekt_id: pid, art: SENT, message_id: "<m1@x>", beleg: Some("rechnung"), beleg_id: Some(4), ..Default::default() };
        assert!(claim(&db, &n).await.unwrap().1);
        let (id, new) = claim(&db, &n).await.unwrap();
        assert!(!new, "once only");
        finish(&db, id, None).await.unwrap();
        let idx = sent_index(&db).await.unwrap();
        assert_eq!(idx["m1@x"].beleg_id, Some(4));
        assert_eq!(find(&db, SENT, "<m1@x>").await.unwrap().unwrap().status.as_deref(), Some(OK));
        assert_eq!(filed(&db, pid).await.unwrap().len(), 1);

        // a Message-ID longer than the column: stored cut, found and claimed again by the full ID
        let long = format!("<{}@example.org>", "x".repeat(400));
        let n = NewFiled { projekt_id: pid, art: REPLY, message_id: &long, ..Default::default() };
        let (id, new) = claim(&db, &n).await.unwrap();
        assert!(new);
        assert_eq!(claim(&db, &n).await.unwrap(), (id, false), "no second insert (unique key) for a long ID");
        finish_as(&db, id, COPIED, Some("STORE fehlgeschlagen")).await.unwrap();
        let e = find(&db, REPLY, &long).await.unwrap().unwrap();
        assert_eq!((e.id, e.status.as_deref()), (id, Some(COPIED)));
    }

    /// Projects in the trash are not active; folders of other projects are known.
    #[tokio::test]
    async fn active_skips_dead_projects() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let a = Actor::new("t");
        let live = super::super::projects::create(&db, &a, crate::data! {"bezeichnung" => "Lebt"}).await.unwrap();
        let dead = super::super::projects::create(&db, &a, crate::data! {"bezeichnung" => "Weg"}).await.unwrap();
        set_active(&db, &a, live, true).await.unwrap();
        set_active(&db, &a, dead, true).await.unwrap();
        record(&db, dead, &Step { postfach: Some("Projekte/Weg".into()), konto: Some("haupt".into()), status: OK, ..Default::default() }).await.unwrap();
        // gone from the database (as after a hard delete): left out, no error
        db.execute_raw(&format!("DELETE FROM projekt WHERE ID = {dead}")).await.unwrap();
        let m = active(&db).await.unwrap();
        assert!(m.contains_key(&live) && !m.contains_key(&dead), "{m:?}");
        assert_eq!(taken_by_others(&db, live, "HAUPT").await.unwrap(), ["Projekte/Weg"]);
        assert!(taken_by_others(&db, live, "anders").await.unwrap().is_empty());
        assert!(taken_by_others(&db, dead, "haupt").await.unwrap().is_empty());
    }
}
