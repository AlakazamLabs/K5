// The sidebar opening, closing or changing width moves what sits beside it.
// A drawer keeps its own width as it is pushed along (AnimatedDrawer's inner
// box), and so can a Desktop window held at its smallest size, so their
// docks' ResizeObservers hear nothing. A Browser page in one is a native view
// placed by its dock's box: left where it was, it lies over the sidebar's
// right edge, and on macOS a press there goes to the page, never to the
// resize edge. So each such change tells every page to place itself again,
// as a Desktop window moved by its title bar does:
//   - at most once a frame (a drag on the edge changes the width on every
//     pointer move; each page then coalesces again to one placement a frame,
//     and the underlay to one PageLayers set a frame for all of them);
//   - and once more when the width has settled, after the slow motion's
//     duration (the setup checklist's floor animates the width; a motion
//     that ends there ends at the place that last announcement measures).

import { useEffect, useLayoutEffect, useRef } from 'react'
import { announceDesktopWindowMoved } from '@/lib/desktop-mode/window-moved'
import { slowMotionTiming } from '@/lib/motion-timing'

/** After the motion: a little past its end, so the last frame has landed. */
export const SIDEBAR_SETTLE_EXTRA_MS = 50

export interface SidebarMoveTimers {
  raf: (fn: () => void) => unknown
  cancelRaf: (handle: unknown) => void
  setTimer: (fn: () => void, ms: number) => unknown
  clearTimer: (handle: unknown) => void
  settleMs: () => number
}

const defaultTimers: SidebarMoveTimers = {
  raf: (fn) => (typeof requestAnimationFrame === 'function' ? requestAnimationFrame(() => fn()) : setTimeout(fn, 16)),
  cancelRaf: (h) => (typeof cancelAnimationFrame === 'function' ? cancelAnimationFrame(h as number) : clearTimeout(h as ReturnType<typeof setTimeout>)),
  setTimer: (fn, ms) => setTimeout(fn, ms),
  clearTimer: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
  settleMs: () => slowMotionTiming().duration + SIDEBAR_SETTLE_EXTRA_MS,
}

export function useSidebarMovesPages(collapsed: boolean, width: number, timers: SidebarMoveTimers = defaultTimers): void {
  const last = useRef<{ collapsed: boolean; width: number } | null>(null)
  const frame = useRef<unknown>(null)
  const settle = useRef<unknown>(null)
  const t = useRef(timers)
  t.current = timers

  useLayoutEffect(() => {
    const was = last.current
    last.current = { collapsed, width }
    if (!was || (was.collapsed === collapsed && was.width === width)) return
    const tm = t.current
    if (frame.current === null) {
      frame.current = tm.raf(() => {
        frame.current = null
        announceDesktopWindowMoved()
      })
    }
    if (settle.current !== null) tm.clearTimer(settle.current)
    settle.current = tm.setTimer(() => {
      settle.current = null
      announceDesktopWindowMoved()
    }, tm.settleMs())
  }, [collapsed, width])

  useEffect(
    () => () => {
      if (frame.current !== null) t.current.cancelRaf(frame.current)
      if (settle.current !== null) t.current.clearTimer(settle.current)
    },
    [],
  )
}
