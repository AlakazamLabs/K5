// Desktop mode's narrow fallback, pure. Below the width where two windows fit
// side by side, the desktop shows its windows as tabs: a simple strip over
// the same window bodies, each one full size and only the focused one
// shown. When there is room again it goes back to the desktop. Nothing is
// remounted either way: only the strip comes and goes, and the windows change
// style, never their parent.
//
// A little give (`DESKTOP_NARROW_GIVE_PX`) between going narrow and coming
// back, so a width right at the line doesn't flip back and forth.

import type { CSSProperties } from 'react'

/** The narrowest a window is worth showing beside another (CSS px). */
export const DESKTOP_SIDE_BY_SIDE_PX = 360
/** Two windows side by side, with the gaps around and between them. */
export const DESKTOP_NARROW_PX = 2 * DESKTOP_SIDE_BY_SIDE_PX + 30
export const DESKTOP_NARROW_GIVE_PX = 16

/** Narrow now? `prev` is the last answer (the give applies on the way back). */
export function nextDesktopNarrow(prev: boolean, width: number): boolean {
  if (!Number.isFinite(width) || width <= 0) return prev
  return prev ? width < DESKTOP_NARROW_PX + DESKTOP_NARROW_GIVE_PX : width < DESKTOP_NARROW_PX
}

/**
 * The window layer's style for one window while the desktop is narrow: the
 * focused window fills the area under the strip, every other one is hidden
 * (`display: none`, the same element, so nothing remounts). Null when the
 * desktop isn't narrow: the window keeps its own place.
 */
export function narrowWindowStyle(narrow: boolean, id: string, focusedId: string | null): CSSProperties | null {
  if (!narrow) return null
  if (id !== focusedId) return { display: 'none' }
  return { left: 0, top: 0, width: '100%', height: '100%', transform: 'none' }
}
