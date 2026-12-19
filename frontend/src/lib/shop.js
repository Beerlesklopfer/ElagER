// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Link to a supplier's shop page for an order number, as in EleLa: the
// placeholder <BESTELLNR> in the supplier's web address (adr.Internet) is
// replaced by the order number; without it the link opens the shop itself.
// Only http(s) links ("www.shop.de" gets https://); anything else gives null.
export function shopUrl(base, orderNo) {
  let u = String(base ?? '').trim();
  const nr = String(orderNo ?? '').trim();
  if (!u || !nr) return null;
  if (!/^https?:\/\//i.test(u)) {
    if (/^[a-z][a-z0-9+.-]*:/i.test(u)) return null; // javascript:, mailto: …
    u = `https://${u}`;
  }
  return u.replace(/<BESTELLNR>/gi, () => encodeURIComponent(nr));
}
