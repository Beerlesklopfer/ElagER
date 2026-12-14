<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Firmware of a project: its own git repository (/git/projects/<id>/firmware.git,
  // next to the hardware repository of the project folder) and the releases,
  // tagged fw-<x.y.z> by ElageR, with the hardware revisions they fit.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { date } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { copyText } from '../lib/clipboard.js';
  import FormDialog from './FormDialog.svelte';
  import ReleaseFiles from './ReleaseFiles.svelte';
  import { checkFiles, uploadFiles } from '../lib/releasefiles.js';

  // refresh: changes when the hardware revisions change (new revision released)
  // onload(fw): the loaded state, for the revision list (which firmware fits which revision)
  // relfiles: files attached to the releases (GET /projects/{id}/release-files), onfiles: reload them
  let { projectId, refresh = 0, onload = () => {}, relfiles = null, onfiles = () => {}, projectName = '' } = $props();
  // files chosen in the release dialog, attached once the release exists
  let relPick = $state([]);
  // upload after "Firmware freigeben": progress 0..1, null when none runs
  let relUp = $state(null);
  const pickNames = $derived(relPick.map((f) => f.name).join(', '));
  let fw = $state(null);
  let err = $state(null);
  let busy = $state(false);
  let relOpen = $state(false);
  let relValues = $state({});
  let relError = $state(null);

  // answers for a project that is no longer shown are dropped
  let seq = 0;
  async function load() {
    const n = ++seq, id = projectId;
    try {
      const r = await api.get(`/projects/${id}/firmware`);
      if (n === seq) { fw = r; err = null; onload(r); }
    } catch (e) {
      if (n === seq) { fw = null; err = e.message; onload(null); }
    }
  }
  $effect(() => { projectId; refresh; load(); });

  const short = (c) => (c ? c.slice(0, 8) : '');
  const cloneCmd = $derived(fw?.clone_url ? `git clone ${fw.clone_url}` : '');
  async function copy() {
    try { await copyText(cloneCmd); toast(t('ai.copied')); } catch { fail(new Error(t('common.copy_failed'))); }
  }
  async function initRepo() {
    if (!(await ask({ title: t('firmware.init'), text: t('firmware.init_confirm'), ok: t('firmware.init') }))) return;
    busy = true;
    try { await api.post(`/projects/${projectId}/firmware/repo`); toast(t('firmware.init_done')); await load(); }
    catch (e) { fail(e); } finally { busy = false; }
  }
  // next patch version after the newest release
  function suggest() {
    const last = fw?.releases?.[0]?.version;
    const m = /^(\d+)\.(\d+)\.(\d+)$/.exec(last ?? '');
    return m ? `${m[1]}.${m[2]}.${Number(m[3]) + 1}` : '1.0.0';
  }
  const relFields = $derived([
    { key: 'version', label: t('firmware.version'), required: true, max: 32, hint: t('firmware.version_hint') },
    { key: 'commit', label: t('firmware.commit'), max: 64, hint: t('firmware.commit_hint') },
    { key: 'note', label: t('firmware.note'), type: 'textarea', max: 2000 },
    { key: 'hardware', label: t('firmware.hardware'), type: 'multi', wide: true, options: (fw?.hardware ?? []).map((h) => ({ value: String(h.id), label: h.label })), hint: fw?.hardware?.length ? '' : t('firmware.no_hardware') },
  ]);
  function openRelease() {
    relError = null;
    // preset: the newest hardware revision
    const newest = fw?.hardware?.[0];
    relValues = { version: suggest(), commit: '', note: '', hardware: newest ? String(newest.id) : '' };
    relPick = [];
    relOpen = true;
  }
  async function release(v) {
    relError = null;
    const all = { ...relValues, ...v };
    const hardware = String(all.hardware ?? '').split(',').map((s) => Number(s)).filter((n) => Number.isInteger(n) && n > 0);
    const pick = relPick;
    const bad = checkFiles(pick, [], relfiles);
    if (bad) { relError = bad; throw new Error(bad); }
    let r;
    try {
      r = await api.post(`/projects/${projectId}/firmware/releases`, { version: all.version, commit: all.commit || null, note: all.note || null, hardware });
    } catch (e) { relError = e.message; throw e; }
    // the release exists from here on: nothing below may let "save" release it a second time
    toast(t('firmware.released', { tag: r.tag }));
    if (pick.length) {
      relUp = 0;
      try { await uploadFiles(projectId, 'fw', r.id, pick, { onProgress: (p) => (relUp = p) }); toast(t('relfiles.uploaded', { n: pick.length })); }
      catch (e) { fail(new Error(t('relfiles.upload_after_failed', { error: e.message }))); }
      finally { relUp = null; }
    }
    try { await load(); onfiles(); } catch (e) { fail(e); }
  }
</script>

<div class="row">
  <h2 class="grow">{t('firmware.title')}</h2>
  {#if fw?.repo && fw.releases_available}
    <button class="btn primary" onclick={openRelease} disabled={busy || !fw.head}>{t('firmware.release')}</button>
  {/if}
</div>

{#if err}
  <p class="muted">{err}</p>
{:else if fw}
  <section class="state">
    {#if !fw.available}
      <p class="muted">{t('firmware.not_available')}</p>
    {:else if fw.repo_error}
      <p class="bad">{fw.repo_error}</p>
    {:else if !fw.repo}
      <p>{t('firmware.no_repo')} <button class="btn small" onclick={initRepo} disabled={busy}>{t('firmware.init')}</button></p>
    {:else}
      <div class="clone">
        <code class="mono small">{cloneCmd}</code>
        <button class="btn small quiet" onclick={copy}>{t('firmware.copy')}</button>
      </div>
      <p class="mono small">{fw.default_branch} · HEAD {short(fw.head)}</p>
      <p class="muted small">{t('firmware.push_hint')}</p>
    {/if}
    {#if !fw.releases_available}<p class="muted small">{t('firmware.table_missing')}</p>{/if}
  </section>

  {#if fw.releases.length}
    <table class="data">
      <thead><tr><th>{t('firmware.tag')}</th><th>{t('common.date')}</th><th>{t('firmware.hardware')}</th><th>{t('firmware.note')}</th><th>{t('firmware.by')}</th><th>{t('relfiles.title')}</th></tr></thead>
      <tbody>
        {#each fw.releases as r (r.id)}
          <tr>
            <td class="mono"><strong>{r.tag}</strong><div class="muted small">{short(r.commit)}</div></td>
            <td class="mono small">{date(r.created_at)}</td>
            <td>{#if r.hardware.length}{r.hardware.map((h) => h.label).join(', ')}{:else}<span class="muted">–</span>{/if}</td>
            <td class="pre">{r.note ?? ''}</td>
            <td>{r.created_by ?? ''}</td>
            <td class="small"><ReleaseFiles {projectId} kind="fw" refId={r.id} overview={relfiles} label={r.tag} {projectName} onchange={onfiles} /></td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else if fw.repo}
    <p class="empty">{t('firmware.empty')}</p>
  {/if}
{/if}

<FormDialog bind:open={relOpen} title={t('firmware.release')} fields={relFields} values={relValues} onsave={release} saveLabel={t('firmware.release')} error={relError} extra={relfiles?.upload_allowed ? pickFiles : null} />

{#snippet pickFiles()}
  <label class="pickfiles">
    {t('relfiles.at_release')}
    <input type="file" multiple onchange={(e) => (relPick = [...(e.currentTarget.files ?? [])])} />
    <small class="muted">{relUp !== null ? t('relfiles.uploading', { p: Math.round(relUp * 100) }) : pickNames || t('relfiles.at_release_hint')}</small>
  </label>
{/snippet}

<style>
  .state { padding: var(--s3) var(--s4); border-left: 4px solid var(--line-2); background: var(--silk); border-radius: var(--r-s); display: grid; gap: var(--s2); }
  .clone { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .clone code { user-select: all; word-break: break-all; }
  .bad { color: var(--red); }
  .pre { white-space: pre-line; }
  .pickfiles { display: grid; gap: 2px; font-size: 0.86rem; color: var(--ink-2); margin-top: var(--s3); }
</style>
