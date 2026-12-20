// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Chart administration (Kontenrahmen-Verwaltung, PLAN J7, DDL v48 in
//! `db::ddl_konten`; concept: `docs/BUCHHALTUNG.md`, "Kontenrahmen-Verwaltung").
//! Reading and filtering is `ledger::accounts`.
//!
//! * **Edit** ([`update`]): designation, type, EÜR line, the flag "Steuerberater
//!   prüft" (`StB_Pruefen`) and active. The journal stores account numbers
//!   only: a new designation changes what reports, sheets and the DATEV export
//!   show, never a booking. A new type of an account with bookings changes how
//!   the reports classify them (also in locked periods): refused unless
//!   confirmed (`typ_bestaetigt`).
//! * **Own accounts** ([`create`], origin `eigen`): the number has the length
//!   of the chart's accounts (4 for SKR03/SKR04; personal accounts are longer),
//!   no duplicates; the class is the first digit.
//! * **Deactivate instead of delete**: a deactivated account is refused for
//!   manual bookings and mappings, the reports keep it. Refused while a booking
//!   case is mapped to it or an active fixed asset is on it. [`delete`] only
//!   for an own account without bookings, mapping or asset; accounts of the
//!   template are never deleted (the next upgrade would add them again).
//! * **Mapping** ([`check_mapping_target`], used by
//!   `sales_company::set_account` and the mapping import): never to a
//!   deactivated account or one whose type does not fit the booking case.
//! * **Template sync** ([`sync`]): new accounts of the shipped template are
//!   added; a field is updated only where the row still has the template value
//!   it was last aligned with (`Vorlage_*`), so the user's own changes stay;
//!   the type of a booked account only with confirmation. Preview first.
//! * **CSV** ([`export_csv`], [`import_csv`]): the template's columns plus
//!   `StB_Pruefen` and `Aktiv`; the import previews (dry run) by default and
//!   never changes the type of a booked account without confirmation.
//!
//! Every change goes through the stamp/audit triggers of `elager_konto` (v38)
//! and `elager_konto_zuordnung` (v24): the Änderungsprotokoll records it.

use super::ledger::{self, Account, ChartInfo, ChartRow, TABLE};
use super::sales_company;
use super::{conflict, invalid, not_found, Actor};
use crate::db::crud::{self, Data};
use crate::db::{Db, Row, RowExt, Tx, Value};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

const NEEDS_V48: &str = "Die Kontenrahmen-Verwaltung fehlt (ElagER-Erweiterung v48): ElagER einmal mit beschreibbarer Datenbank starten";

/// Origin (`Quelle`) of an account the user created.
pub const OWN: &str = "eigen";

/// The columns of the CSV export (and import).
pub const CSV_HEADER: &str = "Kontenrahmen;Konto;Bezeichnung;Typ;Klasse;EUER_Zeile;Quelle;StB_Pruefen;Aktiv";

/// A present key (also `null`) is `Some`, a missing one `None`.
pub fn some_value<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Ok(Some(Option::<String>::deserialize(d)?))
}

async fn ensure(db: &Db) -> Result<()> {
    if !ledger::has_v48(&*db.schema().await) {
        return Err(conflict(NEEDS_V48));
    }
    Ok(())
}

fn text_of(r: &Row, k: &str) -> Option<String> {
    r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn flag_of(r: &Row, k: &str) -> bool {
    r.int(k).is_some_and(|v| v != 0)
}

/// Account `id` with its derived fields, in `tx`.
async fn load_tx(tx: &mut Tx, id: i64) -> Result<Account> {
    let r = tx
        .query_one(&format!("SELECT {} FROM {TABLE} WHERE ID = ?", ledger::cols(&tx.schema)), &[Value::Int(id)])
        .await?
        .ok_or_else(|| not_found(format!("Konto #{id} nicht gefunden")))?;
    let mut a = ledger::account_of(&r);
    let info = ChartInfo::load(tx).await?;
    let booked = ledger::booked(tx, &a.kontenrahmen).await?;
    ledger::complete(&mut a, &info, &booked);
    Ok(a)
}

/// Account `id` with its booking cases, bookings and origin.
pub async fn get(db: &Db, id: i64) -> Result<Account> {
    if !ledger::available(&*db.schema().await) {
        return Err(conflict("Der vollständige Kontenrahmen fehlt (ElagER-Erweiterung v38)"));
    }
    let mut tx = db.begin_read().await?;
    load_tx(&mut tx, id).await
}

/// The id of account `konto` in `chart` (default: the chart valid today).
pub async fn find(db: &Db, chart: Option<&str>, konto: &str) -> Result<i64> {
    let chart = match chart.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => sales_company::check_chart(c)?,
        None => ledger::current_chart(db).await?,
    };
    let k = konto.trim();
    db.query_one(&format!("SELECT ID FROM {TABLE} WHERE Kontenrahmen = ? AND Konto = ?"), &[Value::Text(chart.clone()), Value::Text(k.into())])
        .await?
        .and_then(|r| r.int("id"))
        .ok_or_else(|| not_found(format!("Konto {k} gibt es im Kontenrahmen {chart} nicht")))
}

// ---------------------------------------------------------------------------
// Edit, create, deactivate, delete
// ---------------------------------------------------------------------------

/// Fields of [`update`]; a missing field stays, `null` clears (type, EÜR line).
#[derive(Debug, Default, Clone, Deserialize)]
pub struct AccountUpdate {
    #[serde(default, deserialize_with = "some_value")]
    pub bezeichnung: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_value")]
    pub typ: Option<Option<String>>,
    #[serde(default, deserialize_with = "some_value")]
    pub euer_zeile: Option<Option<String>>,
    #[serde(default)]
    pub stb_pruefen: Option<bool>,
    #[serde(default)]
    pub aktiv: Option<bool>,
    /// the user confirmed a new type of an account with bookings
    #[serde(default)]
    pub typ_bestaetigt: bool,
}

/// Err when `s` holds a control character (line break, tab …): one line
/// per account in the CSV export, no hidden characters in reports.
fn no_control(s: &str, what: &str) -> Result<()> {
    match s.chars().find(|c| c.is_control()) {
        Some(c) => Err(invalid(format!("{what}: Steuerzeichen (U+{:04X}, z. B. Zeilenumbruch oder Tabulator) sind nicht erlaubt", c as u32))),
        None => Ok(()),
    }
}

fn check_name(b: &str) -> Result<(String, bool)> {
    no_control(b, "Bezeichnung")?;
    let (name, flag) = ledger::split_flag(b);
    if name.is_empty() {
        return Err(invalid("Bezeichnung darf nicht leer sein"));
    }
    if name.chars().count() > 250 {
        return Err(invalid("Bezeichnung: höchstens 250 Zeichen"));
    }
    Ok((name, flag))
}

fn check_line(z: Option<&str>) -> Result<Option<String>> {
    if let Some(z) = z {
        no_control(z, "Zeile der Anlage EÜR")?;
    }
    let z = z.map(str::trim).filter(|z| !z.is_empty()).map(str::to_string);
    if z.as_ref().is_some_and(|z| z.chars().count() > 150) {
        return Err(invalid("Zeile der Anlage EÜR: höchstens 150 Zeichen"));
    }
    Ok(z)
}

/// The booking cases of `chart` whose type does not fit type `typ`.
fn misfit_cases(cases: &[String], typ: Option<&str>) -> Vec<String> {
    let Some(t) = typ else { return Vec::new() };
    cases.iter().filter(|c| ledger::type_of_case(c).is_some_and(|ct| ct != t)).cloned().collect()
}

/// The asset register names the account (an active asset: the yearly
/// depreciation run books on it).
async fn asset_on(tx: &mut Tx, chart: &str, konto: &str, active_only: bool) -> Result<Option<String>> {
    if !super::fixedassets::available(&tx.schema) {
        return Ok(None);
    }
    let cond = if active_only { " AND Status = 'aktiv'" } else { "" };
    Ok(tx
        .query_one(
            &format!("SELECT Bezeichnung FROM {} WHERE Kontenrahmen = ? AND Konto = ?{cond} ORDER BY ID LIMIT 1", super::fixedassets::TABLE),
            &[Value::Text(chart.into()), Value::Text(konto.into())],
        )
        .await?
        .map(|r| text_of(&r, "bezeichnung").unwrap_or_default()))
}

/// Changes account `id`: designation (a trailing " (Steuerberater prüft)"
/// sets the flag), type, EÜR line, flag, active. See the module notes for
/// the rules.
pub async fn update(db: &Db, actor: &Actor, id: i64, u: &AccountUpdate) -> Result<Account> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    crud::lock_row(&mut tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Konto #{id} nicht gefunden")))?;
    let cur = load_tx(&mut tx, id).await?;
    let konto = cur.konto.clone();
    let mut d = Data::new();
    if let Some(b) = &u.bezeichnung {
        let (name, flag) = check_name(b.as_deref().unwrap_or(""))?;
        if cur.bezeichnung.as_deref() != Some(name.as_str()) {
            d.insert("bezeichnung".into(), Value::Text(name));
        }
        if flag && u.stb_pruefen.is_none() && !cur.stb_pruefen {
            d.insert("stb_pruefen".into(), Value::Int(1));
        }
    }
    if let Some(t) = &u.typ {
        let t = ledger::check_type(t.as_deref().unwrap_or(""))?;
        if t != cur.typ {
            if cur.bebucht && !u.typ_bestaetigt {
                return Err(conflict(format!(
                    "Konto {konto} hat Buchungen: ein anderer Typ ({} statt {}) ordnet sie in EÜR, Summen- und Saldenliste und Kontenblatt neu ein, auch in festgeschriebenen Zeiträumen – nur mit ausdrücklicher Bestätigung (typ_bestaetigt)",
                    t.as_deref().unwrap_or("unbekannt"),
                    cur.typ.as_deref().unwrap_or("unbekannt")
                )));
            }
            let bad = misfit_cases(&cur.buchungsfaelle, t.as_deref());
            if !bad.is_empty() {
                return Err(invalid(format!(
                    "Konto {konto} ist dem Buchungsfall {} zugeordnet, der ein anderes Konto verlangt als Typ {}: erst die Zuordnung ändern",
                    bad.join(", "),
                    t.as_deref().unwrap_or("unbekannt")
                )));
            }
            d.insert("typ".into(), t.map(Value::Text).unwrap_or(Value::Null));
        }
    }
    if let Some(z) = &u.euer_zeile {
        let z = check_line(z.as_deref())?;
        if z != cur.euer_zeile {
            d.insert("euer_zeile".into(), z.map(Value::Text).unwrap_or(Value::Null));
        }
    }
    if let Some(f) = u.stb_pruefen {
        if f != cur.stb_pruefen {
            d.insert("stb_pruefen".into(), Value::Int(i64::from(f)));
        }
    }
    if let Some(a) = u.aktiv {
        if a != cur.aktiv {
            if !a {
                deactivation_guard(&mut tx, &cur).await?;
            }
            d.insert("aktiv".into(), Value::Int(i64::from(a)));
        }
    }
    if d.is_empty() {
        if u.bezeichnung.is_none() && u.typ.is_none() && u.euer_zeile.is_none() && u.stb_pruefen.is_none() && u.aktiv.is_none() {
            return Err(invalid("Nichts zu ändern: bezeichnung, typ, euer_zeile, stb_pruefen oder aktiv angeben"));
        }
        return Ok(cur);
    }
    crud::update(&mut tx, TABLE, id, &d).await?;
    let a = load_tx(&mut tx, id).await?;
    tx.commit().await?;
    Ok(a)
}

/// Refuses to deactivate an account a booking case or an active asset uses.
async fn deactivation_guard(tx: &mut Tx, a: &Account) -> Result<()> {
    if !a.buchungsfaelle.is_empty() {
        return Err(conflict(format!(
            "Konto {} ist dem Buchungsfall {} zugeordnet: erst die Zuordnung auf ein anderes Konto ändern, dann deaktivieren",
            a.konto,
            a.buchungsfaelle.join(", ")
        )));
    }
    if let Some(n) = asset_on(tx, &a.kontenrahmen, &a.konto, true).await? {
        return Err(conflict(format!("Konto {} ist das Anlagekonto der aktiven Anlage „{n}“: die AfA bucht darauf – nicht deaktivierbar", a.konto)));
    }
    Ok(())
}

/// Activates or deactivates account `id` (see [`update`]).
pub async fn set_active(db: &Db, actor: &Actor, id: i64, aktiv: bool) -> Result<Account> {
    update(db, actor, id, &AccountUpdate { aktiv: Some(aktiv), ..Default::default() }).await
}

/// A new own account.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct NewAccount {
    /// default: the chart valid today
    #[serde(default)]
    pub kontenrahmen: Option<String>,
    pub konto: String,
    pub bezeichnung: String,
    #[serde(default)]
    pub typ: Option<String>,
    #[serde(default)]
    pub euer_zeile: Option<String>,
    #[serde(default)]
    pub stb_pruefen: bool,
}

/// The length of the account numbers of `chart` (the most frequent one;
/// None: the chart has no accounts yet).
async fn number_length(tx: &mut Tx, chart: &str) -> Result<Option<usize>> {
    let mut n: BTreeMap<usize, usize> = BTreeMap::new();
    for r in tx.query(&format!("SELECT Konto FROM {TABLE} WHERE Kontenrahmen = ?"), &[Value::Text(chart.into())]).await? {
        if let Some(k) = text_of(&r, "konto") {
            *n.entry(k.chars().count()).or_default() += 1;
        }
    }
    Ok(n.into_iter().max_by_key(|(l, c)| (*c, std::cmp::Reverse(*l))).map(|(l, _)| l))
}

/// Checks the number of a new account of `chart`: 4–8 digits, the length of
/// the chart's accounts, not only zeros.
async fn check_new_number(tx: &mut Tx, chart: &str, konto: &str) -> Result<String> {
    let k = sales_company::check_account(konto)?;
    if let Some(l) = number_length(tx, chart).await? {
        if k.len() != l {
            return Err(invalid(format!(
                "Konto {k}: die Sachkonten im Kontenrahmen {chart} haben {l} Stellen (Nummernbereich {} bis {}); längere Nummern sind Personenkonten",
                "0".repeat(l - 1) + "1",
                "9".repeat(l)
            )));
        }
    }
    if k.chars().all(|c| c == '0') {
        return Err(invalid(format!("Konto {k}: nur Nullen ist keine Kontonummer")));
    }
    Ok(k)
}

/// Creates an own account (origin `eigen`, see the module notes).
pub async fn create(db: &Db, actor: &Actor, n: &NewAccount) -> Result<Account> {
    ensure(db).await?;
    let chart = match n.kontenrahmen.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => sales_company::check_chart(c)?,
        None => ledger::current_chart(db).await?,
    };
    let (name, flag) = check_name(&n.bezeichnung)?;
    let typ = ledger::check_type(n.typ.as_deref().unwrap_or(""))?;
    let line = check_line(n.euer_zeile.as_deref())?;
    let mut tx = db.begin(&actor.user).await?;
    let konto = check_new_number(&mut tx, &chart, &n.konto).await?;
    if let Some(r) = tx
        .query_one(&format!("SELECT Bezeichnung FROM {TABLE} WHERE Kontenrahmen = ? AND Konto = ?"), &[Value::Text(chart.clone()), Value::Text(konto.clone())])
        .await?
    {
        return Err(conflict(format!("Konto {konto} gibt es im Kontenrahmen {chart} schon ({})", text_of(&r, "bezeichnung").unwrap_or_default())));
    }
    let klasse = konto.chars().next().and_then(|c| c.to_digit(10)).map(i64::from);
    let d = crate::data! {
        "kontenrahmen" => chart.clone(), "konto" => konto.clone(), "bezeichnung" => name,
        "typ" => typ.map(Value::Text).unwrap_or(Value::Null),
        "klasse" => klasse.map(Value::Int).unwrap_or(Value::Null),
        "euer_zeile" => line.map(Value::Text).unwrap_or(Value::Null),
        "quelle" => OWN, "aktiv" => 1i64, "stb_pruefen" => i64::from(n.stb_pruefen || flag), "vorlage_stand" => 0i64,
    };
    let id = match crud::insert(&mut tx, TABLE, &d).await {
        Ok(id) => id,
        Err(e) if is_unique_violation(&e) => return Err(conflict(format!("Konto {konto} wurde gerade angelegt – bitte neu laden"))),
        Err(e) => return Err(e),
    };
    let a = load_tx(&mut tx, id).await?;
    tx.commit().await?;
    Ok(a)
}

fn is_unique_violation(e: &anyhow::Error) -> bool {
    let m = format!("{e:#}").to_lowercase();
    m.contains("unique") || m.contains("duplicate")
}

/// Deletes an own account without bookings, mapping or asset; every other
/// one can only be deactivated.
pub async fn delete(db: &Db, actor: &Actor, id: i64) -> Result<()> {
    ensure(db).await?;
    let mut tx = db.begin(&actor.user).await?;
    crud::lock_row(&mut tx, TABLE, id).await?.ok_or_else(|| not_found(format!("Konto #{id} nicht gefunden")))?;
    let a = load_tx(&mut tx, id).await?;
    let k = &a.konto;
    if a.vorlage {
        return Err(conflict(format!("Konto {k} stammt aus der mitgelieferten Vorlage: nicht löschbar (das nächste Upgrade legte es wieder an) – deaktivieren")));
    }
    if a.bebucht {
        return Err(conflict(format!("Konto {k} hat Buchungen: bebuchte Konten sind nie löschbar – deaktivieren")));
    }
    if !a.buchungsfaelle.is_empty() {
        return Err(conflict(format!("Konto {k} ist dem Buchungsfall {} zugeordnet: erst die Zuordnung ändern", a.buchungsfaelle.join(", "))));
    }
    if let Some(n) = asset_on(&mut tx, &a.kontenrahmen, k, false).await? {
        return Err(conflict(format!("Konto {k} steht im Anlagenverzeichnis („{n}“): nicht löschbar – deaktivieren")));
    }
    crud::delete(&mut tx, TABLE, id).await?;
    tx.commit().await?;
    Ok(())
}

/// A mapping of booking case `case` to account `konto` of `chart` is allowed:
/// the account is active and its type fits the case (an account the chart
/// lacks is added by the mapping, `ledger::ensure_account_tx`).
pub(crate) async fn check_mapping_target(tx: &mut Tx, chart: &str, case: &str, konto: &str) -> Result<()> {
    if !ledger::available(&tx.schema) {
        return Ok(());
    }
    let v48 = ledger::has_v48(&tx.schema);
    let cols = if v48 { "Typ, Aktiv" } else { "Typ" };
    let Some(r) = tx.query_one(&format!("SELECT {cols} FROM {TABLE} WHERE Kontenrahmen = ? AND Konto = ?"), &[Value::Text(chart.into()), Value::Text(konto.into())]).await? else {
        return Ok(());
    };
    if v48 && r.int("aktiv").is_some_and(|a| a == 0) {
        return Err(conflict(format!("Konto {konto} ist deaktiviert (Einstellungen → Kontenrahmen): erst aktivieren oder ein anderes Konto zuordnen")));
    }
    if let (Some(t), Some(ct)) = (text_of(&r, "typ"), ledger::type_of_case(case)) {
        if t != ct {
            return Err(invalid(format!("Konto {konto} hat den Typ {t}, der Buchungsfall {case} verlangt ein Konto vom Typ {ct}")));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Template sync
// ---------------------------------------------------------------------------

/// Options of [`sync`].
#[derive(Debug, Default, Clone, Deserialize)]
pub struct SyncOptions {
    /// default: the chart valid today
    #[serde(default)]
    pub kontenrahmen: Option<String>,
    /// false (default): preview only
    #[serde(default)]
    pub anwenden: bool,
    /// accounts whose differing fields take the template value anyway
    #[serde(default)]
    pub uebernehmen: Vec<String>,
    /// the type of an account with bookings may follow the template
    #[serde(default)]
    pub typ_bestaetigt: bool,
}

/// A field of an account that differs between the database and a template or file.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FieldDiff {
    pub kontenrahmen: String,
    pub konto: String,
    pub bezeichnung: Option<String>,
    /// bezeichnung, typ, euer_zeile, stb_pruefen, aktiv
    pub feld: String,
    /// the stored value
    pub wert: Option<String>,
    /// the template's (sync) or the file's (import) value
    pub neu: Option<String>,
    pub bebucht: bool,
}

/// Result of [`sync`].
#[derive(Debug, Default, Serialize)]
pub struct SyncReport {
    pub kontenrahmen: String,
    /// accounts of the template the chart lacks (added)
    pub neu: Vec<ChartRow>,
    /// fields the template changed and the user did not: take the template value
    pub aktualisiert: Vec<FieldDiff>,
    /// the user's own values: they stay (unless listed in `uebernehmen`)
    pub behalten: Vec<FieldDiff>,
    /// a new type of an account with bookings: only with `typ_bestaetigt`
    pub typ_bebucht: Vec<FieldDiff>,
    /// template types that conflict with the account's booking cases: never written
    pub abgelehnt: Vec<Refusal>,
    pub unveraendert: usize,
    pub angewendet: bool,
}

fn yes_no(b: bool) -> Option<String> {
    Some(if b { "1" } else { "0" }.to_string())
}

/// Aligns `chart` with the shipped template (see the module notes); without
/// `anwenden` a preview that changes nothing.
pub async fn sync(db: &Db, actor: &Actor, o: &SyncOptions) -> Result<SyncReport> {
    ensure(db).await?;
    let chart = match o.kontenrahmen.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => sales_company::check_chart(c)?,
        None => ledger::current_chart(db).await?,
    };
    let template: Vec<ChartRow> = ledger::builtin_chart().into_iter().filter(|r| r.kontenrahmen == chart).collect();
    if template.is_empty() {
        return Err(invalid(format!("Für den Kontenrahmen {chart} liefert ElagER keine Vorlage mit (nur SKR03 und SKR04)")));
    }
    let take: HashSet<String> = o.uebernehmen.iter().map(|k| k.trim().to_string()).collect();
    let mut rep = SyncReport { kontenrahmen: chart.clone(), angewendet: o.anwenden, ..Default::default() };
    let mut tx = db.begin(&actor.user).await?;
    let booked = ledger::booked(&mut tx, &chart).await?;
    let info = ChartInfo::load(&mut tx).await?;
    let mut rows: BTreeMap<String, Row> = BTreeMap::new();
    for r in tx.query(&format!("SELECT {} FROM {TABLE} WHERE Kontenrahmen = ?{}", ledger::cols(&tx.schema), tx.for_update()), &[Value::Text(chart.clone())]).await? {
        if let Some(k) = text_of(&r, "konto") {
            rows.insert(k, r);
        }
    }
    for t in template {
        let Some(r) = rows.get(&t.konto) else {
            if o.anwenden {
                let d = crate::data! {
                    "kontenrahmen" => chart.clone(), "konto" => t.konto.clone(),
                    "bezeichnung" => t.bezeichnung.clone().map(Value::Text).unwrap_or(Value::Null),
                    "typ" => t.typ.clone().map(Value::Text).unwrap_or(Value::Null),
                    "klasse" => t.klasse.map(Value::Int).unwrap_or(Value::Null),
                    "euer_zeile" => t.euer_zeile.clone().map(Value::Text).unwrap_or(Value::Null),
                    "quelle" => t.quelle.clone(), "aktiv" => 1i64, "stb_pruefen" => i64::from(t.pruefen),
                    "vorlage_stand" => 1i64,
                    "vorlage_bezeichnung" => t.bezeichnung.clone().map(Value::Text).unwrap_or(Value::Null),
                    "vorlage_typ" => t.typ.clone().map(Value::Text).unwrap_or(Value::Null),
                    "vorlage_euer_zeile" => t.euer_zeile.clone().map(Value::Text).unwrap_or(Value::Null),
                    "vorlage_pruefen" => i64::from(t.pruefen),
                };
                crud::insert(&mut tx, TABLE, &d).await?;
            }
            rep.neu.push(t);
            continue;
        };
        let id = r.int("id").unwrap_or_default();
        let known = flag_of(r, "vorlage_stand");
        let bebucht = booked.contains(&t.konto);
        let take_all = take.contains(&t.konto);
        let name = text_of(r, "bezeichnung");
        let mut acc = ledger::account_of(r);
        ledger::complete(&mut acc, &info, &booked);
        // (field, column, stored, base, template)
        let fields: [(&str, &str, Option<String>, Option<String>, Option<String>); 4] = [
            ("bezeichnung", "vorlage_bezeichnung", name.clone(), text_of(r, "vorlage_bezeichnung"), t.bezeichnung.clone()),
            ("typ", "vorlage_typ", text_of(r, "typ"), text_of(r, "vorlage_typ"), t.typ.clone()),
            ("euer_zeile", "vorlage_euer_zeile", text_of(r, "euer_zeile"), text_of(r, "vorlage_euer_zeile"), t.euer_zeile.clone()),
            ("stb_pruefen", "vorlage_pruefen", yes_no(flag_of(r, "stb_pruefen")), yes_no(flag_of(r, "vorlage_pruefen")), yes_no(t.pruefen)),
        ];
        let mut d = Data::new();
        let mut base = Data::new();
        let mut reported = false;
        for (f, col, cur, old, tpl) in fields {
            let val = |v: &Option<String>| match f {
                "stb_pruefen" => Value::Int(i64::from(v.as_deref() == Some("1"))),
                _ => v.clone().map(Value::Text).unwrap_or(Value::Null),
            };
            let diff = FieldDiff { kontenrahmen: chart.clone(), konto: t.konto.clone(), bezeichnung: name.clone(), feld: f.into(), wert: cur.clone(), neu: tpl.clone(), bebucht };
            if cur == tpl {
                if !known || old != tpl {
                    base.insert(col.into(), val(&tpl));
                }
                continue;
            }
            reported = true;
            let own = !known || cur != old;
            if own && !take_all {
                rep.behalten.push(diff);
                base.insert(col.into(), val(&tpl));
                continue;
            }
            let bad = if f == "typ" { misfit_cases(&acc.buchungsfaelle, tpl.as_deref()) } else { Vec::new() };
            if !bad.is_empty() {
                rep.abgelehnt.push(Refusal {
                    kontenrahmen: chart.clone(),
                    konto: t.konto.clone(),
                    grund: format!(
                        "Typ {} aus der Vorlage passt nicht zum zugeordneten Buchungsfall {}: der Typ bleibt {} (erst die Zuordnung ändern)",
                        tpl.as_deref().unwrap_or("leer"),
                        bad.join(", "),
                        cur.as_deref().unwrap_or("leer")
                    ),
                });
                // stays pending: the base keeps the stored type
                base.insert(col.into(), val(&cur));
                continue;
            }
            if f == "typ" && bebucht && !o.typ_bestaetigt {
                rep.typ_bebucht.push(diff);
                // stays pending: the base keeps the stored type
                base.insert(col.into(), val(&cur));
                continue;
            }
            d.insert(f.into(), val(&tpl));
            base.insert(col.into(), val(&tpl));
            rep.aktualisiert.push(diff);
        }
        if !reported {
            rep.unveraendert += 1;
        }
        if o.anwenden && (!d.is_empty() || !base.is_empty() || !known) {
            if !known {
                // every base column gets a value: the unchanged ones the template's
                for (col, v) in [
                    ("vorlage_bezeichnung", t.bezeichnung.clone().map(Value::Text).unwrap_or(Value::Null)),
                    ("vorlage_typ", t.typ.clone().map(Value::Text).unwrap_or(Value::Null)),
                    ("vorlage_euer_zeile", t.euer_zeile.clone().map(Value::Text).unwrap_or(Value::Null)),
                    ("vorlage_pruefen", Value::Int(i64::from(t.pruefen))),
                ] {
                    base.entry(col.to_string()).or_insert(v);
                }
                base.insert("vorlage_stand".into(), Value::Int(1));
            }
            d.extend(base);
            crud::update(&mut tx, TABLE, id, &d).await?;
        }
    }
    if o.anwenden {
        tx.commit().await?;
    }
    Ok(rep)
}

// ---------------------------------------------------------------------------
// CSV export and import
// ---------------------------------------------------------------------------

/// Text cell of the export. A cell a spreadsheet would read as a formula
/// (starting with `=`, `+`, `-`, `@`) gets a leading `'` and quotes, as
/// does one that already starts with `'` before such a character;
/// [`ledger::unguard_cell`] takes exactly that `'` off again on import.
/// Control characters (only in rows stored before v48) become spaces.
fn csv_field(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s = if ledger::formula_like(&s) || s.strip_prefix('\'').is_some_and(ledger::formula_like) { format!("'{s}") } else { s };
    if s.contains(';') || s.contains('"') || s.starts_with('#') || s.starts_with('\'') || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The accounts of `chart` (default: the one valid today) as CSV (UTF-8,
/// `;`, [`CSV_HEADER`]); the import reads it back unchanged.
pub async fn export_csv(db: &Db, chart: Option<&str>) -> Result<(String, String)> {
    let f = ledger::AccountFilter { kontenrahmen: chart.map(str::to_string), limit: Some(10000), ..Default::default() };
    let list = ledger::accounts(db, &f).await?;
    let chart = match chart.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => sales_company::check_chart(c)?,
        None => ledger::current_chart(db).await?,
    };
    let mut out = format!(
        "# ElagER – Kontenrahmen {chart}, exportiert am {}. Spalten wie die Vorlage data/kontenrahmen/*_konten.csv, dazu StB_Pruefen und Aktiv (1/0).\n{CSV_HEADER}\n",
        super::today().format("%d.%m.%Y")
    );
    for a in list {
        let o = |v: &Option<String>| csv_field(v.as_deref().unwrap_or(""));
        out.push_str(&format!(
            "{};{};{};{};{};{};{};{};{}\n",
            csv_field(&a.kontenrahmen),
            a.konto,
            o(&a.bezeichnung),
            o(&a.typ),
            a.klasse.map(|k| k.to_string()).unwrap_or_default(),
            o(&a.euer_zeile),
            o(&a.quelle),
            u8::from(a.stb_pruefen),
            u8::from(a.aktiv)
        ));
    }
    Ok((chart, out))
}

/// Options of [`import_csv`].
#[derive(Debug, Clone, Deserialize)]
pub struct ImportOptions {
    /// true (default): preview only
    #[serde(default = "yes")]
    pub dry_run: bool,
    /// the type of an account with bookings may change
    #[serde(default)]
    pub typ_bestaetigt: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        ImportOptions { dry_run: true, typ_bestaetigt: false }
    }
}

fn yes() -> bool {
    true
}

/// A row of an import that was not taken.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Refusal {
    pub kontenrahmen: String,
    pub konto: String,
    pub grund: String,
}

/// Result of [`import_csv`].
#[derive(Debug, Default, Serialize)]
pub struct ImportReport {
    pub neu: Vec<ChartRow>,
    pub geaendert: Vec<FieldDiff>,
    /// a new type of an account with bookings: only with `typ_bestaetigt`
    pub typ_bebucht: Vec<FieldDiff>,
    pub abgelehnt: Vec<Refusal>,
    pub unveraendert: usize,
    pub dry_run: bool,
}

/// The lower-case column names of the CSV header (first line that is no comment).
fn header_cols(text: &str) -> Vec<String> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .map(|h| sales_company::csv_fields(h, ';').into_iter().map(|c| c.to_lowercase()).collect())
        .unwrap_or_default()
}

/// Imports a chart CSV ([`ledger::parse_chart_csv`]; the export's columns):
/// new accounts are created (number checked like [`create`]), existing ones
/// take the file's designation, type, EÜR line, flag and active – columns the
/// file lacks stay. The type of a booked account changes only with
/// `typ_bestaetigt`; deactivating or retyping against a mapping is refused
/// per row. `dry_run` (default) changes nothing. One transaction.
pub async fn import_csv(db: &Db, actor: &Actor, csv: &str, o: &ImportOptions) -> Result<ImportReport> {
    ensure(db).await?;
    if let Some(n) = csv.lines().position(|l| l.contains('\u{fffd}')) {
        return Err(invalid(format!("CSV Zeile {}: Zeichen „\u{fffd}“ – die Datei ist kein UTF-8; bitte als UTF-8 speichern", n + 1)));
    }
    let rows = ledger::parse_chart_rows(csv, true)?;
    if rows.is_empty() {
        return Err(invalid("CSV enthält keine Konten"));
    }
    let head = header_cols(csv);
    let has = |c: &str| head.iter().any(|h| h == c);
    let mut rep = ImportReport { dry_run: o.dry_run, ..Default::default() };
    let mut tx = db.begin(&actor.user).await?;
    let info = ChartInfo::load(&mut tx).await?;
    let mut booked_of: BTreeMap<String, HashSet<String>> = BTreeMap::new();
    let mut length_of: BTreeMap<String, Option<usize>> = BTreeMap::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for row in rows {
        let chart = row.kontenrahmen.clone();
        if !booked_of.contains_key(&chart) {
            let b = ledger::booked(&mut tx, &chart).await?;
            booked_of.insert(chart.clone(), b);
            let l = number_length(&mut tx, &chart).await?;
            length_of.insert(chart.clone(), l);
        }
        let refuse = |grund: String| Refusal { kontenrahmen: chart.clone(), konto: row.konto.clone(), grund };
        if !seen.insert((chart.clone(), row.konto.clone())) {
            rep.abgelehnt.push(refuse("steht mehrfach in der Datei – nur die erste Zeile zählt".into()));
            continue;
        }
        let bad = [("Bezeichnung", &row.bezeichnung), ("EÜR-Zeile", &row.euer_zeile)]
            .into_iter()
            .chain(std::iter::once(("Quelle", &Some(row.quelle.clone()))))
            .find_map(|(what, v)| v.as_deref().and_then(|v| no_control(v, what).err()));
        if let Some(e) = bad {
            rep.abgelehnt.push(refuse(e.to_string()));
            continue;
        }
        let old = tx
            .query_one(
                &format!("SELECT {} FROM {TABLE} WHERE Kontenrahmen = ? AND Konto = ?{}", ledger::cols(&tx.schema), tx.for_update()),
                &[Value::Text(chart.clone()), Value::Text(row.konto.clone())],
            )
            .await?;
        let Some(r) = old else {
            // a new account: the number like an own one
            if let Some(l) = length_of.get(&chart).copied().flatten() {
                if row.konto.len() != l {
                    rep.abgelehnt.push(refuse(format!("Kontonummer mit {} Stellen, die Sachkonten im Kontenrahmen {chart} haben {l}", row.konto.len())));
                    continue;
                }
            }
            if row.bezeichnung.is_none() {
                rep.abgelehnt.push(refuse("neues Konto ohne Bezeichnung".into()));
                continue;
            }
            if !o.dry_run {
                let klasse = row.klasse.or_else(|| row.konto.chars().next().and_then(|c| c.to_digit(10)).map(i64::from));
                let d = crate::data! {
                    "kontenrahmen" => chart.clone(), "konto" => row.konto.clone(),
                    "bezeichnung" => row.bezeichnung.clone().map(Value::Text).unwrap_or(Value::Null),
                    "typ" => row.typ.clone().map(Value::Text).unwrap_or(Value::Null),
                    "klasse" => klasse.map(Value::Int).unwrap_or(Value::Null),
                    "euer_zeile" => row.euer_zeile.clone().map(Value::Text).unwrap_or(Value::Null),
                    "quelle" => row.quelle.clone(), "aktiv" => i64::from(row.aktiv.unwrap_or(true)),
                    "stb_pruefen" => i64::from(row.pruefen), "vorlage_stand" => 0i64,
                };
                crud::insert(&mut tx, TABLE, &d).await?;
            }
            rep.neu.push(row);
            continue;
        };
        let mut a = ledger::account_of(&r);
        ledger::complete(&mut a, &info, booked_of.get(&chart).unwrap_or(&HashSet::new()));
        let mut d = Data::new();
        let diff = |f: &str, wert: Option<String>, neu: Option<String>| FieldDiff {
            kontenrahmen: chart.clone(),
            konto: a.konto.clone(),
            bezeichnung: a.bezeichnung.clone(),
            feld: f.into(),
            wert,
            neu,
            bebucht: a.bebucht,
        };
        let mut changes: Vec<FieldDiff> = Vec::new();
        if has("bezeichnung") {
            if let Some(b) = row.bezeichnung.clone().filter(|b| Some(b) != a.bezeichnung.as_ref()) {
                changes.push(diff("bezeichnung", a.bezeichnung.clone(), Some(b.clone())));
                d.insert("bezeichnung".into(), Value::Text(b));
            }
        }
        if has("typ") && row.typ != a.typ {
            let df = diff("typ", a.typ.clone(), row.typ.clone());
            let bad = misfit_cases(&a.buchungsfaelle, row.typ.as_deref());
            if !bad.is_empty() {
                rep.abgelehnt.push(refuse(format!("Typ {}: das Konto ist dem Buchungsfall {} zugeordnet", row.typ.as_deref().unwrap_or("leer"), bad.join(", "))));
            } else if a.bebucht && !o.typ_bestaetigt {
                rep.typ_bebucht.push(df);
            } else {
                changes.push(df);
                d.insert("typ".into(), row.typ.clone().map(Value::Text).unwrap_or(Value::Null));
            }
        }
        if has("euer_zeile") && row.euer_zeile != a.euer_zeile {
            changes.push(diff("euer_zeile", a.euer_zeile.clone(), row.euer_zeile.clone()));
            d.insert("euer_zeile".into(), row.euer_zeile.clone().map(Value::Text).unwrap_or(Value::Null));
        }
        if (has("stb_pruefen") || row.pruefen) && row.pruefen != a.stb_pruefen {
            changes.push(diff("stb_pruefen", yes_no(a.stb_pruefen), yes_no(row.pruefen)));
            d.insert("stb_pruefen".into(), Value::Int(i64::from(row.pruefen)));
        }
        if let Some(act) = row.aktiv.filter(|act| *act != a.aktiv) {
            let blocked = if act { None } else { deactivation_guard(&mut tx, &a).await.err() };
            match blocked {
                Some(e) => rep.abgelehnt.push(refuse(e.to_string())),
                None => {
                    changes.push(diff("aktiv", yes_no(a.aktiv), yes_no(act)));
                    d.insert("aktiv".into(), Value::Int(i64::from(act)));
                }
            }
        }
        if d.is_empty() {
            if changes.is_empty() && !rep.typ_bebucht.iter().any(|x| x.konto == a.konto && x.kontenrahmen == chart) && !rep.abgelehnt.iter().any(|x| x.konto == a.konto && x.kontenrahmen == chart) {
                rep.unveraendert += 1;
            }
            continue;
        }
        if !o.dry_run {
            crud::update(&mut tx, TABLE, a.id, &d).await?;
        }
        rep.geaendert.extend(changes);
    }
    if !o.dry_run {
        tx.commit().await?;
    }
    Ok(rep)
}

#[cfg(test)]
#[path = "chart_tests.rs"]
pub(crate) mod tests;
