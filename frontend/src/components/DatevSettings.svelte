<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Einstellungen → Betrieb → DATEV-Export (J5): consultant and client number (from
  // the tax adviser; without them no export), length of the general ledger accounts
  // and the first month of the fiscal year. Table elager_datev (not versioned).
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';

  // dirty: unsaved input (Einstellungen asks before leaving the page)
  let { dirty = $bindable(0) } = $props();
  let v = $state(null);
  async function load() {
    try {
      const s = await api.get('/sales/datev/settings');
      dirty = 0;
      v = { beraternummer: s.beraternummer ?? '', mandantennummer: s.mandantennummer ?? '', sachkontenlaenge: s.sachkontenlaenge, wj_beginn_monat: s.wj_beginn_monat };
    } catch (e) { fail(e); }
  }
  load();
  async function save(e) {
    e.preventDefault();
    try {
      await api.put('/sales/datev/settings', { ...v, sachkontenlaenge: Number(v.sachkontenlaenge), wj_beginn_monat: Number(v.wj_beginn_monat) });
      toast(t('common.saved'));
      load();
    } catch (e2) { fail(e2); }
  }
  const months = Array.from({ length: 12 }, (_, i) => i + 1);
</script>

<header class="bar"><h2>{t('datev.settings')}</h2></header>
<p class="muted small">{t('datev.settings_intro')}</p>
{#if v}
  <form class="form" onsubmit={save} oninput={() => (dirty = 1)} onchange={() => (dirty = 1)}>
    <label class="field">{t('datev.consultant')}<input type="text" inputmode="numeric" maxlength="7" bind:value={v.beraternummer} placeholder="1001–9999999" /></label>
    <label class="field">{t('datev.client')}<input type="text" inputmode="numeric" maxlength="5" bind:value={v.mandantennummer} placeholder="1–99999" /></label>
    <label class="field">{t('datev.account_length')}<input type="number" min="4" max="8" step="1" bind:value={v.sachkontenlaenge} required /></label>
    <label class="field">{t('datev.fiscal_start')}
      <select bind:value={v.wj_beginn_monat}>{#each months as m}<option value={m}>01.{String(m).padStart(2, '0')}.</option>{/each}</select></label>
    <div class="actions wide"><button class="btn primary" type="submit">{t('common.save')}</button></div>
  </form>
{/if}

<style>
  .bar { display: flex; gap: var(--s3); align-items: center; }
  .bar h2 { margin: 0 auto 0 0; }
  .form { display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: var(--s3); max-width: 900px; }
  .wide { grid-column: 1 / -1; }
  .actions { display: flex; justify-content: flex-end; }
  .muted { color: var(--ink-2); }
</style>
