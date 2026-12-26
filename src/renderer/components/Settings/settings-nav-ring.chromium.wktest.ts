// A Settings nav row's keyboard ring in full Chromium, the Windows app's
// engine: settings-nav-ring.checks.ts says what is checked.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { navRingSuite } from './settings-nav-ring.checks'

navRingSuite('chromium')
