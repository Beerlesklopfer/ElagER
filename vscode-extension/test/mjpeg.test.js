// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const { MjpegParser } = require('../lib/mjpeg');
const { safeName } = require('../lib/names');

const jpeg = (n, size = 11) => {
  const b = Buffer.alloc(size, n);
  b[0] = 0xff; b[1] = 0xd8; b[size - 2] = 0xff; b[size - 1] = 0xd9;
  // a CRLFCRLF inside the picture must not confuse the parser
  if (size > 8) b.write('\r\n\r\n', 3, 'latin1');
  return b;
};
// exactly what the server writes (src/api.rs mjpeg_part)
const part = (j) => Buffer.concat([Buffer.from(`--elagerframe\r\nContent-Type: image/jpeg\r\nContent-Length: ${j.length}\r\n\r\n`), j, Buffer.from('\r\n')]);

function parseAll(chunks) {
  const got = [];
  const p = new MjpegParser((f) => got.push(Buffer.from(f)));
  for (const c of chunks) p.push(c);
  return got;
}

test('one stream: bare CRLF before the first part, three pictures, heartbeat repeat', () => {
  const a = jpeg(1), b = jpeg(2, 300), c = jpeg(3, 5000);
  const stream = Buffer.concat([Buffer.from('\r\n'), part(a), part(b), part(b), part(c)]);
  assert.deepEqual(parseAll([stream]), [a, b, b, c]);
});

test('split into two chunks at every byte position', () => {
  const a = jpeg(1), b = jpeg(2, 64);
  const stream = Buffer.concat([Buffer.from('\r\n'), part(a), part(b), part(b)]);
  for (let i = 0; i <= stream.length; i++) {
    const got = parseAll([stream.subarray(0, i), stream.subarray(i)]);
    assert.deepEqual(got, [a, b, b], `split at ${i}`);
  }
});

test('split into single bytes and into three chunks at all pairs', () => {
  const a = jpeg(7, 20), b = jpeg(8, 13);
  const stream = Buffer.concat([part(a), part(b)]);
  const bytes = [...stream].map((x) => Buffer.from([x]));
  assert.deepEqual(parseAll(bytes), [a, b]);
  for (let i = 0; i <= stream.length; i++) {
    for (let k = i; k <= stream.length; k++) {
      assert.deepEqual(parseAll([stream.subarray(0, i), stream.subarray(i, k), stream.subarray(k)]), [a, b], `${i}/${k}`);
    }
  }
});

test('padding: empty lines, a part without length, junk without headers', () => {
  const a = jpeg(1), b = jpeg(2);
  const stream = Buffer.concat([
    Buffer.from('\r\n\r\n\r\n'),
    part(a),
    Buffer.from('\r\n\r\n'),
    Buffer.from('--elagerframe\r\nX-Note: no length\r\n\r\n'),
    part(b),
  ]);
  assert.deepEqual(parseAll([stream]), [a, b]);
  // junk longer than the header limit is dropped, the next part still parses
  const junk = Buffer.alloc(10000, 0x41);
  assert.deepEqual(parseAll([junk, part(a)]), [a]);
});

test('resync: junk and a part in the same chunk, small header window', () => {
  const a = jpeg(1, 50);
  for (const junkLen of [10, 127, 128, 129, 200, 1000, 5000]) {
    const got = [];
    const p = new MjpegParser((f) => got.push(Buffer.from(f)), { maxHeader: 128 });
    // junk without CRLFCRLF, then a whole part, all in one chunk
    p.push(Buffer.concat([Buffer.alloc(junkLen, 0x41), part(a), part(a)]));
    assert.deepEqual(got, [a, a], `junk ${junkLen}`);
  }
});

test('reset forgets a half-read part', () => {
  const got = [];
  const p = new MjpegParser((f) => got.push(f));
  const a = jpeg(1, 100);
  p.push(part(a).subarray(0, 80));
  p.reset();
  p.push(part(a));
  assert.equal(got.length, 1);
  assert.deepEqual(Buffer.from(got[0]), a);
});

test('file names Claude can mention', () => {
  assert.equal(safeName('USB Microscope'), 'USB-Microscope');
  assert.equal(safeName('Lupe #2 "oben"'), 'Lupe-2-oben');
  assert.equal(safeName('Größe Übersicht'), 'Grosse-Ubersicht');
  assert.equal(safeName('###'), 'Kamera');
});
