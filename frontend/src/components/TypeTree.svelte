<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { untrack } from 'svelte';
  import TypeTree from './TypeTree.svelte';
  // expandAll: everything open (e.g. while a filter is active)
  // ondropnode(id, event): something dropped on a node (package families)
  let { nodes, selected, onselect, depth = 0, expandAll = false, ondropnode = null } = $props();
  let over = $state(null);
  let openIds = $state(new Set());
  const holds = (n, id) => n.children.some((c) => c.id === id || holds(c, id));
  // the selected node becomes visible: its ancestors open once per selection
  // (also when the node only appears after a reload), later closing stays
  let handledFor;
  $effect(() => {
    const sel = selected;
    if (sel === null || sel === undefined || sel === '' || sel === handledFor) return;
    if (!nodes.some((n) => n.id === sel || holds(n, sel))) return;
    handledFor = sel;
    const add = nodes.filter((n) => holds(n, sel) && !untrack(() => openIds).has(n.id));
    if (add.length) openIds = new Set([...untrack(() => openIds), ...add.map((n) => n.id)]);
  });
  const isOpen = (id) => expandAll || openIds.has(id);
  const toggle = (id) => {
    const s = new Set(openIds);
    s.has(id) ? s.delete(id) : s.add(id);
    openIds = s;
  };
</script>

<ul class:root={depth === 0}>
  {#each nodes as n (n.id)}
    <li>
      <div class="node" class:sel={selected === n.id} class:over={over === n.id} style:padding-left={`${depth * 14 + 4}px`}
        role="treeitem" aria-selected={selected === n.id}
        ondragover={ondropnode ? (e) => { e.preventDefault(); over = n.id; } : null}
        ondragleave={ondropnode ? () => (over = null) : null}
        ondrop={ondropnode ? (e) => { e.preventDefault(); over = null; ondropnode(n.id, e); } : null}>
        {#if n.children.length}
          <button class="tw" onclick={() => toggle(n.id)} aria-label="toggle" aria-expanded={isOpen(n.id)}>{isOpen(n.id) ? '▾' : '▸'}</button>
        {:else}<span class="tw"></span>{/if}
        <button class="label" onclick={() => onselect(n.id)}>
          <span class="grow">{n.bezeichnung}</span>
          <span class="n muted">{n.anzahl_gesamt}</span>
        </button>
      </div>
      {#if n.children.length && isOpen(n.id)}
        <TypeTree nodes={n.children} {selected} {onselect} {expandAll} {ondropnode} depth={depth + 1} />
      {/if}
    </li>
  {/each}
</ul>

<style>
  ul { list-style: none; margin: 0; padding: 0; }
  .node { display: flex; align-items: center; border-radius: var(--r-s); }
  .node.sel { background: var(--copper-tint); }
  .node.over { outline: 2px dashed var(--copper, #b8692e); outline-offset: -2px; }
  .node:hover { background: #eef2f0; }
  .node.sel:hover { background: var(--copper-tint); }
  .tw { width: 18px; flex: none; border: 0; background: none; color: var(--ink-3); cursor: pointer; padding: 0; font-size: 0.8rem; }
  .label { display: flex; flex: 1; min-width: 0; gap: var(--s2); border: 0; background: none; text-align: left; padding: 4px var(--s2) 4px 2px; cursor: pointer; }
  .sel .label { font-weight: 700; }
  .n { font-size: 0.8rem; font-variant-numeric: tabular-nums; }
</style>
