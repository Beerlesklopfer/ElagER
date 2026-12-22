<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Under a variant's stock: what confirmed order confirmations (AB) reserve of it and
  // what is free (available less reserved), with the ABs (link, customer, pieces). Nothing
  // when nothing is reserved. Without the right for sales documents the server sends the
  // quantities only (no AB, no customer): then no list, only the sum.
  import { t } from '../lib/i18n.svelte.js';
  import { qty } from '../lib/format.js';

  /** r: a variant or storage place row (ab_reserviert, ab_frei, ab_auftraege); compact: no list, tooltip only */
  let { r, compact = false } = $props();
  const list = $derived(Array.isArray(r?.ab_auftraege) ? r.ab_auftraege : []);
  const named = $derived(list.filter((a) => a.kundenab_id > 0));
  const label = (a) => [a.nummer ?? `#${a.kundenab_id}`, a.kunde].filter(Boolean).join(' · ');
  const tip = $derived([t('reservation.hint'), ...named.map((a) => `${label(a)}: ${qty(a.menge)}`)].join('\n'));
</script>

{#if Number(r?.ab_reserviert) > 0}
  <div class="small resv" title={tip}>
    {t('reservation.reserved', { n: qty(r.ab_reserviert) })} · <span class:neg={Number(r.ab_frei) < 0}>{t('reservation.free', { n: qty(r.ab_frei) })}</span>
  </div>
  {#if !compact && named.length}
    <ul class="small abs">
      {#each named as a (a.kundenab_id)}
        <li><a href={`#/sales/abs/${a.kundenab_id}`}>{a.nummer ?? `#${a.kundenab_id}`}</a>{#if a.kunde} {a.kunde}{/if}: <span class="mono">{qty(a.menge)}</span></li>
      {/each}
    </ul>
  {/if}
{/if}

<style>
  .resv { color: var(--ink-3); font-family: var(--sans, inherit); white-space: nowrap; }
  .neg { color: var(--red); font-weight: 600; }
  .abs { list-style: none; margin: 0; padding: 0; font-family: var(--sans, inherit); color: var(--ink-3); text-align: right; }
</style>
