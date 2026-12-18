<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<!--
  Compose window of the mail app: new mail, reply, reply all, forward (inline
  with the original's attachments, or the whole message as attachment) and
  drafts. Sending goes through the account's SMTP settings on the server
  (/api/mail/send), which also files the copy in Sent.
  init: { konto_id, an, cc, bcc, betreff, text, art, bezug, in_reply_to,
          references, originale: [{index, name, groesse, inline}], entwurf }
-->
<script>
  import Modal from './Modal.svelte';
  import MailAddressField from './MailAddressField.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { sizeText, base64Size, splitAddresses, withSignature, swapSignature } from '../lib/mail.js';

  let { open = $bindable(false), accounts = [], init = null, onsent = undefined } = $props();

  // attachments of one mail together, before base64 (the server takes 30 MB of JSON)
  const MAX_TOTAL = 20 * 1024 * 1024;

  let form = $state(empty());
  let files = $state([]);
  let originals = $state([]);
  let asAttachment = $state(false);
  let showBcc = $state(false);
  let busy = $state(false);
  let dirty = $state(false);
  const uid = Math.random().toString(36).slice(2, 8);

  function empty() {
    return { konto_id: null, an: '', cc: '', bcc: '', betreff: '', text: '' };
  }

  // a new init (another mail to write) fills the form
  let lastInit = null;
  $effect(() => {
    if (open && init && init !== lastInit) {
      lastInit = init;
      const def = accounts.find((a) => a.standard) ?? accounts[0];
      form = { ...empty(), ...pick(init), konto_id: init.konto_id ?? def?.id ?? null };
      // new mail, reply, forward: the account's signature (a draft has its own text)
      if (!init.entwurf) form.text = withSignature(form.text, sigOf(form.konto_id));
      lastKonto = form.konto_id;
      files = [];
      originals = (init.originale ?? []).map((o) => ({ ...o, on: !o.inline }));
      asAttachment = !!init.als_anhang;
      showBcc = !!init.bcc;
      dirty = false;
    }
  });

  const sigOf = (id) => accounts.find((a) => a.id === Number(id))?.signatur ?? null;
  // another sending account: its signature replaces the old one
  let lastKonto = null;
  $effect(() => {
    const k = form.konto_id;
    if (open && lastKonto != null && k !== lastKonto) {
      form.text = swapSignature(form.text, sigOf(lastKonto), sigOf(k));
      lastKonto = k;
    }
  });

  function pick(i) {
    const o = {};
    for (const k of ['an', 'cc', 'bcc', 'betreff', 'text']) if (i[k] != null) o[k] = i[k];
    return o;
  }

  const isForward = $derived(init?.art === 'weiterleiten');
  const total = $derived(files.reduce((s, f) => s + base64Size(f.daten), 0));

  function readFile(f) {
    return new Promise((resolve, reject) => {
      const r = new FileReader();
      r.onload = () => resolve(String(r.result).replace(/^data:[^,]*,/, ''));
      r.onerror = () => reject(r.error);
      r.readAsDataURL(f);
    });
  }

  async function addFiles(e) {
    const list = [...(e.target.files ?? [])];
    e.target.value = '';
    for (const f of list) {
      if (total + f.size > MAX_TOTAL) { toast(t('mail.too_big', { max: sizeText(MAX_TOTAL) }), 'error'); break; }
      try {
        files = [...files, { name: f.name, mime: f.type || 'application/octet-stream', daten: await readFile(f) }];
        dirty = true;
      } catch (err) { fail(err); }
    }
  }

  function body() {
    return {
      konto_id: Number(form.konto_id),
      an: form.an, cc: form.cc, bcc: form.bcc,
      betreff: form.betreff, text: form.text,
      anhaenge: files,
      bezug: init?.bezug ?? null,
      art: init?.art ?? null,
      original_anhaenge: originals.filter((o) => o.on).map((o) => o.index),
      als_anhang: isForward && asAttachment,
      entwurf: init?.entwurf ?? null,
      in_reply_to: init?.in_reply_to ?? null,
      references: init?.references ?? [],
    };
  }

  async function send(e) {
    e?.preventDefault();
    if (!form.konto_id) { toast(t('mail.no_account'), 'error'); return; }
    if (!splitAddresses(form.an).length && !splitAddresses(form.cc).length && !splitAddresses(form.bcc).length) { toast(t('mail.no_recipient'), 'error'); return; }
    if (!form.betreff.trim() && !(await ask({ title: t('mail.no_subject_title'), text: t('mail.no_subject_text'), ok: t('mail.send') }))) return;
    busy = true;
    try {
      const r = await api.post('/mail/send', body());
      toast(r.kopie ? t('mail.sent_copy', { ordner: r.kopie }) : t('mail.sent'));
      if (r.warnung) toast(r.warnung, 'warn', 10000);
      dirty = false;
      open = false;
      onsent?.(r);
    } catch (err) { fail(err); } finally { busy = false; }
  }

  async function saveDraft() {
    if (!form.konto_id) { toast(t('mail.no_account'), 'error'); return; }
    busy = true;
    try {
      const r = await api.post('/mail/drafts', body());
      toast(t('mail.draft_saved', { ordner: r.ordner }));
      dirty = false;
      open = false;
      onsent?.(r);
    } catch (err) { fail(err); } finally { busy = false; }
  }

  async function cancel() {
    if (dirty && !(await ask({ title: t('mail.discard_title'), text: t('mail.discard_text'), ok: t('mail.discard'), danger: true }))) return;
    dirty = false;
    open = false;
  }

  function key(e) {
    // Ctrl+Enter sends, as in Evolution
    if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') { e.preventDefault(); send(); }
  }
  const touch = () => (dirty = true);
</script>

<Modal bind:open title={init?.titel ?? t('mail.compose')} width={780} name="mail-compose" fill>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <form id={`mc-${uid}`} class="compose" onsubmit={send} onkeydown={key}>
    <div class="field">
      <label for={`mc-from-${uid}`}>{t('mail.from')}</label>
      <select id={`mc-from-${uid}`} bind:value={form.konto_id} onchange={touch}>
        {#each accounts as a (a.id)}<option value={a.id}>{a.absender} ({a.kurzname})</option>{/each}
      </select>
    </div>
    <MailAddressField id={`mc-to-${uid}`} label={t('mail.to')} bind:value={form.an} oninput={touch} />
    <MailAddressField id={`mc-cc-${uid}`} label={t('mail.cc')} bind:value={form.cc} oninput={touch} />
    {#if showBcc}
      <MailAddressField id={`mc-bcc-${uid}`} label={t('mail.bcc')} bind:value={form.bcc} oninput={touch} />
    {:else}
      <div class="field"><span></span><button type="button" class="btn quiet small" onclick={() => (showBcc = true)}>{t('mail.add_bcc')}</button></div>
    {/if}
    <div class="field">
      <label for={`mc-subj-${uid}`}>{t('mail.subject')}</label>
      <input id={`mc-subj-${uid}`} type="text" bind:value={form.betreff} oninput={touch} />
    </div>
    <textarea aria-label={t('mail.text')} bind:value={form.text} oninput={touch} spellcheck="true"></textarea>

    <div class="atts">
      <label class="btn small">
        {t('mail.attach')}
        <input type="file" multiple onchange={addFiles} hidden />
      </label>
      {#each files as f, i (i)}
        <span class="chip">{f.name} <span class="muted small">{sizeText(base64Size(f.daten))}</span>
          <button type="button" class="x" aria-label={t('mail.remove_att', { name: f.name })} onclick={() => { files = files.filter((_, j) => j !== i); touch(); }}>×</button></span>
      {/each}
      {#each originals as o (o.index)}
        <label class="chip orig" class:off={!o.on || (isForward && asAttachment)}>
          <input type="checkbox" bind:checked={o.on} disabled={isForward && asAttachment} onchange={touch} /> {o.name} <span class="muted small">{sizeText(o.groesse)}</span>
        </label>
      {/each}
      {#if isForward}
        <label class="small asatt"><input type="checkbox" bind:checked={asAttachment} onchange={touch} /> {t('mail.forward_as_attachment')}</label>
      {/if}
    </div>
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={cancel} disabled={busy}>{t('common.cancel')}</button>
    <button class="btn" type="button" onclick={saveDraft} disabled={busy}>{t('mail.save_draft')}</button>
    <button class="btn primary" type="submit" form={`mc-${uid}`} disabled={busy} title={t('mail.send_hint')}>{busy ? t('mail.sending') : t('mail.send')}</button>
  {/snippet}
</Modal>

<style>
  .compose { display: grid; gap: var(--s2); grid-template-rows: auto auto auto auto auto minmax(240px, 1fr) auto; min-height: 100%; }
  .field { display: grid; grid-template-columns: 5.5em 1fr; align-items: center; gap: var(--s2); }
  .field label { color: var(--ink-2); text-align: right; }
  .field input, .field select { width: 100%; height: 32px; padding: 0 var(--s2); border: 1px solid var(--line-2); border-radius: var(--r-s); background: #fff; }
  textarea { width: 100%; min-height: 240px; resize: vertical; font-family: var(--mono); font-size: 0.92rem; padding: var(--s2); border: 1px solid var(--line-2); border-radius: var(--r-s); background: #fff; }
  .atts { display: flex; flex-wrap: wrap; gap: var(--s2); align-items: center; }
  .x { border: 0; background: none; cursor: pointer; padding: 0 2px; font-size: 1rem; line-height: 1; }
  .orig { cursor: pointer; }
  .orig.off { opacity: 0.55; }
  .asatt { display: inline-flex; gap: 4px; align-items: center; }
</style>
