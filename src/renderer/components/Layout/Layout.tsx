import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from 'react'
import TopBar from '../TopBar/TopBar'
import type { TopBarRemoteServer } from '../TopBar/TopBarTitle'
import { NavTile } from './NavTile'
import { useSidebarDisplayWidth, useSidebarStore } from '../../stores/sidebar'
import { usePanelsStore } from '../../stores/panels'
import AnimatedDrawer from './AnimatedDrawer'
import { useSidebarFloorMotion } from './sidebar-floor-motion'
import { useSidebarMovesPages } from './sidebar-moves-pages'
import { GapEdgeLayer } from './GapEdge'
import { EdgePeek } from './EdgePeek'
import { KeptOpenNeedsYou } from './KeptOpenNeedsYou'
import { PICTURES_RAIL_PX, PicturesRail } from './PicturesRail'
import { RailHiddenContext } from './rail-hidden'
import { collapsedHidesSidebar, useCollapsedStyle } from './collapsed-style'
import { SidebarOverContext } from './sidebar-over'
import { useSidebarPhase } from './sidebar-phase'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { RoomCallBand } from '@/components/Voice/CallPlace'
import { DESKTOP_ROW_CLASS, DesktopBottomBar, DesktopSidebarTop, desktopLightsAway, desktopLightsPlace, hasDesktopSidebarTop } from '@/components/DesktopMode/DesktopShell'
import { DesktopSidebarTiles } from '@/components/DesktopMode/DesktopSidebarTiles'
import { TILE_OPEN_EXTRA_PX } from '@/lib/desktop-mode/sidebar-tiles'
import { useSidebarTilesExtraStore } from '@/stores/sidebar-tiles-extra'

interface LayoutProps {
  /** Content for the primary sidebar (projects list): pinned open, or
   *  collapsed: its pictures (PicturesRail.tsx) or peeking from the window's
   *  left edge (EdgePeek.tsx). */
  sidebar?: ReactNode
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
  /** Desktop mode draws the agents as tiles in place of the sidebar: the
   *  Agents view's only. Home keeps its own sidebar. */
  sidebarTiles?: boolean
  /** The person's agents view for that sidebar (lib/agents-view.ts): true
   *  tiles, false the list, with or without Desktop mode. Unset (never
   *  chosen): Desktop mode decides, as above. */
  tilesChosen?: boolean | null
  /** Drawn beside the slim rail of pictures (Home: its group's name, for a
   *  moment after a switch). */
  railAside?: ReactNode
  /** Home's own sidebar draws tiles (the open default width grows as the
   *  Server view's tiles do). */
  homeTiles?: boolean
}

export default function Layout({
  sidebar,
  leftPanel,
  rightPanel,
  children,
  projectName,
  workspaceName,
  remoteServer,
  desktopMode = false,
  isWorkspaceRoom = false,
  sidebarTiles = true,
  tilesChosen = null,
  homeTiles = false,
  railAside
}: LayoutProps): React.JSX.Element {
  // The saved width, raised to the setup checklist's floor while it shows.
  const sidebarWidth = useSidebarDisplayWidth()
  const sidebarRef = useRef<HTMLDivElement>(null)
  // Collapsed, in every view, the sidebar is shown in the collapsed style
  // (collapsed-style.ts): a slim rail of the agents' pictures that slides out
  // over the page (PicturesRail.tsx), or hidden, peeking from the window's
  // left edge with the page from x 0 (EdgePeek.tsx).
  const isCollapsed = useSidebarStore((s) => s.isCollapsed)
  const collapsedStyle = useCollapsedStyle()
  // Closing and opening slide, the same way in both styles, and the page
  // beside takes its new width once, never per frame (sidebar-phase.ts):
  // closing, at once, under the sidebar sliding away over it; opening, the
  // collapsed form slides out over the page first and the open sidebar takes
  // its place (and the page gives way) when it is out.
  const reduced = useReducedMotion()
  const phase = useSidebarPhase(isCollapsed, reduced)
  const collapsedShown = phase.collapsed
  const railHidden = collapsedShown && collapsedHidesSidebar(collapsedStyle)
  const railPictures = collapsedShown && !railHidden
  // Collapsed just now from the open sidebar: drawn open first, then away.
  const wasShownOpen = useRef(!collapsedShown)
  const justCollapsed = collapsedShown && wasShownOpen.current
  useEffect(() => {
    wasShownOpen.current = !collapsedShown
  }, [collapsedShown])
  // The resize edges' layer, over the row (GapEdge).
  const [edgeLayer, setEdgeLayer] = useState<HTMLDivElement | null>(null)
  // Browser pages beside it are placed again when it opens, closes or
  // resizes. Collapsed it takes the rail's width or none (slid out or
  // peeking, it is over the page).
  useSidebarMovesPages(collapsedShown, railHidden ? 0 : railPictures ? PICTURES_RAIL_PX : sidebarWidth)

  const leftPanelOpen = usePanelsStore((s) => s.leftPanelOpen)
  const rightPanelOpen = usePanelsStore((s) => s.rightPanelOpen)
  // Desktop mode keeps this element tree and moves pieces by placement only
  // (DesktopShell.tsx), so the room and the sidebar never remount when it
  // turns on or off. With it off, every element and attribute is today's.
  const desktop = desktopMode && isWorkspaceRoom
  const tiles = sidebarTiles && (tilesChosen ?? desktop)
  // Tiles a tiny bit larger: the default width is TILE_OPEN_EXTRA_PX wider
  // while the open sidebar draws tiles (the store's default, so a drag
  // starts from it); a width the person dragged is theirs. Not hidden, where
  // it slides in over the page: there it ends where the list's does, or its
  // edge lands against the next panel's, with no gap left between them.
  const tilesExtra = (tiles || homeTiles) && !railHidden ? TILE_OPEN_EXTRA_PX : 0
  useLayoutEffect(() => {
    useSidebarTilesExtraStore.getState().set(tilesExtra)
  }, [tilesExtra])
  // Moves to and from the checklist's floor with the list's fold (not at boot or on a drag).
  useSidebarFloorMotion(sidebarRef, sidebarWidth)

  // App shell — ST3: window inset + canvas layer (both flush/0 in Terminal)
  return (
    // Nothing is drawn at the left: on touch the bars show "Show sidebar"
    // (rail-hidden.ts).
    <SidebarOverContext.Provider value={collapsedShown}>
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
        className={`relative ${desktop ? DESKTOP_ROW_CLASS : 'flex flex-1 overflow-hidden gap-[var(--gap-pane)]'}`}
        data-desktop-shell={desktop ? '' : undefined}
        data-sidebar-top={desktop && hasDesktopSidebarTop() ? '' : undefined}
        data-lights={desktop ? desktopLightsPlace() : undefined}
        data-rail-hidden={railHidden ? '' : undefined}
        data-rail-pictures={railPictures ? '' : undefined}
        // macOS: the window's buttons go with the Hidden sidebar (no strip
        // while it is away; desktop-lights.css).
        data-lights-away={desktop && railHidden && desktopLightsAway() ? '' : undefined}
        // Desktop mode: the rail's width, so the desktop can start clear of
        // the window buttons' corner beside it (pictures-rail.css).
        style={
          desktop && railPictures
            ? ({ '--rail-pictures-w': `${PICTURES_RAIL_PX}px` } as CSSProperties)
            : desktop && railHidden
              ? // The slid-in sidebar's width: the buttons' corner above it is as wide.
                ({ '--peek-w': `${sidebarWidth}px` } as CSSProperties)
              : undefined
        }
      >
        <GapEdgeLayer value={edgeLayer}>
        {/* Primary sidebar: pinned open, or collapsed (its pictures, or peeking from the edge) */}
        {railHidden ? (
          // No rail: the open sidebar peeks from the edge, over the page.
          <EdgePeek width={sidebarWidth} view={sidebarTiles ? 'server' : 'home'} fromOpen={justCollapsed} pin={phase.pinning} onPinned={phase.pinned} desktop={desktop}>
            {tiles ? <DesktopSidebarTiles /> : sidebar}
          </EdgePeek>
        ) : railPictures ? (
          // The agents' pictures; slid out, the open sidebar (its tiles too).
          <PicturesRail width={sidebarWidth} fold={tiles || homeTiles} view={sidebarTiles ? 'server' : 'home'} fromOpen={justCollapsed} pin={phase.pinning} onPinned={phase.pinned} aside={railAside}>
            {(slim) => (tiles && !slim ? <DesktopSidebarTiles /> : sidebar)}
          </PicturesRail>
        ) : (
          <>
            {/* The Sidebar's painted surface — Sidebar.tsx's own root is
                transparent; this wrapper is the chrome container Glass
                paints with material (the Projects nav wears it too). */}
            <KeptOpenNeedsYou on={sidebarTiles} tile={sidebarRef}>
              <NavTile ref={sidebarRef} style={{ width: sidebarWidth }}>
                {tiles ? <DesktopSidebarTiles /> : sidebar}
              </NavTile>
            </KeptOpenNeedsYou>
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
    </SidebarOverContext.Provider>
  )
}
