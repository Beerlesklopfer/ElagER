// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Locking periods of the journal (phase J3 of `docs/BUCHHALTUNG.md`).
//!
//! * A period is a calendar month (`JJJJ-MM`). Locked months are rows of
//!   `elager_periode`; they are never changed or removed (trigger).
//! * Locked only **forwards and gap-free**: the next month is the one after
//!   the last locked month; the very first is the month of the earliest
//!   booking (without bookings: the previous month). Only months that have
//!   ended. The trigger of `elager_periode` enforces the same order, and the
//!   trigger of `elager_buchung` refuses every booking dated in or before a
//!   locked month (also direct SQL); `journal::post` moves automatic
//!   bookings out of locked months first (below).
//! * The mode (`manuell` or `automatisch` with a deadline in days after the
//!   end of the month) is chosen once in Einstellungen → Betrieb
//!   (`sales_company::set_period_lock`, fixed by trigger). Manual: a warning
//!   lists open months that ended more than two months ago. Automatic:
//!   [`auto_lock`] (hourly from the server) locks every month whose deadline
//!   has passed, in order – but only after a first month was locked by hand,
//!   and never a month with incoming documents still `neu` or invoice or
//!   offer drafts dated in it: it stops there (gap-free) and the status says
//!   why. Locking by hand is possible in both modes.
//! * "Today" is the server's local date in Rust; the trigger of
//!   `elager_periode` compares with the database's current date. Around
//!   midnight of a month's end the two may differ for a moment: the trigger
//!   then refuses what Rust allowed (never the other way round, as long as
//!   the database clock is not behind).
//! * A booking dated in a locked month: automatic ones are moved to the first
//!   day of the first open month (`journal::post`), manual ones refused.
//! * No MCP tool locks a period (concept); the GUI asks with a summary first.

use super::journal;
use super::ledger::month_end;
use super::sales_company::{self, PeriodLock};
use super::{conflict, invalid, Actor};
use crate::db::{Db, RowExt, Tx, Value};
use anyhow::Result;
use chrono::{Months, NaiveDate};
use rust_decimal::Decimal;
use serde::Serialize;

pub const TABLE: &str = "elager_periode";

/// The automatic run's user.
pub const AUTO_USER: &str = "ElageR (automatisch)";

/// A locked month.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Locked {
    pub periode: String,
    pub am: Option<String>,
    pub von: Option<String>,
}

/// State of the period lock.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    /// chosen mode (None: not chosen yet, Einstellungen → Betrieb)
    pub art: Option<PeriodLock>,
    pub festgeschrieben: Vec<Locked>,
    pub letzte: Option<String>,
    /// the month that is locked next
    pub naechste: Option<String>,
    /// it has ended and can be locked now
    pub naechste_moeglich: bool,
    /// manual mode: open months that ended more than two months ago
    pub offen_alt: Vec<String>,
    /// automatic mode: months whose deadline has passed
    pub faellig: Vec<String>,
    pub warnung: Option<String>,
    /// automatic mode: why nothing (more) is locked automatically
    pub auto_hinweis: Option<String>,
}

/// The date a booking dated `datum` gets (B1 of the review of #191).
#[derive(Debug, Clone, Serialize)]
pub struct BookingDate {
    pub datum: NaiveDate,
    /// differs from `datum` when that lies in a locked month
    pub gebucht_am: NaiveDate,
    /// the note for the GUI when moved
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hinweis: Option<String>,
}

/// Where an automatic booking dated `datum` lands (payments, reversals,
/// releases): in a locked month on the first day of the first open one.
pub async fn booking_date(db: &Db, datum: NaiveDate) -> Result<BookingDate> {
    let mut out = BookingDate { datum, gebucht_am: datum, hinweis: None };
    if !journal::available(&*db.schema().await) {
        return Ok(out);
    }
    let mut tx = db.begin_read().await?;
    if let Some(on) = journal::shifted_date(&mut tx, datum).await? {
        out.gebucht_am = on;
        out.hinweis = Some(format!(
            "{} liegt in einer festgeschriebenen Periode: gebucht wird zum {} (Buchungstext „{}“)",
            super::einvoice::de_date(datum),
            super::einvoice::de_date(on),
            journal::late_note(datum)
        ));
    }
    Ok(out)
}

/// Why month `p` is not locked automatically: incoming documents still `neu`
/// or invoice / offer drafts dated in it.
async fn blockers_tx(tx: &mut Tx, p: &str) -> Result<Option<String>> {
    let first = first_day(p)?;
    let (a, b) = (Value::Date(first), Value::Date(month_end(first)));
    let mut why = Vec::new();
    if tx.schema.has_table(super::incoming::TABLE) {
        let n: Vec<String> = tx
            .query(&format!("SELECT Belegnr FROM {} WHERE Status = 'neu' AND Belegdatum >= ? AND Belegdatum <= ? ORDER BY Belegnr", super::incoming::TABLE), &[a.clone(), b.clone()])
            .await?
            .iter()
            .filter_map(|r| r.text("belegnr"))
            .collect();
        if !n.is_empty() {
            why.push(format!("Eingangsbelege noch neu: {}", n.join(", ")));
        }
    }
    for (table, what) in [("elager_rechnung", "Rechnungsentwürfe"), ("elager_angebot", "Angebotsentwürfe")] {
        if tx.schema.has_table(table) {
            let n = tx.scalar(&format!("SELECT COUNT(*) FROM {table} WHERE Status = 'Entwurf' AND Datum >= ? AND Datum <= ?"), &[a.clone(), b.clone()]).await?.as_i64().unwrap_or(0);
            if n > 0 {
                why.push(format!("{n} {what}"));
            }
        }
    }
    Ok((!why.is_empty()).then(|| format!("{p} wird nicht automatisch festgeschrieben: {} – erst erledigen (Freigeben, Verwerfen, Ausstellen) oder von Hand festschreiben", why.join("; "))))
}

/// First day of `JJJJ-MM`.
pub fn first_day(p: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(&format!("{}-01", p.trim()), "%Y-%m-%d")
        .ok()
        .filter(|_| p.trim().len() == 7)
        .ok_or_else(|| invalid(format!("Periode „{p}“: JJJJ-MM erwartet (z. B. 2026-11)")))
}

fn next_month(p: &str) -> Result<String> {
    Ok(journal::period(first_day(p)? + Months::new(1)))
}

async fn locked_tx(tx: &mut Tx) -> Result<Vec<Locked>> {
    Ok(tx
        .query(&format!("SELECT Periode, Festgeschrieben_Am, Festgeschrieben_Von FROM {TABLE} ORDER BY Periode"), &[])
        .await?
        .iter()
        .map(|r| Locked { periode: r.text("periode").unwrap_or_default(), am: r.text("festgeschrieben_am"), von: r.text("festgeschrieben_von") })
        .collect())
}

/// The month locked next: after the last locked one, else the month of the
/// earliest booking, else the previous month.
async fn next_tx(tx: &mut Tx, today: NaiveDate) -> Result<String> {
    if let Some(last) = journal::last_locked_tx(tx).await? {
        return next_month(&last);
    }
    let first = tx.query_one(&format!("SELECT MIN(Periode) AS p FROM {}", journal::TABLE), &[]).await?.and_then(|r| r.text("p")).filter(|p| !p.is_empty());
    Ok(match first {
        Some(p) => p,
        None => journal::period(today - Months::new(1)),
    })
}

/// The open months from `next` that ended before `today` and satisfy `due`.
fn open_months(next: &str, today: NaiveDate, due: impl Fn(NaiveDate) -> bool) -> Result<Vec<String>> {
    let current = journal::period(today);
    let mut out = Vec::new();
    let mut p = next.to_string();
    while p < current && out.len() < 600 {
        let end = month_end(first_day(&p)?);
        if !due(end) {
            break;
        }
        out.push(p.clone());
        p = next_month(&p)?;
    }
    Ok(out)
}

async fn status_tx(tx: &mut Tx, today: NaiveDate) -> Result<Status> {
    let art = sales_company::period_lock_read_tx(tx).await?;
    let festgeschrieben = locked_tx(tx).await?;
    let letzte = festgeschrieben.last().map(|l| l.periode.clone());
    let naechste = next_tx(tx, today).await?;
    let naechste_moeglich = naechste < journal::period(today);
    let manual_first = letzte.is_none();
    let mut st = Status { art: art.clone(), festgeschrieben, letzte, naechste: Some(naechste.clone()), naechste_moeglich, offen_alt: vec![], faellig: vec![], warnung: None, auto_hinweis: None };
    match art.as_ref().map(|a| a.art.as_str()) {
        Some("automatisch") => {
            let days = art.as_ref().and_then(|a| a.frist_tage).unwrap_or(0);
            st.faellig = open_months(&naechste, today, |end| end + chrono::Duration::days(days) < today)?;
            st.auto_hinweis = if manual_first {
                Some("Die Automatik beginnt erst, wenn ein Monat von Hand festgeschrieben ist".into())
            } else {
                match st.faellig.first() {
                    Some(p) => blockers_tx(tx, p).await?,
                    None => None,
                }
            };
        }
        Some(_) => {
            st.offen_alt = open_months(&naechste, today, |end| end.checked_add_months(Months::new(2)).is_some_and(|d| d < today))?;
            if !st.offen_alt.is_empty() {
                st.warnung = Some(format!(
                    "{} offene Monate sind älter als 2 Monate ({}{}): bitte prüfen und festschreiben",
                    st.offen_alt.len(),
                    st.offen_alt[0],
                    if st.offen_alt.len() > 1 { format!(" bis {}", st.offen_alt[st.offen_alt.len() - 1]) } else { String::new() }
                ));
            }
        }
        None => st.warnung = Some("Die Art der Festschreibung ist noch nicht gewählt (Einstellungen → Betrieb)".into()),
    }
    Ok(st)
}

/// The state of the period lock.
pub async fn status(db: &Db) -> Result<Status> {
    if !journal::available(&*db.schema().await) {
        return Err(conflict("Das Buchungsjournal fehlt (ElagER-Erweiterung v32)"));
    }
    let mut tx = db.begin_read().await?;
    status_tx(&mut tx, super::today()).await
}

/// What locking `periode` means (for the confirmation).
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub periode: String,
    /// it is the next month and has ended
    pub moeglich: bool,
    pub grund: Option<String>,
    pub buchungen: usize,
    pub summe: Decimal,
    /// incoming documents not yet released dated up to the end of the month:
    /// they can no longer be booked with that date
    pub belege_neu: Vec<String>,
    /// invoice drafts dated up to the end of the month
    pub entwuerfe: usize,
    pub hinweise: Vec<String>,
}

async fn summary_tx(tx: &mut Tx, periode: &str, today: NaiveDate) -> Result<Summary> {
    let first = first_day(periode)?;
    let p = journal::period(first);
    let end = month_end(first);
    let next = next_tx(tx, today).await?;
    let grund = if journal::last_locked_tx(tx).await?.is_some_and(|l| p <= l) {
        Some(format!("{p} ist schon festgeschrieben"))
    } else if p != next {
        Some(format!("Festschreiben nur lückenlos vorwärts: als Nächstes ist {next} dran"))
    } else if p >= journal::period(today) {
        Some(format!("{p} ist noch nicht abgelaufen"))
    } else {
        None
    };
    let rows = tx.query(&format!("SELECT Betrag FROM {} WHERE Periode = ?", journal::TABLE), &[Value::Text(p.clone())]).await?;
    let mut summe = Decimal::ZERO;
    for r in &rows {
        summe += super::invoice::dec(r, "betrag")?.unwrap_or_default();
    }
    let mut belege_neu = Vec::new();
    if tx.schema.has_table(super::incoming::TABLE) {
        belege_neu = tx
            .query(
                &format!("SELECT Belegnr FROM {} WHERE Status = 'neu' AND Belegdatum <= ? ORDER BY Belegnr", super::incoming::TABLE),
                &[Value::Date(end)],
            )
            .await?
            .iter()
            .filter_map(|r| r.text("belegnr"))
            .collect();
    }
    let entwuerfe = tx
        .scalar("SELECT COUNT(*) FROM elager_rechnung WHERE Status = 'Entwurf' AND Datum <= ?", &[Value::Date(end)])
        .await
        .ok()
        .and_then(|v| v.as_i64())
        .unwrap_or(0) as usize;
    let mut hinweise = vec![format!(
        "Danach ist keine manuelle Buchung mit Belegdatum bis {} mehr möglich; spätere automatische Buchungen (Freigabe, Zahlung, Storno) zu Belegen aus diesem Zeitraum landen im ersten offenen Monat (mit „Beleg vom …“ im Text). Nicht umkehrbar.",
        super::einvoice::de_date(end)
    )];
    if !belege_neu.is_empty() {
        hinweise.push(format!("{} Eingangsbeleg(e) mit Belegdatum bis {} sind noch nicht freigegeben: {}", belege_neu.len(), super::einvoice::de_date(end), belege_neu.join(", ")));
    }
    Ok(Summary {
        periode: p,
        moeglich: grund.is_none(),
        grund,
        buchungen: rows.len(),
        summe: crate::db::decimal::fixed(summe, crate::db::decimal::Scale::Money),
        belege_neu,
        entwuerfe,
        hinweise,
    })
}

/// The summary shown before locking `periode`.
pub async fn summary(db: &Db, periode: &str) -> Result<Summary> {
    if !journal::available(&*db.schema().await) {
        return Err(conflict("Das Buchungsjournal fehlt (ElagER-Erweiterung v32)"));
    }
    let mut tx = db.begin_read().await?;
    summary_tx(&mut tx, periode, super::today()).await
}

/// Locks `periode` in `tx` (checked first; the trigger checks the same).
async fn lock_tx(tx: &mut Tx, user: &str, periode: &str, today: NaiveDate) -> Result<()> {
    let s = summary_tx(tx, periode, today).await?;
    if let Some(g) = s.grund {
        return Err(conflict(g));
    }
    tx.execute(
        &format!("INSERT INTO {TABLE} (Periode, Festgeschrieben_Am, Festgeschrieben_Von) VALUES (?, ?, ?)"),
        &[Value::Text(s.periode.clone()), Value::DateTime(crate::db::value::now()), Value::Text(user.chars().take(100).collect())],
    )
    .await?;
    Ok(())
}

/// Locks month `periode` for good (the next one, ended). Needs the mode to be
/// chosen. Never through MCP.
pub async fn lock(db: &Db, actor: &Actor, periode: &str) -> Result<Status> {
    if !journal::available(&*db.schema().await) {
        return Err(conflict("Das Buchungsjournal fehlt (ElagER-Erweiterung v32)"));
    }
    let mut tx = db.begin(&actor.user).await?;
    if sales_company::period_lock_read_tx(&mut tx).await?.is_none() {
        return Err(conflict("Erst die Art der Festschreibung wählen (Einstellungen → Betrieb)"));
    }
    // serialize locking (the company rows are the anchor)
    sales_company::lock_versions_pub(&mut tx).await?;
    let today = super::today();
    lock_tx(&mut tx, &actor.user, periode, today).await?;
    tx.commit().await?;
    tracing::info!("Periode {periode} festgeschrieben ({})", actor.user);
    let mut tx = db.begin_read().await?;
    status_tx(&mut tx, today).await
}

/// Automatic mode: locks every month whose deadline has passed, in order.
/// Returns the months locked now (none in manual mode).
pub async fn auto_lock(db: &Db) -> Result<Vec<String>> {
    auto_lock_on(db, super::today()).await
}

pub(crate) async fn auto_lock_on(db: &Db, today: NaiveDate) -> Result<Vec<String>> {
    if db.readonly || !journal::available(&*db.schema().await) || !db.schema().await.has_col("elager_firma", "Festschreibung_Art") {
        return Ok(Vec::new());
    }
    let mut done = Vec::new();
    let mut tx = db.begin(AUTO_USER).await?;
    let art = sales_company::period_lock_read_tx(&mut tx).await?;
    let Some(PeriodLock { art, frist_tage: Some(days) }) = art else { return Ok(done) };
    if art != "automatisch" {
        return Ok(done);
    }
    sales_company::lock_versions_pub(&mut tx).await?;
    // only after a first month was locked by hand
    if journal::last_locked_tx(&mut tx).await?.is_none() {
        return Ok(done);
    }
    let next = next_tx(&mut tx, today).await?;
    for p in open_months(&next, today, |end| end + chrono::Duration::days(days) < today)? {
        // open documents or drafts in the month: stop here (gap-free)
        if let Some(why) = blockers_tx(&mut tx, &p).await? {
            tracing::warn!("Automatische Festschreibung: {why}");
            break;
        }
        lock_tx(&mut tx, AUTO_USER, &p, today).await?;
        done.push(p);
    }
    tx.commit().await?;
    if !done.is_empty() {
        tracing::info!("Perioden automatisch festgeschrieben: {}", done.join(", "));
    }
    Ok(done)
}

/// Starts the hourly automatic lock (first run one minute after the start).
pub fn spawn(db: Db) {
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        let mut every = tokio::time::interval(std::time::Duration::from_secs(3600));
        loop {
            every.tick().await;
            if let Err(e) = auto_lock(&db).await {
                tracing::warn!("Automatische Festschreibung: {e:#}");
            }
        }
    });
}
