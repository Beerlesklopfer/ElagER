<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!-- ECAD data of one variant, shown in the variants tree below its row and grouped
     by CAD program. EleLa keeps the symbol at the variant (Library + LibraryRef)
     and the footprints at the variant's package (gehause.LibraryRef,
     {"F1": "Lib:Fp", …}); 3D models come from the footprint files. CAD files
     linked directly to the variant (STEP, SolidCraft, GLB …) live in ElagER's
     table elager_cad and work for variants with or without package. -->
<script>
  import { untrack } from 'svelte';
  import { app } from '../lib/app.svelte.js';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import PathField from './PathField.svelte';
  import CadViewer from './CadViewer.svelte';

  const CAD_EXT = 'step,stp,sc,glb,stl,obj,wrl,fcstd,f3d';

  // `cad`: CAD data of the whole part, loaded once by the part view for all its
  // variant rows; `onsaved` reloads it, so every open variant shows the new state
  let { cad, variantId, onsaved } = $props();
  const v = $derived(cad?.variants.find((x) => x.variant_id === variantId) ?? null);
  // edit state: { symbol: 'Lib:Name', footprints: [{ slot: 'F1' | null, ref: 'Lib:Fp' }] }
  let edit = $state(null);
  let baseline = null;
  let saving = $state(false);
  // EleLa: Library and LibraryRef of a variant are VARCHAR(70)
  const MAXLEN = 70;
  // new file link and package choice (this component shows one variant)
  let addPath = $state('');
  let addNote = $state('');
  let adding = $state(false);
  let packageId = $state('');
  let viewing = $state(null); // path shown in the 3D viewer

  function initial(v) {
    return { symbol: v.symbol?.reference ?? '', footprints: v.footprints.map((f) => ({ slot: f.slot, ref: f.reference })) };
  }
  const fpList = (list) => list.map((f) => [f.slot, f.ref.trim()]).filter(([, r]) => r);
  const key = (e) => JSON.stringify([e.symbol.trim(), fpList(e.footprints)]);
  $effect(() => {
    if (!v) return;
    const init = initial(v);
    untrack(() => {
      // new data (own save, another variant with the same package): take it over
      // unless this variant has unsaved edits
      if (!edit || !baseline || key(edit) === key(baseline)) edit = init;
      baseline = init;
    });
  });

  const dirtySymbol = $derived(!!v && !!edit && edit.symbol.trim() !== (v.symbol?.reference ?? ''));
  const dirtyFootprints = $derived(
    !!v && !!edit && JSON.stringify(fpList(edit.footprints)) !== JSON.stringify(v.footprints.map((f) => [f.slot, f.reference])),
  );
  // the same package may serve several variants of this part
  const sharing = $derived(v?.gehause_id ? cad.variants.filter((w) => w.gehause_id === v.gehause_id).length : 0);

  /** gehause.LibraryRef with the edited footprints: only the F<n> keys are replaced,
   *  every other key stays; kept footprints keep their slot, new ones get a free F<n>. */
  function packageRef() {
    const obj = {};
    for (const [k, val] of Object.entries(v.package_ref ?? {})) {
      if (/^F\d+$/.test(k) && (typeof val === 'string' || val === null)) continue;
      obj[k] = val;
    }
    const list = edit.footprints.map((f) => ({ slot: f.slot, ref: f.ref.trim() })).filter((f) => f.ref);
    const used = new Set([...Object.keys(obj), ...list.map((f) => f.slot).filter(Boolean)]);
    let n = 1;
    for (const f of list) {
      if (!f.slot) {
        while (used.has(`F${n}`)) n++;
        f.slot = `F${n}`;
        used.add(f.slot);
      }
      obj[f.slot] = f.ref;
    }
    return Object.keys(obj).length ? obj : null;
  }

  async function save() {
    let library = null;
    let libraryref = null;
    if (dirtySymbol) {
      const s = edit.symbol.trim();
      const i = s.indexOf(':');
      library = (i >= 0 ? s.slice(0, i).trim() : '') || null;
      libraryref = (i >= 0 ? s.slice(i + 1).trim() : s) || null;
      if ((library ?? '').length > MAXLEN || (libraryref ?? '').length > MAXLEN) {
        fail(t('cad.too_long', { n: MAXLEN }));
        return;
      }
    }
    saving = true;
    try {
      if (dirtySymbol) await api.put(`/variants/${v.variant_id}`, { library, libraryref });
      if (dirtyFootprints && v.gehause_id) await api.put(`/t/gehause/${v.gehause_id}`, { libraryref: packageRef() });
      toast(t('common.saved'));
      baseline = null;
      edit = null;
      await onsaved?.();
    } catch (err) { fail(err); } finally { saving = false; }
  }

  const fileName = (p) => p.split(/[\\/]/).pop();
  const scOpens = (p) => /\.(sc|step|stp)$/i.test(p);

  async function addFile(v) {
    const path = addPath.trim();
    if (!path) return;
    adding = true;
    try {
      await api.post(`/variants/${v.variant_id}/cad-files`, { path, bemerkung: addNote.trim() || null });
      toast(t('cad.linked'));
      addPath = ''; addNote = '';
      await onsaved?.();
    } catch (err) { fail(err); } finally { adding = false; }
  }

  async function removeFile(f) {
    if (!(await ask({ title: t('cad.unlink'), text: t('cad.confirm_unlink', { name: fileName(f.path) }), ok: t('cad.unlink'), danger: true }))) return;
    try {
      await api.del(`/cad-files/${f.id}`);
      toast(t('cad.unlinked'));
      await onsaved?.();
    } catch (err) { fail(err); }
  }

  async function openSolidCraft(path) {
    try { const r = await api.post('/open-solidcraft', { path }); toast(t('cadview.sc_opened', { file: r.opened })); } catch (err) { fail(err); }
  }

  async function setPackage(v) {
    if (!packageId) return;
    try {
      await api.put(`/variants/${v.variant_id}`, { gehause_id: Number(packageId) });
      toast(t('common.saved'));
      packageId = '';
      await onsaved?.();
    } catch (err) { fail(err); }
  }
  // load the package list once (an empty list must not trigger reloading forever)
  let lookupsTried = false;
  $effect(() => {
    if (lookupsTried || untrack(() => lookups.packages.length)) return;
    lookupsTried = true;
    loadLookups().catch(() => {});
  });

  function fileStatus(f) {
    // existence is only checked inside the released document folders
    if (!f.allowed) return { cls: 'warn', text: t('cad.not_released') };
    return f.exists ? { cls: 'ok', text: t('cad.found') } : { cls: 'bad', text: t('cad.missing') };
  }

  function libStatus(item) {
    if (!cad?.resolved) return { cls: '', text: t('cad.unchecked') };
    if (!item.library) return { cls: 'warn', text: t('cad.no_library') };
    if (!item.library_known) return { cls: 'bad', text: t('cad.library_unknown') };
    return item.found ? { cls: 'ok', text: t('cad.found') } : { cls: 'bad', text: t('cad.missing') };
  }
</script>

{#if !cad || !edit}
  <p class="muted">…</p>
{:else}
  {#if !cad.resolved}
    <p class="muted small">{cad.kicad_config === null ? t('cad.no_kicad') : t('cad.unchecked_hint')}</p>
  {/if}
  {#if v}
    {@const e = edit}
    <section class="variant">
      <div class="app">
        <h4>KiCad</h4>
        <div class="grid">
          <label for="sym-{v.variant_id}">{t('cad.symbol')}</label>
          <div class="field">
            <input id="sym-{v.variant_id}" class="mono" placeholder="Library:Symbol" maxlength={2 * MAXLEN + 1} bind:value={e.symbol} />
            {#if v.symbol && !dirtySymbol}
              {@const st = libStatus(v.symbol)}
              <span class="chip {st.cls}">{st.text}</span>
              {#if v.symbol.file}<div class="path mono small muted">{v.symbol.file}</div>{/if}
            {/if}
          </div>

          <span class="lbl">{t('cad.footprints')}</span>
          <div class="field">
            {#if !v.gehause_id}
              <p class="muted small">{t('cad.no_package')}</p>
              {#if lookups.packages.length}
                <div class="row">
                  <select bind:value={packageId} aria-label={t('cad.choose_package')}>
                    <option value="">{t('cad.pick_package')}</option>
                    {#each lookups.packages as p (p.id)}<option value={String(p.id)}>{p.bezeichnung}</option>{/each}
                  </select>
                  <button class="btn small" disabled={!packageId} onclick={() => setPackage(v)}>{t('cad.choose_package')}</button>
                </div>
              {/if}
            {:else}
              <p class="muted small">
                {t('cad.at_package', { name: v.gehause ?? `#${v.gehause_id}` })}{#if sharing > 1} {t('cad.shared', { n: sharing })}{/if}
              </p>
              {#each e.footprints as fp, i}
                {@const f = !dirtyFootprints ? v.footprints[i] : null}
                <div class="fp">
                  <div class="row">
                    <span class="slot mono">{fp.slot ?? '+'}</span>
                    <input class="mono" placeholder="Library:Footprint" bind:value={fp.ref} aria-label="{t('cad.footprint')} {fp.slot ?? ''}" />
                    {#if f}{@const st = libStatus(f)}<span class="chip {st.cls}">{st.text}</span>{/if}
                    <button class="btn small quiet danger" onclick={() => e.footprints.splice(i, 1)} aria-label={t('common.delete')}>✕</button>
                  </div>
                  {#if f?.file}<div class="path mono small muted">{f.file}</div>{/if}
                  {#if f?.found}
                    <div class="models">
                      <span class="small">{t('cad.models')}</span>
                      {#if !f.models.length}
                        <span class="chip warn">{t('cad.no_model')}</span>
                      {:else}
                        <ul>
                          {#each f.models as m}
                            <li>
                              <span class="chip {m.found ? 'ok' : 'bad'}">{m.found ? t('cad.found') : m.file ? t('cad.missing') : t('cad.unresolved')}</span>
                              <span class="mono small" title={m.file ?? ''}>{m.path}</span>
                              {#if m.found && m.viewable && m.allowed}
                                <button class="btn small" onclick={() => (viewing = m.file)}>{t('cad.view3d')}</button>
                              {/if}
                            </li>
                          {/each}
                        </ul>
                      {/if}
                    </div>
                  {/if}
                </div>
              {/each}
              <div><button class="btn small" onclick={() => e.footprints.push({ slot: null, ref: '' })}>{t('cad.add_footprint')}</button></div>
            {/if}
          </div>
        </div>
        {#if dirtySymbol || dirtyFootprints}
          <div class="actions">
            <button class="btn primary" disabled={saving} onclick={save}>{t('common.save')}</button>
            <button class="btn quiet" onclick={() => (edit = initial(v))}>{t('common.discard')}</button>
          </div>
        {/if}
      </div>

      <div class="app">
        <h4>{t('cad.files')}</h4>
        {#if !cad.files_available}
          <p class="muted small">{cad.extension_version == null ? t('cad.files_no_extension') : t('cad.files_pending')}</p>
        {:else}
          <p class="muted small">{t('cad.files_hint')}</p>
          {#if !v.files.length}
            <p class="muted small">{t('cad.no_files')}</p>
          {:else}
            <ul class="files">
              {#each v.files as f (f.id)}
                {@const st = fileStatus(f)}
                <li>
                  <span class="chip copper">{f.kind}</span>
                  <span class="chip {st.cls}">{st.text}</span>
                  <span class="mono small fname" title={f.path}>{f.path}</span>
                  {#if f.bemerkung}<span class="muted small">{f.bemerkung}</span>{/if}
                  <span class="grow"></span>
                  {#if f.viewable && f.allowed}
                    <button class="btn small" onclick={() => (viewing = f.path)}>{t('cad.view3d')}</button>
                  {/if}
                  {#if f.exists && f.allowed && app.info?.local && scOpens(f.path)}
                    <button class="btn small" onclick={() => openSolidCraft(f.path)}>{t('cad.solidcraft')}</button>
                  {/if}
                  <button class="btn small quiet danger" onclick={() => removeFile(f)} aria-label={t('cad.unlink')} title={t('cad.unlink')}>✕</button>
                </li>
              {/each}
            </ul>
          {/if}
          <div class="add">
            <div class="addpath"><PathField bind:value={addPath} mode="file" ext={CAD_EXT} /></div>
            <input class="note" placeholder={t('cad.note')} aria-label={t('cad.note')} bind:value={addNote} />
            <button class="btn small primary" disabled={!addPath.trim() || adding} onclick={() => addFile(v)}>{t('cad.add_file')}</button>
          </div>
        {/if}
      </div>
    </section>
  {/if}
{/if}

<CadViewer bind:path={viewing} />

<style>
  .variant { display: grid; gap: var(--s2); padding: var(--s2) 0 var(--s2) var(--s5); }
  h4 { margin: 0 0 var(--s2); font-size: 0.95rem; color: var(--ink-2); }
  .app { padding-left: var(--s3); border-left: 3px solid var(--line-2); }
  .grid { display: grid; grid-template-columns: max-content minmax(0, 1fr); gap: var(--s2) var(--s4); align-items: start; }
  .grid > label, .lbl { padding-top: 6px; color: var(--ink-2); }
  .field { display: grid; gap: 4px; justify-items: start; }
  .field > input { width: min(100%, 64ch); }
  .fp { display: grid; gap: 2px; width: 100%; }
  .row { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .row input { width: min(100%, 64ch); flex: 1 1 auto; }
  .slot { color: var(--ink-3); width: 2.2em; }
  .path { word-break: break-all; padding-left: 2.2em; }
  .field > .path { padding-left: 0; }
  .models { display: grid; gap: 2px; padding-left: 2.2em; }
  .models ul { margin: 0; padding: 0; list-style: none; display: grid; gap: 2px; }
  .models li { display: flex; gap: var(--s2); align-items: baseline; word-break: break-all; }
  .actions { display: flex; gap: var(--s2); margin-top: var(--s2); }
  .app + .app { margin-top: var(--s3); }
  .files { margin: 0 0 var(--s2); padding: 0; list-style: none; display: grid; gap: 4px; }
  .files li { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .fname { word-break: break-all; }
  .grow { flex: 1 1 auto; }
  .add { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .addpath { flex: 1 1 40ch; min-width: 0; }
  .note { width: 20ch; }
</style>
