// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

/**
 * HTML of the camera view. The webview does no network access at all: pictures come
 * from the extension host as data: URLs (CSP img-src data:), every action goes back as
 * a message.
 * @param {string} cspSource
 * @param {string} nonce
 */
function viewHtml(cspSource, nonce) {
  return `<!DOCTYPE html>
<html lang="de">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src ${cspSource} 'unsafe-inline'; script-src 'nonce-${nonce}';">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>ElagER Kamera</title>
<style>
  body { margin: 0; padding: 6px; color: var(--vscode-foreground); font: var(--vscode-font-size) var(--vscode-font-family); }
  .row { display: flex; flex-wrap: wrap; gap: 4px; align-items: center; margin-bottom: 6px; }
  button { font: inherit; padding: 3px 8px; border-radius: 2px; cursor: pointer; border: 1px solid var(--vscode-button-border, transparent);
    background: var(--vscode-button-secondaryBackground); color: var(--vscode-button-secondaryForeground); }
  button:hover:not(:disabled) { background: var(--vscode-button-secondaryHoverBackground); }
  button[aria-pressed="true"] { outline: 1px solid var(--vscode-focusBorder); background: var(--vscode-button-secondaryHoverBackground); }
  button:disabled { opacity: .5; cursor: default; }
  button.primary { background: var(--vscode-button-background); color: var(--vscode-button-foreground); font-weight: 600; padding: 5px 12px; }
  button.primary:hover:not(:disabled) { background: var(--vscode-button-hoverBackground); }
  select { font: inherit; max-width: 100%; background: var(--vscode-dropdown-background); color: var(--vscode-dropdown-foreground); border: 1px solid var(--vscode-dropdown-border); }
  #pics img { display: block; width: 100%; height: auto; margin-bottom: 4px; background: #000; }
  #pics.held img { outline: 2px solid var(--vscode-charts-orange, #b87333); }
  #status { color: var(--vscode-descriptionForeground); }
  #status.error, #status.auth { color: var(--vscode-errorForeground); }
  #notes { color: var(--vscode-editorWarning-foreground, #c90); }
  #status.live { color: var(--vscode-charts-green, #3a3); }
  .muted { color: var(--vscode-descriptionForeground); }
  a { color: var(--vscode-textLink-foreground); cursor: pointer; }
  [hidden] { display: none !important; }
</style>
</head>
<body>
<div class="row">
  <button id="ask" class="primary" title="Aktuelles Kamerabild als PNG an den Claude-Chat anhängen (Strg+Alt+K)">KI fragen</button>
  <button id="snap" title="Bild an der Werkbank festhalten (wie der Snapshot-Knopf in ElagER)">Snapshot</button>
  <button id="release" hidden title="Festgehaltenes Bild freigeben, zurück zum Livebild">Freigeben</button>
  <span id="busy" class="muted"></span>
</div>
<div class="row" id="stations"></div>
<div class="row" id="cams"></div>
<div id="pics"><img id="live" alt="Kamerabild" hidden></div>
<div class="row">
  <span id="status">getrennt</span>
</div>
<div class="row" id="notes"></div>
<div class="row muted">
  <span id="addr"></span>
  <span id="token"></span>
  <a id="tokenBtn">Token eintragen</a>
  <a id="settingsBtn">Einstellungen</a>
</div>
<script nonce="${nonce}">
(() => {
  const vscode = acquireVsCodeApi();
  const $ = (id) => document.getElementById(id);
  const pics = $('pics'), live = $('live');
  let state = { tabs: [], client: '', camera: 'all', held: false };
  let held = null;

  $('ask').onclick = () => vscode.postMessage({ type: 'ask' });
  $('snap').onclick = () => vscode.postMessage({ type: 'snapshot' });
  $('release').onclick = () => vscode.postMessage({ type: 'release' });
  $('tokenBtn').onclick = () => vscode.postMessage({ type: 'setToken' });
  $('settingsBtn').onclick = () => vscode.postMessage({ type: 'settings' });

  // each shown picture is confirmed, so the host sends the next only then (no queue)
  live.onload = live.onerror = () => vscode.postMessage({ type: 'ack' });

  function setStatus(s, role) {
    const el = $('status');
    el.textContent = s.text + (role === 'follower' ? ' · geteilt' : '');
    el.className = s.state || '';
  }

  function render() {
    const s = state;
    setStatus(s.status || { text: '' }, s.role);
    $('addr').textContent = s.url ? s.url : 'Adresse fehlt';
    $('token').textContent = s.tokenSet ? 'Token: **********' : 'Token fehlt';
    $('tokenBtn').textContent = s.tokenSet ? 'Token ändern' : 'Token eintragen';
    $('busy').textContent = s.busy || '';
    $('notes').textContent = (s.notes || []).join(' · ');
    const ready = !!(s.url && s.tokenSet) && !s.busy;
    $('ask').disabled = !ready;
    $('snap').disabled = !ready;
    $('release').disabled = !!s.busy;
    $('snap').hidden = !!s.held;
    $('release').hidden = !s.held;

    const tabs = s.tabs || [];
    const st = $('stations');
    st.textContent = '';
    if (tabs.length > 1) {
      const sel = document.createElement('select');
      sel.title = 'Arbeitsplatz (ElagER-Reiter mit Kamera)';
      for (const t of tabs) {
        const o = document.createElement('option');
        o.value = String(t.client_id);
        o.textContent = t.user + ' #' + t.client_id + ' – ' + (t.cameras || []).join(', ');
        o.selected = String(t.client_id) === s.client;
        sel.append(o);
      }
      sel.onchange = () => vscode.postMessage({ type: 'client', value: sel.value });
      st.append(sel);
    }
    const tab = tabs.find((t) => String(t.client_id) === s.client);
    const cams = $('cams');
    cams.textContent = '';
    if (tab) {
      const add = (label, cam) => {
        const b = document.createElement('button');
        b.textContent = label;
        b.setAttribute('aria-pressed', String(cam === s.camera));
        b.onclick = () => vscode.postMessage({ type: 'camera', value: cam });
        cams.append(b);
      };
      add('Alle Kameras', 'all');
      (tab.cameras || []).forEach((name, i) => add(name, String(i)));
    }
  }

  function showHeld(images) {
    held = images;
    for (const el of [...pics.querySelectorAll('img.held')]) el.remove();
    pics.classList.toggle('held', !!images);
    live.hidden = !!images || !live.src;
    for (const src of images || []) {
      const img = document.createElement('img');
      img.className = 'held';
      img.alt = 'Festgehaltenes Kamerabild';
      img.src = src;
      pics.append(img);
    }
  }

  window.addEventListener('message', (e) => {
    const m = e.data;
    if (m.type === 'frame') {
      // held picture shown, or the same picture again (no load event follows): confirm now
      if (held || m.data === live.src) return vscode.postMessage({ type: 'ack' });
      live.src = m.data;
      live.hidden = false;
    } else if (m.type === 'state') {
      state = m;
      render();
    } else if (m.type === 'status') {
      state.status = m.status;
      state.role = m.role;
      setStatus(m.status, m.role);
    } else if (m.type === 'held') {
      showHeld(m.images);
    }
  });
  vscode.postMessage({ type: 'ready' });
})();
</script>
</body>
</html>`;
}

module.exports = { viewHtml };
