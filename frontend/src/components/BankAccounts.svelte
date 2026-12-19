<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Bank accounts (table elager_bankkonto): of the own company (adr = null,
  // Einstellungen → Betrieb; shown on invoices, one default) or of an address
  // (customer, for matching incoming payments; needs the right einstellungen).
  // Accounts are deactivated, never deleted.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { ibanError, bicError, groupIban, compact } from '../lib/company.js';
  import Modal from './Modal.svelte';

  let { adr = null, readonly = false } = $props();
  const uid = $props.id();
  const formId = `bank-form-${uid}`;
  const own = $derived(adr === null || adr === undefined);
  const path = $derived(own ? '/company/bank-accounts' : `/addresses/${adr}/bank-accounts`);

  let list = $state([]);
  let loaded = $state(false);
  let open = $state(false);
  let v = $state({});
  let error = $state(null);
  let busy = $state(false);

  async function load() {
    try { list = await api.get(`${path}?all=true`); } catch (e) { fail(e); } finally { loaded = true; }
  }
  $effect(() => { path; load(); });

  function add() { v = { aktiv: true, auf_rechnung: own, standard: own && !list.some((b) => b.standard && b.aktiv) }; error = null; open = true; }
  function edit(b) { v = { ...b, iban: groupIban(b.iban) }; error = null; open = true; }
  const ibanMsg = $derived(v.iban ? ibanError(v.iban) : null);
  const bicMsg = $derived(bicError(v.bic));

  async function save(e) {
    e?.preventDefault();
    const msg = ibanError(v.iban) ?? bicError(v.bic);
    if (msg) { error = t(msg); return; }
    busy = true;
    const s = (x) => ((x ?? '').toString().trim() || null);
    const data = {
      ...(v.id ? { id: v.id } : {}),
      bezeichnung: s(v.bezeichnung), bank: s(v.bank), kontoinhaber: s(v.kontoinhaber),
      iban: compact(v.iban), bic: s(compact(v.bic)), aktiv: !!v.aktiv,
      ...(own ? {
        auf_rechnung: !!v.auf_rechnung, standard: !!v.standard,
        reihenfolge: v.reihenfolge === '' || v.reihenfolge == null ? null : Number(v.reihenfolge),
        gueltig_ab: s(v.gueltig_ab), gueltig_bis: s(v.gueltig_bis),
      } : {}),
    };
    try {
      await api.post(path, data);
      toast(t('common.saved'));
      open = false;
      await load();
    } catch (err) { error = err.message; } finally { busy = false; }
  }
</script>

<div class="banks">
  <div class="bar">
    <h3>{t(own ? 'bank.title_own' : 'bank.title_address')}</h3>
    {#if !readonly}<button class="btn small" type="button" onclick={add}>{t('bank.new')}</button>{/if}
  </div>
  <p class="muted small">{t(own ? 'bank.intro_own' : 'bank.intro_address')}</p>
  {#if list.length}
    <table class="data">
      <thead><tr><th>{t('common.name')}</th><th>IBAN</th><th>BIC</th><th>{t('bank.bank')}</th>{#if own}<th>{t('bank.on_invoice')}</th><th>{t('bank.valid')}</th>{/if}<th></th></tr></thead>
      <tbody>
        {#each list as b (b.id)}
          <tr class:off={!b.aktiv}>
            <td>{b.bezeichnung ?? ''}{#if b.standard} <span class="chip">{t('bank.default')}</span>{/if}{#if !b.aktiv} <span class="chip">{t('bank.inactive')}</span>{/if}</td>
            <td class="mono">{groupIban(b.iban)}</td>
            <td class="mono">{b.bic ?? ''}</td>
            <td>{[b.bank, b.kontoinhaber].filter(Boolean).join(' · ')}</td>
            {#if own}
              <td>{b.auf_rechnung ? '✓' : ''}{#if b.auf_rechnung && b.reihenfolge != null} <span class="muted small">#{b.reihenfolge}</span>{/if}</td>
              <td class="small">{b.gueltig_ab || b.gueltig_bis ? `${b.gueltig_ab ?? '…'} – ${b.gueltig_bis ?? '…'}` : ''}</td>
            {/if}
            <td>{#if !readonly}<button class="btn small" type="button" onclick={() => edit(b)}>{t('common.edit')}</button>{/if}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else if loaded}
    <p class="muted small">{t('bank.none')}</p>
  {/if}
</div>

<Modal bind:open title={v.id ? t('bank.edit') : t('bank.new')} width={560} name="bank-account">
  <form id={formId} class="form" onsubmit={save}>
    <label class="field wide">{t('common.name')}<input type="text" bind:value={v.bezeichnung} maxlength="100" placeholder={t('bank.name_hint')} /></label>
    <label class="field wide">IBAN<input type="text" class="mono" bind:value={v.iban} required maxlength="42" spellcheck="false" autocomplete="off" />
      {#if ibanMsg}<span class="err">{t(ibanMsg)}</span>{/if}</label>
    <label class="field">BIC<input type="text" class="mono" bind:value={v.bic} maxlength="14" spellcheck="false" />
      {#if bicMsg}<span class="err">{t(bicMsg)}</span>{/if}</label>
    <label class="field">{t('bank.bank')}<input type="text" bind:value={v.bank} maxlength="100" /></label>
    <label class="field wide">{t('bank.holder')}<input type="text" bind:value={v.kontoinhaber} maxlength="100" /></label>
    {#if own}
      <label class="field check"><span><input type="checkbox" bind:checked={v.auf_rechnung} /> {t('bank.on_invoice')}</span></label>
      <label class="field check"><span><input type="checkbox" bind:checked={v.standard} disabled={!v.aktiv} /> {t('bank.default')}</span></label>
      <label class="field">{t('bank.order')}<input type="number" step="1" bind:value={v.reihenfolge} /></label>
      <span></span>
      <label class="field">{t('bank.valid_from')}<input type="date" bind:value={v.gueltig_ab} /></label>
      <label class="field">{t('bank.valid_to')}<input type="date" bind:value={v.gueltig_bis} /></label>
    {/if}
    <label class="field check wide"><span><input type="checkbox" bind:checked={v.aktiv} onchange={() => { if (!v.aktiv) v.standard = false; }} /> {t('bank.active')}</span>
      <span class="hint">{t('bank.active_hint')}</span></label>
  </form>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={formId} disabled={busy}>{t('common.save')}</button>
  {/snippet}
</Modal>

<style>
  .banks { display: grid; gap: var(--s2); }
  .bar { display: flex; gap: var(--s2); align-items: center; }
  .bar h3 { margin: 0 auto 0 0; font-size: 1rem; }
  .form { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s3); }
  .wide { grid-column: 1 / -1; }
  .err { color: var(--danger, #b00020); font-size: 0.8rem; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  tr.off td { color: var(--ink-3); }
  .chip { margin-left: 4px; }
</style>
