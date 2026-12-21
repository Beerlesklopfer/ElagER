<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Disposal of a fixed asset (Anlagenabgang, v51): Verkauf, Verschrottung,
  // Verlust/Defekt or Entnahme ins Privatvermögen. The preview shows what will be
  // booked (the AfA of the disposal year, the write-off of the book value, proceeds,
  // compensation or Teilwert); booking needs a question first (the server wants
  // confirm: true). A sale on an invoice goes through the invoice position instead.
  import Modal from './Modal.svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { euro, date } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { decInput, localToday } from '../lib/sales.js';
  import { DISPOSAL_KINDS, disposalBody, disposalForm, takesAmount, takesMoney } from '../lib/disposal.js';

  // asset: a row of /sales/assets
  let { open = $bindable(false), asset = null, onbooked = null } = $props();
  const uid = $props.id();
  let f = $state(null);
  let file = $state(null);
  let ownBanks = $state([]);
  let plan = $state(null);
  let busy = $state(false);

  $effect(() => {
    if (!open) { f = null; plan = null; file = null; return; }
    if (f) return;
    f = { art: 'verkauf', am: localToday(), betrag: '', entschaedigung: '', entschaedigung_am: '', konto: 'bank', bankkonto_id: '', grund: '' };
    api.get('/company/bank-accounts').then((b) => {
      ownBanks = b.filter((x) => x.aktiv);
      const std = ownBanks.find((x) => x.standard) ?? ownBanks[0];
      if (std && f) f.bankkonto_id = String(std.id);
    }).catch(() => { ownBanks = []; });
  });

  // a preview belongs to the fields it was made for
  let shown = $state('');
  const key = $derived(f ? JSON.stringify(f) : '');
  $effect(() => { if (plan && key !== shown) plan = null; });

  const accountLabel = (k) => t(`sales.pay_${k === 'kasse' ? 'cash' : k}`);

  function body() {
    const b = disposalBody(f, decInput);
    if (!b) fail(new Error(t(f.art === 'verlust' && !String(f.grund ?? '').trim() ? 'disposal.need_reason' : 'sales.bad_amount')));
    return b;
  }

  async function preview() {
    const b = body();
    if (!b || !asset) return;
    busy = true;
    try { plan = await api.post(`/sales/assets/${asset.id}/disposal/preview`, b); shown = key; } catch (e) { fail(e); } finally { busy = false; }
  }

  async function submit(e) {
    e.preventDefault();
    if (!f || busy || !asset) return;
    if (!plan) { await preview(); return; }
    const b = body();
    if (!b) return;
    const list = [...(plan.afa ? [plan.afa] : []), ...plan.buchungen].map((x) => `${x.text}: ${euro(x.betrag)} (${x.soll_konto} → ${x.haben_konto})`).join('\n');
    const yes = await ask({
      title: t('disposal.title'),
      text: `${t('disposal.confirm', { name: asset.bezeichnung, art: plan.art_text, am: date(plan.am) })}\n\n${list || t('disposal.no_booking')}`,
      ok: t('disposal.book'),
    });
    if (!yes) return;
    busy = true;
    try {
      const r = await api.uploadForm(`/sales/assets/${asset.id}/disposal`, disposalForm(b, file));
      toast(r.belegnr ? t('disposal.booked', { nr: r.belegnr }) : t('disposal.recorded'));
      open = false;
      onbooked?.(r);
    } catch (err) { fail(err); } finally { busy = false; }
  }
</script>

<Modal bind:open title={t('disposal.title')} width={560}>
  {#if f && asset}
    <form id={`disposal-${uid}`} class="form" onsubmit={submit}>
      <p class="small note">{asset.bezeichnung} · {t('assets.book_value')} {euro(asset.restbuchwert)}</p>
      <label class="field">{t('disposal.kind')}
        <select bind:value={f.art}>
          {#each DISPOSAL_KINDS as k}<option value={k}>{t(`disposal.kind.${k}`)}</option>{/each}
        </select>
      </label>
      <p class="small muted">{t(`disposal.kind_hint.${f.art}`)}</p>
      <label class="field">{t('disposal.date')}<input type="date" bind:value={f.am} max={localToday()} required /></label>
      {#if takesAmount(f.art)}
        <label class="field">{t(f.art === 'entnahme' ? 'disposal.teilwert' : 'disposal.proceeds')}<input bind:value={f.betrag} inputmode="decimal" required={f.art === 'entnahme'} /></label>
      {/if}
      {#if f.art === 'verlust'}
        <label class="field">{t('disposal.compensation')}<input bind:value={f.entschaedigung} inputmode="decimal" /></label>
        {#if String(f.entschaedigung ?? '').trim()}
          <label class="field">{t('disposal.compensation_date')}<input type="date" bind:value={f.entschaedigung_am} min={f.am} max={localToday()} placeholder={f.am} /></label>
        {/if}
      {/if}
      {#if takesMoney(f.art, f)}
        <label class="field">{t('sales.pay_account')}
          <select bind:value={f.konto}>
            {#each ['bank', 'kasse', 'paypal'] as k}<option value={k}>{accountLabel(k)}</option>{/each}
          </select>
        </label>
        {#if f.konto === 'bank' && ownBanks.length}
          <label class="field">{t('sales.pay_own_bank')}
            <select bind:value={f.bankkonto_id}>
              {#each ownBanks as b (b.id)}<option value={String(b.id)}>{[b.bezeichnung, b.iban ? `…${String(b.iban).slice(-4)}` : ''].filter(Boolean).join(' ')}</option>{/each}
            </select>
          </label>
        {/if}
      {/if}
      <label class="field">{t(f.art === 'verlust' ? 'disposal.reason_required' : 'disposal.reason')}<input bind:value={f.grund} maxlength="500" required={f.art === 'verlust'} /></label>
      <label class="field">{t('disposal.file')}<input type="file" onchange={(e) => (file = e.currentTarget.files?.[0] ?? null)} /></label>
      {#if plan}
        <div class="plan">
          {#if plan.buchungen.length || plan.afa}
            <table class="data">
              <thead><tr><th>{t('disposal.booking')}</th><th>{t('assets.accounts')}</th><th class="num">{t('sales.amount')}</th></tr></thead>
              <tbody>
                {#if plan.afa}<tr><td>{plan.afa.text}</td><td class="mono">{plan.afa.soll_konto} → {plan.afa.haben_konto}</td><td class="num mono">{euro(plan.afa.betrag)}</td></tr>{/if}
                {#each plan.buchungen as x}<tr><td>{x.text}{#if x.belegdatum}<div class="small muted">{date(x.belegdatum)}</div>{/if}</td><td class="mono">{x.soll_konto} → {x.haben_konto}</td><td class="num mono">{euro(x.betrag)}</td></tr>{/each}
              </tbody>
            </table>
          {:else}
            <p class="small">{t('disposal.no_booking')}</p>
          {/if}
          <p class="small muted">{t('disposal.rbw', { rbw: euro(plan.restbuchwert) })} · {plan.hinweis}</p>
          {#each plan.hinweise as h}<p class="small warn">⚠ {h}</p>{/each}
          <p class="small muted">{plan.steuer_hinweis}</p>
        </div>
      {/if}
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn" type="button" onclick={preview} disabled={busy}>{t('assets.preview')}</button>
    <button class="btn primary" type="submit" form={`disposal-${uid}`} disabled={busy || !plan}>{t('disposal.book')}</button>
  {/snippet}
</Modal>

<style>
  .plan { border-top: 1px solid var(--line-2); padding-top: var(--s2); }
  .num { text-align: right; }
  .warn { color: var(--amber-ink, #8a5a00); }
  .muted { color: var(--ink-2); }
  p.small { margin: var(--s1) 0 0; }
</style>
