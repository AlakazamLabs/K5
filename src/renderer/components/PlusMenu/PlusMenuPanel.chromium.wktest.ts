// The + panel on real boxes, in full Chromium (the Windows app's engine):
// plus-menu-panel.checks.ts says what is checked.
//
//   bun run test:chromium   (npx playwright install chromium first)

import { plusMenuPanelSuite } from './plus-menu-panel.checks'

plusMenuPanelSuite('chromium')
