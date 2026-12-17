// The Sessions pane's rhythm: it hovers with its middle 3/8 of the way down
// the chat area (from the header's buttons to the message box), keeping one
// 12px gap under the header's buttons, from the right edge and above the
// message box; 240px wide, narrowing to 200px to keep 32px clear of the
// Thread's message column, which never moves for it.

export const PANE_GAP = 12
export const PANE_MAX_W = 240
export const PANE_MIN_W = 200
export const PANE_CLEAR = 32

/** The margin the pane needs to float: its narrowest width, the edge gap and
 *  the clearance from the column (200 + 12 + 32 = 244). */
export const PANE_ROOM = PANE_MIN_W + PANE_GAP + PANE_CLEAR

/** So the pane doesn't flap at the edge: an icon waits for this much more. */
export const PANE_HYSTERESIS = 8

/** At or under this width the pane's rows tighten their gaps a little, so a
 *  long name keeps more of itself beside the state. */
export const PANE_NARROW_W = 220

export type DockMode = 'pane' | 'icon'

/** Pane or icon, and the pane's width, from the free margin right of the
 *  message column (0 when there is none: Terminal and Chatter views; a few px
 *  when the column fills the body: Full width, Split). Minimized is always
 *  the icon. */
export function sessionsDockLayout(opts: { margin: number; minimized: boolean; prev: DockMode | null }): { mode: DockMode; width: number } {
  const { margin, minimized, prev } = opts
  const need = prev === 'icon' ? PANE_ROOM + PANE_HYSTERESIS : PANE_ROOM
  if (minimized || margin < need) return { mode: 'icon', width: PANE_MIN_W }
  const width = Math.max(PANE_MIN_W, Math.min(PANE_MAX_W, Math.round(margin - PANE_GAP - PANE_CLEAR)))
  return { mode: 'pane', width }
}

/** Where the pane's middle hovers: this far down the chat area. */
export const PANE_CENTRE = 3 / 8

/** The shortest the pane gets, however little room the column has. */
export const PANE_MIN_H = 120

/** The pane's top and height cap, px from the dock's top. The chat area runs
 *  from the header's button row (`headerBottom`) to the message box
 *  (`floor`). The pane's middle sits PANE_CENTRE of the way down it; a pane
 *  too tall for that slides up until it meets the 12px gap under the header,
 *  and it never reaches nearer than 12px to the message box (`maxHeight`;
 *  its list scrolls). The gap under the header wins when both can't hold. */
export function sessionsPanePlace(o: { headerBottom: number; floor: number; paneHeight: number }): { top: number; maxHeight: number } {
  const minTop = o.headerBottom + PANE_GAP
  const maxBottom = o.floor - PANE_GAP
  const maxHeight = Math.max(PANE_MIN_H, maxBottom - minTop)
  const h = Math.max(0, Math.min(o.paneHeight, maxHeight))
  const want = o.headerBottom + (o.floor - o.headerBottom) * PANE_CENTRE - h / 2
  const top = Math.max(minTop, Math.min(want, maxBottom - h))
  return { top: Math.round(top), maxHeight }
}
