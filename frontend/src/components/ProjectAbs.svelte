<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // The order confirmations to customers of one project (read only here; a click opens
  // the AB under Verkauf → Auftragsbestätigungen, where it is edited, sent and invoiced).
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { euro, date } from '../lib/format.js';

  let { projectId } = $props();
  let rows = $state(null);
  let error = $state('');

  $effect(() => {
    let cancelled = false;
    error = '';
    api.get(`/sales/customer-abs${qs({ projekt_id: projectId })}`)
      .then((r) => { if (!cancelled) rows = r; })
      .catch((e) => { if (!cancelled) { rows = []; error = e.message; } });
    return () => { cancelled = true; };
  });
  const statusClass = (s) => ({ bestaetigt: 'copper', berechnet: 'ok', storniert: 'bad' }[s] ?? '');
</script>

{#if error}
  <p class="empty">{error}</p>
{:else if rows === null}
  <p class="empty">{t('common.loading')}</p>
{:else if rows.length}
  <table class="data">
    <thead><tr><th>{t('sales.number')}</th><th>{t('common.date')}</th><th>{t('cab.delivery_short')}</th><th>{t('sales.customer')}</th><th class="num">{t('sales.amount')}</th><th>{t('common.status')}</th></tr></thead>
    <tbody>
      {#each rows as r (r.id)}
        <tr>
          <td class="mono"><a href={`#/sales/abs/${r.id}`}>{r.nummer ?? t('cab.status.Entwurf')}</a><div class="small muted">{r.bezeichnung}</div></td>
          <td class="mono">{date(r.datum)}</td>
          <td class="mono">{date(r.liefertermin)}</td>
          <td>{r.kunde_name}</td>
          <td class="num mono">{r.brutto != null ? euro(r.brutto) : ''}</td>
          <td><span class="chip {statusClass(r.status)}">{t(`cab.status.${r.status}`)}</span>
            {#if r.rechnung_id}<div class="small"><a href={`#/sales/${r.rechnung_id}`}>{t('offer.has_invoice')}</a></div>{/if}</td>
        </tr>
      {/each}
    </tbody>
  </table>
{:else}
  <p class="empty">{t('cab.project_empty')}</p>
{/if}
