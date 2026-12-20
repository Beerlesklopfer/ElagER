<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // "Material in Bestückerkiste umlagern": the preview of GET /api/projects/{id}/kit
  // (what comes from where, what is already there, what is missing; nothing booked),
  // then POST with confirm: true books the transfers (journaled as usual). The server
  // plans again from the current stock when booking; shortfalls stay listed.
  import Modal from './Modal.svelte';
  import { api, qs } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty } from '../lib/format.js';
  import { toast } from '../lib/toast.svelte.js';
  let { open = $bindable(false), projectId = null, boards = 1, ondone = () => {} } = $props();

  let n = $state(1);
  let plan = $state(null);
  let busy = $state(false);
  let error = $state('');
  let seq = 0;
  // fresh for every opening: the boards of the project view
  $effect(() => { if (open) { n = Number(boards) > 0 ? Number(boards) : 1; plan = null; error = ''; preview(); } });

  async function preview() {
    const id = projectId, q = Number(n), s = ++seq;
    if (!id || !(q > 0)) { plan = null; return; }
    busy = true; error = '';
    try { const r = await api.get(`/projects/${id}/kit${qs({ quantity: q })}`); if (s === seq) plan = r; }
    catch (e) { if (s === seq) { plan = null; error = e.message ?? String(e); } }
    finally { if (s === seq) busy = false; }
  }
  async function book() {
    if (!plan || plan.gebucht || !plan.umlagerungen || busy) return;
    busy = true; error = '';
    const s = ++seq;
    try {
      const r = await api.post(`/projects/${projectId}/kit`, { quantity: Number(n), confirm: true });
      if (s !== seq) return;
      plan = r;
      toast(t('kit.booked', { n: r.umlagerungen }));
      ondone(r);
    } catch (e) { error = e.message ?? String(e); } finally { if (s === seq) busy = false; }
  }
  const missing = $derived(plan ? plan.lines.filter((l) => l.fehlt > 0).length : 0);
  const problems = $derived(plan ? plan.lines.filter((l) => l.problem || l.fehler).length : 0);
</script>

<Modal bind:open title={t('kit.title')} width={900} name="project-kit">
  <div class="form">
    <div class="row wrap">
      <label class="row">{t('projects.boards')}
        <input type="number" min="1" step="1" bind:value={n} style="width: 90px" disabled={plan?.gebucht} onchange={preview} />
      </label>
      {#if plan}
        <span class="small">{t('kit.target')}: <strong>{plan.kiste}</strong>{#if plan.ueber} <span class="muted">{t('location.via', { name: plan.ueber.bezeichnung })}</span>{/if}</span>
      {/if}
    </div>
    {#if plan}
      <p class="verdict small" class:ok={plan.complete} class:bad={!plan.complete}>
        {#if plan.gebucht}{t('kit.done', { n: plan.umlagerungen })}{:else}{t('kit.planned', { n: plan.umlagerungen })}{/if}
        {#if missing} · {t('kit.missing_n', { n: missing })}{/if}
        {#if problems} · {t('kit.problems_n', { n: problems })}{/if}
        {#if plan.unlinked.length} · {t('projects.unlinked', { n: plan.unlinked.length })}{/if}
      </p>
      {#if !plan.gebucht}<p class="muted small">{t('kit.preview_hint')}</p>{/if}
      {#if plan.lines.length}
        <div class="scrollbox">
          <table class="data">
            <thead><tr><th>{t('parts.title')}</th><th>{t('projects.designator')}</th><th class="num">{t('projects.need')}</th><th class="num">{t('kit.there')}</th><th class="num">{t('kit.move')}</th><th>{t('kit.from')}</th><th class="num">{t('projects.missing')}</th></tr></thead>
            <tbody>
              {#each plan.lines as l (l.variante_id)}
                <tr>
                  <td>{l.bezeichnung}{#if l.problem}<div class="bad small">{l.problem}</div>{/if}{#if l.fehler}<div class="bad small">{l.fehler}</div>{/if}</td>
                  <td class="mono small">{l.designators.join(', ')}</td>
                  <td class="num mono">{qty(l.bedarf)}</td>
                  <td class="num mono">{qty(l.schon_da)}</td>
                  <td class="num mono">{qty(l.umlagern)}</td>
                  <td class="small">{#each l.moves as m}<div>{qty(m.menge)} × {m.von}</div>{/each}{#if l.umlagern > 0 && l.ziel_fach}<div class="muted">→ {t('storage.compartment')} {l.ziel_fach}</div>{/if}</td>
                  <td class="num mono" class:miss={l.fehlt > 0}>{l.fehlt > 0 ? qty(l.fehlt) : ''}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else}
        <p class="empty">{t('projects.no_positions')}</p>
      {/if}
    {:else if busy}
      <p class="muted">{t('kit.loading')}</p>
    {/if}
    {#if error}<p class="err small" role="alert">{error}</p>{/if}
    <div class="row end">
      {#if plan?.gebucht}
        <button class="btn primary" type="button" onclick={() => (open = false)}>{t('common.close')}</button>
      {:else}
        <button class="btn" type="button" onclick={() => (open = false)}>{t('common.cancel')}</button>
        <button class="btn primary" type="button" onclick={book} disabled={busy || !plan || !plan.umlagerungen}>{t('kit.book')}</button>
      {/if}
    </div>
  </div>
</Modal>

<style>
  .form { display: grid; gap: var(--s3); }
  .end { justify-content: flex-end; gap: var(--s2); }
  .scrollbox { max-height: 55vh; overflow: auto; }
  .verdict { margin: 0; font-weight: 600; }
  .ok { color: var(--green); }
  .bad { color: var(--red); }
  .miss { color: var(--red); font-weight: 600; }
  .err { color: var(--red); margin: 0; }
</style>
