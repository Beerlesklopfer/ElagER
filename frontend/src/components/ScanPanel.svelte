<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Result of "Read code" in the camera window, made for sorting a pile of bags fast:
  // a box label opens the box, a Kanban card says where the part goes back to (count or
  // put away there), a supplier's label shows the matching parts with a put-away button
  // prefilled with the label's quantity, an unknown label offers the AI chat or a new part.
  // Nothing is booked or created without the user.
  import { t } from '../lib/i18n.svelte.js';
  import { qty } from '../lib/format.js';
  import { go } from '../lib/router.svelte.js';
  import { api } from '../lib/api.js';
  import { scan, refreshHits } from '../lib/scan.svelte.js';
  import { chat, prefill } from '../lib/aichat.svelte.js';
  import PutAway from './PutAway.svelte';
  import StockDialog from './StockDialog.svelte';
  import ReserveRefill from './ReserveRefill.svelte';

  /** onleave: the camera window closes (before going to another page) */
  let { onleave } = $props();

  let putOpen = $state(false);
  let putBox = $state(null);
  let putPlaces = $state(['']);
  let putPreset = $state(null);
  let countOpen = $state(false);
  let countEntry = $state(null);
  let refillOpen = $state(false);
  let refillId = $state(null);
  let boxes = $state([]);
  /** variant id → chosen box / compartment for a part without a place */
  let newBox = $state({});
  let newFach = $state({});
  let flash = $state(false);

  // a new read flashes the result once
  let seen = 0;
  $effect(() => {
    if (scan.n !== seen) {
      seen = scan.n;
      flash = true;
      const tm = setTimeout(() => (flash = false), 450);
      return () => clearTimeout(tm);
    }
  });

  // continuous reading waits while the user is at the result: a booking dialog over it,
  // the mouse on it, or the focus in a field (box/compartment choice) or moved there by
  // keyboard; a button just clicked keeps no hold once the mouse has left
  let hoverIn = $state(false);
  let focusIn = $state(false);
  function focusin(e) { focusIn = !!e.target.matches?.('select, input, textarea, :focus-visible'); }
  function focusout(e) { if (!e.currentTarget.contains(e.relatedTarget)) focusIn = false; }
  $effect(() => {
    scan.paused = putOpen || countOpen || refillOpen || hoverIn || focusIn;
    return () => { scan.paused = false; };
  });
  // the result went away (cleared): no hold from it
  $effect(() => { if (!scan.hits.length) { hoverIn = false; focusIn = false; } });

  const label = (h) => (h.meaning.kind === 'label' ? h.meaning : null);
  const needsBoxes = $derived(scan.hits.some((h) => h.candidates.some((c) => !c.places.length)));
  $effect(() => {
    if (needsBoxes && !boxes.length) api.get('/boxes').then((b) => (boxes = b)).catch(() => {});
  });

  function summary(h) {
    const l = label(h);
    if (h.meaning.kind === 'variant') return t('scan.kanban');
    if (h.meaning.kind === 'project') return t('scan.project_label');
    if (h.meaning.kind === 'reserve') return t('scan.reserve');
    if (l) {
      return [l.supplier, l.mpn, l.supplier_pn && l.supplier_pn !== l.mpn ? l.supplier_pn : null, l.quantity != null ? `${qty(l.quantity)} ${t('assign.pcs')}` : null]
        .filter(Boolean).join(' · ');
    }
    return h.meaning.text ?? h.text;
  }
  const where = (p) => p.lagernr ? t('scan.back_to', { box: p.kiste ?? t('storage.without_box'), fach: p.lagernr }) : t('scan.back_to_box', { box: p.kiste ?? t('storage.without_box') });
  const variantText = (c) => [c.variant, c.gehause, c.hersteller, c.artikelnr].filter(Boolean).join(' · ');

  function putaway(h, c, p) {
    putBox = { id: p.kiste_id, bezeichnung: p.kiste };
    putPlaces = [p.lagernr ?? ''];
    putPreset = { part_id: c.part_id, variant_id: c.variant_id, quantity: label(h)?.quantity ?? null };
    putOpen = true;
  }
  function putawayNew(h, c) {
    const b = boxes.find((x) => x.id === Number(newBox[c.variant_id]));
    if (!b) return;
    putaway(h, c, { kiste_id: b.id, kiste: b.bezeichnung, lagernr: (newFach[c.variant_id] ?? '').trim() || null });
  }
  function count(c, p) {
    countEntry = { id: p.id, kiste_id: p.kiste_id, kiste: p.kiste, lagernr: p.lagernr, menge: p.menge, variante: [c.part, c.variant].filter(Boolean).join(' ') };
    countOpen = true;
  }
  // a booking anywhere (this panel, the storage view, the part window, the AI chat's
  // put-away) shows the new stock here: a count never starts from an old number
  function done() { window.dispatchEvent(new Event('elager:stock')); }
  $effect(() => {
    const on = () => refreshHits();
    window.addEventListener('elager:stock', on);
    return () => window.removeEventListener('elager:stock', on);
  });
  // a closed dialog gives the focus back to the button that opened it; there Enter or
  // Space (the camera window's "read now") would open the booking again: let it go
  let resEl = $state();
  let wasOpen = false;
  $effect(() => {
    const now = putOpen || countOpen || refillOpen;
    if (wasOpen && !now) {
      setTimeout(() => {
        const a = document.activeElement;
        if (a?.tagName === 'BUTTON' && resEl?.contains(a)) a.blur();
      }, 0);
    }
    wasOpen = now;
  });
  function refill(id) { refillId = id; refillOpen = true; }
  function openBox(id) { onleave?.(); go('storage', id); }
  function openProject(id) { onleave?.(); go('projects', id); }
  function openPart(id) { onleave?.(); go('parts', id); }
  function askAi(h) {
    const l = label(h);
    if (!l) { prefill(t('scan.ai_plain', { text: h.meaning.text ?? h.text })); return; }
    const fields = [l.supplier && `${t('scan.supplier')}: ${l.supplier}`, l.mpn && `${t('scan.mpn')}: ${l.mpn}`, l.supplier_pn && `${t('scan.order_no')}: ${l.supplier_pn}`, l.manufacturer && `${t('scan.manufacturer')}: ${l.manufacturer}`, l.quantity != null && `${t('common.quantity')}: ${qty(l.quantity)}`];
    prefill(`${t('scan.ai_label')}: ${fields.filter(Boolean).join('; ')}`);
  }
  function newPart(h) {
    const l = label(h);
    onleave?.();
    go('parts', null, { new: l?.mpn || l?.supplier_pn || h.meaning.text || h.text });
  }
</script>

{#if scan.hits.length}
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions (hover and focus only pause continuous reading) -->
  <section class="scanres" bind:this={resEl} class:flash aria-live="polite" aria-label={t('scan.result')}
    onpointerenter={(e) => { if (e.pointerType !== 'touch') hoverIn = true; }} onpointerleave={() => (hoverIn = false)} onfocusin={focusin} onfocusout={focusout}>
    {#each scan.hits.slice(0, 4) as h, hi (hi + h.text)}
      <div class="hit">
        <div class="code"><span class="chip">{h.format}</span> <span class="sum">{summary(h)}</span></div>
        {#if h.meaning.kind === 'box'}
          {#if h.box}
            <div class="where big">{t('scan.box', { box: h.box.bezeichnung })}{#if h.box.lagerort} <span class="muted small">{h.box.lagerort}</span>{/if}</div>
            <div><button type="button" class="btn primary" onclick={() => openBox(h.box.id)}>{t('scan.open_box')}</button></div>
          {:else}
            <p class="bad">{t('scan.box_unknown', { id: h.meaning.id })}</p>
          {/if}
        {:else if h.meaning.kind === 'reserve'}
          {#if h.reserve}
            {@const r = h.reserve}
            <div class="cand">
              <div class="title">
                {#if r.bauteil_id}<button type="button" class="link" onclick={() => openPart(r.bauteil_id)}><strong>{r.bauteil}</strong></button>{:else}<strong>{r.bauteil}</strong>{/if}
                <span class="muted small">{r.variante}</span>
                <span class="stock"><span class="mono">{qty(r.menge)}</span> {t('assign.pcs')}</span>
              </div>
              {#if r.stammplatz}
                <div class="place">
                  <span class="where big">{where(r.stammplatz)}</span>
                  <span class="muted">{qty(r.stammplatz.menge)}{#if r.hoechstmenge != null} / {qty(r.hoechstmenge)}{/if} {t('assign.pcs')}</span>
                  <span class="acts"><button type="button" class="btn small primary" onclick={() => refill(r.id)}>{t('reserve.refill')}{#if r.vorschlag > 0} {qty(r.vorschlag)}{/if}</button></span>
                </div>
              {:else}
                <p class="bad">{t('reserve.no_home')}</p>
              {/if}
            </div>
          {:else}
            <p class="bad">{t('reserve.unknown', { id: h.meaning.id })}</p>
          {/if}
        {:else if h.meaning.kind === 'project'}
          {#if h.project}
            <div class="where big">{t('scan.project', { project: h.project.bezeichnung })}</div>
            <div><button type="button" class="btn primary" onclick={() => openProject(h.project.id)}>{t('scan.open_project')}</button></div>
          {:else}
            <p class="bad">{t('scan.project_unknown', { id: h.meaning.id })}</p>
          {/if}
        {:else}
          {#each h.candidates.slice(0, 5) as c (c.variant_id)}
            <div class="cand">
              <div class="title">
                <button type="button" class="link" onclick={() => openPart(c.part_id)}><strong>{c.part}</strong></button>
                <span class="muted small">{variantText(c)}</span>
                <span class="stock"><span class="mono">{qty(c.menge)}</span> {t('assign.pcs')}</span>
                {#if h.meaning.kind !== 'variant'}<span class="chip">{t(`scan.matched_${c.matched}`)}</span>{/if}
              </div>
              {#each c.places as p (p.id)}
                <div class="place">
                  <span class="where big">{where(p)}</span>
                  <span class="muted">{qty(p.menge)} {t('assign.pcs')}</span>
                  <span class="acts">
                    <button type="button" class="btn small" onclick={() => count(c, p)}>{t('scan.count')}</button>
                    {#if p.kiste_id}<button type="button" class="btn small primary" onclick={() => putaway(h, c, p)}>{t('putaway.title')}{#if label(h)?.quantity != null} {qty(label(h).quantity)}{/if}</button>{/if}
                  </span>
                </div>
              {:else}
                <div class="place">
                  <span class="muted">{t('scan.no_place')}</span>
                  <select bind:value={newBox[c.variant_id]} aria-label={t('storage.box')}>
                    <option value={undefined}>{t('common.choose')}</option>
                    {#each boxes as b (b.id)}<option value={b.id}>{b.bezeichnung}</option>{/each}
                  </select>
                  <input class="fach" type="text" bind:value={newFach[c.variant_id]} placeholder={t('storage.compartment')} aria-label={t('storage.compartment')} />
                  <button type="button" class="btn small primary" disabled={!newBox[c.variant_id]} onclick={() => putawayNew(h, c)}>{t('putaway.title')}</button>
                </div>
              {/each}
            </div>
          {:else}
            <div class="none">
              <p>{h.meaning.kind === 'variant' ? t('scan.variant_unknown', { id: h.meaning.id }) : t('scan.no_match')}</p>
              {#if label(h)}
                <dl>
                  {#if label(h).mpn}<dt>{t('scan.mpn')}</dt><dd class="mono">{label(h).mpn}</dd>{/if}
                  {#if label(h).supplier_pn}<dt>{t('scan.order_no')}</dt><dd class="mono">{label(h).supplier_pn}</dd>{/if}
                  {#if label(h).customer_pn}<dt>{t('scan.customer_pn')}</dt><dd class="mono">{label(h).customer_pn}</dd>{/if}
                  {#if label(h).manufacturer}<dt>{t('scan.manufacturer')}</dt><dd>{label(h).manufacturer}</dd>{/if}
                  {#if label(h).quantity != null}<dt>{t('common.quantity')}</dt><dd class="mono">{qty(label(h).quantity)}</dd>{/if}
                </dl>
              {/if}
              {#if h.meaning.kind !== 'variant'}
                <div class="acts">
                  {#if chat.loaded && chat.endpoints.length}<button type="button" class="btn small" onclick={() => askAi(h)}>{t('scan.ask_ai')}</button>{/if}
                  <button type="button" class="btn small" onclick={() => newPart(h)}>{t('scan.new_part')}</button>
                </div>
              {/if}
            </div>
          {/each}
          {#if h.candidates.length > 5}<p class="muted small">{t('scan.more', { n: h.candidates.length - 5 })}</p>{/if}
        {/if}
      </div>
    {/each}
  </section>
{/if}

{#if putBox}<PutAway bind:open={putOpen} box={putBox} places={putPlaces} preset={putPreset} ondone={done} />{/if}
<StockDialog bind:open={countOpen} mode="count" entry={countEntry} />
<ReserveRefill bind:open={refillOpen} id={refillId} />

<style>
  .scanres { display: grid; gap: var(--s2); padding: var(--s2) var(--s3); border: 2px solid var(--line); border-radius: var(--r-m); background: #fff; transition: border-color 0.3s, background 0.3s; }
  .scanres.flash { border-color: var(--copper-2); background: var(--copper-tint); transition: none; }
  .hit { display: grid; gap: var(--s2); }
  .hit + .hit { border-top: 1px solid var(--line); padding-top: var(--s2); }
  .code { display: flex; gap: var(--s2); align-items: baseline; flex-wrap: wrap; }
  .sum { font-family: var(--mono); overflow-wrap: anywhere; }
  .cand { display: grid; gap: 0.3rem; }
  .title { display: flex; gap: var(--s2); align-items: baseline; flex-wrap: wrap; }
  .title .stock { margin-left: auto; white-space: nowrap; }
  .title .stock .mono { font-size: 1.25rem; font-weight: 700; }
  .place { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; padding-left: var(--s3); }
  .where.big { font-size: 1.35rem; font-weight: 700; color: var(--ink-1, inherit); }
  .acts { display: flex; gap: var(--s2); margin-left: auto; }
  .fach { width: 6em; }
  .none dl { display: grid; grid-template-columns: auto 1fr; gap: 0.1rem var(--s3); margin: 0; }
  .none dt { color: var(--ink-3); }
  .none dd { margin: 0; }
  .none p { margin: 0 0 0.3rem; }
  .link { background: none; border: 0; padding: 0; font: inherit; color: inherit; cursor: pointer; text-align: left; }
  .link:hover { text-decoration: underline; }
  .bad { color: var(--red); }
</style>
