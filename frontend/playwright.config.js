// SPDX-FileCopyrightText: 2026 ElagER contributors
// SPDX-License-Identifier: AGPL-3.0-only

// Browser tests (npm run e2e): e2e/global-setup.mjs builds a fresh SQLite test
// database with seed data and starts the real server on a free port; the tests
// run in Chromium against it. Needs the built GUI (npm run build) and the server
// binary (cargo build --bin elager; ELAGER_BIN names another one).
import { defineConfig } from '@playwright/test';

const ci = !!process.env.CI;

export default defineConfig({
  testDir: './e2e',
  // one server, one database: the flows change data the smoke test reads
  workers: 1,
  fullyParallel: false,
  forbidOnly: ci,
  retries: 0,
  timeout: 90_000,
  expect: { timeout: 10_000 },
  globalSetup: './e2e/global-setup.mjs',
  outputDir: './e2e/.out/results',
  reporter: ci
    ? [['list'], ['github'], ['html', { outputFolder: './e2e/.out/report', open: 'never' }], ['junit', { outputFile: './e2e/.out/junit-e2e.xml' }]]
    : [['list'], ['html', { outputFolder: './e2e/.out/report', open: 'never' }]],
  use: {
    browserName: 'chromium',
    locale: 'de-DE',
    timezoneId: 'Europe/Berlin',
    viewport: { width: 1600, height: 1000 },
    actionTimeout: 15_000,
    navigationTimeout: 30_000,
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
    launchOptions: {
      // a browser already on this machine (no download), e.g. /usr/bin/chromium
      executablePath: process.env.E2E_CHROMIUM || undefined,
      // the camera window asks for cameras: fake ones, never a dialog
      args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream'],
    },
  },
});
