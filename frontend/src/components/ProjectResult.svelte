<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Result per project (read only, from the journal): with projectId the result of
  // that project (revenue, expense per group, result, margin, paid/open, the documents
  // behind it); without, the overview of all projects (sortable by the server, a click
  // opens the project on its tab "Ergebnis"). Amounts come as decimal strings and are
  // only shown here, never summed. An internal evaluation, no tax calculation.
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { euro, date, locale } from '../lib/format.js';
  import { go } from '../lib/router.svelte.js';

  let { projectId = null } = $props();
  let von = $state('');
  let bis = $state('');
  let sort = $state('ergebnis');
  let asc = $state(false);
  let r = $state(null);
  let error = $state('');

  $effect(() => {
    const path = projectId ? `/sales/projects/${projectId}/result` : '/sales/project-results';
    const q = projectId ? { von, bis } : { von, bis, sort, aufsteigend: asc ? 'true' : '' };
    error = '';
    let cancelled = false;
    api.get(`${path}${qs(q)}`).then((x) => { if (!cancelled) r = x; }).catch((e) => { if (!cancelled) { r = null; error = e.message; } });
    return () => { cancelled = true; };
  });

  function sortBy(k) {
    if (sort === k) asc = !asc;
    else { sort = k; asc = k === 'projekt'; }
  }
  const arrow = (k) => (sort === k ? (asc ? ' ▲' : ' ▼') : '');
  const pct = (m) => (m === null || m === undefined ? '–' : `${Number(m).toLocaleString(locale(), { minimumFractionDigits: 1, maximumFractionDigits: 1 })} %`);
  const neg = (v) => Number(v) < 0;
  const GROUPS = ['material', 'fremdleistung', 'werkzeug', 'sonstige'];
  // a manual booking with the project (art 'buchung') links to the journal
  const docLink = (b) => (b.art === 'rechnung' ? `#/sales/${b.id}` : b.art === 'buchung' ? '#/sales/journal' : `#/sales/journal?eingangsbeleg=${b.id}`);
  const statusOf = (b) => (b.art === 'rechnung' ? t(`sales.status.${b.status}`) : b.art === 'buchung' ? t(`journal.kind.${b.status}`) : t(`incoming.status.${b.status}`));
</script>

<div class="result">
  <p class="small muted">{t('result.note')}{#if r} {t(`result.basis.${r.basis}`)}{/if}</p>
  <div class="row">
    <label class="inline">{t('result.from')} <input type="date" bind:value={von} /></label>
    <label class="inline">{t('result.to')} <input type="date" bind:value={bis} /></label>
    {#if von || bis}<button class="btn small quiet" onclick={() => { von = ''; bis = ''; }}>{t('result.all_time')}</button>{/if}
  </div>

  {#if error}
    <p class="empty">{error}</p>
  {:else if !r}
    <p class="empty">{t('common.loading')}</p>
  {:else if projectId}
    <table class="data sums">
      <tbody>
        <tr><th>{t('result.revenue')}</th><td class="num mono">{euro(r.erloese)}</td><td class="small muted">{t('result.paid')} {euro(r.erloese_bezahlt)} · {t('result.open')} {euro(r.erloese_offen)}</td></tr>
        {#each GROUPS as g}
          {#if Number(r.aufwand_nach_art[g])}
            <tr class="sub"><td>− {t(`result.group.${g}`)}</td><td class="num mono">{euro(r.aufwand_nach_art[g])}</td><td></td></tr>
          {/if}
        {/each}
        <tr><th>{t('result.expense')}</th><td class="num mono">{euro(r.aufwand)}</td><td class="small muted">{t('result.paid')} {euro(r.aufwand_bezahlt)} · {t('result.open')} {euro(r.aufwand_offen)}</td></tr>
        <tr class="total"><th>{t('result.result')}</th><td class="num mono" class:bad={neg(r.ergebnis)}><strong>{euro(r.ergebnis)}</strong></td><td>{t('result.margin')} {pct(r.marge)}</td></tr>
      </tbody>
    </table>

    {#if r.nicht_eindeutig.length}
      <div class="warnbox">
        <strong>{t('result.ambiguous')}</strong>
        <ul>
          {#each r.nicht_eindeutig as a (a.eingangsbeleg_id)}
            <li><a class="mono" href={`#/sales/journal?eingangsbeleg=${a.eingangsbeleg_id}`}>{a.belegnr}</a> · {t('result.ambiguous_line', { bestellung: a.bestellung_nr ?? a.bestellung_id, projekte: a.projekte.join(', ') })}</li>
          {/each}
        </ul>
      </div>
    {/if}

    <h3>{t('result.documents')}</h3>
    {#if r.belege.length}
      <table class="data">
        <thead><tr>
          <th>{t('result.document')}</th><th>{t('common.date')}</th><th>{t('result.partner')}</th><th>{t('common.status')}</th>
          <th class="num">{t('result.revenue')}</th><th class="num">{t('result.expense')}</th><th class="num">{t('result.paid_col')}</th><th class="num">{t('result.open_col')}</th>
        </tr></thead>
        <tbody>
          {#each r.belege as b (`${b.art}-${b.id}`)}
            <tr>
              <td>
                <span class="small muted">{t(`result.kind.${b.art}`)}</span> <a class="mono" href={docLink(b)}>{b.nummer}</a>
                {#if b.storno.length}<div class="small muted">{t('result.cancelled_by', { nr: b.storno.join(', ') })}</div>{/if}
                {#if b.buchungsfall && b.art !== 'buchung'}<div class="small muted">{t(`incoming.case.${b.buchungsfall}`)}{#if b.zuordnung === 'bestellung'} · {t('result.via_order')}{/if}</div>{/if}
              </td>
              <td class="mono">{date(b.datum)}</td>
              <td>{b.partner ?? ''}</td>
              <td>{statusOf(b)}</td>
              <td class="num mono">{b.art === 'rechnung' || Number(b.erloese) ? euro(b.erloese) : ''}</td>
              <td class="num mono">{Number(b.aufwand) || b.art === 'eingangsbeleg' ? euro(b.aufwand) : ''}</td>
              <td class="num mono">{euro(b.bezahlt)}</td>
              <td class="num mono">{euro(b.offen)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="empty">{t('result.none')}</p>
    {/if}
  {:else}
    {#if r.projekte.length}
      <table class="data">
        <thead><tr>
          <th><button class="sort" onclick={() => sortBy('projekt')}>{t('result.project')}{arrow('projekt')}</button></th>
          <th class="num"><button class="sort" onclick={() => sortBy('erloese')}>{t('result.revenue')}{arrow('erloese')}</button></th>
          <th class="num"><button class="sort" onclick={() => sortBy('aufwand')}>{t('result.expense')}{arrow('aufwand')}</button></th>
          <th class="num"><button class="sort" onclick={() => sortBy('ergebnis')}>{t('result.result')}{arrow('ergebnis')}</button></th>
          <th class="num"><button class="sort" onclick={() => sortBy('marge')}>{t('result.margin')}{arrow('marge')}</button></th>
          <th class="num">{t('result.revenue_open')}</th><th class="num">{t('result.expense_open')}</th><th class="num">{t('result.documents')}</th>
        </tr></thead>
        <tbody>
          {#each r.projekte as p (p.projekt_id)}
            <tr class="click" onclick={() => go('projects', p.projekt_id, { tab: 'ergebnis' })}>
              <td><a href={`#/projects/${p.projekt_id}?tab=ergebnis`} onclick={(e) => e.stopPropagation()}>{p.projekt ?? `#${p.projekt_id}`}</a></td>
              <td class="num mono">{euro(p.erloese)}</td>
              <td class="num mono">{euro(p.aufwand)}</td>
              <td class="num mono" class:bad={neg(p.ergebnis)}><strong>{euro(p.ergebnis)}</strong></td>
              <td class="num mono">{pct(p.marge)}</td>
              <td class="num mono">{euro(p.erloese_offen)}</td>
              <td class="num mono">{euro(p.aufwand_offen)}</td>
              <td class="num mono">{p.belege}</td>
            </tr>
          {/each}
        </tbody>
        <tfoot><tr>
          <td>{t('result.total')}</td>
          <td class="num mono">{euro(r.summe.erloese)}</td>
          <td class="num mono">{euro(r.summe.aufwand)}</td>
          <td class="num mono" class:bad={neg(r.summe.ergebnis)}><strong>{euro(r.summe.ergebnis)}</strong></td>
          <td class="num mono">{pct(r.summe.marge)}</td>
          <td class="num mono">{euro(r.summe.erloese_offen)}</td>
          <td class="num mono">{euro(r.summe.aufwand_offen)}</td>
          <td class="num mono">{r.summe.belege}</td>
        </tr></tfoot>
      </table>
    {:else}
      <p class="empty">{t('result.none_all')}</p>
    {/if}
    {#if r.nicht_eindeutig.length}
      <div class="warnbox">
        <strong>{t('result.ambiguous')}</strong>
        <ul>
          {#each r.nicht_eindeutig as a (a.eingangsbeleg_id)}
            <li><a class="mono" href={`#/sales/journal?eingangsbeleg=${a.eingangsbeleg_id}`}>{a.belegnr}</a> · {t('result.ambiguous_line', { bestellung: a.bestellung_nr ?? a.bestellung_id, projekte: a.projekte.join(', ') })}</li>
          {/each}
        </ul>
      </div>
    {/if}
  {/if}
</div>

<style>
  .result { display: grid; gap: var(--s3); align-content: start; }
  .row { display: flex; gap: var(--s4); align-items: center; flex-wrap: wrap; }
  .inline { display: inline-flex; gap: var(--s2); align-items: center; }
  p.small { margin: 0; }
  table.sums { max-width: 760px; }
  table.sums th { text-align: left; }
  tr.sub td { color: var(--ink-2); }
  tr.total th, tr.total td { border-top: 1px solid var(--line-2); }
  tfoot td { font-weight: 600; border-top: 1px solid var(--line-2); }
  tr.click { cursor: pointer; }
  button.sort { border: 0; background: none; padding: 0; font: inherit; font-weight: inherit; cursor: pointer; color: inherit; }
  .bad { color: var(--danger, #b00020); }
  .warnbox { border: 1px solid var(--line-2); border-left: 4px solid var(--copper, #b87333); padding: var(--s2) var(--s3); border-radius: var(--r-s); }
  .warnbox ul { margin: var(--s2) 0 0; padding-left: 1.2em; }
  td { vertical-align: top; }
</style>
