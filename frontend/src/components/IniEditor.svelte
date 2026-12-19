<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Editor for one settings file (EleLa.ini or ElageR.ini) as delivered by
  // GET /api/settings: documented parameters as form fields, everything else in
  // the file as plain entries. Only changed entries are sent; the server keeps
  // comments, order and encoding. Secrets are never shown, only replaced or removed.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import PathField from './PathField.svelte';

  // maps: path translation of the server ({from, to}, '/'-normalised); EleLa.ini
  // gets the paths EleLa's clients see, the chooser browses the server's.
  let { file, maps = [], onsaved, dirty = $bindable(0) } = $props();

  const K = (s, k) => `${s.toLowerCase()}\u0000${k.toLowerCase()}`;
  let edits = $state({}); // K → string | null (remove)
  let saving = $state(false);
  let adding = $state({ section: '', key: '', value: '' });
  let test = $state(null);
  let addedNames = $state({}); // K → original spelling of entries added here
  let removed = $state({}); // secrets marked for removal (survive typing and clearing again)
  function secretInput(key, x) {
    if (x) edits[key] = x;
    else if (removed[key]) edits[key] = null;
    else delete edits[key];
  }
  function removeSecret(key) { removed[key] = true; edits[key] = null; }
  function undoSecret(key) { delete removed[key]; delete edits[key]; }
  let testing = $state(false);

  $effect(() => { file.fingerprint; edits = {}; addedNames = {}; removed = {}; test = null; });

  const ro = $derived(!file.writable);
  // first occurrence wins, like EleLa's TIniFile reads the file
  const stored = $derived(Object.fromEntries([...file.entries].reverse().map((e) => [K(e.section, e.key), e])));
  const known = $derived(new Set(file.schema.map((p) => K(p.section, p.key))));
  const sections = $derived.by(() => {
    const out = [];
    const seen = new Map();
    const sec = (name) => {
      const k = name.toLowerCase();
      if (!seen.has(k)) { seen.set(k, { name, params: [], extra: [] }); out.push(seen.get(k)); }
      return seen.get(k);
    };
    for (const p of file.schema) sec(p.section).params.push(p);
    const extraSeen = new Set();
    for (const e of file.entries) {
      const k = K(e.section, e.key);
      if (known.has(k) || extraSeen.has(k)) continue;
      extraSeen.add(k);
      sec(e.section).extra.push(e);
    }
    for (const k of Object.keys(edits)) {
      if (known.has(k) || extraSeen.has(k) || stored[k]) continue;
      const [s, key] = k.split('\u0000');
      extraSeen.add(k);
      sec(addedNames[k]?.section ?? s).extra.push({ section: addedNames[k]?.section ?? s, key: addedNames[k]?.key ?? key, value: '', set: false, secret: false });
    }
    return out;
  });
  function current(s, k) {
    const key = K(s, k);
    if (key in edits) return edits[key] ?? '';
    return stored[key]?.value ?? '';
  }
  function setVal(s, k, v) {
    const key = K(s, k);
    const orig = stored[key]?.value ?? '';
    // an emptied documented parameter is removed (EleLa then uses its default)
    if (v.trim() === '' && known.has(key)) {
      if (stored[key]) edits[key] = null;
      else delete edits[key];
    } else if (v === orig && stored[key]) delete edits[key];
    else edits[key] = v;
  }
  const count = $derived(Object.keys(edits).length);
  $effect(() => { dirty = count; });

  // same rule as the server (ElagerIni::flag)
  const truthy = (v) => ['1', 'true', 'yes'].includes(String(v ?? '').trim().toLowerCase());

  // --- paths: EleLa form (\\PDC\…, relative to the EleLa.ini) ↔ server path
  const baseDir = $derived((file.path ?? '').replace(/[\\/][^\\/]*$/, ''));
  const slash = (p) => p.replace(/\\/g, '/');
  const isAbs = (p) => /^([A-Za-z]:|\/)/.test(slash(p));
  const under = (p, prefix) => p.toLowerCase().startsWith(prefix.toLowerCase()) && (p.length === prefix.length || prefix.endsWith('/') || p[prefix.length] === '/');
  function toServer(v) {
    let p = slash((v ?? '').trim());
    if (!p) return '';
    const m = maps.find((x) => under(p, x.from));
    if (m) p = m.to + p.slice(m.from.length);
    else if (!isAbs(p) && baseDir) p = `${slash(baseDir)}/${p.replace(/^\.\//, '')}`;
    return p;
  }
  function fromServer(p) {
    if (file.id !== 'elela') return p;
    const sp = slash(p); // Windows server: C:\\Data → C:/Data, like the maps
    // longest local prefix; among equal ones a form EleLa on Windows reads (UNC,
    // drive, placeholder) before a Unix one such as a gvfs mount (as files::stored)
    const winForm = (f) => /^(\/\/|[A-Za-z]:|\(\$)/.test(f);
    const len = (x) => x.to.replace(/\/+$/, '').length;
    const m = [...maps].sort((a, b) => len(b) - len(a) || winForm(b.from) - winForm(a.from)).find((x) => under(sp, x.to));
    if (!m) return p;
    p = sp;
    const out = m.from + p.slice(m.to.length);
    // Windows forms (\\server\share, H:) get backslashes again
    return /^(\/\/|[A-Za-z]:)/.test(m.from) ? out.replace(/\//g, '\\') : out;
  }

  const tx = (k) => { const s = t(k); return s === k ? null : s; };
  const label = (p) => tx(`ini.${file.id}.${p.section}.${p.key}`) ?? p.key;
  const hint = (p) => tx(`ini.${file.id}.${p.section}.${p.key}.hint`);
  const secLabel = (s) => tx(`ini.${file.id}.sec.${s}`) ?? s;

  function secretState(s, k) {
    const key = K(s, k);
    if (key in edits) return edits[key] === null ? 'remove' : 'new';
    return stored[key]?.set ? 'set' : 'unset';
  }

  function nameOf(key) {
    // original spelling for the request (server matches case-insensitively)
    if (stored[key]) return { section: stored[key].section, key: stored[key].key };
    const p = file.schema.find((x) => K(x.section, x.key) === key);
    if (p) return { section: p.section, key: p.key };
    return addedNames[key];
  }

  async function save() {
    saving = true;
    try {
      const changes = Object.entries(edits).map(([k, v]) => ({ ...nameOf(k), value: v === null ? null : v }));
      const restart = changes.some((c) => file.schema.find((p) => K(p.section, p.key) === K(c.section, c.key))?.elager);
      await api.put(`/settings/${file.id}`, { fingerprint: file.fingerprint, changes });
      toast(restart ? t('ini.saved_restart') : t('common.saved'));
      edits = {};
      addedNames = {};
      onsaved?.();
    } catch (e) {
      fail(e);
    } finally {
      saving = false;
    }
  }

  function addEntry(e) {
    e.preventDefault();
    const s = adding.section.trim(), k = adding.key.trim();
    if (!s || !k) return;
    const key = K(s, k);
    addedNames[key] = { section: s, key: k };
    edits[key] = adding.value;
    adding = { section: s, key: '', value: '' };
  }

  async function testDb() {
    testing = true;
    test = null;
    const v = (k) => current('DB', k);
    const pw = edits[K('DB', 'Password')];
    try {
      test = await api.post('/settings/test-db', {
        protocol: v('Protocol'), hostname: v('HostName'), port: v('Port'), database: v('Database'), user: v('User'),
        password: typeof pw === 'string' ? pw : pw === null ? '' : undefined,
      });
    } catch (e) {
      test = { ok: false, message: e.message };
    } finally {
      testing = false;
    }
  }
  const id = (p) => `ini-${file.id}-${p.section}-${p.key}`;
</script>

<div class="ini">
  <header class="panel head">
    <div class="row wrap">
      <span class="mono path">{file.path ?? '—'}</span>
      {#if file.path && !file.exists}<span class="chip copper">{t('ini.new_file')}</span>{/if}
      {#if file.ansi}<span class="chip">ANSI</span>{/if}
      {#if ro}<span class="chip warn">{t('common.readonly')}</span>{/if}
    </div>
    <p class="note">{t(`ini.${file.id}.note`)}</p>
    {#if file.locked}<p class="note warn">{file.locked}</p>{/if}
  </header>

  {#each sections as sec (sec.name)}
    <section class="panel">
      <h3>{secLabel(sec.name)} <span class="mono sec">[{sec.name}]</span></h3>
      <div class="grid">
        {#each sec.params as p (p.key)}
          {@const v = current(p.section, p.key)}
          {@const changed = K(p.section, p.key) in edits}
          <div class="f" class:changed>
            <label for={id(p)}>{label(p)} <span class="mono key">{p.key}</span></label>
            {#if p.type === 'bool'}
              <label class="check"><input id={id(p)} type="checkbox" disabled={ro} checked={truthy(v || p.default)}
                onchange={(e) => setVal(p.section, p.key, e.currentTarget.checked ? '1' : '0')} /> {t('ini.on')}</label>
            {:else if p.type === 'choice'}
              <select id={id(p)} disabled={ro} value={v} onchange={(e) => setVal(p.section, p.key, e.currentTarget.value)}>
                <option value="">{t('ini.default', { v: p.default || '—' })}</option>
                {#each p.values as c}<option value={c}>{tx(`ini.${file.id}.${p.section}.${p.key}.${c}`) ?? c}</option>{/each}
              </select>
            {:else if p.type === 'suggest'}
              <input id={id(p)} type="text" list={`${id(p)}-l`} disabled={ro} value={v} placeholder={p.default}
                oninput={(e) => setVal(p.section, p.key, e.currentTarget.value)} />
              <datalist id={`${id(p)}-l`}>{#each p.values as c}<option value={c}></option>{/each}</datalist>
            {:else if p.type === 'int'}
              <input id={id(p)} type="number" min={p.min} max={p.max} disabled={ro} value={v} placeholder={p.default}
                oninput={(e) => setVal(p.section, p.key, e.currentTarget.value)} />
            {:else if p.type === 'dir' || p.type === 'dirs' || p.type === 'file'}
              <PathField id={id(p)} mode={p.type === 'file' ? 'file' : 'dir'} ext={p.ext ?? ''} multi={p.type === 'dirs'}
                disabled={ro} placeholder={p.default} {toServer} {fromServer}
                bind:value={() => current(p.section, p.key), (x) => setVal(p.section, p.key, x)} />
            {:else if p.type === 'secret'}
              {@const s = secretState(p.section, p.key)}
              <div class="row">
                <input id={id(p)} type="password" class="grow" autocomplete="new-password" disabled={ro}
                  value={typeof edits[K(p.section, p.key)] === 'string' ? edits[K(p.section, p.key)] : ''}
                  placeholder={t(`ini.secret_${s}`)}
                  oninput={(e) => secretInput(K(p.section, p.key), e.currentTarget.value)} />
                {#if s === 'set'}
                  <button type="button" class="btn small quiet danger" disabled={ro} onclick={() => removeSecret(K(p.section, p.key))}>{t('ini.remove')}</button>
                {:else if s === 'remove' || s === 'new'}
                  <button type="button" class="btn small quiet" onclick={() => undoSecret(K(p.section, p.key))}>{t('ini.undo')}</button>
                {/if}
              </div>
            {:else if p.type === 'auto'}
              <input id={id(p)} type="text" class="mono" value={v} disabled />
            {:else}
              <input id={id(p)} type="text" disabled={ro} value={v} placeholder={p.default}
                oninput={(e) => setVal(p.section, p.key, e.currentTarget.value)} />
            {/if}
            {#if hint(p)}<span class="hint">{hint(p)}</span>{/if}
          </div>
        {/each}

        {#each sec.extra as e (e.key)}
          {@const changed = K(e.section, e.key) in edits}
          <div class="f" class:changed>
            <label for={`x-${file.id}-${e.section}-${e.key}`}><span class="mono">{e.key}</span> <span class="chip">{t('ini.unknown')}</span></label>
            <div class="row">
              {#if e.secret}
                <input id={`x-${file.id}-${e.section}-${e.key}`} type="password" class="grow" autocomplete="new-password" disabled={ro}
                  value={typeof edits[K(e.section, e.key)] === 'string' ? edits[K(e.section, e.key)] : ''}
                  placeholder={t(`ini.secret_${secretState(e.section, e.key)}`)}
                  oninput={(ev) => secretInput(K(e.section, e.key), ev.currentTarget.value)} />
              {:else}
                <input id={`x-${file.id}-${e.section}-${e.key}`} type="text" class="mono grow" disabled={ro || edits[K(e.section, e.key)] === null}
                  value={current(e.section, e.key)} oninput={(ev) => setVal(e.section, e.key, ev.currentTarget.value)} />
              {/if}
              {#if edits[K(e.section, e.key)] === null}
                <button type="button" class="btn small quiet" onclick={() => undoSecret(K(e.section, e.key))}>{t('ini.undo')}</button>
              {:else if stored[K(e.section, e.key)]}
                <button type="button" class="btn small quiet danger" disabled={ro} onclick={() => removeSecret(K(e.section, e.key))}>{t('ini.remove')}</button>
              {/if}
            </div>
          </div>
        {/each}
      </div>

      {#if file.id === 'elela' && sec.name.toLowerCase() === 'db'}
        <div class="row test">
          <button type="button" class="btn small" disabled={testing} onclick={testDb}>{testing ? t('common.loading') : t('ini.test_db')}</button>
          {#if test}<span class:ok={test.ok} class:bad={!test.ok} class="result">{test.message}</span>{/if}
        </div>
      {/if}
    </section>
  {/each}

  {#if !ro}
    <form class="panel add" onsubmit={addEntry}>
      <h3>{t('ini.add_entry')}</h3>
      <div class="row wrap">
        <input type="text" class="mono" placeholder={t('ini.section')} bind:value={adding.section} aria-label={t('ini.section')} />
        <input type="text" class="mono" placeholder={t('ini.key')} bind:value={adding.key} aria-label={t('ini.key')} />
        <input type="text" class="mono grow" placeholder={t('ini.value')} bind:value={adding.value} aria-label={t('ini.value')} />
        <button class="btn small" type="submit" disabled={!adding.section.trim() || !adding.key.trim()}>{t('common.new')}</button>
      </div>
    </form>
  {/if}

  {#if count}
    <div class="savebar panel" role="region" aria-label={t('ini.unsaved', { n: count })}>
      <span class="grow">{t('ini.unsaved', { n: count })}</span>
      <button class="btn" onclick={() => { edits = {}; addedNames = {}; removed = {}; }} disabled={saving}>{t('ini.discard')}</button>
      <button class="btn primary" onclick={save} disabled={saving || ro}>{t('common.save')}</button>
    </div>
  {/if}
</div>

<style>
  .ini { display: grid; gap: var(--s4); }
  section, .head, .add { padding: var(--s4); display: grid; gap: var(--s3); }
  h3 { margin: 0; font-size: 1rem; }
  .sec, .key { color: var(--ink-3); font-weight: 400; font-size: 0.78rem; }
  .path { word-break: break-all; }
  .wrap { flex-wrap: wrap; }
  .note { margin: 0; color: var(--ink-2); font-size: 0.88rem; }
  .note.warn { color: #6d4c06; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 22rem), 1fr)); gap: var(--s3) var(--s4); }
  .f { display: grid; gap: 2px; align-content: start; font-size: 0.86rem; color: var(--ink-2); padding-left: var(--s2); border-left: 3px solid transparent; }
  .f.changed { border-left-color: var(--copper); }
  .f input, .f select { font-size: 0.95rem; color: var(--ink); width: 100%; }
  .f .row input { width: auto; }
  .check { display: flex; gap: var(--s2); align-items: center; height: 34px; color: var(--ink); }
  .check input { width: auto; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .test .result { font-size: 0.88rem; }
  .ok { color: var(--green); }
  .bad { color: var(--red); }
  .savebar { position: sticky; bottom: var(--s3); display: flex; gap: var(--s2); align-items: center; padding: var(--s3) var(--s4); border-color: var(--copper); box-shadow: 0 2px 10px rgba(11, 61, 54, 0.15); }
</style>
