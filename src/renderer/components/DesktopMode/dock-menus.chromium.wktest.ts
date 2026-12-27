// The dock's menus on real boxes, in Chromium (the Windows app's engine):
// dock-menus.checks.ts says what is checked.
//
//   bun run test:chromium   (npx playwright install chromium first)

import { dockMenusSuite } from './dock-menus.checks'

dockMenusSuite('chromium')
