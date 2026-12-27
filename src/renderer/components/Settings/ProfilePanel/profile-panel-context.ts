// What a profile panel page can ask of the panel around it.

import { createContext, useContext } from 'react'

export interface ProfilePanelActions {
  /** The window's own server, by name ("This computer" for this one). */
  serverName: string
  /** Close the panel (focus goes back to the avatar). */
  close(): void
  /** Close the panel and open today's Settings, for the window's server. */
  openServerSettings(): void
  /** A page showing a step of its own (one server's agents): `back` runs for
   *  Esc before the panel closes, and for a press on the open page's own row.
   *  Returns the unregister. */
  onStepBack(back: () => void): () => void
}

export const ProfilePanelContext = createContext<ProfilePanelActions | null>(null)

/** The mark for a page's scroller at the panel's right edge: its bar begins
 *  below the panel's × (globals.css, .pane-edge-scroll). Settings shows some of
 *  the same pages with no × over them: no mark there, and the usual bar. */
export function usePaneEdgeScroll(): string {
  return useContext(ProfilePanelContext) ? 'pane-edge-scroll ' : ''
}

export function useProfilePanel(): ProfilePanelActions {
  const ctx = useContext(ProfilePanelContext)
  if (!ctx) throw new Error('useProfilePanel outside the profile panel')
  return ctx
}
