// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Sales (phase R0 of `docs/ANGEBOT-RECHNUNG.md`): gap-free document numbers
//! and the VAT rate valid on a date. Tables and lock triggers: `db::ddl_sales`.
//!
//! VAT rates are data, never code: they live in `elager_ust_satz` (category,
//! level, rate, valid from/to). A new rate is a new row, the old row gets its
//! `Gueltig_Bis`; invoice lines keep the applied rate as a snapshot
//! (`elager_rechnungpos.USt_Satz`), so a later change never alters them.

// R0 provides the building blocks; issuing (R1) and delivering (R2) call them.
#![allow(dead_code)]

use super::invalid;
use crate::db::{Backend, RowExt, Tx, Value};
use anyhow::{anyhow, Result};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use std::str::FromStr;

/// Number range of a document kind (`elager_nummernkreis.Art`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocKind {
    Invoice,
    CreditNote,
    DeliveryNote,
    /// purchase order to a supplier (`domain::purchase_order`)
    PurchaseOrder,
    /// offer to a customer (`domain::offer`)
    Offer,
    /// booking of the journal (`domain::journal`)
    Booking,
    /// incoming document, an expense (`domain::incoming`)
    IncomingDoc,
    /// order confirmation to a customer (`domain::customer_ab`)
    CustomerAb,
}

impl DocKind {
    /// Value of `elager_nummernkreis.Art`.
    pub fn art(self) -> &'static str {
        match self {
            DocKind::Invoice => "Rechnung",
            DocKind::CreditNote => "Gutschrift",
            DocKind::DeliveryNote => "Lieferschein",
            DocKind::PurchaseOrder => "Bestellung",
            DocKind::Offer => "Angebot",
            DocKind::Booking => "Buchung",
            DocKind::IncomingDoc => "Eingangsbeleg",
            DocKind::CustomerAb => "Auftragsbestätigung",
        }
    }

    /// Prefix of a new range when no earlier year of the kind exists.
    pub fn default_prefix(self) -> &'static str {
        match self {
            DocKind::Invoice => "RE",
            DocKind::CreditNote => "GS",
            DocKind::DeliveryNote => "LS",
            DocKind::PurchaseOrder => "BE",
            DocKind::Offer => "AN",
            DocKind::Booking => "BU",
            DocKind::IncomingDoc => "EB",
            DocKind::CustomerAb => "AB",
        }
    }

    /// Digits of the running number: bookings are many (`BU2026-000001`),
    /// documents have four (`RE2026-0001`).
    pub fn digits(self) -> usize {
        match self {
            DocKind::Booking => 6,
            _ => 4,
        }
    }
}

/// Document number: prefix, year, dash, running number with at least four
/// digits (`RE2026-0001`).
pub fn format_number(prefix: &str, year: i32, nr: i64) -> String {
    format_number_width(prefix, year, nr, DocKind::Invoice.digits())
}

/// Like [`format_number`] with `width` digits at least (`BU2026-000001`).
pub fn format_number_width(prefix: &str, year: i32, nr: i64, width: usize) -> String {
    format!("{prefix}{year}-{nr:0width$}")
}

/// Allocates the next number of `kind` in `year` inside the caller's
/// transaction: no gap (a rolled back transaction gives its number back) and no
/// duplicate. The range row is locked until the transaction ends (PostgreSQL
/// `FOR NO KEY UPDATE`, MySQL/MariaDB `FOR UPDATE`; SQLite: the write lock of
/// `BEGIN IMMEDIATE`, see `Db::begin`). The row of a new year is created on
/// demand with the prefix of the kind's latest earlier year (else the default).
///
/// Creating that row concurrently is where deadlocks came from on
/// MySQL/MariaDB: write transactions run with READ COMMITTED (`Db::begin`), so
/// the locking read of a missing row locks nothing and two transactions both
/// reach the `INSERT … ON DUPLICATE KEY UPDATE`. The second waits for the
/// first one's new row with a next-key lock request that covers the gap in
/// front of it; when the first transaction then creates a second range row in
/// that gap (an invoice takes `Rechnung` and then the journal's `Buchung`),
/// its insert intention lock waits for the waiting request: error 1213. So on
/// MySQL a missing row is created only under a row lock on `elager_meta`
/// (`ddl_version`, written by the DDL only): the second transaction waits for
/// that lock (no gap lock queued on the range table), then finds the
/// committed row with its second locking read and never inserts. Only the
/// first allocation of a kind in a year takes it.
/// PostgreSQL has no gap locks: `ON CONFLICT DO NOTHING` waits for the
/// concurrent insert and the locking read after it returns the row (READ
/// COMMITTED). SQLite serialises all writers with `BEGIN IMMEDIATE`.
pub async fn next_number(tx: &mut Tx, kind: DocKind, year: i32) -> Result<String> {
    if !(2000..=9999).contains(&year) {
        return Err(invalid(format!("Ungültiges Jahr für den Nummernkreis: {year}")));
    }
    let art = kind.art();
    let select = format!(
        "SELECT ID, Praefix, Letzte_Nr FROM elager_nummernkreis WHERE Art = ? AND Jahr = ?{}",
        tx.for_update()
    );
    let key = [Value::Text(art.into()), Value::Int(year.into())];
    let mut row = tx.query_one(&select, &key).await?;
    if row.is_none() && tx.backend == Backend::MySql {
        // serialise the creation (see above), then look again: READ COMMITTED
        // sees a row another transaction committed meanwhile
        tx.query("SELECT name FROM elager_meta WHERE name = 'ddl_version' FOR UPDATE", &[]).await?;
        row = tx.query_one(&select, &key).await?;
    }
    if row.is_none() {
        let prefix = tx
            .query_one(
                "SELECT Praefix FROM elager_nummernkreis WHERE Art = ? AND Jahr < ? ORDER BY Jahr DESC LIMIT 1",
                &key,
            )
            .await?
            .and_then(|r| r.text("praefix"))
            .unwrap_or_else(|| kind.default_prefix().to_string());
        // PostgreSQL: a concurrent first allocation of the year may insert the
        // same row, the statement then waits for it and does nothing. MySQL:
        // only another program could get here first (ElagER holds the
        // `elager_meta` lock); the duplicate then becomes a no-op as well.
        let tail = match tx.backend {
            Backend::MySql => " ON DUPLICATE KEY UPDATE Letzte_Nr = Letzte_Nr",
            _ => " ON CONFLICT (Art, Jahr) DO NOTHING",
        };
        tx.execute(
            &format!("INSERT INTO elager_nummernkreis (Art, Jahr, Praefix, Letzte_Nr) VALUES (?, ?, ?, 0){tail}"),
            &[key[0].clone(), key[1].clone(), Value::Text(prefix)],
        )
        .await?;
        row = tx.query_one(&select, &key).await?;
    }
    let row = row.ok_or_else(|| anyhow!("Nummernkreis {art} {year} nicht anlegbar"))?;
    let id = row.int("id").ok_or_else(|| anyhow!("Nummernkreis ohne ID"))?;
    let nr = row.int("letzte_nr").unwrap_or(0) + 1;
    let prefix = row.text("praefix").unwrap_or_default();
    tx.execute("UPDATE elager_nummernkreis SET Letzte_Nr = ? WHERE ID = ?", &[Value::Int(nr), Value::Int(id)]).await?;
    Ok(format_number_width(prefix.trim(), year, nr, kind.digits()))
}

/// VAT level (`elager_ust_satz.Stufe`) of the standard rate.
pub const LEVEL_NORMAL: &str = "normal";
/// VAT level of the reduced rate.
pub const LEVEL_REDUCED: &str = "ermaessigt";

/// A row of `elager_ust_satz`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VatRate {
    pub id: i64,
    /// in percent
    pub rate: Decimal,
}

/// The VAT rate of `category` (UNCL 5305, e.g. `S`) and `level` valid on
/// `date` – the date of supply (delivery date, `Leistung_Von`), not today.
/// None if no row covers the date. Periods never overlap (trigger), so at most
/// one row matches.
pub async fn vat_rate(tx: &mut Tx, category: &str, level: &str, date: NaiveDate) -> Result<Option<VatRate>> {
    // as text: the generic row decoder turns DECIMAL into f64
    let cast = match tx.backend {
        Backend::MySql => "CAST(Satz AS CHAR)",
        _ => "CAST(Satz AS TEXT)",
    };
    let rows = tx
        .query(
            &format!(
                "SELECT ID, {cast} AS satz FROM elager_ust_satz WHERE Kategorie = ? AND Stufe = ? \
                 AND Gueltig_Ab <= ? AND (Gueltig_Bis IS NULL OR Gueltig_Bis >= ?)"
            ),
            &[Value::Text(category.into()), Value::Text(level.into()), Value::Date(date), Value::Date(date)],
        )
        .await?;
    if rows.len() > 1 {
        return Err(anyhow!("Mehrere USt-Sätze {category}/{level} gelten am {date} – Tabelle elager_ust_satz prüfen"));
    }
    let Some(r) = rows.into_iter().next() else { return Ok(None) };
    let id = r.int("id").ok_or_else(|| anyhow!("USt-Satz ohne ID"))?;
    let text = r.get("satz").and_then(Value::to_text).ok_or_else(|| anyhow!("USt-Satz {id} ohne Satz"))?;
    let rate = Decimal::from_str(text.trim())
        .map_err(|e| anyhow!("USt-Satz {id}: „{text}“ ist keine Zahl ({e})"))?
        .round_dp(2)
        .normalize();
    Ok(Some(VatRate { id, rate }))
}

#[cfg(test)]
#[path = "sales_tests.rs"]
mod tests;
