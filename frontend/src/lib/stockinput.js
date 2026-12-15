// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Input rules of the booking dialogs (no Svelte, so `node --test` can check them).
// A count is booked only with a number the user typed: nothing is prefilled, a
// missing stock is never taken as 0, and a barcode scanner typing a code and
// Enter into the dialog never books.

/** The stock of a place as a number, or null when it is not known (never 0 for "missing"). */
export function knownStock(entry) {
  const m = entry?.menge;
  if (m === null || m === undefined || m === '') return null;
  const n = typeof m === 'number' ? m : Number(String(m).trim().replace(',', '.'));
  return Number.isFinite(n) ? n : null;
}

/**
 * A quantity typed by hand: digits with one optional decimal mark ("12", "0",
 * "1,5", "2.25"); null for anything else (empty, a code like "EL-V1097", "-3", "1e3").
 */
export function parseAmount(text) {
  const s = String(text ?? '').trim();
  if (!/^(\d+([.,]\d+)?|[.,]\d+)$/.test(s)) return null;
  const n = Number(s.replace(',', '.'));
  return Number.isFinite(n) ? n : null;
}

/**
 * What a booking dialog starts with in its quantity field: a count starts empty
 * (the user types what they counted), a move of a whole place starts with its
 * known stock, everything else empty.
 */
export function initialAmount(mode, entry) {
  if (mode === 'move' && entry) return knownStock(entry) ?? '';
  return '';
}

/** Keys typed faster than this (ms) belong to a scanner, not to a hand. */
export const SCAN_GAP_MS = 35;
/** A run of at least this many fast keys before Enter is a scanned code. */
export const SCAN_MIN_KEYS = 4;

/**
 * Tells a barcode scanner (keyboard wedge: a code typed in a few milliseconds,
 * mostly with Enter) from typing. `key(e.key, time)` for every keydown; it
 * returns true for an Enter while scanned text may be in the form – also a
 * later, slow Enter, as the scanned digits would still be in the field. Such an
 * Enter must not submit; the dialog clears the field and calls `reset()`.
 */
export function scanGuard({ gap = SCAN_GAP_MS, min = SCAN_MIN_KEYS } = {}) {
  let run = 0;
  let last = -Infinity;
  let scanned = false;
  return {
    key(k, t) {
      const fast = t - last <= gap;
      last = t;
      if (k === 'Enter') {
        run = 0;
        return scanned;
      }
      if (typeof k !== 'string' || k.length !== 1) { run = 0; return false; }
      run = fast ? run + 1 : 1;
      if (run >= min) scanned = true;
      return false;
    },
    /** a scan was seen since the last reset */
    get scanned() { return scanned; },
    reset() { run = 0; last = -Infinity; scanned = false; },
  };
}

/**
 * Booking in onto a place with a maximum quantity (reserve store, see the server's
 * domain::reserve::split): { home, reserve } – the place is filled up to `max`, the rest
 * goes into the reserve. Without a maximum (null) everything goes onto the place.
 */
export function splitAmount(stock, max, n) {
  const r = (x) => Math.round(x * 1000) / 1000;
  if (!(n > 0)) return { home: n, reserve: 0 };
  if (max === null || max === undefined || !Number.isFinite(Number(max)) || Number(max) < 0) return { home: n, reserve: 0 };
  const room = Math.max(0, Number(max) - Math.max(0, Number(stock) || 0));
  const home = r(Math.min(n, room));
  return { home, reserve: r(n - home) };
}
