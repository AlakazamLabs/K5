// The status marks on the collapsed sidebar's pictures, in WebKit (the Mac
// app's engine): status-marks.checks.ts says what is checked.
//
//   bun run test:webkit   (npx playwright install webkit first)

import { statusMarksSuite } from './status-marks.checks'

statusMarksSuite('webkit')
