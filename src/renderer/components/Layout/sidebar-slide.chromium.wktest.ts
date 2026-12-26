// Closing and opening the sidebar slides, in full Chromium (the Windows
// app's engine): sidebar-slide.checks.ts says what is checked.
//
//   bun run test:chromium   (npx playwright install chromium first)
//
// CHROMIUM_PATH runs it in another build of Chrome.

import { sidebarSlideSuite } from './sidebar-slide.checks'

sidebarSlideSuite('chromium')
