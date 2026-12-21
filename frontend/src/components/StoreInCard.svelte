<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Store-in card of the AI chat: the model proposed it (propose_store_in), every field can be
  // changed here. "Einlagern" runs it on the server in one transaction under the logged-in user
  // (POST /api/ai/store-in); "Verwerfen" drops it. The model never writes itself.
  import { onMount } from 'svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { cardOf, canStore } from '../lib/storein.js';
  import { watchChanges } from '../lib/changes.js';

  // view: the card as the server checked it (CardView); state: '' | 'stored' | 'discarded'
  let { view = $bindable(), ondone, onstate, disabled = false } = $props();
  const uid = $props.id();
  let busy = $state(false);
  let error = $state('');
  let confirm = $state(false);
  let makers = $state([]);

  onMount(async () => {
    try { if (!lookups.boxes.length) await loadLookups(); } catch { /* the selects stay short */ }
    try { makers = await api.get('/addresses?role=hersteller'); } catch { makers = []; }
  });

  const isNewPart = $derived(view.part_id == null);
  const isNewVariant = $derived(view.variant_id == null);
  const done = $derived(view.state === 'stored' || view.state === 'discarded');

  // the server checks the card again (names, free compartments, occupied compartment)
  async function recheck() {
    error = '';
    try {
      const v = await api.post('/ai/store-in/check', { card: cardOf(view) });
      view = { ...v, kind: view.kind, card_id: view.card_id, state: view.state ?? '' };
      confirm = false;
    } catch (e) { error = e.message; }
  }
  // stock or boxes changed elsewhere (another workstation, the AI): the box list follows by
  // itself (lookups, changes.js); free compartments and the occupied warning are asked again.
  // Only those: what the user typed into the card stays.
  async function refreshLists() {
    if (done || busy || view.box_id == null) return;
    try {
      const v = await api.post('/ai/store-in/check', { card: cardOf(view) });
      Object.assign(view, { free: v.free, occupied: v.occupied, box: v.box || view.box });
    } catch { /* the next change tries again */ }
  }
  $effect(() => watchChanges(['stock', 'box'], refreshLists));
  function newPart() { view.part_id = null; view.variant_id = null; view.part_name = view.part_name || view.part; view.part = ''; }
  function newVariant() { view.variant_id = null; view.variant_name = view.variant_name || view.variant; view.variant = ''; }
  function makerTyped() { view.manufacturer_id = null; view.manufacturer = ''; }

  async function store() {
    if (busy || done || !canStore(view)) return;
    busy = true;
    error = '';
    try {
      const r = await api.post('/ai/store-in', { card: cardOf(view), confirm_occupied: confirm, card_id: view.card_id });
      view.state = 'stored';
      view.result = r.text;
      window.dispatchEvent(new Event('elager:stock'));
      ondone?.(r);
    } catch (e) {
      // run before (another tab, another workstation, a save that got lost): shown as done
      if (e.code === 'card_executed') {
        view.state = 'stored';
        view.result = e.data?.result || e.message;
        onstate?.();
      } else error = e.message;
    } finally { busy = false; }
  }
  function discard() { view.state = 'discarded'; onstate?.(); }
  const id = (f) => `${uid}-${f}`;
</script>

<div class="card" class:done role="group" aria-label={t('storein.title')}>
  <strong class="small">{t('storein.title')}</strong>
  {#if view.state === 'stored'}
    <p class="ok small" role="status">✓ {view.result}</p>
  {:else if view.state === 'discarded'}
    <p class="muted small">{t('storein.discarded')}</p>
  {:else}
    {#if view.reason}<p class="muted small">{view.reason}</p>{/if}
    <div class="grid">
      <span class="lbl">{t('storein.part')}</span>
      {#if isNewPart}
        <div class="fields">
          <input id={id('pn')} type="text" bind:value={view.part_name} placeholder={t('storein.part_name')} aria-label={t('storein.part_name')} maxlength="100" />
          <select bind:value={view.type_id} aria-label={t('storein.type')}>
            <option value={null}>{t('storein.type')} …</option>
            {#each lookups.types as o (o.value)}<option value={o.value}>{o.label}</option>{/each}
          </select>
          <input type="text" bind:value={view.part_info} placeholder={t('storein.info')} aria-label={t('storein.info')} maxlength="250" />
          <span class="tag new">{t('storein.new')}</span>
        </div>
      {:else}
        <div class="fields"><span>{view.part}</span> <span class="tag">{t('storein.existing')}</span>
          <button type="button" class="btn small quiet" onclick={newPart}>{t('storein.make_new')}</button></div>
      {/if}

      <span class="lbl">{t('storein.variant')}</span>
      {#if isNewVariant}
        <div class="fields">
          <input type="text" bind:value={view.variant_name} placeholder={t('storein.variant_name')} aria-label={t('storein.variant_name')} maxlength="100" />
          <select bind:value={view.package_id} aria-label={t('storein.package')}>
            <option value={null}>{t('storein.package')} …</option>
            {#each lookups.packages as o (o.id)}<option value={o.id}>{o.bezeichnung}</option>{/each}
          </select>
          <input type="text" list={id('makers')} value={view.manufacturer || view.manufacturer_name || ''} oninput={(e) => { makerTyped(); view.manufacturer_name = e.currentTarget.value; }} placeholder={t('storein.manufacturer')} aria-label={t('storein.manufacturer')} maxlength="100" />
          <datalist id={id('makers')}>{#each makers as m (m.id)}<option value={m.bezeichnung}></option>{/each}</datalist>
          <input type="text" bind:value={view.article_no} placeholder={t('storein.article_no')} aria-label={t('storein.article_no')} maxlength="60" />
          <span class="tag new">{t('storein.new')}</span>
        </div>
      {:else}
        <div class="fields"><span>{view.variant}</span> <span class="tag">{t('storein.existing')}</span>
          <button type="button" class="btn small quiet" onclick={newVariant}>{t('storein.make_new')}</button></div>
      {/if}

      <label class="lbl" for={id('box')}>{t('storein.place')}</label>
      <div class="fields">
        <select id={id('box')} bind:value={view.box_id} onchange={recheck} aria-label={t('storein.box')}>
          <option value={null}>{t('storein.box')} …</option>
          {#each lookups.boxes as o (o.id)}<option value={o.id}>{o.bezeichnung}</option>{/each}
        </select>
        <input class="fach" type="text" list={id('free')} bind:value={view.compartment} onchange={recheck} placeholder={t('storein.compartment')} aria-label={t('storein.compartment')} maxlength="10" />
        <datalist id={id('free')}>{#each view.free ?? [] as f}<option value={f}></option>{/each}</datalist>
        {#if view.free?.length}<span class="muted small">{t('storein.free', { list: view.free.slice(0, 6).join(', ') })}</span>{/if}
      </div>

      <label class="lbl" for={id('qty')}>{t('storein.quantity')}</label>
      <div class="fields"><input id={id('qty')} class="qty" type="number" min="0" step="any" bind:value={view.quantity} /> <span class="muted small">{t('assign.pcs')}</span></div>

      <label class="lbl" for={id('ds')}>{t('storein.datasheet')}</label>
      <div class="fields"><input id={id('ds')} type="url" bind:value={view.datasheet_url} placeholder="https://…" maxlength="500" /></div>
    </div>
    {#each view.warnings ?? [] as w}<p class="warn small">{w}</p>{/each}
    {#if view.occupied}
      <p class="warn small" role="alert">{view.occupied}</p>
      <label class="check small"><input type="checkbox" bind:checked={confirm} /> {t('storein.confirm_occupied')}</label>
    {/if}
    <div class="buttons">
      <button type="button" class="btn small primary" disabled={disabled || busy || !canStore(view) || (!!view.occupied && !confirm)} aria-busy={busy} onclick={store}>{t('storein.store')}</button>
      <button type="button" class="btn small" disabled={busy} onclick={recheck}>{t('storein.check')}</button>
      <button type="button" class="btn small quiet" disabled={busy} onclick={discard}>{t('storein.discard')}</button>
    </div>
    {#if error}<p class="err small" role="alert">{error}</p>{/if}
  {/if}
</div>

<style>
  .card { display: grid; gap: 0.35rem; padding: var(--s2); border: 1px solid var(--copper-2); border-radius: var(--r-m); background: #fff; }
  .card.done { border-color: var(--line); }
  .grid { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 0.3rem var(--s2); align-items: center; }
  .lbl { font-size: 0.85em; color: var(--ink-3); }
  .fields { display: flex; flex-wrap: wrap; gap: 0.3rem; align-items: center; }
  .fields input, .fields select { min-width: 0; flex: 1 1 8rem; }
  .fields input.fach { flex: 0 1 5rem; }
  .fields input.qty { flex: 0 1 7rem; }
  .tag { font-size: 0.75em; padding: 0 0.35em; border-radius: 3px; background: var(--paper-2, #f3f4f2); }
  .tag.new { background: var(--copper-tint); }
  .warn { color: #6d4c06; margin: 0; }
  .err { color: var(--red); margin: 0; }
  .ok { color: var(--green, #1f7a3a); margin: 0; }
  .buttons { display: flex; gap: var(--s2); flex-wrap: wrap; }
</style>
