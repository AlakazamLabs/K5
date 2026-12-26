// The Server view's sidebar kept open: the agents that need you and are
// nowhere else in it (another focus group's), in the same "Needs you" block as
// slid out (joined-agents.ts says who, Sidebar/JoinedPictures.tsx draws it).
//
// While the sidebar is in use nothing in the block comes or goes, so a press
// lands on what it was aimed at: the pointer over it, the keyboard in it, a
// press that began in it (a row being dragged), or a menu or dialog opened
// from it. A pointer anywhere else holds nothing.

import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from 'react'
import { overlayClaims, subscribeOverlayClaims } from '@/lib/browser-overlay'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { useJoinedAgents } from './joined-agents'
import { focusIsVisible } from './focus-visible'
import { HOLD_KINDS } from './peek-hooks'
import { JoinedContext } from './pictures-rail-context'

/** An answered one stays this long at least, nobody using the sidebar. */
export const KEPT_OPEN_LINGER_MS = 1000

/** Where the pointer was last seen in this window (window px). */
let pointer: { x: number; y: number } | null = null
if (typeof window !== 'undefined') {
  window.addEventListener('pointermove', (e) => (pointer = e.pointerType === 'touch' ? null : { x: e.clientX, y: e.clientY }), { capture: true, passive: true })
  window.addEventListener('blur', () => (pointer = null))
}

function useInUse(tile: RefObject<HTMLElement | null>): boolean {
  const [pointerIn, setPointerIn] = useState(false)
  const [keysIn, setKeysIn] = useState(false)
  const [pressed, setPressed] = useState(false)
  const [menu, setMenu] = useState(false)
  const inUse = pointerIn || keysIn || pressed || menu
  const now = useRef(inUse)
  now.current = inUse
  // Put in the place of the slid-out one under a resting pointer: it is in use
  // from its first frame, though no event says so.
  useLayoutEffect(() => {
    const el = tile.current
    if (!el) return
    const at = pointer && document.elementFromPoint?.(pointer.x, pointer.y)
    if (at && el.contains(at)) setPointerIn(true)
    const a = document.activeElement
    if (a && el.contains(a) && focusIsVisible(a)) setKeysIn(true)
  }, [tile])
  useEffect(() => {
    const el = tile.current
    if (!el) return
    const over = (e: PointerEvent): void => setPointerIn(e.pointerType !== 'touch')
    const out = (): void => setPointerIn(false)
    const down = (): void => setPressed(true)
    const up = (): void => setPressed(false)
    const blur = (): void => {
      setPointerIn(false)
      setPressed(false)
    }
    const focus = (e: FocusEvent): void => setKeysIn(focusIsVisible(e.target as Element))
    const unfocus = (e: FocusEvent): void => {
      if (!(e.relatedTarget instanceof Node && el.contains(e.relatedTarget))) setKeysIn(false)
    }
    el.addEventListener('pointermove', over, { passive: true })
    el.addEventListener('pointerleave', out)
    el.addEventListener('pointerdown', down, true)
    el.addEventListener('focusin', focus)
    el.addEventListener('focusout', unfocus)
    window.addEventListener('pointerup', up, true)
    window.addEventListener('pointercancel', up, true)
    window.addEventListener('blur', blur)
    // A menu or dialog that opens while it is in use is its own.
    const seen = new Set(overlayClaims().map((c) => c.id))
    const mine = new Set<unknown>()
    const off = subscribeOverlayClaims(() => {
      const claims = overlayClaims()
      for (const c of claims) {
        if (!seen.has(c.id) && now.current && HOLD_KINDS.has(c.kind)) mine.add(c.id)
        seen.add(c.id)
      }
      for (const id of [...mine]) if (!claims.some((c) => c.id === id)) mine.delete(id)
      setMenu(mine.size > 0)
    })
    return () => {
      el.removeEventListener('pointermove', over)
      el.removeEventListener('pointerleave', out)
      el.removeEventListener('pointerdown', down, true)
      el.removeEventListener('focusin', focus)
      el.removeEventListener('focusout', unfocus)
      window.removeEventListener('pointerup', up, true)
      window.removeEventListener('pointercancel', up, true)
      window.removeEventListener('blur', blur)
      off()
    }
  }, [tile])
  return inUse
}

/** Round the kept-open sidebar's tile. `on`: the Server view. */
export function KeptOpenNeedsYou({ on, tile, children }: { on: boolean; tile: RefObject<HTMLElement | null>; children: ReactNode }): React.JSX.Element {
  const busy = useInUse(tile)
  const joined = useJoinedAgents({ on, busy, still: useReducedMotion(), linger: KEPT_OPEN_LINGER_MS })
  return <JoinedContext.Provider value={on ? joined : null}>{children}</JoinedContext.Provider>
}
