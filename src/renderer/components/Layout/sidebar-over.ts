// Whether what is drawn of the sidebar lies over the page: slid out of its
// pictures, or peeking from the edge. Not what the store says: opened for good,
// the store says so at once, while the collapsed form still slides out
// (sidebar-phase.ts), and until it is out it keeps the top row it has there.

import { createContext, useContext } from 'react'
import { useSidebarStore } from '@/stores/sidebar'

/** Set by the shell (Layout.tsx); null outside it. */
export const SidebarOverContext = createContext<boolean | null>(null)

export function useSidebarOver(): boolean {
  const collapsed = useSidebarStore((s) => s.isCollapsed)
  return useContext(SidebarOverContext) ?? collapsed
}
