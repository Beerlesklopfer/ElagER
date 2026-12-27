<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { untrack } from 'svelte';
  import { partClick } from '../lib/partpopup.svelte.js';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask, askDelete, leaveGuard } from '../lib/confirm.svelte.js';
  import { qty, date, dateTime, pic } from '../lib/format.js';
  import { can, loginName } from '../lib/auth.svelte.js';
  import { route, go, setLeaveGuard, replaceHash } from '../lib/router.svelte.js';
  import { pickFields, fieldChanges, reloadForm } from '../lib/headedit.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups, loadLookups, opts } from '../lib/lookups.svelte.js';
  import { watchChanges } from '../lib/changes.js';
  import StaleHint from '../components/StaleHint.svelte';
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
  import ProjectOrders from '../components/ProjectOrders.svelte';
  import ProjectResult from '../components/ProjectResult.svelte';
  import ProjectAbs from '../components/ProjectAbs.svelte';
  import ProjectMails from '../components/ProjectMails.svelte';
  import Revisions from '../components/Revisions.svelte';
  import ProjectWiki from '../components/ProjectWiki.svelte';
  import { app } from '../lib/app.svelte.js';
  import LabelPrint from '../components/LabelPrint.svelte';
  import ProjectZipUpload from '../components/ProjectZipUpload.svelte';
  import ProjectDelete from '../components/ProjectDelete.svelte';
  import ProjectTrash from '../components/ProjectTrash.svelte';
  import ProjectKit from '../components/ProjectKit.svelte';
  import { folderSuggestion, uploadProjectZip, zipBlocked, zipHasFolder, zipResultText } from '../lib/projectzip.js';
  import { revView } from '../lib/revisionview.svelte.js';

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
  let deleteOpen = $state(false);
  let trashOpen = $state(false);
  let kitOpen = $state(false);
  let locOpen = $state(false);
  // deleting and restoring need the right "projekte" and a writable database
  const mayTrash = $derived(can('projekte') && !app.info?.readonly);
  function deleted() { go('projects'); loadList(); }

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
  // lines of the project: main and its variants (git branches variante/<Name>);
  // `line` is the one every view shows (BOM, 3D, Gerber, files), "open in KiCad"
  // and the revisions tab's toolbar act on; kept in the address (#/projects/24?line=RPI)
  let lines = $state([]);
  let line = $state('main');
  const sameLine = (a, b) => (a || 'main').toLowerCase() === (b || 'main').toLowerCase();
  const isMainLine = $derived(sameLine(line, 'main'));
  const lineTitle = (l) => (l.main ? (l.display_name ? `${t('variants.main')} – ${l.display_name}` : t('variants.main')) : l.display_name ? `${l.name} – ${l.display_name}` : l.name);
  // another project (or a link with ?line=) starts on the line of the address, else main
  $effect(() => { sel; const want = route.query.line; untrack(() => { line = want || 'main'; }); });
  // the chosen line goes into the address (no new history entry), other parameters stay
  $effect(() => {
    const l = line, id = sel;
    if (!id) return;
    untrack(() => {
      const q = new URLSearchParams(location.hash.split('?')[1] ?? '');
      if (sameLine(l, 'main')) q.delete('line'); else q.set('line', l);
      const qs2 = q.toString();
      const h = `#/projects/${id}${qs2 ? `?${qs2}` : ''}`;
      if (location.hash.startsWith(`#/projects/${id}`) && h !== location.hash) replaceHash(h);
    });
  });
  // frozen state of the chosen line (a variant's own release; main: the project's)
  const lineInfo = $derived(lines.find((l) => sameLine(l.main ? 'main' : l.name, line)) ?? null);
  // shown state: '' = working copy, else a released version (its git tag), opened from a read-only copy
  let tagged = $state([]);
  let ver = $state('');
  let verPath = $state(null);
  let verBusy = $state(false);
  async function loadVersions() {
    // a refresh of the same project keeps the chosen version while it still exists
    if (!sel || !d?.projekt.handbuch) { tagged = []; ver = ''; verPath = null; lines = []; line = 'main'; return; }
    const id = sel;
    try {
      const r = await api.get(`/projects/${id}/revisions`);
      if (id !== sel) return;
      tagged = r.versions.filter((v) => v.commit && v.tag_present && !v.tag_moved);
      lines = r.lines ?? [];
    } catch { tagged = []; lines = []; /* no repository: working copy only */ }
    if (!lines.some((l) => sameLine(l.main ? 'main' : l.name, line))) line = 'main';
    if (ver && !tagged.some((v) => v.row.id === ver)) { ver = ''; verPath = null; }
  }
  // the versions of the chosen line only; another line drops a version of the former
  // cancelled ones only with "Stornierte zeigen" (revisions tab) or while chosen
  const lineTagged = $derived(tagged.filter((v) => sameLine(v.line, line) && (!v.cancelled || revView.showCancelled || v.row.id === ver)));
  $effect(() => { line; untrack(() => { if (ver && !tagged.some((v) => v.row.id === ver && sameLine(v.line, line))) { ver = ''; verPath = null; } }); });
  async function pickVersion(v) {
    ver = v; verPath = null;
    if (!v) return;
    verBusy = true;
    try { const r = await api.post(`/projects/${sel}/revisions/${v}/snapshot`); if (ver === v) verPath = r.path; }
    catch (e) { fail(e); ver = ''; } finally { verBusy = false; }
  }
  // the working state of a variant: a read-only copy of its branch head (the
  // project folder is the main line); fetched again on every change of tab (or
  // project reload): the server answers with the copy of the current head, a
  // moved head gives a new path and the views load again
  let lineSnap = $state(null);
  let lineBusy = $state(false);
  let lineErr = $state('');
  let lineReload = $state(0);
  const needFiles = $derived(['board3d', 'gerber', 'folder'].includes(tab) || importOpen);
  $effect(() => {
    const id = sel, l = line, want = !isMainLine && !ver && needFiles && !!d?.projekt.handbuch;
    lineReload; tab; d;
    if (!want) { if (isMainLine || !id) lineSnap = null; return; }
    let cancelled = false;
    lineBusy = true;
    lineErr = '';
    const n = lineReload;
    api.get(`/projects/${id}/variants/${encodeURIComponent(l)}/snapshot`)
      // the same copy keeps the object (no reload of the views)
      .then((r) => { if (!cancelled) { const old = untrack(() => lineSnap); if (!(old && old.id === id && old.path === r.path)) lineSnap = { ...r, id, reload: n }; } })
      .catch((e) => { if (!cancelled) { lineSnap = null; lineErr = e?.message ?? String(e); } })
      .finally(() => { if (!cancelled) lineBusy = false; });
    return () => { cancelled = true; };
  });
  const linePath = $derived(!isMainLine && lineSnap && lineSnap.id === sel && sameLine(lineSnap.line, line) ? lineSnap.path : null);
  // folder the views work on: a released version, the variant's head or the project folder (main)
  const viewPath = $derived(ver ? verPath : isMainLine ? d?.projekt.handbuch : linePath);
  // "open in KiCad" (per line in the revisions tab) always starts from the project
  // folder (a variant: elager-cli checks out its branch)
  const kicadPath = $derived(d?.projekt.handbuch);

  const sel = $derived(route.id ? Number(route.id) : null);

  async function loadList() {
    try { list = await api.get(`/projects${qs({ q })}`); } catch (e) { fail(e); }
  }
  let loadSeq = 0;
  async function loadDetail() {
    avail = null;
    const seq = ++loadSeq;
    if (!sel) { d = null; return; }
    const want = sel;
    try {
      const r = await api.get(`/projects/${want}`);
      // only the latest request counts: a late answer (another project, or an older load of
      // this one) must not land in the form (a save would write it here)
      if (seq !== loadSeq) return;
      d = r; loadVersions();
    } catch (e) { if (seq === loadSeq && want === sel) fail(e); }
  }
  $effect(() => { loadList(); if (!lookups.loaded) loadLookups().catch(() => {}); });
  $effect(() => { sel; tab = 'bom'; ver = ''; verPath = null; tagged = []; loadDetail(); });
  // #/projects/<id>?wiki=<page> (links of wiki pages, the AI's ui_navigate): the wiki tab
  $effect(() => { if (sel && route.query.wiki) tab = 'wiki'; });
  // #/projects/<id>?tab=ergebnis (the overview of the bookkeeping): the result tab
  $effect(() => { if (sel && route.query.tab === 'ergebnis' && can('einstellungen')) tab = 'result'; });
  function onQ() { clearTimeout(timer); timer = setTimeout(loadList, 200); }
  const refresh = () => { loadList(); loadDetail(); };
  // live refresh: projects changed elsewhere (another workstation, the AI). The list holds no
  // input; the shown project with unsaved header fields only gets a hint.
  let stale = $state(false);
  const reloadDetail = () => { stale = false; loadDetail(); };
  $effect(() => watchChanges(['project'], (b) => {
    loadList();
    if (!sel) return;
    const mine = b.all || b.changes.some((c) => c.table !== 'projekt' || c.id == null || c.id === sel);
    if (!mine) return;
    if (headDirty) stale = true;
    else reloadDetail();
  }));
  $effect(() => { if (stale && !headDirty) untrack(reloadDetail); });

  async function check() {
    try { avail = await api.get(`/projects/${sel}/availability${qs({ quantity: boards, line: isMainLine ? null : line })}`); } catch (e) { fail(e); }
  }
  async function produce() {
    const text = isMainLine ? t('projects.produce_confirm', { n: boards }) : t('variants.produce_confirm', { n: boards, line });
    if (!(await ask({ title: t('projects.produce'), text, ok: t('projects.produce_ok'), danger: true }))) return;
    busy = true;
    try {
      const r = await api.post(`/projects/${sel}/produce`, { quantity: Number(boards), use_related: useRelated, line: isMainLine ? null : line });
      toast(t('projects.produced', { n: qty(r.quantity) }));
      refresh();
    } catch (e) { fail(e); } finally { busy = false; }
  }
  async function orderMissing() {
    busy = true;
    try {
      const r = await api.post(`/projects/${sel}/order-missing`, { quantity: Number(boards), line: isMainLine ? null : line });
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
    // the switch "Mail" (off by default); later in the tab Mails
    ...(projId ? [] : [{ key: 'mail', label: t('pmail.switch'), type: 'checkbox', hint: t('pmail.new_hint') }]),
  ]);
  let newTyp = $state(0);
  // optional project folder as ZIP in the "new project" dialog, uploaded right after creating
  let newZip = $state(null);
  function newProject(parent = null) { newZip = null; projId = null; newTyp = parent ? (byId.get(parent)?.typ ?? 0) : 0; projValues = parent ? { id_id: parent } : {}; projOpen = true; }
  const moveFields = $derived([{ key: 'id_id', label: t('projects.parent'), type: 'select', options: parentOptions(sel), numeric: true, wide: true, hint: t('projects.move_hint') }]);
  async function moveProject(v) {
    try { await api.put(`/projects/${sel}/parent`, { parent_id: v.id_id ?? null }); toast(t('projects.moved')); refresh(); } catch (e) { fail(e); throw e; }
  }
  // a frozen project keeps its BOM, version and files, but name, subtitle and description are
  // organisation (like the tree position): "Umbenennen" changes only these three
  let renameOpen = $state(false);
  const renameFields = $derived([
    { key: 'bezeichnung', label: t('common.name'), required: true, wide: true, max: 100 },
    { key: 'info', label: t('common.info'), wide: true, max: 255 },
    { key: 'beschreibung', label: t('common.description'), type: 'textarea', hint: t('projects.rename_hint') },
  ]);
  const renameValues = $derived({ id: sel, bezeichnung: d?.projekt.bezeichnung ?? '', info: d?.projekt.info ?? '', beschreibung: d?.projekt.beschreibung ?? '' });
  async function renameProject(v) {
    if ('bezeichnung' in v && !String(v.bezeichnung ?? '').trim()) { fail(t('projects.name_required')); throw new Error('name'); }
    for (const k of ['bezeichnung', 'info']) if (k in v) v[k] = String(v[k] ?? '').trim();
    try { await api.put(`/projects/${sel}`, v); toast(t('projects.renamed')); refresh(); } catch (e) { fail(e); throw e; }
  }
  // unsaved header edits go into the dialog, so its save includes them (and the header is clean after)
  function editProject() { projId = sel; projValues = { ...d.projekt, ...headChanges }; projOpen = true; }
  // KiCad opens on the machine ElagER runs on when that is this one (loopback). From a
  // server, the link helper on this computer (`elager-cli open-url`) opens it: with
  // project repositories (project_git) the link carries the project ID and elager-cli
  // locks the project, checks it out with git and pushes it after KiCad; the url
  // parameter stays for older clients, which open the file over WebDAV
  // (elager://kicad?url=…&project=<id>). A project someone holds (folder lock) can be
  // opened read-only besides: `&readonly=1` makes elager-cli clone it without the lock
  // into its own copy, which is deleted after KiCad and never uploaded.
  // `l`: the line (branch) to open, 'main' or a variant's name; each line of the
  // revisions tab has its own button
  async function openKicad(l = 'main', readonly = false) {
    if (!app.info?.local) return openKicadLink(l, readonly);
    // locally the folder is the main line; variants open only through elager-cli
    if (!sameLine(l, 'main')) return;
    try { const r = await api.post('/open-kicad', { path: kicadPath }); toast(t('projects.kicad_opened', { file: r.opened })); } catch (e) { fail(e); }
  }
  // WebDAV address of the project file (server mode only), fetched ahead so the click
  // itself hands the link over (browsers want a user gesture for other schemes)
  let kicadDav = $state(null);
  let kicadLinkOpen = $state(false);
  // what the dialog shows: WebDAV address, variant ('' = main), read-only, the elager:// link
  let kicadDlg = $state({ url: '', variant: '', readonly: false, link: '' });
  // the repository is the original project's (older version rows have none)
  const gitProject = $derived(app.info?.project_git && d?.projekt ? (d.projekt.id_id_version ?? d.projekt.id ?? sel) : null);
  // a variant: `&variant=<Name>` makes elager-cli check out its branch into its own copy (<id>@<Name>)
  // `git` false: a released version's snapshot, opened over WebDAV only (the project's
  // git checkout would be the branch head, not the version)
  const kicadLinkHref = (url, readonly = false, l = 'main', git = true) => `elager://kicad?url=${encodeURIComponent(url)}${gitProject && git ? `&project=${gitProject}${sameLine(l, 'main') ? '' : `&variant=${encodeURIComponent(l)}`}${readonly ? '&readonly=1' : ''}` : ''}`;
  $effect(() => {
    const p = kicadPath;
    kicadDav = null;
    if (!p || app.info?.local !== false || !app.info?.files_enabled) return;
    api.get(`/files/dav${qs({ path: p })}`).then((r) => { if (p === kicadPath) kicadDav = r.project ? `${location.origin}${r.project}` : null; }).catch(() => {});
  });
  function openKicadLink(l = 'main', readonly = false) {
    if (!kicadDav) return;
    const main = sameLine(l, 'main');
    // a variant line: never the WebDAV address (that is the main line's folder); only elager-cli opens it
    handLink({ url: main ? kicadDav : '', variant: main ? '' : l, readonly, href: kicadLinkHref(kicadDav, readonly, l) });
  }
  // hands an elager:// link to elager-cli and shows the dialog
  function handLink({ url, variant, readonly, href }) {
    const https = location.protocol === 'https:';
    // the link helper only takes https addresses: over plain http just the dialog with a hint
    if (https) {
      // a hidden frame: without a handler the page stays as it is (no error page); the
      // dialog offers the same link as a plain link for a second try
      const f = document.createElement('iframe');
      f.style.display = 'none';
      f.src = href;
      document.body.appendChild(f);
      setTimeout(() => f.remove(), 10000);
    }
    kicadDlg = { url, variant, readonly, link: https ? href : '' };
    kicadLinkOpen = true;
  }
  // a released version (row of the revisions tab): its read-only snapshot, as the
  // header's "Version" choice opened it before. Locally the snapshot folder itself,
  // on a server the WebDAV address of its project file
  async function openVersionKicad(vid) {
    try {
      const { path } = await api.post(`/projects/${sel}/revisions/${vid}/snapshot`);
      if (app.info?.local) {
        const r = await api.post('/open-kicad', { path });
        return toast(t('projects.kicad_opened', { file: r.opened }));
      }
      const r = await api.get(`/files/dav${qs({ path })}`);
      if (!r.project) return fail(new Error(t('branches.no_dav')));
      const url = `${location.origin}${r.project}`;
      handLink({ url, variant: '', readonly: true, href: kicadLinkHref(url, true, 'main', false) });
    } catch (e) { fail(e); }
  }
  // what the revisions tab offers per line: the button (as the project header had
  // it: a variant only through elager-cli), a read-only copy (server with project
  // repositories) and the lock of the line
  const lockOf = (l) => (sameLine(l, 'main') ? folderLock : ((d?.variant_locks ?? []).find((x) => sameLine(x.variant, l)) ?? null));
  const kicad = {
    available: (l) => !!kicadPath && (app.info?.local ? sameLine(l, 'main') : !!kicadDav && (sameLine(l, 'main') || !!gitProject)),
    readonly: () => !!(gitProject && kicadDav && !app.info?.local),
    lock: lockOf,
    open: openKicad,
    versionAvailable: () => !!kicadPath && (!!app.info?.local || !!app.info?.files_enabled),
    openVersion: openVersionKicad,
  };
  async function saveProject(v) {
    try {
      if (projId) {
        await api.put(`/projects/${projId}`, v);
        // the dialog carried the header edits: they are saved (or replaced) now
        if (projId === formFor) discardHead();
      }
      else {
        const r = await api.post('/projects', v);
        go('projects', r.id);
        // the project is there; a default folder or mail switch that could not be set up is a note from the server
        if (r.hinweis) toast(r.hinweis, 'warn', 8000);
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
    const url = isMainLine ? `/positions/${p.id}` : `/projects/${sel}/variants/${encodeURIComponent(line)}/positions/${p.id}`;
    try { await api.del(url); toast(t('common.deleted')); bomChanged(); } catch (e) { fail(e); }
  }
  // a variant's own bill of materials (the main line's is d.positionen)
  let linePos = $state([]);
  let linePosFor = $state('');
  let linePosReload = $state(0);
  $effect(() => {
    const id = sel, l = line, main = isMainLine;
    linePosReload;
    if (!id || main) { linePos = []; linePosFor = ''; return; }
    let cancelled = false;
    api.get(`/projects/${id}/variants/${encodeURIComponent(l)}/positions`)
      .then((r) => { if (!cancelled) { linePos = r; linePosFor = `${id}/${l}`; } })
      .catch(() => { if (!cancelled) { linePos = []; linePosFor = `${id}/${l}`; } });
    return () => { cancelled = true; };
  });
  // another line: the check of the former line no longer applies
  $effect(() => { line; untrack(() => { avail = null; }); });
  const bomRows = $derived(isMainLine ? (d?.positionen ?? []) : linePosFor === `${sel}/${line}` ? linePos : []);
  // after an import, a link or a deletion: the BOM of the line shown again
  function bomChanged() { if (isMainLine) loadDetail(); else linePosReload++; avail = null; }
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
  // "Ergebnis" (revenue less expense from the journal) only with the bookkeeping right
  const tabs = $derived(['bom', 'sum', 'revisions', 'orders', 'mails', 'wiki', 'docs', 'pictures', 'board3d', 'gerber', 'folder', ...(can('einstellungen') ? ['abs', 'result'] : [])]);
  // frozen as a version: project and BOM cannot change (EleLa)
  const locked = $derived(!!d?.frozen);
  // the BOM of the line shown: the main line's with the project, a variant's with its own release
  const bomLocked = $derived(isMainLine ? locked : !!lineInfo?.frozen);
  // the project's own text fields are edited right in the header, like the part window:
  // text until hovered, a field when focused; Save/Discard appear once changed.
  // Everything else (parent, customer, due date, folder) stays in the "Edit" dialog.
  const HEAD_KEYS = ['bezeichnung', 'info', 'beschreibung', 'auftrag'];
  const HEAD_TRIM = ['bezeichnung', 'info', 'auftrag'];
  const uid = $props.id();
  const headFormId = `${uid}-head`;
  let form = $state({});
  let base = $state.raw({});
  let formFor = $state(null); // the project the form shows
  $effect.pre(() => {
    if (!d) return;
    const p = d.projekt;
    untrack(() => {
      const fresh = pickFields(p, HEAD_KEYS);
      form = reloadForm(form, base, fresh, HEAD_KEYS, formFor === p.id);
      base = fresh;
      formFor = p.id;
    });
  });
  const headChanges = $derived(d && formFor === d.projekt.id ? fieldChanges(form, base, HEAD_KEYS, HEAD_TRIM) : {});
  // editable only once the shown data belongs to the selected project, and not when frozen
  const headEditable = $derived(!!d && !locked && sel === d.projekt.id && formFor === d.projekt.id);
  const headDirty = $derived(headEditable && Object.keys(headChanges).length > 0);
  // the name must not be empty (EleLa: Bezeichnung NOT NULL; the server refuses it too)
  const nameBlank = $derived(headDirty && !String(form.bezeichnung ?? '').trim());
  // frozen meanwhile (revision released): the unsaved header edits cannot be saved any more
  $effect(() => { if (locked) untrack(() => { if (formFor !== null) discardHead(); }); });
  let savingHead = $state(false);
  async function saveHead(e) {
    e?.preventDefault();
    if (!headDirty || savingHead) return;
    if (nameBlank) return fail(t('projects.name_required'));
    const pid = formFor;
    const changes = headChanges;
    savingHead = true;
    try {
      await api.put(`/projects/${pid}`, changes);
      // what was sent counts as saved; the reload brings the stored values
      if (formFor === pid) base = { ...base, ...changes };
      toast(t('common.saved'));
    } catch (err) { fail(err); } finally { savingHead = false; refresh(); }
  }
  function discardHead() { form = { ...base }; }
  // Enter in a one-line field saves (the browser checks the required name first)
  function enterSaves(e) {
    if (e.key !== 'Enter' || e.isComposing) return;
    e.preventDefault();
    e.currentTarget.form?.requestSubmit();
  }
  // leaving the project with unsaved header fields asks first; the same project passes
  function guardHead(retry) {
    const [view, id] = location.hash.replace(/^#\/?/, '').split('?')[0].split('/').filter(Boolean);
    if (view === 'projects' && id !== undefined && Number(id) === formFor) return true;
    return leaveGuard(t('projects.leave_q', { name: base.bezeichnung ?? '' }), discardHead)(retry);
  }
  $effect(() => {
    if (!headDirty) return;
    const h = (ev) => { ev.preventDefault(); ev.returnValue = ''; };
    window.addEventListener('beforeunload', h);
    const unguard = setLeaveGuard(guardHead);
    return () => { window.removeEventListener('beforeunload', h); unguard(); };
  });
  // the description grows with its text (one line when empty); field-sizing where supported,
  // else measured again on every change of text or width (as in the part window)
  let descEl = $state();
  const fitDesc = () => {
    if (!descEl) return;
    descEl.style.height = 'auto';
    descEl.style.height = `${descEl.scrollHeight + 2}px`;
  };
  $effect(() => {
    form.beschreibung;
    if (descEl && !CSS.supports?.('field-sizing', 'content')) fitDesc();
  });
  $effect(() => {
    if (!descEl || CSS.supports?.('field-sizing', 'content') || typeof ResizeObserver === 'undefined') return;
    let w = descEl.clientWidth;
    // only a change of width re-wraps the text (own height changes would loop)
    const ro = new ResizeObserver(() => { if (descEl && descEl.clientWidth !== w) { w = descEl.clientWidth; fitDesc(); } });
    ro.observe(descEl);
    return () => ro.disconnect();
  });
  // the folder lock (taken by KiCad lock files ~*.lck over WebDAV): the holder or an administrator lifts it
  const folderLock = $derived(d?.lock ?? null);
  // the lock of the chosen variant line (elager-cli checkout of its branch)
  const variantLock = $derived(isMainLine ? null : ((d?.variant_locks ?? []).find((l) => sameLine(l.variant, line)) ?? null));
  const mayUnlockVariant = $derived(!!variantLock && (can('benutzer') || (loginName() ?? '').toLowerCase() === variantLock.user.toLowerCase()));
  async function releaseVariantLock() {
    const l = variantLock;
    if (!l) return;
    if (!(await ask({ title: t('projects.lock_release'), text: t('projects.lock_release_q', { user: l.user, name: `${l.name} (${l.variant})` }), ok: t('projects.lock_release'), danger: true }))) return;
    try { await api.del(`/folder-lock${qs({ project: sel, variant: l.variant })}`); toast(t('projects.lock_released')); loadDetail(); } catch (e) { fail(e); }
  }
  const mayUnlock = $derived(!!folderLock && (can('benutzer') || (loginName() ?? '').toLowerCase() === folderLock.user.toLowerCase()));
  async function releaseLock() {
    const l = folderLock;
    if (!l) return;
    if (!(await ask({ title: t('projects.lock_release'), text: t('projects.lock_release_q', { user: l.user, name: l.name }), ok: t('projects.lock_release'), danger: true }))) return;
    // by WebDAV path, or by project when the folder is not reachable over WebDAV (ProjektRoot only)
    const where = l.path ? { path: l.path } : { project: sel };
    try { await api.del(`/folder-lock${qs(where)}`); toast(t('projects.lock_released')); loadDetail(); } catch (e) { fail(e); }
  }
  // storage location: Projektkiste (with compartment) and Bestückerkiste, own or
  // inherited from a parent; changed in its own dialog (also when frozen: organisation)
  const loc = $derived(d?.lagerort ?? null);
  const boxOpts = $derived(opts(lookups.boxes));
  const locFields = $derived([
    { key: 'kiste_id', label: t('location.project_box'), type: 'select', options: boxOpts, numeric: true, wide: true, hint: t('location.project_box_hint') },
    { key: 'kiste_fach', label: t('storage.compartment'), max: 40, hint: t('location.fach_hint') },
    { key: 'bkiste_id', label: t('location.kitting_box'), type: 'select', options: boxOpts, numeric: true, wide: true,
      hint: loc?.bestueckerkiste.eigen?.status != null ? `${t('location.kitting_hint')} ${t('location.status_ro', { n: loc.bestueckerkiste.eigen.status })}` : t('location.kitting_hint') },
  ]);
  const locValues = $derived({
    // an id: only changed fields are sent
    id: sel,
    kiste_id: loc?.projektkiste.eigen?.kiste_id ?? null,
    kiste_fach: loc?.projektkiste.eigen?.fach ?? '',
    bkiste_id: loc?.bestueckerkiste.eigen?.kiste_id ?? null,
  });
  function editLocation() { if (!lookups.loaded) loadLookups().catch(() => {}); locOpen = true; }
  async function saveLocation(v) {
    // a cleared box goes as null; an emptied compartment too
    if ('kiste_fach' in v) v.kiste_fach = String(v.kiste_fach ?? '').trim() || null;
    try { await api.put(`/projects/${sel}`, v); toast(t('common.saved')); loadDetail(); } catch (e) { fail(e); throw e; }
  }
  const labelLocation = $derived(loc?.projektkiste.wirksam ? t('location.label', { text: loc.projektkiste.wirksam.text }) : '');
  const count = (k) => (k === 'bom' ? bomRows.length : k === 'docs' ? d?.dokumente.length : k === 'pictures' ? fotos.length : 0);
  const short = $derived(avail ? avail.lines.filter((l) => l.missing > 0).length : 0);
</script>

<div class="layout" class:has-detail={sel}>
  <aside class="list">
    <div class="tools">
      <input type="search" class="grow" bind:value={q} oninput={onQ} placeholder={t('common.filter')} aria-label={t('common.filter')} />
      <button class="btn" onclick={() => newProject()}>{t('projects.new')}</button>
      <button class="btn quiet" onclick={() => (trashOpen = true)} title={t('projects.trash_hint')}>{t('projects.trash')}</button>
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
        <!-- main picture (projekt.Foto_ID) like the part window; nothing shown without one -->
        <Photo id={[d.projekt.foto_id, ...fotos.map((f) => f.id)]} size={88} preview={380} alt={d.projekt.bezeichnung} />
        <div class="grow">
          {#if d.pfad.length}<nav class="crumbs small" aria-label={t('projects.parent')}>{#each d.pfad as a (a.id)}<a href={`#/projects/${a.id}`}>{a.bezeichnung}</a> › {/each}</nav>{/if}
          {#if d.projekt.kunde}<p class="muted small">{d.projekt.kunde}</p>{/if}
          {#if headEditable}
            <form id={headFormId} class="edit" onsubmit={saveHead}>
              <h1 class="sr-only">{d.projekt.bezeichnung}</h1>
              <input id={`${uid}-name`} class="name" type="text" bind:value={form.bezeichnung} required spellcheck="false" aria-label={t('common.name')} placeholder={t('common.name')} title={t('projects.inline_hint')} maxlength="100" aria-invalid={nameBlank} onkeydown={enterSaves} />
              {#if nameBlank}<p class="err small" role="alert">{t('projects.name_required')}</p>{/if}
              <input id={`${uid}-info`} class="info" type="text" bind:value={form.info} aria-label={t('common.info')} placeholder={t('common.info')} maxlength="255" onkeydown={enterSaves} />
              <textarea id={`${uid}-desc`} class="desc" rows="1" bind:this={descEl} bind:value={form.beschreibung} aria-label={t('common.description')} placeholder={t('common.description')}></textarea>
              <input id={`${uid}-auftrag`} class="auftrag small" type="text" bind:value={form.auftrag} aria-label={t('orders.order_no')} placeholder={t('orders.order_no')} maxlength="50" onkeydown={enterSaves} />
            </form>
          {:else}
            <!-- frozen revision (or the next project still loading): plain text, not editable -->
            <h1>{d.projekt.bezeichnung}</h1>
            {#if d.projekt.info}<p class="info">{d.projekt.info}</p>{/if}
            {#if d.projekt.beschreibung}<p class="desc">{d.projekt.beschreibung}</p>{/if}
            {#if d.projekt.auftrag}<p class="muted small">{t('orders.order_no')}: {d.projekt.auftrag}</p>{/if}
          {/if}
          {#if loc}
            <p class="loc small">
              <span>{t('location.project_box')}:
                {#if loc.projektkiste.wirksam}<a href={`#/storage/${loc.projektkiste.wirksam.kiste_id}`} class:inherited={!!loc.projektkiste.ueber}>{loc.projektkiste.wirksam.text}</a>{#if loc.projektkiste.ueber} <span class="muted">{t('location.via', { name: loc.projektkiste.ueber.bezeichnung })}</span>{/if}
                {:else}<span class="muted">{t('location.none')}</span>{/if}
              </span>
              <span>{t('location.kitting_box')}:
                {#if loc.bestueckerkiste.wirksam}<a href={`#/storage/${loc.bestueckerkiste.wirksam.kiste_id}`} class:inherited={!!loc.bestueckerkiste.ueber}>{loc.bestueckerkiste.wirksam.text}</a>{#if loc.bestueckerkiste.wirksam.status != null} <span class="muted" title={t('location.status_hint')}>({t('location.status', { n: loc.bestueckerkiste.wirksam.status })})</span>{/if}{#if loc.bestueckerkiste.ueber} <span class="muted">{t('location.via', { name: loc.bestueckerkiste.ueber.bezeichnung })}</span>{/if}
                {:else}<span class="muted">{t('location.none')}</span>{/if}
              </span>
              {#if can('projekte') && !app.info?.readonly}<button class="btn small quiet" onclick={editLocation}>{t('location.edit')}</button>{/if}
            </p>
          {/if}
          {#if d.frozen}<p class="frozen small">{t('revisions.frozen', { v: d.frozen.label })}{#if d.frozen.cancelled} <span class="bad">({t('revisions.cancelled_mark')})</span>{/if}</p>{/if}
          {#if folderLock}
            <p class="frozen small folderlock" title={folderLock.path ?? ''}>
              🔒 {t('projects.locked_by', { user: folderLock.user, since: dateTime(folderLock.since) })}{#if folderLock.workstation} {t('projects.locked_at', { workstation: folderLock.workstation })}{/if}
              {#if mayUnlock}<button class="btn small quiet" onclick={releaseLock}>{t('projects.lock_release')}</button>{/if}
            </p>
          {/if}
          {#if variantLock}
            <p class="frozen small folderlock">
              🔒 {t('variants.locked_by', { variant: variantLock.variant, user: variantLock.user, since: dateTime(variantLock.since) })}{#if variantLock.workstation} {t('projects.locked_at', { workstation: variantLock.workstation })}{/if}
              {#if mayUnlockVariant}<button class="btn small quiet" onclick={releaseVariantLock}>{t('projects.lock_release')}</button>{/if}
            </p>
          {/if}
        </div>
        {#if headDirty}
          <button class="btn primary" type="submit" form={headFormId} disabled={savingHead || nameBlank}>{t('common.save')}</button>
          <button class="btn" type="button" onclick={discardHead}>{t('common.discard')}</button>
        {/if}
        <StaleHint {stale} onreload={reloadDetail} />
        {#if lineTagged.length}
          <label class="row small vsel">{t('revisions.version')}
            <select value={ver} onchange={(e) => pickVersion(e.currentTarget.value === '' ? '' : Number(e.currentTarget.value))} disabled={verBusy}>
              <option value="">{t('revisions.working_copy')}</option>
              {#each lineTagged as v (v.row.id)}<option value={v.row.id}>{v.label} · {v.tag}</option>{/each}
            </select>
          </label>
        {/if}
        {#if lines.length > 1}
          <label class="row small vsel" title={t('variants.line_hint')}>{t('variants.line')}
            <select bind:value={line}>
              {#each lines as l (l.name)}<option value={l.main ? 'main' : l.name}>{lineTitle(l)}</option>{/each}
            </select>
          </label>
        {/if}
        <!-- "In KiCad öffnen" sits per line (branch) in the revisions tab -->
        <button class="btn" onclick={() => (printOpen = true)}>{t('print.label')}</button>
        <button class="btn" onclick={() => (moveOpen = true)}>{t('projects.move')}</button>
        <button class="btn" onclick={() => newProject(sel)}>{t('projects.new_sub')}</button>
        <button class="btn" onclick={editProject} disabled={locked} title={locked ? t('revisions.locked') : ''}>{t('common.edit')}</button>
        {#if locked && mayTrash && !d.projekt.id_id_version}<button class="btn" onclick={() => (renameOpen = true)} title={t('projects.rename_title')}>{t('projects.rename')}</button>{/if}
        {#if mayTrash && !d.projekt.id_id_version}
          <button class="btn danger" onclick={() => (deleteOpen = true)} disabled={!!folderLock || d.kinder.length > 0}
            title={folderLock ? t('projects.delete_locked') : d.kinder.length ? t('projects.delete_children') : t('projects.delete_hint')}>{t('projects.delete')}</button>
        {/if}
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
          {#if isMainLine && can('bestand') && !app.info?.readonly}
            <button class="btn" onclick={() => (kitOpen = true)} disabled={!loc?.bestueckerkiste.wirksam} title={loc?.bestueckerkiste.wirksam ? t('kit.hint') : t('kit.no_box')}>{t('kit.action')}</button>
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
        <h2 class="grow">{t('projects.bom')} <span class="muted small">{bomRows.length}</span>{#if !isMainLine} <span class="muted small">· {t('variants.bom_of', { line })}</span>{/if}</h2>
        <button class="btn" onclick={() => (importOpen = true)} disabled={bomLocked}>{t('projects.import_bom')}</button>
        {#if isMainLine}<button class="btn" onclick={newPos} disabled={locked}>{t('projects.new_position')}</button>{/if}
      </div>
      {#if !isMainLine}<p class="muted small">{bomLocked ? t('variants.bom_frozen', { line }) : t('variants.bom_hint', { line })}</p>{/if}
      {#if bomRows.length}
        <table class="data">
          <thead><tr><th>{t('projects.designator')}</th><th>{t('projects.value')}</th><th>{t('projects.package')}</th><th>{t('projects.part')}</th><th class="num">{t('common.quantity')}</th><th class="num">{t('projects.available')}</th><th></th></tr></thead>
          <tbody>
            {#each bomRows as p (p.id)}
              <tr class:unlinked={!p.bauteilvariante_id}>
                <td class="mono">{p.symbol ?? ''}</td>
                <td>{p.wert ?? p.bezeichnung ?? ''}</td>
                <td class="muted">{p.gehause ?? ''}</td>
                <td><div class="withpic"><Photo id={pic(p)} alt={p.bauteil ?? p.wert} /><span>{#if p.bauteil_id}<a href={`#/parts/${p.bauteil_id}`} onclick={partClick(p.bauteil_id, loadDetail)}>{p.bauteil}</a> <span class="muted">{p.variante ?? ''} {p.v_gehause ?? ''}</span>{:else}<span class="muted">—</span>{/if}{#if !p.bauteilvariante_id && !bomLocked} <button class="btn small quiet" onclick={() => assignPos(p)}>{t('assign.action')}</button>{/if}</span></div></td>
                <td class="num mono">{qty(p.menge)}</td>
                <td class="num mono" class:miss={p.bauteilvariante_id && (p.verfuegbar ?? 0) < (p.menge ?? 0) * boards}>{p.bauteilvariante_id ? qty(p.verfuegbar) : ''}</td>
                <td class="num rowbtns">
                  {#if !bomLocked}
                  {#if p.bauteilvariante_id}<button class="btn small quiet" onclick={() => assignPos(p)}>{t('assign.change')}</button>{/if}
                  {#if isMainLine}<button class="btn small quiet" onclick={() => editPos(p)}>{t('common.edit')}</button>{/if}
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
        {#key line}<SumBom projectId={sel} {boards} name={d.projekt.bezeichnung} locked={bomLocked} line={isMainLine ? 'main' : line} onassigned={bomChanged} />{/key}

      {:else if tab === 'revisions'}
        <Revisions projectId={sel} name={d.projekt.bezeichnung} bind:line onchange={refresh} {kicad} />

      {:else if tab === 'orders'}
        {#key sel}<ProjectOrders projectId={sel} />{/key}

      {:else if tab === 'abs'}
        {#key sel}<ProjectAbs projectId={sel} />{/key}

      {:else if tab === 'result'}
        {#key sel}<ProjectResult projectId={sel} />{/key}

      {:else if tab === 'mails'}
        {#key sel}<ProjectMails projectId={sel} writable={can('projekte') && !app.info?.readonly} />{/key}

      {:else if tab === 'wiki'}
        <ProjectWiki projectId={sel} version={ver} page={route.query.wiki ?? ''} onchange={refresh} />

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
        {#if ver}<p class="verbanner small">{verBusy ? t('revisions.preparing') : t('revisions.viewing', { v: tagged.find((x) => x.row.id === ver)?.tag ?? '' })}</p>
        {:else if !isMainLine && d.projekt.handbuch}<p class="verbanner small">{lineErr && !lineBusy ? lineErr : lineBusy || !linePath ? t('revisions.preparing') : t('variants.viewing', { line, commit: (lineSnap?.commit ?? '').slice(0, 7) })}</p>{/if}
        {#if tab === 'folder' && !ver && isMainLine}<ProjectZipUpload projectId={sel} hasFolder={zipHasFolder(d)} suggest={folderSuggestion(d)} {locked} onstored={refresh} />{/if}
        {#if !viewPath}
          {#if !ver && (isMainLine || !d.projekt.handbuch)}<p class="empty">{t('files.no_folder')}</p>{/if}
        {:else if tab === 'board3d'}
          {#key viewPath}<Board3D path={viewPath} projectId={ver ? null : sel} projectName={d.projekt.bezeichnung} onphoto={loadDetail} />{/key}
        {:else if tab === 'gerber'}
          {#key viewPath}<GerberView path={viewPath} projectId={sel} version={ver} {line} onregenerated={() => { if (!isMainLine) lineReload++; }} />{/key}
        {:else}
          <p class="muted small mono">{viewPath}</p>
          {#if !ver && isMainLine}<DavAddress path={viewPath} />{:else if !ver && lineSnap?.dav}<DavAddress path={viewPath} fixed={lineSnap.dav} />{/if}
          {#key viewPath}<FileBrowser root={viewPath} />{/key}
        {/if}
      {/if}
    {/if}
  </section>
</div>

<!-- the link of the line or version opened (kicadDlg) -->
<KicadLinkDialog bind:open={kicadLinkOpen} url={kicadDlg.url} variant={kicadDlg.variant} readonly={kicadDlg.readonly} link={kicadDlg.link} />
{#if d}<LabelPrint bind:open={printOpen} kind="projekt" owner={{ tabelle: 'projekt', id: d.projekt.id }}
  defaults={{ name: d.projekt.bezeichnung, subtitle: (d.projekt.beschreibung ?? '').split('\n')[0].slice(0, 60), version: d.frozen?.label ?? tagged[0]?.label ?? '', lagerort: labelLocation,
    // the QR code EL-P<project> opens the project when scanned (an older version row: its project)
    code: `EL-P${d.projekt.id_id_version || d.projekt.id}` }} />{/if}
{#snippet zipField()}
  <label class="zipfield small">{t('projectzip.new_field')}
    <input type="file" accept=".zip,application/zip" disabled={!!zipBlocked()} onchange={(e) => (newZip = e.currentTarget.files?.[0] ?? null)} />
    <span class="muted">{zipBlocked() ?? t('projectzip.new_hint')}</span>
  </label>
{/snippet}
<FormDialog bind:open={projOpen} title={projId ? t('common.edit') : t('projects.new')} fields={projFields} values={projValues} onsave={saveProject} extra={projId ? null : zipField} />
<FormDialog bind:open={renameOpen} title={t('projects.rename')} fields={renameFields} values={renameValues} onsave={renameProject} saveLabel={t('projects.rename')} />
<FormDialog bind:open={moveOpen} title={t('projects.move')} fields={moveFields} values={{ id_id: d?.projekt.id_id ?? null }} onsave={moveProject} saveLabel={t('projects.move')} />
<PartAssign bind:open={assignOpen} projectId={sel} target={assignTarget} line={isMainLine ? 'main' : line} onassigned={bomChanged} />
<FormDialog bind:open={posOpen} title={posId ? t('common.edit') : t('projects.new_position')} fields={posFields} values={posValues} onsave={savePos} />
<FormDialog bind:open={docOpen} title={docId ? t('common.edit') : t('docs.new')} fields={docFields} values={docValues} onsave={saveDoc} ondelete={docId ? deleteDoc : null} />
<ProjectDelete bind:open={deleteOpen} project={d?.projekt} ondeleted={deleted} />
<FormDialog bind:open={locOpen} title={t('location.title')} fields={locFields} values={locValues} onsave={saveLocation} />
<ProjectKit bind:open={kitOpen} projectId={sel} {boards} ondone={() => { loadDetail(); avail = null; }} />
<ProjectTrash bind:open={trashOpen} writable={mayTrash} onrestored={(id) => { loadList(); go('projects', id); }} />
<BomImport bind:open={importOpen} projectId={sel} folder={isMainLine ? d?.projekt.handbuch : linePath} line={isMainLine ? 'main' : line} ondone={bomChanged} />

<style>
  .layout { display: grid; grid-template-columns: 300px 1fr; height: 100%; min-height: 0; }
  .list { display: grid; grid-template-rows: auto 1fr; grid-template-columns: minmax(0, 1fr); min-height: 0; min-width: 0; overflow: hidden; border-right: 1px solid var(--line); background: var(--silk); }
  .tools { display: flex; flex-wrap: wrap; gap: var(--s2); padding: var(--s3); border-bottom: 1px solid var(--line); }
  /* the filter gets its own full-width row; the buttons sit below it */
  .tools > input[type=search] { flex: 1 0 100%; min-width: 0; }
  .node { display: flex; align-items: stretch; padding-left: calc(var(--depth) * 14px); border-bottom: 1px solid var(--line); }
  .tog { flex: 0 0 22px; border: 0; background: none; cursor: pointer; color: var(--ink-3); padding: 0; }
  .crumbs a { color: var(--ink-2); }
  .loc { display: flex; flex-wrap: wrap; gap: var(--s1) var(--s4); align-items: baseline; margin: var(--s1) 0 0; }
  .loc a.inherited { color: var(--ink-3); }
  .subs ul { margin: 0; padding-left: 1.2em; display: grid; gap: 2px; }
  .prow { display: grid; flex: 1; min-width: 0; width: 100%; text-align: left; border: 0; background: none; padding: var(--s2) var(--s3); cursor: pointer; border-left: 3px solid transparent; overflow-wrap: anywhere; }
  .prow:hover { background: #eef2f0; }
  .prow.sel { background: var(--copper-tint); border-left-color: var(--copper); }
  .detail { padding: var(--s5); display: grid; gap: var(--s4); align-content: start; }
  .head { display: flex; gap: var(--s3); align-items: flex-start; }
  .desc { color: var(--ink-2); white-space: pre-line; max-width: 70ch; }
  .info { font-weight: 700; color: var(--ink-2); }
  /* inline editing like the part window: text until hovered, a field when focused */
  .edit { display: grid; gap: 4px; max-width: 80ch; min-width: 0; }
  .edit input, .edit textarea { border: 1px solid transparent; background: transparent; border-radius: var(--r-s); padding: 2px var(--s2); margin-left: calc(-1 * var(--s2)); font: inherit; color: inherit; min-width: 0; }
  .edit input:hover, .edit textarea:hover { border-color: var(--line-2); background: var(--silk); }
  .edit input:focus, .edit textarea:focus { border-color: var(--copper); background: #fff; outline: none; }
  .edit .name { font-size: 1.6rem; font-weight: 700; }
  .edit .info { font-weight: 700; color: var(--ink-2); }
  .edit .desc { resize: none; field-sizing: content; min-height: calc(1lh + 6px); overflow: hidden; color: var(--ink); white-space: pre-wrap; max-width: none; }
  .edit .err { margin: 0; color: var(--red); }
  .edit .auftrag { font-size: 0.86rem; color: var(--ink-2); }
  .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; border: 0; }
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
  .frozen .bad { color: var(--red); }
  .folderlock { display: flex; align-items: center; gap: var(--s2); width: fit-content; }
  .lock { font-weight: 400; font-size: 0.85em; }
  .vsel { gap: var(--s2); align-self: center; }
  .zipfield { display: grid; gap: 2px; margin-top: var(--s3); color: var(--ink-2); }
  .verbanner { padding: var(--s2) var(--s3); border-left: 3px solid var(--copper); background: var(--copper-tint); }
  @media (max-width: 900px) {
    .layout { grid-template-columns: 1fr; }
    .layout.has-detail .list { display: none; }
    .layout:not(.has-detail) .detail { display: none; }
    /* narrow: picture and title stay side by side, the buttons wrap below */
    .head { flex-wrap: wrap; }
    .head > .grow { min-width: min(100%, 14rem); }
  }
</style>
