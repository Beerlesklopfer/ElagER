// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! E-mail addresses of an address per purpose (`elager_adr_email`, DDL v25):
//! EleLa's `adr` stays untouched (drop-in compatible), ElageR keeps its own
//! rows: `Zweck` (a code of [`PURPOSES`]), `Email`, optional `Bemerkung`
//! ("Buchhaltung Frau X") and `Sortierung`. Several rows per purpose are
//! allowed: all of them become recipients.
//!
//! Recipients of a document ([`resolve`]): the rows of the first purpose in
//! the given order that has rows, else `adr.EMail` – for invoices
//! [`FOR_INVOICE`] (rechnung → allgemein), for payment reminders
//! [`FOR_REMINDER`] (mahnung → rechnung → allgemein). A further purpose is one
//! more entry in [`PURPOSES`] (no DDL change).

use super::{invalid, not_found, Actor};
use crate::db::{crud, Db, RowExt, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};

pub const TABLE: &str = "elager_adr_email";

/// The purposes: code (stored), German label.
pub const PURPOSES: &[(&str, &str)] = &[
    ("rechnung", "Rechnungen"),
    ("mahnung", "Mahnungen und Zahlungserinnerungen"),
    ("bestellung", "Bestellungen"),
    ("angebot", "Angebote"),
    ("lieferschein", "Lieferscheine"),
    ("allgemein", "Allgemein"),
];

/// Recipient order of invoices.
pub const FOR_INVOICE: &[&str] = &["rechnung", "allgemein"];
/// Recipient order of payment reminders.
pub const FOR_REMINDER: &[&str] = &["mahnung", "rechnung", "allgemein"];

/// Most rows per address.
const MAX_ROWS: usize = 50;

/// One e-mail address of an address.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AdrEmail {
    pub id: i64,
    pub adr_id: i64,
    pub zweck: String,
    pub email: String,
    pub bemerkung: Option<String>,
    pub sortierung: Option<i64>,
}

/// One row as entered (GUI, MCP); the list replaces all rows of the address.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct AdrEmailInput {
    #[serde(default)]
    pub zweck: Option<String>,
    pub email: String,
    #[serde(default)]
    pub bemerkung: Option<String>,
    #[serde(default)]
    pub sortierung: Option<i64>,
}

/// The table exists (DDL v25).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE)
}

const COLS: &str = "ID, Adr_ID, Zweck, Email, Bemerkung, Sortierung";
const ORDER: &str = "ORDER BY Adr_ID, Sortierung, ID";

fn from_row(r: &crate::db::Row) -> AdrEmail {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    AdrEmail {
        id: r.int("id").unwrap_or_default(),
        adr_id: r.int("adr_id").unwrap_or_default(),
        zweck: t("zweck").unwrap_or_else(|| "allgemein".into()),
        email: t("email").unwrap_or_default(),
        bemerkung: t("bemerkung"),
        sortierung: r.int("sortierung"),
    }
}

/// The e-mail addresses of address `adr_id` (empty before v25).
pub async fn list(db: &Db, adr_id: i64) -> Result<Vec<AdrEmail>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let rows = db.query(&format!("SELECT {COLS} FROM {TABLE} WHERE Adr_ID = ? {ORDER}"), &[Value::Int(adr_id)]).await?;
    Ok(rows.iter().map(from_row).collect())
}

/// All rows (for address lists), by address.
pub async fn all(db: &Db) -> Result<std::collections::HashMap<i64, Vec<AdrEmail>>> {
    let mut m: std::collections::HashMap<i64, Vec<AdrEmail>> = std::collections::HashMap::new();
    if !available(&*db.schema().await) {
        return Ok(m);
    }
    for r in db.query(&format!("SELECT {COLS} FROM {TABLE} {ORDER}"), &[]).await? {
        let e = from_row(&r);
        m.entry(e.adr_id).or_default().push(e);
    }
    Ok(m)
}

/// A purpose code of [`PURPOSES`] (lower case); empty: `allgemein`.
pub fn purpose(s: Option<&str>) -> Result<String> {
    let p = s.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).unwrap_or_else(|| "allgemein".into());
    match PURPOSES.iter().any(|(k, _)| *k == p) {
        true => Ok(p),
        false => Err(invalid(format!("Zweck „{p}“ unbekannt (erlaubt: {})", PURPOSES.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")))),
    }
}

/// One e-mail address, syntax checked (no display name, no list).
pub fn check_email(s: &str) -> Result<String> {
    let t = s.trim();
    let ok = !t.is_empty() && !t.contains([',', ';', '<', '>', ' ']) && t.parse::<lettre::Address>().is_ok();
    match ok {
        true => Ok(t.to_string()),
        false => Err(invalid(format!("„{t}“ ist keine gültige E-Mail-Adresse"))),
    }
}

/// Replaces all e-mail addresses of address `adr_id` with `rows` (in this
/// order; `sortierung` defaults to the position). Returns the new list.
pub async fn replace(db: &Db, actor: &Actor, adr_id: i64, rows: &[AdrEmailInput]) -> Result<Vec<AdrEmail>> {
    if !available(&*db.schema().await) {
        return Err(invalid("E-Mail-Adressen je Zweck brauchen die ElageR-Erweiterung v25 (ElageR einmal mit beschreibbarer Datenbank starten)"));
    }
    if rows.len() > MAX_ROWS {
        return Err(invalid(format!("Höchstens {MAX_ROWS} E-Mail-Adressen je Adresse")));
    }
    let mut data = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        let email = check_email(&r.email).map_err(|e| invalid(format!("E-Mail {}: {e}", i + 1)))?;
        if email.chars().count() > 250 {
            return Err(invalid(format!("E-Mail {}: höchstens 250 Zeichen", i + 1)));
        }
        let zweck = purpose(r.zweck.as_deref())?;
        let bem = r.bemerkung.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        if bem.as_ref().is_some_and(|b| b.chars().count() > 100) {
            return Err(invalid(format!("Bemerkung {}: höchstens 100 Zeichen", i + 1)));
        }
        let mut d = crud::Data::new();
        d.insert("adr_id".into(), Value::Int(adr_id));
        d.insert("zweck".into(), Value::Text(zweck));
        d.insert("email".into(), Value::Text(email));
        d.insert("bemerkung".into(), bem.map(Value::Text).unwrap_or(Value::Null));
        d.insert("sortierung".into(), Value::Int(r.sortierung.unwrap_or(i as i64 + 1)));
        data.push(d);
    }
    let mut tx = db.begin(&actor.user).await?;
    let lock = tx.for_update();
    if tx.query_one(&format!("SELECT ID FROM adr WHERE ID = ?{lock}"), &[Value::Int(adr_id)]).await?.is_none() {
        return Err(not_found(format!("Adresse {adr_id} nicht gefunden")));
    }
    let old: Vec<i64> = tx
        .query(&format!("SELECT ID FROM {TABLE} WHERE Adr_ID = ? ORDER BY ID"), &[Value::Int(adr_id)])
        .await?
        .iter()
        .filter_map(|r| r.int("id"))
        .collect();
    // rows are updated in place where possible (stable IDs, audit shows changes)
    for (i, d) in data.iter().enumerate() {
        match old.get(i) {
            Some(id) => {
                crud::update(&mut tx, TABLE, *id, d).await?;
            }
            None => {
                crud::insert(&mut tx, TABLE, d).await?;
            }
        }
    }
    for id in old.iter().skip(data.len()) {
        crud::delete(&mut tx, TABLE, *id).await?;
    }
    tx.commit().await?;
    list(db, adr_id).await
}

/// Recipients of address `adr` for a document: all rows of the first purpose
/// of `order` that has rows, else `adr.EMail`. Returns the addresses and where
/// they came from (the purpose, `adresse`, or empty when there is none).
pub async fn resolve(db: &Db, adr: Option<i64>, order: &[&str]) -> Result<(Vec<String>, String)> {
    let Some(a) = adr else { return Ok((Vec::new(), String::new())) };
    let rows = list(db, a).await?;
    for p in order {
        let v: Vec<String> = rows.iter().filter(|r| r.zweck == *p).map(|r| r.email.clone()).collect();
        if !v.is_empty() {
            return Ok((v, (*p).to_string()));
        }
    }
    let e = db.scalar("SELECT EMail FROM adr WHERE ID = ?", &[Value::Int(a)]).await?.to_text().map(|s| s.trim().to_string()).unwrap_or_default();
    Ok(match e.is_empty() {
        true => (Vec::new(), String::new()),
        false => (vec![e], "adresse".into()),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::db::test_db;

    fn row(zweck: &str, email: &str) -> AdrEmailInput {
        AdrEmailInput { zweck: Some(zweck.into()), email: email.into(), ..Default::default() }
    }

    /// Table, validation, cleanup and the order of resolution (all backends;
    /// `adr` 7 with EMail info@example.com must exist).
    pub(crate) async fn suite(db: &Db) {
        let a = Actor::new("test");
        assert!(list(db, 7).await.unwrap().is_empty());
        assert_eq!(resolve(db, Some(7), FOR_INVOICE).await.unwrap(), (vec!["info@example.com".to_string()], "adresse".to_string()));
        // general only: invoices and reminders go there
        replace(db, &a, 7, &[row("allgemein", "zentrale@example.com")]).await.unwrap();
        assert_eq!(resolve(db, Some(7), FOR_REMINDER).await.unwrap().1, "allgemein");
        let l = replace(
            db,
            &a,
            7,
            &[
                row("rechnung", " buchhaltung@example.com "),
                AdrEmailInput { zweck: Some("RECHNUNG".into()), email: "chef@example.com".into(), bemerkung: Some("Frau Beispiel".into()), sortierung: None },
                row("allgemein", "zentrale@example.com"),
                row("bestellung", "einkauf@example.com"),
            ],
        )
        .await
        .unwrap();
        assert_eq!(l.len(), 4);
        assert_eq!(l[1].bemerkung.as_deref(), Some("Frau Beispiel"));
        assert_eq!(l[0].email, "buchhaltung@example.com");
        // several rows of one purpose: all of them
        assert_eq!(
            resolve(db, Some(7), FOR_INVOICE).await.unwrap(),
            (vec!["buchhaltung@example.com".to_string(), "chef@example.com".to_string()], "rechnung".to_string())
        );
        // reminders: no mahnung row → rechnung
        assert_eq!(resolve(db, Some(7), FOR_REMINDER).await.unwrap().1, "rechnung");
        replace(db, &a, 7, &[row("mahnung", "mahnung@example.com"), row("rechnung", "buchhaltung@example.com")]).await.unwrap();
        assert_eq!(resolve(db, Some(7), FOR_REMINDER).await.unwrap(), (vec!["mahnung@example.com".to_string()], "mahnung".to_string()));
        assert_eq!(resolve(db, Some(7), FOR_INVOICE).await.unwrap().0, vec!["buchhaltung@example.com".to_string()]);
        // validation: syntax, unknown purpose, unknown address; nothing changed
        assert!(replace(db, &a, 7, &[row("rechnung", "kein at")]).await.is_err());
        assert!(replace(db, &a, 7, &[row("rechnung", "a@example.com, b@example.com")]).await.is_err());
        assert!(replace(db, &a, 7, &[row("urlaub", "a@example.com")]).await.unwrap_err().to_string().contains("Zweck"));
        assert!(replace(db, &a, 99, &[row("rechnung", "a@example.com")]).await.is_err());
        assert_eq!(list(db, 7).await.unwrap().len(), 2);
        assert_eq!(all(db).await.unwrap().get(&7).map(Vec::len), Some(2));
        // deleting the address deletes its rows
        db.execute_raw("DELETE FROM adr WHERE ID = 7").await.unwrap();
        assert_eq!(db.scalar(&format!("SELECT COUNT(*) FROM {TABLE} WHERE Adr_ID = 7"), &[]).await.unwrap().as_i64(), Some(0));
        assert_eq!(resolve(db, None, FOR_INVOICE).await.unwrap(), (vec![], String::new()));
    }

    #[tokio::test]
    async fn emails_per_purpose_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db(dir.path()).await;
        db.execute_raw("INSERT INTO adr (ID, Bezeichnung, EMail) VALUES (7, 'Kunde', 'info@example.com')").await.unwrap();
        suite(&db).await;
    }
}
