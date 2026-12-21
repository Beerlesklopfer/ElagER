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
const server = { conversations: new Map(), next: 1, boxes: [{ id: 5, bezeichnung: 'Sortiment' }], puts: [] };
const json = (body, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
globalThis.fetch = async (url, opts = {}) => {
  const u = String(url);
  const method = opts.method ?? 'GET';
  const body = opts.body ? JSON.parse(opts.body) : null;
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
    if (method === 'PUT') { server.puts.push(body.messages); c.messages = body.messages; c.updated = server.next++; return json(summary(c)); }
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
const { chat } = await import('../../lib/aichat.svelte.js');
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
  const saved = server.puts.at(-1);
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
