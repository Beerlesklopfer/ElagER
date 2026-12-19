// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

// HTTP access to the ElagER server with Node built-ins only: camera tabs, the MJPEG
// live stream and the MCP camera tools. The token always goes in the Authorization
// header, never in the URL.

const http = require('http');
const https = require('https');
const { MjpegParser } = require('./mjpeg');

/** Error with the HTTP status (0: no connection). */
class HttpError extends Error {
  /**
   * @param {number} status
   * @param {string} message
   */
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

/**
 * @param {string} base server address, e.g. https://elager.local
 * @param {string} pathAndQuery
 */
function urlFor(base, pathAndQuery) {
  return new URL(pathAndQuery, base.endsWith('/') ? base : `${base}/`);
}

/**
 * @param {URL} url
 * @param {{ method?: string, token?: string, body?: string, headers?: Record<string,string> }} opts
 * @returns {http.ClientRequest}
 */
function request(url, opts) {
  const mod = url.protocol === 'https:' ? https : http;
  /** @type {Record<string,string>} */
  const headers = { Accept: '*/*', ...(opts.headers || {}) };
  if (opts.token) headers.Authorization = `Bearer ${opts.token}`;
  if (opts.body != null) {
    headers['Content-Type'] = 'application/json';
    headers['Content-Length'] = String(Buffer.byteLength(opts.body));
  }
  return mod.request(url, { method: opts.method || 'GET', headers });
}

/**
 * The text of an error answer: ElagER sends {error: "..."}.
 * @param {number} status
 * @param {string} body
 */
function errorText(status, body) {
  try {
    const j = JSON.parse(body);
    if (j && typeof j.error === 'string') return j.error;
  } catch { /* not JSON */ }
  return `HTTP ${status}`;
}

/**
 * A JSON request; rejects with HttpError on a non-2xx answer.
 * @param {string} base
 * @param {string} pathAndQuery
 * @param {{ method?: string, token?: string, body?: any, timeoutMs?: number }} [opts]
 * @returns {Promise<any>}
 */
function requestJson(base, pathAndQuery, opts = {}) {
  return new Promise((resolve, reject) => {
    let url;
    try {
      url = urlFor(base, pathAndQuery);
    } catch {
      reject(new HttpError(0, 'Adresse ungültig'));
      return;
    }
    const body = opts.body === undefined ? undefined : JSON.stringify(opts.body);
    const req = request(url, { method: opts.method, token: opts.token, body, headers: { Accept: 'application/json' } });
    req.setTimeout(opts.timeoutMs ?? 30000, () => req.destroy(new HttpError(0, 'Zeitüberschreitung')));
    req.on('error', (e) => reject(e instanceof HttpError ? e : new HttpError(0, e.message)));
    req.on('response', (res) => {
      /** @type {Buffer[]} */
      const parts = [];
      let size = 0;
      res.on('data', (c) => {
        size += c.length;
        if (size > 64 * 1024 * 1024) req.destroy(new HttpError(0, 'Antwort zu groß'));
        else parts.push(c);
      });
      res.on('end', () => {
        const text = Buffer.concat(parts).toString('utf8');
        const status = res.statusCode || 0;
        if (status < 200 || status >= 300) return reject(new HttpError(status, errorText(status, text)));
        try {
          resolve(text ? JSON.parse(text) : null);
        } catch {
          reject(new HttpError(status, 'Antwort ist kein JSON'));
        }
      });
      res.on('error', (e) => reject(new HttpError(0, e.message)));
    });
    req.end(body);
  });
}

/**
 * @typedef {{ client_id: number, user: string, cameras: string[], visible: boolean, viewers: number }} CameraTab
 */

/**
 * @param {string} base
 * @param {string} token
 * @returns {Promise<CameraTab[]>}
 */
async function fetchTabs(base, token) {
  const j = await requestJson(base, '/api/camera/tabs', { token, timeoutMs: 10000 });
  return Array.isArray(j?.tabs) ? j.tabs : [];
}

/**
 * The station shown by default: the one with the most cameras, on a tie a visible one.
 * @param {CameraTab[]} tabs
 */
function defaultTab(tabs) {
  return [...tabs].sort(
    (a, b) => (b.cameras || []).length - (a.cameras || []).length || (b.visible ? 1 : 0) - (a.visible ? 1 : 0),
  )[0];
}

let rpcId = 0;

/**
 * Calls an MCP tool (stateless JSON-RPC POST /mcp). Returns the content blocks.
 * @param {string} base
 * @param {string} token
 * @param {string} name
 * @param {Record<string, any>} args
 * @returns {Promise<Array<{type: string, text?: string, data?: string, mimeType?: string}>>}
 */
async function mcpCall(base, token, name, args) {
  const j = await requestJson(base, '/mcp', {
    method: 'POST',
    token,
    timeoutMs: 45000,
    body: { jsonrpc: '2.0', id: ++rpcId, method: 'tools/call', params: { name, arguments: args } },
  });
  if (j?.error) throw new HttpError(200, j.error.message || 'MCP-Fehler');
  const content = Array.isArray(j?.result?.content) ? j.result.content : [];
  if (j?.result?.isError) {
    const text = content.find((/** @type {any} */ c) => c.type === 'text')?.text || 'Fehler';
    throw new HttpError(200, String(text).replace(/^Fehler:\s*/, ''));
  }
  return content;
}

/**
 * The pictures of a camera_snapshot answer.
 * @param {Array<{type: string, data?: string, mimeType?: string}>} content
 */
function imagesOf(content) {
  return content
    .filter((c) => c.type === 'image' && typeof c.data === 'string')
    .map((c) => ({ data: /** @type {string} */ (c.data), mime: c.mimeType || 'image/jpeg' }));
}

/**
 * @typedef {{ text: string, state: string }} Status
 * @typedef {{ url: string, camera: string, client: string, getToken: () => Promise<string|undefined> }} StreamOptions
 */

/**
 * Holds the MJPEG live stream open: reconnects with backoff, reports the status.
 * @param {StreamOptions} opts
 * @param {{ frame(jpeg: Buffer): void, status(s: Status): void }} sink
 * @returns {{ stop(): void }}
 */
function runStream(opts, sink) {
  let stopped = false;
  /** @type {http.ClientRequest|null} */
  let req = null;
  /** @type {NodeJS.Timeout|null} */
  let timer = null;
  let backoff = 1000;

  const retry = (/** @type {number} */ ms) => {
    if (stopped) return;
    timer = setTimeout(connect, ms);
  };
  const failed = (/** @type {string} */ text, /** @type {string} */ state = 'error', /** @type {number|undefined} */ ms = undefined) => {
    sink.status({ text, state });
    retry(ms ?? backoff);
    backoff = Math.min(backoff * 2, 30000);
  };

  async function connect() {
    timer = null;
    if (stopped) return;
    if (!opts.url) return sink.status({ text: 'Adresse fehlt', state: 'error' }); // waits for a settings change
    const token = await opts.getToken().catch(() => undefined);
    if (stopped) return;
    if (!token) return failed('Token fehlt', 'error', 10000); // the secret may be entered in another window
    const q = new URLSearchParams({ camera: opts.camera || 'all' });
    if (opts.client) q.set('client', opts.client);
    let url;
    try {
      url = urlFor(opts.url, `/api/camera/stream?${q}`);
    } catch {
      return sink.status({ text: 'Adresse ungültig', state: 'error' });
    }
    sink.status({ text: 'verbinde …', state: 'connecting' });
    const r = (req = request(url, { token, headers: { Accept: 'multipart/x-mixed-replace' } }));
    let ended = false;
    const end = (/** @type {string} */ why) => {
      if (ended || stopped || req !== r) return;
      ended = true;
      r.destroy();
      failed(`getrennt: ${why}`);
    };
    // no byte for this long: the server ends a silent stream after 30 s anyway
    r.setTimeout(45000, () => end('keine Daten'));
    r.on('error', (e) => end(e.message));
    r.on('response', (res) => {
      const status = res.statusCode || 0;
      if (status !== 200) {
        /** @type {Buffer[]} */
        const parts = [];
        res.on('data', (c) => parts.push(c));
        res.on('end', () => {
          if (ended || stopped || req !== r) return;
          ended = true;
          if (status === 401) return failed('401 Token abgelehnt', 'auth', 30000);
          failed(`getrennt: ${errorText(status, Buffer.concat(parts).toString('utf8'))}`);
        });
        return;
      }
      let name = '';
      try {
        name = decodeURIComponent(String(res.headers['x-elager-camera'] || ''));
      } catch { /* keep empty */ }
      sink.status({ text: name ? `verbunden: ${name}` : 'verbunden', state: 'live' });
      const parser = new MjpegParser((jpeg) => {
        backoff = 1000; // pictures arrive: the next break reconnects fast again
        sink.frame(jpeg);
      });
      res.on('data', (c) => parser.push(c));
      res.on('end', () => end('Livebild beendet'));
      res.on('error', (e) => end(e.message));
    });
    r.end();
  }

  void connect();
  return {
    stop() {
      stopped = true;
      if (timer) clearTimeout(timer);
      req?.destroy();
      req = null;
    },
  };
}

module.exports = { HttpError, requestJson, fetchTabs, defaultTab, mcpCall, imagesOf, runStream, urlFor };
