// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the disposals of fixed assets (Anlagenabgänge, extension v51,
//! domain: `domain::disposal`, concept: `docs/BUCHHALTUNG.md`,
//! "Anlagenabgänge").
//!
//! * `elager_anlage_abgang` – one row per disposal of an asset
//!   (`elager_anlage`): kind (`verkauf`, `verschrottung`, `verlust`,
//!   `entnahme`), day, amount (sale proceeds, Teilwert of a withdrawal),
//!   compensation (insurance, `verlust`), the book value written off, the
//!   reason, the payment account of a direct sale or compensation, the
//!   invoice (and its line) of a sale by invoice, `Belegnr` = the document
//!   number of its journal rows (the own receipt of a direct disposal, the
//!   invoice number of a sale by invoice), the journal rows themselves
//!   (`Abgang_Buchung_ID` write-off, `Gegen_Buchung_ID` proceeds, Entnahme or
//!   compensation, `AfA_Buchung_ID` the AfA booked with it), an optional file (receipt,
//!   police report) and the reversal (`Storno_Am`, `Storno_Von`). The asset
//!   row itself keeps `Status` (`abgegangen`) and `Abgang_Am`.
//!   Lock triggers: a disposal is fixed from the insert on, only its
//!   reversal is entered once; rows are never deleted (GoBD).
//! * `elager_rechnungpos.Anlage_ID` – an invoice line that sells an asset
//!   (asset picker of the invoice editor). Not in the lock list of the
//!   invoice lines (the column is added after their triggers): the disposal
//!   row written when the invoice is issued is the binding record.
//! * Booking cases `anlage_erloes`, `anlage_abgang`, `anlage_afaa`,
//!   `entnahme_gegenstand`, `anlage_entschaedigung` for charts seeded before
//!   (marker `konto_cases_v51`); the accounts they map to get the flag
//!   „Steuerberater prüft“ and – where empty – their EÜR line, once
//!   (marker `konto_abgang_v51`): a user's own line stays.
//!
//! EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum) and the stamp/audit
//! triggers of the sales tables; `db uninstall` removes the stamp triggers
//! and keeps the table (user data, also with `--purge`).

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers, CHECK, TRY};
use super::ddl_journal::add_cases;
use super::ddl_sales::{create_table, index, lock_triggers, protected_changed, Col, Rule, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

pub const TABLE: &str = "elager_anlage_abgang";

/// Marker in `elager_meta`: the booking cases of v51 were added.
pub const CASES_V51: &str = "konto_cases_v51";
/// Booking cases added to the built-in charts by v51.
pub const NEW_CASES_V51: &[&str] = &["anlage_erloes", "anlage_abgang", "anlage_afaa", "entnahme_gegenstand", "anlage_entschaedigung"];
/// Marker in `elager_meta`: flag and EÜR lines of the accounts of v51 were set.
pub const LINES_V51: &str = "konto_abgang_v51";

/// Lines of the Anlage EÜR (by name only, no line number – BUCHHALTUNG open
/// point 16; Steuerberater prüft) per new booking case.
pub const SALE_EUER_LINE: &str = "Veräußerung oder Entnahme von Anlagevermögen";
pub const BOOK_VALUE_EUER_LINE: &str = "Restbuchwert der ausgeschiedenen Anlagegüter";
/// The compensation (insurance) of a loss: other business income (Steuerberater prüft).
pub const COMPENSATION_EUER_LINE: &str = "Sonstige Betriebseinnahmen";
pub const EUER_LINES_V51: &[(&str, &str)] = &[
    ("anlage_erloes", SALE_EUER_LINE),
    ("entnahme_gegenstand", SALE_EUER_LINE),
    ("anlage_abgang", BOOK_VALUE_EUER_LINE),
    ("anlage_afaa", super::ddl_anlage::AFA_EUER_LINE),
    ("anlage_entschaedigung", COMPENSATION_EUER_LINE),
];

/// Values of `Art`.
pub const KINDS: &[&str] = &["verkauf", "verschrottung", "verlust", "entnahme"];

pub(super) const ABGANG: &[Col] = &[
    ("Anlage_ID", Ty::Int, "NOT NULL"),
    // verkauf | verschrottung | verlust | entnahme
    ("Art", Ty::Str(20), "NOT NULL"),
    ("Am", Ty::Date, "NOT NULL"),
    // sale proceeds (verkauf) or Teilwert (entnahme)
    ("Betrag", Ty::Money, ""),
    // compensation received (insurance, verlust)
    ("Entschaedigung", Ty::Money, ""),
    // the book value written off (after the depreciation of the year)
    ("Restbuchwert", Ty::Money, "NOT NULL"),
    ("Grund", Ty::Str(500), ""),
    // bank | kasse | paypal (direct sale, compensation) | forderung (sale by invoice)
    ("Konto", Ty::Str(12), ""),
    ("Bankkonto_ID", Ty::Int, ""),
    // sale by invoice: elager_rechnung.ID and elager_rechnungpos.ID
    ("Rechnung_ID", Ty::Int, ""),
    ("Rechnungpos_ID", Ty::Int, ""),
    // the document number of the journal rows (own receipt or invoice number)
    ("Belegnr", Ty::Str(30), ""),
    // journal rows (elager_buchung.ID): the write-off of the book value, the
    // other side (proceeds, withdrawal, compensation), the AfA booked with it
    ("Abgang_Buchung_ID", Ty::Int, ""),
    ("Gegen_Buchung_ID", Ty::Int, ""),
    ("AfA_Buchung_ID", Ty::Int, ""),
    ("Datei", Ty::Blob, ""),
    ("Datei_Name", Ty::Str(250), ""),
    ("Datei_Typ", Ty::Str(100), ""),
    ("Datei_SHA256", Ty::Str(64), ""),
    ("Erfasst_Am", Ty::Ts, ""),
    ("Erfasst_Von", Ty::Str(50), ""),
    // the reversal (storno of its bookings or of the invoice)
    ("Storno_Am", Ty::Date, ""),
    ("Storno_Von", Ty::Str(50), ""),
];

const MSG_FIXED: &str = "Anlagenabgang ist gebucht (GoBD): nur sein Storno wird einmal eingetragen";
const MSG_DEL: &str = "Anlagenabgänge werden nicht gelöscht (GoBD): stornieren";

fn checks(b: Backend) -> Vec<String> {
    let list = KINDS.iter().map(|a| format!("'{a}'")).collect::<Vec<_>>().join(", ");
    let mut v = vec![
        format!("CHECK (Art IN ({list}))"),
        "CHECK (Restbuchwert >= 0)".to_string(),
        "CHECK (Betrag IS NULL OR Betrag >= 0)".to_string(),
        "CHECK (Entschaedigung IS NULL OR Entschaedigung > 0)".to_string(),
    ];
    if b == Backend::Sqlite {
        v.push("CHECK (Am = date(Am))".into());
    }
    v
}

fn rules(b: Backend) -> Vec<Rule> {
    vec![
        Rule::new("UPDATE", protected_changed(b, ABGANG, &["Storno_Am", "Storno_Von"]), MSG_FIXED),
        Rule::new("UPDATE", format!("OLD.Storno_Am IS NOT NULL AND {}", protected_changed(b, ABGANG, &[])), MSG_FIXED),
        Rule::new("DELETE", "1 = 1", MSG_DEL),
    ]
}

fn stamp_triggers(b: Backend) -> Vec<String> {
    let t = TABLE;
    let mut v = Vec::new();
    match b {
        Backend::Sqlite => {
            for s in ["ai", "au", "ad"] {
                v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"));
            }
            v.extend(sqlite_stamp_triggers(t));
        }
        Backend::Postgres => {
            v.push(format!("DROP TRIGGER IF EXISTS elager_stamp_{t} ON {t}"));
            v.push(format!("CREATE TRIGGER elager_stamp_{t} BEFORE INSERT OR UPDATE ON {t} FOR EACH ROW EXECUTE FUNCTION {PG_STAMP_FN}()"));
            v.push(format!("DROP TRIGGER IF EXISTS elager_audit_{t} ON {t}"));
            v.push(format!("CREATE TRIGGER elager_audit_{t} AFTER INSERT OR UPDATE OR DELETE ON {t} FOR EACH ROW EXECUTE FUNCTION {PG_AUDIT_FN}()"));
        }
        Backend::MySql => {
            for s in ["bi", "bu", "ai", "au", "ad"] {
                v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"));
            }
            v.extend(mysql_stamp_triggers(t));
        }
    }
    v
}

/// Removes the stamp/audit triggers of v51 (uninstall; PostgreSQL: they go
/// with the functions of the sales tables). The table and its lock triggers stay.
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    let s: &[&str] = match b {
        Backend::Sqlite => &["ai", "au", "ad"],
        Backend::Postgres => &[],
        Backend::MySql => &["bi", "bu", "ai", "au", "ad"],
    };
    s.iter().map(|s| format!("DROP TRIGGER IF EXISTS elager_{TABLE}_{s}")).collect()
}

/// `elager_rechnungpos.Anlage_ID` (an invoice line selling an asset).
fn line_column(b: Backend) -> Vec<String> {
    let mut v = vec![match b {
        Backend::Postgres => "ALTER TABLE elager_rechnungpos ADD COLUMN IF NOT EXISTS Anlage_ID INTEGER".to_string(),
        _ => format!("{TRY}ALTER TABLE elager_rechnungpos ADD COLUMN Anlage_ID INTEGER"),
    }];
    if b != Backend::Postgres {
        v.push(format!(
            "{CHECK}Spalte Anlage_ID von elager_rechnungpos fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT Anlage_ID FROM elager_rechnungpos WHERE 1 = 0"
        ));
    }
    v
}

/// The accounts mapped to the new cases: flag „Steuerberater prüft“ and the
/// EÜR line where none is set, once (a user's own line stays).
fn account_lines(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{LINES_V51}')");
    let mapped = |cases: &str| {
        format!(
            "EXISTS (SELECT 1 FROM elager_konto_zuordnung z WHERE z.Kontenrahmen = elager_konto.Kontenrahmen \
             AND z.Konto = elager_konto.Konto AND z.Buchungsfall IN ({cases}))"
        )
    };
    let all = NEW_CASES_V51.iter().map(|c| format!("'{c}'")).collect::<Vec<_>>().join(", ");
    // MySQL/MariaDB refuse a subquery on the table being updated: the mapping is another table
    let mut v = vec![format!("UPDATE elager_konto SET StB_Pruefen = 1 WHERE {} AND {todo}", mapped(&all))];
    for (case, line) in EUER_LINES_V51 {
        v.push(format!(
            "UPDATE elager_konto SET EUER_Zeile = '{line}' WHERE (EUER_Zeile IS NULL OR EUER_Zeile = '') AND {} AND {todo}",
            mapped(&format!("'{case}'"))
        ));
    }
    v.push(format!("INSERT INTO elager_meta (name, val, txt) SELECT '{LINES_V51}', 1, 'Konten der Anlagenabgänge v51 gekennzeichnet'{dual} WHERE {todo}"));
    v
}

/// All statements of v51 (each idempotent; needs the sales tables, the
/// journal, the full charts with the columns of v48 and the asset register
/// of v47, i.e. run after them). No reference to EleLa's tables.
pub fn statements(b: Backend) -> Vec<String> {
    let c = checks(b);
    let mut v = vec![
        create_table(b, TABLE, ABGANG, &c.iter().map(String::as_str).collect::<Vec<_>>()),
        index(b, false, "elager_anlage_abgang_anlage_ix", TABLE, "Anlage_ID"),
        index(b, false, "elager_anlage_abgang_rechnung_ix", TABLE, "Rechnung_ID"),
        index(b, false, "elager_anlage_abgang_buchung_ix", TABLE, "Abgang_Buchung_ID"),
        index(b, false, "elager_anlage_abgang_gegen_ix", TABLE, "Gegen_Buchung_ID"),
    ];
    v.extend(line_column(b));
    v.extend(stamp_triggers(b));
    v.extend(lock_triggers(b, TABLE, &rules(b)));
    // the cases first: flag and lines follow the mapping
    v.extend(add_cases(b, CASES_V51, NEW_CASES_V51, "Buchungsfälle v51 (Anlagenabgänge) ergänzt"));
    v.extend(account_lines(b));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_create_the_table() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {TABLE} (")), "{b:?}");
            assert!(s.contains("Anlage_ID INTEGER") && s.contains(CASES_V51) && s.contains(LINES_V51), "{b:?}");
            // no EleLa table: the CI runs it on databases without the EleLa schema
            assert!(!s.contains(" projekt ") && !s.contains(" adr "), "{b:?}");
            assert_eq!(uninstall_statements(b).is_empty(), b == Backend::Postgres);
        }
    }

    #[test]
    fn builtin_charts_have_the_new_cases() {
        let rows = crate::domain::sales_company::builtin_accounts();
        let full = crate::domain::ledger::builtin_chart();
        for chart in ["SKR03", "SKR04"] {
            for case in NEW_CASES_V51 {
                let k = rows
                    .iter()
                    .find(|r| r.kontenrahmen == chart && r.buchungsfall == *case)
                    .and_then(|r| r.konto.clone())
                    .unwrap_or_else(|| panic!("{chart} {case}"));
                let r = full.iter().find(|r| r.kontenrahmen == chart && r.konto == k).unwrap_or_else(|| panic!("{chart} {k}"));
                assert!(r.pruefen, "{chart} {k}: Steuerberater prüft");
                let want = crate::domain::ledger::type_of_case(case).unwrap();
                assert_eq!(r.typ.as_deref(), Some(want), "{chart} {k}");
                let line = EUER_LINES_V51.iter().find(|l| l.0 == *case).map(|l| l.1);
                assert_eq!(r.euer_zeile.as_deref(), line, "{chart} {k}");
            }
        }
    }
}
