<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Inventory list: every storage place with price per piece, price source, value and
  // the date of its last count; filters for places without price and places not counted
  // (since a cutoff date); totals per box and overall; CSV export.
  import { partClick } from '../lib/partpopup.svelte.js';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty, money, euro, percent, date } from '../lib/format.js';
  import { route, replaceHash } from '../lib/router.svelte.js';
  import { fail } from '../lib/toast.svelte.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { liveReload } from '../lib/changes.js';
  import StockDialog from '../components/StockDialog.svelte';

  // filters live in the address (#/inventory?kiste=3&filter=nicht_gezaehlt&seit=2026-01-01)
  let kiste = $state(route.query.kiste ?? '');
  let filter = $state(route.query.filter ?? '');
  let seit = $state(route.query.seit ?? '');
  let data = $state(null);
  let busy = $state(false);
  let countOpen = $state(false);
  let countEntry = $state(null);

  const params = () => ({ kiste: kiste === '' ? null : kiste, filter: filter || null, seit: filter === 'nicht_gezaehlt' ? seit || null : null });

  let req = 0;
  async function load() {
    const n = ++req;
    const p = params();
    replaceHash(`#/inventory${qs(p)}`);
    try {
      const r = await api.get(`/stock/value${qs(p)}`);
      if (n === req) data = r;
    } catch (e) { if (n === req) fail(e); }
  }
  $effect(() => { kiste; filter; seit; load(); });
  // live refresh: stock or boxes changed elsewhere (the count dialog keeps its own values)
  $effect(() => liveReload(['stock', 'box', 'variant', 'part'], load));
  $effect(() => { if (!lookups.boxes.length) loadLookups().catch(() => {}); });

  // the places grouped by box, in the order the server sends them
  const groups = $derived.by(() => {
    if (!data) return [];
    const totals = new Map(data.kisten.map((k) => [k.kiste_id ?? 0, k]));
    const out = [];
    for (const p of data.plaetze) {
      const key = p.kiste_id ?? 0;
      let g = out.at(-1);
      if (!g || g.key !== key) { g = { key, name: p.kiste, total: totals.get(key), rows: [] }; out.push(g); }
      g.rows.push(p);
    }
    return out;
  });

  const source = (p) => p.preis_quelle === 'variante' ? t('inventory.src_variant')
    : p.preis_quelle === 'angebot' ? (p.lieferant ? t('inventory.src_offer_from', { name: p.lieferant }) : t('inventory.src_offer'))
    : t('inventory.src_none');
  const coverage = (s) => t('inventory.coverage', { pct: percent(s.abdeckung), n: qty(s.plaetze_bepreist), of: qty(s.plaetze) });

  async function csv() {
    busy = true;
    try {
      const res = await api.raw(`/stock/value.csv${qs(params())}`);
      const blob = await res.blob();
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      // the local date (toISOString would give the UTC date, a day off around midnight)
      const d = new Date();
      const pad = (n) => String(n).padStart(2, '0');
      a.download = `inventur-${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}.csv`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 10000);
    } catch (e) { fail(e); } finally { busy = false; }
  }

  function count(p) {
    countEntry = { ...p, id: p.bauteilkiste_id };
    countOpen = true;
  }
</script>

<div class="page">
  <header class="head">
    <h1>{t('inventory.title')}</h1>
    <label class="field">
      <span class="small muted">{t('storage.box')}</span>
      <select bind:value={kiste} aria-label={t('storage.box')}>
        <option value="">{t('inventory.all_boxes')}</option>
        <option value="0">{t('storage.without_box')}</option>
        {#each lookups.boxes as b (b.id)}<option value={String(b.id)}>{b.bezeichnung}{b.nummer ? ` (${b.nummer})` : ''}</option>{/each}
      </select>
    </label>
    <div class="seg" role="group" aria-label={t('inventory.filter')}>
      <button type="button" class:on={!filter} aria-pressed={!filter} onclick={() => (filter = '')}>{t('inventory.all')}</button>
      <button type="button" class:on={filter === 'ohne_preis'} aria-pressed={filter === 'ohne_preis'} onclick={() => (filter = 'ohne_preis')}>{t('inventory.missing_price')}</button>
      <button type="button" class:on={filter === 'nicht_gezaehlt'} aria-pressed={filter === 'nicht_gezaehlt'} onclick={() => (filter = 'nicht_gezaehlt')}>{t('inventory.not_counted')}</button>
    </div>
    {#if filter === 'nicht_gezaehlt'}
      <label class="field">
        <span class="small muted">{t('inventory.since')}</span>
        <input type="date" bind:value={seit} title={t('inventory.since_hint')} />
      </label>
    {/if}
    <span class="grow"></span>
    <button class="btn" onclick={csv} disabled={busy || !data?.plaetze.length}>{t('inventory.csv')}</button>
  </header>

  {#if data}
    <p class="sum">
      {filter ? t('inventory.total_filtered') : t('inventory.total')} <strong class="mono">{euro(data.summe.wert)}</strong>
      <span class="muted">· {qty(data.summe.stueck)} {t('storage.pieces')} · {coverage(data.summe)}</span>
    </p>
    <p class="muted small">{t('inventory.price_rule')}</p>
    {#if data.plaetze.length}
      <section class="panel">
        <table class="data inv">
          <thead><tr>
            <th>{t('storage.compartment')}</th><th>{t('parts.title')}</th><th>{t('variant.name')}</th>
            <th class="num">{t('storage.quantity')}</th><th class="num">{t('inventory.piece_price')}</th><th>{t('inventory.source')}</th>
            <th class="num">{t('inventory.value')}</th><th>{t('inventory.last_count')}</th><th></th>
          </tr></thead>
          {#each groups as g (g.key)}
            <tbody>
              <tr class="boxhead">
                <th colspan="6" scope="rowgroup">{g.name ?? t('storage.without_box')} <span class="muted small">{g.total ? coverage(g.total) : ''}</span></th>
                <th class="num mono">{euro(g.total?.wert ?? 0)}</th><th colspan="2"></th>
              </tr>
              {#each g.rows as p (p.bauteilkiste_id)}
                <tr class:nopr={p.preis_quelle === 'keine' && p.menge > 0}>
                  <td class="mono">{p.lagernr ?? ''}</td>
                  <td>{#if p.bauteil_id}<a href={`#/parts/${p.bauteil_id}`} onclick={partClick(p.bauteil_id, load)}><strong>{p.bauteil}</strong></a>{/if}</td>
                  <td>{p.variante ?? ''} <span class="muted">{p.gehause ?? ''}</span></td>
                  <td class="num mono">{qty(p.menge)}</td>
                  <td class="num mono">{p.preis_stueck != null ? money(p.preis_stueck) : ''}</td>
                  <td class="small" class:muted={p.preis_quelle !== 'keine'} class:warn={p.preis_quelle === 'keine'}>{source(p)}</td>
                  <td class="num mono strong">{p.preis_stueck != null ? euro(p.wert) : ''}</td>
                  <td class="small">{p.inventur ? date(p.inventur) : t('inventory.never')}</td>
                  <td class="num"><button class="btn small quiet" onclick={() => count(p)}>{t('storage.count')}</button></td>
                </tr>
              {/each}
            </tbody>
          {/each}
        </table>
      </section>
    {:else}
      <p class="empty">{t('inventory.empty')}</p>
    {/if}
  {:else}
    <p class="muted">{t('common.loading')}</p>
  {/if}
</div>

<StockDialog bind:open={countOpen} mode="count" entry={countEntry} boxes={lookups.boxes} ondone={load} />

<style>
  .page { padding: var(--s5); display: grid; gap: var(--s3); max-width: 1400px; align-content: start; }
  .head { display: flex; gap: var(--s4); align-items: end; flex-wrap: wrap; }
  .head h1 { margin: 0 var(--s4) 0 0; }
  .field { display: grid; gap: 2px; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 6px var(--s4); cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; font-weight: 700; }
  .sum { margin: 0; }
  .sum strong { font-size: 1.3rem; }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  .inv .boxhead th { background: var(--bench); text-align: left; padding-top: var(--s3); border-top: 2px solid var(--line-2); }
  .inv .boxhead th.num { text-align: right; }
  .warn { color: #7a5408; }
  tr.nopr { background: var(--amber-tint); }
</style>
