// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { pageDir, relativeTo, picturesRelative, linkedPage, pageTitle, keepDraft, takeDraft, withReadKey, withoutReadKey, urlWithReadKey } from './projectWiki.js';

test('folders and relative paths', () => {
  assert.equal(pageDir('index'), '');
  assert.equal(pageDir('Platine/Aufbau'), 'Platine');
  assert.equal(relativeTo('', 'bilder/a.png'), 'bilder/a.png');
  assert.equal(relativeTo('Platine', 'bilder/a.png'), '../bilder/a.png');
  assert.equal(relativeTo('Platine', 'Platine/bilder/a.png'), 'bilder/a.png');
  assert.equal(relativeTo('a/b', 'a/c/x.png'), '../c/x.png');
});

test('pictures of the wiki become relative to the page', () => {
  const md = 'Text ![Schaltplan](/api/projects/7/wiki/files/bilder/Schaltplan%20Ausschnitt.png) und ![b](/api/projects/7/wiki/files/bilder/x\\(1\\).png "Titel")';
  assert.equal(picturesRelative(md, 7, 'index'), 'Text ![Schaltplan](bilder/Schaltplan%20Ausschnitt.png) und ![b](bilder/x\\(1\\).png "Titel")');
  assert.equal(picturesRelative('![a](/api/projects/7/wiki/files/bilder/a.png)', 7, 'Platine/Aufbau'), '![a](../bilder/a.png)');
  // another project, an older state, other pictures, links: unchanged
  for (const keep of ['![a](/api/projects/8/wiki/files/bilder/a.png)', '![a](/api/projects/7/wiki/files/bilder/a.png?version=3)', '![a](/api/photos/5)', '[a](/api/projects/7/wiki/files/bilder/a.png)']) {
    assert.equal(picturesRelative(keep, 7, 'index'), keep);
  }
});

function el(attrs) {
  return { getAttribute: (k) => attrs[k] ?? null };
}

test('links into the wiki', () => {
  assert.equal(linkedPage(el({ 'data-wikipage': 'Platine/Aufbau', href: '../Aufbau.md' })), 'Platine/Aufbau');
  assert.equal(linkedPage(el({ 'data-wiki': 'seite', href: '#/projects/7?wiki=L%C3%B6ten' })), 'Löten');
  assert.equal(linkedPage(el({ 'data-wiki': 'bauteil', href: '#/parts/5' })), null);
  assert.equal(linkedPage(el({ href: 'https://example.org' })), null);
  assert.equal(pageTitle('index', 'Start'), 'Start');
  assert.equal(pageTitle('a/b'), 'b');
});

test('drafts are kept once', () => {
  keepDraft(7, 'index', 'Entwurf');
  assert.equal(takeDraft(7, 'index'), 'Entwurf');
  assert.equal(takeDraft(7, 'index'), null);
});

test('read key only on wiki pictures', () => {
  const h = '<img src="/api/projects/7/wiki/files/bilder/a.png" alt="a"><img src="/api/projects/7/wiki/files/b.png?version=3" alt=""><img src="/api/photos/5">';
  assert.equal(withReadKey(h, ''), h);
  assert.equal(withReadKey(h, 'k&1'), '<img src="/api/projects/7/wiki/files/bilder/a.png?token=k%261" alt="a"><img src="/api/projects/7/wiki/files/b.png?version=3&amp;token=k%261" alt=""><img src="/api/photos/5">');
});

test('the read-only key never lands in the Markdown', () => {
  assert.equal(urlWithReadKey('/api/projects/7/wiki/files/bilder/a.png', 'k y'), '/api/projects/7/wiki/files/bilder/a.png?token=k%20y');
  assert.equal(urlWithReadKey('/x?version=3', 'k'), '/x?version=3&token=k');
  assert.equal(urlWithReadKey('/x', ''), '/x');
  const md = '![a](/api/projects/7/wiki/files/bilder/a.png?token=geheim) ![b](/api/projects/7/wiki/files/bilder/b.png?version=3&token=geheim "T") [l](https://x/?token=bleibt)';
  assert.equal(withoutReadKey(md), '![a](/api/projects/7/wiki/files/bilder/a.png) ![b](/api/projects/7/wiki/files/bilder/b.png?version=3 "T") [l](https://x/?token=bleibt)');
  // then relative to the page as usual
  assert.equal(picturesRelative(withoutReadKey('![a](/api/projects/7/wiki/files/bilder/a.png?token=k)'), 7, 'index'), '![a](bilder/a.png)');
});
