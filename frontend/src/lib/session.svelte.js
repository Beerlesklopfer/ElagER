// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Per-browser settings: acting user, language, API token, path to EleLa.ini
// (used in the AI setup snippet; empty = the server's own EleLa.ini).
const stored = JSON.parse(localStorage.getItem('elager.session') || '{}');

function detectLang() {
  const supported = ['en', 'de', 'fr', 'es', 'pt'];
  const nav = (navigator.language || 'en').slice(0, 2).toLowerCase();
  return supported.includes(nav) ? nav : 'en';
}

export const session = $state({
  user: stored.user || '',
  lang: stored.lang || detectLang(),
  token: stored.token || '',
  ini: stored.ini || '',
  exe: stored.exe || '',
  // the AI may steer this browser (remote control over the WebSocket)
  remote: stored.remote !== false,
  // Claude Code scope for `claude mcp add`: local (this folder), user (all), project (.mcp.json)
  scope: ['local', 'user', 'project'].includes(stored.scope) ? stored.scope : 'local',
});

export function saveSession() {
  localStorage.setItem('elager.session', JSON.stringify(session));
  document.documentElement.lang = session.lang;
}
