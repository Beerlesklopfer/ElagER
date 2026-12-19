// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// The visual wiki editor: TinyMCE (GPL-2.0-or-later), self-hosted and bundled by Vite.
// Loaded on demand (dynamic import), so the main bundle stays small. No Tiny Cloud,
// no CDN, no API key: themes, icons, skins and plugins all come from this bundle.
//
// The editor only ever holds what Markdown can express (see wikiMarkdown.js): its
// schema allows just those elements, pasted content is cut down to them.
import tinymce from 'tinymce';
import 'tinymce/models/dom';
import 'tinymce/themes/silver';
import 'tinymce/icons/default';
import 'tinymce/plugins/lists';
import 'tinymce/plugins/link';
import 'tinymce/plugins/table';
import 'tinymce/plugins/image';
// skins as bundled CSS (tinymce.Resource), no stylesheet requests
import 'tinymce/skins/ui/oxide/skin.js';
import 'tinymce/skins/ui/oxide/skin.shadowdom.js';
import 'tinymce/skins/ui/oxide/content.js';
import 'tinymce/skins/content/default/content.js';
import { hasBlankRuns, htmlToMarkdown, LITERAL, ownImage, safeUrl } from './wikiMarkdown.js';

export { hasBlankRuns, htmlToMarkdown };

// A few German texts of TinyMCE's own UI (the language packs are a separate download;
// in the other languages of ElagER TinyMCE's own texts stay English).
const DE = {
  Undo: 'Rückgängig',
  Redo: 'Wiederholen',
  Bold: 'Fett',
  Italic: 'Kursiv',
  Strikethrough: 'Durchgestrichen',
  'Bullet list': 'Aufzählung',
  'Numbered list': 'Nummerierte Liste',
  Blocks: 'Absatzformat',
  'Insert/edit link': 'Link einfügen/bearbeiten',
  'Remove link': 'Link entfernen',
  'Open link': 'Link öffnen',
  URL: 'Adresse',
  'Text to display': 'Angezeigter Text',
  Title: 'Titel',
  Save: 'Speichern',
  Cancel: 'Abbrechen',
  Close: 'Schließen',
  Table: 'Tabelle',
  'Insert table': 'Tabelle einfügen',
  'Delete table': 'Tabelle löschen',
  Row: 'Zeile',
  Column: 'Spalte',
  Cell: 'Zelle',
  'Insert row before': 'Zeile davor einfügen',
  'Insert row after': 'Zeile danach einfügen',
  'Delete row': 'Zeile löschen',
  'Insert column before': 'Spalte davor einfügen',
  'Insert column after': 'Spalte danach einfügen',
  'Delete column': 'Spalte löschen',
  'Rich Text Area': 'Textbereich',
  'Press {0} for help': 'Hilfe mit {0}',
  'Insert/edit image': 'Bild einfügen/bearbeiten',
  Image: 'Bild',
  General: 'Allgemein',
  Upload: 'Hochladen',
  Source: 'Quelle',
  'Alternative description': 'Alternativtext',
  'Browse for an image': 'Bild auswählen',
  'Drop an image here': 'Bild hierher ziehen',
  'Image is decorative': 'Bild ist nur Schmuck',
};
tinymce.addI18n('de', DE);

// Exactly what the Markdown of the server can hold (plus the attributes of wiki links).
const WIKI_ATTRS = 'class|data-wiki|data-target|data-label|data-new|data-shown';
const VALID_ELEMENTS = [
  'p', 'br', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'strong/b', 'em/i', 's', 'del', 'strike', 'code[class]', 'pre[class]', 'blockquote', 'hr',
  'ul', 'ol[start]', 'li', 'input[type|checked]',
  // contenteditable: a wiki link is one piece in the editor, changed only by its dialog
  `a[href|title|contenteditable|${WIKI_ATTRS}]`, `span[contenteditable|${WIKI_ATTRS}]`,
  'table', 'thead', 'tbody', 'tr', 'th[style|align]', 'td[style|align]',
  'img[src|alt|title]',
].join(',');

const CONTENT_STYLE = `
  body { font-family: system-ui, sans-serif; font-size: 15px; line-height: 1.55; margin: 0.6rem 0.8rem; color: #222; }
  a { color: #a0521d; }
  a.wiki, span.wiki { text-decoration: underline dotted; background: #f6efe6; border-radius: 3px; padding: 0 2px; }
  .wiki.missing { color: #c0392b; text-decoration-style: dashed; }
  code { font-family: ui-monospace, monospace; font-size: 0.88em; background: #f1f1f1; padding: 0 3px; border-radius: 3px; }
  pre { background: #f1f1f1; padding: 0.4rem 0.6rem; border-radius: 4px; font-family: ui-monospace, monospace; font-size: 0.88em; }
  table { border-collapse: collapse; }
  th, td { border: 1px solid #ccc; padding: 3px 8px; min-width: 2em; }
  th { background: #f4f4f4; }
  li:has(> input[type=checkbox]) { list-style: none; margin-left: -1.3em; }
  input[type=checkbox] { margin: 0 0.4em 0 0; cursor: pointer; }
  img { max-width: 100%; }
`;

/**
 * Prepares the server's HTML for the editor: remembers the text shown for every wiki
 * link, and marks "[[" that is text (`\\[[…]]`, `[[ ]]`: the server made no link of it)
 * so that it is written back as text, not as a wiki link.
 */
export function prepareHtml(html) {
  const doc = new DOMParser().parseFromString(`<!DOCTYPE html><html><body>${html ?? ''}</body></html>`, 'text/html');
  for (const el of doc.body.querySelectorAll('[data-wiki][data-target]')) {
    el.setAttribute('data-shown', el.textContent);
    // one piece: typing never lands inside it (at the end of a line it would grow the label)
    el.setAttribute('contenteditable', 'false');
  }
  const walker = doc.createTreeWalker(doc.body, 4 /* NodeFilter.SHOW_TEXT */);
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    if (n.nodeValue.includes('[[') && !n.parentNode?.closest?.('pre, code, [data-wiki]')) n.nodeValue = n.nodeValue.replaceAll('[[', `[${LITERAL}[`);
  }
  // task list boxes can be ticked in the editor
  for (const el of doc.body.querySelectorAll('input[type=checkbox]')) el.removeAttribute('disabled');
  return doc.body.innerHTML;
}

/** Cuts pasted content down to what Markdown holds: no styles, classes or foreign pictures.
 * `uploads`: pasted pictures (data:/blob:) stay, TinyMCE uploads them (project wiki). */
function cleanPasted(node, uploads = false) {
  for (const el of Array.from(node.querySelectorAll('*'))) {
    const wiki = el.hasAttribute('data-wiki') && el.hasAttribute('data-target');
    for (const a of Array.from(el.attributes)) {
      const keep = ['href', 'src', 'alt', 'title', 'start', 'type', 'checked'].includes(a.name) || (wiki && WIKI_ATTRS.split('|').includes(a.name));
      if (!keep) el.removeAttribute(a.name);
    }
    if (wiki) el.setAttribute('contenteditable', 'false');
    if (el.nodeName === 'IMG' && uploads && /^(data:image\/|blob:)/i.test(el.getAttribute('src') ?? '')) continue;
    if (el.nodeName === 'IMG' && !ownImage(el.getAttribute('src'))) {
      const src = el.getAttribute('src') ?? '';
      if (safeUrl(src)) {
        const a = el.ownerDocument.createElement('a');
        a.setAttribute('href', src);
        a.textContent = el.getAttribute('alt') || src;
        el.replaceWith(a);
      } else el.replaceWith(el.getAttribute('alt') ?? '');
    }
    if (el.nodeName === 'A' && el.hasAttribute('href') && !safeUrl(el.getAttribute('href')) && !wiki) el.removeAttribute('href');
  }
}

/** The list items the selection touches. */
function selectedItems(editor) {
  const blocks = editor.selection.getSelectedBlocks();
  const items = new Set();
  for (const b of blocks) {
    const li = b.nodeName === 'LI' ? b : editor.dom.getParent(b, 'li');
    if (li) items.add(li);
  }
  return [...items];
}
const taskBox = (li) => (li.firstChild?.nodeName === 'INPUT' ? li.firstChild : null);

/** The box of a task list item and the element that holds it (the item, or its first paragraph). */
function taskHolder(li) {
  const first = li.firstElementChild;
  const before = first ? Array.from(li.childNodes).slice(0, Array.prototype.indexOf.call(li.childNodes, first)) : [];
  const holder = first?.nodeName === 'P' && before.every((n) => n.nodeType === 3 && !n.nodeValue.trim()) ? first : li;
  const box = holder.firstChild?.nodeName === 'INPUT' ? holder.firstChild : null;
  return box ? { holder, box } : null;
}

/** A caret in front of a task box (Home, a click left of it) moves behind it: text typed there would end up before the box. */
function caretBehindBox(editor) {
  const rng = editor.selection.getRng();
  if (!rng?.collapsed || rng.startOffset !== 0) return;
  const li = editor.dom.getParent(rng.startContainer, 'li');
  const t = li && taskHolder(li);
  if (!t || (rng.startContainer !== t.holder && rng.startContainer !== li)) return;
  const r = editor.dom.createRng();
  // behind the box and the space after it
  const next = t.box.nextSibling;
  const ws = next?.nodeType === 3 ? next.nodeValue.match(/^[ \t\n\u00a0]*/)[0].length : 0;
  if (ws && ws < next.nodeValue.length) r.setStart(next, ws);
  else r.setStartAfter(t.box);
  r.collapse(true);
  editor.selection.setRng(r);
}

/** Turns the selected lines into a task list, or back into a plain list. */
function toggleTasks(editor) {
  let items = selectedItems(editor);
  if (!items.length) {
    editor.execCommand('InsertUnorderedList');
    items = selectedItems(editor);
  }
  const allTasks = items.length && items.every(taskBox);
  editor.undoManager.transact(() => {
    for (const li of items) {
      const box = taskBox(li);
      if (allTasks) box.remove();
      else if (!box) li.insertBefore(editor.dom.create('input', { type: 'checkbox' }), li.firstChild);
    }
  });
  editor.nodeChanged();
}

/**
 * Creates the editor in `target` (a textarea in a shadow root: TinyMCE then renders its
 * menus and dialogs into that shadow root, inside the app's modal <dialog>, not under it).
 *
 * opts: { html, t, onchange, onblur, wikiLink(target, label) → Promise<html of the link>,
 *         upload(blob, name) → Promise<address of the stored picture> (optional: pictures
 *         can then be inserted, pasted and dropped; the project wiki stores them in wiki/bilder/) }
 */
export async function createEditor(target, opts) {
  const { t } = opts;
  const lang = opts.lang === 'de' ? 'de' : undefined;
  let self = null;
  const uploads = typeof opts.upload === 'function';
  const [editor] = await tinymce.init({
    target,
    license_key: 'gpl',
    promotion: false,
    branding: false,
    statusbar: false,
    menubar: false,
    language: lang,
    height: '100%',
    plugins: uploads ? 'lists link table image' : 'lists link table',
    toolbar: `undo redo | blocks | bold italic strikethrough inlinecode | bullist numlist tasklist | link wikilink table${uploads ? ' image' : ''}`,
    toolbar_mode: 'wrap',
    block_formats: `${t('knowledge.ed_paragraph')}=p; ${t('knowledge.ed_heading', { n: 1 })}=h1; ${t('knowledge.ed_heading', { n: 2 })}=h2; ${t('knowledge.ed_heading', { n: 3 })}=h3; ${t('knowledge.ed_codeblock')}=pre`,
    valid_elements: VALID_ELEMENTS,
    valid_styles: { th: 'text-align', td: 'text-align' },
    valid_children: '+li[input]',
    // in-app addresses (#/…) stay as they are
    convert_urls: false,
    relative_urls: false,
    entity_encoding: 'raw',
    browser_spellcheck: true,
    contextmenu: false,
    object_resizing: false,
    link_title: false,
    link_target_list: false,
    link_assume_external_targets: 'https',
    link_context_toolbar: true,
    table_toolbar: 'tableinsertrowbefore tableinsertrowafter tabledeleterow | tableinsertcolbefore tableinsertcolafter tabledeletecol | tabledelete',
    table_appearance_options: false,
    table_advtab: false,
    table_cell_advtab: false,
    table_row_advtab: false,
    table_resize_bars: false,
    table_default_attributes: {},
    table_default_styles: {},
    table_header_type: 'section',
    table_use_colgroups: false,
    table_style_by_css: false,
    paste_data_images: uploads,
    // pictures: only through the upload (stored in the repository), alt text, no sizes
    ...(uploads ? {
      automatic_uploads: true,
      images_reuse_filename: true,
      image_uploadtab: true,
      image_dimensions: false,
      image_description: true,
      image_title: false,
      image_advtab: false,
      images_file_types: 'png,jpg,jpeg,gif,webp',
      images_upload_handler: (blobInfo) => opts.upload(blobInfo.blob(), blobInfo.filename()),
    } : {}),
    paste_block_drop: true,
    paste_webkit_styles: 'none',
    paste_remove_styles_if_webkit: true,
    paste_postprocess: (_editor, args) => cleanPasted(args.node, uploads),
    // an address the server does not show as a link stays in the Markdown, but say so
    link_attributes_postprocess: (attrs) => {
      if (attrs.href && !safeUrl(attrs.href)) self?.notificationManager.open({ text: t('knowledge.ed_link_unsafe'), type: 'warning', timeout: 10000 });
    },
    content_css: 'default',
    content_style: CONTENT_STYLE,
    setup: (ed) => {
      self = ed;
      ed.ui.registry.addToggleButton('inlinecode', {
        icon: 'sourcecode',
        tooltip: t('knowledge.ed_code'),
        onAction: () => ed.execCommand('mceToggleFormat', false, 'code'),
        onSetup: (api) => ed.formatter.formatChanged('code', (state) => api.setActive(state)).unbind,
      });
      ed.ui.registry.addToggleButton('tasklist', {
        icon: 'checklist',
        tooltip: t('knowledge.ed_tasks'),
        onAction: () => toggleTasks(ed),
        onSetup: (api) => {
          const update = () => {
            const items = selectedItems(ed);
            api.setActive(items.length > 0 && items.every(taskBox));
          };
          ed.on('NodeChange', update);
          return () => ed.off('NodeChange', update);
        },
      });
      ed.ui.registry.addButton('wikilink', {
        text: '[[ ]]',
        tooltip: t('knowledge.ed_wikilink'),
        onAction: () => openWikiDialog(ed, opts),
      });
      ed.on('NodeChange', () => caretBehindBox(ed));
      ed.on('keydown', (e) => {
        if (e.key.length === 1 || e.key === 'Enter') caretBehindBox(ed);
      });
      ed.on('beforeinput', () => caretBehindBox(ed));
      // a click on a task box ticks it (the boxes are not form fields here)
      ed.on('click', (e) => {
        const box = e.target;
        if (box?.nodeName !== 'INPUT') return;
        e.preventDefault();
        ed.undoManager.transact(() => {
          if (box.hasAttribute('checked')) box.removeAttribute('checked');
          else box.setAttribute('checked', 'checked');
        });
        ed.dispatch('change');
      });
      ed.on('dblclick', (e) => {
        if (e.target?.closest?.('[data-wiki][data-target]')) openWikiDialog(ed, opts);
      });
    },
  });
  editor.setContent(prepareHtml(opts.html), { format: 'html' });
  editor.undoManager.clear();
  // the loaded text is the first undo level: the first change can be undone (and is seen)
  editor.undoManager.add();
  editor.setDirty(false);
  editor.on('input Undo Redo change', () => opts.onchange?.());
  editor.on('blur', () => opts.onblur?.());
  return editor;
}

/** TinyMCE's own dialog: target and optional label of a wiki link. */
function openWikiDialog(editor, opts) {
  const { t } = opts;
  const el = editor.selection.getNode()?.closest?.('[data-wiki][data-target]') ?? null;
  const explicit = el && (el.hasAttribute('data-label') || el.textContent !== el.getAttribute('data-shown'));
  const initialData = {
    target: el?.getAttribute('data-target') ?? '',
    label: el ? (explicit ? el.textContent : '') : editor.selection.getContent({ format: 'text' }).trim(),
  };
  editor.windowManager.open({
    title: t('knowledge.ed_wikilink'),
    body: {
      type: 'panel',
      items: [
        { type: 'input', name: 'target', label: t('knowledge.ed_wiki_target') },
        { type: 'input', name: 'label', label: t('knowledge.ed_wiki_label') },
        { type: 'htmlpanel', html: `<p style="margin:0;color:#666;font-size:0.85em">${escapeHtml(t('knowledge.ed_wiki_hint'))}</p>` },
      ],
    },
    initialData,
    buttons: [
      { type: 'cancel', text: t('common.cancel') },
      { type: 'submit', text: t('knowledge.ed_insert'), primary: true },
    ],
    onSubmit: async (api) => {
      const { target, label } = api.getData();
      const tgt = target.replace(/[<>[\]|\n]/g, '').trim();
      if (!tgt) return;
      api.block(t('common.loading'));
      let html;
      try {
        html = await opts.wikiLink(tgt, label.replace(/[<>\n]/g, '').replace(/\]\]/g, '] ]').trim());
      } catch {
        html = null;
      }
      api.close();
      if (!html) {
        const lbl = label.trim();
        html = `<a class="wiki" data-wiki="seite" data-target="${escapeHtml(tgt)}"${lbl ? ` data-label="${escapeHtml(lbl)}"` : ''} href="#">${escapeHtml(lbl || tgt)}</a>`;
      }
      if (el) editor.selection.select(el);
      editor.insertContent(prepareHtml(html));
      editor.focus();
    },
  });
}

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
}
