// The hidden sidebar's way back without the bars' », in full Chromium (the
// Windows app's engine and most browsers): edge-handle.checks.ts says what
// is checked.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { edgeHandleSuite } from './edge-handle.checks'

edgeHandleSuite('chromium')
