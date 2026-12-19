// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// node --test: purchase orders to suppliers.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { decSum, selectable, selectedIds, selectedSum, poStatusClass, sendReady, unitPrice } from './purchase.js';

test('decimal strings add up exactly', () => {
  assert.equal(decSum(['0.10', '0.20']), '0.30');
  assert.equal(decSum(['2.70', '13.5', null, '']), '16.20');
  assert.equal(decSum(['1.005']), '1.01');
  assert.equal(decSum(['-1.50', '1']), '-0.50');
  assert.equal(decSum([null, undefined]), null);
  assert.equal(decSum([]), null);
});

const lines = [
  { id: 1, gesamt: '2.70' },
  { id: 5, gesamt: null },
  { id: 3, gesamt: '10.00', in_bestellung: 'BE2026-0001' },
  { id: 2, gesamt: '0.30' },
];

test('lines in another draft cannot be ticked', () => {
  assert.deepEqual(selectable(lines).map((l) => l.id), [1, 5, 2]);
  assert.deepEqual(selectable(null), []);
});

test('ticked lines keep the listed order; lines of another draft stay out', () => {
  const ticked = { 2: true, 1: true, 3: true };
  assert.deepEqual(selectedIds(lines, ticked), [1, 2]);
  assert.equal(selectedSum(lines, ticked), '3.00');
  assert.equal(selectedSum(lines, { 5: true }), null);
});

test('status classes', () => {
  assert.equal(poStatusClass('versendet'), 'ok');
  assert.equal(poStatusClass('storniert'), 'bad');
  assert.equal(poStatusClass('Entwurf'), '');
});

test('sending needs the check tick, and the resend tick for a sent order', () => {
  const mail = { an: 'shop@example.com', betreff: 'Bestellung BE2026-0001', text: 'Hallo', schon_versendet: false, probleme: [] };
  assert.equal(sendReady(mail, { checked: false }), false);
  assert.equal(sendReady(mail, { checked: true }), true);
  assert.equal(sendReady(mail, { checked: true, sending: true }), false);
  assert.equal(sendReady({ ...mail, an: 'kein-mail' }, { checked: true }), false);
  assert.equal(sendReady({ ...mail, text: '  ' }, { checked: true }), false);
  assert.equal(sendReady({ ...mail, probleme: ['Position 1: ohne Menge'] }, { checked: true }), false);
  const sent = { ...mail, schon_versendet: true };
  assert.equal(sendReady(sent, { checked: true }), false);
  assert.equal(sendReady(sent, { checked: true, again: true }), true);
  assert.equal(sendReady(null, { checked: true }), false);
  assert.equal(sendReady({ ...mail, abschluss_offen: true }, { checked: true, again: true }), false, 'complete it instead');
});

test('unit prices keep up to four decimals', () => {
  const nb = (s) => s.replace(/\u00a0/g, ' ');
  assert.equal(nb(unitPrice('0.0123')), '0,0123 €');
  assert.equal(nb(unitPrice('1.5')), '1,50 €');
  assert.equal(nb(unitPrice('2.12345')), '2,1235 €');
  assert.equal(unitPrice(null), '');
  assert.equal(nb(unitPrice('0.0123', 'en-GB')), '€0.0123');
});
