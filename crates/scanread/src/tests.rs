// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

use super::*;
use rxing::Writer;

/// Draws `text` as `format` into `w` × `h` pixels with a white border of 40 pixels.
pub(crate) fn draw(text: &str, format: BarcodeFormat, w: i32, h: i32) -> Gray {
    let m = rxing::MultiFormatWriter.encode(text, &format, w, h).unwrap();
    let (mw, mh) = (m.getWidth(), m.getHeight());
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

/// `small` pasted into a grey `w` × `h` frame with a soft gradient at (`x0`, `y0`).
fn frame_with(small: &Gray, w: u32, h: u32, x0: u32, y0: u32) -> Gray {
    let mut px: Vec<u8> = (0..w * h).map(|i| (100 + ((i % w) * 60 / w) + ((i / w) * 40 / h)) as u8).collect();
    for y in 0..small.h {
        for x in 0..small.w {
            px[((y + y0) * w + x + x0) as usize] = small.px[(y * small.w + x) as usize];
        }
    }
    Gray { w, h, px }
}

/// A frame without a code but with structure everywhere (dark and light blobs of many
/// sizes, like a desk with parts): the whole ladder runs on it.
fn textured(w: u32, h: u32) -> Gray {
    let mut seed = 0x2545_f491u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut px: Vec<u8> = (0..w * h).map(|i| (120 + ((i % w) * 40 / w)) as u8).collect();
    for _ in 0..(w * h / 400) {
        let (cx, cy, r) = (rnd() % w, rnd() % h, 2 + rnd() % 18);
        let v = if rnd() % 2 == 0 { 30 } else { 230 };
        for y in cy.saturating_sub(r)..(cy + r).min(h) {
            for x in cx.saturating_sub(r)..(cx + r).min(w) {
                px[(y * w + x) as usize] = v;
            }
        }
    }
    Gray { w, h, px }
}

/// The JPEG fixtures of the server's tests (tests/fixtures/qr), in grey.
pub(crate) fn fixture(name: &str) -> Gray {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/qr").join(name);
    let bytes = std::fs::read(p).unwrap();
    let mut dec = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(&bytes[..]), DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::Luma));
    dec.decode_headers().unwrap();
    let info = dec.info().unwrap();
    let px = dec.decode().unwrap();
    Gray { w: info.width as u32, h: info.height as u32, px }
}

fn never() -> impl FnMut() -> bool {
    || false
}

fn texts(codes: &[Code]) -> Vec<&str> {
    codes.iter().map(|c| c.text.as_str()).collect()
}

const LCSC_WS2812S: &str = "{pbn:PICK2506210121,on:WM2506210141,pc:C114584,pm:WS2812S,qty:10,mc:,cc:1,pdi:163352065,hp:null,wc:ZH}";
const DIGIKEY: &str = "[)>\u{1e}06\u{1d}P296-1395-5-ND\u{1d}1PSN74HC00N\u{1d}Q25\u{1e}\u{04}";

#[test]
fn reads_qr_datamatrix_code128() {
    for (text, fmt, w, h, name) in [
        ("EL-K22", BarcodeFormat::QR_CODE, 300, 300, "qrcode"),
        (DIGIKEY, BarcodeFormat::DATA_MATRIX, 300, 300, "datamatrix"),
        ("EL-V1234", BarcodeFormat::CODE_128, 600, 160, "code 128"),
    ] {
        let codes = decode(&draw(text, fmt, w, h));
        assert_eq!(codes, vec![Code { format: name.into(), text: text.into() }], "{name}");
    }
}

#[test]
fn reads_two_codes_and_rotated() {
    // a QR code and an EAN 13 side by side
    let a = draw("{pc:C17414,pm:0805W8F1001T5E,qty:100}", BarcodeFormat::QR_CODE, 300, 300);
    let b = draw("4016138112238", BarcodeFormat::EAN_13, 400, 160);
    let (w, h) = (a.w + b.w, a.h.max(b.h));
    let mut px = vec![255u8; (w * h) as usize];
    for (img, x0) in [(&a, 0), (&b, a.w)] {
        for y in 0..img.h {
            for x in 0..img.w {
                px[(y * w + x0 + x) as usize] = img.px[(y * img.w + x) as usize];
            }
        }
    }
    let codes = decode(&Gray { w, h, px });
    let texts: HashSet<_> = codes.iter().map(|c| c.text.as_str()).collect();
    assert!(texts.contains("{pc:C17414,pm:0805W8F1001T5E,qty:100}"), "{codes:?}");
    assert!(texts.contains("4016138112238"), "{codes:?}");
    // a Code 128 turned by 90°
    let c = draw("EL-V7", BarcodeFormat::CODE_128, 500, 140);
    let mut px = vec![0u8; c.px.len()];
    for y in 0..c.h {
        for x in 0..c.w {
            px[(x * c.h + (c.h - 1 - y)) as usize] = c.px[(y * c.w + x) as usize];
        }
    }
    let codes = decode(&Gray { w: c.h, h: c.w, px });
    assert_eq!(codes.first().map(|c| c.text.as_str()), Some("EL-V7"));
}

/// An expired budget: only the first plain pass runs; expiring after the plain passes
/// (stretched, halved) stops the ladder before its first rung.
#[test]
fn ladder_stops_when_expired() {
    let mut calls = 0;
    let mut after_passes = || {
        calls += 1;
        calls > 2
    };
    assert!(decode_thorough(&fixture("qr-lcsc-ws2812s-kantenfilter.jpg"), &mut after_passes).is_empty());
    assert_eq!(calls, 3, "asked before stretched, halved and the first rung");
    let mut after_passes = {
        let mut n = 0;
        move || {
            n += 1;
            n > 2
        }
    };
    assert_eq!(texts(&decode_thorough(&fixture("qr-lcsc-ws2812s.jpg"), &mut after_passes)), [LCSC_WS2812S]);
    let mut always = || true;
    assert!(decode_thorough(&fixture("qr-lcsc-ws2812s-kantenfilter.jpg"), &mut always).is_empty());
}

/// A blurry USB microscope frame (800 × 600 JPEG, warm tint) of an LCSC bag label, the
/// QR code touching the bottom edge (no quiet zone).
#[test]
fn reads_lcsc_label_from_microscope_frame() {
    let g = fixture("qr-lcsc-ws2812s.jpg");
    assert_eq!((g.w, g.h), (800, 600));
    let codes = decode_thorough(&g, &mut never());
    assert_eq!(texts(&codes), [LCSC_WS2812S]);
    assert_eq!(codes[0].format, "qrcode");
}

/// The same label with the GUI's edge filter on ("SW, Kanten"): the plain pass reads
/// nothing, the ladder (doubled, thresholded, quiet zone) does.
#[test]
fn reads_edge_filtered_frame_through_the_ladder() {
    let g = fixture("qr-lcsc-ws2812s-kantenfilter.jpg");
    assert!(decode(&g).is_empty());
    assert_eq!(texts(&decode_thorough(&g, &mut never())), [LCSC_WS2812S]);
    // the browser's button read (larger work side) takes the same way for a small frame
    assert_eq!(texts(&decode_thorough_at(&g, 4096, &mut never())), [LCSC_WS2812S]);
}

/// A small DigiKey Data Matrix (2 pixels per module) in a 3840 × 2160 frame: halved to the
/// server's work side its modules are one pixel and it is lost; in full resolution
/// (the browser's button read) it reads.
#[test]
fn small_datamatrix_needs_full_resolution() {
    let dm = draw(DIGIKEY, BarcodeFormat::DATA_MATRIX, 1, 1);
    let dm = Gray { w: dm.w, h: dm.h, px: dm.px };
    // 2 pixels per module: double the drawn matrix (1 pixel per module)
    let dm = {
        let (w, h) = (dm.w * 2, dm.h * 2);
        let px = (0..w * h).map(|i| dm.px[((i / w / 2) * dm.w + (i % w) / 2) as usize]).collect();
        Gray { w, h, px }
    };
    // odd position: halving mixes neighbouring modules
    let g = frame_with(&dm, 3840, 2160, 1701, 901);
    assert_eq!(texts(&decode_at(&g, 4096)), [DIGIKEY]);
    assert!(decode(&g).is_empty(), "the server's work side should lose it");
}

/// The ladder's picture operations keep sizes and values where they belong.
#[test]
fn ladder_operations() {
    let g = Gray { w: 2, h: 2, px: vec![0, 100, 200, 255] };
    let p = g.padded(1, 9);
    assert_eq!((p.w, p.h), (4, 4));
    assert_eq!(p.px, [9, 9, 9, 9, 9, 0, 100, 9, 9, 200, 255, 9, 9, 9, 9, 9]);
    let d = g.doubled();
    assert_eq!((d.w, d.h, d.px[0], d.px[15]), (4, 4, 0, 255));
    assert_eq!(g.thresholded(150).px, [0, 0, 255, 255]);
    assert_eq!(g.blurred().px, [138; 4]);
    assert_eq!(g.percentile(0.5), 200);
    // nothing to read in an empty picture: no false code
    assert!(decode_thorough(&Gray { w: 64, h: 48, px: vec![128; 64 * 48] }, &mut never()).is_empty());
    assert!(decode(&Gray { w: 64, h: 64, px: vec![255; 64 * 64] }).is_empty());
    assert!(is_2d("qrcode") && is_2d("datamatrix") && !is_2d("code 128") && !is_2d("ean 13"));
}

/// Read times on the fixtures and synthetic full-resolution frames (run with
/// `cargo test -p scanread --release -- --ignored --nocapture timing`). With
/// `SCANREAD_DUMP=<dir>` the synthetic frames are written there as PGM (to time the
/// WebAssembly build on the same pictures).
#[test]
#[ignore]
fn timing() {
    let t = |name: &str, f: &dyn Fn() -> Vec<Code>| {
        let s = std::time::Instant::now();
        let c = f();
        eprintln!("{name}: {} code(s) in {:?}", c.len(), s.elapsed());
    };
    let lcsc = fixture("qr-lcsc-ws2812s.jpg");
    let edge = fixture("qr-lcsc-ws2812s-kantenfilter.jpg");
    t("lcsc 800x600 thorough", &|| decode_thorough(&lcsc, &mut never()));
    t("edge 800x600 thorough", &|| decode_thorough(&edge, &mut never()));
    let dm = draw(DIGIKEY, BarcodeFormat::DATA_MATRIX, 160, 160);
    for (w, h) in [(1920, 1080), (3840, 2160)] {
        let g = frame_with(&dm, w, h, w / 2, h / 2);
        let empty = frame_with(&Gray { w: 1, h: 1, px: vec![128] }, w, h, 0, 0);
        let busy = textured(w, h);
        if let Ok(dir) = std::env::var("SCANREAD_DUMP") {
            for (name, f) in [("dm", &g), ("empty", &empty), ("texture", &busy)] {
                let mut b = format!("P5\n{} {}\n255\n", f.w, f.h).into_bytes();
                b.extend_from_slice(&f.px);
                std::fs::write(std::path::Path::new(&dir).join(format!("{name}-{w}x{h}.pgm")), b).unwrap();
            }
        }
        t(&format!("dm {w}x{h} plain work 2400"), &|| decode(&g));
        t(&format!("dm {w}x{h} thorough full"), &|| decode_thorough_at(&g, 4096, &mut never()));
        t(&format!("empty {w}x{h} plain work 2400"), &|| decode(&empty));
        t(&format!("empty {w}x{h} thorough full"), &|| decode_thorough_at(&empty, 4096, &mut never()));
        t(&format!("texture {w}x{h} plain work 2400"), &|| decode(&busy));
        t(&format!("texture {w}x{h} thorough full"), &|| decode_thorough_at(&busy, 4096, &mut never()));
    }
}
