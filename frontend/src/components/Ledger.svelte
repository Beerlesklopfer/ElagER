<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Bookkeeping evaluations of J3 (Verkauf → Buchhaltung), all read from the journal:
  // the account sheet (Kontoblatt, also of one debtor or creditor) with running
  // balance, the trial balance (Summen- und Saldenliste) of a month or year, the EÜR
  // (cash principle, per account and month, lines of the Anlage EÜR by name, CSV)
  // and the period lock (Festschreibung: summary first, final). Internal evaluations –
  // no tax advice.
  import SearchSelect from './SearchSelect.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask, askText } from '../lib/confirm.svelte.js';
  import { euro, date, dateTime } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups } from '../lib/lookups.svelte.js';

  // mode: 'sheet' | 'trial' | 'euer' | 'periods' (bindable: the trial balance opens a sheet)
  let { mode = $bindable('sheet') } = $props();
  const year = new Date().getFullYear();
  const thisMonth = () => { const d = new Date(); return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`; };

  // ---- account sheet ----
  let konto = $state('');
  let adrId = $state(null);
  let von = $state('');
  let bis = $state('');
  let sheet = $state(null);
  let accounts = $state([]);
  const addressOptions = $derived(lookups.addresses.map((a) => ({ value: a.id, label: a.bezeichnung, hint: a.ort ?? '' })));
  async function loadSheet() {
    if (!/^\d{4,8}$/.test(konto.trim())) { sheet = null; return; }
    try { sheet = await api.get(`/sales/journal/sheet${qs({ konto: konto.trim(), adr_id: adrId ?? '', von, bis })}`); } catch (e) { fail(e); }
  }

  // ---- trial balance ----
  let per = $state('month'); // 'month' | 'year'
  let month = $state(thisMonth());
  let jahr = $state(year);
  let trial = $state(null);
  async function loadTrial() {
    try { trial = await api.get(`/sales/journal/trial-balance${qs(per === 'month' ? { periode: month } : { jahr })}`); } catch (e) { fail(e); }
  }
  function openSheet(k) { konto = k; adrId = null; mode = 'sheet'; }

  // ---- EÜR ----
  let euerJahr = $state(year);
  let euer = $state(null);
  async function loadEuer() {
    try { euer = await api.get(`/sales/euer${qs({ jahr: euerJahr })}`); } catch (e) { fail(e); }
  }
  async function csv() {
    try {
      const res = await api.raw(`/sales/euer.csv${qs({ jahr: euerJahr })}`);
      const a = document.createElement('a');
      a.href = URL.createObjectURL(await res.blob());
      a.download = `euer-${euerJahr}.csv`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    } catch (e) { fail(e); }
  }
  // the line of the Anlage EÜR of an account ("–" removes it)
  async function editLine(l) {
    const v = await askText({ title: t('ledger.euer_line_title', { konto: l.konto }), label: t('ledger.euer_line'), value: l.euer_zeile ?? '', text: t('ledger.euer_line_hint') });
    if (v === null) return;
    try {
      const found = await api.get(`/sales/accounts${qs({ kontenrahmen: l.kontenrahmen, q: l.konto, limit: 50 })}`);
      const acc = found.find((a) => a.konto === l.konto);
      if (!acc) { fail(new Error(t('ledger.account_missing', { konto: l.konto }))); return; }
      await api.put(`/sales/accounts/${acc.id}`, { euer_zeile: v === '–' || v === '-' ? null : v });
      toast(t('common.saved'));
      loadEuer();
    } catch (e) { fail(e); }
  }
  const months = $derived(euer?.monate ?? []);
  const lineSums = (art) => (euer?.zeilen ?? []).filter((z) => z.art === art);

  // ---- periods ----
  let status = $state(null);
  let locking = $state(false);
  async function loadPeriods() {
    try { status = await api.get('/sales/periods'); } catch (e) { fail(e); }
  }
  async function lock() {
    const p = status?.naechste;
    if (!p) return;
    let s;
    try { s = await api.get(`/sales/periods/${p}/summary`); } catch (e) { fail(e); return; }
    if (!s.moeglich) { fail(new Error(s.grund)); return; }
    const text = [
      t('ledger.lock_summary', { periode: s.periode, n: s.buchungen, summe: euro(s.summe), entwuerfe: s.entwuerfe }),
      ...s.hinweise.map((h) => `⚠ ${h}`),
    ].join('\n\n');
    const yes = await ask({ title: t('ledger.lock_title', { periode: s.periode }), text, ok: t('ledger.lock_ok'), danger: true });
    if (!yes) return;
    locking = true;
    try {
      status = await api.post('/sales/periods/lock', { confirm: true, periode: s.periode });
      toast(t('ledger.locked', { periode: s.periode }));
    } catch (e) { fail(e); } finally { locking = false; }
  }

  $effect(() => {
    if (mode === 'sheet') { konto; adrId; von; bis; loadSheet(); }
    else if (mode === 'trial') { per; month; jahr; loadTrial(); }
    else if (mode === 'euer') { euerJahr; loadEuer(); }
    else if (mode === 'periods') loadPeriods();
  });
  $effect(() => {
    if (mode === 'sheet' && !accounts.length) api.get('/sales/accounts?limit=10000').then((a) => (accounts = a)).catch(() => {});
  });
  const accName = (k) => accounts.find((a) => a.konto === k)?.bezeichnung ?? '';
</script>

{#if mode === 'sheet'}
  <div class="bar">
    <label class="inline">{t('journal.account')} <input class="narrow" bind:value={konto} list="ledger-accounts" inputmode="numeric" placeholder="1200" /></label>
    <datalist id="ledger-accounts">{#each accounts as a (a.id)}<option value={a.konto}>{a.bezeichnung ?? ''}</option>{/each}</datalist>
    <label class="inline wide">{t('ledger.person')} <SearchSelect bind:value={adrId} options={addressOptions} empty="—" /></label>
    <label class="inline">{t('ledger.from_date')} <input type="date" bind:value={von} /></label>
    <label class="inline">{t('ledger.to_date')} <input type="date" bind:value={bis} /></label>
  </div>
  <p class="small muted">{t('ledger.sheet_intro')}</p>
  <section class="panel">
    {#if sheet}
      <h3>{sheet.konto} {sheet.bezeichnung ?? accName(sheet.konto)} <span class="small muted">{sheet.kontenrahmen}{#if sheet.typ} · {t(`ledger.type.${sheet.typ}`)}{/if}{#if sheet.adr_name} · {sheet.adr_name}{/if}</span></h3>
      <table class="data">
        <thead><tr>
          <th>{t('journal.number')}</th><th>{t('journal.doc_date')}</th><th>{t('ledger.counter')}</th>
          <th class="num">{t('journal.debit')}</th><th class="num">{t('journal.credit')}</th><th class="num">{t('journal.balance')}</th>
          <th>{t('journal.document')}</th><th>{t('journal.text')}</th>
        </tr></thead>
        <tbody>
          <tr class="sum"><td colspan="5">{t('ledger.opening')}{#if sheet.saldo_ab} <span class="small muted">({t('ledger.sheet_pl_from', { datum: date(sheet.saldo_ab) })})</span>{/if}</td><td class="num mono">{euro(sheet.anfangssaldo)}</td><td colspan="2"></td></tr>
          {#each sheet.zeilen as r (r.id)}
            <tr class:rev={r.storno_von_id}>
              <td class="mono">{r.buchungsnr}</td>
              <td class="mono">{date(r.belegdatum)}</td>
              <td class="mono"><button class="link mono" type="button" onclick={() => (konto = r.gegenkonto)}>{r.gegenkonto}</button></td>
              <td class="num mono">{r.soll != null ? euro(r.soll) : ''}</td>
              <td class="num mono">{r.haben != null ? euro(r.haben) : ''}</td>
              <td class="num mono">{euro(r.saldo)}</td>
              <td>{t(`journal.kind.${r.belegart}`)} <span class="mono">{r.belegnr ?? ''}</span></td>
              <td>{r.text ?? ''}</td>
            </tr>
          {/each}
        </tbody>
        <tfoot>
          <tr><td colspan="3">{t('ledger.sums')}</td><td class="num mono">{euro(sheet.summe_soll)}</td><td class="num mono">{euro(sheet.summe_haben)}</td><td class="num mono"><strong>{euro(sheet.endsaldo)}</strong></td><td colspan="2">{t('ledger.closing')}</td></tr>
        </tfoot>
      </table>
      <p class="small muted">{sheet.hinweis}</p>
    {:else}
      <p class="empty">{t('ledger.sheet_pick')}</p>
    {/if}
  </section>
{:else if mode === 'trial'}
  <div class="bar">
    <div class="seg" role="tablist">
      <button role="tab" aria-selected={per === 'month'} class:on={per === 'month'} onclick={() => (per = 'month')}>{t('ledger.month')}</button>
      <button role="tab" aria-selected={per === 'year'} class:on={per === 'year'} onclick={() => (per = 'year')}>{t('ledger.year')}</button>
    </div>
    {#if per === 'month'}<input type="month" bind:value={month} aria-label={t('ledger.month')} />{:else}<input type="number" class="narrow" bind:value={jahr} min="2000" max="2100" aria-label={t('ledger.year')} />{/if}
  </div>
  <section class="panel">
    {#if trial?.zeilen.length}
      <table class="data">
        <thead><tr>
          <th>{t('journal.account')}</th><th>{t('ledger.designation')}</th><th>{t('ledger.type_label')}</th>
          <th class="num">{t('ledger.opening')}</th><th class="num">{t('journal.debit')}</th><th class="num">{t('journal.credit')}</th><th class="num">{t('ledger.closing')}</th>
        </tr></thead>
        <tbody>
          {#each trial.zeilen as r (`${r.kontenrahmen}-${r.konto}`)}
            <tr>
              <td class="mono"><button class="link mono" type="button" onclick={() => openSheet(r.konto)}>{r.konto}</button> <span class="small muted">{r.kontenrahmen}</span></td>
              <td>{r.bezeichnung ?? ''}</td>
              <td class="small">{r.typ ? t(`ledger.type.${r.typ}`) : ''}</td>
              <td class="num mono">{euro(r.anfangssaldo)}</td>
              <td class="num mono">{euro(r.soll)}</td>
              <td class="num mono">{euro(r.haben)}</td>
              <td class="num mono"><strong>{euro(r.endsaldo)}</strong></td>
            </tr>
          {/each}
        </tbody>
        <tfoot><tr><td colspan="4">{t('ledger.sums')} {date(trial.von)} – {date(trial.bis)}</td><td class="num mono">{euro(trial.summe_soll)}</td><td class="num mono">{euro(trial.summe_haben)}</td><td></td></tr></tfoot>
      </table>
      <p class="small muted">{t('ledger.trial_hint')} {t('ledger.trial_no_carry')} {trial.hinweis}</p>
    {:else if trial}
      <p class="empty">{t('journal.empty')}</p>
    {/if}
  </section>
{:else if mode === 'euer'}
  <div class="bar">
    <label class="inline">{t('ledger.year')} <input type="number" class="narrow" bind:value={euerJahr} min="2000" max="2100" /></label>
    <span class="grow"></span>
    <button class="btn" onclick={csv} disabled={!euer}>{t('ledger.csv')}</button>
  </div>
  {#if euer}
    <p class="note" role="note"><strong>{euer.hinweis}</strong> · {euer.zeilen_hinweis}</p>
    <p class="small muted">{t('ledger.euer_intro')}</p>
    <p class="small muted">{t('ledger.euer_lines_few')}</p>
    {#each [['einnahme', euer.einnahmen, euer.summe_einnahmen], ['ausgabe', euer.ausgaben, euer.summe_ausgaben]] as [art, lines, total] (art)}
      <section class="panel">
        <h3>{t(`ledger.euer_${art}`)}</h3>
        {#if lines.length}
          <table class="data small">
            <thead><tr>
              <th>{t('journal.account')}</th><th>{t('ledger.designation')}</th><th>{t('ledger.euer_line')}</th>
              {#each months as m (m.periode)}<th class="num">{m.periode.slice(5)}</th>{/each}
              <th class="num">{t('ledger.sum')}</th>
            </tr></thead>
            <tbody>
              {#each lines as l (`${l.kontenrahmen}-${l.konto}`)}
                <tr>
                  <td class="mono">{l.konto}</td>
                  <td>{l.bezeichnung ?? ''}</td>
                  <td><button class="link" type="button" onclick={() => editLine(l)} title={t('ledger.euer_line_edit')}>{l.euer_zeile ?? t('ledger.euer_no_line')}</button></td>
                  {#each months as m (m.periode)}<td class="num mono">{l.monate[m.periode] ? euro(l.monate[m.periode]) : ''}</td>{/each}
                  <td class="num mono"><strong>{euro(l.betrag)}</strong></td>
                </tr>
              {/each}
            </tbody>
            <tfoot><tr><td colspan="3">{t('ledger.sum')}</td>{#each months as m (m.periode)}<td class="num mono">{euro(art === 'einnahme' ? m.einnahmen : m.ausgaben)}</td>{/each}<td class="num mono"><strong>{euro(total)}</strong></td></tr></tfoot>
          </table>
        {:else}
          <p class="empty">{t('ledger.euer_none')}</p>
        {/if}
      </section>
    {/each}
    <section class="panel">
      <table class="data small">
        <tbody>
          <tr><td>{t('ledger.euer_einnahme')}</td><td class="num mono">{euro(euer.summe_einnahmen)}</td></tr>
          <tr><td>{t('ledger.euer_ausgabe')}</td><td class="num mono">{euro(euer.summe_ausgaben)}</td></tr>
          <tr class="sum"><td><strong>{t(Number(euer.ergebnis) < 0 ? 'ledger.euer_loss' : 'ledger.euer_result')}</strong></td><td class="num mono"><strong>{euro(euer.ergebnis)}</strong></td></tr>
        </tbody>
      </table>
      <h3>{t('ledger.euer_lines')}</h3>
      <table class="data small">
        <tbody>
          {#each ['einnahme', 'ausgabe'] as art (art)}
            {#each lineSums(art) as z (`${art}-${z.zeile}`)}
              <tr><td>{t(`ledger.euer_${art}`)}</td><td>{z.zeile}</td><td class="num mono">{euro(z.betrag)}</td></tr>
            {/each}
          {/each}
        </tbody>
      </table>
      {#if euer.nicht_erfasst.length}
        <h3>{t('ledger.euer_neutral')}</h3>
        <table class="data small">
          <tbody>
            {#each euer.nicht_erfasst as n (`${n.art}-${n.kontenrahmen}-${n.konto}`)}
              <tr><td>{t(`ledger.neutral.${n.art}`)}</td><td class="mono">{n.konto}</td><td>{n.bezeichnung ?? ''}</td><td class="num mono">{euro(n.betrag)}</td><td class="small muted">{t('ledger.bookings_n', { n: n.buchungen })}</td></tr>
            {/each}
          </tbody>
        </table>
      {/if}
      {#each euer.warnungen as w}<p class="small warn">⚠ {w}</p>{/each}
    </section>
  {/if}
{:else if mode === 'periods'}
  <section class="panel">
    <p class="small muted">{t('ledger.periods_intro')}</p>
    {#if status}
      <p>{t('ledger.lock_mode')}: <strong>{status.art ? (status.art.art === 'automatisch' ? t('ledger.lock_auto', { n: status.art.frist_tage }) : t('ledger.lock_manual')) : t('ledger.lock_none')}</strong></p>
      <p>{t('ledger.locked_until')}: <strong class="mono">{status.letzte ?? '—'}</strong></p>
      {#if status.warnung}<p class="warn" role="alert">⚠ {status.warnung}</p>{/if}
      {#if status.faellig.length}<p class="small">{t('ledger.due', { list: status.faellig.join(', ') })}</p>{/if}
      {#if status.auto_hinweis}<p class="small warn" role="status">ⓘ {status.auto_hinweis}</p>{/if}
      <p>
        <button class="btn danger" onclick={lock} disabled={!status.art || !status.naechste_moeglich || locking}>{t('ledger.lock_button', { periode: status.naechste ?? '' })}</button>
        {#if !status.naechste_moeglich}<span class="small muted">{t('ledger.lock_not_yet', { periode: status.naechste ?? '' })}</span>{/if}
      </p>
      {#if status.festgeschrieben.length}
        <h3>{t('ledger.locked_list')}</h3>
        <table class="data small">
          <tbody>
            {#each [...status.festgeschrieben].reverse().slice(0, 24) as l (l.periode)}
              <tr><td class="mono">{l.periode}</td><td class="small muted">{dateTime(l.am)}</td><td class="small">{l.von ?? ''}</td></tr>
            {/each}
          </tbody>
        </table>
      {/if}
    {/if}
  </section>
{/if}

<style>
  .bar { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .inline { display: inline-flex; gap: var(--s2); align-items: center; }
  .inline.wide { min-width: 18em; }
  .narrow { width: 8em; }
  .grow { flex: 1; }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 6px var(--s3); cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; font-weight: 700; }
  .note { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--line-2); background: var(--silk); margin: 0; }
  tr.rev td { color: var(--ink-2); font-style: italic; }
  tr.sum td { font-weight: 600; }
  tfoot td { font-weight: 600; border-top: 1px solid var(--line-2); }
  .warn { color: var(--amber-ink, #8a5a00); }
  .muted { color: var(--ink-2); }
  h3 { margin: var(--s2) 0; }
  .link { border: 0; background: none; padding: 0; color: var(--copper); cursor: pointer; font: inherit; text-align: left; }
  p.small { margin: 0; }
</style>
