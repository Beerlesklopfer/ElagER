// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// What the smoke test opens, read from the GUI's own source where it can be:
// the views App.svelte routes to and the tabs of the settings. A new view or
// settings tab is then opened without touching the tests; e2e/routes.spec.js
// fails when App.svelte routes to a view this list does not know.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const src = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../src');
const read = (f) => fs.readFileSync(path.join(src, f), 'utf8');

/** Views of the menu and the router (#/<view>), with a German name for the report. */
export const VIEWS = {
  overview: 'Übersicht',
  parts: 'Bauteile',
  storage: 'Lager',
  inventory: 'Inventur',
  orders: 'Bestellungen',
  projects: 'Projekte',
  sales: 'Verkauf',
  mail: 'Mail',
  addresses: 'Adressen',
  categories: 'Kategorien',
  packages: 'Gehäuse',
  knowledge: 'Wissen',
  settings: 'Einstellungen',
};

/** Old addresses App.svelte only forwards (not views of their own). */
export const REDIRECTS = ['ai'];

/** Every view name App.svelte routes to or links in its menu. */
export function appViews() {
  const app = read('App.svelte');
  const found = new Set();
  for (const m of app.matchAll(/route\.view\s*===\s*'([a-z]+)'/g)) found.add(m[1]);
  for (const m of app.matchAll(/\{\s*view:\s*'([a-z]+)'/g)) found.add(m[1]);
  return [...found].sort();
}

/** Settings tabs (allTabs) and the parts of the tab "KI" (aiParts) from Settings.svelte. */
export function settingsTabs() {
  const s = read('views/Settings.svelte');
  const list = (name) => {
    const m = new RegExp(`const ${name}\\s*=\\s*\\[([^\\]]*)\\]`).exec(s);
    if (!m) throw new Error(`${name} nicht in Settings.svelte gefunden`);
    return [...m[1].matchAll(/'([a-z]+)'/g)].map((x) => x[1]);
  };
  return { tabs: list('allTabs'), aiParts: list('aiParts') };
}
