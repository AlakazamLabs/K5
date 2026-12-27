// @vitest-environment jsdom
//
// Desktop mode's bottom bar: the top bar's own clusters in a strip exactly the
// top bar's height (no window buttons in it), the dock in the middle with one
// app per kind, auto-hide (the edge, the rest, a held button), whether it stays
// shown saved in the shared layout, the chord, and reduce motion. The pinned
// apps: DesktopDock.pins.test.tsx.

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
  presets: null as unknown,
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
const PRESETS = { presets: [], presetsLoaded: true, fetchPresets: async () => {}, launchPreset: () => {} }
vi.mock('@/stores/presets', () => ({ usePresetsStore: { getState: () => h.presets } }))
vi.mock('@/stores/git-changes', () => ({ cachedChangesMenuState: () => undefined, probeChangesMenuState: () => new Promise(() => {}) }))
vi.mock('@/stores/settings', async () => {
  const { create } = await import('zustand')
  return { useSettingsStore: create(() => ({ keybindings: {} as Record<string, string>, settingsOpen: false })) }
})
// Zen shown in this window, by hand.
vi.mock('@/lib/zen/zen-view', async (orig) => {
  const { create } = await import('zustand')
  const zen = create(() => ({ on: false }))
  return { ...(await orig<typeof import('@/lib/zen/zen-view')>()), zenShownNow: () => zen.getState().on, useZenShown: () => zen((s) => s.on), __zen: zen }
})
vi.mock('@/stores/projects', () => {
  const state = { projects: [] as unknown[], setActiveWorkspace: vi.fn() }
  return { useProjectsStore: Object.assign((sel: (s: typeof state) => unknown) => sel(state), { getState: () => state }) }
})
vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<typeof import('@/lib/desktop-chrome')>()), isMacPlatform: () => true }))
vi.mock('@/lib/titlebar-drag', () => ({ titleBarDragOnMouseDown: () => {}, titleBarOnDoubleClick: () => {}, titleBarOnContextMenu: () => {} }))
vi.mock('@/lib/browser-overlay', () => ({ useBrowserOverlay: ({ active }: { active: boolean }) => h.overlay.push(active) }))
vi.mock('@/stores/room', () => ({ primaryRoom: () => h.room, roomProjectForCwd: () => null, roomActiveProject: () => null }))

import { DesktopBottomBar } from './DesktopBottomBar'
import { dockAppLabel } from './DesktopDock'
import { desktopKey, memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'
import { DOCK_HIDE_MS, DOCK_REVEAL_MS } from '@/lib/desktop-mode/dock-auto-hide'
import { useDesktopStackingStore } from '@/stores/desktop-stacking'
import { useSettingsStore } from '@/stores/settings'
import { useContextMenuStore } from '@/stores/context-menu'
import { usePageViewStore } from '@/stores/page-view'
import { applyAppZoomToDocument } from '@/lib/app-zoom'
import { closePlusMenu } from '@/components/PlusMenu/plus-menu-open'
import * as zenView from '@/lib/zen/zen-view'
import { desktopDockActions, setDesktopDockActions } from '@/lib/desktop-mode/dock-actions'
import { __resetServerScopesForTests, noteServerVersion } from '@/kessel/server-scope'
import { metaChordLabel } from '@/lib/shortcut-label'

const zenStore = (zenView as unknown as { __zen: { setState: (p: { on: boolean }) => void } }).__zen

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
    addTabToGroup: vi.fn(),
  }))
  // The room's own side of its tabs: it never closes here (the primary room).
  Object.assign(tabs, { room: { isDisposed: () => false, onDisposed: () => () => {} } })
  return { key: 'primary', roomId: () => 'primary', scope: { id: 'primary', hostKey: 'local', connectionKey: 'local', serverSupports: (f: string) => f === 'untitled-files' }, tabs, cwd: () => '/sample/website' }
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
  h.presets = PRESETS
  useSettingsStore.setState({ keybindings: {}, settingsOpen: false })
  usePageViewStore.setState({ page: 'agents' })
  zenStore.setState({ on: false })
  useDesktopStackingStore.setState({ stacks: {} })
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
    expect(apps.map((a) => a.getAttribute('data-dock-app'))).toEqual(['chat', 'terminal', 'browser', 'files'])
    apps.shift()
    expect(apps[0].getAttribute('aria-label')).toBe('Terminal: 2 windows')
    expect(apps[0].getAttribute('title')).toBe('Terminal: 2 windows')
    expect(apps[0].hasAttribute('data-cur')).toBe(true)
    expect(apps[1].getAttribute('aria-label')).toBe('Browser: 1 window, in the background')
    expect(apps[1].getAttribute('title')).toBe('Browser: 1 window, in the background')
    expect(container.querySelector('[data-dock-app-wrap]:nth-child(2) [data-dock-badge="count"]')?.textContent).toBe('2')
    expect(container.querySelector('[data-dock-app-wrap]:nth-child(3) [data-dock-badge="background"]')?.textContent).toBe('1')
  })

  it('guard: an app\'s words read one way: its name, a colon, then every window and how many wait or are minimised', () => {
    const app = (open: number, minimised: number, background: number) => ({ kind: 'chat' as const, windows: [], open, minimised, background })
    expect(dockAppLabel(app(1, 0, 0))).toBe('Chat: 1 window')
    expect(dockAppLabel(app(2, 0, 0))).toBe('Chat: 2 windows')
    expect(dockAppLabel(app(0, 0, 1))).toBe('Chat: 1 window, in the background')
    expect(dockAppLabel(app(1, 0, 1))).toBe('Chat: 2 windows, 1 in the background')
    expect(dockAppLabel(app(0, 1, 1))).toBe('Chat: 2 windows, 1 minimised, 1 in the background')
    expect(dockAppLabel(app(1, 1, 2))).toBe('Chat: 4 windows, 1 minimised, 2 in the background')
    expect(dockAppLabel(app(0, 2, 0))).toBe('Chat: 2 windows, minimised')
    expect(dockAppLabel(app(0, 0, 0))).toBe('Chat')
  })

  it('a click on an app with a window in the background opens it', async () => {
    const { container } = render(<DesktopBottomBar />)
    await act(async () => {
      fireEvent.click(container.querySelector('[data-dock-app="browser"]')!)
    })
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['t-3']).toBeTruthy()
  })
})

describe('an app\'s own menu', () => {
  /** The button's box as laid out, in CSS px. */
  const AT = { left: 400, top: 900 }
  /** The menu's rows, its edges and the gap above the button (CSS px). */
  const reach = (items: readonly { type?: string }[]): number => items.reduce((h, i) => h + (i.type === 'separator' ? 9 : 30), 12) + 6
  afterEach(() => {
    act(() => useContextMenuStore.getState().close())
    vi.restoreAllMocks()
    window.__k2Zoom = undefined
    applyAppZoomToDocument(1)
  })

  for (const boxes of ['window px', 'CSS px'] as const)
    for (const zoom of [1, 1.5, 2])
      it(`guard: opens just above the button at ${zoom * 100} %, where the engine reports boxes in ${boxes}`, async () => {
        const { container } = render(<DesktopBottomBar />)
        // Boxes come times the zoom in newer engines and as laid out in older ones.
        const k = boxes === 'window px' ? zoom : 1
        const html = document.documentElement
        vi.spyOn(html, 'offsetWidth', 'get').mockReturnValue(1000)
        vi.spyOn(html, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 1000 * k, 1000 * k))
        window.__k2Zoom = zoom
        applyAppZoomToDocument(zoom)
        const app = container.querySelector<HTMLElement>('[data-dock-app="terminal"]')!
        app.getBoundingClientRect = () => new DOMRect(AT.left * k, AT.top * k, 40 * k, 40 * k)
        await act(async () => void fireEvent.contextMenu(app))
        const { x, y, items, isOpen } = useContextMenuStore.getState()
        expect(isOpen).toBe(true)
        expect([x, y]).toEqual([AT.left, AT.top - reach(items)])
      })

  it('a list taller than the room above keeps to the window\'s top', async () => {
    const { container } = render(<DesktopBottomBar />)
    const app = container.querySelector<HTMLElement>('[data-dock-app="terminal"]')!
    app.getBoundingClientRect = () => new DOMRect(400, 20, 40, 40)
    await act(async () => void fireEvent.contextMenu(app))
    expect(useContextMenuStore.getState().y).toBe(4)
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

describe('Keep the App Bar shown', () => {
  it('guard: on saves it in the workspace\'s shared layout and keeps the bar shown; off round-trips', async () => {
    const { container } = render(<DesktopBottomBar />)
    // The last row of the bar's menu, with its tick.
    const row = () => useContextMenuStore.getState().items.at(-1)!
    const keep = async (): Promise<boolean | undefined> => {
      await act(async () => void fireEvent.contextMenu(dock(container)))
      expect(useContextMenuStore.getState().items.map((i) => i.label)).toEqual(['Keep the App Bar shown'])
      const was = row().checked
      await act(async () => useContextMenuStore.getState().selectItem(row().id))
      return was
    }
    expect(await keep()).toBe(false)
    expect(useDesktopModeStore.getState().desktops[KEY].state.dockPinned).toBe(true)
    expect(useDesktopModeStore.getState().desktops[KEY].revision).toBeGreaterThan(1)
    expect(dock(container).getAttribute('data-dock-state')).toBe('shown')
    expect(dock(container).hasAttribute('data-dock-pinned')).toBe(true)
    // The bar itself carries it (its room for the dock), never a :has() over its children.
    expect(container.querySelector('[data-desktop-bar]')!.hasAttribute('data-dock-pinned')).toBe(true)
    // Pinned, it doesn't float over windows, so it claims nothing over a page.
    expect(h.overlay.at(-1)).toBe(false)
    expect(await keep()).toBe(true)
    expect(useDesktopModeStore.getState().desktops[KEY].state.dockPinned).toBe(false)
    // Let go under the pointer: it stays up until the pointer leaves.
    expect(dock(container).getAttribute('data-dock-state')).toBe('shown')
  })

  it('another workspace keeps its own pin', async () => {
    await useDesktopModeStore.getState().apply(desktopKey('primary', 'p-docs:w-2'), [{ op: 'pin', on: true }])
    const { container } = render(<DesktopBottomBar />)
    expect(dock(container).hasAttribute('data-dock-pinned')).toBe(false)
  })
})

describe('only while the desktop is on screen', () => {
  const PARKED: Array<[string, () => () => void]> = [
    ['Settings', () => (useSettingsStore.setState({ settingsOpen: true }), () => useSettingsStore.setState({ settingsOpen: false }))],
    ['Zen', () => (zenStore.setState({ on: true }), () => zenStore.setState({ on: false }))],
    ['a page that is not the room', () => (usePageViewStore.setState({ page: 'projects' }), () => usePageViewStore.setState({ page: 'agents' }))],
    [
      'a dialog',
      () => {
        const d = document.createElement('div')
        d.setAttribute('role', 'dialog')
        d.setAttribute('aria-modal', 'true')
        document.body.appendChild(d)
        return () => d.remove()
      },
    ],
    [
      'a shortcut being recorded',
      () => {
        const b = document.createElement('button')
        b.setAttribute('data-keybinding-capture', '')
        document.body.appendChild(b)
        return () => b.remove()
      },
    ],
  ]
  const chord = (init: KeyboardEventInit = {}): KeyboardEvent => {
    const ev = new KeyboardEvent('keydown', { key: 'b', code: 'KeyB', ctrlKey: true, metaKey: true, bubbles: true, cancelable: true, ...init })
    act(() => void window.dispatchEvent(ev))
    return ev
  }

  it('guard: ⌃⌘B does nothing and is not swallowed in Settings, Zen, a dialog, a page that is not the room, while composing, or while a shortcut is being recorded', () => {
    const { container } = render(<DesktopBottomBar />)
    for (const [name, on] of PARKED) {
      let off = (): void => {}
      act(() => void (off = on()))
      const ev = chord()
      expect(ev.defaultPrevented, name).toBe(false)
      expect(dock(container).getAttribute('data-dock-state'), name).toBe('hidden')
      act(() => off())
    }
    const composing = chord({ isComposing: true })
    expect(composing.defaultPrevented).toBe(false)
    expect(dock(container).getAttribute('data-dock-state')).toBe('hidden')
    // On screen, it still works.
    chord()
    expect(dock(container).getAttribute('data-dock-state')).toBe('shown')
  })

  it('guard: under a page that is not the room the pointer at the edge never brings the dock up', () => {
    vi.useFakeTimers()
    usePageViewStore.setState({ page: 'projects' })
    const { container } = render(<DesktopBottomBar />)
    pointer(0, 0)
    act(() => void vi.advanceTimersByTime(DOCK_REVEAL_MS * 4))
    expect(dock(container).getAttribute('data-dock-state')).toBe('hidden')
  })
})

describe('the dock and focus', () => {
  it('guard: a focused drawer app is the dock\'s current app', async () => {
    await useDesktopModeStore.getState().apply(KEY, [{ op: 'place', id: 'app:files', r: [0.1, 0.1, 0.3, 0.3] }])
    useDesktopStackingStore.setState({ stacks: { [KEY]: { order: ['t-1', 't-2', 'app:files'], focused: 'app:files' } } })
    const { container } = render(<DesktopBottomBar />)
    expect(container.querySelector('[data-dock-app="files"]')!.hasAttribute('data-cur')).toBe(true)
    expect(container.querySelector('[data-dock-app="terminal"]')!.hasAttribute('data-cur')).toBe(false)
  })

  it('guard: the + panel still opens when loading the presets fails', async () => {
    h.presets = { ...PRESETS, presetsLoaded: false, fetchPresets: async () => Promise.reject(new Error('offline')) }
    const { container } = render(<DesktopBottomBar />)
    await act(async () => {
      fireEvent.click(container.querySelector('[data-dock-plus]')!)
    })
    await act(async () => {})
    expect(document.querySelector('[data-plus-menu]')).not.toBeNull()
    act(() => closePlusMenu())
  })
})

describe('the dock\'s +: the tab bar\'s panel', () => {
  const rows = (col: string): string[] =>
    Array.from(document.querySelectorAll(`[data-plus-column="${col}"] [data-plus-item]`)).map((el) => el.getAttribute('data-plus-item') ?? '')

  afterEach(() => {
    act(() => closePlusMenu())
    setDesktopDockActions(null)
    __resetServerScopesForTests()
  })

  it('guard: the same columns as the tab bar (New file too), the drawer apps in Apps', async () => {
    noteServerVersion('local', null, ['board-file-v1'])
    h.presets = { ...PRESETS, presets: [{ id: 'claude', label: 'Claude', command: 'claude', icon: null, enabled: 1, sortOrder: 0, isBuiltIn: 1, createdAt: 1 }] }
    const { container } = render(<DesktopBottomBar />)
    await act(async () => {
      fireEvent.click(container.querySelector('[data-dock-plus]')!)
    })
    expect(container.querySelector('[data-dock-plus]')!.getAttribute('aria-expanded')).toBe('true')
    expect(rows('agents')).toEqual(['preset:claude'])
    expect(rows('apps')).toEqual(['terminal', 'browser', 'design', 'changes', 'app:files', 'app:agent', 'app:history', 'app:workspace'])
    // The dock's own side panels stand under a small heading of their own.
    const heads = Array.from(document.querySelectorAll('[data-plus-column="apps"] [data-plus-subheading]')).map((el) => el.textContent)
    expect(heads).toEqual(['Side panels'])
    expect(document.querySelector('[data-plus-item="app:files"]')!.parentElement!.querySelector('[data-plus-subheading]')?.textContent).toBe('Side panels')
    // The New file column too. Board needs its core, and this server has no cores: no Board row.
    expect(rows('files')).toContain('new:markdown')
    expect(rows('files')).not.toContain('new:board')
    // The chords work in Desktop mode too, so they show here as in the tab bar.
    expect(document.querySelector('[data-plus-item="terminal"] [data-plus-shortcut]')?.textContent).toBe(metaChordLabel('Meta+T'))
    expect(document.querySelector('[data-plus-item="preset:claude"] [data-plus-shortcut]')?.textContent).toBe(metaChordLabel('Shift+Meta+T'))
  })

  it('guard: a pick opens in column 0 (a window here), and a drawer app opens as a window', async () => {
    const showWindow = vi.fn()
    setDesktopDockActions({ ...desktopDockActions(), showWindow })
    const { container } = render(<DesktopBottomBar />)
    const room = h.room as { tabs: { getState: () => { addTabToGroup: ReturnType<typeof vi.fn> } } }
    await act(async () => {
      fireEvent.click(container.querySelector('[data-dock-plus]')!)
    })
    await act(async () => {
      fireEvent.click(document.querySelector('[data-plus-item="terminal"]')!)
    })
    expect(room.tabs.getState().addTabToGroup).toHaveBeenCalledWith(0, '/sample/website')
    expect(document.querySelector('[data-plus-menu]')).toBeNull()
    await act(async () => {
      fireEvent.click(container.querySelector('[data-dock-plus]')!)
    })
    await act(async () => {
      fireEvent.click(document.querySelector('[data-plus-item="app:files"]')!)
    })
    expect(showWindow).toHaveBeenCalledWith(expect.objectContaining({ key: KEY }), 'app:files')
  })

  it('guard: a view-only room has no + in the dock', () => {
    h.room = { ...(makeRoom() as object), readOnly: true }
    const { container } = render(<DesktopBottomBar />)
    expect(container.querySelector('[data-dock-plus]')).toBeNull()
  })

  it('guard: Esc in the panel closes it and leaves the dock alone', async () => {
    const { container } = render(<DesktopBottomBar />)
    act(() => void fireEvent.keyDown(window, { key: 'b', code: 'KeyB', ctrlKey: true, metaKey: true }))
    expect(dock(container).getAttribute('data-dock-state')).toBe('shown')
    await act(async () => {
      fireEvent.click(container.querySelector('[data-dock-plus]')!)
    })
    const field = document.querySelector('[data-plus-menu] input') as HTMLInputElement
    await act(async () => {
      fireEvent.keyDown(field, { key: 'Escape' })
    })
    expect(document.querySelector('[data-plus-menu]')).toBeNull()
    expect(dock(container).getAttribute('data-dock-state')).toBe('shown')
  })
})
