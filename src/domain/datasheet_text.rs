// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Text of a stored datasheet, for AI clients (`read_datasheet`) and the GUI
//! (`GET /api/datasheets/{id}/text`).
//!
//! * PDF: text layer per page with `pdf-extract` (pure Rust, on `lopdf`), in
//!   a blocking thread with a time limit; a panic inside the PDF reader only
//!   loses its page. Scanned PDFs (no text layer) are reported as such, there
//!   is no OCR.
//! * Text (`.txt`, `.md`, `.csv`, …) and HTML (tags removed): split into
//!   sections of about [`TEXT_SECTION`] characters so they page like a PDF.
//! * Pictures, Office files, archives and references (links) have no text here:
//!   a clear error says so.
//!
//! Cache: extracted text is kept on disk in the per-user cache folder
//! (`<cache>/elager/datasheet-text/v1/<sha256>.json`), not in a table: it is
//! derived data that can be rebuilt any time, it would only grow the EleLa
//! database (and its backups), a read-only database profits as well, and no
//! extension version is needed. The key is the SHA-256 of the file content
//! computed on every read (not the stored column), so a changed file never
//! hits an old entry, and the same file stored at two parts is read once.
//! Old entries are pruned by age when the folder grows past [`CACHE_FILES`].

use super::{datasheets, invalid, DomainError};
use crate::db::{Db, RowExt};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as J};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Characters returned by one call unless `max_chars` says otherwise.
pub const DEFAULT_CHARS: usize = 60_000;
/// Bounds of `max_chars`.
pub const MIN_CHARS: usize = 1_000;
pub const MAX_CHARS: usize = 200_000;
/// Time for extracting one PDF; pages done by then are kept.
const EXTRACT_TIME: Duration = Duration::from_secs(60);
/// Grace after [`EXTRACT_TIME`] before a page stuck in the PDF reader is given up.
const EXTRACT_GRACE: Duration = Duration::from_secs(10);
/// Pages read from one PDF at most.
const MAX_PAGES: usize = 3_000;
/// Characters kept from one document at most (all pages).
const MAX_TEXT: usize = 8_000_000;
/// Section size of text files.
const TEXT_SECTION: usize = 10_000;
/// Cache entries kept; above, the oldest are removed down to 80 %.
const CACHE_FILES: usize = 1_000;
/// Version of the cache format and the extraction: a new one ignores old entries.
const CACHE_VERSION: &str = "v1";

/// PDF extractions running at the same time. A permit stays with its thread
/// until the thread really ends, so PDFs stuck in the reader cannot pile up.
static EXTRACTIONS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// Files (SHA-256) whose extraction hung in this process: not tried again.
static HUNG: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// What a caller asks for.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Request {
    /// page list like `1-5`, `12`, `3-`, `1-3,7`
    pub pages: Option<String>,
    /// search words; a quoted "phrase" counts as one
    pub query: Option<String>,
    pub max_chars: Option<usize>,
}

/// Extracted text of one file (also the cache entry).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Extracted {
    /// `pdf`, `text` or `html`
    pub kind: String,
    /// text per page (PDF) or section (text, HTML)
    pub pages: Vec<String>,
    /// pages the PDF has (may be more than `pages` when cut off)
    pub total_pages: usize,
    /// pages the PDF reader failed on (1-based; their text is empty)
    #[serde(default)]
    pub failed_pages: Vec<usize>,
    /// extraction stopped early (time, size or page limit); reason in German
    #[serde(default)]
    pub incomplete: Option<String>,
    /// the file could not be read at all (German message); `pages` is empty
    #[serde(default)]
    pub error: Option<String>,
}

impl Extracted {
    fn failed(kind: &str, msg: impl Into<String>) -> Extracted {
        Extracted { kind: kind.into(), pages: vec![], total_pages: 0, failed_pages: vec![], incomplete: None, error: Some(msg.into()) }
    }
}

/// The cache folder in use: per-user cache, none in unit tests.
pub fn default_cache() -> Option<PathBuf> {
    if cfg!(test) {
        None
    } else {
        Some(crate::kicadprog::cache_dir().join("datasheet-text"))
    }
}

/// Text of datasheet `id` as `read_datasheet` returns it.
pub async fn read(db: &Db, id: i64, req: &Request, cache: Option<&Path>) -> Result<J> {
    let meta = datasheets::get(db, id).await?;
    if meta.text("dateiname").is_none() {
        let url = meta.text("url").unwrap_or_default();
        let more = if datasheets::is_url(&url) {
            " Mit add_datasheet (url, download: true) als Datei speichern, dann ist der Text lesbar."
        } else {
            ""
        };
        return Err(invalid(format!("Datenblatt #{id} ist ein Verweis, keine gespeicherte Datei: {url}.{more}")));
    }
    let f = datasheets::get_file(db, id).await?;
    let (ex, cached) = extract_cached(f.bytes, &f.mime, &f.name, cache).await?;
    let mut out = json!({
        "id": id,
        "bezeichnung": meta.text("bezeichnung"),
        "dateiname": f.name,
        "mime": f.mime,
        "kind": ex.kind,
        "cached": cached,
    });
    if let Some(e) = &ex.error {
        return Err(invalid(format!("Datenblatt #{id} ({}): {e}", f.name)));
    }
    select(&ex, id, req, out.as_object_mut().expect("object"))?;
    Ok(out)
}

/// [`extract`] through the cache; whether it came from there.
pub async fn extract_cached(bytes: Vec<u8>, mime: &str, name: &str, cache: Option<&Path>) -> Result<(Extracted, bool)> {
    let sha = datasheets::sha256_hex(&bytes);
    let file = cache.map(|d| d.join(CACHE_VERSION).join(format!("{sha}.json")));
    if let Some(f) = &file {
        if let Some(ex) = cache_load(f).await {
            return Ok((ex, true));
        }
    }
    if HUNG.lock().unwrap().as_ref().is_some_and(|s| s.contains(&sha)) {
        return Err(invalid("Das Auslesen dieses PDFs ist schon einmal hängen geblieben – es wird bis zum Neustart von ElageR nicht wieder versucht"));
    }
    let ex = match extract(bytes, mime, name).await {
        Ok(ex) => ex,
        Err(Stop::Busy) => return Err(busy("Der PDF-Leser ist gerade ausgelastet – bitte gleich noch einmal versuchen")),
        Err(Stop::Hang) => {
            HUNG.lock().unwrap().get_or_insert_with(HashSet::new).insert(sha);
            return Err(invalid(format!(
                "Das Auslesen des PDFs hing nach {} s noch in einer Seite und wurde aufgegeben (PDF zu aufwendig oder fehlerhaft)",
                (EXTRACT_TIME + EXTRACT_GRACE).as_secs()
            )));
        }
    };
    if let (Some(f), Some(dir)) = (&file, cache) {
        cache_store(f, &dir.join(CACHE_VERSION), &ex).await;
    }
    Ok((ex, false))
}

/// Why no result came back (neither is cached).
#[derive(Debug)]
pub enum Stop {
    /// all PDF readers in use
    Busy,
    /// the PDF reader did not come back in time
    Hang,
}

/// Text of a file by its MIME type and name. Unreadable content is an
/// [`Extracted`] with `error` (so it can be cached).
pub async fn extract(bytes: Vec<u8>, mime: &str, name: &str) -> std::result::Result<Extracted, Stop> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if mime == "application/pdf" || bytes.starts_with(b"%PDF-") {
        return extract_pdf(bytes).await;
    }
    if mime.starts_with("image/") {
        return Ok(Extracted::failed(
            "image",
            format!("ein Bild ({mime}) – ElageR liest keinen Text aus Bildern (keine Texterkennung). Das Bild selbst: Download der Datei"),
        ));
    }
    let html = matches!(ext.as_str(), "html" | "htm" | "xhtml");
    let textual = mime.starts_with("text/") || html || matches!(ext.as_str(), "txt" | "md" | "csv" | "tsv" | "log" | "json" | "xml");
    if !textual || bytes.contains(&0) {
        return Ok(Extracted::failed("other", format!("das Format {mime} wird nicht als Text gelesen (nur PDF, Text, CSV und HTML)")));
    }
    let text = decode(&bytes);
    let (kind, text) = if html { ("html", html_to_text(&text)) } else { ("text", text) };
    let pages = sections(&normalize(&text), TEXT_SECTION);
    Ok(Extracted { kind: kind.into(), total_pages: pages.len(), pages, failed_pages: vec![], incomplete: None, error: None })
}

/// UTF-8 (BOM removed), else Windows-1252.
fn decode(b: &[u8]) -> String {
    let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b);
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(b).0.into_owned(),
    }
}

async fn extract_pdf(bytes: Vec<u8>) -> std::result::Result<Extracted, Stop> {
    let permit = match tokio::time::timeout(EXTRACT_TIME, EXTRACTIONS.acquire()).await {
        Ok(Ok(p)) => p,
        _ => return Err(Stop::Busy),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let deadline = Instant::now() + EXTRACT_TIME;
    let task = tokio::task::spawn_blocking(move || {
        // the permit ends with the thread, not with the waiting caller
        let _permit = permit;
        pdf_pages(&bytes, deadline, &flag)
    });
    match tokio::time::timeout(EXTRACT_TIME + EXTRACT_GRACE, task).await {
        Ok(Ok(ex)) => Ok(ex),
        Ok(Err(_)) => Ok(Extracted::failed("pdf", "der PDF-Leser ist an dieser Datei gescheitert")),
        Err(_) => {
            stop.store(true, Ordering::Relaxed);
            Err(Stop::Hang)
        }
    }
}

/// Reads the pages of a PDF (blocking). Stops between pages at `deadline`,
/// when `stop` is set, or at the page and size limits.
fn pdf_pages(bytes: &[u8], deadline: Instant, stop: &AtomicBool) -> Extracted {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let loaded = catch_unwind(AssertUnwindSafe(|| -> std::result::Result<pdf_extract::Document, String> {
        let mut doc = pdf_extract::Document::load_mem(bytes).map_err(|e| format!("kein lesbares PDF ({e})"))?;
        if doc.is_encrypted() && doc.decrypt("").is_err() {
            return Err("das PDF ist mit Passwort verschlüsselt".into());
        }
        Ok(doc)
    }));
    let doc = match loaded {
        Ok(Ok(d)) => d,
        Ok(Err(e)) => return Extracted::failed("pdf", e),
        Err(_) => return Extracted::failed("pdf", "kein lesbares PDF (Fehler im PDF-Leser)"),
    };
    let numbers: Vec<u32> = doc.get_pages().keys().copied().collect();
    let total = numbers.len();
    let mut ex = Extracted { kind: "pdf".into(), pages: Vec::new(), total_pages: total, failed_pages: vec![], incomplete: None, error: None };
    let mut chars = 0usize;
    for (i, n) in numbers.into_iter().enumerate() {
        if i >= MAX_PAGES {
            ex.incomplete = Some(format!("nur die ersten {MAX_PAGES} Seiten gelesen"));
            break;
        }
        if stop.load(Ordering::Relaxed) || Instant::now() >= deadline {
            ex.incomplete = Some(format!("Zeitlimit ({} s) erreicht, {i} von {total} Seiten gelesen", EXTRACT_TIME.as_secs()));
            break;
        }
        let page = catch_unwind(AssertUnwindSafe(|| {
            let mut s = String::new();
            let mut out = pdf_extract::PlainTextOutput::new(&mut s);
            pdf_extract::output_doc_page(&doc, &mut out, n).map(|_| s)
        }));
        let text = match page {
            Ok(Ok(s)) => normalize(&s),
            _ => {
                ex.failed_pages.push(i + 1);
                String::new()
            }
        };
        chars += text.chars().count();
        ex.pages.push(text);
        if chars > MAX_TEXT {
            ex.incomplete = Some(format!("Textmenge zu groß, nach Seite {} abgebrochen", i + 1));
            break;
        }
    }
    if total == 0 {
        ex.error = Some("das PDF hat keine Seiten".into());
    }
    ex
}

/// Lines without trailing blanks and control characters, at most one empty
/// line in a row, trimmed.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let l: String = line.chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| !c.is_control()).collect();
        let l = l.trim_end();
        if l.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
            out.push('\n');
        } else {
            blank = 0;
            out.push_str(l);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

/// Splits text into sections of about `size` characters at line ends (at form
/// feeds first); at least one section.
fn sections(s: &str, size: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut n = 0;
    for line in s.split_inclusive('\n') {
        let len = line.chars().count();
        if n > 0 && n + len > size {
            out.push(std::mem::take(&mut cur).trim_end().to_string());
            n = 0;
        }
        // a single overlong line is cut
        let mut rest = line;
        while rest.chars().count() > size {
            let cut = rest.char_indices().nth(size).map(|(i, _)| i).unwrap_or(rest.len());
            out.push(rest[..cut].to_string());
            rest = &rest[cut..];
        }
        cur.push_str(rest);
        n += rest.chars().count();
    }
    if !cur.trim().is_empty() || out.is_empty() {
        out.push(cur.trim_end().to_string());
    }
    out
}

/// Visible text of an HTML page: no scripts, styles or comments; block
/// elements end a line; the common entities decoded.
fn html_to_text(h: &str) -> String {
    let lower = h.to_ascii_lowercase();
    let mut out = String::with_capacity(h.len() / 2);
    let mut i = 0;
    while i < h.len() {
        let rest = &lower[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").map(|e| e + 3).unwrap_or(rest.len());
        } else if rest.starts_with("<script") || rest.starts_with("<style") {
            let end = if rest.starts_with("<script") { "</script" } else { "</style" };
            i += match rest.find(end) {
                Some(e) => e + rest[e..].find('>').map(|x| x + 1).unwrap_or(rest.len() - e),
                None => rest.len(),
            };
        } else if rest.starts_with('<') {
            let close = rest.find('>').map(|e| e + 1).unwrap_or(rest.len());
            let tag: String = rest[1..close.saturating_sub(1).max(1)].trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            match tag.as_str() {
                "br" | "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "table" | "ul" | "ol" | "section" | "article" | "header" | "footer" | "pre" | "title" => out.push('\n'),
                "td" | "th" => out.push_str(" | "),
                _ => {}
            }
            i += close;
        } else {
            let next = rest.find('<').unwrap_or(rest.len());
            out.push_str(&entities(&h[i..i + next]));
            i += next;
        }
    }
    out
}

fn entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "deg" => Some('°'),
                "micro" => Some('µ'),
                "plusmn" => Some('±'),
                "Omega" => Some('Ω'),
                _ => {
                    let n = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")).map(|x| u32::from_str_radix(x, 16)).or_else(|| name.strip_prefix('#').map(|x| x.parse()));
                    n.and_then(|r| r.ok()).and_then(char::from_u32)
                }
            };
            c.map(|c| (c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Parses a page list (`1-5`, `12`, `3-`, `1-3,7`) for a document of `total`
/// pages into sorted, distinct 1-based numbers.
pub fn parse_pages(spec: &str, total: usize) -> Result<Vec<usize>> {
    let bad = || invalid(format!("pages „{spec}“ nicht verstanden – Beispiele: \"1-5\", \"12\", \"3-\", \"1-3,7\""));
    let mut out = std::collections::BTreeSet::new();
    for part in spec.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
        let num = |s: &str| -> Result<usize> { s.trim().parse::<usize>().ok().filter(|&n| n > 0).ok_or_else(bad) };
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (num(a)?, if b.trim().is_empty() { total.max(1) } else { num(b)? }),
            None => {
                let n = num(part)?;
                (n, n)
            }
        };
        if a > b {
            return Err(bad());
        }
        out.extend(a..=b.min(total));
    }
    if out.is_empty() {
        let unit = if total == 1 { "Seite" } else { "Seiten" };
        return Err(invalid(format!("pages „{spec}“: keine dieser Seiten vorhanden, das Dokument hat {total} {unit}")));
    }
    Ok(out.into_iter().collect())
}

/// `1-3,7` from sorted page numbers.
fn ranges(p: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < p.len() {
        let mut j = i;
        while j + 1 < p.len() && p[j + 1] == p[j] + 1 {
            j += 1;
        }
        out.push(if i == j { p[i].to_string() } else { format!("{}-{}", p[i], p[j]) });
        i = j + 1;
    }
    out.join(",")
}

/// Search words: whitespace separated, a "quoted phrase" as one, lower case.
fn terms(q: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, part) in q.split('"').enumerate() {
        if i % 2 == 1 {
            let p = part.trim().to_lowercase();
            if !p.is_empty() {
                out.push(p);
            }
        } else {
            out.extend(part.split_whitespace().map(str::to_lowercase));
        }
    }
    out.dedup();
    out
}

/// Paragraphs of a page (empty-line separated); long ones in pieces of about
/// 1200 characters at line ends.
fn paragraphs(page: &str) -> Vec<String> {
    let mut out = Vec::new();
    for p in page.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        if p.chars().count() <= 1500 {
            out.push(p.to_string());
        } else {
            out.extend(sections(p, 1200).into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
        }
    }
    out
}

fn nonblank(s: &str) -> usize {
    s.chars().filter(|c| !c.is_whitespace()).count()
}

/// Fills `out` with the requested part of `ex`.
fn select(ex: &Extracted, id: i64, req: &Request, out: &mut serde_json::Map<String, J>) -> Result<()> {
    let budget = req.max_chars.unwrap_or(DEFAULT_CHARS).clamp(MIN_CHARS, MAX_CHARS);
    let readable = ex.pages.len();
    let unit = if ex.kind == "pdf" { "page" } else { "section" };
    out.insert("total_pages".into(), json!(ex.total_pages));
    out.insert("page_unit".into(), json!(unit));
    if readable < ex.total_pages {
        out.insert("readable_pages".into(), json!(readable));
    }
    if !ex.failed_pages.is_empty() {
        out.insert("failed_pages".into(), json!(ranges(&ex.failed_pages)));
    }
    if let Some(why) = &ex.incomplete {
        out.insert("incomplete".into(), json!(why));
    }
    // a scanned PDF: (almost) no text on any page
    let text_chars: usize = ex.pages.iter().map(|p| nonblank(p)).sum();
    if ex.kind == "pdf" && text_chars < 20.max(10 * readable) {
        out.insert("text_layer".into(), json!(false));
        out.insert("pages".into(), json!([]));
        out.insert(
            "hint".into(),
            json!(format!(
                "Das PDF hat {} Seiten, aber keine Textebene (gescannt oder nur Grafik). ElageR liest keinen Text aus Bildern (keine Texterkennung); die Datei selbst: GET /api/datasheets/{id}/file",
                ex.total_pages
            )),
        );
        return Ok(());
    }
    if ex.kind == "pdf" {
        let empty: Vec<usize> = ex.pages.iter().enumerate().filter(|(_, p)| nonblank(p) < 5).map(|(i, _)| i + 1).collect();
        if !empty.is_empty() {
            out.insert("pages_without_text".into(), json!(ranges(&empty)));
        }
    }
    let chosen: Vec<usize> = match req.pages.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(spec) => parse_pages(spec, readable)?,
        None => (1..=readable).collect(),
    };
    let q = req.query.as_deref().map(terms).unwrap_or_default();
    if !q.is_empty() {
        return search(ex, id, &chosen, &q, budget, req.query.as_deref().unwrap_or_default(), out);
    }
    let mut pages = Vec::new();
    let mut used = 0;
    let mut next = None;
    for (k, &n) in chosen.iter().enumerate() {
        let text = &ex.pages[n - 1];
        let len = text.chars().count();
        if used + len <= budget {
            used += len;
            pages.push(json!({"page": n, "text": text}));
        } else if pages.is_empty() {
            // a page alone above the limit: its beginning
            let cut: String = text.chars().take(budget).collect();
            used += budget;
            pages.push(json!({"page": n, "text": cut, "truncated": true, "page_chars": len}));
            next = chosen.get(k + 1).map(|_| k + 1);
            break;
        } else {
            next = Some(k);
            break;
        }
    }
    let shown: Vec<usize> = pages.iter().filter_map(|p| p["page"].as_u64().map(|n| n as usize)).collect();
    out.insert("returned_pages".into(), json!(ranges(&shown)));
    out.insert("chars".into(), json!(used));
    out.insert("pages".into(), J::Array(pages));
    let truncated = out["pages"].as_array().is_some_and(|p| p.iter().any(|x| x["truncated"] == true));
    match next {
        Some(k) => {
            let rest = ranges(&chosen[k..]);
            out.insert("more".into(), json!(true));
            out.insert("next_pages".into(), json!(rest));
            let cut = if truncated { format!(" Seite {} ist gekürzt – mit größerem max_chars (bis {MAX_CHARS}) ganz lesen.", shown[0]) } else { String::new() };
            out.insert(
                "hint".into(),
                json!(format!(
                    "Weiter mit read_datasheet {{\"datasheet_id\": {id}, \"pages\": \"{rest}\"}}; gezielt suchen mit \"query\" (z. B. \"Pinout\", \"Absolute Maximum\").{cut}"
                )),
            );
        }
        None => {
            out.insert("more".into(), json!(false));
            if truncated {
                out.insert("hint".into(), json!(format!("Seite {} ist gekürzt – mit größerem max_chars (bis {MAX_CHARS}) ganz lesen.", shown[0])));
            }
        }
    }
    Ok(())
}

fn search(ex: &Extracted, id: i64, chosen: &[usize], q: &[String], budget: usize, query: &str, out: &mut serde_json::Map<String, J>) -> Result<()> {
    struct Hit {
        page: usize,
        order: usize,
        score: usize,
        text: String,
    }
    let mut hits = Vec::new();
    let mut per_page: Vec<(usize, usize)> = Vec::new();
    for &n in chosen {
        let mut count = 0;
        for (order, p) in paragraphs(&ex.pages[n - 1]).into_iter().enumerate() {
            let l = p.to_lowercase();
            let distinct = q.iter().filter(|t| l.contains(t.as_str())).count();
            if distinct == 0 {
                continue;
            }
            let occurrences: usize = q.iter().map(|t| l.matches(t.as_str()).count()).sum();
            count += occurrences;
            hits.push(Hit { page: n, order, score: distinct * 1000 + occurrences.min(999), text: p });
        }
        if count > 0 {
            per_page.push((n, count));
        }
    }
    let total_hits = hits.len();
    // best first (all words before some), then in reading order
    hits.sort_by(|a, b| b.score.cmp(&a.score).then(a.page.cmp(&b.page)).then(a.order.cmp(&b.order)));
    let mut used = 0;
    let mut matches = Vec::new();
    for h in hits {
        let len = h.text.chars().count();
        if used + len > budget {
            if matches.is_empty() {
                matches.push(json!({"page": h.page, "text": h.text.chars().take(budget).collect::<String>(), "truncated": true}));
                used = budget;
            }
            break;
        }
        used += len;
        matches.push(json!({"page": h.page, "text": h.text}));
    }
    let shown = matches.len();
    out.insert("query".into(), json!(query));
    out.insert("match_count".into(), json!(total_hits));
    out.insert("pages_with_hits".into(), J::Array(per_page.iter().map(|(p, c)| json!({"page": p, "hits": c})).collect()));
    out.insert("chars".into(), json!(used));
    out.insert("matches".into(), J::Array(matches));
    let hint = if total_hits == 0 {
        format!("Keine Treffer für „{query}“ – andere Begriffe versuchen (Englisch, Teilwörter) oder Seiten ohne query lesen: read_datasheet {{\"datasheet_id\": {id}, \"pages\": \"1-5\"}}")
    } else if shown < total_hits {
        format!("{shown} von {total_hits} Absätzen gezeigt (beste zuerst). Ganze Seiten: read_datasheet {{\"datasheet_id\": {id}, \"pages\": \"<Seiten aus pages_with_hits>\"}}")
    } else {
        format!("Ganze Seiten lesen: read_datasheet {{\"datasheet_id\": {id}, \"pages\": \"{}\"}}", ranges(&per_page.iter().map(|(p, _)| *p).collect::<Vec<_>>()))
    };
    out.insert("hint".into(), json!(hint));
    Ok(())
}

async fn cache_load(f: &Path) -> Option<Extracted> {
    let b = tokio::fs::read(f).await.ok()?;
    serde_json::from_slice(&b).ok()
}

/// Writes a cache entry (temporary file, then renamed); failures only logged.
async fn cache_store(f: &Path, dir: &Path, ex: &Extracted) {
    let res: std::io::Result<()> = async {
        tokio::fs::create_dir_all(dir).await?;
        let tmp = f.with_extension(format!("tmp{}", std::process::id()));
        tokio::fs::write(&tmp, serde_json::to_vec(ex)?).await?;
        tokio::fs::rename(&tmp, f).await
    }
    .await;
    if let Err(e) = res {
        tracing::warn!("Datenblatt-Text nicht im Zwischenspeicher abgelegt ({}): {e}", f.display());
        return;
    }
    let dir = dir.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || prune(&dir, CACHE_FILES)).await;
}

/// Removes the oldest entries when there are more than `max`.
fn prune(dir: &Path, max: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    if files.len() <= max {
        return;
    }
    files.sort();
    let remove = files.len() - max * 8 / 10;
    for (_, p) in files.into_iter().take(remove) {
        let _ = std::fs::remove_file(p);
    }
}

/// A busy reader: HTTP 429, try again shortly.
fn busy(msg: impl Into<String>) -> anyhow::Error {
    DomainError::Busy(msg.into()).into()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A PDF with one page per text (Helvetica, lines split at `\n`).
    pub(crate) fn make_pdf(pages: &[&str]) -> Vec<u8> {
        use pdf_extract::{content::Content, content::Operation, Dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let mut font = Dictionary::new();
        font.set("Type", Object::Name(b"Font".to_vec()));
        font.set("Subtype", Object::Name(b"Type1".to_vec()));
        font.set("BaseFont", Object::Name(b"Helvetica".to_vec()));
        let font_id = doc.add_object(font);
        let mut fonts = Dictionary::new();
        fonts.set("F1", Object::Reference(font_id));
        let mut resources = Dictionary::new();
        resources.set("Font", Object::Dictionary(fonts));
        let resources_id = doc.add_object(resources);
        let mut kids = Vec::new();
        for text in pages {
            let mut ops = vec![Operation::new("BT", vec![]), Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), 12.into()]), Operation::new("TL", vec![14.into()]), Operation::new("Td", vec![50.into(), 780.into()])];
            for line in text.lines() {
                ops.push(Operation::new("Tj", vec![Object::string_literal(line)]));
                ops.push(Operation::new("T*", vec![]));
            }
            ops.push(Operation::new("ET", vec![]));
            let content = Content { operations: ops };
            let cid = doc.add_object(Stream::new(Dictionary::new(), content.encode().unwrap()));
            let mut page = Dictionary::new();
            page.set("Type", Object::Name(b"Page".to_vec()));
            page.set("Parent", Object::Reference(pages_id));
            page.set("Contents", Object::Reference(cid));
            kids.push(Object::Reference(doc.add_object(page)));
        }
        let mut pd = Dictionary::new();
        pd.set("Type", Object::Name(b"Pages".to_vec()));
        pd.set("Count", Object::Integer(kids.len() as i64));
        pd.set("Kids", Object::Array(kids));
        pd.set("Resources", Object::Reference(resources_id));
        pd.set("MediaBox", Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]));
        doc.objects.insert(pages_id, Object::Dictionary(pd));
        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", Object::Reference(pages_id));
        let cat = doc.add_object(catalog);
        doc.trailer.set("Root", Object::Reference(cat));
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    pub(crate) fn datasheet_pdf() -> Vec<u8> {
        make_pdf(&[
            "TPS560200 Synchronous Buck Converter\nInput voltage 4.5 V to 17 V",
            "Absolute Maximum Ratings\nVIN to GND -0.3 V to 20 V",
            "Pin Configuration\nPin 1 GND\nPin 2 SW\nPin 3 VIN",
            "Layout Guidelines\nKeep the input capacitor close to VIN",
        ])
    }

    fn req(pages: Option<&str>, query: Option<&str>, max: Option<usize>) -> Request {
        Request { pages: pages.map(Into::into), query: query.map(Into::into), max_chars: max }
    }

    fn run(ex: &Extracted, r: &Request) -> Result<J> {
        let mut m = serde_json::Map::new();
        select(ex, 7, r, &mut m)?;
        Ok(J::Object(m))
    }

    #[tokio::test]
    async fn pdf_pages_query_and_limits() {
        let ex = extract(datasheet_pdf(), "application/pdf", "tps.pdf").await.unwrap();
        assert_eq!((ex.kind.as_str(), ex.total_pages, ex.pages.len(), ex.error.as_deref()), ("pdf", 4, 4, None));
        assert!(ex.pages[0].contains("TPS560200") && ex.pages[0].contains("4.5 V"), "{:?}", ex.pages[0]);
        assert!(ex.pages[2].contains("Pin 2 SW"), "{:?}", ex.pages[2]);

        // default: all pages fit
        let v = run(&ex, &req(None, None, None)).unwrap();
        assert_eq!(v["total_pages"], 4);
        assert_eq!(v["returned_pages"], "1-4");
        assert_eq!(v["more"], false);
        assert_eq!(v["pages"][1]["page"], 2);

        // a page list
        let v = run(&ex, &req(Some("2,4"), None, None)).unwrap();
        assert_eq!(v["returned_pages"], "2,4");
        assert!(v["pages"][0]["text"].as_str().unwrap().contains("Absolute Maximum"));
        let e = run(&ex, &req(Some("9"), None, None)).unwrap_err().to_string();
        assert!(e.contains("4 Seiten"), "{e}");
        assert!(run(&ex, &req(Some("x"), None, None)).is_err());
        assert!(run(&ex, &req(Some("3-1"), None, None)).is_err());

        // the limit: stops before the page that does not fit, names the rest
        let len1 = ex.pages[0].chars().count();
        let len2 = ex.pages[1].chars().count();
        let small = Extracted { pages: ex.pages.iter().map(|p| format!("{p}\n{}", "x".repeat(600))).collect(), ..ex.clone() };
        let v = run(&small, &req(None, None, Some(1_000))).unwrap();
        assert_eq!(v["returned_pages"], "1");
        assert_eq!(v["more"], true);
        assert_eq!(v["next_pages"], "2-4");
        assert!(v["hint"].as_str().unwrap().contains("\"pages\": \"2-4\""), "{}", v["hint"]);
        assert!(len1 + len2 < 1_000);
        // a single page above the limit is cut and says so
        let big = Extracted { pages: vec!["a".repeat(5_000), "b".into()], total_pages: 2, ..ex.clone() };
        let v = run(&big, &req(None, None, Some(10))).unwrap();
        assert_eq!(v["pages"][0]["truncated"], true);
        assert_eq!(v["pages"][0]["text"].as_str().unwrap().len(), MIN_CHARS, "max_chars is raised to the minimum");
        assert_eq!(v["next_pages"], "2");

        // search: pages and paragraphs with page numbers, best first
        let v = run(&ex, &req(None, Some("vin \"absolute maximum\""), None)).unwrap();
        assert_eq!(v["matches"][0]["page"], 2, "{v}");
        let pages: Vec<u64> = v["pages_with_hits"].as_array().unwrap().iter().map(|p| p["page"].as_u64().unwrap()).collect();
        assert_eq!(pages, vec![2, 3, 4]);
        assert!(v["hint"].as_str().unwrap().contains("2-4"));
        // search limited to pages
        let v = run(&ex, &req(Some("3"), Some("VIN"), None)).unwrap();
        assert_eq!(v["match_count"], 1);
        let v = run(&ex, &req(None, Some("Thermal"), None)).unwrap();
        assert_eq!(v["match_count"], 0);
        assert!(v["hint"].as_str().unwrap().contains("Keine Treffer"));
    }

    #[tokio::test]
    async fn scanned_broken_and_other_files() {
        // pages without text
        let ex = extract(make_pdf(&["", "", ""]), "application/pdf", "scan.pdf").await.unwrap();
        assert_eq!(ex.total_pages, 3);
        let v = run(&ex, &req(None, None, None)).unwrap();
        assert_eq!(v["text_layer"], false);
        assert!(v["hint"].as_str().unwrap().contains("keine Textebene"));

        // broken PDFs: a clean error, no panic
        for b in [&b"%PDF-1.4\n garbage"[..], crate::domain::datasheets::tests::PDF, b"%PDF-1.7\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF"] {
            let ex = extract(b.to_vec(), "application/pdf", "kaputt.pdf").await.unwrap();
            assert!(ex.error.is_some() || ex.pages.iter().all(|p| p.is_empty()), "{ex:?}");
        }
        let ex = extract(b"%PDF-1.4\n garbage".to_vec(), "application/pdf", "kaputt.pdf").await.unwrap();
        assert!(ex.error.as_deref().unwrap().contains("kein lesbares PDF"), "{ex:?}");

        // text, CSV (Latin-1), HTML
        let ex = extract("Zeile 1\n\n\n\nZeile 2\t \n".into(), "text/plain", "a.txt").await.unwrap();
        assert_eq!((ex.kind.as_str(), ex.pages.clone()), ("text", vec!["Zeile 1\n\nZeile 2".to_string()]));
        let ex = extract(b"Wert;Einheit\n10;\xb5F\n".to_vec(), "application/octet-stream", "c.csv").await.unwrap();
        assert!(ex.pages[0].contains("10;µF"), "{ex:?}");
        let html = "<html><head><style>p{}</style><script>alert('x')</script><title>LM358</title></head><body><!-- c --><p>Dual Op&amp;Amp</p><table><tr><td>VCC</td><td>&plusmn;16&nbsp;V</td></tr></table></body></html>";
        let ex = extract(html.into(), "application/octet-stream", "lm358.html").await.unwrap();
        let t = &ex.pages[0];
        assert_eq!(ex.kind, "html");
        assert!(t.contains("LM358") && t.contains("Dual Op&Amp") && t.contains("VCC") && t.contains("±16 V"), "{t}");
        assert!(!t.contains("alert") && !t.contains("p{}") && !t.contains("<"), "{t}");
        // long text in sections
        let long = (0..3000).map(|i| format!("Zeile {i}")).collect::<Vec<_>>().join("\n");
        let ex = extract(long.into_bytes(), "text/plain", "l.txt").await.unwrap();
        assert!(ex.pages.len() > 2 && ex.pages.iter().all(|p| p.chars().count() <= TEXT_SECTION));
        assert_eq!(run(&ex, &req(None, None, None)).unwrap()["page_unit"], "section");

        // pictures and other formats: no text
        let ex = extract(b"\x89PNG\r\n\x1a\nxxxx".to_vec(), "image/png", "pinout.png").await.unwrap();
        assert!(ex.error.as_deref().unwrap().contains("keine Texterkennung"));
        let ex = extract(b"PK\x03\x04xx".to_vec(), "application/zip", "a.zip").await.unwrap();
        assert!(ex.error.as_deref().unwrap().contains("nicht als Text"));
    }

    #[test]
    fn page_lists_and_helpers() {
        assert_eq!(parse_pages("1-3, 7", 10).unwrap(), vec![1, 2, 3, 7]);
        assert_eq!(parse_pages("8-", 10).unwrap(), vec![8, 9, 10]);
        assert_eq!(parse_pages("9-20", 10).unwrap(), vec![9, 10]);
        assert!(parse_pages("0", 10).is_err());
        assert!(parse_pages("11", 10).is_err());
        assert_eq!(ranges(&[1, 2, 3, 5, 7, 8]), "1-3,5,7-8");
        assert_eq!(terms("VIN \"Absolute Maximum\"  gnd"), vec!["vin", "absolute maximum", "gnd"]);
        assert_eq!(entities("a &lt;b&gt; &#181; &#xB0; &bogus; & x"), "a <b> µ ° &bogus; & x");
        assert_eq!(sections("abc\ndef\n", 4), vec!["abc".to_string(), "def".to_string()]);
        assert_eq!(sections("abcdefghij", 4), vec!["abcd".to_string(), "efgh".to_string(), "ij".to_string()]);
    }

    #[tokio::test]
    async fn cache_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let a = datasheet_pdf();
        let (ex, hit) = extract_cached(a.clone(), "application/pdf", "a.pdf", Some(dir.path())).await.unwrap();
        assert!(!hit);
        let (ex2, hit) = extract_cached(a.clone(), "application/pdf", "a.pdf", Some(dir.path())).await.unwrap();
        assert!(hit);
        assert_eq!(ex, ex2);
        // the entry is the one read: a changed entry shows (proves the cache is used)
        let f = dir.path().join(CACHE_VERSION).join(format!("{}.json", datasheets::sha256_hex(&a)));
        let mut fake = ex.clone();
        fake.pages[0] = "aus dem Zwischenspeicher".into();
        std::fs::write(&f, serde_json::to_vec(&fake).unwrap()).unwrap();
        let (ex3, _) = extract_cached(a.clone(), "application/pdf", "a.pdf", Some(dir.path())).await.unwrap();
        assert_eq!(ex3.pages[0], "aus dem Zwischenspeicher");
        // other content = other key, never the old text
        let b = make_pdf(&["Neue Revision B"]);
        let (ex4, hit) = extract_cached(b, "application/pdf", "a.pdf", Some(dir.path())).await.unwrap();
        assert!(!hit && ex4.pages[0].contains("Neue Revision B"));
        // a broken cache entry is ignored and rewritten
        std::fs::write(&f, b"{kaputt").unwrap();
        let (ex5, hit) = extract_cached(a, "application/pdf", "a.pdf", Some(dir.path())).await.unwrap();
        assert!(!hit && ex5.pages[0].contains("TPS560200"));
        // pruning keeps the newest
        for i in 0..12 {
            std::fs::write(dir.path().join(CACHE_VERSION).join(format!("{i:02}.json")), b"{}").unwrap();
        }
        prune(&dir.path().join(CACHE_VERSION), 10);
        assert!(std::fs::read_dir(dir.path().join(CACHE_VERSION)).unwrap().count() <= 8);
    }

    #[tokio::test]
    async fn read_from_database() {
        use crate::domain::{datasheets::Owner, Actor};
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let actor = Actor::new("tester");
        let (b, v1, _) = crate::domain::datasheets::tests::part_with_variants(&db, "TPS560200").await;
        let id = datasheets::add_file(&db, &actor, Owner::Part(b), "tps560200.pdf", datasheet_pdf(), None).await.unwrap();
        let v = read(&db, id, &req(Some("3"), None, None), None).await.unwrap();
        assert_eq!((v["id"].as_i64(), v["dateiname"].as_str(), v["kind"].as_str()), (Some(id), Some("tps560200.pdf"), Some("pdf")));
        assert!(v["pages"][0]["text"].as_str().unwrap().contains("Pin 3 VIN"));
        let link = datasheets::add_link(&db, &actor, Owner::Variant(v1), "https://example.com/tps.pdf", None, None).await.unwrap();
        let e = read(&db, link, &Request::default(), None).await.unwrap_err().to_string();
        assert!(e.contains("Verweis") && e.contains("add_datasheet"), "{e}");
        let png = datasheets::add_file(&db, &actor, Owner::Part(b), "pinout.png", b"\x89PNG\r\n\x1a\nxxxx".to_vec(), None).await.unwrap();
        let e = read(&db, png, &Request::default(), None).await.unwrap_err().to_string();
        assert!(e.contains("Bild") && e.contains("pinout.png"), "{e}");
        assert!(read(&db, 999_999, &Request::default(), None).await.is_err());
    }
}
