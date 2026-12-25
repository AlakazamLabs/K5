// The view's collapsed sidebar draws no rail right now (Layout sets it): the
// bars show their "Show sidebar" button then (ShowSidebarButton.tsx), the one
// visible way back on every system and in the browser. Outside Layout (other
// pages' own bars) it is false.

import { createContext, useContext } from 'react'

export const RailHiddenContext = createContext(false)

export function useRailHidden(): boolean {
  return useContext(RailHiddenContext)
}
