// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Reading all barcodes and 2D codes of an 8-bit grey picture (rxing). Shared by the
//! server (`/api/scan`, MCP `camera_read_code`, the AI chat) and the browser
//! (WebAssembly, `crates/scanread-wasm`), so both read the same. No clock of its own:
//! a thorough read asks the caller whether its time is up (`std::time::Instant` does not
//! exist in `wasm32-unknown-unknown`).

use rxing::{BarcodeFormat, DecodeHints};
use std::borrow::Cow;
use std::collections::HashSet;

/// Longest side the decoder works on by default (larger frames are scaled down first):
/// what the server reads. The browser's button read passes a larger one ([`decode_at`]).
pub const WORK_SIDE: u32 = 2400;
/// Codes per picture at most (each is looked up in the database).
pub const MAX_CODES: usize = 10;

/// An 8-bit grey picture.
#[derive(Debug, Clone)]
pub struct Gray {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

impl Gray {
    /// Halves the picture (2×2 average).
    fn half(&self) -> Gray {
        let (w, h) = (self.w / 2, self.h / 2);
        let mut px = Vec::with_capacity((w * h) as usize);
        let s = self.w as usize;
        for y in 0..h as usize {
            for x in 0..w as usize {
                let i = 2 * y * s + 2 * x;
                let sum = self.px[i] as u32 + self.px[i + 1] as u32 + self.px[i + s] as u32 + self.px[i + s + 1] as u32;
                px.push((sum / 4) as u8);
            }
        }
        Gray { w, h, px }
    }

    /// Contrast stretched to the 1st/99th percentile (dim microscope or overview frames);
    /// None when the contrast is too low to stretch.
    fn stretched(&self) -> Option<Gray> {
        let mut hist = [0usize; 256];
        for &p in &self.px {
            hist[p as usize] += 1;
        }
        let n = self.px.len();
        let (mut lo, mut acc) = (0usize, 0usize);
        while lo < 255 && acc + hist[lo] < n / 100 {
            acc += hist[lo];
            lo += 1;
        }
        let (mut hi, mut acc) = (255usize, 0usize);
        while hi > 0 && acc + hist[hi] < n / 100 {
            acc += hist[hi];
            hi -= 1;
        }
        if hi <= lo + 8 {
            return None;
        }
        let scale = 255.0 / (hi - lo) as f32;
        let px = self.px.iter().map(|&p| ((p as f32 - lo as f32) * scale).clamp(0.0, 255.0) as u8).collect();
        Some(Gray { w: self.w, h: self.h, px })
    }

    /// Grey value below which the share `q` (0…1) of the pixels lies.
    fn percentile(&self, q: f32) -> u8 {
        let mut hist = [0usize; 256];
        for &p in &self.px {
            hist[p as usize] += 1;
        }
        let want = (self.px.len() as f32 * q) as usize;
        let mut acc = 0;
        for (v, n) in hist.iter().enumerate() {
            acc += n;
            if acc > want {
                return v as u8;
            }
        }
        255
    }

    /// The picture with a border of `pad` pixels of `value` around it: the quiet zone a
    /// code touching the image edge lacks.
    fn padded(&self, pad: u32, value: u8) -> Gray {
        let (w, h) = (self.w + 2 * pad, self.h + 2 * pad);
        let mut px = vec![value; (w * h) as usize];
        for y in 0..self.h as usize {
            let dst = (y + pad as usize) * w as usize + pad as usize;
            px[dst..dst + self.w as usize].copy_from_slice(&self.px[y * self.w as usize..(y + 1) * self.w as usize]);
        }
        Gray { w, h, px }
    }

    /// Doubled in both directions (bilinear): small modules of a blurry code get more pixels.
    fn doubled(&self) -> Gray {
        let (sw, sh) = (self.w as usize, self.h as usize);
        let (w, h) = (sw * 2, sh * 2);
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            // source position of the pixel centre
            let fy = ((y as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (sh - 1) as f32);
            let (y0, ty) = (fy as usize, fy.fract());
            let y1 = (y0 + 1).min(sh - 1);
            for x in 0..w {
                let fx = ((x as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (sw - 1) as f32);
                let (x0, tx) = (fx as usize, fx.fract());
                let x1 = (x0 + 1).min(sw - 1);
                let p = |xx: usize, yy: usize| self.px[yy * sw + xx] as f32;
                let top = p(x0, y0) * (1.0 - tx) + p(x1, y0) * tx;
                let bottom = p(x0, y1) * (1.0 - tx) + p(x1, y1) * tx;
                px.push((top * (1.0 - ty) + bottom * ty).round() as u8);
            }
        }
        Gray { w: w as u32, h: h as u32, px }
    }

    /// 3×3 box blur: takes the edge off sensor noise and JPEG blocks.
    fn blurred(&self) -> Gray {
        let (w, h) = (self.w as usize, self.h as usize);
        let mut px = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                let (mut sum, mut n) = (0u32, 0u32);
                for yy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                    for xx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        sum += self.px[yy * w + xx] as u32;
                        n += 1;
                    }
                }
                px[y * w + x] = (sum / n) as u8;
            }
        }
        Gray { w: self.w, h: self.h, px }
    }

    /// Black and white at `level`: brighter pixels white, the others black.
    fn thresholded(&self, level: u8) -> Gray {
        Gray { w: self.w, h: self.h, px: self.px.iter().map(|&p| if p > level { 255 } else { 0 }).collect() }
    }
}

/// One code read from the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Code {
    /// rxing's name of the symbology ("qrcode", "datamatrix", "code 128", "ean 13", …).
    pub format: String,
    pub text: String,
}

fn hints() -> DecodeHints {
    DecodeHints {
        TryHarder: Some(true),
        AlsoInverted: Some(true),
        // short 1D symbologies (UPC-E, EAN-8, ITF) are left out: in a noisy frame they are
        // "found" in texture far too often
        PossibleFormats: Some(HashSet::from([
            BarcodeFormat::QR_CODE,
            BarcodeFormat::DATA_MATRIX,
            BarcodeFormat::PDF_417,
            BarcodeFormat::CODE_128,
            BarcodeFormat::CODE_39,
            BarcodeFormat::CODE_93,
            BarcodeFormat::EAN_13,
            BarcodeFormat::UPC_A,
        ])),
        ..Default::default()
    }
}

fn detect(g: &Gray) -> Vec<Code> {
    let found = rxing::helpers::detect_multiple_in_luma_with_hints(g.px.clone(), g.w, g.h, &mut hints()).unwrap_or_default();
    let mut out = Vec::new();
    for r in found {
        let c = Code { format: r.getBarcodeFormat().to_string(), text: r.getText().to_string() };
        if !c.text.is_empty() && !out.contains(&c) {
            out.push(c);
            if out.len() >= MAX_CODES {
                break;
            }
        }
    }
    out
}

/// All codes of the picture, worked on at most [`WORK_SIDE`] pixels (the server's read).
pub fn decode(g: &Gray) -> Vec<Code> {
    decode_at(g, WORK_SIDE)
}

/// All codes of the picture. Tries the picture as it is (halved until its long side is at
/// most `work_side`), then with stretched contrast, then halved (a close-up code too big
/// for the finder patterns).
pub fn decode_at(g: &Gray, work_side: u32) -> Vec<Code> {
    passes(&at_side(g, work_side), false, &mut || false)
}

/// The picture halved until its long side is at most `side`.
fn at_side(g: &Gray, side: u32) -> Cow<'_, Gray> {
    let mut g = Cow::Borrowed(g);
    while g.w.max(g.h) > side.max(1) {
        g = Cow::Owned(g.half());
    }
    g
}

/// The passes of [`decode_at`] on a picture already at its work size: plain (unless
/// `skip_plain`), stretched contrast, halved. `expired` is asked before the second and third.
fn passes(g: &Gray, skip_plain: bool, expired: &mut dyn FnMut() -> bool) -> Vec<Code> {
    if !skip_plain {
        let codes = detect(g);
        if !codes.is_empty() {
            return codes;
        }
    }
    if expired() {
        return Vec::new();
    }
    if let Some(s) = g.stretched() {
        let codes = detect(&s);
        if !codes.is_empty() {
            return codes;
        }
    }
    if g.w.min(g.h) >= 400 && !expired() {
        return detect(&g.half());
    }
    Vec::new()
}

/// Longest side the ladder of [`decode_thorough`] works on (larger pictures are halved
/// first); it doubles pictures up to this size before thresholding.
pub const LADDER_SIDE: u32 = 1200;
/// Global thresholds tried by [`decode_thorough`], in tenths of the grey range (60 % first:
/// what read a blurry microscope frame of an LCSC label).
const THRESHOLDS: [u8; 5] = [6, 5, 7, 4, 8];

/// 2D symbologies: the only ones taken from the preprocessed pictures of the ladder, where
/// thresholds and blur make bars out of texture far too easily.
pub fn is_2d(format: &str) -> bool {
    matches!(format, "qrcode" | "datamatrix" | "aztec" | "pdf417")
}

/// [`decode_thorough_at`] with the server's [`WORK_SIDE`].
pub fn decode_thorough(g: &Gray, expired: &mut dyn FnMut() -> bool) -> Vec<Code> {
    decode_thorough_at(g, WORK_SIDE, expired)
}

/// Like [`decode_at`], and when that finds nothing a ladder of preprocessed pictures, tried
/// one after the other until one reads: quiet zone added around the picture (a code
/// touching the image edge), stretched contrast, slight blur, doubled size, global
/// thresholds. For a single frame read on request (MCP `camera_read_code`, the button in
/// the camera window). Gives up as soon as `expired()` says so (asked between the passes
/// and the rungs; the first plain pass always runs);
/// from the ladder only 2D codes count, 1D barcodes only from the plain pass.
pub fn decode_thorough_at(g: &Gray, work_side: u32, expired: &mut dyn FnMut() -> bool) -> Vec<Code> {
    let w = at_side(g, work_side);
    let codes = passes(&w, false, expired);
    if !codes.is_empty() {
        return codes;
    }
    // a larger work side (the browser's full-resolution read) also tries the server's size
    // once: a large 1D code held close reads better there
    if w.w.max(w.h) > WORK_SIDE && !expired() {
        let n = at_side(&w, WORK_SIDE);
        // when one halving was enough, its plain pass was the halved pass above
        let same = n.w == w.w / 2 && n.h == w.h / 2 && w.w.min(w.h) >= 400;
        let codes = passes(&n, same, expired);
        if !codes.is_empty() {
            return codes;
        }
    }
    drop(w);
    let mut g = Cow::Borrowed(g);
    while g.w.max(g.h) > LADDER_SIDE {
        g = Cow::Owned(g.half());
    }
    // a uniform picture (no contrast to stretch) holds no code
    let Some(s) = g.stretched() else { return Vec::new() };
    let pad = (s.w.min(s.h) / 10).clamp(16, 120);
    // the quiet zone in the colour of the paper around the code
    let paper = s.percentile(0.95);
    let soft = s.blurred();
    let big_s = s.doubled();
    let mut rungs: Vec<Box<dyn Fn() -> Gray + '_>> = vec![Box::new(|| s.padded(pad, paper)), Box::new(|| soft.padded(pad, paper))];
    for t in THRESHOLDS {
        let big_s = &big_s;
        rungs.push(Box::new(move || big_s.thresholded((t as u32 * 255 / 10) as u8).padded(pad * 2, 255)));
    }
    for t in THRESHOLDS {
        let soft = &soft;
        rungs.push(Box::new(move || soft.doubled().thresholded((t as u32 * 255 / 10) as u8).padded(pad * 2, 255)));
    }
    for rung in rungs {
        if expired() {
            break;
        }
        let codes: Vec<Code> = detect(&rung()).into_iter().filter(|c| is_2d(&c.format)).collect();
        if !codes.is_empty() {
            return codes;
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests;
