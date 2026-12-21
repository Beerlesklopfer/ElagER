// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// The camera chat mounted in jsdom against a stub server: the conversation is kept on the
// server and comes back after a reload (the component mounted again with a fresh tab
// state); a change event refreshes the box list of a store-in card without touching what
// the user typed into it.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mount, unmount, flushSync } from 'svelte';
import en from '../../locales/en.js';

// ---- stub server ------------------------------------------------------------------------
const server = { conversations: new Map(), next: 1, boxes: [{ id: 5, bezeichnung: 'Sortiment' }], puts: [], hook: null };
const json = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
globalThis.fetch = async (url, opts = {}) => {
  const u = String(url);
  const method = opts.method ?? 'GET';
  const body = opts.body ? JSON.parse(opts.body) : null;
  if (server.hook) {
    const r = await server.hook(u, method, body, opts.headers ?? {});
    if (r) return r;
  }
  const summary = (c) => ({ id: c.id, title: c.messages.find((m) => m.role === 'user')?.content ?? '', created: 1, updated: c.updated, messages: c.messages.length });
  if (u === '/api/ai/endpoints') return json([{ name: 'Lokal', typ: 'openai', model: 'qwen', models: [] }]);
  if (u === '/api/ai/chat') return json({ reply: 'Ein nanoESP32-C6, liegt in Sortiment.', question: false, cards: [], steps: [{ tool: 'search', args: '{}' }], endpoint: 'Lokal', model: 'qwen', image_dropped: false, notice: null });
  if (u === '/api/ai/conversations' && method === 'GET') return json([...server.conversations.values()].sort((a, b) => b.updated - a.updated).map(summary));
  if (u === '/api/ai/conversations' && method === 'POST') {
    const c = { id: server.next++, messages: [], updated: server.next };
    server.conversations.set(c.id, c);
    return json(summary(c));
  }
  const m = u.match(/^\/api\/ai\/conversations\/(\d+)$/);
  if (m) {
    const c = server.conversations.get(Number(m[1]));
    if (!c) return json({ error: 'nicht gefunden' }, 404);
    if (method === 'PUT') {
      // like the server: a save over another tab's save is refused
      if (body.updated != null && body.updated !== c.updated) return json({ error: 'geändert', code: 'conversation_changed', updated: c.updated }, 409);
      server.puts.push({ id: c.id, messages: body.messages });
      c.messages = body.messages;
      c.updated = server.next++;
      return json(summary(c));
    }
    return json({ ...summary(c), messages: c.messages });
  }
  if (u === '/api/boxes') return json(server.boxes);
  if (u === '/api/ai/store-in/check') return json({ ...body.card, part: '', variant: '', package: '', manufacturer: '', box: 'ESP Module', free: ['03'], occupied: null, warnings: [] });
  return json([]);
};
const wait = (ms = 30) => new Promise((r) => setTimeout(r, ms));
async function settle() { for (let i = 0; i < 6; i++) { await wait(); flushSync(); } }

const { default: AiChat } = await import('../AiChat.svelte');
const { default: StoreInCard } = await import('../StoreInCard.svelte');
const { chat, persist, openConversation, resetChat, mergeCardStates } = await import('../../lib/aichat.svelte.js');
const { session } = await import('../../lib/session.svelte.js');
const { applyChanges } = await import('../../lib/changes.js');
const { cardProps } = await import('./storein.props.svelte.js');

function input(el, value) {
  el.value = value;
  el.dispatchEvent(new window.Event('input', { bubbles: true }));
}

test('the conversation survives a reload (component mounted again, tab state gone)', async () => {
  document.body.innerHTML = '';
  let app = mount(AiChat, { target: document.body, props: {} });
  await settle();
  const field = document.querySelector('form.ask input[type=text]');
  assert.ok(field, 'the chat input is shown');
  input(field, 'Was ist das?');
  flushSync();
  document.querySelector('form.ask button[type=submit]').click();
  await settle();
  assert.match(document.body.textContent, /nanoESP32-C6/);
  // kept on the server: question and answer, no pictures
  const saved = server.puts.at(-1).messages;
  assert.deepEqual(saved.map((m) => m.role), ['user', 'assistant']);
  assert.ok(saved.every((m) => !('pics' in m) && !('images' in m)));
  unmount(app);

  // F5: a new tab knows nothing of the conversation
  chat.messages = [];
  chat.conversationId = null;
  chat.conversations = [];
  chat.restored = false;
  document.body.innerHTML = '';
  app = mount(AiChat, { target: document.body, props: {} });
  await settle();
  const text = document.querySelector('.log')?.textContent ?? '';
  assert.match(text, /Was ist das\?/);
  assert.match(text, /nanoESP32-C6/);
  assert.equal(chat.conversationId, [...server.conversations.keys()][0]);
  // "new conversation": an empty one, the old one listed
  [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === en['aichat.reset']).click();
  await settle();
  assert.equal(chat.messages.length, 0);
  assert.notEqual(chat.conversationId, [...server.conversations.keys()][0]);
  const history = document.querySelector(`select[aria-label="${en['aichat.history']}"]`);
  assert.ok(history && [...history.options].some((o) => o.textContent.includes('Was ist das?')), 'the old conversation can be opened again');
  unmount(app);
});

test('a change event refreshes the box list of a store-in card and keeps the input', async () => {
  document.body.innerHTML = '';
  const props = cardProps({ kind: 'store_in', part_id: null, variant_id: null, part_name: '', variant_name: 'Modul', box_id: 5, compartment: '01', quantity: 3, part: '', variant: '', box: 'Sortiment', free: ['01'], warnings: [], state: '' });
  const app = mount(StoreInCard, { target: document.body, props });
  await settle();
  const boxSelect = document.querySelector(`select[aria-label="${en['storein.box']}"]`);
  const names = () => [...boxSelect.options].map((o) => o.textContent);
  assert.ok(names().includes('Sortiment'));
  assert.ok(!names().includes('ESP Module'));
  // the user types, then another workstation (or the AI over MCP) creates a box
  const name = document.querySelector(`input[aria-label="${en['storein.part_name']}"]`);
  input(name, 'nanoESP32-C6');
  flushSync();
  server.boxes = [...server.boxes, { id: 9, bezeichnung: 'ESP Module' }];
  applyChanges({ type: 'changed', changes: [{ kind: 'box', table: 'kiste', id: 9 }] });
  // the card asks after the batching delay of changes.js
  await wait(300);
  await settle();
  assert.ok(names().includes('ESP Module'), 'the new box is offered without F5');
  assert.equal(name.value, 'nanoESP32-C6', 'what was typed stays');
  assert.equal(props.view.part_name, 'nanoESP32-C6');
  assert.equal(props.view.compartment, '01', 'the chosen compartment stays');
  assert.deepEqual(props.view.free, ['03'], 'the free compartments were asked again');
  unmount(app);
});

test('a save queued before opening another conversation lands in its own conversation', async () => {
  // two conversations on the server; the first one is shown
  const a = { id: server.next++, messages: [{ role: 'user', content: 'A' }], updated: server.next++ };
  const b = { id: server.next++, messages: [{ role: 'user', content: 'B' }], updated: server.next++ };
  server.conversations.set(a.id, a);
  server.conversations.set(b.id, b);
  await openConversation(a.id);
  assert.equal(chat.conversationId, a.id);
  // the save of A is slow; meanwhile the user opens B
  let release;
  const gate = new Promise((r) => { release = r; });
  server.hook = async (u, method) => { if (method === 'PUT' && u.endsWith(`/${a.id}`)) { server.hook = null; await gate; } return null; };
  chat.messages.push({ role: 'assistant', content: 'Antwort zu A' });
  const pending = persist();
  const opening = openConversation(b.id);
  await wait();
  release();
  await pending;
  await opening;
  assert.equal(chat.conversationId, b.id);
  assert.deepEqual(a.messages.map((m) => m.content), ['A', 'Antwort zu A'], 'the save went to A');
  assert.deepEqual(b.messages.map((m) => m.content), ['B'], 'B untouched');
  assert.deepEqual(chat.messages.map((m) => m.content), ['B']);
  // "new conversation" while a save of B is pending: B gets it, the new one stays empty
  chat.messages.push({ role: 'assistant', content: 'Antwort zu B' });
  persist();
  await resetChat();
  assert.deepEqual(b.messages.map((m) => m.content), ['B', 'Antwort zu B']);
  assert.notEqual(chat.conversationId, b.id);
  assert.equal(server.conversations.get(chat.conversationId).messages.length, 0);
});

test('a save over another tab\'s save merges what its cards did, never resets an executed card', async () => {
  const c = { id: server.next++, messages: [], updated: server.next++ };
  server.conversations.set(c.id, c);
  const card = { kind: 'store_in', card_id: 'k0123456789', state: '' };
  c.messages = [{ role: 'user', content: 'Einlagern?' }, { role: 'assistant', content: 'Karte', cards: [{ ...card }] }];
  await openConversation(c.id);
  // the other tab executes the card and saves
  c.messages = [c.messages[0], { role: 'assistant', content: 'Karte', cards: [{ ...card, state: 'stored', result: '0 → 20' }] }];
  c.updated = server.next++;
  // this tab, still showing it as proposed, saves after a new message
  chat.messages.push({ role: 'user', content: 'Danke', note: true });
  await persist();
  const last = server.puts.at(-1);
  assert.equal(last.id, c.id);
  assert.equal(last.messages[1].cards[0].state, 'stored', 'the executed card stays executed');
  assert.equal(last.messages.length, 3, 'and this tab\'s message is kept');
  assert.equal(chat.messages[1].cards[0].state, 'stored', 'the shown card follows');
  assert.equal(chat.messages[1].cards[0].result, '0 → 20');
  // merging only moves forward
  const mine = [{ cards: [{ card_id: 'x', state: 'stored' }] }];
  assert.equal(mergeCardStates(mine, [{ cards: [{ card_id: 'x', state: '' }] }]), 0);
  assert.equal(mine[0].cards[0].state, 'stored');
});

test('a card run before in another tab shows as executed instead of booking again', async () => {
  document.body.innerHTML = '';
  let sent = null;
  server.hook = async (u, method, body) => {
    if (u === '/api/ai/store-in') { sent = body; return json({ error: 'Karte wurde bereits ausgeführt', code: 'card_executed', result: 'Bauteil X: 0 → 3' }, 409); }
    return null;
  };
  let saved = 0;
  const props = cardProps({ kind: 'store_in', card_id: 'c0123456789', part_id: 1, variant_id: 2, part: 'X', variant: 'Y', box_id: 5, compartment: '01', quantity: 3, box: 'Sortiment', free: [], warnings: [], state: '' });
  props.onstate = () => { saved++; };
  const app = mount(StoreInCard, { target: document.body, props });
  await settle();
  [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === en['storein.store']).click();
  await settle();
  server.hook = null;
  assert.equal(sent.card_id, 'c0123456789', 'the card id goes along');
  assert.equal(props.view.state, 'stored');
  assert.match(document.body.textContent, /Bauteil X: 0 → 3/);
  assert.equal(saved, 1, 'the state is saved into the conversation');
  unmount(app);
});

test('another token in the same tab: the chat of the one before goes', async () => {
  document.body.innerHTML = '';
  const app = mount(AiChat, { target: document.body, props: {} });
  await settle();
  chat.messages.push({ role: 'user', content: 'Geheim von vorher' });
  flushSync();
  // the server knows no conversation of the new token
  server.hook = async (u, method, body, headers) => (u === '/api/ai/conversations' && method === 'GET' && headers.Authorization === 'Bearer anderer-token' ? json([]) : null);
  session.token = 'anderer-token';
  await settle();
  assert.deepEqual(chat.messages, [], 'not shown to the new owner');
  assert.equal(chat.conversationId, null, 'nothing of the one before is written to');
  assert.deepEqual(chat.conversations, [], 'the new owner\'s list');
  assert.ok(!document.body.textContent.includes('Geheim von vorher'));
  server.hook = null;
  session.token = '';
  await settle();
  unmount(app);
});

test('Tab in the empty input fills in "New part", with text Tab moves on', async () => {
  document.body.innerHTML = '';
  const app = mount(AiChat, { target: document.body, props: {} });
  await settle();
  const field = document.querySelector('form.ask input[type=text]');
  assert.ok(field.placeholder.includes(en['parts.new']), 'the suggestion is shown');
  input(field, '');
  flushSync();
  const tab = () => { const e = new window.KeyboardEvent('keydown', { key: 'Tab', bubbles: true, cancelable: true }); field.dispatchEvent(e); return e; };
  let e = tab();
  await settle();
  assert.ok(e.defaultPrevented);
  assert.equal(field.value, `${en['parts.new']} `);
  assert.equal(field.selectionStart, field.value.length, 'the cursor at the end');
  e = tab();
  assert.ok(!e.defaultPrevented, 'with text: normal focus move');
  assert.equal(field.value, `${en['parts.new']} `);
  // Shift+Tab on the empty input: focus back as usual
  input(field, '');
  flushSync();
  const back = new window.KeyboardEvent('keydown', { key: 'Tab', shiftKey: true, bubbles: true, cancelable: true });
  field.dispatchEvent(back);
  assert.ok(!back.defaultPrevented);
  unmount(app);
});
