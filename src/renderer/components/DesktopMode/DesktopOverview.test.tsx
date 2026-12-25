// @vitest-environment jsdom
//
// Desktop mode's Overview: the button and ⇧⌘O open it, over the desktop area
// only; every desktop shows as a thumbnail of its shared layout (the shown one
// marked); a click switches workspace and closes it; Esc closes it; another
// workspace from the sidebar closes it; the grid's sizes; the chord is clear
// of every other default.

import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { create } from 'zustand'
import { HOTKEYS, getDefaultKeybindings } from '@shared/hotkeys'

const h = vi.hoisted(() => ({ room: null as unknown, setActiveWorkspace: vi.fn(), projects: null as unknown, hostChange: new Set<(next: string, prev: string) => void>() }))

vi.mock('@/stores/room', () => ({ primaryRoom: () => h.room }))
// The server's whole list of desktop layouts (desktop/load-all), sample.
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, path: string) =>
    path === 'workspace-layouts/desktop/load-all'
      ? [
          { projectId: 'p-website', workspaceId: 'w-website', revision: 2, state: { v: 1, dockPinned: false, windows: { 't-1': { r: [0, 0, 0.5, 0.5] }, 't-2': { r: [0.5, 0, 0.5, 0.5] } } } },
          { projectId: 'p-atlas', workspaceId: 'w-atlas', revision: 1, state: { v: 1, dockPinned: false, windows: { 't-9': { r: [0.1, 0.1, 0.6, 0.6] } } } },
        ]
      : {},
  ),
  daemonCliPost: vi.fn(async () => ({})),
}))
vi.mock('@/stores/settings', async () => {
  const { create } = await import('zustand')
  return { useSettingsStore: create(() => ({ keybindings: {} as Record<string, string>, settingsOpen: false })) }
})
const ws = (id: string) => ({ id, name: 'main', branch: null })
const PROJECTS = [
  { id: 'p-website', name: 'website', desktopMode: 1, workspaces: [ws('w-website')] },
  { id: 'p-docs', name: 'docs', desktopMode: 0, workspaces: [ws('w-docs')] },
  { id: 'p-atlas', name: 'atlas', desktopMode: 1, workspaces: [ws('w-atlas')] },
]
vi.mock('@/stores/projects', () => {
  const state = {
    get projects() {
      return h.projects
    },
    setActiveWorkspace: (...a: unknown[]) => h.setActiveWorkspace(...a),
  }
  return { useProjectsStore: Object.assign((sel: (s: typeof state) => unknown) => sel(state), { getState: () => state }) }
})
// Zen shown in this window, by hand.
vi.mock('@/lib/zen/zen-view', async (orig) => {
  const { create } = await import('zustand')
  const zen = create(() => ({ on: false }))
  return { ...(await orig<typeof import('@/lib/zen/zen-view')>()), zenShownNow: () => zen.getState().on, useZenShown: () => zen((s) => s.on), __zen: zen }
})
// The window's server changing, by hand.
vi.mock('@/stores/connect-host', async (orig) => ({
  ...(await orig<typeof import('@/stores/connect-host')>()),
  onActiveHostChange: (fn: (next: string, prev: string) => void) => {
    h.hostChange.add(fn)
    return () => void h.hostChange.delete(fn)
  },
}))
// The roster is seeded by hand (Sessions in the Thread's case).
vi.mock('@/stores/session-roster', async (orig) => ({
  ...(await orig<typeof import('@/stores/session-roster')>()),
  attachSessionRoster: () => () => {},
  refreshSessionRoster: async () => {},
}))
vi.mock('@/lib/desktop-chrome', async () => {
  const actual = await vi.importActual<typeof import('@/lib/desktop-chrome')>('@/lib/desktop-chrome')
  return { ...actual, isMacPlatform: () => true }
})

import { DesktopOverviewControl, isOverviewChord, loadAllDesktops, overviewGrid, useDesktopOverviewStore } from './DesktopOverview'
import { desktopStateFromWire, dropWindowServerDesktops, memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'
import { useDesktopStackingStore } from '@/stores/desktop-stacking'
import { useSettingsStore } from '@/stores/settings'
import { usePageViewStore } from '@/stores/page-view'
import * as zenView from '@/lib/zen/zen-view'
import { rosterKey, useSessionRosterStore } from '@/stores/session-roster'

const zenStore = (zenView as unknown as { __zen: { setState: (p: { on: boolean }) => void } }).__zen

const term = (id: string, title: string) => ({ id, title, isSystemAgent: false, mosaicTree: null, paneGroups: new Map([['g', { items: [{ type: 'terminal', data: {} }], activeItemIndex: 0 }]]) })

beforeEach(async () => {
  h.setActiveWorkspace = vi.fn()
  h.room = {
    scope: { id: 'primary' },
    tabs: create(() => ({
      activeWorkspaceKey: 'p-website:w-website',
      tabs: [term('t-1', 'build'), term('t-2', 'tests')],
      extraGroups: [],
      backgroundWorkspaces: {},
      workspaceLayouts: {
        'p-atlas:w-atlas': { tabs: [{ id: 't-9', title: 'server', mosaicTree: null, paneGroups: { g: { id: 'g', items: [{ type: 'terminal', data: {} }], activeItemIndex: 0 } } }] },
      },
    })),
  }
  h.projects = PROJECTS
  useDesktopOverviewStore.setState({ open: false })
  useDesktopModeStore.setState({ desktops: {} })
  useDesktopStackingStore.setState({ stacks: {} })
  useSettingsStore.setState({ keybindings: {}, settingsOpen: false })
  usePageViewStore.setState({ page: 'agents' })
  zenStore.setState({ on: false })
  setDesktopBackend(memoryDesktopBackend())
})

afterEach(() => cleanup())

// The desktop area Overview covers (DesktopCanvas draws it in the app).
const withCanvas = (ui: React.ReactElement) => render(<>
  <div data-desktop-canvas="" data-testid="canvas" />
  {ui}
</>)

const sheet = () => document.querySelector('[data-desktop-overview]')

describe('Overview', () => {
  it('guard: the button opens every desktop as a thumbnail of its layout, the shown one marked', async () => {
    const { getByLabelText, getByTestId } = withCanvas(<DesktopOverviewControl />)
    expect(sheet()).toBeNull()
    await act(async () => {
      fireEvent.click(getByLabelText('Overview'))
    })
    expect(sheet()).toBeTruthy()
    // Over the desktop area only: the sidebar stays in sight and in use.
    expect(getByTestId('canvas').contains(sheet())).toBe(true)
    const thumbs = Array.from(document.querySelectorAll('[data-overview-desktop]'))
    expect(thumbs.map((t) => t.getAttribute('data-overview-desktop'))).toEqual(['p-website:w-website', 'p-atlas:w-atlas'])
    expect(thumbs[0].getAttribute('aria-current')).toBe('true')
    expect(thumbs[0].getAttribute('aria-label')).toBe('website, 2 windows, shown now')
    expect(thumbs[0].querySelectorAll('[data-overview-window]').length).toBe(2)
    // Another workspace's titles come from its saved layout.
    expect(thumbs[1].textContent).toContain('server')
  })

  it('guard: a click switches to that workspace and closes; Esc closes', async () => {
    useDesktopOverviewStore.setState({ open: true })
    withCanvas(<DesktopOverviewControl />)
    await act(async () => {})
    fireEvent.click(document.querySelector('[data-overview-desktop="p-atlas:w-atlas"]')!)
    expect(h.setActiveWorkspace).toHaveBeenCalledWith('p-atlas', 'w-atlas')
    expect(sheet()).toBeNull()
    act(() => useDesktopOverviewStore.setState({ open: true }))
    expect(sheet()).toBeTruthy()
    act(() => void fireEvent.keyDown(document, { key: 'Escape' }))
    expect(sheet()).toBeNull()
  })

  it('guard: ⇧⌘O opens and closes it', () => {
    withCanvas(<DesktopOverviewControl />)
    const chord = () => act(() => void fireEvent.keyDown(window, { key: 'O', code: 'KeyO', metaKey: true, shiftKey: true }))
    chord()
    expect(sheet()).toBeTruthy()
    chord()
    expect(sheet()).toBeNull()
  })

  it('guard: another workspace from the sidebar closes it', async () => {
    useDesktopOverviewStore.setState({ open: true })
    withCanvas(<DesktopOverviewControl />)
    await act(async () => {})
    expect(sheet()).toBeTruthy()
    act(() => (h.room as { tabs: { setState: (p: object) => void } }).tabs.setState({ activeWorkspaceKey: 'p-atlas:w-atlas' }))
    expect(sheet()).toBeNull()
  })

  it('guard: the grid: about 3 across at 1440, up to 4 when wide, each the desktop\'s shape, words never under 11px', () => {
    const at1440 = overviewGrid(1150, 830, 5)
    expect(at1440.cols).toBe(3)
    expect(at1440.thumbW).toBeGreaterThan(300)
    expect(at1440.thumbH).toBe(Math.round(at1440.thumbW / (1150 / 830)))
    expect(overviewGrid(1700, 900, 8).cols).toBe(4)
    // Two desktops keep the 3-across size, centred.
    expect(overviewGrid(1150, 830, 2)).toMatchObject({ cols: 2, thumbW: at1440.thumbW })
    expect(overviewGrid(600, 500, 3).fontPx).toBe(11)
    expect(overviewGrid(1700, 900, 8).fontPx).toBeLessThanOrEqual(14)
  })

  it('guard: ⇧⌘O on macOS and Ctrl+Shift+O elsewhere, clear of every other default', () => {
    const def = HOTKEYS.find((k) => k.id === 'desktopOverview')!
    expect([def.defaultKey, def.defaultKeyOther]).toEqual(['Meta+Shift+O', 'Ctrl+Shift+O'])
    for (const mac of [true, false]) {
      const map = getDefaultKeybindings(mac)
      for (const [id, combo] of Object.entries(map)) if (id !== 'desktopOverview') expect(combo, id).not.toBe(map.desktopOverview)
    }
    const ev = { key: 'o', code: 'KeyO', metaKey: false, ctrlKey: true, altKey: false, shiftKey: true }
    expect(isOverviewChord(ev, {}, false)).toBe(true)
    expect(isOverviewChord({ ...ev, shiftKey: false }, {}, false)).toBe(false)
  })
})

/** Each way the desktop can be off the screen or the keys taken elsewhere: on, then off again. */
const PARKED: Array<[string, () => () => void]> = [
  ['Settings', () => (useSettingsStore.setState({ settingsOpen: true }), () => useSettingsStore.setState({ settingsOpen: false }))],
  ['Zen', () => (zenStore.setState({ on: true }), () => zenStore.setState({ on: false }))],
  ['a page that is not the room', () => (usePageViewStore.setState({ page: 'projects' }), () => usePageViewStore.setState({ page: 'agents' }))],
]
const dialog = (): (() => void) => {
  const d = document.createElement('div')
  d.setAttribute('role', 'dialog')
  d.setAttribute('aria-modal', 'true')
  document.body.appendChild(d)
  return () => d.remove()
}
const recording = (): (() => void) => {
  const b = document.createElement('button')
  b.setAttribute('data-keybinding-capture', '')
  document.body.appendChild(b)
  return () => b.remove()
}
const press = (init: KeyboardEventInit): KeyboardEvent => {
  const ev = new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init })
  act(() => void window.dispatchEvent(ev))
  return ev
}
const OVERVIEW_CHORD = { key: 'O', code: 'KeyO', metaKey: true, shiftKey: true }

describe('Overview, only while the desktop is on screen', () => {
  it('guard: ⇧⌘O does nothing and is not swallowed in Settings, Zen, a dialog, a page that is not the room, while composing, or while a shortcut is being recorded', () => {
    withCanvas(<DesktopOverviewControl />)
    for (const [name, on] of [...PARKED, ['a dialog', dialog] as const, ['a shortcut being recorded', recording] as const]) {
      let off = (): void => {}
      act(() => void (off = on()))
      const ev = press(OVERVIEW_CHORD)
      expect(ev.defaultPrevented, name).toBe(false)
      expect(sheet(), name).toBeNull()
      act(() => off())
    }
    const composing = press({ ...OVERVIEW_CHORD, isComposing: true })
    expect(composing.defaultPrevented).toBe(false)
    expect(sheet()).toBeNull()
    // On screen, it still opens.
    press(OVERVIEW_CHORD)
    expect(sheet()).toBeTruthy()
  })

  it('guard: the desktop leaving the screen (Settings, Zen, another page) closes it', async () => {
    withCanvas(<DesktopOverviewControl />)
    for (const [name, on] of PARKED) {
      act(() => useDesktopOverviewStore.setState({ open: true }))
      await act(async () => {})
      expect(sheet(), name).toBeTruthy()
      let off = (): void => {}
      act(() => void (off = on()))
      expect(useDesktopOverviewStore.getState().open, name).toBe(false)
      act(() => off())
    }
  })

  it('guard: with a dialog over it, Esc is the dialog\'s, not taken', async () => {
    useDesktopOverviewStore.setState({ open: true })
    withCanvas(<DesktopOverviewControl />)
    await act(async () => {})
    const off = dialog()
    const ev = press({ key: 'Escape', code: 'Escape' })
    expect(ev.defaultPrevented).toBe(false)
    expect(sheet()).toBeTruthy()
    off()
  })
})

describe('Overview, its size, focus and server', () => {
  it('guard: under App Zoom it measures the desktop in CSS px, so the grid fits', async () => {
    const r = withCanvas(<DesktopOverviewControl />)
    const canvas = r.getByTestId('canvas')
    Object.defineProperty(canvas, 'clientWidth', { configurable: true, value: 1150 })
    Object.defineProperty(canvas, 'clientHeight', { configurable: true, value: 830 })
    // 150%: the box in window px is half as big again.
    canvas.getBoundingClientRect = () => ({ x: 0, y: 0, left: 0, top: 0, width: 1725, height: 1245, right: 1725, bottom: 1245, toJSON: () => ({}) }) as DOMRect
    act(() => useDesktopOverviewStore.setState({ open: true }))
    await act(async () => {})
    const thumb = document.querySelector<HTMLElement>('[data-overview-desktop]')!
    expect(thumb.style.width).toBe(`${overviewGrid(1150, 830, 2).thumbW}px`)
  })

  it('guard: Esc closes it and gives focus back to what had it', async () => {
    const r = withCanvas(
      <>
        <button type="button" data-testid="opener">
          open
        </button>
        <DesktopOverviewControl />
      </>,
    )
    const opener = r.getByTestId('opener')
    opener.focus()
    act(() => useDesktopOverviewStore.setState({ open: true }))
    await act(async () => {})
    document.querySelector<HTMLElement>('[data-overview-desktop]')!.focus()
    expect(document.activeElement?.hasAttribute('data-overview-desktop')).toBe(true)
    press({ key: 'Escape', code: 'Escape' })
    expect(sheet()).toBeNull()
    expect(document.activeElement).toBe(opener)
  })

  it('guard: with no desktops, the sheet itself takes focus', async () => {
    h.projects = []
    withCanvas(<DesktopOverviewControl />)
    act(() => useDesktopOverviewStore.setState({ open: true }))
    await act(async () => {})
    await act(() => new Promise((done) => setTimeout(done, 50)))
    expect(sheet()!.getAttribute('tabindex')).toBe('-1')
    expect(document.activeElement).toBe(sheet())
  })

  it('guard: the window\'s server changing while it is open closes it', async () => {
    useDesktopOverviewStore.setState({ open: true })
    withCanvas(<DesktopOverviewControl />)
    await act(async () => {})
    expect(sheet()).toBeTruthy()
    act(() => h.hostChange.forEach((fn) => fn('server-b', 'server-a')))
    expect(sheet()).toBeNull()
  })

  it('guard: what load-all brought in goes when the window\'s server changes, with no desktop attached', async () => {
    const room = { ...(h.room as object), scope: { id: 'primary', isPrimary: true } }
    await loadAllDesktops(room as never)
    expect(Object.keys(useDesktopModeStore.getState().desktops).sort()).toEqual(['primary|p-atlas:w-atlas', 'primary|p-website:w-website'])
    dropWindowServerDesktops()
    expect(useDesktopModeStore.getState().desktops).toEqual({})
  })

  it('guard: a thumbnail stacks its windows as this client does', async () => {
    useDesktopStackingStore.setState({ stacks: { 'primary|p-website:w-website': { order: ['t-2', 't-1'], focused: 't-1' } } })
    useDesktopOverviewStore.setState({ open: true })
    withCanvas(<DesktopOverviewControl />)
    await act(async () => {})
    const titles = Array.from(document.querySelectorAll('[data-overview-desktop="p-website:w-website"] [data-overview-window]')).map((w) => w.textContent)
    expect(titles).toEqual(['tests', 'build'])
  })

  it('guard: the shown desktop\'s thumbnail follows its split columns', async () => {
    const KEY = 'primary|p-website:w-website'
    const r = (x: number, y: number) => ({ r: [x, y, 0.5, 0.5] })
    useDesktopModeStore.getState().receive(KEY, { state: desktopStateFromWire({ v: 1, dockPinned: false, windows: { 't-1': r(0, 0), 't-2': r(0.5, 0), 't-3': r(0, 0.5) } }), revision: 9 })
    useDesktopOverviewStore.setState({ open: true })
    withCanvas(<DesktopOverviewControl />)
    await act(async () => {})
    const count = () => document.querySelectorAll('[data-overview-desktop="p-website:w-website"] [data-overview-window]').length
    expect(count()).toBe(2)
    act(() => (h.room as { tabs: { setState: (p: object) => void } }).tabs.setState({ extraGroups: [{ tabs: [term('t-3', 'logs')], activeTabId: 't-3' }] }))
    expect(count()).toBe(3)
  })
})

describe('desktop overview: Sessions in the Thread', () => {
  it("guard: with that switch on too, a session in the Chat window is no box, even with a saved window; with it off, it is", async () => {
    const KEY = 'primary|p-website:w-website'
    const chat = { id: 'chat', title: 'Chat', isSystemAgent: true, mosaicTree: null, paneGroups: new Map([['a', { items: [{ type: 'agent', data: { section: 'chat' } }], activeItemIndex: 0 }]]) }
    const sidecar = { id: 's-1', title: 'reviewer', isSystemAgent: false, mosaicTree: null, paneGroups: new Map([['pg1', { items: [{ type: 'terminal', data: { terminalId: 'pg1', command: 'claude' } }], activeItemIndex: 0 }]]) }
    const room = h.room as { tabs: { setState: (p: object) => void } }
    room.tabs.setState({ tabs: [chat, sidecar, term('t-1', 'build')] })
    const projects = create(() => ({ projects: [{ id: 'p-website', path: '/work/website', name: 'website', desktopMode: 1, sessionsInThread: 1, workspaces: [ws('w-website')] }] }))
    h.room = { ...(h.room as object), projects }
    useSessionRosterStore.setState({
      byKey: { [rosterKey({ id: 'primary' }, 'p-website')]: { loaded: true, error: null, ended: [], sidecars: null, rows: [{ role: 'sidecar', agentName: 'tab-pg1', paneGroupId: 'pg1' } as never] } },
    })
    const r = (x: number) => ({ r: [x, 0, 0.3, 0.5] })
    useDesktopModeStore.getState().receive(KEY, { state: desktopStateFromWire({ v: 1, dockPinned: false, windows: { chat: r(0), 's-1': r(0.3), 't-1': r(0.6) } }), revision: 9 })
    useDesktopOverviewStore.setState({ open: true })
    withCanvas(<DesktopOverviewControl />)
    await act(async () => {})
    const titles = () => Array.from(document.querySelectorAll('[data-overview-desktop="p-website:w-website"] [data-overview-window]')).map((w) => w.textContent)
    expect(titles()).toEqual(['Chat', 'build'])
    act(() => projects.setState({ projects: [{ ...projects.getState().projects[0], sessionsInThread: 0 }] }))
    expect(titles()).toEqual(['Chat', 'reviewer', 'build'])
    useSessionRosterStore.setState({ byKey: {} })
  })

  it("guard: a workspace nobody has opened here yet (read from its saved layout, flat items) with that switch on: no crash, and its session is no box", async () => {
    const r = (x: number) => ({ r: [x, 0, 0.3, 0.5] })
    const room = h.room as { tabs: { setState: (p: object) => void } }
    room.tabs.setState({
      workspaceLayouts: {
        'p-atlas:w-atlas': {
          tabs: [
            { id: 'a-chat', title: 'Chat', mosaicTree: 'a', isSystemAgent: true, paneGroups: { a: { id: 'a', activeItemIndex: 0, items: [{ id: 'agent-chat', type: 'agent', section: 'chat', agentName: 'p-atlas' }] } } },
            { id: 'a-side', title: 'helper', mosaicTree: 'pg5', paneGroups: { pg5: { id: 'pg5', activeItemIndex: 0, items: [{ id: 'item-pg5', type: 'terminal', paneGroupId: 'pg5', commandHint: 'claude' }] } } },
            { id: 't-9', title: 'server', mosaicTree: 'g', paneGroups: { g: { id: 'g', activeItemIndex: 0, items: [{ id: 'item-g', type: 'terminal', paneGroupId: 'g' }] } } },
          ],
        },
      },
    })
    const projects = create(() => ({ projects: [{ id: 'p-atlas', path: '/work/atlas', name: 'atlas', desktopMode: 1, sessionsInThread: 1, workspaces: [ws('w-atlas')] }] }))
    h.room = { ...(h.room as object), projects }
    useSessionRosterStore.setState({
      byKey: { [rosterKey({ id: 'primary' }, 'p-atlas')]: { loaded: true, error: null, ended: [], sidecars: null, rows: [{ role: 'sidecar', agentName: 'tab-pg5', paneGroupId: 'pg5' } as never] } },
    })
    useDesktopModeStore.getState().receive('primary|p-atlas:w-atlas', { state: desktopStateFromWire({ v: 1, dockPinned: false, windows: { 'a-chat': r(0), 'a-side': r(0.3), 't-9': r(0.6) } }), revision: 3 })
    useDesktopOverviewStore.setState({ open: true })
    withCanvas(<DesktopOverviewControl />)
    await act(async () => {})
    const titles = Array.from(document.querySelectorAll('[data-overview-desktop="p-atlas:w-atlas"] [data-overview-window]')).map((w) => w.textContent)
    expect(titles).toEqual(['Chat', 'server'])
    useSessionRosterStore.setState({ byKey: {} })
  })
})

describe('desktop overview: the thumbnails', () => {
  it('guard: every thumbnail, empty or not, draws the strong border (visible on a white page)', async () => {
    const { readFileSync } = await import('fs')
    const { join } = await import('path')
    const css = readFileSync(join(__dirname, 'desktop-overview.css'), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '')
    const rules = Array.from(css.matchAll(/([^{}]+)\{([^}]*)\}/g), (m) => ({ sel: m[1].trim(), body: m[2] }))
    const thumb = rules.find((r) => r.sel === '[data-desktop-overview] [data-overview-thumb]')
    expect(thumb, 'a rule for every thumbnail').toBeTruthy()
    expect(thumb!.body).toMatch(/border:\s*1px solid var\(--color-border-strong\)/)
    // Nothing sets the resting edge back to the faint border for the empty ones.
    for (const r of rules) {
      if (!r.sel.includes('[data-overview-thumb]') || /:hover|aria-current|:focus/.test(r.sel)) continue
      expect(r.body, r.sel).not.toContain('var(--color-border)')
    }
  })
})
