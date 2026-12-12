// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const path = require('path');
const { ATTACH_DIR, ATTACH_GITIGNORE, attachLocation, isPicture, staleFiles } = require('../lib/attach');

// plain paths stand in for vscode.Uri; path.join stands in for vscode.Uri.joinPath
const join = (base, ...parts) => path.posix.join(base, ...parts);
const storage = '/home/u/.config/Code/User/globalStorage/bernau.elager-kamera';

test('with a workspace folder the pictures go into <first folder>/.elager-kamera', () => {
  const where = attachLocation([{ uri: '/home/u/proj' }, { uri: '/home/u/other' }], storage, join);
  assert.deepEqual(where, { dir: '/home/u/proj/.elager-kamera', inWorkspace: true });
  assert.equal(ATTACH_DIR, '.elager-kamera');
});

test('without a workspace folder the pictures stay in the global storage', () => {
  assert.deepEqual(attachLocation(undefined, storage, join), { dir: `${storage}/snapshots`, inWorkspace: false });
  assert.deepEqual(attachLocation([], storage, join), { dir: `${storage}/snapshots`, inWorkspace: false });
});

test('the .gitignore in the folder ignores everything', () => {
  const rules = ATTACH_GITIGNORE.split('\n').filter((l) => l && !l.startsWith('#'));
  assert.deepEqual(rules, ['*']);
});

test('only pictures are rotated, never the .gitignore', () => {
  assert.ok(isPicture('Kamera-1_12-00-00.png'));
  assert.ok(isPicture('Kamera-1_12-00-00-2.jpg'));
  assert.ok(!isPicture('.gitignore'));
  assert.ok(!isPicture('notes.txt'));
});

test('staleFiles keeps the newest `keep` pictures and never the fresh ones', () => {
  const files = [5, 1, 4, 2, 3].map((m) => ({ key: `f${m}`, mtime: m, item: `f${m}` }));
  assert.deepEqual(staleFiles(files, 3, []).sort(), ['f1', 'f2']);
  // a fresh picture with an old mtime (clock skew) stays
  assert.deepEqual(staleFiles(files, 3, ['f1']), ['f2']);
  assert.deepEqual(staleFiles(files, 10, []), []);
  // the input is not reordered
  assert.deepEqual(files.map((f) => f.mtime), [5, 1, 4, 2, 3]);
});
