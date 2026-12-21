// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Supplier interfaces (DigiKey): which shops are set up, loaded once per page.
import { api } from './api.js';

export const shops = $state({ list: [], loaded: false });
let pending = null;

/** Loads the shop list once (again with `force`, e.g. after saving the settings). */
export function loadShops(force = false) {
  if (shops.loaded && !force) return Promise.resolve(shops.list);
  if (!pending || force) {
    pending = api.get('/shops')
      .then((l) => { shops.list = Array.isArray(l) ? l : []; shops.loaded = true; return shops.list; })
      .catch(() => { shops.list = []; shops.loaded = true; return shops.list; })
      .finally(() => { pending = null; });
  }
  return pending;
}

/** DigiKey is set up (client id and secret). */
export const digikeyReady = () => shops.list.some((s) => s.id === 'digikey' && s.configured);

