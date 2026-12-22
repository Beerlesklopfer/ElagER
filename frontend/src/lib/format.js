// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { session } from './session.svelte.js';

const locales = { en: 'en-GB', de: 'de-DE', fr: 'fr-FR', es: 'es-ES', pt: 'pt-PT' };
const loc = () => locales[session.lang] || 'en-GB';
/** The number locale of the user's language ("de-DE"). */
export const locale = loc;

export function qty(v) {
  if (v === null || v === undefined || v === '') return '';
  return (Number(v) + 0).toLocaleString(loc(), { maximumFractionDigits: 3 });
}

export function money(v) {
  if (v === null || v === undefined || v === '') return '';
  const n = Number(v);
  return n.toLocaleString(loc(), { minimumFractionDigits: n < 1 ? 3 : 2, maximumFractionDigits: 4 });
}

/** An amount in euros with two decimals and the currency sign ("1.234,56 €"). */
export function euro(v) {
  if (v === null || v === undefined || v === '') return '';
  return Number(v).toLocaleString(loc(), { style: 'currency', currency: 'EUR', minimumFractionDigits: 2, maximumFractionDigits: 2 });
}

/** An amount in US dollars with two decimals and the currency sign ("0,42 $", "$0.42"). */
export function usd(v) {
  if (v === null || v === undefined || v === '') return '';
  return Number(v).toLocaleString(loc(), { style: 'currency', currency: 'USD', minimumFractionDigits: 2, maximumFractionDigits: 2 });
}

/** A share 0..1 as whole percent ("78 %"), rounded down (99.6 % is no 100 %). */
export function percent(v) {
  if (v === null || v === undefined || v === '') return '';
  return (Math.floor(Number(v) * 100) / 100).toLocaleString(loc(), { style: 'percent', maximumFractionDigits: 0 });
}

export function date(v) {
  if (!v) return '';
  const d = new Date(String(v).replace(' ', 'T'));
  if (isNaN(d)) return String(v);
  return d.toLocaleDateString(loc());
}

export function dateTime(v) {
  if (!v) return '';
  const d = new Date(String(v).replace(' ', 'T'));
  if (isNaN(d)) return String(v);
  return d.toLocaleString(loc(), { dateStyle: 'short', timeStyle: 'short' });
}

/** Picture ids of a row in order of preference: part, variant, package. */
export function pic(r) {
  return [r?.bauteil_foto_id, r?.variante_foto_id, r?.foto_id, r?.gehause_foto_id].filter(Boolean);
}

/**
 * A quantity typed in German or English ("1,5", "1.000,5", "2.5", " 3 ") as a
 * number; null when it is no positive finite number.
 */
export function parseQty(v) {
  let s = String(v ?? '').trim().replace(/\s/g, '');
  if (s.includes(',')) s = s.replace(/\./g, '').replace(',', '.');
  if (!/^\d*\.?\d+$/.test(s)) return null;
  const n = Number(s);
  return Number.isFinite(n) && n > 0 ? n : null;
}
