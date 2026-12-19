<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Files attached to one release (a hardware revision or a firmware release):
  // name and size (click: download), all as ZIP, attach more, delete. Files are
  // never replaced; deleting needs the right "projekte".
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { can } from '../lib/auth.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { checkFiles, deleteFile, downloadFile, downloadZip, fileSize, filesOf, uploadFiles } from '../lib/releasefiles.js';

  // overview: GET /projects/{id}/release-files; label: name of the release (for the ZIP)
  let { projectId, kind, refId, overview = null, label = '', projectName = '', onchange = () => {} } = $props();
  const files = $derived(filesOf(overview, kind, refId));
  // a release whose stored files belong to another one (ID reused): error, no attaching
  const conflict = $derived((overview?.conflicts ?? []).find((c) => c.kind === kind && c.ref_id === refId));
  const writable = $derived(!!overview?.writable && !!overview?.upload_allowed && can('projekte') && !conflict);
  let busy = $state(false);
  let progress = $state(null);
  let input = $state(null);

  async function attach(e) {
    const chosen = [...(e.currentTarget.files ?? [])];
    e.currentTarget.value = '';
    if (!chosen.length) return;
    const err = checkFiles(chosen, files, overview);
    if (err) { fail(new Error(err)); return; }
    busy = true;
    progress = 0;
    try {
      await uploadFiles(projectId, kind, refId, chosen, { onProgress: (p) => (progress = p) });
      toast(t('relfiles.uploaded', { n: chosen.length }));
      onchange();
    } catch (er) { fail(er); } finally { busy = false; progress = null; }
  }
  async function remove(f) {
    if (!(await ask({ title: t('relfiles.delete'), text: t('relfiles.delete_confirm', { name: f.name, release: label }), ok: t('common.delete'), danger: true }))) return;
    busy = true;
    try { await deleteFile(f); toast(t('relfiles.deleted', { name: f.name })); onchange(); }
    catch (er) { fail(er); } finally { busy = false; }
  }
  async function get(f) {
    try { await downloadFile(f); } catch (er) { fail(er); }
  }
  async function zip() {
    busy = true;
    const base = `${projectName || 'projekt'}-${label}`.replace(/[^\p{L}\p{N}._-]+/gu, '_');
    try { await downloadZip(projectId, kind, refId, `${base}.zip`); } catch (er) { fail(er); } finally { busy = false; }
  }
</script>

{#if conflict}
  <span class="bad" title={conflict.error}>⚠ {conflict.error}</span>
{:else if overview?.table}
  <div class="relfiles">
    {#each files as f (f.id)}
      <span class="file">
        <button class="link" onclick={() => get(f)} title={`${f.name} · ${fileSize(f.size)} · SHA-256 ${f.sha256}${f.note ? `\n${f.note}` : ''}${f.created_by ? `\n${f.created_by}` : ''}`}>{f.name}</button>
        <span class="muted">{fileSize(f.size)}</span>
        {#if writable}<button class="x" onclick={() => remove(f)} disabled={busy} title={t('relfiles.delete')} aria-label={`${t('relfiles.delete')}: ${f.name}`}>×</button>{/if}
      </span>
    {/each}
    <span class="acts">
      {#if files.length > 1}<button class="btn small quiet" onclick={zip} disabled={busy} title={t('relfiles.zip_hint')}>{t('relfiles.zip')}</button>{/if}
      {#if writable}
        <button class="btn small quiet" onclick={() => input?.click()} disabled={busy} title={t('relfiles.attach_hint')}>{progress !== null ? `${Math.round(progress * 100)} %` : t('relfiles.attach')}</button>
        <input type="file" multiple hidden bind:this={input} onchange={attach} />
      {:else if !files.length}
        <span class="muted">–</span>
      {/if}
    </span>
  </div>
{:else}
  <span class="muted">–</span>
{/if}

<style>
  .relfiles { display: grid; gap: 2px; justify-items: start; }
  .file { display: inline-flex; gap: var(--s2); align-items: baseline; max-width: 22em; }
  .file .link { background: none; border: 0; padding: 0; color: var(--copper); cursor: pointer; text-align: left; word-break: break-all; font: inherit; }
  .file .link:hover { text-decoration: underline; }
  .x { background: none; border: 0; padding: 0 2px; color: var(--ink-3); cursor: pointer; font: inherit; }
  .x:hover { color: var(--red); }
  .bad { color: var(--red); }
  .acts { display: inline-flex; gap: var(--s1, 4px); }
</style>
