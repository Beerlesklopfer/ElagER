// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// ZIP upload in the project view: an empty default folder is no folder to replace.
import { test } from 'node:test';
import assert from 'node:assert/strict';

const { zipHasFolder } = await import('../../lib/projectzip.js');

test('only a non-empty stored folder asks about replacing the link', () => {
  assert.equal(zipHasFolder({ projekt: { handbuch: '/srv/projekte/Mini' }, ordner_leer: false }), true);
  assert.equal(zipHasFolder({ projekt: { handbuch: '/srv/projekte/Mini' } }), true, 'older server without the flag');
  assert.equal(zipHasFolder({ projekt: { handbuch: '/srv/projekte/Mini' }, ordner_leer: true }), false, 'empty default folder');
  assert.equal(zipHasFolder({ projekt: { handbuch: '' } }), false);
  assert.equal(zipHasFolder({ projekt: { handbuch: '  ' } }), false);
  assert.equal(zipHasFolder({ projekt: {} }), false);
  assert.equal(zipHasFolder(null), false);
});
