// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

/*
 * One stream per machine: all VS Code windows watching the same server, camera and
 * station share ONE HTTP connection to ElageR (like ElageR's own single-instance rule).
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

/**
 * Socket path (or pipe name) for one server URL + camera + station.
 * @param {string} url
 * @param {string} camera
 * @param {string|number|null|undefined} client
 * @param {{ platform?: string, dir?: string }} [opts]
 */
function socketPathFor(url, camera, client, opts = {}) {
  const hash = crypto.createHash('sha256').update(`${url}${camera}${client ?? ''}`).digest('hex').slice(0, 16);
  const name = `elager-kamera-${hash}`;
  if ((opts.platform ?? process.platform) === 'win32') return `\\\\.\\pipe\\${name}`;
  const dir = opts.dir ?? (process.env.XDG_RUNTIME_DIR || os.tmpdir());
  return path.join(dir, `${name}.sock`);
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
  /** @type {Buffer} */
  let buf = Buffer.alloc(0);
  return (/** @type {Buffer} */ chunk) => {
    buf = buf.length ? Buffer.concat([buf, chunk]) : chunk;
    while (buf.length >= 4) {
      const len = buf.readUInt32BE(0);
      if (len < 1 || len > MAX_MESSAGE) return onError();
      if (buf.length < 4 + len) return;
      onMessage(buf[4], buf.subarray(5, 4 + len));
      buf = buf.subarray(4 + len);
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
   * @param {{ socketPath: string, startSource: (sink: Sink) => Source, windows?: boolean, jitter?: number, inodeCheckMs?: number }} opts
   */
  constructor(opts) {
    super();
    this.socketPath = opts.socketPath;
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
      while (!this.stopped) {
        const sock = await this.tryConnect();
        if (this.stopped) {
          sock?.destroy();
          return;
        }
        if (sock) return this.becomeFollower(sock);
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
        if (res === 'other') {
          // no IPC possible here (permissions?): stream alone instead of not at all
          this.server = null;
          return this.becomeLeader();
        }
        await sleep(50 + Math.random() * this.jitter);
      }
    } finally {
      this.joining = false;
    }
  }

  /** @returns {Promise<net.Socket|null>} a connected socket, or null when nobody listens */
  tryConnect() {
    return new Promise((resolve) => {
      const sock = net.createConnection(this.socketPath);
      const fail = () => {
        sock.destroy();
        resolve(null);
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
      () => sock.destroy(),
    );
    sock.on('data', onData);
    sock.on('error', () => { /* close follows */ });
    sock.on('close', () => {
      if (this.upstream !== sock) return;
      this.upstream = null;
      this.role = 'idle';
      // the leader is gone: elect a new one after a random delay
      if (!this.stopped) setTimeout(() => void this.join(), Math.random() * this.jitter);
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

module.exports = { StreamGroup, socketPathFor, encode, decoder, TYPE_FRAME, TYPE_STATUS };
