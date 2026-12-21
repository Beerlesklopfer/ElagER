<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // "Bei DigiKey/Mouser suchen" in the supplier tab of a part: search, pick a
  // hit, choose variant, packaging, price break and pack size, then store it as
  // a supplier offer (POST /api/shops/<shop>/offer, right `bestellungen`). Only
  // the click writes; a missing shop address is created only after asking.
  // Prices in another currency than euro are shown but not taken over.
  import { untrack } from 'svelte';
  import Modal from './Modal.svelte';
  import ShopSearch from './ShopSearch.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { qty, money } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { variationOf, offerPreview, offerDefaults, productKey } from '../lib/shops.js';
  import { shopName } from '../lib/shops.svelte.js';

  let { open = $bindable(false), shop = 'digikey', part, onsaved } = $props();
  const name = $derived(shopName(shop));
  const vlabel = (v) => [v.bezeichnung, v.gehause, v.artikelnr].filter(Boolean).join(' · ') || v.info || `#${v.id}`;
  // start text: the manufacturer part number of the first variant, else name and package
  const startQuery = $derived.by(() => {
    const v = part?.varianten?.find((x) => x.artikelnr) ?? part?.varianten?.[0];
    return v?.artikelnr || [part?.bezeichnung, v?.gehause].filter(Boolean).join(' ');
  });
  let product = $state(null);
  let variantId = $state(null);
  let orderNo = $state('');
  let breakQty = $state(null);
  let pack = $state(1);
  let allBreaks = $state(false);
  let busy = $state(false);
  // reset only when the dialog opens, not when the part reloads meanwhile
  $effect(() => { if (open) untrack(() => { product = null; variantId = part?.varianten?.[0]?.id ?? null; }); });

  function pick(p) {
    product = p;
    const d = offerDefaults(p);
    orderNo = d.order_no;
    breakQty = d.break_qty;
    pack = d.pack;
    allBreaks = false;
    // the variant with this part number, if there is one
    const same = part?.varianten?.find((v) => v.artikelnr && v.artikelnr.toLowerCase() === p.mpn.toLowerCase());
    if (same) variantId = same.id;
  }
  const variation = $derived(variationOf(product, orderNo));
  // another packaging: its first break, the pack size stays
  function changePackaging() { breakQty = variation?.breaks?.[0]?.qty ?? null; }
  // offers are stored in euro only (the server refuses others as well)
  const notEur = $derived(!!product?.currency && product.currency !== 'EUR');
  const preview = $derived(variation && breakQty != null ? offerPreview(variation, breakQty, pack) : null);

  async function save(createSupplier = false) {
    if (!product || !variantId || busy) return;
    busy = true;
    try {
      const r = await api.post(`/shops/${encodeURIComponent(shop)}/offer`, { variant_id: variantId, order_no: orderNo, break_qty: allBreaks ? null : Number(breakQty), pack: Math.max(1, Math.floor(Number(pack) || 1)), all_breaks: allBreaks, create_supplier: createSupplier });
      toast(t('shops.offer_saved', { n: r.offers.length, shop: name }));
      open = false;
      onsaved?.();
    } catch (e) {
      busy = false;
      if (e.code === 'supplier_missing' && !createSupplier) {
        if (await ask({ title: t('shops.supplier_missing_title', { shop: name }), text: e.message, ok: t('shops.create_supplier') })) return save(true);
        return;
      }
      fail(e);
      return;
    }
    busy = false;
  }
</script>

<Modal bind:open title={t('shops.search_at', { shop: name })} width={980} name={`${shop}-offer`}>
  <ShopSearch {shop} query={startQuery} onpick={pick} picked={product ? productKey(product) : null} />
  {#if product}
    <section class="panel offer">
      <h3>{t('shops.offer_for', { mpn: product.mpn })}</h3>
      <div class="grid">
        <label class="field">{t('variant.name')}
          <select bind:value={variantId}>
            {#each part?.varianten ?? [] as v (v.id)}<option value={v.id}>{vlabel(v)}</option>{/each}
          </select>
        </label>
        <label class="field">{t('shops.packaging')}
          <select bind:value={orderNo} onchange={changePackaging}>
            {#each product.variations as v (v.order_no)}<option value={v.order_no} disabled={!v.breaks.length}>{v.order_no}{v.packaging ? ` · ${v.packaging}` : ''} · {t('shops.moq')} {qty(v.moq)}{v.marketplace ? ` · ${t('shops.marketplace')}` : ''}</option>{/each}
          </select>
        </label>
        <label class="field">{t('shops.break')}
          <select bind:value={breakQty} disabled={allBreaks}>
            {#each variation?.breaks ?? [] as b (b.qty)}<option value={b.qty}>{t('shops.from_pieces', { n: qty(b.qty) })} · {money(b.unit_price)} {product.currency}</option>{/each}
          </select>
        </label>
        <label class="field">{t('supplier.pack')}
          <input type="number" min="1" step="1" bind:value={pack} />
          {#if product.suggestion?.smd_rlc}<span class="hint">{t('shops.rlc_hint')}</span>{/if}
        </label>
      </div>
      <label class="check"><input type="checkbox" bind:checked={allBreaks} /> {t('shops.all_breaks')}</label>
      {#if preview && !allBreaks}
        <p class="small">{t('shops.preview', { price: money(preview.epreis), cur: product.currency, pack: qty(preview.vpemenge), from: qty(preview.epmenge) })}</p>
      {/if}
      {#if notEur}<p class="small warn" role="alert">{t('shops.not_eur', { cur: product.currency })}</p>{/if}
      {#if variation?.stock != null}<p class="small muted">{t('shops.stock_at', { n: qty(variation.stock), shop: name })}</p>{/if}
    </section>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="button" disabled={!product || notEur || !variantId || busy || (!allBreaks && breakQty == null)} onclick={() => save()}>{t('shops.take_offer')}</button>
  {/snippet}
</Modal>

<style>
  .offer { padding: var(--s3); display: grid; gap: var(--s2); }
  .offer h3 { margin: 0; font-size: 1rem; }
  .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: var(--s2) var(--s3); }
  .field { display: grid; gap: 4px; }
  .check { display: flex; gap: var(--s2); align-items: center; }
  .hint { color: var(--ink-3); font-size: 0.82rem; }
  .warn { color: var(--danger, #b00020); margin: 0; }
</style>
