<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script module>
  // Several managers may be on screen (part and its variants): Ctrl+V outside a
  // text field goes to the one used last, otherwise to the first one shown.
  const mounted = [];
  let last = null;
</script>

<script>
  // Pictures of one row (part, variant, package …): add from a file, by
  // dragging, or from the clipboard (Ctrl+V or the button); make one the main
  // picture; delete. Formats EleLa cannot show (WebP, AVIF …) become PNG here.
  import { onMount } from 'svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { askDelete } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import Photo from './Photo.svelte';

  // note: shown while the row has no picture of its own (e.g. a box using its template's)
  let { kind, id, label = '', onchange = null, note = '' } = $props();
  let photos = $state([]);
  let busy = $state(false);
  let over = $state(false);
  let fileEl = $state();
  let root = $state();
  const me = {};
  // navigator.clipboard.read needs HTTPS or localhost; Ctrl+V works everywhere
  const canRead = typeof navigator !== 'undefined' && !!navigator.clipboard?.read && window.isSecureContext;

  let loadedFor = '';
  async function load() {
    const want = `${kind}/${id}`;
    try { const r = await api.get(`/photos/${want}`); if (want === `${kind}/${id}`) { photos = r; loadedFor = want; } } catch (e) { fail(e); }
  }
  $effect(() => { if (`${kind}/${id}` !== loadedFor) load(); });

  const OK_TYPES = ['image/jpeg', 'image/png', 'image/gif', 'image/bmp'];
  // Pictures in another format are redrawn as PNG.
  async function asStorable(blob) {
    if (OK_TYPES.includes(blob.type)) return blob;
    const bmp = await createImageBitmap(blob).catch(() => null);
    if (!bmp) throw new Error(t('photos.not_image'));
    const c = document.createElement('canvas');
    c.width = bmp.width; c.height = bmp.height;
    c.getContext('2d').drawImage(bmp, 0, 0);
    return await new Promise((res, rej) => c.toBlob((b) => (b ? res(b) : rej(new Error(t('photos.not_image')))), 'image/png'));
  }

  async function upload(blobs) {
    const list = [...blobs].filter((b) => b && (b.type?.startsWith('image/') || !b.type));
    if (!list.length) { toast(t('photos.not_image')); return; }
    busy = true;
    const key = `${kind}/${id}`;
    try {
      for (const b of list) {
        const data = await asStorable(b);
        const file = b.name && b.name !== 'image.png' ? b.name : '';
        const q = file ? `?file=${encodeURIComponent(file)}` : '';
        const r = await api.upload(`/photos/${key}${q}`, data);
        if (key === `${kind}/${id}`) photos = r.photos;
      }
      toast(t('photos.added', { n: list.length }));
      onchange?.();
    } catch (e) { fail(e); } finally { busy = false; }
  }

  async function fromClipboard() {
    try {
      const items = await navigator.clipboard.read();
      const blobs = [];
      for (const it of items) {
        const type = it.types.find((x) => x.startsWith('image/'));
        if (type) blobs.push(await it.getType(type));
      }
      if (!blobs.length) { toast(t('photos.clipboard_empty')); return; }
      await upload(blobs);
    } catch (e) {
      // denied or not offered by the browser: Ctrl+V still works
      if (e?.name === 'NotAllowedError') toast(t('photos.clipboard_denied')); else fail(e);
    }
  }

  function clipImages(e) {
    return [...(e.clipboardData?.items ?? [])].filter((i) => i.kind === 'file' && i.type.startsWith('image/')).map((i) => i.getAsFile()).filter(Boolean);
  }
  function onPaste(e) {
    const imgs = clipImages(e);
    if (!imgs.length) return;
    e.preventDefault();
    e.stopPropagation();
    last = me;
    upload(imgs);
  }
  onMount(() => {
    mounted.push(me);
    // Ctrl+V anywhere (the manager itself handles its own paste)
    const onWin = (e) => {
      if (busy || e.defaultPrevented) return;
      const target = last && mounted.includes(last) ? last : mounted[0];
      if (target !== me) return;
      const el = document.activeElement;
      // a paste into another dialog (stock booking …) is not meant for these pictures
      const dlg = el?.closest?.('dialog[open]');
      if (dlg && !dlg.contains(root)) return;
      // in a text field only a picture without text (e.g. a screenshot), text pastes normally
      const typing = el && (el.isContentEditable || (el.matches?.('input, textarea, select') && !el.matches('[type=checkbox], [type=radio], [type=file], [type=button]')));
      if (typing && [...(e.clipboardData?.types ?? [])].includes('text/plain')) return;
      onPaste(e);
    };
    window.addEventListener('paste', onWin);
    return () => {
      window.removeEventListener('paste', onWin);
      mounted.splice(mounted.indexOf(me), 1);
      if (last === me) last = null;
    };
  });

  function onDrop(e) {
    e.preventDefault();
    over = false;
    last = me;
    if (e.dataTransfer?.files?.length) upload(e.dataTransfer.files);
  }

  async function makeMain(f) {
    try { photos = await api.put(`/photos/${kind}/${id}/main`, { photo_id: f.id }); onchange?.(); } catch (e) { fail(e); }
  }
  // caption (foto.Bezeichnung), saved when the field is left or Enter pressed
  async function setCaption(f, el) {
    const v = el.value.trim();
    if (v === (f.bezeichnung ?? '')) { el.value = v; return; }
    try {
      const r = await api.put(`/photos/${f.id}`, { bezeichnung: v });
      photos = photos.map((x) => (x.id === f.id ? { ...x, bezeichnung: r?.bezeichnung ?? null } : x));
      toast(t('photos.caption_saved'));
      onchange?.();
    } catch (e) { el.value = f.bezeichnung ?? ''; fail(e); }
  }
  async function remove(f) {
    if (!(await askDelete(f.bezeichnung || label || `#${f.id}`, t('photos.delete_confirm', { name: f.bezeichnung || label || `#${f.id}` })))) return;
    try { await api.del(`/photos/${f.id}`); toast(t('common.deleted')); await load(); onchange?.(); } catch (e) { fail(e); }
  }
</script>

<section
  bind:this={root}
  class="photos"
  class:over
  aria-label={label || t('photos.title')}
  aria-busy={busy}
  tabindex="-1"
  onpointerdown={() => (last = me)}
  onfocusin={() => (last = me)}
  onpaste={onPaste}
  ondragover={(e) => { if ([...(e.dataTransfer?.types ?? [])].includes('Files')) { e.preventDefault(); over = true; } }}
  ondragleave={() => (over = false)}
  ondrop={onDrop}
>
  {#if label}<h3 class="small">{label}</h3>{/if}
  {#if note && !photos.length}<p class="small muted note">{note}</p>{/if}
  <div class="list">
    {#each photos as f (f.id)}
      <figure class:main={f.main}>
        <Photo id={f.id} size={72} preview={340} alt={f.bezeichnung || label} />
        <div class="btns">
          {#if f.main}<span class="chip ok">{t('photos.main')}</span>
          {:else}<button class="btn small quiet" type="button" onclick={() => makeMain(f)}>{t('photos.make_main')}</button>{/if}
          <button class="btn small quiet danger" type="button" onclick={() => remove(f)} aria-label={t('common.delete')} title={t('common.delete')}>✕</button>
        </div>
        <figcaption><input class="cap small" type="text" value={f.bezeichnung ?? ''} placeholder={t('photos.caption')} aria-label={`${t('photos.caption')} #${f.id}`} title={t('photos.caption')} maxlength="100" onchange={(e) => setCaption(f, e.currentTarget)} onkeydown={(e) => { if (e.key === 'Enter') { e.preventDefault(); e.currentTarget.blur(); } }} /></figcaption>
      </figure>
    {/each}
    <div class="add">
      <button class="btn small" type="button" disabled={busy} onclick={() => fileEl.click()}>{t('photos.add')}</button>
      {#if canRead}<button class="btn small" type="button" disabled={busy} onclick={fromClipboard}>{t('photos.from_clipboard')}</button>{/if}
      <span class="small muted">{t('photos.hint')}</span>
      <input bind:this={fileEl} type="file" accept="image/*" multiple hidden onchange={(e) => { upload(e.currentTarget.files); e.currentTarget.value = ''; }} />
    </div>
  </div>
</section>

<style>
  .note { margin: 0 0 6px; }
  .photos { border: 1px dashed transparent; border-radius: var(--r-s); padding: 6px; outline: none; }
  .photos:focus-within, .photos:hover { border-color: var(--line); }
  .photos.over { border-color: var(--accent, #3a7); background: color-mix(in srgb, var(--accent, #3a7) 8%, transparent); }
  h3 { margin: 0 0 6px; font-weight: 600; }
  .list { display: flex; flex-wrap: wrap; gap: 10px; align-items: flex-start; }
  figure { margin: 0; display: grid; justify-items: center; gap: 4px; padding: 4px; border: 1px solid var(--line); border-radius: var(--r-s); }
  figure.main { border-color: var(--ok, #3a7); }
  .btns { display: flex; gap: 4px; align-items: center; }
  figcaption { display: contents; }
  .cap { width: 110px; padding: 1px 4px; border: 1px solid transparent; border-radius: 3px; background: transparent; color: var(--ink-2); text-overflow: ellipsis; }
  .cap:hover, .cap:focus { border-color: var(--line); background: #fff; color: var(--ink); }
  .cap::placeholder { color: var(--ink-3); font-style: italic; }
  .add { display: flex; flex-direction: column; gap: 4px; align-self: center; max-width: 220px; }
</style>
