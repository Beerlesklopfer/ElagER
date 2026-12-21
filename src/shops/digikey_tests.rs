// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Tests of the supplier interfaces against a local mock of the DigiKey API
//! (127.0.0.1, recorded answer shapes of the v4 OpenAPI description). Never
//! the real API, never a real key.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use serde_json::{json, Value as J};

use super::apply::{self, AdoptRequest, OfferRequest, Scope};
use super::digikey::{self, Client, TEST_BASE};
use super::*;
use crate::db::{crud, Db, RowExt, Value};
use crate::domain::{Actor, DomainError};
use crate::settings::ElagerIni;

const ID: &str = "test-client-id";
const SECRET: &str = "test-secret-not-real";

/// A minimal PDF and JPEG for the downloads.
const PDF: &[u8] = b"%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";
const JPG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0xFF, 0xD9];

#[derive(Default)]
struct Mock {
    /// tokens issued (the number is part of the token)
    tokens: u32,
    /// tokens the product endpoints accept
    valid: Vec<String>,
    expires_in: u64,
    /// product calls: (path, headers)
    calls: Vec<(String, HeaderMap)>,
    /// bodies of the keyword searches
    bodies: Vec<J>,
    /// answers given before the normal ones: (status, headers, body)
    script: VecDeque<(u16, Vec<(&'static str, String)>, J)>,
    /// address of the file server (datasheet, picture)
    files: String,
    /// the token endpoint refuses
    refuse_token: bool,
}

type M = Arc<Mutex<Mock>>;

fn resistor(files: &str) -> J {
    json!({
        "Description": {"ProductDescription": "RES 10K OHM 1% 1/10W 0603", "DetailedDescription": "10 kOhms ±1% 0.1W Chip Resistor 0603"},
        "Manufacturer": {"Id": 13, "Name": "YAGEO"},
        "ManufacturerProductNumber": "RC0603FR-0710KL",
        "UnitPrice": 0.09,
        "ProductUrl": "https://www.digikey.de/de/products/detail/yageo/RC0603FR-0710KL/727676",
        "DatasheetUrl": format!("{files}/ds/rc0603.pdf"),
        "PhotoUrl": format!("{files}/img/rc0603.jpg"),
        "QuantityAvailable": 1_234_567,
        "ProductStatus": {"Id": 0, "Status": "Aktiv"},
        "Discontinued": false, "EndOfLife": false,
        "Category": {"CategoryId": 2, "Name": "Widerstände", "ChildCategories": [{"CategoryId": 52, "Name": "Chip-Widerstand - Oberflächenmontage", "ChildCategories": []}]},
        "Parameters": [
            {"ParameterId": 2085, "ParameterText": "Resistance", "ParameterType": "String", "ValueId": "1", "ValueText": "10 kOhms"},
            {"ParameterId": 69, "ParameterText": "Mounting Type", "ParameterType": "String", "ValueId": "2", "ValueText": "Surface Mount"},
            {"ParameterId": 16, "ParameterText": "Package / Case", "ParameterType": "String", "ValueId": "3", "ValueText": "0603 (1608 Metric)"},
            {"ParameterId": 1291, "ParameterText": "Supplier Device Package", "ParameterType": "String", "ValueId": "4", "ValueText": "0603"}
        ],
        "ProductVariations": [
            {"DigiKeyProductNumber": "311-10.0KHRTR-ND", "PackageType": {"Id": 1, "Name": "Tape & Reel (TR)"}, "StandardPricing": [{"BreakQuantity": 5000, "UnitPrice": 0.00271, "TotalPrice": 13.55}], "MyPricing": [], "MarketPlace": false, "TariffActive": false, "QuantityAvailableforPackageType": 1_000_000, "MinimumOrderQuantity": 5000, "StandardPackage": 5000, "DigiReelFee": 0.0},
            {"DigiKeyProductNumber": "311-10.0KHRCT-ND", "PackageType": {"Id": 2, "Name": "Cut Tape (CT)"}, "StandardPricing": [
                {"BreakQuantity": 10, "UnitPrice": 0.048, "TotalPrice": 0.48},
                {"BreakQuantity": 1, "UnitPrice": 0.09, "TotalPrice": 0.09},
                {"BreakQuantity": 100, "UnitPrice": 0.0165, "TotalPrice": 1.65},
                {"BreakQuantity": 1000, "UnitPrice": 0.0072, "TotalPrice": 7.2}
            ], "MarketPlace": false, "QuantityAvailableforPackageType": 234_567, "MinimumOrderQuantity": 1, "StandardPackage": 5000},
            {"DigiKeyProductNumber": "311-10.0KHRDKR-ND", "PackageType": {"Id": 243, "Name": "Digi-Reel®"}, "StandardPricing": [{"BreakQuantity": 1, "UnitPrice": 0.09, "TotalPrice": 0.09}], "MarketPlace": false, "QuantityAvailableforPackageType": 10, "MinimumOrderQuantity": 1, "StandardPackage": 5000, "DigiReelFee": 7.0}
        ]
    })
}

fn timer(files: &str) -> J {
    json!({
        "Description": {"ProductDescription": "IC OSC SINGLE TIMER 100KHZ 8-DIP", "DetailedDescription": "555 Type, Timer/Oscillator (Single) IC 100kHz 8-PDIP"},
        "Manufacturer": {"Id": 296, "Name": "Texas Instruments"},
        "ManufacturerProductNumber": "NE555P",
        "ProductUrl": "https://www.digikey.de/de/products/detail/texas-instruments/NE555P/277057",
        "DatasheetUrl": format!("{files}/ds/ne555.pdf"),
        "PhotoUrl": format!("{files}/img/ne555.jpg"),
        "QuantityAvailable": 45_000,
        "Category": {"Name": "Integrierte Schaltungen (ICs)", "ChildCategories": [{"Name": "Takt/Timing - Programmierbare Timer und Oszillatoren"}]},
        "Parameters": [
            {"ParameterText": "Montageart", "ValueText": "Durchsteckmontage"},
            {"ParameterText": "Gehäuse / Hülle", "ValueText": "8-DIP (0.300\", 7.62mm)"},
            {"ParameterText": "Gehäuse des Lieferanten", "ValueText": "8-PDIP"}
        ],
        "ProductVariations": [
            {"DigiKeyProductNumber": "296-1411-5-ND", "PackageType": {"Name": "Tube"}, "StandardPricing": [
                {"BreakQuantity": 1, "UnitPrice": 0.52}, {"BreakQuantity": 10, "UnitPrice": 0.40}, {"BreakQuantity": 25, "UnitPrice": 0.36}, {"BreakQuantity": 100, "UnitPrice": 0.30}
            ], "MarketPlace": false, "QuantityAvailableforPackageType": 45_000, "MinimumOrderQuantity": 1, "StandardPackage": 50}
        ]
    })
}

fn locale() -> J {
    json!({"Site": "DE", "Language": "de", "Currency": "EUR"})
}

fn authorized(m: &Mock, h: &HeaderMap) -> bool {
    let bearer = h.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    m.valid.iter().any(|t| t == bearer) && h.get("x-digikey-client-id").and_then(|v| v.to_str().ok()) == Some(ID)
}

fn answer(status: u16, headers: Vec<(&'static str, String)>, body: J) -> Response {
    let mut r = (StatusCode::from_u16(status).unwrap(), axum::Json(body)).into_response();
    for (k, v) in headers {
        r.headers_mut().insert(k, v.parse().unwrap());
    }
    r.headers_mut().insert("x-ratelimit-limit", "1000".parse().unwrap());
    r
}

/// Scripted answer, missing token check, else None (normal answer follows).
fn before(m: &mut Mock, path: String, h: HeaderMap) -> Option<Response> {
    let ok = authorized(m, &h);
    m.calls.push((path, h));
    if let Some((s, hd, b)) = m.script.pop_front() {
        return Some(answer(s, hd, b));
    }
    if !ok {
        return Some(answer(401, vec![], json!({"type": "about:blank", "title": "Unauthorized", "status": 401, "detail": "Bearer token expired"})));
    }
    None
}

async fn token(State(m): State<M>, body: String) -> Response {
    let mut m = m.lock().unwrap();
    let form: Vec<(String, String)> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    let get = |k: &str| form.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str());
    if m.refuse_token || get("client_id") != Some(ID) || get("client_secret") != Some(SECRET) || get("grant_type") != Some("client_credentials") {
        return answer(401, vec![], json!({"error": "invalid_client", "error_description": "Client authentication failed"}));
    }
    m.tokens += 1;
    let t = format!("tok-{}", m.tokens);
    m.valid.push(t.clone());
    let exp = if m.expires_in == 0 { 599 } else { m.expires_in };
    answer(200, vec![], json!({"access_token": t, "expires_in": exp, "token_type": "Bearer"}))
}

async fn keyword(State(m): State<M>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let body: J = serde_json::from_slice(&axum::body::to_bytes(body, 1 << 20).await.unwrap()).unwrap_or(J::Null);
    let mut m = m.lock().unwrap();
    m.bodies.push(body);
    if let Some(r) = before(&mut m, "keyword".into(), parts.headers) {
        return r;
    }
    let files = m.files.clone();
    let remaining = 1000 - m.calls.len() as i64;
    answer(200, vec![("x-ratelimit-remaining", remaining.to_string())], json!({
        "Products": [timer(&files), resistor(&files)], "ProductsCount": 2817, "ExactMatches": [resistor(&files)], "SearchLocaleUsed": locale()
    }))
}

async fn details(State(m): State<M>, Path(nr): Path<String>, h: HeaderMap) -> Response {
    let mut m = m.lock().unwrap();
    if let Some(r) = before(&mut m, format!("details {nr}"), h) {
        return r;
    }
    let files = m.files.clone();
    let p = match nr.as_str() {
        "311-10.0KHRCT-ND" | "311-10.0KHRTR-ND" | "RC0603FR-0710KL" => resistor(&files),
        "296-1411-5-ND" | "NE555P" => timer(&files),
        _ => return answer(404, vec![], json!({"title": "Not Found", "status": 404, "detail": "Product not found"})),
    };
    answer(200, vec![("x-ratelimit-remaining", "900".into())], json!({"Product": p, "SearchLocaleUsed": locale(), "AccountIdUsed": 0, "CustomerIdUsed": 0}))
}

/// The mock API and a file server (reached as `files.test`, treated as public).
async fn mock() -> (String, M) {
    let m: M = Arc::new(Mutex::new(Mock::default()));
    let files = Router::new()
        .route("/ds/{name}", get(|| async { ([("content-type", "application/pdf")], PDF) }))
        .route("/img/{name}", get(|| async { ([("content-type", "image/jpeg")], JPG) }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let faddr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, files).await.unwrap() });
    crate::httpc::TEST_PUBLIC_HOSTS.with(|h| h.borrow_mut().push(("files.test".into(), faddr)));
    m.lock().unwrap().files = format!("http://files.test:{}", faddr.port());
    let app = Router::new()
        .route("/v1/oauth2/token", post(token))
        .route("/products/v4/search/keyword", post(keyword))
        .route("/products/v4/search/{nr}/productdetails", get(details))
        .with_state(m.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let base = format!("http://{addr}");
    TEST_BASE.with(|b| *b.borrow_mut() = Some(base.clone()));
    (base, m)
}

/// An elager.ini with the test credentials (plus `extra` lines in [DigiKey]).
fn ini_file(dir: &std::path::Path, extra: &str) -> std::path::PathBuf {
    let p = dir.join("ElageR.ini");
    std::fs::write(&p, format!("[DigiKey]\nClientId={ID}\nClientSecret={SECRET}\n{extra}")).unwrap();
    p
}

fn client(ini: &std::path::Path) -> Client {
    Client::new(digikey::require(&ElagerIni::load(ini.to_path_buf()).unwrap()).unwrap())
}

fn busy(e: &anyhow::Error) -> bool {
    matches!(e.downcast_ref::<DomainError>(), Some(DomainError::Busy(_)))
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

#[test]
fn config_needs_id_and_secret_and_hides_the_secret() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("ElageR.ini");
    std::fs::write(&p, "[DigiKey]\nClientId=abc\n").unwrap();
    let ini = ElagerIni::load(p.clone()).unwrap();
    assert!(digikey::config(&ini).is_none());
    let e = digikey::require(&ini).unwrap_err();
    assert!(e.to_string().contains("nicht eingerichtet"), "{e}");
    let s = digikey::settings(&ini);
    assert!(s.client_id_set && !s.secret_set && !s.configured && !s.nightly && s.daily_limit == 1000 && s.nightly_hour == 3 && s.nightly_max == 200);

    std::fs::write(&p, "[DigiKey]\nClientId=abc\nClientSecret=very-secret\nSandbox=1\nTageslimit=50\nAbgleich=1\nAbgleichStunde=99\n").unwrap();
    let ini = ElagerIni::load(p).unwrap();
    TEST_BASE.with(|b| *b.borrow_mut() = None);
    let c = digikey::config(&ini).unwrap();
    assert_eq!(c.base, digikey::SANDBOX_BASE);
    assert_eq!(c.daily_limit, 50);
    assert!(!format!("{c:?}").contains("very-secret"));
    let s = digikey::settings(&ini);
    assert!(s.configured && s.sandbox && s.nightly && s.nightly_hour == 23);
    assert!(!serde_json::to_string(&s).unwrap().contains("very-secret"));
    std::fs::write(d.path().join("x.ini"), "[DigiKey]\nClientId=abc\nClientSecret=x\n").unwrap();
    assert_eq!(digikey::config(&ElagerIni::load(d.path().join("x.ini")).unwrap()).unwrap().base, digikey::PROD_BASE);
}

// ---------------------------------------------------------------------------
// Parsing and price breaks
// ---------------------------------------------------------------------------

#[test]
fn parses_products_and_suggests_breaks() {
    let r = digikey::parse_search(&json!({"Products": [timer("http://f"), resistor("http://f")], "ExactMatches": [resistor("http://f")], "ProductsCount": 2817, "SearchLocaleUsed": locale()}), "x");
    assert_eq!(r.total, 2817);
    // exact match first, each product once
    assert_eq!(r.products.iter().map(|p| p.mpn.as_str()).collect::<Vec<_>>(), ["RC0603FR-0710KL", "NE555P"]);
    let res = &r.products[0];
    assert_eq!(res.manufacturer.as_deref(), Some("YAGEO"));
    assert_eq!(res.package.as_deref(), Some("0603 (1608 Metric)"));
    assert_eq!(res.supplier_package.as_deref(), Some("0603"));
    assert_eq!(res.smd, Some(true));
    assert_eq!(res.category.as_deref(), Some("Widerstände › Chip-Widerstand - Oberflächenmontage"));
    assert_eq!((res.currency.as_str(), res.net), ("EUR", true));
    let ct = variation(res, "311-10.0khrct-nd").unwrap();
    assert_eq!(ct.breaks.iter().map(|b| b.qty).collect::<Vec<_>>(), [1, 10, 100, 1000], "sorted");
    assert_eq!(ct.packaging.as_deref(), Some("Cut Tape (CT)"));
    // SMD resistor: cut tape (smallest MOQ, more stock than Digi-Reel), break 100, pack 100
    let s = res.suggestion.as_ref().unwrap();
    assert_eq!((s.order_no.as_str(), s.break_qty, s.pack, s.unit_price, s.smd_rlc), ("311-10.0KHRCT-ND", 100, 100, 0.0165, true));
    // German parameter names; through hole: first break, single pieces
    let ic = &r.products[1];
    assert_eq!((ic.package.as_deref(), ic.supplier_package.as_deref(), ic.smd), (Some("8-DIP (0.300\", 7.62mm)"), Some("8-PDIP"), Some(false)));
    let s = ic.suggestion.as_ref().unwrap();
    assert_eq!((s.order_no.as_str(), s.break_qty, s.pack, s.smd_rlc), ("296-1411-5-ND", 1, 1, false));

    // protocol-relative addresses become https, others are dropped
    let mut p = timer("x");
    p["PhotoUrl"] = json!("//mm.digikey.com/Volume0/x.jpg");
    p["DatasheetUrl"] = json!("javascript:alert(1)");
    let p = digikey::parse_product(&p, "EUR").unwrap();
    assert_eq!(p.photo_url.as_deref(), Some("https://mm.digikey.com/Volume0/x.jpg"));
    assert_eq!(p.datasheet_url, None);
    assert!(digikey::parse_product(&json!({"Description": {}}), "EUR").is_none(), "no MPN, no product");
}

#[test]
fn offer_values_per_pack() {
    let p = digikey::parse_product(&resistor("x"), "EUR").unwrap();
    let ct = variation(&p, "311-10.0KHRCT-ND").unwrap();
    // 100 pieces at 0.0165 in packs of 100: 1.65 per pack, from 1 pack
    let o = offer_values(ct, 100, 100).unwrap();
    assert_eq!((o.epreis, o.vpemenge, o.epmenge, o.unit_price), (1.65, 100.0, 1, 0.0165));
    // 1000 pieces in packs of 100: from 10 packs
    assert_eq!(offer_values(ct, 1000, 100).unwrap().epmenge, 10);
    // single pieces from 10 on
    let o = offer_values(ct, 10, 1).unwrap();
    assert_eq!((o.epreis, o.epmenge), (0.048, 10));
    assert!(offer_values(ct, 50, 1).unwrap_err().to_string().contains("vorhanden: 1, 10, 100, 1000"));
    assert!(offer_values(ct, 10, 0).is_err());
    // all breaks in packs of 100: the price of one pack is the break of 100 (not 1 or 10)
    let all = all_offer_values(ct, 100).unwrap();
    assert_eq!(all.iter().map(|o| (o.break_qty, o.epmenge)).collect::<Vec<_>>(), [(100, 1), (1000, 10)]);
    let all = all_offer_values(ct, 1).unwrap();
    assert_eq!(all.len(), 4);
    // a break below one pack is priced at the pieces really bought: break 10
    // in packs of 100 buys 100 pieces at the price of the 100 break (as the refresh does)
    let o = offer_values(ct, 10, 100).unwrap();
    assert_eq!((o.epreis, o.epmenge, o.unit_price), (1.65, 1, 0.0165));
    assert_eq!(unit_price_at(ct, 99), Some(0.048));
    assert_eq!(unit_price_at(ct, 0), None);
}

// ---------------------------------------------------------------------------
// Client against the mock: token, limits, cache
// ---------------------------------------------------------------------------

/// Tokens fetched and API calls made (one lock: a second one in the same
/// expression would deadlock).
fn counts(m: &M) -> (u32, usize) {
    let g = m.lock().unwrap();
    (g.tokens, g.calls.len())
}

#[tokio::test]
async fn token_is_cached_and_renewed() {
    let d = tempfile::tempdir().unwrap();
    let (_, m) = mock().await;
    let c = client(&ini_file(d.path(), ""));
    let r = c.search("rc0603 10k", 10, false).await.unwrap();
    assert!(!r.cached && r.products.len() == 2);
    // headers and body as documented
    {
        let g = m.lock().unwrap();
        let h = &g.calls[0].1;
        assert_eq!(h.get("x-digikey-locale-site").unwrap(), "DE");
        assert_eq!(h.get("x-digikey-locale-language").unwrap(), "de");
        assert_eq!(h.get("x-digikey-locale-currency").unwrap(), "EUR");
        assert_eq!(g.bodies[0], json!({"Keywords": "rc0603 10k", "Limit": 10, "Offset": 0}));
    }
    // the same search again: from the cache, no call
    assert!(c.search("RC0603   10K", 10, false).await.unwrap().cached);
    // another call: the same token
    c.details("296-1411-5-ND", false).await.unwrap();
    assert_eq!(counts(&m), (1, 2));
    // DigiKey refuses the token (expired early): once with a new one
    m.lock().unwrap().valid.clear();
    let p = c.details("NE555P", false).await.unwrap();
    assert_eq!(p.mpn, "NE555P");
    assert_eq!(counts(&m), (2, 4));
    // status: token held, calls counted, DigiKey's remaining kept; never the secret
    let st = digikey::status(&ElagerIni::load(d.path().join("ElageR.ini")).unwrap()).await;
    assert!(st.token_ok && st.usage.calls == 4 && st.usage.remaining == Some(900) && st.usage.tokens == 2, "{st:?}");
    let txt = serde_json::to_string(&st).unwrap();
    assert!(!txt.contains(SECRET) && !txt.contains("tok-"), "{txt}");
    // a token that has expired is fetched anew before the call
    m.lock().unwrap().expires_in = 1;
    c.test().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    c.details("RC0603FR-0710KL", false).await.unwrap();
    assert_eq!(m.lock().unwrap().tokens, 4);
    // wrong credentials: a clear message
    m.lock().unwrap().refuse_token = true;
    let e = c.test().await.unwrap_err();
    assert!(e.to_string().contains("lehnt die Anmeldung ab") && !e.to_string().contains(SECRET), "{e}");
    // unknown product: 404 as not found
    m.lock().unwrap().refuse_token = false;
    let e = c.details("GIBTSNICHT", false).await.unwrap_err();
    assert!(matches!(e.downcast_ref::<DomainError>(), Some(DomainError::NotFound(_))), "{e}");
}

#[tokio::test]
async fn rate_limits_are_respected() {
    let d = tempfile::tempdir().unwrap();
    let (_, m) = mock().await;
    let c = client(&ini_file(d.path(), "Tageslimit=5\n"));
    // burst limit with a short Retry-After: waited for once
    m.lock().unwrap().script.push_back((429, vec![("retry-after", "1".into())], json!({"ErrorResponseVersion": "3.0.0.0", "StatusCode": 429, "ErrorMessage": "BurstLimit exceeded", "ErrorDetails": "Please try again after the number of seconds in the Retry-After header"})));
    let t = std::time::Instant::now();
    c.details("NE555P", false).await.unwrap();
    assert!(t.elapsed() >= std::time::Duration::from_millis(900));
    assert_eq!(m.lock().unwrap().calls.len(), 2);
    // burst limit with a long wait: refused with the time
    m.lock().unwrap().script.push_back((429, vec![("retry-after", "60".into())], json!({"StatusCode": 429, "ErrorMessage": "BurstLimit exceeded"})));
    let e = c.details("296-1411-5-ND", false).await.unwrap_err();
    assert!(busy(&e) && e.to_string().contains("in 60 s"), "{e}");
    // daily limit: no further calls until the time DigiKey gives
    m.lock().unwrap().script.push_back((429, vec![("retry-after", "7200".into())], json!({"StatusCode": 429, "ErrorMessage": "Daily Ratelimit exceeded"})));
    let e = c.details("RC0603FR-0710KL", false).await.unwrap_err();
    assert!(busy(&e) && e.to_string().contains("Tageslimit erreicht"), "{e}");
    let n = m.lock().unwrap().calls.len();
    let e = c.search("ne555", 5, false).await.unwrap_err();
    assert!(busy(&e), "{e}");
    assert_eq!(m.lock().unwrap().calls.len(), n, "no call while blocked");
    let st = digikey::status(&ElagerIni::load(d.path().join("ElageR.ini")).unwrap()).await;
    assert!(st.usage.blocked_until.is_some() && st.usage.last_error.as_deref().unwrap_or("").contains("Tageslimit"));

    // own daily limit ([DigiKey] Tageslimit=2) with a fresh client id
    let d2 = tempfile::tempdir().unwrap();
    let p = d2.path().join("ElageR.ini");
    std::fs::write(&p, format!("[DigiKey]\nClientId={ID}\nClientSecret={SECRET}\nTageslimit=2\n")).unwrap();
    // another slot: same base, so take a new mock
    let (_, m2) = mock().await;
    let c2 = client(&p);
    c2.details("NE555P", false).await.unwrap();
    c2.details("296-1411-5-ND", false).await.unwrap();
    let e = c2.details("RC0603FR-0710KL", false).await.unwrap_err();
    assert!(busy(&e) && e.to_string().contains("Tageslimit von ElagER"), "{e}");
    assert_eq!(m2.lock().unwrap().calls.len(), 2);
    // answers already cached still come
    assert_eq!(c2.details("ne555p", false).await.unwrap().mpn, "NE555P");
    assert_eq!(digikey::calls_left(c2.config()).await, 0);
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
async fn offers_are_created_updated_and_refreshed() {
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let (_, m) = mock().await;
    let c = client(&ini_file(d.path(), ""));
    let a = Actor::new("tester");
    let (b, v) = part(&db, "10k 0603").await;

    // no DigiKey address: asked first, nothing written
    let e = apply::create_offer(&db, &a, &c, &offer_req(v, "311-10.0KHRCT-ND")).await.unwrap_err();
    assert!(e.downcast_ref::<apply::SupplierMissing>().is_some(), "{e}");
    let resp = crate::api::ApiError::from(e).into_response();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body: J = serde_json::from_slice(&axum::body::to_bytes(resp.into_body(), 1 << 16).await.unwrap()).unwrap();
    assert_eq!(body["code"], "supplier_missing");
    assert!(db.query("SELECT ID FROM bauteiladr", &[]).await.unwrap().is_empty());

    // confirmed: the address is created, the proposal (break 100, pack 100) taken
    let mut req = offer_req(v, "311-10.0KHRCT-ND");
    req.create_supplier = true;
    let r = apply::create_offer(&db, &a, &c, &req).await.unwrap();
    assert!(r.supplier_created && r.offers.len() == 1 && r.offers[0].created);
    let adr = crud::get(&db, "adr", r.supplier_id).await.unwrap().unwrap();
    assert_eq!((adr.text("bezeichnung").as_deref(), adr.int("lieferant")), (Some("DigiKey"), Some(1)));
    assert!(adr.text("internet").unwrap().contains("<BESTELLNR>"));
    let row = crud::get(&db, "bauteiladr", r.offers[0].id).await.unwrap().unwrap();
    assert_eq!(row.text("bestellnr").as_deref(), Some("311-10.0KHRCT-ND"));
    assert_eq!((row.float("epreis"), row.float("vpemenge"), row.int("epmenge"), row.int("bauteil_id")), (Some(1.65), Some(100.0), Some(1), Some(b)));
    assert!(row.text("bemerkung").unwrap().starts_with("DigiKey: https://www.digikey.de/"));
    assert!(matches!(row.get("wdatum"), Some(v) if !matches!(v, Value::Null)), "{row:?}");
    // the cheapest offer per piece works with it: 0.0165 per piece
    let (best, packs) = crate::domain::parts::best_offer(&db, v, 250.0).await.unwrap().unwrap();
    assert_eq!((best.int("id"), packs), (Some(r.offers[0].id), 3.0));

    // same supplier, number and break again: updated, not doubled; the address is found by name
    let mut req = offer_req(v, "311-10.0KHRCT-ND");
    req.pack = Some(100);
    req.break_qty = Some(100);
    let r2 = apply::create_offer(&db, &a, &c, &req).await.unwrap();
    assert!(!r2.supplier_created && !r2.offers[0].created && r2.offers[0].id == r.offers[0].id);
    // all breaks in single pieces: rows from 1, 10, 100, 1000, all new (other pack than the row in packs of 100)
    let mut req = offer_req(v, "311-10.0KHRCT-ND");
    req.pack = Some(1);
    req.all_breaks = true;
    let r3 = apply::create_offer(&db, &a, &c, &req).await.unwrap();
    assert_eq!(r3.offers.iter().map(|o| o.values.epmenge).collect::<Vec<_>>(), [1, 10, 100, 1000]);
    assert_eq!(db.query("SELECT ID FROM bauteiladr", &[]).await.unwrap().len(), 5);
    // a break DigiKey does not have
    let mut req = offer_req(v, "311-10.0KHRCT-ND");
    req.break_qty = Some(7);
    req.pack = Some(1);
    assert!(apply::create_offer(&db, &a, &c, &req).await.is_err());

    // refresh: prices changed at DigiKey (here: an older price stored), one call per order number
    db.execute_raw(&format!("UPDATE bauteiladr SET EPreis = 2.0, EPreisM = 20.0, MengeEP = 10, WDatum = NULL WHERE ID = {}", r.offers[0].id)).await.unwrap();
    let before = m.lock().unwrap().calls.len();
    let rep = apply::refresh(&db, &a, &c, Scope::Part(b), u32::MAX).await.unwrap();
    assert_eq!((rep.checked, rep.updated, rep.unchanged, rep.calls, rep.skipped), (5, 1, 4, 1, 0), "{rep:?}");
    // a refresh of one part is not the "last refresh" of the settings page
    let st = digikey::status(&ElagerIni::load(d.path().join("ElageR.ini")).unwrap()).await;
    assert!(st.last_refresh.is_none());
    assert_eq!(m.lock().unwrap().calls.len(), before + 1, "asked fresh, once");
    let row = crud::get(&db, "bauteiladr", r.offers[0].id).await.unwrap().unwrap();
    assert_eq!(row.float("epreis"), Some(1.65));
    // EleLa's price per MengeEP follows, else the next edit would bring 2.0 back
    assert_eq!(row.float("epreism"), Some(16.5));
    assert!(!matches!(row.get("wdatum"), None | Some(Value::Null)));
    assert_eq!(rep.items[0].stock, Some(234_567));
    // a refresh of all offers: the status keeps it
    apply::refresh(&db, &a, &c, Scope::All, u32::MAX).await.unwrap();
    let st = digikey::status(&ElagerIni::load(d.path().join("ElageR.ini")).unwrap()).await;
    assert_eq!(st.last_refresh.unwrap().checked, 5);
    // no calls left: nothing asked, all skipped
    let rep = apply::refresh(&db, &a, &c, Scope::All, 0).await.unwrap();
    assert_eq!((rep.checked, rep.skipped, rep.calls), (0, 5, 0));
    // an order number DigiKey no longer knows
    db.execute_raw(&format!("UPDATE bauteiladr SET BestellNr = 'ALT-ND' WHERE ID = {}", r.offers[0].id)).await.unwrap();
    let rep = apply::refresh(&db, &a, &c, Scope::Variant(v), u32::MAX).await.unwrap();
    assert_eq!(rep.failed.len(), 1);
    assert!(rep.failed[0].error.contains("kennt „ALT-ND“ nicht"), "{rep:?}");
}

#[tokio::test]
async fn data_of_a_new_part_is_taken_over() {
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let (_, _m) = mock().await;
    let c = client(&ini_file(d.path(), ""));
    let a = Actor::new("tester");
    let mut tx = db.begin("test").await.unwrap();
    let typ = crud::insert(&mut tx, "tree_typ", &crate::data! {"bezeichnung" => "Timer"}).await.unwrap();
    let b = crud::insert(&mut tx, "bauteil", &crate::data! {"bezeichnung" => "NE555", "tree_typ_id" => typ}).await.unwrap();
    let pkg = crud::insert(&mut tx, "gehause", &crate::data! {"bezeichnung" => "DIP-8", "normbez" => "8-PDIP"}).await.unwrap();
    let ti = crud::insert(&mut tx, "adr", &crate::data! {"bezeichnung" => "Texas Instruments", "hersteller" => 1}).await.unwrap();
    tx.commit().await.unwrap();

    let req = AdoptRequest { part_id: b, order_no: "296-1411-5-ND".into(), create_variant: true, variant_id: None, datasheet: true, photo: true, create_manufacturer: false };
    let r = apply::adopt(&db, &a, &c, &req).await.unwrap();
    assert!(r.warnings.is_empty(), "{r:?}");
    let vid = r.variant_id.unwrap();
    let v = crud::get(&db, "bauteilvariante", vid).await.unwrap().unwrap();
    assert_eq!((v.text("artikelnr").as_deref(), v.int("adr_id"), v.int("gehause_id"), v.int("smd")), (Some("NE555P"), Some(ti), Some(pkg), Some(0)));
    // the datasheet as file (URL only as source), the picture as picture of the variant
    let ds = crate::domain::datasheets::get(&db, r.datasheet_id.unwrap()).await.unwrap();
    assert_eq!(ds.get("art").and_then(Value::to_text).as_deref(), Some("datei"), "{ds:?}");
    assert!(ds.get("url").and_then(Value::to_text).unwrap().ends_with("/ds/ne555.pdf"));
    let photos = crate::domain::photos::list(&db, "variant", vid).await.unwrap();
    assert!(photos.iter().any(|p| p.int("id") == r.photo_id), "{photos:?}");

    // again: the variant exists, the same datasheet is refused – reported, nothing doubled
    let r2 = apply::adopt(&db, &a, &c, &req).await.unwrap();
    assert_eq!(r2.variant_id, Some(vid));
    assert!(!r2.variant_created && r2.warnings.iter().any(|w| w.contains("gibt es schon")) && r2.warnings.iter().any(|w| w.starts_with("Datenblatt nicht übernommen")), "{r2:?}");

    // unknown manufacturer and package: reported; with create_manufacturer the address is made
    let (b2, _) = part(&db, "10k").await;
    let req = AdoptRequest { part_id: b2, order_no: "RC0603FR-0710KL".into(), create_variant: true, variant_id: None, datasheet: false, photo: false, create_manufacturer: false };
    let r = apply::adopt(&db, &a, &c, &req).await.unwrap();
    assert!(r.manufacturer_id.is_none() && r.warnings.iter().any(|w| w.contains("Hersteller „YAGEO“")) && r.warnings.iter().any(|w| w.contains("Gehäuse „0603“")), "{r:?}");
    let (b3, _) = part(&db, "10k b").await;
    let req = AdoptRequest { part_id: b3, create_manufacturer: true, ..req };
    let r = apply::adopt(&db, &a, &c, &req).await.unwrap();
    assert!(r.manufacturer_created);
    let adr = crud::get(&db, "adr", r.manufacturer_id.unwrap()).await.unwrap().unwrap();
    assert_eq!((adr.text("bezeichnung").as_deref(), adr.int("hersteller")), (Some("YAGEO"), Some(1)));

    // a variant of another part is refused
    let req = AdoptRequest { part_id: b, order_no: "NE555P".into(), create_variant: false, variant_id: r.variant_id, datasheet: true, photo: false, create_manufacturer: false };
    assert!(apply::adopt(&db, &a, &c, &req).await.is_err());
}

/// Downloads from the shop's answer never reach internal addresses.
#[tokio::test]
async fn downloads_refuse_internal_addresses() {
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let (_, m) = mock().await;
    // the file server under its plain 127.0.0.1 address: internal
    let files = m.lock().unwrap().files.replace("files.test", "127.0.0.1");
    m.lock().unwrap().files = files;
    let c = client(&ini_file(d.path(), ""));
    let (b, _) = part(&db, "NE555 intern").await;
    let req = AdoptRequest { part_id: b, order_no: "NE555P".into(), create_variant: false, variant_id: None, datasheet: true, photo: true, create_manufacturer: false };
    let r = apply::adopt(&db, &crate::domain::Actor::new("t"), &c, &req).await.unwrap();
    assert!(r.datasheet_id.is_none() && r.photo_id.is_none());
    assert_eq!(r.warnings.iter().filter(|w| w.contains("internen Netz")).count(), 2, "{r:?}");
}

// ---------------------------------------------------------------------------
// Rights and the MCP tool
// ---------------------------------------------------------------------------

#[test]
fn routes_need_their_rights() {
    use crate::api::route_right;
    use crate::auth::Right::*;
    use axum::http::Method;
    assert_eq!(route_right(&Method::GET, "/shops"), None);
    assert_eq!(route_right(&Method::GET, "/shops/digikey/search"), None);
    assert_eq!(route_right(&Method::GET, "/shops/digikey/product"), None);
    assert_eq!(route_right(&Method::GET, "/shops/digikey/status"), Some(Einstellungen));
    assert_eq!(route_right(&Method::POST, "/shops/digikey/test"), Some(Einstellungen));
    assert_eq!(route_right(&Method::POST, "/shops/digikey/offer"), Some(Bestellungen));
    assert_eq!(route_right(&Method::POST, "/shops/digikey/refresh"), Some(Bestellungen));
    assert_eq!(route_right(&Method::POST, "/shops/digikey/adopt"), Some(Teile));
    // the same right as add_supplier_offer's REST twin
    assert_eq!(route_right(&Method::POST, "/suppliers"), Some(Bestellungen));
    // anything else under /shops needs the settings right, never nothing
    assert_eq!(route_right(&Method::POST, "/shops/digikey/other"), Some(Einstellungen));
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
    let (_, _m) = mock().await;
    let st = app_state(db.clone(), ini_file(d.path(), ""));
    let (_, v) = part(&db, "rechte").await;
    let u = crate::auth::SessionUser { id: 1, name: "einkauf".into(), rolle: Some("einkauf".into()), rechte: vec![crate::auth::Right::Bestellungen], client: None };
    let body = json!({"variant_id": v, "order_no": "311-10.0KHRCT-ND", "create_supplier": true});
    let r = super::http::offer_for_test(st.clone(), crate::api::Access::Session(u.clone()), body.clone()).await;
    assert_eq!(r.unwrap_err().into_response().status(), StatusCode::FORBIDDEN);
    assert!(db.query("SELECT ID FROM adr", &[]).await.unwrap().is_empty());
    let mut u2 = u;
    u2.rechte.push(crate::auth::Right::Teile);
    let r = super::http::offer_for_test(st, crate::api::Access::Session(u2), body).await.map_err(|e| e.message()).unwrap();
    assert!(r.supplier_created);
}

#[tokio::test]
async fn mcp_supplier_lookup_reads_only() {
    let d = tempfile::tempdir().unwrap();
    let db = crate::db::test_db(d.path()).await;
    let st = app_state(db.clone(), d.path().join("missing.ini"));
    let (err, v) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({"query": "ne555"})).await;
    assert!(err && v.as_str().unwrap().contains("nicht eingerichtet"), "{v}");
    let (_, _m) = mock().await;
    let st = app_state(db.clone(), ini_file(d.path(), ""));
    // read-only session (--ai-readonly): allowed
    let (err, v) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({"query": "rc0603", "limit": 1})).await;
    assert!(!err, "{v}");
    assert_eq!(v["products"].as_array().unwrap().len(), 1);
    assert_eq!(v["products"][0]["suggestion"]["pack"], 100);
    let (err, v) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({"part_no": "NE555P"})).await;
    assert!(!err && v["product"]["variations"][0]["order_no"] == "296-1411-5-ND", "{v}");
    let (err, _) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({"shop": "mouser", "query": "x"})).await;
    assert!(err);
    let (err, _) = crate::mcp::call_for_test(&st, "supplier_lookup", json!({})).await;
    assert!(err);
    assert!(db.query("SELECT ID FROM bauteiladr", &[]).await.unwrap().is_empty());
}
