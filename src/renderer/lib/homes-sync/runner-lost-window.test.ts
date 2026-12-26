// @vitest-environment jsdom
//
// A list that is lost and found again while the app goes on: during a request,
// from another window, and with storage full. Everybody's groups and projects
// stay, and sync goes on without a restart.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import type { HomesSyncRunner as Runner, HomesSyncStatus } from './runner'
import { FakeHomeServer } from './fake-server'
import { pruneKeepFrom } from '@/lib/home-avatars'

// The stores are loaded again for every start of the app: slow on a busy machine.
vi.setConfig({ testTimeout: 60_000, hookTimeout: 60_000 })
const SOON = { timeout: 20_000 }

const HOMES = 'k2.homes.v1'
const PROJECTS = 'k2.homeProjects.v1'
const SYNC = 'k2.homes.sync.v1'
let clock = 1_760_000_000_000
let server: FakeHomeServer
let runner: Runner | null = null
let status: HomesSyncStatus | null = null
/** Set: the next pull waits for it. */
let hold: Promise<void> | null = null
let pulling = 0
/** The position each pull asked from (null: the whole list). */
let asked: Array<number | null> = []
let registered = 0
let onRegister = (): void => {}
let homes: typeof import('@/stores/homes')
let projects: typeof import('@/stores/home-projects')

/** Start the app (again): new stores, everything read from storage. */
async function open(): Promise<void> {
  runner?.stop()
  vi.resetModules()
  homes = await import('@/stores/homes')
  projects = await import('@/stores/home-projects')
  const { HomesSyncRunner } = await import('./runner')
  const p = projects.useHomeProjectsStore
  runner = new HomesSyncRunner({
    store: homes.useHomesStore,
    projects: {
      get: () => p.getState().projects,
      ok: () => p.getState().storageOk,
      applySynced: (l) => p.getState().applySynced(l),
      flush: () => p.getState().flush(),
      subscribe: (fn) => p.subscribe((s, prev) => { if (s.projects !== prev.projects) fn() }),
    },
    transport: {
      ...server.transport(),
      register: async (...a) => {
        registered++
        onRegister()
        return server.register(...a)
      },
      pull: async (id, since) => {
        pulling++
        asked.push(since)
        const answer = server.pull(id, since)
        await hold
        return answer
      },
    },
    kv: localStorage,
    addresses: { toWire: (a) => a, fromWire: (a) => a },
    noteServerId: () => {},
    now: () => ++clock,
    newDeviceId: () => 'mac',
    device: { name: 'mac', platform: 'macos' },
    onStatus: (s) => { status = s },
    debounceMs: 0,
  })
  runner.start()
  await runner.syncNow()
}
const groups = (): Array<string | null> => server.view().map((h) => h.name)

beforeEach(async () => {
  localStorage.clear()
  hold = null
  onRegister = () => {}
  server = new FakeHomeServer()
  server.kinds = ['home', 'row', 'person', 'channel', 'project']
  await open()
  const s = homes.useHomesStore.getState()
  s.renameHome(s.homes[0].id, 'Bakery')
  s.createHome('Garden')
  projects.useHomeProjectsStore.getState().add([{ address: 'g1::studio.k2.dev', label: 'Site' }])
  await runner?.syncNow()
  expect(groups()).toEqual(['Bakery', 'Garden'])
  expect(server.projectView()).toEqual(['g1::studio.k2.dev'])
})
afterEach(() => {
  runner?.stop()
  vi.restoreAllMocks()
})

const G1 = 'g1::studio.k2.dev'
const G2 = 'g2::studio.k2.dev'
const here = (): string[] => projects.useHomeProjectsStore.getState().projects.map((p) => p.address).sort()
const addG2 = (): void => void projects.useHomeProjectsStore.getState().add([{ address: G2, label: 'Two' }])
const names = (): string[] => homes.useHomesStore.getState().homes.map((h) => h.name)
/** What another window did to `key`: storage has it, this window hears it. */
const fromOtherWindow = (key: string | null, value: string | null): void => {
  if (key === null) localStorage.clear()
  else if (value === null) localStorage.removeItem(key)
  else localStorage.setItem(key, value)
  window.dispatchEvent(new StorageEvent('storage', { key, newValue: value, storageArea: localStorage }))
}
/** Storage is full for these keys until the returned function is called. */
const fill = (...keys: string[]): (() => void) => {
  const real = Storage.prototype.setItem
  const spy = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(function (this: Storage, k: string, v: string) {
    if (keys.includes(k)) throw new Error('QuotaExceededError')
    real.call(this, k, v)
  })
  return () => spy.mockRestore()
}
/** Storage is full for everything until the returned function is called. */
const fillAll = (): (() => void) => {
  const spy = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
    throw new Error('QuotaExceededError')
  })
  return () => spy.mockRestore()
}
/** Everything this computer told the server to delete. */
const deletes = (): (() => string[]) => {
  const spy = vi.spyOn(server, 'push')
  return () => spy.mock.calls.flatMap(([, items]) => items.filter((i) => i.deleted).map((i) => (i.kind === 'home' ? i.id : i.address)))
}

describe('room comes back without a restart', () => {
  it('a project added over an unreadable list while everything was full: both are there, nothing is deleted', async () => {
    localStorage.setItem(PROJECTS, '{"version":9}')
    await open()
    const deleted = deletes()
    const room = fillAll()
    addG2()
    await runner?.syncNow()
    expect(status).toMatchObject({ phase: 'error' })
    room()
    asked = []
    await runner?.syncNow()
    expect(deleted()).toEqual([])
    expect(here()).toEqual([G1, G2])
    expect([...server.projectView()].sort()).toEqual([G1, G2])
    // It joins at once: the whole list is the first thing it asks for.
    expect(asked[0]).toBeNull()
    expect(asked.length).toBeLessThanOrEqual(3)
    expect(status).toMatchObject({ phase: 'synced' })
    await open()
    expect(here()).toEqual([G1, G2])
    expect([...server.projectView()].sort()).toEqual([G1, G2])
  })

  it('the same while an answer is on its way', async () => {
    localStorage.setItem(PROJECTS, '{"version":9}')
    await open()
    const deleted = deletes()
    let go = (): void => {}
    hold = new Promise((r) => (go = r))
    pulling = 0
    const round = runner?.syncNow()
    await vi.waitFor(() => expect(pulling).toBe(1), SOON)
    const room = fillAll()
    addG2()
    room()
    hold = null
    go()
    await round
    await runner?.syncNow()
    expect(deleted()).toEqual([])
    expect(here()).toEqual([G1, G2])
    expect([...server.projectView()].sort()).toEqual([G1, G2])
  })

  it('a group made over an unreadable list of groups: all are there, nothing is deleted', async () => {
    localStorage.setItem(HOMES, '{"version":9}')
    await open()
    const deleted = deletes()
    const room = fillAll()
    homes.useHomesStore.getState().createHome('New')
    await runner?.syncNow()
    expect(status).toMatchObject({ phase: 'error' })
    room()
    await runner?.syncNow()
    expect(groups()).toEqual(expect.arrayContaining(['Bakery', 'Garden', 'New']))
    expect(names()).toEqual(expect.arrayContaining(['Bakery', 'Garden', 'New']))
    expect(deleted()).toEqual([])
    expect(server.projectView()).toEqual([G1])
  })

  it.each([
    ['the note', [SYNC], 0],
    ['the list', [PROJECTS], 1],
  ])('no room for %s: each try ends by itself, with few requests', async (_n, keys, most) => {
    localStorage.setItem(PROJECTS, '{"version":9}')
    await open()
    const pushes = server.pushes
    const names0 = registered
    const room = fill(...(keys as string[]))
    addG2()
    for (let i = 0; i < 3; i++) {
      asked = []
      await runner?.syncNow()
      expect(asked.length).toBeLessThanOrEqual(most as number)
      expect(status).toMatchObject({ phase: 'error' })
    }
    expect([server.pushes, registered]).toEqual([pushes, names0])
    room()
    await runner?.syncNow()
    expect([...server.projectView()].sort()).toEqual([G1, G2])
    expect(status).toMatchObject({ phase: 'synced' })
  })
})

describe('during a request', () => {
  it('a project added over an unreadable list is still there when the answer comes', async () => {
    localStorage.setItem(PROJECTS, '{"version":9}')
    await open()
    let go = (): void => {}
    hold = new Promise((r) => (go = r))
    pulling = 0
    const round = runner?.syncNow()
    await vi.waitFor(() => expect(pulling).toBe(1), SOON)
    addG2()
    hold = null
    go()
    await round
    await runner?.syncNow()
    expect(here()).toEqual([G1, G2])
    expect([...server.projectView()].sort()).toEqual([G1, G2])
    expect(localStorage.getItem(PROJECTS)).toContain(G2)
  })

  it('a first sync that can’t be noted waits and tries again, it doesn’t run on without a pause', async () => {
    localStorage.removeItem(HOMES)
    runner?.stop()
    const st = JSON.parse(localStorage.getItem(SYNC) ?? '{}') as object
    localStorage.setItem(SYNC, JSON.stringify({ ...st, merged: false }))
    const room = fill(SYNC)
    pulling = 0
    await open()
    expect(pulling).toBeLessThan(3)
    expect(status).toMatchObject({ phase: 'error' })
    room()
    await runner?.syncNow()
    expect(status).toMatchObject({ phase: 'synced' })
    expect(groups()).toEqual(expect.arrayContaining(['Bakery', 'Garden']))
  })
})

describe('added projects changed in another window', () => {
  it.each([
    ['removed', PROJECTS, null],
    ['unreadable', PROJECTS, '{"version":9}'],
    ['all storage cleared', null, null],
  ])('%s: nothing goes from the server, and the next one added joins them', async (_n, key, value) => {
    fromOtherWindow(key, value)
    await runner?.syncNow()
    expect(server.projectView()).toEqual([G1])
    addG2()
    await runner?.syncNow()
    expect([...server.projectView()].sort()).toEqual([G1, G2])
    await open()
    expect(here()).toEqual([G1, G2])
    expect([...server.projectView()].sort()).toEqual([G1, G2])
  })

  it('a good list from there ends the trouble here: the next change is an ordinary one', async () => {
    localStorage.setItem(PROJECTS, '{"version":9}')
    await open()
    fromOtherWindow(PROJECTS, JSON.stringify({ version: 1, projects: [{ address: G1, label: 'Site' }] }))
    projects.useHomeProjectsStore.getState().remove(G1)
    expect(JSON.parse(localStorage.getItem(SYNC) ?? '{}')).toMatchObject({ merged: true })
    await runner?.syncNow()
    expect(server.projectView()).toEqual([])
  })

  it('a list emptied there by hand is empty everywhere', async () => {
    fromOtherWindow(PROJECTS, JSON.stringify({ version: 1, projects: [] }))
    await runner?.syncNow()
    expect(server.projectView()).toEqual([])
  })
})

describe('after unreadable groups', () => {
  beforeEach(async () => {
    localStorage.setItem(HOMES, '{"version":9}')
    await open()
    expect(status).toMatchObject({ phase: 'error' })
  })

  it('the first change starts sync again by itself, without a restart', async () => {
    homes.useHomesStore.getState().createHome('New')
    // Pictures of agents in groups that aren't back yet stay.
    expect(pruneKeepFrom(homes.useHomesStore.getState())).toBeNull()
    await vi.waitFor(() => expect(groups()).toEqual(expect.arrayContaining(['Bakery', 'Garden', 'New'])), SOON)
    await vi.waitFor(() => expect(status).toMatchObject({ phase: 'synced' }), SOON)
    expect(names()).toEqual(expect.arrayContaining(['Bakery', 'Garden', 'New']))
    expect(pruneKeepFrom(homes.useHomesStore.getState())).not.toBeNull()
  })

  it('that change couldn’t be saved: sync waits, and goes on once there is room', async () => {
    const room = fill(HOMES)
    homes.useHomesStore.getState().createHome('New')
    await runner?.syncNow()
    expect(homes.useHomesStore.getState().storageOk).toBe(false)
    expect(groups()).toEqual(['Bakery', 'Garden'])
    room()
    await runner?.syncNow()
    expect(groups()).toEqual(expect.arrayContaining(['Bakery', 'Garden', 'New']))
  })
})

describe('storage is full', () => {
  it('“Sync again” that can’t be noted deletes nothing; with room it joins', async () => {
    const { startSyncing } = await import('./runner')
    localStorage.setItem('k2.homes.syncControl.v1', JSON.stringify({ enabled: false, epoch: 0 }))
    await runner?.syncNow()
    // Changed here while sync was off.
    const s = homes.useHomesStore.getState()
    s.deleteHome(s.homes[1].id)
    projects.useHomeProjectsStore.getState().remove(G1)
    const room = fill(SYNC)
    startSyncing(localStorage)
    // Room at the worst moment: after the note failed, before the comparison.
    onRegister = room
    await runner?.syncNow()
    expect([groups(), server.projectView()]).toEqual([['Bakery', 'Garden'], [G1]])
    expect(status).toMatchObject({ phase: 'error' })
    room()
    await runner?.syncNow()
    expect([groups(), server.projectView()]).toEqual([['Bakery', 'Garden'], [G1]])
    expect(status).toMatchObject({ phase: 'synced' })
  })

  it('a computer that can’t keep its own name isn’t registered under a new one each time', async () => {
    localStorage.removeItem(SYNC)
    const before = registered
    const room = fill(SYNC)
    await open()
    await runner?.syncNow()
    expect(registered).toBe(before)
    room()
    await open()
    expect(registered).toBe(before + 1)
  })

  it('a project added over an unreadable list counts as read only once it is saved', async () => {
    localStorage.setItem(PROJECTS, '{"version":9}')
    await open()
    const room = fill(PROJECTS)
    addG2()
    expect(projects.useHomeProjectsStore.getState().storageOk).toBe(false)
    room()
    await runner?.syncNow()
    expect([...server.projectView()].sort()).toEqual([G1, G2])
  })

  it('no storage at all is not a saved list', () => {
    vi.stubGlobal('localStorage', undefined)
    try {
      addG2()
      expect(projects.useHomeProjectsStore.getState().flush()).toBe(false)
    } finally {
      vi.unstubAllGlobals()
    }
  })
})
