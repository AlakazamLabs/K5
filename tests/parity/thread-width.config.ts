// How wide a Thread's messages get, in the engines of the Mac app (WebKit) and the Windows app (Chromium):
// the app's own message components, laid out for real (jsdom has no layout).
//
// Run: npx playwright test --config tests/parity/thread-width.config.ts
// THREAD_WIDTH_SHOTS=<folder> also saves a picture of every case.
import { defineConfig } from '@playwright/test'
import base from './playwright.config'

const { browserName: _one, ...use } = base.use ?? {}

export default defineConfig({
  ...base,
  testMatch: /thread-width\.spec\.ts/,
  use,
  projects: [
    { name: 'webkit', use: { browserName: 'webkit' } },
    { name: 'chromium', use: { browserName: 'chromium' } },
  ],
})
