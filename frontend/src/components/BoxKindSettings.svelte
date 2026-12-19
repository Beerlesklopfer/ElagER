<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // the button must name its own form, even with several instances on one page
  const uid = $props.id();
  const formId = `boxkind-form-${uid}`;
  // Box templates (table elager_kistenart, e.g. a WORKZONE case, an Allit
  // drawer cabinet): the whole compartment grid, the inner size of the lid and
  // where to get another one: one maker (address, type designation, product
  // page) and any number of supplier offers (elager_kistenart_angebot, edited
  // inline and stored with the template). A box given a template takes its
  // grid; its contents list is printed at the real size of the lid. Pictures
  // (EleLa's table foto, extension v13) once the template has been saved.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { askDelete } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { go } from '../lib/router.svelte.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { createAddress } from '../lib/addressDialog.svelte.js';
  import { parseLayout, layoutTexts, fitLayout } from '../lib/fachraster.js';
  import { boxFromTemplate } from '../lib/boxtemplate.svelte.js';
  import Modal from './Modal.svelte';
  import GridEditor from './GridEditor.svelte';
  import Photo from './Photo.svelte';
  import PhotoManager from './PhotoManager.svelte';

  let kinds = $state([]);
  let loaded = $state(false);
  let open = $state(false);
  let editId = $state(null);
  let v = $state({});
  let layout = $state(parseLayout(null));
  let error = $state(null);
  let busy = $state(false);
  // supplier offers in the dialog; stored on save (new ones without id)
  let offers = $state([]);
  let removed = [];
  let seq = 0;
  let offersBefore = new Map();

  // pictures need extension v13: without it the list has no foto_id
  let photosOk = $state(true);
  async function load() {
    try {
      kinds = await api.get('/boxes/kinds');
      if (kinds.length) photosOk = 'foto_id' in kinds[0];
    } catch (e) { fail(e); } finally { loaded = true; }
  }
  load();
  if (!lookups.addresses.length) loadLookups().catch(() => {});
  // maker and supplier are separate roles: each list only the addresses with
  // its flag (plus the one stored, should the flag be gone meanwhile)
  const suppliersFor = (id) => lookups.addresses.filter((a) => a.lieferant || a.id === id);
  const makers = $derived(lookups.addresses.filter((a) => a.hersteller || a.id === v.hersteller_id));

  const KEYS = ['bezeichnung', 'spalten', 'zeilen', 'deckel_breite', 'deckel_hoehe', 'hersteller_id', 'hersteller_url', 'produkttyp', 'info'];
  const OFFER_KEYS = ['lieferant_id', 'bestellnr', 'preis', 'vpe', 'url'];
  const offerData = (o) => Object.fromEntries(OFFER_KEYS.map((x) => [x, x === 'lieferant_id' || x === 'preis' || x === 'vpe' ? n(o[x]) : ((o[x] ?? '').toString().trim() || null)]));
  function setOffers(list) {
    offers = (list ?? []).map((o) => ({ ...Object.fromEntries(OFFER_KEYS.map((x) => [x, o[x] ?? null])), id: o.id, key: `o${o.id}`, lieferant_id: o.lieferant ? o.lieferant_id : null }));
    offersBefore = new Map(offers.map((o) => [o.id, JSON.stringify(offerData(o))]));
    removed = [];
  }
  function add() { editId = null; v = { spalten: 4, zeilen: 3 }; layout = parseLayout(null); setOffers([]); error = null; open = true; }
  function edit(k) {
    editId = k.id;
    v = Object.fromEntries(KEYS.map((x) => [x, k[x] ?? null]));
    // a maker address deleted meanwhile (EleLa has no foreign keys): shown as none
    if (!k.hersteller) v.hersteller_id = null;
    layout = parseLayout(k);
    setOffers(k.angebote);
    error = null; open = true;
  }
  function addOffer() { offers.push({ id: null, key: `n${++seq}`, lieferant_id: null, bestellnr: '', preis: null, vpe: null, url: '' }); }
  function removeOffer(i) {
    const [o] = offers.splice(i, 1);
    if (o?.id) removed.push(o.id);
  }
  async function newOfferSupplier(o) {
    const id = await createAddress({ lieferant: 1 });
    if (id !== null && id !== undefined) o.lieferant_id = id;
  }
  // stores the offers of template `kid`: removed, changed and new ones
  async function saveOffers(kid) {
    // each id leaves the list once deleted; already gone (404) counts as deleted
    while (removed.length) {
      try { await api.del(`/boxes/kinds/offers/${removed[0]}`); } catch (e) { if (e?.status !== 404) throw e; }
      removed.shift();
    }
    for (const o of offers) {
      const d = offerData(o);
      if (!o.id) {
        if (Object.values(d).every((x) => x === null)) continue;
        o.id = (await api.post(`/boxes/kinds/${kid}/offers`, d)).id;
      } else if (offersBefore.get(o.id) !== JSON.stringify(d)) {
        await api.put(`/boxes/kinds/offers/${o.id}`, d);
      }
      offersBefore.set(o.id, JSON.stringify(d));
    }
  }
  const n = (x) => (x === '' || x === undefined || x === null ? null : Number(x));
  const data0 = () => ({ cols: n(v.spalten), rows: n(v.zeilen) });
  const gridOk = ({ cols, rows }) => cols > 0 && rows > 0 && cols <= 100 && rows <= 100;
  async function save(e) {
    e?.preventDefault();
    busy = true;
    const data = {
      bezeichnung: (v.bezeichnung ?? '').trim(),
      spalten: n(v.spalten), zeilen: n(v.zeilen),
      deckel_breite: n(v.deckel_breite), deckel_hoehe: n(v.deckel_hoehe),
      hersteller_id: n(v.hersteller_id), hersteller_url: (v.hersteller_url ?? '').trim() || null, produkttyp: (v.produkttyp ?? '').trim() || null,
      info: v.info || null,
      // what the editor shows: cut to the grid, nothing without one
      ...layoutTexts(gridOk(data0()) ? fitLayout(layout, Number(v.spalten), Number(v.zeilen)) : parseLayout(null)),
    };
    // a new template stays open after its first save: pictures need its id
    const created = !editId;
    try {
      if (editId) await api.put(`/t/elager_kistenart/${editId}`, data);
      // a new template is kept as being edited: its offers need its id, and a
      // failing offer must not create the template a second time
      else editId = (await api.post('/t/elager_kistenart', data)).id;
      await saveOffers(editId);
      error = null;
      await load();
      const stay = created && photosOk;
      toast(t(stay ? 'boxkind.photos_now' : 'common.saved'));
      if (!stay) open = false;
    } catch (err) { error = err.message; } finally { busy = false; }
  }
  async function del() {
    if (!(await askDelete(v.bezeichnung))) return;
    try { await api.del(`/t/elager_kistenart/${editId}`); toast(t('common.deleted')); open = false; await load(); } catch (e) { error = e.message; }
  }
  async function newMaker() {
    const id = await createAddress({ hersteller: 1 });
    if (id !== null && id !== undefined) v.hersteller_id = id;
  }
  function newBox(k) { boxFromTemplate.id = k.id; go('storage'); }
  const num = (x) => (x == null || x === '' ? '' : String(x).replace('.', ','));
  const price = (x) => (x == null || x === '' ? '' : Number(x).toLocaleString(undefined, { style: 'currency', currency: 'EUR' }));
  const special = (k) => [k.gesperrt && t('grid.n_blocked'), k.verbunden && t('grid.n_joined'), k.geteilt && t('grid.n_split')].filter(Boolean).join(', ');
  const safeUrl = (u) => (/^https?:\/\//i.test(u ?? '') ? u : null);
</script>

<section class="panel">
  <header class="bar">
    <h2>{t('boxkind.title')}</h2>
    <button class="btn" onclick={add}>{t('boxkind.new')}</button>
  </header>
  <p class="muted small">{t('boxkind.intro')}</p>
  {#if kinds.length}
    <table class="data">
      <thead><tr><th class="pic"></th><th>{t('common.name')}</th><th>{t('boxkind.grid')}</th><th>{t('boxkind.lid')}</th><th>{t('boxkind.source')}</th><th>{t('boxkind.boxes')}</th><th></th></tr></thead>
      <tbody>
        {#each kinds as k (k.id)}
          <tr>
            <td class="pic">{#if k.foto_id}<Photo id={k.foto_id} size={40} preview={480} alt={k.bezeichnung} />{/if}</td>
            <td><button class="link" onclick={() => edit(k)}>{k.bezeichnung}</button>{#if k.info}<div class="small muted">{k.info}</div>{/if}</td>
            <td><span class="mono">{k.spalten && k.zeilen ? `${k.spalten} × ${k.zeilen}` : ''}</span>{#if special(k)}<div class="small muted">{special(k)}</div>{/if}</td>
            <td class="mono">{k.deckel_breite && k.deckel_hoehe ? `${num(k.deckel_breite)} × ${num(k.deckel_hoehe)} mm` : ''}</td>
            <td class="small">
              {[k.hersteller, k.produkttyp].filter(Boolean).join(' – ')}
              {#if safeUrl(k.hersteller_url)} <a href={safeUrl(k.hersteller_url)} target="_blank" rel="noopener noreferrer">{t('boxkind.product_page')}</a>{/if}
              {#each k.angebote ?? [] as o (o.id)}
                <div>{[o.lieferant, o.bestellnr, price(o.preis)].filter(Boolean).join(' – ')}{#if safeUrl(o.url)} <a href={safeUrl(o.url)} target="_blank" rel="noopener noreferrer">{t('boxkind.shop')}</a>{/if}</div>
              {/each}
            </td>
            <td>{k.kisten || ''}</td>
            <td><button class="btn small" onclick={() => newBox(k)}>{t('boxkind.new_box')}</button></td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else if loaded}
    <p class="muted">{t('boxkind.none')}</p>
  {/if}
</section>

<Modal bind:open title={editId ? t('boxkind.edit') : t('boxkind.new')} width={720} name="boxkind" fill>
  <form id={formId} class="form" onsubmit={save}>
    <label class="field wide">{t('common.name')}<input type="text" bind:value={v.bezeichnung} required maxlength="100" /></label>
    <fieldset class="wide">
      <legend>{t('boxkind.grid')}</legend>
      <div class="row">
        <label class="field">{t('storage.drawer_cols')}<input type="number" min="1" max="100" step="1" bind:value={v.spalten} /></label>
        <label class="field">{t('storage.drawer_rows')}<input type="number" min="1" max="100" step="1" bind:value={v.zeilen} /></label>
      </div>
      <GridEditor cols={Number(v.spalten)} rows={Number(v.zeilen)} bind:layout />
    </fieldset>
    <fieldset class="wide">
      <legend>{t('boxkind.lid')}</legend>
      <div class="row">
        <label class="field">{t('boxkind.lid_w')}<input type="number" step="any" min="0" bind:value={v.deckel_breite} /></label>
        <label class="field">{t('boxkind.lid_h')}<input type="number" step="any" min="0" bind:value={v.deckel_hoehe} /></label>
      </div>
      <small class="hint">{t('boxkind.lid_hint')}</small>
    </fieldset>
    <fieldset class="wide">
      <legend>{t('boxkind.source')}</legend>
      <div class="row">
        <label class="field">{t('boxkind.manufacturer')}
          <span class="pick">
            <select bind:value={v.hersteller_id}>
              <option value={null}>—</option>
              {#each makers as a (a.id)}<option value={a.id}>{a.bezeichnung}</option>{/each}
            </select>
            <button class="btn small" type="button" title={t('addresses.new')} aria-label={t('addresses.new')} onclick={newMaker}>+</button>
          </span>
        </label>
        <label class="field">{t('boxkind.product_type')}<input type="text" bind:value={v.produkttyp} maxlength="100" placeholder={t('boxkind.product_type_hint')} /></label>
        <label class="field">{t('boxkind.product_link')}
          <span class="pick">
            <input type="url" bind:value={v.hersteller_url} maxlength="500" placeholder="https://" />
            {#if safeUrl(v.hersteller_url)}<a class="btn small" href={safeUrl(v.hersteller_url)} target="_blank" rel="noopener noreferrer">{t('common.open')}</a>{:else}<button class="btn small" type="button" disabled>{t('common.open')}</button>{/if}
          </span>
        </label>
      </div>
      {#if offers.length}
        <table class="data offers">
          <thead><tr><th>{t('supplier.supplier')}</th><th>{t('supplier.order_no')}</th><th class="num">{t('supplier.price')}</th><th class="num">{t('supplier.pack')}</th><th>{t('boxkind.url')}</th><th></th></tr></thead>
          <tbody>
            {#each offers as o, i (o.key)}
              <tr>
                <td>
                  <span class="pick">
                    <select bind:value={o.lieferant_id} aria-label={t('supplier.supplier')}>
                      <option value={null}>—</option>
                      {#each suppliersFor(o.lieferant_id) as a (a.id)}<option value={a.id}>{a.bezeichnung}</option>{/each}
                    </select>
                    <button class="btn small" type="button" title={t('addresses.new')} aria-label={t('addresses.new')} onclick={() => newOfferSupplier(o)}>+</button>
                  </span>
                </td>
                <td><input type="text" class="mono" bind:value={o.bestellnr} maxlength="100" aria-label={t('supplier.order_no')} /></td>
                <td class="num"><input type="number" step="any" min="0" bind:value={o.preis} aria-label={t('supplier.price')} /></td>
                <td class="num"><input type="number" step="any" min="0" bind:value={o.vpe} aria-label={t('supplier.pack')} /></td>
                <td>
                  <span class="pick">
                    <input type="url" bind:value={o.url} maxlength="500" placeholder="https://" aria-label={t('boxkind.url')} />
                    {#if safeUrl(o.url)}<a class="btn small" href={safeUrl(o.url)} target="_blank" rel="noopener noreferrer">{t('common.open')}</a>{/if}
                  </span>
                </td>
                <td class="num rowbtns"><button class="btn small quiet danger" type="button" onclick={() => removeOffer(i)} aria-label={t('common.delete')} title={t('common.delete')}>✕</button></td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="muted small">{t('boxkind.no_offers')}</p>
      {/if}
      <div><button class="btn small" type="button" onclick={addOffer}>{t('boxkind.add_offer')}</button></div>
    </fieldset>
    <label class="field wide">{t('common.note')}<input type="text" bind:value={v.info} maxlength="255" /></label>
    <fieldset class="wide">
      <legend>{t('boxkind.photos')}</legend>
      {#if !photosOk}
        <p class="muted small">{t('boxkind.photos_need_v13')}</p>
      {:else if editId}
        <!-- stored right away, independent of Save: the list follows -->
        <PhotoManager kind="box_kind" id={editId} label={v.bezeichnung || t('photos.box_kind')} onchange={load} />
      {:else}
        <p class="muted small">{t('boxkind.photos_after_save')}</p>
      {/if}
    </fieldset>
  </form>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#snippet actions()}
    {#if editId}<button class="btn quiet danger" type="button" style="margin-right: auto" onclick={del}>{t('common.delete')}</button>{/if}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={formId} disabled={busy}>{t('common.save')}</button>
  {/snippet}
</Modal>

<style>
  .bar { display: flex; gap: var(--s2); align-items: center; margin-bottom: var(--s2); }
  .bar h2 { margin: 0 auto 0 0; }
  .link { border: 0; background: none; padding: 0; color: var(--copper-2); cursor: pointer; font: inherit; font-weight: 700; text-align: left; }
  .link:hover { text-decoration: underline; }
  .form { display: grid; gap: var(--s3); }
  fieldset { border: 1px solid var(--line); border-radius: var(--r-m); padding: var(--s2) var(--s3) var(--s3); display: grid; gap: var(--s2); margin: 0; min-width: 0; }
  legend { font-size: 0.86rem; font-weight: 700; color: var(--ink-2); padding: 0 4px; }
  .row { display: grid; grid-template-columns: repeat(auto-fit, minmax(150px, 1fr)); gap: var(--s2); }
  .pick { display: flex; gap: 4px; }
  .pick select, .pick input { flex: 1; min-width: 0; }
  .offers input { width: 100%; min-width: 0; box-sizing: border-box; }
  .offers td.num input { width: 6em; text-align: right; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .pic { width: 44px; padding-right: 0; }
</style>
