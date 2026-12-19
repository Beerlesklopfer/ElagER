// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Goods receipt assistant (components/GoodsReceipt.svelte): pure helpers. The server
// lists a delivery's open lines with suggested places (src/domain/delivery.rs); booking
// goes through POST /api/orders/{id}/receive (weighted price, reserve split).

/**
 * How a quantity in packs compares with what is open: 'invalid' (no positive number),
 * 'partial' (less: the line stays open as partial delivery), 'full', 'over' (more than
 * ordered: booked only after the user confirms).
 */
export function qtyState(packs, open) {
  if (packs == null || !Number.isFinite(packs) || packs <= 0) return 'invalid';
  const eps = 1e-9;
  if (packs + eps < open) return 'partial';
  if (packs > open + eps) return 'over';
  return 'full';
}

/** Pieces of `packs` packs of `packSize` (rounded to thousandths). */
export const pieces = (packs, packSize) => Math.round((packs ?? 0) * (packSize > 0 ? packSize : 1) * 1000) / 1000;

/**
 * Packs from a quantity printed on a bag label (pieces): a whole number of packs, else
 * null (the user types it).
 */
export function packsFromLabel(labelPieces, packSize) {
  const size = packSize > 0 ? packSize : 1;
  if (!(labelPieces > 0)) return null;
  const n = labelPieces / size;
  return Math.abs(n - Math.round(n)) < 1e-9 ? Math.round(n) : null;
}

/**
 * The target a booking goes to: a suggestion ({place_id} or {box_id, compartment}) or
 * the user's own choice ({ box_id, compartment }). Returns the fields of the receive body
 * or null when no place is chosen.
 */
export function targetFields(target) {
  if (!target) return null;
  if (target.place_id) return { bauteilkiste_id: target.place_id };
  const box = Number(target.box_id);
  if (!box) return null;
  const fach = String(target.compartment ?? '').trim();
  return fach ? { kiste_id: box, lagernr: fach } : { kiste_id: box };
}

/** The place fills up beyond its maximum with `add` pieces: the rest could go into the reserve store. */
export function overMax(target, add) {
  if (!target?.place_id || target.max == null || !(target.max > 0)) return false;
  return (target.stock ?? 0) + add > target.max + 1e-9;
}

/**
 * The body of POST /orders/{id}/receive: packs, target and, when wanted, the split into
 * the reserve store (a reserve box only when the place has no reserve place yet).
 */
export function receiveBody(packs, target, split = null) {
  const body = { menge: packs, ...targetFields(target) };
  if (split?.on) {
    body.split_reserve = true;
    if (split.box_id && !target?.has_reserve) body.split = { reserve_kiste_id: Number(split.box_id) };
  }
  return body;
}

/** Same place? (a suggestion and a choice in the box grid) */
export const samePlace = (a, b) =>
  !!a && !!b && (a.place_id && b.place_id ? a.place_id === b.place_id
    : !a.place_id && !b.place_id && Number(a.box_id) === Number(b.box_id) && String(a.compartment ?? '').trim() === String(b.compartment ?? '').trim());

/**
 * The line to show next: the first of `matched` not done yet, else the first receivable
 * line after `current` (wrapping) that is not done, else null.
 */
export function nextLine(lines, done, current = null, matched = []) {
  const open = (l) => l.receivable && !done.has(l.id);
  for (const id of matched) {
    const l = lines.find((x) => x.id === id);
    if (l && open(l)) return l;
  }
  const i = lines.findIndex((l) => l.id === current);
  const order = i < 0 ? lines : [...lines.slice(i + 1), ...lines.slice(0, i + 1)];
  return order.find(open) ?? null;
}

/**
 * The summary at the end: what was booked where (in booking order, `booked` entries
 * { id, status, … } as the receive answered), and the lines still open: not booked, or
 * booked only in part (the last booking of a line decides; 3 = stored).
 */
export function summary(lines, booked) {
  const last = new Map(booked.map((b) => [b.id, b.status]));
  return { done: booked, open: lines.filter((l) => last.get(l.id) !== 3) };
}
