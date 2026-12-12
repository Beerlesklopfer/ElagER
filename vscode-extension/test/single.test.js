// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const net = require('net');
const os = require('os');
const path = require('path');
const { StreamGroup, socketPathFor, encode, decoder } = require('../lib/single');

const win = process.platform === 'win32';
const dir = win ? '' : fs.mkdtempSync(path.join(os.tmpdir(), 'elager-kamera-test-'));
let n = 0;
const sockPath = () => (win ? `\\\\.\\pipe\\elager-kamera-test-${process.pid}-${++n}` : path.join(dir, `t${++n}.sock`));
test.after(() => { if (!win) fs.rmSync(dir, { recursive: true, force: true }); });

const until = async (cond, ms = 3000) => {
  const end = Date.now() + ms;
  while (!cond()) {
    if (Date.now() > end) throw new Error('timeout');
    await new Promise((r) => setTimeout(r, 10));
  }
};

/** A group whose source is a fake camera: sink kept so the test can push pictures. */
function makeGroup(socketPath, sources) {
  const g = new StreamGroup({
    socketPath,
    jitter: 30,
    inodeCheckMs: 50,
    startSource: (sink) => {
      const src = { group: g, sink, isStopped: false };
      sources.push(src);
      sink.status({ text: 'verbunden', state: 'live' });
      return { stop: () => { src.isStopped = true; } };
    },
  });
  g.frames = [];
  g.statuses = [];
  g.on('frame', (f) => g.frames.push(f.toString()));
  g.on('status', (s) => g.statuses.push(s.text));
  return g;
}

test('socket path: hashed, per URL/camera/client, pipe on Windows', () => {
  const a = socketPathFor('https://elager.local', 'all', null, { platform: 'linux', dir: '/run/user/1' });
  assert.match(a, /^\/run\/user\/1\/elager-kamera-[0-9a-f]{16}\.sock$/);
  assert.notEqual(a, socketPathFor('https://elager.local', '0', null, { platform: 'linux', dir: '/run/user/1' }));
  assert.match(socketPathFor('https://x', 'all', 5, { platform: 'win32' }), /^\\\\\.\\pipe\\elager-kamera-[0-9a-f]{16}$/);
});

test('protocol: messages survive any chunking', () => {
  const msgs = [];
  const feed = decoder((t, p) => msgs.push([t, p.toString()]), () => assert.fail('error'));
  const bytes = Buffer.concat([...encode(1, Buffer.from('abc')), ...encode(2, Buffer.from('{"x":1}')), ...encode(1, Buffer.alloc(0))]);
  for (const b of bytes) feed(Buffer.from([b]));
  assert.deepEqual(msgs, [[1, 'abc'], [2, '{"x":1}'], [1, '']]);
});

test('leader streams, follower gets frames, follower takes over when the leader leaves', async () => {
  const p = sockPath();
  const sources = [];
  const a = makeGroup(p, sources);
  a.start();
  await until(() => a.role === 'leader');
  assert.equal(sources.length, 1);
  sources[0].sink.frame(Buffer.from('f1'));

  const b = makeGroup(p, sources);
  b.start();
  await until(() => b.role === 'follower');
  // a new follower gets the last status and the last picture at once
  await until(() => b.frames.includes('f1') && b.statuses.includes('verbunden'));
  assert.equal(sources.length, 1, 'only ONE stream connection');
  sources[0].sink.frame(Buffer.from('f2'));
  await until(() => b.frames.includes('f2'));
  assert.deepEqual(a.frames, ['f1', 'f2']);

  // leader window closes: b becomes leader and starts its own stream
  a.stop();
  assert.ok(sources[0].isStopped);
  await until(() => b.role === 'leader');
  assert.equal(sources.length, 2);
  sources[1].sink.frame(Buffer.from('f3'));
  assert.ok(b.frames.includes('f3'));

  // a third window joins the new leader
  const c = makeGroup(p, sources);
  c.start();
  await until(() => c.role === 'follower' && c.frames.includes('f3'));
  assert.equal(sources.length, 2);
  b.stop();
  await until(() => c.role === 'leader');
  c.stop();
  if (!win) assert.ok(!fs.existsSync(p), 'socket file removed');
});

test('stale socket file of a crashed window is replaced', { skip: win }, async () => {
  const p = sockPath();
  // a socket file nobody listens on (as left behind by a killed process)
  const s = net.createServer();
  await new Promise((r) => s.listen(p, r));
  // close without unlinking: copy the inode away first, then restore a dead socket file
  const tmp = `${p}.keep`;
  fs.linkSync(p, tmp);
  await new Promise((r) => s.close(r));
  fs.renameSync(tmp, p);
  assert.ok(fs.existsSync(p));
  const sources = [];
  const g = makeGroup(p, sources);
  g.start();
  await until(() => g.role === 'leader');
  assert.equal(sources.length, 1);
  g.stop();
});

test('two windows starting at once: exactly one leader', async () => {
  const p = sockPath();
  const sources = [];
  const gs = [makeGroup(p, sources), makeGroup(p, sources), makeGroup(p, sources)];
  for (const g of gs) g.start();
  await until(() => gs.every((g) => g.role !== 'idle'));
  await new Promise((r) => setTimeout(r, 200)); // inode checks settle any race
  const leaders = gs.filter((g) => g.role === 'leader');
  assert.equal(leaders.length, 1);
  assert.equal(sources.filter((s) => !s.isStopped).length, 1);
  for (const g of gs) g.stop();
});

test('slow follower does not block the leader', async () => {
  const p = sockPath();
  const sources = [];
  const a = makeGroup(p, sources);
  a.start();
  await until(() => a.role === 'leader');
  // raw follower that never reads
  const raw = net.createConnection(p);
  await new Promise((r) => raw.once('connect', r));
  raw.pause();
  await until(() => a.followers.size === 1);
  const big = Buffer.alloc(1024 * 1024, 1);
  const t = Date.now();
  for (let i = 0; i < 50; i++) sources[0].sink.frame(big);
  assert.ok(Date.now() - t < 2000);
  const [sock] = a.followers;
  assert.ok(sock.writableLength < 4 * 1024 * 1024 + 64, `buffered ${sock.writableLength}`);
  assert.equal(a.frames.length, 50);
  raw.destroy();
  a.stop();
});
