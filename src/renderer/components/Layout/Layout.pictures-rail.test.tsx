// @vitest-environment jsdom
// Collapsed as pictures (the default, collapsed-style.ts): in every view the
// shell draws the rail of pictures where the sidebar was (PicturesRail), the
// page and its Browser pages start after it, and the bars keep no "Show
// sidebar" of their own.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { forwardRef } from 'react'

const state = vi.hoisted(() => ({ collapsed: false, chrome: { trafficLightSpacer: true, linuxStoplights: false, windowControls: false } }))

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
  getDesktopChrome: () => state.chrome,
}))
vi.mock('@/components/TopBar/TrafficLightSpacer', () => ({ default: () => <div data-testid="lights" /> }))
vi.mock('@/components/TopBar/LinuxStoplights', () => ({ default: () => null }))
vi.mock('@/components/TopBar/WindowControls', () => ({ default: () => null }))
vi.mock('@/components/TopBar/DesktopChromeRight', () => ({ default: () => null }))

const pages = vi.hoisted(() => ({ width: -1 }))
vi.mock('./sidebar-moves-pages', () => ({ useSidebarMovesPages: (_c: boolean, width: number) => void (pages.width = width) }))
vi.mock('./EdgePeek', () => ({ EdgePeek: () => <div data-testid="edge-peek" /> }))
const pinning = vi.hoisted(() => ({ done: null as null | (() => void) }))
vi.mock('./PicturesRail', () => ({
  PICTURES_RAIL_PX: 61,
  PicturesRail: ({ children, width, fold, fromOpen, pin, onPinned, aside }: { children: (slim: boolean) => React.ReactNode; width: number; fold: boolean; fromOpen?: boolean; pin?: boolean; onPinned?: () => void; aside?: React.ReactNode }) => {
    // Opening to stay: the test says when it has slid out.
    pinning.done = pin ? (onPinned ?? null) : null
    return (
      <div data-testid="pictures-rail" data-width={width} data-fold={String(fold)} data-from-open={String(!!fromOpen)} data-pin={String(!!pin)}>
        <div data-testid="slim">{children(true)}</div>
        <div data-testid="out">{children(false)}</div>
        {aside}
      </div>
    )
  },
}))

import Layout from './Layout'
import { useRailHidden } from './rail-hidden'

/** Reads what the bars read: is the rail hidden? */
function Probe(): React.JSX.Element {
  return <i data-testid="probe" data-rail-hidden-seen={useRailHidden() ? 'yes' : 'no'} />
}

function server(props: { desktopMode?: boolean; tilesChosen?: boolean | null }): React.JSX.Element {
  return (
    <Layout sidebar={<div data-testid="todays-sidebar" />} isWorkspaceRoom {...props}>
      <Probe />
    </Layout>
  )
}

function home(props: { desktopMode?: boolean; homeTiles?: boolean } = {}): React.JSX.Element {
  return (
    <Layout sidebar={<div data-testid="home-sidebar" />} sidebarTiles={false} railAside={<i data-testid="aside" />} isWorkspaceRoom {...props}>
      <Probe />
    </Layout>
  )
}

afterEach(() => {
  cleanup()
  state.collapsed = false
  state.chrome = { trafficLightSpacer: true, linuxStoplights: false, windowControls: false }
})

describe('Layout: collapsed as pictures', () => {
  it('guard: the Server view: the rail first in the row; slim is the list, slid out the tiles where they are on', () => {
    state.collapsed = true
    for (const props of [{ desktopMode: true }, { desktopMode: false }, { tilesChosen: true }, { desktopMode: true, tilesChosen: false }]) {
      const what = JSON.stringify(props)
      const r = render(server(props))
      const rail = r.getByTestId('pictures-rail')
      const tiles = props.tilesChosen ?? !!props.desktopMode
      expect(rail.parentElement?.firstElementChild, what).toBe(rail)
      expect(rail.getAttribute('data-width'), what).toBe('240')
      expect(rail.getAttribute('data-fold'), what).toBe(String(tiles))
      expect(r.getByTestId('slim').querySelector('[data-testid="todays-sidebar"]'), what).not.toBeNull()
      expect(!!r.getByTestId('out').querySelector('[data-testid="sidebar-tiles"]'), what).toBe(tiles)
      expect(r.queryByTestId('edge-peek'), what).toBeNull()
      cleanup()
    }
  })

  it("guard: Home: its own sidebar both ways, folding with its tiles, its group's name beside it", () => {
    state.collapsed = true
    for (const homeTiles of [false, true]) {
      const r = render(home({ homeTiles }))
      const rail = r.getByTestId('pictures-rail')
      expect(rail.getAttribute('data-fold')).toBe(String(homeTiles))
      expect(r.getAllByTestId('home-sidebar')).toHaveLength(2)
      expect(rail.contains(r.getByTestId('aside'))).toBe(true)
      cleanup()
    }
  })

  it('guard: pages beside it start after the slim rail, wherever the sidebar slides', () => {
    state.collapsed = true
    render(server({}))
    expect(pages.width).toBe(61)
    cleanup()
    state.collapsed = false
    render(server({}))
    expect(pages.width).toBe(240)
  })

  it('guard: the bars keep no "Show sidebar": the rail has it', () => {
    state.collapsed = true
    expect(render(server({ desktopMode: true })).getByTestId('probe').getAttribute('data-rail-hidden-seen')).toBe('no')
  })

  it('guard: Desktop mode: the rail is the same on every system (no wider column under the buttons); the shell carries its width for the desktop\'s edge', () => {
    state.collapsed = true
    for (const chrome of [
      { trafficLightSpacer: true, linuxStoplights: false, windowControls: false },
      { trafficLightSpacer: false, linuxStoplights: true, windowControls: false },
      { trafficLightSpacer: false, linuxStoplights: false, windowControls: true },
      { trafficLightSpacer: false, linuxStoplights: false, windowControls: false },
    ]) {
      state.chrome = chrome
      const shell = render(server({ desktopMode: true })).container.querySelector('[data-desktop-shell]') as HTMLElement
      expect(shell.getAttribute('data-rail-pictures'), JSON.stringify(chrome)).toBe('')
      expect(shell.style.getPropertyValue('--rail-pictures-w'), JSON.stringify(chrome)).toBe("61px")
      cleanup()
    }
    // The normal view: the same attribute, and nothing on the row.
    state.chrome = { trafficLightSpacer: true, linuxStoplights: false, windowControls: false }
    const row = render(server({ desktopMode: false })).container.querySelector('[data-rail-pictures]') as HTMLElement
    expect(row.getAttribute('data-rail-pictures')).toBe('')
    expect(row.getAttribute('style')).toBeNull()
  })

  it('guard: it folds from open only when collapsed by hand, not at start', () => {
    state.collapsed = true
    const r = render(server({}))
    expect(r.getByTestId('pictures-rail').getAttribute('data-from-open')).toBe('false')
    state.collapsed = false
    r.rerender(server({ desktopMode: false }))
    act(() => pinning.done?.())
    state.collapsed = true
    r.rerender(server({ desktopMode: false }))
    expect(r.getByTestId('pictures-rail').getAttribute('data-from-open')).toBe('true')
  })

  it('guard: opening to stay, the rail stays (pinning) and the page keeps its width until it has slid out; then the open sidebar takes its place', () => {
    state.collapsed = true
    const r = render(server({}))
    expect(pages.width).toBe(61)
    state.collapsed = false
    r.rerender(server({}))
    expect(r.getByTestId('pictures-rail').getAttribute('data-pin')).toBe('true')
    expect(pages.width).toBe(61)
    act(() => pinning.done?.())
    expect(r.queryByTestId('pictures-rail')).toBeNull()
    expect(pages.width).not.toBe(61)
  })

  it('guard: collapsed again before it is out, the same rail turns round (no pin, not drawn open again)', () => {
    state.collapsed = true
    const r = render(server({}))
    state.collapsed = false
    r.rerender(server({}))
    const rail = r.getByTestId('pictures-rail')
    state.collapsed = true
    r.rerender(server({}))
    expect(r.getByTestId('pictures-rail')).toBe(rail)
    expect(rail.getAttribute('data-pin')).toBe('false')
    expect(rail.getAttribute('data-from-open')).toBe('false')
  })
})
