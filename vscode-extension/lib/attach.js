// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

// Where the pictures for the Claude chat go and whether Claude Code will take them.
//
// claude-vscode.addToChat only accepts file:// and vscode-remote:// URIs (and refuses
// some characters in the path), without throwing. The extension's globalStorageUri is a
// vscode-userdata: URI in desktop VS Code, so pictures from there were refused; they
// are mentioned as file: URIs now. With a workspace folder they go into a dedicated,
// git-ignored folder there (short relative mention), else into the global storage.

/** folder at the root of the workspace folder */
const ATTACH_DIR = '.elager-kamera';
/** written into ATTACH_DIR so git ignores the folder without touching the user's .gitignore */
const ATTACH_GITIGNORE = '# Kamerabilder der Erweiterung ElageR Kamera (werden rotiert)\n*\n';

/**
 * @typedef {{ scheme: string, fsPath: string }} UriLike
 */

/**
 * A workspace folder Claude Code counts as workspace: scheme file, or vscode-remote in
 * a remote window (same rule as Claude Code itself).
 * @param {UriLike} uri
 * @param {string|undefined} remoteName vscode.env.remoteName
 */
function isLocalFolder(uri, remoteName) {
  return uri.scheme === 'file' || (uri.scheme === 'vscode-remote' && remoteName !== undefined);
}

/**
 * The folder for the pictures: <first usable workspace folder>/.elager-kamera, else
 * <global storage>/snapshots.
 * @template {UriLike} U
 * @param {ReadonlyArray<{ uri: U }>|undefined} folders workspace folders (vscode.workspace.workspaceFolders)
 * @param {U} storage global storage of the extension
 * @param {(base: U, ...parts: string[]) => U} join vscode.Uri.joinPath
 * @param {string|undefined} remoteName vscode.env.remoteName
 * @returns {{ dir: U, inWorkspace: boolean }}
 */
function attachLocation(folders, storage, join, remoteName) {
  const folder = (folders || []).find((f) => isLocalFolder(f.uri, remoteName));
  if (folder) return { dir: join(folder.uri, ATTACH_DIR), inWorkspace: true };
  return { dir: storageDir(storage, join), inWorkspace: false };
}

/**
 * @template U
 * @param {U} storage
 * @param {(base: U, ...parts: string[]) => U} join
 */
function storageDir(storage, join) {
  return join(storage, 'snapshots');
}

/**
 * Saves into `primary.dir`; if that fails inside the workspace, into `fallback`
 * instead. The error of the first try is returned so the user can be told.
 * @template U, R
 * @param {{ dir: U, inWorkspace: boolean }} primary
 * @param {U} fallback
 * @param {(dir: U, inWorkspace: boolean) => Promise<R>} save
 * @returns {Promise<{ files: R, inWorkspace: boolean, fallbackError?: Error }>}
 */
async function saveWithFallback(primary, fallback, save) {
  try {
    return { files: await save(primary.dir, primary.inWorkspace), inWorkspace: primary.inWorkspace };
  } catch (e) {
    if (!primary.inWorkspace) throw e;
    const files = await save(fallback, false);
    return { files, inWorkspace: false, fallbackError: /** @type {Error} */ (e) };
  }
}

/**
 * The URI to hand to Claude Code: vscode-userdata: (where globalStorageUri points in
 * desktop VS Code) is a file on the disk of the extension host, so it becomes a file: URI.
 * @template {UriLike} U
 * @param {U} uri
 * @param {(fsPath: string) => U} fileUri vscode.Uri.file
 * @returns {U}
 */
function mentionUri(uri, fileUri) {
  return uri.scheme === 'vscode-userdata' ? fileUri(uri.fsPath) : uri;
}

/**
 * Why Claude Code would refuse to mention (@file) this file, or null if it takes it. Mirrors the
 * checks of claude-vscode.addToChat (Claude Code 2.1.346), a bit stricter: it looks at
 * the absolute path, Claude Code only at the part below the workspace folder.
 * @param {UriLike} uri
 * @returns {string|null} German reason
 */
function mentionProblem(uri) {
  if (uri.scheme !== 'file' && uri.scheme !== 'vscode-remote') return `Schema „${uri.scheme}:“ wird nicht angenommen`;
  const p = uri.fsPath;
  if (p.includes('#')) return 'Pfad enthält „#“';
  if (p.includes('"')) return 'Pfad enthält ein Anführungszeichen';
  if (/[\s。、？！]@/.test(p) || /@terminal:|@browser(?=[:\s/\\]|$)/.test(p)) return 'Pfad enthält „ @“';
  const parts = p.split(/[\\/]/).filter(Boolean);
  if (parts.some((s) => /^\s|\s$/.test(s))) return 'Pfad enthält Leerzeichen am Anfang oder Ende eines Namens';
  if (parts.includes('~')) return 'Pfad enthält einen Ordner „~“';
  return null;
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

module.exports = {
  ATTACH_DIR,
  ATTACH_GITIGNORE,
  isLocalFolder,
  attachLocation,
  storageDir,
  saveWithFallback,
  mentionUri,
  mentionProblem,
  isPicture,
  staleFiles,
};
