<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Editor of a wiki text, in two modes (the choice is remembered in the browser):
  // "Visuell" – a WYSIWYG editor (TinyMCE, loaded on first use), and "Markdown" – the text
  // on the left, the page as the server renders it on the right (wiki links resolved),
  // refreshed shortly after typing stops. Either way `value` is Markdown: the text is
  // shared with EleLa, which shows it as plain text.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';

  // value: no fallback, a new record binds an undefined field
  // preview / toMarkdown / upload: passed to the visual editor (see WikiEditor.svelte);
  // preview also renders the Markdown mode's preview. hint: replaces the syntax hint.
  let { value = $bindable(), id = undefined, maxlength = undefined, preview = null, toMarkdown = null, upload = null, hint = null } = $props();

  const MODE_KEY = 'elager.wiki.editor';
  const storedMode = () => (localStorage.getItem(MODE_KEY) === 'markdown' ? 'markdown' : 'visual');
  let mode = $state(storedMode());
  let failed = $state('');
  // why the visual editor left this text to the Markdown field (it would change it)
  let refused = $state('');
  let visual = $state();
  // the editor module, imported once on first use (keeps TinyMCE out of the main bundle);
  // a failed import is not kept: the next try loads again
  let editorModule = null;
  const loadEditor = () =>
    (editorModule ??= import('./WikiEditor.svelte').catch((e) => {
      editorModule = null;
      editorFailed(e?.message ?? String(e));
      throw e;
    }));

  // the editor only starts while its window is open: the form dialog keeps its fields
  // in the page when closed, TinyMCE would load for every visit of the knowledge view
  let shown = $state(false);
  function whenShown(node) {
    const dlg = node.closest('dialog');
    if (!dlg) { shown = true; return; }
    const update = () => {
      // opened again (another entry): the chosen mode again, no notice of the last text
      if (dlg.open && !shown) {
        mode = storedMode();
        refused = '';
        failed = '';
      }
      shown = dlg.open;
    };
    update();
    const obs = new MutationObserver(update);
    obs.observe(dlg, { attributes: true, attributeFilter: ['open'] });
    return { destroy: () => obs.disconnect() };
  }

  function setMode(m) {
    if (m === mode) return;
    visual?.flush?.();
    mode = m;
    failed = '';
    refused = '';
    try { localStorage.setItem(MODE_KEY, m); } catch { /* private mode: not remembered */ }
  }
  /** Hands out a change not converted yet; waits for pictures still uploading (before saving). */
  export async function settle() {
    await visual?.settle?.();
  }
  function editorFailed(msg) {
    failed = msg;
    mode = 'markdown';
  }
  // not remembered: only this text stays in the Markdown field
  function editorRefused(reasons) {
    refused = reasons.map((r) => t(`knowledge.refused_${r}`)).join(' ');
    mode = 'markdown';
  }

  let html = $state('');
  let error = $state('');
  let seq = 0;
  let timer;
  async function render(md) {
    const my = ++seq;
    try {
      const r = preview ? await preview(md ?? '') : await api.post('/knowledge/preview', { markdown: md ?? '' });
      if (my === seq) { html = r.html; error = ''; }
    } catch (e) {
      if (my === seq) error = e.message;
    }
  }
  // preview of the Markdown mode, debounced: right away on entering it, then 300 ms after the last key
  let first = true;
  $effect(() => {
    const md = value;
    if (mode !== 'markdown') { first = true; return; }
    clearTimeout(timer);
    if (first) { first = false; render(md); return; }
    timer = setTimeout(() => render(md), 300);
    return () => clearTimeout(timer);
  });
  // a click in the preview must not leave the dialog
  function click(e) {
    if (e.target.closest('a')) e.preventDefault();
  }
  const tooLong = $derived(maxlength && (value ?? '').length > maxlength);
</script>

<div class="mdfield" use:whenShown>
<div class="modes" role="group" aria-label={t('knowledge.editor_mode')}>
  <button type="button" class="mode" class:on={mode === 'visual'} aria-pressed={mode === 'visual'} onclick={() => setMode('visual')}>{t('knowledge.mode_visual')}</button>
  <button type="button" class="mode" class:on={mode === 'markdown'} aria-pressed={mode === 'markdown'} onclick={() => setMode('markdown')}>{t('knowledge.mode_markdown')}</button>
</div>

{#if mode === 'visual'}
  <div class="vis">
    {#if shown}{#await loadEditor()}
      <p class="muted small">{t('common.loading')}</p>
    {:then m}
      <m.default bind:this={visual} bind:value {id} onfail={editorFailed} onrefuse={editorRefused} {preview} {toMarkdown} {upload} />
    {:catch e}
      <p class="bad small">{t('knowledge.editor_failed', { error: e.message })}</p>
    {/await}{/if}
  </div>
{:else}
  <div class="md">
    <textarea {id} bind:value {maxlength} spellcheck="true" aria-label={t('knowledge.text')}></textarea>
    <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
    <div class="preview" aria-label={t('knowledge.preview')} aria-live="polite" onclick={click}>
      {#if error}<p class="bad small">{error}</p>
      {:else if html.trim()}<div class="wiki-text">{@html html}</div>
      {:else}<p class="muted small">{t('knowledge.preview_empty')}</p>{/if}
    </div>
  </div>
{/if}
{#if failed}<small class="bad">{t('knowledge.editor_failed', { error: failed })}</small>{/if}
{#if refused}<small class="note">{t('knowledge.visual_refused', { reason: refused })}</small>{/if}
{#if tooLong}<small class="bad">{t('knowledge.too_long', { n: (value ?? '').length, max: maxlength })}</small>{/if}
<small class="hint">{hint ?? (mode === 'visual' ? t('knowledge.visual_hint') : t('knowledge.syntax_hint'))}</small>
</div>

<style>
  /* fills the editor's row of the dialog: switch, editor (grows), messages */
  .mdfield { display: flex; flex-direction: column; gap: var(--s1, 4px); height: 100%; min-height: 0; }
  .modes { display: flex; align-self: flex-start; }
  .mode { font: inherit; font-size: 0.8rem; padding: 2px 10px; border: 1px solid var(--line); background: #fff; color: var(--ink-2); cursor: pointer; }
  .mode:first-child { border-radius: var(--r-s) 0 0 var(--r-s); }
  .mode:last-child { border-radius: 0 var(--r-s) var(--r-s) 0; border-left: none; }
  .mode.on { background: var(--bench); color: var(--ink); font-weight: 600; }
  .mode:focus-visible { outline: 2px solid var(--copper); outline-offset: 1px; }
  .vis { min-height: 16em; flex: 1; display: flex; flex-direction: column; }
  .md { flex: 1; display: grid; grid-template-columns: 1fr 1fr; gap: var(--s3); min-height: 14em; }
  textarea { height: 100%; min-height: 14em; resize: none; font-family: var(--mono, ui-monospace, monospace); font-size: 0.88rem; color: var(--ink); }
  .preview { overflow: auto; min-height: 14em; border: 1px solid var(--line); border-radius: var(--r-s); padding: var(--s2) var(--s3); background: #fff; color: var(--ink); }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .bad { color: var(--red); }
  .note { color: var(--ink-2); font-size: 0.8rem; }
  @media (max-width: 700px) { .md { grid-template-columns: 1fr; } }
</style>
