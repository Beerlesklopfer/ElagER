// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Einstellungen → Kontenrahmen (J7): filtering the accounts of a chart in the
// browser (the list of one chart is loaded once) and the rules the server
// checks again (delete only own accounts without bookings or mapping).

/** Empty filter: every account. */
export const emptyFilter = () => ({ q: '', typ: '', klasse: '', zeile: '', herkunft: '', bebucht: '', aktiv: '', pruefen: '' });

const yes = (v, want) => want === '' || (want === 'ja') === !!v;

/**
 * Accounts matching filter `f`: q (number prefix or part of the designation,
 * case ignored), typ ('-' = none), klasse, zeile (EÜR line, '-' = none),
 * herkunft (origin), bebucht/aktiv/pruefen ('ja', 'nein' or '' for all).
 */
export function filterAccounts(list, f) {
  const q = (f.q ?? '').trim().toLowerCase();
  return (list ?? []).filter((a) => {
    if (q && !(a.konto.startsWith(q) || (a.bezeichnung ?? '').toLowerCase().includes(q))) return false;
    if (f.typ === '-' ? a.typ : f.typ && a.typ !== f.typ) return false;
    if (f.klasse !== '' && f.klasse != null && String(a.klasse ?? '') !== String(f.klasse)) return false;
    if (f.zeile === '-' ? a.euer_zeile : f.zeile && a.euer_zeile !== f.zeile) return false;
    if (f.herkunft && (a.quelle ?? '') !== f.herkunft) return false;
    return yes(a.bebucht, f.bebucht ?? '') && yes(a.aktiv, f.aktiv ?? '') && yes(a.stb_pruefen, f.pruefen ?? '');
  });
}

/** The distinct non-empty values of `key`, sorted. */
export function distinct(list, key) {
  return [...new Set((list ?? []).map((a) => a[key]).filter((v) => v !== null && v !== undefined && v !== ''))].sort((a, b) => String(a).localeCompare(String(b), 'de'));
}

/** Only an own account without bookings, mapping (and asset – the server checks) can be deleted. */
export function deletable(a) {
  return !!a && !a.vorlage && !a.bebucht && !(a.buchungsfaelle?.length);
}

/** The changes of an edit form against the account: only what differs (null clears). */
export function changes(a, form) {
  const out = {};
  const norm = (v) => ((v ?? '').toString().trim() === '' ? null : v.toString().trim());
  if (norm(form.bezeichnung) !== norm(a.bezeichnung)) out.bezeichnung = (form.bezeichnung ?? '').trim();
  if (norm(form.typ) !== norm(a.typ)) out.typ = norm(form.typ);
  if (norm(form.euer_zeile) !== norm(a.euer_zeile)) out.euer_zeile = norm(form.euer_zeile);
  if (!!form.stb_pruefen !== !!a.stb_pruefen) out.stb_pruefen = !!form.stb_pruefen;
  if (!!form.aktiv !== !!a.aktiv) out.aktiv = !!form.aktiv;
  return out;
}
