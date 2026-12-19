<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Order confirmations (AB) of suppliers, fetched from the mailbox: the server
  // parses them and proposes changes to the open order lines. Nothing changes
  // until the user ticks proposals and applies them (one transaction).
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { qty, euro, date, dateTime } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import Modal from './Modal.svelte';
  import PdfPreview from './PdfPreview.svelte';

  /** onchange: order lines changed (applied). */
  let { onchange = () => {} } = $props();

  let available = $state(true);
  let filter = $state('neu');
  let rows = $state([]);
  let fetching = $state(false);
  // also mails looked at in earlier runs
  let again = $state(false);
  let fetched = $state(null);

  async function load() {
    try {
      rows = await api.get(`/order-confirmations${qs({ status: filter, limit: 100 })}`);
      available = true;
    } catch (e) {
      // the tables come with the schema upgrade (v44); without them the panel stays hidden
      if ([403, 404, 409].includes(e?.status)) { available = false; rows = []; } else fail(e);
    }
  }
  export function reload() { load(); }
  $effect(() => { filter; load(); });

  async function fetchNow(dryRun) {
    fetching = true;
    try {
      fetched = await api.post('/order-confirmations/fetch', { dry_run: dryRun, alle: again });
      if (!dryRun) toast(t('oc.fetched', { n: fetched.erfasst }));
      load();
    } catch (e) { fail(e); } finally { fetching = false; }
  }

  // ---- one AB ----
  let view = $state(null);
  let open = $state(false);
  let ticked = $state({});
  let busy = $state(false);
  function setView(v) {
    view = v;
    // clear proposals are ticked at first; ambiguous ones (packs or pieces) wait for a choice
    ticked = Object.fromEntries((v.aenderungen ?? []).map((c) => [c.key, !!c.vorgewaehlt]));
  }
  // one quantity per order line: packs (menge) or pieces (menge_stueck)
  function tick(c, on) {
    const next = { ...ticked, [c.key]: on };
    if (on && c.art.startsWith('menge')) {
      const other = c.art === 'menge' ? `menge_stueck:${c.bestellen_id}` : `menge:${c.bestellen_id}`;
      if (other in next) next[other] = false;
    }
    ticked = next;
  }
  async function openAb(id) {
    try { setView(await api.get(`/order-confirmations/${id}`)); open = true; } catch (e) { fail(e); }
  }
  const keys = $derived(Object.entries(ticked).filter(([, on]) => on).map(([k]) => k));
  const changesOf = (nr) => (view?.aenderungen ?? []).filter((c) => c.pos_nr === nr);

  async function assign(nr, value) {
    if (busy) return;
    busy = true;
    try {
      const id = value === '' ? null : Number(value);
      setView(await api.put(`/order-confirmations/${view.id}/positions/${nr}`, { bestellen_id: id }));
    } catch (e) { fail(e); } finally { busy = false; }
  }
  async function apply() {
    if (busy) return;
    // without ticks: the AB is closed and the assignment recorded, no order line changes
    const text = keys.length ? t('oc.apply_text', { n: keys.length }) : t('oc.apply_none_text');
    if (!(await ask({ title: t('oc.apply'), text, ok: t('oc.apply') }))) return;
    busy = true;
    try {
      const r = await api.post(`/order-confirmations/${view.id}/apply`, { aenderungen: keys, confirm: true });
      toast(t('oc.applied', { n: r.ergebnis?.angewendet?.length ?? 0 }));
      if (r.mail_hinweis) toast(r.mail_hinweis, 'warn', 10000);
      await openAb(view.id);
      load();
      onchange();
    } catch (e) { fail(e); } finally { busy = false; }
  }
  async function setStatus(status) {
    if (busy) return;
    let grund = null;
    if (status !== 'neu') {
      if (!(await ask({ title: t(`oc.to.${status}`), text: t('oc.status_text', { status: t(`oc.status.${status}`) }), ok: t(`oc.to.${status}`), danger: status === 'abgelehnt' }))) return;
    }
    busy = true;
    try {
      await api.post(`/order-confirmations/${view.id}/status`, { status, grund });
      await openAb(view.id);
      load();
    } catch (e) { fail(e); } finally { busy = false; }
  }

  // PDF attachment in a dialog
  let pdfOpen = $state(false);
  let pdfPath = $state('');
  let pdfName = $state('');
  function showPdf(a) {
    pdfPath = `/order-confirmations/${view.id}/attachments/${a.nr}`;
    pdfName = a.name;
    pdfOpen = true;
  }
  const statusClass = (s) => (s === 'neu' ? 'warn' : s === 'uebernommen' ? 'ok' : '');
  const lineLabel = (l) => `#${l.id} ${l.bestellnr ?? ''} · ${l.bezeichnung} · ${qty(l.menge)} VPE`;
</script>

{#if available}
  <section class="panel oc">
    <div class="headrow">
      <h2>{t('oc.title')}</h2>
      <select bind:value={filter} aria-label={t('common.status')}>
        {#each ['neu', 'uebernommen', 'abgelehnt', 'ignoriert', 'alle'] as s}<option value={s}>{t(`oc.status.${s}`)}</option>{/each}
      </select>
      <button class="btn" onclick={() => fetchNow(true)} disabled={fetching} title={t('oc.check_hint')}>{t('oc.check')}</button>
      <button class="btn primary" onclick={() => fetchNow(false)} disabled={fetching} title={t('oc.fetch_hint')}>{fetching ? t('oc.fetching') : t('oc.fetch')}</button>
      <label class="check small" title={t('oc.again_hint')}><input type="checkbox" bind:checked={again} /> {t('oc.again')}</label>
    </div>
    {#if fetched}
      <div class="note">
        {fetched.dry_run ? t('oc.result_dry', { n: fetched.gefunden.length }) : t('oc.result', { n: fetched.erfasst })}
        <span class="small muted">· {t('oc.result_detail', { seen: fetched.gesehen, known: fetched.schon_erfasst, unknown: fetched.unbekannt, other: fetched.keine_ab })}
          {#if fetched.konten.length} · {fetched.konten.join(', ')} ({fetched.ordner.join(', ')}){/if}</span>
        {#if fetched.dry_run && fetched.gefunden.length}
          <ul class="small">{#each fetched.gefunden as f}<li>{f.lieferant}: {f.betreff ?? ''} {#if f.auftrag}· <span class="mono">{f.auftrag}</span>{/if} · {t('oc.n_positions', { n: f.positionen })}</li>{/each}</ul>
        {/if}
        {#if fetched.fehler}<div class="small warn">{t('oc.result_errors', { n: fetched.fehler })}</div>{/if}
        {#each fetched.hinweise as h}<div class="small warn">{h}</div>{/each}
      </div>
    {/if}
    {#if rows.length}
      <table class="data">
        <thead><tr>
          <th>{t('common.date')}</th><th>{t('orders.supplier')}</th><th>{t('oc.order_no')}</th><th>{t('oc.subject')}</th>
          <th class="num">{t('orders.lines')}</th><th class="num">{t('oc.changes')}</th><th class="num">{t('orders.total')}</th><th>{t('common.status')}</th>
        </tr></thead>
        <tbody>
          {#each rows as r (r.id)}
            <tr>
              <td class="mono">{r.mail_datum ? dateTime(r.mail_datum) : ''}</td>
              <td>{r.lieferant ?? ''}</td>
              <td class="mono"><button class="link" onclick={() => openAb(r.id)}>{r.auftrag ?? `#${r.id}`}</button></td>
              <td class="small">{r.betreff ?? ''}</td>
              <td class="num mono">{r.positionen}</td>
              <td class="num mono">{r.status === 'neu' ? r.aenderungen : ''}</td>
              <td class="num mono">{euro(r.summe)}</td>
              <td><span class="pill {statusClass(r.status)}">{t(`oc.status.${r.status}`)}</span></td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="small muted">{t('oc.none')}</p>
    {/if}
  </section>
{/if}

<PdfPreview bind:open={pdfOpen} path={pdfPath} filename={pdfName} title={pdfName} />

<Modal bind:open title={view ? `${t('oc.document')} ${view.auftrag ?? `#${view.id}`}` : ''} width={980}>
  {#if view}
    <div class="form">
      <p><span class="pill {statusClass(view.status)}">{t(`oc.status.${view.status}`)}</span>
        <strong>{view.lieferant ?? t('oc.no_supplier')}</strong>
        {#if view.erkannt}<span class="small muted">({t(`oc.how.${view.erkannt}`)})</span>{/if}
        {#if view.auftrag_datum} · {date(view.auftrag_datum)}{/if}
        {#if view.kunden_nr} · {t('po.customer_no')} <span class="mono">{view.kunden_nr}</span>{/if}
        {#if view.bestellung_nr} · {t('oc.our_po')} <span class="mono">{view.bestellung_nr}</span>{:else if view.bezug} · {t('oc.reference')} <span class="mono">{view.bezug}</span>{/if}</p>
      <p class="small muted">✉ {view.von ?? ''} · {view.betreff ?? ''} · {view.mail_datum ? dateTime(view.mail_datum) : ''} · {view.konto ?? ''}/{view.ordner ?? ''}</p>
      {#if view.anhaenge?.length}
        <p class="rowbtns">{#each view.anhaenge as a (a.nr)}<button class="btn small" onclick={() => showPdf(a)}>📎 {a.name}</button>{/each}</p>
      {/if}
      {#each view.hinweise ?? [] as h}<div class="note">{h}</div>{/each}
      {#if view.ergebnis}<div class="note">{view.ergebnis}{#if view.erledigt_von} <span class="small muted">({view.erledigt_von}, {dateTime(view.erledigt_am)})</span>{/if}</div>{/if}

      <table class="data">
        <thead><tr><th class="num">{t('po.pos')}</th><th>{t('po.art_no')}</th><th>{t('orders.item')}</th><th class="num">{t('oc.qty')}</th>
          <th class="num">{t('oc.unit_price')}</th><th class="num">{t('orders.total')}</th><th>{t('oc.order_line')}</th></tr></thead>
        <tbody>
          {#each view.positionen as p (p.nr)}
            <tr class:unclear={p.unklar}>
              <td class="num mono">{p.nr}</td>
              <td class="mono">{p.artikel_nr ?? ''}</td>
              <td>{p.bezeichnung ?? ''}
                {#if p.unklar}<div class="small warn">{t('oc.unclear')}: <span class="mono">{p.roh ?? ''}</span></div>{/if}
                {#each p.abweichungen as a}<div class="small warn">{a}</div>{/each}
                {#if p.hinweis}<div class="small muted">{p.hinweis}</div>{/if}</td>
              <td class="num mono">{p.menge != null ? qty(p.menge) : ''}</td>
              <td class="num mono">{p.einzelpreis != null ? euro(p.einzelpreis) : ''}</td>
              <td class="num mono">{euro(p.gesamtpreis)}</td>
              <td>
                {#if view.status === 'neu'}
                  <select value={p.bestellen_id ?? ''} disabled={busy} onchange={(e) => assign(p.nr, e.currentTarget.value)} aria-label={t('oc.order_line')}>
                    <option value="">{t('oc.not_assigned')}</option>
                    {#each view.offene ?? [] as l (l.id)}<option value={l.id}>{lineLabel(l)}</option>{/each}
                  </select>
                  {#if p.zuordnung}<div class="small muted">{t(`oc.by.${p.zuordnung}`)}{#if p.aehnlichkeit != null} ({Math.round(p.aehnlichkeit * 100)} %){/if}</div>{/if}
                {:else if p.bestellen_id}
                  <span class="mono">#{p.bestellen_id}</span>
                {/if}
              </td>
            </tr>
            {#each changesOf(p.nr) as c (c.key)}
              <tr class="change">
                <td></td>
                <td colspan="6"><label class="check" class:choose={!c.vorgewaehlt}><input type="checkbox" checked={!!ticked[c.key]} onchange={(e) => tick(c, e.currentTarget.checked)} /> {c.text}</label></td>
              </tr>
            {/each}
          {/each}
        </tbody>
        <tfoot>
          {#if view.versand != null}<tr><td></td><td colspan="4">{t('oc.shipping')}</td><td class="num mono">{euro(view.versand)}</td><td></td></tr>{/if}
          {#if view.summe != null}<tr><td></td><td colspan="4">{t('orders.total')} {view.netto ? t('oc.net') : t('oc.gross')}{#if view.zahlungsart} · {t('oc.payment')}: {view.zahlungsart}{/if}</td><td class="num mono strong">{euro(view.summe)}</td><td></td></tr>{/if}
        </tfoot>
      </table>
      <p class="small muted">{t('oc.totals_hint')}</p>

      {#if view.nicht_bestaetigt?.length}
        <div class="note warn">{t('oc.not_confirmed')}
          <ul class="small">{#each view.nicht_bestaetigt as l (l.id)}<li>{lineLabel(l)}</li>{/each}</ul></div>
      {/if}
      {#if view.nicht_bestellt}<div class="note warn">{t('oc.not_ordered', { n: view.nicht_bestellt })}</div>{/if}
      {#if view.status === 'neu'}
        <p class="small">{view.aenderungen.length ? t('oc.selected', { n: keys.length, all: view.aenderungen.length }) : t('oc.no_changes')}</p>
      {/if}
    </div>
  {/if}
  {#snippet actions()}
    {#if view?.status === 'neu'}
      <button class="btn quiet danger" type="button" disabled={busy} onclick={() => setStatus('abgelehnt')}>{t('oc.to.abgelehnt')}</button>
      <button class="btn quiet" type="button" disabled={busy} onclick={() => setStatus('ignoriert')}>{t('oc.to.ignoriert')}</button>
    {:else if view && view.status !== 'uebernommen'}
      <button class="btn quiet" type="button" disabled={busy} onclick={() => setStatus('neu')}>{t('oc.to.neu')}</button>
    {/if}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.close')}</button>
    {#if view?.status === 'neu'}<button class="btn primary" type="button" disabled={busy} onclick={apply} title={keys.length ? '' : t('oc.apply_none_hint')}>{t('oc.apply')}</button>{/if}
  {/snippet}
</Modal>

<style>
  .oc { padding: var(--s3) var(--s4) var(--s4); display: grid; gap: var(--s3); overflow: auto; }
  .oc h2 { margin: 0; font-size: 1.15rem; flex: 1; }
  .headrow { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .form { display: grid; gap: var(--s3); }
  .rowbtns { display: flex; gap: var(--s2); flex-wrap: wrap; }
  .warn { color: var(--amber); }
  .strong { font-weight: 700; }
  tr.unclear { background: var(--amber-tint); }
  tr.change td { border-top: 0; padding-top: 0; }
  label.choose { color: var(--amber); }
  .pill { font-size: 0.85rem; padding: 1px 8px; border-radius: 999px; border: 1px solid var(--line-2); white-space: nowrap; }
  .pill.ok { border-color: var(--green); }
  .pill.warn { border-color: var(--amber); color: inherit; }
  .link { border: 0; background: none; padding: 0; color: inherit; text-decoration: underline; cursor: pointer; font: inherit; }
  .note { border: 1px solid var(--line-2); padding: var(--s2) var(--s3); border-radius: var(--r-s); }
  .note.warn { border: 1px solid var(--amber); background: var(--amber-tint); color: inherit; }
  .note ul { margin: var(--s1) 0 0; }
</style>
