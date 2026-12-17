<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Gerber view of the project's fabrication files (the set the board house gets).
  // Default is a GerbView-like view: every layer in its own colour on black, stacked in
  // board coordinates, with a layer list to switch them on and off. pcb-stackup also
  // gives the realistic renders of top and bottom.
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { app } from '../lib/app.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import { can } from '../lib/auth.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';

  /** projectId: the ZIP for the board house ("Gerber als ZIP"); version: the
   *  released version shown ('' = none), line: main or a variant name. */
  let { path, projectId = null, version = '', line = 'main', onregenerated = null } = $props();

  let status = $state('idle'); // idle | loading | ready | empty | error
  let error = $state('');
  let dir = $state('');
  let layers = $state([]); // { key, name, side, type, on, color }
  // the converters stay outside the reactive state (large, internal stream objects)
  let convs = new Map(); // name → gerber-to-svg converter
  let sides = $state({}); // realistic top/bottom → blob url
  let mode = $state('layers'); // layers | top | bottom
  let alpha = $state(0.75);
  // bumped after "Gerber neu erzeugen": view and ZIP info load again
  let reload = $state(0);

  // colours in the manner of KiCad's layer colours, per side and kind; the user's choice is kept
  const DEFAULT = {
    'top/copper': '#c83434', 'bottom/copper': '#4d7fc4', 'inner/copper': '#7fc87f',
    'top/silkscreen': '#f2eda1', 'bottom/silkscreen': '#e8b2a7',
    'top/soldermask': '#d864ff', 'bottom/soldermask': '#02ffee',
    'top/solderpaste': '#b4a0a0', 'bottom/solderpaste': '#00c2c2',
    'all/outline': '#d0d2cd', 'all/drill': '#e3b72e',
  };
  const STORE = 'elager.gerber.colors';
  const saved = (() => { try { return JSON.parse(localStorage.getItem(STORE)) || {}; } catch { return {}; } })();
  const colorOf = (k) => saved[k] ?? DEFAULT[k] ?? '#c2c200';
  function setColor(l, c) {
    l.color = c;
    saved[l.key] = c;
    localStorage.setItem(STORE, JSON.stringify(saved));
  }

  // drawing order: bottom side first, the top side over it, outline and drills last
  const SIDE = { bottom: 0, inner: 1, top: 2, all: 3 };
  const TYPE = { copper: 0, solderpaste: 1, soldermask: 2, silkscreen: 3, outline: 4, drill: 5 };
  const order = (l) => (SIDE[l.side] ?? 2.5) * 10 + (TYPE[l.type] ?? 6);

  let urls = [];
  function blobUrl(svg) {
    const u = URL.createObjectURL(new Blob([svg], { type: 'image/svg+xml' }));
    urls.push(u);
    return u;
  }
  function clear() { urls.forEach((u) => URL.revokeObjectURL(u)); urls = []; }

  $effect(() => {
    const p = path;
    reload;
    if (!p) return;
    let cancelled = false;
    status = 'loading';
    (async () => {
      try {
        const set = await api.get(`/gerbers${qs({ path: p })}`);
        if (!set.files.length) { if (!cancelled) status = 'empty'; return; }
        const [files, stackup] = await Promise.all([
          Promise.all(set.files.map(async (f) => ({ filename: f.name, gerber: await (await api.raw(`/files${qs({ path: f.path })}`)).text() }))),
          import('../lib/node-shim.js').then(() => import('pcb-stackup')).then((m) => m.default ?? m),
        ]);
        const s = await stackup(files, { outlineGapFill: 0.011 });
        if (cancelled) return;
        clear();
        sides = { top: blobUrl(s.top.svg), bottom: blobUrl(s.bottom.svg) };
        const used = s.layers.filter((l) => l.converter?.layer?.length);
        convs = new Map(used.map((l) => [l.filename, l.converter]));
        layers = used
          .map((l) => {
            const key = `${l.side}/${l.type}`;
            return { key, name: l.filename, side: l.side, type: l.type, on: l.type !== 'solderpaste', color: colorOf(key) };
          })
          .sort((a, b) => order(a) - order(b) || a.name.localeCompare(b.name));
        dir = set.dir;
        status = 'ready';
      } catch (e) {
        if (!cancelled) { status = 'error'; error = e.message; }
      }
    })();
    return () => { cancelled = true; };
  });
  $effect(() => () => clear());

  // all layers in one SVG, in board coordinates (viewBox units are 1/1000 mm or inch)
  const scaleOf = (c) => (c.units === 'in' ? 25.4 : 1);
  const box = $derived.by(() => {
    if (!layers.length) return null;
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    for (const l of layers) {
      const c = convs.get(l.name);
      const [x, y, w, h] = c.viewBox, k = scaleOf(c);
      x0 = Math.min(x0, x * k); y0 = Math.min(y0, y * k);
      x1 = Math.max(x1, (x + w) * k); y1 = Math.max(y1, (y + h) * k);
    }
    return [x0, y0, x1 - x0, y1 - y0];
  });
  let stackUrl = null;
  const stacked = $derived.by(() => {
    if (!box) return null;
    const [x, y, w, h] = box;
    const groups = layers
      .filter((l) => l.on)
      .map((l) => {
        const c = convs.get(l.name), k = scaleOf(c);
        return `<g fill="${l.color}" stroke="${l.color}" opacity="${alpha}"${k !== 1 ? ` transform="scale(${k})"` : ''}>` +
          (c.defs.length ? `<defs>${c.defs.join('')}</defs>` : '') + c.layer.join('') + '</g>';
      })
      .join('');
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" version="1.1" ` +
      `stroke-linecap="round" stroke-linejoin="round" stroke-width="0" fill-rule="evenodd" viewBox="${x} ${y} ${w} ${h}">` +
      `<g transform="translate(0,${h + 2 * y}) scale(1,-1)">${groups}</g></svg>`;
    if (stackUrl) { URL.revokeObjectURL(stackUrl); urls = urls.filter((u) => u !== stackUrl); }
    stackUrl = blobUrl(svg);
    return stackUrl;
  });

  const current = $derived(mode === 'layers' ? stacked : sides[mode]);
  const all = (on) => layers.forEach((l) => (l.on = on));

  // zoom and pan: wheel zooms around the pointer, dragging moves
  let z = $state(1), x = $state(0), y = $state(0);
  let drag = null;
  $effect(() => { mode; z = 1; x = 0; y = 0; });
  function wheel(e) {
    e.preventDefault();
    const r = e.currentTarget.getBoundingClientRect();
    const px = e.clientX - r.left - r.width / 2, py = e.clientY - r.top - r.height / 2;
    const nz = Math.min(60, Math.max(0.5, z * Math.exp(-e.deltaY * 0.0015)));
    x = px - ((px - x) * nz) / z;
    y = py - ((py - y) * nz) / z;
    z = nz;
  }
  function down(e) { drag = { sx: e.clientX - x, sy: e.clientY - y }; e.currentTarget.setPointerCapture(e.pointerId); }
  function move(e) { if (drag) { x = e.clientX - drag.sx; y = e.clientY - drag.sy; } }

  // "Gerber als ZIP": only Gerber, drill and job files of the state shown (the
  // chosen version's git tag; "Arbeitsstand" = no version: the head of the line)
  const zipParams = () => (version ? { version } : { line: line || 'main' });
  let zipInfo = $state(null);
  let zipBusy = $state(false);
  $effect(() => {
    const id = projectId, q = zipParams();
    reload;
    zipInfo = null;
    if (!id) return;
    let cancelled = false;
    api.get(`/projects/${id}/gerber-zip/info${qs(q)}`).then((r) => { if (!cancelled) zipInfo = r; }).catch(() => {});
    return () => { cancelled = true; };
  });
  async function downloadZip() {
    zipBusy = true;
    try {
      const res = await api.raw(`/projects/${projectId}/gerber-zip${qs(zipParams())}`);
      const blob = await res.blob();
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = zipInfo?.name ?? 'gerber.zip';
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 10000);
    } catch (e) { fail(e); } finally { zipBusy = false; }
  }
  // why the button is off: the state has no Gerber files (named, with what to do)
  const zipNone = $derived(!zipInfo || zipInfo.files.length ? '' : zipInfo.source === 'tag' ? t('gerber.zip_none_tag', { tag: zipInfo.tag }) : zipInfo.source === 'head' ? t('gerber.zip_none_head', { line: zipInfo.line, commit: (zipInfo.commit ?? '').slice(0, 7) }) : t('gerber.zip_none'));
  const zipTitle = $derived(zipInfo ? `${zipInfo.name} · ${zipInfo.source === 'tag' ? t('gerber.zip_from_tag', { tag: zipInfo.tag }) : zipInfo.source === 'head' ? t('gerber.zip_from_head', { line: zipInfo.line, commit: (zipInfo.commit ?? '').slice(0, 7) }) : t('gerber.zip_from_folder')} · ${t('gerber.zip_files', { n: zipInfo.files.length })}` : '');

  // "Gerber neu erzeugen": only for the working state (no version) of a line in
  // git, for those who maintain projects; the server commits to the line's branch
  let regenBusy = $state(false);
  const mayRegen = $derived(!!projectId && !version && can('projekte') && !app.info?.readonly && !!zipInfo && zipInfo.source !== 'folder');
  async function regenerate() {
    const l = line || 'main';
    if (!(await ask({ title: t('gerber.regen'), text: t('gerber.regen_confirm', { line: l }), ok: t('gerber.regen') }))) return;
    regenBusy = true;
    try {
      const r = await api.post(`/projects/${projectId}/gerber/regenerate`, { line: l });
      toast(r.changed ? t('gerber.regen_done', { n: r.written.length, dir: r.dir, commit: (r.commit ?? '').slice(0, 7) }) : t('gerber.regen_same'));
      reload++;
      // a variant's view is a copy of its branch head: the new head needs a new copy
      if (r.changed) onregenerated?.();
    } catch (e) { fail(e); } finally { regenBusy = false; }
  }

  async function openGerbview() {
    try { const r = await api.post('/open-gerbview', { path }); toast(t('gerber.opened', { n: r.opened })); } catch (e) { fail(e); }
  }
</script>

<div class="row bar">
  <h2 class="grow">{t('gerber.title')} {#if dir}<span class="muted small mono">{dir}</span>{/if}</h2>
  {#if projectId}
    {#if zipInfo?.files.length}<span class="small muted mono" title={zipTitle}>{zipInfo.name}</span>{:else if zipNone}<span class="small muted zipnone">{zipNone}</span>{/if}
    <button class="btn small" disabled={zipBusy || !zipInfo?.files.length} title={zipInfo ? (zipInfo.files.length ? zipTitle : zipNone) : ''} onclick={downloadZip}>{t('gerber.zip')}</button>
    {#if mayRegen}
      <button class="btn small" disabled={regenBusy} title={t('gerber.regen_title', { line: line || 'main' })} onclick={regenerate}>{regenBusy ? t('gerber.regen_busy') : t('gerber.regen')}</button>
    {/if}
  {/if}
  {#if app.info?.local}
    <button class="btn small" disabled={status !== 'ready'} onclick={openGerbview}>{t('gerber.open_gerbview')}</button>
  {/if}
</div>

{#if status === 'loading'}
  <p class="empty">{t('gerber.loading')}</p>
{:else if status === 'empty'}
  <p class="empty">{t('gerber.none')}</p>
{:else if status === 'error'}
  <p class="empty">{error}</p>
{:else if status === 'ready'}
  <div class="row bar wrap">
    <button class="btn small" class:on={mode === 'layers'} onclick={() => (mode = 'layers')}>{t('gerber.layers')}</button>
    <button class="btn small" class:on={mode === 'top'} onclick={() => (mode = 'top')}>{t('gerber.top')}</button>
    <button class="btn small" class:on={mode === 'bottom'} onclick={() => (mode = 'bottom')}>{t('gerber.bottom')}</button>
    <span class="grow"></span>
    <button class="btn small quiet" onclick={() => { z = 1; x = 0; y = 0; }}>{t('gerber.fit')}</button>
  </div>
  <div class="view" class:withlist={mode === 'layers'}>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="stage" class:dark={mode === 'layers'} onwheel={wheel} onpointerdown={down} onpointermove={move} onpointerup={() => (drag = null)}>
      {#if current}
        <img src={current} alt={mode} draggable="false" style:transform={`translate(${x}px, ${y}px) scale(${z})`} />
      {/if}
    </div>
    {#if mode === 'layers'}
      <aside class="layers">
        <div class="row">
          <button class="btn small quiet" onclick={() => all(true)}>{t('gerber.all')}</button>
          <button class="btn small quiet" onclick={() => all(false)}>{t('gerber.none_on')}</button>
        </div>
        <ul>
          {#each layers as l (l.name)}
            <li>
              <input type="color" value={l.color} oninput={(e) => setColor(l, e.currentTarget.value)} aria-label={t('gerber.color')} />
              <label title={l.name}>
                <input type="checkbox" bind:checked={l.on} />
                <span class="lname">{l.name.replace(/^.*?-(?=[^-]+$)/, '')}</span>
                <span class="muted small">{[l.side && t(`gerber.side.${l.side}`), l.type && t(`gerber.type.${l.type}`)].filter(Boolean).join(' · ') || '?'}</span>
              </label>
            </li>
          {/each}
        </ul>
        <label class="alpha small">{t('gerber.opacity')}
          <input type="range" min="0.2" max="1" step="0.05" bind:value={alpha} />
        </label>
      </aside>
    {/if}
  </div>
  <p class="muted small">{t('gerber.hint')}</p>
{/if}

<style>
  .bar { margin-bottom: var(--s2); }
  .wrap { flex-wrap: wrap; }
  .btn.on { border-color: var(--copper); color: var(--copper); font-weight: 700; }
  .view { display: grid; gap: var(--s3); }
  .view.withlist { grid-template-columns: 1fr 260px; }
  .stage {
    position: relative; height: min(70vh, 640px); border: 1px solid var(--line-2); border-radius: var(--r-m);
    overflow: hidden; background: #e8ece9; cursor: grab; touch-action: none;
  }
  .stage.dark { background: #000; }
  .stage:active { cursor: grabbing; }
  img { position: absolute; inset: 3%; width: 94%; height: 94%; object-fit: contain; transform-origin: center; user-select: none; }
  .layers { display: grid; grid-template-rows: auto 1fr auto; gap: var(--s2); height: min(70vh, 640px); min-height: 0; }
  .zipnone { max-width: 46ch; }
  ul { list-style: none; margin: 0; padding: 0; overflow: auto; border: 1px solid var(--line-2); border-radius: var(--r-m); }
  li { display: flex; align-items: center; gap: var(--s2); padding: 4px var(--s2); border-bottom: 1px solid var(--line); }
  li label { display: grid; grid-template-columns: auto 1fr; column-gap: var(--s2); align-items: center; cursor: pointer; min-width: 0; flex: 1; }
  li label .muted { grid-column: 2; }
  .lname { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--mono); font-size: 0.85rem; }
  input[type='color'] { width: 22px; height: 22px; padding: 0; border: 1px solid var(--line-2); border-radius: 3px; background: none; cursor: pointer; flex: none; }
  .alpha { display: grid; gap: 2px; color: var(--ink-2); }
  @media (max-width: 900px) { .view.withlist { grid-template-columns: 1fr; } .layers { height: auto; } }
</style>
