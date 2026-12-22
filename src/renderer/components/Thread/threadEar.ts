// The ear's edges: the side inset every row that stands on the desktop
// Thread's message box keeps (the activity bar, the stash, the reply bar
// and the attachment chips), so one row can't start further left, or run
// wider, than the others. Every such row takes its sides from
// `threadEarRowStyle`, never its own margin.

import type { CSSProperties } from 'react'

/** The ear's side inset on the desktop Thread's box (px). */
export const THREAD_EAR_INSET_PX = 14
/** Space (px) between the reply bar and the ear under it: the pill's. */
export const THREAD_REPLY_BAR_GAP = 8

/** A row on the ear's edges: `THREAD_EAR_INSET_PX` in on both sides,
 *  `below` px over what comes next, and free to shrink (its chips truncate
 *  instead of pushing the row wider). */
export function threadEarRowStyle(below: number): CSSProperties {
  return { margin: `0 ${THREAD_EAR_INSET_PX}px ${below}px`, minWidth: 0 }
}
