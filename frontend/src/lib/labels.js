// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Units of label printing. The labels themselves are drawn by the server
// (src/domain/render.rs), for the preview as for printing.

export const mm = (dots, dpi) => (dots * 25.4) / dpi;
export const dots = (mm_, dpi) => Math.round((mm_ * dpi) / 25.4);

/**
 * What a warning of the preview means for the dialog: the locale key of its text
 * and whether it blocks printing. A box or project label too low for its QR code is
 * printed without the code (the server leaves it out): only a hint; so is a reserve label, also
 * one whose rows or hint had to be shortened or left out. A Kanban card too small for its barcode
 * is not printed. null: no warning.
 */
export function previewWarning(kind, warnung) {
  if (!warnung) return null;
  if (kind === 'reserve' && /Zeilen/.test(warnung)) return { key: /QR/.test(warnung) ? 'print.reserve_small' : 'print.text_cut', blocks: false };
  if (kind === 'kiste' || kind === 'projekt' || kind === 'reserve') return { key: 'print.qr_too_small', blocks: false };
  return { key: 'kanban.too_small', blocks: true };
}
