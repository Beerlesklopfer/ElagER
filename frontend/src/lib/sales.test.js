// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// node --test: number input of the invoice editor.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { decInput, decShow } from './sales.js';

test('German and English decimals become plain decimal strings', () => {
  assert.equal(decInput('12,50'), '12.50');
  assert.equal(decInput('1.234,5'), '1234.5');
  assert.equal(decInput('12.50'), '12.50');
  assert.equal(decInput(' 3 '), '3');
  assert.equal(decInput('-2,5'), '-2.5');
  assert.equal(decInput(',5'), '0.5');
  assert.equal(decInput('7,'), '7');
  assert.equal(decInput('1 234,00 €'), '1234.00');
});

test('no number is null, never 0', () => {
  for (const v of ['', 'abc', '1,2,3', '1.2.3', '--1', null, undefined, '1e3']) assert.equal(decInput(v), null, String(v));
});

test('server decimals shown without trailing zeros', () => {
  assert.equal(decShow('12.50'), '12,5');
  assert.equal(decShow('3.000'), '3');
  assert.equal(decShow('120'), '120');
  assert.equal(decShow('0.10', false), '0.1');
  assert.equal(decShow(null), '');
});
