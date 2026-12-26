// This computer's storage is full: what couldn't be saved here must never
// come back after a restart as "the person deleted it". Real Homes stores
// and the runner against the fake home server; a restart is a new store on
// the same storage.

import { beforeEach, describe, expect, it } from 'vitest'
import { createHomesStore, HOMES_STORAGE_KEY, type KeyValueStorage } from '@/stores/homes'
import type { AddedProject } from '@/stores/home-projects'
import { HomesSyncRunner, type HomesSyncStatus } from './runner'
import { FakeHomeServer } from './fake-server'

class Mem implements KeyValueStorage {
  map = new Map<string, string>()
  /** Keys that can't be written right now. */
  full: string[] = []
  getItem(k: string): string | null {
    return this.map.get(k) ?? null
  }
  setItem(k: string, v: string): void {
    if (this.full.includes(k)) throw new Error('QuotaExceededError')
    this.map.set(k, v)
  }
}

const PROJECTS = 'projects'
let clock = 1_760_000_000_000
let server: FakeHomeServer
let disk: Mem
let store: ReturnType<typeof createHomesStore>
let projects: AddedProject[]
let status: HomesSyncStatus | null
let runner: HomesSyncRunner | null

/** Open the app (again): everything from disk. */
function open(): void {
  runner?.stop()
  let n = 0
  store = createHomesStore({ local: disk, session: new Mem(), newId: () => `mac-${++n}` })
  projects = JSON.parse(disk.getItem(PROJECTS) ?? '[]') as AddedProject[]
  let unsaved = false
  const save = (list: AddedProject[]): boolean => {
    try {
      disk.setItem(PROJECTS, JSON.stringify(list))
      unsaved = false
    } catch {
      unsaved = true
    }
    return !unsaved
  }
  runner = new HomesSyncRunner({
    store,
    projects: {
      get: () => projects,
      ok: () => true,
      applySynced: (l) => {
        if (!save([...l])) {
          unsaved = false
          return false
        }
        projects = [...l]
        return true
      },
      flush: () => !unsaved || save(projects),
      subscribe: () => () => {},
    },
    transport: server.transport(),
    kv: disk,
    addresses: { toWire: (a) => a, fromWire: (a) => a },
    noteServerId: () => {},
    now: () => ++clock,
    newDeviceId: () => 'mac',
    device: { name: 'mac', platform: 'macos' },
    onStatus: (s) => (status = s),
    debounceMs: 0,
    setTimer: () => null,
    clearTimer: () => {},
  })
  runner.start()
}
const sync = async (): Promise<void> => {
  await runner?.syncNow()
}
const groups = (): Array<string | null> => server.view().map((h) => h.name)
const shown = (): string[] => store.getState().homes.map((h) => h.name)

beforeEach(async () => {
  server = new FakeHomeServer()
  server.kinds = ['home', 'row', 'person', 'channel', 'project']
  disk = new Mem()
  status = null
  runner = null
  open()
  await sync()
  server.register('phone', 'phone', 'ios')
})

describe('storage is full on this computer', () => {
  it('a group from the phone that couldn’t be saved here is not deleted after a restart', async () => {
    server.push('phone', [{ kind: 'home', id: 'P', name: 'From the phone', order: 'k', updatedAt: ++clock, deviceId: 'phone' }])
    disk.full = [HOMES_STORAGE_KEY]
    await sync()
    expect(status?.phase).toBe('error')
    disk.full = []
    open()
    await sync()
    expect(groups()).toEqual(['Group 1', 'From the phone'])
    expect(shown()).toEqual(['Group 1', 'From the phone'])
  })

  it('a group made here that couldn’t be saved isn’t sent, so no restart can delete it on the phone', async () => {
    disk.full = [HOMES_STORAGE_KEY]
    store.getState().createHome('Made here')
    await sync()
    expect(status?.phase).toBe('error')
    expect(shown()).toContain('Made here')
    expect(groups()).toEqual(['Group 1'])
    // Room again, still open: it is saved and goes up.
    disk.full = []
    await sync()
    expect(groups()).toEqual(['Group 1', 'Made here'])
    open()
    await sync()
    expect(groups()).toEqual(['Group 1', 'Made here'])
  })

  it('the same for a first sync', async () => {
    const fresh = new FakeHomeServer()
    fresh.register('phone', 'phone', 'ios')
    fresh.push('phone', [{ kind: 'home', id: 'P', name: 'From the phone', order: 'k', updatedAt: ++clock, deviceId: 'phone' }])
    server = fresh
    runner?.stop()
    disk = new Mem()
    open()
    disk.full = [HOMES_STORAGE_KEY]
    await sync()
    disk.full = []
    open()
    await sync()
    expect(groups()).toContain('From the phone')
    expect(shown()).toContain('From the phone')
  })

  it('and for a project added on the phone', async () => {
    server.push('phone', [{ kind: 'project', address: 'g1::studio.k2.dev', label: 'Site', order: 'V', updatedAt: ++clock, deviceId: 'phone' }])
    disk.full = [PROJECTS]
    await sync()
    disk.full = []
    open()
    await sync()
    expect(server.projectView()).toEqual(['g1::studio.k2.dev'])
    expect(projects.map((p) => p.address)).toEqual(['g1::studio.k2.dev'])
  })
})
