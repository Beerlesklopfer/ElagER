<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // The tab "Mails" of a project: the switch "Mail", the state of its IMAP
  // folder Projekte/<Name> (retry button), the mails in it (newest first)
  // and one mail read-only as plain text. HTML is never rendered and no
  // remote content is loaded; attachments are downloads only.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { dateTime } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';

  let { projectId, writable = false, onchange = null } = $props();
  let info = $state(null);
  let listing = $state(null);
  let loading = $state(false);
  let error = $state('');
  let open = $state(null);
  let reading = $state(false);
  let busy = $state(false);
  let seq = 0;

  async function load() {
    const id = projectId;
    const my = ++seq;
    error = ''; open = null;
    try {
      const i = await api.get(`/projects/${id}/mail`);
      if (my !== seq) return;
      info = i;
      listing = null;
      if (!i.mail.aktiv) return;
      loading = true;
      const l = await api.get(`/projects/${id}/mails`);
      if (my === seq) listing = l;
    } catch (e) { if (my === seq) error = e.message; } finally { if (my === seq) loading = false; }
  }
  $effect(() => { projectId; load(); });

  async function toggle(on) {
    busy = true;
    try {
      await api.put(`/projects/${projectId}/mail`, { aktiv: on });
      toast(on ? t('pmail.switched_on') : t('pmail.switched_off'));
      onchange?.(on);
      await load();
      // the folder is created in the background: look again shortly after
      if (on) setTimeout(() => { if (info?.mail.aktiv) load(); }, 2500);
    } catch (e) { fail(e); } finally { busy = false; }
  }

  async function createFolder() {
    busy = true;
    try {
      const s = await api.post(`/projects/${projectId}/mail/folder`, {});
      if (s.status === 'ok') toast(t('pmail.folder_ok', { folder: s.ordner }));
      else fail(new Error(s.fehler || t('pmail.folder_failed')));
      await load();
    } catch (e) { fail(e); } finally { busy = false; }
  }

  async function read(m) {
    if (open?.uid === m.uid) { open = null; return; }
    reading = true;
    try { open = await api.get(`/projects/${projectId}/mails/${m.uid}`); } catch (e) { fail(e); } finally { reading = false; }
  }

  async function download(a) {
    try {
      const res = await api.raw(`/projects/${projectId}/mails/${open.uid}/attachments/${a.nr}`);
      const blob = await res.blob();
      const link = document.createElement('a');
      link.href = URL.createObjectURL(blob);
      link.download = a.name;
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 10000);
    } catch (e) { fail(e); }
  }

  const size = (n) => (n >= 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} kB`);
  const kind = (m) => (m.art ? t(`pmail.kind.${m.art}`) + (m.beleg ? ` · ${t(`pmail.doc.${m.beleg}`)}` : '') : '');
  const status = $derived(info?.mail.status);
</script>

{#if error}
  <p class="empty">{error}</p>
{:else if !info}
  <p class="empty">{t('common.loading')}</p>
{:else if !info.verfuegbar}
  <p class="empty">{t('pmail.unavailable')}</p>
{:else}
  <section class="panel head">
    <label class="row switch">
      <input type="checkbox" checked={info.mail.aktiv} disabled={!writable || busy} onchange={(e) => toggle(e.currentTarget.checked)} />
      <strong>{t('pmail.switch')}</strong>
    </label>
    <span class="muted small grow">{info.mail.aktiv ? t('pmail.switch_on_hint') : t('pmail.switch_off_hint')}</span>
    {#if info.mail.aktiv}
      <button class="btn" onclick={createFolder} disabled={busy || !writable}>{status === 'fehler' ? t('pmail.retry') : t('pmail.create_folder')}</button>
      <button class="btn" onclick={load} disabled={loading}>{t('pmail.refresh')}</button>
    {/if}
  </section>

  {#if info.mail.aktiv}
    <p class="small state">
      {#if status === 'ok'}
        {t('pmail.folder')}: <span class="mono">{info.mail.ordner}</span>{#if info.mail.konto} · {t('pmail.account')} <span class="mono">{info.mail.konto}</span>{/if}
      {:else if status === 'fehler'}
        <span class="warn">{t('pmail.folder_error')}: {info.mail.fehler}</span>
      {:else if status === 'kein_konto' || info.hinweis}
        <span class="warn">{info.mail.fehler ?? info.hinweis}</span>
      {:else}
        <span class="muted">{t('pmail.folder_pending')}</span>
      {/if}
    </p>
  {/if}

  {#if info.mail.aktiv}
    {#if loading && !listing}
      <p class="empty">{t('common.loading')}</p>
    {:else if listing?.hinweis}
      <p class="empty">{listing.hinweis}</p>
    {:else if listing && !listing.mails.length}
      <p class="empty">{t('pmail.none')}</p>
    {:else if listing}
      <table class="data">
        <thead><tr><th>{t('common.date')}</th><th>{t('pmail.from')}</th><th>{t('pmail.subject')}</th><th>{t('pmail.attachments')}</th><th></th></tr></thead>
        <tbody>
          {#each listing.mails as m (m.uid)}
            <tr class:on={open?.uid === m.uid} onclick={() => read(m)}>
              <td class="mono small nowrap">{dateTime(m.datum)}</td>
              <td>{m.von ?? ''}</td>
              <td>{m.betreff ?? t('pmail.no_subject')}</td>
              <td class="small">{#if m.anhaenge.length}📎 {m.anhaenge.join(', ')}{/if}</td>
              <td class="small muted nowrap">{kind(m)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      {#if listing.weitere}<p class="small muted">{t('pmail.more')}</p>{/if}
    {/if}

    {#if reading}<p class="empty">{t('common.loading')}</p>{/if}
    {#if open}
      <article class="panel mail">
        <dl>
          <dt>{t('pmail.from')}</dt><dd>{open.von ?? ''}</dd>
          {#if open.an}<dt>{t('pmail.to')}</dt><dd>{open.an}</dd>{/if}
          {#if open.cc}<dt>{t('pmail.cc')}</dt><dd>{open.cc}</dd>{/if}
          <dt>{t('common.date')}</dt><dd>{dateTime(open.datum)}</dd>
          <dt>{t('pmail.subject')}</dt><dd><strong>{open.betreff ?? t('pmail.no_subject')}</strong></dd>
        </dl>
        {#if open.aus_html}<p class="small muted">{t('pmail.from_html')}</p>{/if}
        <!-- plain text only: never HTML, never remote content -->
        <pre class="text">{open.text}</pre>
        {#if open.gekuerzt}<p class="small muted">{t('pmail.truncated')}</p>{/if}
        {#if open.anhaenge.length}
          <h3>{t('pmail.attachments')}</h3>
          <ul class="att">
            {#each open.anhaenge as a (a.nr)}
              <li><button class="btn small" onclick={() => download(a)}>⬇ {a.name}</button> <span class="muted small">{a.typ} · {size(a.groesse)}</span></li>
            {/each}
          </ul>
        {/if}
      </article>
    {/if}
  {/if}
{/if}

<style>
  .head { display: flex; flex-wrap: wrap; align-items: center; gap: var(--s3); }
  .switch { gap: var(--s2); }
  .state { margin: var(--s2) 0; }
  .warn { color: var(--warn, #b45309); }
  tbody tr { cursor: pointer; }
  tbody tr.on { background: var(--silk); }
  .nowrap { white-space: nowrap; }
  .mail dl { display: grid; grid-template-columns: max-content 1fr; gap: var(--s1) var(--s3); margin: 0 0 var(--s3); }
  .mail dt { color: var(--ink-2); }
  .mail dd { margin: 0; overflow-wrap: anywhere; }
  .text { white-space: pre-wrap; overflow-wrap: anywhere; font-family: inherit; background: var(--paper, transparent); max-height: 60vh; overflow: auto; }
  .att { list-style: none; padding: 0; display: grid; gap: var(--s1); }
</style>
