<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Einstellungen → Händler: status of one shop's access (DigiKey or Mouser:
  // set up, DigiKey's token, calls of the day, last refresh), connection test
  // and refresh of all its offers. The keys themselves are edited in the tab
  // ElageR.ini ([DigiKey], [Mouser]); secrets and keys never come to the browser.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty, dateTime } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { loadShops } from '../lib/shops.svelte.js';
  import { replaceHash } from '../lib/router.svelte.js';
  import { can, loggedIn } from '../lib/auth.svelte.js';

  let { shop = 'digikey', onini = null } = $props();
  const NAMES = { digikey: 'DigiKey', mouser: 'Mouser' };
  const name = $derived(NAMES[shop] ?? shop);
  const path = $derived(`/shops/${encodeURIComponent(shop)}`);
  let st = $state(null);
  let error = $state('');
  let busy = $state(false);
  async function load() {
    error = '';
    try { st = await api.get(`${path}/status`); } catch (e) { error = e.message; }
  }
  $effect(() => { load(); });
  async function test() {
    busy = true;
    try {
      const r = await api.post(`${path}/test`);
      toast(shop === 'mouser' ? t('shops.test_ok_mouser', { cur: r.currency || '?' }) : t('shops.test_ok', { s: r.token_valid_s }));
    } catch (e) { fail(e); }
    busy = false;
    load();
    loadShops(true);
  }
  async function refreshAll() {
    busy = true;
    try {
      const r = await api.post(`${path}/refresh`, {});
      toast(t('shops.refreshed', { checked: r.checked, updated: r.updated, failed: r.failed.length }));
    } catch (e) { fail(e); }
    busy = false;
    load();
  }
  const u = $derived(st?.usage ?? {});
</script>

<section class="panel">
  <h2>{name}</h2>
  {#if error}<p class="empty">{error}</p>
  {:else if !st}<p class="empty">{t('common.loading')}</p>
  {:else}
    <dl>
      <dt>{t('shops.state')}</dt>
      <dd>{#if st.configured}<span class="chip ok">{t('shops.configured')}</span>{:else}<span class="chip warn">{t('shops.not_configured')}</span>{/if}
        {#if st.sandbox} <span class="chip">{t('shops.sandbox')}</span>{/if}
        {#if st.from_env} <span class="chip">{t('shops.from_env')}</span>{/if}</dd>
      {#if 'token_ok' in st}<dt>{t('shops.token')}</dt><dd>{st.token_ok ? t('shops.token_ok', { s: qty(st.token_valid_s) }) : t('shops.token_none')}</dd>{/if}
      <dt>{t('shops.calls_today')}</dt>
      <dd>{qty(u.calls ?? 0)} / {qty(st.daily_limit)}{#if u.remaining != null} · {t('shops.remaining', { n: qty(u.remaining), shop: name })}{/if}</dd>
      {#if u.blocked_until}<dt>{t('shops.blocked')}</dt><dd>{dateTime(u.blocked_until)}</dd>{/if}
      {#if u.last_error}<dt>{t('shops.last_error')}</dt><dd class="small">{u.last_error}</dd>{/if}
      <dt>{t('shops.nightly')}</dt>
      <dd>{st.nightly ? t('shops.nightly_on', { h: st.nightly_hour, max: qty(st.nightly_max) }) : t('shops.nightly_off')}</dd>
      {#if st.last_refresh}
        <dt>{t('shops.last_refresh')}</dt>
        <dd>{t('shops.refresh_summary', { at: st.last_refresh.at, checked: st.last_refresh.checked, updated: st.last_refresh.updated, failed: st.last_refresh.failed.length, skipped: st.last_refresh.skipped })}</dd>
      {/if}
    </dl>
    <div class="row">
      <button class="btn" type="button" onclick={test} disabled={busy || !st.configured}>{t('shops.test')}</button>
      {#if !loggedIn() || can('bestellungen')}
        <button class="btn" type="button" onclick={refreshAll} disabled={busy || !st.configured} title={t('shops.limit_hint', { shop: name })}>{t('shops.refresh_all', { shop: name })}</button>
      {/if}
      <button class="btn quiet" type="button" onclick={() => (onini ? onini() : replaceHash('#/settings?tab=elager'))}>{t('shops.edit_keys')}</button>
    </div>
    <p class="hint">{shop === 'mouser' ? t('shops.settings_hint_mouser') : t('shops.settings_hint')}</p>
  {/if}
</section>

<style>
  section { padding: var(--s4); display: grid; gap: var(--s3); max-width: 760px; }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: var(--s2) var(--s4); margin: 0; }
  dt { color: var(--ink-2); }
  dd { margin: 0; }
  .hint { color: var(--ink-3); font-size: 0.82rem; margin: 0; }
</style>
