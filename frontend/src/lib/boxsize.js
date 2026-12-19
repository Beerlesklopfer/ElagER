// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// EleLa has only the free-text field kiste.Groesse. ElagER keeps the drawer layout and
// the outer front size in it, readable for EleLa users too:
//   "5x10 Einschübe, 230x420 mm"  →  5 columns × 10 rows, front 230 mm wide × 420 mm high.
// Everything else in the text is kept as it is.

const DIMS = /(?<![\d.,]|[x×*]\s*)(\d+(?:[.,]\d+)?)\s*[x×*]\s*(\d+(?:[.,]\d+)?)(?!\s*[x×*]\s*\d)\s*mm\b/i;
// A bare "C x R": no decimals, no third dimension, no unit.
export const GRID = /(?<!\d|\d[.,]|[x×*]\s*)(\d+)\s*[x×*]\s*(\d+)(?!\d|[.,]\d|\s*[x×*]\s*\d|\s*(?:mm|cm|m)\b)/i;

const num = (s) => Number(String(s).replace(',', '.'));

/** Splits Groesse into { cols, rows, w, h, text }; missing parts are null / ''. */
export function parseSize(s) {
  let rest = String(s ?? '');
  let w = null, h = null, cols = null, rows = null;
  const d = DIMS.exec(rest);
  if (d) { w = num(d[1]); h = num(d[2]); rest = rest.slice(0, d.index) + rest.slice(d.index + d[0].length); }
  const g = GRID.exec(rest);
  if (g) {
    cols = Number(g[1]); rows = Number(g[2]);
    rest = rest.slice(0, g.index) + rest.slice(g.index + g[0].length);
  }
  const text = rest.replace(/\s*,(\s*,)+\s*/g, ', ').replace(/^[\s,]+|[\s,]+$/g, '').replace(/\s{2,}/g, ' ');
  return { cols, rows, w, h, text };
}

const fmt = (x) => String(x).replace('.', ',');

/** Builds Groesse back from its parts: "5x10 Einschübe, 230x420 mm". */
export function formatSize({ cols, rows, w, h, text }) {
  const head = [cols > 0 && rows > 0 ? `${cols}x${rows}` : '', (text ?? '').trim()].filter(Boolean).join(' ');
  const dims = w > 0 && h > 0 ? `${fmt(w)}x${fmt(h)} mm` : '';
  return [head, dims].filter(Boolean).join(', ');
}
