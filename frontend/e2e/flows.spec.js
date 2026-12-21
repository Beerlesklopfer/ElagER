// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Core flows with clicks and input against the test database: each one checks
// what it shows and reads the state again (reload or another view) afterwards.
// The watchdog of fixtures.js fails any of them on a console error, an uncaught
// exception or a failed /api request.
import fs from 'node:fs';
import path from 'node:path';
import { test, expect, ids } from './fixtures.js';

// The flows build on each other in this order on one database (the goods receipt
// finds the order of the flow before, the release of the incoming document the goods
// receipt …): serial, so a failed flow skips the rest instead of failing them as
// follow-up errors. Where it is cheap a flow reads the state first (the transfer).
test.describe.configure({ mode: 'serial' });

const toast = (page, text) => page.locator('.toasts .toast').filter({ hasText: text });
const dialog = (page, name) => page.getByRole('dialog', { name });
// the open part (popup over the list or the page of its own)
const partWindow = (page) => page.getByRole('dialog', { name: 'Bauteile' });
const total = (page) => partWindow(page).locator('text=Gesamtbestand').locator('xpath=following-sibling::strong[1]');

async function stockRow(page, box) {
  await partWindow(page).getByRole('tab', { name: /^Lager\d*$/ }).click();
  return partWindow(page).getByRole('row').filter({ has: page.getByRole('link', { name: box, exact: true }) });
}

// pieces of the part in one box (all its places there), as the table shows them
async function stockIn(page, box) {
  const cells = await (await stockRow(page, box)).locator('td:nth-child(4)').allTextContents();
  return cells.reduce((sum, c) => sum + Number((/^[\d.]+/.exec(c.trim())?.[0] ?? '0').replace(/\./g, '')), 0);
}

test('Bauteil mit Variante anlegen und in ein Fach einbuchen', async ({ app, page }) => {
  await app.open('parts');
  await page.getByRole('button', { name: 'Neues Bauteil' }).click();
  const nd = dialog(page, 'Neues Bauteil');
  await nd.getByRole('textbox', { name: 'Name' }).fill('Widerstand 4k7 E2E');
  await nd.getByRole('combobox', { name: /^Kategorie/ }).selectOption({ label: 'Widerstand' });
  await nd.getByRole('button', { name: 'Speichern' }).click();
  await expect(partWindow(page).getByRole('textbox', { name: 'Name' })).toHaveValue('Widerstand 4k7 E2E');

  await partWindow(page).getByRole('button', { name: 'Neue Variante' }).click();
  const vd = dialog(page, 'Neue Variante');
  await vd.getByRole('textbox', { name: 'Variante' }).fill('0603');
  await vd.getByRole('textbox', { name: 'Artikelnr.' }).fill('RC0603-4K7');
  await vd.getByRole('button', { name: 'Speichern' }).click();
  await expect(vd).toBeHidden();
  await expect(partWindow(page).getByRole('tab', { name: /^Varianten/ })).toContainText('1');

  await partWindow(page).getByRole('tab', { name: /^Lager\d*$/ }).click();
  await partWindow(page).getByRole('button', { name: 'Lagerplatz anlegen' }).click();
  const pd = dialog(page, 'Lagerplatz anlegen');
  await pd.getByRole('combobox', { name: 'Kiste' }).selectOption({ label: 'Testkiste B' });
  await pd.getByRole('textbox', { name: 'Fach', exact: true }).fill('3');
  await pd.getByRole('button', { name: 'Speichern' }).click();
  await expect(pd).toBeHidden();

  const row = await stockRow(page, 'Testkiste B');
  await row.getByRole('button', { name: '+' }).click();
  const bd = dialog(page, 'Einbuchen');
  await bd.getByRole('textbox', { name: 'Menge' }).fill('25');
  await bd.getByRole('textbox', { name: 'Grund' }).fill('Browsertest');
  await bd.getByRole('button', { name: 'Einbuchen' }).click();
  await expect(bd).toBeHidden();
  await expect(total(page)).toHaveText('25');

  // read again: the address of the part survives a reload
  await page.reload();
  await app.settle();
  await expect(total(page)).toHaveText('25');
  const again = await stockRow(page, 'Testkiste B');
  await expect(again).toContainText('25');
  await expect(again.getByRole('cell').nth(1)).toHaveText(/^0?3$/);
});

test('Bestand umlagern in eine andere Kiste', async ({ app, page }) => {
  await app.open(`parts/${ids.part}`);
  // the stock as it is: a second run on the same database (E2E_KEEP, --repeat-each)
  // finds less in A and more in B
  const a0 = await stockIn(page, 'Testkiste A');
  const b0 = await stockIn(page, 'Testkiste B');
  expect(a0, 'Testkiste A hat genug zum Umlagern').toBeGreaterThanOrEqual(30);
  await (await stockRow(page, 'Testkiste A')).first().getByRole('button', { name: 'Umlagern' }).click();
  const ud = dialog(page, 'Umlagern');
  await ud.getByRole('combobox', { name: 'Zielkiste' }).selectOption({ label: 'Testkiste B' });
  // Fach first, Menge last, both checked before booking: the quantity once took the
  // focus back 50 ms after opening and got the "4" meant for Fach (to_lagernr null)
  const fach = ud.getByRole('textbox', { name: 'Fach' });
  const menge = ud.getByRole('textbox', { name: 'Menge' });
  await fach.fill('4');
  await menge.fill('30');
  await expect(fach).toHaveValue('4');
  await expect(menge).toHaveValue('30');
  await ud.getByRole('button', { name: 'Umlagern' }).click();
  await expect(ud).toBeHidden();

  await page.reload();
  await app.settle();
  expect(await stockIn(page, 'Testkiste A')).toBe(a0 - 30);
  expect(await stockIn(page, 'Testkiste B')).toBe(b0 + 30);
  const into = (await stockRow(page, 'Testkiste B')).filter({ has: page.getByRole('cell', { name: /^0?4$/ }) });
  await expect(into).toHaveCount(1);
  // the box shows the part in its new compartment
  await app.open(`storage/${ids.boxB}`);
  await expect(page.locator('main')).toContainText('Widerstand 10k');
});

test('Lagerdialog: ein Feld, in das schon getippt wird, behält den Fokus', async ({ app, page }) => {
  // the page's clock stands still after opening: a timer of the dialog (the old
  // select() 50 ms after opening) fires only at runFor below, after the typing
  await page.clock.install();
  await app.open(`parts/${ids.part}`);
  const from = (await stockRow(page, 'Testkiste A')).first();
  await page.clock.pauseAt(new Date(Date.now() + 1000));
  await from.getByRole('button', { name: 'Umlagern' }).click();
  const ud = dialog(page, 'Umlagern');
  const menge = ud.getByRole('textbox', { name: 'Menge' });
  // opened: the quantity has the focus with its text selected
  await expect(menge).toBeFocused();
  const preset = await menge.inputValue();
  const fach = ud.getByRole('textbox', { name: 'Fach' });
  await fach.focus();
  await page.keyboard.type('7');
  await page.clock.runFor(500);
  await page.keyboard.type('8');
  await expect(fach).toBeFocused();
  await expect(fach).toHaveValue('78');
  await expect(menge).toHaveValue(preset);
  await page.clock.resume();
  await ud.getByRole('button', { name: 'Abbrechen' }).click();
  await expect(ud).toBeHidden();
});

test('Bestellungen öffnen und eine Bestellung aufklappen', async ({ app, page }) => {
  await app.open('orders');
  await expect(page.getByRole('heading', { name: 'Bestellungen', level: 1 })).toBeVisible();
  const group = page.getByRole('row').filter({ hasText: 'Testlieferant' }).first();
  await expect(group).toBeVisible();
  await group.getByRole('button', { name: /Testlieferant/ }).click();
  await app.settle();
  await expect(page.locator('main')).toContainText('Widerstand 10k');
  await expect(page.locator('main')).toContainText('Kondensator 100n');
  await page.getByRole('tab', { name: 'Archiv' }).click();
  await app.settle();
  await page.getByRole('tab', { name: 'Aktuell' }).click();
  await app.settle();
  await expect(page.locator('main')).toContainText('Testlieferant');
});

test('Bauteil bestellen und die Bestellung erscheint unter Bestellungen', async ({ app, page }) => {
  await app.open(`parts/${ids.part3}`);
  await partWindow(page).getByRole('tab', { name: /^Varianten/ }).click();
  // the only variant of the part (SOD-80)
  await partWindow(page).getByRole('button', { name: 'Bestellen', exact: true }).first().click();
  await expect(toast(page, 'In Bestellvorschlag übernommen')).toBeVisible();
  await app.open('orders');
  const group = page.getByRole('row').filter({ hasText: 'Testlieferant' }).first();
  await group.getByRole('button', { name: /Testlieferant/ }).click();
  await app.settle();
  await expect(page.locator('main')).toContainText('Diode 1N4148');
});

test('Wareneingang über den Assistenten einlagern', async ({ app, page }) => {
  await app.open(`parts/${ids.part2}`);
  await expect(total(page)).toHaveText('50');
  await app.open('orders');
  await page.getByRole('button', { name: 'Lieferung einlagern' }).click();
  const gd = dialog(page, 'Wareneingang einlagern');
  await gd.getByRole('row').filter({ hasText: 'Testlieferant' }).getByRole('button', { name: 'Öffnen' }).click();
  const wd = dialog(page, /Wareneingang einlagern – Testlieferant/);
  const lines = wd.getByRole('listbox', { name: 'Positionen' });
  await lines.getByRole('button', { name: /Kondensator 100n/ }).click();
  await expect(wd.getByRole('heading', { name: 'Kondensator 100n / 0603' })).toBeVisible();
  await expect(wd.getByRole('textbox', { name: /Gelieferte Packungen/ })).toHaveValue('3');
  await wd.getByRole('radio', { name: /Testkiste A · Fach 2/ }).check();
  await wd.getByRole('button', { name: 'Einlagern', exact: true }).click();
  await app.settle();
  await wd.getByRole('button', { name: 'Abschließen' }).click();
  await app.settle();

  // read again: 3 packs × 10 more on the place of the variant
  await app.open(`parts/${ids.part2}`);
  await expect(total(page)).toHaveText('80');
});

test('Eingangsbeleg mit Buchungsvorschau freigeben', async ({ app, page }) => {
  await app.open(`sales/journal?eingangsbeleg=${ids.incoming}`);
  const ed = page.getByRole('dialog', { name: /^Eingangsbeleg EB\d{4}-\d{4}$/ });
  await expect(ed).toContainText('neu');
  await ed.getByRole('button', { name: 'Freigeben', exact: true }).click();
  const fd = dialog(page, 'Freigeben');
  // after a goods receipt of this supplier (flow above) the release first asks which
  // receipts the document bills: none here, the whole amount is expense
  const assign = dialog(page, 'Wareneingänge zuordnen');
  await expect(fd.or(assign)).toBeVisible();
  if (await assign.isVisible()) await assign.getByRole('button', { name: 'Ohne Zuordnung' }).click();
  // the accounting preview: amount, accounts, creditor
  await expect(fd).toContainText('11,90');
  await expect(fd).toContainText('Verbindlichkeiten');
  await expect(fd).toContainText('Kreditor');
  await fd.getByRole('button', { name: 'Freigeben und buchen' }).click();
  await expect(fd).toBeHidden();
  await app.settle();

  // read again: the document is released and locked
  await app.open(`sales/journal?eingangsbeleg=${ids.incoming}`);
  const again = page.getByRole('dialog', { name: /^Eingangsbeleg EB\d{4}-\d{4}$/ });
  await expect(again).toContainText('freigegeben');
  await expect(again.getByRole('button', { name: 'Freigeben', exact: true })).toHaveCount(0);
});

test('KI-Server in den Einstellungen hinzufügen und speichern', async ({ app, page }) => {
  await app.open('settings?tab=ai&part=chat');
  const before = await page.getByRole('textbox', { name: 'Name', exact: true }).count();
  await page.getByRole('button', { name: 'KI-Server hinzufügen' }).click();
  // the bug of 2026-12-21: the click was lost (effect_update_depth_exceeded)
  const names = page.getByRole('textbox', { name: 'Name', exact: true });
  await expect(names).toHaveCount(before + 1);
  const name = names.last();
  await name.fill('Testserver');
  const kind = page.getByRole('combobox', { name: /^Art/ }).last();
  // the other bug of the same day: "Anthropic (Claude)" jumped back
  await kind.selectOption('anthropic');
  await app.settle();
  await expect(kind).toHaveValue('anthropic');
  await kind.selectOption('openai');
  await expect(kind).toHaveValue('openai');
  // a closed port on this machine: nothing ever answers, no real model is asked
  await page.getByRole('textbox', { name: 'Adresse (OpenAI-kompatibel)' }).last().fill('http://127.0.0.1:9/v1');
  await page.getByRole('combobox', { name: 'Modell-ID' }).last().fill('testmodell');
  const bar = page.getByRole('region', { name: /ungespeicherte Änderung/ });
  await bar.getByRole('button', { name: 'Speichern' }).click();
  await expect(toast(page, 'Gespeichert')).toBeVisible();
  await app.settle();

  // read again: the page and the ElageR.ini of the test server
  await page.reload();
  await app.settle();
  await expect(page.getByRole('textbox', { name: 'Name', exact: true }).last()).toHaveValue('Testserver');
  const ini = fs.readFileSync(path.join(process.env.E2E_DIR, 'ElageR.ini'), 'utf8');
  expect(ini).toContain('[KI Testserver]');
  expect(ini).toContain('http://127.0.0.1:9/v1');
});

test('Eingefrorenes Projekt umbenennen', async ({ app, page }) => {
  await app.open(`projects/${ids.project}`);
  await expect(page.locator('main')).toContainText('Eingefroren als Version 1.0 Rev. A');
  await page.getByRole('button', { name: 'Umbenennen' }).click();
  const rd = dialog(page, 'Umbenennen');
  await rd.getByRole('textbox', { name: 'Name', exact: true }).fill('Testprojekt E2E umbenannt');
  await rd.getByRole('button', { name: 'Umbenennen' }).click();
  await expect(rd).toBeHidden();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Testprojekt E2E umbenannt');

  await page.reload();
  await app.settle();
  await expect(page.getByRole('heading', { level: 1 })).toHaveText('Testprojekt E2E umbenannt');
  await expect(page.locator('main')).toContainText('Eingefroren als Version 1.0 Rev. A');
});

test('KI-Chat im Kamerafenster: Tab schlägt „Neues Bauteil“ vor, ohne KI-Aufruf', async ({ app, page }) => {
  const asked = [];
  page.on('request', (r) => { if (/\/api\/ai\/(chat|ocr)$/.test(new URL(r.url()).pathname)) asked.push(r.url()); });
  await app.open('overview');
  await page.locator('button.cam').click();
  const cd = dialog(page, 'Kamera für die KI');
  const chat = cd.getByRole('region', { name: 'KI-Chat' });
  const input = chat.getByRole('textbox').first();
  await expect(input).toBeVisible();
  await expect(input).toHaveAttribute('placeholder', /Tab: „Neues Bauteil“/);
  await input.focus();
  await page.keyboard.press('Tab');
  await expect(input).toHaveValue('Neues Bauteil ');
  await expect(input).toBeFocused();
  await app.settle();
  expect(asked, 'der Chat darf ohne Absenden kein Modell fragen').toEqual([]);
});

test('Globale Suche findet ein Bauteil und öffnet es', async ({ app, page }) => {
  await app.open('overview');
  const search = page.getByRole('combobox', { name: /Bauteile, Artikelnummern/ }).or(page.getByRole('textbox', { name: /Bauteile, Artikelnummern/ })).or(page.getByRole('searchbox', { name: /Bauteile, Artikelnummern/ }));
  await search.first().fill('Kondensator 100n');
  const hit = page.getByRole('option', { name: /Kondensator 100n/ }).or(page.getByRole('link', { name: /Kondensator 100n/ })).or(page.getByRole('button', { name: /Kondensator 100n/ }));
  await hit.first().click();
  await app.settle();
  await expect(partWindow(page).getByRole('textbox', { name: 'Name' })).toHaveValue('Kondensator 100n');
});

test('Druckdialog öffnet sich, ohne zu drucken', async ({ app, page }) => {
  const printed = [];
  page.on('request', (r) => { if (r.method() !== 'GET' && /\/api\/(print|labels?\/print|printers\/\d+\/print)/.test(new URL(r.url()).pathname)) printed.push(r.url()); });
  await app.open(`storage/${ids.boxA}`);
  await page.getByRole('button', { name: 'Kistenetikett', exact: true }).click();
  const pd = dialog(page, 'Kistenetikett drucken');
  await expect(pd).toBeVisible();
  await expect(pd.getByRole('textbox', { name: 'Text', exact: true })).toHaveValue('Testkiste A');
  await expect(pd).toContainText('Kein Drucker eingerichtet');
  await expect(pd.getByRole('button', { name: 'Drucken', exact: true })).toBeDisabled();
  await pd.getByRole('button', { name: 'Abbrechen' }).click();
  await expect(pd).toBeHidden();
  expect(printed).toEqual([]);
});

test('Mail ohne erreichbaren Mailserver zeigt den Fehler statt abzustürzen', async ({ app, page }) => {
  // the account of the seed points to a closed port: fetching its folders fails
  // as expected (fixtures.js accepts exactly that answer)
  await app.open('mail');
  const folders = page.getByRole('complementary', { name: 'Ordner' });
  await expect(folders).toBeVisible();
  await expect(page.locator('main')).toContainText('IMAP-Server 127.0.0.1:9 nicht erreichbar');
  // the rest of the app still works
  await page.getByRole('link', { name: 'Bauteile' }).click();
  await app.settle();
  await expect(page.getByRole('button', { name: 'Neues Bauteil' })).toBeVisible();
});
