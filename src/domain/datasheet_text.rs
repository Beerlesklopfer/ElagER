// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Text of a stored datasheet, for AI clients (`read_datasheet`) and the GUI
//! (`GET /api/datasheets/{id}/text`).
//!
//! * PDF: text layer per page with `pdf-extract` (pure Rust, on `lopdf`) in a
//!   **child process** ([`CHILD_ARG`], the same executable): PDFs come from the
//!   internet (`add_datasheet`), and a hostile one can make the reader recurse
//!   until the stack overflows (process abort, `catch_unwind` cannot help),
//!   loop forever (a thread cannot be killed) or inflate a stream to gigabytes
//!   (allocation failure = abort). The child gets a hard deadline (killed with
//!   `Child::kill`, Windows too), on Unix also `RLIMIT_AS` (memory beyond its
//!   start) and `RLIMIT_CPU`, no core dumps; its output is size limited. A
//!   crash, kill or timeout becomes a clean error, and the same file is not
//!   tried again for [`RETRY_AFTER`] (in memory, so a restart tries again).
//!   At most two children run; a slot is free only after its child exited.
//!   On Windows and macOS there is no memory limit (no `RLIMIT_AS`): only the
//!   deadline stops a memory bomb there.
//! * Text (`.txt`, `.md`, `.csv`, …) and HTML (tags removed): split into
//!   sections of about [`TEXT_SECTION`] characters so they page like a PDF;
//!   read in a blocking thread.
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
//! Results cut off by the time limit are not cached (only deterministic limits
//! are). Old entries are pruned by age when the folder grows past [`CACHE_FILES`].

use super::{datasheets, invalid, DomainError};
use crate::db::{Db, RowExt};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as J};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Characters returned by one call unless `max_chars` says otherwise.
pub const DEFAULT_CHARS: usize = 60_000;
/// Bounds of `max_chars`.
pub const MIN_CHARS: usize = 1_000;
pub const MAX_CHARS: usize = 200_000;
/// Pages read from one PDF at most.
const MAX_PAGES: usize = 3_000;
/// Characters kept from one document at most (all pages).
const MAX_TEXT: usize = 8_000_000;
/// Largest answer taken from the child (JSON of [`MAX_TEXT`] characters, escaped).
const CHILD_OUTPUT: usize = 64 << 20;
/// Section size of text files.
const TEXT_SECTION: usize = 10_000;
/// Cache entries kept; above, the oldest are removed down to 80 %.
const CACHE_FILES: usize = 1_000;
/// Version of the cache format and the extraction: a new one ignores old entries.
const CACHE_VERSION: &str = "v1";
/// A file whose reader crashed or was killed is not tried again before this.
pub const RETRY_AFTER: Duration = Duration::from_secs(30 * 60);
/// First argument that turns the executable into the PDF reader (not in the help).
pub const CHILD_ARG: &str = "__extract-pdf";
/// Marks the start of the child's answer on its stdout.
const CHILD_MARK: &[u8] = b"\n@@ELAGER-PDF-TEXT@@\n";

/// Limits of one PDF child.
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// the child stops between pages after this (pages so far are kept)
    time: Duration,
    /// then it is killed after this much longer
    grace: Duration,
    /// address space allowed beyond the child's own start (Unix)
    mem_mb: u64,
}

#[cfg(not(test))]
const LIMITS: Limits = Limits { time: Duration::from_secs(60), grace: Duration::from_secs(10), mem_mb: 1536 };
/// Short in tests: the hostile PDFs must fail fast.
#[cfg(test)]
const LIMITS: Limits = Limits { time: Duration::from_secs(3), grace: Duration::from_secs(2), mem_mb: 256 };

/// PDF children at the same time.
static EXTRACTIONS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// Longest wait for a free PDF reader slot: the time limit of one read. Unit
/// tests run in parallel threads of one process and share the two slots (the
/// hostile-PDF test holds both for seconds); a wait bounded by the short test
/// limit (or by 300 ms in `time_limited_result_not_cached`) then ended in
/// "ausgelastet", so tests wait as long as a slot can be held at most, and more.
fn slot_wait(time: Duration) -> Duration {
    if cfg!(test) {
        Duration::from_secs(120)
    } else {
        time
    }
}
/// Text and HTML files read at the same time (blocking threads).
static TEXT_READS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
/// Files (SHA-256) whose reader failed hard, with the time and the message.
static FAILED: Mutex<Option<HashMap<String, (Instant, String)>>> = Mutex::new(None);

/// What a caller asks for.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Request {
    /// page list like `1-5`, `12`, `3-`, `1-3,7`
    pub pages: Option<String>,
    /// search words; a quoted "phrase" counts as one
    pub query: Option<String>,
    pub max_chars: Option<usize>,
    /// characters to skip on the first page asked for (the rest of a cut page)
    pub offset: Option<usize>,
}

/// Extracted text of one file (also the cache entry and the child's answer).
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
    /// stopped by the time limit: another try may read more, so not cached
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
    /// the file could not be read at all (German message); `pages` is empty
    #[serde(default)]
    pub error: Option<String>,
}

impl Extracted {
    fn failed(kind: &str, msg: impl Into<String>) -> Extracted {
        Extracted { kind: kind.into(), pages: vec![], total_pages: 0, failed_pages: vec![], incomplete: None, timed_out: false, error: Some(msg.into()) }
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
    let (ex, cached) = extract_cached(f.bytes, &f.mime, &f.name, cache).await.map_err(|e| match e.downcast_ref::<DomainError>() {
        Some(DomainError::Invalid(m)) => invalid(format!("Datenblatt #{id} ({}) konnte nicht gelesen werden: {m}", f.name)),
        _ => e,
    })?;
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
    extract_cached_with(bytes, mime, name, cache, LIMITS).await
}

async fn extract_cached_with(bytes: Vec<u8>, mime: &str, name: &str, cache: Option<&Path>, lim: Limits) -> Result<(Extracted, bool)> {
    let sha = datasheets::sha256_hex(&bytes);
    let file = cache.map(|d| d.join(CACHE_VERSION).join(format!("{sha}.json")));
    if let Some(f) = &file {
        if let Some(ex) = cache_load(f).await {
            return Ok((ex, true));
        }
    }
    if let Some(msg) = recent_failure(&sha) {
        return Err(invalid(msg));
    }
    let ex = match extract_with(bytes, mime, name, lim).await {
        Ok(ex) => ex,
        Err(Stop::Busy) => return Err(busy("Der PDF-Leser ist gerade ausgelastet – bitte gleich noch einmal versuchen")),
        Err(Stop::Failed(msg)) => {
            FAILED.lock().unwrap().get_or_insert_with(HashMap::new).insert(sha, (Instant::now(), msg.clone()));
            return Err(invalid(msg));
        }
    };
    if let (Some(f), Some(dir), false) = (&file, cache, ex.timed_out) {
        cache_store(f, &dir.join(CACHE_VERSION), &ex).await;
    }
    Ok((ex, false))
}

/// The message of a hard failure of this file within [`RETRY_AFTER`].
fn recent_failure(sha: &str) -> Option<String> {
    let mut g = FAILED.lock().unwrap();
    let map = g.get_or_insert_with(HashMap::new);
    map.retain(|_, (at, _)| at.elapsed() < RETRY_AFTER);
    map.get(sha).map(|(at, msg)| {
        let left = (RETRY_AFTER.saturating_sub(at.elapsed()).as_secs() / 60).max(1);
        format!("{msg} – neuer Versuch mit dieser Datei frühestens in {left} min oder nach einem Neustart von ElageR")
    })
}

/// Why no result came back (neither is cached).
#[derive(Debug)]
pub enum Stop {
    /// all PDF readers in use
    Busy,
    /// the PDF reader crashed, was killed or answered nonsense (German message)
    Failed(String),
}

/// Text of a file by its MIME type and name. Unreadable content is an
/// [`Extracted`] with `error` (so it can be cached).
#[cfg(test)]
pub async fn extract(bytes: Vec<u8>, mime: &str, name: &str) -> std::result::Result<Extracted, Stop> {
    extract_with(bytes, mime, name, LIMITS).await
}

async fn extract_with(bytes: Vec<u8>, mime: &str, name: &str, lim: Limits) -> std::result::Result<Extracted, Stop> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if mime == "application/pdf" || bytes.starts_with(b"%PDF-") {
        return extract_pdf(bytes, lim).await;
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
    let _slot = TEXT_READS.acquire().await.map_err(|_| Stop::Busy)?;
    tokio::task::spawn_blocking(move || {
        let text = decode(&bytes);
        let (kind, text) = if html { ("html", html_to_text(&text)) } else { ("text", text) };
        let pages = sections(&normalize(&text), TEXT_SECTION);
        Extracted { kind: kind.into(), total_pages: pages.len(), pages, failed_pages: vec![], incomplete: None, timed_out: false, error: None }
    })
    .await
    .map_err(|_| Stop::Failed("das Lesen der Textdatei ist gescheitert".into()))
}

/// UTF-8 (BOM removed), else Windows-1252.
fn decode(b: &[u8]) -> String {
    let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b);
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::WINDOWS_1252.decode(b).0.into_owned(),
    }
}

/// How the child is started: this executable with [`CHILD_ARG`]; in unit tests
/// the test binary running only [`tests::pdf_child`].
fn child_command(lim: Limits) -> std::io::Result<tokio::process::Command> {
    let exe = std::env::current_exe()?;
    let mut cmd = tokio::process::Command::new(exe);
    let limits = format!("{} {}", lim.time.as_millis(), lim.mem_mb);
    if cfg!(test) {
        cmd.args(["domain::datasheet_text::tests::pdf_child", "--exact", "--nocapture", "--test-threads=1", "-q"]).env(CHILD_ENV, limits);
    } else {
        cmd.arg(CHILD_ARG).arg(limits);
    }
    #[cfg(windows)]
    {
        // no console window flashing up (CREATE_NO_WINDOW)
        cmd.creation_flags(0x0800_0000);
    }
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    Ok(cmd)
}

/// Carries the limits to the test child.
#[cfg(test)]
const CHILD_ENV: &str = "ELAGER_PDF_CHILD";
#[cfg(not(test))]
const CHILD_ENV: &str = "";

const CRASHED: &str = "der PDF-Leser ist an dieser Datei abgestürzt (fehlerhaftes oder bösartiges PDF: zu tiefe Verschachtelung, zu viel Speicher)";

async fn extract_pdf(bytes: Vec<u8>, lim: Limits) -> std::result::Result<Extracted, Stop> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    // the slot is held until the child has exited (or was killed and reaped)
    let _slot = match tokio::time::timeout(slot_wait(lim.time), EXTRACTIONS.acquire()).await {
        Ok(Ok(p)) => p,
        _ => return Err(Stop::Busy),
    };
    let mut child = child_command(lim)
        .and_then(|mut c| c.spawn())
        .map_err(|e| Stop::Failed(format!("der PDF-Leser (Hilfsprozess) ließ sich nicht starten: {e}")))?;
    let mut stdin = child.stdin.take().expect("piped");
    let feeder = tokio::spawn(async move {
        // a child that died early closes the pipe: nothing to do
        let _ = stdin.write_all(&bytes).await;
        let _ = stdin.shutdown().await;
    });
    let mut stdout = child.stdout.take().expect("piped");
    let mut out = Vec::new();
    let run = tokio::time::timeout(lim.time + lim.grace, async {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = stdout.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            if out.len() > CHILD_OUTPUT {
                return Ok(None);
            }
        }
        child.wait().await.map(Some)
    })
    .await;
    feeder.abort();
    let status = match run {
        Ok(Ok(Some(st))) => st,
        Ok(Ok(None)) => {
            let _ = child.kill().await;
            return Err(Stop::Failed("der PDF-Leser lieferte zu viel Text und wurde beendet".into()));
        }
        Ok(Err(e)) => {
            let _ = child.kill().await;
            return Err(Stop::Failed(format!("der PDF-Leser antwortete nicht lesbar: {e}")));
        }
        Err(_) => {
            let _ = child.kill().await;
            return Err(Stop::Failed(format!(
                "das Auslesen hing nach {} s noch und wurde abgebrochen (fehlerhaftes oder zu aufwendiges PDF)",
                (lim.time + lim.grace).as_secs()
            )));
        }
    };
    let answer = find(&out, CHILD_MARK).map(|i| &out[i + CHILD_MARK.len()..]);
    match (status.success(), answer.and_then(|a| serde_json::from_slice::<Extracted>(a).ok())) {
        (true, Some(ex)) => Ok(ex),
        (true, None) => Err(Stop::Failed("der PDF-Leser antwortete nicht lesbar".into())),
        (false, _) => Err(Stop::Failed(format!("{CRASHED} [{}]", describe(&status)))),
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Exit code or signal of the child, for the message.
fn describe(st: &std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = st.signal() {
            let name = match sig {
                libc::SIGABRT => "SIGABRT",
                libc::SIGSEGV => "SIGSEGV",
                libc::SIGBUS => "SIGBUS",
                libc::SIGKILL => "SIGKILL",
                libc::SIGXCPU => "SIGXCPU, CPU-Zeit überschritten",
                _ => "Signal",
            };
            return format!("{name} {sig}");
        }
    }
    match st.code() {
        Some(c) => format!("Exit-Code {c}"),
        None => "beendet".into(),
    }
}

/// Entry of the child process (`elager __extract-pdf <ms> <mem_mb>`): reads
/// the PDF from stdin, writes [`CHILD_MARK`] and the JSON of [`Extracted`] to
/// stdout. Returns the exit code.
pub fn child_main(limits: &str) -> i32 {
    use std::io::{Read, Write};
    let mut it = limits.split_whitespace().map(|v| v.parse::<u64>().ok());
    let (ms, mem) = match (it.next().flatten(), it.next().flatten()) {
        (Some(ms), Some(mem)) => (ms, mem),
        _ => return 2,
    };
    let time = Duration::from_millis(ms);
    restrict(time, mem);
    let mut bytes = Vec::new();
    if std::io::stdin().lock().take(datasheets::MAX_BYTES as u64 + 1).read_to_end(&mut bytes).is_err() || bytes.len() > datasheets::MAX_BYTES {
        return 3;
    }
    // a reader that never comes back, for the test of the kill
    #[cfg(test)]
    if bytes == tests::HANG {
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    // panics inside pages are expected and caught: keep stderr quiet
    std::panic::set_hook(Box::new(|_| {}));
    let ex = pdf_pages(&bytes, Instant::now() + time);
    let Ok(json) = serde_json::to_vec(&ex) else { return 4 };
    let mut o = std::io::stdout().lock();
    if o.write_all(CHILD_MARK).and_then(|_| o.write_all(&json)).and_then(|_| o.flush()).is_err() {
        return 5;
    }
    0
}

/// Limits of the child on Unix: address space (its size at start plus
/// `mem_mb`), CPU time (deadline plus a little), no core dump.
fn restrict(time: Duration, mem_mb: u64) {
    #[cfg(unix)]
    {
        let set = |res, soft: u64, hard: u64| {
            let l = libc::rlimit { rlim_cur: soft as libc::rlim_t, rlim_max: hard as libc::rlim_t };
            // SAFETY: plain system call on a stack value
            unsafe { libc::setrlimit(res, &l) };
        };
        set(libc::RLIMIT_CORE, 0, 0);
        let cpu = time.as_secs() + 5;
        set(libc::RLIMIT_CPU, cpu, cpu + 2);
        // the executable and its libraries are mapped already: count from there
        let base = std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok())
            .map(|pages| pages * 4096)
            .unwrap_or(0);
        let max = base + (mem_mb << 20);
        set(libc::RLIMIT_AS, max, max);
    }
    #[cfg(not(unix))]
    let _ = (time, mem_mb);
}

/// Reads the pages of a PDF (blocking, in the child). Stops between pages at
/// `deadline` or at the page and size limits.
fn pdf_pages(bytes: &[u8], deadline: Instant) -> Extracted {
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
    let mut ex = Extracted { kind: "pdf".into(), pages: Vec::new(), total_pages: total, failed_pages: vec![], incomplete: None, timed_out: false, error: None };
    let mut chars = 0usize;
    for (i, n) in numbers.into_iter().enumerate() {
        if i >= MAX_PAGES {
            ex.incomplete = Some(format!("nur die ersten {MAX_PAGES} Seiten gelesen"));
            break;
        }
        if Instant::now() >= deadline {
            ex.incomplete = Some(format!("Zeitlimit erreicht, {i} von {total} Seiten gelesen"));
            ex.timed_out = true;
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
            // '<' is one byte; the name is read by chars (no byte index into multibyte text)
            let tag: String = rest[1..].trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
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

/// Parses a page list (`1-5`, `12`, `3-`, `1-3,7`) for a document of which
/// pages 1 to `total` can be read into sorted, distinct 1-based numbers;
/// `pdf_pages` is the page count of the whole document (for the message).
pub fn parse_pages(spec: &str, total: usize, pdf_pages: usize) -> Result<Vec<usize>> {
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
        let unit = if pdf_pages == 1 { "Seite" } else { "Seiten" };
        let readable = if total < pdf_pages { format!(", lesbar sind die Seiten 1-{total}") } else { String::new() };
        return Err(invalid(format!("pages „{spec}“: keine dieser Seiten vorhanden, das Dokument hat {pdf_pages} {unit}{readable}")));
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
    let mut seen = std::collections::HashSet::new();
    out.retain(|t| seen.insert(t.clone()));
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
        Some(spec) => parse_pages(spec, readable, ex.total_pages.max(readable))?,
        None => (1..=readable).collect(),
    };
    let q = req.query.as_deref().map(terms).unwrap_or_default();
    if !q.is_empty() {
        return search(ex, id, &chosen, &q, budget, req.query.as_deref().unwrap_or_default(), out);
    }
    // the rest of a cut page: skip what was read already
    let offset = req.offset.unwrap_or(0);
    let mut pages = Vec::new();
    let mut used = 0;
    // (index in chosen, offset in that page) where the next call goes on
    let mut next: Option<(usize, usize)> = None;
    for (k, &n) in chosen.iter().enumerate() {
        let skip = if k == 0 { offset } else { 0 };
        let full = &ex.pages[n - 1];
        let len = full.chars().count();
        let text: String = if skip > 0 { full.chars().skip(skip).collect() } else { full.clone() };
        let rest = len.saturating_sub(skip);
        if used + rest <= budget {
            used += rest;
            let mut p = json!({"page": n, "text": text});
            if skip > 0 {
                p["offset"] = json!(skip.min(len));
            }
            pages.push(p);
        } else if pages.is_empty() {
            // a page alone above the limit: its next piece
            let cut: String = text.chars().take(budget).collect();
            used += budget;
            let mut p = json!({"page": n, "text": cut, "truncated": true, "page_chars": len});
            if skip > 0 {
                p["offset"] = json!(skip);
            }
            pages.push(p);
            next = Some((k, skip + budget));
            break;
        } else {
            next = Some((k, 0));
            break;
        }
    }
    let shown: Vec<usize> = pages.iter().filter_map(|p| p["page"].as_u64().map(|n| n as usize)).collect();
    out.insert("returned_pages".into(), json!(ranges(&shown)));
    out.insert("chars".into(), json!(used));
    match next {
        Some((k, off)) => {
            let rest = ranges(&chosen[k..]);
            out.insert("more".into(), json!(true));
            out.insert("next_pages".into(), json!(rest));
            let call = if off > 0 {
                out.insert("next_offset".into(), json!(off));
                format!("{{\"datasheet_id\": {id}, \"pages\": \"{rest}\", \"offset\": {off}}}")
            } else {
                format!("{{\"datasheet_id\": {id}, \"pages\": \"{rest}\"}}")
            };
            let cut = if off > 0 { format!(" Seite {} ist länger als max_chars: der Aufruf liest ihren Rest ab Zeichen {off}.", chosen[k]) } else { String::new() };
            out.insert(
                "hint".into(),
                json!(format!("Weiter mit read_datasheet {call}; gezielt suchen mit \"query\" (z. B. \"Pinout\", \"Absolute Maximum\").{cut}")),
            );
        }
        None => {
            out.insert("more".into(), json!(false));
        }
    }
    // the text last: a client cutting a long answer keeps the hint for the next call
    out.insert("pages".into(), J::Array(pages));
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
    let hint = if total_hits == 0 {
        format!("Keine Treffer für „{query}“ – andere Begriffe versuchen (Englisch, Teilwörter) oder Seiten ohne query lesen: read_datasheet {{\"datasheet_id\": {id}, \"pages\": \"1-5\"}}")
    } else if shown < total_hits {
        format!("{shown} von {total_hits} Absätzen gezeigt (beste zuerst). Ganze Seiten: read_datasheet {{\"datasheet_id\": {id}, \"pages\": \"<Seiten aus pages_with_hits>\"}}")
    } else {
        format!("Ganze Seiten lesen: read_datasheet {{\"datasheet_id\": {id}, \"pages\": \"{}\"}}", ranges(&per_page.iter().map(|(p, _)| *p).collect::<Vec<_>>()))
    };
    out.insert("hint".into(), json!(hint));
    out.insert("matches".into(), J::Array(matches));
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
        let tmp = f.with_extension(format!("tmp{}-{}", std::process::id(), TMP_SEQ.fetch_add(1, Ordering::Relaxed)));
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

/// Numbers the temporary files of cache writes (several at once in one process).
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Removes temporary files older than an hour (a write cut off by a crash) and
/// the oldest entries when there are more than `max`.
fn prune(dir: &Path, max: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for e in rd.flatten() {
        let (p, Some(m)) = (e.path(), e.metadata().ok().and_then(|m| m.modified().ok())) else { continue };
        match p.extension().and_then(|x| x.to_str()) {
            Some("json") => files.push((m, p)),
            Some(x) if x.starts_with("tmp") => {
                if m.elapsed().is_ok_and(|a| a > Duration::from_secs(3600)) {
                    let _ = std::fs::remove_file(&p);
                }
            }
            _ => {}
        }
    }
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
        Request { pages: pages.map(Into::into), query: query.map(Into::into), max_chars: max, offset: None }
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
        // the rest of the page follows with offset, as the hint says
        assert_eq!((v["next_pages"].as_str(), v["next_offset"].as_u64()), (Some("1-2"), Some(1000)));
        assert!(v["hint"].as_str().unwrap().contains("\"pages\": \"1-2\", \"offset\": 1000"), "{}", v["hint"]);
        let keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(keys.last().map(|k| k.as_str()), Some("pages"), "text last, the hint survives a cut answer");
        let mut whole = String::new();
        let mut r = req(Some("1-2"), None, Some(1_000));
        loop {
            let v = run(&big, &r).unwrap();
            let p = &v["pages"][0];
            if p["page"] == 1 {
                whole.push_str(p["text"].as_str().unwrap());
            }
            match v["next_offset"].as_u64() {
                Some(o) => r.offset = Some(o as usize),
                None => {
                    assert_eq!(v["next_pages"], "2");
                    break;
                }
            }
        }
        assert_eq!(whole, big.pages[0], "read in pieces, nothing lost or doubled");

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
        assert_eq!(parse_pages("1-3, 7", 10, 10).unwrap(), vec![1, 2, 3, 7]);
        assert_eq!(parse_pages("8-", 10, 10).unwrap(), vec![8, 9, 10]);
        assert_eq!(parse_pages("9-20", 10, 10).unwrap(), vec![9, 10]);
        assert!(parse_pages("0", 10, 10).is_err());
        assert!(parse_pages("11", 10, 10).is_err());
        // the real page count in the message when only part could be read
        let e = parse_pages("40", 30, 120).unwrap_err().to_string();
        assert!(e.contains("120 Seiten") && e.contains("1-30"), "{e}");
        assert_eq!(terms("gnd VIN gnd \"vin\""), vec!["gnd", "vin"]);
        // '<' without '>' before multibyte text: no panic
        assert_eq!(html_to_text("a <ä"), "a ");
        assert_eq!(html_to_text("x<äöü"), "x");
        assert_eq!(html_to_text("µ<b>Ω</b>"), "µΩ");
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
        // a temporary file left by a crash: removed after an hour, a fresh one kept
        let v1 = dir.path().join(CACHE_VERSION);
        let stale = v1.join("ab.tmp1-0");
        let fresh = v1.join("cd.tmp1-1");
        for f in [&stale, &fresh] {
            std::fs::write(f, b"x").unwrap();
        }
        std::fs::File::options().write(true).open(&stale).unwrap().set_modified(std::time::SystemTime::now() - Duration::from_secs(7200)).unwrap();
        prune(&v1, 10);
        assert!(!stale.exists() && fresh.exists());
        std::fs::remove_file(&fresh).unwrap();
        assert!(std::fs::read_dir(&v1).unwrap().count() <= 8);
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

    /// Input that makes the test child hang (see `child_main`).
    pub(crate) const HANG: &[u8] = b"%PDF-1.4 test: never answer";

    /// The PDF reader child when the test binary is started as one (see
    /// `child_command`); a no-op in a normal test run.
    #[test]
    fn pdf_child() {
        if let Ok(limits) = std::env::var(CHILD_ENV) {
            std::process::exit(child_main(&limits));
        }
    }

    /// One page with `content`; `extra` may change the page and the document.
    fn hostile(content: Vec<u8>, extra: impl FnOnce(&mut pdf_extract::Document, &mut pdf_extract::Dictionary), mediabox: bool) -> Vec<u8> {
        use pdf_extract::{Dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let cid = doc.add_object(Stream::new(Dictionary::new(), content).with_compression(false));
        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", Object::Reference(pages_id));
        page.set("Contents", Object::Reference(cid));
        extra(&mut doc, &mut page);
        let pid = doc.add_object(page);
        let mut pd = Dictionary::new();
        pd.set("Type", Object::Name(b"Pages".to_vec()));
        pd.set("Count", Object::Integer(1));
        pd.set("Kids", Object::Array(vec![Object::Reference(pid)]));
        if mediabox {
            pd.set("MediaBox", Object::Array(vec![0.into(), 0.into(), 595.into(), 842.into()]));
        }
        doc.objects.insert(pages_id, Object::Dictionary(pd));
        let mut cat = Dictionary::new();
        cat.set("Type", Object::Name(b"Catalog".to_vec()));
        cat.set("Pages", Object::Reference(pages_id));
        let c = doc.add_object(cat);
        doc.trailer.set("Root", Object::Reference(c));
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    /// A form XObject that draws itself: endless recursion in the reader.
    fn self_drawing_form() -> Vec<u8> {
        use pdf_extract::{content::Content, content::Operation, Dictionary, Object, Stream};
        let draw = Content { operations: vec![Operation::new("Do", vec![Object::Name(b"X1".to_vec())])] }.encode().unwrap();
        let form = draw.clone();
        hostile(
            draw,
            move |doc, page| {
                let xid = doc.new_object_id();
                let mut xd = Dictionary::new();
                xd.set("Type", Object::Name(b"XObject".to_vec()));
                xd.set("Subtype", Object::Name(b"Form".to_vec()));
                doc.objects.insert(xid, Object::Stream(Stream::new(xd, form)));
                let mut xo = Dictionary::new();
                xo.set("X1", Object::Reference(xid));
                let mut res = Dictionary::new();
                res.set("XObject", Object::Dictionary(xo));
                page.set("Resources", Object::Dictionary(res));
            },
            true,
        )
    }

    /// A page without MediaBox whose Parent is itself: an endless loop.
    fn parent_cycle() -> Vec<u8> {
        use pdf_extract::{Dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let pid = doc.new_object_id();
        let cid = doc.add_object(Stream::new(Dictionary::new(), b"BT ET".to_vec()));
        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", Object::Reference(pid));
        page.set("Contents", Object::Reference(cid));
        doc.objects.insert(pid, Object::Dictionary(page));
        let mut pd = Dictionary::new();
        pd.set("Type", Object::Name(b"Pages".to_vec()));
        pd.set("Count", Object::Integer(1));
        pd.set("Kids", Object::Array(vec![Object::Reference(pid)]));
        doc.objects.insert(pages_id, Object::Dictionary(pd));
        let mut cat = Dictionary::new();
        cat.set("Type", Object::Name(b"Catalog".to_vec()));
        cat.set("Pages", Object::Reference(pages_id));
        let c = doc.add_object(cat);
        doc.trailer.set("Root", Object::Reference(c));
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    /// A FlateDecode stream inflating to `gib` GiB of spaces, written directly
    /// as fixed-Huffman deflate (one literal, then copies of 258 at distance 1),
    /// so building it takes no time.
    fn flate_bomb(gib: usize) -> Vec<u8> {
        use pdf_extract::{Dictionary, Object, Stream};
        let mut bits: Vec<u8> = Vec::new();
        let (mut acc, mut n) = (0u32, 0u32);
        let mut push = |code: u32, len: u32, msb_first: bool| {
            for i in 0..len {
                let b = if msb_first { (code >> (len - 1 - i)) & 1 } else { (code >> i) & 1 };
                acc |= b << n;
                n += 1;
                if n == 8 {
                    bits.push(acc as u8);
                    acc = 0;
                    n = 0;
                }
            }
        };
        push(1, 1, false); // BFINAL
        push(1, 2, false); // fixed Huffman
        push(0x50, 8, true); // literal ' '
        for _ in 0..(gib << 30) / 258 {
            push(0b1100_0101, 8, true); // length 258
            push(0, 5, true); // distance 1
        }
        push(0, 7, true); // end of block
        push(0, 7, false);
        let mut z = vec![0x78, 0x01];
        z.extend(bits);
        z.extend([0, 0, 0, 0]);
        hostile(
            vec![],
            move |doc, page| {
                let mut sd = Dictionary::new();
                sd.set("Filter", Object::Name(b"FlateDecode".to_vec()));
                let cid = doc.add_object(Stream::new(sd, z).with_compression(false));
                page.set("Contents", Object::Reference(cid));
            },
            true,
        )
    }

    /// Hostile PDFs end in a clean error within the deadline; the server
    /// process survives, the reader slots are free again, the same file is not
    /// read again right away.
    #[tokio::test]
    async fn hostile_pdfs_end_in_errors() {
        let mut cases = vec![("recursion", self_drawing_form()), ("cycle", parent_cycle())];
        if cfg!(target_os = "linux") {
            // only Linux limits the child's memory (RLIMIT_AS): 1 GiB > 256 MiB
            cases.push(("bomb", flate_bomb(1)));
        }
        let deadline = LIMITS.time + LIMITS.grace + Duration::from_secs(3);
        for (what, pdf) in cases {
            let t = Instant::now();
            let r = extract_cached(pdf.clone(), "application/pdf", "x.pdf", None).await;
            let e = r.expect_err(what).to_string();
            assert!(t.elapsed() < deadline, "{what}: {:?}", t.elapsed());
            // the cycle recurses in a debug build (stack overflow) and loops in a release build
            assert!(e.contains("abgestürzt") || (what == "cycle" && e.contains("hing")), "{what}: {e}");
            let t = Instant::now();
            let e = extract_cached(pdf, "application/pdf", "x.pdf", None).await.unwrap_err().to_string();
            assert!(e.contains("neuer Versuch") && t.elapsed() < Duration::from_secs(1), "{what}: {e}");
        }
        // two children that never answer, at once: killed at the deadline; then
        // a normal PDF: the slots came back
        let a = make_pdf(&["eins"]);
        let t = Instant::now();
        let (r1, r2) = tokio::join!(extract(HANG.to_vec(), "application/pdf", "a.pdf"), extract(HANG.to_vec(), "application/pdf", "b.pdf"));
        for r in [r1, r2] {
            match r {
                Err(Stop::Failed(m)) => assert!(m.contains("hing") && m.contains("abgebrochen"), "{m}"),
                other => panic!("{other:?}"),
            }
        }
        assert!(t.elapsed() < deadline, "{:?}", t.elapsed());
        let ex = extract(a, "application/pdf", "a.pdf").await.unwrap();
        assert_eq!(ex.pages, vec!["eins".to_string()]);
    }

    /// A result cut off by the time limit is not cached; the page limit is
    /// deterministic and would be.
    #[tokio::test]
    async fn time_limited_result_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let texts: Vec<String> = (0..1500).map(|i| format!("Seite {i}\nTPS560200 VIN GND SW EN")).collect();
        let pdf = make_pdf(&texts.iter().map(String::as_str).collect::<Vec<_>>());
        let lim = Limits { time: Duration::from_millis(300), ..LIMITS };
        let (ex, hit) = extract_cached_with(pdf.clone(), "application/pdf", "lang.pdf", Some(dir.path()), lim).await.unwrap();
        assert!(!hit && ex.timed_out, "{:?} {}", ex.incomplete, ex.pages.len());
        assert!(ex.incomplete.as_deref().unwrap().contains("Zeitlimit") && ex.pages.len() < 1500);
        assert!(!dir.path().join(CACHE_VERSION).join(format!("{}.json", datasheets::sha256_hex(&pdf))).exists());
        // a normal result is
        let small = make_pdf(&["kurz"]);
        extract_cached(small.clone(), "application/pdf", "k.pdf", Some(dir.path())).await.unwrap();
        assert!(dir.path().join(CACHE_VERSION).join(format!("{}.json", datasheets::sha256_hex(&small))).exists());
    }
}
