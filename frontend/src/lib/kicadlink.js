// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// "In KiCad öffnen" in server mode: the per-browser choice "do not show the dialog
// again" (localStorage, like the other per-browser settings) and the texts the
// dialog builds. Pure functions (the storage is passed in for the tests).

/** localStorage key of "Nicht wieder anzeigen" ('1' = skip the dialog). */
export const SKIP_KEY = 'elager.kicadlink.skip';

function storage(store) {
  if (store) return store;
  try { return globalThis.localStorage ?? null; } catch { return null; }
}

/** The dialog is switched off in this browser. */
export function dialogSkipped(store) {
  try { return storage(store)?.getItem(SKIP_KEY) === '1'; } catch { return false; }
}

/** Switches the dialog off (true) or on again (false) for this browser. */
export function setDialogSkipped(on, store) {
  const s = storage(store);
  try { if (on) s?.setItem(SKIP_KEY, '1'); else s?.removeItem(SKIP_KEY); } catch { /* private mode */ }
}

/**
 * The dialog stays closed: switched off, and the link really went to elager-cli
 * (only over HTTPS does the page hand it over; without a link the dialog is the
 * only way to the address and the hint).
 */
export function skipDialog(skipped, https, link) {
  return !!(skipped && https && link);
}

/** The link names a project (`project=<id>`): elager-cli fetches it with git; without, it falls back to WebDAV. */
export function linkNamesProject(link) {
  return /[?&]project=\d+(&|$)/.test(link || '');
}

/** The commands that set up elager-cli on a workstation for the server at `origin`. */
export function setupCommands(origin) {
  return [`elager-cli login --server ${origin}`, 'elager-cli register-url', 'elager-cli autostart on'];
}

/**
 * The command to open the link by hand. POSIX shells get single quotes; on
 * Windows (`windows`) double quotes, so cmd.exe and PowerShell do not split at `&`
 * (a `"` cannot appear in the link: it is percent-encoded).
 */
export function openCommand(link, windows = false) {
  const l = String(link);
  if (windows) return `elager-cli open-url "${l.replace(/"/g, '%22')}"`;
  return `elager-cli open-url '${l.replace(/'/g, "'\\''")}'`;
}

/** This browser runs on Windows (for [`openCommand`]). */
export function onWindows(nav = globalThis.navigator) {
  const p = nav?.userAgentData?.platform || nav?.platform || nav?.userAgent || '';
  return /win/i.test(p) && !/darwin/i.test(p);
}
