<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // "Open in KiCad" when ElageR runs on a server: the browser hands an elager://kicad link
  // to the ElageR link helper on this computer (`elager-cli open-url`), which checks the
  // project out with git (or mounts the WebDAV folder) and starts the local KiCad. Whether a helper is installed cannot be seen from
  // the page, so this dialog says what to do when nothing happens.
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import { copyText } from '../lib/clipboard.js';
  // readonly: the link asks for a read-only copy (`&readonly=1`, no lock)
  let { open = $bindable(false), url = '', link = '', readonly = false } = $props();

  const host = location.host;
  const https = location.protocol === 'https:';
  async function copy(a) {
    try { await copyText(a); toast(t('ai.copied')); } catch { fail(new Error(t('common.copy_failed'))); }
  }
</script>

<Modal bind:open title={t(readonly ? 'projects.open_kicad_readonly' : 'projects.open_kicad')} width={560} name="kicad-link">
  {#if readonly}<p class="small">{t('projects.open_kicad_readonly_hint')}</p>{/if}
  {#if https && link}
    <p>{t('kicadlink.started')}</p>
    <p class="muted small">{t('kicadlink.no_helper', { host })}</p>
    <!-- second try as a plain link (top-level navigation by the user's click) -->
    <p class="small"><a href={link}>{t('kicadlink.retry')}</a></p>
  {/if}
  <div class="line">
    <code class="mono small">{url}</code>
    <button class="btn small quiet" onclick={() => copy(url)}>{t('dav.copy')}</button>
  </div>
  <p class="muted small">{t('kicadlink.manual')}</p>
  {#if !https}<p class="warn small">{t('kicadlink.https_needed')}</p>{/if}
  {#snippet actions()}<button class="btn primary" onclick={() => (open = false)}>{t('common.close')}</button>{/snippet}
</Modal>

<style>
  .line { display: flex; align-items: center; gap: var(--s2); flex-wrap: wrap; }
  code { user-select: all; word-break: break-all; }
  .warn { color: var(--danger, #b3261e); }
</style>
