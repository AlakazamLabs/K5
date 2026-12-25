// @vitest-environment jsdom
// A window's drag or resize always ends, fail loud: the window closing (an
// unmount) mid-drag or mid-resize, or the pointer capture going away (the
// app window losing focus), leaves no claim on the browser pages (they would
// stay frozen, app-wide) and no outline on screen.

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { useRef } from 'react'
import { DesktopWindowFrame, PAGE_HOLD_MS } from './DesktopWindowFrame'
import { overlayClaims, rectsOverlap, type OverlayClaim, type OverlayRect } from '@/lib/browser-overlay'
import { BROWSER_PREFETCH, BROWSER_PREFETCH_DROP } from '@/components/BrowserPane/stillCache'

beforeAll(() => {
  // jsdom has no pointer capture.
  HTMLElement.prototype.setPointerCapture = () => {}
  HTMLElement.prototype.releasePointerCapture = () => {}
  if (typeof globalThis.requestAnimationFrame !== 'function') {
    vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => setTimeout(() => cb(0), 0) as unknown as number)
    vi.stubGlobal('cancelAnimationFrame', (id: number) => clearTimeout(id))
  }
})

afterEach(() => cleanup())

interface HarnessProps {
  show: boolean
  shown?: boolean
  filled?: boolean
  fixed?: boolean
  px?: { x: number; y: number; w: number; h: number }
  onPlace?: () => void
  onSnap?: () => void
  onToggleFill?: () => void
}

const FREE = { x: 100, y: 100, w: 400, h: 300 }

function Harness({ show, shown = true, filled = false, fixed = false, px = FREE, onPlace = () => {}, onSnap = () => {}, onToggleFill = () => {} }: HarnessProps): React.JSX.Element {
  const outline = useRef<HTMLDivElement>(null)
  return (
    <div>
      <div ref={outline} data-outline="" style={{ display: 'none' }} />
      {show ? (
        <DesktopWindowFrame
          id="t1"
          title="Shell"
          px={px}
          area={{ w: 1200, h: 800 }}
          z={1}
          shown={shown}
          inert={false}
          freePx={{ x: 100, y: 100, w: 400, h: 300 }}
          slotted={false}
          front
          filled={filled}
          fixed={fixed}
          closable
          groupIndex={0}
          onFocus={() => {}}
          onMinimise={() => {}}
          onToggleFill={onToggleFill}
          onClose={() => {}}
          onPlace={onPlace}
          onSnap={onSnap}
          outline={outline}
        >
          <div data-body="" />
        </DesktopWindowFrame>
      ) : null}
    </div>
  )
}

const pointer = (el: Element, type: string, x: number, y: number): void =>
  act(() => void el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0 })))

const q = (sel: string): HTMLElement => document.querySelector(sel) as HTMLElement
const outline = (): HTMLElement => q('[data-outline]')

describe('DesktopWindowFrame: a drag or resize always ends', () => {
  it('guard: the window going away mid-drag releases the browser pages and hides the outline', () => {
    const base = overlayClaims().length
    const r = render(<Harness show />)
    const bar = q('[data-desktop-titlebar]')
    pointer(bar, 'pointerdown', 200, 110)
    // Over the left edge: the snap outline shows.
    pointer(bar, 'pointermove', 4, 300)
    expect(overlayClaims().length).toBe(base + 1)
    expect(outline().style.display).toBe('block')
    r.rerender(<Harness show={false} />)
    expect(overlayClaims().length).toBe(base)
    expect(outline().style.display).toBe('none')
  })

  it('guard: the window going away mid-resize releases the browser pages and hides the outline', () => {
    const base = overlayClaims().length
    const r = render(<Harness show />)
    const handle = q('[data-desktop-resize="se"]')
    pointer(handle, 'pointerdown', 500, 400)
    pointer(handle, 'pointermove', 560, 450)
    expect(overlayClaims().length).toBe(base + 1)
    expect(outline().style.display).toBe('block')
    r.rerender(<Harness show={false} />)
    expect(overlayClaims().length).toBe(base)
    expect(outline().style.display).toBe('none')
  })

  it('guard: losing the pointer capture ends a drag: no claim, no outline, no transform', () => {
    const base = overlayClaims().length
    render(<Harness show />)
    const bar = q('[data-desktop-titlebar]')
    const frame = q('[data-desktop-window="t1"]')
    pointer(bar, 'pointerdown', 200, 110)
    pointer(bar, 'pointermove', 4, 300)
    expect(frame.hasAttribute('data-dragging')).toBe(true)
    act(() => void bar.dispatchEvent(new Event('lostpointercapture')))
    expect(overlayClaims().length).toBe(base)
    expect(outline().style.display).toBe('none')
    expect(frame.hasAttribute('data-dragging')).toBe(false)
    expect(frame.style.transform).toBe('')
  })

  it('guard: losing the pointer capture ends a resize', () => {
    const base = overlayClaims().length
    render(<Harness show />)
    const handle = q('[data-desktop-resize="w"]')
    pointer(handle, 'pointerdown', 100, 200)
    pointer(handle, 'pointermove', 60, 200)
    expect(overlayClaims().length).toBe(base + 1)
    act(() => void handle.dispatchEvent(new Event('lostpointercapture')))
    expect(overlayClaims().length).toBe(base)
    expect(outline().style.display).toBe('none')
  })

  it('a normal release ends once: a later capture loss or unmount changes nothing', () => {
    const base = overlayClaims().length
    const r = render(<Harness show />)
    const bar = q('[data-desktop-titlebar]')
    pointer(bar, 'pointerdown', 200, 110)
    pointer(bar, 'pointermove', 260, 300)
    pointer(bar, 'pointerup', 260, 300)
    act(() => void bar.dispatchEvent(new Event('lostpointercapture')))
    r.rerender(<Harness show={false} />)
    expect(overlayClaims().length).toBe(base)
  })

  it('guard: placing that throws still lets the pages go, after a drag and after a resize', () => {
    const base = overlayClaims().length
    const quiet = (e: ErrorEvent): void => e.preventDefault()
    window.addEventListener('error', quiet)
    const err = vi.spyOn(console, 'error').mockImplementation(() => {})
    try {
      render(
        <Harness
          show
          onPlace={() => {
            throw new Error('place failed')
          }}
        />,
      )
      const bar = q('[data-desktop-titlebar]')
      pointer(bar, 'pointerdown', 200, 110)
      pointer(bar, 'pointermove', 260, 170)
      expect(overlayClaims().length).toBe(base + 1)
      pointer(bar, 'pointerup', 260, 170)
      expect(overlayClaims().length).toBe(base)
      const handle = q('[data-desktop-resize="se"]')
      pointer(handle, 'pointerdown', 500, 400)
      pointer(handle, 'pointermove', 560, 450)
      expect(overlayClaims().length).toBe(base + 1)
      pointer(handle, 'pointerup', 560, 450)
      expect(overlayClaims().length).toBe(base)
    } finally {
      window.removeEventListener('error', quiet)
      err.mockRestore()
    }
  })

  it('guard: the app window losing focus mid-drag ends it (no capture, so no release may come)', () => {
    const base = overlayClaims().length
    render(<Harness show />)
    const bar = q('[data-desktop-titlebar]')
    const frame = q('[data-desktop-window="t1"]')
    pointer(bar, 'pointerdown', 200, 110)
    pointer(bar, 'pointermove', 260, 170)
    expect(frame.hasAttribute('data-dragging')).toBe(true)
    act(() => void window.dispatchEvent(new Event('blur')))
    expect(overlayClaims().length).toBe(base)
    expect(frame.hasAttribute('data-dragging')).toBe(false)
  })

  it('guard: a resize whose pointer capture fails still follows the pointer and ends on release, both heard on the app window', () => {
    const capture = HTMLElement.prototype.setPointerCapture
    HTMLElement.prototype.setPointerCapture = () => {
      throw new Error('no such pointer')
    }
    try {
      const base = overlayClaims().length
      render(<Harness show />)
      const handle = q('[data-desktop-resize="se"]')
      pointer(handle, 'pointerdown', 500, 400)
      pointer(document.body, 'pointermove', 560, 450)
      expect(outline().style.width).toBe('460px')
      pointer(document.body, 'pointerup', 560, 450)
      expect(overlayClaims().length).toBe(base)
      expect(outline().style.display).toBe('none')
    } finally {
      HTMLElement.prototype.setPointerCapture = capture
    }
  })

  it('guard: the window hidden or filled mid-gesture ends the gesture', () => {
    const base = overlayClaims().length
    const r = render(<Harness show />)
    pointer(q('[data-desktop-resize="se"]'), 'pointerdown', 500, 400)
    pointer(q('[data-desktop-resize="se"]'), 'pointermove', 560, 450)
    expect(overlayClaims().length).toBe(base + 1)
    r.rerender(<Harness show shown={false} />)
    expect(overlayClaims().length).toBe(base)
    expect(outline().style.display).toBe('none')
    r.rerender(<Harness show />)
    const bar = q('[data-desktop-titlebar]')
    pointer(bar, 'pointerdown', 200, 110)
    pointer(bar, 'pointermove', 260, 300)
    expect(q('[data-desktop-window="t1"]').hasAttribute('data-dragging')).toBe(true)
    r.rerender(<Harness show filled />)
    expect(overlayClaims().length).toBe(base)
    expect(q('[data-desktop-window="t1"]').hasAttribute('data-dragging')).toBe(false)
  })

  it('guard: narrow (fixed): no drag and no resize edges, and a gesture going on ends without placing', () => {
    const base = overlayClaims().length
    const r = render(<Harness show fixed />)
    expect(document.querySelector('[data-desktop-resize]')).toBeNull()
    const bar = q('[data-desktop-titlebar]')
    pointer(bar, 'pointerdown', 200, 110)
    pointer(bar, 'pointermove', 260, 300)
    expect(q('[data-desktop-window="t1"]').hasAttribute('data-dragging')).toBe(false)
    expect(overlayClaims().length).toBe(base)
    // Going narrow mid-drag ends the drag.
    r.rerender(<Harness show />)
    pointer(q('[data-desktop-titlebar]'), 'pointerdown', 200, 110)
    pointer(q('[data-desktop-titlebar]'), 'pointermove', 260, 300)
    expect(q('[data-desktop-window="t1"]').hasAttribute('data-dragging')).toBe(true)
    r.rerender(<Harness show fixed />)
    expect(q('[data-desktop-window="t1"]').hasAttribute('data-dragging')).toBe(false)
    expect(overlayClaims().length).toBe(base)
  })
})

describe('DesktopWindowFrame: narrow (fixed) never writes geometry', () => {
  it('guard: fixed: no Fill or Restore button, and a double-click on the title does nothing', () => {
    const fill = vi.fn()
    render(<Harness show fixed onToggleFill={fill} />)
    expect(document.querySelector('[data-desktop-control="fill"]')).toBeNull()
    act(() => void q('[data-desktop-titlebar]').dispatchEvent(new MouseEvent('dblclick', { bubbles: true, cancelable: true })))
    expect(fill).not.toHaveBeenCalled()
    // Minimise stays.
    expect(document.querySelector('[data-desktop-control="min"]')).toBeTruthy()
  })

  it('guard: going narrow mid-drag: no stale wide place is written over the narrow one, and the release commits nothing', () => {
    const place = vi.fn()
    const snap = vi.fn()
    const r = render(<Harness show onPlace={place} onSnap={snap} />)
    const bar = q('[data-desktop-titlebar]')
    pointer(bar, 'pointerdown', 200, 110)
    pointer(bar, 'pointermove', 260, 300)
    const NARROW = { x: 0, y: 0, w: 1200, h: 800 }
    r.rerender(<Harness show fixed px={NARROW} onPlace={place} onSnap={snap} />)
    const win = q('[data-desktop-window="t1"]')
    expect([win.style.left, win.style.top, win.style.width, win.style.height]).toEqual(['0px', '0px', '1200px', '800px'])
    pointer(bar, 'pointermove', 4, 300)
    pointer(bar, 'pointerup', 4, 300)
    expect(place).not.toHaveBeenCalled()
    expect(snap).not.toHaveBeenCalled()
    expect([win.style.left, win.style.top, win.style.width, win.style.height]).toEqual(['0px', '0px', '1200px', '800px'])
  })
})

// A Browser page is a native view: it can't move with the window. Moving
// the window before a page it holds or reaches had gone left a hole where
// the page was (the flash at the start of a drag). A press alone must
// freeze nothing (a click to focus, then a click into the page).
describe('DesktopWindowFrame: Browser pages and a drag', () => {
  // Boxes as laid out: the work area at the origin, a window from its
  // style, a page from `data-box` (x,y,w,h), or inside its window.
  beforeEach(() => {
    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
      const r = (x: number, y: number, w: number, h: number): DOMRect =>
        ({ x, y, width: w, height: h, left: x, top: y, right: x + w, bottom: y + h, toJSON: () => ({}) }) as DOMRect
      if (this.hasAttribute('data-area')) return r(0, 0, 1200, 800)
      const fixed = this.getAttribute('data-box')
      if (fixed) {
        const [x, y, w, h] = fixed.split(',').map(Number)
        return r(x, y, w, h)
      }
      const win = this.closest('[data-desktop-window]') as HTMLElement | null
      if (win) return r(parseFloat(win.style.left), parseFloat(win.style.top), parseFloat(win.style.width), parseFloat(win.style.height))
      return r(0, 0, 0, 0)
    })
  })
  afterEach(() => vi.restoreAllMocks())

  function Desk({ page = true, slotted = false, far, onPlace = () => {} }: { page?: boolean; slotted?: boolean; far?: string; onPlace?: () => void }): React.JSX.Element {
    const outline = useRef<HTMLDivElement>(null)
    return (
      <div data-area="">
        <div ref={outline} data-outline="" style={{ display: 'none' }} />
        {/* Another window's page, where it lies on the desktop. */}
        {far ? <div data-far="" data-box={far} data-browser-live="" /> : null}
        <DesktopWindowFrame
          id="b1"
          title="Browser"
          px={slotted ? { x: 0, y: 0, w: 600, h: 800 } : FREE}
          area={{ w: 1200, h: 800 }}
          z={1}
          shown
          inert={false}
          freePx={FREE}
          slotted={slotted}
          front
          filled={false}
          closable
          groupIndex={0}
          onFocus={() => {}}
          onMinimise={() => {}}
          onToggleFill={() => {}}
          onClose={() => {}}
          onPlace={onPlace}
          onSnap={() => {}}
          outline={outline}
        >
          {/* As BrowserPane marks its dock while the native page is on screen. */}
          {page ? <div data-page="" data-browser-live="" /> : <div />}
        </DesktopWindowFrame>
      </div>
    )
  }

  const frames = async (n: number): Promise<void> => {
    for (let i = 0; i < n; i++) {
      await act(async () => {
        await new Promise<void>((r) => requestAnimationFrame(() => r()))
      })
    }
  }
  const win = (): HTMLElement => q('[data-desktop-window="b1"]')
  const bar = (): HTMLElement => q('[data-desktop-titlebar]')
  /** The page's hide landed: BrowserPane takes the mark off its dock. */
  const gone = (sel: string): void => q(sel).removeAttribute('data-browser-live')
  const dragClaim = (): OverlayClaim | undefined => overlayClaims().find((c) => c.kind === 'drag')

  it('guard: a press freezes nothing (no claim), only asks the desktop\'s pages for pictures ahead', () => {
    const base = overlayClaims().length
    render(<Desk far="900,100,200,200" />)
    const own = vi.fn()
    const other = vi.fn()
    q('[data-page]').addEventListener(BROWSER_PREFETCH, own)
    q('[data-far]').addEventListener(BROWSER_PREFETCH, other)
    pointer(bar(), 'pointerdown', 200, 110)
    expect(overlayClaims().length).toBe(base)
    expect([own.mock.calls.length, other.mock.calls.length]).toEqual([1, 1])
    // A click to focus, then into the page: nothing was frozen at any point.
    pointer(bar(), 'pointerup', 200, 110)
    expect(overlayClaims().length).toBe(base)
  })

  it('guard: past the threshold the own page freezes; the window holds until its hide lands, then catches up in one step', async () => {
    render(<Desk />)
    pointer(bar(), 'pointerdown', 200, 110)
    pointer(bar(), 'pointermove', 230, 140)
    expect(dragClaim()).toBeTruthy()
    pointer(bar(), 'pointermove', 260, 170)
    await frames(4)
    expect(win().style.transform).toBe('')
    gone('[data-page]')
    await frames(1)
    expect(win().style.transform).toBe('translate3d(60px, 60px, 0)')
    pointer(bar(), 'pointerup', 260, 170)
    expect(dragClaim()).toBeUndefined()
  })

  it('guard: a snapped window keeps its slot size until its page is gone', async () => {
    render(<Desk slotted />)
    pointer(bar(), 'pointerdown', 300, 10)
    pointer(bar(), 'pointermove', 340, 60)
    await frames(3)
    expect([win().style.width, win().style.height, win().style.transform]).toEqual(['600px', '800px', ''])
    gone('[data-page]')
    await frames(1)
    expect([win().style.width, win().style.height]).toEqual(['400px', '300px'])
    expect(win().style.transform).not.toBe('')
    pointer(bar(), 'pointerup', 340, 60)
  })

  it('guard: a window with no page: a far page is not frozen; one it nears freezes ahead, and it holds before moving onto it until that page is gone', async () => {
    render(<Desk page={false} far="950,150,200,200" />)
    const far: OverlayRect = { x: 950, y: 150, width: 200, height: 200 }
    pointer(bar(), 'pointerdown', 200, 110)
    pointer(bar(), 'pointermove', 205, 110)
    await frames(1)
    // Nowhere near: not frozen, and the window moves at once.
    expect(rectsOverlap(dragClaim()?.area as OverlayRect, far)).toBe(false)
    expect(win().style.transform).toBe('translate3d(5px, 0px, 0)')
    // Near (within the margin ahead): frozen, not yet under the window.
    pointer(bar(), 'pointermove', 600, 110)
    await frames(1)
    expect(rectsOverlap(dragClaim()?.area as OverlayRect, far)).toBe(true)
    expect(win().style.transform).toBe('translate3d(400px, 0px, 0)')
    // Onto it while it is still on screen: held at the last place.
    pointer(bar(), 'pointermove', 700, 110)
    await frames(3)
    expect(win().style.transform).toBe('translate3d(400px, 0px, 0)')
    gone('[data-far]')
    await frames(1)
    expect(win().style.transform).toBe('translate3d(500px, 0px, 0)')
    pointer(bar(), 'pointerup', 700, 110)
  })

  it('guard: a fast flick freezes pages further ahead (the margin grows with the pointer\'s speed)', async () => {
    render(<Desk page={false} far="950,150,200,200" />)
    const far: OverlayRect = { x: 950, y: 150, width: 200, height: 200 }
    pointer(bar(), 'pointerdown', 200, 110)
    pointer(bar(), 'pointermove', 205, 110)
    await frames(1)
    expect(rectsOverlap(dragClaim()?.area as OverlayRect, far)).toBe(false)
    // 95 px in one move: far beyond the least margin, the page freezes now.
    pointer(bar(), 'pointermove', 300, 110)
    await frames(1)
    expect(rectsOverlap(dragClaim()?.area as OverlayRect, far)).toBe(true)
    pointer(bar(), 'pointerup', 300, 110)
  })

  it('a page that never goes holds the window no longer than PAGE_HOLD_MS', async () => {
    render(<Desk />)
    pointer(bar(), 'pointerdown', 200, 110)
    pointer(bar(), 'pointermove', 260, 170)
    await frames(2)
    expect(win().style.transform).toBe('')
    await act(async () => {
      await new Promise((r) => setTimeout(r, PAGE_HOLD_MS + 40))
    })
    await frames(2)
    expect(win().style.transform).toBe('translate3d(60px, 60px, 0)')
    pointer(bar(), 'pointerup', 260, 170)
  })

  it('the pointer over a title bar warms the desktop\'s pages; leaving with no drag lets those pictures go', () => {
    render(<Desk far="900,100,200,200" />)
    const asked = vi.fn()
    const dropped = vi.fn()
    q('[data-far]').addEventListener(BROWSER_PREFETCH, asked)
    q('[data-far]').addEventListener(BROWSER_PREFETCH_DROP, dropped)
    act(() => void bar().dispatchEvent(new MouseEvent('pointerover', { bubbles: true })))
    expect(asked).toHaveBeenCalledTimes(1)
    act(() => void bar().dispatchEvent(new MouseEvent('pointerout', { bubbles: true })))
    expect(dropped).toHaveBeenCalledTimes(1)
  })

  it('guard: a drag that ends lets go of the pictures taken ahead for pages it never reached', async () => {
    render(<Desk page={false} far="1000,600,150,150" />)
    const far: OverlayRect = { x: 1000, y: 600, width: 150, height: 150 }
    const dropped = vi.fn()
    q('[data-far]').addEventListener(BROWSER_PREFETCH_DROP, dropped)
    pointer(bar(), 'pointerdown', 200, 110)
    pointer(bar(), 'pointermove', 205, 110)
    await frames(1)
    expect(rectsOverlap(dragClaim()?.area as OverlayRect, far)).toBe(false)
    pointer(bar(), 'pointerup', 205, 110)
    expect(dropped).toHaveBeenCalledTimes(1)
  })

  it('guard: let go in a fast flick before a frame drew it, the page where it lands freezes and it lands once that page is gone', async () => {
    const onPlace = vi.fn()
    render(<Desk page={false} far="950,150,200,200" onPlace={onPlace} />)
    const far: OverlayRect = { x: 950, y: 150, width: 200, height: 200 }
    pointer(bar(), 'pointerdown', 200, 110)
    pointer(bar(), 'pointermove', 205, 110)
    await frames(1)
    expect(rectsOverlap(dragClaim()?.area as OverlayRect, far)).toBe(false)
    // Onto the page and let go, no frame between.
    pointer(bar(), 'pointermove', 700, 110)
    pointer(bar(), 'pointerup', 700, 110)
    expect(rectsOverlap(dragClaim()?.area as OverlayRect, far)).toBe(true)
    expect(onPlace).not.toHaveBeenCalled()
    gone('[data-far]')
    await frames(2)
    expect(onPlace).toHaveBeenCalledTimes(1)
    expect(dragClaim()).toBeUndefined()
  })

  it.each([1.25, 0.8])('guard: at app zoom %s the reach is in measured px (the window and the margin scaled into the measured work area)', (z) => {
    const w = window as unknown as { __k2Zoom?: number }
    w.__k2Zoom = z
    try {
      vi.mocked(HTMLElement.prototype.getBoundingClientRect).mockImplementation(function (this: HTMLElement) {
        const r = (x: number, y: number, bw: number, bh: number): DOMRect =>
          ({ x, y, width: bw, height: bh, left: x, top: y, right: x + bw, bottom: y + bh, toJSON: () => ({}) }) as DOMRect
        return this.hasAttribute('data-area') ? r(0, 0, 1200 * z, 800 * z) : r(0, 0, 0, 0)
      })
      render(<Desk page={false} />)
      pointer(bar(), 'pointerdown', 200, 110)
      pointer(bar(), 'pointermove', 205, 110)
      // The window (100,100, 400x300 CSS px) and the least margin (120 CSS px), measured.
      const a = dragClaim()?.area as OverlayRect
      expect(a.x).toBeCloseTo(0)
      expect(a.y).toBeCloseTo(0)
      expect(a.width).toBeCloseTo(Math.min(1200 * z, 500 * z + 120 * z))
      expect(a.height).toBeCloseTo(Math.min(800 * z, 400 * z + 120 * z))
      pointer(bar(), 'pointerup', 205, 110)
    } finally {
      delete w.__k2Zoom
    }
  })
})
