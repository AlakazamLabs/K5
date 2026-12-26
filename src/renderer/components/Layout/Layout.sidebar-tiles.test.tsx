// @vitest-environment jsdom
// Desktop mode's sidebar as agent tiles: `Layout` draws them only while the
// mode's shell shows. With the mode off (or the room covered), open and
// collapsed, the nav is today's: the page's own sidebar (collapsed, peeking
// from the edge; no rail in any view). Home keeps its own sidebar in Desktop
// mode: the tiles are the Agents view's only.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { forwardRef } from 'react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const state = vi.hoisted(() => ({ collapsed: false }))

vi.mock('../TopBar/TopBar', () => ({
  default: () => <header data-testid="top-bar" />,
  TopBarLeftCluster: () => <div data-testid="bar-left" />,
  TopBarRightCluster: () => <div data-testid="bar-right" />,
}))
vi.mock('@/components/DesktopMode/DesktopDockHost', () => ({ DesktopDockHost: () => <nav data-testid="dock" /> }))
vi.mock('@/components/DesktopMode/DesktopOverview', () => ({ DesktopOverviewControl: () => null, useDesktopOverviewStore: (sel: (s: { open: boolean }) => unknown) => sel({ open: false }) }))
vi.mock('@/components/DesktopMode/window-desktop', () => ({ useWindowDesktop: () => ({ room: null, key: null }) }))
vi.mock('@/components/DesktopMode/DesktopSidebarTiles', () => ({
  DesktopSidebarTiles: () => <div data-testid="sidebar-tiles" />,
}))
vi.mock('./NavTile', () => ({
  NavTile: forwardRef<HTMLDivElement, React.HTMLAttributes<HTMLDivElement>>(function NavTile(props, ref) {
    return <div ref={ref} data-testid="nav-tile" {...props} />
  }),
}))
vi.mock('./AnimatedDrawer', () => ({ default: ({ children }: { children: React.ReactNode }) => <aside>{children}</aside> }))
vi.mock('./sidebar-floor-motion', () => ({ useSidebarFloorMotion: () => {} }))
vi.mock('../../stores/sidebar', () => ({
  useSidebarDisplayWidth: () => 240,
  useSidebarStore: (sel: (s: { isCollapsed: boolean }) => unknown) => sel({ isCollapsed: state.collapsed }),
}))
vi.mock('../../stores/panels', () => ({
  usePanelsStore: (sel: (s: { leftPanelOpen: boolean; rightPanelOpen: boolean }) => unknown) => sel({ leftPanelOpen: true, rightPanelOpen: true }),
}))
vi.mock('@/components/Voice/CallPlace', () => ({ RoomCallBand: () => <div data-testid="call-band" /> }))
vi.mock('@/lib/titlebar-drag', () => ({ titleBarDragOnMouseDown: () => {}, titleBarOnDoubleClick: () => {}, titleBarOnContextMenu: () => {} }))
vi.mock('@/lib/desktop-chrome', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/desktop-chrome')>()),
  getDesktopChrome: () => ({ trafficLightSpacer: true, linuxStoplights: false, windowControls: false }),
}))
vi.mock('@/components/TopBar/TrafficLightSpacer', () => ({ default: () => <div data-testid="lights" /> }))
vi.mock('@/components/TopBar/LinuxStoplights', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({ default: () => null }))
vi.mock('./EdgePeek', () => ({
  EdgePeek: ({ children }: { children: React.ReactNode }) => <div data-testid="edge-peek">{children}</div>,
}))

import Layout from './Layout'
import { useCollapsedStyleStore } from './collapsed-style'

function homeShell(props: { sidebarTiles?: boolean }): React.JSX.Element {
  return (
    <Layout
      sidebar={<div data-testid="home-sidebar" />}
      desktopMode
      isWorkspaceRoom
      {...props}
    >
      <div data-testid="room" />
    </Layout>
  )
}

function shell(props: { desktopMode?: boolean; isWorkspaceRoom?: boolean; sidebarTiles?: boolean }): React.JSX.Element {
  return (
    <Layout sidebar={<div data-testid="todays-sidebar" />} {...props}>
      <div data-testid="room" />
    </Layout>
  )
}

// Collapsed as pictures has its own test (Layout.pictures-rail.test.tsx).
beforeEach(() => useCollapsedStyleStore.setState({ style: 'hidden' }))

afterEach(() => {
  cleanup()
  state.collapsed = false
})

/** The drawn sidebar's holder: the nav tile open, the edge peek collapsed. */
function holder(r: ReturnType<typeof render>, collapsed: boolean): HTMLElement {
  return r.getByTestId(collapsed ? 'edge-peek' : 'nav-tile')
}

const OFF = [{}, { desktopMode: false, isWorkspaceRoom: true }, { desktopMode: true, isWorkspaceRoom: false }, { desktopMode: false, isWorkspaceRoom: false }]

describe('Layout: the sidebar as tiles only in Desktop mode', () => {
  it("guard: flag off renders today's sidebar, open and collapsed (then peeking), never a rail", () => {
    for (const collapsed of [false, true]) {
      state.collapsed = collapsed
      for (const props of OFF) {
        const r = render(shell(props))
        const what = `${JSON.stringify(props)} collapsed=${collapsed}`
        expect(holder(r, collapsed).contains(r.getByTestId('todays-sidebar')), what).toBe(true)
        expect(r.queryByTestId('sidebar-tiles'), what).toBeNull()
        expect(r.queryByTestId('rail-tiles'), what).toBeNull()
        expect(r.queryByTestId('icon-rail'), what).toBeNull()
        cleanup()
      }
    }
  })

  it('guard: on, the open nav is the tile grid, in the nav tile or (collapsed) in the peek', () => {
    for (const collapsed of [false, true]) {
      state.collapsed = collapsed
      const r = render(shell({ desktopMode: true, isWorkspaceRoom: true }))
      const what = `collapsed=${collapsed}`
      expect(holder(r, collapsed).contains(r.getByTestId('sidebar-tiles')), what).toBe(true)
      expect(r.queryByTestId('todays-sidebar'), what).toBeNull()
      expect(r.queryByTestId('rail-tiles'), what).toBeNull()
      // Still the shell's first child (the grid places it).
      expect(r.container.querySelector('[data-desktop-shell]')?.firstElementChild, what).toBe(holder(r, collapsed))
      cleanup()
    }
  })

  it("guard: on Home with a Desktop-mode room, Home's own sidebar is drawn (collapsed, in the peek) and no tiles", () => {
    for (const collapsed of [false, true]) {
      state.collapsed = collapsed
      const what = `collapsed=${collapsed}`
      const r = render(homeShell({ sidebarTiles: false }))
      expect(holder(r, collapsed).contains(r.getByTestId('home-sidebar')), what).toBe(true)
      expect(r.queryByTestId('sidebar-tiles'), what).toBeNull()
      expect(r.queryByTestId('rail-tiles'), what).toBeNull()
      expect(r.queryByTestId('icon-rail'), what).toBeNull()
      cleanup()
    }
  })

  it('guard: the Agents view still draws the tiles when it asks for them', () => {
    for (const collapsed of [false, true]) {
      state.collapsed = collapsed
      const r = render(shell({ desktopMode: true, isWorkspaceRoom: true, sidebarTiles: true }))
      expect(holder(r, collapsed).contains(r.getByTestId('sidebar-tiles')), `collapsed=${collapsed}`).toBe(true)
      expect(r.queryByTestId('todays-sidebar')).toBeNull()
      cleanup()
    }
    // The shell asks for the tiles on Agents only, never on Home.
    const here = dirname(fileURLToPath(import.meta.url))
    const src = readFileSync(join(here, 'AgentsShell.tsx'), 'utf8')
    expect(src).toContain('sidebarTiles={!onHome}')
  })
})
