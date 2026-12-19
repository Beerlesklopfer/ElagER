<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Sales → bookkeeping → bank reconciliation (J4). A statement file (CAMT.053/.052,
  // MT940, PayPal CSV) is previewed, assigned to a payment account and imported; the
  // server stores it unchanged and skips lines it knows. Each open line shows
  // suggestions (invoice / incoming document) – nothing is booked automatically: the
  // user confirms one (the server books it with the existing payment functions), books
  // it with a template (fee, private withdrawal/deposit, money in transit), assigns an
  // open item by hand or ignores it with a reason. "Lösen" reverses the booking (never
  // deletes it). The balance banner compares the closing balance with the journal.
  import Modal from './Modal.svelte';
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
    busy = true;
    try {
      const r = await api.uploadForm('/sales/bank/import', fd);
      toast(t('bank.imported', { neu: r.neu, doppelt: r.doppelt }));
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

  // confirm a suggestion: the server shows its plan first (date shift, partial payment)
  async function confirmLine(l, s, ueberzahlung = false) {
    try {
      const body = { art: s.art, id: s.id, ueberzahlung };
      const p = await api.post(`/sales/bank/lines/${l.id}/plan`, body);
      const notes = p.hinweise.length ? `\n\n${p.hinweise.join('\n')}` : '';
      const yes = await ask({
        title: t('bank.confirm_title'),
        text: t('bank.confirm_text', {
          aktion: t(`bank.action.${p.aktion}`), nummer: p.nummer, partner: p.partner, betrag: euro(p.betrag),
          konto: t(`ledger.money.${p.konto}`), datum: date(p.gebucht_am), vorher: euro(p.offen_vorher), nachher: euro(p.offen_nachher),
        }) + notes,
        ok: t('bank.confirm_ok'),
      });
      if (!yes) return;
      const d = await api.post(`/sales/bank/lines/${l.id}/confirm`, { ...body, confirm: true });
      toast(t('bank.booked', { nr: d.buchungen.join(', ') }));
      for (const w of d.warnungen ?? []) toast(w, 'warn', 12000);
      reload();
    } catch (e) { fail(e); }
  }

  // assign an open item by hand (invoice for money in, incoming document for money out – or a refund)
  let assignLine = $state(null);
  let openItems = $state([]);
  let assignChoice = $state('');
  let assignOver = $state(false);
  async function openAssign(l) {
    assignLine = l;
    assignChoice = '';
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
  let assignOpen = $state(false);
  $effect(() => { assignOpen = !!assignLine; });
  $effect(() => { if (!assignOpen) assignLine = null; });
  async function submitAssign(e) {
    e.preventDefault();
    const o = openItems.find((x) => x.key === assignChoice);
    if (!o || !assignLine) return;
    const l = assignLine;
    assignLine = null;
    await confirmLine(l, o, assignOver);
  }

  // book with a template
  let tpl = $state(null);
  let tplOpen = $state(false);
  $effect(() => { if (!tplOpen) tpl = null; });
  function openTemplate(l) {
    const income = Number(l.betrag) > 0;
    tpl = { line: l, vorlage: income ? 'privateinlage' : 'nebenkosten', gegenkonto: l.konto === 'kasse' ? 'bank' : 'kasse', datum: l.buchungstag, text: '' };
    tplOpen = true;
  }
  const templates = $derived(tpl ? (Number(tpl.line.betrag) > 0 ? ['privateinlage', 'geldtransit'] : ['nebenkosten', 'privatentnahme', 'geldtransit']) : []);
  async function submitTemplate(e) {
    e.preventDefault();
    if (!tpl || busy) return;
    const l = tpl.line;
    const body = { confirm: true, vorlage: tpl.vorlage, datum: tpl.datum || null, text: tpl.text.trim() || null };
    if (tpl.vorlage === 'geldtransit') body.gegenkonto = tpl.gegenkonto;
    const yes = await ask({ title: t('bank.template'), text: t('bank.template_confirm', { vorlage: t(`ledger.template.${tpl.vorlage}`), betrag: euro(Math.abs(Number(l.betrag))), datum: date(body.datum) }), ok: t('ledger.manual_ok') });
    if (!yes) return;
    busy = true;
    try {
      const d = await api.post(`/sales/bank/lines/${l.id}/book`, body);
      toast(t('bank.booked', { nr: d.buchungen.join(', ') }));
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
      grund = await askText({ title: t('bank.unlink'), label: t('bank.reason'), text: t('bank.unlink_text', { nr: l.buchungsnr ?? '' }) });
      if (grund === null) return;
    }
    try {
      const d = await api.post(`/sales/bank/lines/${l.id}/unlink`, { confirm: true, grund: grund || null });
      if (d.buchungen.length) toast(t('bank.reversed', { nr: d.buchungen.join(', ') }));
      for (const w of d.warnungen ?? []) toast(w, 'warn', 12000);
      reload();
    } catch (e) { fail(e); }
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
                <div class="small">
                  {#if l.rechnung_id}<a class="mono" href={`#/sales/${l.rechnung_id}`}>{l.rechnung_nr}</a>
                  {:else if l.eingangsbeleg_id}<a class="mono" href={`#/sales/journal?eingangsbeleg=${l.eingangsbeleg_id}`}>{l.eingangsbeleg_nr}</a>
                  {:else if l.vorlage}{t(`ledger.template.${l.vorlage}`)}{/if}
                  <span class="mono muted">{l.buchungsnr ?? ''}</span>{#if l.buchung_storniert} <span class="bad">{t('bank.reversed_elsewhere')}</span>{/if}
                </div>
              {:else if l.status === 'ignoriert'}<div class="small muted">{l.grund}</div>{/if}
            </td>
            <td class="actions">
              {#if l.status === 'offen'}
                {#each l.vorschlaege as s (s.art + s.id)}
                  <button class="chip" class:strong={s.konfidenz >= 90} type="button" title={s.grund} onclick={() => confirmLine(l, s, s.ueberzahlung && s.art === 'eingangsbeleg')}>
                    {docLabel(s)} · {euro(s.offen)} <span class="conf">{s.konfidenz} %</span>
                  </button>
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

<Modal bind:open={assignOpen} title={t('bank.assign')} width={560}>
  {#if assignLine}
    <form id="bank-assign" class="form" onsubmit={submitAssign}>
      <p class="small note">{date(assignLine.buchungstag)} · {euro(assignLine.betrag)} · {partner(assignLine)}</p>
      <label class="field">{t('bank.open_item')}
        <select bind:value={assignChoice} required>
          <option value="">—</option>
          {#each openItems as o (o.key)}<option value={o.key}>{t(`bank.kind.${o.art}`)} {o.nummer} · {o.partner} · {euro(o.offen)}</option>{/each}
        </select>
      </label>
      {#if assignChoice.startsWith('eingangsbeleg') && Number(assignLine.betrag) < 0}
        <label class="inline small"><input type="checkbox" bind:checked={assignOver} /> {t('bank.overpay')}</label>
      {/if}
      <p class="small muted">{t('bank.assign_hint')}</p>
    </form>
  {/if}
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (assignOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form="bank-assign" disabled={!assignChoice}>{t('bank.confirm_ok')}</button>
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
          <select bind:value={tpl.gegenkonto}>{#each MONEY.filter((m) => m !== tpl.line.konto) as m}<option value={m}>{t(`ledger.money.${m}`)}</option>{/each}</select>
        </label>
      {/if}
      <label class="field">{t('incoming.doc_date')}<input type="date" bind:value={tpl.datum} max={localToday()} required /></label>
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
</style>
