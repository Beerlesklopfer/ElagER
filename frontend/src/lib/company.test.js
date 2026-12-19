// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ibanError, bicError, vatIdError, taxNumberError, groupIban } from './company.js';

test('iban', () => {
  assert.equal(ibanError('DE89 3704 0044 0532 0130 00'), null);
  assert.equal(ibanError('GB82WEST12345698765432'), null);
  assert.equal(ibanError('DE89370400440532013001'), 'company.err_iban_checksum');
  assert.equal(ibanError('DE8937040044053201300'), 'company.err_iban_length');
  assert.equal(ibanError(''), 'company.err_iban_missing');
  assert.equal(ibanError('1234'), 'company.err_iban_format');
  assert.equal(groupIban('de89370400440532013000'), 'DE89 3704 0044 0532 0130 00');
});

test('bic, vat id, tax number', () => {
  assert.equal(bicError('COBADEFFXXX'), null);
  assert.equal(bicError('DEUTDEFF'), null);
  assert.equal(bicError('DEUTDEF'), 'company.err_bic');
  assert.equal(bicError(''), null);
  assert.equal(vatIdError('DE365346233'), null);
  assert.equal(vatIdError('DE 136 695 976'), null);
  assert.equal(vatIdError('DE365346234'), 'company.err_vat_check');
  assert.equal(vatIdError('DE12345678'), 'company.err_vat_de');
  assert.equal(vatIdError('ATU12345678'), null);
  assert.equal(vatIdError('US123'), 'company.err_vat');
  assert.equal(vatIdError('CHE-123.456.789 MWST'), 'company.err_vat');
  assert.equal(vatIdError('CHE-123.456.789 MWST', true), null);
  assert.equal(taxNumberError('12/345/67890'), null);
  assert.equal(taxNumberError('12/345'), 'company.err_tax_number');
});
