// @vitest-environment jsdom
// The hidden sidebar's edge (EdgePeek.tsx, peek-hooks.ts) and what keeps it
// shut, through the real rule (lib/page-held.ts): a modal dialog, something
// over the page, the pointer in a popover or menu. A popover that stays
// open somewhere and covers nothing (a tour callout, the call popover,
// Usage, Keep awake) doesn't: a rest at the edge, a click on the zone and
// the handle all bring it.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { forwardRef, useState } from 'react'

const names = vi.hoisted(() => ({ value: '' }))
const strips = vi.hoisted(() => ({ calls: [] as Array<[string, unknown]> }))
const env = vi.hoisted(() => ({ front: true, reduced: false, zoom: 1, scale: 1 }))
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
vi.mock('@/lib/app-zoom', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/app-zoom')>()),
  appZoom: () => env.zoom,
  clientToCssPx: (px: number) => px / env.zoom,
  boxScale: () => env.scale,
}))

import { EdgePeek } from './EdgePeek'
import { EDGE_CLOSE_MS, EDGE_DWELL_MS } from './edge-peek'
import { GapEdge, GapEdgeLayer } from './GapEdge'
import { resetBrowserOverlaysForTest } from '@/lib/browser-overlay'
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
  Object.assign(env, { front: true, reduced: false, zoom: 1, scale: 1 })
  boxes.zone = null
  boxes.slot = { left: 0, top: 0, width: 0, height: 800 }
  boxes.area = { left: 0, top: 0, width: 900, height: 800 }
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    if (this.hasAttribute('data-edge-peek-zone')) return rectOf(boxes.zone ?? styleBox(this))
    if (this.hasAttribute('data-edge-peek')) return rectOf(boxes.slot)
    if (this.hasAttribute('data-call-tile-area')) return rectOf(boxes.area)
    // Something the test opened on the page: drawn, in the window.
    if (this.closest('[data-test-extra]')) return rectOf(this.getAttribute('data-test-box') ? JSON.parse(this.getAttribute('data-test-box')!) : { left: 400, top: 100, width: 300, height: 200 })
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

function Peek(): React.JSX.Element {
  // Layout's row gives a gap layer to the resize edges.
  const [layer, setLayer] = useState<HTMLDivElement | null>(null)
  return (
    <div>
      <GapEdgeLayer value={layer}>
        <EdgePeek width={260}>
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

function peek(): ReturnType<typeof render> {
  return render(<Peek />)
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


/** Something open on the page, as the app draws it. */
function shown(role: string, label: string, attrs: Record<string, string> = {}): HTMLElement {
  const el = extra()
  el.setAttribute('role', role)
  el.setAttribute('aria-label', label)
  for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, v)
  el.innerHTML = '<button type="button">inside</button>'
  return el
}

/** The three ways to bring it: a rest at the edge, a click on the zone, the handle. */
function opensBy(way: 'hover' | 'zone' | 'handle'): boolean {
  if (way === 'hover') {
    move(300)
    move(4)
    wait(EDGE_DWELL_MS * 2)
  } else if (way === 'zone') {
    act(() => {
      fireEvent.pointerDown(zone()!, { button: 0 })
    })
  } else {
    act(() => {
      fireEvent.click(document.querySelector('[data-edge-peek-handle]')!)
    })
  }
  return box() !== null
}

const WAYS = ['hover', 'zone', 'handle'] as const

/** Popovers that stay open and cover nothing. */
const STAYING: Array<[string, () => HTMLElement]> = [
  ['a tour callout', () => shown('dialog', 'Step 2 of 8: your agents are here')],
  ['the call popover', () => shown('dialog', 'Call in website')],
  ['Usage', () => shown('dialog', 'Subscription usage', { 'data-testid': 'subscription-usage-menu' })],
  ['Keep awake', () => shown('dialog', 'Keep awake', { 'data-testid': 'keep-awake-menu' })],
]

describe('the hidden sidebar: what keeps its edge shut', () => {
  for (const [what, open] of STAYING) {
    for (const way of WAYS) {
      it(`guard: ${what} open elsewhere doesn't keep it shut (${way})`, () => {
        open()
        peek()
        expect(opensBy(way)).toBe(true)
      })
    }
  }

  for (const way of WAYS) {
    it(`guard: a modal dialog keeps it shut (${way})`, () => {
      shown('dialog', 'Delete this agent?', { 'aria-modal': 'true' })
      peek()
      expect(opensBy(way)).toBe(false)
    })
  }

  // A modal nobody can see (mounted in a tab or page kept but not shown,
  // faded out, without a size, off screen) doesn't keep it shut.
  const UNSEEN: Array<[string, (el: HTMLElement) => void]> = [
    ['inert', (el) => el.setAttribute('inert', '')],
    ['under an inert page', (el) => {
      const page = extra()
      page.setAttribute('inert', '')
      page.appendChild(el)
    }],
    ['faded out', (el) => (el.style.opacity = '0')],
    ['in a faded-out box', (el) => {
      const box = extra()
      box.style.opacity = '0'
      box.appendChild(el)
    }],
    ['without a size', (el) => el.setAttribute('data-test-box', JSON.stringify({ left: 0, top: 0, width: 0, height: 0 }))],
    ['off screen', (el) => el.setAttribute('data-test-box', JSON.stringify({ left: -2000, top: 100, width: 300, height: 200 }))],
  ]
  for (const [how, hide] of UNSEEN) {
    it(`guard: a modal dialog nobody can see (${how}) doesn't keep it shut`, () => {
      hide(shown('dialog', 'Delete this agent?', { 'aria-modal': 'true' }))
      peek()
      expect(opensBy('hover')).toBe(true)
    })
  }

  it('guard: the pointer inside a popover at the edge keeps it shut', () => {
    const pop = shown('dialog', 'Keep awake')
    const inside = pop.querySelector('button')!
    const at = vi.fn((): Element | null => inside)
    Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: at })
    peek()
    expect(opensBy('hover')).toBe(false)
    expect(at).toHaveBeenCalled()
    // The pointer out of it, on the page: it opens.
    at.mockReturnValue(document.body)
    expect(opensBy('hover')).toBe(true)
    delete (document as { elementFromPoint?: unknown }).elementFromPoint
  })

  it('guard: its own menu open while the sidebar is out keeps it out, as before', () => {
    peek()
    expect(opensBy('hover')).toBe(true)
    const menu = document.createElement('div')
    menu.setAttribute('role', 'menu')
    menu.setAttribute('aria-modal', 'true')
    document.querySelector('[data-edge-peek-box]')!.appendChild(menu)
    move(5)
    wait(EDGE_CLOSE_MS * 3)
    expect(document.querySelector('[data-edge-peek-panel][data-shown]')).not.toBeNull()
  })
})
