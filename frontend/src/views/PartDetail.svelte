<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { untrack } from 'svelte';
  import { api, qs, storedPath, localPath, datasheetHref } from '../lib/api.js';
  import { t, codeText } from '../lib/i18n.svelte.js';
  import { ask, askDelete, leaveGuard } from '../lib/confirm.svelte.js';
  import { qty, money, dateTime } from '../lib/format.js';
  import { go, setLeaveGuard } from '../lib/router.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups, opts, loadLookups } from '../lib/lookups.svelte.js';
  import { createAddress } from '../lib/addressDialog.svelte.js';
  import { app } from '../lib/app.svelte.js';
  import FormDialog from '../components/FormDialog.svelte';
  import StockDialog from '../components/StockDialog.svelte';
  import ReserveNote from '../components/ReserveNote.svelte';
  import ReservedNote from '../components/ReservedNote.svelte';
  import ReserveRefill from '../components/ReserveRefill.svelte';
  import AuditTable from '../components/AuditTable.svelte';
  import DocLink from '../components/DocLink.svelte';
  import Photo from '../components/Photo.svelte';
  import { shopUrl } from '../lib/shop.js';
  import { can, loggedIn } from '../lib/auth.svelte.js';
  import PathField from '../components/PathField.svelte';
  import CadVariant from '../components/CadVariant.svelte';
  import PhotoManager from '../components/PhotoManager.svelte';
  import PartMove from '../components/PartMove.svelte';
  import { partPopup } from '../lib/partpopup.svelte.js';
  import LabelPrint from '../components/LabelPrint.svelte';
  import Datasheets from '../components/Datasheets.svelte';
  import { rowEdits, norm } from '../lib/rowedits.svelte.js';
  import { watchChanges, partTouched } from '../lib/changes.js';
  import StaleHint from '../components/StaleHint.svelte';
  import ShopOffer from '../components/ShopOffer.svelte';
  import { loadShops, readyShops, isShopSupplier } from '../lib/shops.svelte.js';

  let { id, onchange, onclose = null } = $props();
  let d = $state(null);
  let tab = $state('variants');
  // variant whose datasheets the Datasheets tab shows (with the part's); null = all
  let sheetsFor = $state(null);
  $effect(() => { id; sheetsFor = null; });
  function showSheets(v) { sheetsFor = v.id; tab = 'datasheets'; }
  // variants whose CAD data (symbol, footprints, 3D models) is unfolded below their row
  let cadOpen = $state({});
  // CAD data of the part: loaded once for all open variant rows (GET /parts/{id}/cad
  // reads the KiCad libraries), reloaded after a save so every row is current
  let cad = $state(null);
  let cadFor = null;
  $effect(() => { id; cadOpen = {}; cad = null; cadFor = null; });
  async function loadCad() {
    const want = id;
    cadFor = want;
    try { const r = await api.get(`/parts/${want}/cad`); if (cadFor === want) cad = r; } catch (e) { fail(e); }
  }
  $effect(() => {
    if (Object.values(cadOpen).some(Boolean) && untrack(() => cadFor) !== id) loadCad();
  });

  // dialogs
  let varOpen = $state(false);
  let varValues = $state({});
  let varId = $state(null);
  let varError = $state(null);
  let supOpen = $state(false);
  let supValues = $state({});
  let supId = $state(null);
  let entryOpen = $state(false);
  let placeOpen = $state(false);
  let placeValues = $state({});
  let placeError = $state(null);
  let entryValues = $state({});
  let entryId = $state(null);
  let stockOpen = $state(false);
  let stockMode = $state('in');
  let stockEntry = $state(null);
  let stockVariant = $state(null);

  // the part the loaded data belongs to, so a reload can tell itself apart from a switch
  let dFor = null;
  async function load() {
    const want = id;
    try {
      const r = await api.get(`/parts/${want}`);
      // a late answer for the part shown before must not land in this one (a save would write it here)
      if (want !== id) return;
      dFor = want; d = r;
      stale = false;
    } catch (e) { if (want === id) fail(e); }
  }
  $effect(() => { load(); });
  // live refresh: this part, its variants, storage places or orders changed elsewhere (not
  // those of other parts). With unsaved edits only a hint (the reload keeps them, but the user
  // decides when); saved or discarded meanwhile, it catches up by itself.
  let stale = $state(false);
  $effect(() => watchChanges(['part', 'variant', 'stock', 'order'], (b) => {
    if (!partTouched(b, id, d)) return;
    if (dirty) stale = true;
    else load();
  }));
  $effect(() => { if (stale && !dirty) untrack(load); });

  // the part's own fields are edited right in the popup; Save/Discard appear once changed
  // same list as the server (files::UPLOAD_EXTS)
  const UPLOAD_ACCEPT = '.pdf,.png,.jpg,.jpeg,.gif,.webp,.txt,.csv,.md,.doc,.docx,.xls,.xlsx,.odt,.ods,.zip,.step,.stp';
  const PART_KEYS = ['bezeichnung', 'tree_typ_id', 'beschreibung', 'info', 'handbuch'];
  let form = $state({});
  let base = {};
  let formFor = null;
  $effect(() => {
    if (!d) return;
    const fresh = Object.fromEntries(PART_KEYS.map((k) => [k, d.bauteil[k] ?? null]));
    untrack(() => {
      // a reload of the same part (after saving a variant, supplier or storage entry)
      // keeps the fields the user has changed but not saved yet; only a new part resets the form
      const next = { ...fresh };
      if (formFor === dFor) for (const k of PART_KEYS) if (norm(form[k]) !== norm(base[k])) next[k] = form[k];
      base = fresh;
      form = next;
      formFor = dFor;
    });
  });
  const partDirty = $derived(!!d && PART_KEYS.some((k) => norm(form[k]) !== norm(base[k])));
  // the variant rows and supplier offers are edited in place too, saved with the same button
  const varEdits = rowEdits(['bezeichnung', 'gehause_id', 'adr_id', 'artikelnr', 'info', 'bemerkung', 'status'], ['gehause_id', 'adr_id', 'status']);
  const supEdits = rowEdits(['bestellnr', 'epreis', 'vpemenge'], ['epreis', 'vpemenge']);
  $effect.pre(() => {
    if (!d) return;
    const vs = d.varianten, ss = d.lieferanten;
    untrack(() => {
      const lost = varEdits.sync(vs, dFor) + supEdits.sync(ss, dFor);
      if (lost) toast(t('common.edit_rows_gone', { n: lost }), 'error', 7000);
    });
  });
  const dirty = $derived(partDirty || varEdits.dirty || supEdits.dirty);
  // the selects of the variant rows need the packages and addresses
  $effect(() => { if (d?.varianten.length && !lookups.loaded) untrack(() => loadLookups().catch(() => {})); });
  // several part windows may be open (page and popup): ids per instance
  const uid = $props.id();
  // leaving the popup (✕, Esc, back, menu) with unsaved changes asks first
  $effect(() => {
    if (!dirty) return;
    // scope popup: closing this window asks only this guard, not the page's below it
    return setLeaveGuard(leaveGuard(t('parts.leave_q', { name: d?.bauteil?.bezeichnung ?? '' })), 'popup');
  });
  // datasheet upload into the database (elager_datenblatt), for the whole part, like the
  // upload of the Datasheets tab; EleLa's "Handbuch" path stays as it is
  // per part: another part opened meanwhile in this popup is not shown as uploading
  let uploadingFor = $state(null);
  const uploading = $derived(uploadingFor !== null && uploadingFor === id);
  async function uploadDatasheet(e) {
    const f = e.currentTarget.files?.[0];
    e.currentTarget.value = '';
    if (!f || uploading) return;
    const pid = id; // the popup may switch to another part meanwhile
    uploadingFor = pid;
    try {
      await api.upload(`/datasheets/file${qs({ part_id: pid, name: f.name })}`, f);
      toast(t('datasheets.stored', { name: f.name }));
      if (id === pid) refresh();
    } catch (err) { fail(err); } finally { if (uploadingFor === pid) uploadingFor = null; }
  }
  // datasheets of the table shown in the header: the first few by name, the rest as "+n"
  const SHEETS_SHOWN = 2;
  // files stored in the database are the datasheet (their URL is only the source); pure
  // references come after them
  const sheets = $derived([...(d?.datenblaetter ?? [])].sort((a, b) => (a.art === 'datei' ? 0 : 1) - (b.art === 'datei' ? 0 : 1)));
  const sheetName = (r) => r.bezeichnung || r.dateiname || r.url || `#${r.id}`;
  const sheetTitle = (r) => r.art === 'datei'
    ? [r.dateiname, r.url && `${t('datasheets.source')}: ${r.url}`].filter(Boolean).join('\n')
    : `${t('datasheets.link')}: ${r.url}`;
  let saving = $state(false);
  async function savePart(e) {
    e?.preventDefault();
    if (!dirty || saving) return;
    saving = true;
    try {
      if (partDirty) {
        const changes = {};
        for (const k of PART_KEYS) if (norm(form[k]) !== norm(base[k])) changes[k] = k === 'tree_typ_id' ? Number(form[k]) : norm(form[k]);
        await api.put(`/parts/${id}`, changes);
        base = { ...form };
      }
      // only the changed keys of each row; a saved row counts as saved even if a later one fails
      for (const [vid, c] of varEdits.changes()) { await api.put(`/variants/${vid}`, c); varEdits.saved(vid, c); }
      for (const [sid, c] of supEdits.changes()) { await api.put(`/suppliers/${sid}`, c); supEdits.saved(sid, c); }
      toast(t('common.saved'));
    } catch (err) { fail(err); } finally { saving = false; refresh(); }
  }
  // Enter in the name submits the header form like the other fields (the browser checks
  // the required name and the inline fields first)
  function enterSaves(e) {
    if (e.key !== 'Enter' || e.isComposing) return;
    e.preventDefault();
    e.currentTarget.form?.requestSubmit();
  }
  // the description grows with its text (one line when empty); field-sizing where supported,
  // else measured again on every change of text or width
  let descEl = $state();
  const fitDesc = () => {
    if (!descEl) return;
    descEl.style.height = 'auto';
    descEl.style.height = `${descEl.scrollHeight + 2}px`;
  };
  $effect(() => {
    form.beschreibung;
    if (descEl && !CSS.supports?.('field-sizing', 'content')) fitDesc();
  });
  $effect(() => {
    if (!descEl || CSS.supports?.('field-sizing', 'content') || typeof ResizeObserver === 'undefined') return;
    let w = descEl.clientWidth;
    // only a change of width re-wraps the text (own height changes would loop)
    const ro = new ResizeObserver(() => { if (descEl && descEl.clientWidth !== w) { w = descEl.clientWidth; fitDesc(); } });
    ro.observe(descEl);
    return () => ro.disconnect();
  });
  // discarding shows the current state again (another workstation may have changed it)
  const discard = () => { form = { ...base }; varEdits.discard(); supEdits.discard(); load(); };
  // a changed variant (e.g. its package) changes its CAD data too
  const refresh = () => { load(); onchange?.(); if (cadFor !== null) loadCad(); };

  const statusOpts = Array.from({ length: 8 }, (_, i) => ({ value: i, label: codeText('variante_status', i) }));
  const packageOpts = $derived(opts(lookups.packages));
  // main picture of a package (lookup list), shown next to its select
  const packagePhoto = (gid) => (gid == null ? null : (lookups.packages.find((g) => g.id === Number(gid))?.foto_id ?? null));
  const manufacturers = $derived(opts(lookups.addresses.filter((a) => a.hersteller)));
  const suppliers = $derived(opts(lookups.addresses.filter((a) => a.lieferant)));
  // a variant without a name is known by its package or article number
  const vlabel = (v) => [v.bezeichnung, v.gehause, v.artikelnr].filter(Boolean).join(' · ') || v.info || `#${v.id}`;
  const variantOpts = $derived((d?.varianten ?? []).map((v) => ({ value: v.id, label: vlabel(v) })));
  const variantName = (id) => { const v = d?.varianten.find((x) => x.id === id); return v ? vlabel(v) : ''; };
  // EleLa has no URL column for a supplier entry: the first URL in its note is the product page
  const productUrl = (s) => (s.bemerkung ?? '').match(/https?:\/\/[^\s<>"]+/)?.[0];
  const noteText = (s) => (s.bemerkung ?? '').replace(/https?:\/\/[^\s<>"]+/, '').trim();

  const variantFields = $derived([
    { key: 'bezeichnung', label: t('variant.name'), wide: true },
    { key: 'gehause_id', label: t('variant.package'), type: 'select', options: opts(lookups.packages), numeric: true, preview: packagePhoto, hint: t('variant.package_photo_hint') },
    { key: 'adr_id', label: t('variant.manufacturer'), type: 'select', options: manufacturers, numeric: true, add: () => createAddress({ hersteller: 1 }), addLabel: t('addresses.new') },
    { key: 'artikelnr', label: t('variant.article_no') },
    { key: 'artikelnr2', label: t('variant.article_no2') },
    { key: 'barcode', label: t('variant.barcode') },
    { key: 'smd', label: t('variant.smd'), type: 'checkbox' },
    { key: 'smd_text', label: t('variant.smd_code') },
    { key: 'epreis', label: t('variant.unit_price'), type: 'number' },
    { key: 'mengebestellen', label: t('variant.order_qty'), type: 'number' },
    { key: 'status', label: t('common.status'), type: 'select', options: statusOpts, numeric: true, required: true },
    { key: 'handbuch', label: t('common.datasheet'), type: 'file', wide: true },
    { key: 'info', label: t('common.info'), wide: true },
    ...(varId ? [] : [
      { key: 'menge', label: t('storage.quantity'), type: 'number' },
      { key: 'kiste_id', label: t('storage.box'), type: 'select', options: opts(lookups.boxes), numeric: true },
      { key: 'menge_min', label: t('storage.minimum'), type: 'number' },
    ]),
  ]);
  const supplierFields = $derived([
    { key: 'adr_id', label: t('supplier.supplier'), type: 'select', options: suppliers, numeric: true, required: true, always: true, add: () => createAddress({ lieferant: 1 }), addLabel: t('addresses.new') },
    { key: 'bauteilvariante_id', label: t('variant.name'), type: 'select', options: variantOpts, numeric: true },
    { key: 'bestellnr', label: t('supplier.order_no'), wide: true },
    { key: 'epreism', label: t('supplier.price_per_qty'), type: 'number' },
    { key: 'mengeep', label: t('supplier.qty_per_price'), type: 'number' },
    { key: 'epreis', label: t('supplier.price'), type: 'number' },
    { key: 'epmenge', label: t('supplier.from_qty'), type: 'number' },
    { key: 'vpemenge', label: t('supplier.pack'), type: 'number' },
    { key: 'divmenge', label: t('supplier.lot'), type: 'number' },
    { key: 'rabatt', label: t('supplier.discount'), type: 'number' },
    { key: 'bemerkung', label: t('supplier.note_url'), type: 'textarea', hint: t('supplier.note_url_hint') },
  ]);
  const placeFields = $derived([
    { key: 'variante_id', label: t('variant.name'), type: 'select', options: variantOpts, numeric: true, required: true },
    { key: 'kiste_id', label: t('storage.box'), type: 'select', options: opts(lookups.boxes), numeric: true, required: true },
    { key: 'lagernr', label: t('storage.compartment') },
    { key: 'bezeichnung', label: t('storage.content_label'), hint: t('storage.content_label_hint') },
    { key: 'mengemin', label: t('storage.minimum'), type: 'number' },
  ]);
  const bwareOpts = Array.from({ length: 7 }, (_, i) => ({ value: i, label: codeText('bware', i) }));
  const entryFields = $derived([
    { key: 'kiste_id', label: t('storage.box'), type: 'select', options: opts(lookups.boxes), numeric: true },
    { key: 'lagernr', label: t('storage.compartment') },
    { key: 'bezeichnung', label: t('storage.content_label'), hint: t('storage.content_label_hint'), wide: true },
    { key: 'lagerposx', label: t('storage.pos_x'), type: 'int' },
    { key: 'lagerposy', label: t('storage.pos_y'), type: 'int' },
    { key: 'lagerposz', label: t('storage.pos_z'), type: 'int' },
    { key: 'mengeres', label: t('storage.reserved'), type: 'number' },
    { key: 'mengev', label: t('storage.qty_v'), type: 'number' },
    { key: 'mengemin', label: t('storage.minimum'), type: 'number' },
    // ElagER's own field (not in EleLa's table): booking in fills the place up to it
    { key: 'hoechstmenge', label: t('storage.max'), type: 'number', hint: t('storage.max_hint') },
    { key: 'status', label: t('common.status'), type: 'int', hint: t('storage.status_hint') },
    { key: 'einzel', label: t('storage.single'), type: 'checkbox' },
    { key: 'reserviertd', label: t('storage.reserved_date'), type: 'date' },
    { key: 'haltbar', label: t('storage.best_before'), type: 'date' },
    { key: 'bware', label: t('storage.bware'), type: 'select', options: bwareOpts, numeric: true },
    { key: 'gewicht', label: t('storage.weight'), type: 'number' },
    { key: 'barcode', label: t('variant.barcode') },
    { key: 'info', label: t('common.info'), wide: true },
    { key: 'bemerkung', label: t('common.note'), type: 'textarea' },
  ]);

  async function deletePart() {
    if (!(await askDelete(d.bauteil.bezeichnung))) return;
    try { await api.del(`/parts/${id}`); toast(t('common.deleted')); discard(); onchange?.(); if (onclose) onclose(); else go('parts'); } catch (e) { fail(e); }
  }

  function newVariant() { varId = null; varError = null; varValues = { status: 0, smd: 0 }; varOpen = true; }
  // the dialog shows the row's unsaved inline edits and saves them with its own changes
  function editVariant(v) { varId = v.id; varError = null; varValues = { ...v, ...varEdits.rowChanges(v.id) }; varOpen = true; }
  async function saveVariant(v) {
    varError = null;
    // a new variant needs something that tells it apart: name, package, manufacturer,
    // article numbers or barcode (else it saves as an empty row)
    const filled = (x) => x !== null && x !== undefined && String(x).trim() !== '';
    if (!varId && !['bezeichnung', 'gehause_id', 'adr_id', 'artikelnr', 'artikelnr2', 'barcode'].some((k) => filled(v[k]))) {
      varError = t('variant.empty');
      throw new Error(varError);
    }
    try {
      if (varId) {
        const body = { ...varEdits.rowChanges(varId), ...v };
        if (Object.keys(body).length) await api.put(`/variants/${varId}`, body);
        varEdits.reset(varId);
      } else await api.post('/variants', { ...v, bauteil_id: id });
      toast(t('common.saved')); refresh();
    } catch (e) { fail(e); throw e; }
  }
  async function deleteVariant(v) {
    if (!(await askDelete(v.bezeichnung || `#${v.id}`))) return;
    try { await api.del(`/variants/${v.id}`); toast(t('common.deleted')); refresh(); } catch (e) { fail(e); }
  }
  // Kanban card of a variant: part, variant, supplier, places, notes and its code
  let kanbanOpen = $state(false);
  let kanbanFor = $state(null);
  let kanbanDefaults = $state({});
  function kanbanCard(v) {
    const join = (...xs) => xs.map((x) => String(x ?? '').trim()).filter(Boolean).join(' · ');
    const offers = d.lieferanten.filter((s) => s.bauteilvariante_id === v.id || s.bauteilvariante_id == null);
    const offer = offers.find((s) => s.bauteilvariante_id === v.id) ?? offers[0];
    // compartment first: a long box name is cut at the end, not the compartment
    const places = d.lager.filter((e) => e.bauteilvariante_id === v.id).map((e) => [e.lagernr ? `${t('storage.compartment')} ${e.lagernr}` : '', e.kiste ?? t('storage.without_box')].filter(Boolean).join(' · '));
    kanbanDefaults = {
      title: d.bauteil.bezeichnung ?? '',
      code: `EL-V${v.id}`,
      // most important first: a small card shows what fits from the top
      rows: [
        // the variant (colour, value, package) tells cards of one part apart
        [t('kanban.variant'), join(v.bezeichnung, v.gehause && v.gehause !== v.bezeichnung ? v.gehause : ''), t('kanban.variant_short')],
        [t('kanban.place'), places.join(', '), t('kanban.place_short')],
        [t('kanban.supplier'), offer ? join(offer.lieferant, offer.bestellnr, offer.vpemenge > 1 ? `${t('supplier.pack')} ${qty(offer.vpemenge)}` : '') : '', t('kanban.supplier_short')],
        [t('kanban.maker'), join(v.hersteller, v.artikelnr), t('kanban.maker_short')],
        [t('kanban.minimum'), v.menge_min > 0 ? qty(v.menge_min) : '', t('kanban.minimum_short')],
        [t('kanban.reorder'), v.mengebestellen > 0 ? qty(v.mengebestellen) : '', t('kanban.reorder_short')],
      ],
      note: [d.bauteil.beschreibung, v.bemerkung].map((x) => String(x ?? '').trim()).filter(Boolean).join('\n'),
    };
    kanbanFor = v.id;
    kanbanOpen = true;
  }
  async function orderVariant(v) {
    try { await api.post('/orders', { variante_id: v.id }); toast(t('variant.ordered')); refresh(); } catch (e) { fail(e); }
  }

  function newSupplier() { supId = null; supValues = { bauteilvariante_id: d.varianten[0]?.id ?? null, vpemenge: 1, epmenge: 1, mengeep: 1 }; supOpen = true; }
  function editSupplier(s) { supId = s.id; supValues = { ...s, ...supEdits.rowChanges(s.id) }; supOpen = true; }
  async function saveSupplier(v) {
    try {
      if (supId) {
        const body = { ...supEdits.rowChanges(supId), ...v };
        if (Object.keys(body).length) await api.put(`/suppliers/${supId}`, body);
        supEdits.reset(supId);
      }
      else await api.post('/suppliers', { ...v, bauteil_id: id });
      toast(t('common.saved')); refresh();
    } catch (e) { fail(e); throw e; }
  }
  // DigiKey, Mouser: search and take an offer over; refresh the part's offers of a shop
  let dkOpen = $state(false);
  let dkShop = $state('digikey');
  let dkBusy = $state(false);
  $effect(() => { loadShops(); });
  const hasShopOffer = (shop) => !!d?.lieferanten?.some((s) => isShopSupplier(shop, s.lieferant) && s.bestellnr);
  function openShop(shop) { dkShop = shop; dkOpen = true; }
  async function refreshShop(shop) {
    if (dkBusy) return;
    dkBusy = true;
    try {
      const r = await api.post(`/shops/${encodeURIComponent(shop)}/refresh`, { part_id: id });
      toast(t('shops.refreshed', { checked: r.checked, updated: r.updated, failed: r.failed.length }));
      if (r.failed.length) fail(new Error(r.failed.map((f) => `${f.order_no}: ${f.error}`).join('\n')));
      refresh();
    } catch (e) { fail(e); }
    dkBusy = false;
  }
  async function deleteSupplier(s) {
    if (!(await askDelete(`${s.lieferant ?? ''} ${s.bestellnr ?? ''}`.trim()))) return;
    try { await api.del(`/suppliers/${s.id}`); toast(t('common.deleted')); refresh(); } catch (e) { fail(e); }
  }

  // move a variant / merge this part into another
  let moveOpen = $state(false);
  let moveSource = $state(null);
  function moveVariant(v) { moveSource = { kind: 'variant', id: v.id, label: vlabel(v), partId: id }; moveOpen = true; }
  function mergePart() { moveSource = { kind: 'part', id, label: d.bauteil.bezeichnung, partId: id }; moveOpen = true; }
  function moved(to) {
    onchange?.();
    // after merging, this part is empty: show the one that holds everything now
    // (in the popup over another page: show it there, keeping that page)
    if (moveSource?.kind !== 'part') refresh();
    else if (partPopup.id === id) partPopup.id = to;
    else go('parts', to);
  }

  // only an empty place can be removed (as in the storage view); the button stays in place
  const removable = (e) => Math.abs(e.menge ?? 0) < 1e-9 && Math.abs(e.mengeres ?? 0) < 1e-9;
  async function deleteEntry(e) {
    if (!removable(e)) return;
    const name = [e.kiste ?? t('storage.without_box'), e.lagernr ? `${t('storage.compartment')} ${e.lagernr}` : '', e.variante ?? ''].filter(Boolean).join(' · ');
    if (!(await ask({ title: t('storage.remove_place_title'), text: t('storage.remove_place_q', { name }), ok: t('storage.remove_place'), danger: true }))) return;
    try { const r = await api.del(`/stock/${e.id}`); toast(r?.warnung ? `${t('common.deleted')} – ${r.warnung}` : t('common.deleted')); refresh(); } catch (err) { fail(err); }
  }

  function newPlace() { placeError = null; placeValues = { variante_id: d.varianten.length === 1 ? d.varianten[0].id : null }; placeOpen = true; }
  async function savePlace(v) {
    placeError = null;
    try { await api.post('/stock/entries', v); toast(t('common.saved')); refresh(); } catch (e) { placeError = e.message; throw e; }
  }
  function editEntry(e) { entryId = e.id; entryValues = { ...e }; entryOpen = true; }
  async function saveEntry(v) { try { await api.put(`/stock/${entryId}`, v); toast(t('common.saved')); refresh(); } catch (e) { fail(e); throw e; } }

  // Stock count of a variant: its one place directly; with several the storage
  // tab, where each place has its own count; with none it is booked in first
  function countVariant(v) {
    const places = d.lager.filter((e) => e.bauteilvariante_id === v.id);
    if (places.length === 1) stock('count', places[0]);
    else if (places.length > 1) { tab = 'storage'; toast(t('variant.count_pick')); }
    else stock('in', null, v);
  }
  // refill of a home place from its reserve place
  let refillOpen = $state(false);
  let refillId = $state(null);
  function refill(rid) { refillId = rid; refillOpen = true; }
  function stock(mode, entry = null, variant = null) {
    stockMode = mode; stockEntry = entry; stockVariant = variant; stockOpen = true;
  }

  // per-variant datasheet counts come only with the datasheet table (ElagER extension)
  const sheetCounts = $derived(!!d?.varianten?.some((v) => v.datenblaetter != null));
  const tabs = ['variants', 'storage', 'suppliers', 'movements', 'usage', 'photos', 'datasheets', 'history'];
  const count = (k) => ({ datasheets: d?.datenblaetter?.length, variants: d?.varianten.length, storage: d?.lager.length, suppliers: d?.lieferanten.length, movements: d?.bewegungen.length, usage: (d?.projekte.length ?? 0) + (d?.bestellungen.length ?? 0), photos: d?.fotos.length })[k];
  const statusClass = (s) => (s === 0 || s === 1 ? 'ok' : s >= 6 ? 'bad' : s === 2 || s === 3 || s === 4 ? 'warn' : '');
</script>

{#if d}
  <article class="part">
    <header class="head">
      <Photo id={[d.bauteil.foto_id, ...d.fotos.map((f) => f.id)]} size={88} preview={380} alt={d.bauteil.bezeichnung} />
      <form id={`${uid}-form`} class="grow edit" onsubmit={savePart}>
        <select class="typ" bind:value={form.tree_typ_id} aria-label={t('parts.type')} title={d.typ_pfad}>
          {#each lookups.types as o}<option value={o.value}>{o.label}</option>{/each}
        </select>
        <input class="name" type="text" bind:value={form.bezeichnung} required spellcheck="false" aria-label={t('common.name')} placeholder={t('common.name')} onkeydown={enterSaves} />
        <input class="info" type="text" bind:value={form.info} aria-label={t('common.info')} placeholder={t('common.info')} />
        <textarea class="desc" rows="1" bind:this={descEl} bind:value={form.beschreibung} aria-label={t('common.description')} placeholder={t('common.description')}></textarea>
        <div class="row ds">
          {#if sheets.length}
            <span class="sheets small">
              <span class="muted">{t('common.datasheet')}:</span>
              {#each sheets.slice(0, SHEETS_SHOWN) as r (r.id)}
                {@const href = datasheetHref(r)}
                {#if href}<a {href} target="_blank" rel="noopener noreferrer" title={sheetTitle(r)}>{sheetName(r)}</a>
                {:else}<span title={sheetTitle(r)}>{sheetName(r)}</span>{/if}
                {#if r.art !== 'datei'}<span class="muted">({t('datasheets.link')})</span>{/if}
              {/each}
              {#if sheets.length > SHEETS_SHOWN}
                <button type="button" class="btn small quiet" onclick={() => { tab = 'datasheets'; sheetsFor = null; }} title={t('part.sheets_all')}>+{sheets.length - SHEETS_SHOWN}</button>
              {/if}
            </span>
          {:else}
            <div class="grow"><PathField mode="file" bind:value={form.handbuch} placeholder="" label={t('common.datasheet')} buttonClass="btn small quiet" toServer={localPath} fromServer={storedPath} /></div>
          {/if}
          {#if !app.info?.readonly}
            <label class="btn small upload" class:busy={uploading} title={t('part.sheet_upload_hint')}>
              <span aria-live="polite">{uploading ? t('upload.busy') : t('upload.button')}</span>
              <input type="file" accept={UPLOAD_ACCEPT} disabled={uploading} onchange={uploadDatasheet} />
            </label>
          {/if}
          {#if !sheets.length}<DocLink href={d.bauteil.handbuch} />{/if}
        </div>
        {#if sheets.length}
          <!-- EleLa's single "Handbuch" path stays editable next to the datasheet table -->
          <div class="row ds">
            <div class="grow"><PathField mode="file" bind:value={form.handbuch} placeholder={t('part.handbuch_legacy')} label={t('part.handbuch_legacy')} buttonClass="btn small quiet" toServer={localPath} fromServer={storedPath} /></div>
            <DocLink href={d.bauteil.handbuch} label={t('part.handbuch_legacy')} />
          </div>
        {/if}
      </form>
      <div class="total">
        <span class="muted small">{t('part.total')}</span>
        <strong>{qty(d.menge_gesamt)}</strong>
      </div>
    </header>
    {#if d.fotos.length > 1}
      <div class="gallery">
        {#each d.fotos as f (f.id)}<Photo id={f.id} size={52} preview={340} alt={f.bezeichnung || d.bauteil.bezeichnung} caption={f.bezeichnung || ''} />{/each}
      </div>
    {/if}
    <div class="row actions">
      <button class="btn primary" onclick={() => stock('in')} disabled={!d.varianten.length}>{t('storage.book_in')}</button>
      {#if dirty}
        <button class="btn primary" type="submit" form={`${uid}-form`} disabled={saving || !form.bezeichnung}>{t('common.save')}</button>
        <button class="btn" type="button" onclick={discard}>{t('common.discard')}</button>
      {/if}
      <StaleHint {stale} onreload={load} />
      <span class="grow"></span>
      <button class="btn quiet" onclick={mergePart} disabled={!d.varianten.length} title={t('move.title_part')}>{t('move.action_part')}</button>
      <button class="btn quiet danger" onclick={deletePart}>{t('common.delete')}</button>
    </div>

    <div class="tabs" role="tablist">
      {#each tabs as k}
        <button role="tab" aria-selected={tab === k} class:on={tab === k} onclick={() => { tab = k; sheetsFor = null; }}>
          {t(`part.tab.${k}`)}{#if count(k)}<span class="n">{count(k)}</span>{/if}
        </button>
      {/each}
    </div>

    <div class="tab">
      {#if tab === 'variants'}
        {#if d.varianten.length}
          <table class="data">
            <thead><tr><th>{t('variant.name')}</th><th>{t('variant.manufacturer')}</th><th>{t('common.status')}</th><th class="num">{t('variant.stock')}</th><th class="num">{t('variant.available')}</th>{#if sheetCounts}<th class="num">{t('part.tab.datasheets')}</th>{/if}<th></th></tr></thead>
            <tbody>
              {#each d.varianten as v (v.id)}
                {@const vf = varEdits.form[v.id]}
                <tr>
                  <td><div class="withpic">
                    <Photo id={[v.foto_id, v.gehause_foto_id]} alt={v.bezeichnung || v.gehause} />
                    {#if vf}
                    <div class="rowedit">
                      <div class="row vname">
                        <input id={`${uid}-v${v.id}-name`} class="ie strong" type="text" form={`${uid}-form`} bind:value={vf.bezeichnung} aria-label={`${t('variant.name')} – ${vlabel(v)}`} placeholder={t('variant.name')} />
                        <select id={`${uid}-v${v.id}-pkg`} class="ie pkg" form={`${uid}-form`} bind:value={vf.gehause_id} aria-label={`${t('variant.package')} – ${vlabel(v)}`} title={t('variant.package')}>
                          <option value={null}>{t('variant.package')}: —</option>
                          {#if vf.gehause_id != null && !packageOpts.some((o) => o.value === vf.gehause_id)}<option value={vf.gehause_id}>{v.gehause ?? `#${vf.gehause_id}`}</option>{/if}
                          {#each packageOpts as o}<option value={o.value}>{o.label}</option>{/each}
                        </select>
                        <span title={t('variant.package_photo_hint')}><Photo id={packagePhoto(vf.gehause_id)} size={24} alt={packageOpts.find((o) => o.value === vf.gehause_id)?.label ?? ''} /></span>
                      </div>
                      <input id={`${uid}-v${v.id}-info`} class="ie small muted" type="text" form={`${uid}-form`} bind:value={vf.info} aria-label={`${t('common.info')} – ${vlabel(v)}`} placeholder={t('common.info')} />
                      <input id={`${uid}-v${v.id}-art`} class="ie mono muted" type="text" form={`${uid}-form`} bind:value={vf.artikelnr} aria-label={`${t('variant.article_no')} – ${vlabel(v)}`} placeholder={t('variant.article_no')} />
                      <input id={`${uid}-v${v.id}-note`} class="ie small muted" type="text" form={`${uid}-form`} bind:value={vf.bemerkung} aria-label={`${t('common.note')} – ${vlabel(v)}`} placeholder={t('common.note')} />
                    </div>
                    {/if}
                  </div></td>
                  <td>{#if vf}<select id={`${uid}-v${v.id}-maker`} class="ie" form={`${uid}-form`} bind:value={vf.adr_id} aria-label={`${t('variant.manufacturer')} – ${vlabel(v)}`}>
                    <option value={null}>—</option>
                    {#if vf.adr_id != null && !manufacturers.some((o) => o.value === vf.adr_id)}<option value={vf.adr_id}>{v.hersteller ?? `#${vf.adr_id}`}</option>{/if}
                    {#each manufacturers as o}<option value={o.value}>{o.label}</option>{/each}
                  </select>{/if}</td>
                  <td>{#if vf}<select id={`${uid}-v${v.id}-status`} class="chip statussel {statusClass(vf.status)}" form={`${uid}-form`} bind:value={vf.status} aria-label={`${t('common.status')} – ${vlabel(v)}`}>
                    {#if !statusOpts.some((o) => o.value === vf.status)}<option value={vf.status}>{vf.status ?? '—'}</option>{/if}
                    {#each statusOpts as o}<option value={o.value}>{o.label}</option>{/each}
                  </select>{/if}</td>
                  <td class="num mono">{qty(v.menge)}{#if v.menge_min > 0}<div class="muted small">min {qty(v.menge_min)}</div>{/if}</td>
                  <td class="num mono">{qty(v.menge_verfuegbar)}<ReservedNote r={v} /></td>
                  {#if sheetCounts}<td class="num">{#if v.datenblaetter != null}<button type="button" class="btn small quiet mono sheetn" class:none={!v.datenblaetter} onclick={() => showSheets(v)} title={t('variant.sheets_hint', { own: v.datenblaetter_eigen ?? 0, part: v.datenblaetter_bauteil ?? 0 })} aria-label={`${t('part.tab.datasheets')}: ${v.datenblaetter} – ${vlabel(v)}`}>{v.datenblaetter}</button>{/if}</td>{/if}
                  <td class="num rowbtns">
                    <button class="btn small quiet" onclick={() => stock('in', null, v)}>{t('storage.book_in')}</button>
                    <button class="btn small quiet" onclick={() => countVariant(v)} title={t('variant.count_hint')}>{t('storage.count')}</button>
                    <button class="btn small quiet" onclick={() => orderVariant(v)}>{t('variant.order')}</button>
                    <button class="btn small quiet" onclick={() => kanbanCard(v)}>{t('kanban.print')}</button>
                    <button class="btn small quiet" aria-expanded={!!cadOpen[v.id]} onclick={() => (cadOpen[v.id] = !cadOpen[v.id])}>{cadOpen[v.id] ? '▾' : '▸'} {t('cad.toggle')}</button>
                    <button class="btn small quiet" onclick={() => editVariant(v)}>{t('common.edit')}</button>
                    <button class="btn small quiet" onclick={() => moveVariant(v)} title={t('move.title_variant')}>{t('move.action_variant')}</button>
                    <button class="btn small quiet danger" onclick={() => deleteVariant(v)} aria-label={t('common.delete')}>✕</button>
                  </td>
                </tr>
                {#if cadOpen[v.id]}
                  <tr class="cadrow"><td colspan={sheetCounts ? 7 : 6}><CadVariant {cad} variantId={v.id} onsaved={() => { load(); onchange?.(); return loadCad(); }} /></td></tr>
                {/if}
              {/each}
            </tbody>
          </table>
        {:else}
          <p class="empty">{t('part.no_variants')}</p>
        {/if}
        <div><button class="btn" onclick={newVariant}>{t('part.new_variant')}</button></div>

      {:else if tab === 'photos'}
        <div class="photostab">
          <PhotoManager kind="part" {id} label={t('photos.part')} onchange={refresh} />
          {#each d.varianten as v (v.id)}
            <PhotoManager kind="variant" id={v.id} label={t('photos.variant', { name: vlabel(v) })} onchange={refresh} />
          {/each}
        </div>

      {:else if tab === 'datasheets'}
        <Datasheets partId={id} rows={d.datenblaetter ?? []} variants={d.varianten} {vlabel} onchange={refresh} bind:variantFilter={sheetsFor} />

      {:else if tab === 'storage'}
        {#if d.lager.length}
          <table class="data">
            <thead><tr><th>{t('storage.box')}</th><th>{t('storage.compartment')}</th><th>{t('variant.name')}</th><th class="num">{t('storage.quantity')}</th><th class="num">{t('storage.minimum')}</th><th></th></tr></thead>
            <tbody>
              {#each d.lager as e (e.id)}
                <tr class:low={e.mengemin > 0 && e.mengemin >= (e.menge ?? 0)}>
                  <td>{#if e.kiste_id}<a href={`#/storage/${e.kiste_id}`}>{e.kiste}</a>{:else}<span class="muted">{t('storage.without_box')}</span>{/if}
                    {#if e.lagerort}<div class="muted small">{e.lagerort}</div>{/if}</td>
                  <td class="mono">{e.lagernr ?? ''}</td>
                  <td><div class="withpic"><Photo id={[e.variante_foto_id, e.gehause_foto_id]} alt={e.variante || e.gehause} /><span>{e.variante ?? ''} <span class="muted">{e.gehause ?? ''}</span></span></div></td>
                  <td class="num mono big">{qty(e.menge)}<ReserveNote {e} onrefill={refill} /></td>
                  <td class="num mono">{e.mengemin ? qty(e.mengemin) : ''}</td>
                  <td class="num rowbtns">
                    <button class="btn small" onclick={() => stock('in', e)} title={t('storage.book_in')}>+</button>
                    <button class="btn small" onclick={() => stock('out', e)} title={t('storage.book_out')}>−</button>
                    <button class="btn small quiet" onclick={() => stock('count', e)}>{t('storage.count')}</button>
                    <button class="btn small quiet" onclick={() => stock('move', e)}>{t('storage.transfer')}</button>
                    <button class="btn small quiet" onclick={() => editEntry(e)} aria-label={t('storage.entry_settings')}>⋯</button>
                    <button class="btn small quiet danger" onclick={() => deleteEntry(e)} aria-disabled={!removable(e)} class:blocked={!removable(e)} title={removable(e) ? t('storage.remove_place_hint') : t('storage.remove_place_blocked')}>{t('storage.remove_place')}</button>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        {:else}
          <p class="empty">{t('part.no_storage')}</p>
        {/if}
        {#if d.varianten.length}<div><button class="btn" onclick={newPlace}>{t('storage.new_place')}</button></div>{/if}

      {:else if tab === 'suppliers'}
        {#if d.lieferanten.length}
          <table class="data">
            <thead><tr><th>{t('supplier.supplier')}</th><th>{t('supplier.order_no')}</th><th>{t('variant.name')}</th><th class="num">{t('supplier.price')}</th><th class="num">{t('supplier.pack')}</th><th class="num">{t('supplier.from_qty')}</th><th></th></tr></thead>
            <tbody>
              {#each d.lieferanten as s (s.id)}
                {@const sf = supEdits.form[s.id]}
                <tr>
                  <td><strong>{s.lieferant ?? '—'}</strong></td>
                  <td>
                    {#if sf}<span class="row bnr">
                      <input id={`${uid}-s${s.id}-nr`} class="ie mono" type="text" form={`${uid}-form`} bind:value={sf.bestellnr} aria-label={`${t('supplier.order_no')} – ${s.lieferant ?? '#' + s.id}`} placeholder={t('supplier.order_no')} />
                      {#if (productUrl(s) || shopUrl(s.lieferant_internet, s.bestellnr)) && s.bestellnr}<a href={productUrl(s) ?? shopUrl(s.lieferant_internet, s.bestellnr)} target="_blank" rel="noopener noreferrer" title={t('supplier.open_shop')} aria-label={t('supplier.open_shop')}>↗</a>{/if}
                    </span>{/if}
                    {#if noteText(s)}<div class="muted small note">{noteText(s)}</div>{/if}
                  </td>
                  <td class="muted">{s.variante || variantName(s.bauteilvariante_id)}</td>
                  <td class="num mono">{#if sf}<input id={`${uid}-s${s.id}-price`} class="ie num mono cellnum" type="number" step="any" min={supEdits.isChanged(s.id, 'epreis') ? 0 : null} form={`${uid}-form`} bind:value={sf.epreis} aria-label={`${t('supplier.price')} – ${s.lieferant ?? '#' + s.id}`} title={money(s.epreis)} />{/if}</td>
                  <td class="num mono">{#if sf}<input id={`${uid}-s${s.id}-pack`} class="ie num mono cellnum" type="number" step="any" min={supEdits.isChanged(s.id, 'vpemenge') ? 0 : null} form={`${uid}-form`} bind:value={sf.vpemenge} aria-label={`${t('supplier.pack')} – ${s.lieferant ?? '#' + s.id}`} />{/if}</td>
                  <td class="num mono">{qty(s.epmenge)}</td>
                  <td class="num rowbtns">
                    <button class="btn small quiet" onclick={() => editSupplier(s)}>{t('common.edit')}</button>
                    <button class="btn small quiet danger" onclick={() => deleteSupplier(s)} aria-label={t('common.delete')}>✕</button>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        {:else}
          <p class="empty">{t('part.no_suppliers')}</p>
        {/if}
        <div class="row">
          <button class="btn" onclick={newSupplier}>{t('supplier.new')}</button>
          {#if !loggedIn() || can('bestellungen')}
            {#each readyShops() as s (s.id)}
              <button class="btn" onclick={() => openShop(s.id)} disabled={!d.varianten.length} title={d.varianten.length ? t('shops.limit_hint', { shop: s.name }) : t('shops.need_variant')}>{t('shops.search_at', { shop: s.name })}</button>
              {#if hasShopOffer(s.id)}<button class="btn" onclick={() => refreshShop(s.id)} disabled={dkBusy} title={t('shops.limit_hint', { shop: s.name })}>{t('shops.refresh_part', { shop: s.name })}</button>{/if}
            {/each}
          {/if}
        </div>

      {:else if tab === 'movements'}
        {#if d.bewegungen.length}
          <table class="data">
            <thead><tr><th>{t('common.date')}</th><th>{t('variant.name')}</th><th>{t('storage.box')}</th><th class="num">{t('movement.delta')}</th><th class="num">{t('movement.after')}</th><th>{t('movement.user')}</th><th>{t('movement.reason')}</th></tr></thead>
            <tbody>
              {#each d.bewegungen as m (m.id)}
                <tr>
                  <td class="muted">{dateTime(m.datum)}</td>
                  <td>{m.variante ?? ''}</td>
                  <td>{m.kiste ?? ''}</td>
                  <td class="num mono" class:pos={m.pmmenge > 0} class:neg={m.pmmenge < 0}>{m.pmmenge > 0 ? '+' : ''}{qty(m.pmmenge)}</td>
                  <td class="num mono">{qty(m.menge)}</td>
                  <td>{m.username ?? ''}</td>
                  <td class="muted">{m.grund ?? ''}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        {:else}
          <p class="empty">{t('part.no_movements')}</p>
        {/if}

      {:else if tab === 'usage'}
        {#if d.projekte.length}
          <table class="data">
            <thead><tr><th>{t('projects.title')}</th><th class="num">{t('projects.positions')}</th><th class="num">{t('common.quantity')}</th></tr></thead>
            <tbody>
              {#each d.projekte as p (p.id)}
                <tr class="click" onclick={() => go('projects', p.id)}><td><strong>{p.bezeichnung}</strong></td><td class="num">{p.positionen}</td><td class="num mono">{qty(p.menge)}</td></tr>
              {/each}
            </tbody>
          </table>
        {:else}
          <p class="empty">{t('part.no_usage')}</p>
        {/if}
        {#if d.bestellungen.length}
          <h3>{t('part.open_orders')}</h3>
          <table class="data">
            <thead><tr><th>{t('orders.item')}</th><th>{t('orders.supplier')}</th><th class="num">{t('orders.packs')}</th><th>{t('common.status')}</th></tr></thead>
            <tbody>
              {#each d.bestellungen as o (o.id)}
                <tr class="click" onclick={() => go('orders')}><td>{o.bezeichnung ?? ''}</td><td>{o.lieferant ?? ''}</td><td class="num mono">{qty(o.menge)}</td><td><span class="chip">{codeText('bestell_status', o.status)}</span></td></tr>
              {/each}
            </tbody>
          </table>
        {/if}

      {:else if tab === 'history'}
        <AuditTable table="bauteil" rowId={id} />
      {/if}
    </div>
  </article>

  {#if kanbanFor}<LabelPrint bind:open={kanbanOpen} kind="kanban" owner={{ tabelle: 'bauteilvariante', id: kanbanFor }} defaults={kanbanDefaults} />{/if}
  <FormDialog bind:open={varOpen} title={varId ? t('common.edit') : t('part.new_variant')} fields={variantFields} values={varValues} onsave={saveVariant} error={varError} extra={varId && varOpen ? varPics : null} />
  {#snippet varPics()}<PhotoManager kind="variant" id={varId} label={t('photos.title')} onchange={refresh} />{/snippet}
  {#if dkOpen}<ShopOffer bind:open={dkOpen} shop={dkShop} part={d} onsaved={refresh} />{/if}
  <FormDialog bind:open={supOpen} title={supId ? t('common.edit') : t('supplier.new')} fields={supplierFields} values={supValues} onsave={saveSupplier} />
  <FormDialog bind:open={placeOpen} title={t('storage.new_place')} fields={placeFields} values={placeValues} onsave={savePlace} error={placeError} />
  <FormDialog bind:open={entryOpen} title={t('storage.entry_settings')} fields={entryFields} values={entryValues} onsave={saveEntry} />
  <StockDialog bind:open={stockOpen} mode={stockMode} entry={stockEntry} variant={stockVariant} variants={d.varianten} places={d.lager} boxes={lookups.boxes} ondone={refresh} />
  <PartMove bind:open={moveOpen} source={moveSource} onmoved={moved} />
  <ReserveRefill bind:open={refillOpen} id={refillId} ondone={refresh} />
{:else}
  <p class="empty">{t('common.loading')}</p>
{/if}

<style>
  .note { white-space: pre-line; max-width: 28rem; }
  .part { padding: var(--s5); display: grid; gap: var(--s4); align-content: start; }
  .head { display: flex; gap: var(--s4); align-items: flex-start; }
  .gallery { display: flex; gap: var(--s2); flex-wrap: wrap; }
  .withpic { display: flex; gap: var(--s2); align-items: flex-start; }
  .cadrow > td { background: var(--silk); border-top: 0; }
  .photostab { display: grid; gap: 10px; }
  .photo { width: 88px; height: 88px; object-fit: contain; background: #fff; border: 1px solid var(--line); border-radius: var(--r-s); }
  .edit { display: grid; gap: 4px; max-width: 80ch; }
  .edit input, .edit textarea, .edit select { border: 1px solid transparent; background: transparent; border-radius: var(--r-s); padding: 2px var(--s2); margin-left: calc(-1 * var(--s2)); font: inherit; color: inherit; }
  .edit input:hover, .edit textarea:hover, .edit select:hover { border-color: var(--line-2); background: var(--silk); }
  .edit input:focus, .edit textarea:focus, .edit select:focus { border-color: var(--copper); background: #fff; outline: none; }
  .edit .typ { justify-self: start; font-size: 0.86rem; color: var(--ink-3); }
  .edit .name { font-size: 1.6rem; font-weight: 700; }
  .edit .info { font-weight: 700; color: var(--ink-2); }
  .edit .desc { resize: none; field-sizing: content; min-height: calc(1lh + 6px); overflow: hidden; color: var(--ink); }
  .ds { gap: var(--s2); }
  .sheets { display: inline-flex; flex-wrap: wrap; align-items: center; gap: var(--s1) var(--s2); flex: 1; min-width: 0; }
  .sheets a { max-width: 32ch; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  /* blocked "Remove": looks disabled but keeps its tooltip (aria-disabled, the click is ignored) */
  .rowbtns .blocked { opacity: 0.5; cursor: not-allowed; }
  /* the datasheet path field (PathField) looks like the other header fields: no box until hover */
  .ds :global(input[type=text]) { border: 1px solid transparent; background: transparent; box-shadow: none; border-radius: var(--r-s); padding: 2px var(--s2); margin-left: calc(-1 * var(--s2)); font: inherit; color: inherit; height: auto; }
  .ds :global(input[type=text]:hover) { border-color: var(--line-2); background: var(--silk); }
  .ds :global(input[type=text]:focus) { border-color: var(--copper); background: #fff; outline: none; }
  .rowedit { display: grid; gap: 1px; min-width: 0; }
  .rowedit .vname { gap: var(--s2); flex-wrap: wrap; }
  .rowedit .strong { font-weight: 700; }
  .rowedit .muted { color: var(--ink-3); }
  .rowedit .small { font-size: 0.86rem; }
  .rowedit .pkg { color: var(--ink-2); font-size: 0.86rem; }
  .statussel { font: inherit; font-size: 0.86rem; cursor: pointer; }
  .statussel:hover { border-color: var(--line-2); }
  .statussel:focus { border-color: var(--copper); outline: none; }
  .bnr { gap: 4px; flex-wrap: nowrap; }
  .cellnum { width: 9ch; }
  .total { display: grid; justify-items: end; padding: var(--s2) var(--s4); border-left: 3px solid var(--copper); }
  .total strong { font-size: 2rem; line-height: 1; font-variant-numeric: tabular-nums; }
  .actions { flex-wrap: wrap; }
  .tabs { display: flex; flex-wrap: wrap; gap: 2px; border-bottom: 1px solid var(--line-2); }
  .tabs button { border: 0; background: none; padding: var(--s2) var(--s3); cursor: pointer; color: var(--ink-2); border-bottom: 3px solid transparent; margin-bottom: -1px; white-space: nowrap; }
  .tabs button.on { color: var(--ink); font-weight: 700; border-bottom-color: var(--copper); }
  .n { margin-left: 6px; font-size: 0.8rem; color: var(--ink-3); font-variant-numeric: tabular-nums; }
  .tab { display: grid; gap: var(--s3); }
  .sheetn { min-width: 2.2em; justify-content: center; }
  .sheetn.none { opacity: .55; }
  .rowbtns { white-space: nowrap; }
  .big { font-size: 1.05rem; font-weight: 700; }
  tr.low td { background: var(--amber-tint); }
  .pos { color: var(--green); }
  .neg { color: var(--red); }
  .upload input { position: absolute; width: 1px; height: 1px; opacity: 0; overflow: hidden; }
  .upload { position: relative; }
  .upload:focus-within { outline: 2px solid var(--focus, currentColor); outline-offset: 2px; }
  .upload.busy { opacity: .6; }
</style>
