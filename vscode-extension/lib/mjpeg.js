// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

/**
 * Incremental parser for an MJPEG answer (multipart/x-mixed-replace).
 *
 * Each part is: optional CRLFs or padding, the boundary line, headers, an empty
 * line, then exactly Content-Length bytes of JPEG. Chunks may split anywhere
 * (inside the boundary, the headers, the CRLFCRLF or the picture). Chunks are kept
 * in a list and only joined when a whole part is there, so a big picture is not
 * copied once per chunk.
 */
class MjpegParser {
  /**
   * @param {(jpeg: Buffer) => void} onFrame called once per complete picture
   * @param {{ maxHeader?: number, maxFrame?: number }} [opts]
   */
  constructor(onFrame, opts = {}) {
    this.onFrame = onFrame;
    this.maxHeader = opts.maxHeader ?? 4096;
    this.maxFrame = opts.maxFrame ?? 16 * 1024 * 1024;
    /** @type {Buffer[]} */
    this.chunks = [];
    this.size = 0;
    /** bytes of the picture still awaited; 0 while reading headers */
    this.need = 0;
  }

  /** @param {Buffer} chunk */
  push(chunk) {
    if (!chunk.length) return;
    this.chunks.push(chunk);
    this.size += chunk.length;
    for (;;) {
      if (!this.need) {
        const head = this.peek(Math.min(this.size, this.maxHeader));
        const end = head.indexOf('\r\n\r\n');
        if (end < 0) {
          if (this.size < this.maxHeader) return; // headers not complete yet
          // a full header window without an end: junk. Drop up to the last boundary
          // start ("--") in the window (a part may begin there), else the window but its
          // last 3 bytes (a split CRLFCRLF), and scan the rest that is already here.
          const b = head.lastIndexOf('--');
          this.take(b > 0 ? b : this.maxHeader - 3);
          continue;
        }
        const text = head.subarray(0, end).toString('latin1');
        this.take(end + 4);
        const m = /content-length:\s*(\d+)/i.exec(text);
        if (!m) continue; // padding / bare CRLFs / a part without length: skip
        const n = Number(m[1]);
        if (n <= 0 || n > this.maxFrame) continue;
        this.need = n;
      }
      if (this.size < this.need) return;
      const jpeg = this.take(this.need);
      this.need = 0;
      this.onFrame(jpeg);
    }
  }

  /** Forget a half-read part (after a reconnect). */
  reset() {
    this.chunks = [];
    this.size = 0;
    this.need = 0;
  }

  /**
   * The first n bytes, joined (headers only: small).
   * @param {number} n
   */
  peek(n) {
    if (this.chunks.length && this.chunks[0].length >= n) return this.chunks[0].subarray(0, n);
    return Buffer.concat(this.chunks, Math.min(n, this.size)).subarray(0, n);
  }

  /**
   * Removes and returns the first n bytes as one buffer.
   * @param {number} n
   */
  take(n) {
    /** @type {Buffer[]} */
    const parts = [];
    let left = n;
    while (left > 0) {
      const c = this.chunks[0];
      if (c.length <= left) {
        parts.push(c);
        this.chunks.shift();
        left -= c.length;
      } else {
        parts.push(c.subarray(0, left));
        this.chunks[0] = c.subarray(left);
        left = 0;
      }
    }
    this.size -= n;
    return parts.length === 1 ? parts[0] : Buffer.concat(parts, n);
  }
}

module.exports = { MjpegParser };
