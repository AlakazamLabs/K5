// @vitest-environment jsdom
// macOS full screen as the system says it: read from Tauri's isFullscreen()
// at start, on resize and on focus changes; one change on <html> per real
// change; never the window's size; macOS only.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const h = vi.hoisted(() => ({
  fs: false as boolean | 'refuse',
  calls: 0,
  resized: null as null | (() => void),
  chrome: { trafficLightSpacer: true, linuxStoplights: false, windowControls: false, appMenuButton: false },
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({
    isFullscreen: () => {
      h.calls++
      return h.fs === 'refuse' ? Promise.reject(new Error('not allowed')) : Promise.resolve(h.fs)
    },
    // The window's own resized event (tao sends one when macOS's move ends).
    onResized: (fn: () => void) => {
      h.resized = fn
      return Promise.resolve(() => {
        h.resized = null
      })
    },
  }),
}))
vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<typeof import('@/lib/desktop-chrome')>()), getDesktopChrome: () => h.chrome }))

import { MAC_FULLSCREEN_ATTR, MAC_FULLSCREEN_SNAP_ATTR, SETTLED_ON_MS, SETTLE_ASK_MS, __resetMacFullscreenForTests, startMacFullscreenWatch, useMacFullscreenStore } from './mac-fullscreen'

const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 0))
const on = (): boolean => document.documentElement.hasAttribute(MAC_FULLSCREEN_ATTR)

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
  __resetMacFullscreenForTests()
  h.fs = false
  h.calls = 0
  h.chrome = { trafficLightSpacer: true, linuxStoplights: false, windowControls: false, appMenuButton: false }
})

describe('macOS full screen, as the system says it', () => {
  it('guard: started while already full screen: on at once', async () => {
    h.fs = true
    startMacFullscreenWatch()
    await flush()
    expect(on()).toBe(true)
    expect(useMacFullscreenStore.getState().on).toBe(true)
  })

  it('guard: entering and leaving (each a resize) turns it on and off', async () => {
    startMacFullscreenWatch()
    await flush()
    expect(on()).toBe(false)
    h.fs = true
    window.dispatchEvent(new Event('resize'))
    await flush()
    expect(on()).toBe(true)
    h.fs = false
    window.dispatchEvent(new Event('resize'))
    await flush()
    expect(on()).toBe(false)
  })

  it('guard: many resizes during macOS\'s own animation change it once', async () => {
    startMacFullscreenWatch()
    await flush()
    const changes: boolean[] = []
    const mo = new MutationObserver(() => changes.push(on()))
    mo.observe(document.documentElement, { attributes: true, attributeFilter: [MAC_FULLSCREEN_ATTR] })
    for (let i = 0; i < 12; i++) {
      if (i === 6) h.fs = true
      window.dispatchEvent(new Event('resize'))
    }
    await flush()
    await flush()
    mo.disconnect()
    expect(changes).toEqual([true])
  })

  it('guard: a focus change asks again', async () => {
    startMacFullscreenWatch()
    await flush()
    h.fs = true
    window.dispatchEvent(new Event('focus'))
    await flush()
    expect(on()).toBe(true)
  })

  it('guard: a zoomed (maximised) window the size of the screen is not full screen: the system says so, the size is never asked', async () => {
    Object.defineProperty(window, 'outerWidth', { value: 1440, configurable: true })
    Object.defineProperty(window, 'outerHeight', { value: 900, configurable: true })
    Object.defineProperty(window.screen, 'width', { value: 1440, configurable: true })
    Object.defineProperty(window.screen, 'height', { value: 900, configurable: true })
    h.fs = false
    startMacFullscreenWatch()
    window.dispatchEvent(new Event('resize'))
    await flush()
    expect(on()).toBe(false)
  })

  it('guard: a page or video in HTML full screen is not this', async () => {
    startMacFullscreenWatch()
    await flush()
    document.dispatchEvent(new Event('fullscreenchange'))
    await flush()
    expect(on()).toBe(false)
  })

  it('guard: Linux, Windows and the web: never asked, never on', async () => {
    for (const chrome of [
      { trafficLightSpacer: false, linuxStoplights: true, windowControls: false, appMenuButton: false },
      { trafficLightSpacer: false, linuxStoplights: false, windowControls: true, appMenuButton: false },
      { trafficLightSpacer: false, linuxStoplights: false, windowControls: false, appMenuButton: false },
    ]) {
      h.chrome = chrome
      h.fs = true
      startMacFullscreenWatch()
      window.dispatchEvent(new Event('resize'))
      await flush()
      expect([JSON.stringify(chrome), h.calls, on()]).toEqual([JSON.stringify(chrome), 0, false])
      __resetMacFullscreenForTests()
    }
  })

  it('guard: started twice, one watcher', async () => {
    startMacFullscreenWatch()
    startMacFullscreenWatch()
    await flush()
    const before = h.calls
    window.dispatchEvent(new Event('resize'))
    await flush()
    expect(h.calls - before).toBe(1)
  })

  // The answer can change after the window's last resize: macOS's own move
  // ends later (leaving full screen, tao turns it false only then).
  async function settle(ms: number): Promise<void> {
    await vi.advanceTimersByTimeAsync(ms)
  }

  it('guard: the answer turning true 200 ms after the last resize (entering) is caught once the window settles', async () => {
    vi.useFakeTimers()
    startMacFullscreenWatch()
    await settle(0)
    window.dispatchEvent(new Event('resize'))
    await settle(0)
    expect(on()).toBe(false)
    await settle(200)
    h.fs = true
    expect(on()).toBe(false)
    // Caught at the next look (250 ms), not a second later.
    await settle(SETTLE_ASK_MS[1] - 200)
    expect(on()).toBe(true)
  })

  it('guard: leaving (the real order: resizes begin while it still says full screen, then false): the room is back at the first resize, at once, and stays', async () => {
    vi.useFakeTimers()
    h.fs = true
    startMacFullscreenWatch()
    await settle(0)
    expect(on()).toBe(true)
    await settle(SETTLED_ON_MS + 1000)
    const seen: boolean[] = []
    const mo = new MutationObserver(() => seen.push(on()))
    mo.observe(document.documentElement, { attributes: true, attributeFilter: [MAC_FULLSCREEN_ATTR] })
    window.dispatchEvent(new Event('resize'))
    // Before any answer: the room is back, with no glide.
    expect(on()).toBe(false)
    expect(document.documentElement.hasAttribute(MAC_FULLSCREEN_SNAP_ATTR)).toBe(true)
    // More resizes while it still says full screen: the room stays.
    for (const ms of [50, 100, 150]) {
      await settle(50)
      window.dispatchEvent(new Event('resize'))
      void ms
    }
    await settle(300)
    expect(on()).toBe(false)
    h.fs = false
    await settle(3000)
    mo.disconnect()
    expect(on()).toBe(false)
    expect(seen).toEqual([false])
    expect(document.documentElement.hasAttribute(MAC_FULLSCREEN_SNAP_ATTR)).toBe(false)
  })

  it('guard: a resize inside full screen that isn\'t leaving (a split view): the room comes back at once, and goes again only at the last look', async () => {
    vi.useFakeTimers()
    h.fs = true
    startMacFullscreenWatch()
    await settle(SETTLED_ON_MS + 1000)
    window.dispatchEvent(new Event('resize'))
    expect(on()).toBe(false)
    const last = SETTLE_ASK_MS[SETTLE_ASK_MS.length - 1]
    await settle(last - 10)
    expect(on()).toBe(false)
    await settle(20)
    expect(on()).toBe(true)
  })

  it('guard: entering\'s own resizes just after the answer turns true don\'t read as leaving', async () => {
    vi.useFakeTimers()
    startMacFullscreenWatch()
    await settle(0)
    window.dispatchEvent(new Event('resize'))
    await settle(200)
    h.fs = true
    await settle(SETTLE_ASK_MS[1] - 200)
    expect(on()).toBe(true)
    const seen: boolean[] = []
    const mo = new MutationObserver(() => seen.push(on()))
    mo.observe(document.documentElement, { attributes: true, attributeFilter: [MAC_FULLSCREEN_ATTR] })
    window.dispatchEvent(new Event('resize'))
    await settle(3000)
    mo.disconnect()
    expect(seen).toEqual([])
    expect(on()).toBe(true)
  })

  it('guard: entering (resizes, then the answer turns true 800 ms later): on at the next look, once, gliding (no snap)', async () => {
    vi.useFakeTimers()
    startMacFullscreenWatch()
    await settle(0)
    for (let i = 0; i < 5; i++) {
      window.dispatchEvent(new Event('resize'))
      await settle(30)
    }
    await settle(800 - 30)
    h.fs = true
    expect(on()).toBe(false)
    await settle(SETTLE_ASK_MS[3] - 800)
    expect(on()).toBe(true)
    expect(document.documentElement.hasAttribute(MAC_FULLSCREEN_SNAP_ATTR)).toBe(false)
  })

  it('guard: after the settle asks, nothing more is asked until the window does something (no polling)', async () => {
    vi.useFakeTimers()
    startMacFullscreenWatch()
    await settle(0)
    window.dispatchEvent(new Event('resize'))
    await settle(SETTLE_ASK_MS[SETTLE_ASK_MS.length - 1] + 50)
    const after = h.calls
    await settle(60_000)
    expect(h.calls).toBe(after)
  })

  it('guard: the window\'s own resized event asks too', async () => {
    startMacFullscreenWatch()
    await flush()
    expect(h.resized).not.toBeNull()
    h.fs = true
    h.resized!()
    await flush()
    expect(on()).toBe(true)
  })

  it('guard: a refused question is said once in dev, never silently forever', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
    h.fs = 'refuse'
    startMacFullscreenWatch()
    window.dispatchEvent(new Event('resize'))
    window.dispatchEvent(new Event('focus'))
    await flush()
    expect(on()).toBe(false)
    expect(warn.mock.calls.filter((c) => String(c[0]).includes('[mac-fullscreen]'))).toHaveLength(1)
  })

  it('guard: started in every window from the app\'s entry, before any page (a page with no spacer, Desktop mode, can come first)', () => {
    const entry = readFileSync(join(dirname(fileURLToPath(import.meta.url)), '../index.tsx'), 'utf8')
    expect(entry).toMatch(/\nstartMacFullscreenWatch\(\)\n/)
  })

  it('guard: a slow machine: the answer turning true 2.2 s after the last resize is still caught (the last look, 2.5 s)', async () => {
    vi.useFakeTimers()
    startMacFullscreenWatch()
    await settle(0)
    window.dispatchEvent(new Event('resize'))
    await settle(2200)
    h.fs = true
    expect(on()).toBe(false)
    await settle(SETTLE_ASK_MS[SETTLE_ASK_MS.length - 1] - 2200)
    expect(on()).toBe(true)
  })

  it('guard: a new resize starts the looks over', async () => {
    vi.useFakeTimers()
    startMacFullscreenWatch()
    await settle(0)
    window.dispatchEvent(new Event('resize'))
    await settle(2000)
    window.dispatchEvent(new Event('resize'))
    await settle(2200)
    h.fs = true
    await settle(SETTLE_ASK_MS[SETTLE_ASK_MS.length - 1] - 2200)
    expect(on()).toBe(true)
  })

  it('guard: entering on a real Mac: no page resize after the answer turns true, only the window\'s own resized event as macOS\'s move ends: on at once', async () => {
    startMacFullscreenWatch()
    await flush()
    window.dispatchEvent(new Event('resize'))
    await flush()
    expect(on()).toBe(false)
    h.fs = true
    h.resized!()
    await flush()
    expect(on()).toBe(true)
    // And leaving the same way.
    h.fs = false
    h.resized!()
    await flush()
    expect(on()).toBe(false)
  })
})
