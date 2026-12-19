<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!--
  The mail app, laid out like GNOME Evolution: folder tree of every mail
  account with IMAP on the left (unread counts), the message list in the
  middle, the preview below it (or to the right). HTML mail comes sanitised
  from the server and is shown in a sandboxed frame without scripts; remote
  pictures only after "Bilder laden". Needs the right `mail`.
-->
<script>
  import { onMount } from 'svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { session } from '../lib/session.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { can } from '../lib/auth.svelte.js';
  import { personName, personText, personsText, sortMessages, shortcut, dispositionName, sizeText, listDate, specialFolder } from '../lib/mail.js';
  import MailCompose from '../components/MailCompose.svelte';
  import Modal from '../components/Modal.svelte';
  import SearchSelect from '../components/SearchSelect.svelte';

  const DRAG = 'application/x-elager-mail';
  const PAGE = 100;
  const store = (k, d) => { try { return localStorage.getItem(`elager.mail.${k}`) ?? d; } catch { return d; } };
  const keep = (k, v) => { try { localStorage.setItem(`elager.mail.${k}`, v); } catch { /* private mode */ } };

  let available = $state(true);
  let accounts = $state([]);
  // the footer of the organisation for this user and the account a new mail starts with
  let footer = $state(null);
  let preferred = $state(null);
  let loaded = $state(false);
  // per account: { folders, error, loading, collapsed }
  let trees = $state({});
  let cur = $state({ konto: null, ordner: null });
  let messages = $state([]);
  let next = $state(null);
  let total = $state(0);
  let uidvalidity = $state(null);
  let listBusy = $state(false);
  let listError = $state('');
  let sortKey = $state('datum');
  let sortDir = $state(-1);
  let selected = $state([]);
  let anchor = null;
  let view = $state(null);
  let viewBusy = $state(false);
  let images = $state(false);
  let plain = $state(store('plain', '0') === '1');
  let layout = $state(store('layout', 'below'));
  let query = $state('');
  let field = $state('alle');
  let searched = $state('');
  let dropOn = $state(null);
  let searchInput;
  let listEl;

  let composeOpen = $state(false);
  let composeInit = $state(null);

  const imapAccounts = $derived(accounts.filter((a) => a.imap));
  const curAccount = $derived(accounts.find((a) => a.id === cur.konto) ?? null);
  const curFolders = $derived(trees[cur.konto]?.folders ?? []);
  const curFolder = $derived(curFolders.find((f) => f.name === cur.ordner) ?? null);
  const inTrash = $derived(curFolder?.special === 'trash');
  const inDrafts = $derived(curFolder?.special === 'drafts');
  const sorted = $derived(sortMessages(messages, sortKey, sortDir));
  const one = $derived(selected.length === 1 ? messages.find((m) => m.uid === selected[0]) ?? null : null);
  const moveTargets = $derived(curFolders.filter((f) => !f.noselect && f.name !== cur.ordner));

  onMount(() => {
    init();
    const timer = setInterval(checkNew, 120_000);
    return () => clearInterval(timer);
  });

  async function init() {
    try {
      const r = await api.get('/mail/accounts');
      available = r.verfuegbar;
      accounts = r.konten;
      footer = r.fusszeile ?? null;
      preferred = r.vorgabe ?? null;
    } catch (e) { fail(e); }
    loaded = true;
    for (const a of imapAccounts) loadTree(a.id);
    const first = imapAccounts.find((a) => a.id === preferred) ?? imapAccounts.find((a) => a.standard) ?? imapAccounts[0];
    if (first) choose(first.id, 'INBOX');
  }

  async function loadTree(id, quiet = false) {
    trees[id] = { ...(trees[id] ?? { collapsed: false }), loading: !quiet };
    try {
      const r = await api.get(`/mail/accounts/${id}/folders`);
      trees[id] = { ...trees[id], folders: r.ordner, error: '', loading: false };
      // INBOX may be named otherwise on the server
      if (cur.konto === id && !r.ordner.some((f) => f.name === cur.ordner)) {
        const inbox = specialFolder(r.ordner, 'inbox');
        if (inbox) choose(id, inbox.name);
      }
    } catch (e) {
      trees[id] = { ...trees[id], error: e.message, loading: false };
    }
  }

  function choose(konto, ordner) {
    if (cur.konto === konto && cur.ordner === ordner) return;
    cur = { konto, ordner };
    query = '';
    searched = '';
    loadList(true);
  }

  async function loadList(reset) {
    if (!cur.konto) return;
    listBusy = true;
    listError = '';
    const { konto, ordner } = cur;
    try {
      const p = await api.get(`/mail/accounts/${konto}/messages${qs({ ordner, limit: PAGE, vor_uid: reset ? null : next, suche: searched, feld: searched ? field : null })}`);
      if (cur.konto !== konto || cur.ordner !== ordner) return;
      if (reset || p.uidvalidity !== uidvalidity) {
        messages = p.nachrichten;
        selected = [];
        view = null;
      } else {
        const have = new Set(messages.map((m) => m.uid));
        messages = [...messages, ...p.nachrichten.filter((m) => !have.has(m.uid))];
      }
      uidvalidity = p.uidvalidity;
      next = p.naechste_vor_uid;
      total = searched ? p.treffer : p.gesamt;
    } catch (e) {
      listError = e.message;
      if (reset) messages = [];
    } finally { listBusy = false; }
  }

  // new mail: the first page again, new UIDs go on top; folder counts refreshed
  async function checkNew() {
    if (document.hidden) return;
    for (const a of imapAccounts) loadTree(a.id, true);
    if (!cur.konto || searched || listBusy) return;
    const { konto, ordner } = cur;
    try {
      const p = await api.get(`/mail/accounts/${konto}/messages${qs({ ordner, limit: 50 })}`);
      if (cur.konto !== konto || cur.ordner !== ordner) return;
      if (p.uidvalidity !== uidvalidity) { loadList(true); return; }
      const byUid = new Map(p.nachrichten.map((m) => [m.uid, m]));
      const have = new Set(messages.map((m) => m.uid));
      messages = [...p.nachrichten.filter((m) => !have.has(m.uid)), ...messages.map((m) => byUid.get(m.uid) ?? m)];
      total = p.gesamt;
    } catch { /* next time */ }
  }

  function refresh() {
    for (const a of imapAccounts) loadTree(a.id, true);
    loadList(true);
  }

  function search(e) {
    e?.preventDefault();
    searched = query.trim();
    loadList(true);
  }
  function clearSearch() {
    query = '';
    if (searched) { searched = ''; loadList(true); }
  }

  function sortBy(k) {
    if (sortKey === k) sortDir = -sortDir;
    else { sortKey = k; sortDir = k === 'datum' ? -1 : 1; }
  }
  const sortMark = (k) => (sortKey === k ? (sortDir < 0 ? ' ▾' : ' ▴') : '');
  const ariaSort = (k) => (sortKey === k ? (sortDir < 0 ? 'descending' : 'ascending') : 'none');

  function rowClick(e, m) {
    if (e.ctrlKey || e.metaKey) {
      selected = selected.includes(m.uid) ? selected.filter((u) => u !== m.uid) : [...selected, m.uid];
      anchor = m.uid;
      return;
    }
    if (e.shiftKey && anchor != null) {
      const a = sorted.findIndex((x) => x.uid === anchor);
      const b = sorted.findIndex((x) => x.uid === m.uid);
      if (a >= 0 && b >= 0) {
        selected = sorted.slice(Math.min(a, b), Math.max(a, b) + 1).map((x) => x.uid);
        return;
      }
    }
    anchor = m.uid;
    selected = [m.uid];
    openMessage(m);
  }

  function listKey(e) {
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return;
    e.preventDefault();
    const i = sorted.findIndex((x) => x.uid === selected[selected.length - 1]);
    const j = Math.max(0, Math.min(sorted.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)));
    const m = sorted[j];
    if (!m) return;
    selected = [m.uid];
    anchor = m.uid;
    openMessage(m);
    listEl?.querySelector(`[data-uid="${m.uid}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  async function openMessage(m, withImages = false) {
    viewBusy = true;
    images = withImages;
    const { konto, ordner } = cur;
    try {
      const v = await api.get(`/mail/accounts/${konto}/message${qs({ ordner, uid: m.uid, bilder: withImages ? 1 : null })}`);
      if (cur.konto !== konto || selected[selected.length - 1] !== m.uid) return;
      view = v;
      if (!m.gelesen) {
        m.gelesen = true;
        bumpUnseen(-1);
      }
    } catch (e) { fail(e); view = null; } finally { viewBusy = false; }
  }

  function bumpUnseen(d) {
    const f = trees[cur.konto]?.folders?.find((x) => x.name === cur.ordner);
    if (f && f.unseen != null) f.unseen = Math.max(0, f.unseen + d);
  }

  const chosen = () => (selected.length ? selected : []);

  // the folder changed on the server since it was listed (409): show it anew
  function failed(e) {
    fail(e);
    if (e?.status === 409) loadList(true);
  }

  async function setFlag(flag, wert) {
    const uids = chosen();
    if (!uids.length) return;
    try {
      await api.post(`/mail/accounts/${cur.konto}/flags`, { ordner: cur.ordner, uids, flag, wert, uidvalidity });
      for (const m of messages) {
        if (!uids.includes(m.uid)) continue;
        if (flag === 'gelesen') { if (m.gelesen !== wert) bumpUnseen(wert ? -1 : 1); m.gelesen = wert; }
        if (flag === 'markiert') m.markiert = wert;
      }
    } catch (e) { failed(e); }
  }
  const toggleRead = () => setFlag('gelesen', !(one?.gelesen ?? messages.find((m) => m.uid === selected[0])?.gelesen));
  const toggleFlag = () => setFlag('markiert', !(one?.markiert ?? messages.find((m) => m.uid === selected[0])?.markiert));

  function dropRows(uids) {
    const i = sorted.findIndex((m) => uids.includes(m.uid));
    messages = messages.filter((m) => !uids.includes(m.uid));
    total = Math.max(0, total - uids.length);
    const rest = sortMessages(messages, sortKey, sortDir);
    const nextRow = rest[Math.min(i, rest.length - 1)];
    selected = nextRow ? [nextRow.uid] : [];
    view = null;
    if (nextRow) openMessage(nextRow);
  }

  async function remove() {
    const uids = chosen();
    if (!uids.length) return;
    try {
      if (inTrash) {
        const ok = await ask({
          title: t('mail.purge_title'),
          text: t('mail.purge_text', { n: uids.length, ordner: curFolder?.pfad ?? cur.ordner }),
          ok: t('mail.purge'),
          danger: true,
        });
        if (!ok) return;
        await api.post(`/mail/accounts/${cur.konto}/delete`, { ordner: cur.ordner, uids, endgueltig: true, bestaetigt: true, uidvalidity });
        toast(t('mail.purged', { n: uids.length }));
      } else {
        const r = await api.post(`/mail/accounts/${cur.konto}/delete`, { ordner: cur.ordner, uids, uidvalidity });
        toast(t('mail.trashed', { n: r.anzahl, ordner: r.papierkorb ?? '' }));
      }
      dropRows(uids);
      loadTree(cur.konto, true);
    } catch (e) { failed(e); }
  }

  async function moveTo(target, uids = chosen(), from = cur.ordner) {
    if (!target || !uids.length || target === from) return;
    try {
      await api.post(`/mail/accounts/${cur.konto}/move`, { ordner: from, uids, ziel: target, uidvalidity: from === cur.ordner ? uidvalidity : null });
      const f = curFolders.find((x) => x.name === target);
      toast(t('mail.moved', { n: uids.length, ordner: f?.pfad ?? target }));
      if (from === cur.ordner) dropRows(uids);
      loadTree(cur.konto, true);
    } catch (e) { failed(e); }
  }

  // drag & drop: rows onto a folder of the same account
  function dragStart(e, m) {
    if (!selected.includes(m.uid)) selected = [m.uid];
    e.dataTransfer.setData(DRAG, JSON.stringify({ konto: cur.konto, ordner: cur.ordner, uids: [...selected] }));
    e.dataTransfer.effectAllowed = 'move';
  }
  function dragOver(e, konto, f) {
    if (f.noselect || !e.dataTransfer.types.includes(DRAG) || konto !== cur.konto || f.name === cur.ordner) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = 'move';
    dropOn = `${konto}/${f.name}`;
  }
  function drop(e, konto, f) {
    dropOn = null;
    const raw = e.dataTransfer.getData(DRAG);
    if (!raw) return;
    e.preventDefault();
    const d = JSON.parse(raw);
    if (d.konto !== konto) { toast(t('mail.other_account'), 'error'); return; }
    moveTo(f.name, d.uids, d.ordner);
  }

  // compose: new, reply, reply all, forward, draft
  function compose(init) {
    composeInit = { ...init };
    composeOpen = true;
  }
  // a new mail goes out from the own mailbox when there is one
  const newMail = () => compose({ konto_id: preferred ?? cur.konto ?? imapAccounts[0]?.id ?? accounts[0]?.id, titel: t('mail.new') });

  async function respond(art) {
    const m = one;
    if (!m) return;
    try {
      const tpl = await api.get(`/mail/accounts/${cur.konto}/template${qs({ ordner: cur.ordner, uid: m.uid, art })}`);
      const v = view && view.uid === m.uid ? view : null;
      compose({
        ...tpl,
        konto_id: cur.konto,
        art,
        bezug: { konto_id: cur.konto, ordner: cur.ordner, uid: m.uid, uidvalidity },
        originale: art === 'weiterleiten' ? (v?.anhaenge ?? []) : [],
        titel: t(`mail.title.${art}`, { betreff: tpl.betreff }),
      });
    } catch (e) { fail(e); }
  }

  function editDraft() {
    const v = view;
    if (!v) return;
    const ref = { konto_id: cur.konto, ordner: cur.ordner, uid: v.uid, uidvalidity: v.uidvalidity };
    compose({
      konto_id: cur.konto,
      an: personsText(v.an), cc: personsText(v.cc), bcc: personsText(v.bcc),
      betreff: v.betreff, text: v.text ?? '',
      bezug: ref, entwurf: ref,
      in_reply_to: v.in_reply_to, references: v.references,
      originale: v.anhaenge.map((a) => ({ ...a, inline: false })),
      titel: t('mail.edit_draft'),
    });
  }

  function sent() {
    loadTree(composeInit?.konto_id ?? cur.konto, true);
    if (inDrafts) loadList(true);
  }

  async function download(path, fallback) {
    try {
      const res = await api.raw(path);
      const blob = await res.blob();
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = dispositionName(res.headers.get('Content-Disposition'), fallback);
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    } catch (e) { fail(e); }
  }
  const attPath = (a) => `/mail/accounts/${cur.konto}/attachment${qs({ ordner: cur.ordner, uid: view.uid, index: a.index })}`;
  const srcPath = () => `/mail/accounts/${cur.konto}/source${qs({ ordner: cur.ordner, uid: view.uid })}`;

  function setPlain(v) { plain = v; keep('plain', v ? '1' : '0'); }
  function setLayout(v) { layout = v; keep('layout', v); }

  // ElagER links: project, invoice or purchase order
  let linkOpen = $state(false);
  let linkArt = $state('projekt');
  let linkId = $state(null);
  let linkOptions = $state([]);
  async function openLink() {
    linkId = null;
    linkOpen = true;
    await loadLinkOptions();
  }
  async function loadLinkOptions() {
    linkOptions = [];
    try {
      if (linkArt === 'projekt') {
        const r = await api.get('/projects');
        linkOptions = r.map((p) => ({ value: p.id, label: p.bezeichnung, hint: `#${p.id}` }));
      } else if (linkArt === 'rechnung') {
        const r = await api.get('/sales/invoices');
        linkOptions = r.map((x) => ({ value: x.id, label: x.nummer ?? t('mail.invoice_draft', { id: x.id }), hint: x.kunde_name }));
      } else {
        const r = await api.get('/purchase-orders');
        linkOptions = r.map((x) => ({ value: x.id, label: x.nummer, hint: x.lieferant }));
      }
    } catch (e) { fail(e); }
  }
  async function saveLink(e) {
    e.preventDefault();
    if (!linkId || !view?.message_id) return;
    try {
      const l = await api.post('/mail/links', {
        konto_id: cur.konto, ordner: cur.ordner, uid: view.uid, uidvalidity: view.uidvalidity,
        message_id: view.message_id, betreff: view.betreff, absender: personText(view.von[0]), datum: view.datum,
        ziel_art: linkArt, ziel_id: Number(linkId),
      });
      view.zuordnungen = [...view.zuordnungen.filter((x) => x.id !== l.id), l];
      linkOpen = false;
      toast(t('mail.linked'));
    } catch (err) { fail(err); }
  }
  async function unlink(l) {
    try {
      await api.del(`/mail/links/${l.id}`);
      view.zuordnungen = view.zuordnungen.filter((x) => x.id !== l.id);
    } catch (e) { fail(e); }
  }
  const linkHref = (l) => (l.ziel_art === 'projekt' ? `#/projects/${l.ziel_id}` : l.ziel_art === 'rechnung' ? `#/sales/${l.ziel_id}` : '#/orders');

  // an attachment as incoming document (Verkauf → Buchhaltung → Eingangsbelege): status neu, nothing booked
  let receiptBusy = $state(false);
  async function asReceipt(a) {
    if (!(await ask({ title: t('mail.as_receipt'), text: t('mail.as_receipt_text', { name: a.name }), ok: t('incoming.capture_ok') }))) return;
    receiptBusy = true;
    try {
      const blob = await (await api.raw(attPath(a))).blob();
      const fd = new FormData();
      fd.append('felder', JSON.stringify(view.message_id ? { bemerkung: `Mail ${view.message_id}` } : {}));
      fd.append('vorbefuellen', 'true');
      fd.append('datei', blob, a.name);
      const d = await api.uploadForm('/sales/incoming', fd);
      toast(t('incoming.captured', { nr: d.belegnr }));
    } catch (e) { fail(e); } finally { receiptBusy = false; }
  }

  // an attachment as datasheet of a part
  let dsOpen = $state(false);
  let dsAtt = $state(null);
  let dsQuery = $state('');
  let dsParts = $state([]);
  let dsPart = $state(null);
  let dsTimer;
  function openDatasheet(a) {
    dsAtt = a;
    dsQuery = '';
    dsParts = [];
    dsPart = null;
    dsOpen = true;
  }
  function dsSearch() {
    clearTimeout(dsTimer);
    const q = dsQuery.trim();
    if (q.length < 2) { dsParts = []; return; }
    dsTimer = setTimeout(async () => {
      try { dsParts = (await api.get(`/parts${qs({ q, limit: 25 })}`)).rows; } catch (e) { fail(e); }
    }, 250);
  }
  async function saveDatasheet(e) {
    e.preventDefault();
    if (!dsPart || !dsAtt) return;
    try {
      await api.post(`/mail/accounts/${cur.konto}/datasheet`, { ordner: cur.ordner, uid: view.uid, index: dsAtt.index, part_id: dsPart.id });
      toast(t('mail.datasheet_saved', { name: dsAtt.name, part: dsPart.bezeichnung }));
      dsOpen = false;
    } catch (err) { fail(err); }
  }

  // keyboard shortcuts as in Evolution, not while typing or a dialog is open
  function onKey(e) {
    if (composeOpen || linkOpen || dsOpen || document.querySelector('dialog[open]')) return;
    const tag = e.target?.tagName;
    const typing = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || e.target?.isContentEditable;
    const act = shortcut(e);
    if (!act || (typing && act !== 'new')) return;
    e.preventDefault();
    if (act === 'delete' || act === 'purge') remove();
    else if (act === 'reply') respond('antwort');
    else if (act === 'replyAll') respond('allen');
    else if (act === 'forward') respond('weiterleiten');
    else if (act === 'new') newMail();
    else if (act === 'search') searchInput?.focus();
    else if (act === 'toggleRead') toggleRead();
  }

  const special = (s) => (s ? t(`mail.special.${s}`) : '');
  const roleText = (a) => [a.kunde && t('mail.role.kunde'), a.lieferant && t('mail.role.lieferant'), a.hersteller && t('mail.role.hersteller')].filter(Boolean).join(', ');
</script>

<svelte:window onkeydown={onKey} />

<div class="mail" class:right={layout === 'right'}>
  <aside class="tree" aria-label={t('mail.folders')}>
    <div class="treebar">
      <button class="btn primary small" onclick={newMail} disabled={!accounts.length} title="Strg+N">{t('mail.new')}</button>
      <button class="btn small" onclick={refresh} disabled={!cur.konto} title={t('mail.refresh_hint')}>{t('mail.refresh')}</button>
    </div>
    {#if loaded && !available}
      <p class="empty small">{t('mail.not_available')}</p>
    {:else if loaded && !imapAccounts.length}
      <p class="empty small">{t('mail.no_imap')} {#if can('einstellungen')}<a href="#/settings?tab=mail">{t('mail.to_settings')}</a>{/if}</p>
    {/if}
    {#each imapAccounts as a (a.id)}
      {@const tr = trees[a.id]}
      <div class="acc">
        <button class="acchead" aria-expanded={!tr?.collapsed} onclick={() => (trees[a.id] = { ...tr, collapsed: !tr?.collapsed })}>
          <span class="tw" class:open={!tr?.collapsed}>▸</span> <strong>{a.kurzname}</strong> <span class="muted small">{a.absender_email}</span>
        </button>
        {#if !tr?.collapsed}
          {#if tr?.loading}<p class="muted small pad">{t('common.loading')}</p>{/if}
          {#if tr?.error}<p class="err small pad" title={tr.error}>{tr.error}</p>{/if}
          <ul>
            {#each tr?.folders ?? [] as f (f.name)}
              <li>
                <button
                  class="folder"
                  class:on={cur.konto === a.id && cur.ordner === f.name}
                  class:drop={dropOn === `${a.id}/${f.name}`}
                  class:unread={f.unseen > 0}
                  style:padding-left={`${8 + f.ebene * 14}px`}
                  disabled={f.noselect}
                  title={f.pfad}
                  onclick={() => choose(a.id, f.name)}
                  ondragover={(e) => dragOver(e, a.id, f)}
                  ondragleave={() => (dropOn = null)}
                  ondrop={(e) => drop(e, a.id, f)}
                >
                  <span class="fname">{f.special ? special(f.special) : f.anzeige}</span>
                  {#if f.unseen > 0}<span class="count">{f.unseen}</span>{/if}
                </button>
              </li>
            {/each}
          </ul>
        {/if}
      </div>
    {/each}
  </aside>

  <section class="work">
    <div class="bar">
      <button class="btn small" onclick={() => respond('antwort')} disabled={!one} title="Strg+R">{t('mail.reply')}</button>
      <button class="btn small" onclick={() => respond('allen')} disabled={!one} title="Strg+Umschalt+R">{t('mail.reply_all')}</button>
      <button class="btn small" onclick={() => respond('weiterleiten')} disabled={!one} title="Strg+F">{t('mail.forward')}</button>
      <button class="btn small danger" onclick={remove} disabled={!selected.length} title={t('mail.delete_hint')}>{inTrash ? t('mail.purge') : t('mail.delete')}</button>
      <select class="move" aria-label={t('mail.move_to')} disabled={!selected.length || !moveTargets.length} onchange={(e) => { moveTo(e.currentTarget.value); e.currentTarget.value = ''; }}>
        <option value="">{t('mail.move_to')}</option>
        {#each moveTargets as f (f.name)}<option value={f.name}>{'  '.repeat(f.ebene)}{f.special ? special(f.special) : f.anzeige}</option>{/each}
      </select>
      <button class="btn small" onclick={toggleRead} disabled={!selected.length} title="Strg+K">{t('mail.read_unread')}</button>
      <button class="btn small" onclick={toggleFlag} disabled={!selected.length}>{t('mail.flag')}</button>
      <form class="search" onsubmit={search} role="search">
        <select bind:value={field} aria-label={t('mail.search_field')}>
          <option value="alle">{t('mail.search.alle')}</option>
          <option value="von">{t('mail.search.von')}</option>
          <option value="betreff">{t('mail.search.betreff')}</option>
          <option value="text">{t('mail.search.text')}</option>
        </select>
        <input type="search" bind:this={searchInput} bind:value={query} placeholder={t('mail.search_hint')} aria-label={t('mail.search_hint')} onkeydown={(e) => e.key === 'Escape' && clearSearch()} />
        {#if searched}<button type="button" class="btn quiet small" onclick={clearSearch}>{t('mail.search_clear')}</button>{/if}
      </form>
      <div class="seg" role="group" aria-label={t('mail.layout')}>
        <button class:on={layout === 'below'} aria-pressed={layout === 'below'} onclick={() => setLayout('below')} title={t('mail.layout_below')}>▭</button>
        <button class:on={layout === 'right'} aria-pressed={layout === 'right'} onclick={() => setLayout('right')} title={t('mail.layout_right')}>◫</button>
      </div>
    </div>

    <div class="panes">
      <div class="list" bind:this={listEl} tabindex="-1" role="grid" aria-label={t('mail.messages')} aria-multiselectable="true" onkeydown={listKey}>
        <table>
          <thead>
            <tr>
              <th class="ic" aria-label={t('mail.flags')}></th>
              <th aria-sort={ariaSort('von')}><button onclick={() => sortBy('von')}>{curFolder?.special === 'sent' || curFolder?.special === 'drafts' ? t('mail.to') : t('mail.from')}{sortMark('von')}</button></th>
              <th aria-sort={ariaSort('betreff')}><button onclick={() => sortBy('betreff')}>{t('mail.subject')}{sortMark('betreff')}</button></th>
              <th class="date" aria-sort={ariaSort('datum')}><button onclick={() => sortBy('datum')}>{t('mail.date')}{sortMark('datum')}</button></th>
            </tr>
          </thead>
          <tbody>
            {#each sorted as m (m.uid)}
              <tr
                data-uid={m.uid}
                class:unread={!m.gelesen}
                class:sel={selected.includes(m.uid)}
                aria-selected={selected.includes(m.uid)}
                draggable="true"
                ondragstart={(e) => dragStart(e, m)}
                onclick={(e) => rowClick(e, m)}
              >
                <td class="ic">
                  {#if m.markiert}<span class="flagged" title={t('mail.flagged')}>⚑</span>{/if}
                  {#if m.anhang}<span title={t('mail.has_attachment')}>📎</span>{/if}
                  {#if m.beantwortet}<span class="muted" title={t('mail.answered')}>↩</span>{:else if m.weitergeleitet}<span class="muted" title={t('mail.forwarded')}>↪</span>{/if}
                </td>
                <td class="from">{curFolder?.special === 'sent' || curFolder?.special === 'drafts' ? (m.an.map(personName).join(', ') || '—') : personName(m.von) || '—'}</td>
                <td class="subj">{m.betreff || t('mail.no_subject')}</td>
                <td class="date" title={m.datum ?? ''}>{listDate(m.datum, session.lang === 'de' ? 'de-DE' : undefined)}</td>
              </tr>
            {/each}
          </tbody>
        </table>
        {#if listError}<p class="err pad">{listError}</p>{/if}
        {#if !listBusy && !listError && cur.konto && !messages.length}<p class="empty">{searched ? t('mail.no_hits') : t('mail.empty_folder')}</p>{/if}
        <div class="more">
          {#if listBusy}<span class="muted small">{t('common.loading')}</span>
          {:else if next}<button class="btn small" onclick={() => loadList(false)}>{t('mail.load_more')}</button>{/if}
          {#if cur.konto}<span class="muted small">{t(searched ? 'mail.hits_n' : 'mail.total_n', { n: total, shown: messages.length })}</span>{/if}
        </div>
      </div>

      <div class="preview" aria-live="polite">
        {#if viewBusy && !view}<p class="muted pad">{t('common.loading')}</p>
        {:else if view}
          <header class="vhead">
            <h2>{view.betreff || t('mail.no_subject')}</h2>
            <dl>
              <dt>{t('mail.from')}</dt>
              <dd>
                {personsText(view.von)}
                {#each view.absender_adressen as a (a.adr_id)}
                  <a class="chip copper" href={`#/addresses/${a.adr_id}`} title={t('mail.address_link')}>{a.name}{roleText(a) ? ` · ${roleText(a)}` : ''}</a>
                {/each}
              </dd>
              {#if view.an.length}<dt>{t('mail.to')}</dt><dd>{personsText(view.an)}</dd>{/if}
              {#if view.cc.length}<dt>{t('mail.cc')}</dt><dd>{personsText(view.cc)}</dd>{/if}
              {#if view.datum}<dt>{t('mail.date')}</dt><dd>{new Date(view.datum).toLocaleString(session.lang === 'de' ? 'de-DE' : undefined)}</dd>{/if}
            </dl>
            <div class="vtools">
              {#if inDrafts}<button class="btn small primary" onclick={editDraft}>{t('mail.edit_draft')}</button>{/if}
              <button class="btn small" onclick={openLink} disabled={!view.message_id} title={view.message_id ? '' : t('mail.no_message_id')}>{t('mail.link')}</button>
              <button class="btn small quiet" onclick={() => download(srcPath(), `nachricht-${view.uid}.eml`)}>{t('mail.source')}</button>
              {#if view.html}
                <label class="small chk"><input type="checkbox" checked={plain} onchange={(e) => setPlain(e.currentTarget.checked)} /> {t('mail.plain')}</label>
              {/if}
            </div>
            {#if view.zuordnungen.length}
              <div class="links">
                <span class="muted small">{t('mail.linked_to')}</span>
                {#each view.zuordnungen as l (l.id)}
                  <span class="chip"><a href={linkHref(l)}>{t(`mail.target.${l.ziel_art}`)} #{l.ziel_id}</a>
                    <button class="x" aria-label={t('mail.unlink')} title={t('mail.unlink')} onclick={() => unlink(l)}>×</button></span>
                {/each}
              </div>
            {/if}
            {#if view.anhaenge.length}
              <ul class="atts">
                {#each view.anhaenge as a (a.index)}
                  <li>
                    <button class="btn small quiet" onclick={() => download(attPath(a), a.name)} title={t('mail.download')}>📎 {a.name} <span class="muted small">{sizeText(a.groesse)}</span></button>
                    {#if can('teile')}<button class="btn small quiet" onclick={() => openDatasheet(a)}>{t('mail.as_datasheet')}</button>{/if}
                    <!-- an incoming document (J2): captured with status neu, prefilled, nothing booked -->
                    {#if can('einstellungen') && /\.(pdf|xml)$/i.test(a.name)}<button class="btn small quiet" onclick={() => asReceipt(a)} disabled={receiptBusy}>{t('mail.as_receipt')}</button>{/if}
                  </li>
                {/each}
              </ul>
            {/if}
          </header>
          {#if view.html && !plain && view.bilder_blockiert > 0 && !images}
            <div class="blocked small">
              {t('mail.images_blocked', { n: view.bilder_blockiert })}
              <button class="btn small" onclick={() => one && openMessage(one, true)}>{t('mail.load_images')}</button>
            </div>
          {/if}
          {#if view.html && !plain}
            <!-- sanitised on the server; no scripts, no same origin: the mail cannot reach ElagER -->
            <iframe class="body" title={t('mail.body')} sandbox="allow-popups allow-popups-to-escape-sandbox" referrerpolicy="no-referrer" srcdoc={view.html}></iframe>
          {:else if view.text}
            <pre class="body plain">{view.text}</pre>
          {:else}
            <p class="muted pad">{t('mail.no_text')}</p>
          {/if}
        {:else if selected.length > 1}
          <p class="empty">{t('mail.n_selected', { n: selected.length })}</p>
        {:else if cur.konto}
          <p class="empty">{t('mail.choose_message')}</p>
        {/if}
      </div>
    </div>
  </section>
</div>

<MailCompose bind:open={composeOpen} accounts={accounts} {footer} vorgabe={preferred} init={composeInit} onsent={sent} />

<Modal bind:open={linkOpen} title={t('mail.link_title')} width={480}>
  <form id="mail-link" onsubmit={saveLink} class="dlg">
    <p class="small muted">{view?.betreff}</p>
    <label>{t('mail.link_kind')}
      <select bind:value={linkArt} onchange={() => { linkId = null; loadLinkOptions(); }}>
        <option value="projekt">{t('mail.target.projekt')}</option>
        <option value="rechnung">{t('mail.target.rechnung')}</option>
        <option value="bestellung">{t('mail.target.bestellung')}</option>
      </select>
    </label>
    <SearchSelect bind:value={linkId} options={linkOptions} placeholder={t('mail.link_pick')} />
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (linkOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="mail-link" disabled={!linkId}>{t('mail.link')}</button>
  {/snippet}
</Modal>

<Modal bind:open={dsOpen} title={t('mail.datasheet_title')} width={520}>
  <form id="mail-ds" onsubmit={saveDatasheet} class="dlg">
    <p class="small">{t('mail.datasheet_text', { name: dsAtt?.name ?? '' })}</p>
    <input type="search" bind:value={dsQuery} oninput={dsSearch} placeholder={t('mail.part_search')} aria-label={t('mail.part_search')} />
    <ul class="parts">
      {#each dsParts as p (p.id)}
        <li><label><input type="radio" name="ds-part" checked={dsPart?.id === p.id} onchange={() => (dsPart = p)} /> {p.bezeichnung} <span class="muted small">#{p.id}</span></label></li>
      {/each}
    </ul>
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (dsOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="mail-ds" disabled={!dsPart}>{t('mail.as_datasheet')}</button>
  {/snippet}
</Modal>

<style>
  .mail { display: grid; grid-template-columns: minmax(200px, 260px) 1fr; height: 100%; min-height: 0; background: var(--silk); }
  .tree { border-right: 1px solid var(--line); overflow: auto; padding: var(--s2); display: flex; flex-direction: column; gap: var(--s2); background: #fff; }
  .treebar { display: flex; gap: var(--s2); }
  .acc ul { list-style: none; margin: 0; padding: 0; }
  .acchead { display: flex; align-items: baseline; gap: 6px; width: 100%; border: 0; background: none; padding: 4px; cursor: pointer; text-align: left; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .tw { display: inline-block; transition: transform 0.12s; }
  .tw.open { transform: rotate(90deg); }
  .folder { display: flex; align-items: center; gap: var(--s2); width: 100%; border: 0; background: none; padding: 3px 8px; border-radius: var(--r-s); cursor: pointer; text-align: left; }
  .folder:hover:not(:disabled) { background: var(--bench); }
  .folder.on { background: var(--copper-tint); color: var(--copper-2); }
  .folder.drop { outline: 2px dashed var(--copper); }
  .folder:disabled { cursor: default; color: var(--ink-3); }
  .folder.unread .fname { font-weight: 700; }
  .fname { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .count { font-size: 0.8rem; font-weight: 700; background: var(--copper); color: #fff; border-radius: 999px; padding: 0 6px; }
  .pad { padding: var(--s2) var(--s3); }
  .err { color: var(--red); overflow-wrap: anywhere; }

  .work { display: grid; grid-template-rows: auto 1fr; min-width: 0; min-height: 0; }
  .bar { display: flex; flex-wrap: wrap; gap: var(--s2); align-items: center; padding: var(--s2) var(--s3); border-bottom: 1px solid var(--line); background: var(--silk); }
  .bar select, .search input { height: 28px; border: 1px solid var(--line-2); border-radius: var(--r-s); background: #fff; padding: 0 6px; }
  .move { max-width: 180px; }
  .search { display: flex; gap: 4px; align-items: center; margin-left: auto; }
  .search input { width: 200px; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 2px 10px; cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; }

  .panes { display: grid; grid-template-rows: minmax(160px, 40%) 1fr; min-height: 0; }
  .mail.right .panes { grid-template-rows: 1fr; grid-template-columns: minmax(320px, 45%) 1fr; }
  .list { overflow: auto; border-bottom: 1px solid var(--line); background: #fff; outline: none; }
  .mail.right .list { border-bottom: 0; border-right: 1px solid var(--line); }
  table { width: 100%; border-collapse: collapse; table-layout: fixed; font-size: 0.92rem; }
  thead th { position: sticky; top: 0; background: var(--silk); border-bottom: 1px solid var(--line); text-align: left; padding: 0; z-index: 1; }
  thead button { width: 100%; text-align: left; border: 0; background: none; padding: 4px var(--s2); font-weight: 700; cursor: pointer; }
  th.ic, td.ic { width: 62px; white-space: nowrap; }
  th.date, td.date { width: 92px; text-align: right; white-space: nowrap; }
  td { padding: 3px var(--s2); border-bottom: 1px solid var(--bench); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; cursor: default; }
  td.from { width: 30%; }
  tr.unread td { font-weight: 700; }
  tr.sel td { background: var(--copper-tint); }
  tr:hover td { background: var(--bench); }
  tr.sel:hover td { background: var(--copper-tint); }
  .flagged { color: var(--red); }
  .more { display: flex; gap: var(--s3); align-items: center; justify-content: center; padding: var(--s2); }

  .preview { display: flex; flex-direction: column; min-height: 0; min-width: 0; overflow: hidden; background: #fff; }
  .vhead { padding: var(--s3) var(--s4); border-bottom: 1px solid var(--line); display: grid; gap: var(--s2); background: var(--silk); max-height: 50%; overflow: auto; }
  .vhead h2 { font-size: 1.05rem; overflow-wrap: anywhere; }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: 2px var(--s3); margin: 0; font-size: 0.9rem; }
  dt { color: var(--ink-3); }
  dd { margin: 0; overflow-wrap: anywhere; display: flex; flex-wrap: wrap; gap: 6px; align-items: center; }
  .chip a { color: inherit; text-decoration: none; }
  a.chip { text-decoration: none; }
  .vtools, .links { display: flex; flex-wrap: wrap; gap: var(--s2); align-items: center; }
  .chk { display: inline-flex; gap: 4px; align-items: center; }
  .x { border: 0; background: none; cursor: pointer; padding: 0 2px; }
  .atts { list-style: none; margin: 0; padding: 0; display: grid; gap: 2px; }
  .atts li { display: flex; flex-wrap: wrap; gap: 4px; align-items: center; }
  .blocked { display: flex; gap: var(--s3); align-items: center; padding: 6px var(--s4); background: var(--amber-tint); border-bottom: 1px solid var(--amber); }
  .body { flex: 1; min-height: 0; width: 100%; border: 0; background: #fff; }
  pre.body { margin: 0; padding: var(--s3) var(--s4); overflow: auto; white-space: pre-wrap; overflow-wrap: anywhere; font-family: var(--mono); font-size: 0.88rem; }

  .dlg { display: grid; gap: var(--s3); }
  .dlg label { display: grid; gap: 4px; }
  .dlg select, .dlg input[type=search] { height: 32px; border: 1px solid var(--line-2); border-radius: var(--r-s); padding: 0 var(--s2); background: #fff; }
  .parts { list-style: none; margin: 0; padding: 0; max-height: 280px; overflow: auto; display: grid; gap: 2px; }
  .parts label { display: flex; gap: 6px; align-items: center; cursor: pointer; }

  @media (max-width: 1100px) {
    .mail.right .panes { grid-template-columns: 1fr; grid-template-rows: minmax(160px, 40%) 1fr; }
    .search input { width: 140px; }
  }
  @media (max-width: 820px) {
    .mail { grid-template-columns: 1fr; grid-template-rows: auto 1fr; }
    .tree { max-height: 30vh; border-right: 0; border-bottom: 1px solid var(--line); }
  }
  @media (prefers-reduced-motion: reduce) { .tw { transition: none; } }
</style>
