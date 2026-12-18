// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The signature of a mail account (`elager_mailkonto.Signatur`, v36): text
//! with placeholders of the company valid today ([`PLACEHOLDERS`], same
//! syntax and engine as the mail templates, `invoice_mail::render`), put
//! below the text after the separator line `-- ` (with the space).
//!
//! It is filled into the text of the send dialogs (invoice, reminder, offer,
//! purchase order: visible and editable before sending) and into new mails,
//! replies and forwards of the mail app. A text sent without the dialog (MCP
//! without own text) gets it too.

use super::sales_company::Company;
use crate::db::Db;
use anyhow::Result;

/// The separator line before the signature (RFC 3676: dash, dash, space).
pub const SEPARATOR: &str = "-- ";

/// Placeholders of a signature (in double braces), with what they stand for.
pub const PLACEHOLDERS: &[(&str, &str)] = &[
    ("firma", "Firmenname"),
    ("zusatz", "Zusatz zum Namen (z. B. Inhaber)"),
    ("anschrift", "Straße, PLZ und Ort in einer Zeile"),
    ("strasse", "Straße"),
    ("plz", "Postleitzahl"),
    ("ort", "Ort"),
    ("telefon", "Telefon"),
    ("email", "E-Mail des Betriebs"),
    ("web", "Webseite"),
    ("steuernummer", "Steuernummer"),
    ("ust_id", "USt-IdNr."),
];

/// The suggestion of the button „Signatur aus Betriebsdaten“: only lines
/// whose data the company has.
pub fn suggestion(c: Option<&Company>) -> String {
    let has = |o: &Option<String>| o.as_deref().is_some_and(|s| !s.trim().is_empty());
    let mut v = vec!["{{firma}}".to_string()];
    let Some(c) = c else { return v.join("\n") };
    if has(&c.zusatz) {
        v.push("{{zusatz}}".into());
    }
    if has(&c.strasse) || has(&c.ort) {
        v.push("{{anschrift}}".into());
    }
    if has(&c.telefon) {
        v.push("Tel. {{telefon}}".into());
    }
    if has(&c.email) {
        v.push("{{email}}".into());
    }
    if has(&c.web) {
        v.push("{{web}}".into());
    }
    if has(&c.steuernummer) {
        v.push("Steuernummer {{steuernummer}}".into());
    }
    if has(&c.ustidnr) {
        v.push("USt-IdNr. {{ust_id}}".into());
    }
    v.join("\n")
}

/// The placeholder values of company `c`.
pub fn values(c: Option<&Company>) -> Vec<(&'static str, String)> {
    let t = |o: Option<&Option<String>>| o.and_then(|x| x.as_deref()).map(str::trim).unwrap_or("").to_string();
    let street = t(c.map(|c| &c.strasse));
    let city = [t(c.map(|c| &c.plz)), t(c.map(|c| &c.ort))].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    let address = [street.clone(), city].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    vec![
        ("firma", t(c.map(|c| &c.name))),
        ("zusatz", t(c.map(|c| &c.zusatz))),
        ("anschrift", address),
        ("strasse", street),
        ("plz", t(c.map(|c| &c.plz))),
        ("ort", t(c.map(|c| &c.ort))),
        ("telefon", t(c.map(|c| &c.telefon))),
        ("email", t(c.map(|c| &c.email))),
        ("web", t(c.map(|c| &c.web))),
        ("steuernummer", t(c.map(|c| &c.steuernummer))),
        ("ust_id", t(c.map(|c| &c.ustidnr))),
    ]
}

/// The signature `sig` filled with the data of company `c`; lines that are
/// empty only because a placeholder had no value are left out. None: no
/// signature (empty).
pub fn render(sig: Option<&str>, c: Option<&Company>) -> Option<String> {
    let sig = sig.map(str::trim_end).filter(|s| !s.trim().is_empty())?;
    let vals = values(c);
    let lines: Vec<String> = sig
        .replace("\r\n", "\n")
        .lines()
        .filter_map(|l| {
            // a line whose placeholders all stay empty goes („Tel. {{telefon}}“ without a phone)
            let names = placeholders_in(l);
            let empty = |n: &String| vals.iter().any(|(k, v)| k == n && v.is_empty());
            if !names.is_empty() && names.iter().all(empty) {
                return None;
            }
            Some(super::invoice_mail::render(l, &vals).trim_end().to_string())
        })
        .collect();
    let s = lines.join("\n").trim_end().to_string();
    (!s.trim().is_empty()).then_some(s)
}

/// The names of the `{{…}}` placeholders in `line`.
fn placeholders_in(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        let Some(j) = after.find("}}") else { break };
        out.push(after[..j].trim().to_string());
        rest = &after[j + 2..];
    }
    out
}

/// `text` with the signature below the separator line; unchanged without one
/// or when the text already carries it.
pub fn append(text: &str, rendered: Option<&str>) -> String {
    let Some(sig) = rendered.filter(|s| !s.trim().is_empty()) else { return text.to_string() };
    let block = format!("{SEPARATOR}\n{sig}");
    if text.contains(&block) {
        return text.to_string();
    }
    format!("{}\n\n{block}", text.trim_end())
}

/// The signature of the company valid today, filled (None: no signature).
pub async fn rendered(db: &Db, sig: Option<&str>) -> Result<Option<String>> {
    if sig.is_none_or(|s| s.trim().is_empty()) {
        return Ok(None);
    }
    let c = super::sales_company::valid_on(db, super::today()).await.ok().flatten();
    Ok(render(sig, c.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn company() -> Company {
        Company {
            name: Some("Bernau Elektronik".into()),
            strasse: Some("Hauptstr. 1".into()),
            plz: Some("12345".into()),
            ort: Some("Musterstadt".into()),
            telefon: Some("030 123".into()),
            email: Some("info@example.org".into()),
            ustidnr: None,
            ..Default::default()
        }
    }

    #[test]
    fn placeholders_filled_empty_lines_dropped() {
        let sig = "{{firma}}\n{{anschrift}}\nTel. {{telefon}}\nUSt-IdNr. {{ust_id}}\n\nGrüße";
        let r = render(Some(sig), Some(&company())).unwrap();
        assert_eq!(r, "Bernau Elektronik\nHauptstr. 1, 12345 Musterstadt\nTel. 030 123\n\nGrüße");
        assert_eq!(render(Some("  \n "), Some(&company())), None);
        assert_eq!(render(None, Some(&company())), None);
    }

    #[test]
    fn appended_after_the_separator_once() {
        let t = append("Hallo\n\nMit freundlichen Grüßen\n", Some("Firma\nTel. 1"));
        assert_eq!(t, "Hallo\n\nMit freundlichen Grüßen\n\n-- \nFirma\nTel. 1");
        assert_eq!(append(&t, Some("Firma\nTel. 1")), t, "not twice");
        assert_eq!(append("Hallo", None), "Hallo");
    }

    #[test]
    fn suggestion_names_only_what_the_company_has() {
        let s = suggestion(Some(&company()));
        assert!(s.starts_with("{{firma}}\n{{anschrift}}\nTel. {{telefon}}\n{{email}}"), "{s}");
        assert!(!s.contains("ust_id") && !s.contains("web"), "{s}");
    }
}
