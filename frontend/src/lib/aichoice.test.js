// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { choiceGroups, choiceLabel, choiceValue, parseChoice, validChoice } from './aichoice.js';
import { canStore, cardOf, storedLine } from './storein.js';

const EPS = [
  { name: 'Eliezer', typ: 'openai', model: 'qwen', models: [{ id: 'qwen', name: '' }, { id: 'llava', name: 'Bild' }] },
  { name: 'Claude', typ: 'anthropic', model: 'claude-opus-5-5', models: [{ id: 'claude-opus-5-5', name: 'Opus' }, { id: 'claude-haiku-5-5', name: '' }] },
  { name: 'Alt', model: 'gpt', models: [] },
];

test('every server and its models are in the selector, Anthropic included', () => {
  const g = choiceGroups(EPS);
  assert.deepEqual(g.map((x) => [x.name, x.typ, x.options.length]), [['Eliezer', 'openai', 2], ['Claude', 'anthropic', 2], ['Alt', 'openai', 1]]);
  assert.equal(g[1].options[0].label, 'Opus (claude-opus-5-5)');
  assert.equal(g[1].options[0].isDefault, true);
  assert.equal(g[2].options[0].model, 'gpt');
  assert.deepEqual(parseChoice(g[1].options[1].value), { endpoint: 'Claude', model: 'claude-haiku-5-5' });
  assert.deepEqual(parseChoice(choiceValue('A', '')), { endpoint: 'A', model: '' });
});

test('the stored choice is kept while it exists and shown with its name', () => {
  assert.deepEqual(validChoice(EPS, 'Claude', 'claude-haiku-5-5'), { endpoint: 'Claude', model: 'claude-haiku-5-5' });
  assert.deepEqual(validChoice(EPS, 'Claude', 'claude-opus-5-5'), { endpoint: 'Claude', model: '' });
  assert.deepEqual(validChoice(EPS, 'Claude', 'gone'), { endpoint: 'Claude', model: '' });
  assert.deepEqual(validChoice(EPS, 'Weg', 'x'), { endpoint: 'Eliezer', model: '' });
  assert.deepEqual(validChoice([], 'Weg', 'x'), { endpoint: '', model: '' });
  assert.equal(choiceLabel(EPS, 'Claude', ''), 'Claude · Opus (claude-opus-5-5)');
  assert.equal(choiceLabel(EPS, 'Claude', 'claude-haiku-5-5'), 'Claude · claude-haiku-5-5');
  assert.equal(choiceLabel([], 'Claude', ''), '');
});

test('a store-in card sends only its fields, numbers as numbers', () => {
  const view = { part_id: null, part_name: ' NE555 ', type_id: '7', variant_name: 'DIP-8', box_id: 5, compartment: '07', quantity: '20', part: 'x', free: ['01'], warnings: [], package_id: '' };
  assert.deepEqual(cardOf(view), { part_name: 'NE555', type_id: 7, variant_name: 'DIP-8', box_id: 5, compartment: '07', quantity: 20 });
  assert.equal(canStore(view), true);
  assert.equal(canStore({ ...view, quantity: 0 }), false);
  assert.equal(canStore({ ...view, box_id: '' }), false);
  assert.equal(canStore({ part_id: 3, variant_id: 4, box_id: 1, quantity: '2,5' }), true);
  assert.equal(storedLine({ text: 'Bauteil NE555, Variante DIP-8, Kiste „A“, Fach 07: 0 → 20' }), 'Eingelagert: Bauteil NE555, Variante DIP-8, Kiste „A“, Fach 07: 0 → 20');
});
