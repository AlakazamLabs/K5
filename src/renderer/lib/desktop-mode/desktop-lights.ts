// Desktop mode on macOS: the traffic lights sit in the sidebar's top, inside
// its tile, not at the end of a top bar (there is none). A third source for
// the lights beside the Style's and Zen's: while a desktop's sidebar strip is
// drawn, the Style's place moves right by `desktopLightsNudge`, so in Glass
// the lights sit in from the tile's rounded corner (Terminal's tile is
// square and flush, so they stay where the top bar had them). Zen still wins.
//
// The strip makes the same room for them in CSS (`desktop-lights.css`,
// `--dm-lights-dx`): keep the two in step (a test reads both).

/** How far right of the Style's own place the lights go, per Style (CSS px
 *  at 100% zoom; native points). Vertical stays: they stay centred on the
 *  strip, which is the top bar's height. */
export function desktopLightsNudge(styleId: string | null | undefined): { x: number; y: number } {
  return styleId === 'glass' ? { x: 6, y: 0 } : { x: 0, y: 0 }
}

let shown = 0
const listeners = new Set<() => void>()

/** A desktop's sidebar strip is drawn (the lights go into it). */
export function desktopLightsOn(): boolean {
  return shown > 0
}

/** The strip mounted (true) or went (false). Counted, so two shells flipping
 *  in one commit never leave the lights in the wrong place. */
export function setDesktopLights(on: boolean): void {
  const before = desktopLightsOn()
  shown = Math.max(0, shown + (on ? 1 : -1))
  if (desktopLightsOn() !== before) for (const fn of [...listeners]) fn()
}

/** Called when the lights' place changes (the Style re-applies them). */
export function onDesktopLightsChange(fn: () => void): () => void {
  listeners.add(fn)
  return () => {
    listeners.delete(fn)
  }
}
