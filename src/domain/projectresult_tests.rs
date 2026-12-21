// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Result per project on SQLite and – through `invoice::tests::server_suite`,
//! CI job "Verkaufstabellen" – on PostgreSQL and MariaDB: an invoice, its
//! cancellation and a new invoice; incoming documents released, new (not
//! counted) and cancelled; assignment through the purchase order (unique and
//! ambiguous, SQLite only: EleLa's `bestellen` is not set up on the servers);
//! partial payments; the period filter. Invented data.

use super::*;
use crate::db::test_db;
use crate::domain::incoming::{self as inc, PaymentInput as IncPayment};
use crate::domain::invoice::{self, cancel, create_draft, issue, LineInput, NewDraft, Payment, Store, DIR_NAME};
use crate::domain::Actor;
use serde_json::{json, Map, Value as J};
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

fn map(v: J) -> Map<String, J> {
    v.as_object().unwrap().clone()
}

fn li(name: &str, menge: &str, preis: &str) -> LineInput {
    LineInput {
        anlage_id: None,
        bezeichnung: name.into(),
        beschreibung: None,
        menge: d(menge),
        einheit: None,
        einzelpreis: d(preis),
        ust_kategorie: None,
        ust_stufe: None,
        bauteilvariante_id: None,
        projektpos_id: None,
    }
}

/// A draft of customer 1 for `project`. The project is set afterwards: creating
/// from a project reads EleLa's device columns (Variante, VPreis …), which the
/// minimal `projekt` of the server suite lacks.
async fn invoice_for(db: &Db, project: i64, lines: Vec<LineInput>) -> i64 {
    let id = create_draft(db, &actor(), &NewDraft { adr_id: Some(1), positionen: Some(lines), ..Default::default() }).await.unwrap();
    invoice::update_draft(db, &actor(), id, &invoice::DraftPatch { projekt_id: Some(Some(project)), ..Default::default() }).await.unwrap();
    id
}

/// A released incoming document of supplier 70.
async fn released(db: &Db, fields: J) -> i64 {
    let doc = inc::create(db, &actor(), &map(fields), None, false).await.unwrap();
    inc::release(db, &actor(), doc.id).await.unwrap();
    doc.id
}

/// Small business, bank account, customer 1 (what the server suite of the invoices set up).
pub(crate) async fn setup() -> (tempfile::TempDir, Db, Store) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    for sql in [
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'rechnung@example.org', '123/456/78901', 1, 14)",
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ('Geschäftskonto', 'Beispielbank', 'DE02120300000000202051', 'BYLADEM1001', 1, 1, 1, 1)",
        "INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, KundNr, Kunde) VALUES (1, 'Erika Mustermann', 'Hauptstraße 5', '54321', 'Beispielheim', 'Deutschland', '10001', 1)",
    ] {
        db.execute_raw(sql).await.unwrap();
    }
    let store = Store { root: dir.path().join(DIR_NAME) };
    (dir, db, store)
}

/// Projects `p` and `p + 1`; with `orders` also the assignment through purchase orders.
pub(crate) async fn suite(db: &Db, store: &Store, p: i64, orders: bool) {
    let a = actor();
    let today = crate::domain::today();
    db.execute_raw(&format!("INSERT INTO projekt (ID, Bezeichnung) VALUES ({p}, 'Grundaufbau Bewässerung'), ({}, 'Anderes Projekt')", p + 1)).await.unwrap();
    db.execute_raw(&format!("INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land) VALUES ({}, 'Gartenmarkt', 'Weg 2', '11111', 'Grünstadt', 'DE')", p + 30))
        .await
        .unwrap();
    let sup = p + 30;
    let nr = |s: &str| format!("P{p}-{s}");

    // invoices: issued and cancelled, a new one with a partial payment, a draft (never counted)
    let first = invoice_for(db, p, vec![li("Material", "1", "100.00")]).await;
    issue(db, store, &a, first).await.unwrap();
    let gs = cancel(db, store, &a, first).await.unwrap();
    let second = invoice_for(db, p, vec![li("Material zu Einkauf + 10 %", "1", "904.54"), li("Dienstleistung", "1", "175.00")]).await;
    issue(db, store, &a, second).await.unwrap();
    invoice::mark_paid(db, &a, second, &Payment { betrag: Some(d("500.00")), ..Default::default() }).await.unwrap();
    invoice_for(db, p, vec![li("Entwurf", "1", "999.00")]).await;

    // incoming documents: material (partly paid), new (not counted), cancelled, other project
    let mat = released(db, json!({ "adr_id": sup, "fremd_belegnr": nr("1"), "belegdatum": "2025-03-10", "brutto": "822.31", "buchungsfall": "wareneingang", "projekt_id": p })).await;
    inc::record_payment(db, &a, mat, &IncPayment { am: Some(date("2025-04-01")), betrag: Some(d("300.00")), ..Default::default() }).await.unwrap();
    inc::create(db, &a, &map(json!({ "adr_id": sup, "fremd_belegnr": nr("2"), "belegdatum": "2025-03-10", "brutto": "50.00", "buchungsfall": "wareneingang", "projekt_id": p })), None, false)
        .await
        .unwrap();
    let wrong = released(db, json!({ "adr_id": sup, "fremd_belegnr": nr("3"), "belegdatum": "2025-03-10", "brutto": "100.00", "buchungsfall": "fremdleistung", "projekt_id": p })).await;
    inc::cancel(db, &a, wrong, Some(date("2025-03-20"))).await.unwrap();
    released(db, json!({ "adr_id": sup, "fremd_belegnr": nr("4"), "belegdatum": "2025-03-10", "brutto": "20.00", "buchungsfall": "buerobedarf", "projekt_id": p + 1 })).await;

    // through the purchase order: one project (counted) and two projects (reported, not counted)
    let mut tool = None;
    let mut unclear = None;
    if orders {
        for sql in [
            format!("INSERT INTO bestellen (ID, Projekt_ID, Bezeichnung, Menge) VALUES ({}, {p}, 'Ventile', 1), ({}, {}, 'Schlauch', 1)", p * 10, p * 10 + 1, p + 1),
            format!("INSERT INTO elager_bestellung (Nummer, Status, Datum, Adr_ID) VALUES ('BE{p}-A', 'Entwurf', '2025-03-01', {sup}), ('BE{p}-B', 'Entwurf', '2025-03-01', {sup})"),
        ] {
            db.execute_raw(&sql).await.unwrap();
        }
        let be = |n: &'static str| async move { db.scalar(&format!("SELECT ID FROM elager_bestellung WHERE Nummer = 'BE{p}-{n}'"), &[]).await.unwrap().as_i64().unwrap() };
        let (ba, bb) = (be("A").await, be("B").await);
        // captured while the orders had no lines yet: no project on the document
        let t = released(
            db,
            json!({ "adr_id": sup, "fremd_belegnr": nr("5"), "belegdatum": "2025-03-10", "brutto": "49.90", "buchungsfall": "werkzeug", "bestellung_id": ba,
                    "zahlungsart": "bank", "bezahlt_am": "2025-03-12" }),
        )
        .await;
        let u = released(db, json!({ "adr_id": sup, "fremd_belegnr": nr("6"), "belegdatum": "2025-03-10", "brutto": "5.00", "buchungsfall": "porto", "bestellung_id": bb })).await;
        assert_eq!(inc::get(db, t).await.unwrap().projekt_id, None);
        db.execute_raw(&format!(
            "INSERT INTO elager_bestellungpos (Bestellung_ID, Nr, Bestellen_ID, Bezeichnung, Menge) VALUES ({ba}, 1, {}, 'Ventile', 1), ({bb}, 1, {}, 'Ventile', 1), ({bb}, 2, {}, 'Schlauch', 1)",
            p * 10,
            p * 10,
            p * 10 + 1
        ))
        .await
        .unwrap();
        (tool, unclear) = (Some(t), Some(u));
    }

    // everything
    let r = project(db, p, &Filter::default()).await.unwrap();
    assert_eq!((r.projekt.as_deref(), r.basis, r.hinweis), (Some("Grundaufbau Bewässerung"), "brutto", NOTE));
    let tool_sum = if orders { d("49.90") } else { Decimal::ZERO };
    assert_eq!(r.erloese, d("1079.54"), "the cancelled invoice cancels itself, the draft is not counted");
    assert_eq!(r.aufwand_nach_art, Expenses { material: d("822.31"), fremdleistung: d("0.00"), werkzeug: tool_sum, sonstige: d("0.00") }.fixed());
    assert_eq!(r.aufwand, d("822.31") + tool_sum);
    assert_eq!(r.ergebnis, d("1079.54") - d("822.31") - tool_sum);
    assert_eq!(r.marge, Some(((d("1079.54") - d("822.31") - tool_sum) * Decimal::ONE_HUNDRED / d("1079.54")).round_dp(1)));
    assert_eq!((r.erloese_bezahlt, r.erloese_offen), (d("500.00"), d("579.54")));
    assert_eq!((r.aufwand_bezahlt, r.aufwand_offen), (d("300.00") + tool_sum, d("522.31")));
    let ids: Vec<(&str, i64)> = r.belege.iter().map(|b| (b.art, b.id)).collect();
    let mut want = vec![("rechnung", first), ("rechnung", second), ("eingangsbeleg", mat), ("eingangsbeleg", wrong)];
    if let Some(t) = tool {
        want.push(("eingangsbeleg", t));
    }
    assert_eq!(ids, want, "no draft, no document with status neu");
    let b = &r.belege[0];
    assert_eq!((b.erloese, b.bezahlt, b.offen, b.storno.clone()), (d("0.00"), d("0.00"), d("0.00"), vec![gs.nummer.clone()]));
    let b = &r.belege[3];
    assert_eq!((b.status.as_str(), b.aufwand, b.offen, b.gruppe), (inc::CANCELLED, d("0.00"), d("0.00"), Some(SUBCONTRACT)));
    if let Some(t) = tool {
        let b = r.belege.iter().find(|b| b.id == t && b.art == "eingangsbeleg").unwrap();
        assert_eq!((b.zuordnung, b.gruppe, b.bezahlt, b.offen), ("bestellung", Some(TOOLS), d("49.90"), d("0.00")));
        assert_eq!(r.nicht_eindeutig.len(), 1);
        assert_eq!((r.nicht_eindeutig[0].eingangsbeleg_id, r.nicht_eindeutig[0].projekte.clone()), (unclear.unwrap(), vec![p, p + 1]));
        // the other project of the ambiguous order sees it too
        assert_eq!(project(db, p + 1, &Filter::default()).await.unwrap().nicht_eindeutig.len(), 1);
    } else {
        assert!(r.nicht_eindeutig.is_empty());
    }

    // only booking dates in March 2025: the expense, not the invoices (issued today)
    let march = Filter { von: Some(date("2025-03-01")), bis: Some(date("2025-03-31")) };
    let r = project(db, p, &march).await.unwrap();
    assert_eq!((r.erloese, r.aufwand), (d("0.00"), d("822.31") + tool_sum));
    assert_eq!((r.aufwand_bezahlt, r.aufwand_offen), (tool_sum, d("822.31")), "the payment of April is outside, open at the end of March");
    assert!(r.belege.iter().all(|b| b.art == "eingangsbeleg"));
    // from today: the invoices with their payment, no expense
    let r = project(db, p, &Filter { von: Some(today), bis: None }).await.unwrap();
    assert_eq!((r.erloese, r.aufwand, r.erloese_bezahlt, r.erloese_offen), (d("1079.54"), d("0.00"), d("500.00"), d("579.54")));
    assert!(project(db, p, &Filter { von: Some(today), bis: Some(date("2025-01-01")) }).await.is_err(), "von after bis");

    // the other project: expense only, no margin
    let r = project(db, p + 1, &Filter::default()).await.unwrap();
    assert_eq!((r.erloese, r.aufwand, r.ergebnis, r.marge), (d("0.00"), d("20.00"), d("-20.00"), None));
    assert_eq!(r.aufwand_nach_art.sonstige, d("20.00"));
    assert!(project(db, 987_654, &Filter::default()).await.is_err(), "unknown project");

    // the overview, sorted
    let o = overview(db, &Filter::default(), &Sort::default()).await.unwrap();
    let pos = |o: &Overview, id: i64| o.projekte.iter().position(|r| r.projekt_id == id).unwrap();
    assert!(pos(&o, p) < pos(&o, p + 1), "result descending");
    let row = &o.projekte[pos(&o, p)];
    assert_eq!((row.erloese, row.aufwand, row.erloese_offen, row.belege), (d("1079.54"), d("822.31") + tool_sum, d("579.54"), if orders { 5 } else { 4 }));
    let o = overview(db, &Filter::default(), &Sort { sort: Some("ergebnis".into()), aufsteigend: Some(true) }).await.unwrap();
    assert!(pos(&o, p + 1) < pos(&o, p));
    let o = overview(db, &Filter::default(), &Sort { sort: Some("projekt".into()), aufsteigend: None }).await.unwrap();
    assert!(pos(&o, p + 1) < pos(&o, p), "Anderes before Grundaufbau");
    assert!(overview(db, &Filter::default(), &Sort { sort: Some("x".into()), aufsteigend: None }).await.is_err());
}

#[tokio::test]
async fn project_result_on_sqlite() {
    let (_dir, db, store) = setup().await;
    suite(&db, &store, 40, true).await;
    // nothing else in this database: the sums of the overview are the two projects
    let o = overview(&db, &Filter::default(), &Sort::default()).await.unwrap();
    assert_eq!(o.projekte.len(), 2);
    assert_eq!((o.summe.erloese, o.summe.aufwand, o.summe.belege), (d("1079.54"), d("892.21"), 6));
    assert_eq!(o.nicht_eindeutig.len(), 1);
    // bookkeeping right, like the rest of /sales
    use axum::http::Method;
    for path in ["/sales/project-results", "/sales/projects/40/result"] {
        assert_eq!(crate::api::route_right(&Method::GET, path), Some(crate::auth::Right::Einstellungen), "{path}");
    }
}

#[tokio::test]
async fn regular_taxation_counts_net() {
    let (_dir, db, store) = setup().await;
    db.execute_raw("UPDATE elager_firma SET Kleinunternehmer = 0").await.unwrap();
    db.execute_raw("INSERT INTO projekt (ID, Bezeichnung) VALUES (5, 'Netto')").await.unwrap();
    let id = invoice_for(&db, 5, vec![li("Gerät", "1", "100.00")]).await;
    issue(&db, &store, &actor(), id).await.unwrap();
    let r = project(&db, 5, &Filter::default()).await.unwrap();
    assert_eq!((r.basis, r.erloese, r.erloese_offen), ("netto", d("100.00"), d("119.00")), "revenue net, the receivable gross");
}

#[tokio::test]
async fn without_bookings_nothing() {
    let (_dir, db, _store) = setup().await;
    db.execute_raw("INSERT INTO projekt (ID, Bezeichnung) VALUES (9, 'Leer')").await.unwrap();
    let r = project(&db, 9, &Filter::default()).await.unwrap();
    assert_eq!((r.erloese, r.aufwand, r.marge, r.belege.len()), (d("0.00"), d("0.00"), None, 0));
    assert!(overview(&db, &Filter::default(), &Sort::default()).await.unwrap().projekte.is_empty());
}

/// On PostgreSQL/MariaDB (from `invoice::tests::server_suite`, company, bank
/// account and customer 1 set up there).
pub(crate) async fn server_suite(db: &Db, store: &Store) {
    suite(db, store, 140, false).await;
}

/// Bought privately by the owner (Privateinlage): the expense counts, paid, nothing open.
#[tokio::test]
async fn private_deposit_counts_as_expense() {
    let (_dir, db, _store) = setup().await;
    db.execute_raw("INSERT INTO projekt (ID, Bezeichnung) VALUES (6, 'Privat gekauft')").await.unwrap();
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung) VALUES (60, 'Versandhandel')").await.unwrap();
    released(&db, json!({ "adr_id": 60, "fremd_belegnr": "AE-9", "belegdatum": "2025-03-10", "brutto": "36.20", "buchungsfall": "wareneingang", "projekt_id": 6, "zahlungsart": "privat" })).await;
    let r = project(&db, 6, &Filter::default()).await.unwrap();
    assert_eq!((r.aufwand_nach_art.material, r.aufwand_bezahlt, r.aufwand_offen, r.ergebnis), (d("36.20"), d("36.20"), d("0.00"), d("-36.20")));
}
