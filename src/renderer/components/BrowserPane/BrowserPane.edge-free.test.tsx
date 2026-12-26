// @vitest-environment jsdom
// The sidebar hidden, where no underlay cuts the page out (Windows, Linux,
// the older Mac engine): the native page lies over everything, so a Browser
// page at the window's left edge starts where the hidden sidebar's edge zone
// ends (its needs-you line within it), and the sidebar can still be reached
// there. Only then, only the left side, only a page that touches the edge;
// followed live; with the underlay nothing changes.

import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup } from '@testing-library/react'
import { invoke } from '@tauri-apps/api/core'
import { usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { useWindowFocusStore } from '@/stores/window-focus'
import { useBrowserLayeringStore } from '@/stores/browser-layering'
import { RailHiddenContext } from '@/components/Layout/rail-hidden'
import { BrowserPane } from './BrowserPane'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
const plat = vi.hoisted(() => ({ mac: false }))
vi.mock('@/lib/desktop-chrome', async (orig) => ({
  ...(await orig<typeof import('@/lib/desktop-chrome')>()),
  isMacPlatform: () => plat.mac,
}))

class ResizeObserverStub {
  observe(): void {}
  unobserve(): void {}
  disconnect(): void {}
}

/** The hidden sidebar's edge zone, as EdgePeek draws it: 2px in, 6 wide. */
const ZONE_RIGHT = 8
let dock = { x: 0, y: 32, width: 640, height: 480 }

function rectOf(b: { x: number; y: number; width: number; height: number }): DOMRect {
  return { ...b, left: b.x, top: b.y, right: b.x + b.width, bottom: b.y + b.height, toJSON: () => ({}) } as DOMRect
}

function created(): { x: number; width: number } | undefined {
  const c = vi.mocked(invoke).mock.calls.find((call) => call[0] === 'browser_create')
  return (c?.[1] as { rect: { x: number; width: number } } | undefined)?.rect
}

function lastBounds(): { x: number; width: number } | undefined {
  const all = vi.mocked(invoke).mock.calls.filter((call) => call[0] === 'browser_set_bounds')
  return (all[all.length - 1]?.[1] as { rect: { x: number; width: number } } | undefined)?.rect
}

async function flush(): Promise<void> {
  for (let i = 0; i < 3; i++)
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0))
    })
}

function pane(hidden: boolean): React.JSX.Element {
  return (
    <RailHiddenContext.Provider value={hidden}>
      <div data-edge-peek-zone="" />
      <BrowserPane itemId="b1" tabId="tab-1" paneGroupId="pg-1" url="https://example.com" />
    </RailHiddenContext.Provider>
  )
}

beforeEach(() => {
  plat.mac = false
  dock = { x: 0, y: 32, width: 640, height: 480 }
  useWindowFocusStore.setState({ isFocused: true })
  useSettingsStore.setState({ settingsOpen: false })
  usePageViewStore.setState({ page: 'agents' })
  useBrowserLayeringStore.setState({ mode: 'legacy', failed: null } as never)
  vi.mocked(invoke).mockReset()
  vi.mocked(invoke).mockImplementation(async () => null)
  globalThis.ResizeObserver = ResizeObserverStub as unknown as typeof ResizeObserver
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(function (this: HTMLElement) {
    if (this.hasAttribute('data-edge-peek-zone')) return rectOf({ x: 2, y: 32, width: 6, height: 480 })
    return rectOf(dock)
  })
  // A frame: the next task.
  vi.stubGlobal('requestAnimationFrame', (fn: FrameRequestCallback) => setTimeout(() => fn(0), 0) as unknown as number)
  vi.stubGlobal('cancelAnimationFrame', (h: number) => clearTimeout(h))
})

afterEach(() => {
  cleanup()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

describe('a Browser page with the sidebar hidden and no underlay', () => {
  it('guard: one at the window\'s left edge starts where the edge zone ends; its right edge stays', async () => {
    renderInPrimaryRoom(pane(true))
    await flush()
    expect(created()).toMatchObject({ x: ZONE_RIGHT, width: 640 - ZONE_RIGHT })
  })

  it('guard: the sidebar shown again (or as pictures): the page goes back to the edge, live', async () => {
    const r = renderInPrimaryRoom(pane(true))
    await flush()
    expect(created()).toMatchObject({ x: ZONE_RIGHT })
    r.rerender(pane(false))
    await flush()
    expect(lastBounds()).toMatchObject({ x: 0, width: 640 })
    r.rerender(pane(true))
    await flush()
    expect(lastBounds()).toMatchObject({ x: ZONE_RIGHT, width: 640 - ZONE_RIGHT })
  })

  it('guard: with the underlay (macOS) nothing changes: the page is cut out there instead', async () => {
    plat.mac = true
    useBrowserLayeringStore.setState({ mode: 'underlay', failed: null } as never)
    renderInPrimaryRoom(pane(true))
    await flush()
    expect(created()).toMatchObject({ x: 0, width: 640 })
  })

  it('guard: a page clear of the edge (a split view\'s right pane, a window further in) keeps its place', async () => {
    dock = { x: 320, y: 32, width: 320, height: 480 }
    renderInPrimaryRoom(pane(true))
    await flush()
    expect(created()).toMatchObject({ x: 320, width: 320 })
  })
})
