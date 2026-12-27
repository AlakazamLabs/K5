// Desktop mode's one bar, at the bottom, in place of the top bar.
//
//   - The strip: exactly the top bar's height, with the top bar's own items,
//     drawn by the same components (`TopBarLeftCluster`, `TopBarRightCluster`
//     in TopBar.tsx; never a copy): the page tabs with the server picker on
//     the left; usage, the tools and the profile on the right. The window
//     buttons aren't here: they sit above the sidebar. Overview's button
//     sits before the right cluster. The centre title
//     isn't either: the dock has the middle, and the sidebar's selected row
//     and each window's title say where you are. Too narrow for both groups,
//     they give way a step at a time, as Settings' bar does (`top-bar-fit.ts`).
//   - The dock (`DesktopDockHost`), in the middle. It rises above the strip
//     while it shows and hides back to the strip; pinned, it stays and the
//     bar keeps its room, so windows never sit under it. It keeps to what is
//     free between the two clusters (`app-bar-room.ts`); without the room it
//     has a row of its own above them while pinned.
//
// The bar carries `data-chrome="bar"`, so every rule that styles the top bar
// styles it too; `data-bar-edge` marks the edge rules. It stays clear of
// windows: the canvas ends above it. The window buttons are never in it:
// macOS and Linux have them above the sidebar, Windows at the top right
// (`DesktopSidebarTop`).

import { useLayoutEffect } from 'react'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { watchAppBarRoom } from '@/lib/desktop-mode/app-bar-room'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { Surface } from '@/components/ui/Surface'
import { TopBarLeftCluster, TopBarRightCluster } from '@/components/TopBar/TopBar'
import { useTopBarFit } from '@/components/TopBar/top-bar-fit'
import { DesktopDockHost } from './DesktopDockHost'
import { DesktopOverviewControl } from './DesktopOverview'
import { useWindowDesktop } from './window-desktop'
import { useDesktopState } from '@/stores/desktop-mode'
import { usePageViewStore } from '@/stores/page-view'
import './desktop-bar.css'

export function DesktopBottomBar(): React.JSX.Element {
  // Pinned: the bar keeps the dock's room (desktop-bar.css). An attribute on
  // the bar itself, never a :has() over its children.
  const pinned = useDesktopState(useWindowDesktop().key).dockPinned
  // Home hides the server picker's trigger, as the top bar does.
  const onHome = usePageViewStore((s) => s.page === 'home')
  const fit = useTopBarFit()
  const { left, right } = fit
  useLayoutEffect(() => {
    const bar = left.current?.closest<HTMLElement>('[data-desktop-bar]')
    return bar && left.current && right.current ? watchAppBarRoom(bar, left.current, right.current) : undefined
  }, [left, right])
  return (
    <Surface
      role2="surface"
      data-chrome="bar"
      data-bar-edge="bottom"
      data-desktop-bar=""
      data-dock-pinned={pinned ? '' : undefined}
      bordered={false}
      className="relative flex min-w-0 flex-shrink-0 flex-col justify-end border-t border-[var(--color-border)] select-none"
      onMouseDown={titleBarDragOnMouseDown}
      onDoubleClick={titleBarOnDoubleClick}
      onContextMenu={titleBarOnContextMenu}
      style={{ minHeight: TOPBAR_HEIGHT_CSS, '--dm-strip-h': TOPBAR_HEIGHT_CSS } as React.CSSProperties}
    >
      <DesktopDockHost />
      <div
        ref={fit.bar}
        className="flex min-w-0 items-center justify-between px-3"
        data-desktop-bar-strip=""
        style={{ height: TOPBAR_HEIGHT_CSS, minHeight: TOPBAR_HEIGHT_CSS }}
      >
        <div ref={fit.left} className="flex min-w-0 items-center" data-desktop-bar-left="">
          <TopBarLeftCluster osChrome={false} onHome={onHome} />
        </div>
        <div ref={fit.right} className="flex flex-shrink-0 items-center justify-end gap-1" data-desktop-bar-right="">
          <DesktopOverviewControl />
          <TopBarRightCluster windowControls={false} />
        </div>
      </div>
    </Surface>
  )
}
