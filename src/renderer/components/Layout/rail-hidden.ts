// The collapsed sidebar is hidden: nothing is drawn at the left (Layout sets
// it), so the bars show their "Show sidebar" button (ShowSidebarButton.tsx),
// the one visible way back on every system and in the browser. As pictures,
// the rail has that button itself. Outside Layout (other pages' own bars) it
// is false.

import { createContext, useContext } from 'react'

export const RailHiddenContext = createContext(false)

export function useRailHidden(): boolean {
  return useContext(RailHiddenContext)
}
