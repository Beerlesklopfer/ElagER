// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the full charts of accounts (extension v38, phase J3 of
//! `docs/BUCHHALTUNG.md`, domain: `domain::ledger`).
//!
//! * `elager_konto` – every account of a chart: one table for all charts
//!   (`Kontenrahmen`, as in `elager_konto_zuordnung`), unique per chart and
//!   account number, with designation, type (`aktiv`, `passiv`, `ertrag`,
//!   `aufwand`; empty = unknown), class (first digit) and the line of the
//!   Anlage EÜR the account goes to (`EUER_Zeile`, by name only; the tax
//!   adviser checks it). `Quelle` says where a row came from (`elager` = the
//!   account mapping, `gnucash`, `scka`, `zuordnung`, `nutzer`).
//! * Seeded from `data/kontenrahmen/*_konten.csv` at every install and
//!   upgrade: missing accounts are added, existing ones are never changed or
//!   deleted (the user's designation, type and EÜR line stay). The accounts of
//!   the mapping (`elager_konto_zuordnung`) that the chart lacks are added as
//!   well (`zuordnung`).
//! * v38 also adds the booking case `privatentnahme` (manual bookings) to the
//!   built-in charts already seeded, once (marker [`CASES_V38`]).
//!
//! * v48 (`db::ddl_konten`): `Aktiv`, `StB_Pruefen` and the template values
//!   `Vorlage_*`; the seed writes them for the rows it adds.
//!
//! The table follows EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum) and
//! gets the stamp/audit triggers of the sales tables; `db uninstall` removes
//! them and keeps the table.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers, CHECK};
use super::ddl_journal::add_cases;
use super::ddl_sales::{create_table, index, Col, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

pub const TABLE: &str = "elager_konto";

/// Marker in `elager_meta`: the booking cases new in v38 were added.
pub const CASES_V38: &str = "konto_cases_v38";

/// Booking cases added to the built-in charts by v38.
pub const NEW_CASES_V38: &[&str] = &["privatentnahme"];

/// Rows per seeding statement (SQLite allows 500 terms in a compound SELECT).
const CHUNK: usize = 200;

const KONTO: &[Col] = &[
    ("Kontenrahmen", Ty::Str(20), "NOT NULL"),
    ("Konto", Ty::Str(10), "NOT NULL"),
    ("Bezeichnung", Ty::Str(250), ""),
    // aktiv | passiv | ertrag | aufwand; NULL: unknown
    ("Typ", Ty::Str(10), ""),
    ("Klasse", Ty::Int, ""),
    // line of the Anlage EÜR, by name (no line number); the tax adviser checks it
    ("EUER_Zeile", Ty::Str(150), ""),
    ("Quelle", Ty::Str(20), ""),
    // v48 (see ddl_konten): active, the tax adviser's flag and the template values
    ("Aktiv", Ty::Flag, "NOT NULL DEFAULT 1"),
    ("StB_Pruefen", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Vorlage_Stand", Ty::Flag, "NOT NULL DEFAULT 0"),
    ("Vorlage_Bezeichnung", Ty::Str(250), ""),
    ("Vorlage_Typ", Ty::Str(10), ""),
    ("Vorlage_EUER_Zeile", Ty::Str(150), ""),
    ("Vorlage_Pruefen", Ty::Flag, ""),
];

fn checks() -> Vec<&'static str> {
    vec!["CHECK (Typ IS NULL OR Typ IN ('aktiv', 'passiv', 'ertrag', 'aufwand'))"]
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

/// Removes the stamp/audit triggers of `elager_konto` (uninstall; PostgreSQL:
/// they go with the functions of the sales tables).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => ["ai", "au", "ad"].iter().map(|s| format!("DROP TRIGGER IF EXISTS elager_{TABLE}_{s}")).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => ["bi", "bu", "ai", "au", "ad"].iter().map(|s| format!("DROP TRIGGER IF EXISTS elager_{TABLE}_{s}")).collect(),
    }
}

/// The accounts of the built-in charts that are missing, in chunks of
/// [`CHUNK`] rows; existing rows stay as they are.
fn seed(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let ty = if b == Backend::MySql { "CHAR" } else { "VARCHAR" };
    let q = |s: &str| s.replace('\'', "''");
    let opt = |o: &Option<String>| o.as_deref().map(|s| format!("'{}'", q(s))).unwrap_or_else(|| "NULL".into());
    let rows = crate::domain::ledger::builtin_chart();
    rows.chunks(CHUNK)
        .map(|chunk| {
            let sel = chunk
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let klasse = r.klasse.map(|k| k.to_string()).unwrap_or_else(|| "NULL".into());
                    let pr = i32::from(r.pruefen);
                    if i == 0 {
                        // the first row fixes the column types of the UNION
                        format!(
                            "SELECT CAST('{}' AS {ty}(20)) AS kr, CAST('{}' AS {ty}(10)) AS kt, CAST({} AS {ty}(250)) AS bz, CAST({} AS {ty}(10)) AS tp, \
                             {klasse} AS kl, CAST({} AS {ty}(150)) AS ez, CAST('{}' AS {ty}(20)) AS qu, {pr} AS pr{dual}",
                            q(&r.kontenrahmen),
                            q(&r.konto),
                            opt(&r.bezeichnung),
                            opt(&r.typ),
                            opt(&r.euer_zeile),
                            q(&r.quelle)
                        )
                    } else {
                        format!(
                            "SELECT '{}', '{}', {}, {}, {klasse}, {}, '{}', {pr}{dual}",
                            q(&r.kontenrahmen),
                            q(&r.konto),
                            opt(&r.bezeichnung),
                            opt(&r.typ),
                            opt(&r.euer_zeile),
                            q(&r.quelle)
                        )
                    }
                })
                .collect::<Vec<_>>()
                .join(" UNION ALL ");
            format!(
                "INSERT INTO {TABLE} (Kontenrahmen, Konto, Bezeichnung, Typ, Klasse, EUER_Zeile, Quelle, StB_Pruefen, \
                 Vorlage_Stand, Vorlage_Bezeichnung, Vorlage_Typ, Vorlage_EUER_Zeile, Vorlage_Pruefen) \
                 SELECT kr, kt, bz, tp, kl, ez, qu, pr, 1, bz, tp, ez, pr FROM ({sel}) seed \
                 WHERE NOT EXISTS (SELECT 1 FROM {TABLE} k WHERE k.Kontenrahmen = seed.kr AND k.Konto = seed.kt)"
            )
        })
        .collect()
}

/// The accounts of the mapping that the chart lacks (a number the user set).
fn from_mapping() -> String {
    format!(
        "INSERT INTO {TABLE} (Kontenrahmen, Konto, Bezeichnung, Quelle) \
         SELECT z.Kontenrahmen, z.Konto, MAX(z.Bezeichnung), 'zuordnung' FROM elager_konto_zuordnung z \
         WHERE z.Konto IS NOT NULL AND z.Konto <> '' \
         AND NOT EXISTS (SELECT 1 FROM {TABLE} k WHERE k.Kontenrahmen = z.Kontenrahmen AND k.Konto = z.Konto) \
         GROUP BY z.Kontenrahmen, z.Konto"
    )
}

/// All statements of v38 (each idempotent; needs the sales tables and the
/// journal, i.e. `ddl_sales::statements` and `ddl_journal::statements` first).
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![create_table(b, TABLE, KONTO, &checks()), index(b, true, "elager_konto_ux", TABLE, "Kontenrahmen, Konto")];
    if b == Backend::MySql {
        v.push(format!(
            "{CHECK}Eindeutiger Index elager_konto_ux fehlt nach dem Upgrade (CREATE INDEX fehlgeschlagen?), Version nicht erhöht\nSELECT 1 FROM {TABLE} FORCE INDEX (elager_konto_ux) WHERE 1 = 0"
        ));
    }
    // v48: the columns of the chart administration, before the seed writes them
    v.extend(super::ddl_konten::columns(b));
    v.extend(stamp_triggers(b));
    // the new booking case first: its account then comes into the chart too
    v.extend(add_cases(b, CASES_V38, NEW_CASES_V38, "Buchungsfall v38 (Privatentnahme) ergänzt"));
    v.extend(seed(b));
    v.push(from_mapping());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_seed_in_chunks() {
        let n = crate::domain::ledger::builtin_chart().len();
        assert!(n > 1500, "{n}");
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b);
            assert!(s[0].contains("CREATE TABLE IF NOT EXISTS elager_konto ("), "{b:?}");
            let seeds: Vec<&String> = s.iter().filter(|x| x.contains("seed.kt")).collect();
            assert_eq!(seeds.len(), n.div_ceil(CHUNK), "{b:?}");
            assert!(seeds.iter().all(|x| x.matches(" UNION ALL ").count() < CHUNK), "{b:?}");
            assert!(s.iter().any(|x| x.contains(CASES_V38)));
        }
    }

    #[test]
    fn builtin_charts_have_the_new_case() {
        let rows = crate::domain::sales_company::builtin_accounts();
        for (chart, konto) in [("SKR03", "1800"), ("SKR04", "2100")] {
            assert!(rows.iter().any(|r| r.kontenrahmen == chart && r.buchungsfall == "privatentnahme" && r.konto.as_deref() == Some(konto)), "{chart}");
        }
    }
}
