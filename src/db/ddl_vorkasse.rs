// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the prepayments to suppliers (Vorkasse, extension v49, domain:
//! `domain::prepayment`, concept: `docs/BUCHHALTUNG.md`, "Vorkasse").
//!
//! * `elager_vorkasse` – one row per prepayment: the supplier (`Adr_ID`),
//!   what it was paid for (the supplier's order number `Lieferant_Auftrag`,
//!   the purchase order `Bestellung_ID`, EleLa's order line `Bestellen_ID`,
//!   an incoming document `Eingangsbeleg_ID`), day, amount and payment
//!   account, and the journal rows: the prepayment itself (`Buchung_ID`,
//!   "Geleistete Anzahlungen an Bank/Kasse/PayPal/Privateinlagen", unique),
//!   its fee (`Gebuehr_ID`) and the reversal (`Storno_ID`); `Anlage`: paid
//!   for a fixed asset (no expense in the EÜR, the depreciation is).
//!   `Eingangsbeleg_ID` is the assignment to a document not released yet;
//!   it is cleared when a release uses the prepayment or passes it over.
//! * `elager_vorkasse_verrechnung` – one row per use of a prepayment by a
//!   released document: the reclassification ("Verbindlichkeiten an
//!   Geleistete Anzahlungen", `Buchung_ID`, unique), its amount (a part of
//!   the prepayment: a document takes at most its gross, the rest stays
//!   open for later documents) and its reversal (`Storno_ID`: the document
//!   cancelled, the clearing taken back or the prepayment cancelled).
//!   Whether a prepayment is open, partly or fully cleared or cancelled
//!   follows from these rows and is never stored.
//! * Lock triggers: amount, day, account, supplier, asset flag and the
//!   prepayment booking are fixed from the insert on; only the assignment
//!   (document, order references) and the reversal change, and a cancelled
//!   row not at all. A clearing row changes only its reversal, once. Rows
//!   are never deleted (TRUNCATE refused on PostgreSQL). A new row needs its
//!   booking in the journal, a clearing row a prepayment not cancelled.
//! * Booking case `anzahlung` for charts seeded before (marker
//!   `konto_cases_v49`): SKR03 1510, SKR04 1180 "Geleistete Anzahlungen auf
//!   Vorräte" (Steuerberater prüft). The SKR03 row 1510 of an older seed
//!   (scka: "Forderungen gegen Personal") gets the DATEV designation once
//!   (marker `konto_names_v49`), only while it still has the old built-in
//!   name.
//!
//! v48 is the account chart management (separate PR); this block only needs
//! the journal and the full charts (v38) and runs after them. EleLa's
//! conventions (ID, IDGUID, IDGUIDT, AendDatum) and the stamp/audit
//! triggers of the sales tables; `db uninstall` removes the stamp triggers
//! and keeps the table (user data, also with `--purge`).

use super::ddl::{mysql_stamp_triggers, sqlite_stamp_triggers};
use super::ddl_journal::add_cases;
use super::ddl_sales::{create_table, index, lock_triggers, protected_changed, Col, Rule, Ty, PG_AUDIT_FN, PG_STAMP_FN};
use super::Backend;

pub const TABLE: &str = "elager_vorkasse";
/// The uses of the prepayments by released documents.
pub const CLEARING: &str = "elager_vorkasse_verrechnung";
pub const TABLES: &[&str] = &[TABLE, CLEARING];

/// Marker in `elager_meta`: the booking case of v49 was added.
pub const CASES_V49: &str = "konto_cases_v49";
/// Booking cases added to the built-in charts by v49.
pub const NEW_CASES_V49: &[&str] = &["anzahlung"];
/// Marker in `elager_meta`: the designation of SKR03 1510 was checked.
pub const NAMES_V49: &str = "konto_names_v49";

/// SKR03 accounts whose built-in designation changed in v49: (account, old, new).
pub const RENAMED_V49: &[(&str, &str, &str)] = &[("1510", "Forderungen gegen Personal", "Geleistete Anzahlungen auf Vorräte (Steuerberater prüft)")];

/// Values of `Konto`: the payment account of the prepayment.
pub const ACCOUNTS: &[&str] = &["bank", "kasse", "paypal", "privat"];

pub(super) const VORKASSE: &[Col] = &[
    // the supplier (adr.ID, no foreign key)
    ("Adr_ID", Ty::Int, "NOT NULL"),
    // the supplier's order number (bestellen.Auftrag, e-invoice BuyerOrderReference)
    ("Lieferant_Auftrag", Ty::Str(60), ""),
    // the purchase order (elager_bestellung.ID)
    ("Bestellung_ID", Ty::Int, ""),
    // EleLa's order line (bestellen.ID)
    ("Bestellen_ID", Ty::Int, ""),
    // the incoming document it is (or will be) cleared with
    ("Eingangsbeleg_ID", Ty::Int, ""),
    ("Am", Ty::Date, "NOT NULL"),
    ("Betrag", Ty::Money, "NOT NULL"),
    // bank | kasse | paypal | privat
    ("Konto", Ty::Str(12), "NOT NULL"),
    ("Bankkonto_ID", Ty::Int, ""),
    // the chart of the prepayment booking (a reclassification stays in it)
    ("Kontenrahmen", Ty::Str(20), "NOT NULL"),
    // paid for a fixed asset (1; NULL/0: goods, services)
    ("Anlage", Ty::Flag, ""),
    // journal rows (elager_buchung.ID): the prepayment, its fee, the
    // reversal of the prepayment
    ("Buchung_ID", Ty::Int, "NOT NULL"),
    ("Gebuehr_ID", Ty::Int, ""),
    ("Storno_ID", Ty::Int, ""),
    ("Text", Ty::Str(60), ""),
    ("Erfasst_Am", Ty::Ts, ""),
    ("Erfasst_Von", Ty::Str(50), ""),
];

pub(super) const VERRECHNUNG: &[Col] = &[
    // the prepayment (elager_vorkasse.ID)
    ("Vorkasse_ID", Ty::Int, "NOT NULL"),
    // the released document that used it (elager_eingangsbeleg.ID)
    ("Eingangsbeleg_ID", Ty::Int, "NOT NULL"),
    // the reclassification (elager_buchung.ID)
    ("Buchung_ID", Ty::Int, "NOT NULL"),
    ("Betrag", Ty::Money, "NOT NULL"),
    // its reversal (elager_buchung.ID)
    ("Storno_ID", Ty::Int, ""),
    ("Erfasst_Am", Ty::Ts, ""),
    ("Erfasst_Von", Ty::Str(50), ""),
];

/// Columns that may change while the prepayment is not cancelled.
const FREE: &[&str] = &["Lieferant_Auftrag", "Bestellung_ID", "Bestellen_ID", "Eingangsbeleg_ID", "Storno_ID"];

const MSG_NEW: &str = "Eine neue Vorkasse braucht ihre Buchung im Journal und ist nicht storniert";
const MSG_CL_NEW: &str = "Eine Verrechnung braucht ihre Buchung im Journal und eine nicht stornierte Vorkasse";
const MSG_CL_FIXED: &str = "Verrechnung der Vorkasse ist gebucht (GoBD): nur ihr Storno wird einmal eingetragen";
const MSG_FIXED: &str = "Vorkasse ist gebucht (GoBD): Betrag, Tag, Konto, Lieferant und Buchung sind fest, eine stornierte Vorkasse ganz";
const MSG_DEL: &str = "Vorkassen werden nicht gelöscht (GoBD): stornieren";

fn checks(b: Backend) -> Vec<String> {
    let list = ACCOUNTS.iter().map(|a| format!("'{a}'")).collect::<Vec<_>>().join(", ");
    let mut v = vec!["CHECK (Betrag > 0)".to_string(), format!("CHECK (Konto IN ({list}))")];
    if b == Backend::Sqlite {
        v.push("CHECK (Am = date(Am))".into());
    }
    v
}

fn rules(b: Backend) -> Vec<Rule> {
    vec![
        Rule::new(
            "INSERT",
            format!(
                "NEW.Storno_ID IS NOT NULL OR EXISTS (SELECT 1 FROM {TABLE} o WHERE o.ID = NEW.ID OR o.Buchung_ID = NEW.Buchung_ID) \
                 OR NOT EXISTS (SELECT 1 FROM elager_buchung x WHERE x.ID = NEW.Buchung_ID)"
            ),
            MSG_NEW,
        ),
        Rule::new("UPDATE", protected_changed(b, VORKASSE, FREE), MSG_FIXED),
        Rule::new("UPDATE", format!("OLD.Storno_ID IS NOT NULL AND {}", protected_changed(b, VORKASSE, &[])), MSG_FIXED),
        Rule::new("DELETE", "1 = 1", MSG_DEL),
    ]
}

fn clearing_rules(b: Backend) -> Vec<Rule> {
    vec![
        Rule::new(
            "INSERT",
            format!(
                "NEW.Storno_ID IS NOT NULL OR EXISTS (SELECT 1 FROM {CLEARING} o WHERE o.ID = NEW.ID OR o.Buchung_ID = NEW.Buchung_ID) \
                 OR NOT EXISTS (SELECT 1 FROM elager_buchung x WHERE x.ID = NEW.Buchung_ID) \
                 OR NOT EXISTS (SELECT 1 FROM {TABLE} v WHERE v.ID = NEW.Vorkasse_ID AND v.Storno_ID IS NULL)"
            ),
            MSG_CL_NEW,
        ),
        Rule::new("UPDATE", protected_changed(b, VERRECHNUNG, &["Storno_ID"]), MSG_CL_FIXED),
        Rule::new("UPDATE", format!("OLD.Storno_ID IS NOT NULL AND {}", protected_changed(b, VERRECHNUNG, &[])), MSG_CL_FIXED),
        Rule::new("DELETE", "1 = 1", MSG_DEL),
    ]
}

fn stamp_triggers(b: Backend) -> Vec<String> {
    TABLES.iter().flat_map(|t| stamp_triggers_of(b, t)).collect()
}

fn stamp_triggers_of(b: Backend, t: &str) -> Vec<String> {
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

/// PostgreSQL: `TRUNCATE` bypasses the row triggers.
fn pg_truncate_guard() -> Vec<String> {
    vec![
        format!(
            "CREATE OR REPLACE FUNCTION elager_vorkasse_no_truncate() RETURNS trigger LANGUAGE plpgsql AS $f$\n\
             BEGIN\n  RAISE EXCEPTION '{MSG_DEL}' USING ERRCODE = 'check_violation';\nEND\n$f$"
        ),
    ]
    .into_iter()
    .chain(TABLES.iter().flat_map(|t| {
        [
            format!("DROP TRIGGER IF EXISTS elager_{t}_no_truncate ON {t}"),
            format!("CREATE TRIGGER elager_{t}_no_truncate BEFORE TRUNCATE ON {t} FOR EACH STATEMENT EXECUTE FUNCTION elager_vorkasse_no_truncate()"),
        ]
    }))
    .collect()
}

/// Removes the stamp/audit triggers of v49 (uninstall; PostgreSQL: they go
/// with the functions of the sales tables). The table and its lock triggers stay.
pub fn uninstall_statements(b: Backend) -> Vec<String> {
    let s: &[&str] = match b {
        Backend::Sqlite => &["ai", "au", "ad"],
        Backend::Postgres => &[],
        Backend::MySql => &["bi", "bu", "ai", "au", "ad"],
    };
    TABLES.iter().flat_map(|t| s.iter().map(move |s| format!("DROP TRIGGER IF EXISTS elager_{t}_{s}"))).collect()
}

/// Renames the SKR03 rows of [`RENAMED_V49`] once, only where the old
/// built-in designation is unchanged (the user's own name stays).
fn renames(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{NAMES_V49}')");
    let mut v: Vec<String> = RENAMED_V49
        .iter()
        .map(|(k, old, new)| {
            format!(
                "UPDATE elager_konto SET Bezeichnung = '{new}', Quelle = 'elager' WHERE Kontenrahmen = 'SKR03' AND Konto = '{k}' \
                 AND Bezeichnung = '{old}' AND (Quelle IS NULL OR Quelle IN ('scka', 'gnucash')) AND {todo}"
            )
        })
        .collect();
    v.push(format!("INSERT INTO elager_meta (name, val, txt) SELECT '{NAMES_V49}', 1, 'Bezeichnung SKR03 1510 v49 angepasst'{dual} WHERE {todo}"));
    v
}

/// All statements of v49 (each idempotent; needs the sales tables, their
/// PostgreSQL functions, the journal and the full charts, i.e. run after
/// `ddl_ledger::statements`). No reference to EleLa's tables.
pub fn statements(b: Backend) -> Vec<String> {
    let c = checks(b);
    let mut v = vec![
        create_table(b, TABLE, VORKASSE, &c.iter().map(String::as_str).collect::<Vec<_>>()),
        index(b, true, "elager_vorkasse_buchung_ux", TABLE, "Buchung_ID"),
        index(b, false, "elager_vorkasse_adr_ix", TABLE, "Adr_ID"),
        index(b, false, "elager_vorkasse_beleg_ix", TABLE, "Eingangsbeleg_ID"),
        create_table(b, CLEARING, VERRECHNUNG, &["CHECK (Betrag > 0)"]),
        index(b, true, "elager_vorkasse_vr_buchung_ux", CLEARING, "Buchung_ID"),
        index(b, false, "elager_vorkasse_vr_vorkasse_ix", CLEARING, "Vorkasse_ID"),
        index(b, false, "elager_vorkasse_vr_beleg_ix", CLEARING, "Eingangsbeleg_ID"),
    ];
    if b == Backend::MySql {
        v.push(format!(
            "{}Eindeutiger Index elager_vorkasse_buchung_ux fehlt nach dem Upgrade (CREATE INDEX fehlgeschlagen?), Version nicht erhöht\nSELECT 1 FROM {TABLE} FORCE INDEX (elager_vorkasse_buchung_ux) WHERE 1 = 0",
            super::ddl::CHECK
        ));
        v.push(format!(
            "{}Eindeutiger Index elager_vorkasse_vr_buchung_ux fehlt nach dem Upgrade (CREATE INDEX fehlgeschlagen?), Version nicht erhöht\nSELECT 1 FROM {CLEARING} FORCE INDEX (elager_vorkasse_vr_buchung_ux) WHERE 1 = 0",
            super::ddl::CHECK
        ));
    }
    v.extend(stamp_triggers(b));
    v.extend(lock_triggers(b, TABLE, &rules(b)));
    v.extend(lock_triggers(b, CLEARING, &clearing_rules(b)));
    if b == Backend::Postgres {
        v.extend(pg_truncate_guard());
    }
    v.extend(add_cases(b, CASES_V49, NEW_CASES_V49, "Buchungsfall v49 (Geleistete Anzahlungen, Vorkasse) ergänzt"));
    v.extend(renames(b));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_create_the_table() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for t in TABLES {
                assert!(s.contains(&format!("CREATE TABLE IF NOT EXISTS {t} (")), "{b:?} {t}");
            }
            assert!(s.contains("elager_vorkasse_buchung_ux") && s.contains(CASES_V49) && s.contains(NAMES_V49), "{b:?}");
            // no EleLa table: the CI runs it on databases without the EleLa schema
            assert!(!s.contains(" projekt ") && !s.contains(" adr ") && !s.contains(" bestellen "), "{b:?}");
            assert_eq!(uninstall_statements(b).is_empty(), b == Backend::Postgres);
        }
    }

    #[test]
    fn builtin_charts_have_the_new_case() {
        let rows = crate::domain::sales_company::builtin_accounts();
        for (chart, konto) in [("SKR03", "1510"), ("SKR04", "1180")] {
            assert!(rows.iter().any(|r| r.kontenrahmen == chart && r.buchungsfall == "anzahlung" && r.konto.as_deref() == Some(konto)), "{chart}");
            let full = crate::domain::ledger::builtin_chart();
            let r = full.iter().find(|r| r.kontenrahmen == chart && r.konto == konto).unwrap_or_else(|| panic!("{chart} {konto}"));
            assert_eq!(r.typ.as_deref(), Some("aktiv"), "{chart} {konto}");
            let name = r.bezeichnung.as_deref().unwrap_or_default();
            assert!(name.contains("Geleistete Anzahlungen auf Vorräte"), "{chart} {konto}: {name}");
        }
    }
}
