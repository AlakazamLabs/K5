// The hidden sidebar's way back without the bars' », in WebKit (the Mac
// app's engine and Safari): edge-handle.checks.ts says what is checked.
//
//   bun run test:webkit   (npx playwright install webkit first)

import { edgeHandleSuite } from './edge-handle.checks'

edgeHandleSuite('webkit')
