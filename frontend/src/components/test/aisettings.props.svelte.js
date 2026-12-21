// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Reactive props for mounting AiSettings in a test (like the settings view binds them).
export function aiProps(file) {
  const p = $state({ file, dirty: 0, onsaved() {} });
  return p;
}
