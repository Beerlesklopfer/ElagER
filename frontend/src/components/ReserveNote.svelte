<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Under a place's stock: its maximum quantity, its reserve places in the reserve store
  // (with a refill button each) or, on a reserve place, the home place it refills.
  import { t } from '../lib/i18n.svelte.js';
  import { qty } from '../lib/format.js';

  /** e: a storage place as the server lists it (hoechstmenge, reserve, stammplatz); onrefill(reserve place id) */
  let { e, onrefill } = $props();
  const where = (p) => [p.kiste ?? t('storage.without_box'), p.lagernr ? `${t('storage.compartment')} ${p.lagernr}` : ''].filter(Boolean).join(' · ');
</script>

{#if e.hoechstmenge != null}<div class="muted small">{t('storage.max_short')} {qty(e.hoechstmenge)}</div>{/if}
{#each e.reserve ?? [] as r (r.id)}
  <div class="small res">{t('reserve.in_reserve', { n: qty(r.menge), where: where(r) })}
    {#if r.menge > 0}<button type="button" class="btn small quiet" onclick={() => onrefill?.(r.id)}>{t('reserve.refill')}</button>{/if}</div>
{/each}
{#if e.stammplatz}
  <div class="small res">{t('reserve.for_home', { where: where(e.stammplatz) })}
    {#if e.menge > 0}<button type="button" class="btn small quiet" onclick={() => onrefill?.(e.id)}>{t('reserve.refill')}</button>{/if}</div>
{/if}

<style>
  .res { color: var(--ink-3); font-family: var(--sans, inherit); white-space: nowrap; }
</style>
