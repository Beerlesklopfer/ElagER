// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Quote a path for a command line the user pastes into a shell.
// Plain paths stay bare. Windows paths (drive letter or backslash) get double quotes,
// which cmd, PowerShell and bash all accept. Everything else gets POSIX single quotes,
// so $, `, &, ; and the like are never interpreted.
export function shellQuote(p) {
  if (/^[A-Za-z0-9_./:@%+=,-]+$/.test(p)) return p;
  if (/^[A-Za-z]:[\\/]/.test(p) || p.includes('\\')) return `"${p.replace(/"/g, '')}"`;
  return `'${p.replace(/'/g, `'\\''`)}'`;
}
