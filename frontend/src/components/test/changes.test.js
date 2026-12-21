// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Live refresh (changes.js): which batches touch a view, batching of quick ones, and the
// hint instead of a reload while a view holds unsaved input.
import { test } from 'node:test';
import assert from 'node:assert/strict';

globalThis.fetch = async () => new Response('[]', { status: 200, headers: { 'content-type': 'application/json' } });
const { affects, applyChanges, watchChanges, liveReload, partTouched, refreshBoxes } = await import('../../lib/changes.js');
const { lookups } = await import('../../lib/lookups.svelte.js');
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

test('a part window reloads for its own part, variants, places and orders only', () => {
  const d = { varianten: [{ id: 20 }, { id: 21 }], lager: [{ id: 30 }], bestellungen: [{ id: 40 }] };
  const b = (...changes) => ({ changes, all: false });
  assert.ok(partTouched(b({ kind: 'part', table: 'bauteil', id: 10 }), 10, d));
  assert.ok(!partTouched(b({ kind: 'part', table: 'bauteil', id: 11 }), 10, d), 'another part');
  assert.ok(partTouched(b({ kind: 'variant', table: 'bauteilvariante', id: 21 }), 10, d));
  assert.ok(!partTouched(b({ kind: 'variant', table: 'bauteilvariante', id: 5 }), 10, d), 'a variant of another part');
  assert.ok(partTouched(b({ kind: 'variant', table: 'bauteilvariante', id: 99 }), 10, d), 'a new variant may be this part\'s');
  assert.ok(partTouched(b({ kind: 'stock', table: 'bauteilkiste', id: 30 }), 10, d));
  assert.ok(!partTouched(b({ kind: 'stock', table: 'bauteilkiste', id: 3 }, { kind: 'stock', table: 'bauteilbewegung', id: 500 }), 10, d), 'another part\'s stock and its journal');
  assert.ok(partTouched(b({ kind: 'stock', table: 'bauteilkiste', id: null }), 10, d), 'some place');
  assert.ok(partTouched(b({ kind: 'order', table: 'bestellen', id: 40 }), 10, d));
  assert.ok(!partTouched(b({ kind: 'order', table: 'bestellen', id: 39 }), 10, d));
  assert.ok(partTouched({ changes: [], all: true }, 10, d));
});

test('the box list follows changes once the lookups were loaded, an empty list too', async () => {
  const asked = [];
  const real = globalThis.fetch;
  globalThis.fetch = async (url) => {
    asked.push(String(url));
    return new Response(JSON.stringify([{ id: 1, bezeichnung: 'Erste Kiste' }]), { status: 200, headers: { 'content-type': 'application/json' } });
  };
  try {
    lookups.loaded = false;
    lookups.boxes = [];
    applyChanges({ type: 'changed', changes: [{ kind: 'box', table: 'kiste', id: 1 }] });
    assert.equal(refreshBoxes(), null, 'not loaded yet: the form loads them itself when it opens');
    assert.deepEqual(asked, []);
    // loaded on an empty database: the first box created elsewhere arrives live
    lookups.loaded = true;
    applyChanges({ type: 'changed', changes: [{ kind: 'box', table: 'kiste', id: 1 }] });
    await refreshBoxes();
    assert.deepEqual(asked, ['/api/boxes']);
    assert.deepEqual(lookups.boxes.map((b) => b.bezeichnung), ['Erste Kiste']);
  } finally {
    globalThis.fetch = real;
    lookups.loaded = false;
    lookups.boxes = [];
  }
});
