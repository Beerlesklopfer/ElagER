<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Order history of a project (read only): its order lines, the purchase
  // orders BE… they went out with, the board orders (lines with a Gerber ZIP)
  // and what was spent per revision, net and gross.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty, euro, date, dateTime, money } from '../lib/format.js';
  import { fail } from '../lib/toast.svelte.js';
  import { can } from '../lib/auth.svelte.js';

  let { projectId } = $props();
  let h = $state(null);
  let error = $state('');

  $effect(() => {
    const id = projectId;
    h = null; error = '';
    if (!id) return;
    let cancelled = false;
    api.get(`/projects/${id}/orders`).then((r) => { if (!cancelled) h = r; }).catch((e) => { if (!cancelled) error = e.message; });
    return () => { cancelled = true; };
  });

  async function showPdf(d) {
    // a new tab first (pop-up blockers allow it only right on the click), the PDF follows
    const w = window.open('', '_blank');
    try {
      const res = await api.raw(`/purchase-orders/${d.id}/${d.status === 'Entwurf' ? 'preview' : 'pdf'}`);
      const url = URL.createObjectURL(await res.blob());
      if (w) w.location = url; else window.location = url;
      setTimeout(() => URL.revokeObjectURL(url), 60000);
    } catch (e) { w?.close(); fail(e); }
  }
  // the purchase order PDF needs the right "bestellungen" (route rights)
  const mayPdf = $derived(can('bestellungen'));
  const stand = (s) => s ?? t('porders.no_revision');
  const gross = (l) => (l.brutto != null ? euro(l.brutto) : '');
</script>

{#if error}
  <p class="empty">{error}</p>
{:else if !h}
  <p class="empty">{t('common.loading')}</p>
{:else if !h.positionen.length}
  <p class="empty">{t('porders.none')}</p>
{:else}
  <h3>{t('porders.sums')}</h3>
  <table class="data">
    <thead><tr><th>{t('porders.revision')}</th><th class="num">{t('orders.lines')}</th><th class="num">{t('porders.net')}</th><th class="num">{t('porders.gross')}</th><th class="num">{t('porders.planned')}</th></tr></thead>
    <tbody>
      {#each h.summen as s (s.stand ?? '')}
        <tr>
          <td class="mono">{stand(s.stand)}</td>
          <td class="num mono">{s.positionen}{#if s.ohne_preis} <span class="small muted">({t('porders.without_price', { n: s.ohne_preis })})</span>{/if}</td>
          <td class="num mono">{euro(s.netto)}</td>
          <td class="num mono">{s.brutto != null ? euro(s.brutto) : '–'}{#if s.ohne_ust}<div class="small warn">{t('porders.without_vat', { n: s.ohne_ust })}</div>{/if}</td>
          <td class="num mono">{euro(s.geplant_netto)}</td>
        </tr>
      {/each}
    </tbody>
    <tfoot><tr>
      <td>{t('porders.total')}</td><td class="num mono">{h.gesamt.positionen}</td>
      <td class="num mono strong">{euro(h.gesamt.netto)}</td><td class="num mono strong">{h.gesamt.brutto != null ? euro(h.gesamt.brutto) : '–'}{#if h.gesamt.ohne_ust}<div class="small warn">{t('porders.without_vat', { n: h.gesamt.ohne_ust })}</div>{/if}</td><td class="num mono">{euro(h.gesamt.geplant_netto)}</td>
    </tr></tfoot>
  </table>
  <p class="small muted">{t('porders.sums_hint')}</p>

  {#if h.leiterplatten.length}
    <h3>{t('porders.boards')}</h3>
    <table class="data">
      <thead><tr><th>{t('porders.revision')}</th><th>{t('porders.gerber_file')}</th><th>{t('orders.supplier')}</th><th class="num">{t('orders.packs')}</th><th>{t('common.status')}</th><th>{t('common.date')}</th><th class="num">{t('porders.net')}</th></tr></thead>
      <tbody>
        {#each h.leiterplatten as l (l.id)}
          <tr>
            <td class="mono">{l.stand}</td>
            <td class="mono small">{l.gerber}</td>
            <td>{l.lieferant ?? ''}</td>
            <td class="num mono">{qty(l.menge)}</td>
            <td>{l.status_text}</td>
            <td class="mono">{date(l.datum)}</td>
            <td class="num mono">{euro(l.netto)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}

  {#if h.bestellscheine.length}
    <h3>{t('porders.documents')}</h3>
    <table class="data">
      <thead><tr><th>{t('po.number')}</th><th>{t('orders.supplier')}</th><th>{t('po.sent_at')}</th><th>{t('porders.recipient')}</th><th class="num">{t('orders.lines')}</th><th>{t('common.status')}</th><th></th></tr></thead>
      <tbody>
        {#each h.bestellscheine as d (d.id)}
          <tr>
            <td class="mono">{d.nummer}</td>
            <td>{d.lieferant}</td>
            <td class="mono">{d.versendet_am ? dateTime(d.versendet_am) : ''}</td>
            <td class="small">{d.an ?? ''}</td>
            <td class="num mono">{d.positionen.length}</td>
            <td>{t(`po.status.${d.status}`)}</td>
            <td>{#if mayPdf && d.status !== 'storniert'}<button class="btn small quiet" onclick={() => showPdf(d)}>PDF</button>{/if}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}

  <h3>{t('porders.lines')}</h3>
  <table class="data">
    <thead><tr><th>{t('orders.item')}</th><th class="num">{t('orders.packs')}</th><th>{t('orders.supplier')}</th><th class="num">{t('po.price_offer')}</th><th class="num">{t('porders.net')}</th><th class="num">{t('porders.gross')}</th><th>{t('common.status')}</th><th>{t('common.date')}</th><th>{t('porders.revision')}</th></tr></thead>
    <tbody>
      {#each h.positionen as l (l.id)}
        <tr class:off={l.archiv}>
          <td>{l.bezeichnung}{#if l.artikelnr}<div class="small muted mono">{l.artikelnr}</div>{/if}{#if l.bestellscheine.length}<div class="small muted">{l.bestellscheine.join(', ')}</div>{/if}</td>
          <td class="num mono">{qty(l.menge)} <span class="muted">{l.einheit}</span></td>
          <td>{l.lieferant ?? ''}</td>
          <td class="num mono">{l.einzelpreis != null ? `${money(l.einzelpreis)} €` : ''}</td>
          <td class="num mono">{euro(l.netto)}</td>
          <td class="num mono" title={l.ust_satz != null ? t('porders.vat_rate', { rate: l.ust_satz }) : ''}>{gross(l)}</td>
          <td>{l.status_text}</td>
          <td class="mono">{date(l.datum)}</td>
          <td class="mono">{l.stand ?? ''}</td>
        </tr>
      {/each}
    </tbody>
  </table>
{/if}

<style>
  h3 { margin: var(--s4) 0 var(--s2); }
  .off { opacity: 0.6; }
  .strong { font-weight: 600; }
  .warn { color: var(--amber); }
</style>
