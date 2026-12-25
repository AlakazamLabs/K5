// @vitest-environment jsdom
// Desktop windows holding real Browser panes (macOS underlay), with the
// pages' pictures slowed down. Fail loud:
//  - a plain press (a click to focus) freezes nothing: no hide, the page
//    keeps its hole and its input, so a click into it next is not lost;
//  - a drag does not move the window until the page's hide has landed
//    (the picture painted, then the hide), however slow the picture is;
//  - a window with no page holds before moving onto another window's page
//    until that page's hide has landed;
//  - the snap outline shows over a page only once that page is hidden;
//  - let go while held, the window lands only once its page is hidden.
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup } from '@testing-library/react'
import { useRef } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { useWindowFocusStore } from '@/stores/window-focus'
import { useBrowserLayeringStore } from '@/stores/browser-layering'
import { overlayClaims, resetBrowserOverlaysForTest } from '@/lib/browser-overlay'
import type { PageLayers } from '@/lib/page-layers'
import { BrowserPane } from '@/components/BrowserPane/BrowserPane'
import { DesktopWindowFrame } from './DesktopWindowFrame'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async () => null),
}))

vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'main' }),
}))

vi.mock('@/lib/desktop-chrome', async (orig) => ({
  ...(await orig<typeof import('@/lib/desktop-chrome')>()),
  isMacPlatform: () => true,
}))

class ResizeObserverStub {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

const DOCK = { x: 400, y: 72, width: 640, height: 480 }
const JPEG = new Uint8Array([0xff, 0xd8, 0xff, 0xd9]).buffer

function calls(): [string, unknown][] {
  return vi.mocked(invoke).mock.calls.map((c) => [String(c[0]), c[1]])
}

async function flush(): Promise<void> {
  await act(async () => {
    for (let i = 0; i < 6; i++) await Promise.resolve()
  })
}

async function frames(n: number): Promise<void> {
  for (let i = 0; i < n; i++) {
    await act(async () => {
      await new Promise<void>((r) => requestAnimationFrame(() => r()))
    })
    await flush()
  }
}

const pointer = (el: Element, type: string, x: number, y: number): void =>
  act(() => void el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0 })))

let pictures: Array<{ itemId: string; give: (bytes: ArrayBuffer) => void }> = []

beforeAll(() => {
  HTMLElement.prototype.setPointerCapture = () => {}
  HTMLElement.prototype.releasePointerCapture = () => {}
})

beforeEach(() => {
  resetBrowserOverlaysForTest()
  useBrowserLayeringStore.setState({ mode: 'underlay', failed: null })
  useWindowFocusStore.setState({ isFocused: true })
  useSettingsStore.setState({ settingsOpen: false })
  usePageViewStore.setState({ page: 'agents' })
  pictures = []
  vi.mocked(invoke).mockReset()
  vi.mocked(invoke).mockImplementation(async (cmd: string, args?: unknown) => {
    // A slow picture: it comes only when the test gives it.
    if (cmd === 'browser_snapshot') {
      const itemId = (args as { itemId: string }).itemId
      return new Promise<ArrayBuffer>((give) => pictures.push({ itemId, give }))
    }
    return null
  })
  globalThis.ResizeObserver = ResizeObserverStub as unknown as typeof ResizeObserver
  // Boxes as laid out: the work area at the origin, and everything in a
  // window as that window's box (its style, not its transform: a dock's
  // box is where its native page sits until it is placed again).
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const r = (x: number, y: number, w: number, h: number): DOMRect =>
      ({ x, y, width: w, height: h, left: x, top: y, right: x + w, bottom: y + h, toJSON: () => ({}) }) as DOMRect
    if (this.hasAttribute('data-area')) return r(0, 0, 1200, 800)
    const win = this.closest('[data-desktop-window]') as HTMLElement | null
    if (win) return r(parseFloat(win.style.left), parseFloat(win.style.top), parseFloat(win.style.width), parseFloat(win.style.height))
    return r(DOCK.x, DOCK.y, DOCK.width, DOCK.height)
  })
  let n = 0
  URL.createObjectURL = vi.fn(() => `blob:desk-${++n}`)
  URL.revokeObjectURL = vi.fn()
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  resetBrowserOverlaysForTest()
})

const NOOP = (): void => {}

/** One window; `page` puts a Browser pane in it. */
function Win({ id, px, page, outline, onPlace = NOOP }: { id: string; px: { x: number; y: number; w: number; h: number }; page: boolean; outline: React.RefObject<HTMLDivElement | null>; onPlace?: () => void }): React.JSX.Element {
  return (
    <DesktopWindowFrame
      id={id}
      title={id}
      px={px}
      area={{ w: 1200, h: 800 }}
      z={1}
      shown
      inert={false}
      freePx={px}
      slotted={false}
      front
      filled={false}
      closable
      groupIndex={0}
      onFocus={NOOP}
      onMinimise={NOOP}
      onToggleFill={NOOP}
      onClose={NOOP}
      onPlace={onPlace}
      onSnap={NOOP}
      outline={outline}
    >
      {page ? <BrowserPane itemId={id} tabId={`tab-${id}`} paneGroupId={`pg-${id}`} url="https://example.com" /> : <div />}
    </DesktopWindowFrame>
  )
}

/** Window w1 (dragged), with or without a page; window w2 with a page at `other`. */
function Two({ page, other, onPlace }: { page: boolean; other: { x: number; y: number; w: number; h: number }; onPlace?: () => void }): React.JSX.Element {
  const outline = useRef<HTMLDivElement>(null)
  return (
    <div data-area="">
      <div ref={outline} data-outline="" style={{ display: 'none' }} />
      <Win id="w2" px={other} page outline={outline} />
      <Win id="w1" px={{ x: 100, y: 100, w: 400, h: 300 }} page={page} outline={outline} onPlace={onPlace} />
    </div>
  )
}

function Desk(): React.JSX.Element {
  const outline = useRef<HTMLDivElement>(null)
  return (
    <div data-area="">
      <div ref={outline} style={{ display: 'none' }} />
      <DesktopWindowFrame
        id="w1"
        title="Browser"
        px={{ x: 100, y: 100, w: 400, h: 300 }}
        area={{ w: 1200, h: 800 }}
        z={1}
        shown
        inert={false}
        freePx={{ x: 100, y: 100, w: 400, h: 300 }}
        slotted={false}
        front
        filled={false}
        closable
        groupIndex={0}
        onFocus={() => {}}
        onMinimise={() => {}}
        onToggleFill={() => {}}
        onClose={() => {}}
        onPlace={() => {}}
        onSnap={() => {}}
        outline={outline}
      >
        <BrowserPane itemId="w1" tabId="tab-w1" paneGroupId="pg-w1" url="https://example.com" />
      </DesktopWindowFrame>
    </div>
  )
}

async function mount(): Promise<void> {
  renderInPrimaryRoom(<Desk />)
  await flush()
  await frames(3)
  expect(calls().map((c) => c[0])).toContain('browser_create')
}

const bar = (): HTMLElement => document.querySelector('[data-desktop-window="w1"] [data-desktop-titlebar]') as HTMLElement
const win = (): HTMLElement => document.querySelector('[data-desktop-window="w1"]') as HTMLElement
const onScreen = (id = 'w1'): boolean => document.querySelector(`[data-desktop-window="${id}"] [data-browser-live]`) !== null
const hides = (id = 'w1'): number =>
  calls().filter((c) => c[0] === 'browser_set_visible' && !(c[1] as { visible: boolean; itemId: string }).visible && (c[1] as { itemId: string }).itemId === id).length

/** Give every picture asked for so far, and let each one load. */
async function givePictures(): Promise<void> {
  for (const p of pictures.splice(0)) act(() => p.give(JPEG))
  await flush()
  for (const img of document.querySelectorAll('img[data-browser-freeze]')) {
    act(() => {
      img.dispatchEvent(new Event('load'))
    })
  }
}

async function mountTwo(page: boolean, other: { x: number; y: number; w: number; h: number }, onPlace?: () => void): Promise<void> {
  renderInPrimaryRoom(<Two page={page} other={other} onPlace={onPlace} />)
  await flush()
  await frames(3)
  expect(calls().filter((c) => c[0] === 'browser_create').length).toBe(page ? 2 : 1)
}

/** The window's box on screen now (its style plus its transform). */
function drawnBox(): { x: number; y: number; w: number; h: number } {
  const m = /translate3d\((-?[\d.]+)px, (-?[\d.]+)px/.exec(win().style.transform)
  return {
    x: parseFloat(win().style.left) + (m ? parseFloat(m[1]) : 0),
    y: parseFloat(win().style.top) + (m ? parseFloat(m[2]) : 0),
    w: parseFloat(win().style.width),
    h: parseFloat(win().style.height),
  }
}
const overlaps = (a: { x: number; y: number; w: number; h: number }, b: { x: number; y: number; w: number; h: number }): boolean =>
  a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h

describe('a Desktop window with a Browser page', () => {
  it('guard: a plain click freezes nothing: no hide, and the page keeps its hole and input for the next click', async () => {
    await mount()
    const start = calls().length
    pointer(bar(), 'pointerdown', 300, 110)
    await flush()
    pointer(bar(), 'pointerup', 300, 110)
    await flush()
    await frames(2)
    expect(overlayClaims()).toEqual([])
    expect(hides()).toBe(0)
    expect(onScreen()).toBe(true)
    const sent = calls().slice(start).filter((c) => c[0] === 'browser_set_page_layers').map((c) => (c[1] as { layers: PageLayers }).layers)
    for (const set of sent) {
      expect(set.layers[0].mode).toBe('live')
      expect(set.layers[0].minus).toEqual([])
    }
    expect(document.querySelector('img[data-browser-freeze]')).toBeNull()
  })

  it('guard: a drag with a slow picture: the window moves only once the hide has landed', async () => {
    await mount()
    // The moment the window first moves: was the page's hide sent, and was
    // the page already marked off screen?
    let firstMove: { hides: number; onScreen: boolean } | null = null
    const watch = new MutationObserver(() => {
      if (!firstMove && win().style.transform !== '') firstMove = { hides: hides(), onScreen: onScreen() }
    })
    watch.observe(win(), { attributes: true, attributeFilter: ['style'] })
    pointer(bar(), 'pointerdown', 300, 110)
    pointer(bar(), 'pointermove', 340, 150)
    await flush()
    // The picture is on its way (asked at the press), the page still shows.
    expect(pictures.length).toBeGreaterThan(0)
    await frames(2)
    expect(win().style.transform).toBe('')
    for (const p of pictures.splice(0)) act(() => p.give(JPEG))
    await flush()
    const img = document.querySelector('img[data-browser-freeze]') as HTMLImageElement
    expect(img).not.toBeNull()
    act(() => {
      img.dispatchEvent(new Event('load'))
    })
    await frames(6)
    watch.disconnect()
    expect(win().style.transform).toBe('translate3d(40px, 40px, 0)')
    expect(firstMove).toEqual({ hides: 1, onScreen: false })
    pointer(bar(), 'pointerup', 340, 150)
  })

  it('guard: a window with no page holds before moving onto another window\'s page until that page\'s hide has landed', async () => {
    const OTHER = { x: 800, y: 100, w: 300, h: 300 }
    await mountTwo(false, OTHER)
    // Each time the window moves: is it over the other page, and was that
    // page's hide in by then?
    const seen: Array<{ over: boolean; hides: number; onScreen: boolean }> = []
    const watch = new MutationObserver(() => seen.push({ over: overlaps(drawnBox(), OTHER), hides: hides('w2'), onScreen: onScreen('w2') }))
    watch.observe(win(), { attributes: true, attributeFilter: ['style'] })
    pointer(bar(), 'pointerdown', 300, 110)
    // Slowly toward it, then onto it.
    for (const x of [304, 340, 400, 480, 560, 700, 800]) {
      pointer(bar(), 'pointermove', x, 110)
      await frames(1)
    }
    await givePictures()
    await frames(6)
    watch.disconnect()
    expect(overlaps(drawnBox(), OTHER)).toBe(true)
    const firstOver = seen.find((m) => m.over)
    expect(firstOver).toEqual({ over: true, hides: 1, onScreen: false })
    pointer(bar(), 'pointerup', 800, 110)
  })

  it('guard: the snap outline shows over a page only once that page is hidden', async () => {
    // The other page lies in the left half: the snap outline for the left edge covers it.
    const OTHER = { x: 20, y: 450, w: 300, h: 300 }
    await mountTwo(false, OTHER)
    const outline = document.querySelector('[data-outline]') as HTMLElement
    let shownWith: { hides: number; onScreen: boolean } | null = null
    const watch = new MutationObserver(() => {
      if (!shownWith && outline.style.display === 'block') shownWith = { hides: hides('w2'), onScreen: onScreen('w2') }
    })
    watch.observe(outline, { attributes: true, attributeFilter: ['style'] })
    pointer(bar(), 'pointerdown', 300, 110)
    pointer(bar(), 'pointermove', 200, 300)
    await frames(1)
    pointer(bar(), 'pointermove', 2, 300)
    await frames(2)
    await givePictures()
    await frames(6)
    watch.disconnect()
    expect(outline.style.display).toBe('block')
    expect(shownWith).toEqual({ hides: 1, onScreen: false })
    pointer(bar(), 'pointerup', 2, 300)
  })

  it('guard: let go while held, the window lands only once its own page is hidden', async () => {
    const place = vi.fn()
    await mountTwo(true, { x: 800, y: 500, w: 300, h: 200 }, place)
    // The moment it lands: was its page's hide in by then?
    let landedWith: { hides: number; onScreen: boolean } | null = null
    const watch = new MutationObserver(() => {
      if (!landedWith && win().style.left !== '100px') landedWith = { hides: hides('w1'), onScreen: onScreen('w1') }
    })
    watch.observe(win(), { attributes: true, attributeFilter: ['style'] })
    pointer(bar(), 'pointerdown', 300, 110)
    pointer(bar(), 'pointermove', 340, 150)
    // Let go at once, the picture still on its way.
    pointer(bar(), 'pointerup', 340, 150)
    await frames(1)
    await givePictures()
    await frames(6)
    watch.disconnect()
    expect(place).toHaveBeenCalledTimes(1)
    expect(win().style.left).toBe('140px')
    expect(landedWith).toEqual({ hides: 1, onScreen: false })
  })

  it.each([1.25, 0.8])('guard: at app zoom %s the picture is drawn at the page\'s size in CSS px', async (z) => {
    const w = window as unknown as { __k2Zoom?: number }
    w.__k2Zoom = z
    try {
      await mount()
      pointer(bar(), 'pointerdown', 300, 110)
      pointer(bar(), 'pointermove', 340, 150)
      await flush()
      await frames(2)
      for (const p of pictures.splice(0)) act(() => p.give(JPEG))
      await flush()
      const img = document.querySelector('img[data-browser-freeze]') as HTMLImageElement
      expect(img).not.toBeNull()
      // The dock measures 400x300 (window px): its picture is that over the zoom.
      expect([img.style.width, img.style.height]).toEqual([`${400 / z}px`, `${300 / z}px`])
      pointer(bar(), 'pointerup', 340, 150)
    } finally {
      delete w.__k2Zoom
    }
  })
})
