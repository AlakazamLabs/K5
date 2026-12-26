// Desktop mode: where the window's own buttons go, per system
// (`desktop-lights.css` places them on the shell's grid).
//
//   - macOS: the red, yellow and green buttons stand in the window's top
//     left corner, on the window's own ground, above the sidebar's tile (in
//     this strip, as tall as the top bar), where the top bar has them
//     outside Desktop mode: the same native place in both. The strip, and
//     its ground up to the buttons' corner, is a handle to drag the window.
//     With the sidebar collapsed and Hidden, the buttons go with it: hidden
//     while it is away (and the strip with them), back in the corner above
//     it while it is slid in (lib/desktop-mode/window-buttons.ts). The
//     strip says when the desktop is on screen and the sidebar away.
//   - Linux: the square buttons in the same place.
//   - Windows: minimise, maximise and close keep the top right, where they
//     live today, in a slim drag strip across the top of the desktop.
//   - The web: no window buttons, nothing drawn.

import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { useEffect } from 'react'
import { getDesktopChrome } from '@/lib/desktop-chrome'
import { startMacFullscreenWatch } from '@/lib/mac-fullscreen'
import { setButtonsDesktop, setButtonsSidebarAway } from '@/lib/desktop-mode/window-buttons'
import { useDesktopOnScreen } from '@/lib/desktop-mode/on-screen'
import { useRailHidden } from '@/components/Layout/rail-hidden'
import { useDesktopOverviewStore } from './DesktopOverview'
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
  // macOS full screen takes the buttons: the strip goes and the sidebar and
  // the desktop take the top (lib/mac-fullscreen.ts, desktop-lights.css).
  useEffect(() => startMacFullscreenWatch(), [])
  // The buttons go with the Hidden sidebar only while this desktop is really
  // in front: under Settings, another page or Overview they are back.
  const onScreen = useDesktopOnScreen()
  const overview = useDesktopOverviewStore((s) => s.open)
  const front = mac && onScreen && !overview
  const away = useRailHidden()
  useEffect(() => {
    if (!front) return
    setButtonsDesktop(true)
    return () => setButtonsDesktop(false)
  }, [front])
  useEffect(() => {
    if (!front || !away) return
    setButtonsSidebarAway(true)
    return () => setButtonsSidebarAway(false)
  }, [front, away])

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
