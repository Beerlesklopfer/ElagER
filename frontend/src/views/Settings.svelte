<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { t, languages } from '../lib/i18n.svelte.js';
  import { leaveGuard } from '../lib/confirm.svelte.js';
  import { session, saveSession } from '../lib/session.svelte.js';
  import { dialogSkipped, setDialogSkipped } from '../lib/kicadlink.js';
  import { app } from '../lib/app.svelte.js';
  import { remote } from '../lib/remote.svelte.js';
  import AuditTable from '../components/AuditTable.svelte';
  import IniEditor from '../components/IniEditor.svelte';
  import LabelSettings from '../components/LabelSettings.svelte';
  import BoxKindSettings from '../components/BoxKindSettings.svelte';
  import DatasheetImport from '../components/DatasheetImport.svelte';
  import KicadHttpLib from '../components/KicadHttpLib.svelte';
  import AiSettings from '../components/AiSettings.svelte';
  import AiInterface from './AiInterface.svelte';
  import UserSettings from '../components/UserSettings.svelte';
  import CompanySettings from '../components/CompanySettings.svelte';
  import ChartSettings from '../components/ChartSettings.svelte';
  import MailSettings from '../components/MailSettings.svelte';
  import ProfileSettings from '../components/ProfileSettings.svelte';
  import ShopSettings from '../components/ShopSettings.svelte';
  import { auth, can, loggedIn, loginName, logout, changePassword } from '../lib/auth.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import Modal from '../components/Modal.svelte';
  import { api } from '../lib/api.js';
  import { untrack } from 'svelte';
  import { setLeaveGuard, route, replaceHash } from '../lib/router.svelte.js';
  $effect(() => { session.user; session.lang; session.token; session.ini; session.exe; session.remote; saveSession(); });
  // "In KiCad öffnen": the dialog switched off in this browser ("Nicht wieder anzeigen")
  let kicadSkipped = $state(dialogSkipped());
  function showKicadDialog() {
    setDialogSkipped(false);
    kicadSkipped = false;
    toast(t('settings.kicad_dialog_on'));
  }

  // "Benutzer" only where the server would allow it (right benutzer, this computer, the token)
  const tabs = $derived(['general', ...(app.info?.elager_ddl_version >= 24 ? ['company'] : []), ...(app.info?.elager_ddl_version >= 48 && (!loggedIn() || can('einstellungen')) ? ['accounts'] : []), ...(app.info?.elager_ddl_version >= 29 && (!loggedIn() || can('einstellungen')) ? ['mail'] : []), 'labels', 'boxes', 'ai', ...(!loggedIn() || can('einstellungen') ? ['shops'] : []), 'elager', 'elela', ...(app.info?.elager_ddl_version >= 14 && can('benutzer') ? ['users'] : [])]);
  const allTabs = ['general', 'company', 'accounts', 'mail', 'labels', 'boxes', 'ai', 'shops', 'elager', 'elela', 'users'];
  // tab "KI": the AI chat's servers (ElageR.ini) and the AI interface (MCP)
  const aiParts = ['chat', 'mcp'];
  const iniTab = (k) => k === 'elager' || k === 'elela' || k === 'ai';
  // #/settings?tab=ai&part=chat opens a tab directly (link in the camera window, old #/ai)
  const wanted = () => (route.view === 'ai' ? { tab: 'ai', part: 'mcp' } : route.query ?? {});
  let tab = $state(allTabs.includes(wanted().tab) ? wanted().tab : 'general');
  let part = $state(aiParts.includes(wanted().part) ? wanted().part : 'chat');
  let dirty = $state(0);
  // unsaved changes: ask in the app's own dialog before switching
  let leaveOpen = $state(false);
  let pendingTab = $state(null);
  function switchTab(k, p = null) {
    if (k === tab && (!p || p === part)) return;
    if (dirty) { pendingTab = { k, p }; leaveOpen = true; return; }
    doSwitch(k, p);
  }
  function confirmLeave() {
    leaveOpen = false;
    const x = pendingTab;
    pendingTab = null;
    if (x) doSwitch(x.k, x.p);
  }
  // staying: the address shows the current tab again (a link may have changed it)
  function cancelLeave() {
    leaveOpen = false;
    pendingTab = null;
    replaceHash(tab === 'ai' ? `#/settings?tab=ai&part=${part}` : `#/settings?tab=${tab}`);
  }
  function doSwitch(k, p) {
    dirty = 0;
    tab = k;
    if (p) part = p;
    replaceHash(tab === 'ai' ? `#/settings?tab=ai&part=${part}` : `#/settings?tab=${tab}`);
  }
  $effect(() => {
    const w = wanted();
    untrack(() => { if (allTabs.includes(w.tab)) switchTab(w.tab, aiParts.includes(w.part) ? w.part : null); });
  });
  // closing or reloading the page, or going to another page of ElagER, with
  // unsaved settings asks first
  $effect(() => {
    if (!dirty) return;
    const h = (e) => { e.preventDefault(); e.returnValue = ''; };
    window.addEventListener('beforeunload', h);
    // another tab of the settings: switchTab asks in its own dialog, not twice
    const ask = leaveGuard(t('settings.leave_q'));
    const unguard = setLeaveGuard((retry) => /^#\/?(settings|ai)(?=[/?]|$)/.test(location.hash) || ask(retry));
    return () => { window.removeEventListener('beforeunload', h); unguard(); };
  });
  // the own password (logged in)
  let pwOpen = $state(false);
  let pwOld = $state('');
  let pwNew = $state('');
  async function saveOwnPassword(e) {
    e.preventDefault();
    try {
      await changePassword(pwOld, pwNew);
      pwOpen = false;
      toast(t('auth.password_changed'));
    } catch (err) { fail(err); }
    pwOld = '';
    pwNew = '';
  }
  let files = $state(null);
  let error = $state('');
  async function load() {
    error = '';
    try { files = await api.get('/settings'); } catch (e) { error = e.message; }
  }
  $effect(() => { if (iniTab(tab) && !files) load(); });
  // the AI servers are part of the ElageR.ini: show what the other tab saved
  let lastTab = 'general';
  $effect(() => { const k = tab; untrack(() => { if (iniTab(k) && iniTab(lastTab) && k !== lastTab && files) load(); lastTab = k; }); });
</script>

<div class="page">
  <h1>{t('settings.title')}</h1>
  <div class="tabs" role="tablist">
    {#each tabs as k}
      <button role="tab" aria-selected={tab === k} class:on={tab === k} onclick={() => switchTab(k)}>{t(`settings.tab.${k}`)}</button>
    {/each}
  </div>

  {#if tab === 'users'}
    <UserSettings />
  {:else if tab === 'company'}
    <CompanySettings bind:dirty />
  {:else if tab === 'accounts'}
    <ChartSettings />
  {:else if tab === 'mail'}
    <MailSettings />
  {:else if tab === 'labels'}
    <LabelSettings />
  {:else if tab === 'boxes'}
    <BoxKindSettings />
  {:else if tab === 'shops'}
    <ShopSettings shop="digikey" onini={() => switchTab('elager')} />
    <ShopSettings shop="mouser" onini={() => switchTab('elager')} />
  {:else if tab === 'ai'}
    <div class="seg" role="tablist" aria-label={t('settings.tab.ai')}>
      {#each aiParts as p}
        <button role="tab" aria-selected={part === p} class:on={part === p} onclick={() => switchTab('ai', p)}>{t(`settings.ai.${p}`)}</button>
      {/each}
    </div>
    {#if part === 'mcp'}<AiInterface embedded />
    {:else if error}<p class="empty">{error}</p>
    {:else if !files}<p class="empty">{t('common.loading')}</p>
    {:else}<AiSettings file={files.elager} bind:dirty onsaved={load} />{/if}
  {:else if iniTab(tab)}
    {#if error}<p class="empty">{error}</p>
    {:else if !files}<p class="empty">{t('common.loading')}</p>
    {:else}{#key tab}<IniEditor file={files[tab]} maps={files.path_maps ?? []} bind:dirty onsaved={load} />{/key}{/if}
  {:else}
  <section class="panel form">
    {#if loggedIn()}
      <!-- logged in: the user is the login, not a free name -->
      <div class="field">{t('settings.user')}
        <div class="who"><b>{loginName()}</b> <span class="chip">{auth.me.user.rolle ?? '–'}</span>
          <button class="btn small" type="button" onclick={() => (pwOpen = true)}>{t('auth.change_password')}</button>
          <button class="btn small" type="button" onclick={logout}>{t('auth.logout')}</button></div>
        <span class="hint">{t('auth.user_hint')}</span>
      </div>
    {:else}
      <label class="field">{t('settings.user')}
        <input type="text" bind:value={session.user} />
        <span class="hint">{t('settings.user_hint')}</span>
      </label>
    {/if}
    <label class="field">{t('settings.language')}
      <select bind:value={session.lang}>
        {#each languages as l}<option value={l.code}>{l.name}</option>{/each}
      </select>
    </label>
    <label class="field">{t('settings.token')}
      <input type="text" bind:value={session.token} autocomplete="off" />
      <span class="hint">{t('settings.token_hint')}</span>
    </label>
    <label class="field check">
      <span><input type="checkbox" bind:checked={session.remote} /> {t('remote.allow')}</span>
      <span class="hint">{remote.error ? remote.error : remote.connected ? t('remote.connected_hint') : t('remote.allow_hint')}</span>
    </label>
    {#if kicadSkipped || app.info?.local === false}
      <div class="field">{t('settings.kicad_dialog')}
        <div class="who">{t(kicadSkipped ? 'settings.kicad_dialog_hidden' : 'settings.kicad_dialog_shown')}
          {#if kicadSkipped}<button class="btn small" type="button" onclick={showKicadDialog}>{t('settings.kicad_dialog_show')}</button>{/if}</div>
        <span class="hint">{t('settings.kicad_dialog_hint')}</span>
      </div>
    {/if}
    <label class="field">{t('settings.ini')}
      <input type="text" class="mono" bind:value={session.ini} placeholder={app.info?.ini_path ?? '/path/to/EleLa.ini'} spellcheck="false" />
      <span class="hint">{t('settings.ini_hint')}</span>
    </label>
    <label class="field">{t('settings.exe')}
      <input type="text" class="mono" bind:value={session.exe} placeholder={app.info?.exe_path ?? 'elager'} spellcheck="false" />
      <span class="hint">{t('settings.exe_hint')}</span>
    </label>
  </section>

  <!-- the own contact data and mailbox (v45, logged in only) -->
  {#if loggedIn() && app.info?.elager_ddl_version >= 45}<ProfileSettings />{/if}

  {#if app.info}
    <section class="panel">
      <h2>{t('settings.database')}</h2>
      <dl>
        <dt>{t('settings.database')}</dt><dd class="mono">{app.info.db} <span class="chip">{app.info.backend_name}</span>{#if app.info.readonly} <span class="chip warn">{t('common.readonly')}</span>{/if}</dd>
        <dt>{t('settings.elela_version')}</dt><dd class="mono">{app.info.elela_db_version ?? '?'}</dd>
        <dt>{t('settings.extension')}</dt><dd>{app.info.elager_ddl_version ? `v${app.info.elager_ddl_version}` : t('settings.not_installed')}</dd>
        <dt>ElagER</dt><dd class="mono">{app.info.version}{#if app.info.build?.git_hash} · {app.info.build.git_hash}{#if app.info.build.git_dirty} <span class="chip warn">{t('settings.build_dirty')}</span>{/if}{#if app.info.build.git_branch} <span class="chip">{app.info.build.git_branch}</span>{/if}{/if}</dd>
        {#if app.info.build?.build_time}<dt>{t('settings.build_time')}</dt><dd class="mono">{app.info.build.build_time}</dd>{/if}
      </dl>
      <p class="hint">{t('settings.independent')}</p>
    </section>
    <KicadHttpLib />
    {#if app.info.elager_ddl_version >= 11}
      <DatasheetImport />
    {/if}
    {#if app.info.elager_ddl_version}
      <section class="panel">
        <h2>{t('settings.changelog')}</h2>
        <AuditTable limit={100} />
      </section>
    {/if}
  {/if}
  {/if}
</div>

<Modal bind:open={pwOpen} title={t('auth.change_password')} width={420} name="own-password">
  <form id="own-password-form" class="pwform" onsubmit={saveOwnPassword}>
    <label class="field">{t('auth.old_password')}<input type="password" bind:value={pwOld} required autocomplete="current-password" /></label>
    <label class="field">{t('users.new_password')}<input type="password" bind:value={pwNew} required minlength="8" autocomplete="new-password" />
      <span class="hint">{t('users.password_hint')}</span></label>
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (pwOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="own-password-form">{t('common.save')}</button>
  {/snippet}
</Modal>

<Modal bind:open={leaveOpen} title={t('settings.leave_title')} width={440} name="settings-leave">
  <p>{t('ini.leave')}</p>
  {#snippet actions()}
    <button class="btn" type="button" onclick={cancelLeave}>{t('common.cancel')}</button>
    <button class="btn danger" type="button" onclick={confirmLeave}>{t('ini.discard')}</button>
  {/snippet}
</Modal>

<style>
  .page { padding: var(--s5); display: grid; gap: var(--s4); max-width: 1100px; align-content: start; }
  .tabs { display: flex; flex-wrap: wrap; gap: 2px; border-bottom: 1px solid var(--line-2); }
  .tabs button { border: 0; background: none; padding: var(--s2) var(--s3); cursor: pointer; color: var(--ink-2); border-bottom: 3px solid transparent; margin-bottom: -1px; white-space: nowrap; font: inherit; }
  .tabs button.on { color: var(--ink); font-weight: 700; border-bottom-color: var(--copper); }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; justify-self: start; flex-wrap: wrap; }
  .seg button { border: 0; background: var(--silk); padding: 6px 12px; cursor: pointer; color: var(--ink-2); font: inherit; }
  .seg button + button { border-left: 1px solid var(--line-2); }
  .seg button.on { background: var(--mask); color: #fff; }
  section { padding: var(--s4); display: grid; gap: var(--s3); overflow: auto; }
  .form { max-width: 520px; }
  .who { display: flex; align-items: center; gap: var(--s2); flex-wrap: wrap; }
  .pwform { display: grid; gap: var(--s3); }
  .hint { color: var(--ink-3); font-size: 0.82rem; }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: var(--s2) var(--s4); margin: 0; }
  dt { color: var(--ink-2); }
  dd { margin: 0; word-break: break-all; }
</style>
