// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

/*
 * One stream per user and machine: all VS Code windows of one user watching the same
 * server, camera and station share ONE HTTP connection to ElagER (like ElagER's own
 * single-instance rule). The user is part of the socket name, and the socket lives in a
 * directory only this user can enter ($XDG_RUNTIME_DIR, else a private 0700 directory in
 * tmpdir whose owner and mode are checked). Without such a directory, when the socket
 * cannot be opened (EACCES/EPERM) or the election does not settle after MAX_TRIES
 * rounds, the window streams alone (note in `alone`) instead of not at all.
 *
 * Election over a local IPC socket (Linux/macOS: unix socket file, Windows: named pipe):
 *  - try to connect: success -> follower (shows what the leader sends);
 *  - nobody listens (ENOENT, or ECONNREFUSED = stale socket file left by a crashed
 *    window): unlink the stale file and listen -> leader (holds the HTTP stream);
 *  - listen fails with EADDRINUSE (another window was faster): wait a moment, start over.
 * When the leader goes away its followers see the socket close and run the election
 * again (with a random delay, so usually one wins at once). Should two windows still
 * both unlink and listen, the one whose socket file was replaced notices it (inode
 * check every 2 s) and steps down.
 *
 * Protocol (leader -> follower only; followers send nothing):
 *   message = uint32 BE length L | L bytes: type (1 byte) + payload (L-1 bytes)
 *   type 0x01: one JPEG picture (payload = the JPEG bytes)
 *   type 0x02: status, payload = UTF-8 JSON {text, state}
 * A new follower first gets the last status and the last picture. A follower that
 * reads too slowly misses pictures (never statuses), the others are not slowed down.
 */

const fs = require('fs');
const net = require('net');
const os = require('os');
const path = require('path');
const crypto = require('crypto');
const { EventEmitter } = require('events');

const TYPE_FRAME = 1;
const TYPE_STATUS = 2;
/** a follower with this much unsent data skips pictures */
const SLOW_FOLLOWER = 2 * 1024 * 1024;
/** larger messages are a broken peer */
const MAX_MESSAGE = 32 * 1024 * 1024;
/** election rounds before a window gives up and streams alone */
const MAX_TRIES = 20;
/** delay before a follower reconnects after a broken message from the leader */
const PROTOCOL_BACKOFF = 1000;

/**
 * The user, for the socket name: uid on Linux/macOS, DOMAIN\\user on Windows.
 * @param {string} [platform]
 */
function userTag(platform = process.platform) {
  const u = os.userInfo();
  if (platform === 'win32') return `${process.env.USERDOMAIN || ''}\\${u.username}`;
  return String(u.uid);
}

/**
 * The directory for the socket file (not on Windows): $XDG_RUNTIME_DIR, else
 * <tmpdir>/elager-kamera-<uid>, created 0700. Refuses a directory of another owner, a
 * symlink, or one others may enter.
 * @param {{ runtimeDir?: string, tmpdir?: string, uid?: number }} [opts]
 * @returns {{ dir: string, error?: undefined } | { dir?: undefined, error: string }}
 */
function privateSocketDir(opts = {}) {
  const runtime = opts.runtimeDir ?? process.env.XDG_RUNTIME_DIR;
  if (runtime) return { dir: runtime };
  const uid = opts.uid ?? os.userInfo().uid;
  const dir = path.join(opts.tmpdir ?? os.tmpdir(), `elager-kamera-${uid}`);
  try {
    fs.mkdirSync(dir, { mode: 0o700 });
  } catch (e) {
    if (/** @type {NodeJS.ErrnoException} */ (e).code !== 'EEXIST') return { error: `Socket-Ordner nicht anlegbar (${/** @type {Error} */ (e).message})` };
  }
  try {
    const st = fs.lstatSync(dir);
    if (!st.isDirectory() || st.isSymbolicLink()) return { error: `${dir} ist kein Ordner` };
    if (st.uid !== uid) return { error: `${dir} gehört einem anderen Benutzer` };
    if (st.mode & 0o077) return { error: `${dir} ist für andere offen` };
  } catch (e) {
    return { error: `Socket-Ordner nicht prüfbar (${/** @type {Error} */ (e).message})` };
  }
  return { dir };
}

/**
 * Socket path (or pipe name) for one user + server URL + camera + station.
 * @param {string} url
 * @param {string} camera
 * @param {string|number|null|undefined} client
 * @param {{ platform?: string, dir: string, user?: string } | { platform: 'win32', dir?: string, user?: string }} opts
 */
function socketPathFor(url, camera, client, opts) {
  const platform = opts.platform ?? process.platform;
  const user = opts.user ?? userTag(platform);
  const hash = crypto.createHash('sha256').update(`${user}\n${url}${camera}${client ?? ''}`).digest('hex').slice(0, 16);
  const name = `elager-kamera-${hash}`;
  if (platform === 'win32') return `\\\\.\\pipe\\${name}`;
  return path.join(/** @type {string} */ (opts.dir), `${name}.sock`);
}

/**
 * @param {number} type
 * @param {Buffer} payload
 */
function encode(type, payload) {
  const head = Buffer.alloc(5);
  head.writeUInt32BE(payload.length + 1, 0);
  head[4] = type;
  return [head, payload];
}

/**
 * Splits the byte stream from the leader into messages.
 * @param {(type: number, payload: Buffer) => void} onMessage
 * @param {() => void} onError
 */
function decoder(onMessage, onError) {
  // chunks kept in a list, joined once per message (not once per chunk)
  /** @type {Buffer[]} */
  let chunks = [];
  let size = 0;
  let broken = false;
  const take = (/** @type {number} */ n) => {
    /** @type {Buffer[]} */
    const parts = [];
    let left = n;
    while (left > 0) {
      const c = chunks[0];
      if (c.length <= left) {
        parts.push(c);
        chunks.shift();
        left -= c.length;
      } else {
        parts.push(c.subarray(0, left));
        chunks[0] = c.subarray(left);
        left = 0;
      }
    }
    size -= n;
    return parts.length === 1 ? parts[0] : Buffer.concat(parts, n);
  };
  return (/** @type {Buffer} */ chunk) => {
    if (broken) return;
    chunks.push(chunk);
    size += chunk.length;
    while (size >= 4) {
      const head = chunks[0].length >= 4 ? chunks[0] : Buffer.concat(chunks, 4);
      const len = head.readUInt32BE(0);
      if (len < 1 || len > MAX_MESSAGE) {
        broken = true;
        chunks = [];
        return onError();
      }
      if (size < 4 + len) return;
      take(4);
      const msg = take(len);
      onMessage(msg[0], msg.subarray(1));
    }
  };
}

const sleep = (/** @type {number} */ ms) => new Promise((r) => setTimeout(r, ms));

/**
 * @typedef {{ text: string, state: string }} Status
 * @typedef {{ frame(jpeg: Buffer): void, status(s: Status): void }} Sink
 * @typedef {{ stop(): void }} Source
 */

/**
 * Leader/follower group for one socket path.
 * Events: 'frame' (Buffer), 'status' (Status), 'role' ('leader'|'follower').
 */
class StreamGroup extends EventEmitter {
  /**
   * @param {{ socketPath: string|null, alone?: string, startSource: (sink: Sink) => Source, windows?: boolean, jitter?: number, inodeCheckMs?: number, maxTries?: number }} opts
   *   socketPath null: no IPC possible (reason in `alone`), this window streams alone
   */
  constructor(opts) {
    super();
    this.socketPath = opts.socketPath ?? '';
    /** why this window streams alone ('' while sharing works) */
    this.alone = opts.socketPath ? '' : opts.alone || 'kein lokaler Socket';
    this.maxTries = opts.maxTries ?? MAX_TRIES;
    this.startSource = opts.startSource;
    this.windows = opts.windows ?? process.platform === 'win32';
    this.jitter = opts.jitter ?? 300;
    this.inodeCheckMs = opts.inodeCheckMs ?? 2000;
    /** @type {'idle'|'leader'|'follower'} */
    this.role = 'idle';
    this.stopped = true;
    /** @type {net.Server|null} */
    this.server = null;
    /** @type {Set<net.Socket>} */
    this.followers = new Set();
    /** @type {net.Socket|null} */
    this.upstream = null;
    /** @type {Source|null} */
    this.source = null;
    /** @type {Buffer|null} */
    this.lastFrame = null;
    /** @type {Status|null} */
    this.lastStatus = null;
    /** @type {NodeJS.Timeout|null} */
    this.inodeTimer = null;
    this.inode = 0;
    this.joining = false;
    this.retryDelay = 0;
  }

  start() {
    if (!this.stopped) return;
    this.stopped = false;
    void this.join();
  }

  stop() {
    this.stopped = true;
    this.teardown(true);
    this.role = 'idle';
  }

  /** Runs the election until this group is leader or follower (or stopped). */
  async join() {
    if (this.joining) return;
    this.joining = true;
    try {
      if (this.alone) return this.becomeAlone(this.alone);
      for (let tries = 0; !this.stopped; tries++) {
        if (tries >= this.maxTries) return this.becomeAlone('Abstimmung mit anderen Fenstern gescheitert');
        const sock = await this.tryConnect();
        if (this.stopped) {
          if (sock instanceof net.Socket) sock.destroy();
          return;
        }
        if (sock instanceof net.Socket) return this.becomeFollower(sock);
        if (sock === 'denied') return this.becomeAlone('kein Zugriff auf den lokalen Socket');
        if (!this.windows) {
          try {
            fs.unlinkSync(this.socketPath); // stale file of a window that is gone
          } catch { /* not there */ }
        }
        const res = await this.tryListen();
        if (this.stopped) {
          if (res === 'ok') this.teardown(true);
          return;
        }
        if (res === 'ok') return this.becomeLeader();
        if (res === 'other') return this.becomeAlone('lokaler Socket nicht anlegbar');
        await sleep(50 + Math.random() * this.jitter);
      }
    } finally {
      this.joining = false;
    }
  }

  /**
   * No IPC possible: stream alone instead of not at all.
   * @param {string} reason
   */
  becomeAlone(reason) {
    this.alone = reason;
    this.server = null;
    this.becomeLeader();
  }

  /** @returns {Promise<net.Socket|'none'|'denied'>} a connected socket; 'none' when nobody listens */
  tryConnect() {
    return new Promise((resolve) => {
      const sock = net.createConnection(this.socketPath);
      const fail = (/** @type {NodeJS.ErrnoException} */ e) => {
        sock.destroy();
        resolve(e.code === 'EACCES' || e.code === 'EPERM' ? 'denied' : 'none');
      };
      sock.once('error', fail);
      sock.once('connect', () => {
        sock.off('error', fail);
        resolve(sock);
      });
    });
  }

  /** @returns {Promise<'ok'|'busy'|'other'>} */
  tryListen() {
    return new Promise((resolve) => {
      const server = net.createServer((s) => this.onFollower(s));
      server.once('error', (/** @type {NodeJS.ErrnoException} */ e) => {
        server.close();
        resolve(e.code === 'EADDRINUSE' ? 'busy' : 'other');
      });
      server.listen(this.socketPath, () => {
        this.server = server;
        server.on('error', () => { /* after listening: nothing to do */ });
        if (!this.windows) {
          try {
            fs.chmodSync(this.socketPath, 0o600); // camera pictures: only this user
            this.inode = fs.statSync(this.socketPath).ino;
          } catch { /* checked below */ }
        }
        resolve('ok');
      });
    });
  }

  becomeLeader() {
    this.role = 'leader';
    this.emit('role', this.role);
    /** @type {Sink} */
    const sink = {
      frame: (jpeg) => this.publishFrame(jpeg),
      status: (s) => this.publishStatus(s),
    };
    this.source = this.startSource(sink);
    if (this.server && !this.windows) {
      this.inodeTimer = setInterval(() => this.checkInode(), this.inodeCheckMs);
      this.inodeTimer.unref?.();
    }
  }

  /** Steps down when the socket file is no longer ours (another leader replaced it). */
  checkInode() {
    let ino = -1;
    try {
      ino = fs.statSync(this.socketPath).ino;
    } catch { /* gone */ }
    if (ino === this.inode) return;
    this.teardown(false);
    this.role = 'idle';
    if (!this.stopped) setTimeout(() => void this.join(), Math.random() * this.jitter);
  }

  /** @param {net.Socket} sock */
  becomeFollower(sock) {
    this.upstream = sock;
    this.role = 'follower';
    this.emit('role', this.role);
    const onData = decoder(
      (type, payload) => {
        if (type === TYPE_FRAME) {
          this.lastFrame = Buffer.from(payload);
          this.emit('frame', this.lastFrame);
        }
        else if (type === TYPE_STATUS) {
          try {
            this.emit('status', JSON.parse(payload.toString('utf8')));
          } catch { /* ignore a broken status */ }
        }
      },
      () => {
        // broken message: reconnect later, not in a tight loop
        this.retryDelay = PROTOCOL_BACKOFF;
        sock.destroy();
      },
    );
    sock.on('data', onData);
    sock.on('error', () => { /* close follows */ });
    sock.on('close', () => {
      if (this.upstream !== sock) return;
      this.upstream = null;
      this.role = 'idle';
      // the leader is gone: elect a new one after a random delay
      const delay = this.retryDelay + Math.random() * this.jitter;
      this.retryDelay = 0;
      if (!this.stopped) setTimeout(() => void this.join(), delay);
    });
  }

  /** @param {net.Socket} s */
  onFollower(s) {
    this.followers.add(s);
    s.on('error', () => { /* close follows */ });
    s.on('close', () => this.followers.delete(s));
    s.on('data', () => { /* followers send nothing; ignore */ });
    if (this.lastStatus) this.write(s, TYPE_STATUS, Buffer.from(JSON.stringify(this.lastStatus)));
    if (this.lastFrame) this.write(s, TYPE_FRAME, this.lastFrame);
  }

  /**
   * @param {net.Socket} s
   * @param {number} type
   * @param {Buffer} payload
   */
  write(s, type, payload) {
    for (const b of encode(type, payload)) s.write(b);
  }

  /** @param {Buffer} jpeg */
  publishFrame(jpeg) {
    if (this.role !== 'leader') return;
    this.lastFrame = jpeg;
    this.emit('frame', jpeg);
    for (const s of this.followers) {
      if (s.writableLength > SLOW_FOLLOWER) continue; // slow reader: skips this one
      this.write(s, TYPE_FRAME, jpeg);
    }
  }

  /** @param {Status} st */
  publishStatus(st) {
    if (this.role !== 'leader') return;
    this.lastStatus = st;
    this.emit('status', st);
    const payload = Buffer.from(JSON.stringify(st));
    for (const s of this.followers) this.write(s, TYPE_STATUS, payload);
  }

  /** @param {boolean} unlink remove our socket file (not when it already is another leader's) */
  teardown(unlink) {
    if (this.inodeTimer) clearInterval(this.inodeTimer);
    this.inodeTimer = null;
    this.source?.stop();
    this.source = null;
    for (const s of this.followers) s.destroy();
    this.followers.clear();
    if (this.server) {
      const server = this.server;
      this.server = null;
      server.close();
      if (unlink && !this.windows) {
        try {
          if (fs.statSync(this.socketPath).ino === this.inode) fs.unlinkSync(this.socketPath);
        } catch { /* gone */ }
      }
    }
    const up = this.upstream;
    this.upstream = null;
    up?.destroy();
    this.lastFrame = null;
    this.lastStatus = null;
  }
}

module.exports = { StreamGroup, socketPathFor, privateSocketDir, userTag, encode, decoder, TYPE_FRAME, TYPE_STATUS };
