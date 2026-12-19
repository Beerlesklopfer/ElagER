// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Reads the codes of a grey camera frame off the main thread with the server's own reader
// (crates/scanread, built to WebAssembly by scripts/build-scanread.mjs into ./scanread/).
// A build without it (ELAGER_SKIP_WASM=1) has no module here: every request then answers
// `unavailable` and the camera window asks the server (/api/scan).
//
// In:  {id, gray: ArrayBuffer, w, h, thorough, workSide, budgetMs} | {id, warm: true} (load only)
// Out: {id, codes: [{format, text}], ms} | {id, ready: true} | {id, unavailable: true, error} (no reader)
//      | {id, trap: true, error} (the reader failed on this frame)

// optional: empty when the WebAssembly build was skipped
const glue = import.meta.glob('./scanread/scanread_wasm.js');
const binary = import.meta.glob('./scanread/scanread_wasm_bg.wasm', { query: '?url', import: 'default' });

let ready = null;

function load() {
  ready ??= (async () => {
    const [js] = Object.values(glue), [url] = Object.values(binary);
    if (!js || !url) throw new Error('Code-Leser (WebAssembly) nicht mitgebaut');
    const mod = await js();
    // wasm-bindgen streams the module and falls back to an ArrayBuffer when the server
    // does not send application/wasm
    await mod.default({ module_or_path: await url() });
    return mod;
  })();
  return ready;
}

self.onmessage = async (e) => {
  const { id, warm, gray, w, h, thorough, workSide, budgetMs } = e.data;
  let mod;
  try {
    mod = await load();
  } catch (err) {
    self.postMessage({ id, unavailable: true, error: String(err?.message || err) });
    return;
  }
  if (warm) {
    self.postMessage({ id, ready: true });
    return;
  }
  try {
    const t0 = performance.now();
    const flat = mod.read_codes(new Uint8Array(gray), w, h, !!thorough, workSide ?? 0, budgetMs ?? 0);
    const codes = [];
    for (let i = 0; i + 1 < flat.length; i += 2) codes.push({ format: flat[i], text: flat[i + 1] });
    self.postMessage({ id, codes, ms: Math.round(performance.now() - t0) });
  } catch (err) {
    // a trap (e.g. out of memory) leaves the instance unusable: the window starts a new worker
    self.postMessage({ id, trap: true, error: String(err?.message || err) });
  }
};
