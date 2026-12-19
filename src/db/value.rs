// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Datenbank-unabhängige Werte und Zeilen.
//!
//! ElagER arbeitet direkt auf dem EleLa-Schema. Da dieselbe Datenbank je nach
//! Installation als SQLite, PostgreSQL oder MySQL/MariaDB vorliegt, werden alle
//! Werte in diesen neutralen Typ übersetzt. Zeilen werden mit Spaltennamen in
//! Kleinbuchstaben geliefert (PostgreSQL faltet unquotierte Bezeichner ohnehin
//! auf Kleinbuchstaben), damit Frontend, REST-API und MCP überall dieselben
//! Schlüssel sehen.

use chrono::{NaiveDate, NaiveDateTime};
use indexmap::IndexMap;
use serde::ser::{Serialize, Serializer};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    /// NULL for a column of known type. PostgreSQL needs the parameter type:
    /// an untyped NULL is sent as text and refused for integer/date columns.
    NullOf(super::schema::ColKind),
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Blob(Vec<u8>),
    Date(NaiveDate),
    DateTime(NaiveDateTime),
    Json(serde_json::Value),
}

pub type Row = IndexMap<String, Value>;

/// EleLa speichert Zeitstempel als `YYYY-MM-DD HH:MM:SS.zzz` (Lokalzeit).
pub const ELELA_DATETIME_FMT: &str = "%Y-%m-%d %H:%M:%S%.3f";
pub const ELELA_DATE_FMT: &str = "%Y-%m-%d";

impl Value {
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null | Value::NullOf(_))
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) => Some(*f as i64),
            Value::Bool(b) => Some(*b as i64),
            Value::Text(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            Value::Text(s) => s.trim().replace(',', ".").parse().ok(),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }

    /// Textdarstellung für Anzeige, Suche und Export.
    pub fn to_text(&self) -> Option<String> {
        match self {
            Value::Null | Value::NullOf(_) => None,
            Value::Bool(b) => Some(if *b { "1".into() } else { "0".into() }),
            Value::Int(i) => Some(i.to_string()),
            Value::Float(f) => Some(fmt_float(*f)),
            Value::Text(s) => Some(s.clone()),
            Value::Blob(b) => Some(format!("<{} Bytes>", b.len())),
            Value::Date(d) => Some(d.format(ELELA_DATE_FMT).to_string()),
            Value::DateTime(d) => Some(d.format(ELELA_DATETIME_FMT).to_string()),
            Value::Json(j) => Some(j.to_string()),
        }
    }

    /// Wandelt einen JSON-Wert aus API/MCP in einen Datenbankwert.
    pub fn from_json(v: &serde_json::Value) -> Value {
        match v {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Int(*b as i64),
            serde_json::Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Value::Int(i)
                } else {
                    Value::Float(n.as_f64().unwrap_or(0.0))
                }
            }
            serde_json::Value::String(s) => Value::Text(s.clone()),
            other => Value::Json(other.clone()),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }
}

fn fmt_float(f: f64) -> String {
    if f.fract() == 0.0 && f.abs() < 1e15 {
        format!("{f:.1}")
    } else {
        f.to_string()
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Value::Null | Value::NullOf(_) => s.serialize_none(),
            Value::Bool(b) => s.serialize_bool(*b),
            Value::Int(i) => s.serialize_i64(*i),
            Value::Float(f) => {
                if f.is_finite() {
                    s.serialize_f64(*f)
                } else {
                    s.serialize_none()
                }
            }
            Value::Text(t) => s.serialize_str(t),
            // Binärdaten (Bilder) werden über eigene Endpunkte ausgeliefert.
            Value::Blob(b) => s.serialize_str(&format!("<{} Bytes>", b.len())),
            Value::Date(d) => s.serialize_str(&d.format(ELELA_DATE_FMT).to_string()),
            Value::DateTime(d) => s.serialize_str(&d.format(ELELA_DATETIME_FMT).to_string()),
            Value::Json(j) => j.serialize(s),
        }
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Value::Int(v)
    }
}
impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Value::Int(v as i64)
    }
}
impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Float(v)
    }
}
impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::Text(v.to_string())
    }
}
impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::Text(v)
    }
}
impl From<NaiveDateTime> for Value {
    fn from(v: NaiveDateTime) -> Self {
        Value::DateTime(v)
    }
}
impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(v: Option<T>) -> Self {
        v.map(Into::into).unwrap_or(Value::Null)
    }
}

/// Bequemer Zugriff auf Zeilenfelder (Schlüssel in Kleinbuchstaben).
pub trait RowExt {
    fn int(&self, key: &str) -> Option<i64>;
    fn float(&self, key: &str) -> Option<f64>;
    fn text(&self, key: &str) -> Option<String>;
}

impl RowExt for Row {
    fn int(&self, key: &str) -> Option<i64> {
        self.get(key).and_then(Value::as_i64)
    }
    fn float(&self, key: &str) -> Option<f64> {
        self.get(key).and_then(Value::as_f64)
    }
    fn text(&self, key: &str) -> Option<String> {
        self.get(key).and_then(Value::to_text)
    }
}

/// Aktueller Zeitpunkt (Lokalzeit) mit Millisekunden – wie EleLa.
pub fn now() -> NaiveDateTime {
    let n = chrono::Local::now().naive_local();
    let ms = n.and_utc().timestamp_subsec_millis();
    n.with_nanosecond_ms(ms)
}

trait WithMs {
    fn with_nanosecond_ms(self, ms: u32) -> Self;
}
impl WithMs for NaiveDateTime {
    fn with_nanosecond_ms(self, ms: u32) -> Self {
        use chrono::Timelike;
        self.with_nanosecond(ms * 1_000_000).unwrap_or(self)
    }
}

/// Delphi-`TDateTime`: Tage seit 30.12.1899 inkl. Tagesbruchteil (Feld `IDGUIDT`).
pub fn delphi_datetime(dt: NaiveDateTime) -> f64 {
    let epoch = NaiveDate::from_ymd_opt(1899, 12, 30)
        .unwrap()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    let d = dt - epoch;
    d.num_milliseconds() as f64 / 86_400_000.0
}

/// EleLa-GUID im Delphi-Format `{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`.
pub fn new_guid() -> String {
    format!("{{{}}}", uuid::Uuid::new_v4().to_string().to_uppercase())
}

/// Parst einen Datums-/Zeitstempel in den von EleLa genutzten Formaten.
pub fn parse_datetime(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    for f in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%d.%m.%Y %H:%M:%S",
        "%d.%m.%Y %H:%M",
    ] {
        if let Ok(d) = NaiveDateTime::parse_from_str(s, f) {
            return Some(d);
        }
    }
    parse_date(s).and_then(|d| d.and_hms_opt(0, 0, 0))
}

pub fn parse_date(s: &str) -> Option<NaiveDate> {
    let s = s.trim();
    let s10 = s.get(..10).unwrap_or(s);
    for f in ["%Y-%m-%d", "%d.%m.%Y"] {
        if let Ok(d) = NaiveDate::parse_from_str(s10, f) {
            return Some(d);
        }
    }
    NaiveDate::parse_from_str(s, "%d.%m.%Y").ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delphi_matches_elela() {
        // Aus EleLa.sq3: AendDatum 2021-02-01 18:12:44.821 -> IDGUIDT 44228.7588520949
        let dt = parse_datetime("2021-02-01 18:12:44.821").unwrap();
        let v = delphi_datetime(dt);
        assert!((v - 44228.7588520949).abs() < 1e-8, "{v}");
    }

    #[test]
    fn guid_format() {
        let g = new_guid();
        assert_eq!(g.len(), 38);
        assert!(g.starts_with('{') && g.ends_with('}'));
        assert_eq!(g, g.to_uppercase());
    }
}
