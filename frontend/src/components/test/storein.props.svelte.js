// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Reactive props for mounting a store-in card in a test (like the chat column binds them).
export function cardProps(view) {
  const p = $state({ view, disabled: false, ondone() {}, onstate() {} });
  return p;
}
