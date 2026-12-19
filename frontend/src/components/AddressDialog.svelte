<!-- SPDX-FileCopyrightText: 2026 ElagER contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->
<script>
  // Create or edit an address (supplier, manufacturer, customer).
  // Only changed fields are sent; logins and EleLa's bank columns are neither loaded
  // nor sent. Bank accounts are ElagER's own list (elager_bankkonto, extension v24),
  // shown only with the right einstellungen (or without login, locally).
  // E-mail addresses per purpose (invoices, reminders, orders …) are ElagER's own
  // list too (elager_adr_email, extension v25).
  import { untrack } from 'svelte';
  import { api } from '../lib/api.js';
  import { t } from '../lib/i18n.svelte.js';
  import { askDelete } from '../lib/confirm.svelte.js';
  import { toast } from '../lib/toast.svelte.js';
  import { loadLookups } from '../lib/lookups.svelte.js';
  import FormDialog from './FormDialog.svelte';
  import BankAccounts from './BankAccounts.svelte';
  import AddressEmails from './AddressEmails.svelte';
  import { app } from '../lib/app.svelte.js';
  import { can, loggedIn } from '../lib/auth.svelte.js';
  import { vatIdError } from '../lib/company.js';
  const banksOk = $derived(!!id && app.info?.elager_ddl_version >= 24 && (!loggedIn() || can('einstellungen')));
  const emailsOk = $derived(!!id && app.info?.elager_ddl_version >= 25);

  // lockRoles: the preset roles cannot be unticked (new address from a supplier /
  // manufacturer / customer picker must stay selectable there).
  let { open = $bindable(false), id = null, defaults = {}, lockRoles = false, onsaved = null, ondeleted = null } = $props();
  const ROLES = ['lieferant', 'hersteller', 'kunde'];
  const locked = (k) => lockRoles && !id && !!defaults[k];
  let show = $state(false);
  let values = $state({});
  let error = $state(null);

  $effect(() => {
    if (open) untrack(prepare);
    else show = false;
  });

  async function prepare() {
    error = null;
    try {
      values = id ? await api.get(`/t/adr/${id}`) : { ...defaults };
      show = true;
    } catch (e) {
      toast(e?.message || String(e), 'error', 7000);
      open = false;
    }
  }

  // VAT id: German check digit at once, other countries via the server
  // (check digit error or a format-only warning); the save checks again.
  let vatHint = $state('');
  let vatTimer;
  function checkVat(now) {
    clearTimeout(vatTimer);
    const id = (now?.usstid ?? '').trim();
    const local = id ? vatIdError(id, true) : null;
    if (!id || local) { vatHint = local ? t(local) : ''; return; }
    vatTimer = setTimeout(() => api.get(`/validate?foreign=true&vat_id=${encodeURIComponent(id)}`)
      .then((r) => (vatHint = r.vat_id?.fehler ?? r.vat_id?.warnung ?? ''))
      .catch(() => {}), 400);
  }

  // max: column lengths of EleLa's adr table (the server checks them as well).
  const fields = $derived([
    { key: 'bezeichnung', label: t('common.name'), required: true, wide: true, max: 100 },
    { key: 'firma', label: t('addresses.company'), wide: true, max: 50 },
    { key: 'name', label: t('addresses.contact'), max: 50 },
    { key: 'kundnr', label: t('addresses.customer_no'), max: 30 },
    { key: 'strasse', label: t('addresses.street'), wide: true, max: 50 },
    { key: 'plz', label: t('addresses.zip'), max: 15 },
    { key: 'ort', label: t('addresses.city'), max: 50 },
    { key: 'land', label: t('addresses.country'), max: 50 },
    { key: 'usstid', label: t('addresses.vat_id'), max: 25, hint: vatHint || undefined },
    { key: 'telefon', label: t('addresses.phone'), max: 50 },
    { key: 'telefon2', label: t('addresses.phone2'), max: 50 },
    { key: 'mobil', label: t('addresses.mobile'), max: 50 },
    { key: 'fax', label: t('addresses.fax'), max: 50 },
    { key: 'email', label: t('addresses.email'), max: 50 },
    { key: 'email2', label: t('addresses.email2'), max: 50 },
    { key: 'internet', label: t('addresses.web'), wide: true, hint: t('addresses.web_hint'), max: 250 },
    { key: 'rabatt', label: t('supplier.discount'), type: 'number' },
    { key: 'bewertung', label: t('addresses.rating'), type: 'int' },
    { key: 'lieferant', label: t('addresses.is_supplier'), type: 'checkbox', disabled: locked('lieferant') },
    { key: 'hersteller', label: t('addresses.is_manufacturer'), type: 'checkbox', disabled: locked('hersteller') },
    { key: 'kunde', label: t('addresses.is_customer'), type: 'checkbox', disabled: locked('kunde') },
    { key: 'gesperrt', label: t('addresses.blocked'), type: 'checkbox' },
    { key: 'bemerkung', label: t('common.note'), type: 'textarea' },
  ]);

  async function save(v) {
    error = null;
    try {
      let newId = id;
      if (id) {
        if (Object.keys(v).length) await api.put(`/t/adr/${id}`, v);
      } else {
        // Role presets (e.g. "supplier" from the supplier picker) count even when untouched;
        // flags nobody set stay unset (NULL) as in EleLa.
        const preset = {};
        for (const k of ROLES) if (defaults[k]) preset[k] = 1;
        newId = (await api.post('/t/adr', { ...preset, ...v, ...(lockRoles ? preset : {}) })).id;
      }
      toast(t('common.saved'));
      await loadLookups().catch(() => {});
      onsaved?.(newId);
    } catch (e) {
      error = e?.message || String(e);
      throw e; // keeps the dialog open
    }
  }

  async function del() {
    if (!(await askDelete(values.bezeichnung))) return;
    error = null;
    try {
      await api.del(`/t/adr/${id}`);
      toast(t('common.deleted'));
      show = false;
      open = false;
      loadLookups().catch(() => {});
      ondeleted?.();
    } catch (e) {
      error = e?.message || String(e); // e.g. "Wird noch verwendet: 3 Lieferantenangebote"
    }
  }
</script>

<FormDialog
  bind:open={() => show, (o) => { show = o; if (!o) open = false; }}
  title={id ? t('addresses.edit') : t('addresses.new')}
  {fields}
  {values}
  {error}
  onsave={save}
  ondelete={id ? del : null}
  extra={banksOk || emailsOk ? extras : null}
  width={banksOk || emailsOk ? 760 : 560}
  oninput={checkVat}
/>

{#snippet extras()}{#if emailsOk}<AddressEmails adr={id} />{/if}{#if banksOk}<BankAccounts adr={id} />{/if}{/snippet}
