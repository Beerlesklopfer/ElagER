// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Goods received not invoiced (WE/RE, v43): what a receipt answer
// (POST /api/orders/{id}/receive) tells the user – the warnings why no WE/RE
// booking was written and the incoming documents a receipt was cleared
// against (goods after the invoice). The hint "ohne Preis" comes once per
// session: lines without a price are common and the stock is booked anyway.

const NO_PRICE = 'ohne Preis – keine WE/RE-Buchung';
const shown = new Set();

/**
 * The messages of receipt answer `r`: `{ kind: 'warn' | 'ok', text }`.
 * `fmt` gives `t` (i18n) and `euro`; `seen` remembers what was shown once.
 */
export function receiptMessages(r, { t, euro }, seen = shown) {
  const out = [];
  for (const w of r?.warnungen ?? []) {
    if (w.includes(NO_PRICE)) {
      if (seen.has('no_price')) continue;
      seen.add('no_price');
      out.push({ kind: 'warn', text: `${w} – ${t('wenr.no_price_once')}` });
      continue;
    }
    out.push({ kind: 'warn', text: w });
  }
  for (const s of r?.ausgleich ?? []) out.push({ kind: 'ok', text: t('wenr.settled_by', { nr: s.belegnr, betrag: euro(s.betrag) }) });
  return out;
}

/** Shows the messages of receipt answer `r` as toasts. */
export function notifyReceipt(r, { t, euro, toast }, seen = shown) {
  for (const m of receiptMessages(r, { t, euro }, seen)) toast(m.text, m.kind, 8000);
}
