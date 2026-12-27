// @vitest-environment jsdom
// The hidden sidebar, wired (EdgePeek.tsx, EdgePeekBox.tsx): only while a
// server's room is in front; the edge zone over Browser pages while nothing
// is open; the dwell from the window's pointer (never with a button held);
// the zone kept to the content row and the app zoom; what keeps it open
// (a tap, a menu, focus, its resize edge) and what closes it (Esc, a click
// into the page, an agent pick or switch), giving focus back.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { forwardRef, useState } from 'react'

const names = vi.hoisted(() => ({ value: '' }))
const strips = vi.hoisted(() => ({ calls: [] as Array<[string, unknown]> }))
const env = vi.hoisted(() => ({ front: true, reduced: false, zoom: 1, scale: 1, modal: false }))
const boxes = vi.hoisted(() => ({
  /** Set: the zone's box as given; unset, as its style draws it. */
  zone: null as { left: number; top: number; width: number; height: number } | null,
  slot: { left: 0, top: 0, width: 0, height: 800 },
  area: { left: 0, top: 0, width: 900, height: 800 },
}))

// K5's page taking the window's keys from a Browser page (peek-keys.ts).
const native = vi.hoisted(() => ({ calls: [] as string[] }))
vi.mock('@tauri-apps/api/core', () => ({ invoke: async (cmd: string) => (native.calls.push(cmd), true) }))
vi.mock('./NavTile', () => ({
  NavTile: forwardRef<HTMLDivElement, React.HTMLAttributes<HTMLDivElement>>(function NavTile(props, ref) {
    return <div ref={ref} data-nav-tile="" {...props} />
  }),
}))
vi.mock('./edge-peek-needs-you', () => ({
  useNeedsYouNames: () => names.value,
  needsYouTip: (n: string) => (n ? `Needs you: ${n}` : undefined),
  useIdsNeedingYou: () => '',
}))
vi.mock('@/lib/page-layers', () => ({
  setPageStrip: (id: string, rect: unknown) => strips.calls.push([id, rect]),
}))
vi.mock('@/stores/sidebar', () => ({ isSidebarResizing: () => false }))
vi.mock('@/stores/projects', async () => {
  const { create } = await import('zustand')
  return { useProjectsStore: create(() => ({ activeWorkspaceId: 'w1' as string | null, projects: [] })) }
})
vi.mock('@/lib/desktop-mode/on-screen', () => ({ useDesktopOnScreen: () => env.front }))
vi.mock('@/components/DesktopMode/DesktopOverview', async () => {
  const { create } = await import('zustand')
  return { useDesktopOverviewStore: create(() => ({ open: false })) }
})
vi.mock('@/hooks/useReducedMotion', () => ({ useReducedMotion: () => env.reduced }))
vi.mock('@/lib/page-held', () => ({ pageHeld: () => env.modal, elementAt: () => null }))
vi.mock('@/lib/app-zoom', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/app-zoom')>()),
  appZoom: () => env.zoom,
  clientToCssPx: (px: number) => px / env.zoom,
  boxScale: () => env.scale,
}))

import { EdgePeek } from './EdgePeek'
import { EDGE_CLOSE_MS, EDGE_DWELL_MS, EDGE_PEEK_Z } from './edge-peek'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { GapEdge, GapEdgeLayer } from './GapEdge'
import { claimBrowserOverlay, overlayClaims, resetBrowserOverlaysForTest } from '@/lib/browser-overlay'
import { useProjectsStore } from '@/stores/projects'
import { useDesktopOverviewStore } from '@/components/DesktopMode/DesktopOverview'

/** The zone's box as its style places it: inline when the band is measured,
 *  else its CSS place (the window's full height). Never a box the test makes
 *  up, so a band left unmeasured can't pass for a measured one. */
function styleBox(el: HTMLElement): { left: number; top: number; width: number; height: number } {
  const px = (v: string, d: number): number => (v ? parseFloat(v) : d)
  return { left: px(el.style.left, 0), top: px(el.style.top, 0), width: px(el.style.width, 0), height: px(el.style.height, window.innerHeight) }
}

function rectOf(b: { left: number; top: number; width: number; height: number }): DOMRect {
  const r = { x: b.left, y: b.top, left: b.left, top: b.top, width: b.width, height: b.height, right: b.left + b.width, bottom: b.top + b.height }
  return { ...r, toJSON: () => r } as DOMRect
}

beforeEach(() => {
  vi.useFakeTimers()
  native.calls = []
  strips.calls = []
  names.value = ''
  Object.assign(env, { front: true, reduced: false, zoom: 1, scale: 1, modal: false })
  boxes.zone = null
  boxes.slot = { left: 0, top: 0, width: 0, height: 800 }
  boxes.area = { left: 0, top: 0, width: 900, height: 800 }
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    if (this.hasAttribute('data-edge-peek-zone')) return rectOf(boxes.zone ?? styleBox(this))
    if (this.hasAttribute('data-edge-peek')) return rectOf(boxes.slot)
    if (this.hasAttribute('data-call-tile-area')) return rectOf(boxes.area)
    return rectOf({ left: 0, top: 0, width: 0, height: 0 })
  })
})
afterEach(() => {
  cleanup()
  resetBrowserOverlaysForTest()
  useDesktopOverviewStore.setState({ open: false })
  document.querySelectorAll('[data-test-extra]').forEach((el) => el.remove())
  vi.restoreAllMocks()
  vi.useRealTimers()
})

/** Its resize edge, as the open sidebar draws it (Sidebar's ResizeHandle). */
function Edge(): React.JSX.Element {
  return <GapEdge column="[data-nav-tile]" side="right" onMouseDown={() => {}} />
}

function Peek({ desktop = false }: { desktop?: boolean }): React.JSX.Element {
  // Layout's row gives a gap layer to the resize edges.
  const [layer, setLayer] = useState<HTMLDivElement | null>(null)
  return (
    <div data-desktop-shell={desktop ? '' : undefined}>
      <GapEdgeLayer value={layer}>
        <EdgePeek width={260} desktop={desktop}>
          <button type="button" data-project-id="p2">website</button>
          <button type="button" data-plain="">search</button>
          <Edge />
        </EdgePeek>
      </GapEdgeLayer>
      {/* The room's own area beside it (Layout's row). */}
      <div data-call-tile-area="" />
      <div ref={setLayer} data-gap-edge-layer="" />
    </div>
  )
}

function peek(desktop = false): ReturnType<typeof render> {
  return render(<Peek desktop={desktop} />)
}

function extra(tag = 'div'): HTMLElement {
  const el = document.createElement(tag)
  el.setAttribute('data-test-extra', '')
  document.body.appendChild(el)
  return el
}

function move(x: number, opts: { buttons?: number; y?: number } = {}): void {
  act(() => {
    window.dispatchEvent(new MouseEvent('pointermove', { clientX: x, clientY: opts.y ?? 300, buttons: opts.buttons ?? 0 }))
  })
}

function wait(ms: number): void {
  act(() => {
    vi.advanceTimersByTime(ms)
  })
}

function box(): Element | null {
  return document.querySelector('[data-edge-peek-box]')
}

function zone(): HTMLElement | null {
  return document.querySelector('[data-edge-peek-zone]')
}

/** In the window first, then a rest at the edge. */
function openIt(): void {
  move(300)
  move(4)
  wait(EDGE_DWELL_MS)
  expect(box()).not.toBeNull()
}

function esc(): void {
  act(() => {
    fireEvent.keyDown(window, { key: 'Escape' })
  })
}

/** Closing: the slide out, then gone. */
function expectClosed(): void {
  expect(document.querySelector('[data-edge-peek-panel][data-shown]')).toBeNull()
  wait(500)
  expect(box()).toBeNull()
}

const lastStrip = (): unknown => strips.calls[strips.calls.length - 1]?.[1]

describe('EdgePeek: opening', () => {
  it("guard: hidden, the edge zone is in the Browser pages' minus; cleared when open and on unmount", () => {
    const { unmount } = peek()
    expect(strips.calls[strips.calls.length - 1]?.[0]).toMatch(/^edge-peek:/)
    expect(lastStrip()).toMatchObject({ x: 0, width: 6, height: 800 })
    openIt()
    expect(lastStrip()).toBeNull()
    esc()
    expectClosed()
    expect(lastStrip()).toMatchObject({ x: 0, width: 6, height: 800 })
    unmount()
    expect(lastStrip()).toBeNull()
  })

  it("guard: draws nothing at rest; resting at the edge opens today's open sidebar over the page", () => {
    peek()
    expect(box()).toBeNull()
    expect(document.querySelector('[data-edge-peek-line]')).toBeNull()
    move(300)
    move(4)
    wait(EDGE_DWELL_MS - 10)
    expect(box()).toBeNull()
    wait(10)
    expect(box()?.querySelector('[data-nav-tile] [data-project-id="p2"]')).not.toBeNull()
  })

  it('guard: passing through the zone, or a fast entry from outside the window, opens nothing', () => {
    peek()
    move(300)
    move(4)
    wait(EDGE_DWELL_MS - 40)
    move(40)
    wait(1000)
    expect(box()).toBeNull()
    act(() => {
      document.dispatchEvent(new MouseEvent('mouseout', { relatedTarget: null }))
    })
    move(5)
    wait(1000)
    expect(box()).toBeNull()
  })

  it('guard: with a mouse button held it never opens (a window or split dragged, text selected)', () => {
    peek()
    move(300, { buttons: 1 })
    move(4, { buttons: 1 })
    wait(EDGE_DWELL_MS * 5)
    expect(box()).toBeNull()
  })

  it('guard: never while a Desktop window is being moved', () => {
    peek()
    const win = extra()
    win.setAttribute('data-desktop-window', '')
    win.setAttribute('data-dragging', '')
    move(300)
    move(4)
    wait(EDGE_DWELL_MS * 5)
    expect(box()).toBeNull()
  })

  it('guard: a drag and drop touching the edge (a file, an agent) opens it', () => {
    peek()
    act(() => {
      fireEvent.dragEnter(zone()!)
    })
    wait(EDGE_DWELL_MS)
    expect(box()).not.toBeNull()
  })

  it("guard: the zone keeps to the room's area, never over the top or bottom bar or the window buttons' strip; the line starts there and runs to the window's bottom", () => {
    names.value = 'website'
    // The slot runs from the top (Desktop mode: under the buttons' strip
    // too); the room's area starts under the strip.
    boxes.slot = { left: 0, top: 0, width: 0, height: 760 }
    boxes.area = { left: 0, top: 38, width: 900, height: 700 }
    peek()
    expect(zone()?.style.top).toBe('38px')
    expect(zone()?.style.height).toBe('700px')
    const line = document.querySelector('[data-edge-peek-line]') as HTMLElement
    expect(line.style.top).toBe('38px')
    // Its bottom is its stylesheet's: the window's (edge-peek.css).
    expect([line.style.height, line.style.bottom]).toEqual(['', ''])
    // Resting on the top bar's left end: nothing.
    move(300, { y: 10 })
    move(4, { y: 10 })
    wait(EDGE_DWELL_MS * 3)
    expect(box()).toBeNull()
    // In the room's area it opens.
    move(300, { y: 400 })
    move(4, { y: 400 })
    wait(EDGE_DWELL_MS)
    expect(box()).not.toBeNull()
  })

  it("guard: Desktop mode: the line is the window's whole height, the zone keeps the room's area", () => {
    names.value = 'website'
    boxes.slot = { left: 0, top: 0, width: 0, height: 760 }
    boxes.area = { left: 0, top: 38, width: 900, height: 700 }
    peek(true)
    expect([zone()?.style.top, zone()?.style.height]).toEqual(['38px', '700px'])
    const line = document.querySelector('[data-edge-peek-line]') as HTMLElement
    // Top and bottom are its stylesheet's: the window's (edge-peek.css).
    expect([line.style.top, line.style.height, line.style.bottom]).toEqual(['', '', ''])
  })

  for (const sameHeight of [false, true])
    it(`guard: Desktop mode switched on and off while it is drawn${sameHeight ? ', the room\'s area as tall as before' : ''}: the line and the zone follow at once`, () => {
      names.value = 'website'
      boxes.slot = { left: 0, top: 0, width: 0, height: 760 }
      boxes.area = { left: 0, top: 46, width: 900, height: 700 }
      const r = peek(false)
      const line = (): HTMLElement => document.querySelector('[data-edge-peek-line]') as HTMLElement
      expect([line().style.top, zone()?.style.top]).toEqual(['46px', '46px'])
      // Desktop mode: the area starts higher (under the buttons' strip), the same height or not.
      boxes.area = { left: 0, top: 8, width: 900, height: sameHeight ? 700 : 744 }
      r.rerender(<Peek desktop />)
      expect(line().style.top).toBe('')
      expect([zone()?.style.top, zone()?.style.height]).toEqual(['8px', sameHeight ? '700px' : '744px'])
      // And back.
      boxes.area = { left: 0, top: 46, width: 900, height: 700 }
      r.rerender(<Peek />)
      expect([line().style.top, zone()?.style.top, zone()?.style.height]).toEqual(['46px', '46px', '700px'])
    })

  it('guard: the line lies on the page itself, inside nothing that cuts off what spills out of it (the room\'s row starts at the window inset)', () => {
    names.value = 'website'
    peek()
    const line = document.querySelector('[data-edge-peek-line]') as HTMLElement
    expect(line).not.toBeNull()
    expect(line.parentElement).toBe(document.body)
    expect(line.closest('[data-rail-hidden], [data-edge-peek]')).toBeNull()
    expect(line.style.zIndex).toBe(String(EDGE_PEEK_Z))
    // Gone with the peek: slid out, and when the peek goes.
    move(300)
    move(4)
    wait(EDGE_DWELL_MS)
    expect(box()).not.toBeNull()
    expect(document.querySelector('[data-edge-peek-line]')).toBeNull()
  })

  it('guard: a band it cannot measure leaves the zone at its CSS place (full height), never at a height of 0', () => {
    names.value = 'website'
    boxes.slot = { left: 0, top: 0, width: 0, height: 0 }
    boxes.area = { left: 0, top: 0, width: 0, height: 0 }
    peek()
    expect(zone()?.style.top).toBe('')
    expect(zone()?.style.height).toBe('')
    expect((document.querySelector('[data-edge-peek-line]') as HTMLElement).style.height).toBe('')
    expect((document.querySelector('[data-edge-peek-handle]') as HTMLElement).style.top).toBe('')
    move(300)
    move(4)
    wait(EDGE_DWELL_MS)
    expect(box()).not.toBeNull()
  })

  it('guard: under the app zoom the pointer is measured in CSS px (WebKit 17 and 18 report boxes in CSS px)', () => {
    env.zoom = 2
    env.scale = 1
    peek()
    move(600)
    // Window px 10 is CSS px 5: in the zone (2 to 8).
    move(10)
    wait(EDGE_DWELL_MS)
    expect(box()).not.toBeNull()
  })

  it("guard: the zone's strip is measured again when the app zoom changes", async () => {
    peek()
    expect(lastStrip()).toMatchObject({ x: 0, width: 6 })
    boxes.zone = { left: 3, top: 0, width: 9, height: 800 }
    await act(async () => {
      document.documentElement.style.setProperty('--k2-app-zoom', '1.5')
      await Promise.resolve()
    })
    expect(lastStrip()).toMatchObject({ x: 3, width: 9 })
    document.documentElement.style.removeProperty('--k2-app-zoom')
  })
})

describe('EdgePeek: a dialog open keeps it shut', () => {
  it('guard: with a dialog open, resting at the edge, the handle and a click on the zone open nothing', () => {
    env.modal = true
    peek()
    move(300)
    move(4)
    wait(EDGE_DWELL_MS * 3)
    expect(box()).toBeNull()
    act(() => {
      fireEvent.click(document.querySelector('[data-edge-peek-handle]')!)
      fireEvent.pointerDown(zone()!, { button: 0 })
    })
    expect(box()).toBeNull()
  })

  it("guard: a dialog opened from the open peek doesn't stop it", () => {
    peek()
    openIt()
    env.modal = true
    move(5)
    wait(EDGE_CLOSE_MS * 3)
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
  })
})

describe('EdgePeek: only while a room is in front', () => {
  it('guard: under Settings, Zen or another page it draws nothing and leaves no strip', () => {
    names.value = 'website'
    env.front = false
    peek()
    expect(zone()).toBeNull()
    expect(document.querySelector('[data-edge-peek-line]')).toBeNull()
    expect(strips.calls.filter(([, r]) => r !== null)).toEqual([])
    move(300)
    move(4)
    wait(EDGE_DWELL_MS * 3)
    expect(box()).toBeNull()
  })

  it("guard: Desktop mode's Overview over it: it closes, and its strip goes", () => {
    peek()
    openIt()
    act(() => {
      useDesktopOverviewStore.setState({ open: true })
    })
    expect(box()).toBeNull()
    expect(zone()).toBeNull()
    expect(lastStrip()).toBeNull()
    act(() => {
      useDesktopOverviewStore.setState({ open: false })
    })
    expect(zone()).not.toBeNull()
  })
})

describe('EdgePeek: staying and closing', () => {
  it('guard: a tap on the touch handle opens it and it stays open', () => {
    peek()
    act(() => {
      fireEvent.click(document.querySelector('[data-edge-peek-handle]')!)
    })
    expect(box()).not.toBeNull()
    wait(EDGE_CLOSE_MS * 10)
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
  })

  it('guard: closes a moment after the pointer leaves', () => {
    peek()
    openIt()
    move(600)
    wait(EDGE_CLOSE_MS - 20)
    expect(box()).not.toBeNull()
    wait(20)
    expectClosed()
  })

  it('guard: stays while a menu of it is open, then closes after the pointer has gone', () => {
    peek()
    openIt()
    const menu = extra()
    const handle = claimBrowserOverlay({ kind: 'menu', area: { x: 270, y: 40, width: 160, height: 120 }, element: menu })
    move(600)
    wait(5000)
    expect(box()).not.toBeNull()
    // A click in the menu is not a click into the page.
    act(() => {
      fireEvent.pointerDown(menu)
    })
    expect(box()).not.toBeNull()
    act(() => handle.release())
    wait(EDGE_CLOSE_MS)
    expectClosed()
  })

  it('guard: a press on its resize edge does not close it', () => {
    peek()
    openIt()
    const edge = document.querySelector('[data-resize-edge]') as HTMLElement
    expect(edge).not.toBeNull()
    act(() => {
      fireEvent.pointerDown(edge)
    })
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
  })

  it('guard: focus in it keeps it open with the pointer gone; Esc closes it and gives focus back', () => {
    const before = extra('button')
    before.focus()
    peek()
    openIt()
    const plain = document.querySelector('[data-plain]') as HTMLElement
    act(() => {
      plain.focus()
    })
    move(600)
    wait(EDGE_CLOSE_MS * 10)
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
    esc()
    expect(document.activeElement).toBe(before)
    expectClosed()
  })

  it('guard: a click outside or an agent pick never moves focus back; only Esc does', () => {
    const before = extra('button')
    before.focus()
    const page = extra()
    peek()
    openIt()
    const plain = document.querySelector('[data-plain]') as HTMLElement
    act(() => {
      plain.focus()
    })
    act(() => {
      fireEvent.pointerDown(page)
    })
    expectClosed()
    expect(document.activeElement).not.toBe(before)
    before.focus()
    openIt()
    move(600)
    const agent = document.querySelector('[data-project-id="p2"]') as HTMLElement
    act(() => {
      agent.focus()
      fireEvent.click(agent)
    })
    expectClosed()
    expect(document.activeElement).not.toBe(before)
  })

  it('guard: closing, it is inert and takes no pointer; with reduced motion it is gone at once', () => {
    peek()
    openIt()
    esc()
    expect(box()?.hasAttribute('inert')).toBe(true)
    expect(box()?.hasAttribute('data-closing')).toBe(true)
    expectClosed()
    env.reduced = true
    openIt()
    esc()
    expect(box()).toBeNull()
  })

  it('guard: a click into the page closes it at once', () => {
    const page = extra()
    peek()
    openIt()
    act(() => {
      fireEvent.pointerDown(page)
    })
    expectClosed()
  })

  it('guard: Desktop mode\'s corner above it is its own: a press, a drag of the window or a double-click on the strip keep it open', () => {
    const strip = extra()
    strip.setAttribute('data-desktop-sidebar-top', '')
    const grip = document.createElement('span')
    strip.appendChild(grip)
    peek()
    openIt()
    act(() => {
      fireEvent.pointerDown(strip, { button: 0 })
      fireEvent.pointerUp(strip)
      fireEvent.pointerDown(grip, { button: 0 })
      fireEvent.pointerUp(grip)
      fireEvent.pointerDown(grip, { button: 0, detail: 2 })
      fireEvent.pointerUp(grip)
      fireEvent.doubleClick(grip)
    })
    wait(500)
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
  })

  it('guard: a click in it stays; an agent picked with no pointer over it switches and closes', () => {
    peek()
    openIt()
    const plain = document.querySelector('[data-plain]') as HTMLElement
    act(() => {
      fireEvent.pointerDown(plain)
      fireEvent.click(plain)
    })
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
    move(600)
    const agent = document.querySelector('[data-project-id="p2"]') as HTMLElement
    act(() => {
      fireEvent.pointerDown(agent)
      fireEvent.click(agent)
    })
    expectClosed()
  })

  it('guard: a pick with the mouse over it leaves it open, over the page all along; focus going to the room neither closes nor holds it; the pointer leaving closes it', () => {
    const composer = extra('textarea')
    peek()
    openIt()
    const claim = overlayClaims().map((c) => c.id)
    expect(claim).toHaveLength(1)
    const agent = document.querySelector('[data-project-id="p2"]') as HTMLElement
    act(() => {
      fireEvent.pointerEnter(box()!, { pointerType: 'mouse' })
      fireEvent.pointerDown(agent, { pointerType: 'mouse' })
      agent.focus()
      fireEvent.pointerUp(agent, { pointerType: 'mouse' })
      fireEvent.click(agent)
    })
    // What was picked opens, a moment later, and takes the focus.
    act(() => {
      useProjectsStore.setState({ activeWorkspaceId: 'w2' })
      composer.focus()
      window.dispatchEvent(new Event('blur'))
    })
    wait(EDGE_CLOSE_MS * 10)
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
    expect(document.activeElement).toBe(composer)
    expect(overlayClaims().map((c) => c.id)).toEqual(claim)
    act(() => {
      fireEvent.pointerLeave(box()!, { pointerType: 'mouse' })
    })
    move(600)
    wait(EDGE_CLOSE_MS)
    expectClosed()
  })

  it('guard: the focus left on the clicked row does not hold it open', () => {
    peek()
    openIt()
    const agent = document.querySelector('[data-project-id="p2"]') as HTMLElement
    act(() => {
      fireEvent.pointerEnter(box()!, { pointerType: 'mouse' })
      agent.focus()
      fireEvent.click(agent)
      fireEvent.pointerLeave(box()!, { pointerType: 'mouse' })
    })
    move(600)
    wait(EDGE_CLOSE_MS)
    expectClosed()
  })

  it('guard: a finger\'s pick closes it at once', () => {
    peek()
    openIt()
    const agent = document.querySelector('[data-project-id="p2"]') as HTMLElement
    act(() => {
      fireEvent.pointerEnter(box()!, { pointerType: 'mouse' })
      agent.dispatchEvent(Object.assign(new MouseEvent('pointerdown', { bubbles: true }), { pointerType: 'touch' }))
      fireEvent.click(agent)
    })
    expectClosed()
  })

  it('guard: switching agent another way (a key) closes it, unless the pointer rests on it', () => {
    peek()
    openIt()
    // The pointer resting on it: it stays.
    act(() => {
      useProjectsStore.setState({ activeWorkspaceId: 'w3' })
    })
    wait(EDGE_CLOSE_MS * 2)
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
    move(600)
    act(() => {
      useProjectsStore.setState({ activeWorkspaceId: 'w2' })
    })
    expectClosed()
  })
})

describe('EdgePeek: Desktop mode', () => {
  it("guard: Linux's window buttons stay above the open peek", () => {
    const here = dirname(fileURLToPath(import.meta.url))
    const css = readFileSync(join(here, 'edge-peek.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    const rule = css.slice(css.indexOf('[data-desktop-shell][data-rail-hidden][data-sidebar-top] > [data-desktop-sidebar-top]'))
    expect(rule.slice(0, rule.indexOf('}'))).toMatch(/z-index:\s*141;/)
    expect(EDGE_PEEK_Z).toBe(140)
  })
})

describe('EdgePeek: the edge at rest', () => {
  it('guard: the zone starts 2px in away from the screen\'s edge, at 0 against it', () => {
    const was = window.screenX
    try {
      Object.defineProperty(window, 'screenX', { value: 300, configurable: true })
      const { unmount } = peek()
      expect(zone()?.style.left).toBe('2px')
      unmount()
      Object.defineProperty(window, 'screenX', { value: (window.screen as Screen & { availLeft?: number }).availLeft ?? 0, configurable: true })
      peek()
      expect(zone()?.style.left).toBe('0px')
    } finally {
      Object.defineProperty(window, 'screenX', { value: was, configurable: true })
    }
  })

  it('guard: somebody needs you: a steady line at the edge, its tip naming who', () => {
    names.value = 'website, shop'
    peek()
    expect(document.querySelector('[data-edge-peek-line]')).not.toBeNull()
    expect(zone()?.getAttribute('title')).toBe('Needs you: website, shop')
  })
})

describe('EdgePeek: the handle, the way back for the keyboard and screen readers', () => {
  /** The open sidebar as the views draw it: rows, then the » that pins it open. */
  function PeekWithPin({ pin }: { pin?: () => void }): React.JSX.Element {
    return (
      <div>
        <EdgePeek width={260}>
          <button type="button" data-project-id="p2">website</button>
          <button type="button" data-nav-collapse="" aria-label="Open workspaces sidebar" onClick={pin}>»</button>
        </EdgePeek>
        <div data-call-tile-area="" />
      </div>
    )
  }
  const handle = (): HTMLButtonElement => document.querySelector<HTMLButtonElement>('[data-edge-peek-handle]')!

  it('guard: it is named "Show sidebar", in the tab order at rest, collapsed, and stays (out of the tab order) while the sidebar is open', () => {
    render(<PeekWithPin />)
    expect(handle().getAttribute('aria-label')).toBe('Show sidebar')
    expect(handle().tabIndex).toBe(0)
    expect(handle().getAttribute('aria-expanded')).toBe('false')
    openIt()
    expect(handle()).not.toBeNull()
    expect(handle().tabIndex).toBe(-1)
    expect(handle().getAttribute('aria-expanded')).toBe('true')
    expect(handle().hasAttribute('data-open')).toBe(true)
  })

  it('guard: pressed (Enter or Space), it opens the sidebar with focus on its »; a second press of that pins it; Esc gives focus back to the handle', () => {
    const pin = vi.fn()
    render(<PeekWithPin pin={pin} />)
    handle().focus()
    act(() => {
      fireEvent.click(handle())
    })
    expect(box()).not.toBeNull()
    const chevron = document.querySelector<HTMLElement>('[data-edge-peek-box] [data-nav-collapse]')!
    expect(document.activeElement).toBe(chevron)
    // Focus in it keeps it open with the pointer elsewhere.
    wait(EDGE_CLOSE_MS * 10)
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
    act(() => {
      fireEvent.click(chevron)
    })
    expect(pin).toHaveBeenCalledTimes(1)
    esc()
    expect(document.activeElement).toBe(handle())
    expectClosed()
    expect(handle().tabIndex).toBe(0)
  })

  it('guard: Esc in the search field, which never holds text, closes it; in any other field it is the field\'s', () => {
    render(
      <div>
        <EdgePeek width={260}>
          <input data-home-palette-input="" aria-label="Search" readOnly />
          <input aria-label="Rename" />
        </EdgePeek>
        <div data-call-tile-area="" />
      </div>,
    )
    openIt()
    act(() => document.querySelector<HTMLElement>('[aria-label="Rename"]')!.focus())
    esc()
    wait(50)
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
    act(() => document.querySelector<HTMLElement>('[aria-label="Search"]')!.focus())
    esc()
    expectClosed()
  })

  it('guard: opened by the pointer (resting at the edge), focus stays where it was', () => {
    render(<PeekWithPin />)
    const before = extra('button')
    before.focus()
    openIt()
    expect(document.activeElement).toBe(before)
  })
})

describe('edge-peek.css: the handle', () => {
  const css = readFileSync(join(dirname(fileURLToPath(import.meta.url)), 'edge-peek.css'), 'utf8')
  it('guard: hidden at rest (1px, see-through), never display: none (so the keyboard reaches it), and taking no pointer', () => {
    const rest = css.slice(css.indexOf('[data-edge-peek-handle] {'), css.indexOf('}', css.indexOf('[data-edge-peek-handle] {')))
    expect(rest).toContain('opacity: 0')
    expect(rest).toContain('width: 1px')
    expect(rest).toContain('pointer-events: none')
    expect(css).not.toMatch(/\[data-edge-peek-handle\][^{]*\{[^}]*display:\s*none/)
    expect(css).toMatch(/\[data-edge-peek-handle\]:focus-visible:not\(\[data-open\]\) \{/)
  })
})

describe('EdgePeek: the strip cut out of Browser pages', () => {
  it('guard: without the needs-you line, only the pointer zone (2px in); with it, from the window\'s very edge to the zone\'s right, so a page never covers the line', () => {
    boxes.zone = { left: 2, top: 40, width: 6, height: 700 }
    const { unmount } = peek()
    expect(lastStrip()).toMatchObject({ x: 2, y: 40, width: 6, height: 700 })
    unmount()
    names.value = 'website'
    peek()
    expect(lastStrip()).toMatchObject({ x: 0, y: 40, width: 8, height: 700 })
  })
})

describe('EdgePeek: the keys over a live Browser page', () => {
  const taken = (): number => native.calls.filter((c) => c === 'ui_webview_make_first_responder').length

  it('guard: slid out under a resting pointer it takes no keys from the page; pressed in, it takes them once', () => {
    peek()
    openIt()
    expect(taken()).toBe(0)
    const row = document.querySelector('[data-edge-peek-box] [data-project-id="p2"]') as HTMLElement
    act(() => {
      fireEvent.pointerDown(row)
      fireEvent.pointerDown(row)
    })
    expect(taken()).toBe(1)
  })

  it('guard: closed and opened again, a press takes them again', () => {
    peek()
    openIt()
    act(() => {
      fireEvent.pointerDown(document.querySelector('[data-edge-peek-box] [data-plain]') as HTMLElement)
    })
    esc()
    expectClosed()
    openIt()
    act(() => {
      fireEvent.pointerDown(document.querySelector('[data-edge-peek-box] [data-plain]') as HTMLElement)
    })
    expect(taken()).toBe(2)
  })
}
)
