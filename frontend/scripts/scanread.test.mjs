// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// The built code reader (src/lib/scanread, `npm run build:wasm`) reads a fixture in Node
// as the camera window's worker does: `npm run test:wasm`.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import zlib from 'node:zlib';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const dir = path.resolve(here, '../src/lib/scanread');
const fixtures = path.resolve(here, '../../tests/fixtures/qr');

const LCSC_WS2812S = '{pbn:PICK2506210121,on:WM2506210141,pc:C114584,pm:WS2812S,qty:10,mc:,cc:1,pdi:163352065,hp:null,wc:ZH}';

/** A binary PGM (P5, 8 bit) as {w, h, px}. */
function pgm(buf) {
  const m = /^P5\s+(\d+)\s+(\d+)\s+255\s/.exec(buf.subarray(0, 64).toString('latin1'));
  assert.ok(m, 'PGM-Kopf');
  return { w: +m[1], h: +m[2], px: buf.subarray(m[0].length) };
}

const { initSync, read_codes } = await import(pathToFileURL(path.join(dir, 'scanread_wasm.js')).href);
initSync({ module: fs.readFileSync(path.join(dir, 'scanread_wasm_bg.wasm')) });

const pairs = (flat) => {
  const out = [];
  for (let i = 0; i + 1 < flat.length; i += 2) out.push({ format: flat[i], text: flat[i + 1] });
  return out;
};

test('reads the LCSC label of the microscope fixture (grey, halved)', () => {
  const g = pgm(zlib.gunzipSync(fs.readFileSync(path.join(fixtures, 'qr-lcsc-ws2812s-half.pgm.gz'))));
  assert.deepEqual([g.w, g.h], [400, 300]);
  // continuous reading (plain pass) and the button (thorough, full resolution)
  assert.deepEqual(pairs(read_codes(g.px, g.w, g.h, false, 0, 0)), [{ format: 'qrcode', text: LCSC_WS2812S }]);
  assert.deepEqual(pairs(read_codes(g.px, g.w, g.h, true, 4096, 3000)), [{ format: 'qrcode', text: LCSC_WS2812S }]);
});

test('an empty frame and a wrong size read nothing', () => {
  const w = 320, h = 240;
  assert.deepEqual(read_codes(new Uint8Array(w * h).fill(128), w, h, true, 4096, 3000), []);
  assert.deepEqual(read_codes(new Uint8Array(10), w, h, false, 0, 0), []);
});
