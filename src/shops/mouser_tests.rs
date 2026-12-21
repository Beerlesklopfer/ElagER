// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tests of the Mouser interface against a local mock of the Search API v1
//! (127.0.0.1, answer shapes of the v1 OpenAPI description, prices formatted
//! as for a German account). Never the real API, never a real key.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::extract::{Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value as J};

use super::apply::{self, AdoptRequest, OfferRequest, Scope};
use super::mouser::{self, parse_price, Client, TEST_BASE};
use crate::db::{crud, Db, RowExt, Value};
use crate::domain::{Actor, DomainError};
use crate::settings::ElagerIni;

const KEY: &str = "test-mouser-key/not+real";

const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";
const JPG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0xFF, 0xD9];

#[derive(Default)]
struct Mock {
    /// calls: (endpoint, apiKey, body)
    calls: Vec<(String, Option<String>, J)>,
    /// answers given before the normal ones: (status, headers, body)
    script: VecDeque<(u16, Vec<(&'static str, String)>, J)>,
    files: String,
    /// prices in dollars (an account outside the euro area)
    dollars: bool,
}

type M = Arc<Mutex<Mock>>;

fn eur(q: i64, text: &str) -> J {
    json!({"Quantity": q, "Price": text, "Currency": "EUR"})
}

fn resistor(m: &Mock) -> J {
    let breaks = if m.dollars {
        json!([{"Quantity": 1, "Price": "$0.10", "Currency": "USD"}, {"Quantity": 100, "Price": "$0.018", "Currency": "USD"}])
    } else {
        // no RawPrice: as German accounts get it
        json!([eur(10, "0,048 €"), eur(1, "0,10 €"), eur(100, "0,017 €"), eur(1000, "0,007 €"), eur(5000, "0,003 €")])
    };
    json!({
        "Availability": "1.234.567 auf Lager", "AvailabilityInStock": "1234567",
        "DataSheetUrl": format!("{}/ds/rc0603.pdf", m.files), "ImagePath": format!("{}/img/rc0603.jpg", m.files),
        "Category": "Dickschichtwiderstände - SMD", "Description": "Dickschichtwiderstände - SMD 10K 1% 1/10W 0603",
        "Manufacturer": "YAGEO", "ManufacturerPartNumber": "RC0603FR-0710KL", "Min": "1", "Mult": "1",
        "MouserPartNumber": "603-RC0603FR-0710KL", "LifecycleStatus": null, "IsDiscontinued": "false",
        "ProductAttributes": [
            {"AttributeName": "Verpackung", "AttributeValue": "Cut Tape"},
            {"AttributeName": "Verpackung", "AttributeValue": "MouseReel"},
            {"AttributeName": "Verpackung", "AttributeValue": "Reel"},
            {"AttributeName": "Standard Pack Qty", "AttributeValue": "5000"}
        ],
        "PriceBreaks": breaks,
        "ProductDetailUrl": "https://www.mouser.de/ProductDetail/YAGEO/RC0603FR-0710KL?qs=abc",
        "Reeling": true, "ROHSStatus": "RoHS Compliant"
    })
}

fn timer(m: &Mock) -> J {
    json!({
        "Availability": "45.000 auf Lager", "AvailabilityInStock": "45000",
        "DataSheetUrl": format!("{}/ds/ne555.pdf", m.files), "ImagePath": format!("{}/img/ne555.jpg", m.files),
        "Category": "Timer & Hilfsprodukte", "Description": "Timer & Hilfsprodukte Single Bipolar Timer bedrahtet PDIP-8",
        "Manufacturer": "Texas Instruments", "ManufacturerPartNumber": "NE555P", "Min": "1", "Mult": "1",
        "MouserPartNumber": "595-NE555P",
        "ProductAttributes": [{"AttributeName": "Verpackung", "AttributeValue": "Tube"}, {"AttributeName": "Standard Pack Qty", "AttributeValue": "50"}],
        "PriceBreaks": [{"Quantity": 1, "Price": "0,52 €", "RawPrice": 0.52, "Currency": "EUR"}, eur(10, "0,40 €"), eur(25, "0,36 €"), eur(100, "1.234,50 €")],
        "ProductDetailUrl": "https://www.mouser.de/ProductDetail/Texas-Instruments/NE555P?qs=xyz"
    })
}

/// A part Mouser lists but does not sell (MouserPartNumber "N/A").
fn not_sold() -> J {
    json!({"ManufacturerPartNumber": "NE555P", "Manufacturer": "STMicroelectronics", "MouserPartNumber": "N/A", "PriceBreaks": [], "Description": "Timer"})
}

fn answer(status: u16, headers: Vec<(&'static str, String)>, body: J) -> Response {
    let mut r = (StatusCode::from_u16(status).unwrap(), axum::Json(body)).into_response();
    for (k, v) in headers {
        r.headers_mut().insert(k, v.parse().unwrap());
    }
    r
}

fn results(parts: Vec<J>, total: i64) -> J {
    json!({"Errors": [], "SearchResults": {"NumberOfResult": total, "Parts": parts}})
}

#[derive(serde::Deserialize)]
struct KeyQ {
    #[serde(rename = "apiKey")]
    api_key: Option<String>,
}

/// Records the call; a scripted answer or a refused key as Err.
async fn before(m: &M, endpoint: &str, key: Option<String>, req: Request) -> Result<J, Response> {
    let body: J = serde_json::from_slice(&axum::body::to_bytes(req.into_body(), 1 << 20).await.unwrap()).unwrap_or(J::Null);
    let mut g = m.lock().unwrap();
    g.calls.push((endpoint.into(), key.clone(), body.clone()));
    if let Some((s, h, b)) = g.script.pop_front() {
        return Err(answer(s, h, b));
    }
    if key.as_deref() != Some(KEY) {
        // a refused key: 200 with Errors
        return Err(answer(200, vec![], json!({"Errors": [{"Id": 0, "Code": "Invalid", "Message": "Invalid unique identifier.", "PropertyName": "API Key"}], "SearchResults": null})));
    }
    Ok(body)
}

async fn keyword(State(m): State<M>, Query(q): Query<KeyQ>, req: Request) -> Response {
    if let Err(r) = before(&m, "keyword", q.api_key, req).await {
        return r;
    }
    let g = m.lock().unwrap();
    answer(200, vec![], results(vec![resistor(&g), timer(&g), resistor(&g)], 2817))
}

async fn partnumber(State(m): State<M>, Query(q): Query<KeyQ>, req: Request) -> Response {
    let body = match before(&m, "partnumber", q.api_key, req).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let nr = body["SearchByPartRequest"]["mouserPartNumber"].as_str().unwrap_or("").to_ascii_uppercase();
    let g = m.lock().unwrap();
    let parts = match nr.as_str() {
        "603-RC0603FR-0710KL" | "RC0603FR-0710KL" => vec![resistor(&g)],
        "595-NE555P" | "NE555P" => vec![not_sold(), timer(&g)],
        _ => vec![],
    };
    let n = parts.len() as i64;
    answer(200, vec![], results(parts, n))
}

async fn mock() -> M {
    let m: M = Arc::new(Mutex::new(Mock::default()));
    let files = Router::new()
        .route("/ds/{name}", get(|| async { ([("content-type", "application/pdf")], PDF) }))
        .route("/img/{name}", get(|| async { ([("content-type", "image/jpeg")], JPG) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let faddr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, files).await.unwrap() });
    crate::httpc::TEST_PUBLIC_HOSTS.with(|h| h.borrow_mut().push(("files.test".into(), faddr)));
    m.lock().unwrap().files = format!("http://files.test:{}", faddr.port());
    let app = Router::new().route("/api/v1/search/keyword", post(keyword)).route("/api/v1/search/partnumber", post(partnumber)).with_state(m.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    TEST_BASE.with(|b| *b.borrow_mut() = Some(format!("http://{addr}")));
    m
}

/// An elager.ini with the test key (plus `extra` lines in [Mouser]).
fn ini_file(dir: &std::path::Path, extra: &str) -> std::path::PathBuf {
    let p = dir.join("ElageR.ini");
    std::fs::write(&p, format!("[Mouser]\nApiKey={KEY}\n{extra}")).unwrap();
    p
}

fn client(ini: &std::path::Path) -> Client {
    Client::new(mouser::require(&ElagerIni::load(ini.to_path_buf()).unwrap()).unwrap())
}

fn busy(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Busy(_)))
}

fn calls(m: &M) -> usize {
    m.lock().unwrap().calls.len()
}

// ---------------------------------------------------------------------------
// Configuration and parsing
// ---------------------------------------------------------------------------

#[test]
fn config_needs_the_key_and_hides_it() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("ElageR.ini");
    std::fs::write(&p, "[Mouser]\nTageslimit=10\n").unwrap();
    let ini = ElagerIni::load(p.clone()).unwrap();
    assert!(mouser::config(&ini).is_none());
    assert!(mouser::require(&ini).unwrap_err().to_string().contains("nicht eingerichtet"));
    let s = mouser::settings(&ini);
    assert!(!s.configured && !s.nightly && s.daily_limit == 10 && s.nightly_hour == 3 && s.nightly_max == 200);
    std::fs::write(&p, "[Mouser]\nApiKey=very-secret-key\nAbgleich=1\nAbgleichStunde=30\n").unwrap();
    let ini = ElagerIni::load(p).unwrap();
    TEST_BASE.with(|b| *b.borrow_mut() = None);
    let c = mouser::config(&ini).unwrap();
    assert_eq!((c.base.as_str(), c.daily_limit), (mouser::BASE, 1000));
    assert!(!format!("{c:?}").contains("very-secret"));
    let s = mouser::settings(&ini);
    assert!(s.configured && s.nightly && s.nightly_hour == 23);
    assert!(!serde_json::to_string(&s).unwrap().contains("very-secret"));
}

#[test]
fn prices_are_parsed_in_any_locale() {
    let p = |t: &str| parse_price(t, None);
    // the text shows its decimal separator
    assert_eq!(p("0,123 €"), Some(0.123));
    assert_eq!(p("1,23 €"), Some(1.23));
    assert_eq!(p("1.234,56 €"), Some(1234.56));
    assert_eq!(p("1\u{a0}234,5\u{a0}€"), Some(1234.5));
    assert_eq!(p("0,00271 €"), Some(0.00271));
    assert_eq!(p("€ 0,50"), Some(0.5));
    assert_eq!(p("$0.12"), Some(0.12));
    assert_eq!(p("$1,234.56"), Some(1234.56));
    assert_eq!(p("€0.123"), Some(0.123));
    assert_eq!(p("£2.50"), Some(2.5));
    assert_eq!(p("CHF 1'234.50"), Some(1234.5));
    assert_eq!(p("1.234.567"), Some(1_234_567.0));
    assert_eq!(p("12 €"), Some(12.0));
    // one separator with three digits after it: only with the product's other prices, never guessed
    for t in ["1.234 €", "€ 1,234", "$1,234", "€1.234", "1,234"] {
        assert_eq!(p(t), None, "{t}");
        assert_eq!(mouser::decimal_comma(t), None, "{t}");
    }
    assert_eq!(parse_price("1.234 €", Some(true)), Some(1234.0));
    assert_eq!(parse_price("€ 1,234", Some(true)), Some(1.234));
    assert_eq!(parse_price("$1,234", Some(false)), Some(1234.0));
    assert_eq!(parse_price("€1.234", Some(false)), Some(1.234));
    // what the text shows wins over the hint
    assert_eq!(parse_price("0,50 €", Some(false)), Some(0.5));
    // nothing usable
    for t in ["", "€", "Anfrage", "0,00 €", "-1,00 €"] {
        assert_eq!(parse_price(t, Some(true)), None, "{t}");
    }
}

#[test]
fn ambiguous_prices_follow_the_other_breaks_or_are_left_out() {
    let part = |breaks: J| mouser::parse_part(&json!({"ManufacturerPartNumber": "X", "MouserPartNumber": "1-X", "PriceBreaks": breaks})).unwrap();
    // "€ 0,52" tells: comma decimal, so "€ 1,234" is 1.234 (Dutch style), not 1234
    let p = part(json!([eur(1, "€ 1,234"), eur(10, "€ 0,52")]));
    assert_eq!(p.variations[0].breaks.iter().map(|b| b.unit_price).collect::<Vec<_>>(), [1.234, 0.52]);
    // German: "1.234 €" next to "0,10 €" is 1234
    let p = part(json!([eur(1, "1.234 €"), eur(10, "0,10 €")]));
    assert_eq!(p.variations[0].breaks[0].unit_price, 1234.0);
    // nothing tells: the break is left out, RawPrice still counts
    let p = part(json!([eur(1, "1,234 €"), {"Quantity": 10, "Price": "1,111 €", "RawPrice": 1.111, "Currency": "EUR"}]));
    assert_eq!(p.variations[0].breaks.iter().map(|b| b.qty).collect::<Vec<_>>(), [10]);
}

#[test]
fn parts_are_parsed_and_suggested() {
    let m = Mock { files: "http://f".into(), ..Default::default() };
    let r = mouser::parse_search(&results(vec![resistor(&m), timer(&m), resistor(&m), not_sold()], 2817), "x");
    assert_eq!(r.total, 2817);
    // each Mouser number once; a part Mouser does not sell has no order variation
    assert_eq!(r.products.iter().map(|p| p.mpn.as_str()).collect::<Vec<_>>(), ["RC0603FR-0710KL", "NE555P", "NE555P"]);
    let res = &r.products[0];
    assert_eq!((res.shop, res.manufacturer.as_deref(), res.smd, res.stock), ("mouser", Some("YAGEO"), Some(true), Some(1_234_567)));
    assert_eq!((res.currency.as_str(), res.net), ("EUR", true));
    let v = &res.variations[0];
    assert_eq!((v.order_no.as_str(), v.moq, v.standard_package, v.packaging.as_deref()), ("603-RC0603FR-0710KL", 1, Some(5000), Some("Cut Tape, MouseReel, Reel")));
    assert_eq!(v.breaks.iter().map(|b| (b.qty, b.unit_price)).collect::<Vec<_>>(), [(1, 0.10), (10, 0.048), (100, 0.017), (1000, 0.007), (5000, 0.003)]);
    // SMD resistor: the shared rule, break 100 in packs of 100
    let s = res.suggestion.as_ref().unwrap();
    assert_eq!((s.order_no.as_str(), s.break_qty, s.pack, s.unit_price, s.smd_rlc), ("603-RC0603FR-0710KL", 100, 100, 0.017, true));
    let ic = &r.products[1];
    assert_eq!(ic.smd, Some(false), "bedrahtet");
    assert_eq!(ic.variations[0].breaks.last().unwrap().unit_price, 1234.5);
    let s = ic.suggestion.as_ref().unwrap();
    assert_eq!((s.break_qty, s.pack, s.smd_rlc), (1, 1, false));
    assert!(r.products[2].variations.is_empty() && r.products[2].suggestion.is_none());
    // dollars stay dollars
    let m2 = Mock { dollars: true, ..Default::default() };
    let p = mouser::parse_part(&resistor(&m2)).unwrap();
    assert_eq!((p.currency.as_str(), p.variations[0].breaks[1].unit_price), ("USD", 0.018));
    // a break in another currency than the first is left out; only http(s) links
    let mut x = timer(&m);
    x["PriceBreaks"][2]["Currency"] = json!("USD");
    x["DataSheetUrl"] = json!("file:///etc/passwd");
    let p = mouser::parse_part(&x).unwrap();
    assert_eq!(p.variations[0].breaks.iter().map(|b| b.qty).collect::<Vec<_>>(), [1, 10, 100]);
    assert_eq!(p.datasheet_url, None);
    assert!(mouser::parse_part(&json!({"MouserPartNumber": "1-X"})).is_none(), "no MPN, no product");
    // a part number search: the Mouser number first, else the first part with that MPN
    let v = results(vec![not_sold(), timer(&m)], 2);
    assert_eq!(mouser::pick(&v, "595-ne555p").unwrap().manufacturer.as_deref(), Some("Texas Instruments"));
    assert!(mouser::pick(&v, "LM358").is_none());
}

// ---------------------------------------------------------------------------
// Client against the mock: key, limits, cache, redaction
// ---------------------------------------------------------------------------

#[tokio::test]
async fn calls_send_the_key_only_as_parameter_and_never_show_it() {
    let d = tempfile::tempdir().unwrap();
    let m = mock().await;
    let c = client(&ini_file(d.path(), ""));
    let r = c.search("rc0603   10k", 10, false).await.unwrap();
    assert!(!r.cached && r.products.len() == 2 && r.total == 2817);
    {
        let g = m.lock().unwrap();
        assert_eq!(g.calls[0].1.as_deref(), Some(KEY), "apiKey arrives as sent");
        assert_eq!(g.calls[0].2, json!({"SearchByKeywordRequest": {"keyword": "rc0603 10k", "records": 10, "startingRecord": 0}}));
    }
    assert!(c.search("RC0603 10K", 10, false).await.unwrap().cached);
    let p = c.details("595-NE555P", false).await.unwrap();
    assert_eq!(p.variations[0].order_no, "595-NE555P");
    assert_eq!(m.lock().unwrap().calls[1].2, json!({"SearchByPartRequest": {"mouserPartNumber": "595-NE555P", "partSearchOptions": "Exact"}}));
    assert_eq!(calls(&m), 2);
    // unknown and malformed numbers
    let e = c.details("GIBTSNICHT", false).await.unwrap_err();
    assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::NotFound(_))), "{e}");
    assert!(c.details("ab", false).await.is_err() && c.details("595-NE555P|603-X", false).await.is_err());
    assert_eq!(calls(&m), 3, "malformed numbers are not sent");

    // the key is replaced in every text, plain and percent-encoded
    let enc = percent_encoding::utf8_percent_encode(KEY, percent_encoding::NON_ALPHANUMERIC).to_string();
    let t = c.redact(&format!("error sending request for url (http://x/api/v1/search/keyword?apiKey={enc}) key {KEY}"));
    assert!(!t.contains(KEY) && !t.contains(&enc) && t.contains("apiKey=***"), "{t}");
    // also echoed in other case or with lower-case escapes
    let t = c.redact(&format!("{} {}", KEY.to_uppercase(), enc.to_lowercase()));
    assert_eq!(t, "*** ***");
    // an error text of Mouser that repeats the key: not shown
    m.lock().unwrap().script.push_back((500, vec![], json!({"Errors": [{"Message": format!("Internal error for key {KEY}")}]})));
    let e = c.details("603-RC0603FR-0710KL", true).await.unwrap_err();
    assert!(!format!("{e:#}").contains(KEY) && format!("{e:#}").contains("HTTP 500"), "{e:#}");
    // a connection error (nothing listens there) names no key either
    let mut cfg = mouser::require(&ElagerIni::load(d.path().join("ElageR.ini")).unwrap()).unwrap();
    cfg.base = "http://127.0.0.1:9".into();
    let e = Client::new(cfg).details("595-NE555P", true).await.unwrap_err();
    assert!(!format!("{e:#}").contains(KEY) && !format!("{e:#}").contains(&enc) && format!("{e:#}").contains("nicht erreichbar"), "{e:#}");
    // status and test: no key
    let st = mouser::status(&ElagerIni::load(d.path().join("ElageR.ini")).unwrap()).await;
    let txt = serde_json::to_string(&st).unwrap();
    assert!(st.settings.configured && st.usage.calls >= 4 && !txt.contains(KEY) && !txt.contains(&enc), "{txt}");
    assert_eq!(c.test().await.unwrap(), "EUR");

    // a wrong key: Mouser's 200 with Errors becomes a clear refusal
    let p = d.path().join("wrong.ini");
    std::fs::write(&p, "[Mouser]\nApiKey=wrong-key\n").unwrap();
    let e = client(&p).test().await.unwrap_err();
    assert!(e.to_string().contains("lehnt den Schlüssel ab") && e.to_string().contains("Search API") && !e.to_string().contains("wrong-key"), "{e}");
    let st = mouser::status(&ElagerIni::load(p).unwrap()).await;
    assert!(st.usage.last_error.unwrap().contains("lehnt den Schlüssel ab"));
}

#[tokio::test]
async fn rate_limits_are_respected() {
    let d = tempfile::tempdir().unwrap();
    let m = mock().await;
    let c = client(&ini_file(d.path(), "Tageslimit=5\n"));
    // a short burst limit: waited for once
    m.lock().unwrap().script.push_back((429, vec![("retry-after", "1".into())], json!({"Errors": [{"Message": "Too many requests"}]})));
    let t = std::time::Instant::now();
    c.details("595-NE555P", false).await.unwrap();
    assert!(t.elapsed() >= std::time::Duration::from_millis(900));
    assert_eq!(calls(&m), 2);
    // a long one: refused
    m.lock().unwrap().script.push_back((429, vec![("retry-after", "60".into())], json!({"Errors": [{"Message": "Too many requests"}]})));
    let e = c.details("603-RC0603FR-0710KL", false).await.unwrap_err();
    assert!(busy(&e) && e.to_string().contains("in 60 s"), "{e}");
    // Mouser's daily limit (200 with Errors): no calls until tomorrow
    m.lock().unwrap().script.push_back((200, vec![], json!({"Errors": [{"Code": "TooManyRequests", "Message": "Maximum calls per day exceeded."}], "SearchResults": null})));
    let e = c.details("603-RC0603FR-0710KL", false).await.unwrap_err();
    assert!(busy(&e) && e.to_string().contains("Tageslimit erreicht"), "{e}");
    let n = calls(&m);
    assert!(busy(&c.search("ne555", 5, false).await.unwrap_err()));
    assert_eq!(calls(&m), n, "no call while blocked");
    assert_eq!(mouser::calls_left(c.config()).await, 0);
    // answers already cached still come
    assert_eq!(c.details("595-ne555p", false).await.unwrap().mpn, "NE555P");

    // own daily limit with another key (another slot)
    let p = d.path().join("own.ini");
    std::fs::write(&p, format!("[Mouser]\nApiKey={KEY}-2\nTageslimit=2\n")).unwrap();
    let m2 = mock().await;
    let c2 = client(&p);
    // the mock knows only KEY: the refusal still counts as a call
    assert!(c2.details("595-NE555P", false).await.is_err());
    assert!(c2.details("603-RC0603FR-0710KL", false).await.is_err());
    let e = c2.search("x", 1, false).await.unwrap_err();
    assert!(busy(&e) && e.to_string().contains("Tageslimit von ElagER"), "{e}");
    assert_eq!(calls(&m2), 2);
}

// ---------------------------------------------------------------------------
// Writes: offer, refresh, data of a new part
// ---------------------------------------------------------------------------

async fn part(db: &Db, name: &str) -> (i64, i64) {
    let mut tx = db.begin("test").await.unwrap();
    let typ = crud::insert(&mut tx, "tree_typ", &crate::data! {"bezeichnung" => format!("Typ {name}")}).await.unwrap();
    let b = crud::insert(&mut tx, "bauteil", &crate::data! {"bezeichnung" => name, "tree_typ_id" => typ}).await.unwrap();
    let v = crud::insert(&mut tx, "bauteilvariante", &crate::data! {"bauteil_id" => b, "bezeichnung" => "0603", "smd" => 1, "status" => 0}).await.unwrap();
    tx.commit().await.unwrap();
    (b, v)
}

fn offer_req(variant_id: i64, order_no: &str) -> OfferRequest {
    OfferRequest { variant_id, order_no: order_no.into(), break_qty: None, pack: None, all_breaks: false, supplier_id: None, create_supplier: false }
}

#[tokio::test]
async fn offers_are_created_in_euro_only_and_refreshed() {
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let m = mock().await;
    let c = client(&ini_file(d.path(), ""));
    let a = Actor::new("tester");
    let (b, v) = part(&db, "10k 0603").await;

    // no Mouser address: asked first
    let e = apply::create_offer(&db, &a, &c, &offer_req(v, "603-RC0603FR-0710KL")).await.unwrap_err();
    assert!(e.downcast_ref::<apply::SupplierMissing>().is_some() && e.to_string().contains("„Mouser“"), "{e}");
    // an existing address "Mouser Electronics" is found by name
    let mut tx = db.begin("test").await.unwrap();
    let adr = crud::insert(&mut tx, "adr", &crate::data! {"bezeichnung" => "Mouser Electronics", "lieferant" => 1}).await.unwrap();
    tx.commit().await.unwrap();
    let r = apply::create_offer(&db, &a, &c, &offer_req(v, "603-RC0603FR-0710KL")).await.unwrap();
    assert!(!r.supplier_created && r.supplier_id == adr && r.currency == "EUR");
    let row = crud::get(&db, "bauteiladr", r.offers[0].id).await.unwrap().unwrap();
    assert_eq!(row.text("bestellnr").as_deref(), Some("603-RC0603FR-0710KL"));
    // SMD resistor: break 100, pack 100 → 1.70 per pack
    assert_eq!((row.float("epreis"), row.float("vpemenge"), row.int("epmenge"), row.int("bauteil_id")), (Some(1.7), Some(100.0), Some(1), Some(b)));
    assert!(row.text("bemerkung").unwrap().starts_with("Mouser: https://www.mouser.de/"));

    // refresh: an old price is corrected, one call per order number, asked fresh
    db.execute_raw(&format!("UPDATE bauteiladr SET EPreis = 2.0, WDatum = NULL WHERE ID = {}", r.offers[0].id)).await.unwrap();
    let n = calls(&m);
    let rep = apply::refresh(&db, &a, &c, Scope::Part(b), u32::MAX).await.unwrap();
    assert_eq!((rep.checked, rep.updated, rep.calls), (1, 1, 1), "{rep:?}");
    assert_eq!(calls(&m), n + 1);
    assert_eq!(crud::get(&db, "bauteiladr", r.offers[0].id).await.unwrap().unwrap().float("epreis"), Some(1.7));
    assert_eq!(rep.items[0].stock, Some(1_234_567));
    apply::refresh(&db, &a, &c, Scope::All, u32::MAX).await.unwrap();
    assert_eq!(mouser::status(&ElagerIni::load(d.path().join("ElageR.ini")).unwrap()).await.last_refresh.unwrap().checked, 1);

    // dollars: shown, but neither taken over nor refreshed
    m.lock().unwrap().dollars = true;
    let p = c.details("603-RC0603FR-0710KL", true).await.unwrap();
    assert_eq!(p.currency, "USD");
    let e = apply::create_offer(&db, &a, &c, &offer_req(v, "603-RC0603FR-0710KL")).await.unwrap_err();
    assert!(e.to_string().contains("in USD") && e.to_string().contains("nur in Euro"), "{e}");
    let rep = apply::refresh(&db, &a, &c, Scope::Variant(v), u32::MAX).await.unwrap();
    assert!(rep.updated == 0 && rep.failed.len() == 1 && rep.failed[0].error.contains("nur in Euro"), "{rep:?}");
    assert_eq!(crud::get(&db, "bauteiladr", r.offers[0].id).await.unwrap().unwrap().float("epreis"), Some(1.7));
    assert_eq!(db.query("SELECT ID FROM bauteiladr", &[]).await.unwrap().len(), 1);
}

#[tokio::test]
async fn new_address_and_data_of_a_new_part() {
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let _m = mock().await;
    let c = client(&ini_file(d.path(), ""));
    let a = Actor::new("tester");
    let (_, v) = part(&db, "NE555").await;
    let mut req = offer_req(v, "595-NE555P");
    req.create_supplier = true;
    let r = apply::create_offer(&db, &a, &c, &req).await.unwrap();
    assert!(r.supplier_created);
    let adr = crud::get(&db, "adr", r.supplier_id).await.unwrap().unwrap();
    assert_eq!((adr.text("bezeichnung").as_deref(), adr.text("firma").as_deref(), adr.int("lieferant")), (Some("Mouser"), Some("Mouser Electronics"), Some(1)));
    assert!(adr.text("internet").unwrap().contains("mouser.de") && adr.text("internet").unwrap().contains("<BESTELLNR>"));
    let row = crud::get(&db, "bauteiladr", r.offers[0].id).await.unwrap().unwrap();
    assert_eq!((row.float("epreis"), row.int("epmenge")), (Some(0.52), Some(1)));

    // data of a new part: variant (THT), manufacturer, datasheet, picture
    let mut tx = db.begin("test").await.unwrap();
    let typ = crud::insert(&mut tx, "tree_typ", &crate::data! {"bezeichnung" => "Timer"}).await.unwrap();
    let b = crud::insert(&mut tx, "bauteil", &crate::data! {"bezeichnung" => "NE555 neu", "tree_typ_id" => typ}).await.unwrap();
    let ti = crud::insert(&mut tx, "adr", &crate::data! {"bezeichnung" => "Texas Instruments", "hersteller" => 1}).await.unwrap();
    tx.commit().await.unwrap();
    let req = AdoptRequest { part_id: b, order_no: "595-NE555P".into(), create_variant: true, variant_id: None, datasheet: true, photo: true, create_manufacturer: false };
    let r = apply::adopt(&db, &a, &c, &req).await.unwrap();
    let vid = r.variant_id.unwrap();
    let row = crud::get(&db, "bauteilvariante", vid).await.unwrap().unwrap();
    assert_eq!((row.text("artikelnr").as_deref(), row.int("adr_id"), row.int("smd")), (Some("NE555P"), Some(ti), Some(0)));
    let ds = crate::domain::datasheets::get(&db, r.datasheet_id.unwrap()).await.unwrap();
    assert_eq!(ds.get("art").and_then(Value::to_text).as_deref(), Some("datei"));
    assert!(r.photo_id.is_some(), "{r:?}");
    // Mouser names no package: nothing to report about it
    assert!(r.warnings.is_empty(), "{r:?}");
}

// ---------------------------------------------------------------------------
// Rights, REST and the MCP tool
// ---------------------------------------------------------------------------

#[test]
fn routes_need_their_rights() {
    use crate::api::route_right;
    use crate::auth::Right::*;
    use axum::http::Method;
    assert_eq!(route_right(&Method::GET, "/shops/mouser/search"), None);
    assert_eq!(route_right(&Method::GET, "/shops/mouser/product"), None);
    assert_eq!(route_right(&Method::GET, "/shops/mouser/status"), Some(Einstellungen));
    assert_eq!(route_right(&Method::POST, "/shops/mouser/test"), Some(Einstellungen));
    assert_eq!(route_right(&Method::POST, "/shops/mouser/offer"), Some(Bestellungen));
    assert_eq!(route_right(&Method::POST, "/shops/mouser/refresh"), Some(Bestellungen));
    assert_eq!(route_right(&Method::POST, "/shops/mouser/adopt"), Some(Teile));
}

fn app_state(db: Db, ini: std::path::PathBuf) -> crate::api::Shared {
    Arc::new(crate::api::AppState {
        db,
        loopback_only: true,
        ini_path: None,
        files: Default::default(),
        default_user: "tester".into(),
        ai_user: "KI-Test".into(),
        ai_readonly: true,
        token: None,
        read_token: "x".into(),
        elager_ini: ini,
        settings_locked: None,
        ui: Default::default(),
        chats: Default::default(),
        auth: Default::default(),
    })
}

#[tokio::test]
async fn offer_with_new_address_needs_the_parts_right() {
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let _m = mock().await;
    let st = app_state(db.clone(), ini_file(d.path(), ""));
    let (_, v) = part(&db, "rechte").await;
    let u = crate::auth::SessionUser { id: 1, name: "einkauf".into(), rolle: Some("einkauf".into()), rechte: vec![crate::auth::Right::Bestellungen], client: None };
    let body = json!({"variant_id": v, "order_no": "603-RC0603FR-0710KL", "create_supplier": true});
    let r = super::http::offer_for_test_at(st.clone(), crate::api::Access::Session(u.clone()), "mouser", body.clone()).await;
    assert_eq!(r.unwrap_err().into_response().status(), StatusCode::FORBIDDEN);
    assert!(db.query("SELECT ID FROM adr", &[]).await.unwrap().is_empty());
    let mut u2 = u;
    u2.rechte.push(crate::auth::Right::Teile);
    let r = super::http::offer_for_test_at(st, crate::api::Access::Session(u2), "mouser", body).await.map_err(|e| e.message()).unwrap();
    assert!(r.supplier_created);
}

#[tokio::test]
async fn mcp_supplier_lookup_at_mouser_reads_only() {
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let st = app_state(db.clone(), d.path().join("missing.ini"));
    let (err, v) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({"shop": "mouser", "query": "ne555"})).await;
    assert!(err && v.as_str().unwrap().contains("Mouser ist nicht eingerichtet"), "{v}");
    let _m = mock().await;
    let st = app_state(db.clone(), ini_file(d.path(), ""));
    let (err, v) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({"shop": "mouser", "query": "rc0603", "limit": 1})).await;
    assert!(!err, "{v}");
    assert_eq!(v["products"].as_array().unwrap().len(), 1);
    assert_eq!(v["products"][0]["suggestion"]["pack"], 100);
    assert!(!v.to_string().contains(KEY));
    let (err, v) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({"shop": "Mouser", "part_no": "595-NE555P"})).await;
    assert!(!err && v["product"]["variations"][0]["order_no"] == "595-NE555P" && v["product"]["currency"] == "EUR", "{v}");
    // DigiKey is not set up in this ini
    let (err, _) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({"query": "x"})).await;
    assert!(err);
    let (err, _) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({"shop": "tme", "query": "x"})).await;
    assert!(err);
    assert!(db.query("SELECT ID FROM bauteiladr", &[]).await.unwrap().is_empty());
}
