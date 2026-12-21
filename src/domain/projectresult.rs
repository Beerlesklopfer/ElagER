// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Result per project ("Ergebnis je Projekt", `docs/BUCHHALTUNG.md`,
//! Auswertungen): what a customer project brought in – revenue of its issued
//! invoices less the expenses of its released incoming documents – read from
//! the journal (`elager_buchung`) only. An internal evaluation, no tax
//! calculation (the EÜR comes with J3). Read-only.
//!
//! * Assignment: an invoice (`Art` Rechnung, not a draft) by its
//!   `Projekt_ID`; an incoming document (released or cancelled) by its
//!   `Projekt_ID`, else through its purchase order (`Bestellung_ID`) when the
//!   order's lines name exactly one project. A document whose order names
//!   several projects is not assigned and reported as ambiguous.
//! * Revenue: the revenue bookings of the invoice (`erloese_…`, signed by the
//!   receivables account: debit of receivables = revenue), so a cancellation
//!   (`Storno`, reversed issue bookings) cancels it; a cash discount
//!   (`skonto_…`) reduces it. VAT bookings (`umsatzsteuer_…`) are left out:
//!   small business (§ 19 UStG) books the gross amount as revenue, regular
//!   taxation the net amount – the result follows the booking.
//! * Expense: the expense bookings of the document (its case, the payment
//!   fee), reversals negative; payments, payables and input tax
//!   (`vorsteuer_…`) are left out. Fees of invoice payments count as other
//!   expense of the project.
//!   A supplier's credit note (`Belegtyp` 381, booked payables to expense)
//!   reduces the expense of its project.
//! * Manual bookings with a project (`elager_buchung.Projekt_ID`, J3): their
//!   revenue accounts count as revenue, their expense accounts as expense
//!   (by the account's type; grouped by the booking case the account serves
//!   in the mapping); money, private and other balance accounts do not count.
//! * Paid/open: payments booked in the period (receivables or payables
//!   cleared, refunds negative; for a document paid at release, its release);
//!   the open balance at the end of the period (all bookings up to `bis`).
//! * Period (`von`/`bis`, booking date `Belegdatum`): only bookings inside
//!   count; a document without a booking in the period is left out.
//!   Nothing from drafts or documents with status `neu`: they have no
//!   bookings.

use super::incoming;
use super::we_re;
use super::invoice::text;
use super::journal::{self, Booking, BANK, BANK_FEES, CASH, PAYPAL, RECEIVABLES};
use super::ledger::{ChartInfo, EXPENSE, INCOME, PRIVATE_DEPOSIT, PRIVATE_WITHDRAWAL};
use super::{invalid, not_found};
use crate::db::decimal::{self, Scale};
use crate::db::{Db, RowExt, Tx, Value};
use anyhow::Result;
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Shown with every result: what it is and what it is not.
pub const NOTE: &str = "Interne Auswertung aus dem Buchungsjournal, keine Steuerberechnung (EÜR/Gewinnermittlung folgt mit J3)";

/// Expense groups (key of `aufwand_nach_art`).
pub const MATERIAL: &str = "material";
pub const SUBCONTRACT: &str = "fremdleistung";
pub const TOOLS: &str = "werkzeug";
pub const OTHER: &str = "sonstige";

/// Period of a result (`Belegdatum` of the bookings, both inclusive).
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Filter {
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
}

impl Filter {
    fn check(&self) -> Result<()> {
        match (self.von, self.bis) {
            (Some(v), Some(b)) if v > b => Err(invalid("Zeitraum: „von“ liegt nach „bis“")),
            _ => Ok(()),
        }
    }
    fn inside(&self, b: &Booking) -> bool {
        let Some(d) = b.belegdatum else { return self.von.is_none() && self.bis.is_none() };
        self.von.is_none_or(|v| d >= v) && self.bis.is_none_or(|x| d <= x)
    }
    fn until_end(&self, b: &Booking) -> bool {
        match (self.bis, b.belegdatum) {
            (None, _) => true,
            (Some(x), Some(d)) => d <= x,
            (Some(_), None) => false,
        }
    }
}

/// Expense per group.
#[derive(Debug, Default, Clone, Serialize, PartialEq)]
pub struct Expenses {
    /// `wareneingang`
    pub material: Decimal,
    /// `fremdleistung`
    pub fremdleistung: Decimal,
    /// `werkzeug`, `gwg`
    pub werkzeug: Decimal,
    /// everything else (office, postage, software, fees …)
    pub sonstige: Decimal,
}

impl Expenses {
    fn add(&mut self, group: &str, v: Decimal) {
        match group {
            MATERIAL => self.material += v,
            SUBCONTRACT => self.fremdleistung += v,
            TOOLS => self.werkzeug += v,
            _ => self.sonstige += v,
        }
    }
    fn total(&self) -> Decimal {
        self.material + self.fremdleistung + self.werkzeug + self.sonstige
    }
    fn fixed(&self) -> Expenses {
        let f = |d: Decimal| decimal::fixed(d, Scale::Money);
        Expenses { material: f(self.material), fremdleistung: f(self.fremdleistung), werkzeug: f(self.werkzeug), sonstige: f(self.sonstige) }
    }
}

/// The group of an expense case.
pub fn group_of(case: &str) -> &'static str {
    match case {
        "wareneingang" => MATERIAL,
        "fremdleistung" => SUBCONTRACT,
        "werkzeug" | incoming::GWG => TOOLS,
        _ => OTHER,
    }
}

/// One document behind a result.
#[derive(Debug, Clone, Serialize)]
pub struct DocLine {
    /// `rechnung` (outgoing invoice, link `#/sales/<id>`), `eingangsbeleg` or
    /// `buchung` (a manual booking with the project; `id` is the booking's)
    pub art: &'static str,
    pub id: i64,
    pub nummer: String,
    pub datum: Option<NaiveDate>,
    /// customer or supplier
    pub partner: Option<String>,
    pub status: String,
    /// expense case of an incoming document
    pub buchungsfall: Option<String>,
    /// expense group (`material`, `fremdleistung`, `werkzeug`, `sonstige`)
    pub gruppe: Option<&'static str>,
    /// how it belongs to the project: `projekt` (its field) or `bestellung` (through its purchase order)
    pub zuordnung: &'static str,
    /// numbers of the cancellations booked on it (`GS…` of an invoice)
    pub storno: Vec<String>,
    pub erloese: Decimal,
    pub aufwand: Decimal,
    /// paid in the period
    pub bezahlt: Decimal,
    /// open at the end of the period (invoice: negative = credit of the customer)
    pub offen: Decimal,
}

/// An incoming document whose purchase order names several projects.
#[derive(Debug, Clone, Serialize)]
pub struct Ambiguous {
    pub eingangsbeleg_id: i64,
    pub belegnr: String,
    pub bestellung_id: i64,
    pub bestellung_nr: Option<String>,
    pub projekte: Vec<i64>,
}

/// The result of one project.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectResult {
    pub projekt_id: i64,
    pub projekt: Option<String>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    /// `brutto` (small business: revenue and expense are gross) or `netto`
    pub basis: &'static str,
    pub erloese: Decimal,
    pub aufwand: Decimal,
    pub aufwand_nach_art: Expenses,
    pub ergebnis: Decimal,
    /// result / revenue in percent (1 decimal); None without revenue
    pub marge: Option<Decimal>,
    pub erloese_bezahlt: Decimal,
    pub erloese_offen: Decimal,
    pub aufwand_bezahlt: Decimal,
    pub aufwand_offen: Decimal,
    pub belege: Vec<DocLine>,
    /// incoming documents that may belong here: their order names this project and others
    pub nicht_eindeutig: Vec<Ambiguous>,
    pub hinweis: &'static str,
}

/// One row of the overview.
#[derive(Debug, Clone, Serialize)]
pub struct ProjectRow {
    pub projekt_id: i64,
    pub projekt: Option<String>,
    pub erloese: Decimal,
    pub aufwand: Decimal,
    pub ergebnis: Decimal,
    pub marge: Option<Decimal>,
    pub erloese_offen: Decimal,
    pub aufwand_offen: Decimal,
    pub belege: usize,
}

/// All projects with documents in the period.
#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    pub basis: &'static str,
    pub projekte: Vec<ProjectRow>,
    pub summe: ProjectRow,
    pub nicht_eindeutig: Vec<Ambiguous>,
    pub hinweis: &'static str,
}

/// Sorting of the overview.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Sort {
    /// `ergebnis` (default), `erloese`, `aufwand`, `marge`, `projekt`
    pub sort: Option<String>,
    /// ascending (default: descending; `projekt` ascending)
    pub aufsteigend: Option<bool>,
}

// ---------------------------------------------------------------------------
// Sums per document
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
struct Acc {
    erloese: Decimal,
    aufwand: Expenses,
    erloese_bezahlt: Decimal,
    erloese_offen: Decimal,
    aufwand_bezahlt: Decimal,
    aufwand_offen: Decimal,
    belege: Vec<DocLine>,
}

impl Acc {
    fn push(&mut self, l: DocLine, groups: &Expenses) {
        self.erloese += l.erloese;
        if l.art == ART_INVOICE {
            self.erloese_bezahlt += l.bezahlt;
            self.erloese_offen += l.offen;
        } else if l.art == ART_INCOMING {
            self.aufwand_bezahlt += l.bezahlt;
            self.aufwand_offen += l.offen;
        }
        self.aufwand.material += groups.material;
        self.aufwand.fremdleistung += groups.fremdleistung;
        self.aufwand.werkzeug += groups.werkzeug;
        self.aufwand.sonstige += groups.sonstige;
        self.belege.push(l);
    }
}

const ART_INVOICE: &str = "rechnung";
const ART_INCOMING: &str = "eingangsbeleg";
const ART_MANUAL: &str = "buchung";

fn is_revenue(case: &str) -> bool {
    case.starts_with("erloese_") || case.starts_with("skonto_")
}

/// The sums of one invoice in the period; None without a booking in it.
fn invoice_line(rows: &[Booking], f: &Filter) -> Option<(Decimal, Expenses, Decimal, Decimal, Vec<String>)> {
    if !rows.iter().any(|b| f.inside(b)) {
        return None;
    }
    let recv = journal::receivable_of(rows)?;
    let mut revenue = Decimal::ZERO;
    let mut fees = Expenses::default();
    let mut paid = Decimal::ZERO;
    for b in rows.iter().filter(|b| f.inside(b)) {
        if is_revenue(&b.buchungsfall) {
            // receivables debit = revenue credit (also a negative line or a cash discount)
            revenue += if b.soll_konto == recv { b.betrag } else { -b.betrag };
        } else if b.buchungsfall == BANK_FEES {
            fees.add(OTHER, if b.storno_von_id.is_some() { -b.betrag } else { b.betrag });
        } else if !b.buchungsfall.starts_with("skonto") && (b.belegart == journal::KIND_PAYMENT || b.belegart == journal::KIND_PAYMENT_CANCEL) {
            // payments credit the receivables, refunds (and reversed payments) debit them
            if b.haben_konto == recv {
                paid += b.betrag;
            } else if b.soll_konto == recv {
                paid -= b.betrag;
            }
        }
    }
    let end: Vec<Booking> = rows.iter().filter(|b| f.until_end(b)).cloned().collect();
    let open = journal::balance(&end, &recv);
    let storno: BTreeSet<String> = rows.iter().filter(|b| b.belegart == journal::KIND_CANCEL).filter_map(|b| b.belegnr.clone()).collect();
    Some((revenue, fees, paid, open, storno.into_iter().collect()))
}

fn is_money_case(case: &str) -> bool {
    [BANK, CASH, PAYPAL, incoming::PAYABLES, incoming::PRIVATE_DEPOSIT, RECEIVABLES, super::prepayment::CASE].contains(&case) || case.starts_with("vorsteuer_")
}

/// The sums of one incoming document in the period: (expense per group, paid,
/// open). `credit`: a supplier's credit note – its release (payables or money
/// to expense) reduces the expense, its refund the money paid.
fn incoming_line(rows: &[Booking], paid_at_release: bool, credit: bool, f: &Filter) -> Option<(Expenses, Decimal, Decimal)> {
    if !rows.iter().any(|b| f.inside(b)) {
        return None;
    }
    let v = incoming::payable_account(rows);
    let mut exp = Expenses::default();
    let mut paid = Decimal::ZERO;
    for b in rows.iter().filter(|b| f.inside(b)) {
        let mut sign = if b.storno_von_id.is_some() { -Decimal::ONE } else { Decimal::ONE };
        if b.buchungsfall == we_re::ADJUST {
            // WE/RE cleared against the expense account (final invoice, receipt
            // after the invoice): corrects the receipt bookings, which the
            // project result does not count – the document stays its amount
            continue;
        } else if b.buchungsfall == we_re::CASE {
            // receipts cleared by the document (WE/RE an Verbindlichkeiten …):
            // material; a credit note's (Verbindlichkeiten an WE/RE) less material
            if credit {
                sign = -sign;
            }
            exp.add(MATERIAL, sign * b.betrag);
            if paid_at_release {
                paid += sign * b.betrag;
            }
        } else if !is_money_case(&b.buchungsfall) {
            let release = b.belegart == journal::KIND_INVOICE || b.belegart == journal::KIND_CREDIT || b.belegart == journal::KIND_CANCEL;
            if credit && b.buchungsfall != BANK_FEES {
                sign = -sign;
            }
            // a fixed asset (v47) is no expense of the project (its depreciation is a manual booking without project)
            if b.buchungsfall != incoming::ASSET {
                exp.add(group_of(&b.buchungsfall), sign * b.betrag);
            }
            // paid at release: the release (expense to bank, cash, PayPal) is the payment
            if paid_at_release && release {
                paid += sign * b.betrag;
            }
        } else if [BANK, CASH, PAYPAL, super::prepayment::CASE].contains(&b.buchungsfall.as_str()) && (b.belegart == journal::KIND_PAYMENT || b.belegart == journal::KIND_PAYMENT_CANCEL) {
            // payments debit the payables, refunds received (and reversed payments) credit them;
            // a prepayment cleared with the document (Vorkasse, v49) pays it on the day of clearing
            match &v {
                Some(v) if &b.soll_konto == v => paid += b.betrag,
                Some(v) if &b.haben_konto == v => paid -= b.betrag,
                _ => {}
            }
        }
    }
    let open = match paid_at_release {
        true => Decimal::ZERO,
        false => {
            match v {
                Some(v) => rows
                    .iter()
                    .filter(|b| f.until_end(b))
                    .map(|b| match (b.haben_konto == v, b.soll_konto == v) {
                        (true, false) => b.betrag,
                        (false, true) => -b.betrag,
                        _ => Decimal::ZERO,
                    })
                    .sum(),
                None => Decimal::ZERO,
            }
        }
    };
    Some((exp, paid, open))
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/// Bookings whose `col` is one of `ids`, by that id.
async fn bookings_by(tx: &mut Tx, col: &str, ids: &[i64]) -> Result<BTreeMap<i64, Vec<Booking>>> {
    let mut by: BTreeMap<i64, Vec<Booking>> = BTreeMap::new();
    let incoming = journal::has_incoming(&tx.schema);
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let sql = format!("{} WHERE {col} IN ({marks}) ORDER BY ID", journal::select_sql(tx.backend, incoming));
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        for r in tx.query(&sql, &params).await? {
            let b = journal::booking_of(&r)?;
            let key = if col == "Rechnung_ID" { b.rechnung_id } else { b.eingangsbeleg_id };
            by.entry(key.unwrap_or_default()).or_default().push(b);
        }
    }
    Ok(by)
}

/// Projects named by the lines of each purchase order of `ids` (EleLa's `bestellen.Projekt_ID`).
async fn order_projects(tx: &mut Tx, ids: &[i64]) -> Result<BTreeMap<i64, BTreeSet<i64>>> {
    let mut out: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    if ids.is_empty() || !tx.schema.has_table("bestellen") || !tx.schema.has_table("elager_bestellungpos") {
        return Ok(out);
    }
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let sql = format!(
            "SELECT DISTINCT p.Bestellung_ID AS bid, o.Projekt_ID AS pid FROM elager_bestellungpos p JOIN bestellen o ON o.ID = p.Bestellen_ID \
             WHERE p.Bestellung_ID IN ({marks}) AND o.Projekt_ID > 0"
        );
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        for r in tx.query(&sql, &params).await? {
            if let (Some(b), Some(p)) = (r.int("bid"), r.int("pid")) {
                out.entry(b).or_default().insert(p);
            }
        }
    }
    Ok(out)
}

/// The sums per project (`only`: just that one) and the ambiguous documents.
async fn collect(db: &Db, f: &Filter, only: Option<i64>) -> Result<(BTreeMap<i64, Acc>, Vec<Ambiguous>)> {
    f.check()?;
    let mut by: BTreeMap<i64, Acc> = BTreeMap::new();
    let mut ambiguous = Vec::new();
    if !journal::available(&*db.schema().await) {
        return Ok((by, ambiguous));
    }
    // one read transaction: invoices, documents and bookings from one state
    let mut tx = db.begin_read().await?;

    // outgoing invoices with a project (DDL v24); cancellations book on the original
    if tx.schema.has_col("elager_rechnung", "Projekt_ID") {
        let mut sql = "SELECT ID, Nummer, Status, Datum, Kunde_Name, Projekt_ID FROM elager_rechnung WHERE Art = 'Rechnung' AND Status <> 'Entwurf' AND Projekt_ID > 0".to_string();
        let mut params = Vec::new();
        if let Some(p) = only {
            sql.push_str(" AND Projekt_ID = ?");
            params.push(Value::Int(p));
        }
        let heads = tx.query(&format!("{sql} ORDER BY ID"), &params).await?;
        let ids: Vec<i64> = heads.iter().filter_map(|r| r.int("id")).collect();
        let rows = bookings_by(&mut tx, "Rechnung_ID", &ids).await?;
        for h in &heads {
            let (Some(id), Some(pid)) = (h.int("id"), h.int("projekt_id")) else { continue };
            let Some((revenue, fees, paid, open, storno)) = rows.get(&id).and_then(|r| invoice_line(r, f)) else { continue };
            let line = DocLine {
                art: ART_INVOICE,
                id,
                nummer: text(h, "nummer"),
                datum: super::invoice::date(h, "datum"),
                partner: h.text("kunde_name").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                status: text(h, "status"),
                buchungsfall: None,
                gruppe: None,
                zuordnung: "projekt",
                storno,
                erloese: decimal::fixed(revenue, Scale::Money),
                aufwand: decimal::fixed(fees.total(), Scale::Money),
                bezahlt: decimal::fixed(paid, Scale::Money),
                offen: decimal::fixed(open, Scale::Money),
            };
            by.entry(pid).or_default().push(line, &fees);
        }
    }

    // incoming documents with bookings (released or cancelled; `neu` has none)
    if incoming::available(&tx.schema) {
        let heads = tx
            .query(
                &format!(
                    "SELECT e.ID, e.Belegnr, e.Status, e.Belegdatum, e.Lieferant_Name, e.Buchungsfall, e.Zahlungsart, {} AS zahlung_privat, e.Projekt_ID, e.Belegtyp, \
                     e.Bestellung_ID, b.Nummer AS bestellung_nr FROM {} e LEFT JOIN elager_bestellung b ON b.ID = e.Bestellung_ID \
                     WHERE e.Status IN ('{}', '{}') ORDER BY e.ID",
                    if incoming::has_private(&tx.schema) { "e.Zahlung_Privat" } else { "NULL" },
                    incoming::TABLE,
                    incoming::RELEASED,
                    incoming::CANCELLED
                ),
                &[],
            )
            .await?;
        let orders: Vec<i64> = heads.iter().filter(|r| r.int("projekt_id").filter(|p| *p > 0).is_none()).filter_map(|r| r.int("bestellung_id")).collect();
        let projects_of = order_projects(&mut tx, &orders).await?;
        let mut picked = Vec::new();
        for h in &heads {
            let Some(id) = h.int("id") else { continue };
            let (pid, how) = match (h.int("projekt_id").filter(|p| *p > 0), h.int("bestellung_id")) {
                (Some(p), _) => (p, "projekt"),
                (None, Some(b)) => {
                    let cand = projects_of.get(&b).cloned().unwrap_or_default();
                    match cand.len() {
                        0 => continue,
                        1 => (*cand.iter().next().unwrap_or(&0), "bestellung"),
                        _ => {
                            if only.is_none_or(|o| cand.contains(&o)) {
                                ambiguous.push(Ambiguous {
                                    eingangsbeleg_id: id,
                                    belegnr: text(h, "belegnr"),
                                    bestellung_id: b,
                                    bestellung_nr: h.text("bestellung_nr").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                                    projekte: cand.into_iter().collect(),
                                });
                            }
                            continue;
                        }
                    }
                }
                (None, None) => continue,
            };
            if only.is_some_and(|o| o != pid) {
                continue;
            }
            picked.push((id, pid, how, h));
        }
        let ids: Vec<i64> = picked.iter().map(|p| p.0).collect();
        let rows = bookings_by(&mut tx, "Eingangsbeleg_ID", &ids).await?;
        for (id, pid, how, h) in picked {
            // paid at release: bank, cash, PayPal or privately (private deposit, v37)
            let paid_at_release = h.text("zahlungsart").is_some_and(|z| !z.trim().is_empty()) || h.int("zahlung_privat") == Some(1);
            let credit = h.text("belegtyp").is_some_and(|t| t.trim() == incoming::CREDIT_NOTE);
            let Some((exp, paid, open)) = rows.get(&id).and_then(|r| incoming_line(r, paid_at_release, credit, f)) else { continue };
            let case = h.text("buchungsfall").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let line = DocLine {
                art: ART_INCOMING,
                id,
                nummer: text(h, "belegnr"),
                datum: super::invoice::date(h, "belegdatum"),
                partner: h.text("lieferant_name").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                status: text(h, "status"),
                gruppe: case.as_deref().map(group_of),
                buchungsfall: case,
                zuordnung: how,
                storno: Vec::new(),
                erloese: decimal::fixed(Decimal::ZERO, Scale::Money),
                aufwand: decimal::fixed(exp.total(), Scale::Money),
                bezahlt: decimal::fixed(paid, Scale::Money),
                offen: decimal::fixed(open, Scale::Money),
            };
            by.entry(pid).or_default().push(line, &exp);
        }
    }

    // manual bookings with a project (J3, v38): revenue and expense accounts only
    if journal::has_project(&tx.schema) {
        let info = ChartInfo::load(&mut tx).await?;
        let mut sql = format!("{} WHERE Projekt_ID > 0 AND Rechnung_ID IS NULL", journal::select_for(tx.backend, &tx.schema));
        if journal::has_incoming(&tx.schema) {
            sql.push_str(" AND Eingangsbeleg_ID IS NULL");
        }
        let mut params = Vec::new();
        if let Some(p) = only {
            sql.push_str(" AND Projekt_ID = ?");
            params.push(Value::Int(p));
        }
        sql.push_str(" ORDER BY ID");
        let rows: Vec<Booking> = tx.query(&sql, &params).await?.iter().map(journal::booking_of).collect::<Result<_>>()?;
        let reversed: BTreeMap<i64, String> = rows.iter().filter_map(|b| Some((b.storno_von_id?, b.buchungsnr.clone()))).collect();
        for b in rows.iter().filter(|b| f.inside(b)) {
            let Some(pid) = b.projekt_id else { continue };
            let Some((revenue, exp)) = manual_line(&info, b) else { continue };
            let line = DocLine {
                art: ART_MANUAL,
                id: b.id,
                nummer: b.buchungsnr.clone(),
                datum: b.belegdatum,
                partner: b.text.clone(),
                status: b.belegart.clone(),
                buchungsfall: Some(b.buchungsfall.clone()),
                gruppe: None,
                zuordnung: "projekt",
                storno: reversed.get(&b.id).cloned().into_iter().collect(),
                erloese: decimal::fixed(revenue, Scale::Money),
                aufwand: decimal::fixed(exp.total(), Scale::Money),
                bezahlt: decimal::fixed(Decimal::ZERO, Scale::Money),
                offen: decimal::fixed(Decimal::ZERO, Scale::Money),
            };
            by.entry(pid).or_default().push(line, &exp);
        }
    }
    Ok((by, ambiguous))
}

/// Revenue and expense of a manual booking: each side on a revenue account
/// (credit +, debit −) or an expense account (debit +, credit −, grouped by
/// the booking case it serves); money, private and other accounts do not
/// count. None when neither side counts.
fn manual_line(info: &ChartInfo, b: &Booking) -> Option<(Decimal, Expenses)> {
    let c = b.kontenrahmen.as_str();
    let money = info.money(c);
    let mut revenue = Decimal::ZERO;
    let mut exp = Expenses::default();
    let mut any = false;
    for (k, debit) in [(&b.soll_konto, true), (&b.haben_konto, false)] {
        if money.contains(k) || info.is(c, k, PRIVATE_DEPOSIT) || info.is(c, k, PRIVATE_WITHDRAWAL) {
            continue;
        }
        match info.typ(c, k) {
            Some(INCOME) => {
                revenue += if debit { -b.betrag } else { b.betrag };
                any = true;
            }
            Some(EXPENSE) => {
                let group = info.cases_of(c, k).iter().map(|x| group_of(x)).find(|g| *g != OTHER).unwrap_or(OTHER);
                exp.add(group, if debit { b.betrag } else { -b.betrag });
                any = true;
            }
            _ => {}
        }
    }
    any.then_some((revenue, exp))
}

/// Result / revenue in percent, 1 decimal; None without positive revenue.
fn margin(result: Decimal, revenue: Decimal) -> Option<Decimal> {
    (revenue > Decimal::ZERO).then(|| (result * Decimal::ONE_HUNDRED / revenue).round_dp(1))
}

/// `brutto` for a small business (the company valid today), else `netto`.
async fn basis(db: &Db) -> &'static str {
    match super::sales_company::current(db).await {
        Ok(Some(c)) if !c.kleinunternehmer => "netto",
        _ => "brutto",
    }
}

/// Names of the projects `ids`.
async fn names(db: &Db, ids: &[i64]) -> Result<BTreeMap<i64, String>> {
    let mut out = BTreeMap::new();
    if ids.is_empty() || !db.schema().await.has_table("projekt") {
        return Ok(out);
    }
    for chunk in ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let params: Vec<Value> = chunk.iter().map(|i| Value::Int(*i)).collect();
        for r in db.query(&format!("SELECT ID, Bezeichnung FROM projekt WHERE ID IN ({marks})"), &params).await? {
            if let Some(id) = r.int("id") {
                out.insert(id, text(&r, "bezeichnung"));
            }
        }
    }
    Ok(out)
}

fn row_of(id: i64, name: Option<String>, a: &Acc) -> ProjectRow {
    let aufwand = a.aufwand.total();
    let ergebnis = a.erloese - aufwand;
    let m = |d: Decimal| decimal::fixed(d, Scale::Money);
    ProjectRow {
        projekt_id: id,
        projekt: name,
        erloese: m(a.erloese),
        aufwand: m(aufwand),
        ergebnis: m(ergebnis),
        marge: margin(ergebnis, a.erloese),
        erloese_offen: m(a.erloese_offen),
        aufwand_offen: m(a.aufwand_offen),
        belege: a.belege.len(),
    }
}

/// The result of project `id` in the period.
pub async fn project(db: &Db, id: i64, f: &Filter) -> Result<ProjectResult> {
    let name = names(db, &[id]).await?.remove(&id);
    if name.is_none() && db.schema().await.has_table("projekt") {
        return Err(not_found(format!("Projekt {id} nicht gefunden")));
    }
    let (mut by, nicht_eindeutig) = collect(db, f, Some(id)).await?;
    let mut a = by.remove(&id).unwrap_or_default();
    a.belege.sort_by(|x, y| (x.art != ART_INVOICE, x.datum, x.id).cmp(&(y.art != ART_INVOICE, y.datum, y.id)));
    let r = row_of(id, name.clone(), &a);
    let m = |d: Decimal| decimal::fixed(d, Scale::Money);
    Ok(ProjectResult {
        projekt_id: id,
        projekt: name,
        von: f.von,
        bis: f.bis,
        basis: basis(db).await,
        erloese: r.erloese,
        aufwand: r.aufwand,
        aufwand_nach_art: a.aufwand.fixed(),
        ergebnis: r.ergebnis,
        marge: r.marge,
        erloese_bezahlt: m(a.erloese_bezahlt),
        erloese_offen: m(a.erloese_offen),
        aufwand_bezahlt: m(a.aufwand_bezahlt),
        aufwand_offen: m(a.aufwand_offen),
        belege: a.belege,
        nicht_eindeutig,
        hinweis: NOTE,
    })
}

/// Every project with documents in the period, sorted.
pub async fn overview(db: &Db, f: &Filter, s: &Sort) -> Result<Overview> {
    let (by, nicht_eindeutig) = collect(db, f, None).await?;
    let ids: Vec<i64> = by.keys().copied().collect();
    let mut n = names(db, &ids).await?;
    let mut projekte: Vec<ProjectRow> = by.iter().map(|(id, a)| row_of(*id, n.remove(id), a)).collect();
    let key = s.sort.as_deref().map(str::trim).filter(|k| !k.is_empty()).unwrap_or("ergebnis");
    let asc = s.aufsteigend.unwrap_or(key == "projekt");
    match key {
        "ergebnis" => projekte.sort_by(|a, b| a.ergebnis.cmp(&b.ergebnis)),
        "erloese" => projekte.sort_by(|a, b| a.erloese.cmp(&b.erloese)),
        "aufwand" => projekte.sort_by(|a, b| a.aufwand.cmp(&b.aufwand)),
        // without revenue (no margin) last when descending
        "marge" => projekte.sort_by(|a, b| a.marge.cmp(&b.marge)),
        "projekt" => projekte.sort_by(|a, b| {
            let k = |r: &ProjectRow| r.projekt.clone().unwrap_or_default().to_lowercase();
            k(a).cmp(&k(b)).then(a.projekt_id.cmp(&b.projekt_id))
        }),
        k => return Err(invalid(format!("Sortierung „{k}“ unbekannt: ergebnis, erloese, aufwand, marge oder projekt"))),
    }
    if !asc {
        projekte.reverse();
    }
    let mut total = Acc::default();
    for a in by.values() {
        total.erloese += a.erloese;
        total.erloese_offen += a.erloese_offen;
        total.aufwand_offen += a.aufwand_offen;
        let g = &a.aufwand;
        total.aufwand.material += g.material;
        total.aufwand.fremdleistung += g.fremdleistung;
        total.aufwand.werkzeug += g.werkzeug;
        total.aufwand.sonstige += g.sonstige;
    }
    let mut summe = row_of(0, None, &total);
    summe.belege = by.values().map(|a| a.belege.len()).sum();
    Ok(Overview { von: f.von, bis: f.bis, basis: basis(db).await, projekte, summe, nicht_eindeutig, hinweis: NOTE })
}

#[cfg(test)]
#[path = "projectresult_tests.rs"]
pub(crate) mod tests;
