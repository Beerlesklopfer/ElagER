<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // A prepayment to a supplier (Vorkasse, v49): paid before the invoice, on an order
  // (order line, purchase order or the supplier's order number) or on a new incoming
  // document. Booked on its day: Geleistete Anzahlungen an Bank/Kasse/PayPal (or
  // Privateinlagen, paid privately); the release of the supplier's matching document
  // reclassifies it. The server needs confirm: true – the summary asks first.
  import Modal from './Modal.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { euro, date } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { decInput, localToday } from '../lib/sales.js';
  import { prepaymentBody } from '../lib/incoming.js';

  // reference: { adr_id, lieferant_auftrag, bestellung_id, bestellen_id, eingangsbeleg_id, label }
  let { open = $bindable(false), reference = null, onbooked = null } = $props();
  const uid = $props.id();
  let f = $state(null);
  let ownBanks = $state([]);
  let busy = $state(false);

  $effect(() => {
    if (!open) { f = null; return; }
    if (f) return;
    f = { am: localToday(), betrag: '', konto: 'bank', bankkonto_id: '', gebuehr: '', text: '', auftrag: reference?.lieferant_auftrag ?? '', anlage: false };
    api.get('/company/bank-accounts').then((b) => {
      ownBanks = b.filter((x) => x.aktiv);
      const std = ownBanks.find((x) => x.standard) ?? ownBanks[0];
      if (std && f) f.bankkonto_id = String(std.id);
    }).catch(() => { ownBanks = []; });
  });

  const accountLabel = (k) => t(k === 'privat' ? 'incoming.pay_private' : `sales.pay_${k === 'kasse' ? 'cash' : k}`);

  async function submit(e) {
    e.preventDefault();
    if (!f || busy) return;
    const body = prepaymentBody(reference, f, decInput);
    if (!body) { fail(new Error(t('sales.bad_amount'))); return; }
    const yes = await ask({
      title: t('prepay.title'),
      text: t('prepay.confirm', { betrag: euro(body.betrag), am: date(body.am), konto: accountLabel(body.konto), was: reference?.label ?? body.lieferant_auftrag ?? '' }),
      ok: t('prepay.book'),
    });
    if (!yes) return;
    busy = true;
    try {
      const r = await api.post('/sales/prepayments', { ...body, confirm: true });
      toast(t('prepay.booked', { nr: r.buchungen.join(', ') }));
      for (const w of r.warnungen ?? []) toast(w, 'warn', 10000);
      open = false;
      onbooked?.(r);
    } catch (err) { fail(err); } finally { busy = false; }
  }
</script>

<Modal bind:open title={t('prepay.title')} width={480}>
  {#if f}
    <form id={`prepay-${uid}`} class="form" onsubmit={submit}>
      {#if reference?.label}<p class="small note">{reference.label}</p>{/if}
      {#if !reference?.bestellen_id && !reference?.bestellung_id && !reference?.eingangsbeleg_id}
        <label class="field">{t('prepay.order_no')}<input bind:value={f.auftrag} maxlength="60" required /></label>
      {/if}
      <label class="field">{t('sales.paid_on')}<input type="date" bind:value={f.am} max={localToday()} required /></label>
      <label class="field">{t('sales.amount')}<input bind:value={f.betrag} inputmode="decimal" required /></label>
      <label class="field">{t('sales.pay_account')}
        <select bind:value={f.konto}>
          {#each ['bank', 'kasse', 'paypal', 'privat'] as k}<option value={k}>{accountLabel(k)}</option>{/each}
        </select>
      </label>
      {#if f.konto === 'bank' && ownBanks.length}
        <label class="field">{t('sales.pay_own_bank')}
          <select bind:value={f.bankkonto_id}>
            {#each ownBanks as b (b.id)}<option value={String(b.id)}>{[b.bezeichnung, b.iban ? `…${String(b.iban).slice(-4)}` : ''].filter(Boolean).join(' ')}</option>{/each}
          </select>
        </label>
      {/if}
      {#if f.konto === 'bank' || f.konto === 'paypal'}<label class="field">{t('sales.pay_fee')}<input bind:value={f.gebuehr} inputmode="decimal" /></label>{/if}
      <label class="field">{t('incoming.pay_text')}<input bind:value={f.text} maxlength="60" placeholder={t('prepay.text_default')} /></label>
      <label class="check" title={t('prepay.asset_hint')}><input type="checkbox" bind:checked={f.anlage} /> {t('prepay.asset')}</label>
      <p class="small muted">{t('prepay.hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`prepay-${uid}`} disabled={busy}>{t('prepay.book')}</button>
  {/snippet}
</Modal>
