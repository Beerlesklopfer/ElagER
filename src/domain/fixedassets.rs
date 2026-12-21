// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Fixed assets (Anlagevermögen) and their depreciation (AfA), see
//! `docs/BUCHHALTUNG.md`, "Anlagevermögen". Tables: `db::ddl_anlage` (v47).
//!
//! * An incoming document (supplier's invoice or Einlagebeleg) released with
//!   the booking case `anlage` books no expense: the asset account (case
//!   `anlage`) to payables, money or private deposits – the counter side the
//!   release would use for any other case (`domain::incoming`) – and writes
//!   one row of the asset register in the same transaction: name, date of
//!   acquisition (document date), cost (the amount booked; a small business
//!   books gross, there is no input tax), account, method, useful life.
//! * One method only (Nutzer, 20.12.2026): **digital asset, useful life one
//!   year** (BMF-Schreiben of 26.02.2021 and 22.02.2022 on computer hardware
//!   and software): the whole cost is depreciated in the year of acquisition,
//!   not pro rata. Kept as a column so linear depreciation can follow.
//! * The depreciation is booked by a yearly run ("AfA buchen", REST and MCP
//!   `book_depreciation`), never by itself: a preview (which assets, which
//!   amounts) and the booking only with confirm. It books AfA expense (case
//!   `afa`) to the asset account as an own receipt (`Eigenbeleg`), so the
//!   existing reversal of manual bookings cancels it. Each booking is noted
//!   per asset and year (`elager_anlage_afa`): a second run of the same year
//!   books nothing; a reversed booking no longer counts, the run books it again.
//! * The book value (Restbuchwert) is derived: cost less the depreciation
//!   bookings not reversed. A cancelled document sets the asset to
//!   `storniert`; it is refused while depreciation of it is booked.
//! * Disposals (sale, scrapping, loss/defect, private withdrawal; v51):
//!   `domain::disposal` – the asset becomes `abgegangen`, the run skips it.
//!
//! Tax facts (method, accounts, EÜR line): Steuerberater prüft.

use super::invoice::{dcol, dec, dval, insert, lock_suffix, text};
use super::journal::{self, Accounts, Post};
use super::ledger::NOT_ADVICE;
use super::{conflict, invalid, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Row, RowExt, Tx, Value};
use anyhow::{anyhow, Result};
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::Serialize;
use std::collections::BTreeMap;

pub use crate::db::ddl_anlage::{AFA_TABLE, TABLE};

/// Booking case of the asset account (an incoming document's case).
pub const ASSET_CASE: &str = "anlage";
/// Label of the case (German, like the expense cases of `incoming`).
pub const ASSET_LABEL: &str = "Anlagevermögen (abnutzbar, Abschreibung)";
/// Booking case of the depreciation expense.
pub const AFA_CASE: &str = "afa";

/// The method: digital asset, useful life one year.
pub const DIGITAL: &str = "digital_1j";

/// The depreciation methods (key, German label, useful life in months).
pub const METHODS: &[(&str, &str, i64)] =
    &[(DIGITAL, "Digitales Wirtschaftsgut, Nutzungsdauer 1 Jahr (BMF-Schreiben vom 26.02.2021 und 22.02.2022)", 12)];

/// `Status` of an asset.
pub const ACTIVE: &str = "aktiv";
pub const CANCELLED: &str = "storniert";
/// disposed of (v51, `domain::disposal`)
pub const DISPOSED: &str = "abgegangen";

/// Longest name of an asset (column width).
pub const NAME_MAX: usize = 250;

/// What the release dialog says about the method.
pub const HINT: &str = "Nur für Computerhardware, Peripherie und Software (digitale Wirtschaftsgüter, BMF-Schreiben vom 22.02.2022): \
    keine Betriebsausgabe bei der Freigabe, die Abschreibung (AfA) bucht „AfA buchen“ im Jahr der Anschaffung in voller Höhe. Steuerberater prüft";

const NEEDS_V47: &str = "Das Anlagenverzeichnis fehlt (ElagER-Erweiterung v47): ElagER einmal mit beschreibbarer Datenbank starten";

/// The tables exist (DDL v47).
pub fn available(schema: &crate::db::Schema) -> bool {
    schema.has_table(TABLE) && schema.has_table(AFA_TABLE) && journal::available(schema)
}

fn require(schema: &crate::db::Schema) -> Result<()> {
    match available(schema) {
        true => Ok(()),
        false => Err(conflict(NEEDS_V47)),
    }
}

/// The method `m` (default the digital one): (key, label, months).
pub fn method(m: Option<&str>) -> Result<(&'static str, &'static str, i64)> {
    let m = m.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(DIGITAL);
    METHODS.iter().find(|x| x.0.eq_ignore_ascii_case(m)).copied().ok_or_else(|| {
        invalid(format!(
            "AfA-Methode „{m}“ gibt es nicht – möglich ist nur {DIGITAL} (digitales Wirtschaftsgut, Nutzungsdauer 1 Jahr); lineare AfA folgt später"
        ))
    })
}

fn m2(d: Decimal) -> Decimal {
    decimal::fixed(d, Scale::Money)
}

// ---------------------------------------------------------------------------
// Release of an incoming document (called by `incoming`)
// ---------------------------------------------------------------------------

/// What the release of a document with the case `anlage` adds to the asset
/// register (part of its release plan).
#[derive(Debug, Clone, Serialize)]
pub struct AssetPlan {
    pub bezeichnung: String,
    pub anschaffungsdatum: NaiveDate,
    pub anschaffungskosten: Decimal,
    pub afa_methode: String,
    pub afa_methode_text: String,
    pub nutzungsdauer_monate: i64,
    pub hinweis: &'static str,
}

/// The register entry of a release: `name` given or `fallback`, the
/// document date, the amount booked on the asset account.
pub(crate) fn plan_release(name: Option<&str>, fallback: &str, datum: NaiveDate, betrag: Decimal, methode: Option<&str>, schema: &crate::db::Schema) -> Result<AssetPlan> {
    require(schema)?;
    let (key, label, months) = method(methode)?;
    let name = name.map(str::trim).filter(|s| !s.is_empty()).unwrap_or(fallback.trim()).to_string();
    if name.is_empty() {
        return Err(invalid("Anlage: Bezeichnung fehlt"));
    }
    if name.chars().count() > NAME_MAX {
        return Err(invalid(format!("Bezeichnung der Anlage ist zu lang (höchstens {NAME_MAX} Zeichen)")));
    }
    Ok(AssetPlan {
        bezeichnung: name,
        anschaffungsdatum: datum,
        anschaffungskosten: m2(betrag),
        afa_methode: key.into(),
        afa_methode_text: label.into(),
        nutzungsdauer_monate: months,
        hinweis: HINT,
    })
}

/// Writes the register entry of a released document (in the release's
/// transaction); `buchungsnr` is the journal row that debited the asset
/// account: its date (payment day, or moved out of a locked period) is the
/// booking date the depreciation year follows.
pub(crate) async fn insert_tx(tx: &mut Tx, p: &AssetPlan, eingangsbeleg_id: i64, chart: &str, konto: &str, buchungsnr: &str) -> Result<i64> {
    let rows = tx.query(&format!("SELECT Belegdatum FROM {} WHERE Buchungsnr = ?", journal::TABLE), &[Value::Text(buchungsnr.into())]).await?;
    let gebucht = rows.first().and_then(|r| super::invoice::date(r, "belegdatum")).ok_or_else(|| anyhow!("Buchung {buchungsnr} der Anlage nicht gefunden"))?;
    insert(
        tx,
        &format!(
            "INSERT INTO {TABLE} (Bezeichnung, Anschaffungsdatum, Buchungsdatum, Anschaffungskosten, Eingangsbeleg_ID, Kontenrahmen, Konto, AfA_Methode, Nutzungsdauer_Monate, Status) \
             VALUES (?, ?, ?, {}, ?, ?, ?, ?, ?, ?)",
            decimal::param(Scale::Money)
        ),
        vec![
            Value::Text(p.bezeichnung.clone()),
            Value::Date(p.anschaffungsdatum),
            Value::Date(gebucht),
            dval(p.anschaffungskosten),
            Value::Int(eingangsbeleg_id),
            Value::Text(chart.into()),
            Value::Text(konto.into()),
            Value::Text(p.afa_methode.clone()),
            Value::Int(p.nutzungsdauer_monate),
            Value::Text(ACTIVE.into()),
        ],
    )
    .await
}

/// Before a document is cancelled: its asset must have no depreciation
/// booked (reverse that first); then the asset becomes `storniert`.
pub(crate) async fn on_cancel_tx(tx: &mut Tx, eingangsbeleg_id: i64, belegnr: &str) -> Result<()> {
    if !available(&tx.schema) {
        return Ok(());
    }
    let Some(r) = tx.query_one(&format!("SELECT ID, Status, Bezeichnung FROM {TABLE} WHERE Eingangsbeleg_ID = ?{}", lock_suffix(tx.backend)), &[Value::Int(eingangsbeleg_id)]).await? else {
        return Ok(());
    };
    let id = r.int("id").ok_or_else(|| anyhow!("Anlage ohne ID"))?;
    if text(&r, "status") == DISPOSED {
        return Err(conflict(format!(
            "Eingangsbeleg {belegnr} ist die Anlage „{}“, die abgegangen ist: zuerst den Abgang stornieren (Anlagenverzeichnis → Abgang stornieren, bei Verkauf per Rechnung die Rechnung), dann die AfA, dann den Beleg",
            text(&r, "bezeichnung")
        )));
    }
    let booked: Vec<String> = afa_rows(tx, Some(id)).await?.into_iter().filter(|a| !a.storniert).map(|a| a.buchungsnr).collect();
    if !booked.is_empty() {
        return Err(conflict(format!(
            "Eingangsbeleg {belegnr} ist eine Anlage mit gebuchter AfA ({}): zuerst die AfA-Buchung stornieren (Journal → Storno), dann den Beleg",
            booked.join(", ")
        )));
    }
    tx.execute(&format!("UPDATE {TABLE} SET Status = ? WHERE ID = ?"), &[Value::Text(CANCELLED.into()), Value::Int(id)]).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The register
// ---------------------------------------------------------------------------

/// A depreciation booking of an asset.
#[derive(Debug, Clone, Serialize)]
pub struct AfaBooking {
    pub jahr: i32,
    pub betrag: Decimal,
    pub buchung_id: i64,
    pub buchungsnr: String,
    pub belegdatum: Option<NaiveDate>,
    /// reversed in the journal: no longer counts
    pub storniert: bool,
}

/// An asset of the register.
#[derive(Debug, Clone, Serialize)]
pub struct Asset {
    pub id: i64,
    pub bezeichnung: String,
    pub anschaffungsdatum: Option<NaiveDate>,
    /// journal date of the asset booking; the depreciation year follows it
    pub buchungsdatum: Option<NaiveDate>,
    pub anschaffungskosten: Decimal,
    pub eingangsbeleg_id: i64,
    pub belegnr: Option<String>,
    pub kontenrahmen: String,
    pub konto: String,
    pub afa_methode: String,
    pub afa_methode_text: String,
    pub nutzungsdauer_monate: i64,
    /// aktiv | storniert | abgegangen
    pub status: String,
    pub abgang_am: Option<NaiveDate>,
    /// depreciation booked and not reversed
    pub afa_bisher: Decimal,
    /// cost less `afa_bisher`; 0 for a cancelled asset
    pub restbuchwert: Decimal,
    pub afa: Vec<AfaBooking>,
    /// its disposals (v51; a reversed one with `storno_am`), oldest first
    pub abgaenge: Vec<super::disposal::Disposal>,
}

struct AfaRow {
    anlage_id: i64,
    booking: AfaBooking,
    storniert: bool,
    buchungsnr: String,
}

async fn afa_rows(tx: &mut Tx, anlage: Option<i64>) -> Result<Vec<AfaRow>> {
    let j = journal::TABLE;
    let (cond, p) = match anlage {
        Some(id) => (" WHERE a.Anlage_ID = ?", vec![Value::Int(id)]),
        None => ("", vec![]),
    };
    let sql = format!(
        "SELECT a.Anlage_ID, a.Jahr, {}, a.Buchung_ID, b.Buchungsnr, b.Belegdatum, \
         (SELECT COUNT(*) FROM {j} s WHERE s.Storno_Von_ID = b.ID) AS storniert \
         FROM {AFA_TABLE} a JOIN {j} b ON b.ID = a.Buchung_ID{cond} ORDER BY a.Anlage_ID, a.Jahr, a.ID",
        dcol(tx.backend, "a.Betrag")
    );
    let mut out = Vec::new();
    for r in tx.query(&sql, &p).await? {
        let storniert = r.int("storniert").unwrap_or(0) > 0;
        let buchungsnr = text(&r, "buchungsnr");
        out.push(AfaRow {
            anlage_id: r.int("anlage_id").unwrap_or_default(),
            booking: AfaBooking {
                jahr: r.int("jahr").unwrap_or_default() as i32,
                betrag: m2(dec(&r, "betrag")?.unwrap_or_default()),
                buchung_id: r.int("buchung_id").unwrap_or_default(),
                buchungsnr: buchungsnr.clone(),
                belegdatum: super::invoice::date(&r, "belegdatum"),
                storniert,
            },
            storniert,
            buchungsnr,
        });
    }
    Ok(out)
}

fn asset_of(r: &Row) -> Result<Asset> {
    let methode = text(r, "afa_methode");
    let label = METHODS.iter().find(|m| m.0 == methode).map(|m| m.1.to_string()).unwrap_or_else(|| methode.clone());
    Ok(Asset {
        id: r.int("id").ok_or_else(|| anyhow!("Anlage ohne ID"))?,
        bezeichnung: text(r, "bezeichnung"),
        anschaffungsdatum: super::invoice::date(r, "anschaffungsdatum"),
        buchungsdatum: super::invoice::date(r, "buchungsdatum"),
        anschaffungskosten: m2(dec(r, "anschaffungskosten")?.unwrap_or_default()),
        eingangsbeleg_id: r.int("eingangsbeleg_id").unwrap_or_default(),
        belegnr: r.text("belegnr").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        kontenrahmen: text(r, "kontenrahmen"),
        konto: text(r, "konto"),
        afa_methode: methode,
        afa_methode_text: label,
        nutzungsdauer_monate: r.int("nutzungsdauer_monate").unwrap_or_default(),
        status: text(r, "status"),
        abgang_am: super::invoice::date(r, "abgang_am"),
        afa_bisher: m2(Decimal::ZERO),
        restbuchwert: m2(Decimal::ZERO),
        afa: vec![],
        abgaenge: vec![],
    })
}

/// The assets (all, or only active ones; `lock`: under row lock), with their depreciation.
pub(crate) async fn assets_tx(tx: &mut Tx, only_active: bool, lock: bool) -> Result<Vec<Asset>> {
    let cond = if only_active { " WHERE a.Status = 'aktiv'" } else { "" };
    let suffix = if lock { lock_suffix(tx.backend) } else { "" };
    // the row lock on the assets alone (PostgreSQL refuses FOR UPDATE on the nullable side of a join)
    if lock && tx.backend != crate::db::Backend::Sqlite {
        tx.query(&format!("SELECT a.ID FROM {TABLE} a{cond} ORDER BY a.ID{suffix}"), &[]).await?;
    }
    let sql = format!(
        "SELECT a.ID, a.Bezeichnung, a.Anschaffungsdatum, a.Buchungsdatum, {}, a.Eingangsbeleg_ID, e.Belegnr, a.Kontenrahmen, a.Konto, a.AfA_Methode, \
         a.Nutzungsdauer_Monate, a.Status, a.Abgang_Am FROM {TABLE} a LEFT JOIN {} e ON e.ID = a.Eingangsbeleg_ID{cond} \
         ORDER BY a.Anschaffungsdatum, a.ID",
        dcol(tx.backend, "a.Anschaffungskosten"),
        super::incoming::TABLE
    );
    let mut list: Vec<Asset> = tx.query(&sql, &[]).await?.iter().map(asset_of).collect::<Result<_>>()?;
    let mut by: BTreeMap<i64, Vec<AfaRow>> = BTreeMap::new();
    for a in afa_rows(tx, None).await? {
        by.entry(a.anlage_id).or_default().push(a);
    }
    for a in &mut list {
        let rows = by.remove(&a.id).unwrap_or_default();
        let bisher: Decimal = rows.iter().filter(|r| !r.storniert).map(|r| r.booking.betrag).sum();
        a.afa_bisher = m2(bisher);
        a.restbuchwert = m2(if a.status == CANCELLED { Decimal::ZERO } else { a.anschaffungskosten - bisher });
        a.afa = rows.into_iter().map(|r| r.booking).collect();
    }
    Ok(list)
}

/// The asset register (Anlagenverzeichnis): every asset with its
/// depreciation and book value, oldest first.
pub async fn list(db: &Db) -> Result<Vec<Asset>> {
    if !available(&*db.schema().await) {
        return Ok(vec![]);
    }
    let mut tx = db.begin_read().await?;
    let mut list = assets_tx(&mut tx, false, false).await?;
    for d in super::disposal::all_tx(&mut tx).await? {
        if let Some(a) = list.iter_mut().find(|a| a.id == d.anlage_id) {
            a.abgaenge.push(d);
        }
    }
    Ok(list)
}

// ---------------------------------------------------------------------------
// The yearly depreciation run
// ---------------------------------------------------------------------------

/// One asset of a depreciation run.
#[derive(Debug, Clone, Serialize)]
pub struct DepreciationLine {
    pub anlage_id: i64,
    pub bezeichnung: String,
    pub belegnr: Option<String>,
    pub anschaffungsdatum: Option<NaiveDate>,
    pub anschaffungskosten: Decimal,
    pub afa_bisher: Decimal,
    /// the depreciation of the year
    pub betrag: Decimal,
    pub restbuchwert_nachher: Decimal,
    pub kontenrahmen: String,
    /// AfA expense
    pub soll_konto: String,
    /// the asset account
    pub haben_konto: String,
    /// the booking (after booking)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buchungsnr: Option<String>,
}

/// An asset whose depreciation of the year is booked already.
#[derive(Debug, Clone, Serialize)]
pub struct AlreadyBooked {
    pub anlage_id: i64,
    pub bezeichnung: String,
    pub betrag: Decimal,
    pub buchungsnr: String,
}

/// Preview or result of the depreciation run of a year.
#[derive(Debug, Clone, Serialize)]
pub struct Depreciation {
    pub jahr: i32,
    /// date of the bookings: 31.12. of the year, today in the running year
    pub belegdatum: NaiveDate,
    pub hinweis: &'static str,
    /// what the run books (preview) or booked
    pub positionen: Vec<DepreciationLine>,
    pub summe: Decimal,
    /// booked before for this year (a second run books nothing)
    pub schon_gebucht: Vec<AlreadyBooked>,
    /// what to check (depreciation of an earlier year missing, locked period)
    pub hinweise: Vec<String>,
    /// the booking date lies in a locked period: nothing can be booked
    pub gesperrt: bool,
    /// the numbers of the bookings written (empty for a preview)
    pub buchungen: Vec<String>,
}

/// Whether 31.12. of `jahr` lies in a locked period.
async fn year_locked(tx: &mut Tx, jahr: i32) -> Result<bool> {
    let end = NaiveDate::from_ymd_opt(jahr, 12, 31).ok_or_else(|| invalid(format!("Jahr {jahr} ungültig")))?;
    Ok(journal::shifted_date(tx, end).await?.is_some())
}

/// What the depreciation of `jahr` (booked on `belegdatum`) means for asset
/// `a` (its AfA of that year not booked yet).
pub(crate) enum Due {
    /// nothing to book (fully depreciated, not due yet)
    Nothing,
    /// not booked, with the reason (AfA of an earlier year missing, unknown method …)
    Note(String),
    /// the amount, with a note (made up for a locked year)
    Book(Decimal, Option<String>),
}

/// The depreciation of `jahr` due for `a` (shared by the yearly run and the disposal).
pub(crate) async fn due_tx(tx: &mut Tx, a: &Asset, jahr: i32, belegdatum: NaiveDate) -> Result<Due> {
    let rest = a.restbuchwert;
    if rest <= Decimal::ZERO || a.afa.iter().any(|b| b.jahr == jahr && !b.storniert) {
        return Ok(Due::Nothing);
    }
    // the year of the asset booking (journal date), never the earlier document date
    let Some(gebucht) = a.buchungsdatum.or(a.anschaffungsdatum) else { return Ok(Due::Nothing) };
    let nr = a.belegnr.clone().unwrap_or_else(|| format!("Anlage {}", a.id));
    let due = gebucht.year();
    Ok(match a.afa_methode.as_str() {
        // digital asset: everything in the year of the asset booking …
        DIGITAL if due > jahr => Due::Nothing,
        DIGITAL if gebucht > belegdatum => {
            Due::Note(format!("{} ({nr}): gebucht am {} – die AfA folgt danach", a.bezeichnung, super::einvoice::de_date(gebucht)))
        }
        DIGITAL => {
            // … or, when that year is locked, in the first open year after it
            let mut first_open = due;
            while first_open < jahr && year_locked(tx, first_open).await? {
                first_open += 1;
            }
            if a.afa.iter().any(|b| !b.storniert && b.jahr >= first_open && b.jahr <= jahr) {
                // the year's depreciation is booked (in part, by hand): nothing more is due
                Due::Nothing
            } else if first_open < jahr {
                Due::Note(format!(
                    "{} ({nr}): die AfA {first_open} fehlt ({} offen) – zuerst „AfA buchen“ für {first_open}",
                    a.bezeichnung,
                    journal::money(rest)
                ))
            } else {
                let note = (due < jahr).then(|| {
                    format!("{} ({nr}): gebucht {due}, das Jahr ist festgeschrieben – die AfA wird {jahr} nachgeholt (Steuerberater prüft)", a.bezeichnung)
                });
                Due::Book(rest, note)
            }
        }
        other => Due::Note(format!("{} ({nr}): AfA-Methode „{other}“ kennt ElagER noch nicht – nicht gebucht", a.bezeichnung)),
    })
}

/// The run of year `jahr` without writing (in `tx`; `lock`: assets under row lock).
async fn plan_tx(tx: &mut Tx, jahr: i32, lock: bool) -> Result<Depreciation> {
    require(&tx.schema)?;
    let today = super::today();
    if jahr < 2000 || jahr > today.year() {
        return Err(invalid(format!("AfA-Lauf für {jahr}: nur für abgelaufene Jahre und das laufende Jahr ({})", today.year())));
    }
    let end = NaiveDate::from_ymd_opt(jahr, 12, 31).ok_or_else(|| invalid(format!("Jahr {jahr} ungültig")))?;
    let belegdatum = end.min(today);
    let mut out = Depreciation {
        jahr,
        belegdatum,
        hinweis: NOT_ADVICE,
        positionen: vec![],
        summe: m2(Decimal::ZERO),
        schon_gebucht: vec![],
        hinweise: vec![],
        gesperrt: false,
        buchungen: vec![],
    };
    if journal::shifted_date(tx, belegdatum).await?.is_some() {
        out.gesperrt = true;
        out.hinweise.push(format!(
            "Der {} liegt in einer festgeschriebenen Periode: die AfA {jahr} lässt sich nicht mehr buchen (GoBD) – offene AfA bucht der Lauf des nächsten offenen Jahres nach (Steuerberater prüft)",
            super::einvoice::de_date(belegdatum)
        ));
    }
    let mut charts: BTreeMap<String, Accounts> = BTreeMap::new();
    for a in assets_tx(tx, true, lock).await? {
        let this_year: Vec<&AfaBooking> = a.afa.iter().filter(|b| b.jahr == jahr && !b.storniert).collect();
        if !this_year.is_empty() {
            out.schon_gebucht.push(AlreadyBooked {
                anlage_id: a.id,
                bezeichnung: a.bezeichnung.clone(),
                betrag: m2(this_year.iter().map(|b| b.betrag).sum()),
                buchungsnr: this_year.iter().map(|b| b.buchungsnr.as_str()).collect::<Vec<_>>().join(", "),
            });
            continue;
        }
        let betrag = match due_tx(tx, &a, jahr, belegdatum).await? {
            Due::Nothing => continue,
            Due::Note(h) => {
                out.hinweise.push(h);
                continue;
            }
            Due::Book(b, note) => {
                out.hinweise.extend(note);
                b
            }
        };
        let rest = a.restbuchwert;
        if !charts.contains_key(&a.kontenrahmen) {
            let acc = Accounts::of_chart(tx, &a.kontenrahmen).await?;
            charts.insert(a.kontenrahmen.clone(), acc);
        }
        let soll = charts[&a.kontenrahmen].get(AFA_CASE)?;
        out.positionen.push(DepreciationLine {
            anlage_id: a.id,
            bezeichnung: a.bezeichnung.clone(),
            belegnr: a.belegnr.clone(),
            anschaffungsdatum: a.anschaffungsdatum,
            anschaffungskosten: a.anschaffungskosten,
            afa_bisher: a.afa_bisher,
            betrag: m2(betrag),
            restbuchwert_nachher: m2(rest - betrag),
            kontenrahmen: a.kontenrahmen.clone(),
            soll_konto: soll,
            haben_konto: a.konto.clone(),
            buchungsnr: None,
        });
    }
    out.summe = m2(out.positionen.iter().map(|p| p.betrag).sum());
    Ok(out)
}

/// What the depreciation run of `jahr` would book (nothing written).
pub async fn preview(db: &Db, jahr: i32) -> Result<Depreciation> {
    let mut tx = db.begin_read().await?;
    plan_tx(&mut tx, jahr, false).await
}

/// The booking text of a depreciation (at most 60 characters, cut by the journal).
fn booking_text(jahr: i32, l: &DepreciationLine) -> String {
    match &l.belegnr {
        Some(nr) => format!("AfA {jahr} {nr} {}", l.bezeichnung),
        None => format!("AfA {jahr} {}", l.bezeichnung),
    }
}

/// Books one depreciation (AfA expense `soll` to the asset account `haben`
/// in `chart`) as an own receipt and notes it for asset and year.
pub(crate) async fn post_afa_tx(tx: &mut Tx, actor: &Actor, anlage_id: i64, jahr: i32, belegdatum: NaiveDate, (soll, haben, chart): (&str, &str, &str), betrag: Decimal, text: String) -> Result<String> {
    let p = Post {
        belegdatum,
        soll: soll.into(),
        haben: haben.into(),
        kontenrahmen: chart.into(),
        betrag,
        buchungsfall: AFA_CASE.into(),
        // an own receipt: reversed like a manual booking (journal → Storno)
        belegart: journal::KIND_OWN,
        belegnr: String::new(),
        rechnung_id: None,
        adr_id: None,
        bankkonto_id: None,
        gegen_bankkonto_id: None,
        storno_von_id: None,
        text,
        eingangsbeleg_id: None,
        projekt_id: None,
        bewegung_id: None,
    };
    let nr = journal::post(tx, actor, &p).await?;
    let id = tx
        .scalar(&format!("SELECT ID FROM {} WHERE Buchungsnr = ?", journal::TABLE), &[Value::Text(nr.clone())])
        .await?
        .as_i64()
        .ok_or_else(|| anyhow!("Buchung {nr} nicht gefunden"))?;
    insert(
        tx,
        &format!("INSERT INTO {AFA_TABLE} (Anlage_ID, Jahr, Betrag, Buchung_ID) VALUES (?, ?, {}, ?)", decimal::param(Scale::Money)),
        vec![Value::Int(anlage_id), Value::Int(jahr as i64), dval(betrag), Value::Int(id)],
    )
    .await?;
    Ok(nr)
}

/// Books the depreciation of `jahr` (explicit only): AfA expense to the asset
/// account per asset, noted per asset and year. Books nothing that is booked
/// already; refused in a locked period.
pub async fn book(db: &Db, actor: &Actor, jahr: i32) -> Result<Depreciation> {
    require(&*db.schema().await)?;
    let out = crate::db::retry_deadlock(|| async {
        let mut tx = db.begin(&actor.user).await?;
        let mut plan = plan_tx(&mut tx, jahr, true).await?;
        if plan.gesperrt {
            return Err(conflict(plan.hinweise.first().cloned().unwrap_or_else(|| "Periode festgeschrieben".into())));
        }
        for l in &mut plan.positionen {
            let text = booking_text(jahr, l);
            let nr = post_afa_tx(&mut tx, actor, l.anlage_id, jahr, plan.belegdatum, (&l.soll_konto, &l.haben_konto, &l.kontenrahmen), l.betrag, text).await?;
            l.buchungsnr = Some(nr.clone());
            plan.buchungen.push(nr);
        }
        tx.commit().await?;
        Ok(plan)
    })
    .await?;
    tracing::info!("AfA {jahr} gebucht: {} Anlagen, {} ({}; {})", out.positionen.len(), journal::money(out.summe), out.buchungen.join(", "), actor.user);
    Ok(out)
}

#[cfg(test)]
#[path = "fixedassets_tests.rs"]
pub(crate) mod tests;
