// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Compartment grid of a box (see src/domain/fachraster.rs): the grid from Groesse
// ("8x6" = 8 columns × 6 rows, numbered row by row from the top left), plus
// blocked compartments (keep their number, hold nothing), joins (rectangle from
// top left a to bottom right b, one compartment numbered a) and compartments
// split front/back (places <nr>v and <nr>h).

const list = (s) => String(s ?? '').split(/[\s,;]+/).filter(Boolean);

/** Reads the stored texts of a box row (gesperrt, verbunden, geteilt). */
export function parseLayout(box) {
  const gesperrt = new Set();
  for (const p of list(box?.gesperrt)) {
    const [a, b] = p.split('-').map(Number);
    for (let i = a; i <= (b || a); i++) if (i > 0) gesperrt.add(i);
  }
  const verbunden = list(box?.verbunden).map((p) => p.split('-').map(Number)).filter(([a, b]) => a > 0 && b > a);
  const geteilt = new Set(list(box?.geteilt).map(Number).filter((n) => n > 0));
  return { gesperrt, verbunden, geteilt };
}

/**
 * The compartments' own designations of a box row (fachnamen {"43": "ESP8266"}, see
 * src/domain/fachraster.rs): a Map compartment number → text, one per physical drawer.
 */
export function parseNames(box) {
  const out = new Map();
  for (const [k, v] of Object.entries(box?.fachnamen ?? {})) {
    const n = Number(k), text = String(v ?? '').trim();
    if (n > 0 && text) out.set(n, text);
  }
  return out;
}

/** The texts to store ("44 45 46", "3-4 11-13", "15 16"). */
export function layoutTexts(l) {
  const nums = (s) => [...s].sort((a, b) => a - b).join(' ');
  return {
    gesperrt: nums(l.gesperrt),
    verbunden: [...l.verbunden].sort((x, y) => x[0] - y[0]).map(([a, b]) => `${a}-${b}`).join(' '),
    geteilt: nums(l.geteilt),
  };
}

const pos = (nr, cols) => ({ r: Math.floor((nr - 1) / cols), c: (nr - 1) % cols });

/** Compartment numbers of the join a–b. */
export function members(a, b, cols) {
  const p = pos(a, cols), q = pos(b, cols);
  const out = [];
  for (let r = p.r; r <= q.r; r++) for (let c = p.c; c <= q.c; c++) out.push(r * cols + c + 1);
  return out;
}

/** The join a–b spanned by two compartments clicked in any order. */
export function rect(x, y, cols) {
  const p = pos(x, cols), q = pos(y, cols);
  const r0 = Math.min(p.r, q.r), r1 = Math.max(p.r, q.r), c0 = Math.min(p.c, q.c), c1 = Math.max(p.c, q.c);
  return [r0 * cols + c0 + 1, r1 * cols + c1 + 1];
}

/** A join a–b that is a proper rectangle inside a grid of cols × rows. */
export function validJoin([a, b], cols, rows) {
  return a >= 1 && b > a && b <= cols * rows && (b - 1) % cols >= (a - 1) % cols;
}

/** The layout reduced to what exists in a grid of cols × rows (after the box size changed). */
export function fitLayout(l, cols, rows) {
  const n = cols * rows;
  const taken = new Set();
  const verbunden = l.verbunden.filter((j) => {
    if (!validJoin(j, cols, rows)) return false;
    const m = members(j[0], j[1], cols);
    if (m.some((x) => taken.has(x))) return false; // overlaps an earlier join after a column change
    m.forEach((x) => taken.add(x));
    return true;
  });
  const covered = new Set(verbunden.flatMap(([a, b]) => members(a, b, cols).slice(1)));
  return {
    gesperrt: new Set([...l.gesperrt].filter((x) => x <= n && !covered.has(x))),
    verbunden,
    geteilt: new Set([...l.geteilt].filter((x) => x <= n && !covered.has(x) && !l.gesperrt.has(x))),
  };
}

/**
 * The rectangle spanned by compartments x and y, grown until every join it
 * touches lies wholly inside (dragging from or across a joined compartment).
 */
export function growRect(x, y, l, cols) {
  let [a, b] = rect(x, y, cols);
  for (let changed = true; changed;) {
    changed = false;
    const ms = new Set(members(a, b, cols));
    for (const [p, q] of l.verbunden) {
      const jm = members(p, q, cols);
      if (jm.some((m) => ms.has(m)) && !jm.every((m) => ms.has(m))) {
        [a, b] = bounding(a, b, p, q, cols);
        changed = true;
        break;
      }
    }
  }
  return [a, b];
}

// bounding rectangle of the rectangles a–b and p–q
function bounding(a, b, p, q, cols) {
  const P = [a, b, p, q].map((n) => pos(n, cols));
  const r0 = Math.min(...P.map((x) => x.r)), r1 = Math.max(...P.map((x) => x.r));
  const c0 = Math.min(...P.map((x) => x.c)), c1 = Math.max(...P.map((x) => x.c));
  return [r0 * cols + c0 + 1, r1 * cols + c1 + 1];
}

/** The join containing compartment nr, if any. */
export function joinOf(l, nr, cols) {
  return l.verbunden.find(([a, b]) => members(a, b, cols).includes(nr)) ?? null;
}

/** Compartment number and half of a Lagernr ("07" → {nr: 7, half: ''}, "15v" → {nr: 15, half: 'v'}). */
export function fachOf(lagernr) {
  const m = /^\s*(\d+)\s*([vh])?\s*$/i.exec(String(lagernr ?? ''));
  return m ? { nr: Number(m[1]), half: (m[2] ?? '').toLowerCase() } : null;
}

/**
 * Drawers of a grid with the layout applied: one per compartment except those
 * covered by a join; each with its grid position and span, `blocked`, and for a
 * split one `halves` [{ nr: '15v', items }, { nr: '15h', items }].
 */
export function drawers(cols, rows, layout) {
  const l = fitLayout(layout, cols, rows);
  const width = Math.max(2, String(cols * rows).length);
  const nrText = (n) => String(n).padStart(width, '0');
  const covered = new Set();
  const span = new Map();
  for (const [a, b] of l.verbunden) {
    const m = members(a, b, cols);
    m.slice(1).forEach((x) => covered.add(x));
    const p = pos(a, cols), q = pos(b, cols);
    span.set(a, { w: q.c - p.c + 1, h: q.r - p.r + 1 });
  }
  const out = [];
  for (let n = 1; n <= cols * rows; n++) {
    if (covered.has(n)) continue;
    const p = pos(n, cols);
    const s = span.get(n) ?? { w: 1, h: 1 };
    const d = { n, nr: nrText(n), col: p.c + 1, row: p.r + 1, w: s.w, h: s.h, blocked: l.gesperrt.has(n), items: [], halves: null };
    if (l.geteilt.has(n) && !d.blocked) d.halves = ['v', 'h'].map((x) => ({ half: x, nr: d.nr + x, items: [] }));
    out.push(d);
  }
  return out;
}

/**
 * Puts the contents of a box into its drawers (from drawers()): an entry goes to the drawer
 * its Lagernr names, in a split drawer to its half. Sets per drawer `items` (a split one:
 * front half first), `label` (the first contents label), `name` (its own designation from
 * `names`, one for both halves) and per half `label`. Returns the entries that fit no drawer.
 */
export function fillDrawers(cells, contents, names = new Map()) {
  const byN = new Map(cells.map((c) => [c.n, c]));
  const rest = [];
  for (const e of contents) {
    const f = fachOf(e.lagernr);
    const c = f && byN.get(f.nr);
    const half = c?.halves?.find((x) => x.half === f.half);
    if (c && !c.blocked && (half || (!c.halves && !f.half))) { c.items.push(e); half?.items.push(e); }
    else rest.push(e);
  }
  const labelOf = (x) => x.items.map((e) => e.bezeichnung?.trim()).find(Boolean) ?? '';
  for (const c of cells) {
    // a split drawer: front half first (the contents come sorted by number, "13h" before
    // "13v"), as the server does for the drawer label
    if (c.halves) c.items = c.halves.flatMap((x) => x.items);
    c.label = labelOf(c);
    c.name = c.blocked ? '' : (names.get(c.n) ?? '');
    for (const x of c.halves ?? []) x.label = labelOf(x);
  }
  return rest;
}

/** What the contents suggest for a drawer (or a half): its contents label, else the parts in it. */
export const derivedText = (c) => c.label || [...new Set(c.items.map((e) => e.bauteil))].join(', ');

/** A drawer's text: its own stored designation, else what its contents suggest. */
export const drawerText = (c) => c.name || derivedText(c);

/**
 * The fields of the compartment labels: one per physical drawer with its plain number, also
 * for a split one (never one per half, "43v"/"43h"); none for a blocked drawer. `n` and
 * `stored` let the print dialog save changed texts back as the drawers' designations.
 */
export function fachLabelCells(cells) {
  return cells.filter((c) => !c.blocked).map((c) => ({ nr: c.nr, n: c.n, text: drawerText(c), stored: c.name || null }));
}

/** The compartment label printed from a drawer's own window: that one drawer, by its plain number. */
export const drawerLabelPick = (c) => [c.nr];

/** Longest designation of a compartment (characters), as the server keeps it (MAX_NAME). */
export const NAME_MAX = 100;

/**
 * The texts of the compartment label fields when the print dialog opens (number → trimmed
 * text), taken from the same snapshot the dialog edits: what counts as "changed" later. A
 * reload of the caller's data while the dialog is open must not make texts look changed.
 */
export function nameBaseline(cells) {
  return new Map((cells ?? []).map((c) => [c.nr, String(c.text ?? '').trim()]));
}

/**
 * The fields whose text differs from `baseline` and is to be saved as the drawer's
 * designation: only real drawers (n > 0); an emptied field only where one is stored (it
 * removes it). Returns `{ namen, tooLong }`: namen { n: text | null } for the server, tooLong
 * the numbers of fields over `max` characters (printed, but not saved).
 */
export function namesToSave(cells, baseline, max = NAME_MAX) {
  const namen = {};
  const tooLong = [];
  for (const c of cells ?? []) {
    const text = String(c.text ?? '').trim();
    if (!(c.n > 0) || text === (baseline.get(c.nr) ?? '') || (!text && !c.stored)) continue;
    if ([...text].length > max) tooLong.push(c.nr);
    else namen[c.n] = text || null;
  }
  return { namen, tooLong };
}

/** The baseline after `namen` (from namesToSave) were stored for `cells`. */
export function baselineAfterSave(baseline, cells, namen) {
  const out = new Map(baseline);
  for (const c of cells ?? []) if (c.n in namen) out.set(c.nr, namen[c.n] ?? '');
  return out;
}
