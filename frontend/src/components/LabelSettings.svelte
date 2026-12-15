<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Label printing setup: the Brother printers (found on USB, serial ports and
  // the network, model and medium from their status) and the rolls/tapes.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { askDelete } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import FormDialog from './FormDialog.svelte';
  import Modal from './Modal.svelte';

  let printers = $state([]);
  let media = $state([]);
  let missing = $state('');
  let found = $state(null);
  let searching = $state(false);
  // status per "anschluss|adresse": { busy, report, error }
  let stat = $state({});

  async function load() {
    try {
      [printers, media] = await Promise.all([api.get('/printers'), api.get('/printers/media')]);
      missing = '';
    } catch (e) { missing = e.message; }
  }
  $effect(() => { load(); });

  async function search() {
    searching = true;
    try { found = await api.get('/printers/discover?wait=3000'); } catch (e) { fail(e); } finally { searching = false; }
  }
  const key = (p) => `${p.anschluss}|${p.adresse}`;
  async function ask(p) {
    const k = key(p);
    stat[k] = { busy: true };
    try { stat[k] = { report: await api.post('/printers/status', { anschluss: p.anschluss, adresse: p.adresse }) }; }
    catch (e) { stat[k] = { error: e.message }; }
  }
  const mediumText = (m) => m ? `${m.breite} mm${m.laenge ? ` × ${m.laenge} mm` : ` ${t('labels.endless')}`}${m.art && m.art !== 'endlos' ? ` · ${m.art}` : ''}${m.bandfarbe ? ` · ${m.bandfarbe}` : ''}${m.textfarbe ? ` / ${m.textfarbe}` : ''}` : '';
  const mediumName = (id) => media.find((m) => m.id === id)?.bezeichnung ?? `#${id}`;
  const size = (m) => m.breite ? `${m.breite}${m.laenge ? ` × ${m.laenge}` : ''} mm` : '';
  // found entries: network and USB first, the many plain serial ports last
  // set up = in the printer table (kept current after adopting one)
  const setUp = (f) => printers.some((p) => p.anschluss === f.anschluss && p.adresse === f.adresse);
  const shownFound = $derived(found ? [...found].sort((a, b) => (a.anschluss === 'seriell') - (b.anschluss === 'seriell') || (!b.modell) - (!a.modell)) : null);

  // ---- media ----
  const kinds = ['endlos', 'gestanzt', 'tze', 'tze-unlaminiert', 'schrumpfschlauch', 'fle', 'textil', 'satin', 'flex-id'];
  const mediumFields = $derived([
    { key: 'bezeichnung', label: t('labels.medium_name'), required: true, max: 50, hint: t('labels.medium_name_hint') },
    { key: 'serie', label: t('labels.series'), type: 'select', required: true, options: [{ value: 'QL', label: 'QL' }, { value: 'PT', label: 'PT' }, { value: 'A4', label: t('labels.paper') }] },
    { key: 'art', label: t('labels.kind'), suggest: kinds, max: 20 },
    { key: 'material', label: t('labels.material'), suggest: ['Papier', 'Karton', 'Film', 'laminiert', 'Textil', 'Schrumpfschlauch'], max: 30 },
    { key: 'breite', label: t('labels.width'), type: 'number' },
    { key: 'laenge', label: t('labels.length'), type: 'number', hint: t('labels.length_hint') },
    { key: 'druckfarben', label: t('labels.print_colours'), type: 'select', options: [{ value: 'schwarz', label: t('labels.black') }, { value: 'schwarz-rot', label: t('labels.black_red') }] },
    { key: 'farbe', label: t('labels.colour'), max: 50, hint: t('labels.colour_hint') },
    { key: 'klebend', label: t('labels.adhesive'), type: 'checkbox' },
    { key: 'abloesbar', label: t('labels.removable'), type: 'checkbox' },
    { key: 'ausschneiden', label: t('labels.cut_out'), type: 'checkbox' },
    { key: 'umriss', label: t('labels.outline'), type: 'checkbox' },
    { key: 'kraeftig', label: t('labels.dense'), type: 'select', numeric: true, hint: t('labels.dense_hint'), options: [0, 1, 2, 3].map((k) => ({ value: k, label: t(`labels.dense_${k}`) })) },
    { key: 'info', label: t('common.info'), wide: true, max: 255 },
  ]);
  let mOpen = $state(false);
  let mValues = $state({});
  let mId = $state(null);
  let mError = $state(null);
  // import: the catalogue shipped with ElageR or a CSV file; a dry run first shows what comes
  let imp = $state({ open: false, csv: null, report: null, busy: false });
  let csvInput;
  async function importPreview(csv = null) {
    try {
      const report = await api.post('/printers/media/import', { csv, dry_run: true });
      if (!report.neu.length) { toast(t('labels.import_nothing')); return; }
      imp = { open: true, csv, report, busy: false };
    } catch (e) { fail(e); }
  }
  async function importFile(ev) {
    const f = ev.target.files?.[0];
    ev.target.value = '';
    if (f) await importPreview(await f.text());
  }
  async function importRun() {
    imp.busy = true;
    try {
      const r = await api.post('/printers/media/import', { csv: imp.csv, dry_run: false });
      toast(t('labels.import_done', { n: r.neu.length }));
      imp.open = false;
      await load();
    } catch (e) { fail(e); imp.busy = false; }
  }

  function newMedium(preset = {}) { mId = null; mValues = preset; mError = null; mOpen = true; }
  function editMedium(m) { mId = m.id; mValues = { ...m }; mError = null; mOpen = true; }
  async function saveMedium(v) {
    try {
      if (mId) await api.put(`/t/elager_medium/${mId}`, v);
      else await api.post('/t/elager_medium', v);
      toast(t('common.saved')); mError = null; await load();
    } catch (e) { mError = e.message; throw e; }
  }
  async function delMedium() {
    if (!(await askDelete(mValues.bezeichnung))) return;
    try { await api.del(`/t/elager_medium/${mId}`); toast(t('common.deleted')); mOpen = false; await load(); } catch (e) { mError = e.message; }
  }
  // a medium the printer reports but the table lacks
  function mediumFromStatus(r) {
    const m = r.medium;
    newMedium({ serie: r.serie, breite: m.breite, laenge: m.laenge || null, art: m.art, farbe: m.bandfarbe ? `${m.textfarbe ?? ''} auf ${m.bandfarbe}`.trim() : null, druckfarben: 'schwarz' });
  }

  // ---- printers ----
  const printerFields = $derived([
    { key: 'bezeichnung', label: t('common.name'), required: true, max: 100 },
    { key: 'serie', label: t('labels.series'), type: 'select', options: [{ value: 'QL', label: 'QL' }, { value: 'PT', label: 'PT' }, { value: 'A4', label: t('labels.paper') }] },
    { key: 'modell', label: t('labels.model'), max: 50 },
    { key: 'anschluss', label: t('labels.connection'), type: 'select', required: true, options: [{ value: 'usb', label: 'USB' }, { value: 'seriell', label: t('labels.serial') }, { value: 'netz', label: t('labels.network') }, { value: 'cups', label: t('labels.cups') }] },
    { key: 'adresse', label: t('labels.address'), required: true, max: 200, hint: t('labels.address_hint') },
    { key: 'medium_id', label: t('labels.medium'), type: 'select', numeric: true, options: media.map((m) => ({ value: m.id, label: `${m.bezeichnung} (${m.serie} ${size(m)})` })) },
    { key: 'verwendung', label: t('labels.use'), type: 'multi', wide: true, hint: t('labels.use_hint'), options: ['inhalt', 'kiste', 'fach', 'projekt', 'geraet', 'kanban', 'reserve'].map((k) => ({ value: k, label: t(`labels.kind_${k}`) })) },
    { key: 'vorschub', label: t('labels.feed'), type: 'number', hint: t('labels.feed_hint') },
    { key: 'aktiv', label: t('labels.active'), type: 'checkbox' },
    { key: 'info', label: t('common.info'), wide: true, max: 255 },
  ]);
  let pOpen = $state(false);
  let pValues = $state({});
  let pId = $state(null);
  let pError = $state(null);
  function newPrinter(preset = {}) { pId = null; pValues = { aktiv: 1, ...preset }; pError = null; pOpen = true; }
  function editPrinter(p) { pId = p.id; pValues = { ...p }; pError = null; pOpen = true; }
  function adopt(f) {
    const r = stat[key(f)]?.report;
    newPrinter({
      bezeichnung: f.modell ?? r?.modell ?? '', modell: f.modell ?? r?.modell ?? null, serie: f.serie ?? r?.serie ?? null,
      anschluss: f.anschluss, adresse: f.adresse, medium_id: r?.medien?.[0] ?? null,
    });
  }
  async function savePrinter(v) {
    delete v.medium;
    try {
      if (pId) await api.put(`/t/elager_drucker/${pId}`, v);
      else await api.post('/t/elager_drucker', v);
      toast(t('common.saved')); pError = null; await load();
    } catch (e) { pError = e.message; throw e; }
  }
  async function delPrinter() {
    if (!(await askDelete(pValues.bezeichnung))) return;
    try { await api.del(`/t/elager_drucker/${pId}`); toast(t('common.deleted')); pOpen = false; await load(); } catch (e) { pError = e.message; }
  }
</script>

{#snippet statusCell(p)}
  {@const s = stat[key(p)]}
  {#if s?.busy}<span class="muted">{t('labels.asking')}</span>
  {:else if s?.error}<span class="bad">{s.error}</span>
  {:else if s?.report}
    {@const r = s.report}
    <span class:bad={r.fehler.length} class:good={!r.fehler.length}>{r.fehler.length ? r.fehler.join(', ') : r.phase}</span>
    <span class="muted small">{r.modell} · {mediumText(r.medium) || t('labels.no_medium')}</span>
    {#if r.medium.breite}
      {#if r.medien.length}<span class="small">{t('labels.loaded')}: {r.medien.map(mediumName).join(', ')}</span>
      {:else}<button class="btn small quiet" onclick={() => mediumFromStatus(r)}>{t('labels.add_medium')}</button>{/if}
    {/if}
  {/if}
{/snippet}

{#if missing}
  <section class="panel"><p class="empty">{missing}</p></section>
{:else}
  <section class="panel">
    <header class="bar">
      <h2>{t('labels.printers')}</h2>
      <button class="btn" onclick={search} disabled={searching}>{searching ? t('labels.searching') : t('labels.search')}</button>
      <button class="btn" onclick={() => newPrinter()}>{t('labels.new_printer')}</button>
    </header>
    {#if printers.length}
      <table class="data">
        <thead><tr><th>{t('common.name')}</th><th>{t('labels.model')}</th><th>{t('labels.connection')}</th><th>{t('labels.medium')}</th><th>{t('labels.use')}</th><th>{t('labels.status')}</th></tr></thead>
        <tbody>
          {#each printers as p (p.id)}
            <tr class:off={!p.aktiv}>
              <td><button class="link" onclick={() => editPrinter(p)}>{p.bezeichnung}</button></td>
              <td>{p.serie ?? ''} {p.modell ?? ''}</td>
              <td><span class="mono small">{p.anschluss}: {p.adresse}</span></td>
              <td>{p.medium ?? ''}</td>
              <td>{p.verwendung ?? ''}</td>
              <td class="status"><button class="btn small" onclick={() => ask(p)}>{t('labels.ask')}</button> {@render statusCell(p)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="muted">{t('labels.no_printers')}</p>
    {/if}

    {#if shownFound}
      <h3>{t('labels.found')}</h3>
      {#if shownFound.length}
        <table class="data">
          <thead><tr><th>{t('labels.model')}</th><th>{t('labels.connection')}</th><th>{t('labels.source')}</th><th>{t('labels.status')}</th><th></th></tr></thead>
          <tbody>
            {#each shownFound as f (key(f))}
              <tr>
                <td>{f.modell ?? '—'}</td>
                <td><span class="mono small">{f.anschluss}: {f.adresse}</span></td>
                <td class="muted small">{f.quelle}</td>
                <td class="status"><button class="btn small" onclick={() => ask(f)}>{t('labels.ask')}</button> {@render statusCell(f)}</td>
                <td class="num">{#if setUp(f)}<span class="muted small">{t('labels.set_up')}</span>{:else}<button class="btn small" onclick={() => adopt(f)}>{t('labels.adopt')}</button>{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="muted">{t('labels.nothing_found')}</p>
      {/if}
    {/if}
  </section>

  <section class="panel">
    <header class="bar">
      <h2>{t('labels.media')}</h2>
      <button class="btn" onclick={() => importPreview()}>{t('labels.import')}</button>
      <button class="btn" onclick={() => csvInput.click()}>{t('labels.import_csv')}</button>
      <input type="file" accept=".csv,text/csv" hidden bind:this={csvInput} onchange={importFile} />
      <button class="btn" onclick={() => newMedium()}>{t('labels.new_medium')}</button>
    </header>
    {#if media.length}
      <table class="data">
        <thead><tr><th>{t('labels.medium_name')}</th><th>{t('labels.series')}</th><th>{t('labels.kind')}</th><th>{t('labels.material')}</th><th>{t('labels.size')}</th><th>{t('labels.colour')}</th><th>{t('labels.properties')}</th></tr></thead>
        <tbody>
          {#each media as m (m.id)}
            <tr>
              <td><button class="link" onclick={() => editMedium(m)}>{m.bezeichnung}</button></td>
              <td>{m.serie}</td>
              <td>{m.art ?? ''}</td>
              <td>{m.material ?? ''}</td>
              <td class="mono">{size(m)}{#if m.breite && !m.laenge} <span class="muted">{t('labels.endless')}</span>{/if}</td>
              <td>{m.farbe ?? ''}{#if m.druckfarben === 'schwarz-rot'} <span class="muted">({t('labels.black_red')})</span>{/if}</td>
              <td class="small">
                {[m.klebend ? t('labels.adhesive') : t('labels.not_adhesive'), m.abloesbar ? t('labels.removable') : '', m.ausschneiden ? t('labels.cut_out') : '', m.umriss ? t('labels.outline') : '', m.kraeftig ? `${t('labels.dense_short')} ${m.kraeftig}` : ''].filter(Boolean).join(' · ')}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="muted">{t('labels.no_media')}</p>
    {/if}
  </section>
{/if}

<Modal bind:open={imp.open} title={t('labels.import_title')} width={520}>
  {#if imp.report}
    <p><strong>{t('labels.import_new', { n: imp.report.neu.length })}</strong></p>
    <p class="small names">{imp.report.neu.join(', ')}</p>
    {#if imp.report.vorhanden.length}<p class="muted small">{t('labels.import_known', { n: imp.report.vorhanden.length })}</p>{/if}
  {/if}
  {#snippet actions()}
    <button class="btn" onclick={() => (imp.open = false)}>{t('common.cancel')}</button>
    <button class="btn primary" onclick={importRun} disabled={imp.busy}>{t('labels.import_go', { n: imp.report?.neu.length ?? 0 })}</button>
  {/snippet}
</Modal>

<FormDialog bind:open={mOpen} title={mId ? t('common.edit') : t('labels.new_medium')} fields={mediumFields} values={mValues} onsave={saveMedium} ondelete={mId ? delMedium : null} error={mError} />
<FormDialog bind:open={pOpen} title={pId ? t('common.edit') : t('labels.new_printer')} fields={printerFields} values={pValues} onsave={savePrinter} ondelete={pId ? delPrinter : null} error={pError} />

<style>
  .bar { display: flex; gap: var(--s2); align-items: center; margin-bottom: var(--s3); }
  .bar h2 { margin: 0 auto 0 0; }
  h3 { margin: var(--s4) 0 var(--s2); font-size: 1rem; }
  .link { border: 0; background: none; padding: 0; color: var(--copper-2); cursor: pointer; font: inherit; font-weight: 700; text-align: left; }
  .link:hover { text-decoration: underline; }
  .status { display: flex; flex-wrap: wrap; gap: 4px var(--s2); align-items: baseline; }
  .good { color: var(--green, #2e7d32); font-weight: 700; }
  .bad { color: var(--red); }
  tr.off td { opacity: 0.55; }
  .names { max-height: 12rem; overflow: auto; }
</style>
