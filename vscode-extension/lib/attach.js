// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

// Where the pictures for the Claude chat go. Claude Code only accepts mentions (@file)
// inside the open workspace, so with a workspace folder they go into a dedicated,
// git-ignored folder there; without one they stay in the extension's global storage.

/** folder at the root of the first workspace folder */
const ATTACH_DIR = '.elager-kamera';
/** written into ATTACH_DIR so git ignores the folder without touching the user's .gitignore */
const ATTACH_GITIGNORE = '# Kamerabilder der Erweiterung ElageR Kamera (werden rotiert)\n*\n';

/**
 * @template U
 * @param {ReadonlyArray<{ uri: U }>|undefined} folders workspace folders (vscode.workspace.workspaceFolders)
 * @param {U} storage global storage of the extension
 * @param {(base: U, ...parts: string[]) => U} join vscode.Uri.joinPath
 * @returns {{ dir: U, inWorkspace: boolean }}
 */
function attachLocation(folders, storage, join) {
  const root = folders?.[0]?.uri;
  if (root) return { dir: join(root, ATTACH_DIR), inWorkspace: true };
  return { dir: join(storage, 'snapshots'), inWorkspace: false };
}

/** Only pictures are rotated (never the .gitignore or anything else in the folder). @param {string} name */
function isPicture(name) {
  return /\.(png|jpg)$/.test(name);
}

/**
 * The pictures to delete so that only the newest `keep` remain (by modification time);
 * the pictures just written (`fresh`) are never deleted.
 * @template T
 * @param {Array<{ key: string, mtime: number, item: T }>} files
 * @param {number} keep
 * @param {ReadonlyArray<string>} fresh keys of the pictures just written
 * @returns {T[]}
 */
function staleFiles(files, keep, fresh) {
  return [...files]
    .sort((a, b) => b.mtime - a.mtime)
    .slice(keep)
    .filter((f) => !fresh.includes(f.key))
    .map((f) => f.item);
}

module.exports = { ATTACH_DIR, ATTACH_GITIGNORE, attachLocation, isPicture, staleFiles };
