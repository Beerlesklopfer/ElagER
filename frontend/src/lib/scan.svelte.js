// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// "Read code" in the camera window: grabs the frame of the shown camera, reads all barcodes
// and 2D codes in it in the browser (the server's reader as WebAssembly, in a Web Worker,
// scan.worker.js) and has the server look the texts up (POST /api/scan/resolve); without
// the WebAssembly reader the server reads the frame itself (POST /api/scan). Keeps the
// latest result. Continuous mode looks about every 700 ms, only when the frame changed and
// with one read in flight; a new read beeps and flashes once (the same code again only
// after a few seconds). While reading on its own it keeps the result steady: it waits while
// the user is at the result, a bare unknown code does not push away parts already found,
// and a 1D barcode counts only when two frames in a row read the same.
import { api } from './api.js';
import { currentId, grabGray, roleOf } from './camera.svelte.js';
import { t } from './i18n.svelte.js';

const EVERY_MS = 700;
/** the same code(s) count as new again after this long */
const REPEAT_MS = 4000;
/** mean difference of the 16×12 thumbnails (0…255) below which the frame is the same */
const SAME_FRAME = 3;
/** frame size of continuous reading and of the server: the overview camera, the microscope (the server's WORK_SIDE) */
const SEND_SIDE = 1920;
const SEND_SIDE_MICROSCOPE = 2400;
/** the button read in the browser: the camera's full resolution (up to 4096 × 4096 pixels) */
const FULL_SIDE = 4096;
/** time the preprocessing ladder of a button read may take in the browser (the server allows 1.5 s of its faster CPU) */
const THOROUGH_BUDGET_MS = 3000;
/** 2D symbologies; every other format is a 1D barcode, which noise fakes more easily */
const TWO_D = new Set(['qrcode', 'datamatrix', 'pdf417', 'aztec', 'maxicode']);

export const scan = $state({
  /** continuous reading on (remembered while the camera window is closed) */
  on: false,
  /** the user is at the result (a booking dialog, mouse or focus on it): continuous reading waits */
  paused: false,
  busy: false,
  /** the running read is the button's full-resolution read in the browser */
  full: false,
  /** latest read: [{format, text, meaning, box, candidates}] (stays until the next read with codes) */
  hits: [],
  at: 0,
  /** counts new reads (the window flashes on a change) */
  n: 0,
  /** the latest frame had no code */
  empty: false,
  error: '',
});

let timer = null;
let lastSig = null;
/** reads of a frame that stayed the same (a still frame gets a second try, then waits for a change) */
let sameTries = 0;
let lastKey = '';
let lastAt = 0;
let audio = null;
/** 1D codes of the previous read (format + text): one counts when read twice in a row */
let lastOneD = new Set();

function beep() {
  try {
    audio ??= new AudioContext();
    const o = audio.createOscillator(), g = audio.createGain();
    o.frequency.value = 1760;
    g.gain.setValueAtTime(0.12, audio.currentTime);
    g.gain.exponentialRampToValueAtTime(0.001, audio.currentTime + 0.09);
    o.connect(g).connect(audio.destination);
    o.start();
    o.stop(audio.currentTime + 0.1);
  } catch { /* no audio: the flash is enough */ }
}

const changed = (a, b) => {
  if (!a || !b || a.length !== b.length) return true;
  let d = 0;
  for (let i = 0; i < a.length; i++) d += Math.abs(a[i] - b[i]);
  return d / a.length >= SAME_FRAME;
};

/** A binary PGM of the grey frame (no encoding cost in the browser). */
const pgm = (f) => new Blob([`P5\n${f.w} ${f.h}\n255\n`, f.gray], { type: 'image/x-portable-graymap' });

// --- the reader in the browser (WebAssembly in a worker) ---------------------------------
let worker = null;
/** false once the reader could not be loaded: reading stays on the server for this session */
let local = true;
let seq = 0;
const pending = new Map();

function startWorker() {
  if (worker || !local) return worker;
  try {
    worker = new Worker(new URL('./scan.worker.js', import.meta.url), { type: 'module' });
  } catch (e) {
    noLocal(e);
    return null;
  }
  worker.onmessage = (e) => {
    const p = pending.get(e.data.id);
    pending.delete(e.data.id);
    p?.resolve(e.data);
  };
  worker.onerror = (e) => {
    // the worker itself failed (module not loadable): every open request goes to the server
    noLocal(e.message || e);
    for (const p of pending.values()) p.resolve({ unavailable: true });
    pending.clear();
  };
  return worker;
}

function noLocal(why) {
  if (local) console.info('Code-Leser im Browser nicht verfügbar, der Server liest:', why);
  local = false;
  worker?.terminate();
  worker = null;
}

function ask(msg, transfer = []) {
  const w = startWorker();
  if (!w) return Promise.resolve({ unavailable: true });
  const id = ++seq;
  return new Promise((resolve) => {
    pending.set(id, { resolve });
    w.postMessage({ id, ...msg }, transfer);
  });
}

/** Loads the reader when the camera window opens (not with the page). */
export function prepareScanner() {
  if (local && !worker) ask({ warm: true }).then((r) => { if (r.unavailable) noLocal(r.error); });
}

/**
 * The codes of frame `f` read in the browser, or null when that is not possible (the
 * caller asks the server).
 */
async function readLocal(f, thorough) {
  if (!local) return null;
  const r = await ask({ gray: f.gray.buffer, w: f.w, h: f.h, thorough, workSide: thorough ? FULL_SIDE : 0, budgetMs: THOROUGH_BUDGET_MS }, [f.gray.buffer]);
  if (r.unavailable) { noLocal(r.error); return null; }
  if (r.trap) {
    // this frame broke the reader: a new worker for the next read, the server reads this one
    console.warn('Code-Leser im Browser abgebrochen:', r.error);
    worker?.terminate();
    worker = null;
    return null;
  }
  return r.codes;
}

/**
 * Reads the codes of the shown camera's frame now. `force`: also when the frame did not
 * change (button press). Returns true if codes were found.
 */
export async function readNow(force = true) {
  if (scan.busy) return false;
  const id = currentId();
  if (!id) { scan.error = t('scan.no_camera'); return false; }
  const side = roleOf(id) === 'microscope' ? SEND_SIDE_MICROSCOPE : SEND_SIDE;
  // a button press reads the full camera resolution in the browser (small Data Matrix codes)
  const f = grabGray(id, force && local ? FULL_SIDE : side);
  if (!f) return false;
  if (changed(f.sig, lastSig)) sameTries = 0;
  else if (!force && ++sameTries > 1) return false;
  lastSig = f.sig;
  scan.busy = true;
  scan.full = force && local;
  try {
    // a button press reads thoroughly (preprocessing ladder; from the ladder only 2D codes
    // count, so a 1D barcode still comes from the plain pass alone); continuous reading stays cheap.
    // The browser reads, the server only looks the texts up; without the reader in the
    // browser the server reads a frame of its size (a new one: the grabbed one went to the worker).
    const tried = local;
    const codes = tried ? await readLocal(f, force) : null;
    let hits = [];
    if (codes) {
      if (codes.length) hits = await api.post('/scan/resolve', { codes });
    } else {
      const g = tried ? grabGray(id, side) : f;
      if (g) hits = await api.upload(force ? '/scan?thorough=1' : '/scan', pgm(g));
    }
    scan.error = '';
    // a 1D code read alone may be texture: on its own, reading waits for a second frame
    const oneD = (h) => !TWO_D.has(h.format);
    const idOf = (h) => `${h.format}\n${h.text}`;
    const seen = lastOneD;
    lastOneD = new Set(hits.filter(oneD).map(idOf));
    if (!force) hits = hits.filter((h) => !oneD(h) || seen.has(idOf(h)));
    scan.empty = !hits.length;
    if (!hits.length) return false;
    // an unknown plain code (no label, no part) does not push away parts already shown
    const bare = (h) => h.meaning.kind === 'plain' && !h.candidates.length;
    if (!force && hits.every(bare) && scan.hits.some((h) => h.candidates.length)) return false;
    const key = hits.map((h) => h.text).sort().join('\n');
    const now = Date.now();
    const fresh = key !== lastKey || now - lastAt > REPEAT_MS;
    lastAt = now;
    if (fresh || force) {
      scan.hits = hits;
      scan.at = now;
    }
    if (fresh) {
      lastKey = key;
      scan.n++;
      beep();
    }
    return true;
  } catch (e) {
    scan.error = e.message;
    return false;
  } finally {
    scan.busy = false;
    scan.full = false;
  }
}

/** Looks the shown codes up again (stock and places after a booking). */
export async function refreshHits() {
  if (!scan.hits.length) return;
  const shown = scan.hits;
  try {
    const hits = await api.post('/scan/resolve', { codes: shown.map((h) => ({ format: h.format, text: h.text })) });
    if (scan.hits === shown) scan.hits = hits;
  } catch (e) { scan.error = e.message; }
}

/** Continuous reading on or off. */
export function setContinuous(on) {
  scan.on = on;
  run(on);
}

/** Starts or stops the timer of continuous reading (the camera window closes: stops, keeps `on`). */
export function run(on) {
  clearInterval(timer);
  timer = null;
  lastSig = null;
  lastOneD = new Set();
  if (on) timer = setInterval(() => { if (!scan.busy && !scan.paused && !document.hidden) readNow(false); }, EVERY_MS);
}

export function clearHits() {
  scan.hits = [];
  scan.empty = false;
  lastKey = '';
}
