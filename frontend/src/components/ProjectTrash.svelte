<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // The trash ("Papierkorb") of projects: GET /api/projects/trash, "Wiederherstellen"
  // (POST /api/projects/{id}/restore) moves the files back and shows the project again.
  // A sub-project waits until its parent is restored. Trash folders on the server
  // without an entry ("verwaist") are listed read-only, so nothing stays invisible.
  import Modal from './Modal.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { dateTime } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  let { open = $bindable(false), writable = false, onrestored = () => {} } = $props();

  let rows = $state(null);
  let orphans = $state([]);
  let busy = $state(null);
  async function load() {
    try {
      const r = await api.get('/projects/trash');
      rows = r.projekte ?? [];
      orphans = r.verwaist ?? [];
    } catch (e) { fail(e); rows = []; orphans = []; }
  }
  $effect(() => { if (open) { rows = null; orphans = []; load(); } });
  async function restore(p) {
    busy = p.id;
    try {
      await api.post(`/projects/${p.id}/restore`);
      toast(t('projects.restored', { name: p.bezeichnung || `#${p.id}` }));
      onrestored(p.id);
      load();
    } catch (e) { fail(e); } finally { busy = null; }
  }
</script>

<Modal bind:open title={t('projects.trash')} width={640} name="project-trash">
  <p class="muted small">{t('projects.trash_hint')}</p>
  {#if rows === null}
    <p class="muted">…</p>
  {:else if rows.length}
    <table class="data">
      <thead><tr><th>{t('common.name')}</th><th>{t('projects.deleted_at')}</th><th>{t('projects.deleted_by')}</th><th></th></tr></thead>
      <tbody>
        {#each rows as p (p.id)}
          <tr>
            <td>
              <strong>{p.bezeichnung || `#${p.id}`}</strong> <span class="muted small mono">#{p.id}</span>
              {#if p.kunde}<div class="muted small">{p.kunde}</div>{/if}
              {#if p.parent}<div class="muted small">{t('projects.parent')}: {p.parent}</div>{/if}
              {#if p.fehlt}<div class="warn small">{t('projects.trash_missing')}</div>{/if}
              {#if p.notiz}<div class="muted small pre">{p.notiz}</div>{/if}
            </td>
            <td class="mono small">{dateTime(p.geloescht_am)}</td>
            <td class="small">{p.geloescht_von ?? ''}</td>
            <td class="num">
              {#if writable && !p.fehlt}
                <button class="btn small" onclick={() => restore(p)} disabled={busy !== null || !!p.parent_im_papierkorb}
                  title={p.parent_im_papierkorb ? t('projects.restore_parent_first') : ''}>{t('projects.restore')}</button>
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else}
    <p class="empty">{t('projects.trash_empty')}</p>
  {/if}
  {#if orphans.length}
    <h4>{t('projects.trash_orphans')}</h4>
    <p class="muted small">{t('projects.trash_orphans_hint')}</p>
    <ul class="small mono">
      {#each orphans as o (o.key)}
        {#each o.paths as path (path)}<li>{path}</li>{/each}
      {/each}
    </ul>
  {/if}
</Modal>

<style>
  .pre { white-space: pre-line; }
  .warn { color: var(--copper); }
</style>
