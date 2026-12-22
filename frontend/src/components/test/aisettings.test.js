// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// AiSettings mounted in jsdom: adding a server and changing its type must work and
// must not end in effect_update_depth_exceeded; the same file delivered again keeps
// unsaved edits, a changed file is loaded.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mount, unmount, flushSync } from 'svelte';
import AiSettings from '../AiSettings.svelte';
import { aiProps } from './aisettings.props.svelte.js';
import en from '../../locales/en.js';

const fileOf = (fingerprint, extra = []) => ({
  fingerprint, writable: true, path: '/etc/elager/ElageR.ini', locked: null,
  entries: [
    { section: 'KI Eliezer', key: 'Url', value: 'http://eliezer:1234/v1' },
    { section: 'KI Eliezer', key: 'Modell1', value: 'qwen' },
    { section: 'KI Eliezer', key: 'Modell1.Rollen', value: 'chat' },
    { section: 'KI', key: 'Standard', value: 'Eliezer' },
    { section: 'KI', key: 'BelegeSeiten', value: '2' },
    ...extra,
  ],
});

// every error of Svelte counts: thrown by a flush or only logged
function setup(file) {
  const errors = [];
  const logged = console.error;
  // Node's own warnings (deprecations) are not errors of the component
  console.error = (...a) => { const m = a.map(String).join(' '); if (!/^\(node:\d+\)/.test(m)) errors.push(m); };
  document.body.innerHTML = '';
  const props = aiProps(file);
  let app;
  const run = (f) => { try { f(); flushSync(); } catch (e) { errors.push(String(e?.message ?? e)); } };
  run(() => { app = mount(AiSettings, { target: document.body, props }); });
  return {
    props, errors, run,
    servers: () => [...document.querySelectorAll('select[id$="-typ"]')],
    addButton: () => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === en['aiset.add']),
    done() { console.error = logged; try { unmount(app); } catch { /* already broken */ } },
  };
}

function setTyp(sel, value) {
  sel.value = value;
  sel.dispatchEvent(new window.Event('change', { bubbles: true }));
}

test('adding a server shows a new server block without an effect loop', async () => {
  const ui = setup(fileOf('fp1'));
  try {
    assert.equal(ui.servers().length, 1);
    ui.run(() => ui.addButton().click());
    assert.equal(ui.servers().length, 2);
    ui.run(() => ui.addButton().click());
    assert.equal(ui.servers().length, 3);
    await new Promise((r) => setTimeout(r, 20));
    assert.ok(ui.props.dirty > 0, 'new servers are unsaved changes');
    assert.deepEqual(ui.errors.filter((e) => /effect_update_depth_exceeded|depth/i.test(e)), []);
    assert.deepEqual(ui.errors, []);
  } finally { ui.done(); }
});

test('choosing Anthropic in "Art" stays chosen', async () => {
  const ui = setup(fileOf('fp1'));
  try {
    ui.run(() => setTyp(ui.servers()[0], 'anthropic'));
    await new Promise((r) => setTimeout(r, 20));
    flushSync();
    assert.equal(ui.servers()[0].value, 'anthropic');
    assert.ok(ui.props.dirty > 0);
    assert.deepEqual(ui.errors, []);
  } finally { ui.done(); }
});

test('the same file delivered again keeps unsaved edits, a changed file is loaded', async () => {
  const ui = setup(fileOf('fp1'));
  try {
    ui.run(() => ui.addButton().click());
    ui.run(() => setTyp(ui.servers()[0], 'anthropic'));
    assert.equal(ui.servers().length, 2);
    // a new object with the same content (fingerprint) – e.g. the settings loaded again
    ui.run(() => { ui.props.file = fileOf('fp1'); });
    await new Promise((r) => setTimeout(r, 20));
    flushSync();
    assert.equal(ui.servers().length, 2, 'the unsaved new server stays');
    assert.equal(ui.servers()[0].value, 'anthropic', 'the changed type stays');
    // the file changed on disk (after a save): the form shows it
    ui.run(() => { ui.props.file = fileOf('fp2', [{ section: 'KI Claude', key: 'Typ', value: 'Anthropic' }, { section: 'KI Claude', key: 'Modell1', value: 'claude-opus-5-5' }]); });
    assert.equal(ui.servers().length, 2);
    assert.deepEqual(ui.servers().map((s) => s.value), ['openai', 'anthropic']);
    assert.equal(ui.props.dirty, 0);
    assert.deepEqual(ui.errors, []);
  } finally { ui.done(); }
});

test('Claude costs: the Admin API key stays write-only, the monthly limit is checked', async () => {
  const ui = setup(fileOf('fp1', [{ section: 'KI', key: 'AdminKey', value: '', set: true }, { section: 'KI', key: 'Monatslimit', value: '20' }]));
  try {
    const key = document.querySelector('input[id$="-admin-key"]');
    const limit = document.querySelector('input[id$="-cost-limit"]');
    assert.equal(key.type, 'password');
    assert.equal(key.value, '', 'a stored key is never filled in');
    assert.equal(key.placeholder, en['aiset.key_set']);
    assert.equal(limit.value, '20');
    assert.equal(ui.props.dirty, 0);
    ui.run(() => { limit.value = '12,50'; limit.dispatchEvent(new window.Event('input', { bubbles: true })); });
    assert.ok(ui.props.dirty > 0, 'a new limit is an unsaved change');
    assert.equal(document.body.textContent.includes(en['aiset.cost_limit_err']), false);
    ui.run(() => { limit.value = 'viel'; limit.dispatchEvent(new window.Event('input', { bubbles: true })); });
    assert.ok(document.body.textContent.includes(en['aiset.cost_limit_err']));
    assert.deepEqual(ui.errors, []);
  } finally { ui.done(); }
});
