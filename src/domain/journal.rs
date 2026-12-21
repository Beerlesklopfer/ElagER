// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Booking journal (phase J1 of `docs/BUCHHALTUNG.md`): double-entry
//! bookings for the sales documents, open items, payments. Tables and lock
//! triggers: `db::ddl_journal`.
//!
//! * Every booking is one row of `elager_buchung` (debit `Soll_Konto`, credit
//!   `Haben_Konto`, amount > 0) with a gap-free number `BU<Jahr>-<NNNNNN>`
//!   from `elager_nummernkreis`, allocated in the transaction of the booking.
//!   Rows are never changed or deleted (trigger); a correction is a reversal
//!   (`Storno_Von_ID`).
//! * The accounts come from the account mapping (`elager_konto_zuordnung`) of
//!   the chart the company version valid on the document date uses. A missing
//!   account refuses the action instead of booking wrongly.
//! * Automatic bookings, in the transaction of the action:
//!   - issuing an invoice: receivables (debtor) to revenue – small business:
//!     one row `erloese_kleinunternehmer`; regular taxation: net per VAT
//!     group (`erloese_<Satz>`, `erloese_igl` …) plus VAT per rate
//!     (`umsatzsteuer_<Satz>`);
//!   - payment: bank or cash to receivables (partial and over-payments allowed),
//!     optional cash discount (`skonto_kleinunternehmer`) and bank fees
//!     (`nebenkosten_geldverkehr` to bank);
//!   - cancellation: every issue booking of the invoice reversed (accounts
//!     swapped, `Storno_Von_ID`), with the number and date of the cancellation
//!     invoice. Payments stay: a paid, cancelled invoice leaves a credit of the
//!     customer (negative balance) until it is refunded.
//! * Payments and their cash discount and fees use the chart of the invoice's
//!   issue bookings. A wrong payment is reversed as a whole ([`cancel_payment`]:
//!   `Zahlungsstorno`, every booking of that payment mirrored).
//! * Refund of a customer's credit ([`refund`], open point 10): receivables
//!   to bank, cash or PayPal (`Belegart` `Zahlung` in the opposite direction:
//!   the receivables account is debited), at most the credit; reversed like a
//!   payment ([`cancel_payment`]).
//! * Open items: the balance of an invoice is the sum of its bookings on its
//!   receivables account (debit +, credit −); the account is the one its issue
//!   bookings used. Balance ≤ 0 after a payment ⇒ status `bezahlt`.
//! * [`backfill`]: books what invoices issued, paid or cancelled before J1
//!   lack; idempotent (an invoice with issue bookings gets none again, a
//!   reversed booking is never reversed twice – unique `Storno_Von_ID`).

use super::einvoice::{self, Totals};
use super::invoice::{self, dcol, dec, date, dval, insert, opt_int, opt_text, text, CANCELLED, ISSUED, PAID};
use super::sales::{self, DocKind};
use super::sales_company;
use super::{conflict, invalid, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Row, RowExt, Schema, Tx, Value};
use anyhow::{anyhow, Result};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub const TABLE: &str = "elager_buchung";

/// `Belegart` of the bookings ElagER writes in J1.
pub const KIND_INVOICE: &str = "Rechnung";
pub const KIND_CANCEL: &str = "Storno";
pub const KIND_PAYMENT: &str = "Zahlung";
pub const KIND_PAYMENT_CANCEL: &str = "Zahlungsstorno";
/// a manual booking (J3): its own receipt with a text
pub const KIND_OWN: &str = "Eigenbeleg";
/// the release of a supplier's credit note (incoming document, `Belegtyp` 381):
/// payables to expense
pub const KIND_CREDIT: &str = "Gutschrift";

/// Booking cases of the account mapping used by J1.
pub const RECEIVABLES: &str = "forderungen";
pub const BANK: &str = "bank";
pub const CASH: &str = "kasse";
/// PayPal: the third payment account (J2, Nutzer 18.12.2026)
pub const PAYPAL: &str = "paypal";
pub const REVENUE_SMALL: &str = "erloese_kleinunternehmer";
pub const DISCOUNT_SMALL: &str = "skonto_kleinunternehmer";
pub const BANK_FEES: &str = "nebenkosten_geldverkehr";

/// Longest booking text (DATEV).
pub(crate) const TEXT_MAX: usize = 60;

const NEEDS_V32: &str = "Das Buchungsjournal fehlt (ElagER-Erweiterung v32): ElagER einmal mit beschreibbarer Datenbank starten";

/// The journal exists (DDL v32).
pub fn available(schema: &Schema) -> bool {
    schema.has_table(TABLE)
}

fn require(tx: &Tx) -> Result<()> {
    match available(&tx.schema) {
        true => Ok(()),
        false => Err(conflict(NEEDS_V32)),
    }
}

// ---------------------------------------------------------------------------
// Bookings
// ---------------------------------------------------------------------------

/// A row of the journal.
#[derive(Debug, Clone, Serialize)]
pub struct Booking {
    pub id: i64,
    pub buchungsnr: String,
    pub belegdatum: Option<NaiveDate>,
    pub erfasst_am: Option<String>,
    pub erfasst_von: Option<String>,
    pub soll_konto: String,
    pub haben_konto: String,
    pub kontenrahmen: String,
    pub betrag: Decimal,
    pub waehrung: String,
    pub buchungsfall: String,
    pub belegart: String,
    pub belegnr: Option<String>,
    pub rechnung_id: Option<i64>,
    /// the incoming document (J2, `domain::incoming`)
    pub eingangsbeleg_id: Option<i64>,
    pub adr_id: Option<i64>,
    pub bankkonto_id: Option<i64>,
    pub gegen_bankkonto_id: Option<i64>,
    pub storno_von_id: Option<i64>,
    pub text: Option<String>,
    pub periode: String,
    /// project of a manual booking (J3, v38)
    pub projekt_id: Option<i64>,
    /// stock movement of a WE/RE booking (goods received not invoiced, v43)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bewegung_id: Option<i64>,
}

/// The column `Bewegung_ID` exists (v43).
pub(crate) fn has_movement(schema: &Schema) -> bool {
    schema.has_col(TABLE, "Bewegung_ID")
}

/// The column `Eingangsbeleg_ID` exists (v35; a read-only server may run on an older journal).
pub(crate) fn has_incoming(schema: &Schema) -> bool {
    schema.has_col(TABLE, "Eingangsbeleg_ID")
}

pub(crate) fn select_sql(tx_backend: crate::db::Backend, incoming: bool) -> String {
    select_sql_with(tx_backend, incoming, false, false)
}

/// The column `Projekt_ID` exists (v38).
pub(crate) fn has_project(schema: &Schema) -> bool {
    schema.has_col(TABLE, "Projekt_ID")
}

/// The SELECT of the journal for `schema` (every column it has).
pub(crate) fn select_for(backend: crate::db::Backend, schema: &Schema) -> String {
    select_sql_with(backend, has_incoming(schema), has_project(schema), has_movement(schema))
}

fn select_sql_with(tx_backend: crate::db::Backend, incoming: bool, project: bool, movement: bool) -> String {
    format!(
        "SELECT ID, Buchungsnr, Belegdatum, Erfasst_Am, Erfasst_Von, Soll_Konto, Haben_Konto, Kontenrahmen, {}, Waehrung, Buchungsfall, \
         Belegart, Belegnr, Rechnung_ID, {} AS Eingangsbeleg_ID, Adr_ID, Bankkonto_ID, Gegen_Bankkonto_ID, Storno_Von_ID, Text, Periode, {} AS Projekt_ID, \
         {} AS Bewegung_ID FROM {TABLE}",
        dcol(tx_backend, "Betrag"),
        if incoming { "Eingangsbeleg_ID" } else { "NULL" },
        if project { "Projekt_ID" } else { "NULL" },
        if movement { "Bewegung_ID" } else { "NULL" }
    )
}

pub(crate) fn booking_of(r: &Row) -> Result<Booking> {
    let opt = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Ok(Booking {
        id: r.int("id").unwrap_or_default(),
        buchungsnr: text(r, "buchungsnr"),
        belegdatum: date(r, "belegdatum"),
        erfasst_am: opt("erfasst_am"),
        erfasst_von: opt("erfasst_von"),
        soll_konto: text(r, "soll_konto"),
        haben_konto: text(r, "haben_konto"),
        kontenrahmen: text(r, "kontenrahmen"),
        betrag: decimal::fixed(dec(r, "betrag")?.unwrap_or_default(), Scale::Money),
        waehrung: text(r, "waehrung"),
        buchungsfall: text(r, "buchungsfall"),
        belegart: text(r, "belegart"),
        belegnr: opt("belegnr"),
        rechnung_id: r.int("rechnung_id"),
        eingangsbeleg_id: r.int("eingangsbeleg_id"),
        adr_id: r.int("adr_id"),
        bankkonto_id: r.int("bankkonto_id"),
        gegen_bankkonto_id: r.int("gegen_bankkonto_id"),
        storno_von_id: r.int("storno_von_id"),
        text: opt("text"),
        periode: text(r, "periode"),
        projekt_id: r.int("projekt_id"),
        bewegung_id: r.int("bewegung_id"),
    })
}

/// A booking to write.
#[derive(Debug, Clone)]
pub(crate) struct Post {
    pub(crate) belegdatum: NaiveDate,
    pub(crate) soll: String,
    pub(crate) haben: String,
    pub(crate) kontenrahmen: String,
    pub(crate) betrag: Decimal,
    pub(crate) buchungsfall: String,
    pub(crate) belegart: &'static str,
    pub(crate) belegnr: String,
    pub(crate) rechnung_id: Option<i64>,
    pub(crate) adr_id: Option<i64>,
    pub(crate) bankkonto_id: Option<i64>,
    pub(crate) gegen_bankkonto_id: Option<i64>,
    pub(crate) storno_von_id: Option<i64>,
    pub(crate) text: String,
    /// the incoming document (J2); None for the bookings of invoices
    pub(crate) eingangsbeleg_id: Option<i64>,
    /// project of a manual booking (J3, v38)
    pub(crate) projekt_id: Option<i64>,
    /// stock movement of a WE/RE booking (v43)
    pub(crate) bewegung_id: Option<i64>,
}

/// `JJJJ-MM` of a date.
pub fn period(d: NaiveDate) -> String {
    d.format("%Y-%m").to_string()
}

/// Cuts a booking text to [`TEXT_MAX`] characters.
fn booking_text(s: &str) -> String {
    s.trim().chars().take(TEXT_MAX).collect::<String>().trim_end().to_string()
}

/// The last locked period (`JJJJ-MM`), if any.
pub(crate) async fn last_locked_tx(tx: &mut Tx) -> Result<Option<String>> {
    if !tx.schema.has_table("elager_periode") {
        return Ok(None);
    }
    Ok(tx.query_one("SELECT MAX(Periode) AS p FROM elager_periode", &[]).await?.and_then(|r| r.text("p")).filter(|p| !p.is_empty()))
}

/// Refuses a booking dated in a locked period (or before the last one: periods
/// are locked gap-free forwards) with a message naming the period. The
/// trigger refuses it as well; this gives the reason in plain words.
pub(crate) async fn check_open_period(tx: &mut Tx, d: NaiveDate) -> Result<()> {
    if let Some(last) = last_locked_tx(tx).await? {
        if period(d) <= last {
            return Err(conflict(format!(
                "Belegdatum {} liegt in einer festgeschriebenen Periode (festgeschrieben bis {last}): keine Buchung mehr möglich (GoBD) – ein Datum nach {last} wählen",
                einvoice::de_date(d)
            )));
        }
    }
    Ok(())
}

/// The first day of the first open month when `d` lies in a locked period
/// (or before the last one), else None. Locks cover ended months only, so
/// that day is never after today; capped at today all the same.
pub(crate) async fn shifted_date(tx: &mut Tx, d: NaiveDate) -> Result<Option<NaiveDate>> {
    let Some(last) = last_locked_tx(tx).await? else { return Ok(None) };
    if period(d) > last {
        return Ok(None);
    }
    let first = NaiveDate::parse_from_str(&format!("{last}-01"), "%Y-%m-%d").map_err(|_| anyhow!("Periode {last} ungültig"))? + chrono::Months::new(1);
    Ok(Some(first.min(super::today())))
}

/// The note on a document booked late (B1 of the review of #191).
pub(crate) fn late_note(d: NaiveDate) -> String {
    format!("Beleg vom {}", einvoice::de_date(d))
}

/// The real date of a booking moved out of a locked period: the date of
/// "(Beleg vom …)" at the end of its text ([`post`]), if it is before `booked`.
pub(crate) fn late_date(text: &str, booked: NaiveDate) -> Option<NaiveDate> {
    let t = text.trim_end().strip_suffix(')')?;
    let (_, d) = t.rsplit_once("(Beleg vom ")?;
    NaiveDate::parse_from_str(d.trim(), "%d.%m.%Y").ok().filter(|d| *d < booked)
}

/// Takes a shared lock on the company rows: `periods::lock` takes them
/// exclusively, so a booking and a period lock never overlap (PostgreSQL,
/// MariaDB; SQLite serialises writers anyway).
async fn share_period_lock(tx: &mut Tx) -> Result<()> {
    let suffix = match tx.backend {
        crate::db::Backend::Postgres => " FOR SHARE",
        crate::db::Backend::MySql => " LOCK IN SHARE MODE",
        crate::db::Backend::Sqlite => return Ok(()),
    };
    if tx.schema.has_table("elager_firma") {
        tx.query(&format!("SELECT ID FROM elager_firma{suffix}"), &[]).await?;
    }
    Ok(())
}

/// Writes one booking with the next number of its year (in the caller's
/// transaction). Returns the number. A booking whose date lies in a locked
/// period is booked on the first day of the first open month with "Beleg vom
/// …" in its text (automatic bookings: late documents, payments, reversals);
/// a manual booking (own receipt) is refused – there the user picks the date.
pub(crate) async fn post(tx: &mut Tx, actor: &Actor, p: &Post) -> Result<String> {
    share_period_lock(tx).await?;
    let shifted = shifted_date(tx, p.belegdatum).await?;
    if shifted.is_some() && p.belegart == KIND_OWN {
        check_open_period(tx, p.belegdatum).await?;
    }
    let late = shifted.map(|_| p.belegdatum);
    let p = &Post {
        belegdatum: shifted.unwrap_or(p.belegdatum),
        text: match late {
            Some(d) => {
                let note = late_note(d);
                let room = TEXT_MAX.saturating_sub(note.chars().count() + 3);
                // the note is ASCII: `room` characters are `room` bytes on a SQL_ASCII database
                let base = tx.schema.fit(&booking_text(&p.text), room);
                format!("{} ({note})", base.trim_end())
            }
            None => p.text.clone(),
        },
        ..p.clone()
    };
    post_at(tx, actor, p).await
}

async fn post_at(tx: &mut Tx, actor: &Actor, p: &Post) -> Result<String> {
    let betrag = decimal::round(p.betrag, Scale::Money);
    if betrag <= Decimal::ZERO {
        return Err(invalid("Der Betrag einer Buchung muss größer als 0 sein"));
    }
    if p.soll == p.haben {
        return Err(invalid(format!("Soll- und Habenkonto sind gleich ({}) – Kontenzuordnung prüfen", p.soll)));
    }
    let nr = sales::next_number(tx, DocKind::Booking, p.belegdatum.year()).await?;
    // the column of v35 only when it is used (bookings of invoices work on any journal)
    let (eb_col, eb_val) = match p.eingangsbeleg_id {
        Some(_) => (", Eingangsbeleg_ID", ", ?"),
        None => ("", ""),
    };
    let (pr_col, pr_val) = match p.projekt_id {
        Some(_) => (", Projekt_ID", ", ?"),
        None => ("", ""),
    };
    let (bw_col, bw_val) = match p.bewegung_id {
        Some(_) => (", Bewegung_ID", ", ?"),
        None => ("", ""),
    };
    // a manual booking (own receipt) is its own document: its number is the booking number
    let belegnr = if p.belegnr.trim().is_empty() && p.belegart == KIND_OWN { nr.clone() } else { p.belegnr.clone() };
    let mut params = vec![
            Value::Text(nr.clone()),
            Value::Date(p.belegdatum),
            Value::DateTime(crate::db::value::now()),
            opt_text(&actor.user),
            Value::Text(p.soll.clone()),
            Value::Text(p.haben.clone()),
            Value::Text(p.kontenrahmen.clone()),
            dval(betrag),
            Value::Text(p.buchungsfall.clone()),
            Value::Text(p.belegart.to_string()),
            opt_text(&belegnr),
            opt_int(p.rechnung_id),
            opt_int(p.adr_id),
            opt_int(p.bankkonto_id),
            opt_int(p.gegen_bankkonto_id),
            opt_int(p.storno_von_id),
            // at most 60 characters – on a PostgreSQL database in SQL_ASCII 60 bytes
            opt_text(&tx.schema.fit(&booking_text(&p.text), TEXT_MAX)),
            Value::Text(period(p.belegdatum)),
        ];
    if let Some(eb) = p.eingangsbeleg_id {
        params.push(Value::Int(eb));
    }
    if let Some(pr) = p.projekt_id {
        params.push(Value::Int(pr));
    }
    if let Some(bw) = p.bewegung_id {
        params.push(Value::Int(bw));
    }
    insert(
        tx,
        &format!(
            "INSERT INTO {TABLE} (Buchungsnr, Belegdatum, Erfasst_Am, Erfasst_Von, Soll_Konto, Haben_Konto, Kontenrahmen, Betrag, Waehrung, \
             Buchungsfall, Belegart, Belegnr, Rechnung_ID, Adr_ID, Bankkonto_ID, Gegen_Bankkonto_ID, Storno_Von_ID, Text, Periode{eb_col}{pr_col}{bw_col}) \
             VALUES (?, ?, ?, ?, ?, ?, ?, {}, 'EUR', ?, ?, ?, ?, ?, ?, ?, ?, ?, ?{eb_val}{pr_val}{bw_val})",
            decimal::param(Scale::Money)
        ),
        params,
    )
    .await?;
    Ok(nr)
}

/// Bookings of invoice `id` (its issue, payments, reversals), in order.
async fn invoice_rows(tx: &mut Tx, id: i64) -> Result<Vec<Booking>> {
    let sql = format!("{} WHERE Rechnung_ID = ? ORDER BY ID", select_sql(tx.backend, has_incoming(&tx.schema)));
    tx.query(&sql, &[Value::Int(id)]).await?.iter().map(booking_of).collect()
}

/// What is open on invoice `id` (negative: credit of the customer); None
/// when it has no issue bookings yet (issued before J1: synced on payment).
pub(crate) async fn invoice_open_tx(tx: &mut Tx, id: i64) -> Result<Option<Decimal>> {
    let rows = invoice_rows(tx, id).await?;
    Ok(receivable_of(&rows).map(|f| balance(&rows, &f)))
}

fn is_issue(b: &Booking) -> bool {
    b.belegart == KIND_INVOICE && b.storno_von_id.is_none()
}

/// The receivables account of an invoice: the account all its issue bookings
/// share (the debit of a single one).
pub(crate) fn receivable_of(rows: &[Booking]) -> Option<String> {
    let issue: Vec<&Booking> = rows.iter().filter(|b| is_issue(b)).collect();
    let first = issue.first()?;
    if issue.len() == 1 {
        return Some(first.soll_konto.clone());
    }
    [&first.soll_konto, &first.haben_konto]
        .into_iter()
        .find(|k| issue.iter().all(|b| &&b.soll_konto == k || &&b.haben_konto == k))
        .cloned()
}

/// Balance of an invoice on its receivables account `f`: debit +, credit −.
pub(crate) fn balance(rows: &[Booking], f: &str) -> Decimal {
    rows.iter()
        .map(|b| match (b.soll_konto == f, b.haben_konto == f) {
            (true, false) => b.betrag,
            (false, true) => -b.betrag,
            _ => Decimal::ZERO,
        })
        .sum()
}

/// Money received for an invoice: payments credited to its receivables
/// account, less the reversed ones and the refunds (receivables debited).
fn paid(rows: &[Booking], f: &str) -> Decimal {
    rows.iter()
        .filter(|b| (b.belegart == KIND_PAYMENT || b.belegart == KIND_PAYMENT_CANCEL) && b.buchungsfall != DISCOUNT_SMALL)
        .map(|b| match (b.haben_konto == f, b.soll_konto == f) {
            (true, false) => b.betrag,
            (false, true) => -b.betrag,
            _ => Decimal::ZERO,
        })
        .sum()
}

/// A refund of a customer's credit: a payment head that debits the receivables account `f`.
pub(crate) fn is_refund(b: &Booking, f: &str) -> bool {
    is_payment_head(b) && b.soll_konto == f
}

/// The chart of an invoice's issue bookings (its payments use the same).
fn chart_of(rows: &[Booking]) -> Option<String> {
    rows.iter().find(|b| is_issue(b)).map(|b| b.kontenrahmen.clone())
}

/// A payment's head booking (bank, cash or PayPal to receivables) …
fn is_payment_head(b: &Booking) -> bool {
    b.belegart == KIND_PAYMENT && (b.buchungsfall == BANK || b.buchungsfall == CASH || b.buchungsfall == PAYPAL)
}

/// The own payment account of a payment: `bank` (default), `kasse` or `paypal`.
pub(crate) fn payment_account(konto: Option<&str>) -> Result<&'static str> {
    match konto.map(str::trim).filter(|k| !k.is_empty()).map(str::to_lowercase).as_deref() {
        None | Some(BANK) => Ok(BANK),
        Some(CASH) => Ok(CASH),
        Some(PAYPAL) => Ok(PAYPAL),
        Some(k) => Err(invalid(format!("Zahlungskonto „{k}“ unbekannt: bank, kasse oder paypal"))),
    }
}

/// … and the bookings of that one payment: the head and the cash discount
/// and fee rows written right after it in the same transaction (the invoice
/// row was locked, so no other booking of the invoice lies in between).
fn payment_group(rows: &[Booking], head: i64) -> Option<Vec<Booking>> {
    let i = rows.iter().position(|b| b.id == head)?;
    if !is_payment_head(&rows[i]) {
        return None;
    }
    let mut out = vec![rows[i].clone()];
    out.extend(
        rows[i + 1..]
            .iter()
            .take_while(|b| b.belegart == KIND_PAYMENT && (b.buchungsfall == DISCOUNT_SMALL || b.buchungsfall == BANK_FEES))
            .cloned(),
    );
    Some(out)
}

// ---------------------------------------------------------------------------
// Account mapping
// ---------------------------------------------------------------------------

/// The account mapping of the chart valid on a date.
pub(crate) struct Accounts {
    pub(crate) chart: String,
    map: HashMap<String, String>,
}

impl Accounts {
    /// The chart of the company version valid on `on` and its accounts.
    pub(crate) async fn on(tx: &mut Tx, on: NaiveDate) -> Result<Accounts> {
        let c = sales_company::valid_on_tx(tx, on, false).await?.ok_or_else(|| sales_company::none_on(on))?;
        let chart = c.kontenrahmen.map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).unwrap_or_else(|| sales_company::DEFAULT_CHART.into());
        Accounts::of_chart(tx, &chart).await
    }

    /// The accounts of chart `chart` (the one an invoice was booked in).
    pub(crate) async fn of_chart(tx: &mut Tx, chart: &str) -> Result<Accounts> {
        let chart = chart.to_string();
        let map = tx
            .query(&format!("SELECT Buchungsfall, Konto FROM {} WHERE Kontenrahmen = ?", sales_company::ACCOUNTS), &[Value::Text(chart.clone())])
            .await?
            .iter()
            .filter_map(|r| Some((text(r, "buchungsfall"), r.text("konto").map(|k| k.trim().to_string()).filter(|k| !k.is_empty())?)))
            .collect();
        Ok(Accounts { chart, map })
    }

    /// The ledger account of payment account `own` (bank, kasse, paypal): for
    /// the bank the own bank account's account (case `bank_<id>`, J4) when it
    /// is mapped, else the one of `bank`.
    pub(crate) fn payment(&self, own: &str, bankkonto: Option<i64>) -> Result<String> {
        if own == BANK {
            if let Some(k) = bankkonto.and_then(|id| self.map.get(&bank_case(id))) {
                return Ok(k.clone());
            }
        }
        self.get(own)
    }

    /// The account of `case`; Err with a German message naming what to fix.
    pub(crate) fn get(&self, case: &str) -> Result<String> {
        self.map.get(case).cloned().ok_or_else(|| {
            invalid(format!(
                "Kontenzuordnung unvollständig: Buchungsfall „{case}“ hat im Kontenrahmen {} kein Konto. Unter Einstellungen → Betrieb → Kontenzuordnung ergänzen – ohne vollständige Zuordnung bucht ElagER nicht",
                self.chart
            ))
        })
    }
}

/// The booking case of the ledger account of own bank account `id` (J4):
/// unmapped, the account of `bank` is used.
pub fn bank_case(id: i64) -> String {
    format!("bank_{id}")
}

/// Key part of a VAT rate in a booking case: `19`, `7`, `5_5`.
fn rate_key(r: Decimal) -> String {
    r.normalize().to_string().replace('.', "_")
}

/// One line of an invoice booking: counter account case and amount (signed:
/// positive = receivables debit).
#[derive(Debug, Clone)]
struct Entry {
    case: String,
    account: String,
    amount: Decimal,
}

/// The bookings of an invoice with totals `t`: revenue per VAT group, VAT per
/// rate, each against the receivables. `land`: country of the customer
/// (reverse charge inland or EU).
/// `asset_net`: the part of the revenue that sells fixed assets (lines with
/// an asset, v51): booked on `anlage_erloes` instead (small business only).
fn invoice_entries(acc: &Accounts, t: &Totals, small: bool, land: &str, asset_net: Decimal) -> Result<(String, Vec<Entry>)> {
    let f = acc.get(RECEIVABLES)?;
    let mut out: Vec<Entry> = Vec::new();
    let mut add = |case: String, amount: Decimal| -> Result<()> {
        if amount.is_zero() {
            return Ok(());
        }
        match out.iter_mut().find(|e| e.case == case) {
            Some(e) => e.amount += amount,
            None => out.push(Entry { account: acc.get(&case)?, case, amount }),
        }
        Ok(())
    };
    for g in &t.gruppen {
        let revenue = if small {
            REVENUE_SMALL.to_string()
        } else {
            match g.kategorie.as_str() {
                "S" => format!("erloese_{}", rate_key(g.satz)),
                "K" => "erloese_igl".into(),
                "G" => "erloese_ausfuhr".into(),
                "AE" if land.trim().is_empty() || land.eq_ignore_ascii_case("DE") => "erloese_rc_inland".into(),
                "AE" => "erloese_rc_eu".into(),
                k => return Err(invalid(format!("Für die USt-Kategorie {k} gibt es noch keine automatische Buchung – Rechnung so nicht buchbar"))),
            }
        };
        add(revenue, g.basis)?;
        if !small && !g.steuer.is_zero() {
            add(format!("umsatzsteuer_{}", rate_key(g.satz)), g.steuer)?;
        }
    }
    if !asset_net.is_zero() {
        if !small {
            return Err(invalid(super::disposal::REGULAR_REFUSED));
        }
        let e = out.iter_mut().find(|e| e.case == REVENUE_SMALL).filter(|e| e.amount >= asset_net).ok_or_else(|| anyhow!("Anlagenverkauf ({asset_net}) größer als die Erlöse der Rechnung"))?;
        e.amount -= asset_net;
        out.push(Entry { case: super::disposal::CASE_PROCEEDS.into(), account: acc.get(super::disposal::CASE_PROCEEDS)?, amount: asset_net });
    }
    out.retain(|e| !e.amount.is_zero());
    let sum: Decimal = out.iter().map(|e| e.amount).sum();
    if sum != t.brutto {
        return Err(anyhow!("Buchungen ({sum}) ergeben nicht den Rechnungsbetrag ({})", t.brutto));
    }
    Ok((f, out))
}

/// Checks before issuing (no number taken yet): the journal exists and the
/// mapping holds every account the invoice needs on `on`. Without the journal
/// table (older database) nothing is checked.
pub(crate) async fn check_invoice(tx: &mut Tx, on: NaiveDate, t: &Totals, small: bool, land: &str) -> Result<()> {
    if !available(&tx.schema) {
        return Ok(());
    }
    let acc = Accounts::on(tx, on).await?;
    invoice_entries(&acc, t, small, land, Decimal::ZERO).map(|_| ())
}

// ---------------------------------------------------------------------------
// Per invoice: issue, legacy payment, cancellation (also the backfill)
// ---------------------------------------------------------------------------

/// The header columns the journal needs.
async fn invoice_head(tx: &mut Tx, id: i64) -> Result<Row> {
    let b = tx.backend;
    tx.query_one(
        &format!(
            "SELECT ID, Nummer, Art, Status, Datum, Adr_ID, Kunde_Name, Kunde_Land, Kleinunternehmer, Bezahlt_Am, {}, {} FROM elager_rechnung WHERE ID = ?",
            dcol(b, "Summe_Brutto"),
            dcol(b, "Bezahlt_Betrag")
        ),
        &[Value::Int(id)],
    )
    .await?
    .ok_or_else(|| super::not_found(format!("Rechnung {id} nicht gefunden")))
}

/// Books what invoice `id` (an issued `Rechnung`, locked by the caller) lacks
/// in the journal: its issue, a payment recorded before J1 (`Bezahlt_Am`
/// without payment booking, booked to the bank), and – once cancelled – the
/// reversal of its issue bookings with the cancellation invoice's number and
/// date. Idempotent. Returns the new booking numbers.
pub(crate) async fn sync_invoice(tx: &mut Tx, actor: &Actor, id: i64) -> Result<Vec<String>> {
    require(tx)?;
    let h = invoice_head(tx, id).await?;
    let nummer = text(&h, "nummer");
    let status = text(&h, "status");
    if text(&h, "art") != "Rechnung" || status == invoice::DRAFT {
        return Ok(Vec::new());
    }
    let datum = date(&h, "datum").ok_or_else(|| anyhow!("Rechnung {nummer} ohne Datum"))?;
    let adr_id = h.int("adr_id");
    let kunde = text(&h, "kunde_name");
    let small = h.int("kleinunternehmer").unwrap_or(0) != 0;
    let mut done = Vec::new();
    let mut rows = invoice_rows(tx, id).await?;

    // 1. the issue
    if !rows.iter().any(is_issue) {
        let stored = invoice::lines(tx, id).await?;
        let lines: Vec<einvoice::Line> = stored.iter().map(invoice::InvoiceLine::to_line).collect();
        let t = einvoice::totals(&lines, small);
        // lines selling a fixed asset (v51): their amount on anlage_erloes
        let asset_net: Decimal = stored.iter().filter(|l| l.anlage_id.is_some()).map(|l| einvoice::round2(l.menge * l.einzelpreis)).sum();
        if let Some(stored) = dec(&h, "summe_brutto")? {
            if einvoice::round2(stored) != t.brutto {
                return Err(anyhow!("Rechnung {nummer}: Summe der Positionen {} weicht vom Rechnungsbetrag {} ab – nicht gebucht", t.brutto, stored));
            }
        }
        let acc = Accounts::on(tx, datum).await?;
        let (f, entries) = invoice_entries(&acc, &t, small, &text(&h, "kunde_land"), asset_net)?;
        for e in entries {
            let (soll, haben) = if e.amount > Decimal::ZERO { (f.clone(), e.account.clone()) } else { (e.account.clone(), f.clone()) };
            let p = Post {
                belegdatum: datum,
                soll,
                haben,
                kontenrahmen: acc.chart.clone(),
                betrag: e.amount.abs(),
                buchungsfall: e.case,
                belegart: KIND_INVOICE,
                belegnr: nummer.clone(),
                rechnung_id: Some(id),
                adr_id,
                bankkonto_id: None,
                gegen_bankkonto_id: None,
                storno_von_id: None,
                text: format!("Rechnung {nummer} {kunde}"),
                eingangsbeleg_id: None,
                projekt_id: None,
                bewegung_id: None,
            };
            done.push(post(tx, actor, &p).await?);
        }
        rows = invoice_rows(tx, id).await?;
    }
    let f = receivable_of(&rows).ok_or_else(|| anyhow!("Rechnung {nummer}: Forderungskonto nicht bestimmbar"))?;

    // 2. a payment recorded before the journal existed
    let legacy = date(&h, "bezahlt_am").zip(dec(&h, "bezahlt_betrag")?.filter(|b| *b > Decimal::ZERO));
    if let Some((am, betrag)) = legacy {
        if !rows.iter().any(|b| b.belegart == KIND_PAYMENT) {
            let chart = chart_of(&rows).ok_or_else(|| anyhow!("Rechnung {nummer}: Kontenrahmen nicht bestimmbar"))?;
            let acc = Accounts::of_chart(tx, &chart).await?;
            let p = Post {
                belegdatum: am,
                soll: acc.get(BANK)?,
                haben: f.clone(),
                kontenrahmen: acc.chart.clone(),
                betrag,
                buchungsfall: BANK.into(),
                belegart: KIND_PAYMENT,
                belegnr: nummer.clone(),
                rechnung_id: Some(id),
                adr_id,
                bankkonto_id: None,
                gegen_bankkonto_id: None,
                storno_von_id: None,
                text: format!("Zahlung {nummer} (nachgebucht)"),
                eingangsbeleg_id: None,
                projekt_id: None,
                bewegung_id: None,
            };
            done.push(post(tx, actor, &p).await?);
            rows = invoice_rows(tx, id).await?;
        }
    }

    // 3. the cancellation
    if status == CANCELLED {
        let s = tx
            .query_one(
                "SELECT Nummer, Datum FROM elager_rechnung WHERE Art = 'Storno' AND Bezug_ID = ? AND Status <> 'Entwurf' ORDER BY ID DESC",
                &[Value::Int(id)],
            )
            .await?
            .ok_or_else(|| anyhow!("Rechnung {nummer} ist storniert, aber ohne ausgestellte Stornorechnung – Storno nicht buchbar"))?;
        let snr = text(&s, "nummer");
        let sdatum = date(&s, "datum").ok_or_else(|| anyhow!("Stornorechnung {snr} ohne Datum"))?;
        let reversed: Vec<i64> = rows.iter().filter_map(|b| b.storno_von_id).collect();
        let todo: Vec<Booking> = rows.iter().filter(|b| is_issue(b) && !reversed.contains(&b.id)).cloned().collect();
        for b in todo {
            let p = Post {
                belegdatum: sdatum,
                soll: b.haben_konto.clone(),
                haben: b.soll_konto.clone(),
                kontenrahmen: b.kontenrahmen.clone(),
                betrag: b.betrag,
                buchungsfall: b.buchungsfall.clone(),
                belegart: KIND_CANCEL,
                belegnr: snr.clone(),
                rechnung_id: Some(id),
                adr_id: b.adr_id,
                bankkonto_id: None,
                gegen_bankkonto_id: None,
                storno_von_id: Some(b.id),
                text: format!("Storno {nummer} durch {snr}"),
                eingangsbeleg_id: None,
                projekt_id: None,
                bewegung_id: None,
            };
            done.push(post(tx, actor, &p).await?);
        }
    }
    Ok(done)
}

// ---------------------------------------------------------------------------
// Payments
// ---------------------------------------------------------------------------

/// A payment received for an invoice ("Zahlung erfassen").
#[derive(Debug, Default, Clone, Deserialize)]
pub struct PaymentInput {
    /// default today
    pub am: Option<NaiveDate>,
    /// amount received; default the open balance (less a cash discount)
    pub betrag: Option<Decimal>,
    /// own account: `bank` (default), `kasse` or `paypal`
    pub konto: Option<String>,
    /// own bank account (`elager_bankkonto`, the company's); default the standard account
    pub bankkonto_id: Option<i64>,
    /// the customer's bank account (`elager_bankkonto` of the invoice's address), if known
    pub gegen_bankkonto_id: Option<i64>,
    /// cash discount granted
    pub skonto: Option<Decimal>,
    /// bank fees of this payment
    pub gebuehr: Option<Decimal>,
}

/// Message for a "full payment" request that names an amount, discount or fee.
pub const FULL_ONLY: &str = "„Bezahlt“ bucht nur die volle Zahlung des offenen Betrags (Datum, Bank oder Kasse); Teilbetrag, Skonto oder Bankgebühr über „Zahlung erfassen“ (MCP book_payment)";

impl PaymentInput {
    /// The full open balance on `am` to the bank or the cash box (`konto`).
    pub fn full(am: Option<NaiveDate>, konto: Option<String>) -> PaymentInput {
        PaymentInput { am, konto, ..Default::default() }
    }
}

/// Result of [`record_payment`].
#[derive(Debug, Clone, Serialize)]
pub struct PaymentResult {
    pub rechnung_id: i64,
    pub status: String,
    /// open balance after the payment (negative: credit of the customer)
    pub saldo: Decimal,
    pub buchungen: Vec<String>,
    /// what to check afterwards (a refund left without the payment it paid back)
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnungen: Vec<String>,
}

pub(crate) fn money(d: Decimal) -> String {
    einvoice::de_money(d, "EUR")
}

/// A positive amount (rounded to cents) or None; Err for 0 or less.
pub(crate) fn positive(d: Option<Decimal>, what: &str) -> Result<Option<Decimal>> {
    match d.map(einvoice::round2) {
        None => Ok(None),
        Some(x) if x.is_zero() => Ok(None),
        Some(x) if x < Decimal::ZERO => Err(invalid(format!("{what} {} muss größer als 0 sein", money(x)))),
        Some(x) => Ok(Some(decimal::Scale::Money.check(x, what)?)),
    }
}

/// Records a payment of an issued invoice: bank or cash to receivables,
/// optional cash discount and bank fees, in one transaction; the status
/// follows from the balance (≤ 0 ⇒ `bezahlt`). Partial and over-payments
/// are allowed.
pub async fn record_payment(db: &Db, actor: &Actor, id: i64, p: &PaymentInput) -> Result<PaymentResult> {
    let r = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let r = record_payment_tx(&mut tx, actor, id, p).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await?;
    tracing::info!("Zahlung zu Rechnung {id} gebucht ({}): {}", actor.user, r.buchungen.join(", "));
    Ok(r)
}

/// [`record_payment`] in the caller's transaction (the bank reconciliation
/// links the statement line in the same transaction); not committed.
pub(crate) async fn record_payment_tx(tx: &mut Tx, actor: &Actor, id: i64, p: &PaymentInput) -> Result<PaymentResult> {
    require(tx)?;
    // the invoice row stays locked until commit (no concurrent payment or cancellation)
    tx.query_one(&format!("SELECT ID FROM elager_rechnung WHERE ID = ?{}", invoice::lock_suffix(tx.backend)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| super::not_found(format!("Rechnung {id} nicht gefunden")))?;
    let h = invoice_head(tx, id).await?;
    let status = text(&h, "status");
    let nummer = text(&h, "nummer");
    let shown = if nummer.is_empty() { id.to_string() } else { nummer.clone() };
    if text(&h, "art") != "Rechnung" {
        return Err(invalid(format!("{shown} ist keine Rechnung")));
    }
    if status != ISSUED && status != PAID {
        return Err(conflict(format!("Rechnung {shown} ist {status}: keine Zahlung erfassbar")));
    }
    let today = super::today();
    let am = p.am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Zahlungsdatum {} liegt in der Zukunft", einvoice::de_date(am))));
    }
    if let Some(datum) = date(&h, "datum") {
        if am < datum {
            return Err(invalid(format!("Zahlungsdatum {} liegt vor dem Rechnungsdatum {}", einvoice::de_date(am), einvoice::de_date(datum))));
        }
    }
    let small = h.int("kleinunternehmer").unwrap_or(0) != 0;
    let skonto = positive(p.skonto, "Skonto")?;
    let gebuehr = positive(p.gebuehr, "Bankgebühr")?;
    if skonto.is_some() && !small {
        return Err(invalid("Skonto bei Regelbesteuerung (anteilige Umsatzsteuer) ist noch nicht freigegeben – nur für Kleinunternehmer möglich"));
    }
    let own = payment_account(p.konto.as_deref())?;
    let cash = own == CASH;
    if cash && gebuehr.is_some() {
        return Err(invalid("Bankgebühren gibt es nur bei Zahlung auf ein Bankkonto oder PayPal, nicht bei Barzahlung"));
    }
    if own != BANK && p.bankkonto_id.is_some() {
        return Err(invalid("Bankkonto nur bei Zahlung auf die Bank angeben"));
    }
    let adr_id = h.int("adr_id");
    let bankkonto_id = if own == BANK { own_bank_account(tx, p.bankkonto_id).await? } else { None };
    if let Some(g) = p.gegen_bankkonto_id {
        let owner = tx.scalar(&format!("SELECT Adr_ID FROM {} WHERE ID = ?", sales_company::BANK), &[Value::Int(g)]).await?.as_i64();
        if owner.is_none() || owner != adr_id {
            return Err(invalid(format!("Bankkonto {g} gehört nicht zum Kunden der Rechnung {shown}")));
        }
    }

    // invoices issued before J1 get their bookings first
    let mut done = sync_invoice(tx, actor, id).await?;
    let rows = invoice_rows(tx, id).await?;
    let f = receivable_of(&rows).ok_or_else(|| anyhow!("Rechnung {shown}: Forderungskonto nicht bestimmbar"))?;
    let open = balance(&rows, &f);
    if let Some(s) = skonto {
        // a cash discount settles (part of) what is open, it never creates a credit
        if s > open {
            return Err(invalid(format!("Skonto {} ist größer als der offene Betrag {} der Rechnung {shown}", money(s), money(open))));
        }
        if let Some(b) = p.betrag.map(einvoice::round2).filter(|b| *b > Decimal::ZERO) {
            if b + s > open {
                return Err(invalid(format!(
                    "Zahlbetrag {} und Skonto {} ergeben mehr als den offenen Betrag {} – Skonto darf kein Guthaben erzeugen",
                    money(b),
                    money(s),
                    money(open)
                )));
            }
        }
    }
    let betrag = match positive(p.betrag, "Zahlbetrag")? {
        Some(b) => b,
        None if p.betrag.is_some() => return Err(invalid("Zahlbetrag 0,00 € muss größer als 0 sein")),
        None => {
            let rest = open - skonto.unwrap_or_default();
            if rest <= Decimal::ZERO {
                return Err(conflict(format!("Rechnung {shown} ist ausgeglichen (offen {}): Betrag angeben, um eine weitere Zahlung zu erfassen", money(open))));
            }
            rest
        }
    };
    // the chart of the invoice's issue bookings, not the one valid today
    let chart = chart_of(&rows).ok_or_else(|| anyhow!("Rechnung {shown}: Kontenrahmen nicht bestimmbar"))?;
    let acc = Accounts::of_chart(tx, &chart).await?;
    let kunde = text(&h, "kunde_name");
    let base = Post {
        belegdatum: am,
        soll: acc.payment(own, bankkonto_id)?,
        haben: f.clone(),
        kontenrahmen: acc.chart.clone(),
        betrag,
        buchungsfall: own.into(),
        belegart: KIND_PAYMENT,
        belegnr: nummer.clone(),
        rechnung_id: Some(id),
        adr_id,
        bankkonto_id,
        gegen_bankkonto_id: p.gegen_bankkonto_id,
        storno_von_id: None,
        text: format!("Zahlung {nummer} {kunde}"),
        eingangsbeleg_id: None,
        projekt_id: None,
        bewegung_id: None,
    };
    // all accounts are resolved before the first row is written
    let discount = skonto.map(|s| acc.get(DISCOUNT_SMALL).map(|k| (s, k))).transpose()?;
    let fees = gebuehr.map(|g| acc.get(BANK_FEES).map(|k| (g, k))).transpose()?;
    done.push(post(tx, actor, &base).await?);
    if let Some((s, k)) = discount {
        let d = Post { soll: k, betrag: s, buchungsfall: DISCOUNT_SMALL.into(), bankkonto_id: None, gegen_bankkonto_id: None, text: format!("Skonto {nummer} {kunde}"), ..base.clone() };
        done.push(post(tx, actor, &d).await?);
    }
    if let Some((g, k)) = fees {
        let d = Post {
            soll: k,
            haben: base.soll.clone(),
            betrag: g,
            buchungsfall: BANK_FEES.into(),
            adr_id: None,
            gegen_bankkonto_id: None,
            text: format!("Bankgebühr Zahlung {nummer}"),
            ..base.clone()
        };
        done.push(post(tx, actor, &d).await?);
    }

    let (new_status, saldo) = settle(tx, id, &status, &f, am).await?;
    tracing::debug!("Zahlung {} zu {shown} vorbereitet ({})", money(betrag), actor.user);
    Ok(PaymentResult { rechnung_id: id, status: new_status, saldo: decimal::fixed(saldo, Scale::Money), buchungen: done, warnungen: Vec::new() })
}

/// Sets status and payment columns of invoice `id` from its balance on `f`
/// after a payment or a payment reversal dated `am`: balance ≤ 0 ⇒ `bezahlt`,
/// otherwise an issued (or paid, now open again) invoice is `ausgestellt`. A
/// cancelled invoice keeps its columns (the trigger freezes them).
async fn settle(tx: &mut Tx, id: i64, status: &str, f: &str, am: NaiveDate) -> Result<(String, Decimal)> {
    let rows = invoice_rows(tx, id).await?;
    let saldo = balance(&rows, f);
    let received = paid(&rows, f);
    if status != ISSUED && status != PAID {
        return Ok((status.to_string(), saldo));
    }
    let received_val = if received > Decimal::ZERO { dval(received) } else { Value::Null };
    let money_param = decimal::param(Scale::Money);
    let new_status = if saldo <= Decimal::ZERO {
        if status == ISSUED {
            tx.execute_owned(
                &format!("UPDATE elager_rechnung SET Status = 'bezahlt', Bezahlt_Am = ?, Bezahlt_Betrag = {money_param} WHERE ID = ?"),
                vec![Value::Date(am), received_val, Value::Int(id)],
            )
            .await?;
        } else {
            tx.execute_owned(&format!("UPDATE elager_rechnung SET Bezahlt_Betrag = {money_param} WHERE ID = ?"), vec![received_val, Value::Int(id)]).await?;
        }
        PAID
    } else {
        // open (again): no payment date, the money received so far
        tx.execute_owned(
            &format!("UPDATE elager_rechnung SET Status = 'ausgestellt', Bezahlt_Am = NULL, Bezahlt_Betrag = {money_param} WHERE ID = ?"),
            vec![received_val, Value::Int(id)],
        )
        .await?;
        ISSUED
    };
    Ok((new_status.to_string(), saldo))
}

/// Reverses one payment as a whole (`Zahlungsstorno`): its head booking (bank
/// or cash to receivables) and the cash discount and fee booked with it, each
/// mirrored with `Storno_Von_ID`, dated `am` (default today; not before the
/// payment, not in the future). The status follows the balance again. A
/// reversed payment cannot be reversed twice.
pub async fn cancel_payment(db: &Db, actor: &Actor, booking_id: i64, am: Option<NaiveDate>) -> Result<PaymentResult> {
    let r = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let r = cancel_payment_tx(&mut tx, actor, booking_id, am).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await?;
    tracing::info!("Zahlung (Buchung {booking_id}) zu Rechnung {} storniert ({})", r.rechnung_id, actor.user);
    for w in &r.warnungen {
        tracing::warn!("{w}");
    }
    Ok(r)
}

/// [`cancel_payment`] in the caller's transaction; not committed.
pub(crate) async fn cancel_payment_tx(tx: &mut Tx, actor: &Actor, booking_id: i64, am: Option<NaiveDate>) -> Result<PaymentResult> {
    require(tx)?;
    let head = tx
        .query_one(&format!("{} WHERE ID = ?", select_sql(tx.backend, has_incoming(&tx.schema))), &[Value::Int(booking_id)])
        .await?
        .map(|r| booking_of(&r))
        .transpose()?
        .ok_or_else(|| super::not_found(format!("Buchung {booking_id} nicht gefunden")))?;
    let id = head.rechnung_id.ok_or_else(|| invalid(format!("Buchung {} gehört zu keiner Rechnung", head.buchungsnr)))?;
    tx.query_one(&format!("SELECT ID FROM elager_rechnung WHERE ID = ?{}", invoice::lock_suffix(tx.backend)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| super::not_found(format!("Rechnung {id} nicht gefunden")))?;
    let h = invoice_head(tx, id).await?;
    let status = text(&h, "status");
    let nummer = text(&h, "nummer");
    let rows = invoice_rows(tx, id).await?;
    let group = payment_group(&rows, booking_id)
        .ok_or_else(|| invalid(format!("Buchung {} ist keine Zahlung oder Erstattung (Bank, Kasse oder PayPal gegen Forderungen) – nur ganze Zahlungen sind stornierbar", head.buchungsnr)))?;
    if rows.iter().any(|b| b.storno_von_id == Some(booking_id)) {
        return Err(conflict(format!("Die Zahlung {} ist schon storniert", head.buchungsnr)));
    }
    let today = super::today();
    let am = am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Stornodatum {} liegt in der Zukunft", einvoice::de_date(am))));
    }
    if let Some(paid_on) = head.belegdatum {
        if am < paid_on {
            return Err(invalid(format!("Stornodatum {} liegt vor dem Zahlungsdatum {}", einvoice::de_date(am), einvoice::de_date(paid_on))));
        }
    }
    let f = receivable_of(&rows).ok_or_else(|| anyhow!("Rechnung {nummer}: Forderungskonto nicht bestimmbar"))?;
    let what = if is_refund(&head, &f) { "Erstattung" } else { "Zahlung" };
    let mut done = Vec::new();
    for b in &group {
        let p = Post {
            belegdatum: am,
            soll: b.haben_konto.clone(),
            haben: b.soll_konto.clone(),
            kontenrahmen: b.kontenrahmen.clone(),
            betrag: b.betrag,
            buchungsfall: b.buchungsfall.clone(),
            belegart: KIND_PAYMENT_CANCEL,
            belegnr: nummer.clone(),
            rechnung_id: Some(id),
            adr_id: b.adr_id,
            bankkonto_id: b.bankkonto_id,
            gegen_bankkonto_id: b.gegen_bankkonto_id,
            storno_von_id: Some(b.id),
            text: format!("Storno {what} {} ({nummer})", b.buchungsnr),
            eingangsbeleg_id: None,
            projekt_id: None,
            bewegung_id: None,
        };
        done.push(post(tx, actor, &p).await?);
    }
    let (new_status, saldo) = settle(tx, id, &status, &f, am).await?;
    // a payment reversed while a refund of its over-payment stays booked
    let mut warnungen = Vec::new();
    if what == "Zahlung" {
        let reversed: Vec<i64> = rows.iter().filter_map(|b| b.storno_von_id).collect();
        let refunds: Vec<&str> = rows.iter().filter(|b| is_refund(b, &f) && !reversed.contains(&b.id)).map(|b| b.buchungsnr.as_str()).collect();
        if !refunds.is_empty() {
            warnungen.push(format!(
                "Zu {nummer} ist eine Erstattung an den Kunden gebucht ({}): nach dem Storno dieser Zahlung ist sie ohne Guthaben – prüfen, ob auch die Erstattung zu stornieren ist",
                refunds.join(", ")
            ));
        }
    }
    tracing::debug!("{what} {} zu {nummer} storniert ({})", head.buchungsnr, actor.user);
    Ok(PaymentResult { rechnung_id: id, status: new_status, saldo: decimal::fixed(saldo, Scale::Money), buchungen: done, warnungen })
}

/// A refund of a customer's credit ("Guthaben erstatten", open point 10).
#[derive(Debug, Default, Clone, Deserialize)]
pub struct RefundInput {
    /// default today
    pub am: Option<NaiveDate>,
    /// default the whole credit; never more
    pub betrag: Option<Decimal>,
    /// own account: `bank` (default), `kasse` or `paypal`
    pub konto: Option<String>,
    /// own bank account (bank only); default the standard account
    pub bankkonto_id: Option<i64>,
    /// the customer's bank account the money goes to, if known
    pub gegen_bankkonto_id: Option<i64>,
}

/// Refunds the credit of a customer on invoice `id` (a paid, then cancelled
/// invoice or an over-payment): receivables (debtor) to bank, cash or PayPal,
/// at most the credit (negative balance), dated `am` (default today; not in
/// the future, not before the invoice's last booking). A date in a locked
/// period is moved like every automatic booking ([`post`]). Reversed as a
/// whole with [`cancel_payment`]. The status follows the balance (a
/// cancelled invoice stays cancelled).
pub async fn refund(db: &Db, actor: &Actor, id: i64, p: &RefundInput) -> Result<PaymentResult> {
    let r = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let r = refund_tx(&mut tx, actor, id, p).await?;
        tx.commit().await?;
        Ok(r)
    })
    .await?;
    tracing::info!("Guthaben zu Rechnung {id} erstattet ({}): {}", actor.user, r.buchungen.join(", "));
    Ok(r)
}

/// [`refund`] in the caller's transaction; not committed.
pub(crate) async fn refund_tx(tx: &mut Tx, actor: &Actor, id: i64, p: &RefundInput) -> Result<PaymentResult> {
    require(tx)?;
    tx.query_one(&format!("SELECT ID FROM elager_rechnung WHERE ID = ?{}", invoice::lock_suffix(tx.backend)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| super::not_found(format!("Rechnung {id} nicht gefunden")))?;
    let h = invoice_head(tx, id).await?;
    let status = text(&h, "status");
    let nummer = text(&h, "nummer");
    let shown = if nummer.is_empty() { id.to_string() } else { nummer.clone() };
    if text(&h, "art") != "Rechnung" {
        return Err(invalid(format!("{shown} ist keine Rechnung")));
    }
    if status != ISSUED && status != PAID && status != CANCELLED {
        return Err(conflict(format!("Rechnung {shown} ist {status}: kein Guthaben zu erstatten")));
    }
    let own = payment_account(p.konto.as_deref())?;
    if own != BANK && p.bankkonto_id.is_some() {
        return Err(invalid("Bankkonto nur bei Erstattung über die Bank angeben"));
    }
    let adr_id = h.int("adr_id");
    if let Some(g) = p.gegen_bankkonto_id {
        let owner = tx.scalar(&format!("SELECT Adr_ID FROM {} WHERE ID = ?", sales_company::BANK), &[Value::Int(g)]).await?.as_i64();
        if owner.is_none() || owner != adr_id {
            return Err(invalid(format!("Bankkonto {g} gehört nicht zum Kunden der Rechnung {shown}")));
        }
    }
    let mut done = sync_invoice(tx, actor, id).await?;
    let rows = invoice_rows(tx, id).await?;
    let f = receivable_of(&rows).ok_or_else(|| anyhow!("Rechnung {shown}: Forderungskonto nicht bestimmbar"))?;
    let open = balance(&rows, &f);
    if open >= Decimal::ZERO {
        return Err(conflict(format!("Rechnung {shown} hat kein Guthaben des Kunden (Saldo {}): nichts zu erstatten", money(open))));
    }
    let credit = -open;
    let betrag = match positive(p.betrag, "Erstattungsbetrag")? {
        Some(b) => b,
        None if p.betrag.is_some() => return Err(invalid("Erstattungsbetrag 0,00 € muss größer als 0 sein")),
        None => credit,
    };
    if betrag > credit {
        return Err(invalid(format!("Erstattungsbetrag {} ist größer als das Guthaben {} der Rechnung {shown}", money(betrag), money(credit))));
    }
    let today = super::today();
    let am = p.am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Erstattungsdatum {} liegt in der Zukunft", einvoice::de_date(am))));
    }
    // the credit exists from the invoice's last booking on (payment, cancellation)
    if let Some(last) = rows.iter().filter_map(|b| b.belegdatum).max().filter(|l| am < *l) {
        return Err(invalid(format!("Erstattungsdatum {} liegt vor der letzten Buchung der Rechnung vom {}", einvoice::de_date(am), einvoice::de_date(last))));
    }
    let bankkonto_id = if own == BANK { own_bank_account(tx, p.bankkonto_id).await? } else { None };
    let chart = chart_of(&rows).ok_or_else(|| anyhow!("Rechnung {shown}: Kontenrahmen nicht bestimmbar"))?;
    let acc = Accounts::of_chart(tx, &chart).await?;
    let post_ = Post {
        belegdatum: am,
        soll: f.clone(),
        haben: acc.payment(own, bankkonto_id)?,
        kontenrahmen: acc.chart.clone(),
        betrag,
        buchungsfall: own.into(),
        belegart: KIND_PAYMENT,
        belegnr: nummer.clone(),
        rechnung_id: Some(id),
        adr_id,
        bankkonto_id,
        gegen_bankkonto_id: p.gegen_bankkonto_id,
        storno_von_id: None,
        text: format!("Erstattung {nummer} {}", text(&h, "kunde_name")),
        eingangsbeleg_id: None,
        projekt_id: None,
        bewegung_id: None,
    };
    done.push(post(tx, actor, &post_).await?);
    let (new_status, saldo) = settle(tx, id, &status, &f, am).await?;
    tracing::debug!("Guthaben {} zu {shown} erstattet ({})", money(betrag), actor.user);
    Ok(PaymentResult { rechnung_id: id, status: new_status, saldo: decimal::fixed(saldo, Scale::Money), buchungen: done, warnungen: Vec::new() })
}

/// The own bank account of a payment: the given one (must be the company's
/// and active) or the standard account (None if there is none).
pub(crate) async fn own_bank_account(tx: &mut Tx, given: Option<i64>) -> Result<Option<i64>> {
    if !tx.schema.has_table(sales_company::BANK) {
        return Ok(None);
    }
    match given {
        Some(id) => {
            let r = tx
                .query_one(&format!("SELECT Adr_ID, Aktiv FROM {} WHERE ID = ?", sales_company::BANK), &[Value::Int(id)])
                .await?
                .ok_or_else(|| invalid(format!("Bankkonto {id} nicht gefunden")))?;
            if r.int("adr_id").is_some() || r.int("aktiv").unwrap_or(1) == 0 {
                return Err(invalid(format!("Bankkonto {id} ist kein aktives Konto des eigenen Betriebs")));
            }
            Ok(Some(id))
        }
        None => Ok(tx
            .scalar(&format!("SELECT ID FROM {} WHERE Adr_ID IS NULL AND Standard = 1 AND Aktiv = 1", sales_company::BANK), &[])
            .await?
            .as_i64()),
    }
}

// ---------------------------------------------------------------------------
// Backfill
// ---------------------------------------------------------------------------

/// Result of [`backfill`].
#[derive(Debug, Default, Serialize)]
pub struct BackfillReport {
    /// invoices looked at
    pub rechnungen: usize,
    /// new bookings (numbers)
    pub buchungen: Vec<String>,
    /// invoices that could not be booked, with the reason
    pub fehler: Vec<String>,
}

/// Books issue, payment and cancellation of every invoice that lacks them
/// (issued before J1). One transaction per invoice; a failing invoice is
/// reported and the others go on. Running it again creates nothing new.
pub async fn backfill(db: &Db, actor: &Actor) -> Result<BackfillReport> {
    if !available(&*db.schema().await) {
        return Err(conflict(NEEDS_V32));
    }
    let ids: Vec<(i64, String)> = db
        .query("SELECT ID, Nummer FROM elager_rechnung WHERE Art = 'Rechnung' AND Status <> 'Entwurf' ORDER BY Datum, ID", &[])
        .await?
        .iter()
        .filter_map(|r| Some((r.int("id")?, text(r, "nummer"))))
        .collect();
    let mut rep = BackfillReport { rechnungen: ids.len(), ..Default::default() };
    for (id, nummer) in ids {
        let one = async {
            let mut tx = db.begin(&actor.user).await?;
            tx.query_one(&format!("SELECT ID FROM elager_rechnung WHERE ID = ?{}", invoice::lock_suffix(tx.backend)), &[Value::Int(id)]).await?;
            let n = sync_invoice(&mut tx, actor, id).await?;
            tx.commit().await?;
            Ok::<_, anyhow::Error>(n)
        };
        match one.await {
            Ok(n) => rep.buchungen.extend(n),
            Err(e) => rep.fehler.push(format!("{nummer}: {e}")),
        }
    }
    if !rep.buchungen.is_empty() {
        tracing::info!("Nachbuchen: {} Buchungen ({})", rep.buchungen.len(), actor.user);
    }
    Ok(rep)
}

// ---------------------------------------------------------------------------
// Reading: journal, open items, balances
// ---------------------------------------------------------------------------

/// Filter of [`list`].
#[derive(Debug, Default, Clone, Deserialize)]
pub struct ListFilter {
    /// `JJJJ-MM`
    pub periode: Option<String>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    /// account number (debit or credit)
    pub konto: Option<String>,
    /// document or booking number (part of it)
    pub beleg: Option<String>,
    pub rechnung_id: Option<i64>,
    pub adr_id: Option<i64>,
    pub limit: Option<i64>,
}

fn check_period(p: &str) -> Result<String> {
    let p = p.trim();
    let ok = NaiveDate::parse_from_str(&format!("{p}-01"), "%Y-%m-%d").is_ok() && p.len() == 7;
    match ok {
        true => Ok(p.to_string()),
        false => Err(invalid(format!("Periode „{p}“: JJJJ-MM erwartet (z. B. 2026-12)"))),
    }
}

/// Bookings, newest first.
pub async fn list(db: &Db, f: &ListFilter) -> Result<Vec<Booking>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let mut sql = format!("{} WHERE 1 = 1", select_for(db.backend, &*db.schema().await));
    let mut params = Vec::new();
    if let Some(p) = f.periode.as_deref().filter(|p| !p.trim().is_empty()) {
        sql.push_str(" AND Periode = ?");
        params.push(Value::Text(check_period(p)?));
    }
    if let Some(d) = f.von {
        sql.push_str(" AND Belegdatum >= ?");
        params.push(Value::Date(d));
    }
    if let Some(d) = f.bis {
        sql.push_str(" AND Belegdatum <= ?");
        params.push(Value::Date(d));
    }
    if let Some(k) = f.konto.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        sql.push_str(" AND (Soll_Konto = ? OR Haben_Konto = ?)");
        params.push(Value::Text(k.into()));
        params.push(Value::Text(k.into()));
    }
    if let Some(b) = f.beleg.as_deref().filter(|b| !b.trim().is_empty()) {
        sql.push_str(" AND (LOWER(Belegnr) LIKE ? OR LOWER(Buchungsnr) LIKE ?)");
        params.push(super::like(b));
        params.push(super::like(b));
    }
    if let Some(r) = f.rechnung_id {
        sql.push_str(" AND Rechnung_ID = ?");
        params.push(Value::Int(r));
    }
    if let Some(a) = f.adr_id {
        sql.push_str(" AND Adr_ID = ?");
        params.push(Value::Int(a));
    }
    sql.push_str(&format!(" ORDER BY Belegdatum DESC, ID DESC LIMIT {}", f.limit.unwrap_or(500).clamp(1, 10000)));
    db.query(&sql, &params).await?.iter().map(booking_of).collect()
}

/// An open item: an invoice whose balance is not 0.
#[derive(Debug, Clone, Serialize)]
pub struct OpenItem {
    pub rechnung_id: i64,
    pub nummer: Option<String>,
    pub status: String,
    pub datum: Option<NaiveDate>,
    pub faellig: Option<NaiveDate>,
    pub adr_id: Option<i64>,
    pub kunde_name: String,
    /// invoice total
    pub betrag: Decimal,
    /// payments received
    pub bezahlt: Decimal,
    /// open balance (negative: credit of the customer)
    pub saldo: Decimal,
    /// days past the due date (open, positive balance only)
    pub tage_ueberfaellig: Option<i64>,
}

/// Balance of every invoice with bookings: (receivables account, balance, paid).
async fn balances(db: &Db, adr_id: Option<i64>) -> Result<BTreeMap<i64, (Decimal, Decimal, Decimal)>> {
    let mut sql = format!("{} WHERE Rechnung_ID IS NOT NULL", select_sql(db.backend, has_incoming(&*db.schema().await)));
    let mut params = Vec::new();
    if let Some(a) = adr_id {
        sql.push_str(" AND Rechnung_ID IN (SELECT ID FROM elager_rechnung WHERE Adr_ID = ?)");
        params.push(Value::Int(a));
    }
    sql.push_str(" ORDER BY ID");
    let mut by: BTreeMap<i64, Vec<Booking>> = BTreeMap::new();
    for r in db.query(&sql, &params).await? {
        let b = booking_of(&r)?;
        by.entry(b.rechnung_id.unwrap_or_default()).or_default().push(b);
    }
    Ok(by
        .into_iter()
        .filter_map(|(id, rows)| {
            let f = receivable_of(&rows)?;
            let total: Decimal = rows.iter().filter(|b| is_issue(b)).map(|b| if b.soll_konto == f { b.betrag } else { -b.betrag }).sum();
            Some((id, (total, balance(&rows, &f), paid(&rows, &f))))
        })
        .collect())
}

/// Open items (balance ≠ 0), oldest first; optionally of one customer.
pub async fn open_items(db: &Db, adr_id: Option<i64>) -> Result<Vec<OpenItem>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let today = super::today();
    let mut out = Vec::new();
    for (id, (total, saldo, received)) in balances(db, adr_id).await? {
        if saldo.is_zero() {
            continue;
        }
        let Some(r) = db.query_one("SELECT Nummer, Status, Datum, Faellig, Adr_ID, Kunde_Name FROM elager_rechnung WHERE ID = ?", &[Value::Int(id)]).await? else {
            continue;
        };
        let faellig = date(&r, "faellig");
        out.push(OpenItem {
            rechnung_id: id,
            nummer: r.text("nummer"),
            status: text(&r, "status"),
            datum: date(&r, "datum"),
            faellig,
            adr_id: r.int("adr_id"),
            kunde_name: text(&r, "kunde_name"),
            betrag: decimal::fixed(total, Scale::Money),
            bezahlt: decimal::fixed(received, Scale::Money),
            saldo: decimal::fixed(saldo, Scale::Money),
            tage_ueberfaellig: faellig.filter(|f| *f < today && saldo > Decimal::ZERO).map(|f| (today - f).num_days()),
        });
    }
    out.sort_by(|a, b| (a.datum, a.rechnung_id).cmp(&(b.datum, b.rechnung_id)));
    Ok(out)
}

/// Balance of one invoice: (open balance, payments received); None without bookings.
pub async fn invoice_balance(db: &Db, id: i64) -> Result<Option<(Decimal, Decimal)>> {
    if !available(&*db.schema().await) {
        return Ok(None);
    }
    let mut tx = db.begin_read().await?;
    let rows = invoice_rows(&mut tx, id).await?;
    Ok(receivable_of(&rows).map(|f| (decimal::fixed(balance(&rows, &f), Scale::Money), decimal::fixed(paid(&rows, &f), Scale::Money))))
}

/// The bookings of one invoice (issue, payments, reversals).
pub async fn invoice_bookings(db: &Db, id: i64) -> Result<Vec<Booking>> {
    if !available(&*db.schema().await) {
        return Ok(Vec::new());
    }
    let mut tx = db.begin_read().await?;
    invoice_rows(&mut tx, id).await
}

/// Sums of an account (optionally of one debtor and a date range).
#[derive(Debug, Clone, Serialize)]
pub struct AccountBalance {
    pub konto: String,
    pub adr_id: Option<i64>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    pub soll: Decimal,
    pub haben: Decimal,
    /// debit − credit
    pub saldo: Decimal,
    pub buchungen: usize,
}

/// Debit and credit sums of account `konto`.
pub async fn account_balance(db: &Db, konto: &str, adr_id: Option<i64>, von: Option<NaiveDate>, bis: Option<NaiveDate>) -> Result<AccountBalance> {
    let konto = konto.trim();
    if konto.is_empty() {
        return Err(invalid("Konto fehlt"));
    }
    let empty = AccountBalance { konto: konto.to_string(), adr_id, von, bis, soll: Decimal::ZERO, haben: Decimal::ZERO, saldo: Decimal::ZERO, buchungen: 0 };
    if !available(&*db.schema().await) {
        return Ok(empty);
    }
    // summed in the database; SQLite in whole cents (its DECIMAL is a REAL)
    let sum = |cond: &str| match db.backend {
        crate::db::Backend::Sqlite => format!("SUM(CASE WHEN {cond} THEN CAST(ROUND(Betrag * 100) AS INTEGER) ELSE 0 END)"),
        b => decimal::text(b, &format!("SUM(CASE WHEN {cond} THEN Betrag ELSE 0 END)")),
    };
    let mut sql = format!(
        "SELECT COUNT(*) AS n, {} AS s, {} AS h FROM {TABLE} WHERE (Soll_Konto = ? OR Haben_Konto = ?)",
        sum("Soll_Konto = ?"),
        sum("Haben_Konto = ?")
    );
    let k = || Value::Text(konto.to_string());
    let mut params = vec![k(), k(), k(), k()];
    if let Some(a) = adr_id {
        sql.push_str(" AND Adr_ID = ?");
        params.push(Value::Int(a));
    }
    if let Some(d) = von {
        sql.push_str(" AND Belegdatum >= ?");
        params.push(Value::Date(d));
    }
    if let Some(d) = bis {
        sql.push_str(" AND Belegdatum <= ?");
        params.push(Value::Date(d));
    }
    let Some(r) = db.query_one(&sql, &params).await? else {
        return Ok(empty);
    };
    let read = |key: &str| -> Result<Decimal> {
        Ok(match db.backend {
            crate::db::Backend::Sqlite => Decimal::new(r.int(key).unwrap_or(0), 2),
            _ => dec(&r, key)?.unwrap_or_default(),
        })
    };
    let (soll, haben) = (read("s")?, read("h")?);
    Ok(AccountBalance {
        soll: decimal::fixed(soll, Scale::Money),
        haben: decimal::fixed(haben, Scale::Money),
        saldo: decimal::fixed(soll - haben, Scale::Money),
        buchungen: r.int("n").unwrap_or(0) as usize,
        ..empty
    })
}

#[cfg(test)]
#[path = "journal_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "refund_tests.rs"]
pub(crate) mod refund_tests;
