<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // AI chat in the camera window (right column): "KI fragen" asks the server and model chosen
  // here (all [KI <name>] servers, Claude included; remembered in this browser) with the
  // pictures of the running cameras. The model reads the inventory, searches the web, asks
  // back and proposes store-in cards; the user edits a card and runs it ("Einlagern").
  import { onMount, tick, untrack } from 'svelte';
  import { t } from '../lib/i18n.svelte.js';
  import { chat, loadEndpoints, resetChat, send, readPrint, saveChoice, currentEndpoint, currentModel, currentVision, noteStored, noteTransferred, restoreChat, openConversation, persist, identity, checkOwner } from '../lib/aichat.svelte.js';
  import { choiceGroups, choiceLabel, choiceValue, parseChoice } from '../lib/aichoice.js';
  import { camera, takePictures, heldPictures, held, currentIndex } from '../lib/camera.svelte.js';
  import StoreInCard from './StoreInCard.svelte';
  import TransferCard from './TransferCard.svelte';
  import { createHistory, historyKey } from '../lib/inputhistory.js';
  import { loginName } from '../lib/auth.svelte.js';
  import { session } from '../lib/session.svelte.js';

  // onsetup: the link to the settings was followed (the camera window may close)
  let { onsetup } = $props();
  let text = $state('');
  let withPics = $state(true);
  let error = $state('');
  let log = $state();
  let input = $state();
  // questions sent before (Up/Down like a shell), kept in this browser per user
  // (a login reloads the page, so the user is fixed for the life of this component)
  const history = createHistory(historyKey('elager.aichat.history', loginName() || session.user));

  // a text handed over (code reading: "ask the AI") lands in the input, the user sends it
  let draftSeen = chat.draftN;
  $effect(() => {
    if (chat.draftN !== draftSeen) {
      draftSeen = chat.draftN;
      text = chat.draft.slice(0, 1000);
      // the handed-over text is the new draft, not an entry being browsed
      history.reset();
      tick().then(() => { input?.focus(); input?.scrollIntoView({ block: 'nearest' }); });
    }
  });

  // read again on every opening: a [KI] section added meanwhile shows up; the conversation
  // kept on the server comes back on the first opening in this tab (after F5, another PC)
  onMount(() => { loadEndpoints(); restoreChat(); });
  // another login or token typed into the settings (no reload): the chat of the one before
  // goes and the new owner's conversation comes
  $effect(() => {
    identity();
    untrack(() => { if (checkOwner()) restoreChat(); });
  });
  // older conversations of this user (newest first), the shown one marked
  const older = $derived(chat.conversations.filter((c) => c.messages > 0 || c.id === chat.conversationId));
  const when = (s) => (s ? new Date(s * 1000).toLocaleString(undefined, { dateStyle: 'short', timeStyle: 'short' }) : '');
  const canPics = $derived(camera.live.length > 0);
  // server and model of this chat (chosen here for the session, remembered in this browser)
  const ep = $derived(chat.endpoints.length ? currentEndpoint() : null);
  const vision = $derived(chat.endpoints.length ? currentVision() : null);
  // what happens to the picture when the model cannot read images
  const picHint = $derived.by(() => {
    if (vision !== false || !ep) return '';
    if (ep.image_model && ep.image_model !== currentModel()) return t('aichat.pics_image_model', { model: ep.image_model });
    if (ep.ocr_model) return t('aichat.pics_ocr', { model: ep.ocr_model });
    return t('aichat.pics_codes');
  });
  // one selector for server and model (grouped by server)
  const groups = $derived(choiceGroups(chat.endpoints));
  const chosen = $derived(ep ? choiceValue(ep.name, currentModel()) : '');
  const chosenLabel = $derived(choiceLabel(chat.endpoints, chat.endpoint, chat.model));
  function choose(v) {
    const c = parseChoice(v);
    const e = chat.endpoints.find((x) => x.name === c.endpoint);
    chat.endpoint = c.endpoint;
    chat.model = c.model === e?.model ? '' : c.model;
    saveChoice();
  }

  // the log follows new messages
  $effect(() => {
    chat.messages.length;
    chat.busy;
    tick().then(() => { if (log) log.scrollTop = log.scrollHeight; });
  });

  // the picture of the camera shown big in the window; a snapshot held by the user wins
  // over live pictures (one held automatically for an earlier question to the external AI is not meant)
  async function pictures() {
    const i = currentIndex();
    const kept = held.auto ? null : await heldPictures(i, 1280);
    return (kept?.pics ?? (await takePictures(i, 1280))).map((p) => p.blob);
  }

  // a picture is being taken (before the chat is busy): both buttons wait
  let grabbing = $state(false);
  async function grab() {
    grabbing = true;
    try { return await pictures(); } finally { grabbing = false; }
  }

  async function submit(e) {
    e?.preventDefault();
    const q = text.trim();
    if (chat.busy || grabbing || (!q && !(withPics && canPics))) return;
    error = '';
    let blobs = [];
    if (withPics && canPics) {
      try { blobs = await grab(); } catch (err) { error = err.message; return; }
    }
    history.push(q);
    text = '';
    await send(q || t('camera.ask_ai_default'), blobs);
  }

  // OCR button: the server's OCR model reads the print, the text goes to the chat as a question
  // (with what the user typed); the picture itself does not go to the chat model
  const canOcr = $derived(canPics && !!ep?.ocr_model);
  async function ocr() {
    if (chat.busy || grabbing || !canOcr) return;
    error = '';
    try {
      const [blob] = await grab();
      if (!blob) throw new Error(t('aichat.ocr_no_picture'));
      const q = text.trim();
      history.push(q);
      // null: the chat got busy meanwhile, nothing done
      if ((await readPrint(blob, q, () => { text = ''; })) === false) error = t('aichat.ocr_empty');
    } catch (err) { error = err.message; }
  }

  // the model writes a little Markdown: bold only, the rest stays text (escaped first)
  const esc = (x) => String(x ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
  const fmt = (x) => esc(x).replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>').replace(/`([^`\n]+)`/g, '<code>$1</code>');

  // Tab in the empty input fills in the usual start ("Neues Bauteil "); with text Tab moves on
  const suggestion = $derived(t('parts.new'));
  const placeholder = $derived(`${t('aichat.placeholder')} · ${t('aichat.tab_suggest', { text: suggestion })}`);
  // Up/Down in the input: earlier questions; typing ends browsing
  function onkey(e) {
    // 229: IME still composing (Safari reports isComposing late); readonly while the chat is busy
    if (e.isComposing || e.keyCode === 229 || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || chat.busy) return;
    if (e.key === 'Tab') {
      if (text !== '') return;
      e.preventDefault();
      text = `${suggestion} `;
      history.reset();
      tick().then(() => input?.setSelectionRange(text.length, text.length));
      return;
    }
    if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return;
    const next = e.key === 'ArrowUp' ? history.up(text) : history.down();
    if (next == null) return;
    e.preventDefault();
    text = next;
    tick().then(() => input?.setSelectionRange(text.length, text.length));
  }

</script>

{#if chat.loaded && chat.endpoints.length}
  <section class="aichat" aria-label={t('aichat.title')}>
    <div class="head">
      <strong>{t('aichat.title')}</strong>
      <label class="choice small">{t('aichat.choice')}
        <select value={chosen} onchange={(e) => choose(e.currentTarget.value)} aria-label={t('aichat.choice')} title={t('aichat.choice_hint', { choice: chosenLabel })} disabled={chat.busy}>
          {#each groups as g (g.name)}
            <optgroup label={g.typ === 'anthropic' ? `${g.name} (Claude)` : g.name}>
              {#each g.options as o (o.value)}<option value={o.value}>{o.label}{o.isDefault ? ` – ${t('aichat.model_default')}` : ''}</option>{/each}
            </optgroup>
          {/each}
        </select>
      </label>
      {#if older.length > 1 || (older.length === 1 && older[0].id !== chat.conversationId)}
        <select class="history small" value={chat.conversationId ?? ''} onchange={(e) => { const v = Number(e.currentTarget.value); if (v) openConversation(v); }} aria-label={t('aichat.history')} title={t('aichat.history')} disabled={chat.busy}>
          {#if chat.conversationId == null}<option value="">{t('aichat.history')} …</option>{/if}
          {#each older as c (c.id)}<option value={c.id}>{c.title || t('aichat.untitled')} · {when(c.updated)}</option>{/each}
        </select>
      {/if}
      {#if chat.messages.length}<button type="button" class="btn small quiet" disabled={chat.busy} onclick={resetChat}>{t('aichat.reset')}</button>{/if}
    </div>
    {#if chat.historyError}<p class="muted tiny" role="status">{t('aichat.history_error', { error: chat.historyError })}</p>{/if}
    {#if chat.messages.length || chat.busy}
      <div class="log" bind:this={log} aria-live="polite">
        {#each chat.messages as m, i (i)}
          <div class="msg {m.role}" class:err={m.error} class:question={m.question} class:note={m.note}>
            {#if m.pics?.length}<div class="pics">{#each m.pics as u}<img src={u} alt={t('aichat.picture')} />{/each}</div>
            {:else if m.pictures}<span class="muted tiny">{t('aichat.pictures_not_kept', { n: m.pictures })}</span>{/if}
            {#if m.notice}<div class="notice small" role="note">{m.notice}</div>{/if}
            <div class="text">{@html fmt(m.content)}</div>
            {#if m.steps?.length}
              <details class="steps"><summary>{t('aichat.steps', { n: m.steps.length })}</summary>
                <ul>{#each m.steps as s}<li><span class="mono">{s.tool}</span> <span class="muted">{s.args}</span></li>{/each}</ul>
              </details>
            {/if}
            {#each m.cards ?? [] as c, k (k)}
              {#if c.kind === 'transfer'}
                <TransferCard bind:view={m.cards[k]} disabled={chat.busy} ondone={noteTransferred} onstate={persist} />
              {:else}
                <StoreInCard bind:view={m.cards[k]} disabled={chat.busy} ondone={noteStored} onstate={persist} />
              {/if}
            {/each}
            {#if m.role === 'assistant' && m.model && !m.error}<span class="muted tiny">{m.endpoint ? `${m.endpoint} · ` : ''}{m.model}</span>{/if}
          </div>
        {/each}
        {#if chat.busy}<div class="msg assistant muted">{chat.reading ? t('aichat.ocr_reading') : t('aichat.thinking')}</div>{/if}
      </div>
    {:else}
      <p class="muted small">{t('aichat.intro')}</p>
    {/if}
    <form class="ask" onsubmit={submit}>
      <input type="text" bind:this={input} bind:value={text} maxlength="1000" onkeydown={onkey} oninput={() => history.reset()} {placeholder} aria-label={t('aichat.placeholder')} readonly={chat.busy} aria-busy={chat.busy} />
      <button type="submit" class="btn primary" disabled={chat.busy || grabbing || (!text.trim() && !(withPics && canPics))} title={t('aichat.choice_hint', { choice: chosenLabel })}>{t('camera.ask_ai')}</button>
      {#if canOcr}<button type="button" class="btn" disabled={chat.busy || grabbing} aria-busy={chat.reading} title={t('aichat.ocr_hint', { model: ep.ocr_model })} onclick={ocr}>{t('aichat.ocr')}</button>{/if}
    </form>
    {#if canPics}
      <label class="check small" title={picHint}><input type="checkbox" bind:checked={withPics} /> {t('aichat.with_pictures')}</label>
      {#if picHint && withPics}<p class="muted small pichint">{picHint}</p>{/if}
    {/if}
    <p class="muted tiny" role="status">{t('aichat.asks', { choice: chosenLabel })}</p>
    {#if error}<p class="err small" role="alert">{error}</p>{/if}
  </section>
{:else if chat.loaded}
  <!-- no AI server set up yet: say where to do it instead of hiding the chat -->
  <section class="aichat" aria-label={t('aichat.title')}>
    <div class="head"><strong>{t('aichat.title')}</strong></div>
    {#if chat.loadError}
      <p class="err small" role="alert">{t('aichat.load_error', { error: chat.loadError })}</p>
      <div><button type="button" class="btn small" onclick={loadEndpoints}>{t('aichat.retry')}</button></div>
    {:else}
      <p class="muted small">{t('aichat.not_configured')}</p>
    {/if}
    <div><a class="btn small" href="#/settings?tab=ai&part=chat" onclick={() => onsetup?.()}>{t('aichat.setup')}</a></div>
  </section>
{/if}

<style>
  /* fills the chat column of the camera window: only the log scrolls, the input stays at the bottom */
  .aichat { display: flex; flex-direction: column; gap: var(--s2); flex: 1; min-height: 0; }
  .head { display: flex; gap: var(--s2); align-items: center; flex-wrap: wrap; }
  .choice { display: flex; gap: 0.3rem; align-items: center; min-width: 0; flex: 1 1 12rem; }
  .choice select { min-width: 0; flex: 1; }
  .head .btn { margin-left: auto; }
  .history { max-width: 14rem; min-width: 0; }
  .log { display: grid; gap: var(--s2); align-content: start; flex: 1 1 auto; min-height: 2.5rem; overflow: auto; padding: var(--s2); border: 1px solid var(--line); border-radius: var(--r-m); background: #fff; }
  .msg { display: grid; gap: 0.3rem; padding: var(--s2) var(--s3); border-radius: var(--r-m); max-width: 92%; }
  .msg.user { justify-self: end; background: var(--copper-tint); }
  .msg.assistant { justify-self: start; background: var(--paper-2, #f3f4f2); }
  .msg.question { outline: 2px solid var(--copper-2); }
  .msg.err { color: var(--red); }
  .msg.note { justify-self: center; background: none; border: 1px dashed var(--line); font-size: 0.9em; }
  .tiny { font-size: 0.75em; margin: 0; }
  .text { white-space: pre-wrap; overflow-wrap: anywhere; }
  .pics { display: flex; gap: 0.3rem; }
  .pics img { width: 96px; aspect-ratio: 4 / 3; object-fit: cover; border-radius: 3px; }
  .steps { font-size: 0.8em; }
  .steps ul { margin: 0.2rem 0 0; padding-left: 1.1rem; }
  form.ask { display: flex; gap: var(--s2); margin-top: auto; }
  form.ask input { flex: 1; }
  form.ask input[readonly] { color: var(--ink-3); }
  .err { color: var(--red); }
  .notice { white-space: pre-wrap; overflow-wrap: anywhere; color: #6d4c06; border-left: 3px solid var(--copper-2); padding-left: var(--s2); }
  .pichint { margin: 0; }
</style>
