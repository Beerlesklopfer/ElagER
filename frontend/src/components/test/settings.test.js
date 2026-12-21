// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// The settings view mounted in jsdom, every tab once (API answered by a stub): no effect
// of the view or of a tab's component may run into effect_update_depth_exceeded.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mount, unmount, flushSync } from 'svelte';
import en from '../../locales/en.js';

const ini = (fingerprint, entries) => ({ fingerprint, writable: true, path: '/etc/elager/x.ini', locked: null, schema: [], entries });
globalThis.fetch = async (url) => {
  const u = String(url);
  const body = u === '/api/settings'
    ? {
      elager: ini('fp1', [{ section: 'KI Eliezer', key: 'Url', value: 'http://eliezer:1234/v1' }, { section: 'KI', key: 'Standard', value: 'Eliezer' }]),
      elela: ini('fp2', []),
      path_maps: [],
    }
    : [];
  return new Response(JSON.stringify(body), { status: 200, headers: { 'content-type': 'application/json' } });
};
const { default: Settings } = await import('../../views/Settings.svelte');
const tick = () => new Promise((r) => setTimeout(r, 20));

for (const hash of ['#/settings?tab=ai&part=chat', '#/settings?tab=ai&part=mcp', '#/settings?tab=elager', '#/settings?tab=elela', '#/settings?tab=general', '#/settings?tab=company', '#/settings?tab=accounts', '#/settings?tab=mail', '#/settings?tab=labels', '#/settings?tab=boxes', '#/settings?tab=users']) {
  test(`settings ${hash} without an effect loop`, async () => {
    const errors = [];
    const logged = console.error;
    console.error = (...a) => errors.push(a.map(String).join(' '));
    const run = (f) => { try { f(); flushSync(); } catch (e) { errors.push(String(e?.message ?? e)); } };
    location.hash = hash;
    document.body.innerHTML = '';
    let app;
    try {
      run(() => { app = mount(Settings, { target: document.body, props: {} }); });
      for (let i = 0; i < 5; i++) { await tick(); run(() => {}); }
      if (hash.endsWith('part=chat')) {
        const add = () => [...document.querySelectorAll('button')].find((b) => b.textContent.trim() === en['aiset.add']);
        assert.ok(add(), 'the AI chat settings are shown');
        const before = document.querySelectorAll('select[id$="-typ"]').length;
        run(() => add().click());
        assert.equal(document.querySelectorAll('select[id$="-typ"]').length, before + 1);
      }
      assert.deepEqual(errors.filter((e) => /effect_update_depth_exceeded/.test(e)), []);
    } finally {
      console.error = logged;
      try { unmount(app); } catch { /* already broken */ }
    }
  });
}
