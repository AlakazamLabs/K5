// The collapsed sidebar is hidden: nothing is drawn at the left (Layout sets
// it). The way back is the edge (the pointer) and its handle (the keyboard
// and screen readers, EdgePeek.tsx); where no input can hover, the bars show
// their "Show sidebar" button too (ShowSidebarButton.tsx). As pictures, the
// rail has that button itself. Outside Layout (other pages' own bars) it is
// false.

import { createContext, useContext } from 'react'

export const RailHiddenContext = createContext(false)

export function useRailHidden(): boolean {
  return useContext(RailHiddenContext)
}
