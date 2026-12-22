<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { partClick, closePart, partPopup } from '../lib/partpopup.svelte.js';
  import Window from '../components/Window.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty, pic, money, euro } from '../lib/format.js';
  import { untrack } from 'svelte';
  import { route, go, setLeaveGuard, leaveAnyway } from '../lib/router.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups, opts, loadLookups } from '../lib/lookups.svelte.js';
  import FormDialog from '../components/FormDialog.svelte';
  import Modal from '../components/Modal.svelte';
  import { askDelete } from '../lib/confirm.svelte.js';
  import Photo from '../components/Photo.svelte';
  import PhotoManager from '../components/PhotoManager.svelte';
  import StockDialog from '../components/StockDialog.svelte';
  import ReserveNote from '../components/ReserveNote.svelte';
  import ReservedNote from '../components/ReservedNote.svelte';
  import ReserveRefill from '../components/ReserveRefill.svelte';
  import PutAway from '../components/PutAway.svelte';
  import { parseSize, formatSize } from '../lib/boxsize.js';
  import LabelPrint from '../components/LabelPrint.svelte';
  import { parseLayout, parseNames, layoutTexts, drawers, members, growRect, joinOf, fitLayout, fillDrawers, derivedText, drawerText, fachLabelCells, drawerLabelPick } from '../lib/fachraster.js';
  import { boxFromTemplate } from '../lib/boxtemplate.svelte.js';
  import { rowEdits, norm } from '../lib/rowedits.svelte.js';
  import { watchChanges } from '../lib/changes.js';
  import StaleHint from '../components/StaleHint.svelte';

  let boxes = $state([]);
  let filter = $state('');
  let contents = $state([]);
  let boxOpen = $state(false);
  let boxValues = $state({});
  let editId = $state(null);
  let stockOpen = $state(false);
  // refill of a home place from its reserve place
  let refillOpen = $state(false);
  let refillId = $state(null);
  function refill(id) { refillId = id; refillOpen = true; }
  let stockMode = $state('in');
  let stockEntry = $state(null);
  let putOpen = $state(false); // put a part away into the drawer shown
  let hover = $state(null);
  let drawerNr = $state(null);
  // label printing: front label or contents list of the box shown
  let printOpen = $state(false);
  let printKind = $state('kiste');
  let printDrawers = $state(null); // compartment labels: the drawers to print (null = all)
  const derivedOf = derivedText;
  const textOf = drawerText;
  // a drawer split front/back: both halves in one text (unless the drawer has its own designation)
  const cellText = (c) => c.name ? c.name : c.halves ? c.halves.filter((x) => x.items.length).map((x) => `${x.half}: ${textOf(x)}`).join(' ') : textOf(c);
  // compartment labels: one per physical drawer (see lib/fachraster.js)
  const fachCells = fachLabelCells;
  const printDefaults = $derived(
    printKind === 'inhalt' && sorter
      ? {
          title: box?.bezeichnung ?? '', cols: sorter.cols, rows: sorter.rows,
          cells: sorter.cells.map((c) => ({ nr: c.nr, text: c.blocked ? '' : cellText(c), col: c.col, row: c.row, w: c.w, h: c.h, blocked: c.blocked })),
          // the inside lid of the box's kind: the size of the list on a sheet of paper
          lid: box?.deckel_breite > 0 && box?.deckel_hoehe > 0 ? [box.deckel_breite, box.deckel_hoehe] : null,
        }
      : printKind === 'fach' && sorter
        ? fachDefaults(fachCells(sorter.cells), printDrawers)
        // the QR code EL-K<box> opens the box when scanned (global search)
        : { title: box?.bezeichnung ?? '', subtitle: '', code: sel > 0 ? `EL-K${sel}` : '' },
  );
  // compartment labels: without a given choice only drawers with content or a label are
  // ticked; empty ones stay in the list (to be ticked by hand). No filled drawer: a hint says so.
  // Without a given choice the dialog restores (and keeps) the choice made for this box last time
  function fachDefaults(cells, drawers) {
    const filled = cells.filter((c) => String(c.text ?? '').trim()).map((c) => c.nr);
    return { cells, selected: drawers ?? filled, keep: !drawers, hint: !drawers && !filled.length ? t('print.no_filled_drawers') : null };
  }
  // a designation still being saved (drawer window) is awaited first: the dialog then opens
  // with the saved text instead of the old one
  async function printLabel(kind, drawers = null) {
    await nameSave;
    printKind = kind; printDrawers = drawers; printOpen = true;
  }
  let boxError = $state(null);

  // route.id: box id, "0" = entries without box
  const sel = $derived(route.id !== null && route.id !== undefined ? Number(route.id) : null);
  const box = $derived(boxes.find((b) => b.id === sel) ?? null);
  // picture shown for the box: its own, else its template's (foto_herkunft 'vorlage')
  const boxPic = $derived(box?.foto_id_effektiv ?? box?.foto_id ?? null);
  const boxPicTpl = $derived(box?.foto_herkunft === 'vorlage');

  async function loadBoxes() {
    try { boxes = await api.get('/boxes'); } catch (e) { fail(e); }
  }
  // the box the loaded contents belong to (a reload of the same box keeps unsaved labels)
  let contentsFor = $state(null);
  // only the newest request counts: an older answer arriving late would undo a newer one
  let contentsReq = 0;
  async function loadContents() {
    const want = sel;
    const n = ++contentsReq;
    if (want === null) { contents = []; contentsFor = null; return; }
    try { const r = await api.get(`/boxes/${want}/contents`); if (n !== contentsReq || want !== sel) return; contentsFor = want; contents = r; } catch (e) { if (n === contentsReq) fail(e); }
  }
  $effect(() => { loadBoxes(); if (!lookups.loaded) loadLookups().catch(() => {}); });
  $effect(() => { sel; untrack(() => { loadContents(); loadKiste(); loadProjects(); }); });
  // the projects that use the box as Projektkiste or Bestückerkiste (their own value)
  let boxProjects = $state([]);
  let projectsReq = 0;
  async function loadProjects() {
    const want = sel, n = ++projectsReq;
    if (!(want > 0)) { boxProjects = []; return; }
    try { const r = await api.get(`/boxes/${want}/projects`); if (n === projectsReq) boxProjects = r; } catch { if (n === projectsReq) boxProjects = []; }
  }

  // The box's own text fields are edited right in its header, the compartment labels
  // (bauteilkiste.bezeichnung) right in the tables; Save/Discard appear once changed.
  // Size, grid and template stay in the "Edit" dialog.
  const uid = $props.id();
  const formId = `${uid}-form`;
  const BOX_KEYS = ['bezeichnung', 'lagerort', 'nummer', 'info', 'bemerkung'];
  let form = $state({});
  let base = $state.raw({});
  let formFor = $state(null); // the box the form shows (null = not loaded yet)
  function applyKiste(r, reset) {
    const fresh = Object.fromEntries(BOX_KEYS.map((k) => [k, r[k] ?? null]));
    const next = { ...fresh };
    // a reload of the same box keeps the fields changed but not saved yet
    if (!reset && formFor === r.id) for (const k of BOX_KEYS) if (norm(form[k]) !== norm(base[k])) next[k] = form[k];
    base = fresh;
    form = next;
    formFor = r.id;
  }
  async function loadKiste(reset = false) {
    const want = sel;
    if (formFor !== want) { formFor = null; form = {}; base = {}; }
    if (!(want > 0)) return;
    try { const r = await api.get(`/t/kiste/${want}`); if (want === sel) applyKiste({ ...r, id: want }, reset); } catch (e) { fail(e); }
  }
  // compartment labels; reloaded after a booking, PutAway or the "Edit" dialog, unsaved ones stay
  const labels = rowEdits(['bezeichnung']);
  $effect.pre(() => {
    const rows = contents, who = contentsFor;
    untrack(() => { const lost = labels.sync(rows, who); if (lost) toast(t('common.edit_rows_gone', { n: lost }), 'error', 7000); });
  });
  const boxDirty = $derived(sel > 0 && formFor === sel && BOX_KEYS.some((k) => norm(form[k]) !== norm(base[k])));
  const labelsDirty = $derived(labels.dirty);
  const dirty = $derived(boxDirty || labelsDirty);
  // a changed name must not be empty; an old box without a name still saves its other fields
  const nameChanged = $derived(boxDirty && norm(form.bezeichnung) !== norm(base.bezeichnung));
  const nameBlank = $derived(nameChanged && !String(form.bezeichnung ?? '').trim());
  let savingEdit = $state(false);
  async function saveEdit(e) {
    e?.preventDefault();
    if (!dirty || savingEdit) return;
    if (nameBlank) return fail(t('storage.name_required'));
    const boxId = sel;
    const changes = {};
    for (const k of BOX_KEYS) if (norm(form[k]) !== norm(base[k])) changes[k] = norm(form[k]);
    const changedLabels = labels.changes();
    const boxChanged = boxDirty && Object.keys(changes).length > 0;
    savingEdit = true;
    try {
      if (boxChanged) {
        await api.put(`/t/kiste/${boxId}`, changes);
        // what was sent counts as saved, even if a label below fails
        if (sel === boxId) base = { ...base, ...changes };
      }
      for (const [id, c] of changedLabels) {
        await api.put(`/stock/${id}`, c);
        labels.saved(id, c);
      }
      toast(t('common.saved'));
    } catch (err) { fail(err); } finally {
      savingEdit = false;
      loadBoxes(); loadContents();
      if (boxChanged) { loadKiste(); loadLookups().catch(() => {}); }
    }
  }
  function discard() { form = { ...base }; labels.discard(); }
  // Leaving the box (another box, another page, back button) or starting a new box with
  // unsaved changes asks in the app's own dialog; "Discard" then does what was held back.
  // The router asks every guard on a change of the address; a call without one may go on.
  let leaveOpen = $state(false);
  let pendingLeave = null; // what to do once the changes are discarded
  function askLeave(then) { pendingLeave = then; leaveOpen = true; }
  // retry (from the router): repeats the held back change in place, asking the guards below
  function guardLeave(retry) {
    if (!dirty) return true;
    const [view, id] = location.hash.replace(/^#\/?/, '').split('?')[0].split('/').filter(Boolean);
    if (view === 'storage' && id !== undefined && Number(id) === sel) return true;
    // guards above this one (a part window) have agreed already: go on without asking them again
    const to = location.hash;
    askLeave(retry ?? (() => leaveAnyway(to)));
    return false;
  }
  $effect(() => {
    if (!dirty) return;
    const h = (ev) => { ev.preventDefault(); ev.returnValue = ''; };
    window.addEventListener('beforeunload', h);
    const unguard = setLeaveGuard(guardLeave);
    return () => { window.removeEventListener('beforeunload', h); unguard(); };
  });
  function confirmLeave() {
    const then = pendingLeave;
    pendingLeave = null;
    leaveOpen = false;
    discard();
    then?.();
  }
  function cancelLeave() { pendingLeave = null; leaveOpen = false; }
  // a box in the list: ask before the address changes at all
  function pickBox(id) {
    if (id === sel) return;
    if (dirty) { askLeave(() => leaveAnyway(`#/storage/${id}`)); return; }
    go('storage', id);
  }
  const refresh = () => { loadBoxes(); loadContents(); };
  // live refresh: boxes, stock, parts or projects changed elsewhere (another workstation, the
  // AI). The box list holds no input; the shown box with unsaved fields or labels only gets a hint.
  let stale = $state(false);
  const reloadBox = () => { stale = false; loadContents(); loadKiste(); loadProjects(); };
  $effect(() => watchChanges(['box', 'stock', 'part', 'variant', 'project'], (b) => {
    loadBoxes();
    const mine = b.all || b.changes.some((c) => c.kind !== 'box' || c.id == null || c.table !== 'kiste' || c.id === sel);
    if (!mine) return;
    if (dirty) stale = true;
    else reloadBox();
  }));
  // saved or discarded meanwhile: catch up
  $effect(() => { if (stale && !dirty) untrack(reloadBox); });
  // stock changed elsewhere (e.g. put away from the AI chat of the camera window)
  $effect(() => { const on = () => refresh(); window.addEventListener('elager:stock', on); return () => window.removeEventListener('elager:stock', on); });

  const shown = $derived(
    filter.trim()
      ? boxes.filter((b) => `${b.bezeichnung} ${b.lagerort ?? ''} ${b.nummer ?? ''}`.toLowerCase().includes(filter.trim().toLowerCase()))
      : boxes,
  );
  // Group boxes by location (Lagerort) – shelves in the workshop.
  const groups = $derived.by(() => {
    const m = new Map();
    for (const b of shown) {
      const k = b.lagerort || '';
      if (!m.has(k)) m.set(k, []);
      m.get(k).push(b);
    }
    return [...m.entries()].sort((a, b) => a[0].localeCompare(b[0]));
  });

  // Compartment grid: entries carry LagerPosX/LagerPosY (1-based). Only drawn when positions exist.
  const grid = $derived.by(() => {
    const placed = contents.filter((e) => e.lagerposx > 0 && e.lagerposy > 0);
    if (!placed.length) return null;
    const cols = Math.max(...placed.map((e) => e.lagerposx));
    const rows = Math.max(...placed.map((e) => e.lagerposy));
    if (cols > 40 || rows > 40) return null;
    const cells = [];
    for (let y = 1; y <= rows; y++)
      for (let x = 1; x <= cols; x++)
        cells.push({ x, y, items: placed.filter((e) => e.lagerposx === x && e.lagerposy === y) });
    return { cols, rows, cells };
  });

  // Sorter view: the box size ("5x10 Einschübe" = 5 columns × 10 rows) gives the
  // drawers, numbered row by row from the top left (01, 02 …) like their stickers;
  // an entry sits in the drawer its compartment number (Lagernr) names. The
  // box's layout blocks, joins and splits drawers (see lib/fachraster.js).
  const layout = $derived(parseLayout(box));
  const names = $derived(parseNames(box));
  const sorter = $derived.by(() => {
    if (grid || !box) return null;
    // Groesse: "5x10 Einschübe, 230x420 mm" (see lib/boxsize.js).
    const { cols, rows, w, h } = parseSize(box.groesse);
    if (!cols || !rows || cols > 20 || rows > 40) return null;
    // With the front size known, drawers keep their real proportions (width : height).
    const ar = w > 0 && h > 0 ? Math.min(6, Math.max(0.3, (w / cols) / (h / rows))) : null;
    const cells = drawers(cols, rows, layout);
    const rest = fillDrawers(cells, contents, names);
    // Compartments that fit no drawer at all mean the size is not a drawer layout; entries
    // without any compartment (not sorted in yet) say nothing about it. "A3" does count.
    const placed = contents.filter((e) => String(e.lagernr ?? '').trim());
    const misfit = new Set(rest);
    if (placed.length && placed.every((e) => misfit.has(e))) return null;
    // The whole front should about fit the screen height (width = 80vh × w : h), but never
    // narrower than the drawers' minimum width (120px each, 6px gaps, 10px padding). No fixed
    // pixel cap: a wide box (12 columns) must use the full content width when it is there;
    // drawers grow to about 240px each at most (as .trayscroll does without a front size).
    const minW = cols * 120 + (cols - 1) * 6 + 20;
    const fit = w > 0 && h > 0 ? `min(${cols * 240}px, max(${minW}px, calc(80vh * ${(w / h).toFixed(3)})))` : null;
    return { cols, rows, cells, rest, ar, fit };
  });

  // box templates (settings): grid, lid size, procurement
  let kinds = $state([]);
  let kindsLoaded = $state(false);
  api.get('/boxes/kinds').then((k) => (kinds = k)).catch(() => {}).finally(() => (kindsLoaded = true));
  // "new box from template" from the settings: the form opens with it chosen
  $effect(() => {
    const id = boxFromTemplate.id;
    if (id === null || !kindsLoaded) return;
    boxFromTemplate.id = null;
    editId = null; boxError = null;
    boxValues = kinds.some((k) => k.id === id) ? { kistenart_id: id } : {};
    boxOpen = true;
  });
  const boxFields = $derived([
    { key: 'bezeichnung', label: t('common.name'), required: true, wide: true },
    ...(kinds.length ? [{ key: 'kistenart_id', label: t('storage.box_kind'), type: 'select', numeric: true, wide: true, hint: t('storage.box_kind_hint'), options: kinds.map((k) => ({ value: k.id, label: k.bezeichnung + (k.spalten && k.zeilen ? ` (${k.spalten} × ${k.zeilen})` : '') })) }] : []),
    { key: 'nummer', label: t('storage.number') },
    { key: 'lagerort', label: t('storage.location') },
    { key: 'g_w', label: t('storage.front_w'), type: 'number' },
    { key: 'g_h', label: t('storage.front_h'), type: 'number' },
    { key: 'g_cols', label: t('storage.drawer_cols'), type: 'int' },
    { key: 'g_rows', label: t('storage.drawer_rows'), type: 'int' },
    { key: 'g_text', label: t('storage.size'), hint: t('storage.size_hint'), wide: true, max: 70 },
    { key: 'posx', label: t('storage.box_pos_x'), type: 'int' },
    { key: 'posy', label: t('storage.box_pos_y'), type: 'int' },
    { key: 'barcode', label: t('variant.barcode') },
    { key: 'status', label: t('common.status'), type: 'int', hint: t('storage.status_hint') },
    // ElagER's own flag (not in EleLa's table): the box is a reserve store
    { key: 'reservelager', label: t('reserve.box_flag'), type: 'checkbox', hint: t('reserve.box_flag_hint'), wide: true },
    { key: 'handbuch', label: t('storage.manual'), type: 'file', wide: true },
    { key: 'info', label: t('common.info'), wide: true },
    { key: 'bemerkung', label: t('common.note'), type: 'textarea' },
  ]);
  // The size fields are parts of Groesse; they are shown apart and written back as one text.
  const withSize = (k) => {
    const p = parseSize(k.groesse);
    return { ...k, g_w: p.w, g_h: p.h, g_cols: p.cols, g_rows: p.rows, g_text: p.text };
  };
  // a new box is shown right after saving: unsaved changes of this one are asked about first
  function newBox() {
    if (dirty) { askLeave(newBox); return; }
    editId = null; boxValues = {}; boxError = null; boxOpen = true;
  }
  async function editBox() {
    try {
      const r = await api.get(`/t/kiste/${sel}`);
      // unsaved inline edits of the header show in the dialog and are saved with it
      if (boxDirty) for (const k of BOX_KEYS) if (norm(form[k]) !== norm(base[k])) r[k] = norm(form[k]);
      boxValues = { ...withSize(r), kistenart_id: box?.kistenart_id ?? null, reservelager: !!box?.reservelager }; editId = sel; boxError = null; boxOpen = true;
    } catch (e) { fail(e); }
  }
  async function saveBox(input) {
    const v = { ...input };
    // the template lives in ElagER's own table; one with a grid sets the box's
    // columns × rows (the server copies its layout as well)
    // inline edits shown in the dialog and left as they were: still to be saved
    if (editId && editId === formFor) for (const k of BOX_KEYS) if (!(k in v) && norm(boxValues[k]) !== norm(base[k])) v[k] = norm(boxValues[k]);
    // the reserve flag lives in ElagER's own table: saved apart
    const reserveGiven = 'reservelager' in v;
    const reserveOn = !!v.reservelager;
    delete v.reservelager;
    const kindGiven = 'kistenart_id' in v;
    const kindId = v.kistenart_id ?? null;
    delete v.kistenart_id;
    const kind = kinds.find((k) => k.id === kindId);
    const kindChanged = kindGiven && kindId !== (editId ? (box?.kistenart_id ?? null) : null);
    if (kindChanged && kind?.spalten > 0 && kind?.zeilen > 0) { v.g_cols = kind.spalten; v.g_rows = kind.zeilen; }
    const keys = ['g_w', 'g_h', 'g_cols', 'g_rows', 'g_text'];
    if (keys.some((k) => k in v)) {
      const all = { ...boxValues, ...v };
      // a half-given pair would silently vanish from the text
      const half = (a, b) => (a > 0) !== (b > 0);
      if (half(all.g_w, all.g_h)) { boxError = t('storage.front_both'); throw new Error(boxError); }
      if (half(all.g_cols, all.g_rows)) { boxError = t('storage.drawers_both'); throw new Error(boxError); }
      v.groesse = formatSize({ w: all.g_w, h: all.g_h, cols: all.g_cols, rows: all.g_rows, text: all.g_text ?? '' }) || null;
    }
    for (const k of keys) delete v[k];
    if ((v.groesse ?? '').length > 100) { boxError = t('storage.size_long'); throw new Error(boxError); }
    boxError = null;
    // the template only when it changed; on an existing box together with the
    // box's fields in one request, so nothing is left half saved
    let saved = false;
    try {
      let id = editId;
      if (editId) {
        // a new template together with the box's fields: one transaction on the server
        if (kindChanged) await api.put(`/boxes/${id}/raster`, { kistenart_id: kindId, ...(Object.keys(v).length ? { kiste: v } : {}) });
        else if (Object.keys(v).length) await api.put(`/t/kiste/${editId}`, v);
        if (reserveGiven && reserveOn !== !!box?.reservelager) await api.put(`/boxes/${id}/reserve`, { reservelager: reserveOn });
      } else {
        const r = await api.post('/t/kiste', v); id = r.id; saved = true; go('storage', r.id);
        if (kindChanged) await api.put(`/boxes/${id}/raster`, { kistenart_id: kindId });
        if (reserveOn) await api.put(`/boxes/${id}/reserve`, { reservelager: true });
      }
      toast(t('common.saved')); loadBoxes(); loadLookups().catch(() => {});
      // the dialog saved the header's fields too: the header shows them as stored now
      if (editId && editId === sel) loadKiste(true);
    } catch (e) {
      // a new box saved without its kind: shown as it is now
      if (saved) loadBoxes();
      fail(e); throw e;
    }
  }
  async function deleteBox() {
    if (!(await askDelete(box?.bezeichnung))) return;
    // the box is gone: its unsaved header input goes with it, no question about leaving
    try { await api.del(`/t/kiste/${sel}`); toast(t('common.deleted')); discard(); go('storage'); loadBoxes(); } catch (e) { fail(e); }
  }
  // A drawer opened as a window: box / drawer, and a part from it opens on top as box / drawer / part.
  const drawer = $derived(sorter && drawerNr ? (sorter.cells.find((c) => c.nr === drawerNr) ?? null) : null);
  let drawerOpen = $state(false);
  $effect(() => { if (!drawerOpen) drawerNr = null; });
  $effect(() => { sel; drawerOpen = false; });
  // the drawer vanished or was blocked (box layout changed, entries moved): close its window
  $effect(() => { if (drawerOpen && (!drawer || drawer.blocked)) drawerOpen = false; });
  function openDrawer(c) { drawerNr = c.nr; drawerOpen = true; }
  // the heading of a drawer: its own designation, else its contents label
  const headOf = (c) => c.name || c.label;
  const drawerTitle = (c) => `${t('storage.drawer')} ${c.nr}${headOf(c) ? ' – ' + headOf(c) : ''}`;
  function trailFor(c, e) {
    const boxName = box?.bezeichnung ?? '';
    if (!c) return [{ label: boxName, onclick: closePart }, { label: e.bauteil }];
    // closePart may keep the part (unsaved changes): then nothing else moves either.
    return [
      { label: boxName, onclick: () => { closePart(); if (!partPopup.id) drawerOpen = false; } },
      { label: drawerTitle(c), onclick: () => { closePart(); if (!partPopup.id && !drawerOpen) openDrawer(c); } },
      { label: e.bauteil },
    ];
  }
  const cellOf = (e) => sorter?.cells.find((c) => c.items.includes(e)) ?? null;
  // The drawer's own designation (one per physical drawer, also for a split or joined one),
  // stored with the box's grid and saved at once; empty removes it (the label then follows
  // the contents again).
  let renameFor = $state(null); // the drawer whose designation the dialog edits
  let renameOpen = $state(false);
  let renameError = $state(null);
  let renameValues = $state({});
  const renameFields = $derived(renameFor ? [{ key: 'bezeichnung', label: t('storage.drawer_label_field'), wide: true, hint: t('storage.drawer_label_field_hint') + (derivedOf(renameFor) ? ` ${t('storage.fach_name_default', { text: derivedOf(renameFor) })}` : '') }] : []);
  function askRename(c = menu?.c) {
    if (menu) closeMenu(false);
    if (!c || c.blocked || !(sel > 0)) return;
    renameFor = c; renameValues = { id: c.n, bezeichnung: c.name || null }; renameError = null; renameOpen = true;
  }
  let nameSave = null; // the designation being saved from the drawer window, if any
  async function saveName(c, value) {
    const text = String(value ?? '').trim();
    if (!c || text === (c.name || '')) return;
    saving = true;
    try {
      await api.put(`/boxes/${sel}/raster`, { namen: { [c.n]: text || null } });
      await loadBoxes();
      toast(text ? t('storage.fach_name_saved', { nr: c.nr }) : t('storage.fach_name_removed', { nr: c.nr }));
    } finally { saving = false; }
  }
  // from the drawer window: kept as pending, so printing waits for it
  function saveDrawerName(c, value) {
    // one at a time: closing by Esc saves, and the field's change on losing focus follows
    if (saving) return nameSave ?? Promise.resolve();
    const p = saveName(c, value).catch(fail);
    nameSave = p;
    p.finally(() => { if (nameSave === p) nameSave = null; });
    return p;
  }
  // the drawer window closed without the field losing focus (Esc): a typed name is saved too
  let drawerNameEl = $state(null);
  function closeDrawer() {
    const c = drawer;
    if (c && drawerNameEl && drawerNameEl.value.trim() !== (c.name || '')) saveDrawerName(c, drawerNameEl.value);
    drawerOpen = false;
  }
  async function renameSave(v) {
    renameError = null;
    if (!('bezeichnung' in v)) return;
    try { await saveName(renameFor, v.bezeichnung); } catch (e) { renameError = e.message ?? String(e); throw e; }
  }

  // Managing the grid with the mouse, saved at once: drag across drawers to join
  // them, right click (or the context menu key) for block, split front/back, separate.
  let drag = $state(null); // { from, to } compartment numbers
  let menu = $state(null); // { c, x, y }
  let saving = $state(false); // one change at a time: each builds on the saved layout
  let menuEl = $state(null);
  let menuReturn = null; // focus goes back here when the menu closes
  // another box (also via ui_open or a link): a menu or drag of the old box must not save into the new one
  $effect(() => { sel; menu = null; menuReturn = null; drag = null; });
  const dragSet = $derived(drag && sorter && drag.from !== drag.to ? new Set(members(...growRect(drag.from, drag.to, fitLayout(layout, sorter.cols, sorter.rows), sorter.cols), sorter.cols)) : new Set());
  // the stored layout without what the current box size no longer has
  const copyLayout = () => fitLayout(layout, sorter.cols, sorter.rows);
  async function saveLayout(l) {
    saving = true;
    try { await api.put(`/boxes/${sel}/raster`, layoutTexts(l)); await loadBoxes(); } catch (e) { fail(e); } finally { saving = false; }
  }
  function startDrag(ev, c) {
    if (ev.button !== 0 || ev.pointerType === 'touch' || !(sel > 0) || saving) return;
    // links and buttons inside keep their own clicks unless the pointer moves on
    drag = { from: c.n, to: c.n };
  }
  function overDrag(ev, c) {
    if (!drag) return;
    // released outside the window: no pointerup came
    if (ev.buttons === 0) { drag = null; return; }
    if (c.n !== drag.to) drag.to = c.n;
  }
  async function endDrag() {
    const d = drag;
    drag = null;
    if (!d || d.from === d.to || !sorter || saving) return;
    const cols = sorter.cols;
    const l = copyLayout();
    // grown over every join it touches: those merge into the new one
    const [a, b] = growRect(d.from, d.to, l, cols);
    const ms = members(a, b, cols);
    if (ms.some((x) => l.gesperrt.has(x))) return fail(t('storage.join_blocked'));
    l.verbunden = l.verbunden.filter(([p, q]) => !members(p, q, cols).some((x) => ms.includes(x)));
    ms.slice(1).forEach((x) => l.geteilt.delete(x));
    l.verbunden.push([a, b]);
    await saveLayout(l);
  }
  function openMenu(ev, c) {
    if (!(sel > 0) || saving) return;
    ev.preventDefault();
    // from the keyboard the event has no pointer position: below the drawer
    const r = ev.currentTarget.getBoundingClientRect();
    const x = ev.clientX || r.left + 8, y = ev.clientY || r.top + 24;
    menuReturn = document.activeElement;
    menu = { c, x: Math.min(x, innerWidth - 240), y: Math.min(y, innerHeight - 180) };
  }
  function closeMenu(refocus = true) {
    menu = null;
    if (refocus) menuReturn?.focus?.();
    menuReturn = null;
  }
  // the menu takes the focus: arrow keys move, Escape closes
  $effect(() => { if (menu && menuEl) menuEl.querySelector('button:not(:disabled)')?.focus(); });
  function menuKey(ev) {
    const items = [...menuEl.querySelectorAll('button:not(:disabled)')];
    const i = items.indexOf(document.activeElement);
    if (ev.key === 'ArrowDown' || ev.key === 'ArrowUp') {
      ev.preventDefault();
      const down = ev.key === 'ArrowDown';
      items[i < 0 ? (down ? 0 : items.length - 1) : (i + (down ? 1 : items.length - 1)) % items.length]?.focus();
    } else if (ev.key === 'Escape' || ev.key === 'Tab') { ev.preventDefault(); closeMenu(); }
  }
  // from the context menu (its drawer) or from the drawer window's split button (c given)
  async function act(kind, c = menu?.c) {
    if (menu) closeMenu();
    if (!c || !sorter || saving) return;
    const l = copyLayout();
    const cols = sorter.cols;
    const join = joinOf(l, c.n, cols);
    if (kind === 'block') {
      // a joined drawer: all its compartments
      const ms = join ? members(join[0], join[1], cols) : [c.n];
      l.verbunden = l.verbunden.filter((j) => j !== join);
      ms.forEach((x) => { l.gesperrt.add(x); l.geteilt.delete(x); });
    } else if (kind === 'unblock') l.gesperrt.delete(c.n);
    else if (kind === 'split') l.geteilt.add(c.n);
    else if (kind === 'unsplit') l.geteilt.delete(c.n);
    else if (kind === 'separate') l.verbunden = l.verbunden.filter((j) => j !== join);
    await saveLayout(l);
  }
  function windowKey(ev) { if (ev.key === 'Escape') { if (menu) closeMenu(); drag = null; } }
  function stock(mode, e) { stockMode = mode; stockEntry = { ...e, kiste: box?.bezeichnung }; stockOpen = true; }
  // An empty storage place (no stock, nothing reserved) can be removed; the server also
  // refuses while an open order line will be stored there. Journal rows stay.
  const removable = (e) => Math.abs(e.menge ?? 0) < 1e-9 && Math.abs(e.mengeres ?? 0) < 1e-9;
  let removeEntry = $state(null);
  let removeOpen = $state(false);
  let removing = $state(false);
  const placeName = (e) => [box?.bezeichnung ?? t('storage.without_box'), e.lagernr ? `${t('storage.compartment')} ${e.lagernr}` : '', [e.bauteil, e.variante].filter(Boolean).join(' ')].filter(Boolean).join(' · ');
  function askRemove(e) { removeEntry = e; removeOpen = true; }
  // the whole storage place to another box / compartment: the same PUT /stock/{id} as the
  // place settings in the part window (a split drawer's half is named 14v / 14h)
  let moveEntry = $state(null);
  let moveOpen = $state(false);
  let moveError = $state(null);
  const moveFields = $derived([
    { key: 'kiste_id', label: t('storage.box'), type: 'select', options: opts(lookups.boxes), numeric: true },
    { key: 'lagernr', label: t('storage.compartment'), hint: t('storage.move_place_fach_hint') },
  ]);
  let moveValues = $state({});
  function askMove(e) { moveEntry = e; moveValues = { id: e.id, kiste_id: e.kiste_id ?? null, lagernr: e.lagernr ?? null }; moveError = null; moveOpen = true; }
  async function movePlace(v) {
    moveError = null;
    if (!Object.keys(v).length) return;
    try { await api.put(`/stock/${moveEntry.id}`, v); toast(t('storage.moved')); refresh(); } catch (e) { moveError = e.message ?? String(e); throw e; }
  }
  // pictures of a row's variant and part; the drawer reloads after a change
  let picsEntry = $state(null);
  let picsOpen = $state(false);
  function openPics(e) { picsEntry = e; picsOpen = true; }
  async function removePlace() {
    if (!removeEntry || removing) return;
    removing = true;
    try { const r = await api.del(`/stock/${removeEntry.id}`); toast(r?.warnung ? `${t('common.deleted')} – ${r.warnung}` : t('common.deleted')); removeOpen = false; refresh(); } catch (e) { fail(e); } finally { removing = false; }
  }
  const low = (e) => e.mengemin > 0 && e.mengemin >= (e.menge ?? 0);
  // a grid cell names part and variant: two variants of one part in a drawer
  // ("USB-A Buchse · liegend 90° THT" / "… SMD") are told apart; the full text as tooltip
  const cellName = (e) => [e.bauteil, e.variante?.trim()].filter(Boolean).join(' · ');
  const cellTitle = (e) => [cellName(e), e.gehause?.trim(), e.artikelnr?.trim()].filter(Boolean).join(' · ');
  // value of places (price per piece: variant, else cheapest supplier offer; see /stock/value)
  const valueOf = (items) => items.reduce((s, e) => s + (e.wert ?? 0), 0);
  const priceTitle = (e) => e.preis_stueck == null ? t('inventory.src_none')
    : `${money(e.preis_stueck)} € / ${t('inventory.piece')} · ${e.preis_quelle === 'variante' ? t('inventory.src_variant') : e.lieferant ? t('inventory.src_offer_from', { name: e.lieferant }) : t('inventory.src_offer')}`;
  const boxValue = $derived.by(() => {
    const stocked = contents.filter((e) => (e.menge ?? 0) > 0);
    return { wert: valueOf(contents), places: stocked.length, priced: stocked.filter((e) => e.preis_stueck != null).length };
  });
</script>

<div class="layout" class:has-detail={sel !== null}>
  <aside class="boxes">
    <div class="tools">
      <input type="search" class="grow" bind:value={filter} placeholder={t('common.filter')} aria-label={t('common.filter')} />
      <button class="btn" onclick={newBox}>{t('storage.new_box')}</button>
    </div>
    <div class="scroll">
      <button class="boxrow" class:sel={sel === 0} onclick={() => pickBox(0)}>
        <span class="grow muted">{t('storage.without_box')}</span>
      </button>
      {#each groups as [loc, list]}
        {#if loc}<h3 class="loc">{loc}</h3>{/if}
        {#each list as b (b.id)}
          <button class="boxrow" class:sel={sel === b.id} onclick={() => pickBox(b.id)}>
            <span class="grow"><strong>{b.bezeichnung}</strong>{#if b.nummer} <span class="mono muted">{b.nummer}</span>{/if}</span>
            {#if b.wert > 0}<span class="num muted small bval" title={t('inventory.value')}>{euro(b.wert)}</span>{/if}
            <span class="num muted small">{b.eintraege}</span>
          </button>
        {/each}
      {/each}
    </div>
  </aside>

  <section class="content scroll">
    {#if sel === null}
      <p class="empty">{t('storage.select')}</p>
    {:else}
      <header class="head">
        {#if boxPic}
          <!-- without a picture of its own the box shows its template's (not copied) -->
          <span class="boxpic" class:tpl={boxPicTpl} title={boxPicTpl ? t('storage.template_photo', { name: box.kistenart ?? '' }) : null}>
            <Photo id={boxPic} size={96} preview={900} alt={box.bezeichnung} />
          </span>
        {/if}
        <form id={formId} class="grow edit" onsubmit={saveEdit}>
          {#if sel > 0 && formFor === sel}
            <h1 class="sr-only">{box?.bezeichnung ?? form.bezeichnung ?? ''}</h1>
            <input id={`${uid}-lagerort`} class="loc" type="text" bind:value={form.lagerort} aria-label={t('storage.location')} placeholder={t('storage.location')} title={t('storage.inline_hint')} />
            <div class="namerow">
              <input id={`${uid}-name`} class="name" type="text" bind:value={form.bezeichnung} required={nameChanged} aria-label={t('common.name')} placeholder={t('common.name')} title={t('storage.inline_hint')} />
              <input id={`${uid}-nummer`} class="nummer mono" type="number" step="1" bind:value={form.nummer} aria-label={t('storage.number')} placeholder={t('storage.number')} />
            </div>
            <input id={`${uid}-info`} class="info" type="text" bind:value={form.info} aria-label={t('common.info')} placeholder={t('common.info')} />
            <textarea id={`${uid}-bemerkung`} class="note" rows="1" bind:value={form.bemerkung} aria-label={t('common.note')} placeholder={t('common.note')}></textarea>
          {:else}
            {#if box?.lagerort}<p class="muted small">{box.lagerort}</p>{/if}
            <h1>{sel === 0 ? t('storage.without_box') : (box?.bezeichnung ?? '')}</h1>
          {/if}
          <p class="muted">{t('storage.entries')}: {contents.length} · {t('storage.pieces')}: {qty(contents.reduce((s, e) => s + (e.menge ?? 0), 0))}{#if boxValue.places}{' '}· {t('inventory.value')} {euro(boxValue.wert)}{#if boxValue.priced < boxValue.places}{' '}({t('storage.value_coverage', { n: boxValue.priced, of: boxValue.places })}){/if}{/if}</p>
          {#if boxProjects.length}
            <p class="small boxprojects">{t('location.box_projects')}:
              {#each boxProjects as p, i (p.rolle + p.projekt_id)}{#if i}, {/if}<a href={`#/projects/${p.projekt_id}`}>{p.bezeichnung}</a>
                <span class="muted">({p.rolle === 'projektkiste' ? t('location.project_box') : t('location.kitting_box')}{#if p.fach} · {t('storage.compartment')} {p.fach}{/if}{#if p.status != null} · {t('location.status', { n: p.status })}{/if}{#if p.erben} · {t('location.inherit_n', { n: p.erben })}{/if})</span>{/each}
            </p>
          {/if}
          {#if box?.kistenart}
            <!-- the template and where to get another box like it -->
            <p class="muted small">{t('storage.box_kind')}: {box.kistenart}{#if box.bezug_lieferant || box.bezug_bestellnr || box.bezug_produkttyp} · {t('boxkind.source')}: {[box.bezug_lieferant, box.bezug_produkttyp, box.bezug_bestellnr, box.bezug_preis > 0 ? Number(box.bezug_preis).toLocaleString(undefined, { style: 'currency', currency: 'EUR' }) : ''].filter(Boolean).join(' – ')}{/if}{#if box.bezug_hersteller} · {t('boxkind.manufacturer')}: {box.bezug_hersteller}{/if}{#if /^https?:\/\//i.test(box.bezug_url ?? '')} <a href={box.bezug_url} target="_blank" rel="noopener noreferrer">{t('boxkind.shop')}</a>{/if}</p>
          {/if}
        </form>
        {#if dirty}
          <button class="btn primary" type="submit" form={formId} disabled={savingEdit || nameBlank}>{t('common.save')}</button>
          <button class="btn" type="button" onclick={discard}>{t('common.discard')}</button>
        {/if}
        <StaleHint {stale} onreload={reloadBox} />
        {#if sel > 0}
          <button class="btn" onclick={() => printLabel('kiste')}>{t('print.box_label')}</button>
          {#if sorter}<button class="btn" onclick={() => printLabel('inhalt')}>{t('print.contents')}</button>
            <button class="btn" onclick={() => printLabel('fach')}>{t('print.fach_labels')}</button>{/if}
          <button class="btn" onclick={() => go('inventory', null, { kiste: sel })}>{t('inventory.title')}</button>
          <button class="btn" onclick={editBox}>{t('common.edit')}</button>
          <button class="btn quiet danger" onclick={deleteBox} disabled={contents.length > 0}>{t('common.delete')}</button>
        {/if}
      </header>

      <!-- keyed by box: a new box starts scrolled to its left edge, not where the last one was -->
      {#key sel}
      {#if grid}
        <div class="trayscroll" style:--cols={grid.cols}><div class="tray" style:--cols={grid.cols} role="group" aria-label={t('storage.compartments')}>
          {#each grid.cells as c (c.x + ':' + c.y)}
            <div class="cell" class:filled={c.items.length} class:low={c.items.some(low)} class:hl={c.items.some((e) => e.id === hover)}>
              {#each c.items as e (e.id)}
                <div class="crow">
                  <a href={`#/parts/${e.bauteil_id}`} onclick={partClick(e.bauteil_id, refresh, trailFor(null, e))} title={cellTitle(e)}>
                    <span class="cname">{cellName(e)}</span>
                    <span class="cqty mono">{qty(e.menge)}</span>
                  </a>
                  <Photo id={pic(e)} size={26} alt={e.bauteil} />
                </div>
              {/each}
              {#if !c.items.length}<span class="pos mono">{c.x}/{c.y}</span>{:else if valueOf(c.items) > 0}<span class="dval mono" title={t('storage.drawer_value')}>{euro(valueOf(c.items))}</span>{/if}
            </div>
          {/each}
        </div></div>
      {/if}

      {#if sorter}
        <div class="trayscroll" style:--cols={sorter.cols} style:max-width={sorter.fit}><div class="tray sorter" style:--cols={sorter.cols} role="list" style:--ar={sorter.ar} class:prop={sorter.ar} aria-label={t('storage.drawers')}>
          {#each sorter.cells as c (c.nr)}
            <!-- svelte-ignore a11y_no_noninteractive_element_interactions (the menu also opens from the drawer's button by keyboard) -->
            <div class="cell drawer" role="listitem" aria-label={`${t('storage.drawer')} ${c.nr}${c.blocked ? ': ' + t('storage.blocked') : headOf(c) ? ' – ' + headOf(c) : ''}`}
              style:grid-column={`${c.col} / span ${c.w}`} style:grid-row={`${c.row} / span ${c.h}`}
              class:span={c.w * c.h > 1} class:blocked={c.blocked} class:dragsel={dragSet.has(c.n)}
              class:filled={c.items.length} class:low={c.items.some(low)} class:hl={c.items.some((e) => e.id === hover)}
              onpointerdown={(ev) => startDrag(ev, c)} onpointerenter={(ev) => overDrag(ev, c)} oncontextmenu={(ev) => openMenu(ev, c)}>
              {#if c.blocked}
                <button type="button" class="dhead" onclick={(ev) => openMenu(ev, c)} title={t('storage.blocked')}><span class="dnr mono">{c.nr}</span></button>
              {:else}
                <button type="button" class="dhead" onclick={() => openDrawer(c)} title={drawerTitle(c)}><span class="dnr mono">{c.nr}</span>{#if headOf(c)}<span class="dlabel">{headOf(c)}</span>{/if}{#if valueOf(c.items) > 0}<span class="dval mono" title={t('storage.drawer_value')}>{euro(valueOf(c.items))}</span>{/if}</button>
                {#each c.halves ?? [{ half: '', items: c.items }] as x (x.half)}
                  <div class:half={x.half}>
                    {#if x.half}<span class="hnr small">{x.half === 'v' ? t('storage.front') : t('storage.back')}{#if x.label} – {x.label}{/if}</span>{/if}
                    {#each x.items as e (e.id)}
                      <a class="ditem" draggable="false" class:low={low(e)} href={`#/parts/${e.bauteil_id}`} onclick={partClick(e.bauteil_id, refresh, trailFor(c, e))} onmouseenter={() => (hover = e.id)} onmouseleave={() => (hover = null)} onfocus={() => (hover = e.id)} onblur={() => (hover = null)} title={cellTitle(e)}>
                        <span class="cname">{cellName(e)}{#if e.gehause} <span class="dgeh">{e.gehause}</span>{/if}</span>
                        <span class="cqty mono">{qty(e.menge)}</span>
                      </a>
                    {/each}
                  </div>
                {/each}
              {/if}
            </div>
          {/each}
        </div></div>
        {#if sel > 0}<p class="muted small">{t('storage.grid_hint')}</p>{/if}
        {#if sorter.rest.length}<p class="muted small">{t('storage.no_drawer', { n: sorter.rest.length })}</p>{/if}
      {/if}
      {/key}

      {#if contents.length}
        <table class="data">
          <thead><tr><th>{t('storage.compartment')}</th><th>{t('parts.title')}</th><th>{t('variant.name')}</th><th class="num">{t('storage.quantity')}</th><th class="num">{t('storage.minimum')}</th><th class="num">{t('inventory.value')}</th><th></th></tr></thead>
          <tbody>
            {#each contents as e (e.id)}
              <tr class:low={low(e)} class:hl={e.id === hover} onmouseenter={() => (hover = e.id)} onmouseleave={() => (hover = null)}>
                <td><span class="mono">{e.lagernr ?? ''}</span>{#if e.lagerposx} <span class="muted mono">({e.lagerposx}/{e.lagerposy})</span>{/if}{#if labels.form[e.id]}<input id={`${uid}-label-${e.id}`} class="ie lbl small" type="text" form={formId} bind:value={labels.form[e.id].bezeichnung} aria-label={`${t('storage.content_label')} ${e.lagernr ?? ''}`} placeholder={t('storage.content_label')} title={t('storage.content_label_hint')} />{/if}</td>
                <td><span class="withpic"><Photo id={pic(e)} alt={e.bauteil} /><a href={`#/parts/${e.bauteil_id}`} onclick={partClick(e.bauteil_id, refresh, trailFor(cellOf(e), e))}><strong>{e.bauteil}</strong></a></span></td>
                <td>{e.variante ?? ''} <span class="muted">{e.gehause ?? ''}</span>{#if e.artikelnr}<div class="mono muted small">{e.artikelnr}</div>{/if}</td>
                <td class="num mono strong">{qty(e.menge)}<ReserveNote {e} onrefill={refill} /><ReservedNote r={e} compact /></td>
                <td class="num mono">{e.mengemin ? qty(e.mengemin) : ''}</td>
                <td class="num mono" class:muted={e.preis_stueck == null} title={priceTitle(e)}>{e.preis_stueck != null ? euro(e.wert) : '–'}</td>
                <td class="num rowbtns">
                  <button class="btn small" onclick={() => stock('in', e)} title={t('storage.book_in')}>+</button>
                  <button class="btn small" onclick={() => stock('out', e)} title={t('storage.book_out')}>−</button>
                  <button class="btn small quiet" onclick={() => stock('count', e)}>{t('storage.count')}</button>
                  <button class="btn small quiet" onclick={() => stock('move', e)}>{t('storage.transfer')}</button>
                  <button class="btn small quiet danger" onclick={() => askRemove(e)} disabled={!removable(e)} title={removable(e) ? t('storage.remove_place_hint') : t('storage.remove_place_blocked')}>{t('storage.remove_place')}</button>
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="empty">{t('storage.empty_box')}</p>
      {/if}
      {#if sel > 0}<PhotoManager kind="box" id={sel} label={t('photos.box')} onchange={loadBoxes} note={boxPicTpl ? t('storage.template_photo_used', { name: box.kistenart ?? '' }) : ''} />{/if}
    {/if}
  </section>
</div>

<svelte:window onpointerup={endDrag} onblur={() => (drag = null)} onkeydown={windowKey} onpointerdown={(ev) => { if (menu && !ev.target.closest?.('.gridmenu')) closeMenu(false); }} />
{#if menu}
  <div class="gridmenu" role="menu" tabindex="-1" bind:this={menuEl} onkeydown={menuKey} style:left={`${menu.x}px`} style:top={`${menu.y}px`} aria-label={`${t('storage.drawer')} ${menu.c.nr}`}>
    {#if menu.c.blocked}
      <button type="button" role="menuitem" onclick={() => act('unblock')}>{t('storage.menu_unblock')}</button>
    {:else}
      <button type="button" role="menuitem" onclick={() => act('block')} disabled={menu.c.items.length > 0}>{t('storage.menu_block')}</button>
      {#if menu.c.halves}
        <button type="button" role="menuitem" onclick={() => act('unsplit')} disabled={menu.c.items.length > 0}>{t('storage.menu_unsplit')}</button>
      {:else}
        <button type="button" role="menuitem" onclick={() => act('split')} disabled={menu.c.items.length > 0}>{t('storage.menu_split')}</button>
      {/if}
      {#if menu.c.w * menu.c.h > 1}<button type="button" role="menuitem" onclick={() => act('separate')}>{t('storage.menu_separate')}</button>{/if}
      <button type="button" role="menuitem" onclick={() => askRename()}>{t('storage.menu_rename')}</button>
    {/if}
  </div>
{/if}
<Window bind:open={drawerOpen} width={820} name="drawer" onclose={closeDrawer} trail={drawer ? [{ label: box?.bezeichnung ?? '', onclick: () => (drawerOpen = false) }, { label: drawerTitle(drawer) }] : []}>
  {#if drawer}
    <div class="drawerbar">
      {#if dirty}
        <button class="btn small primary" type="submit" form={formId} disabled={savingEdit || nameBlank}>{t('common.save')}</button>
        <button class="btn small" type="button" onclick={discard}>{t('common.discard')}</button>
        <span class="grow"></span>
      {/if}
      <!-- the drawer's own designation: one per drawer, also for a split one; saved when it changes -->
      {#key drawer.name}<input id={`${uid}-drawerlabel`} class="drawerlabel small" type="text" value={drawer.name ?? ''} disabled={saving} bind:this={drawerNameEl}
        onchange={(ev) => saveDrawerName(drawer, ev.currentTarget.value)} onkeydown={(ev) => { if (ev.key === 'Enter') ev.currentTarget.blur(); }}
        placeholder={derivedOf(drawer) || t('storage.drawer_label_field')} aria-label={t('storage.drawer_label_field')} title={t('storage.drawer_label_field_hint')} />{/key}
      <button class="btn small primary" onclick={() => (putOpen = true)}>{t('putaway.title')}</button>
      <!-- the same split / unsplit as the grid's context menu, under the same rule: only an empty drawer -->
      <!-- one button for both, so keyboard focus stays on it when the label changes -->
      <button class="btn small" onclick={() => act(drawer.halves ? 'unsplit' : 'split', drawer)} disabled={saving || drawer.items.length > 0} title={drawer.items.length ? t('storage.split_needs_empty') : drawer.halves ? t('storage.menu_unsplit') : t('storage.menu_split')}>{drawer.halves ? t('storage.menu_unsplit') : t('storage.drawer_split')}</button>
      <!-- the label prints what is stored: save typed labels first -->
      <button class="btn small" onclick={() => printLabel('fach', drawerLabelPick(drawer))} disabled={dirty || saving} title={dirty ? t('storage.save_before_print') : undefined}>{t('print.drawer_label')}</button>
    </div>
    {#if drawer.items.length}
      <table class="data">
        <thead><tr><th>{t('parts.title')}</th><th>{t('variant.name')}</th><th class="num">{t('storage.quantity')}</th><th class="num">{t('storage.minimum')}</th><th class="num">{t('inventory.value')}</th><th></th></tr></thead>
        <tbody>
          {#each drawer.items as e (e.id)}
            <tr class:low={low(e)}>
              <td><span class="withpic"><Photo id={pic(e)} alt={e.bauteil} /><a href={`#/parts/${e.bauteil_id}`} onclick={partClick(e.bauteil_id, refresh, trailFor(drawer, e))}><strong>{e.bauteil}</strong></a></span>
                {#if labels.form[e.id]}<input id={`${uid}-dlabel-${e.id}`} class="ie lbl small" type="text" form={formId} bind:value={labels.form[e.id].bezeichnung} aria-label={`${t('storage.content_label')} ${e.lagernr ?? ''}`} placeholder={t('storage.content_label')} title={t('storage.content_label_hint')} />{/if}</td>
              <td>{e.variante ?? ''} <span class="muted">{e.gehause ?? ''}</span>{#if e.artikelnr}<div class="mono muted small">{e.artikelnr}</div>{/if}</td>
              <td class="num mono strong">{qty(e.menge)}<ReserveNote {e} onrefill={refill} /><ReservedNote r={e} compact /></td>
              <td class="num mono">{e.mengemin ? qty(e.mengemin) : ''}</td>
              <td class="num mono" class:muted={e.preis_stueck == null} title={priceTitle(e)}>{e.preis_stueck != null ? euro(e.wert) : '–'}</td>
              <td class="num rowbtns">
                <button class="btn small" onclick={() => stock('in', e)} title={t('storage.book_in')}>+</button>
                <button class="btn small" onclick={() => stock('out', e)} title={t('storage.book_out')}>−</button>
                <button class="btn small quiet" onclick={() => stock('count', e)}>{t('storage.count')}</button>
                <button class="btn small quiet" onclick={() => stock('move', e)}>{t('storage.transfer')}</button>
                <button class="btn small quiet" onclick={() => askMove(e)} title={t('storage.move_place_hint')}>{t('storage.move_place')}</button>
                <button class="btn small quiet" onclick={() => openPics(e)}>{t('photos.title')}</button>
                <button class="btn small quiet danger" onclick={() => askRemove(e)} disabled={!removable(e)} title={removable(e) ? t('storage.remove_place_hint') : t('storage.remove_place_blocked')}>{t('storage.remove_place')}</button>
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="empty">{t('storage.empty_drawer')}</p>
    {/if}
  {/if}
</Window>
<FormDialog bind:open={boxOpen} title={editId ? t('common.edit') : t('storage.new_box')} fields={boxFields} values={boxValues} error={boxError} onsave={saveBox} />
{#if sel > 0}<LabelPrint bind:open={printOpen} kind={printKind} owner={{ tabelle: 'kiste', id: sel }} defaults={printDefaults} onnames={loadBoxes} />{/if}
<FormDialog bind:open={renameOpen} title={renameFor ? t('storage.rename_title', { nr: renameFor.nr }) : ''} fields={renameFields} values={renameValues} error={renameError} onsave={renameSave} width={480} />
{#if drawer}<PutAway bind:open={putOpen} box={box} places={drawer.halves ? drawer.halves.map((x) => x.nr) : [drawer.nr]} ondone={refresh} />{/if}
<StockDialog bind:open={stockOpen} mode={stockMode} entry={stockEntry} boxes={lookups.boxes} />
<ReserveRefill bind:open={refillOpen} id={refillId} />
<Modal bind:open={leaveOpen} title={t('settings.leave_title')} width={440} name="storage-leave">
  <p>{t('storage.leave_q')}</p>
  {#snippet actions()}
    <button class="btn" type="button" onclick={cancelLeave}>{t('common.cancel')}</button>
    <button class="btn danger" type="button" onclick={confirmLeave}>{t('ini.discard')}</button>
  {/snippet}
</Modal>
<Modal bind:open={removeOpen} title={t('storage.remove_place_title')} width={440} name="remove-place">
  {#if removeEntry}<p>{t('storage.remove_place_q', { name: placeName(removeEntry) })}</p>{/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (removeOpen = false)}>{t('common.cancel')}</button>
    <button class="btn danger" type="button" onclick={removePlace} disabled={removing}>{t('storage.remove_place')}</button>
  {/snippet}
</Modal>
<FormDialog bind:open={moveOpen} title={moveEntry ? `${t('storage.move_place_title')}: ${placeName(moveEntry)}` : t('storage.move_place_title')} fields={moveFields} values={moveValues} onsave={movePlace} saveLabel={t('storage.move_place')} error={moveError} />
<Modal bind:open={picsOpen} title={picsEntry ? t('photos.dialog_title', { name: [picsEntry.bauteil, picsEntry.variante].filter(Boolean).join(' · ') }) : t('photos.title')} width={640} name="drawer-photos">
  {#if picsEntry}
    {#if picsEntry.bauteilvariante_id}
      <PhotoManager kind="variant" id={picsEntry.bauteilvariante_id} label={t('photos.variant', { name: [picsEntry.variante, picsEntry.gehause].filter(Boolean).join(' · ') || `#${picsEntry.bauteilvariante_id}` })} onchange={refresh} note={picsEntry.gehause_foto_id ? t('photos.package_used', { name: picsEntry.gehause ?? '' }) : ''} />
    {/if}
    {#if picsEntry.bauteil_id}<PhotoManager kind="part" id={picsEntry.bauteil_id} label={t('photos.part')} onchange={refresh} />{/if}
  {/if}
</Modal>

<style>
  .drawerbar { display: flex; justify-content: flex-end; gap: var(--s2); margin-bottom: var(--s2); }
  .layout { display: grid; grid-template-columns: 300px 1fr; height: 100%; min-height: 0; }
  .boxes { display: grid; grid-template-rows: auto 1fr; grid-template-columns: minmax(0, 1fr); min-height: 0; min-width: 0; overflow: hidden; border-right: 1px solid var(--line); background: var(--silk); }
  .tools { display: flex; gap: var(--s2); padding: var(--s3); border-bottom: 1px solid var(--line); }
  .tools input { min-width: 0; }
  .loc { font-size: 0.84rem; color: var(--ink-3); padding: var(--s3) var(--s3) var(--s1); font-weight: 700; }
  .boxrow { display: flex; width: 100%; gap: var(--s2); align-items: baseline; text-align: left; border: 0; background: none; padding: 6px var(--s3); cursor: pointer; border-left: 3px solid transparent; white-space: normal; overflow-wrap: anywhere; }
  .boxrow:hover { background: #eef2f0; }
  .boxrow.sel { background: var(--copper-tint); border-left-color: var(--copper); }
  .content { padding: var(--s5); display: grid; grid-template-columns: minmax(0, 1fr); grid-auto-rows: max-content; gap: var(--s4); align-content: start; }
  .head { display: flex; gap: var(--s2); align-items: flex-start; }
  /* inline editing like the part window: text until hovered, a field when focused */
  .edit { display: grid; gap: 2px; max-width: 80ch; min-width: 0; }
  .edit input, .edit textarea { border: 1px solid transparent; background: transparent; border-radius: var(--r-s); padding: 2px var(--s2); margin-left: calc(-1 * var(--s2)); font: inherit; color: inherit; min-width: 0; }
  .edit input:hover, .edit textarea:hover { border-color: var(--line-2); background: var(--silk); }
  .edit input:focus, .edit textarea:focus { border-color: var(--copper); background: #fff; outline: none; }
  .edit .loc { font-size: 0.86rem; color: var(--ink-3); }
  .namerow { display: flex; gap: var(--s2); align-items: baseline; min-width: 0; }
  .edit .name { font-size: 1.6rem; font-weight: 700; flex: 1 1 auto; }
  .edit .nummer { flex: 0 1 10ch; width: 10ch; color: var(--ink-3); }
  .edit .info { font-weight: 700; color: var(--ink-2); }
  .edit .note { resize: vertical; field-sizing: content; min-height: 1.6em; color: var(--ink-2); }
  .edit ::placeholder { color: transparent; }
  .edit :hover::placeholder, .edit :focus::placeholder { color: var(--ink-3); }
  .edit .nummer { appearance: textfield; }
  .edit .nummer::-webkit-inner-spin-button, .edit .nummer::-webkit-outer-spin-button { -webkit-appearance: none; margin: 0; }
  .lbl { display: block; width: 100%; max-width: 28ch; margin-top: 2px; color: var(--ink-3); font-size: 0.86rem; }
  .drawerbar .grow { flex: 1; }
  .drawerlabel { flex: 0 1 24ch; min-width: 12ch; }
  .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; border: 0; }

  /* The compartment tray: a sorting box seen from above. */
  .tray {
    display: grid; grid-template-columns: repeat(var(--cols), minmax(84px, 1fr)); gap: 6px;
    padding: 10px; background: #2a3532; border-radius: var(--r-m);
    box-shadow: inset 0 2px 6px rgba(0, 0, 0, 0.45);
  }
  .cell {
    grid-template-columns: minmax(0, 1fr); min-height: 64px; border-radius: 3px; padding: 6px; display: grid; align-content: space-between; gap: 2px;
    background: #3a4643; color: #9fb0ab;
  }
  .cell.filled { background: var(--silk); color: var(--ink); box-shadow: 0 1px 0 rgba(255, 255, 255, 0.4) inset; }
  .cell.low { background: var(--amber-tint); box-shadow: inset 0 0 0 2px var(--amber); }
  .cell.hl { box-shadow: inset 0 0 0 2px var(--copper); }
  .cell a { color: inherit; text-decoration: none; display: grid; gap: 2px; min-width: 0; }
  /* The tray fills the content width (cells grow up to about 240px each); only when the
     window is too narrow for the cells' minimum width does it scroll, starting at the left. */
  .trayscroll { overflow-x: auto; min-width: 0; max-width: calc(var(--cols) * 240px); }
  .trayscroll .tray { min-width: min-content; max-width: none; box-sizing: border-box; }
  .tray.sorter { grid-template-columns: repeat(var(--cols), minmax(120px, 1fr)); }
  .drawer { align-content: start; min-height: 72px; }
  .tray.sorter.prop .drawer { aspect-ratio: var(--ar); min-height: auto; }
  .tray.sorter.prop .drawer.span { aspect-ratio: auto; }
  .tray.sorter { grid-auto-rows: minmax(72px, auto); user-select: none; }
  .drawer.blocked { background: repeating-linear-gradient(135deg, #2f3a37 0 8px, #3a4643 8px 16px); }
  .drawer.blocked .dnr { color: #6f807b; text-decoration: line-through; }
  .drawer.dragsel { box-shadow: inset 0 0 0 3px var(--copper); }
  .half { border-top: 1px dashed var(--line); padding-top: 2px; display: grid; gap: 2px; }
  .cell:not(.filled) .half { border-top-color: #56645f; }
  .hnr { color: var(--ink-3); font-weight: 700; }
  .cell:not(.filled) .hnr { color: #9fb0ab; }
  .gridmenu { position: fixed; z-index: 50; display: grid; min-width: 200px; padding: 4px; background: var(--silk); border: 1px solid var(--line); border-radius: var(--r-m); box-shadow: 0 6px 20px rgba(0, 0, 0, 0.25); }
  .gridmenu button { text-align: left; border: 0; background: none; padding: 6px 10px; border-radius: 3px; font: inherit; cursor: pointer; color: var(--ink); }
  .gridmenu button:hover:not(:disabled), .gridmenu button:focus-visible { background: var(--copper-tint); }
  .gridmenu button:disabled { color: var(--ink-3); cursor: default; }
  .dhead { display: flex; gap: 6px; align-items: baseline; min-width: 0; border: 0; background: none; padding: 0; margin: 0; color: inherit; font: inherit; text-align: left; cursor: pointer; border-radius: 2px; }
  .dhead:hover .dnr { color: var(--copper-2); }
  .dhead:focus-visible { outline: 2px solid var(--copper); outline-offset: 2px; }
  .dnr { font-size: 0.95rem; font-weight: 700; color: var(--ink-3); }
  .dval { margin-left: auto; font-size: 0.72rem; color: var(--ink-3); white-space: nowrap; }
  .bval { white-space: nowrap; }
  .cell:not(.filled) .dnr { color: #9fb0ab; }
  .dlabel { font-size: 0.78rem; font-weight: 700; line-height: 1.2; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .cell a.ditem { display: flex; min-width: 0; justify-content: space-between; gap: 4px; align-items: baseline; }
  .ditem:hover .cname { text-decoration: underline; }
  .ditem .cname { font-weight: 400; font-size: 0.76rem; display: block; white-space: nowrap; min-width: 0; flex: 1 1 0; contain: inline-size; } /* a long part · variant name never widens the drawer columns */
  .ditem.low .cqty { color: var(--amber); font-weight: 700; }
  .ditem .cqty { font-size: 0.82rem; flex: none; white-space: nowrap; }
  .dgeh { color: var(--ink-3); }
  .cname { font-size: 0.82rem; font-weight: 700; line-height: 1.2; overflow: hidden; text-overflow: ellipsis; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow-wrap: anywhere; }
  .cqty { font-size: 1rem; color: var(--copper-2); }
  .pos { font-size: 0.72rem; align-self: end; }
  .strong { font-weight: 700; }
  .withpic { display: inline-flex; gap: var(--s2); align-items: center; }
  .crow { display: flex; justify-content: space-between; gap: 4px; align-items: flex-start; }
  .rowbtns { white-space: nowrap; }
  tr.low td { background: var(--amber-tint); }
  table.data tr.hl td { background: var(--copper-tint); }
  @media (max-width: 900px) {
    .layout { grid-template-columns: 1fr; }
    .layout.has-detail .boxes { display: none; }
    .layout:not(.has-detail) .content { display: none; }
    .tray.sorter { grid-template-columns: repeat(var(--cols), minmax(96px, 1fr)); }
  }
  .boxpic { display: inline-flex; }
  .boxpic.tpl { opacity: 0.85; outline: 1px dashed var(--line); outline-offset: 2px; border-radius: var(--r-s); }
</style>
