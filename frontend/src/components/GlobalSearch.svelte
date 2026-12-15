<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { go } from '../lib/router.svelte.js';
  import { remoteSearch } from '../lib/remote.svelte.js';
  import { untrack } from 'svelte';
  import KanbanScan from './KanbanScan.svelte';
  import ReserveRefill from './ReserveRefill.svelte';

  let q = $state('');
  let hits = $state([]);
  let hitsFor = ''; // the query the hits belong to
  let open = $state(false);
  let active = $state(0);
  let input;
  let timer;
  // a scanned Kanban card opens its window right away
  let kanban = $state({ open: false, variant: null, part: null });
  // a scanned reserve label (EL-R<place>): the refill of its home place
  let reserve = $state({ open: false, id: null });

  // "/" focuses the search from anywhere (like many dev tools); scanners type + Enter.
  $effect(() => {
    const onKey = (e) => {
      if (e.key === '/' && !['INPUT', 'TEXTAREA', 'SELECT'].includes(document.activeElement?.tagName)) {
        e.preventDefault();
        input?.focus();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  // the AI types into the search (ui_search)
  $effect(() => {
    if (!remoteSearch.n) return;
    // only the AI's request counts, not the user typing afterwards
    untrack(() => {
      q = remoteSearch.text;
      input?.focus();
      onInput();
    });
  });

  function onInput() {
    clearTimeout(timer);
    if (!q.trim()) { hits = []; open = false; return; }
    timer = setTimeout(async () => {
      try {
        const asked = q;
        const got = await api.get(`/search${qs({ q: asked, limit: 12 })}`);
        if (asked !== q) return; // typed on meanwhile
        hits = got;
        hitsFor = asked;
        active = 0;
        open = true;
      } catch { hits = []; }
    }, 160);
  }

  function pick(h) {
    open = false;
    q = '';
    hits = [];
    switch (h.kind) {
      case 'bauteil': case 'variante': case 'bestellnr': go('parts', h.bauteil_id ?? h.id); break;
      case 'kanban': kanban = { open: true, variant: h.id, part: h.bauteil_id }; break;
      case 'reserve': reserve = { open: true, id: h.id }; break;
      case 'kiste': go('storage', h.id); break;
      case 'projekt': go('projects', h.id); break;
      case 'adresse': go('addresses', h.id); break;
      case 'gehaeuse': go('packages', h.id); break;
      case 'wissen': go('knowledge', h.id); break;
    }
  }

  async function onKey(e) {
    if (e.key === 'ArrowDown') { active = Math.min(active + 1, hits.length - 1); e.preventDefault(); }
    else if (e.key === 'ArrowUp') { active = Math.max(active - 1, 0); e.preventDefault(); }
    else if (e.key === 'Escape') { open = false; input.blur(); }
    else if (e.key === 'Enter') {
      clearTimeout(timer);
      // a scanner types the whole code and Enter at once: hits of an earlier
      // input must not be taken for it
      if (q.trim() && (hitsFor !== q || !hits.length)) {
        const asked = q;
        hits = await api.get(`/search${qs({ q: asked, limit: 12 })}`);
        hitsFor = asked;
        active = 0;
      }
      if (hits[active]) pick(hits[active]);
    }
  }
</script>

<div class="search">
  <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true"><path d="M10.5 17a6.5 6.5 0 1 0 0-13 6.5 6.5 0 0 0 0 13zM15.5 15.5 20 20" /></svg>
  <input
    bind:this={input}
    type="search"
    bind:value={q}
    oninput={onInput}
    onkeydown={onKey}
    onfocus={() => (open = hits.length > 0)}
    onblur={() => setTimeout(() => (open = false), 150)}
    placeholder={t('search.placeholder')}
    aria-label={t('search.placeholder')}
    autocomplete="off"
  />
  {#if open}
    <ul class="results" role="listbox">
      {#each hits as h, i}
        <li role="option" aria-selected={i === active}>
          <button class:active={i === active} onmousedown={() => pick(h)}>
            <span class="kind">{t(`search.kind.${h.kind}`)}</span>
            <span class="title">{h.title}</span>
            <span class="sub muted">{h.subtitle}</span>
          </button>
        </li>
      {:else}
        <li class="none muted">{t('search.none', { q })}</li>
      {/each}
    </ul>
  {/if}
</div>

<KanbanScan bind:open={kanban.open} variant={kanban.variant} part={kanban.part} />
<ReserveRefill bind:open={reserve.open} id={reserve.id} />

<style>
  .search { position: relative; flex: 1; max-width: 720px; display: flex; align-items: center; }
  svg { position: absolute; left: 10px; pointer-events: none; }
  svg path { fill: none; stroke: var(--ink-3); stroke-width: 1.8; stroke-linecap: round; }
  input { width: 100%; height: 38px; padding-left: 36px; background: var(--bench); border-color: transparent; }
  input:focus { background: #fff; }
  .results {
    position: absolute; top: 42px; left: 0; right: 0; z-index: 30;
    list-style: none; margin: 0; padding: var(--s1); background: #fff;
    border: 1px solid var(--line-2); border-radius: var(--r-m);
    box-shadow: 0 12px 32px rgba(15, 79, 70, 0.18);
    max-height: 60vh; overflow: auto;
  }
  .results button {
    width: 100%; display: grid; grid-template-columns: 88px 1fr; column-gap: var(--s3);
    text-align: left; padding: 6px var(--s3); border: 0; background: none; border-radius: var(--r-s); cursor: pointer;
  }
  .results button.active { background: var(--copper-tint); }
  .kind { grid-row: span 2; font-size: 0.8rem; color: var(--ink-3); padding-top: 2px; }
  .title { font-weight: 700; }
  .sub { font-size: 0.86rem; }
  .none { padding: var(--s3); }
</style>
