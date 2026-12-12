// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const path = require('path');
const {
  ATTACH_DIR, ATTACH_GITIGNORE, isLocalFolder, attachLocation, storageDir, saveWithFallback, mentionUri, mentionProblem, isPicture, staleFiles,
} = require('../lib/attach');

// { scheme, fsPath } objects stand in for vscode.Uri
const uri = (scheme, fsPath) => ({ scheme, fsPath });
const join = (base, ...parts) => uri(base.scheme, path.posix.join(base.fsPath, ...parts));
const fileUri = (fsPath) => uri('file', fsPath);
// desktop VS Code: globalStorageUri has the scheme vscode-userdata
const storage = uri('vscode-userdata', '/home/u/.config/Code/User/globalStorage/bernau.elager-kamera');
const folder = (scheme, p) => ({ uri: uri(scheme, p) });

test('with a file workspace folder the pictures go into <folder>/.elager-kamera', () => {
  const where = attachLocation([folder('file', '/home/u/proj'), folder('file', '/home/u/other')], storage, join, undefined);
  assert.deepEqual(where, { dir: uri('file', '/home/u/proj/.elager-kamera'), inWorkspace: true });
  assert.equal(ATTACH_DIR, '.elager-kamera');
});

test('without a workspace folder the pictures go into the global storage', () => {
  const dir = uri('vscode-userdata', `${storage.fsPath}/snapshots`);
  assert.deepEqual(attachLocation(undefined, storage, join, undefined), { dir, inWorkspace: false });
  assert.deepEqual(attachLocation([], storage, join, undefined), { dir, inWorkspace: false });
  assert.deepEqual(storageDir(storage, join), dir);
});

test('multi-root: the first folder Claude Code counts as workspace is taken', () => {
  const folders = [folder('vscode-vfs', '/github/a'), folder('vscode-remote', '/srv/r'), folder('file', '/home/u/proj')];
  assert.deepEqual(attachLocation(folders, storage, join, undefined).dir, uri('file', '/home/u/proj/.elager-kamera'));
  assert.deepEqual(attachLocation(folders, storage, join, 'ssh-remote').dir, uri('vscode-remote', '/srv/r/.elager-kamera'));
  assert.equal(attachLocation([folder('vscode-vfs', '/github/a')], storage, join, 'ssh-remote').inWorkspace, false);
});

test('isLocalFolder follows Claude Code: file, or vscode-remote only in a remote window', () => {
  assert.ok(isLocalFolder(uri('file', '/x'), undefined));
  assert.ok(!isLocalFolder(uri('vscode-remote', '/x'), undefined));
  assert.ok(isLocalFolder(uri('vscode-remote', '/x'), 'wsl'));
  assert.ok(!isLocalFolder(uri('untitled', '/x'), 'wsl'));
});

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
  assert.equal(mentionProblem(uri('file', '/home/u/proj/.elager-kamera/Kamera-1_12-00-00.png')), null);
  assert.equal(mentionProblem(uri('vscode-remote', '/srv/r/.elager-kamera/K.png')), null);
  assert.equal(mentionProblem(uri('file', '/home/u/My Project/K.png')), null);
  assert.match(mentionProblem(uri('vscode-vfs', '/github/a/K.png')), /Schema/);
  assert.match(mentionProblem(uri('file', '/home/u/C#/K.png')), /#/);
  assert.match(mentionProblem(uri('file', '/home/u/"x"/K.png')), /Anführungszeichen/);
  assert.match(mentionProblem(uri('file', '/home/u/a @b/K.png')), /@/);
  assert.match(mentionProblem(uri('file', '/home/u/ lead/K.png')), /Leerzeichen/);
  assert.match(mentionProblem(uri('file', '/home/u/trail /K.png')), /Leerzeichen/);
  assert.match(mentionProblem(uri('file', '/home/u/~/K.png')), /~/);
});

test('saveWithFallback: workspace folder not writable -> global storage', async () => {
  const calls = [];
  const save = async (dir, inWs) => {
    calls.push([dir, inWs]);
    if (dir === 'ws') throw new Error('EACCES');
    return [`${dir}/a.png`];
  };
  const r = await saveWithFallback({ dir: 'ws', inWorkspace: true }, 'store', save);
  assert.deepEqual(r.files, ['store/a.png']);
  assert.equal(r.inWorkspace, false);
  assert.equal(r.fallbackError.message, 'EACCES');
  assert.deepEqual(calls, [['ws', true], ['store', false]]);
});

test('saveWithFallback: success needs no fallback, a global-storage error is thrown', async () => {
  const ok = await saveWithFallback({ dir: 'ws', inWorkspace: true }, 'store', async (d) => [d]);
  assert.deepEqual(ok, { files: ['ws'], inWorkspace: true });
  await assert.rejects(
    saveWithFallback({ dir: 'store', inWorkspace: false }, 'store', async () => { throw new Error('voll'); }),
    /voll/,
  );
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
