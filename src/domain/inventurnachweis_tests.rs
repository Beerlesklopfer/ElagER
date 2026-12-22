// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use crate::data;
use crate::domain::stock::{self, Booking};
use std::io::Read;

async fn setup() -> (tempfile::TempDir, Db, Actor) {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    (dir, db, Actor::new("tester"))
}

async fn ins(db: &Db, actor: &Actor, table: &str, d: crud::Data) -> i64 {
    let mut tx = db.begin(&actor.user).await.unwrap();
    let id = crud::insert(&mut tx, table, &d).await.unwrap();
    tx.commit().await.unwrap();
    id
}

/// part + variant (with `epreis`) + storage place in `kiste` with `menge`
async fn place(db: &Db, actor: &Actor, name: &str, epreis: Option<f64>, kiste: Option<i64>, lagernr: &str, menge: f64) -> (i64, i64) {
    let b = ins(db, actor, "bauteil", data! {"bezeichnung" => name, "tree_typ_id" => 1}).await;
    let mut v = data! {"bauteil_id" => b, "bezeichnung" => format!("{name}-V")};
    if let Some(p) = epreis {
        v.insert("epreis".into(), Value::Float(p));
    }
    let v = ins(db, actor, "bauteilvariante", v).await;
    let mut k = data! {"bauteil_id" => b, "bauteilvariante_id" => v, "lagernr" => lagernr, "menge" => 0.0};
    if let Some(x) = kiste {
        k.insert("kiste_id".into(), Value::Int(x));
    }
    let k = ins(db, actor, "bauteilkiste", k).await;
    if menge > 0.0 {
        stock::book(db, actor, &Booking { bauteilkiste_id: Some(k), delta: menge, reason: Some("Zugang".into()), ..Default::default() }).await.unwrap();
    }
    (v, k)
}

async fn offer(db: &Db, actor: &Actor, variant: i64, adr: i64, epreis: f64, bestellnr: &str, bemerkung: Option<&str>) {
    let b = crud::get(db, "bauteilvariante", variant).await.unwrap().unwrap().int("bauteil_id").unwrap();
    let mut d = data! {"bauteil_id" => b, "bauteilvariante_id" => variant, "adr_id" => adr, "epreis" => epreis, "vpemenge" => 1.0, "epmenge" => 1.0, "bestellnr" => bestellnr};
    if let Some(n) = bemerkung {
        d.insert("bemerkung".into(), Value::Text(n.into()));
    }
    ins(db, actor, "bauteiladr", d).await;
}

/// Two boxes: an own purchase price with a cheaper offer, a comparable type,
/// a place without price; returns the place ids.
async fn stock_with_evidence(db: &Db, actor: &Actor) -> (i64, i64, i64, i64) {
    let reichelt = ins(db, actor, "adr", data! {"bezeichnung" => "Reichelt", "lieferant" => 1}).await;
    let k1 = ins(db, actor, "kiste", data! {"bezeichnung" => "A-Kiste"}).await;
    let k2 = ins(db, actor, "kiste", data! {"bezeichnung" => "=B-Kiste"}).await;
    let (v1, p1) = place(db, actor, "R1", Some(0.5), Some(k1), "1", 10.0).await;
    offer(db, actor, v1, reichelt, 0.2, "R 10K", None).await;
    let (v2, p2) = place(db, actor, "U1", None, Some(k2), "2", 4.0).await;
    offer(db, actor, v2, reichelt, 1.25, "NE 555 DIP", Some("Vergleichstyp für Bewertung: NE555P")).await;
    let (_, p3) = place(db, actor, "X1", None, Some(k2), "3", 2.0).await;
    (k1, p1, p2, p3)
}

#[tokio::test]
async fn value_columns_vergleichstyp_and_evidence() {
    let (_dir, db, actor) = setup().await;
    let (_, p1, p2, p3) = stock_with_evidence(&db, &actor).await;
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let inv = sv::inventory(&db, Scope::All, Filter::All, None).await.unwrap();
    let by = |id: i64| inv.plaetze.iter().find(|p| p.bauteilkiste_id == id).unwrap();

    // own purchase price: the value; the cheaper offer only for replacement
    let a = by(p1);
    assert_eq!((a.preis_quelle, a.wert, a.wert_einkauf, a.wert_wiederbeschaffung), ("variante", 5.0, Some(5.0), Some(2.0)));
    assert_eq!((a.lieferant.as_deref(), a.bestellnr.as_deref(), a.vergleichstyp), (None, None, false));
    assert_eq!(a.preis_datum.as_deref(), Some(today.as_str()), "dated by the variant");
    assert_eq!(a.angebot_wiederbeschaffung.as_deref(), Some("Reichelt R 10K"), "the replacement offer is named");
    // the offer: its order number, date, note and the comparable-type flag
    let b = by(p2);
    assert_eq!((b.preis_quelle, b.wert, b.wert_einkauf, b.wert_wiederbeschaffung), ("angebot", 5.0, None, Some(5.0)));
    assert_eq!((b.lieferant.as_deref(), b.bestellnr.as_deref()), (Some("Reichelt"), Some("NE 555 DIP")));
    assert!(b.vergleichstyp);
    assert_eq!(b.preis_datum.as_deref(), Some(today.as_str()));
    // nothing
    let c = by(p3);
    assert_eq!((c.preis_stueck, c.wert_einkauf, c.wert_wiederbeschaffung, c.vergleichstyp), (None, None, None, false));
    // totals of both columns, per box and overall (also in the MCP result)
    assert_eq!((inv.summe.wert, inv.summe.wert_wiederbeschaffung, inv.summe.wert_einkauf), (10.0, 7.0, 5.0));
    // "=B-Kiste" sorts before "A-Kiste"
    assert_eq!((inv.kisten[0].kiste.as_deref(), inv.kisten[0].summe.wert_wiederbeschaffung), (Some("=B-Kiste"), 5.0));
    let mcp = serde_json::to_value(sv::stock_value(&db, Scope::All, 10).await.unwrap()).unwrap();
    assert_eq!((mcp["wert"].as_f64(), mcp["wert_wiederbeschaffung"].as_f64(), mcp["wert_einkauf"].as_f64()), (Some(10.0), Some(7.0), Some(5.0)));
    // the overview (no names) values the same
    let o = crate::domain::misc::overview(&db).await.unwrap();
    assert_eq!(o.lagerwert, 10.0);

    // a comparable type behind the replacement value only is flagged too
    let mut tx = db.begin("tester").await.unwrap();
    tx.execute("UPDATE bauteiladr SET Bemerkung = 'Vergleichstyp für Bewertung' WHERE BestellNr = 'R 10K'", &[]).await.unwrap();
    tx.commit().await.unwrap();
    let again = sv::inventory(&db, Scope::All, Filter::All, None).await.unwrap();
    let a = again.plaetze.iter().find(|p| p.bauteilkiste_id == p1).unwrap();
    assert!(a.vergleichstyp && a.preis_quelle == "variante" && a.wert == 5.0, "{a:?}");
    assert_eq!(a.bemerkung.as_deref(), Some("Vergleichstyp für Bewertung"));

    assert!(sv::is_vergleichstyp(Some("VERGLEICHSTYP für Bewertung")));
    assert!(sv::is_vergleichstyp(Some("Vergleichstyp für Bewertung: BC547")));
    assert!(!sv::is_vergleichstyp(Some("Vergleich mit Mouser")));
    assert!(!sv::is_vergleichstyp(None));
}

fn zip_entry(bytes: &[u8], name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

#[tokio::test]
async fn downloads_are_logged_with_sha256() {
    let (_dir, db, actor) = setup().await;
    let (k1, ..) = stock_with_evidence(&db, &actor).await;

    // CSV: table first, the evidence after it
    let csv = export(&db, &actor, Scope::All, Filter::All, None, Format::Csv).await.unwrap();
    let text = String::from_utf8(csv.bytes.clone()).unwrap();
    assert!(text.starts_with("\u{feff}Kiste;Fach;Bauteil;"), "{text}");
    assert!(text.contains("\r\nUmfang;Alle Kisten, alle Plätze\r\n") && text.contains("\r\nErstellt von;tester\r\n"), "{text}");
    assert!(text.contains("'=B-Kiste;2;U1;U1-V;;4;1,2500;Angebot;Reichelt;NE 555 DIP;"), "box name defused: {text}");
    assert_eq!(csv.name, format!("inventur-{}.csv", chrono::Local::now().format("%Y-%m-%d")));

    // JSON: the header with the list
    let json = export(&db, &actor, Scope::Box(k1), Filter::All, None, Format::Json).await.unwrap();
    let j: serde_json::Value = serde_json::from_slice(&json.bytes).unwrap();
    assert_eq!(j["nachweis"]["umfang"].as_str(), Some(format!("Kiste A-Kiste (#{k1}), alle Plätze").as_str()));
    assert_eq!(j["nachweis"]["benutzer"].as_str(), Some("tester"));
    assert_eq!(j["nachweis"]["abdeckung"].as_f64(), Some(1.0));
    assert!(j["nachweis"]["bewertungsregel"].as_str().unwrap().contains("gesperrter"));
    assert_eq!(j["plaetze"].as_array().unwrap().len(), 1);
    assert_eq!(j["summe"]["wert_einkauf"].as_f64(), Some(5.0));

    // XLSX: a workbook with both sheets, numbers as numbers
    let x = export(&db, &actor, Scope::All, Filter::All, None, Format::Xlsx).await.unwrap();
    assert!(x.bytes.starts_with(b"PK\x03\x04"));
    let wbx = zip_entry(&x.bytes, "xl/workbook.xml");
    assert!(wbx.contains("name=\"Übersicht\"") && wbx.contains("name=\"Lagerplätze\""), "{wbx}");
    let strings = zip_entry(&x.bytes, "xl/sharedStrings.xml");
    for s in ["Summe A-Kiste", "Summe =B-Kiste", "Gesamt", "NE 555 DIP", "Wert Wiederbeschaffung", "Erstellt von"] {
        assert!(strings.contains(s), "{s}: {strings}");
    }
    let sheet = zip_entry(&x.bytes, "xl/worksheets/sheet2.xml");
    assert!(!sheet.contains("<f>"), "no formulas from texts");
    assert!(sheet.contains("<v>7</v>"), "replacement total as number: {sheet}");

    // PDF
    let pdf = export(&db, &actor, Scope::All, Filter::NotCounted, Some("2026-01-01"), Format::Pdf).await.unwrap();
    assert!(pdf.bytes.starts_with(b"%PDF"));

    // the log: one row per file, with the hash of the bytes sent
    let log = exports(&db, 10).await.unwrap();
    assert_eq!(log.len(), 4);
    for (row, f) in log.iter().zip([&pdf, &x, &json, &csv]) {
        assert_eq!(row.text("format").as_deref(), Some(f.format.ext()));
        assert_eq!(row.text("sha256").as_deref(), Some(crate::domain::datasheets::sha256_hex(&f.bytes).as_str()));
        assert_eq!(row.int("groesse"), Some(f.bytes.len() as i64));
        assert_eq!(row.text("benutzer").as_deref(), Some("tester"));
        assert_eq!(row.int("id"), f.protokoll_id);
    }
    assert_eq!(log[0].text("umfang").as_deref(), Some("Alle Kisten, nur Plätze nicht gezählt seit 01.01.2026"));
    assert_eq!(log[2].float("wert"), Some(5.0));
    // … in the change log too, and never changed or deleted
    let audited = db.scalar("SELECT COUNT(*) FROM elager_audit WHERE tabelle = 'elager_inventur_export' AND op = 'I' AND username = 'tester'", &[]).await.unwrap();
    assert_eq!(audited.as_i64(), Some(4));
    let mut tx = db.begin("tester").await.unwrap();
    assert!(tx.execute(&format!("UPDATE {TABLE} SET Sha256 = 'x' WHERE ID = ?"), &[Value::Int(csv.protokoll_id.unwrap())]).await.is_err());
    drop(tx);
    let mut tx = db.begin("tester").await.unwrap();
    assert!(tx.execute(&format!("DELETE FROM {TABLE}"), &[]).await.is_err());
    drop(tx);
    assert_eq!(exports(&db, 10).await.unwrap().len(), 4);
}

#[tokio::test]
async fn pdf_data_groups_by_box() {
    let (_dir, db, actor) = setup().await;
    stock_with_evidence(&db, &actor).await;
    let now = NaiveDate::from_ymd_opt(2026, 12, 22).unwrap().and_hms_opt(9, 5, 0).unwrap();
    let (ex, logo) = build(&db, &actor, Scope::All, Filter::All, None, now).await.unwrap();
    assert_eq!(logo, None);
    assert_eq!(ex.nachweis.stichtag, "2026-12-22 09:05:00");
    let d = pdf_data(&ex);
    assert_eq!(d["stichtag"], "22.12.2026 09:05");
    let k = d["kisten"].as_array().unwrap();
    assert_eq!(k.len(), 2);
    assert_eq!((k[1]["name"].as_str(), k[1]["plaetze"].as_array().unwrap().len()), (Some("A-Kiste"), 1));
    let u = &k[0]["plaetze"][0];
    assert_eq!((u["vt"].as_bool(), u["quelle"].as_str(), u["wert_wb"].as_str()), (Some(true), Some("Angebot Reichelt"), Some("5,00 €")));
    assert_eq!(k[0]["plaetze"][1]["ohne_preis"].as_bool(), Some(true));
    assert_eq!(k[0]["summe"]["wert"], "5,00 €");
    assert_eq!(d["summe"]["wert_wb"], "7,00 €");
    assert!(d["legende"].as_str().unwrap().contains("Vergleichstyp"));
    // renders with the built-in template
    let pdf = crate::domain::invoicepdf::render_plain(TEMPLATE, &d, None, now.date()).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    // an empty selection renders too
    let (ex, _) = build(&db, &actor, Scope::Box(999), Filter::All, None, now).await.unwrap();
    assert_eq!(ex.nachweis.umfang, "Kiste #999, alle Plätze");
    assert!(crate::domain::invoicepdf::render_plain(TEMPLATE, &pdf_data(&ex), None, now.date()).unwrap().starts_with(b"%PDF"));
}

#[test]
fn german_amounts() {
    assert_eq!(eur(1234567.891), "1.234.567,89 €");
    assert_eq!(eur(0.0), "0,00 €");
    assert_eq!(eur(-12.5), "-12,50 €");
    assert_eq!(eur(-0.001), "0,00 €");
    assert_eq!(de_grouped(1234.5, 4), "1.234,5000");
    assert_eq!(de_qty(2.5), "2,5");
    assert_eq!(pct(0.9534), "95,3 %");
}

#[test]
fn xlsx_cuts_overlong_notes() {
    let p = PlaceValue {
        bauteilkiste_id: 1, kiste_id: None, kiste: None, lagernr: None, bauteil_id: None, bauteil: Some("=SUM(A1)".into()),
        bauteilvariante_id: None, variante: None, gehause: None, menge: 2.0, preis_stueck: Some(0.5), preis_quelle: "angebot",
        lieferant: Some("X".into()), bestellnr: Some("1".into()), preis_datum: Some("kein Datum".into()), bemerkung: Some("ü".repeat(40_000)),
        vergleichstyp: false, wert: 1.0, preis_wiederbeschaffung: Some(0.5), wert_wiederbeschaffung: Some(1.0), wert_einkauf: None, angebot_wiederbeschaffung: None, inventur: None,
    };
    let inventur = Inventory { plaetze: vec![p.clone()], kisten: sv::box_totals(std::slice::from_ref(&p)), summe: Totals::of([&p]) };
    let nachweis = Nachweis {
        stichtag: "2026-12-22 10:00:00".into(), firma: None, firma_anschrift: None, benutzer: "t".into(), abdeckung: 1.0,
        umfang: "Alle Kisten".into(), bewertungsregel: sv::BEWERTUNGSREGEL, legende_vergleichstyp: LEGENDE_VERGLEICHSTYP,
    };
    let bytes = xlsx(&Export { nachweis, inventur }).unwrap();
    let strings = zip_entry(&bytes, "xl/sharedStrings.xml");
    assert!(strings.contains("=SUM(A1)") && strings.contains("…") && strings.contains("kein Datum"));
}
