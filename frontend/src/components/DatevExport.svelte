<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Verkauf → Buchhaltung → DATEV-Export (J5): a period within one fiscal year,
  // the preview (bookings, debit/credit sums, months not locked, errors that refuse
  // the export) and the downloads Buchungsstapel and Debitoren/Kreditoren (EXTF CSV,
  // Windows-1252). The files hold addresses and IBANs for the tax adviser: they are
  // only downloaded here, never shown. Settings: Einstellungen → Betrieb.
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { euro, date } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';

  let von = $state('');
  let bis = $state('');
  let s = $state(null);
  let busy = $state(false);

  // only the answer to the latest request counts (a slower, older one is dropped)
  let seq = 0;
  let filled = false;
  async function load() {
    const my = ++seq;
    try {
      const r = await api.get(`/sales/datev/preview${qs({ von, bis })}`);
      if (my !== seq) return;
      s = r;
      // the server fills in the fiscal year of today – once; a field the user
      // clears later stays empty (the server then takes the fiscal year again)
      if (!filled) {
        filled = true;
        if (!von) von = r.von;
        if (!bis) bis = r.bis;
      }
    } catch (e) { if (my === seq) { s = null; fail(e); } }
  }
  $effect(() => { von; bis; load(); });

  // the file name comes from the server (Content-Disposition)
  async function download(kind) {
    busy = true;
    try {
      const res = await api.raw(`/sales/datev/${kind}.csv${qs({ von, bis })}`);
      const cd = res.headers.get('Content-Disposition') ?? '';
      const m = /filename\*=UTF-8''([^;]+)/.exec(cd) ?? /filename="([^"]+)"/.exec(cd);
      const a = document.createElement('a');
      a.href = URL.createObjectURL(await res.blob());
      a.download = m ? decodeURIComponent(m[1]) : `${kind}.csv`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
      toast(t('datev.downloaded', { name: a.download }));
    } catch (e) { fail(e); } finally { busy = false; }
  }
</script>

<div class="bar">
  <label class="inline">{t('ledger.from_date')} <input type="date" bind:value={von} /></label>
  <label class="inline">{t('ledger.to_date')} <input type="date" bind:value={bis} /></label>
  <span class="grow"></span>
  <button class="btn" onclick={() => download('stammdaten')} disabled={busy || !s?.exportierbar} title={t('datev.master_hint')}>{t('datev.master')}</button>
  <button class="btn primary" onclick={() => download('buchungsstapel')} disabled={busy || !s?.exportierbar}>{t('datev.batch')}</button>
</div>
<p class="small muted">{t('datev.intro')}</p>
<section class="panel">
  {#if s}
    <p class="note" role="note"><strong>{s.hinweis}</strong></p>
    <dl class="facts">
      <dt>{t('datev.fiscal_year')}</dt><dd>{date(s.wj_beginn)} – {date(s.wj_ende)}</dd>
      <dt>{t('datev.period')}</dt><dd>{date(s.von)} – {date(s.bis)}</dd>
      <dt>{t('datev.chart')}</dt><dd>{s.kontenrahmen ?? '–'}</dd>
      <dt>{t('datev.bookings')}</dt><dd>{s.buchungen} <span class="small muted">({t('datev.locked_n', { n: s.festgeschrieben })})</span></dd>
      <dt>{t('journal.debit')} / {t('journal.credit')}</dt><dd class="mono">{euro(s.summe_soll)} / {euro(s.summe_haben)}</dd>
      <dt>{t('datev.persons')}</dt><dd>{t('datev.persons_n', { d: s.debitoren, k: s.kreditoren })}</dd>
      <dt>{t('datev.files')}</dt><dd class="mono small">{s.datei_buchungsstapel}<br />{s.datei_stammdaten}</dd>
    </dl>
    {#if s.fehler.length}
      <h3>{t('datev.errors')}</h3>
      <ul class="err">{#each s.fehler as f}<li>{f}</li>{/each}</ul>
    {/if}
    {#if s.warnungen.length}
      <h3>{t('datev.warnings')}</h3>
      <ul class="warn">{#each s.warnungen as w}<li>{w}</li>{/each}</ul>
    {/if}
    {#if s.exportierbar && !s.warnungen.length}<p class="muted">{t('datev.ready')}</p>{/if}
  {/if}
</section>

<style>
  .bar { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .inline { display: inline-flex; gap: var(--s2); align-items: center; }
  .grow { flex: 1; }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  .note { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--line-2); background: var(--silk); margin: 0 0 var(--s3); }
  .facts { display: grid; grid-template-columns: max-content 1fr; gap: var(--s1) var(--s4); margin: 0; }
  .facts dt { color: var(--ink-2); }
  .facts dd { margin: 0; }
  .err { color: var(--danger, #b00020); }
  .warn { color: var(--amber-ink, #8a5a00); }
  .muted { color: var(--ink-2); }
  h3 { margin: var(--s3) 0 var(--s1); }
  p.small { margin: 0; }
</style>
