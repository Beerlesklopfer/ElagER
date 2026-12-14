<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Visual editor of a wiki text (TinyMCE). `value` stays Markdown: the server renders it
  // for the editor (POST /knowledge/preview), every change is turned back into Markdown
  // (wikiMarkdown.js), debounced and on leaving the editor. Loaded on demand by
  // MarkdownField, together with TinyMCE.
  import { onMount } from 'svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { session } from '../lib/session.svelte.js';
  import { createEditor, hasBlankRuns, htmlToMarkdown, prepareHtml } from '../lib/wikiEditor.js';

  // onfail(message): the editor could not start (MarkdownField falls back to the text field)
  // onrefuse(reasons): the editor would change this text (see `refusal`), it stays Markdown
  // preview(md) → { html, lossy }: how the server renders the Markdown (default: the
  // knowledge base; the project wiki renders against its own pages)
  // toMarkdown(md) → md: applied to every Markdown the editor writes (the project wiki
  // turns the addresses of its pictures back into paths relative to the page)
  // upload(blob, name) → Promise<address>: pictures can be inserted (project wiki)
  let { value = $bindable(), id = undefined, onfail = null, onrefuse = null, preview: render = null, toMarkdown = null, upload = null } = $props();
  let host;
  let editor = null;
  let ready = $state(false);
  // the Markdown loaded into the editor and the one last handed out
  let original = '';
  let emitted = '';
  let timer;
  // number of the latest load: an older one finishing late is dropped
  let seq = 0;

  async function preview(md) {
    return render ? render(md ?? '') : api.post('/knowledge/preview', { markdown: md ?? '' });
  }
  /** Markdown of the editor's HTML (with the caller's finishing step). */
  // toMarkdown given (project wiki): relative picture paths stay pictures
  const h2m = (html) => (toMarkdown ? toMarkdown(htmlToMarkdown(html, { relativeImages: true })) : htmlToMarkdown(html));
  /** HTML of one wiki link, resolved by the server (red if the page does not exist). */
  async function wikiLink(target, label) {
    const { html } = await preview(label ? `[[${target}|${label}]]` : `[[${target}]]`);
    const doc = new DOMParser().parseFromString(html, 'text/html');
    return doc.querySelector('[data-wiki][data-target]')?.outerHTML ?? null;
  }

  /**
   * Why the editor would change the text `md` (null: it would not). The first change
   * in the editor writes the whole text anew from its HTML, so that must give the same
   * text back. Fine without further checks when the Markdown the editor writes for the
   * unchanged text is exactly `md` (e.g. a text it wrote itself). Otherwise refused:
   * what the server's HTML does not hold (`r.lossy`: links and pictures not shown as
   * such, link definitions, footnotes, backslash escapes such as `\\PDC`, indentation
   * in a quote), several blank lines in a row (Markdown keeps one), and any text whose
   * Markdown from the editor renders to a different page (catches tabs, odd spacing,
   * entities, code …). Different spelling of the same thing ("*" or "-" lists, table
   * layout, escapes the editor adds) is fine.
   */
  async function refusal(md, r) {
    const back = h2m(editor.getContent());
    if (back === md) return null;
    if (r.lossy?.length) return r.lossy;
    if (hasBlankRuns(md)) return ['blank'];
    const again = await preview(back);
    return again.html === r.html ? null : ['changed'];
  }

  function convert() {
    clearTimeout(timer);
    timer = null;
    if (!editor || !ready) return;
    // all changes undone: the text exactly as it was
    const md = editor.undoManager.hasUndo() ? h2m(editor.getContent()) : original;
    if (md !== emitted) {
      emitted = md;
      value = md;
    }
  }
  /** Hands out the Markdown of a change not converted yet (before switching the mode or saving). */
  export function flush() {
    if (timer) convert();
  }
  /** Waits for pictures still uploading, then hands out the Markdown (before saving). */
  export async function settle() {
    if (editor && upload) {
      try { await editor.uploadImages(); } catch { /* reported by TinyMCE */ }
      convert();
    } else flush();
  }
  function schedule() {
    clearTimeout(timer);
    timer = setTimeout(convert, 250);
  }

  /** Loads the Markdown `md` into the editor; nothing can be typed until it is checked. */
  async function load(md) {
    const my = ++seq;
    ready = false;
    const text = md ?? '';
    editor.mode.set('readonly');
    const r = await preview(text);
    if (my !== seq || !editor) return;
    original = emitted = text;
    editor.setContent(prepareHtml(r.html));
    editor.undoManager.clear();
    // the loaded text is the first undo level: the first change can be undone (and is seen)
    editor.undoManager.add();
    editor.setDirty(false);
    const why = await refusal(text, r);
    if (my !== seq || !editor) return;
    if (why) {
      onrefuse?.(why);
      return;
    }
    editor.mode.set('design');
    ready = true;
  }

  // value changed from outside (not by this editor): load it
  $effect(() => {
    const md = value ?? '';
    if (ready && md !== emitted) load(md).catch((e) => onfail?.(e?.message ?? String(e)));
  });

  onMount(() => {
    let gone = false;
    // TinyMCE inside a shadow root renders its menus and dialogs there, i.e. inside the
    // app's modal <dialog> (the top layer) instead of under it in <body>
    const root = host.attachShadow({ mode: 'open' });
    const style = document.createElement('style');
    style.textContent = ':host { display: block; height: 100%; } .tox-tinymce { border-radius: 6px; }';
    const ta = document.createElement('textarea');
    if (id) ta.id = id;
    root.append(style, ta);
    // Esc in one of TinyMCE's dialogs closes that dialog, not the app's window
    const dlg = host.closest('dialog');
    const cancel = (e) => {
      if (root.querySelector('.tox-dialog, .tox-menu, .tox-pop')) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    };
    dlg?.addEventListener('cancel', cancel, true);
    // saving the form takes a change typed just now (FormDialog's submit comes after this)
    const form = host.closest('form');
    const submit = () => flush();
    form?.addEventListener('submit', submit, true);
    (async () => {
      try {
        const ed = await createEditor(ta, { html: '', t, lang: session.lang, wikiLink, upload, onchange: schedule, onblur: convert });
        if (gone) { ed.remove(); return; }
        editor = ed;
        await load(value);
      } catch (e) {
        if (!gone) onfail?.(e?.message ?? String(e));
      }
    })();
    return () => {
      gone = true;
      dlg?.removeEventListener('cancel', cancel, true);
      form?.removeEventListener('submit', submit, true);
      // a change typed just before closing or switching still counts
      if (timer) convert();
      editor?.remove();
      editor = null;
    };
  });
</script>

<div class="visual" bind:this={host}></div>
{#if !ready}<p class="muted small loading">{t('common.loading')}</p>{/if}

<style>
  .visual { flex: 1; min-height: 16em; }
  .loading { margin: 0; }
</style>
