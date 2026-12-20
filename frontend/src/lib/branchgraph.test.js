// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import test from 'node:test';
import assert from 'node:assert/strict';
import { branchGraph, forkVersion, tagLine, newerFirst } from './branchgraph.js';

const ver = (id, line, tag, datum, extra = {}) => ({ row: { id, datum }, line, tag, commit: `c${id}aaaaaaa`, tag_present: true, ...extra });
const main = { name: 'main', main: true, branch: 'main', head: 'h0' };
const rpi = (base, extra = {}) => ({ name: 'RPI', main: false, branch: 'variante/RPI', base, head: 'h1', created_at: '2026-12-10 10:00:00', ...extra });
const seg = (r, k) => r.segs.get(k) ?? null;

test('tags name their line', () => {
  assert.equal(tagLine('v1.1-B'), 'main');
  assert.equal(tagLine('v1.0-RPI-A'), 'rpi');
  assert.equal(tagLine('v1.0-RPI-2-A'), 'rpi-2');
  assert.equal(tagLine('main'), null);
  assert.equal(tagLine(''), null);
});

test('newest first, by date then id', () => {
  const a = ver(1, 'main', 'v1.0-A', '2026-12-01'), b = ver(2, 'main', 'v1.0-B', '2026-12-01'), c = ver(3, 'main', 'v1.1-A', '2026-12-05');
  assert.deepEqual([a, b, c].sort(newerFirst).map((v) => v.row.id), [3, 2, 1]);
});

test('one line: a straight lane from the head through every revision', () => {
  const vs = [ver(1, 'main', 'v1.0-A', '2026-12-01'), ver(2, 'main', 'v1.0-B', '2026-12-03')];
  const g = branchGraph([main], vs);
  assert.equal(g.lanes, 1);
  assert.deepEqual(g.rows.map((r) => r.kind), ['head', 'rev', 'rev']);
  assert.deepEqual(g.rows.map((r) => r.v?.row.id ?? null), [null, 2, 1]);
  assert.deepEqual(seg(g.rows[0], 0), { up: false, down: true });
  assert.deepEqual(seg(g.rows[1], 0), { up: true, down: true });
  assert.deepEqual(seg(g.rows[2], 0), { up: true, down: false });
});

test('a variant forks from its base tag (Rev. B) and runs up to its head', () => {
  const vs = [
    ver(1, 'main', 'v1.1-A', '2026-12-01'),
    ver(2, 'main', 'v1.1-B', '2026-12-03'),
    ver(3, 'main', 'v1.1-C', '2026-12-12'),
    ver(4, 'RPI', 'v1.1-RPI-A', '2026-12-14'),
  ];
  const g = branchGraph([main, rpi('v1.1-B')], vs);
  // rows: head main, head RPI, 4 (RPI), 3, 2 (fork), 1
  assert.deepEqual(g.rows.map((r) => (r.kind === 'head' ? `H${r.lane}` : r.v.row.id)), ['H0', 'H1', 4, 3, 2, 1]);
  assert.equal(g.rows[4].v.tag, 'v1.1-B');
  assert.deepEqual(g.rows[4].forks, [1]);
  assert.equal(seg(g.rows[4], 1), null, 'the fork row draws the curve, not the lane');
  assert.deepEqual(seg(g.rows[1], 1), { up: false, down: true });
  assert.deepEqual(seg(g.rows[2], 1), { up: true, down: true });
  assert.deepEqual(seg(g.rows[3], 1), { up: true, down: true });
  assert.equal(seg(g.rows[5], 1), null, 'nothing below the fork');
  // main passes the variant's head row and its revision
  assert.deepEqual(seg(g.rows[1], 0), { up: true, down: true });
  assert.deepEqual(seg(g.rows[5], 0), { up: true, down: false });
  assert.equal(g.rows[2].lane, 1);
});

test('fork by base commit, by line head at creation time, and from a hidden revision', () => {
  const vs = [ver(1, 'main', 'v1.0-A', '2026-12-01'), ver(2, 'main', 'v1.0-B', '2026-12-08'), ver(3, 'main', 'v1.0-C', '2026-12-15')];
  // base commit of revision 1 (short form)
  assert.equal(forkVersion(rpi('main', { base_commit: 'c1aaa' }), vs), vs[0]);
  // the head of main on 2026-12-10: the newest main revision at or before it (B)
  let g = branchGraph([main, rpi('main')], vs);
  assert.deepEqual(g.rows.find((r) => r.forks.length)?.v.row.id, 2);
  // created before any revision: the start of the main lane
  g = branchGraph([main, rpi('main', { created_at: '2026-11-01 08:00:00' })], vs);
  assert.deepEqual(g.rows.find((r) => r.forks.length)?.v.row.id, 1);
  // base tag of a cancelled revision that is hidden: the nearest shown one before it
  const hidden = ver(9, 'main', 'v1.0-X', '2026-12-09', { cancelled: true });
  g = branchGraph([main, rpi('v1.0-X')], vs, [...vs, hidden]);
  assert.deepEqual(g.rows.find((r) => r.forks.length)?.v.row.id, 2);
  // shown: the fork is the cancelled revision itself
  g = branchGraph([main, rpi('v1.0-X')], [...vs, hidden]);
  assert.deepEqual(g.rows.find((r) => r.forks.length)?.v.row.id, 9);
});

test('a variant of a variant forks from the variant lane; no base, no fork', () => {
  const vs = [ver(1, 'main', 'v1.0-A', '2026-12-01'), ver(2, 'RPI', 'v1.0-RPI-A', '2026-12-05')];
  const sub = { name: 'RPI2', main: false, branch: 'variante/RPI2', base: 'v1.0-RPI-A', created_at: '2026-12-06' };
  const g = branchGraph([main, rpi('v1.0-A'), sub], vs);
  const fork2 = g.rows.find((r) => r.forks.includes(2));
  assert.equal(fork2.v.row.id, 2);
  assert.equal(g.rows.find((r) => r.forks.includes(1)).v.row.id, 1);
  // a variant without any parent revision: only its head
  const lone = branchGraph([main, rpi('main')], []);
  assert.deepEqual(lone.rows.map((r) => r.forks.length), [0, 0]);
  assert.deepEqual(seg(lone.rows[1], 1), { up: false, down: false });
  assert.deepEqual(seg(lone.rows[1], 0), null);
});

test('without lines (no repository) the revisions sit on one lane without head row', () => {
  const g = branchGraph([], [ver(1, 'main', null, '2026-12-01'), ver(2, 'main', null, '2026-12-02')]);
  assert.equal(g.lanes, 1);
  assert.deepEqual(g.rows.map((r) => r.kind), ['rev', 'rev']);
  assert.deepEqual(seg(g.rows[0], 0), { up: false, down: true });
  assert.deepEqual(seg(g.rows[1], 0), { up: true, down: false });
  assert.deepEqual(branchGraph([], []).rows, []);
});

test('fork by date: only parent revisions older than the variant\'s own (dates without time)', () => {
  // main A 12-01; RPI created 12-10 from main (no base commit match); RPI-A 12-10 (id 5); main B 12-10 (id 6)
  const vs = [ver(1, 'main', 'v1.0-A', '2026-12-01'), ver(5, 'RPI', 'v1.0-RPI-A', '2026-12-10'), ver(6, 'main', 'v1.0-B', '2026-12-10')];
  const g = branchGraph([main, rpi('main', { base_commit: 'ffff' })], vs);
  assert.deepEqual(g.rows.map((r) => (r.kind === 'head' ? `H${r.lane}` : r.v.row.id)), ['H0', 'H1', 6, 5, 1]);
  const fork = g.rows.find((r) => r.forks.includes(1));
  assert.equal(fork.v.row.id, 1, 'the fork is at A, not at B (same day, but above RPI-A)');
  assert.equal(seg(fork, 1), null);
  assert.deepEqual(seg(g.rows[3], 1), { up: true, down: true });
});

test('a fork above the variant\'s oldest revision is drawn all the same', () => {
  // base tag B dated after the variant's own revision (data out of order)
  const vs = [ver(1, 'main', 'v1.0-A', '2026-12-01'), ver(2, 'RPI', 'v1.0-RPI-A', '2026-12-02'), ver(3, 'main', 'v1.0-B', '2026-12-05')];
  const g = branchGraph([main, rpi('v1.0-B')], vs);
  const f = g.rows.find((r) => r.forks.includes(1));
  assert.equal(f.v.row.id, 3);
  // the lane runs on to RPI-A
  const ra = g.rows.findIndex((r) => r.v?.row.id === 2);
  assert.deepEqual(seg(g.rows[ra], 1), { up: true, down: false });
});

test('a deleted parent line: the fork goes to the main lane', () => {
  // RPI2 was branched from RPI, which is deleted; RPI's revision sits on the main lane
  const vs = [ver(1, 'main', 'v1.0-A', '2026-12-01'), ver(2, 'RPI', 'v1.0-RPI-A', '2026-12-03')];
  const sub = { name: 'RPI2', main: false, branch: 'variante/RPI2', base: 'RPI', created_at: '2026-12-06' };
  const g = branchGraph([main, sub], vs);
  assert.equal(g.rows.find((r) => r.v?.row.id === 2).lane, 0);
  const f = g.rows.find((r) => r.forks.includes(1));
  assert.equal(f.v.row.id, 2);
  // hidden base revision of a deleted line too
  const hidden = ver(9, 'GONE', 'v1.0-GONE-A', '2026-12-02', { cancelled: true });
  const g2 = branchGraph([main, { ...sub, base: 'v1.0-GONE-A' }], vs, [...vs, hidden]);
  assert.equal(g2.rows.find((r) => r.forks.includes(1)).v.row.id, 1);
});
