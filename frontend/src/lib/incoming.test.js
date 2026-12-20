// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { toForm, fromForm, amountsOk, EXPENSE_CASES, DOC_CASES, ASSET_CASE, AFA_METHODS, ownLines, suggestionLine } from './incoming.js';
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

test('a credit note: type code and original go along, an unchanged type code stays the server\'s', () => {
  const b = fromForm({ ...toForm({ adr_id: 60, brutto: '19' }), belegtyp: '381', bezug_id: 7 }, decInput);
  assert.equal(b.belegtyp, '381');
  assert.equal(b.bezug_id, 7);
  const back = fromForm({ ...toForm({ adr_id: 60, belegtyp: '381', bezug_id: 7 }), belegtyp: '' }, decInput);
  assert.equal(back.belegtyp, null, 'back to an invoice');
  assert.equal(back.bezug_id, null, 'no original without a credit note');
  const einvoice = fromForm(toForm({ adr_id: 60, typ: '384' }), decInput);
  assert.ok(!('belegtyp' in einvoice), 'the code of the file is not sent back');
  assert.equal(fromForm(toForm({ belegtyp: '380' }), decInput).belegtyp, undefined);
});

test('amounts per rate add up', () => {
  assert.ok(amountsOk({ brutto: '22,60', netto_19: '10', ust_19: '1,90', netto_7: '10', ust_7: '0,70' }, decInput));
  assert.ok(!amountsOk({ brutto: '22,50', netto_19: '10', ust_19: '1,90', netto_7: '10', ust_7: '0,70' }, decInput));
  assert.ok(amountsOk({ brutto: '5' }, decInput));
  assert.equal(EXPENSE_CASES.length, 8);
  // the fixed asset is a case of a document, but no expense
  assert.ok(DOC_CASES.includes(ASSET_CASE) && !EXPENSE_CASES.includes(ASSET_CASE));
  assert.deepEqual(AFA_METHODS, ['digital_1j']);
});

test('own receipt lines: exact cents, empty rows skipped, bad rows refused', () => {
  const r = ownLines([
    { bezeichnung: 'Schlauchschellen', menge: '4', einzelpreis: '1,25' },
    { bezeichnung: '', menge: '', einzelpreis: '' },
    { bezeichnung: 'Kabelbinder', menge: '3', einzelpreis: '0,10' },
  ], decInput);
  assert.equal(r.summe, '5.30');
  assert.equal(r.positionen.length, 2);
  assert.ok(!('verkaeufer' in r.positionen[0]));
  assert.equal(ownLines([{ bezeichnung: 'X', menge: '0', einzelpreis: '1' }], decInput), null);
  assert.equal(ownLines([{ bezeichnung: '', menge: '1', einzelpreis: '1' }], decInput), null);
  assert.equal(ownLines([{ bezeichnung: 'X', menge: '1', einzelpreis: '' }], decInput, true), null);
  const d = ownLines([{ bezeichnung: 'Ventil', menge: '2', einzelpreis: '18,90', verkaeufer: ' Baumarkt ', kaufdatum: '2025-03-01' }], decInput, true);
  assert.deepEqual(d.positionen[0], { bezeichnung: 'Ventil', menge: '2', einzelpreis: '18.90', verkaeufer: 'Baumarkt', kaufdatum: '2025-03-01' });
  assert.equal(d.summe, '37.80');
});

test('a stock movement becomes an editable line', () => {
  const l = suggestionLine({ bewegung_id: 7, bezeichnung: 'Magnetventil', menge: '2', epreis: null, bauteilvariante_id: 3, datum: '2025-03-01' });
  assert.deepEqual([l.bezeichnung, l.menge, l.einzelpreis, l.bauteilvariante_id, l.kaufdatum, l.lager_datum], ['Magnetventil', '2', '', 3, '', '2025-03-01'], 'no purchase date from the stock booking');
  const b = ownLines([{ ...l, einzelpreis: '18,90' }], decInput, true);
  assert.equal(b.positionen[0].bewegung_id, 7);
  assert.equal(b.positionen[0].kaufdatum, null);
  assert.equal(suggestionLine({ bezeichnung: 'X', menge: '1', epreis: '1.5' }).einzelpreis, '1,5');
});

test('the supplier order number travels as text, empty as null', () => {
  assert.equal(fromForm(toForm({ lieferant_auftrag: ' I-189846 ' }), decInput).lieferant_auftrag, 'I-189846');
  assert.equal(fromForm(toForm({}), decInput).lieferant_auftrag, null);
});

test('a prepayment: on an order line, or by supplier and order number', async () => {
  const { prepaymentBody, PREPAY_STATES } = await import('./incoming.js');
  assert.deepEqual(PREPAY_STATES, ['offen', 'teilweise', 'verrechnet', 'storniert']);
  const f = { am: '2026-12-09', betrag: '25,50', konto: 'bank', bankkonto_id: '3', gebuehr: '0,35', text: ' ', auftrag: '' };
  assert.deepEqual(prepaymentBody({ bestellen_id: 7, lieferant_auftrag: 'SO-1' }, f, decInput), { am: '2026-12-09', betrag: '25.50', konto: 'bank', gebuehr: '0.35', text: null, bankkonto_id: 3, bestellen_id: 7 });
  // supplier and order number: the number goes along; cash has no fee and no bank account
  const b = prepaymentBody({ adr_id: 60 }, { ...f, konto: 'kasse', auftrag: ' JLC-998877 ' }, decInput);
  assert.deepEqual(b, { am: '2026-12-09', betrag: '25.50', konto: 'kasse', gebuehr: null, text: null, adr_id: 60, lieferant_auftrag: 'JLC-998877' });
  assert.equal(prepaymentBody({ adr_id: 60 }, { ...f, betrag: '0' }, decInput), null);
  assert.equal(prepaymentBody({ adr_id: 60 }, { ...f, betrag: 'x' }, decInput), null);
  assert.equal(prepaymentBody({ adr_id: 60 }, { ...f, gebuehr: '-1' }, decInput), null);
  assert.equal(prepaymentBody({ eingangsbeleg_id: 5 }, { ...f, konto: 'privat' }, decInput).eingangsbeleg_id, 5);
  assert.equal(prepaymentBody({ adr_id: 60 }, { ...f, auftrag: 'A', anlage: true }, decInput).anlage, true);
  assert.equal('anlage' in prepaymentBody({ adr_id: 60 }, { ...f, auftrag: 'A' }, decInput), false);
});

test('the release offers the planned and the further prepayments, each once', async () => {
  const { prepaymentChoices, prepaymentQuery } = await import('./incoming.js');
  const v = { anzahlungen: [{ id: 1, betrag: '300.00', offen: '1000.00' }], weitere: [{ id: 1, betrag: '1000.00' }, { id: 2, betrag: '5.00', offen: '5.00' }] };
  assert.deepEqual(prepaymentChoices(v).map((p) => [p.id, p.gewaehlt]), [[1, true], [2, false]]);
  assert.deepEqual(prepaymentChoices(null), []);
  assert.equal(prepaymentQuery(null), '');
  assert.equal(prepaymentQuery([]), '&anzahlungen=');
  assert.equal(prepaymentQuery([3, 4]), '&anzahlungen=3,4');
});
