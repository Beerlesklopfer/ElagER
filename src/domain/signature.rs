// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Building blocks of the mail footer (`domain::mail_footer`, v45; before
//! that the signature of a mail account, `elager_mailkonto.Signatur`, v36):
//! the placeholders of the company valid today ([`PLACEHOLDERS`], same
//! syntax and engine as the mail templates, `invoice_mail::render`) and the
//! separator line `-- ` (with the space) below which the footer stands.

use super::sales_company::Company;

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

/// The names of the `{{…}}` placeholders in `line`.
pub fn placeholders_in(line: &str) -> Vec<String> {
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

/// `text` with the footer `rendered` below the separator line; unchanged
/// without one or when the text already carries it.
pub fn append(text: &str, rendered: Option<&str>) -> String {
    let Some(sig) = rendered.filter(|s| !s.trim().is_empty()) else { return text.to_string() };
    let block = format!("{SEPARATOR}\n{sig}");
    if text.contains(&block) {
        return text.to_string();
    }
    format!("{}\n\n{block}", text.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appended_after_the_separator_once() {
        let t = append("Hallo\n\nMit freundlichen Grüßen\n", Some("Firma\nTel. 1"));
        assert_eq!(t, "Hallo\n\nMit freundlichen Grüßen\n\n-- \nFirma\nTel. 1");
        assert_eq!(append(&t, Some("Firma\nTel. 1")), t, "not twice");
        assert_eq!(append("Hallo", None), "Hallo");
    }

    #[test]
    fn placeholder_names() {
        assert_eq!(placeholders_in("Tel. {{ telefon }} / {{web}}"), vec!["telefon", "web"]);
        assert!(placeholders_in("kein {Platzhalter}").is_empty());
    }
}
