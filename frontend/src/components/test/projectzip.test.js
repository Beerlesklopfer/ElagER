// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// ZIP upload in the project view: an empty default folder is no folder to replace.
import { test } from 'node:test';
import assert from 'node:assert/strict';

const { folderSuggestion, zipHasFolder } = await import('../../lib/projectzip.js');

test('only a non-empty stored folder asks about replacing the link', () => {
  assert.equal(zipHasFolder({ projekt: { handbuch: '/srv/projekte/Mini' }, ordner_leer: false }), true);
  assert.equal(zipHasFolder({ projekt: { handbuch: '/srv/projekte/Mini' } }), true, 'older server without the flag');
  assert.equal(zipHasFolder({ projekt: { handbuch: '/srv/projekte/Mini' }, ordner_leer: true }), false, 'empty default folder');
  assert.equal(zipHasFolder({ projekt: { handbuch: '' } }), false);
  assert.equal(zipHasFolder({ projekt: { handbuch: '  ' } }), false);
  assert.equal(zipHasFolder({ projekt: {} }), false);
  assert.equal(zipHasFolder(null), false);
});

test('"Projektordner anlegen" only for a project without folder and with a suggestion', () => {
  assert.equal(folderSuggestion({ projekt: { handbuch: '' }, ordner_vorschlag: '/srv/projekte/Alt' }), '/srv/projekte/Alt');
  assert.equal(folderSuggestion({ projekt: {}, ordner_vorschlag: '/srv/projekte/Alt' }), '/srv/projekte/Alt');
  assert.equal(folderSuggestion({ projekt: { handbuch: '/srv/projekte/Alt' }, ordner_vorschlag: '/srv/projekte/Alt' }), null, 'has a folder');
  assert.equal(folderSuggestion({ projekt: { handbuch: '' }, ordner_vorschlag: null }), null, 'sub-project or no ProjektRoot');
  assert.equal(folderSuggestion({ projekt: { handbuch: '' } }), null, 'older server');
  assert.equal(folderSuggestion(null), null);
});
