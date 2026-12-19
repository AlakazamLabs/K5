// @vitest-environment jsdom
//
// Desktop mode's bottom bar: the top bar's own clusters in a strip exactly the
// top bar's height (no window buttons in it), the dock in the middle with one
// app per kind, auto-hide (the edge, the rest, a held button), the pin saved
// in the shared layout, the chord, and reduce motion.

import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { create } from 'zustand'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'

const h = vi.hoisted(() => ({
  left: [] as Array<{ osChrome?: boolean }>,
  right: [] as Array<{ windowControls?: boolean }>,
  overlay: [] as boolean[],
  reduce: false,
  room: null as unknown,
}))

vi.mock('@/components/TopBar/TopBar', () => ({
  TopBarLeftCluster: (p: { osChrome?: boolean }) => {
    h.left.push(p)
    return <div data-testid="bar-left" />
  },
  TopBarRightCluster: (p: { windowControls?: boolean }) => {
    h.right.push(p)
    return <div data-testid="bar-right" />
  },
}))
vi.mock('@/components/TabBar/TabBar', () => ({ buildPlusMenuItems: () => [{ id: 'terminal', label: 'Terminal' }] }))
vi.mock('@/stores/presets', () => ({ usePresetsStore: { getState: () => ({ presets: [], presetsLoaded: true, fetchPresets: async () => {}, launchPreset: vi.fn() }) } }))
vi.mock('@/stores/git-changes', () => ({ cachedChangesMenuState: () => undefined }))
vi.mock('@/stores/settings', () => {
  const state = { keybindings: {} }
  return { useSettingsStore: Object.assign((sel: (s: typeof state) => unknown) => sel(state), { getState: () => state }) }
})
vi.mock('@/stores/projects', () => {
  const state = { projects: [] as unknown[], setActiveWorkspace: vi.fn() }
  return { useProjectsStore: Object.assign((sel: (s: typeof state) => unknown) => sel(state), { getState: () => state }) }
})
vi.mock('@/lib/desktop-chrome', () => ({ isMacPlatform: () => true }))
vi.mock('@/lib/titlebar-drag', () => ({ titleBarDragOnMouseDown: () => {}, titleBarOnDoubleClick: () => {}, titleBarOnContextMenu: () => {} }))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: ({ active }: { active: boolean }) => h.overlay.push(active) }))
vi.mock('@/stores/room', () => ({ primaryRoom: () => h.room }))

import { DesktopBottomBar } from './DesktopBottomBar'
import { desktopKey, memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'
import { DOCK_HIDE_MS, DOCK_REVEAL_MS } from '@/lib/desktop-mode/dock-auto-hide'

const LAYOUT = 'p-website:w-1'
const KEY = desktopKey('primary', LAYOUT)

function tab(id: string, type: string, title = id) {
  return { id, title, isSystemAgent: false, mosaicTree: null, paneGroups: new Map([['g', { items: [{ type, data: {} }], activeItemIndex: 0 }]]) }
}

function makeRoom() {
  const tabs = create(() => ({
    tabs: [tab('t-1', 'terminal', 'build'), tab('t-2', 'terminal', 'tests'), tab('t-3', 'browser', 'docs')],
    extraGroups: [] as unknown[],
    activeTabId: 't-1',
    activeGroupIndex: 0,
    activeWorkspaceKey: LAYOUT,
    setActiveTab: vi.fn(),
    setActiveGroup: vi.fn(),
    setActiveTabInGroup: vi.fn(),
  }))
  return { key: 'primary', scope: { id: 'primary', serverSupports: () => false }, tabs, cwd: () => '/sample/website' }
}

function matchMedia(reduce: boolean) {
  return (q: string) => ({ matches: q.includes('reduce') && reduce, media: q, addEventListener() {}, removeEventListener() {} })
}

const dock = (c: HTMLElement) => c.querySelector<HTMLElement>('[data-desktop-dock]')!
const pointer = (x: number, y: number, buttons = 0) => act(() => void window.dispatchEvent(new MouseEvent('pointermove', { clientX: x, clientY: y, buttons })))

beforeEach(async () => {
  h.left = []
  h.right = []
  h.overlay = []
  h.room = makeRoom()
  vi.stubGlobal('matchMedia', matchMedia(false))
  useDesktopModeStore.setState({ desktops: {} })
  setDesktopBackend(memoryDesktopBackend())
  // Two windows placed, the browser tab waits in the background.
  await useDesktopModeStore.getState().apply(KEY, [
    { op: 'place', id: 't-1', r: [0, 0, 0.5, 0.5] },
    { op: 'place', id: 't-2', r: [0.5, 0, 0.5, 0.5] },
  ])
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

describe('the strip', () => {
  it('guard: the top bar\'s own clusters, at exactly the top bar\'s height, without the window buttons', () => {
    const { container, getByTestId } = render(<DesktopBottomBar />)
    const bar = container.querySelector<HTMLElement>('[data-desktop-bar]')!
    expect(bar.getAttribute('data-chrome')).toBe('bar')
    expect(bar.getAttribute('data-bar-edge')).toBe('bottom')
    const strip = bar.querySelector<HTMLElement>('[data-desktop-bar-strip]')!
    expect(strip.style.height).toBe(TOPBAR_HEIGHT_CSS)
    expect(strip.contains(getByTestId('bar-left'))).toBe(true)
    expect(strip.contains(getByTestId('bar-right'))).toBe(true)
    expect(h.left.every((p) => p.osChrome === false)).toBe(true)
    expect(h.right.length).toBeGreaterThan(0)
    expect(h.right.every((p) => p.windowControls === false)).toBe(true)
  })
})

describe('the dock', () => {
  it('one app per kind, with counts, the background badge and words for each', () => {
    const { container } = render(<DesktopBottomBar />)
    const apps = Array.from(dock(container).querySelectorAll('[data-dock-app]'))
    expect(apps.map((a) => a.getAttribute('data-dock-app'))).toEqual(['terminal', 'browser'])
    expect(apps[0].getAttribute('aria-label')).toBe('Terminal, 2 windows')
    expect(apps[0].hasAttribute('data-cur')).toBe(true)
    expect(apps[1].getAttribute('aria-label')).toBe('Browser, 1 in the background')
    expect(container.querySelector('[data-dock-app-wrap]:nth-child(1) [data-dock-badge="count"]')?.textContent).toBe('2')
    expect(container.querySelector('[data-dock-app-wrap]:nth-child(2) [data-dock-badge="background"]')?.textContent).toBe('1')
  })

  it('a click on an app with a window in the background opens it', async () => {
    const { container } = render(<DesktopBottomBar />)
    await act(async () => {
      fireEvent.click(container.querySelector('[data-dock-app="browser"]')!)
    })
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['t-3']).toBeTruthy()
  })
})

describe('auto-hide', () => {
  it('guard: hidden at first; the edge brings it up after the rest, and it goes once the pointer leaves', () => {
    vi.useFakeTimers()
    const { container } = render(<DesktopBottomBar />)
    expect(dock(container).getAttribute('data-dock-state')).toBe('hidden')
    expect(dock(container).hasAttribute('inert')).toBe(true)
    // jsdom draws nothing: the bar's box is 0×0 at the origin, so (0, 0) is its edge.
    pointer(0, 0)
    act(() => void vi.advanceTimersByTime(DOCK_REVEAL_MS - 1))
    expect(dock(container).getAttribute('data-dock-state')).toBe('hidden')
    act(() => void vi.advanceTimersByTime(1))
    expect(dock(container).getAttribute('data-dock-state')).toBe('shown')
    expect(h.overlay.at(-1)).toBe(true)
    pointer(0, -100)
    act(() => void vi.advanceTimersByTime(DOCK_HIDE_MS))
    expect(dock(container).getAttribute('data-dock-state')).toBe('hidden')
  })

  it('guard: a window dragged past the edge (a button held) never brings it up', () => {
    vi.useFakeTimers()
    const { container } = render(<DesktopBottomBar />)
    pointer(0, 0, 1)
    act(() => void vi.advanceTimersByTime(DOCK_REVEAL_MS * 4))
    expect(dock(container).getAttribute('data-dock-state')).toBe('hidden')
  })

  it('guard: the chord shows and hides it (⌃⌘B)', () => {
    const { container } = render(<DesktopBottomBar />)
    const chord = () => act(() => void fireEvent.keyDown(window, { key: 'b', code: 'KeyB', ctrlKey: true, metaKey: true }))
    chord()
    expect(dock(container).getAttribute('data-dock-state')).toBe('shown')
    chord()
    expect(dock(container).getAttribute('data-dock-state')).toBe('hidden')
  })

  it('guard: reduce motion means no slide', () => {
    vi.stubGlobal('matchMedia', matchMedia(true))
    const { container } = render(<DesktopBottomBar />)
    expect(dock(container).getAttribute('data-dock-motion')).toBe('none')
    cleanup()
    vi.stubGlobal('matchMedia', matchMedia(false))
    expect(dock(render(<DesktopBottomBar />).container).getAttribute('data-dock-motion')).toBe('slide')
  })
})

describe('the pin', () => {
  it('guard: pinning saves it in the workspace\'s shared layout and keeps the dock shown; unpinning round-trips', async () => {
    const { container } = render(<DesktopBottomBar />)
    const pin = () => container.querySelector<HTMLButtonElement>('[data-dock-pin]')!
    expect(pin().getAttribute('aria-pressed')).toBe('false')
    await act(async () => {
      fireEvent.click(pin())
    })
    expect(useDesktopModeStore.getState().desktops[KEY].state.dockPinned).toBe(true)
    expect(useDesktopModeStore.getState().desktops[KEY].revision).toBeGreaterThan(1)
    expect(pin().getAttribute('aria-pressed')).toBe('true')
    expect(dock(container).getAttribute('data-dock-state')).toBe('shown')
    expect(dock(container).hasAttribute('data-dock-pinned')).toBe(true)
    // The bar itself carries it (its room for the dock), never a :has() over its children.
    expect(container.querySelector('[data-desktop-bar]')!.hasAttribute('data-dock-pinned')).toBe(true)
    // Pinned, it doesn't float over windows, so it claims nothing over a page.
    expect(h.overlay.at(-1)).toBe(false)
    await act(async () => {
      fireEvent.click(pin())
    })
    expect(useDesktopModeStore.getState().desktops[KEY].state.dockPinned).toBe(false)
    // Let go under the pointer: it stays up until the pointer leaves.
    expect(dock(container).getAttribute('data-dock-state')).toBe('shown')
  })

  it('another workspace keeps its own pin', async () => {
    await useDesktopModeStore.getState().apply(desktopKey('primary', 'p-docs:w-2'), [{ op: 'pin', on: true }])
    const { container } = render(<DesktopBottomBar />)
    expect(container.querySelector('[data-dock-pin]')!.getAttribute('aria-pressed')).toBe('false')
  })
})
