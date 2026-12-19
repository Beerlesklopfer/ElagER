<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  import { t } from '../lib/i18n.svelte.js';
  import { session, saveSession } from '../lib/session.svelte.js';
  import { app } from '../lib/app.svelte.js';
  import { toast, fail } from '../lib/toast.svelte.js';
  import { copyText } from '../lib/clipboard.js';
  import { shellQuote } from '../lib/shell.js';

  // embedded: shown inside the settings (tab "KI"), without its own page frame
  let { embedded = false } = $props();

  let tools = $state([]);
  const url = `${location.origin}/mcp`;

  // tools/list straight from the MCP endpoint – shows exactly what an AI sees.
  $effect(() => {
    const headers = { 'Content-Type': 'application/json', Accept: 'application/json, text/event-stream' };
    if (session.token) headers.Authorization = `Bearer ${session.token}`;
    fetch('/mcp', { method: 'POST', headers, body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/list' }) })
      .then((r) => r.json())
      .then((r) => (tools = r.result?.tools ?? []))
      .catch(() => (tools = []));
  });

  // Path to EleLa.ini: local setting first, then the file the server runs with.
  const ini = $derived(session.ini.trim() || app.info?.ini_path || '/path/to/EleLa.ini');
  // Program path: local setting first (the browser may run on another machine), then the server's.
  // Default: the installed program (/usr/bin, see deploy.sh); a build directory
  // (target/…) is only used if the server really runs from /usr or on Windows.
  const installed = (p) => !p || /^\/usr\//.test(p) || /^[A-Za-z]:\\/.test(p) ? p : '/usr/bin/elager';
  const exe = $derived(session.exe.trim() || installed(app.info?.exe_path) || 'elager');
  const iniKnown = $derived(Boolean(session.ini.trim() || app.info?.ini_path));
  // Not a loopback ElagER without proxy (network, behind nginx, or /api/info
  // refused without a token): MCP over HTTP needs the token, and stdio only
  // works on the machine ElagER runs on, under the same user (IPC).
  const foreign = $derived(!app.info?.local);
  // Project scope goes into .mcp.json in the repository: never put the token there,
  // Claude Code expands ${ELAGER_TOKEN} from the environment instead.
  const scopes = ['local', 'user', 'project'];
  // Double quotes work in cmd, PowerShell and bash; only a token with " $ ` needs POSIX quoting.
  const headerArg = (v) => (/["$`]/.test(v) ? shellQuote(v) : `"${v}"`);
  // Only .mcp.json (project) expands ${ELAGER_TOKEN}; for local/user scope without
  // a token in this browser a visible placeholder to replace, never one stored literally.
  const authHeader = $derived(!session.token && !foreign ? ''
    : session.scope === 'project' ? ` --header 'Authorization: Bearer \${ELAGER_TOKEN}'`
    : !session.token ? ` --header "Authorization: Bearer <TOKEN>"`
    : ` --header ${headerArg(`Authorization: Bearer ${session.token}`)}`);
  // For the shared .mcp.json: the file content itself, independent of any shell.
  const mcpJson = $derived(JSON.stringify({ mcpServers: { elager: {
    type: 'http', url,
    ...(session.token || foreign ? { headers: { Authorization: 'Bearer ${ELAGER_TOKEN}' } } : {}),
  } } }, null, 2));
  const claudeCode = $derived(`claude mcp add --transport http --scope ${session.scope} elager ${url}${authHeader}`);
  const desktop = $derived(JSON.stringify({ mcpServers: { elager: { command: exe, args: ['--mcp', '--ini', ini] } } }, null, 2));
  const claudeStdio = $derived(`claude mcp add --scope ${session.scope} elager -- ${shellQuote(exe)} --mcp --ini ${shellQuote(ini)}`);
  function setScope(s) { session.scope = s; saveSession(); }

  async function copy(text) {
    try { await copyText(text); toast(t('ai.copied')); } catch { fail(new Error(t('common.copy_failed'))); }
  }
  const readonly = $derived(app.info?.ai_readonly || app.info?.readonly);
</script>

<div class="page" class:embedded>
  {#if !embedded}<h1>{t('ai.title')}</h1>{/if}
  <p class="intro">{t('ai.intro')}</p>
  <p class="state" class:ro={readonly}>{readonly ? t('ai.readonly_on') : t('ai.readonly_off')}</p>

  <section class="panel">
    <h2>{t('ai.scope')}</h2>
    <div class="seg" role="radiogroup" aria-label={t('ai.scope')}>
      {#each scopes as s}
        <button role="radio" aria-checked={session.scope === s} class:on={session.scope === s} onclick={() => setScope(s)}>{t(`ai.scope.${s}`)}</button>
      {/each}
    </div>
    <p class="muted small">{t(`ai.scope.${session.scope}_hint`)}</p>
    {#if foreign && !session.token}<p class="small warnline">{t('ai.token_missing')} <a href="#/settings">{t('nav.settings')}</a></p>{/if}
    {#if session.scope === 'project' && (session.token || foreign)}<p class="small warnline">{t('ai.scope.project_token')}</p>{/if}
    {#if session.scope === 'project'}
      <p class="muted small">{t('ai.scope.project_json')}</p>
      <div class="code"><pre>{mcpJson}</pre><button class="btn small" onclick={() => copy(mcpJson)}>{t('ai.copy')}</button></div>
    {/if}
  </section>

  <section class="panel">
    <h2>{t('ai.http')}</h2>
    <div class="code"><code>{url}</code><button class="btn small" onclick={() => copy(url)}>{t('ai.copy')}</button></div>
    <p class="muted small">Claude Code</p>
    <div class="code"><code>{claudeCode}</code><button class="btn small" onclick={() => copy(claudeCode)}>{t('ai.copy')}</button></div>
  </section>

  <section class="panel">
    <h2>{t('ai.stdio')}</h2>
    {#if foreign}<p class="muted small">{t('ai.stdio_same_machine')}</p>{/if}
    {#if !iniKnown}<p class="small warnline">{t('ai.ini_missing')} <a href="#/settings">{t('nav.settings')}</a></p>{/if}
    <p class="muted small">Claude Code</p>
    <div class="code"><code>{claudeStdio}</code><button class="btn small" onclick={() => copy(claudeStdio)}>{t('ai.copy')}</button></div>
    <p class="muted small">Claude Desktop (claude_desktop_config.json)</p>
    <div class="code"><pre>{desktop}</pre><button class="btn small" onclick={() => copy(desktop)}>{t('ai.copy')}</button></div>
  </section>

  <section class="panel">
    <h2>{t('ai.tools')} <span class="muted small">{tools.length}</span></h2>
    <table class="data">
      <tbody>
        {#each tools as tl (tl.name)}
          <tr>
            <td class="mono name">{tl.name}</td>
            <td>{#if tl.annotations?.readOnlyHint}<span class="chip ok">{t('ai.reads')}</span>{:else}<span class="chip copper">{t('ai.writes')}</span>{/if}</td>
            <td class="muted">{tl.description}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </section>
</div>

<style>
  .page { padding: var(--s5); display: grid; gap: var(--s4); max-width: 1100px; align-content: start; }
  .page.embedded { padding: 0; }
  .intro { max-width: 75ch; color: var(--ink-2); }
  .state { padding: var(--s2) var(--s3); border-left: 4px solid var(--green); background: var(--green-tint); border-radius: var(--r-s); }
  .state.ro { border-color: var(--amber); background: var(--amber-tint); }
  section { padding: var(--s4); display: grid; gap: var(--s3); overflow: auto; }
  .code { display: flex; gap: var(--s3); align-items: flex-start; background: var(--ink); color: #e9efec; border-radius: var(--r-s); padding: var(--s3); }
  .code code, .code pre { flex: 1; margin: 0; font-family: var(--mono); font-size: 0.85rem; white-space: pre-wrap; word-break: break-all; }
  .code .btn { color: var(--ink); flex: none; }
  .warnline { padding: var(--s2) var(--s3); background: var(--amber-tint); border-left: 4px solid var(--amber); border-radius: var(--r-s); }
  .name { white-space: nowrap; font-weight: 700; }
  .seg { display: inline-flex; border: 1px solid var(--line-2); border-radius: var(--r-s); overflow: hidden; justify-self: start; flex-wrap: wrap; }
  .seg button { border: 0; background: var(--silk); padding: 6px 12px; cursor: pointer; color: var(--ink-2); }
  .seg button + button { border-left: 1px solid var(--line-2); }
  .seg button.on { background: var(--mask); color: #fff; }
</style>
