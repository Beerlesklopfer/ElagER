<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Sales: invoices (draft → issue → paid / cancellation). Issuing and cancelling
  // always ask first; the server refuses them without confirm: true. Issued
  // invoices (and payment reminders for overdue ones) are sent by e-mail from
  // the server (SMTP, [Mail] of elager.ini) after the same kind of check.
  // Offers (#/sales/offers/<id>) live in their own component, a tab of this view,
  // as does the bookkeeping (#/sales/journal: journal and open items). A payment is
  // booked in the journal ("Zahlung erfassen"); the status follows from the balance.
  import { route, go, setLeaveGuard } from '../lib/router.svelte.js';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import SearchSelect from '../components/SearchSelect.svelte';
  import { ask, askDelete, leaveGuard } from '../lib/confirm.svelte.js';
  import { euro, date, dateTime, qty } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { decInput, decShow, lineNet as netOf, localToday, recipientsOk, UNITS } from '../lib/sales.js';
  import Modal from '../components/Modal.svelte';
  import PdfPreview from '../components/PdfPreview.svelte';
  import Offers from '../components/Offers.svelte';
  import CustomerAbs from '../components/CustomerAbs.svelte';
  import Journal from '../components/Journal.svelte';
  import { app } from '../lib/app.svelte.js';

  const uid = $props.id();
  const STATES = ['', 'Entwurf', 'offen', 'bezahlt', 'storniert'];
  let status = $state('');
  let q = $state('');
  let rows = $state([]);
  let timer;

  async function load() {
    try { rows = await api.get(`/sales/invoices${qs({ status, q })}`); } catch (e) { fail(e); }
  }
  $effect(() => { status; load(); });
  $effect(() => { if (!lookups.addresses.length) loadLookups().catch(() => {}); });
  function onQ() { clearTimeout(timer); timer = setTimeout(load, 200); }

  const statusText = (r) => (r.ueberfaellig ? t('sales.overdue') : t(`sales.status.${r.status}`));
  const statusClass = (r) => (r.ueberfaellig ? 'bad' : { ausgestellt: 'copper', bezahlt: 'ok' }[r.status] ?? '');
  // only addresses marked as customer (Adressen → checkbox Kunde), not locked;
  // an address already on the open draft stays selectable
  const customers = $derived(
    lookups.addresses.filter((a) => (Number(a.kunde) && !Number(a.gesperrt)) || a.id === inv?.adr_id),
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
      const r = await api.post('/sales/invoices', {
        adr_id: newAdr ? Number(newAdr) : null,
        projekt_id: newProject ? Number(newProject) : null,
        projekt_positionen: newMode,
      });
      newOpen = false;
      go('sales', r.id);
      load();
    } catch (err) { fail(err); }
  }

  // ---- one invoice ----
  let inv = $state(null);
  let form = $state(null);
  let dirty = $state(false);
  const draft = $derived(inv?.status === 'Entwurf');

  function toForm(i) {
    return {
      adr_id: i.adr_id,
      kunde_name: i.kunde.name, kunde_zusatz: i.kunde.zusatz, kunde_strasse: i.kunde.strasse,
      kunde_plz: i.kunde.plz, kunde_ort: i.kunde.ort, kunde_land: i.kunde.land, kunde_ustidnr: i.kunde.ustidnr,
      leistung_von: i.leistung_von ?? '', leistung_bis: i.leistung_bis ?? '', faellig: i.faellig ?? '',
      projekt_id: i.projekt_id ?? null, einleitung: i.einleitung ?? '',
      positionen: i.positionen.map((p) => ({
        bezeichnung: p.bezeichnung, beschreibung: p.beschreibung,
        menge: decShow(p.menge), einheit: p.einheit,
        einzelpreis: decShow(p.einzelpreis),
        ust_stufe: p.ust_kategorie === 'S' && Number(p.ust_satz) < 10 ? 'ermaessigt' : 'normal',
        bauteilvariante_id: p.bauteilvariante_id, projektpos_id: p.projektpos_id,
        anlage_id: p.anlage_id ?? null,
      })),
    };
  }
  async function open(id) {
    if (!projects.length) api.get('/projects').then((r) => (projects = r)).catch(() => {});
    try {
      inv = await api.get(`/sales/invoices/${id}`);
      form = toForm(inv);
      loadAssets(inv);
      dirty = false;
    } catch (e) { fail(e); inv = null; }
  }
  const offersTab = $derived(route.view === 'sales' && route.id === 'offers');
  const journalTab = $derived(route.view === 'sales' && route.id === 'journal');
  const abTab = $derived(route.view === 'sales' && route.id === 'abs');
  $effect(() => { const id = route.view === 'sales' && route.id !== 'offers' && route.id !== 'journal' && route.id !== 'abs' ? route.id : null; if (id) open(id); else { inv = null; form = null; } });
  $effect(() => (dirty ? setLeaveGuard(leaveGuard(t('sales.unsaved'), () => (dirty = false))) : undefined));
  const touch = () => (dirty = true);

  // Anlagenabgang (v51): a line may sell a fixed asset (Kleinunternehmer only);
  // issuing books it on "Erlöse aus Anlagenverkäufen" and disposes of the asset
  let assets = $state([]);
  function loadAssets(i) {
    if (!i?.kleinunternehmer && !i?.positionen?.some((p) => p.anlage_id)) { assets = []; return; }
    api.get('/sales/assets').then((r) => (assets = r)).catch(() => (assets = []));
  }
  const assetName = (id) => assets.find((a) => a.id === Number(id))?.bezeichnung ?? `#${id}`;
  // active assets, plus the one a line already names
  const assetChoices = (p) => assets.filter((a) => a.status === 'aktiv' || a.id === Number(p.anlage_id));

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
  // net of a line while typing (display only; the server computes the real amounts)
  // rounded like the server (half away from zero), exact as decimal string
  const lineNet = (p) => netOf(p.menge, p.einzelpreis);

  async function save() {
    const pos = [];
    for (const [i, p] of form.positionen.entries()) {
      const menge = decInput(p.menge), einzelpreis = decInput(p.einzelpreis);
      if (menge === null || einzelpreis === null) { fail(new Error(t('sales.bad_number', { n: i + 1 }))); return false; }
      pos.push({ bezeichnung: p.bezeichnung, beschreibung: p.beschreibung || null, menge, einheit: p.einheit, einzelpreis,
        ust_stufe: inv.kleinunternehmer ? null : p.ust_stufe, bauteilvariante_id: p.bauteilvariante_id ?? null, projektpos_id: p.projektpos_id ?? null,
        anlage_id: inv.kleinunternehmer && p.anlage_id ? Number(p.anlage_id) : null });
    }
    try {
      inv = await api.put(`/sales/invoices/${inv.id}`, {
        kunde_name: form.kunde_name, kunde_zusatz: form.kunde_zusatz, kunde_strasse: form.kunde_strasse, kunde_plz: form.kunde_plz,
        kunde_ort: form.kunde_ort, kunde_land: form.kunde_land, kunde_ustidnr: form.kunde_ustidnr,
        leistung_von: form.leistung_von || null, leistung_bis: form.leistung_bis || null, faellig: form.faellig || null,
        ...(inv.erweitert ? { projekt_id: form.projekt_id ? Number(form.projekt_id) : null, einleitung: form.einleitung.trim() || null } : {}),
        positionen: pos,
      });
      form = toForm(inv);
      dirty = false;
      toast(t('common.saved'));
      load();
      return true;
    } catch (e) { fail(e); return false; }
  }
  // redraws the customer field, so it shows the draft's address again when taking a new one failed
  let adrKey = $state(0);
  async function takeAddress(id) {
    if (!id) return;
    try {
      if (dirty && !(await save())) { adrKey++; return; }
      inv = await api.put(`/sales/invoices/${inv.id}`, { adr_id: Number(id) });
      form = toForm(inv);
      dirty = false;
    } catch (e) { adrKey++; fail(e); }
  }
  async function delDraft() {
    if (!(await askDelete(t('sales.draft_of', { name: inv.kunde.name || '—' })))) return;
    try { await api.del(`/sales/invoices/${inv.id}`); dirty = false; toast(t('common.deleted')); go('sales'); load(); } catch (e) { fail(e); }
  }
  async function issue() {
    if (dirty && !(await save())) return;
    if (inv.pruefung.length) { fail(new Error(inv.pruefung[0])); return; }
    issueMode = 'issue';
    issueChecked = false;
    issueOpen = true;
  }
  let issueMode = $state('issue'); // 'issue' | 'cancel'
  let issueOpen = $state(false);
  let issueChecked = $state(false);
  let issuing = $state(false);
  async function doIssue(e) {
    e?.preventDefault();
    if (!issueChecked || issuing) return;
    if (issueMode === 'cancel') return doCancel();
    issuing = true;
    issueOpen = false;
    try {
      const r = await api.post(`/sales/invoices/${inv.id}/issue`, { confirm: true });
      toast(t('sales.issued', { nr: r.nummer }));
      for (const w of r.warnungen ?? []) toast(w, 'warn', 9000);
      await open(inv.id);
      load();
    } catch (e) { fail(e); } finally { issuing = false; }
  }
  function cancel() {
    issueMode = 'cancel';
    issueChecked = false;
    issueOpen = true;
  }
  async function doCancel() {
    issuing = true;
    issueOpen = false;
    try {
      const r = await api.post(`/sales/invoices/${inv.id}/cancel`, { confirm: true });
      toast(t('sales.cancelled', { nr: r.nummer }));
      go('sales', r.id);
      load();
    } catch (e) { fail(e); } finally { issuing = false; }
  }
  // PDF in a dialog (PdfPreview): the stored file or, for a draft, the preview
  let pdfOpen = $state(false);
  let pdfPath = $state('');
  let pdfName = $state('');
  async function showPdf(kind = 'pdf') {
    // the preview shows what is saved
    if (kind === 'preview' && dirty && !(await save())) return;
    pdfPath = `/sales/invoices/${inv.id}/${kind}`;
    pdfName = kind === 'preview' ? `Entwurf-Rechnung-${inv.id}.pdf` : `${inv.nummer}.pdf`;
    pdfOpen = true;
  }
  async function downloadPdf() {
    try {
      const res = await api.raw(`/sales/invoices/${inv.id}/pdf`);
      const url = URL.createObjectURL(await res.blob());
      const a = Object.assign(document.createElement('a'), { href: url, download: `${inv.nummer}.pdf` });
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
    } catch (e) { fail(e); }
  }

  // ---- e-mail: invoice or payment reminder ----
  const mailReady = $derived(!!app.info?.mail?.configured);
  let mailOpen = $state(false);
  let mail = $state(null);
  let mailChecked = $state(false);
  // already sent: sending again needs its own, explicit tick
  let mailAgain = $state(false);
  let mailBcc = $state(true);
  let sending = $state(false);
  async function openMail(art) {
    if (!mailReady) { fail(new Error(t('sales.mail_not_set'))); return; }
    try {
      mail = await api.get(`/sales/invoices/${inv.id}/mail${qs({ art })}`);
      mailBcc = !!mail.bcc;
      mailChecked = false;
      mailAgain = false;
      mailOpen = true;
    } catch (e) { fail(e); }
  }
  async function sendMail(e) {
    e?.preventDefault();
    if (!mailReadyToSend) return;
    sending = true;
    try {
      const r = await api.post(`/sales/invoices/${inv.id}/send`, {
        art: mail.art, an: mail.an, bcc: mailBcc, betreff: mail.betreff, text: mail.text,
        confirm: true, erneut: !!mail.schon_versendet && mailAgain,
      });
      mailOpen = false;
      toast(t(mail.art === 'Erinnerung' ? 'sales.reminder_sent' : 'sales.mail_sent', { to: r.an }));
      if (r.warnung) toast(r.warnung, 'warn', 10000);
      await open(inv.id);
      load();
    } catch (err) {
      fail(err);
      // a failed attempt is logged: show it
      open(inv.id);
    } finally { sending = false; }
  }
  // „Als Entwurf speichern“: the same mail into the account's Drafts folder (no tick needed)
  const draftReady = $derived(!!mail && !sending && recipientsOk(mail.an) && !!(mail.betreff ?? '').trim() && !!(mail.text ?? '').trim());
  async function saveDraft() {
    if (!draftReady) return;
    sending = true;
    try {
      const r = await api.post(`/sales/invoices/${inv.id}/send`, { art: mail.art, an: mail.an, bcc: mailBcc, betreff: mail.betreff, text: mail.text, entwurf: true });
      mailOpen = false;
      toast(t('sales.mail_draft_saved', { ordner: r.entwurf_ordner ?? '' }));
      await open(inv.id);
    } catch (err) { fail(err); } finally { sending = false; }
  }
  // the last successful send of the kind in the dialog (sending again asks first)
  const mailReadyToSend = $derived(!!mail && mailChecked && !sending && recipientsOk(mail.an) && !!(mail.betreff ?? '').trim() && !!(mail.text ?? '').trim() && (!mail.schon_versendet || mailAgain));
  const prevSent = $derived(mail?.versand?.find((v) => v.ok && v.art === mail.art) ?? null);

  // ---- "Zahlung erfassen": booked in the journal (bank or cash, optional cash discount and bank fee) ----
  let payOpen = $state(false);
  let payForm = $state(null);
  let ownBanks = $state([]);
  let customerBanks = $state([]);
  let paying = $state(false);
  // the same dialog refunds a customer's credit ("Guthaben erstatten": receivables to bank, cash or PayPal)
  let refunding = $state(false);
  const credit = $derived(inv?.saldo != null && Number(inv.saldo) < 0 ? -Number(inv.saldo) : 0);
  async function openPay(refund = false) {
    const open = inv.saldo != null ? Number(inv.saldo) : Number(inv.summe_brutto);
    refunding = refund === true;
    payForm = {
      am: localToday(), betrag: refunding ? decShow(credit) : open > 0 ? decShow(inv.saldo ?? inv.summe_brutto) : '',
      konto: 'bank', bankkonto_id: '', gegen_bankkonto_id: '', skonto: '', gebuehr: '',
    };
    payOpen = true;
    try {
      ownBanks = (await api.get('/company/bank-accounts')).filter((b) => b.aktiv);
      const std = ownBanks.find((b) => b.standard) ?? ownBanks[0];
      if (std && payForm) payForm.bankkonto_id = String(std.id);
    } catch { ownBanks = []; }
    try { customerBanks = inv.adr_id ? (await api.get(`/addresses/${inv.adr_id}/bank-accounts`)).filter((b) => b.aktiv) : []; } catch { customerBanks = []; }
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
    if (paying) return;
    const num = (v) => (String(v ?? '').trim() === '' ? null : decInput(v));
    const betrag = num(payForm.betrag), skonto = num(payForm.skonto), gebuehr = num(payForm.gebuehr);
    if ((payForm.betrag.trim() !== '' && betrag === null) || (payForm.skonto.trim() !== '' && skonto === null) || (payForm.gebuehr.trim() !== '' && gebuehr === null)) {
      fail(new Error(t('sales.bad_amount'))); return;
    }
    const cash = payForm.konto === 'kasse';
    if (refunding) {
      // a refund books money out: name what goes where before it is booked
      const amount = betrag ?? credit;
      if (amount > credit) { fail(new Error(t('sales.refund_too_much', { betrag: euro(credit) }))); return; }
      const yes = await ask({
        title: t('sales.refund'),
        text: t('sales.refund_text', { betrag: euro(amount), kunde: inv.kunde_name ?? '', nr: inv.nummer ?? '', konto: t(`sales.pay_${payForm.konto === 'kasse' ? 'cash' : payForm.konto}`), am: date(payForm.am) }),
        ok: t('sales.refund_book'),
      });
      if (!yes) return;
    }
    if (!(await lateOk(payForm.am))) return;
    paying = true;
    if (refunding) {
      try {
        inv = await api.post(`/sales/invoices/${inv.id}/refund`, {
          confirm: true, am: payForm.am || null, betrag, konto: payForm.konto,
          bankkonto_id: payForm.konto === 'bank' && payForm.bankkonto_id ? Number(payForm.bankkonto_id) : null,
          gegen_bankkonto_id: payForm.gegen_bankkonto_id ? Number(payForm.gegen_bankkonto_id) : null,
        });
        form = toForm(inv);
        payOpen = false;
        toast(t('sales.refund_booked', { saldo: euro(inv.saldo ?? 0) }));
        load();
      } catch (err) { fail(err); } finally { paying = false; }
      return;
    }
    try {
      // the dialog is the confirmation: its button books, the hint says bookings are final
      const r = await api.post(`/sales/invoices/${inv.id}/payment`, {
        confirm: true, am: payForm.am || null, betrag, konto: payForm.konto,
        bankkonto_id: payForm.konto === 'bank' && payForm.bankkonto_id ? Number(payForm.bankkonto_id) : null,
        gegen_bankkonto_id: payForm.gegen_bankkonto_id ? Number(payForm.gegen_bankkonto_id) : null,
        skonto, gebuehr: cash ? null : gebuehr,
      });
      inv = r;
      form = toForm(inv);
      payOpen = false;
      toast(t('sales.payment_booked', { saldo: euro(inv.saldo ?? 0) }));
      load();
    } catch (err) { fail(err); } finally { paying = false; }
  }
  // a payment head (bank or cash to receivables) not yet reversed: reversible as a whole
  const reversible = (b) => b.belegart === 'Zahlung' && ['bank', 'kasse', 'paypal'].includes(b.buchungsfall)
    && !(inv?.buchungen ?? []).some((x) => x.storno_von_id === b.id);
  // a refund debits the receivables (the debit account of the invoice's issue booking)
  const receivables = $derived((inv?.buchungen ?? []).find((x) => x.belegart === 'Rechnung' && !x.storno_von_id)?.soll_konto ?? null);
  const isRefund = (b) => b.belegart === 'Zahlung' && receivables != null && b.soll_konto === receivables;
  let reversing = $state(false);
  async function cancelPayment(b) {
    if (reversing) return;
    const what = isRefund(b) ? 'sales.cancel_refund' : 'sales.cancel_payment';
    // a refund still booked would lose the payment it paid back: say so
    const refunds = isRefund(b) ? [] : (inv?.buchungen ?? []).filter((x) => isRefund(x) && reversible(x)).map((x) => x.buchungsnr);
    const yes = await ask({
      title: t(what),
      text: t(`${what}_text`, { nr: b.buchungsnr, betrag: euro(b.betrag) }) + (refunds.length ? `\n\n⚠ ${t('sales.cancel_payment_refunded', { nr: refunds.join(', ') })}` : ''),
      ok: t(what), danger: true,
    });
    if (!yes) return;
    reversing = true;
    try {
      inv = await api.post(`/sales/payments/${b.id}/cancel`, { confirm: true });
      form = toForm(inv);
      toast(t('sales.payment_cancelled', { saldo: euro(inv.saldo ?? 0) }));
      load();
    } catch (err) { fail(err); } finally { reversing = false; }
  }
  const bankLabel = (b) => [b.bezeichnung, b.iban ? `…${String(b.iban).slice(-4)}` : ''].filter(Boolean).join(' ');
</script>

{#snippet tabs()}
  <div class="seg tabs" role="tablist" aria-label={t('sales.area')}>
    <button role="tab" aria-selected={!offersTab && !journalTab && !abTab} class:on={!offersTab && !journalTab && !abTab} onclick={() => go('sales')}>{t('sales.title')}</button>
    <button role="tab" aria-selected={offersTab} class:on={offersTab} onclick={() => go('sales', 'offers')}>{t('offer.title')}</button>
    <button role="tab" aria-selected={abTab} class:on={abTab} onclick={() => go('sales', 'abs')}>{t('cab.title')}</button>
    <button role="tab" aria-selected={journalTab} class:on={journalTab} onclick={() => go('sales', 'journal')}>{t('journal.title')}</button>
  </div>
{/snippet}

{#if offersTab}
  <Offers {tabs} />
{:else if abTab}
  <CustomerAbs {tabs} />
{:else if journalTab}
  <Journal {tabs} />
{:else}
<div class="page">
  <header class="head">
    {@render tabs()}
    <div class="seg" role="tablist">
      {#each STATES as s}
        <button role="tab" aria-selected={status === s} class:on={status === s} onclick={() => (status = s)}>{s ? t(`sales.filter.${s}`) : t('common.all')}</button>
      {/each}
    </div>
    <input type="search" class="grow" bind:value={q} oninput={onQ} placeholder={t('common.filter')} aria-label={t('common.filter')} />
    <button class="btn primary" onclick={openNew}>{t('sales.new')}</button>
  </header>

  {#if app.info && !app.info.invoices_enabled}<div class="note warn">{t('sales.no_folder')}</div>{/if}
  {#if app.info?.invoice_font && !app.info.invoice_font.ok}<div class="note warn">{app.info.invoice_font.fehler}</div>{/if}

  <div class="split" class:with={!!inv}>
    <section class="panel invlist">
      {#if rows.length}
        <table class="data">
          <thead><tr>
            <th>{t('sales.number')}</th><th>{t('common.date')}</th><th>{t('sales.customer')}</th>
            <th class="num">{t('sales.amount')}</th><th>{t('common.status')}</th>
          </tr></thead>
          <tbody>
            {#each rows as r (r.id)}
              <tr class="row" class:sel={inv?.id === r.id} onclick={() => go('sales', r.id)}>
                <td class="mono"><a href={`#/sales/${r.id}`}>{r.nummer ?? t('sales.status.Entwurf')}</a>{#if r.art === 'Storno'} <span class="small muted">{t('sales.storno')}</span>{/if}</td>
                <td class="mono">{date(r.datum)}</td>
                <td class="cust">{r.kunde_name}</td>
                <td class="num mono">{r.betrag != null ? euro(r.betrag) : ''}{#if r.status === 'Entwurf'}<div class="small muted">{t('sales.net')}</div>{/if}</td>
                <td><span class="chip {statusClass(r)}">{statusText(r)}</span>{#if r.faellig && r.status === 'ausgestellt'}<div class="small muted">{t('sales.due')} {date(r.faellig)}</div>{/if}{#if r.versand_anzahl}<div class="small muted" title={t('sales.mail_count', { n: r.versand_anzahl })}>✉ {t('sales.sent_on', { date: dateTime(r.versendet_am) })}</div>{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="empty">{t('sales.empty')}</p>
      {/if}
    </section>

    {#if inv && form}
      <section class="panel detail">
        <header class="dhead">
          <h2>{inv.art === 'Storno' ? t('sales.storno') : t('sales.invoice')} {inv.nummer ?? ''}</h2>
          <span class="chip {statusClass(inv)}">{t(`sales.status.${inv.status}`)}</span>
          {#if inv.kleinunternehmer}<span class="chip">{t('sales.small_business')}</span>{/if}
          <button class="btn quiet small close" onclick={() => go('sales')} aria-label={t('common.close')}>✕</button>
        </header>

        {#if draft}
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
              {#if inv.kunde_nr}<p class="small muted">{t('sales.customer_no')} {inv.kunde_nr}</p>{/if}
            </fieldset>
            <fieldset>
              <legend>{t('sales.dates')}</legend>
              <label class="field">{t('sales.supply_from')}<input type="date" bind:value={form.leistung_von} oninput={touch} /></label>
              <label class="field">{t('sales.supply_to')}<input type="date" bind:value={form.leistung_bis} oninput={touch} /></label>
              <label class="field">{t('sales.due')}<input type="date" bind:value={form.faellig} oninput={touch} /></label>
              <p class="small muted">{t('sales.dates_hint')}</p>
            </fieldset>
          </div>
          {#if inv.erweitert}
            <div class="grid2">
              <label class="field">{t('sales.project')}
                <SearchSelect bind:value={form.projekt_id} options={projectOptions} empty="—" onchange={touch} />
              </label>
              <label class="field">{t('sales.intro')}
                <textarea bind:value={form.einleitung} oninput={touch} rows="2" maxlength="2000" placeholder={inv.einleitung_standard}></textarea>
              </label>
            </div>
          {:else if inv.projekt_name}
            <p class="small">{t('sales.project')}: {inv.projekt_name}</p>
          {/if}
          {#if inv.angebot_nummer}<p class="small">{t('sales.offer_ref')}: <a href={`#/sales/offers/${inv.angebot_id}`}>{inv.angebot_nummer}</a></p>{/if}
          {#if inv.auftrag_nummer}<p class="small">{t('cab.invoice_ref')}: <a href={`#/sales/abs/${inv.auftrag_id}`}>{inv.auftrag_nummer}</a></p>{/if}

          <table class="data lines">
            <thead><tr>
              <th>#</th><th>{t('sales.item')}</th><th class="num">{t('sales.qty')}</th><th>{t('sales.unit')}</th>
              <th class="num">{t('sales.unit_price')}</th>{#if !inv.kleinunternehmer}<th>{t('sales.vat')}</th>{/if}<th class="num">{t('sales.total')}</th><th></th>
            </tr></thead>
            <tbody>
              {#each form.positionen as p, i}
                <tr>
                  <td class="mono">{i + 1}</td>
                  <td class="wide">
                    <input bind:value={p.bezeichnung} oninput={touch} maxlength="255" aria-label={t('sales.item')} placeholder={t('sales.item')} />
                    <textarea bind:value={p.beschreibung} oninput={touch} rows="1" aria-label={t('sales.description')} placeholder={t('sales.description')}></textarea>
                    {#if inv.kleinunternehmer && (assets.some((a) => a.status === 'aktiv') || p.anlage_id)}
                      <label class="asset small" title={t('sales.asset_hint')}>{t('sales.asset')}
                        <select bind:value={p.anlage_id} onchange={touch}>
                          <option value={null}>{t('sales.asset_none')}</option>
                          {#each assetChoices(p) as a (a.id)}<option value={a.id}>{a.bezeichnung} ({euro(a.restbuchwert)})</option>{/each}
                        </select>
                      </label>
                    {/if}
                  </td>
                  <td><input class="n" bind:value={p.menge} oninput={touch} inputmode="decimal" aria-label={t('sales.qty')} /></td>
                  <td>
                    <select bind:value={p.einheit} onchange={touch} aria-label={t('sales.unit')}>
                      {#each UNITS as u}<option value={u}>{t(`sales.unit.${u}`)}</option>{/each}
                      {#if !UNITS.includes(p.einheit)}<option value={p.einheit}>{p.einheit}</option>{/if}
                    </select>
                  </td>
                  <td><input class="n" bind:value={p.einzelpreis} oninput={touch} inputmode="decimal" aria-label={t('sales.unit_price')} /></td>
                  {#if !inv.kleinunternehmer}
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
        {:else}
          <div class="grid2">
            <div>
              <p><strong>{inv.kunde.name}</strong><br />{#if inv.kunde.zusatz}{inv.kunde.zusatz}<br />{/if}{inv.kunde.strasse}<br />{inv.kunde.plz} {inv.kunde.ort} {inv.kunde.land !== 'DE' ? inv.kunde.land : ''}</p>
              {#if inv.kunde.ustidnr}<p class="small">{t('sales.vat_id')} {inv.kunde.ustidnr}</p>{/if}
            </div>
            <dl class="facts">
              <dt>{t('common.date')}</dt><dd>{date(inv.datum)}</dd>
              {#if inv.kunde_nr}<dt>{t('sales.customer_no')}</dt><dd>{inv.kunde_nr}</dd>{/if}
              {#if inv.projekt_name}<dt>{t('sales.project')}</dt><dd>{inv.projekt_name}</dd>{/if}
              <dt>{t('sales.supply')}</dt><dd>{date(inv.leistung_von)}{#if inv.leistung_bis} – {date(inv.leistung_bis)}{/if}</dd>
              {#if inv.faellig}<dt>{t('sales.due')}</dt><dd>{date(inv.faellig)}</dd>{/if}
              {#if inv.bezahlt_am}<dt>{t('sales.paid_on')}</dt><dd>{date(inv.bezahlt_am)} · {euro(inv.bezahlt_betrag)}</dd>{:else if inv.bezahlt_summe != null && Number(inv.bezahlt_summe) > 0}<dt>{t('journal.paid')}</dt><dd>{euro(inv.bezahlt_summe)}</dd>{/if}
              {#if inv.saldo != null}<dt>{t('journal.balance')}</dt><dd class="mono">{euro(inv.saldo)}{#if Number(inv.saldo) < 0} <span class="small muted">{t('journal.credit_note')}</span>{/if}</dd>{/if}
              {#if inv.bezug_nummer}<dt>{t('sales.cancels')}</dt><dd><a href={`#/sales/${inv.bezug_id}`}>{inv.bezug_nummer}</a></dd>{/if}
              {#if inv.storno_nummer}<dt>{t('sales.cancelled_by')}</dt><dd><a href={`#/sales/${inv.storno_id}`}>{inv.storno_nummer}</a></dd>{/if}
              {#if inv.angebot_nummer}<dt>{t('sales.offer_ref')}</dt><dd><a href={`#/sales/offers/${inv.angebot_id}`}>{inv.angebot_nummer}</a></dd>{/if}
              {#if inv.auftrag_nummer}<dt>{t('cab.invoice_ref')}</dt><dd><a href={`#/sales/abs/${inv.auftrag_id}`}>{inv.auftrag_nummer}</a></dd>{/if}
              <dt>{t('sales.issued_by')}</dt><dd>{inv.ausgestellt_von ?? ''}</dd>
            </dl>
          </div>
          <table class="data lines">
            <thead><tr><th>#</th><th>{t('sales.item')}</th><th class="num">{t('sales.qty')}</th><th>{t('sales.unit')}</th><th class="num">{t('sales.unit_price')}</th><th class="num">{t('sales.total')}</th></tr></thead>
            <tbody>
              {#each inv.positionen as p}
                <tr><td class="mono">{p.nr}</td><td>{p.bezeichnung}{#if p.beschreibung}<div class="small muted">{p.beschreibung}</div>{/if}{#if p.anlage_id}<div class="small muted">{t('sales.asset')}: <a href="#/sales/journal?tab=anlagen">{assetName(p.anlage_id)}</a></div>{/if}</td>
                  <td class="num mono">{qty(p.menge)}</td><td>{t(`sales.unit.${p.einheit}`) === `sales.unit.${p.einheit}` ? p.einheit : t(`sales.unit.${p.einheit}`)}</td>
                  <td class="num mono">{euro(p.einzelpreis)}</td><td class="num mono">{euro(p.netto)}</td></tr>
              {/each}
            </tbody>
          </table>
        {/if}

        <dl class="totals">
          {#if !inv.kleinunternehmer}
            <dt>{t('sales.net')}</dt><dd class="mono">{euro(inv.summen.netto)}</dd>
            {#each inv.summen.gruppen as g}<dt>{t('sales.vat')} {qty(g.satz)} %</dt><dd class="mono">{euro(g.steuer)}</dd>{/each}
          {/if}
          <dt><strong>{t('sales.gross')}</strong></dt><dd class="mono"><strong>{euro(inv.summen.brutto)}</strong></dd>
        </dl>
        {#if inv.kleinunternehmer}<p class="small muted">{t('sales.small_business_note')}</p>{/if}

        {#if draft}
          {#if inv.pruefung.length}
            <div class="note warn"><strong>{t('sales.not_ready')}</strong><ul>{#each inv.pruefung as m}<li>{m}</li>{/each}</ul></div>
          {/if}
          {#each inv.warnungen as w}<p class="hint">ⓘ {w}</p>{/each}
          <div class="btns end">
            <button class="btn quiet danger" onclick={delDraft}>{t('sales.delete_draft')}</button>
            <button class="btn" onclick={save} disabled={!dirty}>{t('common.save')}</button>
            <button class="btn" onclick={() => showPdf('preview')}>{t('sales.preview')}</button>
            <button class="btn primary" onclick={issue} disabled={issuing || (!dirty && inv.pruefung.length > 0)} title={t('sales.issue_hint')}>{t('sales.issue')}</button>
          </div>
        {:else}
          <div class="btns end">
            <button class="btn" onclick={() => showPdf()}>{t('sales.show_pdf')}</button>
            <button class="btn" onclick={downloadPdf}>{t('sales.download_pdf')}</button>
            {#if inv.art === 'Rechnung' && (inv.status === 'ausgestellt' || inv.status === 'bezahlt')}
              <button class="btn" onclick={() => openPay()}>{t('sales.record_payment')}</button>
              <button class="btn danger" onclick={cancel}>{t('sales.cancel')}</button>
            {/if}
            {#if inv.art === 'Rechnung' && credit > 0 && ['ausgestellt', 'bezahlt', 'storniert'].includes(inv.status)}
              <button class="btn" onclick={() => openPay(true)} title={t('sales.refund_hint')}>{t('sales.refund')}</button>
            {/if}
            {#if inv.status !== 'storniert'}
              <button class="btn" onclick={() => openMail('Rechnung')} disabled={!mailReady} title={mailReady ? '' : t('sales.mail_not_set')}>{t('sales.send_mail')}</button>
            {/if}
            {#if inv.erinnerung_moeglich}
              <button class="btn" onclick={() => openMail('Erinnerung')} disabled={!mailReady} title={mailReady ? '' : t('sales.mail_not_set')}>{t('sales.send_reminder')}</button>
            {/if}
          </div>
          {#if !mailReady && inv.status !== 'storniert'}<p class="small muted">{t('sales.mail_not_set')}</p>{/if}
          {#each inv.entwuerfe ?? [] as d (d.id)}<p class="small muted">✎ {d.versendet ? t('sales.mail_draft_sent', { date: dateTime(d.zeit), ordner: d.ordner ?? '', sent: dateTime(d.versendet) }) : t('sales.mail_draft_stored', { date: dateTime(d.zeit), ordner: d.ordner ?? '' })}</p>{/each}
          {#if inv.versand?.length}
            <details class="sendlog" open={inv.versand.length <= 3}>
              <summary>{t('sales.mail_log')} ({inv.versand.length})</summary>
              <table class="data">
                <thead><tr><th>{t('sales.mail_time')}</th><th>{t('sales.mail_kind')}</th><th>{t('sales.mail_to')}</th><th>{t('common.status')}</th></tr></thead>
                <tbody>
                  {#each inv.versand as v (v.id)}
                    <tr>
                      <td class="mono">{dateTime(v.zeit)}</td>
                      <td>{v.art === 'Erinnerung' ? t('sales.reminder') : t('sales.invoice')}</td>
                      <td>{v.an}{#if v.bcc}<div class="small muted">BCC {v.bcc}</div>{/if}</td>
                      <td>{#if v.ok}<span class="chip ok">{t('sales.mail_ok')}</span>{:else}<span class="chip bad">{t('sales.mail_failed')}</span><div class="small">{v.fehler}</div>{/if}<div class="small muted">{v.benutzer ?? ''}</div></td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </details>
          {/if}
          {#if inv.buchungen?.length}
            <details class="sendlog">
              <summary>{t('journal.bookings')} ({inv.buchungen.length})</summary>
              <table class="data">
                <thead><tr><th>{t('journal.number')}</th><th>{t('journal.doc_date')}</th><th>{t('journal.debit')}</th><th>{t('journal.credit')}</th><th class="num">{t('sales.amount')}</th><th>{t('journal.document')}</th><th></th></tr></thead>
                <tbody>
                  {#each inv.buchungen as b (b.id)}
                    <tr><td class="mono">{b.buchungsnr}</td><td class="mono">{date(b.belegdatum)}</td><td class="mono">{b.soll_konto}</td><td class="mono">{b.haben_konto}</td>
                      <td class="num mono">{euro(b.betrag)}</td><td>{t(`journal.kind.${b.belegart}`)} <span class="mono">{b.belegnr ?? ''}</span><div class="small muted">{b.buchungsfall}</div></td>
                      <td>{#if inv.art === 'Rechnung' && reversible(b)}<button class="btn small danger" disabled={reversing} onclick={() => cancelPayment(b)}>{t(isRefund(b) ? 'sales.cancel_refund' : 'sales.cancel_payment')}</button>{/if}</td></tr>
                  {/each}
                </tbody>
              </table>
            </details>
          {/if}
          {#if inv.sha256}<p class="small muted mono">SHA-256 {inv.sha256}</p>{/if}
        {/if}
      </section>
    {/if}
  </div>
</div>
{/if}

<PdfPreview bind:open={pdfOpen} path={pdfPath} filename={pdfName} title={pdfName} />

<Modal bind:open={newOpen} title={t('sales.new')} width={460}>
  <form id={`new-${uid}`} class="form" onsubmit={create}>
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
    <button class="btn primary" type="submit" form={`new-${uid}`}>{t('sales.create_draft')}</button>
  {/snippet}
</Modal>

<Modal bind:open={issueOpen} title={issueMode === 'cancel' ? t('sales.cancel_title') : t('sales.issue_title')} width={480}>
  {#if inv}
    <form id={`issue-${uid}`} class="form" onsubmit={doIssue}>
      <dl class="facts">
        {#if issueMode === 'cancel'}<dt>{t('sales.number')}</dt><dd class="mono">{inv.nummer}</dd>{/if}
        <dt>{t('sales.customer')}</dt><dd>{inv.kunde.name}<br /><span class="small muted">{inv.kunde.strasse}, {inv.kunde.plz} {inv.kunde.ort}</span></dd>
        {#if inv.projekt_name}<dt>{t('sales.project')}</dt><dd>{inv.projekt_name}</dd>{/if}
        <dt>{t('sales.supply')}</dt><dd>{inv.leistung_von ? date(inv.leistung_von) : t('sales.supply_is_issue_date')}{#if inv.leistung_bis} – {date(inv.leistung_bis)}{/if}</dd>
        <dt>{t('sales.lines')}</dt><dd>{inv.positionen.length}</dd>
        <dt><strong>{t('sales.gross')}</strong></dt><dd class="mono"><strong>{euro(inv.summen.brutto)}</strong></dd>
      </dl>
      <div class="note warn">{issueMode === 'cancel' ? t('sales.cancel_text', { nr: inv.nummer }) : t('sales.issue_text', { name: inv.kunde.name, sum: euro(inv.summen.brutto) })}</div>
      {#if issueMode === 'issue'}<p class="small"><button class="btn quiet small" type="button" onclick={() => showPdf('preview')}>{t('sales.preview')}</button></p>{/if}
      <label class="check"><input type="checkbox" bind:checked={issueChecked} /> {t('sales.issue_checked')}</label>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (issueOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary danger" type="submit" form={`issue-${uid}`} disabled={!issueChecked || issuing}>{issueMode === 'cancel' ? t('sales.cancel') : t('sales.issue')}</button>
  {/snippet}
</Modal>

<Modal bind:open={mailOpen} title={mail?.art === 'Erinnerung' ? t('sales.send_reminder') : t('sales.send_mail')} width={620}>
  {#if inv && mail}
    <form id={`mail-${uid}`} class="form" onsubmit={sendMail}>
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
      <p class="small">📎 <span class="mono">{mail.anhang}</span> <button class="btn quiet small" type="button" onclick={() => showPdf('pdf')}>{t('pdf.show')}</button> <span class="muted">{t('sales.mail_attachment_hint')}</span></p>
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
    <button class="btn primary" type="submit" form={`mail-${uid}`} disabled={!mailReadyToSend}>{sending ? t('sales.mail_sending') : mail?.schon_versendet ? t('sales.mail_send_again') : t('sales.mail_send')}</button>
  {/snippet}
</Modal>

<Modal bind:open={payOpen} title={t(refunding ? 'sales.refund' : 'sales.record_payment')} width={460}>
  {#if inv && payForm}
    <form id={`pay-${uid}`} class="form" onsubmit={pay}>
      {#if inv.saldo != null}<p class="small">{t('journal.balance')}: <strong class="mono">{euro(inv.saldo)}</strong></p>{/if}
      {#if refunding}<p class="small">{t('sales.refund_credit')}: <strong class="mono">{euro(credit)}</strong></p>{/if}
      <label class="field">{t(refunding ? 'sales.refunded_on' : 'sales.paid_on')}<input type="date" bind:value={payForm.am} required /></label>
      <label class="field">{t('sales.amount')}<input bind:value={payForm.betrag} inputmode="decimal" placeholder={t(refunding ? 'sales.refund_all' : 'sales.payment_rest')} /></label>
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
      {#if customerBanks.length}
        <label class="field">{t('sales.pay_customer_bank')}
          <select bind:value={payForm.gegen_bankkonto_id}>
            <option value="">—</option>
            {#each customerBanks as b (b.id)}<option value={String(b.id)}>{bankLabel(b)}</option>{/each}
          </select>
        </label>
      {/if}
      {#if !refunding}<div class="row2">
        {#if inv.kleinunternehmer}<label class="field">{t('sales.pay_discount')}<input bind:value={payForm.skonto} inputmode="decimal" /></label>{/if}
        {#if payForm.konto !== 'kasse'}<label class="field">{t('sales.pay_fee')}<input bind:value={payForm.gebuehr} inputmode="decimal" /></label>{/if}
      </div>{/if}
      <p class="small muted">{t(refunding ? 'sales.refund_hint' : 'sales.payment_hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (payOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`pay-${uid}`} disabled={paying}>{t(refunding ? 'sales.refund_book' : 'sales.book_payment')}</button>
  {/snippet}
</Modal>

<style>
  .page { padding: var(--s5); display: grid; gap: var(--s4); max-width: 1600px; align-content: start; }
  .head { display: flex; gap: var(--s4); align-items: center; flex-wrap: wrap; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 6px var(--s3); cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; font-weight: 700; }
  .tabs button { font-size: 1.05rem; padding: 6px var(--s4); }
  .split { display: grid; gap: var(--s4); grid-template-columns: 1fr; align-items: start; }
  .split.with { grid-template-columns: minmax(300px, 1fr) minmax(0, 2fr); }
  .invlist td, .invlist th { white-space: nowrap; }
  .invlist td.cust { white-space: normal; min-width: 10em; }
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
  .row3 > *, fieldset > * { min-width: 0; }
  .row3 input, fieldset input { width: 100%; }
  .hint { margin: var(--s2) 0 0; font-size: 0.86rem; color: var(--ink-2); }
  label.check { display: flex; gap: var(--s2); align-items: center; }
  .lines select { min-width: 6.5em; }
  .cc { text-transform: uppercase; }
  .lines input, .lines select, .lines textarea { width: 100%; }
  .lines .wide { min-width: 16em; }
  .lines textarea { margin-top: 2px; font-size: 0.88rem; resize: vertical; }
  .lines input.n { width: 6em; text-align: right; font-family: var(--mono); }
  .rowbtns { white-space: nowrap; }
  .asset { display: flex; gap: var(--s2); align-items: center; margin-top: var(--s1); }
  .asset select { flex: 1; }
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
  .row2 { display: grid; grid-template-columns: 1fr 1fr; gap: var(--s2); }
</style>
