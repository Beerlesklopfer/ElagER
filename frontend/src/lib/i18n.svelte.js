// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// i18n: English is the default and the fallback for missing keys.
import { session } from './session.svelte.js';
import en from '../locales/en.js';
import de from '../locales/de.js';
import fr from '../locales/fr.js';
import es from '../locales/es.js';
import pt from '../locales/pt.js';

export const languages = [
  { code: 'en', name: 'English' },
  { code: 'de', name: 'Deutsch' },
  { code: 'fr', name: 'Français' },
  { code: 'es', name: 'Español' },
  { code: 'pt', name: 'Português' },
];

const dicts = { en, de, fr, es, pt };

/** Translate `key`; `{name}` placeholders are filled from `params`. */
export function t(key, params) {
  const s = dicts[session.lang]?.[key] ?? en[key] ?? key;
  if (!params) return s;
  return s.replace(/\{(\w+)\}/g, (_, k) => (params[k] ?? ''));
}

/** Label of a numeric EleLa code list (from /api/codes), translated. */
export function codeText(list, code) {
  if (code === null || code === undefined) return '';
  return t(`code.${list}.${code}`);
}
