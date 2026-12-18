// Desktop mode's one bar, at the bottom, in place of the top bar. Slice 1
// draws the strip and its three slots; the chrome lane fills them from the
// top bar's own components (left: the page tabs and the server picker;
// middle: the dock; right: the tools cluster) and adds auto-hide and the pin.
//
// The strip is exactly the top bar's height and carries `data-chrome="bar"`,
// so every rule that styles the top bar styles it too; `data-bar-edge`
// flips the edge rules. It stays clear of windows: the canvas ends above it.
// On Windows the window buttons sit at its right end for now (their final
// place is a later slice).

import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { Surface } from '@/components/ui/Surface'
import DesktopChromeRight from '@/components/TopBar/DesktopChromeRight'

export function DesktopBottomBar(): React.JSX.Element {
  return (
    <Surface
      role2="surface"
      data-chrome="bar"
      data-bar-edge="bottom"
      data-desktop-bar=""
      bordered={false}
      className="flex min-w-0 flex-shrink-0 items-center justify-between border-t border-[var(--color-border)] px-3 select-none"
      onMouseDown={titleBarDragOnMouseDown}
      onDoubleClick={titleBarOnDoubleClick}
      onContextMenu={titleBarOnContextMenu}
      style={{ height: TOPBAR_HEIGHT_CSS, minHeight: TOPBAR_HEIGHT_CSS }}
    >
      <div className="flex min-w-0 items-center gap-2" data-desktop-bar-left="" />
      <nav className="flex min-w-0 items-center justify-center gap-1" aria-label="Dock" data-desktop-dock="" />
      <div className="flex min-w-0 items-center justify-end gap-2" data-desktop-bar-right="">
        <DesktopChromeRight />
      </div>
    </Surface>
  )
}
