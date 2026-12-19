// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// HTML of the visual wiki editor → Markdown as stored in `wissen.Beschreibung`.
//
// The text is shared with EleLa, which shows it as plain text: the Markdown stays
// plain and readable (`- ` lists, `#` headings, no HTML ever). Mirrors what the
// server renders (src/domain/wiki.rs): GFM tables, `~~`, task lists, wiki links
// `[[target]]` / `[[target|label]]`, single line breaks as breaks, links only to
// http(s), mailto and in-app addresses, pictures only from ElagER itself.
//
// Whitespace: the server shows runs of spaces and the indentation of a line as
// no-break spaces (EleLa's plain texts align with them); here they become spaces
// again. Code blocks are written exactly as they are (no clean-up inside fences).
//
// Not every text survives the trip Markdown → HTML → Markdown: the visual editor
// checks that on loading (see WikiEditor.svelte) and leaves such a text to the
// Markdown field.
import TurndownService from 'turndown';

/** Same rule as `safe_url` on the server. */
export function safeUrl(url) {
  return /^\s*(https?:\/\/|mailto:|#\/)/i.test(url ?? '');
}
/** Same rule as `own_image` on the server: `/api/photos/…`, `#/…`, never another host. */
export function ownImage(url) {
  const u = (url ?? '').trim();
  return u.startsWith('#/') || (u.startsWith('/') && !u.startsWith('//') && !u.includes('\\'));
}

/**
 * A relative picture path (`bilder/a.png`, `../bilder/a.png`): no scheme, not absolute.
 * Kept by the project wiki (resolved inside wiki/ by the server, which refuses the rest).
 */
export function relativeImage(url) {
  const u = (url ?? '').trim();
  return u !== '' && !/^[a-z][a-z0-9+.-]*:/i.test(u) && !/^[/\\#?]/.test(u) && !u.includes('\\');
}
// relative picture paths kept in the current conversion (htmlToMarkdown's option)
let keepRelative = false;

// marks a text node that begins a line (only there "# ", "- ", "1. " … mean something)
const LINE_START = '\uE000';
// stands for the text of a code block until the clean-up of the Markdown is done
const CODE = '\uE002';
// between the brackets of "[[" that is text, not a wiki link (see prepareHtml in wikiEditor.js)
export const LITERAL = '\u200b';
const NBSP = '\u00a0';
// stands for the box of a task list item until the item is written (the box goes in front)
const TASK = '\uE003';
const BLOCKS = new Set(['P', 'LI', 'H1', 'H2', 'H3', 'H4', 'H5', 'H6', 'TD', 'TH', 'BLOCKQUOTE', 'DIV', 'BODY', 'UL', 'OL', 'TABLE', 'TR', 'PRE', 'HR']);

/** Prefixes LINE_START to every text node that begins a line of the Markdown. */
function markLineStarts(root) {
  const doc = root.ownerDocument ?? root;
  const walker = doc.createTreeWalker(root, 4 /* NodeFilter.SHOW_TEXT */);
  const texts = [];
  for (let n = walker.nextNode(); n; n = walker.nextNode()) texts.push(n);
  for (const n of texts) {
    // no-break spaces are text here (indentation shown by the server)
    if (!/[^ \t\r\n]/.test(n.nodeValue) || n.parentNode?.closest?.('pre, code, [data-wiki]')) continue;
    // walk back to the previous text, <br> or block boundary
    let start = true;
    let cur = n;
    while (cur) {
      let prev = cur.previousSibling;
      while (prev && prev.nodeType !== 1 && !(prev.nodeType === 3 && prev.nodeValue.trim())) prev = prev.previousSibling;
      if (prev) {
        start = prev.nodeName === 'BR' || BLOCKS.has(prev.nodeName);
        break;
      }
      cur = cur.parentNode;
      if (!cur || BLOCKS.has(cur.nodeName)) break;
    }
    if (start) n.nodeValue = LINE_START + n.nodeValue.replace(/^[ \t\r\n]+/, '');
  }
}

// `[[…]]` typed as text in the editor stays a wiki link
const WIKI_TEXT = /\[\[[^[\]\n]+\]\]/g;

/**
 * Escapes text so it stays text, but only where Markdown would read it otherwise:
 * EleLa shows the raw text, so "LM317_T" or "5 * 3" stay as they are.
 */
export function escapeText(s) {
  // LINE_START: marked by markLineStarts, the text begins a line
  const atLineStart = s.startsWith(LINE_START);
  if (atLineStart) s = s.slice(1);
  // keep typed wiki links: escape the parts between them only
  let out = '';
  let last = 0;
  for (const m of s.matchAll(WIKI_TEXT)) {
    out += escapeInline(s.slice(last, m.index), atLineStart && last === 0) + m[0];
    last = m.index + m[0].length;
  }
  out += escapeInline(s.slice(last), atLineStart && last === 0);
  // "[[" that was text stays text; a bracket left alone by an edit loses its marker
  return out.replace(/\\?\[\u200b\[/g, '\\[[').replace(/\u200b(?=\[)|(?<=\[)\u200b/g, '');
}

function escapeInline(s, atStart) {
  if (!s) return s;
  // one replacement at a time: the callbacks look at their neighbours in `str`
  s = s.replace(/\\(?=[!-/:-@[-`{-~])/g, '\\\\');
  s = s.replace(/`/g, '\\`');
  // * and _ only where they could open or close emphasis
  s = s.replace(/\*/g, (m, i, str) => (/\s/.test(str[i - 1] ?? ' ') && /\s/.test(str[i + 1] ?? ' ') ? m : '\\*'));
  s = s.replace(/_/g, (m, i, str) => (/[\p{L}\p{N}]/u.test(str[i - 1] ?? '') && /[\p{L}\p{N}]/u.test(str[i + 1] ?? '') ? m : '\\_'));
  // [ only where a link or link definition could form: "[x](", "[x][", "[x]:"
  s = s.replace(/\[/g, (m, i, str) => {
    const j = str.indexOf(']', i);
    return j > i && '([:'.includes(str[j + 1] ?? '-') ? '\\[' : m;
  });
  // HTML tags, autolinks and entities stay text
  s = s.replace(/<(?=[A-Za-z/!?])/g, '\\<');
  s = s.replace(/&(?=#?\w+;)/g, '\\&');
  // ~ only when there are two (strikethrough)
  if ((s.match(/~/g) ?? []).length > 1) s = s.replace(/~/g, '\\~');
  if (atStart) {
    s = s
      .replace(/^(\s*)(#{1,6})(?=\s|$)/, '$1\\$2')
      .replace(/^(\s*)>/, '$1\\>')
      .replace(/^(\s*)([-+*])(?=\s|$)/, '$1\\$2')
      .replace(/^(\s*\d+)([.)])(?=\s|$)/, '$1\\$2')
      .replace(/^(\s*)(=+|-+)\s*$/, '$1\\$2');
  }
  return s;
}

const isWiki = (n) => (n.nodeName === 'A' || n.nodeName === 'SPAN') && n.getAttribute('data-wiki') && n.getAttribute('data-target') !== null;

/** The wiki link an element of the editor stands for. */
export function wikiSource(target, text, explicit) {
  target = (target ?? '').replace(/[<>[\]|\n]/g, '').trim();
  text = (text ?? '').replace(/\s+/g, ' ').replace(/[<>]/g, '').replace(/\]\]/g, '] ]').trim();
  if (!target) return text;
  // a label stays even when it equals the target: "[[x|x]]" is not changed to "[[x]]"
  return explicit && text ? `[[${target}|${text}]]` : `[[${target}]]`;
}

/** Text of a <pre>: <br> are line breaks. */
function preText(node) {
  const c = node.cloneNode(true);
  for (const br of Array.from(c.getElementsByTagName('br'))) br.parentNode.replaceChild(c.ownerDocument.createTextNode('\n'), br);
  return c.textContent.replace(/\n$/, '');
}

function cellText(content) {
  return content.replace(/\n+/g, ' ').replace(/(^|[^\\])\|/g, '$1\\|').trim();
}

function alignOf(cell) {
  const a = (cell.getAttribute('style') ?? '').match(/text-align:\s*(left|center|right)/i)?.[1]?.toLowerCase() ?? cell.getAttribute('align');
  return a === 'center' ? ':---:' : a === 'right' ? '---:' : a === 'left' ? ':---' : '---';
}

/** A link or picture address for `(…)`: spaces and <> encoded, parentheses escaped (same address). */
export function mdUrl(url) {
  return url.replace(/[ <>]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`).replace(/[()]/g, '\\$&');
}

function mdTitle(title) {
  return title ? ` "${title.replace(/["\\]/g, '\\$&')}"` : '';
}

// text of the code blocks of the current conversion, put back after the clean-up
let codes = [];

function rowsOf(table) {
  return Array.from(table.rows ?? table.querySelectorAll('tr'));
}

export function createTurndown() {
  const td = new TurndownService({
    headingStyle: 'atx',
    hr: '---',
    bulletListMarker: '-',
    codeBlockStyle: 'fenced',
    fence: '```',
    emDelimiter: '*',
    strongDelimiter: '**',
    linkStyle: 'inlined',
    // the server renders single line breaks as breaks (EleLa's plain texts)
    br: '',
    // spaces in inline code stay as they are
    preformattedCode: true,
  });
  td.escape = escapeText;
  td.remove(['script', 'style', 'iframe', 'object', 'embed', 'noscript', 'template', 'head']);

  td.addRule('heading', {
    filter: ['h1', 'h2', 'h3', 'h4', 'h5', 'h6'],
    replacement: (content, node) => {
      const text = content.replace(/\s*\n\s*/g, ' ').trim();
      return text ? `\n\n${'#'.repeat(Number(node.nodeName[1]))} ${text}\n\n` : '';
    },
  });

  td.addRule('strikethrough', {
    filter: ['del', 's', 'strike'],
    replacement: (content) => (content.trim() ? `~~${content}~~` : content),
  });

  // lists: "- item" / "1. item", nested content indented to the text column
  td.addRule('listItem', {
    filter: 'li',
    replacement: (content, node) => {
      const parent = node.parentNode;
      let prefix = '- ';
      if (parent?.nodeName === 'OL') {
        const start = Number(parent.getAttribute('start')) || 1;
        prefix = `${start + Array.prototype.indexOf.call(parent.children, node)}. `;
      }
      // the task box goes in front, even when text was typed before it
      let task = '';
      content = content.replace(/^\n+/, '').replace(new RegExp(`${TASK}([x ])[ \\t]*`), (_m, c, at) => {
        task = `[${c}] `;
        return at === 0 || /\s$/.test(content.slice(0, at)) ? '' : ' ';
      });
      content = content.replace(/^[ \t]+/, task ? '' : '$&');
      content = (task + content)
        .replace(/^\n+/, '')
        .replace(/\n+$/, '\n')
        // task list: "[x] text" with exactly one space
        .replace(/^\[( |x)\]\s*/, '[$1] ')
        .replace(/\n/gm, `\n${' '.repeat(prefix.length)}`);
      return prefix + content + (node.nextSibling && !/\n$/.test(content) ? '\n' : '');
    },
  });

  // task list checkbox at the start of a list item
  td.addRule('taskCheckbox', {
    filter: (node) => node.nodeName === 'INPUT',
    replacement: (_content, node) => {
      if ((node.getAttribute('type') ?? '').toLowerCase() !== 'checkbox') return '';
      let box = node.parentNode;
      if (box?.nodeName === 'P' && box.parentNode?.nodeName === 'LI' && box.parentNode.firstElementChild === box) box = box.parentNode;
      if (box?.nodeName !== 'LI') return '';
      return node.hasAttribute('checked') || node.checked ? `${TASK}x` : `${TASK} `;
    },
  });

  // fenced code blocks, also a bare <pre> (the editor's "Code" block)
  td.addRule('codeBlock', {
    filter: 'pre',
    replacement: (_content, node) => {
      // <pre><code>…</code></pre>; text typed at the end of a block can land behind the <code>
      const code = node.querySelector('code');
      const onlyCode = code && code.parentNode === node && Array.from(node.childNodes).every((n) => n === code || (n.nodeType === 3 && !n.nodeValue.trim()));
      const lang = (((code ?? node).getAttribute('class') ?? '').match(/language-([\w+#.-]+)/) ?? [])[1] ?? '';
      const text = preText(onlyCode ? code : node);
      const runs = text.match(/`{3,}/g) ?? [];
      // an indented code block (marked by the server) is written indented again
      if (/(^|\s)indented(\s|$)/.test(node.getAttribute('class') ?? '') && text.trim() && !lang) {
        codes.push(text.split('\n').map((l) => (l ? `    ${l}` : l)).join('\n'));
        return `\n\n${CODE}${codes.length - 1}${CODE}\n\n`;
      }
      const fence = '`'.repeat(Math.max(3, ...runs.map((r) => r.length + 1)));
      // the text itself is put in after the clean-up of the Markdown (it must stay as it is)
      codes.push(text);
      const body = text ? `${CODE}${codes.length - 1}${CODE}\n` : '';
      return `\n\n${fence}${lang}\n${body}${fence}\n\n`;
    },
  });

  // GFM pipe tables; the first row is the header row
  td.addRule('tableCell', {
    filter: ['th', 'td'],
    replacement: (content, node) => {
      const first = !node.previousElementSibling;
      return `${first ? '| ' : ' '}${cellText(content)} |`;
    },
  });
  td.addRule('tableRow', {
    filter: 'tr',
    replacement: (content, node) => {
      const table = node.closest('table');
      const rows = table ? rowsOf(table) : [];
      let out = `\n${content.trim() || '|  |'}`;
      if (rows[0] === node) out += `\n| ${Array.from(node.cells).map(alignOf).join(' | ')} |`;
      return out;
    },
  });
  td.addRule('tableSection', {
    filter: ['thead', 'tbody', 'tfoot'],
    replacement: (content) => content,
  });
  td.addRule('table', {
    filter: 'table',
    replacement: (content) => `\n\n${content.replace(/^\n+/, '')}\n\n`,
  });
  td.addRule('tableCaption', { filter: ['caption', 'colgroup', 'col'], replacement: () => '' });

  td.addRule('link', {
    filter: (node) => node.nodeName === 'A' && node.getAttribute('href') !== null,
    replacement: (content, node) => {
      const href = node.getAttribute('href').trim();
      if (!content.trim()) return content;
      // the address shown as the text: an autolink (only where one can hold it)
      const text = node.textContent.replace(/[\uE000\u200b]/g, '').trim();
      if (/^(https?|mailto):[^\s<>]*$/i.test(href) && text === href) return `<${href}>`;
      if (/^mailto:[^\s<>@]+@[^\s<>@]+$/i.test(href) && `mailto:${text}`.toLowerCase() === href.toLowerCase()) return `<${text}>`;
      // an address the server does not show as a link (e.g. relative, file:) is kept as
      // written: it is not lost, and the visual editor warns when it is entered
      return `[${content}](${mdUrl(href)}${mdTitle(node.getAttribute('title'))})`;
    },
  });

  td.addRule('image', {
    filter: 'img',
    replacement: (_content, node) => {
      const src = (node.getAttribute('src') ?? '').trim();
      const alt = escapeText((node.getAttribute('alt') ?? '').replace(/\s+/g, ' ')).replace(/\]/g, '\\]');
      const url = mdUrl(src);
      if (src && (ownImage(src) || (keepRelative && relativeImage(src)))) return `![${alt}](${url}${mdTitle(node.getAttribute('title'))})`;
      // a picture from another server becomes a link, as the server shows it
      if (src && safeUrl(src)) return `[${alt || url}](${url})`;
      return alt;
    },
  });

  // wiki links last: they win over the link rule
  td.addRule('wikiLink', {
    filter: (node) => isWiki(node),
    replacement: (_content, node) => {
      const text = node.textContent;
      const shown = node.getAttribute('data-shown');
      const explicit = node.hasAttribute('data-label') || (shown !== null && text.trim() !== shown.trim());
      return wikiSource(node.getAttribute('data-target'), text, explicit);
    },
  });
  return td;
}

/**
 * No-break spaces (runs of spaces, indentation) become spaces again. Only at the
 * start of a paragraph more than three would make it a code block: those stay
 * no-break spaces (they look the same in EleLa).
 */
function nbspToSpaces(md) {
  if (!md.includes(NBSP)) return md;
  const lines = md.split('\n');
  return lines
    .map((line, i) => {
      if (!line.includes(NBSP)) return line;
      let lead = line.match(/^[ \u00a0]*/)[0];
      const rest = line.slice(lead.length).replaceAll(NBSP, ' ');
      const paraStart = i === 0 || !lines[i - 1].replaceAll(NBSP, ' ').trim();
      const regular = lead.match(/^ */)[0].length;
      if (!paraStart || lead.length <= regular + 3) lead = ' '.repeat(lead.length);
      return lead + rest;
    })
    .join('\n');
}

/** Puts the text of the code blocks back, each line with the prefix of its block (list indent, "> "). */
function restoreCode(md) {
  return md.replace(new RegExp(`^(.*?)${CODE}(\\d+)${CODE}$`, 'gm'), (_m, pre, n) =>
    codes[Number(n)]
      .split('\n')
      .map((l, i) => (i === 0 || l ? pre + l : pre.trimEnd()))
      .join('\n'),
  );
}

/**
 * Two or more blank lines in a row outside code blocks: Markdown (and so the visual
 * editor) keeps only one, EleLa's plain text shows them all.
 */
export function hasBlankRuns(md) {
  let fence = null;
  let blank = 0;
  let text = false;
  for (const line of (md ?? '').replace(/\r\n?/g, '\n').split('\n')) {
    const f = line.match(/^\s*(`{3,}|~{3,})/)?.[1];
    if (fence) {
      if (f && f[0] === fence[0] && f.length >= fence.length) fence = null;
      continue;
    }
    if (f) { fence = f; blank = 0; continue; }
    // blank lines at the start or the end of the text do not count (nobody sees them)
    if (line.trim()) {
      if (text && blank >= 2) return true;
      text = true;
      blank = 0;
    } else blank++;
  }
  return false;
}

let shared;
/**
 * Markdown of the editor's HTML. `relativeImages`: pictures with a relative path stay
 * pictures (project wiki: `bilder/a.png` next to the page); else they are dropped as
 * the knowledge base's server would not show them.
 */
export function htmlToMarkdown(html, { relativeImages = false } = {}) {
  shared ??= createTurndown();
  keepRelative = relativeImages;
  let input = html ?? '';
  if (typeof DOMParser !== 'undefined') {
    const body = new DOMParser().parseFromString(`<!DOCTYPE html><html><body>${input}</body></html>`, 'text/html').body;
    markLineStarts(body);
    input = body;
  }
  codes = [];
  try {
    const md = nbspToSpaces(shared.turndown(input).replaceAll(LINE_START, ''))
      .replace(/[ \t]+$/gm, '')
      .replace(/\n{3,}/g, '\n\n')
      // leading blank lines go, the indentation of the first line stays
      .replace(/^\n+/, '')
      .trimEnd();
    return restoreCode(md);
  } finally {
    keepRelative = false;
    codes = [];
  }
}
