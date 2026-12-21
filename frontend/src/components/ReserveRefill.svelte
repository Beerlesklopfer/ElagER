<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Refill a home place from its reserve place (the bag in the reserve store, code EL-R<place>):
  // an ordinary transfer reserve → home place, prefilled with what fits there. The bag's
  // label can be printed again from here.
  import { untrack, tick } from 'svelte';
  import Modal from './Modal.svelte';
  import LabelPrint from './LabelPrint.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty } from '../lib/format.js';
  import { toast } from '../lib/toast.svelte.js';
  import { parseAmount } from '../lib/stockinput.js';

  /** id: the reserve place (bauteilkiste); ondone: after the transfer */
  let { open = $bindable(false), id = null, ondone } = $props();

  const uid = $props.id();
  const formId = `reserve-refill-${uid}`;
  let info = $state(null);
  let amount = $state('');
  let error = $state(null);
  let busy = $state(false);
  let input = $state();
  let labelOpen = $state(false);
  let labelDefaults = $state({});

  $effect(() => {
    if (open && id != null) untrack(load);
  });
  async function load() {
    info = null;
    error = null;
    amount = '';
    try {
      info = await api.get(`/stock/${id}/reserve`);
      amount = info.vorschlag > 0 ? String(info.vorschlag) : '';
      // the proposal selected once it is on screen; not when the user is already in
      // another field of the dialog (a later select would take the focus from it)
      await tick();
      const a = document.activeElement;
      if (open && input && (a === input || !a?.matches('input, select, textarea'))) input.select();
    } catch (e) { error = e.message; }
  }
  const where = (p) => [p.kiste ?? t('storage.without_box'), p.lagernr ? `${t('storage.compartment')} ${p.lagernr}` : ''].filter(Boolean).join(' · ');

  async function submit(e) {
    e.preventDefault();
    if (busy || !info?.stammplatz) return;
    const n = parseAmount(amount);
    if (n == null || n <= 0) { error = t('storage.qty_invalid'); return; }
    busy = true;
    error = null;
    try {
      await api.post(`/stock/${id}/refill`, { quantity: n });
      toast(t('reserve.refill_done', { n: qty(n) }));
      open = false;
      window.dispatchEvent(new Event('elager:stock'));
      ondone?.();
    } catch (err) { error = err.message; }
    finally { busy = false; }
  }
  async function printLabel() {
    try {
      const j = await api.get(`/stock/${id}/reserve-label`);
      labelDefaults = { title: j.title, rows: j.rows, note: j.note, note_short: j.note_short, code: j.code };
      labelOpen = true;
    } catch (e) { error = e.message; }
  }
</script>

<Modal bind:open title={t('reserve.refill_title')} width={440} name="reserve-refill">
  <form id={formId} class="form" onsubmit={submit}>
    {#if info}
      <p><strong>{info.bauteil}</strong> <span class="muted">{info.variante}</span></p>
      <dl>
        <dt>{t('reserve.from')}</dt><dd>{where(info)} · <span class="mono">{qty(info.menge)}</span></dd>
        {#if info.stammplatz}
          <dt>{t('reserve.to')}</dt><dd>{where(info.stammplatz)} · <span class="mono">{qty(info.stammplatz.menge)}</span>{#if info.hoechstmenge != null} / {t('storage.max_short')} <span class="mono">{qty(info.hoechstmenge)}</span>{/if}</dd>
        {/if}
      </dl>
      {#if info.stammplatz}
        <label class="field">{t('common.quantity')}
          <input bind:this={input} class="big" type="text" inputmode="decimal" autocomplete="off" bind:value={amount} required />
        </label>
      {:else}
        <p class="error">{t('reserve.no_home')}</p>
      {/if}
    {:else if !error}
      <p class="muted">{t('common.loading')}</p>
    {/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </form>
  {#snippet actions()}
    {#if info?.stammplatz}<button class="btn quiet" type="button" onclick={printLabel}>{t('reserve.label')}</button>{/if}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={formId} disabled={busy || !info?.stammplatz}>{t('reserve.refill')}</button>
  {/snippet}
</Modal>
{#if info?.variante_id}<LabelPrint bind:open={labelOpen} kind="reserve" owner={{ tabelle: 'bauteilvariante', id: info.variante_id }} defaults={labelDefaults} />{/if}

<style>
  .form { display: grid; gap: var(--s3); }
  .form p { margin: 0; }
  dl { display: grid; grid-template-columns: auto 1fr; gap: 0.2rem var(--s3); margin: 0; }
  dt { color: var(--ink-3); }
  dd { margin: 0; }
  .error { margin: 0; padding: var(--s2) var(--s3); border-left: 3px solid var(--red); color: var(--red); background: rgba(23, 32, 30, 0.04); border-radius: var(--r-s); }
  .big { height: 48px; font-size: 1.5rem; font-family: var(--mono); }
</style>
