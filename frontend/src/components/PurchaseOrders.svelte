<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Purchase orders to suppliers: open lines of one supplier become a document
  // BE<year>-<nnnn> (draft, preview with ENTWURF), sent by e-mail with the PDF
  // attached. Sending locks the document and sets its lines to "bestellt".
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { qty, euro, date, dateTime, locale } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { app } from '../lib/app.svelte.js';
  import { selectable, selectedIds, selectedSum, poStatusClass, sendReady, unitPrice } from '../lib/purchase.js';
  import { recipientsOk } from '../lib/sales.js';
  import Modal from './Modal.svelte';
  import PdfPreview from './PdfPreview.svelte';

  /** onchange: the order lines changed (sent: status "bestellt"). */
  let { onchange = () => {} } = $props();
  const uid = $props.id();

  let available = $state(true);
  let suppliers = $state([]);
  let supplier = $state(null);
  let lines = $state([]);
  let ticked = $state({});
  let note = $state('');
  let creating = $state(false);
  let docs = $state([]);
  let showAll = $state(false);

  async function loadSuppliers() {
    try {
      const r = await api.get('/purchase-orders/open');
      available = !!r.verfuegbar;
      suppliers = r.lieferanten ?? [];
      if (supplier && !suppliers.some((s) => s.adr_id === supplier)) supplier = null;
    } catch (e) { fail(e); }
  }
  async function loadLines() {
    if (!supplier) { lines = []; ticked = {}; return; }
    try {
      const r = await api.get(`/purchase-orders/open${qs({ lieferant_id: supplier })}`);
      lines = r.positionen ?? [];
      // everything that can go in is ticked at first
      ticked = Object.fromEntries(selectable(lines).map((l) => [l.id, true]));
    } catch (e) { fail(e); }
  }
  async function loadDocs() {
    try { docs = await api.get(`/purchase-orders${qs({ limit: showAll ? 500 : 30 })}`); } catch (e) { fail(e); }
  }
  export function reload() { loadSuppliers(); loadLines(); loadDocs(); }
  $effect(() => { loadSuppliers(); });
  $effect(() => { supplier; loadLines(); });
  $effect(() => { showAll; loadDocs(); });

  const price = (v) => unitPrice(v, locale());
  const ids = $derived(selectedIds(lines, ticked));
  const sum = $derived(selectedSum(lines, ticked));
  const allTicked = $derived(selectable(lines).length > 0 && ids.length === selectable(lines).length);
  function tickAll(on) { ticked = Object.fromEntries(selectable(lines).map((l) => [l.id, on])); }

  async function create() {
    if (!ids.length) return;
    creating = true;
    try {
      const d = await api.post('/purchase-orders', { lieferant_id: supplier, positionen: ids, bemerkung: note.trim() || null });
      toast(t('po.created', { nr: d.nummer }));
      note = '';
      await Promise.all([loadSuppliers(), loadLines(), loadDocs()]);
      await openDoc(d.id);
      showPdf(d);
    } catch (e) { fail(e); } finally { creating = false; }
  }

  // ---- one document ----
  let doc = $state(null);
  let docOpen = $state(false);
  async function openDoc(id) {
    try { doc = await api.get(`/purchase-orders/${id}`); docOpen = true; } catch (e) { fail(e); }
  }
  // PDF in a dialog (PdfPreview): the preview of a draft, else the stored file
  let pdfOpen = $state(false);
  let pdfPath = $state('');
  let pdfName = $state('');
  function showPdf(d) {
    pdfPath = `/purchase-orders/${d.id}/${d.status === 'Entwurf' ? 'preview' : 'pdf'}`;
    pdfName = `${d.nummer ?? `Bestellung-${d.id}`}.pdf`;
    pdfOpen = true;
  }
  async function saveNote() {
    try { doc = await api.put(`/purchase-orders/${doc.id}`, { bemerkung: (doc.bemerkung ?? '').trim() || null }); toast(t('common.saved')); } catch (e) { fail(e); }
  }
  // one change at a time (no double click)
  let changing = $state(false);
  async function removeLine(l) {
    if (changing) return;
    const rest = doc.positionen.filter((p) => p.bestellen_id !== l.bestellen_id).map((p) => p.bestellen_id);
    // the last line: the order is cancelled, and the confirmation says so
    if (!rest.length) { cancelDoc(t('po.remove_last', { nr: doc.nummer })); return; }
    changing = true;
    try { doc = await api.put(`/purchase-orders/${doc.id}`, { positionen: rest }); loadLines(); loadDocs(); } catch (e) { fail(e); } finally { changing = false; }
  }
  async function cancelDoc(text = t('po.cancel_text', { nr: doc.nummer })) {
    if (changing) return;
    if (!(await ask({ title: t('po.cancel'), text, ok: t('po.cancel'), danger: true }))) return;
    changing = true;
    try {
      doc = await api.post(`/purchase-orders/${doc.id}/cancel`, { confirm: true });
      toast(t('po.cancelled', { nr: doc.nummer }));
      docOpen = false;
      reload();
    } catch (e) { fail(e); } finally { changing = false; }
  }
  // the e-mail went out, but the order was not marked sent: complete it (no second mail)
  async function finishDoc() {
    if (changing) return;
    if (!(await ask({ title: t('po.finish'), text: t('po.finish_text', { nr: doc.nummer }), ok: t('po.finish') }))) return;
    changing = true;
    try {
      const r = await api.post(`/purchase-orders/${doc.id}/finish`, { confirm: true });
      toast(t('po.finished', { nr: r.nummer, n: r.positionen_bestellt }));
      if (r.warnung) toast(r.warnung, 'warn', 10000);
      await openDoc(doc.id);
      reload();
      onchange();
    } catch (e) { fail(e); } finally { changing = false; }
  }

  // ---- Gerber ZIP of a line (file name only: printed, never attached) ----
  let gOpen = $state(false);
  let gLine = $state(null);
  let gProjects = $state([]);
  let gProject = $state(null);
  let gStates = $state([]); // { value: 'v:<id>' | 'l:<line>', label }
  let gState = $state('l:main');
  // the states shown belong to this project (no info request for a state of the previous one)
  let gStatesFor = $state(null);
  let gInfo = $state(null);
  let gError = $state('');
  let gBusy = $state(false);
  async function openGerber(l) {
    gLine = l; gInfo = null; gError = ''; gStates = []; gState = 'l:main';
    gProject = l.projekt_id ?? null;
    gOpen = true;
    try { gProjects = await api.get('/projects'); } catch (e) { fail(e); }
  }
  // the states of the chosen project: released revisions (tag present), then the heads of its lines
  $effect(() => {
    const id = gProject;
    gStates = []; gInfo = null; gStatesFor = null; gState = 'l:main';
    if (!id || !gOpen) return;
    let cancelled = false;
    api.get(`/projects/${id}/revisions`).then((r) => {
      if (cancelled) return;
      // released revisions first (newest first, the default), then the working state of each line
      const rel = (r.versions ?? []).filter((v) => v.tag_present).sort((a, b) => b.row.id - a.row.id).map((v) => ({ value: `v:${v.row.id}`, label: `${v.label} · ${v.tag}` }));
      const heads = (r.lines?.length ? r.lines : [{ main: true, name: 'main' }]).map((l) => ({ value: `l:${l.main ? 'main' : l.name}`, label: t('po.gerber_newest', { line: l.main ? t('variants.main') : l.name }) }));
      gStates = [...rel, ...heads];
      gState = gStates[0]?.value ?? 'l:main';
      gStatesFor = id;
    }).catch(() => { if (!cancelled) { gStates = [{ value: 'l:main', label: t('po.gerber_newest', { line: t('variants.main') }) }]; gState = 'l:main'; gStatesFor = id; } });
    return () => { cancelled = true; };
  });
  const gParams = () => (gState.startsWith('v:') ? { version_id: Number(gState.slice(2)) } : { line: gState.slice(2) });
  $effect(() => {
    const id = gProject, p = gParams();
    gInfo = null; gError = '';
    if (!id || !gOpen || gStatesFor !== id) return;
    let cancelled = false;
    api.get(`/projects/${id}/gerber-zip/info${qs(p.version_id ? { version: p.version_id } : { line: p.line })}`)
      .then((r) => {
        if (cancelled) return;
        gInfo = r;
        if (!r.files.length) {
          gError = r.source === 'tag' ? t('gerber.zip_none_tag', { tag: r.tag })
            : r.source === 'head' ? t('gerber.zip_none_head', { line: r.line, commit: (r.commit ?? '').slice(0, 7) })
            : t('gerber.zip_none');
        }
      })
      .catch((e) => { if (!cancelled) gError = e.message; });
    return () => { cancelled = true; };
  });
  async function saveGerber(remove = false) {
    gBusy = true;
    try {
      await api.put(`/orders/${gLine.bestellen_id}/gerber`, remove ? { project_id: null } : { project_id: gProject, ...gParams() });
      gOpen = false;
      await openDoc(doc.id);
    } catch (e) { fail(e); } finally { gBusy = false; }
  }

  // ---- e-mail ----
  // purchase orders: the mail account for orders (older servers: the general status)
  const mailReady = $derived(!!(app.info?.mail_bestellungen ?? app.info?.mail)?.configured);
  let mailOpen = $state(false);
  let mail = $state(null);
  let mailChecked = $state(false);
  // already sent: sending again needs its own, explicit tick
  let mailAgain = $state(false);
  let mailBcc = $state(true);
  let sending = $state(false);
  async function openMail() {
    if (!mailReady) { fail(new Error(t('sales.mail_not_set'))); return; }
    try {
      mail = await api.get(`/purchase-orders/${doc.id}/mail`);
      mailBcc = !!mail.bcc;
      mailChecked = false;
      mailAgain = false;
      mailOpen = true;
    } catch (e) { fail(e); }
  }
  const mailReadyToSend = $derived(sendReady(mail, { checked: mailChecked, again: mailAgain, sending }));
  const prevSent = $derived(mail?.versand?.find((v) => v.ok) ?? null);
  // „Als Entwurf speichern“: the same mail into the account's Drafts folder (no tick needed)
  const draftReady = $derived(!!mail && !sending && !mail.abschluss_offen && !(mail.probleme ?? []).length && recipientsOk(mail.an) && !!(mail.betreff ?? '').trim() && !!(mail.text ?? '').trim());
  async function saveDraft() {
    if (!draftReady) return;
    sending = true;
    try {
      const r = await api.post(`/purchase-orders/${doc.id}/send`, { an: mail.an, bcc: mailBcc, betreff: mail.betreff, text: mail.text, entwurf: true });
      mailOpen = false;
      toast(t('sales.mail_draft_saved', { ordner: r.entwurf_ordner ?? '' }));
      await openDoc(doc.id);
    } catch (err) { fail(err); } finally { sending = false; }
  }
  async function sendMail(e) {
    e?.preventDefault();
    if (!mailReadyToSend) return;
    sending = true;
    try {
      const r = await api.post(`/purchase-orders/${doc.id}/send`, {
        an: mail.an, bcc: mailBcc, betreff: mail.betreff, text: mail.text,
        confirm: true, erneut: !!mail.schon_versendet && mailAgain,
      });
      mailOpen = false;
      toast(t('po.sent', { nr: r.nummer, to: r.an, n: r.positionen_bestellt }));
      if (r.warnung) toast(r.warnung, 'warn', 10000);
      await openDoc(doc.id);
      reload();
      onchange();
    } catch (err) {
      fail(err);
      // a failed attempt is logged: show it
      openDoc(doc.id);
      loadDocs();
    } finally { sending = false; }
  }
</script>

{#if available}
  <section class="panel po">
    <h2>{t('po.title')}</h2>
    <div class="pick">
      <label class="field">{t('orders.supplier')}
        <select bind:value={supplier}>
          <option value={null}>{suppliers.length ? t('po.pick_supplier') : t('po.no_open')}</option>
          {#each suppliers as s (s.adr_id)}<option value={s.adr_id}>{s.lieferant} ({s.anzahl})</option>{/each}
        </select>
      </label>
    </div>
    {#if supplier && lines.length}
      <table class="data">
        <thead><tr>
          <th class="tw"><input type="checkbox" checked={allTicked} onchange={(e) => tickAll(e.currentTarget.checked)} aria-label={t('po.all')} /></th>
          <th>{t('po.art_no')}</th><th>{t('orders.item')}</th><th class="num">{t('orders.packs')}</th>
          <th class="num">{t('po.price_offer')}</th><th class="num">{t('orders.total')}</th>
        </tr></thead>
        <tbody>
          {#each lines as l (l.id)}
            <tr class:off={!!l.in_bestellung}>
              <td class="tw"><input type="checkbox" bind:checked={ticked[l.id]} disabled={!!l.in_bestellung} aria-label={l.bezeichnung} /></td>
              <td class="mono">{l.artikelnr}</td>
              <td><strong>{l.bezeichnung}</strong>{#if l.beschreibung}<div class="small muted">{l.beschreibung}</div>{/if}
                {#if l.projekt}<div class="small muted">{t('projects.title')}: {l.projekt}</div>{/if}
                {#if l.in_bestellung}<div class="small warn">{t('po.in_draft', { nr: l.in_bestellung })}</div>{/if}
                {#if l.auftrag}<div class="small warn">{t('po.kept_no', { nr: l.auftrag })}</div>{/if}</td>
              <td class="num mono">{qty(l.menge)} <span class="muted">{l.einheit}</span></td>
              <td class="num mono">{price(l.einzelpreis)}</td>
              <td class="num mono">{euro(l.gesamt)}</td>
            </tr>
          {/each}
        </tbody>
        <tfoot><tr><td></td><td colspan="4">{t('po.selected', { n: ids.length })}</td><td class="num mono strong">{euro(sum)}</td></tr></tfoot>
      </table>
      <label class="field">{t('po.note')}<textarea rows="2" bind:value={note} maxlength="2000" placeholder={t('po.note_hint')}></textarea></label>
      <p><button class="btn primary" onclick={create} disabled={!ids.length || creating}>{t('po.create')}</button>
        <span class="small muted">{t('po.create_hint')}</span></p>
    {/if}

    {#if docs.length}
      <h3>{t('po.documents')}</h3>
      <table class="data">
        <thead><tr>
          <th>{t('po.number')}</th><th>{t('orders.supplier')}</th><th>{t('common.date')}</th><th class="num">{t('orders.lines')}</th>
          <th class="num">{t('orders.total')}</th><th>{t('po.sent_at')}</th><th>{t('common.status')}</th>
        </tr></thead>
        <tbody>
          {#each docs as d (d.id)}
            <tr>
              <td class="mono"><button class="link" onclick={() => openDoc(d.id)}>{d.nummer}</button></td>
              <td>{d.lieferant}</td>
              <td class="mono">{date(d.datum)}</td>
              <td class="num mono">{d.positionen}</td>
              <td class="num mono">{euro(d.summe)}{#if d.vorlaeufig && d.summe != null}<div class="small muted">{t('po.provisional')}</div>{/if}</td>
              <td class="mono">{d.versendet_am ? dateTime(d.versendet_am) : ''}{#if d.versand_anzahl > 1} <span class="small muted">({d.versand_anzahl}×)</span>{/if}</td>
              <td><span class="pill {poStatusClass(d.status)}">{t(`po.status.${d.status}`)}</span></td>
            </tr>
          {/each}
        </tbody>
      </table>
      {#if !showAll && docs.length >= 30}<p><button class="btn small quiet" onclick={() => (showAll = true)}>{t('po.show_all')}</button></p>{/if}
    {/if}
  </section>
{/if}

<PdfPreview bind:open={pdfOpen} path={pdfPath} filename={pdfName} title={pdfName} />

<Modal bind:open={docOpen} title={doc ? `${t('po.document')} ${doc.nummer}` : ''} width={820}>
  {#if doc}
    <div class="form">
      <p><span class="pill {poStatusClass(doc.status)}">{t(`po.status.${doc.status}`)}</span>
        <strong>{doc.lieferant}</strong>{#if doc.kunde_nr} · {t('po.customer_no')} <span class="mono">{doc.kunde_nr}</span>{/if}
        {#if doc.datum} · {date(doc.datum)}{/if}
        {#if doc.versendet_am} · {t('po.sent_on', { date: dateTime(doc.versendet_am), by: doc.versendet_von ?? '' })}{/if}</p>
      {#each doc.probleme ?? [] as p}<div class="note warn">{p}</div>{/each}
      {#each doc.hinweise ?? [] as h}<div class="note">{h}</div>{/each}
      {#if doc.abschluss_offen}<div class="note warn">{t('po.finish_hint')}</div>{/if}
      <table class="data">
        <thead><tr><th class="num">{t('po.pos')}</th><th>{t('po.art_no')}</th><th>{t('orders.item')}</th><th class="num">{t('orders.packs')}</th>
          <th class="num">{t('po.price_offer')}</th><th class="num">{t('orders.total')}</th>{#if doc.status === 'Entwurf'}<th></th>{/if}</tr></thead>
        <tbody>
          {#each doc.positionen as l (l.bestellen_id)}
            <tr>
              <td class="num mono">{l.nr}</td>
              <td class="mono">{l.artikelnr}</td>
              <td>{l.bezeichnung}{#if l.beschreibung}<div class="small muted">{l.beschreibung}</div>{/if}
                {#if doc.status === 'Entwurf' && !doc.abschluss_offen}<button class="btn small quiet" onclick={() => openGerber(l)} title={t('po.gerber_hint')}>{l.gerber ? t('po.gerber_change') : t('po.gerber_add')}</button>{/if}</td>
              <td class="num mono">{qty(l.menge)} <span class="muted">{l.einheit}</span></td>
              <td class="num mono">{price(l.einzelpreis)}</td>
              <td class="num mono">{euro(l.gesamt)}</td>
              {#if doc.status === 'Entwurf'}<td><button class="btn small quiet danger" disabled={changing || doc.abschluss_offen} onclick={() => removeLine(l)} aria-label={t('po.remove_line')} title={t('po.remove_line')}>✕</button></td>{/if}
            </tr>
          {/each}
        </tbody>
        <tfoot><tr><td></td><td colspan="4">{t('orders.total')}</td><td class="num mono strong">{euro(doc.summe)}</td>{#if doc.status === 'Entwurf'}<td></td>{/if}</tr></tfoot>
      </table>
      {#if doc.status === 'Entwurf'}
        <label class="field">{t('po.note')}<textarea rows="2" bind:value={doc.bemerkung} maxlength="2000" onchange={saveNote}></textarea></label>
      {:else if doc.bemerkung}
        <p class="small"><strong>{t('po.note')}:</strong> {doc.bemerkung}</p>
      {/if}
      <p class="rowbtns">
        {#if doc.status !== 'storniert'}<button class="btn" onclick={() => showPdf(doc)}>{doc.status === 'Entwurf' ? t('sales.preview') : 'PDF'}</button>{/if}
        {#if doc.abschluss_offen}
          <button class="btn primary" onclick={finishDoc} disabled={changing}>{t('po.finish')}</button>
        {:else if doc.status !== 'storniert'}
          <button class="btn primary" onclick={openMail} disabled={!mailReady} title={mailReady ? '' : t('sales.mail_not_set')}>{doc.status === 'Entwurf' ? t('po.send') : t('po.send_again')}</button>
        {/if}
        {#if doc.status === 'Entwurf' && !doc.abschluss_offen}<button class="btn quiet danger" onclick={() => cancelDoc()} disabled={changing}>{t('po.cancel')}</button>{/if}
      </p>
      {#if !mailReady && doc.status !== 'storniert'}<p class="small muted">{t('sales.mail_not_set')}</p>{/if}
      {#each doc.entwuerfe ?? [] as d (d.id)}<p class="small muted">✎ {d.versendet ? t('sales.mail_draft_sent', { date: dateTime(d.zeit), ordner: d.ordner ?? '', sent: dateTime(d.versendet) }) : t('sales.mail_draft_stored', { date: dateTime(d.zeit), ordner: d.ordner ?? '' })}</p>{/each}
      {#if doc.versand?.length}
        <details open={doc.versand.length <= 3}>
          <summary>{t('sales.mail_log')} ({doc.versand.length})</summary>
          <table class="data">
            <thead><tr><th>{t('sales.mail_time')}</th><th>{t('sales.mail_to')}</th><th>{t('common.status')}</th></tr></thead>
            <tbody>
              {#each doc.versand as v}
                <tr>
                  <td class="mono">{dateTime(v.zeit)}</td>
                  <td>{v.an}{#if v.bcc}<div class="small muted">BCC {v.bcc}</div>{/if}</td>
                  <td>{#if v.ok}<span class="pill ok">{t('sales.mail_ok')}</span>{:else}<span class="pill bad">{t('sales.mail_failed')}</span><div class="small">{v.fehler}</div>{/if}<div class="small muted">{v.benutzer ?? ''}</div></td>
                </tr>
              {/each}
            </tbody>
          </table>
        </details>
      {/if}
    </div>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (docOpen = false)}>{t('common.close')}</button>
  {/snippet}
</Modal>

<Modal bind:open={gOpen} title={t('po.gerber_title')} width={560}>
  {#if gLine}
    <div class="form">
      <p><strong>{gLine.bezeichnung}</strong></p>
      <label class="field">{t('projects.title')}
        <select bind:value={gProject}>
          <option value={null}>{t('po.gerber_pick_project')}</option>
          {#each gProjects as p (p.id)}<option value={p.id}>{p.bezeichnung}</option>{/each}
        </select>
      </label>
      {#if gProject}
        <label class="field">{t('po.gerber_state')}
          <select bind:value={gState}>
            {#each gStates as s (s.value)}<option value={s.value}>{s.label}</option>{/each}
          </select>
        </label>
      {/if}
      {#if gInfo?.files.length}
        <p class="small">{t('po.gerber_file')}: <strong class="mono">{gInfo.name}</strong> <span class="muted">({t('gerber.zip_files', { n: gInfo.files.length })})</span></p>
      {/if}
      {#if gError}<div class="note warn">{gError}</div>{/if}
      <p class="small muted">{t('po.gerber_hint')}</p>
    </div>
  {/if}
  {#snippet actions()}
    {#if gLine?.gerber}<button class="btn quiet danger" type="button" disabled={gBusy} onclick={() => saveGerber(true)}>{t('po.gerber_remove')}</button>{/if}
    <button class="btn" type="button" onclick={() => (gOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="button" disabled={gBusy || !gInfo?.files.length} onclick={() => saveGerber()}>{t('common.save')}</button>
  {/snippet}
</Modal>

<Modal bind:open={mailOpen} title={mail?.schon_versendet ? t('po.send_again') : t('po.send')} width={640}>
  {#if doc && mail}
    <form id={`po-mail-${uid}`} class="form" onsubmit={sendMail}>
      {#if mail.schon_versendet && prevSent}
        <div class="note warn">{t('sales.already_sent', { date: dateTime(prevSent.zeit), to: prevSent.an })}</div>
      {/if}
      {#each mail.probleme ?? [] as p}<div class="note warn">{p}</div>{/each}
      {#each mail.hinweise ?? [] as h}<div class="note">{h}</div>{/each}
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
      <label class="field">{t('sales.mail_text')}<textarea bind:value={mail.text} rows="14" maxlength="20000" required class="mono"></textarea></label>
      <p class="small">📎 <span class="mono">{mail.anhang}</span> <span class="muted">{t(mail.schon_versendet ? 'po.attachment_stored' : 'po.attachment_new')}</span></p>
      <p class="small muted">{t('sales.mail_from', { sender: mail.mail?.absender ?? '' })}</p>
      {#each mail.entwuerfe ?? [] as d (d.id)}<p class="small muted">✎ {d.versendet ? t('sales.mail_draft_sent', { date: dateTime(d.zeit), ordner: d.ordner ?? '', sent: dateTime(d.versendet) }) : t('sales.mail_draft_stored', { date: dateTime(d.zeit), ordner: d.ordner ?? '' })}</p>{/each}
      {#if !mail.schon_versendet}<p class="small">{t('po.send_effect')}</p>{/if}
      <label class="check"><input type="checkbox" bind:checked={mailChecked} /> {t('sales.mail_checked')}</label>
      {#if mail.schon_versendet}
        <label class="check"><input type="checkbox" bind:checked={mailAgain} /> {t('sales.mail_again_confirm')}</label>
      {/if}
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (mailOpen = false)}>{t('common.cancel')}</button>
    <button class="btn" type="button" disabled={!draftReady} onclick={saveDraft} title={t('sales.mail_save_draft_hint')}>{t('sales.mail_save_draft')}</button>
    <button class="btn primary" type="submit" form={`po-mail-${uid}`} disabled={!mailReadyToSend}>{sending ? t('sales.mail_sending') : mail?.schon_versendet ? t('sales.mail_send_again') : t('sales.mail_send')}</button>
  {/snippet}
</Modal>

<style>
  .po { padding: var(--s3) var(--s4) var(--s4); display: grid; gap: var(--s3); overflow: auto; }
  .po h2 { margin: 0; font-size: 1.15rem; }
  .po h3 { margin: var(--s3) 0 0; font-size: 1rem; }
  .pick { display: flex; gap: var(--s3); align-items: end; flex-wrap: wrap; }
  .pick select { min-width: 280px; }
  .tw { width: 28px; }
  tr.off { opacity: 0.6; }
  .warn { color: var(--amber); }
  .strong { font-weight: 700; }
  .form { display: grid; gap: var(--s3); }
  .rowbtns { display: flex; gap: var(--s2); flex-wrap: wrap; }
  .pill { font-size: 0.85rem; padding: 1px 8px; border-radius: 999px; border: 1px solid var(--line-2); white-space: nowrap; }
  .pill.ok { border-color: var(--green); }
  .pill.bad { border-color: var(--red); color: var(--red); }
  .link { border: 0; background: none; padding: 0; color: inherit; text-decoration: underline; cursor: pointer; font: inherit; }
  .note { border: 1px solid var(--line-2); padding: var(--s2) var(--s3); border-radius: var(--r-s); }
  .note.warn { border: 1px solid var(--amber); background: var(--amber-tint); padding: var(--s2) var(--s3); border-radius: var(--r-s); color: inherit; }
  input.bad { border-color: var(--red); }
  textarea.mono { font-family: var(--mono); font-size: 0.88rem; }
</style>
