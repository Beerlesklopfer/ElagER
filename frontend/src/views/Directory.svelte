<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Addresses, packages and knowledge: simple searchable lists with a generic editor.
  // Packages (family, gehause.Typ) and knowledge (category, wissen.Thema) are grouped in a
  // tree of "/"-separated paths; EleLa's own columns, so EleLa keeps working.
  // Knowledge entries are wiki pages: a click reads the page (Markdown rendered by the
  // server), the editor shows a live preview; #/knowledge/<id> opens a page and
  // #/knowledge?new=<title> (a link to a page not written yet) creates it.
  import { untrack } from 'svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask, askDelete } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { loadLookups } from '../lib/lookups.svelte.js';
  import { route, replaceHash } from '../lib/router.svelte.js';
  import FormDialog from '../components/FormDialog.svelte';
  import AddressDialog from '../components/AddressDialog.svelte';
  import Photo from '../components/Photo.svelte';
  import PhotoManager from '../components/PhotoManager.svelte';
  import TypeTree from '../components/TypeTree.svelte';
  import KnowledgePage from '../components/KnowledgePage.svelte';

  let { kind } = $props();
  let q = $state('');
  let role = $state('');
  let rows = $state([]);
  let open = $state(false);
  let values = $state({});
  let editId = $state(null);
  let timer;
  const GROUPS = {
    packages: { field: 'typ', tree: '/packages/families', rename: '/packages/families/rename', set: '/packages/family', param: 'family' },
    knowledge: { field: 'thema', tree: '/knowledge/topics', rename: '/knowledge/topics/rename', set: '/knowledge/topic', param: 'topic' },
  };
  const grp = $derived(GROUPS[kind] ?? null);
  /** texts of the grouping: packages.* (families) or knowledge.* (categories) */
  const tg = (k, p) => t(`${kind === 'knowledge' ? 'knowledge' : 'packages'}.${k}`, p);
  const DRAG = 'application/x-elager-rows';
  // the group of the list: a path ("IC/DIP"); null = all, '' = without group
  let family = $state(null);
  let families = $state([]);
  let renameOpen = $state(false);
  // rows ticked for "assign family/category" / dragging onto the tree
  let picked = $state(new Set());
  let assignOpen = $state(false);
  const grouping = $derived(!!grp);
  function pick(id, on) { const s = new Set(picked); on ? s.add(id) : s.delete(id); picked = s; }
  const allPicked = $derived(rows.length > 0 && rows.every((r) => picked.has(r.id)));
  async function assignFamily(fam, ids = [...picked]) {
    try {
      const r = await api.post(grp.set, { ids, family: fam ?? '' });
      toast(tg('family_assigned', { n: r.changed, family: fam || tg('no_family') }));
      picked = new Set();
      await loadFamilies(); load();
    } catch (e) { fail(e); throw e; }
  }
  function dragRow(e, r) {
    const ids = picked.has(r.id) ? [...picked] : [r.id];
    e.dataTransfer.setData(DRAG, JSON.stringify(ids));
    e.dataTransfer.effectAllowed = 'move';
  }
  function dropOn(fam, e) {
    const raw = e.dataTransfer.getData(DRAG);
    if (raw) assignFamily(fam, JSON.parse(raw)).catch(() => {});
  }
  // The table mirrors the tree: below the selected family one heading row per
  // subfamily (tree order, indented), its packages under it; packages without a
  // family last. null: flat list (other kinds, "without family", no families yet).
  const famKey = (p) => (p ?? '').split('/').map((x) => x.trim().toLowerCase()).filter(Boolean).join('/');
  const grouped = $derived.by(() => {
    if (!grouping || family === '' || !families.length) return null;
    const base = famKey(family);
    const depthOf = (k) => (k ? k.split('/').length : 0);
    const bd = depthOf(base);
    const byKey = new Map();
    for (const r of rows) {
      const k = famKey(r[grp.field]);
      if (!byKey.has(k)) byKey.set(k, []);
      byKey.get(k).push(r);
    }
    const under = (k) => rows.filter((r) => { const x = famKey(r[grp.field]); return x === k || x.startsWith(k + '/'); });
    const out = [];
    const used = new Set();
    const put = (k, depth) => { for (const r of byKey.get(k) ?? []) out.push({ row: r, depth }); used.add(k); };
    if (base) put(base, 0);
    const walk = (nodes) => {
      for (const n of nodes) {
        const k = famKey(n.id);
        if (k === base) { walk(n.children); continue; }
        if (base && !k.startsWith(base + '/')) { if (base.startsWith(k + '/')) walk(n.children); continue; }
        const sub = under(k);
        if (!sub.length) continue;
        const d = depthOf(k) - bd;
        out.push({ head: n.bezeichnung, key: n.id, depth: d - 1, ids: sub.map((r) => r.id) });
        put(k, d);
        walk(n.children);
      }
    };
    walk(families);
    // whatever the tree does not hold (without family, odd spellings) comes last
    for (const [k, list] of byKey) {
      if (used.has(k)) continue;
      out.push({ head: k ? list[0][grp.field] : tg('no_family'), key: k ? list[0][grp.field] : '', depth: 0, ids: list.map((r) => r.id), none: !k });
      put(k, 1);
    }
    return out;
  });
  const items = $derived(grouped ?? rows.map((r) => ({ row: r, depth: 0 })));
  function pickGroup(ids, on) { const s = new Set(picked); for (const id of ids) on ? s.add(id) : s.delete(id); picked = s; }

  const familyPaths = $derived.by(() => {
    const out = [];
    const walk = (ns) => { for (const n of ns) { out.push(n.id); walk(n.children); } };
    walk(families);
    return out;
  });
  // the tree's spelling of a family path (first spelling wins there), or null
  function treeId(path) {
    const key = (path ?? '').split('/').map((x) => x.trim().toLowerCase()).filter(Boolean).join('/');
    return familyPaths.find((p) => p.toLowerCase() === key) ?? null;
  }
  let treeSeq = 0;
  async function loadFamilies() {
    const my = ++treeSeq;
    try {
      const f = await api.get(grp.tree);
      // only the latest request counts: a late tree of the other view is dropped
      if (my !== treeSeq) return;
      families = f;
      // a family that vanished (last package moved or deleted) is no filter any more
      if (family) family = treeId(family);
    } catch (e) { fail(e); }
  }

  const table = $derived({ addresses: 'adr', packages: 'gehause', knowledge: 'wissen' }[kind]);

  const cfg = $derived({
    addresses: {
      cols: [
        { key: 'bezeichnung', label: t('common.name'), strong: true },
        { key: 'firma', label: t('addresses.company') },
        { key: 'ort', label: t('addresses.city') },
        { key: 'land', label: t('addresses.country') },
        { key: 'roles', label: t('addresses.roles'), roles: true },
        { key: 'telefon', label: t('addresses.phone') },
        { key: 'email', label: t('addresses.email'), link: (v) => `mailto:${v}` },
        { key: 'internet', label: t('addresses.web'), link: (v) => (/^https?:/.test(v) ? v : `https://${v}`) },
      ],
      fields: [],
    },
    packages: {
      cols: [
        { key: 'bezeichnung', label: t('common.name'), strong: true },
        { key: 'typ', label: t('packages.family') },
        { key: 'normbez', label: t('packages.standard') },
        { key: 'pins', label: t('packages.pins'), num: true },
        { key: 'raster', label: t('packages.pitch'), num: true },
        { key: 'varianten', label: t('overview.variants'), num: true },
      ],
      fields: [
        { key: 'bezeichnung', label: t('common.name'), required: true, wide: true },
        { key: 'typ', label: t('packages.family'), suggest: familyPaths, hint: t('packages.family_hint') },
        { key: 'normbez', label: t('packages.standard') },
        { key: 'herstellerbez', label: t('packages.vendor_name') },
        { key: 'library', label: t('packages.library') },
        { key: 'pins', label: t('packages.pins'), type: 'number' },
        { key: 'raster', label: t('packages.pitch'), type: 'number' },
        { key: 'smd', label: t('variant.smd'), type: 'checkbox' },
        { key: 'handbuch', label: t('common.datasheet'), type: 'file', wide: true },
        { key: 'bemerkung', label: t('common.note'), type: 'textarea' },
      ],
    },
    knowledge: {
      cols: [
        { key: 'bezeichnung', label: t('common.name'), strong: true },
        { key: 'thema', label: t('knowledge.family') },
        { key: 'beschreibung', label: t('common.description'), clip: true },
      ],
      fields: [
        { key: 'bezeichnung', label: t('common.name'), required: true, wide: true },
        { key: 'thema', label: t('knowledge.family'), wide: true, suggest: familyPaths, hint: t('knowledge.family_hint') },
        { key: 'handbuch', label: t('common.datasheet'), type: 'file', wide: true },
        { key: 'beschreibung', label: t('knowledge.text'), type: 'markdown' },
      ],
    },
  }[kind]);

  let seq = 0;
  async function load() {
    const my = ++seq;
    try {
      const path = { addresses: '/addresses', packages: '/packages', knowledge: '/knowledge' }[kind];
      let url = `${path}${qs({ q, role: kind === 'addresses' ? role : '' })}`;
      // '' (without family) is a filter of its own, qs would drop it
      if (grp && family !== null) url += `${url.includes('?') ? '&' : '?'}${grp.param}=${encodeURIComponent(family)}`;
      const r = await api.get(url);
      // only the latest request counts (fast clicks through the families)
      if (my === seq) rows = r;
    } catch (e) { fail(e); }
  }
  // reset first: effects run in order, so the load below sees the reset values
  $effect(() => { kind; untrack(() => { q = ''; role = ''; family = null; picked = new Set(); }); });
  $effect(() => { kind; role; family; untrack(load); });
  $effect(() => { if (grp) { families = []; loadFamilies(); } });
  function onQ() { clearTimeout(timer); timer = setTimeout(load, 200); }

  // Addresses have their own dialog (AddressDialog) with all fields.
  let adrOpen = $state(false);
  const presets = { lieferant: { lieferant: 1 }, hersteller: { hersteller: 1 }, kunde: { kunde: 1 } };

  function create() {
    editId = null;
    if (kind === 'addresses') { adrOpen = true; return; }
    values = grp && family ? { [grp.field]: family } : {}; open = true;
  }
  // knowledge: the reading view of a page (wiki), editing from there
  let kp = $state(null);
  let pageOpen = $state(false);
  function rowClick(r) {
    if (kind === 'knowledge') kp?.show(r.id);
    else edit(r);
  }
  /** New page with a title from a link to it; in the category of the page linking to it. */
  function createPage(title) {
    editId = null;
    const thema = kp?.current()?.thema || family || '';
    values = { bezeichnung: title, ...(thema ? { thema } : {}) };
    open = true;
  }
  $effect(() => {
    if (kind !== 'knowledge') return;
    const id = route.id;
    const nw = route.query?.new;
    if (id && /^\d+$/.test(id)) {
      untrack(() => kp?.show(Number(id)));
      replaceHash('#/knowledge');
    } else if (nw !== undefined) {
      untrack(() => createPage(nw));
      replaceHash('#/knowledge');
    }
  });
  // knowledge: the state (base) the dialog was opened with; a save names it, so a
  // change made meanwhile (e.g. a note of the AI) is not overwritten (409)
  let editBase = null;
  async function edit(r) {
    if (kind === 'addresses') { editId = r.id; adrOpen = true; return; }
    try {
      if (kind === 'knowledge') {
        // fields and base from one read
        const p = await api.get(`/knowledge/${r.id}/html`);
        values = { id: p.id, bezeichnung: p.bezeichnung, thema: p.thema, handbuch: p.handbuch, beschreibung: p.beschreibung };
        editBase = p.base;
      } else values = await api.get(`/t/${table}/${r.id}`);
      editId = r.id; open = true;
    } catch (e) { fail(e); }
  }
  // #/addresses/<id> (e.g. from the global search) opens that address.
  $effect(() => {
    if (kind === 'addresses' && route.id && /^\d+$/.test(route.id)) {
      edit({ id: Number(route.id) });
      // back to the plain list address, so the same hit can be opened again
      replaceHash('#/addresses');
    }
  });
  const adrDone = () => load();
  async function save(v) {
    try {
      if (editId && kind === 'knowledge') await api.put(`/knowledge/${editId}`, { ...v, base: editBase });
      else if (editId) await api.put(`/t/${table}/${editId}`, v);
      else await api.post(`/t/${table}`, v);
      toast(t('common.saved')); load(); loadLookups().catch(() => {});
      if (grp) loadFamilies();
      // the page read (or one linking to a page just created) shows the new state
      if (kind === 'knowledge') kp?.refresh();
    } catch (e) {
      if (kind === 'knowledge' && editId && e.status === 409 && !e.message.includes('ohne --token')) {
        // changed meanwhile: reload (the draft is discarded) or keep editing to copy it
        if (await ask({ title: t('knowledge.conflict_title'), text: e.message, ok: t('knowledge.conflict_reload'), danger: true })) {
          const id = editId;
          open = false;
          await edit({ id });
        }
        throw e;
      }
      fail(e); throw e;
    }
  }
  async function del() {
    if (!(await askDelete(values.bezeichnung))) return;
    try {
      await api.del(`/t/${table}/${editId}`); toast(t('common.deleted')); open = false; load(); if (grp) loadFamilies();
      if (kind === 'knowledge') { if (kp?.current()?.id === editId) pageOpen = false; else kp?.refresh(); }
    } catch (e) { fail(e); }
  }
  async function renameFamily(v) {
    const to = (v.to ?? '').split('/').map((x) => x.trim()).filter(Boolean).join('/');
    // where each sub-family lands; landing on an existing family outside
    // this one merges them (cannot be undone)
    const from = treeId(family) ?? family;
    const inside = (p) => p.toLowerCase() === from.toLowerCase() || p.toLowerCase().startsWith(`${from.toLowerCase()}/`);
    const merges = familyPaths.filter(inside).map((p) => {
      const rest = p.slice(from.length).replace(/^\//, '');
      const dest = [to, rest].filter(Boolean).join('/');
      return dest && treeId(dest) && !inside(treeId(dest)) ? treeId(dest) : null;
    }).filter(Boolean);
    if (!to && !(await ask({ title: tg('family_remove_title'), text: tg('family_remove_confirm', { name: family }), ok: t('confirm.remove'), danger: true }))) throw new Error('cancelled');
    if (merges.length && !(await ask({ title: tg('family_merge_title'), text: tg('family_merge_confirm', { name: family, into: merges.join(', ') }), ok: t('confirm.merge'), danger: true }))) throw new Error('cancelled');
    try {
      const r = await api.post(grp.rename, { from: family, to });
      toast(tg('family_renamed', { n: r.changed }));
      families = await api.get(grp.tree);
      // removed: show the rows now without group; else the tree's spelling
      family = to ? (treeId(to) ?? null) : '';
      load(); // also when the selection stays the same (spelling normalised)
      loadLookups().catch(() => {});
    } catch (e) { fail(e); throw e; }
  }
</script>

<div class="wrap" class:withtree={!!grp}>
{#if grp}
  <aside class="tree scroll" aria-label={tg('families')}>
    <button class="all" class:sel={family === null} onclick={() => (family = null)}>{tg('all')}</button>
    {#key kind}<TypeTree nodes={families} selected={family} onselect={(id) => (family = id)} ondropnode={dropOn} />{/key}
    <button class="all" class:sel={family === ''} onclick={() => (family = '')}
      ondragover={(e) => e.preventDefault()} ondrop={(e) => { e.preventDefault(); dropOn('', e); }}>{tg('no_family')}</button>
    <p class="small muted dndhint">{tg('drag_hint')}</p>
  </aside>
{/if}
<div class="page">
  <header class="head">
    <h1>{t(`${kind}.title`)}</h1>
    {#if kind === 'addresses'}
      <div class="seg">
        {#each ['', 'lieferant', 'hersteller', 'kunde'] as r}
          <button class:on={role === r} onclick={() => (role = r)}>{r ? t(`addresses.role.${r}`) : t('common.all')}</button>
        {/each}
      </div>
    {/if}
    <input type="search" class="grow" bind:value={q} oninput={onQ} placeholder={t('common.filter')} aria-label={t('common.filter')} />
    {#if grouping && picked.size}<button class="btn primary" onclick={() => (assignOpen = true)}>{tg('family_assign', { n: picked.size })}</button>{/if}
    {#if grp && family}<button class="btn" onclick={() => (renameOpen = true)}>{tg('family_rename')}</button>{/if}
    <button class="btn primary" onclick={create}>{t('common.new')}</button>
  </header>
  {#if grp && family}<p class="muted small crumbs">{family.split('/').join(' › ')}</p>{/if}

  {#if rows.length}
    <div class="panel scroll">
      <table class="data">
        <thead><tr>
          {#if grouping}<th class="pick"><input type="checkbox" checked={allPicked} aria-label={t('common.all')}
            onchange={(e) => (picked = e.currentTarget.checked ? new Set(rows.map((r) => r.id)) : new Set())} /></th>{/if}
          {#each cfg.cols as c}<th class:num={c.num}>{c.label}</th>{/each}</tr></thead>
        <tbody>
          {#each items as it (it.row ? it.row.id : `h:${it.key}`)}
            {#if it.head !== undefined}
              <tr class="group" class:none={it.none}
                ondragover={(e) => { if (e.dataTransfer.types.includes(DRAG)) { e.preventDefault(); e.currentTarget.classList.add('over'); } }}
                ondragleave={(e) => e.currentTarget.classList.remove('over')}
                ondrop={(e) => { e.preventDefault(); e.currentTarget.classList.remove('over'); dropOn(it.key, e); }}>
                <td class="pick"><input type="checkbox" aria-label={it.head} checked={it.ids.every((id) => picked.has(id))}
                  onchange={(e) => pickGroup(it.ids, e.currentTarget.checked)} /></td>
                <td colspan={cfg.cols.length}>
                  <button class="grp" style:padding-left="{it.depth * 20}px" onclick={() => (family = it.key)}>{it.head}</button>
                  <span class="muted small">{it.ids.length}</span>
                </td>
              </tr>
            {:else}
            {@const r = it.row}
            <tr class="click" onclick={() => rowClick(r)} class:blocked={r.gesperrt} class:picked={picked.has(r.id)}
              draggable={grouping ? 'true' : undefined} ondragstart={grouping ? (e) => dragRow(e, r) : null}>
              {#if grouping}<td class="pick" onclick={(e) => e.stopPropagation()}><input type="checkbox" checked={picked.has(r.id)}
                aria-label={r.bezeichnung} onchange={(e) => pick(r.id, e.currentTarget.checked)} /></td>{/if}
              {#each cfg.cols as c}
                <td class:num={c.num} class:clip={c.clip} style:padding-left={c.strong && it.depth ? `${12 + it.depth * 20}px` : null}>
                  {#if c.link && r[c.key]}<a href={c.link(r[c.key])} target="_blank" rel="noopener" onclick={(e) => e.stopPropagation()}>{r[c.key]}</a>
                  {:else if c.strong}<span class="withpic"><Photo id={r.foto_id} alt={r[c.key]} /><strong>{r[c.key] ?? ''}</strong></span>
                  {:else if c.roles}
                    {#if r.lieferant}<span class="chip copper">{t('addresses.is_supplier')}</span>{/if}
                    {#if r.hersteller}<span class="chip">{t('addresses.is_manufacturer')}</span>{/if}
                    {#if r.kunde}<span class="chip">{t('addresses.is_customer')}</span>{/if}
                    {#if r.gesperrt}<span class="chip warn">{t('addresses.blocked')}</span>{/if}
                  {:else}{r[c.key] ?? ''}{/if}
                </td>
              {/each}
            </tr>
            {/if}
          {/each}
        </tbody>
      </table>
    </div>
  {:else}
    <p class="empty">{t('common.nothing')}</p>
  {/if}
</div>
</div>

{#if kind === 'addresses'}
  <AddressDialog bind:open={adrOpen} id={editId} defaults={presets[role] ?? {}} onsaved={adrDone} ondeleted={adrDone} />
{:else}
  <FormDialog bind:open title={editId ? t('common.edit') : t('common.new')} fields={cfg.fields} {values} onsave={save} ondelete={editId ? del : null} extra={kind === 'packages' && editId && open ? pics : null}
    width={kind === 'knowledge' ? 1000 : 560} />
  <KnowledgePage bind:this={kp} bind:open={pageOpen} onedit={(p) => edit({ id: p.id })} />
  {#if grp}
    <FormDialog bind:open={assignOpen} title={tg('family_assign', { n: picked.size })} values={{ family: family || '' }} saveLabel={tg('family_assign_do')}
      fields={[{ key: 'family', label: tg('family'), wide: true, suggest: familyPaths, hint: tg('family_assign_hint') }]} onsave={(v) => assignFamily(v.family)} />
    <FormDialog bind:open={renameOpen} title={tg('family_rename')} values={{ to: family }} saveLabel={tg('family_rename_do')}
      fields={[{ key: 'to', label: tg('family_new_path'), wide: true, suggest: familyPaths, hint: tg('family_rename_hint') }]} onsave={renameFamily} />
  {/if}
  {#snippet pics()}<PhotoManager kind="package" id={editId} label={t('photos.title')} onchange={load} />{/snippet}
{/if}

<style>
  .wrap.withtree { display: grid; grid-template-columns: 240px minmax(360px, 1fr); height: 100%; min-height: 0; }
  .withtree > .page { overflow: auto; min-height: 0; max-width: none; }
  .tree { padding: var(--s3) var(--s2); border-right: 1px solid var(--line); background: var(--silk); }
  .all { width: 100%; text-align: left; border: 0; background: none; padding: 4px var(--s2) 4px 22px; border-radius: var(--r-s); cursor: pointer; }
  .all.sel { background: var(--copper-tint); font-weight: 700; }
  th.pick, td.pick { width: 28px; }
  tr.picked td { background: var(--copper-tint); }
  tr.group td { background: var(--silk); border-top: 1px solid var(--line-2); padding-top: 6px; padding-bottom: 6px; }
  tr.group.none td { color: var(--ink-3); }
  tr.group:global(.over) td { background: var(--copper-tint); outline: 1px dashed var(--copper); }
  .grp { border: 0; background: none; font: inherit; font-weight: 700; cursor: pointer; padding: 0; margin-right: var(--s2); }
  .grp:hover { text-decoration: underline; }
  .dndhint { margin: var(--s3) var(--s2) 0; }
  .crumbs { margin: calc(-1 * var(--s3)) 0 0; }
  @media (max-width: 900px) { .wrap.withtree { grid-template-columns: 1fr; } .tree { display: none; } }
  .page { padding: var(--s5); display: grid; gap: var(--s4); align-content: start; max-width: 1400px; }
  .head { display: flex; gap: var(--s4); align-items: center; flex-wrap: wrap; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 6px var(--s3); cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; font-weight: 700; }
  .clip { max-width: 520px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  tr.blocked td { color: var(--ink-3); text-decoration: line-through; }
  .chip { margin-left: 4px; }
  .withpic { display: inline-flex; gap: var(--s2); align-items: center; }
</style>
