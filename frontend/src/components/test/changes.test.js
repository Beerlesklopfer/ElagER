// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Live refresh (changes.js): which batches touch a view, batching of quick ones, and the
// hint instead of a reload while a view holds unsaved input.
import { test } from 'node:test';
import assert from 'node:assert/strict';

globalThis.fetch = async () => new Response('[]', { status: 200, headers: { 'content-type': 'application/json' } });
const { affects, applyChanges, watchChanges, liveReload } = await import('../../lib/changes.js');
const wait = (ms) => new Promise((r) => setTimeout(r, ms));

test('a batch touches the kinds and rows asked for', () => {
  const b = { changes: [{ kind: 'box', table: 'kiste', id: 9 }, { kind: 'stock', table: 'bauteilbewegung', id: null }], all: false };
  assert.ok(affects(b, ['box']));
  assert.ok(affects(b, ['stock']));
  assert.ok(!affects(b, ['project']));
  assert.ok(affects(b, ['box'], 'kiste', [9]));
  assert.ok(!affects(b, ['box'], 'kiste', [5]));
  assert.ok(affects({ changes: [], all: true }, ['project']), 'missed batches touch everything');
});

test('quick batches arrive together; unsaved input gets a hint instead of a reload', async () => {
  const seen = [];
  const off = watchChanges(['stock'], (b) => seen.push(b), { delay: 20 });
  applyChanges({ type: 'changed', changes: [{ kind: 'stock', table: 'bauteilkiste', id: 1 }] });
  applyChanges({ type: 'changed', changes: [{ kind: 'project', table: 'projekt', id: 2 }] });
  applyChanges({ type: 'changed', changes: [{ kind: 'stock', table: 'bauteilkiste', id: 3 }] });
  await wait(50);
  assert.equal(seen.length, 1);
  assert.deepEqual(seen[0].changes.map((c) => c.id), [1, 3]);
  off();
  applyChanges({ type: 'changed', changes: [{ kind: 'stock', table: 'bauteilkiste', id: 4 }] });
  await wait(50);
  assert.equal(seen.length, 1, 'unsubscribed');

  let dirty = true, reloads = 0, stale = false;
  const off2 = liveReload(['part'], () => reloads++, { delay: 5, dirty: () => dirty, onstale: (v) => (stale = v) });
  applyChanges({ type: 'changed', changes: [{ kind: 'part', table: 'bauteil', id: 7 }] });
  await wait(30);
  assert.deepEqual([reloads, stale], [0, true]);
  dirty = false;
  applyChanges({ type: 'changed', changes: [{ kind: 'part', table: 'bauteil', id: 7 }] });
  await wait(30);
  assert.equal(reloads, 1);
  off2();
});
