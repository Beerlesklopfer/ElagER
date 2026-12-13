// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// node --test: inline editing of the project header (Projects.svelte).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { pickFields, fieldChanges, reloadForm } from './headedit.js';

const KEYS = ['bezeichnung', 'info', 'beschreibung'];

test('only the editable fields are taken, missing ones as null', () => {
  assert.deepEqual(pickFields({ id: 7, bezeichnung: 'Netzteil', beschreibung: 'a\nb', typ: 0 }, KEYS), { bezeichnung: 'Netzteil', info: null, beschreibung: 'a\nb' });
  assert.deepEqual(pickFields(null, KEYS), { bezeichnung: null, info: null, beschreibung: null });
});

test('only changed keys are sent; an emptied field is sent as null', () => {
  const base = { bezeichnung: 'Netzteil', info: null, beschreibung: 'alt' };
  assert.deepEqual(fieldChanges({ ...base }, base, KEYS), {});
  // an untouched empty field ('' from the input) is no change
  assert.deepEqual(fieldChanges({ ...base, info: '' }, base, KEYS), {});
  assert.deepEqual(fieldChanges({ ...base, beschreibung: 'Zeile 1\nZeile 2' }, base, KEYS), { beschreibung: 'Zeile 1\nZeile 2' });
  assert.deepEqual(fieldChanges({ ...base, beschreibung: '' }, base, KEYS), { beschreibung: null });
});

test('a reload of the same project keeps unsaved input, another project starts fresh', () => {
  const base = { bezeichnung: 'A', info: null, beschreibung: 'alt' };
  const form = { ...base, beschreibung: 'neu, ungespeichert' };
  const fresh = { bezeichnung: 'A2', info: 'x', beschreibung: 'alt' };
  assert.deepEqual(reloadForm(form, base, fresh, KEYS, true), { bezeichnung: 'A2', info: 'x', beschreibung: 'neu, ungespeichert' });
  assert.deepEqual(reloadForm(form, base, fresh, KEYS, false), fresh);
});
