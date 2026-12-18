// Desktop mode's dock auto-hide: the edge, the rest before it shows, a held
// button never bringing it up, the moment before it hides, the chord and the
// motion rule.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { HOTKEYS, getDefaultKeybindings } from '@shared/hotkeys'
import {
  atDockEdge,
  DOCK_EDGE_PX,
  DOCK_HIDE_MS,
  DOCK_REVEAL_MS,
  DockAutoHide,
  dockMotion,
  isDockToggleChord,
} from './dock-auto-hide'

const BOX = { left: 300, right: 1400, bottom: 880 }
const at = (x: number, y: number, buttons = 0) => ({ x, y, buttons })

function key(init: Partial<KeyboardEventInit> & { key: string; code: string; altGraph?: boolean }) {
  return {
    key: init.key,
    code: init.code,
    metaKey: !!init.metaKey,
    ctrlKey: !!init.ctrlKey,
    altKey: !!init.altKey,
    shiftKey: !!init.shiftKey,
    getModifierState: (k: string) => k === 'AltGraph' && !!init.altGraph,
  }
}

describe('the edge', () => {
  it('guard: within 8px of the bar\'s bottom, across its width, with no button held', () => {
    expect(DOCK_EDGE_PX).toBe(8)
    expect(atDockEdge(at(800, BOX.bottom - 8), BOX)).toBe(true)
    expect(atDockEdge(at(800, BOX.bottom - 9), BOX)).toBe(false)
    // The window's own inset below the bar counts as the edge too.
    expect(atDockEdge(at(800, BOX.bottom + 6), BOX)).toBe(true)
    // Under the sidebar (left of the bar) isn't the dock's edge.
    expect(atDockEdge(at(200, BOX.bottom - 2), BOX)).toBe(false)
    // A window being dragged past never counts.
    expect(atDockEdge(at(800, BOX.bottom - 2, 1), BOX)).toBe(false)
  })
})

describe('showing and hiding', () => {
  beforeEach(() => vi.useFakeTimers())
  afterEach(() => vi.useRealTimers())

  it('guard: the dock comes up only after the pointer rests at the edge for 250ms', () => {
    expect(DOCK_REVEAL_MS).toBe(250)
    const seen: boolean[] = []
    const auto = new DockAutoHide((s) => seen.push(s))
    auto.pointer(true, false)
    vi.advanceTimersByTime(249)
    auto.pointer(true, false) // more moves at the edge don't restart the rest
    expect(auto.isShown).toBe(false)
    vi.advanceTimersByTime(1)
    expect(auto.isShown).toBe(true)
    expect(seen).toEqual([true])
  })

  it('guard: passing the edge (leaving before the rest is up) never brings it up', () => {
    const auto = new DockAutoHide(() => {})
    auto.pointer(true, false)
    vi.advanceTimersByTime(200)
    auto.pointer(false, false)
    vi.advanceTimersByTime(1000)
    expect(auto.isShown).toBe(false)
  })

  it('stays while the pointer is on the dock or a menu is open, and hides a moment after it leaves', () => {
    const auto = new DockAutoHide(() => {})
    auto.force(true)
    auto.pointer(false, true)
    vi.advanceTimersByTime(DOCK_HIDE_MS * 3)
    expect(auto.isShown).toBe(true)
    auto.pointer(false, false)
    vi.advanceTimersByTime(DOCK_HIDE_MS - 1)
    expect(auto.isShown).toBe(true)
    // Coming back in time keeps it.
    auto.pointer(false, true)
    vi.advanceTimersByTime(DOCK_HIDE_MS * 2)
    expect(auto.isShown).toBe(true)
    auto.pointer(false, false)
    vi.advanceTimersByTime(DOCK_HIDE_MS)
    expect(auto.isShown).toBe(false)
  })

  it('leaving the window drops a rest in progress', () => {
    const auto = new DockAutoHide(() => {})
    auto.pointer(true, false)
    auto.leave(false)
    vi.advanceTimersByTime(1000)
    expect(auto.isShown).toBe(false)
  })
})

describe('the chord', () => {
  it('guard: ⌃⌘B on macOS and Ctrl+Alt+B elsewhere, clear of every other default', () => {
    const def = HOTKEYS.find((h) => h.id === 'toggleDesktopDock')!
    expect(def).toBeTruthy()
    expect(def.defaultKey).toBe('Ctrl+Meta+B')
    expect(def.defaultKeyOther).toBe('Ctrl+Alt+B')
    for (const mac of [true, false]) {
      const map = getDefaultKeybindings(mac)
      const mine = map.toggleDesktopDock
      for (const [id, combo] of Object.entries(map)) if (id !== 'toggleDesktopDock') expect(combo, id).not.toBe(mine)
    }
  })

  it('matches the bound chord only', () => {
    expect(isDockToggleChord(key({ key: 'b', code: 'KeyB', ctrlKey: true, metaKey: true }), {}, true)).toBe(true)
    expect(isDockToggleChord(key({ key: 'b', code: 'KeyB', metaKey: true }), {}, true)).toBe(false)
    expect(isDockToggleChord(key({ key: 'b', code: 'KeyB', ctrlKey: true }), {}, true)).toBe(false)
    expect(isDockToggleChord(key({ key: 'b', code: 'KeyB', ctrlKey: true, altKey: true }), {}, false)).toBe(true)
    // AltGr types a character on Windows: never the chord.
    expect(isDockToggleChord(key({ key: 'b', code: 'KeyB', ctrlKey: true, altKey: true, altGraph: true }), {}, false)).toBe(false)
    // Rebound.
    expect(isDockToggleChord(key({ key: 'j', code: 'KeyJ', ctrlKey: true, metaKey: true }), { toggleDesktopDock: 'Ctrl+Meta+J' }, true)).toBe(true)
  })
})

describe('motion', () => {
  it('guard: reduce motion means no slide', () => {
    expect(dockMotion(true)).toBe('none')
    expect(dockMotion(false)).toBe('slide')
  })
})
