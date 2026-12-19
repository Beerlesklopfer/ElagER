<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // A scanned Kanban card (EL-V<variant>): the variant with its stock and places,
  // its open orders to store, and the reorder in one click.
  import Modal from './Modal.svelte';
  import { api, qs } from '../lib/api.js';
  import { t, codeText } from '../lib/i18n.svelte.js';
  import { qty, parseQty, euro } from '../lib/format.js';
  import { go } from '../lib/router.svelte.js';
  import { toast } from '../lib/toast.svelte.js';
  import { notifyReceipt } from '../lib/wenr.js';

  /** variant: the variant id; part: its part id */
  let { open = $bindable(false), variant = null, part = null } = $props();

  let d = $state(null);
  let orders = $state([]);
  let packs = $state({}); // order id → packs to store
  let target = $state({}); // order id → storage entry to store into
  let busy = $state(false);
  let error = $state(null);
  let seq = 0;

  const v = $derived(d?.varianten.find((x) => x.id === variant) ?? null);
  const places = $derived(d ? d.lager.filter((e) => e.bauteilvariante_id === variant) : []);
  const low = $derived(v && v.menge_min > 0 && v.menge < v.menge_min);
  // open orders of the variant; only ordered or delivered ones can be stored
  const open_ = (o) => [0, 1, 2, 5].includes(o.status);
  const receivable = (o) => [1, 2, 5].includes(o.status);
  const vpe = (o) => (o.uselief12 === 2 ? o.lief2_mengevpe : o.lief1_mengevpe) || 1;
  const rest = (o) => Math.max((o.menge ?? 0) - (o.lager_mengevpesum ?? 0), 0);

  $effect(() => {
    if (open && variant && part) load();
  });

  let loadedFor = null;
  async function load() {
    const n = ++seq;
    error = null;
    // another card: nothing of the previous one stays on screen meanwhile
    if (loadedFor !== variant) { d = null; orders = []; packs = {}; target = {}; loadedFor = variant; }
    try {
      const [p, os] = await Promise.all([api.get(`/parts/${part}`), api.get(`/orders${qs({ variante_id: variant })}`)]);
      if (n !== seq) return;
      d = p;
      orders = os.filter(open_);
      packs = Object.fromEntries(orders.map((o) => [o.id, rest(o)]));
      const mine = p.lager.filter((e) => e.bauteilvariante_id === variant);
      target = Object.fromEntries(orders.map((o) => [o.id, o.bauteilkiste_id ?? (mine.length === 1 ? mine[0].id : null)]));
    } catch (e) { if (n === seq) error = e.message; }
  }

  async function reorder() {
    busy = true;
    error = null;
    try {
      // with a single place the delivery is stored there later
      await api.post('/orders', { variante_id: variant, bauteilkiste_id: places.length === 1 ? places[0].id : null });
      toast(t('variant.ordered'));
      await load();
    } catch (e) { error = e.message; }
    finally { busy = false; }
  }

  async function store(o) {
    busy = true;
    error = null;
    try {
      const menge = parseQty(packs[o.id]);
      if (menge == null) throw new Error(t('kanban.bad_qty'));
      if (places.length > 1 && !target[o.id]) throw new Error(t('kanban.choose_place'));
      const r = await api.post(`/orders/${o.id}/receive`, { menge, bauteilkiste_id: target[o.id] ?? null });
      toast(t('orders.received_msg', { n: qty(r.stueck) }));
      // goods received not invoiced: why no WE/RE booking was written, which invoice took the goods
      notifyReceipt(r, { t, euro, toast });
      await load();
    } catch (e) { error = e.message; }
    finally { busy = false; }
  }

  const placeText = (e) => [e.kiste ?? t('storage.without_box'), e.lagernr].filter(Boolean).join(' / ');
  function openPart() { open = false; go('parts', part); }
</script>

<Modal bind:open title={t('kanban.scanned')} width={560}>
  {#if d && v}
    <div class="grid">
      <h3>{d.bauteil.bezeichnung} <span class="muted">{v.bezeichnung || v.gehause || ''}</span></h3>
      <p class="stock">
        <span class="mono big" class:bad={low}>{qty(v.menge)}</span> {t('storage.pieces')}
        {#if v.menge_min > 0}<span class="muted"> · min {qty(v.menge_min)}</span>{/if}
        {#if low}<span class="chip warn">{t('kanban.below_min')}</span>{/if}
      </p>
      {#if places.length}
        <p class="small">{places.map((e) => `${placeText(e)}: ${qty(e.menge)}`).join(' | ')}</p>
      {/if}

      {#if orders.length}
        <table class="data">
          <thead><tr><th>{t('orders.item')}</th><th>{t('common.status')}</th>{#if places.length > 1}<th>{t('kanban.place')}</th>{/if}<th class="num">{t('orders.packs')}</th><th></th></tr></thead>
          <tbody>
            {#each orders as o (o.id)}
              <tr>
                <td>{o.lieferant1 && o.uselief12 !== 2 ? o.lieferant1 : (o.lieferant2 ?? '')}{#if o.auftrag}<div class="small muted">{o.auftrag}</div>{/if}</td>
                <td>{codeText('bestell_status', o.status)}</td>
                {#if places.length > 1}
                  <td><select bind:value={target[o.id]} aria-label={t('kanban.place')}>
                    <option value={null} disabled>{t('common.choose')}</option>
                    {#each places as e (e.id)}<option value={e.id}>{placeText(e)}</option>{/each}
                  </select></td>
                {/if}
                {#if receivable(o)}
                  <td class="num"><input class="packs mono" type="text" inputmode="decimal" bind:value={packs[o.id]} aria-label={t('orders.packs')} />
                    <div class="small muted">× {qty(vpe(o))}</div></td>
                  <td class="num"><button class="btn small primary" onclick={() => store(o)} disabled={busy}>{t('orders.receive')}</button></td>
                {:else}
                  <td class="num mono">{qty(o.menge)}</td>
                  <td class="small muted">{t('kanban.not_ordered')}</td>
                {/if}
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="muted small">{t('kanban.no_orders')}</p>
      {/if}
    </div>
  {:else if !error}
    <p class="muted">{t('common.loading')}</p>
  {/if}
  {#if error}<p class="bad">{error}</p>{/if}
  {#snippet actions()}
    <button class="btn" onclick={openPart} disabled={!part}>{t('kanban.open_part')}</button>
    <button class="btn primary" onclick={reorder} disabled={busy || !v}>{t('kanban.reorder_now')}</button>
  {/snippet}
</Modal>

<style>
  .grid { display: grid; gap: var(--s2); }
  h3 { margin: 0; }
  .stock { margin: 0; display: flex; gap: var(--s2); align-items: baseline; }
  .big { font-size: 1.6rem; font-weight: 700; }
  .packs { width: 5em; text-align: right; }
  .bad { color: var(--red); }
</style>
