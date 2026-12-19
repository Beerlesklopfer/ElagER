// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { mentionUri, mentionProblem, isPicture, staleFiles } = require('../lib/attach');

// { scheme, fsPath } objects stand in for vscode.Uri
const uri = (scheme, fsPath) => ({ scheme, fsPath });
const fileUri = (fsPath) => uri('file', fsPath);
// desktop VS Code: globalStorageUri has the scheme vscode-userdata
const storage = uri('vscode-userdata', '/home/u/.config/Code/User/globalStorage/bernau.elager-kamera');

test('vscode-userdata pictures are handed to Claude Code as file: URIs', () => {
  const p = `${storage.fsPath}/snapshots/C922-Pro-Stream-Webcam_23-18-13.jpg`;
  const m = mentionUri(uri('vscode-userdata', p), fileUri);
  assert.deepEqual(m, uri('file', p));
  assert.equal(mentionProblem(m), null);
  // the old behaviour: Claude Code refuses the vscode-userdata URI
  assert.match(mentionProblem(uri('vscode-userdata', p)), /Schema „vscode-userdata:“/);
  // other schemes are left alone
  assert.deepEqual(mentionUri(uri('file', '/a.png'), fileUri), uri('file', '/a.png'));
  assert.deepEqual(mentionUri(uri('vscode-remote', '/a.png'), fileUri), uri('vscode-remote', '/a.png'));
});

test('mentionProblem refuses what Claude Code refuses', () => {
  assert.equal(mentionProblem(uri('file', '/home/u/.config/Code/User/globalStorage/bernau.elager-kamera/snapshots/Kamera-1_12-00-00.png')), null);
  assert.equal(mentionProblem(uri('vscode-remote', '/srv/r/snapshots/K.png')), null);
  assert.equal(mentionProblem(uri('file', '/home/u/My Project/K.png')), null);
  assert.match(mentionProblem(uri('vscode-vfs', '/github/a/K.png')), /Schema/);
  assert.match(mentionProblem(uri('file', '/home/u/C#/K.png')), /#/);
  assert.match(mentionProblem(uri('file', '/home/u/"x"/K.png')), /Anführungszeichen/);
  assert.match(mentionProblem(uri('file', '/home/u/a @b/K.png')), /@/);
  assert.match(mentionProblem(uri('file', '/home/u/ lead/K.png')), /Leerzeichen/);
  assert.match(mentionProblem(uri('file', '/home/u/trail /K.png')), /Leerzeichen/);
  assert.match(mentionProblem(uri('file', '/home/u/~/K.png')), /~/);
});

test('only pictures are rotated', () => {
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
