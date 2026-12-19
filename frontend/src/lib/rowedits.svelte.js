// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Inline editing of table rows (variants, supplier offers, storage places): per row id the
// edited values of `keys` against the stored ones. Save/Discard appear once something
// differs; only the changed keys are sent. A reload of the same owner (same part, same box)
// keeps what was changed but not saved yet; a new owner starts fresh.

export const norm = (v) => (v === '' || v === undefined ? null : v);
// stored floats as people write them: 0.30000000000000004 → 0.3
const tidy = (v) => (typeof v === 'number' && !Number.isInteger(v) ? Number(v.toPrecision(12)) : v);

/** `keys`: the editable columns; `numeric`: those sent as numbers (selects, number inputs). */
export function rowEdits(keys, numeric = []) {
  let form = $state({});
  let base = $state.raw({});
  let owner = null;
  const changedKeys = (id) => keys.filter((k) => form[id] && norm(form[id][k]) !== norm(base[id]?.[k]));
  const value = (id, k) => {
    const v = norm(form[id][k]);
    return v !== null && numeric.includes(k) ? Number(v) : v;
  };
  const rowChanges = (id) => Object.fromEntries(changedKeys(id).map((k) => [k, value(id, k)]));
  return {
    get form() { return form; },
    /** New rows from the server; call untracked (inside an effect). Returns how many rows
     *  with unsaved input are no longer there. */
    sync(rows, who) {
      const fresh = Object.fromEntries(rows.map((r) => [r.id, Object.fromEntries(keys.map((k) => [k, numeric.includes(k) ? tidy(r[k] ?? null) : (r[k] ?? null)]))]));
      const next = Object.fromEntries(Object.entries(fresh).map(([id, v]) => [id, { ...v }]));
      let lost = 0;
      if (owner === who) {
        for (const id in fresh) for (const k of changedKeys(id)) next[id][k] = form[id][k];
        // a row with unsaved input that is gone now (moved, removed): its input is gone too
        for (const id in form) if (!(id in fresh) && changedKeys(id).length) lost++;
      }
      base = fresh;
      form = next;
      owner = who;
      return lost;
    },
    /** True if `k` of row `id` differs from the stored value (checks apply only to those). */
    isChanged(id, k) { return !!form[id] && norm(form[id][k]) !== norm(base[id]?.[k]); },
    get dirty() { return Object.keys(form).some((id) => changedKeys(id).length > 0); },
    /** [[id, {changed keys}], …] of every changed row. */
    changes() { return Object.keys(form).map((id) => [id, rowChanges(id)]).filter(([, c]) => Object.keys(c).length); },
    /** The unsaved changes of one row ({} if none). */
    rowChanges,
    /** `c` (from changes()) of row `id` is stored now: the values sent, not what was typed since. */
    saved(id, c) { base = { ...base, [id]: { ...base[id], ...c } }; },
    /** Row `id` back to its stored values (e.g. saved through its dialog instead). */
    reset(id) { if (base[id]) form[id] = { ...base[id] }; },
    discard() { form = Object.fromEntries(Object.entries(base).map(([id, v]) => [id, { ...v }])); },
  };
}
