// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Disposals of fixed assets (Anlagenabgänge, v51), see `docs/BUCHHALTUNG.md`,
//! "Anlagenabgänge". Table: `db::ddl_abgang`; the asset register:
//! `domain::fixedassets`.
//!
//! Kinds (Nutzer, 21.12.2026): **Verkauf**, **Verschrottung**,
//! **Verlust/Defekt** (unscheduled depreciation: theft, loss, defect) and
//! **Entnahme ins Privatvermögen** (with the Teilwert the user enters). Every
//! disposal writes off the book value (Restbuchwert) against the asset
//! account, sets the asset to `abgegangen` and records day, kind, amount and
//! the document. Always a preview first, booked only with confirm.
//!
//! * Depreciation first: an earlier year's AfA must be booked ("AfA
//!   buchen"), else refused. The AfA of the disposal year that is due
//!   (digital asset: the whole cost in the year of the asset booking) is
//!   booked with the disposal, on its day, as its own receipt – the preview
//!   says so. With the method `digital_1j` the book value is therefore
//!   mostly 0: the disposal is recorded without a write-off booking.
//! * Verkauf directly (no invoice, e.g. a private buyer with a receipt):
//!   Bank/Kasse/PayPal an `anlage_erloes`; plus `anlage_abgang` an
//!   Anlagekonto (book value). Verkauf by an outgoing invoice: a line
//!   naming the asset books its amount on `anlage_erloes` instead of the
//!   normal revenue (`journal::sync_invoice`), the issue performs the
//!   disposal (`by_invoice_tx`), the invoice's cancellation reverts it.
//! * Verschrottung: only `anlage_abgang` an Anlagekonto.
//! * Verlust/Defekt: `anlage_afaa` an Anlagekonto (außerplanmäßige
//!   Abschreibung), reason required; a compensation (insurance) is booked
//!   separately: Bank/Kasse/PayPal an `anlage_entschaedigung`.
//! * Entnahme: `privatentnahme` an `entnahme_gegenstand` with the Teilwert
//!   (Betriebseinnahme, small business without VAT) plus the write-off.
//! * The bookings of a direct disposal are own receipts sharing one
//!   document number (the first booking's number); reversing any of them
//!   in the journal (Storno) reverses all and sets the asset `aktiv` again,
//!   as does [`cancel`]. The AfA booked with the disposal stays (it is due
//!   anyway). An invoice's disposal is reversed only with the invoice.
//! * Regular taxation (VAT on the sale or withdrawal) is not built: refused.
//!
//! Tax facts (accounts, EÜR lines, Teilwert, AfaA): Steuerberater prüft.

use super::fixedassets::{self, Asset, Due, ACTIVE, CANCELLED, DISPOSED};
use super::incoming::{self, NewFile};
use super::invoice::{dcol, dec, dval, insert, lock_suffix, opt_int, opt_text, text};
use super::journal::{self, Accounts, Booking, Post, KIND_OWN};
use super::ledger::NOT_ADVICE;
use super::{conflict, invalid, not_found, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Row, RowExt, Tx, Value};
use anyhow::{anyhow, Result};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

pub use crate::db::ddl_abgang::TABLE;

/// Kinds of disposal (`Art`).
pub const SALE: &str = "verkauf";
pub const SCRAP: &str = "verschrottung";
pub const LOSS: &str = "verlust";
pub const WITHDRAWAL: &str = "entnahme";

/// The kinds with their German label.
pub const KINDS: &[(&str, &str)] = &[
    (SALE, "Verkauf"),
    (SCRAP, "Verschrottung"),
    (LOSS, "Verlust/Defekt (außerplanmäßige Abschreibung)"),
    (WITHDRAWAL, "Entnahme ins Privatvermögen"),
];

/// Booking cases of the disposals (v51).
pub const CASE_PROCEEDS: &str = "anlage_erloes";
pub const CASE_BOOK_VALUE: &str = "anlage_abgang";
pub const CASE_UNSCHEDULED: &str = "anlage_afaa";
pub const CASE_WITHDRAWAL: &str = "entnahme_gegenstand";
pub const CASE_COMPENSATION: &str = "anlage_entschaedigung";

/// `Konto` of a sale by invoice.
pub const RECEIVABLE: &str = "forderung";

/// Longest reason.
pub const REASON_MAX: usize = 500;

const NEEDS_V51: &str = "Anlagenabgänge fehlen (ElagER-Erweiterung v51): ElagER einmal mit beschreibbarer Datenbank starten";

/// What the preview says about the tax side.
pub const HINT: &str = "Konten, EÜR-Zeilen, Teilwert und außerplanmäßige Abschreibung: Steuerberater prüft";

/// The table exists (DDL v51).
pub fn available(schema: &crate::db::Schema) -> bool {
    fixedassets::available(schema) && schema.has_table(TABLE)
}

/// Invoice lines can name an asset (v51).
pub(crate) fn has_line_column(schema: &crate::db::Schema) -> bool {
    schema.has_col("elager_rechnungpos", "anlage_id")
}

fn require(schema: &crate::db::Schema) -> Result<()> {
    match available(schema) {
        true => Ok(()),
        false => Err(conflict(NEEDS_V51)),
    }
}

fn m2(d: Decimal) -> Decimal {
    decimal::fixed(d, Scale::Money)
}

/// The kind `art` (key and label).
pub fn kind(art: &str) -> Result<(&'static str, &'static str)> {
    let a = art.trim().to_lowercase();
    let a = match a.as_str() {
        "verlust/defekt" | "defekt" | "diebstahl" => LOSS,
        "entnahme ins privatvermögen" | "privatentnahme" => WITHDRAWAL,
        x => x,
    }
    .to_string();
    KINDS.iter().find(|k| k.0 == a).copied().ok_or_else(|| {
        invalid(format!("Abgangsart „{}“ gibt es nicht: verkauf, verschrottung, verlust (Verlust/Defekt) oder entnahme", art.trim()))
    })
}

/// A disposal as entered.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Input {
    /// verkauf | verschrottung | verlust | entnahme
    pub art: String,
    /// day of the disposal (default today; not in the future)
    pub am: Option<NaiveDate>,
    /// verkauf: proceeds; entnahme: the Teilwert
    pub betrag: Option<Decimal>,
    /// verlust: compensation received (insurance)
    pub entschaedigung: Option<Decimal>,
    /// verlust: day the compensation was received (default the day of the
    /// disposal; not before it, not in the future, not in a locked period)
    #[serde(default)]
    pub entschaedigung_am: Option<NaiveDate>,
    /// money account of a direct sale or a compensation: bank (default), kasse, paypal
    pub konto: Option<String>,
    /// own bank account (`elager_bankkonto`); default the standard account
    pub bankkonto_id: Option<i64>,
    /// reason (verlust: required – Diebstahl, Verlust, Defekt and a remark)
    pub grund: Option<String>,
}

/// One booking of a disposal.
#[derive(Debug, Clone, Serialize)]
pub struct PlannedBooking {
    pub soll_konto: String,
    pub haben_konto: String,
    pub betrag: Decimal,
    pub buchungsfall: String,
    pub text: String,
    /// after booking
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buchungsnr: Option<String>,
    /// booking day when it differs from the disposal's (a compensation received later)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub belegdatum: Option<NaiveDate>,
    #[serde(skip)]
    bankkonto_id: Option<i64>,
}

/// Preview or result of a disposal.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub anlage_id: i64,
    pub bezeichnung: String,
    pub art: &'static str,
    pub art_text: &'static str,
    pub am: NaiveDate,
    pub kontenrahmen: String,
    pub anschaffungskosten: Decimal,
    pub afa_bisher: Decimal,
    /// the AfA of the disposal year booked with the disposal
    pub afa_jahr: Option<i32>,
    pub afa: Option<PlannedBooking>,
    /// the book value written off
    pub restbuchwert: Decimal,
    /// proceeds (verkauf) or Teilwert (entnahme)
    pub betrag: Option<Decimal>,
    pub entschaedigung: Option<Decimal>,
    /// day of the compensation booking
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entschaedigung_am: Option<NaiveDate>,
    /// bank | kasse | paypal | forderung (by invoice)
    pub konto: Option<String>,
    pub grund: Option<String>,
    /// the bookings of the disposal (preview: what will be booked)
    pub buchungen: Vec<PlannedBooking>,
    pub hinweise: Vec<String>,
    pub hinweis: &'static str,
    pub steuer_hinweis: &'static str,
    /// after booking: the disposal row and the document number of its bookings
    #[serde(skip_serializing_if = "Option::is_none")]
    pub abgang_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub belegnr: Option<String>,
    #[serde(skip)]
    bankkonto_id: Option<i64>,
}

/// A disposal as stored (asset register).
#[derive(Debug, Clone, Serialize)]
pub struct Disposal {
    pub id: i64,
    pub anlage_id: i64,
    pub art: String,
    pub art_text: String,
    pub am: Option<NaiveDate>,
    pub betrag: Option<Decimal>,
    pub entschaedigung: Option<Decimal>,
    pub restbuchwert: Decimal,
    pub grund: Option<String>,
    pub konto: Option<String>,
    pub rechnung_id: Option<i64>,
    pub rechnung_nr: Option<String>,
    pub belegnr: Option<String>,
    /// journal rows: write-off, proceeds/withdrawal/compensation, AfA booked with it
    pub abgang_buchung_id: Option<i64>,
    pub gegen_buchung_id: Option<i64>,
    pub afa_buchung_id: Option<i64>,
    pub datei_name: Option<String>,
    pub erfasst_von: Option<String>,
    pub storno_am: Option<NaiveDate>,
    pub storno_von: Option<String>,
}

fn opt_dec(r: &Row, k: &str) -> Result<Option<Decimal>> {
    Ok(dec(r, k)?.map(m2))
}

fn disposal_of(r: &Row) -> Result<Disposal> {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let art = text(r, "art");
    let art_text = KINDS.iter().find(|k| k.0 == art).map(|k| k.1.to_string()).unwrap_or_else(|| art.clone());
    Ok(Disposal {
        id: r.int("id").ok_or_else(|| anyhow!("Abgang ohne ID"))?,
        anlage_id: r.int("anlage_id").unwrap_or_default(),
        art,
        art_text,
        am: super::invoice::date(r, "am"),
        betrag: opt_dec(r, "betrag")?,
        entschaedigung: opt_dec(r, "entschaedigung")?,
        restbuchwert: m2(dec(r, "restbuchwert")?.unwrap_or_default()),
        grund: t("grund"),
        konto: t("konto"),
        rechnung_id: r.int("rechnung_id"),
        rechnung_nr: t("rechnung_nr"),
        belegnr: t("belegnr"),
        abgang_buchung_id: r.int("abgang_buchung_id"),
        gegen_buchung_id: r.int("gegen_buchung_id"),
        afa_buchung_id: r.int("afa_buchung_id"),
        datei_name: t("datei_name"),
        erfasst_von: t("erfasst_von"),
        storno_am: super::invoice::date(r, "storno_am"),
        storno_von: t("storno_von"),
    })
}

fn select(b: crate::db::Backend) -> String {
    format!(
        "SELECT d.ID, d.Anlage_ID, d.Art, d.Am, {}, {}, {}, d.Grund, d.Konto, d.Rechnung_ID, r.Nummer AS rechnung_nr, d.Belegnr, d.Abgang_Buchung_ID, \
         d.Gegen_Buchung_ID, d.AfA_Buchung_ID, d.Datei_Name, \
         d.Erfasst_Von, d.Storno_Am, d.Storno_Von FROM {TABLE} d LEFT JOIN elager_rechnung r ON r.ID = d.Rechnung_ID",
        dcol(b, "d.Betrag"),
        dcol(b, "d.Entschaedigung"),
        dcol(b, "d.Restbuchwert")
    )
}

/// The disposals of all assets (reversed ones too), oldest first – for the register.
pub(crate) async fn all_tx(tx: &mut Tx) -> Result<Vec<Disposal>> {
    if !available(&tx.schema) {
        return Ok(vec![]);
    }
    let sql = format!("{} ORDER BY d.Anlage_ID, d.ID", select(tx.backend));
    tx.query(&sql, &[]).await?.iter().map(disposal_of).collect()
}

async fn one_tx(tx: &mut Tx, id: i64) -> Result<Disposal> {
    let sql = format!("{} WHERE d.ID = ?", select(tx.backend));
    let r = tx.query_one(&sql, &[Value::Int(id)]).await?.ok_or_else(|| not_found(format!("Anlagenabgang {id} nicht gefunden")))?;
    disposal_of(&r)
}

/// The file of a disposal (receipt, police report): (name, type, bytes).
pub async fn file(db: &Db, id: i64) -> Result<(String, String, Vec<u8>)> {
    require(&*db.schema().await)?;
    let mut tx = db.begin_read().await?;
    let r = tx
        .query_one(&format!("SELECT Datei, Datei_Name, Datei_Typ FROM {TABLE} WHERE ID = ?"), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Anlagenabgang {id} nicht gefunden")))?;
    let bytes = match r.get("datei") {
        Some(Value::Blob(b)) => b.clone(),
        Some(Value::Text(t)) => t.clone().into_bytes(),
        _ => return Err(not_found(format!("Anlagenabgang {id} hat keine Datei"))),
    };
    Ok((text(&r, "datei_name"), text(&r, "datei_typ"), bytes))
}

// ---------------------------------------------------------------------------
// Plan
// ---------------------------------------------------------------------------

fn positive(v: Option<Decimal>, what: &str) -> Result<Option<Decimal>> {
    match v.map(super::einvoice::round2) {
        None => Ok(None),
        Some(x) if x.is_sign_negative() && !x.is_zero() => Err(invalid(format!("{what} darf nicht negativ sein"))),
        Some(x) => Ok(Some(m2(x))),
    }
}

/// Where a disposal comes from.
#[derive(Clone, Copy)]
enum Source<'a> {
    /// the asset register (button "Abgang", REST, MCP)
    Direct,
    /// an issued invoice (its number)
    Invoice(&'a str),
}

/// The asset under lock (or not), with its depreciation.
///
/// Under lock the status is taken from a locking read: MySQL/MariaDB
/// (REPEATABLE READ) answer a plain read from the snapshot of the
/// transaction's first read, which may predate a disposal or AfA committed
/// while this transaction waited for the lock. The AfA rows and their
/// reversals are compared with a locking read too; a difference means the
/// asset changed meanwhile (refused, try again).
async fn asset_tx(tx: &mut Tx, id: i64, lock: bool) -> Result<Asset> {
    let mut current = None;
    if lock && tx.backend != crate::db::Backend::Sqlite {
        let suffix = lock_suffix(tx.backend);
        current = tx
            .query_one(&format!("SELECT Status, Abgang_Am FROM {} WHERE ID = ?{suffix}", fixedassets::TABLE), &[Value::Int(id)])
            .await?
            .map(|r| (text(&r, "status"), super::invoice::date(&r, "abgang_am")));
    }
    let mut a = fixedassets::assets_tx(tx, false, false).await?.into_iter().find(|a| a.id == id).ok_or_else(|| not_found(format!("Anlage {id} nicht gefunden")))?;
    if let Some((status, abgang_am)) = current {
        a.status = status;
        a.abgang_am = abgang_am;
    }
    if lock && tx.backend == crate::db::Backend::MySql {
        let suffix = lock_suffix(tx.backend);
        let afa: Vec<i64> = tx
            .query(&format!("SELECT Buchung_ID FROM {} WHERE Anlage_ID = ?{suffix}", fixedassets::AFA_TABLE), &[Value::Int(id)])
            .await?
            .iter()
            .filter_map(|r| r.int("buchung_id"))
            .collect();
        let mut reversed = 0usize;
        if !afa.is_empty() {
            let marks = afa.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
            let p: Vec<Value> = afa.iter().copied().map(Value::Int).collect();
            reversed = tx.query(&format!("SELECT ID FROM {} WHERE Storno_Von_ID IN ({marks}){suffix}", journal::TABLE), &p).await?.len();
        }
        if afa.len() != a.afa.len() || reversed != a.afa.iter().filter(|x| x.storniert).count() {
            return Err(conflict(format!("Anlage {} wurde gerade geändert (AfA) – bitte erneut versuchen", shown(&a))));
        }
    }
    Ok(a)
}

fn shown(a: &Asset) -> String {
    match &a.belegnr {
        Some(nr) => format!("{} ({nr})", a.bezeichnung),
        None => a.bezeichnung.clone(),
    }
}

/// The disposal of asset `id` without writing.
async fn plan_tx(tx: &mut Tx, id: i64, input: &Input, src: Source<'_>, lock: bool) -> Result<Plan> {
    require(&tx.schema)?;
    let a = asset_tx(tx, id, lock).await?;
    match a.status.as_str() {
        ACTIVE => {}
        DISPOSED => {
            return Err(conflict(format!(
                "Anlage {} ist schon abgegangen{} – zuerst den Abgang stornieren",
                shown(&a),
                a.abgang_am.map(|d| format!(" (am {})", super::einvoice::de_date(d))).unwrap_or_default()
            )))
        }
        CANCELLED => return Err(conflict(format!("Anlage {} ist storniert (Beleg storniert): kein Abgang möglich", shown(&a)))),
        s => return Err(conflict(format!("Anlage {} hat den Status „{s}“: kein Abgang möglich", shown(&a)))),
    }
    let (art, art_text) = kind(&input.art)?;
    let today = super::today();
    let am = input.am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Abgangsdatum {} liegt in der Zukunft", super::einvoice::de_date(am))));
    }
    if let Some(g) = a.buchungsdatum.or(a.anschaffungsdatum).filter(|g| am < *g) {
        return Err(invalid(format!("Abgangsdatum {} liegt vor der Buchung der Anlage am {}", super::einvoice::de_date(am), super::einvoice::de_date(g))));
    }
    // the user picks the day: refused in a locked period, not moved
    journal::check_open_period(tx, am).await?;

    let grund = input.grund.as_deref().map(str::trim).filter(|g| !g.is_empty()).map(str::to_string);
    if let Some(g) = &grund {
        if g.chars().count() > REASON_MAX {
            return Err(invalid(format!("Grund ist zu lang (höchstens {REASON_MAX} Zeichen)")));
        }
        if g.chars().any(char::is_control) {
            return Err(invalid("Grund: keine Zeilenumbrüche oder Steuerzeichen"));
        }
    }
    let betrag = positive(input.betrag, "Betrag")?;
    let entschaedigung = positive(input.entschaedigung, "Entschädigung")?.filter(|e| !e.is_zero());
    let money_wanted = match (art, src) {
        (SALE, Source::Direct) => {
            if !betrag.is_some_and(|b| b > Decimal::ZERO) {
                return Err(invalid("Verkauf: Erlös fehlt (Betrag größer 0) – ohne Erlös „Verschrottung“ oder „Entnahme“ wählen"));
            }
            true
        }
        (SALE, Source::Invoice(..)) => false,
        (SCRAP, _) => {
            if betrag.is_some_and(|b| !b.is_zero()) {
                return Err(invalid("Verschrottung bucht keinen Erlös – einen Schrotterlös als Verkauf erfassen"));
            }
            false
        }
        (LOSS, _) => {
            if grund.is_none() {
                return Err(invalid("Verlust/Defekt: Grund fehlt (Diebstahl, Verlust oder Defekt und eine Bemerkung)"));
            }
            if betrag.is_some_and(|b| !b.is_zero()) {
                return Err(invalid("Verlust/Defekt: eine Versicherungsleistung als Entschädigung eintragen, nicht als Betrag"));
            }
            entschaedigung.is_some()
        }
        (WITHDRAWAL, _) => {
            if betrag.is_none() {
                return Err(invalid("Entnahme: Teilwert fehlt (Betrag; 0 für ein wertloses Gut)"));
            }
            false
        }
        _ => unreachable!("kind() checked"),
    };
    if entschaedigung.is_some() && art != LOSS {
        return Err(invalid("Eine Entschädigung gibt es nur bei Verlust/Defekt"));
    }
    // the compensation is booked on the day it is received
    let entschaedigung_am = match (entschaedigung, input.entschaedigung_am) {
        (None, Some(_)) => return Err(invalid("Datum der Entschädigung nur mit einer Entschädigung angeben")),
        (None, None) => None,
        (Some(_), None) => Some(am),
        (Some(_), Some(e)) => {
            if e < am {
                return Err(invalid(format!(
                    "Datum der Entschädigung {} liegt vor dem Abgang am {}",
                    super::einvoice::de_date(e),
                    super::einvoice::de_date(am)
                )));
            }
            if e > today {
                return Err(invalid(format!("Datum der Entschädigung {} liegt in der Zukunft", super::einvoice::de_date(e))));
            }
            if e != am {
                journal::check_open_period(tx, e).await?;
            }
            Some(e)
        }
    };
    if !money_wanted && (input.konto.as_deref().is_some_and(|k| !k.trim().is_empty()) || input.bankkonto_id.is_some()) && matches!(src, Source::Direct) {
        return Err(invalid(match art {
            LOSS => "Zahlungskonto nur mit einer Entschädigung angeben",
            _ => "Zahlungskonto nur beim Verkauf (oder einer Entschädigung) angeben",
        }));
    }
    let (konto, bankkonto_id) = match src {
        Source::Invoice(..) => (Some(RECEIVABLE.to_string()), None),
        Source::Direct if money_wanted => {
            let own = journal::payment_account(input.konto.as_deref())?;
            if own != journal::BANK && input.bankkonto_id.is_some() {
                return Err(invalid("Bankkonto nur bei Zahlung auf die Bank angeben"));
            }
            let bk = if own == journal::BANK { journal::own_bank_account(tx, input.bankkonto_id).await? } else { None };
            (Some(own.to_string()), bk)
        }
        Source::Direct => (None, None),
    };
    // small business only: VAT on a sale or withdrawal is not built
    let company = super::sales_company::valid_on_tx(tx, am, false).await?.ok_or_else(|| super::sales_company::none_on(am))?;
    let taxable = betrag.is_some_and(|b| b > Decimal::ZERO) && matches!(art, SALE | WITHDRAWAL);
    if taxable && !company.kleinunternehmer {
        return Err(invalid(
            "Regelbesteuerung: Umsatzsteuer auf Anlagenverkauf und Entnahme bucht ElagER noch nicht – nur als Kleinunternehmer (§ 19 UStG) möglich; Steuerberater fragen",
        ));
    }

    let acc = Accounts::of_chart(tx, &a.kontenrahmen).await?;
    if let Source::Invoice(nr) = src {
        // the invoice books its revenue in the company's chart of the day, the write-off in the asset's
        let chart = Accounts::on(tx, am).await?.chart;
        if chart != a.kontenrahmen {
            return Err(invalid(format!(
                "Rechnung {nr}: Anlage {} ist im Kontenrahmen {} gebucht, die Rechnung am {} im {} – Verkauf über die Rechnung nicht möglich; den Abgang direkt buchen (Anlagenverzeichnis → Abgang) und die Rechnungsposition ohne Anlagegut stellen",
                shown(&a),
                a.kontenrahmen,
                super::einvoice::de_date(am),
                chart
            )));
        }
    }
    let mut hinweise = Vec::new();
    // the depreciation: earlier years must be booked, the disposal year's goes with it
    let (afa_jahr, afa) = match fixedassets::due_tx(tx, &a, am.year(), am).await? {
        Due::Nothing => (None, None),
        Due::Note(n) => return Err(conflict(format!("Abgang nicht möglich: {n}"))),
        Due::Book(x, note) => {
            hinweise.extend(note);
            hinweise.push(format!(
                "Die AfA {} ({}) ist noch nicht gebucht: sie wird mit dem Abgang am {} gebucht (digitales Wirtschaftsgut: volle AfA im Jahr der Anschaffung, nicht zeitanteilig; Steuerberater prüft)",
                am.year(),
                journal::money(x),
                super::einvoice::de_date(am)
            ));
            let b = PlannedBooking {
                soll_konto: acc.get(fixedassets::AFA_CASE)?,
                haben_konto: a.konto.clone(),
                betrag: m2(x),
                buchungsfall: fixedassets::AFA_CASE.into(),
                text: format!("AfA {} {} (Abgang)", am.year(), a.bezeichnung),
                buchungsnr: None,
                belegdatum: None,
                bankkonto_id: None,
            };
            (Some(am.year()), Some(b))
        }
    };
    let rbw = m2(a.restbuchwert - afa.as_ref().map(|b| b.betrag).unwrap_or_default());
    if rbw < Decimal::ZERO {
        return Err(anyhow!("Anlage {}: Restbuchwert negativ ({rbw}) – AfA-Buchungen prüfen", shown(&a)));
    }
    let mut buchungen = Vec::new();
    let mut add = |soll: String, haben: String, betrag: Decimal, case: &str, text: String, bk: Option<i64>| {
        buchungen.push(PlannedBooking { soll_konto: soll, haben_konto: haben, betrag: m2(betrag), buchungsfall: case.into(), text, buchungsnr: None, belegdatum: None, bankkonto_id: bk });
    };
    let money = |own: &Option<String>| -> Result<String> { acc.payment(own.as_deref().unwrap_or(journal::BANK), bankkonto_id) };
    match art {
        SALE => {
            if let (Source::Direct, Some(b)) = (src, betrag) {
                add(money(&konto)?, acc.get(CASE_PROCEEDS)?, b, CASE_PROCEEDS, format!("Anlagenverkauf {}", a.bezeichnung), bankkonto_id);
            }
            if rbw > Decimal::ZERO {
                add(acc.get(CASE_BOOK_VALUE)?, a.konto.clone(), rbw, CASE_BOOK_VALUE, format!("Restbuchwert Verkauf {}", a.bezeichnung), None);
            }
        }
        SCRAP => {
            if rbw > Decimal::ZERO {
                add(acc.get(CASE_BOOK_VALUE)?, a.konto.clone(), rbw, CASE_BOOK_VALUE, format!("Restbuchwert Verschrottung {}", a.bezeichnung), None);
            }
        }
        LOSS => {
            if rbw > Decimal::ZERO {
                add(acc.get(CASE_UNSCHEDULED)?, a.konto.clone(), rbw, CASE_UNSCHEDULED, format!("AfaA {}", a.bezeichnung), None);
            }
            if let Some(e) = entschaedigung {
                add(money(&konto)?, acc.get(CASE_COMPENSATION)?, e, CASE_COMPENSATION, format!("Entschädigung {}", a.bezeichnung), bankkonto_id);
                if let (Some(last), Some(day)) = (buchungen.last_mut(), entschaedigung_am.filter(|d| *d != am)) {
                    last.belegdatum = Some(day);
                }
            }
        }
        WITHDRAWAL => {
            if let Some(b) = betrag.filter(|b| *b > Decimal::ZERO) {
                add(acc.get(super::ledger::PRIVATE_WITHDRAWAL)?, acc.get(CASE_WITHDRAWAL)?, b, CASE_WITHDRAWAL, format!("Entnahme {}", a.bezeichnung), None);
            } else {
                hinweise.push("Teilwert 0 €: keine Entnahmebuchung".into());
            }
            if rbw > Decimal::ZERO {
                add(acc.get(CASE_BOOK_VALUE)?, a.konto.clone(), rbw, CASE_BOOK_VALUE, format!("Restbuchwert Entnahme {}", a.bezeichnung), None);
            }
        }
        _ => unreachable!("kind() checked"),
    }
    if rbw.is_zero() {
        hinweise.push("Restbuchwert 0 € (voll abgeschrieben): kein Abschreibungsbetrag – der Abgang wird nur vermerkt".into());
    }
    if let Source::Invoice(nr) = src {
        hinweise.push(format!("Erlös über die Rechnung {nr} (Erlöse aus Anlagenverkäufen statt Umsatzerlöse)"));
    }
    if company.kleinunternehmer && taxable {
        hinweise.push("Kleinunternehmer (§ 19 UStG): ohne Umsatzsteuer".into());
    }
    Ok(Plan {
        anlage_id: a.id,
        bezeichnung: a.bezeichnung.clone(),
        art,
        art_text,
        am,
        kontenrahmen: a.kontenrahmen.clone(),
        anschaffungskosten: a.anschaffungskosten,
        afa_bisher: a.afa_bisher,
        afa_jahr,
        afa,
        restbuchwert: rbw,
        betrag,
        entschaedigung,
        entschaedigung_am,
        konto,
        grund,
        buchungen,
        hinweise,
        hinweis: NOT_ADVICE,
        steuer_hinweis: HINT,
        abgang_id: None,
        belegnr: None,
        bankkonto_id,
    })
}

/// What disposing of asset `id` would book (nothing written).
pub async fn preview(db: &Db, id: i64, input: &Input) -> Result<Plan> {
    let mut tx = db.begin_read().await?;
    plan_tx(&mut tx, id, input, Source::Direct, false).await
}

/// Writes plan `p`: the AfA of the year, the bookings (own receipts, one
/// document number: `belegnr`, else the first booking's), the disposal row,
/// the asset `abgegangen`.
async fn write_tx(tx: &mut Tx, actor: &Actor, p: &mut Plan, belegnr: Option<&str>, invoice: Option<(i64, i64)>, file: Option<&NewFile>) -> Result<i64> {
    let mut afa_id = None;
    if let (Some(b), Some(jahr)) = (&mut p.afa, p.afa_jahr) {
        let nr = fixedassets::post_afa_tx(tx, actor, p.anlage_id, jahr, p.am, (&b.soll_konto, &b.haben_konto, &p.kontenrahmen), b.betrag, b.text.clone()).await?;
        afa_id = booking_id(tx, &nr).await?;
        b.buchungsnr = Some(nr);
    }
    let mut doc: Option<String> = belegnr.map(str::to_string);
    let (mut write_off, mut other) = (None, None);
    for b in &mut p.buchungen {
        let post = Post {
            belegdatum: b.belegdatum.unwrap_or(p.am),
            soll: b.soll_konto.clone(),
            haben: b.haben_konto.clone(),
            kontenrahmen: p.kontenrahmen.clone(),
            betrag: b.betrag,
            buchungsfall: b.buchungsfall.clone(),
            belegart: KIND_OWN,
            belegnr: doc.clone().unwrap_or_default(),
            rechnung_id: None,
            adr_id: None,
            bankkonto_id: b.bankkonto_id,
            gegen_bankkonto_id: None,
            storno_von_id: None,
            text: b.text.clone(),
            eingangsbeleg_id: None,
            projekt_id: None,
            bewegung_id: None,
        };
        let nr = journal::post(tx, actor, &post).await?;
        // an own receipt without number takes the booking's: the others share it
        doc.get_or_insert_with(|| nr.clone());
        let bid = booking_id(tx, &nr).await?;
        match b.buchungsfall.as_str() {
            CASE_BOOK_VALUE | CASE_UNSCHEDULED => write_off = bid,
            _ => other = bid,
        }
        b.buchungsnr = Some(nr);
    }
    if belegnr.is_none() && p.buchungen.is_empty() {
        doc = None;
    }
    let (name, typ, sha, bytes) = match file {
        Some(f) => (Some(incoming::clean_name(&f.name)), Some(incoming::mime_of(&f.name, &f.bytes).to_string()), Some(incoming::sha256(&f.bytes)), Some(f.bytes.clone())),
        None => (None, None, None, None),
    };
    let id = insert(
        tx,
        &format!(
            "INSERT INTO {TABLE} (Anlage_ID, Art, Am, Betrag, Entschaedigung, Restbuchwert, Grund, Konto, Bankkonto_ID, Rechnung_ID, Rechnungpos_ID, Belegnr, \
             Abgang_Buchung_ID, Gegen_Buchung_ID, AfA_Buchung_ID, Datei, Datei_Name, Datei_Typ, Datei_SHA256, Erfasst_Am, Erfasst_Von) \
             VALUES (?, ?, ?, {m}, {m}, {m}, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            m = decimal::param(Scale::Money)
        ),
        vec![
            Value::Int(p.anlage_id),
            Value::Text(p.art.into()),
            Value::Date(p.am),
            p.betrag.map(dval).unwrap_or(Value::Null),
            p.entschaedigung.map(dval).unwrap_or(Value::Null),
            dval(p.restbuchwert),
            opt_text(p.grund.as_deref().unwrap_or("")),
            opt_text(p.konto.as_deref().unwrap_or("")),
            opt_int(p.bankkonto_id),
            opt_int(invoice.map(|i| i.0)),
            opt_int(invoice.map(|i| i.1)),
            opt_text(doc.as_deref().unwrap_or("")),
            opt_int(write_off),
            opt_int(other),
            opt_int(afa_id),
            bytes.map(Value::Blob).unwrap_or(Value::NullOf(crate::db::schema::ColKind::Blob)),
            name.map(Value::Text).unwrap_or(Value::Null),
            typ.map(Value::Text).unwrap_or(Value::Null),
            sha.map(Value::Text).unwrap_or(Value::Null),
            Value::DateTime(crate::db::value::now()),
            opt_text(&actor.user),
        ],
    )
    .await?;
    let n = tx
        .execute(
            &format!("UPDATE {} SET Status = ?, Abgang_Am = ? WHERE ID = ? AND Status = ?", fixedassets::TABLE),
            &[Value::Text(DISPOSED.into()), Value::Date(p.am), Value::Int(p.anlage_id), Value::Text(ACTIVE.into())],
        )
        .await?
        .rows_affected;
    // the guard against a disposal committed meanwhile (the whole transaction rolls back)
    if n != 1 {
        return Err(conflict(format!("Anlage {} ist inzwischen abgegangen oder nicht mehr aktiv – nichts gebucht", p.bezeichnung)));
    }
    p.abgang_id = Some(id);
    p.belegnr = doc;
    Ok(id)
}

async fn booking_id(tx: &mut Tx, nr: &str) -> Result<Option<i64>> {
    Ok(tx.scalar(&format!("SELECT ID FROM {} WHERE Buchungsnr = ?", journal::TABLE), &[Value::Text(nr.into())]).await?.as_i64())
}

/// Books the disposal of asset `id` (explicit only): the AfA of the year if
/// due, the bookings of the kind, the disposal row with the optional file,
/// the asset `abgegangen`. Refused when an earlier year's AfA is missing,
/// in a locked period, for an asset not `aktiv`.
pub async fn book(db: &Db, actor: &Actor, id: i64, input: &Input, file: Option<NewFile>) -> Result<Plan> {
    require(&*db.schema().await)?;
    if let Some(f) = &file {
        if f.bytes.is_empty() {
            return Err(invalid("Datei ist leer"));
        }
        if f.bytes.len() > incoming::MAX_FILE {
            return Err(invalid(format!("Datei ist größer als {} MB", incoming::MAX_FILE / 1024 / 1024)));
        }
    }
    let out = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let mut plan = plan_tx(&mut tx, id, input, Source::Direct, true).await?;
        write_tx(&mut tx, actor, &mut plan, None, None, file.as_ref()).await?;
        tx.commit().await?;
        Ok(plan)
    })
    .await?;
    tracing::info!(
        "Anlagenabgang {} ({}) gebucht: Anlage {}, {} ({})",
        out.abgang_id.unwrap_or_default(),
        out.art,
        out.anlage_id,
        out.belegnr.as_deref().unwrap_or("ohne Buchung"),
        actor.user
    );
    Ok(out)
}

// ---------------------------------------------------------------------------
// Sale by invoice
// ---------------------------------------------------------------------------

/// After the issue bookings of invoice `id` (number `nummer`, dated `datum`):
/// the disposal of every asset its lines name. Refused under regular
/// taxation, for a quantity other than 1, an asset named twice or not `aktiv`.
pub(crate) async fn by_invoice_tx(tx: &mut Tx, actor: &Actor, id: i64, nummer: &str, datum: NaiveDate, small: bool) -> Result<Vec<i64>> {
    if !has_line_column(&tx.schema) {
        return Ok(vec![]);
    }
    let lines: Vec<_> = super::invoice::lines(tx, id).await?.into_iter().filter(|l| l.anlage_id.is_some()).collect();
    if lines.is_empty() {
        return Ok(vec![]);
    }
    require(&tx.schema)?;
    if !small {
        return Err(invalid(REGULAR_REFUSED));
    }
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for l in lines {
        let aid = l.anlage_id.unwrap_or_default();
        if seen.contains(&aid) {
            return Err(invalid(format!("Position {}: die Anlage steht schon in einer anderen Position", l.nr)));
        }
        seen.push(aid);
        let input = Input { art: SALE.into(), am: Some(datum), betrag: Some(l.netto), ..Default::default() };
        let mut plan = plan_tx(tx, aid, &input, Source::Invoice(nummer), true)
            .await
            .map_err(|e| prefixed(e, &format!("Position {} (Anlagenverkauf)", l.nr)))?;
        out.push(write_tx(tx, actor, &mut plan, Some(nummer), Some((id, l.id)), None).await?);
    }
    Ok(out)
}

/// `e` with `what: ` in front, keeping the kind of a domain error.
fn prefixed(e: anyhow::Error, what: &str) -> anyhow::Error {
    use super::DomainError as D;
    match e.downcast::<D>() {
        Ok(D::Invalid(m)) => invalid(format!("{what}: {m}")),
        Ok(D::Conflict(m)) => conflict(format!("{what}: {m}")),
        Ok(D::NotFound(m)) => not_found(format!("{what}: {m}")),
        Ok(other) => other.into(),
        Err(e) => e,
    }
}

/// Message for an asset line under regular taxation.
pub const REGULAR_REFUSED: &str =
    "Anlagenverkauf per Rechnung nur als Kleinunternehmer (§ 19 UStG): Umsatzsteuer auf Anlagenverkäufe bucht ElagER noch nicht – Steuerberater fragen";

/// Checks an invoice line naming asset `anlage_id` while the draft is
/// written: the asset exists and is `aktiv`, quantity 1.
pub(crate) async fn check_line_tx(tx: &mut Tx, nr: i64, anlage_id: i64, menge: Decimal) -> Result<()> {
    require(&tx.schema)?;
    if !has_line_column(&tx.schema) {
        return Err(conflict(NEEDS_V51));
    }
    if menge != Decimal::ONE {
        return Err(invalid(format!("Position {nr}: ein Anlagegut nur mit Menge 1")));
    }
    let st = tx.scalar(&format!("SELECT Status FROM {} WHERE ID = ?", fixedassets::TABLE), &[Value::Int(anlage_id)]).await?.to_text();
    match st.as_deref().map(str::trim) {
        None => Err(invalid(format!("Position {nr}: Anlage {anlage_id} gibt es nicht"))),
        Some(ACTIVE) => Ok(()),
        Some(s) => Err(invalid(format!("Position {nr}: Anlage {anlage_id} ist {s} – nur aktive Anlagen lassen sich verkaufen"))),
    }
}

/// The cancellation of invoice `id` (dated `am`): its disposals are reversed
/// (their own bookings mirrored), the assets `aktiv` again.
pub(crate) async fn on_invoice_cancel_tx(tx: &mut Tx, actor: &Actor, id: i64, am: NaiveDate) -> Result<()> {
    if !available(&tx.schema) {
        return Ok(());
    }
    let ids: Vec<i64> = tx
        .query(&format!("SELECT ID FROM {TABLE} WHERE Rechnung_ID = ? AND Storno_Am IS NULL{}", lock_suffix(tx.backend)), &[Value::Int(id)])
        .await?
        .iter()
        .filter_map(|r| r.int("id"))
        .collect();
    for d in ids {
        revert_tx(tx, actor, d, am).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Reversal
// ---------------------------------------------------------------------------

/// The bookings of disposal `d` not reversed yet (write-off and other
/// side; not the AfA booked with it: it is due anyway).
async fn open_bookings(tx: &mut Tx, d: &Disposal) -> Result<Vec<Booking>> {
    let ids: Vec<i64> = [d.abgang_buchung_id, d.gegen_buchung_id].into_iter().flatten().collect();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let j = journal::TABLE;
    let marks = ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
    let sql = format!(
        "{} WHERE ID IN ({marks}) AND NOT EXISTS (SELECT 1 FROM {j} s WHERE s.Storno_Von_ID = {j}.ID) ORDER BY ID",
        journal::select_for(tx.backend, &tx.schema)
    );
    let p: Vec<Value> = ids.into_iter().map(Value::Int).collect();
    tx.query(&sql, &p).await?.iter().map(journal::booking_of).collect()
}

/// Reverses disposal `id` on `am`: mirrors its open bookings, notes the
/// reversal, sets the asset `aktiv` again (no checks of the caller's kind).
pub(crate) async fn revert_tx(tx: &mut Tx, actor: &Actor, id: i64, am: NaiveDate) -> Result<Disposal> {
    // a locking read: MySQL/MariaDB answer a plain read from the transaction's snapshot
    let locked = tx.query_one(&format!("SELECT Storno_Am FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(id)]).await?;
    let d = one_tx(tx, id).await?;
    if d.storno_am.is_some() || locked.as_ref().and_then(|r| super::invoice::date(r, "storno_am")).is_some() {
        return Err(conflict(format!("Anlagenabgang {id} ist schon storniert")));
    }
    for b in open_bookings(tx, &d).await? {
        let text = format!("Storno {} Anlagenabgang", b.buchungsnr);
        // a compensation booked after the reversal day is mirrored on its own day
        let day = b.belegdatum.filter(|d| *d > am).unwrap_or(am);
        super::ledger::mirror_tx(tx, actor, &b, day, text).await?;
    }
    tx.execute(&format!("UPDATE {TABLE} SET Storno_Am = ?, Storno_Von = ? WHERE ID = ?"), &[Value::Date(am), opt_text(&actor.user), Value::Int(id)]).await?;
    let n = tx
        .execute(
            &format!("UPDATE {} SET Status = ?, Abgang_Am = NULL WHERE ID = ? AND Status = ?", fixedassets::TABLE),
            &[Value::Text(ACTIVE.into()), Value::Int(d.anlage_id), Value::Text(DISPOSED.into())],
        )
        .await?
        .rows_affected;
    if n != 1 {
        return Err(conflict(format!("Anlagenabgang {id}: die Anlage ist inzwischen nicht mehr abgegangen – nichts storniert")));
    }
    one_tx(tx, id).await
}

/// Before a manual booking `b` is reversed in the journal: the disposal it
/// belongs to (reversed as a whole afterwards), or a refusal – a booking of
/// an invoice's disposal (reverse the invoice), the AfA of a disposed asset
/// (reverse the disposal first).
pub(crate) async fn guard_manual_cancel_tx(tx: &mut Tx, b: &Booking) -> Result<Option<i64>> {
    if !available(&tx.schema) {
        return Ok(None);
    }
    if b.buchungsfall == fixedassets::AFA_CASE {
        let sql = format!(
            "SELECT a.Bezeichnung FROM {} x JOIN {} a ON a.ID = x.Anlage_ID WHERE x.Buchung_ID = ? AND a.Status = ?",
            fixedassets::AFA_TABLE,
            fixedassets::TABLE
        );
        if let Some(r) = tx.query_one(&sql, &[Value::Int(b.id), Value::Text(DISPOSED.into())]).await? {
            return Err(conflict(format!(
                "Buchung {} ist die AfA der abgegangenen Anlage {}: zuerst den Abgang stornieren",
                b.buchungsnr,
                text(&r, "bezeichnung")
            )));
        }
        return Ok(None);
    }
    let r = tx
        .query_one(
            &format!("SELECT ID, Rechnung_ID, Belegnr FROM {TABLE} WHERE (Abgang_Buchung_ID = ? OR Gegen_Buchung_ID = ?) AND Storno_Am IS NULL"),
            &[Value::Int(b.id), Value::Int(b.id)],
        )
        .await?;
    match r {
        None => Ok(None),
        Some(r) if r.int("rechnung_id").is_some() => Err(conflict(format!(
            "Buchung {} gehört zum Anlagenverkauf der Rechnung {}: über die Rechnung stornieren",
            b.buchungsnr,
            text(&r, "belegnr")
        ))),
        Some(r) => Ok(r.int("id")),
    }
}

/// Reverses a direct disposal (`id` of the disposal) on `am` (default today;
/// not before the disposal, not in the future, not in a locked period):
/// mirrors its bookings, the asset becomes `aktiv` again. A disposal by
/// invoice is reversed only by cancelling the invoice.
pub async fn cancel(db: &Db, actor: &Actor, id: i64, am: Option<NaiveDate>) -> Result<Disposal> {
    require(&*db.schema().await)?;
    let out = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        tx.query(&format!("SELECT ID FROM {TABLE} WHERE ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(id)]).await?;
        let d = one_tx(&mut tx, id).await?;
        if d.storno_am.is_some() {
            return Err(conflict(format!("Anlagenabgang {id} ist schon storniert")));
        }
        if let Some(nr) = &d.rechnung_nr {
            return Err(conflict(format!("Anlagenabgang {id} ist der Verkauf per Rechnung {nr}: über die Rechnung stornieren")));
        }
        let today = super::today();
        let am = am.unwrap_or(today);
        if am > today {
            return Err(invalid(format!("Stornodatum {} liegt in der Zukunft", super::einvoice::de_date(am))));
        }
        if d.am.is_some_and(|x| am < x) {
            return Err(invalid(format!("Stornodatum {} liegt vor dem Abgang", super::einvoice::de_date(am))));
        }
        journal::check_open_period(&mut tx, am).await?;
        let out = revert_tx(&mut tx, actor, id, am).await?;
        tx.commit().await?;
        Ok(out)
    })
    .await?;
    tracing::info!("Anlagenabgang {id} storniert ({})", actor.user);
    Ok(out)
}

#[cfg(test)]
#[path = "disposal_tests.rs"]
pub(crate) mod tests;
