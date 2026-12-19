// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Mail accounts: checks, choice of the account per purpose, saving on
//! SQLite. PostgreSQL and MariaDB run [`accounts`] from the company tests
//! (`sales_company_tests`, with `ELAGER_TEST_SALES_*_URL`).

use super::*;
use serde_json::json;

fn acc(id: i64, k: &str, zwecke: &[&str], standard: bool, aktiv: bool) -> MailAccount {
    MailAccount {
        id: Some(id),
        kurzname: k.into(),
        absender_email: format!("{k}@example.org"),
        zwecke: zwecke.iter().map(|z| z.to_string()).collect(),
        standard,
        aktiv,
        smtp_sicherheit: "starttls".into(),
        imap_sicherheit: "tls".into(),
        ..Default::default()
    }
}

#[test]
fn offers_fall_back_to_invoice_account() {
    let acc = |k: &str, z: &[&str], standard: bool, id: i64| MailAccount {
        id: Some(id),
        kurzname: k.into(),
        zwecke: z.iter().map(|s| s.to_string()).collect(),
        standard,
        aktiv: true,
        ..Default::default()
    };
    let mut list = vec![acc("haupt", &[], true, 1), acc("rechnung", &[RECHNUNGSVERSAND], false, 2)];
    assert_eq!(pick(&list, ANGEBOTE).unwrap().kurzname, "rechnung", "no account for offers: the invoice account");
    list.push(acc("angebot", &[ANGEBOTE], false, 3));
    assert_eq!(pick(&list, ANGEBOTE).unwrap().kurzname, "angebot");
    assert_eq!(pick(&list, RECHNUNGSVERSAND).unwrap().kurzname, "rechnung", "invoices never use the offer account");
    let only_default = vec![acc("haupt", &[], true, 1)];
    assert_eq!(pick(&only_default, ANGEBOTE).unwrap().kurzname, "haupt", "then the default account");
    assert!(pick(&[], ANGEBOTE).is_none(), "then the elager.ini");
}

#[test]
fn pick_by_purpose_then_default() {
    let list = vec![
        acc(1, "rechnung", &["eingangsrechnungen"], false, true),
        acc(2, "blacksmith", &[RECHNUNGSVERSAND, BESTELLUNGEN], false, true),
        acc(3, "haupt", &["allgemein"], true, true),
        acc(4, "alt", &[BESTELLUNGEN], false, false),
    ];
    assert_eq!(pick(&list, RECHNUNGSVERSAND).unwrap().kurzname, "blacksmith");
    assert_eq!(pick(&list, BESTELLUNGEN).unwrap().kurzname, "blacksmith", "the inactive one does not count");
    assert_eq!(pick(&list, "antworten").unwrap().kurzname, "haupt", "no account for the purpose: the default");
    // no default, no account for the purpose: None (the ini [Mail])
    let list = vec![acc(1, "rechnung", &["eingangsrechnungen"], false, true)];
    assert!(pick(&list, RECHNUNGSVERSAND).is_none());
    assert!(pick(&[], RECHNUNGSVERSAND).is_none());
    // an inactive default is no default
    let list = vec![acc(1, "x", &[], true, false)];
    assert!(pick(&list, RECHNUNGSVERSAND).is_none());
    // two accounts for a purpose: the default first, then the lowest ID
    let list = vec![acc(5, "b", &[BESTELLUNGEN], false, true), acc(2, "a", &[BESTELLUNGEN], false, true)];
    assert_eq!(pick(&list, BESTELLUNGEN).unwrap().kurzname, "a");
    let list = vec![acc(5, "b", &[BESTELLUNGEN], true, true), acc(2, "a", &[BESTELLUNGEN], false, true)];
    assert_eq!(pick(&list, BESTELLUNGEN).unwrap().kurzname, "b");
}

#[test]
fn apply_checks() {
    let mut a = acc(0, "", &[], false, true);
    let ok = json!({"kurzname": "blacksmith", "absender_email": "blacksmith@example.org", "absender_name": "Werkstatt", "smtp_server": "mail.example.org",
        "smtp_benutzer": "blacksmith@example.org", "imap_server": "mail.example.org", "ordner_gesendet": "Sent", "zwecke": ["bestellungen", "rechnungsversand"]});
    apply(&mut a, &ok).unwrap();
    assert_eq!(a.zwecke, [RECHNUNGSVERSAND, BESTELLUNGEN], "in the order of PURPOSES");
    assert_eq!(a.imap_user(), "blacksmith@example.org", "IMAP user from SMTP");
    // a password is never taken
    for k in ["passwort", "Passwort", "smtp_passwort", "password", "imap_password"] {
        let e = apply(&mut a.clone(), &json!({k: "geheim"})).unwrap_err().to_string();
        assert!(e.contains("elager.ini") && !e.contains("geheim"), "{k}: {e}");
    }
    let bad = |v: J| apply(&mut a.clone(), &v).unwrap_err().to_string();
    assert!(bad(json!({"kurzname": "mit space"})).contains("Kurzname"));
    assert!(bad(json!({"kurzname": "Mail.x"})).contains("Kurzname"));
    assert!(bad(json!({"kurzname": "ümlaut"})).contains("Kurzname"));
    assert!(bad(json!({"kurzname": "-x"})).contains("Kurzname"));
    assert!(bad(json!({"kurzname": "x".repeat(33)})).contains("höchstens"));
    assert!(bad(json!({"absender_email": "kein-at"})).contains("Absender"));
    assert!(bad(json!({"absender_email": "Name <a@example.org>"})).contains("Anzeigename"));
    assert!(bad(json!({"absender_name": "a\r\nBcc: x@example.com"})).contains("Anzeigename"));
    assert!(bad(json!({"smtp_sicherheit": "ssl3"})).contains("unbekannt"));
    assert!(bad(json!({"smtp_port": 70000})).contains("65535"));
    assert!(bad(json!({"smtp_port": "abc"})).contains("Portnummer"));
    assert!(bad(json!({"smtp_server": "smtp://mail.example.org"})).contains("Rechnername"));
    assert!(bad(json!({"smtp_server": null})).contains("lokale Relay"), "user without server");
    assert!(bad(json!({"smtp_sicherheit": "none"})).contains("verschlüsselt"), "login without TLS");
    assert!(bad(json!({"imap_sicherheit": "none"})).contains("IMAP nur verschlüsselt"));
    assert!(bad(json!({"imap_server": null})).contains("IMAP-Server"), "folders without IMAP server");
    assert!(bad(json!({"ordner_gesendet": "Sent\"x"})).contains("Ordnername"));
    assert!(bad(json!({"zwecke": ["werbung"]})).contains("Unbekannter Zweck"));
    assert!(bad(json!({"standard": true, "aktiv": false})).contains("inaktives"));
    assert!(bad(json!({"irgendwas": 1})).contains("Unbekanntes Feld"));
    // the read-only fields of the view come back from the GUI and are ignored
    let mut v = a.clone();
    apply(&mut v, &json!({"passwort_in_ini": true, "passwort_fehler": null, "ini_zeilen": [], "versand": {"configured": true}})).unwrap();
    // the local relay: no server, no user
    let mut r = acc(0, "relay", &[], false, true);
    apply(&mut r, &json!({"smtp_sicherheit": "none", "zwecke": "rechnungsversand, allgemein"})).unwrap();
    assert_eq!(r.zwecke, [RECHNUNGSVERSAND, "allgemein"]);
    // the owner (v45): an ID, "" or null clears it; the signature (v36) is ignored now
    let mut s = a.clone();
    apply(&mut s, &json!({"benutzer_id": 7, "zwecke": [], "standard": false, "signatur": "alt", "benutzer": "anna"})).unwrap();
    assert_eq!(s.benutzer_id, Some(7));
    apply(&mut s, &json!({"benutzer_id": ""})).unwrap();
    assert_eq!(s.benutzer_id, None);
    apply(&mut s, &json!({"benutzer_id": "3"})).unwrap();
    assert_eq!(s.benutzer_id, Some(3));
    apply(&mut s, &json!({"benutzer_id": null})).unwrap();
    assert_eq!(s.benutzer_id, None);
    assert!(bad(json!({"benutzer_id": "anna"})).contains("Benutzer-ID"));
    assert!(bad(json!({"benutzer_id": true})).contains("Benutzer"));
}

#[test]
fn connection_change() {
    let mut a = acc(1, "k", &[], false, true);
    a.smtp_server = Some("mail.example.org".into());
    assert!(connection_changed(None, &a), "new");
    let mut b = a.clone();
    b.bezeichnung = Some("anders".into());
    b.zwecke = vec![BESTELLUNGEN.into()];
    b.absender_name = Some("Name".into());
    b.ordner_gesendet = Some("Sent".into());
    assert!(!connection_changed(Some(&a), &b), "name, purposes, folders: no connection change");
    for f in [
        |x: &mut MailAccount| x.smtp_server = Some("evil.example.com".into()),
        |x: &mut MailAccount| x.smtp_port = Some(2525),
        |x: &mut MailAccount| x.smtp_benutzer = Some("u".into()),
        |x: &mut MailAccount| x.imap_server = Some("imap.example.com".into()),
        |x: &mut MailAccount| x.imap_sicherheit = "starttls".into(),
        |x: &mut MailAccount| x.kurzname = "anders".into(),
    ] {
        let mut c = a.clone();
        f(&mut c);
        assert!(connection_changed(Some(&a), &c), "{c:?}");
    }
    // the sender is the IMAP login only when there is an IMAP server
    let mut c = a.clone();
    c.absender_email = "neu@example.org".into();
    assert!(!connection_changed(Some(&a), &c), "no IMAP: the sender is no login");
    let mut i = a.clone();
    i.imap_server = Some("mail.example.org".into());
    let mut c = i.clone();
    c.absender_email = "neu@example.org".into();
    assert!(connection_changed(Some(&i), &c), "IMAP login follows the sender");
    // the short name in another case names the same ini section
    let mut c = a.clone();
    c.kurzname = "K".into();
    assert!(!connection_changed(Some(&a), &c));
}

/// Saving, uniqueness, default, guard and delete; runs on every backend.
pub(crate) async fn accounts(db: &Db) {
    let a = Actor::new("tester");
    db.execute_raw(&format!("DELETE FROM {TABLE}")).await.unwrap();
    assert!(list(db).await.unwrap().is_empty());
    let k1 = save(db, &a, &json!({"kurzname": "rechnung", "absender_email": "rechnung@example.org", "imap_server": "mail.example.org", "imap_benutzer": "rechnung@example.org", "ordner_eingang": "INBOX", "zwecke": ["eingangsrechnungen"]}), |_, _| Ok(()))
        .await
        .unwrap();
    assert!(!k1.standard && k1.aktiv, "the first one is not the default by itself");
    assert_eq!((k1.smtp_sicherheit.as_str(), k1.imap_sicherheit.as_str()), ("starttls", "tls"));
    let k2 = save(
        db,
        &a,
        &json!({"kurzname": "blacksmith", "absender_email": "blacksmith@example.org", "absender_name": "Schmiede", "smtp_server": "mail.example.org", "smtp_port": 465, "smtp_sicherheit": "tls", "smtp_benutzer": "blacksmith@example.org", "zwecke": ["rechnungsversand", "bestellungen"]}),
        |_, _| Ok(()),
    )
    .await
    .unwrap();
    assert!(!k2.standard);
    assert_eq!(k2.smtp_port, Some(465));
    // the short name is unique without regard to case
    let e = save(db, &a, &json!({"kurzname": "BlackSmith", "absender_email": "x@example.org"}), |_, _| Ok(())).await.unwrap_err().to_string();
    assert!(e.contains("schon"), "{e}");
    // the guard sees old and new and can refuse
    let e = save(db, &a, &json!({"id": k2.id, "smtp_server": "evil.example.com"}), |old, new| {
        assert_eq!(old.unwrap().smtp_server.as_deref(), Some("mail.example.org"));
        assert_eq!(new.smtp_server.as_deref(), Some("evil.example.com"));
        Err(conflict("nein"))
    })
    .await
    .unwrap_err()
    .to_string();
    assert_eq!(e, "nein");
    assert_eq!(get(db, k2.id.unwrap()).await.unwrap().smtp_server.as_deref(), Some("mail.example.org"), "nothing written");
    // another default clears the old one
    let k2 = save(db, &a, &json!({"id": k2.id, "standard": true}), |_, _| Ok(())).await.unwrap();
    let all = list(db).await.unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].kurzname, "blacksmith", "default first");
    assert!(!all[1].standard);
    assert_eq!(pick(&all, RECHNUNGSVERSAND).unwrap().id, k2.id);
    assert_eq!(pick(&all, "allgemein").unwrap().id, k2.id, "no account for it: the default");
    assert_eq!(pick(&all, "eingangsrechnungen").unwrap().id, k1.id);
    // a password is refused, the row has no column for it
    assert!(save(db, &a, &json!({"id": k1.id, "passwort": "x"}), |_, _| Ok(())).await.is_err());
    assert!(!db.schema().await.has_col(TABLE, "passwort"));
    // unknown id
    assert!(save(db, &a, &json!({"id": 999_999, "bezeichnung": "x"}), |_, _| Ok(())).await.is_err());
    delete(db, &a, k1.id.unwrap()).await.unwrap();
    assert!(delete(db, &a, k1.id.unwrap()).await.is_err());
    assert_eq!(list(db).await.unwrap().len(), 1);
    db.execute_raw(&format!("DELETE FROM {TABLE}")).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accounts_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    assert!(available(&*db.schema().await));
    accounts(&db).await;
}

/// A database opened read-only refuses changes with a clear message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn readonly_refused() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    drop(db);
    let url = format!("sqlite://{}", dir.path().join("test.sq3").display());
    let ro = Db::connect(crate::db::ConnectOptions { url, readonly: true, create: false }).await.unwrap();
    let e = save(&ro, &Actor::new("t"), &json!({"kurzname": "a", "absender_email": "a@example.org"}), |_, _| Ok(())).await.unwrap_err().to_string();
    assert!(e.contains("schreibgeschützt"), "{e}");
    assert!(list(&ro).await.unwrap().is_empty(), "reading works");
}

#[test]
fn project_folder_account_needs_imap() {
    let with_imap = |mut a: MailAccount| {
        a.imap_server = Some("imap.example.org".into());
        a
    };
    // no IMAP anywhere: no account, replies off
    let list = vec![acc(1, "haupt", &[], true, true), acc(2, "proj", &[PROJEKTE], false, true)];
    assert!(pick_imap(&list).is_none());
    assert!(!replies_enabled(&list));
    // the default account with IMAP serves when no purpose matches; replies stay off
    let list = vec![with_imap(acc(1, "haupt", &[], true, true)), acc(2, "proj", &[PROJEKTE], false, true)];
    assert_eq!(pick_imap(&list).unwrap().kurzname, "haupt");
    assert!(!replies_enabled(&list));
    // projekte before antworten before allgemein; inactive accounts do not count
    let list = vec![
        with_imap(acc(1, "haupt", &[], true, true)),
        with_imap(acc(2, "allg", &[ALLGEMEIN], false, true)),
        with_imap(acc(3, "antw", &[ANTWORTEN], false, true)),
        with_imap(acc(4, "alt", &[PROJEKTE], false, false)),
    ];
    assert_eq!(pick_imap(&list).unwrap().kurzname, "antw");
    assert!(replies_enabled(&list));
    let mut list = list;
    list.push(with_imap(acc(5, "proj", &[PROJEKTE], false, true)));
    assert_eq!(pick_imap(&list).unwrap().kurzname, "proj");
    assert_eq!(parse_purposes("projekte, antworten"), [ANTWORTEN, PROJEKTE], "known purpose, in the order of PURPOSES");
}

/// The personal mailbox (v45): only the active account linked to the user;
/// the purpose choice of the company accounts stays as it was.
#[test]
fn personal_mailbox_before_the_purpose() {
    let mut anna = acc(3, "anna", &[], false, true);
    anna.benutzer_id = Some(7);
    let all = vec![acc(1, "rechnung", &[RECHNUNGSVERSAND], false, true), anna.clone()];
    assert_eq!(personal(&all, 7).map(|a| a.kurzname.as_str()), Some("anna"));
    assert!(personal(&all, 8).is_none());
    assert_eq!(pick(&all, RECHNUNGSVERSAND).unwrap().kurzname, "rechnung", "the purpose choice is unchanged");
    let off = vec![MailAccount { aktiv: false, ..anna }];
    assert!(personal(&off, 7).is_none(), "an inactive mailbox: the purpose choice");
}

/// A personal mailbox serves only its owner: never chosen for a purpose, as
/// the default, for project folders, replies or the fetches – even when an
/// older version stored purposes or the default flag on it – and saving
/// one with purposes or as default is refused.
#[test]
fn personal_mailbox_serves_only_its_owner() {
    let mut anna = acc(3, "anna", &[RECHNUNGSVERSAND, ANTWORTEN, PROJEKTE, crate::incomingmail::PURPOSE], true, true);
    anna.benutzer_id = Some(7);
    anna.imap_server = Some("imap.example.org".into());
    let only = vec![anna.clone()];
    assert!(pick(&only, RECHNUNGSVERSAND).is_none(), "not by purpose");
    assert!(pick(&only, BESTELLUNGEN).is_none(), "not as the default");
    assert!(pick_imap(&only).is_none());
    assert!(!replies_enabled(&only));
    let mut company = acc(1, "rechnung", &[RECHNUNGSVERSAND], false, true);
    company.imap_server = Some("imap.example.org".into());
    let all = vec![anna.clone(), company];
    assert_eq!(pick(&all, RECHNUNGSVERSAND).unwrap().kurzname, "rechnung");
    assert_eq!(pick(&all, ANGEBOTE).unwrap().kurzname, "rechnung", "the fallback of offers neither");
    assert!(crate::incomingmail::account_of(&[anna.clone()]).is_none());
    // saving: no purposes, not the default
    let mut a = acc(3, "anna", &[], false, true);
    a.benutzer_id = Some(7);
    let e = apply(&mut a.clone(), &json!({"zwecke": [RECHNUNGSVERSAND]})).unwrap_err().to_string();
    assert!(e.contains("persönliches Postfach dient nur seinem Besitzer"), "{e}");
    let e = apply(&mut a.clone(), &json!({"standard": true})).unwrap_err().to_string();
    assert!(e.contains("nicht Standardkonto"), "{e}");
    let mut c = acc(1, "rechnung", &[RECHNUNGSVERSAND], true, true);
    let e = apply(&mut c, &json!({"benutzer_id": 7})).unwrap_err().to_string();
    assert!(e.contains("keine Zwecke") && e.contains("Standardkonto"), "made personal with purposes and default: {e}");
    apply(&mut a, &json!({"bezeichnung": "Anna"})).unwrap();
}

/// Owner of an account (v45): an existing user, at most one account each.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_unique_and_existing() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    let a = Actor::new("tester");
    assert!(has_owner(&*db.schema().await));
    let h = crate::auth::hash_password("geheim123").unwrap();
    let u = crate::auth::create_user(&db, &a, &crate::auth::NewUser { name: "anna".into(), rolle: Some(json!("admin")), ..Default::default() }, h).await.unwrap();
    let k = save(&db, &a, &json!({"kurzname": "anna", "absender_email": "anna@example.org", "benutzer_id": u.id}), |_, _| Ok(())).await.unwrap();
    assert_eq!(k.benutzer_id, Some(u.id));
    let e = save(&db, &a, &json!({"kurzname": "anna2", "absender_email": "a2@example.org", "benutzer_id": u.id}), |_, _| Ok(())).await.unwrap_err().to_string();
    assert!(e.contains("schon ein persönliches Postfach"), "{e}");
    let e = save(&db, &a, &json!({"kurzname": "geist", "absender_email": "g@example.org", "benutzer_id": 9999}), |_, _| Ok(())).await.unwrap_err().to_string();
    assert!(e.contains("nicht gefunden"), "{e}");
    // cleared again: a company account
    let k = save(&db, &a, &json!({"id": k.id, "benutzer_id": null}), |_, _| Ok(())).await.unwrap();
    assert_eq!(k.benutzer_id, None);
}
