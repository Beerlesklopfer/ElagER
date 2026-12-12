// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// "Read code" in the camera window: grabs the frame of the shown camera, has the server
// read all barcodes and 2D codes in it (POST /api/scan) and keeps the latest result.
// Continuous mode looks about every 700 ms, only when the frame changed and with one
// request in flight; a new read beeps and flashes once (the same code again only after
// a few seconds). While reading on its own it keeps the result steady: it waits while the
// user is at the result, a bare unknown code does not push away parts already found, and
// a 1D barcode counts only when two frames in a row read the same.
import { api } from './api.js';
import { currentId, grabGray, roleOf } from './camera.svelte.js';
import { t } from './i18n.svelte.js';

const EVERY_MS = 700;
/** the same code(s) count as new again after this long */
const REPEAT_MS = 4000;
/** mean difference of the 16×12 thumbnails (0…255) below which the frame is the same */
const SAME_FRAME = 3;
/** frame size sent: the overview camera, the microscope (as large as the server reads, WORK_SIDE) */
const SEND_SIDE = 1920;
const SEND_SIDE_MICROSCOPE = 2400;
/** 2D symbologies; every other format is a 1D barcode, which noise fakes more easily */
const TWO_D = new Set(['qrcode', 'datamatrix', 'pdf417', 'aztec', 'maxicode']);

export const scan = $state({
  /** continuous reading on (remembered while the camera window is closed) */
  on: false,
  /** the user is at the result (a booking dialog, mouse or focus on it): continuous reading waits */
  paused: false,
  busy: false,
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

/**
 * Reads the codes of the shown camera's frame now. `force`: also when the frame did not
 * change (button press). Returns true if codes were found.
 */
export async function readNow(force = true) {
  if (scan.busy) return false;
  const id = currentId();
  if (!id) { scan.error = t('scan.no_camera'); return false; }
  const f = grabGray(id, roleOf(id) === 'microscope' ? SEND_SIDE_MICROSCOPE : SEND_SIDE);
  if (!f) return false;
  if (changed(f.sig, lastSig)) sameTries = 0;
  else if (!force && ++sameTries > 1) return false;
  lastSig = f.sig;
  scan.busy = true;
  try {
    // a button press reads thoroughly (preprocessing ladder on the server; from the ladder the server
    // takes 2D codes only, so a 1D barcode still comes from the plain pass alone); continuous reading stays cheap
    let hits = await api.upload(force ? '/scan?thorough=1' : '/scan', pgm(f));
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
