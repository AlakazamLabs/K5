// @vitest-environment jsdom
// A window's drag or resize always ends, fail loud: the window closing (an
// unmount) mid-drag or mid-resize, or the pointer capture going away (the
// app window losing focus), leaves no claim on the browser pages (they would
// stay frozen, app-wide) and no outline on screen.

import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render } from '@testing-library/react'
import { useRef } from 'react'
import { DesktopWindowFrame } from './DesktopWindowFrame'
import { overlayClaims } from '@/lib/browser-overlay'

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
