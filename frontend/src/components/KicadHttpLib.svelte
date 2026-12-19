<!-- SPDX-FileCopyrightText: 2026 ElageR contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // The stock as KiCad HTTP library: downloads the .kicad_httplib file for this
  // caller. The server puts in the caller's own read-only KiCad key (logged-in
  // user, token client) or none (this computer, open network server). A file
  // without a full server address would be useless: it is not offered.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { toast } from '../lib/toast.svelte.js';

  let busy = $state(false);
  // why no file was offered (shown in the panel)
  let problem = $state('');
  // the server sends the internal fields ([KiCad] HttpIntern=1); null: not asked yet
  let internal = $state(null);

  async function download() {
    if (busy) return;
    busy = true;
    problem = '';
    try {
      const res = await api.raw('/kicad/httplib');
      internal = res.headers.get('x-elager-kicad-intern') === '1';
      const file = await res.json();
      if (!/^https?:\/\//.test(file?.source?.root_url ?? '')) {
        problem = t('kicadlib.bad_url');
        return;
      }
      const a = document.createElement('a');
      a.href = URL.createObjectURL(new Blob([JSON.stringify(file, null, 2) + '\n'], { type: 'application/json' }));
      a.download = 'ElageR.kicad_httplib';
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 1000);
      toast(t(file.source.token ? 'kicadlib.downloaded_key' : 'kicadlib.downloaded'));
    } catch (e) { problem = e.message; } finally { busy = false; }
  }
</script>

<section class="panel">
  <h2>{t('kicadlib.title')}</h2>
  <p class="hint">{t('kicadlib.hint')}</p>
  <p class="hint">{t(internal ? 'kicadlib.fields_on' : 'kicadlib.fields_hint')}</p>
  <p class="hint">{t('kicadlib.key_hint')}</p>
  {#if problem}<p class="warn" role="alert">{problem}</p>{/if}
  <div class="row btns">
    <button class="btn" onclick={download} disabled={busy}>{busy ? t('common.loading') : t('kicadlib.download')}</button>
  </div>
</section>

<style>
  .warn { color: var(--red); background: var(--red-tint); padding: var(--s2) var(--s3); border-radius: var(--r-s); }
</style>
