// A Settings nav row's keyboard ring in WebKit, the Mac app's engine:
// settings-nav-ring.checks.ts says what is checked.
//
//   bun run test:webkit   (npx playwright install webkit first)

import { navRingSuite } from './settings-nav-ring.checks'

navRingSuite('webkit')
