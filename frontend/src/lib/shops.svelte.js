// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Supplier interfaces (DigiKey, Mouser): which shops are set up, loaded once per page.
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

/** The shops that are set up ({ id, name }), in the server's order. */
export const readyShops = () => shops.list.filter((s) => s.configured);

/** Display name of shop `id`. */
export const shopName = (id) => shops.list.find((s) => s.id === id)?.name ?? id;

/** Supplier names (address of an offer) that belong to shop `id`, as the server finds them. */
const SUPPLIER = { digikey: /^digi-?\s*key/i, mouser: /^mouser/i };
export const isShopSupplier = (id, name) => !!SUPPLIER[id]?.test((name ?? '').trim());

