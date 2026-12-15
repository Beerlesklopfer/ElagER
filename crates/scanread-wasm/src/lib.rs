// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

//! The shared code reader (`crates/scanread`) for the browser: the camera window reads
//! codes in a Web Worker (frontend/src/lib/scan.worker.js) and sends only the texts to
//! the server (`/api/scan/resolve`).

use scanread::Gray;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    /// Milliseconds since the epoch (the worker's clock for the time budget).
    #[wasm_bindgen(js_namespace = Date)]
    fn now() -> f64;
}

/// Reads all codes of the grey picture `px` (`w` × `h`, one byte per pixel). `thorough`:
/// with the preprocessing ladder of the server's thorough read, which stops after
/// `budget_ms`. `work_side`: longest side the plain pass works on (0: the server's 2400).
/// Returns format and text of every code one after the other: `[format, text, format, text, …]`.
#[wasm_bindgen]
pub fn read_codes(px: Vec<u8>, w: u32, h: u32, thorough: bool, work_side: u32, budget_ms: f64) -> Vec<String> {
    if w == 0 || h == 0 || px.len() != w as usize * h as usize {
        return Vec::new();
    }
    let g = Gray { w, h, px };
    let side = if work_side == 0 { scanread::WORK_SIDE } else { work_side };
    let codes = if thorough {
        let until = now() + budget_ms;
        scanread::decode_thorough_at(&g, side, &mut || now() >= until)
    } else {
        scanread::decode_at(&g, side)
    };
    codes.into_iter().flat_map(|c| [c.format, c.text]).collect()
}
