// @vitest-environment jsdom
//
// Desktop mode on macOS, the sidebar Hidden: the window's buttons go with it,
// through the one native call (set_traffic_light_inset's `hidden`). Each
// fact sends the new answer at once; full screen and moving into or out of
// it keep them (leaving with the sidebar away, they hide only once the exit
// is done); Zen's own setting wins; the page going shows them before the
// next page loads; other systems send nothing.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const invoke = vi.hoisted(() => vi.fn(async () => null))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

type InsetCall = { hidden: boolean }

function setPlatform(platform: string): void {
  Object.defineProperty(window.navigator, 'platform', { value: platform, configurable: true })
}
function insetCalls(): InsetCall[] {
  return invoke.mock.calls.filter((c) => (c as unknown[])[0] === 'set_traffic_light_inset').map((c) => (c as unknown[])[1] as InsetCall)
}
function hiddenNow(): boolean {
  const last = insetCalls().at(-1)
  if (!last) throw new Error('no set_traffic_light_inset call')
  return last.hidden
}
const nextFrame = (): Promise<void> => new Promise((r) => requestAnimationFrame(() => r()))

import * as style from './style'
import { __resetWindowButtonsForTests, setButtonsDesktop, setButtonsPeekShown, setButtonsSidebarAway } from '@/lib/desktop-mode/window-buttons'
import { useMacFullscreenStore } from '@/lib/mac-fullscreen'

beforeEach(async () => {
  setPlatform('MacIntel')
  style.setChromeSource('style')
  document.documentElement.setAttribute('data-style', 'glass')
  await nextFrame()
  invoke.mockClear()
})

afterEach(() => {
  __resetWindowButtonsForTests()
  useMacFullscreenStore.setState({ on: false, moving: false })
  style.setChromeSource('style')
  style.reapplyTrafficLights()
  setPlatform('')
})

/** Desktop mode in front, the sidebar Hidden and away. */
function away(): void {
  setButtonsDesktop(true)
  setButtonsSidebarAway(true)
}

describe('macOS: the buttons go with the Hidden sidebar', () => {
  it('guard: hidden at once when away; shown as it starts to slide in; hidden again once it has slid out', () => {
    setButtonsDesktop(true)
    expect(hiddenNow()).toBe(false)
    setButtonsSidebarAway(true)
    expect(hiddenNow()).toBe(true)
    setButtonsPeekShown(true)
    expect(hiddenNow()).toBe(false)
    setButtonsPeekShown(false)
    expect(hiddenNow()).toBe(true)
  })

  it('guard: the style switched live to Pictures or the sidebar pinned, the mode parked or ended: shown', () => {
    away()
    setButtonsSidebarAway(false)
    expect(hiddenNow()).toBe(false)
    away()
    setButtonsDesktop(false)
    setButtonsSidebarAway(false)
    expect(hiddenNow()).toBe(false)
  })

  it('guard: full screen in and out while away: shown in full screen and while leaving it; hidden again only once the exit is done', () => {
    away()
    expect(hiddenNow()).toBe(true)
    useMacFullscreenStore.setState({ on: true, moving: false })
    expect(hiddenNow()).toBe(false)
    // "will-exit": the room comes back at once (on false) and the window is moving out.
    useMacFullscreenStore.setState({ on: false, moving: true })
    expect(hiddenNow()).toBe(false)
    // The exit is done.
    useMacFullscreenStore.setState({ on: false, moving: false })
    expect(hiddenNow()).toBe(true)
  })

  it('guard: entering full screen while away: shown from the moment it starts to move', () => {
    away()
    useMacFullscreenStore.setState({ on: false, moving: true })
    expect(hiddenNow()).toBe(false)
  })

  it('guard: Zen\'s own setting wins: Zen hidden stays hidden with the sidebar slid in; Zen shown stays shown while away', () => {
    away()
    style.setChromeSource({ zen: { corners: 'system', stoplights: 'hidden', offset: [0, 0] } })
    setButtonsPeekShown(true)
    expect(hiddenNow()).toBe(true)
    setButtonsPeekShown(false)
    style.setChromeSource({ zen: { corners: 'system', stoplights: 'round', offset: [0, 0] } })
    expect(hiddenNow()).toBe(false)
    style.setChromeSource('style')
    expect(hiddenNow()).toBe(true)
  })

  it('guard: the page going (a reload) shows the buttons before the next page loads', () => {
    away()
    expect(hiddenNow()).toBe(true)
    window.dispatchEvent(new Event('pagehide'))
    expect(hiddenNow()).toBe(false)
  })

  it('guard: a re-apply (resize, title change) keeps the answer', async () => {
    away()
    window.dispatchEvent(new Event('resize'))
    await nextFrame()
    expect(hiddenNow()).toBe(true)
  })
})

describe('other systems', () => {
  it('guard: Linux and Windows: no native call at all', () => {
    for (const p of ['Linux x86_64', 'Win32']) {
      setPlatform(p)
      invoke.mockClear()
      away()
      setButtonsPeekShown(true)
      setButtonsPeekShown(false)
      window.dispatchEvent(new Event('pagehide'))
      expect(insetCalls(), p).toEqual([])
      __resetWindowButtonsForTests()
    }
  })
})
