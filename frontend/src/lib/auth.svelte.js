// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Login of this browser: who it is (GET /api/me), login and logout. A server
// with ElagER users answers 401 with `login: true`; without a token typed in
// the settings, the app then shows its login page instead of the pages.

import { session } from './session.svelte.js';

/** me: the answer of /api/me ({authenticated, via, user, rechte, login}); needLogin: show the login
 * page; checked: the first answer is in (until then the app shows nothing) */
export const auth = $state({ me: null, needLogin: false, checked: false });

/** All rights beyond reading (as the server names them). */
export const RIGHTS = ['bestand', 'teile', 'bestellungen', 'projekte', 'drucken', 'einstellungen', 'benutzer', 'mail'];

/** Logged in with an ElagER user (not the token, not this computer). */
export const loggedIn = () => auth.me?.via === 'session' && !!auth.me?.user;

/** Name of the logged-in user, or null. */
export const loginName = () => (loggedIn() ? auth.me.user.name : null);

/** May this browser use `right`? (this computer and the token may do everything) */
export function can(right) {
  return !!auth.me?.rechte?.includes(right);
}

async function post(path, body) {
  const res = await fetch(`/api${path}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body ?? {}),
  });
  let data = null;
  try { data = await res.json(); } catch { /* empty */ }
  if (!res.ok) {
    const err = new Error((data && data.error) || `HTTP ${res.status}`);
    err.status = res.status;
    throw err;
  }
  return data;
}

/** Asks the server who this browser is. */
export async function loadMe() {
  try {
    // send the token typed in the settings: behind the proxy only it lets this browser in
    const res = await fetch('/api/me', session.token ? { headers: { Authorization: `Bearer ${session.token}` } } : {});
    auth.me = res.ok ? await res.json() : null;
  } catch {
    auth.me = null;
  }
  // not let in, and the server offers a login: no page would load anyway
  if (auth.me && !auth.me.authenticated && auth.me.login && !session.token) auth.needLogin = true;
  auth.checked = true;
  return auth.me;
}

/** Logs in; on success the page reloads, so everything starts as this user. */
export async function login(name, password) {
  await post('/login', { name, password });
  location.reload();
}

/** Ends the session and shows the login page again. */
export async function logout() {
  try { await post('/logout'); } catch { /* gone anyway */ }
  location.reload();
}

/** Changes the own password (the old one is checked by the server). */
export function changePassword(oldPw, newPw) {
  return post('/me/password', { old: oldPw, new: newPw });
}
