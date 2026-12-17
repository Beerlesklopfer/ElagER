<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // PDF in a dialog: fetched with the logged-in user's credentials (api.raw) into a Blob URL
  // and shown by the browser's own PDF viewer in an <iframe>. The URL is revoked when the
  // dialog closes or shows another PDF. path: API path without /api (e.g. /sales/invoices/3/pdf).
  import Modal from './Modal.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';

  let { open = $bindable(false), path = '', title = '', filename = 'dokument.pdf' } = $props();
  let url = $state(null);
  let error = $state('');
  let loading = $state(false);
  // the newest request; an answer to an older one is dropped
  let seq = 0;

  $effect(() => {
    if (!open || !path) return;
    const n = ++seq;
    let made = null;
    loading = true;
    error = '';
    api.raw(path)
      .then((r) => r.blob())
      .then((b) => {
        if (n !== seq) return;
        made = URL.createObjectURL(b.type === 'application/pdf' ? b : new Blob([b], { type: 'application/pdf' }));
        url = made;
      })
      .catch((e) => { if (n === seq) error = e.message; })
      .finally(() => { if (n === seq) loading = false; });
    return () => {
      seq++;
      if (made) URL.revokeObjectURL(made);
      url = null;
    };
  });
</script>

<Modal bind:open title={title || t('pdf.title')} width={900} name="pdf-preview" fill>
  <div class="pdf">
    {#if error}
      <div class="note warn">{error}</div>
    {:else if url}
      <iframe src={url} title={title || t('pdf.title')}></iframe>
    {:else if loading}
      <p class="muted">{t('pdf.loading')}</p>
    {/if}
  </div>
  {#snippet actions()}
    {#if url}<a class="btn" href={url} download={filename}>{t('pdf.download')}</a>{/if}
    <button class="btn primary" type="button" onclick={() => (open = false)}>{t('common.close')}</button>
  {/snippet}
</Modal>

<style>
  .pdf { min-height: 70vh; display: grid; }
  iframe { width: 100%; height: 100%; min-height: 70vh; border: 1px solid var(--line-2); border-radius: var(--r-s); background: var(--silk); }
  .note.warn { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--amber); background: var(--amber-tint); align-self: start; }
</style>
