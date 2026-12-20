// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the fixed assets (extension v47, domain: `domain::fixedassets`,
//! concept: `docs/BUCHHALTUNG.md`, "Anlagevermögen").
//!
//! * `elager_anlage` – the asset register (Anlagenverzeichnis): one row per
//!   incoming document released with the booking case `anlage` (unique
//!   `Eingangsbeleg_ID`), written in the release's transaction: name, date
//!   and cost of acquisition, the asset account the release debited, the
//!   depreciation method and useful life, `Status` (`aktiv`; `storniert`
//!   when the document is cancelled; `abgegangen` reserved for disposals,
//!   not built yet), `Buchungsdatum` = the journal date of the asset
//!   booking (the depreciation year follows it, not the document date).
//!   The book value is never stored: cost less the
//!   depreciation bookings not reversed.
//! * `elager_anlage_afa` – which depreciation booking (journal row,
//!   `Buchung_ID`, unique) belongs to which asset and fiscal year: the mark
//!   that keeps the yearly run from booking an asset twice. A reversed
//!   booking (storno in the journal) no longer counts.
//! * The designations of SKR03 0490 and 4830 of an older seed (scka:
//!   "Geleistete Anzahlungen und Anlagen im Bau", "Abschreibungen auf
//!   Sachanlagen (außerplanmäßig)") become the new ones, once (marker
//!   `konto_names_v47`) and only while the row still has the old built-in
//!   name: a designation the user changed stays.
//! * Booking cases `anlage` (asset account) and `afa` (depreciation expense)
//!   for charts seeded before, once (marker `konto_cases_v47`); the EÜR line
//!   of the depreciation account is set once where it is empty (marker
//!   `konto_afa_euer_v47`), a user's own line stays.
//!
//! No CHECK on `AfA_Methode` and `Status`: SQLite cannot change a CHECK of an
//! existing table, and further methods (linear) are planned; ElagER writes
//! only known values. EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum)
//! and the stamp/audit triggers of the sales tables; `db uninstall` removes
//! the triggers and keeps the tables (user data, also with `--purge`).

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers, CHECK};
use super::ddl_journal::add_cases;
use super::ddl_sales::{create_table, index, Col, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

pub const TABLE: &str = "elager_anlage";
pub const AFA_TABLE: &str = "elager_anlage_afa";
pub const TABLES: &[&str] = &[TABLE, AFA_TABLE];

/// Marker in `elager_meta`: the booking cases of v47 were added.
pub const CASES_V47: &str = "konto_cases_v47";
/// Booking cases added to the built-in charts by v47.
pub const NEW_CASES_V47: &[&str] = &["anlage", "afa"];
/// Marker in `elager_meta`: the EÜR line of the depreciation account was set.
pub const AFA_LINE_V47: &str = "konto_afa_euer_v47";

/// Marker in `elager_meta`: the designations of [`RENAMED_V47`] were checked.
pub const NAMES_V47: &str = "konto_names_v47";
/// The line of the Anlage EÜR the depreciation counts on (by name only, no
/// line number – BUCHHALTUNG open point 16; Steuerberater prüft).
pub const AFA_EUER_LINE: &str = "AfA auf bewegliche Wirtschaftsgüter";

const ANLAGE: &[Col] = &[
    ("Bezeichnung", Ty::Str(250), "NOT NULL"),
    // the document date (supplier's invoice, day of the contribution)
    ("Anschaffungsdatum", Ty::Date, "NOT NULL"),
    // the journal date of the asset booking (payment day, or the first open
    // month when the period was locked): the depreciation year follows it
    ("Buchungsdatum", Ty::Date, ""),
    // what the release debited the asset account (small business: gross)
    ("Anschaffungskosten", Ty::Money, "NOT NULL"),
    ("Eingangsbeleg_ID", Ty::Int, "NOT NULL"),
    ("Kontenrahmen", Ty::Str(20), "NOT NULL"),
    // the asset account the release debited
    ("Konto", Ty::Str(10), "NOT NULL"),
    // digital_1j (BMF 26.02.2021 / 22.02.2022); linear later
    ("AfA_Methode", Ty::Str(20), "NOT NULL"),
    ("Nutzungsdauer_Monate", Ty::Int, "NOT NULL"),
    // aktiv | storniert (document cancelled) | abgegangen (disposal, reserved)
    ("Status", Ty::Str(12), "NOT NULL DEFAULT 'aktiv'"),
    // reserved for disposals (Verkauf, Verschrottung, Entnahme)
    ("Abgang_Am", Ty::Date, ""),
];

const ANLAGE_AFA: &[Col] = &[
    ("Anlage_ID", Ty::Int, "NOT NULL"),
    ("Jahr", Ty::Int, "NOT NULL"),
    ("Betrag", Ty::Money, "NOT NULL"),
    // the journal row (elager_buchung.ID) of this depreciation
    ("Buchung_ID", Ty::Int, "NOT NULL"),
];

fn stamp_triggers(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for t in TABLES {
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
    }
    v
}

/// Removes the stamp/audit triggers of v47 (uninstall; PostgreSQL: they go
/// with the functions of the sales tables).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    let s: &[&str] = match b {
        Backend::Sqlite => &["ai", "au", "ad"],
        Backend::Postgres => &[],
        Backend::MySql => &["bi", "bu", "ai", "au", "ad"],
    };
    TABLES.iter().flat_map(|t| s.iter().map(move |s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect()
}

/// SKR03 accounts whose built-in designation changed in v47: (account, old, new).
pub const RENAMED_V47: &[(&str, &str, &str)] = &[
    ("0490", "Geleistete Anzahlungen und Anlagen im Bau", "Sonstige Betriebs- und Geschäftsausstattung (Steuerberater prüft)"),
    ("4830", "Abschreibungen auf Sachanlagen (außerplanmäßig)", "Abschreibungen auf Sachanlagen (Steuerberater prüft)"),
];

/// Renames the SKR03 rows of [`RENAMED_V47`] once, only where the old
/// built-in designation is unchanged (the user's own name stays).
fn renames(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{NAMES_V47}')");
    let mut v: Vec<String> = RENAMED_V47
        .iter()
        .map(|(k, old, new)| {
            format!(
                "UPDATE elager_konto SET Bezeichnung = '{new}', Quelle = 'elager' WHERE Kontenrahmen = 'SKR03' AND Konto = '{k}' \
                 AND Bezeichnung = '{old}' AND (Quelle IS NULL OR Quelle IN ('scka', 'gnucash')) AND {todo}"
            )
        })
        .collect();
    v.push(format!("INSERT INTO elager_meta (name, val, txt) SELECT '{NAMES_V47}', 1, 'Bezeichnungen SKR03 0490/4830 v47 angepasst'{dual} WHERE {todo}"));
    v
}

/// The EÜR line of the account mapped to `afa`, once and only where the
/// account has none yet (a user's own line stays; the chart rows of a new
/// installation bring it along).
fn afa_line(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{AFA_LINE_V47}')");
    // MySQL/MariaDB refuse a subquery on the table being updated: the mapping is another table
    vec![
        format!(
            "UPDATE elager_konto SET EUER_Zeile = '{AFA_EUER_LINE}' WHERE (EUER_Zeile IS NULL OR EUER_Zeile = '') AND {todo} \
             AND EXISTS (SELECT 1 FROM elager_konto_zuordnung z WHERE z.Kontenrahmen = elager_konto.Kontenrahmen \
             AND z.Konto = elager_konto.Konto AND z.Buchungsfall = 'afa')"
        ),
        format!("INSERT INTO elager_meta (name, val, txt) SELECT '{AFA_LINE_V47}', 1, 'EÜR-Zeile des AfA-Kontos v47 gesetzt'{dual} WHERE {todo}"),
    ]
}

/// All statements of v47 (each idempotent; needs the sales tables, their
/// PostgreSQL functions, the journal and the full charts, i.e. run after
/// `ddl_ledger::statements`). No reference to EleLa's tables.
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![
        create_table(b, TABLE, ANLAGE, &["CHECK (Anschaffungskosten > 0)", "CHECK (Nutzungsdauer_Monate > 0)"]),
        index(b, true, "elager_anlage_beleg_ux", TABLE, "Eingangsbeleg_ID"),
        create_table(b, AFA_TABLE, ANLAGE_AFA, &["CHECK (Betrag > 0)"]),
        index(b, true, "elager_anlage_afa_buchung_ux", AFA_TABLE, "Buchung_ID"),
        index(b, false, "elager_anlage_afa_jahr_ix", AFA_TABLE, "Anlage_ID, Jahr"),
    ];
    if b == Backend::MySql {
        for (t, i) in [(TABLE, "elager_anlage_beleg_ux"), (AFA_TABLE, "elager_anlage_afa_buchung_ux")] {
            v.push(format!("{CHECK}Eindeutiger Index {i} fehlt nach dem Upgrade (CREATE INDEX fehlgeschlagen?), Version nicht erhöht\nSELECT 1 FROM {t} FORCE INDEX ({i}) WHERE 1 = 0"));
        }
    }
    v.extend(stamp_triggers(b));
    // the cases first: the EÜR line follows the account mapped to afa
    v.extend(add_cases(b, CASES_V47, NEW_CASES_V47, "Buchungsfälle v47 (Anlagevermögen, AfA) ergänzt"));
    v.extend(afa_line(b));
    v.extend(renames(b));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_create_both_tables() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for t in TABLES {
                assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {t} (")), "{t} on {b:?}");
            }
            assert!(s.contains("elager_anlage_beleg_ux") && s.contains("elager_anlage_afa_buchung_ux"), "{b:?}");
            assert!(s.contains(CASES_V47) && s.contains(AFA_LINE_V47) && s.contains(NAMES_V47), "{b:?}");
            // no EleLa table: the CI runs it on databases without the EleLa schema
            assert!(!s.contains(" projekt ") && !s.contains(" adr "), "{b:?}");
            assert_eq!(uninstall_statements(b).is_empty(), b == Backend::Postgres);
        }
    }

    #[test]
    fn builtin_charts_have_the_new_cases() {
        let rows = crate::domain::sales_company::builtin_accounts();
        for (chart, anlage, afa) in [("SKR03", "0490", "4830"), ("SKR04", "0690", "6220")] {
            assert!(rows.iter().any(|r| r.kontenrahmen == chart && r.buchungsfall == "anlage" && r.konto.as_deref() == Some(anlage)), "{chart}");
            assert!(rows.iter().any(|r| r.kontenrahmen == chart && r.buchungsfall == "afa" && r.konto.as_deref() == Some(afa)), "{chart}");
        }
        // the full charts know both accounts with their type, the AfA account with its EÜR line
        let chart = crate::domain::ledger::builtin_chart();
        for (c, k, typ) in [("SKR03", "0490", "aktiv"), ("SKR03", "4830", "aufwand"), ("SKR04", "0690", "aktiv"), ("SKR04", "6220", "aufwand")] {
            let r = chart.iter().find(|r| r.kontenrahmen == c && r.konto == k).unwrap_or_else(|| panic!("{c} {k}"));
            assert_eq!(r.typ.as_deref(), Some(typ), "{c} {k}");
            assert_eq!(r.euer_zeile.as_deref(), if typ == "aufwand" { Some(AFA_EUER_LINE) } else { None }, "{c} {k}");
        }
    }
}
