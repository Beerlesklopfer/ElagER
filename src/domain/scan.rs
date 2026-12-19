// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reading codes from a camera frame (`POST /api/scan`): all barcodes and 2D codes of the
//! picture (rxing), what each means (`scancode`), and the matching parts of the inventory
//! with their places. Only reads the database.

use super::parts::variant_rows;
use super::scancode::{interpret, Label, Meaning};
use super::invalid;
use crate::db::{Db, RowExt, Value};
use anyhow::Result;
use serde::Serialize;

/// Largest picture accepted (bytes of the request body).
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
/// Largest picture side accepted; bigger pictures are refused before decoding.
const MAX_SIDE: u32 = 8192;
/// Most pixels a picture may have (4096 × 4096, i.e. 16 MB grey); a picture of a few
/// kilobytes could otherwise claim gigabytes when decoded.
const MAX_PIXELS: u64 = 4096 * 4096;
/// Most pixels of a JPEG (camera frames are far smaller; like the PNG decoder's 8 MB limit).
const JPEG_MAX_PIXELS: u64 = 2400 * 2400;
/// Candidates per code at most.
const MAX_CANDIDATES: usize = 12;
pub use scanread::{Code, Gray};

/// Reads the picture: PNG (any colour type) or binary PGM (`P5`, what the camera window
/// sends: grey already, no encoding cost).
pub fn load_image(bytes: &[u8]) -> Result<Gray> {
    if bytes.starts_with(b"\x89PNG") {
        png_gray(bytes)
    } else if bytes.starts_with(b"P5") {
        pgm_gray(bytes)
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        jpeg_gray(bytes)
    } else {
        Err(invalid("Unbekanntes Bildformat (erwartet PNG, JPEG oder PGM)"))
    }
}

/// Reads a JPEG (live stream frames, camera snapshots) straight into grey (luma only).
fn jpeg_gray(bytes: &[u8]) -> Result<Gray> {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let unreadable = |e: zune_jpeg::errors::DecodeErrors| invalid(format!("JPEG nicht lesbar: {e}"));
    let opts = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::Luma)
        .set_max_width(MAX_SIDE as usize)
        .set_max_height(MAX_SIDE as usize);
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), opts);
    dec.decode_headers().map_err(unreadable)?;
    let info = dec.info().ok_or_else(|| invalid("JPEG nicht lesbar"))?;
    let (w, h) = (info.width as u32, info.height as u32);
    check_size(w, h)?;
    // a progressive JPEG keeps all its coefficients while decoding: smaller pictures only
    if w as u64 * h as u64 > JPEG_MAX_PIXELS {
        return Err(invalid(format!("JPEG {w} × {h} zu groß zum Code-Lesen (höchstens 2400 × 2400 Pixel)")));
    }
    let px = dec.decode().map_err(unreadable)?;
    if px.len() != w as usize * h as usize {
        return Err(invalid("JPEG unvollständig"));
    }
    Ok(Gray { w, h, px })
}

fn check_size(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w as u64 * h as u64 > MAX_PIXELS {
        return Err(invalid(format!(
            "Bildgröße {w} × {h} nicht unterstützt (höchstens {MAX_SIDE} Pixel je Seite und 4096 × 4096 Pixel insgesamt)"
        )));
    }
    Ok(())
}

/// Reads a PNG row by row straight into grey: no buffer of the whole colour picture.
pub(crate) fn png_gray(bytes: &[u8]) -> Result<Gray> {
    let unreadable = |e: png::DecodingError| invalid(format!("PNG nicht lesbar: {e}"));
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::normalize_to_color8());
    // the decoder's own buffers (chunks, rows); the grey picture is counted by MAX_PIXELS
    dec.set_limits(png::Limits { bytes: 8 * 1024 * 1024 });
    let mut reader = dec.read_info().map_err(unreadable)?;
    let (w, h) = (reader.info().width, reader.info().height);
    check_size(w, h)?;
    if reader.info().interlaced {
        return Err(invalid("PNG mit Zeilensprung (interlaced) wird nicht unterstützt"));
    }
    let channels = reader.output_color_type().0.samples();
    let mut px = Vec::with_capacity(w as usize * h as usize);
    while let Some(row) = reader.next_row().map_err(unreadable)? {
        let data = row.data();
        if data.len() < w as usize * channels {
            return Err(invalid("PNG unvollständig"));
        }
        for p in data[..w as usize * channels].chunks_exact(channels) {
            px.push(match channels {
                1 | 2 => p[0],
                _ => ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8,
            });
        }
    }
    if px.len() != w as usize * h as usize {
        return Err(invalid("PNG unvollständig"));
    }
    Ok(Gray { w, h, px })
}

fn pgm_gray(bytes: &[u8]) -> Result<Gray> {
    // header: "P5" whitespace width whitespace height whitespace maxval one whitespace, comments with #
    if !bytes.get(2).is_some_and(u8::is_ascii_whitespace) {
        return Err(invalid("PGM-Kopf nicht lesbar"));
    }
    let mut fields = Vec::new();
    let mut i = 2;
    while fields.len() < 3 {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'#') {
            if bytes[i] == b'#' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            } else {
                i += 1;
            }
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if start == i || i - start > 6 {
            return Err(invalid("PGM-Kopf nicht lesbar"));
        }
        fields.push(std::str::from_utf8(&bytes[start..i]).ok().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0));
    }
    if !bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        return Err(invalid("PGM-Kopf nicht lesbar"));
    }
    let (w, h, max) = (fields[0], fields[1], fields[2]);
    check_size(w, h)?;
    if max == 0 || max > 255 {
        return Err(invalid("PGM mit mehr als 8 Bit nicht unterstützt"));
    }
    let data = &bytes[i + 1..];
    let n = w as usize * h as usize;
    if data.len() < n {
        return Err(invalid("PGM unvollständig"));
    }
    let px = if max == 255 { data[..n].to_vec() } else { data[..n].iter().map(|&p| ((p as u32 * 255) / max) as u8).collect() };
    Ok(Gray { w, h, px })
}

/// All codes of the picture (the shared reader, `crates/scanread`, at its `WORK_SIDE`).
pub fn decode(g: &Gray) -> Vec<Code> {
    scanread::decode(g)
}

/// Time one thorough read may take at most (checked between the rungs of the ladder).
#[cfg(not(test))]
pub const THOROUGH_BUDGET: std::time::Duration = std::time::Duration::from_millis(1500);
/// Unoptimised test builds run the ladder about ten times slower, in parallel.
#[cfg(test)]
pub const THOROUGH_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);

/// [`decode`], and when that finds nothing the preprocessing ladder of
/// `scanread::decode_thorough`, until `deadline` (checked between the rungs). For a single
/// frame read on request (MCP `camera_read_code`, `/api/scan?thorough=1`).
pub fn decode_thorough(g: &Gray, deadline: std::time::Instant) -> Vec<Code> {
    scanread::decode_thorough(g, &mut || std::time::Instant::now() >= deadline)
}

// ---------------------------------------------------------------------------
// What the codes are in the inventory
// ---------------------------------------------------------------------------

/// A storage place of a candidate variant.
#[derive(Debug, Serialize)]
pub struct Place {
    /// bauteilkiste.ID
    pub id: i64,
    pub kiste_id: Option<i64>,
    pub kiste: Option<String>,
    pub lagernr: Option<String>,
    pub menge: f64,
}

/// A part (variant) the code may be.
#[derive(Debug, Serialize)]
pub struct Candidate {
    pub part_id: i64,
    pub part: String,
    pub variant_id: i64,
    pub variant: Option<String>,
    pub artikelnr: Option<String>,
    pub hersteller: Option<String>,
    pub gehause: Option<String>,
    /// Stock of the variant over all places.
    pub menge: f64,
    pub places: Vec<Place>,
    /// How it was found, a key the window translates: `kanban`, `mpn`, `mpn_squeezed`,
    /// `mpn_prefix`, `mpn_similar`, `order_no`, `barcode`, `name`, `name_part`.
    pub matched: &'static str,
}

#[derive(Debug, Serialize)]
pub struct BoxInfo {
    pub id: i64,
    pub bezeichnung: String,
    pub lagerort: Option<String>,
}

/// The project of a project label (`EL-P<id>`): an older version row resolves to
/// its project (the original row); `link` is the page in the web interface.
#[derive(Debug, Serialize)]
pub struct ProjectInfo {
    pub id: i64,
    pub bezeichnung: String,
    pub link: String,
}

/// One read code with its meaning and what the inventory holds for it.
#[derive(Debug, Serialize)]
pub struct ScanHit {
    pub format: String,
    pub text: String,
    pub meaning: Meaning,
    #[serde(rename = "box")]
    pub box_: Option<BoxInfo>,
    pub project: Option<ProjectInfo>,
    /// The reserve place of a reserve label (`EL-R<place>`) with its home place and
    /// the quantity suggested for the refill.
    pub reserve: Option<super::reserve::ReserveInfo>,
    pub candidates: Vec<Candidate>,
}

/// Pictures decoded at the same time (CPU), by `/api/scan` and the AI chat together;
/// shared, so a decoding thread can own its permit beyond the request.
pub static GATE: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(2)));

/// Thorough reads (the ladder, [`decode_thorough`]) at the same time: one. A second one is
/// refused at once ([`thorough_permit`]) instead of queueing behind the others.
pub static THOROUGH: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(1)));

/// The permit for a thorough read, or "busy" (429) while another one runs.
#[cfg(not(test))]
pub fn thorough_permit() -> Result<tokio::sync::OwnedSemaphorePermit> {
    try_permit(&THOROUGH)
}

/// Tests run in parallel and share the permit: they wait for it instead (the refusal itself
/// is tested with [`try_permit`] on a semaphore of its own).
#[cfg(test)]
pub fn thorough_permit() -> Result<tokio::sync::OwnedSemaphorePermit> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        match try_permit(&THOROUGH) {
            Err(_) if std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(5)),
            r => return r,
        }
    }
}

fn try_permit(sem: &std::sync::Arc<tokio::sync::Semaphore>) -> Result<tokio::sync::OwnedSemaphorePermit> {
    sem.clone().try_acquire_owned().map_err(|_| super::DomainError::Busy("Codeleser beschäftigt, gleich nochmal".into()).into())
}

/// Decodes the picture `bytes` and looks every code up (read only). `permit` limits the
/// pictures decoded at the same time; it is held by the decoding thread, so a client that
/// gives up does not free it while the CPU is still busy. The lookup runs without it.
/// `thorough`: with the preprocessing ladder of [`decode_thorough`] (a single read on request).
pub async fn scan(db: &Db, bytes: axum::body::Bytes, permit: tokio::sync::OwnedSemaphorePermit, thorough: bool) -> Result<Vec<ScanHit>> {
    let codes = tokio::task::spawn_blocking(move || -> Result<Vec<Code>> {
        let _permit = permit;
        let g = load_image(&bytes)?;
        Ok(if thorough { decode_thorough(&g, std::time::Instant::now() + THOROUGH_BUDGET) } else { decode(&g) })
    })
    .await??;
    let mut out = Vec::new();
    for c in codes {
        out.push(resolve(db, c).await?);
    }
    Ok(out)
}

/// What one code is in the inventory.
pub async fn resolve(db: &Db, c: Code) -> Result<ScanHit> {
    let meaning = interpret(&c.text);
    let mut hit = ScanHit { format: c.format, text: c.text, meaning: meaning.clone(), box_: None, project: None, reserve: None, candidates: vec![] };
    let mut found = Found::default();
    match &meaning {
        Meaning::Variant { id } => found.add(db, "v.ID = ?", vec![Value::Int(*id)], "kanban").await?,
        Meaning::Box { id } => {
            if let Some(r) = db.query_one("SELECT ID, Bezeichnung, Lagerort FROM kiste WHERE ID = ?", &[Value::Int(*id)]).await? {
                hit.box_ =
                    Some(BoxInfo { id: *id, bezeichnung: r.text("bezeichnung").unwrap_or_default(), lagerort: r.text("lagerort").filter(|s| !s.is_empty()) });
            }
        }
        Meaning::Project { id } => {
            if let Some(r) = db.query_one(&super::search::project_of_code(&*db.schema().await), &[Value::Int(*id)]).await? {
                let pid = r.int("id").unwrap_or(*id);
                hit.project = Some(ProjectInfo { id: pid, bezeichnung: r.text("bezeichnung").unwrap_or_default(), link: format!("#/projects/{pid}") });
            }
        }
        Meaning::Reserve { id } => hit.reserve = super::reserve::info(db, *id).await?,
        Meaning::Label(l) => label_candidates(db, l, &mut found).await?,
        Meaning::Plain { text } => plain_candidates(db, text, &mut found).await?,
    }
    hit.candidates = found.into_candidates(db).await?;
    Ok(hit)
}

/// Variants found so far, in order, each with the first way it was found.
#[derive(Default)]
struct Found(Vec<(i64, &'static str)>);

impl Found {
    fn full(&self) -> bool {
        self.0.len() >= MAX_CANDIDATES
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    fn push(&mut self, id: i64, why: &'static str) {
        if !self.full() && !self.0.iter().any(|(v, _)| *v == id) {
            self.0.push((id, why));
        }
    }
    /// Variants of `bauteilvariante v` (joined with `bauteil b`) matching `cond`.
    async fn add(&mut self, db: &Db, cond: &str, params: Vec<Value>, why: &'static str) -> Result<()> {
        if self.full() {
            return Ok(());
        }
        let rows = db
            .query(
                &format!("SELECT v.ID FROM bauteilvariante v LEFT JOIN bauteil b ON b.ID = v.Bauteil_ID WHERE {cond} ORDER BY b.Bezeichnung, v.ID LIMIT {MAX_CANDIDATES}"),
                &params,
            )
            .await?;
        for r in rows {
            if let Some(id) = r.int("id") {
                self.push(id, why);
            }
        }
        Ok(())
    }
    /// Variants with the supplier order number `pn` (bauteiladr.BestellNr); an entry of the
    /// whole part stands for all its variants.
    async fn add_order_number(&mut self, db: &Db, pn: &str) -> Result<()> {
        let key = pn.trim().to_lowercase();
        if key.is_empty() {
            return Ok(());
        }
        self.add(
            db,
            "v.ID IN (SELECT a.BauteilVariante_ID FROM bauteiladr a WHERE LOWER(TRIM(a.BestellNr)) = ?) \
             OR v.Bauteil_ID IN (SELECT a.Bauteil_ID FROM bauteiladr a WHERE a.BauteilVariante_ID IS NULL AND LOWER(TRIM(a.BestellNr)) = ?)",
            vec![Value::Text(key.clone()), Value::Text(key)],
            "order_no",
        )
        .await
    }
    /// Variants with the manufacturer part number `mpn`: exact, then without dashes and
    /// spaces, then as the start of a longer number (packaging suffixes like `-TR`, `E4`).
    async fn add_mpn(&mut self, db: &Db, mpn: &str) -> Result<()> {
        let key = mpn.trim().to_lowercase();
        if key.is_empty() {
            return Ok(());
        }
        self.add(
            db,
            "LOWER(TRIM(v.ArtikelNr)) = ? OR LOWER(TRIM(v.ArtikelNr2)) = ?",
            vec![Value::Text(key.clone()), Value::Text(key.clone())],
            "mpn",
        )
        .await?;
        let squeezed: String = key.chars().filter(|c| !matches!(c, '-' | ' ' | '/' | '.')).collect();
        if self.is_empty() && squeezed.len() >= 4 {
            let norm = |col: &str| format!("REPLACE(REPLACE(REPLACE(REPLACE(LOWER({col}), '-', ''), ' ', ''), '/', ''), '.', '')");
            self.add(
                db,
                &format!("{} = ? OR {} = ?", norm("v.ArtikelNr"), norm("v.ArtikelNr2")),
                vec![Value::Text(squeezed.clone()), Value::Text(squeezed)],
                "mpn_squeezed",
            )
            .await?;
        }
        if self.is_empty() && key.len() >= 5 {
            let prefix = Value::Text(format!("{}%", escape_like(&key)));
            let e = like_escape(db);
            self.add(db, &format!("LOWER(v.ArtikelNr) LIKE ? {e} OR LOWER(v.ArtikelNr2) LIKE ? {e}"), vec![prefix.clone(), prefix], "mpn_prefix").await?;
        }
        // the label's number is longer than the stored one (packaging or revision suffix)
        let chars: Vec<char> = key.chars().collect();
        for cut in 1..=4 {
            if !self.is_empty() || chars.len() < cut + 5 {
                break;
            }
            let short: String = chars[..chars.len() - cut].iter().collect();
            let short = short.trim_end_matches(['-', '/', ' ', '.']).to_string();
            self.add(
                db,
                "LOWER(TRIM(v.ArtikelNr)) = ? OR LOWER(TRIM(v.ArtikelNr2)) = ?",
                vec![Value::Text(short.clone()), Value::Text(short)],
                "mpn_similar",
            )
            .await?;
        }
        Ok(())
    }
    /// Variants whose part is named like `name` (parts are often named by their number, e.g. NE555).
    async fn add_name(&mut self, db: &Db, name: &str) -> Result<()> {
        let key = name.trim().to_lowercase();
        if key.chars().count() < 3 {
            return Ok(());
        }
        self.add(db, "LOWER(TRIM(b.Bezeichnung)) = ? OR LOWER(TRIM(v.Bezeichnung)) = ?", vec![Value::Text(key.clone()), Value::Text(key.clone())], "name")
            .await?;
        if self.is_empty() && key.chars().count() >= 4 {
            // the scanned text is matched literally: no wildcards from it
            let part = Value::Text(format!("%{}%", escape_like(&key)));
            let e = like_escape(db);
            self.add(db, &format!("LOWER(b.Bezeichnung) LIKE ? {e} OR LOWER(v.Bezeichnung) LIKE ? {e}"), vec![part.clone(), part], "name_part").await?;
        }
        Ok(())
    }
    async fn add_barcode(&mut self, db: &Db, code: &str) -> Result<()> {
        let code = code.trim();
        if code.is_empty() {
            return Ok(());
        }
        self.add(db, "v.Barcode = ? OR v.EAN = ?", vec![Value::Text(code.into()), Value::Text(code.into())], "barcode").await
    }

    async fn into_candidates(self, db: &Db) -> Result<Vec<Candidate>> {
        if self.0.is_empty() {
            return Ok(vec![]);
        }
        let marks = vec!["?"; self.0.len()].join(", ");
        let ids: Vec<Value> = self.0.iter().map(|(id, _)| Value::Int(*id)).collect();
        let rows = variant_rows(db, &format!("v.ID IN ({marks})"), &ids).await?;
        let places = db
            .query(
                &format!(
                    "SELECT k.ID, k.BauteilVariante_ID, k.Kiste_ID, k.Lagernr, k.Menge, x.Bezeichnung AS kiste FROM bauteilkiste k \
                     LEFT JOIN kiste x ON x.ID = k.Kiste_ID WHERE k.BauteilVariante_ID IN ({marks}) ORDER BY x.Bezeichnung, k.Lagernr"
                ),
                &ids,
            )
            .await?;
        let mut out = Vec::new();
        for (id, why) in self.0 {
            let Some(v) = rows.iter().find(|r| r.int("id") == Some(id)) else { continue };
            out.push(Candidate {
                part_id: v.int("bauteil_id").unwrap_or(0),
                part: v.text("bauteil").unwrap_or_default(),
                variant_id: id,
                variant: v.text("bezeichnung").filter(|s| !s.trim().is_empty()),
                artikelnr: v.text("artikelnr").filter(|s| !s.trim().is_empty()),
                hersteller: v.text("hersteller").filter(|s| !s.trim().is_empty()),
                gehause: v.text("gehause").filter(|s| !s.trim().is_empty()),
                menge: v.float("menge").unwrap_or(0.0),
                places: places
                    .iter()
                    .filter(|p| p.int("bauteilvariante_id") == Some(id))
                    .map(|p| Place {
                        id: p.int("id").unwrap_or(0),
                        kiste_id: p.int("kiste_id"),
                        kiste: p.text("kiste"),
                        lagernr: p.text("lagernr").filter(|s| !s.trim().is_empty()),
                        menge: p.float("menge").unwrap_or(0.0),
                    })
                    .collect(),
                matched: why,
            });
        }
        Ok(out)
    }
}

/// `s` as a literal LIKE pattern: `\`, `%` and `_` escaped with `\` (see [`like_escape`]).
fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The ESCAPE clause for [`escape_like`]: MySQL reads a backslash in a string literal as
/// an escape itself, so it needs two.
fn like_escape(db: &Db) -> &'static str {
    if db.backend == crate::db::Backend::MySql {
        "ESCAPE '\\\\'"
    } else {
        "ESCAPE '\\'"
    }
}

async fn label_candidates(db: &Db, l: &Label, found: &mut Found) -> Result<()> {
    if let Some(pn) = &l.supplier_pn {
        found.add_order_number(db, pn).await?;
    }
    if let Some(mpn) = &l.mpn {
        found.add_mpn(db, mpn).await?;
        if found.is_empty() {
            found.add_name(db, mpn).await?;
        }
    }
    Ok(())
}

async fn plain_candidates(db: &Db, text: &str, found: &mut Found) -> Result<()> {
    found.add_barcode(db, text).await?;
    found.add_order_number(db, text).await?;
    if found.is_empty() {
        found.add_mpn(db, text).await?;
    }
    if found.is_empty() {
        found.add_name(db, text).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data;
    use rxing::{BarcodeFormat, Writer};

    /// Draws `text` as `format` with a quiet zone, `scale` pixels per module.
    fn draw(text: &str, format: BarcodeFormat, w: i32, h: i32) -> Gray {
        let m = rxing::MultiFormatWriter.encode(text, &format, w, h).unwrap();
        let (mw, mh) = (m.getWidth(), m.getHeight());
        // white border around it
        let pad = 40;
        let (gw, gh) = (mw + 2 * pad, mh + 2 * pad);
        let mut px = vec![255u8; (gw * gh) as usize];
        for y in 0..mh {
            for x in 0..mw {
                if m.get(x, y) {
                    px[((y + pad) * gw + x + pad) as usize] = 0;
                }
            }
        }
        Gray { w: gw, h: gh, px }
    }

    fn to_png(g: &Gray) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut buf, g.w, g.h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut wr = enc.write_header().unwrap();
            let rgb: Vec<u8> = g.px.iter().flat_map(|&p| [p, p, p]).collect();
            wr.write_image_data(&rgb).unwrap();
        }
        buf
    }

    fn to_pgm(g: &Gray) -> Vec<u8> {
        let mut b = format!("P5\n# ElagER\n{} {}\n255\n", g.w, g.h).into_bytes();
        b.extend_from_slice(&g.px);
        b
    }

    #[test]
    fn reads_qr_datamatrix_code128() {
        for (text, fmt, w, h, name) in [
            ("EL-K22", BarcodeFormat::QR_CODE, 300, 300, "qrcode"),
            ("[)>\u{1e}06\u{1d}P296-1395-5-ND\u{1d}1PSN74HC00N\u{1d}Q25\u{1e}\u{04}", BarcodeFormat::DATA_MATRIX, 300, 300, "datamatrix"),
            ("EL-V1234", BarcodeFormat::CODE_128, 600, 160, "code 128"),
        ] {
            let g = draw(text, fmt, w, h);
            let codes = decode(&load_image(&to_png(&g)).unwrap());
            assert_eq!(codes, vec![Code { format: name.into(), text: text.into() }], "{name}");
            let codes = decode(&load_image(&to_pgm(&g)).unwrap());
            assert_eq!(codes.len(), 1, "{name} pgm");
        }
    }

    fn fixture(name: &str) -> Gray {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/qr").join(name);
        load_image(&std::fs::read(p).unwrap()).unwrap()
    }

    /// A deadline that does not end a test's read (debug builds are slow).
    fn far() -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_secs(120)
    }

    /// A deadline already past: only the first plain pass runs, the ladder not at all.
    #[test]
    fn ladder_stops_at_the_deadline() {
        let g = fixture("qr-lcsc-ws2812s-kantenfilter.jpg");
        assert!(decode_thorough(&g, std::time::Instant::now()).is_empty());
        // a sharp code reads in the first pass even then
        let sharp = draw("EL-K22", BarcodeFormat::QR_CODE, 300, 300);
        assert_eq!(texts(&decode_thorough(&sharp, std::time::Instant::now())), ["EL-K22"]);
    }

    /// One thorough read at a time; a second is refused as busy (429), not queued.
    #[test]
    fn one_thorough_read_at_a_time() {
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let first = try_permit(&sem).unwrap();
        let e = try_permit(&sem).unwrap_err();
        assert!(matches!(e.downcast_ref::<super::super::DomainError>(), Some(super::super::DomainError::Busy(m)) if m.contains("beschäftigt")), "{e}");
        drop(first);
        drop(try_permit(&sem).unwrap());
        assert!(THOROUGH.available_permits() <= 1);
    }

    /// JPEGs larger than 2400 × 2400 are refused before decoding.
    #[test]
    fn refuses_huge_jpeg() {
        // SOF0 header of a 3000 × 3000 grey JPEG is enough to be refused
        let mut j = vec![0xFF, 0xD8];
        j.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00]);
        j.extend_from_slice(&[1u8; 64]);
        j.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x0B, 0xB8, 0x0B, 0xB8, 0x01, 0x01, 0x11, 0x00]);
        j.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x14, 0x00, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        j.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0xFF, 0xD9]);
        let e = load_image(&j).unwrap_err().to_string();
        assert!(e.contains("zu groß") || e.contains("nicht unterstützt"), "{e}");
    }

    const LCSC_WS2812S: &str = "{pbn:PICK2506210121,on:WM2506210141,pc:C114584,pm:WS2812S,qty:10,mc:,cc:1,pdi:163352065,hp:null,wc:ZH}";

    fn texts(codes: &[Code]) -> Vec<&str> {
        codes.iter().map(|c| c.text.as_str()).collect()
    }

    /// A blurry USB microscope frame (800 × 600 JPEG, warm tint) of an LCSC bag label, the
    /// QR code touching the bottom edge (no quiet zone).
    #[test]
    fn reads_lcsc_label_from_microscope_frame() {
        let g = fixture("qr-lcsc-ws2812s.jpg");
        assert_eq!((g.w, g.h), (800, 600));
        let codes = decode_thorough(&g, far());
        assert_eq!(texts(&codes), [LCSC_WS2812S]);
        assert_eq!(codes[0].format, "qrcode");
    }

    /// The same label with the GUI's edge filter on ("SW, Kanten"): the plain pass reads
    /// nothing, the ladder (doubled, thresholded, quiet zone) does.
    #[test]
    fn reads_edge_filtered_frame_through_the_ladder() {
        let g = fixture("qr-lcsc-ws2812s-kantenfilter.jpg");
        assert!(decode(&g).is_empty());
        assert_eq!(texts(&decode_thorough(&g, far())), [LCSC_WS2812S]);
    }

    #[test]
    fn refuses_bad_pictures() {
        assert!(load_image(&[0xff, 0xd8, 0xff, 0xe0]).unwrap_err().to_string().contains("JPEG"));
        assert!(load_image(b"GIF89a").is_err());
        assert!(load_image(b"P5\n10 10\n255\n").unwrap_err().to_string().contains("unvollständig"));
        assert!(load_image(b"P5\n99999 1\n255\n").is_err());
        assert!(load_image(b"P5\n2 1\n65535\n\0\0\0\0").is_err());
        let g = load_image(b"P5 2 1 15 \x00\x0f").unwrap();
        assert_eq!(g.px, vec![0, 255]);
        // the magic number needs whitespace after it
        assert!(load_image(b"P52 1 255\n\x00\x0f").is_err());
        // each side allowed, but too many pixels in all: refused before anything is allocated
        assert!(load_image(b"P5\n8000 8000\n255\n").unwrap_err().to_string().contains("insgesamt"));
        // a tiny PNG claiming 8000 × 8000 pixels is refused from its header
        let mut png_head = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_head, 8000, 8000);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut wr = enc.write_header().unwrap();
            // the start of the picture data: the header has been read when it comes
            wr.write_chunk(png::chunk::IDAT, &[0x78, 0x9c]).unwrap();
            std::mem::forget(wr);
        }
        assert!(load_image(&png_head).unwrap_err().to_string().contains("insgesamt"));
        // a PNG cut short after its header
        let mut short = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut short, 100, 100);
            enc.set_color(png::ColorType::Grayscale);
            let mut wr = enc.write_header().unwrap();
            wr.write_chunk(png::chunk::IDAT, &[0x78, 0x9c]).unwrap();
            std::mem::forget(wr);
        }
        assert!(load_image(&short).is_err());
        // an empty picture has no codes
        assert!(decode(&Gray { w: 64, h: 64, px: vec![255; 64 * 64] }).is_empty());
    }

    #[tokio::test]
    async fn resolves_codes_in_the_inventory() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::test_db(dir.path()).await;
        let mut tx = db.begin("t").await.unwrap();
        let shop = crate::db::crud::insert(&mut tx, "adr", &data! {"bezeichnung" => "DigiKey"}).await.unwrap();
        let k = crate::db::crud::insert(&mut tx, "kiste", &data! {"bezeichnung" => "Kiste 22", "lagerort" => "Regal A"}).await.unwrap();
        let p = crate::db::crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "74HC00"}).await.unwrap();
        let v = crate::db::crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => p, "bezeichnung" => "DIP-14", "artikelnr" => "SN74HC00N"})
            .await
            .unwrap();
        let p2 = crate::db::crud::insert(&mut tx, "bauteil", &data! {"tree_typ_id" => 0, "bezeichnung" => "NE555"}).await.unwrap();
        let v2 =
            crate::db::crud::insert(&mut tx, "bauteilvariante", &data! {"bauteil_id" => p2, "bezeichnung" => "SO-8", "ean" => "4016138112238"}).await.unwrap();
        crate::db::crud::insert(&mut tx, "bauteiladr", &data! {"bauteil_id" => p2, "adr_id" => shop, "bestellnr" => "296-NE555-ND"}).await.unwrap();
        crate::db::crud::insert(
            &mut tx,
            "bauteilkiste",
            &data! {"bauteil_id" => p, "bauteilvariante_id" => v, "kiste_id" => k, "lagernr" => "07", "menge" => 12},
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let r = resolve(&db, Code { format: "code 128".into(), text: format!("EL-V{v}") }).await.unwrap();
        assert_eq!(r.candidates.len(), 1);
        let c = &r.candidates[0];
        assert_eq!((c.part.as_str(), c.matched, c.menge), ("74HC00", "kanban", 12.0));
        assert_eq!((c.places[0].kiste.as_deref(), c.places[0].lagernr.as_deref()), (Some("Kiste 22"), Some("07")));

        let r = resolve(&db, Code { format: "qrcode".into(), text: format!("EL-K{k}") }).await.unwrap();
        assert_eq!(r.box_.as_ref().map(|b| b.bezeichnung.as_str()), Some("Kiste 22"));

        // DigiKey label: manufacturer number (with a packaging suffix) finds the variant
        let r = resolve(&db, Code { format: "datamatrix".into(), text: "[)>\u{1e}06\u{1d}P296-X-ND\u{1d}1PSN74HC00NE4\u{1d}Q25\u{1e}\u{04}".into() })
            .await
            .unwrap();
        assert!(matches!(&r.meaning, Meaning::Label(l) if l.quantity == Some(25.0)));
        assert_eq!(r.candidates.iter().map(|c| (c.variant_id, c.matched)).collect::<Vec<_>>(), vec![(v, "mpn_similar")]);
        let r = resolve(&db, Code { format: "datamatrix".into(), text: "[)>\u{1e}06\u{1d}1Psn74-hc00n\u{1d}Q5\u{1e}\u{04}".into() }).await.unwrap();
        assert_eq!(r.candidates.iter().map(|c| (c.variant_id, c.matched)).collect::<Vec<_>>(), vec![(v, "mpn_squeezed")]);
        // order number of the part (no variant) stands for its variants
        let r = resolve(&db, Code { format: "datamatrix".into(), text: "[)>\u{1e}06\u{1d}P296-ne555-ND\u{1d}1PXYZ\u{1d}Q5\u{1e}\u{04}".into() }).await.unwrap();
        assert_eq!(r.candidates.iter().map(|c| (c.variant_id, c.matched)).collect::<Vec<_>>(), vec![(v2, "order_no")]);
        // EAN of a bag, then a part name
        let r = resolve(&db, Code { format: "ean 13".into(), text: "4016138112238".into() }).await.unwrap();
        assert_eq!(r.candidates[0].variant_id, v2);
        assert!(r.candidates[0].places.is_empty());
        let r = resolve(&db, Code { format: "code 128".into(), text: "ne555".into() }).await.unwrap();
        assert_eq!(r.candidates.iter().map(|c| (c.variant_id, c.matched)).collect::<Vec<_>>(), vec![(v2, "name")]);
        // LIKE wildcards in the scanned text match only themselves
        assert!(resolve(&db, Code { format: "code 128".into(), text: "%%%%%".into() }).await.unwrap().candidates.is_empty());
        assert!(resolve(&db, Code { format: "code 128".into(), text: "____".into() }).await.unwrap().candidates.is_empty());
        assert!(resolve(&db, Code { format: "code 128".into(), text: "74H_".into() }).await.unwrap().candidates.is_empty());
        assert_eq!(escape_like("a%b_c\\d"), "a\\%b\\_c\\\\d");
        // nothing known: no candidates, the label still read
        let r = resolve(&db, Code { format: "qrcode".into(), text: "{pc:C99999,pm:UNKNOWN-PART,qty:10}".into() }).await.unwrap();
        assert!(r.candidates.is_empty());
        assert!(matches!(&r.meaning, Meaning::Label(l) if l.mpn.as_deref() == Some("UNKNOWN-PART")));
    }
}


