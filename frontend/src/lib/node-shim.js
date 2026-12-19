// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Node globals for the Gerber renderer (pcb-stackup streams via readable-stream).
// Imported right before it, so the rest of the GUI never sees these globals.
import process from 'process/browser.js';
import { Buffer } from 'buffer';

globalThis.process ??= process;
globalThis.Buffer ??= Buffer;
