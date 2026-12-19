// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Raster print jobs for Brother QL (300 dpi, 720-dot head) and PT (180 dpi,
//! 128-dot head) printers.
//!
//! The label comes as a 1-bit bitmap whose width is the printable width across
//! the tape and whose height runs along the tape (one raster line per row). The
//! media geometry (printable dots and their position on the head) follows
//! Brother's raster command references; the QL values were checked against the
//! MIT-licensed `brother_ql` crate.

use anyhow::{bail, Result};

/// A 1-bit image: rows of `width` pixels, packed MSB first, 1 = black.
#[derive(Debug, Clone)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Bitmap {
    pub fn new(width: u32, height: u32, data: Vec<u8>) -> Result<Bitmap> {
        if width == 0 || height == 0 || height > 12_000 {
            bail!("Bildgröße {width} × {height} Punkte ist ungültig");
        }
        let need = width.div_ceil(8) as usize * height as usize;
        if data.len() != need {
            bail!("Bilddaten: {} Bytes, für {width} × {height} Punkte gehören {need} dazu", data.len());
        }
        Ok(Bitmap { width, height, data })
    }

    fn row_bytes(&self) -> usize {
        self.width.div_ceil(8) as usize
    }

    pub fn get(&self, x: u32, y: u32) -> bool {
        let b = self.data[y as usize * self.row_bytes() + (x / 8) as usize];
        b & (0x80 >> (x % 8)) != 0
    }

    /// Strokes thickened by `r` dots on every side (square dilation): more heated
    /// dots side by side, for media that stay pale. 0 leaves the image alone.
    pub fn thicken(&self, r: u32) -> Bitmap {
        if r == 0 {
            return self.clone();
        }
        let (w, h, rb) = (self.width, self.height, self.row_bytes());
        // across first, then along: (2r+1)² square in two passes
        let mut across = vec![false; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                if self.get(x, y) {
                    for xx in x.saturating_sub(r)..=(x + r).min(w - 1) {
                        across[(y * w + xx) as usize] = true;
                    }
                }
            }
        }
        let mut data = vec![0u8; rb * h as usize];
        for y in 0..h {
            for x in 0..w {
                if across[(y * w + x) as usize] {
                    for yy in y.saturating_sub(r)..=(y + r).min(h - 1) {
                        data[yy as usize * rb + (x / 8) as usize] |= 0x80 >> (x % 8);
                    }
                }
            }
        }
        Bitmap { width: w, height: h, data }
    }
}

/// Where the printable area of a medium lies on the print head.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    /// Printable dots across the tape (= bitmap width)
    pub dots: u32,
    /// Unused dots on the head beside the printable area (QL: the left margin
    /// of Brother's table; PT: pins before the tape)
    pub margin: u32,
    /// Label length in dots for die-cut labels (= bitmap height)
    pub length: Option<u32>,
    /// Dots per inch along and across the tape
    pub dpi: u32,
    /// Width and length in mm, as the printer reports them
    pub width_mm: u8,
    pub length_mm: u8,
}

/// QL media: (width mm, length mm (0 = endless), printable dots, left margin, length dots).
const QL_MEDIA: &[(u8, u8, u32, u32, u32)] = &[
    (12, 0, 106, 585, 0),
    (29, 0, 306, 408, 0),
    (38, 0, 413, 295, 0),
    (50, 0, 554, 154, 0),
    // Brother's QL-710W/720NW raster reference: 54 mm endless, 590 dots, 1.9 mm margins
    (54, 0, 590, 130, 0),
    (62, 0, 696, 12, 0),
    (17, 54, 165, 555, 566),
    (17, 87, 165, 555, 956),
    (23, 23, 236, 442, 202),
    (29, 42, 306, 408, 425),
    (29, 90, 306, 408, 991),
    (38, 90, 413, 295, 991),
    (39, 48, 425, 289, 495),
    (52, 29, 578, 142, 271),
    (54, 29, 602, 59, 271),
    (60, 86, 672, 24, 954),
    (62, 29, 696, 12, 271),
    (62, 100, 696, 12, 1109),
    (12, 12, 94, 513, 94),
    (24, 24, 236, 442, 236),
    (58, 58, 618, 51, 618),
];

/// PT tapes (TZe): (width mm, printable pins, pins before the tape) at 180 dpi.
const PT_TAPES: &[(f64, u32, u32)] = &[(3.5, 24, 52), (6.0, 32, 48), (9.0, 50, 39), (12.0, 70, 29), (18.0, 112, 8), (24.0, 128, 0)];

const QL_HEAD: u32 = 720;
const PT_HEAD: u32 = 128;

/// PT feed margin (ESC i d) in dots at 180 dpi: Brother's minimum, 2 mm. The
/// printer adds it before and after every label (raster reference 2.3.3, 2.3.5).
pub const PT_MARGIN: u32 = 14;
/// Shortest PT print data (raster reference 2.3.4: 4.4 mm, 31 dots at 180 dpi).
pub const PT_MIN_DOTS: u32 = 31;

/// Geometry of a medium by series and size (mm; `laenge` 0 = endless).
pub fn geometry(serie: &str, breite: f64, laenge: f64) -> Result<Geometry> {
    let near = |a: f64, b: f64| (a - b).abs() < 0.6;
    match serie {
        "QL" => QL_MEDIA
            .iter()
            .find(|m| near(breite, m.0 as f64) && near(laenge, m.1 as f64))
            .map(|&(w, l, dots, margin, len)| Geometry {
                dots,
                margin,
                length: (l > 0).then_some(len),
                dpi: 300,
                width_mm: w,
                length_mm: l,
            })
            .ok_or_else(|| anyhow::anyhow!("Für QL-Medium {breite} × {laenge} mm kennt ElagER die Druckfläche nicht (Breitformat 102 mm wird noch nicht unterstützt)")),
        "PT" => {
            if laenge > 0.0 {
                bail!("PT-Bänder sind endlos");
            }
            PT_TAPES
                .iter()
                .find(|t| near(breite, t.0) || (t.0 == 3.5 && near(breite, 4.0)))
                .map(|&(w, dots, margin)| Geometry { dots, margin, length: None, dpi: 180, width_mm: w.round() as u8, length_mm: 0 })
                .ok_or_else(|| anyhow::anyhow!("Für ein {breite}-mm-Band kennt ElagER die Druckfläche nicht (TZe 3,5–24 mm)"))
        }
        other => bail!("Unbekannte Druckerserie {other}"),
    }
}

/// Checks the bitmap against the geometry: width exact; die-cut labels as long
/// as the label (shorter ones are padded at the end).
fn fit(img: &Bitmap, g: &Geometry) -> Result<u32> {
    if img.width != g.dots {
        bail!("Das Etikett ist {} Punkte breit, das Medium braucht {}", img.width, g.dots);
    }
    match g.length {
        Some(l) if img.height > l => bail!("Das Etikett ist {} Punkte lang, das Medium hat {l}", img.height),
        Some(l) => Ok(l),
        // PT (180 dpi tape): Brother's shortest print data, 4.4 mm
        None if g.dpi == 180 && img.height < PT_MIN_DOTS => bail!("Das Etikett ist zu kurz (mindestens 4,4 mm Druckbild)"),
        // QL: Brother's shortest endless label, 12.7 mm (150 dots at 300 dpi)
        None if g.dpi != 180 && img.height < 150 * g.dpi / 300 => bail!("Das Etikett ist zu kurz (mindestens 12,7 mm)"),
        None => Ok(img.height),
    }
}

/// One raster line of `bytes` bytes: the bitmap row `y` placed at `offset` dots
/// from the start of the head (rows past the image are blank).
fn line(img: &Bitmap, y: u32, head: u32, offset: u32) -> Vec<u8> {
    let mut out = vec![0u8; (head / 8) as usize];
    if y < img.height {
        for x in 0..img.width {
            if img.get(x, y) {
                let p = offset + x;
                out[(p / 8) as usize] |= 0x80 >> (p % 8);
            }
        }
    }
    out
}

/// A page's error naming the label when the job has several.
fn page_error(e: anyhow::Error, page: usize, labels: usize) -> anyhow::Error {
    if labels > 1 { anyhow::anyhow!("Etikett {}: {e:#}", page % labels + 1) } else { e }
}

/// The pages of a job: every image in turn, the whole set `copies` times.
fn sequence(imgs: &[Bitmap], copies: u8) -> Result<Vec<&Bitmap>> {
    if imgs.is_empty() {
        bail!("Kein Etikett zum Drucken");
    }
    if imgs.len() * copies.max(1) as usize > 500 {
        bail!("Höchstens 500 Etiketten in einem Auftrag");
    }
    Ok((0..copies.max(1)).flat_map(|_| imgs.iter()).collect())
}

/// Where the cutter cuts: after every `every` labels (0 = not between labels),
/// after the last one (`at_end`, else it stays in the printer: PT chain
/// printing), and on PT with a half cutter `half`: with the auto cut on, the
/// cuts between the labels go only through the tape (the backing holds them
/// together) and only the last label of the job is cut fully.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    pub every: u8,
    pub at_end: bool,
    pub half: bool,
}

impl Default for Cut {
    fn default() -> Self {
        Cut { every: 1, at_end: true, half: false }
    }
}

impl Cut {
    /// ESC i M (auto cut on/off), ESC i A (every n labels) and the cut bits of ESC i K.
    fn commands(&self, out: &mut Vec<u8>, extra_k: u8) {
        out.extend_from_slice(&[0x1b, 0x69, 0x4d, if self.every > 0 { 0x40 } else { 0x00 }]);
        out.extend_from_slice(&[0x1b, 0x69, 0x41, self.every.max(1)]);
        let k = extra_k | if self.at_end { 0x08 } else { 0 } | if self.half { 0x04 } else { 0 };
        out.extend_from_slice(&[0x1b, 0x69, 0x4b, k]);
    }
}

/// Print job for a QL printer: the labels `imgs` (each its own page), the set
/// `copies` times, cut as `cut` says (endless media and die-cut alike). `dense` prints in the printer's
/// high-resolution mode (600 dpi along the tape) with every row sent twice: each
/// spot is heated twice, which blackens cardboard and thick paper. The printer
/// keeps its own head temperature control in this mode.
pub fn ql_job(imgs: &[Bitmap], g: &Geometry, copies: u8, dense: bool, cut: Cut) -> Result<Vec<u8>> {
    let pages = sequence(imgs, copies)?;
    let rep = if dense { 2 } else { 1 };
    let mut out = vec![0u8; 400]; // invalidate
    out.extend_from_slice(&[0x1b, 0x40]); // initialise
    // Brother's head order: the image sits at the far end of the 720 dots and
    // runs from its last row to its first.
    let offset = QL_HEAD - g.margin - g.dots;
    for (page, img) in pages.iter().enumerate() {
        let rows = fit(img, g).map_err(|e| page_error(e, page, imgs.len()))?;
        let lines = rows * rep;
        out.extend_from_slice(&[0x1b, 0x69, 0x61, 0x01]); // raster mode
        out.extend_from_slice(&[0x1b, 0x69, 0x21, 0x00]); // status notifications on
        let (kind, valid) = if g.length.is_some() { (0x0b, 0x0e) } else { (0x0a, 0x06) };
        // 0x80 recovery, 0x40 quality priority (slower, more even black)
        out.extend_from_slice(&[0x1b, 0x69, 0x7a, valid | 0xc0, kind, g.width_mm, g.length_mm]);
        out.extend_from_slice(&lines.to_le_bytes());
        out.extend_from_slice(&[u8::from(page > 0), 0x00]);
        // cut (QL has no half cutter) and, in ESC i K, the high resolution bit
        Cut { half: false, ..cut }.commands(&mut out, if dense { 0x40 } else { 0x00 });
        // die-cut labels have no feed margin, except the 12 mm round ones (as in brother_ql)
        let margin: u16 = if g.length.is_some() && (g.width_mm, g.length_mm) != (12, 12) { 0 } else { 35 };
        out.extend_from_slice(&[0x1b, 0x69, 0x64]);
        out.extend_from_slice(&margin.to_le_bytes());
        out.extend_from_slice(&[0x4d, 0x00]); // no compression
        for y in (0..rows).rev() {
            let l = line(img, y, QL_HEAD, offset);
            for _ in 0..rep {
                out.extend_from_slice(&[0x67, 0x00, (QL_HEAD / 8) as u8]);
                out.extend_from_slice(&l);
            }
        }
        out.push(if page + 1 == pages.len() { 0x1a } else { 0x0c });
    }
    Ok(out)
}

/// Print job for a PT printer (TZe tape): the labels `imgs`, the set `copies`
/// times, cut as `cut` says. Like QL, rows go out last to first, so the text is
/// not mirrored (as in ptouch-print). render.rs turns PT labels for this order
/// (the start of the text is the last row, so it comes out first): keep both in step.
pub fn pt_job(imgs: &[Bitmap], g: &Geometry, copies: u8, cut: Cut) -> Result<Vec<u8>> {
    let pages = sequence(imgs, copies)?;
    let mut out = vec![0u8; 100];
    out.extend_from_slice(&[0x1b, 0x40]);
    for (page, img) in pages.iter().enumerate() {
        let lines = fit(img, g).map_err(|e| page_error(e, page, imgs.len()))?;
        out.extend_from_slice(&[0x1b, 0x69, 0x61, 0x01]);
        out.extend_from_slice(&[0x1b, 0x69, 0x7a, 0x84, 0x00, g.width_mm, 0x00]);
        out.extend_from_slice(&lines.to_le_bytes());
        out.extend_from_slice(&[u8::from(page > 0), 0x00]);
        // Half cut: ESC i A counts the labels up to the full cut, the cuts in
        // between are half cuts (Brother FAQ: auto cut + half cut fully cuts only
        // the last label) – so the whole job (at most 99) is one strip
        let run = if cut.half && cut.every > 0 { pages.len().clamp(1, 99) as u8 } else { cut.every };
        Cut { every: run, ..cut }.commands(&mut out, 0x00);
        out.extend_from_slice(&[0x1b, 0x69, 0x64]);
        out.extend_from_slice(&(PT_MARGIN as u16).to_le_bytes());
        out.extend_from_slice(&[0x4d, 0x02]); // TIFF (PackBits); some PT models need it
        for y in (0..lines).rev() {
            let l = line(img, y, PT_HEAD, g.margin);
            if l.iter().all(|b| *b == 0) {
                out.push(0x5a); // empty line
            } else {
                // one literal PackBits run of the 16 bytes
                out.extend_from_slice(&[0x47, 17, 0x00, 15]);
                out.extend(l);
            }
        }
        out.push(if page + 1 == pages.len() { 0x1a } else { 0x0c });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(w: u32, h: u32, black: impl Fn(u32, u32) -> bool) -> Bitmap {
        let rb = w.div_ceil(8) as usize;
        let mut d = vec![0u8; rb * h as usize];
        for y in 0..h {
            for x in 0..w {
                if black(x, y) {
                    d[y as usize * rb + (x / 8) as usize] |= 0x80 >> (x % 8);
                }
            }
        }
        Bitmap::new(w, h, d).unwrap()
    }

    #[test]
    fn geometry_by_size() {
        let g = geometry("QL", 54.0, 0.0).unwrap();
        assert_eq!((g.dots, g.margin, g.length), (590, 130, None));
        let g = geometry("QL", 17.0, 54.0).unwrap();
        assert_eq!((g.dots, g.length), (165, Some(566)));
        assert_eq!(geometry("PT", 12.0, 0.0).unwrap().dots, 70);
        assert_eq!(geometry("PT", 4.0, 0.0).unwrap().dots, 24, "3.5 mm tape reported as 4 mm");
        assert!(geometry("QL", 102.0, 0.0).is_err());
        assert!(geometry("PT", 36.0, 0.0).is_err());
    }

    #[test]
    fn ql_job_layout() {
        let g = geometry("QL", 54.0, 0.0).unwrap();
        // a vertical line at x = 0 and a dot at the end of the first row
        let img = bitmap(590, 200, |x, y| x == 0 || (y == 0 && x == 589));
        let job = ql_job(std::slice::from_ref(&img), &g, 2, false, Cut::default()).unwrap();
        assert!(job[..400].iter().all(|b| *b == 0));
        assert_eq!(&job[400..402], &[0x1b, 0x40]);
        // print information: continuous, 54 mm, 200 lines, first page
        let pi = job.windows(3).position(|w| w == [0x1b, 0x69, 0x7a]).unwrap();
        assert_eq!(&job[pi + 3..pi + 13], &[0xc6, 0x0a, 54, 0, 200, 0, 0, 0, 0, 0]);
        // 2 pages × 200 raster lines of 90 bytes
        let lines: Vec<usize> = job.windows(3).enumerate().filter(|(_, w)| *w == [0x67, 0x00, 90]).map(|(i, _)| i).collect();
        assert_eq!(lines.len(), 400);
        // the first raster line sent is the last image row: only x = 0, at head dot 720-130-590 = 0
        let first = &job[lines[0] + 3..lines[0] + 93];
        assert_eq!(first[0], 0x80);
        assert_eq!(first.iter().map(|b| b.count_ones()).sum::<u32>(), 1);
        // the last line of page 1 is image row 0: also the dot at x = 589 → head dot 589
        let last = &job[lines[199] + 3..lines[199] + 93];
        assert_eq!(last[589 / 8], 0x80 >> (589 % 8));
        assert_eq!(*job.last().unwrap(), 0x1a);
        assert!(job.contains(&0x0c), "page break between copies");
    }

    #[test]
    fn die_cut_is_padded_and_checked() {
        let g = geometry("QL", 17.0, 54.0).unwrap();
        let job = ql_job(&[bitmap(165, 300, |_, _| false)], &g, 1, false, Cut::default()).unwrap();
        let pi = job.windows(3).position(|w| w == [0x1b, 0x69, 0x7a]).unwrap();
        assert_eq!(&job[pi + 3..pi + 11], &[0xce, 0x0b, 17, 54, 0x36, 0x02, 0, 0]); // 566 lines
        assert!(ql_job(&[bitmap(165, 600, |_, _| false)], &g, 1, false, Cut::default()).is_err(), "longer than the label");
        assert!(ql_job(&[bitmap(160, 300, |_, _| false)], &g, 1, false, Cut::default()).is_err(), "wrong width");
        assert!(Bitmap::new(8, 2, vec![0]).is_err());
    }

    #[test]
    fn thicken_grows_strokes() {
        let img = bitmap(10, 10, |x, y| x == 5 && y == 5);
        assert!((0..10).all(|y| (0..10).all(|x| img.thicken(0).get(x, y) == img.get(x, y))));
        let t = img.thicken(1);
        let black: Vec<(u32, u32)> = (0..10).flat_map(|y| (0..10).map(move |x| (x, y))).filter(|&(x, y)| t.get(x, y)).collect();
        assert_eq!(black.len(), 9);
        assert!(black.iter().all(|&(x, y)| (4..=6).contains(&x) && (4..=6).contains(&y)));
        // at the edge nothing wraps around
        let e = bitmap(10, 3, |x, y| x == 0 && y == 0).thicken(2);
        assert!(e.get(2, 2) && !e.get(3, 0) && !e.get(9, 0));
    }

    #[test]
    fn dense_doubles_every_row() {
        let g = geometry("QL", 54.0, 0.0).unwrap();
        let img = bitmap(590, 200, |x, y| x == 0 && y == 199);
        let job = ql_job(std::slice::from_ref(&img), &g, 1, true, Cut::default()).unwrap();
        let pi = job.windows(3).position(|w| w == [0x1b, 0x69, 0x7a]).unwrap();
        assert_eq!(&job[pi + 7..pi + 9], &[144, 1], "400 lines");
        assert!(job.windows(4).any(|w| w == [0x1b, 0x69, 0x4b, 0x48]), "high resolution on");
        let lines: Vec<usize> = job.windows(3).enumerate().filter(|(_, w)| *w == [0x67, 0x00, 90]).map(|(i, _)| i).collect();
        assert_eq!(lines.len(), 400);
        // the last image row comes first, twice
        assert_eq!(job[lines[0] + 3], 0x80);
        assert_eq!(job[lines[1] + 3], 0x80);
        assert_eq!(job[lines[2] + 3], 0);
        let g = geometry("QL", 17.0, 54.0).unwrap();
        let job = ql_job(&[bitmap(165, 566, |_, _| false)], &g, 1, true, Cut::default()).unwrap();
        let pi = job.windows(3).position(|w| w == [0x1b, 0x69, 0x7a]).unwrap();
        assert_eq!(u32::from_le_bytes(job[pi + 7..pi + 11].try_into().unwrap()), 1132);
    }

    #[test]
    fn pages_in_turn() {
        // two different PT labels, the set twice: four pages a, b, a, b
        let g = geometry("PT", 12.0, 0.0).unwrap();
        let a = bitmap(70, 100, |_, _| false);
        let b = bitmap(70, 150, |_, _| false);
        let job = pt_job(&[a.clone(), b.clone()], &g, 2, Cut::default()).unwrap();
        let heads: Vec<u32> = job
            .windows(3)
            .enumerate()
            .filter(|(_, w)| *w == [0x1b, 0x69, 0x7a])
            .map(|(i, _)| u32::from_le_bytes(job[i + 7..i + 11].try_into().unwrap()))
            .collect();
        assert_eq!(heads, [100, 150, 100, 150]);
        assert_eq!(job.iter().filter(|b| **b == 0x0c).count() >= 3, true);
        assert_eq!(*job.last().unwrap(), 0x1a);
        // QL: each page checked on its own
        let q = geometry("QL", 62.0, 29.0).unwrap();
        let e = ql_job(&[bitmap(696, 271, |_, _| false), bitmap(696, 400, |_, _| false)], &q, 1, false, Cut::default()).unwrap_err();
        assert!(e.to_string().starts_with("Etikett 2:"), "{e}");
        assert!(pt_job(&[], &g, 1, Cut::default()).is_err());
    }

    #[test]
    fn pt_job_layout() {
        let g = geometry("PT", 12.0, 0.0).unwrap();
        let img = bitmap(70, 100, |x, y| y < 50 && x == 0);
        let job = pt_job(std::slice::from_ref(&img), &g, 1, Cut::default()).unwrap();
        let g_lines = job.windows(4).filter(|w| *w == [0x47, 17, 0, 15]).count();
        assert_eq!(g_lines, 50);
        let first = job.windows(4).position(|w| w == [0x47, 17, 0, 15]).unwrap();
        // pin 29 = byte 3, bit 5
        assert_eq!(job[first + 4 + 3], 0x80 >> 5);
        assert_eq!(job.iter().filter(|b| **b == 0x5a).count() >= 50, true);
        // last row first: the 50 blank rows at the image's end come out first
        let m = job.windows(2).position(|w| w == [0x4d, 0x02]).unwrap();
        assert!(job[m + 2..m + 52].iter().all(|b| *b == 0x5a));
        assert_eq!(&job[m + 52..m + 56], &[0x47, 17, 0, 15]);
        assert_eq!(*job.last().unwrap(), 0x1a);
    }

    #[test]
    fn cut_options_go_into_the_job() {
        let find = |job: &[u8], cmd: u8| job.windows(4).position(|w| w[..3] == [0x1b, 0x69, cmd]).map(|i| job[i + 3]);
        let q = geometry("QL", 62.0, 0.0).unwrap();
        let img = bitmap(696, 300, |_, _| false);
        let each = ql_job(std::slice::from_ref(&img), &q, 1, true, Cut::default()).unwrap();
        assert_eq!((find(&each, 0x4d), find(&each, 0x41), find(&each, 0x4b)), (Some(0x40), Some(1), Some(0x48)));
        let end = ql_job(std::slice::from_ref(&img), &q, 1, false, Cut { every: 0, at_end: true, half: false }).unwrap();
        assert_eq!((find(&end, 0x4d), find(&end, 0x4b)), (Some(0x00), Some(0x08)));
        let none = ql_job(std::slice::from_ref(&img), &q, 1, false, Cut { every: 0, at_end: false, half: true }).unwrap();
        assert_eq!(find(&none, 0x4b), Some(0x00), "QL has no half cutter");
        let three = ql_job(std::slice::from_ref(&img), &q, 1, false, Cut { every: 3, at_end: true, half: false }).unwrap();
        assert_eq!(find(&three, 0x41), Some(3));
        let p = geometry("PT", 12.0, 0.0).unwrap();
        let tape = bitmap(p.dots, 200, |_, _| false);
        let half = pt_job(std::slice::from_ref(&tape), &p, 1, Cut { every: 1, at_end: true, half: true }).unwrap();
        assert_eq!((find(&half, 0x4d), find(&half, 0x41), find(&half, 0x4b)), (Some(0x40), Some(1), Some(0x0c)));
        // a half-cut strip: the full cut only after the last label (ESC i A = labels in the job)
        let strip = pt_job(&[tape.clone(), tape.clone(), tape.clone()], &p, 1, Cut { every: 1, at_end: true, half: true }).unwrap();
        assert_eq!((find(&strip, 0x4d), find(&strip, 0x41), find(&strip, 0x4b)), (Some(0x40), Some(3), Some(0x0c)));
        let long: Vec<Bitmap> = (0..120).map(|_| tape.clone()).collect();
        assert_eq!(find(&pt_job(&long, &p, 1, Cut { every: 1, at_end: true, half: true }).unwrap(), 0x41), Some(99), "ESC i A takes at most 99");
        let chain = pt_job(std::slice::from_ref(&tape), &p, 1, Cut { every: 1, at_end: false, half: false }).unwrap();
        assert_eq!(find(&chain, 0x4b), Some(0x00));
    }
}
