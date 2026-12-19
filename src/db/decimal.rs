// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Exact `DECIMAL` columns (amounts, quantities, rates of the sales tables) as
//! [`rust_decimal::Decimal`] on all three databases.
//!
//! The generic row decoder turns `DECIMAL` into `f64` ([`Value::Float`]), and
//! SQLite keeps a `DECIMAL` column as REAL/INTEGER without scale. Money must
//! never pass through `f64` arithmetic, so:
//!
//! * **Reading:** select the column as text with [`select`] (or [`text`] for an
//!   expression) – `CAST(col AS TEXT)` on SQLite/PostgreSQL, `CAST(col AS CHAR)`
//!   on MySQL/MariaDB – and parse it with [`get`] / [`parse`]. PostgreSQL and
//!   MySQL give the exact decimal ("12.50"); SQLite gives the REAL with 15
//!   significant digits ("12.5"), exact for every value of `DECIMAL(15,s)`.
//!   [`parse`] also takes an integer or a float (a column read without
//!   [`select`]) through its shortest decimal form, never by a binary cast.
//! * **Writing with own SQL:** placeholder [`param`] (`CAST(? AS DECIMAL(15,2))`)
//!   bound with [`value`] (the decimal as text, or NULL). The database parses
//!   the text, rounds to the column's scale and stores it.
//! * **Writing through `crud`:** [`crud_value`] – the value rounded to the
//!   column's scale. `crud` binds a `DECIMAL` column as `f64` (its column kind);
//!   for at most 15 significant digits – all values of `DECIMAL(15,s)` and
//!   `DECIMAL(5,2)` – the database's conversion gives back the same decimal
//!   (tested on all three databases in `domain::sales_company`).
//! * **Rounding:** [`round`] rounds commercially (half away from zero) to the
//!   column's scale; [`Scale::check`] refuses a value too large for the column.

// the write helpers are for the invoice code (R1); used in the tests until then
#![allow(dead_code)]

use super::{Backend, Row, Value};
use anyhow::{anyhow, Result};
use rust_decimal::{Decimal, RoundingStrategy};
use std::str::FromStr;

/// Column types of the sales tables (see `ddl_sales::Ty`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    /// amount: `DECIMAL(15,2)`
    Money,
    /// quantity, unit price: `DECIMAL(15,4)`
    Qty,
    /// percentage (VAT rate, discount, mark-up): `DECIMAL(5,2)`
    Pct,
}

impl Scale {
    /// (precision, scale) of the column type.
    pub fn precision(self) -> (u32, u32) {
        match self {
            Scale::Money => (15, 2),
            Scale::Qty => (15, 4),
            Scale::Pct => (5, 2),
        }
    }

    /// The SQL type, e.g. `DECIMAL(15,2)`.
    pub fn sql(self) -> String {
        let (p, s) = self.precision();
        format!("DECIMAL({p},{s})")
    }

    /// Fits `d` (after [`round`]) into the column? Err with a German message
    /// naming `what` otherwise.
    pub fn check(self, d: Decimal, what: &str) -> Result<Decimal> {
        let (p, s) = self.precision();
        let r = round(d, self);
        // integer digits allowed: precision − scale
        let limit = Decimal::from_i128_with_scale(10i128.pow(p - s), 0);
        if r.abs() >= limit {
            return Err(crate::domain::invalid(format!("{what}: {d} ist zu groß (höchstens {} Stellen vor dem Komma)", p - s)));
        }
        Ok(r)
    }
}

/// `expr` as text in the dialect (for parsing with [`parse`]).
pub fn text(backend: Backend, expr: &str) -> String {
    match backend {
        Backend::MySql => format!("CAST({expr} AS CHAR)"),
        _ => format!("CAST({expr} AS TEXT)"),
    }
}

/// Select item `CAST(col AS TEXT) AS alias` (MySQL: `AS CHAR`). Read the
/// result with [`get`]`(row, alias)`; the alias is lower case in the row.
pub fn select(backend: Backend, col: &str, alias: &str) -> String {
    format!("{} AS {alias}", text(backend, col))
}

/// Placeholder that writes a decimal bound with [`value`] exactly:
/// `CAST(? AS DECIMAL(15,2))` (valid on all three databases).
pub fn param(scale: Scale) -> String {
    format!("CAST(? AS {})", scale.sql())
}

/// The value for a [`param`] placeholder: the decimal as text, or NULL.
pub fn value(d: Option<Decimal>) -> Value {
    match d {
        Some(d) => Value::Text(d.to_string()),
        None => Value::Null,
    }
}

/// The value for a `DECIMAL` column written through `crud` (which binds the
/// column as `f64`): rounded to the column's scale first, so the database
/// stores exactly this decimal (see the module documentation).
pub fn crud_value(d: Option<Decimal>, scale: Scale) -> Value {
    match d {
        Some(d) => Value::Text(round(d, scale).to_string()),
        None => Value::Null,
    }
}

/// Commercial rounding (half away from zero) to the scale of the column.
pub fn round(d: Decimal, scale: Scale) -> Decimal {
    d.round_dp_with_strategy(scale.precision().1, RoundingStrategy::MidpointAwayFromZero)
}

/// `d` with exactly the scale of the column (`85` → `85.00` for money): for
/// display and JSON.
pub fn fixed(d: Decimal, scale: Scale) -> Decimal {
    let mut r = round(d, scale);
    r.rescale(scale.precision().1);
    r
}

/// Parses a decimal from text: `12.50`, `-3`, `1e2` (SQLite may print large
/// or small REALs in exponent form), a decimal comma (`12,50`) too. Empty → None.
pub fn parse_str(s: &str) -> Result<Option<Decimal>> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let t = t.replace(',', ".");
    let d = Decimal::from_str(&t)
        .or_else(|_| Decimal::from_scientific(&t))
        .map_err(|_| crate::domain::invalid(format!("„{s}“ ist keine Zahl")))?;
    Ok(Some(d.normalize()))
}

/// A database value as decimal: text (from [`select`]), integer, or a float
/// through its shortest decimal form (`0.1` stays `0.1`). NULL → None.
pub fn parse(v: &Value) -> Result<Option<Decimal>> {
    match v {
        Value::Null | Value::NullOf(_) => Ok(None),
        Value::Text(s) => parse_str(s),
        Value::Int(i) => Ok(Some(Decimal::from(*i))),
        Value::Bool(b) => Ok(Some(Decimal::from(*b as i64))),
        Value::Float(f) if f.is_finite() => parse_str(&f.to_string()),
        // MySQL may hand out CAST(… AS CHAR) as bytes under a binary collation
        Value::Blob(b) => parse_str(&String::from_utf8_lossy(b)),
        other => Err(anyhow!("Kein Dezimalwert: {other:?}")),
    }
}

/// The decimal in column `key` (lower case) of `row`; missing or NULL → None.
pub fn get(row: &Row, key: &str) -> Result<Option<Decimal>> {
    match row.get(key) {
        None => Ok(None),
        Some(v) => parse(v).map_err(|e| anyhow!("Spalte {key}: {e:#}")),
    }
}

/// A decimal from JSON (API/MCP): a number or a string (`"12,50"` too);
/// null or "" → None. `what` names the field in the error.
pub fn from_json(v: &serde_json::Value, what: &str) -> Result<Option<Decimal>> {
    match v {
        serde_json::Value::Null => Ok(None),
        // the number's own text (serde_json keeps it as written for floats via to_string)
        serde_json::Value::Number(n) => parse_str(&n.to_string()).map_err(|_| crate::domain::invalid(format!("{what}: keine Zahl"))),
        serde_json::Value::String(s) => parse_str(s).map_err(|_| crate::domain::invalid(format!("{what}: „{s}“ ist keine Zahl"))),
        _ => Err(crate::domain::invalid(format!("{what}: Zahl erwartet"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    #[test]
    fn sql_fragments() {
        assert_eq!(select(Backend::Sqlite, "Stundensatz", "stundensatz"), "CAST(Stundensatz AS TEXT) AS stundensatz");
        assert_eq!(select(Backend::Postgres, "f.Satz", "satz"), "CAST(f.Satz AS TEXT) AS satz");
        assert_eq!(select(Backend::MySql, "Satz", "satz"), "CAST(Satz AS CHAR) AS satz");
        assert_eq!(param(Scale::Money), "CAST(? AS DECIMAL(15,2))");
        assert_eq!(param(Scale::Qty), "CAST(? AS DECIMAL(15,4))");
        assert_eq!(param(Scale::Pct), "CAST(? AS DECIMAL(5,2))");
        assert_eq!(value(Some(d("12.50"))), Value::Text("12.50".into()));
        assert_eq!(value(None), Value::Null);
    }

    #[test]
    fn parsing() {
        assert_eq!(parse(&Value::Text("12.50".into())).unwrap(), Some(d("12.5")));
        assert_eq!(parse(&Value::Text(" 12,5 ".into())).unwrap(), Some(d("12.5")));
        assert_eq!(parse(&Value::Text("1e2".into())).unwrap(), Some(d("100")));
        assert_eq!(parse(&Value::Text("1.5E-3".into())).unwrap(), Some(d("0.0015")));
        assert_eq!(parse(&Value::Int(7)).unwrap(), Some(d("7")));
        // a float through its shortest form, not its binary value
        assert_eq!(parse(&Value::Float(0.1)).unwrap(), Some(d("0.1")));
        assert_eq!(parse(&Value::Float(0.1 + 0.2)).unwrap().unwrap().round_dp(2), d("0.3"));
        assert_eq!(parse(&Value::Float(1234567890123.45)).unwrap(), Some(d("1234567890123.45")));
        assert_eq!(parse(&Value::Null).unwrap(), None);
        assert_eq!(parse(&Value::Text("".into())).unwrap(), None);
        assert!(parse(&Value::Text("zwölf".into())).is_err());
        assert!(parse(&Value::Float(f64::NAN)).is_err());
    }

    #[test]
    fn rounding_and_limits() {
        assert_eq!(round(d("2.345"), Scale::Money), d("2.35"));
        assert_eq!(round(d("-2.345"), Scale::Money), d("-2.35"));
        assert_eq!(round(d("2.34449"), Scale::Money), d("2.34"));
        assert_eq!(round(d("1.23456"), Scale::Qty), d("1.2346"));
        assert_eq!(fixed(d("85"), Scale::Money).to_string(), "85.00");
        assert_eq!(fixed(d("12.5"), Scale::Pct).to_string(), "12.50");
        assert_eq!(fixed(d("1.5"), Scale::Qty).to_string(), "1.5000");
        assert_eq!(Scale::Pct.check(d("999.99"), "Aufschlag").unwrap(), d("999.99"));
        assert!(Scale::Pct.check(d("999.995"), "Aufschlag").is_err(), "rounds to 1000.00");
        assert!(Scale::Pct.check(d("1000"), "Aufschlag").is_err());
        assert!(Scale::Money.check(d("9999999999999.99"), "Betrag").is_ok());
        assert!(Scale::Money.check(d("10000000000000"), "Betrag").is_err());
        assert_eq!(crud_value(Some(d("10.005")), Scale::Money), Value::Text("10.01".into()));
    }

    #[test]
    fn json() {
        use serde_json::json;
        assert_eq!(from_json(&json!(85), "x").unwrap(), Some(d("85")));
        assert_eq!(from_json(&json!(12.5), "x").unwrap(), Some(d("12.5")));
        assert_eq!(from_json(&json!("12,50"), "x").unwrap(), Some(d("12.5")));
        assert_eq!(from_json(&json!(""), "x").unwrap(), None);
        assert_eq!(from_json(&json!(null), "x").unwrap(), None);
        assert!(from_json(&json!(true), "x").is_err());
    }
}
