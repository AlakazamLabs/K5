// @vitest-environment jsdom
//
// Desktop mode's Overview: the button and ⇧⌘O open it; every desktop shows as
// a thumbnail of its shared layout (the shown one marked); a click switches
// workspace and closes it; Esc closes it; the chord is clear of every other
// default.

import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { create } from 'zustand'
import { HOTKEYS, getDefaultKeybindings } from '@shared/hotkeys'

const h = vi.hoisted(() => ({ room: null as unknown, setActiveWorkspace: vi.fn() }))

vi.mock('@/stores/room', () => ({ primaryRoom: () => h.room }))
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

import { DesktopOverviewControl, isOverviewChord, useDesktopOverviewStore } from './DesktopOverview'
import { desktopKey, memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'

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
  const mem = memoryDesktopBackend()
  setDesktopBackend(mem)
  await mem.apply(desktopKey('primary', 'p-website:w-website'), [
    { op: 'place', id: 't-1', r: [0, 0, 0.5, 0.5] },
    { op: 'place', id: 't-2', r: [0.5, 0, 0.5, 0.5] },
  ])
  await mem.apply(desktopKey('primary', 'p-atlas:w-atlas'), [{ op: 'place', id: 't-9', r: [0.1, 0.1, 0.6, 0.6] }])
})

afterEach(() => cleanup())

const sheet = () => document.querySelector('[data-desktop-overview]')

describe('Overview', () => {
  it('guard: the button opens every desktop as a thumbnail of its layout, the shown one marked', async () => {
    const { getByLabelText } = render(<DesktopOverviewControl />)
    expect(sheet()).toBeNull()
    await act(async () => {
      fireEvent.click(getByLabelText('Overview'))
    })
    expect(sheet()).toBeTruthy()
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
    render(<DesktopOverviewControl />)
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
    render(<DesktopOverviewControl />)
    const chord = () => act(() => void fireEvent.keyDown(window, { key: 'O', code: 'KeyO', metaKey: true, shiftKey: true }))
    chord()
    expect(sheet()).toBeTruthy()
    chord()
    expect(sheet()).toBeNull()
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
