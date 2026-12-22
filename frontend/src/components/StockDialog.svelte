<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Book in / take out / stocktaking / move for one storage place or variant.
  import Modal from './Modal.svelte';
  import LabelPrint from './LabelPrint.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty } from '../lib/format.js';
  import { toast } from '../lib/toast.svelte.js';
  import { untrack, tick } from 'svelte';
  import { knownStock, parseAmount, initialAmount, scanGuard, splitAmount } from '../lib/stockinput.js';

  // variant mode (no entry): `variants` are the part's variants to choose from (a selector
  // appears with more than one), `places` its storage entries (to book onto an existing place)
  let { open = $bindable(false), mode = 'in', entry = null, variant = null, variants = [], places = [], boxes = [], ondone } = $props();

  // several instances can be on one page (storage view and part window): the button must name its own form

  const uid = $props.id();
  const formId = `stock-form-${uid}`;
  let amount = $state('');
  let reason = $state('');
  let boxId = $state(null);
  let compartment = $state('');
  let busy = $state(false);
  let input = $state();
  let error = $state(null);
  // variant mode: the chosen variant and the target ('e:<entry id>' = existing place,
  // 'k:<box id>' = new place in a box, '' = without box)
  let variantId = $state(null);
  let target = $state('');
  // the stock of the place as shown when the dialog opened (null: not known); a count
  // sends it along, so the server refuses it if the place holds another stock by now
  let seen = $state(null);
  // a barcode scanner typing into the dialog never books (see stockinput.js)
  const guard = scanGuard();
  // booking in onto a place with a maximum quantity: the rest goes into the reserve store
  // (split computed as on the server; the user may change it before booking)
  let splitOn = $state(true);
  let homeQty = $state('');
  let homeEdited = $state(false);
  let reserveTarget = $state(''); // 'r:<place>' existing reserve place, 'k:<box>' reserve box
  let reserveFach = $state('');
  // the reserve label offered after a split booking
  let labelOpen = $state(false);
  let labelOwner = $state(null);
  let labelDefaults = $state({});

  const variantMode = $derived(!entry && mode === 'in');
  // taking out: what confirmed order confirmations reserve of the variant (null: nothing).
  // Taking more than is free is allowed; the dialog only warns (the server warns again).
  let reserved = $state(null);
  let reservedReq = 0;
  $effect(() => {
    const vid = open && mode === 'out' ? entry?.bauteilvariante_id : null;
    untrack(() => {
      reserved = null;
      if (!vid) return;
      const n = ++reservedReq;
      api.get(`/stock/reservations?variant_id=${vid}`).then((r) => { if (n === reservedReq) reserved = r; }).catch(() => {});
    });
  });
  const overReserved = $derived(mode === 'out' && reserved && typed > 0 && typed > Number(reserved.frei));
  const reservedList = $derived((reserved?.auftraege ?? []).map((a) => (a.kundenab_id > 0 ? `${[a.nummer ?? `#${a.kundenab_id}`, a.kunde].filter(Boolean).join(' · ')}: ${qty(a.menge)}` : qty(a.menge))).join(', '));
  // the existing place booked in onto (the dialog's entry or the place chosen)
  const inPlace = $derived(mode !== 'in' ? null : entry ?? (target.startsWith('e:') ? places.find((e) => e.id === Number(target.slice(2))) ?? null : null));
  const maxOf = (e) => (e?.hoechstmenge === null || e?.hoechstmenge === undefined || e?.hoechstmenge === '' ? null : Number(e.hoechstmenge));
  const typed = $derived(parseAmount(amount));
  const proposed = $derived(inPlace && typed > 0 ? splitAmount(inPlace.menge ?? 0, maxOf(inPlace), typed) : null);
  // the split shows when the place cannot take everything
  const needsSplit = $derived(!!proposed && proposed.reserve > 0);
  const reservePlaces = $derived(inPlace?.reserve ?? []);
  const reserveBoxes = $derived(boxes.filter((b) => b.reservelager));
  const homeN = $derived(homeEdited ? parseAmount(homeQty) : proposed?.home ?? null);
  const reserveN = $derived(typed != null && homeN != null ? Math.round((typed - homeN) * 1000) / 1000 : null);
  const placeShort = (p) => [p.kiste ?? t('storage.without_box'), p.lagernr ? `${t('storage.compartment')} ${p.lagernr}` : ''].filter(Boolean).join(' · ');
  $effect(() => {
    // a new quantity or place: the proposal again, its reserve place first
    if (!homeEdited) homeQty = proposed ? String(proposed.home) : '';
  });
  $effect(() => {
    const id = inPlace?.id;
    untrack(() => {
      const first = (inPlace?.reserve ?? [])[0];
      const rb = boxes.filter((b) => b.reservelager);
      reserveTarget = first ? `r:${first.id}` : rb.length === 1 ? `k:${rb[0].id}` : '';
      reserveFach = '';
      homeEdited = false;
      return id;
    });
  });
  const vlabel = (v) => [v.bezeichnung, v.gehause, v.artikelnr].filter(Boolean).join(' · ') || v.info || `#${v.id}`;
  const variantList = $derived(variants.length ? variants : variant ? [variant] : []);
  const chosen = $derived(variantList.find((v) => v.id === variantId) ?? null);
  const ownPlaces = $derived(variantId == null ? [] : places.filter((e) => e.bauteilvariante_id === variantId));
  // a place without box that exists already is listed among the existing ones
  const hasLoose = $derived(ownPlaces.some((e) => !e.kiste_id));
  const placeLabel = (e) => [e.kiste ?? t('storage.without_box'), e.lagernr ? `${t('storage.compartment')} ${e.lagernr}` : '', `${t('storage.quantity')} ${qty(e.menge)}`].filter(Boolean).join(' · ');
  // an existing place first: never a reserve place (it is refilled from, not booked
  // into); a home place with reserve or maximum before others, then the most stock
  function defaultTarget(vid) {
    const own = places.filter((e) => e.bauteilvariante_id === vid && e.stammplatz_id == null);
    if (!own.length) return '';
    const home = (e) => (e.reserve?.length ? 2 : 0) + (maxOf(e) != null ? 1 : 0);
    const best = own.reduce((a, b) => (home(b) > home(a) || (home(b) === home(a) && (b.menge ?? 0) > (a.menge ?? 0)) ? b : a));
    return `e:${best.id}`;
  }

  $effect(() => {
    if (open) {
      untrack(() => {
        // a count starts empty: only a number the user typed is booked (one Enter used to
        // confirm the prefilled stock, a missing one as 0); a move takes the whole place
        // by default (also an empty one, which has nothing to book)
        amount = initialAmount(mode, entry);
        seen = knownStock(entry);
        guard.reset();
        reason = '';
        boxId = entry?.kiste_id ?? null;
        compartment = '';
        error = null;
        // with several variants nothing is preselected: the user has to pick one
        variantId = variant?.id ?? (variantList.length === 1 ? variantList[0].id : null);
        target = variantId == null ? '' : defaultTarget(variantId);
        splitOn = true;
        homeEdited = false;
      });
      // the quantity selected once Modal has shown the dialog and the value is on screen:
      // right after this update, still in the same task, never later by a timer, which
      // could take the focus from a field the user (or a test) already went on to and
      // send the next keys into the quantity (the flaky transfer of the browser tests)
      tick().then(() => { if (open) input?.select(); });
    }
  });
  function pickVariant(vid) {
    variantId = vid;
    target = vid == null ? '' : defaultTarget(vid);
    error = null;
  }

  const title = $derived(
    { in: t('storage.book_in'), out: t('storage.book_out'), count: t('storage.count'), move: t('storage.transfer') }[mode],
  );

  // scanned text in a field: nothing is booked, the fields are cleared
  function rejectScan() {
    amount = '';
    reason = '';
    guard.reset();
    error = t('storage.scan_rejected');
    setTimeout(() => input?.focus(), 0);
  }
  // Enter books only from the quantity field and never after scanner input
  function keydown(e) {
    if (e.isComposing) return;
    const scanned = guard.key(e.key, e.timeStamp);
    if (e.key !== 'Enter' || e.target?.tagName !== 'INPUT') return;
    if (scanned) { e.preventDefault(); rejectScan(); }
    else if (e.target !== input) { e.preventDefault(); input?.focus(); input?.select(); }
  }

  async function submit(e) {
    e.preventDefault();
    // one booking at a time (Enter while the first one is on its way)
    if (busy) return;
    if (guard.scanned) { rejectScan(); return; }
    const n = parseAmount(amount);
    // moving the whole place (stock 0 included) moves the entry itself when the variant has
    // no place at the target yet (decided by the server like any move)
    const whole = mode === 'move' && entry && seen != null && n === seen;
    if (n == null || (n === 0 && mode !== 'count' && !whole)) {
      error = mode === 'count' ? t('storage.qty_invalid_count') : t('storage.qty_invalid');
      setTimeout(() => input?.select(), 0);
      return;
    }
    if (variantMode && !chosen) { error = t('storage.variant_required'); return; }
    error = null;
    busy = true;
    try {
      let r;
      if (mode === 'count') {
        r = (await api.post('/stock/count', { bauteilkiste_id: entry.id, quantity: n, reason: reason || null, expected: seen })).booking;
      } else if (mode === 'move') {
        r = await api.post('/stock/transfer', { from_bauteilkiste_id: entry.id, to_kiste_id: Number(boxId), quantity: n, to_lagernr: compartment.trim() || null, whole_place: whole });
        // the entry itself moved (no booking)
        if (r.from.bewegung_id === 0) { toast(t('common.saved')); r = null; } else r = r.from;
      } else if (needsSplit && splitOn && mode === 'in') {
        if (homeN == null || homeN > n || reserveN == null) { error = t('reserve.home_invalid', { n: qty(n) }); return; }
        if (reserveN > 0 && !reserveTarget) { error = t('reserve.choose'); return; }
        const sp = await api.post('/stock/book-split', {
          bauteilkiste_id: inPlace.id,
          delta: n,
          reason: reason || null,
          // only a quantity the user changed: else the server splits by its own (current) stock
          home_qty: homeEdited ? homeN : null,
          reserve_place_id: reserveTarget.startsWith('r:') ? Number(reserveTarget.slice(2)) : null,
          reserve_kiste_id: reserveTarget.startsWith('k:') ? Number(reserveTarget.slice(2)) : null,
          reserve_lagernr: reserveTarget.startsWith('k:') ? reserveFach.trim() || null : null,
        });
        toast(sp.meldung);
        r = null;
        // the bag in the reserve store gets its label: the print dialog is offered
        if (sp.reserve_place_id && sp.reserve_qty > 0) {
          try {
            const j = await api.get(`/stock/${sp.reserve_place_id}/reserve-label?menge=${encodeURIComponent(sp.reserve_qty)}`);
            labelDefaults = { title: j.title, rows: j.rows, note: j.note, note_short: j.note_short, code: j.code };
            labelOwner = { tabelle: 'bauteilvariante', id: inPlace.bauteilvariante_id };
            labelOpen = true;
          } catch (e) { toast(e.message, 'error'); }
        }
      } else {
        let placeId = !entry && target.startsWith('e:') ? Number(target.slice(2)) : null;
        // a new place in a box is created first (refused if the variant has that place
        // already), so the booking never lands silently on another place of the variant
        if (!entry && target.startsWith('k:')) {
          placeId = (await api.post('/stock/entries', { variante_id: chosen.id, kiste_id: Number(target.slice(2)), lagernr: compartment.trim() || null })).id;
        }
        r = await api.post('/stock/book', {
          bauteilkiste_id: entry?.id ?? placeId,
          variante_id: entry || placeId ? null : chosen?.id,
          // "without box": only the variant's place without box (created if missing)
          ohne_kiste: !entry && !placeId,
          delta: mode === 'out' ? -n : n,
          reason: reason || null,
          anlegen: true,
        });
      }
      if (r) toast(t('storage.booked', { before: qty(r.menge_vorher), after: qty(r.menge_nachher) }));
      if (r?.warnung) toast(r.warnung, 'warn', 10000);
      open = false;
      // everything showing stock (storage view, the camera window's scan result) reloads
      window.dispatchEvent(new Event('elager:stock'));
      ondone?.();
    } catch (err) {
      error = err?.message || String(err);
      // the place holds another stock than shown: the dialog shows the current one and
      // counts against it, the lists reload; confirming again books the typed count.
      // Any other refusal (a busy lock is a 409 too) leaves the shown stock as it is.
      if (mode === 'count' && err?.code === 'stock_changed') {
        const m = Number(err.data?.menge);
        seen = Number.isFinite(m) ? m : seen;
        window.dispatchEvent(new Event('elager:stock'));
        ondone?.();
      }
    } finally { busy = false; }
  }
</script>

<Modal bind:open {title} width={420} name="stock">
  <form id={formId} class="form" onsubmit={submit} onkeydown={keydown}>
    <p class="muted">
      {#if entry}{entry.variante ?? ''} · {entry.kiste ?? t('storage.without_box')} {entry.lagernr ?? ''} · {t('storage.quantity')} <strong>{seen == null ? '?' : qty(seen)}</strong>
      {:else if chosen && variantList.length === 1}{vlabel(chosen)}{/if}
    </p>
    {#if variantMode && variantList.length > 1}
      <label class="field">{t('variant.name')}
        <select value={variantId ?? ""} onchange={(e) => pickVariant(e.currentTarget.value === "" ? null : Number(e.currentTarget.value))}>
          <option value="">{t('storage.variant_pick')}</option>
          {#each variantList as v (v.id)}<option value={v.id}>{vlabel(v)}</option>{/each}
        </select>
      </label>
    {/if}
    <label class="field">{mode === 'count' ? t('storage.counted') : t('common.quantity')}
      <input bind:this={input} class="big" type="text" inputmode="decimal" autocomplete="off" bind:value={amount} required placeholder={mode === 'count' ? t('storage.count_placeholder') : ''} />
    </label>
    {#if variantMode}
      <label class="field">{t('storage.place')}
        <select bind:value={target} disabled={!chosen}>
          {#if ownPlaces.length}
            <optgroup label={t('storage.place_existing')}>
              {#each ownPlaces as e (e.id)}<option value={`e:${e.id}`}>{placeLabel(e)}</option>{/each}
            </optgroup>
          {/if}
          <optgroup label={t('storage.place_new')}>
            {#if !hasLoose}<option value="">{t('storage.without_box')}</option>{/if}
            {#each boxes as b (b.id)}<option value={`k:${b.id}`}>{b.bezeichnung}</option>{/each}
          </optgroup>
        </select>
      </label>
    {:else if mode === 'move'}
      <label class="field">{t('storage.target_box')}
        <select bind:value={boxId} required={mode === 'move'}>
          <option value={null}>{t('storage.without_box')}</option>
          {#each boxes as b}<option value={b.id}>{b.bezeichnung}</option>{/each}
        </select>
      </label>
    {/if}
    {#if mode === 'move' || (variantMode && target.startsWith('k:'))}
      <label class="field">{t('storage.compartment')}<input type="text" bind:value={compartment} /></label>
    {/if}
    {#if needsSplit}
      <fieldset class="split">
        <legend><label class="row"><input type="checkbox" bind:checked={splitOn} /> {t('reserve.split')}</label></legend>
        <p class="muted small">{t('reserve.full', { max: qty(maxOf(inPlace)), now: qty(inPlace.menge ?? 0) })}</p>
        {#if splitOn}
          <label class="field">{t('reserve.home_qty')}
            <input type="text" inputmode="decimal" autocomplete="off" value={homeQty} oninput={(e) => { homeQty = e.currentTarget.value; homeEdited = true; }} />
          </label>
          <p class="small">{t('reserve.reserve_qty', { n: reserveN == null ? '?' : qty(reserveN) })}</p>
          {#if reservePlaces.length || reserveBoxes.length}
            <label class="field">{t('reserve.target')}
              <select bind:value={reserveTarget}>
                <option value="" disabled>{t('reserve.choose')}</option>
                {#if reservePlaces.length}
                  <optgroup label={t('reserve.place_existing')}>
                    {#each reservePlaces as p (p.id)}<option value={`r:${p.id}`}>{placeShort(p)} · {qty(p.menge)}</option>{/each}
                  </optgroup>
                {/if}
                {#if reserveBoxes.length}
                  <optgroup label={t('reserve.new_in_box')}>
                    {#each reserveBoxes as b (b.id)}<option value={`k:${b.id}`}>{b.bezeichnung}</option>{/each}
                  </optgroup>
                {/if}
              </select>
            </label>
            {#if reserveTarget.startsWith('k:')}<label class="field">{t('storage.compartment')}<input type="text" bind:value={reserveFach} /></label>{/if}
          {:else}
            <p class="error small">{t('reserve.no_boxes')}</p>
          {/if}
        {/if}
      </fieldset>
    {/if}
    {#if overReserved}
      <p class="warn small" role="status">{t('reservation.out_warning', { free: qty(Math.max(0, Number(reserved.frei))), list: reservedList })}</p>
    {/if}
    {#if mode !== 'move'}
      <label class="field">{t('storage.reason')}<input type="text" bind:value={reason} /></label>
    {/if}
    {#if error}<p class="error" role="alert">{error}</p>{/if}
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={formId} disabled={busy}>{title}</button>
  {/snippet}
</Modal>
{#if labelOwner}<LabelPrint bind:open={labelOpen} kind="reserve" owner={labelOwner} defaults={labelDefaults} />{/if}

<style>
  .split { display: grid; gap: var(--s2); border: 1px solid var(--line); border-radius: var(--r-s); padding: var(--s2) var(--s3); margin: 0; }
  .split legend { padding: 0 var(--s1); }
  .split p { margin: 0; }
  .form { display: grid; gap: var(--s3); }
  .error { margin: 0; padding: var(--s2) var(--s3); border-left: 3px solid var(--red); color: var(--red); background: rgba(23, 32, 30, 0.04); border-radius: var(--r-s); }
  .warn { margin: 0; padding: var(--s2) var(--s3); border-left: 3px solid var(--amber); background: var(--amber-tint); color: #6d4c06; border-radius: var(--r-s); }
  .big { height: 48px; font-size: 1.5rem; font-family: var(--mono); }
</style>
