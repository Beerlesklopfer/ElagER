// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Remote control by the AI: this tab keeps a WebSocket to the server (wss:// under HTTPS),
// reports where it is and carries out the AI's commands (show a page, search, message).
// Nothing here writes data; unsaved input is never thrown away.
import { route, go, hasUnsaved } from './router.svelte.js';
import { session } from './session.svelte.js';
import { toast } from './toast.svelte.js';
import { t } from './i18n.svelte.js';
import { selectedFields } from './camerasel.js';
import { applyChanges } from './changes.js';
import { camera, streamFrame, cameraNames, selectedCameraInfo, takePictures, held, heldPictures, holdPictures, keepPictures, releasePictures, isHolding } from './camera.svelte.js';

export const remote = $state({ connected: false, clientId: null, error: '', active: false, camera: false, live: false });
/** the last request to the AI from this tab: {id, state: queued|taken|expired|error, error} */
export const askState = $state({ id: null, state: '', error: '' });
/**
 * The camera chat of this user, kept by the server (questions from the camera window and the
 * AI's answers, ui_notify): entries [{id, kind: question|answer, request_id, client_id, text,
 * at, state}], oldest first. Comes with every connection and on chat_load; new entries are
 * added (a question's state is updated in place), never replaced by the next answer.
 */
export const chat = $state({ entries: [] });
// the global search watches this (ui_search)
export const remoteSearch = $state({ text: '', n: 0 });

let ws = null;
let stopped = true;
// remote control switched off: the tab only hears what changed (live refresh)
let passive = false;
let retry = 1000;
let timer;
let activeTimer;

function where() {
  return {
    view: route.view, id: route.id, sub: route.sub, query: route.query, path: location.hash,
    // an open dialog (part popup) is what the user sees
    title: (document.querySelector('dialog[open]:not([data-passive]) h1, dialog[open]:not([data-passive]) h2') ?? document.querySelector('main h1'))?.textContent?.trim() || '',
    visible: document.visibilityState === 'visible', focused: document.hasFocus(),
    // cameras this tab shares (switched on with the camera button)
    cameras: cameraNames(),
    // the camera the user picked as the main picture (index into cameras, name): the AI's default
    ...selectedFields(selectedCameraInfo()),
    // pictures frozen for the AI (Snapshot, or for a question): camera_read_code reads those
    held: held.pics.length > 0,
  };
}

function send(m) {
  if (!passive && ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(m));
}

/** Tells the server where this tab is (page change, focus, visibility). */
export function report() {
  send({ type: 'state', state: where() });
}

function connect() {
  if (stopped) return;
  const sock = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/api/ui/ws`);
  ws = sock;
  sock.onopen = () => sock.send(JSON.stringify(passive ? { type: 'hello', passive: true, token: session.token || '' } : { type: 'hello', token: session.token || '', user: session.user || '', state: where() }));
  sock.onmessage = (e) => {
    let m;
    try { m = JSON.parse(e.data); } catch { return; }
    if (m.type === 'welcome') {
      // a passive tab is not under remote control: only live refresh
      if (m.passive) Object.assign(remote, { connected: false, clientId: null, error: '', live: true });
      else Object.assign(remote, { connected: true, clientId: m.client_id, error: '', live: true });
      retry = 1000;
    }
    else if (m.type === 'changed') applyChanges(m);
    else if (m.type === 'error') {
      // the remote control's own state; a passive tab only loses its live refresh
      if (!passive) remote.error = m.error;
      // wrong token / not allowed in the network: only new settings help; anything else may retry
      if (m.code === 'token' || m.code === 'network') stopped = true;
    }
    // a passive tab takes no commands
    else if (passive) return;
    else if (m.type === 'cmd') run(m);
    else if (m.type === 'stream') streamControl(m);
    else if (m.type === 'chat_history') chat.entries = Array.isArray(m.entries) ? m.entries : [];
    else if (m.type === 'chat' && m.entry) putChat(m.entry);
    else if (m.type === 'ask' && (m.state === 'queued' || m.state === 'error' || m.id === askState.id)) {
      Object.assign(askState, { id: m.id ?? askState.id, state: m.state, error: m.error || '' });
      settled(m.state);
      // the server drops a request after 15 minutes; never stay stuck on "waiting"
      clearTimeout(askTimer);
      if (m.state === 'queued') askTimer = setTimeout(() => setAsk('expired'), 16 * 60 * 1000);
    }
  };
  sock.onclose = () => {
    if (ws !== sock) return;
    ws = null;
    // a new connection is a new tab for the server: it asks again if somebody watches
    stopStreams();
    remote.connected = false;
    remote.live = false;
    // the server forgets the requests of a closed connection
    if (askState.state === 'sending' || askState.state === 'queued') setAsk('lost');
    if (!stopped) {
      timer = setTimeout(connect, retry);
      retry = Math.min(retry * 2, 30000);
    }
  };
}

async function run(m) {
  remote.active = true;
  clearTimeout(activeTimer);
  activeTimer = setTimeout(() => (remote.active = false), 3000);
  try {
    send({ type: 'result', id: m.id, ok: true, data: await exec(m.cmd, m.args || {}, m.id) });
  } catch (e) {
    send({ type: 'result', id: m.id, ok: false, error: String(e?.message || e) });
  }
}

/** Why the AI must not take over the screen now, or ''. */
function busy() {
  if (hasUnsaved()) return 'Die Seite hat ungespeicherte Änderungen – nicht gewechselt';
  // a side window (camera popup) does not count; it is closed before the page changes
  if (document.querySelector('dialog[open]:not([data-passive])')) return 'Ein Dialog ist geöffnet – nicht gewechselt';
  const el = document.activeElement;
  const typing = el && (el.isContentEditable || /^(TEXTAREA|SELECT)$/.test(el.tagName) || (el.tagName === 'INPUT' && !/^(checkbox|radio|button|submit|range|color|file)$/.test(el.type)));
  if (typing && !el.closest('.search') && !el.closest('dialog[data-passive]'))
    return 'Der Benutzer tippt gerade in einem Feld – nicht gewechselt';
  return '';
}

/** Closes side windows (camera popup) so the page the AI shows is visible. */
function closePassive() {
  document.querySelectorAll('dialog[open][data-passive]').forEach((d) => d.close());
}

async function exec(cmd, a, id) {
  switch (cmd) {
    case 'navigate': {
      const why = busy();
      if (why) throw new Error(why);
      closePassive();
      if (askState.state === 'taken') setAsk('answered');
      go(a.view, a.id ?? null);
      await new Promise((r) => setTimeout(r, 100)); // let the page render its title
      return where();
    }
    case 'search': {
      const why = busy();
      if (why) throw new Error(why);
      closePassive();
      remoteSearch.text = String(a.text ?? '');
      remoteSearch.n++;
      return { shown: true };
    }
    case 'snapshot': {
      // the pictures go over HTTP (too large for the WebSocket), then the answer follows
      // frozen pictures (Snapshot button, or taken at the question) come first; live: true skips them
      const index = Number.isInteger(a.camera) ? a.camera : null;
      const width = Number(a.max_width) || 1600;
      const format = a.format === 'png' ? 'png' : 'jpeg';
      const frozen = a.live === true ? null : await heldPictures(index, width, format);
      const pics = frozen?.pics ?? await takePictures(index, width, format);
      const headers = { 'Content-Type': `image/${format}`, 'X-ElageR-User': encodeURIComponent(session.user || '') };
      if (session.token) headers['Authorization'] = `Bearer ${session.token}`;
      const q = new URLSearchParams({ client: String(remote.clientId), cmd: String(id), key: String(a.key ?? '') });
      // one after the other: the server keeps the order, which must match `cameras`
      for (const p of pics) {
        const res = await fetch(`/api/ui/frame?${q}`, { method: 'POST', headers, body: p.blob });
        if (!res.ok) throw new Error((await res.json().catch(() => null))?.error || `HTTP ${res.status}`);
      }
      remote.camera = true;
      setTimeout(() => (remote.camera = false), 3000);
      const out = { frames: pics.length, cameras: pics.map((p) => p.name) };
      return frozen ? { ...out, held: true, taken_at: frozen.at } : out;
    }
    case 'hold': {
      // like the Snapshot button: freeze one picture per camera for camera_snapshot, or let go
      if (a.hold === false) {
        releasePictures();
        return { held: false };
      }
      // pictures already frozen (also for a question) stay; fresh: new ones instead
      if (a.fresh === true) releasePictures();
      if (!(await keepPictures())) await holdPictures(false);
      // let go in the meantime (Snapshot button, answer): say so instead of an empty hold
      if (!held.pics.length) throw new Error('Kein Bild festgehalten');
      return { held: true, taken_at: held.at, cameras: held.pics.map((p) => p.name) };
    }
    case 'notify':
      if (askState.state === 'taken') setAsk('answered');
      // the answer stands in the camera chat; a toast only when the camera window is not open
      if (!document.querySelector('dialog[open] .camwin')) toast(t('remote.from_ai', { text: String(a.text ?? '') }), 'ok', 8000);
      return { shown: true };
    default:
      throw new Error(`Unbekannter Befehl: ${cmd}`);
  }
}

// Live view (GET /api/camera/stream): the server asks for a stream of all cameras combined
// ('all') or of one camera, renews the request every few seconds (lease) and says "on: false"
// when nobody watches any more. Frames go as binary messages: marker byte (0xFF all, else the
// camera index), then the JPEG.
/** stream key ('all' or index) → {fps, maxWidth, until, timer, busy} */
const live = new Map();
/** without a renewed lease the tab stops sending by itself */
const LEASE_MS = 10000;
/** frames are skipped while this much is still waiting in the socket */
const BUFFER_MAX = 512 * 1024;

function streamControl(m) {
  const key = m.camera === 'all' ? 'all' : Number.isInteger(m.camera) && m.camera >= 0 && m.camera < 4 ? m.camera : null;
  if (key === null) return;
  if (!m.on) return stopStream(key);
  const fps = Math.min(30, Math.max(1, Number(m.fps) || 10));
  const maxWidth = Math.min(1920, Math.max(160, Number(m.max_width) || 800));
  const s = live.get(key);
  if (s) return Object.assign(s, { fps, maxWidth, until: Date.now() + LEASE_MS });
  const st = { fps, maxWidth, until: Date.now() + LEASE_MS, timer: 0, busy: false };
  live.set(key, st);
  tick(key, st);
}

function stopStream(key) {
  const s = live.get(key);
  if (!s) return;
  clearTimeout(s.timer);
  live.delete(key);
}

function stopStreams() {
  for (const key of [...live.keys()]) stopStream(key);
}

async function tick(key, s) {
  if (live.get(key) !== s) return;
  const started = Date.now();
  const gone = key === 'all' ? !camera.live.length : !camera.live[key];
  if (started > s.until || gone || ws?.readyState !== WebSocket.OPEN) return stopStream(key);
  // the previous frame still on its way: skip this one
  if (!s.busy && ws.bufferedAmount < BUFFER_MAX) {
    s.busy = true;
    try {
      const blob = await streamFrame(key, s.maxWidth);
      if (blob && live.get(key) === s && ws?.readyState === WebSocket.OPEN) {
        const jpeg = new Uint8Array(await blob.arrayBuffer());
        const msg = new Uint8Array(jpeg.length + 1);
        msg[0] = key === 'all' ? 0xff : key;
        msg.set(jpeg, 1);
        ws.send(msg);
      }
    } catch { /* one lost frame; the next tick tries again */ }
    s.busy = false;
  }
  if (live.get(key) === s) s.timer = setTimeout(() => tick(key, s), Math.max(0, 1000 / s.fps - (Date.now() - started)));
}

let askTimer;
function setAsk(state) {
  clearTimeout(askTimer);
  Object.assign(askState, { state, error: '' });
  settled(state);
}

/** A question is over: pictures frozen only for it are let go (a Snapshot the user took stays). */
function settled(state) {
  // while a new question's pictures are being taken, the old answer must not cancel them
  if (held.auto && !isHolding() && /^(answered|expired|lost|error)$/.test(state)) releasePictures();
}

/** A chat entry from the server: a new one is appended, a known one (question state) updated. */
function putChat(e) {
  const i = chat.entries.findIndex((x) => x.id === e.id);
  if (i >= 0) chat.entries[i] = e;
  else {
    chat.entries.push(e);
    chat.entries.sort((a, b) => a.id - b.id);
  }
}

/** Fetches the camera chat again (camera window opened). */
export function loadChat() {
  send({ type: 'chat_load' });
}

/** Empties the camera chat of this user (all their tabs). */
export function clearChat() {
  send({ type: 'chat_clear' });
}

/**
 * Connects this tab. `asPassive`: the remote control is switched off – the AI cannot steer
 * the tab, it only hears what changed (live refresh of the views).
 */
export function startRemote(asPassive = false) {
  if (!stopped && ws && passive === asPassive) return;
  if (ws) stopRemote();
  passive = asPassive;
  stopped = false;
  remote.error = '';
  retry = 1000;
  connect();
}

export function stopRemote() {
  stopped = true;
  stopStreams();
  clearTimeout(timer);
  const s = ws;
  ws = null;
  remote.connected = false;
  remote.live = false;
  s?.close();
}
