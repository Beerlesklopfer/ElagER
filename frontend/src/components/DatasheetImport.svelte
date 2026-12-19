<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Copies the files EleLa's "Handbuch" fields name into the database (elager_datenblatt).
  // A dry run first shows what would be stored and what cannot be; EleLa's field stays.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { app } from '../lib/app.svelte.js';

  let report = $state(null);
  let busy = $state(false);
  const mb = (n) => `${((n ?? 0) / 1048576).toFixed(1)} MB`;
  const size = (n) => (n == null ? '' : n >= 1048576 ? mb(n) : `${Math.max(1, Math.round(n / 1024))} KB`);
  const what = (r) => `${r.tabelle === 'bauteil' ? t('datasheets.import_part') : t('datasheets.import_variant')} #${r.id}`;

  async function run(dry) {
    if (busy) return;
    if (!dry && !(await ask({ title: t('datasheets.import_title'), text: t('datasheets.import_confirm', { n: (report?.dateien ?? 0) + (report?.links ?? 0) }), ok: t('datasheets.import_run') }))) return;
    busy = true;
    try {
      report = await api.post('/datasheets/import', { dry_run: dry });
      if (!dry) toast(t('datasheets.import_done', { files: report.dateien, links: report.links }));
    } catch (e) { fail(e); } finally { busy = false; }
  }
</script>

<section class="panel">
  <h2>{t('datasheets.import_title')}</h2>
  <p class="hint">{t('datasheets.import_hint')}</p>
  <div class="row btns">
    <button class="btn" onclick={() => run(true)} disabled={busy}>{busy ? t('common.loading') : t('datasheets.import_check')}</button>
    {#if report?.dry_run && report.dateien + report.links > 0 && !app.info?.readonly}
      <button class="btn primary" onclick={() => run(false)} disabled={busy}>{t('datasheets.import_run')}</button>
    {/if}
  </div>
  {#if report}
    <p aria-live="polite">
      {t(report.dry_run ? 'datasheets.import_summary_dry' : 'datasheets.import_summary', {
        checked: report.geprueft, files: report.dateien, size: mb(report.bytes), links: report.links, present: report.vorhanden, problems: report.probleme.length,
      })}
    </p>
    {#if report.eintraege.length}
      <details>
        <summary>{t(report.dry_run ? 'datasheets.import_would' : 'datasheets.import_stored')} ({report.eintraege.length})</summary>
        <table class="data">
          <thead><tr><th>{t('common.name')}</th><th>{t('common.datasheet')}</th><th class="num">{t('datasheets.size')}</th></tr></thead>
          <tbody>
            {#each report.eintraege as r (r.tabelle + r.id)}
              <tr><td>{r.name} <span class="muted small">{what(r)}</span></td><td class="mono small path">{r.handbuch}</td><td class="num mono">{r.art === 'link' ? t('datasheets.link') : size(r.groesse)}</td></tr>
            {/each}
          </tbody>
        </table>
      </details>
    {/if}
    {#if report.probleme.length}
      <details open>
        <summary>{t('datasheets.import_problems')} ({report.probleme.length})</summary>
        <table class="data">
          <thead><tr><th>{t('common.name')}</th><th>{t('common.datasheet')}</th><th>{t('datasheets.import_reason')}</th></tr></thead>
          <tbody>
            {#each report.probleme as r (r.tabelle + r.id)}
              <tr><td>{r.name} <span class="muted small">{what(r)}</span></td><td class="mono small path">{r.handbuch}</td><td class="small">{r.meldung}</td></tr>
            {/each}
          </tbody>
        </table>
      </details>
    {/if}
  {/if}
</section>

<style>
  section { padding: var(--s4); display: grid; gap: var(--s3); overflow: auto; }
  .hint { color: var(--ink-3); font-size: 0.82rem; margin: 0; }
  .btns { gap: var(--s2); }
  .path { word-break: break-all; }
  summary { cursor: pointer; font-weight: 600; }
</style>
