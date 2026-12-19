<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Puts a part away into one drawer of a box: search the part, pick its variant,
  // give the quantity (0 = just the place). The variant's place in this drawer is
  // booked; a place of it in this box without a drawer number is moved into the
  // drawer; otherwise a new place is made there.
  import { untrack } from 'svelte';
  import Modal from './Modal.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty } from '../lib/format.js';
  import { fachOf } from '../lib/fachraster.js';
  import { toast, fail } from '../lib/toast.svelte.js';

  // `box`: { id, bezeichnung }; `places`: the drawer's compartment numbers ("14", or "15v"/"15h");
  // `preset`: { part_id, variant_id, quantity } chosen already (e.g. proposed by the AI chat)
  let { open = $bindable(false), box = null, places = [], preset = null, ondone } = $props();
  // several instances can be on one page (storage view and part window): the button must name its own form
  const uid = $props.id();
  const formId = `putaway-form-${uid}`;

  let q = $state('');
  let parts = $state([]);
  let part = $state(null);
  let variantId = $state(null);
  let fach = $state('');
  let amount = $state('');
  let reason = $state('');
  let busy = $state(false);
  let error = $state(null);
  let req = 0;
  let pickReq = 0;
  let session = 0; // one per opening: a submit still running answers only its own
  let timer;
  let searchEl = $state();
  let qtyEl = $state();

  // reset only when the window opens (a recomputed `places` must not wipe the input)
  $effect(() => {
    if (open) untrack(() => {
      session++;
      busy = false;
      pickReq++;
      req++;
      q = '';
      parts = [];
      part = null;
      variantId = null;
      fach = places[0] ?? '';
      amount = '';
      reason = '';
      error = null;
      if (preset?.part_id) {
        amount = preset.quantity != null ? String(preset.quantity).replace('.', ',') : '';
        pick({ id: preset.part_id }, preset.variant_id);
      }
    });
  });

  $effect(() => {
    const term = q.trim();
    if (!open) return;
    clearTimeout(timer);
    if (!term) { parts = []; return; }
    timer = setTimeout(() => {
      const k = ++req;
      api.get(`/parts${qs({ q: term, limit: 25 })}`)
        .then((r) => { if (k === req) parts = r.rows; })
        .catch((e) => { if (k === req) error = e.message; });
    }, 250);
    return () => clearTimeout(timer);
  });

  async function pick(p, want = null) {
    error = null;
    const k = ++pickReq;
    try {
      const r = await api.get(`/parts/${p.id}`);
      if (k !== pickReq || !open) return;
      part = r;
      variantId = r.varianten.some((v) => v.id === want) ? want : r.varianten.length === 1 ? r.varianten[0].id : null;
      // keyboard: on to the quantity (one variant) or the first variant
      setTimeout(() => (variantId ? qtyEl : document.querySelector('.putaway-variants button'))?.focus(), 0);
    } catch (e) { if (k === pickReq) error = e.message; }
  }

  // the part's places again (after a failure the server may differ from what was shown)
  async function reload() {
    if (!part) return;
    try { const r = await api.get(`/parts/${part.bauteil.id}`); if (open && part?.bauteil.id === r.bauteil.id) part = r; } catch { /* keep the old */ }
  }

  function back() { part = null; setTimeout(() => searchEl?.focus(), 0); }

  const vname = (v) => v.bezeichnung || v.artikelnr || part?.bauteil.bezeichnung || '';
  const sameFach = (a, b) => {
    const x = fachOf(a), y = fachOf(b);
    return x && y ? x.nr === y.nr && x.half === y.half : String(a ?? '').trim() === String(b ?? '').trim();
  };
  // the variant's places in this box: the one in this drawer, or one without a drawer number
  const mine = $derived(part && variantId ? part.lager.filter((l) => l.bauteilvariante_id === variantId && l.kiste_id === box?.id) : []);
  const here = $derived(mine.find((l) => sameFach(l.lagernr, fach)) ?? null);
  const loose = $derived(here ? null : (mine.find((l) => !String(l.lagernr ?? '').trim()) ?? null));

  async function submit(e) {
    e.preventDefault();
    const text = String(amount).trim();
    const n = text === '' ? 0 : Number(text.replace(',', '.'));
    if (!variantId) return;
    if (!/^\d+([.,]\d+)?$/.test(text || '0') || !isFinite(n) || n < 0) { error = t('putaway.bad_qty'); qtyEl?.focus(); return; }
    // already here and nothing to book: nothing to do
    if (here && n === 0) { open = false; return; }
    const s0 = session;
    busy = true;
    error = null;
    let changed = false; // something was written already (the drawer behind must show it)
    try {
      let id = here?.id ?? null;
      let made = false;
      if (!id && loose) {
        await api.put(`/stock/${loose.id}`, { lagernr: fach });
        id = loose.id;
        changed = true;
      } else if (!id) {
        id = (await api.post('/stock/entries', { variante_id: variantId, kiste_id: box.id, lagernr: fach })).id;
        made = changed = true;
      }
      if (n > 0) {
        try {
          const r = await api.post('/stock/book', { bauteilkiste_id: id, delta: n, reason: reason.trim() || null });
          toast(t('storage.booked', { before: qty(r.menge_vorher), after: qty(r.menge_nachher) }));
        } catch (err) {
          // the place just made stays only with its stock; if it cannot go, say so
          if (made) {
            try { await api.del(`/stock/${id}`); changed = false; } catch (d) { throw new Error(`${err.message} – ${t('putaway.kept')}`); }
          }
          throw err;
        }
      } else toast(t('common.saved'));
      if (s0 === session) open = false;
      ondone?.();
    } catch (err) {
      if (changed) ondone?.();
      if (s0 === session && open) { error = err.message; await reload(); } else fail(err);
    } finally { if (s0 === session) busy = false; }
  }
</script>

<Modal bind:open title={t('putaway.title')} width={620} name="putaway">
  <p class="muted small">{box?.bezeichnung ?? ''} · {t('storage.compartment')} {fach}</p>
  {#if error}<p class="err" role="alert">{error}</p>{/if}
  {#if !part}
    <!-- svelte-ignore a11y_autofocus -->
    <input class="search" type="search" bind:this={searchEl} bind:value={q} placeholder={t('assign.search')} aria-label={t('assign.search')} autofocus />
    {#if parts.length}
      <ul class="list">
        {#each parts as p (p.id)}
          <li><button type="button" onclick={() => pick(p)}>
            <strong>{p.bezeichnung}</strong> <span class="muted small">{p.typ ?? ''}</span>
            <span class="right muted small">{t('assign.variants', { n: p.varianten })} · {qty(p.menge)} {t('assign.pcs')}</span>
          </button></li>
        {/each}
      </ul>
    {:else if q.trim()}
      <p class="empty">{t('assign.no_parts')}</p>
    {/if}
  {:else}
    <form id={formId} class="form" onsubmit={submit}>
      <div class="row">
        <button type="button" class="btn small quiet" onclick={back}>← {t('assign.back')}</button>
        <strong class="grow">{part.bauteil.bezeichnung}</strong>
      </div>
      {#if part.varianten.length}
        <ul class="list putaway-variants">
          {#each part.varianten as v (v.id)}
            <li><button type="button" class:cur={v.id === variantId} aria-pressed={v.id === variantId} onclick={() => (variantId = v.id)}>
              <strong>{vname(v)}</strong> <span class="muted small">{[v.gehause, v.hersteller, v.artikelnr && v.artikelnr !== vname(v) ? v.artikelnr : null].filter(Boolean).join(' · ')}</span>
              <span class="right muted small">{qty(v.menge)} {t('assign.pcs')}</span>
            </button></li>
          {/each}
        </ul>
      {:else}
        <p class="empty">{t('assign.no_variants')}</p>
      {/if}
      {#if places.length > 1}
        <label class="field">{t('storage.compartment')}
          <select bind:value={fach}>{#each places as p}<option value={p}>{p}</option>{/each}</select>
        </label>
      {/if}
      {#if variantId}
        <p class="muted small" aria-live="polite">
          {#if here}{t('putaway.here', { n: qty(here.menge) })}{:else if loose}{t('putaway.loose', { n: qty(loose.menge) })}{:else}{t('putaway.new')}{/if}
        </p>
      {/if}
      <label class="field">{t('common.quantity')}
        <input bind:this={qtyEl} class="big" type="text" inputmode="decimal" bind:value={amount} placeholder="0" />
      </label>
      <label class="field">{t('storage.reason')}<input type="text" bind:value={reason} /></label>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" disabled={busy} onclick={() => (open = false)}>{t('common.cancel')}</button>
    {#if part}<button class="btn primary" type="submit" form={formId} disabled={busy || !variantId}>{t('putaway.title')}</button>{/if}
  {/snippet}
</Modal>

<style>
  .form { display: grid; gap: var(--s3); }
  .search { width: 100%; margin-bottom: var(--s3); }
  .list { list-style: none; margin: 0; padding: 0; max-height: 40vh; overflow: auto; border: 1px solid var(--line); border-radius: var(--r-m); }
  .list li + li { border-top: 1px solid var(--line); }
  .list button { display: flex; gap: var(--s2); align-items: baseline; width: 100%; text-align: left; padding: var(--s2) var(--s3); background: none; border: 0; cursor: pointer; font: inherit; color: inherit; }
  .list button:hover, .list button:focus-visible { background: var(--copper-tint); }
  .list button.cur { font-weight: 600; background: var(--copper-tint); }
  .right { margin-left: auto; white-space: nowrap; }
  .row { display: flex; gap: var(--s2); align-items: center; }
  .grow { flex: 1; }
  .big { height: 48px; font-size: 1.5rem; font-family: var(--mono); }
  .err { color: var(--red); }
</style>
