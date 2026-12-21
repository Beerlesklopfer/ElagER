// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Live refresh: the server tells every tab what was committed (stock, boxes, parts,
// variants, orders, projects, incoming documents) over the WebSocket of remote.svelte.js:
// {type: 'changed', changes: [{kind, table, id}], all?}. Names and ids only, never data.
// Views subscribe with watchChanges() and reload what they show of it; a view with unsaved
// input does not reload but shows a hint (StaleHint.svelte) – input is never thrown away.
import { api } from './api.js';
import { lookups } from './lookups.svelte.js';

const listeners = new Set();

/** Does a batch touch one of `kinds` (with `ids`: one of these rows of `table`, or a whole table)? */
export function affects(batch, kinds, table = null, ids = null) {
  if (batch.all) return true;
  return batch.changes.some((c) => kinds.includes(c.kind) && (!table || !ids || c.table !== table || c.id == null || ids.includes(c.id)));
}

/** A message {type: 'changed'} from the server: tell the subscribers (and keep the box list fresh). */
export function applyChanges(m) {
  const batch = { changes: Array.isArray(m?.changes) ? m.changes : [], all: m?.all === true };
  if (!batch.all && !batch.changes.length) return;
  // the box selections of all forms and cards (store-in card, stock dialog …)
  if (affects(batch, ['box'])) refreshBoxes();
  for (const fn of [...listeners]) {
    try { fn(batch); } catch { /* one view's error does not stop the others */ }
  }
}

let boxesBusy = null;
/** Loads the box list again if it was loaded before (lookups.boxes). */
export function refreshBoxes() {
  if (!lookups.boxes.length || boxesBusy) return boxesBusy;
  boxesBusy = api.get('/boxes').then((b) => { lookups.boxes = b; }).catch(() => {}).finally(() => { boxesBusy = null; });
  return boxesBusy;
}

/**
 * Calls `fn(batch)` for each batch that touches one of `kinds` (see affects), batches that
 * arrive within `delay` ms together (all: true if any was). Returns the unsubscribe function
 * (use it as the cleanup of an $effect).
 */
export function watchChanges(kinds, fn, { delay = 250, table = null, ids = null } = {}) {
  let timer = null;
  let pending = null;
  const idsNow = () => (typeof ids === 'function' ? ids() : ids);
  const on = (batch) => {
    if (!affects(batch, kinds, table, idsNow())) return;
    pending = pending ? { changes: [...pending.changes, ...batch.changes], all: pending.all || batch.all } : { ...batch };
    clearTimeout(timer);
    timer = setTimeout(() => { const b = pending; pending = null; fn(b); }, delay);
  };
  listeners.add(on);
  return () => { listeners.delete(on); clearTimeout(timer); };
}

/**
 * The usual reaction of a view: reload, unless `dirty()` – then only mark it stale
 * (`onstale(true)`); the hint's button reloads. Returns the unsubscribe function.
 */
export function liveReload(kinds, reload, { dirty = () => false, onstale = () => {}, ...opts } = {}) {
  return watchChanges(kinds, (batch) => {
    if (dirty()) onstale(true);
    else reload(batch);
  }, opts);
}
