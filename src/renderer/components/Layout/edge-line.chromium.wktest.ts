// The hidden sidebar's needs-you line, as pixels, in Chromium (the Windows
// app's engine): edge-line.checks.ts says what is checked.
//
//   bun run test:chromium   (npx playwright install chromium first)

import { edgeLineSuite } from './edge-line.checks'

edgeLineSuite('chromium')
