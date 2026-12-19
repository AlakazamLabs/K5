// Desktop mode's shell (0363, experimental): `Layout` with the mode on. No
// top bar; the sidebar on the left with the window buttons in a strip above
// it; the room (the desktop) beside it, the full height; one bar at the
// bottom. The side drawers aren't drawn: they become dock apps (a later
// slice).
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

import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { getDesktopChrome } from '@/lib/desktop-chrome'
import TrafficLightSpacer from '@/components/TopBar/TrafficLightSpacer'
import LinuxStoplights from '@/components/TopBar/LinuxStoplights'
import './desktop-mode.css'

export { DesktopBottomBar } from './DesktopBottomBar'

/** The content row's class with the mode on (the grid is in the CSS). */
export const DESKTOP_ROW_CLASS = 'flex-1 overflow-hidden gap-[var(--gap-pane)]'

/** Is there a strip above the sidebar on this platform (macOS's traffic
 *  lights, Linux's buttons)? Layout marks the shell with it, so the grid
 *  needs no `:has()`. */
export function hasDesktopSidebarTop(): boolean {
  const chrome = getDesktopChrome()
  return chrome.trafficLightSpacer || chrome.linuxStoplights
}

/** The strip above the sidebar: the macOS traffic lights' place (the native
 *  inset is unchanged: they sit where the top bar's left end was) or the
 *  Linux buttons, and a handle to drag the window. Nothing on the web. */
export function DesktopSidebarTop(): React.JSX.Element | null {
  const chrome = getDesktopChrome()
  if (!chrome.trafficLightSpacer && !chrome.linuxStoplights) return null
  return (
    <div
      className="flex flex-shrink-0 items-center px-3 select-none"
      style={{ height: TOPBAR_HEIGHT_CSS, minHeight: TOPBAR_HEIGHT_CSS }}
      onMouseDown={titleBarDragOnMouseDown}
      onDoubleClick={titleBarOnDoubleClick}
      onContextMenu={titleBarOnContextMenu}
      data-desktop-sidebar-top=""
      data-stoplight-spacer={chrome.trafficLightSpacer ? '' : undefined}
    >
      {chrome.trafficLightSpacer ? <TrafficLightSpacer /> : <LinuxStoplights />}
    </div>
  )
}
