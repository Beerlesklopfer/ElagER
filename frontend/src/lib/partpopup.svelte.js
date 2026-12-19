// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Part popup over any page: links to a part open it in place instead of switching to Parts.
import { mayClosePopup } from './router.svelte.js';

// trail: where the part was opened from, shown as a path above it ([{ label, onclick? }, …]).
export const partPopup = $state({ id: null, onchange: null, trail: [] });

/** Open part `id` over the current page; `onchange` runs after edits there (to reload the page). */
export function openPart(id, onchange = null, trail = []) {
  partPopup.onchange = onchange;
  partPopup.trail = trail;
  partPopup.id = Number(id);
}

/** Close it, unless the user keeps unsaved changes in it (only its own are asked about). */
export function closePart() {
  if (partPopup.id && mayClosePopup(() => (partPopup.id = null))) partPopup.id = null;
}

/** onclick for an <a href="#/parts/…">: plain left click opens the popup, ctrl/middle click keeps the link. */
export const partClick = (id, onchange = null, trail = []) => (e) => {
  if (e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
  e.preventDefault();
  openPart(id, onchange, trail);
};
