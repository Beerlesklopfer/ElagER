// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Chart administration (J7, v48) on SQLite and – through
//! `invoice::tests::server_suite` – on PostgreSQL and MariaDB: renaming
//! changes no booking, own accounts (number length, duplicates), deactivate
//! and delete rules, the mapping refuses inactive and misfitting accounts, the
//! type of a booked account only with confirmation, the template sync keeps
//! the user's changes, the CSV round trip and the import preview, the audit
//! log; on SQLite also the upgrade that moves "(Steuerberater prüft)" into
//! the flag and the rights of the routes. Invented data.

use super::*;
use crate::domain::ledger::{self, AccountFilter, ManualInput};
use crate::domain::sales_company;
use rust_decimal::Decimal;
use std::str::FromStr;

fn actor() -> Actor {
    Actor::new("test")
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap()
}

async fn acc(db: &Db, konto: &str) -> Account {
    get(db, find(db, Some("SKR03"), konto).await.unwrap()).await.unwrap()
}

/// A free SKR03 number of class 4 (the server suites share one database).
async fn free_number(db: &Db) -> String {
    for n in 4940..4999 {
        let k = n.to_string();
        if find(db, Some("SKR03"), &k).await.is_err() {
            return k;
        }
    }
    panic!("no free number")
}

/// A template account of SKR03 (origin `herkunft`) without mapping and bookings, not in `not`.
async fn plain_template_account(db: &Db, herkunft: &str, not: &[&str]) -> Account {
    let f = AccountFilter { kontenrahmen: Some("SKR03".into()), herkunft: Some(herkunft.into()), bebucht: Some(false), aktiv: Some(true), ..Default::default() };
    ledger::accounts(db, &f)
        .await
        .unwrap()
        .into_iter()
        .find(|a| a.buchungsfaelle.is_empty() && a.vorlage && a.geaendert.is_empty() && !not.contains(&a.konto.as_str()))
        .expect("an unmapped template account")
}

fn deposit(betrag: &str) -> ManualInput {
    ManualInput {
        vorlage: Some("privateinlage".into()),
        belegdatum: Some(crate::domain::today()),
        betrag: Some(Decimal::from_str(betrag).unwrap()),
        text: Some("Einlage Kontenrahmen-Test".into()),
        ..Default::default()
    }
}

fn upd() -> AccountUpdate {
    AccountUpdate::default()
}

/// Everything on one database whose company data (SKR03) exists.
pub(crate) async fn suite(db: &Db) {
    let a = actor();
    let audit0 = count(db, "SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_konto'").await;

    // the flag is its own column: 1890 without the suffix, flagged, filterable
    let pe = acc(db, "1890").await;
    assert_eq!(pe.bezeichnung.as_deref(), Some("Privateinlagen"), "{pe:?}");
    assert!(pe.stb_pruefen && pe.vorlage && pe.aktiv && pe.buchungsfaelle == vec!["privateinlage".to_string()], "{pe:?}");
    let flagged = ledger::accounts(db, &AccountFilter { kontenrahmen: Some("SKR03".into()), stb_pruefen: Some(true), ..Default::default() }).await.unwrap();
    assert!(flagged.iter().any(|x| x.konto == "1890") && flagged.iter().all(|x| x.stb_pruefen));

    // a booking on 1890, then rename: the journal rows stay as they were
    let b = ledger::post_manual(db, &a, &deposit("12.34")).await.unwrap();
    let journal = "SELECT ID, Soll_Konto, Haben_Konto, Betrag, Text, AendDatum FROM elager_buchung ORDER BY ID";
    let journal_before = db.query(journal, &[]).await.unwrap();
    let pe = update(db, &a, pe.id, &AccountUpdate { bezeichnung: Some(Some("Privateinlagen Inhaber".into())), ..upd() }).await.unwrap();
    assert_eq!(pe.bezeichnung.as_deref(), Some("Privateinlagen Inhaber"));
    assert!(pe.bebucht && pe.geaendert.contains(&"bezeichnung".to_string()), "{pe:?}");
    let journal_after = db.query(journal, &[]).await.unwrap();
    assert_eq!(format!("{journal_before:?}"), format!("{journal_after:?}"), "renaming never touches a booking");
    let sheet = ledger::account_sheet(db, &ledger::SheetFilter { konto: "1890".into(), kontenrahmen: Some("SKR03".into()), adr_id: None, von: None, bis: None }).await.unwrap();
    assert_eq!(sheet.bezeichnung.as_deref(), Some("Privateinlagen Inhaber"));
    // the reports still work
    crate::domain::euer::report(db, &crate::domain::euer::Filter::default()).await.unwrap();
    crate::domain::datev::summary(db, &a, None, None).await.unwrap();
    assert!(update(db, &a, pe.id, &AccountUpdate { bezeichnung: Some(Some("  ".into())), ..upd() }).await.is_err(), "empty");
    assert!(update(db, &a, pe.id, &upd()).await.is_err(), "nothing to change");

    // the type of a booked account only with confirmation; a mapped one keeps a fitting type
    let e = update(db, &a, pe.id, &AccountUpdate { typ: Some(Some("aufwand".into())), ..upd() }).await.unwrap_err().to_string();
    assert!(e.contains("Buchungen") && e.contains("typ_bestaetigt"), "{e}");
    let e = update(db, &a, pe.id, &AccountUpdate { typ: Some(Some("aufwand".into())), typ_bestaetigt: true, ..upd() }).await.unwrap_err().to_string();
    assert!(e.contains("privateinlage"), "mapping: {e}");

    // deactivate: refused while mapped; a plain template account can, then no manual booking on it
    let e = set_active(db, &a, pe.id, false).await.unwrap_err().to_string();
    assert!(e.contains("Buchungsfall privateinlage"), "{e}");
    let t = plain_template_account(db, "gnucash", &[]).await;
    let off = set_active(db, &a, t.id, false).await.unwrap();
    assert!(!off.aktiv);
    let inactive = ledger::accounts(db, &AccountFilter { kontenrahmen: Some("SKR03".into()), aktiv: Some(false), ..Default::default() }).await.unwrap();
    assert!(inactive.iter().any(|x| x.konto == t.konto));
    let free = ManualInput { vorlage: Some("frei".into()), soll: Some(t.konto.clone()), haben: Some("1200".into()), ..deposit("1.00") };
    let e = ledger::post_manual(db, &a, &free).await.unwrap_err().to_string();
    assert!(e.contains("deaktiviert"), "{e}");
    // nor in a mapping
    let e = sales_company::set_account(db, &a, "SKR03", "werkzeug", Some(&t.konto), None).await.unwrap_err().to_string();
    assert!(e.contains("deaktiviert"), "{e}");
    // a template account is never deleted
    let e = delete(db, &a, t.id).await.unwrap_err().to_string();
    assert!(e.contains("Vorlage"), "{e}");
    set_active(db, &a, t.id, true).await.unwrap();

    // own account: length of the chart, no duplicate, origin eigen, class
    let k = free_number(db).await;
    let mk = |konto: &str| NewAccount { kontenrahmen: Some("SKR03".into()), konto: konto.into(), bezeichnung: "Messe- und Ausstellungskosten".into(), typ: Some("aufwand".into()), ..Default::default() };
    let e = create(db, &a, &mk("49001")).await.unwrap_err().to_string();
    assert!(e.contains("4 Stellen"), "{e}");
    assert!(create(db, &a, &mk("0000")).await.is_err());
    assert!(create(db, &a, &mk("4910")).await.unwrap_err().to_string().contains("schon"), "duplicate");
    let own = create(db, &a, &mk(&k)).await.unwrap();
    assert_eq!((own.quelle.as_deref(), own.klasse, own.aktiv, own.vorlage, own.bebucht), (Some(OWN), Some(4), true, false, false));
    let own_list = ledger::accounts(db, &AccountFilter { kontenrahmen: Some("SKR03".into()), herkunft: Some("eigen".into()), ..Default::default() }).await.unwrap();
    assert!(own_list.iter().any(|x| x.konto == k));

    // mapping: a fitting active account is fine, a misfitting type is refused
    let e = sales_company::set_account(db, &a, "SKR03", "porto", Some("1890"), None).await.unwrap_err().to_string();
    assert!(e.contains("Typ passiv") && e.contains("aufwand"), "{e}");
    sales_company::set_account(db, &a, "SKR03", "porto", Some(&k), None).await.unwrap();
    assert_eq!(acc(db, &k).await.buchungsfaelle, vec!["porto".to_string()]);
    let e = delete(db, &a, own.id).await.unwrap_err().to_string();
    assert!(e.contains("Buchungsfall porto"), "{e}");
    sales_company::set_account(db, &a, "SKR03", "porto", Some("4910"), None).await.unwrap();

    // a booked own account is never deleted; an unbooked one is
    let k2 = {
        let x = free_number(db).await;
        assert_ne!(x, k);
        x
    };
    let own2 = create(db, &a, &mk(&k2)).await.unwrap();
    let bk = ManualInput { vorlage: Some("frei".into()), soll: Some(k.clone()), haben: Some("1200".into()), ..deposit("2.00") };
    let booked = ledger::post_manual(db, &a, &bk).await.unwrap();
    let e = delete(db, &a, own.id).await.unwrap_err().to_string();
    assert!(e.contains("Buchungen"), "{e}");
    delete(db, &a, own2.id).await.unwrap();
    assert!(find(db, Some("SKR03"), &k2).await.is_err());
    // deactivated, the booked account stays in the reports; its booking can still be reversed
    set_active(db, &a, own.id, false).await.unwrap();
    let tb = ledger::trial_balance(db, None, None).await.unwrap();
    assert!(format!("{tb:?}").contains(&format!("\"{k}\"")), "trial balance keeps the deactivated account");
    ledger::cancel_manual(db, &a, booked.id, None, None).await.unwrap();
    set_active(db, &a, own.id, true).await.unwrap();

    // template sync: a field the template changed and the user did not follows it,
    // the user's own value stays, a missing template account comes back
    let t2 = plain_template_account(db, "gnucash", &[&t.konto]).await;
    db.execute_raw(&format!("UPDATE elager_konto SET Bezeichnung = 'Alter Vorlagenname', Vorlage_Bezeichnung = 'Alter Vorlagenname', Vorlage_Stand = 1 WHERE ID = {}", t.id))
        .await
        .unwrap();
    update(db, &a, t2.id, &AccountUpdate { bezeichnung: Some(Some("Meine eigene Bezeichnung".into())), ..upd() }).await.unwrap();
    let gone = plain_template_account(db, "scka", &[&t.konto, &t2.konto]).await;
    db.execute_raw(&format!("DELETE FROM elager_konto WHERE ID = {}", gone.id)).await.unwrap();
    // a template whose type of 1890 changed (the row still has the old template type)
    db.execute_raw("UPDATE elager_konto SET Typ = 'aktiv', Vorlage_Typ = 'aktiv', Vorlage_Stand = 1 WHERE Kontenrahmen = 'SKR03' AND Konto = '1890'").await.unwrap();
    let rows_before = count(db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03'").await;
    let pv = sync(db, &a, &SyncOptions { kontenrahmen: Some("SKR03".into()), ..Default::default() }).await.unwrap();
    assert!(!pv.angewendet);
    assert!(pv.neu.iter().any(|r| r.konto == gone.konto), "{:?}", pv.neu);
    assert!(pv.aktualisiert.iter().any(|f| f.konto == t.konto && f.feld == "bezeichnung" && f.neu == t.bezeichnung), "{:?}", pv.aktualisiert);
    assert!(pv.behalten.iter().any(|f| f.konto == t2.konto && f.wert.as_deref() == Some("Meine eigene Bezeichnung")), "{:?}", pv.behalten);
    assert!(pv.behalten.iter().any(|f| f.konto == "1890" && f.feld == "bezeichnung"), "the renamed 1890 stays: {:?}", pv.behalten);
    assert!(pv.typ_bebucht.iter().any(|f| f.konto == "1890" && f.neu.as_deref() == Some("passiv")), "{:?}", pv.typ_bebucht);
    assert_eq!(count(db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03'").await, rows_before, "the preview changes nothing");
    assert_eq!(acc(db, &t.konto).await.bezeichnung.as_deref(), Some("Alter Vorlagenname"));
    let done = sync(db, &a, &SyncOptions { kontenrahmen: Some("SKR03".into()), anwenden: true, ..Default::default() }).await.unwrap();
    assert!(done.angewendet && done.neu.len() == pv.neu.len());
    assert_eq!(acc(db, &t.konto).await.bezeichnung, t.bezeichnung);
    assert_eq!(acc(db, &t2.konto).await.bezeichnung.as_deref(), Some("Meine eigene Bezeichnung"));
    assert_eq!(acc(db, &gone.konto).await.bezeichnung, gone.bezeichnung);
    let pe = acc(db, "1890").await;
    assert_eq!((pe.typ.as_deref(), pe.bezeichnung.as_deref()), (Some("aktiv"), Some("Privateinlagen Inhaber")), "booked type and own name stay");
    // a second preview: nothing new, nothing to update but the pending type
    let again = sync(db, &a, &SyncOptions { kontenrahmen: Some("SKR03".into()), ..Default::default() }).await.unwrap();
    assert!(again.neu.is_empty() && again.aktualisiert.is_empty(), "{:?}", again.aktualisiert);
    assert_eq!(again.typ_bebucht.len(), 1, "{:?}", again.typ_bebucht);
    // with confirmation the booked type follows the template; uebernehmen takes the template's name
    let o = SyncOptions { kontenrahmen: Some("SKR03".into()), anwenden: true, typ_bestaetigt: true, uebernehmen: vec![t2.konto.clone()] };
    sync(db, &a, &o).await.unwrap();
    assert_eq!(acc(db, "1890").await.typ.as_deref(), Some("passiv"));
    assert_eq!(acc(db, &t2.konto).await.bezeichnung, t2.bezeichnung);
    assert!(sync(db, &a, &SyncOptions { kontenrahmen: Some("EIGEN1".into()), ..Default::default() }).await.is_err(), "no template");

    // CSV: the export reads back unchanged
    let (chart, csv) = export_csv(db, Some("SKR03")).await.unwrap();
    assert_eq!(chart, "SKR03");
    assert!(csv.lines().any(|l| l == CSV_HEADER));
    let line_1890 = csv.lines().find(|l| l.starts_with("SKR03;1890;")).unwrap_or("").to_string();
    assert_eq!(line_1890, "SKR03;1890;Privateinlagen Inhaber;passiv;1;;elager;1;1");
    let rep = import_csv(db, &a, &csv, &ImportOptions::default()).await.unwrap();
    assert!(rep.dry_run && rep.neu.is_empty() && rep.geaendert.is_empty() && rep.typ_bebucht.is_empty() && rep.abgelehnt.is_empty(), "{rep:?}");
    assert_eq!(rep.unveraendert as i64, count(db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR03'").await);
    // a changed file: preview first, a type against the mapping and a too long number refused
    let had_4939 = find(db, Some("SKR03"), "4939").await.is_ok();
    let changed: String = csv
        .lines()
        .map(|l| {
            if l.starts_with("SKR03;1890;") {
                l.replace(";passiv;", ";aktiv;").replace("Privateinlagen Inhaber", "Einlagen")
            } else if l.starts_with(&format!("SKR03;{k};")) {
                l.replace("Messe- und Ausstellungskosten", "Messekosten")
            } else {
                l.to_string()
            }
        })
        .chain(["SKR03;99999;Zu lang;aufwand;9;;eigen;0;1".to_string(), "SKR03;4939;\"Werbung; Messen\";aufwand;4;;eigen;0;1".to_string()])
        .collect::<Vec<_>>()
        .join("\n");
    let pv = import_csv(db, &a, &changed, &ImportOptions::default()).await.unwrap();
    assert!(pv.geaendert.iter().any(|f| f.konto == "1890" && f.feld == "bezeichnung"), "{pv:?}");
    assert!(pv.geaendert.iter().any(|f| f.konto == k && f.feld == "bezeichnung"), "{pv:?}");
    assert!(pv.abgelehnt.iter().any(|r| r.konto == "99999"), "{pv:?}");
    assert!(pv.abgelehnt.iter().any(|r| r.konto == "1890" && r.grund.contains("privateinlage")), "{pv:?}");
    assert_eq!(acc(db, "1890").await.bezeichnung.as_deref(), Some("Privateinlagen Inhaber"), "the preview changes nothing");
    let done = import_csv(db, &a, &changed, &ImportOptions { dry_run: false, typ_bestaetigt: false }).await.unwrap();
    assert!(!done.dry_run);
    let pe = acc(db, "1890").await;
    assert_eq!((pe.bezeichnung.as_deref(), pe.typ.as_deref()), (Some("Einlagen"), Some("passiv")));
    assert_eq!(acc(db, &k).await.bezeichnung.as_deref(), Some("Messekosten"));
    if !had_4939 {
        assert_eq!(acc(db, "4939").await.bezeichnung.as_deref(), Some("Werbung; Messen"), "quoted field");
    }
    assert!(find(db, Some("SKR03"), "99999").await.is_err());
    // a booked unmapped account: the type only with confirmation
    let b2 = ledger::post_manual(db, &a, &ManualInput { vorlage: Some("frei".into()), soll: Some(k.clone()), haben: Some("1200".into()), ..deposit("3.00") }).await.unwrap();
    let retype = format!("Kontenrahmen;Konto;Typ\nSKR03;{k};ertrag\n");
    let pv = import_csv(db, &a, &retype, &ImportOptions { dry_run: false, typ_bestaetigt: false }).await.unwrap();
    assert!(pv.typ_bebucht.iter().any(|f| f.konto == k) && pv.geaendert.is_empty(), "{pv:?}");
    assert_eq!(acc(db, &k).await.typ.as_deref(), Some("aufwand"));
    let pv = import_csv(db, &a, &retype, &ImportOptions { dry_run: false, typ_bestaetigt: true }).await.unwrap();
    assert!(pv.geaendert.iter().any(|f| f.konto == k && f.feld == "typ"), "{pv:?}");
    assert_eq!(acc(db, &k).await.typ.as_deref(), Some("ertrag"));
    ledger::cancel_manual(db, &a, b2.id, None, None).await.unwrap();
    ledger::cancel_manual(db, &a, b.id, None, None).await.unwrap();

    // control characters: refused when editing, creating and per row on import
    let e = update(db, &a, pe.id, &AccountUpdate { bezeichnung: Some(Some("Porto\nInland".into())), ..upd() }).await.unwrap_err().to_string();
    assert!(e.contains("Steuerzeichen"), "{e}");
    let e = update(db, &a, pe.id, &AccountUpdate { euer_zeile: Some(Some("Zeile\r1".into())), ..upd() }).await.unwrap_err().to_string();
    assert!(e.contains("Steuerzeichen"), "{e}");
    let e = create(db, &a, &NewAccount { kontenrahmen: Some("SKR03".into()), konto: free_number(db).await, bezeichnung: "A\tB".into(), ..Default::default() }).await.unwrap_err().to_string();
    assert!(e.contains("Steuerzeichen"), "{e}");
    let n3 = free_number(db).await;
    let pv = import_csv(db, &a, &format!("Kontenrahmen;Konto;Bezeichnung\nSKR03;{n3};A\x0bB\n"), &ImportOptions { dry_run: false, typ_bestaetigt: false }).await.unwrap();
    assert!(pv.neu.is_empty() && pv.abgelehnt.iter().any(|r| r.konto == n3 && r.grund.contains("Steuerzeichen")), "{pv:?}");
    assert!(find(db, Some("SKR03"), &n3).await.is_err());

    // the same new account twice in a file: the later row refused already in the preview
    let dup = format!("Kontenrahmen;Konto;Bezeichnung;Typ\nSKR03;{n3};Erste;aufwand\nSKR03;{n3};Zweite;aufwand\n");
    let pv = import_csv(db, &a, &dup, &ImportOptions::default()).await.unwrap();
    assert_eq!(pv.neu.len(), 1, "{pv:?}");
    assert!(pv.abgelehnt.iter().any(|r| r.konto == n3 && r.grund.contains("mehrfach")), "{pv:?}");
    let done = import_csv(db, &a, &dup, &ImportOptions { dry_run: false, typ_bestaetigt: false }).await.unwrap();
    assert_eq!((done.neu.len(), done.abgelehnt.len()), (1, 1), "{done:?}");
    let own3 = acc(db, &n3).await;
    assert_eq!(own3.bezeichnung.as_deref(), Some("Erste"));

    // CSV injection: a formula-like cell gets a leading ' on export and comes back unchanged
    let formula = "=HYPERLINK(\"http://example.invalid\";\"x\")";
    update(db, &a, own3.id, &AccountUpdate { bezeichnung: Some(Some(formula.into())), euer_zeile: Some(Some("-".into())), ..upd() }).await.unwrap();
    let (_, csv) = export_csv(db, Some("SKR03")).await.unwrap();
    let line = csv.lines().find(|l| l.starts_with(&format!("SKR03;{n3};"))).unwrap().to_string();
    assert_eq!(line, format!("SKR03;{n3};\"'=HYPERLINK(\"\"http://example.invalid\"\";\"\"x\"\")\";aufwand;4;\"'-\";import;0;1"));
    assert!(csv.lines().all(|l| !l.split(';').any(|c| c.starts_with(['=', '+', '@']))), "no raw formula cell");
    let rep = import_csv(db, &a, &csv, &ImportOptions::default()).await.unwrap();
    assert!(rep.geaendert.is_empty() && rep.abgelehnt.is_empty() && rep.neu.is_empty(), "round trip: {rep:?}");
    // a name that itself starts with ' before a formula character keeps it
    update(db, &a, own3.id, &AccountUpdate { bezeichnung: Some(Some("'+1".into())), ..upd() }).await.unwrap();
    let (_, csv) = export_csv(db, Some("SKR03")).await.unwrap();
    assert!(csv.contains(&format!("SKR03;{n3};\"''+1\";")), "{csv}");
    let rep = import_csv(db, &a, &csv, &ImportOptions::default()).await.unwrap();
    assert!(rep.geaendert.is_empty(), "{rep:?}");
    delete(db, &a, own3.id).await.unwrap();

    // template sync never sets a type that conflicts with the mapped booking case
    // (an account mapped to erloese_19 that the user made ertrag, the template says aufwand)
    let x = ledger::accounts(db, &AccountFilter { kontenrahmen: Some("SKR03".into()), typ: Some("aufwand".into()), bebucht: Some(false), aktiv: Some(true), ..Default::default() })
        .await
        .unwrap()
        .into_iter()
        .find(|x| x.vorlage && x.buchungsfaelle.is_empty() && x.geaendert.is_empty() && ![&t.konto, &t2.konto, &gone.konto, &k].contains(&&x.konto))
        .expect("an unmapped template expense account");
    let x = update(db, &a, x.id, &AccountUpdate { typ: Some(Some("ertrag".into())), ..upd() }).await.unwrap();
    let erl = acc(db, "8400").await;
    sales_company::set_account(db, &a, "SKR03", "erloese_19", Some(&x.konto), None).await.unwrap();
    let take_x = SyncOptions { kontenrahmen: Some("SKR03".into()), uebernehmen: vec![x.konto.clone()], ..Default::default() };
    let pv = sync(db, &a, &take_x).await.unwrap();
    assert!(pv.abgelehnt.iter().any(|r| r.konto == x.konto && r.grund.contains("erloese_19")), "{:?}", pv.abgelehnt);
    assert!(!pv.aktualisiert.iter().any(|f| f.konto == x.konto && f.feld == "typ"), "{:?}", pv.aktualisiert);
    sync(db, &a, &SyncOptions { anwenden: true, ..take_x.clone() }).await.unwrap();
    assert_eq!(acc(db, &x.konto).await.typ.as_deref(), Some("ertrag"), "taking the template never writes the conflicting type");
    // also without any user action: the stored type equals the old template type
    db.execute_raw(&format!("UPDATE elager_konto SET Vorlage_Typ = 'ertrag', Vorlage_Stand = 1 WHERE ID = {}", x.id)).await.unwrap();
    let o = SyncOptions { kontenrahmen: Some("SKR03".into()), anwenden: true, typ_bestaetigt: true, ..Default::default() };
    let done = sync(db, &a, &o).await.unwrap();
    assert!(done.abgelehnt.iter().any(|r| r.konto == x.konto), "{:?}", done.abgelehnt);
    assert_eq!(acc(db, &x.konto).await.typ.as_deref(), Some("ertrag"));
    sales_company::set_account(db, &a, "SKR03", "erloese_19", Some(&erl.konto), None).await.unwrap();
    update(db, &a, x.id, &AccountUpdate { typ: Some(Some("aufwand".into())), ..upd() }).await.unwrap();
    db.execute_raw(&format!("UPDATE elager_konto SET Vorlage_Typ = 'aufwand' WHERE ID = {}", x.id)).await.unwrap();
    assert!(acc(db, &x.konto).await.geaendert.is_empty());

    // the shared account back to its template name for the following suites
    update(db, &a, pe.id, &AccountUpdate { bezeichnung: Some(Some("Privateinlagen".into())), ..upd() }).await.unwrap();

    // every change is in the audit log
    let audit1 = count(db, "SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_konto'").await;
    assert!(audit1 >= audit0 + 15, "{audit0} → {audit1}");
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_konto' AND op = 'D' AND row_id = {}", own2.id)).await, 1);
    assert_eq!(count(db, &format!("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_konto' AND op = 'I' AND row_id = {}", own.id)).await, 1);
}

pub(crate) async fn server_suite(db: &Db) {
    suite(db).await;
}

#[tokio::test]
async fn chart_on_sqlite() {
    let (_dir, db, _store) = crate::domain::projectresult::tests::setup().await;
    suite(&db).await;
}

/// v47 → v48: the columns come, the exact suffix moves into the flag once,
/// other texts stay.
#[tokio::test]
async fn upgrade_moves_the_flag() {
    use crate::db::{ddl, ddl_konten};
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    assert!(ledger::has_v48(&*db.schema().await));
    // the template seeds flag and template values
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_konto WHERE Kontenrahmen = 'SKR04' AND Konto = '2180' AND StB_Pruefen = 1 AND Vorlage_Stand = 1 AND Vorlage_Pruefen = 1").await, 1);
    // an older state: the suffix in the designation, no flag
    for (k, name) in [("1890", "Privateinlagen (Steuerberater prüft)"), ("1800", "Privatentnahmen (steuerberater prüft)"), ("4910", "Porto (Steuerberater prüft) alt"), ("4930", " (Steuerberater prüft)")] {
        db.execute_raw(&format!("UPDATE elager_konto SET Bezeichnung = '{name}', StB_Pruefen = 0 WHERE Kontenrahmen = 'SKR03' AND Konto = '{k}'")).await.unwrap();
    }
    db.execute_raw(&format!("DELETE FROM elager_meta WHERE name = '{}'", ddl_konten::FLAG_V48)).await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 47 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    assert_eq!(ddl::upgrade(&db).await.unwrap(), Some(47));
    assert_eq!(db.schema().await.elager_ddl_version, Some(ddl::DDL_VERSION));
    assert!(ddl::DDL_VERSION >= 48, "v48 or later (v49: prepayments)");
    let row = |k: &'static str| {
        let db = db.clone();
        async move {
            let r = db.query_one(&format!("SELECT Bezeichnung, StB_Pruefen FROM elager_konto WHERE Kontenrahmen = 'SKR03' AND Konto = '{k}'"), &[]).await.unwrap().unwrap();
            (r.text("bezeichnung").unwrap_or_default(), r.int("stb_pruefen").unwrap_or(0))
        }
    };
    assert_eq!(row("1890").await, ("Privateinlagen".to_string(), 1));
    assert_eq!(row("1800").await, ("Privatentnahmen (steuerberater prüft)".to_string(), 0), "only the exact suffix");
    assert_eq!(row("4910").await, ("Porto (Steuerberater prüft) alt".to_string(), 0), "only at the end");
    assert_eq!(row("4930").await.1, 0, "never an empty designation");
    // once: a suffix the user types later stays
    db.execute_raw("UPDATE elager_konto SET Bezeichnung = 'Privateinlagen (Steuerberater prüft)', StB_Pruefen = 0 WHERE Kontenrahmen = 'SKR03' AND Konto = '1890'").await.unwrap();
    db.execute_raw("UPDATE elager_meta SET val = 47 WHERE name = 'ddl_version'").await.unwrap();
    db.reload_schema().await.unwrap();
    ddl::upgrade(&db).await.unwrap();
    assert_eq!(row("1890").await.1, 0);
}

#[test]
fn flag_and_csv_helpers() {
    assert_eq!(ledger::split_flag("Privateinlagen (Steuerberater prüft)"), ("Privateinlagen".to_string(), true));
    assert_eq!(ledger::split_flag("Privateinlagen"), ("Privateinlagen".to_string(), false));
    assert_eq!(ledger::split_flag(" (Steuerberater prüft)"), ("(Steuerberater prüft)".to_string(), false));
    let rows = ledger::parse_chart_csv(&format!("{CSV_HEADER}\nSKR03;4939;\"A; B\";aufwand;4;;eigen;1;0\nSKR03;4938;X (Steuerberater prüft);;;;;;\n")).unwrap();
    assert_eq!((rows[0].bezeichnung.as_deref(), rows[0].pruefen, rows[0].aktiv), (Some("A; B"), true, Some(false)));
    assert_eq!((rows[1].bezeichnung.as_deref(), rows[1].pruefen, rows[1].aktiv), (Some("X"), true, None));
    assert!(ledger::parse_chart_csv(&format!("{CSV_HEADER}\nSKR03;4939;A;aufwand;4;;eigen;vielleicht;1\n")).is_err());
    assert_eq!(csv_field("A; B"), "\"A; B\"");
    assert_eq!(csv_field("say \"x\""), "\"say \"\"x\"\"\"");
    // formula-like cells: a guarding ' that the parser takes off again; numbers stay as they are
    assert_eq!(csv_field("=1+2"), "\"'=1+2\"");
    assert_eq!(csv_field("-"), "\"'-\"");
    assert_eq!(csv_field("@SUM"), "\"'@SUM\"");
    assert_eq!(csv_field("'=x"), "\"''=x\"");
    assert_eq!(csv_field("'abc"), "\"'abc\"");
    assert_eq!(csv_field("Zeile\nzwei"), "Zeile zwei");
    assert_eq!(ledger::unguard_cell("'=1+2"), "=1+2");
    assert_eq!(ledger::unguard_cell("''=x"), "'=x");
    assert_eq!(ledger::unguard_cell("'abc"), "'abc");
    for v in ["=1+2", "-", "+49", "@x", "'=x", "'abc", "Normal", "-5"] {
        let rows = ledger::parse_chart_csv(&format!("{CSV_HEADER}\nSKR03;4939;{};aufwand;4;;eigen;0;1\n", csv_field(v))).unwrap();
        assert_eq!(rows[0].bezeichnung.as_deref(), Some(v), "round trip of {v:?}");
    }
    // the template carries the flag in its own column, never in a name
    let all = ledger::builtin_chart();
    assert!(all.iter().all(|r| !r.bezeichnung.as_deref().unwrap_or("").ends_with("(Steuerberater prüft)")));
    assert!(all.iter().any(|r| r.kontenrahmen == "SKR03" && r.konto == "1890" && r.pruefen));
}

#[test]
fn routes_need_the_settings_right() {
    use crate::auth::Right;
    use axum::http::Method;
    for (m, p) in [
        (Method::GET, "/sales/accounts"),
        (Method::GET, "/sales/accounts/export"),
        (Method::GET, "/sales/accounts/12"),
        (Method::POST, "/sales/accounts"),
        (Method::PUT, "/sales/accounts/12"),
        (Method::DELETE, "/sales/accounts/12"),
        (Method::POST, "/sales/accounts/import"),
        (Method::POST, "/sales/accounts/sync"),
        (Method::POST, "/company/accounts"),
    ] {
        assert_eq!(crate::api::route_right(&m, p), Some(Right::Einstellungen), "{m} {p}");
    }
}
