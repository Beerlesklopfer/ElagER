// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Short confirmations and errors at the bottom of the screen.
export const toasts = $state([]);
let next = 1;

export function toast(text, kind = 'ok', ms = 3500) {
  const id = next++;
  toasts.push({ id, text, kind });
  setTimeout(() => {
    const i = toasts.findIndex((t) => t.id === id);
    if (i >= 0) toasts.splice(i, 1);
  }, ms);
}

export const fail = (e) => toast(e?.message || String(e), 'error', 7000);
