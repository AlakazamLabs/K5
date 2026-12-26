// The hidden sidebar's edge peek, its rules on fake timers (edge-peek.ts).

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { EDGE_CLOSE_MS, EDGE_DWELL_MS, EdgePeekController, HOLD_CLAIM, HOLD_FOCUS, PICK_FOCUS_MS, STAY_ASK_MS, edgeZoneLeft } from './edge-peek'

let changes: boolean[]
let busy: boolean
function make(): EdgePeekController {
  changes = []
  busy = false
  return new EdgePeekController((o) => changes.push(o), { busy: () => busy })
}
const at = (t: number, x = 4, y = 300) => ({ x, y, t })

beforeEach(() => vi.useFakeTimers())
afterEach(() => vi.useRealTimers())

describe('edge peek: opening', () => {
  it('guard: resting in the zone for the dwell opens it', () => {
    const c = make()
    c.zoneEnter(at(0))
    vi.advanceTimersByTime(EDGE_DWELL_MS - 1)
    expect(c.open).toBe(false)
    vi.advanceTimersByTime(1)
    expect(c.open).toBe(true)
    expect(changes).toEqual([true])
  })

  it('guard: passing through (in and out before the dwell) does not open it', () => {
    const c = make()
    c.zoneEnter(at(0))
    vi.advanceTimersByTime(EDGE_DWELL_MS - 30)
    c.zoneLeave()
    vi.advanceTimersByTime(1000)
    expect(c.open).toBe(false)
    expect(changes).toEqual([])
  })

  it('guard: moving fast along the edge is not resting', () => {
    const c = make()
    c.zoneEnter(at(0, 4, 100))
    vi.advanceTimersByTime(60)
    c.zoneMove(at(60, 4, 400)) // 5 px a ms
    vi.advanceTimersByTime(60)
    expect(c.open).toBe(false)
    // It slows: the wait starts again from there.
    c.zoneMove(at(120, 5, 401))
    vi.advanceTimersByTime(EDGE_DWELL_MS)
    expect(c.open).toBe(true)
  })

  it('guard: entering fast from outside the window does not open it', () => {
    const c = make()
    c.zoneEnter(at(0, 6), { outside: true })
    vi.advanceTimersByTime(1000)
    expect(c.open).toBe(false)
    // A slow move in the zone after it: the person is at the edge.
    c.zoneMove(at(16, 7))
    vi.advanceTimersByTime(EDGE_DWELL_MS)
    expect(c.open).toBe(true)
  })

  it('guard: entering from outside and moving fast through never opens it', () => {
    const c = make()
    c.zoneEnter(at(0, 2), { outside: true })
    c.zoneMove(at(8, 7, 330))
    c.zoneLeave()
    vi.advanceTimersByTime(1000)
    expect(c.open).toBe(false)
  })

  it('guard: a drag touching the edge opens it, even from outside the window', () => {
    const c = make()
    c.zoneEnter(at(0), { outside: true, drag: true })
    vi.advanceTimersByTime(EDGE_DWELL_MS)
    expect(c.open).toBe(true)
  })

  it('guard: a window away from its screen\'s edge: the zone starts 2px in (the resize edge is there)', () => {
    expect(edgeZoneLeft({ fullscreen: false, windowLeft: 240, screenLeft: 0 })).toBe(2)
    // The Dock on the left: the usable area starts at 80.
    expect(edgeZoneLeft({ fullscreen: false, windowLeft: 300, screenLeft: 80 })).toBe(2)
  })

  it('guard: a window at its screen\'s left edge: the zone starts at 0', () => {
    expect(edgeZoneLeft({ fullscreen: false, windowLeft: 0, screenLeft: 0 })).toBe(0)
    // Against the Dock on the left: that is the edge the pointer stops at.
    expect(edgeZoneLeft({ fullscreen: false, windowLeft: 80, screenLeft: 80 })).toBe(0)
  })

  it('guard: a window at the edge of a display to the left (negative coordinates): 0', () => {
    expect(edgeZoneLeft({ fullscreen: false, windowLeft: -1920, screenLeft: -1920 })).toBe(0)
    expect(edgeZoneLeft({ fullscreen: false, windowLeft: -1500, screenLeft: -1920 })).toBe(2)
  })

  it('fullscreen: the zone starts at 0', () => {
    expect(edgeZoneLeft({ fullscreen: true, windowLeft: 240, screenLeft: 0 })).toBe(0)
  })
})

describe('edge peek: staying and closing', () => {
  function opened(): EdgePeekController {
    const c = make()
    c.zoneEnter(at(0))
    vi.advanceTimersByTime(EDGE_DWELL_MS)
    expect(c.open).toBe(true)
    return c
  }

  it('guard: stays while the pointer is over the panel, closes a moment after it leaves', () => {
    const c = opened()
    c.panelEnter()
    c.zoneLeave()
    vi.advanceTimersByTime(5000)
    expect(c.open).toBe(true)
    c.panelLeave()
    vi.advanceTimersByTime(EDGE_CLOSE_MS - 1)
    expect(c.open).toBe(true)
    vi.advanceTimersByTime(1)
    expect(c.open).toBe(false)
    expect(EDGE_CLOSE_MS).toBeGreaterThanOrEqual(250)
    expect(EDGE_CLOSE_MS).toBeLessThanOrEqual(300)
  })

  it('guard: coming back before the delay keeps it open', () => {
    const c = opened()
    c.zoneLeave()
    vi.advanceTimersByTime(EDGE_CLOSE_MS - 50)
    c.panelEnter()
    vi.advanceTimersByTime(5000)
    expect(c.open).toBe(true)
  })

  it('guard: stays while a menu of it is open, then closes after the delay', () => {
    const c = opened()
    c.hold(HOLD_CLAIM, true)
    c.zoneLeave()
    vi.advanceTimersByTime(5000)
    expect(c.open).toBe(true)
    c.hold(HOLD_CLAIM, false)
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    expect(c.open).toBe(false)
  })

  it('guard: waits while busy (a drag or resize of it under way)', () => {
    const c = opened()
    busy = true
    c.zoneLeave()
    vi.advanceTimersByTime(EDGE_CLOSE_MS * 3)
    expect(c.open).toBe(true)
    busy = false
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    expect(c.open).toBe(false)
  })

  it('guard: close() shuts it at once, whatever holds it', () => {
    const c = opened()
    c.panelEnter()
    c.close()
    expect(c.open).toBe(false)
    expect(changes).toEqual([true, false])
  })

  it('guard: show() (the touch handle, a tap) opens it and keeps it open with no pointer over it', () => {
    const c = make()
    c.show()
    expect(c.open).toBe(true)
    vi.advanceTimersByTime(EDGE_CLOSE_MS * 10)
    expect(c.open).toBe(true)
  })

  it('guard: a pick with the pointer over it leaves it open until the pointer leaves, whatever has focus', () => {
    const c = make()
    c.show()
    c.panelEnter()
    c.hold(HOLD_FOCUS, true)
    c.picked()
    c.picked()
    vi.advanceTimersByTime(EDGE_CLOSE_MS * 10)
    expect(c.open).toBe(true)
    c.panelLeave()
    vi.advanceTimersByTime(EDGE_CLOSE_MS - 1)
    expect(c.open).toBe(true)
    vi.advanceTimersByTime(1)
    expect(c.open).toBe(false)
  })

  it('guard: a pick with the pointer elsewhere, or by a finger or a pen, closes it at once', () => {
    for (const [over, mouse] of [[false, true], [true, false]]) {
      const c = make()
      c.show()
      if (over) c.panelEnter()
      c.picked(mouse)
      expect(c.open, `${over} ${mouse}`).toBe(false)
    }
  })

  it('guard: the page just picked taking the window\'s focus leaves it open; another app does not', () => {
    const c = make()
    c.show()
    c.panelEnter()
    c.picked(true, 1000)
    c.windowBlurred(1000 + PICK_FOCUS_MS - 1)
    expect(c.open).toBe(true)
    c.windowBlurred(1000 + PICK_FOCUS_MS)
    expect(c.open).toBe(false)
  })

  it('guard: the hand\'s hold ends when a pointer leaves it, on Esc and a click outside', () => {
    const left = make()
    left.show()
    left.panelEnter()
    left.panelLeave()
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    expect(left.open).toBe(false)

    const esc = make()
    esc.show()
    expect(esc.dismiss()).toBe(true)
    expect(esc.open).toBe(false)

    const out = make()
    out.show()
    out.close() // a click outside
    expect(out.open).toBe(false)
    // Opened again by resting, the old hold is gone: it closes after leaving.
    out.zoneEnter(at(0))
    vi.advanceTimersByTime(EDGE_DWELL_MS)
    out.zoneLeave()
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    expect(out.open).toBe(false)
  })

  it('guard: Esc and the window losing focus wait for a menu of it, not for focus in it', () => {
    const c = opened()
    c.hold(HOLD_CLAIM, true)
    expect(c.dismiss()).toBe(false)
    expect(c.open).toBe(true)
    c.hold(HOLD_CLAIM, false)
    c.hold(HOLD_FOCUS, true)
    expect(c.dismiss()).toBe(true)
    expect(c.open).toBe(false)
  })

  it('guard: closed by hand with the pointer still in the zone, it stays shut until the pointer has left', () => {
    const c = opened()
    c.close() // Esc, a click
    c.zoneMove(at(500, 4, 301))
    c.zoneMove(at(520, 4, 301))
    vi.advanceTimersByTime(EDGE_DWELL_MS * 5)
    expect(c.open).toBe(false)
    c.zoneLeave()
    c.zoneEnter(at(900))
    vi.advanceTimersByTime(EDGE_DWELL_MS)
    expect(c.open).toBe(true)
  })

  it('guard: focus in it keeps it open after the pointer leaves', () => {
    const c = opened()
    c.hold(HOLD_FOCUS, true)
    c.zoneLeave()
    vi.advanceTimersByTime(EDGE_CLOSE_MS * 10)
    expect(c.open).toBe(true)
    c.hold(HOLD_FOCUS, false)
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    expect(c.open).toBe(false)
  })
})

// Before it closes on its own it may ask whether the pointer is still where
// it belongs but the page hears nothing (Desktop mode's window buttons).
describe('edge peek: asking before it closes', () => {
  /** Open by the panel, then the pointer leaves it. */
  function leftPanel(c: EdgePeekController): void {
    c.show()
    c.panelEnter()
    c.panelLeave()
  }
  const flush = async (): Promise<void> => {
    await Promise.resolve()
    await Promise.resolve()
  }

  it('guard: no question (null): it closes when the close comes due, as always', async () => {
    const c = make()
    const ask = vi.fn(() => null)
    c.setStay(ask)
    leftPanel(c)
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    expect(ask).toHaveBeenCalledTimes(1)
    expect(c.open).toBe(false)
  })

  it('guard: "still there": it stays and asks again calmly only while that holds; "gone": it closes', async () => {
    const c = make()
    let there = true
    const ask = vi.fn(() => Promise.resolve(there))
    c.setStay(ask)
    leftPanel(c)
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    await flush()
    expect(c.open).toBe(true)
    expect(ask).toHaveBeenCalledTimes(1)
    vi.advanceTimersByTime(STAY_ASK_MS - 1)
    expect(ask).toHaveBeenCalledTimes(1)
    vi.advanceTimersByTime(1)
    await flush()
    expect(ask).toHaveBeenCalledTimes(2)
    expect(c.open).toBe(true)
    there = false
    vi.advanceTimersByTime(STAY_ASK_MS)
    await flush()
    expect(c.open).toBe(false)
    // Closed: no more questions.
    vi.advanceTimersByTime(STAY_ASK_MS * 5)
    expect(ask).toHaveBeenCalledTimes(3)
  })

  it('guard: no answer it can use (a failure): it closes, as always', async () => {
    const c = make()
    c.setStay(() => Promise.reject(new Error('no')))
    leftPanel(c)
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    await flush()
    expect(c.open).toBe(false)
  })

  it('guard: back over the panel while it asks: the answer is ignored and nothing more is asked; closed by hand meanwhile: stays closed', async () => {
    const c = make()
    const ask = vi.fn(() => Promise.resolve(false))
    c.setStay(ask)
    leftPanel(c)
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    c.panelEnter()
    await flush()
    expect(c.open).toBe(true)
    vi.advanceTimersByTime(STAY_ASK_MS * 5)
    expect(ask).toHaveBeenCalledTimes(1)

    const d = make()
    d.setStay(() => Promise.resolve(true))
    leftPanel(d)
    vi.advanceTimersByTime(EDGE_CLOSE_MS)
    d.close()
    await flush()
    expect(d.open).toBe(false)
    vi.advanceTimersByTime(STAY_ASK_MS * 3)
    expect(d.open).toBe(false)
  })
})
