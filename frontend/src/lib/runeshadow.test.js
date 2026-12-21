// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Every component compiles without a binding that shadows a rune. A top-level
// `const derived = …` made Svelte read each `$derived(…)` of the orders view as a
// store subscription of it: "Cannot access 'derived' before initialization" on load.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';
import { compile, compileModule } from 'svelte/compiler';

const src = fileURLToPath(new URL('..', import.meta.url));
const files = readdirSync(src, { recursive: true })
  .map(String)
  .filter((f) => f.endsWith('.svelte') || f.endsWith('.svelte.js'))
  .map((f) => join(src, f));
const RUNES = ['state', 'derived', 'effect', 'props', 'bindable', 'inspect', 'host'];

test('every component and rune module is found', () => {
  assert.ok(files.some((f) => f.endsWith(join('views', 'Orders.svelte'))));
  assert.ok(files.length > 50);
});

for (const file of files) {
  test(`no rune shadowed: ${relative(src, file)}`, () => {
    const code = readFileSync(file, 'utf8');
    const r = file.endsWith('.svelte')
      ? compile(code, { filename: file, generate: 'client' })
      : compileModule(code, { filename: file, generate: 'client' });
    const conflicts = r.warnings.filter((w) => w.code === 'store_rune_conflict');
    assert.deepEqual(conflicts.map((w) => w.message), []);
    // the compiled rune must not be a store read ($derived() of a local `derived`)
    for (const rune of RUNES) {
      assert.ok(!new RegExp(`\\$${rune}\\(\\)`).test(r.js.code), `$${rune} compiled as a store subscription`);
    }
  });
}
