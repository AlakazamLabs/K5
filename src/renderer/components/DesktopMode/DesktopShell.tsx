// Desktop mode's shell (0363, experimental): `Layout` with the mode on. No
// top bar; the window buttons in the top left corner and the sidebar under
// them; the room (the desktop) beside it, the full height; one bar at the
// bottom. The
// side drawers aren't drawn: they become dock apps (a later slice).
//
// `Layout` keeps the SAME element tree in both shells and only swaps the
// content row's class and the pieces around the room (`desktop-mode.css`
// places them on a grid). So the shell changing (a page or a chat covering
// the room, Home's empty state) never remounts the sidebar or the room's
// wrapper: the sidebar keeps its scroll, the room keeps its tabs. Turning
// the switch itself on or off does remount the room's tab bodies once
// (`TerminalArea` swaps its columns for the desktop): terminals reconnect
// and pages reload, as the setting's own words say. The voice call's band
// and `[data-call-tile-area]` are the same elements as today.

import { desktopLightsPlace } from './DesktopWindowButtons'
import { getDesktopChrome } from '@/lib/desktop-chrome'
import './desktop-mode.css'

export { DesktopBottomBar } from './DesktopBottomBar'
/** The window's own buttons: in the window's top left corner, above the
 *  sidebar, on macOS and Linux; at the top right on Windows; none on the web
 *  (DesktopWindowButtons.tsx). */
export { DesktopSidebarTop, desktopLightsPlace } from './DesktopWindowButtons'

/** The content row's class with the mode on (the grid is in the CSS). */
export const DESKTOP_ROW_CLASS = 'flex-1 overflow-hidden gap-[var(--gap-pane)]'

/** Is there a strip above the sidebar on this platform (macOS's traffic
 *  lights, Linux's buttons)? Layout marks the shell with it, so the grid
 *  needs no `:has()`. */
export function hasDesktopSidebarTop(): boolean {
  return desktopLightsPlace() === 'sidebar'
}

/** Do the window's buttons go with the Hidden sidebar on this platform
 *  (macOS's native ones: they hide while it is away)? Linux's own keep their
 *  strip, Windows' their top right. Layout marks the shell with it
 *  (`data-lights-away`). */
export function desktopLightsAway(): boolean {
  return getDesktopChrome().trafficLightSpacer
}
