<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // "Open in KiCad" when ElagER runs on a server: the browser hands an elager://kicad link
  // to elager-cli on this workstation (`elager-cli open-url`). With project repositories
  // (the link names the project) elager-cli locks the project, fetches it with git,
  // starts KiCad and uploads the changes when KiCad has closed; a read-only link gets an
  // own copy without the lock. Without project repositories it opens the file over
  // WebDAV. Whether elager-cli is installed cannot be seen from the page, so this dialog
  // says what to do when nothing happens. "Nicht wieder anzeigen" (per browser,
  // lib/kicadlink.js) keeps it closed and shows a toast instead; Einstellungen →
  // Allgemein switches it on again.
  import Modal from './Modal.svelte';
  import { t } from '../lib/i18n.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import { copyText } from '../lib/clipboard.js';
  import { dialogSkipped, setDialogSkipped, skipDialog, linkNamesProject, setupCommands, openCommand, onWindows } from '../lib/kicadlink.js';
  // readonly: the link asks for a read-only copy (`&readonly=1`, no lock)
  // variant: name of the chosen variant line ('' = main); it opens only through
  // elager-cli, so without a link the dialog offers no WebDAV address for it
  let { open = $bindable(false), url = '', link = '', readonly = false, variant = '' } = $props();

  const https = location.protocol === 'https:';
  const setup = setupCommands(location.origin);
  const windows = onWindows();
  const viaGit = $derived(linkNamesProject(link));
  // read from the storage each time the dialog opens (Einstellungen may have changed it)
  const suppressed = $derived(open && skipDialog(dialogSkipped(), https, link));

  // switched off: the link went to elager-cli, a toast says so instead of the dialog
  $effect(() => {
    if (suppressed) {
      open = false;
      toast(t('kicadlink.handed_over'));
    }
  });

  async function copy(a) {
    try { await copyText(a); toast(t('ai.copied')); } catch { fail(new Error(t('common.copy_failed'))); }
  }
</script>

{#if !suppressed}
<Modal bind:open title={t(readonly ? 'projects.open_kicad_readonly' : 'projects.open_kicad')} width={600} name="kicad-link">
  {#if readonly}<p class="small">{t('projects.open_kicad_readonly_hint')}</p>{/if}
  {#if https && link}
    <p>{t(readonly ? 'kicadlink.started_readonly' : viaGit ? 'kicadlink.started' : 'kicadlink.started_dav')}</p>
    <!-- second try as a plain link (top-level navigation by the user's click) -->
    <p class="small"><a href={link}>{t('kicadlink.retry')}</a></p>
  {/if}
  <p class="muted small">{t('kicadlink.no_helper')}</p>
  <div class="line">
    <pre class="mono small">{setup.join('\n')}</pre>
    <button class="btn small quiet" onclick={() => copy(setup.join('\n'))}>{t('dav.copy')}</button>
  </div>
  <p class="muted small">{t('kicadlink.setup_note')}</p>
  {#if link}
    <p class="muted small">{t('kicadlink.manual')}</p>
    <div class="line">
      <code class="mono small">{openCommand(link, windows)}</code>
      <button class="btn small quiet" onclick={() => copy(openCommand(link, windows))}>{t('dav.copy')}</button>
    </div>
  {:else if variant}
    <p class="warn small">{t('kicadlink.variant_cli_only', { variant })}</p>
  {:else if url}
    <div class="line">
      <code class="mono small">{url}</code>
      <button class="btn small quiet" onclick={() => copy(url)}>{t('dav.copy')}</button>
    </div>
  {/if}
  {#if !https}<p class="warn small">{t('kicadlink.https_needed')}</p>{/if}
  {#if link && !viaGit}<p class="muted small">{t('kicadlink.dav_note')}</p>{/if}
  {#snippet actions()}
    {#if https && link}
      <label class="small again"><input type="checkbox" checked={dialogSkipped()} onchange={(e) => setDialogSkipped(e.currentTarget.checked)} /> {t('kicadlink.dont_show')}</label>
    {/if}
    <button class="btn primary" onclick={() => (open = false)}>{t('common.close')}</button>
  {/snippet}
</Modal>
{/if}

<style>
  .line { display: flex; align-items: center; gap: var(--s2); flex-wrap: wrap; }
  code, pre { user-select: all; word-break: break-all; }
  pre { margin: 0; white-space: pre-wrap; }
  .warn { color: var(--danger, #b3261e); }
  .again { margin-right: auto; display: inline-flex; align-items: center; gap: var(--s1, 4px); }
</style>
