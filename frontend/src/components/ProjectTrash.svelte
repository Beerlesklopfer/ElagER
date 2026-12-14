<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // The trash ("Papierkorb") of projects: GET /api/projects/trash, "Wiederherstellen"
  // (POST /api/projects/{id}/restore) moves the files back and shows the project again.
  // A sub-project waits until its parent is restored.
  import Modal from './Modal.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { dateTime } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  let { open = $bindable(false), writable = false, onrestored = () => {} } = $props();

  let rows = $state(null);
  let busy = $state(null);
  async function load() {
    try { rows = await api.get('/projects/trash'); } catch (e) { fail(e); rows = []; }
  }
  $effect(() => { if (open) { rows = null; load(); } });
  async function restore(p) {
    busy = p.id;
    try {
      await api.post(`/projects/${p.id}/restore`);
      toast(t('projects.restored', { name: p.bezeichnung }));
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
      <thead><tr><th>{t('common.name')}</th><th>{t('projects.deleted_at')}</th><th></th></tr></thead>
      <tbody>
        {#each rows as p (p.id)}
          <tr>
            <td><strong>{p.bezeichnung}</strong>{#if p.kunde}<div class="muted small">{p.kunde}</div>{/if}{#if p.parent}<div class="muted small">{t('projects.parent')}: {p.parent}</div>{/if}</td>
            <td class="mono small">{dateTime(p.aenddatum)}</td>
            <td class="num">
              {#if writable}
                <button class="btn small" onclick={() => restore(p)} disabled={busy !== null || !!p.parent_geloescht}
                  title={p.parent_geloescht ? t('projects.restore_parent_first') : ''}>{t('projects.restore')}</button>
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else}
    <p class="empty">{t('projects.trash_empty')}</p>
  {/if}
</Modal>
