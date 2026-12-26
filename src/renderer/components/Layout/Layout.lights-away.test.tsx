// @vitest-environment jsdom
// Desktop mode on macOS, the sidebar collapsed and Hidden: the shell is
// marked (`data-lights-away`), so the buttons' strip goes while the sidebar is
// away (desktop-lights.css), and it carries the slid-in sidebar's width for
// the corner above it. Pictures, open, out of Desktop mode, Linux, Windows:
// no mark.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'
import { forwardRef } from 'react'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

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

vi.mock('./EdgePeek', () => ({
  EdgePeek: ({ children, width }: { children: React.ReactNode; width: number }) => (
    <div data-testid="edge-peek" data-width={width}>{children}</div>
  ),
}))

import Layout from './Layout'
import { useCollapsedStyleStore } from './collapsed-style'

const mark = (r: ReturnType<typeof render>): HTMLElement => r.container.querySelector('[data-rail-hidden], [data-desktop-shell], div.relative') as HTMLElement
const shell = (props: { desktopMode?: boolean }): ReturnType<typeof render> =>
  render(
    <Layout sidebar={<div data-testid="todays-sidebar" />} isWorkspaceRoom {...props}>
      <div data-testid="room" />
    </Layout>,
  )

beforeEach(() => useCollapsedStyleStore.setState({ style: 'hidden' }))
afterEach(() => {
  cleanup()
  state.collapsed = false
  state.chrome = { trafficLightSpacer: true, linuxStoplights: false, windowControls: false }
})

describe('Layout: the window\'s buttons go with the Hidden sidebar (macOS, Desktop mode)', () => {
  it('guard: collapsed and Hidden in Desktop mode: marked, with the slid-in sidebar\'s width for the corner', () => {
    state.collapsed = true
    const el = mark(shell({ desktopMode: true }))
    expect(el.hasAttribute('data-lights-away')).toBe(true)
    expect(el.style.getPropertyValue('--peek-w')).toBe('240px')
  })

  it('guard: as Pictures, pinned open, or out of Desktop mode: not marked', () => {
    state.collapsed = true
    useCollapsedStyleStore.setState({ style: 'pictures' })
    expect(mark(shell({ desktopMode: true })).hasAttribute('data-lights-away')).toBe(false)
    cleanup()
    useCollapsedStyleStore.setState({ style: 'hidden' })
    state.collapsed = false
    expect(mark(shell({ desktopMode: true })).hasAttribute('data-lights-away')).toBe(false)
    cleanup()
    state.collapsed = true
    expect(mark(shell({ desktopMode: false })).hasAttribute('data-lights-away')).toBe(false)
  })

  it('guard: Linux and Windows keep their buttons: never marked', () => {
    state.collapsed = true
    for (const chrome of [{ trafficLightSpacer: false, linuxStoplights: true, windowControls: false }, { trafficLightSpacer: false, linuxStoplights: false, windowControls: true }]) {
      state.chrome = chrome
      expect(mark(shell({ desktopMode: true })).hasAttribute('data-lights-away'), JSON.stringify(chrome)).toBe(false)
      cleanup()
    }
  })

  it('guard: the CSS: away, no strip and the desktop and the slot from the top; slid in, the corner\'s own ground over the desktop, the tile under it; never in full screen or while moving', () => {
    const here = dirname(fileURLToPath(import.meta.url))
    const css = readFileSync(join(here, '../DesktopMode/desktop-lights.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    const body = (sel: string): string => {
      const at = css.indexOf(`${sel} {`)
      expect(at, sel).toBeGreaterThan(-1)
      return css.slice(at, css.indexOf('}', at))
    }
    const not = 'html:not([data-mac-fullscreen]):not([data-mac-fullscreen-moving]) [data-desktop-shell][data-lights-away]'
    expect(body(`${not} > [data-desktop-sidebar-top]`)).toMatch(/display:\s*none/)
    expect(body(`${not}[data-sidebar-top] > [data-call-tile-area]`)).toMatch(/grid-area:\s*1 \/ 2 \/ 3 \/ 3/)
    expect(body(`${not}[data-sidebar-top] > [data-edge-peek]:first-child`)).toMatch(/grid-area:\s*1 \/ 1 \/ 3 \/ 2/)
    const corner = body(`${not} > [data-edge-peek][data-peek-drawn] ~ [data-desktop-sidebar-top]`)
    expect(corner).toMatch(/position:\s*absolute/)
    expect(corner).toMatch(/width:\s*max\(var\(--peek-w, 0px\), var\(--dm-lights-corner\)\)/)
    expect(corner).toMatch(/background:\s*var\(--color-bg-canvas\)/)
    expect(body(`${not} [data-edge-peek-box]`)).toMatch(/top:\s*var\(--k2-topbar-height, 38px\)/)
  })
})
