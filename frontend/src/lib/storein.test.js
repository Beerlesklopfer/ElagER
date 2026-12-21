// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cardOf, canStore, transferOf, canTransfer, storedLine, transferredLine } from './storein.js';

test('a store-in card sends only its fields, numbers as numbers', () => {
  assert.deepEqual(cardOf({ part_id: '10', variant_name: ' RM 2,54 ', box_id: 5, quantity: '2,5', free: ['01'], state: 'x', kind: 'store_in' }), { part_id: 10, variant_name: 'RM 2,54', box_id: 5, quantity: 2.5 });
  assert.ok(canStore({ part_id: 10, variant_id: 20, box_id: 5, quantity: 1 }));
  assert.ok(!canStore({ part_id: 10, variant_id: 20, box_id: 5, quantity: 0 }));
});

test('a transfer card sends source, target and quantity only', () => {
  const v = { kind: 'transfer', from_place_id: 30, box_id: '6', compartment: ' 02 ', quantity: '3', part: 'x', free: ['03'], available: 4, warnings: [] };
  assert.deepEqual(transferOf(v), { from_place_id: 30, box_id: 6, compartment: '02', quantity: 3 });
  assert.ok(canTransfer(v));
  assert.ok(!canTransfer({ ...v, from_place_id: null }));
  assert.ok(!canTransfer({ ...v, box_id: '' }));
  assert.ok(!canTransfer({ ...v, quantity: 0 }));
  assert.equal(storedLine({ text: 'A' }), 'Eingelagert: A');
  assert.equal(transferredLine({ text: 'B' }), 'Umgelagert: B');
});
