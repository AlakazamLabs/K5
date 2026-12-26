// The Hidden sidebar and Desktop mode's window buttons (macOS): while the
// sidebar is slid in, the buttons show in the corner above it
// (lib/desktop-mode/window-buttons.ts), and the slot says it is drawn
// (`data-peek-drawn`, for the corner's own ground: desktop-lights.css).
//
// The corner above it belongs to it: a press or a drag there is not a press
// outside (peek-hooks.ts, `inside`). Over the native buttons, or the strip,
// the pointer is where the sidebar belongs, but the page may hear nothing
// from it (the buttons are the app's, not the page's): so when the close
// comes due, the sidebar asks where the pointer really is
// (lib/desktop-mode/window-cursor.ts). On or bordering the buttons, or on
// the strip: it stays, and asks again calmly (edge-peek.ts, STAY_ASK_MS)
// only while that holds; anywhere else, or out of the window: it closes as
// usual. No answer: it closes, as it always has. Esc, a click on the page
// and the window losing focus close it as always.

import { useEffect, useLayoutEffect, type RefObject } from 'react'
import type { EdgePeekController } from './edge-peek'
import { nearWindowButtons, setButtonsPeekShown, windowButtonsRect } from '@/lib/desktop-mode/window-buttons'
import { cursorInWindow } from '@/lib/desktop-mode/window-cursor'
import { appZoom, boxScale } from '@/lib/app-zoom'

type Rect = { left: number; top: number; right: number; bottom: number }

/** The shell row, while the buttons go with the sidebar (macOS), else null. */
function awayRow(zone: HTMLElement | null): HTMLElement | null {
  const row = zone?.parentElement?.parentElement
  return row && row.hasAttribute('data-lights-away') ? row : null
}

/** Is the pointer (window px) on the strip, or on or by the buttons? */
export async function pointerOnCorner(row: HTMLElement): Promise<boolean> {
  const at = await cursorInWindow()
  if (!at) return false
  // Window px against window px: the page's rectangles are in window px in
  // WebKit 26+ and Chromium, in CSS px in WebKit 17 and 18 (lib/app-zoom.ts).
  const k = appZoom() / boxScale()
  const strip = Array.from(row.children).find((el) => el.hasAttribute('data-desktop-sidebar-top')) as HTMLElement | undefined
  const r = strip?.getBoundingClientRect()
  const drawn: Rect | null = r && r.width > 0 && r.height > 0 ? { left: r.left * k, top: r.top * k, right: r.right * k, bottom: r.bottom * k } : null
  const inset = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--inset-window')) || 0
  const buttons = windowButtonsRect(inset, drawn ? drawn.bottom : 38 * appZoom())
  const p = { x: at.x, y: at.y }
  return nearWindowButtons(p, buttons) || (!!drawn && nearWindowButtons(p, drawn, 0))
}

export function usePeekButtons(ctl: EdgePeekController, zoneRef: RefObject<HTMLElement | null>, mounted: boolean): void {
  // Drawn: the buttons show in the corner, and the corner has its ground.
  useLayoutEffect(() => {
    if (!mounted) return
    const slot = zoneRef.current?.parentElement ?? null
    slot?.setAttribute('data-peek-drawn', '')
    setButtonsPeekShown(true)
    return () => {
      slot?.removeAttribute('data-peek-drawn')
      setButtonsPeekShown(false)
    }
  }, [mounted, zoneRef])

  // Before it closes on its own: is the pointer on the corner?
  useEffect(() => {
    if (!mounted) return
    ctl.setStay(() => {
      const row = awayRow(zoneRef.current)
      return row ? pointerOnCorner(row) : null
    })
    return () => ctl.setStay(null)
  }, [mounted, ctl, zoneRef])
}
