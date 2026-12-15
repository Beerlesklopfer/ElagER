// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Builds the code reader for the browser (crates/scanread-wasm) into src/lib/scanread/:
// cargo for wasm32-unknown-unknown (profile "wasm"), then wasm-bindgen (--target web).
// Runs before `vite build` (npm run build). Needs the Rust target and wasm-bindgen-cli in
// exactly the version of the wasm-bindgen crate:
//   rustup target add wasm32-unknown-unknown
//   cargo install --locked wasm-bindgen-cli --version <version>
// ELAGER_SKIP_WASM=1 skips it: the camera window then reads codes on the server (/api/scan).
// WASM_BINDGEN may name the wasm-bindgen program.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const root = path.resolve(here, '../..');
const out = path.resolve(here, '../src/lib/scanread');

const die = (msg) => {
  console.error(`\nCode-Leser (WebAssembly): ${msg}\n`);
  process.exit(1);
};
const run = (cmd, args, opts = {}) => execFileSync(cmd, args, { cwd: root, encoding: 'utf8', ...opts });

if (process.env.ELAGER_SKIP_WASM === '1') {
  fs.rmSync(out, { recursive: true, force: true });
  console.warn('Code-Leser (WebAssembly) übersprungen (ELAGER_SKIP_WASM=1): die Kamera liest Codes dann auf dem Server.');
  process.exit(0);
}

// the version wasm-bindgen-cli must have: the one pinned in the crate
const manifest = fs.readFileSync(path.join(root, 'crates/scanread-wasm/Cargo.toml'), 'utf8');
const want = /^wasm-bindgen\s*=\s*"=([0-9.]+)"/m.exec(manifest)?.[1];
if (!want) die('Version von wasm-bindgen in crates/scanread-wasm/Cargo.toml nicht gefunden');

const bindgen = process.env.WASM_BINDGEN || 'wasm-bindgen';
let have = '';
try {
  have = run(bindgen, ['--version']).trim().split(/\s+/)[1] ?? '';
} catch {
  die(`wasm-bindgen nicht gefunden. Installieren mit:\n  cargo install --locked wasm-bindgen-cli --version ${want}\n(oder ELAGER_SKIP_WASM=1 setzen)`);
}
if (have !== want) die(`wasm-bindgen ${have} passt nicht zum Crate (${want}). Installieren mit:\n  cargo install --locked wasm-bindgen-cli --version ${want}`);

try {
  const targets = run('rustup', ['target', 'list', '--installed']);
  if (!targets.split(/\s+/).includes('wasm32-unknown-unknown')) die('Rust-Ziel fehlt. Installieren mit:\n  rustup target add wasm32-unknown-unknown');
} catch (e) {
  if (e?.code !== 'ENOENT') throw e;
  // no rustup (distribution Rust): cargo says itself if the target is missing
}

try {
  run('cargo', ['build', '--profile', 'wasm', '--target', 'wasm32-unknown-unknown', '-p', 'scanread-wasm'], { stdio: 'inherit' });
} catch {
  die('cargo build fehlgeschlagen');
}
const meta = JSON.parse(run('cargo', ['metadata', '--format-version', '1', '--no-deps']));
const wasm = path.join(meta.target_directory, 'wasm32-unknown-unknown', 'wasm', 'scanread_wasm.wasm');

fs.rmSync(out, { recursive: true, force: true });
try {
  run(bindgen, ['--target', 'web', '--no-typescript', '--remove-name-section', '--remove-producers-section', '--out-dir', out, wasm], { stdio: 'inherit' });
} catch {
  die('wasm-bindgen fehlgeschlagen');
}
const size = fs.statSync(path.join(out, 'scanread_wasm_bg.wasm')).size;
console.log(`Code-Leser (WebAssembly): ${path.relative(root, out)}/scanread_wasm_bg.wasm, ${(size / 1024).toFixed(0)} KiB`);
