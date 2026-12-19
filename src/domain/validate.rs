// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Check digits of numbers people type: IBAN (ISO 13616), BIC (ISO 9362) and
//! VAT ids (USt-IdNr.). Used wherever they are entered: company data, bank
//! accounts (own and customers), addresses (EleLa `adr.USStID`, `IBAN`,
//! `SWIFT`). No online service (VIES) is asked.
//!
//! * A wrong check digit is an error naming the field
//!   ("USt-IdNr. DE365346234: Prüfziffer falsch").
//! * VAT ids of EU countries whose algorithm is not implemented are checked
//!   for format only and come back with a warning ([`Checked::warnung`]);
//!   saving is allowed.
//! * Stored data are never checked on read; [`report`] lists what is wrong.
//!
//! Implemented VAT check digits (verified against published valid numbers,
//! see the tests): DE (ISO 7064 MOD 11,10), AT, BE, CZ (8 digits), DK, ES
//! (CIF, DNI, NIE), FR (numeric key), IT (Luhn), LU, NL (MOD 11 and the
//! MOD 97 form of sole traders since 2020), PL.

use super::invalid;
use crate::db::{Db, RowExt};
use anyhow::Result;
use serde::Serialize;

/// A value that passed, compact and upper case, maybe with a warning
/// (format checked only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Checked {
    pub wert: String,
    pub warnung: Option<String>,
}

/// IBAN length per country: all SEPA countries.
pub const IBAN_LEN: &[(&str, usize)] = &[
    ("AD", 24), ("AT", 20), ("BE", 16), ("BG", 22), ("CH", 21), ("CY", 28), ("CZ", 24), ("DE", 22), ("DK", 18), ("EE", 20),
    ("ES", 24), ("FI", 18), ("FR", 27), ("GB", 22), ("GI", 23), ("GR", 27), ("HR", 21), ("HU", 28), ("IE", 22), ("IS", 26),
    ("IT", 27), ("LI", 21), ("LT", 20), ("LU", 20), ("LV", 21), ("MC", 27), ("MT", 31), ("NL", 18), ("NO", 15), ("PL", 28),
    ("PT", 25), ("RO", 24), ("SE", 24), ("SI", 19), ("SK", 24), ("SM", 27), ("VA", 22),
];

fn compact(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '.' | '-' | '/')).collect::<String>().to_uppercase()
}

/// ISO 7064 MOD 97-10 remainder of an alphanumeric string (letters 10..35).
fn mod97(s: &str) -> Option<u32> {
    let mut rem: u32 = 0;
    for c in s.chars() {
        let v = c.to_digit(36)?;
        rem = if v >= 10 { (rem * 100 + v) % 97 } else { (rem * 10 + v) % 97 };
    }
    Some(rem)
}

/// Checks an IBAN (ISO 13616: country, length of the country, check digits
/// mod 97). Returns it compact and upper case.
pub fn iban(s: &str) -> Result<String> {
    let iban: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase();
    let bad = |why: &str| invalid(format!("IBAN {s}: {why}"));
    if iban.len() < 15 || iban.len() > 34 || !iban.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(bad("15 bis 34 Buchstaben und Ziffern erwartet"));
    }
    let (country, check) = (&iban[..2], &iban[2..4]);
    if !country.chars().all(|c| c.is_ascii_uppercase()) || !check.chars().all(|c| c.is_ascii_digit()) {
        return Err(bad("muss mit Länderkennung und zwei Prüfziffern beginnen (z. B. DE89…)"));
    }
    if let Some((_, n)) = IBAN_LEN.iter().find(|(c, _)| *c == country) {
        if iban.len() != *n {
            return Err(bad(&format!("eine IBAN aus {country} hat {n} Stellen, nicht {}", iban.len())));
        }
    }
    match mod97(&format!("{}{}", &iban[4..], &iban[..4])) {
        Some(1) => Ok(iban),
        _ => Err(bad("Prüfziffer falsch (Tippfehler?)")),
    }
}

/// Checks a BIC (ISO 9362: 4 letters bank, 2 letters country, 2 letters or
/// digits location, optional 3 letters or digits branch). Upper case.
pub fn bic(s: &str) -> Result<String> {
    let bic: String = s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase();
    let ok = (bic.len() == 8 || bic.len() == 11)
        && bic.is_ascii()
        && bic[..6].chars().all(|c| c.is_ascii_uppercase())
        && bic[6..].chars().all(|c| c.is_ascii_alphanumeric());
    match ok {
        true => Ok(bic),
        false => Err(invalid(format!("BIC {s}: 8 oder 11 Zeichen erwartet (Bank, Länderkennung, Ort), z. B. COBADEFFXXX"))),
    }
}

/// EU VAT id prefixes (Greece: EL; Northern Ireland: XI).
pub const VAT_PREFIXES: &[&str] = &[
    "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "EL", "ES", "FI", "FR", "HR", "HU", "IE", "IT", "LT", "LU", "LV", "MT", "NL", "PL",
    "PT", "RO", "SE", "SI", "SK", "XI",
];

fn digits(s: &str) -> Option<Vec<u32>> {
    s.chars().map(|c| c.to_digit(10)).collect()
}

fn num(d: &[u32]) -> u64 {
    d.iter().fold(0, |n, x| n * 10 + *x as u64)
}

/// Germany: ISO 7064 MOD 11,10 over the first 8 digits.
fn de(d: &[u32]) -> bool {
    let mut p = 10;
    for x in &d[..8] {
        let mut s = (x + p) % 10;
        if s == 0 {
            s = 10;
        }
        p = (2 * s) % 11;
    }
    (11 - p) % 10 == d[8]
}

/// Luhn (Italy).
fn luhn(d: &[u32]) -> bool {
    let s: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, x)| if i % 2 == 1 { let y = x * 2; if y > 9 { y - 9 } else { y } } else { *x })
        .sum();
    s % 10 == 0
}

/// Result of a country algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ok,
    Wrong,
    /// valid format, check digits not computed (e.g. FR letter key, CZ persons)
    FormatOnly,
}

impl From<bool> for Outcome {
    fn from(ok: bool) -> Outcome {
        if ok { Outcome::Ok } else { Outcome::Wrong }
    }
}

/// Result of a country algorithm; None: format wrong.
fn country_check(cc: &str, rest: &str) -> Option<Outcome> {
    match cc {
        "DE" => {
            let d = digits(rest).filter(|d| d.len() == 9)?;
            Some(Outcome::from(de(&d)))
        }
        "AT" => {
            let d = digits(rest.strip_prefix('U')?).filter(|d| d.len() == 8)?;
            let s: u32 = d[..7].iter().enumerate().map(|(i, x)| if i % 2 == 1 { let y = x * 2; y / 10 + y % 10 } else { *x }).sum();
            Some(Outcome::from((10 - (s + 4) % 10) % 10 == d[7]))
        }
        "BE" => {
            let mut d = digits(rest).filter(|d| d.len() == 9 || d.len() == 10)?;
            if d.len() == 9 {
                d.insert(0, 0);
            }
            if d[0] > 1 {
                return Some(Outcome::Wrong);
            }
            Some(Outcome::from(97 - num(&d[..8]) % 97 == num(&d[8..])))
        }
        "CZ" => {
            let d = digits(rest).filter(|d| (8..=10).contains(&d.len()))?;
            if d.len() != 8 {
                // persons: birth number, not checked here
                return Some(Outcome::FormatOnly);
            }
            let s: u32 = d[..7].iter().zip((2..=8).rev()).map(|(x, w)| x * w).sum();
            let c = match 11 - s % 11 {
                10 => 0,
                11 => 1,
                c => c,
            };
            Some(Outcome::from(c == d[7]))
        }
        "DK" => {
            let d = digits(rest).filter(|d| d.len() == 8)?;
            let s: u32 = d.iter().zip([2, 7, 6, 5, 4, 3, 2, 1]).map(|(x, w)| x * w).sum();
            Some(Outcome::from(s % 11 == 0))
        }
        "ES" => es(rest),
        "FR" => {
            if rest.len() != 11 || !rest.is_ascii() {
                return None;
            }
            let siren = digits(&rest[2..])?;
            let key = &rest[..2];
            match digits(key) {
                Some(k) => Some(Outcome::from((12 + 3 * (num(&siren) % 97)) % 97 == num(&k))),
                // letter keys (new style): format only
                None if key.chars().all(|c| c.is_ascii_alphanumeric()) => Some(Outcome::FormatOnly),
                None => None,
            }
        }
        "IT" => {
            let d = digits(rest).filter(|d| d.len() == 11)?;
            Some(Outcome::from(luhn(&d)))
        }
        "LU" => {
            let d = digits(rest).filter(|d| d.len() == 8)?;
            Some(Outcome::from(num(&d[..6]) % 89 == num(&d[6..])))
        }
        "NL" => {
            if rest.len() != 12 || !rest.is_ascii() || &rest[9..10] != "B" {
                return None;
            }
            let d = digits(&rest[..9])?;
            digits(&rest[10..])?;
            let s: u32 = d[..8].iter().zip((2..=9).rev()).map(|(x, w)| x * w).sum();
            let eleven = s % 11 != 10 && s % 11 == d[8];
            Some(Outcome::from(eleven || mod97(&format!("NL{rest}")) == Some(1)))
        }
        "PL" => {
            let d = digits(rest).filter(|d| d.len() == 10)?;
            let s: u32 = d[..9].iter().zip([6, 5, 7, 2, 3, 4, 5, 6, 7]).map(|(x, w)| x * w).sum();
            Some(Outcome::from(s % 11 != 10 && s % 11 == d[9]))
        }
        _ => None,
    }
}

/// Spain: NIF of companies (CIF), of persons (DNI) and of foreigners (NIE).
fn es(rest: &str) -> Option<Outcome> {
    const DNI: &[u8] = b"TRWAGMYFPDXBNJZSQVHLCKE";
    if rest.len() != 9 || !rest.is_ascii() {
        return None;
    }
    let b = rest.as_bytes();
    let last = b[8] as char;
    let first = b[0] as char;
    if first.is_ascii_digit() || matches!(first, 'X' | 'Y' | 'Z') {
        // DNI: 8 digits + letter; NIE: X/Y/Z (0/1/2) + 7 digits + letter
        let lead = match first {
            'X' => 0,
            'Y' => 1,
            'Z' => 2,
            c => c.to_digit(10)?,
        };
        let mut d = vec![lead];
        d.extend(digits(&rest[1..8])?);
        return Some(Outcome::from(DNI[(num(&d) % 23) as usize] as char == last));
    }
    if !"ABCDEFGHJKLMNPQRSUVW".contains(first) {
        return None;
    }
    let d = digits(&rest[1..8])?;
    let s: u32 = d.iter().enumerate().map(|(i, x)| if i % 2 == 0 { let y = x * 2; y / 10 + y % 10 } else { *x }).sum();
    let c = (10 - s % 10) % 10;
    Some(Outcome::from(last.to_digit(10) == Some(c) || last == b"JABCDEFGHI"[c as usize] as char))
}

/// Checks a VAT id (USt-IdNr.): EU prefix, then the check digits of the
/// country where implemented, else the format (2–13 letters or digits) with
/// a warning. Returns it compact and upper case (Belgium with 10 digits).
/// Strict: a prefix outside the EU is an error (the own company).
pub fn vat_id(s: &str) -> Result<Checked> {
    vat_id_with(s, false)
}

/// Like [`vat_id`] for addresses: a number outside the EU (CHE…MWST, GB…,
/// NO…MVA) is kept with a warning instead of refused.
pub fn vat_id_foreign_ok(s: &str) -> Result<Checked> {
    vat_id_with(s, true)
}

fn vat_id_with(s: &str, foreign_ok: bool) -> Result<Checked> {
    let v = compact(s);
    let bad = |why: &str| invalid(format!("USt-IdNr. {s}: {why}"));
    if v.len() < 4 || !v.is_ascii() {
        return Err(bad("zu kurz (z. B. DE123456789)"));
    }
    let (cc, rest) = v.split_at(2);
    if !VAT_PREFIXES.contains(&cc) {
        let hint = if cc == "GR" { " (Griechenland: EL)" } else { "" };
        if foreign_ok && v.chars().all(|c| c.is_ascii_alphanumeric()) && v.len() <= 25 {
            return Ok(Checked { wert: v.clone(), warnung: Some(format!("USt-IdNr. {v}: keine EU-Nummer{hint}, nicht geprüft")) });
        }
        return Err(bad(&format!("muss mit der Länderkennung eines EU-Staats beginnen (DE, AT, FR …){hint}")));
    }
    if !(2..=13).contains(&rest.len()) || !rest.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(bad("nach der Länderkennung 2 bis 13 Buchstaben oder Ziffern erwartet"));
    }
    let wert = match (cc, rest.len()) {
        ("BE", 9) => format!("BE0{rest}"),
        _ => v.clone(),
    };
    let format_only = || Ok(Checked { wert: wert.clone(), warnung: Some(format!("USt-IdNr. {v}: Prüfziffer für {cc} wird nicht geprüft, nur das Format")) });
    match country_check(cc, rest) {
        Some(Outcome::Ok) => Ok(Checked { wert: wert.clone(), warnung: None }),
        Some(Outcome::Wrong) => Err(bad("Prüfziffer falsch")),
        Some(Outcome::FormatOnly) => format_only(),
        None if matches!(cc, "DE" | "AT" | "BE" | "CZ" | "DK" | "ES" | "FR" | "IT" | "LU" | "NL" | "PL") => Err(bad(match cc {
            "DE" => "DE und 9 Ziffern erwartet (z. B. DE123456789)",
            "AT" => "ATU und 8 Ziffern erwartet",
            "NL" => "NL, 9 Ziffern, B und 2 Ziffern erwartet",
            _ => "Format passt nicht zum Land",
        })),
        None => format_only(),
    }
}

/// Like [`vat_id`], value only.
pub fn vat_id_value(s: &str) -> Result<String> {
    vat_id(s).map(|c| c.wert)
}

/// IBAN masked for customers: country code and last four characters.
pub fn mask_iban(iban: &str) -> String {
    let c: String = iban.chars().filter(|c| !c.is_whitespace()).collect();
    if c.len() <= 6 || !c.is_ascii() {
        return "…".into();
    }
    format!("{}…{}", &c[..2], &c[c.len() - 4..])
}

/// Normalizes and checks `usstid`, `iban` and `swift` of an address before
/// it is written (generic save of `adr`, MCP create/update_address). Empty
/// stays allowed. Returns warnings (format-only checks).
pub fn check_address(data: &mut crate::db::crud::Data) -> Result<Vec<String>> {
    use crate::db::Value;
    let mut warn = vec![];
    let text = |v: &Value| v.to_text().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    for key in ["usstid", "iban", "swift"] {
        let Some(t) = data.get(key).and_then(text) else { continue };
        let v = match key {
            "usstid" => {
                let c = vat_id_foreign_ok(&t)?;
                warn.extend(c.warnung);
                c.wert
            }
            "iban" => iban(&t)?,
            _ => bic(&t)?,
        };
        data.insert(key.into(), Value::Text(v));
    }
    Ok(warn)
}

/// One stored number that fails the check.
#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    /// table: `adr`, `elager_bankkonto`, `elager_firma`
    pub tabelle: String,
    pub id: i64,
    /// address, account or company name
    pub name: Option<String>,
    /// `USt-IdNr.`, `IBAN`, `BIC`
    pub feld: String,
    /// the value (customer IBANs masked)
    pub wert: String,
    pub fehler: Option<String>,
    pub warnung: Option<String>,
}

fn finding(tabelle: &str, id: i64, name: Option<String>, feld: &str, shown: String, r: Result<Option<String>>) -> Option<Finding> {
    let (fehler, warnung) = match r {
        Ok(None) => return None,
        Ok(Some(w)) => (None, Some(w)),
        Err(e) => (Some(e.to_string()), None),
    };
    Some(Finding { tabelle: tabelle.into(), id, name, feld: feld.into(), wert: shown, fehler, warnung })
}

/// Read-only report of stored numbers that fail the check: addresses
/// (VAT id, IBAN, BIC), bank accounts, company versions. Customer IBANs are
/// masked (also in error texts). `warnings`: include format-only warnings.
pub async fn report(db: &Db, warnings: bool) -> Result<Vec<Finding>> {
    let schema = db.schema().await.clone();
    let mut out = vec![];
    let mask = |e: anyhow::Error, raw: &str, shown: &str| invalid(e.to_string().replace(raw, shown));
    let vat = |v: &str| vat_id(v).map(|c| c.warnung.filter(|_| warnings));
    let vat_adr = |v: &str| vat_id_foreign_ok(v).map(|c| c.warnung.filter(|_| warnings));
    // a customer's BIC is not shown (as in MCP list_bank_accounts), only that it is wrong
    const HIDDEN: &str = "(verborgen)";
    if schema.has_table("adr") {
        let cols: Vec<&str> = ["usstid", "iban", "swift"].into_iter().filter(|c| schema.has_col("adr", c)).collect();
        if !cols.is_empty() {
            let sql = format!("SELECT ID, Bezeichnung, {} FROM adr", cols.join(", "));
            for r in db.query(&sql, &[]).await? {
                let id = r.int("id").unwrap_or(0);
                let name = r.text("bezeichnung");
                let get = |k: &str| r.text(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
                if let Some(v) = get("usstid") {
                    out.extend(finding("adr", id, name.clone(), "USt-IdNr.", v.clone(), vat_adr(&v)));
                }
                if let Some(v) = get("iban") {
                    let m = mask_iban(&v);
                    out.extend(finding("adr", id, name.clone(), "IBAN", m.clone(), iban(&v).map(|_| None).map_err(|e| mask(e, &v, &m))));
                }
                if let Some(v) = get("swift") {
                    out.extend(finding("adr", id, name.clone(), "BIC", HIDDEN.into(), bic(&v).map(|_| None).map_err(|e| mask(e, &v, HIDDEN))));
                }
            }
        }
    }
    if schema.has_table("elager_bankkonto") {
        for r in db.query("SELECT ID, Adr_ID, Bezeichnung, IBAN, BIC FROM elager_bankkonto", &[]).await? {
            let id = r.int("id").unwrap_or(0);
            let customer = r.int("adr_id").is_some();
            let name = r.text("bezeichnung");
            if let Some(v) = r.text("iban").filter(|s| !s.trim().is_empty()) {
                let shown = if customer { mask_iban(&v) } else { v.clone() };
                let res = iban(&v).map(|_| None).map_err(|e| if customer { mask(e, &v, &shown) } else { e });
                out.extend(finding("elager_bankkonto", id, name.clone(), "IBAN", shown, res));
            }
            if let Some(v) = r.text("bic").filter(|s| !s.trim().is_empty()) {
                let shown = if customer { HIDDEN.to_string() } else { v.clone() };
                let res = bic(&v).map(|_| None).map_err(|e| if customer { mask(e, &v, HIDDEN) } else { e });
                out.extend(finding("elager_bankkonto", id, name.clone(), "BIC", shown, res));
            }
        }
    }
    if schema.has_table("elager_firma") {
        for r in db.query("SELECT ID, Name, UStIdNr FROM elager_firma", &[]).await? {
            if let Some(v) = r.text("ustidnr").filter(|s| !s.trim().is_empty()) {
                out.extend(finding("elager_firma", r.int("id").unwrap_or(0), r.text("name"), "USt-IdNr.", v.clone(), vat(&v)));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(s: &str) -> String {
        let c = vat_id(s).unwrap_or_else(|e| panic!("{s}: {e}"));
        assert!(c.warnung.is_none(), "{s}: {:?}", c.warnung);
        c.wert
    }

    fn wrong_digit(s: &str) {
        let e = vat_id(s).unwrap_err().to_string();
        assert!(e.contains("Prüfziffer falsch"), "{s}: {e}");
    }

    #[test]
    fn vat_germany() {
        assert_eq!(ok("DE365346233"), "DE365346233");
        assert_eq!(ok("de 136.695.976"), "DE136695976");
        let e = vat_id("DE365346234").unwrap_err().to_string();
        assert_eq!(e, "USt-IdNr. DE365346234: Prüfziffer falsch");
        assert!(vat_id("DE12345678").is_err());
        assert!(vat_id("DE12345678X").is_err());
    }

    // valid numbers as published in the documentation of python-stdnum and
    // the national registers' examples
    #[test]
    fn vat_eu_with_check_digits() {
        for (good, bad) in [
            ("ATU13585627", "ATU13585628"),
            ("BE0403019261", "BE0403019262"),
            ("CZ25123891", "CZ25123892"),
            ("DK13585628", "DK13585627"),
            ("ESA13585625", "ESA13585626"),
            ("ES54362315K", "ES54362315L"),
            ("ESX2482300W", "ESX2482300X"),
            ("FR40303265045", "FR41303265045"),
            ("FR23334175221", "FR24334175221"),
            ("IT00743110157", "IT00743110158"),
            ("LU15027442", "LU15027443"),
            ("NL004495445B01", "NL004495446B01"),
            ("PL8567346215", "PL8567346216"),
        ] {
            ok(good);
            wrong_digit(bad);
        }
        assert_eq!(ok("BE 403.019.261"), "BE0403019261");
        assert_eq!(ok("ATU 1358 5627"), "ATU13585627");
    }

    #[test]
    fn vat_format_only_without_check_digits() {
        // FR with a letter key and CZ persons (9/10 digits): format only, warned
        for v in ["FRAB303265045", "CZ8001011234", "CZ123456789"] {
            assert!(vat_id(v).unwrap().warnung.is_some(), "{v}");
        }
    }

    #[test]
    fn vat_outside_the_eu_for_addresses() {
        for v in ["CHE-123.456.789 MWST", "GB123456789", "NO123456789MVA"] {
            assert!(vat_id(v).is_err(), "strict: {v}");
            let c = vat_id_foreign_ok(v).unwrap();
            assert!(c.warnung.unwrap().contains("keine EU-Nummer"), "{v}");
        }
        assert_eq!(vat_id_foreign_ok("CHE-123.456.789 MWST").unwrap().wert, "CHE123456789MWST");
        assert!(vat_id_foreign_ok("DE365346234").is_err(), "EU numbers keep their check");
        let mut d = crate::db::crud::Data::new();
        d.insert("usstid".into(), crate::db::Value::Text("CHE-123.456.789 MWST".into()));
        assert_eq!(check_address(&mut d).unwrap().len(), 1);
    }

    #[test]
    fn vat_format_only_and_errors() {
        let c = vat_id("EL123456789").unwrap();
        assert!(c.warnung.unwrap().contains("nur das Format"));
        assert!(vat_id("SE123456789701").unwrap().warnung.is_some());
        assert!(vat_id("US123456789").is_err());
        assert!(vat_id("GR123456789").unwrap_err().to_string().contains("EL"));
        assert!(vat_id("ATX13585627").is_err(), "format of a checked country");
        assert!(vat_id("NL004495445X01").is_err());
    }

    #[test]
    fn iban_and_bic() {
        assert_eq!(iban("de89 3704 0044 0532 0130 00").unwrap(), "DE89370400440532013000");
        assert!(iban("DE89370400440532013001").unwrap_err().to_string().contains("Prüfziffer falsch"));
        assert!(iban("DE8937040044053201300").unwrap_err().to_string().contains("22 Stellen"));
        assert_eq!(iban("AT611904300234573201").unwrap(), "AT611904300234573201");
        assert_eq!(iban("NL91ABNA0417164300").unwrap(), "NL91ABNA0417164300");
        assert!(IBAN_LEN.iter().any(|(c, n)| *c == "VA" && *n == 22));
        assert_eq!(bic("cobadeffxxx").unwrap(), "COBADEFFXXX");
        assert!(bic("DEUTDEF").is_err());
        assert!(bic("DEUTD1FF").is_err(), "country code letters");
        assert_eq!(mask_iban("DE89370400440532013000"), "DE…3000");
    }

    #[test]
    fn address_fields() {
        use crate::db::Value;
        let mut d = crate::db::crud::Data::new();
        d.insert("usstid".into(), Value::Text(" de 365 346 233 ".into()));
        d.insert("iban".into(), Value::Text("".into()));
        assert!(check_address(&mut d).unwrap().is_empty());
        assert_eq!(d.get("usstid"), Some(&Value::Text("DE365346233".into())));
        d.insert("usstid".into(), Value::Text("DE365346234".into()));
        assert!(check_address(&mut d).is_err());
        d.insert("usstid".into(), Value::Text("EL123456789".into()));
        assert_eq!(check_address(&mut d).unwrap().len(), 1);
    }
}
