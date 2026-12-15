// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// node --test: number input of the invoice editor.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { decInput, decShow, lineNet, localToday, emailError, emailList, recipientsOk, contactNameError, emailRowPayload } from './sales.js';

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

test('line net rounds half away from zero, exactly', () => {
  assert.equal(lineNet('1', '0,005'), '0.01');
  assert.equal(lineNet('-1', '0,005'), '-0.01');
  assert.equal(lineNet('3', '1,115'), '3.35');
  assert.equal(lineNet('6,5', '45'), '292.50');
  assert.equal(lineNet('0,1', '0,2'), '0.02');
  assert.equal(lineNet('1.234,5', '2'), '2469.00');
  assert.equal(lineNet('x', '2'), null);
});

test('local today is the local calendar day', () => {
  assert.equal(localToday(new Date(2026, 11, 16, 0, 30)), '2026-12-16');
});

test('e-mail addresses of the send dialog and the address list', () => {
  assert.equal(emailError('kunde@example.com'), null);
  assert.equal(emailError(' kunde@example.com '), null);
  assert.equal(emailError(''), 'adr_email.empty');
  assert.equal(emailError('kein at'), 'adr_email.bad');
  assert.equal(emailError('a@b'), 'adr_email.bad');
  assert.equal(emailError('a@example.com, b@example.com'), 'adr_email.bad');
  assert.deepEqual(emailList('a@example.com; b@example.com, '), ['a@example.com', 'b@example.com']);
  assert.ok(recipientsOk('a@example.com, Frau X <b@example.com>'));
  assert.ok(!recipientsOk(''));
  assert.ok(!recipientsOk('a@example.com, kaputt'));
});

test('contact names: no line breaks, at most 50 characters', () => {
  assert.equal(contactNameError(''), null);
  assert.equal(contactNameError(' Müller-Lüdenscheidt '), null);
  assert.equal(contactNameError('Muster\r\nBcc: x@example.com'), 'adr_email.name_bad');
  assert.equal(contactNameError('a\tb'), 'adr_email.name_bad');
  for (const c of ['\u202e', '\u200b', '\u2028', '\u2029', '\ufeff', '\u00ad', '\u2066']) {
    assert.equal(contactNameError(`Mus${c}ter`), 'adr_email.name_bad', c.codePointAt(0).toString(16));
  }
  assert.equal(contactNameError('Zoë Ñúñez-Øre'), null);
  assert.equal(contactNameError('x'.repeat(50)), null);
  assert.equal(contactNameError('x'.repeat(51)), 'adr_email.name_long');
});

test('e-mail rows are sent trimmed, empty fields as null', () => {
  assert.deepEqual(
    emailRowPayload({ zweck: 'rechnung', email: ' a@example.com ', bemerkung: '', anrede: 'frau', vorname: ' ', nachname: ' Muster ', du: false }, 0),
    { zweck: 'rechnung', email: 'a@example.com', bemerkung: null, sortierung: 1, anrede: 'frau', vorname: null, nachname: 'Muster', du: false },
  );
  assert.deepEqual(emailRowPayload({ zweck: 'allgemein', email: 'b@example.com', anrede: '', du: 1 }, 2).anrede, null);
  assert.equal(emailRowPayload({ zweck: 'allgemein', email: 'b@example.com', du: 1 }, 2).du, true);
});
