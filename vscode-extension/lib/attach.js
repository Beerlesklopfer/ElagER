// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

// Whether Claude Code will take the pictures for the chat.
//
// claude-vscode.addToChat only accepts file:// and vscode-remote:// URIs (and refuses
// some characters in the path), without throwing. The extension's globalStorageUri is a
// vscode-userdata: URI in desktop VS Code, so the pictures saved there were refused;
// they are handed over as file: URIs now.

/**
 * @typedef {{ scheme: string, fsPath: string }} UriLike
 */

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

module.exports = { mentionUri, mentionProblem, isPicture, staleFiles };
