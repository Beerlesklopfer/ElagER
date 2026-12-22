<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { route, go, replaceHash } from './lib/router.svelte.js';
  import { t } from './lib/i18n.svelte.js';
  import { session, saveSession } from './lib/session.svelte.js';
  import { toasts } from './lib/toast.svelte.js';
  import { api } from './lib/api.js';
  import { app } from './lib/app.svelte.js';
  import GlobalSearch from './components/GlobalSearch.svelte';
  import PartPopup from './components/PartPopup.svelte';
  import { partPopup, closePart } from './lib/partpopup.svelte.js';
  import { untrack } from 'svelte';
  import { remote, startRemote, stopRemote, report } from './lib/remote.svelte.js';
  import { camera, onCameraChange, resumeCameras, stopCameras, releasePictures } from './lib/camera.svelte.js';
  import CameraDialog from './components/CameraDialog.svelte';
  import ClaudeCost from './components/ClaudeCost.svelte';
  import ConfirmHost from './components/ConfirmHost.svelte';
  import Login from './components/Login.svelte';
  import { auth, can, loadMe, loggedIn, loginName, logout } from './lib/auth.svelte.js';
  let cameraOpen = $state(false);
  const camOn = $derived(remote.connected && camera.live.length > 0);
  // the AI interface (MCP) moved into the settings (tab "KI"): old links #/ai lead there
  $effect(() => {
    if (route.view !== 'ai') return;
    untrack(() => {
      replaceHash('#/settings?tab=ai&part=mcp');
      Object.assign(route, { view: 'settings', id: null, sub: null, query: { tab: 'ai', part: 'mcp' } });
    });
  });
  // moving to another page closes a part opened over the old one
  $effect(() => { route.view; route.id; untrack(() => (partPopup.id = null)); });
  import Overview from './views/Overview.svelte';
  import Parts from './views/Parts.svelte';
  import Storage from './views/Storage.svelte';
  import Inventory from './views/Inventory.svelte';
  import Orders from './views/Orders.svelte';
  import Projects from './views/Projects.svelte';
  import Sales from './views/Sales.svelte';
  import Directory from './views/Directory.svelte';
  import Categories from './views/Categories.svelte';
  import Settings from './views/Settings.svelte';
  import Mail from './views/Mail.svelte';
  import AddressDialog from './components/AddressDialog.svelte';
  import { newAddress, settleAddress } from './lib/addressDialog.svelte.js';

  // "New address" shortcut of the pickers: closing without saving settles with null.
  $effect(() => {
    if (!newAddress.open && newAddress.resolve) settleAddress(null);
  });

  const nav = [
    { view: 'overview', icon: 'M3 3h7v7H3zM14 3h7v4h-7zM14 10h7v11h-7zM3 13h7v8H3z' },
    { view: 'parts', icon: 'M2 12h5M17 12h5M7 8h10v8H7zM10 8v8M13.5 8v8' },
    { view: 'storage', icon: 'M3 4h18v16H3zM3 9.3h18M3 14.6h18M10 4v16' },
    { view: 'orders', icon: 'M3 5h2l2.5 10h11L21 8H7M9 20a1 1 0 1 0 0-.01M18 20a1 1 0 1 0 0-.01' },
    { view: 'projects', icon: 'M4 4h16v16H4zM8 8h3v3H8zM14 13h2v3h-2zM11 9.5h5M9.5 11v3.5h4.5' },
    // invoices: customer data and amounts, only with the right einstellungen (as the API)
    { view: 'sales', icon: 'M6 3h9l4 4v14H6zM15 3v4h4M9 11h7M9 15h7M9 19h4', right: 'einstellungen' },
    // the mail app: all accounts with IMAP, only with the right mail (as the API)
    { view: 'mail', icon: 'M3 5h18v14H3zM3 6l9 7 9-7', right: 'mail' },
    { view: 'addresses', icon: 'M4 20c0-4 4-6 8-6s8 2 8 6M12 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z' },
    { view: 'categories', icon: 'M4 4h6v5H4zM14 4h6v5h-6zM14 15h6v5h-6zM7 9v8.5h7M7 12.5h3.5V9' },
    { view: 'packages', icon: 'M6 6h12v12H6zM2 9h4M2 15h4M18 9h4M18 15h4M9 2v4M15 2v4M9 18v4M15 18v4' },
    { view: 'knowledge', icon: 'M5 4h11l3 3v13H5zM8 10h8M8 14h8M8 18h5' },
  ];

  $effect(() => {
    document.documentElement.lang = session.lang;
  });

  // who this browser is (login, token, this computer); a token typed in later counts at once
  $effect(() => { session.token; untrack(() => loadMe()); });
  // the login page as long as the server wants a login and no token is typed in
  const showLogin = $derived(auth.needLogin && !session.token);

  // AI remote control: (re)connect when allowed or the token changes; report page changes
  $effect(() => {
    session.remote; session.token; session.user;
    if (showLogin) return;
    // typing a token: connect once it rests, not with every keystroke
    const t = setTimeout(() => untrack(() => {
      stopRemote();
      // pictures frozen for one user are not for the next one's AI
      releasePictures();
      // the cameras are shared only with the remote control on
      // without it the tab still hears what changed (live refresh), nothing more
      startRemote(!session.remote);
      if (session.remote) resumeCameras(); else stopCameras();
    }), 600);
    return () => clearTimeout(t);
  });
  $effect(() => { route.view; route.id; route.sub; untrack(() => setTimeout(report, 50)); });
  onCameraChange(report);
  $effect(() => {
    const f = () => report();
    document.addEventListener('visibilitychange', f);
    window.addEventListener('focus', f);
    window.addEventListener('blur', f);
    return () => {
      document.removeEventListener('visibilitychange', f);
      window.removeEventListener('focus', f);
      window.removeEventListener('blur', f);
    };
  });

  // The build this page was loaded with. After an update the server runs a new build
  // while a tab left open still runs the old GUI (it may print labels the old way):
  // checked when the tab comes back into view and every few minutes, a bar asks to reload.
  const buildOf = (i) => (i?.build ? `${i.build.git_hash ?? ''}|${i.build.build_time ?? ''}|${i.build.version ?? ''}` : null);
  let loadedBuild = null;
  let updated = $state(false);
  function checkBuild() {
    if (updated || loadedBuild === null || document.visibilityState === 'hidden') return;
    api.get('/info').then((i) => { const b = buildOf(i); if (b && b !== loadedBuild) updated = true; }).catch(() => {});
  }
  $effect(() => {
    const timer = setInterval(checkBuild, 5 * 60 * 1000);
    document.addEventListener('visibilitychange', checkBuild);
    return () => { clearInterval(timer); document.removeEventListener('visibilitychange', checkBuild); };
  });

  // The server answers the network without asking who calls (no token, no users):
  // a warning bar until it is hidden for this browser session.
  const OPEN_HIDDEN = 'elager.openNetworkHidden';
  let openHidden = $state((() => { try { return sessionStorage.getItem(OPEN_HIDDEN) === '1'; } catch { return false; } })());
  const openWarn = $derived(!!app.info?.open_network && !openHidden);
  function hideOpenWarn() {
    openHidden = true;
    try { sessionStorage.setItem(OPEN_HIDDEN, '1'); } catch { /* storage blocked: hidden until reload */ }
  }

  // Load server info once (DB, read-only flag, default user). If the server cannot be
  // reached right then, it is asked again later (5 s, doubling up to 5 min): else the tab
  // would never learn its build and the reload prompt above could not work.
  let infoTimer = null;
  function loadInfo(delay = 5000) {
    api.get('/info').then((i) => {
      app.info = i;
      loadedBuild = buildOf(i);
      if (!session.user) {
        session.user = i.default_user;
        saveSession();
      }
    }).catch(() => { infoTimer = setTimeout(() => loadInfo(Math.min(delay * 2, 5 * 60 * 1000)), delay); });
  }
  $effect(() => {
    untrack(() => loadInfo());
    return () => clearTimeout(infoTimer);
  });
</script>

{#if showLogin}
<Login />
{:else if auth.checked}
<div class="shell">
  <nav class="rail" aria-label="Main">
    <a class="brand" href="#/overview" aria-label="ElagER">
      <!-- logo "ER als Leiterbahn" (assets/logo/elager-glyph.svg): traces with copper vias;
           inline style, the rail's icon rule would restyle the paths -->
      <svg viewBox="8 8 50 48" width="32" height="32" aria-hidden="true">
        <path d="M29 14 H13 V50 H29 M13 32 H25" style="fill:none;stroke:var(--silk);stroke-width:4;stroke-linecap:round;stroke-linejoin:round" />
        <path d="M37 50 V14 H45 A9 9 0 0 1 45 32 H37 M45 32 L53 50" style="fill:none;stroke:var(--silk);stroke-width:4;stroke-linecap:round;stroke-linejoin:round" />
        {#each [[29, 14], [29, 50], [25, 32], [53, 50]] as [cx, cy]}
          <circle {cx} {cy} r="4.2" fill="var(--copper)" />
          <circle {cx} {cy} r="1.7" fill="var(--mask)" />
        {/each}
      </svg>
      <span class="brand-text">ElagER</span>
    </a>
    <ul>
      {#each nav.filter((n) => !n.right || can(n.right)) as n}
        <li>
          <a href={`#/${n.view}`} class:active={route.view === n.view} aria-current={route.view === n.view ? 'page' : undefined}>
            <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true"><path d={n.icon} /></svg>
            <span>{t(`nav.${n.view}`)}</span>
          </a>
        </li>
      {/each}
    </ul>
    <ul class="bottom">
      <li>
        <a href="#/settings" class:active={route.view === 'settings'}>
          <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true"><path d="M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19 12l2-1-1-3-2 .3-1.3-1.3L17 5l-3-1-1 2h-2L10 4 7 5l.3 2L6 8.3 4 8 3 11l2 1v0l-2 1 1 3 2-.3L7.3 17 7 19l3 1 1-2h2l1 2 3-1-.3-2 1.3-1.3 2 .3 1-3z" /></svg>
          <span>{t('nav.settings')}</span>
        </a>
      </li>
    </ul>
  </nav>

  <div class="main" class:warned={openWarn}>
    <header class="top">
      <GlobalSearch />
      <div class="who">
        <!-- what ElagER spent on Claude today and this month (only with a Claude server) -->
        <ClaudeCost />
        {#if app.info?.readonly}<span class="chip warn">{t('common.readonly')}</span>{/if}
        {#if remote.connected}<span class="chip" class:copper={remote.active} title={t('remote.chip_hint')}>{remote.active ? t('remote.chip_active') : t('remote.chip')}</span>{/if}
        {#if loggedIn()}
          <button class="btn quiet small" onclick={() => go('settings')} title={t('auth.logged_in_as', { name: loginName(), role: auth.me.user.rolle ?? '–' })}>{loginName()}</button>
          <button class="btn quiet small" onclick={logout}>{t('auth.logout')}</button>
        {:else}
          <button class="btn quiet small" onclick={() => go('settings')} title={t('settings.user')}>{session.user || '—'}</button>
        {/if}
      </div>
      <button class="btn quiet small cam" class:copper={remote.camera} onclick={() => (cameraOpen = true)} aria-haspopup="dialog"
        title={remote.camera ? t('camera.chip_active') : camOn ? t('camera.chip_hint') : t('camera.title')}
        aria-label={t('camera.title') + (remote.camera ? ` – ${t('camera.chip_active')}` : camOn ? ` – ${t('camera.chip')}` : '')}>
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 8h3l2-3h8l2 3h3v11H3z" /><circle cx="12" cy="13" r="3.5" /></svg>
        {#if camOn}<span class="dot" aria-hidden="true"></span>{/if}
      </button>
    </header>
    {#if openWarn}
      <div class="openbar" role="alert">
        <span>{t('app.open_network')}</span>
        <button class="btn small quiet" onclick={hideOpenWarn}>{t('app.open_network_hide')}</button>
      </div>
    {/if}
    <main class="view">
      <!-- data-view: which branch shows (the browser tests tell a view from the fallback) -->
      {#if route.view === 'overview'}<span hidden data-view="overview"></span><Overview />
      {:else if route.view === 'parts'}<span hidden data-view="parts"></span><Parts />
      {:else if route.view === 'storage'}<span hidden data-view="storage"></span><Storage />
      {:else if route.view === 'inventory'}<span hidden data-view="inventory"></span><Inventory />
      {:else if route.view === 'orders'}<span hidden data-view="orders"></span><Orders />
      {:else if route.view === 'projects'}<span hidden data-view="projects"></span><Projects />
      {:else if route.view === 'sales' && can('einstellungen')}<span hidden data-view="sales"></span><Sales />
      {:else if route.view === 'mail' && can('mail')}<span hidden data-view="mail"></span><Mail />
      {:else if route.view === 'categories'}<span hidden data-view="categories"></span><Categories />
      {:else if route.view === 'addresses' || route.view === 'packages' || route.view === 'knowledge'}<span hidden data-view={route.view}></span><Directory kind={route.view} />
      {:else if route.view === 'settings' || route.view === 'ai'}<span hidden data-view="settings"></span><Settings />
      {:else}<span hidden data-view="fallback"></span><Overview />{/if}
    </main>
  </div>
</div>

<!-- a part opened from a link on another page (in Parts the address drives its own popup) -->
<PartPopup id={route.view === 'parts' ? null : partPopup.id} trail={partPopup.trail} onclose={closePart} onchange={() => partPopup.onchange?.()} />
<AddressDialog bind:open={newAddress.open} defaults={newAddress.defaults} lockRoles onsaved={settleAddress} />
<CameraDialog bind:open={cameraOpen} />
<!-- the app's own yes/no and text questions (lib/confirm.svelte.js); last, so it opens on top -->
<ConfirmHost />
{/if}

{#if updated}
  <div class="updbar" role="alert">
    <span>{t('app.updated')}</span>
    <button class="btn small primary" onclick={() => location.reload()}>{t('app.reload')}</button>
  </div>
{/if}

<div class="toasts" role="status" aria-live="polite">
  {#each toasts as m (m.id)}
    <div class="toast" class:error={m.kind === 'error'}>{m.text}</div>
  {/each}
</div>

<style>
  .updbar { position: fixed; top: 8px; left: 50%; transform: translateX(-50%); z-index: 2000; display: flex; gap: var(--s3); align-items: center;
    background: var(--copper); color: #fff; padding: 6px var(--s3); border-radius: 6px; box-shadow: 0 2px 10px rgba(0,0,0,.3); font-size: 0.9rem; }
  .shell { display: grid; grid-template-columns: 208px 1fr; height: 100%; }
  .rail {
    background: var(--mask); color: var(--mask-ink);
    display: flex; flex-direction: column; padding: var(--s3) var(--s2);
    /* faint copper traces, like routed tracks on a board */
    background-image:
      linear-gradient(90deg, transparent 22px, rgba(184,105,46,.18) 22px, rgba(184,105,46,.18) 24px, transparent 24px);
  }
  .brand { display: flex; align-items: center; gap: var(--s2); padding: var(--s2) var(--s3) var(--s4); color: #fff; text-decoration: none; }
  .brand-text { font-weight: 700; font-size: 1.25rem; letter-spacing: 0.01em; }
  ul { list-style: none; margin: 0; padding: 0; display: grid; gap: 2px; }
  ul.bottom { margin-top: auto; }
  .rail a:not(.brand) {
    display: flex; align-items: center; gap: var(--s3);
    padding: 8px var(--s3); border-radius: var(--r-s);
    color: var(--mask-ink); text-decoration: none;
  }
  .rail a:not(.brand):hover { background: var(--mask-2); color: #fff; }
  .rail a.active { background: var(--silk); color: var(--mask); font-weight: 700; }
  .rail svg path { fill: none; stroke: currentColor; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }
  .main { display: grid; grid-template-rows: auto 1fr; min-width: 0; min-height: 0; }
  .main.warned { grid-template-rows: auto auto 1fr; }
  .openbar { display: flex; align-items: center; justify-content: space-between; gap: var(--s3); padding: var(--s2) var(--s5);
    background: #fff4e5; color: var(--ink); border-bottom: 2px solid var(--copper); font-size: 0.9rem; }
  .top { display: flex; align-items: center; gap: var(--s4); padding: var(--s3) var(--s5); background: var(--silk); border-bottom: 1px solid var(--line); }
  .who { display: flex; align-items: center; gap: var(--s2); }
  /* camera button: a dot while the AI may look, copper while it takes a picture */
  .btn.cam { position: relative; display: inline-flex; align-items: center; padding: 4px 6px; margin-left: auto; }
  .cam .dot { position: absolute; top: 2px; right: 2px; width: 7px; height: 7px; border-radius: 50%; background: var(--green); }
  .cam.copper { color: var(--copper); }
  .cam.copper .dot { background: var(--copper); }
  .view { min-height: 0; overflow: auto; }
  .toasts { position: fixed; bottom: var(--s5); left: 50%; transform: translateX(-50%); display: grid; gap: var(--s2); z-index: 50; }
  .toast { background: var(--ink); color: #fff; padding: var(--s3) var(--s4); border-radius: var(--r-m); max-width: 560px; border-left: 4px solid var(--copper); }
  .toast.error { border-left-color: #ff8a7a; }

  @media (max-width: 820px) {
    .shell { grid-template-columns: 1fr; grid-template-rows: auto 1fr; }
    .rail { flex-direction: row; overflow-x: auto; padding: var(--s2); background-image: none; }
    .rail ul { display: flex; }
    .rail ul.bottom { margin: 0; }
    .rail a span { display: none; }
    .brand-text { display: none; }
    .brand { padding: var(--s2); }
  }
</style>
