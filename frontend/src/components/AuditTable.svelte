<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Change log from the ElagER extension (elager_audit), if installed.
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { dateTime } from '../lib/format.js';
  import { app } from '../lib/app.svelte.js';
  let { table = null, rowId = null, limit = 200 } = $props();
  let rows = $state(null);
  $effect(() => {
    if (!app.info?.elager_ddl_version) { rows = []; return; }
    api.get(`/audit${qs({ table, row_id: rowId, limit })}`).then((r) => (rows = r)).catch(() => (rows = []));
  });
  const ops = { I: 'audit.op.insert', U: 'audit.op.update', D: 'audit.op.delete' };
</script>

{#if !app.info?.elager_ddl_version}
  <p class="empty">{t('settings.not_installed')}</p>
{:else if rows === null}
  <p class="muted">{t('common.loading')}</p>
{:else if rows.length}
  <table class="data">
    <thead><tr><th>{t('common.date')}</th><th>{t('movement.user')}</th><th>{t('audit.action')}</th><th>{t('audit.table')}</th><th class="num">ID</th></tr></thead>
    <tbody>
      {#each rows as r (r.id)}
        <tr><td class="muted">{dateTime(r.ts)}</td><td>{r.username}</td><td>{ops[r.op] ? t(ops[r.op]) : r.op}</td><td class="mono">{r.tabelle}</td><td class="num mono">{r.row_id}</td></tr>
      {/each}
    </tbody>
  </table>
{:else}
  <p class="empty">{t('audit.empty')}</p>
{/if}
