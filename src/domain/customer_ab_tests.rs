// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Order confirmations to customers on SQLite: from an offer with its
//! deviations, free and from a project, gap-free numbers, PDF, locks,
//! reservation and missing parts, AB → invoice, cancellation and e-mail
//! through the stub transport. Invented data, no network.

use super::*;
use crate::db::{test_db, Backend};
use crate::domain::invoice::DIR_NAME;
use crate::domain::offer;
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn actor() -> Actor {
    Actor::new("test")
}

fn year() -> i32 {
    crate::domain::today().year()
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

fn ab_li(name: &str, menge: &str, preis: &str) -> AbLineInput {
    AbLineInput::of(&li(name, menge, preis))
}

async fn setup(small_business: bool) -> (tempfile::TempDir, Db, Store) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw(&format!(
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'auftrag@example.org', '123/456/78901', {}, 14)",
        small_business as i32
    ))
    .await
    .unwrap();
    db.execute_raw(
        "INSERT INTO adr (ID, Bezeichnung, Strasse, PLZ, Ort, Land, EMail, KundNr, Kunde) VALUES \
         (1, 'Erika Mustermann', 'Hauptstraße 5', '54321', 'Beispielheim', 'Deutschland', 'erika@example.com', 'K-7', 1), \
         (2, 'Nur Lieferant', 'Weg 2', '11111', 'Ort', 'DE', NULL, NULL, 0)",
    )
    .await
    .unwrap();
    db.execute_raw(
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ('Geschäftskonto', 'Beispielbank', 'DE02120300000000202051', 'BYLADEM1001', 1, 1, 1, 1)",
    )
    .await
    .unwrap();
    let store = Store { root: dir.path().join(DIR_NAME) };
    (dir, db, store)
}

/// A device (project 40, variant 10) with a BOM: 2 × variant 11 per device,
/// 1 × variant 12, labour and a position without variant. Stock: 5 × 11.
async fn device(db: &Db) {
    db.execute_raw(
        "INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (1, 1, 'Verstärker'), (2, 1, 'Widerstand'), (3, 1, 'Kondensator'); \
         INSERT INTO bauteilvariante (ID, Bauteil_ID, Bezeichnung) VALUES (10, 1, 'Fertiggerät'), (11, 2, '10k 0603'), (12, 3, '100n 0603'); \
         INSERT INTO kiste (ID, Bezeichnung) VALUES (1, 'Kiste 1'); \
         INSERT INTO bauteilkiste (ID, Bauteil_ID, BauteilVariante_ID, Kiste_ID, Menge, Status) VALUES (1, 2, 11, 1, 5, 0); \
         INSERT INTO projekt (ID, Bezeichnung, VPreis, Adr_ID, BauteilVariante_ID) VALUES (40, 'Gitarrenverstärker', 499.5, 1, 10); \
         INSERT INTO projektpos (ID, Projekt_ID, Bauteil_ID, BauteilVariante_ID, Bezeichnung, Symbol, Menge, Art) VALUES \
         (1, 40, 2, 11, NULL, 'R1, R2', 2, 0), (2, 40, 3, 12, NULL, 'C1', 1, 0), (3, 40, NULL, NULL, 'Bestückung', NULL, 1.5, 1), \
         (4, 40, NULL, NULL, 'Spezialbuchse', 'J1', 1, 0)",
    )
    .await
    .unwrap();
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap_or(0)
}

fn mat(m: &Material, v: i64) -> &MaterialLine {
    m.zeilen.iter().find(|z| z.variante_id == v).unwrap_or_else(|| panic!("variant {v} in {m:?}"))
}

#[test]
fn down_payment_of_kinds() {
    assert_eq!(down_payment(Some("prozent"), Some(d("30")), d("499.50")), Some(d("149.85")));
    assert_eq!(down_payment(Some("betrag"), Some(d("100")), d("499.50")), Some(d("100")));
    assert_eq!(down_payment(None, None, d("1")), None);
    assert!(check_down_payment(Some("prozent"), Some(d("101"))).is_err());
    assert!(check_down_payment(Some("rate"), Some(d("1"))).is_err());
    assert!(check_down_payment(None, Some(d("5"))).is_err());
    assert_eq!(check_down_payment(None, Some(Decimal::ZERO)).unwrap(), (None, None));
}

#[tokio::test]
async fn from_offer_with_deviations_lock_and_cancel() {
    let (_dir, db, store) = setup(true).await;
    let oid = offer::create(
        &db,
        &actor(),
        &offer::NewOffer { adr_id: Some(1), bezeichnung: Some("Reparatur Verstärker".into()), positionen: Some(vec![li("Arbeitszeit", "2", "45"), li("Röhre EL34", "4", "20"), li("Kabel", "1", "5")]), ..Default::default() },
    )
    .await
    .unwrap();
    assert!(from_offer(&db, &actor(), oid, false, false).await.unwrap_err().to_string().contains("Entwurf"), "a draft offer is finalized first");
    let an = offer::finalize(&db, &store, &actor(), oid).await.unwrap().nummer;
    let id = from_offer(&db, &actor(), oid, false, false).await.unwrap();
    let ab = get(&db, id).await.unwrap();
    assert_eq!(ab.status, DRAFT);
    assert_eq!(ab.angebot_id, Some(oid));
    assert_eq!(ab.angebot_nummer.as_deref(), Some(an.as_str()));
    assert_eq!(ab.kunde.name, "Erika Mustermann");
    assert_eq!(ab.positionen.len(), 3);
    assert!(!ab.abweichungen && ab.entfallen.is_empty(), "taken over as offered");
    assert!(ab.pruefung.is_empty(), "{:?}", ab.pruefung);
    let err = from_offer(&db, &actor(), oid, false, false).await.unwrap_err();
    assert!(err.to_string().contains("erneut"), "{err}");
    let second = from_offer(&db, &actor(), oid, true, false).await.unwrap();
    delete_draft(&db, &actor(), second).await.unwrap();
    // the customer orders 3 hours, a substitute valve, no cable, and a new line
    let mut lines: Vec<AbLineInput> = ab
        .positionen
        .iter()
        .map(|l| AbLineInput {
            bezeichnung: l.bezeichnung.clone(),
            beschreibung: None,
            menge: l.menge,
            einheit: Some(l.einheit.clone()),
            einzelpreis: l.einzelpreis,
            ust_kategorie: None,
            ust_stufe: None,
            bauteilvariante_id: l.bauteilvariante_id,
            projektpos_id: None,
            angebotpos_id: l.angebotpos_id,
            liefertermin: None,
        })
        .collect();
    lines[0].menge = d("3");
    lines[1].bezeichnung = "Röhre 6CA7".into();
    lines[1].einzelpreis = d("22");
    lines.pop();
    let mut extra = ab_li("Versand", "1", "7.90");
    extra.liefertermin = Some(crate::domain::today() + chrono::Days::new(14));
    lines.push(extra);
    // an offer line of another offer is refused
    let mut foreign = lines.clone();
    foreign[0].angebotpos_id = Some(999_999);
    assert!(update_draft(&db, &actor(), id, &DraftPatch { positionen: Some(foreign), ..Default::default() }).await.is_err());
    update_draft(
        &db,
        &actor(),
        id,
        &DraftPatch {
            positionen: Some(lines),
            kunde_bestellnr: Some(Some("PO-4711".into())),
            liefertermin: Some(Some(crate::domain::today() + chrono::Days::new(21))),
            anzahlung_art: Some(Some("prozent".into())),
            anzahlung_wert: Some(Some(d("50"))),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let ab = get(&db, id).await.unwrap();
    assert!(ab.abweichungen);
    assert_eq!(ab.positionen[0].abweichung.as_ref().unwrap().art, vec!["menge"]);
    assert_eq!(ab.positionen[1].abweichung.as_ref().unwrap().art, vec!["preis", "artikel"]);
    assert!(ab.positionen[1].abweichung.as_ref().unwrap().text.contains("Ersatz für „Röhre EL34“"));
    assert_eq!(ab.positionen[2].abweichung.as_ref().unwrap().art, vec!["neu"]);
    assert_eq!(ab.entfallen, vec!["Pos. 3 Kabel".to_string()]);
    // 3 × 45 + 4 × 22 + 7.90 = 230.90, half of it as down payment
    assert_eq!(ab.summen.brutto, d("230.90"));
    assert_eq!(ab.anzahlung_betrag, Some(d("115.45")));
    // a past delivery date blocks confirming
    db.execute_raw(&format!("UPDATE elager_kundenab SET Liefertermin = '2000-01-01' WHERE ID = {id}")).await.unwrap();
    assert!(get(&db, id).await.unwrap().pruefung.iter().any(|p| p.contains("Vergangenheit")));
    assert!(confirm(&db, &store, &actor(), id).await.is_err());
    update_draft(&db, &actor(), id, &DraftPatch { liefertermin: Some(Some(crate::domain::today() + chrono::Days::new(21))), ..Default::default() }).await.unwrap();
    let pv = preview(&db, &store, id, "test").await.unwrap();
    assert!(pv.starts_with(b"%PDF-"));
    let c = confirm(&db, &store, &actor(), id).await.unwrap();
    assert_eq!(c.nummer, format!("AB{}-0001", year()));
    assert_eq!(c.anzahlung_betrag, Some(d("115.45")));
    assert_eq!(c.reservierungen, 0, "no part variants");
    let (name, bytes) = pdf(&db, &store, id).await.unwrap();
    assert_eq!(name, format!("AB{}-0001.pdf", year()));
    assert!(bytes.starts_with(b"%PDF-"));
    assert_eq!(offer::get(&db, oid).await.unwrap().status, offer::ACCEPTED, "the offer is accepted with the AB");
    let ab = get(&db, id).await.unwrap();
    assert_eq!((ab.status.as_str(), ab.summe_brutto), (CONFIRMED, Some(d("230.90"))));
    assert_eq!(ab.einleitung.as_deref(), Some(DEFAULT_INTRO), "the printed text is kept");
    assert!(ab.abweichungen, "deviations stay visible after confirming");
    // locked: no change through ElagER or SQL
    assert!(update_draft(&db, &actor(), id, &DraftPatch { bezeichnung: Some("Neu".into()), ..Default::default() }).await.is_err());
    assert!(db.execute_raw(&format!("UPDATE elager_kundenab SET Kunde_Name = 'X' WHERE ID = {id}")).await.is_err(), "header locked");
    assert!(db.execute_raw("UPDATE elager_kundenabpos SET Menge = 9").await.is_err(), "lines locked");
    assert!(db.execute_raw(&format!("DELETE FROM elager_kundenab WHERE ID = {id}")).await.is_err(), "never deleted");
    assert!(db.execute_raw(&format!("UPDATE elager_kundenab SET Status = 'Entwurf' WHERE ID = {id}")).await.is_err(), "no way back");
    assert!(delete_draft(&db, &actor(), id).await.is_err());
    assert!(confirm(&db, &store, &actor(), id).await.is_err(), "only once");
    // cancelling: final, the number stays used
    let s = cancel(&db, &actor(), id, Some("Kunde hat abgesagt")).await.unwrap();
    assert_eq!((s.status.as_str(), s.storno_grund.as_deref()), (CANCELLED, Some("Kunde hat abgesagt")));
    assert!(cancel(&db, &actor(), id, None).await.is_err(), "once");
    assert!(db.execute_raw(&format!("UPDATE elager_kundenab SET Status = 'bestaetigt' WHERE ID = {id}")).await.is_err(), "storniert is final");
    assert!(to_invoice(&db, &actor(), id, false, None).await.is_err(), "no invoice from a cancelled AB");
    // a cancelled AB does not block a new one for the offer
    let next = from_offer(&db, &actor(), oid, false, false).await.unwrap();
    assert!(cancel(&db, &actor(), next, None).await.unwrap_err().to_string().contains("gelöscht"), "a draft is deleted, not cancelled");
    assert_eq!(confirm(&db, &store, &actor(), next).await.unwrap().nummer, format!("AB{}-0002", year()));
    let rows = list(&db, &ListFilter { angebot_id: Some(oid), ..Default::default() }).await.unwrap();
    assert_eq!(rows.len(), 2);
    let rows = list(&db, &ListFilter { status: Some(CANCELLED.into()), ..Default::default() }).await.unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![id]);
}

#[tokio::test]
async fn project_material_reservation_and_invoice() {
    let (_dir, db, store) = setup(false).await;
    device(&db).await;
    assert!(create(&db, &actor(), &NewAb { adr_id: Some(2), positionen: Some(vec![ab_li("X", "1", "1")]), ..Default::default() }).await.unwrap_err().to_string().contains("nicht als Kunde"));
    // two devices from the project: the BOM twice
    let a = create(&db, &actor(), &NewAb { projekt_id: Some(40), kunde_bestellnr: Some("B-1".into()), ..Default::default() }).await.unwrap();
    update_draft(&db, &actor(), a, &DraftPatch { fertigung_menge: Some(Some(d("2"))), ..Default::default() }).await.unwrap();
    let ab = get(&db, a).await.unwrap();
    assert_eq!(ab.adr_id, Some(1), "the project's customer");
    assert_eq!(ab.positionen.len(), 1);
    assert_eq!(ab.positionen[0].bauteilvariante_id, Some(10));
    assert!(ab.positionen[0].abweichung.is_none(), "no offer, nothing to compare");
    let m = material(&db, a).await.unwrap();
    assert!(!m.reserviert);
    assert!(m.zeilen.iter().all(|z| z.variante_id != 10), "the device itself is built: {m:?}");
    assert_eq!((mat(&m, 11).bedarf, mat(&m, 11).fehlt), (d("4"), d("0")));
    assert_eq!((mat(&m, 12).bedarf, mat(&m, 12).fehlt), (d("2"), d("2")));
    assert_eq!(m.ohne_variante, vec!["Spezialbuchse".to_string()]);
    assert!(!m.vollstaendig);
    let c = confirm(&db, &store, &actor(), a).await.unwrap();
    assert_eq!(c.reservierungen, 2);
    assert!(c.material.as_ref().unwrap().reserviert);
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM elager_kundenab_reservierung WHERE KundenAB_ID = {a} AND Status = 'aktiv'")).await, 2);
    // EleLa's reserved quantity is not touched
    assert_eq!(count(&db, "SELECT COUNT(*) FROM bauteilkiste WHERE MengeRes IS NOT NULL").await, 0);
    // a second AB: first come first served
    let mut l = ab_li("Widerstand 10k", "3", "0.10");
    l.bauteilvariante_id = Some(11);
    let b = create(&db, &actor(), &NewAb { adr_id: Some(1), positionen: Some(vec![l]), ..Default::default() }).await.unwrap();
    let m = material(&db, b).await.unwrap();
    assert_eq!((mat(&m, 11).reserviert_andere, mat(&m, 11).fehlt), (d("4"), d("2")));
    confirm(&db, &store, &actor(), b).await.unwrap();
    let m = material(&db, b).await.unwrap();
    assert_eq!((mat(&m, 11).reserviert, mat(&m, 11).fehlt), (d("3"), d("2")));
    let m = material(&db, a).await.unwrap();
    assert_eq!(mat(&m, 11).fehlt, d("0"), "the earlier AB keeps its claim");
    // missing parts go on the order list only on request
    assert_eq!(count(&db, "SELECT COUNT(*) FROM bestellen").await, 0);
    let created = order_missing(&db, &actor(), a, Some(&[12])).await.unwrap();
    assert_eq!(created.len(), 1);
    let o = db.query_one("SELECT BauteilVariante_ID, Projekt_ID, Status FROM bestellen", &[]).await.unwrap().unwrap();
    assert_eq!((o.int("bauteilvariante_id"), o.int("projekt_id"), o.int("status")), (Some(12), Some(40), Some(0)));
    // reservation rows only end, never change otherwise
    assert!(db.execute_raw("UPDATE elager_kundenab_reservierung SET Menge = 1").await.is_err());
    assert!(db.execute_raw("DELETE FROM elager_kundenab_reservierung").await.is_err());
    assert!(reserve(&db, &actor(), a).await.is_err(), "already reserved");
    let m = release(&db, &actor(), a).await.unwrap();
    assert!(!m.reserviert);
    assert!(reserve(&db, &actor(), a).await.unwrap().reserviert);
    // AB → invoice: two clicks make one invoice
    let who = actor();
    let (x, y) = tokio::join!(to_invoice(&db, &who, a, false, None), to_invoice(&db, &who, a, false, None));
    assert!(x.is_ok() != y.is_ok(), "exactly one invoice: {x:?} {y:?}");
    let rid = x.or(y).unwrap().rechnung_id;
    let inv = invoice::get(&db, rid).await.unwrap();
    assert_eq!(inv.status, invoice::DRAFT);
    assert_eq!(inv.auftrag_nummer.as_deref(), Some(c.nummer.as_str()));
    assert_eq!(inv.projekt_id, Some(40));
    assert_eq!(inv.summen.brutto, get(&db, a).await.unwrap().summe_brutto.unwrap());
    let ab = get(&db, a).await.unwrap();
    assert_eq!(ab.status, INVOICED);
    assert_eq!(ab.rechnungen.iter().map(|r| r.id).collect::<Vec<_>>(), vec![rid]);
    assert!(ab.reservierungen.iter().all(|r| r.status == "aufgeloest"), "released with the invoice");
    let m = material(&db, b).await.unwrap();
    assert_eq!(mat(&m, 11).fehlt, d("0"), "the stock is free for the next AB");
    assert!(cancel(&db, &actor(), a, None).await.unwrap_err().to_string().contains("Rechnung"), "not while its invoice is valid");
    let pv = invoice::preview_as(&db, &store, rid, "test").await.unwrap();
    assert!(pv.starts_with(b"%PDF-"));
    // deleting the invoice draft brings the AB back
    invoice::delete_draft(&db, &actor(), rid).await.unwrap();
    assert_eq!(get(&db, a).await.unwrap().status, CONFIRMED);
    let m = material(&db, a).await.unwrap();
    assert!(m.reserviert, "the claims are made anew: {m:?}");
    assert_eq!((mat(&m, 11).reserviert, mat(&m, 12).reserviert), (d("4"), d("2")));
    // claimed after AB b now: b comes first for the 5 pieces of variant 11
    assert_eq!((mat(&m, 11).reserviert_andere, mat(&m, 11).fehlt), (d("3"), d("2")));
    let rid = to_invoice(&db, &actor(), a, false, None).await.unwrap().rechnung_id;
    let issued = invoice::issue(&db, &store, &actor(), rid).await.unwrap();
    assert!(issued.nummer.starts_with("RE"));
    assert!(to_invoice(&db, &actor(), a, false, None).await.is_err(), "second invoice only on request");
    let err = order_missing(&db, &actor(), a, None).await.unwrap_err();
    assert!(err.to_string().contains("berechnet"), "nothing to order for an invoiced AB: {err}");
    let rows = list(&db, &ListFilter { projekt_id: Some(40), ..Default::default() }).await.unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![a]);
}

#[tokio::test]
async fn offer_is_never_invoiced_twice_unasked() {
    let (_dir, db, store) = setup(true).await;
    let offer = |name: &'static str| offer::NewOffer { adr_id: Some(1), positionen: Some(vec![li(name, "1", "100")]), ..Default::default() };
    // order 1: offer → invoice directly, then offer → AB → invoice
    let o1 = offer::create(&db, &actor(), &offer("Gerät A")).await.unwrap();
    offer::finalize(&db, &store, &actor(), o1).await.unwrap();
    let re1 = offer::to_invoice(&db, &actor(), o1, false, false).await.unwrap();
    let err = from_offer(&db, &actor(), o1, false, false).await.unwrap_err();
    assert!(err.to_string().contains("schon mit der Rechnung") && err.to_string().contains("erneut"), "{err}");
    let ab1 = from_offer(&db, &actor(), o1, true, false).await.unwrap();
    confirm(&db, &store, &actor(), ab1).await.unwrap();
    let err = to_invoice(&db, &actor(), ab1, false, None).await.unwrap_err();
    assert!(err.to_string().contains("schon mit der Rechnung"), "{err}");
    let r = to_invoice(&db, &actor(), ab1, true, None).await.unwrap();
    assert_ne!(r.rechnung_id, re1);
    // the AB's own invoice does not count against it: a deleted draft makes room again
    invoice::delete_draft(&db, &actor(), r.rechnung_id).await.unwrap();
    invoice::delete_draft(&db, &actor(), re1).await.unwrap();
    assert!(to_invoice(&db, &actor(), ab1, false, None).await.is_ok(), "no other invoice of the offer left");
    // order 2: offer → AB → invoice, then the offer directly
    let o2 = offer::create(&db, &actor(), &offer("Gerät B")).await.unwrap();
    offer::finalize(&db, &store, &actor(), o2).await.unwrap();
    let ab2 = from_offer(&db, &actor(), o2, false, false).await.unwrap();
    confirm(&db, &store, &actor(), ab2).await.unwrap();
    to_invoice(&db, &actor(), ab2, false, None).await.unwrap();
    let err = offer::to_invoice(&db, &actor(), o2, false, false).await.unwrap_err();
    assert!(err.to_string().contains("erneut"), "{err}");
    // a second AB of an invoiced offer asks, too
    assert!(from_offer(&db, &actor(), o2, false, false).await.is_err());
}

#[tokio::test]
async fn withdrawals_consume_the_claims() {
    let (_dir, db, store) = setup(true).await;
    db.execute_raw(
        "INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (2, 1, 'Widerstand'); \
         INSERT INTO bauteilvariante (ID, Bauteil_ID, Bezeichnung) VALUES (11, 2, '10k 0603'); \
         INSERT INTO kiste (ID, Bezeichnung) VALUES (1, 'Kiste 1'); \
         INSERT INTO bauteilkiste (ID, Bauteil_ID, BauteilVariante_ID, Kiste_ID, Menge, Status) VALUES (1, 2, 11, 1, 20, 0); \
         INSERT INTO projekt (ID, Bezeichnung, VPreis, Adr_ID) VALUES (50, 'Lichtsteuerung', 10, 1)",
    )
    .await
    .unwrap();
    let mut l = ab_li("Widerstand 10k", "10", "0.10");
    l.bauteilvariante_id = Some(11);
    let a1 = create(&db, &actor(), &NewAb { projekt_id: Some(50), projekt_positionen: ProjectLines::Keine, positionen: Some(vec![l.clone()]), ..Default::default() }).await.unwrap();
    let a2 = create(&db, &actor(), &NewAb { adr_id: Some(1), positionen: Some(vec![l]), ..Default::default() }).await.unwrap();
    confirm(&db, &store, &actor(), a1).await.unwrap();
    confirm(&db, &store, &actor(), a2).await.unwrap();
    assert_eq!(mat(&material(&db, a2).await.unwrap(), 11).fehlt, d("0"));
    // 10 pieces taken out for AB 1's project: its claim is used up, not counted twice
    crate::domain::stock::book(
        &db,
        &actor(),
        &crate::domain::stock::Booking { bauteilkiste_id: Some(1), delta: -10.0, projekt_id: Some(50), reason: Some("Fertigung".into()), ..Default::default() },
    )
    .await
    .unwrap();
    let m1 = material(&db, a1).await.unwrap();
    assert_eq!((mat(&m1, 11).entnommen, mat(&m1, 11).reserviert, mat(&m1, 11).fehlt), (d("10"), d("0"), d("0")), "{m1:?}");
    let m2 = material(&db, a2).await.unwrap();
    assert_eq!((mat(&m2, 11).reserviert_andere, mat(&m2, 11).fehlt), (d("0"), d("0")), "{m2:?}");
    assert!(order_missing(&db, &actor(), a2, None).await.unwrap().is_empty(), "nothing over-ordered");
    // a withdrawal without the project consumes nothing
    crate::domain::stock::book(&db, &actor(), &crate::domain::stock::Booking { bauteilkiste_id: Some(1), delta: -5.0, ..Default::default() }).await.unwrap();
    assert_eq!(mat(&material(&db, a2).await.unwrap(), 11).fehlt, d("5"));
}

#[tokio::test]
async fn reservations_seen_at_the_part_and_on_withdrawal() {
    use crate::domain::ab_reservation as res;
    use crate::domain::stock::{book, book_checked, Booking};
    let (_dir, db, store) = setup(true).await;
    db.execute_raw(
        "INSERT INTO bauteil (ID, tree_typ_ID, Bezeichnung) VALUES (2, 1, 'Widerstand'); \
         INSERT INTO bauteilvariante (ID, Bauteil_ID, Bezeichnung) VALUES (11, 2, '10k 0603'), (12, 2, '22k 0603'); \
         INSERT INTO kiste (ID, Bezeichnung) VALUES (1, 'Kiste 1'); \
         INSERT INTO bauteilkiste (ID, Bauteil_ID, BauteilVariante_ID, Kiste_ID, Menge, Status) VALUES (1, 2, 11, 1, 20, 0), (2, 2, 12, 1, 3, 0); \
         INSERT INTO projekt (ID, Bezeichnung, VPreis, Adr_ID) VALUES (50, 'Lichtsteuerung', 10, 1)",
    )
    .await
    .unwrap();
    let line = |n: &str| {
        let mut l = ab_li("Widerstand 10k", n, "0.10");
        l.bauteilvariante_id = Some(11);
        l
    };
    assert!(res::of_variants(&db, None).await.unwrap().is_empty(), "nothing reserved yet");
    let a1 = create(&db, &actor(), &NewAb { projekt_id: Some(50), projekt_positionen: ProjectLines::Keine, positionen: Some(vec![line("8")]), ..Default::default() }).await.unwrap();
    let a2 = create(&db, &actor(), &NewAb { adr_id: Some(1), positionen: Some(vec![line("6")]), ..Default::default() }).await.unwrap();
    // a draft reserves nothing
    assert!(res::of_variant(&db, 11).await.unwrap().is_none());
    let n1 = confirm(&db, &store, &actor(), a1).await.unwrap();
    assert!(n1.warnung.is_none(), "covered: {:?}", n1.warnung);
    let n2 = confirm(&db, &store, &actor(), a2).await.unwrap().nummer;
    let n1 = n1.nummer;
    let r = res::of_variant(&db, 11).await.unwrap().unwrap();
    assert_eq!((r.bestand, r.reserviert, r.frei, r.bauteil_id), (d("20"), d("14"), d("6"), Some(2)));
    assert_eq!(r.auftraege.iter().map(|a| (a.kundenab_id, a.menge)).collect::<Vec<_>>(), vec![(a1, d("8")), (a2, d("6"))], "first confirmed first");
    assert_eq!(r.auftraege[0].nummer.as_deref(), Some(n1.as_str()));
    assert_eq!((r.auftraege[0].kunde.as_deref(), r.auftraege[0].projekt_id), (Some("Erika Mustermann"), Some(50)));
    assert!(res::of_variant(&db, 12).await.unwrap().is_none(), "another variant is not touched");
    // part detail, part list and box contents carry the figures
    let pd = crate::domain::parts::part_detail(&db, 2).await.unwrap();
    let v11 = pd.varianten.iter().find(|v| v.int("id") == Some(11)).unwrap();
    assert_eq!((v11.float("ab_reserviert"), v11.float("ab_frei")), (Some(14.0), Some(6.0)));
    assert!(matches!(v11.get("ab_auftraege"), Some(Value::Json(serde_json::Value::Array(l))) if l.len() == 2));
    let v12 = pd.varianten.iter().find(|v| v.int("id") == Some(12)).unwrap();
    assert!(v12.get("ab_reserviert").is_none(), "nothing reserved, nothing added");
    let page = crate::domain::parts::list_parts(&db, &Default::default()).await.unwrap();
    assert_eq!(page.rows.iter().find(|p| p.int("id") == Some(2)).and_then(|p| p.float("ab_reserviert")), Some(14.0));
    let mut boxed = crate::domain::misc::box_contents(&db, Some(1)).await.unwrap();
    assert_eq!(boxed.iter().find(|e| e.int("id") == Some(1)).and_then(|e| e.float("ab_frei")), Some(6.0));
    res::redact_rows(&mut boxed);
    let Some(Value::Json(j)) = boxed.iter().find(|e| e.int("id") == Some(1)).unwrap().get("ab_auftraege") else { panic!("list") };
    assert_eq!(j, &serde_json::json!([{"menge": "8"}, {"menge": "6"}]), "only quantities without the right");
    let mut j = serde_json::json!({"varianten": [{"ab_auftraege": [{"kundenab_id": 1, "nummer": "AB", "kunde": "X", "menge": "2"}]}]});
    res::redact_json(&mut j);
    assert_eq!(j, serde_json::json!({"varianten": [{"ab_auftraege": [{"menge": "2"}]}]}));
    // EleLa's reserved quantity stays untouched
    assert_eq!(count(&db, "SELECT COUNT(*) FROM bauteilkiste WHERE MengeRes IS NOT NULL AND MengeRes <> 0").await, 0);
    // a withdrawal within the free quantity: no warning
    let out = |n: f64, p: Option<i64>| Booking { bauteilkiste_id: Some(1), delta: -n, projekt_id: p, ..Default::default() };
    assert!(book(&db, &actor(), &out(4.0, None)).await.unwrap().warnung.is_none());
    // for AB 1's project: consumes its claim (8 → 3), the free quantity stays 2
    assert!(book(&db, &actor(), &out(5.0, Some(50))).await.unwrap().warnung.is_none());
    let r = res::of_variant(&db, 11).await.unwrap().unwrap();
    assert_eq!((r.bestand, r.reserviert, r.frei), (d("11"), d("9"), d("2")));
    // over the free quantity: booked, with a warning naming the ABs
    let b = book(&db, &actor(), &out(4.0, None)).await.unwrap();
    assert_eq!(b.menge_nachher, 7.0, "booked all the same");
    let w = b.warnung.expect("warning");
    assert!(w.contains(&format!("{n1} (Erika Mustermann): 3 Stück")) && w.contains(&format!("{n2} (Erika Mustermann): 6 Stück")) && w.contains("frei jetzt -2"), "{w}");
    // without the right for sales documents: quantities only
    let w = book_checked(&db, &actor(), &out(1.0, None), false).await.unwrap().warnung.expect("warning");
    assert!(!w.contains("AB") && !w.contains("Erika") && w.contains("9 Stück in 2"), "{w}");
    // the AB's own project takes the rest of its claim: not warned about
    assert!(book(&db, &actor(), &out(3.0, Some(50))).await.unwrap().warnung.is_none());
    let r = res::of_variant(&db, 11).await.unwrap().unwrap();
    assert_eq!((r.bestand, r.reserviert, r.frei), (d("3"), d("6"), d("-3")));
    assert_eq!(r.auftraege.iter().map(|a| a.kundenab_id).collect::<Vec<_>>(), vec![a2], "AB 1's claim is used up");
    // a third AB that cannot be covered: confirmed with a warning naming who holds the stock
    let a3 = create(&db, &actor(), &NewAb { adr_id: Some(1), positionen: Some(vec![line("2")]), ..Default::default() }).await.unwrap();
    let c3 = confirm(&db, &store, &actor(), a3).await.unwrap();
    let w = c3.warnung.expect("shortage");
    assert!(w.starts_with("Material nicht gedeckt: Widerstand / 10k 0603 fehlt 2") && w.contains(&format!("{n2} (Erika Mustermann): 6 Stück")) && !w.contains(&c3.nummer), "{w}");
    // released when cancelled or invoiced
    cancel(&db, &actor(), a2, None).await.unwrap();
    let r = res::of_variant(&db, 11).await.unwrap().unwrap();
    assert_eq!((r.reserviert, r.auftraege.iter().map(|a| a.kundenab_id).collect::<Vec<_>>()), (d("2"), vec![a3]));
    to_invoice(&db, &actor(), a3, false, None).await.unwrap();
    to_invoice(&db, &actor(), a1, false, None).await.unwrap();
    assert!(res::of_variant(&db, 11).await.unwrap().is_none(), "nothing reserved any more");
    assert!(book(&db, &actor(), &out(3.0, None)).await.unwrap().warnung.is_none());
}

#[tokio::test]
async fn down_payment_is_deducted_on_the_invoice() {
    let (_dir, db, store) = setup(false).await;
    let mut red = ab_li("Fachbuch", "1", "50");
    red.ust_stufe = Some("ermaessigt".into());
    let id = create(
        &db,
        &actor(),
        &NewAb { adr_id: Some(1), anzahlung_art: Some("prozent".into()), anzahlung_wert: Some(d("30")), positionen: Some(vec![ab_li("Reparatur", "1", "100"), red]), ..Default::default() },
    )
    .await
    .unwrap();
    let c = confirm(&db, &store, &actor(), id).await.unwrap();
    // 119.00 + 53.50 = 172.50, 30 % = 51.75
    assert_eq!((c.summe_brutto, c.anzahlung_betrag), (d("172.50"), Some(d("51.75"))));
    let r = to_invoice(&db, &actor(), id, false, None).await.unwrap();
    assert_eq!(r.anzahlung_abgezogen, Some(d("51.75")));
    assert!(r.warnung.as_deref().unwrap_or("").contains("prüfen"), "{r:?}");
    let inv = invoice::get(&db, r.rechnung_id).await.unwrap();
    assert_eq!(inv.positionen.len(), 4, "one deduction line per VAT rate");
    let ded: Vec<_> = inv.positionen.iter().filter(|p| p.menge < Decimal::ZERO).collect();
    assert!(ded.iter().all(|p| p.bezeichnung == format!("abzüglich Anzahlung laut Auftragsbestätigung {}", c.nummer)));
    let rest = inv.summen.brutto;
    assert!((rest - d("120.75")).abs() <= d("0.02"), "172.50 − 51.75 ≈ {rest}");
    // without the deduction: a warning
    invoice::delete_draft(&db, &actor(), r.rechnung_id).await.unwrap();
    let r = to_invoice(&db, &actor(), id, false, Some(false)).await.unwrap();
    assert_eq!(r.anzahlung_abgezogen, None);
    assert!(r.warnung.as_deref().unwrap_or("").contains("nicht abgezogen"), "{r:?}");
    assert_eq!(invoice::get(&db, r.rechnung_id).await.unwrap().summen.brutto, d("172.50"));
}

#[tokio::test]
async fn device_count_follows_the_device_line() {
    let (_dir, db, _store) = setup(true).await;
    device(&db).await;
    let id = create(&db, &actor(), &NewAb { projekt_id: Some(40), ..Default::default() }).await.unwrap();
    assert_eq!(get(&db, id).await.unwrap().fertigung_menge, Some(d("1")));
    let mut lines: Vec<AbLineInput> = get(&db, id)
        .await
        .unwrap()
        .positionen
        .iter()
        .map(|l| AbLineInput { bauteilvariante_id: l.bauteilvariante_id, ..ab_li(&l.bezeichnung, "3", &l.einzelpreis.to_string()) })
        .collect();
    update_draft(&db, &actor(), id, &DraftPatch { positionen: Some(lines.clone()), ..Default::default() }).await.unwrap();
    assert_eq!(get(&db, id).await.unwrap().fertigung_menge, Some(d("3")), "synced from the device line");
    let m = material(&db, id).await.unwrap();
    assert_eq!(mat(&m, 11).bedarf, d("6"));
    // an explicit count wins
    lines[0].menge = d("4");
    update_draft(&db, &actor(), id, &DraftPatch { positionen: Some(lines), fertigung_menge: Some(Some(d("2"))), ..Default::default() }).await.unwrap();
    assert_eq!(get(&db, id).await.unwrap().fertigung_menge, Some(d("2")));
    // BOM lines and a device count exclude each other
    let err = create(&db, &actor(), &NewAb { projekt_id: Some(40), projekt_positionen: ProjectLines::Stueckliste, fertigung_menge: Some(d("2")), ..Default::default() }).await.unwrap_err();
    assert!(err.to_string().contains("doppelt"), "{err}");
    let bom = create(&db, &actor(), &NewAb { projekt_id: Some(40), projekt_positionen: ProjectLines::Stueckliste, ..Default::default() }).await.unwrap();
    update_draft(&db, &actor(), bom, &DraftPatch { fertigung_menge: Some(Some(d("5"))), ..Default::default() }).await.unwrap();
    let m = material(&db, bom).await.unwrap();
    assert_eq!(mat(&m, 11).bedarf, d("2"), "the BOM lines once, the count ignored: {m:?}");
    assert_eq!(mat(&m, 11).davon_stueckliste, d("0"));
}

#[tokio::test]
async fn list_shows_gross_for_drafts_too() {
    let (_dir, db, store) = setup(false).await;
    let a = create(&db, &actor(), &NewAb { adr_id: Some(1), positionen: Some(vec![ab_li("Reparatur", "1", "100")]), ..Default::default() }).await.unwrap();
    let b = create(&db, &actor(), &NewAb { adr_id: Some(1), positionen: Some(vec![ab_li("Gerät", "2", "50")]), ..Default::default() }).await.unwrap();
    confirm(&db, &store, &actor(), b).await.unwrap();
    let rows = list(&db, &Default::default()).await.unwrap();
    let ra = rows.iter().find(|r| r.id == a).unwrap();
    let rb = rows.iter().find(|r| r.id == b).unwrap();
    assert_eq!((ra.netto, ra.brutto, ra.betrag), (Some(d("100")), Some(d("119")), Some(d("119"))));
    assert_eq!((rb.netto, rb.brutto, rb.betrag), (Some(d("100")), Some(d("119")), Some(d("119"))));
}

#[tokio::test]
async fn numbers_are_gap_free_under_load() {
    let (_dir, db, store) = setup(true).await;
    let mut ids = Vec::new();
    for i in 0..4 {
        ids.push(create(&db, &actor(), &NewAb { adr_id: Some(1), positionen: Some(vec![ab_li(&format!("Teil {i}"), "1", "10")]), ..Default::default() }).await.unwrap());
    }
    // a refused confirmation takes no number
    let empty = create(&db, &actor(), &NewAb { adr_id: Some(1), ..Default::default() }).await.unwrap();
    assert!(confirm(&db, &store, &actor(), empty).await.unwrap_err().to_string().contains("keine Positionen"));
    let who = actor();
    let (a, b, c, e) = tokio::join!(
        confirm(&db, &store, &who, ids[0]),
        confirm(&db, &store, &who, ids[1]),
        confirm(&db, &store, &who, ids[2]),
        confirm(&db, &store, &who, ids[3])
    );
    let mut n: Vec<String> = [a, b, c, e].into_iter().map(|r| r.unwrap().nummer).collect();
    n.sort();
    assert_eq!(n, (1..=4).map(|i| format!("AB{}-{i:04}", year())).collect::<Vec<_>>());
    // offers and invoices keep their own ranges
    assert_eq!(count(&db, "SELECT COUNT(*) FROM elager_rechnung").await, 0);
}

#[tokio::test]
async fn settings_and_mail() {
    let (_dir, db, store) = setup(true).await;
    assert_eq!(settings(&db).await.unwrap(), Settings::default());
    let s = Settings { mail_betreff: Some("Ihre Bestellung – AB {{nummer}}".into()), ..Default::default() };
    assert_eq!(save_settings(&db, &actor(), &s).await.unwrap(), s);
    let id = create(
        &db,
        &actor(),
        &NewAb { adr_id: Some(1), liefertermin: Some(crate::domain::today() + chrono::Days::new(7)), positionen: Some(vec![ab_li("Gerät", "1", "50")]), ..Default::default() },
    )
    .await
    .unwrap();
    let p = prepare(&db, Default::default(), &actor(), id).await.unwrap();
    assert!(p.entwurf);
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("erika@example.com", "adresse"));
    assert_eq!(p.betreff, "Ihre Bestellung – AB {{nummer}}");
    let (cfg, stub) = crate::mail::Config::stub("auftrag@example.org", true);
    let req = SendRequest { confirm: true, ..Default::default() };
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { confirm: false, ..req.clone() }).await.is_err());
    let err = send(&db, &store, Ok(cfg.clone()), &actor(), id, &req).await.unwrap_err();
    assert!(err.to_string().contains("bestaetigen"), "{err}");
    // a bad recipient never confirms the draft
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { an: Some("kein-empfaenger".into()), bestaetigen: true, ..req.clone() }).await.is_err());
    assert_eq!(get(&db, id).await.unwrap().status, DRAFT);
    let r = send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { bestaetigen: true, ..req.clone() }).await.unwrap();
    assert_eq!(r.nummer, format!("AB{}-0001", year()));
    assert_eq!(r.bcc.as_deref(), Some("auftrag@example.org"));
    let msgs = stub.messages().await;
    assert_eq!(msgs.len(), 1);
    assert!(msgs[0].1.contains(&format!("AB AB{}-0001", year())), "placeholders filled after confirming");
    assert!(msgs[0].0.to().iter().any(|a| a.to_string() == "auftrag@example.org"), "BCC in the envelope");
    let o = get(&db, id).await.unwrap();
    assert_eq!(o.status, CONFIRMED);
    assert!(o.versendet);
    assert_eq!(o.versand.len(), 1);
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), id, &req).await.is_err(), "again only on request");
    let (bad, _) = crate::mail::Config::stub("auftrag@example.org", false);
    assert!(send(&db, &store, Ok(bad), &actor(), id, &SendRequest { erneut: true, bcc: Some(false), ..req.clone() }).await.is_err());
    let l = get(&db, id).await.unwrap().versand;
    assert!(l.len() == 2 && !l[0].ok && l[1].ok, "{l:?}");
    assert!(db.execute_raw("DELETE FROM elager_kundenab_versand").await.is_err(), "append-only");
    cancel(&db, &actor(), id, None).await.unwrap();
    assert!(send(&db, &store, Ok(cfg), &actor(), id, &SendRequest { erneut: true, ..req }).await.unwrap_err().to_string().contains("storniert"));
}

// ---------------------------------------------------------------------------
// PostgreSQL and MariaDB (called by invoice_tests::server_suite after the
// offer suite: company, adr 1 and EleLa's kosten exist)
// ---------------------------------------------------------------------------

pub(crate) async fn server_suite(db: &Db, store: &Store) {
    assert!(matches!(db.backend, Backend::Postgres | Backend::MySql));
    let oid = offer::create(db, &actor(), &offer::NewOffer { adr_id: Some(1), positionen: Some(vec![li("Reparatur", "2", "60.25"), li("Kabel", "1", "5")]), ..Default::default() })
        .await
        .unwrap();
    offer::finalize(db, store, &actor(), oid).await.unwrap();
    let id = from_offer(db, &actor(), oid, false, false).await.unwrap();
    let ab = get(db, id).await.unwrap();
    let mut lines: Vec<AbLineInput> = ab
        .positionen
        .iter()
        .map(|l| AbLineInput { angebotpos_id: l.angebotpos_id, ..ab_li(&l.bezeichnung, &l.menge.to_string(), &l.einzelpreis.to_string()) })
        .collect();
    lines[0].menge = d("3");
    lines.pop();
    update_draft(db, &actor(), id, &DraftPatch { positionen: Some(lines), anzahlung_art: Some(Some("betrag".into())), anzahlung_wert: Some(Some(d("50"))), ..Default::default() })
        .await
        .unwrap();
    let ab = get(db, id).await.unwrap();
    assert_eq!(ab.positionen[0].abweichung.as_ref().unwrap().art, vec!["menge"]);
    assert_eq!(ab.entfallen.len(), 1);
    let c = confirm(db, store, &actor(), id).await.unwrap();
    assert_eq!(c.nummer, format!("AB{}-0001", year()));
    assert_eq!(c.anzahlung_betrag, Some(d("50")));
    assert!(c.warnung.is_none(), "no material, nothing missing");
    // no variant lines: nothing reserved (the query runs on the server backends too)
    assert!(crate::domain::ab_reservation::of_variants(db, None).await.unwrap().is_empty());
    assert_eq!(get(db, id).await.unwrap().summe_brutto, Some(d("180.75")));
    assert!(db.execute_raw(&format!("UPDATE elager_kundenab SET Kunde_Name = 'X' WHERE ID = {id}")).await.is_err(), "locked");
    assert!(db.execute_raw("UPDATE elager_kundenabpos SET Menge = 9").await.is_err(), "lines locked");
    let (cfg, stub) = crate::mail::Config::stub("rechnung@example.org", true);
    db.execute_raw("UPDATE adr SET EMail = 'erika@example.com' WHERE ID = 1").await.unwrap();
    send(db, store, Ok(cfg), &actor(), id, &SendRequest { confirm: true, ..Default::default() }).await.unwrap();
    assert_eq!(stub.messages().await.len(), 1);
    let r = to_invoice(db, &actor(), id, false, None).await.unwrap();
    assert_eq!(r.anzahlung_abgezogen, Some(d("50")));
    let rid = r.rechnung_id;
    let inv = invoice::get(db, rid).await.unwrap();
    assert_eq!(inv.auftrag_nummer.as_deref(), Some(c.nummer.as_str()));
    assert_eq!(inv.summen.brutto, d("130.75"), "180.75 less the down payment of 50");
    assert_eq!(get(db, id).await.unwrap().status, INVOICED);
    invoice::delete_draft(db, &actor(), rid).await.unwrap();
    assert_eq!(get(db, id).await.unwrap().status, CONFIRMED);
    assert_eq!(cancel(db, &actor(), id, Some("Test")).await.unwrap().status, CANCELLED);
    let draft = create(db, &actor(), &NewAb { adr_id: Some(1), positionen: Some(vec![ab_li("X", "1", "1")]), ..Default::default() }).await.unwrap();
    assert!(material(db, draft).await.unwrap().zeilen.is_empty());
    delete_draft(db, &actor(), draft).await.unwrap();
    assert!(list(db, &Default::default()).await.unwrap().iter().all(|r| r.id != draft));
}
