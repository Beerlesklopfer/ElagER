<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Search at a shop (GET /api/shops/<shop>/search, DigiKey or Mouser):
  // manufacturer part number, description; every hit with manufacturer,
  // package, stock at the shop and the price breaks of the proposed packaging.
  // `onpick(product)` takes one; nothing is written here. Each search costs one
  // of the shop's ~1000 calls a day (answers are kept 24 h on the server).
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty, money } from '../lib/format.js';
  import { variationOf, productKey } from '../lib/shops.js';
  import { shopName } from '../lib/shops.svelte.js';

  let { shop = 'digikey', query = '', onpick, picked = null, pickLabel = null } = $props();
  const name = $derived(shopName(shop));
  let q = $state('');
  let busy = $state(false);
  let error = $state('');
  let result = $state(null);
  // the start text follows the caller until the user searched once
  let searched = $state(false);
  $effect(() => { if (!searched) q = query; });

  async function search(e) {
    e?.preventDefault();
    if (!q.trim() || busy) return;
    busy = true;
    searched = true;
    error = '';
    try {
      result = await api.get(`/shops/${encodeURIComponent(shop)}/search${qs({ q: q.trim(), limit: 20 })}`);
    } catch (err) { error = err.message; result = null; }
    busy = false;
  }
  // the packaging a hit is shown with: the proposal, else the first with prices
  const shown = (p) => variationOf(p, p.suggestion?.order_no) ?? p.variations?.find((v) => v.breaks?.length) ?? null;
  const breaks = (v) => (v?.breaks ?? []).slice(0, 5).map((b) => `${qty(b.qty)}: ${money(b.unit_price)}`).join(' · ');
</script>

<div class="dks">
  <form class="row" onsubmit={search}>
    <input type="search" class="grow" bind:value={q} placeholder={t('shops.search_placeholder', { shop: name })} aria-label={t('shops.search_placeholder', { shop: name })} maxlength="250" />
    <button class="btn" type="submit" disabled={busy || !q.trim()}>{busy ? t('common.loading') : t('shops.search')}</button>
  </form>
  {#if error}<p class="err" role="alert">{error}</p>{/if}
  {#if result}
    <p class="muted small">{t('shops.found', { n: qty(result.products.length), total: qty(result.total) })} · {t('shops.net_hint', { cur: result.products.find((p) => p.currency)?.currency ?? 'EUR' })}{#if result.cached} · {t('shops.cached')}{/if}</p>
    {#if result.products.length}
      <div class="scroll">
        <table class="data">
          <thead><tr><th>{t('shops.mpn')}</th><th>{t('shops.package')}</th><th class="num">{t('shops.stock', { shop: name })}</th><th>{t('shops.breaks')}</th><th></th></tr></thead>
          <tbody>
            {#each result.products as p (productKey(p))}
              {@const v = shown(p)}
              <tr class:sel={picked && picked === productKey(p)}>
                <td>
                  <strong class="mono">{p.mpn}</strong> <span class="muted">{p.manufacturer ?? ''}</span>
                  {#if p.discontinued}<span class="chip warn">{t('shops.discontinued')}</span>{/if}
                  {#if p.currency && p.currency !== 'EUR'}<span class="chip warn">{t('shops.not_eur', { cur: p.currency })}</span>{/if}
                  <div class="small muted">{p.description ?? ''}</div>
                  <div class="small links">
                    {#if p.product_url}<a href={p.product_url} target="_blank" rel="noopener noreferrer">{t('shops.product_page')} ↗</a>{/if}
                    {#if p.datasheet_url}<a href={p.datasheet_url} target="_blank" rel="noopener noreferrer">{t('common.datasheet')} ↗</a>{/if}
                  </div>
                </td>
                <td class="small">{p.supplier_package ?? p.package ?? '—'}{#if p.smd === true} <span class="chip">SMD</span>{:else if p.smd === false} <span class="chip">THT</span>{/if}</td>
                <td class="num mono">{p.stock == null ? '—' : qty(p.stock)}</td>
                <td class="small mono">{#if v}<div>{v.order_no}{#if v.packaging} · {v.packaging}{/if}</div><div>{breaks(v)}</div>{:else}—{/if}</td>
                <td><button class="btn small" type="button" onclick={() => onpick?.(p)}>{pickLabel ?? t('shops.pick')}</button></td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}
      <p class="empty">{t('shops.none', { shop: name })}</p>
    {/if}
  {/if}
</div>

<style>
  .dks { display: grid; gap: var(--s2); min-width: 0; }
  .row { display: flex; gap: var(--s2); align-items: center; }
  .grow { flex: 1; min-width: 0; }
  .scroll { max-height: 46vh; overflow: auto; }
  .links { display: flex; gap: var(--s3); }
  tr.sel td { background: var(--copper-tint); }
  .err { color: var(--danger, #b00020); margin: 0; }
</style>
