// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Schema-Erkennung der angebundenen EleLa-Datenbank.
//!
//! ElagER verändert das EleLa-Schema nicht. Stattdessen wird beim Start gelesen,
//! welche Tabellen und Spalten tatsächlich vorhanden sind (je nach EleLa-Version
//! unterschiedlich), und alle Schreibzugriffe werden auf diese Spalten begrenzt
//! und in den passenden Datentyp umgewandelt.

use super::{Backend, Db, Value};
use anyhow::Result;
use indexmap::IndexMap;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ColKind {
    Int,
    Float,
    Text,
    Date,
    DateTime,
    Json,
    Blob,
    Bool,
}

impl ColKind {
    pub fn from_sql_type(t: &str) -> ColKind {
        let t = t.to_lowercase();
        if t.contains("timestamp") || t.contains("datetime") {
            ColKind::DateTime
        } else if t.contains("date") {
            ColKind::Date
        } else if t.contains("bool") || t == "bit" {
            ColKind::Bool
        } else if t.contains("int") {
            ColKind::Int
        } else if t.contains("double")
            || t.contains("real")
            || t.contains("float")
            || t.contains("numeric")
            || t.contains("decimal")
        {
            ColKind::Float
        } else if t.contains("json") {
            ColKind::Json
        } else if t.contains("blob") || t.contains("bytea") || t.contains("binary") {
            ColKind::Blob
        } else {
            ColKind::Text
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ColumnInfo {
    /// Spaltenname wie in der Datenbank.
    pub name: String,
    pub sql_type: String,
    pub kind: ColKind,
    /// ID wird von der Datenbank vergeben (AutoInc/Serial/Identity).
    pub auto: bool,
    /// Longest text in characters (`VARCHAR(n)`/`CHAR(n)`); `None` for other
    /// types and unlimited text.
    pub max_len: Option<usize>,
}

/// `s` cut to `n` characters – or, `bytes`, to at most `n` bytes without
/// splitting a character; trailing blanks removed.
pub fn fit_text(s: &str, n: usize, bytes: bool) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i >= n || (bytes && out.len() + c.len_utf8() > n) {
            break;
        }
        out.push(c);
    }
    out.trim_end().to_string()
}

/// Length limit of a `VARCHAR(n)`/`CHAR(n)` type name (SQLite declared type).
fn declared_len(ty: &str) -> Option<usize> {
    let t = ty.trim().to_lowercase();
    if !(t.starts_with("varchar") || t.starts_with("char") || t.starts_with("character") || t.starts_with("nvarchar")) {
        return None;
    }
    let (_, rest) = t.split_once('(')?;
    rest.split(')').next()?.trim().parse().ok()
}

#[derive(Debug, Clone, Serialize)]
pub struct TableInfo {
    pub name: String,
    /// Schlüssel: Spaltenname in Kleinbuchstaben.
    pub columns: IndexMap<String, ColumnInfo>,
    /// The ElagER stamp trigger of this table exists (fills IDGUID, IDGUIDT and
    /// AendDatum); without it the application stamps (see `crud`).
    pub stamped: bool,
}

impl TableInfo {
    pub fn col(&self, name: &str) -> Option<&ColumnInfo> {
        self.columns.get(&name.to_lowercase())
    }
    pub fn has(&self, name: &str) -> bool {
        self.columns.contains_key(&name.to_lowercase())
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Schema {
    pub backend: Option<Backend>,
    /// Schlüssel: Tabellenname in Kleinbuchstaben.
    pub tables: IndexMap<String, TableInfo>,
    /// EleLa-Datenbankversion aus `param` (ParNr 1).
    pub elela_version: Option<String>,
    /// Version der ElagER-Erweiterung (Trigger/Audit), falls installiert.
    pub elager_ddl_version: Option<i64>,
    /// PostgreSQL with `server_encoding` `SQL_ASCII`: a `VARCHAR(n)` holds n
    /// bytes, not n characters (UTF-8 umlauts count twice).
    pub byte_text: bool,
}

impl Schema {
    pub fn table(&self, name: &str) -> Option<&TableInfo> {
        self.tables.get(&name.to_lowercase())
    }
    pub fn has_table(&self, name: &str) -> bool {
        self.tables.contains_key(&name.to_lowercase())
    }
    pub fn has_col(&self, table: &str, col: &str) -> bool {
        self.table(table).map(|t| t.has(col)).unwrap_or(false)
    }

    /// `s` cut to what a `VARCHAR(n)` of this database holds: n characters,
    /// or n bytes (at a character boundary) when [`Schema::byte_text`].
    pub fn fit(&self, s: &str, n: usize) -> String {
        fit_text(s, n, self.byte_text)
    }

    /// Ist das eine EleLa-Datenbank? (Kerntabellen vorhanden)
    pub fn is_elela(&self) -> bool {
        ["param", "bauteil", "bauteilvariante", "tree_typ", "kiste"]
            .iter()
            .all(|t| self.has_table(t))
    }

    /// Wandelt einen Wert in den Spaltentyp um (z. B. Text → Datum für PostgreSQL).
    pub fn coerce(&self, table: &str, col: &str, v: Value) -> Value {
        let Some(c) = self.table(table).and_then(|t| t.col(col)) else {
            return v;
        };
        coerce(c.kind, v)
    }
}

/// Converts a value to the column type; NULL becomes a NULL of that type.
pub fn coerce(kind: ColKind, v: Value) -> Value {
    match coerce_value(kind, v) {
        Value::Null | Value::NullOf(_) => Value::NullOf(kind),
        v => v,
    }
}

fn coerce_value(kind: ColKind, v: Value) -> Value {
    use super::value::{parse_date, parse_datetime};
    match (kind, v) {
        (_, Value::Null) => Value::Null,
        (ColKind::Int | ColKind::Bool, Value::Text(s)) if s.trim().is_empty() => Value::Null,
        (ColKind::Int | ColKind::Bool, v) => v.as_i64().map(Value::Int).unwrap_or(Value::Null),
        (ColKind::Float, Value::Text(s)) if s.trim().is_empty() => Value::Null,
        (ColKind::Float, v) => v.as_f64().map(Value::Float).unwrap_or(Value::Null),
        (ColKind::Date, Value::Text(s)) => {
            if s.trim().is_empty() {
                Value::Null
            } else {
                parse_date(&s).map(Value::Date).unwrap_or(Value::Null)
            }
        }
        (ColKind::Date, Value::DateTime(d)) => Value::Date(d.date()),
        (ColKind::DateTime, Value::Text(s)) => {
            if s.trim().is_empty() {
                Value::Null
            } else {
                parse_datetime(&s).map(Value::DateTime).unwrap_or(Value::Null)
            }
        }
        (ColKind::DateTime, Value::Date(d)) => Value::DateTime(d.and_hms_opt(0, 0, 0).unwrap()),
        (ColKind::Json, Value::Text(s)) => {
            if s.trim().is_empty() {
                Value::Null
            } else {
                serde_json::from_str(&s).map(Value::Json).unwrap_or(Value::Text(s))
            }
        }
        (ColKind::Text, Value::Int(i)) => Value::Text(i.to_string()),
        (ColKind::Text, Value::Float(f)) => Value::Text(f.to_string()),
        (ColKind::Text, Value::Json(j)) => Value::Text(j.to_string()),
        (_, v) => v,
    }
}

pub async fn load(db: &Db) -> Result<Schema> {
    let mut s = Schema {
        backend: Some(db.backend),
        ..Default::default()
    };
    match db.backend {
        Backend::Sqlite => {
            let tables = db
                .query(
                    "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
                    &[],
                )
                .await?;
            for t in tables {
                let Some(tname) = t.get("name").and_then(Value::to_text) else { continue };
                let cols = db
                    .query(&format!("PRAGMA table_info(\"{}\")", tname.replace('"', "")), &[])
                    .await?;
                let mut ti = TableInfo {
                    stamped: false,
                    name: tname.clone(),
                    columns: IndexMap::new(),
                };
                for c in cols {
                    let name = c.get("name").and_then(Value::to_text).unwrap_or_default();
                    let ty = c.get("type").and_then(Value::to_text).unwrap_or_default();
                    let pk = c.get("pk").and_then(Value::as_i64).unwrap_or(0) > 0;
                    ti.columns.insert(
                        name.to_lowercase(),
                        ColumnInfo {
                            kind: ColKind::from_sql_type(&ty),
                            auto: pk && ty.eq_ignore_ascii_case("integer"),
                            name,
                            max_len: declared_len(&ty),
                            sql_type: ty,
                        },
                    );
                }
                s.tables.insert(tname.to_lowercase(), ti);
            }
        }
        Backend::Postgres | Backend::MySql => {
            let sql = if db.backend == Backend::Postgres {
                "SELECT table_name, column_name, data_type, column_default, is_identity AS extra, \
                 CAST(character_maximum_length AS INTEGER) AS max_len \
                 FROM information_schema.columns WHERE table_schema = current_schema() \
                 ORDER BY table_name, ordinal_position"
            } else {
                "SELECT table_name, column_name, data_type, column_default, extra, \
                 CAST(character_maximum_length AS SIGNED) AS max_len \
                 FROM information_schema.columns WHERE table_schema = database() \
                 ORDER BY table_name, ordinal_position"
            };
            for c in db.query(sql, &[]).await? {
                let tname = c.get("table_name").and_then(Value::to_text).unwrap_or_default();
                let name = c.get("column_name").and_then(Value::to_text).unwrap_or_default();
                let ty = c.get("data_type").and_then(Value::to_text).unwrap_or_default();
                let def = c.get("column_default").and_then(Value::to_text).unwrap_or_default();
                let extra = c.get("extra").and_then(Value::to_text).unwrap_or_default();
                let auto = def.contains("nextval")
                    || extra.eq_ignore_ascii_case("yes")
                    || extra.to_lowercase().contains("auto_increment");
                // Only VARCHAR/CHAR: MySQL also reports a length for TEXT types.
                let max_len = matches!(ty.to_lowercase().as_str(), "varchar" | "char" | "character varying" | "character")
                    .then(|| c.get("max_len").and_then(Value::as_i64))
                    .flatten()
                    .and_then(|n| usize::try_from(n).ok());
                let ti = s.tables.entry(tname.to_lowercase()).or_insert_with(|| TableInfo {
                    stamped: false,
                    name: tname.clone(),
                    columns: IndexMap::new(),
                });
                ti.columns.insert(
                    name.to_lowercase(),
                    ColumnInfo {
                        kind: ColKind::from_sql_type(&ty),
                        auto,
                        name,
                        max_len,
                        sql_type: ty,
                    },
                );
            }
        }
    }
    if db.backend == Backend::Postgres {
        if let Ok(Some(r)) = db.query_one("SHOW server_encoding", &[]).await {
            s.byte_text = r.get("server_encoding").and_then(Value::to_text).is_some_and(|e| e.eq_ignore_ascii_case("SQL_ASCII"));
        }
    }
    if s.has_table("param") {
        if let Ok(Some(r)) = db
            .query_one("SELECT ValText FROM param WHERE ParNr = 1", &[])
            .await
        {
            s.elela_version = r.get("valtext").and_then(Value::to_text);
        }
    }
    // which tables carry the ElagER stamp trigger: per table, a table added later
    // (EleLa update) or a removed extension has none, and crud stamps it itself
    let triggers = match db.backend {
        Backend::Sqlite => "SELECT tbl_name AS t, name AS n FROM sqlite_master WHERE type = 'trigger' AND name LIKE 'elager%'",
        Backend::Postgres => {
            "SELECT c.relname AS t, g.tgname AS n FROM pg_trigger g JOIN pg_class c ON c.oid = g.tgrelid \
             JOIN pg_namespace ns ON ns.oid = c.relnamespace \
             WHERE ns.nspname = current_schema() AND NOT g.tgisinternal AND g.tgname LIKE 'elager%'"
        }
        Backend::MySql => {
            "SELECT event_object_table AS t, trigger_name AS n FROM information_schema.triggers \
             WHERE trigger_schema = database() AND trigger_name LIKE 'elager%'"
        }
    };
    if let Ok(rows) = db.query(triggers, &[]).await {
        for r in rows {
            let (Some(t), Some(n)) = (r.get("t").and_then(Value::to_text), r.get("n").and_then(Value::to_text)) else { continue };
            let l = t.to_lowercase();
            if n.eq_ignore_ascii_case(&stamp_trigger(db.backend, &l)) {
                if let Some(ti) = s.tables.get_mut(&l) {
                    ti.stamped = true;
                }
            }
        }
    }
    if s.has_table("elager_meta") {
        if let Ok(v) = db
            .scalar("SELECT val FROM elager_meta WHERE name = 'ddl_version'", &[])
            .await
        {
            s.elager_ddl_version = v.as_i64();
        }
    }
    Ok(s)
}

/// Name of the ElagER trigger that stamps IDGUID/IDGUIDT/AendDatum of table `l`
/// (lower case), as created in `ddl`.
pub fn stamp_trigger(backend: Backend, l: &str) -> String {
    match backend {
        Backend::Sqlite => format!("elager_{l}_ai"),
        Backend::Postgres => format!("elager_stamp_{l}"),
        Backend::MySql => format!("elager_{l}_bi"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text for `VARCHAR(60)`: 60 characters, on SQL_ASCII 60 bytes
    /// without splitting a character (the "Amazon EU S.à r.l." release).
    #[test]
    fn fit_text_by_chars_or_bytes() {
        let name = "EB2026-0034 Amazon EU S.à r.l., Niederlassung Deutschland Grafikkarte";
        let c = fit_text(name, 60, false);
        assert_eq!(c.chars().count(), 60);
        assert!(c.len() > 60, "the à takes two bytes");
        let b = fit_text(name, 60, true);
        assert!(b.len() <= 60 && b.chars().count() == 59, "{b}");
        // never half a character
        assert_eq!(fit_text("ääää", 3, true), "ä");
        assert_eq!(fit_text("äöü  x", 4, false), "äöü");
        let s = Schema { byte_text: true, ..Default::default() };
        assert!(s.fit(&"€".repeat(30), 60).len() <= 60);
        assert_eq!(Schema::default().fit(&"€".repeat(70), 60).chars().count(), 60);
    }

    #[test]
    fn kinds() {
        assert_eq!(ColKind::from_sql_type("DATETIME"), ColKind::DateTime);
        assert_eq!(ColKind::from_sql_type("timestamp without time zone"), ColKind::DateTime);
        assert_eq!(ColKind::from_sql_type("DATE"), ColKind::Date);
        assert_eq!(ColKind::from_sql_type("INTEGER"), ColKind::Int);
        assert_eq!(ColKind::from_sql_type("double precision"), ColKind::Float);
        assert_eq!(ColKind::from_sql_type("VARCHAR(100)"), ColKind::Text);
        assert_eq!(ColKind::from_sql_type("JSON"), ColKind::Json);
        assert_eq!(ColKind::from_sql_type("bytea"), ColKind::Blob);
    }
}

#[cfg(test)]
mod coerce_tests {
    use super::*;

    #[test]
    fn declared_lengths() {
        assert_eq!(declared_len("VARCHAR(50)"), Some(50));
        assert_eq!(declared_len("varchar (100)"), Some(100));
        assert_eq!(declared_len("CHAR(38)"), Some(38));
        assert_eq!(declared_len("character varying(20)"), Some(20));
        assert_eq!(declared_len("TEXT"), None);
        assert_eq!(declared_len("VARCHAR"), None);
        assert_eq!(declared_len("DECIMAL(10,2)"), None);
    }

    /// Optional (`ELAGER_TEST_PG_URL`, EleLa schema): lengths from
    /// information_schema; reads only.
    #[tokio::test]
    async fn lengths_from_postgres() {
        let Some(url) = std::env::var("ELAGER_TEST_PG_URL").ok().filter(|u| !u.is_empty()) else { return };
        let db = crate::db::Db::connect(crate::db::ConnectOptions { url, readonly: true, create: false })
            .await
            .unwrap();
        let s = db.schema().await;
        let adr = s.table("adr").unwrap();
        assert_eq!(adr.col("email").unwrap().max_len, Some(50));
        assert_eq!(adr.col("bezeichnung").unwrap().max_len, Some(100));
        assert_eq!(adr.col("bemerkung").unwrap().max_len, None);
        assert_eq!(adr.col("id").unwrap().max_len, None);
    }

    #[test]
    fn nulls_keep_the_column_type() {
        // Empty select ("Kunde" not chosen) must reach PostgreSQL as an integer NULL.
        assert_eq!(coerce(ColKind::Int, Value::Null), Value::NullOf(ColKind::Int));
        assert_eq!(coerce(ColKind::Int, Value::Text(String::new())), Value::NullOf(ColKind::Int));
        assert_eq!(coerce(ColKind::Int, Value::Text("abc".into())), Value::NullOf(ColKind::Int));
        assert_eq!(coerce(ColKind::Date, Value::Text(" ".into())), Value::NullOf(ColKind::Date));
        assert_eq!(coerce(ColKind::Float, Value::Text("2.5".into())), Value::Float(2.5));
        assert_eq!(coerce(ColKind::Float, Value::Null), Value::NullOf(ColKind::Float));
        assert_eq!(coerce(ColKind::Int, Value::Text("7".into())), Value::Int(7));
        assert!(coerce(ColKind::Text, Value::Null).is_null());
    }
}
