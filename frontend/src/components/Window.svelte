<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // A window in the manner of macOS: title bar with traffic lights (close, zoom), the title or a
  // path (trail) in the middle, dragged by its title bar, zoomed to the full screen by the green
  // light or a double click. Built on the native <dialog>: Esc, focus trap, windows stack.
  //
  // trail: [{ label, onclick? }, …] – crumbs with onclick lead back (e.g. box / drawer / part).
  // onclose: decides about closing (e.g. unsaved changes); without it the window just closes.
  // passive: a side window (camera) that the AI's remote control may close and does not wait for.
  // Resized at its edges and corners (Ctrl: symmetric about the centre, double click: default
  // size); the size is remembered per kind of window (name, else the title) in this browser.
  import { t } from '../lib/i18n.svelte.js';

  let {
    open = $bindable(false), title = '', trail = [], width = 720, zoomed = $bindable(false),
    onclose = null, passive = false, flush = false, bench = false, onshow = null, name = '', remember = true, children, actions, toolbar,
  } = $props();
  const KEY = 'elager.window.';
  // remember = false: the size set by the user lasts while the window is open only
  const sizeKey = $derived(remember ? name || title || trail.map((c) => c.label).join('/') : '');
  /** size set by the user (px); null = the default (width prop, height of the content) */
  let w = $state(null), h = $state(null);
  let rs = null;
  function loadSize() {
    try {
      const v = sizeKey && JSON.parse(localStorage.getItem(KEY + sizeKey) || 'null');
      w = v?.w > 0 ? v.w : null; h = v?.h > 0 ? v.h : null;
    } catch { w = h = null; }
  }
  function saveSize() {
    if (!sizeKey) return;
    try {
      if (w || h) localStorage.setItem(KEY + sizeKey, JSON.stringify({ w, h }));
      else localStorage.removeItem(KEY + sizeKey);
    } catch { /* storage full or off: the size just is not remembered */ }
  }
  // edge: e.g. 'e', 'sw'; the opposite edge stays put, with Ctrl both move (centre stays)
  function rsDown(e, edge) {
    if (zoomed || e.button !== 0) return;
    e.preventDefault(); e.stopPropagation();
    const r = dlg.getBoundingClientRect();
    rs = { edge, x: e.clientX, y: e.clientY, w: r.width, h: r.height, dx, dy, ctrl: e.ctrlKey };
    e.currentTarget.setPointerCapture(e.pointerId);
  }
  function rsMove(e) {
    if (!rs) return;
    // Ctrl held when grabbing or while dragging
    const sym = e.ctrlKey || rs.ctrl ? 2 : 1;
    const clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
    // limits as the CSS (96vw / 96dvh), so the fixed edge does not drift at the limit
    if (/[ew]/.test(rs.edge)) {
      const s = rs.edge.includes('e') ? 1 : -1;
      const nw = Math.round(clamp(rs.w + s * sym * (e.clientX - rs.x), Math.min(320, rs.w), innerWidth * 0.96));
      w = nw;
      // centred dialog: shift the centre by half the growth so the other edge stays
      const x = sym === 2 ? rs.dx : rs.dx + (s * (nw - rs.w)) / 2;
      // and the whole window stays on screen
      const room = Math.max(0, (innerWidth - nw) / 2);
      dx = clamp(x, -room, room);
    }
    if (/[ns]/.test(rs.edge)) {
      const s = rs.edge.includes('s') ? 1 : -1;
      const nh = Math.round(clamp(rs.h + s * sym * (e.clientY - rs.y), Math.min(160, rs.h), innerHeight * 0.96));
      h = nh;
      const y = sym === 2 ? rs.dy : rs.dy + (s * (nh - rs.h)) / 2;
      const room = Math.max(0, (innerHeight - nh) / 2);
      dy = clamp(y, -room, room);
    }
  }
  function rsUp() { if (rs) { rs = null; saveSize(); } }
  function rsReset() { w = h = null; dx = dy = 0; saveSize(); }
  const EDGES = ['n', 's', 'e', 'w', 'ne', 'nw', 'se', 'sw'];
  let dlg = $state();
  let dx = $state(0), dy = $state(0);
  let drag = null;

  $effect(() => {
    if (!dlg) return;
    if (open && !dlg.open) { dx = 0; dy = 0; loadSize(); dlg.showModal(); onshow?.(dlg); }
    if (!open && dlg.open) dlg.close();
  });

  function requestClose() {
    if (onclose) onclose();
    else open = false;
  }
  // Esc: ask instead of closing outright, so onclose can keep the window.
  function cancel(e) { e.preventDefault(); requestClose(); }
  // The browser may still close it (repeated Esc); reopen when the owner kept it open.
  function closed() {
    if (!open) return;
    requestClose();
    setTimeout(() => { if (open && dlg && !dlg.open) dlg.showModal(); }, 50);
  }

  function down(e) {
    if (zoomed || e.button !== 0 || e.target.closest('button, a, input')) return;
    // where the window would sit without offset, to keep its title bar on screen
    const r = dlg.getBoundingClientRect();
    drag = { x: e.clientX - dx, y: e.clientY - dy, left: r.left - dx, top: r.top - dy, w: r.width };
    e.currentTarget.setPointerCapture(e.pointerId);
  }
  function move(e) {
    if (!drag) return;
    // the title bar stays on screen: top edge visible, at least 80px of it reachable
    dx = Math.max(80 - drag.left - drag.w, Math.min(innerWidth - 80 - drag.left, e.clientX - drag.x));
    dy = Math.max(-drag.top, Math.min(innerHeight - 40 - drag.top, e.clientY - drag.y));
  }
  function up() { drag = null; }
  function dbl(e) { if (!e.target.closest('button, a, input')) zoomed = !zoomed; }
</script>

<dialog
  bind:this={dlg} class="win" class:zoomed class:bench oncancel={cancel} onclose={closed} data-passive={passive || undefined}
  style:--w={`${w ?? width}px`} style:height={zoomed || !h ? null : `${h}px`} class:sized={!!h} style:left={zoomed ? null : `${dx}px`} style:right={zoomed ? null : `${-dx}px`}
  style:top={zoomed ? null : `${dy}px`} style:bottom={zoomed ? null : `${-dy}px`}
  aria-label={title || trail.map((c) => c.label).join(' / ')}
>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <header class="bar" onpointerdown={down} onpointermove={move} onpointerup={up} onpointercancel={up} ondblclick={dbl}>
    <div class="lights">
      <button type="button" class="light close" onclick={requestClose} aria-label={t('common.close')} title={t('common.close')}><span aria-hidden="true">×</span></button>
      <span class="light off" aria-hidden="true"></span>
      <button type="button" class="light zoom" onclick={() => (zoomed = !zoomed)} aria-label={t('common.zoom')} title={t('common.zoom')}><span aria-hidden="true">{zoomed ? '–' : '+'}</span></button>
    </div>
    <div class="title">
      {#if trail.length}
        <nav class="trail" aria-label={t('common.path')}>
          {#each trail as c, i}
            {#if i}<span class="sep" aria-hidden="true">/</span>{/if}
            {#if c.onclick}<button type="button" class="crumb" onclick={c.onclick}>{c.label}</button>{:else}<span class="here">{c.label}</span>{/if}
          {/each}
        </nav>
      {:else}
        <h2>{title}</h2>
      {/if}
    </div>
    <div class="tools">{@render toolbar?.()}</div>
  </header>
  <div class="body" class:flush>{@render children?.()}</div>
  {#if actions}<footer>{@render actions()}</footer>{/if}
  {#if !zoomed}
    {#each EDGES as edge}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div class="rs {edge}" onpointerdown={(e) => rsDown(e, edge)} onpointermove={rsMove} onpointerup={rsUp} onpointercancel={rsUp} ondblclick={rsReset} title={t('common.resize_hint')}></div>
    {/each}
  {/if}
</dialog>

<style>
  .win {
    width: min(var(--w), 96vw); max-height: 90dvh; padding: 0; overflow: hidden;
    border: 1px solid var(--line-2); border-radius: 10px;
    background: var(--silk); color: var(--ink);
    box-shadow: 0 22px 60px rgba(0, 0, 0, 0.35), 0 0 0 0.5px rgba(0, 0, 0, 0.2);
  }
  .win.bench { background: var(--bench); }
  .win[open] { display: grid; grid-template-rows: auto minmax(0, 1fr) auto; }
  .win.sized { max-height: 96dvh; }
  /* resize handles along the edges and corners */
  .rs { position: absolute; z-index: 2; touch-action: none; }
  .rs.n, .rs.s { left: 12px; right: 12px; height: 4px; cursor: ns-resize; }
  .rs.e, .rs.w { top: 12px; bottom: 12px; width: 4px; cursor: ew-resize; }
  .rs.n { top: 0; } .rs.s { bottom: 0; } .rs.e { right: 0; } .rs.w { left: 0; }
  .rs.ne, .rs.nw, .rs.se, .rs.sw { width: 12px; height: 12px; z-index: 3; }
  /* the traffic lights and tools of the title bar stay above the corner handles */
  .lights, .tools { position: relative; z-index: 4; }
  .rs.ne { top: 0; right: 0; cursor: nesw-resize; } .rs.sw { bottom: 0; left: 0; cursor: nesw-resize; }
  .rs.nw { top: 0; left: 0; cursor: nwse-resize; } .rs.se { bottom: 0; right: 0; cursor: nwse-resize; }
  @media (pointer: coarse) { .rs { display: none; } }
  .win.zoomed { width: 100vw; height: 100dvh; max-width: none; max-height: none; margin: 0; border: 0; border-radius: 0; }
  .win::backdrop { background: rgba(11, 61, 54, 0.3); }

  .bar {
    display: grid; grid-template-columns: 1fr auto 1fr; align-items: center; gap: var(--s3);
    padding: 8px 12px; background: linear-gradient(#f4f6f5, #e6eae8); border-bottom: 1px solid var(--line);
    cursor: grab; user-select: none; touch-action: none;
  }
  .zoomed > .bar { cursor: default; }
  .lights { display: flex; gap: 8px; align-items: center; }
  .light {
    width: 13px; height: 13px; border-radius: 50%; padding: 0; border: 0.5px solid rgba(0, 0, 0, 0.25);
    display: grid; place-items: center; font: 700 10px/1 system-ui, sans-serif; color: transparent; cursor: pointer;
  }
  .light.close { background: #ff5f57; }
  .light.zoom { background: #28c840; }
  .light.off { background: #d4d8d6; cursor: default; }
  .lights:hover .light span, .light:focus-visible span { color: rgba(0, 0, 0, 0.55); }
  /* touch: no hover, no Esc – big lights with their glyphs always shown */
  @media (pointer: coarse) {
    .lights { gap: 12px; }
    .light { width: 24px; height: 24px; font-size: 15px; }
    .light span { color: rgba(0, 0, 0, 0.55); }
  }
  .light:focus-visible { outline: 2px solid var(--copper); outline-offset: 2px; }

  .title { min-width: 0; text-align: center; }
  h2 { margin: 0; font-size: 0.92rem; font-weight: 700; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .trail { display: flex; flex-wrap: wrap; justify-content: center; align-items: baseline; gap: 6px; font-size: 0.92rem; }
  .crumb { border: 0; background: none; padding: 0; color: var(--copper-2); cursor: pointer; font: inherit; }
  .crumb:hover { text-decoration: underline; text-underline-offset: 2px; }
  .sep { color: var(--ink-3); }
  .here { font-weight: 700; }
  .tools { display: flex; justify-content: flex-end; gap: var(--s2); }

  .body { overflow: auto; padding: var(--s4) var(--s5); }
  .body.flush { padding: 0; }
  footer { display: flex; justify-content: flex-end; gap: var(--s2); padding: var(--s3) var(--s5); border-top: 1px solid var(--line); background: var(--silk); }
</style>
