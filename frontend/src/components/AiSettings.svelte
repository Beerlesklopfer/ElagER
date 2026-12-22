<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // AI servers of the chat in the camera window: sections [KI <name>] of the ElageR.ini
  // (Url, ApiKey, CA and a list of models), the default server ([KI] Standard) and the
  // SearXNG address ([KI] Suche). Written through the settings writer (PUT /settings/elager):
  // only changed keys are sent, other keys and comments of a section stay; a renamed
  // server is moved by the server (its stored key goes along).
  // Typ=Anthropic: the Claude API (Url optional, default https://api.anthropic.com; models
  // listed by the Models API when a key is set, else typed by hand); absent = OpenAI-compatible.
  // Models: Modell<N>=<id>, Modell<N>.Name, Modell<N>.Kann (text,bild,ocr; missing =
  // automatic), Modell<N>.Rollen (chat,bild,ocr,suche; one model per role),
  // Modell<N>.Effort (Claude only: low … max; missing = the model's default). The old key
  // Modell stays the chat model when no numbered model has the role chat, and is kept
  // equal to the chat model (older versions read it).
  // Reading scanned incoming invoices ([KI] Belege=1, BelegeServer, BelegeModell; empty =
  // default server, its image model, else its chat model): the server follows a rename,
  // a deleted server falls back to the default.
  // The API key is write-only: the server only says whether one is set; an empty
  // field keeps it, "remove key" deletes it.
  import { untrack } from 'svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import PathField from './PathField.svelte';
  import Modal from './Modal.svelte';

  let { file, onsaved, dirty = $bindable(0) } = $props();
  // unique per instance: ids and the radio group must not clash with another copy
  const uid = $props.id();

  const lc = (s) => String(s ?? '').trim().toLowerCase();
  const endpointName = (sec) => { const m = /^ki (.+)$/i.exec(sec.trim()); return m ? m[1].trim() : null; };
  const FIELDS = [['url', 'Url'], ['ca', 'CA']];
  const ROLES = ['chat', 'bild', 'ocr', 'suche'];
  const CAPS = ['text', 'bild', 'ocr'];
  const EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max'];
  // Claude models offered with one click (Typ=Anthropic); the first one is prefilled
  const CLAUDE = [['claude-opus-5-5', 'Opus 5.5'], ['claude-sonnet-5-5', 'Sonnet 5.5'], ['claude-haiku-5-5', 'Haiku 5.5']];
  const CLAUDE_URL = 'https://api.anthropic.com';
  const isClaude = (s) => s?.typ === 'anthropic';
  const parseTyp = (v) => (['anthropic', 'claude'].includes(lc(v)) ? 'anthropic' : 'openai');
  // the address as it is stored: Claude takes it as typed (empty = the default address)
  const urlOf = (s) => (isClaude(s) ? String(s.url ?? '').trim() : completeUrl(s.url));
  const urlOk = (s) => (isClaude(s) && !urlOf(s)) || /^https?:\/\/\S+$/i.test(urlOf(s));  // the local AI (LM Studio style) listens on port 1234 under /v1: a bare host
  // ("eliezer", "http://eliezer") becomes http://eliezer:1234/v1, a host with
  // port but without path gets /v1; an address with a path stays as it is
  function completeUrl(v) {
    let u = String(v ?? '').trim();
    if (!u) return u;
    if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(u)) u = `http://${u}`;
    const m = /^([a-z][a-z0-9+.-]*:\/\/)([^/?#]+)(\/?)$/i.exec(u);
    if (!m) return u;
    const host = m[2];
    const hasPort = /^\[[^\]]*\]:\d+$/.test(host) || (!host.startsWith('[') && /:\d+$/.test(host));
    return `${m[1]}${host}${hasPort ? '' : ':1234'}/v1`;
  }

  let servers = $state([]);
  let defaultId = $state(null);
  let defaultTouched = $state(false);
  let search = $state('');
  let origSearch = '';
  // reading documents by AI: on/off, server (id of a server, '' = default, 'raw' = a name not found), model ('' = automatic)
  let docsOn = $state(false);
  let docsServer = $state('');
  let docsModel = $state('');
  // pages per document and the model's context window ('' = defaults 2 and 32768)
  let docsPages = $state('');
  // days the server keeps the conversations of the camera chat ([KI] ChatTage)
  let chatDays = $state('');
  let docsCtx = $state('');
  // Claude costs (aichat::costs): monthly limit in USD ([KI] Monatslimit) and the Admin API key of
  // the Claude Console ([KI] AdminKey, write-only like ApiKey: never sent to the browser)
  let costLimit = $state('');
  let adminKey = $state('');
  let adminKeySet = $state(false);
  let removeAdminKey = $state(false);
  let orig = $state({ docsOn: false, docsServer: '', docsModel: '', docsPages: '', docsCtx: '', chatDays: '', costLimit: '' });
  let origDefault = '';
  let nextId = 0;
  let saving = $state(false);
  let tests = $state({}); // id → {busy} | {ok, message, models}
  let vtests = $state({}); // `${id}/${model}` → {busy} | {ok, message}
  // servers to ask for their models again after the save (address or models changed)
  let requery = new Set();

  function first(sec, key) {
    return file.entries.find((e) => lc(e.section) === lc(sec) && lc(e.key) === lc(key));
  }

  const capsText = (c) => (c ? CAPS.filter((k) => c[k]).join(',') : '');
  function parseCaps(v) {
    const w = lc(v);
    if (!w || w === 'auto') return null;
    const parts = w.split(/[\s,;]+/);
    return { text: parts.includes('text'), bild: parts.some((p) => ['bild', 'image', 'vision'].includes(p)), ocr: parts.includes('ocr') };
  }
  const parseRoles = (v) => [...new Set(lc(v).split(/[\s,;]+/).map((r) => ({ image: 'bild', vision: 'bild', search: 'suche' })[r] ?? r).filter((r) => ROLES.includes(r)))];

  // the models of a section, like the server reads them (aichat::parse_models)
  function loadModels(sec) {
    const val = (k) => (first(sec, k)?.value ?? '').trim();
    const nums = [...new Set(file.entries.filter((e) => lc(e.section) === lc(sec)).map((e) => /^modell(\d+)$/i.exec(e.key.trim())?.[1]).filter(Boolean).map(Number))].sort((a, b) => a - b);
    const rows = [];
    for (const n of nums) {
      const id = val(`Modell${n}`);
      if (!id || rows.some((r) => lc(r.id) === lc(id))) continue;
      const o = { id, name: val(`Modell${n}.Name`), kann: val(`Modell${n}.Kann`), rollen: val(`Modell${n}.Rollen`), effort: lc(val(`Modell${n}.Effort`)) };
      const ex = ['', '.Name', '.Kann', '.Rollen', '.Effort'].filter((x) => first(sec, `Modell${n}${x}`)).map((x) => `Modell${n}${x}`);
      rows.push({ rid: nextId++, num: n, id, name: o.name, caps: parseCaps(o.kann), roles: parseRoles(o.rollen), effort: EFFORTS.includes(o.effort) ? o.effort : '', orig: o, origKeys: ex, legacy: false, deleted: false });
    }
    const legacy = val('Modell');
    if (legacy && !rows.some((r) => r.roles.includes('chat'))) {
      const r = rows.find((x) => lc(x.id) === lc(legacy));
      if (r) r.roles.unshift('chat');
      else rows.unshift({ rid: nextId++, num: null, id: legacy, name: '', caps: null, roles: ['chat'], effort: '', orig: null, origKeys: [], legacy: true, deleted: false });
    }
    for (const role of ROLES) {
      let seen = false;
      for (const r of rows) if (r.roles.includes(role)) { if (seen) r.roles = r.roles.filter((x) => x !== role); seen = true; }
    }
    // new models are numbered after every number in use, also of leftover keys like
    // "Modell7.Name" without "Modell7" (they would otherwise be taken over)
    const used = file.entries.filter((e) => lc(e.section) === lc(sec)).map((e) => /^modell(\d+)(\..*)?$/i.exec(e.key.trim())?.[1]).filter(Boolean).map(Number);
    return { rows, legacy, maxNum: Math.max(0, ...used) };
  }

  function load() {
    const list = [];
    const seen = new Set();
    for (const e of file.entries) {
      const name = endpointName(e.section);
      if (!name || seen.has(lc(e.section))) continue;
      seen.add(lc(e.section));
      const val = (k) => (first(e.section, k)?.value ?? '').trim();
      const orig = { url: val('Url'), ca: val('CA'), typ: parseTyp(val('Typ')) };
      const m = loadModels(e.section);
      list.push({
        id: nextId++, section: e.section, saved: true, name, origName: name, ...orig, orig,
        keySet: !!first(e.section, 'ApiKey')?.set, key: '', removeKey: false, deleted: false,
        models: m.rows, legacyModel: m.legacy, maxNum: m.maxNum,
        // every key of the section as written: deleting the server removes them all
        keys: [...new Set(file.entries.filter((x) => lc(x.section) === lc(e.section)).map((x) => x.key))],
      });
    }
    servers = list;
    origDefault = (first('KI', 'Standard')?.value ?? '').trim();
    defaultId = list.find((s) => lc(s.name) === lc(origDefault))?.id ?? null;
    defaultTouched = false;
    origSearch = (first('KI', 'Suche')?.value ?? '').trim();
    search = origSearch;
    const dv = (k) => (first('KI', k)?.value ?? '').trim();
    const o = { docsOn: ['1', 'true', 'yes'].includes(lc(dv('Belege'))), docsServer: dv('BelegeServer'), docsModel: dv('BelegeModell'), docsPages: dv('BelegeSeiten'), docsCtx: dv('BelegeKontext'), chatDays: dv('ChatTage'), costLimit: dv('Monatslimit') };
    orig = o;
    docsPages = o.docsPages;
    chatDays = o.chatDays;
    costLimit = o.costLimit;
    adminKey = '';
    adminKeySet = !!first('KI', 'AdminKey')?.set;
    removeAdminKey = false;
    docsCtx = o.docsCtx;
    docsOn = o.docsOn;
    docsServer = o.docsServer ? String(list.find((s) => lc(s.name) === lc(o.docsServer))?.id ?? 'raw') : '';
    docsModel = o.docsModel;
    tests = {};
    vtests = {};
    models = {};
    // after a save: ask the changed servers for their models and capabilities again
    const again = list.filter((s) => requery.has(lc(s.name)));
    requery = new Set();
    if (again.length) setTimeout(() => again.forEach((s) => queryModels(s)), 0);
  }
  // load() reads and writes state of this component (orig, servers, …): run untracked,
  // otherwise the effect depends on what it just wrote and invalidates itself without
  // end (effect_update_depth_exceeded, every later click is lost). It depends only on
  // the content of the file: the same file delivered again (same fingerprint) keeps
  // the unsaved edits.
  const fingerprint = $derived(file.fingerprint);
  $effect(() => { fingerprint; untrack(load); });

  const ro = $derived(!file.writable);
  const roTitle = $derived(ro ? t('aiset.ro_title') : '');
  const visible = $derived(servers.filter((s) => !s.deleted));
  // like the server: without a valid setting the first server is the default
  const effectiveDefault = $derived(visible.find((s) => s.id === defaultId)?.id ?? visible[0]?.id ?? null);
  const live = (s) => s.models.filter((r) => !r.deleted);
  const renamed = (s) => s.saved && s.name.trim() !== s.origName;
  const chatRow = (s) => live(s).find((r) => r.roles.includes('chat')) ?? null;
  const roleRow = (s, role) => live(s).find((r) => r.roles.includes(role)) ?? null;

  // a model row needs numbered keys unless it is the bare old "Modell" chat entry
  const needsNum = (r) => !r.legacy || r.num != null || r.name.trim() || r.caps || r.effort || !(r.roles.length === 1 && r.roles[0] === 'chat');

  function modelChanges(s, sec) {
    const out = [];
    let next = s.maxNum;
    for (const r of s.models) {
      if (r.deleted) {
        for (const k of r.origKeys) out.push({ section: sec, key: k, value: null });
        continue;
      }
      if (!needsNum(r)) continue;
      const n = r.num ?? ++next;
      const o = r.orig ?? { id: '', name: '', kann: '', rollen: '', effort: '' };
      // the effort counts only for Claude (kept as written for other servers)
      const effort = isClaude(s) ? r.effort ?? '' : EFFORTS.includes(o.effort) ? o.effort : '';
      const want = { id: r.id.trim(), name: r.name.trim(), kann: capsText(r.caps) || (r.caps ? 'keine' : ''), rollen: r.roles.join(','), effort };
      // "Kann" set by hand without any capability is written as "keine" (not automatic)
      const same = (a, b) => (a || '') === (b || '');
      const origKann = r.orig ? capsText(parseCaps(o.kann)) || (parseCaps(o.kann) ? 'keine' : '') : '';
      if (r.num == null) {
        // a new number: all four keys written (or cleared), nothing left over counts
        out.push({ section: sec, key: `Modell${n}`, value: want.id || null });
        out.push({ section: sec, key: `Modell${n}.Name`, value: want.name || null });
        out.push({ section: sec, key: `Modell${n}.Kann`, value: want.kann || null });
        out.push({ section: sec, key: `Modell${n}.Rollen`, value: want.rollen || null });
        out.push({ section: sec, key: `Modell${n}.Effort`, value: want.effort || null });
        continue;
      }
      if (!same(want.id, o.id)) out.push({ section: sec, key: `Modell${n}`, value: want.id || null });
      if (!same(want.name, o.name)) out.push({ section: sec, key: `Modell${n}.Name`, value: want.name || null });
      if (!same(want.kann, origKann)) out.push({ section: sec, key: `Modell${n}.Kann`, value: want.kann || null });
      if (!same(want.rollen, r.orig ? parseRoles(o.rollen).join(',') : '')) out.push({ section: sec, key: `Modell${n}.Rollen`, value: want.rollen || null });
      if (!same(want.effort, EFFORTS.includes(o.effort) ? o.effort : '')) out.push({ section: sec, key: `Modell${n}.Effort`, value: want.effort || null });
    }
    return out;
  }

  function serverChanges(s) {
    const sec = s.saved && !renamed(s) ? s.section : `KI ${s.name.trim()}`;
    const out = [];
    if (s.deleted) {
      if (s.saved) for (const k of s.keys) out.push({ section: s.section, key: k, value: null });
      return out;
    }
    for (const [f, k] of FIELDS) {
      const v = f === 'url' ? urlOf(s) : s[f].trim();
      if (!s.saved ? v : v !== s.orig[f]) out.push({ section: sec, key: k, value: v || null });
    }
    if (!s.saved ? isClaude(s) : s.typ !== s.orig.typ) out.push({ section: sec, key: 'Typ', value: isClaude(s) ? 'Anthropic' : null });
    if (s.key.trim()) out.push({ section: sec, key: 'ApiKey', value: s.key.trim() });
    else if (s.removeKey && s.keySet) out.push({ section: sec, key: 'ApiKey', value: null });
    const mc = modelChanges(s, sec);
    out.push(...mc);
    // the old key follows the chat model (kept where it exists, written for new servers)
    const chat = chatRow(s)?.id.trim() ?? '';
    if ((s.legacyModel || !s.saved) && chat !== s.legacyModel) out.push({ section: sec, key: 'Modell', value: chat || null });
    return out;
  }
  // the changes of one server (for "changed" marks and test buttons), renaming included
  const serverDirty = (s) => serverChanges(s).length > 0 || (renamed(s) && !s.deleted);

  const renames = $derived(visible.filter(renamed).map((s) => ({ from: s.section, to: `KI ${s.name.trim()}` })));
  const changes = $derived.by(() => {
    const out = servers.flatMap(serverChanges);
    const d = visible.find((s) => s.id === defaultId);
    const name = d ? d.name.trim() : '';
    // the stored default goes when its server is deleted or another is chosen,
    // and follows its server when it is renamed
    const lost = origDefault && !visible.some((s) => lc(s.origName ?? s.name) === lc(origDefault)) && servers.some((s) => s.deleted && lc(s.name) === lc(origDefault));
    const moved = visible.find((s) => renamed(s) && lc(s.origName) === lc(origDefault));
    if ((defaultTouched || lost) && name !== origDefault) out.push({ section: 'KI', key: 'Standard', value: name || null });
    else if (!defaultTouched && moved) out.push({ section: 'KI', key: 'Standard', value: moved.name.trim() });
    if (search.trim() !== origSearch) out.push({ section: 'KI', key: 'Suche', value: search.trim() || null });
    if (docsOn !== orig.docsOn) out.push({ section: 'KI', key: 'Belege', value: docsOn ? '1' : null });
    const ds = docsServerName();
    if (ds !== orig.docsServer) out.push({ section: 'KI', key: 'BelegeServer', value: ds || null });
    if (docsModel.trim() !== orig.docsModel) out.push({ section: 'KI', key: 'BelegeModell', value: docsModel.trim() || null });
    if (String(docsPages ?? '').trim() !== orig.docsPages) out.push({ section: 'KI', key: 'BelegeSeiten', value: String(docsPages ?? '').trim() || null });
    if (String(chatDays ?? '').trim() !== orig.chatDays) out.push({ section: 'KI', key: 'ChatTage', value: String(chatDays ?? '').trim() || null });
    if (String(docsCtx ?? '').trim() !== orig.docsCtx) out.push({ section: 'KI', key: 'BelegeKontext', value: String(docsCtx ?? '').trim() || null });
    if (String(costLimit ?? '').trim() !== orig.costLimit) out.push({ section: 'KI', key: 'Monatslimit', value: String(costLimit ?? '').trim() || null });
    if (adminKey.trim()) out.push({ section: 'KI', key: 'AdminKey', value: adminKey.trim() });
    else if (removeAdminKey && adminKeySet) out.push({ section: 'KI', key: 'AdminKey', value: null });
    return out;
  });
  $effect(() => { dirty = changes.length + renames.length; });

  function rowError(s, r) {
    if (!r.id.trim()) return t('aiset.err_model_id');
    if (/[\r\n]/.test(r.id) || /[\r\n]/.test(r.name)) return t('aiset.err_model_id');
    if (live(s).some((x) => x !== r && lc(x.id) === lc(r.id))) return t('aiset.err_model_dup', { model: r.id.trim() });
    return '';
  }
  function error(s) {
    const n = s.name.trim();
    if (!n || /[[\]=;#\r\n]/.test(n)) return t('aiset.err_name');
    if (visible.some((x) => x !== s && lc(x.name) === lc(n))) return t('aiset.err_dup', { name: n });
    if (!urlOk(s)) return t('aiset.err_url');
    if (live(s).some((r) => rowError(s, r))) return t('aiset.err_models');
    if (!chatRow(s)) return t('aiset.err_model');
    return '';
  }
  const searchError = $derived(search.trim() && !/^https?:\/\/\S+$/i.test(search.trim()) ? t('aiset.err_url') : '');
  const intIn = (v, min, max) => { const t = String(v ?? '').trim(); return !t || (/^\d+$/.test(t) && +t >= min && +t <= max); };
  const docsError = $derived(!intIn(docsPages, 1, 5) || !intIn(docsCtx, 4096, 1048576) ? t('aiset.docs_err') : '');
  const chatDaysError = $derived(!intIn(chatDays, 1, 3650) ? t('aiset.chat_days_err') : '');
  // an amount in USD like the server reads it (aichat::costs::limit): "20", "12,50", "12.50"
  const amountOk = (v) => { const x = String(v ?? '').trim(); return !x || (/^\d+([.,]\d{1,2})?$/.test(x) && Number(x.replace(',', '.')) > 0); };
  const costLimitError = $derived(!amountOk(costLimit) ? t('aiset.cost_limit_err') : '');
  const adminKeyError = $derived(/[\s\r\n]/.test(adminKey.trim()) ? t('aiset.admin_key_err') : '');
  const invalid = $derived(visible.some((s) => error(s)) || !!searchError || !!docsError || !!chatDaysError || !!costLimitError || !!adminKeyError);

  function add() {
    const s = { id: nextId++, section: '', saved: false, typ: 'openai', name: '', origName: '', url: '', ca: '', orig: { url: '', ca: '', typ: 'openai' }, keySet: false, key: '', removeKey: false, deleted: false, keys: [], models: [], legacyModel: '', maxNum: 0 };
    servers.push(s);
    addModel(servers[servers.length - 1]);
  }
  function makeDefault(s) { defaultId = s.id; defaultTouched = true; }
  // the name to store for the server reading documents (follows a rename; '' when deleted)
  function docsServerName() {
    if (docsServer === 'raw') return orig.docsServer;
    if (docsServer === '') return '';
    return visible.find((s) => String(s.id) === String(docsServer))?.name.trim() ?? '';
  }
  // the server the documents go to and its models to choose from
  const docsSrv = $derived(docsServer === '' || docsServer === 'raw' ? visible.find((s) => s.id === effectiveDefault) ?? null : visible.find((s) => String(s.id) === String(docsServer)) ?? null);
  const docsModels = $derived.by(() => {
    const ids = docsSrv ? live(docsSrv).map((r) => r.id.trim()).filter(Boolean) : [];
    return docsModel.trim() && !ids.some((m) => lc(m) === lc(docsModel)) ? [docsModel.trim(), ...ids] : ids;
  });

  // ---- models of a server ----
  function addModel(s, id = '', roles = null) {
    const r = { rid: nextId++, num: null, id, name: '', caps: null, roles: roles ?? (chatRow(s) ? [] : ['chat']), effort: '', orig: null, origKeys: [], legacy: false, deleted: false };
    s.models.push(r);
    for (const role of r.roles) setRole(s, s.models[s.models.length - 1], role, true);
    const rid = r.rid;
    setTimeout(() => document.getElementById(`${uid}-m-${rid}`)?.focus(), 0);
  }
  // one model per role and server
  function setRole(s, r, role, on) {
    for (const x of s.models) if (x !== r && x.rid !== r.rid) x.roles = x.roles.filter((y) => y !== role);
    const me = s.models.find((x) => x.rid === r.rid);
    if (!me) return;
    if (on && !me.roles.includes(role)) me.roles = [...me.roles, role];
    if (!on) me.roles = me.roles.filter((y) => y !== role);
  }
  function setAuto(r, auto) {
    if (auto) r.caps = null;
    else { const d = detected(currentServer(r), r); r.caps = { text: d.text, bild: !!d.bild, ocr: !!d.ocr }; }
  }
  const currentServer = (r) => servers.find((s) => s.models.some((x) => x.rid === r.rid));
  // what the server says (or the image test found): true / false / undefined
  const visionOf = (s, id) => models[s.id]?.vision?.[id];
  // OCR model: as the server says (Eliezer `capabilities.ocr`), else guessed from the name
  const ocrOf = (s, id) => models[s.id]?.ocr?.[id] ?? (/ocr/i.test(id) && visionOf(s, id) !== false);
  function detected(s, r) {
    // Claude models read images
    const v = isClaude(s) ? true : visionOf(s, r.id);
    return { text: !/embed/i.test(r.id), bild: v, ocr: isClaude(s) ? false : ocrOf(s, r.id) };
  }
  // what the server reports for a model id: {vision, ocr} (undefined = nothing)
  function reported(s, id) {
    const v = visionOf(s, id);
    const o = models[s.id]?.ocr?.[id];
    return v === undefined && o === undefined ? null : { v, o };
  }
  // a model was picked in the combobox: set the capability boxes from what the server
  // reports for it (nothing reported = boxes stay) and preset the roles, unless the
  // roles of this row were changed by hand. Roles are only added (a role another row
  // holds stays there); only "bild" goes when the model cannot read images, so the
  // server never loses its chat or OCR model by a change of the model id.
  function modelPicked(s, r) {
    const id = r.id.trim();
    const prev = r.picked ?? r.orig?.id ?? '';
    if (lc(prev) === lc(id)) return;
    r.picked = id;
    const rep = reported(s, id);
    if (!rep) return;
    // a mere correction of the id (same capabilities for both) changes nothing
    const capsKey = (x) => { const d = detected(s, { id: x }); return `${d.text}/${d.bild}/${ocrOf(s, x)}`; };
    if (reported(s, prev) && capsKey(prev) === capsKey(id)) return;
    const d = detected(s, { id });
    // vision not reported (e.g. only `ocr: true`): the image box stays as it is
    const bild = rep.v === undefined ? undefined : rep.v;
    const ocr = ocrOf(s, id);
    if (r.caps) r.caps = { text: d.text, bild: bild ?? !!r.caps.bild, ocr };
    if (r.rolesTouched) return;
    const want = ocr ? ['ocr'] : bild ? ['chat', 'bild'] : ['chat'];
    if (bild === false) r.roles = r.roles.filter((x) => x !== 'bild');
    const held = (role) => live(s).some((x) => x.rid !== r.rid && x.roles.includes(role));
    for (const role of want) if (!held(role)) setRole(s, r, role, true);
  }
  // typing or choosing from the list: only an exact id of the queried list counts
  function modelInput(s, r) {
    if ((models[s.id]?.list ?? []).includes(r.id.trim())) modelPicked(s, r);
  }
  // effective capabilities of a row: set by hand, else detected
  const can = (s, r, cap) => (r.caps ? r.caps[cap] : detected(s, r)[cap]);
  // option text of the model list: id and what it can
  function capLabel(s, id) {
    const v = visionOf(s, id);
    if (v === true) return ocrOf(s, id) ? t('aiset.cap_image_ocr') : t('aiset.cap_image');
    if (v === false) return t('aiset.cap_text_only');
    return '';
  }

  let delOpen = $state(false);
  let delTarget = $state(null);
  function askDelete(s) { delTarget = s; delOpen = true; }
  function doDelete() {
    const s = servers.find((x) => x.id === delTarget?.id);
    if (s) {
      if (s.saved) s.deleted = true;
      else servers = servers.filter((x) => x !== s);
      if (defaultId === s.id) { defaultId = null; defaultTouched = true; }
    }
    delOpen = false;
  }
  let mdelOpen = $state(false);
  let mdel = $state(null); // {sid, rid, id}
  function askDeleteModel(s, r) { mdel = { sid: s.id, rid: r.rid, id: r.id.trim() }; mdelOpen = true; }
  function doDeleteModel() {
    const s = servers.find((x) => x.id === mdel?.sid);
    const r = s?.models.find((x) => x.rid === mdel.rid);
    if (r) {
      if (r.orig || r.legacy) { r.deleted = true; r.roles = []; }
      else s.models = s.models.filter((x) => x !== r);
    }
    mdelOpen = false;
  }

  async function save() {
    saving = true;
    for (const s of visible) if (serverDirty(s)) requery.add(lc(s.name));
    try {
      await api.put('/settings/elager', { fingerprint: file.fingerprint, changes, renames });
      toast(t('common.saved'));
      onsaved?.();
    } catch (e) {
      requery = new Set();
      fail(e);
    } finally {
      saving = false;
    }
  }

  // model list per server: from GET <Url>/models through the server, with what each can
  let models = $state({}); // id → {busy, list, vision, ocr, error, tried}
  async function queryModels(s) {
    const prev = models[s.id] ?? {};
    models[s.id] = { busy: true, list: prev.list ?? [], vision: prev.vision ?? {}, ocr: prev.ocr ?? {}, error: '', tried: true };
    const url = urlOf(s);
    // a saved, unchanged address is asked by name (with the stored key); otherwise
    // the form's address, the typed key only in the request body
    const body = s.saved && !renamed(s) && url === s.orig.url && s.typ === s.orig.typ && !s.key.trim() && s.ca.trim() === s.orig.ca
      ? { name: s.name }
      : { name: s.saved ? s.origName : null, url, key: s.key.trim() || null, ca: s.ca.trim() || null, typ: s.typ };
    try {
      const r = await api.post('/ai/models', body);
      models[s.id] = { busy: false, list: r.ok ? r.models : prev.list ?? [], vision: { ...(prev.vision ?? {}), ...(r.vision ?? {}) }, ocr: { ...(prev.ocr ?? {}), ...(r.ocr ?? {}) }, error: r.ok ? (r.models.length ? '' : t('aiset.models_none')) : r.message, tried: true };
    } catch (e) {
      models[s.id] = { busy: false, list: prev.list ?? [], vision: prev.vision ?? {}, ocr: prev.ocr ?? {}, error: e.message, tried: true };
    }
  }
  // focusing a model field loads the list once, if it is still empty and an address is there
  function autoModels(s) {
    const m = models[s.id];
    // Claude: only with a key (without one the model ids are typed by hand)
    if (isClaude(s) && !s.key.trim() && !(s.keySet && !s.removeKey)) return;
    if (!m?.tried && !m?.list?.length && urlOk(s)) queryModels(s);
  }

  async function test(s) {
    tests[s.id] = { busy: true };
    try {
      tests[s.id] = await api.post('/ai/test', { name: s.name });
      if (tests[s.id].models?.length) models[s.id] = { busy: false, list: tests[s.id].models, vision: { ...(models[s.id]?.vision ?? {}), ...(tests[s.id].vision ?? {}) }, ocr: { ...(models[s.id]?.ocr ?? {}), ...(tests[s.id].ocr ?? {}) }, error: '', tried: true };
    } catch (e) {
      tests[s.id] = { ok: false, message: e.message };
    }
  }
  // image test: only on this button (it sends a tiny picture and may load the model)
  async function visionTest(s, r) {
    const k = `${s.id}/${r.rid}`;
    vtests[k] = { busy: true };
    try {
      const res = await api.post('/ai/vision-test', { name: s.name, model: r.id.trim() });
      vtests[k] = res;
      const m = models[s.id] ?? { busy: false, list: [], error: '', tried: false };
      models[s.id] = { ...m, vision: { ...(m.vision ?? {}), ...(res.vision ?? {}) } };
    } catch (e) {
      vtests[k] = { ok: false, message: e.message };
    }
  }
  const fid = (s, f) => `${uid}-${s.id}-${f}`;
  // the server refuses to send the stored key to a changed address
  const keyStale = (s) => s.saved && s.keySet && !s.key.trim() && !s.removeKey && ((urlOf(s) || (isClaude(s) ? CLAUDE_URL : '')) !== (s.orig.url || (s.orig.typ === 'anthropic' ? CLAUDE_URL : '')));
  // Typ changed: a new Claude server gets the suggested model, the address field stays empty
  function setTyp(s, typ) {
    s.typ = typ;
    if (typ !== 'anthropic') return;
    if (!s.saved && /^http:\/\/[^/]*:1234\/v1$/.test(s.url.trim())) s.url = '';
    const blank = live(s).find((r) => !r.id.trim());
    if (!live(s).some((r) => r.id.trim()) && blank) blank.id = CLAUDE[0][0];
    for (const r of live(s)) if (r.caps) r.caps = { ...r.caps, bild: true };
  }
  // one click on a Claude model: an empty row takes it, else a new row
  function pickClaude(s, id) {
    if (live(s).some((r) => lc(r.id) === id)) return;
    const blank = live(s).find((r) => !r.id.trim());
    if (blank) blank.id = id;
    else addModel(s, id);
  }
  const chatServer = $derived(visible.find((s) => s.id === effectiveDefault) ?? null);
  // the chat model cannot read images: where the pictures go instead
  function imageAdvice(s) {
    const c = chatRow(s);
    if (!c || can(s, c, 'bild') !== false) return null;
    const img = roleRow(s, 'bild');
    const ocr = roleRow(s, 'ocr');
    const ids = live(s).map((r) => lc(r.id));
    const vis = (models[s.id]?.list ?? []).filter((id) => visionOf(s, id) === true && lc(id) !== lc(c.id));
    return {
      img, ocr,
      imgCandidates: vis.filter((id) => !ocrOf(s, id)).slice(0, 6),
      ocrCandidates: vis.filter((id) => ocrOf(s, id)).slice(0, 6),
      has: (id) => ids.includes(lc(id)),
    };
  }
  function useAs(s, id, role) {
    const r = live(s).find((x) => lc(x.id) === lc(id));
    if (r) setRole(s, r, role, true);
    else addModel(s, id, [role]);
  }
</script>

<div class="aiset">
  <p class="note">{t('aiset.intro')}</p>
  {#if ro}
    <div class="panel rowarn" role="alert">
      <strong>{t('aiset.ro_head')}</strong>
      <p>{file.locked || t('aiset.ro_unknown')}</p>
      {#if file.path}<p class="mono small">{file.path}</p>{/if}
      <p class="small">{t('aiset.ro_fix')}</p>
    </div>
  {/if}

  {#if visible.length}
    <section class="panel uses">
      <h3>{t('aiset.uses')}</h3>
      <div class="row">
        <label class="f" for={`${uid}-use-server`}>{t('aiset.uses_server')}
          <select id={`${uid}-use-server`} value={effectiveDefault} disabled={ro} title={roTitle} onchange={(e) => makeDefault(visible.find((s) => String(s.id) === e.currentTarget.value))}>
            {#each visible as s (s.id)}<option value={s.id}>{s.name.trim() || t('aiset.new')}</option>{/each}
          </select>
        </label>
        {#if chatServer}
          <label class="f" for={`${uid}-use-model`}>{t('aiset.uses_model')}
            <select id={`${uid}-use-model`} value={chatRow(chatServer)?.rid ?? ''} disabled={ro || !live(chatServer).length} title={roTitle}
              onchange={(e) => { const r = live(chatServer).find((x) => String(x.rid) === e.currentTarget.value); if (r) setRole(chatServer, r, 'chat', true); }}>
              {#if !chatRow(chatServer)}<option value="">–</option>{/if}
              {#each live(chatServer).filter((r) => r.id.trim()) as r (r.rid)}<option value={r.rid}>{r.name.trim() ? `${r.name.trim()} (${r.id.trim()})` : r.id.trim()}</option>{/each}
            </select>
          </label>
        {/if}
      </div>
      <span class="hint">{t('aiset.uses_hint')}</span>
    </section>
  {/if}

  {#if !visible.length}<p class="empty">{t('aiset.none')}</p>{/if}

  {#each visible as s (s.id)}
    {@const err = error(s)}
    {@const res = tests[s.id]}
    {@const changed = serverDirty(s)}
    {@const ml = models[s.id]}
    {@const adv = imageAdvice(s)}
    <section class="panel server" class:changed>
      <div class="row head">
        <h3>{s.name.trim() || t('aiset.new')}</h3>
        <label class="check small" title={roTitle}><input type="radio" name={`${uid}-default`} checked={effectiveDefault === s.id} disabled={ro} onchange={() => makeDefault(s)} /> {t('aiset.default')}</label>
        <span class="grow"></span>
        <button type="button" class="btn small" disabled={!s.saved || changed || res?.busy} title={!s.saved || changed ? t('aiset.test_save_first') : ''} onclick={() => test(s)}>{res?.busy ? t('common.loading') : t('aiset.test')}</button>
        <button type="button" class="btn small quiet danger" disabled={ro} title={roTitle} onclick={() => askDelete(s)}>{t('common.delete')}</button>
      </div>
      <div class="grid">
        <div class="f">
          <label for={fid(s, 'name')}>{t('aiset.name')}</label>
          <input id={fid(s, 'name')} type="text" bind:value={s.name} disabled={ro} title={roTitle} spellcheck="false" />
          {#if renamed(s)}<span class="hint">{t('aiset.renamed', { old: s.origName })}</span>{/if}
        </div>
        <div class="f">
          <label for={fid(s, 'typ')}>{t('aiset.typ')} <span class="mono key">Typ</span></label>
          <select id={fid(s, 'typ')} value={s.typ} disabled={ro} title={roTitle} onchange={(e) => setTyp(s, e.currentTarget.value)}>
            <option value="openai">{t('aiset.typ_openai')}</option>
            <option value="anthropic">{t('aiset.typ_anthropic')}</option>
          </select>
          <span class="hint">{isClaude(s) ? t('aiset.typ_anthropic_hint') : t('aiset.typ_openai_hint')}</span>
        </div>
        <div class="f">
          <label for={fid(s, 'url')}>{t('aiset.url')}</label>
          <input id={fid(s, 'url')} type="text" class="mono" bind:value={s.url} disabled={ro} title={roTitle} placeholder={isClaude(s) ? CLAUDE_URL : 'http://<host>:1234/v1'} spellcheck="false"
            onchange={() => { s.url = urlOf(s); }} />
          <span class="hint">{isClaude(s) ? t('aiset.url_hint_anthropic') : t('aiset.url_hint')}</span>
        </div>
        <div class="f">
          <label for={fid(s, 'key')}>{t('aiset.key')}</label>
          <div class="row">
            <input id={fid(s, 'key')} type="password" class="grow" autocomplete="new-password" disabled={ro || s.removeKey} title={roTitle} bind:value={s.key}
              placeholder={s.removeKey ? t('aiset.key_removing') : s.keySet ? t('aiset.key_set') : t('aiset.key_unset')} />
            {#if s.removeKey}
              <button type="button" class="btn small quiet" onclick={() => (s.removeKey = false)}>{t('ini.undo')}</button>
            {:else if s.keySet}
              <button type="button" class="btn small quiet danger" disabled={ro} title={roTitle} onclick={() => { s.removeKey = true; s.key = ''; }}>{t('aiset.key_remove')}</button>
            {/if}
          </div>
          <span class="hint">{s.keySet ? t('aiset.key_is_set') : t('aiset.key_not_set')}</span>
          {#if keyStale(s)}<span class="bad small" role="alert">{t('aiset.key_stale')}</span>{/if}
        </div>
        <div class="f">
          <label for={fid(s, 'ca')}>{t('aiset.ca')}</label>
          <PathField id={fid(s, 'ca')} mode="file" ext="pem,crt,cer" disabled={ro} bind:value={s.ca} />
          <span class="hint">{t('aiset.ca_hint')}</span>
        </div>
      </div>

      <div class="models">
        <div class="row mhead">
          <h4>{t('aiset.models')}</h4>
          <button type="button" class="btn small" disabled={ml?.busy || !urlOk(s) || (isClaude(s) && !s.key.trim() && !(s.keySet && !s.removeKey))} title={t('aiset.models_query')} aria-label={t('aiset.models_query')} onclick={() => queryModels(s)}>{ml?.busy ? '…' : '↻'} {t('aiset.models_query')}</button>
          {#if ml?.error}<span class="bad small" role="alert">{ml.error}</span>
          {:else if ml?.list?.length}<span class="hint">{t('aiset.models_count', { n: ml.list.length })}</span>{/if}
        </div>
        <datalist id={fid(s, 'models')}>{#each ml?.list ?? [] as m}<option value={m} label={capLabel(s, m) ? `${m} – ${capLabel(s, m)}` : m}></option>{/each}</datalist>
        {#if live(s).length}
          <div class="tablewrap">
            <table class="mtable">
              <thead>
                <tr>
                  <th>{t('aiset.model_id')}</th>
                  <th>{t('aiset.model_name')}</th>
                  <th>{t('aiset.caps')}</th>
                  <th>{t('aiset.roles')}</th>
                  {#if isClaude(s)}<th>{t('aiset.effort')}</th>{/if}
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {#each live(s) as r (r.rid)}
                  {@const rerr = rowError(s, r)}
                  {@const vt = vtests[`${s.id}/${r.rid}`]}
                  <tr class:bad-row={!!rerr}>
                    <td>
                      <input id={`${uid}-m-${r.rid}`} type="text" class="mono" bind:value={r.id} disabled={ro} title={roTitle || capLabel(s, r.id.trim())} spellcheck="false" autocomplete="off"
                        list={fid(s, 'models')} placeholder={t('aiset.model_ph')} aria-label={t('aiset.model_id')} onfocus={() => autoModels(s)} oninput={(e) => { r.id = e.currentTarget.value; modelInput(s, r); }} onchange={() => modelPicked(s, r)} />
                      {#if rerr}<span class="bad small">{rerr}</span>{/if}
                    </td>
                    <td><input type="text" bind:value={r.name} disabled={ro} title={roTitle} aria-label={t('aiset.model_name')} placeholder={t('aiset.model_name_ph')} /></td>
                    <td><div class="caps">
                      <label class="check small" title={t('aiset.caps_auto_hint')}><input type="checkbox" checked={!r.caps} disabled={ro} onchange={(e) => setAuto(r, e.currentTarget.checked)} /> {t('aiset.caps_auto')}</label>
                      {#each CAPS as c}
                        {@const v = can(s, r, c)}
                        <label class="check small" class:unknown={!r.caps && v === undefined}>
                          <input type="checkbox" checked={!!v} disabled={ro || !r.caps}
                            onchange={(e) => { r.caps = { ...r.caps, [c]: e.currentTarget.checked }; }} /> {t(`aiset.cap_${c}`)}
                        </label>
                      {/each}
                      {#if s.saved && !changed && r.id.trim()}
                        <button type="button" class="btn small quiet" disabled={vt?.busy} title={t('aiset.vision_test_hint')} onclick={() => visionTest(s, r)}>{vt?.busy ? '…' : t('aiset.vision_test')}</button>
                      {/if}
                      {#if vt && !vt.busy}<span class="small" class:ok={vt.ok} class:bad={!vt.ok} role="status">{vt.message}</span>{/if}
                    </div></td>
                    <td><div class="roles">
                      {#each ROLES as role}
                        <label class="check small"><input type="checkbox" checked={r.roles.includes(role)} disabled={ro} title={roTitle}
                          onchange={(e) => { r.rolesTouched = true; setRole(s, r, role, e.currentTarget.checked); }} /> {t(`aiset.role_${role}`)}</label>
                      {/each}
                    </div></td>
                    {#if isClaude(s)}
                      <td><select bind:value={r.effort} disabled={ro} title={roTitle || t('aiset.effort_hint')} aria-label={t('aiset.effort')}>
                        <option value="">{t('aiset.effort_default')}</option>
                        {#each EFFORTS as e}<option value={e}>{e}</option>{/each}
                      </select></td>
                    {/if}
                    <td><button type="button" class="btn small quiet danger" disabled={ro} title={roTitle || t('aiset.model_delete')} aria-label={t('aiset.model_delete')} onclick={() => askDeleteModel(s, r)}>✕</button></td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
        <div class="row wrap">
          <button type="button" class="btn small" disabled={ro} title={roTitle} onclick={() => { addModel(s); autoModels(s); }}>{t('aiset.model_add')}</button>
          {#if isClaude(s)}
            {#each CLAUDE as [id, label]}
              <button type="button" class="btn small quiet" disabled={ro || live(s).some((r) => lc(r.id) === id)} title={id} onclick={() => pickClaude(s, id)}>+ {label}</button>
            {/each}
            {#if !(ml?.list?.length)}<span class="hint">{t('aiset.models_manual')}</span>{/if}
          {/if}
        </div>
        {#if adv}
          <div class="advice" role="alert">
            {#if adv.img}<p>{t('aiset.vision_to_image', { model: adv.img.id })}</p>
            {:else if adv.ocr}<p>{t('aiset.vision_to_ocr', { model: adv.ocr.id })}</p>
            {:else}
              <p><strong>{t('aiset.vision_warn')}</strong></p>
              {#if adv.imgCandidates.length || adv.ocrCandidates.length}
                <div class="row wrap">
                  {#each adv.imgCandidates as id}<button type="button" class="btn small" disabled={ro} title={roTitle} onclick={() => useAs(s, id, 'bild')}>{t('aiset.use_as_image', { model: id })}</button>{/each}
                  {#each adv.ocrCandidates as id}<button type="button" class="btn small" disabled={ro} title={roTitle} onclick={() => useAs(s, id, 'ocr')}>{t('aiset.use_as_ocr', { model: id })}</button>{/each}
                </div>
              {:else}<p class="small">{t('aiset.vision_no_candidates')}</p>{/if}
            {/if}
          </div>
        {/if}
      </div>
      {#if err}<p class="bad small" role="alert">{err}</p>{/if}
      {#if res && !res.busy}
        <p class="small" class:ok={res.ok} class:bad={!res.ok} role="status">{res.message}</p>
      {/if}
    </section>
  {/each}

  <div><button type="button" class="btn" disabled={ro} title={roTitle} onclick={add}>{t('aiset.add')}</button></div>

  <section class="panel">
    <div class="f">
      <label for={`${uid}-search`}>{t('aiset.search')} <span class="mono key">[KI] Suche</span></label>
      <input id={`${uid}-search`} type="text" class="mono" bind:value={search} disabled={ro} title={roTitle} placeholder="http://searx:8080" spellcheck="false" />
      <span class="hint">{t('aiset.search_hint')}</span>
      {#if searchError}<span class="bad small">{searchError}</span>{/if}
    </div>
  </section>

  {#if visible.length}
    <section class="panel">
      <h3>{t('aiset.docs')}</h3>
      <label class="check" title={roTitle}><input type="checkbox" bind:checked={docsOn} disabled={ro} /> {t('aiset.docs_on')} <span class="mono key">[KI] Belege</span></label>
      <div class="row docs">
        <label class="f" for={`${uid}-docs-server`}>{t('aiset.docs_server')} <span class="mono key">[KI] BelegeServer</span>
          <select id={`${uid}-docs-server`} bind:value={docsServer} disabled={ro} title={roTitle}>
            <option value="">{t('aiset.docs_default')}</option>
            {#if docsServer === 'raw'}<option value="raw">{orig.docsServer}</option>{/if}
            {#each visible as s (s.id)}<option value={String(s.id)}>{s.name.trim() || t('aiset.new')}</option>{/each}
          </select>
        </label>
        <label class="f" for={`${uid}-docs-model`}>{t('aiset.docs_model')} <span class="mono key">[KI] BelegeModell</span>
          <select id={`${uid}-docs-model`} bind:value={docsModel} disabled={ro} title={roTitle}>
            <option value="">{t('aiset.docs_auto')}</option>
            {#each docsModels as m (m)}<option value={m}>{m}</option>{/each}
          </select>
        </label>
        <label class="f" for={`${uid}-docs-pages`}>{t('aiset.docs_pages')} <span class="mono key">[KI] BelegeSeiten</span>
          <input id={`${uid}-docs-pages`} type="number" min="1" max="5" placeholder="2" bind:value={docsPages} disabled={ro} title={roTitle} />
        </label>
        <label class="f" for={`${uid}-docs-ctx`}>{t('aiset.docs_ctx')} <span class="mono key">[KI] BelegeKontext</span>
          <input id={`${uid}-docs-ctx`} type="number" min="4096" step="1024" placeholder="32768" bind:value={docsCtx} disabled={ro} title={roTitle} />
        </label>
      </div>
      {#if docsError}<span class="bad small">{docsError}</span>{/if}
      <span class="hint">{t('aiset.docs_hint')}</span>
    </section>
  {/if}

  <section class="panel">
    <h3>{t('aiset.chat_history')}</h3>
    <div class="row docs">
      <label class="f" for={`${uid}-chat-days`}>{t('aiset.chat_days')} <span class="mono key">[KI] ChatTage</span>
        <input id={`${uid}-chat-days`} type="number" min="1" max="3650" placeholder="30" bind:value={chatDays} disabled={ro} title={roTitle} />
      </label>
    </div>
    {#if chatDaysError}<span class="bad small">{chatDaysError}</span>{/if}
    <span class="hint">{t('aiset.chat_days_hint')}</span>
  </section>

  <section class="panel">
    <h3>{t('aiset.costs')}</h3>
    <div class="row docs">
      <label class="f" for={`${uid}-cost-limit`}>{t('aiset.cost_limit')} <span class="mono key">[KI] Monatslimit</span>
        <input id={`${uid}-cost-limit`} type="text" inputmode="decimal" placeholder={t('aiset.cost_limit_none')} bind:value={costLimit} disabled={ro} title={roTitle} />
      </label>
      <div class="f">
        <label for={`${uid}-admin-key`}>{t('aiset.admin_key')} <span class="mono key">[KI] AdminKey</span></label>
        <div class="row">
          <input id={`${uid}-admin-key`} type="password" class="grow" autocomplete="new-password" disabled={ro || removeAdminKey} title={roTitle} bind:value={adminKey}
            placeholder={removeAdminKey ? t('aiset.key_removing') : adminKeySet ? t('aiset.key_set') : 'sk-ant-admin…'} />
          {#if removeAdminKey}
            <button type="button" class="btn small quiet" onclick={() => (removeAdminKey = false)}>{t('ini.undo')}</button>
          {:else if adminKeySet}
            <button type="button" class="btn small quiet danger" disabled={ro} title={roTitle} onclick={() => { removeAdminKey = true; adminKey = ''; }}>{t('aiset.key_remove')}</button>
          {/if}
        </div>
        <span class="hint">{adminKeySet ? t('aiset.key_is_set') : t('aiset.key_not_set')}</span>
      </div>
    </div>
    {#if costLimitError}<span class="bad small">{costLimitError}</span>{/if}
    {#if adminKeyError}<span class="bad small">{adminKeyError}</span>{/if}
    <span class="hint">{t('aiset.costs_hint')}</span>
  </section>

  {#if changes.length || renames.length}
    <div class="savebar panel" role="region" aria-label={t('ini.unsaved', { n: changes.length + renames.length })}>
      <span class="grow">{t('ini.unsaved', { n: changes.length + renames.length })}</span>
      <button class="btn" onclick={load} disabled={saving}>{t('ini.discard')}</button>
      <button class="btn primary" onclick={save} disabled={saving || ro || invalid} title={roTitle}>{t('common.save')}</button>
    </div>
  {/if}
</div>

<Modal bind:open={delOpen} title={t('aiset.delete_title')} width={440} name="aiset-delete">
  {#if delTarget}<p>{t('aiset.delete_q', { name: delTarget.name.trim() || t('aiset.new') })}</p>{/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (delOpen = false)}>{t('common.cancel')}</button>
    <button class="btn danger" type="button" onclick={doDelete}>{t('common.delete')}</button>
  {/snippet}
</Modal>

<Modal bind:open={mdelOpen} title={t('aiset.model_delete_title')} width={440} name="aiset-model-delete">
  {#if mdel}<p>{t('aiset.model_delete_q', { model: mdel.id || '–' })}</p>{/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (mdelOpen = false)}>{t('common.cancel')}</button>
    <button class="btn danger" type="button" onclick={doDeleteModel}>{t('common.delete')}</button>
  {/snippet}
</Modal>

<style>
  .aiset { display: grid; gap: var(--s4); }
  section { padding: var(--s4); display: grid; gap: var(--s3); }
  .server { border-left: 3px solid transparent; }
  .server.changed { border-left-color: var(--copper); }
  .head { align-items: center; gap: var(--s3); flex-wrap: wrap; }
  h3 { margin: 0; font-size: 1rem; }
  .note { margin: 0; color: var(--ink-2); font-size: 0.88rem; max-width: 75ch; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 22rem), 1fr)); gap: var(--s3) var(--s4); }
  .f { display: grid; gap: 2px; align-content: start; font-size: 0.86rem; color: var(--ink-2); }
  .f input { font-size: 0.95rem; color: var(--ink); width: 100%; }
  .f .row input { width: auto; }
  .key { color: var(--ink-3); font-size: 0.78rem; }
  .check { display: flex; gap: var(--s1); align-items: center; }
  .check input { width: auto; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .ok { color: var(--green); margin: 0; }
  .bad { color: var(--red); margin: 0; }
  .rowarn { padding: var(--s3) var(--s4); border-color: #c99a2e; background: #fff8e6; color: #6d4c06; display: grid; gap: var(--s1); }
  .rowarn p { margin: 0; }
  .uses .row { gap: var(--s4); flex-wrap: wrap; }
  .uses select { min-width: 14rem; }
  .docs { gap: var(--s4); flex-wrap: wrap; align-items: start; }
  .docs select { min-width: 14rem; }
  .models { display: grid; gap: var(--s2); }
  .mhead { align-items: center; gap: var(--s3); flex-wrap: wrap; }
  h4 { margin: 0; font-size: 0.92rem; }
  .tablewrap { overflow-x: auto; }
  .mtable { width: 100%; border-collapse: collapse; font-size: 0.86rem; }
  .mtable th { text-align: left; color: var(--ink-3); font-weight: 500; padding: 2px var(--s2); }
  .mtable td { padding: 2px var(--s2); vertical-align: top; border-top: 1px solid var(--line); }
  .mtable td input[type='text'] { width: 100%; min-width: 9rem; }
  .mtable .caps, .mtable .roles { max-width: 22rem; display: flex; flex-wrap: wrap; gap: 2px var(--s2); align-items: center; }
  .unknown { color: var(--ink-3); }
  .bad-row td { background: #fff4f2; }
  .advice { border-left: 3px solid #c99a2e; background: #fff8e6; color: #6d4c06; padding: var(--s2) var(--s3); display: grid; gap: var(--s1); }
  .advice p { margin: 0; }
  .wrap { flex-wrap: wrap; gap: var(--s2); }
  .savebar { position: sticky; bottom: var(--s3); display: flex; gap: var(--s2); align-items: center; padding: var(--s3) var(--s4); border-color: var(--copper); box-shadow: 0 2px 10px rgba(11, 61, 54, 0.15); }
</style>
