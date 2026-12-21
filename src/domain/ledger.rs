// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Bookkeeping, phase J3 of `docs/BUCHHALTUNG.md`: the full chart of
//! accounts, manual bookings, the account sheet and the trial balance. The
//! EÜR is in `domain::euer`, locking periods in `domain::periods`.
//!
//! * **Chart** (`elager_konto`, DDL v38, `db::ddl_ledger`): every account of a
//!   chart with designation, type and the line of the Anlage EÜR. Built in:
//!   `data/kontenrahmen/*_konten.csv`; missing accounts are added at every
//!   install and upgrade, existing ones are never changed by an upgrade. The
//!   administration (designation, type, EÜR line, own accounts, deactivating,
//!   the flag "Steuerberater prüft", template sync, CSV) is `domain::chart`
//!   (PLAN J7, DDL v48).
//! * **Manual bookings** (own receipt, `Belegart` `Eigenbeleg`, the booking
//!   number is the document number): a free booking debit to credit, or one
//!   of the templates (private withdrawal, private deposit of money, money in
//!   transit between bank, cash and PayPal, a correction between two expense
//!   or two revenue accounts with a reference). Amount > 0, date not in the
//!   future and in an open period, a text (at most 60 characters, refused
//!   when longer), optional project. Accounts of the chart valid on the date;
//!   the templates take theirs from the account mapping. Like every booking
//!   unchangeable: [`cancel_manual`] mirrors it (`Storno`).
//! * **Account sheet** ([`account_sheet`]): the bookings of one account (or
//!   personal account: `adr_id`) in a period with opening balance and running
//!   balance (debit +, credit −).
//! * **Trial balance** ([`trial_balance`]): per account opening balance,
//!   debit, credit and closing balance of a month or year. Balance accounts
//!   carry everything before; revenue and expense accounts start each
//!   calendar year at 0.

use super::journal::{self, Accounts, Booking, Post, BANK, CASH, KIND_CANCEL, KIND_OWN, PAYPAL, RECEIVABLES};
use super::sales_company::{self, ACCOUNTS, DEFAULT_CHART};
use super::{conflict, invalid, not_found, Actor};
use crate::db::decimal::{self, Scale};
use crate::db::{Db, Row, RowExt, Schema, Tx, Value};
use anyhow::Result;
use chrono::{Datelike, NaiveDate};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub const TABLE: &str = crate::db::ddl_ledger::TABLE;

/// Booking cases of J3.
pub const PRIVATE_WITHDRAWAL: &str = "privatentnahme";
pub const PRIVATE_DEPOSIT: &str = "privateinlage";
pub const PAYABLES: &str = "verbindlichkeiten";

/// Account types.
pub const ASSET: &str = "aktiv";
pub const LIABILITY: &str = "passiv";
pub const INCOME: &str = "ertrag";
pub const EXPENSE: &str = "aufwand";
pub const TYPES: &[&str] = &[ASSET, LIABILITY, INCOME, EXPENSE];

/// Longest booking text (DATEV); longer manual texts are refused, not cut.
pub const TEXT_MAX: usize = 60;

/// The note on every evaluation of J3.
pub const NOT_ADVICE: &str = "Interne Auswertung – keine Steuerberatung";

const NEEDS_V38: &str = "Der vollständige Kontenrahmen fehlt (ElagER-Erweiterung v38): ElagER einmal mit beschreibbarer Datenbank starten";

/// The full charts built into ElagER (`data/kontenrahmen/*_konten.csv`).
pub const CHART_FILES: &[(&str, &str)] = &[
    ("skr03_konten.csv", include_str!("../../data/kontenrahmen/skr03_konten.csv")),
    ("skr04_konten.csv", include_str!("../../data/kontenrahmen/skr04_konten.csv")),
];

/// The chart table exists (DDL v38).
pub fn available(schema: &Schema) -> bool {
    schema.has_table(TABLE)
}

// ---------------------------------------------------------------------------
// Chart of accounts
// ---------------------------------------------------------------------------

/// A row of a full-chart CSV.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChartRow {
    pub kontenrahmen: String,
    pub konto: String,
    pub bezeichnung: Option<String>,
    pub typ: Option<String>,
    pub klasse: Option<i64>,
    pub euer_zeile: Option<String>,
    pub quelle: String,
    /// the tax adviser should check the account (column `StB_Pruefen`, or the
    /// suffix " (Steuerberater prüft)" of an older file)
    pub pruefen: bool,
    /// column `Aktiv` of an export (None: not given)
    pub aktiv: Option<bool>,
}

/// A yes/no field of a CSV: 1, ja, j, yes, y, true, x → true; 0, nein, n, no,
/// false, empty → false.
pub(crate) fn csv_flag(s: &str) -> Result<bool> {
    match s.trim().to_lowercase().as_str() {
        "1" | "ja" | "j" | "yes" | "y" | "true" | "wahr" | "x" => Ok(true),
        "" | "0" | "nein" | "n" | "no" | "false" | "falsch" => Ok(false),
        x => Err(invalid(format!("„{x}“ ist kein Ja/Nein-Wert (1 oder 0)"))),
    }
}

/// Splits the suffix " (Steuerberater prüft)" off a designation (exactly that
/// text at the end): (designation, flag).
pub fn split_flag(name: &str) -> (String, bool) {
    match name.trim().strip_suffix(crate::db::ddl_konten::SUFFIX) {
        Some(n) if !n.trim().is_empty() => (n.trim_end().to_string(), true),
        _ => (name.trim().to_string(), false),
    }
}

pub(crate) fn check_type(t: &str) -> Result<Option<String>> {
    let t = t.trim().to_lowercase();
    match t.as_str() {
        "" => Ok(None),
        x if TYPES.contains(&x) => Ok(Some(t)),
        _ => Err(invalid(format!("Kontotyp „{t}“ unbekannt: aktiv, passiv, ertrag oder aufwand"))),
    }
}

/// Parses a full-chart CSV (`;`, header `Kontenrahmen;Konto;Bezeichnung;Typ;
/// Klasse;EUER_Zeile;Quelle`, optional `StB_Pruefen` and `Aktiv`; `#` lines
/// are comments). A designation ending in " (Steuerberater prüft)" sets the
/// flag instead. Err names the line.
pub fn parse_chart_csv(text: &str) -> Result<Vec<ChartRow>> {
    parse_chart_rows(text, false)
}

/// A cell a spreadsheet would take for a formula.
pub(crate) fn formula_like(s: &str) -> bool {
    s.starts_with(['=', '+', '-', '@'])
}

/// Takes off the `'` the export puts before a formula-like cell (see
/// `chart::csv_field`): only a `'` followed by `=`, `+`, `-`, `@` or `'` + one of those.
pub(crate) fn unguard_cell(s: &str) -> &str {
    match s.strip_prefix('\'') {
        Some(r) if formula_like(r) || r.strip_prefix('\'').is_some_and(formula_like) => r,
        _ => s,
    }
}

/// [`parse_chart_csv`]; `dup_ok`: a chart/account pair may come twice (the
/// import refuses the later rows one by one).
pub(crate) fn parse_chart_rows(text: &str, dup_ok: bool) -> Result<Vec<ChartRow>> {
    let mut lines = text.trim_start_matches('\u{feff}').lines().enumerate().filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    let (_, head) = lines.next().ok_or_else(|| invalid("CSV ist leer"))?;
    let cols: Vec<String> = sales_company::csv_fields(head, ';').into_iter().map(|c| c.to_lowercase()).collect();
    let at = |n: &str| cols.iter().position(|c| c == n);
    let (Some(ik), Some(ikt)) = (at("kontenrahmen"), at("konto")) else {
        return Err(invalid("CSV: Kopfzeile Kontenrahmen;Konto;Bezeichnung;Typ;Klasse;EUER_Zeile;Quelle erwartet"));
    };
    let mut out: Vec<ChartRow> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (n, line) in lines {
        let f = sales_company::csv_fields(line, ';');
        let get = |i: Option<usize>| i.and_then(|i| f.get(i)).map(|s| unguard_cell(s.trim()).trim().to_string()).filter(|s| !s.is_empty());
        let row = (|| -> Result<ChartRow> {
            Ok(ChartRow {
                kontenrahmen: sales_company::check_chart(&get(Some(ik)).unwrap_or_default())?,
                konto: sales_company::check_account(&get(Some(ikt)).unwrap_or_default())?,
                bezeichnung: get(at("bezeichnung")).map(|b| split_flag(&b).0.chars().take(250).collect()),
                typ: check_type(&get(at("typ")).unwrap_or_default())?,
                klasse: get(at("klasse")).map(|k| k.parse::<i64>().map_err(|_| invalid(format!("Klasse „{k}“ ist keine Zahl")))).transpose()?,
                euer_zeile: get(at("euer_zeile")).map(|b| b.chars().take(150).collect()),
                quelle: get(at("quelle")).unwrap_or_else(|| "import".into()).chars().take(20).collect(),
                pruefen: csv_flag(&get(at("stb_pruefen")).unwrap_or_default())? || get(at("bezeichnung")).is_some_and(|b| split_flag(&b).1),
                aktiv: get(at("aktiv")).map(|a| csv_flag(&a)).transpose()?,
            })
        })()
        .map_err(|e| invalid(format!("CSV Zeile {}: {e}", n + 1)))?;
        if !seen.insert((row.kontenrahmen.clone(), row.konto.clone())) && !dup_ok {
            return Err(invalid(format!("CSV Zeile {}: {} / {} steht doppelt", n + 1, row.kontenrahmen, row.konto)));
        }
        out.push(row);
    }
    Ok(out)
}

/// The rows of the built-in full charts.
pub fn builtin_chart() -> Vec<ChartRow> {
    CHART_FILES.iter().flat_map(|(name, text)| parse_chart_csv(text).unwrap_or_else(|e| panic!("data/kontenrahmen/{name}: {e}"))).collect()
}

/// An account of `elager_konto`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Account {
    pub id: i64,
    pub kontenrahmen: String,
    pub konto: String,
    pub bezeichnung: Option<String>,
    pub typ: Option<String>,
    pub klasse: Option<i64>,
    pub euer_zeile: Option<String>,
    pub quelle: Option<String>,
    /// booking cases of the mapping that use the account
    pub buchungsfaelle: Vec<String>,
    /// false: deactivated (v48) – not for new bookings or mappings, the reports keep it
    pub aktiv: bool,
    /// the tax adviser should check it (v48, `StB_Pruefen`)
    pub stb_pruefen: bool,
    /// the journal has bookings on it (filled by [`accounts`] and `chart`)
    pub bebucht: bool,
    /// the account comes from the shipped template (`data/kontenrahmen`)
    pub vorlage: bool,
    /// fields that differ from the template values the row was last aligned
    /// with (bezeichnung, typ, euer_zeile, stb_pruefen): the user's own changes
    pub geaendert: Vec<String>,
}

const COLS: &str = "ID, Kontenrahmen, Konto, Bezeichnung, Typ, Klasse, EUER_Zeile, Quelle";
const COLS_V48: &str = ", Aktiv, StB_Pruefen, Vorlage_Stand, Vorlage_Bezeichnung, Vorlage_Typ, Vorlage_EUER_Zeile, Vorlage_Pruefen";

/// The columns of `elager_konto` this schema has (without v48 on an older,
/// read-only database).
pub(crate) fn cols(schema: &Schema) -> String {
    if has_v48(schema) {
        format!("{COLS}{COLS_V48}")
    } else {
        COLS.to_string()
    }
}

/// The chart administration columns exist (DDL v48).
pub fn has_v48(schema: &Schema) -> bool {
    schema.has_col(TABLE, "aktiv") && schema.has_col(TABLE, "vorlage_stand")
}

pub(crate) fn account_of(r: &Row) -> Account {
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Account {
        id: r.int("id").unwrap_or_default(),
        kontenrahmen: t("kontenrahmen").unwrap_or_default(),
        konto: t("konto").unwrap_or_default(),
        bezeichnung: t("bezeichnung"),
        typ: t("typ"),
        klasse: r.int("klasse"),
        euer_zeile: t("euer_zeile"),
        quelle: t("quelle"),
        buchungsfaelle: Vec::new(),
        aktiv: r.int("aktiv").is_none_or(|a| a != 0),
        stb_pruefen: r.int("stb_pruefen").is_some_and(|a| a != 0),
        bebucht: false,
        vorlage: false,
        geaendert: changed_fields(r),
    }
}

/// The fields of a row that differ from its stored template values (none
/// while they are unknown, `Vorlage_Stand` 0).
fn changed_fields(r: &Row) -> Vec<String> {
    if r.int("vorlage_stand").unwrap_or(0) == 0 {
        return Vec::new();
    }
    let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let mut v = Vec::new();
    for (f, cur, tpl) in [("bezeichnung", "bezeichnung", "vorlage_bezeichnung"), ("typ", "typ", "vorlage_typ"), ("euer_zeile", "euer_zeile", "vorlage_euer_zeile")] {
        if t(cur) != t(tpl) {
            v.push(f.to_string());
        }
    }
    if (r.int("stb_pruefen").unwrap_or(0) != 0) != (r.int("vorlage_pruefen").unwrap_or(0) != 0) {
        v.push("stb_pruefen".into());
    }
    v
}

/// Type of an account from the booking cases it serves in the mapping (for
/// accounts the chart lacks or has without a type).
/// `bank_<id>`: the ledger account of a further own bank account (J4).
pub(crate) fn is_bank_case(case: &str) -> bool {
    case.strip_prefix("bank_").is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

pub(crate) fn type_of_case(case: &str) -> Option<&'static str> {
    match case {
        c if c.starts_with("erloese_") || c.starts_with("skonto_") => Some(INCOME),
        c if c.starts_with("aufwand_") => Some(EXPENSE),
        "wareneingang" | "werkzeug" | "gwg" | "buerobedarf" | "porto" | "software" | "fremdleistung" | "nebenkosten_geldverkehr" => Some(EXPENSE),
        // fixed assets (v47): the asset account and the depreciation
        "afa" => Some(EXPENSE),
        "anlage" => Some(ASSET),
        // disposals of fixed assets (v51): proceeds, withdrawal and compensation
        // are income, the book value written off and the unscheduled depreciation expense
        "anlage_erloes" | "entnahme_gegenstand" | "anlage_entschaedigung" => Some(INCOME),
        "anlage_abgang" | "anlage_afaa" => Some(EXPENSE),
        // prepayments to suppliers (Geleistete Anzahlungen, v49)
        "anzahlung" => Some(ASSET),
        "bank" | "kasse" | "paypal" | "forderungen" | "vorsteuer_19" | "vorsteuer_7" => Some(ASSET),
        c if is_bank_case(c) => Some(ASSET),
        "verbindlichkeiten" | "umsatzsteuer_19" | "umsatzsteuer_7" | "privateinlage" | "privatentnahme" => Some(LIABILITY),
        // goods received not invoiced (WE/RE clearing, v43): a balance account
        super::we_re::CASE => Some(LIABILITY),
        _ => None,
    }
}

/// What ElagER knows about the accounts of the charts: designation, type,
/// EÜR line (from `elager_konto`) and the booking cases of the mapping.
#[derive(Debug, Default, Clone)]
pub(crate) struct ChartInfo {
    accounts: HashMap<(String, String), Account>,
    /// (chart, case) → account
    cases: HashMap<(String, String), String>,
    /// chart → money accounts the journal has booked on (also after the mapping changed)
    used_money: HashMap<String, Vec<String>>,
}

/// Journal booking cases with a payment account on (at least) one side.
const MONEY_CASES: &[&str] = &[BANK, CASH, PAYPAL, "geldtransit", OPENING];

impl ChartInfo {
    pub(crate) async fn load(tx: &mut Tx) -> Result<ChartInfo> {
        let mut info = ChartInfo::default();
        if available(&tx.schema) {
            for r in tx.query(&format!("SELECT {} FROM {TABLE}", cols(&tx.schema)), &[]).await? {
                let a = account_of(&r);
                info.accounts.insert((a.kontenrahmen.clone(), a.konto.clone()), a);
            }
        }
        if tx.schema.has_table(ACCOUNTS) {
            for r in tx.query(&format!("SELECT Kontenrahmen, Buchungsfall, Konto FROM {ACCOUNTS}"), &[]).await? {
                let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                if let (Some(c), Some(b), Some(k)) = (t("kontenrahmen"), t("buchungsfall"), t("konto")) {
                    info.cases.insert((c, b), k);
                }
            }
        }
        if journal::available(&tx.schema) {
            info.load_used_money(tx).await?;
        }
        Ok(info)
    }

    /// The money accounts of earlier bookings: in the journal rows of the
    /// payment cases every side that is no account of another booking case
    /// (receivables, payables, Saldenvorträge, private deposit …), no
    /// receivables or payables account of an issued invoice or a released
    /// document and no income or expense account – so a payment account whose mapping changed
    /// stays a money account for EÜR, DATEV and the balances.
    async fn load_used_money(&mut self, tx: &mut Tx) -> Result<()> {
        let list = MONEY_CASES.iter().map(|c| format!("'{c}'")).collect::<Vec<_>>().join(", ");
        let sql = format!(
            "SELECT DISTINCT Kontenrahmen, Buchungsfall, Soll_Konto, Haben_Konto FROM {} WHERE Buchungsfall IN ({list}) OR Buchungsfall LIKE 'bank%'",
            journal::TABLE
        );
        // the receivables and payables of issued invoices and released documents (also after a remap)
        let t = journal::TABLE;
        let mut sides = vec![
            format!("SELECT DISTINCT Kontenrahmen, Soll_Konto AS k FROM {t} WHERE Belegart = 'Rechnung' AND Rechnung_ID IS NOT NULL"),
            format!("SELECT DISTINCT Kontenrahmen, Haben_Konto AS k FROM {t} WHERE Belegart = 'Gutschrift' AND Rechnung_ID IS NOT NULL"),
        ];
        if super::incoming::available(&tx.schema) {
            let e = super::incoming::TABLE;
            sides.push(format!(
                "SELECT DISTINCT b.Kontenrahmen, b.Haben_Konto AS k FROM {t} b JOIN {e} e ON e.ID = b.Eingangsbeleg_ID WHERE b.Belegart = 'Rechnung' AND e.Zahlungsart IS NULL"
            ));
            sides.push(format!(
                "SELECT DISTINCT b.Kontenrahmen, b.Soll_Konto AS k FROM {t} b JOIN {e} e ON e.ID = b.Eingangsbeleg_ID WHERE b.Belegart = 'Gutschrift' AND e.Zahlungsart IS NULL"
            ));
        }
        let mut counter: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
        for q in sides {
            for r in tx.query(&q, &[]).await? {
                if let (Some(c), Some(k)) = (r.text("kontenrahmen"), r.text("k")) {
                    counter.insert((c.trim().to_string(), k.trim().to_string()));
                }
            }
        }
        let mut used: HashMap<String, Vec<String>> = HashMap::new();
        for r in tx.query(&sql, &[]).await? {
            let t = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            let (Some(c), Some(b)) = (t("kontenrahmen"), t("buchungsfall")) else { continue };
            if !(MONEY_CASES.contains(&b.as_str()) || is_bank_case(&b)) {
                continue;
            }
            for k in [t("soll_konto"), t("haben_konto")].into_iter().flatten() {
                let other_case = self.cases.iter().any(|((ch, case), acc)| ch == &c && acc == &k && !Self::is_money_case(case));
                let pl = matches!(self.account(&c, &k).and_then(|a| a.typ.as_deref()), Some(INCOME) | Some(EXPENSE));
                let v = used.entry(c.clone()).or_default();
                if !other_case && !pl && !counter.contains(&(c.clone(), k.clone())) && !v.contains(&k) {
                    v.push(k);
                }
            }
        }
        for v in used.values_mut() {
            v.sort();
        }
        self.used_money = used;
        Ok(())
    }

    fn is_money_case(case: &str) -> bool {
        [BANK, CASH, PAYPAL].contains(&case) || is_bank_case(case)
    }

    /// The account of `case` in `chart`.
    pub(crate) fn case(&self, chart: &str, case: &str) -> Option<&str> {
        self.cases.get(&(chart.to_string(), case.to_string())).map(String::as_str)
    }

    /// The booking cases that use account `konto` in `chart`.
    pub(crate) fn cases_of(&self, chart: &str, konto: &str) -> Vec<String> {
        let mut v: Vec<String> = self.cases.iter().filter(|((c, _), k)| c == chart && k.as_str() == konto).map(|((_, b), _)| b.clone()).collect();
        v.sort();
        v
    }

    /// Whether account `konto` serves `case` in `chart`.
    pub(crate) fn is(&self, chart: &str, konto: &str, case: &str) -> bool {
        self.case(chart, case) == Some(konto)
    }

    pub(crate) fn account(&self, chart: &str, konto: &str) -> Option<&Account> {
        self.accounts.get(&(chart.to_string(), konto.to_string()))
    }

    pub(crate) fn name(&self, chart: &str, konto: &str) -> Option<String> {
        self.account(chart, konto).and_then(|a| a.bezeichnung.clone())
    }

    pub(crate) fn euer_line(&self, chart: &str, konto: &str) -> Option<String> {
        self.account(chart, konto).and_then(|a| a.euer_zeile.clone())
    }

    /// Type of the account: the chart's, else from its booking cases.
    pub(crate) fn typ(&self, chart: &str, konto: &str) -> Option<&'static str> {
        if let Some(t) = self.account(chart, konto).and_then(|a| a.typ.as_deref()) {
            return TYPES.iter().find(|x| **x == t).copied();
        }
        self.cases_of(chart, konto).iter().find_map(|c| type_of_case(c))
    }

    /// The account exists in the chart (in `elager_konto` or the mapping).
    pub(crate) fn exists(&self, chart: &str, konto: &str) -> bool {
        self.account(chart, konto).is_some() || self.cases.iter().any(|((c, _), k)| c == chart && k == konto)
    }

    /// Bank, cash and PayPal of `chart`, with the accounts of further own bank
    /// accounts (`bank_<id>`, J4) and every money account the journal has
    /// booked on before a mapping changed.
    pub(crate) fn money(&self, chart: &str) -> Vec<String> {
        let mut v: Vec<String> = [BANK, CASH, PAYPAL].iter().filter_map(|c| self.case(chart, c).map(str::to_string)).collect();
        let mut more: Vec<String> = self.cases.iter().filter(|((c, b), _)| c == chart && is_bank_case(b)).map(|(_, k)| k.clone()).collect();
        more.sort();
        more.extend(self.used_money.get(chart).into_iter().flatten().cloned());
        for k in more {
            if !v.contains(&k) {
                v.push(k);
            }
        }
        v
    }
}

/// Filter of [`accounts`].
#[derive(Debug, Default, Clone, Deserialize)]
pub struct AccountFilter {
    pub kontenrahmen: Option<String>,
    /// number or part of the designation
    pub q: Option<String>,
    pub typ: Option<String>,
    /// class (first digit)
    #[serde(default)]
    pub klasse: Option<i64>,
    /// line of the Anlage EÜR (exact; "-" = none)
    #[serde(default)]
    pub euer_zeile: Option<String>,
    /// origin (`Quelle`: scka, gnucash, elager, eigen, zuordnung, import …)
    #[serde(default)]
    pub herkunft: Option<String>,
    /// with (true) or without (false) bookings in the journal
    #[serde(default)]
    pub bebucht: Option<bool>,
    /// active (true) or deactivated (false); default all
    #[serde(default)]
    pub aktiv: Option<bool>,
    /// only accounts flagged (true) or not flagged (false) "Steuerberater prüft"
    #[serde(default)]
    pub stb_pruefen: Option<bool>,
    pub limit: Option<i64>,
}

/// The chart valid today (company version), else the default.
pub async fn current_chart(db: &Db) -> Result<String> {
    Ok(sales_company::valid_on(db, super::today())
        .await
        .ok()
        .flatten()
        .and_then(|c| c.kontenrahmen)
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| DEFAULT_CHART.into()))
}

/// (chart, account) of the shipped templates.
pub(crate) fn template_keys() -> &'static std::collections::HashSet<(String, String)> {
    static KEYS: std::sync::OnceLock<std::collections::HashSet<(String, String)>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| builtin_chart().into_iter().map(|r| (r.kontenrahmen, r.konto)).collect())
}

/// The accounts of `chart` the journal has booked on (debit or credit).
pub(crate) async fn booked(tx: &mut Tx, chart: &str) -> Result<std::collections::HashSet<String>> {
    let mut out = std::collections::HashSet::new();
    if !journal::available(&tx.schema) {
        return Ok(out);
    }
    let t = journal::TABLE;
    let sql = format!("SELECT DISTINCT Soll_Konto AS k FROM {t} WHERE Kontenrahmen = ? UNION SELECT DISTINCT Haben_Konto AS k FROM {t} WHERE Kontenrahmen = ?");
    for r in tx.query(&sql, &[Value::Text(chart.into()), Value::Text(chart.into())]).await? {
        if let Some(k) = r.text("k") {
            out.insert(k.trim().to_string());
        }
    }
    Ok(out)
}

/// Fills the derived fields of `a` (cases, booked, template).
pub(crate) fn complete(a: &mut Account, info: &ChartInfo, booked: &std::collections::HashSet<String>) {
    a.buchungsfaelle = info.cases_of(&a.kontenrahmen, &a.konto);
    a.bebucht = booked.contains(&a.konto);
    a.vorlage = template_keys().contains(&(a.kontenrahmen.clone(), a.konto.clone()));
}

/// Accounts of a chart (default: the one valid today), by number.
pub async fn accounts(db: &Db, f: &AccountFilter) -> Result<Vec<Account>> {
    let schema = db.schema().await.clone();
    if !available(&schema) {
        return Err(conflict(NEEDS_V38));
    }
    let chart = match f.kontenrahmen.as_deref().filter(|c| !c.trim().is_empty()) {
        Some(c) => sales_company::check_chart(c)?,
        None => current_chart(db).await?,
    };
    let v48 = has_v48(&schema);
    let mut sql = format!("SELECT {} FROM {TABLE} WHERE Kontenrahmen = ?", cols(&schema));
    let mut p = vec![Value::Text(chart.clone())];
    if let Some(q) = f.q.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
        sql.push_str(" AND (Konto LIKE ? OR LOWER(Bezeichnung) LIKE ?)");
        p.push(Value::Text(format!("{q}%")));
        p.push(super::like(q));
    }
    if let Some(t) = f.typ.as_deref().filter(|t| !t.trim().is_empty()) {
        match t.trim() {
            "-" => sql.push_str(" AND (Typ IS NULL OR Typ = '')"),
            t => {
                sql.push_str(" AND Typ = ?");
                p.push(Value::Text(check_type(t)?.unwrap_or_default()));
            }
        }
    }
    if let Some(k) = f.klasse {
        sql.push_str(" AND Klasse = ?");
        p.push(Value::Int(k));
    }
    if let Some(z) = f.euer_zeile.as_deref().map(str::trim).filter(|z| !z.is_empty()) {
        match z {
            "-" => sql.push_str(" AND (EUER_Zeile IS NULL OR EUER_Zeile = '')"),
            z => {
                sql.push_str(" AND EUER_Zeile = ?");
                p.push(Value::Text(z.into()));
            }
        }
    }
    if let Some(h) = f.herkunft.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        sql.push_str(" AND LOWER(Quelle) = ?");
        p.push(Value::Text(h.to_lowercase()));
    }
    if v48 {
        if let Some(a) = f.aktiv {
            sql.push_str(if a { " AND Aktiv <> 0" } else { " AND Aktiv = 0" });
        }
        if let Some(a) = f.stb_pruefen {
            sql.push_str(if a { " AND StB_Pruefen <> 0" } else { " AND StB_Pruefen = 0" });
        }
    } else if f.aktiv == Some(false) || f.stb_pruefen == Some(true) {
        return Ok(Vec::new());
    }
    sql.push_str(" ORDER BY Konto");
    let limit = f.limit.unwrap_or(5000).clamp(1, 10000) as usize;
    let mut tx = db.begin_read().await?;
    let info = ChartInfo::load(&mut tx).await?;
    let booked = booked(&mut tx, &chart).await?;
    let mut v: Vec<Account> = Vec::new();
    for r in tx.query(&sql, &p).await? {
        let mut a = account_of(&r);
        complete(&mut a, &info, &booked);
        if f.bebucht.is_some_and(|b| b != a.bebucht) {
            continue;
        }
        v.push(a);
        if v.len() >= limit {
            break;
        }
    }
    Ok(v)
}

/// Adds account `konto` to chart `chart` when it lacks it (an account the
/// user put into the mapping); in the caller's transaction.
pub(crate) async fn ensure_account_tx(tx: &mut Tx, chart: &str, konto: &str, bezeichnung: Option<&str>) -> Result<()> {
    if !available(&tx.schema) {
        return Ok(());
    }
    let there = tx
        .scalar(&format!("SELECT COUNT(*) FROM {TABLE} WHERE Kontenrahmen = ? AND Konto = ?"), &[Value::Text(chart.into()), Value::Text(konto.into())])
        .await?
        .as_i64()
        .unwrap_or(0);
    if there == 0 {
        let (name, flag) = bezeichnung.map(split_flag).unwrap_or_default();
        let mut d = crate::data! {
            "kontenrahmen" => chart.to_string(), "konto" => konto.to_string(),
            "bezeichnung" => Some(name).filter(|n| !n.is_empty()).map(|b| Value::Text(b.chars().take(250).collect())).unwrap_or(Value::Null),
            "quelle" => "zuordnung",
        };
        if has_v48(&tx.schema) && flag {
            d.insert("stb_pruefen".into(), Value::Int(1));
        }
        crate::db::crud::insert(tx, TABLE, &d).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Manual bookings
// ---------------------------------------------------------------------------

/// Templates of a manual booking.
pub const TEMPLATES: &[(&str, &str)] = &[
    ("frei", "Freie Buchung Konto an Gegenkonto"),
    ("privatentnahme", "Privatentnahme (Privatentnahmen an Bank, Kasse oder PayPal)"),
    ("privateinlage", "Privateinlage Geld (Bank, Kasse oder PayPal an Privateinlagen)"),
    ("geldtransit", "Geldtransit zwischen Bank, Kasse und PayPal"),
    ("nebenkosten", "Nebenkosten des Geldverkehrs (Bank- und PayPal-Gebühren an Bank, Kasse oder PayPal)"),
    ("korrektur", "Korrekturbuchung zwischen zwei Aufwands- oder zwei Erlöskonten"),
    ("eroeffnung", "Eröffnungsbuchung eines Zahlungskontos (Anfangsbestand an Saldenvorträge oder Privateinlage, einmal je Konto)"),
];

/// Booking case of an opening booking (J4) and of the account it is booked against.
pub const OPENING: &str = "eroeffnung";
pub const OPENING_BALANCES: &str = "saldenvortrag";

/// A manual booking.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct ManualInput {
    /// frei (default), privatentnahme, privateinlage, geldtransit, nebenkosten, korrektur
    #[serde(default)]
    pub vorlage: Option<String>,
    pub belegdatum: Option<NaiveDate>,
    pub betrag: Option<Decimal>,
    /// booking text (required, at most 60 characters)
    pub text: Option<String>,
    /// frei, korrektur: debit and credit account
    pub soll: Option<String>,
    pub haben: Option<String>,
    /// privatentnahme, privateinlage, nebenkosten: bank (default), kasse, paypal
    pub konto: Option<String>,
    /// geldtransit: from and to (bank, kasse, paypal)
    pub von: Option<String>,
    pub nach: Option<String>,
    /// korrektur: the booking or document corrected (number)
    pub bezug: Option<String>,
    pub projekt_id: Option<i64>,
    /// the own bank account of `konto` (or of `von` in geldtransit) when it is bank (J4; default the standard account)
    #[serde(default)]
    pub bankkonto_id: Option<i64>,
    /// geldtransit: the own bank account of `nach`
    #[serde(default)]
    pub nach_bankkonto_id: Option<i64>,
    /// eroeffnung: saldenvortrag (default) or privateinlage
    #[serde(default)]
    pub gegen: Option<String>,
    /// eroeffnung: the opening balance is negative (overdraft): Saldenvorträge an Konto
    #[serde(default)]
    pub negativ: bool,
}

/// A payment account of a manual booking: its case, the own bank account (bank only) and its ledger account.
async fn money_side(tx: &mut Tx, acc: &Accounts, konto: Option<&str>, bankkonto: Option<i64>) -> Result<(&'static str, Option<i64>, String)> {
    let c = journal::payment_account(konto)?;
    if c != BANK && bankkonto.is_some() {
        return Err(invalid("Bankkonto nur beim Zahlungskonto Bank angeben"));
    }
    let id = if c == BANK { journal::own_bank_account(tx, bankkonto).await? } else { None };
    Ok((c, id, acc.payment(c, id)?))
}

fn template(v: Option<&str>) -> Result<&'static str> {
    let v = v.map(str::trim).filter(|v| !v.is_empty()).unwrap_or("frei").to_lowercase();
    TEMPLATES.iter().map(|t| t.0).find(|t| *t == v).ok_or_else(|| invalid(format!("Vorlage „{v}“ unbekannt: frei, privatentnahme, privateinlage, geldtransit, nebenkosten, korrektur oder eroeffnung")))
}

/// Checks a manual text: trimmed, not empty, at most [`TEXT_MAX`] characters.
fn manual_text(s: &str) -> Result<String> {
    let s = s.trim().to_string();
    if s.is_empty() {
        return Err(invalid("Buchungstext fehlt (Pflicht beim Eigenbeleg)"));
    }
    let n = s.chars().count();
    if n > TEXT_MAX {
        return Err(invalid(format!("Buchungstext hat {n} Zeichen, höchstens {TEXT_MAX} (DATEV) – bitte kürzen")));
    }
    Ok(s)
}

/// Writes a manual booking (own receipt) in one transaction and returns it.
pub async fn post_manual(db: &Db, actor: &Actor, input: &ManualInput) -> Result<Booking> {
    let mut tx = db.begin(&actor.user).await?;
    let b = post_manual_tx(&mut tx, actor, input).await?;
    tx.commit().await?;
    tracing::info!("Manuelle Buchung {} ({}) erfasst ({})", b.buchungsnr, journal::money(b.betrag), actor.user);
    Ok(b)
}

/// [`post_manual`] in the caller's transaction (bank reconciliation); not committed.
pub(crate) async fn post_manual_tx(tx: &mut Tx, actor: &Actor, input: &ManualInput) -> Result<Booking> {
    if !journal::available(&tx.schema) {
        return Err(conflict("Das Buchungsjournal fehlt (ElagER-Erweiterung v32)"));
    }
    if !available(&tx.schema) || !journal::has_project(&tx.schema) {
        return Err(conflict(NEEDS_V38));
    }
    let kind = template(input.vorlage.as_deref())?;
    let today = super::today();
    let datum = input.belegdatum.ok_or_else(|| invalid("Belegdatum fehlt"))?;
    if datum > today {
        return Err(invalid(format!("Belegdatum {} liegt in der Zukunft", super::einvoice::de_date(datum))));
    }
    let betrag = journal::positive(input.betrag, "Betrag")?.ok_or_else(|| invalid("Betrag fehlt (größer als 0)"))?;
    let mut text = manual_text(input.text.as_deref().unwrap_or(""))?;
    if let Some(p) = input.projekt_id {
        if tx.scalar("SELECT COUNT(*) FROM projekt WHERE ID = ?", &[Value::Int(p)]).await?.as_i64().unwrap_or(0) == 0 {
            return Err(not_found(format!("Projekt {p} nicht gefunden")));
        }
    }
    let acc = Accounts::on(tx, datum).await?;
    let info = ChartInfo::load(tx).await?;
    let chart = acc.chart.clone();
    if !["geldtransit", "privatentnahme", "privateinlage", "nebenkosten", OPENING].contains(&kind) && (input.bankkonto_id.is_some() || input.nach_bankkonto_id.is_some()) {
        return Err(invalid("Bankkonto nur bei den Vorlagen mit Zahlungskonto angeben"));
    }
    // the own bank accounts of the booking (J4): bank side, and the other side of a transfer between two
    let (mut bank_id, mut other_bank_id) = (None, None);
    let (soll, haben, case) = match kind {
        "privatentnahme" => {
            let (_, b, m) = money_side(tx, &acc, input.konto.as_deref(), input.bankkonto_id).await?;
            bank_id = b;
            (acc.get(PRIVATE_WITHDRAWAL)?, m, PRIVATE_WITHDRAWAL.to_string())
        }
        "privateinlage" => {
            let (_, b, m) = money_side(tx, &acc, input.konto.as_deref(), input.bankkonto_id).await?;
            bank_id = b;
            (m, acc.get(PRIVATE_DEPOSIT)?, PRIVATE_DEPOSIT.to_string())
        }
        "geldtransit" => {
            let von = input.von.as_deref().ok_or_else(|| invalid("Geldtransit: von (bank, kasse, paypal) angeben"))?;
            let nach = input.nach.as_deref().ok_or_else(|| invalid("Geldtransit: nach (bank, kasse, paypal) angeben"))?;
            let (from, fb, a) = money_side(tx, &acc, Some(von), input.bankkonto_id).await?;
            let (to, tb, b) = money_side(tx, &acc, Some(nach), input.nach_bankkonto_id).await?;
            // between two own bank accounts with their own ledger accounts (J4) a transfer is fine
            if from == to && (from != BANK || fb == tb || a == b) {
                return Err(invalid("Geldtransit: von und nach sind dasselbe Konto"));
            }
            (bank_id, other_bank_id) = match (fb, tb) {
                (Some(f), t) => (Some(f), t),
                (None, t) => (t, None),
            };
            (b, a, "geldtransit".to_string())
        }
        "nebenkosten" => {
            let (_, b, m) = money_side(tx, &acc, input.konto.as_deref(), input.bankkonto_id).await?;
            bank_id = b;
            (acc.get(journal::BANK_FEES)?, m, journal::BANK_FEES.to_string())
        }
        OPENING => {
            let (_, b, m) = money_side(tx, &acc, input.konto.as_deref(), input.bankkonto_id).await?;
            bank_id = b;
            let gegen = input.gegen.as_deref().map(str::trim).filter(|g| !g.is_empty()).unwrap_or(OPENING_BALANCES).to_lowercase();
            let counter = match gegen.as_str() {
                OPENING_BALANCES => acc.get(OPENING_BALANCES)?,
                PRIVATE_DEPOSIT if !input.negativ => acc.get(PRIVATE_DEPOSIT)?,
                PRIVATE_DEPOSIT => return Err(invalid("Ein negativer Anfangsbestand (Überziehung) ist keine Privateinlage: gegen Saldenvorträge buchen")),
                g => return Err(invalid(format!("Eröffnungsbuchung gegen „{g}“: saldenvortrag oder privateinlage"))),
            };
            // once per ledger account (bank accounts sharing one share it); a reversed one does not count.
            // The mapping rows of the account are locked first, so two opening bookings cannot both pass the check.
            crate::db::crud::lock_where(tx, ACCOUNTS, "Kontenrahmen = ? AND Konto = ?", &[Value::Text(chart.clone()), Value::Text(m.clone())]).await?;
            let open = tx
                .query(
                    &format!(
                        "SELECT b.Buchungsnr FROM {t} b WHERE b.Buchungsfall = ? AND b.Kontenrahmen = ? AND (b.Soll_Konto = ? OR b.Haben_Konto = ?) \
                         AND b.Storno_Von_ID IS NULL AND NOT EXISTS (SELECT 1 FROM {t} x WHERE x.Storno_Von_ID = b.ID)",
                        t = journal::TABLE
                    ),
                    &[Value::Text(OPENING.into()), Value::Text(chart.clone()), Value::Text(m.clone()), Value::Text(m.clone())],
                )
                .await?;
            if let Some(nr) = open.first().and_then(|r| r.text("buchungsnr")) {
                return Err(conflict(format!("Für Konto {m} gibt es schon die Eröffnungsbuchung {nr}: nur eine je Sachkonto – erst stornieren, dann neu buchen")));
            }
            // the opening balance comes before every other booking of the account (reversed pairs aside)
            let first = tx
                .query(
                    &format!(
                        "SELECT b.Buchungsnr, b.Belegdatum FROM {t} b WHERE b.Kontenrahmen = ? AND (b.Soll_Konto = ? OR b.Haben_Konto = ?) AND b.Belegdatum < ? \
                         AND b.Storno_Von_ID IS NULL AND NOT EXISTS (SELECT 1 FROM {t} x WHERE x.Storno_Von_ID = b.ID) ORDER BY b.Belegdatum, b.ID LIMIT 1",
                        t = journal::TABLE
                    ),
                    &[Value::Text(chart.clone()), Value::Text(m.clone()), Value::Text(m.clone()), Value::Date(datum)],
                )
                .await?;
            if let Some(r) = first.first() {
                let nr = r.text("buchungsnr").unwrap_or_default();
                let am = crate::domain::invoice::date(r, "belegdatum").map(super::einvoice::de_date).unwrap_or_default();
                return Err(conflict(format!(
                    "Auf Konto {m} gibt es schon die Buchung {nr} vom {am}, vor dem {}: die Eröffnungsbuchung muss vor allen Buchungen des Kontos liegen – Stichtag früher wählen",
                    super::einvoice::de_date(datum)
                )));
            }
            if input.negativ {
                (counter, m, OPENING.to_string())
            } else {
                (m, counter, OPENING.to_string())
            }
        }
        _ => {
            let s = sales_company::check_account(input.soll.as_deref().unwrap_or(""))?;
            let h = sales_company::check_account(input.haben.as_deref().unwrap_or(""))?;
            for k in [&s, &h] {
                if !info.exists(&chart, k) {
                    return Err(invalid(format!("Konto {k} gibt es im Kontenrahmen {chart} nicht (Kontenrahmen des Belegdatums)")));
                }
                if info.account(&chart, k).is_some_and(|a| !a.aktiv) {
                    return Err(invalid(format!(
                        "Konto {k} ist deaktiviert (Einstellungen → Kontenrahmen): für neue Buchungen ein anderes Konto wählen oder das Konto wieder aktivieren"
                    )));
                }
                // open items and payables are kept per document
                if info.is(&chart, k, RECEIVABLES) || info.is(&chart, k, PAYABLES) {
                    return Err(invalid(format!(
                        "Konto {k} ist ein Sammelkonto für offene Posten (Forderungen bzw. Verbindlichkeiten): Zahlungen über die Rechnung bzw. den Eingangsbeleg buchen"
                    )));
                }
            }
            if kind == "korrektur" {
                let (ts, th) = (info.typ(&chart, &s), info.typ(&chart, &h));
                if !(ts == th && matches!(ts, Some(INCOME) | Some(EXPENSE))) {
                    return Err(invalid(format!(
                        "Korrekturbuchung nur zwischen zwei Aufwandskonten oder zwei Erlöskonten ({s}: {}, {h}: {})",
                        ts.unwrap_or("unbekannt"),
                        th.unwrap_or("unbekannt")
                    )));
                }
                let bezug = input.bezug.as_deref().map(str::trim).filter(|b| !b.is_empty()).ok_or_else(|| invalid("Korrekturbuchung: Bezug angeben (Buchungs- oder Belegnummer)"))?;
                let found = tx
                    .scalar(&format!("SELECT COUNT(*) FROM {} WHERE Buchungsnr = ? OR Belegnr = ?", journal::TABLE), &[Value::Text(bezug.into()), Value::Text(bezug.into())])
                    .await?
                    .as_i64()
                    .unwrap_or(0);
                if found == 0 {
                    return Err(invalid(format!("Korrekturbuchung: Bezug {bezug} ist keine Buchungs- oder Belegnummer des Journals")));
                }
                text = manual_text(&format!("Korr. {bezug}: {text}"))
                    .map_err(|_| invalid(format!("Buchungstext mit Bezug „Korr. {bezug}: …“ ist länger als {TEXT_MAX} Zeichen – Text kürzen")))?;
            }
            (s, h, if kind == "korrektur" { "korrektur".into() } else { "manuell".into() })
        }
    };
    if soll == haben {
        return Err(invalid(format!("Soll- und Habenkonto sind gleich ({soll})")));
    }
    let p = Post {
        belegdatum: datum,
        soll,
        haben,
        kontenrahmen: chart,
        betrag,
        buchungsfall: case,
        belegart: KIND_OWN,
        belegnr: String::new(),
        rechnung_id: None,
        adr_id: None,
        bankkonto_id: bank_id,
        gegen_bankkonto_id: other_bank_id,
        storno_von_id: None,
        text,
        eingangsbeleg_id: None,
        projekt_id: input.projekt_id,
        bewegung_id: None,
    };
    let nr = journal::post(tx, actor, &p).await?;
    let b = one_tx(tx, &nr).await?;
    tracing::debug!("Manuelle Buchung {nr} ({kind}, {}) vorbereitet ({})", journal::money(betrag), actor.user);
    Ok(b)
}

async fn one_tx(tx: &mut Tx, nr: &str) -> Result<Booking> {
    let sql = format!("{} WHERE Buchungsnr = ?", journal::select_for(tx.backend, &tx.schema));
    let r = tx.query_one(&sql, &[Value::Text(nr.into())]).await?.ok_or_else(|| not_found(format!("Buchung {nr} nicht gefunden")))?;
    journal::booking_of(&r)
}

/// Reverses a manual booking (`Storno`, accounts swapped, `Storno_Von_ID`),
/// dated `am` (default today; not before the booking, not in the future).
/// Only manual bookings: the others are reversed through their document.
pub async fn cancel_manual(db: &Db, actor: &Actor, booking_id: i64, am: Option<NaiveDate>, grund: Option<&str>) -> Result<Booking> {
    let mut tx = db.begin(&actor.user).await?;
    let out = cancel_manual_tx(&mut tx, actor, booking_id, am, grund).await?;
    tx.commit().await?;
    tracing::info!("Manuelle Buchung {booking_id} storniert durch {} ({})", out.buchungsnr, actor.user);
    Ok(out)
}

/// [`cancel_manual`] in the caller's transaction (bank reconciliation); not committed.
pub(crate) async fn cancel_manual_tx(tx: &mut Tx, actor: &Actor, booking_id: i64, am: Option<NaiveDate>, grund: Option<&str>) -> Result<Booking> {
    if !journal::available(&tx.schema) {
        return Err(conflict("Das Buchungsjournal fehlt (ElagER-Erweiterung v32)"));
    }
    let sql = format!("{} WHERE ID = ?{}", journal::select_for(tx.backend, &tx.schema), tx.for_update());
    let b = tx.query_one(&sql, &[Value::Int(booking_id)]).await?.ok_or_else(|| not_found(format!("Buchung {booking_id} nicht gefunden")))?;
    let b = journal::booking_of(&b)?;
    if b.belegart != KIND_OWN || b.storno_von_id.is_some() {
        return Err(invalid(format!(
            "Buchung {} ist keine manuelle Buchung (Eigenbeleg): stornieren über ihren Beleg (Rechnung, Zahlung, Eingangsbeleg)",
            b.buchungsnr
        )));
    }
    let done = tx.scalar(&format!("SELECT COUNT(*) FROM {} WHERE Storno_Von_ID = ?", journal::TABLE), &[Value::Int(b.id)]).await?.as_i64().unwrap_or(0);
    if done > 0 {
        return Err(conflict(format!("Buchung {} ist schon storniert", b.buchungsnr)));
    }
    let today = super::today();
    let am = am.unwrap_or(today);
    if am > today {
        return Err(invalid(format!("Stornodatum {} liegt in der Zukunft", super::einvoice::de_date(am))));
    }
    if b.belegdatum.is_some_and(|d| am < d) {
        return Err(invalid(format!("Stornodatum {} liegt vor dem Belegdatum der Buchung", super::einvoice::de_date(am))));
    }
    // the user picks this date: refused in a locked period, not moved
    journal::check_open_period(tx, am).await?;
    let text = match grund.map(str::trim).filter(|g| !g.is_empty()) {
        Some(g) => manual_text(&format!("Storno {}: {g}", b.buchungsnr)).map_err(|_| invalid(format!("Storno-Text ist länger als {TEXT_MAX} Zeichen – Grund kürzen")))?,
        None => format!("Storno {}", b.buchungsnr),
    };
    // a booking of a disposal of a fixed asset reverses the whole disposal (v51)
    let disposal = super::disposal::guard_manual_cancel_tx(tx, &b).await?;
    let nr = mirror_tx(tx, actor, &b, am, text).await?;
    if let Some(id) = disposal {
        super::disposal::revert_tx(tx, actor, id, am).await?;
    }
    let out = one_tx(tx, &nr).await?;
    tracing::debug!("Manuelle Buchung {} storniert durch {nr} ({})", b.buchungsnr, actor.user);
    Ok(out)
}

/// Writes the reversal of booking `b` (`Storno`, accounts swapped,
/// `Storno_Von_ID`) dated `am` with `text` – no checks (the caller's).
pub(crate) async fn mirror_tx(tx: &mut Tx, actor: &Actor, b: &Booking, am: NaiveDate, text: String) -> Result<String> {
    let p = Post {
        belegdatum: am,
        soll: b.haben_konto.clone(),
        haben: b.soll_konto.clone(),
        kontenrahmen: b.kontenrahmen.clone(),
        betrag: b.betrag,
        buchungsfall: b.buchungsfall.clone(),
        belegart: KIND_CANCEL,
        belegnr: b.belegnr.clone().unwrap_or_else(|| b.buchungsnr.clone()),
        rechnung_id: None,
        adr_id: b.adr_id,
        bankkonto_id: b.bankkonto_id,
        gegen_bankkonto_id: b.gegen_bankkonto_id,
        storno_von_id: Some(b.id),
        text,
        eingangsbeleg_id: None,
        projekt_id: b.projekt_id,
        bewegung_id: None,
    };
    journal::post(tx, actor, &p).await
}

// ---------------------------------------------------------------------------
// Account sheet and trial balance
// ---------------------------------------------------------------------------

/// Debit +, credit − of booking `b` on account `k`.
fn signed(b: &Booking, k: &str) -> Decimal {
    match (b.soll_konto == k, b.haben_konto == k) {
        (true, false) => b.betrag,
        (false, true) => -b.betrag,
        _ => Decimal::ZERO,
    }
}

fn money2(d: Decimal) -> Decimal {
    decimal::fixed(d, Scale::Money)
}

/// Filter of [`account_sheet`].
#[derive(Debug, Default, Clone, Deserialize)]
pub struct SheetFilter {
    pub konto: String,
    /// default: the chart valid today
    pub kontenrahmen: Option<String>,
    /// personal account (debtor or creditor)
    pub adr_id: Option<i64>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
}

/// A line of the account sheet.
#[derive(Debug, Clone, Serialize)]
pub struct SheetRow {
    pub id: i64,
    pub buchungsnr: String,
    pub belegdatum: Option<NaiveDate>,
    pub gegenkonto: String,
    pub soll: Option<Decimal>,
    pub haben: Option<Decimal>,
    /// running balance (debit − credit)
    pub saldo: Decimal,
    pub belegart: String,
    pub belegnr: Option<String>,
    pub buchungsfall: String,
    pub text: Option<String>,
    pub adr_id: Option<i64>,
    pub rechnung_id: Option<i64>,
    pub eingangsbeleg_id: Option<i64>,
    pub storno_von_id: Option<i64>,
    pub projekt_id: Option<i64>,
}

/// The account sheet.
#[derive(Debug, Clone, Serialize)]
pub struct Sheet {
    pub kontenrahmen: String,
    pub konto: String,
    pub bezeichnung: Option<String>,
    pub typ: Option<String>,
    pub adr_id: Option<i64>,
    pub adr_name: Option<String>,
    pub von: Option<NaiveDate>,
    pub bis: Option<NaiveDate>,
    /// balance before `von` (debit − credit); revenue and expense accounts
    /// only from [`Sheet::saldo_ab`] on
    pub anfangssaldo: Decimal,
    /// revenue and expense accounts with `von`: January 1 of the `von` year,
    /// from which on they are balanced (like the trial balance)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saldo_ab: Option<NaiveDate>,
    pub summe_soll: Decimal,
    pub summe_haben: Decimal,
    pub endsaldo: Decimal,
    pub zeilen: Vec<SheetRow>,
    pub hinweis: &'static str,
}

/// The bookings of one account up to `bis` in `chart` (all charts: None), in order.
async fn bookings_of(tx: &mut Tx, chart: Option<&str>, konto: Option<&str>, adr_id: Option<i64>, bis: Option<NaiveDate>) -> Result<Vec<Booking>> {
    let mut sql = format!("{} WHERE 1 = 1", journal::select_for(tx.backend, &tx.schema));
    let mut p = Vec::new();
    if let Some(c) = chart {
        sql.push_str(" AND Kontenrahmen = ?");
        p.push(Value::Text(c.into()));
    }
    if let Some(k) = konto {
        sql.push_str(" AND (Soll_Konto = ? OR Haben_Konto = ?)");
        p.push(Value::Text(k.into()));
        p.push(Value::Text(k.into()));
    }
    if let Some(a) = adr_id {
        sql.push_str(" AND Adr_ID = ?");
        p.push(Value::Int(a));
    }
    if let Some(d) = bis {
        sql.push_str(" AND Belegdatum <= ?");
        p.push(Value::Date(d));
    }
    sql.push_str(" ORDER BY Belegdatum, ID");
    tx.query(&sql, &p).await?.iter().map(journal::booking_of).collect()
}

/// The account sheet of `f.konto` (optionally of one personal account) with
/// the opening balance before `von` and the running balance.
pub async fn account_sheet(db: &Db, f: &SheetFilter) -> Result<Sheet> {
    let konto = sales_company::check_account(&f.konto)?;
    if let (Some(a), Some(b)) = (f.von, f.bis) {
        if a > b {
            return Err(invalid("Zeitraum: von liegt nach bis"));
        }
    }
    let chart = match f.kontenrahmen.as_deref().filter(|c| !c.trim().is_empty()) {
        Some(c) => sales_company::check_chart(c)?,
        None => current_chart(db).await?,
    };
    let mut out = Sheet {
        kontenrahmen: chart.clone(),
        konto: konto.clone(),
        bezeichnung: None,
        typ: None,
        adr_id: f.adr_id,
        adr_name: None,
        von: f.von,
        bis: f.bis,
        anfangssaldo: money2(Decimal::ZERO),
        saldo_ab: None,
        summe_soll: money2(Decimal::ZERO),
        summe_haben: money2(Decimal::ZERO),
        endsaldo: money2(Decimal::ZERO),
        zeilen: Vec::new(),
        hinweis: NOT_ADVICE,
    };
    if !journal::available(&*db.schema().await) {
        return Ok(out);
    }
    let mut tx = db.begin_read().await?;
    let info = ChartInfo::load(&mut tx).await?;
    out.bezeichnung = info.name(&chart, &konto).or_else(|| info.cases_of(&chart, &konto).first().cloned());
    out.typ = info.typ(&chart, &konto).map(str::to_string);
    if let Some(a) = f.adr_id {
        out.adr_name = tx.scalar("SELECT Bezeichnung FROM adr WHERE ID = ?", &[Value::Int(a)]).await?.to_text();
    }
    // revenue and expense accounts start each calendar year at 0 (review #191, S3)
    if matches!(out.typ.as_deref(), Some(INCOME) | Some(EXPENSE)) {
        out.saldo_ab = f.von.and_then(|v| NaiveDate::from_ymd_opt(v.year(), 1, 1));
    }
    let rows = bookings_of(&mut tx, Some(&chart), Some(&konto), f.adr_id, f.bis).await?;
    let mut saldo = Decimal::ZERO;
    let (mut s, mut h) = (Decimal::ZERO, Decimal::ZERO);
    for b in rows {
        let v = signed(&b, &konto);
        if out.saldo_ab.is_some_and(|y| b.belegdatum.is_some_and(|d| d < y)) {
            continue;
        }
        if f.von.is_some_and(|von| b.belegdatum.is_some_and(|d| d < von)) {
            out.anfangssaldo += v;
            saldo += v;
            continue;
        }
        saldo += v;
        let soll = (b.soll_konto == konto).then_some(b.betrag);
        let haben = (b.haben_konto == konto).then_some(b.betrag);
        s += soll.unwrap_or_default();
        h += haben.unwrap_or_default();
        out.zeilen.push(SheetRow {
            id: b.id,
            gegenkonto: if b.soll_konto == konto { b.haben_konto.clone() } else { b.soll_konto.clone() },
            soll,
            haben,
            saldo: money2(saldo),
            buchungsnr: b.buchungsnr,
            belegdatum: b.belegdatum,
            belegart: b.belegart,
            belegnr: b.belegnr,
            buchungsfall: b.buchungsfall,
            text: b.text,
            adr_id: b.adr_id,
            rechnung_id: b.rechnung_id,
            eingangsbeleg_id: b.eingangsbeleg_id,
            storno_von_id: b.storno_von_id,
            projekt_id: b.projekt_id,
        });
    }
    out.anfangssaldo = money2(out.anfangssaldo);
    out.summe_soll = money2(s);
    out.summe_haben = money2(h);
    out.endsaldo = money2(saldo);
    Ok(out)
}

/// A line of the trial balance.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TrialRow {
    pub kontenrahmen: String,
    pub konto: String,
    pub bezeichnung: Option<String>,
    pub typ: Option<String>,
    pub anfangssaldo: Decimal,
    pub soll: Decimal,
    pub haben: Decimal,
    pub endsaldo: Decimal,
}

/// The trial balance (Summen- und Saldenliste) of a period.
#[derive(Debug, Clone, Serialize)]
pub struct TrialBalance {
    pub von: NaiveDate,
    pub bis: NaiveDate,
    pub zeilen: Vec<TrialRow>,
    pub summe_soll: Decimal,
    pub summe_haben: Decimal,
    pub hinweis: &'static str,
}

/// First and last day of `periode` (`JJJJ-MM`) or of year `jahr`; default
/// the running year.
pub fn period_range(periode: Option<&str>, jahr: Option<i32>) -> Result<(NaiveDate, NaiveDate)> {
    if let Some(p) = periode.map(str::trim).filter(|p| !p.is_empty()) {
        let first = NaiveDate::parse_from_str(&format!("{p}-01"), "%Y-%m-%d").ok().filter(|_| p.len() == 7).ok_or_else(|| invalid(format!("Periode „{p}“: JJJJ-MM erwartet")))?;
        return Ok((first, month_end(first)));
    }
    let y = jahr.unwrap_or_else(|| super::today().year());
    let first = NaiveDate::from_ymd_opt(y, 1, 1).ok_or_else(|| invalid(format!("Jahr {y} ungültig")))?;
    Ok((first, NaiveDate::from_ymd_opt(y, 12, 31).unwrap_or(first)))
}

/// Last day of the month of `d`.
pub fn month_end(d: NaiveDate) -> NaiveDate {
    let (y, m) = if d.month() == 12 { (d.year() + 1, 1) } else { (d.year(), d.month() + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).and_then(|n| n.pred_opt()).unwrap_or(d)
}

/// The trial balance of `periode` (`JJJJ-MM`) or year `jahr` (default: this
/// year), every account with a balance or movement, of every chart.
pub async fn trial_balance(db: &Db, periode: Option<&str>, jahr: Option<i32>) -> Result<TrialBalance> {
    let (von, bis) = period_range(periode, jahr)?;
    let mut out = TrialBalance { von, bis, zeilen: Vec::new(), summe_soll: money2(Decimal::ZERO), summe_haben: money2(Decimal::ZERO), hinweis: NOT_ADVICE };
    if !journal::available(&*db.schema().await) {
        return Ok(out);
    }
    let mut tx = db.begin_read().await?;
    let info = ChartInfo::load(&mut tx).await?;
    let year_start = NaiveDate::from_ymd_opt(von.year(), 1, 1).unwrap_or(von);
    // (chart, account) → (opening, debit, credit)
    let mut m: BTreeMap<(String, String), (Decimal, Decimal, Decimal)> = BTreeMap::new();
    for b in bookings_of(&mut tx, None, None, None, Some(bis)).await? {
        let Some(d) = b.belegdatum else { continue };
        for (k, debit) in [(&b.soll_konto, true), (&b.haben_konto, false)] {
            let e = m.entry((b.kontenrahmen.clone(), k.clone())).or_default();
            if d >= von {
                if debit {
                    e.1 += b.betrag
                } else {
                    e.2 += b.betrag
                }
            } else {
                // revenue and expense accounts start each calendar year at 0
                let pl = matches!(info.typ(&b.kontenrahmen, k), Some(INCOME) | Some(EXPENSE));
                if !pl || d >= year_start {
                    e.0 += if debit { b.betrag } else { -b.betrag };
                }
            }
        }
    }
    let (mut ss, mut hh) = (Decimal::ZERO, Decimal::ZERO);
    for ((chart, konto), (a, s, h)) in m {
        if a.is_zero() && s.is_zero() && h.is_zero() {
            continue;
        }
        ss += s;
        hh += h;
        out.zeilen.push(TrialRow {
            bezeichnung: info.name(&chart, &konto).or_else(|| info.cases_of(&chart, &konto).first().cloned()),
            typ: info.typ(&chart, &konto).map(str::to_string),
            anfangssaldo: money2(a),
            soll: money2(s),
            haben: money2(h),
            endsaldo: money2(a + s - h),
            kontenrahmen: chart,
            konto,
        });
    }
    out.summe_soll = money2(ss);
    out.summe_haben = money2(hh);
    Ok(out)
}

#[cfg(test)]
#[path = "ledger_tests.rs"]
pub(crate) mod tests;
