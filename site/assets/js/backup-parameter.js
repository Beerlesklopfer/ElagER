// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//
// Input fields of the shortcode backup-parameter: the values replace the
// placeholders (<prefix>, <db>, ...) in every code block and inline code of
// the page (not in tables), the database type shows only the matching nur-db blocks. Text
// is only ever set with textContent. Values stay in the browser; they go to
// localStorage only if the reader ticks "merken". Without JavaScript the form
// stays hidden and the page shows the placeholders.
(function () {
  'use strict';

  var form = document.getElementById('backup-parameter');
  if (!form) { return; }
  var KEY = 'elager-backup-parameter';
  var inputs = Array.prototype.slice.call(form.querySelectorAll('input[data-token]'));
  var dbart = document.getElementById('bp-dbart');
  var merken = document.getElementById('bp-merken');
  var reset = document.getElementById('bp-zuruecksetzen');
  var status = document.getElementById('bp-status');

  function escapeRe(s) { return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'); }
  var tokenRe = new RegExp(inputs.map(function (i) { return escapeRe(i.dataset.token); }).join('|'), 'g');

  // every code element outside the form that contains a placeholder,
  // with its original text
  var targets = [];
  document.querySelectorAll('.text code').forEach(function (el) {
    // the form and the table explaining the placeholders keep them
    if (form.contains(el) || el.closest('table')) { return; }
    var text = el.textContent;
    tokenRe.lastIndex = 0;
    if (tokenRe.test(text)) { targets.push({ el: el, text: text }); }
  });
  var blocks = document.querySelectorAll('.nur-db');

  function values() {
    var map = {};
    inputs.forEach(function (i) {
      var v = i.value.trim();
      map[i.dataset.token] = v === '' ? i.dataset.token : v;
    });
    return map;
  }

  function apply() {
    var map = values();
    targets.forEach(function (t) {
      // one pass: a value that itself looks like a placeholder stays as typed
      t.el.textContent = t.text.replace(tokenRe, function (m) { return map[m]; });
    });
    var art = dbart.value;
    blocks.forEach(function (b) {
      b.hidden = (b.dataset.db || '').split(' ').indexOf(art) < 0;
    });
  }

  function store() {
    try {
      if (!merken.checked) { localStorage.removeItem(KEY); return; }
      var data = { dbart: dbart.value };
      inputs.forEach(function (i) { data[i.name] = i.value; });
      localStorage.setItem(KEY, JSON.stringify(data));
    } catch (e) { /* storage blocked: values just are not kept */ }
  }

  function load() {
    var data = null;
    try { data = JSON.parse(localStorage.getItem(KEY) || 'null'); } catch (e) { data = null; }
    if (!data || typeof data !== 'object') { return; }
    merken.checked = true;
    if (typeof data.dbart === 'string' && dbart.querySelector('option[value="' + data.dbart.replace(/[^a-z]/g, '') + '"]')) {
      dbart.value = data.dbart;
    }
    inputs.forEach(function (i) {
      if (typeof data[i.name] === 'string') { i.value = data[i.name]; }
    });
  }

  load();
  form.hidden = false;
  apply();

  form.addEventListener('input', function () { apply(); store(); });
  dbart.addEventListener('change', function () {
    apply(); store();
    status.textContent = 'Beispiele für ' + dbart.options[dbart.selectedIndex].text + ' angezeigt';
  });
  merken.addEventListener('change', store);
  reset.addEventListener('click', function () {
    inputs.forEach(function (i) { i.value = i.dataset.standard; });
    dbart.value = 'pg';
    apply(); store();
    status.textContent = 'Standardwerte eingesetzt';
  });
  form.addEventListener('submit', function (e) { e.preventDefault(); });
}());
