<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Goods receipt assistant: open a delivery (supplier order number, a delivery's row or a
  // scanned code), then per item: identify the line (scan, camera "Read code" or pick),
  // check the quantity (packs × pack size; less = partial delivery, more only after
  // confirming), confirm or change the suggested place (src/domain/delivery.rs) and book it
  // through the order's own receive (POST /orders/{id}/receive: weighted price, reserve
  // split). Lines not delivered stay open; the end shows what went where.
  import { untrack } from 'svelte';
  import Modal from './Modal.svelte';
  import Photo from './Photo.svelte';
  import LabelPrint from './LabelPrint.svelte';
  import { api } from '../lib/api.js';
  import { t, codeText } from '../lib/i18n.svelte.js';
  import { qty, date, pic, parseQty, euro } from '../lib/format.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import { notifyReceipt } from '../lib/wenr.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { scan } from '../lib/scan.svelte.js';
  import { parseSize } from '../lib/boxsize.js';
  import { parseLayout, parseNames, drawers, fillDrawers, fachOf, fachLabelCells } from '../lib/fachraster.js';
  import { qtyState, pieces, packsFromLabel, targetFields, overMax, receiveBody, samePlace, nextLine, summary } from '../lib/goodsin.js';

  /** preset: { order, supplier_id, without_order } opens that delivery at once */
  let { open = $bindable(false), preset = null, ondone } = $props();

  let deliveries = $state([]);
  let codeIn = $state('');
  let query = $state(null); // the open delivery: { order, supplier_id, without_order }
  let head = $state(null); // { order, supplier, supplier_id }
  let lines = $state([]);
  let curId = $state(null);
  let packs = $state('');
  let choice = $state(0); // index of the suggestion, -1 = own choice
  let custom = $state({ box_id: '', compartment: '' });
  let overOk = $state(false);
  let split = $state({ on: false, box_id: '' });
  let booked = $state([]);
  let last = $state(null); // the latest booking (label buttons)
  let finished = $state(false);
  let scanIn = $state('');
  let busy = $state(false);
  let error = $state(null);
  let contents = $state([]);
  let contentsOf = $state(null);
  let seenScan = 0;
  let scanEl = $state();
  // label printing after a booking
  let printOpen = $state(false);
  let printKind = $state('fach');
  let printOwner = $state({ tabelle: 'kiste', id: 0 });
  let printDefaults = $state({});

  const line = $derived(lines.find((l) => l.id === curId) ?? null);
  const doneIds = $derived(new Set(lines.filter((l) => l.finished).map((l) => l.id)));
  const target = $derived(!line ? null : choice >= 0 ? (line.suggestions[choice] ?? null) : { box_id: custom.box_id, compartment: custom.compartment });
  const n = $derived(parseQty(packs));
  const qstate = $derived(line ? qtyState(n, line.open) : 'invalid');
  const addPieces = $derived(line && n ? pieces(n, line.pack_size) : 0);
  const needsSplit = $derived(overMax(target, addPieces));
  const reserveBoxes = $derived(lookups.boxes.filter((b) => b.reservelager));
  const kindText = (k) => t(`goods_in.kind_${k}`);

  // the box of the chosen place, drawn as its drawers (a sorter with a grid)
  const box = $derived(target?.box_id ? (lookups.boxes.find((b) => b.id === Number(target.box_id)) ?? null) : null);
  $effect(() => {
    const id = box?.id;
    if (!open || !id) { contents = []; contentsOf = null; return; }
    untrack(() => loadContents(id));
  });
  async function loadContents(id) {
    try { const c = await api.get(`/boxes/${id}/contents`); if (box?.id === id) { contents = c; contentsOf = id; } } catch { contents = []; }
  }
  function gridOf(b, items) {
    if (!b) return null;
    const { cols, rows } = parseSize(b.groesse);
    if (!cols || !rows || cols > 20 || rows > 40) return null;
    const cells = drawers(cols, rows, parseLayout(b));
    fillDrawers(cells, items, parseNames(b));
    return { cols, rows, cells };
  }
  const grid = $derived(box && contentsOf === box.id ? gridOf(box, contents) : null);
  const want = $derived(fachOf(target?.compartment));
  const isTarget = (c, half = '') => !!want && want.nr === c.n && want.half === half;
  function pickCell(nr) {
    if (!box) return;
    custom = { box_id: String(box.id), compartment: nr };
    choice = -1;
  }

  // opening: the list of open deliveries, or the preset one at once
  $effect(() => {
    if (!open) return;
    untrack(() => {
      reset();
      seenScan = scan.n;
      if (!lookups.boxes.length) loadLookups().catch(() => {});
      api.get('/deliveries').then((d) => (deliveries = d)).catch(fail);
      if (preset && (preset.order || preset.supplier_id)) openDelivery({ ...preset });
    });
  });
  function reset() {
    query = null; head = null; lines = []; curId = null; booked = []; last = null; finished = false;
    codeIn = ''; scanIn = ''; error = null;
  }

  async function openDelivery(q, code = null) {
    error = null;
    busy = true;
    try {
      const d = await api.post('/deliveries/open', { ...q, code });
      query = code ? { order: d.order, supplier_id: d.supplier_id, without_order: !d.order } : q;
      head = { order: d.order, supplier: d.supplier, supplier_id: d.supplier_id };
      lines = d.lines;
      booked = []; last = null; finished = false;
      const first = nextLine(lines, new Set(), null, d.matched);
      select(first, d.label_quantity);
      setTimeout(() => scanEl?.focus(), 0);
    } catch (e) { error = e.message; } finally { busy = false; }
  }
  function openByCode(e) {
    e?.preventDefault();
    const c = codeIn.trim();
    if (c) openDelivery({}, c);
  }

  function select(l, labelQty = null) {
    curId = l?.id ?? null;
    choice = l?.suggestions?.length ? 0 : -1;
    custom = { box_id: '', compartment: '' };
    overOk = false;
    split = { on: true, box_id: reserveBoxes[0]?.id ?? '' };
    const fromLabel = l ? packsFromLabel(labelQty, l.pack_size) : null;
    packs = l ? String(fromLabel ?? l.open).replace('.', ',') : '';
    error = null;
  }

  // codes read during the put-away (hand scanner into the field, or the camera window,
  // which may see several codes in one frame: the first that names a line counts)
  async function onCode(...texts) {
    texts = texts.filter((x) => x?.trim());
    if (!texts.length) return;
    if (!query) { codeIn = texts[0]; openDelivery({}, texts[0]); return; }
    let named = false;
    try {
      for (const text of texts) {
        const m = await api.post('/deliveries/match', { ...query, code: text });
        if (!m.line_ids.length) continue;
        named = true;
        const l = nextLine(lines, doneIds, null, m.line_ids);
        if (l && m.line_ids.includes(l.id)) { select(l, m.label_quantity); return; }
      }
      error = named ? t('goods_in.already_done') : t('goods_in.no_match');
    } catch (e) { error = e.message; }
  }
  function scanSubmit(e) {
    e.preventDefault();
    const c = scanIn;
    scanIn = '';
    onCode(c);
  }
  $effect(() => {
    const k = scan.n;
    if (!open) return;
    untrack(() => {
      if (k === seenScan) return;
      seenScan = k;
      const texts = (scan.hits ?? []).map((h) => h.text);
      if (texts.length && !finished) onCode(...texts);
    });
  });

  async function reload() {
    const d = await api.post('/deliveries/open', { ...query });
    const fresh = new Map(d.lines.map((l) => [l.id, l]));
    // a line stored completely leaves the server's list: it stays here as done
    const merged = lines.map((l) => fresh.get(l.id) ?? { ...l, open: 0, pieces: 0, finished: true, suggestions: [] });
    for (const l of d.lines) if (!lines.some((x) => x.id === l.id)) merged.push(l);
    lines = merged;
  }

  function placeText(tg) {
    if (tg?.text) return tg.text;
    const b = lookups.boxes.find((x) => x.id === Number(tg?.box_id));
    const fach = String(tg?.compartment ?? '').trim();
    return `${b?.bezeichnung ?? '?'}${fach ? ` · ${t('storage.compartment')} ${fach}` : ''}`;
  }

  async function book() {
    if (busy || !line) return;
    error = null;
    if (qstate === 'invalid') { error = t('kanban.bad_qty'); return; }
    if (qstate === 'over' && !overOk) { error = t('goods_in.over_confirm'); return; }
    if (!targetFields(target)) { error = t('goods_in.choose_place'); return; }
    if (needsSplit && split.on && !target.has_reserve && !split.box_id) { error = t('reserve.choose'); return; }
    busy = true;
    const l = line, tg = { ...target };
    try {
      const r = await api.post(`/orders/${l.id}/receive`, receiveBody(n, tg, needsSplit ? split : null));
      const entry = {
        id: l.id, name: l.name, variant: l.variant, variant_id: l.variant_id, packs: n, pieces: r.stueck, status: r.status,
        place: placeText(tg), box_id: tg.box_id ? Number(tg.box_id) : null, compartment: String(tg.compartment ?? '').trim() || null,
        split: r.split ?? null,
      };
      booked = [...booked, entry];
      last = entry;
      toast(r.split?.meldung ?? t('goods_in.booked', { n: qty(r.stueck), place: entry.place }));
      // goods received not invoiced: why no WE/RE booking was written, which invoice took the goods
      notifyReceipt(r, { t, euro, toast });
      window.dispatchEvent(new Event('elager:stock'));
      await reload();
      if (r.status === 3) lines = lines.map((x) => (x.id === l.id ? { ...x, finished: true } : x));
      ondone?.();
      const next = nextLine(lines, new Set(lines.filter((x) => x.finished).map((x) => x.id)), l.id);
      select(r.status === 3 ? next : lines.find((x) => x.id === l.id), null);
      setTimeout(() => scanEl?.focus(), 0);
    } catch (e) { error = e.message; } finally { busy = false; }
  }

  // labels after a booking: the compartment label of the drawer, the reserve bag's label
  async function printFach(entry) {
    try {
      const b = lookups.boxes.find((x) => x.id === entry.box_id);
      const g = gridOf(b, await api.get(`/boxes/${entry.box_id}/contents`));
      const f = fachOf(entry.compartment);
      const cell = g && f ? g.cells.find((c) => c.n === f.nr) : null;
      if (!cell) { toast(t('goods_in.no_fach_label'), 'error'); return; }
      printKind = 'fach';
      printOwner = { tabelle: 'kiste', id: entry.box_id };
      printDefaults = { cells: fachLabelCells(g.cells), selected: [cell.nr], keep: false, hint: null };
      printOpen = true;
    } catch (e) { fail(e); }
  }
  async function printReserve(entry) {
    try {
      const sp = entry.split;
      const j = await api.get(`/stock/${sp.reserve_place_id}/reserve-label?menge=${encodeURIComponent(sp.reserve_qty)}`);
      printKind = 'reserve';
      printOwner = { tabelle: 'bauteilvariante', id: entry.variant_id };
      printDefaults = { title: j.title, rows: j.rows, note: j.note, note_short: j.note_short, code: j.code };
      printOpen = true;
    } catch (e) { fail(e); }
  }
  const canFachLabel = (e) => {
    const b = e?.box_id ? lookups.boxes.find((x) => x.id === e.box_id) : null;
    const s = b ? parseSize(b.groesse) : null;
    return !!(s?.cols && s?.rows && fachOf(e.compartment));
  };

  const result = $derived(summary(lines, booked));
  const allDone = $derived(lines.length > 0 && lines.every((l) => l.finished || !l.receivable));
  const title = $derived(head ? `${t('goods_in.title')} – ${head.supplier ?? '—'} ${head.order ?? ''}` : t('goods_in.title'));
</script>

<Modal bind:open {title} width={1040} name="goods-in">
  {#if !query}
    <form class="start" onsubmit={openByCode}>
      <p class="muted">{t('goods_in.start_hint')}</p>
      <div class="row">
        <input class="grow mono" type="text" bind:value={codeIn} placeholder={t('goods_in.code_ph')} aria-label={t('goods_in.code_ph')} />
        <button class="btn primary" type="submit" disabled={busy || !codeIn.trim()}>{t('goods_in.open')}</button>
      </div>
      {#if error}<p class="error" role="alert">{error}</p>{/if}
    </form>
    <h3>{t('goods_in.deliveries')}</h3>
    {#if deliveries.length}
      <table class="data">
        <thead><tr><th>{t('orders.supplier')}</th><th>{t('orders.order_no')}</th><th>{t('common.date')}</th><th class="num">{t('orders.lines')}</th><th></th></tr></thead>
        <tbody>
          {#each deliveries as d (`${d.supplier_id}-${d.order}`)}
            <tr>
              <td><strong>{d.supplier ?? '—'}</strong></td>
              <td class="mono">{d.order ?? t('orders.no_order_no')}</td>
              <td class="mono">{d.date ? date(d.date) : ''}</td>
              <td class="num mono">{d.lines}</td>
              <td class="num"><button class="btn small primary" onclick={() => openDelivery({ order: d.order, supplier_id: d.supplier_id, without_order: !d.order })}>{t('goods_in.open')}</button></td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="muted">{t('goods_in.none_open')}</p>
    {/if}
  {:else if finished}
    <h3>{t('goods_in.summary_done')}</h3>
    {#if result.done.length}
      <table class="data">
        <thead><tr><th>{t('orders.item')}</th><th class="num">{t('storage.pieces')}</th><th>{t('goods_in.place')}</th><th>{t('common.status')}</th></tr></thead>
        <tbody>
          {#each result.done as b, i (i)}
            <tr>
              <td><strong>{b.name}</strong> <span class="muted">{b.variant ?? ''}</span></td>
              <td class="num mono">{qty(b.pieces)}</td>
              <td>{b.place}{#if b.split?.reserve_qty > 0}<div class="small muted">{b.split.meldung}</div>{/if}</td>
              <td>{codeText('bestell_status', b.status)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}<p class="muted">{t('goods_in.summary_none')}</p>{/if}
    <h3>{t('goods_in.summary_open')}</h3>
    {#if result.open.length}
      <ul class="openlist">
        {#each result.open as l (l.id)}<li><strong>{l.name}</strong> <span class="muted">{l.variant ?? ''}</span> · {t('goods_in.line_open', { packs: qty(l.open), vpe: qty(l.pack_size), n: qty(l.pieces) })}</li>{/each}
      </ul>
    {:else}<p class="muted">{t('goods_in.all_done')}</p>{/if}
  {:else}
    <div class="work">
      <aside class="lines">
        <form class="scan" onsubmit={scanSubmit}>
          <input bind:this={scanEl} class="mono" type="text" bind:value={scanIn} placeholder={t('goods_in.scan_ph')} aria-label={t('goods_in.scan_ph')} />
        </form>
        <p class="small muted">{t('goods_in.scan_hint')}</p>
        <ul role="listbox" aria-label={t('orders.lines')}>
          {#each lines as l (l.id)}
            <li role="option" aria-selected={l.id === curId} class:sel={l.id === curId} class:done={l.finished}>
              <button type="button" onclick={() => select(l)} disabled={!l.receivable && !l.finished}>
                <span class="nm">{#if l.finished}✓ {/if}{l.name}</span>
                <span class="small muted">{l.variant ?? ''} {l.supplier_pn ? `· ${l.supplier_pn}` : ''}</span>
                <span class="small mono">{l.finished ? t('goods_in.done') : `${qty(l.open)} × ${qty(l.pack_size)}`}</span>
              </button>
            </li>
          {/each}
        </ul>
      </aside>
      <section class="item">
        {#if error}<p class="error" role="alert">{error}</p>{/if}
        {#if last}
          <div class="last">
            <span>✓ {t('goods_in.booked', { n: qty(last.pieces), place: last.place })} – {last.name}</span>
            {#if canFachLabel(last)}<button class="btn small" onclick={() => printFach(last)}>{t('goods_in.print_fach')}</button>{/if}
            {#if last.split?.reserve_place_id && last.split?.reserve_qty > 0}<button class="btn small" onclick={() => printReserve(last)}>{t('goods_in.print_reserve')}</button>{/if}
          </div>
        {/if}
        {#if !line}
          <p class="muted">{allDone ? t('goods_in.all_done') : t('goods_in.pick_line')}</p>
        {:else if !line.receivable}
          <p class="muted">{t('goods_in.not_receivable')}</p>
        {:else}
          <div class="ident">
            <Photo id={pic(line)} size={64} alt={line.name} />
            <div>
              <h3>{line.name}</h3>
              <p class="muted">{line.variant ?? ''} {line.package ?? ''}{#if line.mpn} · {line.mpn}{/if}</p>
              <p class="small">{t('supplier.order_no')}: <span class="mono">{line.supplier_pn ?? '—'}</span> · {codeText('bestell_status', line.status)}{#if line.project} · {line.project}{/if}</p>
              <p class="small">{t('goods_in.line_open', { packs: qty(line.open), vpe: qty(line.pack_size), n: qty(line.pieces) })}</p>
            </div>
          </div>
          <label class="field">{t('goods_in.packs')} ({t('supplier.pack')} {qty(line.pack_size)})
            <input class="big" type="text" inputmode="decimal" bind:value={packs} onkeydown={(e) => { if (e.key === 'Enter') e.preventDefault(); }} />
          </label>
          <p class="small muted">{t('goods_in.pieces', { n: qty(addPieces) })}</p>
          {#if qstate === 'partial'}<p class="note warn">{t('goods_in.partial')}</p>{/if}
          {#if qstate === 'over'}
            <p class="note bad">{t('goods_in.over', { open: qty(line.open) })}</p>
            <label class="check"><input type="checkbox" bind:checked={overOk} /> {t('goods_in.over_ok')}</label>
          {/if}

          <fieldset class="places">
            <legend>{t('goods_in.place')}</legend>
            {#if !line.suggestions.length}<p class="small muted">{t('goods_in.no_place')}</p>{/if}
            {#each line.suggestions as s, i (i)}
              <label class="sugg" class:on={choice === i}>
                <input type="radio" name="gi-place" checked={choice === i} onchange={() => (choice = i)} />
                <span><strong>{s.text}</strong> <span class="pill">{kindText(s.kind)}</span>
                  <span class="small muted">{s.reason}{#if s.stock != null} · {s.max != null ? t('goods_in.stock_max', { n: qty(s.stock), max: qty(s.max) }) : t('goods_in.stock', { n: qty(s.stock) })}{/if}</span></span>
              </label>
            {/each}
            <label class="sugg" class:on={choice === -1}>
              <input type="radio" name="gi-place" checked={choice === -1} onchange={() => (choice = -1)} />
              <span><strong>{t('goods_in.other_place')}</strong></span>
            </label>
            {#if choice === -1}
              <div class="row">
                <label class="field grow">{t('storage.box')}
                  <select bind:value={custom.box_id}>
                    <option value="">—</option>
                    {#each lookups.boxes.filter((b) => !b.reservelager) as b (b.id)}<option value={String(b.id)}>{b.bezeichnung}</option>{/each}
                  </select>
                </label>
                <label class="field">{t('storage.compartment')}
                  <input class="mono" type="text" bind:value={custom.compartment} size="6" />
                </label>
              </div>
              <p class="small muted">{t('goods_in.compartment_hint')}</p>
            {/if}
          </fieldset>

          {#if needsSplit}
            <label class="check"><input type="checkbox" bind:checked={split.on} /> {t('goods_in.split', { max: qty(target.max) })}</label>
            {#if split.on && !target.has_reserve}
              <label class="field">{t('goods_in.reserve_box')}
                <select bind:value={split.box_id}>
                  <option value="">—</option>
                  {#each reserveBoxes as b (b.id)}<option value={b.id}>{b.bezeichnung}</option>{/each}
                </select>
              </label>
            {/if}
          {/if}

          {#if grid}
            <div class="grid" style:--cols={grid.cols} aria-label={t('goods_in.grid', { box: box.bezeichnung })}>
              {#each grid.cells as c (c.n)}
                {#if c.halves}
                  <div class="cell split" style:grid-column={`${c.col} / span ${c.w}`} style:grid-row={`${c.row} / span ${c.h}`}>
                    {#each c.halves as h (h.nr)}
                      <button type="button" class="half" class:hit={isTarget(c, h.half)} class:full={h.items.length > 0} onclick={() => pickCell(h.nr)} title={h.items.map((e) => e.bauteil).join(', ')}>{h.nr}</button>
                    {/each}
                  </div>
                {:else}
                  <button type="button" class="cell" class:hit={isTarget(c)} class:full={c.items.length > 0} class:blocked={c.blocked} disabled={c.blocked}
                    style:grid-column={`${c.col} / span ${c.w}`} style:grid-row={`${c.row} / span ${c.h}`}
                    onclick={() => pickCell(c.nr)} title={c.items.map((e) => e.bauteil).join(', ')}>
                    <span class="mono">{c.nr}</span><span class="small">{c.items[0]?.bauteil ?? ''}</span>
                  </button>
                {/if}
              {/each}
            </div>
          {/if}
        {/if}
      </section>
    </div>
  {/if}
  {#snippet actions()}
    {#if query && !finished}
      <button class="btn quiet" type="button" onclick={reset}>{t('goods_in.other_delivery')}</button>
      <button class="btn" type="button" onclick={() => (finished = true)}>{t('goods_in.finish')}</button>
      <button class="btn primary" type="button" onclick={book} disabled={busy || !line?.receivable || line?.finished}>{t('goods_in.book')}</button>
    {:else if finished}
      <button class="btn" type="button" onclick={() => (finished = false)}>{t('goods_in.back')}</button>
      <button class="btn primary" type="button" onclick={() => (open = false)}>{t('common.close')}</button>
    {:else}
      <button class="btn" type="button" onclick={() => (open = false)}>{t('common.close')}</button>
    {/if}
  {/snippet}
</Modal>

{#if printOwner.id}<LabelPrint bind:open={printOpen} kind={printKind} owner={printOwner} defaults={printDefaults} />{/if}

<style>
  .start .row, .row { display: flex; gap: var(--s3); align-items: end; }
  .grow { flex: 1; }
  h3 { margin: var(--s3) 0 var(--s2); font-size: 1.05rem; }
  .work { display: grid; grid-template-columns: 290px minmax(0, 1fr); gap: var(--s4); min-height: 420px; }
  .lines { display: grid; grid-auto-rows: max-content; gap: var(--s2); border-right: 1px solid var(--line); padding-right: var(--s3); max-height: 70vh; overflow: auto; }
  .lines ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 4px; }
  .lines li button { width: 100%; text-align: left; display: grid; gap: 1px; padding: 6px 8px; border: 1px solid var(--line-2); border-radius: var(--r-s); background: var(--paper, #fff); cursor: pointer; }
  .lines li.sel button { border-color: var(--copper); box-shadow: 0 0 0 1px var(--copper); }
  .lines li.done button { opacity: 0.6; }
  .nm { font-weight: 700; }
  .item { display: grid; grid-auto-rows: max-content; gap: var(--s3); min-width: 0; }
  .ident { display: flex; gap: var(--s3); align-items: flex-start; }
  .ident h3 { margin: 0; }
  .ident p { margin: 2px 0; }
  .big { height: 48px; font-size: 1.5rem; font-family: var(--mono); max-width: 220px; }
  .note { margin: 0; padding: 4px 8px; border-radius: var(--r-s); }
  .note.warn { background: var(--amber-tint); border: 1px solid var(--amber); }
  .note.bad { border: 1px solid var(--red); color: var(--red); }
  .check { display: flex; gap: var(--s2); align-items: center; }
  .places { border: 1px solid var(--line-2); border-radius: var(--r-s); padding: var(--s2) var(--s3); display: grid; gap: 4px; }
  .sugg { display: flex; gap: var(--s2); align-items: flex-start; padding: 4px; border-radius: var(--r-s); cursor: pointer; }
  .sugg.on { background: var(--silk); }
  .sugg > span { display: grid; gap: 1px; }
  .pill { font-size: 0.8rem; padding: 0 6px; border-radius: 999px; border: 1px solid var(--line-2); margin-left: 4px; }
  .last { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; padding: 6px 8px; border: 1px solid var(--green); border-radius: var(--r-s); }
  .error { color: var(--red); margin: 0; }
  .openlist { margin: 0; padding-left: var(--s4); }
  .grid { display: grid; grid-template-columns: repeat(var(--cols), minmax(56px, 1fr)); gap: 4px; padding: 6px; background: var(--silk); border-radius: var(--r-s); max-width: calc(var(--cols) * 120px); }
  .grid .cell, .grid .half { min-height: 40px; border: 1px solid var(--line-2); border-radius: 3px; background: var(--paper, #fff); cursor: pointer; display: grid; align-content: start; gap: 1px; padding: 3px; text-align: left; overflow: hidden; font-size: 0.78rem; }
  .grid .cell.split { display: grid; grid-template-columns: 1fr 1fr; gap: 2px; padding: 0; border: 0; background: none; }
  .grid .full { background: var(--silk-2, #eee); }
  .grid .blocked { background: repeating-linear-gradient(45deg, var(--line) 0 4px, transparent 4px 8px); cursor: not-allowed; }
  .grid .hit { outline: 3px solid var(--copper); outline-offset: -1px; font-weight: 700; }
  .grid .small { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
</style>
