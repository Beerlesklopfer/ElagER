// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { emptyFilter, filterAccounts, distinct, deletable, changes } from './chart.js';

const list = [
  { konto: '1890', bezeichnung: 'Privateinlagen', typ: 'passiv', klasse: 1, euer_zeile: null, quelle: 'elager', bebucht: true, aktiv: true, stb_pruefen: true, vorlage: true, buchungsfaelle: ['privateinlage'] },
  { konto: '4910', bezeichnung: 'Porto', typ: 'aufwand', klasse: 4, euer_zeile: 'Porto, Telefon', quelle: 'gnucash', bebucht: false, aktiv: true, stb_pruefen: false, vorlage: true, buchungsfaelle: ['porto'] },
  { konto: '4945', bezeichnung: 'Messekosten', typ: null, klasse: 4, euer_zeile: null, quelle: 'eigen', bebucht: false, aktiv: false, stb_pruefen: false, vorlage: false, buchungsfaelle: [] },
];
const f = (x) => ({ ...emptyFilter(), ...x });
const nr = (l) => l.map((a) => a.konto);

test('filters by text, type, class, line, origin and flags', () => {
  assert.deepEqual(nr(filterAccounts(list, f({}))), ['1890', '4910', '4945']);
  assert.deepEqual(nr(filterAccounts(list, f({ q: '49' }))), ['4910', '4945']);
  assert.deepEqual(nr(filterAccounts(list, f({ q: 'PORTO' }))), ['4910']);
  assert.deepEqual(nr(filterAccounts(list, f({ typ: 'aufwand' }))), ['4910']);
  assert.deepEqual(nr(filterAccounts(list, f({ typ: '-' }))), ['4945']);
  assert.deepEqual(nr(filterAccounts(list, f({ klasse: '1' }))), ['1890']);
  assert.deepEqual(nr(filterAccounts(list, f({ zeile: '-' }))), ['1890', '4945']);
  assert.deepEqual(nr(filterAccounts(list, f({ zeile: 'Porto, Telefon' }))), ['4910']);
  assert.deepEqual(nr(filterAccounts(list, f({ herkunft: 'eigen' }))), ['4945']);
  assert.deepEqual(nr(filterAccounts(list, f({ bebucht: 'ja' }))), ['1890']);
  assert.deepEqual(nr(filterAccounts(list, f({ bebucht: 'nein', aktiv: 'ja' }))), ['4910']);
  assert.deepEqual(nr(filterAccounts(list, f({ aktiv: 'nein' }))), ['4945']);
  assert.deepEqual(nr(filterAccounts(list, f({ pruefen: 'ja' }))), ['1890']);
});

test('distinct values and the delete rule', () => {
  assert.deepEqual(distinct(list, 'quelle'), ['eigen', 'elager', 'gnucash']);
  assert.deepEqual(distinct(list, 'euer_zeile'), ['Porto, Telefon']);
  assert.deepEqual(list.map(deletable), [false, false, true]);
});

test('changes sends only what differs', () => {
  const a = list[1];
  assert.deepEqual(changes(a, { ...a }), {});
  assert.deepEqual(changes(a, { ...a, bezeichnung: ' Porto neu ', euer_zeile: '' }), { bezeichnung: 'Porto neu', euer_zeile: null });
  assert.deepEqual(changes(a, { ...a, typ: '', stb_pruefen: true, aktiv: false }), { typ: null, stb_pruefen: true, aktiv: false });
});
