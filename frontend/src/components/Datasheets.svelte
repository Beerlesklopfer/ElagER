<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Datasheets of a part and its variants (ElageR table elager_datenblatt): files stored
  // in the database or references (URL, path). EleLa's single "Handbuch" field stays apart.
  import { api, qs, datasheetUrl, datasheetHref } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { askDelete } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { app } from '../lib/app.svelte.js';
  import FormDialog from './FormDialog.svelte';
  import Modal from './Modal.svelte';

  // rows: metadata from the part detail; variants with a label function for their names
  // variantFilter: a variant id shows only that variant's entries and the part's (bindable, null = all)
  let { partId, rows = [], variants = [], vlabel, onchange, variantFilter = $bindable(null) } = $props();
  const filterVariant = $derived(variantFilter == null ? null : variants.find((v) => v.id === variantFilter) ?? null);
  const shown = $derived(filterVariant ? rows.filter((r) => r.variante_id == null || r.variante_id === filterVariant.id) : rows);

  const writable = $derived(!app.info?.readonly);
  // owner of a new entry: '' = the part (all variants), else a variant id
  let owner = $state('');
  $effect(() => { partId; owner = ''; });
  // a new entry goes to the variant shown
  $effect(() => { const f = variantFilter; if (f != null) owner = String(f); });
  // the filtered variant is gone (deleted, moved): show all, new entries go to the part
  $effect(() => {
    if (variantFilter != null && !variants.some((v) => v.id === variantFilter)) { variantFilter = null; owner = ''; }
  });
  // saved for another owner than the filtered variant: show all, so the new entry is visible
  function saved(o) {
    if (variantFilter != null && o !== String(variantFilter)) variantFilter = null;
    onchange?.();
  }
  const ownerOpts = $derived([{ value: '', label: t('datasheets.all_variants') }, ...variants.map((v) => ({ value: String(v.id), label: vlabel(v) }))]);
  const ownerQuery = (o) => (o ? { variant_id: Number(o) } : { part_id: partId });
  const forText = (r) => {
    if (r.variante_id == null) return t('datasheets.all_variants');
    const v = variants.find((x) => x.id === r.variante_id);
    return v ? vlabel(v) : (r.variante ?? `#${r.variante_id}`);
  };
  const size = (n) => (n == null ? '' : n >= 1048576 ? `${(n / 1048576).toFixed(1)} MB` : n >= 1024 ? `${Math.round(n / 1024)} KB` : `${n} B`);
  const typeText = (r) => (r.art === 'link' ? t('datasheets.link') : (r.dateiname?.split('.').pop() ?? '').toUpperCase() || r.mime);
  const isUrl = (s) => /^https?:\/\//i.test(s ?? '');
  const href = datasheetHref;

  let uploading = $state(false);
  async function upload(e) {
    const f = e.currentTarget.files?.[0];
    e.currentTarget.value = '';
    if (!f || uploading) return;
    uploading = true;
    try {
      const o = owner;
      await api.upload(`/datasheets/file${qs({ ...ownerQuery(o), name: f.name })}`, f);
      toast(t('datasheets.stored', { name: f.name }));
      saved(o);
    } catch (err) { fail(err); } finally { uploading = false; }
  }

  // "from URL": the address is only the source, the file is kept in the database; a pure
  // reference is saved only when the download failed and the user then asks for it
  // (a path as in EleLa, ($H)\…, stays a reference: the server cannot download it)
  let linkOpen = $state(false);
  let linkValues = $state({});
  let linkError = $state(null);
  // this caller may let the server download (server tools allowed, writable)
  const fetchAllowed = $derived(!!app.info?.fetch_enabled);
  // the address whose download failed: "save the reference only" is offered for it
  let failedUrl = $state(null);
  const offerLinkOnly = $derived(!fetchAllowed || failedUrl !== null);
  const linkFields = $derived([
    { key: 'owner', label: t('datasheets.for'), type: 'select', options: ownerOpts, always: true },
    { key: 'url', label: t('datasheets.url'), wide: true, required: true, hint: t('datasheets.url_hint'), max: 1000, always: true },
    ...(offerLinkOnly ? [{ key: 'link_only', label: t('datasheets.link_only'), type: 'checkbox', wide: true, hint: t(fetchAllowed ? 'datasheets.link_only_hint' : 'datasheets.fetch_unavailable') }] : []),
    { key: 'bezeichnung', label: t('common.name'), wide: true, max: 255 },
    { key: 'info', label: t('common.info'), wide: true, max: 255 },
  ]);
  function newLink() { linkError = null; failedUrl = null; linkValues = { owner }; linkOpen = true; }
  // another address is tried as download again
  function linkInput(v) {
    if (failedUrl !== null && (v.url ?? '').trim() !== failedUrl) { failedUrl = null; linkError = null; }
  }
  async function saveLink(v) {
    linkError = null;
    const url = (v.url ?? '').trim();
    const body = { ...ownerQuery(v.owner ?? ''), url, bezeichnung: v.bezeichnung || null, info: v.info || null };
    // the checkbox counts only while it is offered
    const linkOnly = offerLinkOnly && !!v.link_only;
    if (isUrl(url) && !linkOnly) {
      if (!fetchAllowed) {
        linkError = t('datasheets.fetch_unavailable');
        throw new Error(linkError);
      }
      try {
        // the server downloads the file and stores it; the address stays as its source
        const r = await api.post('/datasheets/fetch', body);
        toast(t('datasheets.stored', { name: r.dateiname ?? r.bezeichnung }));
        saved(v.owner ?? '');
        return;
      } catch (e) {
        failedUrl = url;
        // refused (no right, already stored, read-only …): trying again does not help
        linkError = t(e.status === 403 || e.status === 409 ? 'datasheets.fetch_refused' : 'datasheets.fetch_failed', { error: e.message });
        throw e;
      }
    }
    try {
      await api.post('/datasheets/link', body);
      toast(t('common.saved'));
      saved(v.owner ?? '');
    } catch (e) { linkError = e.message; throw e; }
  }

  // datasheet search through the server's SearXNG ([KI] Suche), only when one is set up
  let searchOpen = $state(false);
  let searchQ = $state('');
  let searchBusy = $state(false);
  let searchError = $state(null);
  let hits = $state(null);
  // url of the hit being downloaded
  let fetching = $state(null);
  function openSearch() { searchOpen = true; searchError = null; hits = null; searchQ = ''; runSearch(); }
  async function runSearch() {
    if (searchBusy) return;
    searchBusy = true; searchError = null;
    try {
      const r = await api.get(`/datasheets/search${qs(searchQ.trim() ? { q: searchQ.trim() } : { part_id: partId })}`);
      searchQ = r.query;
      hits = r.results;
    } catch (e) { searchError = e.message; hits = null; } finally { searchBusy = false; }
  }
  async function fetchHit(h) {
    if (fetching) return;
    fetching = h.url; searchError = null;
    try {
      const o = owner;
      const r = await api.post('/datasheets/fetch', { ...ownerQuery(o), url: h.url });
      toast(t('datasheets.stored', { name: r.dateiname ?? r.bezeichnung }));
      saved(o);
    } catch (e) { searchError = e.message; } finally { fetching = null; }
  }

  // extracted text (GET /datasheets/{id}/text, as MCP read_datasheet): pages, more on demand, search
  const hasText = (r) => r.art === 'datei' && (/^(application\/pdf|text\/)/.test(r.mime ?? '') || /\.(pdf|txt|md|csv|tsv|log|html?|xhtml)$/i.test(r.dateiname ?? ''));
  let textOpen = $state(false);
  let textRow = $state(null);
  let textBusy = $state(false);
  let textError = $state(null);
  let textRes = $state(null);
  let textPages = $state([]);
  let textQ = $state('');
  let textHits = $state(null);
  // each opened entry gets a number: an answer for an entry opened before is dropped
  let textSeq = 0;
  function openText(r) {
    textSeq++;
    textRow = r; textRes = null; textPages = []; textHits = null; textQ = ''; textError = null; textBusy = false; textOpen = true;
    loadText();
  }
  // pages/offset: the next piece as the server named it (offset = rest of a page cut at the limit)
  async function loadText(pages, offset) {
    if (textBusy || !textRow) return;
    const seq = textSeq;
    textBusy = true; textError = null;
    try {
      const r = await api.get(`/datasheets/${textRow.id}/text${qs(pages ? { pages, ...(offset ? { offset } : {}) } : {})}`);
      if (seq !== textSeq) return;
      textRes = r;
      const got = r.pages ?? [];
      if (!pages) textPages = got;
      else {
        // the rest of a cut page goes onto that page
        const last = textPages[textPages.length - 1];
        if (offset && last && got[0]?.page === last.page) {
          textPages = [...textPages.slice(0, -1), { ...last, text: last.text + got[0].text }, ...got.slice(1)];
        } else textPages = [...textPages, ...got];
      }
    } catch (e) { if (seq === textSeq) textError = e.message; } finally { if (seq === textSeq) textBusy = false; }
  }
  async function searchText() {
    const q = textQ.trim();
    if (!q) { textHits = null; return; }
    if (textBusy || !textRow) return;
    const seq = textSeq;
    textBusy = true; textError = null;
    try {
      const r = await api.get(`/datasheets/${textRow.id}/text${qs({ query: q })}`);
      if (seq === textSeq) textHits = r;
    } catch (e) { if (seq === textSeq) textError = e.message; } finally { if (seq === textSeq) textBusy = false; }
  }
  const unitText = (n) => t(textRes?.page_unit === 'section' ? 'datasheets.text_section' : 'datasheets.text_page', { n });

  let editOpen = $state(false);
  let editValues = $state({});
  let editError = $state(null);
  const editFields = $derived([
    { key: 'bezeichnung', label: t('common.name'), wide: true, max: 255 },
    { key: 'info', label: t('common.info'), wide: true, max: 255 },
  ]);
  function edit(r) { editError = null; editValues = { id: r.id, bezeichnung: r.bezeichnung ?? '', info: r.info ?? '' }; editOpen = true; }
  async function saveEdit(v) {
    editError = null;
    try { await api.put(`/datasheets/${editValues.id}`, v); toast(t('common.saved')); onchange?.(); } catch (e) { editError = e.message; throw e; }
  }
  async function remove(r) {
    if (!(await askDelete(r.bezeichnung || r.dateiname || r.url))) return;
    try { await api.del(`/datasheets/${r.id}`); toast(t('common.deleted')); onchange?.(); } catch (e) { fail(e); }
  }
</script>

{#if filterVariant}
  <div class="row filter">
    <span class="chip">{t('datasheets.filter', { variant: vlabel(filterVariant), n: shown.length })}</span>
    <button type="button" class="btn small quiet" onclick={() => (variantFilter = null)}>{t('datasheets.show_all', { n: rows.length })}</button>
  </div>
{/if}
{#if shown.length}
  <table class="data">
    <thead><tr><th>{t('common.name')}</th><th>{t('datasheets.for')}</th><th>{t('datasheets.type')}</th><th class="num">{t('datasheets.size')}</th><th></th></tr></thead>
    <tbody>
      {#each shown as r (r.id)}
        <tr>
          <td>
            {#if href(r)}<a href={href(r)} target="_blank" rel="noopener noreferrer"><strong>{r.bezeichnung || r.dateiname || r.url}</strong></a>
            {:else}<strong>{r.bezeichnung || r.url}</strong>{/if}
            {#if r.art === 'datei' && r.dateiname && r.dateiname !== r.bezeichnung}<div class="mono muted small">{r.dateiname}</div>{/if}
            {#if r.art === 'link'}<div class="mono muted small url" title={r.url}>{r.url}</div>
            {:else if r.url}<div class="muted small url" title={r.url}>{t('datasheets.source')}: <a class="mono" href={isUrl(r.url) ? r.url : null} target="_blank" rel="noopener noreferrer">{r.url}</a></div>{/if}
            {#if r.info}<div class="muted small">{r.info}</div>{/if}
          </td>
          <td class:muted={r.variante_id == null}>{forText(r)}</td>
          <td><span class="chip">{typeText(r)}</span></td>
          <td class="num mono">{size(r.groesse)}</td>
          <td class="num rowbtns">
            {#if hasText(r)}<button class="btn small quiet" onclick={() => openText(r)} title={t('datasheets.text_hint')}>{t('datasheets.text')}</button>{/if}
            {#if r.art === 'datei'}<a class="btn small quiet" href={datasheetUrl(r.id)} download={r.dateiname}>{t('datasheets.download')}</a>{/if}
            {#if writable}
              <button class="btn small quiet" onclick={() => edit(r)}>{t('common.edit')}</button>
              <button class="btn small quiet danger" onclick={() => remove(r)} aria-label={t('common.delete')}>✕</button>
            {/if}
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
{:else}
  <p class="empty">{t('datasheets.none')}</p>
{/if}

{#if writable}
  <div class="row add">
    <label class="muted small" for="ds-owner">{t('datasheets.for')}</label>
    <select id="ds-owner" bind:value={owner}>
      {#each ownerOpts as o}<option value={o.value}>{o.label}</option>{/each}
    </select>
    <label class="btn upload" class:busy={uploading} title={t('datasheets.upload_hint')}>
      <span aria-live="polite">{uploading ? t('upload.busy') : t('datasheets.upload')}</span>
      <input type="file" disabled={uploading} onchange={upload} />
    </label>
    <button class="btn" onclick={newLink}>{t('datasheets.add_link')}</button>
    {#if app.info?.search_enabled}<button class="btn" onclick={openSearch}>{t('datasheets.search')}</button>{/if}
  </div>
{/if}

<Modal bind:open={searchOpen} title={t('datasheets.search')} width={760} name="datasheet-search">
  <form class="row searchbar" onsubmit={(e) => { e.preventDefault(); runSearch(); }}>
    <input type="search" bind:value={searchQ} placeholder={t('datasheets.search_placeholder')} aria-label={t('datasheets.search')} />
    <button class="btn" type="submit" disabled={searchBusy}>{searchBusy ? t('labels.searching') : t('datasheets.search_go')}</button>
  </form>
  <p class="muted small">{t('datasheets.search_hint', { for: ownerOpts.find((o) => o.value === owner)?.label ?? '' })}</p>
  {#if searchError}<p class="error" role="alert">{searchError}</p>{/if}
  {#if hits}
    {#if hits.length}
      <ul class="hits">
        {#each hits as h (h.url)}
          <li>
            <div class="hit">
              <a href={h.url} target="_blank" rel="noopener noreferrer"><strong>{h.title || h.url}</strong></a>
              {#if h.pdf}<span class="chip">PDF</span>{/if}
              <div class="mono muted small url" title={h.url}>{h.url}</div>
              {#if h.content}<div class="small">{h.content}</div>{/if}
            </div>
            {#if app.info?.fetch_enabled}<button class="btn small" onclick={() => fetchHit(h)} disabled={!!fetching}>{fetching === h.url ? t('datasheets.fetching') : t('datasheets.fetch')}</button>{/if}
          </li>
        {/each}
      </ul>
    {:else}
      <p class="empty">{t('datasheets.search_none')}</p>
    {/if}
  {/if}
</Modal>

<Modal bind:open={textOpen} title={t('datasheets.text_title', { name: textRow?.bezeichnung || textRow?.dateiname || '' })} width={860} name="datasheet-text">
  <form class="row searchbar" onsubmit={(e) => { e.preventDefault(); searchText(); }}>
    <input type="search" bind:value={textQ} placeholder={t('datasheets.text_search')} aria-label={t('datasheets.text_search')} />
    <button class="btn" type="submit" disabled={textBusy}>{t('datasheets.text_search_go')}</button>
    {#if textHits}<button class="btn quiet" type="button" onclick={() => { textHits = null; textQ = ''; }}>{t('datasheets.text_reset')}</button>{/if}
  </form>
  {#if textError}<p class="error" role="alert">{textError}</p>{/if}
  {#if textBusy && !textRes}<p class="muted" aria-live="polite">{t('datasheets.text_loading')}</p>{/if}
  {#if textHits}
    <p class="muted small">{t('datasheets.text_hits', { n: textHits.match_count })}</p>
    {#each textHits.matches as m, i (i)}
      <section class="textpage"><div class="muted small">{unitText(m.page)}</div><pre>{m.text}</pre></section>
    {/each}
  {:else if textRes}
    {#if textRes.hint && !textPages.length}<p class="muted">{textRes.hint}</p>{/if}
    {#if textPages.length}<p class="muted small">{t('datasheets.text_pages', { shown: textPages.length, total: textRes.total_pages })}</p>{/if}
    {#each textPages as p (p.page)}
      <section class="textpage"><div class="muted small">{unitText(p.page)}</div><pre>{p.text}</pre></section>
    {/each}
    {#if textRes.more && textRes.next_pages}
      <button class="btn" onclick={() => loadText(textRes.next_pages, textRes.next_offset)} disabled={textBusy}>{textBusy ? t('datasheets.text_loading') : t('datasheets.text_more', { pages: textRes.next_pages })}</button>
    {/if}
  {/if}
</Modal>

<FormDialog bind:open={linkOpen} title={t('datasheets.add_link')} fields={linkFields} values={linkValues} onsave={saveLink} error={linkError} oninput={linkInput} />
<FormDialog bind:open={editOpen} title={t('common.edit')} fields={editFields} values={editValues} onsave={saveEdit} error={editError} />

<style>
  .filter { gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .add { gap: var(--s2); flex-wrap: wrap; align-items: center; }
  .rowbtns { white-space: nowrap; }
  .searchbar { gap: var(--s2); }
  .textpage { margin: var(--s2) 0; }
  .textpage pre { white-space: pre-wrap; word-break: break-word; margin: 0; font-size: 0.85rem; }
  .searchbar input { flex: 1; }
  .hits { list-style: none; margin: 0; padding: 0; display: grid; gap: var(--s3); max-height: 60vh; overflow: auto; }
  .hits li { display: flex; gap: var(--s3); align-items: flex-start; justify-content: space-between; }
  .hit { min-width: 0; flex: 1; }
  .hit .url { max-width: 100%; }
  .error { color: var(--danger, #b00); margin: 0; }
  .url { max-width: 36rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .upload { position: relative; }
  .upload input { position: absolute; width: 1px; height: 1px; opacity: 0; overflow: hidden; }
  .upload:focus-within { outline: 2px solid var(--focus, currentColor); outline-offset: 2px; }
  .upload.busy { opacity: .6; }
</style>
