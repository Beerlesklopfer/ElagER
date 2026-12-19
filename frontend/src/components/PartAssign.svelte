<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Links BOM positions to a part variant: search a part, pick one of its
  // variants (those matching the position's footprint first), or remove the link.
  import Modal from './Modal.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty } from '../lib/format.js';
  import { toast } from '../lib/toast.svelte.js';

  // `target`: { positions: [ids], label, query, gehause, variantId } or null
  // line: whose BOM the positions belong to (main or a variant)
  let { open = $bindable(false), projectId, target = null, line = 'main', onassigned } = $props();

  let q = $state('');
  let parts = $state([]);
  let part = $state(null);
  let busy = $state(false);
  let error = $state(null);
  let req = 0;
  let pickReq = 0;
  let timer;

  $effect(() => {
    if (open && target) {
      pickReq++; // answers for the previous dialog are dropped
      req++;
      q = target.query ?? '';
      parts = [];
      part = null;
      error = null;
    }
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

  async function pick(p) {
    error = null;
    const k = ++pickReq;
    try {
      const r = await api.get(`/parts/${p.id}`);
      if (k === pickReq && open) part = r;
    } catch (e) { if (k === pickReq) error = e.message; }
  }

  // KiCad footprints ("SOT-23", "R_0805_2012Metric", "SOIC-8_3.9x4.9mm") against
  // package names ("SOT 23", "0805", "SO 8"): the package must match a whole
  // leading token group of the footprint, so "SOT-23" does not fit "SOT-23-5".
  const tokens = (s) => String(s ?? '').toLowerCase().split(/[^a-z0-9.]+/).filter(Boolean);
  const alias = (x) => x.replace(/^soic/, 'so');
  function fits(v) {
    const pkg = tokens(v.gehause).map(alias).join('');
    const fp = tokens(target?.gehause).map(alias);
    if (!pkg || !fp.length) return false;
    // e.g. R_0805_2012Metric: skip a leading type letter group (R, C, L, D, LED)
    for (let start = 0; start < Math.min(2, fp.length); start++) {
      let acc = '';
      for (let i = start; i < fp.length && acc.length < pkg.length; i++) {
        acc += fp[i];
        // a following bare number is a pin count: "SOT 23" is not "SOT-23-5";
        // "-3" is the usual count of three-pin packages (TO-220-3, SOT-23-3)
        if (acc === pkg) return !/^\d+$/.test(fp[i + 1] ?? '') || fp[i + 1] === '3';
      }
    }
    return false;
  }
  // a variant without its own name is named by its part (EleLa leaves Bezeichnung empty often)
  const vname = (v) => v.bezeichnung || v.artikelnr || part?.bauteil.bezeichnung || '';
  const variants = $derived(part ? [...part.varianten].sort((x, y) => Number(fits(y)) - Number(fits(x))) : []);

  async function assign(variantId) {
    busy = true;
    error = null;
    try {
      const r = await api.post(`/projects/${projectId}/assign`, { positions: target.positions, variante_id: variantId, line });
      toast(variantId ? t('assign.done', { n: r.changed }) : t('assign.removed', { n: r.changed }));
      open = false;
      onassigned?.();
    } catch (e) {
      error = e.message;
    } finally { busy = false; }
  }
</script>

<Modal bind:open title={t('assign.title')} width={620}>
  {#if target}
    <p class="muted small">{t('assign.for', { refs: target.label })}{#if target.gehause} · {target.gehause}{/if}</p>
    {#if error}<p class="err">{error}</p>{/if}
    {#if !part}
      <!-- svelte-ignore a11y_autofocus -->
      <input class="search" type="search" bind:value={q} placeholder={t('assign.search')} autofocus />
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
      <div class="row">
        <button type="button" class="btn small quiet" onclick={() => (part = null)}>← {t('assign.back')}</button>
        <strong class="grow">{part.bauteil.bezeichnung}</strong>
      </div>
      {#if variants.length}
        <ul class="list">
          {#each variants as v (v.id)}
            <li><button type="button" disabled={busy} class:fit={fits(v)} class:cur={v.id === target.variantId} onclick={() => assign(v.id)}>
              <strong>{vname(v)}</strong> <span class="muted small">{[v.gehause, v.hersteller, v.artikelnr && v.artikelnr !== vname(v) ? v.artikelnr : null].filter(Boolean).join(' · ')}</span>
              {#if fits(v)}<span class="tag">{t('assign.fits')}</span>{/if}
              <span class="right muted small">{qty(v.menge)} {t('assign.pcs')}</span>
            </button></li>
          {/each}
        </ul>
      {:else}
        <p class="empty">{t('assign.no_variants')}</p>
      {/if}
    {/if}
  {/if}
  {#snippet actions()}
    {#if target?.variantId}
      <button class="btn danger quiet" disabled={busy} onclick={() => assign(null)}>{t('assign.remove')}</button>
    {/if}
    <button class="btn" onclick={() => (open = false)}>{t('common.cancel')}</button>
  {/snippet}
</Modal>

<style>
  .search { width: 100%; margin-bottom: var(--s3); }
  .list { list-style: none; margin: 0; padding: 0; max-height: 50vh; overflow: auto; border: 1px solid var(--line); border-radius: var(--r-m); }
  .list li + li { border-top: 1px solid var(--line); }
  .list button { display: flex; gap: var(--s2); align-items: baseline; width: 100%; text-align: left; padding: var(--s2) var(--s3); background: none; border: 0; cursor: pointer; font: inherit; color: inherit; }
  .list button:hover:not(:disabled), .list button:focus-visible { background: var(--copper-tint); }
  .list button.cur { font-weight: 600; }
  .right { margin-left: auto; white-space: nowrap; }
  .tag { font-size: .8em; padding: 0 .4em; border-radius: var(--r-s); background: var(--green-tint); color: var(--green); }
  .row { display: flex; gap: var(--s2); align-items: center; margin-bottom: var(--s3); }
  .grow { flex: 1; }
  .err { color: var(--red); }
</style>
