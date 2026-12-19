// @vitest-environment jsdom
// The dock's measure under the app zoom (CSS zoom on <html>): rects come in
// window px, the pane is placed in CSS px, so every measure is CSS px at any
// zoom, and the pane stays clear of the message column and the message box.

import { afterEach, describe, expect, it } from 'vitest'
import { anchorEdgesOf, measureDock } from './useDockMeasure'
import { trayPlace } from './SessionsTray'
import { PANE_CLEAR, PANE_GAP, PANE_ROOM, PANE_W, sessionsDockLayout, sessionsPanePlace } from '@/lib/sessions-dock-layout'

afterEach(() => {
  delete window.__k2Zoom
  document.body.innerHTML = ''
})

type R = { left: number; top: number; right: number; bottom: number }

/** Gives `el` a window-px rect: the CSS rect `r` drawn at zoom `z`. */
function rect(el: Element, r: R, z: number): void {
  const w = { left: r.left * z, top: r.top * z, right: r.right * z, bottom: r.bottom * z }
  el.getBoundingClientRect = () =>
    ({ ...w, width: w.right - w.left, height: w.bottom - w.top, x: w.left, y: w.top, toJSON: () => w }) as DOMRect
}

/** The column at zoom `z`: a 1400x800 dock (CSS px) under a 100px top bar,
 *  the header's buttons ending 38px down it, and a message box capped to
 *  820px, centred, its top 720px down. */
function column(z: number): HTMLElement {
  window.__k2Zoom = z
  const col = document.createElement('div')
  col.innerHTML =
    '<div data-tab-id="chat"><div data-session-header=""><div></div><div data-right=""><button>⋯</button></div></div>' +
    '<div data-testid="agent-session-thread-compose-box"></div></div><div data-dock=""></div>'
  document.body.appendChild(col)
  const host = col.querySelector('[data-dock]') as HTMLElement
  rect(host, { left: 0, top: 100, right: 1400, bottom: 900 }, z)
  rect(col.querySelector('[data-right] button')!, { left: 1360, top: 110, right: 1388, bottom: 138 }, z)
  rect(col.querySelector('[data-testid="agent-session-thread-compose-box"]')!, { left: 290, top: 820, right: 1110, bottom: 870 }, z)
  return host
}

describe('measureDock under the app zoom', () => {
  for (const z of [1, 1.5, 2]) {
    it(`guard: at ${z * 100}% every measure is CSS px, the same as at 100%`, () => {
      expect(measureDock(column(z), 'chat')).toEqual({ headerBottom: 38, boxTop: 720, margin: 290, width: 1400, height: 800 })
    })

    it(`guard: at ${z * 100}% the pane floats clear of the message column and above the message box`, () => {
      const m = measureDock(column(z), 'chat')
      const layout = sessionsDockLayout({ margin: m.margin, minimized: false, prev: null })
      expect(layout.mode).toBe('pane')
      // In CSS px, as the pane's style is written: right 12, 200 wide.
      const paneLeft = m.width - PANE_GAP - layout.width
      const columnRight = m.width - m.margin
      expect(paneLeft - columnRight).toBeGreaterThanOrEqual(PANE_CLEAR)
      const place = sessionsPanePlace({ headerBottom: m.headerBottom, floor: m.boxTop!, paneHeight: 300 })
      expect(place.top).toBeGreaterThanOrEqual(m.headerBottom + PANE_GAP)
      expect(place.top + 300).toBeLessThanOrEqual(m.boxTop! - PANE_GAP)
      // Its middle at 3/8 of the chat area, as at 100%.
      expect(place.top).toBe(Math.round(38 + (720 - 38) * 0.375 - 150))
    })
  }

  it('guard: a margin too small for the pane in CSS px gives the button, even if it looks wide enough in window px', () => {
    // 200 CSS px of margin is 300 window px at 150%: still too small.
    const col = column(1.5)
    rect(document.querySelector('[data-testid="agent-session-thread-compose-box"]')!, { left: 200, top: 820, right: 1200, bottom: 870 }, 1.5)
    const m = measureDock(col, 'chat')
    expect(m.margin).toBe(200)
    expect(m.margin).toBeLessThan(PANE_ROOM)
    expect(sessionsDockLayout({ margin: m.margin, minimized: false, prev: null }).mode).toBe('icon')
    expect(PANE_ROOM).toBe(PANE_W + PANE_GAP + PANE_CLEAR)
  })
})

describe('the tray under the app zoom', () => {
  for (const z of [1, 1.5, 2]) {
    it(`guard: at ${z * 100}% the tray hangs 12px under the button, right edges aligned, in CSS px`, () => {
      window.__k2Zoom = z
      const b = document.createElement('button')
      rect(b, { left: 1100, top: 20, right: 1180, bottom: 48 }, z)
      const edges = anchorEdgesOf(b)
      expect(edges).toEqual({ right: 1180, bottom: 48 })
      expect(trayPlace(edges)).toEqual({ top: '60px', left: '940px' })
    })
  }

  it('guard: the tray never runs past the window\'s left edge (narrow window or large zoom)', () => {
    expect(trayPlace({ right: 200, bottom: 48 }).left).toBe(`${PANE_GAP}px`)
    expect(trayPlace({ right: 252, bottom: 48 }).left).toBe(`${PANE_GAP}px`)
    expect(trayPlace({ right: 300, bottom: 48 }).left).toBe('60px')
  })

  it('no button: the window\'s top right, in CSS px', () => {
    window.__k2Zoom = 2
    const was = window.innerWidth
    Object.defineProperty(window, 'innerWidth', { value: 1600, configurable: true, writable: true })
    try {
      expect(anchorEdgesOf(null)).toEqual({ right: 800 - PANE_GAP, bottom: 48 })
    } finally {
      Object.defineProperty(window, 'innerWidth', { value: was, configurable: true, writable: true })
    }
  })
})
