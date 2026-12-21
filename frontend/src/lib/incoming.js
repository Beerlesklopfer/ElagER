// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Incoming documents (J2): the form of a document and back to the fields the
// server takes (PUT/POST /api/sales/incoming). Amounts travel as decimal strings.
import { decShow, lineNet } from './sales.js';

/** The expense cases a document may book (keys of the account mapping). */
export const EXPENSE_CASES = ['wareneingang', 'werkzeug', 'gwg', 'buerobedarf', 'porto', 'software', 'fremdleistung', 'nebenkosten_geldverkehr'];

/** Booking case of a fixed asset (v47): the release books the asset account, no expense; "AfA buchen" depreciates it. */
export const ASSET_CASE = 'anlage';

/** The cases a document may book: the expense cases and the fixed asset. */
export const DOC_CASES = [...EXPENSE_CASES, ASSET_CASE];

/** The depreciation methods of a fixed asset (only one for now: digital asset, useful life one year). */
export const AFA_METHODS = ['digital_1j'];

/** Type code of a supplier's credit note (UNTDID 1001). */
export const CREDIT_NOTE = '381';

/** The amount fields: gross first, then net and VAT per rate. */
export const MONEY_FIELDS = ['brutto', 'netto_19', 'ust_19', 'netto_7', 'ust_7', 'netto_0'];

// lieferant_auftrag (v43): the supplier's order number the document names (WE/RE clearing)
const TEXT_FIELDS = ['fremd_belegnr', 'belegdatum', 'eingang_am', 'faellig', 'buchungsfall', 'text', 'zahlungsart', 'bezahlt_am', 'bemerkung', 'lieferant_auftrag'];
const SUPPLIER_FIELDS = ['lieferant_name', 'lieferant_anschrift', 'lieferant_ustidnr', 'lieferant_iban'];

/** The form of a document (or of a prefill): strings for the inputs. */
export function toForm(d = {}) {
  const f = { adr_id: d.adr_id ?? null, bestellung_id: d.bestellung_id ?? null, projekt_id: d.projekt_id ?? null };
  // type code: 381 is a supplier's credit note (with its original, `bezug_id`); the stored one is kept
  // unless changed (an e-invoice's code is fixed, the server refuses another)
  f.belegtyp = d.belegtyp ?? d.typ ?? '';
  f.belegtyp_alt = f.belegtyp;
  f.bezug_id = d.bezug_id ?? null;
  for (const k of [...TEXT_FIELDS, ...SUPPLIER_FIELDS]) f[k] = d[k] ?? '';
  for (const k of MONEY_FIELDS) f[k] = decShow(d[k]);
  return f;
}

/**
 * The fields for the server from form `f`; `dec` turns an input into a decimal
 * string (null when it is none). Null: an amount is not a number. With an
 * address the supplier data come from it (the server fills them in).
 */
export function fromForm(f, dec) {
  const out = { adr_id: f.adr_id ?? null };
  for (const k of TEXT_FIELDS) out[k] = String(f[k] ?? '').trim() || null;
  for (const k of MONEY_FIELDS) {
    const s = String(f[k] ?? '').trim();
    if (!s) { out[k] = null; continue; }
    const v = dec(s);
    if (v === null || v.startsWith('-')) return null;
    out[k] = v;
  }
  if (!out.zahlungsart) out.bezahlt_am = null;
  if (!f.adr_id) for (const k of SUPPLIER_FIELDS) out[k] = String(f[k] ?? '').trim() || null;
  if (f.bestellung_id) out.bestellung_id = f.bestellung_id;
  if (f.projekt_id) out.projekt_id = f.projekt_id;
  const typ = String(f.belegtyp ?? '');
  if (typ === CREDIT_NOTE || typ !== String(f.belegtyp_alt ?? '')) out.belegtyp = typ || null;
  out.bezug_id = typ === CREDIT_NOTE ? f.bezug_id ?? null : null;
  return out;
}

const cents = (s) => {
  const [i, d = ''] = s.split('.');
  return Number(i) * 100 + Number((d + '00').slice(0, 2));
};

/** Net and VAT per rate add up to the gross amount (or none is given). */
export function amountsOk(f, dec) {
  const parts = MONEY_FIELDS.slice(1).map((k) => String(f[k] ?? '').trim()).filter(Boolean);
  if (!parts.length) return true;
  const g = dec(String(f.brutto ?? '').trim());
  const vals = parts.map((p) => dec(p));
  if (g === null || vals.some((v) => v === null)) return false;
  return vals.reduce((s, v) => s + cents(v), 0) === cents(g);
}

/**
 * The lines of an own receipt or contribution (v37) for the server: decimal
 * strings, empty rows left out; `summe` in exact cents as "12.34". null when
 * a quantity or price is no number, a quantity is not positive or – for a
 * contribution (`deposit`) – a value is missing.
 */
export function ownLines(rows, dec, deposit = false) {
  const positionen = [];
  let total = 0;
  for (const r of rows) {
    const name = String(r.bezeichnung ?? '').trim();
    if (!name && !String(r.menge ?? '').trim() && !String(r.einzelpreis ?? '').trim()) continue;
    const menge = dec(String(r.menge ?? '').trim());
    const preis = dec(String(r.einzelpreis ?? '').trim());
    if (!name || menge === null || preis === null || menge.startsWith('-') || preis.startsWith('-') || Number(menge) === 0) return null;
    if (deposit && Number(preis) === 0) return null;
    const line = lineNet(menge, preis);
    if (line === null) return null;
    total += cents(line);
    const p = { bezeichnung: name, menge, einzelpreis: preis };
    if (r.bauteilvariante_id) p.bauteilvariante_id = r.bauteilvariante_id;
    if (deposit) {
      p.verkaeufer = String(r.verkaeufer ?? '').trim() || null;
      p.kaufdatum = r.kaufdatum || null;
      if (r.bewegung_id) p.bewegung_id = r.bewegung_id;
    }
    positionen.push(p);
  }
  return { positionen, summe: `${Math.trunc(total / 100)}.${String(total % 100).padStart(2, '0')}` };
}

/**
 * A proposal from a stock movement as an editable line. Value, seller and
 * purchase date come from the user: the date of the movement is when it was
 * booked into stock, not when it was bought (`lager_datum`, shown as a hint).
 */
export function suggestionLine(s) {
  return {
    bezeichnung: s.bezeichnung ?? '', menge: String(s.menge ?? '1'), einzelpreis: s.epreis != null ? String(s.epreis).replace('.', ',') : '',
    bauteilvariante_id: s.bauteilvariante_id ?? null, verkaeufer: '', kaufdatum: '', lager_datum: s.datum ?? '', bewegung_id: s.bewegung_id,
  };
}

/** Status of a prepayment (Vorkasse, v49): derived by the server from its bookings. */
export const PREPAY_STATES = ['offen', 'teilweise', 'verrechnet', 'storniert'];

/**
 * The body of POST /api/sales/prepayments from reference `ref` (order line, purchase
 * order, document or supplier) and form `f` (am, betrag, konto, bankkonto_id, gebuehr,
 * text, auftrag, anlage); `dec` turns an input into a decimal string. Null: an amount is not a
 * positive number. The order number of the form is sent only without another reference.
 */
export function prepaymentBody(ref, f, dec) {
  const r = ref ?? {};
  const betrag = dec(String(f.betrag ?? '').trim());
  if (betrag === null || !(Number(betrag) > 0)) return null;
  const fee = String(f.gebuehr ?? '').trim();
  const gebuehr = fee && (f.konto === 'bank' || f.konto === 'paypal') ? dec(fee) : null;
  if (fee && (f.konto === 'bank' || f.konto === 'paypal') && (gebuehr === null || gebuehr.startsWith('-'))) return null;
  const out = { am: f.am || null, betrag, konto: f.konto || 'bank', gebuehr, text: String(f.text ?? '').trim() || null };
  if (out.konto === 'bank' && f.bankkonto_id) out.bankkonto_id = Number(f.bankkonto_id);
  // paid for a fixed asset: no expense in the EÜR (fixed once booked)
  if (f.anlage) out.anlage = true;
  for (const k of ['adr_id', 'bestellung_id', 'bestellen_id', 'eingangsbeleg_id']) if (r[k]) out[k] = r[k];
  const auftrag = String(f.auftrag ?? r.lieferant_auftrag ?? '').trim();
  if (auftrag && !r.bestellen_id && !r.bestellung_id && !r.eingangsbeleg_id) out.lieferant_auftrag = auftrag;
  return out;
}

/**
 * The prepayments a release may use (Vorkasse, v49): those of the plan `v`
 * (`anzahlungen`, checked) and the supplier's further open ones (`weitere`), each once;
 * `offen` is what is open on it before the release.
 */
export function prepaymentChoices(v) {
  const out = [];
  for (const p of [...(v?.anzahlungen ?? []), ...(v?.weitere ?? [])]) {
    if (!out.some((x) => x.id === p.id)) out.push({ ...p, gewaehlt: (v?.anzahlungen ?? []).some((a) => a.id === p.id) });
  }
  return out;
}

/** The query value of `anzahlungen` (comma list; an empty choice is sent as "" = none). */
export function prepaymentQuery(ids) {
  return ids == null ? '' : `&anzahlungen=${ids.join(',')}`;
}
