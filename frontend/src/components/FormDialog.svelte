<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Generic edit dialog driven by a field list.
  // A select field may carry `add: async () => id | null` (e.g. "new address"):
  // a "+" next to it creates the entry and selects it, and `preview: (value) => foto id`
  // (e.g. a package): a thumbnail of the chosen entry's picture next to it.
  import { tick, untrack } from 'svelte';
  import Modal from './Modal.svelte';
  import PathField from './PathField.svelte';
  import MarkdownField from './MarkdownField.svelte';
  import Photo from './Photo.svelte';
  import { storedPath, localPath } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  // `error`: message shown inside the dialog (toasts sit behind the modal backdrop).
  // A text field may carry `max` (column length, e.g. VARCHAR(50)): the input takes no more.
  // Type `markdown`: a text area with live preview (wiki text of the knowledge base).
  // `oninput(values)`: called with the current inputs whenever one changes while open
  let { open = $bindable(false), title, fields, values = {}, onsave, saveLabel, ondelete = null, error = null, extra = null, width = 560, oninput = null } = $props();
  // the window size is remembered per kind of form (same fields = same kind)
  const sizeName = $derived('form:' + fields.map((f) => f.key).join(','));
  // grid rows as the browser places the fields (two columns, wide ones alone); the row of the
  // first text area grows with the window
  const rowsTemplate = $derived.by(() => {
    const rows = [];
    let col = 0;
    let grow = false;
    for (const f of fields) {
      const area = f.type === 'textarea' || f.type === 'markdown';
      if (f.wide || area) {
        // a wide field starts a row of its own (the row of a lone narrow field already exists)
        const g = area && !grow;
        if (g) grow = true;
        rows.push(g ? 'minmax(auto, 1fr)' : 'auto');
        col = 0;
      } else {
        if (!col) rows.push('auto');
        col = (col + 1) % 2;
      }
    }
    return grow ? rows.join(' ') : null;
  });
  // several dialogs live on one page: the save button must name its own form
  const uid = $props.id();
  const formId = `form-dialog-${uid}`;
  let v = $state({});
  let busy = $state(false);
  let errorEl = $state(null);
  $effect(() => {
    if (error && errorEl) errorEl.scrollIntoView({ block: 'nearest' });
  });
  async function addEntry(f) {
    const id = await f.add();
    if (id === null || id === undefined) return;
    await tick(); // let the new option appear first
    // Only select it if it is a valid choice here (e.g. still has the supplier role).
    const now = fields.find((x) => x.key === f.key);
    if (now?.options?.some((o) => o.value === id)) v[f.key] = id;
  }
  // Date columns: shown as YYYY-MM-DD; EleLa's empty date (Delphi 1899-12-30) shows empty.
  const dateOf = (x) => { const d = typeof x === 'string' ? x.slice(0, 10) : ''; return d === '1899-12-30' ? '' : d; };
  $effect(() => {
    if (open) {
      const w = { ...values };
      // fields untracked: a lookup reload (e.g. a new address via "+") must not reset the inputs
      for (const f of untrack(() => fields)) if (f.type === 'date') w[f.key] = dateOf(values[f.key]);
      v = w;
    }
  });
  $effect(() => {
    if (!open || !oninput) return;
    const now = { ...v }; // reads every input: runs again when one changes
    untrack(() => oninput(now));
  });
  // Unchanged fields are not sent, so EleLa's stored values (NULL flags, -1 …) stay as they are.
  function unchanged(f, x) {
    const old = values[f.key];
    if (f.type === 'checkbox') return !!x === !!old;
    if (f.type === 'date') return (x ?? '') === dateOf(old);
    if (f.type === 'multi') return (picks(x).join(',') || null) === (picks(old).join(',') || null);
    if ((x === '' || x === undefined) && (old === null || old === undefined || old === '')) return true;
    return x === old;
  }
  // several choices in one text column, comma separated (e.g. a printer's label kinds)
  const picks = (x) => [...new Set(String(x ?? '').split(/[,; ]/).map((k) => k.trim().toLowerCase()).filter(Boolean))];
  function togglePick(f, value, on) {
    const now = picks(v[f.key]).filter((k) => k !== value);
    if (on) now.push(value);
    // in the order of the options
    v[f.key] = f.options.map((o) => o.value).filter((o) => now.includes(o)).join(',');
  }
  async function submit(e) {
    e?.preventDefault();
    busy = true;
    try {
      const out = {};
      for (const f of fields) {
        let x = v[f.key];
        if (f.type === 'number' || f.type === 'int') x = x === '' || x === undefined || x === null ? null : Number(x);
        if (f.type === 'int' && x !== null) x = Math.round(x);
        if (f.type === 'checkbox') x = x ? 1 : 0;
        if (f.type === 'date') x = x ? x : null;
        if (f.type === 'multi') x = picks(x).join(',') || null;
        if (f.type === 'select' && f.numeric) x = x === '' || x === undefined || x === null ? null : Number(x);
        // A new record (no id) also sends the values it was preset with (e.g. quantity 1);
        // a checkbox nobody preset or ticked is not sent and stays NULL as in EleLa.
        const preset = !('id' in values) && values[f.key] !== undefined && values[f.key] !== null && values[f.key] !== '';
        if (f.always || preset || !unchanged(f, x)) out[f.key] = x;
      }
      await onsave(out);
      open = false;
    } catch {
      // onsave has already reported the error (toast or `error`); the dialog stays open.
    } finally { busy = false; }
  }
</script>

<Modal bind:open {title} {width} name={sizeName} fill>
  <form class="grid" onsubmit={submit} id={formId} style:grid-template-rows={rowsTemplate}>
    {#each fields as f}
      {#if f.type === 'checkbox'}
        <label class="check" class:wide={f.wide}><input type="checkbox" bind:checked={v[f.key]} disabled={f.disabled} /> {f.label}</label>
      {:else if f.type === 'multi'}
        <fieldset class="field multi" class:wide={f.wide}>
          <legend>{f.label}</legend>
          <span class="picks">
            {#each f.options as o}<label class="check"><input type="checkbox" checked={picks(v[f.key]).includes(o.value)} onchange={(e) => togglePick(f, o.value, e.currentTarget.checked)} /> {o.label}</label>{/each}
          </span>
          {#if picks(v[f.key]).some((k) => !f.options.some((o) => o.value === k))}<small class="hint bad">{t('common.unknown')}: {picks(v[f.key]).filter((k) => !f.options.some((o) => o.value === k)).join(', ')}</small>{/if}
          {#if f.hint}<small class="hint">{f.hint}</small>{/if}
        </fieldset>
      {:else if f.type === 'markdown'}
        <!-- no <label> around it: a click into the preview would jump into the text -->
        <div class="field wide growing">
          <label for={`${formId}-${f.key}`}>{f.label}</label>
          <MarkdownField id={`${formId}-${f.key}`} bind:value={v[f.key]} maxlength={f.max} />
        </div>
      {:else if f.type === 'dir' || f.type === 'file'}
        <!-- no <label> around it: the chooser dialog inside would forward clicks to the input -->
        <div class="field" class:wide={f.wide}>
          <label for={`${formId}-${f.key}`}>{f.label}</label>
          <PathField id={`${formId}-${f.key}`} mode={f.type} ext={f.ext ?? ''} bind:value={v[f.key]} toServer={localPath} fromServer={storedPath} />
          {#if f.hint}<small class="hint">{f.hint}</small>{/if}
        </div>
      {:else}
        <label class="field" class:wide={f.wide || f.type === 'textarea'} class:growing={f.type === 'textarea'}>
          {f.label}
          {#if f.type === 'textarea'}
            <textarea class="grow" rows="4" bind:value={v[f.key]} maxlength={f.max}></textarea>
          {:else if f.type === 'select'}
            <span class="pick">
              <select bind:value={v[f.key]} required={f.required}>
                <!-- a required choice starts empty: the browser asks for it instead of saving the first entry unseen -->
                {#if f.required}<option value={null} disabled>{t('common.choose')}</option>{:else}<option value={null}>—</option>{/if}
                {#each f.options as o}<option value={o.value}>{o.label}</option>{/each}
              </select>
              {#if f.preview}<Photo id={f.preview(v[f.key])} size={34} preview={260} alt={f.options.find((o) => o.value === v[f.key])?.label ?? ''} />{/if}
              {#if f.add}<button class="btn small" type="button" title={f.addLabel} aria-label={f.addLabel} onclick={() => addEntry(f)}>+</button>{/if}
            </span>
          {:else if f.type === 'number'}
            <input type="number" step="any" bind:value={v[f.key]} />
          {:else if f.type === 'date'}
            <input type="date" bind:value={v[f.key]} />
          {:else if f.type === 'int'}
            <input type="number" step="1" bind:value={v[f.key]} />
          {:else if f.suggest}
            <input type="text" bind:value={v[f.key]} required={f.required} maxlength={f.max} list={`${formId}-${f.key}-list`} />
            <datalist id={`${formId}-${f.key}-list`}>{#each f.suggest as o}<option value={o}></option>{/each}</datalist>
          {:else}
            <input type="text" bind:value={v[f.key]} required={f.required} maxlength={f.max} />
          {/if}
          {#if f.hint}<small class="hint">{f.hint}</small>{/if}
        </label>
      {/if}
    {/each}
  </form>
  {#if extra}{@render extra()}{/if}
  {#if error}<p class="error" role="alert" bind:this={errorEl}>{error}</p>{/if}
  {#snippet actions()}
    {#if ondelete}<button class="btn quiet danger" type="button" style="margin-right: auto" onclick={ondelete}>{t('common.delete')}</button>{/if}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={formId} disabled={busy}>{saveLabel ?? t('common.save')}</button>
  {/snippet}
</Modal>

<style>
  .grid { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s3); align-content: start; }
  /* the text field takes the room of a window made taller */
  label.growing, div.growing { display: grid; grid-template-rows: auto minmax(0, 1fr) auto; }
  textarea.grow { height: 100%; min-height: 5.5em; }
  .wide { grid-column: 1 / -1; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .error { margin: 0; padding: var(--s2) var(--s3); border-left: 3px solid var(--red); color: var(--red); background: rgba(23, 32, 30, 0.04); border-radius: var(--r-s); }
  .pick { display: flex; gap: var(--s2); align-items: center; }
  .pick select { flex: 1; min-width: 0; font-size: 0.95rem; color: var(--ink); }
  div.field { display: grid; gap: 2px; font-size: 0.86rem; color: var(--ink-2); }
  div.field :global(input) { font-size: 0.95rem; color: var(--ink); }
  fieldset.multi { border: 0; padding: 0; margin: 0; display: grid; gap: 2px; font-size: 0.86rem; color: var(--ink-2); }
  fieldset.multi legend { padding: 0; }
  .picks { display: flex; flex-wrap: wrap; column-gap: var(--s3); }
  .picks .check { height: auto; color: var(--ink); }
  .check { display: flex; align-items: center; gap: var(--s2); align-self: end; height: 34px; }
</style>
