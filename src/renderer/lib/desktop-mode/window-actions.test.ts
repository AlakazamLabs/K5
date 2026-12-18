// Desktop mode window actions: opening places a window beside the focused
// one (never on top), on top here and focused through the tabs store; the
// dock's click takes the app's window highest in this client's stack;
// minimising passes focus to the next window up; closing closes the tab
// (in its own column) and forgets the window; nothing raises in the layout.

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'
import { useDesktopStackingStore } from '@/stores/desktop-stacking'
import { activate, closeWindow, columnOf, focusTab, minimiseWindow, setDesktopArea, showWindow, snapFocused } from './window-actions'
import { windowPx } from './geometry'
import type { DockApp } from './dock-model'
import type { Room } from '@/stores/room'

globalThis.localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {}, clear: () => {}, key: () => null, length: 0 } as Storage

const KEY = 'primary|p-website:w-1'

function fakeRoom() {
  const state = {
    tabs: [{ id: 'chat' }, { id: 't1' }],
    extraGroups: [{ tabs: [{ id: 'b1' }], activeTabId: 'b1' }],
    activeTabId: 'chat',
    activeGroupIndex: 0,
    setActiveGroup: vi.fn((i: number) => void (state.activeGroupIndex = i)),
    setActiveTab: vi.fn((id: string) => void (state.activeTabId = id)),
    setActiveTabInGroup: vi.fn(),
    removeTab: vi.fn(),
    removeTabFromGroup: vi.fn(),
  }
  return { room: { tabs: { getState: () => state } } as unknown as Room, state }
}

const win = (key = KEY) => useDesktopModeStore.getState().desktops[key]?.state.windows ?? {}

beforeEach(() => {
  setDesktopBackend(memoryDesktopBackend())
  useDesktopModeStore.setState({ desktops: {} })
  useDesktopStackingStore.setState({ stacks: {} })
  setDesktopArea(KEY, 1200, 800)
})

describe('window actions', () => {
  it('columns and focus go through the tabs store', () => {
    const { room, state } = fakeRoom()
    expect(columnOf(state as never, 'b1')).toBe(1)
    expect(columnOf(state as never, 'nope')).toBe(-1)
    focusTab(room, 'b1')
    expect(state.setActiveGroup).toHaveBeenCalledWith(1)
    expect(state.setActiveTabInGroup).toHaveBeenCalledWith(1, 'b1')
  })

  it('guard: opening places beside the focused window, on top, focused', () => {
    const { room, state } = fakeRoom()
    showWindow({ room, key: KEY }, 'chat')
    showWindow({ room, key: KEY }, 't1')
    const a = windowPx(win().chat, 1200, 800)
    const b = windowPx(win().t1, 1200, 800)
    expect([b.x, b.y]).not.toEqual([a.x, a.y])
    expect(useDesktopStackingStore.getState().get(KEY)).toEqual({ order: ['chat', 't1'], focused: 't1' })
    expect(state.setActiveTab).toHaveBeenLastCalledWith('t1')
    expect(JSON.stringify(useDesktopModeStore.getState().desktops[KEY].state)).not.toMatch(/"z"|raise/)
  })

  it('guard: minimising passes focus to the next window up', () => {
    const { room } = fakeRoom()
    showWindow({ room, key: KEY }, 'chat')
    showWindow({ room, key: KEY }, 't1')
    minimiseWindow({ room, key: KEY }, 't1')
    expect(win().t1.min).toBe(true)
    expect(useDesktopStackingStore.getState().get(KEY).focused).toBe('chat')
  })

  it('guard: the dock click takes the app window highest in this client\'s stack', () => {
    const { room } = fakeRoom()
    showWindow({ room, key: KEY }, 't1')
    showWindow({ room, key: KEY }, 'chat')
    useDesktopStackingStore.getState().raise(KEY, 't1')
    useDesktopStackingStore.getState().raise(KEY, 'chat')
    const app: DockApp = { kind: 'terminal', windows: [{ id: 't1', title: '', placed: true, minimised: false }, { id: 'tx', title: '', placed: false, minimised: false }], open: 1, minimised: 0, background: 1 }
    activate({ room, key: KEY }, app)
    expect(useDesktopStackingStore.getState().get(KEY).focused).toBe('t1')
    expect(win().tx).toBeUndefined()
  })

  it('guard: closing closes the tab in its own column and forgets the window', () => {
    const { room, state } = fakeRoom()
    showWindow({ room, key: KEY }, 'b1')
    closeWindow({ room, key: KEY }, 'b1')
    expect(state.removeTabFromGroup).toHaveBeenCalledWith(1, 'b1')
    expect(state.removeTab).not.toHaveBeenCalled()
    expect(win().b1).toBeUndefined()
  })

  it('guard: the snap keys act on the focused window; again puts it back; restore of a free window minimises', () => {
    const { room } = fakeRoom()
    showWindow({ room, key: KEY }, 't1')
    expect(snapFocused({ room, key: KEY }, 'l')).toBe(true)
    expect(win().t1.slot).toBe('l')
    snapFocused({ room, key: KEY }, 'l')
    expect(win().t1.slot).toBeUndefined()
    snapFocused({ room, key: KEY }, 'max')
    snapFocused({ room, key: KEY }, 'restore')
    expect(win().t1.slot).toBeUndefined()
    expect(win().t1.min).toBeUndefined()
    snapFocused({ room, key: KEY }, 'restore')
    expect(win().t1.min).toBe(true)
    expect(snapFocused({ room, key: KEY }, 'l')).toBe(false)
  })
})
