// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
// Module hooks for component tests under node --test: *.svelte and *.svelte.js are
// compiled for the browser (like vite does), style sheets are empty modules.
// Synchronous, so it serves module.registerHooks (Node ≥ 22.15) and module.register.
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { compile, compileModule } from 'svelte/compiler';

export function load(url, context, next) {
  const path = url.startsWith('file:') ? fileURLToPath(url) : null;
  if (path && (path.endsWith('.svelte') || path.endsWith('.svelte.js'))) {
    const src = readFileSync(path, 'utf8');
    const r = path.endsWith('.svelte')
      ? compile(src, { filename: path, generate: 'client', css: 'injected' })
      : compileModule(src, { filename: path, generate: 'client' });
    return { format: 'module', source: r.js.code, shortCircuit: true };
  }
  if (path && path.endsWith('.css')) return { format: 'module', source: '', shortCircuit: true };
  return next(url, context);
}
