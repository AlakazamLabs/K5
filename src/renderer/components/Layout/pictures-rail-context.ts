// What the collapsed sidebar's parts read inside the pictures rail
// (PicturesRail.tsx): the sidebar there is the real one, and its rows say and
// draw a little more while only their pictures show. Null outside the rail
// (the pinned sidebar, the peek, Settings' lists): nothing changes there.

import { createContext, useContext } from 'react'
import type { JoinedNow } from './joined-agents'

export interface PicturesRailState {
  /** Only the pictures show (false: the sidebar is slid out). */
  slim: boolean
}

export const PicturesRailContext = createContext<PicturesRailState | null>(null)

/** The Server view's sidebar over the page, slid out of its pictures or in from
 *  the edge: the agents there beside the pinned ones while they need you
 *  (joined-agents.ts). Null where there is no such block (kept open, Home). */
export const JoinedContext = createContext<JoinedNow | null>(null)

export function useJoined(): JoinedNow | null {
  return useContext(JoinedContext)
}

export function usePicturesRail(): PicturesRailState | null {
  return useContext(PicturesRailContext)
}
