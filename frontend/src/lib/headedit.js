// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Inline editing of a record's own fields in a window header (project header): the edited
// values of `keys` against the stored ones. Save/Discard appear once something differs;
// only the changed keys are sent. Same rules as the part window and the box header.

// '' and a missing value count as "empty" (null), like the row edits
export const norm = (v) => (v === '' || v === undefined ? null : v);

/** The editable fields of a stored row (missing ones as null). */
export function pickFields(row, keys) {
  return Object.fromEntries(keys.map((k) => [k, row?.[k] ?? null]));
}

// a value as it is sent: the one-line fields (`trim`) without surrounding spaces, '' as null
const clean = (v, trim) => norm(trim && typeof v === 'string' ? v.trim() : v);

/** The changed keys with their new value ('' sent as null); the keys in `trimKeys` are
 *  compared and sent trimmed (spaces added around a name are no change). */
export function fieldChanges(form, base, keys, trimKeys = []) {
  const out = {};
  for (const k of keys) {
    const tr = trimKeys.includes(k);
    const v = clean(form?.[k], tr);
    if (v !== clean(base?.[k], tr)) out[k] = v;
  }
  return out;
}

/** The form after a reload: a reload of the same record (`same`) keeps the fields changed
 *  but not saved yet; another record starts from its stored values. */
export function reloadForm(form, base, fresh, keys, same) {
  const next = { ...fresh };
  if (same) for (const k of keys) if (norm(form?.[k]) !== norm(base?.[k])) next[k] = form[k];
  return next;
}
