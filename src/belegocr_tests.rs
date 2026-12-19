// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reading scans by AI against a local stand-in for an OpenAI server on
//! 127.0.0.1 (no real AI endpoint).

use super::*;
use crate::domain::einvoice_read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// What the stand-in answers and how often it was asked.
#[derive(Default)]
struct Stand {
    calls: AtomicUsize,
    answer: Mutex<String>,
    delay_ms: AtomicUsize,
    /// the last request body
    last: Mutex<Option<J>>,
}

async fn stand_in(answer: &str) -> (u16, Arc<Stand>) {
    use axum::{routing::post, Json, Router};
    let st = Arc::new(Stand::default());
    *st.answer.lock().unwrap() = answer.to_string();
    let s2 = st.clone();
    let app = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(body): Json<J>| {
            let s = s2.clone();
            async move {
                s.calls.fetch_add(1, Ordering::SeqCst);
                *s.last.lock().unwrap() = Some(body);
                let d = s.delay_ms.load(Ordering::SeqCst);
                if d > 0 {
                    tokio::time::sleep(Duration::from_millis(d as u64)).await;
                }
                let a = s.answer.lock().unwrap().clone();
                if let Some(err) = a.strip_prefix("HTTP400:") {
                    return (axum::http::StatusCode::BAD_REQUEST, Json(json!({"error": {"message": err}})));
                }
                (axum::http::StatusCode::OK, Json(json!({"choices": [{"message": {"role": "assistant", "content": a}}]})))
            }
        }),
    );
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (port, st)
}

fn ini_file(dir: &Path, text: &str) -> std::path::PathBuf {
    let p = dir.join("ElageR.ini");
    std::fs::write(&p, text).unwrap();
    p
}

fn cfg_for(port: u16) -> Config {
    let dir = tempfile::tempdir().unwrap();
    let p = ini_file(dir.path(), &format!("[KI Test]\nUrl=http://127.0.0.1:{port}/v1\nModell=vl\n"));
    resolve(&ElagerIni::load(p).unwrap()).unwrap()
}

/// A picture as far as the reader cares (PNG signature).
/// (800 × 600 in its header, so it goes as it is.)
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x03\x20\0\0\x02\x58\x08\0\0\0\0fake-scan";

fn today_s(days_back: i64) -> String {
    (crate::domain::today() - chrono::Duration::days(days_back)).format("%Y-%m-%d").to_string()
}

fn good_answer() -> String {
    format!(
        "<think>Ich sehe eine Rechnung.</think>\n```json\n{{\"belegtyp\": \"rechnung\", \"lieferant_name\": \"Muster  Elektronik GmbH\", \"lieferant_strasse\": \"Hauptstr. 1\", \
         \"lieferant_plz\": \"12345\", \"lieferant_ort\": \"Musterstadt\", \"lieferant_land\": \"DE\", \"lieferant_ustidnr\": \"DE 136 695 976\", \
         \"lieferant_iban\": \"DE89 3704 0044 0532 0130 00\", \"rechnungsnummer\": \"R-2026-17\", \"belegdatum\": \"{}\", \"faellig\": null, \"waehrung\": \"EUR\", \
         \"netto_19\": \"10,00\", \"ust_19\": 1.9, \"netto_7\": null, \"ust_7\": null, \"netto_0\": null, \"brutto\": \"11,90 €\", \
         \"bestellnummer\": \"B-77\", \"lieferant_auftrag\": \"A-9\", \"zahlungshinweis\": \"per PayPal bezahlt\", \
         \"positionen\": [{{\"text\": \"Widerstand 10k\", \"menge\": 100, \"einzelpreis\": \"0,10\", \"gesamt\": \"10,00\"}}]}}\n```",
        today_s(3)
    )
}

#[test]
fn parses_a_tolerant_answer_and_checks_it() {
    let p = parse(&good_answer()).unwrap();
    let r = &p.read;
    assert_eq!(r.lieferant_name.as_deref(), Some("Muster Elektronik GmbH"));
    assert_eq!(r.lieferant_ustid.as_deref(), Some("DE136695976"));
    assert_eq!(r.lieferant_iban.as_deref(), Some("DE89370400440532013000"));
    assert_eq!(r.nummer.as_deref(), Some("R-2026-17"));
    assert_eq!((r.netto_19, r.ust_19, r.brutto), (Some(Decimal::new(1000, 2)), Some(Decimal::new(190, 2)), Some(Decimal::new(1190, 2))));
    assert_eq!(r.typ.as_deref(), Some("380"));
    assert_eq!((r.bestellung.as_deref(), r.lieferant_auftrag.as_deref()), (Some("B-77"), Some("A-9")));
    assert_eq!(p.zahlungshinweis.as_deref(), Some("per PayPal bezahlt"));
    assert_eq!(p.positionen.len(), 1);
    assert!(p.hinweise.is_empty(), "{:?}", p.hinweise);
}

#[test]
fn bad_values_are_dropped_with_a_note() {
    let a = format!(
        "{{\"lieferant_ustidnr\": \"DE123456780\", \"lieferant_iban\": \"DE00 1234\", \"belegdatum\": \"1999-01-01\", \"netto_19\": 100, \"ust_19\": 5, \"brutto\": 200, \"faellig\": \"{}\"}}",
        today_s(0)
    );
    let p = parse(&a).unwrap();
    assert!(p.read.lieferant_ustid.is_none() && p.read.lieferant_iban.is_none() && p.read.datum.is_none());
    let h = p.hinweise.join("\n");
    for w in ["USt-IdNr.", "IBAN", "Belegdatum", "passen nicht zusammen", "USt 19 %"] {
        assert!(h.contains(w), "{w}: {h}");
    }
    // minus signs: a credit note with positive amounts
    let p = parse("{\"netto_19\": \"-10,00\", \"ust_19\": \"-1,90\", \"brutto\": \"-11,90\"}").unwrap();
    assert_eq!((p.read.typ.as_deref(), p.read.brutto), (Some("381"), Some(Decimal::new(1190, 2))));
    // only the gross: kept, split by hand
    let p = parse("{\"brutto\": \"1.234,50\"}").unwrap();
    assert_eq!(p.read.brutto, Some(Decimal::new(123450, 2)));
    assert!(p.hinweise.iter().any(|h| h.contains("Nur der Bruttobetrag")), "{:?}", p.hinweise);
}

#[test]
fn money_and_dates_in_many_spellings() {
    for (s, want) in [("12,5", 1250), ("1.234,56", 123456), ("1,234.56", 123456), ("1234.5", 123450), ("EUR 3,00", 300), ("1.234.567", 123456700), ("1.234", 123400), ("12.50", 1250), ("0.126", 13)] {
        assert_eq!(money(&json!(s)), Some(Decimal::new(want, 2)), "{s}");
    }
    assert_eq!(money(&json!(7.1)), Some(Decimal::new(710, 2)));
    assert_eq!(money(&json!("–")), None);
    assert_eq!(date(&json!("05.03.2026")), NaiveDate::from_ymd_opt(2026, 3, 5));
    assert_eq!(date(&json!("2026-03-05T00:00:00")), NaiveDate::from_ymd_opt(2026, 3, 5));
    assert_eq!(date(&json!("irgendwann")), None);
}

#[test]
fn garbage_is_an_error() {
    assert!(parse("Ich kann den Beleg leider nicht lesen.").is_err());
    assert!(parse("[1, 2]").is_err());
    assert!(parse("{kaputt").is_err());
}

#[test]
fn settings_and_the_model_choice() {
    let dir = tempfile::tempdir().unwrap();
    let i = |t: &str| ElagerIni::load(ini_file(dir.path(), t)).unwrap();
    let off = i("[KI A]\nUrl=http://127.0.0.1:9/v1\nModell=chat\n");
    assert_eq!(settings(&off), Settings::default());
    // the image model of the default server, unless a model is set
    let s = i("[KI]\nStandard=B\nBelege=1\n[KI A]\nUrl=http://127.0.0.1:9/v1\nModell=a\n[KI B]\nUrl=http://127.0.0.1:8/v1\nModell1=chat\nModell1.Rollen=chat\nModell2=vl\nModell2.Rollen=bild\n");
    assert!(settings(&s).an);
    let c = resolve(&s).unwrap();
    assert_eq!((c.ep.name.as_str(), c.model.as_str()), ("B", "vl"));
    let s = i("[KI]\nBelege=1\nBelegeServer=A\nBelegeModell=other\n[KI A]\nUrl=http://127.0.0.1:9/v1\nModell=a\n");
    assert_eq!(resolve(&s).unwrap().model, "other");
    // a model set to read no images is refused with a clear message
    let s = i("[KI]\nBelege=1\n[KI A]\nUrl=http://127.0.0.1:9/v1\nModell1=txt\nModell1.Kann=text\nModell1.Rollen=chat\n");
    let e = resolve(&s).unwrap_err().to_string();
    assert!(e.contains("kann keine Bilder lesen"), "{e}");
    let e = resolve(&i("[KI]\nBelege=1\n")).unwrap_err().to_string();
    assert!(e.contains("Keine KI eingerichtet"), "{e}");
}

#[tokio::test]
async fn option_off_means_no_call() {
    let (port, st) = stand_in(&good_answer()).await;
    let dir = tempfile::tempdir().unwrap();
    let p = ini_file(dir.path(), &format!("[KI Test]\nUrl=http://127.0.0.1:{port}/v1\nModell=vl\n"));
    assert!(auto(&p, None).await.is_none(), "off by default");
    let p = ini_file(dir.path(), &format!("[KI]\nBelege=0\n[KI Test]\nUrl=http://127.0.0.1:{port}/v1\nModell=vl\n"));
    assert!(auto(&p, None).await.is_none());
    assert_eq!(st.calls.load(Ordering::SeqCst), 0);
    let p = ini_file(dir.path(), &format!("[KI]\nBelege=1\n[KI Test]\nUrl=http://127.0.0.1:{port}/v1\nModell=vl\n"));
    let a = auto(&p, None).await.expect("on");
    assert_eq!(a.cfg.unwrap().model, "vl");
}

#[tokio::test]
async fn a_picture_is_read_and_fills_the_empty_fields() {
    let (port, st) = stand_in(&good_answer()).await;
    let auto = Auto { cfg: Ok(cfg_for(port)), until: None };
    let mut read = einvoice_read::read("scan.png", PNG);
    assert_eq!(read.format, FMT_IMAGE);
    let k = auto_fill(&auto, "scan.png", PNG, &mut read, &crate::incomingmail::Own::default()).await.expect("read");
    assert_eq!(st.calls.load(Ordering::SeqCst), 1);
    let body = st.last.lock().unwrap().clone().unwrap();
    assert_eq!(body["model"], "vl");
    assert!(body["messages"][0]["content"][1]["image_url"]["url"].as_str().unwrap().starts_with("data:image/png;base64,"));
    assert_eq!(read.nummer.as_deref(), Some("R-2026-17"));
    assert_eq!(read.brutto, Some(Decimal::new(1190, 2)));
    assert!(k.felder.contains(&"Rechnungsnummer".to_string()) && k.felder.contains(&"Beträge".to_string()), "{:?}", k.felder);
    assert!(k.vermerk.starts_with("Per KI gelesen (Test / vl) – prüfen:"), "{}", k.vermerk);
    assert!(k.vermerk.contains("per PayPal bezahlt") && k.vermerk.contains("100 × Widerstand 10k"), "{}", k.vermerk);
}

#[tokio::test]
async fn garbage_and_timeouts_leave_the_document_as_it_was() {
    let (port, st) = stand_in("Das ist kein Beleg.").await;
    let auto = Auto { cfg: Ok(cfg_for(port)), until: None };
    let mut read = einvoice_read::read("scan.png", PNG);
    let before = read.clone();
    assert!(auto_fill(&auto, "scan.png", PNG, &mut read, &crate::incomingmail::Own::default()).await.is_none());
    assert_eq!(read.nummer, before.nummer);
    assert!(read.hinweise.iter().any(|h| h.starts_with("Nicht per KI gelesen") && h.contains("kein JSON")), "{:?}", read.hinweise);
    // a slow server: the reading ends at its limit
    st.delay_ms.store(3000, Ordering::SeqCst);
    *st.answer.lock().unwrap() = good_answer();
    let e = read_file(&cfg_for(port), "scan.png", PNG, Duration::from_millis(300)).await.unwrap_err().to_string();
    assert!(e.contains("nicht geantwortet"), "{e}");
    // the run's time used up: not even asked
    let n = st.calls.load(Ordering::SeqCst);
    let late = Auto { cfg: Ok(cfg_for(port)), until: Some(Instant::now() + Duration::from_secs(1)) };
    let mut read = einvoice_read::read("scan.png", PNG);
    assert!(auto_fill(&late, "scan.png", PNG, &mut read, &crate::incomingmail::Own::default()).await.is_none());
    assert_eq!(st.calls.load(Ordering::SeqCst), n);
    assert!(read.hinweise.iter().any(|h| h.contains("aufgebraucht")), "{:?}", read.hinweise);
    // a server that is down: a note, no error
    let dead = { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); l.local_addr().unwrap().port() };
    let auto = Auto { cfg: Ok(cfg_for(dead)), until: None };
    let mut read = einvoice_read::read("scan.png", PNG);
    assert!(auto_fill(&auto, "scan.png", PNG, &mut read, &crate::incomingmail::Own::default()).await.is_none());
    assert!(read.hinweise.iter().any(|h| h.starts_with("Nicht per KI gelesen")), "{:?}", read.hinweise);
    // a configuration error is a note as well
    let broken = Auto { cfg: Err("kein Modell".into()), until: None };
    let mut read = einvoice_read::read("scan.png", PNG);
    assert!(auto_fill(&broken, "scan.png", PNG, &mut read, &crate::incomingmail::Own::default()).await.is_none());
    assert!(read.hinweise.iter().any(|h| h == "Nicht per KI gelesen: kein Modell"), "{:?}", read.hinweise);
}

/// A one-page PDF; with `text` a line in Helvetica, else only a filled square (a "scan").
pub(crate) fn pdf(text: Option<&str>) -> Vec<u8> {
    let content = match text {
        Some(t) => format!("BT /F1 14 Tf 72 720 Td ({t}) Tj ET"),
        None => "0 0 1 rg 100 100 200 200 re f".to_string(),
    };
    let objs = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offs = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offs.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
    }
    let x = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for o in offs {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{x}\n%%EOF\n", objs.len() + 1).as_bytes());
    out
}

#[tokio::test]
async fn a_pdf_with_text_or_an_einvoice_is_not_sent() {
    let (port, st) = stand_in(&good_answer()).await;
    let auto = Auto { cfg: Ok(cfg_for(port)), until: None };
    let text = pdf(Some("Rechnung Nr. 4711 vom 01.12.2026 Muster Elektronik GmbH Summe 11,90 EUR"));
    let mut read = einvoice_read::read("r.pdf", &text);
    assert_eq!(read.format, FMT_PDF);
    assert!(auto_fill(&auto, "r.pdf", &text, &mut read, &crate::incomingmail::Own::default()).await.is_none());
    let zf = crate::domain::einvoice_read::tests::zugferd_pdf();
    let mut read = einvoice_read::read("z.pdf", &zf);
    assert!(auto_fill(&auto, "z.pdf", &zf, &mut read, &crate::incomingmail::Own::default()).await.is_none());
    assert_eq!(st.calls.load(Ordering::SeqCst), 0, "no call for a text PDF or an e-invoice");
    let t = Duration::from_secs(30);
    assert!(wanted(&einvoice_read::read("s.pdf", &pdf(None)), "s.pdf", &pdf(None), t).await.unwrap(), "a PDF without text is a scan");
    assert!(wanted(&einvoice_read::read("x.heic", b"....ftypheic"), "x.heic", b"....ftypheic", t).await.is_err());
    // a text layer that cannot be checked in time: not sent (it may have text), with a note
    let other = pdf(Some("Noch nie gesehen, also nicht im Zwischenspeicher"));
    let e = wanted(&einvoice_read::read("t.pdf", &other), "t.pdf", &other, Duration::ZERO).await.unwrap_err();
    assert!(e.contains("nicht prüfbar") && e.contains("Mit KI lesen"), "{e}");
    // the settings and the time left come before the text check: nothing to do at all
    let broken = Auto { cfg: Err("aus".into()), until: None };
    let mut read = einvoice_read::read("t.pdf", &other);
    assert!(auto_fill(&broken, "t.pdf", &other, &mut read, &crate::incomingmail::Own::default()).await.is_none());
    assert_eq!(read.hinweise, vec!["Nicht per KI gelesen: aus".to_string()]);
}

/// Needs pdftoppm (poppler-utils); skipped where it is missing.
#[tokio::test]
async fn pdf_pages_are_rendered_by_pdftoppm() {
    if std::process::Command::new("pdftoppm").arg("-v").output().is_err() {
        eprintln!("pdftoppm fehlt: übersprungen");
        return;
    }
    let p = pages("scan.pdf", &pdf(None), 3).await.unwrap();
    assert_eq!(p.len(), 1, "one page, the second does not exist");
    assert!(p[0].url.starts_with("data:image/jpeg;base64,"));
    // A4 at 1600 px on the long side: 1131 × 1600 → about 2.4k tokens
    assert!((2000..2600).contains(&p[0].tokens), "{}", p[0].tokens);
    assert!(pages("x.bin", b"nothing", 2).await.is_err());
}

async fn setup_db() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(dir.path()).await;
    (dir, db)
}

#[tokio::test]
async fn reread_fills_empty_fields_and_reports_the_others() {
    let (port, st) = stand_in(&good_answer()).await;
    let (dir, db) = setup_db().await;
    db.execute_raw("INSERT INTO adr (ID, Bezeichnung, Firma, UsSTID) VALUES (61, 'Muster', 'Muster Elektronik GmbH', 'DE136695976')").await.unwrap();
    let ini = ini_file(dir.path(), &format!("[KI Test]\nUrl=http://127.0.0.1:{port}/v1\nModell=vl\n"));
    let actor = Actor::new("tester");
    let file = || Some(incoming::NewFile { name: "scan.png".into(), bytes: PNG.to_vec() });
    let d = incoming::create(&db, &actor, &Map::new(), file(), true).await.unwrap();
    assert!(d.fremd_belegnr.is_none() && d.brutto.is_none());
    // by hand: works also with the automatic reading off
    let r = reread(&db, &actor, &ini, d.id, false).await.unwrap();
    assert_eq!(st.calls.load(Ordering::SeqCst), 1);
    let b = &r.beleg;
    assert_eq!(b.status, "neu", "nothing booked or released");
    assert!(b.buchungen.is_empty());
    assert_eq!((b.fremd_belegnr.as_deref(), b.brutto, b.netto_19), (Some("R-2026-17"), Some(Decimal::new(1190, 2)), Some(Decimal::new(1000, 2))));
    assert_eq!((b.adr_id, b.zuordnung.as_deref()), (Some(61), Some("ustid")), "supplier matched by VAT id");
    assert_eq!(b.lieferant_auftrag.as_deref(), Some("A-9"));
    assert!(b.bemerkung.as_deref().unwrap_or("").contains("Per KI gelesen (Test / vl) – prüfen"), "{:?}", b.bemerkung);
    assert!(r.abweichend.is_empty(), "{:?}", r.abweichend);
    // again: nothing new – no second note, no change; the supplier fields are the address's
    let before = incoming::get(&db, d.id).await.unwrap();
    let r = reread(&db, &actor, &ini, d.id, false).await.unwrap();
    assert!(r.felder.is_empty() && r.abweichend.iter().all(|x| !x.feld.starts_with("lieferant_")), "{:?} {:?}", r.felder, r.abweichend);
    assert!(r.hinweise.iter().any(|h| h.contains("nichts Neues") || h.contains("nur Abweichungen")), "{:?}", r.hinweise);
    let after = incoming::get(&db, d.id).await.unwrap();
    assert_eq!(after.bemerkung, before.bemerkung);

    // a filled field is reported, not overwritten …
    let mut input = Map::new();
    input.insert("fremd_belegnr".into(), json!("ALT-1"));
    let d2 = incoming::create(&db, &actor, &input, file(), false).await.unwrap();
    let r = reread(&db, &actor, &ini, d2.id, false).await.unwrap();
    assert_eq!(r.beleg.fremd_belegnr.as_deref(), Some("ALT-1"));
    let x = r.abweichend.iter().find(|x| x.feld == "fremd_belegnr").expect("reported");
    assert_eq!((x.bisher.clone(), x.ki.clone()), (json!("ALT-1"), json!("R-2026-17")));
    // … unless the user agreed
    let r = reread(&db, &actor, &ini, d2.id, true).await.unwrap();
    assert_eq!(r.beleg.fremd_belegnr.as_deref(), Some("R-2026-17"));
    assert!(r.hinweise.iter().any(|h| h.contains("schon als")), "duplicate of the first: {:?}", r.hinweise);

    // garbage: an error, the document unchanged
    *st.answer.lock().unwrap() = "nichts".into();
    let d3 = incoming::create(&db, &actor, &Map::new(), file(), false).await.unwrap();
    assert!(reread(&db, &actor, &ini, d3.id, false).await.is_err());
    assert_eq!(incoming::get(&db, d3.id).await.unwrap().bemerkung, None);
    // only neu, only with a file
    let d4 = incoming::create(&db, &actor, &Map::new(), None, false).await.unwrap();
    assert!(reread(&db, &actor, &ini, d4.id, false).await.unwrap_err().to_string().contains("keine Datei"));
    incoming::discard(&db, &actor, d3.id).await.unwrap();
    assert!(reread(&db, &actor, &ini, d3.id, false).await.unwrap_err().to_string().contains("nur neue"));
}

#[tokio::test]
async fn create_with_prefill_reads_a_scan_when_switched_on() {
    let (port, st) = stand_in(&good_answer()).await;
    let (_dir, db) = setup_db().await;
    let actor = Actor::new("tester");
    let auto = Auto { cfg: Ok(cfg_for(port)), until: None };
    let file = Some(incoming::NewFile { name: "scan.png".into(), bytes: PNG.to_vec() });
    let d = incoming::create_with(&db, &actor, &Map::new(), file, true, Some(&auto)).await.unwrap();
    assert_eq!(st.calls.load(Ordering::SeqCst), 1);
    assert_eq!((d.status.as_str(), d.fremd_belegnr.as_deref(), d.belegtyp.as_deref()), ("neu", Some("R-2026-17"), Some("380")));
    assert!(d.bemerkung.as_deref().unwrap_or("").starts_with("Per KI gelesen"), "{:?}", d.bemerkung);
    // a type read from a scan is a proposal: changeable
    let mut input = Map::new();
    input.insert("belegtyp".into(), json!("381"));
    let d = incoming::update(&db, &actor, d.id, &input).await.unwrap();
    assert_eq!(d.belegtyp.as_deref(), Some("381"));
    // without prefill: not read
    let file = Some(incoming::NewFile { name: "scan2.png".into(), bytes: PNG.iter().chain(b"2").copied().collect() });
    incoming::create_with(&db, &actor, &Map::new(), file, false, Some(&auto)).await.unwrap();
    assert_eq!(st.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn the_mail_fetch_reads_a_scan_and_never_fails_for_it() {
    use base64::Engine;
    use crate::domain::mail_accounts::MailAccount;
    let (port, st) = stand_in(&good_answer()).await;
    let (_dir, db) = setup_db().await;
    let acc = MailAccount { id: Some(3), kurzname: "belege".into(), absender_email: "belege@example.org".into(), imap_server: Some("imap.example.org".into()), zwecke: vec![crate::incomingmail::PURPOSE.into()], aktiv: true, ..Default::default() };
    let mail = |mid: &str, name: &str, bytes: &[u8]| {
        format!(
            "From: Kopierer <scan@example.org>\r\nTo: belege@example.org\r\nSubject: Scan\r\nDate: Fri, 18 Dec 2026 10:00:00 +0100\r\nMessage-ID: <{mid}>\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"XX\"\r\n\r\n--XX\r\nContent-Type: text/plain\r\n\r\nScan\r\n--XX\r\nContent-Type: application/pdf; name=\"{name}\"\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n--XX--\r\n",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    };
    let scan = pdf(None);
    let mut f = crate::projectmail::tests::Fake::new("/", &["INBOX"], &["MOVE"]);
    f.put("INBOX", &mail("s1@kopierer", "scan1.pdf", &scan));
    // pdftoppm may be missing (CI on Windows/macOS): then the note says so, the document is captured anyway
    let auto = Auto { cfg: Ok(cfg_for(port)), until: Some(Instant::now() + RUN_BUDGET) };
    let r = crate::incomingmail::fetch_with_ocr(&db, &mut f, &acc, Some(&auto)).await.unwrap();
    assert_eq!(r.erfasst, 1, "{r:?}");
    let docs = incoming::list(&db, &Default::default()).await.unwrap();
    let d = incoming::get(&db, docs[0].id).await.unwrap();
    assert_eq!(d.status, "neu");
    let bem = d.bemerkung.unwrap_or_default();
    if std::process::Command::new("pdftoppm").arg("-v").output().is_ok() {
        assert_eq!(st.calls.load(Ordering::SeqCst), 1);
        assert_eq!(d.fremd_belegnr.as_deref(), Some("R-2026-17"));
        assert!(bem.contains("Per KI gelesen (Test / vl)"), "{bem}");
    } else {
        assert!(bem.contains("pdftoppm fehlt"), "{bem}");
    }
    // the server answers nonsense: captured all the same, with a note
    *st.answer.lock().unwrap() = "???".into();
    let scan2 = pdf(None).into_iter().chain(b"% zwei\n".iter().copied()).collect::<Vec<u8>>();
    f.put("INBOX", &mail("s2@kopierer", "scan2.pdf", &scan2));
    let r = crate::incomingmail::fetch_with_ocr(&db, &mut f, &acc, Some(&auto)).await.unwrap();
    assert_eq!(r.erfasst, 1, "{r:?}");
    let docs = incoming::list(&db, &Default::default()).await.unwrap();
    let d = incoming::get(&db, docs.iter().map(|d| d.id).max().unwrap()).await.unwrap();
    assert!(d.fremd_belegnr.is_none());
    assert!(d.bemerkung.unwrap_or_default().contains("Nicht per KI gelesen"));
}


#[test]
fn pages_are_budgeted_for_the_context_window() {
    let page = || Page { url: String::new(), tokens: 2400 };
    let (p, total) = fit_pages(vec![page(), page(), page()], 32768).unwrap();
    assert_eq!((p.len(), total), (3, 3));
    let (p, _) = fit_pages(vec![page(), page()], 6000).unwrap();
    assert_eq!(p.len(), 1, "the second page does not fit");
    let e = fit_pages(vec![page()], 4096).unwrap_err().to_string();
    assert!(e.contains("passt nicht ins Kontextfenster"), "{e}");
    assert_eq!(image_tokens(1131, 1600), 41 * 58);
    let dir = tempfile::tempdir().unwrap();
    let i = ElagerIni::load(ini_file(dir.path(), "[KI]\nBelegeSeiten=9\nBelegeKontext=1000\n")).unwrap();
    let s = settings(&i);
    assert_eq!((s.seiten, s.kontext), (MAX_PAGES, 4096), "clamped");
    assert_eq!((Settings::default().seiten, Settings::default().kontext), (2, 32768));
}

#[tokio::test]
async fn a_large_photo_is_scaled_down() {
    let (w, h) = (3200u32, 2000u32);
    let mut big = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut big, w, h);
        enc.set_color(png::ColorType::Grayscale);
        enc.write_header().unwrap().write_image_data(&vec![200u8; (w * h) as usize]).unwrap();
    }
    let p = pages("foto.png", &big, 2).await.unwrap();
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].tokens, image_tokens(1600, 1000));
    assert!(p[0].url.starts_with("data:image/png;base64,"));
}

#[tokio::test]
async fn a_context_refusal_is_a_clear_note_without_retry() {
    let (port, st) = stand_in("HTTP400:the request exceeds the available context size, try increasing it").await;
    let auto = Auto { cfg: Ok(cfg_for(port)), until: None };
    let mut read = einvoice_read::read("scan.png", PNG);
    assert!(auto_fill(&auto, "scan.png", PNG, &mut read, &crate::incomingmail::Own::default()).await.is_none());
    assert_eq!(st.calls.load(Ordering::SeqCst), 1, "no retry");
    assert!(read.hinweise.iter().any(|h| h.contains("Kontextfenster")), "{:?}", read.hinweise);
}

#[tokio::test]
async fn an_own_iban_or_vat_id_read_by_the_ai_is_dropped() {
    // a direct-debit text names the buyer's account: never the supplier's, never "own invoice"
    let (port, _st) = stand_in(&good_answer()).await;
    let auto = Auto { cfg: Ok(cfg_for(port)), until: None };
    let own = crate::incomingmail::Own { ustids: vec!["DE136695976".into()], ibans: vec!["DE89370400440532013000".into()], ..Default::default() };
    let mut read = einvoice_read::read("scan.png", PNG);
    let k = auto_fill(&auto, "scan.png", PNG, &mut read, &own).await.expect("read");
    assert!(read.lieferant_ustid.is_none() && read.lieferant_iban.is_none());
    assert_eq!(read.nummer.as_deref(), Some("R-2026-17"), "the rest is taken");
    assert!(own.seller(&read).is_none(), "not taken for an own invoice");
    assert!(!k.felder.iter().any(|f| f.contains("IBAN") || f.contains("USt-IdNr")), "{:?}", k.felder);
    let h = read.hinweise.join("\n");
    assert!(h.contains("IBAN ist die eines eigenen Bankkontos") && h.contains("USt-IdNr. ist die eigene"), "{h}");
}

#[test]
fn a_due_date_is_checked_also_without_a_document_date() {
    let p = parse(&format!("{{\"faellig\": \"{}\"}}", today_s(-800))).unwrap();
    assert!(p.read.faellig.is_none());
    assert!(p.hinweise.iter().any(|h| h.contains("Fälligkeit")), "{:?}", p.hinweise);
    let p = parse(&format!("{{\"faellig\": \"{}\"}}", today_s(-14))).unwrap();
    assert!(p.read.faellig.is_some());
    let p = parse(&format!("{{\"belegdatum\": \"{}\", \"faellig\": \"{}\"}}", today_s(3), today_s(10))).unwrap();
    assert!(p.read.faellig.is_none(), "before the document date");
}

#[tokio::test]
async fn a_webp_of_unknown_size_is_refused() {
    let mut w = b"RIFF\0\0\0\0WEBPXXXX".to_vec();
    w.extend_from_slice(&[0u8; 32]);
    let e = pages("bild.webp", &w, 1).await.unwrap_err().to_string();
    assert!(e.contains("Größe nicht lesbar"), "{e}");
    // a JPEG that cannot be decoded is not sent as it is
    assert!(pages("x.jpg", b"\xFF\xD8\xFF\xE0kaputt", 1).await.is_err());
}
