// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// node --test: warnings of the label preview (LabelPrint.svelte).
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { previewWarning } from './labels.js';

test('a QR code too large for the label is only a hint, a too small Kanban card blocks', () => {
  assert.equal(previewWarning('projekt', null), null);
  assert.equal(previewWarning('kiste', ''), null);
  assert.deepEqual(previewWarning('projekt', 'Etikett zu niedrig'), { key: 'print.qr_too_small', blocks: false });
  assert.deepEqual(previewWarning('kiste', 'Etikett zu niedrig'), { key: 'print.qr_too_small', blocks: false });
  assert.deepEqual(previewWarning('kanban', 'Karte zu klein'), { key: 'kanban.too_small', blocks: true });
  assert.deepEqual(previewWarning('reserve', 'Das Etikett ist für den QR-Code zu niedrig'), { key: 'print.qr_too_small', blocks: false });
  assert.deepEqual(previewWarning('reserve', 'Das Etikett ist für alle Zeilen zu klein'), { key: 'print.text_cut', blocks: false });
  assert.deepEqual(previewWarning('reserve', 'Das Etikett ist für den QR-Code und alle Zeilen zu niedrig'), { key: 'print.reserve_small', blocks: false });
});
