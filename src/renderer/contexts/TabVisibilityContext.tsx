import { createContext, useContext, useEffect, useRef, type RefObject } from 'react'
import { dialOrderChanged } from '@/lib/dial-order'

/**
 * True when the component's enclosing tab (and, if nested, its enclosing
 * pane item) is currently visible to the user. Retained-view components
 * (CodeMirror, xterm) use this to re-measure on show — they can mount
 * while hidden (parent is display:none), but must measure against real
 * dimensions once visible.
 *
 * Default is `true` for components rendered outside any tab wrapper
 * (e.g., Settings, modals, sidebars) — they're always visible.
 */
export const TabVisibilityContext = createContext<boolean>(true)

/**
 * False when a full-page overlay (Projects / Feedback / Wiki) covers the
 * Agents shell. Default true so dashboard / feedback terminals stay live.
 * Agents TerminalArea + pinned-chat retainer sit under a provider that
 * follows `page === 'agents'` so those sockets drop while Projects is
 * open — leaving Projects then redials one-at-a-time instead of stacking
 * Agents + dashboard grids and ripping the dashboard sockets out at once.
 */
export const PageLiveContext = createContext<boolean>(true)

export function usePageLive(): boolean {
  return useContext(PageLiveContext)
}

export function useIsTabVisible(): boolean {
  const tab = useContext(TabVisibilityContext)
  const page = useContext(PageLiveContext)
  return tab && page
}

/** The same, for something that asks later (a socket waiting its turn), and
 *  it is asked again as this comes on screen: from another tab or agent, or
 *  back from Home, Projects or Settings. */
export function useOnScreenRef(): RefObject<boolean> {
  const onScreen = useIsTabVisible()
  const ref = useRef(onScreen)
  ref.current = onScreen
  useEffect(() => {
    if (onScreen) dialOrderChanged()
  }, [onScreen])
  return ref
}

/**
 * Desktop mode (0363): false for every window but the focused one on this
 * client's desktop. Several windows can be visible at once there, so what
 * only the window a person works in should do (mark its session viewed,
 * take the keyboard on show) also asks this. Default true: outside a
 * desktop the visible tab is the one in front.
 */
export const FrontWindowContext = createContext<boolean>(true)

export function useIsFrontWindow(): boolean {
  return useContext(FrontWindowContext)
}

/**
 * Desktop mode: may this window's terminals hold a WebGL surface? Each live
 * surface costs a GPU context, and a desktop can show many windows at once,
 * so only the topmost few visible windows get one; the rest draw their
 * terminals with the DOM painter (live text, no context) until they come
 * up. Default true: outside a desktop only the visible tab draws.
 */
export const DesktopGlSlotContext = createContext<boolean>(true)

export function useDesktopGlSlot(): boolean {
  return useContext(DesktopGlSlotContext)
}

/**
 * Desktop mode: is any window above this one over part of it? A browser
 * page is a native view that would paint over the window above it, so an
 * overlapped page shows a still picture of itself, and goes live again when
 * nothing covers it. Default false: outside a desktop nothing overlaps a tab.
 */
export const DesktopWindowOverlappedContext = createContext<boolean>(false)

export function useDesktopWindowOverlapped(): boolean {
  return useContext(DesktopWindowOverlappedContext)
}
