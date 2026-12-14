// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Project wiki (wiki/*.md in the project folder): helpers without Svelte, tested with node.
//
// The server renders a picture of the wiki (`![x](bilder/a.png)`, relative to the page)
// with the address it loads from, `/api/projects/<id>/wiki/files/<path below wiki/>`. The
// visual editor writes that address back into the Markdown; `picturesRelative` turns it
// into the path relative to the page again, so the file stays readable in the repository
// (GitHub, an editor, KiCad's folder) and moves along with the page's folder.

/** Folder of a page below wiki/ ("" for a page at the top). */
export function pageDir(page) {
  const i = (page ?? '').lastIndexOf('/');
  return i < 0 ? '' : page.slice(0, i);
}

/** Path `target` (below wiki/) relative to folder `fromDir` (below wiki/). */
export function relativeTo(fromDir, target) {
  const from = (fromDir ?? '').split('/').filter(Boolean);
  const to = (target ?? '').split('/').filter(Boolean);
  let i = 0;
  while (i < from.length && i < to.length - 1 && from[i] === to[i]) i++;
  return [...Array(from.length - i).fill('..'), ...to.slice(i)].join('/');
}

/** An address for `(…)` in Markdown: spaces and <> encoded, parentheses escaped. */
function mdUrl(url) {
  return url.replace(/[ <>]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`).replace(/[()]/g, '\\$&');
}

/**
 * Markdown of the editor → the pictures of project `id`'s wiki relative to page `page`.
 * Addresses of an older state (`?version=`, `?commit=`) are left alone (never edited).
 */
export function picturesRelative(md, id, page) {
  const prefix = `/api/projects/${id}/wiki/files/`;
  const dir = pageDir(page);
  const esc = prefix.replace(/[.*+?^${}()|[\]\\/]/g, '\\$&');
  return (md ?? '').replace(new RegExp(`(!\\[(?:\\\\.|[^\\]\\\\])*\\]\\()${esc}((?:\\\\.|[^\\s()\\\\?#])+)(?=[\\s)])`, 'g'), (m, head, enc) => {
    let path;
    try {
      path = enc.replace(/\\([()])/g, '$1').split('/').map(decodeURIComponent).join('/');
    } catch {
      return m;
    }
    return head + mdUrl(relativeTo(dir, path));
  });
}

/**
 * Pictures of the wiki in server HTML get the read-only key (`?token=`) when the browser
 * works with the API token instead of a login (an <img> sends no header). The editor
 * gets it too; `withoutReadKey` takes it out of the Markdown again (the key must never
 * land in a page).
 */
export function withReadKey(html, key) {
  if (!key) return html ?? '';
  const k = encodeURIComponent(key);
  return (html ?? '').replace(/(<img src="\/api\/projects\/\d+\/wiki\/files\/[^"?]*)(\?[^"]*)?"/g, (_m, path, query) => `${path}${query ? `${query}&amp;` : '?'}token=${k}"`);
}

/** An address of a wiki picture with the read-only key (an uploaded picture in the editor). */
export function urlWithReadKey(url, key) {
  if (!key || !url) return url;
  return `${url}${url.includes('?') ? '&' : '?'}token=${encodeURIComponent(key)}`;
}

/** Markdown with the read-only key taken out of the addresses of wiki pictures. */
export function withoutReadKey(md) {
  return (md ?? '').replace(/(\/api\/projects\/\d+\/wiki\/files\/[^\s)?#"]*)\?([^\s)#"]*)/g, (_m, path, q) => {
    const rest = q.split(/&(?:amp;)?/).filter((p) => p && !p.startsWith('token=')).join('&');
    return rest ? `${path}?${rest}` : path;
  });
}

/** The page a link of a rendered page leads to, or null (not a link into the wiki). */
export function linkedPage(a) {
  if (!a) return null;
  const direct = a.getAttribute('data-wikipage');
  if (direct) return direct;
  if (a.getAttribute('data-wiki') !== 'seite') return null;
  const href = a.getAttribute('href') ?? '';
  const q = href.indexOf('?');
  if (q < 0) return null;
  return new URLSearchParams(href.slice(q + 1)).get('wiki');
}

/** Title shown for a page: its last part, the start page is "Start" (`startLabel`). */
export function pageTitle(page, startLabel = 'Start') {
  if (page === 'index') return startLabel;
  const i = page.lastIndexOf('/');
  return i < 0 ? page : page.slice(i + 1);
}

// Unsaved drafts per project and page, kept while the app runs: switching the tab of the
// project view unmounts the wiki, its draft comes back when the page is opened again.
const drafts = new Map();
export const draftKey = (id, page) => `${id}\u0000${page}`;
export function keepDraft(id, page, draft) {
  if (draft) drafts.set(draftKey(id, page), draft);
  else drafts.delete(draftKey(id, page));
}
export function takeDraft(id, page) {
  const d = drafts.get(draftKey(id, page)) ?? null;
  drafts.delete(draftKey(id, page));
  return d;
}
