import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import TopBar from '../TopBar/TopBar'
import type { TopBarRemoteServer } from '../TopBar/TopBarTitle'
import IconRail from '../Sidebar/IconRail'
import { NavTile } from './NavTile'
import { useSidebarDisplayWidth, useSidebarStore } from '../../stores/sidebar'
import { usePanelsStore } from '../../stores/panels'
import AnimatedDrawer from './AnimatedDrawer'
import { useSidebarFloorMotion } from './sidebar-floor-motion'
import { useSidebarMovesPages } from './sidebar-moves-pages'
import { useFirstChildWidth } from './first-child-width'
import { GapEdgeLayer } from './GapEdge'
import { EdgePeek } from './EdgePeek'
import { RailHiddenContext } from './rail-hidden'
import { RoomCallBand } from '@/components/Voice/CallPlace'
import { DESKTOP_ROW_CLASS, DesktopBottomBar, DesktopSidebarTop, desktopLightsPlace, hasDesktopSidebarTop } from '@/components/DesktopMode/DesktopShell'
import { DesktopRailTiles, DesktopSidebarTiles } from '@/components/DesktopMode/DesktopSidebarTiles'
import { TILE_OPEN_EXTRA_PX } from '@/lib/desktop-mode/sidebar-tiles'
import { useSidebarTilesExtraStore } from '@/stores/sidebar-tiles-extra'

interface LayoutProps {
  /** Content for the primary sidebar (projects list) — shown when expanded */
  sidebar?: ReactNode
  /** Collapsed-sidebar rail. Defaults to the workspaces IconRail; Home
   *  passes its roster rail (same chrome, Home rows). */
  rail?: ReactNode
  /** Content for the left auxiliary panel */
  leftPanel?: ReactNode
  /** Content for the right auxiliary panel */
  rightPanel?: ReactNode
  /** Main content area (terminal) */
  children: ReactNode
  /** Project name shown in TopBar */
  projectName?: string
  /** Workspace name shown in TopBar */
  workspaceName?: string
  /** Home: the other server the shown agent is on (TopBar centre). */
  remoteServer?: TopBarRemoteServer
  /** The workspace's "Desktop mode" switch (0363). `AgentsShell` decides it:
   *  this component sits outside the room's provider. */
  desktopMode?: boolean
  /** The window's own workspace room fills the main area (not another
   *  server's room, a chat or a Grok Bot). Desktop mode needs both. */
  isWorkspaceRoom?: boolean
  /** Desktop mode draws the agents as tiles in place of the sidebar and
   *  rail: the Agents view's only. Home keeps its own sidebar and rail.
   *  Unset: tiles only when no page rail is given. */
  sidebarTiles?: boolean
  /** The person's agents view for that sidebar (lib/agents-view.ts): true
   *  tiles, false the list, with or without Desktop mode. Unset (never
   *  chosen): Desktop mode decides, as above. */
  tilesChosen?: boolean | null
  /** Home's own sidebar draws tiles (the open default width grows as the
   *  Server view's tiles do). */
  homeTiles?: boolean
  /** Collapsed, the view draws no rail: the open sidebar peeks from the
   *  window's left edge (EdgePeek.tsx; per view in edge-peek.ts). */
  edgePeek?: boolean
}

export default function Layout({
  sidebar,
  rail,
  leftPanel,
  rightPanel,
  children,
  projectName,
  workspaceName,
  remoteServer,
  desktopMode = false,
  isWorkspaceRoom = false,
  sidebarTiles = rail === undefined,
  tilesChosen = null,
  homeTiles = false,
  edgePeek = false
}: LayoutProps): React.JSX.Element {
  // The saved width, raised to the setup checklist's floor while it shows.
  const sidebarWidth = useSidebarDisplayWidth()
  const sidebarRef = useRef<HTMLDivElement>(null)
  const isCollapsed = useSidebarStore((s) => s.isCollapsed)
  const railHidden = isCollapsed && edgePeek
  // The resize edges' layer, over the row (GapEdge).
  const [edgeLayer, setEdgeLayer] = useState<HTMLDivElement | null>(null)
  // Browser pages beside it are placed again when it opens, closes or resizes;
  // collapsed, when the rail's own width changes (48px, or the tiles rail's
  // wider column: tiles on or off, Home or Server view).
  const rowRef = useRef<HTMLDivElement>(null)
  const railWidth = useFirstChildWidth(rowRef, isCollapsed)
  useSidebarMovesPages(isCollapsed, isCollapsed ? railWidth : sidebarWidth)

  const leftPanelOpen = usePanelsStore((s) => s.leftPanelOpen)
  const rightPanelOpen = usePanelsStore((s) => s.rightPanelOpen)
  // Desktop mode keeps this element tree and moves pieces by placement only
  // (DesktopShell.tsx), so the room and the sidebar never remount when it
  // turns on or off. With it off, every element and attribute is today's.
  const desktop = desktopMode && isWorkspaceRoom
  const tiles = sidebarTiles && (tilesChosen ?? desktop)
  // Tiles a tiny bit larger: the default width is TILE_OPEN_EXTRA_PX wider
  // while the open sidebar draws tiles (the store's default, so a drag
  // starts from it); a width the person dragged is theirs.
  const tilesExtra = tiles || homeTiles ? TILE_OPEN_EXTRA_PX : 0
  useLayoutEffect(() => {
    useSidebarTilesExtraStore.getState().set(tilesExtra)
  }, [tilesExtra])
  // Moves to and from the checklist's floor with the list's fold (not at boot or on a drag).
  useSidebarFloorMotion(sidebarRef, sidebarWidth)

  // App shell — ST3: window inset + canvas layer (both flush/0 in Terminal)
  return (
    // The bars show "Show sidebar" while the rail is hidden (rail-hidden.ts).
    <RailHiddenContext.Provider value={railHidden}>
    <div className="flex h-full w-full flex-col overflow-hidden bg-[var(--color-bg-canvas)] p-[var(--inset-window)]">
      {/* TopBar (Desktop mode: the bar is at the bottom instead) */}
      {desktop ? null : (
        <TopBar
          projectName={projectName}
          workspaceName={workspaceName}
          remoteServer={remoteServer}
        />
      )}

      {/* Content area — ST3: sidebar | panes gap (0 in Terminal) */}
      <div
        ref={rowRef}
        className={`relative ${desktop ? DESKTOP_ROW_CLASS : 'flex flex-1 overflow-hidden gap-[var(--gap-pane)]'}`}
        data-desktop-shell={desktop ? '' : undefined}
        data-sidebar-top={desktop && hasDesktopSidebarTop() ? '' : undefined}
        data-lights={desktop ? desktopLightsPlace() : undefined}
        data-rail-hidden={railHidden ? '' : undefined}
      >
        <GapEdgeLayer value={edgeLayer}>
        {/* Primary sidebar: icon rail (always) + expanded panel (when not collapsed) */}
        {railHidden ? (
          // No rail: the open sidebar peeks from the edge, over the page.
          <EdgePeek width={sidebarWidth}>{tiles ? <DesktopSidebarTiles /> : sidebar}</EdgePeek>
        ) : isCollapsed ? (
          // Desktop mode on Agents: the agents as tiles (DesktopSidebarTiles.tsx).
          tiles ? <DesktopRailTiles /> : (rail ?? <IconRail />)
        ) : (
          <>
            {/* The Sidebar's painted surface — Sidebar.tsx's own root is
                transparent; this wrapper is the chrome container Glass
                paints with material (the Projects nav wears it too). */}
            <NavTile ref={sidebarRef} style={{ width: sidebarWidth }}>
              {tiles ? <DesktopSidebarTiles /> : sidebar}
            </NavTile>
          </>
        )}

        {/* Left auxiliary panel (tabbed) */}
        {!desktop && leftPanel && (
          <AnimatedDrawer open={leftPanelOpen} side="left">
            {leftPanel}
          </AnimatedDrawer>
        )}

        {/* Main content (terminal) */}
        {/* A voice room call's stage sits at the top of the content, the page under it; the floating call tile's corners are this area's. */}
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden" data-call-tile-area="">
          <RoomCallBand />
          <div className="min-h-0 flex-1 overflow-hidden">{children}</div>
        </div>

        {/* Right auxiliary panel (tabbed) */}
        {!desktop && rightPanel && (
          <AnimatedDrawer open={rightPanelOpen} side="right">
            {rightPanel}
          </AnimatedDrawer>
        )}

        {/* Desktop mode: the window buttons' strip and the bottom bar,
            after everything above so no element before them moves. */}
        {desktop && <DesktopSidebarTop />}
        {desktop && <DesktopBottomBar />}
        </GapEdgeLayer>
        {/* The resize edges, in the gaps between the tiles (GapEdge), last. */}
        <div ref={setEdgeLayer} className="pointer-events-none absolute inset-0" data-gap-edge-layer="" />
      </div>
    </div>
    </RailHiddenContext.Provider>
  )
}
