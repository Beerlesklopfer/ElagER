<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Reading view of a knowledge entry (wiki page). The server renders the Markdown to
  // safe HTML; in-app links (#/…) navigate the app – a wiki page opens in this window,
  // the pages read before it stay in the title bar as a way back – web links open a new tab.
  import Window from './Window.svelte';
  import DocLink from './DocLink.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { fail } from '../lib/toast.svelte.js';

  let { open = $bindable(false), onedit = null } = $props();
  let page = $state(null);
  // pages read before this one in the window: { id, title }
  let history = $state([]);
  let seq = 0;

  async function load(id) {
    const my = ++seq;
    try {
      const p = await api.get(`/knowledge/${id}/html`);
      if (my === seq) page = p;
    } catch (e) {
      fail(e);
      if (my === seq && !page) open = false;
    }
  }
  /** Shows entry `id`; from an open page the current one goes into the way back. */
  export function show(id) {
    if (open && page && page.id !== id) history = [...history, { id: page.id, title: page.bezeichnung }];
    else if (!open) { history = []; page = null; }
    open = true;
    load(id);
  }
  /** Loads the page shown again (after saving it or a page it links to). */
  export function refresh() {
    if (open && page) load(page.id);
  }
  /** The entry shown ({ id, bezeichnung, thema, … }), or null. */
  export function current() {
    return open ? page : null;
  }
  function back(i) {
    const h = history[i];
    history = history.slice(0, i);
    load(h.id);
  }
  const trail = $derived([
    ...history.map((h, i) => ({ label: h.title, onclick: () => back(i) })),
    { label: page?.bezeichnung ?? t('common.loading') },
  ]);
  // in-app addresses change the hash (the app follows), others open in a new tab
  function click(e) {
    const a = e.target.closest('a[href]');
    if (!a) return;
    const href = a.getAttribute('href') ?? '';
    if (/^(https?|mailto):/i.test(href)) {
      e.preventDefault();
      window.open(href, '_blank', 'noopener');
    }
  }
</script>

<Window bind:open {trail} width={760} name="knowledge-page" {actions}>
  {#if page}
    {#if page.thema || page.handbuch}
      <p class="meta muted small">
        {#if page.thema}<span>{page.thema.split('/').join(' › ')}</span>{/if}
        {#if page.handbuch}<DocLink href={page.handbuch} />{/if}
      </p>
    {/if}
    {#if page.html.trim()}
      <!-- rendered and sanitised on the server (no raw HTML, only safe link targets) -->
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <article class="wiki-text" onclick={click}>{@html page.html}</article>
    {:else}
      <p class="empty">{t('knowledge.empty_page')}</p>
    {/if}
  {:else}
    <p class="muted">{t('common.loading')}</p>
  {/if}
</Window>

{#snippet actions()}
  {#if onedit && page}<button class="btn" type="button" style="margin-right: auto" onclick={() => onedit(page)}>{t('common.edit')}</button>{/if}
  <button class="btn primary" type="button" onclick={() => (open = false)}>{t('common.close')}</button>
{/snippet}

<style>
  .meta { display: flex; gap: var(--s4); flex-wrap: wrap; margin: 0 0 var(--s3); }
</style>
