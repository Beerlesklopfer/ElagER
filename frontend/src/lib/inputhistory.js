// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Input history like a shell: Up shows the previous question, Down the next one;
// past the newest entry the text typed before browsing comes back.
// Kept per browser and user in localStorage (only the user's own questions, never answers).

export const HISTORY_MAX = 50;

// storage key of one user: several people sharing a browser do not see each other's questions
export function historyKey(base, user) {
  const u = String(user ?? '').trim();
  return u ? `${base}.${encodeURIComponent(u)}` : base;
}

export function createHistory(key, storage = globalThis.localStorage, max = HISTORY_MAX) {
  let items = [];
  try {
    const raw = JSON.parse(storage?.getItem(key) ?? '[]');
    if (Array.isArray(raw)) items = raw.filter((x) => typeof x === 'string' && x.trim()).slice(-max);
  } catch { items = []; }
  // pos === items.length: not browsing (editing the draft)
  let pos = items.length;
  let draft = '';

  function save() {
    try { storage?.setItem(key, JSON.stringify(items)); } catch { /* storage full or blocked: keep in memory */ }
  }

  return {
    get items() { return items.slice(); },
    // a question was sent: append (no repeat of the last one), stop browsing
    push(text) {
      const q = String(text ?? '').trim();
      pos = items.length;
      draft = '';
      if (!q) return;
      if (items[items.length - 1] !== q) {
        items.push(q);
        if (items.length > max) items = items.slice(-max);
        save();
      }
      pos = items.length;
    },
    // Up: returns the text to show, or null when nothing changes
    up(current) {
      if (!items.length || pos === 0) return null;
      if (pos === items.length) draft = String(current ?? '');
      pos -= 1;
      return items[pos];
    },
    // Down: next newer entry, past the newest the draft; null when not browsing
    down() {
      if (pos >= items.length) return null;
      pos += 1;
      return pos === items.length ? draft : items[pos];
    },
    // the user typed: browsing ends, the edited text is the new draft
    reset() { pos = items.length; },
    clear() { items = []; pos = 0; draft = ''; save(); },
  };
}
