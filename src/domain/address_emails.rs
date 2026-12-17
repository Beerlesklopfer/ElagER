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
//!
//! Since DDL v26 each row may name its contact person (`Anrede` frau | herr |
//! neutral, `Vorname`, `Nachname`, `Du`): the first recipient of an invoice
//! or reminder e-mail gives the salutation `{{anrede}}` (see
//! `invoice_mail::salutation`).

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
/// Recipient order of purchase orders to suppliers.
pub const FOR_ORDER: &[&str] = &["bestellung", "allgemein"];
/// Recipient order of offers to customers.
pub const FOR_OFFER: &[&str] = &["angebot", "allgemein"];

/// Salutation codes (stored), German label; NULL: none.
pub const SALUTATIONS: &[(&str, &str)] = &[("frau", "Frau"), ("herr", "Herr"), ("neutral", "neutral")];

/// Longest first or last name (characters).
const MAX_NAME: usize = 50;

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
    /// frau | herr | neutral (None: none; v26)
    pub anrede: Option<String>,
    pub vorname: Option<String>,
    pub nachname: Option<String>,
    /// informal address ("Hallo Max,")
    pub du: bool,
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
    #[serde(default)]
    pub anrede: Option<String>,
    #[serde(default)]
    pub vorname: Option<String>,
    #[serde(default)]
    pub nachname: Option<String>,
    /// true/false or 1/0
    #[serde(default, deserialize_with = "flag")]
    pub du: bool,
}

/// A flag as bool, 0/1 or null.
fn flag<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
    use serde::de::Error;
    match Option::<serde_json::Value>::deserialize(d)? {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::Bool(b)) => Ok(b),
        Some(serde_json::Value::Number(n)) if n.as_i64() == Some(0) => Ok(false),
        Some(serde_json::Value::Number(n)) if n.as_i64() == Some(1) => Ok(true),
        Some(o) => Err(D::Error::custom(format!("du: true/false oder 1/0 erwartet, nicht {o}"))),
    }
}

/// The table exists (DDL v25).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE)
}

/// The contact columns exist (DDL v26).
pub fn has_contact(schema: &crate::db::Schema) -> bool {
    schema.has_col(TABLE, "Du")
}

const COLS: &str = "ID, Adr_ID, Zweck, Email, Bemerkung, Sortierung";
const COLS_V26: &str = "ID, Adr_ID, Zweck, Email, Bemerkung, Sortierung, Anrede, Vorname, Nachname, Du";

/// The columns to read (without the contact columns before v26).
fn cols(schema: &crate::db::Schema) -> &'static str {
    if has_contact(schema) {
        COLS_V26
    } else {
        COLS
    }
}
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
        anrede: t("anrede").map(|s| s.to_lowercase()),
        vorname: t("vorname"),
        nachname: t("nachname"),
        du: r.int("du").unwrap_or(0) != 0,
    }
}

/// The e-mail addresses of address `adr_id` (empty before v25).
pub async fn list(db: &Db, adr_id: i64) -> Result<Vec<AdrEmail>> {
    let c = {
        let s = db.schema().await;
        if !available(&s) {
            return Ok(Vec::new());
        }
        cols(&s)
    };
    let rows = db.query(&format!("SELECT {c} FROM {TABLE} WHERE Adr_ID = ? {ORDER}"), &[Value::Int(adr_id)]).await?;
    Ok(rows.iter().map(from_row).collect())
}

/// All rows (for address lists), by address.
pub async fn all(db: &Db) -> Result<std::collections::HashMap<i64, Vec<AdrEmail>>> {
    let mut m: std::collections::HashMap<i64, Vec<AdrEmail>> = std::collections::HashMap::new();
    let c = {
        let s = db.schema().await;
        if !available(&s) {
            return Ok(m);
        }
        cols(&s)
    };
    for r in db.query(&format!("SELECT {c} FROM {TABLE} {ORDER}"), &[]).await? {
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

/// A salutation code of [`SALUTATIONS`] (lower case); empty, `-` or `–`: None.
pub fn salutation_code(s: Option<&str>) -> Result<Option<String>> {
    let Some(p) = s.map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty() && s != "-" && s != "–") else { return Ok(None) };
    match SALUTATIONS.iter().any(|(k, _)| *k == p) {
        true => Ok(Some(p)),
        false => Err(invalid(format!("Anrede „{p}“ unbekannt (erlaubt: {})", SALUTATIONS.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")))),
    }
}

/// Characters a name must not contain: control characters (Cc), format
/// characters (Cf: bidi overrides like U+202E, zero-width characters, soft
/// hyphen …) and the line/paragraph separators U+2028/U+2029. The Cf ranges
/// are those of Unicode 15.1 (the GUI checks `\p{Cf}` the same way).
pub fn forbidden_char(c: char) -> bool {
    const CF: &[(u32, u32)] = &[
        (0x00AD, 0x00AD),
        (0x0600, 0x0605),
        (0x061C, 0x061C),
        (0x06DD, 0x06DD),
        (0x070F, 0x070F),
        (0x0890, 0x0891),
        (0x08E2, 0x08E2),
        (0x180E, 0x180E),
        (0x200B, 0x200F),
        (0x202A, 0x202E),
        (0x2060, 0x2064),
        (0x2066, 0x206F),
        (0xFEFF, 0xFEFF),
        (0xFFF9, 0xFFFB),
        (0x110BD, 0x110BD),
        (0x110CD, 0x110CD),
        (0x13430, 0x1343F),
        (0x1BCA0, 0x1BCA3),
        (0x1D173, 0x1D17A),
        (0xE0001, 0xE0001),
        (0xE0020, 0xE007F),
    ];
    let u = c as u32;
    c.is_control() || u == 0x2028 || u == 0x2029 || CF.iter().any(|(a, b)| (*a..=*b).contains(&u))
}

/// A first or last name: trimmed, empty → None; no line breaks, control or
/// format characters ([`forbidden_char`]; it goes into the mail text), at
/// most 50 characters.
pub fn check_name(s: Option<&str>, what: &str) -> Result<Option<String>> {
    let Some(t) = s.map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None) };
    if t.chars().any(forbidden_char) {
        return Err(invalid(format!("{what}: keine Zeilenumbrüche oder Steuerzeichen")));
    }
    if t.chars().count() > MAX_NAME {
        return Err(invalid(format!("{what}: höchstens {MAX_NAME} Zeichen")));
    }
    Ok(Some(t.to_string()))
}

/// The rows can be stored with the current schema: the table exists (v25)
/// when there are rows, the contact columns (v26) when a row names a contact
/// person. Callers check this before writing anything else (MCP create_address).
pub fn check_schema(schema: &crate::db::Schema, rows: &[AdrEmailInput]) -> Result<()> {
    if !rows.is_empty() && !available(schema) {
        return Err(invalid("E-Mail-Adressen je Zweck brauchen die ElageR-Erweiterung v25 (ElageR einmal mit beschreibbarer Datenbank starten)"));
    }
    let given = rows.iter().any(|r| r.du || [&r.anrede, &r.vorname, &r.nachname].iter().any(|v| v.as_deref().is_some_and(|s| !s.trim().is_empty() && s.trim() != "-" && s.trim() != "–")));
    if given && !has_contact(schema) {
        return Err(invalid("Ansprechpartner (Anrede, Name, Du) brauchen die ElageR-Erweiterung v26 (ElageR einmal mit beschreibbarer Datenbank starten)"));
    }
    Ok(())
}

/// Checks the contact fields of one row (before anything is written).
pub fn check_contact(r: &AdrEmailInput) -> Result<(Option<String>, Option<String>, Option<String>)> {
    Ok((salutation_code(r.anrede.as_deref())?, check_name(r.vorname.as_deref(), "Vorname")?, check_name(r.nachname.as_deref(), "Nachname")?))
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
    check_schema(&*db.schema().await, rows)?;
    if rows.len() > MAX_ROWS {
        return Err(invalid(format!("Höchstens {MAX_ROWS} E-Mail-Adressen je Adresse")));
    }
    let contact = has_contact(&*db.schema().await);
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
        let (anrede, vorname, nachname) = check_contact(r).map_err(|e| invalid(format!("E-Mail {}: {e}", i + 1)))?;
        let given = anrede.is_some() || vorname.is_some() || nachname.is_some() || r.du;
        if given && !contact {
            return Err(invalid("Ansprechpartner (Anrede, Name, Du) brauchen die ElageR-Erweiterung v26 (ElageR einmal mit beschreibbarer Datenbank starten)"));
        }
        let mut d = crud::Data::new();
        d.insert("adr_id".into(), Value::Int(adr_id));
        d.insert("zweck".into(), Value::Text(zweck));
        d.insert("email".into(), Value::Text(email));
        d.insert("bemerkung".into(), bem.map(Value::Text).unwrap_or(Value::Null));
        d.insert("sortierung".into(), Value::Int(r.sortierung.unwrap_or(i as i64 + 1)));
        if contact {
            let opt = |v: Option<String>| v.map(Value::Text).unwrap_or(Value::Null);
            d.insert("anrede".into(), opt(anrede));
            d.insert("vorname".into(), opt(vorname));
            d.insert("nachname".into(), opt(nachname));
            d.insert("du".into(), Value::Int(r.du as i64));
        }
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

/// The recipients of a document (see [`resolve_rows`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Resolved {
    /// the addresses
    pub emails: Vec<String>,
    /// where they came from: the purpose, `adresse` (adr.EMail), or empty
    pub source: String,
    /// the rows of the purpose (empty for `adresse`); the first gives the salutation
    pub rows: Vec<AdrEmail>,
}

impl Resolved {
    /// The contact row of recipient `email` (case ignored), only among the
    /// rows of the resolved purpose: rows of other purposes never give the
    /// salutation. None for `adr.EMail` or an address typed in by hand.
    pub fn contact(&self, email: &str) -> Option<&AdrEmail> {
        let e = email.trim();
        self.rows.iter().find(|r| r.email.eq_ignore_ascii_case(e))
    }

    /// The contact row of the first recipient `first` of a send: the first
    /// resolved row when it is the first resolved address (None for
    /// `adr.EMail`), else [`Resolved::contact`].
    pub fn first_contact(&self, first: &str) -> Option<&AdrEmail> {
        match self.emails.first().is_some_and(|e| e.eq_ignore_ascii_case(first.trim())) {
            true => self.rows.first(),
            false => self.contact(first),
        }
    }
}

/// Recipients of address `adr` for a document: all rows of the first purpose
/// of `order` that has rows, else `adr.EMail`.
pub async fn resolve_rows(db: &Db, adr: Option<i64>, order: &[&str]) -> Result<Resolved> {
    let Some(a) = adr else { return Ok(Resolved::default()) };
    let all = list(db, a).await?;
    for p in order {
        let rows: Vec<AdrEmail> = all.iter().filter(|r| r.zweck == *p).cloned().collect();
        if !rows.is_empty() {
            return Ok(Resolved { emails: rows.iter().map(|r| r.email.clone()).collect(), source: (*p).to_string(), rows });
        }
    }
    let e = db.scalar("SELECT EMail FROM adr WHERE ID = ?", &[Value::Int(a)]).await?.to_text().map(|s| s.trim().to_string()).unwrap_or_default();
    Ok(match e.is_empty() {
        true => Resolved::default(),
        false => Resolved { emails: vec![e], source: "adresse".into(), rows: Vec::new() },
    })
}

/// Recipients of address `adr` for a document: the addresses and where they
/// came from (the purpose, `adresse`, or empty when there is none).
pub async fn resolve(db: &Db, adr: Option<i64>, order: &[&str]) -> Result<(Vec<String>, String)> {
    let r = resolve_rows(db, adr, order).await?;
    Ok((r.emails, r.source))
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
                AdrEmailInput {
                    zweck: Some("RECHNUNG".into()),
                    email: "chef@example.com".into(),
                    bemerkung: Some("Frau Beispiel".into()),
                    anrede: Some(" Frau ".into()),
                    vorname: Some(" Erika ".into()),
                    nachname: Some("Beispiel".into()),
                    du: true,
                    ..Default::default()
                },
                row("allgemein", "zentrale@example.com"),
                row("bestellung", "einkauf@example.com"),
            ],
        )
        .await
        .unwrap();
        assert_eq!(l.len(), 4);
        assert_eq!(l[1].bemerkung.as_deref(), Some("Frau Beispiel"));
        assert_eq!(l[0].email, "buchhaltung@example.com");
        // contact person (v26): stored trimmed, salutation as code; none: NULL / 0
        assert_eq!((l[1].anrede.as_deref(), l[1].vorname.as_deref(), l[1].nachname.as_deref(), l[1].du), (Some("frau"), Some("Erika"), Some("Beispiel"), true));
        assert_eq!((l[0].anrede.as_deref(), l[0].vorname.as_deref(), l[0].nachname.as_deref(), l[0].du), (None, None, None, false));
        let r = resolve_rows(db, Some(7), FOR_INVOICE).await.unwrap();
        assert_eq!(r.rows.len(), 2);
        assert_eq!(r.contact("CHEF@example.com").and_then(|c| c.nachname.as_deref()), Some("Beispiel"));
        assert!(r.contact("einkauf@example.com").is_none(), "rows of other purposes never give the salutation");
        assert_eq!(r.first_contact("Buchhaltung@example.com").map(|c| c.email.as_str()), Some("buchhaltung@example.com"));
        assert!(r.contact("fremd@example.com").is_none());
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
        // contact: no line breaks (mail text), known salutations only, at most 50 characters
        let c = |an: Option<&str>, v: Option<&str>, n: Option<&str>| AdrEmailInput {
            zweck: Some("rechnung".into()),
            email: "a@example.com".into(),
            anrede: an.map(Into::into),
            vorname: v.map(Into::into),
            nachname: n.map(Into::into),
            ..Default::default()
        };
        assert!(replace(db, &a, 7, &[c(None, None, Some("Muster\r\nBcc: x@example.com"))]).await.unwrap_err().to_string().contains("Zeilenumbr"));
        assert!(replace(db, &a, 7, &[c(None, Some("Kim\n"), None)]).await.is_ok(), "trailing whitespace is trimmed");
        assert!(replace(db, &a, 7, &[c(None, Some("K\u{7}im"), None)]).await.is_err());
        assert!(replace(db, &a, 7, &[c(Some("divers"), None, None)]).await.unwrap_err().to_string().contains("Anrede"));
        assert!(replace(db, &a, 7, &[c(None, Some(&"x".repeat(51)), None)]).await.is_err());
        replace(db, &a, 7, &[c(Some("–"), Some(&"x".repeat(50)), None)]).await.unwrap();
        assert_eq!(list(db, 7).await.unwrap()[0].anrede, None);
        replace(db, &a, 7, &[row("mahnung", "mahnung@example.com"), row("rechnung", "buchhaltung@example.com")]).await.unwrap();
        assert_eq!(list(db, 7).await.unwrap().len(), 2);
        assert_eq!(all(db).await.unwrap().get(&7).map(Vec::len), Some(2));
        // deleting the address deletes its rows
        db.execute_raw("DELETE FROM adr WHERE ID = 7").await.unwrap();
        assert_eq!(db.scalar(&format!("SELECT COUNT(*) FROM {TABLE} WHERE Adr_ID = 7"), &[]).await.unwrap().as_i64(), Some(0));
        assert_eq!(resolve(db, None, FOR_INVOICE).await.unwrap(), (vec![], String::new()));
    }

    #[test]
    fn du_accepts_bool_and_flag() {
        let p = |j: &str| serde_json::from_str::<AdrEmailInput>(j).map(|r| r.du);
        assert_eq!(p(r#"{"email":"a@example.com"}"#).unwrap(), false);
        assert_eq!(p(r#"{"email":"a@example.com","du":true}"#).unwrap(), true);
        assert_eq!(p(r#"{"email":"a@example.com","du":1}"#).unwrap(), true);
        assert_eq!(p(r#"{"email":"a@example.com","du":0}"#).unwrap(), false);
        assert_eq!(p(r#"{"email":"a@example.com","du":null}"#).unwrap(), false);
        assert!(p(r#"{"email":"a@example.com","du":"ja"}"#).is_err());
        assert_eq!(salutation_code(Some(" HERR ")).unwrap().as_deref(), Some("herr"));
        assert_eq!(salutation_code(Some("")).unwrap(), None);
        assert_eq!(salutation_code(Some("-")).unwrap(), None);
    }

    #[test]
    fn names_without_control_or_format_characters() {
        for c in ['\n', '\r', '\t', '\u{7}', '\u{85}', '\u{202E}', '\u{200B}', '\u{2028}', '\u{2029}', '\u{FEFF}', '\u{AD}', '\u{2066}', '\u{E0041}'] {
            assert!(forbidden_char(c), "{:x}", c as u32);
            assert!(check_name(Some(&format!("Mus{c}ter")), "Nachname").is_err(), "{:x}", c as u32);
        }
        for c in ['a', 'ß', 'Ø', 'ë', ' ', '-', '\'', '\u{2019}'] {
            assert!(!forbidden_char(c), "{c}");
        }
        assert_eq!(check_name(Some(" Zoë Ñúñez-Øre "), "Vorname").unwrap().as_deref(), Some("Zoë Ñúñez-Øre"));
    }

    /// A v25 database (without the contact columns) is raised to v26; rows
    /// read and written before the upgrade work without them.
    #[tokio::test]
    async fn upgrade_v25_adds_contact_columns() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db(dir.path()).await;
        db.execute_raw("INSERT INTO adr (ID, Bezeichnung, EMail) VALUES (7, 'Kunde', 'info@example.com')").await.unwrap();
        for c in ["Anrede", "Vorname", "Nachname", "Du"] {
            db.execute_raw(&format!("ALTER TABLE {TABLE} DROP COLUMN {c}")).await.unwrap();
        }
        db.execute_raw("UPDATE elager_meta SET val = 25 WHERE name = 'ddl_version'").await.unwrap();
        db.reload_schema().await.unwrap();
        assert!(!has_contact(&*db.schema().await));
        let a = Actor::new("test");
        replace(&db, &a, 7, &[row("rechnung", "alt@example.com")]).await.unwrap();
        assert_eq!(list(&db, 7).await.unwrap()[0].du, false);
        let with = AdrEmailInput { nachname: Some("Muster".into()), ..row("rechnung", "alt@example.com") };
        assert!(replace(&db, &a, 7, &[with.clone()]).await.unwrap_err().to_string().contains("v26"));
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(25));
        assert!(has_contact(&*db.schema().await));
        assert_eq!(list(&db, 7).await.unwrap()[0].email, "alt@example.com");
        replace(&db, &a, 7, &[with]).await.unwrap();
        assert_eq!(list(&db, 7).await.unwrap()[0].nachname.as_deref(), Some("Muster"));
        // idempotent
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), None);
        db.execute_raw("UPDATE elager_meta SET val = 25 WHERE name = 'ddl_version'").await.unwrap();
        db.reload_schema().await.unwrap();
        assert_eq!(crate::db::ddl::upgrade(&db).await.unwrap(), Some(25));
    }

    #[tokio::test]
    async fn emails_per_purpose_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let db = test_db(dir.path()).await;
        db.execute_raw("INSERT INTO adr (ID, Bezeichnung, EMail) VALUES (7, 'Kunde', 'info@example.com')").await.unwrap();
        suite(&db).await;
    }
}
