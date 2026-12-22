<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Sales → bookkeeping → incoming documents (J2): the list, capture by upload (the
  // e-invoice prefills the form, shown before anything is stored) or by hand, the
  // detail with release (summary first, books and locks), payment, reversal, the
  // file; view 'payables' shows the open payables. Nothing is booked before the
  // release; the server needs confirm: true for every booking. A scan (no e-invoice,
  // no text) may be read by the configured AI: automatically on upload when switched
  // on (Einstellungen → KI → Belege), or by hand with „Mit KI lesen“ on a new document
  // (fills empty fields; differing filled ones only after asking).
  import Modal from './Modal.svelte';
  import PdfPreview from './PdfPreview.svelte';
  import SearchSelect from './SearchSelect.svelte';
  import OwnReceiptDialog from './OwnReceiptDialog.svelte';
  import PrepaymentDialog from './PrepaymentDialog.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask, askText } from '../lib/confirm.svelte.js';
  import { euro, date, dateTime } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { liveReload } from '../lib/changes.js';
  import { decInput, localToday } from '../lib/sales.js';
  import { DOC_CASES, ASSET_CASE, AFA_METHODS, MONEY_FIELDS, CREDIT_NOTE, toForm, fromForm, amountsOk, prepaymentChoices, prepaymentQuery } from '../lib/incoming.js';

  // openId: a document to open on arrival (#/sales/journal?eingangsbeleg=<id>, links of the result per project)
  // onopened: called once openId was taken over, so the parent can forget it (the same
  // id linked again opens the dialog again)
  let { view = 'incoming', openId = null, onopened = null } = $props();
  const uid = Math.random().toString(36).slice(2, 8);

  let status = $state('');
  let q = $state('');
  let rows = $state([]);
  let payables = $state([]);
  let loaded = $state(false);
  let timer;

  async function load() {
    try {
      if (view === 'payables') payables = await api.get('/sales/incoming/open');
      else rows = await api.get(`/sales/incoming${qs({ status, q: q.trim() })}`);
      loaded = true;
    } catch (e) { fail(e); }
  }
  $effect(() => { view; status; load(); });
  // live refresh: incoming documents changed elsewhere (mail fetch, another workstation, the AI);
  // the forms keep their own values
  $effect(() => liveReload(['incoming'], load));
  $effect(() => { if (!lookups.loaded) loadLookups().catch(() => {}); });
  function onQ() { clearTimeout(timer); timer = setTimeout(load, 250); }

  const supplierOptions = $derived(
    lookups.addresses.filter((a) => !Number(a.gesperrt)).map((a) => ({ value: a.id, label: a.bezeichnung, hint: [a.ort, a.usstid].filter(Boolean).join(' · ') })),
  );
  const caseLabel = (c) => (c ? t(`incoming.case.${c}`) : '');
  // the originals a credit note (381) may refer to: released documents of the same supplier, no credit notes
  let refs = $state({});
  async function loadRefs(adr) {
    if (!adr || refs[adr]) return;
    refs[adr] = [];
    try {
      const docs = await api.get(`/sales/incoming${qs({ status: 'freigegeben', adr_id: adr })}`);
      refs[adr] = docs.filter((d) => !d.gutschrift).map((d) => ({ value: d.id, label: `${d.belegnr} ${d.fremd_belegnr ?? ''}`.trim(), hint: [date(d.belegdatum), d.brutto != null ? euro(d.brutto) : ''].filter(Boolean).join(' · ') }));
    } catch (e) { delete refs[adr]; fail(e); }
  }
  $effect(() => { for (const f of [capForm, form]) if (f?.belegtyp === CREDIT_NOTE && f.adr_id) loadRefs(f.adr_id); });
  // the code of an e-invoice (from its file) is not changed by hand
  const einvoice = (format) => /zugferd|xrechnung/.test(format ?? '');
  const typeFixed = (f) => (f === form && doc?.id ? einvoice(doc.format) && !!doc.belegtyp : !!capRead?.typ && einvoice(capRead?.format));
  const refOptions = (f) => {
    const own = refs[f.adr_id] ?? [];
    // the stored original stays selectable (shown by its number)
    return f.bezug_id && doc?.bezug_id === f.bezug_id && !own.some((o) => o.value === f.bezug_id)
      ? [{ value: f.bezug_id, label: doc.bezug_belegnr ?? String(f.bezug_id) }, ...own] : own;
  };
  const openSum = $derived(payables.reduce((s, r) => s + Number(r.saldo), 0));

  // ---- capture: upload → prefill preview → store ----
  let capOpen = $state(false);
  let capFile = $state(null);
  let capRead = $state(null);
  let capForm = $state(null);
  let capBusy = $state(false);
  function openCapture() {
    capFile = null; capRead = null; capForm = toForm({ eingang_am: localToday() }); capOpen = true;
  }
  async function pickFile(e) {
    const f = e.currentTarget.files?.[0];
    if (!f) return;
    capFile = f;
    capBusy = true;
    try {
      const p = await api.upload(`/sales/incoming/prefill${qs({ name: f.name })}`, f);
      capRead = p;
      const ort = [p.lieferant_plz, p.lieferant_ort].filter(Boolean).join(' ');
      const anschrift = [p.lieferant_strasse, ort, p.lieferant_land].filter(Boolean).join(', ');
      capForm = toForm({
        ...p, fremd_belegnr: p.nummer, belegdatum: p.datum, eingang_am: capForm?.eingang_am || localToday(),
        // the buyer's order reference of an e-invoice is the supplier's order number (WE/RE)
        lieferant_auftrag: p.lieferant_auftrag ?? p.bestellung ?? '',
        buchungsfall: capForm?.buchungsfall, lieferant_ustidnr: p.lieferant_ustid, lieferant_anschrift: anschrift,
        // read by the AI: the note (origin, fields to check) goes into the remark
        bemerkung: p.ki ? [p.ki.vermerk, ...(p.hinweise ?? [])].join('\n') : capForm?.bemerkung,
      });
    } catch (err) { fail(err); } finally { capBusy = false; }
  }
  async function capture(e) {
    e.preventDefault();
    if (capBusy) return;
    const body = fromForm(capForm, decInput);
    if (!body) { fail(new Error(t('sales.bad_amount'))); return; }
    const fd = new FormData();
    fd.append('felder', JSON.stringify(body));
    fd.append('vorbefuellen', 'false');
    if (capFile) fd.append('datei', capFile, capFile.name);
    capBusy = true;
    try {
      const d = await api.uploadForm('/sales/incoming', fd);
      capOpen = false;
      toast(t('incoming.captured', { nr: d.belegnr }));
      load();
      openDoc(d.id);
    } catch (err) { fail(err); } finally { capBusy = false; }
  }

  // ---- detail ----
  let docOpen = $state(false);
  let doc = $state(null);
  let form = $state(null);
  let busy = $state(false);
  async function openDoc(id) {
    try {
      doc = await api.get(`/sales/incoming/${id}`);
      form = toForm(doc);
      docOpen = true;
    } catch (e) { fail(e); }
  }
  $effect(() => {
    if (!openId) return;
    openDoc(openId);
    onopened?.();
  });
  function setDoc(d) { doc = d; form = toForm(d); load(); }

  // ---- reading the file by AI (scans, pictures) ----
  let aiReady = $state(null); // null = not asked yet; true when a KI server is set up
  let aiBusy = $state(false);
  async function checkAi() {
    if (aiReady !== null) return;
    aiReady = false;
    try { aiReady = (await api.get('/ai/endpoints')).length > 0; } catch { aiReady = false; }
  }
  const aiReadable = (d) => d?.status === 'neu' && !d.art && !!d.datei_sha256 && !einvoice(d.format);
  $effect(() => { if (docOpen && aiReadable(doc)) checkAi(); });
  // form edits not saved yet: the reading works on the stored document
  const unsaved = () => !!doc && JSON.stringify(fromForm(form, decInput)) !== JSON.stringify(fromForm(toForm(doc), decInput));
  async function aiRead() {
    if (!doc || aiBusy || busy) return;
    if (unsaved()) {
      if (!(await ask({ title: t('incoming.ai_read'), text: t('incoming.ai_unsaved'), ok: t('common.save') }))) return;
      if (!(await save())) return;
    }
    aiBusy = true;
    try {
      const r = await api.post(`/sales/incoming/${doc.id}/ki-lesen`, { ueberschreiben: false });
      setDoc(r.beleg);
      toast(r.felder.length ? t('incoming.ai_done', { felder: r.felder.join(', ') }) : t('incoming.ai_nothing'), r.felder.length ? 'ok' : 'warn', 8000);
      for (const h of r.hinweise ?? []) toast(h, 'warn', 10000);
      if (r.abweichend?.length) {
        const show = (v) => (v == null || v === '' ? '–' : String(v));
        const list = r.abweichend.map((x) => `${x.name}: ${show(x.bisher)} → ${show(x.ki)}`).join('\n');
        if (await ask({ title: t('incoming.ai_overwrite_title'), text: t('incoming.ai_overwrite_text', { list }), ok: t('incoming.ai_overwrite_ok') })) {
          setDoc(await api.put(`/sales/incoming/${doc.id}`, Object.fromEntries(r.abweichend.map((x) => [x.feld, x.ki]))));
        }
      }
    } catch (err) { fail(err); } finally { aiBusy = false; }
  }
  async function save(e) {
    e?.preventDefault();
    if (aiBusy) return false;
    const body = fromForm(form, decInput);
    if (!body) { fail(new Error(t('sales.bad_amount'))); return false; }
    busy = true;
    try { setDoc(await api.put(`/sales/incoming/${doc.id}`, body)); toast(t('common.saved')); return true; } catch (err) { fail(err); return false; } finally { busy = false; }
  }
  // goods received not invoiced (WE/RE): the supplier's open receipts to choose
  // from when the document names neither purchase order nor order number
  let pick = $state(null); // { kandidaten, chosen, gutschrift, resolve }
  let pickOpen = $state(false);
  function choose(c, gutschrift) {
    return new Promise((resolve) => { pick = { kandidaten: c.kandidaten, chosen: [], gutschrift, resolve }; pickOpen = true; });
  }
  function pickDone(v) {
    const p = pick;
    pick = null;
    pickOpen = false;
    p?.resolve(v);
  }
  // closed with the window's own button: cancelled
  $effect(() => { if (!pickOpen && pick) pickDone(null); });
  function togglePick(id, on) {
    if (!pick) return;
    pick.chosen = on ? [...pick.chosen, id] : pick.chosen.filter((x) => x !== id);
  }
  // how the release found the receipts: purchase order, order number, choice
  function clearingWhat(c) {
    if (c.regel === 'bestellung') return t('wenr.rule_order', { nr: c.bestellnr ?? '' });
    if (c.regel === 'auftrag') return t('wenr.rule_number', { nr: c.auftrag ?? '' });
    return t('wenr.rule_selection');
  }
  const planUrl = (id, schlussrechnung, bewegungen, anzahlungen = null) => {
    const q = qs({ schlussrechnung, bewegungen: bewegungen?.length ? bewegungen.join(',') : null });
    const more = prepaymentQuery(anzahlungen);
    return `/sales/incoming/${id}/plan${q || (more ? '?_=1' : '')}${more}`;
  };
  // prepayments (Vorkasse, v49): the planned ones checked, the supplier's further open ones to add
  let ppick = $state(null); // { list, chosen, resolve }
  let ppickOpen = $state(false);
  function choosePrepay(v) {
    const list = prepaymentChoices(v);
    return new Promise((resolve) => { ppick = { list, chosen: list.filter((p) => p.gewaehlt).map((p) => p.id), resolve }; ppickOpen = true; });
  }
  function ppickDone(v) {
    const p = ppick;
    ppick = null;
    ppickOpen = false;
    p?.resolve(v);
  }
  $effect(() => { if (!ppickOpen && ppick) ppickDone(null); });
  function togglePrepay(id, on) {
    if (!ppick) return;
    ppick.chosen = on ? [...ppick.chosen, id] : ppick.chosen.filter((x) => x !== id);
  }
  async function release() {
    if (!(await save())) return;
    let plan;
    let bewegungen = null;
    try { plan = await api.get(planUrl(doc.id)); } catch (err) { fail(err); return; }
    // nothing assigned, but the supplier has open receipts: let the user choose
    if (plan.we_re?.regel === 'keine' && plan.we_re.kandidaten?.length) {
      const ids = await choose(plan.we_re, plan.gutschrift);
      if (ids === null) return;
      if (ids.length) {
        bewegungen = ids;
        try { plan = await api.get(planUrl(doc.id, false, bewegungen)); } catch (err) { fail(err); return; }
      }
    }
    // is this the last invoice of these goods?
    let schlussrechnung = false;
    if (!plan.gutschrift && Number(plan.we_re?.offen_nachher) > 0 && Number(plan.we_re?.offen_vorher) > 0) {
      schlussrechnung = await ask({
        title: t('wenr.final_title'),
        text: t('wenr.final_text', { what: clearingWhat(plan.we_re), offen: euro(plan.we_re.offen_nachher) }),
        ok: t('wenr.final_yes'), cancel: t('wenr.final_no'),
      });
      if (schlussrechnung) {
        try { plan = await api.get(planUrl(doc.id, true, bewegungen)); } catch (err) { fail(err); return; }
      }
    }
    // prepayments: which ones this release uses (at most its gross; the rest of each stays open)
    let anzahlungen = null;
    if (!plan.gutschrift && (plan.vorkasse?.anzahlungen?.length || plan.vorkasse?.weitere?.length)) {
      const ids = await choosePrepay(plan.vorkasse);
      if (ids === null) return;
      anzahlungen = ids;
      try { plan = await api.get(planUrl(doc.id, schlussrechnung, bewegungen, anzahlungen)); } catch (err) { fail(err); return; }
    }
    const c = plan.we_re;
    const cleared = c && (Number(c.verrechnet) > 0 || Number(c.ausgleich) > 0);
    const clearing = cleared
      ? `${t('wenr.release_text', { what: clearingWhat(c), verrechnet: euro(c.verrechnet), aufwand: euro(c.aufwand), ausgleich: euro(c.ausgleich), offen: euro(c.offen_nachher) })}\n\n`
      : '';
    const hints = c?.hinweise?.length ? `${c.hinweise.map((h) => `ℹ ${h}`).join('\n')}\n\n` : '';
    // prepayments (Vorkasse, v49) the release reclassifies: Verbindlichkeiten an Geleistete Anzahlungen
    const v = plan.vorkasse;
    const prepaid = v?.anzahlungen?.length
      ? `${t('prepay.release_text', { summe: euro(v.summe), offen: euro(v.offen_nachher), liste: v.anzahlungen.map((p) => `${date(p.am)} ${euro(p.betrag)} (${t(`prepay.rule.${p.regel}`)})`).join(', ') })}\n\n`
      : '';
    const prepaidHints = v?.hinweise?.length ? `${v.hinweise.map((h) => `ℹ ${h}`).join('\n')}\n\n` : '';
    // what to check first (supplier by name only, IBAN not the supplier's) comes before the booking;
    // the WE/RE and prepayment notes are part of the plan's warnings too: shown once, as notes (ℹ)
    const notes = [...(c?.hinweise ?? []), ...(v?.hinweise ?? [])];
    const warnings = (plan.warnungen ?? []).filter((w) => !notes.includes(w));
    const warn = warnings.length ? `${t('incoming.warnings')}\n${warnings.map((w) => `⚠ ${w}`).join('\n')}\n\n` : '';
    // a credit note books the other way round: payables (or the money refunded) to the expense
    const against = t(`incoming.against.${plan.gegen_buchungsfall}`);
    const args = {
      nr: plan.belegnr, betrag: euro(plan.betrag), datum: date(plan.belegdatum),
      soll: plan.gutschrift ? `${plan.soll_konto} ${against}` : `${plan.soll_konto} ${caseLabel(plan.buchungsfall)}`,
      haben: plan.gutschrift ? `${plan.haben_konto} ${caseLabel(plan.buchungsfall)}` : `${plan.haben_konto} ${against}`,
      rahmen: plan.kontenrahmen, kreditor: plan.kreditor_nr ?? '–',
    };
    // with WE/RE the document's amount is split: the cleared part debits WE/RE, only the rest the expense
    // a fixed asset: no expense now, an entry in the asset register; the depreciation follows yearly
    const asset = plan.anlage
      ? `${t('assets.release_text', { name: plan.anlage.bezeichnung, methode: t(`assets.method.${plan.anlage.afa_methode}`), ak: euro(plan.anlage.anschaffungskosten) })}\n\n`
      : '';
    const main = cleared && !plan.gutschrift
      ? t('incoming.release_text_we_re', { ...args, verrechnet: euro(c.verrechnet), we: c.positionen[0]?.konto ?? '', aufwand: euro(c.aufwand) })
      : t('incoming.release_text', args);
    const yes = await ask({
      title: t('incoming.release'),
      text: warn + clearing + hints + prepaid + prepaidHints + asset + (plan.gutschrift ? `${t('incoming.credit_release')}\n\n` : '') + main,
      ok: t('incoming.release_ok'),
      danger: !!warn,
    });
    if (!yes) return;
    busy = true;
    try {
      const r = await api.post(`/sales/incoming/${doc.id}/release`, { confirm: true, schlussrechnung, ...(bewegungen ? { bewegungen } : {}), ...(anzahlungen ? { anzahlungen } : {}) });
      toast(t('incoming.released', { nr: r.buchungen.join(', ') }));
      for (const w of r.warnungen ?? []) toast(w, 'warn', 10000);
      setDoc(await api.get(`/sales/incoming/${doc.id}`));
    } catch (err) { fail(err); } finally { busy = false; }
  }
  // own receipts and contributions take further attachments while new (the PDF stays)
  const canAttach = (d) => d?.status === 'neu' && (d.art === 'eigenbeleg' || d.art === 'einlagebeleg');
  const size = (n) => (n >= 1048576 ? `${(n / 1048576).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} kB`);
  async function addAttachments(e) {
    const files = Array.from(e.currentTarget.files ?? []);
    e.currentTarget.value = '';
    if (!files.length || !doc) return;
    // attachments stay for good: list them first
    const list = files.map((f) => `${f.name} (${size(f.size)})`).join('\n');
    if (!(await ask({ title: t('own.attach_more'), text: t('incoming.attach_confirm', { nr: doc.belegnr, list }), ok: t('incoming.attach_ok') }))) return;
    const fd = new FormData();
    fd.append('confirm', 'true');
    for (const file of files) fd.append('anhang', file, file.name);
    busy = true;
    try {
      // confirmed above; the server refuses after the release
      setDoc(await api.uploadForm(`/sales/incoming/${doc.id}/attachments`, fd));
      toast(t('own.attach_done', { n: files.length }));
    } catch (err) { fail(err); } finally { busy = false; }
  }
  // ---- late proofs (v53): also on a released document, append-only ----
  // never replaced or deleted (no such call in the server); a wrong one is marked invalid
  const canProve = (d) => d?.status === 'neu' || d?.status === 'freigegeben';
  let proofOpen = $state(false);
  let proofFile = $state(null);
  let proofNote = $state('');
  // the dialog stays mounted: a new form (and file field) each time it opens
  let proofRun = $state(0);
  function openProof() { proofFile = null; proofNote = ''; proofRun += 1; proofOpen = true; }
  async function addProof(e) {
    e?.preventDefault();
    if (!proofFile || !doc) return;
    const f = proofFile;
    const text = t('proof.add_confirm', { nr: doc.belegnr, name: f.name, size: size(f.size) });
    if (!(await ask({ title: t('proof.add'), text, ok: t('proof.add_ok') }))) return;
    const fd = new FormData();
    fd.append('confirm', 'true');
    if (proofNote.trim()) fd.append('bemerkung', proofNote.trim());
    fd.append('nachweis', f, f.name);
    busy = true;
    try {
      setDoc(await api.uploadForm(`/sales/incoming/${doc.id}/proofs`, fd));
      proofOpen = false;
      toast(t('proof.added', { name: f.name }));
    } catch (err) { fail(err); } finally { busy = false; }
  }
  async function invalidateProof(p) {
    const grund = await askText({ title: t('proof.invalid'), label: t('proof.reason'), text: t('proof.invalid_text', { n: p.nachweis_nr, name: p.datei_name ?? '' }), ok: t('proof.invalid_ok') });
    if (!grund) return;
    busy = true;
    try {
      setDoc(await api.post(`/sales/incoming/${doc.id}/proofs/${p.nachweis_nr}/invalid`, { grund, confirm: true }));
      toast(t('proof.invalidated', { n: p.nachweis_nr }));
    } catch (err) { fail(err); } finally { busy = false; }
  }
  async function copyHash(h) {
    try { await navigator.clipboard.writeText(h); toast(t('proof.copied')); } catch { toast(h, 'ok', 15000); }
  }

  async function discard() {
    if (!(await ask({ title: t('incoming.discard'), text: t('incoming.discard_text', { nr: doc.belegnr }), ok: t('incoming.discard'), danger: true }))) return;
    busy = true;
    try { setDoc(await api.post(`/sales/incoming/${doc.id}/discard`, { confirm: true })); } catch (err) { fail(err); } finally { busy = false; }
  }
  async function cancelDoc() {
    // e.g. credit notes on this document stay booked
    const warn = doc.warnungen?.length ? `\n\n${doc.warnungen.map((w) => `⚠ ${w}`).join('\n')}` : '';
    if (!(await ask({ title: t('incoming.cancel'), text: t('incoming.cancel_text', { nr: doc.belegnr }) + warn, ok: t('incoming.cancel'), danger: true }))) return;
    busy = true;
    try {
      const r = await api.post(`/sales/incoming/${doc.id}/cancel`, { confirm: true });
      for (const w of r.warnungen ?? []) toast(w, 'warn', 10000);
      setDoc(await api.get(`/sales/incoming/${doc.id}`));
    } catch (err) { fail(err); } finally { busy = false; }
  }
  const reversible = (b) => b.belegart === 'Zahlung' && ['bank', 'kasse', 'paypal'].includes(b.buchungsfall)
    && !(doc?.buchungen ?? []).some((x) => x.storno_von_id === b.id);
  // the payables account: credit of the release, debit for a credit note; a refund received credits it
  const payable = $derived.by(() => {
    const rel = (doc?.buchungen ?? []).find((x) => (x.belegart === 'Rechnung' || x.belegart === 'Gutschrift') && !x.storno_von_id);
    return rel ? (doc.gutschrift ? rel.soll_konto : rel.haben_konto) : null;
  });
  const isRefund = (b) => b.belegart === 'Zahlung' && payable != null && b.haben_konto === payable;
  async function cancelPayment(b) {
    const what = isRefund(b) ? 'incoming.cancel_refund' : 'sales.cancel_payment';
    // a refund still booked would lose the over-payment it paid back: say so
    const refunds = isRefund(b) ? [] : (doc?.buchungen ?? []).filter((x) => isRefund(x) && reversible(x)).map((x) => x.buchungsnr);
    const warn = refunds.length ? `\n\n⚠ ${t('incoming.cancel_payment_refunded', { nr: refunds.join(', ') })}` : '';
    if (!(await ask({ title: t(what), text: t(`${what}_text`, { nr: b.buchungsnr, betrag: euro(b.betrag) }) + warn, ok: t(what), danger: true }))) return;
    busy = true;
    try {
      const r = await api.post(`/sales/incoming/payments/${b.id}/cancel`, { confirm: true });
      toast(t('sales.payment_cancelled', { saldo: euro(r.saldo ?? 0) }));
      for (const w of r.warnungen ?? []) toast(w, 'warn', 10000);
      setDoc(await api.get(`/sales/incoming/${doc.id}`));
    } catch (err) { fail(err); } finally { busy = false; }
  }

  // ---- prepayments (Vorkasse, v49) ----
  let prepayOpen = $state(false);
  let prepayRef = $state(null);
  // on a new document (not a credit note, not paid at the release): the release reclassifies it
  const canPrepay = (d) => d?.status === 'neu' && !!d.adr_id && !d.gutschrift && !d.zahlungsart;
  function openPrepay() {
    prepayRef = { eingangsbeleg_id: doc.id, label: [doc.belegnr, doc.lieferant_name].filter(Boolean).join(' · ') };
    prepayOpen = true;
  }
  async function prepaid() { if (doc) setDoc(await api.get(`/sales/incoming/${doc.id}`)); }
  async function cancelPrepay(p) {
    const used = (p.verrechnungen ?? []).filter((c) => !c.storno_id).map((c) => c.eingangsbeleg_nr ?? '').filter(Boolean);
    const text = t('prepay.cancel_text', { nr: p.buchungsnr ?? p.id, betrag: euro(p.betrag), am: date(p.am) }) + (used.length ? `\n\n⚠ ${t('prepay.cancel_cleared', { nr: used.join(', ') })}` : '');
    if (!(await ask({ title: t('prepay.cancel'), text, ok: t('prepay.cancel'), danger: true }))) return;
    busy = true;
    try {
      const r = await api.post(`/sales/prepayments/${p.id}/cancel`, { confirm: true });
      toast(t('prepay.cancelled', { nr: r.buchungen.join(', ') }));
      await prepaid();
    } catch (err) { fail(err); } finally { busy = false; }
  }

  // ---- the file ----
  let pdfOpen = $state(false);
  async function showFile() {
    if (doc.datei_typ === 'application/pdf') { pdfOpen = true; return; }
    try {
      const b = await (await api.raw(`/sales/incoming/${doc.id}/file`)).blob();
      const url = URL.createObjectURL(b);
      const a = document.createElement('a');
      a.href = url; a.download = doc.datei_name || `${doc.belegnr}.bin`; a.click();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
    } catch (err) { fail(err); }
  }

  // a further file (v37: the private receipts of a contribution): always downloaded
  async function showAttachment(a) {
    try {
      const b = await (await api.raw(`/sales/incoming/${doc.id}/attachments/${a.nr}`)).blob();
      const url = URL.createObjectURL(b);
      const el = document.createElement('a');
      el.href = url; el.download = a.datei_name || `${doc.belegnr}-${a.nr}`; el.click();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
    } catch (err) { fail(err); }
  }

  // ---- own receipt / contribution in kind (v37) ----
  let ownOpen = $state(false);
  let ownKind = $state('eigenbeleg');
  function openOwn(k) { ownKind = k; ownOpen = true; }
  function ownCreated(d) {
    toast(t('incoming.captured', { nr: d.belegnr }));
    load();
    openDoc(d.id);
  }

  // ---- payment ----
  let payOpen = $state(false);
  let payFor = $state(null);
  let payForm = $state(null);
  let ownBanks = $state([]);
  // refund: "Erstattung erhalten" (money from the supplier for a credit: credit note, over-payment)
  async function openPay(id, saldo, refund = false) {
    payFor = { id, saldo, refund };
    payForm = { am: localToday(), betrag: '', konto: 'bank', bankkonto_id: '', gebuehr: '', text: '' };
    payOpen = true;
    try {
      ownBanks = (await api.get('/company/bank-accounts')).filter((b) => b.aktiv);
      const std = ownBanks.find((b) => b.standard) ?? ownBanks[0];
      if (std) payForm.bankkonto_id = String(std.id);
    } catch { ownBanks = []; }
  }
  // a date in a locked month is booked in the first open one: say so first
  async function lateOk(am) {
    if (!am) return true;
    try {
      const bd = await api.get(`/sales/periods/booking-date${qs({ datum: am })}`);
      return !bd.hinweis || (await ask({ title: t('sales.late_booking'), text: bd.hinweis, ok: t('sales.late_booking_ok') }));
    } catch { return true; }
  }
  async function pay(e) {
    e.preventDefault();
    if (busy) return;
    const num = (v) => (String(v ?? '').trim() === '' ? null : decInput(v));
    const betrag = num(payForm.betrag), gebuehr = num(payForm.gebuehr);
    if ((payForm.betrag.trim() !== '' && betrag === null) || (payForm.gebuehr.trim() !== '' && gebuehr === null)) { fail(new Error(t('sales.bad_amount'))); return; }
    const cash = payForm.konto === 'kasse';
    const open = Number(payFor.saldo);
    let ueberzahlung = false;
    if (payFor.refund) {
      const amount = betrag ?? -open;
      if (amount > -open) { fail(new Error(t('sales.refund_too_much', { betrag: euro(-open) }))); return; }
      const konto = t(`sales.pay_${payForm.konto === 'kasse' ? 'cash' : payForm.konto}`);
      if (!(await ask({ title: t('incoming.refund'), text: t('incoming.refund_text', { betrag: euro(amount), konto, am: date(payForm.am) }), ok: t('sales.refund_book') }))) return;
    } else if (betrag !== null && Number(betrag) > open) {
      // more than is open: a credit with the supplier, only when confirmed
      if (!(await ask({ title: t('incoming.overpay'), text: t('incoming.overpay_text', { betrag: euro(betrag), offen: euro(Math.max(open, 0)), rest: euro(Number(betrag) - Math.max(open, 0)) }), ok: t('incoming.overpay_ok'), danger: true }))) return;
      ueberzahlung = true;
    }
    if (!(await lateOk(payForm.am))) return;
    busy = true;
    if (payFor.refund) {
      try {
        const r = await api.post(`/sales/incoming/${payFor.id}/refund`, {
          confirm: true, am: payForm.am || null, betrag, konto: payForm.konto,
          bankkonto_id: payForm.konto === 'bank' && payForm.bankkonto_id ? Number(payForm.bankkonto_id) : null,
        });
        payOpen = false;
        toast(t('incoming.refund_booked', { saldo: euro(r.saldo ?? 0) }));
        if (docOpen && doc?.id === payFor.id) setDoc(await api.get(`/sales/incoming/${doc.id}`));
        else load();
      } catch (err) { fail(err); } finally { busy = false; }
      return;
    }
    try {
      // the dialog is the confirmation: its button books, the hint says bookings are final
      const r = await api.post(`/sales/incoming/${payFor.id}/payment`, { ueberzahlung,
        confirm: true, am: payForm.am || null, betrag, konto: payForm.konto,
        bankkonto_id: payForm.konto === 'bank' && payForm.bankkonto_id ? Number(payForm.bankkonto_id) : null,
        gebuehr: cash ? null : gebuehr,
        text: payForm.text.trim() || null,
      });
      payOpen = false;
      toast(t('sales.payment_booked', { saldo: euro(r.saldo ?? 0) }));
      if (docOpen && doc?.id === payFor.id) setDoc(await api.get(`/sales/incoming/${doc.id}`));
      else load();
    } catch (err) { fail(err); } finally { busy = false; }
  }
  const bankLabel = (b) => [b.bezeichnung, b.iban ? `…${String(b.iban).slice(-4)}` : ''].filter(Boolean).join(' ');

  // ---- mail ----
  let polling = $state(false);
  async function poll() {
    polling = true;
    try {
      const r = await api.post('/sales/incoming/poll', {});
      if (r.hinweis) toast(r.hinweis, 'warn', 10000);
      else toast(t('incoming.polled', { n: r.erfasst, m: r.mails, f: r.fehler, p: r.zu_pruefen ?? 0 }));
      if (r.uebersprungen) toast(t('incoming.polled_skipped', { n: r.uebersprungen }), 'warn', 8000);
      // order confirmations are no incoming documents: the AB fetch took them (Bestellungen)
      if (r.auftragsbestaetigungen || r.ab_abruf?.erfasst) toast(t('incoming.polled_ab', { n: r.auftragsbestaetigungen ?? 0, m: r.ab_abruf?.erfasst ?? 0 }), 'ok', 8000);
      load();
      loadMails();
    } catch (err) { fail(err); } finally { polling = false; }
  }
  // mails of the account that gave no document or were not moved yet
  let mails = $state([]);
  async function loadMails() {
    try { mails = await api.get('/sales/incoming/mails'); } catch (e) { fail(e); }
  }
  $effect(() => { if (view === 'incoming') loadMails(); });
  async function retryMail(m) {
    try { await api.post(`/sales/incoming/mails/${m.id}/retry`, {}); toast(t('incoming.mail_retried')); loadMails(); } catch (err) { fail(err); }
  }
  const statusClass = (s) => ({ neu: 'copper', freigegeben: 'ok', storniert: 'muted', verworfen: 'muted' })[s] ?? '';
  // payment state of a released document (derived from its bookings by the server)
  const payClass = (z) => ({ offen: 'copper', teilweise_bezahlt: 'warn', bezahlt: 'ok', guthaben: 'copper' })[z] ?? '';
  const payAccount = (k) => (k ? t(k === 'privat' ? 'incoming.pay_private' : `sales.pay_${k === 'kasse' ? 'cash' : k}`) : '');
</script>

{#snippet fields(f, editable)}
  <div class="grid">
    <label class="field wide">{t('incoming.supplier')}
      {#if editable}<SearchSelect bind:value={f.adr_id} options={supplierOptions} empty="—" />{:else}<input value={doc?.lieferant_name ?? ''} disabled />{/if}
    </label>
    {#if f.lieferant_name && !f.adr_id}<p class="small warn wide">{t('incoming.supplier_unknown', { name: f.lieferant_name })}</p>{/if}
    <label class="field">{t('incoming.their_number')}<input bind:value={f.fremd_belegnr} disabled={!editable} maxlength="60" /></label>
    <label class="field" title={t('incoming.their_order_hint')}>{t('incoming.their_order')}<input bind:value={f.lieferant_auftrag} disabled={!editable} maxlength="60" /></label>
    <label class="field">{t('incoming.doc_date')}<input type="date" bind:value={f.belegdatum} disabled={!editable} /></label>
    <label class="field">{t('incoming.received')}<input type="date" bind:value={f.eingang_am} disabled={!editable || !!doc?.id} /></label>
    <label class="field">{t('sales.due')}<input type="date" bind:value={f.faellig} disabled={!editable} /></label>
    <label class="field">{t('incoming.gross')}<input bind:value={f.brutto} inputmode="decimal" disabled={!editable} required={editable} /></label>
    <label class="field">{t('incoming.doc_type')}
      <!-- an e-invoice's code is fixed; 380/381 by hand only without one -->
      <select bind:value={f.belegtyp} disabled={!editable || typeFixed(f)}>
        <option value={f.belegtyp_alt === '380' ? '380' : ''}>{t('incoming.type.380')}</option>
        <option value={CREDIT_NOTE}>{t('incoming.type.381')}</option>
        {#if f.belegtyp && !['', '380', CREDIT_NOTE].includes(f.belegtyp)}<option value={f.belegtyp}>{f.belegtyp}</option>{/if}
      </select>
    </label>
    {#if f.belegtyp === CREDIT_NOTE}
      <label class="field">{t('incoming.original')}
        {#if editable}<SearchSelect bind:value={f.bezug_id} options={refOptions(f)} empty="—" />{:else}<input value={doc?.bezug_belegnr ?? ''} disabled />{/if}
      </label>
      <p class="small muted wide">{t('incoming.credit_hint')}</p>
    {/if}
    <label class="field wide">{t('incoming.case_label')}
      <select bind:value={f.buchungsfall} disabled={!editable}>
        <option value="">—</option>
        {#each DOC_CASES as c}<option value={c}>{caseLabel(c)}</option>{/each}
        {#if f.buchungsfall && !DOC_CASES.includes(f.buchungsfall)}<option value={f.buchungsfall}>{f.buchungsfall}</option>{/if}
      </select>
    </label>
    {#if f.buchungsfall === ASSET_CASE}
      <!-- a fixed asset (v47): one depreciation method for now; booked yearly by "AfA buchen" -->
      <label class="field wide">{t('assets.method')}
        <select value={AFA_METHODS[0]} disabled>
          {#each AFA_METHODS as m}<option value={m}>{t(`assets.method.${m}`)}</option>{/each}
        </select>
      </label>
      <p class="small muted wide">{t('assets.hint')}</p>
    {/if}
    <details class="wide" open={MONEY_FIELDS.slice(1).some((k) => f[k])}>
      <summary class="small">{t('incoming.per_rate')}</summary>
      <div class="grid3">
        {#each MONEY_FIELDS.slice(1) as k}<label class="field">{t(`incoming.${k}`)}<input bind:value={f[k]} inputmode="decimal" disabled={!editable} /></label>{/each}
      </div>
      {#if !amountsOk(f, decInput)}<p class="small warn">{t('incoming.sum_mismatch')}</p>{/if}
    </details>
    <label class="field wide">{t('journal.text')}<input bind:value={f.text} disabled={!editable} maxlength="250" /></label>
    <label class="field">{t('incoming.paid_already')}
      <select bind:value={f.zahlungsart} disabled={!editable}>
        <option value="">{t('incoming.open_payable')}</option>
        <option value="bank">{t('sales.pay_bank')}</option>
        <option value="kasse">{t('sales.pay_cash')}</option>
        <option value="paypal">{t('sales.pay_paypal')}</option>
        <option value="privat">{t('incoming.pay_private')}</option>
      </select>
    </label>
    {#if f.zahlungsart}<label class="field">{t('sales.paid_on')}<input type="date" bind:value={f.bezahlt_am} disabled={!editable} required={editable && f.zahlungsart !== 'privat'} /></label>
    {:else if !editable && f === form && doc?.letzte_zahlung_am}<label class="field">{t('sales.paid_on')}<input value={`${date(doc.letzte_zahlung_am)} · ${payAccount(doc.letzte_zahlung_konto)}`} disabled /></label>{/if}
    {#if f.zahlungsart === 'privat'}<p class="small muted wide">{t('incoming.pay_private_hint')}</p>{/if}
    <label class="field wide">{t('incoming.note')}<textarea rows="2" bind:value={f.bemerkung} disabled={!editable}></textarea></label>
  </div>
{/snippet}

<div class="toolbar">
  {#if view === 'incoming'}
    <select bind:value={status} aria-label={t('incoming.status_label')}>
      <option value="">{t('incoming.all')}</option>
      {#each ['neu', 'freigegeben', 'offen', 'teilweise_bezahlt', 'bezahlt', 'guthaben', 'verworfen', 'storniert'] as s}<option value={s}>{t(`incoming.status.${s}`)}</option>{/each}
    </select>
    <input type="search" class="grow" bind:value={q} oninput={onQ} placeholder={t('incoming.search')} aria-label={t('incoming.search')} />
    <button class="btn" onclick={poll} disabled={polling} title={t('incoming.poll_hint')}>{t('incoming.poll')}</button>
    <button class="btn" onclick={() => openOwn('eigenbeleg')} title={t('own.own_hint')}>{t('own.own_create')}</button>
    <button class="btn" onclick={() => openOwn('einlagebeleg')} title={t('own.deposit_hint')}>{t('own.deposit_create')}</button>
    <button class="btn primary" onclick={openCapture}>{t('incoming.capture')}</button>
  {:else}
    <span class="grow small muted">{t('incoming.payables_intro')}</span>
  {/if}
</div>

{#if view === 'incoming' && mails.length}
  <section class="panel mails">
    <h4>{t('incoming.mail_problems')}</h4>
    <p class="small muted">{t('incoming.mail_problems_intro')}</p>
    <table class="data small">
      <tbody>
        {#each mails as m (m.id)}
          <tr>
            <td class="mono">{dateTime(m.zeit)}</td>
            <td>{m.von ?? ''}<div class="small muted">{m.betreff ?? m.message_id}</div></td>
            <td><span class={m.status === 'fehler' ? 'bad' : 'warn'}>{t(`incoming.mail_status.${m.status}`)}</span>{#if m.fehler}<div class="small">{m.fehler}</div>{/if}</td>
            <td>{#if m.status === 'fehler' || m.status === 'uebersprungen'}<button class="btn small" type="button" onclick={() => retryMail(m)}>{t('incoming.mail_retry')}</button>{/if}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </section>
{/if}

<section class="panel">
  {#if view === 'incoming'}
    {#if rows.length}
      <table class="data">
        <thead><tr>
          <th>{t('incoming.number')}</th><th>{t('incoming.supplier')}</th><th>{t('incoming.their_number')}</th><th>{t('incoming.doc_date')}</th>
          <th class="num">{t('incoming.gross')}</th><th>{t('incoming.case_label')}</th><th>{t('incoming.status_label')}</th><th class="num">{t('journal.balance')}</th>
        </tr></thead>
        <tbody>
          {#each rows as r (r.id)}
            <tr class="click" onclick={() => openDoc(r.id)}>
              <td class="mono"><button class="link mono" type="button" onclick={(e) => { e.stopPropagation(); openDoc(r.id); }}>{r.belegnr}</button>{#if r.quelle === 'imap'} <span class="small muted" title={t('incoming.from_mail')}>✉</span>{/if}{#if r.art}<div class="small copper">{t(`own.kind.${r.art}`)}</div>{/if}{#if r.gutschrift}<div class="small copper">{t('incoming.type.381')}</div>{/if}</td>
              <td>{r.lieferant_name ?? ''}{#if r.kreditor_nr}<div class="small muted mono">{r.kreditor_nr}</div>{/if}</td>
              <td class="mono">{r.fremd_belegnr ?? ''}</td>
              <td class="mono">{date(r.belegdatum)}</td>
              <td class="num mono">{r.brutto != null ? euro(r.brutto) : ''}</td>
              <td>{caseLabel(r.buchungsfall)}</td>
              <td><span class={statusClass(r.status)}>{t(`incoming.status.${r.status}`)}</span>{#if r.zahlstatus}<div class="small {payClass(r.zahlstatus)}">{t(`incoming.paystate.${r.zahlstatus}`)}</div>{/if}</td>
              <td class="num mono">{r.saldo != null ? euro(r.saldo) : ''}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else if loaded}
      <p class="empty">{t('incoming.empty')}</p>
    {/if}
  {:else if payables.length}
    <table class="data">
      <thead><tr>
        <th>{t('incoming.number')}</th><th>{t('incoming.supplier')}</th><th>{t('incoming.their_number')}</th><th>{t('incoming.doc_date')}</th><th>{t('sales.due')}</th>
        <th class="num">{t('sales.amount')}</th><th class="num">{t('journal.paid')}</th><th class="num">{t('journal.balance')}</th><th></th>
      </tr></thead>
      <tbody>
        {#each payables as o (o.eingangsbeleg_id)}
          <tr>
            <td class="mono"><button class="link mono" onclick={() => openDoc(o.eingangsbeleg_id)}>{o.belegnr}</button>{#if o.gutschrift}<div class="small copper">{t('incoming.type.381')}</div>{/if}</td>
            <td>{o.lieferant_name ?? ''}{#if o.kreditor_nr}<div class="small muted mono">{o.kreditor_nr}</div>{/if}</td>
            <td class="mono">{o.fremd_belegnr ?? ''}</td>
            <td class="mono">{date(o.belegdatum)}</td>
            <td class="mono">{date(o.faellig)}{#if o.tage_ueberfaellig}<div class="small bad">{t('journal.overdue_days', { n: o.tage_ueberfaellig })}</div>{/if}</td>
            <td class="num mono">{o.betrag != null ? euro(o.betrag) : ''}</td>
            <td class="num mono">{euro(o.bezahlt ?? 0)}</td>
            <td class="num mono"><strong>{euro(o.saldo)}</strong></td>
            <td>{#if Number(o.saldo) > 0}<button class="btn small" onclick={() => openPay(o.eingangsbeleg_id, o.saldo)}>{t('sales.record_payment')}</button>{:else if Number(o.saldo) < 0}<button class="btn small" onclick={() => openPay(o.eingangsbeleg_id, o.saldo, true)} title={t('incoming.refund_hint')}>{t('incoming.refund')}</button>{/if}</td>
          </tr>
        {/each}
      </tbody>
      <tfoot><tr><td colspan="7">{t('journal.open_sum')}</td><td class="num mono"><strong>{euro(openSum)}</strong></td><td></td></tr></tfoot>
    </table>
  {:else if loaded}
    <p class="empty">{t('incoming.no_payables')}</p>
  {/if}
</section>

<Modal bind:open={capOpen} title={t('incoming.capture')} width={640}>
  {#if capForm}
    <form id={`cap-${uid}`} class="form" onsubmit={capture}>
      <label class="field">{t('incoming.file')}<input type="file" accept=".pdf,.xml,application/pdf,application/xml,text/xml,image/*" onchange={pickFile} /></label>
      {#if capRead}
        <div class="note">
          <strong>{t(`incoming.format.${capRead.format}`)}</strong>
          {#if capRead.treffer} · {t(`incoming.match.${capRead.treffer}`, { name: capRead.adr_name ?? '' })}{/if}
          {#if capRead.kreditor_nr} · {t('incoming.creditor')} <span class="mono">{capRead.kreditor_nr}</span>{/if}
          {#if capRead.ki} · {t('incoming.ai_by', { server: capRead.ki.server, modell: capRead.ki.modell })}{/if}
          {#each capRead.hinweise ?? [] as h}<div class="small warn">{h}</div>{/each}
        </div>
      {:else if capBusy}
        <p class="small muted">{t('incoming.reading')}</p>
      {/if}
      {@render fields(capForm, true)}
      <p class="small muted">{t('incoming.capture_hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (capOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`cap-${uid}`} disabled={capBusy}>{t('incoming.capture_ok')}</button>
  {/snippet}
</Modal>

<Modal bind:open={docOpen} title={doc ? `${t('incoming.doc')} ${doc.belegnr}` : ''} width={720}>
  {#if doc && form}
    <form id={`doc-${uid}`} class="form" onsubmit={save}>
      <p class="small">
        <span class={statusClass(doc.status)}>{t(`incoming.status.${doc.status}`)}</span>
        {#if doc.kreditor_nr} · {t('incoming.creditor')} <span class="mono">{doc.kreditor_nr}</span>{/if}
        · {doc.art ? t(`own.kind.${doc.art}`) : t(`incoming.source.${doc.quelle}`)}{#if doc.message_id} <span class="small muted">({doc.postfach})</span>{/if}
        {#if doc.bestellung_nr} · {t('incoming.order')} <span class="mono">{doc.bestellung_nr}</span>{/if}
        {#if doc.freigegeben_am} · {t('incoming.released_on', { am: dateTime(doc.freigegeben_am), von: doc.freigegeben_von ?? '' })}{/if}
        {#if doc.saldo != null} · {t('journal.balance')} <strong class="mono">{euro(doc.saldo)}</strong>{/if}
        {#if doc.zahlstatus} · <span class={payClass(doc.zahlstatus)}>{t(`incoming.paystate.${doc.zahlstatus}`)}</span>{/if}
        {#if doc.letzte_zahlung_am} · {t('incoming.last_payment', { am: date(doc.letzte_zahlung_am), konto: payAccount(doc.letzte_zahlung_konto) })}{/if}
      </p>
      {#if doc.warnungen?.length}
        <div class="note warnbox" role="alert">
          <strong>{t('incoming.warnings')}</strong>
          <ul>{#each doc.warnungen as w}<li>{w}</li>{/each}</ul>
        </div>
      {/if}
      {@render fields(form, doc.status === 'neu' && !aiBusy)}
      {#if doc.anhaenge?.length || (canAttach(doc))}
        <h4>{t('own.attachments')}</h4>
        <ul class="files">
          {#each doc.anhaenge ?? [] as a (a.nr)}
            <li><button class="link" type="button" onclick={() => showAttachment(a)}>{a.datei_name ?? `${t('own.attachment')} ${a.nr}`}</button> <span class="small muted mono" title="SHA-256">{a.datei_sha256.slice(0, 12)}…</span></li>
          {/each}
        </ul>
        {#if canAttach(doc)}
          <label class="btn small" class:disabled={busy}>{t('own.attach_more')}<input type="file" multiple hidden accept=".pdf,application/pdf,image/*" onchange={addAttachments} disabled={busy} /></label>
          <span class="small muted">{t('own.attach_more_hint')}</span>
        {/if}
      {/if}
      {#if doc.nachweise?.length || canProve(doc)}
        <h4>{t('proof.section')}</h4>
        {#if doc.nachweise?.length}
          <table class="data small proofs">
            <tbody>
              {#each doc.nachweise as p (p.nr)}
                <tr class:invalid={!p.gueltig}>
                  <td class="mono">N{p.nachweis_nr}</td>
                  <td><button class="link" type="button" onclick={() => showAttachment(p)}>{p.datei_name ?? `${t('proof.proof')} N${p.nachweis_nr}`}</button>
                    {#if p.datei_groesse}<span class="small muted"> {size(p.datei_groesse)}</span>{/if}
                    {#if p.bemerkung}<div class="small">{p.bemerkung}</div>{/if}</td>
                  <td><span class="mono small" title={p.datei_sha256}>{p.datei_sha256.slice(0, 12)}…</span>
                    <button class="btn small" type="button" onclick={() => copyHash(p.datei_sha256)} title={t('proof.copy_hash')} aria-label={t('proof.copy_hash')}>⧉</button></td>
                  <td class="small">{p.erfasst_am ? dateTime(p.erfasst_am) : ''}{#if p.erfasst_von} · {p.erfasst_von}{/if}</td>
                  <td class="small">{#if p.gueltig}<span class="ok">{t('proof.valid')}</span>{:else}<span class="bad">{t('proof.invalid_state')}</span>
                    <div class="muted">{p.ungueltig_grund} ({p.ungueltig_am ? dateTime(p.ungueltig_am) : ''}{#if p.ungueltig_von}, {p.ungueltig_von}{/if})</div>{/if}</td>
                  <td>{#if p.gueltig}<button class="btn small" type="button" onclick={() => invalidateProof(p)} disabled={busy}>{t('proof.invalid')}</button>{/if}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        {/if}
        {#if canProve(doc)}
          <button class="btn small" type="button" onclick={openProof} disabled={busy}>{t('proof.add')}</button>
          <span class="small muted">{t('proof.hint')}</span>
        {/if}
      {/if}
      {#if doc.status === 'neu'}<p class="small muted">{t('incoming.release_hint')}</p>{/if}
      {#if doc.vorkasse?.length}
        <h4>{t('prepay.section')}</h4>
        <table class="data small">
          <tbody>
            {#each doc.vorkasse as p (p.id)}
              <tr class:rev={p.status === 'storniert'}>
                <td class="mono">{p.buchungsnr ?? ''}</td><td class="mono">{date(p.am)}</td><td>{payAccount(p.konto)}</td>
                <td class="num mono">{euro(p.betrag)}</td>
                <td><span class={p.status === 'verrechnet' ? 'ok' : p.status === 'storniert' ? 'muted' : 'copper'}>{t(`prepay.state.${p.status}`)}</span>{#if p.anlage} <span class="small muted">{t('prepay.asset_short')}</span>{/if}
                  {#each (p.verrechnungen ?? []).filter((c) => !c.storno_id) as c (c.id)} <span class="small muted mono" title={t('prepay.use_title')}>{c.eingangsbeleg_nr ?? ''} {euro(c.betrag)}</span>{/each}
                  {#if p.status === 'teilweise'} <span class="small">{t('prepay.rest', { betrag: euro(p.rest) })}</span>{/if}</td>
                <td>{#if p.status !== 'storniert'}<button type="button" class="btn small" onclick={() => cancelPrepay(p)} disabled={busy}>{t('prepay.cancel')}</button>{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
      {#if doc.buchungen?.length}
        <h4>{t('journal.bookings')}</h4>
        <table class="data small">
          <tbody>
            {#each doc.buchungen as b (b.id)}
              <tr class:rev={b.storno_von_id}>
                <td class="mono">{b.buchungsnr}</td><td class="mono">{date(b.belegdatum)}</td><td>{t(`journal.kind.${b.belegart}`)}</td>
                <td class="mono">{b.soll_konto} / {b.haben_konto}</td><td class="num mono">{euro(b.betrag)}</td>
                <td>{#if reversible(b) && doc.status === 'freigegeben'}<button type="button" class="btn small" onclick={() => cancelPayment(b)} disabled={busy}>{t(isRefund(b) ? 'incoming.cancel_refund' : 'sales.cancel_payment')}</button>{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {/if}
    </form>
  {/if}
  {#snippet actions()}
    {#if doc?.datei_sha256}<button class="btn" type="button" onclick={showFile}>{doc.datei_typ === 'application/pdf' ? t('pdf.show') : t('pdf.download')}</button>{/if}
    {#if aiReady && aiReadable(doc)}
      <button class="btn" type="button" onclick={aiRead} disabled={busy || aiBusy} title={t('incoming.ai_read_hint')}>{aiBusy ? t('incoming.ai_reading') : t('incoming.ai_read')}</button>
    {/if}
    {#if doc?.status === 'neu'}
      <button class="btn danger" type="button" onclick={discard} disabled={busy || aiBusy}>{t('incoming.discard')}</button>
      {#if canPrepay(doc)}<button class="btn" type="button" onclick={openPrepay} disabled={busy || aiBusy} title={t('prepay.hint')}>{t('prepay.record')}</button>{/if}
      <button class="btn" type="submit" form={`doc-${uid}`} disabled={busy || aiBusy}>{t('common.save')}</button>
      <button class="btn primary" type="button" onclick={release} disabled={busy || aiBusy}>{t('incoming.release')}</button>
    {:else if doc?.status === 'freigegeben'}
      <button class="btn danger" type="button" onclick={cancelDoc} disabled={busy}>{t('incoming.cancel')}</button>
      {#if Number(doc.saldo) > 0 && !doc.gutschrift}<button class="btn primary" type="button" onclick={() => openPay(doc.id, doc.saldo)}>{t('sales.record_payment')}</button>{/if}
      {#if Number(doc.saldo) < 0}<button class="btn primary" type="button" onclick={() => openPay(doc.id, doc.saldo, true)} title={t('incoming.refund_hint')}>{t('incoming.refund')}</button>{/if}
    {/if}
    <button class="btn" type="button" onclick={() => (docOpen = false)}>{t('common.close')}</button>
  {/snippet}
</Modal>

<Modal bind:open={payOpen} title={t(payFor?.refund ? 'incoming.refund' : 'sales.record_payment')} width={460}>
  {#if payFor && payForm}
    <form id={`ipay-${uid}`} class="form" onsubmit={pay}>
      <p class="small">{t('journal.balance')}: <strong class="mono">{euro(payFor.saldo)}</strong>{#if payFor.refund} <span class="small muted">{t('incoming.credit_with_supplier')}</span>{/if}</p>
      <label class="field">{t(payFor.refund ? 'sales.refunded_on' : 'sales.paid_on')}<input type="date" bind:value={payForm.am} required /></label>
      <label class="field">{t('sales.amount')}<input bind:value={payForm.betrag} inputmode="decimal" placeholder={t(payFor.refund ? 'sales.refund_all' : 'sales.payment_rest')} /></label>
      <label class="field">{t('sales.pay_account')}
        <select bind:value={payForm.konto}>
          <option value="bank">{t('sales.pay_bank')}</option>
          <option value="kasse">{t('sales.pay_cash')}</option>
          <option value="paypal">{t('sales.pay_paypal')}</option>
        </select>
      </label>
      {#if payForm.konto === 'bank' && ownBanks.length}
        <label class="field">{t('sales.pay_own_bank')}
          <select bind:value={payForm.bankkonto_id}>
            {#each ownBanks as b (b.id)}<option value={String(b.id)}>{bankLabel(b)}</option>{/each}
          </select>
        </label>
      {/if}
      {#if payForm.konto !== 'kasse' && !payFor.refund}<label class="field">{t('sales.pay_fee')}<input bind:value={payForm.gebuehr} inputmode="decimal" /></label>{/if}
      {#if !payFor.refund}<label class="field">{t('incoming.pay_text')}<input bind:value={payForm.text} maxlength="60" placeholder={t('incoming.pay_text_default')} /></label>
        <p class="small muted">{t('incoming.prepayment_hint')}</p>{/if}
      <p class="small muted">{t(payFor.refund ? 'incoming.refund_hint' : 'incoming.payment_hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (payOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`ipay-${uid}`} disabled={busy}>{t(payFor?.refund ? 'sales.refund_book' : 'sales.book_payment')}</button>
  {/snippet}
</Modal>

<PrepaymentDialog bind:open={prepayOpen} reference={prepayRef} onbooked={prepaid} />

<OwnReceiptDialog bind:open={ownOpen} kind={ownKind} oncreated={ownCreated} />

{#if doc}<PdfPreview bind:open={pdfOpen} path={`/sales/incoming/${doc.id}/file`} filename={doc.datei_name ?? `${doc.belegnr}.pdf`} title={doc.belegnr} />{/if}


<Modal bind:open={ppickOpen} title={t('prepay.pick_title')} width={640} name="prepay-pick">
  {#if ppick}
    <p class="small">{t('prepay.pick_text')}</p>
    <table class="data">
      <thead><tr><th></th><th>{t('sales.paid_on')}</th><th>{t('prepay.order_no')}</th><th class="num">{t('prepay.open')}</th><th class="num">{t('prepay.use')}</th></tr></thead>
      <tbody>
        {#each ppick.list as p (p.id)}
          <tr>
            <td><input type="checkbox" aria-label={t('prepay.pick_one', { nr: p.buchungsnr ?? p.id })} checked={ppick.chosen.includes(p.id)} onchange={(e) => togglePrepay(p.id, e.currentTarget.checked)} /></td>
            <td>{date(p.am)}</td>
            <td class="mono">{p.lieferant_auftrag ?? p.buchungsnr ?? '–'}{#if p.anlage} <span class="small muted">{t('prepay.asset_short')}</span>{/if}</td>
            <td class="num mono">{euro(p.offen)}</td>
            <td class="num mono">{p.gewaehlt ? euro(p.betrag) : '–'}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => ppickDone(null)}>{t('common.cancel')}</button>
    <button class="btn" type="button" onclick={() => ppickDone([])}>{t('prepay.pick_none')}</button>
    <button class="btn primary" type="button" onclick={() => ppickDone([...ppick.chosen])}>{t('prepay.pick_ok')}</button>
  {/snippet}
</Modal>

<Modal bind:open={proofOpen} title={doc ? `${t('proof.add')} – ${doc.belegnr}` : ''} width={520} name="proof-add">
  {#key proofRun}
  <form id={`proof-${uid}`} class="form" onsubmit={addProof}>
    <p class="small">{t('proof.dialog_text')}</p>
    <label>{t('proof.file')}<input type="file" accept=".pdf,application/pdf,image/*,.xml" required onchange={(e) => (proofFile = e.currentTarget.files?.[0] ?? null)} /></label>
    <label>{t('proof.note')}<textarea rows="2" maxlength="500" bind:value={proofNote} placeholder={t('proof.note_example')}></textarea></label>
  </form>
  {/key}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (proofOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`proof-${uid}`} disabled={busy || !proofFile}>{t('proof.add_ok')}</button>
  {/snippet}
</Modal>

<Modal bind:open={pickOpen} title={t('wenr.pick_title')} width={680} name="wenr-pick">
  {#if pick}
    <p class="small">{t(pick.gutschrift ? 'wenr.pick_text_credit' : 'wenr.pick_text')}</p>
    <table class="data">
      <thead><tr><th></th><th>{t('wenr.receipt')}</th><th>{t('wenr.order')}</th><th>{t('wenr.item')}</th><th class="num">{t('wenr.pieces')}</th><th class="num">{t('wenr.open')}</th></tr></thead>
      <tbody>
        {#each pick.kandidaten as k (k.bewegung_id)}
          <tr>
            <td><input type="checkbox" aria-label={t('wenr.pick_one', { id: k.bewegung_id })} checked={pick.chosen.includes(k.bewegung_id)} onchange={(e) => togglePick(k.bewegung_id, e.currentTarget.checked)} /></td>
            <td>{date(k.datum)}</td>
            <td class="mono">{k.auftrag ?? k.belegnr ?? '–'}</td>
            <td>{k.bezeichnung ?? '–'}</td>
            <td class="num">{k.stueck ?? ''}</td>
            <td class="num mono">{euro(k.offen)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => pickDone(null)}>{t('common.cancel')}</button>
    <button class="btn" type="button" onclick={() => pickDone([])}>{t('wenr.pick_none')}</button>
    <button class="btn primary" type="button" disabled={!pick?.chosen.length} onclick={() => pickDone([...pick.chosen])}>{t('wenr.pick_ok')}</button>
  {/snippet}
</Modal>
<style>
  .toolbar { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .grow { flex: 1; min-width: 12em; }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  .grid { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s2) var(--s3); }
  .grid3 { display: grid; grid-template-columns: repeat(3, 1fr); gap: var(--s2) var(--s3); margin-top: var(--s2); }
  .wide { grid-column: 1 / -1; }
  tr.click { cursor: pointer; }
  tr.rev td { color: var(--ink-2); font-style: italic; }
  td { vertical-align: top; }
  tfoot td { font-weight: 600; border-top: 1px solid var(--line-2); }
  .note { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--line-2); background: var(--silk); }
  .warn { color: var(--amber-ink, #8a5a00); }
  .warnbox { border-color: var(--amber-ink, #8a5a00); color: var(--amber-ink, #8a5a00); margin-bottom: var(--s2); }
  .warnbox ul { margin: var(--s1, 4px) 0 0; padding-left: 1.2em; }
  .mails { margin-bottom: var(--s3); }
  .bad { color: var(--danger, #b00020); }
  .ok { color: var(--ok, #2e7d32); }
  .copper { color: var(--copper, #b0652b); }
  .muted { color: var(--ink-2); }
  button.link { background: none; border: 0; padding: 0; color: var(--link, inherit); text-decoration: underline; cursor: pointer; }
  h4 { margin: var(--s2) 0 0; }
  .files { margin: var(--s1, 4px) 0; padding-left: 1.2em; }
  /* an invalid proof stays listed, struck through, with its reason */
  tr.invalid td:nth-child(-n+4) { text-decoration: line-through; color: var(--ink-2); }
  .proofs { margin: var(--s1, 4px) 0; }
</style>
