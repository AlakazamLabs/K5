// Closing and opening the sidebar slides, in WebKit (the Mac app's engine):
// sidebar-slide.checks.ts says what is checked.
//
//   bun run test:webkit   (npx playwright install webkit first)

import { sidebarSlideSuite } from './sidebar-slide.checks'

sidebarSlideSuite('webkit')
