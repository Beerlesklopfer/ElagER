<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Sales → bookkeeping (#/sales/journal): the booking journal (read only, filterable
  // by period, account and document) and the open items. Bookings are written by
  // issuing, paying and cancelling invoices; "Nachbuchen" books what invoices issued
  // before the journal lack (asks first, the server needs confirm: true). The tabs
  // "Eingangsbelege" and "Offene Verbindlichkeiten" (J2) are IncomingDocs; "Ergebnis je
  // Projekt" is ProjectResult (#/sales/journal?tab=ergebnis). #/sales/journal?eingangsbeleg=<id>
  // opens that incoming document. J3: "Manuelle Buchung" (own receipt, ManualBooking) and
  // its reversal; the tabs account sheet, trial balance, EÜR and periods are Ledger.
  // J4: "Bankabgleich" (#/sales/journal?tab=bank) is BankReconciliation.
  // v47: "Anlagen" (#/sales/journal?tab=anlagen) is FixedAssets (register, "AfA buchen").
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask, askText } from '../lib/confirm.svelte.js';
  import { euro, date, dateTime } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import IncomingDocs from './IncomingDocs.svelte';
  import ProjectResult from './ProjectResult.svelte';
  import Ledger from './Ledger.svelte';
  import ManualBooking from './ManualBooking.svelte';
  import DatevExport from './DatevExport.svelte';
  import BankReconciliation from './BankReconciliation.svelte';
  import GoodsNotInvoiced from './GoodsNotInvoiced.svelte';
  import FixedAssets from './FixedAssets.svelte';
  import { route, replaceHash } from '../lib/router.svelte.js';

  // tabs: the tab bar of the sales view (invoices / offers / bookkeeping)
  let { tabs } = $props();
  // 'journal' | 'open' | 'incoming' | 'payables' | 'wenr' | 'anlagen' | 'bank' | 'results' | 'sheet' | 'trial' | 'euer' | 'periods' | 'datev'
  let mode = $state('journal');
  const LEDGER = ['sheet', 'trial', 'euer', 'periods'];
  // A deep link #/sales/journal?eingangsbeleg=<id> opens the document once: the id is
  // taken over here and removed from the address, so changing tabs (which remounts the
  // incoming documents list) does not open the dialog again.
  let openDoc = $state(null);
  $effect(() => {
    const id = Number(route.query.eingangsbeleg) || null;
    if (!id) return;
    openDoc = id;
    mode = 'incoming';
    const q = new URLSearchParams(route.query);
    q.delete('eingangsbeleg');
    q.delete('tab');
    const qs = q.toString();
    replaceHash(`#/${route.view}${route.id ? `/${route.id}` : ''}${qs ? `?${qs}` : ''}`);
  });
  // taken over by the list (onopened) or the tab left: forgotten, coming back shows
  // only the list, and the same id linked again opens the dialog again
  $effect(() => { if (mode !== 'incoming') openDoc = null; });
  $effect(() => {
    if (route.query.eingangsbeleg) return;
    if (route.query.tab === 'ergebnis') mode = 'results';
    else if (LEDGER.includes(route.query.tab)) mode = route.query.tab;
    else if (route.query.tab === 'datev') mode = 'datev';
    else if (route.query.tab === 'bank') mode = 'bank';
    else if (route.query.tab === 'wenr') mode = 'wenr';
    else if (route.query.tab === 'anlagen') mode = 'anlagen';
  });
  let manualOpen = $state(false);
  // a manual booking (own receipt) is reversed by a mirrored booking, never changed
  async function cancelManual(r) {
    const grund = await askText({ title: t('ledger.cancel_title', { nr: r.buchungsnr }), label: t('ledger.cancel_reason'), text: t('ledger.cancel_text', { nr: r.buchungsnr, betrag: euro(r.betrag) }) });
    if (grund === null) return;
    try {
      const b = await api.post(`/sales/journal/${r.id}/cancel`, { confirm: true, grund });
      toast(t('ledger.cancel_done', { nr: b.buchungsnr }));
      load();
    } catch (e) { fail(e); }
  }
  let periode = $state('');
  let konto = $state('');
  let beleg = $state('');
  let rows = $state([]);
  let items = $state([]);
  let loaded = $state(false);
  let timer;

  async function load() {
    if (mode === 'incoming' || mode === 'payables' || mode === 'wenr' || mode === 'bank' || mode === 'results' || mode === 'datev' || LEDGER.includes(mode)) return;
    try {
      if (mode === 'journal') rows = await api.get(`/sales/journal${qs({ periode, konto: konto.trim(), beleg: beleg.trim() })}`);
      else items = await api.get('/sales/journal/open-items');
      loaded = true;
    } catch (e) { fail(e); }
  }
  $effect(() => { mode; periode; load(); });
  function onText() { clearTimeout(timer); timer = setTimeout(load, 250); }

  // Balance per account over the shown bookings: debit (Soll) positive, credit (Haben)
  // negative, in cents to avoid float drift. A plain sum of all amounts would count a
  // reversal (Storno) as turnover instead of cancelling the original booking.
  const balances = $derived.by(() => {
    const m = new Map();
    const add = (k, c) => { if (k) m.set(k, (m.get(k) ?? 0) + c); };
    for (const r of rows) {
      const c = Math.round(Number(r.betrag) * 100);
      add(r.soll_konto, c);
      add(r.haben_konto, -c);
    }
    return [...m].sort((a, b) => String(a[0]).localeCompare(String(b[0]), undefined, { numeric: true }))
      .map(([k, c]) => ({ konto: k, saldo: c / 100 }));
  });
  const openSum = $derived(items.reduce((s, r) => s + Number(r.saldo), 0));

  let backfilling = $state(false);
  async function backfill() {
    const yes = await ask({ title: t('journal.backfill'), text: t('journal.backfill_text'), ok: t('journal.backfill_ok') });
    if (!yes) return;
    backfilling = true;
    try {
      const r = await api.post('/sales/journal/backfill', { confirm: true });
      toast(r.buchungen.length ? t('journal.backfill_done', { n: r.buchungen.length }) : t('journal.backfill_none'));
      for (const f of r.fehler ?? []) toast(f, 'warn', 12000);
      load();
    } catch (e) { fail(e); } finally { backfilling = false; }
  }
</script>

<div class="page">
  <header class="head">
    {@render tabs?.()}
    <div class="seg" role="tablist">
      <button role="tab" aria-selected={mode === 'journal'} class:on={mode === 'journal'} onclick={() => (mode = 'journal')}>{t('journal.journal')}</button>
      <button role="tab" aria-selected={mode === 'open'} class:on={mode === 'open'} onclick={() => (mode = 'open')}>{t('journal.open_items')}</button>
      <button role="tab" aria-selected={mode === 'incoming'} class:on={mode === 'incoming'} onclick={() => (mode = 'incoming')}>{t('incoming.title')}</button>
      <button role="tab" aria-selected={mode === 'payables'} class:on={mode === 'payables'} onclick={() => (mode = 'payables')}>{t('incoming.payables')}</button>
      <button role="tab" aria-selected={mode === 'wenr'} class:on={mode === 'wenr'} onclick={() => (mode = 'wenr')} title={t('wenr.hint')}>{t('wenr.tab')}</button>
      <button role="tab" aria-selected={mode === 'anlagen'} class:on={mode === 'anlagen'} onclick={() => (mode = 'anlagen')} title={t('assets.tab_hint')}>{t('assets.tab')}</button>
      <button role="tab" aria-selected={mode === 'bank'} class:on={mode === 'bank'} onclick={() => (mode = 'bank')}>{t('bank.tab')}</button>
      <button role="tab" aria-selected={mode === 'results'} class:on={mode === 'results'} onclick={() => (mode = 'results')}>{t('journal.results')}</button>
      {#each LEDGER as m (m)}
        <button role="tab" aria-selected={mode === m} class:on={mode === m} onclick={() => (mode = m)}>{t(`ledger.tab.${m}`)}</button>
      {/each}
      <button role="tab" aria-selected={mode === 'datev'} class:on={mode === 'datev'} onclick={() => (mode = 'datev')}>{t('datev.tab')}</button>
    </div>
    {#if mode === 'incoming' || mode === 'payables' || mode === 'wenr' || mode === 'anlagen' || mode === 'bank' || mode === 'results' || mode === 'datev' || LEDGER.includes(mode)}
      <span class="grow"></span>
    {:else if mode === 'journal'}
      <label class="inline">{t('journal.period')} <input type="month" bind:value={periode} /></label>
      <input type="search" class="narrow" bind:value={konto} oninput={onText} placeholder={t('journal.account')} aria-label={t('journal.account')} inputmode="numeric" />
      <input type="search" class="grow" bind:value={beleg} oninput={onText} placeholder={t('journal.document')} aria-label={t('journal.document')} />
    {:else}
      <span class="grow"></span>
    {/if}
    {#if mode === 'journal' || mode === 'open'}<button class="btn" onclick={backfill} disabled={backfilling} title={t('journal.backfill_hint')}>{t('journal.backfill')}</button>{/if}
    {#if mode === 'journal'}<button class="btn primary" onclick={() => (manualOpen = true)} title={t('ledger.manual_hint')}>{t('ledger.manual')}</button>{/if}
  </header>
  <ManualBooking bind:open={manualOpen} onbooked={() => load()} />
  {#if LEDGER.includes(mode)}
    <Ledger bind:mode />
  {:else if mode === 'datev'}
    <DatevExport />
  {:else if mode === 'bank'}
    <BankReconciliation />
  {:else if mode === 'wenr'}
    <GoodsNotInvoiced />
  {:else if mode === 'anlagen'}
    <FixedAssets />
  {:else if mode === 'results'}
    <section class="panel"><ProjectResult /></section>
  {:else if mode === 'incoming' || mode === 'payables'}
    <p class="small muted">{t('incoming.intro')}</p>
    <IncomingDocs view={mode} openId={mode === 'incoming' ? openDoc : null} onopened={() => (openDoc = null)} />
  {:else}
  <p class="small muted">{t('journal.intro')}</p>

  <section class="panel">
    {#if mode === 'journal'}
      {#if rows.length}
        <table class="data">
          <thead><tr>
            <th>{t('journal.number')}</th><th>{t('journal.doc_date')}</th><th>{t('journal.debit')}</th><th>{t('journal.credit')}</th>
            <th class="num">{t('sales.amount')}</th><th>{t('journal.case')}</th><th>{t('journal.document')}</th><th>{t('journal.text')}</th><th>{t('journal.captured')}</th><th></th>
          </tr></thead>
          <tbody>
            {#each rows as r (r.id)}
              <tr class:rev={r.storno_von_id}>
                <td class="mono">{r.buchungsnr}</td>
                <td class="mono">{date(r.belegdatum)}</td>
                <td class="mono">{r.soll_konto}</td>
                <td class="mono">{r.haben_konto}</td>
                <td class="num mono">{euro(r.betrag)}</td>
                <td>{r.buchungsfall}</td>
                <td>{t(`journal.kind.${r.belegart}`)}{#if r.belegnr} {#if r.eingangsbeleg_id}<span class="mono">{r.belegnr}</span>{:else if r.rechnung_id}<a class="mono" href={`#/sales/${r.rechnung_id}`}>{r.belegnr}</a>{:else}<span class="mono">{r.belegnr}</span>{/if}{/if}</td>
                <td>{r.text ?? ''}</td>
                <td class="small muted">{dateTime(r.erfasst_am)}<br />{r.erfasst_von ?? ''}</td>
                <td>{#if r.belegart === 'Eigenbeleg' && !r.storno_von_id && !rows.some((x) => x.storno_von_id === r.id)}<button class="btn small" type="button" onclick={() => cancelManual(r)}>{t('ledger.cancel')}</button>{/if}</td>
              </tr>
            {/each}
          </tbody>
          <tfoot>
            <tr><td colspan="10">{t('journal.count', { n: rows.length })}</td></tr>
            {#each balances as b (b.konto)}
              <tr class="bal">
                <td colspan="2">{t('journal.balance_of', { konto: b.konto })}</td>
                <td class="mono" colspan="2">{b.saldo > 0 ? t('journal.debit') : b.saldo < 0 ? t('journal.credit') : ''}</td>
                <td class="num mono">{euro(Math.abs(b.saldo))}</td>
                <td colspan="5"></td>
              </tr>
            {/each}
          </tfoot>
        </table>
      {:else if loaded}
        <p class="empty">{t('journal.empty')}</p>
      {/if}
    {:else if items.length}
      <table class="data">
        <thead><tr>
          <th>{t('sales.number')}</th><th>{t('common.date')}</th><th>{t('sales.customer')}</th><th>{t('sales.due')}</th>
          <th class="num">{t('sales.amount')}</th><th class="num">{t('journal.paid')}</th><th class="num">{t('journal.balance')}</th>
        </tr></thead>
        <tbody>
          {#each items as o (o.rechnung_id)}
            <tr>
              <td class="mono"><a href={`#/sales/${o.rechnung_id}`}>{o.nummer}</a>{#if o.status === 'storniert'} <span class="small muted">{t('sales.status.storniert')}</span>{/if}</td>
              <td class="mono">{date(o.datum)}</td>
              <td>{o.kunde_name}</td>
              <td class="mono">{date(o.faellig)}{#if o.tage_ueberfaellig}<div class="small bad">{t('journal.overdue_days', { n: o.tage_ueberfaellig })}</div>{/if}</td>
              <td class="num mono">{euro(o.betrag)}</td>
              <td class="num mono">{euro(o.bezahlt)}</td>
              <td class="num mono"><strong>{euro(o.saldo)}</strong>{#if Number(o.saldo) < 0}<div class="small muted">{t('journal.credit_note')} · <a href={`#/sales/${o.rechnung_id}`} title={t('sales.refund_hint')}>{t('sales.refund')}</a></div>{/if}</td>
            </tr>
          {/each}
        </tbody>
        <tfoot><tr><td colspan="6">{t('journal.open_sum')}</td><td class="num mono"><strong>{euro(openSum)}</strong></td></tr></tfoot>
      </table>
    {:else if loaded}
      <p class="empty">{t('journal.no_open_items')}</p>
    {/if}
  </section>
  {/if}
</div>

<style>
  .page { padding: var(--s5); display: grid; gap: var(--s4); max-width: 1600px; align-content: start; }
  .head { display: flex; gap: var(--s4); align-items: center; flex-wrap: wrap; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 6px var(--s3); cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; font-weight: 700; }
  .inline { display: inline-flex; gap: var(--s2); align-items: center; }
  .narrow { width: 8em; }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  td { vertical-align: top; }
  tr.rev td { color: var(--ink-2); font-style: italic; }
  tfoot td { font-weight: 600; border-top: 1px solid var(--line-2); }
  tfoot tr.bal td { font-weight: 400; border-top: none; }
  .bad { color: var(--danger, #b00020); }
  p.small { margin: 0; }
</style>
