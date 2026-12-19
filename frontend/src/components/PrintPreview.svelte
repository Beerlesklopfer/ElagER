<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Print preview of a whole label job: every page as the printer prints it (the
  // dots that come out, after the print strength), on its tape with the margins
  // the printer leaves and the cuts between the labels. QL tape runs down the
  // screen, PT tape across it. Fit to the window or about real size (1 mm = 1 mm
  // at 96 dpi). A click on a label reports the page and the dot it hit.
  import { t } from '../lib/i18n.svelte.js';
  import { mm } from '../lib/labels.js';

  /**
   * pages: [{ w, h, png }] in display orientation (png: base64, drawn by the server); dpi; pt: PT tape (pages run
   * across the screen); tapeMm: tape width; dieCut: die-cut labels (no feed
   * margin); cutEvery: a cut after every n labels (0 = none between); half: half
   * cuts; labelMm: length of a die-cut label (its print area is shorter and
   * sits in it); sheet: sheets of paper (counted as pages); copies; onpick(page, x, y) with x/y in dots of that page
   */
  let { pages = [], dpi = 300, pt = false, sheet = false, tapeMm = 0, dieCut = false, labelMm = 0, copies = 1, cutEvery = 1, half = false, onpick = null } = $props();
  // a cut between page i - 1 and page i (every `cutEvery` labels; 0 = none between)
  const cutBefore = (i) => i > 0 && cutEvery > 0 && i % cutEvery === 0;

  let real = $state(false);
  let boxW = $state(0);

  // feed margin at each end of a label (ESC i d: QL 35 dots at 300 dpi, PT 14 at 180)
  const feedMm = $derived(dieCut ? 0 : mm(pt ? 14 : 35, pt ? 180 : 300));
  const pageMm = (p) => ({ w: mm(p.w, dpi), h: mm(p.h, dpi) });
  // QL: the tape is as wide as the medium, the print area sits in it; PT likewise across
  const across = (p) => (pt ? pageMm(p).h : pageMm(p).w);
  const tape = $derived(Math.max(tapeMm || 0, ...pages.map(across)));
  const widest = $derived(Math.max(1, ...pages.map((p) => (pt ? pageMm(p).w + 2 * feedMm : tape))));
  // px per mm: about real size, or the widest page filling the box (not larger than 3× real)
  const REAL = 96 / 25.4;
  // PT labels are short: fit about three of them side by side
  // (PT: + about 2 mm for the cut mark between labels)
  const k = $derived(real || !boxW ? REAL : Math.min(REAL * 3, (boxW - 24) / (pt ? Math.min(3, pages.length) * (widest + 2) : widest)));
  // along the tape: the page plus feed margins, a die-cut label as long as it is
  const alongMm = (p) => (pt ? pageMm(p).w + 2 * feedMm : Math.max(labelMm || 0, pageMm(p).h + 2 * feedMm));
  const lengthMm = $derived(pages.reduce((s, p) => s + alongMm(p), 0) * Math.max(1, copies));
  const count = $derived(pages.length * Math.max(1, copies));

  function pick(e, i, p) {
    if (!onpick) return;
    const r = e.currentTarget.getBoundingClientRect();
    onpick(i, ((e.clientX - r.left) / r.width) * p.w, ((e.clientY - r.top) / r.height) * p.h);
  }
</script>

<div class="pv">
  <div class="bar small">
    <span>{sheet ? t(count === 1 ? 'print.sheets_one' : 'print.sheets', { n: count }) : t(count === 1 ? 'print.summary_one' : 'print.summary', { n: count, mm: Math.round(lengthMm) })}</span>
    <span class="seg" role="group" aria-label={t('print.scale')}>
      <button type="button" class="btn small" class:on={!real} onclick={() => (real = false)}>{t('print.scale_fit')}</button>
      <button type="button" class="btn small" class:on={real} onclick={() => (real = true)}>{t('print.scale_real')}</button>
    </span>
  </div>
  <div class="area" class:pt bind:clientWidth={boxW}>
    {#each pages as p, i (i)}
      {@const s = pageMm(p)}
      {#if cutBefore(i)}<div class="cut" class:pt class:half title={half ? t('print.cut_half') : t('print.cut')}></div>
      {:else if i > 0}<div class="gap" class:pt></div>{/if}
      <div
        class="tape"
        style:width={`${(pt ? s.w + 2 * feedMm : tape) * k}px`}
        style:height={`${(pt ? tape : alongMm(p)) * k}px`}
      >
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
        <img
          src={`data:image/png;base64,${p.png}`}
          class:pick={!!onpick}
          style:width={`${s.w * k}px`}
          style:height={`${s.h * k}px`}
          alt={`${t('print.preview')} ${i + 1}/${pages.length}`}
          onclick={(e) => pick(e, i, p)}
        />
      </div>
    {/each}
  </div>
  <p class="muted small">{dpi} dpi{#if pages.length}{' · '}{Math.round(pageMm(pages[0]).w)} × {Math.round(pageMm(pages[0]).h)} mm{/if}{#if copies > 1}{' · '}{t('print.sets', { n: copies })}{/if}</p>
</div>

<style>
  .pv { display: grid; gap: var(--s2); min-width: 0; }
  .bar { display: flex; justify-content: space-between; align-items: center; gap: var(--s2); flex-wrap: wrap; }
  .seg { display: inline-flex; }
  .seg .btn { border-radius: 0; }
  .seg .btn:first-child { border-radius: 6px 0 0 6px; }
  .seg .btn:last-child { border-radius: 0 6px 6px 0; }
  .seg .btn.on { background: var(--ink, #222); color: var(--bg, #fff); }
  .area {
    display: flex; flex-direction: column; align-items: center;
    max-height: 62vh; overflow: auto; padding: var(--s3);
    background: var(--bg-2, #eceae6); border-radius: 6px;
  }
  .area.pt { flex-direction: row; flex-wrap: wrap; align-content: flex-start; justify-content: center; row-gap: var(--s3); }
  /* the tape: medium colour around the print area */
  .tape {
    flex: none; display: flex; align-items: center; justify-content: center;
    background: #fff; box-shadow: 0 1px 3px rgb(0 0 0 / 0.18);
  }
  img { display: block; image-rendering: pixelated; }
  img.pick { cursor: pointer; }
  img.pick:hover { outline: 2px solid var(--accent, #3b6ea5); outline-offset: 1px; }
  /* where the printer cuts */
  .cut { flex: none; align-self: stretch; height: 0; border-top: 2px dashed var(--red, #c62828); margin: 4px 0; }
  .cut.pt { width: 0; height: auto; border-top: 0; border-left: 2px dashed var(--red, #c62828); margin: 0 4px; }
  .cut.half { border-style: dotted; }
  /* labels that stay together: only a hair of space shows where one ends */
  .gap { flex: none; height: 2px; }
  .gap.pt { width: 2px; height: auto; }
</style>
