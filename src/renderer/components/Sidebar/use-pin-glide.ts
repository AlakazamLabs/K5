// "Show sidebar" pressed while the Server view's sidebar lies over the page:
// it is drawn anew, open for good, with one row less at its top and a lower
// foot, so its lists stand higher and Active lower. They glide there from
// where they were, instead of jumping. Not with reduced motion, nor when it
// opens any other way (nothing was on screen to come from).

import { useLayoutEffect, type RefObject } from 'react'
import { mediumMotionTiming } from '@/lib/motion-timing'

/** What moves: the lists and what stands between them, and Active. */
const PARTS = ['[data-nav-section-body], [data-rail-joined], [data-nav-picker-row], [data-agents-nav-list]', '[data-active-bar]'] as const
/** Where each part is measured. */
const MARKS = ['[data-project-id]', '[data-active-bar]'] as const
/** Longer ago than this (ms) it isn't the same press. */
const SAME_PRESS_MS = 200

let left: { at: number; tops: Array<number | null> } | null = null

function tops(root: HTMLElement): Array<number | null> {
  return MARKS.map((m) => {
    const r = root.querySelector(m)?.getBoundingClientRect()
    return r && r.height > 0 ? r.top : null
  })
}

/** `over`: it lies over the page now. */
export function usePinGlide(root: RefObject<HTMLElement | null>, over: boolean, reduced: boolean): void {
  useLayoutEffect(() => {
    const el = root.current
    if (!el) return
    if (over) {
      // On its way out: where things are.
      return () => {
        left = { at: performance.now(), tops: tops(el) }
      }
    }
    const from = left
    left = null
    if (!from || reduced || performance.now() - from.at > SAME_PRESS_MS || typeof el.animate !== 'function') return
    const now = tops(el)
    PARTS.forEach((sel, i) => {
      const [was, is] = [from.tops[i], now[i]]
      if (was === null || is === null || Math.abs(was - is) < 1) return
      for (const part of Array.from(el.querySelectorAll(sel))) {
        // One inside another moves with it.
        if (part.parentElement?.closest(sel)) continue
        part.animate([{ transform: `translateY(${was - is}px)` }, { transform: 'none' }], mediumMotionTiming())
      }
    })
    return undefined
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [over])
}
