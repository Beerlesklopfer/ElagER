// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// The smoke test covers every view: a view App.svelte routes to but e2e/views.js
// does not list fails here (add it to VIEWS so the smoke test opens it).
import { test, expect } from '@playwright/test';
import { VIEWS, REDIRECTS, appViews, settingsTabs } from './views.js';

test('jede Ansicht des Routers steht in der Liste des Rauchtests', () => {
  const missing = appViews().filter((v) => !(v in VIEWS) && !REDIRECTS.includes(v));
  expect(missing, 'Ansichten ohne Rauchtest (in e2e/views.js eintragen)').toEqual([]);
  const stale = Object.keys(VIEWS).filter((v) => !appViews().includes(v));
  expect(stale, 'Ansichten der Liste, die App.svelte nicht mehr kennt').toEqual([]);
});

test('die Reiter der Einstellungen werden aus dem Quelltext gelesen', () => {
  const { tabs, aiParts } = settingsTabs();
  expect(tabs).toContain('ai');
  expect(tabs.length).toBeGreaterThan(5);
  expect(aiParts).toContain('chat');
});
