// The dock's menus on real boxes, in WebKit (the Mac app's engine):
// dock-menus.checks.ts says what is checked.
//
//   bun run test:webkit   (npx playwright install webkit first)

import { dockMenusSuite } from './dock-menus.checks'

dockMenusSuite('webkit')
