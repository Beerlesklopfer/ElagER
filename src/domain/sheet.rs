// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! Labels on sheets of paper, printed by an office printer through CUPS: the
//! contents list of a box at the real size of its lid, cut out along its
//! outline, or compartment labels as a grid to cut.
//!
//! A printer with `anschluss` = `cups` names its queue in `adresse` (as
//! `lpstat -e` lists them). The paper is the printer's medium of series `A4`
//! (width × length in mm), else A4. Every page is drawn by the server at 300
//! dpi and sent as a PDF of one black-and-white image per page, at 100 %
//! (`print-scaling=none`), so a label keeps its size in mm.

use super::render::{self, dots, At, Canvas, Job, Layout, Mask, SHEET};
use super::{invalid, not_found};
use crate::db::{Db, Row, RowExt};
use anyhow::{anyhow, Context, Result};
use std::io::Write;
use std::process::{Command, Stdio};

/// Resolution of a sheet
pub const DPI: u32 = 300;
/// Unprinted border around the page (most office printers leave 4–5 mm)
const MARGIN_MM: f64 = 5.0;
/// Paper at most (mm): A3 with some room, about 15 Mpx a page at 300 dpi
const MAX_PAPER: (f64, f64) = (330.0, 500.0);
/// How long lp and lpstat may take (a remote cupsd that does not answer)
const CUPS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// The connection of an office printer
pub const CUPS: &str = "cups";

/// The paper of a sheet printer (mm).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paper {
    pub w: f64,
    pub h: f64,
}

impl Default for Paper {
    fn default() -> Self {
        Paper { w: 210.0, h: 297.0 }
    }
}

/// A printer that prints on sheets of paper: its connection is a CUPS queue
/// (the series alone does not count, it is not guarded like the address).
pub fn is_sheet_printer(p: &Row) -> bool {
    p.text("anschluss").is_some_and(|a| a.trim().eq_ignore_ascii_case(CUPS))
}

/// The paper of a medium, if it is one (series A4 with width and length, at
/// most A3 with some room).
pub fn paper_of(medium: &Row) -> Option<Paper> {
    medium.text("serie").filter(|s| s.trim().eq_ignore_ascii_case(SHEET))?;
    let mm = |k: &str, max: f64| medium.float(k).filter(|v| *v >= 50.0 && *v <= max);
    Some(Paper { w: mm("breite", MAX_PAPER.0)?, h: mm("laenge", MAX_PAPER.1)? })
}

/// The laid-out pages of a job: whole sheets, and where compartment labels sit.
pub struct Sheets {
    pub pages: Vec<Mask>,
    pub at: Vec<At>,
    pub warn: Option<&'static str>,
}

/// Warning: the label was larger than the paper and fills the page instead
pub const SHRUNK: &str = "verkleinert";

/// Lays a label out on sheets: a single label at its size in mm (turned if it
/// only fits that way) with its outline to cut along; compartment labels as a
/// grid filling the printable area, page after page.
pub fn lay_out(job: &Job, paper: Paper) -> Result<Sheets> {
    let (pw_mm, ph_mm) = (paper.w - 2.0 * MARGIN_MM, paper.h - 2.0 * MARGIN_MM);
    if pw_mm < 20.0 || ph_mm < 20.0 || paper.w > MAX_PAPER.0 || paper.h > MAX_PAPER.1 {
        return Err(anyhow!("Papier {} × {} mm geht nicht (höchstens {} × {} mm)", paper.w, paper.h, MAX_PAPER.0, MAX_PAPER.1));
    }
    let (sw, sh, m) = (dots(paper.w, DPI), dots(paper.h, DPI), dots(MARGIN_MM, DPI));
    let mut job = job.clone();
    job.layout.bounded()?;
    let outline = job.umriss.unwrap_or(!matches!(job.layout, Layout::Projekt { .. }));
    if let Layout::Fach { cells, fw, fh, .. } = &job.layout {
        let fw = fw.unwrap_or(27.0).clamp(5.0, pw_mm.min(300.0));
        let fh = fh.unwrap_or(12.0).clamp(5.0, ph_mm.min(300.0));
        // the total area is bounded by fach_pages (about 7 full A4 pages a job)
        let (canvases, at) = render::fach_pages(cells, dots(pw_mm, DPI), DPI, false, None, fw, fh, false, outline, dots(ph_mm, DPI))?;
        let drawn: Vec<Mask> = canvases.iter().map(Canvas::mask).collect();
        drop(canvases);
        let warn = drawn.iter().find_map(|d| d.warn);
        let pages = drawn.iter().map(|d| place(sw, sh, d, m, m, false)).collect();
        let at = at.into_iter().map(|a| At { x: a.x + m, y: a.y + m, ..a }).collect();
        return Ok(Sheets { pages, at, warn });
    }
    // default: a contents list as wide as a small lid, others like a 62 mm label
    let w = job.breite.unwrap_or(if matches!(job.layout, Layout::Inhalt { .. }) { 100.0 } else { 62.0 }).max(10.0);
    let h = job.hoehe.or(job.laenge).unwrap_or_else(|| render::default_length_across(&job.layout, w)).max(10.0);
    // larger than the paper either way (a big case's lid): the whole printable
    // area in landscape, with its outline
    let (w, h, turned, shrunk) = if w <= pw_mm && h <= ph_mm {
        (w, h, false, false)
    } else if h <= pw_mm && w <= ph_mm {
        (w, h, true, false)
    } else {
        (pw_mm.max(ph_mm), pw_mm.min(ph_mm), pw_mm < ph_mm, true)
    };
    let r = render::render(&job, render::Geometry { serie: SHEET, dots: dots(w, DPI), length: Some(dots(h, DPI)), dpi: DPI }, 0)?;
    let label = r.send.into_iter().next().ok_or_else(|| anyhow!("Das Etikett hat nichts zu drucken"))?;
    let label = if turned { label.rotate() } else { label };
    let warn = if shrunk { Some(SHRUNK) } else { r.warn };
    Ok(Sheets { pages: vec![place(sw, sh, &label, m, m, outline || shrunk)], at: Vec::new(), warn })
}

/// A sheet with a label at (x, y); `frame`: a cut line just outside its edge,
/// so cutting along it leaves the label at its full size.
fn place(sw: u32, sh: u32, label: &Mask, x: u32, y: u32, frame: bool) -> Mask {
    let (sw_, sh_) = (sw as usize, sh as usize);
    let mut m = vec![0u8; sw_ * sh_];
    for ly in 0..label.h as usize {
        let ty = y as usize + ly;
        if ty >= sh_ {
            break;
        }
        for lx in 0..label.w as usize {
            let tx = x as usize + lx;
            if tx < sw_ && label.m[ly * label.w as usize + lx] != 0 {
                m[ty * sw_ + tx] = 1;
            }
        }
    }
    if frame {
        // 2 dots (0.17 mm) wide, outside the label
        let (x0, y0) = (x as i64 - 2, y as i64 - 2);
        let (x1, y1) = (x as i64 + label.w as i64 + 1, y as i64 + label.h as i64 + 1);
        let mut set = |px: i64, py: i64| {
            if px >= 0 && py >= 0 && (px as usize) < sw_ && (py as usize) < sh_ {
                m[py as usize * sw_ + px as usize] = 1;
            }
        };
        for t in 0..2 {
            for px in x0..=x1 {
                set(px, y0 + t);
                set(px, y1 - t);
            }
            for py in y0..=y1 {
                set(x0 + t, py);
                set(x1 - t, py);
            }
        }
    }
    Mask { w: sw, h: sh, m, keep: None, warn: None }
}

/// A PDF with one page per sheet, each the sheet's image at the paper's size.
pub fn pdf(pages: &[Mask], paper: Paper) -> Vec<u8> {
    use flate2::{write::ZlibEncoder, Compression};
    let pt = |mm: f64| mm / 25.4 * 72.0;
    let (wpt, hpt) = (pt(paper.w), pt(paper.h));
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets: Vec<usize> = Vec::new();
    let n = pages.len();
    // objects: 1 catalog, 2 page tree, then per page: page, contents, image
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 3 + 3 * i)).collect();
    let mut obj = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    obj(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    obj(&mut out, format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")).as_bytes());
    for (i, p) in pages.iter().enumerate() {
        let (contents, image) = (4 + 3 * i, 5 + 3 * i);
        obj(
            &mut out,
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {wpt:.2} {hpt:.2}] /Resources << /XObject << /Im0 {image} 0 R >> >> /Contents {contents} 0 R >>").as_bytes(),
        );
        let draw = format!("q {wpt:.2} 0 0 {hpt:.2} 0 0 cm /Im0 Do Q");
        obj(&mut out, format!("<< /Length {} >>\nstream\n{draw}\nendstream", draw.len()).as_bytes());
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        // 1 bit per dot, rows padded to bytes; a set bit is black (Decode [1 0])
        let _ = z.write_all(&p.bits());
        let data = z.finish().unwrap_or_default();
        let mut body = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /DeviceGray /BitsPerComponent 1 /Decode [1 0] /Filter /FlateDecode /Length {} >>\nstream\n",
            p.w,
            p.h,
            data.len()
        )
        .into_bytes();
        body.extend_from_slice(&data);
        body.extend_from_slice(b"\nendstream");
        obj(&mut out, &body);
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes());
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).as_bytes());
    out
}

/// A CUPS queue name as `lp -d` takes it (no option, no path).
fn queue_name(q: &str) -> Result<&str> {
    let q = q.trim();
    if q.is_empty() || q.len() > 127 || q.starts_with('-') || !q.chars().all(|c| c.is_ascii_alphanumeric() || "-_.@".contains(c)) {
        return Err(invalid(format!("„{q}“ ist kein Name einer Druckerwarteschlange (lpstat -e)")));
    }
    Ok(q)
}

/// Runs a CUPS command (with `input` on its standard input), killed after
/// CUPS_TIMEOUT: an unreachable cupsd must not hold the server's threads.
fn run(cmd: &str, args: &[&str], input: Option<&[u8]>) -> Result<std::process::Output> {
    let mut child = Command::new(cmd)
        .env("LC_ALL", "C")
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("{cmd} fehlt (CUPS installiert?)"))?;
    if let Some(data) = input {
        // written from a thread: a full pipe must not block the timeout below
        let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("{cmd}: keine Eingabe"))?;
        let data = data.to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }
    // read while it runs: a full pipe would stall the command
    fn drain<R: std::io::Read + Send + 'static>(r: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        })
    }
    let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() > CUPS_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow!("{cmd} antwortet nicht (CUPS erreichbar?)"));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    Ok(std::process::Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

/// The queues CUPS offers (`lpstat -e`); none if CUPS is missing.
pub fn queues() -> Vec<String> {
    let Ok(o) = run("lpstat", &["-e"], None) else { return vec![] };
    String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|q| queue_name(q).is_ok()).map(String::from).collect()
}

/// Refuses a queue CUPS does not know or that is stopped.
fn check_queue(q: &str) -> Result<()> {
    let o = run("lpstat", &["-p", q], None)?;
    let text = String::from_utf8_lossy(&o.stdout);
    if !o.status.success() || text.trim().is_empty() {
        return Err(invalid(format!("Die Druckerwarteschlange „{q}“ gibt es nicht (lpstat -e)")));
    }
    // "printer Q disabled since …" (C locale)
    if text.lines().any(|l| l.starts_with(&format!("printer {q} disabled"))) {
        return Err(super::conflict(format!("Die Druckerwarteschlange „{q}“ ist angehalten (cupsenable {q})")));
    }
    Ok(())
}

/// Whether a queue takes jobs, and a sentence saying so (for the print dialog).
pub async fn queue_state(q: &str) -> (bool, String) {
    let q = match queue_name(q) {
        Ok(q) => q.to_string(),
        Err(e) => return (false, e.to_string()),
    };
    match tokio::task::spawn_blocking({
        let q = q.clone();
        move || check_queue(&q)
    })
    .await
    {
        Ok(Ok(())) => (true, format!("Druckerwarteschlange „{q}“ bereit")),
        Ok(Err(e)) => (false, e.to_string()),
        Err(e) => (false, e.to_string()),
    }
}

/// Hands a PDF to CUPS at 100 %.
fn lp(q: &str, pdf: &[u8], copies: u32) -> Result<String> {
    let n = copies.to_string();
    let o = run("lp", &["-d", q, "-n", &n, "-o", "print-scaling=none", "-o", "fit-to-page=false", "-t", "ElagER"], Some(pdf))?;
    if !o.status.success() {
        return Err(anyhow!("lp: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    // "request id is Queue-12 (1 file(s))"
    Ok(String::from_utf8_lossy(&o.stdout).split_whitespace().nth(3).unwrap_or_default().to_string())
}

/// The paper for a job: the medium given or the printer's, if it is a sheet.
async fn paper(db: &Db, medium_id: Option<i64>) -> Result<Paper> {
    let Some(id) = medium_id else { return Ok(Paper::default()) };
    let m = crate::db::crud::get(db, "elager_medium", id).await?.ok_or_else(|| not_found(format!("Medium #{id} nicht gefunden")))?;
    Ok(paper_of(&m).unwrap_or_default())
}

/// Prints a label on a sheet printer.
pub async fn print(db: &Db, printer: &Row, req: &super::printers::PrintRequest) -> Result<super::printers::PrintReport> {
    let q = queue_name(&printer.text("adresse").unwrap_or_default())?.to_string();
    let paper = paper(db, req.medium_id.or(printer.int("medium_id"))).await?;
    let copies = req.copies.unwrap_or(1).clamp(1, 50) as u32;
    // drawn and encoded under the permit: a sheet takes some MB a page
    let _permit = render::DRAWING.acquire().await?;
    let job = req.etikett.clone();
    let (id, bytes, n, warn) = tokio::task::spawn_blocking(move || -> Result<(String, usize, usize, Option<&'static str>)> {
        let s = lay_out(&job, paper)?;
        if s.pages.is_empty() {
            return Err(invalid("Das Etikett hat nichts zu drucken (keine Fächer gewählt?)"));
        }
        let doc = pdf(&s.pages, paper);
        let (n, warn) = (s.pages.len(), s.warn);
        drop(s);
        check_queue(&q)?;
        Ok((lp(&q, &doc, copies)?, doc.len(), n, warn))
    })
    .await?
    .map_err(|e| match e.downcast_ref::<super::DomainError>() {
        Some(_) => e,
        None => invalid(format!("Drucken über CUPS fehlgeschlagen: {e:#}")),
    })?;
    let name = printer.text("bezeichnung").unwrap_or_default();
    let what = if n * copies as usize == 1 { "1 Seite".to_string() } else { format!("{} Seiten", n * copies as usize) };
    let job = if id.is_empty() { String::new() } else { format!(" (Auftrag {id})") };
    Ok(super::printers::PrintReport { meldung: format!("{what} an {name} gesendet{job}"), warnung: warn.map(super::printers::warning_text), kopien: copies.min(255) as u8, bytes })
}

/// The sheets of a label as the printer prints them.
pub async fn preview(db: &Db, medium_id: Option<i64>, job: &Job) -> Result<super::printers::Preview> {
    use base64::Engine;
    let paper = paper(db, medium_id).await?;
    let _permit = render::DRAWING.acquire().await?;
    let job = job.clone();
    let (seiten, at, warn) = tokio::task::spawn_blocking(move || -> Result<_> {
        let s = lay_out(&job, paper)?;
        let seiten = s
            .pages
            .iter()
            .map(|m| Ok(super::printers::PreviewPage { width: m.w, height: m.h, png: base64::engine::general_purpose::STANDARD.encode(m.png()?) }))
            .collect::<Result<Vec<_>>>()?;
        Ok((seiten, s.at, s.warn))
    })
    .await??;
    Ok(super::printers::Preview { seiten, at, warnung: warn.map(super::printers::warning_text), dpi: DPI, dots: dots(paper.w, DPI), laenge: dots(paper.h, DPI) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(v: serde_json::Value) -> Job {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn lid_at_real_size_with_cut_line() {
        let j = job(serde_json::json!({"art": "inhalt", "title": "Kiste 20", "cols": 2, "rows": 2, "breite": 100, "hoehe": 80}));
        let s = lay_out(&j, Paper::default()).unwrap();
        assert_eq!(s.pages.len(), 1);
        let p = &s.pages[0];
        assert_eq!((p.w, p.h), (dots(210.0, DPI), dots(297.0, DPI)));
        // the cut line lies just outside the 100 × 80 mm label
        let (m, w, h) = (dots(MARGIN_MM, DPI) as usize, dots(100.0, DPI) as usize, dots(80.0, DPI) as usize);
        let at = |x: usize, y: usize| p.m[y * p.w as usize + x];
        assert_eq!(at(m - 1, m + h / 2), 1);
        assert_eq!(at(m + w, m + h / 2), 1);
        assert_eq!(at(m + w / 2, m + h), 1);
        assert_eq!(at(m + w + 3, m + h / 2), 0);
        // no frame asked for: none
        let j = job(serde_json::json!({"art": "kiste", "title": "K", "breite": 100, "hoehe": 30, "umriss": false}));
        let s = lay_out(&j, Paper::default()).unwrap();
        assert_eq!(s.pages[0].m[(m - 1) * s.pages[0].w as usize + m + 10], 0);
    }

    #[test]
    fn too_wide_turns_too_big_is_refused() {
        // 250 × 150 mm only fits turned
        let j = job(serde_json::json!({"art": "kiste", "title": "Groß", "breite": 250, "hoehe": 150}));
        assert!(lay_out(&j, Paper::default()).is_ok());
        // larger either way: the whole page in landscape, outlined, with a warning
        let j = job(serde_json::json!({"art": "inhalt", "title": "Koffer", "breite": 455, "hoehe": 355, "cols": 8, "rows": 6, "umriss": false}));
        let s = lay_out(&j, Paper::default()).unwrap();
        assert_eq!(s.warn, Some(SHRUNK));
        let p = &s.pages[0];
        let (m, w, h) = (dots(MARGIN_MM, DPI) as usize, dots(200.0, DPI) as usize, dots(287.0, DPI) as usize);
        let at = |x: usize, y: usize| p.m[y * p.w as usize + x];
        // turned onto the portrait sheet: 200 mm across, 287 mm down, framed
        assert_eq!(at(m - 1, m + h / 2), 1);
        assert_eq!(at(m + w, m + h / 2), 1);
        assert_eq!(at(m + w / 2, m + h), 1);
    }

    #[test]
    fn compartment_labels_fill_pages() {
        let cells: Vec<serde_json::Value> = (1..=60).map(|i| serde_json::json!({"nr": i, "text": "Teil"})).collect();
        let j = job(serde_json::json!({"art": "fach", "cells": cells, "fw": 40, "fh": 15}));
        let s = lay_out(&j, Paper::default()).unwrap();
        // 5 across, 19 down on 200 × 287 mm: one page, all inside the margins
        assert_eq!(s.pages.len(), 1);
        assert_eq!(s.at.len(), 60);
        let m = dots(MARGIN_MM, DPI);
        assert!(s.at.iter().all(|a| a.x >= m && a.y >= m && a.x + a.w <= dots(210.0 - MARGIN_MM, DPI) && a.y + a.h <= dots(297.0 - MARGIN_MM, DPI)));
    }

    #[test]
    fn pdf_is_well_formed() {
        let s = lay_out(&job(serde_json::json!({"art": "kiste", "title": "K"})), Paper::default()).unwrap();
        let doc = pdf(&s.pages, Paper::default());
        let find = |what: &[u8]| doc.windows(what.len()).rposition(|w| w == what).unwrap();
        assert!(doc.starts_with(b"%PDF-1.4") && doc.ends_with(b"%%EOF\n"));
        let mb = b"/MediaBox [0 0 595.28 841.89]";
        assert!(doc.windows(mb.len()).any(|w| w == mb));
        // the cross-reference table points at the objects
        let tail = String::from_utf8(doc[find(b"startxref\n") + 10..].to_vec()).unwrap();
        let xref: usize = tail.lines().next().unwrap().parse().unwrap();
        let table = String::from_utf8(doc[xref..find(b"trailer")].to_vec()).unwrap();
        assert!(table.starts_with("xref\n0 6\n"));
        for (i, line) in table.lines().skip(3).enumerate() {
            let off: usize = line[..10].parse().unwrap();
            assert!(doc[off..].starts_with(format!("{} 0 obj", i + 1).as_bytes()), "{i}");
        }
    }

    /// SHEET_DUMP=dir cargo test dump_sheets -- --ignored: PDFs to look at
    #[test]
    #[ignore]
    fn dump_sheets() {
        let dir = std::env::var("SHEET_DUMP").expect("SHEET_DUMP");
        let names = ["LED rot 3 mm", "", "BC547", "Widerstände 10k", "", "PCF8574"];
        let cells: Vec<serde_json::Value> = (1..=12)
            .map(|i| serde_json::json!({"nr": i, "text": names[i % 6], "col": (i - 1) % 4 + 1, "row": (i - 1) / 4 + 1, "w": 1, "h": 1, "blocked": i == 6}))
            .collect();
        let lid = job(serde_json::json!({"art": "inhalt", "title": "Kiste 20", "cols": 4, "rows": 3, "cells": cells, "breite": 120, "hoehe": 85}));
        let fach = job(serde_json::json!({"art": "fach", "cells": cells, "fw": 40, "fh": 15}));
        for (name, j) in [("deckel", lid), ("fach", fach)] {
            let s = lay_out(&j, Paper::default()).unwrap();
            std::fs::write(format!("{dir}/{name}.pdf"), pdf(&s.pages, Paper::default())).unwrap();
        }
    }

    #[test]
    fn paper_and_printer_kinds() {
        use crate::db::Value;
        let row = |kv: &[(&str, Value)]| -> Row { kv.iter().map(|(k, v)| (k.to_string(), v.clone())).collect() };
        let a4 = row(&[("serie", Value::Text("A4".into())), ("breite", Value::Float(210.0)), ("laenge", Value::Float(297.0))]);
        assert_eq!(paper_of(&a4), Some(Paper::default()));
        let huge = row(&[("serie", Value::Text("A4".into())), ("breite", Value::Float(1000.0)), ("laenge", Value::Float(1000.0))]);
        assert_eq!(paper_of(&huge), None);
        let tape = row(&[("serie", Value::Text("QL".into())), ("breite", Value::Float(62.0))]);
        assert_eq!(paper_of(&tape), None);
        // only the connection makes an office printer, not the series
        assert!(is_sheet_printer(&row(&[("anschluss", Value::Text("cups".into()))])));
        assert!(!is_sheet_printer(&row(&[("anschluss", Value::Text("netz".into())), ("serie", Value::Text("A4".into()))])));
        // a label wider than any paper fills the page
        let j = job(serde_json::json!({"art": "kiste", "title": "K", "breite": 400, "hoehe": 400}));
        assert!(lay_out(&j, Paper::default()).is_ok_and(|s| s.warn == Some(SHRUNK)));
    }

    #[test]
    fn queue_names() {
        assert!(queue_name("ECOSYS_M6526cdn").is_ok());
        assert!(queue_name("-o evil").is_err());
        assert!(queue_name("../x").is_err());
        assert!(queue_name("").is_err());
    }
}
