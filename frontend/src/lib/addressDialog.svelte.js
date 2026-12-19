// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// "New address" from anywhere (supplier, manufacturer, customer pickers): the
// dialog is mounted once in App.svelte; createAddress() resolves with the new id,
// or null when the user cancels.
export const newAddress = $state({ open: false, defaults: {}, resolve: null });

export function createAddress(defaults = {}) {
  newAddress.resolve?.(null);
  return new Promise((resolve) => {
    newAddress.defaults = defaults;
    newAddress.resolve = resolve;
    newAddress.open = true;
  });
}

/** Called by the dialog: the address was saved (id) or the dialog closed (null). */
export function settleAddress(id) {
  const r = newAddress.resolve;
  newAddress.resolve = null;
  r?.(id);
}
