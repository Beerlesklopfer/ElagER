// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Web search through a SearXNG instance (`[KI] Suche` of ElagER's settings,
//! empty by default): `GET <base>/search?q=…&format=json`, used by the AI chat,
//! the datasheet search and the MCP tool `web_search`. No address is built in.

use std::time::Duration;

use anyhow::{anyhow, Result};
use serde::Serialize;
use serde_json::Value as J;

use crate::settings::ElagerIni;

/// Time limit of one search.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// Most hits returned.
pub const MAX_HITS: usize = 20;

/// One hit of a search.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Hit {
    pub url: String,
    pub title: String,
    /// the snippet SearXNG shows
    pub content: String,
    /// the address names a PDF file (path ends in .pdf)
    pub pdf: bool,
}

/// The configured SearXNG address; without one a clear message.
pub fn base(ini: &ElagerIni) -> Result<String> {
    ini.get("KI", "Suche").ok_or_else(|| {
        crate::domain::conflict("Keine Suchmaschine eingerichtet (Einstellungen → KI: Websuche/Suchmaschine, SearXNG-Adresse)")
    })
}

/// An address whose path ends in `.pdf` (query and fragment ignored).
pub fn is_pdf_url(u: &str) -> bool {
    let path = u.split(['?', '#']).next().unwrap_or("");
    path.to_ascii_lowercase().ends_with(".pdf")
}

/// Searches `q` at the SearXNG instance `base`: at most `limit` hits (at most
/// [`MAX_HITS`]) with an http(s) address, each address once; with `pdf_first`
/// the hits pointing at a PDF come first (otherwise in SearXNG's order).
pub async fn search(base: &str, q: &str, limit: usize, pdf_first: bool) -> Result<Vec<Hit>> {
    let q = q.trim();
    if q.is_empty() {
        return Err(crate::domain::invalid("Suchbegriff fehlt"));
    }
    let url = format!("{}/search?format=json&q={}", base.trim_end_matches('/'), percent_encoding::utf8_percent_encode(q, percent_encoding::NON_ALPHANUMERIC));
    let r = crate::httpc::get_json(&url, &[], crate::httpc::Opts::timeout(TIMEOUT))
        .await
        .map_err(|e| anyhow!("Websuche fehlgeschlagen: {e:#}"))?;
    let text = |h: &J, k: &str| h.get(k).and_then(J::as_str).unwrap_or("").trim().to_string();
    let mut hits: Vec<Hit> = Vec::new();
    for h in r.get("results").and_then(J::as_array).map(Vec::as_slice).unwrap_or_default() {
        let u = text(h, "url");
        if !crate::domain::datasheets::is_url(&u) || hits.iter().any(|x| x.url == u) {
            continue;
        }
        hits.push(Hit { pdf: is_pdf_url(&u), title: text(h, "title"), content: text(h, "content"), url: u });
    }
    if pdf_first {
        // stable: SearXNG's order stays within both groups
        hits.sort_by_key(|h| !h.pdf);
    }
    hits.truncate(limit.clamp(1, MAX_HITS));
    Ok(hits)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fake SearXNG on 127.0.0.1:0 answering every request with `body`
    /// (JSON); returns its base address. The query of each request is passed
    /// to `seen`.
    pub(crate) async fn fake_searx(body: J, seen: std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> String {
        use axum::{extract::RawQuery, routing::get, Router};
        let app = Router::new().route(
            "/search",
            get(move |RawQuery(q): RawQuery| {
                let body = body.clone();
                let seen = seen.clone();
                async move {
                    seen.lock().unwrap().push(q.unwrap_or_default());
                    axum::Json(body)
                }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[test]
    fn pdf_urls() {
        assert!(is_pdf_url("https://x.example/ds/NE555.PDF"));
        assert!(is_pdf_url("https://x.example/ne555.pdf?download=1#page=2"));
        assert!(!is_pdf_url("https://x.example/ne555.pdf.html"));
        assert!(!is_pdf_url("https://x.example/product/ne555"));
    }

    #[tokio::test]
    async fn searches_and_sorts_pdf_first() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let body = serde_json::json!({"results": [
            {"url": "https://shop.example/ne555", "title": "NE555 kaufen", "content": "Timer"},
            {"url": "https://ti.example/lit/ds/ne555.pdf", "title": "NE555 datasheet", "content": "Precision timers"},
            {"url": "https://shop.example/ne555", "title": "doppelt", "content": ""},
            {"url": "javascript:alert(1)", "title": "böse", "content": ""},
            {"url": "https://st.example/ne555.pdf", "title": "ST NE555", "content": ""}
        ]});
        let base = fake_searx(body, seen.clone()).await;
        let hits = search(&base, "NE555 datasheet pdf", 10, true).await.unwrap();
        let urls: Vec<&str> = hits.iter().map(|h| h.url.as_str()).collect();
        assert_eq!(urls, ["https://ti.example/lit/ds/ne555.pdf", "https://st.example/ne555.pdf", "https://shop.example/ne555"]);
        assert!(hits[0].pdf && !hits[2].pdf);
        assert_eq!(hits[0].content, "Precision timers");
        let q = seen.lock().unwrap()[0].clone();
        assert!(q.contains("format=json") && q.contains("q=NE555%20datasheet%20pdf"), "{q}");
        // the limit applies after sorting; SearXNG's order without pdf_first
        let one = search(&base, "x", 1, true).await.unwrap();
        assert_eq!(one[0].url, "https://ti.example/lit/ds/ne555.pdf");
        assert_eq!(search(&base, "x", 5, false).await.unwrap()[0].url, "https://shop.example/ne555");
        assert!(search(&base, "  ", 5, true).await.is_err());
        // without a configured address: a clear message
        let e = base_of_empty().unwrap_err().to_string();
        assert!(e.contains("Keine Suchmaschine eingerichtet"), "{e}");
    }

    fn base_of_empty() -> Result<String> {
        base(&ElagerIni::default())
    }
}
