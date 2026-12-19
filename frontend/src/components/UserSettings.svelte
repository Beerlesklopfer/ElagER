<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Users of the login (elager_benutzer) and their roles (elager_rolle, a set
  // of rights each). Needs the right "benutzer" (or this computer / the token);
  // the server checks every change and refuses one that would leave nobody who
  // may manage users. Passwords are only ever sent, never shown.
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { askDelete } from '../lib/confirm.svelte.js';
  import { fail, toast } from '../lib/toast.svelte.js';
  import { RIGHTS, loadMe } from '../lib/auth.svelte.js';
  import Modal from './Modal.svelte';

  const uid = $props.id();
  let users = $state([]);
  let roles = $state([]);
  let error = $state('');
  let loaded = $state(false);

  async function load() {
    error = '';
    try {
      [users, roles] = await Promise.all([api.get('/users'), api.get('/roles')]);
    } catch (e) {
      error = e.message;
    }
    loaded = true;
  }
  $effect(() => { load(); });

  // ---- users
  let userOpen = $state(false);
  let nu = $state({ name: '', password: '', rolle_id: null, info: '' });
  function newUser() {
    nu = { name: '', password: '', rolle_id: roles.find((r) => r.name === 'lesen')?.id ?? roles[0]?.id ?? null, info: '' };
    userOpen = true;
  }
  async function saveUser(e) {
    e?.preventDefault();
    try {
      await api.post('/users', { ...nu, info: nu.info || null });
      userOpen = false;
      toast(t('users.created', { name: nu.name }));
      await load();
    } catch (err) { fail(err); }
  }
  async function patchUser(u, patch) {
    try {
      const saved = await api.put(`/users/${u.id}`, patch);
      Object.assign(u, saved);
      // the own role may have changed
      loadMe();
      await load();
    } catch (err) {
      fail(err);
      await load();
    }
  }
  // new password set by an admin (the user's open sessions end)
  let pwOpen = $state(false);
  let pwUser = $state(null);
  let pw = $state('');
  function resetPassword(u) {
    pwUser = u;
    pw = '';
    pwOpen = true;
  }
  async function savePassword(e) {
    e?.preventDefault();
    try {
      await api.post(`/users/${pwUser.id}/password`, { password: pw });
      pwOpen = false;
      toast(t('users.password_set', { name: pwUser.name }));
    } catch (err) { fail(err); }
    pw = '';
  }

  // contact data (v45): the clerk of the documents the user finalizes
  let contactOpen = $state(false);
  let cUser = $state(null);
  let c = $state({ anzeigename: '', funktion: '', telefon: '', email: '' });
  function editContact(u) {
    cUser = u;
    c = { anzeigename: u.anzeigename ?? '', funktion: u.funktion ?? '', telefon: u.telefon ?? '', email: u.email ?? '' };
    contactOpen = true;
  }
  async function saveContact(e) {
    e?.preventDefault();
    try {
      await api.put(`/users/${cUser.id}`, c);
      contactOpen = false;
      toast(t('common.saved'));
      await load();
    } catch (err) { fail(err); }
  }
  // the server has the contact columns (v45)
  const hasContact = $derived(users.some((u) => 'anzeigename' in u));

  // ---- roles
  let roleOpen = $state(false);
  let role = $state({ id: null, name: '', rechte: [], info: '' });
  function editRole(r) {
    role = r ? { id: r.id, name: r.name, rechte: [...r.rechte], info: r.info ?? '' } : { id: null, name: '', rechte: [], info: '' };
    roleOpen = true;
  }
  function toggleRight(k) {
    role.rechte = role.rechte.includes(k) ? role.rechte.filter((x) => x !== k) : [...role.rechte, k];
  }
  async function saveRole(e) {
    e?.preventDefault();
    const body = { name: role.name, rechte: role.rechte, info: role.info || null };
    try {
      if (role.id) await api.put(`/roles/${role.id}`, body);
      else await api.post('/roles', body);
      roleOpen = false;
      loadMe();
      await load();
    } catch (err) { fail(err); }
  }
  async function deleteRole(r) {
    if (!(await askDelete(r.name))) return;
    try {
      await api.del(`/roles/${r.id}`);
      await load();
    } catch (err) { fail(err); }
  }
</script>

{#if error}
  <p class="empty">{error}</p>
{:else if !loaded}
  <p class="empty">{t('common.loading')}</p>
{:else}
  <section class="panel">
    <header class="head">
      <h2>{t('users.title')}</h2>
      <button class="btn" onclick={newUser} disabled={!roles.length}>{t('users.new')}</button>
    </header>
    <p class="hint">{t('users.hint')}</p>
    {#if users.length}
      <table class="data">
        <thead><tr><th>{t('auth.name')}</th>{#if hasContact}<th>{t('profile.display_name')}</th>{/if}<th>{t('users.role')}</th><th>{t('users.active')}</th><th>{t('users.last_login')}</th><th>{t('users.info')}</th><th></th></tr></thead>
        <tbody>
          {#each users as u (u.id)}
            <tr class:off={!u.aktiv}>
              <td>{u.name}</td>
              {#if hasContact}<td>{#if u.anzeigename}{u.anzeigename}{#if u.funktion}<div class="hint">{u.funktion}</div>{/if}{:else}<span class="muted">–</span>{/if}</td>{/if}
              <td>
                <select value={u.rolle_id} onchange={(e) => patchUser(u, { rolle_id: Number(e.currentTarget.value) })} aria-label={t('users.role')}>
                  {#each roles as r}<option value={r.id}>{r.name}</option>{/each}
                </select>
              </td>
              <td><input type="checkbox" checked={u.aktiv} onchange={(e) => patchUser(u, { aktiv: e.currentTarget.checked })} aria-label={t('users.active')} /></td>
              <td class="mono small">{u.letzte_anmeldung ?? '–'}</td>
              <td><input type="text" value={u.info ?? ''} maxlength="255" onchange={(e) => patchUser(u, { info: e.currentTarget.value })} aria-label={t('users.info')} /></td>
              <td>{#if hasContact}<button class="btn small" onclick={() => editContact(u)}>{t('users.contact')}</button> {/if}<button class="btn small" onclick={() => resetPassword(u)}>{t('users.reset')}</button></td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="muted">{t('users.none')}</p>
    {/if}
  </section>

  <section class="panel">
    <header class="head">
      <h2>{t('roles.title')}</h2>
      <button class="btn" onclick={() => editRole(null)}>{t('roles.new')}</button>
    </header>
    <p class="hint">{t('roles.hint')}</p>
    <table class="data">
      <thead><tr><th>{t('auth.name')}</th><th>{t('roles.rights')}</th><th class="num">{t('roles.users')}</th><th></th></tr></thead>
      <tbody>
        {#each roles as r (r.id)}
          <tr>
            <td><button class="link" onclick={() => editRole(r)}>{r.name}</button>{#if r.info}<div class="hint">{r.info}</div>{/if}</td>
            <td>{r.rechte.length ? r.rechte.map((k) => t(`right.${k}`)).join(', ') : t('roles.read_only')}</td>
            <td class="num">{r.benutzer}</td>
            <td><button class="btn small danger" onclick={() => deleteRole(r)} disabled={r.benutzer > 0} title={r.benutzer > 0 ? t('roles.in_use') : ''}>{t('common.delete')}</button></td>
          </tr>
        {/each}
      </tbody>
    </table>
  </section>
{/if}

<Modal bind:open={userOpen} title={t('users.new')} width={460} name="user-new">
  <form id={`user-form-${uid}`} class="form" onsubmit={saveUser}>
    <label class="field">{t('auth.name')}<input type="text" bind:value={nu.name} required maxlength="50" autocomplete="off" /></label>
    <label class="field">{t('auth.password')}<input type="password" bind:value={nu.password} required minlength="8" autocomplete="new-password" />
      <span class="hint">{t('users.password_hint')}</span></label>
    <label class="field">{t('users.role')}
      <select bind:value={nu.rolle_id}>{#each roles as r}<option value={r.id}>{r.name}</option>{/each}</select>
    </label>
    <label class="field">{t('users.info')}<input type="text" bind:value={nu.info} maxlength="255" /></label>
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (userOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`user-form-${uid}`}>{t('common.save')}</button>
  {/snippet}
</Modal>

<Modal bind:open={contactOpen} title={t('users.contact_title', { name: cUser?.name ?? '' })} width={460} name="user-contact">
  <form id={`contact-form-${uid}`} class="form" onsubmit={saveContact}>
    <p class="hint">{t('profile.hint')}</p>
    <label class="field">{t('profile.display_name')}<input type="text" bind:value={c.anzeigename} maxlength="100" /></label>
    <label class="field">{t('profile.function')}<input type="text" bind:value={c.funktion} maxlength="100" placeholder={t('profile.function_ph')} /></label>
    <label class="field">{t('profile.phone')}<input type="tel" bind:value={c.telefon} maxlength="50" /></label>
    <label class="field">{t('profile.email')}<input type="email" bind:value={c.email} maxlength="250" /></label>
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (contactOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`contact-form-${uid}`}>{t('common.save')}</button>
  {/snippet}
</Modal>

<Modal bind:open={pwOpen} title={t('users.reset_title', { name: pwUser?.name ?? '' })} width={420} name="user-password">
  <form id={`pw-form-${uid}`} class="form" onsubmit={savePassword}>
    <p class="hint">{t('users.reset_text')}</p>
    <label class="field">{t('users.new_password')}<input type="password" bind:value={pw} required minlength="8" autocomplete="new-password" />
      <span class="hint">{t('users.password_hint')}</span></label>
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (pwOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`pw-form-${uid}`}>{t('common.save')}</button>
  {/snippet}
</Modal>

<Modal bind:open={roleOpen} title={role.id ? t('roles.edit') : t('roles.new')} width={520} name="role-edit">
  <form id={`role-form-${uid}`} class="form" onsubmit={saveRole}>
    <label class="field">{t('auth.name')}<input type="text" bind:value={role.name} required maxlength="50" /></label>
    <fieldset>
      <legend>{t('roles.rights')}</legend>
      <p class="hint">{t('roles.read_always')}</p>
      {#each RIGHTS as k}
        <label class="right"><input type="checkbox" checked={role.rechte.includes(k)} onchange={() => toggleRight(k)} />
          <span><b>{t(`right.${k}`)}</b> <span class="hint">{t(`right.${k}_hint`)}</span></span></label>
      {/each}
    </fieldset>
    <label class="field">{t('users.info')}<input type="text" bind:value={role.info} maxlength="255" /></label>
  </form>
  {#snippet actions()}
    <button class="btn" type="button" onclick={() => (roleOpen = false)}>{t('common.cancel')}</button>
    <button class="btn primary" type="submit" form={`role-form-${uid}`}>{t('common.save')}</button>
  {/snippet}
</Modal>

<style>
  section { padding: var(--s4); display: grid; gap: var(--s3); overflow: auto; }
  .head { display: flex; align-items: center; justify-content: space-between; gap: var(--s3); }
  h2 { margin: 0; }
  .hint { color: var(--ink-3); font-size: 0.82rem; margin: 0; }
  .muted { color: var(--ink-3); }
  tr.off td { color: var(--ink-3); }
  .form { display: grid; gap: var(--s3); }
  fieldset { border: 1px solid var(--line-2); border-radius: var(--r-s); display: grid; gap: var(--s2); padding: var(--s3); }
  .right { display: flex; gap: var(--s2); align-items: baseline; }
  .link { border: 0; background: none; padding: 0; color: var(--copper); cursor: pointer; font: inherit; text-decoration: underline; }
  .num { text-align: right; }
</style>
