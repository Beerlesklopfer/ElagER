// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { selectedCamera, selectedFields } from './camerasel.js';

test('the selected camera is reported by its index among the running ones', () => {
  const live = ['dev-mic', 'dev-hd'];
  const names = ['USB Microscope', 'HD video'];
  assert.deepEqual(selectedCamera(live, 'dev-hd', names), { index: 1, name: 'HD video' });
  assert.deepEqual(selectedCamera(live, 'dev-mic', names), { index: 0, name: 'USB Microscope' });
  assert.deepEqual(selectedFields(selectedCamera(live, 'dev-hd', names)), { camera_selected: 1, camera_selected_name: 'HD video' });
});

test('no running or unknown camera: nothing selected', () => {
  assert.equal(selectedCamera([], null, []), null);
  assert.equal(selectedCamera(['dev-mic'], 'dev-gone', ['USB Microscope']), null);
  assert.equal(selectedCamera(['dev-mic'], null, ['USB Microscope']), null);
  assert.deepEqual(selectedFields(null), { camera_selected: null, camera_selected_name: null });
});
