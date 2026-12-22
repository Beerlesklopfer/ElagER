<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { untrack } from 'svelte';
  import { askText } from '../lib/confirm.svelte.js';
  import { qty } from '../lib/format.js';
  import { route, go, replaceHash } from '../lib/router.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { liveReload } from '../lib/changes.js';
  import TypeTree from '../components/TypeTree.svelte';
  import Photo from '../components/Photo.svelte';
  import PartPopup from '../components/PartPopup.svelte';
  import FormDialog from '../components/FormDialog.svelte';
  import ShopSearch from '../components/ShopSearch.svelte';
  import { productKey } from '../lib/shops.js';
  import { loadShops, readyShops, shopName } from '../lib/shops.svelte.js';

  let tree = $state([]);
  let typ = $state(null);
  let q = $state('');
  let inStock = $state(false);
  let belowMin = $state(false);
  let page = $state({ total: 0, rows: [] });
  let newOpen = $state(false);
  /** name proposed for a new part (#/parts?new=<name>, e.g. from code reading) */
  let newName = $state('');
  let timer;
  // the new-part dialog: its start values and, with DigiKey or Mouser, the product taken over
  let newValues = $state({});
  let newInputs = $state.raw({});
  let dkOn = $state(false);
  /** the shop searched in the new-part dialog (digikey, mouser) */
  let dkShop = $state('');
  let dkProduct = $state(null);
  let dkOpts = $state({ create_variant: true, datasheet: true, photo: true, create_manufacturer: false });
  function openNew(name = '') {
    newValues = { tree_typ_id: typ, bezeichnung: name || undefined };
    newInputs = { ...newValues };
    dkOn = false;
    dkShop = '';
    dkProduct = null;
    newOpen = true;
  }
  $effect(() => { loadShops(); });
  // a shop's hit fills name and description (nothing is saved before "Speichern")
  function dkPick(p) {
    dkProduct = p;
    const desc = [p.description, p.detailed_description].filter(Boolean).filter((x, i, a) => a.indexOf(x) === i).join('\n');
    newValues = { ...newInputs, bezeichnung: p.mpn, beschreibung: desc || newInputs.beschreibung };
  }

  const selected = $derived(route.id ? Number(route.id) : null);

  // #/parts?typ=<id> (e.g. from the category page) preselects that category
  $effect(() => {
    if (route.query.typ && /^\d+$/.test(route.query.typ)) {
      typ = Number(route.query.typ);
      replaceHash('#/parts');
    }
    // #/parts?new=<name> opens "new part" with the name filled in (nothing is saved yet)
    if (route.query.new) {
      newName = String(route.query.new).slice(0, 200);
      untrack(() => openNew(newName));
      replaceHash('#/parts');
    }
  });

  // the part opens as a full-screen popup over the list; closing goes back to #/parts
  // (the leave guard of unsaved changes may keep it open)
  const closeRoutePart = () => go('parts');

  $effect(() => {
    loadLookups().then((tr) => (tree = tr)).catch(fail);
  });

  async function load() {
    try {
      page = await api.get(`/parts${qs({ typ, q, nur_bestand: inStock, unter_min: belowMin, limit: 500 })}`);
    } catch (e) { fail(e); }
  }
  $effect(() => {
    // re-run when filters change
    typ; inStock; belowMin;
    load();
  });
  function onQ() { clearTimeout(timer); timer = setTimeout(load, 200); }
  // live refresh: parts, variants or stock changed elsewhere (the list holds no input)
  $effect(() => liveReload(['part', 'variant', 'stock'], load));

  // "+" next to the type: new category below the type chosen on the left (top level without one)
  async function newType() {
    const parent = typ ? lookups.types.find((x) => x.value === typ)?.label : null;
    const name = await askText({ title: t('types.new'), label: parent ? t('types.new_below', { parent }) : t('types.new_top'), ok: t('types.create') });
    if (!name) return null;
    try {
      const r = await api.post('/t/tree_typ', { bezeichnung: name.trim(), id_id: typ ?? null });
      tree = await loadLookups();
      return r.id;
    } catch (e) { fail(e); return null; }
  }
  async function createPart(v) {
    let r;
    try {
      r = await api.post('/parts', v);
      toast(t('parts.created'));
    } catch (e) { fail(e); throw e; }
    // the part exists: what the shop brings is added, failures are only reported
    const o = dkProduct ? dkOpts : null;
    if (o && (o.create_variant || o.datasheet || o.photo)) {
      try {
        const shop = dkProduct.shop ?? dkShop;
        const a = await api.post(`/shops/${encodeURIComponent(shop)}/adopt`, { part_id: r.id, order_no: dkProduct.suggestion?.order_no ?? (shop === 'mouser' ? dkProduct.variations?.[0]?.order_no : null) ?? dkProduct.mpn, ...o });
        toast(t('shops.adopted', { shop: shopName(shop) }));
        if (a.warnings?.length) fail(new Error(a.warnings.join('\n')));
      } catch (e) { fail(e); }
    }
    await load();
    go('parts', r.id);
  }
</script>

<div class="layout">
  <aside class="types scroll">
    <button class="all" class:sel={typ === null} onclick={() => (typ = null)}>{t('parts.all_types')}</button>
    <TypeTree nodes={tree} selected={typ} onselect={(id) => (typ = id)} />
  </aside>

  <section class="list">
    <div class="tools">
      <input type="search" class="grow" bind:value={q} oninput={onQ} placeholder={t('common.filter')} aria-label={t('common.filter')} />
      <label class="row small"><input type="checkbox" bind:checked={inStock} />{t('parts.in_stock_only')}</label>
      <label class="row small"><input type="checkbox" bind:checked={belowMin} />{t('parts.below_min_only')}</label>
      <button class="btn primary" onclick={() => { newName = ''; openNew(); }}>{t('parts.new')}</button>
    </div>
    <div class="scroll">
      {#if page.rows.length}
        <table class="data">
          <thead><tr><th>{t('common.name')}</th><th>{t('parts.type')}</th><th class="num">{t('parts.variants_n')}</th><th class="num">{t('parts.stock')}</th></tr></thead>
          <tbody>
            {#each page.rows as p (p.id)}
              <tr class="click" class:sel={p.id === selected} onclick={() => go('parts', p.id)}>
                <td><div class="namecell"><Photo id={p.foto_id} alt={p.bezeichnung} /><div class="grow"><strong>{p.bezeichnung}</strong>{#if p.unter_min > 0} <span class="chip warn">min</span>{/if}
                  {#if p.info}<div class="small muted clip">{p.info}</div>{/if}</div></div></td>
                <td class="muted">{p.typ ?? ''}</td>
                <td class="num">{p.varianten}</td>
                <td class="num mono" class:zero={!p.menge}>{qty(p.menge)}{#if Number(p.ab_reserviert) > 0}<div class="small muted" title={t('reservation.hint')}>{t('reservation.reserved', { n: qty(p.ab_reserviert) })}</div>{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="empty">{t('parts.empty')}</p>
      {/if}
    </div>
    <footer class="muted small">{t('parts.count', { n: qty(page.total) })}</footer>
  </section>

</div>

<PartPopup id={selected} onclose={closeRoutePart} onchange={load} />

<FormDialog
  bind:open={newOpen}
  title={t('parts.new')}
  values={newValues}
  oninput={(v) => (newInputs = v)}
  extra={readyShops().length ? dkExtra : null}
  fields={[
    { key: 'bezeichnung', label: t('common.name'), required: true, wide: true },
    { key: 'tree_typ_id', label: t('parts.type'), type: 'select', options: lookups.types, numeric: true, required: true, always: true, wide: true, add: newType, addLabel: t('types.new') },
    { key: 'beschreibung', label: t('common.description'), type: 'textarea' },
    { key: 'handbuch', label: t('common.datasheet'), type: 'file', wide: true },
  ]}
  onsave={createPart}
/>

{#snippet dkExtra()}
  <div class="dk">
    {#if !dkOn}
      <div class="row">
        {#each readyShops() as s (s.id)}
          <button class="btn small" type="button" onclick={() => { dkShop = s.id; dkOn = true; }} title={t('shops.limit_hint', { shop: s.name })}>{t('shops.from_shop', { shop: s.name })}</button>
        {/each}
      </div>
    {:else}
      {#key dkShop}<ShopSearch shop={dkShop} query={newInputs.bezeichnung ?? ''} onpick={dkPick} picked={dkProduct ? productKey(dkProduct) : null} pickLabel={t('shops.take')} />{/key}
      {#if dkProduct}
        <p class="small">{t('shops.taken', { mpn: dkProduct.mpn, manufacturer: dkProduct.manufacturer ?? '–' })}</p>
        <div class="dkopts">
          <label class="row small"><input type="checkbox" bind:checked={dkOpts.create_variant} />{t('shops.opt_variant')}</label>
          <label class="row small"><input type="checkbox" bind:checked={dkOpts.create_manufacturer} disabled={!dkOpts.create_variant} />{t('shops.opt_manufacturer')}</label>
          <label class="row small"><input type="checkbox" bind:checked={dkOpts.datasheet} disabled={!dkProduct.datasheet_url} />{t('shops.opt_datasheet')}</label>
          <label class="row small"><input type="checkbox" bind:checked={dkOpts.photo} disabled={!dkProduct.photo_url} />{t('shops.opt_photo')}</label>
        </div>
      {/if}
    {/if}
  </div>
{/snippet}

<style>
  .dk { display: grid; gap: var(--s2); border-top: 1px solid var(--line); padding-top: var(--s2); }
  .dkopts { display: flex; flex-wrap: wrap; gap: var(--s2) var(--s4); }
  .layout { display: grid; grid-template-columns: 240px minmax(360px, 1fr); height: 100%; min-height: 0; }
  .types { padding: var(--s3) var(--s2); border-right: 1px solid var(--line); background: var(--silk); }
  .all { width: 100%; text-align: left; border: 0; background: none; padding: 4px var(--s2) 4px 22px; border-radius: var(--r-s); cursor: pointer; }
  .all.sel { background: var(--copper-tint); font-weight: 700; }
  .list { display: grid; grid-template-rows: auto 1fr auto; min-height: 0; background: var(--silk); }
  .tools { display: flex; gap: var(--s3); align-items: center; padding: var(--s3); border-bottom: 1px solid var(--line); flex-wrap: wrap; }
  .list footer { padding: var(--s2) var(--s3); border-top: 1px solid var(--line); }
  .zero { color: var(--ink-3); }
  .namecell { display: flex; gap: var(--s2); align-items: flex-start; min-height: 28px; }
  .clip { max-width: 60ch; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  @media (max-width: 900px) {
    .layout { grid-template-columns: 1fr; }
    .types { display: none; }
  }
</style>
