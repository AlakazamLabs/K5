// Desktop mode: where the window's own buttons go, per system
// (`desktop-lights.css` places them on the shell's grid).
//
//   - macOS: the red, yellow and green buttons sit in the sidebar's top,
//     inside its tile (the nav runs to the window's top and this strip lies
//     over it). The strip says so to the lights' controller, which moves the
//     native buttons in from the tile's corner (`desktopLightsNudge`), only
//     while the desktop is on screen (parked under Settings, Zen or another
//     page, the lights go back to where that page has them). The strip is
//     also a handle to drag the window.
//   - Linux: the square buttons in the same place.
//   - Windows: minimise, maximise and close keep the top right, where they
//     live today, in a slim drag strip across the top of the desktop.
//   - The web: no window buttons, nothing drawn.

import { useEffect } from 'react'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { getDesktopChrome } from '@/lib/desktop-chrome'
import { setDesktopLights } from '@/lib/desktop-mode/desktop-lights'
import { useDesktopOnScreen } from '@/lib/desktop-mode/on-screen'
import TrafficLightSpacer from '@/components/TopBar/TrafficLightSpacer'
import LinuxStoplights from '@/components/TopBar/LinuxStoplights'
import WindowControls from '@/components/TopBar/WindowControls'
import './desktop-lights.css'

const DRAG = {
  onMouseDown: titleBarDragOnMouseDown,
  onDoubleClick: titleBarOnDoubleClick,
  onContextMenu: titleBarOnContextMenu,
}

/** Where the window's buttons go on this system: above the sidebar (macOS,
 *  Linux), in a strip at the top right (Windows), or nowhere (the web).
 *  `Layout` puts it on the shell (`data-lights`), so the grid places the
 *  pieces without asking which children are there. */
export function desktopLightsPlace(): 'sidebar' | 'strip' | undefined {
  const chrome = getDesktopChrome()
  if (chrome.windowControls) return 'strip'
  if (chrome.trafficLightSpacer || chrome.linuxStoplights) return 'sidebar'
  return undefined
}

/** The window's buttons in Desktop mode (see above). */
export function DesktopSidebarTop(): React.JSX.Element | null {
  const chrome = getDesktopChrome()
  const mac = chrome.trafficLightSpacer
  const onScreen = useDesktopOnScreen()
  useEffect(() => {
    if (!mac || !onScreen) return
    setDesktopLights(true)
    return () => setDesktopLights(false)
  }, [mac, onScreen])

  if (chrome.windowControls) {
    return (
      <div
        className="flex min-w-0 flex-shrink-0 items-center justify-end select-none"
        style={{ height: TOPBAR_HEIGHT_CSS, minHeight: TOPBAR_HEIGHT_CSS }}
        data-desktop-window-strip=""
        {...DRAG}
      >
        <WindowControls />
      </div>
    )
  }
  if (!mac && !chrome.linuxStoplights) return null
  return (
    <div
      className="flex flex-shrink-0 items-center px-3 select-none"
      style={{ height: TOPBAR_HEIGHT_CSS, minHeight: TOPBAR_HEIGHT_CSS }}
      data-desktop-sidebar-top=""
      data-stoplight-spacer={mac ? '' : undefined}
      {...DRAG}
    >
      {mac ? <TrafficLightSpacer /> : <LinuxStoplights />}
    </div>
  )
}
