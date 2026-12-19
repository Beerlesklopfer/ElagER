<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // EleLa stores datasheets and documents ("Handbuch") mostly as file paths (UNC,
  // drive letters, ($P)\…). With file access set up on the server (--doc-root) they
  // open through /api/files; otherwise show the path and offer to copy it.
  import { t } from '../lib/i18n.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import { copyText } from '../lib/clipboard.js';
  import { fileUrl } from '../lib/api.js';
  import { app } from '../lib/app.svelte.js';
  let { href, label = null } = $props();
  const isUrl = $derived(/^https?:\/\//i.test(href ?? ''));
  const name = $derived((href ?? '').split(/[\\/]/).filter(Boolean).pop() ?? href);
  const text = $derived(label ?? t('common.datasheet'));
  async function copy() {
    try { await copyText(href); toast(t('ai.copied')); } catch { fail(new Error(t('common.copy_failed'))); }
  }
</script>

{#if href}
  {#if isUrl}
    <a class="small" href={href} target="_blank" rel="noopener">{text}</a>
  {:else}
    <span class="doc small" title={href}>
      {#if app.info?.files_enabled}
        {text}: <a class="mono" href={fileUrl(href)} target="_blank" rel="noopener">{name}</a>
      {:else}
        {text}: <span class="mono">{name}</span>
      {/if}
      <button class="btn quiet small" onclick={copy} title={href}>{t('common.copy_path')}</button>
    </span>
  {/if}
{/if}

<style>
  .doc { display: inline-flex; align-items: center; gap: var(--s1); color: var(--ink-2); flex-wrap: wrap; }
</style>
