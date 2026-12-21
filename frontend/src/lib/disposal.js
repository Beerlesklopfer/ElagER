// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Disposal of a fixed asset (Anlagenabgang, v51): the body of the preview and of
// the booking (`/sales/assets/{id}/disposal[/preview]`) from the dialog form.

/** The kinds of a disposal, in the order of the dialog. */
export const DISPOSAL_KINDS = ['verkauf', 'verschrottung', 'verlust', 'entnahme'];

/** Kinds that take an amount: verkauf (proceeds) and entnahme (Teilwert, required). */
export const takesAmount = (art) => art === 'verkauf' || art === 'entnahme';
/** Kinds that receive money (proceeds, compensation) and so need a money account. */
export const takesMoney = (art, f = {}) => art === 'verkauf' || (art === 'verlust' && String(f.entschaedigung ?? '').trim() !== '');

/**
 * The JSON of `disposal::Input` from the form `f` ({ art, am, betrag, entschaedigung, entschaedigung_am,
 * konto, bankkonto_id, grund }); `dec` turns German input into a decimal string or null.
 * Returns null when an amount is unreadable or negative, or a required field is missing
 * (entnahme: Teilwert; verlust: reason).
 */
export function disposalBody(f, dec) {
  if (!f || !DISPOSAL_KINDS.includes(f.art)) return null;
  const amount = (v) => {
    const s = String(v ?? '').trim();
    if (!s) return { ok: true, v: null };
    const d = dec(s);
    return d === null || d.startsWith('-') ? { ok: false } : { ok: true, v: d };
  };
  const out = { art: f.art, am: f.am || null };
  const grund = String(f.grund ?? '').trim();
  if (grund) out.grund = grund;
  if (takesAmount(f.art)) {
    const b = amount(f.betrag);
    if (!b.ok || (f.art === 'entnahme' && b.v === null)) return null;
    out.betrag = b.v ?? '0';
  }
  if (f.art === 'verlust') {
    if (!grund) return null;
    const e = amount(f.entschaedigung);
    if (!e.ok) return null;
    if (e.v !== null) {
      out.entschaedigung = e.v;
      // booked on the day it was received (default the day of the disposal)
      if (f.entschaedigung_am && f.entschaedigung_am !== f.am) out.entschaedigung_am = f.entschaedigung_am;
    }
  }
  if (takesMoney(f.art, f)) {
    out.konto = f.konto || 'bank';
    if (out.konto === 'bank' && f.bankkonto_id) out.bankkonto_id = Number(f.bankkonto_id);
  }
  return out;
}

/** The multipart form of the booking: `felder` (body + confirm) and the optional file. */
export function disposalForm(body, file) {
  const fd = new FormData();
  fd.append('felder', JSON.stringify({ ...body, confirm: true }));
  if (file) fd.append('datei', file, file.name);
  return fd;
}

/** The disposals of an asset that are in force (not reversed), newest first. */
export const liveDisposals = (a) => (a?.abgaenge ?? []).filter((d) => !d.storno_am);
