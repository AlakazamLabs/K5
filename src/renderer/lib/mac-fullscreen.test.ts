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
  /** Listeners on the app's events, by the window that listens (this one
   *  is "main"); "global" for a listener on every window. */
  listeners: [] as Array<{ on: string; event: string; fn: (e: { payload: unknown }) => void }>,
  /** No such event from an older app. */
  noEvent: false,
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
    // This window's own listeners: the app sends to one window by label.
    listen: (event: string, fn: (e: { payload: unknown }) => void) => {
      const l = { on: 'main', event, fn }
      h.listeners.push(l)
      return Promise.resolve(() => {
        h.listeners = h.listeners.filter((x) => x !== l)
      })
    },
  }),
}))
vi.mock('@tauri-apps/api/event', () => ({
  listen: (event: string, fn: (e: { payload: unknown }) => void) => {
    const l = { on: 'global', event, fn }
    h.listeners.push(l)
    return Promise.resolve(() => {
      h.listeners = h.listeners.filter((x) => x !== l)
    })
  },
}))
/** The app sends the move word to the window labelled `to`. */
function appSays(payload: string, to = 'main'): void {
  if (h.noEvent) return
  for (const l of [...h.listeners]) if (l.event === 'mac-fullscreen-move' && (l.on === to || l.on === 'global')) l.fn({ payload })
}
vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<typeof import('@/lib/desktop-chrome')>()), getDesktopChrome: () => h.chrome }))

import { FULLSCREEN_MOVE_EVENT, MAC_FULLSCREEN_ATTR, MAC_FULLSCREEN_MOVING_ATTR, MAC_FULLSCREEN_SNAP_ATTR, SETTLED_ON_MS, SETTLE_ASK_MS, __resetMacFullscreenForTests, startMacFullscreenWatch, useMacFullscreenStore } from './mac-fullscreen'

const flush = (): Promise<void> => new Promise((r) => setTimeout(r, 0))
const on = (): boolean => document.documentElement.hasAttribute(MAC_FULLSCREEN_ATTR)

afterEach(() => {
  vi.useRealTimers()
  vi.restoreAllMocks()
  __resetMacFullscreenForTests()
  h.fs = false
  h.calls = 0
  h.listeners = []
  h.noEvent = false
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

  // The app's own word (commands/traffic_lights.rs): "will-exit" comes from
  // NSWindowWillExitFullScreen, before macOS draws the buttons and before the
  // page's first resize.
  it('guard: the app says "will-exit" first, then resizes, then the answer: the room is back at the word, at once, and stays', async () => {
    vi.useFakeTimers()
    h.fs = true
    startMacFullscreenWatch()
    await settle(0)
    expect(on()).toBe(true)
    const seen: boolean[] = []
    const mo = new MutationObserver(() => seen.push(on()))
    mo.observe(document.documentElement, { attributes: true, attributeFilter: [MAC_FULLSCREEN_ATTR] })
    // Even right after entering (no wait for "settled"): the word is sure.
    appSays('will-exit')
    expect(on()).toBe(false)
    expect(document.documentElement.hasAttribute(MAC_FULLSCREEN_SNAP_ATTR)).toBe(true)
    await settle(120)
    window.dispatchEvent(new Event('resize'))
    await settle(200)
    window.dispatchEvent(new Event('resize'))
    await settle(300)
    expect(on()).toBe(false)
    h.fs = false
    await settle(3000)
    mo.disconnect()
    expect(on()).toBe(false)
    expect(seen).toEqual([false])
  })

  it('guard: an exit that is cancelled or fails (the answer stays full screen): the room goes again at the last look', async () => {
    vi.useFakeTimers()
    h.fs = true
    startMacFullscreenWatch()
    await settle(0)
    appSays('will-exit')
    expect(on()).toBe(false)
    const last = SETTLE_ASK_MS[SETTLE_ASK_MS.length - 1]
    await settle(last - 10)
    expect(on()).toBe(false)
    await settle(20)
    expect(on()).toBe(true)
  })

  it('guard: "will-enter" shows nothing yet (the buttons are still there); the looks catch the answer as it turns true', async () => {
    vi.useFakeTimers()
    startMacFullscreenWatch()
    await settle(0)
    appSays('will-enter')
    await settle(0)
    expect(on()).toBe(false)
    expect(document.documentElement.hasAttribute(MAC_FULLSCREEN_SNAP_ATTR)).toBe(false)
    await settle(400)
    h.fs = true
    await settle(SETTLE_ASK_MS[2] - 400)
    expect(on()).toBe(true)
  })

  it('guard: an older app that never says it: the page\'s own resizes and looks, as before', async () => {
    vi.useFakeTimers()
    h.noEvent = true
    h.fs = true
    startMacFullscreenWatch()
    await settle(SETTLED_ON_MS + 1000)
    appSays('will-exit')
    expect(on()).toBe(true)
    window.dispatchEvent(new Event('resize'))
    expect(on()).toBe(false)
    h.fs = false
    await settle(3000)
    expect(on()).toBe(false)
  })

  it('guard: the word for another window changes nothing here (it listens on its own window, never on all)', async () => {
    vi.useFakeTimers()
    h.fs = true
    startMacFullscreenWatch()
    await settle(0)
    expect(h.listeners.filter((l) => l.event === FULLSCREEN_MOVE_EVENT).map((l) => l.on)).toEqual(['main'])
    appSays('will-exit', 'window-2')
    expect(on()).toBe(true)
  })

  it('guard: stopping removes the listener', async () => {
    startMacFullscreenWatch()
    await flush()
    expect(h.listeners.filter((l) => l.event === FULLSCREEN_MOVE_EVENT)).toHaveLength(1)
    __resetMacFullscreenForTests()
    expect(h.listeners.filter((l) => l.event === FULLSCREEN_MOVE_EVENT)).toHaveLength(0)
  })

  // Moving into or out of full screen: the window's buttons must stay
  // (desktop-mode/window-buttons): from the word until the answer settles.
  const moving = (): boolean => useMacFullscreenStore.getState().moving

  it('guard: leaving: moving from "will-exit" until the answer says it is done, then not', async () => {
    vi.useFakeTimers()
    h.fs = true
    startMacFullscreenWatch()
    await settle(0)
    expect(moving()).toBe(false)
    appSays('will-exit')
    expect(moving()).toBe(true)
    expect(document.documentElement.hasAttribute(MAC_FULLSCREEN_MOVING_ATTR)).toBe(true)
    await settle(500)
    expect(moving()).toBe(true)
    h.fs = false
    await settle(SETTLE_ASK_MS[3] - 500)
    expect(moving()).toBe(false)
    expect(document.documentElement.hasAttribute(MAC_FULLSCREEN_MOVING_ATTR)).toBe(false)
  })

  it('guard: entering: moving from "will-enter" until the answer turns true', async () => {
    vi.useFakeTimers()
    startMacFullscreenWatch()
    await settle(0)
    appSays('will-enter')
    expect(moving()).toBe(true)
    await settle(300)
    h.fs = true
    await settle(SETTLE_ASK_MS[3] - 300)
    expect(on()).toBe(true)
    expect(moving()).toBe(false)
  })

  it('guard: never stuck moving: a word with no move after it ends at the last look', async () => {
    vi.useFakeTimers()
    startMacFullscreenWatch()
    await settle(0)
    appSays('will-enter')
    expect(moving()).toBe(true)
    await settle(SETTLE_ASK_MS[SETTLE_ASK_MS.length - 1] + 10)
    expect(moving()).toBe(false)
  })
})
