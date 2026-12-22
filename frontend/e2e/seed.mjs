// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Seed data of the browser tests: written through the server's own interfaces
// (MCP tools and the REST API of the GUI) into a fresh test database, so the
// data passes the same checks as real input. Returns the ids the tests open.

export function client(base) {
  let rpcId = 0;
  async function rest(method, path, body) {
    const res = await fetch(`${base}/api${path}`, {
      method,
      headers: { 'Content-Type': 'application/json', Origin: base },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch { data = text; }
    if (!res.ok) throw new Error(`${method} ${path}: HTTP ${res.status} ${text.slice(0, 400)}`);
    return data;
  }
  async function tool(name, args = {}) {
    const res = await fetch(`${base}/mcp`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Origin: base },
      body: JSON.stringify({ jsonrpc: '2.0', id: ++rpcId, method: 'tools/call', params: { name, arguments: args } }),
    });
    const msg = await res.json();
    if (msg.error) throw new Error(`${name}: ${JSON.stringify(msg.error)}`);
    const r = msg.result;
    const text = (r?.content ?? []).map((c) => c.text ?? '').join('\n');
    if (r?.isError) throw new Error(`${name}: ${text}`);
    if (r?.structuredContent) return r.structuredContent;
    try { return JSON.parse(text); } catch { return text; }
  }
  return { rest, tool };
}

// first integer id found in a tool answer (`id`, `<x>_id`, or "… id 12 …")
export function idOf(r, ...keys) {
  if (r && typeof r === 'object') {
    for (const k of [...keys, 'id']) if (Number.isInteger(r[k])) return r[k];
  }
  const m = /\bid\D{0,3}(\d+)/i.exec(typeof r === 'string' ? r : JSON.stringify(r));
  if (m) return Number(m[1]);
  throw new Error(`keine ID in ${JSON.stringify(r).slice(0, 300)}`);
}

export async function seed(base) {
  const { rest, tool } = client(base);
  const ids = {};

  const types = await tool('list_types');
  const flat = [];
  const walk = (x) => {
    if (Array.isArray(x)) x.forEach(walk);
    else if (x && typeof x === 'object') {
      if (Number.isInteger(x.id) && typeof (x.bezeichnung ?? x.name) === 'string') flat.push(x);
      Object.values(x).forEach(walk);
    }
  };
  walk(types);
  const typeId = (name) => {
    const t = flat.find((x) => (x.bezeichnung ?? x.name) === name);
    if (!t) throw new Error(`Typ ${name} fehlt`);
    return t.id;
  };

  // company (Einstellungen → Betrieb): invoices, offers and the bookkeeping need it
  await tool('set_company', { confirm: true, name: 'Testbetrieb E2E', strasse: 'Teststraße 1', plz: '12345', ort: 'Teststadt', land: 'DE', kleinunternehmer: true, zahlungsziel_tage: 14, stundensatz: 50 });

  ids.supplier = idOf(await tool('create_address', { confirm: true, name: 'Testlieferant', company: 'Testlieferant GmbH', city: 'Berlin', email: 'lieferant@example.invalid', supplier: true, manufacturer: true }));
  ids.customer = idOf(await tool('create_address', { confirm: true, name: 'Testkunde', company: 'Testkunde AG', street: 'Kundenweg 2', zip: '54321', city: 'Hamburg', email: 'kunde@example.invalid', customer: true }));

  ids.boxA = idOf(await rest('POST', '/t/kiste', { bezeichnung: 'Testkiste A', nummer: 901, groesse: '4x3', lagerort: 'Regal E2E' }));
  ids.boxB = idOf(await rest('POST', '/t/kiste', { bezeichnung: 'Testkiste B', nummer: 902, groesse: '3x2', lagerort: 'Regal E2E' }));
  await tool('set_box_grid', { box_id: ids.boxA, names: { 1: 'Widerstände 0805', 2: 'Kondensatoren' } });

  ids.part = idOf(await tool('create_part', { name: 'Widerstand 10k', type_id: typeId('Widerstand'), description: 'Seed-Bauteil der Browsertests' }), 'part_id');
  ids.variant = idOf(await tool('create_variant', { part_id: ids.part, name: '0805', manufacturer_id: ids.supplier, article_no: 'RC0805-10K', smd: true, unit_price: 0.02 }), 'variant_id');
  ids.place = idOf(await tool('create_storage_place', { variant_id: ids.variant, box_id: ids.boxA, compartment: '1', minimum: 10, label: '10k 0805' }), 'bauteilkiste_id');
  await tool('book_stock', { bauteilkiste_id: ids.place, quantity: 100, reason: 'Anfangsbestand E2E' });

  ids.part2 = idOf(await tool('create_part', { name: 'Kondensator 100n', type_id: typeId('Kondensator'), description: 'Zweites Seed-Bauteil' }), 'part_id');
  ids.variant2 = idOf(await tool('create_variant', { part_id: ids.part2, name: '0603', smd: true, unit_price: 0.01 }), 'variant_id');
  ids.place2 = idOf(await tool('create_storage_place', { variant_id: ids.variant2, box_id: ids.boxA, compartment: '2' }), 'bauteilkiste_id');
  await tool('book_stock', { bauteilkiste_id: ids.place2, quantity: 50, reason: 'Anfangsbestand E2E' });

  // supplier offer, so orders know where to buy
  await tool('add_supplier_offer', { confirm: true, variant_id: ids.variant, supplier_id: ids.supplier, order_no: 'TL-10K', unit_price: 0.02, pack_size: 1 });
  await tool('add_supplier_offer', { confirm: true, variant_id: ids.variant2, supplier_id: ids.supplier, order_no: 'TL-100N', unit_price: 0.01, pack_size: 10 });

  // a part with a supplier and no order yet: the GUI orders it
  ids.part3 = idOf(await tool('create_part', { name: 'Diode 1N4148', type_id: typeId('Diode'), description: 'Wird in der Oberfläche bestellt' }), 'part_id');
  ids.variant3 = idOf(await tool('create_variant', { part_id: ids.part3, name: 'SOD-80', smd: true, unit_price: 0.03 }), 'variant_id');
  await tool('add_supplier_offer', { confirm: true, variant_id: ids.variant3, supplier_id: ids.supplier, order_no: 'TL-4148', unit_price: 0.03, pack_size: 1 });

  ids.order = idOf(await tool('create_order', { variant_id: ids.variant, quantity: 5, supplier_id: ids.supplier, note: 'Seed-Bestellung' }), 'order_id');
  ids.order2 = idOf(await tool('create_order', { variant_id: ids.variant2, quantity: 3, supplier_id: ids.supplier, note: 'Bestellung für den Wareneingang', allow_duplicate: true }), 'order_id');
  await tool('set_order_status', { order_id: ids.order2, status: 1 });

  ids.project = idOf(await tool('create_project', { name: 'Testprojekt E2E', description: 'Projekt der Browsertests', customer_id: ids.customer }), 'project_id');
  await tool('release_project_revision', { project_id: ids.project, version: '1.0', revision: 'A', name: 'Erste Freigabe', without_tag: true });

  ids.incoming = idOf(await tool('create_incoming_document', {
    adr_id: ids.supplier, fremd_belegnr: 'RE-E2E-1', belegdatum: new Date().toISOString().slice(0, 10),
    brutto: '11.90', netto_19: '10.00', ust_19: '1.90', buchungsfall: 'wareneingang', text: 'Seed-Eingangsbeleg', confirm: true,
  }));

  ids.offer = idOf(await tool('create_offer', { confirm: true,
    adr_id: ids.customer, bezeichnung: 'Testangebot', positionen: [{ bezeichnung: 'Arbeitszeit', menge: '2', einheit: 'HUR', einzelpreis: '50.00' }],
  }));
  ids.invoice = idOf(await tool('create_invoice', { confirm: true,
    adr_id: ids.customer, positionen: [{ bezeichnung: 'Reparatur', menge: '1', einzelpreis: '30.00' }],
  }));

  // a mail account whose servers do not answer (closed port on this machine):
  // the mail view must show the error, not break
  ids.mailAccount = idOf(await rest('POST', '/mail-accounts', {
    kurzname: 'test', bezeichnung: 'Testkonto ohne Server', absender_email: 'test@example.invalid', absender_name: 'Test',
    smtp_server: '127.0.0.1', smtp_port: 9, smtp_sicherheit: 'starttls', smtp_benutzer: 'test',
    imap_server: '127.0.0.1', imap_port: 9, imap_sicherheit: 'tls', imap_benutzer: 'test',
    zwecke: [], standard: true, aktiv: true,
  }));

  ids.knowledge = idOf(await tool('knowledge_write', { title: 'Testwissen', markdown: '# Testwissen\n\nSeite der Browsertests.', topic: 'E2E' }));
  return ids;
}
