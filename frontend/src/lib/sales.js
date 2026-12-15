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
