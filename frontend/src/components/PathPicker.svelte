<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Chooses a folder or file on the machine ElagER runs on. Browsers cannot
  // hand out absolute paths, so the server lists its own directories.
  import Modal from './Modal.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';

  // mode: 'dir' | 'file'; ext: comma-separated extensions for files ('' = all)
  let { open = $bindable(false), mode = 'dir', ext = '', start = '', onpick } = $props();

  let listing = $state(null);
  let error = $state('');
  let typed = $state('');
  let req = 0;

  // fallback: a start value that is no folder here (URL, EleLa placeholder, gone)
  // opens the default folder instead of an empty dialog
  function load(path, fallback = false) {
    const n = ++req;
    error = '';
    api.get(`/fs${qs({ path, files: mode === 'file', ext })}`)
      .then((r) => { if (n === req) { listing = r; typed = r.path; } })
      .catch((e) => {
        if (n !== req) return;
        const parent = path.replace(/[\\/][^\\/]*[\\/]?$/, '');
        if (fallback && parent && parent !== path) load(parent, true);
        else if (fallback && path) load('');
        else error = e.message;
      });
  }

  $effect(() => { if (open) load(start, true); });

  function pick(path) {
    onpick?.(path);
    open = false;
  }
  function choose(e) {
    if (e.dir) load(e.path);
    else pick(e.path);
  }
</script>

<Modal bind:open title={t(mode === 'dir' ? 'picker.title_dir' : 'picker.title_file')} width={680} name="path-picker">
  <!-- no <form> and only type="button": the chooser may sit inside another form (FormDialog) -->
  <div class="row">
    <input type="text" class="mono grow" bind:value={typed} spellcheck="false" aria-label={t('picker.path')}
      onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); load(typed); } }} />
    <button class="btn small" type="button" onclick={() => load(typed)}>{t('picker.go')}</button>
  </div>
  <div class="cols">
    <nav class="places" aria-label={t('picker.places')}>
      {#each listing?.places ?? [] as p}
        <button type="button" class="btn quiet small mono" onclick={() => load(p.path)} title={p.path}>{p.name}</button>
      {/each}
    </nav>
    <ul class="list" role="listbox" aria-label={listing?.path ?? ''}>
      {#if listing?.parent}
        <li><button type="button" class="entry" onclick={() => load(listing.parent)}><span class="ico" aria-hidden="true">↰</span>..</button></li>
      {/if}
      {#each listing?.entries ?? [] as e (e.path)}
        <li>
          <button type="button" class="entry" class:file={!e.dir} ondblclick={() => mode === 'dir' && e.dir && pick(e.path)} onclick={() => choose(e)}>
            <span class="ico" aria-hidden="true">{e.dir ? '▸' : '·'}</span>{e.name}
          </button>
        </li>
      {:else}
        {#if listing}<li class="none">{t(mode === 'dir' ? 'picker.no_dirs' : 'picker.no_files')}</li>{/if}
      {/each}
    </ul>
  </div>
  {#if error}<p class="err">{error}</p>{/if}
  {#snippet actions()}
    <button type="button" class="btn" onclick={() => (open = false)}>{t('common.cancel')}</button>
    {#if mode === 'dir'}
      <button type="button" class="btn primary" disabled={!listing} onclick={() => pick(listing.path)}>{t('picker.use_dir')}</button>
    {/if}
  {/snippet}
</Modal>

<style>
  .cols { display: grid; grid-template-columns: 9rem 1fr; gap: var(--s3); min-height: 18rem; }
  .places { display: grid; align-content: start; gap: 2px; border-right: 1px solid var(--line); padding-right: var(--s2); }
  .places button { justify-content: flex-start; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .list { list-style: none; margin: 0; padding: 0; max-height: 22rem; overflow: auto; border: 1px solid var(--line); border-radius: var(--r-s); background: #fff; }
  .entry { display: flex; gap: var(--s2); width: 100%; text-align: left; border: 0; background: none; padding: 5px var(--s3); cursor: pointer; font: inherit; color: var(--ink); }
  .entry:hover, .entry:focus-visible { background: var(--copper-tint); }
  .entry.file { color: var(--ink-2); }
  .ico { width: 1em; color: var(--ink-3); }
  .none { padding: var(--s3); color: var(--ink-3); }
  .err { color: var(--red); margin: 0; }
  @media (max-width: 560px) { .cols { grid-template-columns: 1fr; } .places { border-right: 0; display: flex; flex-wrap: wrap; } }
</style>
