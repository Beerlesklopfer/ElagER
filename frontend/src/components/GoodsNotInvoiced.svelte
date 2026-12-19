<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Verkauf → Buchhaltung → Wareneingang ohne Rechnung (WE/RE, v43): receipts of
  // order lines booked "Wareneingang an WE/RE-Verrechnung" whose supplier
  // invoice is not released yet – per position, per purchase order, per supplier,
  // with age in days. A receipt no invoice will come for is settled by hand
  // (WE/RE ausgleichen). The backfill books past receipts: preview first, then
  // only the receipts chosen (the server needs dry_run: false and confirm: true).
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask, askText } from '../lib/confirm.svelte.js';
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

  const days = (n) => (n === 1 ? t('wenr.day_one') : t('wenr.days', { n: n ?? 0 }));

  // the preview belongs to its day: another day needs a new check
  let chosen = $state([]);
  $effect(() => { if (preview && preview.seit !== seit) { preview = null; chosen = []; } });
  async function check() {
    if (!seit) return;
    busy = true;
    try {
      preview = await api.post('/sales/we-re/backfill', { seit, dry_run: true });
      // receipts to check first (released documents of the supplier) are not chosen by default
      chosen = preview.kandidaten.filter((c) => c.betrag != null && !c.pruefen).map((c) => c.bewegung_id);
    } catch (e) { fail(e); } finally { busy = false; }
  }
  function toggle(id, on) { chosen = on ? [...chosen, id] : chosen.filter((x) => x !== id); }
  async function book() {
    const picked = preview?.kandidaten.filter((c) => chosen.includes(c.bewegung_id) && c.betrag != null) ?? [];
    if (!picked.length) return;
    const summe = picked.reduce((s, c) => s + Math.round(Number(c.betrag) * 100), 0) / 100;
    const risky = picked.filter((c) => c.pruefen).length;
    const text = t('wenr.backfill_text', { n: picked.length, summe: euro(summe), seit: date(preview.seit) }) + (risky ? `\n\n⚠ ${t('wenr.backfill_risky', { n: risky })}` : '');
    const yes = await ask({ title: t('wenr.backfill'), text, ok: t('wenr.backfill_ok'), danger: risky > 0 });
    if (!yes) return;
    busy = true;
    try {
      // the day of the preview, the receipts chosen in it
      const r = await api.post('/sales/we-re/backfill', { seit: preview.seit, dry_run: false, confirm: true, bewegungen: picked.map((c) => c.bewegung_id) });
      toast(t('wenr.backfill_done', { n: r.buchungen.length }));
      for (const h of r.hinweise ?? []) toast(h, 'warn', 10000);
      preview = null;
      chosen = [];
      load();
    } catch (e) { fail(e); } finally { busy = false; }
  }

  // no invoice will come (or no credit note): settle the open amount against the goods account
  async function settle(p) {
    const grund = await askText({ title: t('wenr.settle'), label: t('wenr.settle_reason'), text: t('wenr.settle_text', { offen: euro(p.offen), nr: p.bestellnr ?? p.auftrag ?? '–' }) });
    if (grund === null) return;
    const yes = await ask({ title: t('wenr.settle'), text: t(Number(p.offen) > 0 ? 'wenr.settle_confirm' : 'wenr.settle_confirm_debit', { offen: euro(p.offen) }), ok: t('wenr.settle_ok'), danger: true });
    if (!yes) return;
    busy = true;
    try {
      const r = await api.post('/sales/we-re/settle', { confirm: true, bewegungen: [p.bewegung_id], grund });
      toast(t('wenr.settled', { n: r.positionen.length, summe: euro(r.summe) }));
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
          <thead><tr><th>{t('wenr.receipt')}</th><th>{t('wenr.order')}</th><th>{t('wenr.supplier')}</th><th>{t('wenr.item')}</th><th class="num">{t('wenr.pieces')}</th><th class="num">{t('wenr.booked')}</th><th class="num">{t('wenr.cleared')}</th><th class="num">{t('wenr.open')}</th><th class="num">{t('wenr.age')}</th><th></th></tr></thead>
          <tbody>
            {#each data.positionen as p (p.bewegung_id)}
              <tr class:old={p.tage > 30}>
                <td>{date(p.eingang)} <span class="small muted mono">{p.buchungsnr}</span></td>
                <td class="mono">{p.bestellnr ?? p.auftrag ?? '–'}</td>
                <td>{p.lieferant ?? '–'}</td>
                <td>{p.bezeichnung ?? '–'}</td>
                <td class="num">{p.stueck ?? ''}</td>
                <td class="num mono">{euro(p.betrag)}</td>
                <td class="num mono">{euro(p.verrechnet)}</td>
                <td class="num mono"><strong>{euro(p.offen)}</strong></td>
                <td class="num">{days(p.tage)}</td>
                <td class="num"><button class="btn small quiet" disabled={busy} onclick={() => settle(p)} title={t('wenr.settle_hint')}>{t('wenr.settle')}</button></td>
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
                <td class="num">{days(g.tage)}</td>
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
    {#if preview}<button class="btn primary" onclick={book} disabled={busy || !chosen.length}>{t('wenr.backfill_ok_n', { n: chosen.length })}</button>{/if}
  </div>
  {#if preview}
    {#if preview.kandidaten.length}
      <table class="data">
        <thead><tr><th></th><th>{t('wenr.receipt')}</th><th>{t('wenr.order')}</th><th>{t('wenr.supplier')}</th><th class="num">{t('wenr.pieces')}</th><th class="num">{t('wenr.amount')}</th><th>{t('wenr.reason')}</th></tr></thead>
        <tbody>
          {#each preview.kandidaten as c (c.bewegung_id)}
            <tr class:check={c.pruefen}>
              <td><input type="checkbox" aria-label={t('wenr.pick_one', { id: c.bewegung_id })} disabled={c.betrag == null} checked={chosen.includes(c.bewegung_id)} onchange={(e) => toggle(c.bewegung_id, e.currentTarget.checked)} /></td>
              <td>{date(c.datum)}</td>
              <td class="mono">{c.bestellnr}</td>
              <td>{c.lieferant ?? '–'}</td>
              <td class="num">{c.stueck}</td>
              <td class="num mono">{c.betrag != null ? euro(c.betrag) : '–'}</td>
              <td class="small" class:muted={!c.pruefen} class:warn={!!c.pruefen}>{c.grund ?? ''}{#if c.pruefen}⚠ {c.pruefen}{/if}</td>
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
  .check td { background: var(--silk); }
  .muted { color: var(--ink-2); }
  h3 { margin: var(--s4) 0 var(--s1); }
  p.small { margin: 0; }
</style>
