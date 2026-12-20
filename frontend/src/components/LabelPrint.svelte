<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Print the labels of a box (front label, contents list for the lid, compartment
  // labels), a project or the Kanban card of a variant. The server draws the labels
  // at the printer's resolution for the medium chosen (the same drawing the AI
  // prints with); the print preview shows every page as it comes out. Before
  // printing the server checks that the medium set up for this label is loaded.
  import { untrack, tick } from 'svelte';
  import Modal from './Modal.svelte';
  import PrintPreview from './PrintPreview.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { toast } from '../lib/toast.svelte.js';
  import { dots, mm, previewWarning } from '../lib/labels.js';
  import { nameBaseline, namesToSave, baselineAfterSave, NAME_MAX } from '../lib/fachraster.js';

  /**
   * kind: 'kiste' | 'inhalt' | 'fach' | 'projekt' | 'kanban' | 'reserve'; owner: { tabelle, id };
   * defaults: the texts; for 'inhalt' cols, rows, cells; for 'fach' cells
   * [{ nr, text, n, stored }] (n: the drawer number, stored: its saved designation, if any),
   * selected (the drawer numbers to print, null = all), keep (the choice of
   * drawers is restored from and kept for this box) and hint (a note shown above the drawer
   * list when nothing is preselected);
   * for 'kanban' title, rows [[label, value, short label]], note and code; 'reserve' (the bag in
   * the reserve store) likewise, its code is the QR code EL-R<reserve place>;
   * for 'kiste' and 'projekt' also code (QR code EL-K<box> / EL-P<project>).
   * onnames: called after compartment texts changed here were saved as the drawers'
   * designations (box compartment labels only)
   */
  let { open = $bindable(false), kind = 'kiste', owner, defaults = {}, onnames = null } = $props();

  let printers = $state([]);
  let printerId = $state(null);
  let area = $state(null); // { status, area } of the chosen printer
  let label = $state(null); // the saved label of this owner and kind, if any
  let check = $state(null); // { ok, meldung } for the saved label's medium
  let v = $state({});
  let lengthMm = $state(25);
  let outline = $state(true);
  let copies = $state(1);
  let remember = $state(true);
  let busy = $state(false);
  let asking = $state(false);
  let error = $state(null);
  let media = $state([]); // all media, for the choice
  let mediumSel = $state(null); // the medium the labels are laid out and printed for
  let marea = $state(null); // its print area: what is drawn
  let mseq = 0;
  let mediumError = $state(null); // the chosen medium has no known print area
  let seq = 0; // answers of an earlier printer or opening are dropped
  // compartment labels: field size (mm), fields across the tape, the drawers to print
  let fw = $state(27);
  let fh = $state(12);
  let turn = $state(false);
  // single labels on QL: text across the tape (normal) or along it (turned); null = default
  let orient = $state(null);
  // single labels on a sheet of paper (office printer): width and height in mm
  let sheetW = $state(100);
  let sheetH = $state(60);
  // cutting: after every label, every n, only at the end or not at all; PT half cut
  let cutMode = $state('jedes');
  let cutN = $state(2);
  let halfCut = $state(false);
  let picked = $state([]);
  // the preview pages from the server ({ w, h, png }) as the printer prints them
  let shown = $state.raw([]);
  let cellAt = []; // fach: where each printed cell sits, for picking in the preview
  let side = $state();

  // The settings the user changed in the last dialog of this kind (printer, medium,
  // frame, copies, sizes, cutting ...) are kept in the browser and preselected next time;
  // the texts are not. A label saved for the owner on the server still comes first. For
  // compartment labels the drawers picked are kept per box as well.
  const STORE = 'elager.print.v1';
  const readStore = (key) => { try { return key ? JSON.parse(localStorage.getItem(key) ?? 'null') : null; } catch { return null; } };
  const writeStore = (key, value) => { try { if (key) localStorage.setItem(key, JSON.stringify(value)); } catch { /* storage off */ } };
  const dropStore = (key) => { try { if (key) localStorage.removeItem(key); } catch { /* storage off */ } };
  // the keys are fixed when the dialog opens: a later change of kind or owner (the caller
  // reusing the dialog) must not write one kind's settings under another's key
  let memKey = null;
  let selKey = null;
  let mem = {}; // the remembered settings of this kind, read at opening
  const changed = new Set(); // the settings the user changed since the dialog opened
  let rev = $state(0); // bumped with every change of that set
  let fromMemory = $state(false); // the drawers picked were restored for this box
  let keepSel = $state(false); // the drawers picked are kept for this box
  const num = (x, lo, hi) => { const n = Number(x); return Number.isFinite(n) && n >= lo && n <= hi ? n : null; };
  const CUTS = ['jedes', 'alle', 'ende', 'kein'];
  const ORIENTS = ['quer', 'laengs'];

  const title = $derived(t(`print.title_${kind}`));
  // an office printer (CUPS queue): labels on sheets of paper, its medium's or A4
  const sheet = $derived(!!area?.blatt);
  const A4 = { serie: 'A4', dots: 2480, length: 3508, dpi: 300, breite: 210, laenge: 297 };
  const isSheetMedium = (m) => (m?.serie ?? '').trim().toUpperCase() === 'A4';
  // laid out for the medium chosen, whatever is loaded right now
  const geo = $derived(sheet ? (isSheetMedium(marea) ? marea : A4) : marea);
  // ready to print: the queue takes jobs, or the medium needed is loaded
  const ready = $derived(sheet ? area.blatt : check);
  const loaded = $derived(area?.status);
  const pt = $derived(String(geo?.serie ?? '').trim().toUpperCase() === 'PT');
  const fach = $derived(kind === 'fach');
  // the printable dots across the tape; for single labels the length along it (13–300 mm)
  const across = $derived(geo?.dots ?? 0);
  const along = $derived(geo ? (geo.length ?? dots(Math.min(300, Math.max(13, Number(lengthMm) || 0)), geo.dpi)) : 0);
  const cells = $derived(fach ? (v.cells ?? []).filter((c) => picked.includes(c.nr)) : []);
  // compartment labels of a box: texts changed here can be saved as the drawers' own
  // designations (stored with the box's grid); a cleared text removes a stored one
  let saveNames = $state(true);
  const canSaveNames = $derived(fach && owner?.tabelle === 'kiste');
  // the texts as the dialog opened (from the same snapshot as v), updated after saving: a
  // reload of the caller's data meanwhile neither reverts a rename nor makes texts "changed"
  let baseline = $state.raw(new Map());
  const pending = $derived(canSaveNames ? namesToSave(v.cells, baseline) : { namen: {}, tooLong: [] });
  const changedCount = $derived(Object.keys(pending.namen).length + pending.tooLong.length);
  // saves the changed texts (those over NAME_MAX characters are skipped with a warning, the
  // label still prints them); returns how many were saved
  async function storeNames() {
    const { namen, tooLong } = namesToSave(v.cells, baseline);
    if (tooLong.length) toast(t('print.names_too_long', { max: NAME_MAX, nrs: tooLong.join(', ') }), 'error');
    const n = Object.keys(namen).length;
    if (!n) return 0;
    await api.put(`/boxes/${owner.id}/raster`, { namen });
    baseline = baselineAfterSave(baseline, v.cells, namen);
    for (const c of v.cells ?? []) if (c.n in namen) c.stored = namen[c.n];
    await onnames?.();
    return n;
  }
  async function saveNamesNow() {
    error = null;
    try { const n = await storeNames(); if (n) toast(t('print.names_saved', { n })); } catch (e) { error = e.message; }
  }
  // default: a Kanban card lies with its long side level, the others across
  // a Kanban card and a reserve label share their layout (title, rows, note, code)
  const card = $derived(kind === 'kanban' || kind === 'reserve');
  const alongText = $derived(orient ? orient === 'laengs' : (card || kind === 'kiste') && along > across);

  // a box label is 55 mm long: along a narrow tape; where that fits across (62 mm)
  // it lies across, 25 mm long. Follows the medium until a length is saved.
  let boxAuto = $state(false);
  const boxLength = () => (geo && !geo.length && (geo.dots * 25.4) / geo.dpi >= 55 ? 25 : 55);
  // keyed on the tape's width and die-cut length: a status query gives a new area
  // object for the same medium and must not reset a length typed meanwhile
  const geoKey = $derived(geo ? `${geo.dots}/${geo.length ?? ''}/${geo.dpi}` : '');
  $effect(() => {
    if (boxAuto && geoKey) untrack(() => (lengthMm = boxLength()));
  });

  // fresh state each time the window opens; the settings remembered for this kind preselected
  $effect(() => {
    if (!open) { untrack(() => { rev = 0; changed.clear(); }); return; }
    untrack(() => {
      v = structuredClone($state.snapshot(defaults));
      baseline = nameBaseline(v.cells);
      memKey = `${STORE}.${kind}`;
      selKey = owner?.tabelle === 'kiste' ? `${STORE}.fach.kiste.${owner.id}` : null;
      keepSel = kind === 'fach' && !!defaults.keep && selKey != null;
      start(true);
    });
  });

  // the drawers picked by default: the remembered ones of this box that still exist, else
  // the caller's choice (filled or labelled drawers), else all
  function defaultPicks(useMemory) {
    const all = (defaults.cells ?? []).map((c) => c.nr);
    const stored = useMemory && keepSel ? readStore(selKey) : null;
    if (Array.isArray(stored)) {
      // "13v" / "13h" of an older choice mean drawer 13 (a split drawer has one label)
      const norm = (nr) => String(nr).trim().replace(/[vh]$/i, '').replace(/^0+(?=.)/, '').toLowerCase();
      const still = [...new Set(stored.map((nr) => all.find((a) => norm(a) === norm(nr))).filter((nr) => nr != null))];
      // a choice whose drawers are all gone falls back to the default
      if (!stored.length || still.length) { fromMemory = true; return still; }
    }
    fromMemory = false;
    return defaults.selected ?? all;
  }

  // the settings: remembered ones (validated) or the defaults; init() adds printer, medium
  // and sizes, the medium chosen its length and orientation (see below)
  function start(useMemory) {
    const m = useMemory ? readStore(memKey) : null;
    mem = m && typeof m === 'object' ? m : {};
    changed.clear();
    rev = 0;
    picked = fach ? defaultPicks(useMemory) : [];
    saveNames = true;
    copies = num(mem.copies, 1, 50) ?? 1;
    orient = null;
    cutMode = CUTS.includes(mem.cutMode) ? mem.cutMode : 'jedes';
    cutN = num(mem.cutN, 1, 255) ?? 2;
    halfCut = mem.halfCut === true;
    turn = mem.turn === true;
    // not remembered: the dialog always opens with it ticked
    remember = true;
    error = null;
    check = null;
    area = null;
    mediumSel = null;
    marea = null;
    shown = [];
    init();
  }

  // a setting changed by the user; choosing a printer chooses its medium too
  function mark(...keys) {
    for (const k of keys) changed.add(k);
    if (keys.includes('printer')) changed.add('medium');
    rev++;
  }

  // length and orientation belong to the medium they were set for
  const layoutOf = (id) => (id != null && mem.layout && typeof mem.layout === 'object' ? mem.layout[id] : null);
  $effect(() => {
    const id = mediumSel;
    if (!open || id == null || fach) return;
    untrack(() => {
      const l = layoutOf(id);
      if (!l) return;
      // a length saved with the owner's label or typed in this dialog stays
      const n = num(l.lengthMm, 13, 300);
      if (n != null && kind !== 'inhalt' && label?.hoehe == null && !changed.has('lengthMm')) { lengthMm = n; boxAuto = false; }
      if (ORIENTS.includes(l.orient) && !changed.has('orient')) orient = l.orient;
    });
  });

  // what is kept: only the settings the user changed (others follow the defaults, e.g. a
  // kind moved to another printer in the settings), merged into what was kept before
  $effect(() => {
    if (!open || !rev) return;
    const s = {};
    for (const k of changed) {
      if (k === 'printer') s.printer = keptPrinter(); // null: the one meant for the kind
      else if (k === 'medium') {
        if (asking) continue; // the printer's status is still coming: no medium yet
        const own = printers.find((p) => p.id === printerId)?.medium_id ?? null;
        s.medium = mediumSel === own ? null : mediumSel; // null: the printer's own or the loaded one
        s.mediumPrinter = printerId;
      } else if (k === 'outline') s.outline = outline;
      else if (k === 'copies') s.copies = num(copies, 1, 50);
      else if (k === 'cutMode') s.cutMode = cutMode;
      else if (k === 'cutN') s.cutN = num(cutN, 1, 255);
      else if (k === 'halfCut') s.halfCut = halfCut;
      else if (k === 'fw') s.fw = num(fw, 5, 300);
      else if (k === 'fh') s.fh = num(fh, 5, 300);
      else if (k === 'turn') s.turn = turn;
      // a sheet's size comes from the box kind's lid where it has one; a contents list's
      // height follows its rows
      else if (k === 'sheetW' && !defaults.lid) s.sheetW = num(sheetW, 10, 1000);
      else if (k === 'sheetH' && !defaults.lid && kind !== 'inhalt') s.sheetH = num(sheetH, 10, 1000);
    }
    // length (not for a contents list: it follows its rows) and orientation per medium
    if ((changed.has('lengthMm') || changed.has('orient')) && mediumSel != null) {
      const l = { ...(layoutOf(mediumSel) ?? {}) };
      if (changed.has('lengthMm') && kind !== 'inhalt') l.lengthMm = boxAuto ? null : num(lengthMm, 13, 300);
      if (changed.has('orient')) l.orient = orient;
      s.layout = { ...(mem.layout ?? {}), [mediumSel]: l };
    }
    const key = memKey;
    untrack(() => {
      mem = { ...mem, ...s };
      writeStore(key, mem);
    });
  });

  // forget the remembered settings (and this box's drawers): back to the defaults
  function resetMemory() {
    dropStore(memKey);
    if (keepSel) dropStore(selKey);
    start(false);
  }

  const uses = (p, k) => String(p.verwendung ?? '').split(/[,; ]/).map((x) => x.trim().toLowerCase()).includes(k);
  // reserve labels go to the Kanban printer while no printer is meant for them (as on the server)
  const meant = (p) => uses(p, kind) || (kind === 'reserve' && !printers.some((q) => uses(q, 'reserve')) && uses(p, 'kanban'));
  // the printer is kept with the label only where it differs from the one
  // meant for its kind: moving a kind in the settings then moves its labels
  // several printers for this kind: the one with the chosen medium set up, else
  // none (the user chooses; never the first by chance)
  const bestMeant = () => {
    const m = printers.filter(meant);
    if (m.length === 1) return m[0];
    const fit = m.filter((p) => mediumSel != null && p.medium_id === mediumSel);
    return fit.length === 1 ? fit[0] : null;
  };
  // kept with the label: a printer other than the only one meant for the kind;
  // with several meant, only one the user chose (or the label had already), so a
  // preselection is never pinned and moving a kind in the settings moves its labels
  const keptPrinter = () => {
    const m = printers.filter(meant);
    if (m.length === 1) return m[0].id === printerId ? null : printerId;
    if (m.length > 1 && m.some((p) => p.id === printerId)) return changed.has('printer') || label?.drucker_id === printerId ? printerId : null;
    return printerId;
  };

  async function init() {
    const n = ++seq;
    try {
      const [ps, ls, md] = await Promise.all([api.get('/printers'), api.get(`/labels/${owner.tabelle}/${owner.id}`).catch(() => []), api.get('/printers/media').catch(() => [])]);
      if (n !== seq) return;
      media = md;
      printers = ps.filter((p) => p.aktiv !== 0);
      label = ls.find((l) => l.art === kind) ?? null;
      if (label?.medium_id) mediumSel = label.medium_id;
      // the owner's saved label first, then the settings remembered for this kind
      const memOutline = typeof mem.outline === 'boolean' ? mem.outline : null;
      if (fach) {
        fw = label?.breite ?? num(mem.fw, 5, 300) ?? 27;
        fh = label?.hoehe ?? num(mem.fh, 5, 300) ?? 12;
        outline = label?.umriss != null ? !!label.umriss : (memOutline ?? true);
      } else {
        // a box label saved with the former default 25 mm follows the medium too
        if (kind === 'kiste' && label?.hoehe === 25) label = { ...label, hoehe: null };
        lengthMm = label?.hoehe ?? (kind === 'inhalt' ? 12 * (defaults.rows ?? 4) + (defaults.title ? 6 : 0) : kind === 'projekt' ? 30 : kind === 'kanban' ? 30 : kind === 'reserve' ? 40 : kind === 'kiste' ? boxLength() : 25);
        boxAuto = kind === 'kiste' && label?.hoehe == null;
        // on a sheet: the lid of the box's kind, else the remembered size, else the
        // server's defaults (the saved length belongs to the label printer)
        sheetW = defaults.lid?.[0] ?? num(mem.sheetW, 10, 1000) ?? (kind === 'inhalt' ? 100 : 62);
        sheetH = defaults.lid?.[1] ?? (kind === 'inhalt' ? null : num(mem.sheetH, 10, 1000)) ?? (kind === 'inhalt' ? 12 * (defaults.rows ?? 4) + (defaults.title ? 6 : 0) : kind === 'projekt' || kind === 'kanban' ? 30 : kind === 'reserve' ? 40 : 25);
        outline = label?.umriss != null ? !!label.umriss : (memOutline ?? kind !== 'projekt');
      }
      // the printer saved with the label, else the one last used for this kind (if it
      // still exists), else the one meant for its kind; no guess: an office printer
      // picked by chance would print a sheet
      const pref = label
        ? (printers.find((p) => label.drucker_id && p.id === label.drucker_id) ?? printers.find((p) => mem.printer != null && p.id === mem.printer) ?? bestMeant())
        : (printers.find((p) => mem.printer != null && p.id === mem.printer) ?? bestMeant());
      printerId = pref?.id ?? null;
      if (printerId) await ask();
    } catch (e) { error = e.message; }
  }

  // the printer's status: what is loaded (shown, and checked against the medium chosen)
  async function ask() {
    if (!printerId) return;
    const n = ++seq;
    asking = true;
    error = null;
    check = null;
    try {
      const a = await api.get(`/printers/${printerId}/area`);
      if (n !== seq) return;
      area = a;
      const own = printers.find((p) => p.id === printerId)?.medium_id ?? null;
      // the medium remembered for this kind, if it was chosen for this printer and still exists
      const memMedium = mem.medium != null && mem.mediumPrinter === printerId ? media.find((m) => m.id === mem.medium) : null;
      if (a.blatt) {
        // a sheet: paper from the table (series A4) if one is set up, else A4
        const ok = (id) => isSheetMedium(media.find((m) => m.id === id));
        mediumSel = ok(mediumSel) ? mediumSel : ok(label?.medium_id) ? label.medium_id : ok(memMedium?.id) ? memMedium.id : ok(own) ? own : null;
        return;
      }
      if (isSheetMedium(media.find((m) => m.id === mediumSel))) mediumSel = null;
      // first status: the medium set up for the label, else the printer's own if it
      // matches what is loaded, else the first match, else the printer's own
      if (mediumSel == null) {
        const matches = a.status?.medien ?? [];
        // a paper medium saved for the label does not go on a label printer
        const saved = isSheetMedium(media.find((m) => m.id === label?.medium_id)) ? null : (label?.medium_id ?? null);
        // likewise a remembered paper medium (the printer was an office one then)
        const last = memMedium && !isSheetMedium(memMedium) ? memMedium.id : null;
        mediumSel = saved ?? last ?? (matches.includes(own) ? own : (matches[0] ?? own));
      }
    } catch (e) { if (n === seq) { error = e.message; area = null; } }
    finally { if (n === seq) asking = false; }
  }

  // the chosen medium's print area, and whether it is the one loaded
  $effect(() => {
    const id = mediumSel;
    const p = printerId;
    const st = area; // re-check after every status
    const n = ++mseq; // also drops answers for a medium chosen before
    if (id == null) { marea = null; mediumError = null; return; }
    untrack(async () => {
      try {
        const a = await api.get(`/printers/media/${id}/area`);
        if (n !== mseq) return;
        marea = a;
        mediumError = null;
      } catch (e) { if (n === mseq) { marea = null; mediumError = e.message; } }
      if (!p || !st || st.blatt) return;
      try {
        const c = await api.post('/printers/check', { drucker_id: p, medium_id: id });
        if (n === mseq) check = c;
      } catch (e) { if (n === mseq) check = { ok: false, meldung: e.message }; }
    });
  });

  const mediumId = $derived(mediumSel);
  // PT models with a half cutter (E550W, P750W, P710BT), as the server checks
  const canHalf = $derived(pt && [0x65, 0x68, 0x76].includes(loaded?.modell_code));
  // half cuts between labels on one strip (auto cut off), see the server
  const halfOn = $derived(canHalf && halfCut && cutMode !== 'jedes' && cutMode !== 'alle');
  const cutEvery = $derived(cutMode === 'jedes' ? 1 : cutMode === 'alle' ? Math.min(255, Math.max(1, Math.round(Number(cutN) || 1))) : 0);
  // the choice: all media grouped as in the catalogue (series, then kind), by width and length
  const KINDS = ['endlos', 'gestanzt', 'rund', 'tze', 'hse'];
  const kindRank = (a) => { const i = KINDS.indexOf((a ?? '').toLowerCase()); return i < 0 ? KINDS.length : i; };
  const mediaBySeries = $derived.by(() => {
    const groups = new Map();
    const sorted = [...media].sort(
      (a, b) =>
        ((a.serie ?? '').toUpperCase() === 'PT') - ((b.serie ?? '').toUpperCase() === 'PT') ||
        kindRank(a.art) - kindRank(b.art) ||
        (a.art ?? '').localeCompare(b.art ?? '') ||
        (a.breite ?? 0) - (b.breite ?? 0) ||
        (a.laenge ?? 0) - (b.laenge ?? 0) ||
        (a.bezeichnung ?? '').localeCompare(b.bezeichnung ?? ''),
    );
    // an office printer takes paper, a label printer tape and labels
    for (const m of sorted.filter((m) => isSheetMedium(m) === sheet)) {
      const g = `${(m.serie ?? '').toUpperCase()}${m.art ? ` · ${m.art}` : ''}`;
      if (!groups.has(g)) groups.set(g, []);
      groups.get(g).push(m);
    }
    return [...groups];
  });

  // field sizes kept within what the input allows (5–300 mm)
  const mmIn = (x, dflt) => { const n = Number(x); return Number.isFinite(n) && n > 0 ? Math.min(300, Math.max(5, n)) : dflt; };
  const sheetMm = (x, dflt) => { const n = Number(x); return Number.isFinite(n) && n > 0 ? Math.min(1000, Math.max(10, n)) : dflt; };
  let drawing = $state(false);
  let warning = $state(null); // the layout does not fit (e.g. card too small for its code): no printing
  let hint = $state(null); // the label is printed, but without its QR code (too low for it)

  // the label as the server draws it: layout, texts, frame, length, orientation
  function jobOf() {
    if (fach) return { art: 'fach', cells: $state.snapshot(cells), fw: mmIn(fw, 27), fh: mmIn(fh, 12), turn: !pt && turn, umriss: outline };
    const { lid, ...texts } = $state.snapshot(v);
    if (sheet) return { ...texts, art: kind, umriss: outline, breite: sheetMm(sheetW, 100), hoehe: sheetMm(sheetH, 60) };
    return {
      ...texts,
      art: kind,
      umriss: outline,
      laenge: geo?.length ? null : mmIn(lengthMm, 25),
      ausrichtung: alongText ? 'laengs' : 'quer',
    };
  }

  // the preview whenever texts, sizes or the medium change; typing is let settle
  // for a moment, the server draws every page again
  let pseq = 0;
  let previewError = $state(null); // the preview could not be drawn (kept apart from print errors)
  $effect(() => {
    if (!geo || !across || !printerId || (mediumId == null && !sheet)) { ++pseq; shown = []; cellAt = []; warning = null; hint = null; previewError = null; drawing = false; return; }
    const job = jobOf();
    const body = { medium_id: mediumId, etikett: job };
    const p = printerId;
    const n = ++pseq;
    drawing = true;
    const timer = setTimeout(async () => {
      try {
        const r = await api.post(`/printers/${p}/preview`, body);
        if (n !== pseq) return;
        shown = r.seiten.map((p) => ({ w: p.width, h: p.height, png: p.png }));
        cellAt = r.at ?? [];
        const w = previewWarning(kind, r.warnung);
        warning = w?.blocks ? t(w.key) : null;
        hint = w && !w.blocks ? t(w.key) : null;
        previewError = null;
      } catch (e) {
        if (n !== pseq) return;
        shown = [];
        cellAt = [];
        previewError = e.message;
      } finally {
        if (n === pseq) drawing = false;
      }
    }, 200);
    return () => clearTimeout(timer);
  });

  // a click on a label in the preview: its text field
  async function pickInPreview(page, x, y) {
    let input = null;
    if (fach) {
      const i = cellAt.findIndex((a) => a.page === page && x >= a.x && x < a.x + a.w && y >= a.y && y < a.y + a.h);
      if (i >= 0) input = side?.querySelector(`[data-nr="${CSS.escape(String(cells[i].nr))}"]`);
    } else {
      input = side?.querySelector('textarea.lines, input[type="text"]');
    }
    await tick();
    input?.focus();
    input?.select?.();
  }

  async function print() {
    busy = true;
    error = null;
    try {
      const body = {
        drucker_id: printerId,
        copies: Math.min(50, Math.max(1, Math.round(Number(copies) || 1))),
        etikett: jobOf(),
        ...(sheet ? {} : { schnitt: cutMode, ...(cutMode === 'alle' ? { schnitt_alle: cutEvery } : {}), halbschnitt: halfOn }),
      };
      body.medium_id = mediumId;
      // the designations first: a refused one stops before anything is printed
      if (saveNames) await storeNames();
      const r = await api.post('/printers/print', body);
      // the printer is kept either way; a sheet keeps nothing else: its size
      // comes from the box kind, and medium and length belong to the label printer
      if (remember && (sheet || !mediumId)) {
        // nothing to keep and nothing kept yet: no empty label row
        if (keptPrinter() != null || label)
        await api.put(`/labels/${owner.tabelle}/${owner.id}/${kind}`, { drucker_id: keptPrinter() });
      } else if (remember) {
        await api.put(`/labels/${owner.tabelle}/${owner.id}/${kind}`, {
          drucker_id: keptPrinter(),
          medium_id: mediumId,
          umriss: outline,
          ...(fach ? { breite: mmIn(fw, null), hoehe: mmIn(fh, null) } : { hoehe: geo.length || (boxAuto && kind === 'kiste') ? null : Math.round(mm(along, geo.dpi)) }),
        });
      }
      toast(r.meldung);
      open = false;
    } catch (e) { error = e.message; }
    finally { busy = false; }
  }

  const fields = $derived(
    kind === 'projekt'
      ? [['name', t('print.name')], ['subtitle', t('print.subtitle')], ['version', t('print.version')], ['lagerort', t('print.location')]]
      : kind === 'fach' ? [] : card ? [['title', t('kanban.part')]] : [['title', t('print.text')], ...(kind === 'kiste' ? [['subtitle', t('print.subtitle')]] : [])],
  );
  // the main text of project and box labels can be broken into lines by hand
  const multiline = (k) => (kind === 'projekt' && k === 'name') || (kind === 'kiste' && k === 'title');
  // the drawers picked by hand are kept for this box
  function pick(list) {
    picked = list;
    if (keepSel) writeStore(selKey, $state.snapshot(picked));
  }
  const toggle = (nr) => pick(picked.includes(nr) ? picked.filter((x) => x !== nr) : [...picked, nr]);
</script>

<Modal bind:open {title} width={1040} name="label-print">
  <div class="cols">
    <!-- a setting changed here (mark) is remembered for the kind; texts and drawers are not -->
    <div class="side" bind:this={side}>
      <label>{t('print.printer')}
        <select bind:value={printerId} onchange={() => { mark('printer'); ask(); }}>
          {#if printerId == null}<option value={null} disabled>{t('print.choose_printer')}</option>{/if}
          {#each printers as p (p.id)}<option value={p.id}>{p.bezeichnung}{p.medium ? ` · ${p.medium}` : ''}</option>{/each}
        </select>
      </label>
      {#if !printers.length}<p class="bad small">{t('print.no_printer')}</p>{:else if printerId == null}<p class="small">{t('print.no_target')}</p>{/if}
      {#if loaded}
        <p class="small">{t('print.loaded')}: <strong>{loaded.serie} {loaded.medium.breite} mm{loaded.medium.laenge ? ` × ${loaded.medium.laenge} mm` : ''} {loaded.medium.art}</strong>
          {#if loaded.fehler.length}<span class="bad"> · {loaded.fehler.join(', ')}</span>{/if}
          <button class="btn small quiet" onclick={ask} disabled={asking}>{t('labels.ask')}</button></p>
      {:else if asking}<p class="muted small">{t('labels.asking')}</p>{/if}
      <label>{t('print.medium')}
        <select bind:value={mediumSel} onchange={() => mark('medium')}>
          <option value={null} disabled={!sheet}>{sheet ? t('print.paper_default') : t('common.choose')}</option>
          {#each mediaBySeries as [serie, list] (serie)}
            <optgroup label={serie}>
              {#each list as m (m.id)}<option value={m.id}>{m.bezeichnung}{m.breite ? ` · ${m.breite}${m.laenge ? ` × ${m.laenge}` : ''} mm` : ''}{m.id === label?.medium_id ? ` (${t('print.saved')})` : ''}</option>{/each}
            </optgroup>
          {/each}
        </select>
      </label>
      {#if mediumError}<p class="small bad">{mediumError}</p>{/if}
      {#if ready}<p class="small" class:good={ready.ok} class:bad={!ready.ok}>{ready.meldung}</p>{/if}
      {#if warning}<p class="small bad">{warning}</p>{/if}
      {#if hint}<p class="small muted" role="status">{hint}</p>{/if}
      {#if previewError}<p class="small bad">{previewError}</p>{/if}

      {#each fields as [k, l] (k)}
        {#if multiline(k)}
          <!-- Shift+Enter breaks the line by hand; Enter alone adds nothing -->
          <label>{l}<textarea class="lines" rows={Math.max(1, String(v[k] ?? '').split('\n').length)} bind:value={v[k]} title={t('print.newline_hint')}
            onkeydown={(e) => { if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) e.preventDefault(); }}></textarea></label>
        {:else}
          <label>{l}<input type="text" bind:value={v[k]} /></label>
        {/if}
      {/each}
      {#if card}
        {#each v.rows ?? [] as r, i (i)}
          <label>{r[0]}<input type="text" bind:value={r[1]} /></label>
        {/each}
        <label>{t('kanban.note')}<textarea rows="4" bind:value={v.note}></textarea></label>
        <p class="muted small">{kind === 'reserve' ? t('print.qr_code') : t('kanban.code')}: <span class="mono">{v.code}</span></p>
      {/if}
      {#if kind === 'inhalt'}
        <p class="muted small">{t('print.cells', { n: v.cells?.length || (v.cols ?? 0) * (v.rows ?? 0) })}</p>
      {/if}
      {#if fach}
        <div class="size">
          <label>{t('print.field_width')}<input type="number" min="5" max="300" step="0.5" bind:value={fw} oninput={() => mark('fw')} /></label>
          <label>{t('print.field_height')}<input type="number" min="5" max="300" step="0.5" bind:value={fh} oninput={() => mark('fh')} /></label>
        </div>
        {#if geo && !pt && !sheet}<label class="row"><input type="checkbox" bind:checked={turn} onchange={() => mark('turn')} /> {t('print.turn')}</label>{/if}
        {#if defaults.hint && !fromMemory}<p class="muted small" role="status">{defaults.hint}</p>{/if}
        <div class="drawers">
          <div class="dhead small">
            <span>{t('print.drawers', { n: picked.length, of: (v.cells ?? []).length })}</span>
            <span>
              <button type="button" class="btn small quiet" onclick={() => pick((v.cells ?? []).map((c) => c.nr))}>{t('print.all')}</button>
              <button type="button" class="btn small quiet" onclick={() => pick([])}>{t('print.none')}</button>
            </span>
          </div>
          <ul>
            {#each v.cells ?? [] as c (c.nr)}
              <li class:off={!picked.includes(c.nr)}>
                <input type="checkbox" checked={picked.includes(c.nr)} onchange={() => toggle(c.nr)} aria-label={`${t('storage.drawer')} ${c.nr}`} />
                <span class="mono nr">{c.nr}</span>
                <input type="text" data-nr={c.nr} bind:value={c.text} />
              </li>
            {/each}
          </ul>
        </div>
        {#if canSaveNames && changedCount}
          <label class="row small" title={t('print.save_names_hint')}><input type="checkbox" bind:checked={saveNames} /> {t('print.save_names', { n: changedCount })}</label>
          {#if pending.tooLong.length}<p class="small bad">{t('print.names_too_long', { max: NAME_MAX, nrs: pending.tooLong.join(', ') })}</p>{/if}
          <p class="small"><button type="button" class="link" onclick={saveNamesNow}>{t('print.save_names_now')}</button></p>
        {/if}
      {:else if sheet}
        <div class="size">
          <label>{t('print.sheet_width')}<input type="number" min="10" max="1000" step="0.5" bind:value={sheetW} oninput={() => mark('sheetW')} /></label>
          <label>{t('print.sheet_height')}<input type="number" min="10" max="1000" step="0.5" bind:value={sheetH} oninput={() => mark('sheetH')} /></label>
        </div>
        {#if kind === 'inhalt'}<p class="muted small">{v.lid ? t('print.lid_of_kind') : t('print.lid_none')}</p>{/if}
      {:else if geo && !geo.length}
        <label>{t('print.length')}<input type="number" min="13" max="300" step="1" bind:value={lengthMm} oninput={() => { boxAuto = false; mark('lengthMm'); }} /></label>
      {/if}
      {#if geo && !fach && !pt && !sheet}
        <label>{t('print.orientation')}
          <select value={alongText ? 'laengs' : 'quer'} onchange={(e) => { orient = e.currentTarget.value; mark('orient'); }}>
            <option value="quer">{t('print.orient_across')}</option>
            <option value="laengs">{t('print.orient_along')}</option>
          </select>
        </label>
      {/if}
      <label class="row"><input type="checkbox" bind:checked={outline} onchange={() => mark('outline')} /> {kind === 'inhalt' || fach ? t('labels.outline') : t('print.frame')}</label>
      {#if !sheet}<div class="size">
        <label>{t('print.cutting')}
          <select bind:value={cutMode} onchange={() => mark('cutMode')}>
            <option value="jedes">{t('print.cut_each')}</option>
            <option value="alle">{t('print.cut_every')}</option>
            <option value="ende">{t('print.cut_end')}</option>
            <option value="kein">{pt ? t('print.cut_none_pt') : t('print.cut_none')}</option>
          </select>
        </label>
        {#if cutMode === 'alle'}<label>{t('print.cut_n')}<input type="number" min="1" max="255" step="1" bind:value={cutN} oninput={() => mark('cutN')} /></label>{/if}
      </div>{/if}
      {#if canHalf && cutEvery === 0}<label class="row"><input type="checkbox" bind:checked={halfCut} onchange={() => mark('halfCut')} /> {t('print.cut_half')}</label>{/if}
      <label>{t('print.copies')}<input type="number" min="1" max="50" bind:value={copies} oninput={() => mark('copies')} /></label>
      <label class="row small"><input type="checkbox" bind:checked={remember} /> {sheet ? t('print.remember_printer') : t('print.remember')}</label>
      <p class="small"><button type="button" class="link" onclick={resetMemory} title={t('print.reset_hint')}>{t('print.reset')}</button></p>
    </div>
    <div class="preview">
      {#if geo && shown.length}
        <PrintPreview pages={shown} dpi={geo.dpi} {pt} {sheet} tapeMm={geo.breite} dieCut={!!geo.length} labelMm={geo.length ? geo.laenge : 0} copies={Math.max(1, Number(copies) || 1)} cutEvery={sheet ? 0 : halfOn ? 1 : cutEvery} half={halfOn} onpick={pickInPreview} />
      {:else if geo && fach}
        <div class="empty muted small">{t('print.no_drawer')}</div>
      {:else}
        <div class="empty muted small">{t('print.no_preview')}</div>
      {/if}
    </div>
  </div>
  {#if error}<p class="bad">{error}</p>{/if}
  {#snippet actions()}
    <button class="btn" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" onclick={print} disabled={busy || drawing || !!warning || !geo || !printerId || (!mediumId && !sheet) || !shown.length || !ready?.ok}>{busy ? t('print.printing') : t('print.print')}</button>
  {/snippet}
</Modal>

<style>
  .cols { display: grid; grid-template-columns: minmax(0, 0.8fr) minmax(0, 1.2fr); gap: var(--s4); align-items: start; }
  .side { display: grid; gap: var(--s2); }
  .side label { display: grid; gap: 2px; }
  .side label.row { display: flex; gap: var(--s2); align-items: center; }
  .size { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s2); }
  .drawers { border: 1px solid var(--line, #ccc); border-radius: 6px; }
  .dhead { display: flex; justify-content: space-between; align-items: center; padding: 4px var(--s2); border-bottom: 1px solid var(--line, #ccc); }
  .drawers ul { list-style: none; margin: 0; padding: 4px; max-height: 32vh; overflow: auto; display: grid; gap: 2px; }
  .drawers li { display: grid; grid-template-columns: auto 2.2em minmax(0, 1fr); gap: var(--s2); align-items: center; }
  .drawers li.off .nr, .drawers li.off input[type='text'] { opacity: 0.45; }
  .nr { text-align: right; font-weight: 700; }
  /* grows with soft-wrapped text too (field-sizing); rows is the fallback */
  textarea.lines { resize: vertical; field-sizing: content; min-height: 2.2em; overflow: auto; }
  .preview { min-width: 0; }
  .empty { padding: var(--s5) var(--s3); border: 1px dashed var(--line, #ccc); border-radius: 6px; text-align: center; }
  .good { color: var(--green, #2e7d32); }
  .bad { color: var(--red); }
  .link { background: none; border: 0; padding: 0; color: var(--copper); text-decoration: underline; cursor: pointer; font: inherit; }
  @media (max-width: 760px) { .cols { grid-template-columns: 1fr; } }
</style>
