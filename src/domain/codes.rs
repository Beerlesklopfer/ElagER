// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Kodierungen, die EleLa als Zahl in der Datenbank ablegt.
//!
//! Quelle: Sprachdateien von EleLa V4.2 (`Lang_DE_Waren.txt`) und die Hilfe.
//! EleLa speichert die Position in der jeweiligen Auswahlliste.

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Code {
    pub code: i64,
    pub kurz: &'static str,
    pub text: &'static str,
    /// `false` = Zuordnung aus der Dokumentation erschlossen, noch gegen eine
    /// echte EleLa-Datenbank zu verifizieren.
    pub gesichert: bool,
}

const fn c(code: i64, kurz: &'static str, text: &'static str) -> Code {
    Code {
        code,
        kurz,
        text,
        gesichert: true,
    }
}
pub const fn u(code: i64, kurz: &'static str, text: &'static str) -> Code {
    Code {
        code,
        kurz,
        text,
        gesichert: false,
    }
}

/// `bauteilvariante.Status` (frmMain.spBLagerS0..7)
pub const VARIANTE_STATUS: &[Code] = &[
    c(0, "L", "Lager"),
    c(1, "F", "Freigabe"),
    c(2, "L", "Leerlauf"),
    c(3, "E", "Ende"),
    c(4, "T", "teuer"),
    c(5, "W", "Wunsch"),
    c(6, "V", "verschrottet"),
    c(7, "X", "gesperrt"),
];
pub const VARIANTE_GESPERRT: i64 = 7;

/// `bestellen.Status` (frmStatus.rGrpItem1..5, Strings.28–31; EleLa-SQL: offen = `Status IN (0,1,5,2)`)
pub const BESTELL_STATUS: &[Code] = &[
    c(0, "O", "offen"),
    c(1, "B", "bestellt"),
    c(2, "G", "geliefert"),
    c(3, "E", "eingelagert"),
    c(4, "S", "später"),
    c(5, "T", "Teillieferung"),
    u(6, "X", "storniert"),
];
pub const BEST_OFFEN: i64 = 0;
pub const BEST_BESTELLT: i64 = 1;
pub const BEST_GELIEFERT: i64 = 2;
pub const BEST_EINGELAGERT: i64 = 3;
pub const BEST_TEILLIEFERUNG: i64 = 5;
pub const BEST_STORNIERT: i64 = 6;

/// `bauteilvariante.BWare` / `bauteilkiste.BWare` (Strings.67)
pub const BWARE: &[Code] = &[
    c(0, "N", "Neu"),
    c(1, "2", "2. Wahl"),
    c(2, "G", "gebraucht"),
    c(3, "U", "unbrauchbar"),
    c(4, "D", "defekt"),
    c(5, "L", "nicht lieferbar"),
    c(6, "A", "abgekündigt"),
];

/// `bauteilvariante.RoHS` (Strings.63)
pub const ROHS: &[Code] = &[
    c(0, "J", "ja"),
    c(1, "Jx", "ja-x"),
    c(2, "N", "nein"),
    c(3, "-", "nicht relevant"),
];

/// `bauteilvariante.Art` / `projektpos.Art` (Strings.157)
pub const ART: &[Code] = &[
    c(0, "A", "Artikel"),
    c(1, "Z", "Arbeitszeit"),
    c(2, "K", "Kleinmaterial"),
    c(3, "M", "Messpunkt"),
];

pub fn text(list: &[Code], code: Option<i64>) -> &'static str {
    code.and_then(|c| list.iter().find(|x| x.code == c))
        .map(|x| x.text)
        .unwrap_or("")
}

pub fn all() -> serde_json::Value {
    serde_json::json!({
        "variante_status": VARIANTE_STATUS,
        "bestell_status": BESTELL_STATUS,
        "bware": BWARE,
        "rohs": ROHS,
        "art": ART,
    })
}

/// Offene Bestellungen laut EleLa-SQL: `Status IN (0,1,5,2)` und nicht archiviert.
pub const BEST_OFFEN_SET: &str = "(0,1,2,5)";
/// Bestellpositionen, die noch eingelagert werden: offen samt „später“ (4).
/// Solange eine davon an einer Variante oder einem Lagerplatz hängt, lässt
/// sich dieser nicht löschen.
pub const BEST_EINZULAGERN_SET: &str = "(0,1,2,4,5)";
pub fn best_einzulagern(status: i64) -> bool {
    matches!(status, 0 | 1 | 2 | 4 | 5)
}
/// Lagereinträge mit diesem `bauteilkiste.Status` zählen nicht als verfügbar (EleLa: `NOT(k.Status IN (1,4))`).
pub const KISTE_EINTRAG_NICHT_VERFUEGBAR: &str = "(1,4)";
/// Kisten mit diesem `kiste.Status` zählen nicht als verfügbar (EleLa: Projekt-/Bestückerkisten).
pub const KISTE_NICHT_VERFUEGBAR: &str = "(5,6,7,8)";
/// Projektpositionen mit diesem Status zählen nicht zum Bedarf (EleLa: `NOT(P.Status IN (3,5,6))`).
pub const PPOS_OHNE_BEDARF: &str = "(3,5,6)";
