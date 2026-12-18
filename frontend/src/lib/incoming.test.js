// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { toForm, fromForm, amountsOk, EXPENSE_CASES } from './incoming.js';
import { decInput } from './sales.js';

test('a document becomes a form and back', () => {
  const f = toForm({ adr_id: 60, fremd_belegnr: 'R-4711', belegdatum: '2026-12-10', brutto: '22.60', netto_19: '10.00', ust_19: '1.90', lieferant_name: 'Bauteile Versand GmbH' });
  assert.equal(f.brutto, '22,6');
  assert.equal(f.netto_7, '');
  const b = fromForm({ ...f, buchungsfall: 'wareneingang' }, decInput);
  assert.equal(b.brutto, '22.6');
  assert.equal(b.netto_7, null);
  assert.equal(b.adr_id, 60);
  assert.equal(b.buchungsfall, 'wareneingang');
  assert.ok(!('lieferant_name' in b), 'with an address the server takes its data');
});

test('without an address the supplier data of the invoice go along', () => {
  const b = fromForm(toForm({ lieferant_name: 'Neu GmbH', lieferant_ustidnr: 'DE1' }), decInput);
  assert.equal(b.lieferant_name, 'Neu GmbH');
  assert.equal(b.adr_id, null);
});

test('bad or negative amounts are refused, the payment date needs a payment', () => {
  assert.equal(fromForm(toForm({ brutto: 'abc' }), decInput), null);
  assert.equal(fromForm({ ...toForm(), brutto: '-1' }, decInput), null);
  const b = fromForm({ ...toForm(), zahlungsart: '', bezahlt_am: '2026-12-01' }, decInput);
  assert.equal(b.bezahlt_am, null);
});

test('amounts per rate add up', () => {
  assert.ok(amountsOk({ brutto: '22,60', netto_19: '10', ust_19: '1,90', netto_7: '10', ust_7: '0,70' }, decInput));
  assert.ok(!amountsOk({ brutto: '22,50', netto_19: '10', ust_19: '1,90', netto_7: '10', ust_7: '0,70' }, decInput));
  assert.ok(amountsOk({ brutto: '5' }, decInput));
  assert.equal(EXPENSE_CASES.length, 8);
});
