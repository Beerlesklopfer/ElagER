// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! DDL of the chart administration (extension v48, PLAN J7, domain:
//! `domain::chart`, concept: `docs/BUCHHALTUNG.md`, "Kontenrahmen-Verwaltung").
//!
//! New columns of `elager_konto` (created by [`columns`] ahead of the seed of
//! `ddl_ledger`, which already writes them for new rows):
//!
//! * `Aktiv` – 1 (default) or 0: a deactivated account is never offered for
//!   new bookings or mappings, the reports keep showing it.
//! * `StB_Pruefen` – 1: the tax adviser should check the account (instead of
//!   the text "(Steuerberater prüft)" in the designation).
//! * `Vorlage_Stand`, `Vorlage_Bezeichnung`, `Vorlage_Typ`,
//!   `Vorlage_EUER_Zeile`, `Vorlage_Pruefen` – the values of the shipped
//!   template (`data/kontenrahmen/*_konten.csv`) the row was last aligned
//!   with (`Vorlage_Stand` = 1: known). A field that differs from them is the
//!   user's own change and survives the template sync; 0 (rows of an older
//!   seed): unknown, a differing field is kept as well.
//!
//! [`statements`] moves the exact suffix " (Steuerberater prüft)" from the
//! designation into `StB_Pruefen`, once (marker [`FLAG_V48`]), after the
//! renames of v47 (which still write that suffix). No new table: the stamp and
//! audit triggers of v38 cover the new columns (the audit logs the row).

use super::ddl::{CHECK, TRY};
use super::Backend;

pub const TABLE: &str = super::ddl_ledger::TABLE;

/// Marker in `elager_meta`: the suffix was moved into `StB_Pruefen`.
pub const FLAG_V48: &str = "konto_pruefen_v48";

/// The suffix moved into the flag (exactly this text, at the end).
pub const SUFFIX: &str = " (Steuerberater prüft)";

/// The columns of v48 (name, type, constraint): also part of the table of a
/// new installation (`ddl_ledger`).
pub const COLUMNS: &[(&str, &str, &str)] = &[
    ("Aktiv", "SMALLINT", "NOT NULL DEFAULT 1"),
    ("StB_Pruefen", "SMALLINT", "NOT NULL DEFAULT 0"),
    ("Vorlage_Stand", "SMALLINT", "NOT NULL DEFAULT 0"),
    ("Vorlage_Bezeichnung", "VARCHAR(250)", ""),
    ("Vorlage_Typ", "VARCHAR(10)", ""),
    ("Vorlage_EUER_Zeile", "VARCHAR(150)", ""),
    ("Vorlage_Pruefen", "SMALLINT", ""),
];

/// The columns of v48 on a table created before (idempotent; the version is
/// not raised when one is missing afterwards).
pub fn columns(b: Backend) -> Vec<String> {
    let mut v = Vec::new();
    for (c, ty, extra) in COLUMNS {
        let sp = if extra.is_empty() { "" } else { " " };
        match b {
            Backend::Postgres => v.push(format!("ALTER TABLE {TABLE} ADD COLUMN IF NOT EXISTS {c} {ty}{sp}{extra}")),
            _ => {
                v.push(format!("{TRY}ALTER TABLE {TABLE} ADD COLUMN {c} {ty}{sp}{extra}"));
                v.push(format!("{CHECK}Spalte {c} von {TABLE} fehlt nach dem Upgrade (ALTER TABLE fehlgeschlagen?), Version nicht erhöht\nSELECT {c} FROM {TABLE} WHERE 1 = 0"));
            }
        }
    }
    v
}

/// SQL: the designation ends exactly (case and accents included) with [`SUFFIX`].
fn ends_with_suffix(b: Backend) -> String {
    let n = SUFFIX.chars().count();
    match b {
        Backend::Sqlite => format!("SUBSTR(Bezeichnung, -{n}) = '{SUFFIX}' AND LENGTH(Bezeichnung) > {n}"),
        Backend::Postgres => format!("RIGHT(Bezeichnung, {n}) = '{SUFFIX}' AND LENGTH(Bezeichnung) > {n}"),
        // the column collation ignores case and accents: compare the bytes
        Backend::MySql => format!("CAST(RIGHT(Bezeichnung, {n}) AS BINARY) = CAST('{SUFFIX}' AS BINARY) AND CHAR_LENGTH(Bezeichnung) > {n}"),
    }
}

/// The designation without [`SUFFIX`].
fn without_suffix(b: Backend) -> String {
    let n = SUFFIX.chars().count();
    match b {
        Backend::MySql => format!("SUBSTR(Bezeichnung, 1, CHAR_LENGTH(Bezeichnung) - {n})"),
        _ => format!("SUBSTR(Bezeichnung, 1, LENGTH(Bezeichnung) - {n})"),
    }
}

/// All statements of v48 (each idempotent; run after `ddl_anlage`).
pub fn statements(b: Backend) -> Vec<String> {
    let dual = if b == Backend::MySql { " FROM DUAL" } else { "" };
    let todo = format!("NOT EXISTS (SELECT 1 FROM elager_meta WHERE name = '{FLAG_V48}')");
    let mut v = columns(b);
    v.push(format!("UPDATE {TABLE} SET StB_Pruefen = 1, Bezeichnung = {} WHERE {} AND {todo}", without_suffix(b), ends_with_suffix(b)));
    v.push(format!("INSERT INTO elager_meta (name, val, txt) SELECT '{FLAG_V48}', 1, 'Kennzeichen Steuerberater prüft v48 aus den Kontobezeichnungen übernommen'{dual} WHERE {todo}"));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_add_the_columns_and_move_the_flag() {
        for b in [Backend::Sqlite, Backend::Postgres, Backend::MySql] {
            let s = statements(b).join("\n");
            for (c, _, _) in COLUMNS {
                assert!(s.contains(&format!("ADD COLUMN {}{c} ", if b == Backend::Postgres { "IF NOT EXISTS " } else { "" })), "{c} on {b:?}");
            }
            assert!(s.contains(FLAG_V48) && s.contains("StB_Pruefen = 1"), "{b:?}");
            // no EleLa table: the CI runs it on databases without the EleLa schema
            assert!(!s.contains(" projekt ") && !s.contains(" adr "), "{b:?}");
        }
        assert_eq!(SUFFIX.chars().count(), 22);
    }
}
