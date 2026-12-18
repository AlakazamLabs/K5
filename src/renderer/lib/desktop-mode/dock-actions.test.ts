// Desktop mode's dock actions: a click brings the right window up (the
// focused one, else the last open, else a minimised one, else one in the
// background), a new window gets a place, a minimised one comes back, focus
// goes through the tabs store's setters, and nothing ever raises.

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { desktopKey, memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'
import {
  defaultCascadeRect,
  defaultDockActions,
  desktopDockActions,
  focusedTabId,
  setDesktopDockActions,
  showWindowOps,
  windowToActivate,
} from './dock-actions'
import type { DockApp } from './dock-model'
import { emptyDesktopState, type DesktopState } from './types'
import type { Room } from '@/stores/room'

const KEY = desktopKey('primary', 'p-website:w-1')

function app(windows: DockApp['windows']): DockApp {
  return {
    kind: 'terminal',
    windows,
    open: windows.filter((w) => w.placed && !w.minimised).length,
    minimised: windows.filter((w) => w.minimised).length,
    background: windows.filter((w) => !w.placed).length,
  }
}
const w = (id: string, placed = true, minimised = false) => ({ id, title: id, placed, minimised })

function fakeRoom(extra: Array<{ tabs: Array<{ id: string }>; activeTabId: string | null }> = []) {
  const s = {
    tabs: [{ id: 't-1' }, { id: 't-2' }],
    activeTabId: 't-1',
    activeGroupIndex: 0,
    extraGroups: extra,
    setActiveTab: vi.fn(),
    setActiveGroup: vi.fn(),
    setActiveTabInGroup: vi.fn(),
  }
  return { room: { tabs: { getState: () => s } } as unknown as Room, s }
}

beforeEach(() => {
  useDesktopModeStore.setState({ desktops: {} })
  setDesktopBackend(memoryDesktopBackend())
  setDesktopDockActions(null)
})

describe('which window a click brings up', () => {
  it('the focused one when it is this app\'s, else the last open', () => {
    const a = app([w('t-1'), w('t-2'), w('t-3', true, true)])
    expect(windowToActivate(a, 't-1')).toBe('t-1')
    expect(windowToActivate(a, 'x')).toBe('t-2')
  })
  it('a minimised one when none is open, then one in the background', () => {
    expect(windowToActivate(app([w('t-1', false), w('t-2', true, true)]), null)).toBe('t-2')
    expect(windowToActivate(app([w('t-1', false)]), null)).toBe('t-1')
    expect(windowToActivate(app([]), null)).toBeNull()
  })
  it('the focused tab is the active tab of the active column', () => {
    expect(focusedTabId({ activeTabId: 'a', activeGroupIndex: 0, extraGroups: [] })).toBe('a')
    expect(focusedTabId({ activeTabId: 'a', activeGroupIndex: 1, extraGroups: [{ tabs: [], activeTabId: 'b' }] })).toBe('b')
  })
})

describe('the ops', () => {
  it('guard: a new window is placed, a minimised one comes back, a shown one needs nothing; never a raise', () => {
    const state: DesktopState = { ...emptyDesktopState(), windows: { a: { r: [0, 0, 0.5, 0.5] }, b: { r: [0, 0, 0.5, 0.5], min: true } } }
    expect(showWindowOps(state, 'new')).toEqual([{ op: 'place', id: 'new', r: defaultCascadeRect(state) }])
    expect(showWindowOps(state, 'b')).toEqual([{ op: 'min', id: 'b', on: false }])
    expect(showWindowOps(state, 'a')).toEqual([])
    // A name on Object's prototype is not a window.
    expect(showWindowOps(state, 'toString')[0]?.op).toBe('place')
  })

  it('cascade spots step, so two new windows never land on each other', () => {
    const one = defaultCascadeRect(emptyDesktopState())
    const two = defaultCascadeRect({ ...emptyDesktopState(), windows: { a: { r: one } } })
    expect(two[0]).toBeGreaterThan(one[0])
    expect(two[1]).toBeGreaterThan(one[1])
  })
})

describe('the default actions', () => {
  it('guard: showing a background tab places it and focuses it through the tabs store', async () => {
    const { room, s } = fakeRoom()
    defaultDockActions.showWindow({ room, key: KEY }, 't-2')
    await Promise.resolve()
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['t-2']).toBeTruthy()
    expect(s.setActiveTab).toHaveBeenCalledWith('t-2')
  })

  it('a tab in a split column focuses that column', () => {
    const { room, s } = fakeRoom([{ tabs: [{ id: 't-9' }], activeTabId: 't-9' }])
    defaultDockActions.showWindow({ room, key: KEY }, 't-9')
    expect(s.setActiveGroup).toHaveBeenCalledWith(1)
    expect(s.setActiveTabInGroup).toHaveBeenCalledWith(1, 't-9')
  })

  it('a drawer app opens as a window and focuses no tab', () => {
    const { room, s } = fakeRoom()
    defaultDockActions.showWindow({ room, key: KEY }, 'app:files')
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['app:files']).toBeTruthy()
    expect(s.setActiveTab).not.toHaveBeenCalled()
  })

  it('minimise all minimises only the open windows', async () => {
    const { room } = fakeRoom()
    await useDesktopModeStore.getState().apply(KEY, [{ op: 'place', id: 't-1', r: [0, 0, 0.5, 0.5] }, { op: 'place', id: 't-2', r: [0, 0, 0.5, 0.5] }])
    defaultDockActions.minimiseAll({ room, key: KEY }, app([w('t-1'), w('t-2'), w('t-3', false)]))
    const win = useDesktopModeStore.getState().desktops[KEY].state.windows
    expect(win['t-1'].min).toBe(true)
    expect(win['t-2'].min).toBe(true)
    expect(win['t-3']).toBeUndefined()
  })

  it('the windows slice can swap in its own actions, and activate goes through them', () => {
    const own = { activate: vi.fn(), showWindow: vi.fn(), minimiseAll: vi.fn() }
    setDesktopDockActions(own)
    expect(desktopDockActions()).toBe(own)
    setDesktopDockActions({ ...defaultDockActions, showWindow: own.showWindow })
    const { room } = fakeRoom()
    desktopDockActions().activate({ room, key: KEY }, app([w('t-1')]))
    expect(own.showWindow).toHaveBeenCalledWith({ room, key: KEY }, 't-1')
  })
})
