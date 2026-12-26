// @vitest-environment jsdom
//
// The Hidden sidebar and the window's buttons (macOS, Desktop mode): drawn,
// it shows the buttons and marks its slot. Before it closes on its own it
// asks where the pointer really is (the page hears nothing over the native
// buttons or once the pointer has left the window): on or by the buttons, or
// on the corner strip, it stays; anywhere else, out of the window or no
// answer, it closes. Window px are compared with window px at every zoom,
// whichever units the engine reports rectangles in.

import { cleanup, render } from '@testing-library/react'
import { useRef } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ at: null as null | { x: number; y: number }, zoom: 1, box: 1 }))
vi.mock('@/lib/desktop-mode/window-cursor', async (orig) => ({
  ...(await orig<typeof import('@/lib/desktop-mode/window-cursor')>()),
  cursorInWindow: () => Promise.resolve(h.at),
}))
vi.mock('@/lib/app-zoom', async (orig) => ({
  ...(await orig<typeof import('@/lib/app-zoom')>()),
  appZoom: () => h.zoom,
  boxScale: () => h.box,
}))

import { pointerOnCorner, usePeekButtons } from './peek-buttons'
import { __resetWindowButtonsForTests, windowButtonFacts } from '@/lib/desktop-mode/window-buttons'
import type { EdgePeekController } from './edge-peek'

/** The page as an engine reports it at app zoom `zoom`: `windowPx` true,
 *  rectangles in window px (Chromium, WebKit 18.2+); false, unzoomed px
 *  (older WebKit). The strip: the slid-in sidebar's width (260 window px)
 *  by the top bar (38 at 100 %). */
function engine(zoom: number, windowPx: boolean): void {
  const u = windowPx ? 1 : 1 / zoom
  h.zoom = zoom
  h.box = windowPx ? zoom : 1
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    const box = (w: number, hh: number) => ({ x: 0, y: 0, left: 0, top: 0, right: w, bottom: hh, width: w, height: hh, toJSON: () => ({}) }) as DOMRect
    if (this.hasAttribute('data-desktop-sidebar-top')) return box(260 * zoom * u, 38 * zoom * u)
    return box(0, 0)
  })
}

let stay: (() => Promise<boolean> | null) | null = null
const ctl = { setStay: (fn: typeof stay) => (stay = fn) } as unknown as EdgePeekController

function Peek({ on, away }: { on: boolean; away: boolean }): React.JSX.Element {
  const zone = useRef<HTMLDivElement>(null)
  usePeekButtons(ctl, zone, on)
  return (
    <div data-desktop-shell="" data-lights-away={away ? '' : undefined} data-testid="row">
      <div data-edge-peek="" data-testid="slot">
        <div ref={zone} data-edge-peek-zone="" />
      </div>
      <div data-desktop-sidebar-top="" />
    </div>
  )
}

beforeEach(() => {
  h.at = null
  stay = null
})
afterEach(() => {
  cleanup()
  __resetWindowButtonsForTests()
  vi.restoreAllMocks()
})

describe('the Hidden sidebar and the window\'s buttons', () => {
  it('guard: drawn: the buttons show and the slot says it is drawn; gone: neither, and no question is left behind', () => {
    const r = render(<Peek on away />)
    expect(windowButtonFacts().peekShown).toBe(true)
    expect(r.getByTestId('slot').hasAttribute('data-peek-drawn')).toBe(true)
    expect(stay).not.toBeNull()
    r.rerender(<Peek on={false} away />)
    expect(windowButtonFacts().peekShown).toBe(false)
    expect(r.getByTestId('slot').hasAttribute('data-peek-drawn')).toBe(false)
    expect(stay).toBeNull()
  })

  it('guard: the buttons always shown (not away: Pictures, Linux, Windows, the web): no question, it closes as always', () => {
    render(<Peek on away={false} />)
    expect(stay!()).toBeNull()
  })

  it('guard: away: a jump straight onto a button (the page heard nothing): it stays', async () => {
    engine(1, true)
    render(<Peek on away />)
    h.at = { x: 62, y: 19 }
    await expect(stay!()).resolves.toBe(true)
  })

  it('guard: the strip\'s right side, past the buttons: it stays', async () => {
    engine(1, true)
    render(<Peek on away />)
    h.at = { x: 250, y: 30 }
    await expect(stay!()).resolves.toBe(true)
  })

  it('guard: from the buttons onto the page, or out of the window: it closes; no answer: it closes', async () => {
    engine(1, true)
    render(<Peek on away />)
    h.at = { x: 900, y: 500 }
    await expect(stay!()).resolves.toBe(false)
    h.at = { x: -40, y: -30 }
    await expect(stay!()).resolves.toBe(false)
    h.at = { x: 120, y: -30 }
    await expect(stay!()).resolves.toBe(false)
    h.at = null
    await expect(stay!()).resolves.toBe(false)
  })

  for (const windowPx of [true, false])
    for (const zoom of [0.5, 1, 1.5, 2])
      it(`guard: ${zoom * 100} %, rectangles in ${windowPx ? 'window' : 'unzoomed'} px: window px against window px`, async () => {
        engine(zoom, windowPx)
        const row = render(<Peek on away />).getByTestId('row')
        const strip = { right: 260 * zoom, bottom: 38 * zoom }
        const on = async (x: number, y: number): Promise<boolean> => {
          h.at = { x, y }
          return pointerOnCorner(row)
        }
        // The buttons don't zoom: the green one ends 69 px in.
        expect(await on(62, strip.bottom / 2)).toBe(true)
        expect(await on(strip.right - 2, strip.bottom - 2)).toBe(true)
        expect(await on(strip.right + 3, strip.bottom / 2)).toBe(strip.right + 3 <= 69 + 8)
        expect(await on(strip.right / 2 + 40, strip.bottom + 12)).toBe(false)
        expect(await on(600, 400)).toBe(false)
      })
})
