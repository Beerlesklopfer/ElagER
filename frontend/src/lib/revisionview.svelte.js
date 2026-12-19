// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// "Stornierte zeigen": cancelled revisions (status 4) are hidden by default.
// The choice is remembered per browser and shared by the revisions list and
// the version choice in the project header.
const KEY = 'elager.revisions.showCancelled';

function read() {
  try { return localStorage.getItem(KEY) === '1'; } catch { return false; }
}

export const revView = $state({ showCancelled: read() });

export function setShowCancelled(on) {
  revView.showCancelled = !!on;
  try { localStorage.setItem(KEY, on ? '1' : '0'); } catch { /* private mode */ }
}
