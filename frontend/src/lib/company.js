// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Checks of the company settings (Einstellungen → Betrieb) as the server does
// them (domain::sales_company), so the form can point at a field before saving.
// Each returns null (fine) or a key of the locales ('company.err_*').

const IBAN_LEN = {
  AD: 24, GI: 23, VA: 22, AT: 20, BE: 16, BG: 22, CH: 21, CY: 28, CZ: 24, DE: 22, DK: 18, EE: 20, ES: 24, FI: 18, FR: 27, GB: 22, GR: 27, HR: 21,
  HU: 28, IE: 22, IS: 26, IT: 27, LI: 21, LT: 20, LU: 20, LV: 21, MC: 27, MT: 31, NL: 18, NO: 15, PL: 28, PT: 25, RO: 24,
  SE: 24, SI: 19, SK: 24, SM: 27,
};

export const compact = (s) => (s ?? '').replace(/\s+/g, '').toUpperCase();

export function ibanError(s) {
  const iban = compact(s);
  if (!iban) return 'company.err_iban_missing';
  if (!/^[A-Z]{2}[0-9]{2}[A-Z0-9]{11,30}$/.test(iban)) return 'company.err_iban_format';
  const n = IBAN_LEN[iban.slice(0, 2)];
  if (n && iban.length !== n) return 'company.err_iban_length';
  let rem = 0;
  for (const c of iban.slice(4) + iban.slice(0, 4)) {
    const v = parseInt(c, 36);
    rem = v >= 10 ? (rem * 100 + v) % 97 : (rem * 10 + v) % 97;
  }
  return rem === 1 ? null : 'company.err_iban_checksum';
}

export function bicError(s) {
  const b = compact(s);
  if (!b) return null;
  return /^[A-Z]{6}[A-Z0-9]{2}([A-Z0-9]{3})?$/.test(b) ? null : 'company.err_bic';
}

const EU = ['AT', 'BE', 'BG', 'CY', 'CZ', 'DE', 'DK', 'EE', 'EL', 'ES', 'FI', 'FR', 'HR', 'HU', 'IE', 'IT', 'LT', 'LU', 'LV', 'MT', 'NL', 'PL', 'PT', 'RO', 'SE', 'SI', 'SK', 'XI'];

/** `foreignOk` (addresses): a number outside the EU is left to the server (warning). */
export function vatIdError(s, foreignOk = false) {
  const v = (s ?? '').replace(/[\s.-]/g, '').toUpperCase();
  if (!v) return null;
  if (v.startsWith('DE')) {
    if (!/^DE[0-9]{9}$/.test(v)) return 'company.err_vat_de';
    // ISO 7064 MOD 11,10; other countries' check digits: the server (/api/validate)
    let p = 10;
    for (const c of v.slice(2, 10)) {
      let s = (Number(c) + p) % 10;
      if (s === 0) s = 10;
      p = (2 * s) % 11;
    }
    return (11 - p) % 10 === Number(v[10]) ? null : 'company.err_vat_check';
  }
  if (!EU.includes(v.slice(0, 2))) return foreignOk && /^[A-Z0-9]{4,25}$/.test(v) ? null : 'company.err_vat';
  return /^[A-Z0-9]{2,13}$/.test(v.slice(2)) ? null : 'company.err_vat';
}

export function taxNumberError(s) {
  const t = (s ?? '').trim();
  if (!t) return null;
  const digits = (t.match(/[0-9]/g) ?? []).length;
  return /^[0-9/ -]+$/.test(t) && digits >= 10 && digits <= 13 ? null : 'company.err_tax_number';
}

/** IBAN in groups of four for display. */
export const groupIban = (s) => compact(s).replace(/(.{4})/g, '$1 ').trim();
