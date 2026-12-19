// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Cached selection lists for forms (boxes, packages, addresses, categories).
import { api } from './api.js';

export const lookups = $state({ boxes: [], packages: [], addresses: [], types: [] });

function flatten(nodes, prefix = '', out = []) {
  for (const n of nodes) {
    const label = prefix ? `${prefix} › ${n.bezeichnung}` : n.bezeichnung;
    out.push({ value: n.id, label });
    flatten(n.children, label, out);
  }
  return out;
}

export async function loadLookups() {
  const [boxes, packages, addresses, tree] = await Promise.all([
    api.get('/boxes'), api.get('/packages'), api.get('/addresses'), api.get('/types'),
  ]);
  lookups.boxes = boxes;
  lookups.packages = packages;
  lookups.addresses = addresses;
  lookups.types = flatten(tree);
  return tree;
}

export const opts = (rows) => rows.map((r) => ({ value: r.id, label: r.bezeichnung }));
