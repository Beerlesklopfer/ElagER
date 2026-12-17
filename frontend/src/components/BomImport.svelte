<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Bill of materials import: straight from the KiCad schematic (project folder or
  // uploaded .kicad_sch) or from a KiCad BOM export (CSV/TSV). Preview, then import.
  import { untrack } from 'svelte';
  import Modal from './Modal.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { app } from '../lib/app.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  // line: main or a variant, whose BOM is imported; folder: the line's files
  // (a variant: the read-only copy of its branch head)
  let { open = $bindable(false), projectId, folder = null, line = 'main', ondone } = $props();
  const variant = $derived(line && line !== 'main' ? line : null);

  const canFolder = $derived(Boolean(folder && app.info?.files_enabled));
  let source = $state('folder'); // folder | file | csv
  let schematics = $state([]); // .kicad_sch in the project folder
  let schematic = $state('');
  let csv = $state(''); // pasted into the CSV tab
  let text = $state(''); // uploaded .kicad_sch content
  let fileCsv = $state(''); // uploaded CSV/TSV content (kept apart from the pasted text)
  let fileName = $state('');
  let fileInput = $state(null);
  let replace = $state(false);
  let preview = $state(null);
  let busy = $state(false);

  // Every opening (or another project) starts clean: nothing left over from last time.
  $effect(() => {
    if (!open) return;
    void projectId;
    untrack(() => {
      preview = null; csv = ''; text = ''; fileCsv = ''; fileName = ''; replace = false;
      if (fileInput) fileInput.value = '';
      source = canFolder ? 'folder' : 'file';
    });
  });
  // Offer the schematics found in the project folder; the one named like the project file first.
  $effect(() => {
    if (!open || !canFolder) return;
    api.get(`/files${qs({ path: folder, find: true })}`)
      .then((r) => {
        const pros = new Set(r.entries.filter((e) => e.name.endsWith('.kicad_pro')).map((e) => e.rel.replace(/\.kicad_pro$/, '')));
        schematics = r.entries
          .filter((e) => e.name.endsWith('.kicad_sch') && !/(^|[\\/])(\.history|[^\\/]*-backups)([\\/]|$)/.test(e.rel))
          .sort((a, b) => Number(pros.has(b.rel.replace(/\.kicad_sch$/, ''))) - Number(pros.has(a.rel.replace(/\.kicad_sch$/, ''))) || a.rel.localeCompare(b.rel));
        if (!schematics.some((s) => s.path === schematic)) schematic = schematics[0]?.path ?? '';
      })
      .catch(() => { schematics = []; });
  });

  async function readFile(e) {
    const f = e.currentTarget.files?.[0];
    if (!f) return;
    const content = await f.text();
    fileName = f.name; preview = null;
    if (f.name.toLowerCase().endsWith('.kicad_sch') || content.trimStart().startsWith('(kicad_sch')) { text = content; fileCsv = ''; }
    else { fileCsv = content; text = ''; }
  }
  const body = $derived(
    source === 'folder' ? { schematic } :
    source === 'file' ? (text ? { schematic_text: text } : { csv: fileCsv }) :
    { csv }
  );
  const ready = $derived(source === 'folder' ? Boolean(schematic) : source === 'file' ? Boolean(text || fileCsv.trim()) : Boolean(csv.trim()));

  async function run(dry) {
    if (!ready) return;
    busy = true;
    try {
      const r = await api.post(`/projects/${projectId}/bom`, { ...body, replace, dry_run: dry, line: variant });
      if (dry) preview = r;
      else {
        toast(t('projects.import_result', { n: r.imported, m: r.matched }));
        open = false;
        ondone?.();
      }
    } catch (err) { fail(err); } finally { busy = false; }
  }
  function pick(s) { source = s; preview = null; }
</script>

<Modal bind:open title={variant ? t('variants.import_bom', { line: variant }) : t('projects.import_bom')} width={860}>
  <div class="seg" role="tablist" aria-label={t('bom.source')}>
    {#if canFolder}<button role="tab" aria-selected={source === 'folder'} class:on={source === 'folder'} onclick={() => pick('folder')}>{t('bom.from_folder')}</button>{/if}
    <button role="tab" aria-selected={source === 'file'} class:on={source === 'file'} onclick={() => pick('file')}>{t('bom.from_file')}</button>
    <button role="tab" aria-selected={source === 'csv'} class:on={source === 'csv'} onclick={() => pick('csv')}>{t('bom.from_csv')}</button>
  </div>

  {#if source === 'folder'}
    {#if schematics.length}
      <label class="field">{t('bom.schematic')}
        <select bind:value={schematic} onchange={() => (preview = null)}>
          {#each schematics as s (s.path)}<option value={s.path}>{s.rel}</option>{/each}
        </select>
      </label>
      <p class="muted small">{t('bom.folder_hint')}</p>
    {:else}
      <p class="muted">{t('bom.no_schematic')}</p>
    {/if}
  {:else if source === 'file'}
    <p class="muted small">{t('bom.file_hint')}</p>
    <input type="file" bind:this={fileInput} accept=".kicad_sch,.csv,.tsv,.txt,text/csv" onchange={readFile} />
    {#if fileName}<p class="small">{fileName} · {text ? t('bom.is_schematic') : t('bom.is_csv')}</p>{/if}
  {:else}
    <p class="muted small">{t('projects.import_hint')}</p>
    <textarea rows="8" class="mono" bind:value={csv} oninput={() => (preview = null)}></textarea>
  {/if}

  <label class="row small"><input type="checkbox" bind:checked={replace} />{t('projects.import_replace')}</label>
  {#if preview}
    <p><strong>{t('projects.import_result', { n: preview.lines.length, m: preview.matched })}</strong></p>
    {#if preview.warnings?.length}
      <ul class="warn small">{#each preview.warnings as w}<li>{w}</li>{/each}</ul>
    {/if}
    <div class="scroll prev">
      <table class="data">
        <thead><tr><th>{t('projects.designator')}</th><th>{t('projects.value')}</th><th>{t('projects.package')}</th><th>MPN</th><th>{t('projects.matched_by')}</th></tr></thead>
        <tbody>
          {#each preview.lines as l}
            <tr class:nomatch={!l.bauteil_id} class:partial={l.bauteil_id && !l.variante_id}>
              <td class="mono">{l.symbol}</td><td>{l.wert}</td><td class="muted small">{l.gehause}</td><td class="mono small">{l.mpn}</td>
              <td>{#if l.bauteil_id}<a href={`#/parts/${l.bauteil_id}`} target="_blank">{l.match_by}</a>{:else}—{/if}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn" type="button" onclick={() => run(true)} disabled={busy || !ready}>{t('projects.import_preview')}</button>
    <button class="btn primary" type="button" onclick={() => run(false)} disabled={busy || !preview}>{t('projects.import_run')}</button>
  {/snippet}
</Modal>

<style>
  textarea { width: 100%; font-size: 0.82rem; }
  .prev { max-height: 320px; border: 1px solid var(--line); }
  tr.nomatch td { color: var(--ink-3); }
  tr.partial td:last-child { background: var(--amber-tint); }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; justify-self: start; }
  .seg button { border: 0; background: var(--silk); padding: 4px 10px; cursor: pointer; color: var(--ink-2); }
  .seg button + button { border-left: 1px solid var(--line-2); }
  .seg button.on { background: var(--mask); color: #fff; }
  .field { display: grid; gap: 4px; }
  .warn { margin: 0; padding: var(--s2) var(--s2) var(--s2) var(--s5); background: var(--amber-tint); border-radius: var(--r-s); }
</style>
