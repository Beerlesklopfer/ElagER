// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Thin client for the ElageR REST API. Errors carry the server's (German) message.
import { session } from './session.svelte.js';
import { app } from './app.svelte.js';
import { auth, loggedIn } from './auth.svelte.js';

function authHeaders() {
  // logged in: the server books under the session's user, the header would not count
  const headers = loggedIn() ? {} : { 'X-ElageR-User': encodeURIComponent(session.user || '') };
  if (session.token) headers['Authorization'] = `Bearer ${session.token}`;
  return headers;
}

// 401 with `login: true` and no token typed in: show the login page
function needsLogin(res, data) {
  if (res.status === 401 && data && data.login === true && !session.token) auth.needLogin = true;
}

async function request(method, path, body) {
  const headers = authHeaders();
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  const res = await fetch(`/api${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  let data = null;
  try { data = text ? JSON.parse(text) : null; } catch { data = text; }
  if (!res.ok) {
    needsLogin(res, data);
    const err = new Error((data && data.error) || `HTTP ${res.status}`);
    err.status = res.status;
    // structured details of some refusals (e.g. code "stock_changed" with the current menge)
    if (data && typeof data === 'object') { err.code = data.code; err.data = data; }
    throw err;
  }
  return data;
}

export function qs(params) {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== '' && v !== false) p.set(k, v);
  }
  const s = p.toString();
  return s ? `?${s}` : '';
}

export const api = {
  get: (p) => request('GET', p),
  post: (p, b = {}) => request('POST', p, b),
  put: (p, b = {}) => request('PUT', p, b),
  del: (p) => request('DELETE', p),
  // POST of raw bytes (a picture): body is a Blob/File, sent with its own type
  upload: async (p, blob) => {
    const headers = authHeaders();
    headers['Content-Type'] = blob.type || 'application/octet-stream';
    const res = await fetch(`/api${p}`, { method: 'POST', headers, body: blob });
    const text = await res.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch { data = text; }
    if (!res.ok) {
      const err = new Error((data && data.error) || `HTTP ${res.status}`);
      err.status = res.status;
      throw err;
    }
    return data;
  },
  // POST of a multipart form (FormData) with upload progress: onProgress(0..1)
  uploadForm: (p, form, onProgress = null) => new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open('POST', `/api${p}`);
    for (const [k, v] of Object.entries(authHeaders())) xhr.setRequestHeader(k, v);
    if (onProgress) xhr.upload.onprogress = (e) => { if (e.lengthComputable) onProgress(e.loaded / e.total); };
    xhr.onerror = () => reject(new Error(`HTTP ${xhr.status || 0}`));
    xhr.onload = () => {
      let data = null;
      try { data = xhr.responseText ? JSON.parse(xhr.responseText) : null; } catch { data = xhr.responseText; }
      if (xhr.status >= 200 && xhr.status < 300) return resolve(data);
      needsLogin({ status: xhr.status }, data);
      const err = new Error((data && data.error) || `HTTP ${xhr.status}`);
      err.status = xhr.status;
      reject(err);
    };
    xhr.send(form);
  }),
  // GET for binary or plain-text answers: the Response itself (headers included)
  raw: async (p) => {
    const res = await fetch(`/api${p}`, { headers: authHeaders() });
    if (!res.ok) {
      let msg = `HTTP ${res.status}`;
      try { msg = (await res.json()).error || msg; } catch { /* not JSON */ }
      const err = new Error(msg);
      err.status = res.status;
      throw err;
    }
    return res;
  },
};

// <img>/<a> cannot send headers: the token goes into the query (accepted only for photos and files).
// The server hands out a read-only key for this (never the API token, which would end
// up in browser history and copied links).
const readKey = () => app.info?.read_token;
export const photoUrl = (id) =>
  id ? `/api/photos/${id}${readKey() ? `?token=${encodeURIComponent(readKey())}` : ''}` : null;

// File of a datasheet stored in the database (elager_datenblatt).
export const datasheetUrl = (id) => `/api/datasheets/${id}/file${readKey() ? `?token=${encodeURIComponent(readKey())}` : ''}`;
// Where a datasheet entry opens: a stored file through ElageR, an http(s) link directly,
// a path through the document access of the server (if set up); null: nowhere.
export const datasheetHref = (r) => (r.art === 'datei' ? datasheetUrl(r.id)
  : /^https?:\/\//i.test(r.url ?? '') ? r.url
  : app.info?.files_enabled && r.url ? fileUrl(r.url) : null);

// Document file (PDF, KiCad, Gerber …) by the path EleLa stores; zip = folder as ZIP.
export const fileUrl = (path, zip = false) => {
  const p = new URLSearchParams({ path });
  if (readKey()) p.set('token', readKey());
  return `/api/files${zip ? '/zip' : ''}?${p}`;
};

// EleLa form of a path chosen on the server (($H)\…, \\PDC\…) for the database;
// unchanged when the server cannot tell
export async function storedPath(path) {
  try { return (await api.get(`/files/stored${qs({ path })}`)).stored ?? path; } catch { return path; }
}

// Local path of a stored EleLa path, where the folder chooser opens
export async function localPath(path) {
  if (!path) return '';
  try { return (await api.get(`/files/local${qs({ path })}`)).local ?? path; } catch { return path; }
}
