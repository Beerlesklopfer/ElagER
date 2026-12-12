// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
// @ts-check
'use strict';

/**
 * A file name part Claude can mention (@file): letters, digits, '.', '_' and '-' only (no '#', '"' or spaces).
 * @param {string} name
 */
function safeName(name) {
  const s = name
    .replace(/ß/g, 'ss')
    .normalize('NFKD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/[^A-Za-z0-9._-]+/g, '-')
    .replace(/-+/g, '-')
    .replace(/^[-.]+|[-.]+$/g, '')
    .slice(0, 60);
  return s || 'Kamera';
}

module.exports = { safeName };
