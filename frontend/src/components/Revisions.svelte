<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Revisions of a project: EleLa versions (projektversion), each tagged
  // v<Version>-<Revision> in the git repository of the project folder.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { date, qty } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import FormDialog from './FormDialog.svelte';
  import Modal from './Modal.svelte';
  import Firmware from './Firmware.svelte';
  import ReleaseFiles from './ReleaseFiles.svelte';
  import { checkFiles, uploadFiles } from '../lib/releasefiles.js';

  let { projectId, name = '', onchange = () => {} } = $props();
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
    try { const r = await api.get(`/projects/${id}/revisions`); if (n === seq) ov = r; } catch (e) { if (n === seq) fail(e); }
  }
  $effect(() => { projectId; ov = null; load(); loadFiles(); });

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
  const statusOpts = $derived((ov?.status_codes ?? []).map((c) => ({ value: c.code, label: `${c.kurz} – ${c.text}` })));
  const statusText = (s) => ov?.status_codes.find((c) => c.code === s)?.text ?? '';
  // next revision letter after the newest version
  function suggest() {
    const last = ov?.versions[0]?.row;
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
      r = await api.post(`/projects/${projectId}/revisions`, { ...relValues, ...v, ohne_tag: withoutTag });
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
  async function unfreeze() {
    if (!(await ask({ title: t('revisions.unfreeze'), text: t('revisions.unfreeze_confirm', { v: ov.frozen.label }), ok: t('revisions.unfreeze') }))) return;
    busy = true;
    try { await api.post(`/projects/${projectId}/revisions/unfreeze`); toast(t('revisions.unfrozen')); await load(); onchange(); }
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
  // firmware releases (from the firmware section) per hardware revision
  let fw = $state(null);
  const fwFor = (vid) => (fw?.releases ?? []).filter((r) => r.hardware.some((h) => h.id === vid)).map((r) => r.tag);
</script>

{#if ov}
  <div class="row">
    <h2 class="grow">{t('projects.tab.revisions')}</h2>
    {#if ov.frozen}
      <button class="btn" onclick={unfreeze} disabled={busy}>{t('revisions.unfreeze')}</button>
    {:else}
      {#if noTag}
        <button class="btn" onclick={() => openRelease(true)} disabled={busy} title={t('revisions.without_tag_hint')}>{t('revisions.without_tag')}</button>
      {/if}
      <button class="btn primary" onclick={() => openRelease(false)} disabled={busy || noTag || (repo && repo.changes.length > 0)}>{t('revisions.release')}</button>
    {/if}
  </div>

  <section class="state" class:frozen={ov.frozen}>
    {#if ov.frozen}
      <p><strong>{t('revisions.frozen', { v: ov.frozen.label })}</strong> {t('revisions.frozen_hint')}</p>
    {:else}
      <p>{t('revisions.editable')}</p>
    {/if}
    {#if !ov.folder}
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
  {#if ov.versions.length}
    <table class="data">
      <thead><tr><th>{t('revisions.version')}</th><th>{t('revisions.tag')}</th><th>{t('common.status')}</th><th>{t('common.date')}</th><th>{t('docs.editor')}</th><th>{t('common.name')}</th><th>{t('revisions.firmware')}</th><th>{t('relfiles.title')}</th><th></th></tr></thead>
      <tbody>
        {#each ov.versions as v (v.row.id)}
          <tr class:current={ov.frozen?.version_id === v.row.id}>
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
              <button class="btn small quiet" onclick={() => showBom(v)}>{t('projects.bom')}</button>
              {#if v.commit && v.tag_present}<button class="btn small quiet" onclick={() => download(v)} disabled={busy}>ZIP</button>{/if}
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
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

<FormDialog bind:open={relOpen} title={withoutTag ? t('revisions.without_tag') : t('revisions.release')} fields={relFields} values={relValues} onsave={release} saveLabel={t('revisions.release')} error={relError} extra={relfiles?.upload_allowed ? pickFiles : null} />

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
  .rowbtns { white-space: nowrap; }
  .pre { white-space: pre-line; }
  .pickfiles { display: grid; gap: 2px; font-size: 0.86rem; color: var(--ink-2); margin-top: var(--s3); }
</style>
