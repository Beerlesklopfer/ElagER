// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reading scanned incoming invoices with the vision model of the AI chat
//! (`crate::aichat`, sections `[KI <Name>]` of the ElageR.ini, OpenAI-compatible
//! `/chat/completions`). A scan (PDF without text, photo) has no e-invoice data,
//! so `domain::incoming::prefill` would leave every field empty.
//!
//! * A server with `Typ=Anthropic` (Claude API) is asked through
//!   `aichat::claude::ask_once` (pages as base64 pictures, adaptive thinking).
//! * Settings (`[KI]` of the ElageR.ini, like the other AI settings): `Belege`
//!   (1 = read scans automatically; default off), `BelegeServer` (the server,
//!   empty = `[KI] Standard`), `BelegeModell` (empty = the server's model with
//!   the role `bild`, else its chat model), `BelegeSeiten` (pages read per
//!   document, default [`DEFAULT_PAGES`], at most [`MAX_PAGES`]), `BelegeKontext`
//!   (context window of the model in tokens, default [`DEFAULT_CONTEXT`]). The API key stays in the server's
//!   section; nothing goes anywhere but to that server (no cloud fallback).
//! * Automatic ([`auto`] / [`auto_fill`]): only for a PDF without usable text
//!   layer or a picture (JPEG/PNG/WebP) – never for a ZUGFeRD/XRechnung file or
//!   a PDF with text. At fetch time (`incomingmail`) and on upload/create with
//!   prefill. The result only PREFILLS the document (status stays neu); nothing
//!   is ever booked or released. Unreachable, slow or nonsense answers leave
//!   the fields as before with a short note: the fetch never fails for it.
//! * By hand ([`reread`], button „Mit KI lesen“, REST, MCP): on a document with
//!   status neu; fills only empty fields and reports the differing ones, unless
//!   `ueberschreiben`.
//! * Pages: PDF pages are rendered by `pdftoppm` (poppler-utils) as JPEG,
//!   the first `BelegeSeiten` pages, 150 dpi, longest side [`MAX_SIDE`] px, with
//!   a time limit; a larger photo is scaled down to [`MAX_SIDE`] px (grey PNG).
//!   Without `pdftoppm` (Windows, macOS without poppler) reading a PDF reports
//!   „pdftoppm fehlt“.
//! * Context budget (local models often have 32k tokens): one request per
//!   document with a short prompt, compact JSON, the answer capped at
//!   [`ANSWER_TOKENS`]; each page is estimated by its size (one token per
//!   28 × 28 px, like Qwen-VL) and pages that do not fit the window are left
//!   out (noted). A window too small for one page, or a server refusing for
//!   its context, ends the reading with a German message – no retry.
//! * The model answers JSON; it is parsed tolerantly and checked: dates
//!   plausible, VAT id and IBAN by their check digits, net + VAT = gross
//!   within 0.02. Every field filled is named in a note („per KI gelesen –
//!   prüfen“) that goes into the document's remark.
//! * Bounded: one document per [`DOC_TIMEOUT`], one reading at a time per
//!   process, never inside a database transaction.

use crate::aichat::{self, Endpoint};
use crate::db::Db;
use crate::domain::einvoice_read::{Read, FMT_IMAGE, FMT_PDF};
use crate::domain::incoming::{self, IncomingDoc};
use crate::domain::{conflict, invalid, Actor};
use crate::settings::ElagerIni;
use anyhow::{anyhow, bail, Result};
use chrono::NaiveDate;
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::{json, Map, Value as J};
use std::path::Path;
use std::str::FromStr;
use std::time::{Duration, Instant};

/// Section and keys of the settings.
pub const SECTION: &str = "KI";
pub const KEY_ON: &str = "Belege";
pub const KEY_SERVER: &str = "BelegeServer";
pub const KEY_MODEL: &str = "BelegeModell";

/// Longest time for one document (pages, request, answer).
pub const DOC_TIMEOUT: Duration = Duration::from_secs(120);
/// Time for all automatic readings of one mail fetch (the fetch's own limit grows by it).
pub const RUN_BUDGET: Duration = Duration::from_secs(240);
/// Less time left than this: not started.
const MIN_LEFT: Duration = Duration::from_secs(15);
/// Pages read per document: default and most (`[KI] BelegeSeiten`).
pub const DEFAULT_PAGES: usize = 2;
pub const MAX_PAGES: usize = 5;
/// Context window assumed (`[KI] BelegeKontext`), and the least accepted.
pub const DEFAULT_CONTEXT: usize = 32768;
const MIN_CONTEXT: usize = 4096;
/// Tokens kept for the answer (`max_tokens`) and estimated for the prompt.
pub const ANSWER_TOKENS: usize = 1200;
const PROMPT_TOKENS: usize = 700;
/// Resolution and longest side of a page or picture sent.
const DPI: u32 = 150;
pub const MAX_SIDE: u32 = 1600;
/// Most pixels of a photo decoded for scaling down.
const MAX_PHOTO_PIXELS: u64 = 40_000_000;
/// Largest picture (as file or rendered page) sent.
const MAX_IMAGE: usize = 8 * 1024 * 1024;
/// Time for rendering one page.
const RENDER_TIMEOUT: Duration = Duration::from_secs(30);
/// Time for looking for a text layer.
const TEXT_TIMEOUT: Duration = Duration::from_secs(30);
/// Letters and digits a PDF needs to count as having text.
const MIN_TEXT: usize = 40;
/// Longest answer taken from the model.
const MAX_ANSWER: usize = 64 * 1024;
/// Positions shown in the note.
const MAX_POSITIONS: usize = 10;

/// One reading at a time: a local model serves one request after the other anyway.
static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// The settings as written.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Settings {
    pub an: bool,
    pub server: Option<String>,
    pub modell: Option<String>,
    pub seiten: usize,
    pub kontext: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { an: false, server: None, modell: None, seiten: DEFAULT_PAGES, kontext: DEFAULT_CONTEXT }
    }
}

pub const KEY_PAGES: &str = "BelegeSeiten";
pub const KEY_CONTEXT: &str = "BelegeKontext";

pub fn settings(ini: &ElagerIni) -> Settings {
    let t = |k: &str| ini.get(SECTION, k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let n = |k: &str| t(k).and_then(|v| v.parse::<usize>().ok());
    Settings {
        an: ini.flag(SECTION, KEY_ON),
        server: t(KEY_SERVER),
        modell: t(KEY_MODEL),
        seiten: n(KEY_PAGES).unwrap_or(DEFAULT_PAGES).clamp(1, MAX_PAGES),
        kontext: n(KEY_CONTEXT).unwrap_or(DEFAULT_CONTEXT).max(MIN_CONTEXT),
    }
}

/// Server and model for reading documents.
#[derive(Debug, Clone)]
pub struct Config {
    pub ep: Endpoint,
    pub model: String,
    /// pages read per document
    pub pages: usize,
    /// context window of the model (tokens)
    pub context: usize,
}

/// The configured server and model (also when the automatic reading is off).
pub fn resolve(ini: &ElagerIni) -> Result<Config> {
    let s = settings(ini);
    let eps = aichat::endpoints(ini);
    let ep = aichat::pick_endpoint(&eps, s.server.as_deref())?.clone();
    let model = s.modell.clone().or_else(|| Some(ep.image_model.clone()).filter(|m| !m.is_empty())).unwrap_or_else(|| ep.model.clone());
    if model.trim().is_empty() {
        bail!("KI-Server „{}“: kein Modell eingestellt (Einstellungen → KI)", ep.name);
    }
    if ep.vision_of(&model) == Some(false) {
        bail!("Das Modell „{model}“ auf „{}“ kann keine Bilder lesen: unter Einstellungen → KI → Belege ein Modell mit Bildern wählen", ep.name);
    }
    Ok(Config { ep, model, pages: s.seiten, context: s.kontext })
}

/// Like [`resolve`], after asking the server once per session which models read images.
pub async fn resolve_checked(ini: &ElagerIni) -> Result<Config> {
    if let Ok(c) = resolve(ini) {
        c.ep.probe_once().await;
    }
    resolve(ini)
}

/// The automatic reading of one run: the configuration (or why there is none)
/// and the time all readings of the run may take.
#[derive(Debug, Clone)]
pub struct Auto {
    pub cfg: std::result::Result<Config, String>,
    pub until: Option<Instant>,
}

impl Auto {
    fn left(&self) -> Duration {
        match self.until {
            Some(u) => u.saturating_duration_since(Instant::now()).min(DOC_TIMEOUT),
            None => DOC_TIMEOUT,
        }
    }
}

/// The automatic reading when it is switched on (`[KI] Belege=1`); `budget`:
/// time for all readings of this run (None: each document its own limit).
pub async fn auto(ini_path: &Path, budget: Option<Duration>) -> Option<Auto> {
    let path = ini_path.to_path_buf();
    let ini = tokio::task::spawn_blocking(move || ElagerIni::load(path)).await.ok()?.ok()?;
    if !settings(&ini).an {
        return None;
    }
    let cfg = resolve_checked(&ini).await.map_err(|e| format!("{e:#}"));
    Some(Auto { cfg, until: budget.map(|b| Instant::now() + b) })
}

/// What a reading gave (shown with the prefill and stored in the remark).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct KiRead {
    pub server: String,
    pub modell: String,
    /// the fields filled (German names)
    pub felder: Vec<String>,
    /// the note for the remark: origin, fields to check, payment note, positions
    pub vermerk: String,
}

/// Whether a file may be worth reading with the model, before any work:
/// a picture or a PDF without e-invoice data.
fn candidate(read: &Read) -> bool {
    matches!(read.format.as_str(), FMT_IMAGE | FMT_PDF)
}

/// A file that has no e-invoice data and no text: worth reading with the model.
/// The text layer of a PDF is looked for within `limit`. `Err`: not read (note):
/// a picture format the model cannot take, or a text layer that could not be
/// checked (busy, timeout, unreadable – a PDF with text must not go to the AI).
pub async fn wanted(read: &Read, name: &str, bytes: &[u8], limit: Duration) -> std::result::Result<bool, String> {
    match read.format.as_str() {
        FMT_IMAGE => match image_mime(bytes) {
            Some(_) => Ok(true),
            None => Err(format!("„{name}“: nur JPEG-, PNG- und WebP-Bilder können per KI gelesen werden")),
        },
        FMT_PDF => Ok(text_chars(name, bytes, limit.min(TEXT_TIMEOUT)).await? < MIN_TEXT),
        _ => Ok(false),
    }
}

/// Letters and digits of a PDF's text layer (stops counting at enough);
/// `Err` when it could not be checked.
async fn text_chars(name: &str, bytes: &[u8], limit: Duration) -> std::result::Result<usize, String> {
    let why = |w: String| format!("Textebene von „{name}“ nicht prüfbar ({w}) – im Beleg „Mit KI lesen“ wählen");
    let ex = tokio::time::timeout(limit, crate::domain::datasheet_text::extract_cached(bytes.to_vec(), "application/pdf", name, None)).await;
    match ex {
        Ok(Ok((ex, _))) => match ex.error {
            Some(e) if ex.pages.is_empty() => Err(why(e)),
            _ => Ok(ex.pages.iter().map(|p| p.chars().filter(|c| c.is_alphanumeric()).count()).sum()),
        },
        Ok(Err(e)) => Err(why(format!("{e:#}"))),
        Err(_) => Err(why(format!("nach {} s abgebrochen", limit.as_secs()))),
    }
}

fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"\x89PNG") {
        Some("image/png")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

fn data_url(mime: &str, bytes: &[u8]) -> String {
    use base64::Engine;
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// One page ready to send: data URL and estimated tokens.
#[derive(Debug, Clone)]
pub struct Page {
    pub url: String,
    pub tokens: usize,
}

/// Estimated tokens of a picture of `w` × `h` px (one per 28 × 28 px, like Qwen-VL; at least 256).
pub fn image_tokens(w: u32, h: u32) -> usize {
    ((w.div_ceil(28) * h.div_ceil(28)) as usize).max(256)
}

/// Size of a WebP from its header (VP8, VP8L, VP8X).
fn webp_dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 30 || &b[..4] != b"RIFF" || &b[8..12] != b"WEBP" {
        return None;
    }
    let le24 = |i: usize| b[i] as u32 | (b[i + 1] as u32) << 8 | (b[i + 2] as u32) << 16;
    match &b[12..16] {
        b"VP8X" => Some((le24(24) + 1, le24(27) + 1)),
        b"VP8 " => Some(((b[26] as u32 | (b[27] as u32) << 8) & 0x3FFF, (b[28] as u32 | (b[29] as u32) << 8) & 0x3FFF)),
        b"VP8L" if b[20] == 0x2F => {
            let (b1, b2, b3, b4) = (b[21] as u32, b[22] as u32, b[23] as u32, b[24] as u32);
            Some((1 + (b1 | (b2 & 0x3F) << 8), 1 + (b2 >> 6 | b3 << 2 | (b4 & 0x0F) << 10)))
        }
        _ => None,
    }
    .filter(|(w, h)| *w > 0 && *h > 0)
}

/// Size of a JPEG, PNG or WebP from its header.
fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if let Some(d) = webp_dimensions(bytes) {
        return Some(d);
    }
    if bytes.starts_with(b"\x89PNG") && bytes.len() >= 24 {
        let be = |i: usize| u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        return Some((be(16), be(20)));
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        use zune_core::bytestream::ZCursor;
        let mut d = zune_jpeg::JpegDecoder::new(ZCursor::new(bytes));
        d.decode_headers().ok()?;
        let i = d.info()?;
        return Some((i.width as u32, i.height as u32));
    }
    None
}

/// A photo scaled down to [`MAX_SIDE`] px on its longer side, as grey PNG (enough to read text).
fn shrink(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    let g: crate::domain::scan::Gray = if bytes.starts_with(&[0xFF, 0xD8]) {
        use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
        let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma).set_max_width(16384).set_max_height(16384);
        let mut d = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), opts);
        d.decode_headers().map_err(|e| anyhow!("JPEG nicht lesbar: {e}"))?;
        let i = d.info().ok_or_else(|| anyhow!("JPEG nicht lesbar"))?;
        let (w, h) = (i.width as u32, i.height as u32);
        if w as u64 * h as u64 > MAX_PHOTO_PIXELS {
            bail!("Foto {w} × {h} ist zu groß (höchstens 40 Megapixel)");
        }
        let px = d.decode().map_err(|e| anyhow!("JPEG nicht lesbar: {e}"))?;
        if px.len() != w as usize * h as usize {
            bail!("JPEG nicht lesbar");
        }
        crate::domain::scan::Gray { w, h, px }
    } else {
        crate::domain::scan::png_gray(bytes)?
    };
    let f = (g.w.max(g.h) as f64 / MAX_SIDE as f64).max(1.0);
    let (nw, nh) = (((g.w as f64 / f).round() as u32).max(1), ((g.h as f64 / f).round() as u32).max(1));
    // box filter: the mean of the source pixels under each target pixel
    let mut px = Vec::with_capacity(nw as usize * nh as usize);
    for y in 0..nh {
        let (y0, y1) = ((y as f64 * f) as u32, (((y + 1) as f64 * f) as u32).clamp(1, g.h));
        for x in 0..nw {
            let (x0, x1) = ((x as f64 * f) as u32, (((x + 1) as f64 * f) as u32).clamp(1, g.w));
            let (mut sum, mut n) = (0u64, 0u64);
            for yy in y0.min(y1 - 1)..y1 {
                let row = yy as usize * g.w as usize;
                for xx in x0.min(x1 - 1)..x1 {
                    sum += g.px[row + xx as usize] as u64;
                    n += 1;
                }
            }
            px.push((sum / n.max(1)) as u8);
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, nw, nh);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()?.write_image_data(&px)?;
    }
    Ok((nw, nh, out))
}

/// The pages of a file ready to send (at most `max` pages of a PDF).
pub async fn pages(name: &str, bytes: &[u8], max: usize) -> Result<Vec<Page>> {
    if let Some(m) = image_mime(bytes) {
        let dims = dimensions(bytes);
        if m == "image/webp" {
            // no WebP decoder: only a small WebP of known size goes as it is
            match dims {
                Some((w, h)) if w.max(h) <= MAX_SIDE && bytes.len() <= MAX_IMAGE => return Ok(vec![Page { url: data_url(m, bytes), tokens: image_tokens(w, h) }]),
                Some((w, h)) => bail!("WebP-Bild „{name}“ ({w} × {h}) ist zu groß und lässt sich nicht verkleinern: als JPEG oder PNG speichern"),
                None => bail!("WebP-Bild „{name}“: Größe nicht lesbar – als JPEG oder PNG speichern"),
            }
        }
        // larger than wanted or of unknown size: decoded and scaled (also checks it is a picture)
        if dims.is_none_or(|(w, h)| w.max(h) > MAX_SIDE) || bytes.len() > MAX_IMAGE {
            let b = bytes.to_vec();
            let (w, h, png) = tokio::task::spawn_blocking(move || shrink(&b)).await.map_err(|e| anyhow!("{e}"))?.map_err(|e| anyhow!("„{name}“: {e:#}"))?;
            return Ok(vec![Page { url: data_url("image/png", &png), tokens: image_tokens(w, h) }]);
        }
        let (w, h) = dims.expect("checked");
        return Ok(vec![Page { url: data_url(m, bytes), tokens: image_tokens(w, h) }]);
    }
    if !bytes.starts_with(b"%PDF") && !bytes.windows(5).take(1024).any(|w| w == b"%PDF-") {
        bail!("„{name}“ ist weder PDF noch Bild (JPEG, PNG, WebP)");
    }
    let mut out = Vec::new();
    for page in 1..=max.clamp(1, MAX_PAGES) {
        match render(bytes, page).await? {
            Some(jpeg) => {
                // pdftoppm keeps to MAX_SIDE; an unreadable header counts as the largest page
                let tokens = dimensions(&jpeg).map(|(w, h)| image_tokens(w, h)).unwrap_or_else(|| image_tokens(MAX_SIDE, MAX_SIDE));
                out.push(Page { url: data_url("image/jpeg", &jpeg), tokens });
            }
            None => break,
        }
    }
    if out.is_empty() {
        bail!("„{name}“: pdftoppm hat keine Seite geliefert");
    }
    Ok(out)
}

/// The pages that fit the context window (prompt and answer kept free); `Err` when not even the first fits.
pub fn fit_pages(pages: Vec<Page>, context: usize) -> Result<(Vec<Page>, usize)> {
    let budget = context.saturating_sub(PROMPT_TOKENS + ANSWER_TOKENS) * 9 / 10;
    let total = pages.len();
    let first = pages.first().map(|p| p.tokens).unwrap_or(0);
    let mut used = 0;
    let mut out = Vec::new();
    for p in pages {
        if used + p.tokens > budget {
            break;
        }
        used += p.tokens;
        out.push(p);
    }
    if out.is_empty() {
        bail!("Die erste Seite (etwa {first} Tokens Bild) passt nicht ins Kontextfenster von {context} Tokens: unter Einstellungen → KI → Belege den Kontext des Modells prüfen");
    }
    Ok((out, total))
}

/// Page `page` (1-based) as JPEG by `pdftoppm`; None: the PDF has no such page.
async fn render(pdf: &[u8], page: usize) -> Result<Option<Vec<u8>>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let p = page.to_string();
    let mut cmd = tokio::process::Command::new("pdftoppm");
    cmd.args(["-jpeg", "-jpegopt", "quality=85", "-r", &DPI.to_string(), "-scale-to", &MAX_SIDE.to_string(), "-f", &p, "-l", &p, "-singlefile", "-"]);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!("pdftoppm fehlt: zum Lesen gescannter PDFs das Paket poppler-utils installieren (Bilder gehen ohne)")
        }
        Err(e) => bail!("pdftoppm ließ sich nicht starten: {e}"),
    };
    let mut stdin = child.stdin.take().expect("piped");
    let input = pdf.to_vec();
    let feeder = tokio::spawn(async move {
        let _ = stdin.write_all(&input).await;
        let _ = stdin.shutdown().await;
    });
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let run = tokio::time::timeout(RENDER_TIMEOUT, async {
        // stdout and stderr at the same time: a full stderr pipe must not stall the child
        let read_out = async {
            let (mut out, mut too_big) = (Vec::new(), false);
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = stdout.read(&mut buf).await?;
                if n == 0 {
                    return Ok::<_, std::io::Error>((!too_big).then_some(out));
                }
                // too large: drained to the end (the child must not block), nothing kept
                if !too_big {
                    out.extend_from_slice(&buf[..n]);
                    if out.len() > MAX_IMAGE {
                        too_big = true;
                        out = Vec::new();
                    }
                }
            }
        };
        let read_err = async {
            // kept: the first 4 KiB; the rest is read and dropped
            let mut err = Vec::new();
            let mut buf = vec![0u8; 8 * 1024];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                if err.len() < 4096 {
                    err.extend_from_slice(&buf[..n.min(4096 - err.len())]);
                }
            }
            err
        };
        let (out, err) = tokio::join!(read_out, read_err);
        let Some(out) = out? else { return Ok::<_, std::io::Error>((Vec::new(), None)) };
        let st = child.wait().await?;
        Ok((out, Some((st, String::from_utf8_lossy(&err).trim().to_string()))))
    })
    .await;
    feeder.abort();
    match run {
        Err(_) => bail!("pdftoppm: Seite {page} nach {} s nicht fertig (abgebrochen)", RENDER_TIMEOUT.as_secs()),
        Ok(Err(e)) => bail!("pdftoppm: {e}"),
        Ok(Ok((_, None))) => bail!("pdftoppm: Seite {page} ist größer als {} MB", MAX_IMAGE >> 20),
        Ok(Ok((out, Some((st, err))))) => {
            if st.success() && out.starts_with(&[0xFF, 0xD8]) {
                Ok(Some(out))
            } else if page > 1 && (err.contains("Wrong page range") || err.contains("page range")) {
                Ok(None)
            } else {
                let why = if err.is_empty() { format!("Exit-Code {}", st.code().unwrap_or(-1)) } else { err.chars().take(300).collect() };
                bail!("pdftoppm konnte Seite {page} nicht lesen: {why}")
            }
        }
    }
}

const PROMPT: &str = "Lies den gescannten Beleg (Rechnung oder Gutschrift eines Lieferanten). \
Antworte NUR mit kompaktem JSON, ohne Erklärung, ohne Markdown. Fehlt etwas oder ist es unleserlich: null, nichts erfinden.\n\
{\"belegtyp\": \"rechnung\" | \"gutschrift\",\n\
 \"lieferant_name\": Firma des Ausstellers (nicht der Empfänger),\n\
 \"lieferant_strasse\", \"lieferant_plz\", \"lieferant_ort\", \"lieferant_land\" (ISO-Code, z. B. DE),\n\
 \"lieferant_ustidnr\": USt-IdNr. des Ausstellers, \"lieferant_iban\": IBAN des Ausstellers,\n\
 \"rechnungsnummer\", \"belegdatum\": \"JJJJ-MM-TT\", \"faellig\": \"JJJJ-MM-TT\", \"waehrung\": \"EUR\",\n\
 \"netto_19\", \"ust_19\", \"netto_7\", \"ust_7\", \"netto_0\", \"brutto\": Beträge als Zahl mit Punkt (12.34),\n\
 \"bestellnummer\": unsere Bestellnummer (Ihre Bestellung), \"lieferant_auftrag\": Auftragsnummer des Lieferanten,\n\
 \"zahlungshinweis\": z. B. \"per PayPal bezahlt\" oder \"Lastschrift\",\n\
 \"positionen\": höchstens 10 × {\"text\", \"menge\", \"einzelpreis\", \"gesamt\"}}";

/// Reads the pages with the model (as many as fit its context): the parsed and checked fields.
pub async fn read_pages(cfg: &Config, pages: Vec<Page>) -> Result<Parsed> {
    let (pages, total) = fit_pages(pages, cfg.context)?;
    if cfg.ep.typ == aichat::ApiKind::Anthropic {
        // the Claude API (Typ=Anthropic): one question with the pages as pictures
        let urls: Vec<String> = pages.iter().map(|p| p.url.clone()).collect();
        let a = aichat::claude::ask_once(&cfg.ep, &cfg.model, PROMPT, &urls, DOC_TIMEOUT, "beleg").await.map_err(|e| anyhow!(aichat::masked(format!("KI „{}“: {e:#}", cfg.ep.name), cfg.ep.key.as_deref())))?;
        if a.cut && json_of(&a.text).is_err() {
            bail!("Die Antwort der KI wurde nach {} Tokens abgeschnitten (zu viele Positionen oder zu hohe Effort-Stufe)", aichat::claude::MAX_TOKENS);
        }
        let mut p = parse(&a.text)?;
        if pages.len() < total {
            p.hinweise.push(format!("Nur {} von {total} Seiten per KI gelesen (Kontextfenster {} Tokens)", pages.len(), cfg.context));
        }
        return Ok(p);
    }
    let headers: Vec<(&str, String)> = cfg.ep.key.iter().map(|k| ("authorization", format!("Bearer {k}"))).collect();
    let mut content = vec![json!({"type": "text", "text": PROMPT})];
    content.extend(pages.iter().map(|p| json!({"type": "image_url", "image_url": {"url": p.url}})));
    let mut body = json!({"model": cfg.model, "temperature": 0, "max_tokens": ANSWER_TOKENS, "messages": [{"role": "user", "content": content}]});
    let opts = crate::httpc::Opts { timeout: DOC_TIMEOUT, ca: cfg.ep.ca.as_deref() };
    let url = format!("{}/chat/completions", cfg.ep.url);
    let mut r = crate::httpc::post_json(&url, &headers, &body, opts).await;
    if matches!(&r, Err(e) if aichat::is_temperature_refusal(e)) {
        body.as_object_mut().expect("object").remove("temperature");
        r = crate::httpc::post_json(&url, &headers, &body, opts).await;
    }
    let r = match r {
        Ok(r) => r,
        Err(e) if aichat::is_image_refusal(&e) => {
            aichat::remember_vision(&cfg.ep.url, &cfg.model, false);
            bail!("Das Modell „{}“ nimmt keine Bilder an: unter Einstellungen → KI → Belege ein Modell mit Bildern wählen", cfg.model)
        }
        Err(e) if aichat::is_context_refusal(&e) => bail!(
            "Der Beleg passt nicht ins Kontextfenster von „{}“ ({} Seite(n), angenommen {} Tokens): unter Einstellungen → KI → Belege weniger Seiten oder den richtigen Kontext einstellen",
            cfg.model,
            pages.len(),
            cfg.context
        ),
        Err(e) => bail!(aichat::masked(format!("KI „{}“: {e:#}", cfg.ep.name), cfg.ep.key.as_deref())),
    };
    let msg = r.pointer("/choices/0/message/content").and_then(J::as_str).unwrap_or("");
    if r.pointer("/choices/0/finish_reason").and_then(J::as_str) == Some("length") && json_of(msg).is_err() {
        bail!("Die Antwort der KI wurde nach {ANSWER_TOKENS} Tokens abgeschnitten (Kontext zu klein oder zu viele Positionen)");
    }
    let mut p = parse(msg)?;
    if pages.len() < total {
        p.hinweise.push(format!("Nur {} von {total} Seiten per KI gelesen (Kontextfenster {} Tokens)", pages.len(), cfg.context));
    }
    Ok(p)
}

/// One position as the model read it (only for the note).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Position {
    pub text: String,
    pub menge: Option<Decimal>,
    pub einzelpreis: Option<Decimal>,
    pub gesamt: Option<Decimal>,
}

/// The checked answer: fields like an e-invoice gives them, plus what only goes into the note.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parsed {
    pub read: Read,
    pub zahlungshinweis: Option<String>,
    pub positionen: Vec<Position>,
    /// what to check (German)
    pub hinweise: Vec<String>,
}

/// The JSON object in a model answer: thinking, code fences and text around it removed.
fn json_of(text: &str) -> Result<Map<String, J>> {
    let mut t = text;
    if let Some(i) = t.rfind("</think>") {
        t = &t[i + 8..];
    }
    let (Some(a), Some(b)) = (t.find('{'), t.rfind('}')) else { bail!("Die Antwort der KI enthält kein JSON") };
    if b < a {
        bail!("Die Antwort der KI enthält kein JSON");
    }
    match serde_json::from_str::<J>(&t[a..=b]) {
        Ok(J::Object(m)) => Ok(m),
        _ => bail!("Die Antwort der KI ist kein gültiges JSON"),
    }
}

fn text_of(m: &Map<String, J>, keys: &[&str], max: usize) -> Option<String> {
    keys.iter().find_map(|k| match m.get(*k) {
        Some(J::String(s)) => Some(s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty() && !matches!(s.to_lowercase().as_str(), "null" | "none" | "n/a" | "-" | "unbekannt")),
        Some(J::Number(n)) => Some(n.to_string()),
        _ => None,
    })
    .map(|s| s.chars().take(max).collect())
}

/// A money amount: number, or text like `1.234,56 €`, `1,234.56`, `12,5`.
pub fn money(v: &J) -> Option<Decimal> {
    let d = match v {
        J::Number(n) => Decimal::from_str(&n.to_string()).or_else(|_| Decimal::from_scientific(&n.to_string())).ok()?,
        J::String(s) => {
            let s: String = s.chars().filter(|c| c.is_ascii_digit() || matches!(c, ',' | '.' | '-')).collect();
            if !s.chars().any(|c| c.is_ascii_digit()) {
                return None;
            }
            let (comma, dot) = (s.rfind(','), s.rfind('.'));
            let norm = match (comma, dot) {
                (Some(c), Some(d)) if c > d => s.replace('.', "").replace(',', "."),
                (Some(_), Some(_)) => s.replace(',', ""),
                // several commas group thousands (1,234,567); one comma is the decimal comma
                (Some(_), None) if s.matches(',').count() > 1 => s.replace(',', ""),
                (Some(_), None) => s.replace(',', "."),
                // several dots group thousands (1.234.567), so does one dot before exactly three
                // digits (German 1.234: amounts have two decimals); else the decimal point
                (None, Some(_)) if s.matches('.').count() > 1 => s.replace('.', ""),
                (None, Some(d)) if s.len() - d - 1 == 3 && !s[..d].trim_start_matches('-').is_empty() && !s[..d].trim_start_matches('-').starts_with('0') => s.replace('.', ""),
                _ => s,
            };
            Decimal::from_str(&norm).ok()?
        }
        _ => return None,
    };
    Some(d.round_dp(2))
}

/// A date: `JJJJ-MM-TT`, `TT.MM.JJJJ` or `TT.MM.JJ`.
pub fn date(v: &J) -> Option<NaiveDate> {
    let s = v.as_str()?.trim();
    let s = s.get(..10.min(s.len())).filter(|x| x.len() == 10 && x.as_bytes()[4] == b'-').unwrap_or(s);
    ["%Y-%m-%d", "%d.%m.%Y", "%d.%m.%y", "%d/%m/%Y"].iter().find_map(|f| NaiveDate::parse_from_str(s, f).ok())
}

/// Parses and checks a model answer.
pub fn parse(text: &str) -> Result<Parsed> {
    if text.len() > MAX_ANSWER {
        bail!("Die Antwort der KI ist zu lang");
    }
    parse_at(text, crate::domain::today())
}

fn parse_at(text: &str, today: NaiveDate) -> Result<Parsed> {
    let m = json_of(text)?;
    let mut p = Parsed::default();
    let mut h: Vec<String> = Vec::new();
    let r = &mut p.read;
    r.format = String::new();
    r.lieferant_name = text_of(&m, &["lieferant_name", "lieferant", "aussteller"], 150);
    r.lieferant_strasse = text_of(&m, &["lieferant_strasse", "strasse"], 100);
    r.lieferant_plz = text_of(&m, &["lieferant_plz", "plz"], 12);
    r.lieferant_ort = text_of(&m, &["lieferant_ort", "ort"], 60);
    r.lieferant_land = text_of(&m, &["lieferant_land", "land"], 40);
    r.nummer = text_of(&m, &["rechnungsnummer", "fremd_belegnr", "belegnummer", "nummer"], 60);
    r.bestellung = text_of(&m, &["bestellnummer", "bestellung"], 60);
    r.lieferant_auftrag = text_of(&m, &["lieferant_auftrag", "auftragsnummer"], 60);
    p.zahlungshinweis = text_of(&m, &["zahlungshinweis", "zahlung"], 200);
    if let Some(u) = text_of(&m, &["lieferant_ustidnr", "ustidnr", "ust_id"], 40) {
        match crate::domain::validate::vat_id_foreign_ok(&u) {
            Ok(c) => {
                if let Some(w) = c.warnung {
                    h.push(w);
                }
                r.lieferant_ustid = Some(c.wert);
            }
            Err(e) => h.push(format!("{e:#} – per KI gelesen, nicht übernommen")),
        }
    }
    if let Some(i) = text_of(&m, &["lieferant_iban", "iban"], 50) {
        match crate::domain::validate::iban(&i) {
            Ok(v) => r.lieferant_iban = Some(v),
            Err(e) => h.push(format!("{e:#} – per KI gelesen, nicht übernommen")),
        }
    }
    if let Some(w) = text_of(&m, &["waehrung", "currency"], 10) {
        let w = if w.contains('€') { "EUR".to_string() } else { w.to_uppercase() };
        if w.len() == 3 && w.chars().all(|c| c.is_ascii_uppercase()) {
            if w != "EUR" {
                h.push(format!("Währung {w}: ElagER bucht nur in Euro, Betrag in EUR eintragen"));
            }
            r.waehrung = Some(w);
        }
    }
    // dates: the document's date not in the future (a month's slack) nor older than five years
    let d = m.get("belegdatum").or_else(|| m.get("datum")).and_then(date);
    match d {
        Some(d) if d > today + chrono::Duration::days(31) || d < today - chrono::Duration::days(5 * 366) => {
            h.push(format!("Belegdatum {} (per KI gelesen) ist unplausibel: nicht übernommen", d.format("%d.%m.%Y")))
        }
        _ => r.datum = d,
    }
    // due date: not before the document's date and within a year of it; without
    // one within five years back and a year ahead
    let f = m.get("faellig").and_then(date);
    let bad = match (f, r.datum) {
        (Some(f), Some(d)) => f < d || f > d + chrono::Duration::days(366),
        (Some(f), None) => f < today - chrono::Duration::days(5 * 366) || f > today + chrono::Duration::days(366),
        (None, _) => false,
    };
    match f {
        Some(f) if bad => h.push(format!("Fälligkeit {} (per KI gelesen) ist unplausibel: nicht übernommen", f.format("%d.%m.%Y"))),
        _ => r.faellig = f,
    }
    let typ = text_of(&m, &["belegtyp", "typ"], 20).map(|t| t.to_lowercase());
    r.typ = match typ.as_deref() {
        Some(t) if t.contains("gutschrift") || t.contains("credit") || t == "381" => Some("381".into()),
        Some(t) if t.contains("rechnung") || t.contains("invoice") || t == "380" => Some("380".into()),
        _ => None,
    };
    let amt = |k: &str| m.get(k).and_then(money);
    let (mut b, mut n19, mut u19, mut n7, mut u7, mut n0) = (amt("brutto"), amt("netto_19"), amt("ust_19"), amt("netto_7"), amt("ust_7"), amt("netto_0"));
    // a credit note may be printed with minus signs: amounts positive, type 381
    if b.is_some_and(|x| x < Decimal::ZERO) || [n19, u19, n7, u7, n0].iter().flatten().any(|x| *x < Decimal::ZERO) {
        for x in [&mut b, &mut n19, &mut u19, &mut n7, &mut u7, &mut n0] {
            *x = x.map(|v| v.abs());
        }
        if r.typ.is_none() {
            r.typ = Some("381".into());
        }
        h.push("Negative Beträge gelesen: als Gutschrift (381) übernommen – prüfen".into());
    }
    let parts = [n19, u19, n7, u7, n0];
    let sum: Decimal = parts.iter().flatten().copied().sum();
    if b.is_none() && parts.iter().any(Option::is_some) {
        b = Some(sum);
    }
    if let Some(bv) = b {
        if parts.iter().any(Option::is_some) {
            let diff = (sum - bv).abs();
            if diff > Decimal::new(2, 2) {
                h.push(format!("Beträge passen nicht zusammen (Netto + USt = {sum}, Brutto {bv}): per KI gelesen – prüfen"));
            } else if !diff.is_zero() {
                h.push(format!("Netto + USt ({sum}) weicht um {diff} vom Brutto ({bv}) ab: Rundung prüfen"));
            }
        } else {
            // only the gross: no split by rate guessed
            h.push("Nur der Bruttobetrag gelesen: Netto und USt je Steuersatz eintragen".into());
        }
    }
    for (rate, n, u) in [(19, n19, u19), (7, n7, u7)] {
        if let (Some(n), Some(u)) = (n, u) {
            let want = (n * Decimal::new(rate, 2)).round_dp(2);
            if (want - u).abs() > Decimal::new(5, 2).max(want * Decimal::new(1, 2)) {
                h.push(format!("USt {rate} % ({u}) passt nicht zum Netto ({n}): prüfen"));
            }
        }
    }
    (r.brutto, r.netto_19, r.ust_19, r.netto_7, r.ust_7, r.netto_0) = (b, n19, u19, n7, u7, n0);
    if let Some(J::Array(a)) = m.get("positionen") {
        for x in a.iter().filter_map(J::as_object).take(50) {
            let Some(text) = text_of(x, &["text", "bezeichnung", "artikel"], 120) else { continue };
            p.positionen.push(Position { text, menge: x.get("menge").and_then(money), einzelpreis: x.get("einzelpreis").and_then(money), gesamt: x.get("gesamt").and_then(money) });
        }
    }
    p.hinweise = h;
    Ok(p)
}

/// German names of the fields a reading may fill.
const LABELS: &[(&str, &str)] = &[
    ("lieferant_name", "Lieferant"),
    ("lieferant_anschrift", "Anschrift"),
    ("lieferant_ustidnr", "USt-IdNr."),
    ("lieferant_iban", "IBAN"),
    ("fremd_belegnr", "Rechnungsnummer"),
    ("belegdatum", "Belegdatum"),
    ("faellig", "Fällig"),
    ("brutto", "Brutto"),
    ("netto_19", "Netto 19 %"),
    ("ust_19", "USt 19 %"),
    ("netto_7", "Netto 7 %"),
    ("ust_7", "USt 7 %"),
    ("netto_0", "Netto 0 %"),
    ("lieferant_auftrag", "Auftragsnummer"),
    ("belegtyp", "Belegtyp"),
    ("bestellung_id", "Bestellung"),
];

pub fn label(k: &str) -> &str {
    LABELS.iter().find(|(f, _)| *f == k).map(|(_, l)| *l).unwrap_or(k)
}

/// Fills the empty fields of `read` (a file without e-invoice data) from a
/// reading; returns the German names of the fields filled. Amounts and
/// address count as one group each (never mixed with what was there).
pub fn fill(read: &mut Read, ki: &Read) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    macro_rules! take {
        ($f:ident, $label:expr) => {
            if read.$f.is_none() && ki.$f.is_some() {
                read.$f = ki.$f.clone();
                out.push($label.to_string());
            }
        };
    }
    take!(lieferant_name, "Lieferant");
    if [&read.lieferant_strasse, &read.lieferant_plz, &read.lieferant_ort, &read.lieferant_land].iter().all(|x| x.is_none())
        && [&ki.lieferant_strasse, &ki.lieferant_plz, &ki.lieferant_ort, &ki.lieferant_land].iter().any(|x| x.is_some())
    {
        read.lieferant_strasse = ki.lieferant_strasse.clone();
        read.lieferant_plz = ki.lieferant_plz.clone();
        read.lieferant_ort = ki.lieferant_ort.clone();
        read.lieferant_land = ki.lieferant_land.clone();
        out.push("Anschrift".into());
    }
    take!(lieferant_ustid, "USt-IdNr.");
    take!(lieferant_iban, "IBAN");
    take!(nummer, "Rechnungsnummer");
    take!(datum, "Belegdatum");
    take!(faellig, "Fällig");
    take!(waehrung, "Währung");
    let mine = [read.brutto, read.netto_19, read.ust_19, read.netto_7, read.ust_7, read.netto_0];
    let theirs = [ki.brutto, ki.netto_19, ki.ust_19, ki.netto_7, ki.ust_7, ki.netto_0];
    if mine.iter().all(Option::is_none) && theirs.iter().any(Option::is_some) {
        (read.brutto, read.netto_19, read.ust_19, read.netto_7, read.ust_7, read.netto_0) = (ki.brutto, ki.netto_19, ki.ust_19, ki.netto_7, ki.ust_7, ki.netto_0);
        out.push("Beträge".into());
    }
    take!(bestellung, "Bestellnummer");
    take!(lieferant_auftrag, "Auftragsnummer");
    take!(typ, "Belegtyp");
    out
}

/// The note for the remark of a document read by the model.
pub fn vermerk(cfg: &Config, felder: &[String], p: &Parsed) -> String {
    let mut lines = vec![match felder.is_empty() {
        true => format!("Per KI gelesen ({} / {}): nichts erkannt", cfg.ep.name, cfg.model),
        false => format!("Per KI gelesen ({} / {}) – prüfen: {}", cfg.ep.name, cfg.model, felder.join(", ")),
    }];
    if let Some(z) = &p.zahlungshinweis {
        lines.push(format!("Zahlungshinweis auf dem Beleg: {z}"));
    }
    if !p.positionen.is_empty() {
        lines.push("Positionen laut KI:".into());
        for x in p.positionen.iter().take(MAX_POSITIONS) {
            let mut l = format!("- {}", x.text);
            if let Some(mg) = x.menge {
                l = format!("- {} × {}", mg.normalize(), x.text);
            }
            if let Some(g) = x.gesamt.or(x.einzelpreis) {
                l.push_str(&format!(" = {g}"));
            }
            lines.push(l);
        }
        if p.positionen.len() > MAX_POSITIONS {
            lines.push(format!("- … und {} weitere", p.positionen.len() - MAX_POSITIONS));
        }
    }
    lines.join("\n")
}

/// Reads a file with the model, bounded by `limit` and the one-at-a-time gate.
pub async fn read_file(cfg: &Config, name: &str, bytes: &[u8], limit: Duration) -> Result<Parsed> {
    let start = Instant::now();
    let work = async {
        let _slot = GATE.acquire().await.map_err(|_| anyhow!("KI-Belegerkennung beendet"))?;
        let images = pages(name, bytes, cfg.pages).await?;
        read_pages(cfg, images).await
    };
    match tokio::time::timeout(limit, work).await {
        Ok(r) => r,
        Err(_) => bail!("KI „{}“ hat nach {} s nicht geantwortet", cfg.ep.name, start.elapsed().as_secs()),
    }
}

/// Drops a VAT id or IBAN the model read that is the own business's (a direct
/// debit text "wir buchen von Ihrem Konto … ab" names the buyer's account):
/// it must neither make the document look like an own one nor pick the own
/// address as supplier. Returns the notes.
pub(crate) fn drop_own(read: &mut Read, own: &crate::incomingmail::Own) -> Vec<String> {
    use crate::incomingmail::norm_id;
    let mut notes = Vec::new();
    if read.lieferant_ustid.as_deref().map(norm_id).is_some_and(|u| own.ustids.contains(&u)) {
        read.lieferant_ustid = None;
        notes.push("Per KI gelesene USt-IdNr. ist die eigene: nicht als Lieferant übernommen".to_string());
    }
    if read.lieferant_iban.as_deref().map(norm_id).is_some_and(|i| own.ibans.contains(&i)) {
        read.lieferant_iban = None;
        notes.push("Per KI gelesene IBAN ist die eines eigenen Bankkontos (Lastschrift?): nicht als Lieferant übernommen".to_string());
    }
    notes
}

/// The automatic reading of a captured file: fills the empty fields of
/// `read` when the file is a scan. Every failure is a note in `read.hinweise`.
/// Order: cheap checks first (format, settings, time left), then the text
/// layer within the time left, then the model with what is left after that.
/// A VAT id or IBAN of the own business (`own`) is never taken.
pub async fn auto_fill(auto: &Auto, name: &str, bytes: &[u8], read: &mut Read, own: &crate::incomingmail::Own) -> Option<KiRead> {
    if !candidate(read) {
        return None;
    }
    let cfg = match &auto.cfg {
        Ok(c) => c,
        Err(e) => {
            read.hinweise.push(format!("Nicht per KI gelesen: {e}"));
            return None;
        }
    };
    let spent = "Nicht per KI gelesen: die Zeit dieses Abrufs ist aufgebraucht – im Beleg „Mit KI lesen“ wählen";
    let left = auto.left();
    if left < MIN_LEFT {
        read.hinweise.push(spent.into());
        return None;
    }
    match wanted(read, name, bytes, left).await {
        Ok(true) => {}
        Ok(false) => return None,
        Err(e) => {
            read.hinweise.push(format!("Nicht per KI gelesen: {e}"));
            return None;
        }
    }
    let left = auto.left();
    if left < MIN_LEFT {
        read.hinweise.push(spent.into());
        return None;
    }
    match read_file(cfg, name, bytes, left).await {
        Ok(mut p) => {
            let notes = drop_own(&mut p.read, own);
            let felder = fill(read, &p.read);
            read.hinweise.extend(p.hinweise.iter().cloned());
            read.hinweise.extend(notes);
            if felder.is_empty() {
                read.hinweise.push("Per KI gelesen, aber nichts erkannt: Felder von Hand ausfüllen".into());
            }
            Some(KiRead { server: cfg.ep.name.clone(), modell: cfg.model.clone(), vermerk: vermerk(cfg, &felder, &p), felder })
        }
        Err(e) => {
            tracing::info!("Beleg „{name}“ nicht per KI gelesen: {e:#}");
            read.hinweise.push(format!("Nicht per KI gelesen: {e:#}"));
            None
        }
    }
}

// ---------------------------------------------------------------------------
// By hand: „Mit KI lesen“ on a stored document
// ---------------------------------------------------------------------------

/// A field the reading saw differently from what the document holds (not overwritten).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Differs {
    pub feld: String,
    pub name: String,
    pub bisher: J,
    /// the value for `PUT /api/sales/incoming/{id}` / `update_incoming_document`
    pub ki: J,
}

#[derive(Debug, Clone, Serialize)]
pub struct Reread {
    pub beleg: IncomingDoc,
    pub server: String,
    pub modell: String,
    /// fields filled (German names)
    pub felder: Vec<String>,
    /// filled fields the reading saw differently (left as they are)
    pub abweichend: Vec<Differs>,
    pub hinweise: Vec<String>,
}

fn j_str(v: &Option<String>) -> J {
    v.as_ref().map(|s| J::String(s.clone())).unwrap_or(J::Null)
}
fn j_date(v: &Option<NaiveDate>) -> J {
    v.map(|d| J::String(d.format("%Y-%m-%d").to_string())).unwrap_or(J::Null)
}
fn j_money(v: &Option<Decimal>) -> J {
    v.map(|d| J::String(d.round_dp(2).to_string())).unwrap_or(J::Null)
}

/// Field by field: (key, stored value, read value) as JSON for the update.
fn pairs(d: &IncomingDoc, f: &incoming::Form) -> Vec<(&'static str, J, J)> {
    vec![
        ("lieferant_name", j_str(&d.lieferant_name), j_str(&f.lieferant_name)),
        ("lieferant_anschrift", j_str(&d.lieferant_anschrift), j_str(&f.lieferant_anschrift)),
        ("lieferant_ustidnr", j_str(&d.lieferant_ustidnr), j_str(&f.lieferant_ustidnr)),
        ("lieferant_iban", j_str(&d.lieferant_iban), j_str(&f.lieferant_iban)),
        ("fremd_belegnr", j_str(&d.fremd_belegnr), j_str(&f.fremd_belegnr)),
        ("belegdatum", j_date(&d.belegdatum), j_date(&f.belegdatum)),
        ("faellig", j_date(&d.faellig), j_date(&f.faellig)),
        ("brutto", j_money(&d.brutto), j_money(&f.brutto)),
        ("netto_19", j_money(&d.netto_19), j_money(&f.netto_19)),
        ("ust_19", j_money(&d.ust_19), j_money(&f.ust_19)),
        ("netto_7", j_money(&d.netto_7), j_money(&f.netto_7)),
        ("ust_7", j_money(&d.ust_7), j_money(&f.ust_7)),
        ("netto_0", j_money(&d.netto_0), j_money(&f.netto_0)),
        ("lieferant_auftrag", j_str(&d.lieferant_auftrag), j_str(&f.lieferant_auftrag)),
        ("belegtyp", j_str(&d.belegtyp), j_str(&f.belegtyp)),
    ]
}

fn same(a: &J, b: &J) -> bool {
    match (a, b) {
        (J::String(x), J::String(y)) => {
            let n = |s: &str| s.split_whitespace().collect::<String>().to_lowercase();
            n(x) == n(y) || matches!((Decimal::from_str(x), Decimal::from_str(y)), (Ok(p), Ok(q)) if p == q)
        }
        _ => a == b,
    }
}

/// The supplier fields of a document: a snapshot of its address once it has one.
const SUPPLIER_FIELDS: [&str; 4] = ["lieferant_name", "lieferant_anschrift", "lieferant_ustidnr", "lieferant_iban"];

/// What a reading changes on document `d`: the input for `incoming::update`,
/// the fields filled and the differing ones (all of them taken with `overwrite`).
/// `skip`: fields left out entirely (neither filled nor differing).
pub fn changes(d: &IncomingDoc, ki: &incoming::Form, overwrite: bool, skip: &[&str]) -> (Map<String, J>, Vec<String>, Vec<Differs>) {
    let mut input = Map::new();
    let mut filled = Vec::new();
    let mut differs = Vec::new();
    // amounts as one group: never a mix of stored and read amounts
    let money = ["brutto", "netto_19", "ust_19", "netto_7", "ust_7", "netto_0"];
    let all: Vec<_> = pairs(d, ki).into_iter().filter(|(k, _, _)| !skip.contains(k)).collect();
    let stored_money = all.iter().any(|(k, old, _)| money.contains(k) && !old.is_null());
    let read_money = all.iter().any(|(k, _, new)| money.contains(k) && !new.is_null());
    for (k, old, new) in all {
        if money.contains(&k) {
            if !read_money || (stored_money && !overwrite) {
                if stored_money && read_money && !same(&old, &new) {
                    differs.push(Differs { feld: k.into(), name: label(k).into(), bisher: old, ki: new });
                }
                continue;
            }
            if !same(&old, &new) {
                input.insert(k.into(), new);
                filled.push(label(k).to_string());
            }
            continue;
        }
        if new.is_null() || same(&old, &new) {
            continue;
        }
        if old.is_null() || overwrite {
            input.insert(k.into(), new);
            filled.push(label(k).to_string());
        } else {
            differs.push(Differs { feld: k.into(), name: label(k).into(), bisher: old, ki: new });
        }
    }
    (input, filled, differs)
}

/// Why document `d` cannot be read by the model, if it cannot.
fn refuse(d: &IncomingDoc) -> Option<anyhow::Error> {
    if d.status != incoming::NEW {
        return Some(conflict(format!("Eingangsbeleg {} ist {}: nur neue Belege können per KI gelesen werden", d.belegnr, d.status)));
    }
    if d.art.is_some() {
        return Some(invalid(format!("{} ist ein Eigen- oder Einlagebeleg: seine Angaben stehen schon im PDF", d.belegnr)));
    }
    if d.datei_sha256.is_none() {
        return Some(invalid(format!("Eingangsbeleg {} hat keine Datei", d.belegnr)));
    }
    if d.format.as_deref().is_some_and(|f| incoming::EINVOICE_FORMATS.contains(&f)) {
        return Some(invalid(format!("{} ist eine E-Rechnung: ihre Angaben kommen aus dem XML", d.belegnr)));
    }
    None
}

/// „Mit KI lesen“: reads the file of document `id` (status neu, a scan or
/// picture) and fills its empty fields – all with `overwrite`. Nothing is booked.
/// The changes are worked out on the document as it is after the model's
/// answer (edits saved meanwhile stay), and the update checks the status again.
pub async fn reread(db: &Db, actor: &Actor, ini_path: &Path, id: i64, overwrite: bool) -> Result<Reread> {
    let d = incoming::get(db, id).await?;
    if let Some(e) = refuse(&d) {
        return Err(e);
    }
    let sha = d.datei_sha256.clone();
    let path = ini_path.to_path_buf();
    let ini = tokio::task::spawn_blocking(move || ElagerIni::load(path)).await.map_err(|e| anyhow!("{e}"))??;
    let cfg = resolve_checked(&ini).await.map_err(|e| invalid(format!("{e:#}")))?;
    let (name, _, bytes) = incoming::file(db, id).await?;
    // outside any transaction: the model may take its time
    let mut p = read_file(&cfg, &name, &bytes, DOC_TIMEOUT).await.map_err(|e| invalid(format!("{e:#}")))?;
    let mut hints = p.hinweise.clone();
    let own = crate::incomingmail::Own::ids(db).await?;
    hints.extend(drop_own(&mut p.read, &own));
    // the document as it is now: edited, released or given another file meanwhile?
    let d = incoming::get(db, id).await?;
    if let Some(e) = refuse(&d) {
        return Err(e);
    }
    if d.datei_sha256 != sha {
        return Err(conflict(format!("Die Datei von {} wurde während des Lesens ersetzt: bitte erneut „Mit KI lesen“", d.belegnr)));
    }
    let mut pre = incoming::Prefill { read: p.read.clone(), ..Default::default() };
    // supplier and purchase order like the prefill finds them
    let mut matched: Option<String> = None;
    if d.adr_id.is_none() || overwrite {
        if let Some((adr, how)) = incoming::match_supplier(db, &p.read, &mut hints).await? {
            if Some(adr) != d.adr_id {
                pre.adr_id = Some(adr);
                matched = Some(how.to_string());
            }
        }
    }
    if d.bestellung_id.is_none() {
        if let Some(nr) = p.read.bestellung.as_deref() {
            if let Some((bid, pid)) = incoming::match_order(db, nr).await? {
                pre.bestellung_id = Some(bid);
                pre.projekt_id = pid;
            }
        }
    }
    let form = incoming::Form::from_prefill(&pre);
    // with an address the supplier fields are its snapshot, never what was read
    let skip: &[&str] = match pre.adr_id.or(d.adr_id) {
        Some(_) => &SUPPLIER_FIELDS,
        None => &[],
    };
    let (mut input, mut felder, abweichend) = changes(&d, &form, overwrite, skip);
    if let Some(adr) = pre.adr_id {
        input.insert("adr_id".into(), json!(adr));
        felder.push("Lieferant (Adresse)".into());
    }
    if let Some(bid) = pre.bestellung_id {
        input.insert("bestellung_id".into(), json!(bid));
        felder.push(label("bestellung_id").to_string());
        if d.projekt_id.is_none() {
            if let Some(pid) = pre.projekt_id {
                input.insert("projekt_id".into(), json!(pid));
            }
        }
    }
    let srv = cfg.ep.name.clone();
    if input.is_empty() {
        // nothing new: no note, no change (AendDatum stays)
        hints.push(match abweichend.is_empty() {
            true => "Per KI gelesen: nichts Neues für diesen Beleg".to_string(),
            false => "Per KI gelesen: nur Abweichungen zu schon gefüllten Feldern".to_string(),
        });
        return Ok(Reread { beleg: d, server: srv, modell: cfg.model.clone(), felder, abweichend, hinweise: hints });
    }
    let note = vermerk(&cfg, &felder, &p);
    let old = d.bemerkung.as_deref().map(str::trim).filter(|b| !b.is_empty());
    match old {
        Some(b) if b.contains(&note) => {}
        Some(b) => {
            input.insert("bemerkung".into(), J::String(format!("{b}\n{note}")));
        }
        None => {
            input.insert("bemerkung".into(), J::String(note));
        }
    }
    if let Some(nr) = form.fremd_belegnr.as_deref().filter(|_| input.contains_key("fremd_belegnr")) {
        if let Some(adr) = pre.adr_id.or(d.adr_id) {
            if let Some(other) = incoming::duplicate_of(db, adr, nr, id).await? {
                hints.push(format!("Rechnung {nr} dieses Lieferanten ist schon als {other} erfasst"));
            }
        }
    }
    let beleg = incoming::update_matched(db, actor, id, &input, matched.as_deref()).await?;
    tracing::info!("Eingangsbeleg {} per KI gelesen ({} / {}; {})", beleg.belegnr, srv, cfg.model, actor.user);
    Ok(Reread { beleg, server: srv, modell: cfg.model.clone(), felder, abweichend, hinweise: hints })
}

#[cfg(test)]
#[path = "belegocr_tests.rs"]
mod tests;
