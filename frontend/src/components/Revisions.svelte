<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Revisions of a project: EleLa versions (projektversion), each tagged
  // v<Version>-<Revision> in the git repository of the project folder.
  // Variants (lines beside main) are branches variante/<Name>; their versions are
  // tagged v<Version>-<Name>-<Revision> and released/frozen per line. `line` is the
  // line the toolbar acts on (chosen in the project header or by a line's title).
  // The revisions of all lines form one list, newest first, with a branch graph on
  // the left (lib/branchgraph.js): a lane per line, its head row on top with the
  // line's own actions (In KiCad öffnen, Neue Revision beginnen), a fork from the
  // revision a variant was branched from; every revision can start a new branch.
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { can } from '../lib/auth.svelte.js';
  import { date, dateTime, qty } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import FormDialog from './FormDialog.svelte';
  import Modal from './Modal.svelte';
  import Firmware from './Firmware.svelte';
  import ReleaseFiles from './ReleaseFiles.svelte';
  import { checkFiles, uploadFiles } from '../lib/releasefiles.js';
  import { revView, setShowCancelled } from '../lib/revisionview.svelte.js';
  import { branchGraph } from '../lib/branchgraph.js';

  // kicad: from the project view, per line { available(l), readonly(), lock(l), open(l, readonly) }
  // and per released revision { versionAvailable(), openVersion(id) } (read-only snapshot)
  let { projectId, name = '', line = $bindable('main'), onchange = () => {}, kicad = null } = $props();
  let ov = $state(null);
  let busy = $state(false);
  let relOpen = $state(false);
  let relValues = $state({});
  let relError = $state(null);
  let bom = $state(null);
  let bomOpen = $state(false);

  // answers for a project that is no longer shown are dropped
  let seq = 0;
  async function load() {
    const n = ++seq, id = projectId;
    try { const r = await api.get(`/projects/${id}/revisions`); if (n === seq) { ov = r; loadFailed = false; } } catch (e) { if (n === seq) { loadFailed = true; fail(e); } }
  }
  // the overview could not be read: the main line still opens in KiCad
  let loadFailed = $state(false);
  $effect(() => { projectId; ov = null; loadFailed = false; load(); loadFiles(); });
  // changing branches, display names and frozen states needs the right "projekte"
  const mayWrite = $derived(can('projekte'));

  // files attached to the releases (hardware and firmware) of the project
  let relfiles = $state(null);
  let relfilesError = $state(null);
  // upload after "Revision freigeben": progress 0..1, null when none runs
  let relUp = $state(null);
  let fseq = 0;
  async function loadFiles() {
    const n = ++fseq, id = projectId;
    try { const r = await api.get(`/projects/${id}/release-files`); if (n === fseq) { relfiles = r; relfilesError = null; } }
    catch (e) { if (n === fseq) { relfiles = null; relfilesError = e.message; } }
  }
  // files chosen in the release dialog, attached once the revision exists
  let relPick = $state([]);
  const pickNames = $derived(relPick.map((f) => f.name).join(', '));

  const repo = $derived(ov?.repo);
  // lines: main first, then the variants (older version rows have none)
  const same = (a, b) => (a || 'main').toLowerCase() === (b || 'main').toLowerCase();
  const lines = $derived(ov?.lines ?? []);
  const cur = $derived(lines.find((l) => same(l.main ? 'main' : l.name, line)) ?? lines[0] ?? null);
  const isMain = $derived(!cur || cur.main);
  const curName = $derived(isMain ? 'main' : cur.name);
  const frozenNow = $derived(isMain ? ov?.frozen : cur?.frozen);
  const lineTitle = (l) => (l.main ? (l.display_name ? `${t('variants.main')} – ${l.display_name}` : t('variants.main')) : l.display_name ? `${l.name} – ${l.display_name}` : l.name);
  // cancelled revisions (status 4) stay in database and git, hidden unless shown
  const cancelledCount = $derived((ov?.versions ?? []).filter((v) => v.cancelled).length);
  const shown = $derived((ov?.versions ?? []).filter((v) => !v.cancelled || revView.showCancelled));
  // all lines in one list with the branch graph (head rows first, then the revisions, newest first)
  // without lines (an older version row, no repository) one head row for the main
  // line all the same: "In KiCad öffnen" stays reachable
  const graphLines = $derived(lines.length ? lines : [{ name: 'main', main: true, branch: repo?.branch ?? 'main', head: repo?.head ?? null, frozen: ov?.frozen ?? null, pseudo: true }]);
  const graph = $derived(branchGraph(graphLines, shown, ov?.versions ?? []));
  const LANE = 14, DOT_Y = 17;
  const laneX = (k) => 8 + k * LANE;
  const LANE_COLORS = ['var(--copper)', 'var(--mask)', 'var(--green)', 'var(--amber)', 'var(--red)', 'var(--ink-2)'];
  const laneColor = (k) => LANE_COLORS[k % LANE_COLORS.length];
  const lineFrozen = (l) => l?.frozen ?? (l?.main ? ov?.frozen : null) ?? null;
  const statusOpts = $derived((ov?.status_codes ?? []).map((c) => ({ value: c.code, label: `${c.kurz} – ${c.text}` })));
  const statusText = (s) => ov?.status_codes.find((c) => c.code === s)?.text ?? '';
  // next revision letter after the newest version
  function suggest() {
    const last = (ov?.versions ?? []).find((v) => same(v.line, curName))?.row;
    if (!last) return { version: '1.0', revision: 'A' };
    const r = last.revision ?? '';
    const next = /^[A-Y]$/.test(r) ? String.fromCharCode(r.charCodeAt(0) + 1) : /^\d+$/.test(r) ? String(Number(r) + 1) : '';
    return { version: last.version ?? '', revision: next };
  }
  const relFields = $derived([
    { key: 'version', label: t('revisions.version'), required: true, max: 30 },
    { key: 'revision', label: t('revisions.revision'), required: true, max: 30, hint: t('revisions.tag_hint') },
    { key: 'bezeichnung', label: t('common.name'), wide: true, max: 100 },
    { key: 'status', label: t('common.status'), type: 'select', options: statusOpts, numeric: true },
    { key: 'beschreibung', label: t('common.description'), type: 'textarea' },
  ]);
  // a folder without usable repository: freezing without tag stays possible (EleLa way)
  const noTag = $derived(!!ov?.folder && (!!ov?.repo_error || !ov?.repo?.repo));
  let withoutTag = $state(false);
  function openRelease(without = false) {
    relError = null;
    withoutTag = without;
    relValues = { ...suggest(), status: 2 };
    relPick = [];
    relOpen = true;
  }
  async function release(v) {
    relError = null;
    const pick = relPick;
    const bad = checkFiles(pick, [], relfiles);
    if (bad) { relError = bad; throw new Error(bad); }
    let r;
    try {
      r = await api.post(`/projects/${projectId}/revisions`, { ...relValues, ...v, ohne_tag: withoutTag && isMain, ...(isMain ? {} : { variante: curName }) });
    } catch (e) { relError = e.message; throw e; }
    // the revision exists from here on: nothing below may let "save" release it a second time
    toast(r.tag ? t('revisions.released_tag', { tag: r.tag }) : t('revisions.released'));
    if (pick.length) {
      relUp = 0;
      try { await uploadFiles(projectId, 'hw', r.version_id, pick, { onProgress: (p) => (relUp = p) }); toast(t('relfiles.uploaded', { n: pick.length })); }
      catch (e) { fail(new Error(t('relfiles.upload_after_failed', { error: e.message }))); }
      finally { relUp = null; }
    }
    try { await load(); await loadFiles(); onchange(); } catch (e) { fail(e); }
  }
  // "Neue Revision beginnen" for line `l` (toolbar: the chosen line; head row: that line)
  async function unfreeze(l = cur) {
    const f = l === cur ? frozenNow : lineFrozen(l);
    if (!f) return;
    const main = !l || l.main;
    if (!(await ask({ title: t('revisions.unfreeze'), text: main ? t('revisions.unfreeze_confirm', { v: f.label }) : t('branches.unfreeze_confirm', { v: f.label, branch: l.branch }), ok: t('revisions.unfreeze') }))) return;
    busy = true;
    try { await api.post(`/projects/${projectId}/revisions/unfreeze${qs({ variant: main ? null : l.name })}`); toast(t('revisions.unfrozen')); await load(); onchange(); }
    catch (e) { fail(e); } finally { busy = false; }
  }
  async function initRepo() {
    if (!(await ask({ title: t('revisions.init'), text: t('revisions.init_confirm', { folder: ov.folder }), ok: t('revisions.init') }))) return;
    busy = true;
    try { const r = await api.post(`/projects/${projectId}/repo`); toast(t('revisions.init_done', { commit: r.commit.slice(0, 8) })); await load(); }
    catch (e) { fail(e); } finally { busy = false; }
  }
  async function showBom(v) {
    try { bom = { v, rows: await api.get(`/projects/${projectId}/revisions/${v.row.id}/positions`) }; bomOpen = true; } catch (e) { fail(e); }
  }
  async function download(v) {
    busy = true;
    try {
      const res = await api.raw(`/projects/${projectId}/revisions/${v.row.id}/archive`);
      const blob = await res.blob();
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = `${name || 'projekt'}-${v.tag}.zip`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 10000);
    } catch (e) { fail(e); } finally { busy = false; }
  }
  const short = (c) => (c ? c.slice(0, 8) : '');

  // variants: create (from a tag or the head of a line), display name, delete
  const mayVariant = $derived(!!repo?.repo && lines.length > 0);
  let varOpen = $state(false);
  let varValues = $state({});
  let varError = $state(null);
  const baseOpts = $derived([
    ...lines.map((l) => ({ value: l.main ? 'main' : l.name, label: t('variants.base_head', { line: lineTitle(l) }) })),
    ...(ov?.versions ?? []).filter((v) => v.tag && v.tag_present).map((v) => ({ value: v.tag, label: `${v.tag} · ${v.label}` })),
  ]);
  const varFields = $derived([
    { key: 'name', label: t('variants.name'), required: true, max: 32, hint: t('variants.name_hint') },
    { key: 'base', label: t('variants.base'), type: 'select', options: baseOpts, required: true, hint: t('variants.base_hint') },
    { key: 'display_name', label: t('variants.display_name'), max: 50, hint: t('variants.display_name_hint') },
  ]);
  // `base`: a revision's tag ("Branch abzweigen" in its row); default: the newest
  // released tag of the chosen line, else its head
  let varBase = $state('');
  function openVariant(base = null) {
    varError = null;
    const tagged = (ov?.versions ?? []).find((v) => same(v.line, curName) && v.tag && v.tag_present);
    varBase = base ?? '';
    varValues = { base: base ?? (tagged ? tagged.tag : curName) };
    varOpen = true;
  }
  async function createVariant(v) {
    varError = null;
    let r;
    try { r = await api.post(`/projects/${projectId}/variants`, { ...varValues, ...v }); }
    catch (e) { varError = e.message; throw e; }
    toast(t('variants.created', { name: r.name, branch: r.branch }));
    line = r.name;
    try { await load(); onchange(); } catch (e) { fail(e); }
  }
  let dnOpen = $state(false);
  let dnValues = $state({});
  let dnError = $state(null);
  const dnFields = $derived([{ key: 'display_name', label: t('variants.display_name'), max: 50, hint: t('variants.display_name_hint') }]);
  // line whose display name the dialog changes (toolbar: the chosen line, heading: that line)
  let dnLine = $state(null);
  const lineKey = (l) => (!l || l.main ? 'main' : l.name);  // the name as the server gives it (the address keeps its case)
  function openDisplayName(l = cur) { dnError = null; dnLine = l; dnValues = { display_name: l?.display_name ?? '' }; dnOpen = true; }
  async function saveDisplayName(v) {
    dnError = null;
    try { await api.put(`/projects/${projectId}/variants/${encodeURIComponent(lineKey(dnLine))}`, { display_name: (v.display_name ?? dnValues.display_name ?? '').trim() || null }); }
    catch (e) { dnError = e.message; throw e; }
    toast(t('variants.saved'));
    try { await load(); onchange(); } catch (e) { fail(e); }
  }
  async function deleteVariant() {
    const n = curName;
    if (!(await ask({ title: t('variants.delete'), text: t('variants.delete_q', { name: n }), ok: t('variants.delete'), danger: true }))) return;
    busy = true;
    try { await api.del(`/projects/${projectId}/variants/${encodeURIComponent(n)}`); toast(t('variants.deleted', { name: n })); line = 'main'; await load(); onchange(); }
    catch (e) { fail(e); } finally { busy = false; }
  }
  // metadata of a released version (name, description, status, editor);
  // version, revision and tag stay, frozen projects included
  let edOpen = $state(false);
  let edValues = $state({});
  let edError = $state(null);
  let edVersion = $state(null);
  const edFields = $derived([
    { key: 'bezeichnung', label: t('common.name'), required: true, wide: true, max: 100 },
    { key: 'status', label: t('common.status'), type: 'select', options: statusOpts, numeric: true, required: true },
    { key: 'bearbeiter', label: t('docs.editor'), max: 50 },
    { key: 'beschreibung', label: t('common.description'), type: 'textarea', hint: t('revisions.edit_hint') },
  ]);
  function openEdit(v) {
    edError = null;
    edVersion = v;
    const r = v.row;
    edValues = { bezeichnung: r.bezeichnung ?? '', status: r.status ?? 0, bearbeiter: r.bearbeiter ?? '', beschreibung: r.beschreibung ?? '' };
    edOpen = true;
  }
  async function saveEdit(v) {
    edError = null;
    const val = { ...edValues, ...v };
    const body = {
      bezeichnung: String(val.bezeichnung ?? '').trim(),
      beschreibung: String(val.beschreibung ?? ''),
      status: Number(val.status),
      bearbeiter: String(val.bearbeiter ?? '').trim(),
    };
    let r;
    try { r = await api.put(`/projects/${projectId}/revisions/${edVersion.row.id}`, body); }
    catch (e) { edError = t('revisions.edit_failed', { error: e.message }); throw e; }
    toast(t('revisions.edited', { v: edVersion.label }));
    if (wasFrozen(edVersion.row.id) && r?.line_frozen?.version_id !== edVersion.row.id) freezeToast(r?.line_frozen);
    try { await load(); onchange(); } catch (e) { fail(e); }
  }
  const wasFrozen = (vid) => ov?.frozen?.version_id === vid || lines.some((l) => l.frozen?.version_id === vid);
  const freezeToast = (f) => toast(f ? t('revisions.freeze_moved', { v: f.label }) : t('revisions.freeze_cleared'));
  // data from before the rule: the line is still frozen at a cancelled revision;
  // setting "storniert" again applies the rule (database only, tags stay)
  async function fixFreeze() {
    busy = true;
    try {
      const r = await api.put(`/projects/${projectId}/revisions/${frozenNow.version_id}`, { status: 4 });
      freezeToast(r?.line_frozen);
      await load(); onchange();
    } catch (e) { fail(new Error(t('revisions.edit_failed', { error: e.message }))); } finally { busy = false; }
  }
  // firmware releases (from the firmware section) per hardware revision
  let fw = $state(null);
  const fwFor = (vid) => (fw?.releases ?? []).filter((r) => r.hardware.some((h) => h.id === vid)).map((r) => r.tag);
</script>

<!-- "In KiCad öffnen" of a line: the branch itself, read-only when frozen (server), the lock's holder -->
{#snippet kicadButtons(key, branch, f, lk)}
  {#if kicad?.available(key)}
    {@const ro = kicad.readonly()}
    {#if f && ro}
      <button class="btn small" onclick={() => kicad.open(key, true)} title={t('branches.open_frozen_hint', { branch })}>{t('projects.open_kicad')} ({t('branches.readonly')})</button>
    {:else}
      <button class="btn small" onclick={() => kicad.open(key)} title={lk ? t('projects.locked_by', { user: lk.user, since: dateTime(lk.since) }) : t('branches.open_hint', { branch })}>{t('projects.open_kicad')}</button>
      {#if lk && ro}<button class="btn small quiet" onclick={() => kicad.open(key, true)} title={t('projects.open_kicad_readonly_hint')}>{t('projects.open_kicad_readonly')}</button>{/if}
    {/if}
  {/if}
{/snippet}

{#if !ov && loadFailed}
  <p class="row small">{t('branches.no_overview')} {@render kicadButtons('main', 'main', null, kicad?.lock('main') ?? null)}</p>
{/if}

{#if ov}
  <div class="row">
    <h2 class="grow">{t('projects.tab.revisions')}{#if lines.length > 1 && cur} <span class="muted small">· {lineTitle(cur)}</span>{/if}</h2>
    {#if mayVariant}
      <button class="btn" onclick={() => openVariant()} disabled={busy} title={t('variants.new_hint')}>{t('variants.new')}</button>
      <button class="btn" onclick={() => openDisplayName()} disabled={busy}>{t('variants.rename')}</button>
    {/if}
    {#if !isMain}
      <button class="btn" onclick={deleteVariant} disabled={busy} title={t('variants.delete_hint')}>{t('variants.delete')}</button>
    {/if}
    {#if frozenNow}
      <button class="btn" onclick={() => unfreeze()} disabled={busy}>{t('revisions.unfreeze')}</button>
    {:else if isMain}
      {#if noTag}
        <button class="btn" onclick={() => openRelease(true)} disabled={busy} title={t('revisions.without_tag_hint')}>{t('revisions.without_tag')}</button>
      {/if}
      <button class="btn primary" onclick={() => openRelease(false)} disabled={busy || noTag || (repo && repo.changes.length > 0)}>{t('revisions.release')}</button>
    {:else}
      <button class="btn primary" onclick={() => openRelease(false)} disabled={busy || !repo?.repo || !cur?.head}>{t('revisions.release')}</button>
    {/if}
  </div>

  <section class="state" class:frozen={frozenNow}>
    {#if frozenNow}
      <p><strong>{t('revisions.frozen', { v: frozenNow.label })}</strong> {isMain ? t('revisions.frozen_hint') : t('variants.frozen_hint')}</p>
      {#if frozenNow.cancelled}
        <p class="bad">{t('revisions.frozen_on_cancelled', { v: frozenNow.label })}
          <button class="btn small" onclick={fixFreeze} disabled={busy} title={t('revisions.fix_freeze_hint')}>{t('revisions.fix_freeze')}</button></p>
      {/if}
    {:else}
      <p>{t('revisions.editable')}</p>
    {/if}
    {#if !isMain}
      <p class="mono small">
        {t('revisions.branch')}: {cur.branch} · HEAD {short(cur.head) || '–'}{#if cur.base} · {t('variants.from', { base: cur.base })}{/if}
      </p>
      <p class="muted small">{t('variants.tree_hint')}</p>
    {:else if !ov.folder}
      <p class="muted">{t('revisions.no_folder')}</p>
    {:else if ov.repo_error}
      <p class="bad">{ov.repo_error}</p>
    {:else if repo && !repo.repo && repo.parent_repo}
      <p class="bad">{t('revisions.parent_repo', { repo: repo.parent_repo })}</p>
    {:else if repo && !repo.repo}
      <p>{t('revisions.no_repo')} <button class="btn small" onclick={initRepo} disabled={busy}>{t('revisions.init')}</button></p>
    {:else if repo}
      <p class="mono small">
        {t('revisions.branch')}: {repo.branch ?? '–'} · HEAD {short(repo.head)}
      </p>
      {#if repo.changes.length}
        <div class="bad">
          <p>{t('revisions.dirty', { n: repo.changes.length })}</p>
          <ul class="mono small">{#each repo.changes.slice(0, 10) as c}<li>{c}</li>{/each}{#if repo.changes.length > 10}<li>…</li>{/if}</ul>
        </div>
      {:else}
        <p class="ok">{t('revisions.clean')}</p>
      {/if}
    {/if}
  </section>

  {#if relfilesError}<p class="bad small">{t('relfiles.title')}: {relfilesError}</p>{/if}
  {#if cancelledCount}
    <label class="small showcancelled" title={t('revisions.show_cancelled_hint')}>
      <input type="checkbox" checked={revView.showCancelled} onchange={(e) => setShowCancelled(e.currentTarget.checked)} />
      {t('revisions.show_cancelled', { n: cancelledCount })}
    </label>
  {/if}
  {#if graph.rows.length}
    <table class="data revs">
      <thead><tr><th class="graph" style:width={`${laneX(graph.lanes) + 2}px`}><span class="sr-only">{t('branches.graph')}</span></th><th>{t('revisions.version')}</th><th>{t('revisions.tag')}</th><th>{t('common.status')}</th><th>{t('common.date')}</th><th>{t('docs.editor')}</th><th>{t('common.name')}</th><th>{t('revisions.firmware')}</th><th>{t('relfiles.title')}</th><th></th></tr></thead>
      <tbody>
        {#each graph.rows as r (r.kind === 'head' ? `h-${r.lane}` : `v-${r.v.row.id}`)}
          {#if r.kind === 'head'}
            {@const l = r.line}
            {@const f = lineFrozen(l)}
            {@const lk = kicad?.lock(lineKey(l)) ?? null}
            <tr class="headrow" class:curline={same(lineKey(l), curName)}>
              <td class="graph">{@render lanes(r)}</td>
              <td colspan="8">
                <button class="linkbtn" onclick={() => (line = lineKey(l))} title={t('branches.choose_hint')}><strong>{lineTitle(l)}</strong></button>
                {#if mayVariant && mayWrite && !l.pseudo}<button class="btn small quiet pencil" onclick={() => openDisplayName(l)} disabled={busy} title={t('variants.rename')} aria-label={`${t('variants.rename')} · ${lineTitle(l)}`}>✎</button>{/if}
                <span class="mono small">{l.branch}{#if l.head} · HEAD {short(l.head)}{/if}{#if l.base} · {t('variants.from', { base: l.base })}{/if}</span>
                <div class="small">
                  {#if f}<span class="frozenmark">{t('branches.frozen_at', { v: f.label })}</span>{:else}<span class="muted">{t('branches.editable')}</span>{/if}
                  {#if lk}<span class="lockmark" title={lk.path ?? ''}>🔒 {t('projects.locked_by', { user: lk.user, since: dateTime(lk.since) })}{#if lk.workstation} {t('projects.locked_at', { workstation: lk.workstation })}{/if}</span>{/if}
                </div>
              </td>
              <td class="num rowbtns">
                {@render kicadButtons(lineKey(l), l.branch, f, lk)}
                {#if f && mayWrite}<button class="btn small" onclick={() => unfreeze(l)} disabled={busy}>{t('revisions.unfreeze')}</button>{/if}
              </td>
            </tr>
          {:else}
            {@const v = r.v}
            <tr class:current={wasFrozen(v.row.id)} class:cancelled={v.cancelled}>
              <td class="graph">{@render lanes(r)}</td>
              <td class="mono"><strong>{v.label}</strong></td>
              <td class="mono small">
                {#if v.tag}
                  {v.tag}
                  {#if repo?.repo}
                    {#if !v.tag_present}<span class="bad" title={t('revisions.tag_missing_hint')}> ⚠ {t('revisions.tag_missing')}</span>
                    {:else if v.tag_moved}<span class="bad" title={t('revisions.tag_moved_hint')}> ⚠ {t('revisions.tag_moved')}</span>{/if}
                  {/if}
                  {#if v.commit}<div class="muted">{short(v.commit)}</div>{/if}
                {:else}–{/if}
              </td>
              <td>{statusText(v.row.status)}</td>
              <td class="mono small">{date(v.row.datum)}</td>
              <td>{v.row.bearbeiter ?? ''}</td>
              <td>{v.row.bezeichnung ?? ''}{#if v.row.beschreibung}<div class="muted small pre">{v.row.beschreibung}</div>{/if}</td>
              <td class="mono small" title={t('revisions.firmware_hint')}>{fwFor(v.row.id).join(', ') || '–'}</td>
              <td class="small"><ReleaseFiles {projectId} kind="hw" refId={v.row.id} overview={relfiles} label={v.tag ?? v.label} projectName={name} onchange={loadFiles} /></td>
              <td class="num rowbtns">
                <button class="btn small quiet" onclick={() => openEdit(v)} disabled={busy} title={t('revisions.edit_hint')}>✎ {t('common.edit')}</button>
                {#if same(v.line, 'main')}<button class="btn small quiet" onclick={() => showBom(v)}>{t('projects.bom')}</button>{/if}
                {#if v.commit && v.tag_present}<button class="btn small quiet" onclick={() => download(v)} disabled={busy}>ZIP</button>{/if}
                {#if v.commit && v.tag_present && kicad?.versionAvailable()}<button class="btn small quiet" onclick={() => kicad.openVersion(v.row.id)} title={t('branches.open_version_hint', { tag: v.tag ?? v.label })}>{t('projects.open_kicad')} ({t('branches.readonly')})</button>{/if}
                {#if mayVariant && mayWrite && v.tag && v.tag_present}<button class="btn small quiet" onclick={() => openVariant(v.tag)} disabled={busy} title={t('branches.fork_hint', { tag: v.tag })}>{t('branches.fork')}</button>{/if}
              </td>
            </tr>
          {/if}
        {/each}
      </tbody>
    </table>
    {#if !ov.versions.length}<p class="empty small">{t('revisions.empty')}</p>{:else if !shown.length}<p class="empty small">{t('revisions.only_cancelled')}</p>{/if}
  {:else}
    <p class="empty">{t('revisions.empty')}</p>
  {/if}

  {#if ov.foreign_tags.length}
    <h3>{t('revisions.foreign_tags')}</h3>
    <p class="muted small">{t('revisions.foreign_hint')}</p>
    <ul class="mono small">{#each ov.foreign_tags as g}<li>{g.name} · {short(g.commit)} · {date(g.date)} {g.subject}</li>{/each}</ul>
  {/if}

  <Firmware {projectId} refresh={ov.versions.length} onload={(r) => (fw = r)} {relfiles} onfiles={loadFiles} projectName={name} />
{/if}

<FormDialog bind:open={varOpen} title={varBase ? t('branches.fork_title', { tag: varBase }) : t('variants.new')} fields={varFields} values={varValues} onsave={createVariant} saveLabel={t('variants.new')} error={varError} />
<FormDialog bind:open={dnOpen} title={`${t('variants.rename')} · ${dnLine ? lineTitle(dnLine) : ''}`} fields={dnFields} values={dnValues} onsave={saveDisplayName} error={dnError} />
<FormDialog bind:open={edOpen} title={t('revisions.edit_title', { v: edVersion?.label ?? '' })} fields={edFields} values={edValues} onsave={saveEdit} error={edError} />
<FormDialog bind:open={relOpen} title={withoutTag ? t('revisions.without_tag') : isMain ? t('revisions.release') : `${t('revisions.release')} · ${curName}`} fields={relFields} values={relValues} onsave={release} saveLabel={t('revisions.release')} error={relError} extra={relfiles?.upload_allowed ? pickFiles : null} />

<!-- the branch graph of one row: lanes passing by, the dot (head ring or revision), forks leaving upwards -->
{#snippet lanes(r)}
  {@const head = r.kind === 'head'}
  {@const f = head ? lineFrozen(r.line) : null}
  {@const lbl = head
    ? `${t('branches.head')} ${r.line.branch}${r.line.head ? ` ${short(r.line.head)}` : ''}${f ? ` · ${t('branches.frozen_at', { v: f.label })}` : ''}`
    : `${r.v.label}${r.v.tag ? ` · ${r.v.tag}` : ''} · ${statusText(r.v.row.status)}${r.v.cancelled ? ` (${t('revisions.cancelled_mark')})` : ''}`}
  <svg class="lanes" role="img" aria-label={lbl}>
    <title>{lbl}</title>
    {#each [...r.segs] as [k, sg] (k)}
      {#if sg.up}<line x1={laneX(k)} x2={laneX(k)} y1="0" y2={DOT_Y} stroke={laneColor(k)} />{/if}
      {#if sg.down}<line x1={laneX(k)} x2={laneX(k)} y1={DOT_Y} y2="100%" stroke={laneColor(k)} />{/if}
    {/each}
    {#each r.forks as k (k)}
      <path d={`M ${laneX(r.lane)} ${DOT_Y} C ${laneX(r.lane)} ${DOT_Y - 9}, ${laneX(k)} ${DOT_Y - 8}, ${laneX(k)} 0`} fill="none" stroke={laneColor(k)} />
    {/each}
    {#if head}
      <circle class="headdot" cx={laneX(r.lane)} cy={DOT_Y} r="5" stroke={laneColor(r.lane)} />
      {#if f}<circle cx={laneX(r.lane)} cy={DOT_Y} r="2" fill={laneColor(r.lane)} />{/if}
    {:else}
      <circle class:dim={r.v.cancelled} class:frozendot={wasFrozen(r.v.row.id)} cx={laneX(r.lane)} cy={DOT_Y} r={wasFrozen(r.v.row.id) ? 5 : 4} fill={laneColor(r.lane)} />
    {/if}
  </svg>
{/snippet}

{#snippet pickFiles()}
  <label class="pickfiles">
    {t('relfiles.at_release')}
    <input type="file" multiple onchange={(e) => (relPick = [...(e.currentTarget.files ?? [])])} />
    <small class="muted">{relUp !== null ? t('relfiles.uploading', { p: Math.round(relUp * 100) }) : pickNames || t('relfiles.at_release_hint')}</small>
  </label>
{/snippet}

{#if bom}
  <Modal bind:open={bomOpen} width={760} name="revision-bom" title={`${t('projects.bom')} ${bom.v.label}`}>
    {#if bom.rows.length}
      <table class="data">
        <thead><tr><th>{t('projects.designator')}</th><th>{t('projects.value')}</th><th>{t('projects.package')}</th><th>{t('projects.part')}</th><th class="num">{t('common.quantity')}</th></tr></thead>
        <tbody>
          {#each bom.rows as p (p.id)}
            <tr>
              <td class="mono">{p.symbol ?? ''}</td>
              <td>{p.wert ?? p.bezeichnung ?? ''}</td>
              <td class="muted">{p.gehause ?? ''}</td>
              <td>{p.bauteil ?? ''} <span class="muted">{p.variante ?? ''}</span></td>
              <td class="num mono">{qty(p.menge)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="empty">{t('projects.no_positions')}</p>
    {/if}
  </Modal>
{/if}

<style>
  .state { padding: var(--s3) var(--s4); border-left: 4px solid var(--line-2); background: var(--silk); border-radius: var(--r-s); display: grid; gap: var(--s2); }
  .state.frozen { border-left-color: var(--copper); background: var(--copper-tint); }
  .bad { color: var(--red); }
  .ok { color: var(--green); }
  ul { margin: 0; padding-left: 1.2em; }
  tr.current td { background: var(--copper-tint); }
  tr.cancelled td { color: var(--ink-3); }
  .showcancelled { display: inline-flex; gap: var(--s2); align-items: center; margin: var(--s3) 0 0; color: var(--ink-2); }
  .rowbtns { white-space: nowrap; }
  .pre { white-space: pre-line; }
  /* branch graph: a narrow column left of the revision columns, one lane per line */
  table.revs td.graph, table.revs th.graph { padding: 0; position: relative; }
  .lanes { position: absolute; inset: 0; width: 100%; height: 100%; overflow: visible; }
  .lanes line, .lanes path { stroke-width: 2; }
  .lanes .headdot { fill: var(--silk); stroke-width: 2; }
  .lanes .frozendot { stroke: var(--ink); stroke-width: 1.5; }
  .lanes .dim { opacity: 0.35; }
  tr.headrow td { background: var(--silk); }
  tr.headrow.curline .linkbtn { color: var(--copper); }
  .linkbtn { border: 0; background: none; padding: 0; font: inherit; color: inherit; cursor: pointer; text-align: left; }
  .linkbtn:hover { text-decoration: underline; }
  .pencil { margin: 0 var(--s2) 0 2px; vertical-align: middle; }
  .frozenmark { color: var(--copper-2); font-weight: 700; margin-right: var(--s3); }
  .lockmark { color: var(--red); }
  .sr-only { position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; border: 0; }
  .pickfiles { display: grid; gap: 2px; font-size: 0.86rem; color: var(--ink-2); margin-top: var(--s3); }
</style>
