<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Live refresh with unsaved input: the data changed meanwhile (another workstation, the AI),
  // the view did not reload so nothing typed is lost. The button reloads.
  import { t } from '../lib/i18n.svelte.js';
  let { stale = false, onreload } = $props();
</script>

{#if stale}
  <button type="button" class="btn small stale" title={t('live.stale_hint')} onclick={() => onreload?.()}>{t('live.stale')}</button>
{/if}

<style>
  .stale { border-color: var(--copper-2); color: #6d4c06; }
</style>
