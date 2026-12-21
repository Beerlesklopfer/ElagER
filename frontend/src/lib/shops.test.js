// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { unitPriceAt, offerPreview, offerDefaults } from './shops.js';

const ct = { order_no: '311-10.0KHRCT-ND', breaks: [{ qty: 1, unit_price: 0.09 }, { qty: 10, unit_price: 0.048 }, { qty: 100, unit_price: 0.0165 }, { qty: 1000, unit_price: 0.0072 }] };

test('price at a quantity is the largest break up to it', () => {
  assert.equal(unitPriceAt(ct, 99), 0.048);
  assert.equal(unitPriceAt(ct, 100), 0.0165);
  assert.equal(unitPriceAt(ct, 0), null);
});

test('offer preview: price per pack and break in packs (as the server)', () => {
  assert.deepEqual(offerPreview(ct, 100, 100), { epreis: 1.65, vpemenge: 100, epmenge: 1, unit: 0.0165 });
  assert.equal(offerPreview(ct, 1000, 100).epmenge, 10);
  assert.equal(offerPreview(ct, 10, 1).epmenge, 10);
  assert.equal(offerPreview(ct, 7, 1), null);
  // a break below one pack: priced at the pieces really bought
  assert.deepEqual(offerPreview(ct, 10, 100), { epreis: 1.65, vpemenge: 100, epmenge: 1, unit: 0.0165 });
});

test('defaults follow the proposal, else the first break', () => {
  assert.deepEqual(offerDefaults({ suggestion: { order_no: 'A', break_qty: 100, pack: 100 } }), { order_no: 'A', break_qty: 100, pack: 100 });
  assert.deepEqual(offerDefaults({ variations: [{ order_no: 'B', breaks: [] }, ct] }), { order_no: ct.order_no, break_qty: 1, pack: 1 });
});
