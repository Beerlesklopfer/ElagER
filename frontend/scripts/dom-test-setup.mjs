// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Component tests: a browser document (jsdom) as globals and the Svelte compiler as
// module hook. Run with: node --conditions=browser --import ./scripts/dom-test-setup.mjs
import * as module from 'node:module';
import { load } from './svelte-test-loader.mjs';
import { JSDOM } from 'jsdom';

const dom = new JSDOM('<!doctype html><html><body></body></html>', { url: 'http://localhost/#/settings?tab=ai&part=chat' });
const win = dom.window;
for (const k of ['window', 'document', 'navigator', 'location', 'localStorage', 'sessionStorage', 'getComputedStyle', 'matchMedia']) {
  if (win[k] === undefined) continue;
  const v = typeof win[k] === 'function' ? win[k].bind(win) : win[k];
  Object.defineProperty(globalThis, k, { value: v, configurable: true, writable: true });
}
// DOM classes (HTMLElement, Event, …): jsdom's, also where Node has its own (Event)
for (const k of Object.getOwnPropertyNames(win)) {
  if (!/^[A-Z]/.test(k)) continue;
  if (k in globalThis && !/^(Event|CustomEvent|EventTarget)$/.test(k)) continue;
  try { globalThis[k] = win[k]; } catch { /* read-only global */ }
}
globalThis.requestAnimationFrame ??= (f) => setTimeout(() => f(Date.now()), 0);
globalThis.cancelAnimationFrame ??= (id) => clearTimeout(id);

// registerHooks where there is one (module.register is deprecated from Node 24)
if (module.registerHooks) module.registerHooks({ load });
else module.register(new URL('./svelte-test-loader.mjs', import.meta.url));
