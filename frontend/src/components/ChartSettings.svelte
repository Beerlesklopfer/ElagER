<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Einstellungen → Kontenrahmen (J7, v48): every account of a chart with
  // search and filters, editing (designation, type, EÜR line, the flag
  // "Steuerberater prüft", active), own accounts, deactivate instead of
  // delete, the booking-case mapping (elager_konto_zuordnung), the sync with
  // the shipped template and CSV export/import – both with a preview first.
  // The server checks every rule again (domain::chart).
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { emptyFilter, filterAccounts, distinct, deletable, changes } from '../lib/chart.js';
  import Modal from './Modal.svelte';

  const TYPES = ['aktiv', 'passiv', 'ertrag', 'aufwand'];
  const STEP = 300;

  let mapping = $state(null);
  let chart = $state('');
  let accounts = $state(null);
  let error = $state('');
  let filter = $state(emptyFilter());
  let shown = $state(STEP);

  async function loadMapping() {
    try {
      mapping = await api.get('/company/accounts');
      const charts = mapping.kontenrahmen ?? [];
      if (!chart || !charts.includes(chart)) chart = charts.includes(mapping.aktuell) ? mapping.aktuell : (charts[0] ?? 'SKR03');
    } catch (e) { error = e.message; }
  }
  async function loadAccounts() {
    if (!chart) return;
    try { accounts = await api.get(`/sales/accounts${qs({ kontenrahmen: chart, limit: 10000 })}`); error = ''; } catch (e) { error = e.message; accounts = []; }
  }
  loadMapping();
  $effect(() => { if (chart) { shown = STEP; loadAccounts(); } });

  const list = $derived(filterAccounts(accounts, filter));
  const lines = $derived(distinct(accounts, 'euer_zeile'));
  const origins = $derived(distinct(accounts, 'quelle'));
  const classes = $derived(distinct(accounts, 'klasse'));
  const filtered = $derived(Object.entries(filter).some(([, v]) => v !== ''));
  const caseLabel = (b) => mapping?.buchungsfaelle?.find((c) => c.buchungsfall === b)?.bezeichnung ?? b;
  const typeLabel = (x) => (x ? t(`ledger.type.${x}`) : '–');
  const field = (f) => t(`chart.field.${f}`);
  const ORIGINS = ['scka', 'gnucash', 'elager', 'eigen', 'zuordnung', 'import', 'nutzer'];
  const originLabel = (x) => (ORIGINS.includes(x) ? t(`chart.origin.${x}`) : x);
  const yn = (v) => (v === '1' ? t('common.yes') : v === '0' ? t('common.no') : v);
  function refresh(a) {
    const i = accounts?.findIndex((x) => x.id === a.id) ?? -1;
    if (i >= 0) accounts[i] = a;
  }

  // ---- edit ----
  let editOpen = $state(false);
  let cur = $state(null);
  let form = $state({});
  function edit(a) {
    cur = a;
    form = { bezeichnung: a.bezeichnung ?? '', typ: a.typ ?? '', euer_zeile: a.euer_zeile ?? '', stb_pruefen: a.stb_pruefen, aktiv: a.aktiv };
    editOpen = true;
  }
  async function save(e) {
    e?.preventDefault();
    const body = changes(cur, form);
    if (!Object.keys(body).length) { editOpen = false; return; }
    if ('typ' in body && cur.bebucht) {
      if (!(await ask({ title: t('chart.type_booked_title'), text: t('chart.type_booked', { konto: cur.konto }), danger: true }))) return;
      body.typ_bestaetigt = true;
    }
    try {
      const a = await api.put(`/sales/accounts/${cur.id}`, body);
      refresh(a);
      editOpen = false;
      toast(t('common.saved'));
    } catch (err) { fail(err); }
  }
  async function remove() {
    if (!(await ask({ title: t('chart.delete'), text: t('chart.delete_q', { konto: cur.konto }), danger: true }))) return;
    try {
      await api.del(`/sales/accounts/${cur.id}`);
      accounts = accounts.filter((x) => x.id !== cur.id);
      editOpen = false;
      toast(t('chart.deleted'));
    } catch (err) { fail(err); }
  }

  // ---- new own account ----
  let newOpen = $state(false);
  let nf = $state({});
  function openNew() {
    nf = { konto: '', bezeichnung: '', typ: '', euer_zeile: '', stb_pruefen: false };
    newOpen = true;
  }
  async function create(e) {
    e.preventDefault();
    try {
      const a = await api.post('/sales/accounts', { ...nf, kontenrahmen: chart, typ: nf.typ || null, euer_zeile: nf.euer_zeile || null });
      accounts = [...accounts, a].sort((x, y) => x.konto.localeCompare(y.konto));
      newOpen = false;
      toast(t('chart.created', { konto: a.konto }));
    } catch (err) { fail(err); }
  }

  // ---- mapping of the booking cases ----
  const rows = $derived((mapping?.konten ?? []).filter((k) => k.kontenrahmen === chart));
  const nameOf = (k) => accounts?.find((a) => a.konto === k)?.bezeichnung ?? '';
  const active = $derived((accounts ?? []).filter((a) => a.aktiv));
  let edits = $state({});
  async function saveMapping(k) {
    const konto = (edits[k.id] ?? k.konto ?? '').trim();
    try {
      await api.post('/company/accounts', { kontenrahmen: k.kontenrahmen, buchungsfall: k.buchungsfall, konto });
      delete edits[k.id];
      await loadMapping();
      await loadAccounts();
      toast(t('common.saved'));
    } catch (e) { fail(e); }
  }
  let nr = $state({ kontenrahmen: '', buchungsfall: '', konto: '', bezeichnung: '' });
  async function addMapping(e) {
    e.preventDefault();
    try {
      const r = await api.post('/company/accounts', { ...nr, kontenrahmen: nr.kontenrahmen || chart });
      nr = { kontenrahmen: '', buchungsfall: '', konto: '', bezeichnung: '' };
      await loadMapping();
      chart = r.kontenrahmen;
      await loadAccounts();
      toast(t('common.saved'));
    } catch (e2) { fail(e2); }
  }
  let mapReport = $state(null);
  let lastMapCsv = '';
  async function importMapping(ev, overwrite = false) {
    try {
      if (ev) {
        const f = ev.currentTarget.files?.[0];
        ev.currentTarget.value = '';
        if (!f) return;
        lastMapCsv = await f.text();
      }
      mapReport = await api.post('/company/accounts/import', { csv: lastMapCsv, overwrite, dry_run: false });
      await loadMapping();
      await loadAccounts();
    } catch (e) { fail(e); }
  }

  // ---- template sync ----
  let syncOpen = $state(false);
  let syncPv = $state(null);
  let take = $state({});
  let syncType = $state(false);
  let busy = $state(false);
  async function syncPreview() {
    busy = true;
    try {
      syncPv = await api.post('/sales/accounts/sync', { kontenrahmen: chart, uebernehmen: Object.keys(take).filter((k) => take[k]), typ_bestaetigt: syncType });
      syncOpen = true;
    } catch (e) { fail(e); } finally { busy = false; }
  }
  function openSync() { take = {}; syncType = false; syncPreview(); }
  async function syncApply() {
    busy = true;
    try {
      const r = await api.post('/sales/accounts/sync', { kontenrahmen: chart, anwenden: true, uebernehmen: Object.keys(take).filter((k) => take[k]), typ_bestaetigt: syncType });
      syncOpen = false;
      toast(t('chart.sync_done', { neu: r.neu.length, akt: r.aktualisiert.length }));
      await loadAccounts();
    } catch (e) { fail(e); } finally { busy = false; }
  }
  const keptAccounts = $derived([...new Set((syncPv?.behalten ?? []).map((d) => d.konto))]);

  // ---- CSV ----
  async function exportCsv() {
    try {
      const res = await api.raw(`/sales/accounts/export${qs({ kontenrahmen: chart })}`);
      const a = document.createElement('a');
      a.href = URL.createObjectURL(await res.blob());
      a.download = `kontenrahmen-${chart.toLowerCase()}.csv`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    } catch (e) { fail(e); }
  }
  let impOpen = $state(false);
  let impPv = $state(null);
  let impCsv = '';
  let impType = $state(false);
  async function importPreview(ev) {
    try {
      if (ev) {
        const f = ev.currentTarget.files?.[0];
        ev.currentTarget.value = '';
        if (!f) return;
        impCsv = await f.text();
        impType = false;
      }
      impPv = await api.post('/sales/accounts/import', { csv: impCsv, dry_run: true, typ_bestaetigt: impType });
      impOpen = true;
    } catch (e) { fail(e); }
  }
  async function importApply() {
    busy = true;
    try {
      const r = await api.post('/sales/accounts/import', { csv: impCsv, dry_run: false, typ_bestaetigt: impType });
      impOpen = false;
      toast(t('chart.import_done', { neu: r.neu.length, geaendert: r.geaendert.length }));
      await loadAccounts();
    } catch (e) { fail(e); } finally { busy = false; }
  }
</script>

{#if error && !accounts}<p class="error">{error}</p>
{:else if !mapping}<p class="empty">{t('common.loading')}</p>
{:else}
<section class="panel">
  <header class="bar">
    <h2>{t('chart.title')}</h2>
    <label class="inline">{t('company.chart')}
      <select bind:value={chart}>{#each mapping.kontenrahmen as c}<option value={c}>{c}</option>{/each}</select></label>
    <button class="btn small" type="button" onclick={openNew}>{t('chart.new')}</button>
    <button class="btn small" type="button" onclick={openSync} disabled={busy}>{t('chart.sync')}</button>
    <button class="btn small" type="button" onclick={exportCsv}>{t('chart.export')}</button>
    <label class="btn small">{t('chart.import')}<input type="file" accept=".csv,text/csv" hidden onchange={(e) => importPreview(e)} /></label>
  </header>
  <p class="muted small">{t('chart.intro')}</p>
  <p class="note">{t('company.accounts_adviser')}</p>

  <div class="filters">
    <input type="search" bind:value={filter.q} placeholder={t('chart.search')} aria-label={t('chart.search')} />
    <label class="inline">{t('chart.col.type')}
      <select bind:value={filter.typ}><option value="">{t('chart.all')}</option>{#each TYPES as x}<option value={x}>{typeLabel(x)}</option>{/each}<option value="-">{t('chart.none')}</option></select></label>
    <label class="inline">{t('chart.col.class')}
      <select bind:value={filter.klasse}><option value="">{t('chart.all')}</option>{#each classes as x}<option value={String(x)}>{x}</option>{/each}</select></label>
    <label class="inline">{t('chart.col.line')}
      <select bind:value={filter.zeile}><option value="">{t('chart.all')}</option><option value="-">{t('chart.none')}</option>{#each lines as x}<option value={x}>{x}</option>{/each}</select></label>
    <label class="inline">{t('chart.col.origin')}
      <select bind:value={filter.herkunft}><option value="">{t('chart.all')}</option>{#each origins as x}<option value={x}>{originLabel(x)}</option>{/each}</select></label>
    <label class="inline">{t('chart.col.booked')}
      <select bind:value={filter.bebucht}><option value="">{t('chart.all')}</option><option value="ja">{t('common.yes')}</option><option value="nein">{t('common.no')}</option></select></label>
    <label class="inline">{t('chart.col.status')}
      <select bind:value={filter.aktiv}><option value="">{t('chart.all')}</option><option value="ja">{t('chart.active')}</option><option value="nein">{t('chart.inactive')}</option></select></label>
    <label class="inline">{t('chart.adviser')}
      <select bind:value={filter.pruefen}><option value="">{t('chart.all')}</option><option value="ja">{t('common.yes')}</option><option value="nein">{t('common.no')}</option></select></label>
    {#if filtered}<button class="btn small" type="button" onclick={() => (filter = emptyFilter())}>{t('chart.reset')}</button>{/if}
  </div>

  {#if !accounts}<p class="empty">{t('common.loading')}</p>
  {:else}
    <p class="small muted">{t('chart.count', { n: list.length, all: accounts.length })}</p>
    <div class="scroll">
      <table class="data">
        <thead><tr>
          <th>{t('company.account')}</th><th>{t('chart.col.name')}</th><th>{t('chart.col.type')}</th><th>{t('chart.col.class')}</th>
          <th>{t('chart.col.line')}</th><th>{t('chart.col.origin')}</th><th>{t('chart.col.cases')}</th><th>{t('chart.col.booked')}</th>
        </tr></thead>
        <tbody>
          {#each list.slice(0, shown) as a (a.id)}
            <tr class:off={!a.aktiv} onclick={() => edit(a)} tabindex="0" onkeydown={(e) => { if (e.key === 'Enter') edit(a); }}>
              <td class="mono">{a.konto}</td>
              <td>{a.bezeichnung ?? ''}
                {#if a.stb_pruefen}<span class="chip warn" title={t('chart.adviser_hint')}>{t('chart.adviser')}</span>{/if}
                {#if !a.aktiv}<span class="chip">{t('chart.inactive')}</span>{/if}
                {#if a.geaendert?.length}<span class="chip" title={a.geaendert.map(field).join(', ')}>{t('chart.changed')}</span>{/if}
              </td>
              <td>{typeLabel(a.typ)}</td>
              <td class="num">{a.klasse ?? ''}</td>
              <td class="small">{a.euer_zeile ?? ''}</td>
              <td class="small">{a.quelle ? originLabel(a.quelle) : ''}</td>
              <td class="small mono">{a.buchungsfaelle.join(', ')}</td>
              <td>{a.bebucht ? t('common.yes') : ''}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    {#if list.length > shown}<button class="btn small" type="button" onclick={() => (shown += STEP)}>{t('chart.more', { n: list.length - shown })}</button>{/if}
  {/if}
</section>

<section class="panel">
  <header class="bar">
    <h2>{t('company.accounts')}</h2>
    <label class="btn small">{t('company.import_csv')}<input type="file" accept=".csv,text/csv" hidden onchange={(e) => importMapping(e)} /></label>
  </header>
  <p class="muted small">{t('chart.mapping_intro')}</p>
  <datalist id="chart-active-accounts">{#each active as a (a.id)}<option value={a.konto}>{a.bezeichnung ?? ''}</option>{/each}</datalist>
  <table class="data">
    <thead><tr><th>{t('company.case')}</th><th>{t('company.account')}</th><th>{t('chart.account_name')}</th><th></th></tr></thead>
    <tbody>
      {#each rows as k (k.id)}
        <tr>
          <td>{caseLabel(k.buchungsfall)}<div class="muted small mono">{k.buchungsfall}</div></td>
          <td><input class="mono acc" type="text" inputmode="numeric" maxlength="8" list="chart-active-accounts" value={edits[k.id] ?? k.konto ?? ''} oninput={(e) => (edits[k.id] = e.currentTarget.value)} aria-label={t('company.account')} /></td>
          <td class="small">{nameOf(edits[k.id] ?? k.konto)}</td>
          <td>{#if edits[k.id] !== undefined}<button class="btn small" type="button" onclick={() => saveMapping(k)}>{t('common.save')}</button>{/if}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  <form class="addrow" onsubmit={addMapping}>
    <input type="text" bind:value={nr.kontenrahmen} placeholder={chart} maxlength="20" aria-label={t('company.chart')} />
    <input type="text" class="mono" bind:value={nr.buchungsfall} required placeholder="erloese_19" maxlength="40" aria-label={t('company.case')} />
    <input type="text" class="mono" bind:value={nr.konto} placeholder="8400" maxlength="8" list="chart-active-accounts" aria-label={t('company.account')} />
    <input type="text" bind:value={nr.bezeichnung} placeholder={t('common.description')} maxlength="150" />
    <button class="btn small" type="submit">{t('company.add_account')}</button>
  </form>
  <span class="hint">{t('company.add_account_hint')}</span>
  {#if mapReport}
    <div class="report">
      <p>{t('company.import_result', { neu: mapReport.angelegt.length, gleich: mapReport.unveraendert, ueber: mapReport.ueberschrieben.length, konflikte: mapReport.konflikte.length })}</p>
      {#if mapReport.konflikte.length}
        <table class="data">
          <thead><tr><th>{t('company.chart')}</th><th>{t('company.case')}</th><th>{t('company.account_old')}</th><th>{t('company.account_new')}</th></tr></thead>
          <tbody>{#each mapReport.konflikte as c}<tr><td>{c.kontenrahmen}</td><td class="mono">{c.buchungsfall}</td><td class="mono">{c.konto_alt ?? '–'}</td><td class="mono">{c.konto_neu ?? '–'}</td></tr>{/each}</tbody>
        </table>
        <button class="btn small danger" type="button" onclick={() => importMapping(null, true)}>{t('company.import_overwrite')}</button>
      {/if}
    </div>
  {/if}
</section>
{/if}

<Modal bind:open={editOpen} title={cur ? `${cur.konto} ${cur.bezeichnung ?? ''}` : ''} width={560} name="chart-edit">
  {#if cur}
    <form id="chart-edit-form" class="grid" onsubmit={save}>
      <label class="field">{t('chart.col.name')}<input type="text" bind:value={form.bezeichnung} required maxlength="250" /></label>
      <label class="field">{t('chart.col.type')}
        <select bind:value={form.typ}><option value="">{t('chart.none')}</option>{#each TYPES as x}<option value={x}>{typeLabel(x)}</option>{/each}</select>
        {#if cur.bebucht}<span class="hint">{t('chart.type_booked_hint')}</span>{/if}</label>
      <label class="field">{t('chart.col.line')}<input type="text" bind:value={form.euer_zeile} maxlength="150" list="chart-lines" /></label>
      <datalist id="chart-lines">{#each lines as x}<option value={x}></option>{/each}</datalist>
      <label class="field check"><span><input type="checkbox" bind:checked={form.stb_pruefen} /> {t('chart.adviser_hint')}</span></label>
      <label class="field check"><span><input type="checkbox" bind:checked={form.aktiv} /> {t('chart.active_hint')}</span></label>
      <dl class="small">
        <dt>{t('chart.col.origin')}</dt><dd>{cur.quelle ? originLabel(cur.quelle) : '–'}{cur.vorlage ? ` · ${t('chart.from_template')}` : ''}</dd>
        <dt>{t('chart.col.cases')}</dt><dd class="mono">{cur.buchungsfaelle.join(', ') || '–'}</dd>
        <dt>{t('chart.col.booked')}</dt><dd>{cur.bebucht ? t('common.yes') : t('common.no')}</dd>
        {#if cur.geaendert?.length}<dt>{t('chart.changed')}</dt><dd>{cur.geaendert.map(field).join(', ')}</dd>{/if}
      </dl>
      <p class="hint">{t('chart.rename_hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    {#if deletable(cur)}<button class="btn danger" type="button" onclick={remove}>{t('chart.delete')}</button>{/if}
    <button class="btn" type="button" onclick={() => (editOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="chart-edit-form">{t('common.save')}</button>
  {/snippet}
</Modal>

<Modal bind:open={newOpen} title={t('chart.new_title', { chart })} width={520} name="chart-new">
  <form id="chart-new-form" class="grid" onsubmit={create}>
    <label class="field">{t('company.account')}<input class="mono" type="text" inputmode="numeric" bind:value={nf.konto} required maxlength="8" /><span class="hint">{t('chart.number_hint')}</span></label>
    <label class="field">{t('chart.col.name')}<input type="text" bind:value={nf.bezeichnung} required maxlength="250" /></label>
    <label class="field">{t('chart.col.type')}
      <select bind:value={nf.typ}><option value="">{t('chart.none')}</option>{#each TYPES as x}<option value={x}>{typeLabel(x)}</option>{/each}</select></label>
    <label class="field">{t('chart.col.line')}<input type="text" bind:value={nf.euer_zeile} maxlength="150" list="chart-lines-new" /></label>
    <datalist id="chart-lines-new">{#each lines as x}<option value={x}></option>{/each}</datalist>
    <label class="field check"><span><input type="checkbox" bind:checked={nf.stb_pruefen} /> {t('chart.adviser_hint')}</span></label>
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (newOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="chart-new-form">{t('chart.create')}</button>
  {/snippet}
</Modal>

<Modal bind:open={syncOpen} title={t('chart.sync_title', { chart })} width={820} name="chart-sync">
  {#if syncPv}
    <p class="small muted">{t('chart.sync_intro')}</p>
    <p>{t('chart.sync_summary', { neu: syncPv.neu.length, akt: syncPv.aktualisiert.length, beh: syncPv.behalten.length, typ: syncPv.typ_bebucht.length, gleich: syncPv.unveraendert })}</p>
    {#if syncPv.neu.length}
      <h3>{t('chart.sync_new')}</h3>
      <ul class="small">{#each syncPv.neu as r}<li><span class="mono">{r.konto}</span> {r.bezeichnung ?? ''}</li>{/each}</ul>
    {/if}
    {#if syncPv.aktualisiert.length}
      <h3>{t('chart.sync_updated')}</h3>
      <table class="data small"><tbody>{#each syncPv.aktualisiert as d}<tr><td class="mono">{d.konto}</td><td>{field(d.feld)}</td><td>{yn(d.wert) ?? '–'}</td><td>→ {yn(d.neu) ?? '–'}</td></tr>{/each}</tbody></table>
    {/if}
    {#if syncPv.behalten.length}
      <h3>{t('chart.sync_kept')}</h3>
      <p class="hint">{t('chart.sync_kept_hint')}</p>
      <table class="data small"><tbody>{#each syncPv.behalten as d}<tr><td class="mono">{d.konto}</td><td>{field(d.feld)}</td><td>{yn(d.wert) ?? '–'}</td><td>{t('chart.template')}: {yn(d.neu) ?? '–'}</td></tr>{/each}</tbody></table>
      <div class="takes">{#each keptAccounts as k}<label class="small"><input type="checkbox" bind:checked={take[k]} /> {t('chart.take', { konto: k })}</label>{/each}</div>
    {/if}
    {#if syncPv.typ_bebucht.length}
      <h3>{t('chart.sync_type')}</h3>
      <table class="data small"><tbody>{#each syncPv.typ_bebucht as d}<tr><td class="mono">{d.konto}</td><td>{typeLabel(d.wert)}</td><td>→ {typeLabel(d.neu)}</td></tr>{/each}</tbody></table>
      <label class="small"><input type="checkbox" bind:checked={syncType} /> {t('chart.type_confirm')}</label>
    {/if}
    {#if syncPv.abgelehnt?.length}
      <h3>{t('chart.import_refused')}</h3>
      <ul class="small">{#each syncPv.abgelehnt as r}<li><span class="mono">{r.kontenrahmen} {r.konto}</span>: {r.grund}</li>{/each}</ul>
    {/if}
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (syncOpen = false)}>{t('common.cancel')}</button>
    <button class="btn" type="button" onclick={syncPreview} disabled={busy}>{t('chart.preview_again')}</button>
    <button class="btn primary" type="button" onclick={syncApply} disabled={busy}>{t('chart.apply')}</button>
  {/snippet}
</Modal>

<Modal bind:open={impOpen} title={t('chart.import_title')} width={820} name="chart-import">
  {#if impPv}
    <p>{t('chart.import_summary', { neu: impPv.neu.length, geaendert: impPv.geaendert.length, typ: impPv.typ_bebucht.length, abgelehnt: impPv.abgelehnt.length, gleich: impPv.unveraendert })}</p>
    {#if impPv.neu.length}
      <h3>{t('chart.sync_new')}</h3>
      <ul class="small">{#each impPv.neu as r}<li><span class="mono">{r.kontenrahmen} {r.konto}</span> {r.bezeichnung ?? ''}</li>{/each}</ul>
    {/if}
    {#if impPv.geaendert.length}
      <h3>{t('chart.import_changed')}</h3>
      <table class="data small"><tbody>{#each impPv.geaendert as d}<tr><td class="mono">{d.konto}</td><td>{field(d.feld)}</td><td>{yn(d.wert) ?? '–'}</td><td>→ {yn(d.neu) ?? '–'}</td></tr>{/each}</tbody></table>
    {/if}
    {#if impPv.typ_bebucht.length}
      <h3>{t('chart.sync_type')}</h3>
      <table class="data small"><tbody>{#each impPv.typ_bebucht as d}<tr><td class="mono">{d.konto}</td><td>{typeLabel(d.wert)}</td><td>→ {typeLabel(d.neu)}</td></tr>{/each}</tbody></table>
      <label class="small"><input type="checkbox" bind:checked={impType} onchange={() => importPreview(null)} /> {t('chart.type_confirm')}</label>
    {/if}
    {#if impPv.abgelehnt.length}
      <h3>{t('chart.import_refused')}</h3>
      <ul class="small">{#each impPv.abgelehnt as r}<li><span class="mono">{r.kontenrahmen} {r.konto}</span>: {r.grund}</li>{/each}</ul>
    {/if}
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (impOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="button" onclick={importApply} disabled={busy || !impPv || (!impPv.neu.length && !impPv.geaendert.length && !(impType && impPv.typ_bebucht.length))}>{t('chart.import_apply')}</button>
  {/snippet}
</Modal>

<style>
  section { padding: var(--s4); display: grid; gap: var(--s3); }
  .bar { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .bar h2 { margin: 0 auto 0 0; }
  .inline { display: inline-flex; gap: var(--s2); align-items: center; }
  .filters { display: flex; gap: var(--s2) var(--s3); flex-wrap: wrap; align-items: center; }
  .filters input[type='search'] { flex: 1 1 220px; min-width: 0; }
  .scroll { overflow: auto; max-height: 65vh; }
  tbody tr { cursor: pointer; }
  tr.off td { color: var(--ink-3); }
  .chip { margin-left: 4px; }
  .note { background: var(--copper-tint); border-radius: var(--r-s); padding: var(--s2) var(--s3); margin: 0; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .acc { width: 8em; }
  .addrow { display: flex; gap: var(--s2); flex-wrap: wrap; }
  .addrow input { min-width: 0; flex: 1 1 120px; }
  .report { display: grid; gap: var(--s2); }
  .grid { display: grid; gap: var(--s3); }
  .takes { display: flex; flex-wrap: wrap; gap: var(--s2) var(--s4); }
  dl { display: grid; grid-template-columns: max-content 1fr; gap: 2px var(--s3); margin: 0; }
  dt { color: var(--ink-2); }
  dd { margin: 0; }
  h3 { margin: var(--s2) 0 0; font-size: 0.95rem; }
</style>
