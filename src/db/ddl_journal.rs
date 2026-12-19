// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the booking journal (extension v32, phase J1 of
//! `docs/BUCHHALTUNG.md`, domain: `domain::journal`).
//!
//! * `elager_buchung` – the journal, one row per booking (debit account
//!   `Soll_Konto`, credit account `Haben_Konto`, amount always > 0), with its
//!   number `BU<Jahr>-<NNNNNN>` from `elager_nummernkreis` (kind `Buchung`),
//!   document date and period (`Periode` = `JJJJ-MM` of `Belegdatum`), time
//!   and user of the capture, chart and booking case as snapshot, document
//!   (`Belegart`, `Belegnr`, `Rechnung_ID`), personal account (`Adr_ID`), own
//!   and customer bank account and, for a reversal, the reversed booking
//!   (`Storno_Von_ID`, unique: a booking is reversed at most once).
//! * `elager_periode` – periods locked for good (`Festgeschrieben_Am`,
//!   `Festgeschrieben_Von`); only inserted, never changed or deleted. Locking
//!   periods from the GUI comes with J3; the trigger already refuses bookings
//!   dated in a locked period.
//!
//! Lock triggers (GoBD, against direct SQL as well):
//! * `elager_buchung`: no UPDATE once the row is stamped (SQLite stamps a new
//!   row by an UPDATE of IDGUID/AendDatum/IDGUIDT right after the INSERT; only
//!   that one is let through), no DELETE; an INSERT is refused when the amount
//!   is not above 0, the period does not match the document date, the period
//!   is locked, a reversal does not mirror its booking (same amount, accounts
//!   swapped), or a unique key is already taken – ID, number or the reversed
//!   booking `Storno_Von_ID` (closes SQLite's `INSERT OR REPLACE`, which
//!   deletes the conflicting row of any unique index without a DELETE
//!   trigger; MySQL's `REPLACE` fires the DELETE trigger, PostgreSQL's
//!   `ON CONFLICT DO UPDATE` the INSERT and UPDATE triggers). Every unique
//!   key of both tables is covered by an INSERT rule.
//! * PostgreSQL: `TRUNCATE` of either table is refused by a statement
//!   trigger (MySQL/MariaDB have no TRUNCATE trigger; SQLite has no TRUNCATE).
//! * `elager_periode`: likewise frozen; an INSERT needs a valid `JJJJ-MM`
//!   and may not take an existing ID or period.
//!
//! Both tables follow EleLa's conventions (ID, IDGUID, IDGUIDT, AendDatum) and
//! get the stamp/audit triggers of the sales tables. On `db uninstall` (also
//! `--purge`) the stamp/audit triggers go; tables and lock triggers stay.
//!
//! v32 also adds the booking cases the journal needs but the account mapping
//! of v24 lacked (`umsatzsteuer_19`, `umsatzsteuer_7`) to the built-in charts
//! already seeded, once (marker [`CASES_V32`]).
//!
//! v35 (phase J2, `db::ddl_incoming`) adds `elager_buchung.Eingangsbeleg_ID`:
//! the incoming document a booking belongs to (release, payment, reversal),
//! the open payables are its balance. The column is added before the lock
//! triggers are created again, so they protect it like every other column.

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers, CHECK, TRY};
use super::ddl_sales::{create_table, index, lock_triggers, protected_changed, Col, Rule, Ty, ACCOUNTS_SEEDED, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

/// The journal tables (stamp/audit triggers, removed again by uninstall).
pub const JOURNAL_TABLES: &[&str] = &["elager_buchung", "elager_periode", RETURNS];

/// (v43) Reversals of goods receipts (`domain::we_re::reverse_receipt`):
/// append-only, one row per reversal of (part of) a receipt movement.
pub const RETURNS: &str = "elager_we_ruecknahme";

/// Marker in `elager_meta`: the booking cases new in v32 were added to the
/// built-in charts already seeded.
pub const CASES_V32: &str = "konto_cases_v32";

/// Booking cases added to the built-in charts by v32.
pub const NEW_CASES_V32: &[&str] = &["umsatzsteuer_19", "umsatzsteuer_7"];

/// Values of `elager_buchung.Belegart`.
pub const DOC_KINDS: &[&str] = &["Rechnung", "Gutschrift", "Storno", "Zahlung", "Zahlungsstorno", "Eigenbeleg"];

pub(super) const BUCHUNG: &[Col] = &[
    // BU2026-000001: gap-free, unique
    ("Buchungsnr", Ty::Str(20), "NOT NULL"),
    ("Belegdatum", Ty::Date, "NOT NULL"),
    ("Erfasst_Am", Ty::Ts, "NOT NULL"),
    ("Erfasst_Von", Ty::Str(100), ""),
    // account numbers as snapshot of the mapping at booking time
    ("Soll_Konto", Ty::Str(10), "NOT NULL"),
    ("Haben_Konto", Ty::Str(10), "NOT NULL"),
    ("Kontenrahmen", Ty::Str(20), "NOT NULL"),
    // always > 0: the direction is Soll/Haben
    ("Betrag", Ty::Money, "NOT NULL"),
    ("Waehrung", Ty::Str(3), "NOT NULL DEFAULT 'EUR'"),
    // key of the account mapping (erloese_kleinunternehmer, bank …)
    ("Buchungsfall", Ty::Str(40), "NOT NULL"),
    ("Belegart", Ty::Str(20), "NOT NULL"),
    ("Belegnr", Ty::Str(40), ""),
    // open items: the invoice (also for its payments and its cancellation)
    ("Rechnung_ID", Ty::Int, ""),
    // (v35) open payables: the incoming document (its release, payments, reversals)
    ("Eingangsbeleg_ID", Ty::Int, ""),
    // personal account (debtor), else NULL
    ("Adr_ID", Ty::Int, ""),
    // payments: own account (elager_bankkonto, NULL for cash) and the customer's
    ("Bankkonto_ID", Ty::Int, ""),
    ("Gegen_Bankkonto_ID", Ty::Int, ""),
    // reversal: the reversed booking
    ("Storno_Von_ID", Ty::Int, ""),
    // booking text, at most 60 characters (DATEV)
    ("Text", Ty::Str(60), ""),
    // JJJJ-MM of Belegdatum
    ("Periode", Ty::Str(7), "NOT NULL"),
    // (v38) project of a manual booking (projekt.ID, no foreign key)
    ("Projekt_ID", Ty::Int, ""),
    // (v43) goods received not invoiced: the stock movement (bauteilbewegung.ID,
    // no foreign key) of a WE/RE booking (receipt, clearing, their reversals)
    ("Bewegung_ID", Ty::Int, ""),
];

const RUECKNAHME: &[Col] = &[
    // the receipt movement (bauteilbewegung.ID) and the withdrawal that reverses it
    ("Bewegung_ID", Ty::Int, "NOT NULL"),
    ("Rueck_Bewegung_ID", Ty::Int, "NOT NULL"),
    ("Bestellen_ID", Ty::Int, ""),
    ("Stueck", Ty::Qty, "NOT NULL"),
    ("Grund", Ty::Str(200), ""),
    ("Erfasst_Am", Ty::Ts, "NOT NULL"),
    ("Erfasst_Von", Ty::Str(100), ""),
];

const PERIODE: &[Col] = &[("Periode", Ty::Str(7), "NOT NULL"), ("Festgeschrieben_Am", Ty::Ts, "NOT NULL"), ("Festgeschrieben_Von", Ty::Str(100), "")];

const MSG_BU: &str = "Buchungen sind unveränderbar (GoBD): Korrektur nur per Gegenbuchung (Storno)";
const MSG_BU_NR: &str = "Buchungsnummer oder ID ist schon vergeben, oder die Buchung ist schon storniert";
const MSG_BETRAG: &str = "Der Betrag einer Buchung muss größer als 0 sein";
const MSG_PERIODE: &str = "Die Periode der Buchung muss zum Belegdatum passen (JJJJ-MM)";
const MSG_FEST: &str = "Die Periode ist festgeschrieben: keine Buchung mit Datum in dieser oder einer früheren Periode mehr möglich";
const MSG_STORNO: &str = "Eine Gegenbuchung muss die Buchung spiegeln (gleicher Betrag, Soll und Haben getauscht)";
const MSG_RN: &str = "Rücknahmen von Wareneingängen sind unveränderbar (nur neue Rücknahme, Stück > 0)";
const MSG_WE: &str = "Wareneingang ist schon gebucht: je Lagerbewegung genau eine WE/RE-Buchung";
const MSG_PE: &str = "Festgeschriebene Perioden sind endgültig: weder änderbar noch löschbar";
const MSG_PE_NEU: &str = "Periode ist schon festgeschrieben oder ungültig (JJJJ-MM)";
// MySQL/MariaDB: SIGNAL texts at most 128 characters
const MSG_PE_ORDER: &str = "Festschreiben nur lückenlos vorwärts: nur der Folgemonat der letzten Festschreibung und nur abgelaufene Monate";

fn checks(b: Backend) -> Vec<String> {
    let kinds = DOC_KINDS.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(", ");
    let mut v = vec![format!("CHECK (Belegart IN ({kinds}))"), "CHECK (Betrag > 0)".to_string(), "CHECK (Soll_Konto <> Haben_Konto)".to_string()];
    if b == Backend::Sqlite {
        // SQLite keeps any text in a DATE column
        v.push("CHECK (Belegdatum = date(Belegdatum))".into());
    }
    v
}

/// `JJJJ-MM` of the date expression `d` in the dialect.
fn period_of(b: Backend, d: &str) -> String {
    match b {
        Backend::Sqlite => format!("strftime('%Y-%m', {d})"),
        Backend::Postgres => format!("to_char({d}, 'YYYY-MM')"),
        Backend::MySql => format!("DATE_FORMAT({d}, '%Y-%m')"),
    }
}

/// Condition "the row is stamped": from then on nothing changes. SQLite stamps
/// a new row with an UPDATE right after the INSERT (while IDGUID is NULL).
fn frozen(b: Backend, cols: &[Col]) -> String {
    format!("(OLD.IDGUID IS NOT NULL AND OLD.AendDatum IS NOT NULL AND OLD.IDGUIDT IS NOT NULL) OR {}", protected_changed(b, cols, &[]))
}

fn buchung_rules(b: Backend) -> Vec<Rule> {
    vec![
        Rule::new("UPDATE", frozen(b, BUCHUNG), MSG_BU),
        Rule::new("DELETE", "1 = 1", MSG_BU),
        Rule::new("INSERT", "EXISTS (SELECT 1 FROM elager_buchung o WHERE o.ID = NEW.ID OR o.Buchungsnr = NEW.Buchungsnr \
             OR (NEW.Storno_Von_ID IS NOT NULL AND o.Storno_Von_ID = NEW.Storno_Von_ID))", MSG_BU_NR),
        Rule::new("INSERT", "NEW.Betrag IS NULL OR NEW.Betrag <= 0", MSG_BETRAG),
        Rule::new("INSERT", format!("NEW.Periode IS NULL OR NEW.Belegdatum IS NULL OR NEW.Periode <> {}", period_of(b, "NEW.Belegdatum")), MSG_PERIODE),
        // (v38) also every period before a locked one: periods are locked gap-free forwards
        Rule::new("INSERT", "EXISTS (SELECT 1 FROM elager_periode p WHERE p.Periode >= NEW.Periode)", MSG_FEST),
        Rule::new(
            "INSERT",
            "NEW.Storno_Von_ID IS NOT NULL AND NOT EXISTS (SELECT 1 FROM elager_buchung o WHERE o.ID = NEW.Storno_Von_ID \
             AND o.Betrag = NEW.Betrag AND o.Soll_Konto = NEW.Haben_Konto AND o.Haben_Konto = NEW.Soll_Konto)",
            MSG_STORNO,
        ),
        // (v43) one receipt booking per stock movement: case we_re_verrechnung,
        // naming a movement, without an incoming document and no reversal
        Rule::new(
            "INSERT",
            "NEW.Bewegung_ID IS NOT NULL AND NEW.Buchungsfall = 'we_re_verrechnung' AND NEW.Eingangsbeleg_ID IS NULL AND NEW.Storno_Von_ID IS NULL \
             AND EXISTS (SELECT 1 FROM elager_buchung o WHERE o.Bewegung_ID = NEW.Bewegung_ID AND o.Buchungsfall = 'we_re_verrechnung' \
             AND o.Eingangsbeleg_ID IS NULL AND o.Storno_Von_ID IS NULL)",
            MSG_WE,
        ),
    ]
}

fn returns_rules(b: Backend) -> Vec<Rule> {
    vec![
        Rule::new("INSERT", "NEW.Stueck IS NULL OR NEW.Stueck <= 0", MSG_RN),
        // the stamp trigger (AendDatum, IDGUID) may write, nothing else
        Rule::new("UPDATE", frozen(b, RUECKNAHME), MSG_RN),
        Rule::new("DELETE", "1 = 1", MSG_RN),
    ]
}

fn periode_rules(b: Backend) -> Vec<Rule> {
    let bad = match b {
        Backend::Sqlite => "NEW.Periode NOT GLOB '[0-9][0-9][0-9][0-9]-[01][0-9]' OR substr(NEW.Periode, 6, 2) NOT BETWEEN '01' AND '12'",
        Backend::Postgres => "NEW.Periode !~ '^[0-9]{4}-(0[1-9]|1[0-2])$'",
        Backend::MySql => "NEW.Periode NOT REGEXP '^[0-9]{4}-(0[1-9]|1[0-2])$'",
    };
    let invalid = format!("NEW.Periode IS NULL OR {bad} OR EXISTS (SELECT 1 FROM elager_periode o WHERE o.ID = NEW.ID OR o.Periode = NEW.Periode)");
    // (v38) gap-free and forwards only, never the running month: the month
    // after the last locked one; the first lock may not leave a month with
    // bookings before it open. Only for a valid new period (one message each).
    let (next, now) = match b {
        Backend::Sqlite => (
            "strftime('%Y-%m', (SELECT MAX(o.Periode) FROM elager_periode o) || '-01', '+1 month')".to_string(),
            "strftime('%Y-%m', 'now', 'localtime')".to_string(),
        ),
        Backend::Postgres => (
            "to_char(to_date((SELECT MAX(o.Periode) FROM elager_periode o) || '-01', 'YYYY-MM-DD') + interval '1 month', 'YYYY-MM')".to_string(),
            "to_char(CURRENT_DATE, 'YYYY-MM')".to_string(),
        ),
        Backend::MySql => (
            "DATE_FORMAT(DATE_ADD(STR_TO_DATE(CONCAT((SELECT MAX(o.Periode) FROM elager_periode o), '-01'), '%Y-%m-%d'), INTERVAL 1 MONTH), '%Y-%m')".to_string(),
            "DATE_FORMAT(CURDATE(), '%Y-%m')".to_string(),
        ),
    };
    let order = format!(
        "NOT ({invalid}) AND (NEW.Periode >= {now} \
         OR (EXISTS (SELECT 1 FROM elager_periode o) AND NEW.Periode <> {next}) \
         OR (NOT EXISTS (SELECT 1 FROM elager_periode o) AND EXISTS (SELECT 1 FROM elager_buchung x WHERE x.Periode < NEW.Periode)))"
    );
    vec![
        Rule::new("UPDATE", frozen(b, PERIODE), MSG_PE),
        Rule::new("DELETE", "1 = 1", MSG_PE),
        Rule::new("INSERT", invalid, MSG_PE_NEU),
        Rule::new("INSERT", order, MSG_PE_ORDER),
    ]
}

/// PostgreSQL: `TRUNCATE` bypasses the row triggers; a statement trigger
/// refuses it on both tables.
fn pg_truncate_guard() -> Vec<String> {
    let mut v = vec![format!(
        "CREATE OR REPLACE FUNCTION elager_journal_no_truncate() RETURNS trigger LANGUAGE plpgsql AS $f$\n\
         BEGIN\n  RAISE EXCEPTION '{MSG_BU}' USING ERRCODE = 'check_violation';\nEND\n$f$"
    )];
    for t in JOURNAL_TABLES {
        v.push(format!("DROP TRIGGER IF EXISTS elager_{t}_no_truncate ON {t}"));
        v.push(format!("CREATE TRIGGER elager_{t}_no_truncate BEFORE TRUNCATE ON {t} FOR EACH STATEMENT EXECUTE FUNCTION elager_journal_no_truncate()"));
    }
    v
}

/// Stamp/audit triggers of the journal tables (dropped first: idempotent). The
/// PostgreSQL functions are the ones of the sales tables.
fn stamp_triggers(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for t in JOURNAL_TABLES {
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

/// Removes the stamp/audit triggers of the journal tables (uninstall). On
/// PostgreSQL they go with the functions of the sales tables (CASCADE).
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    match b {
        Backend::Sqlite => JOURNAL_TABLES.iter().flat_map(|t| ["ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect(),
        Backend::Postgres => Vec::new(),
        Backend::MySql => JOURNAL_TABLES
            .iter()
            .flat_map(|t| ["bi", "bu", "ai", "au", "ad"].map(|s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}")))
            .collect(),
    }
}

/// The booking cases of [`NEW_CASES_V32`] for every built-in chart that was
/// seeded before (it has rows) and lacks them; once (marker [`CASES_V32`]), so
/// a user's deletion stays. A chart seeded fresh by this upgrade already has
/// them from its CSV.
fn new_cases(b: Backend) -> Vec<String> {
    add_cases(b, CASES_V32, NEW_CASES_V32, "Buchungsfälle v32 ergänzt")
}

/// The booking cases `cases` for every built-in chart that was seeded before
/// (it has rows) and lacks them; once (marker `marker` in `elager_meta`, text
/// `txt`), so a user's deletion or change stays. A chart seeded fresh by the
/// same upgrade already has them from its CSV.
pub(super) fn add_cases(b: Backend, marker_name: &str, cases: &[&str], txt: &str) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let q = |s: &str| s.replace('\'', "''");
    let ty = if b == Backend::MySql { "CHAR" } else { "VARCHAR" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{marker_name}')");
    let rows: Vec<_> = crate::domain::sales_company::builtin_accounts().into_iter().filter(|r| cases.contains(&r.buchungsfall.as_str())).collect();
    let mut v = Vec::new();
    if !rows.is_empty() {
        let sel = rows
            .iter()
            .map(|r| {
                let opt = |o: &Option<String>| o.as_deref().map(|s| format!("'{}'", q(s))).unwrap_or_else(|| "NULL".into());
                format!(
                    "SELECT '{}' AS kr, '{}' AS bf, CAST({} AS {ty}(10)) AS kt, CAST({} AS {ty}(150)) AS bz{dual}",
                    q(&r.kontenrahmen),
                    q(&r.buchungsfall),
                    opt(&r.konto),
                    opt(&r.bezeichnung)
                )
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let marker = seeded_marker(b);
        v.push(format!(
            "INSERT INTO elager_konto_zuordnung (Kontenrahmen, Buchungsfall, Konto, Bezeichnung) \
             SELECT kr, bf, kt, bz FROM ({sel}) seed WHERE {todo} \
             AND EXISTS (SELECT 1 FROM elager_meta WHERE name = {marker}) \
             AND EXISTS (SELECT 1 FROM elager_konto_zuordnung c WHERE c.Kontenrahmen = seed.kr) \
             AND NOT EXISTS (SELECT 1 FROM elager_konto_zuordnung z WHERE z.Kontenrahmen = seed.kr AND z.Buchungsfall = seed.bf)"
        ));
    }
    v.push(format!("INSERT INTO elager_meta (name, val, txt) SELECT '{marker_name}', 1, '{}'{dual} WHERE {todo}", q(txt)));
    v
}

/// v35: `elager_buchung.Eingangsbeleg_ID` on a journal created by v32..v34
/// (before the lock triggers, which name it, are created again).
fn columns_v35(b: Backend) -> Vec<String> {
    let mut v = vec![match b {
        Backend::Postgres => "ALTER TABLE elager_buchung ADD COLUMN IF NOT EXISTS Eingangsbeleg_ID INTEGER".to_string(),
        _ => format!("{TRY}ALTER TABLE elager_buchung ADD COLUMN Eingangsbeleg_ID INTEGER"),
    }];
    if b != Backend::Postgres {
        v.push(format!(
            "{CHECK}Spalte Eingangsbeleg_ID von elager_buchung fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT Eingangsbeleg_ID FROM elager_buchung WHERE 1 = 0"
        ));
    }
    v
}

/// v38: `elager_buchung.Projekt_ID` (project of a manual booking) on a
/// journal created before, ahead of the lock triggers that name it.
fn columns_v38(b: Backend) -> Vec<String> {
    let mut v = vec![match b {
        Backend::Postgres => "ALTER TABLE elager_buchung ADD COLUMN IF NOT EXISTS Projekt_ID INTEGER".to_string(),
        _ => format!("{TRY}ALTER TABLE elager_buchung ADD COLUMN Projekt_ID INTEGER"),
    }];
    if b != Backend::Postgres {
        v.push(format!(
            "{CHECK}Spalte Projekt_ID von elager_buchung fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT Projekt_ID FROM elager_buchung WHERE 1 = 0"
        ));
    }
    v
}

/// v43: `elager_buchung.Bewegung_ID` (the stock movement of a WE/RE booking)
/// on a journal created before, ahead of the lock triggers that name it.
fn columns_v43(b: Backend) -> Vec<String> {
    let mut v = vec![match b {
        Backend::Postgres => "ALTER TABLE elager_buchung ADD COLUMN IF NOT EXISTS Bewegung_ID INTEGER".to_string(),
        _ => format!("{TRY}ALTER TABLE elager_buchung ADD COLUMN Bewegung_ID INTEGER"),
    }];
    if b != Backend::Postgres {
        v.push(format!(
            "{CHECK}Spalte Bewegung_ID von elager_buchung fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT Bewegung_ID FROM elager_buchung WHERE 1 = 0"
        ));
    }
    v
}

/// Marker of the booking case added in v43 and the case.
pub const CASES_V43: &str = "konto_cases_v43";
pub const NEW_CASES_V43: &[&str] = &["we_re_verrechnung"];

/// v43: the booking case `we_re_verrechnung` for charts seeded before (once;
/// after the chart tables, see `ddl::upgrade_statements`).
pub fn cases_v43(b: Backend) -> Vec<String> {
    add_cases(b, CASES_V43, NEW_CASES_V43, "Buchungsfall v43 (WE/RE-Verrechnung) ergänzt")
}

/// `elager_meta.name` of the seed marker of the chart `seed.kr` (`konto_seeded:SKR03`).
fn seeded_marker(b: Backend) -> String {
    match b {
        Backend::MySql => format!("CONCAT('{ACCOUNTS_SEEDED}:', seed.kr)"),
        _ => format!("'{ACCOUNTS_SEEDED}:' || seed.kr"),
    }
}

/// All statements of v32 (each idempotent; needs the sales tables and their
/// PostgreSQL functions, i.e. `ddl_sales::statements` first).
pub fn statements(b: Backend) -> Vec<String> {
    let mut v = vec![
        create_table(b, "elager_buchung", BUCHUNG, &checks(b).iter().map(String::as_str).collect::<Vec<_>>()),
        index(b, true, "elager_buchung_nr_ux", "elager_buchung", "Buchungsnr"),
        index(b, true, "elager_buchung_storno_ux", "elager_buchung", "Storno_Von_ID"),
        index(b, false, "elager_buchung_re_ix", "elager_buchung", "Rechnung_ID"),
        index(b, false, "elager_buchung_periode_ix", "elager_buchung", "Periode"),
        index(b, false, "elager_buchung_adr_ix", "elager_buchung", "Adr_ID"),
        create_table(b, "elager_periode", PERIODE, &[]),
        index(b, true, "elager_periode_ux", "elager_periode", "Periode"),
    ];
    v.extend(columns_v35(b));
    v.extend(columns_v38(b));
    v.extend(columns_v43(b));
    v.push(index(b, false, "elager_buchung_eb_ix", "elager_buchung", "Eingangsbeleg_ID"));
    v.push(index(b, false, "elager_buchung_bew_ix", "elager_buchung", "Bewegung_ID"));
    v.push(create_table(b, RETURNS, RUECKNAHME, &[]));
    v.push(index(b, false, "elager_we_ruecknahme_bew_ix", RETURNS, "Bewegung_ID"));
    v.extend(stamp_triggers(b));
    v.extend(lock_triggers(b, "elager_buchung", &buchung_rules(b)));
    v.extend(lock_triggers(b, "elager_periode", &periode_rules(b)));
    v.extend(lock_triggers(b, RETURNS, &returns_rules(b)));
    if b == Backend::Postgres {
        v.extend(pg_truncate_guard());
    }
    v.extend(new_cases(b));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_name_all_tables() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for t in JOURNAL_TABLES {
                assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {t} (")), "{t} on {b:?}");
            }
            assert!(s.contains("elager_buchung_lock_bu"), "lock trigger on {b:?}");
            assert!(s.contains("elager_buchung_lock_bd"), "delete trigger on {b:?}");
            assert!(s.contains(CASES_V32));
            assert_eq!(s.contains("BEFORE TRUNCATE ON elager_buchung"), b == Backend::Postgres, "{b:?}");
        }
    }

    #[test]
    fn builtin_charts_have_the_new_cases() {
        let rows = crate::domain::sales_company::builtin_accounts();
        for chart in ["SKR03", "SKR04"] {
            for case in NEW_CASES_V32 {
                assert!(rows.iter().any(|r| r.kontenrahmen == chart && r.buchungsfall == *case && r.konto.is_some()), "{chart} {case}");
            }
        }
    }
}
