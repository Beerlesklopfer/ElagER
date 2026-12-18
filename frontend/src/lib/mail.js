// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Pure helpers of the mail app (views/Mail.svelte): addresses, list sorting,
// keyboard shortcuts as in Evolution, download names. No DOM, no API.

/** One person of the server ({ name, email }) as text: "Name <email>" or the address. */
export function personText(p) {
  if (!p) return '';
  return p.name ? `${p.name} <${p.email}>` : p.email;
}

/** Display name of a person: the name, else the address. */
export const personName = (p) => (p ? p.name || p.email : '');

/** A list of persons as text, comma separated. */
export const personsText = (list) => (list ?? []).map(personText).join(', ');

/** An address for To/Cc/Bcc; a name with special characters is quoted. */
export function formatAddress(name, email) {
  const n = String(name ?? '').trim();
  if (!n) return email;
  const quoted = /[,;<>"@()[\]:\\]/.test(n) ? `"${n.replace(/(["\\])/g, '\\$1')}"` : n;
  return `${quoted} <${email}>`;
}

/**
 * The addresses of a To/Cc/Bcc field: split at commas and semicolons outside
 * quotes and angle brackets, empty entries dropped.
 */
export function splitAddresses(s) {
  const out = [];
  let cur = '';
  let quote = false;
  let angle = false;
  for (let i = 0; i < (s ?? '').length; i++) {
    const c = s[i];
    if (c === '\\' && quote) { cur += c + (s[i + 1] ?? ''); i++; continue; }
    if (c === '"') quote = !quote;
    else if (!quote && c === '<') angle = true;
    else if (!quote && c === '>') angle = false;
    if ((c === ',' || c === ';') && !quote && !angle) {
      if (cur.trim()) out.push(cur.trim());
      cur = '';
      continue;
    }
    cur += c;
  }
  if (cur.trim()) out.push(cur.trim());
  return out;
}

/** The entry being typed (after the last separator) and what comes before it. */
export function lastEntry(s) {
  const parts = splitAddresses(s);
  const open = !/[,;]\s*$/.test(s ?? '') && parts.length > 0;
  const token = open ? parts[parts.length - 1] : '';
  const head = open ? parts.slice(0, -1) : parts;
  return { head, token };
}

/** Replaces the entry being typed by `address` and leaves room for the next one. */
export function takeAddress(s, address) {
  const { head } = lastEntry(s);
  return [...head, address].join(', ') + ', ';
}

/** Sorts list items by datum, von or betreff; dir 1 ascending, -1 descending. */
export function sortMessages(list, key = 'datum', dir = -1) {
  const val = (m) => {
    if (key === 'datum') return m.datum ? Date.parse(m.datum) || 0 : 0;
    if (key === 'von') return personName(m.von).toLowerCase();
    if (key === 'betreff') return String(m.betreff ?? '').replace(/^((re|aw|wg|fwd?)\s*:\s*)+/i, '').toLowerCase();
    if (key === 'groesse') return m.groesse ?? 0;
    return 0;
  };
  return [...list].sort((a, b) => {
    const x = val(a);
    const y = val(b);
    if (x < y) return -dir;
    if (x > y) return dir;
    return (b.uid - a.uid) * (dir < 0 ? 1 : -1);
  });
}

/**
 * Action of a key press in the mail view (as in Evolution), or null:
 * Del delete, Ctrl+R reply, Ctrl+Shift+R reply all, Ctrl+F forward,
 * Ctrl+N new, Ctrl+Shift+F / "/" search field, Ctrl+K mark read/unread.
 */
export function shortcut(e) {
  const ctrl = e.ctrlKey || e.metaKey;
  const k = String(e.key ?? '').toLowerCase();
  if (!ctrl && !e.altKey && (e.key === 'Delete')) return e.shiftKey ? 'purge' : 'delete';
  if (!ctrl && !e.altKey && !e.shiftKey && e.key === '/') return 'search';
  if (!ctrl || e.altKey) return null;
  if (k === 'r') return e.shiftKey ? 'replyAll' : 'reply';
  if (k === 'f') return e.shiftKey ? 'search' : 'forward';
  if (k === 'n' && !e.shiftKey) return 'new';
  if (k === 'k' && !e.shiftKey) return 'toggleRead';
  return null;
}

/** File name from a Content-Disposition header (filename* first). */
export function dispositionName(h, fallback = 'download') {
  if (!h) return fallback;
  const star = /filename\*\s*=\s*(?:UTF-8|utf-8)''([^;]+)/.exec(h);
  if (star) {
    try { return decodeURIComponent(star[1].trim()); } catch { /* fall through */ }
  }
  const plain = /filename\s*=\s*"?([^";]+)"?/.exec(h);
  return plain ? plain[1].trim() : fallback;
}

/** Bytes as kB/MB text. */
export function sizeText(n) {
  const b = Number(n) || 0;
  if (b < 1024) return `${b} B`;
  if (b < 1024 * 1024) return `${Math.round(b / 1024)} kB`;
  return `${(b / 1024 / 1024).toFixed(1).replace('.0', '')} MB`;
}

/** Date of a list row: the time for today, else the date. */
export function listDate(iso, locale = 'de-DE', now = new Date()) {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const same = d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate();
  return same
    ? d.toLocaleTimeString(locale, { hour: '2-digit', minute: '2-digit' })
    : d.toLocaleDateString(locale, { day: '2-digit', month: '2-digit', year: d.getFullYear() === now.getFullYear() ? undefined : '2-digit' });
}

/** The folder of a special use (trash, sent …) in a folder list, or null. */
export const specialFolder = (folders, kind) => (folders ?? []).find((f) => f.special === kind) ?? null;

/** Total size (bytes) of base64 data once decoded. */
export const base64Size = (b64) => Math.floor((String(b64 ?? '').length * 3) / 4);

/** The signature block: the separator line „-- “ (with the space) and the text. */
export function signatureBlock(sig) {
  return sig && sig.trim() ? `-- \n${sig}` : '';
}

/**
 * The text of a new mail, reply or forward with the account's signature:
 * an empty text gets it after two blank lines; a reply or forward gets it
 * above the quoted original (the user writes on top). Never twice.
 */
export function withSignature(text, sig) {
  const block = signatureBlock(sig);
  const t = text ?? '';
  if (!block || t.includes(block)) return t;
  if (!t.trim()) return `\n\n${block}`;
  return `\n\n${block}\n\n${t.replace(/^\s+/, '')}`;
}

/** Swaps the signature of the old account for the new one's (account changed while writing). */
export function swapSignature(text, oldSig, newSig) {
  const oldBlock = signatureBlock(oldSig);
  const newBlock = signatureBlock(newSig);
  const t = text ?? '';
  if (oldBlock && t.includes(oldBlock)) return newBlock ? t.replace(oldBlock, newBlock) : t.replace(`\n\n${oldBlock}`, '').replace(oldBlock, '');
  return newBlock ? withSignature(t, newSig) : t;
}
