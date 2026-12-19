<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { qty, euro, percent, dateTime } from '../lib/format.js';
  import { go } from '../lib/router.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';

  let o = $state(null);
  let below = $state([]);

  async function load() {
    try {
      [o, below] = await Promise.all([api.get('/overview'), api.get('/stock/below-min')]);
    } catch (e) { fail(e); }
  }
  $effect(() => { load(); });

  async function orderBelow(r) {
    try {
      await api.post('/orders', { variante_id: r.bauteilvariante_id });
      toast(t('variant.ordered'));
      load();
    } catch (e) { fail(e); }
  }
</script>

<div class="page">
  <h1>{t('overview.title')}</h1>
  {#if o}
    <dl class="figures">
      <div><dt>{t('overview.parts')}</dt><dd>{qty(o.bauteile)}</dd><span class="muted small">{qty(o.varianten)} {t('overview.variants')}</span></div>
      <div><dt>{t('overview.pieces')}</dt><dd>{qty(o.stueck_gesamt)}</dd><span class="muted small">{qty(o.kisten)} {t('overview.boxes')}</span></div>
      <div><dt>{t('overview.value')}</dt><dd><a href="#/inventory" title={t('inventory.title')}>{euro(o.lagerwert)}</a></dd>
        <span class="muted small">{t('overview.value_coverage', { pct: percent(o.lagerwert_abdeckung) })}</span></div>
      <div class:alert={o.unter_mindestmenge > 0}><dt>{t('overview.below_min')}</dt><dd>{qty(o.unter_mindestmenge)}</dd></div>
      <div><dt>{t('overview.open_orders')}</dt><dd><a href="#/orders">{qty(o.bestellungen_offen)}</a></dd></div>
      <div><dt>{t('overview.projects')}</dt><dd><a href="#/projects">{qty(o.projekte)}</a></dd></div>
    </dl>

    {#if below.length}
      <section class="panel">
        <h2>{t('overview.below_list')}</h2>
        <table class="data">
          <thead><tr><th>{t('parts.title')}</th><th>{t('storage.box')}</th><th class="num">{t('storage.quantity')}</th><th class="num">{t('storage.minimum')}</th><th class="num">{t('overview.ordered')}</th><th></th></tr></thead>
          <tbody>
            {#each below as r}
              <tr class="click" onclick={() => go('parts', r.bauteil_id)}>
                <td><strong>{r.bauteil}</strong> <span class="muted">{r.variante ?? ''} {r.gehause ?? ''}</span></td>
                <td>{r.kiste ?? t('storage.without_box')} {#if r.lagernr}<span class="mono">{r.lagernr}</span>{/if}</td>
                <td class="num">{qty(r.menge)}</td>
                <td class="num">{qty(r.mengemin)}</td>
                <td class="num">{r.menge_bestellt ? qty(r.menge_bestellt) : ''}</td>
                <td class="num">{#if !r.menge_bestellt}<button class="btn small" onclick={(e) => { e.stopPropagation(); orderBelow(r); }}>{t('variant.order')}</button>{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </section>
    {/if}

    <section class="panel">
      <h2>{t('overview.recent')}</h2>
      {#if o.letzte_bewegungen.length}
        <table class="data">
          <thead><tr><th>{t('common.date')}</th><th>{t('parts.title')}</th><th>{t('storage.box')}</th><th class="num">{t('movement.delta')}</th><th class="num">{t('movement.after')}</th><th>{t('movement.user')}</th><th>{t('movement.reason')}</th></tr></thead>
          <tbody>
            {#each o.letzte_bewegungen as m}
              <tr class="click" onclick={() => go('parts', m.bauteil_id)}>
                <td class="muted">{dateTime(m.datum)}</td>
                <td><strong>{m.bauteil}</strong> <span class="muted">{m.variante ?? ''}</span></td>
                <td>{m.kiste ?? ''}</td>
                <td class="num mono" class:pos={m.pmmenge > 0} class:neg={m.pmmenge < 0}>{m.pmmenge > 0 ? '+' : ''}{qty(m.pmmenge)}</td>
                <td class="num mono">{qty(m.menge)}</td>
                <td>{m.username ?? ''}</td>
                <td class="muted">{m.grund ?? ''}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      {:else}
        <p class="empty">{t('overview.no_movements')}</p>
      {/if}
    </section>
  {:else}
    <p class="muted">{t('common.loading')}</p>
  {/if}
</div>

<style>
  .page { padding: var(--s5); display: grid; gap: var(--s5); max-width: 1280px; }
  .figures { display: grid; grid-template-columns: repeat(auto-fit, minmax(170px, 1fr)); gap: 1px; margin: 0; background: var(--line); border: 1px solid var(--line); border-radius: var(--r-m); overflow: hidden; }
  .figures > div { background: var(--silk); padding: var(--s4); display: grid; gap: 2px; }
  .figures dt { color: var(--ink-2); font-size: 0.9rem; }
  .figures dd { margin: 0; font-size: 1.9rem; font-weight: 700; font-variant-numeric: tabular-nums; line-height: 1.1; }
  .figures dd a { color: inherit; text-decoration: none; border-bottom: 2px solid var(--copper); }
  .figures .alert { background: var(--amber-tint); }
  .figures .alert dd { color: #7a5408; }
  section { padding: var(--s4); display: grid; gap: var(--s3); overflow: auto; }
  .pos { color: var(--green); }
  .neg { color: var(--red); }
</style>
