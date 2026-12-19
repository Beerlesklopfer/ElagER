// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The footer of the organisation (v45): rendering with company and clerk,
//! the default template, never twice under a mail, storing. Invented data.

use super::*;
use crate::db::test_db;

fn company(small: bool) -> Company {
    Company {
        name: Some("Musterwerkstatt Elektronik".into()),
        strasse: Some("Beispielweg 1".into()),
        plz: Some("12345".into()),
        ort: Some("Musterstadt".into()),
        land: Some("DE".into()),
        telefon: Some("0123 1111".into()),
        steuernummer: Some("123/456/78901".into()),
        kleinunternehmer: small,
        ..Default::default()
    }
}

fn anna() -> Clerk {
    Clerk { name: "Anna Muster".into(), funktion: Some("Inhaberin".into()), email: Some("anna@example.org".into()), ..Default::default() }
}

#[test]
fn default_footer_with_clerk_and_company() {
    let f = render(DEFAULT, Some(&company(true)), Some(&anna())).unwrap();
    assert_eq!(
        f,
        "Anna Muster\nInhaberin\nanna@example.org\n\nMusterwerkstatt Elektronik\nBeispielweg 1, 12345 Musterstadt\nTel. 0123 1111\nSteuernummer 123/456/78901\nGemäß § 19 UStG wird keine Umsatzsteuer berechnet."
    );
    // no clerk, no small business: the company part only, no blank line at the start
    let f = render(DEFAULT, Some(&company(false)), None).unwrap();
    assert_eq!(f, "Musterwerkstatt Elektronik\nBeispielweg 1, 12345 Musterstadt\nTel. 0123 1111\nSteuernummer 123/456/78901");
    // nothing known: no footer
    assert_eq!(render(DEFAULT, None, None), None);
    // every placeholder of the default is documented
    let names: Vec<&str> = placeholders().iter().map(|(k, _)| *k).collect();
    for n in signature::placeholders_in(DEFAULT) {
        assert!(names.contains(&n.as_str()), "{n}");
    }
}

#[test]
fn never_twice_under_a_mail() {
    let footer = "Anna Muster\nMusterwerkstatt Elektronik";
    let once = ensure("Hallo,\nanbei die Rechnung.", Some(footer));
    assert_eq!(once, "Hallo,\nanbei die Rechnung.\n\n-- \nAnna Muster\nMusterwerkstatt Elektronik");
    // a draft edited again, sent again: unchanged
    assert_eq!(ensure(&once, Some(footer)), once);
    assert_eq!(ensure(&once.replace('\n', "\r\n"), Some(footer)), once.replace('\n', "\r\n"));
    // the user changed the footer in the dialog: their separator line counts
    let edited = "Hallo\n\n-- \nAnna (heute im Urlaub)";
    assert_eq!(ensure(edited, Some(footer)), edited);
    // "--" without the blank counts as the user's separator too
    let dashes = "Hallo\n\n--\nAnna";
    assert_eq!(ensure(dashes, Some(footer)), dashes);
    // a quoted separator is no separator; the footer goes above the quote
    let reply = "Danke!\n\n> -- \n> Kunde";
    assert_eq!(ensure(reply, Some(footer)), "Danke!\n\n-- \nAnna Muster\nMusterwerkstatt Elektronik\n\n> -- \n> Kunde");
    let reply = "Danke!\n\nAm 18.12.2026 um 10:00 schrieb Kunde <k@example.com>:\n> Hallo,\n> -- \n> Kunde GmbH";
    assert_eq!(
        ensure(reply, Some(footer)),
        "Danke!\n\n-- \nAnna Muster\nMusterwerkstatt Elektronik\n\nAm 18.12.2026 um 10:00 schrieb Kunde <k@example.com>:\n> Hallo,\n> -- \n> Kunde GmbH"
    );
    // a forward: the original's own (unquoted) signature is someone else's
    let fwd = "Zur Info\n\n-------- Weitergeleitete Nachricht --------\nBetreff: X\nVon: k@example.com\n\nText\n-- \nKunde GmbH";
    assert_eq!(ensure(fwd, Some(footer)), format!("Zur Info\n\n-- \n{footer}\n\n-------- Weitergeleitete Nachricht --------\nBetreff: X\nVon: k@example.com\n\nText\n-- \nKunde GmbH"));
    // the compose window put it above the quote already: unchanged
    let composed = format!("Danke!\n\n-- \n{footer}\n\nAm 18.12.2026 schrieb Kunde:\n> Hallo");
    assert_eq!(ensure(&composed, Some(footer)), composed);
    // switched off or empty: the text as it is
    assert_eq!(ensure("Hallo", None), "Hallo");
    assert_eq!(ensure("Hallo", Some("  ")), "Hallo");
    assert_eq!(append("Hallo", Some(footer)).matches("-- \n").count(), 1);
}

#[test]
fn template_in_effect() {
    assert_eq!(Footer::default().template(), Some(DEFAULT));
    let own = Footer { text: Some("{{firma}}".into()), ..Default::default() };
    assert_eq!(own.template(), Some("{{firma}}"));
    assert_eq!(Footer { aktiv: false, ..own }.template(), None);
}

#[tokio::test]
async fn store_switch_off_and_limits() {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    let a = Actor::new("chef");
    assert_eq!(get(&db).await.unwrap(), Footer::default());
    db.execute_raw("INSERT INTO elager_firma (Gueltig_Ab, Name, Kleinunternehmer) VALUES ('2020-01-01', 'Musterwerkstatt Elektronik', 0)").await.unwrap();
    assert_eq!(rendered(&db, None).await.unwrap().as_deref(), Some("Musterwerkstatt Elektronik"));
    let f = save(&db, &a, Some("Gruß\r\n{{sachbearbeiter}}\n{{firma}}\n\n"), true).await.unwrap();
    assert_eq!((f.text.as_deref(), f.aktiv, f.geaendert_von.as_deref()), (Some("Gruß\n{{sachbearbeiter}}\n{{firma}}"), true, Some("chef")));
    assert_eq!(rendered(&db, Some(&anna())).await.unwrap().as_deref(), Some("Gruß\nAnna Muster\nMusterwerkstatt Elektronik"));
    assert_eq!(rendered(&db, None).await.unwrap().as_deref(), Some("Gruß\nMusterwerkstatt Elektronik"));
    // switched off: no footer at all, the text is kept
    let f = save(&db, &a, f.text.as_deref(), false).await.unwrap();
    assert!(!f.aktiv && f.text.is_some());
    assert_eq!(rendered(&db, Some(&anna())).await.unwrap(), None);
    // empty: back to the default
    let f = save(&db, &a, Some("  "), true).await.unwrap();
    assert_eq!(f.text, None);
    assert_eq!(f.template(), Some(DEFAULT));
    assert!(save(&db, &a, Some(&"x".repeat(MAX + 1)), true).await.unwrap_err().to_string().contains("höchstens"));
    assert!(save(&db, &a, Some("a\u{7}b"), true).await.unwrap_err().to_string().contains("Steuerzeichen"));
    assert_eq!(db.query("SELECT ID FROM elager_mail_vorlage", &[]).await.unwrap().len(), 1, "one row");
}
