// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { disposalBody, disposalForm, takesMoney, liveDisposals } from './disposal.js';
import { decInput } from './sales.js';

test('a sale takes proceeds and a money account', () => {
  const b = disposalBody({ art: 'verkauf', am: '2026-12-20', betrag: '150,50', konto: 'bank', bankkonto_id: '3', grund: '' }, decInput);
  assert.deepEqual(b, { art: 'verkauf', am: '2026-12-20', betrag: '150.50', konto: 'bank', bankkonto_id: 3 });
  const z = disposalBody({ art: 'verkauf', am: '', betrag: '', konto: 'kasse' }, decInput);
  assert.equal(z.betrag, '0');
  assert.equal(z.am, null);
  assert.equal(z.konto, 'kasse');
  assert.ok(!('bankkonto_id' in z));
  assert.equal(disposalBody({ art: 'verkauf', betrag: '-5' }, decInput), null);
  assert.equal(disposalBody({ art: 'verkauf', betrag: 'abc' }, decInput), null);
});

test('scrapping books no money', () => {
  const b = disposalBody({ art: 'verschrottung', am: '2026-12-01', betrag: '99', konto: 'bank', grund: ' alt ' }, decInput);
  assert.deepEqual(b, { art: 'verschrottung', am: '2026-12-01', grund: 'alt' });
});

test('a loss needs a reason, the compensation is optional', () => {
  assert.equal(disposalBody({ art: 'verlust', grund: '' }, decInput), null);
  const b = disposalBody({ art: 'verlust', grund: 'Diebstahl', entschaedigung: '' }, decInput);
  assert.deepEqual(b, { art: 'verlust', am: null, grund: 'Diebstahl' });
  assert.equal(takesMoney('verlust', { entschaedigung: '' }), false);
  const e = disposalBody({ art: 'verlust', grund: 'Defekt', entschaedigung: '80', konto: 'paypal' }, decInput);
  assert.equal(e.entschaedigung, '80');
  assert.equal(e.konto, 'paypal');
  const later = disposalBody({ art: 'verlust', am: '2026-12-01', grund: 'Defekt', entschaedigung: '80', entschaedigung_am: '2026-12-15' }, decInput);
  assert.equal(later.entschaedigung_am, '2026-12-15');
  const same = disposalBody({ art: 'verlust', am: '2026-12-01', grund: 'Defekt', entschaedigung: '80', entschaedigung_am: '2026-12-01' }, decInput);
  assert.ok(!('entschaedigung_am' in same));
  const none = disposalBody({ art: 'verlust', am: '2026-12-01', grund: 'Defekt', entschaedigung: '', entschaedigung_am: '2026-12-15' }, decInput);
  assert.ok(!('entschaedigung_am' in none), 'no date without compensation');
});

test('a withdrawal needs the Teilwert and no money account', () => {
  assert.equal(disposalBody({ art: 'entnahme', betrag: '' }, decInput), null);
  const b = disposalBody({ art: 'entnahme', betrag: '40', konto: 'bank', bankkonto_id: '1' }, decInput);
  assert.deepEqual(b, { art: 'entnahme', am: null, betrag: '40' });
  assert.equal(disposalBody({ art: 'tausch' }, decInput), null);
});

test('the form carries the fields with confirm and the file', () => {
  const fd = disposalForm({ art: 'verschrottung' }, null);
  assert.deepEqual(JSON.parse(fd.get('felder')), { art: 'verschrottung', confirm: true });
  assert.equal(fd.get('datei'), null);
  const f = new File(['x'], 'beleg.pdf', { type: 'application/pdf' });
  assert.equal(disposalForm({ art: 'verlust' }, f).get('datei').name, 'beleg.pdf');
});

test('reversed disposals are not in force', () => {
  assert.deepEqual(liveDisposals({ abgaenge: [{ id: 1, storno_am: '2026-12-02' }, { id: 2, storno_am: null }] }).map((d) => d.id), [2]);
  assert.deepEqual(liveDisposals({}), []);
});
