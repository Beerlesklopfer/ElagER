<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Einstellungen → Betrieb: defaults of order confirmations to customers (table
  // elager_kundenab_vorgabe): text before and after the lines, e-mail template. Empty
  // fields use the defaults of the code, shown greyed.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';

  const uid = $props.id();
  let data = $state(null);
  let v = $state({});
  let busy = $state(false);

  async function load() {
    try {
      data = await api.get('/sales/customer-abs/settings');
      const g = data.vorgabe ?? {};
      v = { einleitung: g.einleitung ?? '', schluss: g.schluss ?? '', mail_betreff: g.mail_betreff ?? '', mail_text: g.mail_text ?? '' };
    } catch (e) { fail(e); }
  }
  load();

  async function save(e) {
    e.preventDefault();
    busy = true;
    const txt = (s) => (s ?? '').trim() || null;
    try {
      await api.put('/sales/customer-abs/settings', { einleitung: txt(v.einleitung), schluss: txt(v.schluss), mail_betreff: txt(v.mail_betreff), mail_text: txt(v.mail_text) });
      toast(t('common.saved'));
      await load();
    } catch (err) { fail(err); } finally { busy = false; }
  }
</script>

{#if data?.verfuegbar}
  <header class="bar"><h2>{t('cab.settings')}</h2></header>
  <p class="muted small">{t('cab.settings_intro')}</p>
  <form id="cab-settings-{uid}" class="form" onsubmit={save}>
    <label class="field wide">{t('sales.intro')}<textarea rows="2" bind:value={v.einleitung} maxlength="2000" placeholder={data.standard.einleitung}></textarea></label>
    <label class="field wide">{t('offer.closing')}<textarea rows="2" bind:value={v.schluss} maxlength="2000" placeholder={data.standard.schluss}></textarea></label>
    <label class="field wide">{t('offer.mail_subject')}<input type="text" bind:value={v.mail_betreff} maxlength="255" placeholder={data.standard.mail_betreff} /></label>
    <label class="field wide">{t('offer.mail_text')}<textarea rows="7" bind:value={v.mail_text} maxlength="5000" placeholder={data.standard.mail_text}></textarea>
      <span class="hint">{t('company.mail_hint')} {(data.standard.platzhalter ?? []).map((p) => `${p.name} – ${p.bedeutung}`).join(' · ')}</span>
      <span class="hint">{t('company.mail_hint_syntax')}</span></label>
  </form>
  <div class="actions"><button class="btn primary" type="submit" form="cab-settings-{uid}" disabled={busy}>{t('common.save')}</button></div>
{:else if data}
  <p class="muted small">{t('cab.settings_upgrade')}</p>
{/if}

<style>
  .bar { display: flex; gap: var(--s3); align-items: center; }
  .bar h2 { margin: 0; }
  .form { display: grid; grid-template-columns: repeat(auto-fit, minmax(200px, 1fr)); gap: var(--s3); max-width: 900px; }
  .wide { grid-column: 1 / -1; }
  .field textarea { width: 100%; resize: vertical; font-family: inherit; }
  .hint { color: var(--ink-3); font-size: 0.8rem; }
  .actions { display: flex; justify-content: flex-end; max-width: 900px; }
</style>
