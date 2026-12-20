<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Manual booking (own receipt, J3): a free booking debit to credit, or a template
  // (private withdrawal, private deposit of money, money in transit, bank fees, correction). The
  // server takes the template accounts from the account mapping, checks date, amount,
  // text (at most 60 characters) and the period lock, and writes it unchangeably.
  import Modal from './Modal.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { euro, date } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { decInput, localToday } from '../lib/sales.js';

  // onbooked(booking) after the server wrote it
  let { open = $bindable(false), onbooked = () => {} } = $props();
  const uid = Math.random().toString(36).slice(2, 8);
  const TEMPLATES = ['frei', 'privatentnahme', 'privateinlage', 'geldtransit', 'nebenkosten', 'korrektur'];
  const MONEY = ['bank', 'kasse', 'paypal'];
  const TEXT_MAX = 60;

  let f = $state(null);
  let projects = $state([]);
  let accounts = $state([]);
  let busy = $state(false);

  $effect(() => {
    if (!open) return;
    f = { vorlage: 'frei', belegdatum: localToday(), betrag: '', text: '', soll: '', haben: '', konto: 'bank', von: 'bank', nach: 'kasse', bezug: '', projekt_id: '' };
    api.get('/projects').then((p) => (projects = p)).catch(() => (projects = []));
    api.get('/sales/accounts?limit=10000&aktiv=true').then((a) => (accounts = a)).catch(() => (accounts = []));
  });

  const free = $derived(f && (f.vorlage === 'frei' || f.vorlage === 'korrektur'));
  const amount = $derived(f ? decInput(f.betrag) : null);
  const name = (k) => accounts.find((a) => a.konto === k)?.bezeichnung ?? '';

  async function submit(e) {
    e.preventDefault();
    if (busy || !f) return;
    if (!amount || Number(amount) <= 0) { fail(new Error(t('sales.bad_amount'))); return; }
    const body = { confirm: true, vorlage: f.vorlage, belegdatum: f.belegdatum || null, betrag: amount, text: f.text.trim(), projekt_id: f.projekt_id ? Number(f.projekt_id) : null };
    let what;
    if (free) {
      Object.assign(body, { soll: f.soll.trim(), haben: f.haben.trim() });
      what = `${body.soll} ${name(body.soll)} → ${body.haben} ${name(body.haben)}`;
      if (f.vorlage === 'korrektur') body.bezug = f.bezug.trim();
    } else if (f.vorlage === 'geldtransit') {
      Object.assign(body, { von: f.von, nach: f.nach });
      what = `${t(`ledger.money.${f.von}`)} → ${t(`ledger.money.${f.nach}`)}`;
    } else {
      body.konto = f.konto;
      what = t(`ledger.money.${f.konto}`);
    }
    // bookings are never changed: say so before writing
    const yes = await ask({
      title: t('ledger.manual'),
      text: t('ledger.manual_confirm', { vorlage: t(`ledger.template.${f.vorlage}`), was: what, betrag: euro(amount), datum: date(body.belegdatum), text: body.text }),
      ok: t('ledger.manual_ok'),
    });
    if (!yes) return;
    busy = true;
    try {
      const b = await api.post('/sales/journal/manual', body);
      toast(t('ledger.manual_done', { nr: b.buchungsnr }));
      open = false;
      onbooked(b);
    } catch (err) { fail(err); } finally { busy = false; }
  }
</script>

<Modal bind:open title={t('ledger.manual')} width={640}>
  {#if f}
    <form id={`manual-${uid}`} class="form" onsubmit={submit}>
      <p class="small note">{t('ledger.manual_intro')}</p>
      <div class="grid">
        <label class="field wide">{t('ledger.template_label')}
          <select bind:value={f.vorlage}>
            {#each TEMPLATES as v}<option value={v}>{t(`ledger.template.${v}`)}</option>{/each}
          </select>
        </label>
        <label class="field">{t('incoming.doc_date')}<input type="date" bind:value={f.belegdatum} max={localToday()} required /></label>
        <label class="field">{t('sales.amount')}<input bind:value={f.betrag} inputmode="decimal" required placeholder="0,00" /></label>
        {#if free}
          <label class="field">{t('journal.debit')}<input bind:value={f.soll} list={`acc-${uid}`} inputmode="numeric" required />{#if name(f.soll.trim())}<span class="small muted">{name(f.soll.trim())}</span>{/if}</label>
          <label class="field">{t('journal.credit')}<input bind:value={f.haben} list={`acc-${uid}`} inputmode="numeric" required />{#if name(f.haben.trim())}<span class="small muted">{name(f.haben.trim())}</span>{/if}</label>
          <datalist id={`acc-${uid}`}>{#each accounts as a (a.id)}<option value={a.konto}>{a.bezeichnung ?? ''}</option>{/each}</datalist>
          {#if f.vorlage === 'korrektur'}
            <label class="field wide">{t('ledger.reference')}<input bind:value={f.bezug} required placeholder="BU2026-0001" /></label>
            <p class="small muted wide">{t('ledger.correction_hint')}</p>
          {:else}
            <p class="small muted wide">{t('ledger.free_hint')}</p>
          {/if}
        {:else if f.vorlage === 'geldtransit'}
          <label class="field">{t('ledger.from')}<select bind:value={f.von}>{#each MONEY as m}<option value={m}>{t(`ledger.money.${m}`)}</option>{/each}</select></label>
          <label class="field">{t('ledger.to')}<select bind:value={f.nach}>{#each MONEY as m}<option value={m}>{t(`ledger.money.${m}`)}</option>{/each}</select></label>
        {:else}
          <label class="field wide">{t(f.vorlage === 'privatentnahme' || f.vorlage === 'nebenkosten' ? 'ledger.from' : 'ledger.to')}<select bind:value={f.konto}>{#each MONEY as m}<option value={m}>{t(`ledger.money.${m}`)}</option>{/each}</select></label>
        {/if}
        <label class="field wide">{t('journal.text')} <span class="small muted">({f.text.length}/{TEXT_MAX})</span>
          <input bind:value={f.text} maxlength={TEXT_MAX} required />
        </label>
        <label class="field wide">{t('result.project')}
          <select bind:value={f.projekt_id}>
            <option value="">—</option>
            {#each projects as p (p.id)}<option value={String(p.id)}>{p.bezeichnung}</option>{/each}
          </select>
        </label>
      </div>
      <p class="small muted">{t('ledger.manual_hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`manual-${uid}`} disabled={busy}>{t('ledger.manual_ok')}</button>
  {/snippet}
</Modal>

<style>
  .grid { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s2) var(--s3); }
  .wide { grid-column: 1 / -1; }
  .note { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--line-2); background: var(--silk); }
  .muted { color: var(--ink-2); }
</style>
