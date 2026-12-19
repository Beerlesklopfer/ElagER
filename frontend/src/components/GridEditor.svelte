<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Compartment grid drawn like the box tray in the storage view, edited
  // without a box: drag across compartments to join them, click one to apply
  // the chosen tool (block, split front/back, undo). `layout` is
  // { gesperrt: Set, verbunden: [[a, b]], geteilt: Set } (lib/fachraster.js).
  import { t } from '../lib/i18n.svelte.js';
  import { drawers, fitLayout, growRect, members, joinOf } from '../lib/fachraster.js';

  let { cols, rows, layout = $bindable() } = $props();
  const uid = $props.id();
  let tool = $state('block');
  let drag = $state(null); // { from, to }
  let note = $state('');
  let justDragged = false;

  const ok = $derived(cols > 0 && rows > 0 && cols <= 100 && rows <= 100);
  const fitted = $derived(ok ? fitLayout(layout, cols, rows) : null);
  const cells = $derived(fitted ? drawers(cols, rows, fitted) : []);
  const dragSet = $derived(drag && fitted && drag.from !== drag.to ? new Set(members(...growRect(drag.from, drag.to, fitted, cols), cols)) : new Set());

  const copy = () => { const l = fitLayout(layout, cols, rows); return { gesperrt: new Set(l.gesperrt), verbunden: [...l.verbunden], geteilt: new Set(l.geteilt) }; };

  function down(ev, c) {
    // touch keeps the pointer on the first compartment: no joining by swiping, scrolling stays
    if (ev.button !== 0 || ev.pointerType === 'touch') return;
    drag = { from: c.n, to: c.n };
  }
  function over(ev, c) {
    if (!drag) return;
    if (ev.buttons === 0) { drag = null; return; }
    drag.to = c.n;
  }
  function up() {
    const d = drag;
    drag = null;
    if (!d || d.from === d.to) return;
    const l = copy();
    const [a, b] = growRect(d.from, d.to, l, cols);
    const ms = members(a, b, cols);
    if (ms.some((x) => l.gesperrt.has(x))) { note = t('storage.join_blocked'); return; }
    l.verbunden = l.verbunden.filter(([p, q]) => !members(p, q, cols).some((x) => ms.includes(x)));
    ms.slice(1).forEach((x) => l.geteilt.delete(x));
    l.verbunden.push([a, b]);
    note = '';
    layout = l;
    // the click that may follow on the same compartment must not apply the tool as well
    justDragged = true;
    setTimeout(() => (justDragged = false));
  }
  function click(c) {
    if (justDragged) { justDragged = false; return; }
    const l = copy();
    const join = joinOf(l, c.n, cols);
    const ms = join ? members(join[0], join[1], cols) : [c.n];
    if (tool === 'block') {
      if (l.gesperrt.has(c.n)) l.gesperrt.delete(c.n);
      else {
        l.verbunden = l.verbunden.filter((j) => j !== join);
        ms.forEach((x) => { l.gesperrt.add(x); l.geteilt.delete(x); });
      }
    } else if (tool === 'split') {
      if (l.gesperrt.has(c.n)) return;
      if (l.geteilt.has(c.n)) l.geteilt.delete(c.n); else l.geteilt.add(c.n);
    } else {
      // undo everything on this compartment
      l.verbunden = l.verbunden.filter((j) => j !== join);
      ms.forEach((x) => { l.gesperrt.delete(x); l.geteilt.delete(x); });
    }
    note = '';
    layout = l;
  }
  const label = (c) => `${t('storage.drawer')} ${c.nr}${c.blocked ? ': ' + t('storage.blocked') : c.halves ? ': ' + t('grid.split') : c.w * c.h > 1 ? ': ' + t('grid.joined') : ''}`;
</script>

<svelte:window onpointerup={up} />

{#if ok}
  <div class="tools" role="radiogroup" aria-label={t('grid.tool')}>
    <span class="small muted">{t('grid.tool')}:</span>
    {#each [['block', t('grid.block')], ['split', t('grid.split')], ['clear', t('grid.clear')]] as [k, l] (k)}
      <label class="tool" class:on={tool === k}><input type="radio" name={`grid-tool-${uid}`} value={k} bind:group={tool} /> {l}</label>
    {/each}
  </div>
  <div class="tray" style:--cols={cols}>
    {#each cells as c (c.n)}
      <button type="button" class="drawer" class:blocked={c.blocked} class:sel={dragSet.has(c.n)}
        style:grid-column={`${c.col} / span ${c.w}`} style:grid-row={`${c.row} / span ${c.h}`}
        aria-label={label(c)} title={label(c)}
        onpointerdown={(ev) => down(ev, c)} onpointerenter={(ev) => over(ev, c)} onclick={() => click(c)}>
        <span class="nr mono">{c.nr}</span>
        {#if c.halves}<span class="halves"><span>{t('storage.front')}</span><span>{t('storage.back')}</span></span>{/if}
      </button>
    {/each}
  </div>
  <p class="small muted">{t('grid.hint')}</p>
  {#if note}<p class="small error" role="alert">{note}</p>{/if}
{:else}
  <p class="small muted">{t('grid.need_size')}</p>
{/if}

<style>
  .tools { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; margin-bottom: var(--s2); }
  .tool { display: inline-flex; gap: 4px; align-items: center; padding: 2px 8px; border: 1px solid var(--line); border-radius: var(--r-m); cursor: pointer; font-size: 0.86rem; }
  .tool.on { border-color: var(--copper); background: var(--copper-tint); }
  .tool input { margin: 0; }
  .tray {
    display: grid; grid-template-columns: repeat(var(--cols), minmax(36px, 1fr)); grid-auto-rows: minmax(40px, auto); gap: 4px;
    padding: 8px; background: #2a3532; border-radius: var(--r-m); box-shadow: inset 0 2px 6px rgba(0, 0, 0, 0.45);
    user-select: none; max-height: 50vh; overflow: auto;
  }
  .drawer {
    display: grid; align-content: space-between; gap: 2px; padding: 4px; border: 0; border-radius: 3px; text-align: left;
    background: #3a4643; color: #9fb0ab; font: inherit; cursor: pointer;
  }
  .drawer:hover { background: #46534f; }
  .drawer:focus-visible { outline: 2px solid var(--copper); outline-offset: 1px; }
  .drawer.blocked { background: repeating-linear-gradient(135deg, #2f3a37 0 8px, #3a4643 8px 16px); }
  .drawer.blocked .nr { color: #6f807b; text-decoration: line-through; }
  .drawer.sel { box-shadow: inset 0 0 0 3px var(--copper); }
  .nr { font-size: 0.86rem; font-weight: 700; }
  .halves { display: grid; gap: 1px; font-size: 0.68rem; }
  .halves span + span { border-top: 1px dashed #56645f; }
</style>
