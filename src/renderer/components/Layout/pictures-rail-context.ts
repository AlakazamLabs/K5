// What the collapsed sidebar's parts read inside the pictures rail
// (PicturesRail.tsx): the sidebar there is the real one, and its rows say and
// draw a little more while only their pictures show. Null outside the rail
// (the pinned sidebar, the peek, Settings' lists): nothing changes there.

import { createContext, useContext } from 'react'
import type { JoinedNow } from './joined-agents'

export interface PicturesRailState {
  /** Only the pictures show (false: the sidebar is slid out). */
  slim: boolean
  /** The Server view: the agents there beside the pinned ones while they need
   *  you (joined-agents.ts). */
  joined?: JoinedNow
}

export const PicturesRailContext = createContext<PicturesRailState | null>(null)

export function usePicturesRail(): PicturesRailState | null {
  return useContext(PicturesRailContext)
}
