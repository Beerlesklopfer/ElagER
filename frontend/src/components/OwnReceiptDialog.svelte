<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Own receipt (Eigenbeleg: the original of one expense is missing) or contribution in
  // kind (Einlagebeleg: goods bought privately, private receipts as attachments). The
  // server renders the PDF and stores a document with status neu; release as usual.
  import Modal from './Modal.svelte';
  import SearchSelect from './SearchSelect.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { euro } from '../lib/format.js';
  import { fail } from '../lib/toast.svelte.js';
  import { lookups } from '../lib/lookups.svelte.js';
  import { decInput, localToday } from '../lib/sales.js';
  import { EXPENSE_CASES, ownLines, suggestionLine } from '../lib/incoming.js';

  // kind: 'eigenbeleg' | 'einlagebeleg'; oncreated(doc) after the server stored it
  let { open = $bindable(false), kind = 'eigenbeleg', oncreated = () => {} } = $props();
  const uid = Math.random().toString(36).slice(2, 8);
  const deposit = $derived(kind === 'einlagebeleg');

  let f = $state(null);
  let rows = $state([]);
  let files = $state([]);
  let projects = $state([]);
  let busy = $state(false);
  const blank = () => ({ bezeichnung: '', menge: '1', einzelpreis: '', verkaeufer: '', kaufdatum: '', bauteilvariante_id: null });

  $effect(() => {
    if (!open) return;
    f = { belegdatum: localToday(), adr_id: null, name: '', grund: '', projekt_id: '', buchungsfall: kind === 'einlagebeleg' ? 'wareneingang' : '', zahlungsart: 'kasse', bezahlt_am: '', text: '' };
    rows = [blank()];
    files = [];
    suggestions = null;
    api.get('/projects').then((p) => (projects = p)).catch(() => (projects = []));
  });

  const addressOptions = $derived(lookups.addresses.filter((a) => !Number(a.gesperrt)).map((a) => ({ value: a.id, label: a.bezeichnung, hint: a.ort ?? '' })));
  const lines = $derived(ownLines(rows, decInput, deposit));

  // ---- proposals from stock movements (contribution) ----
  let suggestions = $state(null);
  async function loadSuggestions() {
    try { suggestions = await api.get(`/sales/incoming/deposit-suggestions${qs({ projekt_id: f.projekt_id || '' })}`); } catch (e) { fail(e); }
  }
  function take(s) {
    const empty = rows.length === 1 && !rows[0].bezeichnung.trim();
    rows = [...(empty ? [] : rows), suggestionLine(s)];
  }
  // in this form or already in a contribution (s.eingelegt = its number)
  const taken = (s) => !!s.eingelegt || rows.some((r) => r.bewegung_id === s.bewegung_id);

  function pickFiles(e) {
    files = [...files, ...Array.from(e.currentTarget.files ?? [])];
    e.currentTarget.value = '';
  }

  async function submit(e) {
    e.preventDefault();
    if (busy) return;
    if (!lines || !lines.positionen.length) { fail(new Error(t('own.bad_lines'))); return; }
    const body = {
      art: kind, confirm: true, belegdatum: f.belegdatum || null, adr_id: f.adr_id || null,
      positionen: lines.positionen, brutto: lines.summe, projekt_id: f.projekt_id ? Number(f.projekt_id) : null,
      buchungsfall: f.buchungsfall || null, text: f.text.trim() || null,
    };
    if (!deposit) Object.assign(body, { name: f.adr_id ? null : f.name.trim() || null, grund: f.grund.trim() || null, zahlungsart: f.zahlungsart || null, bezahlt_am: f.zahlungsart ? f.bezahlt_am || null : null });
    const fd = new FormData();
    fd.append('felder', JSON.stringify(body));
    for (const file of files) fd.append('anhang', file, file.name);
    busy = true;
    try {
      // the dialog is the confirmation: its button creates the document (nothing is booked yet)
      const d = await api.uploadForm('/sales/incoming/own', fd);
      open = false;
      oncreated(d);
    } catch (err) { fail(err); } finally { busy = false; }
  }
</script>

<Modal bind:open title={t(deposit ? 'own.deposit_title' : 'own.own_title')} width={820}>
  {#if f}
    <form id={`own-${uid}`} class="form" onsubmit={submit}>
      <p class="small note">{t(deposit ? 'own.deposit_intro' : 'own.own_intro')}</p>
      <div class="grid">
        <label class="field">{t(deposit ? 'own.deposit_date' : 'incoming.doc_date')}<input type="date" bind:value={f.belegdatum} max={localToday()} required /></label>
        <label class="field">{t('result.project')}
          <select bind:value={f.projekt_id}>
            <option value="">—</option>
            {#each projects as p (p.id)}<option value={String(p.id)}>{p.bezeichnung}</option>{/each}
          </select>
        </label>
        <label class="field wide">{t(deposit ? 'own.owner' : 'own.partner')}
          <SearchSelect bind:value={f.adr_id} options={addressOptions} empty="—" />
        </label>
        {#if !deposit && !f.adr_id}<label class="field wide">{t('own.partner_free')}<input bind:value={f.name} maxlength="150" /></label>{/if}
        {#if deposit && !f.adr_id}<p class="small warn wide">{t('own.owner_needed')}</p>{/if}
        {#if !deposit}<label class="field wide">{t('own.reason')}<input bind:value={f.grund} maxlength="500" required /></label>{/if}
        <label class="field">{t('incoming.case_label')}
          <select bind:value={f.buchungsfall} required={!deposit}>
            {#if !deposit}<option value="">—</option>{/if}
            {#each EXPENSE_CASES as c}<option value={c}>{t(`incoming.case.${c}`)}</option>{/each}
          </select>
        </label>
        {#if deposit}
          <p class="small muted">{t('own.deposit_booking')}</p>
        {:else}
          <label class="field">{t('incoming.paid_already')}
            <select bind:value={f.zahlungsart}>
              <option value="">{t('incoming.open_payable')}</option>
              <option value="bank">{t('sales.pay_bank')}</option>
              <option value="kasse">{t('sales.pay_cash')}</option>
              <option value="paypal">{t('sales.pay_paypal')}</option>
              <option value="privat">{t('incoming.pay_private')}</option>
            </select>
          </label>
          {#if f.zahlungsart}<label class="field">{t('sales.paid_on')}<input type="date" bind:value={f.bezahlt_am} placeholder={f.belegdatum} /></label>{/if}
        {/if}
        <label class="field wide">{t('journal.text')}<input bind:value={f.text} maxlength="250" placeholder={t(deposit ? 'own.deposit_text' : 'own.own_text')} /></label>
      </div>

      <h4>{t('own.lines')}</h4>
      <table class="data small lines">
        <thead><tr>
          <th>{t('own.line_name')}</th>
          {#if deposit}<th>{t('own.line_seller')}</th><th>{t('own.line_bought')}</th>{/if}
          <th class="num">{t('own.line_qty')}</th><th class="num">{t(deposit ? 'own.line_value' : 'own.line_price')}</th><th></th>
        </tr></thead>
        <tbody>
          {#each rows as r, i (i)}
            <tr>
              <td><input bind:value={r.bezeichnung} maxlength="250" aria-label={t('own.line_name')} />{#if r.lager_datum}<div class="small muted">{t('own.stock_date', { datum: r.lager_datum })}</div>{/if}</td>
              {#if deposit}
                <td><input bind:value={r.verkaeufer} maxlength="150" aria-label={t('own.line_seller')} /></td>
                <td><input type="date" bind:value={r.kaufdatum} aria-label={t('own.line_bought')} /></td>
              {/if}
              <td class="num"><input class="n" bind:value={r.menge} inputmode="decimal" aria-label={t('own.line_qty')} /></td>
              <td class="num"><input class="n" bind:value={r.einzelpreis} inputmode="decimal" aria-label={t(deposit ? 'own.line_value' : 'own.line_price')} /></td>
              <td><button class="btn small" type="button" onclick={() => (rows = rows.filter((_, j) => j !== i))} disabled={rows.length === 1} aria-label={t('common.delete')}>✕</button></td>
            </tr>
          {/each}
        </tbody>
        <tfoot><tr>
          <td colspan={deposit ? 4 : 2}><button class="btn small" type="button" onclick={() => (rows = [...rows, blank()])}>{t('own.add_line')}</button></td>
          <td class="num mono"><strong>{lines ? euro(lines.summe) : '–'}</strong></td><td></td>
        </tr></tfoot>
      </table>
      {#if !lines}<p class="small warn">{t('own.bad_lines')}</p>{/if}

      {#if deposit}
        <div class="row">
          <button class="btn small" type="button" onclick={loadSuggestions}>{t('own.from_stock')}</button>
          <span class="small muted">{t('own.from_stock_hint')}</span>
        </div>
        {#if suggestions}
          {#if suggestions.length}
            <table class="data small">
              <tbody>
                {#each suggestions as s (s.bewegung_id)}
                  <tr>
                    <td class="mono">{s.datum ?? ''}</td><td>{s.bezeichnung}{#if s.kiste}<div class="small muted">{s.kiste}</div>{/if}</td>
                    <td class="num mono">{s.art === 'abgang' ? '−' : '+'}{s.menge}</td><td class="small">{s.grund ?? ''}</td>
                    <td>{#if s.eingelegt}<span class="small muted">{t('own.deposited', { nr: s.eingelegt })}</span>{:else}<button class="btn small" type="button" onclick={() => take(s)} disabled={taken(s)}>{t('own.take')}</button>{/if}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {:else}
            <p class="small muted">{t('own.no_suggestions')}</p>
          {/if}
        {/if}
        <h4>{t('own.attachments')}</h4>
        <input type="file" multiple accept=".pdf,application/pdf,image/*" onchange={pickFiles} aria-label={t('own.attachments')} />
        {#if files.length}
          <ul class="files">
            {#each files as file, i (i)}<li>{file.name} <button class="btn small" type="button" onclick={() => (files = files.filter((_, j) => j !== i))} aria-label={t('common.delete')}>✕</button></li>{/each}
          </ul>
        {/if}
        <p class="small muted">{t('own.attachments_hint')}</p>
      {/if}
      <p class="small muted">{t('own.hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`own-${uid}`} disabled={busy || !lines || (deposit && !f?.adr_id)}>{t('own.create')}</button>
  {/snippet}
</Modal>

<style>
  .grid { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s2) var(--s3); }
  .wide { grid-column: 1 / -1; }
  .note { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--line-2); background: var(--silk); }
  .lines input { width: 100%; }
  .lines input.n { max-width: 7em; text-align: right; }
  .row { display: flex; gap: var(--s3); align-items: center; margin-top: var(--s2); }
  .files { margin: var(--s1, 4px) 0; padding-left: 1.2em; }
  .warn { color: var(--amber-ink, #8a5a00); }
  .muted { color: var(--ink-2); }
  h4 { margin: var(--s3) 0 var(--s1, 4px); }
</style>
