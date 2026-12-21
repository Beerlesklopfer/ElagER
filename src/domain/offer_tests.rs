// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Offers on SQLite (EleLa's reference schema with `kosten`/`kostenpos`):
//! drafts, finalizing with number and PDF, locks, versions, offer → invoice,
//! e-mail through the stub transport. Invented data, no network.

use super::*;
use crate::db::{test_db, Backend};
use crate::domain::invoice::DIR_NAME;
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

async fn setup(small_business: bool) -> (tempfile::TempDir, Db, Store) {
    let dir = tempfile::tempdir().unwrap();
    let db = test_db(dir.path()).await;
    db.execute_raw(&format!(
        "INSERT INTO elager_firma (Gueltig_Ab, Name, Strasse, PLZ, Ort, Land, Email, Steuernummer, Kleinunternehmer, Zahlungsziel_Tage) VALUES \
         ('2020-01-01', 'Musterwerkstatt Elektronik', 'Beispielweg 1', '12345', 'Musterstadt', 'DE', 'angebot@example.org', '123/456/78901', {}, 14)",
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
    db.execute_raw("INSERT INTO projekt (ID, Bezeichnung, VPreis, Adr_ID) VALUES (40, 'Gitarrenverstärker', 499.5, 1)").await.unwrap();
    db.execute_raw(
        "INSERT INTO elager_bankkonto (Bezeichnung, Bank, IBAN, BIC, Auf_Rechnung, Standard, Aktiv, Reihenfolge) VALUES \
         ('Geschäftskonto', 'Beispielbank', 'DE02120300000000202051', 'BYLADEM1001', 1, 1, 1, 1)",
    )
    .await
    .unwrap();
    let store = Store { root: dir.path().join(DIR_NAME) };
    (dir, db, store)
}

async fn count(db: &Db, sql: &str) -> i64 {
    db.scalar(sql, &[]).await.unwrap().as_i64().unwrap_or(0)
}

#[test]
fn status_shown() {
    let today = NaiveDate::from_ymd_opt(2026, 12, 17).unwrap();
    let past = NaiveDate::from_ymd_opt(2026, 12, 16).unwrap();
    assert_eq!(shown_status(OPEN, Some(past), today), EXPIRED);
    assert_eq!(shown_status(OPEN, Some(today), today), OPEN);
    assert_eq!(shown_status(ACCEPTED, Some(past), today), ACCEPTED);
    assert_eq!(shown_status(DRAFT, None, today), DRAFT);
}

#[test]
fn mail_values_of_a_draft_keep_placeholders() {
    let o = Offer {
        id: 1,
        nummer: None,
        stamm_nummer: None,
        fassung: 1,
        vorgaenger_id: None,
        bezeichnung: "Angebot Verstärker".into(),
        status: DRAFT.into(),
        status_anzeige: DRAFT.into(),
        abgelaufen: false,
        datum: None,
        gueltig_bis: None,
        gueltig_bis_vorschlag: None,
        status_am: None,
        adr_id: None,
        kunde: Party { name: "Erika Mustermann".into(), ..Default::default() },
        kunde_nr: None,
        projekt_id: None,
        projekt_name: None,
        einleitung: None,
        einleitung_standard: DEFAULT_INTRO.into(),
        schluss: None,
        schluss_standard: DEFAULT_CLOSING.into(),
        kleinunternehmer: true,
        summe_netto: None,
        summe_ust: None,
        summe_brutto: None,
        summen: einvoice::totals(&[], true),
        datei: None,
        sha256: None,
        erstellt_von: None,
        abgeschlossen_von: None,
        abgeschlossen_am: None,
        positionen: Vec::new(),
        pruefung: Vec::new(),
        fassungen: Vec::new(),
        ersetzt_durch: None,
        rechnungen: Vec::new(),
        versand: Vec::new(),
        entwuerfe: Vec::new(),
    };
    let v = values(&o, "Musterwerkstatt", "Hallo Erika,");
    let t = render(DEFAULT_TEXT, &v);
    assert!(t.starts_with("Hallo Erika,"), "{t}");
    assert!(t.contains("Angebot {{nummer}} vom {{datum}}"), "number and date stay for the send: {t}");
    assert_eq!(render_subject(DEFAULT_SUBJECT, &v), "Angebot {{nummer}}");
}

#[tokio::test]
async fn draft_finalize_lock_and_eleela_rows() {
    let (_dir, db, store) = setup(true).await;
    // a supplier is no customer
    let err = create(&db, &actor(), &NewOffer { adr_id: Some(2), ..Default::default() }).await.unwrap_err();
    assert!(err.to_string().contains("nicht als Kunde"), "{err}");
    let id = create(
        &db,
        &actor(),
        &NewOffer { projekt_id: Some(40), positionen: Some(vec![{ let mut l = li("Arbeitszeit", "2", "45"); l.einheit = Some("HUR".into()); l }]), ..Default::default() },
    )
    .await
    .unwrap();
    let o = get(&db, id).await.unwrap();
    assert_eq!(o.status, DRAFT);
    assert_eq!(o.adr_id, Some(1), "the project's customer");
    assert_eq!(o.bezeichnung, "Angebot Gitarrenverstärker");
    assert_eq!(o.kunde.land, "DE");
    assert_eq!(o.positionen.len(), 2);
    assert_eq!(o.summen.brutto, d("589.50"));
    assert!(o.pruefung.is_empty(), "{:?}", o.pruefung);
    assert!(o.gueltig_bis_vorschlag.is_some());
    // EleLa sees the offer: kosten with its lines in kostenpos
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM kostenpos WHERE Kosten_ID = {id}")).await, 2);
    let k = db.query_one(&format!("SELECT Bezeichnung, Adr_ID, Projekt_ID, IDGUID FROM kosten WHERE ID = {id}"), &[]).await.unwrap().unwrap();
    assert_eq!(k.int("adr_id"), Some(1));
    assert!(k.text("idguid").is_some(), "stamped like EleLa");
    let vp = db.scalar(&format!("SELECT VPSum FROM kostenpos WHERE Kosten_ID = {id} AND Nr = 1"), &[]).await.unwrap();
    assert!(matches!(vp, Value::Float(f) if (f - 90.0).abs() < 1e-9), "{vp:?}");
    // a small business never puts VAT on an offer
    let mut bad = li("X", "1", "1");
    bad.ust_kategorie = Some("S".into());
    assert!(update_draft(&db, &actor(), id, &DraftPatch { positionen: Some(vec![bad]), ..Default::default() }).await.is_err());
    // replacing the lines replaces EleLa's lines too
    update_draft(
        &db,
        &actor(),
        id,
        &DraftPatch { positionen: Some(vec![li("Verstärker", "1", "499.50")]), schluss: Some(Some("Lieferzeit 2 Wochen.".into())), ..Default::default() },
    )
    .await
    .unwrap();
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM kostenpos WHERE Kosten_ID = {id}")).await, 1);
    let pv = preview(&db, &store, id).await.unwrap();
    assert!(pv.starts_with(b"%PDF-"));
    // finalize: number, PDF, mirror in kosten
    let f = finalize(&db, &store, &actor(), id).await.unwrap();
    assert_eq!(f.nummer, format!("AN{}-0001", year()));
    let o = get(&db, id).await.unwrap();
    assert_eq!((o.status.as_str(), o.summe_brutto), (OPEN, Some(d("499.50"))));
    assert_eq!(o.schluss.as_deref(), Some("Lieferzeit 2 Wochen."));
    assert_eq!(o.einleitung.as_deref(), Some(DEFAULT_INTRO), "the printed text is kept");
    let (name, bytes) = pdf(&db, &store, id).await.unwrap();
    assert_eq!(name, format!("AN{}-0001.pdf", year()));
    assert!(bytes.starts_with(b"%PDF-"));
    assert!(db.scalar(&format!("SELECT DAngebot FROM kosten WHERE ID = {id}"), &[]).await.unwrap().to_text().is_some());
    // locked: no change through ElagER or SQL, only the status
    assert!(update_draft(&db, &actor(), id, &DraftPatch { bezeichnung: Some("Neu".into()), ..Default::default() }).await.is_err());
    assert!(db.execute_raw(&format!("UPDATE elager_angebot SET Kunde_Name = 'X' WHERE Kosten_ID = {id}")).await.is_err(), "header locked");
    assert!(db.execute_raw("UPDATE elager_angebotpos SET Bezeichnung = 'X'").await.is_err(), "lines locked");
    assert!(db.execute_raw(&format!("DELETE FROM elager_angebot WHERE Kosten_ID = {id}")).await.is_err(), "never deleted");
    assert!(db.execute_raw(&format!("UPDATE elager_angebot SET Status = 'Entwurf' WHERE Kosten_ID = {id}")).await.is_err(), "no way back");
    assert!(delete_draft(&db, &actor(), id).await.is_err());
    assert!(finalize(&db, &store, &actor(), id).await.is_err(), "only once");
    let o = set_status(&db, Some(&store), &actor(), id, ACCEPTED, false).await.unwrap();
    assert_eq!(o.status, ACCEPTED);
    let o = set_status(&db, Some(&store), &actor(), id, REJECTED, false).await.unwrap();
    assert_eq!(o.status_anzeige, REJECTED);
    assert!(set_status(&db, Some(&store), &actor(), id, DRAFT, false).await.is_err());
    // a deleted draft leaves nothing behind (EleLa's rows included)
    let other = create(&db, &actor(), &NewOffer { adr_id: Some(1), positionen: Some(vec![li("A", "1", "1")]), ..Default::default() }).await.unwrap();
    delete_draft(&db, &actor(), other).await.unwrap();
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM kosten WHERE ID = {other}")).await, 0);
    assert_eq!(count(&db, &format!("SELECT COUNT(*) FROM kostenpos WHERE Kosten_ID = {other}")).await, 0);
    let rows = list(&db, &ListFilter { status: Some(REJECTED.into()), ..Default::default() }).await.unwrap();
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![id]);
}

#[tokio::test]
async fn versions_and_invoice() {
    let (_dir, db, store) = setup(false).await;
    let id = create(&db, &actor(), &NewOffer { adr_id: Some(1), bezeichnung: Some("Reparatur".into()), positionen: Some(vec![li("Reparatur", "1", "100")]), ..Default::default() })
        .await
        .unwrap();
    let o = get(&db, id).await.unwrap();
    assert_eq!(o.positionen[0].ust_kategorie, "S");
    assert_eq!(o.summen.brutto, d("119.00"));
    let f1 = finalize(&db, &store, &actor(), id).await.unwrap();
    // a changed offer is a new version; the old one stays as it was
    let v2 = new_version(&db, &actor(), id).await.unwrap();
    assert!(new_version(&db, &actor(), id).await.is_err(), "one draft per offer");
    update_draft(&db, &actor(), v2, &DraftPatch { positionen: Some(vec![li("Reparatur", "1", "90")]), ..Default::default() }).await.unwrap();
    let f2 = finalize(&db, &store, &actor(), v2).await.unwrap();
    assert_eq!(f2.nummer, format!("{}-2", f1.nummer));
    let old = get(&db, id).await.unwrap();
    assert_eq!(old.summe_brutto, Some(d("119.00")));
    assert_eq!(old.ersetzt_durch.as_ref().map(|r| r.id), Some(v2));
    assert_eq!(old.fassungen.len(), 2);
    let new = get(&db, v2).await.unwrap();
    assert_eq!((new.fassung, new.vorgaenger_id), (2, Some(id)));
    assert!(list(&db, &Default::default()).await.unwrap().iter().any(|r| r.id == id && r.ersetzt));
    // the finalized title is a snapshot: a change in EleLa only shows on drafts
    db.execute_raw(&format!("UPDATE kosten SET Bezeichnung = 'In EleLa geändert' WHERE ID = {id}")).await.unwrap();
    assert_eq!(get(&db, id).await.unwrap().bezeichnung, "Reparatur");
    // the old version: accepting, invoicing and sending need the explicit confirmation
    let err = set_status(&db, None, &actor(), id, ACCEPTED, false).await.unwrap_err();
    assert!(err.to_string().contains("ersetzt"), "{err}");
    assert!(to_invoice(&db, &actor(), id, false, false).await.unwrap_err().to_string().contains("trotz_ersetzt"));
    assert!(superseded(&get(&db, id).await.unwrap()).is_some());
    assert!(superseded(&get(&db, v2).await.unwrap()).is_none());
    assert_eq!(set_status(&db, None, &actor(), id, ACCEPTED, true).await.unwrap().status, ACCEPTED);
    set_status(&db, None, &actor(), id, OPEN, false).await.unwrap();
    // the number range of invoices is untouched by offers
    let next_offer = create(&db, &actor(), &NewOffer { adr_id: Some(1), positionen: Some(vec![li("B", "1", "1")]), ..Default::default() }).await.unwrap();
    assert_eq!(finalize(&db, &store, &actor(), next_offer).await.unwrap().nummer, format!("AN{}-0002", year()));
    // offer → invoice draft with all lines and the reference
    // two clicks at once make one invoice (one transaction with the offer locked)
    let who = actor();
    let (a, b) = tokio::join!(to_invoice(&db, &who, v2, false, false), to_invoice(&db, &who, v2, false, false));
    assert!(a.is_ok() != b.is_ok(), "exactly one invoice: {a:?} {b:?}");
    let rid = a.or(b).unwrap();
    let inv = invoice::get(&db, rid).await.unwrap();
    assert_eq!(inv.status, invoice::DRAFT);
    assert_eq!(inv.angebot_id, Some(v2));
    assert_eq!(inv.angebot_nummer.as_deref(), Some(f2.nummer.as_str()));
    assert_eq!(inv.summen.brutto, d("107.10"));
    assert_eq!(get(&db, v2).await.unwrap().status, ACCEPTED);
    assert_eq!(inv.kunde.name, get(&db, v2).await.unwrap().kunde.name, "the offer's customer snapshot");
    assert!(to_invoice(&db, &actor(), v2, false, false).await.is_err(), "second invoice only on request");
    assert!(to_invoice(&db, &actor(), v2, true, false).await.is_ok());
    let issued = invoice::issue(&db, &store, &actor(), rid).await.unwrap();
    assert!(issued.nummer.starts_with("RE"));
    let draft = create(&db, &actor(), &NewOffer { adr_id: Some(1), ..Default::default() }).await.unwrap();
    assert!(to_invoice(&db, &actor(), draft, false, false).await.is_err(), "no invoice from a draft");
}

#[tokio::test]
async fn settings_and_mail() {
    let (_dir, db, store) = setup(true).await;
    assert_eq!(settings(&db).await.unwrap(), Settings::default());
    let s = Settings { gueltig_tage: Some(14), mail_betreff: Some("Unser Angebot {{nummer}}".into()), ..Default::default() };
    assert_eq!(save_settings(&db, &actor(), &s).await.unwrap(), s);
    assert!(save_settings(&db, &actor(), &Settings { gueltig_tage: Some(0), ..Default::default() }).await.is_err());
    let id = create(&db, &actor(), &NewOffer { adr_id: Some(1), positionen: Some(vec![li("Gerät", "1", "50")]), ..Default::default() }).await.unwrap();
    assert_eq!(get(&db, id).await.unwrap().gueltig_bis_vorschlag, Some(crate::domain::today() + chrono::Days::new(14)));
    // recipients by purpose angebot before the address's e-mail
    let row = crate::domain::address_emails::AdrEmailInput { zweck: Some("angebot".into()), email: "einkauf@example.com".into(), ..Default::default() };
    crate::domain::address_emails::replace(&db, &actor(), 1, &[row]).await.unwrap();
    let p = prepare(&db, Default::default(), &actor(), id).await.unwrap();
    assert!(p.entwurf);
    assert_eq!((p.an.as_str(), p.an_quelle.as_str()), ("einkauf@example.com", "angebot"));
    assert_eq!(p.betreff, "Unser Angebot {{nummer}}");
    let (cfg, stub) = crate::mail::Config::stub("angebot@example.org", true);
    let req = SendRequest { confirm: true, betreff: Some(p.betreff.clone()), text: Some(p.text.clone()), ..Default::default() };
    let err = send(&db, &store, Ok(cfg.clone()), &actor(), id, &req).await.unwrap_err();
    assert!(err.to_string().contains("abschliessen"), "{err}");
    // a bad recipient, subject or text never finalizes the draft
    for bad in [
        SendRequest { an: Some("kein-empfaenger".into()), ..req.clone() },
        SendRequest { betreff: Some(" ".into()), ..req.clone() },
        SendRequest { text: Some("x".repeat(MAX_MAIL_TEXT + 1)), ..req.clone() },
        SendRequest { betreff: Some("x".repeat(250)), ..req.clone() },
    ] {
        let r = send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { abschliessen: true, ..bad }).await;
        assert!(r.is_err());
        assert_eq!(get(&db, id).await.unwrap().status, DRAFT, "still a draft after {r:?}");
    }
    let r = send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { abschliessen: true, ..req.clone() }).await.unwrap();
    assert_eq!(r.nummer, format!("AN{}-0001", year()));
    let msgs = stub.messages().await;
    assert_eq!(msgs.len(), 1);
    assert!(msgs[0].1.contains(&format!("Unser Angebot AN{}-0001", year())), "placeholders filled after finalizing");
    let o = get(&db, id).await.unwrap();
    assert_eq!(o.status, OPEN);
    assert_eq!(o.versand.len(), 1);
    assert!(send(&db, &store, Ok(cfg.clone()), &actor(), id, &req).await.is_err(), "again only on request");
    let (bad, _) = crate::mail::Config::stub("angebot@example.org", false);
    assert!(send(&db, &store, Ok(bad), &actor(), id, &SendRequest { erneut: true, ..req.clone() }).await.is_err());
    let l = get(&db, id).await.unwrap().versand;
    assert!(l.len() == 2 && !l[0].ok && l[1].ok, "{l:?}");
    assert!(db.execute_raw("DELETE FROM elager_angebot_versand").await.is_err(), "append-only");
    let row = list(&db, &Default::default()).await.unwrap().into_iter().find(|x| x.id == id).unwrap();
    assert_eq!(row.versand_anzahl, 1);
}

// ---------------------------------------------------------------------------
// PostgreSQL and MariaDB (called by invoice_tests::server_suite on a fresh
// database with the sales and offer tables, adr and projekt)
// ---------------------------------------------------------------------------

/// EleLa's `kosten`/`kostenpos` with the columns ElagER writes.
async fn server_tables(db: &Db) {
    for t in ["kostenpos", "kosten"] {
        db.execute_raw(&format!("DROP TABLE IF EXISTS {t}")).await.unwrap();
    }
    let (id, f) = match db.backend {
        Backend::Postgres => ("SERIAL PRIMARY KEY", "DOUBLE PRECISION"),
        _ => ("INTEGER NOT NULL AUTO_INCREMENT PRIMARY KEY", "DOUBLE"),
    };
    for s in [
        format!(
            "CREATE TABLE kosten (ID {id}, Projekt_ID INTEGER, Adr_ID INTEGER, AdrK_ID INTEGER, Bezeichnung VARCHAR(100) NOT NULL, Beschreibung TEXT, \
             Status INTEGER, Auftrag VARCHAR(50), GPreis {f}, DAngebot DATE, DGueltig DATE, DLief DATE, Rabatt {f}, IDGUID CHAR(38), IDGUIDT {f}, AendDatum TIMESTAMP NULL)"
        ),
        format!(
            "CREATE TABLE kostenpos (ID {id}, Projekt_ID INTEGER, Kosten_ID INTEGER NOT NULL, ProjektPos_ID INTEGER, Bauteil_ID INTEGER, BauteilVariante_ID INTEGER, \
             Nr INTEGER, Bezeichnung VARCHAR(100) NOT NULL, Beschreibung TEXT, Status INTEGER, Menge {f}, VPreis {f}, VPSum {f}, Art INTEGER, \
             IDGUID CHAR(38), IDGUIDT {f}, AendDatum TIMESTAMP NULL)"
        ),
    ] {
        db.execute_raw(&s).await.unwrap();
    }
    db.reload_schema().await.unwrap();
}

pub(crate) async fn server_suite(db: &Db, store: &Store) {
    server_tables(db).await;
    // the company and adr 1 (customer, K-7) exist already
    let id = create(db, &actor(), &NewOffer { adr_id: Some(1), bezeichnung: Some("Reparatur".into()), positionen: Some(vec![li("Reparatur", "2", "60.25")]), ..Default::default() })
        .await
        .unwrap();
    let o = get(db, id).await.unwrap();
    assert_eq!(o.summen.brutto, d("120.50"));
    assert_eq!(o.kunde_nr.as_deref(), Some("K-7"));
    let f = finalize(db, store, &actor(), id).await.unwrap();
    assert_eq!(f.nummer, format!("AN{}-0001", year()));
    assert!(db.execute_raw(&format!("UPDATE elager_angebot SET Kunde_Name = 'X' WHERE Kosten_ID = {id}")).await.is_err(), "locked");
    assert!(db.execute_raw("UPDATE elager_angebotpos SET Bezeichnung = 'X'").await.is_err(), "lines locked");
    let v2 = new_version(db, &actor(), id).await.unwrap();
    assert_eq!(finalize(db, store, &actor(), v2).await.unwrap().nummer, format!("{}-2", f.nummer));
    let rid = to_invoice(db, &actor(), v2, false, false).await.unwrap();
    assert_eq!(invoice::get(db, rid).await.unwrap().angebot_nummer.as_deref(), Some(format!("{}-2", f.nummer).as_str()));
    assert_eq!(get(db, v2).await.unwrap().status, ACCEPTED);
    let (cfg, stub) = crate::mail::Config::stub("rechnung@example.org", true);
    db.execute_raw("UPDATE adr SET EMail = 'erika@example.com' WHERE ID = 1").await.unwrap();
    assert!(send(db, store, Ok(cfg.clone()), &actor(), id, &SendRequest { confirm: true, ..Default::default() }).await.is_err(), "replaced by v2");
    send(db, store, Ok(cfg), &actor(), id, &SendRequest { confirm: true, trotz_ersetzt: true, ..Default::default() }).await.unwrap();
    assert_eq!(stub.messages().await.len(), 1);
    assert_eq!(get(db, id).await.unwrap().versand.len(), 1);
    let draft = create(db, &actor(), &NewOffer { adr_id: Some(1), positionen: Some(vec![li("X", "1", "1")]), ..Default::default() }).await.unwrap();
    delete_draft(db, &actor(), draft).await.unwrap();
    assert!(list(db, &Default::default()).await.unwrap().iter().all(|r| r.id != draft));
}

/// An offer mail stored as draft (the draft offer finalized as for sending),
/// with the signature; nothing logged as sent until the mail app sends it.
#[tokio::test]
async fn offer_draft_and_signature() {
    use crate::domain::doc_drafts;
    let (_dir, db, store) = setup(true).await;
    let id = create(&db, &actor(), &NewOffer { adr_id: Some(1), positionen: Some(vec![li("Gerät", "1", "50")]), ..Default::default() }).await.unwrap();
    crate::domain::mail_footer::save(&db, &actor(), Some("{{firma}}"), true).await.unwrap();
    let st = crate::mail::Status::default();
    let p = prepare(&db, st, &actor(), id).await.unwrap();
    assert!(p.text.ends_with("\n\n-- \nMusterwerkstatt Elektronik"), "{}", p.text);
    let (mut cfg, stub) = crate::mail::Config::stub("angebot@example.org", true);
    let fake = std::sync::Arc::new(tokio::sync::Mutex::new(crate::mailapp::store::fake::FakeStore::new(&[("INBOX", None)])));
    cfg.drafts_stub = Some(fake.clone());
    // finalizing (the number) needs the confirmation also for a draft mail
    let e = send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { entwurf: true, abschliessen: true, ..Default::default() }).await.unwrap_err().to_string();
    assert!(e.contains("confirm"), "{e}");
    assert_eq!(get(&db, id).await.unwrap().status, DRAFT, "nothing given for good");
    assert!(fake.lock().await.folders.get("Drafts").is_none(), "no draft stored");
    let r = send(&db, &store, Ok(cfg.clone()), &actor(), id, &SendRequest { entwurf: true, abschliessen: true, confirm: true, ..Default::default() }).await.unwrap();
    assert_eq!(r.entwurf_ordner.as_deref(), Some("Drafts"));
    assert!(stub.messages().await.is_empty());
    let o = get(&db, id).await.unwrap();
    assert_eq!(o.status, OPEN, "finalized as for sending");
    assert!(o.versand.is_empty());
    let raw = fake.lock().await.folders["Drafts"].messages.values().next().unwrap().1.clone();
    let (beleg, bid, token) = doc_drafts::header_of(&raw).unwrap();
    let row = doc_drafts::find(&db, &beleg, bid, &token, 1).await.unwrap().unwrap();
    let info = doc_drafts::SentInfo { message_id: "<o@example.org>".into(), an: "erika@example.com".into(), ..Default::default() };
    let (projects, warn) = doc_drafts::record_send(&db, &store, &actor(), &row, &info).await.unwrap();
    assert!(warn.is_empty() && projects.is_empty());
    let o = get(&db, id).await.unwrap();
    assert!(o.versand.len() == 1 && o.versand[0].ok);
}

/// The footer is added after the text is rendered: a value in it that looks
/// like a placeholder (here the clerk's display name) stays as written, as in
/// the invoice mail.
#[tokio::test]
async fn footer_values_are_not_rendered_twice() {
    use crate::auth::{create_user, hash_password, update_profile, NewUser, ProfilePatch};
    let (_dir, db, store) = setup(true).await;
    let h = hash_password("geheim123").unwrap();
    let u = create_user(&db, &Actor::new("t"), &NewUser { name: "test".into(), rolle: Some(serde_json::json!("admin")), ..Default::default() }, h).await.unwrap();
    let p = ProfilePatch { anzeigename: Some(Some("Anna {{firma}} {{nummer}}".into())), ..Default::default() };
    update_profile(&db, &Actor::new("test"), u.id, &p).await.unwrap();
    crate::domain::mail_footer::save(&db, &actor(), Some("{{sachbearbeiter}}"), true).await.unwrap();
    db.execute_raw("UPDATE adr SET EMail = 'erika@example.com' WHERE ID = 1").await.unwrap();
    let id = create(&db, &actor(), &NewOffer { adr_id: Some(1), positionen: Some(vec![li("Gerät", "1", "50")]), ..Default::default() }).await.unwrap();
    let (cfg, stub) = crate::mail::Config::stub("angebot@example.org", true);
    send(&db, &store, Ok(cfg), &actor(), id, &SendRequest { confirm: true, abschliessen: true, ..Default::default() }).await.unwrap();
    let raw = stub.messages().await[0].1.clone();
    let body = raw.replace("=\r\n", "").replace("=7B", "{").replace("=7D", "}");
    assert!(body.contains("Anna {{firma}} {{nummer}}"), "{body}");
}
