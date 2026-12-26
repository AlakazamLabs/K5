// The window's buttons go with Desktop mode's Hidden sidebar (macOS): the
// whole rule as a table, the facts (counted, false at start, per window),
// and the buttons' rectangle the pointer may rest on, at four app zooms.

import { afterEach, describe, expect, it, vi } from 'vitest'
import {
  WINDOW_BUTTONS_NEAR_PX,
  __resetWindowButtonsForTests,
  nearWindowButtons,
  onWindowButtonFacts,
  setButtonsDesktop,
  setButtonsPeekShown,
  setButtonsSidebarAway,
  windowButtonFacts,
  windowButtonsHidden,
  windowButtonsRect,
  type WindowButtonFacts,
} from './window-buttons'

afterEach(() => __resetWindowButtonsForTests())

const AWAY: WindowButtonFacts = { mac: true, desktop: true, sidebarAway: true, peekShown: false, fullscreen: false, zenHidden: null }

describe('windowButtonsHidden: the whole rule', () => {
  it('guard: hidden only on macOS, Desktop mode in front, sidebar Hidden and away, not in full screen, Zen not holding them', () => {
    expect(windowButtonsHidden(AWAY)).toBe(true)
    expect(windowButtonsHidden({ ...AWAY, mac: false })).toBe(false)
    expect(windowButtonsHidden({ ...AWAY, desktop: false })).toBe(false)
    expect(windowButtonsHidden({ ...AWAY, sidebarAway: false })).toBe(false)
    // Slid in (sliding, open, held on the buttons, sliding out): shown.
    expect(windowButtonsHidden({ ...AWAY, peekShown: true })).toBe(false)
    // Full screen or moving into or out of it: shown (the green button is the way out).
    expect(windowButtonsHidden({ ...AWAY, fullscreen: true })).toBe(false)
  })

  it('guard: every combination: Zen\'s own setting wins on macOS; otherwise the sidebar rule; never off macOS', () => {
    const b = [false, true]
    for (const mac of b)
      for (const desktop of b)
        for (const sidebarAway of b)
          for (const peekShown of b)
            for (const fullscreen of b)
              for (const zenHidden of [null, false, true] as const) {
                const f = { mac, desktop, sidebarAway, peekShown, fullscreen, zenHidden }
                const want = !mac ? false : zenHidden !== null ? zenHidden : desktop && sidebarAway && !peekShown && !fullscreen
                expect([JSON.stringify(f), windowButtonsHidden(f)]).toEqual([JSON.stringify(f), want])
              }
  })
})

describe('the facts', () => {
  it('guard: a window that loads, reloads or restarts starts with every fact false: the buttons show', () => {
    expect(windowButtonFacts()).toEqual({ desktop: false, sidebarAway: false, peekShown: false })
  })

  it('guard: counted, each change said once', () => {
    const fn = vi.fn()
    const off = onWindowButtonFacts(fn)
    setButtonsDesktop(true)
    setButtonsDesktop(true)
    setButtonsDesktop(false)
    expect(windowButtonFacts().desktop).toBe(true)
    setButtonsDesktop(false)
    setButtonsSidebarAway(true)
    setButtonsSidebarAway(false)
    setButtonsPeekShown(true)
    setButtonsPeekShown(false)
    expect(fn).toHaveBeenCalledTimes(6)
    off()
  })

  it('guard: two windows are independent (each page has its own module, all false at start)', async () => {
    setButtonsDesktop(true)
    setButtonsSidebarAway(true)
    vi.resetModules()
    const other = await import('./window-buttons')
    expect(other.windowButtonFacts()).toEqual({ desktop: false, sidebarAway: false, peekShown: false })
  })
})

describe('the buttons\' rectangle (window px; the buttons don\'t zoom, the strip does)', () => {
  for (const zoom of [0.5, 1, 1.5, 2])
    for (const inset of [0, 8])
      it(`guard: ${zoom * 100}%, inset ${inset}: on, bordering and away`, () => {
        const stripBottom = (inset + 38) * zoom
        const r = windowButtonsRect(inset, stripBottom)
        expect(r).toEqual({ left: 0, top: 0, right: 69 + inset, bottom: stripBottom })
        const mid = stripBottom / 2
        // On the green button, and bordering the cluster.
        expect(nearWindowButtons({ x: 62 + inset, y: mid }, r)).toBe(true)
        expect(nearWindowButtons({ x: 69 + inset + WINDOW_BUTTONS_NEAR_PX, y: mid }, r)).toBe(true)
        expect(nearWindowButtons({ x: 20, y: stripBottom + WINDOW_BUTTONS_NEAR_PX }, r)).toBe(true)
        // Away: past the border, right or below.
        expect(nearWindowButtons({ x: 69 + inset + WINDOW_BUTTONS_NEAR_PX + 1, y: mid }, r)).toBe(false)
        expect(nearWindowButtons({ x: 20, y: stripBottom + WINDOW_BUTTONS_NEAR_PX + 1 }, r)).toBe(false)
      })
})
