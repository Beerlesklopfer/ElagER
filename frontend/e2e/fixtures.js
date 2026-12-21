// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Shared parts of the browser tests: `page` comes with a watchdog that fails the
// test on any console error, uncaught exception (pageerror) or failed /api
// request (status >= 500, or a 4xx the test did not expect), and `settle`
// waits until the page has no /api request open any more.
import { test as base, expect } from '@playwright/test';

export const ids = JSON.parse(process.env.E2E_IDS || '{}');

// Failures the test environment causes by design, accepted in every test: the mail
// account of the seed points to a closed port (no mail server in the tests).
// A 5xx is only accepted with a matching body: the exact error, nothing else.
const EXPECTED = [
  { path: /^GET \/api\/mail\/accounts\/\d+\/(folders|messages)\b/, body: /IMAP-Server 127\.0\.0\.1:9 nicht erreichbar/ },
];

class Watchdog {
  constructor(page) {
    this.page = page;
    this.problems = [];
    this.open = new Set();
    // response bodies still being read (a failed request is judged by its body)
    this.reading = new Set();
    this.allowed = [...EXPECTED];
    const api = (u) => {
      try { return new URL(u).pathname.startsWith('/api/') || new URL(u).pathname === '/mcp'; } catch { return false; }
    };
    page.on('pageerror', (e) => this.add(`Ausnahme: ${e.stack || e.message}`));
    page.on('console', (m) => {
      if (m.type() !== 'error') return;
      const text = m.text();
      // a failed resource also shows as console error: judged below by its response
      if (/^Failed to load resource: the server responded with a status of \d+/.test(text)) return;
      this.add(`Konsole: ${text}${m.location()?.url ? ` (${m.location().url}:${m.location().lineNumber})` : ''}`);
    });
    page.on('request', (r) => { if (api(r.url())) this.open.add(r); });
    page.on('requestfinished', (r) => this.open.delete(r));
    page.on('requestfailed', (r) => {
      this.open.delete(r);
      // aborted by the page itself (navigation, AbortController): not an error
      const f = r.failure()?.errorText ?? '';
      if (api(r.url()) && !/ERR_ABORTED|NS_BINDING_ABORTED/.test(f)) this.add(`Anfrage gescheitert: ${r.method()} ${r.url()} ${f}`);
    });
    page.on('response', (res) => {
      const p = this.judge(res, api);
      this.reading.add(p);
      p.finally(() => this.reading.delete(p));
    });
  }
  async judge(res, api) {
    if (!api(res.url())) return;
    const s = res.status();
    // 401: the login check of a page (no login in the tests; a real refusal shows as 403)
    if (s < 400 || s === 401) return;
    const where = `${res.request().method()} ${new URL(res.url()).pathname}${new URL(res.url()).search}`;
    let body = '';
    try { body = (await res.text()).slice(0, 300); } catch { /* gone */ }
    const line = `HTTP ${s}: ${where} ${body}`;
    const ok = (a) => a.path && a.path.test(where) && (a.status == null || a.status === s) && (a.body ? a.body.test(body) : s < 500);
    if (this.allowed.some(ok)) return;
    this.add(line);
  }
  /** Waits for the answers still being judged. */
  async flush() {
    await Promise.all([...this.reading]);
  }
  add(p) {
    this.problems.push(p);
  }
  /** An expected 4xx answer (validation …): `path` matches "METHOD /api/…"; a 5xx only with `body`. */
  allow(path, status = null, body = null) {
    this.allowed.push({ path, status, body });
  }
  take() {
    const p = this.problems;
    this.problems = [];
    return p;
  }
}

/** Waits until no /api request is open for a while (and the page had time to render). */
export async function settle(page, watchdog, quietMs = 400, maxMs = 15_000) {
  const until = Date.now() + maxMs;
  let quietSince = Date.now();
  await page.waitForLoadState('domcontentloaded');
  while (Date.now() < until) {
    await page.waitForTimeout(100);
    if (watchdog.open.size) quietSince = Date.now();
    else if (Date.now() - quietSince >= quietMs) return;
  }
  const open = [...watchdog.open].map((r) => r.url()).join(', ');
  throw new Error(`Seite kommt nicht zur Ruhe, offene Anfragen: ${open}`);
}

export const test = base.extend({
  baseURL: async ({}, use) => use(process.env.E2E_BASE_URL),
  watchdog: async ({ page }, use) => {
    const w = new Watchdog(page);
    // the page never leaves this machine: anything but the test server is refused
    // (and reported), so no test can reach a real AI, mail or shop server
    await page.route(/^https?:\/\//, (route) => {
      const u = new URL(route.request().url());
      if (u.hostname === '127.0.0.1' || u.hostname === 'localhost') return route.continue();
      w.add(`Anfrage nach außen abgelehnt: ${route.request().method()} ${u.origin}${u.pathname}`);
      return route.abort('blockedbyclient');
    });
    await use(w);
    await w.flush();
    const problems = w.take();
    expect(problems, `Fehler im Browser:\n${problems.join('\n')}`).toEqual([]);
  },
  app: async ({ page, watchdog }, use) => {
    const app = {
      page,
      watchdog,
      settle: (q, m) => settle(page, watchdog, q, m),
      async open(hash) {
        await page.goto(`/${hash.startsWith('#') ? hash : `#/${hash}`}`);
        await page.locator('nav.rail').waitFor();
        await settle(page, watchdog);
      },
      /** Problems collected so far (and forgets them): for tests that check per step. */
      problems: async () => { await watchdog.flush(); return watchdog.take(); },
    };
    await use(app);
  },
});

export { expect };
