<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // E-mail addresses of an address per purpose (table elager_adr_email,
  // extension v25; EleLa's adr stays untouched). Several rows per purpose are
  // allowed: all of them get the document. Invoices go to "rechnung", else
  // "allgemein", else the address's e-mail; reminders to "mahnung" first.
  // The list is saved as a whole.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { emailError } from '../lib/sales.js';

  let { adr } = $props();
  let rows = $state([]);
  let purposes = $state([]);
  let dirty = $state(false);
  let busy = $state(false);
  let error = $state(null);

  async function load() {
    try {
      const r = await api.get(`/addresses/${adr}/emails`);
      purposes = r.zwecke.map((z) => z.zweck);
      rows = r.emails.map((e) => ({ zweck: e.zweck, email: e.email, bemerkung: e.bemerkung ?? '' }));
      dirty = false;
    } catch (e) { fail(e); }
  }
  $effect(() => { adr; load(); });

  function add() { rows = [...rows, { zweck: rows.length ? 'allgemein' : 'rechnung', email: '', bemerkung: '' }]; dirty = true; }
  function remove(i) { rows = rows.filter((_, k) => k !== i); dirty = true; }
  const touch = () => (dirty = true);

  async function save() {
    const bad = rows.findIndex((r) => emailError(r.email));
    if (bad >= 0) { error = t('adr_email.invalid', { n: bad + 1 }); return; }
    error = null;
    busy = true;
    try {
      await api.put(`/addresses/${adr}/emails`, rows.map((r, i) => ({ zweck: r.zweck, email: r.email.trim(), bemerkung: r.bemerkung.trim() || null, sortierung: i + 1 })));
      toast(t('common.saved'));
      await load();
    } catch (e) { error = e.message; } finally { busy = false; }
  }
</script>

<div class="emails">
  <div class="bar">
    <h3>{t('adr_email.title')}</h3>
    <button class="btn small" type="button" onclick={add}>{t('adr_email.add')}</button>
    {#if dirty}<button class="btn small primary" type="button" onclick={save} disabled={busy}>{t('common.save')}</button>{/if}
  </div>
  {#if rows.length}
    <table class="data">
      <thead><tr><th>{t('adr_email.purpose')}</th><th>{t('addresses.email')}</th><th>{t('adr_email.note')}</th><th></th></tr></thead>
      <tbody>
        {#each rows as r, i}
          <tr>
            <td><select bind:value={r.zweck} onchange={touch} aria-label={t('adr_email.purpose')}>
              {#each purposes as p}<option value={p}>{t(`adr_email.p.${p}`)}</option>{/each}
            </select></td>
            <td><input type="email" bind:value={r.email} oninput={touch} maxlength="250" required aria-label={t('addresses.email')} class:bad={r.email && emailError(r.email)} /></td>
            <td><input type="text" bind:value={r.bemerkung} oninput={touch} maxlength="100" aria-label={t('adr_email.note')} placeholder={t('adr_email.note_hint')} /></td>
            <td><button class="btn small quiet danger" type="button" onclick={() => remove(i)} aria-label={t('common.delete')}>✕</button></td>
          </tr>
        {/each}
      </tbody>
    </table>
  {:else}
    <p class="muted small">{t('adr_email.none')}</p>
  {/if}
  <span class="hint">{t('adr_email.hint')}</span>
  {#if error}<p class="err" role="alert">{error}</p>{/if}
</div>

<style>
  .emails { display: grid; gap: var(--s2); margin-top: var(--s3); }
  .bar { display: flex; gap: var(--s2); align-items: center; }
  .bar h3 { margin: 0 auto 0 0; font-size: 1rem; }
  td input, td select { width: 100%; }
  input.bad { border-color: var(--danger, #b00020); }
  .err { color: var(--danger, #b00020); font-size: 0.8rem; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
</style>
