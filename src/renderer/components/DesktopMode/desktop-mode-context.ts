// Desktop mode: is the window's own room drawn as a desktop? Decided in
// `AgentsShell` from the active workspace's switch and handed to the room
// (`TerminalArea`) through this context; the shell (`Layout`, outside the
// room's provider) gets it as props. Everything else (Focus windows, Home's
// rooms on other servers) reads the default, off, so it is exactly today's.

import { createContext, useContext } from 'react'

export const DesktopModeActiveContext = createContext<boolean>(false)

/** True inside a room that is drawn as a desktop. */
export function useDesktopModeActive(): boolean {
  return useContext(DesktopModeActiveContext)
}
