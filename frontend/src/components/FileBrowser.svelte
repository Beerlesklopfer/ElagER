<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Browses a folder EleLa references (project folder): one level at a time, or a
  // flat, recursive list filtered by kind (PDF, KiCad, Gerber …). Files open in a
  // new tab (PDF, images) or download; folders can be downloaded as ZIP.
  import { api, qs, fileUrl } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { app } from '../lib/app.svelte.js';
  import DocLink from './DocLink.svelte';
  import CadViewer from './CadViewer.svelte';
  import { fail, toast } from '../lib/toast.svelte.js';

  let { root } = $props();

  const kinds = ['all', 'pdf', 'kicad', 'gerber', 'image', 'cad', 'doc'];
  let kind = $state('all');
  let stack = $state([]); // visited sub-folder paths below root
  let listing = $state(null);
  let found = $state(null);
  let error = $state('');
  let loading = $state(false);
  let viewing = $state(null); // path of the CAD file shown in the 3D viewer
  // CAD files the viewer shows (directly, or through a mesh of the same name)
  const isSc = (name) => /\.sc$/i.test(name);
  async function openSolidCraft(path) {
    try { const r = await api.post('/open-solidcraft', { path }); toast(t('cadview.sc_opened', { file: r.opened })); } catch (e) { fail(e); }
  }
  const viewable = (name) => /\.(glb|stl|obj|sc|step|stp|fcstd|f3d)$/i.test(name);
  // `.obj` may as well be a compiler object file: its name stays a link, the 3D button views it
  const viewByName = (name) => viewable(name) && !/\.obj$/i.test(name);

  const cwd = $derived(stack.length ? stack[stack.length - 1] : root);

  $effect(() => { root; stack = []; kind = 'all'; });
  let req = 0; // answers to older requests are dropped
  let foundFor = null; // the recursive list is fetched once per root; kinds filter locally
  $effect(() => { root; found = null; foundFor = null; });
  $effect(() => {
    if (!root || !app.info?.files_enabled) return;
    const k = kind, path = k === 'all' ? cwd : root;
    if (k !== 'all' && foundFor === root && found) return;
    const n = ++req;
    loading = true; error = '';
    api.get(`/files${qs({ path, find: k !== 'all' })}`)
      .then((r) => { if (n !== req) return; if (k === 'all') listing = r; else { found = r; foundFor = root; } })
      .catch((e) => { if (n !== req) return; error = e.message; listing = null; found = null; })
      .finally(() => { if (n === req) loading = false; });
  });

  const shown = $derived(found ? found.entries.filter((e) => kind === 'all' || e.kind === kind) : []);
  // Gerber files usually sit together in one folder: offer each such folder as ZIP.
  const gerberDirs = $derived(kind === 'gerber'
    ? [...new Set(shown.map((e) => e.path.slice(0, Math.max(e.path.lastIndexOf('/'), e.path.lastIndexOf('\\')))))]
    : []);

  function size(n) {
    if (n == null) return '';
    if (n < 1024) return `${n} B`;
    if (n < 1048576) return `${(n / 1024).toFixed(0)} KB`;
    return `${(n / 1048576).toFixed(1)} MB`;
  }
  const label = (k) => t(`files.kind.${k}`);
  const dirName = (p) => p.split(/[\\/]/).filter(Boolean).pop();
</script>

{#if !root}
  <p class="empty">{t('files.no_folder')}</p>
{:else if !app.info?.files_enabled}
  <div class="hint">
    <p>{t('files.disabled')}</p>
    <DocLink href={root} />
  </div>
{:else}
  <div class="bar">
    <div class="seg" role="tablist" aria-label={t('files.kinds')}>
      {#each kinds as k}
        <button role="tab" aria-selected={kind === k} class:on={kind === k} onclick={() => (kind = k)}>{label(k)}</button>
      {/each}
    </div>
    <span class="grow"></span>
    {#if kind === 'all'}
      <a class="btn small" href={fileUrl(cwd, true)} download>{t('files.zip_folder')}</a>
    {/if}
  </div>

  {#if error}
    <p class="empty">{error}</p>
  {:else if kind === 'all' && listing}
    <nav class="crumbs small" aria-label={t('files.path')}>
      <button class="link" onclick={() => (stack = [])}>{dirName(root)}</button>
      {#each stack as p, i}
        / <button class="link" onclick={() => (stack = stack.slice(0, i + 1))}>{dirName(p)}</button>
      {/each}
    </nav>
    <table class="data">
      <thead><tr><th>{t('common.name')}</th><th>{t('files.kind')}</th><th class="num">{t('files.size')}</th><th>{t('files.modified')}</th><th></th></tr></thead>
      <tbody>
        {#each listing.entries as e (e.path)}
          <tr>
            <td>
              {#if e.is_dir}
                <button class="link dir" onclick={() => (stack = [...stack, e.path])}>📁 {e.name}</button>
              {:else}
                {#if viewByName(e.name)}
                  <button class="link" onclick={() => (viewing = e.path)}>{e.name}</button>
                {:else}
                  <a href={fileUrl(e.path)} target="_blank" rel="noopener">{e.name}</a>
                {/if}
              {/if}
            </td>
            <td><span class="kind k-{e.kind}">{label(e.kind)}</span></td>
            <td class="num mono">{size(e.size)}</td>
            <td class="muted small">{e.modified ?? ''}</td>
            <td class="num">
              {#if e.is_dir}<a class="btn small quiet" href={fileUrl(e.path, true)} download>ZIP</a>
              {:else if viewable(e.name)}
                {#if isSc(e.name) && app.info?.local}<button class="btn small quiet" onclick={() => openSolidCraft(e.path)}>SolidCraft</button>{/if}
                <button class="btn small quiet" onclick={() => (viewing = e.path)}>{t('files.view3d')}</button>{/if}
            </td>
          </tr>
        {:else}
          <tr><td colspan="5" class="empty">{t('files.empty')}</td></tr>
        {/each}
      </tbody>
    </table>
  {:else if kind !== 'all' && found}
    {#if gerberDirs.length}
      <div class="row wrap">
        {#each gerberDirs as g}
          <a class="btn small primary" href={fileUrl(g, true)} download>{t('files.gerber_zip', { name: dirName(g) })}</a>
        {/each}
      </div>
    {/if}
    <table class="data">
      <thead><tr><th>{t('files.file')}</th><th class="num">{t('files.size')}</th><th>{t('files.modified')}</th><th></th></tr></thead>
      <tbody>
        {#each shown as e (e.path)}
          <tr>
            <td>
              {#if viewable(e.name)}
                <button class="link" onclick={() => (viewing = e.path)}>{e.rel}</button>
              {:else}
                <a href={fileUrl(e.path)} target="_blank" rel="noopener">{e.rel}</a>
              {/if}
            </td>
            <td class="num mono">{size(e.size)}</td>
            <td class="muted small">{e.modified ?? ''}</td>
            <td class="num">{#if viewable(e.name)}<button class="btn small quiet" onclick={() => (viewing = e.path)}>{t('files.view3d')}</button>{/if}</td>
          </tr>
        {:else}
          <tr><td colspan="4" class="empty">{t('files.none_of_kind', { kind: label(kind) })}</td></tr>
        {/each}
      </tbody>
    </table>
  {:else if loading}
    <p class="muted">…</p>
  {/if}
  <CadViewer bind:path={viewing} />
{/if}

<style>
  .bar { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 4px 10px; cursor: pointer; color: var(--ink-2); }
  .seg button + button { border-left: 1px solid var(--line-2); }
  .seg button.on { background: var(--mask); color: #fff; }
  .crumbs { color: var(--ink-2); }
  .link { border: 0; background: none; padding: 0; color: var(--copper); cursor: pointer; font: inherit; }
  .link:hover { text-decoration: underline; }
  .dir { font-weight: 600; }
  .kind { font-size: 0.8rem; color: var(--ink-2); }
  .k-kicad, .k-gerber { color: var(--copper); font-weight: 600; }
  .k-pdf { color: var(--red); font-weight: 600; }
  .hint { display: grid; gap: var(--s2); color: var(--ink-2); }
  .wrap { flex-wrap: wrap; gap: var(--s2); }
</style>
