// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// node --test: goods receipt assistant (quantities, targets, next line, summary).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { qtyState, pieces, packsFromLabel, targetFields, overMax, receiveBody, samePlace, nextLine, summary } from './goodsin.js';

test('quantity against the open packs', () => {
  assert.equal(qtyState(null, 2), 'invalid');
  assert.equal(qtyState(0, 2), 'invalid');
  assert.equal(qtyState(1, 2), 'partial');
  assert.equal(qtyState(2, 2), 'full');
  assert.equal(qtyState(3, 2), 'over');
  assert.equal(qtyState(0.1 + 0.2, 0.3), 'full');
  assert.equal(pieces(3, 10), 30);
  assert.equal(pieces(1.5, 0), 1.5);
  assert.equal(pieces(0.1, 3), 0.3);
});

test('packs from a label quantity', () => {
  assert.equal(packsFromLabel(100, 10), 10);
  assert.equal(packsFromLabel(25, 10), null);
  assert.equal(packsFromLabel(25, null), 25);
  assert.equal(packsFromLabel(null, 10), null);
});

test('targets and the receive body', () => {
  assert.equal(targetFields(null), null);
  assert.deepEqual(targetFields({ place_id: 7, box_id: 3, compartment: '02' }), { bauteilkiste_id: 7 });
  assert.deepEqual(targetFields({ box_id: '3', compartment: ' 15v ' }), { kiste_id: 3, lagernr: '15v' });
  assert.deepEqual(targetFields({ box_id: 3, compartment: '' }), { kiste_id: 3 });
  assert.equal(targetFields({ box_id: '' }), null);
  assert.deepEqual(receiveBody(2, { place_id: 7 }), { menge: 2, bauteilkiste_id: 7 });
  // a split: the reserve box only when the place has no reserve place yet
  assert.deepEqual(receiveBody(2, { place_id: 7, has_reserve: false }, { on: true, box_id: '9' }),
    { menge: 2, bauteilkiste_id: 7, split_reserve: true, split: { reserve_kiste_id: 9 } });
  assert.deepEqual(receiveBody(2, { place_id: 7, has_reserve: true }, { on: true, box_id: 9 }),
    { menge: 2, bauteilkiste_id: 7, split_reserve: true });
  assert.deepEqual(receiveBody(2, { place_id: 7 }, { on: false, box_id: 9 }), { menge: 2, bauteilkiste_id: 7 });
});

test('over the maximum of a place', () => {
  assert.equal(overMax({ place_id: 1, stock: 40, max: 50 }, 10), false);
  assert.equal(overMax({ place_id: 1, stock: 40, max: 50 }, 11), true);
  assert.equal(overMax({ place_id: 1, stock: 40, max: null }, 1000), false);
  assert.equal(overMax({ box_id: 3, compartment: '02', max: 5 }, 10), false);
});

test('same place', () => {
  assert.ok(samePlace({ place_id: 3 }, { place_id: 3 }));
  assert.ok(!samePlace({ place_id: 3 }, { box_id: 1, compartment: '03' }));
  assert.ok(samePlace({ box_id: 1, compartment: '03' }, { box_id: '1', compartment: ' 03' }));
  assert.ok(!samePlace(null, { box_id: 1 }));
});

test('next line and summary', () => {
  const lines = [{ id: 1, receivable: true }, { id: 2, receivable: false }, { id: 3, receivable: true }, { id: 4, receivable: true }];
  assert.equal(nextLine(lines, new Set()).id, 1);
  assert.equal(nextLine(lines, new Set([1])).id, 3);
  assert.equal(nextLine(lines, new Set(), 3).id, 4);
  assert.equal(nextLine(lines, new Set([1]), 4).id, 3);
  // a scanned code wins
  assert.equal(nextLine(lines, new Set(), 1, [4]).id, 4);
  assert.equal(nextLine(lines, new Set([4]), 1, [4]).id, 3);
  assert.equal(nextLine(lines, new Set([1, 3, 4])), null);
  const s = summary(lines, [{ id: 1, status: 5 }, { id: 3, status: 3 }, { id: 1, status: 3 }, { id: 4, status: 5 }]);
  assert.equal(s.done.length, 4);
  assert.deepEqual(s.open.map((l) => l.id), [2, 4]);
});
