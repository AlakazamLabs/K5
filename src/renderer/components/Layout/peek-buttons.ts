// The Hidden sidebar and Desktop mode's window buttons (macOS): while the
// sidebar is slid in, the buttons show in the corner above it
// (lib/desktop-mode/window-buttons.ts), and the slot says it is drawn
// (`data-peek-drawn`, for the corner's own ground: desktop-lights.css).
//
// The pointer going from the sidebar onto the native buttons leaves the page
// with no event after it: the sidebar would close under the pointer and the
// buttons with it. So while the pointer's last known place is on the
// buttons' rectangle or borders it (window px, at the current app zoom: the
// buttons don't zoom), a hold keeps the sidebar open. A pointer event from
// anywhere else in the page lets go; Esc, a click on the page and the window
// losing focus close it as always. Leaving the window through the buttons
// keeps it open: the right side to err on.

import { useEffect, useLayoutEffect, type RefObject } from 'react'
import type { EdgePeekController } from './edge-peek'
import { nearWindowButtons, setButtonsPeekShown, windowButtonsRect } from '@/lib/desktop-mode/window-buttons'

/** The hold the buttons' rectangle sets. */
export const HOLD_BUTTONS = 'buttons'

/** The shell's buttons strip (window px) while the buttons go with the
 *  sidebar, else null. */
function buttonsRect(zone: HTMLElement | null): ReturnType<typeof windowButtonsRect> | null {
  const row = zone?.parentElement?.parentElement
  if (!row || !row.hasAttribute('data-lights-away')) return null
  const strip = Array.from(row.children).find((el) => el.hasAttribute('data-desktop-sidebar-top')) as HTMLElement | undefined
  const inset = parseFloat(getComputedStyle(document.documentElement).getPropertyValue('--inset-window')) || 0
  const bottom = strip ? strip.getBoundingClientRect().bottom : 0
  return windowButtonsRect(inset, bottom > 0 ? bottom : 38 * ((window as { __k2Zoom?: number }).__k2Zoom ?? 1))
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

  // The pointer on or by the buttons holds it open.
  useEffect(() => {
    if (!mounted) return
    const onMove = (e: PointerEvent): void => {
      if (e.pointerType === 'touch') return
      const rect = buttonsRect(zoneRef.current)
      ctl.hold(HOLD_BUTTONS, !!rect && nearWindowButtons({ x: e.clientX, y: e.clientY }, rect))
    }
    window.addEventListener('pointermove', onMove, { capture: true, passive: true })
    return () => {
      window.removeEventListener('pointermove', onMove, { capture: true })
      ctl.hold(HOLD_BUTTONS, false)
    }
  }, [mounted, ctl, zoneRef])
}
