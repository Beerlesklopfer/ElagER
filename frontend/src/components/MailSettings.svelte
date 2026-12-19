<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Einstellungen → Mail: mail accounts (table elager_mailkonto) with sender,
  // SMTP, IMAP, folders and purposes. Passwords are never entered here: they
  // live only in the server's elager.ini ([Mail.<Kurzname>] Passwort=…); the
  // page only shows whether one is there and the lines to add. Without an
  // account for a purpose the old [Mail] of the elager.ini sends.
  // An account can be a user's personal mailbox (v45: owner chosen only with
  // the right „Benutzer“); it then sends that user's document mails and
  // serves nobody else: no purposes, never the default; only the right
  // „Benutzer“ changes, deletes or tests it. Below:
  // the one footer of the organisation under every mail (v45, replaces the
  // signature per account; changed only with the right „Benutzer“).
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { askDelete } from '../lib/confirm.svelte.js';
  import { can, loggedIn } from '../lib/auth.svelte.js';
  import { app } from '../lib/app.svelte.js';
  import Modal from './Modal.svelte';

  const uid = $props.id();
  const formId = `mail-form-${uid}`;

  let data = $state(null);
  let error = $state(null);
  let open = $state(false);
  let v = $state({});
  let formError = $state(null);
  let busy = $state(false);
  // connection tests per account: { [id]: { smtp?: {...}, imap?: {...} } }
  let tests = $state({});
  let testing = $state(null);
  // the footer of the organisation (/api/mail-footer)
  let footer = $state(null);
  let fText = $state('');
  let fActive = $state(true);
  let fBusy = $state(false);

  const editable = $derived(!!data && !data.schreibgeschuetzt && (!loggedIn() || can('einstellungen')));
  const purposeLabel = (z) => t(`mailacc.purpose.${z}`);
  // a password in the ini binds the connection: only `benutzer` changes it (the server refuses too)
  const connLocked = $derived(!!v?.id && !!v?.passwort_in_ini && loggedIn() && !can('benutzer'));

  async function load() {
    error = null;
    try { data = await api.get('/mail-accounts'); } catch (e) { error = e.message; }
    loadFooter();
  }

  async function loadFooter() {
    try {
      footer = await api.get('/mail-footer');
      fText = footer.text ?? footer.standard;
      fActive = footer.aktiv;
    } catch (e) { footer = null; }
  }

  async function saveFooter() {
    fBusy = true;
    try {
      // the default unchanged is stored as „no own text“ (it follows later versions)
      const text = fText.trim() && fText.trim() !== footer.standard.trim() ? fText : null;
      footer = await api.put('/mail-footer', { text, aktiv: fActive });
      fText = footer.text ?? footer.standard;
      toast(t('mailfooter.saved'));
    } catch (e) { fail(e); } finally { fBusy = false; }
  }

  const ownerName = (id) => {
    const u = data?.benutzer?.find((b) => b.id === id);
    return u ? (u.anzeigename ? `${u.anzeigename} (${u.name})` : u.name) : `#${id}`;
  };
  // only the administration right chooses the owner of a personal mailbox
  const ownerLocked = $derived(loggedIn() && !can('benutzer'));
  // a personal mailbox: changed, deleted and tested only with the right „Benutzer“
  const mayTouch = (k) => !k.benutzer_id || !ownerLocked;
  $effect(() => { load(); });

  const SEC = ['starttls', 'tls', 'none'];
  function add() {
    v = { aktiv: true, smtp_sicherheit: 'starttls', imap_sicherheit: 'tls', zwecke: [], standard: false, benutzer_id: null };
    formError = null;
    open = true;
  }
  function edit(k) {
    v = { ...k, zwecke: [...(k.zwecke ?? [])] };
    formError = null;
    open = true;
  }
  function togglePurpose(z, on) {
    const s = new Set(v.zwecke ?? []);
    if (on) s.add(z); else s.delete(z);
    v.zwecke = data.zwecke.map((x) => x.zweck).filter((x) => s.has(x));
  }

  async function save(e) {
    e?.preventDefault();
    busy = true;
    formError = null;
    const s = (x) => ((x ?? '').toString().trim() || null);
    const n = (x) => (x === '' || x == null ? null : Number(x));
    const body = {
      ...(v.id ? { id: v.id } : {}),
      kurzname: s(v.kurzname), bezeichnung: s(v.bezeichnung),
      absender_email: s(v.absender_email), absender_name: s(v.absender_name),
      smtp_server: s(v.smtp_server), smtp_port: n(v.smtp_port), smtp_sicherheit: v.smtp_sicherheit || 'starttls', smtp_benutzer: s(v.smtp_benutzer),
      imap_server: s(v.imap_server), imap_port: n(v.imap_port), imap_sicherheit: v.imap_sicherheit || 'tls', imap_benutzer: s(v.imap_benutzer),
      ordner_gesendet: s(v.ordner_gesendet), ordner_eingang: s(v.ordner_eingang),
      // a personal mailbox serves only its owner: no purposes, never the default
      zwecke: v.benutzer_id ? [] : (v.zwecke ?? []), standard: v.benutzer_id ? false : !!v.standard, aktiv: !!v.aktiv,
      // the owner (v45): only sent when the database has the column
      ...(data?.persoenlich_verfuegbar ? { benutzer_id: v.benutzer_id ?? null } : {}),
    };
    try {
      const saved = await api.post('/mail-accounts', body);
      toast(t('common.saved'));
      open = false;
      await load();
      // a new account without password: show the lines for the ini right away
      if (!saved.passwort_in_ini && saved.smtp_benutzer) toast(t('mailacc.pw_missing_toast', { section: saved.ini_abschnitt }));
      // the send dialogs read the sender from the server info
      api.get('/info').then((i) => (app.info = i)).catch(() => {});
    } catch (err) { formError = err.message; } finally { busy = false; }
  }

  async function remove(k) {
    if (!(await askDelete(k.kurzname, t('mailacc.delete_q', { name: k.kurzname, section: k.ini_abschnitt })))) return;
    try {
      await api.del(`/mail-accounts/${k.id}`);
      toast(t('mailacc.deleted'));
      await load();
    } catch (e) { fail(e); }
  }

  async function test(k, art) {
    testing = `${k.id}-${art}`;
    try {
      const r = await api.post(`/mail-accounts/${k.id}/test`, { art });
      tests[k.id] = { ...(tests[k.id] ?? {}), [art]: r };
    } catch (e) {
      tests[k.id] = { ...(tests[k.id] ?? {}), [art]: { ok: false, meldung: e.message } };
    } finally { testing = null; }
  }

  const server = (h, p, sec) => (h ? `${h}${p ? `:${p}` : ''} · ${sec}` : null);
</script>

<div class="mail">
  {#if error}<p class="error" role="alert">{error}</p>
  {:else if !data}<p class="muted">{t('common.loading')}</p>
  {:else if !data.verfuegbar}<p class="muted">{t('mailacc.upgrade')}</p>
  {:else}
    <p class="small">{t('mailacc.intro')}</p>
    <p class="small hint">{t('mailacc.pw_rule', { file: data.ini_datei })}</p>
    {#if data.schreibgeschuetzt}<p class="small muted">{t('mailacc.readonly_db')}</p>{/if}

    <h3>{t('mailacc.usage')}</h3>
    <table class="data usage">
      <thead><tr><th>{t('mailacc.purpose')}</th><th>{t('mailacc.account')}</th></tr></thead>
      <tbody>
        {#each data.verwendung as u}
          <tr><td>{purposeLabel(u.zweck)}</td><td>{#if u.konto}<span class="mono">{u.konto}</span>{:else}<span class="muted">{t('mailacc.fallback_ini')}</span>{/if}</td></tr>
        {/each}
      </tbody>
    </table>
    <p class="small">{t('mailacc.fallback')}:
      {#if data.fallback?.configured}{t(data.fallback.relay ? 'company.mail_ready_relay' : 'company.mail_ready', { sender: data.fallback.absender })}
      {:else if data.fallback?.fehler}<span class="err">{data.fallback.fehler}</span>
      {:else}<span class="muted">{t('company.mail_not_set')}</span>{/if}
    </p>

    <div class="bar">
      <h3>{t('mailacc.accounts')}</h3>
      {#if editable}<button class="btn small" type="button" onclick={add}>{t('mailacc.new')}</button>{/if}
    </div>
    {#if !data.konten.length}<p class="muted small">{t('mailacc.none')}</p>{/if}
    {#each data.konten as k (k.id)}
      <section class="acc" class:off={!k.aktiv}>
        <div class="head">
          <strong class="mono">{k.kurzname}</strong>
          {#if k.bezeichnung}<span>{k.bezeichnung}</span>{/if}
          {#if k.standard}<span class="chip">{t('mailacc.default')}</span>{/if}
          {#if k.benutzer_id}<span class="chip">{t('mailacc.personal_chip', { name: ownerName(k.benutzer_id) })}</span>{/if}
          {#if !k.aktiv}<span class="chip">{t('mailacc.inactive')}</span>{/if}
          <span class="spacer"></span>
          {#if editable && mayTouch(k)}
            <button class="btn small" type="button" onclick={() => edit(k)}>{t('common.edit')}</button>
            <button class="btn small" type="button" onclick={() => remove(k)}>{t('common.delete')}</button>
          {/if}
        </div>
        <dl>
          <dt>{t('mailacc.sender')}</dt><dd>{k.absender_name ? `${k.absender_name} <${k.absender_email}>` : k.absender_email}</dd>
          <dt>SMTP</dt><dd>{server(k.smtp_server, k.smtp_port, k.smtp_sicherheit) ?? t('mailacc.relay')}{#if k.smtp_benutzer} · {k.smtp_benutzer}{/if}</dd>
          <dt>IMAP</dt><dd>{server(k.imap_server, k.imap_port, k.imap_sicherheit) ?? '–'}{#if k.imap_server} · {k.imap_benutzer || k.smtp_benutzer || k.absender_email}{/if}
            {#if k.ordner_gesendet || k.ordner_eingang}<span class="muted"> · {[k.ordner_gesendet && `${t('mailacc.folder_sent')}: ${k.ordner_gesendet}`, k.ordner_eingang && `${t('mailacc.folder_inbox')}: ${k.ordner_eingang}`].filter(Boolean).join(' · ')}</span>{/if}</dd>
          <dt>{t('mailacc.purposes')}</dt><dd>{#each k.zwecke as z}<span class="chip">{purposeLabel(z)}</span> {:else}<span class="muted">–</span>{/each}</dd>
          <dt>{t('mailacc.password')}</dt>
          <dd>
            {#if k.passwort_in_ini}<span class="ok">✓ {t('mailacc.pw_present', { section: k.ini_abschnitt })}</span>
            {:else if k.passwort_fehler}<span class="err">{k.passwort_fehler}</span>
            {:else}<span class="muted">{t('mailacc.pw_absent')}</span>{/if}
          </dd>
        </dl>
        {#if !k.passwort_in_ini}
          <details open={!!k.smtp_benutzer || !!k.imap_server}>
            <summary class="small">{t('mailacc.ini_lines')}</summary>
            <pre class="ini">{k.ini_zeilen.join('\n')}</pre>
            <p class="small hint">{t('mailacc.ini_lines_hint')}</p>
          </details>
        {/if}
        {#if k.versand && !k.versand.configured && k.versand.fehler}<p class="small err">{k.versand.fehler}</p>{/if}
        {#if mayTouch(k)}
        <p class="tests">
          <button class="btn small" type="button" onclick={() => test(k, 'smtp')} disabled={!!testing}>{t('mailacc.test_smtp')}</button>
          <button class="btn small" type="button" onclick={() => test(k, 'imap')} disabled={!!testing || !k.imap_server}>{t('mailacc.test_imap')}</button>
          {#if testing?.startsWith(`${k.id}-`)}<span class="muted small">{t('mailacc.testing')}</span>{/if}
        </p>
        {/if}
        {#each ['smtp', 'imap'] as art}
          {#if tests[k.id]?.[art]}
            {@const r = tests[k.id][art]}
            <p class="small" class:err={!r.ok} role="status">{art.toUpperCase()}: {r.meldung}</p>
            {#if r.ordner?.length}<p class="small muted">{t('mailacc.folders')}: {r.ordner.join(' · ')}</p>{/if}
          {/if}
        {/each}
      </section>
    {/each}

    <h3>{t('mailfooter.title')}</h3>
    {#if !footer}<p class="muted small">{t('common.loading')}</p>
    {:else if !footer.verfuegbar}<p class="muted small">{t('mailfooter.upgrade')}</p>
    {:else}
      <section class="footer">
        <p class="small">{t('mailfooter.intro')}</p>
        <label class="field check"><span><input type="checkbox" bind:checked={fActive} disabled={!footer.darf_aendern} /> {t('mailfooter.active')}</span></label>
        <textarea bind:value={fText} rows="10" maxlength={footer.max} class="mono" aria-label={t('mailfooter.title')} disabled={!footer.darf_aendern || !fActive}></textarea>
        <span class="hint">{t('mailfooter.placeholders', { list: footer.platzhalter.map((p) => p.name).join(', ') })}</span>
        {#if footer.vorschau}
          <details>
            <summary class="small">{t('mailfooter.preview')}</summary>
            <pre class="ini">-- {'\n'}{footer.vorschau}</pre>
          </details>
        {/if}
        {#if footer.geaendert_von}<p class="small muted">{t('mailfooter.changed', { who: footer.geaendert_von, when: footer.geaendert_am ?? '' })}</p>{/if}
        {#if footer.darf_aendern}
          <div class="tests">
            <button class="btn quiet small" type="button" onclick={() => (fText = footer.standard)}>{t('mailfooter.default_btn')}</button>
            <button class="btn primary small" type="button" onclick={saveFooter} disabled={fBusy}>{t('common.save')}</button>
          </div>
        {:else}<p class="small hint">{t('mailfooter.readonly')}</p>{/if}
      </section>
    {/if}
  {/if}
</div>

<Modal bind:open title={v.id ? t('mailacc.edit') : t('mailacc.new')} width={680} name="mail-account">
  <form id={formId} class="form" onsubmit={save}>
    <label class="field">{t('mailacc.short_name')}<input type="text" class="mono" bind:value={v.kurzname} disabled={connLocked} required maxlength="32" pattern="[A-Za-z0-9][A-Za-z0-9_\-]*" spellcheck="false" autocomplete="off" />
      <span class="hint">{t('mailacc.short_name_hint')}</span></label>
    <label class="field">{t('common.name')}<input type="text" bind:value={v.bezeichnung} maxlength="100" /></label>
    <label class="field">{t('mailacc.sender_address')}<input type="email" bind:value={v.absender_email} required maxlength="250" autocomplete="off" placeholder="rechnung@example.org" /></label>
    <label class="field">{t('mailacc.sender_name')}<input type="text" bind:value={v.absender_name} maxlength="100" /></label>

    {#if connLocked}<p class="wide small hint">{t('mailacc.conn_locked')}</p>{/if}
    <fieldset class="wide">
      <legend>SMTP</legend>
      <div class="grid3">
        <label class="field">{t('mailacc.server')}<input type="text" bind:value={v.smtp_server} disabled={connLocked} maxlength="250" placeholder="mail.example.org" spellcheck="false" autocomplete="off" /></label>
        <label class="field">{t('mailacc.port')}<input type="number" min="1" max="65535" step="1" bind:value={v.smtp_port} disabled={connLocked} placeholder={v.smtp_server ? (v.smtp_sicherheit === 'tls' ? '465' : v.smtp_sicherheit === 'none' ? '25' : '587') : '25'} /></label>
        <label class="field">{t('mailacc.security')}<select bind:value={v.smtp_sicherheit} disabled={connLocked}>{#each SEC as s}<option value={s}>{t(`mailacc.sec.${s}`)}</option>{/each}</select></label>
      </div>
      <label class="field">{t('mailacc.user')}<input type="text" bind:value={v.smtp_benutzer} disabled={connLocked} maxlength="250" spellcheck="false" autocomplete="off" /></label>
      <span class="hint">{t('mailacc.smtp_hint')}</span>
    </fieldset>

    <fieldset class="wide">
      <legend>IMAP</legend>
      <div class="grid3">
        <label class="field">{t('mailacc.server')}<input type="text" bind:value={v.imap_server} disabled={connLocked} maxlength="250" placeholder="mail.example.org" spellcheck="false" autocomplete="off" /></label>
        <label class="field">{t('mailacc.port')}<input type="number" min="1" max="65535" step="1" bind:value={v.imap_port} disabled={connLocked} placeholder={v.imap_sicherheit === 'tls' ? '993' : '143'} /></label>
        <label class="field">{t('mailacc.security')}<select bind:value={v.imap_sicherheit} disabled={connLocked}>{#each SEC.filter((s) => s !== 'none') as s}<option value={s}>{t(`mailacc.sec.${s}`)}</option>{/each}</select></label>
      </div>
      <label class="field">{t('mailacc.user')}<input type="text" bind:value={v.imap_benutzer} disabled={connLocked} maxlength="250" spellcheck="false" autocomplete="off" placeholder={v.smtp_benutzer || v.absender_email || ''} /></label>
      <div class="grid2">
        <label class="field">{t('mailacc.folder_sent')}<input type="text" bind:value={v.ordner_gesendet} maxlength="250" placeholder="Sent" disabled={!v.imap_server} /></label>
        <label class="field">{t('mailacc.folder_inbox')}<input type="text" bind:value={v.ordner_eingang} maxlength="250" placeholder="INBOX" disabled={!v.imap_server} /></label>
      </div>
      <span class="hint">{t('mailacc.imap_hint')}</span>
    </fieldset>

    {#if data?.persoenlich_verfuegbar}
      <label class="field wide">{t('mailacc.owner')}
        <select bind:value={v.benutzer_id} disabled={ownerLocked} onchange={() => { if (v.benutzer_id) { v.zwecke = []; v.standard = false; } }}>
          <option value={null}>{t('mailacc.owner_none')}</option>
          {#each data.benutzer ?? [] as u (u.id)}<option value={u.id}>{u.anzeigename ? `${u.anzeigename} (${u.name})` : u.name}{u.aktiv ? '' : ` – ${t('mailacc.inactive')}`}</option>{/each}
        </select>
        <span class="hint">{t('mailacc.owner_hint')}</span>
      </label>
    {/if}

    {#if v.benutzer_id}
      <p class="wide small hint">{t('mailacc.personal_only_owner')}</p>
    {:else}
    <fieldset class="wide">
      <legend>{t('mailacc.purposes')}</legend>
      <div class="purposes">
        {#each data?.zwecke ?? [] as z}
          <label class="check"><input type="checkbox" checked={v.zwecke?.includes(z.zweck)} onchange={(e) => togglePurpose(z.zweck, e.currentTarget.checked)} /> {purposeLabel(z.zweck)}</label>
        {/each}
      </div>
      <span class="hint">{t('mailacc.purposes_hint')}</span>
    </fieldset>
    <label class="field check"><span><input type="checkbox" bind:checked={v.standard} disabled={!v.aktiv} /> {t('mailacc.default')}</span>
      <span class="hint">{t('mailacc.default_hint')}</span></label>
    {/if}
    <label class="field check"><span><input type="checkbox" bind:checked={v.aktiv} onchange={() => { if (!v.aktiv) v.standard = false; }} /> {t('mailacc.active')}</span></label>
    <p class="wide small hint">{t('mailacc.pw_rule_short', { section: `[Mail.${v.kurzname || '<Kurzname>'}]` })}</p>
  </form>
  {#if formError}<p class="error" role="alert">{formError}</p>{/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={formId} disabled={busy}>{t('common.save')}</button>
  {/snippet}
</Modal>

<style>
  .mail { display: grid; gap: var(--s2); max-width: 980px; }
  h3 { margin: var(--s2) 0 0; font-size: 1rem; }
  .bar { display: flex; gap: var(--s2); align-items: center; }
  .bar h3 { margin-right: auto; }
  .usage { max-width: 520px; }
  .acc { border: 1px solid var(--line, #ddd); border-radius: 6px; padding: var(--s2) var(--s3); display: grid; gap: var(--s1, 4px); }
  .acc.off { opacity: 0.7; }
  .head { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .spacer { flex: 1; }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: 2px var(--s3); margin: 0; font-size: 0.9rem; }
  dt { color: var(--ink-3); }
  dd { margin: 0; }
  .ini { margin: 4px 0; padding: 6px 8px; background: var(--bg-2, #f4f4f4); border-radius: 4px; font-size: 0.85rem; }
  .tests { display: flex; gap: var(--s2); align-items: center; margin: 0; }
  .form { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s3); }
  .wide { grid-column: 1 / -1; }
  fieldset { display: grid; gap: var(--s2); }
  .grid3 { display: grid; grid-template-columns: 2fr 1fr 1fr; gap: var(--s2); }
  .grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s2); }
  .purposes { display: flex; flex-wrap: wrap; gap: var(--s3); }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .err { color: var(--danger, #b00020); }
  .ok { color: var(--ok, #2e7d32); }
  .chip { margin-left: 2px; }
  .footer { display: grid; gap: var(--s2); max-width: 680px; }
</style>
