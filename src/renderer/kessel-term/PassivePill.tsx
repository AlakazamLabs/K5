// The label on a terminal drawn at another viewer's size ("viewing at
// C×R"), in each look's own type and shape: Terminal's mono with cut
// corners, Glass's system font in a pill, strong ink on the raised fill.
// A shut picture shown clearly smaller than its grid says how to see it
// whole instead, at the text's left edge, in the room kept for it below
// the grid (`fitShutPicture`).

import { computeScaleLayout, type ScaleLayoutInput, type ScaleLayoutResult } from './scaleLayout'
import { measurePaneFit } from './measurePaneFit'

/** Below this a shut picture counts as shown small. */
export const SHOWN_SMALL_BELOW = 0.95
/** The room kept under a picture shown small, for its label (px). */
export const SMALL_LABEL_ROOM_PX = 30

/** Where the terminal's first cell stands once it is opened at this box's
 *  size: the open layout centres the part of a cell left over by the
 *  pane's own fit (`measurePaneFit`, the same columns and rows it sends),
 *  so that rest, halved, is the origin. Null until there is a fit. */
export function openOrigin(input: ScaleLayoutInput): { x: number; y: number } | null {
  const fit = measurePaneFit({ width: input.containerWidth, height: input.containerHeight }, input.cellWidth, input.cellHeight)
  if (!fit) return null
  const availW = Math.max(0, input.containerWidth - 4)
  const availH = Math.max(0, input.containerHeight - 4)
  return {
    x: Math.floor(Math.max(0, availW - fit.cols * input.cellWidth) / 2),
    y: Math.floor(Math.max(0, availH - fit.rows * input.cellHeight) / 2),
  }
}

/** The scale layout, and for a shut picture shown small the room kept for
 *  its label below the grid (so it never covers the program's last row). */
export function fitShutPicture(input: ScaleLayoutInput, shutPicture: boolean): ScaleLayoutResult & { small: boolean } {
  const first = computeScaleLayout(input)
  if (!shutPicture) return { ...first, small: false }
  // A shut picture stands exactly where the terminal will stand once
  // opened, so nothing jumps when the gate opens.
  const at = openOrigin(input) ?? { x: 0, y: 0 }
  if (!first.passive) return { ...first, offsetX: at.x, offsetY: at.y, small: false }
  // Drawn smaller than the session: fitted into the room that is really
  // left from that origin (so no edge of the grid, its last row included,
  // goes past the box), and, shown small, with the room for the label kept
  // below it.
  const small = first.scale < SHOWN_SMALL_BELOW
  const fitted = computeScaleLayout({
    ...input,
    containerWidth: Math.max(0, input.containerWidth - at.x),
    containerHeight: Math.max(0, input.containerHeight - at.y - (small ? SMALL_LABEL_ROOM_PX : 0)),
  })
  return { ...fitted, offsetX: at.x, offsetY: at.y, small }
}

export function PassivePill({
  cols,
  rows,
  project,
  small,
  textLeft,
}: {
  cols: number
  rows: number
  project: boolean
  /** A shut picture shown small: the words say how to see it whole. */
  small: boolean
  /** Where the terminal's text begins (px from the grid's left). */
  textLeft: number
}): React.JSX.Element {
  return (
    <div
      data-terminal-passive-pill=""
      data-small={small ? '' : undefined}
      data-k2-chamfer="chip"
      className="pointer-events-none absolute z-[2] whitespace-nowrap rounded-[var(--radius-pill)] font-[family-name:var(--font-ui)] border border-[var(--color-border)] bg-[var(--color-bg-elevated)] px-2 py-0.5 type-hint text-[var(--color-text-primary)] [--k2-ch-bw:1px]"
      style={small ? { left: textLeft, bottom: 4 } : { right: 8, bottom: 6 }}
    >
      {small ? 'Shown small to fit. Click to see it full size.' : `viewing at ${cols}×${rows}${project ? ' · project viewer' : ''}`}
    </div>
  )
}
