// @vitest-environment jsdom
//
// Where the pointer really is, asked of the app: screen pixels to window px
// (the content's origin and the scale); a failure or no answer in time: null.

import { afterEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  cursor: (): Promise<{ x: number; y: number }> => Promise.resolve({ x: 0, y: 0 }),
  origin: { x: 0, y: 0 },
  scale: 2,
  primary: 2 as number | null,
}))
vi.mock('@tauri-apps/api/window', () => ({
  cursorPosition: () => h.cursor(),
  primaryMonitor: () => Promise.resolve(h.primary === null ? null : { scaleFactor: h.primary }),
  getCurrentWindow: () => ({
    innerPosition: () => Promise.resolve(h.origin),
    scaleFactor: () => Promise.resolve(h.scale),
  }),
}))

import { CURSOR_ASK_TIMEOUT_MS, cursorInWindow } from './window-cursor'

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
})

describe('where the pointer really is', () => {
  it('guard: screen pixels to window px, from the content\'s origin, at the scale; outside the window it says so', async () => {
    h.origin = { x: 400, y: 200 }
    h.cursor = () => Promise.resolve({ x: 524, y: 238 })
    await expect(cursorInWindow()).resolves.toEqual({ x: 62, y: 19 })
    h.cursor = () => Promise.resolve({ x: 300, y: 100 })
    await expect(cursorInWindow()).resolves.toEqual({ x: -50, y: -50 })
  })

  it('guard: a window on a second display of another density: the pointer at the primary display\'s scale, the window at its own', async () => {
    // Primary at 2x, the window on a 1x display to its right at x 1728 pt.
    h.primary = 2
    h.scale = 1
    h.origin = { x: 1728, y: 100 }
    h.cursor = () => Promise.resolve({ x: (1728 + 62) * 2, y: (100 + 19) * 2 })
    await expect(cursorInWindow()).resolves.toEqual({ x: 62, y: 19 })
    // No primary display named: the window's own scale for both.
    h.primary = null
    h.scale = 2
    h.origin = { x: 800, y: 400 }
    h.cursor = () => Promise.resolve({ x: 924, y: 438 })
    await expect(cursorInWindow()).resolves.toEqual({ x: 62, y: 19 })
  })

  it('guard: a failure, or no answer in time: null', async () => {
    h.cursor = () => Promise.reject(new Error('not allowed'))
    await expect(cursorInWindow()).resolves.toBeNull()
    vi.useFakeTimers()
    h.cursor = () => new Promise(() => {})
    const asked = cursorInWindow()
    vi.advanceTimersByTime(CURSOR_ASK_TIMEOUT_MS)
    await expect(asked).resolves.toBeNull()
  })
})
