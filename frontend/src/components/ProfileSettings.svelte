<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // The logged-in user's own profile (v45): contact data that documents name
  // as clerk („Ihr Ansprechpartner“, Reply-To, mail footer) and the own
  // mailbox, when an administrator linked one (Einstellungen → Mail). The
  // owner changes only the display name, the folders and the password; the
  // address and the servers are the administrator's (no sending in someone
  // else's name). The password goes into the server's elager.ini and is
  // never shown.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { app } from '../lib/app.svelte.js';

  const uid = $props.id();
  let profile = $state(null);
  let p = $state({ anzeigename: '', funktion: '', telefon: '', email: '' });
  let box = $state(null);
  let m = $state({});
  let pw = $state('');
  let busy = $state(false);

  // what the owner may change (the server refuses the rest)
  const FIELDS = ['absender_name', 'ordner_gesendet', 'ordner_eingang'];
  const server = (h, port, sec) => (h ? `${h}${port ? `:${port}` : ''} (${sec})` : null);

  async function load() {
    try {
      profile = await api.get('/me/profile');
      const u = profile.benutzer ?? {};
      p = { anzeigename: u.anzeigename ?? '', funktion: u.funktion ?? '', telefon: u.telefon ?? '', email: u.email ?? '' };
    } catch (e) { profile = { fehler: e.message }; }
    try {
      box = await api.get('/me/mail-account');
      m = box.konto ? Object.fromEntries(FIELDS.map((k) => [k, box.konto[k] ?? ''])) : {};
    } catch { box = null; }
  }
  $effect(() => { load(); });

  async function saveProfile(e) {
    e?.preventDefault();
    busy = true;
    try {
      profile = await api.put('/me/profile', p);
      toast(t('profile.saved'));
    } catch (err) { fail(err); } finally { busy = false; }
  }

  async function saveBox(e) {
    e?.preventDefault();
    busy = true;
    const s = (x) => ((x ?? '').toString().trim() || null);
    const body = Object.fromEntries(FIELDS.map((k) => [k, s(m[k])]));
    try {
      box = await api.put('/me/mail-account', body);
      toast(t('common.saved'));
      // the send dialogs read the sender from the server info
      api.get('/info').then((i) => (app.info = i)).catch(() => {});
    } catch (err) { fail(err); } finally { busy = false; }
  }

  async function savePassword(e) {
    e?.preventDefault();
    busy = true;
    try {
      const r = await api.post('/me/mail-account/password', { passwort: pw });
      box = { ...box, konto: r.konto };
      toast(t('profile.mail_pw_saved'));
    } catch (err) { fail(err); } finally { busy = false; pw = ''; }
  }
</script>

{#if profile?.verfuegbar}
  <section class="panel">
    <h2>{t('profile.title')}</h2>
    <p class="hint">{t('profile.hint')}</p>
    <form id={`profile-${uid}`} class="grid" onsubmit={saveProfile}>
      <label class="field">{t('profile.display_name')}<input type="text" bind:value={p.anzeigename} maxlength="100" autocomplete="name" /></label>
      <label class="field">{t('profile.function')}<input type="text" bind:value={p.funktion} maxlength="100" placeholder={t('profile.function_ph')} /></label>
      <label class="field">{t('profile.phone')}<input type="tel" bind:value={p.telefon} maxlength="50" autocomplete="tel" /></label>
      <label class="field">{t('profile.email')}<input type="email" bind:value={p.email} maxlength="250" autocomplete="email" />
        <span class="hint">{t('profile.email_hint')}</span></label>
    </form>
    <p class="small">{t('profile.contact_line')}: {#if profile.ansprechpartner}<b>{profile.ansprechpartner}</b>{:else}<span class="muted">{t('profile.no_contact')}</span>{/if}</p>
    <div><button class="btn primary small" type="submit" form={`profile-${uid}`} disabled={busy}>{t('common.save')}</button></div>
  </section>

  {#if box?.verfuegbar}
    <section class="panel">
      <h2>{t('profile.mailbox')}</h2>
      {#if !box.konto}
        <p class="muted small">{t('profile.no_mailbox')}</p>
      {:else}
        <p class="hint">{t('profile.mailbox_hint', { name: box.konto.kurzname })}</p>
        <form id={`box-${uid}`} class="grid" onsubmit={saveBox}>
          <label class="field">{t('mailacc.sender_name')}<input type="text" bind:value={m.absender_name} maxlength="100" /></label>
          <label class="field">{t('mailacc.folder_sent')}<input type="text" bind:value={m.ordner_gesendet} maxlength="250" placeholder="Sent" /></label>
          <label class="field">{t('mailacc.folder_inbox')}<input type="text" bind:value={m.ordner_eingang} maxlength="250" placeholder="INBOX" /></label>
        </form>
        <div><button class="btn small" type="submit" form={`box-${uid}`} disabled={busy}>{t('common.save')}</button></div>
        <dl class="small">
          <dt>{t('mailacc.sender_address')}</dt><dd>{box.konto.absender_email}</dd>
          <dt>SMTP</dt><dd>{server(box.konto.smtp_server, box.konto.smtp_port, box.konto.smtp_sicherheit) ?? t('mailacc.relay')}{#if box.konto.smtp_benutzer} · {box.konto.smtp_benutzer}{/if}</dd>
          <dt>IMAP</dt><dd>{server(box.konto.imap_server, box.konto.imap_port, box.konto.imap_sicherheit) ?? '–'}</dd>
        </dl>
        <p class="hint">{t('profile.mailbox_admin_fields')}</p>
        <p class="small">{t('mailacc.password')}:
          {#if box.konto.passwort_in_ini}<span class="ok">✓ {t('profile.mail_pw_present')}</span>
          {:else if box.konto.passwort_fehler}<span class="err">{box.konto.passwort_fehler}</span>
          {:else}<span class="muted">{t('mailacc.pw_absent')}</span>{/if}</p>
        <form class="pw" onsubmit={savePassword}>
          <label class="field">{t('profile.mail_pw')}<input type="password" bind:value={pw} required maxlength="256" autocomplete="new-password" />
            <span class="hint">{t('profile.mail_pw_hint')}</span></label>
          <div><button class="btn small" type="submit" disabled={busy || !pw}>{t('profile.mail_pw_set')}</button></div>
        </form>
      {/if}
    </section>
  {/if}
{/if}

<style>
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(220px, 1fr)); gap: var(--s3); }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: var(--s1) var(--s3); margin: var(--s2) 0; }
  dt { color: var(--ink-3); }
  dd { margin: 0; }
  .pw { display: grid; gap: var(--s2); max-width: 420px; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .ok { color: var(--ok, #2e7d32); }
  .err { color: var(--danger, #b00020); }
</style>
