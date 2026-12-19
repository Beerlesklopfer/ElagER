// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only
import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// During development the Rust server runs on :8484; the GUI is served by Vite.
export default defineConfig({
  plugins: [svelte()],
  // browser builds of the Node modules the Gerber renderer (pcb-stackup) needs;
  // the trailing slash picks the npm package, not the Node builtin
  resolve: {
    alias: [
      { find: /^buffer$/, replacement: 'buffer/' },
      { find: /^events$/, replacement: 'events/' },
      { find: /^process$/, replacement: 'process/browser.js' },
    ],
  },
  server: {
    proxy: {
      '/api': { target: 'http://127.0.0.1:8484', ws: true },
      '/mcp': 'http://127.0.0.1:8484',
    },
  },
  // the lazy chunk of the visual wiki editor (TinyMCE, ~1.5 MB) is loaded only when editing
  build: { outDir: 'dist', emptyOutDir: true, chunkSizeWarningLimit: 1600 },
  // the STEP worker (occt.worker.js) is an ES module worker
  worker: { format: 'es' },
});
