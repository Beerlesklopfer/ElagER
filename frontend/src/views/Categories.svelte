<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { untrack } from 'svelte';
  // Category tree (tree_typ): every part needs one; here it is created, renamed, moved and deleted.
  import { api, qs } from '../lib/api.js';
  import Photo from '../components/Photo.svelte';
  import PartPopup from '../components/PartPopup.svelte';
  import { t } from '../lib/i18n.svelte.js';
  import { askDelete } from '../lib/confirm.svelte.js';
  import { qty } from '../lib/format.js';
  import { go } from '../lib/router.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { loadLookups } from '../lib/lookups.svelte.js';
  import TypeTree from '../components/TypeTree.svelte';
  import FormDialog from '../components/FormDialog.svelte';

  let tree = $state([]);
  let sel = $state(null);
  let q = $state('');
  let open = $state(false);
  let editId = $state(null);
  let values = $state({});

  async function load() {
    try { tree = await loadLookups(); } catch (e) { fail(e); }
  }
  $effect(() => { load(); });

  // parts of the selected category (subcategories included, as the backend filter does)
  let parts = $state(null);
  // part opened on the right without leaving the category page
  let openPart = $state(null);
  let partsFor = null;
  function fetchParts(id) {
    partsFor = id;
    if (id === null) return;
    api.get(`/parts${qs({ typ: id, limit: 500 })}`)
      .then((r) => { if (partsFor === id) parts = r; })
      .catch((e) => { if (partsFor === id) fail(e); });
  }
  const reloadParts = () => fetchParts(sel);
  $effect(() => {
    const id = sel;
    parts = null;
    fetchParts(id);
  });

  // id → node and id → path (for breadcrumbs and the parent choice)
  const index = $derived.by(() => {
    const m = new Map();
    const walk = (nodes, path) => {
      for (const n of nodes) {
        const p = [...path, n];
        m.set(n.id, { node: n, path: p });
        walk(n.children, p);
      }
    };
    walk(tree, []);
    return m;
  });
  const current = $derived(sel !== null ? index.get(sel) : null);

  // filter: keep nodes whose name matches, plus their ancestors
  function filtered(nodes, needle) {
    if (!needle) return nodes;
    const out = [];
    for (const n of nodes) {
      const kids = filtered(n.children, needle);
      if (kids.length || n.bezeichnung.toLowerCase().includes(needle)) out.push({ ...n, children: kids });
    }
    return out;
  }
  const shown = $derived(filtered(tree, q.trim().toLowerCase()));
  const count = $derived(index.size);

  // a category cannot move below itself or one of its children
  function parentOptions(self) {
    const out = [];
    for (const [id, { path }] of index) {
      if (self !== null && path.some((n) => n.id === self)) continue;
      out.push({ value: id, label: path.map((n) => n.bezeichnung).join(' › ') });
    }
    return out.sort((a, b) => a.label.localeCompare(b.label));
  }

  const fields = $derived([
    { key: 'bezeichnung', label: t('common.name'), required: true, wide: true },
    { key: 'id_id', label: t('categories.parent'), type: 'select', numeric: true, options: parentOptions(editId), wide: true },
  ]);

  function create(parent) {
    editId = null;
    values = { id_id: parent };
    open = true;
  }
  async function edit() {
    try { values = await api.get(`/t/tree_typ/${sel}`); editId = sel; open = true; } catch (e) { fail(e); }
  }
  async function save(v) {
    try {
      if (editId) await api.put(`/t/tree_typ/${editId}`, v);
      else sel = (await api.post('/t/tree_typ', v)).id;
      toast(t('common.saved'));
      await load();
    } catch (e) { dlgError = e.message; throw e; }
  }
  async function del() {
    if (!(await askDelete(values.bezeichnung))) return;
    try {
      await api.del(`/t/tree_typ/${editId}`);
      toast(t('common.deleted'));
      open = false;
      sel = null;
      await load();
    } catch (e) { dlgError = e.message; }
  }
  // errors show inside the open dialog (a toast would sit behind its backdrop)
  let dlgError = $state(null);
  $effect(() => { if (open) untrack(() => (dlgError = null)); });
</script>

<div class="layout">
  <aside class="tree">
    <header class="head">
      <h1>{t('categories.title')}</h1>
      <button class="btn primary small" onclick={() => create(null)}>{t('categories.new_top')}</button>
    </header>
    <input type="search" bind:value={q} placeholder={t('common.filter')} aria-label={t('common.filter')} />
    <div class="scroll">
      {#if shown.length}
        <TypeTree nodes={shown} selected={sel} onselect={(id) => (sel = id)} expandAll={!!q.trim()} />
      {:else}
        <p class="empty">{count ? t('common.nothing') : t('categories.empty')}</p>
      {/if}
    </div>
    <footer class="muted small">{t('categories.count', { n: count })}</footer>
  </aside>

  <section class="detail">
    {#if current}
      <nav class="crumbs muted small" aria-label={t('categories.parent')}>
        {#each current.path.slice(0, -1) as n}
          <button class="link" onclick={() => (sel = n.id)}>{n.bezeichnung}</button><span aria-hidden="true">›</span>
        {/each}
      </nav>
      <h2>{current.node.bezeichnung}</h2>
      <dl class="facts">
        <dt>{t('categories.parts_direct')}</dt><dd>{qty(current.node.anzahl)}</dd>
        <dt>{t('categories.parts_total')}</dt><dd>{qty(current.node.anzahl_gesamt)}</dd>
        <dt>{t('categories.children')}</dt><dd>{current.node.children.length}</dd>
      </dl>
      <div class="actions">
        <button class="btn" onclick={edit}>{t('common.edit')}</button>
        <button class="btn" onclick={() => create(sel)}>{t('categories.new_below')}</button>
        <button class="btn quiet" disabled={!current.node.anzahl_gesamt} onclick={() => go('parts', null, { typ: sel })}>{t('categories.show_parts')}</button>
      </div>
      {#if current.node.children.length}
        <h3>{t('categories.children')}</h3>
        <ul class="kids">
          {#each current.node.children as k (k.id)}
            <li><button class="link" onclick={() => (sel = k.id)}>{k.bezeichnung}</button> <span class="muted small">{qty(k.anzahl_gesamt)}</span></li>
          {/each}
        </ul>
      {/if}
      <h3>{t('categories.parts_list')}</h3>
      {#if parts === null}
        <p class="muted small">{t('common.loading')}</p>
      {:else if parts.rows.length}
        <table class="data">
          <thead><tr><th>{t('common.name')}</th><th>{t('parts.type')}</th><th class="num">{t('parts.variants_n')}</th><th class="num">{t('parts.stock')}</th></tr></thead>
          <tbody>
            {#each parts.rows as p (p.id)}
              <tr class="click" class:sel={p.id === openPart} onclick={() => (openPart = p.id)}>
                <td><div class="namecell"><Photo id={p.foto_id} alt={p.bezeichnung} /><div><strong>{p.bezeichnung}</strong>{#if p.unter_min > 0} <span class="chip warn">min</span>{/if}
                  {#if p.info}<div class="small muted clip">{p.info}</div>{/if}</div></div></td>
                <td class="muted">{p.typ ?? ''}</td>
                <td class="num">{p.varianten}</td>
                <td class="num mono">{qty(p.menge)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#if parts.total > parts.rows.length}<p class="muted small">{t('categories.parts_more', { n: parts.rows.length, total: parts.total })}</p>{/if}
      {:else}
        <p class="muted small">{t('categories.parts_none')}</p>
      {/if}
    {:else}
      <p class="empty">{t('categories.pick')}</p>
    {/if}
  </section>
</div>

<PartPopup id={openPart} onclose={() => (openPart = null)} onchange={reloadParts} />

<FormDialog bind:open title={editId ? t('common.edit') : t('categories.new')} {fields} {values} onsave={save} ondelete={editId ? del : null} error={dlgError} />

<style>
  .layout { display: grid; grid-template-columns: minmax(280px, 380px) 1fr; height: 100%; min-height: 0; }
  .tree { display: grid; grid-template-rows: auto auto 1fr auto; gap: var(--s3); padding: var(--s4) var(--s3); border-right: 1px solid var(--line); background: var(--silk); min-height: 0; }
  .head { display: flex; align-items: center; gap: var(--s3); justify-content: space-between; }
  .head h1 { margin: 0; }
  .scroll { overflow: auto; min-height: 0; }
  .detail { padding: var(--s5); display: grid; gap: var(--s3); align-content: start; max-width: 1100px; overflow: auto; min-height: 0; }
  .namecell { display: flex; gap: var(--s2); align-items: center; }
  .clip { max-width: 48ch; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  tr.click { cursor: pointer; }
  .detail h2 { margin: 0; }
  .crumbs { display: flex; gap: var(--s2); flex-wrap: wrap; min-height: 1.2em; }
  .link { border: 0; background: none; padding: 0; color: var(--copper-ink, var(--copper)); cursor: pointer; text-decoration: underline; }
  .facts { display: grid; grid-template-columns: max-content auto; gap: var(--s1) var(--s4); margin: 0; }
  .facts dt { color: var(--ink-3); }
  .facts dd { margin: 0; font-variant-numeric: tabular-nums; }
  .actions { display: flex; gap: var(--s2); flex-wrap: wrap; }
  .kids { margin: 0; padding-left: var(--s4); display: grid; gap: 2px; }
  h3 { margin: var(--s3) 0 0; font-size: 1rem; }
</style>
