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

const h = vi.hoisted(() => ({ room: null as unknown, setActiveWorkspace: vi.fn() }))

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
vi.mock('@/stores/settings', () => {
  const state = { keybindings: {} }
  return { useSettingsStore: Object.assign((sel: (s: typeof state) => unknown) => sel(state), { getState: () => state }) }
})
vi.mock('@/stores/projects', () => {
  const ws = (id: string) => ({ id, name: 'main', branch: null })
  const state = {
    projects: [
      { id: 'p-website', name: 'website', desktopMode: 1, workspaces: [ws('w-website')] },
      { id: 'p-docs', name: 'docs', desktopMode: 0, workspaces: [ws('w-docs')] },
      { id: 'p-atlas', name: 'atlas', desktopMode: 1, workspaces: [ws('w-atlas')] },
    ],
    setActiveWorkspace: (...a: unknown[]) => h.setActiveWorkspace(...a),
  }
  return { useProjectsStore: Object.assign((sel: (s: typeof state) => unknown) => sel(state), { getState: () => state }) }
})
vi.mock('@/lib/desktop-chrome', async () => {
  const actual = await vi.importActual<typeof import('@/lib/desktop-chrome')>('@/lib/desktop-chrome')
  return { ...actual, isMacPlatform: () => true }
})

import { DesktopOverviewControl, isOverviewChord, overviewGrid, useDesktopOverviewStore } from './DesktopOverview'
import { memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'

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
  useDesktopOverviewStore.setState({ open: false })
  useDesktopModeStore.setState({ desktops: {} })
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
