// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Helpers of the purchase orders to suppliers (Bestellungen view). Amounts come
// from the server as decimal strings and are added exactly, never as floats.

import { recipientsOk } from './sales.js';

/** Sum of decimal strings ("2.70", "13.5") as a decimal string with two places; null when none is a number. */
export function decSum(values) {
  let total = 0n;
  let any = false;
  for (const v of values) {
    if (v === null || v === undefined || v === '') continue;
    const s = String(v).trim();
    if (!/^-?\d+(\.\d+)?$/.test(s)) continue;
    const neg = s.startsWith('-');
    const [i, f = ''] = s.replace('-', '').split('.');
    // to cents, half away from zero (the server rounds every line already)
    let cents = BigInt(i) * 100n + BigInt((f + '00').slice(0, 2));
    if (f.length > 2 && Number(f[2]) >= 5) cents += 1n;
    total += neg ? -cents : cents;
    any = true;
  }
  if (!any) return null;
  const neg = total < 0n;
  const abs = (neg ? -total : total).toString().padStart(3, '0');
  return `${neg ? '-' : ''}${abs.slice(0, -2)}.${abs.slice(-2)}`;
}

/** Open lines that can go into a new purchase order (not in another draft). */
export function selectable(lines) {
  return (lines ?? []).filter((l) => !l.in_bestellung);
}

/** The ids of the ticked lines in the order they are listed (= print order). */
export function selectedIds(lines, ticked) {
  return selectable(lines).filter((l) => ticked[l.id]).map((l) => l.id);
}

/** Sum of the ticked lines that have a price (decimal string), null when none has one. */
export function selectedSum(lines, ticked) {
  return decSum(selectable(lines).filter((l) => ticked[l.id]).map((l) => l.gesamt));
}

/**
 * A unit price as offered: two to four decimals and the euro sign
 * ("0,0123 €", "1,50 €"); totals use two decimals. Empty for no price.
 */
export function unitPrice(v, locale = 'de-DE') {
  if (v === null || v === undefined || v === '') return '';
  const n = Number(v);
  if (!Number.isFinite(n)) return '';
  return n.toLocaleString(locale, { style: 'currency', currency: 'EUR', minimumFractionDigits: 2, maximumFractionDigits: 4 });
}

/** CSS class of a purchase order status. */
export function poStatusClass(status) {
  return { Entwurf: '', versendet: 'ok', storniert: 'bad' }[status] ?? '';
}

/**
 * The send dialog may send: both ticks where needed, recipients, subject and
 * text filled in, nothing in flight. A sent order needs the separate tick for
 * sending it again.
 */
export function sendReady(mail, { checked, again, sending }) {
  if (!mail || sending || !checked) return false;
  if (!recipientsOk(mail.an)) return false;
  if (!String(mail.betreff ?? '').trim() || !String(mail.text ?? '').trim()) return false;
  if ((mail.probleme ?? []).length && !mail.schon_versendet) return false;
  // sent but not completed: "Versand abschließen", not a second mail
  if (mail.abschluss_offen) return false;
  return !mail.schon_versendet || !!again;
}
