<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Sales → bookkeeping → bank reconciliation (J4). A statement file (CAMT.053/.052,
  // MT940, PayPal CSV) is previewed, assigned to a payment account and imported; the
  // server stores it unchanged and skips lines it knows. Each open line shows
  // suggestions (invoice / incoming document) – nothing is booked automatically: the
  // user confirms one (the server books it with the existing payment functions), books
  // it with a template (fee, private withdrawal/deposit, money in transit), assigns an
  // open item by hand – or several (collective payment, the rest with a template) – or
  // ignores it with a reason. A transfer booked from the other own account is linked,
  // never booked twice. "Lösen" reverses the bookings (never deletes them). The balance
  // banner compares the closing balance with the journal account of that bank account;
  // the panel below maps each own bank account to its ledger account and books the
  // opening balance once per payment account.
  import Modal from './Modal.svelte';
  import SearchSelect from './SearchSelect.svelte';
  import { lookups, loadLookups } from '../lib/lookups.svelte.js';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask, askText } from '../lib/confirm.svelte.js';
  import { euro, date } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { localToday } from '../lib/sales.js';

  const STATES = ['offen', 'zugeordnet', 'ignoriert', ''];
  const MONEY = ['bank', 'kasse', 'paypal'];
  const TEXT_MAX = 60;

  let statements = $state([]);
  let auszug = $state('');
  let status = $state('offen');
  let lines = $state([]);
  let loaded = $state(false);
  let balance = $state(null);
  let ownAccounts = $state([]);

  // import: the chosen file, its preview and the payment account
  let file = $state(null);
  let pv = $state(null);
  let konto = $state('bank');
  let bankkonto = $state('');
  let busy = $state(false);
  let skip = $state({});
  let input;

  async function loadStatements() {
    try { statements = await api.get('/sales/bank/statements'); } catch (e) { fail(e); }
  }
  // only the answer to the latest request counts
  let seq = 0;
  async function loadLines() {
    const my = ++seq;
    try {
      const r = await api.get(`/sales/bank/lines${qs({ status, auszug_id: auszug, vorschlaege: 'true' })}`);
      if (my !== seq) return;
      lines = r;
      loaded = true;
    } catch (e) { if (my === seq) fail(e); }
  }
  async function loadBalance() {
    if (!auszug) { balance = null; return; }
    try { balance = await api.get(`/sales/bank/statements/${auszug}/balance`); } catch (e) { balance = null; fail(e); }
  }
  function reload() { loadLines(); loadBalance(); loadStatements(); }
  $effect(() => { status; auszug; loadLines(); });
  $effect(() => { auszug; loadBalance(); });
  $effect(() => {
    loadStatements();
    api.get('/company/bank-accounts').then((a) => (ownAccounts = a.filter((x) => x.aktiv !== false))).catch(() => (ownAccounts = []));
  });

  function form() {
    const fd = new FormData();
    fd.append('datei', file, file.name);
    return fd;
  }
  async function choose(e) {
    file = e.currentTarget.files?.[0] ?? null;
    pv = null;
    skip = {};
    if (!file) return;
    busy = true;
    try {
      pv = await api.uploadForm('/sales/bank/preview', form());
      konto = pv.konto ?? (pv.format === 'paypal' ? 'paypal' : 'bank');
      bankkonto = pv.bankkonto_id ? String(pv.bankkonto_id) : '';
    } catch (err) { fail(err); file = null; } finally { busy = false; }
  }
  function resetImport() { file = null; pv = null; if (input) input.value = ''; }
  async function doImport() {
    if (!file || busy) return;
    const fd = form();
    fd.append('konto', konto);
    if (konto === 'bank' && bankkonto) fd.append('bankkonto_id', bankkonto);
    const skipped = Object.keys(skip).filter((k) => skip[k]);
    if (skipped.length) fd.append('ueberspringen', skipped.join(','));
    busy = true;
    try {
      const r = await api.uploadForm('/sales/bank/import', fd);
      toast(t('bank.imported', { neu: r.neu, doppelt: r.doppelt }) + (r.uebersprungen ? ` · ${t('bank.imported_skipped', { n: r.uebersprungen })}` : ''));
      for (const h of r.auszug.hinweise ?? []) toast(h, 'warn', 12000);
      resetImport();
      auszug = String(r.auszug.id);
      status = 'offen';
      balance = r.saldo;
      loadStatements();
      loadLines();
    } catch (err) { fail(err); } finally { busy = false; }
  }

  const statementLabel = (s) => `${s.auszug_nr ? `#${s.auszug_nr} ` : ''}${date(s.von)} – ${date(s.bis)} · ${t(`ledger.money.${s.konto}`)} · ${s.datei_name ?? s.format}${s.offen ? ` · ${t('bank.open_n', { n: s.offen })}` : ''}`;
  const partner = (l) => [l.gegen_name, l.gegen_iban].filter(Boolean).join(' · ');
  const docLabel = (s) => `${s.nummer} · ${s.partner}`;

  // confirm a suggestion or parts: the server shows its plan first (date shift, partial payment)
  const planPart = (x) => x.art === 'vorlage'
    ? t('bank.confirm_tpl_part', { vorlage: t(`ledger.template.${x.vorlage}`), betrag: euro(x.betrag) })
    : t('bank.confirm_part', { aktion: t(`bank.action.${x.aktion}`), betrag: euro(x.betrag), nummer: x.nummer, partner: x.partner, vorher: euro(x.offen_vorher), nachher: euro(x.offen_nachher) });
  async function confirmLine(l, body) {
    try {
      const p = await api.post(`/sales/bank/lines/${l.id}/plan`, body);
      const notes = p.hinweise.length ? `\n\n${p.hinweise.join('\n')}` : '';
      const yes = await ask({
        title: t('bank.confirm_title'),
        text: `${t('bank.confirm_head', { konto: t(`ledger.money.${p.konto}`), datum: date(p.gebucht_am), betrag: euro(p.betrag) })}\n${p.teile.map(planPart).join('\n')}\n\n${t('bank.confirm_tail')}${notes}`,
        ok: t('bank.confirm_ok'),
      });
      if (!yes) return false;
      const d = await api.post(`/sales/bank/lines/${l.id}/confirm`, { ...body, confirm: true });
      toast(t('bank.booked', { nr: d.buchungen.join(', ') }));
      for (const w of d.warnungen ?? []) toast(w, 'warn', 12000);
      reload();
      return true;
    } catch (e) { fail(e); return false; }
  }
  function pick(l, s) {
    if (s.art === 'geldtransit') return linkTransit(l, s);
    // a prepayment (Vorkasse) on an order named in the purpose, before its invoice
    if (s.art === 'vorkasse') return confirmLine(l, { teile: [{ art: 'vorkasse', ...s.vorkasse }], ueberzahlung: false });
    if (s.art === 'kombination') return confirmLine(l, { teile: s.teile.map((x) => ({ art: x.art, id: x.id, betrag: x.betrag })), ueberzahlung: false });
    return confirmLine(l, { art: s.art, id: s.id, ueberzahlung: s.ueberzahlung });
  }
  // the other side of a transfer between own accounts, booked already: link it only
  async function linkTransit(l, s) {
    const yes = await ask({ title: t('bank.link_title'), text: t('bank.link_text', { nr: s.nummer }), ok: t('bank.link_ok') });
    if (!yes) return;
    try {
      await api.post(`/sales/bank/lines/${l.id}/book`, { confirm: true, vorlage: 'geldtransit', buchung_id: s.id });
      toast(t('bank.linked', { nr: s.nummer }));
      reload();
    } catch (e) { fail(e); }
  }

  // assign open items by hand (invoice for money in, incoming document for money out – or a
  // refund); several parts make a collective payment, the rest may go to a template
  let assignLine = $state(null);
  let openItems = $state([]);
  let parts = $state([]);
  let rest = $state({ on: false, vorlage: '' });
  let assignOver = $state(false);
  const cents = (x) => Math.round(Number(x || 0) * 100);
  const lineAbs = $derived(assignLine ? Math.abs(cents(assignLine.betrag)) : 0);
  const partSum = $derived(parts.reduce((n, x) => n + cents(x.betrag), 0));
  const restCents = $derived(lineAbs - partSum);
  const restTemplates = $derived(assignLine ? (Number(assignLine.betrag) > 0 ? ['privateinlage'] : ['nebenkosten', 'privatentnahme']) : []);
  async function openAssign(l) {
    assignLine = l;
    parts = [{ key: '', betrag: (Math.abs(Number(l.betrag))).toFixed(2) }];
    rest = { on: false, vorlage: Number(l.betrag) > 0 ? 'privateinlage' : 'nebenkosten' };
    assignOver = false;
    try {
      const [inv, pay] = await Promise.all([api.get('/sales/journal/open-items'), api.get('/sales/incoming/open')]);
      const income = Number(l.betrag) > 0;
      openItems = [
        ...inv.filter((o) => (Number(o.saldo) > 0) === income).map((o) => ({ key: `rechnung:${o.rechnung_id}`, art: 'rechnung', id: o.rechnung_id, nummer: o.nummer, partner: o.kunde_name, offen: o.saldo })),
        ...pay.filter((o) => (Number(o.saldo) > 0) !== income).map((o) => ({ key: `eingangsbeleg:${o.eingangsbeleg_id}`, art: 'eingangsbeleg', id: o.eingangsbeleg_id, nummer: o.belegnr, partner: o.lieferant_name ?? '', offen: o.saldo })),
      ];
    } catch (e) { fail(e); assignLine = null; }
  }
  function choosePart(i) {
    // the amount: what is open, at most what is left of the line
    const o = openItems.find((x) => x.key === parts[i].key);
    if (!o) return;
    const others = parts.reduce((n, x, j) => (j === i ? n : n + cents(x.betrag)), 0);
    const left = Math.max(lineAbs - others, 0);
    parts[i].betrag = (Math.min(Math.abs(cents(o.offen)), left) / 100).toFixed(2);
  }
  function addPart() { parts.push({ key: '', betrag: (Math.max(restCents, 0) / 100).toFixed(2) }); }
  function dropPart(i) { parts.splice(i, 1); }
  let assignOpen = $state(false);
  $effect(() => { assignOpen = !!assignLine; });
  $effect(() => { if (!assignOpen) assignLine = null; });
  const assignReady = $derived(parts.length > 0 && parts.every((x) => x.key && cents(x.betrag) > 0) && (rest.on ? restCents > 0 : restCents === 0));
  async function submitAssign(e) {
    e.preventDefault();
    if (!assignLine || !assignReady) return;
    const l = assignLine;
    const teile = parts.map((x) => {
      const o = openItems.find((y) => y.key === x.key);
      return { art: o.art, id: o.id, betrag: (cents(x.betrag) / 100).toFixed(2) };
    });
    if (rest.on) teile.push({ art: 'vorlage', vorlage: rest.vorlage, betrag: (restCents / 100).toFixed(2) });
    assignLine = null;
    await confirmLine(l, { teile, ueberzahlung: assignOver });
  }

  // book with a template
  let tpl = $state(null);
  let tplOpen = $state(false);
  $effect(() => { if (!tplOpen) tpl = null; });
  function openTemplate(l) {
    const income = Number(l.betrag) > 0;
    tpl = { line: l, vorlage: income ? 'privateinlage' : 'nebenkosten', gegenkonto: l.konto === 'kasse' ? 'bank' : 'kasse', gegenBank: '', doppelt: false, datum: l.buchungstag, text: '', adr_id: null, auftrag: '' };
    tplOpen = true;
    if (!income && !lookups.addresses.length) loadLookups().catch(() => {});
  }
  // vorkasse (v49): a prepayment to a supplier before the invoice, on the line's day
  const templates = $derived(tpl ? (Number(tpl.line.betrag) > 0 ? ['privateinlage', 'geldtransit'] : ['nebenkosten', 'privatentnahme', 'geldtransit', 'vorkasse']) : []);
  const supplierOptions = $derived(lookups.addresses.filter((a) => !Number(a.gesperrt)).map((a) => ({ value: a.id, label: a.bezeichnung, hint: a.ort ?? '' })));
  async function submitTemplate(e) {
    e.preventDefault();
    if (!tpl || busy) return;
    const l = tpl.line;
    const body = { confirm: true, vorlage: tpl.vorlage, datum: tpl.datum || null, text: tpl.text.trim() || null };
    if (tpl.vorlage === 'vorkasse') {
      // date and account come from the line; the reference: supplier and order number
      delete body.datum;
      body.adr_id = tpl.adr_id;
      body.lieferant_auftrag = tpl.auftrag.trim() || null;
    }
    if (tpl.vorlage === 'geldtransit') {
      body.gegenkonto = tpl.gegenkonto;
      if (tpl.gegenkonto === 'bank' && tpl.gegenBank) body.gegen_bankkonto_id = Number(tpl.gegenBank);
      body.doppelt = tpl.doppelt;
    }
    const yes = await ask({ title: t('bank.template'), text: t('bank.template_confirm', { vorlage: t(`ledger.template.${tpl.vorlage}`), betrag: euro(Math.abs(Number(l.betrag))), datum: date(body.datum ?? l.buchungstag) }), ok: t('ledger.manual_ok') });
    if (!yes) return;
    busy = true;
    try {
      const d = await api.post(`/sales/bank/lines/${l.id}/book`, body);
      toast(t('bank.booked', { nr: d.buchungen.join(', ') }));
      for (const w of d.warnungen ?? []) toast(w, 'warn', 12000);
      tplOpen = false;
      reload();
    } catch (err) { fail(err); } finally { busy = false; }
  }

  async function ignore(l) {
    const grund = await askText({ title: t('bank.ignore'), label: t('bank.reason'), text: t('bank.ignore_text') });
    if (grund === null) return;
    try {
      await api.post(`/sales/bank/lines/${l.id}/ignore`, { grund });
      reload();
    } catch (e) { fail(e); }
  }

  async function unlink(l) {
    let grund = null;
    if (l.status === 'zugeordnet') {
      const nrs = (l.teile?.length ? l.teile.map((x) => x.buchungsnr) : [l.buchungsnr]).filter(Boolean).join(', ');
      grund = await askText({ title: t('bank.unlink'), label: t('bank.reason'), text: t('bank.unlink_text', { nr: nrs }) });
      if (grund === null) return;
    }
    try {
      const d = await api.post(`/sales/bank/lines/${l.id}/unlink`, { confirm: true, grund: grund || null });
      if (d.buchungen.length) toast(t('bank.reversed', { nr: d.buchungen.join(', ') }));
      for (const w of d.warnungen ?? []) toast(w, 'warn', 12000);
      reload();
    } catch (e) { fail(e); }
  }

  // ledger account per own bank account, opening booking per payment account
  let ledgers = $state([]);
  let ledgerEdit = $state({});
  let openings = $state({});
  const rowKey = (r) => `${r.konto}:${r.bankkonto_id ?? ''}`;
  async function loadLedgers() {
    try {
      ledgers = await api.get('/sales/bank/ledger-accounts');
      ledgerEdit = Object.fromEntries(ledgers.filter((r) => r.konto === 'bank').map((r) => [r.bankkonto_id, r.sachkonto ?? r.vorschlag ?? '']));
      const ops = await Promise.all(ledgers.map((r) => api.get(`/sales/bank/opening${qs({ konto: r.konto, bankkonto_id: r.bankkonto_id ?? '' })}`).catch(() => null)));
      openings = Object.fromEntries(ledgers.map((r, i) => [rowKey(r), ops[i]]));
    } catch (e) { fail(e); }
  }
  let ledgersShown = $state(false);
  $effect(() => { if (ledgersShown) loadLedgers(); });
  async function saveLedger(r) {
    try {
      const k = String(ledgerEdit[r.bankkonto_id] ?? '').trim();
      const x = await api.put(`/sales/bank/ledger-accounts/${r.bankkonto_id}`, { konto: k || null });
      toast(t('bank.ledger_saved', { k: x.wirksam ?? '' }));
      loadLedgers();
      loadBalance();
    } catch (e) { fail(e); }
  }
  const rowLabel = (r) => r.konto === 'bank' ? `${r.bezeichnung ?? t('ledger.money.bank')} · ${r.iban ?? ''}` : t(`ledger.money.${r.konto}`);
  let op = $state(null);
  let opOpen = $state(false);
  $effect(() => { if (!opOpen) op = null; });
  function openOpening(r) {
    const p = openings[rowKey(r)];
    op = { row: r, datum: p?.datum ?? localToday(), betrag: p?.betrag ?? '', gegen: 'saldenvortrag', quelle: p?.quelle ?? null };
    opOpen = true;
  }
  async function submitOpening(e) {
    e.preventDefault();
    if (!op || busy) return;
    const yes = await ask({ title: t('bank.opening'), text: t('bank.opening_confirm', { betrag: euro(op.betrag), datum: date(op.datum), gegen: t(`bank.opening_against.${op.gegen}`) }), ok: t('ledger.manual_ok') });
    if (!yes) return;
    busy = true;
    try {
      const b = await api.post('/sales/bank/opening', { confirm: true, konto: op.row.konto, bankkonto_id: op.row.bankkonto_id, datum: op.datum, betrag: String(op.betrag), gegen: op.gegen });
      toast(t('bank.booked', { nr: b.buchungsnr }));
      opOpen = false;
      loadLedgers();
      loadBalance();
    } catch (err) { fail(err); } finally { busy = false; }
  }

  const fileHref = (id) => `/sales/bank/statements/${id}/file`;
  async function download(id) {
    try {
      const res = await api.raw(fileHref(id));
      const cd = res.headers.get('Content-Disposition') ?? '';
      const m = /filename\*=UTF-8''([^;]+)/.exec(cd) ?? /filename="([^"]+)"/.exec(cd);
      const a = document.createElement('a');
      a.href = URL.createObjectURL(await res.blob());
      a.download = m ? decodeURIComponent(m[1]) : `kontoauszug-${id}`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
    } catch (e) { fail(e); }
  }
</script>

<div class="bar">
  <label class="btn">{t('bank.choose_file')}
    <input bind:this={input} type="file" accept=".xml,.sta,.mt940,.940,.txt,.csv" onchange={choose} hidden />
  </label>
  <select bind:value={auszug} aria-label={t('bank.statement')}>
    <option value="">{t('bank.all_statements')}</option>
    {#each statements as s (s.id)}<option value={String(s.id)}>{statementLabel(s)}</option>{/each}
  </select>
  {#if auszug}<button class="btn small" type="button" onclick={() => download(auszug)}>{t('bank.original')}</button>{/if}
  <span class="grow"></span>
  <div class="seg" role="tablist">
    {#each STATES as s (s)}
      <button role="tab" aria-selected={status === s} class:on={status === s} onclick={() => (status = s)}>{t(`bank.state.${s || 'alle'}`)}</button>
    {/each}
  </div>
</div>
<p class="small muted">{t('bank.intro')}</p>

{#if pv}
  <section class="panel preview">
    <h3>{t('bank.preview')}: {file?.name}</h3>
    <dl class="facts">
      <dt>{t('bank.format')}</dt><dd>{pv.format}</dd>
      <dt>{t('bank.account_of_file')}</dt><dd class="mono">{pv.iban ?? pv.konto_text ?? '–'}</dd>
      <dt>{t('bank.period')}</dt><dd>{date(pv.von)} – {date(pv.bis)}</dd>
      <dt>{t('bank.lines')}</dt><dd>{pv.zeilen}{#if pv.bekannt} <span class="small muted">({t('bank.known_n', { n: pv.bekannt })})</span>{/if}</dd>
      <dt>{t('bank.in_out')}</dt><dd class="mono">{euro(pv.eingaenge)} / {euro(pv.ausgaenge)}</dd>
      <dt>{t('bank.closing')}</dt><dd class="mono">{pv.endsaldo != null ? `${euro(pv.endsaldo)} (${date(pv.endsaldo_datum)})` : '–'}</dd>
    </dl>
    {#if pv.hinweise.length}<ul class="warn">{#each pv.hinweise as h}<li>{h}</li>{/each}</ul>{/if}
    {#if pv.moegliche_duplikate?.length}
      <div class="dups">
        <strong>{t('bank.dups_title', { n: pv.moegliche_duplikate.length })}</strong>
        <p class="small muted">{t('bank.dups_hint')}</p>
        {#each pv.moegliche_duplikate as x (x.index)}
          <label class="inline small" title={x.grund}>
            <input type="checkbox" bind:checked={skip[x.index]} /> {t('bank.skip')}:
            <span class="mono">{date(x.buchungstag)} {euro(x.betrag)}</span> · {x.gegen_name ?? ''} · {x.verwendungszweck ?? ''}
            <span class="muted">({x.vorhanden_format}, {t('bank.statement')} {x.vorhanden_auszug_id})</span>
          </label>
        {/each}
      </div>
    {/if}
    {#if pv.schon_importiert}
      <p class="err">{t('bank.already', { id: pv.schon_importiert })}</p>
    {:else}
      <div class="bar">
        <label class="inline">{t('bank.payment_account')}
          <select bind:value={konto}>{#each MONEY.filter((m) => m !== 'kasse') as m}<option value={m}>{t(`ledger.money.${m}`)}</option>{/each}</select>
        </label>
        {#if konto === 'bank'}
          <label class="inline">{t('bank.own_account')}
            <select bind:value={bankkonto}>
              <option value="">{t('bank.by_file')}</option>
              {#each ownAccounts as a (a.id)}<option value={String(a.id)}>{a.bezeichnung} · {a.iban}</option>{/each}
            </select>
          </label>
        {/if}
        <span class="grow"></span>
        <button class="btn" type="button" onclick={resetImport}>{t('common.cancel')}</button>
        <button class="btn primary" type="button" onclick={doImport} disabled={busy}>{t('bank.import')}</button>
      </div>
    {/if}
  </section>
{/if}

{#if balance}
  <p class={balance.stimmt ? 'note ok' : 'note warnbox'} role="status">
    {#if balance.stimmt}
      {t('bank.balance_ok', { saldo: euro(balance.saldo_auszug), datum: date(balance.datum), konto: balance.sachkonto ?? '' })}
    {:else}
      <strong>{t('bank.balance_warn')}</strong>
      {#if balance.saldo_auszug != null && balance.saldo_journal != null}
        {t('bank.balance_diff', { auszug: euro(balance.saldo_auszug), journal: euro(balance.saldo_journal), diff: euro(balance.differenz), datum: date(balance.datum) })}
      {/if}
    {/if}
    {#each balance.warnungen as w}<br /><span class="small">{w}</span>{/each}
  </p>
{/if}

<section class="panel">
  {#if lines.length}
    <table class="data">
      <thead><tr>
        <th>{t('bank.day')}</th><th class="num">{t('sales.amount')}</th><th>{t('bank.counterparty')}</th><th>{t('bank.purpose')}</th><th>{t('bank.status')}</th><th></th>
      </tr></thead>
      <tbody>
        {#each lines as l (l.id)}
          <tr class:done={l.status !== 'offen'}>
            <td class="mono">{date(l.buchungstag)}<div class="small muted">{t(`ledger.money.${l.konto}`)}</div></td>
            <td class="num mono" class:neg={Number(l.betrag) < 0}>{euro(l.betrag)}</td>
            <td>{partner(l)}{#if l.buchungstext}<div class="small muted">{l.buchungstext}</div>{/if}</td>
            <td class="purpose">{l.verwendungszweck ?? ''}{#if l.referenz}<div class="small muted mono">{l.referenz}</div>{/if}</td>
            <td>
              {t(`bank.state.${l.status}`)}
              {#if l.status === 'zugeordnet'}
                {#each (l.teile?.length ? l.teile : [l]) as x, i (i)}
                  <div class="small">
                    {#if x.rechnung_id}<a class="mono" href={`#/sales/${x.rechnung_id}`}>{x.rechnung_nr}</a>
                    {:else if x.eingangsbeleg_id}<a class="mono" href={`#/sales/journal?eingangsbeleg=${x.eingangsbeleg_id}`}>{x.eingangsbeleg_nr}</a>
                    {:else if x.vorlage}{t(`ledger.template.${x.vorlage}`)}{/if}
                    {#if l.teile?.length > 1}<span class="mono">{euro(x.betrag)}</span>{/if}
                    <span class="mono muted">{x.buchungsnr ?? ''}</span>{#if x.fremdbuchung} <span class="muted">({t('bank.linked_only')})</span>{/if}{#if x.buchung_storniert} <span class="bad">{t('bank.reversed_elsewhere')}</span>{/if}
                  </div>
                {/each}
              {:else if l.status === 'ignoriert'}<div class="small muted">{l.grund}</div>{/if}
            </td>
            <td class="actions">
              {#if l.status === 'offen'}
                {#each l.vorschlaege as s, i (i)}
                  <button class="chip" class:strong={s.konfidenz >= 90} class:early={!!s.hinweis} type="button" title={s.grund} onclick={() => pick(l, s)}>
                    {#if s.art === 'kombination'}{t('bank.combination')}: {s.nummer} · {euro(s.offen)}
                    {:else if s.art === 'geldtransit'}{t('bank.transit_link', { nr: s.nummer })}
                    {:else if s.art === 'vorkasse'}{t('bank.prepay_chip', { nr: s.nummer, partner: s.partner })}
                    {:else}{docLabel(s)} · {euro(s.offen)}{/if}
                    <span class="conf">{s.konfidenz} %</span>
                  </button>
                  {#if s.hinweis}<div class="small warn">{s.hinweis}</div>{/if}
                {/each}
                <div class="btns">
                  <button class="btn small" type="button" onclick={() => openAssign(l)}>{t('bank.assign')}</button>
                  <button class="btn small" type="button" onclick={() => openTemplate(l)}>{t('bank.template')}</button>
                  <button class="btn small" type="button" onclick={() => ignore(l)}>{t('bank.ignore')}</button>
                </div>
              {:else}
                <button class="btn small" type="button" onclick={() => unlink(l)} title={t('bank.unlink_hint')}>{t('bank.unlink')}</button>
              {/if}
            </td>
          </tr>
        {/each}
      </tbody>
      <tfoot><tr><td colspan="6">{t('bank.count', { n: lines.length })}</td></tr></tfoot>
    </table>
  {:else if loaded}
    <p class="empty">{t('bank.empty')}</p>
  {/if}
</section>

<details class="panel ledgers" bind:open={ledgersShown}>
  <summary>{t('bank.accounts_title')}</summary>
  <p class="small muted">{t('bank.accounts_hint')}</p>
  <table class="data">
    <thead><tr><th>{t('bank.payment_account')}</th><th>{t('bank.ledger')}</th><th>{t('bank.opening')}</th></tr></thead>
    <tbody>
      {#each ledgers as r (rowKey(r))}
        {@const o = openings[rowKey(r)]}
        <tr>
          <td>{rowLabel(r)}{#if r.standard} <span class="small muted">({t('bank.default')})</span>{/if}</td>
          <td>
            {#if r.konto === 'bank'}
              <span class="inline">
                <input class="mono ledger" bind:value={ledgerEdit[r.bankkonto_id]} placeholder={r.vorschlag ?? ''} aria-label={t('bank.ledger')} />
                <button class="btn small" type="button" onclick={() => saveLedger(r)}>{t('bank.save')}</button>
              </span>
              <div class="small muted">{t('bank.ledger_effective', { k: r.wirksam ?? '–' })}{#if !r.sachkonto && r.vorschlag} · {t('bank.ledger_suggest', { k: r.vorschlag })}{/if}</div>
              {#if r.geteilt_mit.length}<div class="small warn">{t('bank.ledger_shared', { n: r.geteilt_mit.length })}</div>{/if}
            {:else}
              <span class="mono">{r.wirksam ?? '–'}</span>
            {/if}
          </td>
          <td>
            {#if o?.buchungsnr}
              <span class="small">{t('bank.opening_done', { nr: o.buchungsnr, betrag: euro(o.gebucht_betrag), datum: date(o.gebucht_datum) })}</span>
            {:else}
              <button class="btn small" type="button" onclick={() => openOpening(r)}>{t('bank.opening_new')}</button>
            {/if}
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
</details>

<Modal bind:open={opOpen} title={t('bank.opening')} width={520}>
  {#if op}
    <form id="bank-opening" class="form" onsubmit={submitOpening}>
      <p class="small note">{rowLabel(op.row)}</p>
      <label class="field">{t('bank.opening_date')}<input type="date" bind:value={op.datum} max={localToday()} required /></label>
      <label class="field">{t('bank.opening_amount')}<input class="mono" type="number" step="0.01" bind:value={op.betrag} required /></label>
      <label class="field">{t('bank.opening_against')}
        <select bind:value={op.gegen}>{#each ['saldenvortrag', 'privateinlage'] as g}<option value={g}>{t(`bank.opening_against.${g}`)}</option>{/each}</select>
      </label>
      {#if op.quelle}<p class="small muted">{t('bank.opening_source', { quelle: op.quelle })}</p>{/if}
      <p class="small muted">{t('bank.opening_hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (opOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="bank-opening" disabled={busy}>{t('ledger.manual_ok')}</button>
  {/snippet}
</Modal>

<Modal bind:open={assignOpen} title={t('bank.assign')} width={640}>
  {#if assignLine}
    <form id="bank-assign" class="form" onsubmit={submitAssign}>
      <p class="small note">{date(assignLine.buchungstag)} · {euro(assignLine.betrag)} · {partner(assignLine)}</p>
      {#each parts as x, i (i)}
        <div class="part">
          <label class="field grow">{t('bank.open_item')}
            <select bind:value={x.key} onchange={() => choosePart(i)} required>
              <option value="">—</option>
              {#each openItems as o (o.key)}<option value={o.key}>{t(`bank.kind.${o.art}`)} {o.nummer} · {o.partner} · {euro(o.offen)}</option>{/each}
            </select>
          </label>
          <label class="field amount">{t('sales.amount')}<input class="mono" type="number" step="0.01" min="0.01" bind:value={x.betrag} required /></label>
          {#if parts.length > 1}<button class="btn small" type="button" onclick={() => dropPart(i)} aria-label={t('common.delete')}>×</button>{/if}
        </div>
      {/each}
      <div class="bar">
        <button class="btn small" type="button" onclick={addPart} disabled={parts.length >= 20}>{t('bank.add_part')}</button>
        <span class="grow"></span>
        <span class="small" class:bad={restCents !== 0 && !rest.on}>{t('bank.rest')}: <span class="mono">{euro(restCents / 100)}</span></span>
      </div>
      {#if restCents > 0}
        <label class="inline small"><input type="checkbox" bind:checked={rest.on} /> {t('bank.rest_template')}
          <select bind:value={rest.vorlage} disabled={!rest.on}>{#each restTemplates as v}<option value={v}>{t(`ledger.template.${v}`)}</option>{/each}</select>
        </label>
      {/if}
      {#if restCents < 0}<p class="small bad">{t('bank.sum_mismatch', { sum: euro(partSum / 100), betrag: euro(lineAbs / 100) })}</p>{/if}
      <label class="inline small"><input type="checkbox" bind:checked={assignOver} /> {t('bank.overpay')}</label>
      <p class="small muted">{t('bank.assign_hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (assignOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="bank-assign" disabled={!assignReady}>{t('bank.confirm_ok')}</button>
  {/snippet}
</Modal>

<Modal bind:open={tplOpen} title={t('bank.template')} width={560}>
  {#if tpl}
    <form id="bank-template" class="form" onsubmit={submitTemplate}>
      <p class="small note">{date(tpl.line.buchungstag)} · {euro(tpl.line.betrag)} · {tpl.line.verwendungszweck ?? partner(tpl.line)}</p>
      <label class="field">{t('ledger.template_label')}
        <select bind:value={tpl.vorlage}>{#each templates as v}<option value={v}>{t(`ledger.template.${v}`)}</option>{/each}</select>
      </label>
      {#if tpl.vorlage === 'geldtransit'}
        <label class="field">{Number(tpl.line.betrag) > 0 ? t('ledger.from') : t('ledger.to')}
          <select bind:value={tpl.gegenkonto}>{#each MONEY.filter((m) => m !== tpl.line.konto || m === 'bank') as m}<option value={m}>{t(`ledger.money.${m}`)}</option>{/each}</select>
        </label>
        {#if tpl.gegenkonto === 'bank'}
          <label class="field">{t('bank.other_bank')}
            <select bind:value={tpl.gegenBank} required={tpl.line.konto === 'bank'}>
              <option value="">{tpl.line.konto === 'bank' ? '—' : t('bank.by_file')}</option>
              {#each ownAccounts.filter((a) => a.id !== tpl.line.bankkonto_id) as a (a.id)}<option value={String(a.id)}>{a.bezeichnung} · {a.iban}</option>{/each}
            </select>
          </label>
        {/if}
        {#each tpl.line.vorschlaege.filter((s) => s.art === 'geldtransit') as s (s.id)}
          <p class="small warn">{s.grund} <button class="btn small" type="button" onclick={() => { tplOpen = false; linkTransit(tpl.line, s); }}>{t('bank.link_ok')}</button></p>
        {/each}
        <label class="inline small"><input type="checkbox" bind:checked={tpl.doppelt} /> {t('bank.book_twice')}</label>
      {/if}
      {#if tpl.vorlage === 'vorkasse'}
        <label class="field">{t('incoming.supplier')}<SearchSelect bind:value={tpl.adr_id} options={supplierOptions} empty="—" /></label>
        <label class="field">{t('prepay.order_no')}<input bind:value={tpl.auftrag} maxlength={TEXT_MAX} required /></label>
        <p class="small muted">{t('prepay.hint')}</p>
      {:else}
        <label class="field">{t('incoming.doc_date')}<input type="date" bind:value={tpl.datum} max={localToday()} required /></label>
      {/if}
      <label class="field">{t('journal.text')} <span class="small muted">({tpl.text.length}/{TEXT_MAX}; {t('bank.text_default')})</span>
        <input bind:value={tpl.text} maxlength={TEXT_MAX} />
      </label>
      <p class="small muted">{t('bank.template_hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (tplOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="bank-template" disabled={busy}>{t('ledger.manual_ok')}</button>
  {/snippet}
</Modal>

<style>
  .bar { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .inline { display: inline-flex; gap: var(--s2); align-items: center; }
  .grow { flex: 1; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; }
  .seg button { border: 0; background: var(--silk); padding: 6px var(--s3); cursor: pointer; }
  .seg button.on { background: var(--ink); color: #fff; font-weight: 700; }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  .preview { display: grid; gap: var(--s2); }
  .facts { display: grid; grid-template-columns: max-content 1fr; gap: var(--s1) var(--s4); margin: 0; }
  .facts dt { color: var(--ink-2); }
  .facts dd { margin: 0; }
  .note { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--line-2); background: var(--silk); margin: 0; }
  .note.ok { border-color: var(--ok, #2e7d32); }
  .note.warnbox { border-color: var(--amber-ink, #8a5a00); color: var(--amber-ink, #8a5a00); }
  .warn { color: var(--amber-ink, #8a5a00); margin: 0; }
  .err, .bad { color: var(--danger, #b00020); }
  .muted { color: var(--ink-2); }
  td { vertical-align: top; }
  td.purpose { max-width: 28em; }
  td.neg { color: var(--danger, #b00020); }
  tr.done td { color: var(--ink-2); }
  .actions { min-width: 16em; }
  .chip { display: block; margin: 0 0 var(--s1); text-align: left; border: 1px solid var(--line-2); border-radius: var(--r-s); background: var(--silk); padding: 2px var(--s2); cursor: pointer; font: inherit; font-size: 0.9em; }
  .chip.strong { border-color: var(--ink); font-weight: 600; }
  .conf { color: var(--ink-2); font-weight: 400; }
  .btns { display: flex; gap: var(--s1); flex-wrap: wrap; }
  h3 { margin: 0; }
  p.small { margin: 0; }
  tfoot td { font-weight: 600; border-top: 1px solid var(--line-2); }
  .chip.early { border-style: dashed; }
  .dups { display: grid; gap: var(--s1); }
  .part { display: flex; gap: var(--s2); align-items: flex-end; }
  .part .amount { width: 9em; }
  .ledgers { margin-top: var(--s3); }
  .ledgers summary { cursor: pointer; font-weight: 600; }
  input.ledger { width: 7em; }
</style>
