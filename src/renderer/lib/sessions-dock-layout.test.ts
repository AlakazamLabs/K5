// The room rule: the pane floats in the free margin right of the Thread's
// message column while it fits (200px + the 12px edge gap + 32px clear),
// flexing from 240px down to 200px; otherwise the header's Sessions button.

import { describe, expect, it } from 'vitest'
import { PANE_GAP, PANE_ROOM, sessionsDockLayout, sessionsPanePlace } from './sessions-dock-layout'

describe('sessionsDockLayout', () => {
  it('guard: pane shows only with free space ≥ 244, 200 to 240 wide', () => {
    expect(PANE_ROOM).toBe(244)
    expect(sessionsDockLayout({ margin: 244, minimized: false, prev: null })).toEqual({ mode: 'pane', width: 200 })
    expect(sessionsDockLayout({ margin: 243, minimized: false, prev: null }).mode).toBe('icon')
    // In between it keeps 32px clear of the column and 12px from the edge.
    expect(sessionsDockLayout({ margin: 264, minimized: false, prev: null })).toEqual({ mode: 'pane', width: 220 })
    // 1440 wide, left nav hidden: about 261 to 301px of margin, so it floats.
    expect(sessionsDockLayout({ margin: 261, minimized: false, prev: null })).toEqual({ mode: 'pane', width: 217 })
    expect(sessionsDockLayout({ margin: 261, minimized: false, prev: 'icon' }).mode).toBe('pane')
    expect(sessionsDockLayout({ margin: 301, minimized: false, prev: null })).toEqual({ mode: 'pane', width: 240 })
    // 1440 with the nav open: about 217px, still the icon.
    expect(sessionsDockLayout({ margin: 217, minimized: false, prev: null }).mode).toBe('icon')
    // Wide windows stop at 240.
    expect(sessionsDockLayout({ margin: 600, minimized: false, prev: null })).toEqual({ mode: 'pane', width: 240 })
  })

  it('guard: Full width, Split, Terminal, Chatter → icon (no margin beside a message column)', () => {
    // measureDock reports 0 when there is no Thread message box (Terminal,
    // Chatter) and a few px when the column fills the body (Full width, Split).
    for (const margin of [0, 8, 24]) expect(sessionsDockLayout({ margin, minimized: false, prev: null }).mode).toBe('icon')
  })

  it('guard: minimized always draws the icon', () => {
    expect(sessionsDockLayout({ margin: 900, minimized: true, prev: 'pane' }).mode).toBe('icon')
  })

  it('guard: 8px of hysteresis: an icon waits for 252 before floating, a pane stays down to 244', () => {
    expect(sessionsDockLayout({ margin: 248, minimized: false, prev: 'icon' }).mode).toBe('icon')
    expect(sessionsDockLayout({ margin: 252, minimized: false, prev: 'icon' }).mode).toBe('pane')
    expect(sessionsDockLayout({ margin: 245, minimized: false, prev: 'pane' }).mode).toBe('pane')
  })
})

describe('sessionsPanePlace', () => {
  // The chat area: the header's buttons end at 56, the message box starts at 856.
  const AREA = { headerBottom: 56, floor: 856 }
  const middle = (p: { top: number }, h: number): number => p.top + h / 2

  it('guard: the pane\'s middle sits 3/8 of the way down the chat area, not the middle', () => {
    const p = sessionsPanePlace({ ...AREA, paneHeight: 400 })
    expect(p).toEqual({ top: 156, maxHeight: 776 })
    expect(middle(p, 400)).toBe(56 + 800 * (3 / 8))
    // A shorter pane hovers around the same line.
    expect(middle(sessionsPanePlace({ ...AREA, paneHeight: 200 }), 200)).toBe(356)
  })

  it('guard: at a few window sizes the middle stays on the 3/8 line', () => {
    for (const [headerBottom, floor, h] of [
      [52, 780, 418],
      [52, 960, 418],
      [44, 1240, 600],
    ]) {
      const p = sessionsPanePlace({ headerBottom, floor, paneHeight: h })
      expect(Math.abs(middle(p, h) - (headerBottom + (floor - headerBottom) * (3 / 8)))).toBeLessThanOrEqual(0.5)
      expect(p.top).toBeGreaterThanOrEqual(headerBottom + PANE_GAP)
      expect(p.top + h).toBeLessThanOrEqual(floor - PANE_GAP)
    }
  })

  it('guard: too tall for the line, it slides up to the 12px gap under the header', () => {
    expect(sessionsPanePlace({ ...AREA, paneHeight: 600 })).toEqual({ top: 68, maxHeight: 776 })
  })

  it('guard: taller than the room, it sits at the top gap and is capped 12px above the message box', () => {
    const p = sessionsPanePlace({ ...AREA, paneHeight: 2000 })
    expect(p).toEqual({ top: 68, maxHeight: 776 })
    expect(p.top + p.maxHeight).toBe(AREA.floor - PANE_GAP)
  })

  it('guard: a cramped column keeps the 120px floor and the top gap wins', () => {
    expect(sessionsPanePlace({ headerBottom: 44, floor: 150, paneHeight: 400 })).toEqual({ top: 56, maxHeight: 120 })
  })

  it('guard: no jumps: a window growing a pixel at a time moves the pane at most a pixel', () => {
    for (const h of [180, 420, 900]) {
      let prev: number | null = null
      for (let floor = 200; floor <= 1400; floor++) {
        const { top } = sessionsPanePlace({ headerBottom: 52, floor, paneHeight: h })
        if (prev !== null) expect(Math.abs(top - prev), `h ${h}, floor ${floor}`).toBeLessThanOrEqual(1)
        prev = top
      }
    }
  })
})
