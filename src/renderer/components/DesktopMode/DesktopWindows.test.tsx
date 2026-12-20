// @vitest-environment jsdom
// Desktop mode windows, fail loud:
//   - the person's active tab gets a place and is the window in front;
//     a tab with no entry waits in the background (not drawn);
//   - moving, raising, minimising and filling never remount a window's body;
//   - only the window in front is "front" (a terminal marks viewed and takes
//     the keyboard only there); a window wholly behind another isn't visible;
//   - every column's tabs are windows, each with its column's index;
//   - the snap keys and the drawer hooks act only while the desktop is really
//     on screen (not inert, a room page, no Settings, no dialog);
//   - a drag lands where the layout draws it; hiding and showing the room
//     sends nothing and changes nothing.

import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render } from '@testing-library/react'
import { useContext, useEffect } from 'react'
import { createStore, useStore } from 'zustand'

const mounts = new Map<string, number>()
vi.mock('@/components/PaneLayout/PaneLayout', async () => {
  const ctx = await import('@/contexts/TabVisibilityContext')
  return {
    PaneLayout: ({ tabId }: { tabId: string }) => {
      const visible = useContext(ctx.TabVisibilityContext)
      const front = useContext(ctx.FrontWindowContext)
      const gl = useContext(ctx.DesktopGlSlotContext)
      const overlapped = useContext(ctx.DesktopWindowOverlappedContext)
      useEffect(() => void mounts.set(tabId, (mounts.get(tabId) ?? 0) + 1), [tabId])
      return <div data-body={tabId} data-visible={String(visible)} data-front={String(front)} data-gl={String(gl)} data-overlapped={String(overlapped)} />
    },
  }
})
vi.mock('@/components/Terminal/backgroundTabs', () => ({ useBackgroundTabLoad: () => () => true }))
vi.mock('@/stores/settings', () => ({ useSettingsStore: { getState: () => ({ keybindings: {} }) } }))
vi.mock('@/stores/panels', () => {
  let hooks: unknown = null
  return { setDesktopDrawers: (h: unknown) => void (hooks = h), desktopDrawerHooks: () => hooks }
})
vi.mock('@/components/FileTree/FileTree', () => ({ default: ({ rootPath }: { rootPath: string }) => <div data-app-body="files" data-root={rootPath} /> }))
vi.mock('@/components/AgentPanel/AgentPanel', () => ({ default: () => <div data-app-body="agent" /> }))
vi.mock('@/components/ChatHistory/ChatHistory', () => ({ default: () => <div data-app-body="history" /> }))
vi.mock('@/components/WorkspacePanel/WorkspacePanel', () => ({ default: () => <div data-app-body="workspace" /> }))
vi.mock('@/lib/desktop-chrome', async (orig) => ({ ...(await orig<typeof import('@/lib/desktop-chrome')>()), isMacPlatform: () => true }))

interface FakeTabs {
  tabs: Array<{ id: string; title: string }>
  extraGroups: Array<{ tabs: Array<{ id: string; title: string }>; activeTabId: string | null }>
  activeTabId: string | null
  activeGroupIndex: number
  activeWorkspaceKey: string
  setActiveTab: (id: string) => void
  setActiveGroup: (i: number) => void
  setActiveTabInGroup: (g: number, id: string) => void
  removeTab: (id: string) => void
  removeTabFromGroup: (g: number, id: string) => void
}
const tabsStore = createStore<FakeTabs>((set) => ({
  tabs: [],
  extraGroups: [],
  activeTabId: null,
  activeGroupIndex: 0,
  activeWorkspaceKey: 'p-website:w-1',
  setActiveTab: (id) => set({ activeTabId: id }),
  setActiveGroup: (i) => set({ activeGroupIndex: i }),
  setActiveTabInGroup: (g, id) => set((s) => ({ extraGroups: s.extraGroups.map((x, i) => (i === g - 1 ? { ...x, activeTabId: id } : x)) })),
  removeTab: () => {},
  removeTabFromGroup: () => {},
}))
const room = { key: 'room-website', scope: { id: 'primary' }, tabs: tabsStore }
vi.mock('@/components/Room/RoomContext', () => ({
  useRoom: () => room,
  useRoomTabs: <T,>(sel: (s: FakeTabs) => T) => useStore(tabsStore, sel),
}))

import { DesktopWindows } from './DesktopWindows'
import { usePageViewStore } from '@/stores/page-view'
import { memoryDesktopBackend, setDesktopBackend, useDesktopModeStore } from '@/stores/desktop-mode'
import { useDesktopStackingStore } from '@/stores/desktop-stacking'
import { emptyDesktopState } from '@/lib/desktop-mode/types'
import { focusWindow, minimiseWindow, toggleFill } from '@/lib/desktop-mode/window-actions'
import { desktopDrawerHooks } from '@/stores/panels'
import { DesktopNarrowContext } from './DesktopNarrowFrame'
import { defaultDockActions, desktopDockActions } from '@/lib/desktop-mode/dock-actions'
import type { DesktopOp } from '@/lib/desktop-mode/types'

const KEY = 'primary|p-website:w-1'
const ctx = { room: room as never, key: KEY }

/** The work area's size as the layer measures it, and its observers. */
const size = { w: 1200, h: 800 }
const observers = new Set<() => void>()
const remeasure = (): void => act(() => observers.forEach((fn) => fn()))

beforeAll(() => {
  globalThis.ResizeObserver = class {
    fn: () => void
    constructor(fn: () => void) {
      this.fn = fn
    }
    observe(): void {
      observers.add(this.fn)
    }
    disconnect(): void {
      observers.delete(this.fn)
    }
  } as unknown as typeof ResizeObserver
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => size.w })
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', { configurable: true, get: () => size.h })
  globalThis.localStorage = { getItem: () => null, setItem: () => {}, removeItem: () => {}, clear: () => {}, key: () => null, length: 0 } as Storage
  // jsdom has no pointer capture.
  HTMLElement.prototype.setPointerCapture = () => {}
  HTMLElement.prototype.releasePointerCapture = () => {}
})

beforeEach(() => {
  mounts.clear()
  size.w = 1200
  size.h = 800
  usePageViewStore.setState({ page: 'agents' })
  setDesktopBackend(memoryDesktopBackend())
  useDesktopModeStore.setState({ desktops: { [KEY]: { state: emptyDesktopState(), revision: 0 } } })
  useDesktopStackingStore.setState({ stacks: {} })
  tabsStore.setState({
    tabs: [{ id: 'chat', title: 'Chat' }, { id: 't1', title: 'Shell' }, { id: 'sidecar', title: 'reviewer' }],
    extraGroups: [{ tabs: [{ id: 'b1', title: 'Browser' }], activeTabId: 'b1' }],
    activeTabId: 'chat',
    activeGroupIndex: 0,
  })
})

afterEach(() => cleanup())

const frame = (c: HTMLElement, id: string): HTMLElement => c.querySelector(`[data-desktop-window="${id}"]`) as HTMLElement
const body = (c: HTMLElement, id: string): HTMLElement => c.querySelector(`[data-body="${id}"]`) as HTMLElement
/** The snap-left key; true when something took it (default prevented). */
const snapKey = (): boolean => {
  const ev = new KeyboardEvent('keydown', { key: 'ArrowLeft', code: 'ArrowLeft', ctrlKey: true, metaKey: true, bubbles: true, cancelable: true })
  act(() => void window.dispatchEvent(ev))
  return ev.defaultPrevented
}
const pointer = (el: Element, type: string, x: number, y: number): void =>
  act(() => void el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, clientY: y, button: 0 })))

describe('DesktopWindows', () => {
  it('guard: the active tab gets a place and is in front; tabs with no entry wait in the background', async () => {
    const { container } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    expect(frame(container, 'chat').style.display).toBe('')
    expect(frame(container, 'chat').hasAttribute('data-front')).toBe(true)
    expect(body(container, 'chat').dataset.front).toBe('true')
    for (const id of ['t1', 'sidecar', 'b1']) expect(frame(container, id).style.display).toBe('none')
    expect(frame(container, 'b1').querySelector('[data-desktop-window-body]')?.getAttribute('data-tab-group-index')).toBe('1')
    // Never on the frame: Glass gives every column `position: relative`, which would pull a window off its place.
    expect(frame(container, 'b1').hasAttribute('data-tab-group-index')).toBe(false)
    expect(frame(container, 'chat').className).toContain('absolute')
  })

  it('guard: moving, raising, minimising and filling never remount a body', async () => {
    const { container } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    act(() => tabsStore.getState().setActiveTab('t1'))
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.t1).toBeTruthy())
    await act(async () => {
      await useDesktopModeStore.getState().apply(KEY, [{ op: 'move', id: 'chat', r: [0.5, 0.5, 0.4, 0.4] }])
      focusWindow(ctx, 'chat')
      toggleFill(ctx, 't1')
      minimiseWindow(ctx, 'chat')
    })
    expect(frame(container, 'chat').style.display).toBe('none')
    expect(frame(container, 't1').hasAttribute('data-filled')).toBe(true)
    for (const id of ['chat', 't1', 'sidecar', 'b1']) expect(mounts.get(id)).toBe(1)
  })

  it('guard: only the focused window is front; a window wholly behind another is not visible', async () => {
    const { container } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await act(async () => {
      await useDesktopModeStore.getState().apply(KEY, [
        { op: 'place', id: 'chat', r: [0.1, 0.1, 0.3, 0.3] },
        { op: 'place', id: 't1', r: [0, 0, 0.8, 0.8] },
      ])
      focusWindow(ctx, 'chat')
      focusWindow(ctx, 't1')
    })
    expect(body(container, 't1').dataset.front).toBe('true')
    expect(body(container, 'chat').dataset.front).toBe('false')
    expect(body(container, 'chat').dataset.visible).toBe('false')
    expect(Number(frame(container, 't1').style.zIndex)).toBeGreaterThan(Number(frame(container, 'chat').style.zIndex))
  })

  it('guard: a double-click on the title fills the desktop and back; the snap keys move the focused window', async () => {
    const { container } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    const title = frame(container, 'chat').querySelector('[data-desktop-titlebar]') as HTMLElement
    await act(async () => void fireEvent.doubleClick(title))
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.slot).toBe('max')
    await act(async () => void fireEvent.doubleClick(title))
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.slot).toBeUndefined()
    await act(async () => void fireEvent.keyDown(window, { key: 'ArrowRight', code: 'ArrowRight', ctrlKey: true, metaKey: true }))
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.slot).toBe('r')
    expect(mounts.get('chat')).toBe(1)
  })

  it('guard: the snap keys do nothing while the room is hidden', async () => {
    render(
      <div aria-hidden="true">
        <DesktopWindows desktopKey={KEY} rootPath="/w/website" />
      </div>,
    )
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    await act(async () => void fireEvent.keyDown(window, { key: 'ArrowLeft', code: 'ArrowLeft', ctrlKey: true, metaKey: true }))
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.slot).toBeUndefined()
  })

  it('guard: a drawer opens as its dock app window, with its own body; again (in front) minimises it', async () => {
    const { container, unmount } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await vi.waitFor(() => expect(desktopDrawerHooks()).toBeTruthy())
    await act(async () => void desktopDrawerHooks()!.open('files'))
    const files = frame(container, 'app:files')
    expect(files.style.display).toBe('')
    expect(files.hasAttribute('data-front')).toBe(true)
    expect(files.querySelector('[data-desktop-title]')?.textContent).toBe('Files')
    expect(files.querySelector('[data-app-body="files"]')?.getAttribute('data-root')).toBe('/w/website')
    await act(async () => void desktopDrawerHooks()!.toggle('files'))
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['app:files'].min).toBe(true)
    unmount()
    expect(desktopDrawerHooks()).toBeNull()
  })

  it('guard: while the room is hidden the drawers keep the call', async () => {
    render(
      <div aria-hidden="true">
        <DesktopWindows desktopKey={KEY} rootPath="/w/website" />
      </div>,
    )
    await vi.waitFor(() => expect(desktopDrawerHooks()).toBeTruthy())
    expect(desktopDrawerHooks()!.open('agent')).toBe(false)
  })

  it('guard: a window with another over part of it is overlapped (its pages show a still); the top one is not', async () => {
    const { container } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await act(async () => {
      await useDesktopModeStore.getState().apply(KEY, [
        { op: 'place', id: 'chat', r: [0, 0, 0.5, 0.5] },
        { op: 'place', id: 't1', r: [0.4, 0.4, 0.5, 0.5] },
        { op: 'place', id: 'sidecar', r: [0.75, 0, 0.2, 0.2] },
      ])
      focusWindow(ctx, 'chat')
      focusWindow(ctx, 'sidecar')
      focusWindow(ctx, 't1')
    })
    expect(body(container, 'chat').dataset.overlapped).toBe('true')
    expect(body(container, 't1').dataset.overlapped).toBe('false')
    expect(body(container, 'sidecar').dataset.overlapped).toBe('false')
  })

  it('guard: only the topmost visible windows hold a GPU surface', async () => {
    const many = Array.from({ length: 11 }, (_, i) => ({ id: `w${i}`, title: `w${i}` }))
    tabsStore.setState({ tabs: many, extraGroups: [], activeTabId: 'w0', activeGroupIndex: 0 })
    const { container } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await act(async () => {
      await useDesktopModeStore.getState().apply(KEY, many.map((t, i) => ({ op: 'place' as const, id: t.id, r: [(i % 4) * 0.25, Math.floor(i / 4) * 0.33, 0.24, 0.32] as const })))
      for (const t of many) focusWindow(ctx, t.id)
    })
    const gl = many.filter((t) => body(container, t.id).dataset.gl === 'true').map((t) => t.id)
    expect(gl).toEqual(['w3', 'w4', 'w5', 'w6', 'w7', 'w8', 'w9', 'w10'])
  })

  it('guard: a window that cannot be seen is inert (no Tab, no focus) and gets it back when shown, without a remount', async () => {
    const { container } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await act(async () => {
      await useDesktopModeStore.getState().apply(KEY, [
        { op: 'place', id: 'chat', r: [0.1, 0.1, 0.3, 0.3] },
        { op: 'place', id: 't1', r: [0, 0, 0.8, 0.8] },
        { op: 'place', id: 'b1', r: [0.85, 0.85, 0.1, 0.1] },
      ])
      focusWindow(ctx, 'chat')
      focusWindow(ctx, 'b1')
      focusWindow(ctx, 't1')
    })
    const inert = (id: string): boolean => frame(container, id).hasAttribute('inert')
    expect(inert('t1')).toBe(false) // in front
    expect(inert('b1')).toBe(false) // visible, beside it
    expect(inert('chat')).toBe(true) // wholly behind t1
    expect(inert('sidecar')).toBe(true) // waiting in the background
    expect(frame(container, 'chat').getAttribute('aria-hidden')).toBe('true')
    // Minimised: inert; brought back: not; the same element and body throughout.
    const before = frame(container, 'b1')
    await act(async () => void minimiseWindow(ctx, 'b1'))
    expect(inert('b1')).toBe(true)
    await act(async () => void focusWindow(ctx, 'b1'))
    await act(async () => void (await useDesktopModeStore.getState().apply(KEY, [{ op: 'min', id: 'b1', on: false }])))
    expect(inert('b1')).toBe(false)
    expect(frame(container, 'b1')).toBe(before)
    for (const id of ['chat', 't1', 'b1', 'sidecar']) expect(mounts.get(id)).toBe(1)
  })

  it('guard: under an inert wrapper (a page over the room) the snap key does nothing, is not swallowed, and the drawers keep the call', async () => {
    const { container } = render(
      <div data-wrap="">
        <DesktopWindows desktopKey={KEY} rootPath="/w/website" />
      </div>,
    )
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    ;(container.querySelector('[data-wrap]') as HTMLElement).setAttribute('inert', '')
    expect(snapKey()).toBe(false)
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.slot).toBeUndefined()
    expect(desktopDrawerHooks()!.open('agent')).toBe(false)
    expect(desktopDrawerHooks()!.toggle('agent')).toBe(false)
  })

  it('guard: on a page that is not the room the snap key does nothing, is not swallowed, and the drawers keep the call', async () => {
    render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    act(() => usePageViewStore.setState({ page: 'projects' }))
    expect(snapKey()).toBe(false)
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.slot).toBeUndefined()
    expect(desktopDrawerHooks()!.open('agent')).toBe(false)
  })

  it('guard: with a dialog open the snap key does nothing, is not swallowed, and the drawers keep the call', async () => {
    render(
      <>
        <DesktopWindows desktopKey={KEY} rootPath="/w/website" />
        <div role="dialog" aria-modal="true" />
      </>,
    )
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    expect(snapKey()).toBe(false)
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.slot).toBeUndefined()
    expect(desktopDrawerHooks()!.open('agent')).toBe(false)
  })

  it('guard: a drag past the left edge lands where the layout draws the window', async () => {
    const { container } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await act(async () => {
      await useDesktopModeStore.getState().apply(KEY, [{ op: 'place', id: 'chat', r: [0, 0.1, 0.4, 0.4] }])
      focusWindow(ctx, 'chat')
    })
    const win = frame(container, 'chat')
    expect(win.style.left).toBe('0px')
    const bar = win.querySelector('[data-desktop-titlebar]') as HTMLElement
    // Held far along the title, so the pointer never reaches a snap zone.
    pointer(bar, 'pointerdown', 400, 100)
    pointer(bar, 'pointermove', 200, 100)
    await act(async () => void pointer(bar, 'pointerup', 200, 100))
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.r[0]).toBe(0)
    expect(win.style.left).toBe('0px')
  })

  it('guard: hiding the room (a 0x0 area) and showing it again sends nothing and keeps a minimised window minimised', async () => {
    const sent: unknown[] = []
    const mem = memoryDesktopBackend()
    setDesktopBackend({ load: mem.load, apply: async (k, t, ops) => (sent.push(ops), mem.apply(k, t, ops)) })
    render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    await act(async () => void minimiseWindow(ctx, 'chat'))
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.min).toBe(true)
    sent.length = 0
    size.w = 0
    size.h = 0
    remeasure()
    size.w = 1200
    size.h = 800
    remeasure()
    await act(async () => {})
    expect(sent).toEqual([])
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.min).toBe(true)
  })

  it('guard: an area with no height draws no window and places none', async () => {
    const sent: unknown[] = []
    const mem = memoryDesktopBackend()
    setDesktopBackend({ load: mem.load, apply: async (k, t, ops) => (sent.push(ops), mem.apply(k, t, ops)) })
    useDesktopModeStore.setState({ desktops: { [KEY]: { state: { ...emptyDesktopState(), windows: { chat: { r: [0, 0, 0.5, 0.5], slot: 'tl' } } }, revision: 0 } } })
    size.h = 0
    const { container } = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    await act(async () => {})
    expect(sent).toEqual([])
    expect(frame(container, 'chat').style.display).toBe('none')
  })
})

describe('DesktopWindows, narrow (the windows as tabs)', () => {
  const narrow = (onCount?: (n: number) => void) =>
    render(
      <DesktopNarrowContext.Provider value>
        <DesktopWindows desktopKey={KEY} rootPath="/w/website" onCount={onCount} />
      </DesktopNarrowContext.Provider>,
    )
  /** A snap, fill or restore key; true when something took it. */
  const deskKey = (code: 'ArrowLeft' | 'ArrowRight' | 'ArrowUp' | 'ArrowDown'): boolean => {
    const ev = new KeyboardEvent('keydown', { key: code, code, ctrlKey: true, metaKey: true, bubbles: true, cancelable: true })
    act(() => void window.dispatchEvent(ev))
    return ev.defaultPrevented
  }

  it('guard: narrow: a title double-click, the fill button (not drawn) and every snap, fill or restore key send no geometry op', async () => {
    const sent: DesktopOp[] = []
    const mem = memoryDesktopBackend()
    setDesktopBackend({ load: mem.load, apply: async (k, t, ops) => (sent.push(...ops), mem.apply(k, t, ops)) })
    const { container } = narrow()
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    await act(async () => {})
    sent.length = 0
    const win = frame(container, 'chat')
    expect(win.style.display).toBe('')
    expect(win.querySelector('[data-desktop-control="fill"]')).toBeNull()
    await act(async () => void fireEvent.doubleClick(win.querySelector('[data-desktop-titlebar]')!))
    for (const code of ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'] as const) expect(deskKey(code), code).toBe(false)
    await act(async () => {})
    expect(sent.filter((o) => o.op === 'place' || o.op === 'move' || o.op === 'slot')).toEqual([])
    expect(sent).toEqual([])
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.slot).toBeUndefined()
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat.min).toBeFalsy()
  })

  it('guard: narrow: when the focused window is minimised elsewhere, the top open window shows, not an empty desktop', async () => {
    const counts: number[] = []
    const { container } = narrow((n) => void counts.push(n))
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY].state.windows.chat).toBeTruthy())
    await act(async () => {
      await useDesktopModeStore.getState().apply(KEY, [{ op: 'place', id: 't1', r: [0, 0, 0.5, 0.5] }])
      focusWindow(ctx, 't1')
      focusWindow(ctx, 'chat')
    })
    expect(frame(container, 'chat').style.display).toBe('')
    // Another client minimises the focused window (no focus handed on here).
    await act(async () => void (await useDesktopModeStore.getState().apply(KEY, [{ op: 'min', id: 'chat', on: true }])))
    expect(frame(container, 'chat').style.display).toBe('none')
    expect(frame(container, 't1').style.display).toBe('')
    expect(counts.at(-1)).toBe(1)
  })
})

describe('DesktopWindows, the dock\'s actions', () => {
  it('guard: of two window layers, the first going away leaves the dock with the other\'s actions', () => {
    const first = render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    render(<DesktopWindows desktopKey={KEY} rootPath="/w/website" />)
    expect(desktopDockActions()).not.toBe(defaultDockActions)
    first.unmount()
    expect(desktopDockActions()).not.toBe(defaultDockActions)
  })
})
