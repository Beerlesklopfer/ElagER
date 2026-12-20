// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Branch graph of the revisions tab: one lane per line (main and the variants,
// git branches variante/<Name>), a dot per revision on its lane, newest on top,
// and a fork from the revision a variant was branched from. Pure functions (no
// Svelte), so the lane and fork computation is tested on its own.
//
// Rows from top to bottom: first one head row per line (the branch head, where
// the per-line actions sit), then the revisions of all lines, newest first.
// Every row knows for every lane whether a line runs from the top of the row to
// the dot height (`up`) and from there to the bottom (`down`); a fork row knows
// the lanes that leave its dot upwards (`forks`).

const key = (s) => String(s || 'main').toLowerCase();
/** Line key of a line object (`main` or the variant's name). */
export const lineKey = (l) => (!l || l.main ? 'main' : key(l.name));

/** Newer first: by date (text, ISO), then by row id. */
export function newerFirst(a, b) {
  const da = String(a.row?.datum ?? ''), db = String(b.row?.datum ?? '');
  if (da !== db) return da < db ? 1 : -1;
  return (b.row?.id ?? 0) - (a.row?.id ?? 0);
}

/** Line a tag belongs to by the scheme: `v1.0-A` → main, `v1.0-RPI-2-A` → rpi-2; else null. */
export function tagLine(tag) {
  const m = /^v[^-]+-(.+)$/.exec(String(tag || ''));
  if (!m) return null;
  const i = m[1].lastIndexOf('-');
  return i > 0 ? key(m[1].slice(0, i)) : 'main';
}

const sameCommit = (a, b) => !!a && !!b && (a.startsWith(b) || b.startsWith(a));

/**
 * The revision a variant was branched from: its base tag, else the version at its
 * base commit; null when the base is a line head (or not known).
 */
export function forkVersion(line, versions) {
  if (!line || line.main) return null;
  if (line.base) {
    const t = versions.find((v) => v.tag && v.tag === line.base);
    if (t) return t;
  }
  if (line.base_commit) {
    const c = versions.find((v) => sameCommit(v.commit, line.base_commit) && key(v.line) !== lineKey(line));
    if (c) return c;
  }
  return null;
}

/**
 * Lane graph.
 * lines: the project's lines (main first), as the revisions overview gives them;
 * versions: the revisions shown (cancelled ones only when shown);
 * all: every revision (a fork may point at a hidden one), default `versions`.
 * Returns { lanes, rows }: rows[i] = { kind: 'head', line, lane } or
 * { kind: 'rev', v, lane }, each with `segs` (lane → { up, down }) and `forks`
 * (lanes whose line leaves this row's dot upwards).
 */
export function branchGraph(lines, versions, all = versions) {
  // without lines (no repository) one lane without head row
  const heads = !!lines?.length;
  const ls = heads ? lines : [{ name: 'main', main: true }];
  const lane = new Map(ls.map((l, i) => [lineKey(l), i]));
  // revisions of a line no longer listed (deleted variant) go on the main lane
  const laneOfV = (v) => lane.get(key(v.line)) ?? 0;
  const revs = [...versions].sort(newerFirst);
  const rows = [
    ...(heads ? ls.map((l, i) => ({ kind: 'head', line: l, lane: i })) : []),
    ...revs.map((v) => ({ kind: 'rev', v, lane: laneOfV(v) })),
  ];
  for (const r of rows) { r.segs = new Map(); r.forks = []; }
  const first = heads ? ls.length : 0;
  const rowOf = new Map(revs.map((v, i) => [v, first + i]));
  const rowsOfLane = (k) => rows.map((r, i) => (r.kind === 'rev' && r.lane === k ? i : -1)).filter((i) => i >= 0);

  // fork row of lane k (a revision row of another lane), or null; `last`: the
  // lowest row of lane k (its oldest own revision, else its head)
  function forkRow(l, k, last) {
    const fv = forkVersion(l, all);
    let parent, cutoff;
    if (fv) {
      if (rowOf.has(fv)) return rows[rowOf.get(fv)].lane === k ? null : rowOf.get(fv);
      // hidden (cancelled): the nearest shown revision of its line at or before it
      parent = lane.get(key(fv.line)) ?? 0;
      cutoff = (v) => newerFirst(fv, v) <= 0;
    } else {
      // the head of a line at creation time: `projektversion.datum` is a date only,
      // so a parent revision counts only when it is also older than the variant's
      // own revisions (below its oldest row)
      parent = lane.get(key(l.base)) ?? lane.get(tagLine(l.base)) ?? 0;
      const t = String(l.created_at ?? '');
      cutoff = (v, i) => i > last && (!t || String(v.row?.datum ?? '').slice(0, 10) <= t.slice(0, 10));
    }
    // a parent line that was deleted: its revisions sit on the main lane (laneOfV)
    if (parent === k) return null;
    const own = rowsOfLane(parent);
    if (!own.length) return null;
    // the start of the parent lane when no revision lies before the fork
    return own.find((i) => cutoff(rows[i].v, i)) ?? own[own.length - 1];
  }

  ls.forEach((l, k) => {
    const own = rowsOfLane(k);
    const head = heads ? k : own[0];
    if (head == null) return;
    const last = own.length ? own[own.length - 1] : head;
    const f = l.main ? null : forkRow(l, k, last);
    const end = f != null && f > last ? f : last;
    for (let i = head; i <= end; i++) {
      if (i === f && f === end) { rows[i].forks.push(k); continue; }
      rows[i].segs.set(k, { up: i > head, down: i < end });
    }
    // a fork above the variant's oldest revision (dates out of order): the curve
    // is drawn anyway, the lane runs on to its oldest revision
    if (f != null && f < last) rows[f].forks.push(k);
  });
  return { lanes: ls.length, rows };
}
