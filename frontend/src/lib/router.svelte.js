// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Minimal hash router: #/parts/195 → { view: 'parts', id: '195', query }.
function parse() {
  const raw = location.hash.replace(/^#\/?/, '');
  const [path, query = ''] = raw.split('?');
  const [view = 'overview', id = null, sub = null] = path.split('/').filter(Boolean);
  return { view, id, sub, query: Object.fromEntries(new URLSearchParams(query)) };
}

export const route = $state(parse());

// A page with unsaved input can veto leaving it (menu, links, search, back button).
// Guards stack: a part popup over a page with its own unsaved input adds its guard on
// top, and removing it leaves the page's guard in place. All must agree, top first.
// Scope "popup": the guard of a part window, the only one asked when that window closes.
const guards = [];
let current = location.hash;
// guards that already agreed to leave for `agreedFor` (a later guard held it back):
// asked again for the same target they would ask twice
let agreed = new Set();
let agreedFor = null;
// one change of the address that passes without asking (see leaveAnyway)
let release = null;

// retry: repeats the held back step (a guard that asks in the app's own dialog calls it
// once the user agreed; it then counts as agreed and the guards below it are asked).
function ask(list, target, retry) {
  if (agreedFor !== target) { agreed = new Set(); agreedFor = target; }
  for (const g of [...list].reverse()) {
    if (agreed.has(g)) continue;
    const later = () => {
      if (agreedFor !== target) { agreed = new Set(); agreedFor = target; }
      agreed.add(g);
      retry?.();
    };
    if (!g.fn(later)) return false;
    agreed.add(g);
  }
  agreed = new Set();
  agreedFor = null;
  return true;
}

/**
 * Registers `fn(retry)` (returns true = may leave); returns the function that removes it again.
 * A guard that asks asynchronously returns false and calls `retry()` once the user agreed
 * (see leaveGuard in confirm.svelte.js).
 */
export function setLeaveGuard(fn, scope = 'page') {
  const g = { fn, scope };
  guards.push(g);
  return () => { const i = guards.lastIndexOf(g); if (i >= 0) guards.splice(i, 1); agreed.delete(g); };
}

/** True if a page holds unsaved input (asks nobody). */
export function hasUnsaved() {
  return guards.length > 0;
}

/** True if the part window may close (asks only its own guard, not the page's below). */
export function mayClosePopup(then = null) {
  const list = guards.filter((g) => g.scope === 'popup');
  return !list.length || ask(list, 'popup-close', () => { if (mayClosePopup(then)) then?.(); });
}

/** Goes to `h` without asking any guard: the user already agreed in the app's own dialog. */
export function leaveAnyway(h) {
  if (h === location.hash) return;
  release = h;
  location.hash = h;
}

// Every history entry of the app carries its position (history.state.n), so a change of
// the address tells a new entry (link, no n) from back/forward (n of that entry).
const posOf = () => (Number.isInteger(history.state?.n) ? history.state.n : null);
const stamp = (n) => history.replaceState({ ...(history.state ?? {}), n }, '');
let index = posOf() ?? 0;
stamp(index);

// the address shown is the page now: forget the agreements, follow it
function commit() {
  index = posOf() ?? index + 1;
  stamp(index);
  agreed = new Set();
  agreedFor = null;
  current = location.hash;
  Object.assign(route, { id: null, sub: null, query: {} }, parse());
}
// stay on the page shown: step back to its own history entry (back/forward), drop a new
// entry (link) by going back to it; the entries keep their places and addresses
function stay(n) {
  if (n === null) history.back();
  else if (n !== index) history.go(index - n);
  else history.replaceState(history.state, '', current || location.pathname + location.search);
}

// Guards are asked while the address shows the target (they may read location.hash).
// A guard that agrees later (app dialog) repeats the step: the same link again, or the
// same step back/forward through the history, without adding or overwriting entries.
window.addEventListener('hashchange', () => {
  const pass = release !== null && location.hash === release;
  release = null;
  const target = location.hash;
  const n = posOf();
  const retry = () => {
    if (n === null) location.hash = target;
    else history.go(n - index);
  };
  if (!pass && target !== current && guards.length && !ask(guards, target, retry)) {
    stay(n);
    return;
  }
  commit();
});

/** Changes the address without a new history entry or hashchange (keeps the leave guard's view in step).
 *  route.query follows key by key (only readers of a changed key react). */
export function replaceHash(h) {
  history.replaceState(history.state, '', h);
  current = location.hash;
  const q = parse().query;
  for (const k of Object.keys(route.query)) if (!(k in q)) delete route.query[k];
  for (const [k, v] of Object.entries(q)) if (route.query[k] !== v) route.query[k] = v;
}

export function go(view, id = null, query = null) {
  let h = `#/${view}`;
  if (id !== null && id !== undefined) h += `/${id}`;
  if (query) {
    const q = new URLSearchParams(query).toString();
    if (q) h += `?${q}`;
  }
  location.hash = h;
}
