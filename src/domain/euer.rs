// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Einnahmen-Überschuss-Rechnung (EÜR, § 4 Abs. 3 EStG) from the journal,
//! phase J3 of `docs/BUCHHALTUNG.md`. An internal evaluation – no tax
//! advice; the lines of the Anlage EÜR are assigned by name only and the tax
//! adviser checks them.
//!
//! Cash principle: what counts is the money that flowed in the period, on
//! the date of the booking.
//!
//! * A booking between a money account (bank, cash, PayPal of the booking's
//!   chart) and a revenue account is income, with an expense account an
//!   expense (e.g. a document paid at the release, bank fees).
//! * Money against receivables (a payment of an invoice) is income of the
//!   invoice's revenue accounts, split in proportion to its issue bookings
//!   (VAT under regular taxation included). Receivables count only once paid;
//!   a cash discount moves no money and does not count.
//! * Money against payables (a payment of an incoming document) is expense
//!   of the document's expense accounts, split likewise.
//! * Refunds (open points 10, 11, 14) are money the other way: a refund to a
//!   customer (receivables debited, money credited) reduces the income of the
//!   invoice's revenue accounts, a refund received from a supplier (money
//!   debited, payables credited) reduces the expense of the document's
//!   expense accounts – both in the month of the refund, split like a
//!   payment. A supplier's credit note itself (payables to expense) moves no
//!   money and does not count; its refund reduces the expense of the credit
//!   note's expense account.
//! * Expense against private deposits (paid privately, contribution in kind
//!   of an Einlagebeleg) is an expense on the date of the booking: no money of
//!   the business flows, but the owner paid for the business – the expense
//!   counts when it is booked (the release). Likewise revenue against private
//!   withdrawals (goods taken for private use) is income.
//! * Money against a tax account (input tax of a document paid at the
//!   release, VAT paid to the tax office) is an expense.
//! * Two revenue or two expense accounts against each other (a correction)
//!   move the amount between them.
//! * Not counted (listed under `nicht_erfasst`): private deposits and
//!   withdrawals of money, money in transit between bank, cash and PayPal,
//!   and money against any other account (no type income/expense).
//! * Reversals (`Storno`, `Zahlungsstorno`) count with the opposite sign in
//!   the period of their own date.
//! * Goods received not invoiced (v43, `domain::we_re`): the receipt
//!   (`wareneingang` an WE/RE) moves no money and does not count. A document
//!   that cleared receipts booked WE/RE an Verbindlichkeiten (or money, or
//!   private deposits); that part counts as expense of the `wareneingang`
//!   account of the chart when it is paid – like any other expense of the
//!   document (Steuerberater prüft).
//! * Fixed assets (v47, `domain::fixedassets`): buying one is no expense –
//!   money against the asset account (paid at the release, or the payment of
//!   its payables) is listed under `nicht_erfasst` (`anlage`). The
//!   depreciation (AfA expense against the asset account) is an expense on
//!   the date of its booking, its reversal reduces it (Steuerberater prüft).
//! * Prepayments (Vorkasse, v49, `domain::prepayment`): the payment
//!   (Geleistete Anzahlungen an Bank, Kasse, PayPal or Privateinlagen) is the
//!   outflow – an expense in the month of the payment, split on the expense
//!   accounts of the documents that used it **by the end of the report
//!   period** (a fixed asset's part: listed under `nicht_erfasst`); the part
//!   not used by then on the prepayment account itself with a warning. A
//!   use booked later (next year) changes no report of an earlier period, a
//!   locked year's figures stay. A prepayment flagged as paid for a fixed
//!   asset is no expense at all (`nicht_erfasst`, `anlage`; the
//!   depreciation is). Its reversal reduces it in its own month, split like
//!   the uses valid on that day. The release of the document and the
//!   reclassification (Verbindlichkeiten an Geleistete Anzahlungen) move no
//!   money and do not count – so a prepaid document counts once, in the
//!   month of the payment (Steuerberater prüft).

use super::journal::{self, Booking};
use super::we_re;
use super::ledger::{ChartInfo, EXPENSE, INCOME, NOT_ADVICE, PAYABLES, PRIVATE_DEPOSIT, PRIVATE_WITHDRAWAL};
use super::invalid;
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Tx, Value};
use anyhow::Result;
use chrono::{Datelike, Months, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Name of the group of accounts without an EÜR line.
pub const NO_LINE: &str = "Ohne Zuordnung zu einer Zeile der Anlage EÜR";

/// Note on the lines of the Anlage EÜR.
pub const LINE_NOTE: &str = "Zuordnung zu den Zeilen der Anlage EÜR nur nach Bezeichnung, ohne Zeilennummer – Steuerberater prüft";

/// Tax accounts: money paid on them (input tax of a document paid at the
/// release, VAT to the tax office) is an expense, a refund reduces it.
const TAX_CASES: &[&str] = &["vorsteuer_19", "vorsteuer_7", "umsatzsteuer_19", "umsatzsteuer_7"];

pub const IN: &str = "einnahme";
pub const OUT: &str = "ausgabe";

/// Filter: a year (default the running one) or a range.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Filter {
    pub jahr: Option<i32>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
}

/// An account in the EÜR.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Line {
    /// einnahme | ausgabe
    pub art: &'static str,
    pub kontenrahmen: String,
    pub konto: String,
    pub bezeichnung: Option<String>,
    pub euer_zeile: Option<String>,
    pub betrag: Decimal,
    /// per month (`JJJJ-MM`), only months with an amount
    pub monate: BTreeMap<String, Decimal>,
}

/// Sum of a line of the Anlage EÜR.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LineSum {
    pub art: &'static str,
    pub zeile: String,
    pub betrag: Decimal,
}

/// One month.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Month {
    pub periode: String,
    pub einnahmen: Decimal,
    pub ausgaben: Decimal,
    pub ergebnis: Decimal,
}

/// Money flows that are no income or expense.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Neutral {
    /// privat | geldtransit | anlage (buying a fixed asset) | sonstige
    pub art: &'static str,
    pub kontenrahmen: String,
    /// the account the money came from or went to
    pub konto: String,
    pub bezeichnung: Option<String>,
    /// into the business +, out −
    pub betrag: Decimal,
    pub buchungen: usize,
}

/// The EÜR of a period.
#[derive(Debug, Clone, Serialize)]
pub struct Euer {
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub hinweis: &'static str,
    pub zeilen_hinweis: &'static str,
    pub einnahmen: Vec<Line>,
    pub ausgaben: Vec<Line>,
    pub summe_einnahmen: Decimal,
    pub summe_ausgaben: Decimal,
    /// Überschuss (negative: loss)
    pub ergebnis: Decimal,
    pub monate: Vec<Month>,
    pub zeilen: Vec<LineSum>,
    pub nicht_erfasst: Vec<Neutral>,
    pub warnungen: Vec<String>,
}

fn m2(d: Decimal) -> Decimal {
    decimal::fixed(d, Scale::Money)
}

/// Splits `amount` in proportion to `parts` (cent-exact: the last part takes
/// the rest). None when the parts sum to 0.
pub(crate) fn split(amount: Decimal, parts: &[(String, Decimal)]) -> Option<Vec<(String, Decimal)>> {
    let total: Decimal = parts.iter().map(|p| p.1).sum();
    if total.is_zero() || parts.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    let mut given = Decimal::ZERO;
    for (i, (k, v)) in parts.iter().enumerate() {
        let share = if i + 1 == parts.len() { amount - given } else { (amount * *v / total).round_dp(2) };
        given += share;
        out.push((k.clone(), share));
    }
    Some(out)
}

#[derive(Default)]
struct Acc {
    /// (art, chart, account) → month → amount
    pl: BTreeMap<(&'static str, String, String), BTreeMap<String, Decimal>>,
    /// (art, chart, account) → (amount, bookings)
    neutral: BTreeMap<(&'static str, String, String), (Decimal, usize)>,
}

impl Acc {
    fn add(&mut self, art: &'static str, chart: &str, konto: &str, month: &str, v: Decimal) {
        *self.pl.entry((art, chart.to_string(), konto.to_string())).or_default().entry(month.to_string()).or_default() += v;
    }
    fn neutral(&mut self, art: &'static str, chart: &str, konto: &str, v: Decimal) {
        let e = self.neutral.entry((art, chart.to_string(), konto.to_string())).or_default();
        e.0 += v;
        e.1 += 1;
    }
}

/// The issue bookings of invoices and the release bookings of incoming
/// documents as parts for splitting payments: (invoice id → (account,
/// amount)), (document id → (account, amount)).
type Parts = HashMap<i64, Vec<(String, Decimal)>>;

/// The asset accounts (chart, account) the journal has booked releases of
/// fixed assets on (also after the mapping changed).
type AssetAccounts = HashSet<(String, String)>;

async fn parts(tx: &mut Tx, info: &ChartInfo) -> Result<(Parts, Parts, AssetAccounts)> {
    let incoming = journal::has_incoming(&tx.schema);
    let cond = if incoming { "(Rechnung_ID IS NOT NULL OR Eingangsbeleg_ID IS NOT NULL)" } else { "Rechnung_ID IS NOT NULL" };
    // a supplier's credit note (`Gutschrift`, payables to expense) is a negative part of its document
    let sql = format!("{} WHERE Belegart IN ('Rechnung', 'Gutschrift') AND Storno_Von_ID IS NULL AND {cond} ORDER BY ID", journal::select_for(tx.backend, &tx.schema));
    let (mut inv, mut doc): (Parts, Parts) = (HashMap::new(), HashMap::new());
    let mut assets = AssetAccounts::new();
    for r in tx.query(&sql, &[]).await? {
        let b = journal::booking_of(&r)?;
        let c = &b.kontenrahmen;
        if b.buchungsfall == super::fixedassets::ASSET_CASE && b.belegart == journal::KIND_INVOICE {
            assets.insert((c.clone(), b.soll_konto.clone()));
        }
        if let Some(e) = b.eingangsbeleg_id {
            if info.is(c, &b.haben_konto, PAYABLES) {
                doc.entry(e).or_default().push((goods_of(info, c, &b.soll_konto), b.betrag));
            } else if info.is(c, &b.soll_konto, PAYABLES) {
                doc.entry(e).or_default().push((goods_of(info, c, &b.haben_konto), -b.betrag));
            }
        } else if b.belegart == journal::KIND_CREDIT {
            continue;
        } else if let Some(i) = b.rechnung_id {
            if info.is(c, &b.soll_konto, journal::RECEIVABLES) {
                inv.entry(i).or_default().push((b.haben_konto.clone(), b.betrag));
            } else if info.is(c, &b.haben_konto, journal::RECEIVABLES) {
                inv.entry(i).or_default().push((b.soll_konto.clone(), -b.betrag));
            }
        }
    }
    Ok((inv, doc, assets))
}

/// An asset account: mapped to `anlage` or booked by the release of a fixed asset.
fn asset(info: &ChartInfo, assets: &AssetAccounts, c: &str, k: &str) -> bool {
    info.is(c, k, super::fixedassets::ASSET_CASE) || assets.contains(&(c.to_string(), k.to_string()))
}

/// WE/RE clearing account (v43): an expense of the goods account once paid.
fn clearing(info: &ChartInfo, c: &str, k: &str) -> bool {
    info.is(c, k, we_re::CASE) && info.case(c, we_re::GOODS).is_some()
}

/// The account an expense on `k` counts on: the goods account for the WE/RE
/// clearing account, else `k`.
fn goods_of(info: &ChartInfo, c: &str, k: &str) -> String {
    match clearing(info, c, k) {
        true => info.case(c, we_re::GOODS).unwrap_or(k).to_string(),
        false => k.to_string(),
    }
}

fn private(info: &ChartInfo, c: &str, k: &str) -> bool {
    info.is(c, k, PRIVATE_DEPOSIT) || info.is(c, k, PRIVATE_WITHDRAWAL)
}

/// Prepayment bookings (v49) → asset flag and uses.
type Prepaid = HashMap<i64, super::prepayment::EuerPrepaid>;

/// A prepayment or its reversal (v49): an expense in its own month, split
/// on the expense accounts of the documents that used it by `bis` (the end
/// of the report period; a reversal in a later year: as the payment was
/// counted at the end of its year), the rest on the prepayment account; a
/// fixed asset's prepayment no expense.
#[allow(clippy::too_many_arguments)]
fn take_prepayment(acc: &mut Acc, info: &ChartInfo, doc: &Parts, assets: &AssetAccounts, b: &Booking, pre: &super::prepayment::EuerPrepaid, bis: NaiveDate, warn: &mut Vec<String>) {
    let c = b.kontenrahmen.as_str();
    let month = b.periode.as_str();
    // the prepayment debits the prepayment account, its reversal credits it
    let (konto, out, sign) = match b.storno_von_id {
        None => (&b.soll_konto, b.betrag, Decimal::ONE),
        Some(_) => (&b.haben_konto, -b.betrag, -Decimal::ONE),
    };
    if pre.anlage {
        acc.neutral("anlage", c, konto, -out);
        return;
    }
    let on = match (b.storno_von_id, b.belegdatum) {
        (Some(_), Some(d)) => pre.reversal_asof(d, bis),
        _ => bis,
    };
    let mut rest = out;
    for u in pre.valid_on(on) {
        let share = u.betrag * sign;
        match doc.get(&u.doc).and_then(|p| split(share, p)) {
            Some(s) => {
                rest -= share;
                s.iter().for_each(|(k, v)| match asset(info, assets, c, k) {
                    true => acc.neutral("anlage", c, k, -*v),
                    false => acc.add(OUT, c, k, month, *v),
                });
            }
            None => warn.push(format!("Buchung {}: Vorkasse mit Beleg ohne Freigabebuchung verrechnet – auf dem Anzahlungskonto gezählt", b.buchungsnr)),
        }
    }
    if !rest.is_zero() {
        acc.add(OUT, c, konto, month, rest);
        warn.push(format!(
            "Buchung {}: Vorkasse ({}) bis {} nicht mit einem Beleg verrechnet – als Ausgabe auf dem Anzahlungskonto gezählt; eine spätere Verrechnung ändert diesen Zeitraum nicht (Steuerberater prüft)",
            b.buchungsnr,
            journal::money(rest.abs()),
            super::einvoice::de_date(on)
        ));
    }
}

/// Books one journal row into the EÜR.
#[allow(clippy::too_many_arguments)]
fn take(acc: &mut Acc, info: &ChartInfo, inv: &Parts, doc: &Parts, assets: &AssetAccounts, pre: &Prepaid, bis: NaiveDate, b: &Booking, warn: &mut Vec<String>) {
    let c = b.kontenrahmen.as_str();
    let month = b.periode.as_str();
    // a prepayment (Vorkasse) or its reversal; not its fee (an expense of its own)
    if b.buchungsfall != journal::BANK_FEES {
        if let Some(p) = pre.get(&b.id).or_else(|| b.storno_von_id.and_then(|s| pre.get(&s))) {
            return take_prepayment(acc, info, doc, assets, b, p, bis, warn);
        }
    }
    let money = info.money(c);
    let (sf, hf) = (money.contains(&b.soll_konto), money.contains(&b.haben_konto));
    match (sf, hf) {
        (true, true) => acc.neutral("geldtransit", c, &b.haben_konto, -b.betrag),
        (true, false) | (false, true) => {
            let (other, inflow) = if sf { (&b.haben_konto, b.betrag) } else { (&b.soll_konto, -b.betrag) };
            if private(info, c, other) {
                acc.neutral("privat", c, other, inflow);
            } else if asset(info, assets, c, other) {
                // a fixed asset paid at the release: no expense (its depreciation is)
                acc.neutral("anlage", c, other, inflow);
            } else if info.is(c, other, journal::RECEIVABLES) {
                match b.rechnung_id.and_then(|i| inv.get(&i)).and_then(|p| split(inflow, p)) {
                    Some(s) => s.iter().for_each(|(k, v)| acc.add(IN, c, k, month, *v)),
                    None => {
                        acc.neutral("sonstige", c, other, inflow);
                        warn.push(format!("Buchung {}: Zahlung auf Forderungen ohne gebuchte Rechnung – nicht als Einnahme gezählt", b.buchungsnr));
                    }
                }
            } else if info.is(c, other, PAYABLES) {
                match b.eingangsbeleg_id.and_then(|i| doc.get(&i)).and_then(|p| split(-inflow, p)) {
                    Some(s) => s.iter().for_each(|(k, v)| match asset(info, assets, c, k) {
                        // the payment of a fixed asset: no expense
                        true => acc.neutral("anlage", c, k, -*v),
                        false => acc.add(OUT, c, k, month, *v),
                    }),
                    None => {
                        acc.neutral("sonstige", c, other, inflow);
                        warn.push(format!("Buchung {}: Zahlung auf Verbindlichkeiten ohne freigegebenen Beleg – nicht als Ausgabe gezählt", b.buchungsnr));
                    }
                }
            } else if clearing(info, c, other) {
                // a document paid at release that cleared receipts (WE/RE an Bank …)
                acc.add(OUT, c, &goods_of(info, c, other), month, -inflow);
            } else if TAX_CASES.iter().any(|t| info.is(c, other, t)) {
                // input tax paid, VAT paid to (or refunded by) the tax office
                acc.add(OUT, c, other, month, -inflow);
            } else {
                match info.typ(c, other) {
                    Some(INCOME) => acc.add(IN, c, other, month, inflow),
                    Some(EXPENSE) => acc.add(OUT, c, other, month, -inflow),
                    _ => acc.neutral("sonstige", c, other, inflow),
                }
            }
        }
        (false, false) => {
            let (s, h) = (&b.soll_konto, &b.haben_konto);
            let (ts, th) = (info.typ(c, s), info.typ(c, h));
            let (ps, ph) = (private(info, c, s), private(info, c, h));
            // paid privately / contributed: the P&L side counts as booked
            let pl = |t: Option<&str>| matches!(t, Some(INCOME) | Some(EXPENSE));
            let mut book = |k: &str, t: Option<&'static str>, debit: bool| match t {
                Some(EXPENSE) => acc.add(OUT, c, k, month, if debit { b.betrag } else { -b.betrag }),
                Some(INCOME) => acc.add(IN, c, k, month, if debit { -b.betrag } else { b.betrag }),
                _ => {}
            };
            if ph && pl(ts) {
                book(s, ts, true);
            } else if ps && pl(th) {
                book(h, th, false);
            } else if ph && clearing(info, c, s) {
                // paid privately, clearing receipts (WE/RE an Privateinlagen)
                book(&goods_of(info, c, s), Some(EXPENSE), true);
            } else if ps && clearing(info, c, h) {
                book(&goods_of(info, c, h), Some(EXPENSE), false);
            } else if pl(ts) && pl(th) {
                book(s, ts, true);
                book(h, th, false);
            } else if pl(ts) && asset(info, assets, c, h) {
                // depreciation (AfA an Anlagekonto) is an expense when booked
                book(s, ts, true);
            } else if asset(info, assets, c, s) && pl(th) {
                // its reversal
                book(h, th, false);
            }
        }
    }
}

/// The range of the filter: `von`/`bis`, else the year (default this year).
fn range(f: &Filter) -> Result<(NaiveDate, NaiveDate)> {
    let y = f.jahr.unwrap_or_else(|| super::today().year());
    let von = f.von.or_else(|| NaiveDate::from_ymd_opt(y, 1, 1)).ok_or_else(|| invalid(format!("Jahr {y} ungültig")))?;
    let bis = f.bis.or_else(|| NaiveDate::from_ymd_opt(von.year(), 12, 31)).unwrap_or(von);
    if von > bis {
        return Err(invalid("Zeitraum: von liegt nach bis"));
    }
    if (bis - von).num_days() > 366 * 10 {
        return Err(invalid("Zeitraum höchstens zehn Jahre"));
    }
    Ok((von, bis))
}

/// The EÜR of the filter's period.
pub async fn report(db: &Db, f: &Filter) -> Result<Euer> {
    let (von, bis) = range(f)?;
    let mut months = Vec::new();
    let mut d = NaiveDate::from_ymd_opt(von.year(), von.month(), 1).unwrap_or(von);
    while d <= bis {
        months.push(journal::period(d));
        d = d + Months::new(1);
    }
    let zero = m2(Decimal::ZERO);
    let mut out = Euer {
        von,
        bis,
        hinweis: NOT_ADVICE,
        zeilen_hinweis: LINE_NOTE,
        einnahmen: vec![],
        ausgaben: vec![],
        summe_einnahmen: zero,
        summe_ausgaben: zero,
        ergebnis: zero,
        monate: months.iter().map(|p| Month { periode: p.clone(), einnahmen: zero, ausgaben: zero, ergebnis: zero }).collect(),
        zeilen: vec![],
        nicht_erfasst: vec![],
        warnungen: vec![],
    };
    if !journal::available(&*db.schema().await) {
        return Ok(out);
    }
    let mut tx = db.begin_read().await?;
    let info = ChartInfo::load(&mut tx).await?;
    let (inv, doc, assets) = parts(&mut tx, &info).await?;
    let pre = super::prepayment::bookings_for_euer(&mut tx).await?;
    let sql = format!("{} WHERE Belegdatum >= ? AND Belegdatum <= ? ORDER BY Belegdatum, ID", journal::select_for(tx.backend, &tx.schema));
    let rows = tx.query(&sql, &[Value::Date(von), Value::Date(bis)]).await?;
    let mut acc = Acc::default();
    for r in rows {
        let b = journal::booking_of(&r)?;
        take(&mut acc, &info, &inv, &doc, &assets, &pre, bis, &b, &mut out.warnungen);
    }
    let mut lines: BTreeMap<(&'static str, String), Decimal> = BTreeMap::new();
    for ((art, chart, konto), per) in acc.pl {
        let betrag: Decimal = per.values().sum();
        let per: BTreeMap<String, Decimal> = per.into_iter().filter(|(_, v)| !v.is_zero()).map(|(k, v)| (k, m2(v))).collect();
        if betrag.is_zero() && per.is_empty() {
            continue;
        }
        for (p, v) in &per {
            if let Some(m) = out.monate.iter_mut().find(|m| &m.periode == p) {
                if art == IN {
                    m.einnahmen += *v
                } else {
                    m.ausgaben += *v
                }
            }
        }
        let zeile = info.euer_line(&chart, &konto);
        *lines.entry((art, zeile.clone().unwrap_or_else(|| NO_LINE.to_string()))).or_default() += betrag;
        let line = Line { art, bezeichnung: info.name(&chart, &konto), euer_zeile: zeile, betrag: m2(betrag), monate: per, kontenrahmen: chart, konto };
        if art == IN {
            out.einnahmen.push(line)
        } else {
            out.ausgaben.push(line)
        }
    }
    out.summe_einnahmen = m2(out.einnahmen.iter().map(|l| l.betrag).sum());
    out.summe_ausgaben = m2(out.ausgaben.iter().map(|l| l.betrag).sum());
    out.ergebnis = m2(out.summe_einnahmen - out.summe_ausgaben);
    for m in &mut out.monate {
        m.einnahmen = m2(m.einnahmen);
        m.ausgaben = m2(m.ausgaben);
        m.ergebnis = m2(m.einnahmen - m.ausgaben);
    }
    out.zeilen = lines.into_iter().map(|((art, zeile), v)| LineSum { art, zeile, betrag: m2(v) }).collect();
    for ((art, chart, konto), (v, n)) in acc.neutral {
        out.nicht_erfasst.push(Neutral { art, bezeichnung: info.name(&chart, &konto), betrag: m2(v), buchungen: n, kontenrahmen: chart, konto });
    }
    if out.nicht_erfasst.iter().any(|n| n.art == "sonstige") {
        out.warnungen.push("Geldbewegungen gegen Konten ohne Typ Ertrag oder Aufwand sind nicht gezählt (siehe „nicht erfasst“) – Kontotyp prüfen".into());
    }
    if out.einnahmen.iter().chain(&out.ausgaben).any(|l| l.euer_zeile.is_none()) {
        out.warnungen.push(format!("Nicht jedes Konto ist einer Zeile der Anlage EÜR zugeordnet ({NO_LINE})"));
    }
    Ok(out)
}

fn num(d: Decimal) -> String {
    format!("{:.2}", d.round_dp(2)).replace('.', ",")
}

/// The EÜR as CSV (`;`, decimal comma, UTF-8 with BOM): one row per account
/// with the months and the sum, then the sums and the lines of the Anlage EÜR.
pub fn csv(e: &Euer) -> String {
    use super::stockvalue::csv_text;
    let months: Vec<String> = e.monate.iter().map(|m| m.periode.clone()).collect();
    let mut out = String::from("\u{feff}");
    out.push_str(&format!(
        "# Einnahmen-Überschuss-Rechnung {} bis {}\r\n# {} – {}\r\n",
        super::einvoice::de_date(e.von),
        super::einvoice::de_date(e.bis),
        e.hinweis,
        e.zeilen_hinweis
    ));
    out.push_str(&format!("Art;Kontenrahmen;Konto;Bezeichnung;Zeile Anlage EÜR;{};Summe\r\n", months.join(";")));
    for l in e.einnahmen.iter().chain(&e.ausgaben) {
        let cells: Vec<String> = months.iter().map(|m| num(l.monate.get(m).copied().unwrap_or_default())).collect();
        out.push_str(&format!(
            "{};{};{};{};{};{};{}\r\n",
            if l.art == IN { "Einnahme" } else { "Ausgabe" },
            csv_text(&l.kontenrahmen),
            csv_text(&l.konto),
            csv_text(l.bezeichnung.as_deref().unwrap_or("")),
            csv_text(l.euer_zeile.as_deref().unwrap_or("")),
            cells.join(";"),
            num(l.betrag)
        ));
    }
    let row = |name: &str, f: &dyn Fn(&Month) -> Decimal, total: Decimal| {
        format!(";;;{name};;{};{}\r\n", e.monate.iter().map(|m| num(f(m))).collect::<Vec<_>>().join(";"), num(total))
    };
    out.push_str(&row("Summe Betriebseinnahmen", &|m| m.einnahmen, e.summe_einnahmen));
    out.push_str(&row("Summe Betriebsausgaben", &|m| m.ausgaben, e.summe_ausgaben));
    out.push_str(&row("Überschuss", &|m| m.ergebnis, e.ergebnis));
    out.push_str("\r\nZeile Anlage EÜR;Art;Betrag\r\n");
    for z in &e.zeilen {
        out.push_str(&format!("{};{};{}\r\n", csv_text(&z.zeile), if z.art == IN { "Einnahme" } else { "Ausgabe" }, num(z.betrag)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    #[test]
    fn split_is_cent_exact() {
        let p = vec![("8400".to_string(), d("100")), ("1776".to_string(), d("19"))];
        let s = split(d("59.50"), &p).unwrap();
        assert_eq!(s, vec![("8400".to_string(), d("50.00")), ("1776".to_string(), d("9.50"))]);
        let s = split(d("10.00"), &[("a".into(), d("1")), ("b".into(), d("1")), ("c".into(), d("1"))]).unwrap();
        assert_eq!(s.iter().map(|x| x.1).sum::<Decimal>(), d("10.00"));
        assert!(split(d("1"), &[("a".into(), d("0"))]).is_none());
    }
}
