<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // The stock as KiCad HTTP library: downloads the .kicad_httplib file for this
  // caller. The server puts in the caller's own read-only KiCad key (logged-in
  // user, token client) or none (this computer, open network server).
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';

  let busy = $state(false);

  async function download() {
    if (busy) return;
    busy = true;
    try {
      const file = await api.get('/kicad/httplib');
      const a = document.createElement('a');
      a.href = URL.createObjectURL(new Blob([JSON.stringify(file, null, 2) + '\n'], { type: 'application/json' }));
      a.download = 'ElageR.kicad_httplib';
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
      toast(t(file?.source?.token ? 'kicadlib.downloaded_key' : 'kicadlib.downloaded'));
    } catch (e) { fail(e); } finally { busy = false; }
  }
</script>

<section class="panel">
  <h2>{t('kicadlib.title')}</h2>
  <p class="hint">{t('kicadlib.hint')}</p>
  <p class="hint">{t('kicadlib.key_hint')}</p>
  <div class="row btns">
    <button class="btn" onclick={download} disabled={busy}>{busy ? t('common.loading') : t('kicadlib.download')}</button>
  </div>
</section>
