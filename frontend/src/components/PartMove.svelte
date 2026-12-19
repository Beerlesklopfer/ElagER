<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Moves one variant to another part, or merges a whole (duplicate) part into
  // another: search the target part, check, confirm. Storage places, journal,
  // offers, orders and project rows go with the variants (server side).
  import Modal from './Modal.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty } from '../lib/format.js';
  import { toast } from '../lib/toast.svelte.js';

  // `source`: { kind: 'variant' | 'part', id, label, partId } or null
  let { open = $bindable(false), source = null, onmoved } = $props();

  let q = $state('');
  let parts = $state([]);
  let target = $state(null);
  let busy = $state(false);
  let error = $state(null);
  let req = 0;
  let timer;

  $effect(() => {
    if (open && source) {
      req++; // answers for the previous dialog are dropped
      q = '';
      parts = [];
      target = null;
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
        .then((r) => { if (k === req) parts = r.rows.filter((p) => p.id !== source?.partId); })
        .catch((e) => { if (k === req) error = e.message; });
    }, 250);
    return () => clearTimeout(timer);
  });

  async function run() {
    busy = true;
    error = null;
    try {
      if (source.kind === 'variant') {
        await api.post(`/variants/${source.id}/move`, { bauteil_id: target.id });
        toast(t('move.done_variant', { to: target.bezeichnung }));
      } else {
        const r = await api.post(`/parts/${source.partId}/merge`, { bauteil_id: target.id });
        toast(t('move.done_part', { n: r.length, to: target.bezeichnung }));
      }
      open = false;
      onmoved?.(target.id);
    } catch (e) {
      error = e.message;
    } finally { busy = false; }
  }
</script>

<Modal bind:open title={source?.kind === 'part' ? t('move.title_part') : t('move.title_variant')} width={620} name="part-move">
  {#if source}
    <p class="muted small">{source.kind === 'part' ? t('move.what_part', { name: source.label }) : t('move.what_variant', { name: source.label })}</p>
    {#if error}<p class="err">{error}</p>{/if}
    {#if !target}
      <!-- svelte-ignore a11y_autofocus -->
      <input class="search" type="search" bind:value={q} placeholder={t('assign.search')} autofocus />
      {#if parts.length}
        <ul class="list">
          {#each parts as p (p.id)}
            <li><button type="button" onclick={() => (target = p)}>
              <strong>{p.bezeichnung}</strong> <span class="muted small">{p.typ ?? ''}</span>
              <span class="right muted small">{t('assign.variants', { n: p.varianten })} · {qty(p.menge)} {t('assign.pcs')}</span>
            </button></li>
          {/each}
        </ul>
      {:else if q.trim()}
        <p class="empty">{t('assign.no_parts')}</p>
      {/if}
    {:else}
      <p>{source.kind === 'part' ? t('move.confirm_part', { name: source.label, to: target.bezeichnung }) : t('move.confirm_variant', { name: source.label, to: target.bezeichnung })}</p>
      <p class="muted small">{t('move.carries')}</p>
    {/if}
  {/if}
  {#snippet actions()}
    {#if target}
      <button class="btn" disabled={busy} onclick={() => (target = null)}>← {t('assign.back')}</button>
      <button class="btn primary" disabled={busy} onclick={run}>{source?.kind === 'part' ? t('move.do_part') : t('move.do_variant')}</button>
    {/if}
    <button class="btn" onclick={() => (open = false)}>{t('common.cancel')}</button>
  {/snippet}
</Modal>

<style>
  .search { width: 100%; margin-bottom: var(--s3); }
  .list { list-style: none; margin: 0; padding: 0; max-height: 50vh; overflow: auto; border: 1px solid var(--line); border-radius: var(--r-m); }
  .list li + li { border-top: 1px solid var(--line); }
  .list button { display: flex; gap: var(--s2); align-items: baseline; width: 100%; text-align: left; padding: var(--s2) var(--s3); background: none; border: 0; cursor: pointer; font: inherit; color: inherit; }
  .list button:hover, .list button:focus-visible { background: var(--copper-tint); }
  .right { margin-left: auto; white-space: nowrap; }
  .err { color: var(--red); }
</style>
