// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Helpers of the sales view (invoices). Amounts stay decimal strings all the way
// to the server: no float ever touches money.

/** Units offered for invoice lines (UN/ECE Recommendation 20). */
export const UNITS = ['C62', 'HUR', 'MIN', 'DAY', 'LS', 'SET', 'MTR', 'KGM'];

/**
 * A decimal typed in German or English ("1.234,50", "12,5", "12.50", "-3") as a
 * plain decimal string for the server ("1234.50"); null when it is no number.
 * With a comma, dots are thousands separators; without one, a single dot is the
 * decimal point.
 */
export function decInput(v) {
  let s = String(v ?? '').trim().replace(/[\s €]/g, '');
  if (s.includes(',')) {
    if (s.indexOf(',') !== s.lastIndexOf(',')) return null;
    s = s.replace(/\./g, '').replace(',', '.');
  }
  if (!/^-?(\d+\.?\d*|\.\d+)$/.test(s)) return null;
  if (s.startsWith('.')) s = `0${s}`;
  if (s.startsWith('-.')) s = `-0${s.slice(1)}`;
  if (s.endsWith('.')) s = s.slice(0, -1);
  return s;
}

/** A decimal string from the server ("12.50") for an input field in the user's style. */
export function decShow(v, comma = true) {
  if (v === null || v === undefined || v === '') return '';
  let s = String(v);
  if (s.includes('.')) s = s.replace(/0+$/, '').replace(/\.$/, '');
  return comma ? s.replace('.', ',') : s;
}

/**
 * Net amount of a line from decimal strings, rounded to cents half away from
 * zero like the server (EN 16931); exact in integer arithmetic, as a decimal
 * string ("12.35"), or null when an input is no number.
 */
export function lineNet(menge, preis) {
  const m = decInput(menge), p = decInput(preis);
  if (m === null || p === null) return null;
  const scaled = (s) => {
    const neg = s.startsWith('-');
    const [i, f = ''] = s.replace('-', '').split('.');
    return { v: BigInt(i + f || '0') * (neg ? -1n : 1n), d: f.length };
  };
  const a = scaled(m), b = scaled(p);
  let v = a.v * b.v;
  const d = a.d + b.d;
  // to 2 decimals, half away from zero
  if (d > 2) {
    const div = 10n ** BigInt(d - 2);
    const neg = v < 0n;
    const abs = neg ? -v : v;
    let q = abs / div;
    if ((abs % div) * 2n >= div) q += 1n;
    v = neg ? -q : q;
  } else {
    v *= 10n ** BigInt(2 - d);
  }
  const neg = v < 0n;
  const abs = (neg ? -v : v).toString().padStart(3, '0');
  return `${neg ? '-' : ''}${abs.slice(0, -2)}.${abs.slice(-2)}`;
}

/** Today as YYYY-MM-DD in local time (toISOString would give UTC: yesterday after midnight). */
export function localToday(now = new Date()) {
  const p = (n) => String(n).padStart(2, '0');
  return `${now.getFullYear()}-${p(now.getMonth() + 1)}-${p(now.getDate())}`;
}
