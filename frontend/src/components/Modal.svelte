<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Dialog window for forms and questions: a Window (title bar, traffic lights, draggable)
  // that starts in its first text field.
  import Window from './Window.svelte';
  let { title, open = $bindable(false), width = 480, passive = false, name = '', fill = false, children, actions } = $props();

  // start in the first text field instead of on the close button; an [autofocus] field wins.
  // Never a checkbox or file input (Space/Enter would toggle or open them), and not on
  // touch screens, where focusing pops up the keyboard.
  function focusFirst(dlg) {
    if (matchMedia('(pointer: coarse)').matches) return;
    const text = ':is(input:not([type]), input[type=text], input[type=search], input[type=number], input[type=email], input[type=url], input[type=tel], textarea, select):not([disabled])';
    (dlg.querySelector('.body [autofocus]') ?? dlg.querySelector(`.body ${text}`))?.focus();
  }
</script>

<Window bind:open {title} {width} {passive} {name} onshow={focusFirst} {actions}>
  <div class="form" class:fill>{@render children?.()}</div>
</Window>

<style>
  .form { display: grid; gap: var(--s3); }
  /* fill: the first child (a form) takes the room of a window made taller by the user */
  .form.fill { min-height: 100%; grid-template-rows: minmax(min-content, 1fr); grid-auto-rows: auto; }
</style>
