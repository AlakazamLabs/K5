// @vitest-environment jsdom
//
// The resize edges sit in the gap between the tiles, not inside the column:
// the sidebar's and both drawers' grab zone is the gap plus GAP_EDGE_REACH_PX
// into each tile (centred on the border where there is no gap), and a drag
// that starts in the gap's middle, 3px into the column or 3px into its
// neighbour resizes. Over a Browser page, the zone is in the page's minus
// (the page-layers strip), so a press there is K2's on macOS.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-settings', () => ({
  settingsGet: vi.fn(() => new Promise(() => {})),
  settingsUpdate: vi.fn(async () => ({})),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(() => new Promise(() => {})),
  daemonCliPost: vi.fn(() => new Promise(() => {})),
}))
vi.mock('@/lib/context-menu', () => ({ showContextMenu: vi.fn(async () => null) }))
vi.mock('../TopBar/TopBar', () => ({ default: () => <header data-testid="top-bar" /> }))
vi.mock('../Sidebar/IconRail', () => ({ default: () => <nav data-testid="icon-rail" /> }))
vi.mock('@/components/DesktopMode/DesktopSidebarTiles', () => ({
  DesktopRailTiles: () => <nav data-testid="rail-tiles" />,
  DesktopSidebarTiles: () => <div data-testid="sidebar-tiles" />,
}))
vi.mock('./AnimatedDrawer', () => ({
  default: ({ children, side }: { children: React.ReactNode; side: string }) => <div data-drawer-side={side}>{children}</div>,
}))
vi.mock('./sidebar-floor-motion', () => ({ useSidebarFloorMotion: () => {} }))
vi.mock('@/components/Voice/CallPlace', () => ({ RoomCallBand: () => <div data-testid="call-band" /> }))

import { act } from 'react'
import { cleanup, fireEvent, render } from '@testing-library/react'
import Layout from './Layout'
import { GAP_EDGE_REACH_PX, gapEdgeBox } from './GapEdge'
import ResizeHandle from '@/components/Sidebar/ResizeHandle'
import TabbedPanel from '@/components/TabbedPanel/TabbedPanel'
import { useSidebarStore } from '@/stores/sidebar'
import { usePanelsStore } from '@/stores/panels'
import { resetFirstRunForTests } from '@/stores/first-run'
import { pageStrips } from '@/lib/page-layers'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

// The window's boxes (CSS px; the layer is the row, at the origin).
const ROW = { left: 0, top: 0, width: 1200, height: 800 }
const NAV_W = 240
let gap = 8
const LEFT_DRAWER = (): { left: number; width: number } => ({ left: NAV_W + gap, width: 300 })
const RIGHT_DRAWER = { left: 900, width: 300 }

function rect(left: number, top: number, width: number, height: number): DOMRect {
  return { left, top, width, height, x: left, y: top, right: left + width, bottom: top + height, toJSON: () => ({}) } as DOMRect
}

const drawerWidths = { left: 300, right: 300 }
const realRect = HTMLElement.prototype.getBoundingClientRect
const realStyle = window.getComputedStyle

beforeEach(() => {
  gap = 8
  drawerWidths.left = 300
  drawerWidths.right = 300
  resetFirstRunForTests()
  useSidebarStore.setState({ isCollapsed: false, width: NAV_W })
  usePanelsStore.setState({ leftPanelOpen: true, rightPanelOpen: true, leftPanelTabs: ['files'], rightPanelTabs: ['agent'] })
  HTMLElement.prototype.getBoundingClientRect = function (this: HTMLElement): DOMRect {
    if (this.hasAttribute('data-gap-edge-layer')) return rect(ROW.left, ROW.top, ROW.width, ROW.height)
    if (this.hasAttribute('data-nav-tile')) return rect(0, 0, NAV_W, ROW.height)
    const side = this.getAttribute('data-drawer-side')
    if (side === 'left') return rect(LEFT_DRAWER().left, 0, LEFT_DRAWER().width, ROW.height)
    if (side === 'right') return rect(RIGHT_DRAWER.left, 0, RIGHT_DRAWER.width, ROW.height)
    if (this.hasAttribute('data-gap-edge')) {
      const s = this.style
      return rect(parseFloat(s.left), parseFloat(s.top), parseFloat(s.width), parseFloat(s.height))
    }
    return realRect.call(this)
  }
  vi.spyOn(window, 'getComputedStyle').mockImplementation((el: Element, pseudo?: string | null) => {
    const real = realStyle.call(window, el, pseudo)
    if ((el as HTMLElement).querySelector?.(':scope > [data-gap-edge-layer]')) {
      return new Proxy(real, { get: (t, k) => (k === 'columnGap' ? `${gap}px` : Reflect.get(t, k)) })
    }
    return real
  })
})

afterEach(() => {
  cleanup()
  HTMLElement.prototype.getBoundingClientRect = realRect
  vi.restoreAllMocks()
})

function shell(): React.JSX.Element {
  return (
    <Layout
      sidebar={<div className="relative h-full"><ResizeHandle /></div>}
      leftPanel={
        <TabbedPanel tabs={['files']} activeTab="files" onTabChange={() => {}} width={drawerWidths.left} onWidthChange={(w) => { drawerWidths.left = w }} resizeSide="right">
          <div />
        </TabbedPanel>
      }
      rightPanel={
        <TabbedPanel tabs={['agent']} activeTab="agent" onTabChange={() => {}} width={drawerWidths.right} onWidthChange={(w) => { drawerWidths.right = w }} resizeSide="left">
          <div />
        </TabbedPanel>
      }
    >
      <div data-testid="room" />
    </Layout>
  )
}

function zone(side: 'left' | 'right', of: 'sidebar' | 'drawer'): HTMLElement {
  const all = [...document.querySelectorAll<HTMLElement>('[data-gap-edge-layer] > [data-gap-edge]')]
  // Sidebar and left drawer both have their edge on the right; the sidebar's is the leftmost.
  const mine = all.filter((z) => z.dataset.gapEdge === side).sort((a, b) => parseFloat(a.style.left) - parseFloat(b.style.left))
  return of === 'sidebar' ? mine[0] : mine[mine.length - 1]
}

function span(z: HTMLElement): [number, number] {
  const l = parseFloat(z.style.left)
  return [l, l + parseFloat(z.style.width)]
}

/** A drag from `x` by `dx`, as a person does it (the press lands where x is). */
function dragFrom(z: HTMLElement, x: number, dx: number): void {
  const [l, r] = span(z)
  expect(x >= l && x <= r, `x=${x} inside the zone ${l}..${r}`).toBe(true)
  act(() => {
    fireEvent.mouseDown(z, { clientX: x, button: 0 })
    fireEvent.mouseMove(document, { clientX: x + dx })
    fireEvent.mouseUp(document)
  })
}

describe('gapEdgeBox', () => {
  it('the gap plus the reach into each side; centred on the border with no gap', () => {
    const col = rect(0, 0, 240, 800)
    const layer = rect(0, 0, 1200, 800)
    expect(gapEdgeBox(col, layer, 8, 'right')).toEqual({ left: 240 - GAP_EDGE_REACH_PX, top: 0, width: 8 + 2 * GAP_EDGE_REACH_PX, height: 800 })
    expect(gapEdgeBox(col, layer, 0, 'right')).toEqual({ left: 236, top: 0, width: 8, height: 800 })
    expect(gapEdgeBox(rect(900, 0, 300, 800), layer, 8, 'left')).toEqual({ left: 888, top: 0, width: 16, height: 800 })
  })
})

describe('guard: the edges are in the gaps, and a drag anywhere in one resizes', () => {
  for (const g of [8, 0]) {
    it(`the sidebar (gap ${g}px): the gap's middle, 3px into the nav, 3px into the room`, () => {
      gap = g
      render(shell())
      const z = zone('right', 'sidebar')
      const edge = NAV_W
      for (const x of [edge + g / 2, edge - 3, edge + g + 3]) {
        act(() => useSidebarStore.setState({ width: NAV_W }))
        dragFrom(z, x, 30)
        expect(useSidebarStore.getState().width).toBe(NAV_W + 30)
      }
    })

    it(`the drawers (gap ${g}px): the same three spots on each`, () => {
      gap = g
      render(shell())
      const left = zone('right', 'drawer')
      const leftEdge = LEFT_DRAWER().left + LEFT_DRAWER().width
      for (const x of [leftEdge + g / 2, leftEdge - 3, leftEdge + g + 3]) {
        drawerWidths.left = 300
        dragFrom(left, x, 30)
        expect(drawerWidths.left).toBe(330)
      }
      const right = zone('left', 'drawer')
      const rightEdge = RIGHT_DRAWER.left
      for (const x of [rightEdge - g / 2, rightEdge + 3, rightEdge - g - 3]) {
        drawerWidths.right = 300
        dragFrom(right, x, -30)
        expect(drawerWidths.right).toBe(330)
      }
    })
  }

  it('each zone is a page strip (into the minus of a page beside it) while open, and none once closed', () => {
    const { unmount } = render(shell())
    const strips = pageStrips().map((s) => [s.x, s.width])
    expect(strips).toEqual(expect.arrayContaining([[NAV_W - 4, 16], [LEFT_DRAWER().left + 300 - 4, 16], [RIGHT_DRAWER.left - 12, 16]]))
    act(() => useSidebarStore.setState({ isCollapsed: true }))
    expect(pageStrips().map((s) => s.x)).not.toContain(NAV_W - 4)
    unmount()
    expect(pageStrips()).toEqual([])
  })

  it("a sliding drawer has no strip, and gets it back when the slide ends or is cancelled", () => {
    render(shell())
    const col = document.querySelector('[data-drawer-side="right"]') as HTMLElement
    const stripAt = (): boolean => pageStrips().some((s) => s.x === RIGHT_DRAWER.left - 12)
    expect(stripAt()).toBe(true)
    let running = true
    ;(col as HTMLElement & { getAnimations: () => Animation[] }).getAnimations = () => (running ? [{ playState: 'running' } as Animation] : [])
    // A slide: the edge measures again (a frame later) and drops the strip.
    vi.useFakeTimers({ toFake: ['setTimeout', 'requestAnimationFrame'] })
    try {
      act(() => { col.dispatchEvent(new Event('transitionrun')); window.dispatchEvent(new Event('resize')); vi.advanceTimersByTime(20) })
      expect(stripAt()).toBe(false)
      running = false
      act(() => { col.dispatchEvent(new Event('transitioncancel')); vi.advanceTimersByTime(20) })
      expect(stripAt()).toBe(true)
      running = true
      act(() => { window.dispatchEvent(new Event('resize')); vi.advanceTimersByTime(20) })
      expect(stripAt()).toBe(false)
      running = false
      act(() => { col.dispatchEvent(new Event('transitionend')); vi.advanceTimersByTime(20) })
      expect(stripAt()).toBe(true)
    } finally {
      vi.useRealTimers()
    }
  })
})
