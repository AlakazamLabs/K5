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

/** Desktop mode for the room and for the shell, from `AgentsShell`'s facts.
 *  The room follows the active workspace's switch alone (so nothing that
 *  covers it swaps its body); the shell takes it only while the room is on
 *  screen (never over Home's empty state, another server's room or a chat). */
export function desktopModeFor(input: { hasRoom: boolean; switchOn: boolean; roomShown: boolean }): { room: boolean; shell: boolean } {
  const room = input.hasRoom && input.switchOn
  return { room, shell: room && input.roomShown }
}
