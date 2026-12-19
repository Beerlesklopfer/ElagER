<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Shows the questions of lib/confirm.svelte.js (ask, askText) in an app window.
  // Esc and × cancel; a destructive question starts on Cancel, others on the action,
  // a text question in its field.
  import Window from './Window.svelte';
  import { untrack } from 'svelte';
  import { question, settle, cancelUnlessLeave } from '../lib/confirm.svelte.js';
  import { route } from '../lib/router.svelte.js';

  const q = $derived(question.current);
  let open = $state(false);
  let text = $state('');
  // a new question: (re)open the window with it
  $effect(() => {
    if (q) { text = q.kind === 'text' ? (q.value ?? '') : ''; open = true; } else open = false;
  });
  // another page or part: a question about the old one no longer applies
  $effect(() => { route.view; route.id; untrack(cancelUnlessLeave); });
  function focus(dlg) {
    const el = q?.kind === 'text' ? dlg.querySelector('.ask-input') : dlg.querySelector(q?.danger ? '.ask-cancel' : '.ask-ok');
    el?.focus();
    if (q?.kind === 'text') el?.select();
  }
  const cancel = () => settle(q?.kind === 'text' ? null : false);
  function confirm() {
    if (q?.kind === 'text') { const v = text.trim(); if (!v) return; settle(v); } else settle(true);
  }
</script>

{#if q}
  {#key q}
    <Window bind:open title={q.title} width={440} remember={false} onclose={cancel} onshow={focus}>
      {#if q.kind === 'text'}
        <form class="ask" id="ask-form" onsubmit={(e) => { e.preventDefault(); confirm(); }}>
          {#if q.text}<p>{q.text}</p>{/if}
          <label class="field">
            <span>{q.label}</span>
            <input class="ask-input" type="text" bind:value={text} />
          </label>
        </form>
      {:else}
        <p class="ask">{q.text}</p>
      {/if}
      {#snippet actions()}
        <button class="btn ask-cancel" type="button" onclick={cancel}>{q.cancel}</button>
        {#if q.kind === 'text'}
          <button class="btn primary ask-ok" type="submit" form="ask-form" disabled={!text.trim()}>{q.ok}</button>
        {:else}
          <button class="btn ask-ok" class:danger={q.danger} class:primary={!q.danger} type="button" onclick={confirm}>{q.ok}</button>
        {/if}
      {/snippet}
    </Window>
  {/key}
{/if}

<style>
  .ask { margin: 0; white-space: pre-line; }
  form.ask { display: grid; gap: var(--s3); }
  form.ask p { margin: 0; }
  .field { display: grid; gap: var(--s1); }
</style>
