// The status marks on the collapsed sidebar's pictures, in Chromium (the
// Windows app's engine): status-marks.checks.ts says what is checked.
//
//   bun run test:chromium   (npx playwright install chromium first)

import { statusMarksSuite } from './status-marks.checks'

statusMarksSuite('chromium')
