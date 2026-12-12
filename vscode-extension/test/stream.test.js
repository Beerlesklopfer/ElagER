// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
'use strict';

// runStream against a local fake ElageR (random port on 127.0.0.1).
const test = require('node:test');
const assert = require('node:assert/strict');
const http = require('http');
const { runStream, fetchTabs, defaultTab, mcpCall } = require('../lib/elager');

const until = async (cond, ms = 3000) => {
  const end = Date.now() + ms;
  while (!cond()) {
    if (Date.now() > end) throw new Error('timeout');
    await new Promise((r) => setTimeout(r, 10));
  }
};

function fakeServer(handler) {
  return new Promise((resolve) => {
    const s = http.createServer(handler);
    s.listen(0, '127.0.0.1', () => resolve({ s, url: `http://127.0.0.1:${s.address().port}` }));
  });
}

test('stream: bearer header, frames, status, 401', async () => {
  const seen = [];
  const { s, url } = await fakeServer((req, res) => {
    seen.push({ url: req.url, auth: req.headers.authorization });
    if (req.headers.authorization !== 'Bearer good') {
      res.writeHead(401, { 'Content-Type': 'application/json' });
      return res.end('{"error":"Anmeldung erforderlich"}');
    }
    res.writeHead(200, { 'Content-Type': 'multipart/x-mixed-replace; boundary=elagerframe', 'X-ElageR-Camera': 'USB%20Mikroskop' });
    res.write('\r\n--elagerframe\r\nContent-Type: image/jpeg\r\nContent-Length: 3\r\n\r\nab');
    setTimeout(() => res.write('c\r\n'), 20);
  });
  const frames = [], statuses = [];
  let token = 'bad';
  const sink = { frame: (f) => frames.push(f.toString()), status: (st) => statuses.push(st.text) };
  const h = runStream({ url, camera: '1', client: '7', getToken: async () => token }, sink);
  await until(() => statuses.includes('401 Token abgelehnt'));
  assert.ok(!seen[0].url.includes('token'), 'never a token in the URL');
  assert.equal(seen[0].url, '/api/camera/stream?camera=1&client=7');
  h.stop();
  token = 'good';
  const h2 = runStream({ url, camera: 'all', client: '', getToken: async () => token }, sink);
  await until(() => frames.includes('abc'));
  assert.ok(statuses.includes('verbunden: USB Mikroskop'));
  h2.stop();
  s.closeAllConnections();
  s.close();
});

test('stream: missing address and token', async () => {
  const st = [];
  const sink = { frame() {}, status: (x) => st.push(x.text) };
  runStream({ url: '', camera: 'all', client: '', getToken: async () => 'x' }, sink).stop();
  const h = runStream({ url: 'http://127.0.0.1:9', camera: 'all', client: '', getToken: async () => undefined }, sink);
  await until(() => st.includes('Token fehlt'));
  h.stop();
  assert.equal(st[0], 'Adresse fehlt');
});

test('tabs and MCP over HTTP', async () => {
  const { s, url } = await fakeServer((req, res) => {
    let body = '';
    req.on('data', (c) => (body += c));
    req.on('end', () => {
      res.setHeader('Content-Type', 'application/json');
      if (req.url === '/api/camera/tabs') {
        return res.end(JSON.stringify({ tabs: [
          { client_id: 1, user: 'a', cameras: ['x'], visible: true, viewers: 0 },
          { client_id: 2, user: 'a', cameras: ['x', 'y'], visible: false, viewers: 0 },
          { client_id: 3, user: 'a', cameras: ['x', 'y'], visible: true, viewers: 0 },
        ] }));
      }
      const rpc = JSON.parse(body);
      assert.equal(req.headers.authorization, 'Bearer t');
      if (rpc.params.name === 'camera_hold') return res.end(JSON.stringify({ jsonrpc: '2.0', id: rpc.id, result: { content: [{ type: 'text', text: 'Fehler: kein Reiter' }], isError: true } }));
      res.end(JSON.stringify({ jsonrpc: '2.0', id: rpc.id, result: { content: [{ type: 'text', text: '{"cameras":["x"]}' }, { type: 'image', data: 'AAA=', mimeType: 'image/png' }], isError: false } }));
    });
  });
  const tabs = await fetchTabs(url, 't');
  assert.equal(defaultTab(tabs).client_id, 3, 'most cameras, visible on a tie');
  const content = await mcpCall(url, 't', 'camera_snapshot', { format: 'png' });
  assert.equal(content[1].mimeType, 'image/png');
  await assert.rejects(mcpCall(url, 't', 'camera_hold', {}), /kein Reiter/);
  s.close();
});
