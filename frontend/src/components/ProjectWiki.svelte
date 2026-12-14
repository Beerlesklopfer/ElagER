<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Wiki of a project: Markdown pages in wiki/ of the project folder (its git repository;
  // start page wiki/index.md, pictures in wiki/bilder/). The server renders the pages to
  // safe HTML and commits every change as the logged-in user. Edited with the visual
  // editor of the knowledge base (TinyMCE, Markdown stays the stored form) or as Markdown.
  // An older revision chosen in the project view (`version`) shows the wiki of its tag,
  // read-only.
  import { onDestroy, untrack } from 'svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask, askDelete, askText, leaveGuard } from '../lib/confirm.svelte.js';
  import { setLeaveGuard } from '../lib/router.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { dateTime } from '../lib/format.js';
  import MarkdownField from './MarkdownField.svelte';
  import { picturesRelative, linkedPage, pageTitle, keepDraft, takeDraft, withReadKey, withoutReadKey, urlWithReadKey } from '../lib/projectWiki.js';
  import { app } from '../lib/app.svelte.js';

  // projectId: the project shown (an older version row stands for its project at its
  // version); version: `projektversion` ID shown read-only ('' = the current state);
  // onchange: after "Repository anlegen" (the project view reloads its revisions)
  // page: the page to show (the address #/projects/<id>?wiki=<page>), default the start page
  let { projectId, version = '', page = '', onchange = null } = $props();

  let ov = $state(null);
  let ovError = $state('');
  let name = $state('index');
  let pg = $state(null);
  let pgError = $state('');
  // view | edit | history | old
  let mode = $state('view');
  let draft = $state('');
  let original = '';
  let editBase = $state(null);
  let conflict = $state('');
  let restored = $state(false);
  let history = $state([]);
  let old = $state(null);
  let busy = $state(false);
  let field = $state();
  let seq = 0;

  const base = () => `/projects/${projectId}/wiki`;
  const vq = (extra = {}) => qs({ ...extra, version: version || undefined });
  const title = (n) => pageTitle(n, t('wiki.start'));
  const dirty = $derived(mode === 'edit' && draft !== original);
  const writable = $derived(!!ov?.writable && !version);

  async function loadOverview() {
    try { ov = await api.get(`${base()}${vq()}`); ovError = ''; }
    catch (e) { ov = null; ovError = e.message; }
  }
  async function loadPage(n) {
    const my = ++seq;
    try {
      const p = await api.get(`${base()}/page${vq({ name: n })}`);
      if (my !== seq) return;
      pg = p; pgError = '';
      const d = takeDraft(projectId, n);
      if (d && writable) {
        draft = d.draft; original = p.markdown; editBase = d.base; restored = true; conflict = ''; mode = 'edit';
      }
    } catch (e) { if (my === seq) { pg = null; pgError = e.message; } }
  }
  async function openPage(n, force = false) {
    if (!force && dirty && !(await ask({ title: t('settings.leave_title'), text: t('wiki.leave_q', { page: title(name) }), ok: t('ini.discard'), danger: true }))) return;
    name = n; mode = 'view'; conflict = ''; restored = false; history = []; old = null;
    await loadPage(n);
  }
  $effect(() => {
    projectId; version;
    untrack(() => { pg = null; loadOverview(); openPage(page || 'index', true); });
  });
  // another page asked for by the address
  $effect(() => {
    const p = page;
    if (p) untrack(() => { if (p !== name) openPage(p); });
  });
  // leaving the project view with unsaved text asks first
  $effect(() => {
    if (!dirty) return;
    return setLeaveGuard(leaveGuard(t('wiki.leave_q', { page: title(untrack(() => name)) }), () => { mode = 'view'; }));
  });
  // switching the tab of the project view: the draft comes back when the page is opened again
  onDestroy(() => { if (dirty) keepDraft(projectId, name, { draft, base: editBase }); });

  function edit() {
    draft = original = pg?.markdown ?? '';
    editBase = pg?.exists ? pg.base : null;
    conflict = ''; restored = false; mode = 'edit';
  }
  async function newPage() {
    const n = await askText({ title: t('wiki.new_page'), label: t('wiki.page_name'), text: t('wiki.name_hint') });
    if (!n) return;
    await openPage(n.replace(/\.md$/i, ''));
    if (pg && !pg.exists) edit();
  }
  async function save(overwrite = false) {
    await field?.settle?.();
    busy = true;
    try {
      let b = editBase;
      // "save anyway" after a conflict: on top of the state there is now
      if (overwrite) b = (await api.get(`${base()}/page${qs({ name })}`)).base ?? null;
      const r = await api.put(`${base()}/page`, { name, markdown: draft, base: b });
      toast(r.unchanged ? t('wiki.unchanged') : t('wiki.saved', { page: title(name) }));
      mode = 'view'; conflict = ''; restored = false;
      await Promise.all([loadOverview(), loadPage(name)]);
    } catch (e) {
      if (e.status === 409 && !e.message.includes('eingefroren')) conflict = e.message;
      else fail(e);
    } finally { busy = false; }
  }
  async function cancel() {
    if (dirty && !(await ask({ title: t('settings.leave_title'), text: t('wiki.leave_q', { page: title(name) }), ok: t('ini.discard'), danger: true }))) return;
    mode = 'view'; conflict = ''; restored = false;
  }
  async function reloadDiscard() {
    mode = 'view'; conflict = ''; restored = false;
    await Promise.all([loadOverview(), loadPage(name)]);
  }
  async function rename() {
    const to = await askText({ title: t('wiki.rename'), label: t('wiki.page_name'), value: name, text: t('wiki.rename_hint') });
    if (!to || to === name) return;
    busy = true;
    try {
      const r = await api.post(`${base()}/rename`, { name, to, base: pg?.base });
      toast(t('wiki.renamed', { page: title(r.page) }));
      await loadOverview(); await openPage(r.page, true);
    } catch (e) { fail(e); } finally { busy = false; }
  }
  async function remove() {
    if (!(await askDelete(title(name), t('wiki.delete_q', { page: title(name) })))) return;
    busy = true;
    try {
      await api.del(`${base()}/page${qs({ name, base: pg?.base })}`);
      toast(t('wiki.deleted', { page: title(name) }));
      await loadOverview(); await openPage('index', true);
    } catch (e) { fail(e); } finally { busy = false; }
  }
  async function showHistory() {
    try { history = await api.get(`${base()}/history${vq({ name })}`); mode = 'history'; } catch (e) { fail(e); }
  }
  async function showOld(h) {
    try { old = { ...(await api.get(`${base()}/page${vq({ name, commit: h.commit })}`)), entry: h }; mode = 'old'; } catch (e) { fail(e); }
  }
  async function initRepo() {
    busy = true;
    try { await api.post(`/projects/${projectId}/repo`); toast(t('wiki.repo_created')); await loadOverview(); await loadPage(name); onchange?.(); }
    catch (e) { fail(e); } finally { busy = false; }
  }

  // the editor's helpers: rendering against this wiki, pictures relative to the page, uploads
  // with the API token instead of a login, pictures in the editor load with the read-only
  // key, which never goes into the Markdown
  const readKey = () => app.info?.read_token;
  async function preview(md) {
    const r = await api.post(`${base()}/preview`, { name, markdown: md });
    return readKey() ? { ...r, html: withReadKey(r.html, readKey()) } : r;
  }
  const toMarkdown = (md) => picturesRelative(withoutReadKey(md), ov?.project_id ?? projectId, name);
  // a picture is committed right away (its own commit), the page only when it is saved
  async function upload(blob, fileName) {
    try {
      const r = await api.upload(`${base()}/images${qs({ name: fileName })}`, blob);
      return urlWithReadKey(r.url, readKey());
    } catch (e) {
      throw { message: e.message, remove: true };
    }
  }

  // links in a page: other pages open here, web links in a new tab, #/… moves the app
  function click(e) {
    const a = e.target.closest('a[href]');
    if (!a) return;
    const p = linkedPage(a);
    if (p) { e.preventDefault(); if (mode === 'old') mode = 'view'; openPage(p); return; }
    const href = a.getAttribute('href') ?? '';
    if (/^(https?|mailto):/i.test(href)) { e.preventDefault(); window.open(href, '_blank', 'noopener'); }
    else if (!href.startsWith('#/')) e.preventDefault();
  }
  const indent = (n) => (n.match(/\//g) ?? []).length;
</script>

<div class="wiki">
  <nav class="pages" aria-label={t('wiki.pages')}>
    <div class="navhead">
      <strong class="grow">{t('wiki.pages')}</strong>
      {#if writable}<button class="btn small" onclick={newPage} disabled={busy}>{t('wiki.new_page')}</button>{/if}
    </div>
    {#if ov}
      <ul>
        {#if !ov.pages.some((p) => p.name === 'index')}
          <li><button class="pg" class:on={name === 'index'} onclick={() => openPage('index')}>{t('wiki.start')} <span class="muted small">{t('wiki.missing')}</span></button></li>
        {/if}
        {#each ov.pages as p (p.name)}
          <li><button class="pg" class:on={name === p.name} style:padding-left={`${0.5 + indent(p.name)}em`} title={p.name} onclick={() => openPage(p.name)}>{p.name === 'index' ? t('wiki.start') : p.name}</button></li>
        {/each}
      </ul>
    {:else if ovError}
      <p class="bad small">{ovError}</p>
    {/if}
  </nav>

  <section class="page">
    {#if ov?.readonly}
      <p class="note small" class:verbanner={!!version}>{ov.readonly}</p>
    {/if}
    {#if ov?.can_init_repo}
      <p><button class="btn" onclick={initRepo} disabled={busy}>{t('wiki.init_repo')}</button> <span class="muted small">{t('wiki.init_repo_hint')}</span></p>
    {/if}
    {#if ov?.lock && writable}
      <p class="muted small">{t('wiki.locked_by', { user: ov.lock.user })}</p>
    {/if}

    <div class="row">
      <h2 class="grow">{title(name)}{#if name !== 'index' && name.includes('/')} <span class="muted small mono">{name}</span>{/if}</h2>
      {#if mode === 'view' && pg}
        {#if writable}
          <button class="btn" onclick={edit} disabled={busy}>{pg.exists ? t('common.edit') : t('wiki.create')}</button>
          {#if pg.exists}
            <button class="btn quiet" onclick={rename} disabled={busy}>{t('wiki.rename')}</button>
            <button class="btn quiet danger" onclick={remove} disabled={busy}>{t('common.delete')}</button>
          {/if}
        {/if}
        {#if pg.exists && ov?.repo}<button class="btn quiet" onclick={showHistory}>{t('wiki.history')}</button>{/if}
      {:else if mode === 'edit'}
        <button class="btn quiet" onclick={cancel} disabled={busy}>{t('common.cancel')}</button>
        <button class="btn primary" onclick={() => save()} disabled={busy}>{t('common.save')}</button>
      {:else}
        <button class="btn quiet" onclick={() => (mode = mode === 'old' ? 'history' : 'view')}>{t('wiki.back')}</button>
      {/if}
    </div>

    {#if mode === 'edit'}
      {#if restored}<p class="note small">{t('wiki.draft_restored')}</p>{/if}
      {#if conflict}
        <div class="conflict">
          <p class="bad small">{conflict}</p>
          <button class="btn small" onclick={reloadDiscard} disabled={busy}>{t('wiki.reload_discard')}</button>
          <button class="btn small danger" onclick={() => save(true)} disabled={busy}>{t('wiki.save_anyway')}</button>
        </div>
      {/if}
      <div class="editor">
        <MarkdownField bind:this={field} bind:value={draft} {preview} {toMarkdown} {upload} hint={t('wiki.editor_hint')} />
      </div>
    {:else if mode === 'history'}
      {#if history.length}
        <table class="data">
          <thead><tr><th>{t('common.date')}</th><th>{t('wiki.author')}</th><th>{t('wiki.change')}</th><th></th></tr></thead>
          <tbody>
            {#each history as h (h.commit)}
              <tr>
                <td class="mono small">{dateTime(h.date)}</td>
                <td>{h.author}</td>
                <td>{h.subject} <span class="muted small mono">{h.commit.slice(0, 10)}</span></td>
                <td class="num"><button class="btn small quiet" onclick={() => showOld(h)}>{t('wiki.show')}</button></td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="empty">{t('wiki.no_history')}</p>
      {/if}
    {:else if mode === 'old' && old}
      <p class="verbanner small">{t('wiki.old_state', { date: dateTime(old.entry.date), author: old.entry.author })}</p>
      <!-- rendered and sanitised on the server (no raw HTML, only safe link targets) -->
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <article class="wiki-text" onclick={click}>{@html withReadKey(old.html, app.info?.read_token)}</article>
    {:else if pg}
      {#if !pg.exists}
        <p class="empty">{writable ? t('wiki.page_missing_create') : t('wiki.page_missing')}</p>
      {:else if pg.html.trim()}
        <!-- rendered and sanitised on the server (no raw HTML, only safe link targets) -->
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
        <article class="wiki-text" onclick={click}>{@html withReadKey(pg.html, app.info?.read_token)}</article>
      {:else}
        <p class="empty">{t('wiki.page_empty')}</p>
      {/if}
    {:else if pgError}
      <p class="bad small">{pgError}</p>
    {:else}
      <p class="muted">{t('common.loading')}</p>
    {/if}
  </section>
</div>

<style>
  .wiki { display: grid; grid-template-columns: minmax(10em, 15em) 1fr; gap: var(--s4); align-items: start; margin-top: var(--s3); }
  .pages { border-right: 1px solid var(--line-2); padding-right: var(--s3); }
  .navhead { display: flex; align-items: center; gap: var(--s2); margin-bottom: var(--s2); }
  .pages ul { list-style: none; margin: 0; padding: 0; }
  .pg { display: block; width: 100%; text-align: left; border: 0; background: none; padding: 3px 0.5em; cursor: pointer; color: var(--ink-2); border-radius: var(--r-s); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pg:hover { background: var(--bench); }
  .pg.on { color: var(--ink); font-weight: 700; background: var(--copper-tint); }
  .page { min-width: 0; }
  .row { display: flex; align-items: center; gap: var(--s2); flex-wrap: wrap; }
  .grow { flex: 1; }
  .note { color: var(--ink-2); }
  .verbanner { padding: var(--s2) var(--s3); border-left: 3px solid var(--copper); background: var(--copper-tint); }
  .conflict { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; margin-bottom: var(--s2); }
  .conflict p { margin: 0; flex-basis: 100%; }
  .editor { height: 32em; display: flex; flex-direction: column; }
  .bad { color: var(--red); }
  .wiki-text :global(img) { max-width: 100%; }
  .wiki-text :global(a.missing) { color: var(--red); text-decoration-style: dashed; }
  @media (max-width: 800px) { .wiki { grid-template-columns: 1fr; } .pages { border-right: 0; border-bottom: 1px solid var(--line-2); padding: 0 0 var(--s2); } }
</style>
