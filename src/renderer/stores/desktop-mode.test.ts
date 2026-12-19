// Desktop mode's client copy of the shared layout: an op patches the copy at
// once (optimistic, the daemon's rules), the backend's answer replaces it
// when newer, an older answer never wins, and a refused op is rolled back by
// the backend's same-revision answer. While an op is in flight, a load or an
// event at the copy's revision can't clobber it, and a failed op takes back
// only its own change.

import { beforeEach, describe, expect, it, vi } from 'vitest'

type Handlers = { onHello?: () => void; onDesktopChanged?: (ev: unknown) => void }
const sockets: Array<{ path: string; h: Handlers; closed: boolean }> = []
vi.mock('@/stores/session-events', () => ({
  subscribeToWorkspaceTabEvents: (_scope: unknown, path: string, h: Handlers) => {
    const s = { path, h, closed: false }
    sockets.push(s)
    return () => void (s.closed = true)
  },
}))
const hostChange = vi.hoisted(() => [] as Array<() => void>)
vi.mock('@/stores/connect-host', () => ({ onActiveHostChange: (fn: () => void) => (hostChange.push(fn), () => {}) }))
const cli = { get: vi.fn(), post: vi.fn() }
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: (...a: unknown[]) => cli.get(...a), daemonCliPost: (...a: unknown[]) => cli.post(...a) }))

import {
  attachDesktop,
  daemonDesktopBackend,
  DESKTOP_ATTACH_LOAD_FALLBACK_MS,
  desktopKey,
  dropWindowServerDesktops,
  desktopStateFromWire,
  memoryDesktopBackend,
  setDesktopBackend,
  useDesktopModeStore,
  type DesktopBackend,
} from './desktop-mode'
import { emptyDesktopState } from '@/lib/desktop-mode/types'
import type { ServerScope } from '@/kessel/server-scope'

const SCOPE = { id: 'primary', isPrimary: true } as ServerScope

const KEY = desktopKey('primary', 'p-website:w-1')

beforeEach(() => {
  useDesktopModeStore.setState({ desktops: {} })
  setDesktopBackend(memoryDesktopBackend())
})

describe('desktop-mode store', () => {
  it('keys by server and layout key', () => {
    expect(KEY).toBe('primary|p-website:w-1')
  })

  it('guard: apply patches the copy before the backend answers, then takes its revision', async () => {
    let release: () => void = () => {}
    const gate = new Promise<void>((r) => (release = r))
    const mem = memoryDesktopBackend()
    setDesktopBackend({ load: mem.load, apply: async (k, t, ops) => (await gate, mem.apply(k, t, ops)) })
    const done = useDesktopModeStore.getState().apply(KEY, [{ op: 'place', id: 'tab-1', r: [0, 0, 0.5, 0.5] }])
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['tab-1']).toBeTruthy()
    expect(useDesktopModeStore.getState().desktops[KEY].revision).toBe(0)
    release()
    await done
    expect(useDesktopModeStore.getState().desktops[KEY].revision).toBe(1)
  })

  it('guard: an older snapshot never replaces a newer one', async () => {
    await useDesktopModeStore.getState().apply(KEY, [{ op: 'pin', on: true }])
    useDesktopModeStore.getState().receive(KEY, { state: emptyDesktopState(), revision: 0 })
    expect(useDesktopModeStore.getState().desktops[KEY].state.dockPinned).toBe(true)
  })

  it('a refused op comes back at the same revision and rolls the copy back', async () => {
    const refusing: DesktopBackend = { load: async () => ({ state: emptyDesktopState(), revision: 3 }), apply: async () => ({ state: emptyDesktopState(), revision: 3 }) }
    setDesktopBackend(refusing)
    await useDesktopModeStore.getState().load(KEY)
    await useDesktopModeStore.getState().apply(KEY, [{ op: 'pin', on: true }])
    expect(useDesktopModeStore.getState().desktops[KEY]).toEqual({ state: emptyDesktopState(), revision: 3 })
  })

  it('the memory backend keeps each key apart and counts revisions', async () => {
    const mem = memoryDesktopBackend()
    expect((await mem.apply('a', null, [{ op: 'pin', on: true }])).revision).toBe(1)
    expect((await mem.apply('a', null, [{ op: 'pin', on: true }])).revision).toBe(1)
    expect((await mem.load('b', null)).revision).toBe(0)
  })
})

describe('desktop-mode store, daemon side (slice 2)', () => {
  it('guard: the daemon backend reads and writes the desktop routes', async () => {
    cli.get.mockResolvedValueOnce({ state: { v: 1, windows: {}, dockPinned: true }, revision: 4 })
    cli.post.mockResolvedValueOnce({ state: { v: 1, windows: {}, dockPinned: false }, revision: 5, changed: true })
    const t = { scope: SCOPE, projectId: 'p-website', workspaceId: 'w-1' }
    expect(await daemonDesktopBackend.load(KEY, t)).toEqual({ state: { v: 1, windows: {}, dockPinned: true }, revision: 4 })
    expect(cli.get).toHaveBeenCalledWith(SCOPE, 'workspace-layouts/desktop/load', { project_id: 'p-website', workspace_id: 'w-1' })
    await daemonDesktopBackend.apply(KEY, t, [{ op: 'pin', on: false }])
    expect(cli.post).toHaveBeenCalledWith(SCOPE, 'workspace-layouts/desktop/op', { projectId: 'p-website', workspaceId: 'w-1', ops: [{ op: 'pin', on: false }] })
  })

  it('guard: attach loads, listens on the project folder, takes newer events only, and detaches', async () => {
    sockets.length = 0
    const detach = attachDesktop(SCOPE, 'p-website', 'w-1', '/w/website')
    expect(sockets).toHaveLength(1)
    sockets[0].h.onHello?.()
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY]).toBeTruthy())
    expect(sockets[0].path).toBe('/w/website')
    const ev = (project: string, revision: number, pinned: boolean) => ({ kind: 'desktop_changed', workspacePath: '/w/website', project, workspace: 'w-1', revision, state: { v: 1, windows: {}, dockPinned: pinned } })
    sockets[0].h.onDesktopChanged?.(ev('p-website', 3, true))
    expect(useDesktopModeStore.getState().desktops[KEY]).toEqual({ state: { v: 1, windows: {}, dockPinned: true }, revision: 3 })
    sockets[0].h.onDesktopChanged?.(ev('p-website', 2, false))
    sockets[0].h.onDesktopChanged?.(ev('p-other', 9, false))
    expect(useDesktopModeStore.getState().desktops[KEY].revision).toBe(3)
    detach()
    expect(sockets[0].closed).toBe(true)
  })

  it('guard: a failed send puts the copy back', async () => {
    useDesktopModeStore.getState().receive(KEY, { state: emptyDesktopState(), revision: 2 })
    setDesktopBackend({ load: async () => ({ state: emptyDesktopState(), revision: 2 }), apply: async () => Promise.reject(new Error('older server')) })
    await expect(useDesktopModeStore.getState().apply(KEY, [{ op: 'pin', on: true }])).rejects.toThrow('older server')
    expect(useDesktopModeStore.getState().desktops[KEY]).toEqual({ state: emptyDesktopState(), revision: 2 })
  })

  it('a newer or malformed layout from the wire reads as empty', () => {
    expect(desktopStateFromWire({ v: 2, windows: { t: { r: [0, 0, 1, 1] } }, dockPinned: true })).toEqual(emptyDesktopState())
    expect(desktopStateFromWire(null)).toEqual(emptyDesktopState())
    expect(desktopStateFromWire({ v: 1, windows: null })).toEqual(emptyDesktopState())
    expect(desktopStateFromWire({ v: 1, windows: { t: { r: [0, 0, 1, 1] } } }).windows.t).toEqual({ r: [0, 0, 1, 1] })
  })
})

describe('desktop-mode store, host switch', () => {
  it('guard: a host switch drops the window server\'s layouts, so the new server\'s lower revisions are taken', () => {
    attachDesktop(SCOPE, 'p-website', 'w-1', '/w/website')()
    const store = useDesktopModeStore.getState()
    store.receive('primary|p-website:w-1', { state: { v: 1, windows: {}, dockPinned: true }, revision: 9 })
    store.receive('server-b|p-website:w-1', { state: { v: 1, windows: {}, dockPinned: true }, revision: 4 })
    expect(hostChange).toHaveLength(1)
    hostChange[0]()
    expect(Object.keys(useDesktopModeStore.getState().desktops)).toEqual(['server-b|p-website:w-1'])
    useDesktopModeStore.getState().receive('primary|p-website:w-1', { state: emptyDesktopState(), revision: 1 })
    expect(useDesktopModeStore.getState().desktops['primary|p-website:w-1'].revision).toBe(1)
  })

  it('a windows list that is an array reads as empty', () => {
    expect(desktopStateFromWire({ v: 1, windows: [], dockPinned: false })).toEqual(emptyDesktopState())
  })

  it('guard: a detach never removes a newer attach of the same workspace', async () => {
    sockets.length = 0
    const first = attachDesktop(SCOPE, 'p-website', 'w-1', '/w/website')
    const second = attachDesktop(SCOPE, 'p-website', 'w-1', '/w/website')
    first()
    cli.post.mockResolvedValueOnce({ state: { v: 1, windows: {}, dockPinned: true }, revision: 1 })
    setDesktopBackend(daemonDesktopBackend)
    await useDesktopModeStore.getState().apply(KEY, [{ op: 'pin', on: true }])
    expect(cli.post).toHaveBeenLastCalledWith(SCOPE, 'workspace-layouts/desktop/op', expect.objectContaining({ projectId: 'p-website' }))
    second()
  })
})

describe('desktop-mode store, ops in flight', () => {
  it('guard: two ops at one revision, the first refused: the second\'s change stays', async () => {
    const mem = memoryDesktopBackend()
    let failFirst: () => void = () => {}
    let sendSecond: () => void = () => {}
    const first = new Promise<void>((r) => (failFirst = r))
    const second = new Promise<void>((r) => (sendSecond = r))
    setDesktopBackend({
      load: mem.load,
      apply: async (k, t, ops) => {
        if (ops[0].op === 'pin') {
          await first
          throw new Error('refused')
        }
        await second
        return mem.apply(k, t, ops)
      },
    })
    useDesktopModeStore.getState().receive(KEY, { state: emptyDesktopState(), revision: 0 })
    const a = useDesktopModeStore.getState().apply(KEY, [{ op: 'pin', on: true }])
    const b = useDesktopModeStore.getState().apply(KEY, [{ op: 'place', id: 'tab-2', r: [0, 0, 0.5, 0.5] }])
    failFirst()
    await expect(a).rejects.toThrow('refused')
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['tab-2']).toBeTruthy()
    sendSecond()
    await b
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['tab-2']).toBeTruthy()
    expect(useDesktopModeStore.getState().desktops[KEY].state.dockPinned).toBe(false)
    expect(useDesktopModeStore.getState().desktops[KEY].revision).toBe(1)
  })

  it('guard: a load at the same revision while an op is in flight doesn\'t overwrite it', async () => {
    const mem = memoryDesktopBackend()
    let send: () => void = () => {}
    const gate = new Promise<void>((r) => (send = r))
    setDesktopBackend({ load: mem.load, apply: async (k, t, ops) => (await gate, mem.apply(k, t, ops)) })
    useDesktopModeStore.getState().receive(KEY, { state: emptyDesktopState(), revision: 0 })
    const done = useDesktopModeStore.getState().apply(KEY, [{ op: 'place', id: 'tab-1', r: [0, 0, 0.5, 0.5] }])
    await useDesktopModeStore.getState().load(KEY)
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['tab-1']).toBeTruthy()
    useDesktopModeStore.getState().receive(KEY, { state: emptyDesktopState(), revision: 0 })
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['tab-1']).toBeTruthy()
    send()
    await done
    expect(useDesktopModeStore.getState().desktops[KEY]).toMatchObject({ revision: 1 })
    expect(useDesktopModeStore.getState().desktops[KEY].state.windows['tab-1']).toBeTruthy()
  })
})

describe('desktop-mode store, cheap checks', () => {
  it('guard: a window whose rect is not four finite numbers is left out', () => {
    const s = desktopStateFromWire({
      v: 1,
      windows: { a: { r: [0, 0, 1, 1] }, b: { r: [0, 0, 1] }, c: { r: [0, Number.NaN, 1, 1] }, d: {}, e: null, f: { r: [0, '0', 1, 1] }, g: { r: [0, 0, Infinity, 1] } },
    })
    expect(Object.keys(s.windows)).toEqual(['a'])
  })

  it('guard: attaching loads once: on the socket\'s hello, not also right away', async () => {
    sockets.length = 0
    let loads = 0
    const mem = memoryDesktopBackend()
    setDesktopBackend({ load: async (k, t) => (loads++, mem.load(k, t)), apply: mem.apply })
    const detach = attachDesktop(SCOPE, 'p-website', 'w-1', '/w/website')
    sockets[0].h.onHello?.()
    await vi.waitFor(() => expect(useDesktopModeStore.getState().desktops[KEY]).toBeTruthy())
    expect(loads).toBe(1)
    // A reconnect loads again.
    sockets[0].h.onHello?.()
    await vi.waitFor(() => expect(loads).toBe(2))
    detach()
  })

  it('a socket that never says hello still gets the layout once', async () => {
    vi.useFakeTimers()
    try {
      sockets.length = 0
      let loads = 0
      const mem = memoryDesktopBackend()
      setDesktopBackend({ load: async (k, t) => (loads++, mem.load(k, t)), apply: mem.apply })
      const detach = attachDesktop(SCOPE, 'p-website', 'w-1', '/w/website')
      expect(loads).toBe(0)
      await vi.advanceTimersByTimeAsync(DESKTOP_ATTACH_LOAD_FALLBACK_MS)
      expect(loads).toBe(1)
      detach()
    } finally {
      vi.useRealTimers()
    }
  })

  it('guard: dropping the window server\'s layouts with none there changes nothing', () => {
    attachDesktop(SCOPE, 'p-website', 'w-1', '/w/website')()
    useDesktopModeStore.getState().receive('server-b|p-website:w-1', { state: emptyDesktopState(), revision: 4 })
    const before = useDesktopModeStore.getState().desktops
    dropWindowServerDesktops()
    expect(useDesktopModeStore.getState().desktops).toBe(before)
  })
})
