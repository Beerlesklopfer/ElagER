<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Einstellungen → Betrieb: the own company as printed on invoices (table
  // elager_firma, versioned by "Gültig ab"), its logo, bank accounts and the
  // chart of accounts (elager_konto_zuordnung). A version an issued invoice
  // names is never changed: changes then go into a new version.
  import { untrack } from 'svelte';
  import { api, photoUrl } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { vatIdError, taxNumberError } from '../lib/company.js';
  import BankAccounts from './BankAccounts.svelte';
  import OfferSettings from './OfferSettings.svelte';
  import CustomerAbSettings from './CustomerAbSettings.svelte';
  import DatevSettings from './DatevSettings.svelte';

  let { dirty = $bindable(0) } = $props();
  // unsaved input of the company form and of the DATEV settings: either keeps the page dirty
  let formDirty = $state(0);
  let datevDirty = $state(0);
  $effect(() => { dirty = formDirty || datevDirty ? 1 : 0; });
  const uid = $props.id();

  let data = $state(null);
  let error = $state(null);
  let sel = $state(null); // selected version id, null = none yet
  let v = $state({});
  let asNew = $state(false);
  let newFrom = $state('');
  let busy = $state(false);
  let logoFile = $state(null);

  const FIELDS = ['name', 'zusatz', 'strasse', 'plz', 'ort', 'land', 'telefon', 'email', 'web', 'steuernummer', 'ustidnr', 'kontenrahmen', 'kleinunternehmer', 'zahlungsziel_tage', 'stundensatz', 'aufschlag', 'einleitung', 'einleitung_gutschrift', 'mail_betreff_rechnung', 'mail_text_rechnung', 'mail_betreff_erinnerung', 'mail_text_erinnerung', 'mail_betreff_bestellung', 'mail_text_bestellung', 'gueltig_ab'];
  const version = $derived(data?.versionen?.find((x) => x.id === sel) ?? null);
  const locked = $derived(!!version?.gesperrt);

  async function load(keep = null) {
    error = null;
    try {
      data = await api.get('/company');
      const id = keep ?? data.firma?.id ?? data.versionen?.[0]?.id ?? null;
      pick(id);
    } catch (e) { error = e.message; }
  }
  load();

  function pick(id) {
    sel = id;
    const x = data?.versionen?.find((y) => y.id === id);
    v = x ? Object.fromEntries(FIELDS.map((k) => [k, x[k] ?? (k === 'kleinunternehmer' ? false : '')])) : { land: 'DE', kontenrahmen: data?.kontenrahmen?.[0] ?? 'SKR03', kleinunternehmer: false, gueltig_ab: data?.heute ?? '' };
    asNew = !x || !!x.gesperrt;
    newFrom = x && x.gesperrt ? (x.gueltig_ab < data.heute ? data.heute : '') : (data?.heute ?? '');
    formDirty = 0;
  }

  const err = (k) => (k ? t(k) : null);
  // check digits of other EU countries and format-only warnings: the server
  let vatServer = $state({});
  $effect(() => {
    const id = (v.ustidnr ?? '').trim();
    if (!id || vatIdError(id)) { vatServer = {}; return; }
    const h = setTimeout(() => api.get(`/validate?vat_id=${encodeURIComponent(id)}`).then((r) => (vatServer = r.vat_id ?? {})).catch(() => {}), 400);
    return () => clearTimeout(h);
  });
  const vatMsg = $derived(err(vatIdError(v.ustidnr)) ?? vatServer.fehler ?? null);
  const taxMsg = $derived(err(taxNumberError(v.steuernummer)));
  const missing = $derived([
    !(v.name ?? '').trim() && t('company.name'),
    !(v.strasse ?? '').trim() && t('company.street'),
    !(v.plz ?? '').trim() && t('company.zip'),
    !(v.ort ?? '').trim() && t('company.city'),
    !(v.steuernummer ?? '').trim() && !(v.ustidnr ?? '').trim() && t('company.tax_or_vat'),
  ].filter(Boolean));

  async function save(e) {
    e?.preventDefault();
    if (vatMsg || taxMsg) { error = vatMsg ?? taxMsg; return; }
    if (asNew && !newFrom) { error = t('company.new_from_missing'); return; }
    // a version starting that day already exists: never overwrite it silently
    const same = asNew ? data.versionen.find((x) => x.gueltig_ab === newFrom) : null;
    if (same) {
      if (same.gesperrt) { error = t('company.exists_locked', { date: newFrom }); return; }
      if (!(await ask({ title: t('company.exists_title'), text: t('company.exists_text', { date: newFrom }) }))) return;
    }
    busy = true;
    error = null;
    const body = bodyOf(v);
    if (same) { body.id = same.id; body.gueltig_ab = newFrom; }
    else if (asNew) { body.gueltig_ab = newFrom; body.neu = true; }
    else { body.id = sel; body.gueltig_ab = v.gueltig_ab; }
    try {
      const r = await api.post('/company', body);
      if (logoFile) await uploadLogo(r.id);
      toast(t(r.neu ? 'company.saved_new' : 'common.saved'));
      for (const w of r.warnungen ?? []) toast(w, 'warn', 7000);
      await load(r.id);
    } catch (err2) { error = err2.message; } finally { busy = false; }
  }

  const MAIL = ['mail_betreff_rechnung', 'mail_text_rechnung', 'mail_betreff_erinnerung', 'mail_text_erinnerung', 'mail_betreff_bestellung', 'mail_text_bestellung'];
  // the purchase order templates exist from DDL v27 on
  const ORDER_MAIL = ['mail_betreff_bestellung', 'mail_text_bestellung'];
  function bodyOf(src) {
    const s = (x) => ((x ?? '').toString().trim() || null);
    return Object.fromEntries(FIELDS.filter((k) => k !== 'gueltig_ab' && (data?.mail_vorlagen_bestellung || !ORDER_MAIL.includes(k))).map((k) => [k, k === 'kleinunternehmer' ? !!src[k] : k === 'zahlungsziel_tage' ? (s(src[k]) === null ? null : Number(src[k])) : s(src[k])]));
  }
  // a locked version keeps everything printed on its invoices; only the mail
  // templates (never on an invoice) change in place
  async function saveMailOnly() {
    busy = true;
    error = null;
    const orig = Object.fromEntries(FIELDS.map((k) => [k, version[k] ?? (k === 'kleinunternehmer' ? false : '')]));
    for (const k of MAIL) orig[k] = v[k];
    const body = { ...bodyOf(orig), id: sel, gueltig_ab: version.gueltig_ab };
    try {
      await api.post('/company', body);
      toast(t('common.saved'));
      await load(sel);
    } catch (e) { error = e.message; } finally { busy = false; }
  }

  async function uploadLogo(id) {
    const f = logoFile;
    logoFile = null;
    if (f.size > (data?.logo_max ?? 2097152)) throw new Error(t('company.logo_too_big'));
    await api.upload(`/company/${id}/logo?file=${encodeURIComponent(f.name)}`, f);
  }
  async function logoNow(ev) {
    const f = ev.currentTarget.files?.[0];
    ev.currentTarget.value = '';
    if (!f) return;
    logoFile = f;
    // a version that can be changed in place takes the logo at once
    if (sel && !asNew) {
      try { await uploadLogo(sel); toast(t('company.logo_saved')); await load(sel); } catch (e) { fail(e); }
    } else {
      formDirty = 1;
    }
  }
  async function logoRemove() {
    try { await api.del(`/company/${sel}/logo`); toast(t('common.deleted')); await load(sel); } catch (e) { fail(e); }
  }

  // e-mail: SMTP connection test (settings in elager.ini [Mail], admin work)
  let mailTest = $state(null);
  let mailTesting = $state(false);
  async function testMail() {
    mailTesting = true;
    mailTest = null;
    try { mailTest = await api.post('/settings/mail/test', {}); } catch (e) { mailTest = { ok: false, meldung: e.message }; } finally { mailTesting = false; }
  }
  const std = $derived(data?.mail_standard ?? {});

  // period lock of the journal: chosen once, then fixed
  let pl = $state({ art: '', frist_tage: 30 });
  let plConfirm = $state(false);
  async function savePeriodLock(e) {
    e.preventDefault();
    if (!plConfirm) { error = t('company.lock_confirm_missing'); return; }
    try {
      await api.post('/company/period-lock', { art: pl.art, frist_tage: pl.art === 'automatisch' ? Number(pl.frist_tage) : null });
      toast(t('common.saved'));
      plConfirm = false;
      await load(sel);
    } catch (e2) { fail(e2); }
  }

  // chart of accounts
  let chart = $state('');
  $effect(() => { const c = data?.kontenrahmen; untrack(() => { if (c?.length && !c.includes(chart)) chart = v.kontenrahmen && c.includes(v.kontenrahmen) ? v.kontenrahmen : c[0]; }); });
  const rows = $derived((data?.konten ?? []).filter((k) => k.kontenrahmen === chart));
  const caseLabel = (b) => data?.buchungsfaelle?.find((c) => c.buchungsfall === b)?.bezeichnung ?? b;
  let edits = $state({});
  async function saveAccount(k) {
    const konto = (edits[k.id] ?? k.konto ?? '').trim();
    try {
      const r = await api.post('/company/accounts', { kontenrahmen: k.kontenrahmen, buchungsfall: k.buchungsfall, konto });
      Object.assign(k, r);
      delete edits[k.id];
      toast(t('common.saved'));
    } catch (e) { fail(e); }
  }
  let nr = $state({ kontenrahmen: '', buchungsfall: '', konto: '', bezeichnung: '' });
  async function addAccount(e) {
    e.preventDefault();
    try {
      const r = await api.post('/company/accounts', { ...nr, kontenrahmen: nr.kontenrahmen || chart });
      nr = { kontenrahmen: '', buchungsfall: '', konto: '', bezeichnung: '' };
      chart = r.kontenrahmen;
      await load(sel);
      toast(t('common.saved'));
    } catch (e2) { fail(e2); }
  }
  let report = $state(null);
  let lastCsv = '';
  async function importCsv(ev, overwrite = false) {
    try {
      if (ev) {
        const f = ev.currentTarget.files?.[0];
        ev.currentTarget.value = '';
        if (!f) return;
        lastCsv = await f.text();
      }
      report = await api.post('/company/accounts/import', { csv: lastCsv, overwrite, dry_run: false });
      await load(sel);
    } catch (e) { fail(e); }
  }
</script>

{#if error && !data}<p class="error">{error}</p>
{:else if !data}<p class="empty">{t('common.loading')}</p>
{:else if !data.available}<section class="panel"><p class="muted">{t('company.need_v24')}</p></section>
{:else}
<section class="panel">
  <header class="bar">
    <h2>{t('company.title')}</h2>
    {#if data.versionen.length}
      <label class="inline">{t('company.version')}
        <select value={sel} onchange={(e) => pick(Number(e.currentTarget.value))}>
          {#each data.versionen as x (x.id)}
            <option value={x.id}>{t('company.valid_from_short', { date: x.gueltig_ab })}{x.aktuell ? ` · ${t('company.current')}` : ''}{x.gesperrt ? ` · ${t('company.locked_short')}` : ''}</option>
          {/each}
        </select>
      </label>
    {/if}
  </header>
  <p class="muted small">{t('company.intro')}</p>
  {#if locked}<p class="note">{t('company.locked', { n: version.rechnungen })}</p>{/if}
  {#if missing.length}<p class="note">{t('company.missing', { fields: missing.join(', ') })}</p>{/if}

  <form id="company-form-{uid}" class="form" onsubmit={save} oninput={() => (formDirty = 1)}>
    <label class="field wide">{t('company.name')}<input type="text" bind:value={v.name} required maxlength="100" /></label>
    <label class="field wide">{t('company.addition')}<input type="text" bind:value={v.zusatz} maxlength="100" /></label>
    <label class="field wide">{t('company.street')}<input type="text" bind:value={v.strasse} maxlength="100" /></label>
    <label class="field">{t('company.zip')}<input type="text" bind:value={v.plz} maxlength="20" /></label>
    <label class="field">{t('company.city')}<input type="text" bind:value={v.ort} maxlength="100" /></label>
    <label class="field">{t('company.country')}<input type="text" bind:value={v.land} maxlength="2" placeholder="DE" /><span class="hint">{t('company.country_hint')}</span></label>
    <label class="field">{t('company.phone')}<input type="tel" bind:value={v.telefon} maxlength="50" /></label>
    <label class="field">{t('company.email')}<input type="email" bind:value={v.email} maxlength="100" /></label>
    <label class="field">{t('company.web')}<input type="text" bind:value={v.web} maxlength="100" placeholder="https://" /></label>
    <label class="field">{t('company.tax_number')}<input type="text" class="mono" bind:value={v.steuernummer} maxlength="30" placeholder="12/345/67890" />
      {#if taxMsg}<span class="err">{taxMsg}</span>{:else}<span class="hint">{t('company.tax_number_hint')}</span>{/if}</label>
    <label class="field">{t('company.vat_id')}<input type="text" class="mono" bind:value={v.ustidnr} maxlength="20" placeholder="DE365346233" />
      {#if vatMsg}<span class="err">{vatMsg}</span>{:else if vatServer.warnung}<span class="hint">{vatServer.warnung}</span>{/if}</label>
    <label class="field check wide"><span><input type="checkbox" bind:checked={v.kleinunternehmer} onchange={() => (formDirty = 1)} /> {t('company.small_business')}</span>
      <span class="hint">{t('company.small_business_hint')}</span></label>
    <label class="field">{t('company.payment_days')}<input type="number" min="0" max="365" step="1" bind:value={v.zahlungsziel_tage} /></label>
    <label class="field">{t('company.hourly_rate')}<input type="text" inputmode="decimal" bind:value={v.stundensatz} placeholder="0,00" /></label>
    <label class="field">{t('company.markup')}<input type="text" inputmode="decimal" bind:value={v.aufschlag} placeholder="0" /></label>
    <label class="field">{t('company.chart')}
      <select bind:value={v.kontenrahmen} onchange={() => (formDirty = 1)}>
        {#each data.kontenrahmen as c}<option value={c}>{c}</option>{/each}
      </select></label>
    <label class="field wide">{t('company.intro_invoice')}<textarea rows="2" bind:value={v.einleitung} maxlength="2000" placeholder={t('company.intro_default')}></textarea>
      <span class="hint">{t('company.intro_hint')}</span></label>
    <label class="field wide">{t('company.intro_credit')}<textarea rows="2" bind:value={v.einleitung_gutschrift} maxlength="2000"></textarea></label>
    {#if data.mail_vorlagen}
      <fieldset class="wide">
        <legend>{t('company.mail')}</legend>
        <p class="small">
          {#if data.mail?.configured}{t(data.mail.relay ? 'company.mail_ready_relay' : 'company.mail_ready', { sender: data.mail.absender })}
          {:else if data.mail?.fehler}<span class="err">{data.mail.fehler}</span>
          {:else}<span class="muted">{t('company.mail_not_set')}</span>{/if}
          <button class="btn small" type="button" onclick={testMail} disabled={mailTesting || !data.mail?.configured}>{t('company.mail_test')}</button>
        </p>
        {#if mailTest}<p class="small" class:err={!mailTest.ok} role="status">{mailTest.meldung}</p>{/if}
        {#if data.mailkonten}<p class="small hint">{t('company.mail_fallback_hint')}</p>{/if}
        <label class="field">{t('company.mail_subject_invoice')}<input type="text" bind:value={v.mail_betreff_rechnung} maxlength="255" placeholder={std.mail_betreff_rechnung} /></label>
        <label class="field">{t('company.mail_text_invoice')}<textarea rows="5" bind:value={v.mail_text_rechnung} maxlength="5000" placeholder={std.mail_text_rechnung}></textarea></label>
        <label class="field">{t('company.mail_subject_reminder')}<input type="text" bind:value={v.mail_betreff_erinnerung} maxlength="255" placeholder={std.mail_betreff_erinnerung} /></label>
        <label class="field">{t('company.mail_text_reminder')}<textarea rows="5" bind:value={v.mail_text_erinnerung} maxlength="5000" placeholder={std.mail_text_erinnerung}></textarea></label>
        <span class="hint">{t('company.mail_hint')} {(std.platzhalter ?? []).map((p) => `${p.name} – ${p.bedeutung}`).join(' · ')}</span>
        {#if data.mail_vorlagen_bestellung}
          <label class="field">{t('company.mail_subject_order')}<input type="text" bind:value={v.mail_betreff_bestellung} maxlength="255" placeholder={std.mail_betreff_bestellung} /></label>
          <label class="field">{t('company.mail_text_order')}<textarea rows="7" bind:value={v.mail_text_bestellung} maxlength="5000" placeholder={std.mail_text_bestellung}></textarea></label>
          <span class="hint">{t('company.mail_hint_order')} {(std.platzhalter_bestellung ?? []).map((p) => `${p.name} – ${p.bedeutung}`).join(' · ')}</span>
        {:else}
          <span class="hint">{t('company.mail_order_upgrade')}</span>
        {/if}
        <span class="hint">{t('company.mail_hint_syntax')}</span>
        {#if locked}
          <p class="small"><button class="btn small" type="button" onclick={saveMailOnly} disabled={busy}>{t('company.mail_save_only')}</button>
            <span class="hint">{t('company.mail_save_only_hint')}</span></p>
        {/if}
      </fieldset>
    {/if}
    <fieldset class="wide">
      <legend>{t('company.validity')}</legend>
      {#if sel && !locked}
        <label class="field check"><span><input type="checkbox" bind:checked={asNew} /> {t('company.as_new')}</span><span class="hint">{t('company.as_new_hint')}</span></label>
      {/if}
      {#if asNew}
        <label class="field">{t('company.new_from')}<input type="date" bind:value={newFrom} required /></label>
      {:else}
        <label class="field">{t('company.valid_from')}<input type="date" bind:value={v.gueltig_ab} required /></label>
      {/if}
    </fieldset>
    <fieldset class="wide">
      <legend>{t('company.logo')}</legend>
      <div class="logo">
        {#if version?.logo_id && !logoFile}<img src={photoUrl(version.logo_id)} alt={t('company.logo')} />{:else if logoFile}<span class="muted small">{logoFile.name} – {t('company.logo_on_save')}</span>{:else}<span class="muted small">{t('company.logo_none')}</span>{/if}
        <label class="btn small">{t('company.logo_choose')}<input type="file" accept="image/png,image/jpeg,image/svg+xml,.svg" hidden onchange={logoNow} /></label>
        {#if version?.logo_id && sel && !asNew}<button class="btn small quiet danger" type="button" onclick={logoRemove}>{t('company.logo_remove')}</button>{/if}
      </div>
      <span class="hint">{t('company.logo_hint')}</span>
    </fieldset>
  </form>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
  <div class="actions"><button class="btn primary" type="submit" form="company-form-{uid}" disabled={busy}>{asNew ? t('company.save_new') : t('common.save')}</button></div>
</section>

<section class="panel">
  <BankAccounts />
</section>

<section class="panel">
  <OfferSettings />
</section>

<section class="panel">
  <CustomerAbSettings />
</section>

<section class="panel">
  <DatevSettings bind:dirty={datevDirty} />
</section>

<section class="panel">
  <header class="bar"><h2>{t('company.lock_title')}</h2></header>
  <p class="muted small">{t('company.lock_intro')}</p>
  {#if data.festschreibung}
    <p><strong>{data.festschreibung.art === 'automatisch' ? t('company.lock_auto_days', { n: data.festschreibung.frist_tage }) : t('company.lock_manual')}</strong></p>
    <p class="muted small">{t('company.lock_fixed')}</p>
  {:else if !data.versionen.length}
    <p class="muted small">{t('company.lock_need_company')}</p>
  {:else}
    <form class="form" onsubmit={savePeriodLock}>
      <label class="field">{t('company.lock_kind')}
        <select bind:value={pl.art} required>
          <option value="" disabled>{t('company.lock_choose')}</option>
          <option value="manuell">{t('company.lock_manual')}</option>
          <option value="automatisch">{t('company.lock_auto')}</option>
        </select></label>
      {#if pl.art === 'automatisch'}
        <label class="field">{t('company.lock_days')}<input type="number" min="1" max="3650" step="1" bind:value={pl.frist_tage} required /></label>
      {/if}
      <p class="note wide" role="alert">{t('company.lock_warning')}</p>
      <label class="field check wide"><span><input type="checkbox" bind:checked={plConfirm} /> {t('company.lock_confirm')}</span></label>
      <div class="actions wide"><button class="btn danger" type="submit" disabled={!pl.art || !plConfirm}>{t('company.lock_save')}</button></div>
    </form>
  {/if}
</section>

<section class="panel">
  <header class="bar">
    <h2>{t('company.accounts')}</h2>
    <label class="inline">{t('company.chart')}
      <select bind:value={chart}>{#each data.kontenrahmen as c}<option value={c}>{c}</option>{/each}</select></label>
    <label class="btn small">{t('company.import_csv')}<input type="file" accept=".csv,text/csv" hidden onchange={(e) => importCsv(e)} /></label>
  </header>
  <p class="note">{t('company.accounts_adviser')}</p>
  <table class="data">
    <thead><tr><th>{t('company.case')}</th><th>{t('company.account')}</th><th>{t('common.description')}</th><th></th></tr></thead>
    <tbody>
      {#each rows as k (k.id)}
        <tr>
          <td>{caseLabel(k.buchungsfall)}<div class="muted small mono">{k.buchungsfall}</div></td>
          <td><input class="mono acc" type="text" inputmode="numeric" maxlength="8" value={edits[k.id] ?? k.konto ?? ''} oninput={(e) => (edits[k.id] = e.currentTarget.value)} aria-label={t('company.account')} /></td>
          <td class="small">{k.bezeichnung ?? ''}</td>
          <td>{#if edits[k.id] !== undefined}<button class="btn small" type="button" onclick={() => saveAccount(k)}>{t('common.save')}</button>{/if}</td>
        </tr>
      {/each}
    </tbody>
  </table>
  <form class="addrow" onsubmit={addAccount}>
    <input type="text" bind:value={nr.kontenrahmen} placeholder={chart} maxlength="20" aria-label={t('company.chart')} />
    <input type="text" class="mono" bind:value={nr.buchungsfall} required placeholder="erloese_19" maxlength="40" aria-label={t('company.case')} />
    <input type="text" class="mono" bind:value={nr.konto} placeholder="8400" maxlength="8" aria-label={t('company.account')} />
    <input type="text" bind:value={nr.bezeichnung} placeholder={t('common.description')} maxlength="150" />
    <button class="btn small" type="submit">{t('company.add_account')}</button>
  </form>
  <span class="hint">{t('company.add_account_hint')}</span>
  {#if report}
    <div class="report">
      <p>{t('company.import_result', { neu: report.angelegt.length, gleich: report.unveraendert, ueber: report.ueberschrieben.length, konflikte: report.konflikte.length })}</p>
      {#if report.konflikte.length}
        <table class="data">
          <thead><tr><th>{t('company.chart')}</th><th>{t('company.case')}</th><th>{t('company.account_old')}</th><th>{t('company.account_new')}</th></tr></thead>
          <tbody>{#each report.konflikte as c}<tr><td>{c.kontenrahmen}</td><td class="mono">{c.buchungsfall}</td><td class="mono">{c.konto_alt ?? '–'}</td><td class="mono">{c.konto_neu ?? '–'}</td></tr>{/each}</tbody>
        </table>
        <button class="btn small danger" type="button" onclick={() => importCsv(null, true)}>{t('company.import_overwrite')}</button>
      {/if}
    </div>
  {/if}
</section>
{/if}

<style>
  section { padding: var(--s4); display: grid; gap: var(--s3); }
  .bar { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .bar h2 { margin: 0 auto 0 0; }
  .inline { display: inline-flex; gap: var(--s2); align-items: center; }
  .form { display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: var(--s3); max-width: 900px; }
  .wide { grid-column: 1 / -1; }
  fieldset { border: 1px solid var(--line); border-radius: var(--r-m); padding: var(--s2) var(--s3) var(--s3); display: grid; gap: var(--s2); margin: 0; }
  legend { font-size: 0.86rem; font-weight: 700; color: var(--ink-2); padding: 0 4px; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .err { color: var(--danger, #b00020); font-size: 0.8rem; }
  .note { background: var(--copper-tint); border-radius: var(--r-s); padding: var(--s2) var(--s3); margin: 0; }
  .logo { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .logo img { max-height: 80px; max-width: 240px; background: #fff; border: 1px solid var(--line); padding: 4px; }
  .actions { display: flex; justify-content: flex-end; max-width: 900px; }
  .acc { width: 8em; }
  .addrow { display: flex; gap: var(--s2); flex-wrap: wrap; }
  .addrow input { min-width: 0; flex: 1 1 120px; }
  .report { display: grid; gap: var(--s2); }
</style>
