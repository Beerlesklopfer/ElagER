// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { formatAddress, splitAddresses, lastEntry, takeAddress, sortMessages, shortcut, dispositionName, sizeText, personText, listDate, specialFolder } from './mail.js';

test('addresses are quoted and split outside quotes', () => {
  assert.equal(formatAddress('Anna', 'a@b.de'), 'Anna <a@b.de>');
  assert.equal(formatAddress('Muster, GmbH', 'a@b.de'), '"Muster, GmbH" <a@b.de>');
  assert.equal(formatAddress('', 'a@b.de'), 'a@b.de');
  assert.deepEqual(splitAddresses('"Muster, GmbH" <a@b.de>, c@d.de; e@f.de,'), ['"Muster, GmbH" <a@b.de>', 'c@d.de', 'e@f.de']);
  assert.equal(personText({ name: 'Anna', email: 'a@b.de' }), 'Anna <a@b.de>');
});

test('the typed entry is replaced by the picked address', () => {
  assert.deepEqual(lastEntry('a@b.de, mus'), { head: ['a@b.de'], token: 'mus' });
  assert.deepEqual(lastEntry('a@b.de, '), { head: ['a@b.de'], token: '' });
  assert.equal(takeAddress('a@b.de, mus', 'Muster <m@x.de>'), 'a@b.de, Muster <m@x.de>, ');
  assert.equal(takeAddress('', 'm@x.de'), 'm@x.de, ');
});

test('sorting by date, sender and subject', () => {
  const l = [
    { uid: 1, datum: '2026-01-02T10:00:00Z', von: { name: 'Zoe', email: 'z@x' }, betreff: 'AW: beta' },
    { uid: 2, datum: '2026-03-01T10:00:00Z', von: { name: null, email: 'adam@x' }, betreff: 'alpha' },
    { uid: 3, datum: null, von: null, betreff: 'gamma' },
  ];
  assert.deepEqual(sortMessages(l, 'datum', -1).map((m) => m.uid), [2, 1, 3]);
  assert.deepEqual(sortMessages(l, 'von', 1).map((m) => m.uid), [3, 2, 1]);
  assert.deepEqual(sortMessages(l, 'betreff', 1).map((m) => m.uid), [2, 1, 3]);
});

test('shortcuts as in Evolution', () => {
  assert.equal(shortcut({ key: 'Delete' }), 'delete');
  assert.equal(shortcut({ key: 'Delete', shiftKey: true }), 'purge');
  assert.equal(shortcut({ key: 'r', ctrlKey: true }), 'reply');
  assert.equal(shortcut({ key: 'R', ctrlKey: true, shiftKey: true }), 'replyAll');
  assert.equal(shortcut({ key: 'f', ctrlKey: true }), 'forward');
  assert.equal(shortcut({ key: 'F', ctrlKey: true, shiftKey: true }), 'search');
  assert.equal(shortcut({ key: 'n', ctrlKey: true }), 'new');
  assert.equal(shortcut({ key: 'r' }), null);
  assert.equal(shortcut({ key: 'n', ctrlKey: true, altKey: true }), null);
});

test('download names and sizes', () => {
  assert.equal(dispositionName("attachment; filename=\"Gr_e.pdf\"; filename*=UTF-8''Gr%C3%B6%C3%9Fe.pdf"), 'Größe.pdf');
  assert.equal(dispositionName('attachment; filename="a.pdf"'), 'a.pdf');
  assert.equal(dispositionName(null, 'x'), 'x');
  assert.equal(sizeText(500), '500 B');
  assert.equal(sizeText(2048), '2 kB');
  assert.equal(sizeText(3 * 1024 * 1024), '3 MB');
});

test('list dates and special folders', () => {
  const now = new Date(2026, 11, 18, 15, 0);
  assert.match(listDate(new Date(2026, 11, 18, 9, 5).toISOString(), 'de-DE', now), /09:05/);
  assert.match(listDate(new Date(2026, 0, 3).toISOString(), 'de-DE', now), /03\.01/);
  assert.equal(listDate('kaputt', 'de-DE', now), '');
  assert.equal(specialFolder([{ name: 'INBOX', special: 'inbox' }, { name: 'Papierkorb', special: 'trash' }], 'trash').name, 'Papierkorb');
  assert.equal(specialFolder([], 'trash'), null);
});

test('the signature comes after „-- “, above a quote, once, and follows the account', async () => {
  const { withSignature, swapSignature } = await import('./mail.js');
  assert.equal(withSignature('', 'Firma\nTel. 1'), '\n\n-- \nFirma\nTel. 1');
  assert.equal(withSignature('\n\nAm 1.1. schrieb A:\n> x', 'Firma'), '\n\n-- \nFirma\n\nAm 1.1. schrieb A:\n> x');
  const once = withSignature('', 'Firma');
  assert.equal(withSignature(once, 'Firma'), once);
  assert.equal(withSignature('Hallo', null), 'Hallo');
  assert.equal(swapSignature('Hallo\n\n-- \nAlt', 'Alt', 'Neu'), 'Hallo\n\n-- \nNeu');
  assert.equal(swapSignature('Hallo\n\n-- \nAlt', 'Alt', null), 'Hallo');
});
