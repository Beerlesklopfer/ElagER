<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Verkauf → Buchhaltung → Wareneingang ohne Rechnung (WE/RE, v43): receipts of
  // purchase orders booked "Wareneingang an WE/RE-Verrechnung" whose supplier
  // invoice is not released yet – per position, per purchase order, per supplier,
  // with age in days. The backfill books past receipts (preview first, the server
  // needs dry_run: false and confirm: true).
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { euro, date } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';

  let view = $state('positionen'); // 'positionen' | 'je_bestellung' | 'je_lieferant'
  let data = $state(null);
  let seit = $state('');
  let preview = $state(null);
  let busy = $state(false);

  async function load() {
    try { data = await api.get('/sales/we-re'); } catch (e) { fail(e); }
  }
  load();

  async function check() {
    if (!seit) return;
    busy = true;
    try { preview = await api.post('/sales/we-re/backfill', { seit, dry_run: true }); } catch (e) { fail(e); } finally { busy = false; }
  }
  async function book() {
    const n = preview?.kandidaten.filter((c) => c.betrag != null).length ?? 0;
    if (!n) return;
    const yes = await ask({ title: t('wenr.backfill'), text: t('wenr.backfill_text', { n, summe: euro(preview.summe), seit: date(seit) }), ok: t('wenr.backfill_ok') });
    if (!yes) return;
    busy = true;
    try {
      const r = await api.post('/sales/we-re/backfill', { seit, dry_run: false, confirm: true });
      toast(t('wenr.backfill_done', { n: r.buchungen.length }));
      preview = null;
      load();
    } catch (e) { fail(e); } finally { busy = false; }
  }
</script>

<div class="bar">
  <div class="seg" role="tablist">
    <button role="tab" aria-selected={view === 'positionen'} class:on={view === 'positionen'} onclick={() => (view = 'positionen')}>{t('wenr.by_position')}</button>
    <button role="tab" aria-selected={view === 'je_bestellung'} class:on={view === 'je_bestellung'} onclick={() => (view = 'je_bestellung')}>{t('wenr.by_order')}</button>
    <button role="tab" aria-selected={view === 'je_lieferant'} class:on={view === 'je_lieferant'} onclick={() => (view = 'je_lieferant')}>{t('wenr.by_supplier')}</button>
  </div>
  <span class="grow"></span>
  {#if data}<strong class="mono">{t('wenr.total')}: {euro(data.summe)}</strong>{/if}
</div>
<p class="small muted">{t('wenr.intro')}</p>
<section class="panel">
  {#if data}
    <p class="note" role="note">{data.hinweis}</p>
    {#if data.konten.length}
      <p class="small">{t('wenr.accounts')}: {#each data.konten as k, i}{i ? ' · ' : ''}<span class="mono">{k[0]} {k[1]}</span> {euro(k[2])}{/each}</p>
    {/if}
    {#if view === 'positionen'}
      {#if data.positionen.length}
        <table class="data">
          <thead><tr><th>{t('wenr.receipt')}</th><th>{t('wenr.order')}</th><th>{t('wenr.supplier')}</th><th>{t('wenr.item')}</th><th class="num">{t('wenr.pieces')}</th><th class="num">{t('wenr.booked')}</th><th class="num">{t('wenr.cleared')}</th><th class="num">{t('wenr.open')}</th><th class="num">{t('wenr.age')}</th></tr></thead>
          <tbody>
            {#each data.positionen as p (p.bewegung_id)}
              <tr class:old={p.tage > 30}>
                <td>{date(p.eingang)} <span class="small muted mono">{p.buchungsnr}</span></td>
                <td class="mono">{p.bestellnr ?? '–'}</td>
                <td>{p.lieferant ?? '–'}</td>
                <td>{p.bezeichnung ?? '–'}</td>
                <td class="num">{p.stueck ?? ''}</td>
                <td class="num mono">{euro(p.betrag)}</td>
                <td class="num mono">{euro(p.verrechnet)}</td>
                <td class="num mono"><strong>{euro(p.offen)}</strong></td>
                <td class="num">{t('wenr.days', { n: p.tage ?? 0 })}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="muted">{t('wenr.none')}</p>
      {/if}
    {:else}
      {#if data[view].length}
        <table class="data">
          <thead><tr><th>{view === 'je_bestellung' ? t('wenr.order') : t('wenr.supplier')}</th><th class="num">{t('wenr.positions')}</th><th>{t('wenr.oldest')}</th><th class="num">{t('wenr.age')}</th><th class="num">{t('wenr.open')}</th></tr></thead>
          <tbody>
            {#each data[view] as g}
              <tr class:old={g.tage > 30}>
                <td>{g.name || '–'}</td>
                <td class="num">{g.positionen}</td>
                <td>{date(g.aeltester)}</td>
                <td class="num">{t('wenr.days', { n: g.tage ?? 0 })}</td>
                <td class="num mono"><strong>{euro(g.offen)}</strong></td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="muted">{t('wenr.none')}</p>
      {/if}
    {/if}
  {/if}

  <h3>{t('wenr.backfill')}</h3>
  <p class="small muted">{t('wenr.backfill_hint')}</p>
  <div class="bar">
    <label class="inline">{t('wenr.since')} <input type="date" bind:value={seit} /></label>
    <button class="btn" onclick={check} disabled={busy || !seit}>{t('wenr.backfill_check')}</button>
    {#if preview}<button class="btn primary" onclick={book} disabled={busy || !preview.kandidaten.some((c) => c.betrag != null)}>{t('wenr.backfill_ok')}</button>{/if}
  </div>
  {#if preview}
    {#if preview.kandidaten.length}
      <table class="data">
        <thead><tr><th>{t('wenr.receipt')}</th><th>{t('wenr.order')}</th><th>{t('wenr.supplier')}</th><th class="num">{t('wenr.pieces')}</th><th class="num">{t('wenr.amount')}</th><th>{t('wenr.reason')}</th></tr></thead>
        <tbody>
          {#each preview.kandidaten as c (c.bewegung_id)}
            <tr>
              <td>{date(c.datum)}</td>
              <td class="mono">{c.bestellnr}</td>
              <td>{c.lieferant ?? '–'}</td>
              <td class="num">{c.stueck}</td>
              <td class="num mono">{c.betrag != null ? euro(c.betrag) : '–'}</td>
              <td class="small muted">{c.grund ?? ''}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      <p class="small"><strong>{t('wenr.total')}: {euro(preview.summe)}</strong></p>
    {:else}
      <p class="muted">{t('wenr.backfill_none')}</p>
    {/if}
    {#each preview.hinweise as h}<p class="small warn">{h}</p>{/each}
  {/if}
</section>

<style>
  .bar { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .inline { display: inline-flex; gap: var(--s2); align-items: center; }
  .grow { flex: 1; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 6px var(--s3); cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; font-weight: 700; }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  .note { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--line-2); background: var(--silk); margin: 0 0 var(--s3); }
  .num { text-align: right; }
  .old td { color: var(--amber-ink, #8a5a00); }
  .warn { color: var(--amber-ink, #8a5a00); }
  .muted { color: var(--ink-2); }
  h3 { margin: var(--s4) 0 var(--s1); }
  p.small { margin: 0; }
</style>
