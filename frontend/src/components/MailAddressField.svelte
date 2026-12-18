<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!--
  To/Cc/Bcc field of the mail app: addresses separated by commas; the entry
  being typed is completed from ElageR's addresses and their e-mail list
  (/api/mail/contacts). Arrow keys move, Enter or Tab takes, Escape closes.
-->
<script>
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { lastEntry, takeAddress, formatAddress } from '../lib/mail.js';

  let { value = $bindable(''), label, id, oninput = undefined } = $props();

  let hits = $state([]);
  let active = $state(0);
  let timer;
  let req = 0;
  const listId = `mf-${Math.random().toString(36).slice(2, 9)}`;

  function lookup() {
    clearTimeout(timer);
    const { token } = lastEntry(value);
    if (token.length < 2 || token.includes('<')) { hits = []; return; }
    timer = setTimeout(async () => {
      const k = ++req;
      try {
        const r = await api.get(`/mail/contacts${qs({ q: token })}`);
        if (k === req) { hits = r; active = 0; }
      } catch { if (k === req) hits = []; }
    }, 200);
  }

  function take(h) {
    value = takeAddress(value, formatAddress(h.name, h.email));
    hits = [];
    oninput?.();
  }

  function key(e) {
    if (!hits.length) return;
    if (e.key === 'ArrowDown') { e.preventDefault(); active = Math.min(active + 1, hits.length - 1); }
    else if (e.key === 'ArrowUp') { e.preventDefault(); active = Math.max(active - 1, 0); }
    else if (e.key === 'Enter' || (e.key === 'Tab' && !e.shiftKey)) { e.preventDefault(); take(hits[active]); }
    else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); hits = []; }
  }
</script>

<div class="field">
  <label for={id}>{label}</label>
  <div class="wrap">
    <input
      {id}
      type="text"
      autocomplete="off"
      spellcheck="false"
      bind:value
      oninput={() => { lookup(); oninput?.(); }}
      onkeydown={key}
      onblur={() => setTimeout(() => (hits = []), 150)}
      role="combobox"
      aria-expanded={hits.length > 0}
      aria-controls={listId}
      aria-autocomplete="list"
      aria-activedescendant={hits.length ? `${listId}-${active}` : undefined}
      placeholder={t('mail.addresses_hint')}
    />
    {#if hits.length}
      <ul class="hits" id={listId} role="listbox">
        {#each hits as h, i (h.email)}
          <li id={`${listId}-${i}`} role="option" aria-selected={i === active} class:on={i === active}>
            <button type="button" tabindex="-1" onmousedown={(e) => { e.preventDefault(); take(h); }}>
              <strong>{h.name || h.email}</strong> <span class="muted small">{h.email}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
</div>

<style>
  .field { display: grid; grid-template-columns: 5.5em 1fr; align-items: center; gap: var(--s2); }
  label { color: var(--ink-2); text-align: right; }
  .wrap { position: relative; }
  input { width: 100%; height: 32px; padding: 0 var(--s2); border: 1px solid var(--line-2); border-radius: var(--r-s); background: #fff; }
  .hits { position: absolute; z-index: 5; left: 0; right: 0; top: 100%; margin: 2px 0 0; padding: 2px; list-style: none; background: #fff; border: 1px solid var(--line-2); border-radius: var(--r-s); box-shadow: 0 6px 18px rgba(0, 0, 0, 0.12); max-height: 260px; overflow: auto; }
  .hits button { display: block; width: 100%; text-align: left; border: 0; background: none; padding: 4px var(--s2); cursor: pointer; border-radius: var(--r-s); }
  .hits li.on button, .hits button:hover { background: var(--copper-tint); }
</style>
