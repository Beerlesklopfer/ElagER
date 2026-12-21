// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Starts ElagER for the browser tests: a fresh EleLa SQLite database with the
// ElagER extension, its own empty HOME/XDG folders and ElageR.ini (never the
// settings of this machine), the real server on a free loopback port, seed data
// through MCP and REST. Nothing reaches the network: no mail server, no AI
// server, no printer (the AI chat servers the tests add point to a closed port).
// The returned function stops the server and removes the folder
// (E2E_KEEP=1 keeps it for a look at the database and the server log).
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

export default async function globalSetup() {
  const bin = serverBinary();
  if (!fs.existsSync(bin)) throw new Error(`Server-Programm ${bin} fehlt: zuerst cargo build --bin elager (oder ELAGER_BIN setzen)`);
  if (!fs.existsSync(path.join(root, 'frontend/dist/index.html'))) throw new Error('Oberfläche fehlt: zuerst npm run build');

  // short path: the IPC sockets live in XDG_RUNTIME_DIR (Unix socket paths are limited)
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'elager-e2e-'));
  for (const d of ['home', 'run', 'state', 'config', 'cache', 'data']) fs.mkdirSync(path.join(dir, d));
  fs.chmodSync(path.join(dir, 'run'), 0o700);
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
    ELAGER_USER: 'e2e',
    RUST_LOG: 'info,sqlx=error',
  });
  delete env.DISPLAY;
  delete env.WAYLAND_DISPLAY;
  delete env.DBUS_SESSION_BUS_ADDRESS;
  const run = (...args) => execFileSync(bin, ['--config', ini, ...args], { env, stdio: ['ignore', 'pipe', 'pipe'] });
  run('new-db', db);
  run('--db', `sqlite://${db}`, 'db', 'install');

  const port = Number(process.env.E2E_PORT) || (await freePort());
  const base = `http://127.0.0.1:${port}`;
  const logFile = path.join(dir, 'server.log');
  const log = fs.openSync(logFile, 'a');
  const proc = spawn(bin, ['--config', ini, '--db', `sqlite://${db}`, 'serve', '-f', '--no-browser', '--bind', `127.0.0.1:${port}`], {
    env,
    stdio: ['ignore', log, log],
  });
  try {
    await waitUp(base, proc, logFile);
    const ids = await seed(base);
    process.env.E2E_BASE_URL = base;
    process.env.E2E_IDS = JSON.stringify(ids);
    process.env.E2E_DIR = dir;
  } catch (e) {
    proc.kill('SIGTERM');
    throw e;
  }
  console.log(`ElagER für die Browsertests: ${base} (Ordner ${dir})`);

  return async () => {
    proc.kill('SIGTERM');
    await new Promise((r) => {
      if (proc.exitCode !== null) return r();
      const t = setTimeout(() => { proc.kill('SIGKILL'); r(); }, 5000);
      proc.once('exit', () => { clearTimeout(t); r(); });
    });
    // the server log next to the report (the CI keeps it with a failed run)
    const out = path.join(here, '.out');
    fs.mkdirSync(out, { recursive: true });
    fs.copyFileSync(logFile, path.join(out, 'server.log'));
    if (process.env.E2E_KEEP === '1') console.log(`Testordner bleibt: ${dir}`);
    else fs.rmSync(dir, { recursive: true, force: true });
  };
}
