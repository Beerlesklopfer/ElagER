<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Camera popup (header button): which cameras of this workstation the AI may look through.
  import { untrack } from 'svelte';
  import Modal from './Modal.svelte';
  import AiChat from './AiChat.svelte';
  import ScanPanel from './ScanPanel.svelte';
  import { t } from '../lib/i18n.svelte.js';
  import { session, saveSession } from '../lib/session.svelte.js';
  import { camera, askPermission, refreshDevices, toggleCamera, cameraStream, held, holdPictures, releasePictures, setEnhance, currentId, showCamera, roleOf, roleDevice, setRole, showRole } from '../lib/camera.svelte.js';
  import { scan, readNow, setContinuous, run, refreshHits, prepareScanner, stopScanner } from '../lib/scan.svelte.js';
  import { remote, askState, askAI, chat, loadChat, clearChat } from '../lib/remote.svelte.js';
  import { ask as confirmAsk } from '../lib/confirm.svelte.js';
  let question = $state('');
  let snapError = $state('');
  let snapping = $state(false);
  const canAsk = $derived(remote.connected && !snapping && askState.state !== 'sending' && askState.state !== 'queued');
  /** the frozen picture of camera `id`, if one is held */
  const frozen = (id) => held.pics.find((p) => p.id === id);
  async function snapshot() {
    snapError = '';
    snapping = true;
    try { await holdPictures(false); } catch (e) { snapError = String(e?.message || e); } finally { snapping = false; }
  }
  // the question goes with the pictures of this moment: without a Snapshot of the user, a new one
  // is taken for every question (never the picture of an earlier one)
  async function ask() {
    if (!canAsk) return;
    snapError = '';
    if (!held.pics.length || held.auto) {
      snapping = true;
      try { await holdPictures(true); } catch (e) { snapError = String(e?.message || e); return; } finally { snapping = false; }
    }
    if (askAI(question.trim() || t('camera.ask_ai_default'))) question = '';
    else if (held.auto) releasePictures();
  }
  const askHint = $derived(
    askState.state === 'error' ? askState.error
    : askState.state ? t(`camera.ask_${askState.state}`)
    : remote.connected ? t('camera.ask_ai_hint') : t('camera.ask_offline'));
  let { open = $bindable(false) } = $props();
  // the window's size is kept under "camera-chat" now; the old key (720px, no chat column) goes
  try { localStorage.removeItem('elager.window.camera'); } catch { /* storage off */ }

  $effect(() => { if (open) untrack(refreshDevices); });
  // the camera chat as the server keeps it (answers that came while the window was closed)
  $effect(() => { if (open && remote.connected) untrack(loadChat); });
  /** the question an answer belongs to */
  const questionOf = (e) => e.request_id != null ? chat.entries.find((q) => q.kind === 'question' && q.request_id === e.request_id) : null;
  const stamp = (at) => { const d = new Date(at); return isNaN(d) ? '' : d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }); };
  const short = (s) => (s.length > 40 ? `${s.slice(0, 40)}…` : s);
  let logEl = $state(null);
  /** the log was at (or near) its end before the last change: follow new entries */
  let atEnd = true;
  const onLogScroll = () => { if (logEl) atEnd = logEl.scrollHeight - logEl.scrollTop - logEl.clientHeight < 40; };
  // newest at the bottom: follow new entries, unless the user scrolled up to read older ones
  $effect(() => {
    void chat.entries.length;
    if (logEl && atEnd) queueMicrotask(() => { logEl.scrollTop = logEl.scrollHeight; });
  });
  async function clearHistory() {
    if (await confirmAsk({ title: t('camera.chat_clear'), text: t('camera.chat_clear_confirm'), ok: t('camera.chat_clear'), danger: true })) clearChat();
  }
  // the last read stays while the window is closed: on opening it shows today's stock
  // (bookings in the storage view or part window meanwhile)
  $effect(() => { if (open) untrack(refreshHits); });
  // the code reader (WebAssembly) is loaded only when the window opens and goes when it closes
  $effect(() => { untrack(open ? prepareScanner : stopScanner); });
  // continuous code reading runs only while the window is open (the choice is kept)
  $effect(() => {
    const on = open && scan.on;
    untrack(() => { run(on); if (!open) scan.paused = false; });
  });
  const cur = $derived(currentId());
  const ROLES = ['overview', 'microscope'];
  let switching = $state(false);
  async function role(r) {
    if (switching) return;
    switching = true;
    try { await showRole(r); } finally { switching = false; }
  }
  // keys while this window is on top and no field has the focus:
  // 1 overview, 2 microscope, space reads the codes now
  function onKey(e) {
    if (!open || e.ctrlKey || e.metaKey || e.altKey || e.isComposing) return;
    const tag = e.target?.tagName;
    if (['INPUT', 'TEXTAREA', 'SELECT'].includes(tag) || e.target?.isContentEditable || (tag === 'BUTTON' && e.key === ' ')) return;
    const top = [...document.querySelectorAll('dialog[open]')].pop();
    if (!top?.querySelector('.camwin')) return;
    if (e.key === '1' || e.key === '2') { e.preventDefault(); role(ROLES[Number(e.key) - 1]); }
    else if (e.key === ' ' && camera.live.length) { e.preventDefault(); readNow(true); }
  }
  // live preview of a running camera
  function preview(node, id) {
    const set = (i) => { node.srcObject = cameraStream(i); };
    set(id);
    return { update: set, destroy: () => { node.srcObject = null; } };
  }
</script>

<!-- preview of the marking enhancement (the pictures for the AI get the exact one, camera.svelte.js) -->
<svg width="0" height="0" style="position:absolute" aria-hidden="true">
  <filter id="elager-enhance" color-interpolation-filters="sRGB">
    <feColorMatrix type="saturate" values="0" />
    <feComponentTransfer><feFuncR type="linear" slope="1.8" intercept="-0.4" /><feFuncG type="linear" slope="1.8" intercept="-0.4" /><feFuncB type="linear" slope="1.8" intercept="-0.4" /></feComponentTransfer>
    <feConvolveMatrix order="3" kernelMatrix="0 -1 0 -1 5 -1 0 -1 0" preserveAlpha="true" />
  </filter>
</svg>

<svelte:window onkeydown={onKey} />

<!-- wide: camera and controls on the left, the AI chat as a column on the right at full height;
     narrow: stacked, each part scrolls on its own (the window itself never needs scrolling) -->
<Modal bind:open title={t('camera.title')} width={1400} passive name="camera-chat">
{#snippet chatlog()}
  <section class="camchat" aria-label={t('camera.chat_title')}>
    <div class="chathead">
      <strong class="small">{t('camera.chat_title')}</strong>
      {#if chat.entries.length}<button type="button" class="btn small" onclick={clearHistory}>{t('camera.chat_clear')}</button>{/if}
    </div>
    <ol class="log" bind:this={logEl} onscroll={onLogScroll} aria-live="polite">
      {#each chat.entries as e (e.id)}
        {@const q = e.kind === 'answer' ? questionOf(e) : null}
        <li class={e.kind}>
          <span class="meta">{e.kind === 'question' ? t('camera.chat_you') : t('camera.chat_ai')} · {stamp(e.at)}</span>
          {#if q && chat.entries[chat.entries.indexOf(e) - 1]?.id !== q.id}<span class="reply">{t('camera.chat_reply_to', { text: short(q.text) })}</span>{/if}
          <span class="text">{e.text}</span>
          {#if e.kind === 'question' && e.state && e.state !== 'answered'}<span class="state" class:copper={e.state === 'waiting' || e.state === 'taken'}>{t(`camera.chat_${e.state}`)}</span>{/if}
        </li>
      {:else}
        <li class="none hint">{t('camera.chat_empty')}</li>
      {/each}
    </ol>
  </section>
{/snippet}
{#if open}
  <div class="camwrap">
  <div class="camwin">
  <div class="camcol">
  {#if !camera.supported}<span class="hint">{t('camera.unsupported')}</span>
  {:else if !camera.secure}<span class="hint">{t('camera.insecure')}</span>
  {:else if !session.remote}
    <label class="check"><input type="checkbox" bind:checked={session.remote} onchange={saveSession} /> {t('remote.allow')}</label>
    <span class="hint">{t('camera.needs_remote')}</span>
  {:else}
    {#if camera.named && camera.devices.length}
      <ul class="cams">
        {#each camera.devices as d (d.id)}
          <li class:cur={d.id === cur}>
            <label><input type="checkbox" checked={camera.live.includes(d.id)} onchange={async (e) => { const el = e.currentTarget; await toggleCamera(d.id, el.checked); el.checked = camera.live.includes(d.id); }} /> {d.label}</label>
            <select class="role" value={roleOf(d.id)} aria-label={t('camera.role')} onchange={(e) => setRole(d.id, e.currentTarget.value)}>
              <option value="">{t('camera.role_none')}</option>
              <option value="overview">{t('camera.role_overview')}</option>
              <option value="microscope">{t('camera.role_microscope')}</option>
            </select>
            {#if frozen(d.id)}<img src={frozen(d.id).url} alt={t('camera.frozen_alt', { name: d.label })} class="frozen" />
            {:else if camera.live.includes(d.id)}<button type="button" class="thumb" title={t('camera.show')} aria-label={t('camera.show_named', { name: d.label })} aria-pressed={d.id === cur} onclick={() => showCamera(d.id)}><video use:preview={d.id} class:enhanced={camera.enhance.includes(d.id)} autoplay muted playsinline></video></button>{/if}
            {#if camera.live.includes(d.id)}
              <label class="small" title={t('camera.enhance_hint')}><input type="checkbox" checked={camera.enhance.includes(d.id)} onchange={(e) => setEnhance(d.id, e.currentTarget.checked)} /> {t('camera.enhance')}</label>
            {/if}
          </li>
        {/each}
      </ul>
    {:else}
      <span><button type="button" class="btn small" onclick={askPermission}>{t('camera.ask')}</button>{#if camera.named && camera.devices.length === 0} <span class="hint">{t('camera.none')}</span>{/if}</span>
    {/if}
    <span class="hint">{camera.error || t('camera.hint')}</span>
    {#if camera.named && camera.devices.length}
      <div class="roles" role="group" aria-label={t('camera.role')}>
        {#each ROLES as r, i (r)}
          {@const id = roleDevice(r)}
          <button type="button" class="btn small" class:primary={id && id === cur} disabled={!id || switching} aria-pressed={!!id && id === cur}
            title={id ? t('camera.role_key', { key: i + 1 }) : t('camera.role_unset')} onclick={() => role(r)}>
            <span class="key">{i + 1}</span> {t(`camera.role_${r}`)}
          </button>
        {/each}
      </div>
    {/if}
    {#if cur}
      <div class="stage">
        {#if frozen(cur)}<img src={frozen(cur).url} alt={t('camera.frozen_alt', { name: '' })} class="frozen" />
        {:else}<video use:preview={cur} class:enhanced={camera.enhance.includes(cur)} autoplay muted playsinline></video>{/if}
        {#if scan.busy}<span class="reading" aria-hidden="true"></span>{/if}
      </div>
      <div class="scanbar">
        <label class="check"><input type="checkbox" checked={scan.on} onchange={(e) => setContinuous(e.currentTarget.checked)} /> {t('scan.continuous')}</label>
        <button type="button" class="btn small" disabled={scan.busy} onclick={() => readNow(true)} title={t('scan.now_key')}>{t('scan.now')}</button>
        <span class="hint" role="status">{scan.error || (scan.busy ? t(scan.full ? 'scan.reading_full' : 'scan.reading') : scan.on && scan.paused ? t('scan.paused') : scan.empty ? t('scan.empty') : t('scan.hint'))}</span>
      </div>
      <ScanPanel onleave={() => (open = false)} />
    {/if}
    {#if camera.live.length}
      <div class="snap">
        {#if held.pics.length && !held.auto}
          <button type="button" class="btn small" onclick={releasePictures}>{t('camera.snap_discard')}</button>
          <span class="hint copper">{t('camera.snap_held', { time: new Date(held.at).toLocaleTimeString() })}</span>
        {:else}
          <button type="button" class="btn small" disabled={snapping} onclick={snapshot}>{t('camera.snap')}</button>
          <span class="hint">{snapError || (held.pics.length ? t('camera.snap_question') : t('camera.snap_hint'))}</span>
        {/if}
      </div>
      {@render chatlog()}
      <div class="ask">
        <input type="text" bind:value={question} placeholder={t('camera.ask_ai_default')} maxlength="200" onkeydown={(e) => e.key === 'Enter' && !e.isComposing && ask()} />
        <button type="button" class="btn" disabled={!canAsk} onclick={ask}>{t('camera.ask_ai')}</button>
      </div>
      <span class="hint" class:copper={askState.state === 'taken'} role="status">{askHint}</span>
    {:else if chat.entries.length}
      {@render chatlog()}
    {/if}
  {/if}
  </div>
  <div class="chatcol"><AiChat onsetup={() => (open = false)} /></div>
  </div>
  </div>
{/if}
</Modal>

<style>
  /* the window takes its full height (unless resized by the user or zoomed), its body does not
     scroll: the camera column and the chat log scroll on their own */
  :global(dialog.win:has(.camwin):not(.zoomed):not(.sized)) { height: 90dvh; }
  :global(dialog.win:has(.camwin) > .body) { display: flex; flex-direction: column; overflow: hidden; }
  :global(dialog.win:has(.camwin) > .body > .form) { display: flex; flex-direction: column; flex: 1; min-height: 0; }
  /* the layout follows the width of the window (it can be resized), not of the viewport */
  .camwrap { container-type: inline-size; flex: 1; min-height: 0; display: flex; flex-direction: column; }
  .camwin { flex: 1; min-height: 0; display: grid; grid-template-columns: minmax(0, 1.4fr) minmax(0, 1fr); gap: var(--s4); }
  .camcol { min-height: 0; overflow: auto; display: grid; gap: var(--s3); align-content: start; padding-right: var(--s1); }
  /* overflow: fallback for a very low window, the log itself scrolls first */
  .chatcol { min-height: 0; overflow: auto; display: flex; flex-direction: column; border-left: 1px solid var(--line); padding-left: var(--s4); }
  @container (max-width: 860px) {
    .camwin { grid-template-columns: minmax(0, 1fr); grid-template-rows: minmax(0, auto) minmax(12rem, 1fr); gap: var(--s3); }
    .chatcol { border-left: 0; padding-left: 0; border-top: 1px solid var(--line); padding-top: var(--s3); }
  }
  .cams { list-style: none; margin: 0; padding: 0; display: flex; flex-wrap: wrap; gap: var(--s3); }
  .cams li { display: flex; flex-direction: column; gap: 0.35rem; }
  .ask { display: flex; gap: var(--s2); }
  .camchat { display: grid; gap: var(--s1); }
  .chathead { display: flex; justify-content: space-between; align-items: center; gap: var(--s2); }
  .log { list-style: none; margin: 0; padding: var(--s2); display: flex; flex-direction: column; gap: var(--s2); max-height: 18rem; overflow: auto; border: 1px solid var(--line); border-radius: 6px; }
  .log li { display: flex; flex-direction: column; gap: 2px; max-width: 85%; padding: 0.35rem 0.6rem; border-radius: 8px; }
  .log li.question { align-self: flex-end; background: color-mix(in srgb, var(--copper-2) 14%, transparent); }
  .log li.answer { align-self: flex-start; background: color-mix(in srgb, var(--line) 45%, transparent); }
  .log li.none { max-width: none; }
  .log .meta, .log .reply, .log .state { font-size: 0.78em; opacity: 0.75; }
  .log .text { white-space: pre-wrap; overflow-wrap: anywhere; }
  .snap { display: flex; gap: var(--s2); align-items: center; }
  .ask input { flex: 1; }
  .copper { color: var(--copper-2); }
  .cams video, .cams img { width: 160px; aspect-ratio: 4 / 3; object-fit: cover; border-radius: 4px; background: #000; display: block; }
  .cams video.enhanced, .stage video.enhanced { filter: url(#elager-enhance); }
  .cams li.cur video { outline: 2px solid var(--teal, var(--copper-2)); outline-offset: 1px; }
  .thumb { padding: 0; border: 0; background: none; cursor: pointer; }
  .role { font-size: 0.85em; }
  .roles { display: flex; gap: var(--s2); }
  .key { font-family: var(--mono); font-size: 0.8em; opacity: 0.7; border: 1px solid currentColor; border-radius: 3px; padding: 0 0.25em; }
  .stage { position: relative; }
  .stage video, .stage img { width: 100%; max-height: 52vh; object-fit: contain; border-radius: 4px; background: #000; display: block; }
  .stage img.frozen { outline: 2px solid var(--copper-2); outline-offset: 1px; }
  .reading { position: absolute; top: 8px; right: 8px; width: 12px; height: 12px; border-radius: 50%; background: var(--copper-2); }
  .scanbar { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .cams label.small { font-size: 0.85em; }
  /* a frozen picture is not live: copper frame */
  .cams img.frozen { outline: 2px solid var(--copper-2); outline-offset: 1px; }
</style>
