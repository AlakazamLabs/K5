// @vitest-environment jsdom
// The hidden rail: in a view that hides it (the Server view; edge-peek.ts's
// one switch per view), the collapsed sidebar draws no rail and the open
// sidebar peeks from the edge (EdgePeek). Open, or in a view that keeps its
// rail (Home), the nav is today's.

import { afterEach, describe, expect, it, vi } from 'vitest'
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
vi.mock('@/components/DesktopMode/DesktopOverview', () => ({ DesktopOverviewControl: () => null }))
vi.mock('@/components/DesktopMode/window-desktop', () => ({ useWindowDesktop: () => ({ room: null, key: null }) }))
vi.mock('../Sidebar/IconRail', () => ({ default: () => <nav data-testid="icon-rail" /> }))
vi.mock('@/components/DesktopMode/DesktopSidebarTiles', () => ({
  DesktopRailTiles: () => <nav data-testid="rail-tiles" />,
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
  EdgePeek: ({ children, width }: { children: React.ReactNode; width: number }) => (
    <div data-testid="edge-peek" data-width={width}>{children}</div>
  ),
}))

import Layout from './Layout'
import { EDGE_PEEK_VIEWS } from './edge-peek'
import { useRailHidden } from './rail-hidden'

/** Reads what the bars read: is the rail hidden? */
function Probe(): React.JSX.Element {
  return <i data-testid="probe" data-rail-hidden-seen={useRailHidden() ? 'yes' : 'no'} />
}

function server(props: { desktopMode?: boolean; tilesChosen?: boolean | null }): React.JSX.Element {
  return (
    <Layout sidebar={<div data-testid="todays-sidebar" />} isWorkspaceRoom edgePeek={EDGE_PEEK_VIEWS.server} {...props}>
      <div data-testid="room" />
      <Probe />
    </Layout>
  )
}

function home(): React.JSX.Element {
  return (
    <Layout sidebar={<div data-testid="home-sidebar" />} rail={<nav data-testid="home-rail" />} sidebarTiles={false} edgePeek={EDGE_PEEK_VIEWS.home}>
      <div data-testid="room" />
    </Layout>
  )
}

afterEach(() => {
  cleanup()
  state.collapsed = false
})

describe('Layout: the hidden rail', () => {
  it('guard: Server view collapsed: no rail; the open sidebar peeks from the edge, first in the row', () => {
    state.collapsed = true
    for (const props of [{ desktopMode: true }, { desktopMode: false }, { desktopMode: false, tilesChosen: false }]) {
      const what = JSON.stringify(props)
      const r = render(server(props))
      expect(r.queryByTestId('rail-tiles'), what).toBeNull()
      expect(r.queryByTestId('icon-rail'), what).toBeNull()
      const peek = r.getByTestId('edge-peek')
      expect(peek.getAttribute('data-width'), what).toBe('240')
      // Today's open sidebar, tiles or list as chosen.
      const tiles = props.desktopMode && props.tilesChosen !== false
      expect(!!peek.querySelector(tiles ? '[data-testid="sidebar-tiles"]' : '[data-testid="todays-sidebar"]'), what).toBe(true)
      const row = peek.parentElement
      expect(row?.firstElementChild, what).toBe(peek)
      expect(row?.hasAttribute('data-rail-hidden'), what).toBe(true)
      cleanup()
    }
  })

  it('guard: the bars are told while the rail is hidden (their "Show sidebar" button), and only then', () => {
    state.collapsed = true
    const hidden = render(server({ desktopMode: true }))
    expect(hidden.getByTestId('probe').getAttribute('data-rail-hidden-seen')).toBe('yes')
    cleanup()
    state.collapsed = false
    const open = render(server({ desktopMode: true }))
    expect(open.getByTestId('probe').getAttribute('data-rail-hidden-seen')).toBe('no')
    cleanup()
    // The top bar and Desktop mode's bottom bar draw the one left cluster,
    // which holds the button.
    const here = dirname(fileURLToPath(import.meta.url))
    const bar = readFileSync(join(here, '../TopBar/TopBar.tsx'), 'utf8')
    const cluster = bar.slice(bar.indexOf('export function TopBarLeftCluster'))
    expect(cluster.slice(0, cluster.indexOf('\n}\n'))).toContain('<ShowSidebarButton />')
    const bottom = readFileSync(join(here, '../DesktopMode/DesktopBottomBar.tsx'), 'utf8')
    expect(bottom).toContain('<TopBarLeftCluster')
  })

  it("guard: open, the Server view's sidebar is today's nav tile, with no peek", () => {
    state.collapsed = false
    const r = render(server({ desktopMode: true }))
    expect(r.getByTestId('nav-tile').contains(r.getByTestId('sidebar-tiles'))).toBe(true)
    expect(r.queryByTestId('edge-peek')).toBeNull()
    expect(r.container.querySelector('[data-rail-hidden]')).toBeNull()
  })

  it('guard: Home keeps its rail (built for it, switched off)', () => {
    state.collapsed = true
    const r = render(home())
    expect(r.getByTestId('home-rail')).toBeTruthy()
    expect(r.queryByTestId('edge-peek')).toBeNull()
    expect(r.container.querySelector('[data-rail-hidden]')).toBeNull()
  })

  it('guard: the shell switches it per view from the one table', () => {
    expect(EDGE_PEEK_VIEWS.server).toBe(true)
    expect(EDGE_PEEK_VIEWS.home).toBe(false)
    const here = dirname(fileURLToPath(import.meta.url))
    const src = readFileSync(join(here, 'AgentsShell.tsx'), 'utf8')
    expect(src).toContain("edgePeek={EDGE_PEEK_VIEWS[onHome ? 'home' : 'server']}")
  })
})
