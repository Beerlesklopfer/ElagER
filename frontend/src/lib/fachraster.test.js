// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// node --test: compartment labels of a box with a split drawer (Allit Sorter 2, drawer 43).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseLayout, parseNames, drawers, fillDrawers, fachLabelCells, drawerLabelPick, nameBaseline, namesToSave, baselineAfterSave, NAME_MAX } from './fachraster.js';

// 5 × 10 drawers, 43 and 44 split front/back, entries in both halves of 43
const box = { groesse: '5x10', geteilt: '43 44', fachnamen: {} };
const contents = [
  { id: 1, lagernr: '43h', bauteil: 'ESP32-C3 SuperMini', bezeichnung: 'ESP 8266 ESP32' },
  { id: 2, lagernr: '43v', bauteil: 'ESP 12F', bezeichnung: 'ESP 8266 ESP32' },
  { id: 3, lagernr: '42', bauteil: 'BISS0001', bezeichnung: 'PIR Motion detector' },
];
const sorter = (b = box) => {
  const cells = drawers(5, 10, parseLayout(b));
  fillDrawers(cells, contents.map((e) => ({ ...e })), parseNames(b));
  return cells;
};

test('box view: one field per physical drawer, never 43v/43h', () => {
  const fields = fachLabelCells(sorter());
  assert.equal(fields.length, 50);
  assert.ok(!fields.some((f) => /[vh]$/.test(f.nr)));
  const f43 = fields.filter((f) => f.n === 43);
  assert.deepEqual(f43.map((f) => [f.nr, f.text]), [['43', 'ESP 8266 ESP32']]);
});

test('compartment window: the split drawer prints as one label "43"', () => {
  const cells = sorter();
  const d43 = cells.find((c) => c.nr === '43');
  assert.equal(d43.items.length, 2);
  const picked = drawerLabelPick(d43);
  assert.deepEqual(picked, ['43']);
  const printed = fachLabelCells(cells).filter((f) => picked.includes(f.nr));
  assert.deepEqual(printed.map((f) => [f.nr, f.text]), [['43', 'ESP 8266 ESP32']]);
});

test('a stored designation wins and is marked as stored', () => {
  const fields = fachLabelCells(sorter({ ...box, fachnamen: { 43: 'ESP-Module', 2: 'Reserve' } }));
  const by = (n) => fields.find((f) => f.n === n);
  assert.deepEqual([by(43).nr, by(43).text, by(43).stored], ['43', 'ESP-Module', 'ESP-Module']);
  assert.deepEqual([by(2).text, by(2).stored], ['Reserve', 'Reserve']);
  assert.equal(by(42).stored, null);
});

// the print dialog: what it saves as designations is measured against the texts it opened with
const opened = (b = box) => structuredClone(fachLabelCells(sorter(b)));

test('print dialog: nothing changed, nothing saved, even after the box was reloaded with a new name', () => {
  // the dialog opens with the old texts (cloned), then the drawer window's rename lands
  // and the caller's defaults reload: the dialog's own baseline still says "unchanged"
  const v = opened();
  const base = nameBaseline(v);
  const reloaded = fachLabelCells(sorter({ ...box, fachnamen: { 43: 'ESP-Module' } }));
  assert.equal(reloaded.find((c) => c.n === 43).text, 'ESP-Module');
  assert.deepEqual(namesToSave(v, base), { namen: {}, tooLong: [] });
});

test('print dialog: a typed text is saved, an emptied stored one removed, an emptied derived one not', () => {
  const v = opened({ ...box, fachnamen: { 2: 'Reserve' } });
  const base = nameBaseline(v);
  const by = (n) => v.find((c) => c.n === n);
  by(43).text = '  ESP-Module ';
  by(2).text = '';
  by(42).text = '';
  assert.deepEqual(namesToSave(v, base).namen, { 43: 'ESP-Module', 2: null });
  // saved: the baseline follows, a second print saves nothing again
  const after = baselineAfterSave(base, v, namesToSave(v, base).namen);
  for (const c of v) if (c.n === 2) c.stored = null;
  assert.deepEqual(namesToSave(v, after).namen, {});
});

test('print dialog: a text over the limit is not saved (printed anyway), the rest is', () => {
  const v = opened();
  const by = (n) => v.find((c) => c.n === n);
  const base = nameBaseline(v);
  by(42).text = 'x'.repeat(NAME_MAX + 1);
  by(43).text = 'ä'.repeat(NAME_MAX); // characters, not UTF-16 units or bytes
  const r = namesToSave(v, base);
  assert.deepEqual(r.tooLong, ['42']);
  assert.deepEqual(Object.keys(r.namen), ['43']);
});
