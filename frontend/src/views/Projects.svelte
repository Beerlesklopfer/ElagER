<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { partClick } from '../lib/partpopup.svelte.js';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask, askDelete } from '../lib/confirm.svelte.js';
  import { qty, date, dateTime, pic } from '../lib/format.js';
  import { can, loginName } from '../lib/auth.svelte.js';
  import { route, go } from '../lib/router.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups, loadLookups, opts } from '../lib/lookups.svelte.js';
  import { createAddress } from '../lib/addressDialog.svelte.js';
  import FormDialog from '../components/FormDialog.svelte';
  import Photo from '../components/Photo.svelte';
  import Modal from '../components/Modal.svelte';
  import BomImport from '../components/BomImport.svelte';
  import DocLink from '../components/DocLink.svelte';
  import FileBrowser from '../components/FileBrowser.svelte';
  import DavAddress from '../components/DavAddress.svelte';
  import KicadLinkDialog from '../components/KicadLinkDialog.svelte';
  import SumBom from '../components/SumBom.svelte';
  import PartAssign from '../components/PartAssign.svelte';
  import Board3D from '../components/Board3D.svelte';
  import GerberView from '../components/GerberView.svelte';
  import Revisions from '../components/Revisions.svelte';
  import { app } from '../lib/app.svelte.js';
  import LabelPrint from '../components/LabelPrint.svelte';
  import ProjectZipUpload from '../components/ProjectZipUpload.svelte';
  import { uploadProjectZip, zipBlocked, zipResultText } from '../lib/projectzip.js';

  let list = $state([]);
  let printOpen = $state(false);
  let q = $state('');
  let d = $state(null);
  let boards = $state(1);
  let avail = $state(null);
  let useRelated = $state(false);
  let busy = $state(false);
  let projOpen = $state(false);
  let projValues = $state({});
  let projId = $state(null);
  let posOpen = $state(false);
  let posValues = $state({});
  let posId = $state(null);
  let importOpen = $state(false);
  let tab = $state('bom');
  let docOpen = $state(false);
  let docValues = $state({});
  let docId = $state(null);
  let timer;
  let moveOpen = $state(false);

  // project tree (EleLa projekt.ID_ID); open nodes are remembered in the browser
  const OPEN_KEY = 'elager.projects.open';
  let openNodes = $state(new Set(JSON.parse(localStorage.getItem(OPEN_KEY) ?? '[]')));
  function toggle(id) {
    const n = new Set(openNodes);
    n.has(id) ? n.delete(id) : n.add(id);
    openNodes = n;
    localStorage.setItem(OPEN_KEY, JSON.stringify([...n]));
  }
  const byId = $derived(new Map(list.map((p) => [p.id, p])));
  // children per parent; a parent missing from the list (filtered, deleted) puts its children at the top
  const kids = $derived.by(() => {
    const m = new Map();
    for (const p of list) {
      const k = p.id_id != null && byId.has(p.id_id) ? p.id_id : 0;
      if (!m.has(k)) m.set(k, []);
      m.get(k).push(p);
    }
    return m;
  });
  const treeMode = $derived(!q.trim());
  // the selected project's parents are opened
  $effect(() => {
    if (!sel || !list.length) return;
    let p = byId.get(sel), add = [];
    for (let i = 0; p && p.id_id != null && i < 64; i++) { if (!openNodes.has(p.id_id)) add.push(p.id_id); p = byId.get(p.id_id); }
    if (add.length) { const n = new Set(openNodes); add.forEach((x) => n.add(x)); openNodes = n; }
  });
  // projects a project may move under: not itself, not its sub-projects, same type (EleLa: separate device tree)
  // `forTyp`: tree of a new project (sub-project of a device = device tree)
  function parentOptions(self, forTyp = null) {
    const banned = new Set();
    if (self) {
      const walk = (id) => { if (banned.has(id)) return; banned.add(id); (kids.get(id) ?? []).forEach((c) => walk(c.id)); };
      walk(self);
    }
    const typ = forTyp ?? (self ? (byId.get(self)?.typ ?? 0) : 0);
    const out = [];
    const add = (pid, depth) => {
      for (const c of kids.get(pid) ?? []) {
        if (banned.has(c.id)) continue;
        if ((c.typ ?? 0) === typ) out.push({ value: c.id, label: `${'\u00a0\u00a0'.repeat(depth)}${c.bezeichnung}` });
        add(c.id, depth + 1);
      }
    };
    add(0, 0);
    return out;
  }
  // shown state: '' = working copy, else a released version (its git tag), opened from a read-only copy
  let tagged = $state([]);
  let ver = $state('');
  let verPath = $state(null);
  let verBusy = $state(false);
  async function loadVersions() {
    // a refresh of the same project keeps the chosen version while it still exists
    if (!sel || !d?.projekt.handbuch) { tagged = []; ver = ''; verPath = null; return; }
    const id = sel;
    try {
      const r = await api.get(`/projects/${id}/revisions`);
      if (id !== sel) return;
      tagged = r.versions.filter((v) => v.commit && v.tag_present && !v.tag_moved);
    } catch { tagged = []; /* no repository: working copy only */ }
    if (ver && !tagged.some((v) => v.row.id === ver)) { ver = ''; verPath = null; }
  }
  async function pickVersion(v) {
    ver = v; verPath = null;
    if (!v) return;
    verBusy = true;
    try { const r = await api.post(`/projects/${sel}/revisions/${v}/snapshot`); if (ver === v) verPath = r.path; }
    catch (e) { fail(e); ver = ''; } finally { verBusy = false; }
  }
  // folder the views and "open in KiCad" work on
  const viewPath = $derived(ver ? verPath : d?.projekt.handbuch);

  const sel = $derived(route.id ? Number(route.id) : null);

  async function loadList() {
    try { list = await api.get(`/projects${qs({ q })}`); } catch (e) { fail(e); }
  }
  async function loadDetail() {
    avail = null;
    if (!sel) { d = null; return; }
    try { d = await api.get(`/projects/${sel}`); loadVersions(); } catch (e) { fail(e); }
  }
  $effect(() => { loadList(); if (!lookups.addresses.length) loadLookups().catch(() => {}); });
  $effect(() => { sel; tab = 'bom'; ver = ''; verPath = null; tagged = []; loadDetail(); });
  function onQ() { clearTimeout(timer); timer = setTimeout(loadList, 200); }
  const refresh = () => { loadList(); loadDetail(); };

  async function check() {
    try { avail = await api.get(`/projects/${sel}/availability${qs({ quantity: boards })}`); } catch (e) { fail(e); }
  }
  async function produce() {
    if (!(await ask({ title: t('projects.produce'), text: t('projects.produce_confirm', { n: boards }), ok: t('projects.produce_ok'), danger: true }))) return;
    busy = true;
    try {
      const r = await api.post(`/projects/${sel}/produce`, { quantity: Number(boards), use_related: useRelated });
      toast(t('projects.produced', { n: qty(r.quantity) }));
      refresh();
    } catch (e) { fail(e); } finally { busy = false; }
  }
  async function orderMissing() {
    busy = true;
    try {
      const r = await api.post(`/projects/${sel}/order-missing`, { quantity: Number(boards) });
      toast(t('projects.ordered_missing', { n: Array.isArray(r.created) ? r.created.length : r.created }));
      check();
    } catch (e) { fail(e); } finally { busy = false; }
  }

  const projFields = $derived([
    { key: 'bezeichnung', label: t('common.name'), required: true, wide: true },
    { key: 'id_id', label: t('projects.parent'), type: 'select', options: parentOptions(projId, projId ? null : newTyp), numeric: true, wide: true, hint: t('projects.parent_hint') },
    { key: 'adr_id', label: t('projects.customer'), type: 'select', options: opts(lookups.addresses), numeric: true, add: () => createAddress({ kunde: 1 }), addLabel: t('addresses.new') },
    { key: 'termin', label: t('projects.due') },
    { key: 'auftrag', label: t('orders.order_no') },
    { key: 'handbuch', label: t('projects.folder'), type: 'dir', wide: true, hint: t('projects.folder_hint') },
    { key: 'beschreibung', label: t('common.description'), type: 'textarea' },
  ]);
  let newTyp = $state(0);
  // optional project folder as ZIP in the "new project" dialog, uploaded right after creating
  let newZip = $state(null);
  function newProject(parent = null) { newZip = null; projId = null; newTyp = parent ? (byId.get(parent)?.typ ?? 0) : 0; projValues = parent ? { id_id: parent } : {}; projOpen = true; }
  const moveFields = $derived([{ key: 'id_id', label: t('projects.parent'), type: 'select', options: parentOptions(sel), numeric: true, wide: true, hint: t('projects.move_hint') }]);
  async function moveProject(v) {
    try { await api.put(`/projects/${sel}/parent`, { parent_id: v.id_id ?? null }); toast(t('projects.moved')); refresh(); } catch (e) { fail(e); throw e; }
  }
  function editProject() { projId = sel; projValues = { ...d.projekt }; projOpen = true; }
  // KiCad opens on the machine ElageR runs on when that is this one (loopback). From a
  // server, the link helper on this computer opens the project file over WebDAV
  // (elager://kicad?url=…, `elager open-url`).
  async function openKicad() {
    if (!app.info?.local) return openKicadLink();
    try { const r = await api.post('/open-kicad', { path: viewPath }); toast(t('projects.kicad_opened', { file: r.opened })); } catch (e) { fail(e); }
  }
  // WebDAV address of the project file (server mode only), fetched ahead so the click
  // itself hands the link over (browsers want a user gesture for other schemes)
  let kicadDav = $state(null);
  let kicadLinkOpen = $state(false);
  const kicadLinkHref = (url) => `elager://kicad?url=${encodeURIComponent(url)}`;
  $effect(() => {
    const p = viewPath;
    kicadDav = null;
    if (!p || app.info?.local !== false || !app.info?.files_enabled) return;
    api.get(`/files/dav${qs({ path: p })}`).then((r) => { if (p === viewPath) kicadDav = r.project ? `${location.origin}${r.project}` : null; }).catch(() => {});
  });
  function openKicadLink() {
    if (!kicadDav) return;
    // the link helper only takes https addresses: over plain http just the dialog with a hint
    if (location.protocol === 'https:') {
      // a hidden frame: without a handler the page stays as it is (no error page); the
      // dialog offers the same link as a plain link for a second try
      const f = document.createElement('iframe');
      f.style.display = 'none';
      f.src = kicadLinkHref(kicadDav);
      document.body.appendChild(f);
      setTimeout(() => f.remove(), 10000);
    }
    kicadLinkOpen = true;
  }
  async function saveProject(v) {
    try {
      if (projId) await api.put(`/projects/${projId}`, v);
      else {
        const r = await api.post('/projects', v);
        go('projects', r.id);
        // the project exists now: a failed upload is reported, the dialog closes anyway
        if (newZip) {
          const f = newZip; newZip = null;
          toast(t('projectzip.unpacking'));
          uploadProjectZip(r.id, f).then((z) => { toast(zipResultText(z)); refresh(); }).catch(fail);
        }
      }
      toast(t('common.saved')); refresh();
    } catch (e) { fail(e); throw e; }
  }

  const posFields = $derived([
    { key: 'symbol', label: t('projects.designator') },
    { key: 'menge', label: t('common.quantity'), type: 'number' },
    { key: 'wert', label: t('projects.value') },
    { key: 'gehause', label: t('projects.package') },
    { key: 'bezeichnung', label: t('common.name'), wide: true },
    { key: 'artikelnr', label: t('variant.article_no') },
    { key: 'bemerkung', label: t('common.note'), type: 'textarea' },
  ]);
  function newPos() { posId = null; posValues = { menge: 1 }; posOpen = true; }
  function editPos(p) { posId = p.id; posValues = { ...p }; posOpen = true; }
  let assignOpen = $state(false);
  let assignTarget = $state(null);
  function assignPos(p) {
    assignTarget = { positions: [p.id], label: p.symbol || p.bezeichnung || `#${p.id}`, query: p.wert ?? p.bezeichnung ?? '', gehause: p.gehause, variantId: p.bauteilvariante_id };
    assignOpen = true;
  }
  async function savePos(v) {
    try {
      if (posId) await api.put(`/positions/${posId}`, v);
      else await api.post('/positions', { ...v, projekt_id: sel });
      toast(t('common.saved')); loadDetail();
    } catch (e) { fail(e); throw e; }
  }
  async function deletePos(p) {
    if (!(await askDelete(p.symbol || p.bezeichnung || `#${p.id}`))) return;
    try { await api.del(`/positions/${p.id}`); toast(t('common.deleted')); loadDetail(); } catch (e) { fail(e); }
  }
  const docFields = $derived([
    { key: 'bezeichnung', label: t('common.name'), required: true, wide: true },
    { key: 'thema', label: t('docs.topic'), wide: true },
    { key: 'version', label: t('docs.version') },
    { key: 'revision', label: t('docs.revision') },
    { key: 'bearbeiter', label: t('docs.editor') },
    { key: 'datum', label: t('common.date') },
    { key: 'handbuchpdf', label: t('docs.pdf'), type: 'file', ext: 'pdf', wide: true },
    { key: 'handbuch', label: t('docs.file'), type: 'file', wide: true },
    { key: 'bemerkung', label: t('common.note'), type: 'textarea' },
  ]);
  function newDoc() { docId = null; docValues = { datum: new Date().toISOString().slice(0, 10) }; docOpen = true; }
  function editDoc(x) { docId = x.id; docValues = { ...x }; docOpen = true; }
  async function saveDoc(v) {
    try {
      if (docId) await api.put(`/t/projektdoku/${docId}`, v);
      else await api.post('/t/projektdoku', { ...v, projekt_id: sel });
      toast(t('common.saved')); loadDetail();
    } catch (e) { fail(e); throw e; }
  }
  async function deleteDoc() {
    if (!(await askDelete(docValues.bezeichnung || `#${docId}`))) return;
    try { await api.del(`/t/projektdoku/${docId}`); toast(t('common.deleted')); docOpen = false; loadDetail(); } catch (e) { fail(e); }
  }
  const fotos = $derived(d ? d.fotos.filter((f) => f.hat_bild) : []);
  const tabs = ['bom', 'sum', 'revisions', 'docs', 'pictures', 'board3d', 'gerber', 'folder'];
  // frozen as a version: project and BOM cannot change (EleLa)
  const locked = $derived(!!d?.frozen);
  // the folder lock (taken by KiCad lock files ~*.lck over WebDAV): the holder or an administrator lifts it
  const folderLock = $derived(d?.lock ?? null);
  const mayUnlock = $derived(!!folderLock && (can('benutzer') || (loginName() ?? '').toLowerCase() === folderLock.user.toLowerCase()));
  async function releaseLock() {
    const l = folderLock;
    if (!l?.path) return;
    if (!(await ask({ title: t('projects.lock_release'), text: t('projects.lock_release_q', { user: l.user, name: l.name }), ok: t('projects.lock_release'), danger: true }))) return;
    try { await api.del(`/folder-lock${qs({ path: l.path })}`); toast(t('projects.lock_released')); loadDetail(); } catch (e) { fail(e); }
  }
  const count = (k) => (k === 'bom' ? d?.positionen.length : k === 'docs' ? d?.dokumente.length : k === 'pictures' ? fotos.length : 0);
  const short = $derived(avail ? avail.lines.filter((l) => l.missing > 0).length : 0);
</script>

<div class="layout" class:has-detail={sel}>
  <aside class="list">
    <div class="tools">
      <input type="search" class="grow" bind:value={q} oninput={onQ} placeholder={t('common.filter')} aria-label={t('common.filter')} />
      <button class="btn" onclick={() => newProject()}>{t('projects.new')}</button>
    </div>
    <div class="scroll">
      {#snippet row(p, depth)}
        {@const ch = treeMode ? (kids.get(p.id) ?? []) : []}
        <div class="node" style:--depth={depth}>
          {#if ch.length}
            <button class="tog" onclick={() => toggle(p.id)} aria-expanded={openNodes.has(p.id)} aria-label={openNodes.has(p.id) ? t('projects.collapse') : t('projects.expand')}>{openNodes.has(p.id) ? '▾' : '▸'}</button>
          {:else}<span class="tog"></span>{/if}
          <button class="prow" class:sel={p.id === sel} onclick={() => go('projects', p.id)}>
            <strong>{p.bezeichnung}{#if p.projektversion_id}<span class="lock" title={t('revisions.locked')}> 🔒</span>{/if}</strong>
            <span class="muted small">{p.kunde ?? ''}{#if p.termin} · {date(p.termin)}{/if}</span>
            <span class="muted small">{p.positionen} {t('projects.positions')}{#if ch.length} · {t('projects.subprojects_n', { n: ch.length })}{/if}</span>
          </button>
        </div>
        {#if ch.length && openNodes.has(p.id)}
          {#each ch as c (c.id)}{@render row(c, depth + 1)}{/each}
        {/if}
      {/snippet}
      {#each treeMode ? (kids.get(0) ?? []) : list as p (p.id)}
        {@render row(p, 0)}
      {:else}
        <p class="empty">{t('projects.empty')}</p>
      {/each}
    </div>
  </aside>

  <section class="detail scroll">
    {#if !sel}
      <p class="empty">{t('projects.select')}</p>
    {:else if d}
      <header class="head">
        <div class="grow">
          {#if d.pfad.length}<nav class="crumbs small" aria-label={t('projects.parent')}>{#each d.pfad as a (a.id)}<a href={`#/projects/${a.id}`}>{a.bezeichnung}</a> › {/each}</nav>{/if}
          {#if d.projekt.kunde}<p class="muted small">{d.projekt.kunde}</p>{/if}
          <h1>{d.projekt.bezeichnung}</h1>
          {#if d.projekt.beschreibung}<p class="desc">{d.projekt.beschreibung}</p>{/if}
          {#if d.frozen}<p class="frozen small">{t('revisions.frozen', { v: d.frozen.label })}</p>{/if}
          {#if folderLock}
            <p class="frozen small folderlock" title={folderLock.path ?? ''}>
              🔒 {t('projects.locked_by', { user: folderLock.user, since: dateTime(folderLock.since) })}
              {#if mayUnlock && folderLock.path}<button class="btn small quiet" onclick={releaseLock}>{t('projects.lock_release')}</button>{/if}
            </p>
          {/if}
        </div>
        {#if tagged.length}
          <label class="row small vsel">{t('revisions.version')}
            <select value={ver} onchange={(e) => pickVersion(e.currentTarget.value === '' ? '' : Number(e.currentTarget.value))} disabled={verBusy}>
              <option value="">{t('revisions.working_copy')}</option>
              {#each tagged as v (v.row.id)}<option value={v.row.id}>{v.label} · {v.tag}</option>{/each}
            </select>
          </label>
        {/if}
        {#if viewPath && (app.info?.local || kicadDav)}
          <button class="btn" onclick={openKicad}>{t('projects.open_kicad')}</button>
        {/if}
        <button class="btn" onclick={() => (printOpen = true)}>{t('print.label')}</button>
        <button class="btn" onclick={() => (moveOpen = true)}>{t('projects.move')}</button>
        <button class="btn" onclick={() => newProject(sel)}>{t('projects.new_sub')}</button>
        <button class="btn" onclick={editProject} disabled={locked} title={locked ? t('revisions.locked') : ''}>{t('common.edit')}</button>
      </header>

      {#if d.kinder.length}
        <section class="subs">
          <h2>{t('projects.subprojects')} <span class="muted small">{d.kinder.length}</span></h2>
          <ul>
            {#each d.kinder as c (c.id)}
              <li><a href={`#/projects/${c.id}`}>{c.bezeichnung}</a>{#if c.projektversion_id} 🔒{/if} <span class="muted small">{c.positionen} {t('projects.positions')}{#if c.kinder} · {t('projects.subprojects_n', { n: c.kinder })}{/if}</span></li>
            {/each}
          </ul>
        </section>
      {/if}

      <section class="panel check">
        <div class="row wrap">
          <label class="row">{t('projects.boards')} <input type="number" min="1" step="1" bind:value={boards} style="width: 90px" /></label>
          <button class="btn primary" onclick={check}>{t('projects.check')}</button>
          {#if avail}
            <span class="grow"></span>
            <label class="row small"><input type="checkbox" bind:checked={useRelated} />{t('projects.use_related')}</label>
            <button class="btn" onclick={produce} disabled={busy || (!avail.complete && !useRelated)}>{t('projects.produce')}</button>
            <button class="btn" onclick={orderMissing} disabled={busy || avail.complete}>{t('projects.order_missing')}</button>
          {/if}
        </div>
        {#if avail}
          <p class="verdict" class:ok={avail.complete} class:bad={!avail.complete}>
            {avail.complete ? t('projects.complete', { n: qty(avail.quantity) }) : t('projects.incomplete', { n: short, q: qty(avail.quantity) })}
            {#if avail.unlinked.length}<span class="muted"> {t('projects.unlinked', { n: avail.unlinked.length })}</span>{/if}
          </p>
          {#if short}
            <table class="data">
              <thead><tr><th>{t('parts.title')}</th><th>{t('projects.designator')}</th><th class="num">{t('projects.need')}</th><th class="num">{t('projects.available')}</th><th class="num">{t('projects.related')}</th><th class="num">{t('projects.missing')}</th></tr></thead>
              <tbody>
                {#each avail.lines.filter((l) => l.missing > 0) as l}
                  <tr>
                    <td>{#if l.bauteil_id}<a href={`#/parts/${l.bauteil_id}`} onclick={partClick(l.bauteil_id, loadDetail)}>{l.bezeichnung}</a>{:else}{l.bezeichnung}{/if}</td>
                    <td class="mono small">{l.designators.join(', ')}</td>
                    <td class="num mono">{qty(l.need)}</td>
                    <td class="num mono">{qty(l.available)}</td>
                    <td class="num mono">{l.related_allowed ? qty(l.related_available) : '–'}</td>
                    <td class="num mono miss">{qty(l.missing)}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {/if}
        {/if}
      </section>

      <div class="tabs" role="tablist">
        {#each tabs as k}
          <button role="tab" aria-selected={tab === k} class:on={tab === k} onclick={() => (tab = k)}>
            {t(`projects.tab.${k}`)}{#if count(k)}<span class="n">{count(k)}</span>{/if}
          </button>
        {/each}
      </div>

      {#if tab === 'bom'}
      <div class="row">
        <h2 class="grow">{t('projects.bom')} <span class="muted small">{d.positionen.length}</span></h2>
        <button class="btn" onclick={() => (importOpen = true)} disabled={locked}>{t('projects.import_bom')}</button>
        <button class="btn" onclick={newPos} disabled={locked}>{t('projects.new_position')}</button>
      </div>
      {#if d.positionen.length}
        <table class="data">
          <thead><tr><th>{t('projects.designator')}</th><th>{t('projects.value')}</th><th>{t('projects.package')}</th><th>{t('projects.part')}</th><th class="num">{t('common.quantity')}</th><th class="num">{t('projects.available')}</th><th></th></tr></thead>
          <tbody>
            {#each d.positionen as p (p.id)}
              <tr class:unlinked={!p.bauteilvariante_id}>
                <td class="mono">{p.symbol ?? ''}</td>
                <td>{p.wert ?? p.bezeichnung ?? ''}</td>
                <td class="muted">{p.gehause ?? ''}</td>
                <td><div class="withpic"><Photo id={pic(p)} alt={p.bauteil ?? p.wert} /><span>{#if p.bauteil_id}<a href={`#/parts/${p.bauteil_id}`} onclick={partClick(p.bauteil_id, loadDetail)}>{p.bauteil}</a> <span class="muted">{p.variante ?? ''} {p.v_gehause ?? ''}</span>{:else}<span class="muted">—</span>{/if}{#if !p.bauteilvariante_id && !locked} <button class="btn small quiet" onclick={() => assignPos(p)}>{t('assign.action')}</button>{/if}</span></div></td>
                <td class="num mono">{qty(p.menge)}</td>
                <td class="num mono" class:miss={p.bauteilvariante_id && (p.verfuegbar ?? 0) < (p.menge ?? 0) * boards}>{p.bauteilvariante_id ? qty(p.verfuegbar) : ''}</td>
                <td class="num rowbtns">
                  {#if !locked}
                  {#if p.bauteilvariante_id}<button class="btn small quiet" onclick={() => assignPos(p)}>{t('assign.change')}</button>{/if}
                  <button class="btn small quiet" onclick={() => editPos(p)}>{t('common.edit')}</button>
                  <button class="btn small quiet danger" onclick={() => deletePos(p)} aria-label={t('common.delete')}>✕</button>
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="empty">{t('projects.no_positions')}</p>
      {/if}

      {:else if tab === 'sum'}
        <SumBom projectId={sel} {boards} name={d.projekt.bezeichnung} {locked} onassigned={loadDetail} />

      {:else if tab === 'revisions'}
        <Revisions projectId={sel} name={d.projekt.bezeichnung} onchange={refresh} />

      {:else if tab === 'docs'}
        <div class="row">
          <h2 class="grow">{t('projects.tab.docs')}</h2>
          <button class="btn" onclick={newDoc}>{t('docs.new')}</button>
        </div>
        {#if d.dokumente.length}
          <table class="data">
            <thead><tr><th>{t('common.name')}</th><th>{t('docs.topic')}</th><th>{t('docs.version')}</th><th>{t('docs.editor')}</th><th>{t('common.date')}</th><th>{t('docs.files')}</th><th></th></tr></thead>
            <tbody>
              {#each d.dokumente as x (x.id)}
                <tr>
                  <td><strong>{x.bezeichnung}</strong>{#if x.bemerkung}<div class="muted small pre">{x.bemerkung}</div>{/if}</td>
                  <td>{x.thema ?? ''}</td>
                  <td class="mono">{[x.version, x.revision].filter(Boolean).join(' / ')}{#if x.version_bez}<div class="muted small">{x.version_bez}</div>{/if}</td>
                  <td>{x.bearbeiter ?? ''}</td>
                  <td class="mono small">{date(x.datum)}</td>
                  <td class="files">
                    <DocLink href={x.handbuchpdf} label="PDF" />
                    <DocLink href={x.handbuch} label={t('docs.file')} />
                  </td>
                  <td class="num"><button class="btn small quiet" onclick={() => editDoc(x)}>{t('common.edit')}</button></td>
                </tr>
              {/each}
            </tbody>
          </table>
        {:else}
          <p class="empty">{t('docs.empty')}</p>
        {/if}

      {:else if tab === 'pictures'}
        {#if fotos.length}
          <div class="gallery">
            {#each fotos as f (f.id)}
              <Photo id={f.id} size={160} alt={f.bezeichnung ?? d.projekt.bezeichnung} caption={f.bezeichnung} />
            {/each}
          </div>
        {:else}
          <p class="empty">{t('projects.no_pictures')}</p>
        {/if}

      {:else if tab === 'board3d' || tab === 'gerber' || tab === 'folder'}
        {#if ver}<p class="verbanner small">{verBusy ? t('revisions.preparing') : t('revisions.viewing', { v: tagged.find((x) => x.row.id === ver)?.tag ?? '' })}</p>{/if}
        {#if tab === 'folder' && !ver}<ProjectZipUpload projectId={sel} hasFolder={!!d.projekt.handbuch} {locked} onstored={refresh} />{/if}
        {#if !viewPath}
          {#if !ver}<p class="empty">{t('files.no_folder')}</p>{/if}
        {:else if tab === 'board3d'}
          {#key viewPath}<Board3D path={viewPath} />{/key}
        {:else if tab === 'gerber'}
          {#key viewPath}<GerberView path={viewPath} />{/key}
        {:else}
          <p class="muted small mono">{viewPath}</p>
          {#if !ver}<DavAddress path={viewPath} />{/if}
          {#key viewPath}<FileBrowser root={viewPath} />{/key}
        {/if}
      {/if}
    {/if}
  </section>
</div>

<KicadLinkDialog bind:open={kicadLinkOpen} url={kicadDav ?? ''} link={kicadDav && location.protocol === 'https:' ? kicadLinkHref(kicadDav) : ''} />
{#if d}<LabelPrint bind:open={printOpen} kind="projekt" owner={{ tabelle: 'projekt', id: d.projekt.id }}
  defaults={{ name: d.projekt.bezeichnung, subtitle: (d.projekt.beschreibung ?? '').split('\n')[0].slice(0, 60), version: d.frozen?.label ?? tagged[0]?.label ?? '' }} />{/if}
{#snippet zipField()}
  <label class="zipfield small">{t('projectzip.new_field')}
    <input type="file" accept=".zip,application/zip" disabled={!!zipBlocked()} onchange={(e) => (newZip = e.currentTarget.files?.[0] ?? null)} />
    <span class="muted">{zipBlocked() ?? t('projectzip.new_hint')}</span>
  </label>
{/snippet}
<FormDialog bind:open={projOpen} title={projId ? t('common.edit') : t('projects.new')} fields={projFields} values={projValues} onsave={saveProject} extra={projId ? null : zipField} />
<FormDialog bind:open={moveOpen} title={t('projects.move')} fields={moveFields} values={{ id_id: d?.projekt.id_id ?? null }} onsave={moveProject} saveLabel={t('projects.move')} />
<PartAssign bind:open={assignOpen} projectId={sel} target={assignTarget} onassigned={loadDetail} />
<FormDialog bind:open={posOpen} title={posId ? t('common.edit') : t('projects.new_position')} fields={posFields} values={posValues} onsave={savePos} />
<FormDialog bind:open={docOpen} title={docId ? t('common.edit') : t('docs.new')} fields={docFields} values={docValues} onsave={saveDoc} ondelete={docId ? deleteDoc : null} />
<BomImport bind:open={importOpen} projectId={sel} folder={d?.projekt.handbuch} ondone={loadDetail} />

<style>
  .layout { display: grid; grid-template-columns: 300px 1fr; height: 100%; min-height: 0; }
  .list { display: grid; grid-template-rows: auto 1fr; grid-template-columns: minmax(0, 1fr); min-height: 0; min-width: 0; overflow: hidden; border-right: 1px solid var(--line); background: var(--silk); }
  .tools { display: flex; gap: var(--s2); padding: var(--s3); border-bottom: 1px solid var(--line); }
  .node { display: flex; align-items: stretch; padding-left: calc(var(--depth) * 14px); border-bottom: 1px solid var(--line); }
  .tog { flex: 0 0 22px; border: 0; background: none; cursor: pointer; color: var(--ink-3); padding: 0; }
  .crumbs a { color: var(--ink-2); }
  .subs ul { margin: 0; padding-left: 1.2em; display: grid; gap: 2px; }
  .prow { display: grid; flex: 1; min-width: 0; width: 100%; text-align: left; border: 0; background: none; padding: var(--s2) var(--s3); cursor: pointer; border-left: 3px solid transparent; overflow-wrap: anywhere; }
  .prow:hover { background: #eef2f0; }
  .prow.sel { background: var(--copper-tint); border-left-color: var(--copper); }
  .detail { padding: var(--s5); display: grid; gap: var(--s4); align-content: start; }
  .head { display: flex; gap: var(--s3); align-items: flex-start; }
  .desc { color: var(--ink-2); white-space: pre-line; max-width: 70ch; }
  .check { padding: var(--s4); display: grid; gap: var(--s3); }
  .wrap { flex-wrap: wrap; gap: var(--s3); }
  .verdict { padding: var(--s2) var(--s3); border-left: 4px solid; border-radius: var(--r-s); }
  .verdict.ok { border-color: var(--green); background: var(--green-tint); }
  .verdict.bad { border-color: var(--red); background: var(--red-tint); }
  .miss { color: var(--red); font-weight: 700; }
  tr.unlinked td { color: var(--ink-3); }
  .rowbtns { white-space: nowrap; }
  .tabs { display: flex; flex-wrap: wrap; gap: 2px; border-bottom: 1px solid var(--line-2); }
  .tabs button { border: 0; background: none; padding: var(--s2) var(--s3); cursor: pointer; color: var(--ink-2); border-bottom: 3px solid transparent; margin-bottom: -1px; white-space: nowrap; }
  .tabs button.on { color: var(--ink); font-weight: 700; border-bottom-color: var(--copper); }
  .n { margin-left: 6px; font-size: 0.8rem; color: var(--ink-3); font-variant-numeric: tabular-nums; }
  .gallery { display: flex; flex-wrap: wrap; gap: var(--s4); }
  .files { display: grid; gap: 2px; }
  .pre { white-space: pre-line; }
  .withpic { display: flex; gap: var(--s2); align-items: center; }
  .frozen { display: inline-block; margin-top: var(--s2); padding: 2px var(--s2); border-left: 3px solid var(--copper); background: var(--copper-tint); }
  .folderlock { display: flex; align-items: center; gap: var(--s2); width: fit-content; }
  .lock { font-weight: 400; font-size: 0.85em; }
  .vsel { gap: var(--s2); align-self: center; }
  .zipfield { display: grid; gap: 2px; margin-top: var(--s3); color: var(--ink-2); }
  .verbanner { padding: var(--s2) var(--s3); border-left: 3px solid var(--copper); background: var(--copper-tint); }
  @media (max-width: 900px) {
    .layout { grid-template-columns: 1fr; }
    .layout.has-detail .list { display: none; }
    .layout:not(.has-detail) .detail { display: none; }
  }
</style>
