// Where the sidebar is in the shell (Layout.tsx), as against what the store
// says: closing shows the collapsed form at once (it slides the open sidebar
// away itself: `fromOpen`), but opening keeps the collapsed form while it
// slides out over the page (`pinning`); only when it is out does the open
// sidebar take its place (`pinned`), so the page beside gives way once, at
// the end. Collapsed again before then, the collapsed form turns round
// where it is. Under reduced motion it is open at once, as before.

import { useCallback, useState } from 'react'

export type SidebarPhase = 'open' | 'collapsed' | 'opening'

/** The next phase for the store's `collapsed`. */
export function nextSidebarPhase(phase: SidebarPhase, collapsed: boolean, reduced: boolean): SidebarPhase {
  if (collapsed) return 'collapsed'
  if (phase === 'collapsed') return reduced ? 'open' : 'opening'
  return phase
}

export interface SidebarPhaseState {
  /** The collapsed form is drawn (collapsed, or opening to stay). */
  collapsed: boolean
  /** Opening to stay: the collapsed form slides out, then calls `pinned`. */
  pinning: boolean
  pinned: () => void
}

export function useSidebarPhase(collapsed: boolean, reduced: boolean): SidebarPhaseState {
  const [phase, setPhase] = useState<SidebarPhase>(collapsed ? 'collapsed' : 'open')
  const next = nextSidebarPhase(phase, collapsed, reduced)
  // Settled in this render (React's state-from-props pattern), so no frame
  // ever draws the open sidebar in between.
  if (next !== phase) setPhase(next)
  const pinned = useCallback(() => setPhase((p) => (p === 'opening' ? 'open' : p)), [])
  return { collapsed: next !== 'open', pinning: next === 'opening', pinned }
}
