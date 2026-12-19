// @vitest-environment jsdom
// Desktop mode's shell (0363), fail loud:
//   - with the mode off, `Layout` draws exactly what it drew before the
//     mode existed (the props off draw the same DOM as no props at all);
//   - with it on: no top bar and no side drawers; the window buttons' strip
//     and the bottom bar; the call band and `[data-call-tile-area]` around
//     the room, as today;
//   - turning it on and off never remounts the room; the sidebar takes its
//     Desktop form (the agent tiles) exactly while the mode's shell shows.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { forwardRef, useEffect } from 'react'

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
vi.mock('./AnimatedDrawer', () => ({ default: ({ children, side }: { children: React.ReactNode; side: string }) => <aside data-testid={`drawer-${side}`}>{children}</aside> }))
vi.mock('./sidebar-floor-motion', () => ({ useSidebarFloorMotion: () => {} }))
vi.mock('../../stores/sidebar', () => ({
  useSidebarDisplayWidth: () => 240,
  useSidebarStore: (sel: (s: { isCollapsed: boolean }) => unknown) => sel({ isCollapsed: false }),
}))
vi.mock('../../stores/panels', () => ({
  usePanelsStore: (sel: (s: { leftPanelOpen: boolean; rightPanelOpen: boolean }) => unknown) => sel({ leftPanelOpen: true, rightPanelOpen: true }),
}))
vi.mock('@/components/Voice/CallPlace', () => ({ RoomCallBand: () => <div data-testid="call-band" /> }))
vi.mock('@/lib/titlebar-drag', () => ({ titleBarDragOnMouseDown: () => {}, titleBarOnDoubleClick: () => {}, titleBarOnContextMenu: () => {} }))
// Keeps the module's other exports: the style store reads them as it loads
// (the bar reads the desktop store, which brings it in).
vi.mock('@/lib/desktop-chrome', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/desktop-chrome')>()),
  getDesktopChrome: () => ({ trafficLightSpacer: true, linuxStoplights: false, windowControls: false }),
}))
vi.mock('@/components/TopBar/TrafficLightSpacer', () => ({ default: () => <div data-testid="lights" /> }))
vi.mock('@/components/TopBar/LinuxStoplights', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({ default: () => null }))

import Layout from './Layout'

const mounts = { room: 0, sidebar: 0 }

function Room(): React.JSX.Element {
  useEffect(() => {
    mounts.room += 1
  }, [])
  return <div data-testid="room" />
}

function Side(): React.JSX.Element {
  useEffect(() => {
    mounts.sidebar += 1
  }, [])
  return <div data-testid="sidebar" />
}

function shell(props: { desktopMode?: boolean; isWorkspaceRoom?: boolean } = {}): React.JSX.Element {
  return (
    <Layout sidebar={<Side />} leftPanel={<div data-testid="files" />} rightPanel={<div data-testid="agent" />} {...props}>
      <Room />
    </Layout>
  )
}

afterEach(() => cleanup())

describe('Layout with Desktop mode', () => {
  it('guard: off draws exactly the shell it drew before the mode existed', () => {
    const base = render(shell()).container.innerHTML
    cleanup()
    for (const props of [{ desktopMode: false, isWorkspaceRoom: true }, { desktopMode: true, isWorkspaceRoom: false }, { desktopMode: false, isWorkspaceRoom: false }]) {
      expect(render(shell(props)).container.innerHTML).toBe(base)
      cleanup()
    }
    const { container, getByTestId } = render(shell())
    expect(getByTestId('top-bar')).toBeTruthy()
    expect(getByTestId('drawer-left')).toBeTruthy()
    expect(getByTestId('drawer-right')).toBeTruthy()
    expect(container.querySelector('[data-desktop-shell],[data-desktop-bar],[data-desktop-sidebar-top]')).toBeNull()
  })

  it('guard: on: no top bar, no side drawers; the strip, the bottom bar, and the call area around the room', () => {
    const { container, queryByTestId, getByTestId } = render(shell({ desktopMode: true, isWorkspaceRoom: true }))
    expect(queryByTestId('top-bar')).toBeNull()
    expect(queryByTestId('drawer-left')).toBeNull()
    expect(queryByTestId('drawer-right')).toBeNull()
    const row = container.querySelector('[data-desktop-shell]')!
    expect(row).toBeTruthy()
    // The grid's strip rules key on this attribute (no `:has()` on the shell).
    expect(row.hasAttribute('data-sidebar-top')).toBe(true)
    // The sidebar stays first (the grid places it), the extras come last.
    expect(row.firstElementChild?.getAttribute('data-testid')).toBe('nav-tile')
    expect(row.querySelector(':scope > [data-desktop-sidebar-top]')?.contains(getByTestId('lights'))).toBe(true)
    const bar = row.querySelector(':scope > [data-desktop-bar]')!
    expect(bar.getAttribute('data-chrome')).toBe('bar')
    expect(bar.getAttribute('data-bar-edge')).toBe('bottom')
    const area = row.querySelector(':scope > [data-call-tile-area]')!
    expect(area.contains(getByTestId('call-band'))).toBe(true)
    expect(area.contains(getByTestId('room'))).toBe(true)
  })

  it('guard: turning it on and off never remounts the room; the sidebar is the tiles exactly while the shell shows', () => {
    mounts.room = 0
    mounts.sidebar = 0
    const r = render(shell())
    for (const props of [
      { desktopMode: true, isWorkspaceRoom: true },
      { desktopMode: true, isWorkspaceRoom: false },
      { desktopMode: true, isWorkspaceRoom: true },
      { desktopMode: false, isWorkspaceRoom: true },
    ]) {
      r.rerender(shell(props))
      const on = props.desktopMode && props.isWorkspaceRoom
      expect(!!r.queryByTestId('sidebar-tiles'), JSON.stringify(props)).toBe(on)
      expect(!!r.queryByTestId('sidebar'), JSON.stringify(props)).toBe(!on)
    }
    // The room stays; today's sidebar mounts once for each stretch with
    // the shell off (start, the room covered, the mode off again).
    expect(mounts).toEqual({ room: 1, sidebar: 3 })
  })
})
