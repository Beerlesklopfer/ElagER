// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// The store-in card of the AI chat ("Einlagern"): the model proposes, the user edits
// and confirms; ElagER executes it (POST /api/ai/store-in). Pure helpers, tested with node --test.

/** The fields of a card the server takes (everything else is shown only). */
export const CARD_FIELDS = [
  'part_id', 'part_name', 'type_id', 'part_info',
  'variant_id', 'variant_name', 'package_id', 'manufacturer_id', 'manufacturer_name', 'article_no',
  'box_id', 'compartment', 'quantity', 'datasheet_url', 'reason',
];
const NUMBERS = new Set(['part_id', 'type_id', 'variant_id', 'package_id', 'manufacturer_id', 'box_id', 'quantity']);

/**
 * The card to send from a card as shown/edited: only the known fields, numbers as numbers,
 * empty texts and numbers left out (= not set).
 */
export function cardOf(view) {
  const out = {};
  for (const k of CARD_FIELDS) {
    let v = view?.[k];
    if (v == null) continue;
    if (NUMBERS.has(k)) {
      if (v === '') continue;
      v = Number(String(v).replace(',', '.'));
      if (!Number.isFinite(v)) continue;
    } else {
      v = String(v).trim();
      if (!v) continue;
    }
    out[k] = v;
  }
  return out;
}

/** Is the card complete enough for the button "Einlagern" (the server checks the rest). */
export function canStore(card) {
  const c = cardOf(card);
  return (c.part_id != null || !!c.part_name) && (c.variant_id != null || !!c.variant_name) && c.box_id != null && c.quantity > 0;
}

/** The chat line the model reads in its next turn after the card was executed. */
export const storedLine = (stored) => `Eingelagert: ${stored.text}`;

/** The fields of a transfer card the server takes ("umlagern": stock that is booked already). */
export const TRANSFER_FIELDS = ['from_place_id', 'box_id', 'compartment', 'quantity', 'reason'];

/** The transfer card to send (like cardOf, its own fields). */
export function transferOf(view) {
  const out = {};
  for (const k of TRANSFER_FIELDS) {
    let v = view?.[k];
    if (v == null) continue;
    if (k === 'compartment' || k === 'reason') {
      v = String(v).trim();
      if (!v) continue;
    } else {
      if (v === '') continue;
      v = Number(String(v).replace(',', '.'));
      if (!Number.isFinite(v)) continue;
    }
    out[k] = v;
  }
  return out;
}

/** Is the transfer card complete enough for the button "Umlagern". */
export function canTransfer(card) {
  const c = transferOf(card);
  return c.from_place_id != null && c.box_id != null && c.quantity > 0;
}

/** The chat line the model reads after a transfer card was executed. */
export const transferredLine = (stored) => `Umgelagert: ${stored.text}`;
