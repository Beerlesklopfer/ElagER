// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The clerk of a document (v45) on SQLite: the header line, placeholders,
//! Reply-To, the append-only snapshot and the upgrade from v44 with the
//! signature taken over as footer. Invented data.

use super::*;
use crate::auth::{create_user, hash_password, update_profile, NewUser, ProfilePatch};
use crate::db::test_db;
use crate::domain::Actor;

fn anna() -> Clerk {
    Clerk {
        benutzer_id: Some(1),
        benutzer: Some("anna".into()),
        name: "Anna Muster".into(),
        funktion: Some("Inhaberin".into()),
        telefon: Some("0123 456789".into()),
        email: Some("anna@example.org".into()),
    }
}

#[test]
fn header_line_leaves_out_empty_parts() {
    assert_eq!(line(&anna()), "Anna Muster, Inhaberin, Tel. 0123 456789, E-Mail anna@example.org");
    let only = Clerk { name: "Anna Muster".into(), telefon: Some("  ".into()), ..Default::default() };
    assert_eq!(line(&only), "Anna Muster");
    let c = contact(&only);
    assert_eq!((c.name.as_str(), c.telefon.as_str(), c.email.as_str()), ("Anna Muster", "", ""));
}

#[test]
fn placeholders_and_empty_lines() {
    let v = values(Some(&anna()));
    assert_eq!(v.iter().map(|(k, _)| *k).collect::<Vec<_>>(), PLACEHOLDERS.iter().map(|(k, _)| *k).collect::<Vec<_>>());
    assert!(values(None).iter().all(|(_, v)| v.is_empty()));
    let t = "Hallo,\n{{sachbearbeiter}}\nTel. {{sachbearbeiter_telefon}}\n{{firma}} {{sachbearbeiter_email}}\n";
    let no_phone = Clerk { telefon: None, ..anna() };
    // the phone line goes; a line with another placeholder stays as written
    assert_eq!(drop_empty_lines(t, Some(&no_phone)), "Hallo,\n{{sachbearbeiter}}\n{{firma}} {{sachbearbeiter_email}}\n");
    assert_eq!(drop_empty_lines(t, None), "Hallo,\n{{firma}} {{sachbearbeiter_email}}\n");
    assert_eq!(drop_empty_lines(t, Some(&anna())), t);
}

#[test]
fn reply_to_only_when_it_differs() {
    let sender: Mailbox = "Werkstatt <rechnung@example.org>".parse().unwrap();
    let r = reply_to(Some(&anna()), &sender).unwrap();
    assert_eq!(r.to_string(), "Anna Muster <anna@example.org>");
    let same = Clerk { email: Some("RECHNUNG@example.org".into()), ..anna() };
    assert!(reply_to(Some(&same), &sender).is_none(), "the sending address itself");
    assert!(reply_to(Some(&Clerk { email: None, ..anna() }), &sender).is_none());
    assert!(reply_to(Some(&Clerk { email: Some("keine adresse".into()), ..anna() }), &sender).is_none());
    assert!(reply_to(None, &sender).is_none());
}

async fn user_with_profile(db: &Db, name: &str, display: &str) -> i64 {
    let h = hash_password("geheim123").unwrap();
    let u = create_user(db, &Actor::new("t"), &NewUser { name: name.into(), rolle: Some(serde_json::json!("admin")), ..Default::default() }, h).await.unwrap();
    let p = ProfilePatch {
        anzeigename: Some(Some(display.into())),
        funktion: Some(Some("Inhaberin".into())),
        telefon: Some(Some("0123 456789".into())),
        email: Some(Some("anna@example.org".into())),
    };
    update_profile(db, &Actor::new(name), u.id, &p).await.unwrap();
    u.id
}

/// The snapshot is written once, then kept: a profile change, a second
/// keep by someone else and direct UPDATE/DELETE leave it as it was.
#[tokio::test]
async fn snapshot_is_written_once_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    assert!(available(&*db.schema().await) && has_profile(&*db.schema().await));
    let uid = user_with_profile(&db, "anna", "Anna Muster").await;
    user_with_profile(&db, "bernd", "Bernd Beispiel").await;
    // a user without display name is no clerk
    let h = hash_password("geheim123").unwrap();
    create_user(&db, &Actor::new("t"), &NewUser { name: "ohne".into(), rolle: Some(serde_json::json!("admin")), ..Default::default() }, h).await.unwrap();
    assert!(of_user(&db, "ohne").await.unwrap().is_none());
    assert!(current(&db, "ohne", "bestellung", 7).await.unwrap().is_none());
    assert!(get(&db, "bestellung", 7).await.unwrap().is_none(), "nothing stored for nobody");

    assert_eq!(current(&db, "ANNA", "bestellung", 7).await.unwrap().unwrap().name, "Anna Muster", "login names case-insensitive");
    assert!(get(&db, "bestellung", 7).await.unwrap().is_none(), "current stores nothing");
    let anna = current(&db, "anna", "bestellung", 7).await.unwrap().unwrap();
    let c = keep(&db, "bestellung", 7, &anna).await.unwrap();
    assert_eq!((c.name.as_str(), c.benutzer_id, c.benutzer.as_deref()), ("Anna Muster", Some(uid), Some("anna")));
    // someone else sends it again: the stored clerk stays
    let bernd = of_user(&db, "bernd").await.unwrap().unwrap();
    assert_eq!(keep(&db, "bestellung", 7, &bernd).await.unwrap().name, "Anna Muster");
    assert_eq!(current(&db, "bernd", "bestellung", 7).await.unwrap().unwrap().name, "Anna Muster");
    // the profile changes, the document does not
    update_profile(&db, &Actor::new("anna"), uid, &ProfilePatch { anzeigename: Some(Some("Anna Neu".into())), telefon: Some(None), ..Default::default() }).await.unwrap();
    assert_eq!(of_user(&db, "anna").await.unwrap().unwrap().telefon, None);
    let kept = get(&db, "bestellung", 7).await.unwrap().unwrap();
    assert_eq!((kept.name.as_str(), kept.telefon.as_deref()), ("Anna Muster", Some("0123 456789")));
    // append-only by trigger
    let e = db.execute_raw("UPDATE elager_beleg_bearbeiter SET Name = 'Jemand' WHERE Beleg = 'bestellung'").await.unwrap_err().to_string();
    assert!(e.contains("unveränderlich"), "{e}");
    let e = db.execute_raw("DELETE FROM elager_beleg_bearbeiter").await.unwrap_err().to_string();
    assert!(e.contains("unveränderlich"), "{e}");
    // one per document, unknown kinds refused
    let e = db.execute_raw("INSERT INTO elager_beleg_bearbeiter (Beleg, Beleg_ID, Name) VALUES ('bestellung', 7, 'Doppelt')").await.unwrap_err().to_string();
    assert!(e.to_lowercase().contains("unique"), "{e}");
    assert!(get(&db, "lieferschein", 7).await.unwrap_err().to_string().contains("Belegart"));
    assert!(db.execute_raw("INSERT INTO elager_beleg_bearbeiter (Beleg, Beleg_ID, Name) VALUES ('lieferschein', 1, 'X')").await.is_err());
}

/// A v44 database is raised to v45: the profile columns, the owner of a
/// mail account, the account in the send logs, both tables and their
/// triggers; the signature of the first account that has one becomes the
/// footer, once – a later deleted or changed footer is never overwritten.
#[tokio::test]
async fn upgrade_v44_to_v45_takes_over_the_signature() {
    use crate::db::ddl;
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    let trig = db
        .query("SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name IN ('elager_beleg_bearbeiter', 'elager_mail_vorlage')", &[])
        .await
        .unwrap();
    assert!(trig.len() >= 5, "stamp and lock triggers: {trig:?}");
    let mut back: Vec<String> = trig.iter().map(|r| format!("DROP TRIGGER {}", r.text("name").unwrap())).collect();
    back.extend(["DROP TABLE elager_beleg_bearbeiter".to_string(), "DROP TABLE elager_mail_vorlage".to_string(), "DROP INDEX elager_mailkonto_benutzer_ux".to_string()]);
    for (col, _) in crate::db::ddl_sender::USER_COLS {
        back.push(format!("ALTER TABLE elager_benutzer DROP COLUMN {col}"));
    }
    back.push("ALTER TABLE elager_mailkonto DROP COLUMN Benutzer_ID".into());
    for t in crate::db::ddl_sender::SEND_LOGS {
        back.push(format!("ALTER TABLE {t} DROP COLUMN Konto"));
    }
    back.push(format!("DELETE FROM elager_meta WHERE name = '{}'", crate::db::ddl_sender::FOOTER_MIGRATED));
    back.push("UPDATE elager_meta SET val = 44 WHERE name = 'ddl_version'".into());
    db.execute_raw(&back.join(";\n")).await.unwrap();
    // three accounts of v36: the first without signature, then two with one
    db.execute_raw(
        "INSERT INTO elager_mailkonto (ID, Kurzname, Absender_Email, Smtp_Sicherheit, Imap_Sicherheit, Zwecke, Standard, Aktiv, Signatur) VALUES \
         (1, 'leer', 'a@example.org', 'tls', 'tls', '', 0, 1, '  '), \
         (2, 'rechnung', 'r@example.org', 'tls', 'tls', '', 0, 1, 'Viele Grüße\n{{firma}}'), \
         (3, 'einkauf', 'e@example.org', 'tls', 'tls', '', 0, 1, 'Einkauf')",
    )
    .await
    .unwrap();
    db.reload_schema().await.unwrap();
    let s = db.schema().await.clone();
    assert!(!available(&s) && !has_profile(&s) && !crate::domain::mail_footer::available(&s) && !crate::domain::mail_accounts::has_owner(&s));
    // before v45 everything reads as nothing
    assert!(of_user(&db, "anna").await.unwrap().is_none());
    assert_eq!(crate::domain::mail_footer::get(&db).await.unwrap(), crate::domain::mail_footer::Footer::default());

    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(44));
    let s = db.schema().await.clone();
    assert!(available(&s) && has_profile(&s) && crate::domain::mail_footer::available(&s) && crate::domain::mail_accounts::has_owner(&s));
    for t in crate::db::ddl_sender::SEND_LOGS {
        assert!(s.has_col(t, "konto"), "{t}");
    }
    let n = db
        .query("SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name IN ('elager_beleg_bearbeiter', 'elager_mail_vorlage')", &[])
        .await
        .unwrap()
        .len();
    assert_eq!(n, trig.len());
    let f = crate::domain::mail_footer::get(&db).await.unwrap();
    assert_eq!((f.text.as_deref(), f.aktiv, f.geaendert_von.as_deref()), (Some("Viele Grüße\n{{firma}}"), true, Some("Upgrade v45")));
    // idempotent; a changed footer stays on a later upgrade
    let a = Actor::new("chef");
    crate::domain::mail_footer::save(&db, &a, Some("Neu"), true).await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), None);
    db.execute_raw("UPDATE elager_meta SET val = 44 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(44));
    assert_eq!(crate::domain::mail_footer::get(&db).await.unwrap().text.as_deref(), Some("Neu"));
    // the footer row deleted: the marker keeps the signature from coming back (the default applies)
    db.execute_raw("DELETE FROM elager_mail_vorlage").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 44 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(crate::domain::mail_footer::get(&db).await.unwrap(), crate::domain::mail_footer::Footer::default());
    // a user's personal mailbox: at most one per user
    db.execute_raw("UPDATE elager_mailkonto SET Benutzer_ID = 5 WHERE ID = 2").await.unwrap();
    assert!(db.execute_raw("UPDATE elager_mailkonto SET Benutzer_ID = 5 WHERE ID = 3").await.is_err());
}

/// The own e-mail of a profile: the own mailbox's address or a domain of the
/// business (company e-mail, company mailboxes); a personal mailbox's domain
/// is no business domain. `checked_reply_to` drops anything else with a note.
#[tokio::test]
async fn own_email_only_own_mailbox_or_business_domain() {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw("INSERT INTO elager_firma (Gueltig_Ab, Name, Email, Kleinunternehmer) VALUES ('2020-01-01', 'Musterwerkstatt', 'buero@example.org', 1)").await.unwrap();
    db.execute_raw(
        "INSERT INTO elager_mailkonto (Kurzname, Absender_Email, Zwecke, Aktiv, Benutzer_ID) VALUES \
         ('info', 'info@werkstatt.example', '', 1, NULL), ('anna', 'anna@post.example', '', 1, 1), ('bernd', 'bernd@web.example', '', 1, 2)",
    )
    .await
    .unwrap();
    db.reload_schema().await.unwrap();
    for (user, email, ok) in [
        (Some(1), "anna@post.example", true),
        (Some(1), " Anna@Post.Example ", true),
        (Some(2), "anna@post.example", false),
        (None, "anna@post.example", false),
        (Some(2), "bernd@example.org", true),
        (Some(2), "bernd@EXAMPLE.org", true),
        (Some(2), "bernd@werkstatt.example", true),
        (Some(1), "anna@web.example", false),
        (Some(1), "anna@fremd.example", false),
        (Some(1), "", true),
    ] {
        assert_eq!(email_allowed(&db, user, email).await.unwrap(), ok, "{user:?} {email}");
    }
    let sender = crate::mail::mailbox("Musterwerkstatt <info@werkstatt.example>").unwrap();
    let foreign = Clerk { email: Some("anna@fremd.example".into()), ..anna() };
    let (r, note) = checked_reply_to(&db, Some(&foreign), &sender).await.unwrap();
    assert!(r.is_none() && note.as_deref().is_some_and(|n| n.contains("Ohne Antwortadresse") && n.contains("anna@fremd.example")), "{note:?}");
    let own = Clerk { email: Some("anna@post.example".into()), ..anna() };
    let (r, note) = checked_reply_to(&db, Some(&own), &sender).await.unwrap();
    assert_eq!((r.map(|m| m.email.to_string()), note), (Some("anna@post.example".into()), None));
    // the sending address itself: no Reply-To and no note
    let same = Clerk { email: Some("info@werkstatt.example".into()), ..anna() };
    assert_eq!(checked_reply_to(&db, Some(&same), &sender).await.unwrap(), (None, None));
}
