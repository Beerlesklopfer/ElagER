// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Price breaks of a shop product (supplier interfaces): the same arithmetic as
// the server (src/shops/mod.rs, offer_values), for the preview in the dialog.

/** A product's identity in a hit list: its first order number (Mouser: one per
 * product, so one manufacturer part number can come twice), else MPN and maker. */
export const productKey = (p) => p?.variations?.[0]?.order_no ?? `${p?.mpn ?? ''}|${p?.manufacturer ?? ''}`;

/** The variation of a product with order number `nr`. */
export const variationOf = (p, nr) => p?.variations?.find((v) => v.order_no === nr) ?? null;

/** Price per piece at `qty` pieces: the largest break up to it. */
export function unitPriceAt(v, qty) {
  let best = null;
  for (const b of v?.breaks ?? []) if (b.qty <= qty && (!best || b.qty > best.qty)) best = b;
  return best ? best.unit_price : null;
}

/** Offer columns as the server computes them: price per pack, break in packs. */
export function offerPreview(v, breakQty, pack) {
  const p = Math.max(1, Math.floor(Number(pack) || 1));
  const b = v?.breaks?.find((x) => x.qty === Number(breakQty));
  if (!b) return null;
  const epmenge = Math.max(1, Math.ceil(b.qty / p));
  // priced at the pieces really bought, like the server
  const unit = unitPriceAt(v, epmenge * p) ?? b.unit_price;
  return { epreis: Math.round(unit * p * 1e5) / 1e5, vpemenge: p, epmenge, unit };
}

/** Start values of the offer form for a product: its proposal, else the first break. */
export function offerDefaults(p) {
  const s = p?.suggestion;
  if (s) return { order_no: s.order_no, break_qty: s.break_qty, pack: s.pack };
  const v = p?.variations?.find((x) => x.breaks?.length);
  return v ? { order_no: v.order_no, break_qty: v.breaks[0].qty, pack: 1 } : { order_no: '', break_qty: null, pack: 1 };
}
