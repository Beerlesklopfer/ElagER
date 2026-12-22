<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Claude spending in the header (aichat::costs): "Claude 0,42 $ heute · 3,10 $ Monat",
  // yellow from 80 % of [KI] Monatslimit, red from 100 % (asking stays allowed). Loaded
  // with the page and again whenever the server counts an answer (change kind ai_cost).
  // A click shows the split by model (and by user with the right einstellungen) and the
  // organization's figures from the Claude Console when an Admin API key is stored.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { usd, qty, dateTime } from '../lib/format.js';
  import { watchChanges } from '../lib/changes.js';
  import Modal from './Modal.svelte';

  let s = $state(null);
  let open = $state(false);
  let org = $state(null);
  let orgBusy = $state(false);

  function load() {
    api.get('/ai/costs').then((r) => { s = r; }).catch(() => { s = null; });
  }
  $effect(() => { load(); });
  $effect(() => watchChanges(['ai_cost'], load, { delay: 500 }));
  // a new day or month (Europe/Berlin) shows without an answer too
  $effect(() => { const id = setInterval(load, 10 * 60 * 1000); return () => clearInterval(id); });

  function show() {
    open = true;
    load();
    // the organization's figures: only for those who see the split per user (right einstellungen)
    if (!s?.admin_key || !s?.by_user) { org = null; return; }
    orgBusy = true;
    api.get('/ai/costs/org').then((r) => { org = r; }).catch((e) => { org = { available: true, error: e.message }; }).finally(() => { orgBusy = false; });
  }

  // the name of an owner: a user name, or the kind of access without a login
  const ACCESS = { '@system': 'cost.owner_system', '@local': 'cost.owner_local', '@token': 'cost.owner_token', '@open': 'cost.owner_open' };
  const who = (n) => (ACCESS[n] ? t(ACCESS[n]) : n);
  const unix = (n) => (n ? new Date(n * 1000).toISOString() : '');
  const title = $derived(s ? (s.limit ? t('cost.chip_limit', { month: usd(s.month), limit: usd(s.limit) }) : t('cost.chip_hint')) : '');
</script>

{#if s?.configured}
  <button class="btn quiet small cost" class:warn={s.level === 'warn'} class:over={s.level === 'over'} onclick={show} aria-haspopup="dialog" {title}>
    {t('cost.chip', { today: usd(s.today), month: usd(s.month) })}
  </button>

  <Modal bind:open title={t('cost.title')} width={620} name="claude-cost">
    <div class="cost-panel">
      <p class="sum">
        <strong>{t('cost.chip', { today: usd(s.today), month: usd(s.month) })}</strong>
        {#if s.limit}<span class="chip" class:warn={s.level === 'warn'} class:bad={s.level === 'over'}>{t('cost.limit', { limit: usd(s.limit) })}</span>{/if}
      </p>
      {#if s.unknown_month}<p class="hint">{t('cost.unknown', { n: s.unknown_month })}</p>{/if}
      <p class="hint">{t('cost.own', { today: usd(s.own.today), month: usd(s.own.month) })}</p>

      <h4>{t('cost.by_model')}</h4>
      {#if s.by_model.length}
        <table class="data">
          <thead><tr><th>{t('cost.model')}</th><th class="num">{t('cost.today')}</th><th class="num">{t('cost.month')}</th><th class="num">{t('cost.tokens')}</th></tr></thead>
          <tbody>
            {#each s.by_model as m, i (i)}
              <tr><td class="mono">{m.name}</td><td class="num">{m.unknown_today ? t('cost.unknown_short') : usd(m.today)}</td><td class="num">{m.unknown_month ? t('cost.unknown_short') : usd(m.month)}</td><td class="num">{qty(m.tokens_month)}</td></tr>
            {/each}
          </tbody>
        </table>
      {:else}<p class="hint">{t('cost.none')}</p>{/if}

      {#if s.by_user}
        <h4>{t('cost.by_user')}</h4>
        {#if s.by_user.length}
          <table class="data">
            <thead><tr><th>{t('cost.user')}</th><th class="num">{t('cost.today')}</th><th class="num">{t('cost.month')}</th></tr></thead>
            <tbody>
              {#each s.by_user as u, i (i)}
                <tr><td>{who(u.name)}</td><td class="num">{usd(u.today)}</td><td class="num">{usd(u.month)}</td></tr>
              {/each}
            </tbody>
          </table>
        {:else}<p class="hint">{t('cost.none')}</p>{/if}
      {/if}
      <p class="hint">{t('cost.estimate', { date: s.price_list })}</p>

      {#if s.by_user}
      <h4>{t('cost.org')}</h4>
      {#if !s.admin_key}
        <p class="hint">{t('cost.org_no_key')}</p>
      {:else if orgBusy}
        <p class="hint">…</p>
      {:else if org?.error}
        <p class="bad">{org.error}</p>
      {:else if org}
        <p class="sum"><strong>{t('cost.chip', { today: usd(org.today), month: usd(org.month) })}</strong></p>
        <p class="hint">{org.refreshed_at ? t('cost.org_as_of', { at: dateTime(unix(org.refreshed_at)) }) : t('cost.org_no_data')}</p>
        {#if org.by_model?.length}
          <table class="data">
            <thead><tr><th>{t('cost.model')}</th><th class="num">{t('cost.today')}</th><th class="num">{t('cost.month')}</th></tr></thead>
            <tbody>
              {#each org.by_model as m, i (i)}
                <tr><td class="mono">{m.name}</td><td class="num">{usd(m.today)}</td><td class="num">{usd(m.month)}</td></tr>
              {/each}
            </tbody>
          </table>
        {/if}
        <p class="hint">{t('cost.org_hint')}</p>
      {/if}
      {/if}
    </div>
    {#snippet actions()}
      <button class="btn" type="button" onclick={() => (open = false)}>{t('common.close')}</button>
    {/snippet}
  </Modal>
{/if}

<style>
  .cost { white-space: nowrap; font-variant-numeric: tabular-nums; }
  .cost.warn { background: var(--amber-tint); color: #6d4c06; box-shadow: inset 0 0 0 1px var(--amber); }
  .cost.over { background: var(--red-tint); color: var(--red); box-shadow: inset 0 0 0 1px var(--red); }
  .cost-panel { display: grid; gap: var(--s2); }
  .cost-panel h4 { margin: var(--s2) 0 0; font-size: 0.92rem; }
  .cost-panel p { margin: 0; }
  .sum { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .hint { color: var(--ink-3); font-size: 0.85rem; }
  .bad { color: var(--red); }
  .num { text-align: right; font-variant-numeric: tabular-nums; }
</style>
