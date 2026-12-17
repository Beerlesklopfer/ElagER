<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // WebDAV address of a project folder (/dav/…), so KiCad on the user's PC can open
  // and save the project on the server: one form per operating system, to copy.
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import { copyText } from '../lib/clipboard.js';
  // fixed: an address given by the server (the read-only view of a variant), not looked up
  let { path, fixed = null } = $props();
  let dav = $state(null);
  let writable = $state(false);
  let open = $state(false);

  $effect(() => {
    const p = path;
    dav = null;
    writable = false;
    if (fixed) { dav = fixed; return; }
    if (!p) return;
    api.get(`/files/dav${qs({ path: p })}`).then((r) => { if (p === path) { dav = r.path; writable = !!r.writable; } }).catch(() => {});
  });

  const https = location.protocol === 'https:';
  const local = /^(localhost|127\.|\[::1\])/.test(location.hostname);
  const addresses = $derived.by(() => {
    if (!dav) return [];
    const segs = dav.split('/').filter(Boolean).map((s) => decodeURIComponent(s));
    const port = location.port ? `@${location.port}` : '';
    return [
      { os: 'Linux', addr: `${https ? 'davs' : 'dav'}://${location.host}${dav}` },
      { os: 'Windows', addr: `\\\\${location.hostname}${https ? '@SSL' : ''}${port}\\${segs.join('\\')}` },
      { os: 'macOS', addr: `${location.origin}${dav}` },
    ];
  });
  async function copy(a) {
    try { await copyText(a); toast(t('ai.copied')); } catch { fail(new Error(t('common.copy_failed'))); }
  }
</script>

{#if dav}
  <div class="dav">
    <button class="btn small quiet" onclick={() => (open = !open)} aria-expanded={open}>{t('dav.title')}</button>
    {#if open}
      <div class="box">
        {#each addresses as a (a.os)}
          <div class="line">
            <span class="os small">{a.os}</span>
            <code class="mono small">{a.addr}</code>
            <button class="btn small quiet" onclick={() => copy(a.addr)}>{t('dav.copy')}</button>
          </div>
        {/each}
        <p class="muted small">{t('dav.hint')}</p>
        {#if !writable}<p class="warn small">{t('dav.readonly')}</p>{/if}
        {#if !https && !local}<p class="warn small">{t('dav.https_needed')}</p>{/if}
      </div>
    {/if}
  </div>
{/if}

<style>
  .dav { margin: var(--s2) 0; }
  .box { margin-top: var(--s2); padding: var(--s2) var(--s3); border: 1px solid var(--line); border-radius: 6px; background: var(--silk); }
  .line { display: flex; align-items: center; gap: var(--s2); flex-wrap: wrap; margin-bottom: var(--s1); }
  .os { min-width: 5em; color: var(--ink-2); }
  code { user-select: all; word-break: break-all; }
  .warn { color: var(--danger, #b3261e); }
</style>
