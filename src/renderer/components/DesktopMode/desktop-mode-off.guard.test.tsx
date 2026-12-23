// @vitest-environment jsdom
// Desktop mode off starts nothing, fail loud. With the mode off (or on but
// not in a workspace room) the app loads and draws the shell, and no code of
// Desktop mode's (components/DesktopMode, lib/desktop-mode) sets a timer, an
// interval or an animation frame, adds a listener, or makes an observer or a
// media query, at import or on render; nothing it reads re-renders the shell;
// and the shared parts it changed (the top bar's left cluster, the focus
// group picker) subscribe to nothing new.
//
// Every such call is recorded from before the first import (vi.hoisted) with
// its stack, and a call counts as Desktop mode's when a frame of the stack is
// in one of its source files. A control proves the record sees one.

import { afterEach, describe, expect, it, vi } from 'vitest'

const rec = vi.hoisted(() => {
  const calls: { what: string; stack: string }[] = []
  const note = (what: string): void => {
    calls.push({ what, stack: new Error().stack ?? '' })
  }
  const g = globalThis as unknown as Record<string, unknown>
  for (const name of ['setTimeout', 'setInterval', 'requestAnimationFrame', 'queueMicrotask']) {
    const real = g[name] as ((...a: unknown[]) => unknown) | undefined
    if (typeof real !== 'function') continue
    g[name] = function (this: unknown, ...a: unknown[]) {
      note(name)
      return real.apply(this, a)
    }
  }
  const addReal = EventTarget.prototype.addEventListener
  EventTarget.prototype.addEventListener = function (this: EventTarget, ...a: Parameters<EventTarget['addEventListener']>) {
    note(`addEventListener(${String(a[0])})`)
    return addReal.apply(this, a)
  }
  // jsdom has none of these; the code checks for them, so stand-ins that
  // record make the paths that would use them visible.
  class Observer {
    constructor(public kind: string) {
      note(`new ${kind}`)
    }
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
    takeRecords(): unknown[] {
      return []
    }
  }
  g.ResizeObserver = class extends Observer {
    constructor() {
      super('ResizeObserver')
    }
  }
  g.IntersectionObserver = class extends Observer {
    constructor() {
      super('IntersectionObserver')
    }
  }
  const MutationReal = g.MutationObserver as (new (cb: MutationCallback) => MutationObserver) | undefined
  if (MutationReal) {
    g.MutationObserver = class extends MutationReal {
      constructor(cb: MutationCallback) {
        note('new MutationObserver')
        super(cb)
      }
    }
  }
  const mq = (query: string) => {
    note(`matchMedia(${query})`)
    return { matches: false, media: query, onchange: null, addEventListener() {}, removeEventListener() {}, addListener() {}, removeListener() {}, dispatchEvent: () => false }
  }
  if (typeof window !== 'undefined') {
    ;(window as unknown as { matchMedia: unknown }).matchMedia = mq
    if (!('fonts' in document)) {
      Object.defineProperty(document, 'fonts', { configurable: true, value: { addEventListener: (t: string) => note(`fonts.addEventListener(${t})`), removeEventListener() {}, ready: Promise.resolve() } })
    }
  }
  const DESKTOP = /[\\/]src[\\/]renderer[\\/](components[\\/]DesktopMode|lib[\\/]desktop-mode)[\\/][^\s:)]+/
  /** The recorded calls with a frame in Desktop mode's source (this test's own frames aside). */
  const desktopCalls = (from = 0): string[] =>
    calls.slice(from).flatMap((c) => {
      const frame = c.stack
        .split('\n')
        .slice(2)
        .find((l) => DESKTOP.test(l) && !/\.test\.tsx?\b/.test(l))
      return frame ? [`${c.what} at ${frame.trim()}`] : []
    })
  return { calls, desktopCalls }
})

import { act, cleanup, render } from '@testing-library/react'
import { Profiler, forwardRef } from 'react'

vi.mock('../TopBar/TopBar', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../TopBar/TopBar')>()),
  default: () => <header data-testid="top-bar" />,
}))
vi.mock('@/components/TopBar/ServerSwitcher', () => ({ default: () => <span data-testid="server-switcher" /> }))
vi.mock('@/components/TopBar/PageTabs', () => ({ default: () => <span data-testid="page-tabs" /> }))
vi.mock('@/components/TopBar/K2MarkButton', () => ({ default: () => null }))
vi.mock('@/components/TopBar/TopBarUtilities', () => ({ default: () => null }))
vi.mock('@/components/TopBar/TopBarTitle', () => ({ default: () => null }))
vi.mock('@/lib/k5-bridge/entry', () => ({ K5ReadyPillLazy: null }))
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: vi.fn(async () => ({})), daemonCliPost: vi.fn(async () => ({})) }))
vi.mock('../Sidebar/IconRail', () => ({ default: () => <nav data-testid="icon-rail" /> }))
vi.mock('../Layout/NavTile', () => ({
  NavTile: forwardRef<HTMLDivElement, React.HTMLAttributes<HTMLDivElement>>(function NavTile(props, ref) {
    return <div ref={ref} data-testid="nav-tile" {...props} />
  }),
}))
vi.mock('../Layout/AnimatedDrawer', () => ({ default: ({ children, side }: { children: React.ReactNode; side: string }) => <aside data-testid={`drawer-${side}`}>{children}</aside> }))
vi.mock('../Layout/sidebar-floor-motion', () => ({ useSidebarFloorMotion: () => {} }))
vi.mock('../../stores/sidebar', () => ({
  useSidebarDisplayWidth: () => 240,
  useSidebarStore: (sel: (s: { isCollapsed: boolean }) => unknown) => sel({ isCollapsed: false }),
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
vi.mock('@/stores/nav-mode', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/stores/nav-mode')>()),
  useHomeServerNav: () => false,
}))

import Layout from '../Layout/Layout'
import { TopBarLeftCluster } from '../TopBar/TopBar'
import FocusGroupDropdown from '../Sidebar/FocusGroupDropdown'
import { usePageViewStore } from '@/stores/page-view'
import { useHoverTipsStore } from '@/stores/hover-tips'
import { useDesktopOverviewStore } from './DesktopOverview'
import { desktopLightsOn } from '@/lib/desktop-mode/desktop-lights'
import { DockAutoHide } from '@/lib/desktop-mode/dock-auto-hide'

// Every module above is loaded: anything Desktop mode's code starts as it
// loads is already in the record.
const AT_LOAD = rec.desktopCalls(0)

afterEach(() => cleanup())

function counted(node: React.ReactNode): { commits: () => number; el: React.JSX.Element } {
  let n = 0
  return {
    commits: () => n,
    el: (
      <Profiler id="off" onRender={() => (n += 1)}>
        {node}
      </Profiler>
    ),
  }
}

/** Flip every store the mode's parts read, so anything subscribed renders. */
function flipStores(): void {
  act(() => {
    useDesktopOverviewStore.setState({ open: !useDesktopOverviewStore.getState().open })
    usePageViewStore.setState({ page: usePageViewStore.getState().page === 'home' ? 'agents' : 'home' } as never)
    useHoverTipsStore.setState({ shown: !useHoverTipsStore.getState().shown } as never)
  })
}

describe('Desktop mode off starts nothing', () => {
  it('guard: the record sees a timer set by Desktop mode code (the control)', () => {
    const from = rec.calls.length
    const hide = new DockAutoHide(() => {})
    hide.pointer(true, false)
    hide.dispose()
    expect(rec.desktopCalls(from).some((c) => c.startsWith('setTimeout at') && c.includes('dock-auto-hide'))).toBe(true)
  })

  it('guard: flipping the stores re-renders a part that reads them (the control)', () => {
    function Reader(): null {
      usePageViewStore((s) => s.page)
      useHoverTipsStore((s) => s.shown)
      useDesktopOverviewStore((s) => s.open)
      return null
    }
    const c = counted(<Reader />)
    const r = render(c.el)
    const after = c.commits()
    flipStores()
    expect(c.commits()).toBeGreaterThan(after)
    r.unmount()
  })

  it('guard: loading Desktop mode code starts nothing', () => {
    expect(AT_LOAD).toEqual([])
  })

  for (const props of [
    { desktopMode: false, isWorkspaceRoom: true },
    { desktopMode: true, isWorkspaceRoom: false },
    { desktopMode: false, isWorkspaceRoom: false },
    // The Agents view asks for the tiles; they come only with the mode on.
    { desktopMode: false, isWorkspaceRoom: true, sidebarTiles: true },
    { desktopMode: true, isWorkspaceRoom: false, sidebarTiles: true },
  ]) {
    it(`guard: the shell (${JSON.stringify(props)}) starts nothing of Desktop mode's and reads none of its stores`, () => {
      const from = rec.calls.length
      const c = counted(
        <Layout sidebar={<div data-testid="sidebar" />} leftPanel={<div />} rightPanel={<div />} {...props}>
          <div data-testid="room" />
        </Layout>,
      )
      const r = render(c.el)
      expect(r.container.querySelector('[data-desktop-shell],[data-desktop-bar],[data-desktop-sidebar-top],[data-desktop-dock],[data-lights],.dsl-root')).toBeNull()
      expect(r.getByTestId('sidebar')).toBeTruthy()
      const after = c.commits()
      flipStores()
      flipStores()
      // Nothing under the shell re-rendered: it holds no subscription to them.
      expect(c.commits()).toBe(after)
      r.unmount()
      expect(rec.desktopCalls(from)).toEqual([])
      expect(desktopLightsOn()).toBe(false)
    })
  }

  for (const osChrome of [true, false]) {
    it(`guard: the top bar's left cluster (osChrome ${osChrome}) reads the page from its bar, with no subscription of its own`, () => {
      const from = rec.calls.length
      const c = counted(<TopBarLeftCluster osChrome={osChrome} onHome={false} />)
      const r = render(c.el)
      expect(r.getByTestId('page-tabs')).toBeTruthy()
      expect(r.queryByTestId('lights') !== null).toBe(osChrome)
      const after = c.commits()
      flipStores()
      flipStores()
      expect(c.commits()).toBe(after)
      r.unmount()
      expect(rec.desktopCalls(from)).toEqual([])
    })
  }

  it("guard: the nav's focus group picker, as the sidebar draws it, reads no hover-tip setting of its own", () => {
    const options = [
      { id: null, name: 'All', count: 3 },
      { id: 'g1', name: 'Studio work', color: '#3b82f6', count: 2 },
    ]
    for (const extra of [{}, { fitRow: true }]) {
      const from = rec.calls.length
      const c = counted(<FocusGroupDropdown options={options} value="g1" onChange={() => {}} {...extra} />)
      const r = render(c.el)
      const trigger = r.container.querySelector('[data-focus-group-trigger]')!
      expect(trigger.hasAttribute('title')).toBe(false)
      expect(trigger.hasAttribute('aria-label')).toBe(false)
      const after = c.commits()
      flipStores()
      flipStores()
      expect(c.commits()).toBe(after)
      r.unmount()
      expect(rec.desktopCalls(from)).toEqual([])
    }
  })
})
