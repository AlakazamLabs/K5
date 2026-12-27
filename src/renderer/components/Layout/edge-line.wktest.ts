// The hidden sidebar's needs-you line, as pixels, in WebKit (the Mac app's
// engine): edge-line.checks.ts says what is checked.
//
//   bun run test:webkit   (npx playwright install webkit first)

import { edgeLineSuite } from './edge-line.checks'

edgeLineSuite('webkit')
