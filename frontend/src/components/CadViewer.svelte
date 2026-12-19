<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Dialog for a CAD file in the file overview: the 3D model and, for a SolidCraft
  // design, its thumbnail, features and components. Needs no CAD program.
  import { app } from '../lib/app.svelte.js';
  import { api, qs, fileUrl } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import Modal from './Modal.svelte';
  import Model3D from './Model3D.svelte';
  import { fail, toast } from '../lib/toast.svelte.js';

  let { path = $bindable(null) } = $props();

  let open = $state(false);
  let info = $state(null);
  let infoError = $state('');
  let tab = $state('3d');

  const name = $derived(path ? path.split(/[\\/]/).pop() : '');
  const isSc = $derived(/\.sc$/i.test(name));
  // SolidCraft opens its designs and STEP files (when ElagER runs on this computer)
  const scOpens = $derived(!!app.info?.local && /\.(sc|step|stp)$/i.test(name));

  async function openSolidCraft() {
    try { const r = await api.post('/open-solidcraft', { path }); toast(t('cadview.sc_opened', { file: r.opened })); } catch (e) { fail(e); }
  }

  $effect(() => {
    open = !!path;
    info = null; infoError = ''; tab = '3d';
    const p = path;
    if (!p || !/\.sc$/i.test(p)) return;
    api.get(`/files/sc${qs({ path: p })}`)
      .then((r) => { if (p === path) info = r; })
      .catch((e) => { if (p === path) infoError = e.message; });
  });
  $effect(() => { if (!open) path = null; });

  const thumbUrl = (p) => fileUrl(p).replace('/api/files?', '/api/files/sc/thumb?');
</script>

<Modal title={name} bind:open width={1000} name="cad">
  {#if path}
    {#if isSc}
      <div class="seg" role="tablist">
        <button role="tab" aria-selected={tab === '3d'} class:on={tab === '3d'} onclick={() => (tab = '3d')}>{t('cadview.model')}</button>
        <button role="tab" aria-selected={tab === 'info'} class:on={tab === 'info'} onclick={() => (tab = 'info')}>{t('cadview.design')}</button>
      </div>
    {/if}
    <!-- the model stays loaded while the design tab is shown -->
    <div class:gone={tab !== '3d'}><Model3D {path} /></div>
    {#if tab !== '3d' && infoError}
      <p class="empty">{infoError}</p>
    {:else if tab !== '3d' && info}
      <div class="design">
        {#if info.thumbnail}<img src={thumbUrl(path)} alt={t('cadview.thumbnail')} />{/if}
        <div>
          <p class="muted small">
            {#if info.app}{t('cadview.made_with', { app: info.app })} · {/if}
            {#if info.mesh}{t('cadview.mesh', { file: info.mesh })}{:else}{t('cadview.no_mesh')}{/if}
          </p>
          {#if info.components.length}
            <h3>{t('cadview.components')}</h3>
            <p>{info.components.join(', ')}</p>
          {/if}
          <h3>{t('cadview.features', { n: info.features.length })}</h3>
          <ol class="features">
            {#each info.features as f}
              <li class:off={f.suppressed}>{f.name} <span class="muted small">{f.type}</span></li>
            {/each}
          </ol>
        </div>
      </div>
    {:else}
      <p class="muted">…</p>
    {/if}
    <div class="row">
      <span class="grow"></span>
      {#if scOpens}<button class="btn small primary" onclick={openSolidCraft}>{t('cadview.open_sc')}</button>{/if}
      <a class="btn small" href={fileUrl(path)} download>{t('cadview.download')}</a>
    </div>
  {/if}
</Modal>

<style>
  .gone { display: none; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; justify-self: start; }
  .seg button { border: 0; background: var(--silk); padding: 4px 10px; cursor: pointer; color: var(--ink-2); }
  .seg button + button { border-left: 1px solid var(--line-2); }
  .seg button.on { background: var(--mask); color: #fff; }
  .design { display: grid; grid-template-columns: minmax(0, 420px) 1fr; gap: var(--s4); align-items: start; }
  .design img { width: 100%; border: 1px solid var(--line-2); border-radius: var(--r-m); background: #fff; }
  .features { margin: 0; padding-left: 1.6em; max-height: 50vh; overflow: auto; }
  .features .off { text-decoration: line-through; color: var(--ink-2); }
  h3 { margin: var(--s3) 0 var(--s1); font-size: 1rem; }
  @media (max-width: 720px) { .design { grid-template-columns: 1fr; } }
</style>
