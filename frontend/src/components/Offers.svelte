<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Sales → offers (#/sales/offers/<id>): draft → finalized (number AN…, PDF stored) →
  // accepted / rejected; "expired" follows from the validity date. A finalized offer is
  // never changed: a new version (AN…-2) is a new draft. Finalizing, sending and making an
  // invoice always ask first; the server refuses them without confirm: true.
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

  // tabs: the tab bar of the sales view (invoices / offers)
  let { tabs } = $props();
  const uid = $props.id();
  const STATES = ['', 'Entwurf', 'offen', 'abgelaufen', 'angenommen', 'abgelehnt'];
  let status = $state('');
  let q = $state('');
  let rows = $state([]);
  let timer;

  async function load() {
    try { rows = await api.get(`/sales/offers${qs({ status, q })}`); } catch (e) { fail(e); }
  }
  $effect(() => { status; load(); });
  $effect(() => { if (!lookups.addresses.length) loadLookups().catch(() => {}); });
  function onQ() { clearTimeout(timer); timer = setTimeout(load, 200); }

  const statusClass = (s) => ({ offen: 'copper', angenommen: 'ok', abgelehnt: 'bad', abgelaufen: 'bad' }[s] ?? '');
  const customers = $derived(
    lookups.addresses.filter((a) => (Number(a.kunde) && !Number(a.gesperrt)) || a.id === off?.adr_id),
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
      const r = await api.post('/sales/offers', {
        adr_id: newAdr ? Number(newAdr) : null,
        projekt_id: newProject ? Number(newProject) : null,
        projekt_positionen: newMode,
      });
      newOpen = false;
      go('sales', `offers/${r.id}`);
      load();
    } catch (err) { fail(err); }
  }

  // ---- one offer ----
  let off = $state(null);
  let form = $state(null);
  let dirty = $state(false);
  const draft = $derived(off?.status === 'Entwurf');

  function toForm(o) {
    return {
      adr_id: o.adr_id, bezeichnung: o.bezeichnung,
      kunde_name: o.kunde.name, kunde_zusatz: o.kunde.zusatz, kunde_strasse: o.kunde.strasse,
      kunde_plz: o.kunde.plz, kunde_ort: o.kunde.ort, kunde_land: o.kunde.land, kunde_ustidnr: o.kunde.ustidnr,
      gueltig_bis: o.gueltig_bis ?? '', projekt_id: o.projekt_id ?? null,
      einleitung: o.einleitung ?? '', schluss: o.schluss ?? '',
      positionen: o.positionen.map((p) => ({
        bezeichnung: p.bezeichnung, beschreibung: p.beschreibung,
        menge: decShow(p.menge), einheit: p.einheit,
        einzelpreis: decShow(p.einzelpreis),
        ust_stufe: p.ust_kategorie === 'S' && Number(p.ust_satz) < 10 ? 'ermaessigt' : 'normal',
        bauteilvariante_id: p.bauteilvariante_id, projektpos_id: p.projektpos_id,
      })),
    };
  }
  async function open(id) {
    if (!projects.length) api.get('/projects').then((r) => (projects = r)).catch(() => {});
    try {
      off = await api.get(`/sales/offers/${id}`);
      form = toForm(off);
      dirty = false;
    } catch (e) { fail(e); off = null; }
  }
  $effect(() => { const id = route.view === 'sales' && route.id === 'offers' ? route.sub : null; if (id) open(id); else { off = null; form = null; } });
  $effect(() => (dirty ? setLeaveGuard(leaveGuard(t('sales.unsaved'), () => (dirty = false))) : undefined));
  const touch = () => (dirty = true);

  function addLine(kind) {
    form.positionen = [...form.positionen, kind === 'time'
      ? { bezeichnung: t('sales.labour'), beschreibung: '', menge: '1', einheit: 'HUR', einzelpreis: '', ust_stufe: 'normal' }
      : { bezeichnung: '', beschreibung: '', menge: '1', einheit: 'C62', einzelpreis: '', ust_stufe: 'normal' }];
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
        ust_stufe: off.kleinunternehmer ? null : p.ust_stufe, bauteilvariante_id: p.bauteilvariante_id ?? null, projektpos_id: p.projektpos_id ?? null });
    }
    try {
      off = await api.put(`/sales/offers/${off.id}`, {
        bezeichnung: form.bezeichnung,
        kunde_name: form.kunde_name, kunde_zusatz: form.kunde_zusatz, kunde_strasse: form.kunde_strasse, kunde_plz: form.kunde_plz,
        kunde_ort: form.kunde_ort, kunde_land: form.kunde_land, kunde_ustidnr: form.kunde_ustidnr,
        gueltig_bis: form.gueltig_bis || null,
        projekt_id: form.projekt_id ? Number(form.projekt_id) : null,
        einleitung: form.einleitung.trim() || null,
        schluss: form.schluss.trim() || null,
        positionen: pos,
      });
      form = toForm(off);
      dirty = false;
      toast(t('common.saved'));
      load();
      return true;
    } catch (e) { fail(e); return false; }
  }
  let adrKey = $state(0);
  async function takeAddress(id) {
    if (!id) return;
    try {
      if (dirty && !(await save())) { adrKey++; return; }
      off = await api.put(`/sales/offers/${off.id}`, { adr_id: Number(id) });
      form = toForm(off);
      dirty = false;
    } catch (e) { adrKey++; fail(e); }
  }
  async function delDraft() {
    if (!(await askDelete(t('offer.draft_of', { name: off.kunde.name || '—' })))) return;
    try { await api.del(`/sales/offers/${off.id}`); dirty = false; toast(t('common.deleted')); go('sales', 'offers'); load(); } catch (e) { fail(e); }
  }

  // ---- finalize ----
  let finOpen = $state(false);
  let finChecked = $state(false);
  let busy = $state(false);
  async function finalize() {
    if (dirty && !(await save())) return;
    if (off.pruefung.length) { fail(new Error(off.pruefung[0])); return; }
    finChecked = false;
    finOpen = true;
  }
  async function doFinalize(e) {
    e?.preventDefault();
    if (!finChecked || busy) return;
    busy = true;
    finOpen = false;
    try {
      const r = await api.post(`/sales/offers/${off.id}/finalize`, { confirm: true });
      toast(t('offer.finalized', { nr: r.nummer }));
      await open(off.id);
      load();
    } catch (err) { fail(err); } finally { busy = false; }
  }

  // ---- status, new version, invoice ----
  // a finalized newer version replaces this one: accepting, invoicing and sending ask first
  const replacedBy = $derived(off?.ersetzt_durch && off.ersetzt_durch.status !== 'Entwurf' ? off.ersetzt_durch : null);
  async function confirmReplaced() {
    if (!replacedBy) return true;
    return ask({ title: t('offer.replaced_title'), text: t('offer.replaced_ask', { nr: off.nummer ?? '', newer: replacedBy.nummer ?? '' }), danger: true });
  }
  async function setStatus(s) {
    let trotz_ersetzt = false;
    if (s === 'angenommen' && replacedBy) {
      if (!(await confirmReplaced())) return;
      trotz_ersetzt = true;
    }
    try {
      off = await api.post(`/sales/offers/${off.id}/status`, { status: s, trotz_ersetzt });
      form = toForm(off);
      toast(t('common.saved'));
      load();
    } catch (e) { fail(e); }
  }
  async function newVersion() {
    try {
      const r = await api.post(`/sales/offers/${off.id}/version`, {});
      toast(t('offer.version_made'));
      go('sales', `offers/${r.id}`);
      load();
    } catch (e) { fail(e); }
  }
  let invOpen = $state(false);
  let invAgain = $state(false);
  async function toInvoice() {
    if (!(await confirmReplaced())) return;
    invAgain = false;
    invOpen = true;
  }
  async function doInvoice(e) {
    e?.preventDefault();
    if (busy) return;
    busy = true;
    try {
      const r = await api.post(`/sales/offers/${off.id}/invoice`, { confirm: true, erneut: off.rechnungen.length > 0 && invAgain, trotz_ersetzt: !!replacedBy });
      invOpen = false;
      toast(t('offer.invoice_made'));
      go('sales', r.rechnung_id);
    } catch (err) { fail(err); } finally { busy = false; }
  }

  // ---- order confirmation (AB) to the customer ----
  let abOpen = $state(false);
  let abAgain = $state(false);
  let abs = $state([]);
  async function toAb() {
    if (!(await confirmReplaced())) return;
    abAgain = false;
    try { abs = (await api.get(`/sales/customer-abs${qs({ angebot_id: off.id })}`)).filter((a) => a.status !== 'storniert'); } catch { abs = []; }
    abOpen = true;
  }
  async function doAb(e) {
    e?.preventDefault();
    if (busy) return;
    busy = true;
    try {
      const r = await api.post(`/sales/offers/${off.id}/customer-ab`, { confirm: true, erneut: abs.length > 0 && abAgain, trotz_ersetzt: !!replacedBy });
      abOpen = false;
      toast(t('cab.made'));
      go('sales', `abs/${r.id}`);
    } catch (err) { fail(err); } finally { busy = false; }
  }

  // ---- PDF ----
  let pdfOpen = $state(false);
  let pdfPath = $state('');
  let pdfName = $state('');
  async function showPdf() {
    if (draft && dirty && !(await save())) return;
    pdfPath = `/sales/offers/${off.id}/${draft ? 'preview' : 'pdf'}`;
    pdfName = draft ? `Entwurf-Angebot-${off.id}.pdf` : `${off.nummer}.pdf`;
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
    if (!(await confirmReplaced())) return;
    if (draft) {
      if (dirty && !(await save())) return;
      if (off.pruefung.length) { fail(new Error(off.pruefung[0])); return; }
    }
    try {
      mail = await api.get(`/sales/offers/${off.id}/mail`);
      mailBcc = !!mail.bcc;
      mailChecked = false;
      mailAgain = false;
      mailOpen = true;
    } catch (e) { fail(e); }
  }
  const mailReadyToSend = $derived(!!mail && mailChecked && !sending && recipientsOk(mail.an) && !!(mail.betreff ?? '').trim() && !!(mail.text ?? '').trim() && (!mail.schon_versendet || mailAgain));
  const prevSent = $derived(mail?.versand?.find((v) => v.ok) ?? null);
  // „Als Entwurf speichern“: the same mail into the account's Drafts folder (no
  // tick needed – except for an offer in draft: storing finalizes it, number and PDF)
  const draftReady = $derived(!!mail && !sending && (!mail.entwurf || mailChecked) && recipientsOk(mail.an) && !!(mail.betreff ?? '').trim() && !!(mail.text ?? '').trim());
  async function saveDraft() {
    if (!draftReady) return;
    sending = true;
    try {
      const r = await api.post(`/sales/offers/${off.id}/send`, {
        an: mail.an, bcc: mailBcc, betreff: mail.betreff, text: mail.text,
        entwurf: true, abschliessen: !!mail.entwurf, confirm: !!mail.entwurf && mailChecked, trotz_ersetzt: !!mail.ersetzt_warnung,
      });
      mailOpen = false;
      toast(t('sales.mail_draft_saved', { ordner: r.entwurf_ordner ?? '' }));
      await open(off.id);
      load();
    } catch (err) { fail(err); } finally { sending = false; }
  }
  async function sendMail(e) {
    e?.preventDefault();
    if (!mailReadyToSend) return;
    sending = true;
    try {
      const r = await api.post(`/sales/offers/${off.id}/send`, {
        an: mail.an, bcc: mailBcc, betreff: mail.betreff, text: mail.text,
        confirm: true, erneut: !!mail.schon_versendet && mailAgain, abschliessen: !!mail.entwurf, trotz_ersetzt: !!mail.ersetzt_warnung,
      });
      mailOpen = false;
      toast(t('offer.mail_sent', { nr: r.nummer, to: r.an }));
      if (r.warnung) toast(r.warnung, 'warn', 10000);
      await open(off.id);
      load();
    } catch (err) {
      fail(err);
      open(off.id);
    } finally { sending = false; }
  }
</script>

<div class="page">
  <header class="head">
    {@render tabs?.()}
    <div class="seg" role="tablist">
      {#each STATES as s}
        <button role="tab" aria-selected={status === s} class:on={status === s} onclick={() => (status = s)}>{s ? t(`offer.status.${s}`) : t('common.all')}</button>
      {/each}
    </div>
    <input type="search" class="grow" bind:value={q} oninput={onQ} placeholder={t('common.filter')} aria-label={t('common.filter')} />
    <button class="btn primary" onclick={openNew}>{t('offer.new')}</button>
  </header>

  {#if app.info && !app.info.invoices_enabled}<div class="note warn">{t('sales.no_folder')}</div>{/if}

  <div class="split" class:with={!!off}>
    <section class="panel invlist">
      {#if rows.length}
        <table class="data">
          <thead><tr>
            <th>{t('sales.number')}</th><th>{t('common.date')}</th><th>{t('sales.customer')}</th>
            <th class="num">{t('sales.amount')}</th><th>{t('common.status')}</th>
          </tr></thead>
          <tbody>
            {#each rows as r (r.id)}
              <tr class="row" class:sel={off?.id === r.id} class:old={r.ersetzt} onclick={() => go('sales', `offers/${r.id}`)}>
                <td class="mono"><a href={`#/sales/offers/${r.id}`}>{r.nummer ?? t('offer.status.Entwurf')}</a>
                  <div class="small muted cust">{r.bezeichnung}</div></td>
                <td class="mono">{date(r.datum)}{#if r.gueltig_bis}<div class="small muted">{t('offer.valid_until_short')} {date(r.gueltig_bis)}</div>{/if}</td>
                <td class="cust">{r.kunde_name}</td>
                <td class="num mono">{r.betrag != null ? euro(r.betrag) : ''}{#if r.status === 'Entwurf'}<div class="small muted">{t('sales.net')}</div>{/if}</td>
                <td><span class="chip {statusClass(r.status_anzeige)}">{t(`offer.status.${r.status_anzeige}`)}</span>
                  {#if r.ersetzt}<div class="small muted">{t('offer.replaced')}</div>{/if}
                  {#if r.rechnung_id}<div class="small"><a href={`#/sales/${r.rechnung_id}`} onclick={(e) => e.stopPropagation()}>{t('offer.has_invoice')}</a></div>{/if}
                  {#if r.versand_anzahl}<div class="small muted">✉ {t('sales.sent_on', { date: dateTime(r.versendet_am) })}</div>{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="empty">{t('offer.empty')}</p>
      {/if}
    </section>

    {#if off && form}
      <section class="panel detail">
        <header class="dhead">
          <h2>{t('offer.offer')} {off.nummer ?? ''}</h2>
          <span class="chip {statusClass(off.status_anzeige)}">{t(`offer.status.${off.status_anzeige}`)}</span>
          {#if off.kleinunternehmer}<span class="chip">{t('sales.small_business')}</span>{/if}
          <button class="btn quiet small close" onclick={() => go('sales', 'offers')} aria-label={t('common.close')}>✕</button>
        </header>

        {#if off.ersetzt_durch}
          <div class="note">{t('offer.replaced_by')} <a href={`#/sales/offers/${off.ersetzt_durch.id}`}>{off.ersetzt_durch.nummer ?? t('offer.status.Entwurf')}</a></div>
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
              {#if off.kunde_nr}<p class="small muted">{t('sales.customer_no')} {off.kunde_nr}</p>{/if}
            </fieldset>
            <fieldset>
              <legend>{t('sales.dates')}</legend>
              <label class="field">{t('offer.valid_until')}<input type="date" bind:value={form.gueltig_bis} oninput={touch} /></label>
              {#if !form.gueltig_bis && off.gueltig_bis_vorschlag}<p class="small muted">{t('offer.valid_default', { date: date(off.gueltig_bis_vorschlag) })}</p>{/if}
              <label class="field">{t('sales.project')}
                <SearchSelect bind:value={form.projekt_id} options={projectOptions} empty="—" onchange={touch} />
              </label>
              {#if off.vorgaenger_id}<p class="small">{t('offer.replaces')} <a href={`#/sales/offers/${off.vorgaenger_id}`}>{off.fassungen.find((f) => f.id === off.vorgaenger_id)?.nummer ?? ''}</a></p>{/if}
            </fieldset>
          </div>
          <label class="field">{t('sales.intro')}
            <textarea bind:value={form.einleitung} oninput={touch} rows="2" maxlength="2000" placeholder={off.einleitung_standard}></textarea>
          </label>

          <table class="data lines">
            <thead><tr>
              <th>#</th><th>{t('sales.item')}</th><th class="num">{t('sales.qty')}</th><th>{t('sales.unit')}</th>
              <th class="num">{t('sales.unit_price')}</th>{#if !off.kleinunternehmer}<th>{t('sales.vat')}</th>{/if}<th class="num">{t('sales.total')}</th><th></th>
            </tr></thead>
            <tbody>
              {#each form.positionen as p, i}
                <tr>
                  <td class="mono">{i + 1}</td>
                  <td class="wide">
                    <input bind:value={p.bezeichnung} oninput={touch} maxlength="255" aria-label={t('sales.item')} placeholder={t('sales.item')} />
                    <textarea bind:value={p.beschreibung} oninput={touch} rows="1" aria-label={t('sales.description')} placeholder={t('sales.description')}></textarea>
                  </td>
                  <td><input class="n" bind:value={p.menge} oninput={touch} inputmode="decimal" aria-label={t('sales.qty')} /></td>
                  <td>
                    <select bind:value={p.einheit} onchange={touch} aria-label={t('sales.unit')}>
                      {#each UNITS as u}<option value={u}>{t(`sales.unit.${u}`)}</option>{/each}
                      {#if !UNITS.includes(p.einheit)}<option value={p.einheit}>{p.einheit}</option>{/if}
                    </select>
                  </td>
                  <td><input class="n" bind:value={p.einzelpreis} oninput={touch} inputmode="decimal" aria-label={t('sales.unit_price')} /></td>
                  {#if !off.kleinunternehmer}
                    <td><select bind:value={p.ust_stufe} onchange={touch} aria-label={t('sales.vat')}>
                      <option value="normal">{t('sales.vat_normal')}</option><option value="ermaessigt">{t('sales.vat_reduced')}</option>
                    </select></td>
                  {/if}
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
            <textarea bind:value={form.schluss} oninput={touch} rows="2" maxlength="2000" placeholder={off.schluss_standard}></textarea>
          </label>
        {:else}
          <p><strong>{off.bezeichnung}</strong></p>
          <div class="grid2">
            <div>
              <p><strong>{off.kunde.name}</strong><br />{#if off.kunde.zusatz}{off.kunde.zusatz}<br />{/if}{off.kunde.strasse}<br />{off.kunde.plz} {off.kunde.ort} {off.kunde.land !== 'DE' ? off.kunde.land : ''}</p>
              {#if off.kunde.ustidnr}<p class="small">{t('sales.vat_id')} {off.kunde.ustidnr}</p>{/if}
            </div>
            <dl class="facts">
              <dt>{t('common.date')}</dt><dd>{date(off.datum)}</dd>
              <dt>{t('offer.valid_until')}</dt><dd>{date(off.gueltig_bis)}</dd>
              {#if off.kunde_nr}<dt>{t('sales.customer_no')}</dt><dd>{off.kunde_nr}</dd>{/if}
              {#if off.projekt_name}<dt>{t('sales.project')}</dt><dd>{off.projekt_name}</dd>{/if}
              {#if off.status_am && off.status !== 'offen'}<dt>{t(`offer.status.${off.status}`)}</dt><dd>{date(off.status_am)}</dd>{/if}
              {#each off.rechnungen as r}<dt>{t('sales.invoice')}</dt><dd><a href={`#/sales/${r.id}`}>{r.nummer ?? t('sales.status.Entwurf')}</a> <span class="small muted">{t(`sales.status.${r.status}`)}</span></dd>{/each}
              <dt>{t('offer.finalized_by')}</dt><dd>{off.abgeschlossen_von ?? ''}</dd>
            </dl>
          </div>
          <table class="data lines">
            <thead><tr><th>#</th><th>{t('sales.item')}</th><th class="num">{t('sales.qty')}</th><th>{t('sales.unit')}</th><th class="num">{t('sales.unit_price')}</th><th class="num">{t('sales.total')}</th></tr></thead>
            <tbody>
              {#each off.positionen as p}
                <tr><td class="mono">{p.nr}</td><td>{p.bezeichnung}{#if p.beschreibung}<div class="small muted">{p.beschreibung}</div>{/if}</td>
                  <td class="num mono">{qty(p.menge)}</td><td>{t(`sales.unit.${p.einheit}`) === `sales.unit.${p.einheit}` ? p.einheit : t(`sales.unit.${p.einheit}`)}</td>
                  <td class="num mono">{euro(p.einzelpreis)}</td><td class="num mono">{euro(p.netto)}</td></tr>
              {/each}
            </tbody>
          </table>
        {/if}

        <dl class="totals">
          {#if !off.kleinunternehmer}
            <dt>{t('sales.net')}</dt><dd class="mono">{euro(off.summen.netto)}</dd>
            {#each off.summen.gruppen as g}<dt>{t('sales.vat')} {qty(g.satz)} %</dt><dd class="mono">{euro(g.steuer)}</dd>{/each}
          {/if}
          <dt><strong>{t('sales.gross')}</strong></dt><dd class="mono"><strong>{euro(off.summen.brutto)}</strong></dd>
        </dl>
        {#if off.kleinunternehmer}<p class="small muted">{t('sales.small_business_note')}</p>{/if}

        {#if off.fassungen.length > 1}
          <p class="small">{t('offer.versions')}:
            {#each off.fassungen as f, i}{#if i}, {/if}{#if f.id === off.id}<strong>{f.nummer ?? t('offer.status.Entwurf')}</strong>{:else}<a href={`#/sales/offers/${f.id}`}>{f.nummer ?? t('offer.status.Entwurf')}</a>{/if}{/each}
          </p>
        {/if}

        {#if draft}
          {#if off.pruefung.length}
            <div class="note warn"><strong>{t('sales.not_ready')}</strong><ul>{#each off.pruefung as m}<li>{m}</li>{/each}</ul></div>
          {/if}
          <div class="btns end">
            <button class="btn quiet danger" onclick={delDraft}>{t('sales.delete_draft')}</button>
            <button class="btn" onclick={save} disabled={!dirty}>{t('common.save')}</button>
            <button class="btn" onclick={showPdf}>{t('sales.preview')}</button>
            <button class="btn" onclick={openMail} disabled={!mailReady || busy} title={mailReady ? t('offer.send_finalizes') : t('sales.mail_not_set')}>{t('offer.send')}</button>
            <button class="btn primary" onclick={finalize} disabled={busy || (!dirty && off.pruefung.length > 0)} title={t('offer.finalize_hint')}>{t('offer.finalize')}</button>
          </div>
        {:else}
          <div class="btns end">
            <button class="btn" onclick={showPdf}>{t('sales.show_pdf')}</button>
            <button class="btn" onclick={openMail} disabled={!mailReady} title={mailReady ? '' : t('sales.mail_not_set')}>{t('offer.send')}</button>
            {#if !off.ersetzt_durch}<button class="btn" onclick={newVersion} title={t('offer.new_version_hint')}>{t('offer.new_version')}</button>{/if}
            {#if off.status === 'offen'}
              <button class="btn" onclick={() => setStatus('abgelehnt')}>{t('offer.mark_rejected')}</button>
              <button class="btn" onclick={() => setStatus('angenommen')}>{t('offer.mark_accepted')}</button>
            {:else}
              <button class="btn quiet" onclick={() => setStatus('offen')}>{t('offer.mark_open')}</button>
            {/if}
            {#if off.status !== 'abgelehnt'}<button class="btn" onclick={toAb} title={t('cab.from_offer_hint')}>{t('cab.create')}</button>{/if}
            {#if off.status !== 'abgelehnt'}<button class="btn primary" onclick={toInvoice}>{t('offer.to_invoice')}</button>{/if}
          </div>
          {#if !mailReady}<p class="small muted">{t('sales.mail_not_set')}</p>{/if}
          {#if off.sha256}<p class="small muted mono">SHA-256 {off.sha256}</p>{/if}
        {/if}
        {#each off.entwuerfe ?? [] as d (d.id)}<p class="small muted">✎ {d.versendet ? t('sales.mail_draft_sent', { date: dateTime(d.zeit), ordner: d.ordner ?? '', sent: dateTime(d.versendet) }) : t('sales.mail_draft_stored', { date: dateTime(d.zeit), ordner: d.ordner ?? '' })}</p>{/each}
        {#if off.versand?.length}
          <details class="sendlog" open={off.versand.length <= 3}>
            <summary>{t('sales.mail_log')} ({off.versand.length})</summary>
            <table class="data">
              <thead><tr><th>{t('sales.mail_time')}</th><th>{t('sales.mail_to')}</th><th>{t('common.status')}</th></tr></thead>
              <tbody>
                {#each off.versand as v (v.id)}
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

<Modal bind:open={newOpen} title={t('offer.new')} width={460}>
  <form id={`onew-${uid}`} class="form" onsubmit={create}>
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
    <button class="btn primary" type="submit" form={`onew-${uid}`}>{t('sales.create_draft')}</button>
  {/snippet}
</Modal>

<Modal bind:open={finOpen} title={t('offer.finalize_title')} width={480}>
  {#if off}
    <form id={`ofin-${uid}`} class="form" onsubmit={doFinalize}>
      <dl class="facts">
        <dt>{t('sales.customer')}</dt><dd>{off.kunde.name}<br /><span class="small muted">{off.kunde.strasse}, {off.kunde.plz} {off.kunde.ort}</span></dd>
        <dt>{t('offer.valid_until')}</dt><dd>{date(off.gueltig_bis ?? off.gueltig_bis_vorschlag)}</dd>
        <dt>{t('sales.lines')}</dt><dd>{off.positionen.length}</dd>
        <dt><strong>{t('sales.gross')}</strong></dt><dd class="mono"><strong>{euro(off.summen.brutto)}</strong></dd>
      </dl>
      <div class="note warn">{t('offer.finalize_text', { name: off.kunde.name })}</div>
      <p class="small"><button class="btn quiet small" type="button" onclick={showPdf}>{t('sales.preview')}</button></p>
      <label class="check"><input type="checkbox" bind:checked={finChecked} /> {t('sales.issue_checked')}</label>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (finOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary danger" type="submit" form={`ofin-${uid}`} disabled={!finChecked || busy}>{t('offer.finalize')}</button>
  {/snippet}
</Modal>

<Modal bind:open={invOpen} title={t('offer.to_invoice')} width={460}>
  {#if off}
    <form id={`oinv-${uid}`} class="form" onsubmit={doInvoice}>
      <p>{t('offer.to_invoice_text', { nr: off.nummer ?? '' })}</p>
      {#if off.rechnungen.length}
        <div class="note warn">{t('offer.has_invoice_already')}</div>
        <label class="check"><input type="checkbox" bind:checked={invAgain} /> {t('offer.invoice_again')}</label>
      {/if}
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (invOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`oinv-${uid}`} disabled={busy || (off?.rechnungen.length > 0 && !invAgain)}>{t('offer.to_invoice')}</button>
  {/snippet}
</Modal>

<Modal bind:open={abOpen} title={t('cab.create')} width={460}>
  {#if off}
    <form id={`oab-${uid}`} class="form" onsubmit={doAb}>
      <p>{t('cab.from_offer_text', { nr: off.nummer ?? '' })}</p>
      {#if abs.length}
        <div class="note warn">{t('cab.has_ab_already')} {#each abs as a, i}{#if i}, {/if}<a href={`#/sales/abs/${a.id}`}>{a.nummer ?? t('cab.status.Entwurf')}</a>{/each}</div>
        <label class="check"><input type="checkbox" bind:checked={abAgain} /> {t('cab.ab_again')}</label>
      {/if}
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (abOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`oab-${uid}`} disabled={busy || (abs.length > 0 && !abAgain)}>{t('cab.create')}</button>
  {/snippet}
</Modal>

<Modal bind:open={mailOpen} title={t('offer.send')} width={620}>
  {#if off && mail}
    <form id={`omail-${uid}`} class="form" onsubmit={sendMail}>
      {#if mail.entwurf}<div class="note warn">{t('offer.send_finalizes')}</div>{/if}
      {#if mail.ersetzt_warnung}<div class="note warn">{mail.ersetzt_warnung}</div>{/if}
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
      {#each mail.entwuerfe ?? [] as d (d.id)}<p class="small muted">✎ {d.versendet ? t('sales.mail_draft_sent', { date: dateTime(d.zeit), ordner: d.ordner ?? '', sent: dateTime(d.versendet) }) : t('sales.mail_draft_stored', { date: dateTime(d.zeit), ordner: d.ordner ?? '' })}</p>{/each}
      <label class="check"><input type="checkbox" bind:checked={mailChecked} /> {t('sales.mail_checked')}</label>
      {#if mail.schon_versendet}
        <label class="check"><input type="checkbox" bind:checked={mailAgain} /> {t('sales.mail_again_confirm')}</label>
      {/if}
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (mailOpen = false)}>{t('common.cancel')}</button>
    <button class="btn" type="button" disabled={!draftReady} onclick={saveDraft} title={t('sales.mail_save_draft_hint')}>{t('sales.mail_save_draft')}</button>
    <button class="btn primary" type="submit" form={`omail-${uid}`} disabled={!mailReadyToSend}>{sending ? t('sales.mail_sending') : mail?.schon_versendet ? t('sales.mail_send_again') : t('sales.mail_send')}</button>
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
  tr.row.old { opacity: 0.65; }
  .dhead { display: flex; gap: var(--s3); align-items: center; margin-bottom: var(--s3); }
  .dhead .close { margin-left: auto; }
  .grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s4); margin-bottom: var(--s3); }
  @media (max-width: 700px) { .grid2 { grid-template-columns: 1fr; } }
  fieldset { border: 1px solid var(--line-2); border-radius: var(--r-s); padding: var(--s3); display: grid; gap: var(--s2); }
  .row3 { display: grid; grid-template-columns: 7em minmax(0, 1fr) 4.5em; gap: var(--s2); }
  .row3 > *, fieldset > * { min-width: 0; }
  .row3 input, fieldset input { width: 100%; }
  label.check { display: flex; gap: var(--s2); align-items: center; }
  .field textarea { width: 100%; resize: vertical; font-family: inherit; }
  .lines select { min-width: 6.5em; }
  .cc { text-transform: uppercase; }
  .lines input, .lines select, .lines textarea { width: 100%; }
  .lines .wide { min-width: 16em; }
  .lines textarea { margin-top: 2px; font-size: 0.88rem; resize: vertical; }
  .lines input.n { width: 6em; text-align: right; font-family: var(--mono); }
  .rowbtns { white-space: nowrap; }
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
  .form textarea { width: 100%; resize: vertical; font-family: inherit; }
  .form input.bad { border-color: var(--danger, #b00020); }
  .sendlog { margin-top: var(--s3); }
  .sendlog summary { cursor: pointer; font-weight: 600; }
</style>
