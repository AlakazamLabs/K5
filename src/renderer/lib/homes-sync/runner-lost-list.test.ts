// @vitest-environment jsdom
//
// This computer's list is missing or unreadable while what sync knows is
// still there: never a reason to delete anything on the server. The app's own
// stores, opened fresh on the same storage (a restart), against the fake home
// server.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

import type { HomesSyncRunner as Runner } from './runner'
import { FakeHomeServer } from './fake-server'

const HOMES = 'k2.homes.v1'
const PROJECTS = 'k2.homeProjects.v1'
let clock = 1_760_000_000_000
let server: FakeHomeServer
let runner: Runner | null = null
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
      subscribe: () => () => {},
    },
    transport: server.transport(),
    kv: localStorage,
    addresses: { toWire: (a) => a, fromWire: (a) => a },
    noteServerId: () => {},
    now: () => ++clock,
    newDeviceId: () => 'mac',
    device: { name: 'mac', platform: 'macos' },
    onStatus: () => {},
    debounceMs: 0,
    setTimer: () => null,
    clearTimer: () => {},
  })
  runner.start()
  await runner.syncNow()
}
const groups = (): Array<string | null> => server.view().map((h) => h.name)

beforeEach(async () => {
  localStorage.clear()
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
afterEach(() => runner?.stop())

describe('the saved list is lost, what sync knows is not', () => {
  for (const [what, value] of [['missing', null], ['unreadable', '{"version":9}']] as const) {
    it(`groups ${what}: nothing is deleted on the server and they come back here`, async () => {
      if (value === null) localStorage.removeItem(HOMES)
      else localStorage.setItem(HOMES, value)
      await open()
      expect(groups()).toEqual(expect.arrayContaining(['Bakery', 'Garden']))
      // The person goes on with what they see, and starts the app again.
      homes.useHomesStore.getState().createHome('New')
      await runner?.syncNow()
      await open()
      expect(groups()).toEqual(expect.arrayContaining(['Bakery', 'Garden', 'New']))
      expect(homes.useHomesStore.getState().homes.map((h) => h.name)).toEqual(expect.arrayContaining(['Bakery', 'Garden', 'New']))
    })

    it(`added projects ${what}: the same`, async () => {
      if (value === null) localStorage.removeItem(PROJECTS)
      else localStorage.setItem(PROJECTS, value)
      await open()
      projects.useHomeProjectsStore.getState().add([{ address: 'g2::studio.k2.dev', label: 'Two' }])
      await runner?.syncNow()
      await open()
      expect([...server.projectView()].sort()).toEqual(['g1::studio.k2.dev', 'g2::studio.k2.dev'])
      expect(projects.useHomeProjectsStore.getState().projects.map((p) => p.address).sort()).toEqual(['g1::studio.k2.dev', 'g2::studio.k2.dev'])
      expect(groups()).toEqual(['Bakery', 'Garden'])
    })
  }

  it('a missing project list comes back by itself', async () => {
    localStorage.removeItem(PROJECTS)
    await open()
    expect(projects.useHomeProjectsStore.getState().projects.map((p) => p.address)).toEqual(['g1::studio.k2.dev'])
    expect(server.projectView()).toEqual(['g1::studio.k2.dev'])
  })

  it('storage is full at that very moment: the new list isn’t saved either, and nothing is deleted once there is room', async () => {
    for (const key of [HOMES, PROJECTS]) localStorage.setItem(key, '{"version":9}')
    const real = Storage.prototype.setItem
    const full = vi.spyOn(Storage.prototype, 'setItem').mockImplementation(function (this: Storage, k: string, v: string) {
      if (k === 'k2.homes.sync.v1') throw new Error('QuotaExceededError')
      real.call(this, k, v)
    })
    try {
      await open()
      homes.useHomesStore.getState().createHome('New')
      projects.useHomeProjectsStore.getState().add([{ address: 'g2::studio.k2.dev', label: 'Two' }])
      expect([homes.useHomesStore.getState().flush(), projects.useHomeProjectsStore.getState().flush()]).toEqual([false, false])
      expect([localStorage.getItem(HOMES), localStorage.getItem(PROJECTS)]).toEqual(['{"version":9}', '{"version":9}'])
    } finally {
      full.mockRestore()
    }
    expect([homes.useHomesStore.getState().flush(), projects.useHomeProjectsStore.getState().flush()]).toEqual([true, true])
    await open()
    expect(groups()).toEqual(expect.arrayContaining(['Bakery', 'Garden', 'New']))
    expect([...server.projectView()].sort()).toEqual(['g1::studio.k2.dev', 'g2::studio.k2.dev'])
  })

  it('a list the person really emptied still deletes', async () => {
    projects.useHomeProjectsStore.getState().remove('g1::studio.k2.dev')
    const s = homes.useHomesStore.getState()
    s.deleteHome(s.homes[1].id)
    await runner?.syncNow()
    await open()
    expect([groups(), server.projectView()]).toEqual([['Bakery'], []])
  })
})
