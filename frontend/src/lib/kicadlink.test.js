// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import test from 'node:test';
import assert from 'node:assert/strict';
import { SKIP_KEY, dialogSkipped, setDialogSkipped, skipDialog, linkNamesProject, setupCommands, openCommand, onWindows } from './kicadlink.js';

function memory() {
  const m = new Map();
  return { getItem: (k) => (m.has(k) ? m.get(k) : null), setItem: (k, v) => m.set(k, String(v)), removeItem: (k) => m.delete(k), m };
}

test('"Nicht wieder anzeigen" is kept per browser and can be undone', () => {
  const s = memory();
  assert.equal(dialogSkipped(s), false);
  setDialogSkipped(true, s);
  assert.equal(s.m.get(SKIP_KEY), '1');
  assert.equal(dialogSkipped(s), true);
  setDialogSkipped(false, s);
  assert.equal(s.m.has(SKIP_KEY), false);
  assert.equal(dialogSkipped(s), false);
  // a storage that throws (private mode) means: show the dialog
  const broken = { getItem() { throw new Error('x'); }, setItem() { throw new Error('x'); }, removeItem() { throw new Error('x'); } };
  assert.equal(dialogSkipped(broken), false);
  setDialogSkipped(true, broken);
});

test('the dialog is only skipped when the link went to elager-cli', () => {
  const link = 'elager://kicad?url=x&project=4';
  assert.equal(skipDialog(true, true, link), true);
  assert.equal(skipDialog(false, true, link), false);
  assert.equal(skipDialog(true, false, link), false, 'over http nothing was handed over');
  assert.equal(skipDialog(true, true, ''), false);
});

test('links, setup and the command by hand', () => {
  assert.equal(linkNamesProject('elager://kicad?url=https%3A%2F%2Fe%2Fdav%2Fa.kicad_pro&project=12'), true);
  assert.equal(linkNamesProject('elager://kicad?url=x&project=12&readonly=1'), true);
  assert.equal(linkNamesProject('elager://kicad?url=x&project=24&variant=RPI'), true);
  assert.equal(linkNamesProject('elager://kicad?url=x'), false);
  assert.equal(linkNamesProject('elager://kicad?url=x&project=abc'), false);
  assert.equal(linkNamesProject(''), false);
  assert.deepEqual(setupCommands('https://elager.lan'), ['elager-cli login --server https://elager.lan', 'elager-cli register-url', 'elager-cli autostart on']);
  assert.equal(openCommand("elager://kicad?url=a'b"), "elager-cli open-url 'elager://kicad?url=a'\\''b'");
  assert.equal(openCommand('elager://kicad?url=x&project=4', true), 'elager-cli open-url "elager://kicad?url=x&project=4"');
  assert.equal(openCommand('a"b', true), 'elager-cli open-url "a%22b"');
  assert.equal(onWindows({ platform: 'Win32' }), true);
  assert.equal(onWindows({ userAgentData: { platform: 'Windows' } }), true);
  assert.equal(onWindows({ platform: 'Linux x86_64' }), false);
  assert.equal(onWindows({ platform: 'MacIntel' }), false);
  assert.equal(onWindows(undefined), false);
});
