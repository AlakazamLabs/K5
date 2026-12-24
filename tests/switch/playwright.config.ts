// Switching between agents, in the built app on a stand-in daemon (stub-daemon.ts).
//
// The guard (must pass): scripts/ci/switch-guard.sh, on a Mac, nightly and before a release. It runs switching, counts,
// wrong-agent and settings-covers-keys by name. measure, profile and typing-cost print numbers and take minutes: run
// those by hand.
//
//   K2_BRAND_DIR=$PWD/brand/k5 npx vite build --config tests/switch/vite.config.ts
//   npx playwright test --config tests/switch/playwright.config.ts          (npx playwright install webkit first)
import { defineConfig } from '@playwright/test'
import * as path from 'path'

export default defineConfig({
  testDir: __dirname,
  testMatch: /\.spec\.ts$/,
  outputDir: path.join(__dirname, 'test-results'),
  fullyParallel: false,
  workers: 1,
  retries: 0,
  forbidOnly: true,
  timeout: 600_000,
  reporter: [['list']],
  use: { browserName: (process.env.SWITCH_BROWSER ?? 'webkit') as 'webkit' | 'chromium', viewport: { width: 1440, height: 900 }, deviceScaleFactor: 2, colorScheme: 'dark' },
})
