// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// The AI chat of the camera window; ElagER asks the model on the server. The conversation
// is kept on the server too (own file, per user, without pictures: /api/ai/conversations),
// so a reload (F5) or another workstation shows it again; "new conversation" starts the
// next one, older ones can be opened again.
import { api } from './api.js';
import { t } from './i18n.svelte.js';
import { validChoice } from './aichoice.js';
import { storedLine, transferredLine } from './storein.js';
import { loginName } from './auth.svelte.js';
import { session } from './session.svelte.js';

export const chat = $state({
  /** [{role: 'user'|'assistant', content, pics: [objectURL], steps, cards, question, error, note}] */
  messages: [],
  busy: false,
  /** the OCR model is reading a picture (OCR button) */
  reading: false,
  endpoints: [],
  endpoint: '',
  /** chat model chosen in the chat column ('' = the server's chat model); with the server
   * remembered per browser in localStorage only (works with a read-only ElageR.ini) */
  model: '',
  loaded: false,
  /** the list of endpoints could not be loaded (not the same as "none set up") */
  loadError: '',
  /** text put into the input from outside (code reading: "ask the AI"), taken by the chat */
  draft: '',
  draftN: 0,
  /** the conversation on the server (null: none yet, made with the first message) */
  conversationId: null,
  /** the user's conversations on the server, newest first: [{id, title, created, updated, messages}] */
  conversations: [],
  /** the history was looked up once (on the first opening of the chat in this tab) */
  restored: false,
  /** the history could not be kept (shown small; the chat itself goes on) */
  historyError: '',
});

// ---- chat history on the server ------------------------------------------------------

/** A message as the server keeps it: no pictures, only how many went along. */
export function storedMessage(m) {
  const out = { role: m.role, content: m.content ?? '' };
  for (const k of ['steps', 'cards', 'question', 'model', 'endpoint', 'notice', 'error', 'note', 'about']) if (m[k] != null && m[k] !== false) out[k] = m[k];
  const n = m.pics?.length || m.pictures || 0;
  if (n) out.pictures = n;
  if (out.cards) out.cards = out.cards.map((c) => ({ ...c }));
  return out;
}

/** A message from the server as the chat column shows it (pictures are not kept). */
function shownMessage(m) {
  return { ...m, pics: [], cards: (m.cards ?? []).map((c) => ({ ...c, state: c.state ?? '' })) };
}

export async function listConversations() {
  try { chat.conversations = await api.get('/ai/conversations'); } catch (e) { chat.historyError = e.message || String(e); }
}

// The conversation shown, as the target of its saves: {id, updated}. A new object on every
// open, reset or owner switch, so a save queued before still lands in ITS conversation
// (a new conversation made by that save fills the same holder). `updated` is the version
// the server gave the last save: a save over another one is refused (409) and merged.
let target = { id: null, updated: null };
function setTarget(id = null, updated = null) {
  target = { id, updated };
  chat.conversationId = id;
}

/** Who the conversations on the server belong to, as this tab sees it (login, token, none). */
export const identity = () => {
  const name = loginName();
  if (name) return `user:${name.trim().toLowerCase()}`;
  return session.token ? `token:${session.token}` : 'anon';
};
let owner = null;
/**
 * Another login or token in this tab (no reload): the chat of the one before goes, so the
 * new owner neither sees nor writes into it. True when it was reset.
 */
export function checkOwner() {
  const now = identity();
  if (owner === null || owner === now) { owner = now; return false; }
  owner = now;
  for (const m of chat.messages) for (const u of m.pics ?? []) URL.revokeObjectURL(u);
  chat.messages = [];
  chat.conversations = [];
  chat.restored = false;
  chat.historyError = '';
  lastImages = [];
  setTarget();
  return true;
}

/** Shows the newest conversation again (first opening in this tab, e.g. after F5). */
export async function restoreChat() {
  checkOwner();
  if (chat.restored) return;
  chat.restored = true;
  await listConversations();
  // a conversation going on in this tab stays
  if (chat.messages.length || chat.busy) return;
  const last = chat.conversations[0];
  if (last?.messages) await openConversation(last.id);
  else if (last) setTarget(last.id, last.updated ?? null);
}

/** Opens an older conversation (instead of the one shown). */
export async function openConversation(id) {
  if (chat.busy) return;
  checkOwner();
  // what was said so far is saved into its own conversation first
  await saving;
  try {
    const c = await api.get(`/ai/conversations/${id}`);
    for (const m of chat.messages) for (const u of m.pics ?? []) URL.revokeObjectURL(u);
    chat.messages = (c.messages ?? []).map(shownMessage);
    setTarget(c.id, c.updated ?? null);
    lastImages = [];
    chat.historyError = '';
  } catch (e) { chat.historyError = e.message || String(e); }
}

/** Card states that are final: executed beats discarded beats proposed. */
const RANK = { '': 0, discarded: 1, stored: 2 };
/**
 * The cards of `messages` with the state the server knows of them (by card_id), where that
 * is further (another tab executed or discarded one). Changes the cards in place; returns
 * how many changed.
 */
export function mergeCardStates(messages, serverMessages) {
  const known = new Map();
  for (const m of serverMessages ?? []) for (const c of m.cards ?? []) if (c.card_id) known.set(c.card_id, c);
  let n = 0;
  for (const m of messages) {
    for (const c of m.cards ?? []) {
      const k = c.card_id && known.get(c.card_id);
      if (k && (RANK[k.state ?? ''] ?? 0) > (RANK[c.state ?? ''] ?? 0)) {
        c.state = k.state;
        if (k.result) c.result = k.result;
        n++;
      }
    }
  }
  return n;
}

// saves one after the other (a later save never overtakes an earlier one)
let saving = Promise.resolve();
/** Keeps the shown conversation on the server (all messages, no pictures). */
export function persist() {
  checkOwner();
  const to = target;
  const messages = chat.messages.map(storedMessage);
  saving = saving.then(() => saveTo(to, messages));
  return saving;
}

async function saveTo(to, messages) {
  try {
    if (to.id == null) {
      if (!messages.length) return;
      const n = await api.post('/ai/conversations');
      to.id = n.id;
      to.updated = n.updated ?? null;
      if (to === target) chat.conversationId = n.id;
    }
    let s;
    try {
      s = await api.put(`/ai/conversations/${to.id}`, { messages, updated: to.updated });
    } catch (e) {
      if (e.code !== 'conversation_changed') throw e;
      // another tab saved meanwhile: take over what its cards did, then save again
      const c = await api.get(`/ai/conversations/${to.id}`);
      mergeCardStates(messages, c.messages);
      if (to === target) mergeCardStates(chat.messages, c.messages);
      s = await api.put(`/ai/conversations/${to.id}`, { messages, updated: c.updated ?? null });
    }
    to.updated = s.updated ?? null;
    const i = chat.conversations.findIndex((c) => c.id === s.id);
    chat.conversations = [s, ...chat.conversations.filter((_, k) => k !== i)];
    chat.historyError = '';
  } catch (e) {
    // the conversation went meanwhile (other tab, purged): start a new one next time
    if (e.status === 404) {
      to.id = null;
      to.updated = null;
      if (to === target) chat.conversationId = null;
    }
    chat.historyError = e.message || String(e);
  }
}

/** Puts `text` into the chat's input (the user still sends it). */
export function prefill(text) {
  chat.draft = text;
  chat.draftN++;
}
// the pictures of the latest user message as data URLs (outside the state, large)
let lastImages = [];

const CHOICE_KEY = 'elager.aichat.choice';
function readChoice() {
  try { return JSON.parse(localStorage.getItem(CHOICE_KEY) || '{}') || {}; } catch { return {}; }
}
/** Remembers the server and model chosen in the chat window (this browser only). */
export function saveChoice() {
  try { localStorage.setItem(CHOICE_KEY, JSON.stringify({ endpoint: chat.endpoint, model: chat.model })); } catch { /* private mode */ }
}

/** The endpoint chosen in the chat window. */
export const currentEndpoint = () => chat.endpoints.find((e) => e.name === chat.endpoint) ?? chat.endpoints[0] ?? null;
/** The chat model in use: the one chosen in the window, else the server's chat model. */
export const currentModel = () => chat.model || currentEndpoint()?.model || '';
/** Does the model in use read images: true, false or null (unknown). */
export function currentVision() {
  const ep = currentEndpoint();
  if (!ep) return null;
  const id = currentModel();
  if (id === ep.model) return ep.model_vision ?? null;
  const m = ep.models?.find((x) => x.id === id);
  return m?.caps ? !!m.caps.bild : null;
}

export async function loadEndpoints() {
  chat.loadError = '';
  try {
    chat.endpoints = await api.get('/ai/endpoints');
    if (!chat.loaded) {
      const c = readChoice();
      if (c.endpoint) chat.endpoint = c.endpoint;
      if (c.model) chat.model = c.model;
    }
    const c = validChoice(chat.endpoints, chat.endpoint, chat.model);
    chat.endpoint = c.endpoint;
    chat.model = c.model;
  } catch (e) { chat.endpoints = []; chat.loadError = e.message || String(e); }
  chat.loaded = true;
}

/**
 * Codes in a picture (JPEG blob): drawn in grey and read by the server like "read code"
 * (POST /api/scan). They go along as text when the model cannot read images. null = not read.
 */
async function codesOf(blob) {
  try {
    const bmp = await createImageBitmap(blob);
    const w = bmp.width, h = bmp.height;
    const canvas = document.createElement('canvas');
    canvas.width = w;
    canvas.height = h;
    const ctx = canvas.getContext('2d', { willReadFrequently: true });
    ctx.drawImage(bmp, 0, 0);
    bmp.close?.();
    const d = ctx.getImageData(0, 0, w, h).data;
    const gray = new Uint8Array(w * h);
    for (let i = 0, j = 0; i < gray.length; i++, j += 4) gray[i] = (d[j] * 77 + d[j + 1] * 150 + d[j + 2] * 29) >> 8;
    const pgm = new Blob([`P5\n${w} ${h}\n255\n`, gray], { type: 'image/x-portable-graymap' });
    const hits = await api.upload('/scan', pgm);
    return (hits ?? []).map((x) => ({ format: x.format ?? '', text: x.text ?? '' })).filter((x) => x.text);
  } catch { return null; }
}

/** "Neues Gespräch": the shown one stays on the server (listed), a new one begins. */
export async function resetChat() {
  if (chat.busy) return;
  checkOwner();
  for (const m of chat.messages) for (const u of m.pics ?? []) URL.revokeObjectURL(u);
  chat.messages = [];
  lastImages = [];
  // saves queued before go into the old conversation (their own holder)
  setTarget();
  const to = target;
  await saving;
  try {
    const s = await api.post('/ai/conversations');
    // nothing said meanwhile (else the first save made its own conversation)
    if (to !== target || to.id != null) return;
    to.id = s.id;
    to.updated = s.updated ?? null;
    chat.conversationId = s.id;
    if (!chat.conversations.some((c) => c.id === s.id)) chat.conversations = [s, ...chat.conversations];
  } catch (e) { chat.historyError = e.message || String(e); }
}

const toDataUrl = (blob) => new Promise((ok, bad) => {
  const r = new FileReader();
  r.onload = () => ok(r.result);
  r.onerror = () => bad(r.error);
  r.readAsDataURL(blob);
});

/**
 * Reads the print on the picture `blob` with the OCR model of the chosen server and
 * sends the text to the chat as a question (`extra`: the user's own words, after it).
 * The picture shows with the question but does not go to the chat model. The chat
 * stays busy from the OCR request to the answer. `onsend` runs once the text goes out.
 * Returns null when the chat is busy (nothing done), false when nothing was readable
 * (nothing sent), true when sent; OCR errors are thrown.
 */
export async function readPrint(blob, extra = '', onsend = null) {
  if (chat.busy) return null;
  checkOwner();
  chat.busy = true;
  try {
    let r;
    chat.reading = true;
    try {
      r = await api.post('/ai/ocr', { endpoint: chat.endpoint || null, image: await toDataUrl(blob) });
    } finally {
      chat.reading = false;
    }
    const read = (r?.text ?? '').trim();
    if (!read) return false;
    onsend?.();
    await turn(`${t('aichat.ocr_text')}\n${read}${extra ? `\n\n${extra}` : ''}`, [], [blob]);
    return true;
  } finally {
    chat.busy = false;
  }
}

/**
 * Sends a question with the pictures `blobs` (may be empty); the answer is appended.
 * `shown`: pictures shown with the question instead (not sent to the model).
 */
export async function send(text, blobs = [], shown = null) {
  if (chat.busy) return;
  checkOwner();
  chat.busy = true;
  try {
    await turn(text, blobs, shown);
  } finally {
    chat.busy = false;
  }
}

/** One question and its answer (the caller holds `chat.busy`); errors land in the log. */
async function turn(text, blobs, shown) {
  let last = -1;
  try {
    // the codes are read unless the model is known to read images (fallback text)
    const [imgs, codeLists] = await Promise.all([
      Promise.all(blobs.map(toDataUrl)),
      blobs.length && currentVision() !== true ? Promise.all(blobs.map(codesOf)) : Promise.resolve(null),
    ]);
    lastImages = imgs;
    const codes = codeLists && codeLists.some((c) => c) ? codeLists.flatMap((c) => c ?? []) : null;
    chat.messages.push({ role: 'user', content: text, pics: (shown ?? blobs).map((b) => URL.createObjectURL(b)) });
    last = chat.messages.length - 1;
    // earlier pictures stay out (the model only looks at the latest ones)
    const messages = chat.messages
      .filter((m) => !m.error)
      .map((m, i, all) => ({ role: m.role, content: m.content, images: i === all.length - 1 && m.role === 'user' ? lastImages : [] }));
    const r = await api.post('/ai/chat', { endpoint: chat.endpoint || null, model: chat.model || null, messages, codes });
    chat.messages.push({ role: 'assistant', content: r.reply, steps: r.steps, cards: (r.cards ?? []).map((c) => ({ ...c, state: '' })), question: r.question, model: r.model, endpoint: r.endpoint, notice: r.notice });
    // learned "no pictures" on the server: the checkbox shows it from now on
    if (r.image_dropped) loadEndpoints();
  } catch (e) {
    chat.messages.push({ role: 'assistant', content: e.message, error: true, about: last });
  }
  persist();
}

/**
 * A store-in card was executed: its read-back goes into the conversation as a line of the
 * user ("Eingelagert: …"), so the model sees it with the next question.
 */
export function noteStored(stored) {
  chat.messages.push({ role: 'user', content: storedLine(stored), note: true });
  persist();
}

/** A transfer card was executed: "Umgelagert: …" for the model, like noteStored. */
export function noteTransferred(stored) {
  chat.messages.push({ role: 'user', content: transferredLine(stored), note: true });
  persist();
}
