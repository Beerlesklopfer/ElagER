// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { receiptMessages } from './wenr.js';

const fmt = { t: (k, p) => `${k}${p ? JSON.stringify(p) : ''}`, euro: (v) => `${v} €` };

test('the no-price hint comes once per session, other warnings always', () => {
  const seen = new Set();
  const r = { warnungen: ['Bestellposition #7 (I-1) ohne Preis – keine WE/RE-Buchung', 'Keine WE/RE-Buchung: Konto fehlt'] };
  const first = receiptMessages(r, fmt, seen);
  assert.equal(first.length, 2);
  assert.ok(first[0].text.includes('wenr.no_price_once'));
  const second = receiptMessages(r, fmt, seen);
  assert.deepEqual(second.map((m) => m.text), ['Keine WE/RE-Buchung: Konto fehlt']);
});

test('a receipt cleared against an invoice names the document and the amount', () => {
  const m = receiptMessages({ warnungen: [], ausgleich: [{ eingangsbeleg_id: 3, belegnr: 'EB2026-0003', buchungsnr: 'BU1', betrag: '11.90' }] }, fmt, new Set());
  assert.deepEqual(m, [{ kind: 'ok', text: 'wenr.settled_by{"nr":"EB2026-0003","betrag":"11.90 €"}' }]);
});

test('no answer, no messages', () => {
  assert.deepEqual(receiptMessages(null, fmt, new Set()), []);
});
