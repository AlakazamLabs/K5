// Home M4/M5 — the Home rooms manager (stores/home-rooms.ts): opening a
// remote row builds ONE pinned room on its server — usable when that server
// answers its layout with a revision (M5), view only on an older server —
// the tiers open and close its sockets (hot = mounted, warm = its workspace
// socket only, cold = disposed), re-showing a cold room rebuilds it, the
// keep-alive follows, and the room's project list follows its server.

import { describe, it, expect, vi, beforeEach } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

// The switch tests flip the real window server: the primary stores reload
// against it. Nothing here may reach a network.
globalThis.fetch = (async (input: RequestInfo | URL) => {
  throw new Error(`no network in this test: ${String(input)}`)
}) as typeof fetch

import { createHomeRooms, signInForOpenWith, HOME_ROOM_AUTO_RETRY_MS, HOME_ROOM_RETRY_GAP_MS, HOME_ROOM_OPEN_TIMEOUT_MS, installWindowHostSwitch, promoteToPrimary, type HomeRooms } from '@/stores/home-rooms'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { clearHostSelect, peekHostSelect, takeHostSelect } from '@/lib/home-pending-select'
import { createRoomTierManager, type RoomTierManager } from '@/lib/room-tiers'
import { KEEP_ALIVE_HOT_INTERVAL_MS } from '@/lib/room-keep-alive'
import type { PinnedRoom, PinnedRoomInput } from '@/stores/room'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import type { HomeRow } from '@/stores/homes'
import type { AgentIdentityChangedEvent } from '@/stores/session-events'

const MIN = 60_000

/** One fake room: records open/dispose, holds a "socket" count that open
 *  raises and dispose drops (the tabs store's one workspace socket). */
interface FakeRoom {
  room: PinnedRoom
  input: PinnedRoomInput
  opened: number
  disposed: number
  sockets: number
  /** ensurePinnedAgentTabForMode calls (agent mode, project path). */
  pinned: Array<[string, string]>
}

function harness() {
  let now = 1_000_000
  const timers: Array<{ at: number; fn: () => void; every: number | null; id: number }> = []
  let nextId = 1
  const tiers: RoomTierManager = createRoomTierManager({
    now: () => now,
    setTimer: (fn, ms) => {
      const id = nextId++
      timers.push({ at: now + ms, fn, every: null, id })
      return id
    },
    clearTimer: (h) => {
      const i = timers.findIndex((t) => t.id === h)
      if (i >= 0) timers.splice(i, 1)
    },
  })
  const rooms: FakeRoom[] = []
  const keepAlives: Array<[string, string]> = []
  const lists = new Map<string, ProjectWithWorkspaces[] | Error>()
  /** host key → does it answer `with_revision` (absent = yes). */
  const revisions = new Map<string, boolean | Error>()
  const revisionProbes: Array<[string, string, string]> = []
  const knownServers: string[] = []
  /** host key → knowServer waits on this (a server that answers late, or never). */
  const serverGates = new Map<string, Promise<void>>()
  /** A room's tabs open (`room.tabs.room.open`) held until the test lets it go. */
  const openGates = new Map<string, Promise<void>>()
  /** host key → how many project-list reads fail (with a passing error) before one answers. */
  const listFailures = new Map<string, number>()
  /** host key → its pool-state listeners (onServerChange). */
  const serverChange = new Map<string, Set<() => void>>()
  /** host key → a sign-in for an open: lands (or fails) after ms. */
  const signInPlans = new Map<string, { ms: number; ok: boolean }>()
  const signIns: string[] = []
  /** Whether each sign-in was asked by a person. */
  const signInFromPerson: boolean[] = []
  /** host key → its state word (serverState); absent = 'live'. */
  const states = new Map<string, string>()
  /** Servers that have really said no (a revoked sign-in …). */
  const failing = new Set<string>()
  /** host key → how many checks find it offline (knowServer throws) before one answers. */
  const offlineChecks = new Map<string, number>()
  /** host key → its projects_changed handlers. */
  const projectsChanged = new Map<string, Set<() => void>>()
  /** host key → its agent_identity_changed handlers. */
  const identityChanged = new Map<string, Set<(e: AgentIdentityChangedEvent) => void>>()
  /** Home row repairs asked for (host key, project names). */
  const repairs: Array<[string, string[]]> = []
  /** Avatar refetches asked for (host key, handle). */
  const avatarChanges: Array<[string, string]> = []
  const scopes = new Map<string, ServerScope>()
  /** Rows promoted to the primary room (Z7). */
  const promoted: HomeRow[] = []
  /** Z42: host key → what the pool knows once `knowServer` resolved
   *  (absent = not read: the room goes on). */
  const floors = new Map<string, { belowFloor: boolean; version: string | null }>()
  /** Z5/Z42: below-floor fallbacks (row address, host, version, switched). */
  const belowFloor: Array<[string, string, string | null, boolean]> = []
  const scopeFor = (hostKey: string): ServerScope => {
    let s = scopes.get(hostKey)
    if (!s) {
      s = { id: `host:${hostKey}`, hostKey, isPrimary: false, isRemote: true, label: hostKey } as unknown as ServerScope
      scopes.set(hostKey, s)
    }
    return s
  }
  const homeRooms: HomeRooms = createHomeRooms({
    tiers,
    createRoom: (input) => {
      const fake = { input, opened: 0, disposed: 0, sockets: 0, pinned: [] } as unknown as FakeRoom
      fake.room = {
        key: `${input.scope.hostKey}|${input.workspace.projectId}:${input.workspace.workspaceId}`,
        isPrimary: false,
        readOnly: input.readOnly === true,
        scope: input.scope,
        tabs: {
          room: {
            open: async () => {
              fake.opened += 1
              fake.sockets += 1
              await openGates.get(input.scope.hostKey)
            },
            ensurePinnedAgentTabForMode: (mode: string, path: string) => {
              fake.pinned.push([mode, path])
            },
          },
        },
        dispose: async () => {
          fake.disposed += 1
          fake.sockets = 0
        },
      } as unknown as PinnedRoom
      rooms.push(fake)
      return fake.room
    },
    listProjects: async (scope) => {
      const f = listFailures.get(scope.hostKey) ?? 0
      if (f > 0) {
        listFailures.set(scope.hostKey, f - 1)
        throw new Error('HTTP 403: Invalid or missing auth token')
      }
      const l = lists.get(scope.hostKey)
      if (!l) throw new Error(`no list for ${scope.hostKey}`)
      if (l instanceof Error) throw l
      return l
    },
    keepAlive: async (hostKey, projectId) => {
      keepAlives.push([hostKey, projectId])
      return 'sent'
    },
    scopeFor,
    knowServer: async (hostKey) => {
      knownServers.push(hostKey)
      await serverGates.get(hostKey)
      const off = offlineChecks.get(hostKey) ?? 0
      if (off > 0) {
        offlineChecks.set(hostKey, off - 1)
        throw new Error('no answer from the server (offline)')
      }
    },
    serverLabel: (hostKey) => `label-of-${hostKey}`,
    serverRefused: (hostKey) => failing.has(hostKey),
    serverState: (hostKey) => states.get(hostKey) ?? 'live',
    signInForOpen: (hostKey, opts) =>
      new Promise<'landed' | 'waiting' | 'no'>((resolve) => {
        signIns.push(hostKey)
        signInFromPerson.push(opts.fromPerson)
        const plan = signInPlans.get(hostKey)
        if (!plan) return resolve('no')
        timers.push({
          at: now + plan.ms,
          every: null,
          id: nextId++,
          fn: () => {
            if (plan.ok) {
              failing.delete(hostKey)
              listFailures.set(hostKey, 0)
            }
            resolve(plan.ok ? 'landed' : 'no')
          },
        })
      }),
    onServerChange: (hostKey, fn) => {
      const set = serverChange.get(hostKey) ?? new Set()
      set.add(fn)
      serverChange.set(hostKey, set)
      return () => set.delete(fn)
    },
    belowFloorText: (hostKey, version) => `old-${hostKey}-${version}`,
    setTimer: (fn, ms) => {
      const id = nextId++
      timers.push({ at: now + ms, fn, every: null, id })
      return id
    },
    clearTimer: (h) => {
      const i = timers.findIndex((t) => t.id === h)
      if (i >= 0) timers.splice(i, 1)
    },
    layoutRevisionSupported: async (scope, projectId, workspaceId) => {
      revisionProbes.push([scope.hostKey, projectId, workspaceId])
      const r = revisions.get(scope.hostKey)
      if (r instanceof Error) throw r
      return r === undefined ? true : r
    },
    onProjectsChanged: (scope, fn) => {
      const set = projectsChanged.get(scope.hostKey) ?? new Set()
      set.add(fn)
      projectsChanged.set(scope.hostKey, set)
      return () => set.delete(fn)
    },
    onAgentIdentityChanged: (scope, fn) => {
      const set = identityChanged.get(scope.hostKey) ?? new Set()
      set.add(fn)
      identityChanged.set(scope.hostKey, set)
      return () => set.delete(fn)
    },
    repairRows: (hostKey, projects) => {
      repairs.push([hostKey, projects.map((p) => p.name)])
    },
    avatarChanged: (hostKey, handle) => {
      avatarChanges.push([hostKey, handle])
    },
    promote: (r) => {
      promoted.push(r)
    },
    floorCheck: (hostKey) => floors.get(hostKey) ?? null,
    belowFloor: (r, hostKey, version, switchWindow) => {
      belowFloor.push([r.address, hostKey, version, switchWindow])
    },
    now: () => now,
    setInterval: (fn, ms) => {
      const id = nextId++
      timers.push({ at: now + ms, fn, every: ms, id })
      return id
    },
    clearInterval: (h) => {
      const i = timers.findIndex((t) => t.id === h)
      if (i >= 0) timers.splice(i, 1)
    },
  })
  const advance = async (ms: number): Promise<void> => {
    const until = now + ms
    for (;;) {
      timers.sort((a, b) => a.at - b.at)
      const next = timers[0]
      if (!next || next.at > until) break
      now = next.at
      if (next.every === null) timers.shift()
      else next.at = now + next.every
      next.fn()
      await Promise.resolve()
    }
    now = until
    await new Promise((r) => setTimeout(r, 0))
  }
  return {
    tiers,
    homeRooms,
    rooms,
    keepAlives,
    lists,
    revisions,
    revisionProbes,
    knownServers,
    serverGates,
    openGates,
    listFailures,
    serverChange,
    failing,
    states,
    signInPlans,
    signIns,
    signInFromPerson,
    offlineChecks,
    projectsChanged,
    identityChanged,
    repairs,
    avatarChanges,
    promoted,
    floors,
    belowFloor,
    advance,
    intervals: () => timers.filter((t) => t.every !== null).length,
  }
}

function project(id: string, handle: string, path: string): ProjectWithWorkspaces {
  return {
    id,
    name: handle,
    path,
    handle,
    workspaces: [{ id: `${id}-ws`, tabOrder: 0, worktreePath: null }],
  } as unknown as ProjectWithWorkspaces
}

function row(handle: string, host: string): HomeRow {
  return { address: `${handle}::${host}`, workspaceId: null, label: handle }
}

describe('Home rooms (M4, M5)', () => {
  let h: ReturnType<typeof harness>
  beforeEach(() => {
    h = harness()
    h.lists.set('b.test', [project('pb', 'anna', '/srv/anna')])
    h.lists.set('c.test', [project('pc', 'appa', '/srv/appa')])
  })

  it('opens ONE usable room on the row’s server (it answers with_revision), shows it hot, opens its socket and keeps it alive', async () => {
    const entry = await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    expect(entry.phase).toBe('open')
    expect(entry.access).toBe('use')
    expect(h.knownServers).toEqual(['b.test'])
    expect(h.revisionProbes).toEqual([['b.test', 'pb', 'pb-ws']])
    expect(h.rooms.length).toBe(1)
    const fake = h.rooms[0]
    expect(fake.input.readOnly).toBe(false)
    expect(fake.input.scope.hostKey).toBe('b.test')
    expect(fake.input.workspace).toEqual({ projectId: 'pb', workspaceId: 'pb-ws', path: '/srv/anna' })
    expect(fake.opened).toBe(1)
    expect(fake.sockets).toBe(1)
    // Its pinned Chat / Inbox tabs, as the window's room gets them.
    expect(fake.pinned).toEqual([['off', '/srv/anna']])
    expect(h.tiers.tier(fake.room.key)).toBe('hot')
    expect(h.homeRooms.store.getState().shown).toBe('anna::b.test')
    // projects/activate on B through the pool, on open; and the room's own
    // activate gesture goes there too.
    await Promise.resolve()
    expect(h.keepAlives).toEqual([['b.test', 'pb']])
    fake.input.activateProject('pb')
    expect(h.keepAlives[1]).toEqual(['b.test', 'pb'])
    // Hot rooms re-send hourly.
    expect(h.intervals()).toBe(1)
    await h.advance(KEEP_ALIVE_HOT_INTERVAL_MS)
    expect(h.keepAlives.filter(([k]) => k === 'b.test').length).toBe(3)
  })

  it('Z42: a server found below the floor once the pool knows it: no room, the entry is gone, and the shown row switches', async () => {
    h.floors.set('b.test', { belowFloor: true, version: '0.40.150' })
    const entry = await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    expect(entry.phase).toBe('switched')
    expect(h.knownServers).toEqual(['b.test'])
    expect(h.rooms.length).toBe(0)
    expect(h.revisionProbes).toEqual([])
    expect(h.keepAlives).toEqual([])
    expect(h.homeRooms.store.getState().entries['anna::b.test']).toBe(undefined)
    expect(h.homeRooms.store.getState().shown).toBe(null)
    expect(h.belowFloor).toEqual([['anna::b.test', 'b.test', '0.40.150', true]])
  })

  it('Z42: no version counts as below the floor too; a row the user already left only tears down (no switch)', async () => {
    h.floors.set('b.test', { belowFloor: true, version: null })
    const pending = h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    // The user moves on to C before B's check lands.
    const c = h.homeRooms.open(row('appa', 'c.test'), 'c.test')
    expect((await pending).phase).toBe('switched')
    expect((await c).phase).toBe('open')
    expect(h.belowFloor).toEqual([['anna::b.test', 'b.test', null, false]])
    expect(h.homeRooms.store.getState().shown).toBe('appa::c.test')
    expect(Object.keys(h.homeRooms.store.getState().entries)).toEqual(['appa::c.test'])
  })

  it('Z42: a server at or above the floor opens as before; an unread one (no boot) is not refused', async () => {
    h.floors.set('b.test', { belowFloor: false, version: '0.41.6' })
    expect((await h.homeRooms.open(row('anna', 'b.test'), 'b.test')).phase).toBe('open')
    expect((await h.homeRooms.open(row('appa', 'c.test'), 'c.test')).phase).toBe('open')
    expect(h.belowFloor).toEqual([])
    expect(h.rooms.length).toBe(2)
  })

  it('opening it again shows the same room (no second instance, no second open)', async () => {
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    h.homeRooms.showPrimary()
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    expect(h.rooms.length).toBe(1)
    expect(h.rooms[0].opened).toBe(1)
    expect(h.homeRooms.store.getState().shown).toBe('anna::b.test')
  })

  it('tiers: hidden stays hot 5 min, then warm (socket kept, keep-alive stops), then cold (disposed: socket closed)', async () => {
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    const fake = h.rooms[0]
    h.homeRooms.showPrimary()
    expect(h.homeRooms.store.getState().shown).toBe(null)
    expect(h.tiers.tier(fake.room.key)).toBe('hot')

    await h.advance(5 * MIN)
    expect(h.tiers.tier(fake.room.key)).toBe('warm')
    expect(fake.disposed).toBe(0)
    expect(fake.sockets).toBe(1)
    expect(h.intervals()).toBe(0)

    await h.advance(25 * MIN)
    expect(h.tiers.tier(fake.room.key)).toBe('cold')
    expect(fake.disposed).toBe(1)
    expect(fake.sockets).toBe(0)
    expect(h.homeRooms.store.getState().entries['anna::b.test']).toBe(undefined)
  })

  it('showing a cold room again rebuilds it and reopens its socket', async () => {
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    h.homeRooms.showPrimary()
    await h.advance(30 * MIN)
    expect(h.rooms[0].sockets).toBe(0)

    const again = await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    expect(again.phase).toBe('open')
    expect(h.rooms.length).toBe(2)
    expect(h.rooms[1].opened).toBe(1)
    expect(h.rooms[1].sockets).toBe(1)
    expect(h.tiers.tier(h.rooms[1].room.key)).toBe('hot')
    expect(again.generation).toBeGreaterThan(0)
  })

  it('a fourth hot room demotes the least recent to warm; switching rooms hides the previous one', async () => {
    h.lists.set('d.test', [project('pd', 'dora', '/srv/dora')])
    h.lists.set('e.test', [project('pe', 'eve', '/srv/eve')])
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    await h.homeRooms.open(row('appa', 'c.test'), 'c.test')
    await h.homeRooms.open(row('dora', 'd.test'), 'd.test')
    await h.homeRooms.open(row('eve', 'e.test'), 'e.test')
    const [b, c, d, e] = h.rooms
    expect(h.tiers.tier(e.room.key)).toBe('hot')
    expect(h.tiers.tier(d.room.key)).toBe('hot')
    expect(h.tiers.tier(c.room.key)).toBe('hot')
    expect(h.tiers.tier(b.room.key)).toBe('warm')
    expect(b.sockets).toBe(1)
    expect(h.tiers.store.getState().rooms[d.room.key].visible).toBe(false)
  })

  it('Home leaving the screen starts the shown room’s clock; coming back stops it', async () => {
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    const key = h.rooms[0].room.key
    h.homeRooms.setPageVisible(false)
    expect(h.tiers.store.getState().rooms[key].visible).toBe(false)
    h.homeRooms.setPageVisible(true)
    expect(h.tiers.store.getState().rooms[key].visible).toBe(true)
    await h.advance(60 * MIN)
    expect(h.tiers.tier(key)).toBe('hot')
  })

  it('a server that cannot list its projects leaves the row in error, with no room; retry builds it', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    h.lists.set('b.test', new Error('B is offline'))
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    // It tries again by itself a few times first (HOME_ROOM_AUTO_RETRY_MS).
    await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
    const failed = h.homeRooms.store.getState().entries['anna::b.test']
    if (!failed) throw new Error('no entry')
    vi.restoreAllMocks()
    expect(failed.phase).toBe('error')
    expect(failed.error).toBe('B is offline')
    expect(h.rooms.length).toBe(0)
    h.lists.set('b.test', [project('pb', 'anna', '/srv/anna')])
    const retried = await h.homeRooms.retry('anna::b.test')
    if (!retried) throw new Error('retry returned no entry')
    expect(retried.phase).toBe('open')
    expect(h.rooms.length).toBe(1)
  })

  it('an older server (no layout revision) opens the room view only (MS43)', async () => {
    h.revisions.set('b.test', false)
    const entry = await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    expect(entry.phase).toBe('open')
    expect(entry.access).toBe('view-older-server')
    expect(h.rooms.length).toBe(1)
    expect(h.rooms[0].input.readOnly).toBe(true)
    expect(h.rooms[0].opened).toBe(1)
  })

  it('a revision probe that fails leaves the row in error with no room', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    h.revisions.set('b.test', new Error('B went away'))
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
    const entry = h.homeRooms.store.getState().entries['anna::b.test']
    if (!entry) throw new Error('no entry')
    vi.restoreAllMocks()
    expect(entry.phase).toBe('error')
    expect(entry.error).toBe('B went away')
    expect(h.rooms.length).toBe(0)
  })

  describe('guard: a server that does not answer never leaves the row opening', () => {
    const never = (): Promise<void> => new Promise<void>(() => {})
    const late = (): { gate: Promise<void>; answer: () => void } => {
      let answer = (): void => {}
      const gate = new Promise<void>((r) => {
        answer = r
      })
      return { gate, answer }
    }
    const phase = (): string | undefined => h.homeRooms.store.getState().entries['anna::b.test']?.phase

    it(`no answer: an error after ${HOME_ROOM_OPEN_TIMEOUT_MS / 1000} s that names the server, and one log line with the step`, async () => {
      const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.serverGates.set('b.test', never())
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS - 1)
      expect(phase()).toBe('resolving')
      await h.advance(1)
      const e = h.homeRooms.store.getState().entries['anna::b.test']
      expect(e?.phase).toBe('error')
      expect(e?.timedOut).toBe(true)
      expect(e?.error).toBe('label-of-b.test didn’t answer in time.')
      expect(h.rooms.length).toBe(0)
      expect(warn.mock.calls.map((c) => String(c[0]))).toEqual([expect.stringMatching(/^\[home-rooms\] anna::b\.test no answer after \d+ s at server$/)])
      warn.mockRestore()
    })

    it('a slow server that answers within the limit still opens', async () => {
      const slow = late()
      h.serverGates.set('b.test', slow.gate)
      const opening = h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(9_000)
      expect(phase()).toBe('resolving')
      slow.answer()
      const entry = await opening
      expect(entry.phase).toBe('open')
      expect(entry.timedOut).toBeFalsy()
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(phase()).toBe('open')
    })

    it('an answer after the limit still opens the room, from the error, by itself', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      const slow = late()
      h.serverGates.set('b.test', slow.gate)
      const opening = h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(phase()).toBe('error')
      await h.advance(3_000)
      slow.answer()
      const entry = await opening
      expect(entry.phase).toBe('open')
      expect(phase()).toBe('open')
      expect(h.homeRooms.store.getState().entries['anna::b.test']?.timedOut).toBeFalsy()
      expect(h.homeRooms.store.getState().entries['anna::b.test']?.error).toBeNull()
      expect(h.rooms.length).toBe(1)
      vi.restoreAllMocks()
    })

    it('Retry does not wait behind the hanging request: a fresh build opens, and the old one answering late is ignored', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      const stuck = late()
      h.serverGates.set('b.test', stuck.gate)
      const first = h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(phase()).toBe('error')
      h.serverGates.delete('b.test')
      const retried = await h.homeRooms.retry('anna::b.test')
      expect(retried?.phase).toBe('open')
      expect(retried?.timedOut).toBeFalsy()
      expect(h.rooms.length).toBe(1)
      const generation = h.homeRooms.store.getState().entries['anna::b.test']?.generation
      stuck.answer()
      await first
      await h.advance(0)
      expect(phase()).toBe('open')
      expect(h.rooms.length).toBe(1)
      expect(h.homeRooms.store.getState().entries['anna::b.test']?.generation).toBe(generation)
      expect(h.knownServers).toEqual(['b.test', 'b.test'])
      vi.restoreAllMocks()
    })

    it('a late answer that turns out below the floor never switches the window: the failure keeps Switch to', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      const slow = late()
      h.serverGates.set('b.test', slow.gate)
      h.floors.set('b.test', { belowFloor: true, version: '0.40.0' })
      const opening = h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(phase()).toBe('error')
      slow.answer()
      await opening
      await h.advance(0)
      const e = h.homeRooms.store.getState().entries['anna::b.test']
      expect(e?.phase).toBe('error')
      expect(e?.timedOut).toBe(true)
      expect(e?.error).toBe('old-b.test-0.40.0')
      expect(h.belowFloor).toEqual([])
      expect(h.promoted).toEqual([])
      expect(h.rooms.length).toBe(0)
      vi.restoreAllMocks()
    })
  })

  describe('guard: an open that fails while the server is fine tries again by itself', () => {
    const phase = (): string | undefined => h.homeRooms.store.getState().entries['anna::b.test']?.phase
    const listReads = (): number => h.knownServers.filter((k) => k === 'b.test').length
    const fire = (): void => {
      for (const fn of [...(h.serverChange.get('b.test') ?? [])]) fn()
    }

    it('a passing error (the server and the pool fine all along) opens after a short pause, never stays an error', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.listFailures.set('b.test', 1)
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(0)
      // Still "Opening…", not the failure.
      expect(phase()).toBe('resolving')
      await h.advance(HOME_ROOM_AUTO_RETRY_MS[0])
      expect(phase()).toBe('open')
      expect(h.rooms.length).toBe(1)
      vi.restoreAllMocks()
    })

    it('a server that looked offline for a moment (its check failed fast): checked again shortly, opens, no error shown', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.offlineChecks.set('b.test', 2)
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(0)
      expect(phase()).toBe('resolving')
      await h.advance(HOME_ROOM_AUTO_RETRY_MS[0])
      expect(phase()).toBe('resolving')
      await h.advance(HOME_ROOM_AUTO_RETRY_MS[1])
      expect(phase()).toBe('open')
      // Checked three times; listed once it answered.
      expect(listReads()).toBe(3)
      vi.restoreAllMocks()
    })

    it('at once when the pool’s state for that server changes', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.listFailures.set('b.test', 1)
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(HOME_ROOM_RETRY_GAP_MS)
      expect(phase()).toBe('resolving')
      // A new object with the same reach, login and version: not a reason.
      fire()
      await h.advance(0)
      expect(listReads()).toBe(1)
      h.states.set('b.test', 'live/ok/0.47.6')
      fire()
      await h.advance(0)
      expect(phase()).toBe('open')
      vi.restoreAllMocks()
    })

    it('a login renewal moving through several states: those tries don’t use up the three, and stay apart', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.offlineChecks.set('b.test', 99)
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(0)
      // Five changes 300 ms apart; the server is good only after the fifth.
      for (let i = 1; i <= 5; i++) {
        await h.advance(300 - 1)
        h.states.set('b.test', `state-${i}`)
        if (i === 5) h.offlineChecks.set('b.test', 0)
        fire()
        await h.advance(1)
        expect(phase()).toBe(i === 5 ? 'open' : 'resolving')
      }
      vi.restoreAllMocks()
    })

    it('changes closer than the gap: one try, at the gap', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.offlineChecks.set('b.test', 99)
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(0)
      for (let i = 1; i <= 3; i++) {
        h.states.set('b.test', `burst-${i}`)
        fire()
        await h.advance(10)
      }
      expect(listReads()).toBe(1)
      await h.advance(HOME_ROOM_RETRY_GAP_MS)
      expect(listReads()).toBe(2)
      vi.restoreAllMocks()
    })

    it('a lasting error: a few tries, then the failure (no loop), and the person’s Retry starts again', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.listFailures.set('b.test', 99)
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      for (let t = 0; t < 24; t++) await h.advance(1000)
      expect(phase()).toBe('error')
      expect(h.homeRooms.store.getState().entries['anna::b.test']?.timedOut).toBeFalsy()
      expect(listReads()).toBe(1 + HOME_ROOM_AUTO_RETRY_MS.length)
      h.listFailures.set('b.test', 0)
      const again = await h.homeRooms.retry('anna::b.test')
      expect(again?.phase).toBe('open')
      vi.restoreAllMocks()
    })

    it('a revoked login (the pool reports the failure): the error stands at once, no tries', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.listFailures.set('b.test', 99)
      h.failing.add('b.test')
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(0)
      expect(phase()).toBe('error')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS * 2)
      expect(listReads()).toBe(1)
      vi.restoreAllMocks()
    })

    it('after a page load the pool says Sign in though a password is saved: the click signs in once, the room opens, never the error', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.failing.add('b.test')
      h.listFailures.set('b.test', 99)
      h.signInPlans.set('b.test', { ms: 10_000, ok: true })
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(0)
      expect(h.signIns).toEqual(['b.test'])
      for (let t = 0; t < 10; t++) {
        expect(phase()).toBe('resolving')
        await h.advance(990)
      }
      await h.advance(200)
      expect(phase()).toBe('open')
      expect(h.signIns).toEqual(['b.test'])
      vi.restoreAllMocks()
    })

    it('the saved password can’t sign in (refused before, blocked, none): the error and the sign-in view at once, one ask', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.failing.add('b.test')
      h.listFailures.set('b.test', 99)
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(0)
      expect(phase()).toBe('error')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS * 2)
      expect(h.signIns).toEqual(['b.test'])
      expect(listReads()).toBe(1)
      vi.restoreAllMocks()
    })

    it('the pool reports a failure while a try waits: the error at once, nothing more sent', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      h.listFailures.set('b.test', 99)
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(0)
      expect(phase()).toBe('resolving')
      h.failing.add('b.test')
      for (const fn of [...(h.serverChange.get('b.test') ?? [])]) fn()
      await h.advance(0)
      expect(phase()).toBe('error')
      expect(h.homeRooms.store.getState().entries['anna::b.test']?.error).toContain('403')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS * 2)
      expect(listReads()).toBe(1)
      vi.restoreAllMocks()
    })

    it('the tries stay inside the one limit from the click', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      let answer = (): void => {}
      h.serverGates.set('b.test', new Promise<void>((r) => { answer = r }))
      h.listFailures.set('b.test', 99)
      void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      // The first answer (a failure) comes with less time left than the first pause.
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS - HOME_ROOM_AUTO_RETRY_MS[0] + 1)
      h.serverGates.delete('b.test')
      answer()
      await h.advance(0)
      // No timed try fits; it waits for a change until the limit.
      expect(phase()).toBe('resolving')
      await h.advance(HOME_ROOM_AUTO_RETRY_MS[0])
      expect(phase()).toBe('error')
      expect(h.homeRooms.store.getState().entries['anna::b.test']?.timedOut).toBeFalsy()
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(listReads()).toBe(1)
      vi.restoreAllMocks()
    })
  })

  it('the sign-in says who asked: Home’s own open (no flag) is not a person; Retry and a click are', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    h.failing.add('b.test')
    h.listFailures.set('b.test', 99)
    void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    await h.advance(0)
    expect(h.homeRooms.store.getState().entries['anna::b.test']?.phase).toBe('error')
    await h.homeRooms.retry('anna::b.test', { fromPerson: true })
    await h.advance(0)
    void h.homeRooms.open(row('bert', 'b.test'), 'b.test', { fromPerson: true })
    await h.advance(0)
    expect(h.signInFromPerson).toEqual([false, true, true])
    vi.restoreAllMocks()
  })

  it('a late sign-in answer of an earlier open never marks a newer open of the row as failed', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    h.failing.add('b.test')
    h.listFailures.set('b.test', 99)
    h.signInPlans.set('b.test', { ms: 1000, ok: false })
    void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    await h.advance(0)
    expect(h.signIns).toEqual(['b.test'])
    // Closed and opened again while that sign-in runs; the server is fine
    // now but answers the new open slowly.
    await h.homeRooms.close('anna::b.test')
    h.failing.delete('b.test')
    h.listFailures.set('b.test', 0)
    let answer = (): void => {}
    h.serverGates.set('b.test', new Promise<void>((r) => { answer = r }))
    void h.homeRooms.open(row('anna', 'b.test'), 'b.test', { fromPerson: true })
    await h.advance(1100)
    // The old sign-in said no at 1 s: the new open is still opening.
    expect(h.homeRooms.store.getState().entries['anna::b.test']?.phase).toBe('resolving')
    h.serverGates.delete('b.test')
    answer()
    await h.advance(0)
    expect(h.homeRooms.store.getState().entries['anna::b.test']?.phase).toBe('open')
    vi.restoreAllMocks()
  })

  describe('guard: an open’s one sign-in reads the pool’s outcome', () => {
    const pool = (auth: string, outcome: string | null) => {
      const calls: string[] = []
      return {
        calls,
        p: {
          entry: () => ({ auth }) as never,
          signInForPerson: async (k: string) => {
            calls.push(k)
            return outcome as never
          },
        },
      }
    }
    it('a revive in flight found the login alive: landed (the open tries again and opens)', async () => {
      const f = pool('signin-required', 'still-valid')
      expect(await signInForOpenWith(f.p, 'b.test')).toBe('landed')
    })
    it('the login came back between the refused read and the sign-in: landed, no login', async () => {
      const f = pool('ok', 'revived')
      expect(await signInForOpenWith(f.p, 'b.test')).toBe('landed')
      expect(f.calls).toEqual([])
    })
    it('signed in: landed; another window signing in: waiting; refused or not possible: no', async () => {
      expect(await signInForOpenWith(pool('signin-required', 'revived').p, 'b.test')).toBe('landed')
      expect(await signInForOpenWith(pool('signin-required', 'waiting').p, 'b.test')).toBe('waiting')
      expect(await signInForOpenWith(pool('signin-required', 'signin-required').p, 'b.test')).toBe('no')
      const kicked = pool('kicked', 'revived')
      expect(await signInForOpenWith(kicked.p, 'b.test')).toBe('no')
      expect(kicked.calls).toEqual([])
    })
  })

  it('an open whose sign-in comes back landed (alive already) opens', async () => {
    vi.spyOn(console, 'warn').mockImplementation(() => {})
    h.failing.add('b.test')
    h.listFailures.set('b.test', 99)
    h.signInPlans.set('b.test', { ms: 50, ok: true })
    void h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    await h.advance(0)
    await h.advance(100)
    expect(h.homeRooms.store.getState().entries['anna::b.test']?.phase).toBe('open')
    vi.restoreAllMocks()
  })

  describe('guard: an open room that shows nothing is not left blank', () => {
    const st = (): { phase?: string; stalled?: boolean; quiet?: boolean; shown?: boolean; tabsReady?: boolean } => h.homeRooms.store.getState().entries['anna::b.test'] ?? {}

    it(`open but nothing shown: stalled after ${HOME_ROOM_OPEN_TIMEOUT_MS / 1000} s while it is the row on screen, one log line`, async () => {
      const warn = vi.spyOn(console, 'warn').mockImplementation(() => {})
      const entry = await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      expect(entry.phase).toBe('open')
      expect(st().tabsReady).toBe(true)
      h.homeRooms.noteView('anna::b.test', 'missing')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS - 1)
      expect(st().stalled).toBeFalsy()
      await h.advance(1)
      expect(st().stalled).toBe(true)
      expect(st().phase).toBe('open')
      expect(warn.mock.calls.map((c) => String(c[0]))).toEqual([expect.stringMatching(/^\[home-rooms\] anna::b\.test open but nothing shown after \d+ s \(tabs loaded, view missing\)$/)])
      warn.mockRestore()
    })

    it('shown within the limit: never stalled', async () => {
      await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(9_000)
      h.homeRooms.markShown('anna::b.test')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(st().shown).toBe(true)
      expect(st().stalled).toBeFalsy()
    })

    it('a row not on screen is not watched; shown again, it gets a fresh limit', async () => {
      await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      h.homeRooms.noteView('anna::b.test', 'missing')
      await h.advance(5_000)
      h.homeRooms.showPrimary()
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS * 2)
      expect(st().stalled).toBeFalsy()
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS - 1)
      expect(st().stalled).toBeFalsy()
      await h.advance(1)
      expect(st().stalled).toBe(true)
      vi.restoreAllMocks()
    })

    it('a room that opens late (after the first limit) gets its own fresh limit to show', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      let answer = (): void => {}
      h.serverGates.set('b.test', new Promise<void>((r) => { answer = r }))
      const opening = h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(st().phase).toBe('error')
      await h.advance(3_000)
      answer()
      await opening
      expect(st().phase).toBe('open')
      h.homeRooms.noteView('anna::b.test', 'missing')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS - 1)
      expect(st().stalled).toBeFalsy()
      await h.advance(1)
      expect(st().stalled).toBe(true)
      vi.restoreAllMocks()
    })

    it('Home hidden (Settings, another page): the watch pauses, and starts afresh when Home is back', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      h.homeRooms.noteView('anna::b.test', 'missing')
      await h.advance(5_000)
      h.homeRooms.setPageVisible(false)
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS * 3)
      expect(st().stalled).toBeFalsy()
      h.homeRooms.setPageVisible(true)
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS - 1)
      expect(st().stalled).toBeFalsy()
      await h.advance(1)
      expect(st().stalled).toBe(true)
      vi.restoreAllMocks()
    })

    it('a stalled room that shows later clears by itself', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      h.homeRooms.noteView('anna::b.test', 'missing')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(st().stalled).toBe(true)
      await h.advance(3_000)
      h.homeRooms.markShown('anna::b.test')
      expect(st().stalled).toBe(false)
      expect(st().shown).toBe(true)
      vi.restoreAllMocks()
    })

    it('Retry on a stalled room builds it again from the start', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      h.homeRooms.noteView('anna::b.test', 'missing')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(st().stalled).toBe(true)
      const again = await h.homeRooms.retry('anna::b.test')
      expect(again?.phase).toBe('open')
      expect(again?.stalled).toBeFalsy()
      expect(h.rooms.length).toBe(2)
      expect(h.rooms[0].disposed).toBe(1)
      vi.restoreAllMocks()
    })

    it('Retry on a stalled room never pulls the window back from a row the person moved to', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      h.homeRooms.noteView('anna::b.test', 'missing')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(st().stalled).toBe(true)
      const retrying = h.homeRooms.retry('anna::b.test')
      // While the stalled room is being disposed, the person opens another row.
      const other = h.homeRooms.open(row('appa', 'c.test'), 'c.test')
      await retrying
      await other
      expect(h.homeRooms.store.getState().shown).toBe('appa::c.test')
      expect(h.homeRooms.store.getState().entries['anna::b.test']).toBeUndefined()
      vi.restoreAllMocks()
    })

    it('not certain (the view said a pane is there but looks empty, or said nothing): the slim bar, never the cover', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      h.homeRooms.noteView('anna::b.test', 'uncertain')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(st().quiet).toBe(true)
      expect(st().stalled).toBeFalsy()
      // It turns certain later: the cover; and back when not sure again.
      h.homeRooms.noteView('anna::b.test', 'missing')
      expect(st().stalled).toBe(true)
      expect(st().quiet).toBe(false)
      h.homeRooms.noteView('anna::b.test', 'uncertain')
      expect(st().quiet).toBe(true)
      expect(st().stalled).toBe(false)
      // Content appears: both go.
      h.homeRooms.markShown('anna::b.test')
      expect(st().quiet).toBe(false)
      expect(st().stalled).toBe(false)
      vi.restoreAllMocks()
    })

    it('the view said nothing at all: not certain either', async () => {
      vi.spyOn(console, 'warn').mockImplementation(() => {})
      await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
      await h.advance(HOME_ROOM_OPEN_TIMEOUT_MS)
      expect(st().quiet).toBe(true)
      expect(st().stalled).toBeFalsy()
      vi.restoreAllMocks()
    })
  })

  it('the room’s project list follows its server’s projects_changed; closing the room stops listening', async () => {
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    const fake = h.rooms[0]
    const handlers = h.projectsChanged.get('b.test')
    if (!handlers) throw new Error('no projects_changed handler on b.test')
    expect(handlers.size).toBe(1)
    const withWorktree = project('pb', 'anna', '/srv/anna')
    withWorktree.workspaces.push({ id: 'pb-wt', tabOrder: 1, worktreePath: '/srv/anna-wt' } as never)
    h.lists.set('b.test', [withWorktree])
    for (const fn of handlers) fn()
    await new Promise((r) => setTimeout(r, 0))
    expect(fake.input.projects.getState().projects[0].workspaces.map((w) => w.id)).toEqual(['pb-ws', 'pb-wt'])
    await h.homeRooms.close('anna::b.test')
    expect(handlers.size).toBe(0)
  })

  it('guard: the session ends while a room is still opening: no throw, no pinned agent tabs, no keep-alive; another server’s open room stays', async () => {
    await h.homeRooms.open(row('appa', 'c.test'), 'c.test')
    const other = h.homeRooms.store.getState().entries['appa::c.test']
    expect(other?.phase).toBe('open')
    let letGo: () => void = () => {}
    h.openGates.set('b.test', new Promise<void>((r) => (letGo = r)))
    const opening = h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    await vi.waitFor(() => expect(h.rooms.length).toBe(2))
    const fake = h.rooms[1]
    await h.homeRooms.onSessionEnded('b.test')
    expect(fake.disposed).toBe(1)
    const sentBefore = h.keepAlives.length
    letGo()
    await expect(opening).resolves.toBeTruthy()
    expect(fake.pinned).toEqual([])
    expect(h.keepAlives.length).toBe(sentBefore)
    expect(h.homeRooms.store.getState().entries['anna::b.test']).toBeUndefined()
    expect(h.homeRooms.store.getState().entries['appa::c.test']).toBe(other)
    expect(h.rooms[0].disposed).toBe(0)
  })

  it('guard: a project list still on its way when the room closes (its session ended) repairs no Home row', async () => {
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    const fake = h.rooms[0]
    const handlers = h.projectsChanged.get('b.test')
    if (!handlers) throw new Error('no projects_changed handler on b.test')
    let answer: (l: ProjectWithWorkspaces[]) => void = () => {}
    h.lists.set('b.test', new Promise<ProjectWithWorkspaces[]>((r) => (answer = r)) as never)
    for (const fn of handlers) fn()
    await h.homeRooms.onSessionEnded('b.test')
    expect(fake.disposed).toBe(1)
    answer([project('pb', 'Renamed by the old login', '/srv/anna')])
    await new Promise((r) => setTimeout(r, 0))
    expect(h.repairs).toEqual([])
  })

  it('agent rename live update: the room patches its agent from its server’s agent_identity_changed (no refetch) and repairs the Home row label', async () => {
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    const fake = h.rooms[0]
    const handlers = h.identityChanged.get('b.test')
    if (!handlers) throw new Error('no agent_identity_changed handler on b.test')
    expect(handlers.size).toBe(1)
    // A refetch would fail loudly: the list is gone.
    h.lists.set('b.test', new Error('must not refetch for a rename'))
    const ev: AgentIdentityChangedEvent = {
      kind: 'agent_identity_changed',
      projectId: 'pb',
      workspacePath: '/srv/anna',
      fields: ['displayName', 'name'],
      name: 'Anna Ops',
      displayName: 'Anna Ops',
      handle: 'anna',
      color: '#123456',
    }
    for (const fn of handlers) fn(ev)
    const p = fake.input.projects.getState().projects[0]
    expect(p.name).toBe('Anna Ops')
    expect(p.color).toBe('#123456')
    expect(h.repairs).toEqual([['b.test', ['Anna Ops']]])
    // Another server's agent: nothing changes.
    const before = fake.input.projects.getState().projects
    for (const fn of handlers) fn({ ...ev, projectId: 'someone-else', name: 'Nope' })
    expect(fake.input.projects.getState().projects).toBe(before)
    expect(h.repairs.length).toBe(1)
    // A rename is no picture change: the avatar cache is left alone.
    expect(h.avatarChanges).toEqual([])
    await h.homeRooms.close('anna::b.test')
    expect(handlers.size).toBe(0)
  })

  it('agent rename live update: a picture change refetches the room’s list', async () => {
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    const fake = h.rooms[0]
    const handlers = h.identityChanged.get('b.test')
    if (!handlers) throw new Error('no agent_identity_changed handler on b.test')
    const refreshed = project('pb', 'anna', '/srv/anna')
    ;(refreshed as unknown as { iconUrl: string }).iconUrl = 'data:image/png;base64,AAAA'
    h.lists.set('b.test', [refreshed])
    for (const fn of handlers) {
      fn({
        kind: 'agent_identity_changed',
        projectId: 'pb',
        workspacePath: '/srv/anna',
        fields: ['image'],
        name: 'anna',
        displayName: 'anna',
        handle: 'anna',
        color: '',
      })
    }
    await new Promise((r) => setTimeout(r, 0))
    expect((fake.input.projects.getState().projects[0] as unknown as { iconUrl: string }).iconUrl).toBe(
      'data:image/png;base64,AAAA',
    )
    // …and asks the Home avatar cache to refetch that row's picture.
    expect(h.avatarChanges).toEqual([['b.test', 'anna']])
  })

  it('a row whose agent is gone on that server is not-found', async () => {
    const entry = await h.homeRooms.open(row('ghost', 'b.test'), 'b.test')
    expect(entry.phase).toBe('not-found')
    expect(h.rooms.length).toBe(0)
  })

  it('closeAll disposes every room and shows the window’s own room', async () => {
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    await h.homeRooms.open(row('appa', 'c.test'), 'c.test')
    await h.homeRooms.closeAll()
    expect(h.rooms.map((r) => r.disposed)).toEqual([1, 1])
    expect(h.rooms.map((r) => r.sockets)).toEqual([0, 0])
    expect(h.homeRooms.store.getState()).toEqual({ entries: {}, shown: null })
    expect(Object.keys(h.tiers.store.getState().rooms)).toEqual([])
  })
})

// prd-home-seamless-0432 item 2 (Z6, Z7, Z29; T2.1): a top-switcher change
// keeps the rooms. Only the destination's rooms close; a shown one is
// promoted to the primary room.
describe('a window server switch keeps Home rooms (Z6/Z7)', () => {
  let h: ReturnType<typeof harness>
  beforeEach(async () => {
    h = harness()
    h.lists.set('b.test', [project('pb', 'anna', '/srv/anna')])
    h.lists.set('c.test', [project('pc', 'appa', '/srv/appa')])
    await h.homeRooms.open(row('appa', 'c.test'), 'c.test')
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
  })

  it('a same Home key (a session mint, an id-only re-key) disposes nothing and keeps `shown`', async () => {
    await h.homeRooms.onWindowHostChanged('local', 'local')
    await h.homeRooms.onWindowHostChanged('b.test', 'b.test')
    expect(h.rooms.map((r) => r.disposed)).toEqual([0, 0])
    expect(h.rooms.map((r) => r.sockets)).toEqual([1, 1])
    expect(h.homeRooms.store.getState().shown).toBe('anna::b.test')
    expect(Object.keys(h.homeRooms.store.getState().entries).sort()).toEqual(['anna::b.test', 'appa::c.test'])
    expect(h.promoted).toEqual([])
  })

  it('a switch to a third server keeps every room: same objects, same generation, same tier, same keep-alive', async () => {
    const before = h.homeRooms.store.getState()
    const keepAlivesBefore = h.intervals()
    await h.homeRooms.onWindowHostChanged('local', 'd.test')
    const after = h.homeRooms.store.getState()
    expect(after.shown).toBe('anna::b.test')
    expect(after.entries['anna::b.test']).toBe(before.entries['anna::b.test'])
    expect(after.entries['appa::c.test']).toBe(before.entries['appa::c.test'])
    expect(h.rooms.map((r) => [r.opened, r.disposed, r.sockets])).toEqual([
      [1, 0, 1],
      [1, 0, 1],
    ])
    expect(h.tiers.tier(h.rooms[1].room.key)).toBe('hot')
    expect(h.intervals()).toBe(keepAlivesBefore)
    expect(h.promoted).toEqual([])
  })

  it('a switch to C disposes only C’s room; the shown B room stays shown', async () => {
    await h.homeRooms.onWindowHostChanged('local', 'c.test')
    expect(h.rooms.map((r) => r.disposed)).toEqual([1, 0])
    expect(h.rooms.map((r) => r.sockets)).toEqual([0, 1])
    const s = h.homeRooms.store.getState()
    expect(Object.keys(s.entries)).toEqual(['anna::b.test'])
    expect(s.shown).toBe('anna::b.test')
    expect(Object.keys(h.tiers.store.getState().rooms)).toEqual([h.rooms[1].room.key])
    // C's room was hidden: nothing to promote.
    expect(h.promoted).toEqual([])
  })

  it('a switch to the shown room’s server promotes it (a pending primary select), then disposes it', async () => {
    await h.homeRooms.onWindowHostChanged('local', 'b.test')
    expect(h.promoted).toEqual([row('anna', 'b.test')])
    expect(h.rooms.map((r) => r.disposed)).toEqual([0, 1])
    const s = h.homeRooms.store.getState()
    expect(s.shown).toBe(null)
    expect(Object.keys(s.entries)).toEqual(['appa::c.test'])
  })

  it('a room still resolving on the destination is dropped too (the build stops)', async () => {
    h.lists.set('e.test', [project('pe', 'eve', '/srv/eve')])
    const pending = h.homeRooms.open(row('eve', 'e.test'), 'e.test')
    expect(h.homeRooms.store.getState().entries['eve::e.test']?.phase).toBe('resolving')
    await h.homeRooms.onWindowHostChanged('local', 'e.test')
    await pending
    expect(h.homeRooms.store.getState().entries['eve::e.test']).toBe(undefined)
    expect(h.rooms.length).toBe(2)
    expect(h.promoted).toEqual([row('eve', 'e.test')])
  })
})

describe('installWindowHostSwitch compares Home host keys (Z29)', () => {
  const d: ConnectHost = {
    id: 'id-d', label: 'D', hostname: 'd.test', port: 443, secure: true,
    username: 'anna', token: '', remember: false, lastConnectedAt: null,
  } as ConnectHost

  beforeEach(() => {
    useConnectHostStore.setState({ hosts: [d], activeHost: 'local' } as never)
    clearHostSelect()
  })

  it('fires the rooms with (prev, next) Home keys; a session mint and an id-only re-key pass the same key', () => {
    const calls: Array<[string, string]> = []
    const off = installWindowHostSwitch({
      onWindowHostChanged: async (prev, next) => {
        calls.push([prev, next])
      },
    })
    try {
      useConnectHostStore.getState().selectHost(d)
      expect(calls).toEqual([['local', 'd.test']])
      // Same server, session minted (tokenless → token).
      useConnectHostStore.setState({ activeHost: { ...d, token: 'tok' } } as never)
      expect(calls).toEqual([
        ['local', 'd.test'],
        ['d.test', 'd.test'],
      ])
      // The same saved server re-added under a new client id.
      useConnectHostStore.setState({ activeHost: { ...d, id: 'id-d2', token: 'tok' } } as never)
      expect(calls).toEqual([
        ['local', 'd.test'],
        ['d.test', 'd.test'],
        ['d.test', 'd.test'],
      ])
    } finally {
      off()
    }
  })

  it('with the real manager: a mint on the window server keeps a room on that server’s alias; promotion carries the switcher id', async () => {
    const h = harness()
    h.lists.set('d.test', [project('pd', 'dora', '/srv/dora')])
    h.lists.set('b.test', [project('pb', 'anna', '/srv/anna')])
    await h.homeRooms.open(row('anna', 'b.test'), 'b.test')
    const off = installWindowHostSwitch(h.homeRooms)
    try {
      useConnectHostStore.getState().selectHost(d)
      useConnectHostStore.setState({ activeHost: { ...d, token: 'tok' } } as never)
      await new Promise((r) => setTimeout(r, 0))
      expect(h.rooms.map((r) => r.disposed)).toEqual([0])
      expect(h.homeRooms.store.getState().shown).toBe('anna::b.test')
    } finally {
      off()
    }
  })
})

describe('the production promote dep (Z29): requestHostSelect keyed by the switcher id', () => {
  it('names the server the window is on now; the projects restore takes it for that host only', () => {
    clearHostSelect()
    const b: ConnectHost = {
      id: 'id-b', label: 'B', hostname: 'b.test', port: 443, secure: true,
      username: 'anna', token: 'tok', remember: false, lastConnectedAt: null,
    } as ConnectHost
    useConnectHostStore.setState({ hosts: [b], activeHost: b } as never)
    promoteToPrimary(row('anna', 'b.test'))
    const pending = peekHostSelect()
    if (!pending) throw new Error('no pending select')
    expect(pending.hostId).toBe('id-b')
    expect(pending.row).toEqual(row('anna', 'b.test'))
    const list = [{ id: 'pb', handle: 'anna', name: 'anna' }]
    expect(takeHostSelect('local', list)).toBe(null)
    expect(takeHostSelect(b, list)?.workspace).toEqual(list[0])
    expect(peekHostSelect()).toBe(null)
  })
})
