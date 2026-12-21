// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Shared parts of the browser tests: `page` comes with a watchdog that fails the
// test on any console error, uncaught exception (pageerror), failed request to the
// test server (status >= 400 the test did not expect, /api or not), a request storm
// (too many /api requests per second or per test: an effect that reloads without
// end) and any request that leaves the test server: the browser's egress is blocked
// for every page of the context, popups included. `settle` waits until the page
// has no /api request open any more.
import { test as base, expect } from '@playwright/test';

export const ids = JSON.parse(process.env.E2E_IDS || '{}');

// the only origin the browser may talk to: the test server of global-setup.mjs
const ORIGIN = process.env.E2E_BASE_URL ? new URL(process.env.E2E_BASE_URL).origin : null;
const sameOrigin = (u) => {
  try { return new URL(u).origin === ORIGIN; } catch { return false; }
};
const isApi = (u) => {
  if (!sameOrigin(u)) return false;
  const p = new URL(u).pathname;
  return p.startsWith('/api/') || p === '/mcp';
};

// Request storm limits (/api requests of all pages of a test). Measured 2026-12-21
// over all tests: at most 32 in one second (opening a view with all its lists) and 43
// in one test (the sales view clicking through all its tabs); the old endless lookups
// loop made thousands per second. Margin about 2× per second and 5× per test;
// E2E_MAX_PER_SECOND / E2E_MAX_PER_TEST override them.
const MAX_PER_SECOND = Number(process.env.E2E_MAX_PER_SECOND) || 60;
const MAX_PER_TEST = Number(process.env.E2E_MAX_PER_TEST) || 250;

// Failures the test environment causes by design, accepted in every test: the mail
// account of the seed points to a closed port (no mail server in the tests).
// A 5xx is only accepted with a matching body: the exact error, nothing else.
const EXPECTED = [
  { path: /^GET \/api\/mail\/accounts\/\d+\/(folders|messages)\b/, body: /IMAP-Server 127\.0\.0\.1:9 nicht erreichbar/ },
  // the login check of a page: no login in the tests (a real refusal shows as 403)
  { path: /^GET \/api\/me(\?|$)/, status: 401, body: /./s },
];

class Watchdog {
  constructor(context) {
    this.problems = [];
    this.open = new Set();
    // response bodies still being read (a failed request is judged by its body)
    this.reading = new Set();
    this.allowed = [...EXPECTED];
    // times (ms) of the /api requests of this test, for the storm check
    this.times = [];
    this.stormed = false;
    this.pages = new Set();
    for (const p of context.pages()) this.watch(p);
    context.on('page', (p) => this.watch(p));
  }
  /** Listens on one page of the context (the test's page and every popup). */
  watch(page) {
    if (this.pages.has(page)) return;
    this.pages.add(page);
    page.on('pageerror', (e) => this.add(`Ausnahme: ${e.stack || e.message}`));
    page.on('console', (m) => {
      if (m.type() !== 'error') return;
      const text = m.text();
      // a failed resource also shows as console error: judged below by its response
      if (/^Failed to load resource: the server responded with a status of \d+/.test(text)) return;
      this.add(`Konsole: ${text}${m.location()?.url ? ` (${m.location().url}:${m.location().lineNumber})` : ''}`);
    });
    page.on('request', (r) => {
      if (!isApi(r.url())) return;
      this.open.add(r);
      this.count();
    });
    page.on('requestfinished', (r) => this.open.delete(r));
    page.on('requestfailed', (r) => {
      this.open.delete(r);
      // aborted by the page itself (navigation, AbortController): not an error;
      // blocked egress is reported by the route below
      const f = r.failure()?.errorText ?? '';
      if (sameOrigin(r.url()) && !/ERR_ABORTED|NS_BINDING_ABORTED/.test(f)) this.add(`Anfrage gescheitert: ${r.method()} ${r.url()} ${f}`);
    });
    page.on('response', (res) => {
      const p = this.judge(res);
      this.reading.add(p);
      p.finally(() => this.reading.delete(p));
    });
    // a WebSocket cannot be routed: one to another origin is at least reported
    page.on('websocket', (ws) => { if (!sameOrigin(ws.url().replace(/^ws/, 'http'))) this.add(`WebSocket nach außen: ${ws.url()}`); });
  }
  /** One more /api request: fails the test once it is a storm. */
  count() {
    const t = Date.now();
    this.times.push(t);
    if (this.stormed) return;
    const lastSecond = this.times.filter((x) => x > t - 1000).length;
    if (lastSecond > MAX_PER_SECOND || this.times.length > MAX_PER_TEST) {
      this.stormed = true;
      this.add(`Anfragesturm: ${lastSecond} /api-Anfragen in einer Sekunde, ${this.times.length} im Test (Grenzen ${MAX_PER_SECOND}/s, ${MAX_PER_TEST} je Test)`);
    }
  }
  /** Most /api requests in one second and in all of the test. */
  stats() {
    let peak = 0;
    for (let i = 0, j = 0; i < this.times.length; i++) {
      while (this.times[i] - this.times[j] >= 1000) j++;
      peak = Math.max(peak, i - j + 1);
    }
    return { peak, total: this.times.length };
  }
  async judge(res) {
    // every answer of the test server, the GUI's files too (other origins never get through)
    if (!sameOrigin(res.url())) return;
    const s = res.status();
    if (s < 400) return;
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
  watchdog: async ({ context, page }, use, testInfo) => {
    if (!ORIGIN) throw new Error('E2E_BASE_URL fehlt: die Tests laufen nur über global-setup.mjs');
    const w = new Watchdog(context);
    w.watch(page);
    // the browser never leaves the test server: every other origin (another port of
    // this machine too) is refused and reported, for every page and popup of the
    // context, so no test can reach a real AI, mail or shop server
    await context.route(/^https?:\/\//, (route) => {
      const u = new URL(route.request().url());
      if (sameOrigin(u.href)) return route.continue();
      w.add(`Anfrage nach außen abgelehnt: ${route.request().method()} ${u.origin}${u.pathname}`);
      return route.abort('blockedbyclient');
    });
    await use(w);
    await w.flush();
    const { peak, total } = w.stats();
    testInfo.annotations.push({ type: 'API-Anfragen', description: `${total} im Test, höchstens ${peak} je Sekunde` });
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
