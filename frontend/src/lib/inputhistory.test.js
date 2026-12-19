// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// node --test: Up/Down history of the AI chat input.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHistory, historyKey } from './inputhistory.js';

const mem = (init = {}) => {
  const m = new Map(Object.entries(init));
  return { getItem: (k) => (m.has(k) ? m.get(k) : null), setItem: (k, v) => m.set(k, v), m };
};

test('up walks back, down forward, past the newest the draft returns', () => {
  const h = createHistory('h', mem());
  h.push('Was ist das?');
  h.push('Bitte einlagern!');
  assert.equal(h.up('angefangen'), 'Bitte einlagern!');
  assert.equal(h.up('Bitte einlagern!'), 'Was ist das?');
  assert.equal(h.up('Was ist das?'), null, 'oldest reached');
  assert.equal(h.down(), 'Bitte einlagern!');
  assert.equal(h.down(), 'angefangen', 'draft back');
  assert.equal(h.down(), null, 'not browsing any more');
});

test('empty, blank and repeated questions', () => {
  const h = createHistory('h', mem());
  assert.equal(h.up(''), null);
  assert.equal(h.down(), null);
  h.push('  ');
  h.push('2');
  h.push(' 2 ');
  assert.deepEqual(h.items, ['2']);
});

test('kept in storage, capped, broken storage tolerated', () => {
  const s = mem();
  const h = createHistory('k', s, 3);
  for (const q of ['a', 'b', 'c', 'd']) h.push(q);
  assert.deepEqual(h.items, ['b', 'c', 'd']);
  assert.deepEqual(createHistory('k', s, 3).items, ['b', 'c', 'd'], 'survives reload');
  assert.deepEqual(createHistory('k', mem({ k: '{kaputt' })).items, []);
  assert.deepEqual(createHistory('k', mem({ k: '[1,"x",""]' })).items, ['x']);
  const full = { getItem: () => null, setItem: () => { throw new Error('quota'); } };
  const h2 = createHistory('k', full);
  h2.push('x');
  assert.deepEqual(h2.items, ['x'], 'stays in memory');
});

test('push and reset end browsing', () => {
  const h = createHistory('h', mem());
  h.push('a');
  h.push('b');
  h.up('');
  h.reset();
  assert.equal(h.down(), null);
  assert.equal(h.up('neu'), 'b');
  h.push('c');
  assert.equal(h.up(''), 'c');
});

test('one key per user', () => {
  assert.equal(historyKey('elager.aichat.history', ''), 'elager.aichat.history');
  assert.equal(historyKey('elager.aichat.history', null), 'elager.aichat.history');
  assert.equal(historyKey('elager.aichat.history', ' Änne M. '), 'elager.aichat.history.%C3%84nne%20M.');
  const s = mem();
  createHistory(historyKey('h', 'a'), s).push('von a');
  assert.deepEqual(createHistory(historyKey('h', 'b'), s).items, []);
  assert.deepEqual(createHistory(historyKey('h', 'a'), s).items, ['von a']);
});
