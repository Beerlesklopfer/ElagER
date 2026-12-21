<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Transfer card of the AI chat ("umlagern"): the model proposed to move pieces that are
  // already booked (propose_transfer) instead of storing them in a second time. Target box,
  // compartment and quantity can be changed here; "Umlagern" books it on the server in one
  // transaction like transfer_stock (POST /api/ai/transfer). The model never writes itself.
  import { onMount } from 'svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { transferOf, canTransfer } from '../lib/storein.js';
  import { watchChanges } from '../lib/changes.js';

  // view: the card as the server checked it (TransferView); state: '' | 'stored' | 'discarded'
  let { view = $bindable(), ondone, onstate, disabled = false } = $props();
  const uid = $props.id();
  let busy = $state(false);
  let error = $state('');
  let confirm = $state(false);

  onMount(async () => {
    try { if (!lookups.boxes.length) await loadLookups(); } catch { /* the select stays short */ }
  });
  const done = $derived(view.state === 'stored' || view.state === 'discarded');

  async function recheck() {
    error = '';
    try {
      const v = await api.post('/ai/transfer/check', { card: transferOf(view) });
      view = { ...v, kind: 'transfer', card_id: view.card_id, state: view.state ?? '' };
      confirm = false;
    } catch (e) { error = e.message; }
  }
  // stock or boxes changed elsewhere: only the lists and the stock at the source, never what was typed
  async function refreshLists() {
    if (done || busy) return;
    try {
      const v = await api.post('/ai/transfer/check', { card: transferOf(view) });
      Object.assign(view, { free: v.free, occupied: v.occupied, available: v.available, from: v.from, box: v.box || view.box });
    } catch { /* the next change tries again */ }
  }
  $effect(() => watchChanges(['stock', 'box'], refreshLists));

  async function run() {
    if (busy || done || !canTransfer(view)) return;
    busy = true;
    error = '';
    try {
      const r = await api.post('/ai/transfer', { card: transferOf(view), confirm_occupied: confirm, card_id: view.card_id });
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

<div class="card" class:done role="group" aria-label={t('transfer.title')}>
  <strong class="small">{t('transfer.title')}</strong>
  {#if view.state === 'stored'}
    <p class="ok small" role="status">✓ {view.result}</p>
  {:else if view.state === 'discarded'}
    <p class="muted small">{t('transfer.discarded')}</p>
  {:else}
    {#if view.reason}<p class="muted small">{view.reason}</p>{/if}
    <div class="grid">
      <span class="lbl">{t('storein.part')}</span>
      <div class="fields"><span>{view.part || '–'}</span>{#if view.variant}<span class="muted">· {view.variant}</span>{/if}</div>

      <span class="lbl">{t('transfer.from')}</span>
      <div class="fields"><span>{view.from || '–'}</span> <span class="muted small">{t('transfer.available', { n: view.available ?? 0 })}</span></div>

      <label class="lbl" for={id('box')}>{t('transfer.to')}</label>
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
    </div>
    {#each view.warnings ?? [] as w}<p class="warn small">{w}</p>{/each}
    {#if view.occupied}
      <p class="warn small" role="alert">{view.occupied}</p>
      <label class="check small"><input type="checkbox" bind:checked={confirm} /> {t('transfer.confirm_occupied')}</label>
    {/if}
    <div class="buttons">
      <button type="button" class="btn small primary" disabled={disabled || busy || !canTransfer(view) || (!!view.occupied && !confirm)} aria-busy={busy} onclick={run}>{t('transfer.run')}</button>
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
  .warn { color: #6d4c06; margin: 0; }
  .err { color: var(--red); margin: 0; }
  .ok { color: var(--green, #1f7a3a); margin: 0; }
  .buttons { display: flex; gap: var(--s2); flex-wrap: wrap; }
</style>
