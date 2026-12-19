// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { htmlToMarkdown, relativeImage } from './wikiMarkdown.js';

test('relative pictures stay pictures in the project wiki only', () => {
  const html = '<p><img src="bilder/a.png" alt="A"> <img src="../bilder/b.png" alt="B"></p>';
  assert.equal(htmlToMarkdown(html, { relativeImages: true }), '![A](bilder/a.png) ![B](../bilder/b.png)');
  // the knowledge base: the server would not show them
  assert.equal(htmlToMarkdown(html), 'A B');
  assert.equal(htmlToMarkdown('<p><img src="javascript:alert(1)" alt="X"></p>', { relativeImages: true }), 'X');
  for (const ok of ['bilder/a.png', '../b.png', 'a b.png']) assert.ok(relativeImage(ok), ok);
  for (const bad of ['/x.png', '//h/x.png', 'http://h/x.png', 'data:image/png;base64,AA', '#x', 'a\\b.png', '']) assert.ok(!relativeImage(bad), bad);
});
