// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Cameras of this workstation, shared with the AI (camera_snapshot): the user picks
// the cameras in the camera popup (header button); their streams stay open in hidden video elements so
// a picture can be taken on whatever page the tab shows. Browsers allow cameras only
// in a secure context (https:// or localhost).

import { t } from './i18n.svelte.js';
import { session } from './session.svelte.js';
import { selectedCamera } from './camerasel.js';

const KEY = 'elager.cameras';
const KEY_ENHANCE = 'elager.cameras.enhance';
const KEY_ROLES = 'elager.cameras.roles';
const KEY_CURRENT = 'elager.cameras.current';
/** the Claude API takes at most 5 MB of base64 per picture: 3.75 MB raw (server limit, too) */
const MAX_BYTES = (5 * 1024 * 1024 / 4) * 3;

export const camera = $state({
  /** available video inputs: {id, label} */
  devices: [],
  /** device ids the user switched on (remembered in this browser) */
  chosen: loadChosen(),
  /** device ids whose pictures are enhanced for reading chip markings (grey, contrast, edges) */
  enhance: loadChosen(KEY_ENHANCE),
  /** device ids with a running stream */
  live: [],
  /** the camera shown big in the camera window (code reading and the AI chat use it); a label */
  current: localStorage.getItem(KEY_CURRENT) || '',
  /** cameras by role, remembered by device label: { overview, microscope } */
  roles: loadRoles(),
  /** the browser revealed the names (the user allowed a camera once) */
  named: false,
  error: '',
  supported: typeof navigator !== 'undefined' && !!navigator.mediaDevices?.getUserMedia,
  secure: typeof window !== 'undefined' && window.isSecureContext,
});

/** device id → {stream, video} */
const streams = new Map();
/** device id → pending open (one getUserMedia per camera at a time) */
const opening = new Map();
/** cameras allowed at all (remote control on); a stream that arrives after switching off is stopped */
let enabled = false;
/** cameras the user (or the remembered choice) wants on; an open that was given up is stopped */
const wanted = new Set();
let onChange = () => {};

function loadChosen(key = KEY) {
  try {
    const v = JSON.parse(localStorage.getItem(key) || '[]');
    return Array.isArray(v) ? v.filter((x) => typeof x === 'string').slice(0, 4) : [];
  } catch { return []; }
}

function loadRoles() {
  try {
    const v = JSON.parse(localStorage.getItem(KEY_ROLES) || '{}');
    return { overview: typeof v.overview === 'string' ? v.overview : '', microscope: typeof v.microscope === 'string' ? v.microscope : '' };
  } catch { return { overview: '', microscope: '' }; }
}

function saveChosen() {
  localStorage.setItem(KEY, JSON.stringify(camera.chosen));
}

/** Called after cameras went on or off (the remote control reports them). */
export function onCameraChange(fn) { onChange = fn; }

/** Switches the marking enhancement of one camera (remembered in this browser). */
export function setEnhance(id, on) {
  camera.enhance = on ? [...new Set([...camera.enhance, id])].slice(0, 8) : camera.enhance.filter((x) => x !== id);
  localStorage.setItem(KEY_ENHANCE, JSON.stringify(camera.enhance));
}

/** Names of the running cameras, in the order the AI addresses them. */
export function cameraNames() {
  return camera.live.map((id, i) => camera.devices.find((d) => d.id === id)?.label || t('camera.fallback', { n: i + 1 }));
}

/** The stream of a running camera (for the preview in the camera popup). */
export function cameraStream(id) { return streams.get(id)?.stream ?? null; }

/** Lists the cameras; their names are known only once the user allowed one. */
export async function refreshDevices() {
  if (!camera.supported) return;
  try {
    const all = await navigator.mediaDevices.enumerateDevices();
    const vids = all.filter((d) => d.kind === 'videoinput');
    camera.named = vids.some((d) => d.label);
    camera.devices = vids.map((d, i) => ({ id: d.deviceId, label: d.label || t('camera.fallback', { n: i + 1 }) }));
  } catch (e) { camera.error = String(e?.message || e); }
}

function open(id) {
  if (streams.has(id)) return Promise.resolve();
  if (!opening.has(id)) opening.set(id, start(id).finally(() => opening.delete(id)));
  return opening.get(id);
}

async function start(id) {
  // the microscope gets the highest resolution it offers (the browser takes the nearest to
  // the ideal), the other cameras 1080p (the button read raises it for one frame, grabFull).
  // A camera that cannot (or, with two cameras on one USB bus, not now) gets the plain 1080p.
  const big = roleOf(id) === 'microscope';
  const deviceId = id ? { exact: id } : undefined;
  const plain = { deviceId, width: { ideal: 1920 }, height: { ideal: 1080 } };
  const want = big ? { deviceId, width: { ideal: 4096 }, height: { ideal: 3072 } } : plain;
  let stream;
  try {
    stream = await navigator.mediaDevices.getUserMedia({ video: want, audio: false });
  } catch (e) {
    const retry = want !== plain && ['OverconstrainedError', 'NotReadableError', 'AbortError'].includes(e?.name) && e?.constraint !== 'deviceId';
    if (!retry) throw e;
    stream = await navigator.mediaDevices.getUserMedia({ video: plain, audio: false });
  }
  const video = document.createElement('video');
  video.muted = true;
  video.playsInline = true;
  video.srcObject = stream;
  await video.play().catch(() => {});
  // switched off meanwhile (remote control off): do not keep the camera running
  if (!enabled || !wanted.has(id)) {
    stream.getTracks().forEach((tr) => tr.stop());
    video.srcObject = null;
    // unticked while starting: no message; switched off: say why
    throw enabled ? Object.assign(new Error('abgebrochen'), { name: 'AbortError' }) : new Error(t('camera.needs_remote'));
  }
  // the camera unplugged: forget the stream
  stream.getVideoTracks()[0]?.addEventListener('ended', () => close(id, true));
  streams.set(id, { stream, video });
}

function close(id, report = false) {
  const s = streams.get(id);
  if (!s) return;
  s.stream.getTracks().forEach((t) => t.stop());
  s.video.srcObject = null;
  streams.delete(id);
  if (report) { sync(); onChange(); }
}

function sync() {
  camera.live = camera.chosen.filter((id) => streams.has(id));
  // frozen pictures belong to the cameras of their moment: the AI addresses them by index
  if (held.pics.length && held.pics.map((p) => p.id).join() !== camera.live.join()) releasePictures();
}

/** Switches camera `id` on or off and remembers the choice. */
export async function toggleCamera(id, on) {
  camera.error = '';
  // remote control just switched on (its start is debounced): cameras are allowed already
  if (on && !enabled && session.remote) enabled = true;
  if (on && !enabled) { camera.error = t('camera.needs_remote'); return; }
  if (on) {
    wanted.add(id);
    try {
      await open(id);
      if (!camera.chosen.includes(id)) camera.chosen = [...camera.chosen, id].slice(0, 4);
    } catch (e) { if (e?.name !== 'AbortError') { wanted.delete(id); camera.error = errorText(e); } }
  } else {
    wanted.delete(id);
    close(id);
    camera.chosen = camera.chosen.filter((x) => x !== id);
  }
  saveChosen();
  sync();
  onChange();
}

/** First use: asks for permission once so the browser reveals the camera names. */
export async function askPermission() {
  camera.error = '';
  try {
    const s = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
    s.getTracks().forEach((t) => t.stop());
  } catch (e) { camera.error = errorText(e); }
  await refreshDevices();
}

/** Opens the remembered cameras again, without asking (only if already allowed). */
export async function resumeCameras() {
  enabled = true;
  if (!camera.supported || !camera.secure || !camera.chosen.length) return;
  try {
    const p = await navigator.permissions?.query({ name: 'camera' });
    if (p && p.state !== 'granted') return;
  } catch { /* no permissions API: try anyway */ }
  await refreshDevices();
  for (const id of camera.chosen) {
    if (enabled && camera.devices.some((d) => d.id === id)) {
      wanted.add(id);
      try { await open(id); } catch { /* busy or gone: stays off */ }
    }
  }
  sync();
  onChange();
}

export function stopCameras() {
  enabled = false;
  releasePictures();
  wanted.clear();
  for (const id of [...streams.keys()]) close(id);
  sync();
  onChange();
}

const labelOf = (id) => camera.devices.find((d) => d.id === id)?.label ?? '';
const idOf = (label) => (label ? camera.devices.find((d) => d.label === label)?.id ?? null : null);

/** The role of camera `id` ('overview', 'microscope' or ''). */
export function roleOf(id) {
  const l = labelOf(id);
  if (!l) return '';
  return camera.roles.microscope === l ? 'microscope' : camera.roles.overview === l ? 'overview' : '';
}

/** The device id of the camera with `role`, if it is plugged in. */
export function roleDevice(role) { return idOf(camera.roles[role]); }

/** Id of the camera shown big: the chosen one if it runs, else the first running one. */
export function currentId() {
  const id = idOf(camera.current);
  return id && camera.live.includes(id) ? id : (camera.live[0] ?? null);
}

/** Index of the shown camera among the running ones (for takePictures), or null. */
export function currentIndex() {
  const i = camera.live.indexOf(currentId());
  return i < 0 ? null : i;
}

/** The camera shown big as the remote control reports it: {index, name} among cameraNames(), or null. */
export function selectedCameraInfo() {
  return selectedCamera(camera.live, currentId(), cameraNames());
}

/** Shows camera `id` big (code reading, the AI chat and camera_snapshot look through it). */
export function showCamera(id) {
  camera.current = labelOf(id);
  localStorage.setItem(KEY_CURRENT, camera.current);
  // the server learns the selection: camera_snapshot without camera takes this one
  onChange();
}

/**
 * Gives camera `id` a role ('' = none); one camera per role. The microscope reads chip
 * markings: highest resolution and "highlight marking" on by default (a running stream is
 * opened again for the resolution).
 */
export async function setRole(id, role) {
  const label = labelOf(id);
  if (!label) return;
  const before = roleOf(id);
  const roles = { ...camera.roles };
  for (const r of ['overview', 'microscope']) if (roles[r] === label) roles[r] = '';
  if (role) roles[role] = label;
  camera.roles = roles;
  localStorage.setItem(KEY_ROLES, JSON.stringify(roles));
  if (role === 'microscope') setEnhance(id, true);
  if ((before === 'microscope') !== (role === 'microscope') && streams.has(id)) {
    // the previews let go of the old stream first, then get the new one
    close(id);
    sync();
    try { await open(id); } catch (e) { if (e?.name !== 'AbortError') camera.error = errorText(e); }
    sync();
    onChange();
  }
}

/** Switches to the camera with `role`: turns it on if needed and shows it. */
export async function showRole(role) {
  const id = roleDevice(role);
  if (!id) return false;
  if (!camera.live.includes(id)) await toggleCamera(id, true);
  if (!camera.live.includes(id)) return false;
  showCamera(id);
  return true;
}

/**
 * The current frame of camera `id` in grey, at most `maxSide` pixels on the long side:
 * {w, h, gray: Uint8Array, sig: Uint8Array (16×12 thumbnail to see whether the frame changed)}.
 */
export function grabGray(id, maxSide = 1600) {
  const video = streams.get(id)?.video;
  if (!video || video.readyState < 2 || !video.videoWidth) return null;
  const vw = video.videoWidth, vh = video.videoHeight;
  const f = Math.min(1, maxSide / Math.max(vw, vh));
  const w = Math.round(vw * f), h = Math.round(vh * f);
  const canvas = document.createElement('canvas');
  canvas.width = w;
  canvas.height = h;
  const ctx = canvas.getContext('2d', { willReadFrequently: true });
  ctx.drawImage(video, 0, 0, w, h);
  const d = ctx.getImageData(0, 0, w, h).data;
  const gray = new Uint8Array(w * h);
  for (let i = 0, j = 0; i < gray.length; i++, j += 4) gray[i] = (d[j] * 77 + d[j + 1] * 150 + d[j + 2] * 29) >> 8;
  const sw = 16, sh = 12, sig = new Uint8Array(sw * sh);
  for (let y = 0; y < sh; y++) {
    for (let x = 0; x < sw; x++) {
      let sum = 0, n = 0;
      const x0 = Math.floor((x * w) / sw), x1 = Math.floor(((x + 1) * w) / sw);
      const y0 = Math.floor((y * h) / sh), y1 = Math.floor(((y + 1) * h) / sh);
      for (let yy = y0; yy < y1; yy += 4) for (let xx = x0; xx < x1; xx += 4) { sum += gray[yy * w + xx]; n++; }
      sig[y * sw + x] = n ? sum / n : 0;
    }
  }
  return { w, h, gray, sig };
}

/** Resolution the button read asks a camera for, for one frame (grabFull). */
const FULL_WIDTH = 3840, FULL_HEIGHT = 2160;
/** how long the camera may take to deliver its first frame at the larger size */
const FULL_WAIT_MS = 2500;

/**
 * Like grabGray, but first raises camera `id` to up to 3840 × 2160 for this one frame
 * (track.applyConstraints), when it offers more than it delivers now, then sets it back.
 * Reads at the current size when the camera cannot or does not change in time.
 */
export async function grabFull(id, maxSide = 4096) {
  const s = streams.get(id);
  const track = s?.stream.getVideoTracks()[0];
  const video = s?.video;
  if (!track || !video) return grabGray(id, maxSide);
  const caps = track.getCapabilities?.() ?? {};
  const before = track.getConstraints?.() ?? {};
  const w0 = video.videoWidth, h0 = video.videoHeight;
  const width = Math.min(FULL_WIDTH, caps.width?.max ?? 0), height = Math.min(FULL_HEIGHT, caps.height?.max ?? 0);
  if (!(width > w0 || height > h0)) return grabGray(id, maxSide);
  try {
    await track.applyConstraints({ ...before, width: { ideal: width }, height: { ideal: height } });
    const until = performance.now() + FULL_WAIT_MS;
    while ((video.videoWidth === w0 && video.videoHeight === h0) && performance.now() < until) await new Promise((r) => setTimeout(r, 40));
    // a frame decoded at the new size, not the first one of the switch
    if (video.requestVideoFrameCallback) {
      await Promise.race([new Promise((r) => video.requestVideoFrameCallback(r)), new Promise((r) => setTimeout(r, 500))]);
    }
    return grabGray(id, maxSide);
  } catch {
    // the camera refused the size: read what it delivers
    return grabGray(id, maxSide);
  } finally {
    if (streams.get(id)?.stream === s.stream) track.applyConstraints(before).catch(() => {});
  }
}

function errorText(e) {
  if (e?.name === 'NotAllowedError') return t('camera.err_denied');
  if (e?.name === 'NotReadableError') return t('camera.err_busy');
  if (e?.name === 'NotFoundError' || e?.name === 'OverconstrainedError') return t('camera.err_missing');
  return String(e?.message || e);
}

/**
 * Takes one picture per running camera (or only camera `index`), at most
 * `maxWidth` pixels wide, as JPEG or (`format` 'png') PNG. Returns [{id, name, blob}].
 */
export async function takePictures(index, maxWidth = 1600, format = 'jpeg') {
  const ids = index == null ? camera.live : [camera.live[index]].filter(Boolean);
  if (!ids.length) throw new Error(index == null ? 'Keine Kamera eingeschaltet' : `Keine Kamera Nr. ${index}`);
  const names = cameraNames();
  const out = [];
  for (const id of ids) {
    const video = streams.get(id)?.video;
    if (!video) throw new Error('Kamera wurde ausgeschaltet');
    if (video.readyState < 2) await new Promise((r) => { video.onloadeddata = r; setTimeout(r, 2000); });
    const w = video.videoWidth, h = video.videoHeight;
    const enhanced = camera.enhance.includes(id);
    if (!w || !h) throw new Error('Die Kamera liefert kein Bild');
    const blob = await encodeFitting(w, h, maxWidth, format, (ctx, cw, ch) => {
      ctx.drawImage(video, 0, 0, cw, ch);
      if (enhanced) enhance(ctx, cw, ch);
    }, enhanced);
    const name = names[camera.live.indexOf(id)];
    out.push({ id, name: enhanced ? t('camera.enhanced_name', { name }) : name, blob });
  }
  return out;
}

/** Largest live frame the server takes (bytes). */
const STREAM_FRAME_MAX = 1024 * 1024;

/** Draws `video` letterboxed into the box x, y, w, h; enhanced if asked. */
function drawFitted(ctx, video, x, y, w, h, enhanced) {
  const vw = video.videoWidth, vh = video.videoHeight;
  const f = Math.min(w / vw, h / vh);
  const dw = Math.max(1, Math.round(vw * f)), dh = Math.max(1, Math.round(vh * f));
  const dx = Math.round(x + (w - dw) / 2), dy = Math.round(y + (h - dh) / 2);
  if (!enhanced) { ctx.drawImage(video, dx, dy, dw, dh); return; }
  // enhance works on a whole canvas: draw the tile on its own first
  const tile = document.createElement('canvas');
  tile.width = dw;
  tile.height = dh;
  const tctx = tile.getContext('2d', { willReadFrequently: true });
  tctx.drawImage(video, 0, 0, dw, dh);
  enhance(tctx, dw, dh);
  ctx.drawImage(tile, dx, dy);
}

/** A CCTV-style caption (name, time) in the lower left corner of a tile. */
function caption(ctx, text, x, y, h) {
  const size = Math.max(11, Math.round(h / 22));
  ctx.font = `${size}px system-ui, sans-serif`;
  const pad = Math.round(size / 3);
  const w = ctx.measureText(text).width + 2 * pad;
  ctx.fillStyle = 'rgba(0, 0, 0, 0.55)';
  ctx.fillRect(x + pad, y + h - size - 3 * pad, w, size + 2 * pad);
  ctx.fillStyle = '#fff';
  ctx.textBaseline = 'top';
  ctx.fillText(text, x + 2 * pad, y + h - size - 2 * pad);
}

const two = (n) => String(n).padStart(2, '0');

/**
 * One live frame for the server's camera stream (JPEG, ~0.7): camera `index` alone, or with
 * `index` 'all' all running cameras in one picture like a surveillance monitor (1: full frame,
 * 2: side by side, 3–4: 2×2), each with its name and the time. At most `maxWidth` wide.
 * null: no camera (any more) or no picture yet.
 */
export async function streamFrame(index, maxWidth = 800) {
  const all = index === 'all';
  const ids = all ? camera.live.slice(0, 4) : [camera.live[index]].filter(Boolean);
  const vids = ids.map((id) => ({ id, video: streams.get(id)?.video })).filter((v) => v.video && v.video.readyState >= 2 && v.video.videoWidth);
  if (!vids.length) return null;
  const canvas = document.createElement('canvas');
  if (!all) {
    const { id, video } = vids[0];
    const f = Math.min(1, maxWidth / video.videoWidth);
    canvas.width = Math.round(video.videoWidth * f);
    canvas.height = Math.round(video.videoHeight * f);
    drawFitted(canvas.getContext('2d'), video, 0, 0, canvas.width, canvas.height, camera.enhance.includes(id));
  } else {
    const n = ids.length;
    const cols = n === 1 ? 1 : 2, rows = n <= 2 ? 1 : 2;
    // the tile takes the tallest camera's proportions; the others are letterboxed
    const aspect = Math.max(...vids.map((v) => v.video.videoHeight / v.video.videoWidth));
    const width = Math.min(maxWidth, cols * Math.max(...vids.map((v) => v.video.videoWidth)));
    const tw = Math.floor(width / cols), th = Math.round(tw * aspect);
    canvas.width = tw * cols;
    canvas.height = th * rows;
    const ctx = canvas.getContext('2d');
    ctx.fillStyle = '#111';
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    const names = cameraNames();
    const now = new Date();
    const time = `${two(now.getHours())}:${two(now.getMinutes())}:${two(now.getSeconds())}`;
    ids.forEach((id, i) => {
      const x = (i % cols) * tw, y = Math.floor(i / cols) * th;
      const video = streams.get(id)?.video;
      const enhanced = camera.enhance.includes(id);
      if (video && video.readyState >= 2 && video.videoWidth) drawFitted(ctx, video, x, y, tw, th, enhanced);
      const name = names[camera.live.indexOf(id)];
      caption(ctx, `${enhanced ? t('camera.enhanced_name', { name }) : name}  ${time}`, x, y, th);
    });
    // a thin line between the tiles
    ctx.fillStyle = '#000';
    if (cols > 1) ctx.fillRect(tw - 1, 0, 2, canvas.height);
    if (rows > 1) ctx.fillRect(0, th - 1, canvas.width, 2);
  }
  for (const q of [0.7, 0.5]) {
    const blob = await new Promise((r) => canvas.toBlob(r, 'image/jpeg', q));
    if (blob && blob.size <= STREAM_FRAME_MAX) return blob;
  }
  return null;
}

/**
 * Pictures frozen for the AI (button Snapshot, or automatically when asking): camera_snapshot
 * returns these instead of live ones until they are let go. {at, auto, pics: [{id, name, url}]};
 * the blobs stay outside the state.
 */
export const held = $state({ at: '', auto: false, pics: [] });
let heldBlobs = [];
let holding = null;
/** counts holds and releases: a release cancels a hold still being taken */
let generation = 0;
let staleTimer;

/** Freezes one picture per running camera; `auto`: taken for a question, let go with its answer. */
export function holdPictures(auto = false) {
  if (!holding) {
    const gen = ++generation;
    holding = takePictures(null, 3840)
      .then((pics) => {
        if (gen !== generation) throw new Error('Aufnahme abgebrochen');
        // the cameras changed while the pictures were taken: their numbers no longer match
        if (pics.map((p) => p.id).join() !== camera.live.join()) throw new Error('Kameraauswahl hat sich geändert, bitte erneut');
        releasePictures();
        generation = gen;
        heldBlobs = pics;
        Object.assign(held, { at: new Date().toISOString(), auto, pics: pics.map((p) => ({ id: p.id, name: p.name, url: URL.createObjectURL(p.blob) })) });
        // a question nobody answers in this tab must not keep its picture for good
        if (auto) staleTimer = setTimeout(() => gen === generation && held.auto && releasePictures(), 16 * 60 * 1000);
        // the server learns that pictures are frozen (camera_read_code reads them, not the live view)
        onChange?.();
      })
      .finally(() => { holding = null; });
  }
  return holding;
}

/**
 * Keeps the pictures frozen now (or being frozen) until they are let go, also those frozen
 * for a question, which would go with its answer. False: nothing is held.
 */
export async function keepPictures() {
  if (holding) await holding.catch(() => {});
  if (!heldBlobs.length) return false;
  clearTimeout(staleTimer);
  held.auto = false;
  return true;
}

/** A hold is being taken right now. */
export function isHolding() { return !!holding; }

/** Lets the frozen pictures go: camera_snapshot looks live again. */
export function releasePictures() {
  generation++;
  clearTimeout(staleTimer);
  for (const p of held.pics) URL.revokeObjectURL(p.url);
  const had = heldBlobs.length > 0;
  heldBlobs = [];
  Object.assign(held, { at: '', auto: false, pics: [] });
  if (had) onChange?.();
}

/**
 * The frozen pictures (or only number `index`), at most `maxWidth` wide, as JPEG or (`format`
 * 'png') PNG, with the moment they were taken: {at, pics}; null if none are held.
 */
export async function heldPictures(index, maxWidth = 1600, format = 'jpeg') {
  if (!heldBlobs.length) return null;
  const at = held.at;
  const pics = index == null ? heldBlobs : [heldBlobs[index]].filter(Boolean);
  if (!pics.length) throw new Error(`Kein eingefrorenes Bild Nr. ${index}`);
  return { at, pics: await Promise.all(pics.map(async (p) => ({ ...p, blob: await shrink(p.blob, maxWidth, format) }))) };
}

/** The held JPEG at most `maxWidth` wide; as PNG it is always drawn anew (and shrunk to fit). */
async function shrink(blob, maxWidth, format = 'jpeg') {
  const img = await createImageBitmap(blob);
  try {
    if (img.width <= maxWidth && format !== 'png') return blob;
    return await encodeFitting(img.width, img.height, maxWidth, format, (ctx, cw, ch) => ctx.drawImage(img, 0, 0, cw, ch));
  } finally { img.close(); }
}

/** PNG of a camera picture starts at most this wide: larger ones rarely fit and take long to encode. */
const PNG_START_WIDTH = 1600;

/**
 * Draws a picture of `w`×`h` pixels with `draw(ctx, width, height)` at most `maxWidth` wide and
 * encodes it as JPEG or PNG, smaller (0.7×, up to 4 tries) until it fits MAX_BYTES.
 */
async function encodeFitting(w, h, maxWidth, format, draw, readBack = false) {
  let width = Math.min(w, maxWidth, format === 'png' ? PNG_START_WIDTH : Infinity), blob = null;
  for (let i = 0; i < 4; i++) {
    const canvas = document.createElement('canvas');
    canvas.width = Math.round(width);
    canvas.height = Math.round((h * width) / w);
    draw(canvas.getContext('2d', { willReadFrequently: readBack }), canvas.width, canvas.height);
    blob = await new Promise((r) => format === 'png' ? canvas.toBlob(r, 'image/png') : canvas.toBlob(r, 'image/jpeg', i ? 0.75 : 0.85));
    if (!blob) throw new Error('Bild konnte nicht erzeugt werden');
    if (blob.size <= MAX_BYTES) return blob;
    width *= 0.7;
  }
  throw new Error('Bild zu groß');
}

/**
 * Makes laser-etched chip markings readable: grey, contrast stretched to the 1st/99th
 * percentile, local contrast (unsharp mask with a wide radius) and sharpened edges
 * (unsharp mask with a small radius). Works on the canvas in place.
 */
export function enhance(ctx, w, h) {
  const img = ctx.getImageData(0, 0, w, h);
  const d = img.data, n = w * h;
  let g = new Float32Array(n);
  const hist = new Uint32Array(256);
  for (let i = 0, j = 0; i < n; i++, j += 4) {
    const v = 0.299 * d[j] + 0.587 * d[j + 1] + 0.114 * d[j + 2];
    g[i] = v;
    hist[v | 0]++;
  }
  // contrast stretch
  let lo = 0, hi = 255, acc = 0;
  while (lo < 255 && (acc += hist[lo]) < n * 0.01) lo++;
  acc = 0;
  while (hi > 0 && (acc += hist[hi]) < n * 0.01) hi--;
  const scale = hi > lo ? 255 / (hi - lo) : 1;
  for (let i = 0; i < n; i++) g[i] = (g[i] - lo) * scale;
  g = unsharp(g, w, h, Math.max(4, Math.round(w / 60)), 0.8); // local contrast
  g = unsharp(g, w, h, Math.max(1, Math.round(w / 800)), 1.2); // edges
  for (let i = 0, j = 0; i < n; i++, j += 4) {
    const v = g[i] < 0 ? 0 : g[i] > 255 ? 255 : g[i];
    d[j] = d[j + 1] = d[j + 2] = v;
  }
  ctx.putImageData(img, 0, 0);
}

/** out = v + amount * (v - box blur of radius r), the blur from a summed-area table. */
function unsharp(v, w, h, r, amount) {
  const sat = new Float64Array((w + 1) * (h + 1));
  for (let y = 0; y < h; y++) {
    let row = 0;
    for (let x = 0; x < w; x++) {
      row += v[y * w + x];
      sat[(y + 1) * (w + 1) + x + 1] = sat[y * (w + 1) + x + 1] + row;
    }
  }
  const out = new Float32Array(w * h);
  for (let y = 0; y < h; y++) {
    const y0 = Math.max(0, y - r), y1 = Math.min(h, y + r + 1);
    for (let x = 0; x < w; x++) {
      const x0 = Math.max(0, x - r), x1 = Math.min(w, x + r + 1);
      const sum = sat[y1 * (w + 1) + x1] - sat[y0 * (w + 1) + x1] - sat[y1 * (w + 1) + x0] + sat[y0 * (w + 1) + x0];
      const blur = sum / ((y1 - y0) * (x1 - x0));
      const i = y * w + x;
      out[i] = v[i] + amount * (v[i] - blur);
    }
  }
  return out;
}
