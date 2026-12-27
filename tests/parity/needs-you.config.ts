// The "Needs you" triangle and window in the real app on the mocked daemon (mock-daemon.ts), in WebKit and Chromium.
//
// Run: npx playwright test --config tests/parity/needs-you.config.ts   (npx playwright install webkit chromium first)
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

const { browserName: _one, ...use } = base.use ?? {}

export default defineConfig({
  ...base,
  testMatch: /needs-you\.spec\.ts/,
  timeout: 90_000,
  use: { ...use, trace: 'retain-on-failure', screenshot: 'only-on-failure' },
  preserveOutput: 'failures-only',
  outputDir: 'test-results-needs-you',
  projects: [
    { name: 'webkit', use: { browserName: 'webkit' } },
    { name: 'chromium', use: { browserName: 'chromium', launchOptions: { chromiumSandbox: true } } },
  ],
})
