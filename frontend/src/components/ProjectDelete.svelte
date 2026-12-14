<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // "Löschen" of a project: into the trash (DELETE /api/projects/{id}). The user types the
  // project's name (its ID when it has none) to confirm. A project with revisions or firmware releases is refused
  // first (409, code needs_force); the dialog then asks for that confirmation as well
  // and sends force=true. Folder, repositories and release files are moved into an
  // archive on the server and come back with "Wiederherstellen" in the trash.
  import Modal from './Modal.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { toast } from '../lib/toast.svelte.js';
  let { open = $bindable(false), project = null, ondeleted = () => {} } = $props();

  let typed = $state('');
  let needsForce = $state(null);
  let force = $state(false);
  let busy = $state(false);
  let error = $state('');
  // fresh for every project the dialog opens for
  $effect(() => { if (open) { project; typed = ''; needsForce = null; force = false; error = ''; } });
  const name = $derived(project?.bezeichnung ?? '');
  // a project without a name is confirmed by typing its ID
  const expected = $derived(name.trim() !== '' ? name.trim() : String(project?.id ?? ''));
  const shown = $derived(name.trim() !== '' ? name : `#${project?.id ?? ''}`);
  const matches = $derived(expected !== '' && typed.trim() === expected);

  async function submit(e) {
    e?.preventDefault();
    if (!matches || busy || (needsForce && !force)) return;
    busy = true; error = '';
    try {
      const r = await api.del(`/projects/${project.id}${qs({ force: needsForce ? 'true' : '' })}`);
      toast(t('projects.deleted', { name: shown }));
      for (const n of r.notes ?? []) toast(n);
      open = false;
      ondeleted(r);
    } catch (err) {
      if (err.code === 'needs_force') needsForce = { revisions: err.data.revisions, firmware: err.data.firmware };
      else error = err.message;
    } finally { busy = false; }
  }
</script>

<Modal bind:open title={t('projects.delete_title')} width={520} name="project-delete">
  <form class="form" onsubmit={submit}>
    <p>{t('projects.delete_text', { name: shown })} <span class="muted small mono">{t('projects.delete_id', { id: project?.id ?? '' })}</span></p>
    <label class="field">{name.trim() !== '' ? t('projects.delete_type', { name }) : t('projects.delete_type_id', { id: project?.id ?? '' })}
      <input type="text" bind:value={typed} autocomplete="off" spellcheck="false" aria-invalid={typed !== '' && !matches} />
    </label>
    {#if needsForce}
      <p class="warn small" role="alert">{t('projects.delete_releases', { revisions: needsForce.revisions, firmware: needsForce.firmware })}</p>
      <label class="row small"><input type="checkbox" bind:checked={force} />{t('projects.delete_force')}</label>
    {/if}
    {#if error}<p class="err small" role="alert">{error}</p>{/if}
    <div class="row end">
      <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
      <button class="btn danger" type="submit" disabled={!matches || busy || (needsForce && !force)}>{t('projects.delete')}</button>
    </div>
  </form>
</Modal>

<style>
  .form { display: grid; gap: var(--s3); }
  .field { display: grid; gap: 4px; }
  .end { justify-content: flex-end; gap: var(--s2); }
  .warn { padding: var(--s2) var(--s3); border-left: 3px solid var(--copper); background: var(--copper-tint); }
  .err { color: var(--red); margin: 0; }
</style>
