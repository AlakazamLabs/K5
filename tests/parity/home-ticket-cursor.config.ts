// A ticket of another server on Home that takes seconds to load, in the real app on the mocked daemon, in Chromium.
//
// Run: npx playwright test --config tests/parity/home-ticket-cursor.config.ts   (npx playwright install chromium first)
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

export default defineConfig({
  ...base,
  testMatch: /home-ticket-cursor\.spec\.ts/,
  timeout: 90_000,
  use: { ...base.use, browserName: 'chromium', viewport: { width: 1700, height: 950 }, launchOptions: { chromiumSandbox: true } },
  outputDir: 'test-results-home-ticket-cursor',
})
