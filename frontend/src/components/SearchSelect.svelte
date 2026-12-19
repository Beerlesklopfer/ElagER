<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!--
  A select with a search field: type to filter the options (every word must
  occur in label or hint, case and accents ignored), arrow keys move, Enter
  takes, Escape closes. `empty` adds a first entry for "no value" (value null).
  The list is part of the normal flow, so a dialog never clips it.
-->
<script>
  import { t } from '../lib/i18n.svelte.js';

  /** @type {{ value?: any, options?: {value:any,label:string,hint?:string}[], empty?: string|null, placeholder?: string, disabled?: boolean, onchange?: (v:any)=>void, id?: string }} */
  let { value = $bindable(null), options = [], empty = null, placeholder = '', disabled = false, onchange = undefined, id = undefined } = $props();

  let open = $state(false);
  let query = $state('');
  let active = $state(0);
  let root;
  let input;
  // ids for aria-controls / aria-activedescendant
  const listId = `ss-${Math.random().toString(36).slice(2, 9)}`;

  const fold = (s) => String(s ?? '').normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase();
  const selected = $derived(options.find((o) => o.value === value) ?? null);
  const shown = $derived(selected ? selected.label : value == null && empty ? empty : '');

  const list = $derived.by(() => {
    const words = fold(query).split(/\s+/).filter(Boolean);
    const hits = options.filter((o) => {
      const hay = fold(`${o.label} ${o.hint ?? ''}`);
      return words.every((w) => hay.includes(w));
    });
    return empty && !words.length ? [{ value: null, label: empty }, ...hits] : hits;
  });

  function show() {
    if (disabled) return;
    open = true;
    query = '';
    const i = list.findIndex((o) => o.value === value);
    active = i < 0 ? 0 : i;
  }
  // focus stays in the field, so keyboard users go on with Tab
  function take(o) {
    value = o.value;
    open = false;
    query = '';
    onchange?.(o.value);
  }
  function key(e) {
    if (!open && (e.key === 'ArrowDown' || e.key === 'Enter')) { e.preventDefault(); show(); return; }
    if (!open) return;
    if (e.key === 'ArrowDown') { e.preventDefault(); active = Math.min(active + 1, list.length - 1); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); active = Math.max(active - 1, 0); }
    else if (e.key === 'Enter') { e.preventDefault(); if (list[active]) take(list[active]); }
    else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); open = false; query = ''; }
    else if (e.key === 'Tab') { open = false; query = ''; }
  }
  function outside(e) {
    if (open && root && !root.contains(e.target)) { open = false; query = ''; }
  }
  $effect(() => { query; active = 0; });
</script>

<svelte:window onpointerdown={outside} />

<div class="ss" bind:this={root}>
  <input
    {id}
    bind:this={input}
    type="text"
    role="combobox"
    aria-expanded={open}
    aria-autocomplete="list"
    aria-controls={open ? listId : undefined}
    aria-activedescendant={open && list[active] ? `${listId}-${active}` : undefined}
    autocomplete="off"
    {disabled}
    placeholder={open ? (shown || placeholder || t('common.filter')) : placeholder}
    value={open ? query : shown}
    oninput={(e) => { query = e.currentTarget.value; open = true; }}
    onfocus={() => input?.select()}
    onclick={() => { if (!open) show(); }}
    onkeydown={key}
  />
  {#if open}
    <ul class="list" role="listbox" id={listId}>
      {#each list as o, i (o.value ?? '∅')}
        <!-- pointerdown keeps the focus in the field; taking on click (not pointerdown)
             leaves the item in the DOM, so the enclosing <label> sees no click of its own -->
        <li
          id="{listId}-{i}"
          role="option"
          aria-selected={o.value === value}
          class:active={i === active}
          class:sel={o.value === value}
          onpointerdown={(e) => e.preventDefault()}
          onclick={(e) => { e.preventDefault(); e.stopPropagation(); take(o); }}
          onpointerenter={() => (active = i)}
        >
          <span>{o.label}</span>{#if o.hint}<small>{o.hint}</small>{/if}
        </li>
      {:else}
        <li class="none">—</li>
      {/each}
    </ul>
  {/if}
</div>

<style>
  .ss { display: flex; flex-direction: column; }
  .ss input { width: 100%; font-size: 0.95rem; color: var(--ink); }
  .list {
    list-style: none; margin: 2px 0 0; padding: 2px 0; max-height: 14rem; overflow-y: auto;
    border: 1px solid var(--line-2); border-radius: var(--r-s); background: #fff; font-size: 0.95rem; color: var(--ink);
  }
  .list li { display: flex; justify-content: space-between; gap: 1em; padding: 3px 8px; cursor: pointer; }
  .list li small { opacity: 0.65; white-space: nowrap; }
  .list li.active { background: var(--copper-tint); }
  .list li.sel { font-weight: 600; }
  .list li.none { cursor: default; opacity: 0.6; }
</style>
