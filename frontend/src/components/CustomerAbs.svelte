<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Sales → order confirmations to customers (#/sales/abs/<id>): draft → confirmed
  // (number AB…, PDF stored, material reserved) → invoiced / cancelled. A confirmed AB is
  // never changed: a changed order is a new AB. Lines taken from an offer keep their offer
  // line; the server compares them and names every deviation (also printed on the PDF).
  // Confirming, sending, invoicing, cancelling and ordering always ask first; the server
  // refuses them without confirm: true.
  import { route, go, setLeaveGuard } from '../lib/router.svelte.js';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import SearchSelect from './SearchSelect.svelte';
  import { ask, askDelete, leaveGuard } from '../lib/confirm.svelte.js';
  import { euro, date, dateTime, qty } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { decInput, decShow, lineNet as netOf, recipientsOk, UNITS } from '../lib/sales.js';
  import Modal from './Modal.svelte';
  import PdfPreview from './PdfPreview.svelte';
  import { app } from '../lib/app.svelte.js';

  // tabs: the tab bar of the sales view
  let { tabs } = $props();
  const uid = $props.id();
  const STATES = ['', 'Entwurf', 'bestaetigt', 'berechnet', 'storniert'];
  let status = $state('');
  let q = $state('');
  let rows = $state([]);
  let timer;

  async function load() {
    try { rows = await api.get(`/sales/customer-abs${qs({ status, q })}`); } catch (e) { fail(e); }
  }
  $effect(() => { status; load(); });
  $effect(() => { if (!lookups.loaded) loadLookups().catch(() => {}); });
  function onQ() { clearTimeout(timer); timer = setTimeout(load, 200); }

  const statusClass = (s) => ({ bestaetigt: 'copper', berechnet: 'ok', storniert: 'bad' }[s] ?? '');
  const customers = $derived(
    lookups.addresses.filter((a) => (Number(a.kunde) && !Number(a.gesperrt)) || a.id === ab?.adr_id),
  );
  const customerOptions = $derived(
    customers.map((a) => ({ value: a.id, label: a.bezeichnung, hint: [a.kundnr, a.ort].filter(Boolean).join(' · ') })),
  );

  // ---- new draft ----
  let newOpen = $state(false);
  let newAdr = $state(null);
  let newProject = $state(null);
  let newMode = $state('geraet');
  let projects = $state([]);
  async function openNew() {
    newAdr = null; newProject = null; newMode = 'geraet'; newOpen = true;
    try { projects = await api.get('/projects'); } catch { projects = []; }
  }
  const projectOptions = $derived(
    projects.map((p) => ({ value: p.id, label: p.bezeichnung, hint: [p.auftrag, `#${p.id}`].filter(Boolean).join(' · ') })),
  );
  async function create(e) {
    e.preventDefault();
    try {
      const r = await api.post('/sales/customer-abs', {
        adr_id: newAdr ? Number(newAdr) : null,
        projekt_id: newProject ? Number(newProject) : null,
        projekt_positionen: newMode,
      });
      newOpen = false;
      go('sales', `abs/${r.id}`);
      load();
    } catch (err) { fail(err); }
  }

  // ---- one AB ----
  let ab = $state(null);
  let form = $state(null);
  let dirty = $state(false);
  let material = $state(null);
  const draft = $derived(ab?.status === 'Entwurf');

  function toForm(o) {
    return {
      adr_id: o.adr_id, bezeichnung: o.bezeichnung,
      kunde_name: o.kunde.name, kunde_zusatz: o.kunde.zusatz, kunde_strasse: o.kunde.strasse,
      kunde_plz: o.kunde.plz, kunde_ort: o.kunde.ort, kunde_land: o.kunde.land, kunde_ustidnr: o.kunde.ustidnr,
      kunde_bestellnr: o.kunde_bestellnr ?? '', kunde_bestelldatum: o.kunde_bestelldatum ?? '',
      liefertermin: o.liefertermin ?? '', projekt_id: o.projekt_id ?? null,
      anzahlung_art: o.anzahlung_art ?? '', anzahlung_wert: o.anzahlung_wert != null ? decShow(o.anzahlung_wert) : '',
      fertigung_menge: o.fertigung_menge != null ? decShow(o.fertigung_menge) : '',
      einleitung: o.einleitung ?? '', schluss: o.schluss ?? '',
      positionen: o.positionen.map((p) => ({
        bezeichnung: p.bezeichnung, beschreibung: p.beschreibung,
        menge: decShow(p.menge), einheit: p.einheit,
        einzelpreis: decShow(p.einzelpreis),
        ust_stufe: p.ust_kategorie === 'S' && Number(p.ust_satz) < 10 ? 'ermaessigt' : 'normal',
        bauteilvariante_id: p.bauteilvariante_id, projektpos_id: p.projektpos_id,
        angebotpos_id: p.angebotpos_id, liefertermin: p.liefertermin ?? '',
        abweichung: p.abweichung,
      })),
    };
  }
  async function open(id) {
    if (!projects.length) api.get('/projects').then((r) => (projects = r)).catch(() => {});
    try {
      ab = await api.get(`/sales/customer-abs/${id}`);
      form = toForm(ab);
      dirty = false;
      material = null;
      api.get(`/sales/customer-abs/${id}/material`).then((m) => { if (ab?.id === m.kundenab_id) material = m; }).catch(() => {});
    } catch (e) { fail(e); ab = null; }
  }
  $effect(() => { const id = route.view === 'sales' && route.id === 'abs' ? route.sub : null; if (id) open(id); else { ab = null; form = null; } });
  $effect(() => (dirty ? setLeaveGuard(leaveGuard(t('sales.unsaved'), () => (dirty = false))) : undefined));
  const touch = () => (dirty = true);

  function addLine(kind) {
    form.positionen = [...form.positionen, kind === 'time'
      ? { bezeichnung: t('sales.labour'), beschreibung: '', menge: '1', einheit: 'HUR', einzelpreis: '', ust_stufe: 'normal', liefertermin: '' }
      : { bezeichnung: '', beschreibung: '', menge: '1', einheit: 'C62', einzelpreis: '', ust_stufe: 'normal', liefertermin: '' }];
    touch();
  }
  function move(i, d) {
    const p = [...form.positionen];
    const j = i + d;
    if (j < 0 || j >= p.length) return;
    [p[i], p[j]] = [p[j], p[i]];
    form.positionen = p;
    touch();
  }
  function removeLine(i) { form.positionen = form.positionen.filter((_, k) => k !== i); touch(); }
  const lineNet = (p) => netOf(p.menge, p.einzelpreis);

  async function save() {
    const pos = [];
    for (const [i, p] of form.positionen.entries()) {
      const menge = decInput(p.menge), einzelpreis = decInput(p.einzelpreis);
      if (menge === null || einzelpreis === null) { fail(new Error(t('sales.bad_number', { n: i + 1 }))); return false; }
      pos.push({ bezeichnung: p.bezeichnung, beschreibung: p.beschreibung || null, menge, einheit: p.einheit, einzelpreis,
        ust_stufe: ab.kleinunternehmer ? null : p.ust_stufe, bauteilvariante_id: p.bauteilvariante_id ?? null, projektpos_id: p.projektpos_id ?? null,
        angebotpos_id: p.angebotpos_id ?? null, liefertermin: p.liefertermin || null });
    }
    const wert = form.anzahlung_art ? decInput(form.anzahlung_wert) : null;
    if (form.anzahlung_art && wert === null) { fail(new Error(t('cab.bad_down_payment'))); return false; }
    const fertigung = form.fertigung_menge === '' ? null : decInput(form.fertigung_menge);
    if (form.fertigung_menge !== '' && fertigung === null) { fail(new Error(t('cab.bad_count'))); return false; }
    try {
      ab = await api.put(`/sales/customer-abs/${ab.id}`, {
        bezeichnung: form.bezeichnung,
        kunde_name: form.kunde_name, kunde_zusatz: form.kunde_zusatz, kunde_strasse: form.kunde_strasse, kunde_plz: form.kunde_plz,
        kunde_ort: form.kunde_ort, kunde_land: form.kunde_land, kunde_ustidnr: form.kunde_ustidnr,
        kunde_bestellnr: form.kunde_bestellnr.trim() || null,
        kunde_bestelldatum: form.kunde_bestelldatum || null,
        liefertermin: form.liefertermin || null,
        anzahlung_art: form.anzahlung_art || null,
        anzahlung_wert: wert,
        fertigung_menge: fertigung,
        projekt_id: form.projekt_id ? Number(form.projekt_id) : null,
        einleitung: form.einleitung.trim() || null,
        schluss: form.schluss.trim() || null,
        positionen: pos,
      });
      form = toForm(ab);
      dirty = false;
      toast(t('common.saved'));
      load();
      api.get(`/sales/customer-abs/${ab.id}/material`).then((m) => (material = m)).catch(() => {});
      return true;
    } catch (e) { fail(e); return false; }
  }
  let adrKey = $state(0);
  async function takeAddress(id) {
    if (!id) return;
    try {
      if (dirty && !(await save())) { adrKey++; return; }
      ab = await api.put(`/sales/customer-abs/${ab.id}`, { adr_id: Number(id) });
      form = toForm(ab);
      dirty = false;
    } catch (e) { adrKey++; fail(e); }
  }
  async function delDraft() {
    if (!(await askDelete(t('cab.draft_of', { name: ab.kunde.name || '—' })))) return;
    try { await api.del(`/sales/customer-abs/${ab.id}`); dirty = false; toast(t('common.deleted')); go('sales', 'abs'); load(); } catch (e) { fail(e); }
  }

  // ---- confirm ----
  let confOpen = $state(false);
  let confChecked = $state(false);
  let busy = $state(false);
  async function confirmAb() {
    if (dirty && !(await save())) return;
    if (ab.pruefung.length) { fail(new Error(ab.pruefung[0])); return; }
    confChecked = false;
    confOpen = true;
  }
  async function doConfirm(e) {
    e?.preventDefault();
    if (!confChecked || busy) return;
    busy = true;
    confOpen = false;
    try {
      const r = await api.post(`/sales/customer-abs/${ab.id}/confirm`, { confirm: true });
      toast(t('cab.confirmed', { nr: r.nummer }));
      // material not covered (others confirmed earlier hold it): confirmed all the same
      if (r.warnung) toast(r.warnung, 'warn', 10000);
      await open(ab.id);
      load();
    } catch (err) { fail(err); } finally { busy = false; }
  }

  // ---- invoice, cancel ----
  let invOpen = $state(false);
  let invAgain = $state(false);
  let invDeduct = $state(true);
  const validInvoices = $derived((ab?.rechnungen ?? []).filter((r) => r.status !== 'storniert'));
  function toInvoice() { invAgain = false; invDeduct = true; invOpen = true; }
  async function doInvoice(e) {
    e?.preventDefault();
    if (busy) return;
    busy = true;
    try {
      const r = await api.post(`/sales/customer-abs/${ab.id}/invoice`, {
        confirm: true, erneut: validInvoices.length > 0 && invAgain,
        anzahlung_abziehen: ab.anzahlung_betrag != null ? invDeduct : null,
      });
      invOpen = false;
      toast(t('cab.invoice_made'));
      if (r.warnung) toast(r.warnung, 'warn', 10000);
      go('sales', r.rechnung_id);
    } catch (err) { fail(err); } finally { busy = false; }
  }
  let cancelOpen = $state(false);
  let cancelReason = $state('');
  let cancelChecked = $state(false);
  function openCancel() { cancelReason = ''; cancelChecked = false; cancelOpen = true; }
  async function doCancel(e) {
    e?.preventDefault();
    if (!cancelChecked || busy) return;
    busy = true;
    try {
      ab = await api.post(`/sales/customer-abs/${ab.id}/cancel`, { confirm: true, grund: cancelReason.trim() || null });
      form = toForm(ab);
      cancelOpen = false;
      toast(t('cab.cancelled'));
      load();
      api.get(`/sales/customer-abs/${ab.id}/material`).then((m) => (material = m)).catch(() => {});
    } catch (err) { fail(err); } finally { busy = false; }
  }

  // ---- material ----
  const missing = $derived((material?.zeilen ?? []).filter((z) => Number(z.fehlt) > 0));
  async function reserve(again) {
    const ok = await ask({ title: t(again ? 'cab.reserve' : 'cab.release'), text: t(again ? 'cab.reserve_ask' : 'cab.release_ask') });
    if (!ok) return;
    try {
      material = await api.post(`/sales/customer-abs/${ab.id}/${again ? 'reserve' : 'release'}`, { confirm: true });
      await open(ab.id);
    } catch (e) { fail(e); }
  }
  async function orderMissing() {
    const ok = await ask({ title: t('cab.order_missing'), text: t('cab.order_missing_ask', { n: missing.length }) });
    if (!ok) return;
    try {
      const r = await api.post(`/sales/customer-abs/${ab.id}/order-missing`, { confirm: true });
      toast(t('cab.ordered', { n: r.angelegt.length }));
    } catch (e) { fail(e); }
  }

  // ---- PDF ----
  let pdfOpen = $state(false);
  let pdfPath = $state('');
  let pdfName = $state('');
  async function showPdf() {
    if (draft && dirty && !(await save())) return;
    pdfPath = `/sales/customer-abs/${ab.id}/${draft ? 'preview' : 'pdf'}`;
    pdfName = draft ? `Entwurf-Auftragsbestaetigung-${ab.id}.pdf` : `${ab.nummer}.pdf`;
    pdfOpen = true;
  }

  // ---- e-mail ----
  const mailReady = $derived(!!(app.info?.mail_angebote ?? app.info?.mail)?.configured);
  let mailOpen = $state(false);
  let mail = $state(null);
  let mailChecked = $state(false);
  let mailAgain = $state(false);
  let mailBcc = $state(true);
  let sending = $state(false);
  async function openMail() {
    if (!mailReady) { fail(new Error(t('sales.mail_not_set'))); return; }
    if (draft) {
      if (dirty && !(await save())) return;
      if (ab.pruefung.length) { fail(new Error(ab.pruefung[0])); return; }
    }
    try {
      mail = await api.get(`/sales/customer-abs/${ab.id}/mail`);
      mailBcc = !!mail.bcc;
      mailChecked = false;
      mailAgain = false;
      mailOpen = true;
    } catch (e) { fail(e); }
  }
  const mailReadyToSend = $derived(!!mail && mailChecked && !sending && recipientsOk(mail.an) && !!(mail.betreff ?? '').trim() && !!(mail.text ?? '').trim() && (!mail.schon_versendet || mailAgain));
  const prevSent = $derived(mail?.versand?.find((v) => v.ok) ?? null);
  async function sendMail(e) {
    e?.preventDefault();
    if (!mailReadyToSend) return;
    sending = true;
    try {
      const r = await api.post(`/sales/customer-abs/${ab.id}/send`, {
        an: mail.an, bcc: mailBcc, betreff: mail.betreff, text: mail.text,
        confirm: true, erneut: !!mail.schon_versendet && mailAgain, bestaetigen: !!mail.entwurf,
      });
      mailOpen = false;
      toast(t('cab.mail_sent', { nr: r.nummer, to: r.an }));
      if (r.warnung) toast(r.warnung, 'warn', 10000);
      await open(ab.id);
      load();
    } catch (err) {
      fail(err);
      open(ab.id);
    } finally { sending = false; }
  }
</script>

<div class="page">
  <header class="head">
    {@render tabs?.()}
    <div class="seg" role="tablist">
      {#each STATES as s}
        <button role="tab" aria-selected={status === s} class:on={status === s} onclick={() => (status = s)}>{s ? t(`cab.status.${s}`) : t('common.all')}</button>
      {/each}
    </div>
    <input type="search" class="grow" bind:value={q} oninput={onQ} placeholder={t('common.filter')} aria-label={t('common.filter')} />
    <button class="btn primary" onclick={openNew}>{t('cab.new')}</button>
  </header>

  {#if app.info && !app.info.invoices_enabled}<div class="note warn">{t('sales.no_folder')}</div>{/if}

  <div class="split" class:with={!!ab}>
    <section class="panel invlist">
      {#if rows.length}
        <table class="data">
          <thead><tr>
            <th>{t('sales.number')}</th><th>{t('common.date')}</th><th>{t('sales.customer')}</th>
            <th class="num">{t('sales.amount')}</th><th>{t('common.status')}</th>
          </tr></thead>
          <tbody>
            {#each rows as r (r.id)}
              <tr class="row" class:sel={ab?.id === r.id} onclick={() => go('sales', `abs/${r.id}`)}>
                <td class="mono"><a href={`#/sales/abs/${r.id}`}>{r.nummer ?? t('cab.status.Entwurf')}</a>
                  <div class="small muted cust">{r.bezeichnung}</div></td>
                <td class="mono">{date(r.datum)}{#if r.liefertermin}<div class="small muted">{t('cab.delivery_short')} {date(r.liefertermin)}</div>{/if}</td>
                <td class="cust">{r.kunde_name}</td>
                <td class="num mono">{r.brutto != null ? euro(r.brutto) : ''}</td>
                <td><span class="chip {statusClass(r.status)}">{t(`cab.status.${r.status}`)}</span>
                  {#if r.rechnung_id}<div class="small"><a href={`#/sales/${r.rechnung_id}`} onclick={(e) => e.stopPropagation()}>{t('offer.has_invoice')}</a></div>{/if}
                  {#if r.versand_anzahl}<div class="small muted">✉ {t('sales.sent_on', { date: dateTime(r.versendet_am) })}</div>{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="empty">{t('cab.empty')}</p>
      {/if}
    </section>

    {#if ab && form}
      <section class="panel detail">
        <header class="dhead">
          <h2>{t('cab.ab')} {ab.nummer ?? ''}</h2>
          <span class="chip {statusClass(ab.status)}">{t(`cab.status.${ab.status}`)}</span>
          {#if ab.versendet}<span class="chip">✉ {t('cab.sent')}</span>{/if}
          {#if ab.kleinunternehmer}<span class="chip">{t('sales.small_business')}</span>{/if}
          <button class="btn quiet small close" onclick={() => go('sales', 'abs')} aria-label={t('common.close')}>✕</button>
        </header>

        {#if ab.angebot_id}
          <p class="small">{t('cab.from_offer')} <a href={`#/sales/offers/${ab.angebot_id}`}>{ab.angebot_nummer ?? `#${ab.angebot_id}`}</a></p>
        {/if}
        {#if ab.abweichungen || ab.entfallen.length}
          <div class="note dev"><strong>◆ {t('cab.deviations')}</strong>
            {#if ab.entfallen.length}<div class="small">{t('cab.left_out')}: {ab.entfallen.join(', ')}</div>{/if}
          </div>
        {/if}

        {#if draft}
          <label class="field">{t('offer.subject')}<input bind:value={form.bezeichnung} oninput={touch} maxlength="100" /></label>
          <div class="grid2">
            <fieldset>
              <legend>{t('sales.customer')}</legend>
              <label class="field">{t('sales.take_address')}
                {#key adrKey}<SearchSelect value={form.adr_id ?? null} options={customerOptions} onchange={(v) => takeAddress(v)} />{/key}
              </label>
              <label class="field">{t('sales.name')}<input bind:value={form.kunde_name} oninput={touch} maxlength="100" /></label>
              <label class="field">{t('sales.addition')}<input bind:value={form.kunde_zusatz} oninput={touch} maxlength="100" /></label>
              <label class="field">{t('sales.street')}<input bind:value={form.kunde_strasse} oninput={touch} maxlength="100" /></label>
              <div class="row3">
                <label class="field">{t('sales.zip')}<input bind:value={form.kunde_plz} oninput={touch} maxlength="20" /></label>
                <label class="field">{t('sales.city')}<input bind:value={form.kunde_ort} oninput={touch} maxlength="100" /></label>
                <label class="field">{t('sales.country')}<input bind:value={form.kunde_land} oninput={touch} maxlength="2" class="cc" /></label>
              </div>
              <label class="field">{t('sales.vat_id')}<input bind:value={form.kunde_ustidnr} oninput={touch} maxlength="20" /></label>
              {#if ab.kunde_nr}<p class="small muted">{t('sales.customer_no')} {ab.kunde_nr}</p>{/if}
            </fieldset>
            <fieldset>
              <legend>{t('cab.order')}</legend>
              <label class="field">{t('cab.customer_order_no')}<input bind:value={form.kunde_bestellnr} oninput={touch} maxlength="60" /></label>
              <label class="field">{t('cab.customer_order_date')}<input type="date" bind:value={form.kunde_bestelldatum} oninput={touch} /></label>
              <label class="field">{t('cab.delivery')}<input type="date" bind:value={form.liefertermin} oninput={touch} /></label>
              <div class="row2">
                <label class="field">{t('cab.down_payment')}
                  <select bind:value={form.anzahlung_art} onchange={touch}>
                    <option value="">{t('cab.down_payment_none')}</option>
                    <option value="betrag">{t('cab.down_payment_amount')}</option>
                    <option value="prozent">{t('cab.down_payment_percent')}</option>
                  </select>
                </label>
                {#if form.anzahlung_art}<label class="field">{form.anzahlung_art === 'prozent' ? '%' : '€'}<input class="n" bind:value={form.anzahlung_wert} oninput={touch} inputmode="decimal" /></label>{/if}
              </div>
              {#if ab.anzahlung_betrag != null}<p class="small muted">{t('cab.down_payment_is', { amount: euro(ab.anzahlung_betrag) })}</p>{/if}
              <label class="field">{t('sales.project')}
                <SearchSelect bind:value={form.projekt_id} options={projectOptions} empty="—" onchange={touch} />
              </label>
              {#if form.projekt_id}
                <label class="field" title={t('cab.build_count_hint')}>{t('cab.build_count')}<input class="n" bind:value={form.fertigung_menge} oninput={touch} inputmode="decimal" placeholder="—" /></label>
              {/if}
            </fieldset>
          </div>
          <label class="field">{t('sales.intro')}
            <textarea bind:value={form.einleitung} oninput={touch} rows="2" maxlength="2000" placeholder={ab.einleitung_standard}></textarea>
          </label>

          <table class="data lines">
            <thead><tr>
              <th>#</th><th>{t('sales.item')}</th><th class="num">{t('sales.qty')}</th><th>{t('sales.unit')}</th>
              <th class="num">{t('sales.unit_price')}</th>{#if !ab.kleinunternehmer}<th>{t('sales.vat')}</th>{/if}<th>{t('cab.delivery_short')}</th><th class="num">{t('sales.total')}</th><th></th>
            </tr></thead>
            <tbody>
              {#each form.positionen as p, i}
                <tr class:devrow={!dirty && p.abweichung}>
                  <td class="mono">{i + 1}</td>
                  <td class="wide">
                    <input bind:value={p.bezeichnung} oninput={touch} maxlength="255" aria-label={t('sales.item')} placeholder={t('sales.item')} />
                    <textarea bind:value={p.beschreibung} oninput={touch} rows="1" aria-label={t('sales.description')} placeholder={t('sales.description')}></textarea>
                    {#if !dirty && p.abweichung}<div class="small dev">◆ {p.abweichung.text}</div>{/if}
                  </td>
                  <td><input class="n" bind:value={p.menge} oninput={touch} inputmode="decimal" aria-label={t('sales.qty')} /></td>
                  <td>
                    <select bind:value={p.einheit} onchange={touch} aria-label={t('sales.unit')}>
                      {#each UNITS as u}<option value={u}>{t(`sales.unit.${u}`)}</option>{/each}
                      {#if !UNITS.includes(p.einheit)}<option value={p.einheit}>{p.einheit}</option>{/if}
                    </select>
                  </td>
                  <td><input class="n" bind:value={p.einzelpreis} oninput={touch} inputmode="decimal" aria-label={t('sales.unit_price')} /></td>
                  {#if !ab.kleinunternehmer}
                    <td><select bind:value={p.ust_stufe} onchange={touch} aria-label={t('sales.vat')}>
                      <option value="normal">{t('sales.vat_normal')}</option><option value="ermaessigt">{t('sales.vat_reduced')}</option>
                    </select></td>
                  {/if}
                  <td><input type="date" bind:value={p.liefertermin} oninput={touch} aria-label={t('cab.delivery')} /></td>
                  <td class="num mono">{lineNet(p) != null ? euro(lineNet(p)) : ''}</td>
                  <td class="rowbtns">
                    <button class="btn small quiet" onclick={() => move(i, -1)} disabled={i === 0} aria-label={t('sales.up')}>↑</button>
                    <button class="btn small quiet" onclick={() => move(i, 1)} disabled={i === form.positionen.length - 1} aria-label={t('sales.down')}>↓</button>
                    <button class="btn small quiet danger" onclick={() => removeLine(i)} aria-label={t('common.delete')}>✕</button>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
          <div class="btns">
            <button class="btn small" onclick={() => addLine('text')}>{t('sales.add_line')}</button>
            <button class="btn small" onclick={() => addLine('time')}>{t('sales.add_time')}</button>
          </div>
          <label class="field">{t('offer.closing')}
            <textarea bind:value={form.schluss} oninput={touch} rows="2" maxlength="2000" placeholder={ab.schluss_standard}></textarea>
          </label>
        {:else}
          <p><strong>{ab.bezeichnung}</strong></p>
          <div class="grid2">
            <div>
              <p><strong>{ab.kunde.name}</strong><br />{#if ab.kunde.zusatz}{ab.kunde.zusatz}<br />{/if}{ab.kunde.strasse}<br />{ab.kunde.plz} {ab.kunde.ort} {ab.kunde.land !== 'DE' ? ab.kunde.land : ''}</p>
              {#if ab.kunde.ustidnr}<p class="small">{t('sales.vat_id')} {ab.kunde.ustidnr}</p>{/if}
            </div>
            <dl class="facts">
              <dt>{t('common.date')}</dt><dd>{date(ab.datum)}</dd>
              {#if ab.kunde_bestellnr}<dt>{t('cab.customer_order_no')}</dt><dd>{ab.kunde_bestellnr}{#if ab.kunde_bestelldatum} <span class="small muted">{date(ab.kunde_bestelldatum)}</span>{/if}</dd>{/if}
              {#if ab.liefertermin}<dt>{t('cab.delivery')}</dt><dd>{date(ab.liefertermin)}</dd>{/if}
              {#if ab.anzahlung_betrag != null}<dt>{t('cab.down_payment')}</dt><dd class="mono">{euro(ab.anzahlung_betrag)}{#if ab.anzahlung_art === 'prozent'} <span class="small muted">({qty(ab.anzahlung_wert)} %)</span>{/if}</dd>{/if}
              {#if ab.kunde_nr}<dt>{t('sales.customer_no')}</dt><dd>{ab.kunde_nr}</dd>{/if}
              {#if ab.projekt_name}<dt>{t('sales.project')}</dt><dd><a href={`#/projects/${ab.projekt_id}`}>{ab.projekt_name}</a>{#if ab.fertigung_menge != null} <span class="small muted">× {qty(ab.fertigung_menge)}</span>{/if}</dd>{/if}
              {#if ab.status === 'storniert'}<dt>{t('cab.status.storniert')}</dt><dd>{date(ab.status_am)}{#if ab.storno_grund} <span class="small muted">{ab.storno_grund}</span>{/if}</dd>{/if}
              {#each ab.rechnungen as r}<dt>{t('sales.invoice')}</dt><dd><a href={`#/sales/${r.id}`}>{r.nummer ?? t('sales.status.Entwurf')}</a> <span class="small muted">{t(`sales.status.${r.status}`)}</span></dd>{/each}
              {#if ab.sachbearbeiter}<dt>{t('cab.clerk')}</dt><dd>{ab.sachbearbeiter.name}</dd>{/if}
              <dt>{t('cab.confirmed_by')}</dt><dd>{ab.abgeschlossen_von ?? ''}</dd>
            </dl>
          </div>
          <table class="data lines">
            <thead><tr><th>#</th><th>{t('sales.item')}</th><th class="num">{t('sales.qty')}</th><th>{t('sales.unit')}</th><th class="num">{t('sales.unit_price')}</th><th class="num">{t('sales.total')}</th></tr></thead>
            <tbody>
              {#each ab.positionen as p}
                <tr class:devrow={p.abweichung}><td class="mono">{p.nr}</td><td>{p.bezeichnung}{#if p.beschreibung}<div class="small muted">{p.beschreibung}</div>{/if}
                    {#if p.liefertermin}<div class="small muted">{t('cab.delivery')} {date(p.liefertermin)}</div>{/if}
                    {#if p.abweichung}<div class="small dev">◆ {p.abweichung.text}</div>{/if}</td>
                  <td class="num mono">{qty(p.menge)}</td><td>{t(`sales.unit.${p.einheit}`) === `sales.unit.${p.einheit}` ? p.einheit : t(`sales.unit.${p.einheit}`)}</td>
                  <td class="num mono">{euro(p.einzelpreis)}</td><td class="num mono">{euro(p.netto)}</td></tr>
              {/each}
            </tbody>
          </table>
        {/if}

        <dl class="totals">
          {#if !ab.kleinunternehmer}
            <dt>{t('sales.net')}</dt><dd class="mono">{euro(ab.summen.netto)}</dd>
            {#each ab.summen.gruppen as g}<dt>{t('sales.vat')} {qty(g.satz)} %</dt><dd class="mono">{euro(g.steuer)}</dd>{/each}
          {/if}
          <dt><strong>{t('sales.gross')}</strong></dt><dd class="mono"><strong>{euro(ab.summen.brutto)}</strong></dd>
        </dl>
        {#if ab.kleinunternehmer}<p class="small muted">{t('sales.small_business_note')}</p>{/if}

        {#if material && (material.zeilen.length || material.ohne_variante.length)}
          <details class="material" open>
            <summary>{t('cab.material')} {#if material.reserviert}<span class="chip ok">{t('cab.reserved')}</span>{/if}{#if !material.vollstaendig}<span class="chip bad">{t('cab.incomplete')}</span>{/if}</summary>
            <table class="data">
              <thead><tr><th>{t('cab.part')}</th><th class="num">{t('cab.need')}</th><th class="num">{t('cab.stock')}</th><th class="num">{t('cab.claimed_others')}</th><th class="num">{t('cab.claimed')}</th><th class="num">{t('cab.taken')}</th><th class="num">{t('cab.missing')}</th></tr></thead>
              <tbody>
                {#each material.zeilen as z (z.variante_id)}
                  <tr><td>{#if z.bauteil_id}<a href={`#/parts/${z.bauteil_id}`}>{z.bezeichnung}</a>{:else}{z.bezeichnung}{/if}{#if Number(z.davon_stueckliste) > 0}<div class="small muted">{t('cab.from_bom', { n: qty(z.davon_stueckliste) })}</div>{/if}</td>
                    <td class="num mono">{qty(z.bedarf)}</td><td class="num mono">{qty(z.bestand)}</td><td class="num mono">{qty(z.reserviert_andere)}</td>
                    <td class="num mono">{qty(z.reserviert)}</td><td class="num mono">{qty(z.entnommen)}</td><td class="num mono" class:miss={Number(z.fehlt) > 0}>{qty(z.fehlt)}</td></tr>
                {/each}
              </tbody>
            </table>
            {#if material.ohne_variante.length}<p class="small muted">{t('cab.without_variant')}: {material.ohne_variante.join(', ')}</p>{/if}
            <div class="btns end">
              {#if ab.status === 'bestaetigt'}
                {#if material.reserviert}<button class="btn small" onclick={() => reserve(false)}>{t('cab.release')}</button>
                {:else}<button class="btn small" onclick={() => reserve(true)}>{t('cab.reserve')}</button>{/if}
              {/if}
              {#if missing.length && ab.status !== 'storniert'}<button class="btn small" onclick={orderMissing}>{t('cab.order_missing')} ({missing.length})</button>{/if}
            </div>
          </details>
        {/if}

        {#if draft}
          {#if ab.pruefung.length}
            <div class="note warn"><strong>{t('sales.not_ready')}</strong><ul>{#each ab.pruefung as m}<li>{m}</li>{/each}</ul></div>
          {/if}
          <div class="btns end">
            <button class="btn quiet danger" onclick={delDraft}>{t('sales.delete_draft')}</button>
            <button class="btn" onclick={save} disabled={!dirty}>{t('common.save')}</button>
            <button class="btn" onclick={showPdf}>{t('sales.preview')}</button>
            <button class="btn" onclick={openMail} disabled={!mailReady || busy} title={mailReady ? t('cab.send_confirms') : t('sales.mail_not_set')}>{t('cab.send')}</button>
            <button class="btn primary" onclick={confirmAb} disabled={busy || (!dirty && ab.pruefung.length > 0)} title={t('cab.confirm_hint')}>{t('cab.confirm')}</button>
          </div>
        {:else}
          <div class="btns end">
            <button class="btn" onclick={showPdf}>{t('sales.show_pdf')}</button>
            {#if ab.status !== 'storniert'}
              <button class="btn" onclick={openMail} disabled={!mailReady} title={mailReady ? '' : t('sales.mail_not_set')}>{t('cab.send')}</button>
              {#if !validInvoices.length}<button class="btn quiet danger" onclick={openCancel}>{t('cab.cancel')}</button>{/if}
              <button class="btn primary" onclick={toInvoice}>{t('offer.to_invoice')}</button>
            {/if}
          </div>
          {#if !mailReady}<p class="small muted">{t('sales.mail_not_set')}</p>{/if}
          {#if ab.sha256}<p class="small muted mono">SHA-256 {ab.sha256}</p>{/if}
        {/if}
        {#if ab.versand?.length}
          <details class="sendlog" open={ab.versand.length <= 3}>
            <summary>{t('sales.mail_log')} ({ab.versand.length})</summary>
            <table class="data">
              <thead><tr><th>{t('sales.mail_time')}</th><th>{t('sales.mail_to')}</th><th>{t('common.status')}</th></tr></thead>
              <tbody>
                {#each ab.versand as v (v.id)}
                  <tr>
                    <td class="mono">{dateTime(v.zeit)}</td>
                    <td>{v.an}{#if v.bcc}<div class="small muted">BCC {v.bcc}</div>{/if}</td>
                    <td>{#if v.ok}<span class="chip ok">{t('sales.mail_ok')}</span>{:else}<span class="chip bad">{t('sales.mail_failed')}</span><div class="small">{v.fehler}</div>{/if}<div class="small muted">{v.benutzer ?? ''}</div></td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </details>
        {/if}
      </section>
    {/if}
  </div>
</div>

<PdfPreview bind:open={pdfOpen} path={pdfPath} filename={pdfName} title={pdfName} />

<Modal bind:open={newOpen} title={t('cab.new')} width={460}>
  <form id={`cnew-${uid}`} class="form" onsubmit={create}>
    <p class="small muted">{t('cab.new_hint')}</p>
    <label class="field">{t('sales.customer')}
      <SearchSelect bind:value={newAdr} options={customerOptions} empty={t('sales.customer_of_project')} />
    </label>
    <label class="field">{t('sales.project')}
      <SearchSelect bind:value={newProject} options={projectOptions} empty="—" />
    </label>
    {#if newProject}
      <label class="field">{t('sales.project_lines')}
        <select bind:value={newMode}>
          <option value="geraet">{t('sales.mode.geraet')}</option>
          <option value="stueckliste">{t('sales.mode.stueckliste')}</option>
          <option value="keine">{t('sales.mode.keine')}</option>
        </select>
      </label>
    {/if}
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (newOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`cnew-${uid}`}>{t('sales.create_draft')}</button>
  {/snippet}
</Modal>

<Modal bind:open={confOpen} title={t('cab.confirm_title')} width={480}>
  {#if ab}
    <form id={`cconf-${uid}`} class="form" onsubmit={doConfirm}>
      <dl class="facts">
        <dt>{t('sales.customer')}</dt><dd>{ab.kunde.name}<br /><span class="small muted">{ab.kunde.strasse}, {ab.kunde.plz} {ab.kunde.ort}</span></dd>
        {#if ab.liefertermin}<dt>{t('cab.delivery')}</dt><dd>{date(ab.liefertermin)}</dd>{/if}
        <dt>{t('sales.lines')}</dt><dd>{ab.positionen.length}</dd>
        {#if ab.anzahlung_betrag != null}<dt>{t('cab.down_payment')}</dt><dd class="mono">{euro(ab.anzahlung_betrag)}</dd>{/if}
        <dt><strong>{t('sales.gross')}</strong></dt><dd class="mono"><strong>{euro(ab.summen.brutto)}</strong></dd>
      </dl>
      {#if ab.abweichungen || ab.entfallen.length}<div class="note dev">◆ {t('cab.deviations_confirm')}</div>{/if}
      <div class="note warn">{t('cab.confirm_text', { name: ab.kunde.name })}</div>
      <p class="small"><button class="btn quiet small" type="button" onclick={showPdf}>{t('sales.preview')}</button></p>
      <label class="check"><input type="checkbox" bind:checked={confChecked} /> {t('sales.issue_checked')}</label>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (confOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary danger" type="submit" form={`cconf-${uid}`} disabled={!confChecked || busy}>{t('cab.confirm')}</button>
  {/snippet}
</Modal>

<Modal bind:open={invOpen} title={t('offer.to_invoice')} width={460}>
  {#if ab}
    <form id={`cinv-${uid}`} class="form" onsubmit={doInvoice}>
      <p>{t('cab.to_invoice_text', { nr: ab.nummer ?? '' })}</p>
      {#if ab.anzahlung_betrag != null}
        <label class="check"><input type="checkbox" bind:checked={invDeduct} /> {t('cab.deduct_down_payment', { amount: euro(ab.anzahlung_betrag) })}</label>
        {#if !invDeduct}<div class="note warn">{t('cab.deduct_off_warn')}</div>{/if}
      {/if}
      {#if validInvoices.length}
        <div class="note warn">{t('cab.has_invoice_already')}</div>
        <label class="check"><input type="checkbox" bind:checked={invAgain} /> {t('offer.invoice_again')}</label>
      {/if}
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (invOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`cinv-${uid}`} disabled={busy || (validInvoices.length > 0 && !invAgain)}>{t('offer.to_invoice')}</button>
  {/snippet}
</Modal>

<Modal bind:open={cancelOpen} title={t('cab.cancel')} width={460}>
  {#if ab}
    <form id={`ccan-${uid}`} class="form" onsubmit={doCancel}>
      <div class="note warn">{t('cab.cancel_text', { nr: ab.nummer ?? '' })}</div>
      <label class="field">{t('cab.cancel_reason')}<input bind:value={cancelReason} maxlength="250" /></label>
      <label class="check"><input type="checkbox" bind:checked={cancelChecked} /> {t('cab.cancel_checked')}</label>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (cancelOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary danger" type="submit" form={`ccan-${uid}`} disabled={!cancelChecked || busy}>{t('cab.cancel')}</button>
  {/snippet}
</Modal>

<Modal bind:open={mailOpen} title={t('cab.send')} width={620}>
  {#if ab && mail}
    <form id={`cmail-${uid}`} class="form" onsubmit={sendMail}>
      {#if mail.entwurf}<div class="note warn">{t('cab.send_confirms')}</div>{/if}
      {#if mail.schon_versendet && prevSent}
        <div class="note warn">{t('sales.already_sent', { date: dateTime(prevSent.zeit), to: prevSent.an })}</div>
      {/if}
      <label class="field">{t('sales.mail_to')}
        <input type="text" bind:value={mail.an} required maxlength="500" class:bad={!recipientsOk(mail.an)} />
        <span class="small muted">{mail.an_quelle ? t(`sales.mail_src.${mail.an_quelle}`) : t('sales.mail_no_address')}</span>
      </label>
      {#if mail.mail?.persoenlich && mail.bcc}
        <label class="check" title={t('sales.mail_bcc_archive_hint')}><input type="checkbox" checked disabled /> {t('sales.mail_bcc_archive', { mail: mail.bcc })}</label>
      {:else}
        <label class="check" title={mail.bcc && mail.mail?.kopie_gesendet ? t('sales.mail_bcc_copy_hint', { ordner: mail.mail.kopie_gesendet }) : undefined}><input type="checkbox" bind:checked={mailBcc} disabled={!mail.bcc} /> {mail.bcc ? t(mail.mail?.kopie_gesendet ? 'sales.mail_bcc_copy' : 'sales.mail_bcc', { mail: mail.bcc }) : t('sales.mail_bcc_none')}</label>
      {/if}
      <label class="field">{t('sales.mail_subject')}<input type="text" bind:value={mail.betreff} required maxlength="255" /></label>
      <label class="field">{t('sales.mail_text')}<textarea bind:value={mail.text} rows="10" maxlength="20000" required></textarea></label>
      <p class="small">📎 <span class="mono">{mail.anhang}</span> <button class="btn quiet small" type="button" onclick={showPdf}>{t('pdf.show')}</button> <span class="muted">{t('sales.mail_attachment_hint')}</span></p>
      <p class="small muted">{t('sales.mail_from', { sender: mail.mail?.absender ?? '' })}</p>
      <label class="check"><input type="checkbox" bind:checked={mailChecked} /> {t('sales.mail_checked')}</label>
      {#if mail.schon_versendet}
        <label class="check"><input type="checkbox" bind:checked={mailAgain} /> {t('sales.mail_again_confirm')}</label>
      {/if}
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (mailOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`cmail-${uid}`} disabled={!mailReadyToSend}>{sending ? t('sales.mail_sending') : mail?.schon_versendet ? t('sales.mail_send_again') : t('sales.mail_send')}</button>
  {/snippet}
</Modal>

<style>
  .page { padding: var(--s5); display: grid; gap: var(--s4); max-width: 1600px; align-content: start; }
  .head { display: flex; gap: var(--s4); align-items: center; flex-wrap: wrap; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 6px var(--s3); cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; font-weight: 700; }
  .split { display: grid; gap: var(--s4); grid-template-columns: 1fr; align-items: start; }
  .split.with { grid-template-columns: minmax(300px, 1fr) minmax(0, 2fr); }
  .invlist td, .invlist th { white-space: nowrap; }
  .invlist td.cust, .invlist .cust { white-space: normal; min-width: 10em; }
  @media (max-width: 1100px) { .split.with { grid-template-columns: 1fr; } }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  tr.row { cursor: pointer; }
  tr.row:hover, tr.row.sel { background: var(--silk); }
  .dhead { display: flex; gap: var(--s3); align-items: center; margin-bottom: var(--s3); }
  .dhead .close { margin-left: auto; }
  .grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s4); margin-bottom: var(--s3); }
  @media (max-width: 700px) { .grid2 { grid-template-columns: 1fr; } }
  fieldset { border: 1px solid var(--line-2); border-radius: var(--r-s); padding: var(--s3); display: grid; gap: var(--s2); }
  .row3 { display: grid; grid-template-columns: 7em minmax(0, 1fr) 4.5em; gap: var(--s2); }
  .row2 { display: grid; grid-template-columns: minmax(0, 1fr) 7em; gap: var(--s2); }
  .row3 > *, .row2 > *, fieldset > * { min-width: 0; }
  .row3 input, .row2 input, .row2 select, fieldset input { width: 100%; }
  label.check { display: flex; gap: var(--s2); align-items: center; }
  .field textarea { width: 100%; resize: vertical; font-family: inherit; }
  .lines select { min-width: 6.5em; }
  .cc { text-transform: uppercase; }
  .lines input, .lines select, .lines textarea { width: 100%; }
  .lines .wide { min-width: 16em; }
  .lines textarea { margin-top: 2px; font-size: 0.88rem; resize: vertical; }
  .lines input.n, input.n { width: 6em; text-align: right; font-family: var(--mono); }
  .lines input[type='date'] { min-width: 9em; }
  .rowbtns { white-space: nowrap; }
  tr.devrow { box-shadow: inset 3px 0 0 #9a3412; }
  .dev { color: #9a3412; }
  .note.dev { border-color: #9a3412; }
  td.miss { color: var(--danger, #b00020); font-weight: 700; }
  .btns { display: flex; gap: var(--s2); margin-top: var(--s3); flex-wrap: wrap; }
  .btns.end { justify-content: flex-end; }
  .totals { display: grid; grid-template-columns: auto 9em; justify-content: end; gap: 4px var(--s4); margin-top: var(--s3); }
  .totals dd { text-align: right; margin: 0; }
  .facts { display: grid; grid-template-columns: auto 1fr; gap: 4px var(--s3); margin: 0; }
  .facts dd { margin: 0; }
  .note { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--line-2); margin-top: var(--s2); }
  .note.warn { border-color: var(--amber); background: var(--amber-tint); }
  .note ul { margin: 4px 0 0; padding-left: 1.2em; }
  .form { display: grid; gap: var(--s3); }
  .form input.bad { border-color: var(--danger, #b00020); }
  .material, .sendlog { margin-top: var(--s3); }
  .material summary, .sendlog summary { cursor: pointer; font-weight: 600; }
</style>
