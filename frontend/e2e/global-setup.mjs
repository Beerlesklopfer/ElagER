// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Starts ElagER for the browser tests: a fresh EleLa SQLite database with the
// ElagER extension, its own empty HOME/XDG folders and ElageR.ini (never the
// settings of this machine), the real server on a free loopback port, seed data
// through MCP and REST. The server gets no real service: its mail account and AI
// chat servers (those the tests add too) point to a closed port of this machine, no
// printer; the browser's own requests to anything but the test server are blocked
// by the watchdog of fixtures.js. The returned function stops the server and
// removes the folder (E2E_KEEP=1 keeps it for a look at the database and the
// server log); a failed setup cleans up the same way.
import { spawn, execFileSync } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { seed } from './seed.mjs';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '../..');

function serverBinary() {
  if (process.env.ELAGER_BIN) return process.env.ELAGER_BIN;
  const target = process.env.CARGO_TARGET_DIR || path.join(root, 'target');
  return path.join(target, 'debug', process.platform === 'win32' ? 'elager.exe' : 'elager');
}

const freePort = () =>
  new Promise((resolve, reject) => {
    const s = net.createServer();
    s.once('error', reject);
    s.listen(0, '127.0.0.1', () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
  });

async function waitUp(base, proc, logFile) {
  const until = Date.now() + 60_000;
  while (Date.now() < until) {
    if (proc.exitCode !== null) break;
    try {
      const r = await fetch(`${base}/api/info`);
      if (r.ok) return;
    } catch { /* not yet */ }
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`ElagER-Server startet nicht:\n${fs.readFileSync(logFile, 'utf8').slice(-4000)}`);
}

// Where the test folder goes: $E2E_TMPDIR, the runner's temp folder in the CI
// ($RUNNER_TEMP), else below ~/.cache – never os.tmpdir(), which is a RAM disk on
// some machines. Short: the IPC sockets live in it (Unix socket paths are limited).
function tempBase() {
  const base = process.env.E2E_TMPDIR || process.env.RUNNER_TEMP || path.join(os.homedir(), '.cache', 'elager-e2e');
  fs.mkdirSync(base, { recursive: true });
  return base;
}

// variables of systemd (a server started from a unit, or a test run from one) that
// would send the test server's files or sockets elsewhere: the chat file
// (CACHE_DIRECTORY), the IPC sockets (RUNTIME_DIRECTORY) …
const SYSTEMD_DIRS = ['RUNTIME_DIRECTORY', 'STATE_DIRECTORY', 'CACHE_DIRECTORY', 'LOGS_DIRECTORY', 'CONFIGURATION_DIRECTORY', 'CREDENTIALS_DIRECTORY', 'INVOCATION_ID', 'NOTIFY_SOCKET', 'LISTEN_FDS', 'LISTEN_PID', 'LISTEN_FDNAMES'];

/** Stops the server (SIGTERM, after 5 s SIGKILL) and waits until it is gone. */
async function stop(proc) {
  if (!proc || proc.exitCode !== null || proc.signalCode !== null) return;
  await new Promise((r) => {
    const t = setTimeout(() => { proc.kill('SIGKILL'); }, 5000);
    proc.once('exit', () => { clearTimeout(t); r(); });
    proc.kill('SIGTERM');
  });
}

export default async function globalSetup() {
  const bin = serverBinary();
  if (!fs.existsSync(bin)) throw new Error(`Server-Programm ${bin} fehlt: zuerst cargo build --bin elager (oder ELAGER_BIN setzen)`);
  if (!fs.existsSync(path.join(root, 'frontend/dist/index.html'))) throw new Error('Oberfläche fehlt: zuerst npm run build');

  const dir = fs.mkdtempSync(path.join(tempBase(), 'e-'));
  let proc = null;
  let logFile = null;
  // the server never outlives this process, also when the test run is torn down
  const safety = () => { if (proc && proc.exitCode === null && proc.signalCode === null) proc.kill('SIGKILL'); };
  process.on('exit', safety);
  // the server log next to the report (the CI keeps it with a failed run)
  const keepLog = () => {
    try {
      if (!logFile || !fs.existsSync(logFile)) return;
      const out = path.join(here, '.out');
      fs.mkdirSync(out, { recursive: true });
      fs.copyFileSync(logFile, path.join(out, 'server.log'));
    } catch (e) { console.error(`Server-Log nicht kopiert: ${e.message}`); }
  };
  const cleanup = async () => {
    await stop(proc);
    process.off('exit', safety);
    keepLog();
    if (process.env.E2E_KEEP === '1') console.log(`Testordner bleibt: ${dir}`);
    else fs.rmSync(dir, { recursive: true, force: true });
  };

  try {
    for (const d of ['home', 'run', 'state', 'config', 'cache', 'data']) fs.mkdirSync(path.join(dir, d));
    fs.chmodSync(path.join(dir, 'run'), 0o700);
    // the longest socket path: run/elager/db-<16 hex digits>.lock (sun_path: 107 bytes and NUL)
    const sock = path.join(dir, 'run', 'elager', `db-${'0'.repeat(16)}.lock`);
    if (Buffer.byteLength(sock) > 107) throw new Error(`Testordner ${dir} ist zu lang für die IPC-Sockets: einen kürzeren mit E2E_TMPDIR wählen`);
    const ini = path.join(dir, 'ElageR.ini');
    // one AI chat server that never answers (closed port): the chat window opens with
    // its input, and nothing reaches a real model
    // and a password for the mail account of the seed (its servers are a closed port too)
    fs.writeFileSync(ini, '[KI Attrappe]\nUrl=http://127.0.0.1:9/v1\nModell=attrappe\n\n[Mail.test]\nServer=127.0.0.1\nPasswort=e2e\n');
    const db = path.join(dir, 'test.sq3');
    const env = Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith('ELAGER_')));
    Object.assign(env, {
      HOME: path.join(dir, 'home'),
      XDG_RUNTIME_DIR: path.join(dir, 'run'),
      XDG_STATE_HOME: path.join(dir, 'state'),
      XDG_CONFIG_HOME: path.join(dir, 'config'),
      XDG_CACHE_HOME: path.join(dir, 'cache'),
      XDG_DATA_HOME: path.join(dir, 'data'),
      TMPDIR: path.join(dir, 'cache'),
      ELAGER_USER: 'e2e',
      RUST_LOG: 'info,sqlx=error',
    });
    for (const k of ['DISPLAY', 'WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS', ...SYSTEMD_DIRS]) delete env[k];
    const run = (...args) => execFileSync(bin, ['--config', ini, ...args], { env, stdio: ['ignore', 'pipe', 'pipe'] });
    run('new-db', db);
    run('--db', `sqlite://${db}`, 'db', 'install');

    const port = Number(process.env.E2E_PORT) || (await freePort());
    const base = `http://127.0.0.1:${port}`;
    logFile = path.join(dir, 'server.log');
    const log = fs.openSync(logFile, 'a');
    proc = spawn(bin, ['--config', ini, '--db', `sqlite://${db}`, 'serve', '-f', '--no-browser', '--bind', `127.0.0.1:${port}`], {
      env,
      stdio: ['ignore', log, log],
    });
    fs.closeSync(log);
    await waitUp(base, proc, logFile);
    const ids = await seed(base);
    process.env.E2E_BASE_URL = base;
    process.env.E2E_IDS = JSON.stringify(ids);
    process.env.E2E_DIR = dir;
    console.log(`ElagER für die Browsertests: ${base} (Ordner ${dir})`);
  } catch (e) {
    // nothing stays behind: the server stopped, the folder removed (E2E_KEEP=1 keeps it)
    try { await cleanup(); } catch (c) { console.error(`Aufräumen gescheitert: ${c.message}`); }
    throw e;
  }

  return cleanup;
}
