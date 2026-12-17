<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { partClick } from '../lib/partpopup.svelte.js';
  // Summed bill of materials (Summenstückliste): one line per part variant for N boards,
  // with stock, shortfall and the cheapest supplier offer; CSV export for ordering.
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { session } from '../lib/session.svelte.js';
  import { qty, money } from '../lib/format.js';
  import { fail } from '../lib/toast.svelte.js';
  import PartAssign from './PartAssign.svelte';

  // line: main or a variant (its own BOM)
  let { projectId, boards = 1, name = '', locked = false, line = 'main', onassigned } = $props();
  let assignOpen = $state(false);
  let assignTarget = $state(null);
  function assignLine(l) {
    assignTarget = { positions: l.positions, label: l.designators.join(', '), query: l.werte[0] ?? l.bauteil, gehause: l.gehause, variantId: null };
    assignOpen = true;
  }
  const assigned = () => { reload(); onassigned?.(); };

  let sum = $state(null);
  let req = 0;
  // bumped after a part was edited in its popup: load the summary again
  let version = $state(0);
  const reload = () => version++;
  let timer;
  $effect(() => {
    const id = projectId, n = Number(boards);
    version;
    clearTimeout(timer);
    if (!id || !(n > 0)) return;
    timer = setTimeout(() => {
      const k = ++req;
      api.get(`/projects/${id}/summary${qs({ quantity: n, line: line === 'main' ? null : line })}`)
        .then((r) => { if (k === req) sum = r; })
        .catch((e) => { if (k === req) fail(e); });
    }, 250);
    return () => clearTimeout(timer);
  });

  const pkg = (l) => [l.variante, l.gehause].filter(Boolean).join(' ');

  // CSV the local spreadsheet opens directly: ';' and the locale's decimal comma where used
  function csv() {
    const dec = (1.5).toLocaleString(session.lang).includes(',') ? ',' : '.';
    const num = (v) => (v === null || v === undefined ? '' : String(Math.round(v * 10000) / 10000).replace('.', dec));
    const cell = (v) => { const s = String(v ?? ''); return /[;"\n]/.test(s) ? `"${s.replace(/"/g, '""')}"` : s; };
    const head = ['parts.title', 'projects.package', 'projects.value', 'projects.designator', 'sum.per_board', 'sum.total',
      'projects.available', 'projects.missing', 'sum.supplier', 'sum.order_no', 'sum.piece_price', 'sum.order_qty', 'sum.cost'].map(t);
    const rows = sum.lines.map((l) => [l.bauteil, pkg(l), l.werte.join(', '), l.designators.join(', '), num(l.per_board), num(l.need),
      num(l.available), num(l.missing), l.lieferant, l.bestellnr, num(l.piece_price), num(l.order_qty), num(l.cost)]);
    const text = '﻿' + [head, ...rows].map((r) => r.map(cell).join(';')).join('\r\n') + '\r\n';
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([text], { type: 'text/csv;charset=utf-8' }));
    a.download = `${(name || 'projekt').replace(/[\\/:*?"<>|]+/g, '_')}-summenstueckliste-${sum.quantity}.csv`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  }
</script>

<div class="row">
  <h2 class="grow">{t('sum.title')} <span class="muted small">{t('sum.for_boards', { n: qty(boards) })}</span></h2>
  <button class="btn" disabled={!sum?.lines.length} onclick={csv}>{t('sum.csv')}</button>
</div>

{#if sum?.lines.length}
  <table class="data">
    <thead>
      <tr>
        <th>{t('parts.title')}</th><th>{t('projects.package')}</th><th>{t('projects.value')}</th><th>{t('projects.designator')}</th>
        <th class="num">{t('sum.per_board')}</th><th class="num">{t('sum.total')}</th><th class="num">{t('projects.available')}</th>
        <th class="num">{t('projects.missing')}</th><th>{t('sum.supplier')}</th><th>{t('sum.order_no')}</th>
        <th class="num">{t('sum.piece_price')}</th><th class="num">{t('sum.order_qty')}</th><th class="num">{t('sum.cost')}</th>
      </tr>
    </thead>
    <tbody>
      {#each sum.lines as l, i (l.variante_id != null ? `v${l.variante_id}` : `x${i}`)}
        <tr class:unlinked={!l.variante_id}>
          <td>{#if l.bauteil_id}<a href={`#/parts/${l.bauteil_id}`} onclick={partClick(l.bauteil_id, reload)}>{l.bauteil}</a>{:else}{l.bauteil}{/if}{#if !locked && !l.variante_id && l.positions?.length} <button class="btn small quiet" onclick={() => assignLine(l)}>{t('assign.action')}</button>{/if}</td>
          <td class="muted">{pkg(l)}</td>
          <td class="small">{l.werte.join(', ')}</td>
          <td class="mono small refs">{l.designators.join(', ')}</td>
          <td class="num mono">{qty(l.per_board)}</td>
          <td class="num mono">{qty(l.need)}</td>
          <td class="num mono">{l.variante_id ? qty(l.available) : ''}</td>
          <td class="num mono" class:miss={l.missing > 0}>{l.missing > 0 ? qty(l.missing) : ''}</td>
          <td>{l.lieferant ?? (l.missing > 0 ? '—' : '')}</td>
          <td class="mono small">{l.bestellnr ?? ''}</td>
          <td class="num mono">{money(l.piece_price)}</td>
          <td class="num mono">{l.order_qty ? qty(l.order_qty) : ''}</td>
          <td class="num mono">{money(l.cost)}</td>
        </tr>
      {/each}
    </tbody>
    <tfoot>
      <tr>
        <td colspan="12">{t('sum.total_cost')}{#if sum.without_offer} <span class="muted small">{t('sum.without_offer', { n: sum.without_offer })}</span>{/if}</td>
        <td class="num mono"><strong>{money(sum.total_cost)}</strong></td>
      </tr>
    </tfoot>
  </table>
{:else if sum}
  <p class="empty">{t('projects.no_positions')}</p>
{/if}

<PartAssign bind:open={assignOpen} {projectId} {line} target={assignTarget} onassigned={assigned} />

<style>
  .miss { color: var(--red); font-weight: 700; }
  tr.unlinked td { color: var(--ink-3); }
  .refs { max-width: 18rem; }
  tfoot td { border-top: 2px solid var(--line-2); padding-top: var(--s2); }
</style>
