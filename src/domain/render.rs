// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Labels drawn on the server: box front, contents list, project, Kanban card
//! and compartment labels, rasterised at the printer's resolution as 1-bit
//! pages (threshold 50 %). The width of a page is the printable width across
//! the tape (dots), its height runs along the tape. What the preview shows is
//! exactly what the printer gets.
//!
//! Text is set in DejaVu Sans (embedded), anti-aliased and then thresholded.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

static REGULAR: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans.ttf");
static BOLD: &[u8] = include_bytes!("../../assets/fonts/DejaVuSans-Bold.ttf");

fn fonts() -> &'static (FontRef<'static>, FontRef<'static>) {
    static F: OnceLock<(FontRef<'static>, FontRef<'static>)> = OnceLock::new();
    F.get_or_init(|| (FontRef::try_from_slice(REGULAR).expect("DejaVuSans.ttf"), FontRef::try_from_slice(BOLD).expect("DejaVuSans-Bold.ttf")))
}

pub fn mm(dots: f64, dpi: u32) -> f64 {
    dots * 25.4 / dpi as f64
}
pub fn dots(mm_: f64, dpi: u32) -> u32 {
    (mm_ * dpi as f64 / 25.4).round().max(0.0) as u32
}

// ---------------------------------------------------------------------------
// Canvas: coverage of black ink per dot (0 white … 1 black), anti-aliased
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Bold,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Baseline {
    Top,
    Middle,
    Alphabetic,
}

/// A rectangle (dots) left out of the thinning: drawn already at its printed
/// width (a barcode).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

pub struct Canvas {
    pub w: u32,
    pub h: u32,
    /// 0 white … 255 black
    ink: Vec<u8>,
    /// Ink colour of the next drawing: 1 black, 0 white
    color: f32,
    keep: Option<Rect>,
    warn: Option<&'static str>,
}

impl Canvas {
    pub fn new(w: u32, h: u32) -> Canvas {
        let (w, h) = (w.max(1), h.max(1));
        Canvas { w, h, ink: vec![0; (w * h) as usize], color: 1.0, keep: None, warn: None }
    }

    fn blend(&mut self, x: i64, y: i64, a: f32) {
        if a <= 0.0 || x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 {
            return;
        }
        let i = (y as u32 * self.w + x as u32) as usize;
        let a = a.min(1.0);
        let old = self.ink[i] as f32 / 255.0;
        self.ink[i] = ((old * (1.0 - a) + self.color * a) * 255.0).round() as u8;
    }

    /// Fills a rectangle; partly covered dots get their share (like a canvas).
    pub fn fill_rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let (x1, y1) = (x + w, y + h);
        let (cx0, cy0) = (x.floor().max(0.0) as i64, y.floor().max(0.0) as i64);
        let (cx1, cy1) = ((x1.ceil() as i64).min(self.w as i64), (y1.ceil() as i64).min(self.h as i64));
        for py in cy0..cy1 {
            let fy = ((py + 1) as f64).min(y1) - (py as f64).max(y);
            if fy <= 0.0 {
                continue;
            }
            for px in cx0..cx1 {
                let fx = ((px + 1) as f64).min(x1) - (px as f64).max(x);
                if fx > 0.0 {
                    self.blend(px, py, (fx * fy) as f32);
                }
            }
        }
    }

    /// The outline of a rectangle, the line centred on its edge (like a canvas).
    pub fn stroke_rect(&mut self, x: f64, y: f64, w: f64, h: f64, lw: f64) {
        let o = lw / 2.0;
        self.fill_rect(x - o, y - o, w + lw, lw);
        self.fill_rect(x - o, y + h - o, w + lw, lw);
        self.fill_rect(x - o, y + o, lw, h - lw);
        self.fill_rect(x + w - o, y + o, lw, h - lw);
    }

    /// A straight line of width `lw`, only inside the clip rectangle.
    fn line_clipped(&mut self, (ax, ay): (f64, f64), (bx, by): (f64, f64), lw: f64, clip: (f64, f64, f64, f64)) {
        let (cx, cy, cw, ch) = clip;
        let x0 = (ax.min(bx) - lw).max(cx).floor().max(0.0) as i64;
        let x1 = ((ax.max(bx) + lw).min(cx + cw).ceil() as i64).min(self.w as i64);
        let y0 = (ay.min(by) - lw).max(cy).floor().max(0.0) as i64;
        let y1 = ((ay.max(by) + lw).min(cy + ch).ceil() as i64).min(self.h as i64);
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = dx * dx + dy * dy;
        for py in y0..y1 {
            for px in x0..x1 {
                let (qx, qy) = (px as f64 + 0.5, py as f64 + 0.5);
                if qx < cx || qy < cy || qx > cx + cw || qy > cy + ch {
                    continue;
                }
                let t = if len2 > 0.0 { (((qx - ax) * dx + (qy - ay) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let d = ((qx - ax - t * dx).powi(2) + (qy - ay - t * dy).powi(2)).sqrt();
                let a = (lw / 2.0 - d + 0.5).clamp(0.0, 1.0);
                self.blend(px, py, a as f32);
            }
        }
    }

    // ---- text

    fn font(weight: Weight) -> &'static FontRef<'static> {
        let f = fonts();
        if weight == Weight::Bold { &f.1 } else { &f.0 }
    }

    /// The scale at which the font's em is `px` dots (a canvas' font size).
    fn scale(font: &FontRef<'static>, px: f64) -> PxScale {
        let upem = font.units_per_em().unwrap_or(2048.0);
        PxScale::from((px as f32) * font.height_unscaled() / upem)
    }

    pub fn measure(text: &str, weight: Weight, px: f64) -> f64 {
        let font = Self::font(weight);
        let sf = font.as_scaled(Self::scale(font, px));
        let mut w = 0.0f32;
        let mut prev = None;
        for c in text.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                w += sf.kern(p, id);
            }
            w += sf.h_advance(id);
            prev = Some(id);
        }
        w as f64
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&mut self, text: &str, weight: Weight, px: f64, x: f64, y: f64, align: Align, baseline: Baseline) {
        if text.is_empty() || px <= 0.0 {
            return;
        }
        let font = Self::font(weight);
        let scale = Self::scale(font, px);
        let sf = font.as_scaled(scale);
        // the em square's top lies ascent/(ascent − descent) of an em above the
        // baseline (as browsers place textBaseline top/middle)
        let asc = font.ascent_unscaled() as f64;
        let desc = font.descent_unscaled() as f64;
        let em_top = asc / (asc - desc) * px;
        let base = match baseline {
            Baseline::Alphabetic => y,
            Baseline::Top => y + em_top,
            Baseline::Middle => y + em_top - px / 2.0,
        };
        let width = Self::measure(text, weight, px);
        let mut pen = match align {
            Align::Left => x,
            Align::Center => x - width / 2.0,
        } as f32;
        let mut prev = None;
        for c in text.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                pen += sf.kern(p, id);
            }
            let g = id.with_scale_and_position(scale, ab_glyph::point(pen, base as f32));
            if let Some(o) = font.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, cov| self.blend(b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64, cov));
            }
            pen += sf.h_advance(id);
            prev = Some(id);
        }
    }

    /// Black and white mask (threshold 50 %), with the barcode area and a warning.
    pub fn mask(&self) -> Mask {
        Mask { w: self.w, h: self.h, m: self.ink.iter().map(|&a| u8::from(a > 127)).collect(), keep: self.keep, warn: self.warn }
    }

    /// Copies `src` turned a quarter clockwise into this canvas at (x, y).
    fn blit_turned(&mut self, src: &Canvas, x: u32, y: u32) {
        // source (u, v) lands at (x + src.h − 1 − v, y + u)
        for v in 0..src.h {
            for u in 0..src.w {
                let a = src.ink[(v * src.w + u) as usize];
                let (px, py) = (x + src.h - 1 - v, y + u);
                if px < self.w && py < self.h {
                    self.ink[(py * self.w + px) as usize] = a;
                }
            }
        }
    }
}

/// Largest font size at which every line fits `max_w`, capped at `max_px`.
fn fit_size(lines: &[&str], weight: Weight, max_w: f64, max_px: f64) -> f64 {
    let top = max_px.floor();
    let fits = |px: f64| lines.iter().all(|l| Canvas::measure(l, weight, px) <= max_w);
    if top <= 6.0 || fits(top) {
        return top;
    }
    // 6 px is the floor even if the text does not fit there; `hi` never fits
    let (mut lo, mut hi) = (6.0, top);
    while hi - lo > 1.0 {
        let mid = ((lo + hi) / 2.0).floor();
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

struct Item<'a> {
    text: &'a str,
    weight: Weight,
    rel: f64,
}

/// Text lines centred in a box, each with its own weight and relative size.
/// Returns the sizes drawn (of the non-empty lines).
fn centred(cv: &mut Canvas, items: &[Item], x: f64, y: f64, w: f64, h: f64) -> Vec<f64> {
    let used: Vec<&Item> = items.iter().filter(|i| !i.text.trim().is_empty()).collect();
    if used.is_empty() {
        return Vec::new();
    }
    let total: f64 = used.iter().map(|i| i.rel).sum();
    // first a size from the height, then shrink each line to the width
    let unit = h * 0.82 / total;
    let mut sizes: Vec<f64> = used.iter().map(|i| fit_size(&[i.text.trim()], i.weight, w, (unit * i.rel * 0.86).floor())).collect();
    // the lines below the first stay smaller than it, in their proportion
    // the bold lines of the first's size (a title broken into lines) share one
    // size, before the smaller lines are capped by it
    let title = |k: usize| used[k].rel == used[0].rel && used[k].weight == Weight::Bold && used[0].weight == Weight::Bold;
    let lead = (0..sizes.len()).filter(|&k| title(k)).map(|k| sizes[k]).fold(f64::MAX, f64::min);
    for k in 0..sizes.len() {
        if title(k) {
            sizes[k] = lead;
        }
    }
    for k in 1..sizes.len() {
        sizes[k] = sizes[k].min((sizes[0] * used[k].rel / used[0].rel).floor());
    }
    let heights: Vec<f64> = sizes.iter().map(|s| s * 1.18).collect();
    let mut cy = y + (h - heights.iter().sum::<f64>()) / 2.0;
    for (k, i) in used.iter().enumerate() {
        cv.text(i.text.trim(), i.weight, sizes[k], x + w / 2.0, cy + heights[k] / 2.0, Align::Center, Baseline::Middle);
        cy += heights[k];
    }
    sizes
}

// ---------------------------------------------------------------------------
// Layouts
// ---------------------------------------------------------------------------

/// Modules of the QR code of `text` (row by row, true = dark) and its width in modules.
pub fn qr(text: &str) -> Result<(Vec<bool>, usize)> {
    // level M: a scratched or smudged label still reads
    let c = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).map_err(|e| anyhow!("QR-Code: {e}"))?;
    let n = c.width();
    Ok((c.to_colors().into_iter().map(|m| m == qrcode::Color::Dark).collect(), n))
}

/// `text` broken at spaces into `k` lines whose widest one is as narrow as possible.
fn balanced_lines(text: &str, k: usize, weight: Weight) -> Vec<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    if k <= 1 || words.len() <= 1 {
        return vec![words.join(" ")];
    }
    let k = k.min(words.len());
    // widest line (at 100 px) for every way to cut the words into k lines; few
    // words on a label, so trying them all is cheap (capped against long texts)
    let width = |a: usize, b: usize| Canvas::measure(&words[a..b].join(" "), weight, 100.0);
    let mut best: Option<(f64, Vec<usize>)> = None;
    let mut cuts = vec![0usize; k - 1];
    fn walk(i: usize, from: usize, n: usize, cuts: &mut Vec<usize>, f: &mut dyn FnMut(&[usize])) {
        if i == cuts.len() {
            f(cuts);
            return;
        }
        for c in from..n - (cuts.len() - i) + 1 {
            cuts[i] = c;
            walk(i + 1, c + 1, n, cuts, f);
        }
    }
    if words.len() <= 24 {
        walk(0, 1, words.len(), &mut cuts, &mut |cs: &[usize]| {
            let mut edges = vec![0];
            edges.extend_from_slice(cs);
            edges.push(words.len());
            let wmax = edges.windows(2).map(|e| width(e[0], e[1])).fold(0.0, f64::max);
            if best.as_ref().is_none_or(|(b, _)| wmax < *b) {
                best = Some((wmax, cs.to_vec()));
            }
        });
    }
    let Some((_, cs)) = best else { return vec![words.join(" ")] };
    let mut edges = vec![0];
    edges.extend_from_slice(&cs);
    edges.push(words.len());
    edges.windows(2).map(|e| words[e[0]..e[1]].join(" ")).collect()
}

/// Frame and QR code of a box or project label: with `code` the QR code stands
/// at the left, as high as the label allows (at most half its width), in a
/// single frame; without it the double frame. `plain_pad`: the padding without
/// a frame. Returns the padding and the left edge of the text.
fn frame_and_code(cv: &mut Canvas, dpi: u32, code: &str, frame: bool, spread: u32, plain_pad: f64) -> Result<(f64, f64)> {
    let (w, h) = (cv.w as f64, cv.h as f64);
    let u = dpi as f64 / 300.0;
    // the QR code reaches up to the frame: its quiet zone is the white inside it
    let edge = if frame { 13.0 * u } else { 10.0 * u };
    // the printer thickens dark modules by `spread` dots on each side: they are
    // drawn narrower by as much, a light module keeps at least 3 dots
    let s = spread as i64;
    let narrow = 2 * s;
    let qr_code = match code {
        "" => None,
        c => {
            let (mods, n) = qr(c)?;
            // square with a quiet zone of 2 modules, at most half the width
            let side = (h - 2.0 * edge).min((w - 2.0 * edge) / 2.0);
            let total = n as i64 + 4;
            let mw = (side / total as f64).floor() as i64;
            if mw < 3.max((3.0 * u).round() as i64) + narrow {
                // a module below 3 dots does not scan: no code (e.g. on a narrow
                // tape), the text keeps the room
                cv.warn = Some("qr");
                None
            } else {
                Some((mods, n, total, mw))
            }
        }
    };
    let mut pad = plain_pad;
    if frame {
        if qr_code.is_none() {
            pad = double_frame(cv, u);
        } else {
            cv.stroke_rect(7.0 * u, 7.0 * u, w - 14.0 * u, h - 14.0 * u, 6.0 * u);
            pad = 24.0 * u;
        }
    }
    let mut x = pad;
    if let Some((mods, n, total, mw)) = qr_code {
        let qs = (total * mw) as f64;
        let (qx, qy) = (edge.round(), (edge + (h - 2.0 * edge - qs) / 2.0).round());
        for r in 0..n {
            for c in 0..n {
                if mods[r * n + c] {
                    let (mx, my) = (qx + ((c as i64 + 2) * mw + s) as f64, qy + ((r as i64 + 2) * mw + s) as f64);
                    cv.fill_rect(mx, my, (mw - narrow) as f64, (mw - narrow) as f64);
                }
            }
        }
        // thinning would cut the modules down to skeletons: the code is left out
        // of it (its modules are already drawn narrower by the spread)
        let (kx, ky) = (qx.max(0.0), qy.max(0.0));
        let (kx1, ky1) = ((qx + qs).min(w), (qy + qs).min(h));
        if kx1 > kx && ky1 > ky {
            cv.keep = Some(Rect { x: kx as u32, y: ky as u32, w: (kx1 - kx) as u32, h: (ky1 - ky) as u32 });
        }
        // the code's own quiet zone (2 modules) already separates it from the text
        x = qx + qs;
    }
    Ok((pad, x))
}

/// Box front label: title (bold, broken into up to three lines where that makes
/// it larger) and an optional small line, in a double frame. With `code` a QR
/// code stands before the text, as high as the label allows, in a single frame.
pub fn draw_box(cv: &mut Canvas, dpi: u32, title: &str, subtitle: &str, code: &str, frame: bool, spread: u32) -> Result<()> {
    let (w, h) = (cv.w as f64, cv.h as f64);
    let u = dpi as f64 / 300.0;
    let (pad, x) = frame_and_code(cv, dpi, code, frame, spread, 10.0 * u)?;
    let (tw, th) = (w - pad - x, h - 2.0 * pad);
    // the number of title lines that gives the largest type
    let sub = if subtitle.trim().is_empty() { 0.0 } else { 0.5 };
    let size = |lines: &[String]| {
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        fit_size(&refs, Weight::Bold, tw, (th * 0.82 / (lines.len() as f64 + sub) * 0.86).floor())
    };
    let fits = |ls: &[String], px: f64| ls.iter().all(|l| Canvas::measure(l, Weight::Bold, px) <= tw);
    let manual = manual_lines(title);
    let lines = if manual.len() > 1 { manual } else { (1..=3)
        .map(|k| balanced_lines(title, k, Weight::Bold))
        .fold(None::<(f64, bool, Vec<String>)>, |best, ls| {
            let px = size(&ls);
            let ok = fits(&ls, px);
            match best {
                // another line only for clearly larger type, or where the fewer lines
                // do not fit even at the smallest size
                Some((b, bok, _)) if (px <= b * 1.08 && bok) || (!ok && bok) => best,
                _ => Some((px, ok, ls)),
            }
        })
        .map(|(_, _, ls)| ls)
        .unwrap_or_default() };
    let mut items: Vec<Item> = lines.iter().map(|l| Item { text: l, weight: Weight::Bold, rel: 1.0 }).collect();
    items.push(Item { text: subtitle, weight: Weight::Regular, rel: 0.5 });
    centred(cv, &items, x, pad, tw, th);
    Ok(())
}

/// Lines of a text broken by hand (line feeds, Shift+Enter in the print
/// dialog), trimmed, empty ones left out.
/// At most [`MAX_LINES`]: further lines join the last one (the type would
/// shrink to a few dots otherwise).
const MAX_LINES: usize = 4;
fn manual_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.split(['\n', '\r']).map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    if lines.len() > MAX_LINES {
        let rest = lines.split_off(MAX_LINES - 1).join(" ");
        lines.push(rest);
    }
    lines
}

/// Double frame (strong outer, fine inner line) where the label has room for
/// it, else the single outer frame. Returns the padding for the content.
fn double_frame(cv: &mut Canvas, u: f64) -> f64 {
    let (w, h) = (cv.w as f64, cv.h as f64);
    cv.stroke_rect(7.0 * u, 7.0 * u, w - 14.0 * u, h - 14.0 * u, 6.0 * u);
    // the inner frame needs about 70 dots (at 300 dpi) of text height left inside
    if h.min(w) >= 140.0 * u {
        cv.stroke_rect(20.0 * u, 20.0 * u, w - 40.0 * u, h - 40.0 * u, 2.5 * u);
        34.0 * u
    } else {
        24.0 * u
    }
}

/// Project label: name (bold, lines broken by hand kept), an extra line, the
/// version and the storage location (each smaller line only when set). The
/// frame is the double frame of the box label; with `code` (`EL-P<project>`)
/// a QR code stands before the text as on the box label.
#[allow(clippy::too_many_arguments)]
pub fn draw_project(cv: &mut Canvas, dpi: u32, name: &str, subtitle: &str, version: &str, lagerort: &str, code: &str, frame: bool, spread: u32) -> Result<()> {
    let (w, h) = (cv.w as f64, cv.h as f64);
    let u = dpi as f64 / 300.0;
    let (pad, x) = frame_and_code(cv, dpi, code, frame, spread, 14.0 * u)?;
    let lines = manual_lines(name);
    let mut items: Vec<Item> = lines.iter().map(|l| Item { text: l, weight: Weight::Bold, rel: 1.0 }).collect();
    items.push(Item { text: subtitle, weight: Weight::Regular, rel: 0.55 });
    items.push(Item { text: version, weight: Weight::Regular, rel: 0.55 });
    items.push(Item { text: lagerort, weight: Weight::Regular, rel: 0.5 });
    centred(cv, &items, x, pad, w - pad - x, h - 2.0 * pad);
    Ok(())
}

/// One cell of a contents list. With `col`/`row` (1-based) and `w`/`h` (span)
/// it follows the box's compartment grid; `blocked` cells are hatched.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct Cell {
    #[serde(default, deserialize_with = "text_or_number")]
    pub nr: String,
    #[serde(default, deserialize_with = "text_or_number")]
    pub text: String,
    #[serde(default, deserialize_with = "lenient_u32")]
    pub col: u32,
    #[serde(default, deserialize_with = "lenient_u32")]
    pub row: u32,
    #[serde(default, deserialize_with = "lenient_u32")]
    pub w: u32,
    #[serde(default, deserialize_with = "lenient_u32")]
    pub h: u32,
    #[serde(default, deserialize_with = "lenient_bool")]
    pub blocked: bool,
}

/// A text that may come as null (empty), a number or a boolean (written out).
fn text_or_number<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<String, D::Error> {
    Ok(text_of(serde_json::Value::deserialize(d)?))
}

fn text_of(v: serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s,
        serde_json::Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// A count that may come as null (0), a text or a fraction.
fn lenient_u32<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<u32, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n.as_f64().map_or(0, |f| f.clamp(0.0, u32::MAX as f64) as u32),
        serde_json::Value::String(s) => s.trim().parse::<f64>().map_or(0, |f| f.clamp(0.0, u32::MAX as f64) as u32),
        _ => 0,
    })
}

/// A count that may be left out or null: then `default`.
fn count_or(v: serde_json::Value, default: u32) -> u32 {
    match v {
        serde_json::Value::Number(n) => n.as_f64().map_or(default, |f| f.clamp(0.0, u32::MAX as f64) as u32),
        serde_json::Value::String(s) => s.trim().parse::<f64>().map_or(default, |f| f.clamp(0.0, u32::MAX as f64) as u32),
        _ => default,
    }
}
fn cols_or_two<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<u32, D::Error> {
    Ok(count_or(serde_json::Value::deserialize(d)?, two()))
}
fn rows_or_four<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<u32, D::Error> {
    Ok(count_or(serde_json::Value::deserialize(d)?, four()))
}

/// A size in mm as number or text ("30", "12,5"); null or junk: unset.
fn lenient_mm<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<f64>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().replace(',', ".").parse().ok(),
        _ => None,
    }
    .filter(|f: &f64| f.is_finite()))
}

/// A switch that may also be left unset (null).
fn lenient_opt_bool<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<bool>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => None,
        serde_json::Value::Bool(b) => Some(b),
        serde_json::Value::Number(n) => Some(n.as_f64().is_some_and(|f| f != 0.0)),
        serde_json::Value::String(s) => Some(matches!(s.trim(), "1" | "true" | "ja")),
        _ => None,
    })
}

/// A text that may be left unset (null).
fn lenient_opt_text<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<String>, D::Error> {
    Ok(Some(text_of(serde_json::Value::deserialize(d)?)).filter(|s| !s.is_empty()))
}

fn lenient_bool<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<bool, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Bool(b) => b,
        serde_json::Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        serde_json::Value::String(s) => matches!(s.trim(), "1" | "true" | "ja"),
        _ => false,
    })
}

/// Contents list for the lid: cols × rows cells, each with its number and text.
pub fn draw_contents(cv: &mut Canvas, dpi: u32, title: &str, cols: u32, rows: u32, cells: &[Cell], outline: bool) {
    let (w, h) = (cv.w as f64, cv.h as f64);
    let u = dpi as f64 / 300.0;
    let (cols, rows) = (cols.max(1), rows.max(1));
    let m = 6.0 * u;
    let mut top = m;
    if !title.trim().is_empty() {
        let th = (60.0 * u).min(h * 0.14);
        centred(cv, &[Item { text: title, weight: Weight::Bold, rel: 1.0 }], m, m, w - 2.0 * m, th);
        top += th;
    }
    let cw = (w - 2.0 * m) / cols as f64;
    let ch = (h - top - m) / rows as f64;
    let lw = (2.0 * u).max(1.0);
    if outline {
        cv.stroke_rect(m, top, w - 2.0 * m, h - top - m, lw);
    }
    let nr_h = (ch * 0.32).min(34.0 * u);
    // the cells laid out: by their own position, else row by row
    let placed = !cells.is_empty() && cells.iter().all(|c| c.col > 0 && c.row > 0);
    let units: Vec<Cell> = if placed {
        cells.iter().map(|c| Cell { w: c.w.max(1), h: c.h.max(1), ..c.clone() }).collect()
    } else {
        (0..cols * rows)
            .map(|i| Cell { col: i % cols + 1, row: i / cols + 1, w: 1, h: 1, ..cells.get(i as usize).cloned().unwrap_or_default() })
            .collect()
    };
    let words: Vec<Vec<&str>> = units.iter().map(|c| if c.blocked { vec![] } else { c.text.split_whitespace().collect() }).collect();
    let boxes: Vec<(f64, f64)> = units.iter().map(|c| (c.w as f64 * cw - 12.0 * u, c.h as f64 * ch - nr_h - 10.0 * u)).collect();
    // wraps the words at size px; None if they do not fit the cell
    let wrap = |k: usize, px: f64| -> Option<Vec<String>> {
        let (bw, bh) = boxes[k];
        let mut lines: Vec<String> = Vec::new();
        let mut cur = String::new();
        for wd in &words[k] {
            let next = if cur.is_empty() { wd.to_string() } else { format!("{cur} {wd}") };
            if cur.is_empty() || Canvas::measure(&next, Weight::Regular, px) <= bw {
                cur = next;
            } else {
                lines.push(std::mem::replace(&mut cur, wd.to_string()));
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        let fits = lines.len() as f64 * px * 1.2 <= bh && lines.iter().all(|l| Canvas::measure(l, Weight::Regular, px) <= bw);
        fits.then_some(lines)
    };
    // one text size for all cells: the largest at which every cell fits
    let mut px = ((ch - nr_h - 10.0 * u) / 1.2).min(40.0 * u).floor();
    while px > 6.0 && (0..units.len()).any(|k| !words[k].is_empty() && wrap(k, px).is_none()) {
        px -= 1.0;
    }
    let nr_px = (nr_h * 0.8).floor();
    for (k, c) in units.iter().enumerate() {
        let x = m + (c.col - 1) as f64 * cw;
        let y = top + (c.row - 1) as f64 * ch;
        let (cwi, chi) = (c.w as f64 * cw, c.h as f64 * ch);
        if outline {
            cv.stroke_rect(x, y, cwi, chi, lw);
        }
        if c.blocked {
            // hatched behind its number: nothing goes in here
            let mut d = -chi;
            while d < cwi {
                cv.line_clipped((x + d, y + chi), (x + d + chi, y), lw, (x, y, cwi, chi));
                d += 14.0 * u;
            }
            if !c.nr.is_empty() && c.nr != "0" {
                let tw = Canvas::measure(&c.nr, Weight::Bold, nr_px);
                cv.color = 0.0;
                cv.fill_rect(x + 4.0 * u, y + 3.0 * u, tw + 4.0 * u, nr_px + 4.0 * u);
                cv.color = 1.0;
                cv.text(&c.nr, Weight::Bold, nr_px, x + 6.0 * u, y + 5.0 * u, Align::Left, Baseline::Top);
            }
            continue;
        }
        cv.text(&c.nr, Weight::Bold, nr_px, x + 6.0 * u, y + 5.0 * u, Align::Left, Baseline::Top);
        if words[k].is_empty() {
            continue;
        }
        let lines = wrap(k, px).unwrap_or_else(|| vec![words[k].join(" ")]);
        for (i, l) in lines.iter().enumerate() {
            cv.text(l, Weight::Regular, px, x + 6.0 * u, y + nr_h + 6.0 * u + i as f64 * px * 1.2, Align::Left, Baseline::Top);
        }
    }
}

/// One compartment label at (x, y), w × h dots: the number inverted (white on a
/// black block over the full height, left), its contents beside it (up to
/// three lines, as large as fits), the cut line around it with `outline`.
#[allow(clippy::too_many_arguments)]
pub fn draw_fach(cv: &mut Canvas, x: f64, y: f64, w: f64, h: f64, dpi: u32, nr: &str, text: &str, outline: bool) {
    let u = dpi as f64 / 300.0;
    let lw = if outline { (2.0 * u).max(1.0) } else { 0.0 };
    if outline {
        cv.stroke_rect(x + lw / 2.0, y + lw / 2.0, w - lw, h - lw, lw);
    }
    let pad = (if outline { 6.0 } else { 3.0 } * u).max(2.0);
    let ih = h - 2.0 * pad;
    let mut left = x + pad;
    let n = nr.trim();
    if !n.is_empty() {
        // the block fills the field's height, a narrow white gap inside the
        // outline keeps the cut line visible between neighbouring fields
        let gap = if outline { (5.0 * u).round().max(2.0) } else { 0.0 };
        let bx = x + lw + gap;
        let by = y + lw + gap;
        let bh = h - 2.0 * (lw + gap);
        // a third smaller than the block would allow: an orientation, the contents need the room
        let px = fit_size(&[n], Weight::Bold, w * 0.17, (bh * 0.47).floor());
        let bw = (Canvas::measure(n, Weight::Bold, px) + 2.0 * (4.0 * u).max(3.0)).ceil();
        cv.fill_rect(bx, by, bw, bh);
        cv.color = 0.0;
        cv.text(n, Weight::Bold, px, bx + bw / 2.0, y + h / 2.0, Align::Center, Baseline::Middle);
        cv.color = 1.0;
        left = bx + bw + pad;
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let tw = x + w - pad - left;
    if words.is_empty() || tw < 4.0 {
        return;
    }
    // one, two or three lines: the split that allows the largest text
    let caps = [0.62, 0.44, 0.29];
    let all = words.join(" ");
    let mut px = fit_size(&[&all], Weight::Regular, tw, (ih * caps[0]).floor());
    let mut lines = vec![all];
    for parts in 2..=words.len().min(3) {
        // many words: only the split with lines of about equal length
        let cands = if words.len() > 12 { vec![balanced(&words, parts)] } else { splits(&words, 0, parts) };
        for cand in cands {
            let refs: Vec<&str> = cand.iter().map(String::as_str).collect();
            let p = fit_size(&refs, Weight::Regular, tw, (ih * caps[parts - 1]).floor());
            if p > px {
                px = p;
                lines = cand;
            }
        }
    }
    let lh = px * 1.15;
    let mid = (lines.len() as f64 - 1.0) / 2.0;
    for (k, l) in lines.iter().enumerate() {
        cv.text(l, Weight::Regular, px, left, y + h / 2.0 + (k as f64 - mid) * lh, Align::Left, Baseline::Middle);
    }
}

/// `words` split into `parts` lines of about the same number of characters.
fn balanced(words: &[&str], parts: usize) -> Vec<String> {
    let total: usize = words.iter().map(|w| w.chars().count() + 1).sum();
    let mut out = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut acc = 0;
    for (i, w) in words.iter().enumerate() {
        cur.push(w);
        acc += w.chars().count() + 1;
        let left = words.len() - i - 1;
        if out.len() + 1 < parts && acc * parts >= total * (out.len() + 1) && left >= parts - out.len() - 1 {
            out.push(cur.join(" "));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        out.push(cur.join(" "));
    }
    out
}

/// All ways to split `words[from..]` into `parts` lines.
fn splits(words: &[&str], from: usize, parts: usize) -> Vec<Vec<String>> {
    if parts == 1 {
        return vec![vec![words[from..].join(" ")]];
    }
    let mut out = Vec::new();
    for k in from + 1..=words.len() + 1 - parts {
        for rest in splits(words, k, parts - 1) {
            let mut v = vec![words[from..k].join(" ")];
            v.extend(rest);
            out.push(v);
        }
    }
    out
}

/// Where a compartment label sits in the pages (for picking in the preview).
#[derive(Debug, Clone, Serialize)]
pub struct At {
    pub page: usize,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The pages of a compartment label job in display orientation (PT pages run
/// along the tape). PT and die-cut media: one label per page. Endless QL: the
/// fields as a grid to cut out (`turn`: fields across the tape, text turned),
/// pages of at most `page_len` dots (300 mm on tape, the printable height on a
/// sheet). Die-cut with `turn`: the field along the label, text turned.
#[allow(clippy::too_many_arguments)]
pub fn fach_pages(cells: &[Cell], across: u32, dpi: u32, pt: bool, die_length: Option<u32>, fw: f64, fh: f64, turn: bool, outline: bool, page_len: u32) -> Result<(Vec<Canvas>, Vec<At>)> {
    let mut pages = Vec::new();
    let mut at = Vec::new();
    let fw_d = dots(fw, dpi);
    let fh_d = dots(fh, dpi);
    let too_big = |area: u64| {
        if area > MAX_AREA {
            Err(anyhow!("Zu viele oder zu große Fachetiketten für einen Auftrag ({} Megapixel, höchstens {}) – bitte aufteilen", area / 1_000_000, MAX_AREA / 1_000_000))
        } else {
            Ok(())
        }
    };
    if pt || die_length.is_some() {
        let dl = die_length.unwrap_or(0);
        // PT: the field is the finished label, the printer's feed margins are
        // part of it (cut to cut = fw); die-cut: the label, the field centred in it
        let pt_w = pt_print_len(true, fw_d);
        let page = if pt { pt_w as u64 * across as u64 } else { across as u64 * dl as u64 };
        too_big(page * cells.len() as u64)?;
        for (i, c) in cells.iter().enumerate() {
            let pw = if pt { pt_w } else { across };
            let ph = if pt { across } else { dl };
            if turn && !pt {
                // die-cut, turned: the field lies along the label, its text turned
                let tw = fw_d.min(dl).max(1);
                let th = fh_d.min(across).max(1);
                let mut sub = Canvas::new(tw, th);
                draw_fach(&mut sub, 0.0, 0.0, tw as f64, th as f64, dpi, &c.nr, &c.text, outline);
                let mut cv = Canvas::new(pw, ph);
                let x = (pw - th) / 2;
                let y = (ph - tw) / 2;
                cv.blit_turned(&sub, x, y);
                pages.push(cv);
                at.push(At { page: i, x, y, w: th, h: tw });
                continue;
            }
            let w = if pt { pt_w } else { fw_d.min(across) };
            let h = if pt { across } else { fh_d.min(dl) };
            let mut cv = Canvas::new(pw, ph);
            let x = (pw - w.min(pw)) / 2;
            let y = (ph - h.min(ph)) / 2;
            draw_fach(&mut cv, x as f64, y as f64, w as f64, h as f64, dpi, &c.nr, &c.text, outline);
            pages.push(cv);
            at.push(At { page: i, x, y, w, h });
        }
        return Ok((pages, at));
    }
    let cell_a = across.min(if turn { fh_d } else { fw_d }).max(1);
    let cell_l = (if turn { fw_d } else { fh_d }).max(1);
    let cols = (across / cell_a).max(1);
    let per_page = (cols * (page_len / cell_l).max(1)) as usize;
    let x0 = across.saturating_sub(cols * cell_a) / 2;
    too_big(cells.chunks(per_page).map(|part| across as u64 * dots(13.0, dpi).max((part.len() as u32).div_ceil(cols) * cell_l) as u64).sum())?;
    for part in cells.chunks(per_page) {
        let rows = (part.len() as u32).div_ceil(cols);
        let mut cv = Canvas::new(across, dots(13.0, dpi).max(rows * cell_l));
        for (k, c) in part.iter().enumerate() {
            let k = k as u32;
            let x = x0 + (k % cols) * cell_a;
            let y = (k / cols) * cell_l;
            if turn {
                let mut sub = Canvas::new(cell_l, cell_a);
                draw_fach(&mut sub, 0.0, 0.0, cell_l as f64, cell_a as f64, dpi, &c.nr, &c.text, outline);
                cv.blit_turned(&sub, x, y);
            } else {
                draw_fach(&mut cv, x as f64, y as f64, cell_a as f64, cell_l as f64, dpi, &c.nr, &c.text, outline);
            }
            at.push(At { page: pages.len(), x, y, w: cell_a, h: cell_l });
        }
        pages.push(cv);
    }
    Ok((pages, at))
}

// ---- Kanban card: one card per variant, 8 pt lines and a Code 128

/// Code 128 symbols 0–106 as 11 modules (bar = 1); 106 is the stop (13 modules).
const C128: [&str; 107] = [
    "11011001100", "11001101100", "11001100110", "10010011000", "10010001100", "10001001100", "10011001000", "10011000100", "10001100100", "11001001000",
    "11001000100", "11000100100", "10110011100", "10011011100", "10011001110", "10111001100", "10011101100", "10011100110", "11001110010", "11001011100",
    "11001001110", "11011100100", "11001110100", "11101101110", "11101001100", "11100101100", "11100100110", "11101100100", "11100110100", "11100110010",
    "11011011000", "11011000110", "11000110110", "10100011000", "10001011000", "10001000110", "10110001000", "10001101000", "10001100010", "11010001000",
    "11000101000", "11000100010", "10110111000", "10110001110", "10001101110", "10111011000", "10111000110", "10001110110", "11101110110", "11010001110",
    "11000101110", "11011101000", "11011100010", "11011101110", "11101011000", "11101000110", "11100010110", "11101101000", "11101100010", "11100011010",
    "11101111010", "11001000010", "11110001010", "10100110000", "10100001100", "10010110000", "10010000110", "10000101100", "10000100110", "10110010000",
    "10110000100", "10011010000", "10011000010", "10000110100", "10000110010", "11000010010", "11001010000", "11110111010", "11000010100", "10001111010",
    "10100111100", "10010111100", "10010011110", "10111100100", "10011110100", "10011110010", "11110100100", "11110010100", "11110010010", "11011011110",
    "11011110110", "11110110110", "10101111000", "10100011110", "10001011110", "10111101000", "10111100010", "11110101000", "11110100010", "10111011110",
    "10111101110", "11101011110", "11110101110", "11010000100", "11010010000", "11010011100", "1100011101011",
];

/// Modules (true = bar) of `text` in Code 128 set B (printable ASCII), with checksum.
pub fn code128(text: &str) -> Result<Vec<bool>> {
    let mut vals = Vec::new();
    for c in text.chars() {
        let v = c as u32;
        if !(32..=126).contains(&v) {
            return Err(anyhow!("Zeichen „{c}“ ist in Code 128 B nicht darstellbar"));
        }
        vals.push((v - 32) as usize);
    }
    let sum = vals.iter().enumerate().fold(104, |s, (i, v)| s + v * (i + 1));
    let mut syms = vec![104];
    syms.extend(&vals);
    syms.push(sum % 103);
    syms.push(106);
    Ok(syms.iter().flat_map(|&s| C128[s].bytes().map(|b| b == b'1')).collect())
}

/// Words of `text` wrapped to lines no wider than `max_w` (long words are cut).
fn wrap(text: &str, weight: Weight, px: f64, max_w: f64) -> Vec<String> {
    let fits = |s: &str| Canvas::measure(s, weight, px) <= max_w;
    let mut lines = Vec::new();
    for para in text.lines() {
        let mut line = String::new();
        for word in para.split_whitespace() {
            let next = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if fits(&next) {
                line = next;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            line = word.to_string();
            while !fits(&line) && line.chars().count() > 1 {
                let chars: Vec<char> = line.chars().collect();
                // the longest head that fits (at least one character)
                let k = longest(chars.len(), |k| fits(&chars[..k].iter().collect::<String>())).max(1);
                lines.push(chars[..k].iter().collect());
                line = chars[k..].iter().collect();
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
    }
    lines
}

/// `text` shortened with an ellipsis to fit `max_w`.
fn cut(text: &str, weight: Weight, px: f64, max_w: f64) -> String {
    if Canvas::measure(text, weight, px) <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let k = longest(chars.len(), |k| Canvas::measure(&format!("{}…", chars[..k].iter().collect::<String>()), weight, px) <= max_w).max(1);
    format!("{}…", chars[..k].iter().collect::<String>())
}

/// The largest k in 0..n for which `ok(k)` holds (ok grows false with k), by
/// halving: text widths grow with every character.
fn longest(n: usize, ok: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if ok(mid) { lo = mid } else { hi = mid - 1 }
    }
    lo
}

/// A line of a Kanban card: label, value and the short label used on the card.
#[derive(Debug, Clone, Serialize)]
pub struct KanbanRow(pub String, pub String, pub Option<String>);

impl<'de> Deserialize<'de> for KanbanRow {
    /// [label, value, short?]: values may be numbers or null (an AI writes
    /// quantities as numbers)
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let v = Vec::<serde_json::Value>::deserialize(d)?;
        if v.len() < 2 || v.len() > 3 {
            return Err(serde::de::Error::custom("Kanban-Zeile: [Beschriftung, Wert] oder [Beschriftung, Wert, Kurzform]"));
        }
        let mut it = v.into_iter().map(text_of);
        let (l, val) = (it.next().unwrap_or_default(), it.next().unwrap_or_default());
        Ok(KanbanRow(l, val, it.next().filter(|s| !s.is_empty())))
    }
}

/// The text of a card from `top` down to `bottom` in a column `max_w` wide at `x`:
/// the title (bold, sized to the card), then label: value lines in 8 pt, then the
/// note wrapped into what room is left. Sets the warning "barcode" when not even
/// the title fits. Returns whether everything was drawn whole.
#[allow(clippy::too_many_arguments)]
fn card_text(cv: &mut Canvas, dpi: u32, x: f64, top: f64, max_w: f64, bottom: f64, title: &str, rows: &[KanbanRow], note: &str) -> bool {
    let h = cv.h as f64;
    let u = dpi as f64 / 300.0;
    let pt = |n: f64| (n * dpi as f64 / 72.0).round();
    let small = pt(8.0);
    let lh = (small * 1.2).round();
    let mut y = top;
    let mut whole = true;
    if !title.is_empty() {
        let big = fit_size(&[title], Weight::Bold, max_w, pt(if mm(h, dpi) < 40.0 { 9.0 } else { 11.0 }));
        if y + big <= bottom {
            cv.text(&cut(title, Weight::Bold, big, max_w), Weight::Bold, big, x, y, Align::Left, Baseline::Top);
            y += (big * 1.25).round();
        } else {
            cv.warn = Some("barcode");
            whole = false;
        }
    }
    let room = |y: f64| y + lh <= bottom;
    // labels in a column as wide as the widest one
    let used: Vec<(&str, &str)> =
        rows.iter().filter(|r| !r.1.trim().is_empty()).map(|r| (r.2.as_deref().filter(|s| !s.is_empty()).unwrap_or(&r.0), r.1.trim())).collect();
    let lw = used.iter().map(|(l, _)| Canvas::measure(l, Weight::Bold, small)).fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.max(b))));
    let lw = lw.map_or(0.0, |m| m + (8.0 * u).round());
    // a value too long for its line goes on in the next ones (up to three),
    // never cut off while there is room: order numbers have to stay whole
    for (l, v) in used {
        if !room(y) {
            whole = false;
            break;
        }
        cv.text(l, Weight::Bold, small, x, y, Align::Left, Baseline::Top);
        let lines = wrap(v, Weight::Regular, small, max_w - lw);
        whole &= lines.len() <= 3;
        for (i, line) in lines.iter().take(3).enumerate() {
            if i > 0 && !room(y) {
                whole = false;
                continue;
            }
            let more = (i == 2 && lines.len() > 3) || (i + 1 < lines.len() && y + 2.0 * lh > bottom);
            whole &= !more;
            let shown = if more { cut(&format!("{line} …"), Weight::Regular, small, max_w - lw) } else { line.clone() };
            cv.text(&shown, Weight::Regular, small, x + lw, y, Align::Left, Baseline::Top);
            y += lh;
        }
    }
    if !note.trim().is_empty() {
        let lines = wrap(note, Weight::Regular, small, max_w);
        // a little gap before the note where it does not cost its first line
        let gap = (lh * 0.25).round();
        if room(y + gap) {
            y += gap;
        }
        for (i, line) in lines.iter().enumerate() {
            if !room(y) {
                whole = false;
                continue;
            }
            let last = i + 1 < lines.len() && y + 2.0 * lh > bottom;
            whole &= !last;
            let shown = if last { cut(&format!("{line} …"), Weight::Regular, small, max_w) } else { line.clone() };
            cv.text(&shown, Weight::Regular, small, x, y, Align::Left, Baseline::Top);
            y += lh;
        }
    }
    whole
}

/// Kanban card of a variant: part (bold), then label: value lines in 8 pt, the
/// note wrapped into what room is left, and at the bottom the Code 128 of
/// `code` with the code in plain text. `spread`: dots the printer adds to every
/// stroke. Sets the barcode as the area not to be thinned, and the warning
/// "barcode" when card and code do not fit together.
#[allow(clippy::too_many_arguments)]
pub fn draw_kanban(cv: &mut Canvas, dpi: u32, title: &str, rows: &[KanbanRow], note: &str, code: &str, outline: bool, spread: u32) -> Result<()> {
    let (w, h) = (cv.w as f64, cv.h as f64);
    let u = dpi as f64 / 300.0;
    let pt = |n: f64| (n * dpi as f64 / 72.0).round();
    let mut pad = (12.0 * u).round();
    if outline {
        cv.stroke_rect(5.0 * u, 5.0 * u, w - 10.0 * u, h - 10.0 * u, (3.0 * u).round().max(2.0));
        pad = (20.0 * u).round();
    }
    let x = pad;
    let max_w = w - 2.0 * pad;

    // the barcode first: it has to fit, the text takes the rest. The printer
    // thickens every stroke by `spread` dots on pale media; the bars are drawn
    // narrower by as much (and left out of the thinning), so bars and gaps come
    // out at their width. A module needs room for that.
    let mut bottom = h - pad;
    if !code.is_empty() {
        let mods = code128(code)?;
        let quiet = 10i64;
        let s = spread as i64;
        // a module at least twice the spread wide, else the gaps print shut
        let min_mw = (2 * s).max(1);
        let fit_mw = (max_w / (mods.len() as i64 + 2 * quiet) as f64).floor() as i64;
        // full compensation needs 2 × spread + 1 where it fits
        let pref = (4.0 * u).round() as i64;
        let mw = min_mw.max(pref.max(if fit_mw > 2 * s { 2 * s + 1 } else { min_mw }).min(fit_mw));
        let bw = mods.len() as i64 * mw;
        // scanners want a quiet zone of 10 modules; 6 still read reliably
        if (bw + 2 * 6 * mw) as f64 > max_w {
            cv.warn = Some("barcode");
        }
        // narrower by what the printer adds, but at least one dot stays
        let narrow = (2 * s).min(mw - 1).max(0);
        let lft = narrow / 2;
        let bx = (x + (max_w - bw as f64) / 2.0).round();
        let text_h = pt(7.0);
        // 5–8 mm high: a small card keeps room for its lines
        let bar_h = ((mm(h, dpi) * 0.2).clamp(5.0, 8.0) * dpi as f64 / 25.4).round();
        let y_text = bottom;
        cv.text(code, Weight::Regular, text_h, bx + bw as f64 / 2.0, y_text, Align::Center, Baseline::Alphabetic);
        let y_bar = y_text - text_h - (3.0 * u).round() - bar_h;
        let mut i = 0;
        while i < mods.len() {
            let mut k = i;
            while k < mods.len() && mods[k] == mods[i] {
                k += 1;
            }
            if mods[i] {
                cv.fill_rect(bx + (i as i64 * mw + lft) as f64, y_bar, ((k - i) as i64 * mw - narrow) as f64, bar_h);
            }
            i = k;
        }
        // the bars' area clamped to the card: they must not be thinned again
        let (kx, ky) = (bx.max(0.0), y_bar.max(0.0));
        let (kx1, ky1) = ((bx + bw as f64).min(w), (y_bar + bar_h).min(h));
        if kx1 > kx && ky1 > ky {
            cv.keep = Some(Rect { x: kx as u32, y: ky as u32, w: (kx1 - kx) as u32, h: (ky1 - ky) as u32 });
        }
        bottom = y_bar - (6.0 * u).round();
    }

    card_text(cv, dpi, x, pad, max_w, bottom, title, rows, note);
    Ok(())
}

/// Label of a bag in the reserve store: the QR code of `code` (`EL-R<place>`) at
/// the left, at most 18 mm and a third of the width, the part (bold), label: value
/// lines and the hint (`note`) beside it, as on a Kanban card. A label too low for
/// a readable code is printed without it (warning "qr").
///
/// The rows come by priority (the first ones matter most). Where not all fit,
/// the short hint (`note_short`) replaces the hint, then rows are left out from
/// the end (at least two stay) so that the hint stays whole; whatever is still
/// cut or left out sets the warning "text" ("qr_text" with the code left out as
/// well). Returns how much was drawn whole (higher is more, see [`ReserveFit`]).
#[allow(clippy::too_many_arguments)]
pub fn draw_reserve(cv: &mut Canvas, dpi: u32, title: &str, rows: &[KanbanRow], note: &str, note_short: &str, code: &str, outline: bool, spread: u32) -> Result<ReserveFit> {
    let (w, h) = (cv.w as f64, cv.h as f64);
    let u = dpi as f64 / 300.0;
    let mut pad = (12.0 * u).round();
    if outline {
        cv.stroke_rect(5.0 * u, 5.0 * u, w - 10.0 * u, h - 10.0 * u, (3.0 * u).round().max(2.0));
        pad = (20.0 * u).round();
    }
    let mut x = pad;
    if !code.is_empty() {
        let (mods, n) = qr(code)?;
        let s = spread as i64;
        let narrow = 2 * s;
        // the quiet zone of 2 modules lies inside the frame's padding where it can
        let edge = (pad - 4.0 * u).max(2.0 * u);
        let side = (h - 2.0 * edge).min(w / 3.0).min(18.0 * dpi as f64 / 25.4);
        let total = n as i64 + 4;
        let mw = (side / total as f64).floor() as i64;
        if mw < 3.max((3.0 * u).round() as i64) + narrow {
            cv.warn = Some("qr");
        } else {
            let qs = (total * mw) as f64;
            let (qx, qy) = (edge.round(), ((h - qs) / 2.0).round());
            for r in 0..n {
                for c in 0..n {
                    if mods[r * n + c] {
                        let (mx, my) = (qx + ((c as i64 + 2) * mw + s) as f64, qy + ((r as i64 + 2) * mw + s) as f64);
                        cv.fill_rect(mx, my, (mw - narrow) as f64, (mw - narrow) as f64);
                    }
                }
            }
            let (kx, ky) = (qx.max(0.0), qy.max(0.0));
            let (kx1, ky1) = ((qx + qs).min(w), (qy + qs).min(h));
            if kx1 > kx && ky1 > ky {
                cv.keep = Some(Rect { x: kx as u32, y: ky as u32, w: (kx1 - kx) as u32, h: (ky1 - ky) as u32 });
            }
            x = qx + qs;
        }
    }
    let max_w = (w - pad - x).max(1.0);
    let short = if note_short.trim().is_empty() { note } else { note_short };
    // (rows, hint) from everything down to the fewest rows with the short hint
    let mut tries: Vec<(usize, &str)> = vec![(rows.len(), note)];
    if short != note {
        tries.push((rows.len(), short));
    }
    tries.extend((rows.len().min(2)..rows.len()).rev().map(|k| (k, short)));
    let fits = |k: usize, n: &str| {
        let mut scratch = Canvas::new(cv.w, cv.h);
        card_text(&mut scratch, dpi, x, pad, max_w, h - pad, title, &rows[..k], n)
    };
    let (k, n, fit) = match tries.iter().position(|&(k, n)| fits(k, n)) {
        Some(i) => {
            let (k, n) = tries[i];
            (k, n, ReserveFit { score: 2 * k + usize::from(n == note) + 1, whole: k == rows.len() })
        }
        None => {
            let &(k, n) = tries.last().unwrap_or(&(rows.len(), note));
            (k, n, ReserveFit { score: 0, whole: false })
        }
    };
    card_text(cv, dpi, x, pad, max_w, h - pad, title, &rows[..k], n);
    let whole = fit.whole;
    if !whole {
        cv.warn = match cv.warn {
            None => Some("text"),
            Some("qr") => Some("qr_text"),
            w => w,
        };
    }
    Ok(fit)
}

/// How much of a reserve label was drawn: `whole` all rows and a hint (the short
/// one will do); `score` grows with the rows kept and the long hint (0: not even
/// two rows with a hint fit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReserveFit {
    pub score: usize,
    pub whole: bool,
}

// ---------------------------------------------------------------------------
// 1-bit masks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Mask {
    pub w: u32,
    pub h: u32,
    /// m[y * w + x] = 1 for black
    pub m: Vec<u8>,
    pub keep: Option<Rect>,
    pub warn: Option<&'static str>,
}

impl Mask {
    /// Strokes thickened by r dots on every side, as the server does for the medium.
    pub fn dilate(&self, r: u32) -> Mask {
        if r == 0 {
            return self.clone();
        }
        let (w, h, r) = (self.w as usize, self.h as usize, r as usize);
        let mut across = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                if self.m[y * w + x] != 0 {
                    for xx in x.saturating_sub(r)..=(x + r).min(w - 1) {
                        across[y * w + xx] = 1;
                    }
                }
            }
        }
        let mut out = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                if across[y * w + x] != 0 {
                    for yy in y.saturating_sub(r)..=(y + r).min(h - 1) {
                        out[yy * w + x] = 1;
                    }
                }
            }
        }
        Mask { m: out, ..self.clone() }
    }

    /// The counterpart to dilate: r layers taken off every stroke (Zhang-Suen
    /// thinning, r rounds), so that the printer's thickening brings the design
    /// back to its drawn weight. Unlike a plain erosion it never removes a
    /// stroke: thin lines and small text keep a core of one dot.
    pub fn thin(&self, r: u32) -> Mask {
        let (w, h) = (self.w as i64, self.h as i64);
        let mut a = self.m.clone();
        let keep = self.keep;
        let kept = |x: i64, y: i64| keep.is_some_and(|k| x >= k.x as i64 && x < (k.x + k.w) as i64 && y >= k.y as i64 && y < (k.y + k.h) as i64);
        for _ in 0..r {
            for pass in 0..2 {
                let mut del = Vec::new();
                {
                    let at = |x: i64, y: i64| if x < 0 || y < 0 || x >= w || y >= h { 0 } else { a[(y * w + x) as usize] };
                    for y in 0..h {
                        for x in 0..w {
                            if a[(y * w + x) as usize] == 0 || kept(x, y) {
                                continue;
                            }
                            // neighbours P2..P9 clockwise from the top
                            let n = [at(x, y - 1), at(x + 1, y - 1), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1), at(x - 1, y + 1), at(x - 1, y), at(x - 1, y - 1)];
                            let b: u8 = n.iter().sum();
                            if !(2..=6).contains(&b) {
                                continue;
                            }
                            let t = (0..8).filter(|&k| n[k] == 0 && n[(k + 1) % 8] == 1).count();
                            if t != 1 {
                                continue;
                            }
                            let (p2, p4, p6, p8) = (n[0], n[2], n[4], n[6]);
                            let stop = if pass == 0 { p2 * p4 * p6 != 0 || p4 * p6 * p8 != 0 } else { p2 * p4 * p8 != 0 || p2 * p6 * p8 != 0 };
                            if !stop {
                                del.push((y * w + x) as usize);
                            }
                        }
                    }
                }
                for i in del {
                    a[i] = 0;
                }
            }
        }
        Mask { m: a, ..self.clone() }
    }

    /// Turned a quarter clockwise (PT: drawn along the tape, printed across the head).
    pub fn rotate(&self) -> Mask {
        let (w, h) = (self.w as usize, self.h as usize);
        let mut out = vec![0u8; w * h];
        // source (x, y) lands at (h − 1 − y, x) in the h × w result
        for y in 0..h {
            for x in 0..w {
                out[x * h + (h - 1 - y)] = self.m[y * w + x];
            }
        }
        Mask { w: self.h, h: self.w, m: out, keep: None, warn: self.warn }
    }

    /// Turned by 180°.
    pub fn turn(&self) -> Mask {
        let mut m = self.m.clone();
        m.reverse();
        Mask { w: self.w, h: self.h, m, keep: None, warn: self.warn }
    }

    /// Packed 1-bit rows (MSB first, 1 = black), as the printer module takes them.
    pub fn bits(&self) -> Vec<u8> {
        let (w, h) = (self.w as usize, self.h as usize);
        let rb = w.div_ceil(8);
        let mut out = vec![0u8; rb * h];
        for y in 0..h {
            for x in 0..w {
                if self.m[y * w + x] != 0 {
                    out[y * rb + (x >> 3)] |= 0x80 >> (x & 7);
                }
            }
        }
        out
    }

    /// A black-and-white PNG (for the preview).
    pub fn png(&self) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut buf, self.w, self.h);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::One);
            let mut wr = enc.write_header()?;
            // PNG: 1 = white in grayscale, so the rows inverted
            let data: Vec<u8> = self.bits().iter().map(|b| !b).collect();
            wr.write_image_data(&data)?;
        }
        Ok(buf)
    }
}

// ---------------------------------------------------------------------------
// A label job: what to draw, laid out for a medium
// ---------------------------------------------------------------------------

/// What a label shows; `art` names the layout.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "art", rename_all = "lowercase")]
pub enum Layout {
    Kiste {
        #[serde(default, deserialize_with = "text_or_number")]
        title: String,
        #[serde(default, deserialize_with = "text_or_number")]
        subtitle: String,
        /// QR code content (e.g. `EL-K<box>`), empty = none
        #[serde(default, deserialize_with = "text_or_number")]
        code: String,
    },
    Inhalt {
        #[serde(default, deserialize_with = "text_or_number")]
        title: String,
        #[serde(default = "two", deserialize_with = "cols_or_two")]
        cols: u32,
        #[serde(default = "four", deserialize_with = "rows_or_four")]
        rows: u32,
        #[serde(default)]
        cells: Vec<Cell>,
    },
    Projekt {
        #[serde(default, deserialize_with = "text_or_number")]
        name: String,
        #[serde(default, deserialize_with = "text_or_number")]
        subtitle: String,
        #[serde(default, deserialize_with = "text_or_number")]
        version: String,
        /// Storage location line („Lagerort: Kiste 12 Fach 3“), empty = none
        #[serde(default, deserialize_with = "text_or_number")]
        lagerort: String,
        /// QR code content (e.g. `EL-P<project>`), empty = none
        #[serde(default, deserialize_with = "text_or_number")]
        code: String,
    },
    Kanban {
        #[serde(default, deserialize_with = "text_or_number")]
        title: String,
        #[serde(default)]
        rows: Vec<KanbanRow>,
        #[serde(default, deserialize_with = "text_or_number")]
        note: String,
        #[serde(default, deserialize_with = "text_or_number")]
        code: String,
    },
    /// Label of a bag in the reserve store (see `domain::reserve`): like a Kanban
    /// card, with the QR code `EL-R<reserve place>` instead of the barcode
    Reserve {
        #[serde(default, deserialize_with = "text_or_number")]
        title: String,
        /// by priority: rows at the end are left out first where the label is small
        #[serde(default)]
        rows: Vec<KanbanRow>,
        #[serde(default, deserialize_with = "text_or_number")]
        note: String,
        /// the hint where `note` does not fit (narrow tape)
        #[serde(default, deserialize_with = "text_or_number")]
        note_short: String,
        #[serde(default, deserialize_with = "text_or_number")]
        code: String,
    },
    Fach {
        cells: Vec<Cell>,
        /// Field width and height (mm)
        #[serde(default, deserialize_with = "lenient_mm")]
        fw: Option<f64>,
        #[serde(default, deserialize_with = "lenient_mm")]
        fh: Option<f64>,
        /// Endless QL: fields across the tape, text turned
        #[serde(default, deserialize_with = "lenient_bool")]
        turn: bool,
    },
}

/// Columns and rows of a contents list at most
pub const MAX_GRID: u32 = 50;
/// Dots of all pages of one job together at most: about 7 m of 62 mm tape or
/// 250 die-cut 62 × 29 mm labels at 300 dpi (a few bytes per dot while drawing)
const MAX_AREA: u64 = 60_000_000;
/// Labels of one job at most
pub const MAX_LABELS: usize = 500;
/// Characters of a text on a label at most
const MAX_TEXT: usize = 300;

fn two() -> u32 {
    2
}
fn four() -> u32 {
    4
}

/// Compartment labels: one per physical drawer. Halves of a split drawer
/// ("43v", "43h", as older browser tabs still send them) become one cell with
/// the plain number at the place of the first one; so does the whole drawer
/// "43" asked for together with a half. Their texts are joined once each
/// ("ESP 8266 ESP32" twice stays one). A lone half is named by its drawer as well.
pub fn merge_halves(cells: &mut Vec<Cell>) {
    /// The drawer a cell's number names (leading zeros dropped) and whether it is a half.
    fn drawer_of(nr: &str) -> Option<(String, bool)> {
        let t = nr.trim();
        let (base, half) = match t.strip_suffix(['v', 'V', 'h', 'H']) {
            Some(b) => (b.trim_end(), true),
            None => (t, false),
        };
        if base.is_empty() || !base.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let key = base.trim_start_matches('0');
        Some((if key.is_empty() { "0".to_string() } else { key.to_string() }, half))
    }
    if !cells.iter().any(|c| drawer_of(&c.nr).is_some_and(|(_, half)| half)) {
        return;
    }
    let mut out: Vec<Cell> = Vec::with_capacity(cells.len());
    // drawer number → index in out of the cell made for it
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for c in cells.drain(..) {
        let Some((key, half)) = drawer_of(&c.nr) else {
            out.push(c);
            continue;
        };
        let text = c.text.trim().to_string();
        match seen.get(&key) {
            Some(&i) => {
                let t = &mut out[i].text;
                if !text.is_empty() && !t.split(" / ").any(|p| p == text) {
                    *t = if t.is_empty() { text } else { format!("{t} / {text}") };
                }
            }
            None => {
                seen.insert(key, out.len());
                // a half is named by its drawer; a whole drawer keeps its number as given
                let nr = if half { c.nr.trim()[..c.nr.trim().len() - 1].trim_end().to_string() } else { c.nr.trim().to_string() };
                out.push(Cell { nr, text, ..c });
            }
        }
    }
    *cells = out;
}

impl Layout {
    /// Refuses what would take unbounded time or memory to draw, and shortens
    /// texts to what a label can show.
    pub fn bounded(&mut self) -> Result<()> {
        fn clip(s: &mut String, max: usize) {
            if s.chars().count() > max {
                *s = s.chars().take(max).collect();
            }
        }
        match self {
            Layout::Kiste { title, subtitle, code } => {
                clip(title, 200);
                clip(subtitle, 200);
                if code.chars().count() > 80 {
                    return Err(anyhow!("QR-Code: höchstens 80 Zeichen"));
                }
            }
            Layout::Projekt { name, subtitle, version, lagerort, code } => {
                clip(name, 200);
                clip(subtitle, 200);
                clip(version, 100);
                clip(lagerort, 100);
                if code.chars().count() > 80 {
                    return Err(anyhow!("QR-Code: höchstens 80 Zeichen"));
                }
            }
            Layout::Inhalt { title, cols, rows, cells } => {
                if *cols == 0 || *rows == 0 || *cols > MAX_GRID || *rows > MAX_GRID {
                    return Err(anyhow!("Inhaltsliste: Spalten und Zeilen zwischen 1 und {MAX_GRID}"));
                }
                if cells.len() > (MAX_GRID * MAX_GRID) as usize {
                    return Err(anyhow!("Inhaltsliste: höchstens {} Fächer", MAX_GRID * MAX_GRID));
                }
                clip(title, 200);
                for c in cells.iter_mut() {
                    clip(&mut c.nr, 10);
                    clip(&mut c.text, MAX_TEXT);
                    // a span reaching past the grid is cut at its edge
                    c.col = c.col.min(*cols);
                    c.row = c.row.min(*rows);
                    c.w = c.w.min(*cols + 1 - c.col.max(1));
                    c.h = c.h.min(*rows + 1 - c.row.max(1));
                }
            }
            Layout::Kanban { title, rows, note, code } => {
                if rows.len() > 30 {
                    return Err(anyhow!("Kanban-Karte: höchstens 30 Zeilen"));
                }
                clip(title, 200);
                clip(note, 1000);
                if code.chars().count() > 80 {
                    return Err(anyhow!("Barcode: höchstens 80 Zeichen"));
                }
                for r in rows.iter_mut() {
                    clip(&mut r.0, 40);
                    clip(&mut r.1, MAX_TEXT);
                    if let Some(s) = r.2.as_mut() {
                        clip(s, 20);
                    }
                }
            }
            Layout::Reserve { title, rows, note, note_short, code } => {
                if rows.len() > 30 {
                    return Err(anyhow!("Reserve-Etikett: höchstens 30 Zeilen"));
                }
                clip(title, 200);
                clip(note, 1000);
                clip(note_short, 200);
                if code.chars().count() > 80 {
                    return Err(anyhow!("QR-Code: höchstens 80 Zeichen"));
                }
                for r in rows.iter_mut() {
                    clip(&mut r.0, 40);
                    clip(&mut r.1, MAX_TEXT);
                    if let Some(s) = r.2.as_mut() {
                        clip(s, 20);
                    }
                }
            }
            Layout::Fach { cells, .. } => {
                merge_halves(cells);
                if cells.len() > MAX_LABELS {
                    return Err(anyhow!("Höchstens {MAX_LABELS} Fachetiketten in einem Auftrag"));
                }
                for c in cells.iter_mut() {
                    clip(&mut c.nr, 10);
                    clip(&mut c.text, MAX_TEXT);
                }
            }
        }
        Ok(())
    }

    pub fn art(&self) -> &'static str {
        match self {
            Layout::Kiste { .. } => "kiste",
            Layout::Inhalt { .. } => "inhalt",
            Layout::Projekt { .. } => "projekt",
            Layout::Kanban { .. } => "kanban",
            Layout::Reserve { .. } => "reserve",
            Layout::Fach { .. } => "fach",
        }
    }
}

/// A label to draw: the layout, frame, the length along the tape on endless
/// media and the orientation.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Job {
    #[serde(flatten)]
    pub layout: Layout,
    /// Cut line / frame (default: on, except for project labels)
    #[serde(default, deserialize_with = "lenient_opt_bool")]
    pub umriss: Option<bool>,
    /// Length along an endless tape (mm, 13–300)
    #[serde(default, deserialize_with = "lenient_mm")]
    pub laenge: Option<f64>,
    /// "quer" (text across the tape) or "laengs" (turned); default: a Kanban
    /// card lies with its long side level, the others across
    #[serde(default, deserialize_with = "lenient_opt_text")]
    pub ausrichtung: Option<String>,
    /// On a sheet of paper (office printer): the label's width and height in
    /// mm, e.g. the lid of a box; the height falls back to `laenge`
    #[serde(default, deserialize_with = "lenient_mm")]
    pub breite: Option<f64>,
    #[serde(default, deserialize_with = "lenient_mm")]
    pub hoehe: Option<f64>,
}

/// Labels drawn at a time at most: a large job takes a few hundred MB while it
/// is drawn.
pub static DRAWING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// The series of a sheet of paper on an office printer (see crate::domain::sheet).
pub const SHEET: &str = "A4";

/// Where the label is printed: series, printable dots across, die-cut length, resolution.
#[derive(Debug, Clone, Copy)]
pub struct Geometry<'a> {
    pub serie: &'a str,
    pub dots: u32,
    pub length: Option<u32>,
    pub dpi: u32,
}

/// The drawn label: pages to send (thinned for the medium, PT turned across
/// the head), the preview (as the printer prints it) and where compartment
/// labels sit in the preview.
pub struct Rendered {
    pub send: Vec<Mask>,
    pub shown: Vec<Mask>,
    pub at: Vec<At>,
    pub warn: Option<&'static str>,
}

/// Default length (mm) of a label on endless tape.
pub fn default_length(layout: &Layout) -> f64 {
    match layout {
        Layout::Inhalt { rows, title, .. } => 12.0 * *rows as f64 + if title.trim().is_empty() { 0.0 } else { 6.0 },
        Layout::Projekt { .. } | Layout::Kanban { .. } => 30.0,
        // room for the QR code and five lines beside it
        Layout::Reserve { .. } => 40.0,
        // like a DK-11204 label: on a narrow tape it is drawn along it (on a wide
        // one see `default_length_across`)
        Layout::Kiste { .. } => 55.0,
        _ => 25.0,
    }
}

/// Default length (mm) on a tape (or sheet) `across` mm wide: a box label is
/// 55 mm long; where that fits across (62 mm tape) it lies across, 25 mm long.
pub fn default_length_across(layout: &Layout, across: f64) -> f64 {
    match layout {
        Layout::Kiste { .. } if across >= 55.0 => 25.0,
        l => default_length(l),
    }
}

/// Feed corrections a printer may carry (`elager_drucker.Vorschub`, percent of
/// the nominal tape length it really feeds); outside this range it is a typo.
pub const FEED_RANGE: std::ops::RangeInclusive<f64> = 90.0..=110.0;

/// The job as sent to a PT printer that feeds `vorschub` percent of the
/// nominal length: every length along the tape (cut to cut, margins included)
/// is stretched by 100/vorschub, so the label comes out as long as asked. Only
/// PT: there the length asked for is the finished label, on QL it is the print
/// without the printer's own margins, so a strip measured cut to cut would give
/// a wrong percentage. Clamped to what render accepts before stretching.
pub fn feed_corrected(job: &Job, vorschub: Option<f64>, pt: bool) -> Job {
    let mut job = job.clone();
    let Some(v) = vorschub.filter(|v| FEED_RANGE.contains(v) && *v != 100.0) else { return job };
    if !pt {
        return job;
    }
    let f = 100.0 / v;
    match &mut job.layout {
        // along the tape: the field's width
        Layout::Fach { fw, .. } => *fw = Some(fw.unwrap_or(27.0).clamp(5.0, 300.0) * f),
        layout => job.laenge = Some(job.laenge.unwrap_or_else(|| default_length(layout)).clamp(13.0, 300.0) * f),
    }
    job
}

/// Draws a label for a medium. `spread`: dots the printer thickens strokes by
/// on this medium (see printers::dense_print): the pages are sent thinner by as
/// much.
/// PT: the print data for a finished label of `len` dots (the feed margin before
/// and after it taken off, at least Brother's shortest print). Others: `len`.
fn pt_print_len(pt: bool, len: u32) -> u32 {
    use crate::domain::printers::raster::{PT_MARGIN, PT_MIN_DOTS};
    if pt { len.saturating_sub(2 * PT_MARGIN).max(PT_MIN_DOTS) } else { len }
}

pub fn render(job: &Job, g: Geometry, spread: u32) -> Result<Rendered> {
    if g.dots == 0 || g.dpi == 0 || g.dots > 4000 || g.dpi > 600 {
        return Err(anyhow!("Medium ohne gültige Druckfläche"));
    }
    let mut job = job.clone();
    job.layout.bounded()?;
    let job = &job;
    let pt = g.serie.eq_ignore_ascii_case("PT");
    let across = g.dots;
    // the length asked for is the finished label: on PT the printer adds its feed
    // margin before and after the print, so the drawing is that much shorter
    let along = g.length.unwrap_or_else(|| pt_print_len(pt, dots(job.laenge.unwrap_or_else(|| default_length_across(&job.layout, mm(across as f64, g.dpi))).clamp(13.0, 300.0), g.dpi)));
    let outline = job.umriss.unwrap_or(!matches!(job.layout, Layout::Projekt { .. }));
    let (canvases, at, turn_card) = match &job.layout {
        Layout::Fach { cells, fw, fh, turn } => {
            let (p, at) = fach_pages(cells, across, g.dpi, pt, g.length, fw.unwrap_or(27.0).clamp(5.0, 300.0), fh.unwrap_or(12.0).clamp(5.0, 300.0), *turn && !pt, outline, dots(300.0, g.dpi))?;
            (p, at, false)
        }
        layout => {
            let along_text = match job.ausrichtung.as_deref() {
                // on a sheet the label lies as given (crate::domain::sheet turns it to fit)
                _ if g.serie == SHEET => false,
                Some("laengs") => true,
                Some("quer") => false,
                // a card or box label longer than wide: text (and QR code) along it
                _ => matches!(layout, Layout::Kanban { .. } | Layout::Reserve { .. } | Layout::Kiste { .. }) && along > across,
            };
            // PT tapes are narrow: the label is drawn along the tape; a card on
            // QL with its text along the tape is drawn turned and laid across
            // the head after thinning
            let turned = pt || along_text;
            // a reserve label on PT tape: longer where that shows more of it (10 mm
            // at a time, up to 80 mm; the shortest length showing the most) when
            // no length is fixed by the medium
            let mut along = along;
            if let (true, None, Layout::Reserve { title, rows, note, note_short, code }) = (pt, g.length, layout) {
                let top = pt_print_len(pt, dots(80.0, g.dpi));
                let step = dots(10.0, g.dpi);
                let fit = |a: u32| draw_reserve(&mut Canvas::new(a, across), g.dpi, title, rows, note, note_short, code, outline, spread);
                let mut best = fit(along)?;
                let mut a = along;
                while !best.whole && a < top {
                    a = (a + step).min(top);
                    let f = fit(a)?;
                    if f.score > best.score {
                        (best, along) = (f, a);
                    }
                }
            }
            let mut cv = if turned { Canvas::new(along, across) } else { Canvas::new(across, along) };
            match layout {
                Layout::Kiste { title, subtitle, code } => draw_box(&mut cv, g.dpi, title, subtitle, code, outline, spread)?,
                Layout::Projekt { name, subtitle, version, lagerort, code } => draw_project(&mut cv, g.dpi, name, subtitle, version, lagerort, code, outline, spread)?,
                Layout::Inhalt { title, cols, rows, cells } => draw_contents(&mut cv, g.dpi, title, *cols, *rows, cells, outline),
                Layout::Kanban { title, rows, note, code } => draw_kanban(&mut cv, g.dpi, title, rows, note, code, outline, spread)?,
                Layout::Reserve { title, rows, note, note_short, code } => {
                    draw_reserve(&mut cv, g.dpi, title, rows, note, note_short, code, outline, spread)?;
                }
                Layout::Fach { .. } => unreachable!(),
            }
            (vec![cv], Vec::new(), !pt && along_text)
        }
    };
    let drawn: Vec<Mask> = canvases.iter().map(Canvas::mask).collect();
    drop(canvases);
    let warn = drawn.iter().find_map(|d| d.warn);
    let out: Vec<Mask> = drawn.into_iter().map(|d| if spread > 0 { d.thin(spread) } else { d }).collect();
    let seen: Vec<Mask> = out.iter().map(|m| m.dilate(spread)).collect();
    let (send, shown) = if turn_card { (out.iter().map(Mask::rotate).collect(), seen.iter().map(Mask::rotate).collect()) } else { (out, seen) };
    // PT: drawn along the tape, printed across the head, the start of the text
    // coming out first: on a strip label 1 then reads left of label 2 (with a
    // quarter turn only, a PT-P750W strip read 12 … 1 or upside down)
    let send = if pt { send.iter().map(|m| m.rotate().turn()).collect() } else { send };
    Ok(Rendered { send, shown, at, warn })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn black(m: &Mask) -> usize {
        m.m.iter().filter(|&&b| b != 0).count()
    }

    #[test]
    fn code128_checksum() {
        // "EL-V1": start B, values, checksum, stop
        let m = code128("EL-V1").unwrap();
        assert_eq!(m.len(), 11 * 7 + 13);
        assert!(code128("Ä").is_err());
    }

    #[test]
    fn title_breaks_into_balanced_lines() {
        assert_eq!(balanced_lines("Sortimentskoffer Spannungsversorgung", 2, Weight::Bold), ["Sortimentskoffer", "Spannungsversorgung"]);
        assert_eq!(balanced_lines("Kiste 22", 1, Weight::Bold), ["Kiste 22"]);
        assert_eq!(balanced_lines("Allit Sorter 5 Quarze", 2, Weight::Bold).len(), 2);
        // more lines than words: one word each
        assert_eq!(balanced_lines("Rot 3", 3, Weight::Bold), ["Rot", "3"]);
        assert_eq!(balanced_lines("", 2, Weight::Bold), [""]);
    }

    #[test]
    fn subtitle_stays_below_a_broken_title() {
        let mut cv = Canvas::new(400, 300);
        let items = [
            Item { text: "Kleine", weight: Weight::Bold, rel: 1.0 },
            Item { text: "Spannungsversorgungsmodule", weight: Weight::Bold, rel: 1.0 },
            Item { text: "SMD", weight: Weight::Regular, rel: 0.5 },
        ];
        let sizes = centred(&mut cv, &items, 0.0, 0.0, 360.0, 292.0);
        // both title lines share the size of the longer one, the subtitle stays at half of it
        assert_eq!(sizes[0], sizes[1]);
        assert!(sizes[2] <= (sizes[1] * 0.5).floor(), "{sizes:?}");
    }

    #[test]
    fn lines_broken_by_hand() {
        assert_eq!(manual_lines("Mikrofonverstärker\nmit Phantomspeisung"), ["Mikrofonverstärker", "mit Phantomspeisung"]);
        assert_eq!(manual_lines(" A \r\n\n B\n"), ["A", "B"]);
        assert_eq!(manual_lines("Kiste 22"), ["Kiste 22"]);
        assert_eq!(manual_lines("A\rB"), ["A", "B"]);
        assert_eq!(manual_lines("1\n2\n3\n4\n5\n6"), ["1", "2", "3", "4 5 6"]);
        // narrow tape (PT 9 mm, about 50 dots at 180 dpi): single frame, the text keeps its room
        let mut cv = Canvas::new(300, 50);
        assert!((double_frame(&mut cv, 0.6) - 24.0 * 0.6).abs() < 1e-9);
        let mut cv = Canvas::new(600, 201);
        assert_eq!(double_frame(&mut cv, 1.0), 34.0);
        // a project name in two lines prints both, with the double frame
        let g = Geometry { serie: "QL", dots: 201, length: Some(638), dpi: 300 };
        let one: Job = serde_json::from_value(serde_json::json!({"art": "projekt", "name": "Mikrofonverstärker mit Phantomspeisung"})).unwrap();
        let two: Job = serde_json::from_value(serde_json::json!({"art": "projekt", "name": "Mikrofonverstärker\nmit Phantomspeisung"})).unwrap();
        let (a, b) = (render(&one, g, 0).unwrap(), render(&two, g, 0).unwrap());
        assert_ne!(a.shown[0].m, b.shown[0].m);
        let framed: Job = serde_json::from_value(serde_json::json!({"art": "projekt", "name": "Mikrofonverstärker\nmit Phantomspeisung", "umriss": true})).unwrap();
        assert!(black(&render(&framed, g, 0).unwrap().shown[0]) > black(&b.shown[0]));
        let boxed: Job = serde_json::from_value(serde_json::json!({"art": "kiste", "title": "Kleine\nModule"})).unwrap();
        assert!(render(&boxed, g, 0).is_ok());
    }

    #[test]
    fn box_label_length_follows_the_tape() {
        let job: Job = serde_json::from_value(serde_json::json!({"art": "kiste", "title": "Sortimentskoffer Spannungsversorgung", "code": "EL-K9"})).unwrap();
        assert_eq!(default_length_across(&job.layout, 59.0), 25.0);
        assert_eq!(default_length_across(&job.layout, 26.0), 55.0);
        // 62 mm endless: across, 25 mm long; 29 mm endless: along, 55 mm long
        let wide = render(&job, Geometry { serie: "QL", dots: 696, length: None, dpi: 300 }, 0).unwrap();
        assert_eq!((wide.shown[0].w, wide.shown[0].h), (696, dots(25.0, 300)));
        let narrow = render(&job, Geometry { serie: "QL", dots: 306, length: None, dpi: 300 }, 0).unwrap();
        assert_eq!((narrow.shown[0].w, narrow.shown[0].h), (306, dots(55.0, 300)));
        assert!(narrow.warn.is_none());
    }

    #[test]
    fn box_label_with_qr() {
        let (mods, n) = qr("EL-K22").unwrap();
        assert_eq!(n, 21);
        assert_eq!(mods.len(), n * n);
        // DK-11204 (17 mm on a 62 mm head at 300 dpi, label 54 mm long)
        let g = Geometry { serie: "QL", dots: 201, length: Some(638), dpi: 300 };
        let job: Job = serde_json::from_value(serde_json::json!({"art": "kiste", "title": "Kiste 22", "subtitle": "SMD aktiv", "code": "EL-K22"})).unwrap();
        let r = render(&job, g, 0).unwrap();
        assert!(r.warn.is_none(), "{:?}", r.warn);
        let plain: Job = serde_json::from_value(serde_json::json!({"art": "kiste", "title": "Kiste 22", "subtitle": "SMD aktiv"})).unwrap();
        let p = render(&plain, g, 0).unwrap();
        // the QR code adds ink
        let ink = |m: &Mask| m.m.iter().filter(|&&b| b == 1).count();
        assert!(ink(&r.shown[0]) > ink(&p.shown[0]));
        // too low a label warns
        let low = Geometry { serie: "QL", dots: 70, length: Some(638), dpi: 300 };
        let lr = render(&job, low, 0).unwrap();
        assert_eq!(lr.warn, Some("qr"));
        // ... and leaves the code out
        assert_eq!(ink(&lr.shown[0]), ink(&render(&plain, low, 0).unwrap().shown[0]));
        // a strong medium thins the text but not the code
        // a strong medium (spread 2) needs larger modules: DK-11204 still holds them
        // (7 dots, the code reaches up to the single frame) ...
        assert!(render(&job, g, 2).unwrap().warn.is_none());
        // ... but on a larger label the code stays, not thinned
        let big = Geometry { serie: "QL", dots: 696, length: Some(400), dpi: 300 };
        let thick = render(&job, big, 2).unwrap();
        assert!(thick.warn.is_none());
        assert!(ink(&thick.shown[0]) > ink(&render(&plain, big, 2).unwrap().shown[0]) + 3000);
        assert!(serde_json::from_value::<Job>(serde_json::json!({"art": "kiste", "code": "x".repeat(81)})).unwrap().layout.bounded().is_err());
        // compartment labels: halves of a split drawer from an older browser tab become one field
        let mut j = serde_json::from_value::<Job>(serde_json::json!({"art": "fach", "cells": [
            {"nr": "42", "text": "PIR"}, {"nr": "43v", "text": "ESP 8266 ESP32"}, {"nr": "43h", "text": "ESP 8266 ESP32"},
            {"nr": "44v", "text": "CAN"}, {"nr": "44h", "text": "RS485"}, {"nr": "45h", "text": ""}]})).unwrap();
        j.layout.bounded().unwrap();
        let Layout::Fach { cells, .. } = &j.layout else { panic!() };
        let got: Vec<(&str, &str)> = cells.iter().map(|c| (c.nr.as_str(), c.text.as_str())).collect();
        assert_eq!(got, vec![("42", "PIR"), ("43", "ESP 8266 ESP32"), ("44", "CAN / RS485"), ("45", "")]);
        // the whole drawer "43" together with a half (old and new tab in one job): one cell "43"
        let mut j = serde_json::from_value::<Job>(serde_json::json!({"art": "fach", "cells": [
            {"nr": "43", "text": "ESP 8266 ESP32"}, {"nr": "43v", "text": "ESP 8266 ESP32"}, {"nr": "46h", "text": "Taster"}, {"nr": "046", "text": "Taster"}]})).unwrap();
        j.layout.bounded().unwrap();
        let Layout::Fach { cells, .. } = &j.layout else { panic!() };
        let got: Vec<(&str, &str)> = cells.iter().map(|c| (c.nr.as_str(), c.text.as_str())).collect();
        assert_eq!(got, vec![("43", "ESP 8266 ESP32"), ("46", "Taster")]);
    }

    #[test]
    fn project_label_with_qr() {
        let ink = |m: &Mask| m.m.iter().filter(|&&b| b == 1).count();
        // 62 mm endless tape, 30 mm long (the project label's default)
        let g = Geometry { serie: "QL", dots: 696, length: None, dpi: 300 };
        let job = |code: &str, frame: bool| -> Job {
            serde_json::from_value(serde_json::json!({"art": "projekt", "name": "PiZero-Audio\nNetzwerklautsprecher", "subtitle": "Yocto", "version": "V1.2", "code": code, "umriss": frame})).unwrap()
        };
        // without a frame and with one: the code adds ink, no warning
        for frame in [false, true] {
            let r = render(&job("EL-P7", frame), g, 0).unwrap();
            assert!(r.warn.is_none(), "{:?}", r.warn);
            assert!(ink(&r.shown[0]) > ink(&render(&job("", frame), g, 0).unwrap().shown[0]) + 1000);
            // a strong medium: the code stays whole
            assert!(render(&job("EL-P7", frame), g, 2).unwrap().warn.is_none());
        }
        // older jobs without a code stay as they were
        let old: Job = serde_json::from_value(serde_json::json!({"art": "projekt", "name": "PiZero-Audio\nNetzwerklautsprecher", "subtitle": "Yocto", "version": "V1.2", "umriss": true})).unwrap();
        assert_eq!(render(&old, g, 0).unwrap().shown[0].m, render(&job("", true), g, 0).unwrap().shown[0].m);
        // a narrow tape: a warning instead of a code too small to scan
        let pt = Geometry { serie: "PT", dots: 32, length: None, dpi: 180 };
        let r = render(&job("EL-P7", true), pt, 0).unwrap();
        assert_eq!(r.warn, Some("qr"));
        assert_eq!(ink(&r.shown[0]), ink(&render(&job("", true), pt, 0).unwrap().shown[0]));
        // ... and still prints (the dialog only hints at it)
        assert!(!r.send.is_empty() && black(&r.send[0]) > 100);
        // a project label on 29 mm tape keeps its orientation with the code (across)
        let narrow = Geometry { serie: "QL", dots: 306, length: None, dpi: 300 };
        let r = render(&job("EL-P7", false), narrow, 0).unwrap();
        assert!(r.warn.is_none());
        let plain = render(&job("", false), narrow, 0).unwrap();
        assert_eq!((r.send[0].w, r.send[0].h), (plain.send[0].w, plain.send[0].h));
        assert_eq!((r.send[0].w, r.send[0].h), (306, dots(30.0, 300)));
        // "Text längs" chosen by hand: along
        let mut along = job("EL-P7", false);
        along.ausrichtung = Some("laengs".into());
        assert!(render(&along, narrow, 0).unwrap().warn.is_none());
        assert!(serde_json::from_value::<Job>(serde_json::json!({"art": "projekt", "code": "x".repeat(81)})).unwrap().layout.bounded().is_err());
    }

    #[test]
    fn text_is_drawn_and_measured() {
        let w = Canvas::measure("Hallo", Weight::Regular, 40.0);
        assert!(w > 80.0 && w < 140.0, "{w}");
        assert!(Canvas::measure("Hallo", Weight::Bold, 40.0) > w);
        let mut cv = Canvas::new(200, 60);
        cv.text("Hallo", Weight::Regular, 40.0, 5.0, 5.0, Align::Left, Baseline::Top);
        let m = cv.mask();
        assert!(black(&m) > 200);
        // nothing above the em box, nothing below the canvas
        assert!(m.m[..200 * 4].iter().all(|&b| b == 0));
    }

    #[test]
    fn kanban_card_on_ql() {
        let job: Job = serde_json::from_value(serde_json::json!({
            "art": "kanban", "title": "LED 5 mm", "code": "EL-V42",
            "rows": [["Variante", "grün", "Var."], ["Lager", "Fach 1 · Koffer", "Lager"], ["Leer", "", null]],
            "note": "Gemeinsame Kathode", "laenge": 30
        }))
        .unwrap();
        // QL 62 mm endless, 300 dpi: 696 dots across, 30 mm along
        let r = render(&job, Geometry { serie: "QL", dots: 696, length: None, dpi: 300 }, 2).unwrap();
        assert_eq!(r.send.len(), 1);
        assert_eq!((r.send[0].w, r.send[0].h), (696, dots(30.0, 300)));
        assert_eq!(r.warn, None);
        assert!(black(&r.send[0]) > 1000);
        // the preview is the thickened page
        assert!(black(&r.shown[0]) > black(&r.send[0]));
        // a long card on 29 mm tape is drawn turned
        let job2 = Job { laenge: Some(60.0), ..job.clone() };
        let r = render(&job2, Geometry { serie: "QL", dots: 306, length: None, dpi: 300 }, 0).unwrap();
        assert_eq!((r.send[0].w, r.send[0].h), (306, dots(60.0, 300)));
        // too small for its code
        let job3 = Job { laenge: Some(13.0), ..job };
        let r = render(&job3, Geometry { serie: "QL", dots: 106, length: None, dpi: 300 }, 0).unwrap();
        assert_eq!(r.warn, Some("barcode"));
    }

    #[test]
    fn kanban_rows_with_or_without_short_label() {
        let job: Job = serde_json::from_value(serde_json::json!({"art": "kanban", "rows": [["Lager", "Fach 1"], ["Variante", "rot", "Var."], ["Min.", "5", null]], "selected": null})).unwrap();
        let Layout::Kanban { rows, .. } = job.layout else { panic!() };
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].2, None);
        assert_eq!(rows[1].2.as_deref(), Some("Var."));
    }

    #[test]
    fn nulls_numbers_and_limits() {
        // null texts, numbers as values: taken as text
        let job: Job = serde_json::from_value(serde_json::json!({"art": "projekt", "name": null, "version": 2})).unwrap();
        let Layout::Projekt { name, version, .. } = &job.layout else { panic!() };
        assert_eq!((name.as_str(), version.as_str()), ("", "2"));
        let job: Job = serde_json::from_value(serde_json::json!({"art": "kanban", "rows": [["Min.", 10, "M"], ["Best.", null]]})).unwrap();
        let Layout::Kanban { rows, .. } = &job.layout else { panic!() };
        assert_eq!((rows[0].1.as_str(), rows[1].1.as_str()), ("10", ""));
        let g = Geometry { serie: "QL", dots: 696, length: None, dpi: 300 };
        // huge grids and jobs are refused before drawing
        let big: Job = serde_json::from_value(serde_json::json!({"art": "inhalt", "cols": 70000, "rows": 70000})).unwrap();
        assert!(render(&big, g, 0).is_err());
        let cells: Vec<serde_json::Value> = (0..MAX_LABELS + 1).map(|i| serde_json::json!({"nr": i, "text": "x"})).collect();
        let many: Job = serde_json::from_value(serde_json::json!({"art": "fach", "cells": cells})).unwrap();
        assert!(render(&many, g, 0).is_err());
        // long texts without spaces are cut and drawn quickly
        let t0 = std::time::Instant::now();
        let long: Job = serde_json::from_value(serde_json::json!({"art": "kanban", "title": "T".repeat(3000), "note": "x".repeat(5000), "code": "EL-V1"})).unwrap();
        render(&long, g, 2).unwrap();
        let words = vec!["Wort"; 300].join(" ");
        let fach: Job = serde_json::from_value(serde_json::json!({"art": "fach", "cells": [{"nr": 1, "text": words}]})).unwrap();
        render(&fach, g, 0).unwrap();
        assert!(t0.elapsed() < std::time::Duration::from_secs(20), "{:?}", t0.elapsed());
        // many large fields: refused by their area before drawing
        let cells: Vec<serde_json::Value> = (0..200).map(|i| serde_json::json!({"nr": i, "text": "x"})).collect();
        let huge: Job = serde_json::from_value(serde_json::json!({"art": "fach", "cells": cells, "fw": 300, "fh": 300})).unwrap();
        let t0 = std::time::Instant::now();
        assert!(render(&huge, g, 0).is_err());
        assert!(t0.elapsed() < std::time::Duration::from_secs(1));
        // sizes and switches as text or number, null grid: the default
        let job: Job = serde_json::from_value(serde_json::json!({"art": "fach", "cells": [], "fw": "30", "fh": "12,5", "umriss": 1, "laenge": null, "ausrichtung": null})).unwrap();
        let Layout::Fach { fw, fh, .. } = &job.layout else { panic!() };
        assert_eq!((*fw, *fh, job.umriss, job.laenge, job.ausrichtung.as_deref()), (Some(30.0), Some(12.5), Some(true), None, None));
        let mut job: Job = serde_json::from_value(serde_json::json!({"art": "inhalt", "cols": null, "rows": "3", "cells": [{"nr": 1, "col": 2, "row": 3, "w": 5, "h": 5}]})).unwrap();
        job.layout.bounded().unwrap();
        let Layout::Inhalt { cols, rows, cells, .. } = &job.layout else { panic!() };
        // a span past the grid ends at its edge
        assert_eq!((*cols, *rows, cells[0].w, cells[0].h), (2, 3, 1, 1));
    }

    #[test]
    fn pt_pages_turned_across_the_head() {
        let job: Job = serde_json::from_value(serde_json::json!({"art": "kiste", "title": "Kiste 20", "laenge": 40})).unwrap();
        let r = render(&job, Geometry { serie: "PT", dots: 128, length: None, dpi: 180 }, 0).unwrap();
        // shown along the tape, sent across the head; 40 mm cut to cut: the
        // printer's 2 mm feed before and after are part of it
        let print = dots(40.0, 180) - 28;
        assert_eq!((r.shown[0].w, r.shown[0].h), (print, 128));
        assert_eq!((r.send[0].w, r.send[0].h), (128, print));
    }

    #[test]
    fn pt_fach_label_is_the_finished_length() {
        // SMD box lid: 23.5 mm from cut to cut = 19.5 mm print + 2 × 2 mm feed
        let job: Job = serde_json::from_value(serde_json::json!({"art": "fach", "fw": 23.5, "fh": 12, "cells": [{"nr": "45", "text": "4,7 nF"}]})).unwrap();
        let r = render(&job, Geometry { serie: "PT", dots: 70, length: None, dpi: 180 }, 0).unwrap();
        assert_eq!((r.shown[0].w, r.shown[0].h), (dots(23.5, 180) - 28, 70));
        // never shorter than Brother's shortest print (4.4 mm)
        let job: Job = serde_json::from_value(serde_json::json!({"art": "fach", "fw": 5, "cells": [{"nr": "1", "text": "x"}]})).unwrap();
        assert_eq!(render(&job, Geometry { serie: "PT", dots: 70, length: None, dpi: 180 }, 0).unwrap().shown[0].w, 31);
    }

    #[test]
    fn pt_text_start_comes_out_first() {
        // pt_job sends rows last to first: the label's left edge (start of the
        // text) has to be the last row of the page, so it leaves the printer
        // first and label 1 of a strip reads left of label 2
        let job: Job = serde_json::from_value(serde_json::json!({"art": "fach", "fw": 23.5, "fh": 12, "cells": [{"nr": "01", "text": "1,0 pF"}]})).unwrap();
        let r = render(&job, Geometry { serie: "PT", dots: 70, length: None, dpi: 180 }, 0).unwrap();
        let (shown, send) = (&r.shown[0], &r.send[0]);
        assert_eq!((send.w, send.h), (shown.h, shown.w));
        // a quarter turn and a half turn: shown (x, y) is sent at (y, w − 1 − x)
        for y in 0..shown.h as usize {
            for x in 0..shown.w as usize {
                let sx = y;
                let sy = shown.w as usize - 1 - x;
                assert_eq!(shown.m[y * shown.w as usize + x], send.m[sy * send.w as usize + sx]);
            }
        }
    }

    #[test]
    fn feed_correction_stretches_along_the_tape() {
        let fach: Job = serde_json::from_value(serde_json::json!({"art": "fach", "fw": 23.5, "fh": 12, "cells": [{"nr": "45", "text": "4,7 nF"}]})).unwrap();
        let fw = |j: &Job| match &j.layout { Layout::Fach { fw, fh, .. } => (*fw, *fh), _ => unreachable!() };
        // PT feeding 98.3 %: the field is drawn 23.5 / 0.983 mm long, the height stays
        let pt = feed_corrected(&fach, Some(98.3), true);
        assert!((fw(&pt).0.unwrap() - 23.5 / 0.983).abs() < 1e-9 && fw(&pt).1 == Some(12.0));
        // nominal, unset, a typo or not a PT: unchanged
        for (v, pt) in [(Some(100.0), true), (None, true), (Some(9.83), true), (Some(98.3), false)] {
            assert_eq!(fw(&feed_corrected(&fach, v, pt)), (Some(23.5), Some(12.0)));
        }
        // other labels: the length, the default one when none is given
        let card: Job = serde_json::from_value(serde_json::json!({"art": "kiste", "title": "A"})).unwrap();
        assert!((feed_corrected(&card, Some(102.0), true).laenge.unwrap() - 55.0 / 1.02).abs() < 1e-9);
        // clamped to what render accepts before stretching
        let short: Job = serde_json::from_value(serde_json::json!({"art": "kiste", "title": "A", "laenge": 5})).unwrap();
        assert!((feed_corrected(&short, Some(98.3), true).laenge.unwrap() - 13.0 / 0.983).abs() < 1e-9);
        let r = render(&feed_corrected(&fach, Some(98.3), true), Geometry { serie: "PT", dots: 70, length: None, dpi: 180 }, 0).unwrap();
        assert_eq!(r.shown[0].w, dots(23.5 / 0.983, 180) - 28);
    }

    #[test]
    fn contents_and_fach() {
        let job: Job = serde_json::from_value(serde_json::json!({
            "art": "inhalt", "title": "Kiste 20", "cols": 2, "rows": 2,
            "cells": [{"nr": 1, "text": "LED", "col": 1, "row": 1, "w": 2, "h": 1}, {"nr": 3, "col": 1, "row": 2, "blocked": true}, {"nr": "4", "text": "Displays", "col": 2, "row": 2}]
        }))
        .unwrap();
        let r = render(&job, Geometry { serie: "QL", dots: 696, length: None, dpi: 300 }, 0).unwrap();
        assert!(black(&r.send[0]) > 1000);
        let job: Job = serde_json::from_value(serde_json::json!({
            "art": "fach", "fw": 27, "fh": 12, "turn": true,
            "cells": [{"nr": 1, "text": "LED 5 mm rot"}, {"nr": 2, "text": "Widerstand 10k"}, {"nr": 3, "text": "x"}]
        }))
        .unwrap();
        let r = render(&job, Geometry { serie: "QL", dots: 696, length: None, dpi: 300 }, 0).unwrap();
        assert_eq!(r.at.len(), 3);
        assert_eq!(r.send.len(), 1);
        let png = r.shown[0].png().unwrap();
        assert!(png.starts_with(b"\x89PNG"));
    }

    #[test]
    fn die_cut_fach_can_be_turned() {
        // 17 x 54 mm die-cut: a single drawer label turned lies along the label
        let g = || Geometry { serie: "QL", dots: 165, length: Some(dots(54.0, 300)), dpi: 300 };
        let job = |turn: bool| -> Job { serde_json::from_value(serde_json::json!({"art": "fach", "fw": 27, "fh": 12, "turn": turn, "cells": [{"nr": "17", "text": "Quarz 0.032768"}]})).unwrap() };
        let flat = render(&job(false), g(), 0).unwrap();
        assert_eq!((flat.at[0].w, flat.at[0].h), (165, dots(12.0, 300)));
        let turned = render(&job(true), g(), 0).unwrap();
        assert_eq!((turned.at[0].w, turned.at[0].h), (dots(12.0, 300), dots(27.0, 300)));
        // centred on the label
        assert_eq!((turned.at[0].x, turned.at[0].y), ((165 - dots(12.0, 300)) / 2, (dots(54.0, 300) - dots(27.0, 300)) / 2));
        assert_eq!((turned.shown[0].w, turned.shown[0].h), (flat.shown[0].w, flat.shown[0].h));
        assert!(black(&turned.send[0]) > 100);
    }

    #[test]
    fn thin_keeps_barcode_and_cores() {
        let mut cv = Canvas::new(40, 40);
        cv.fill_rect(5.0, 5.0, 6.0, 30.0);
        cv.fill_rect(20.0, 5.0, 6.0, 30.0);
        cv.keep = Some(Rect { x: 18, y: 0, w: 10, h: 40 });
        let m = cv.mask();
        let t = m.thin(2);
        // the kept bar stays whole, the other one loses dots but not all
        let col = |m: &Mask, x: u32| (0..40).filter(|&y| m.m[(y * 40 + x) as usize] != 0).count();
        assert_eq!(col(&t, 20), col(&m, 20));
        assert!(black(&t) < black(&m));
        assert!((5..11).any(|x| col(&t, x) > 0));
    }

    /// Writes sample labels as PNG to $RENDER_DUMP (to look at them).
    #[test]
    #[ignore]
    fn dump_samples() {
        let Ok(dir) = std::env::var("RENDER_DUMP") else { return };
        let ql = Geometry { serie: "QL", dots: 696, length: None, dpi: 300 };
        let jobs = [
            ("kanban", serde_json::json!({"art": "kanban", "title": "LED 5 mm diffus", "code": "EL-V1234",
                "rows": [["Variante", "grün · THT 5 mm", "Var."], ["Lager", "Fach 1 · WORKZONE Displays, Fach 9 · WORKZONE Displays", "Lager"], ["Lieferant", "Reichelt · LED 5-4500 GN · VPE 10", "Lief."], ["Hersteller", "Kingbright · L-53GD", "Herst."], ["Mindestmenge", "10", "Min."]],
                "note": "Gemeinsame Kathode, 20 mA, Vf 2,1 V", "laenge": 40}), ql, 2),
            ("kiste", serde_json::json!({"art": "kiste", "title": "Kiste 20", "subtitle": "WORKZONE Displays", "laenge": 30}), ql, 0),
            ("kiste_qr", serde_json::json!({"art": "kiste", "title": "Kiste 22", "subtitle": "SMD aktiv", "code": "EL-K22"}), Geometry { serie: "QL", dots: 201, length: Some(638), dpi: 300 }, 0),
            ("endlos62", serde_json::json!({"art": "kiste", "title": "Sortimentskoffer Spannungsversorgung", "code": "EL-K9"}), ql, 0),
            ("endlos29", serde_json::json!({"art": "kiste", "title": "Sortimentskoffer Spannungsversorgung", "code": "EL-K9"}), Geometry { serie: "QL", dots: 306, length: None, dpi: 300 }, 0),
            ("pt12", serde_json::json!({"art": "kiste", "title": "Sortimentskoffer Spannungsversorgung", "code": "EL-K9"}), Geometry { serie: "PT", dots: 70, length: None, dpi: 180 }, 0),
            ("pt24", serde_json::json!({"art": "kiste", "title": "Sortimentskoffer Spannungsversorgung", "code": "EL-K9"}), Geometry { serie: "PT", dots: 128, length: None, dpi: 180 }, 0),
            ("kiste_lang", serde_json::json!({"art": "kiste", "title": "Sortimentskoffer Spannungsversorgung", "code": "EL-K9", "ausrichtung": "laengs"}), Geometry { serie: "QL", dots: 201, length: Some(638), dpi: 300 }, 0),
            ("inhalt", serde_json::json!({"art": "inhalt", "title": "Kiste 20", "cols": 4, "rows": 3,
                "cells": [{"nr":1,"text":"LED-Halter 5 mm","col":1,"row":1},{"nr":2,"text":"","col":2,"row":1},{"nr":3,"text":"LCD 20x4 EDT","col":3,"row":1,"w":2},
                          {"nr":5,"text":"PCF8574","col":1,"row":2},{"nr":6,"col":2,"row":2,"blocked":true},{"nr":7,"text":"Displays grün","col":3,"row":2,"w":2,"h":2},
                          {"nr":9,"text":"x","col":1,"row":3},{"nr":10,"text":"RPi TFT 3,5 Zoll","col":2,"row":3}], "laenge": 60}), ql, 0),
            ("fach", serde_json::json!({"art": "fach", "fw": 27, "fh": 12, "cells": [{"nr": 1, "text": "LED 5 mm rot"}, {"nr": 23, "text": "Widerstand 10 kΩ 0,25 W"}]}), ql, 0),
            ("projekt_pt", serde_json::json!({"art": "projekt", "name": "PiZero-Audio", "subtitle": "Netzwerklautsprecher", "version": "V1.2", "laenge": 50}), Geometry { serie: "PT", dots: 128, length: None, dpi: 180 }, 0),
            ("projekt_qr", serde_json::json!({"art": "projekt", "name": "PiZero-Audio", "subtitle": "Netzwerklautsprecher", "version": "V1.2", "code": "EL-P7", "umriss": true, "ausrichtung": "laengs"}), Geometry { serie: "QL", dots: 201, length: Some(638), dpi: 300 }, 0),
        ];
        for (name, j, g, spread) in jobs {
            let job: Job = serde_json::from_value(j).unwrap();
            let r = render(&job, g, spread).unwrap();
            for (i, m) in r.shown.iter().enumerate() {
                std::fs::write(format!("{dir}/{name}-{i}.png"), m.png().unwrap()).unwrap();
            }
        }
    }
}
