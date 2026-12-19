<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Text field for a path with a chooser button (rule: every directory field gets one).
  // multi: several directories separated by ';', one row each.
  import PathPicker from './PathPicker.svelte';
  import { t } from '../lib/i18n.svelte.js';

  // toServer: stored value → path to open the chooser at; fromServer: chosen path → stored value (both may be async)
  // placeholder: a default path (also where the chooser starts); label: a name shown in the
  // empty field and read by screen readers instead (not a path). buttonClass: the chooser button
  let { value = $bindable(), mode = 'dir', ext = '', multi = false, disabled = false, placeholder = '', id,
    label: fieldLabel = '', buttonClass = 'btn small',
    toServer = (v) => v, fromServer = (p) => p } = $props();

  let open = $state(false);
  let target = $state(-1); // row the chooser writes to (-1 = new row / single field)

  const rows = $derived(multi ? (value ?? '').split(';').map((s) => s.trim()).filter(Boolean) : []);
  const setRows = (r) => (value = r.join(';'));

  let start = $state('');
  let openSeq = 0;
  async function openPicker(i) {
    const n = ++openSeq;
    // toServer may be async (a stored ($H)\… path is resolved by the server)
    const s = await toServer(multi ? (rows[i] ?? rows[rows.length - 1] ?? '') : (value || placeholder));
    if (n !== openSeq) return; // a later click won
    target = i;
    start = s;
    open = true;
  }
  let seq = 0;
  async function picked(server) {
    const n = ++seq;
    // the row by its value: rows may change while fromServer runs
    const old = target < 0 ? null : rows[target];
    const p = await fromServer(server);
    if (n !== seq) return; // a later pick won
    if (!multi) value = p;
    else if (old === null || !rows.includes(old)) setRows([...rows, p]);
    else setRows(rows.map((r) => (r === old ? p : r)));
  }
  const label = t(mode === 'dir' ? 'picker.choose_dir' : 'picker.choose_file');
</script>

{#if multi}
  <div class="multi">
    {#each rows as r, i (i + r)}
      <div class="row">
        <input type="text" class="mono grow" value={r} {disabled} spellcheck="false" aria-label={fieldLabel ? `${fieldLabel} ${i + 1}` : null}
          onchange={(e) => setRows(rows.map((x, j) => (j === i ? e.currentTarget.value.trim() : x)).filter(Boolean))} />
        <button type="button" class={buttonClass} {disabled} onclick={() => openPicker(i)} title={label} aria-label={label}>…</button>
        <button type="button" class="btn small quiet" {disabled} onclick={() => setRows(rows.filter((_, j) => j !== i))} aria-label={t('common.delete')}>✕</button>
      </div>
    {/each}
    <div><button type="button" class="btn small" {disabled} onclick={() => openPicker(-1)}>{t('picker.add_dir')}</button></div>
  </div>
{:else}
  <div class="row">
    <input {id} type="text" class="mono grow" bind:value {disabled} placeholder={placeholder || fieldLabel} aria-label={fieldLabel || null} spellcheck="false" />
    <button type="button" class={buttonClass} {disabled} onclick={() => openPicker(-1)} title={label} aria-label={label}>…</button>
  </div>
{/if}

{#if open}
  <PathPicker bind:open {mode} {ext} {start} onpick={picked} />
{/if}

<style>
  .multi { display: grid; gap: var(--s1); }
  input { width: 100%; }
</style>
