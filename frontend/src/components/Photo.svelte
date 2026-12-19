<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Thumbnail of an EleLa picture (foto.ID). Hover or keyboard focus shows a larger
  // preview next to it (Escape hides it), click opens the full picture.
  // `id` may be a list: the next one is tried when a picture cannot be loaded
  // (e.g. only a file path, no stored image data). Nothing left → nothing shown.
  import Modal from './Modal.svelte';
  import { photoUrl } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';

  let { id, size = 28, preview = 300, alt = '', caption = '' } = $props();
  let idx = $state(0);
  let pop = $state(null); // {left, top} while the preview is shown
  let open = $state(false);
  let quiet = $state(false); // no preview right after the dialog closed (focus returns)
  let el = $state();

  const ids = $derived([id].flat().filter(Boolean));
  const src = $derived(idx < ids.length ? photoUrl(ids[idx]) : null);
  $effect(() => { ids; idx = 0; });

  function show() {
    if (!src || !el || quiet) return;
    const r = el.getBoundingClientRect();
    const gap = 10;
    // Right of the thumbnail if there is room, otherwise left; keep inside the viewport.
    let left = r.right + gap;
    if (left + preview > window.innerWidth - 8) left = Math.max(8, r.left - gap - preview);
    const top = Math.min(Math.max(8, r.top + r.height / 2 - preview / 2), window.innerHeight - preview - 8);
    pop = { left, top };
  }
  function hide() { pop = null; quiet = false; }
  function zoom(e) {
    e.stopPropagation();
    e.preventDefault();
    pop = null;
    open = true;
  }
  function key(e) {
    if (e.key === 'Escape' && pop) { e.stopPropagation(); pop = null; }
  }
  $effect(() => { if (!open) return; return () => { quiet = true; }; });
  // The dialog lives inside table rows: keep its clicks from reaching row handlers.
  const isolate = (e) => e.stopPropagation();
</script>

{#if src}
  <button
    bind:this={el}
    type="button"
    class="thumb"
    style:width={`${size}px`}
    style:height={`${size}px`}
    onmouseenter={show}
    onmouseleave={hide}
    onfocus={show}
    onblur={hide}
    onkeydown={key}
    onclick={zoom}
    aria-label={t('photo.open', { name: alt || caption })}
  >
    <img {src} alt="" loading="lazy" onerror={() => { idx += 1; pop = null; }} />
  </button>
  {#if pop}
    <div class="pop" style:left={`${pop.left}px`} style:top={`${pop.top}px`} style:width={`${preview}px`} style:height={`${preview}px`} aria-hidden="true">
      <img {src} alt="" />
      {#if caption || alt}<span class="cap">{caption || alt}</span>{/if}
    </div>
  {/if}
  {#if open}
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="isolate" onclick={isolate}>
      <Modal bind:open title={caption || alt || t('photo.title')} width={900} name="photo">
        <img class="full" {src} alt={alt || caption} />
      </Modal>
    </div>
  {/if}
{/if}

<style>
  .thumb {
    padding: 0; border: 1px solid var(--line); border-radius: 3px; background: #fff;
    cursor: zoom-in; flex: none; display: inline-grid; place-items: center; overflow: hidden; vertical-align: middle;
  }
  .thumb:hover { border-color: var(--copper); }
  .thumb img { width: 100%; height: 100%; object-fit: contain; }
  .isolate { display: contents; }
  .pop {
    position: fixed; z-index: 60; pointer-events: none;
    background: #fff; border: 1px solid var(--line-2); border-radius: var(--r-m);
    box-shadow: 0 8px 28px rgba(15, 79, 70, 0.28);
    display: grid; grid-template-rows: 1fr auto; padding: var(--s2);
  }
  .pop img { width: 100%; height: 100%; object-fit: contain; min-height: 0; }
  .cap { font-size: 0.8rem; color: var(--ink-2); padding-top: var(--s1); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .full { width: 100%; max-height: 78vh; object-fit: contain; background: #fff; }
  @media (prefers-reduced-motion: no-preference) {
    .pop { animation: pop-in 0.12s ease-out; }
    @keyframes pop-in { from { opacity: 0; transform: scale(0.96); } }
  }
</style>
