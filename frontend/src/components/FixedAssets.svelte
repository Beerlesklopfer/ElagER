<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Verkauf → Buchhaltung → Anlagen (v47): the asset register (Anlagenverzeichnis) –
  // every incoming document released with the booking case "anlage", its cost, the
  // depreciation (AfA) booked so far and the book value – and the yearly run
  // "AfA buchen": preview first, then booking only after asking (the server needs
  // confirm: true). A second run of the same year books nothing; a depreciation is
  // reversed in the journal (Storno), the next run books it again.
  // Disposals (v51): "Abgang" per active asset (DisposalDialog); a direct disposal is
  // reversed here (Storno), one by invoice with the storno of its invoice.
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { ask } from '../lib/confirm.svelte.js';
  import { euro, date } from '../lib/format.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { localToday } from '../lib/sales.js';
  import { liveDisposals } from '../lib/disposal.js';
  import DisposalDialog from './DisposalDialog.svelte';
  import PdfPreview from './PdfPreview.svelte';

  let assets = $state(null);
  let jahr = $state(new Date().getFullYear());
  let preview = $state(null);
  let busy = $state(false);

  async function load() {
    try { assets = await api.get('/sales/assets'); } catch (e) { fail(e); }
  }
  load();

  // the preview belongs to its year
  $effect(() => { if (preview && preview.jahr !== Number(jahr)) preview = null; });
  async function check() {
    busy = true;
    try { preview = await api.get(`/sales/assets/depreciation${qs({ jahr: Number(jahr) })}`); } catch (e) { fail(e); } finally { busy = false; }
  }
  async function book() {
    if (!preview?.positionen.length) return;
    const list = preview.positionen.map((p) => `${p.bezeichnung}: ${euro(p.betrag)} (${p.soll_konto} → ${p.haben_konto})`).join('\n');
    const text = `${t('assets.book_text', { jahr: preview.jahr, n: preview.positionen.length, summe: euro(preview.summe), datum: date(preview.belegdatum) })}\n\n${list}`;
    if (!(await ask({ title: t('assets.book'), text, ok: t('assets.book_ok') }))) return;
    busy = true;
    try {
      const r = await api.post('/sales/assets/depreciation', { jahr: preview.jahr, confirm: true });
      toast(r.buchungen.length ? t('assets.booked', { nr: r.buchungen.join(', ') }) : t('assets.nothing', { jahr: r.jahr }));
      preview = r;
      load();
    } catch (e) { fail(e); } finally { busy = false; }
  }
  const status = (s) => t(`assets.status.${s}`);

  // the file of a disposal: fetched with the user's credentials (token auth), a PDF in
  // the preview, anything else downloaded
  let pdf = $state(null);
  let pdfOpen = $state(false);
  async function showFile(d) {
    const path = `/sales/assets/disposals/${d.id}/file`;
    if (/\.pdf$/i.test(d.datei_name ?? '')) { pdf = { path, name: d.datei_name }; pdfOpen = true; return; }
    try {
      const b = await (await api.raw(path)).blob();
      const url = URL.createObjectURL(b);
      const el = document.createElement('a');
      el.href = url; el.download = d.datei_name || `abgang-${d.id}`; el.click();
      setTimeout(() => URL.revokeObjectURL(url), 10000);
    } catch (e) { fail(e); }
  }

  let disposing = $state(null);
  let disposalOpen = $state(false);
  function dispose(a) { disposing = a; disposalOpen = true; }
  async function cancelDisposal(a, d) {
    const text = t('disposal.cancel_text', { name: a.bezeichnung, art: d.art_text, am: date(d.am) });
    if (!(await ask({ title: t('disposal.cancel'), text, ok: t('disposal.cancel') }))) return;
    busy = true;
    try {
      await api.post(`/sales/assets/disposals/${d.id}/cancel`, { confirm: true, am: localToday() });
      toast(t('disposal.cancelled', { name: a.bezeichnung }));
      load();
    } catch (e) { fail(e); } finally { busy = false; }
  }
</script>

<p class="small muted">{t('assets.intro')}</p>
<section class="panel">
  <p class="note" role="note">{t('assets.hint')}</p>
  {#if assets}
    {#if assets.length}
      <table class="data">
        <thead><tr>
          <th>{t('assets.name')}</th><th>{t('assets.acquired')}</th><th>{t('assets.document')}</th><th>{t('assets.account')}</th>
          <th class="num">{t('assets.cost')}</th><th class="num">{t('assets.afa_so_far')}</th><th class="num">{t('assets.book_value')}</th><th>{t('assets.status')}</th><th></th>
        </tr></thead>
        <tbody>
          {#each assets as a (a.id)}
            <tr class:gone={a.status !== 'aktiv'}>
              <td>{a.bezeichnung}<div class="small muted">{a.afa_methode_text}</div></td>
              <td>{date(a.anschaffungsdatum)}{#if a.buchungsdatum && a.buchungsdatum !== a.anschaffungsdatum}<br /><span class="small muted">{t('assets.booked_on', { datum: date(a.buchungsdatum) })}</span>{/if}</td>
              <td class="mono">{#if a.belegnr}<a href={`#/sales/journal?eingangsbeleg=${a.eingangsbeleg_id}`}>{a.belegnr}</a>{:else}–{/if}</td>
              <td class="mono">{a.konto}</td>
              <td class="num mono">{euro(a.anschaffungskosten)}</td>
              <td class="num mono" title={a.afa.map((x) => `${x.jahr}: ${euro(x.betrag)} ${x.buchungsnr}${x.storniert ? ` (${t('assets.reversed')})` : ''}`).join('\n')}>{euro(a.afa_bisher)}</td>
              <td class="num mono"><strong>{euro(a.restbuchwert)}</strong></td>
              <td>{status(a.status)}
                {#each liveDisposals(a) as d (d.id)}
                  <div class="small">
                    {d.art_text} {date(d.am)}{#if d.betrag != null} · {euro(d.betrag)}{/if}{#if d.entschaedigung != null} · {t('disposal.compensation_short')} {euro(d.entschaedigung)}{/if}
                    {#if d.rechnung_nr}· <a class="mono" href={`#/sales/${d.rechnung_id}`}>{d.rechnung_nr}</a>{:else if d.belegnr}· <span class="mono">{d.belegnr}</span>{/if}
                    {#if d.datei_name}· <button type="button" class="link" onclick={() => showFile(d)}>{d.datei_name}</button>{/if}
                    {#if d.grund}<div class="muted">{d.grund}</div>{/if}
                  </div>
                {/each}
              </td>
              <td class="actions">
                {#if a.status === 'aktiv'}
                  <button class="btn small" onclick={() => dispose(a)} disabled={busy}>{t('disposal.button')}</button>
                {:else}
                  {#each liveDisposals(a).filter((d) => !d.rechnung_id) as d (d.id)}
                    <button class="btn small" onclick={() => cancelDisposal(a, d)} disabled={busy} title={t('disposal.cancel_hint')}>{t('disposal.cancel')}</button>
                  {/each}
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="muted">{t('assets.none')}</p>
    {/if}
  {/if}

  <h3>{t('assets.book')}</h3>
  <p class="small muted">{t('assets.book_hint')}</p>
  <div class="bar">
    <label class="inline">{t('assets.year')} <input type="number" class="year" min="2000" max={new Date().getFullYear()} bind:value={jahr} /></label>
    <button class="btn" onclick={check} disabled={busy || !jahr}>{t('assets.preview')}</button>
    {#if preview && !preview.gesperrt && preview.positionen.length && !preview.buchungen.length}
      <button class="btn primary" onclick={book} disabled={busy}>{t('assets.book_n', { n: preview.positionen.length })}</button>
    {/if}
  </div>
  {#if preview}
    <p class="small muted">{preview.hinweis} · {t('assets.booking_date', { datum: date(preview.belegdatum) })}</p>
    {#if preview.positionen.length}
      <table class="data">
        <thead><tr><th>{t('assets.name')}</th><th>{t('assets.document')}</th><th class="num">{t('assets.cost')}</th><th class="num">{t('assets.amount')}</th><th>{t('assets.accounts')}</th><th class="num">{t('assets.book_value_after')}</th><th></th></tr></thead>
        <tbody>
          {#each preview.positionen as p (p.anlage_id)}
            <tr>
              <td>{p.bezeichnung}</td>
              <td class="mono">{p.belegnr ?? '–'}</td>
              <td class="num mono">{euro(p.anschaffungskosten)}</td>
              <td class="num mono"><strong>{euro(p.betrag)}</strong></td>
              <td class="mono">{p.soll_konto} → {p.haben_konto}</td>
              <td class="num mono">{euro(p.restbuchwert_nachher)}</td>
              <td class="mono small">{p.buchungsnr ?? ''}</td>
            </tr>
          {/each}
        </tbody>
      </table>
      <p class="small"><strong>{t('assets.total')}: {euro(preview.summe)}</strong></p>
    {:else}
      <p class="muted">{t('assets.nothing', { jahr: preview.jahr })}</p>
    {/if}
    {#if preview.schon_gebucht.length}
      <p class="small">{t('assets.already')}: {#each preview.schon_gebucht as s, i}{i ? ' · ' : ''}{s.bezeichnung} {euro(s.betrag)} <span class="mono">{s.buchungsnr}</span>{/each}</p>
    {/if}
    {#each preview.hinweise as h}<p class="small warn">⚠ {h}</p>{/each}
  {/if}
</section>

<DisposalDialog bind:open={disposalOpen} asset={disposing} onbooked={load} />
{#if pdf}<PdfPreview bind:open={pdfOpen} path={pdf.path} filename={pdf.name} title={pdf.name} />{/if}

<style>
  .bar { display: flex; gap: var(--s3); align-items: center; flex-wrap: wrap; }
  .inline { display: inline-flex; gap: var(--s2); align-items: center; }
  .year { width: 6em; }
  .panel { padding: var(--s3) var(--s4) var(--s4); overflow: auto; }
  .note { padding: var(--s2) var(--s3); border-radius: var(--r-s); border: 1px solid var(--line-2); background: var(--silk); margin: 0 0 var(--s3); }
  .num { text-align: right; }
  .gone td { color: var(--ink-2); }
  .actions { white-space: nowrap; }
  .link { background: none; border: 0; padding: 0; color: var(--link, inherit); text-decoration: underline; cursor: pointer; font: inherit; }
  .warn { color: var(--amber-ink, #8a5a00); }
  .muted { color: var(--ink-2); }
  h3 { margin: var(--s4) 0 var(--s1); }
  p.small { margin: 0; }
</style>
