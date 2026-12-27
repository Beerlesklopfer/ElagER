<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // "Projektordner hochladen (ZIP)": the server unpacks the ZIP into a new project
  // folder and links it to the project. With a folder already linked it asks first:
  // only the link changes, the old folder stays. An empty default folder (ordner_leer)
  // is no folder here: the ZIP is unpacked into it.
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { uploadProjectZip, zipBlocked, zipResultText } from '../lib/projectzip.js';

  let { projectId, hasFolder = false, locked = false, onstored = null } = $props();
  let busy = $state(false);
  let progress = $state(0);
  let result = $state('');
  const blocked = $derived(locked ? t('revisions.locked') : zipBlocked());

  async function pick(e) {
    const f = e.currentTarget.files?.[0];
    e.currentTarget.value = '';
    if (!f || busy || blocked) return;
    let replaceLink = false;
    if (hasFolder) {
      if (!(await ask({ title: t('projectzip.replace_title'), text: t('projectzip.replace_text'), ok: t('projectzip.replace_ok') }))) return;
      replaceLink = true;
    }
    const id = projectId;
    busy = true; progress = 0; result = '';
    try {
      const r = await uploadProjectZip(id, f, { replaceLink, onProgress: (p) => (progress = p) });
      result = zipResultText(r);
      toast(result);
      onstored?.(r);
    } catch (err) { fail(err); } finally { busy = false; }
  }
</script>

<div class="zip">
  <label class="btn small upload" class:busy class:off={!!blocked} title={blocked ?? t('projectzip.hint')}>
    <span aria-live="polite">{busy ? (progress < 1 ? t('projectzip.busy', { p: Math.round(progress * 100) }) : t('projectzip.unpacking')) : t('projectzip.button')}</span>
    <input type="file" accept=".zip,application/zip" disabled={busy || !!blocked} onchange={pick} />
  </label>
  {#if busy}<progress max="1" value={progress}></progress>{/if}
  {#if blocked}<span class="muted small">{blocked}</span>{:else if result}<span class="muted small">{result}</span>{/if}
</div>

<style>
  .zip { display: flex; flex-wrap: wrap; gap: var(--s2); align-items: center; }
  .upload { position: relative; }
  .upload input { position: absolute; width: 1px; height: 1px; opacity: 0; overflow: hidden; }
  .upload:focus-within { outline: 2px solid var(--focus, currentColor); outline-offset: 2px; }
  .upload.busy, .upload.off { opacity: .6; }
  .upload.off { cursor: not-allowed; }
  progress { width: 160px; }
</style>
