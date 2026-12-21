// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Smoke test: opens every view, every settings tab and a detail page of each main
// entity, clicks through every tab (role="tab") it finds there, nested ones too,
// and fails on any console error, uncaught exception or failed /api request.
import { test, expect, ids, settle } from './fixtures.js';
import { VIEWS, settingsTabs } from './views.js';

// tabs of the open window (dialog) if there is one, else of the page
const scope = async (page) => ((await page.locator('dialog[open]').count()) ? page.locator('dialog[open]').last() : page.locator('main'));
const tabsIn = async (page) => (await scope(page)).locator('[role="tab"]:visible');
// labels of the visible tabs in page order (empty ones kept, so an index fits the locator)
const tabLabels = async (page) => (await tabsIn(page)).evaluateAll((els) => els.map((e) => (e.textContent || '').trim()));
const visibleTabs = async (page) => (await tabLabels(page)).filter(Boolean);

/**
 * Clicks every tab of the page once, depth first: after a click the tabs that
 * appeared with it are visited before its siblings. Returns the labels clicked.
 */
async function clickAllTabs(app, clicked = new Set(), only = null, depth = 0) {
  const { page, watchdog } = app;
  for (let guard = 0; guard < 120; guard++) {
    const now = await tabLabels(page);
    const next = now.find((l) => l && !clicked.has(l) && (!only || only.has(l)));
    if (!next) return clicked;
    clicked.add(next);
    // by position, the label compared exactly ("Lager" must not click "Lagerplätze")
    const at = now.indexOf(next);
    const tab = (await tabsIn(page)).nth(at);
    await expect(tab).toHaveText(next);
    await tab.click();
    await settle(page, watchdog);
    await watchdog.flush();
    const problems = watchdog.take();
    expect(problems, `Reiter „${next}“:\n${problems.join('\n')}`).toEqual([]);
    const fresh = new Set((await visibleTabs(page)).filter((l) => !now.includes(l) && !clicked.has(l)));
    if (fresh.size && depth < 4) await clickAllTabs(app, clicked, fresh, depth + 1);
  }
  return clicked;
}

// skip: tab labels not to click (e.g. the other settings tabs, each has its own test)
// view: the branch of App.svelte that must show (data-view), so a view that falls back
// to the overview (unknown route, missing right) fails instead of passing as "Übersicht"
async function visit(app, hash, skip = [], view = null) {
  await app.open(hash);
  const problems = await app.problems();
  expect(problems, `${hash}:\n${problems.join('\n')}`).toEqual([]);
  await expect(app.page.locator('main.view')).not.toBeEmpty();
  if (view) await expect(app.page.locator('main.view > [data-view]'), `#/${hash} zeigt die Ansicht ${view}`).toHaveAttribute('data-view', view);
  const tabs = await clickAllTabs(app, new Set(skip));
  return [...tabs].filter((t) => !skip.includes(t));
}

for (const [view, name] of Object.entries(VIEWS)) {
  if (view === 'settings') continue;
  test(`Ansicht ${name} (#/${view}) mit allen Reitern`, async ({ app }) => {
    const tabs = await visit(app, view, [], view);
    test.info().annotations.push({ type: 'Reiter', description: tabs.join(', ') || '–' });
  });
}

const { tabs: settingTabs, aiParts } = settingsTabs();
for (const tab of settingTabs) {
  const parts = tab === 'ai' ? aiParts : [null];
  for (const part of parts) {
    const hash = `settings?tab=${tab}${part ? `&part=${part}` : ''}`;
    test(`Einstellungen: ${tab}${part ? ` → ${part}` : ''}`, async ({ app }) => {
      // the settings tabs themselves: each has its own test; nested tabs are clicked
      await app.open(hash);
      const top = await app.page.locator('main [role="tab"]').evaluateAll((els) => els.map((e) => (e.textContent || '').trim()));
      const tabs = await visit(app, hash, top, 'settings');
      await expect(app.page.locator(`main [role="tab"][aria-selected="true"]`).first()).toBeVisible();
      test.info().annotations.push({ type: 'Reiter', description: tabs.join(', ') || '–' });
    });
  }
}

// sales: the tabs of the view itself (invoices, offers, order confirmations,
// bookkeeping with all its tabs) are clicked in the test of the view; here only
// what the detail adds (skipTop)
const details = {
  'Bauteil': { hash: () => `parts/${ids.part}`, text: 'RC0805-10K' },
  'Kiste': { hash: () => `storage/${ids.boxA}`, text: 'Widerstände 0805' },
  'Inventur einer Kiste': { hash: () => `inventory?kiste=${ids.boxA}`, text: 'Widerstand 10k' },
  'Projekt': { hash: () => `projects/${ids.project}`, text: /Testprojekt E2E/ },
  'Adresse': { hash: () => `addresses/${ids.supplier}`, text: 'Testlieferant' },
  'Rechnungsentwurf': { hash: () => `sales/${ids.invoice}`, skipTop: true, text: 'Testkunde' },
  'Angebote': { hash: () => 'sales/offers', skipTop: true, text: 'Testangebot' },
  'Auftragsbestätigungen': { hash: () => 'sales/abs', skipTop: true },
  'Eingangsbeleg': { hash: () => `sales/journal?eingangsbeleg=${ids.incoming}`, text: /EB\d{4}-\d{4}/ },
  'Wissensseite': { hash: () => `knowledge/${ids.knowledge}`, text: 'Testwissen' },
};
for (const [name, d] of Object.entries(details)) {
  test(`Detailseite ${name}`, async ({ app }) => {
    let skip = [];
    if (d.skipTop) {
      await app.open(d.hash());
      skip = await visibleTabs(app.page);
    }
    const tabs = await visit(app, d.hash(), skip, d.hash().split(/[/?]/)[0]);
    // the detail really shows the entity of the seed
    if (d.text) await expect(app.page.locator('body')).toContainText(d.text);
    test.info().annotations.push({ type: 'Reiter', description: tabs.join(', ') || '–' });
  });
}
