<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // the button must name its own form, even with several instances on one page
  const uid = $props.id();
  const formId = `recv-form-${uid}`;
  import { partClick } from '../lib/partpopup.svelte.js';
  import { api, qs } from '../lib/api.js';
  import { t, codeText } from '../lib/i18n.svelte.js';
  import { ask, askDelete, askText } from '../lib/confirm.svelte.js';
  import { qty, money, date, pic, parseQty, euro } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { notifyReceipt } from '../lib/wenr.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { liveReload } from '../lib/changes.js';
  import FormDialog from '../components/FormDialog.svelte';
  import Photo from '../components/Photo.svelte';
  import Modal from '../components/Modal.svelte';
  import PurchaseOrders from '../components/PurchaseOrders.svelte';
  import OrderConfirmations from '../components/OrderConfirmations.svelte';
  import GoodsReceipt from '../components/GoodsReceipt.svelte';
  import PrepaymentDialog from '../components/PrepaymentDialog.svelte';

  let archive = $state(false);
  let q = $state('');
  // display state filter ('' = all): EleLa's status plus the derived ab_erhalten / abgeschlossen
  let shownState = $state('');
  let rows = $state([]);
  let editOpen = $state(false);
  let editValues = $state({});
  let recvOpen = $state(false);
  let recv = $state(null);
  let recvQty = $state('');
  let recvBox = $state(null);
  // the receipts of an order line, each can be taken back (Wareneingang zurücknehmen)
  let rcOpen = $state(false);
  let rcLine = $state(null);
  let rcList = $state([]);
  let rcBusy = $state(false);
  async function openReceipts(o) {
    rcLine = o;
    rcList = [];
    rcOpen = true;
    try { rcList = await api.get(`/orders/${o.id}/receipts`); } catch (e) { fail(e); }
  }
  async function takeBack(rc) {
    const n = await askText({ title: t('orders.take_back'), label: t('orders.take_back_qty', { rest: qty(rc.rest) }), value: String(rc.rest) });
    if (n === null) return;
    const stueck = parseQty(n);
    if (stueck == null || stueck <= 0 || stueck > rc.rest) { fail(new Error(t('orders.take_back_bad', { rest: qty(rc.rest) }))); return; }
    const grund = await askText({ title: t('orders.take_back'), label: t('orders.take_back_reason') });
    if (grund === null) return;
    const yes = await ask({
      title: t('orders.take_back'),
      text: t('orders.take_back_text', { n: qty(stueck), ort: rc.ort ?? '–', betrag: rc.betrag != null ? euro(rc.betrag) : '–' }),
      ok: t('orders.take_back_ok'),
      danger: true,
    });
    if (!yes) return;
    rcBusy = true;
    try {
      const r = await api.post(`/orders/receipts/${rc.bewegung_id}/reverse`, { confirm: true, stueck, grund });
      toast(t('orders.taken_back', { n: qty(r.stueck), betrag: r.betrag != null ? euro(r.betrag) : '–' }));
      for (const w of r.warnungen ?? []) toast(w, 'warn', 10000);
      rcList = await api.get(`/orders/${rcLine.id}/receipts`);
      changed();
    } catch (e) { fail(e); } finally { rcBusy = false; }
  }
  // goods receipt assistant: a whole delivery, item by item
  let giOpen = $state(false);
  let giPreset = $state(null);
  function putAway(g) {
    const o = g?.list[0];
    giPreset = o ? { order: g.nr || null, supplier_id: (o.uselief12 === 2 ? o.lief2_adr_id : o.lief1_adr_id) ?? null, without_order: !g.nr } : null;
    giOpen = true;
  }
  const canPutAway = (g) => g.list.some((o) => o.bauteilvariante_id && [0, 1, 2, 4, 5].includes(o.status ?? 0));
  let timer;
  // the purchase order panel lists open lines too: it follows every change here
  let poPanel = $state(null);
  function changed() { load(); poPanel?.reload(); }

  // the filter the rows were loaded with (q itself changes before the reload)
  let shownQ = $state('');
  async function load() {
    const f = q;
    try { rows = await api.get(`/orders${qs({ archiv: archive, q: f, anzeige: shownState || null })}`); shownQ = f; } catch (e) { fail(e); }
  }
  $effect(() => { archive; shownState; load(); });
  // live refresh: order lines, stock or parts changed elsewhere (dialogs keep their own values)
  $effect(() => liveReload(['order', 'stock', 'variant', 'part'], () => { load(); poPanel?.reload(); }));
  $effect(() => { if (!lookups.boxes.length) loadLookups().catch(() => {}); });
  function onQ() { clearTimeout(timer); timer = setTimeout(load, 200); }

  // Which supplier the line is ordered from (UseLief12 = 2 → supplier 2).
  const sup = (o) => (o.uselief12 === 2
    ? { name: o.lieferant2, nr: o.lief2_bestellnr, vpe: o.lief2_mengevpe, ep: o.lief2_epreis, rab: o.lief2_rabatt }
    : { name: o.lieferant1, nr: o.lief1_bestellnr, vpe: o.lief1_mengevpe, ep: o.lief1_epreis, rab: o.lief1_rabatt });
  const total = (o) => {
    const s = sup(o);
    return s.ep == null ? null : (o.menge ?? 0) * s.ep * (1 - (s.rab ?? 0) / 100);
  };

  // One row per order: supplier and order number (Auftrag); lines without a number
  // form one open order per supplier. Orders without a date (not ordered yet, the
  // ones to act on) first, then the newest status date first.
  const groupKey = (o) => `${sup(o).name || '—'}\u0000${String(o.auftrag ?? '').trim()}`;
  const orders = $derived.by(() => {
    const m = new Map();
    for (const o of rows) {
      const name = sup(o).name || '—';
      const nr = String(o.auftrag ?? '').trim();
      const k = groupKey(o);
      if (!m.has(k)) m.set(k, { key: k, name, nr, list: [] });
      m.get(k).list.push(o);
    }
    return [...m.values()]
      .map((g) => {
        const dates = g.list.map((o) => o.sdatum).filter(Boolean).sort();
        const states = [...new Set(g.list.map((o) => o.status ?? 0))];
        const shown = [...new Set(g.list.map(display))];
        // prepayments (Vorkasse, v49): each line carries those of its order (line, purchase order, order number)
        const vorkasse = Math.max(0, ...g.list.map((o) => Number(o.vorkasse ?? 0)));
        return { ...g, vorkasse, sum: g.list.reduce((s, o) => s + (total(o) ?? 0), 0), first: dates[0] ?? null, last: dates.at(-1) ?? null, status: states.length === 1 ? states[0] : null, shown: shown.length === 1 ? shown[0] : null };
      })
      .sort((a, b) => (a.last ? 1 : 0) - (b.last ? 1 : 0) || String(b.last ?? '').localeCompare(String(a.last ?? '')) || a.name.localeCompare(b.name) || a.nr.localeCompare(b.nr));
  });
  // open order value: lines not received yet (open, ordered, later, partial delivery), each
  // without what is stored already; delivered, stored and cancelled lines are left out
  const openValue = (o) => {
    const st = o.status ?? 0;
    if (![0, 1, 4, 5].includes(st)) return 0;
    // a part already stored (also on a line set back by hand) is not open any more
    const ordered = o.menge ?? 0;
    if (ordered <= 0) return 0;
    return (total(o) ?? 0) * Math.max(ordered - (o.lager_mengevpesum ?? 0), 0) / ordered;
  };
  // a prepayment on an order (paid with the order, invoiced later): on its first line –
  // the server takes supplier and order number from the line
  let prepayOpen = $state(false);
  let prepayRef = $state(null);
  const canPrepay = (g) => !archive && g.list.some((o) => ![3, 6].includes(o.status ?? 0) && sup(o).name);
  function openPrepay(g) {
    prepayRef = { bestellen_id: g.list[0].id, label: `${g.name} · ${g.nr || t('orders.no_order_no')}` };
    prepayOpen = true;
  }
  const sumAll = $derived(rows.reduce((s, o) => s + openValue(o), 0));
  // expanded orders; while filtering every hit is shown expanded (and can't be folded)
  let expanded = $state({});
  const filtering = $derived(!!shownQ.trim());
  const isOpen = (g) => filtering || !!expanded[g.key];
  const toggle = (g) => { if (!filtering) expanded = { ...expanded, [g.key]: !expanded[g.key] }; };

  const statusOpts = Array.from({ length: 7 }, (_, i) => ({ value: i, label: codeText('bestell_status', i) }));
  const canReceive = (o) => o.bauteilvariante_id && [0, 1, 2, 5].includes(o.status);
  const statusClass = (s) => ({ 0: '', 1: 'copper', 2: 'ok', 3: 'ok', 4: '', 5: 'warn', 6: 'bad' })[s] ?? '';
  // the display state (server: anzeige_status, derived, never stored) in the order of an order's life
  const DISPLAY = ['offen', 'bestellt', 'ab_erhalten', 'geliefert', 'teillieferung', 'eingelagert', 'abgeschlossen', 'spaeter', 'storniert'];
  const display = (o) => o.anzeige_status ?? '';
  // never name a top-level binding after a rune (derived, state, effect …): Svelte then reads
  // $derived(…) as a store subscription of it, and the view dies on load
  const inferredState = (o) => display(o) === 'ab_erhalten' || display(o) === 'abgeschlossen';
  const displayClass = (k) => ({ bestellt: 'copper', ab_erhalten: 'copper', geliefert: 'ok', eingelagert: 'ok', abgeschlossen: 'done', teillieferung: 'warn', storniert: 'bad' })[k] ?? '';

  async function setStatus(o, s) {
    try { await api.post(`/orders/${o.id}/status`, { status: Number(s) }); toast(t('common.saved')); changed(); } catch (e) { fail(e); changed(); }
  }
  async function setArchive(o, a) {
    try { await api.post(`/orders/${o.id}/archive`, { archiv: a }); toast(t('common.saved')); changed(); } catch (e) { fail(e); }
  }
  async function del(o) {
    if (!(await askDelete(o.bezeichnung || o.bauteil))) return;
    try { await api.del(`/orders/${o.id}`); toast(t('common.deleted')); changed(); } catch (e) { fail(e); }
  }
  function edit(o) { editValues = { ...o }; editOpen = true; }
  const editFields = $derived([
    { key: 'bezeichnung', label: t('orders.item'), wide: true },
    { key: 'menge', label: t('orders.packs'), type: 'number' },
    { key: 'auftrag', label: t('orders.order_no') },
    { key: 'lief1_bestellnr', label: `${t('supplier.order_no')} 1` },
    { key: 'lief2_bestellnr', label: `${t('supplier.order_no')} 2` },
    { key: 'uselief12', label: t('orders.supplier'), type: 'select', numeric: true, required: true, options: [{ value: 1, label: editValues.lieferant1 ?? '1' }, { value: 2, label: editValues.lieferant2 ?? '2' }] },
    { key: 'bemerkung', label: t('common.note'), type: 'textarea' },
  ]);
  async function saveEdit(v) {
    try {
      await api.put(`/orders/${editValues.id}`, v);
      // a line moved to another order (number or supplier changed) stays in sight
      const was = groupKey(editValues), now = groupKey({ ...editValues, ...v });
      if (now !== was && expanded[was]) expanded = { ...expanded, [now]: true };
      toast(t('common.saved')); changed();
    } catch (e) { fail(e); throw e; }
  }

  function openReceive(o) {
    recv = o;
    recvQty = Math.max((o.menge ?? 0) - (o.lager_mengevpesum ?? 0), 0);
    recvBox = null;
    recvOpen = true;
  }
  async function doReceive(e) {
    e.preventDefault();
    try {
      // an unreadable quantity must not book the whole rest (no menge = rest)
      const menge = parseQty(recvQty);
      if (menge == null) throw new Error(t('kanban.bad_qty'));
      const r = await api.post(`/orders/${recv.id}/receive`, {
        menge,
        kiste_id: recvBox ? Number(recvBox) : null,
      });
      toast(t('orders.received_msg', { n: qty(r.stueck) }));
      // goods received not invoiced: why no WE/RE booking was written, which invoice took the goods
      notifyReceipt(r, { t, euro, toast });
      recvOpen = false;
      changed();
    } catch (err) { fail(err); }
  }
</script>

<div class="page">
  <header class="head">
    <h1>{t('orders.title')}</h1>
    <div class="seg" role="tablist">
      <button role="tab" aria-selected={!archive} class:on={!archive} onclick={() => (archive = false)}>{t('orders.current')}</button>
      <button role="tab" aria-selected={archive} class:on={archive} onclick={() => (archive = true)}>{t('orders.archive')}</button>
    </div>
    <select bind:value={shownState} aria-label={t('orders.display_filter')}>
      <option value="">{t('orders.display_all')}</option>
      {#each DISPLAY as k}<option value={k}>{t(`orders.display.${k}`)}</option>{/each}
    </select>
    <input type="search" class="grow" bind:value={q} oninput={onQ} placeholder={t('common.filter')} aria-label={t('common.filter')} />
    {#if !archive}<button class="btn primary" onclick={() => putAway(null)}>{t('goods_in.open_btn')}</button>{/if}
    {#if !archive && rows.length}<p class="sum">{t('orders.sum_open')} <strong class="mono">{money(sumAll)}</strong></p>{/if}
  </header>

  {#if !archive}<PurchaseOrders bind:this={poPanel} onchange={load} />{/if}
  {#if !archive}<OrderConfirmations onchange={() => { load(); poPanel?.reload(); }} />{/if}

  {#if rows.length}
    <section class="panel">
      <table class="data orders">
        <thead><tr>
          <th class="tw"></th><th>{t('orders.supplier')}</th><th>{t('orders.order_no')}</th><th>{t('common.date')}</th>
          <th class="num">{t('orders.lines')}</th><th>{t('common.status')}</th><th class="num">{t('orders.total')}</th><th></th>
        </tr></thead>
        <tbody>
          {#each orders as g (g.key)}
            <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions (the row's button folds it by keyboard) -->
            <tr class="order" class:open={isOpen(g)} onclick={() => toggle(g)}>
              <td class="tw"><button class="twisty" aria-expanded={isOpen(g)} aria-label={`${g.name} ${g.nr || t('orders.no_order_no')}`} disabled={filtering} onclick={(e) => { e.stopPropagation(); toggle(g); }}>▸</button></td>
              <td><strong>{g.name}</strong></td>
              <td class="mono">{g.nr || t('orders.no_order_no')}</td>
              <td class="mono">{g.first ? date(g.first) : ''}{#if g.last && date(g.last) !== date(g.first)} – {date(g.last)}{/if}</td>
              <td class="num mono">{g.list.length}</td>
              <td>{#if g.shown}<span class="pill {displayClass(g.shown)}">{t(`orders.display.${g.shown}`)}</span>{:else if g.status !== null}<span class="pill {statusClass(g.status)}">{codeText('bestell_status', g.status)}</span>{:else}<span class="muted">{t('orders.mixed')}</span>{/if}{#if g.vorkasse > 0} <span class="pill copper" title={t('prepay.on_order_hint')}>{t('prepay.on_order', { betrag: money(g.vorkasse) })}</span>{/if}</td>
              <td class="num mono strong">{money(g.sum)}</td>
              <td class="num">{#if canPrepay(g)}<button class="btn small" title={t('prepay.hint')} onclick={(e) => { e.stopPropagation(); openPrepay(g); }}>{t('prepay.record')}</button>{/if} {#if !archive && canPutAway(g)}<button class="btn small" onclick={(e) => { e.stopPropagation(); putAway(g); }}>{t('goods_in.book')}</button>{/if}</td>
            </tr>
            {#if isOpen(g)}
              <tr class="lines"><td></td><td colspan="7">
                <table class="data">
                  <thead><tr>
                    <th>{t('orders.item')}</th><th>{t('supplier.order_no')}</th><th class="num">{t('orders.packs')}</th><th class="num">{t('supplier.pack')}</th>
                    <th class="num">{t('common.price')}</th><th class="num">{t('orders.total')}</th><th>{t('common.status')}</th><th></th>
                  </tr></thead>
                  <tbody>
                    {#each g.list as o (o.id)}
                      {@const s = sup(o)}
                      <tr>
                        <td><div class="withpic"><Photo id={pic(o)} alt={o.bauteil ?? o.bezeichnung} /><div>
                          {#if o.bauteil_id}<a href={`#/parts/${o.bauteil_id}`} onclick={partClick(o.bauteil_id, load)}><strong>{o.bauteil ?? o.bezeichnung}</strong></a>{:else}<strong>{o.bezeichnung}</strong>{/if}
                          <span class="muted">{o.variante ?? ''} {o.gehause ?? ''}</span>
                          {#if o.projekt}<div class="small muted">{t('projects.title')}: {o.projekt}</div>{/if}
                        </div></div></td>
                        <td class="mono">{s.nr ?? ''}</td>
                        <td class="num mono">{qty(o.menge)}{#if o.lager_mengevpesum > 0}<div class="small muted">{t('orders.received')}: {qty(o.lager_mengevpesum)}</div>{/if}</td>
                        <td class="num mono">{qty(s.vpe)}</td>
                        <td class="num mono">{money(s.ep)}</td>
                        <td class="num mono">{money(total(o))}</td>
                        <td>
                          <select class="status {statusClass(o.status)}" value={o.status} onchange={(e) => setStatus(o, e.currentTarget.value)} aria-label={t('orders.set_status')}>
                            {#each statusOpts as so}<option value={so.value}>{so.label}</option>{/each}
                          </select>
                          {#if inferredState(o)}<div><span class="pill {displayClass(display(o))}" title={t(`orders.display_hint.${display(o)}`)}>{t(`orders.display.${display(o)}`)}</span></div>{/if}
                          {#if o.sdatum}<div class="small muted">{date(o.sdatum)}</div>{/if}
                        </td>
                        <td class="num rowbtns">
                          {#if !archive && canReceive(o)}<button class="btn small primary" onclick={() => openReceive(o)}>{t('orders.receive')}</button>{/if}
                          {#if o.lager_mengevpesum > 0}<button class="btn small quiet" onclick={() => openReceipts(o)}>{t('orders.receipts')}</button>{/if}
                          <button class="btn small quiet" onclick={() => edit(o)}>{t('common.edit')}</button>
                          <button class="btn small quiet" onclick={() => setArchive(o, !archive)}>{archive ? t('orders.unarchive') : t('orders.archive_it')}</button>
                          <button class="btn small quiet danger" onclick={() => del(o)} aria-label={t('common.delete')}>✕</button>
                        </td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
              </td></tr>
            {/if}
          {/each}
        </tbody>
      </table>
    </section>
  {:else}
    <p class="empty">{t('orders.empty')}</p>
  {/if}
</div>

<GoodsReceipt bind:open={giOpen} preset={giPreset} ondone={changed} />

<FormDialog bind:open={editOpen} title={t('common.edit')} fields={editFields} values={editValues} onsave={saveEdit} />

<Modal bind:open={recvOpen} title={t('orders.receive')} width={420}>
  {#if recv}
    <form id={formId} class="form" onsubmit={doReceive}>
      <p class="muted">{recv.bauteil ?? recv.bezeichnung} {recv.variante ?? ''} · {sup(recv).name ?? ''}</p>
      <label class="field">{t('orders.packs')} ({t('supplier.pack')} {qty(sup(recv).vpe || 1)})
        <input class="big" type="text" inputmode="decimal" bind:value={recvQty} required />
      </label>
      <p class="small muted">= {qty((parseQty(recvQty) ?? 0) * (sup(recv).vpe || 1))} {t('storage.pieces')}</p>
      <label class="field">{t('storage.box')}
        <select bind:value={recvBox}>
          <option value={null}>{recv.kiste ?? t('orders.box_auto')}</option>
          {#each lookups.boxes as b}<option value={b.id}>{b.bezeichnung}</option>{/each}
        </select>
      </label>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (recvOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={formId}>{t('orders.receive')}</button>
  {/snippet}
</Modal>

<Modal bind:open={rcOpen} title={t('orders.receipts')} width={640} name="order-receipts">
  {#if rcLine}
    <p class="muted">{rcLine.bauteil ?? rcLine.bezeichnung} {rcLine.variante ?? ''} · {sup(rcLine).name ?? ''}</p>
    {#if rcList.length}
      <table class="data">
        <thead><tr><th>{t('common.date')}</th><th>{t('storage.box')}</th><th class="num">{t('storage.pieces')}</th><th class="num">{t('orders.taken_back_col')}</th><th class="num">{t('wenr.booked')}</th><th class="num">{t('wenr.open')}</th><th></th></tr></thead>
        <tbody>
          {#each rcList as rc (rc.bewegung_id)}
            <tr>
              <td>{date(rc.datum)}</td>
              <td>{rc.ort ?? '–'}</td>
              <td class="num mono">{qty(rc.stueck)}</td>
              <td class="num mono">{rc.zurueck ? qty(rc.zurueck) : ''}</td>
              <td class="num mono">{rc.betrag != null ? euro(rc.betrag) : '–'}</td>
              <td class="num mono">{rc.offen != null ? euro(rc.offen) : '–'}</td>
              <td class="num">{#if rc.rest > 0}<button class="btn small quiet danger" disabled={rcBusy} onclick={() => takeBack(rc)}>{t('orders.take_back')}</button>{/if}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      <p class="small muted">{t('orders.take_back_hint')}</p>
    {:else}
      <p class="muted">{t('orders.no_receipts')}</p>
    {/if}
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (rcOpen = false)}>{t('common.close')}</button>
  {/snippet}
</Modal>

<PrepaymentDialog bind:open={prepayOpen} reference={prepayRef} onbooked={() => load()} />

<style>
  .page { padding: var(--s5); display: grid; gap: var(--s4); max-width: 1400px; align-content: start; }
  .head { display: flex; gap: var(--s4); align-items: center; flex-wrap: wrap; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 6px var(--s4); cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; font-weight: 700; }
  .sum strong { font-size: 1.15rem; }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  .orders > tbody > tr.order { cursor: pointer; }
  .orders > tbody > tr.order:hover { background: var(--silk); }
  .orders > tbody > tr.order.open { background: var(--silk); }
  .orders > tbody > tr.lines > td { padding-top: 0; padding-bottom: var(--s3); background: var(--silk); }
  .tw { width: 28px; }
  .twisty { border: 0; background: none; cursor: pointer; font-size: 0.9rem; transition: transform 0.12s; padding: 2px 6px; }
  tr.open .twisty { transform: rotate(90deg); }
  .pill { font-size: 0.85rem; padding: 1px 8px; border-radius: 999px; border: 1px solid var(--line-2); white-space: nowrap; }
  .pill.copper { border-color: var(--copper); }
  .pill.ok { border-color: var(--green); }
  .pill.warn { border-color: var(--amber); background: var(--amber-tint); }
  .pill.bad { border-color: var(--red); color: var(--red); }
  .pill.done { border-color: var(--green); background: var(--green-tint); font-weight: 600; }
  .strong { font-weight: 700; }
  @media (prefers-reduced-motion: reduce) { .twisty { transition: none; } }
  .rowbtns { white-space: nowrap; }
  .withpic { display: flex; gap: var(--s2); align-items: flex-start; }
  select.status { height: 28px; font-size: 0.88rem; }
  select.status.copper { border-color: var(--copper); }
  select.status.ok { border-color: var(--green); }
  select.status.warn { border-color: var(--amber); background: var(--amber-tint); }
  select.status.bad { border-color: var(--red); color: var(--red); }
  .form { display: grid; gap: var(--s3); }
  .big { height: 48px; font-size: 1.5rem; font-family: var(--mono); }
</style>
