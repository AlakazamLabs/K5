// The + panel on real boxes, in WebKit (the Mac app's engine):
// plus-menu-panel.checks.ts says what is checked.
//
//   bun run test:webkit   (npx playwright install webkit first)

import { plusMenuPanelSuite } from './plus-menu-panel.checks'

plusMenuPanelSuite('webkit')
