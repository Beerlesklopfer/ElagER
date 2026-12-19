// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// node --test: input rules of the booking dialogs (StockDialog).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { knownStock, parseAmount, initialAmount, scanGuard, splitAmount } from './stockinput.js';

test('a missing stock is unknown, never 0', () => {
  assert.equal(knownStock({ menge: 30 }), 30);
  assert.equal(knownStock({ menge: 0 }), 0);
  assert.equal(knownStock({ menge: '4,5' }), 4.5);
  assert.equal(knownStock({}), null);
  assert.equal(knownStock({ menge: null }), null);
  assert.equal(knownStock({ menge: '' }), null);
  assert.equal(knownStock(null), null);
  assert.equal(knownStock({ menge: 'abc' }), null);
});

test('a count starts empty, whatever the place holds', () => {
  // before: amount = entry?.menge ?? 0 – one Enter booked the shown (or a made-up 0) stock
  assert.equal(initialAmount('count', { id: 703, menge: 30 }), '');
  assert.equal(initialAmount('count', { id: 703 }), '');
  assert.equal(initialAmount('count', null), '');
  assert.equal(initialAmount('in', { menge: 3 }), '');
  assert.equal(initialAmount('out', { menge: 3 }), '');
  // a move takes the whole place, but only a known stock
  assert.equal(initialAmount('move', { menge: 2 }), 2);
  assert.equal(initialAmount('move', { menge: 0 }), 0);
  assert.equal(initialAmount('move', { id: 707 }), '');
});

test('only a typed number is a quantity', () => {
  assert.equal(parseAmount('0'), 0);
  assert.equal(parseAmount(' 12 '), 12);
  assert.equal(parseAmount('1,5'), 1.5);
  assert.equal(parseAmount('2.25'), 2.25);
  assert.equal(parseAmount(',5'), 0.5);
  for (const bad of ['', ' ', 'EL-V1097', '-3', '1e3', '0x1', '3 4', '1,2,3', null, undefined]) {
    assert.equal(parseAmount(bad), null, String(bad));
  }
});

/** Feeds keys with the given gaps (ms) and returns what the guard said about the last one. */
function feed(keys, gapMs, start = 1000) {
  const g = scanGuard();
  let t = start;
  let r = false;
  for (const k of keys) { r = g.key(k, t); t += gapMs; }
  return r;
}

test('a scanner typing a Kanban code and Enter does not submit', () => {
  assert.equal(feed([...'EL-V1097', 'Enter'], 4), true);
  // an EAN of digits only would otherwise be a valid "count"
  assert.equal(feed([...'4006381333931', 'Enter'], 8), true);
});

test('typing by hand submits', () => {
  assert.equal(feed(['3', 'Enter'], 150), false);
  assert.equal(feed([...'1250', 'Enter'], 90), false);
  // a fast typist: short number, quick Enter
  assert.equal(feed(['3', '0', 'Enter'], 20), false);
  // Backspace and arrows break a run
  assert.equal(feed(['1', '2', 'Backspace', '3', '4', 'Enter'], 10), false);
});

test('scanned digits left in the field do not submit on a later Enter either', () => {
  // a scanner configured without Enter suffix: the code stays in the field
  const g = scanGuard();
  let t = 0;
  for (const k of '4006381333931') { g.key(k, t); t += 5; }
  assert.equal(g.key('Enter', t + 800), true);
  assert.equal(g.scanned, true);
  // after the dialog cleared the field, typing by hand submits again
  g.reset();
  assert.equal(g.key('7', 5000), false);
  assert.equal(g.key('Enter', 5200), false);
});

test('booking in fills the place up to its maximum, the rest goes into the reserve', () => {
  assert.deepEqual(splitAmount(80, 100, 50), { home: 20, reserve: 30 });
  assert.deepEqual(splitAmount(80, null, 50), { home: 50, reserve: 0 });
  assert.deepEqual(splitAmount(100, 100, 7), { home: 0, reserve: 7 });
  assert.deepEqual(splitAmount(0.1, 0.4, 0.5), { home: 0.3, reserve: 0.2 });
  assert.deepEqual(splitAmount(10, 5, -3), { home: -3, reserve: 0 });
});
