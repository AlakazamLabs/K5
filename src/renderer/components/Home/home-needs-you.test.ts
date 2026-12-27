// Who needs you in Home, for the hidden sidebar's edge line and its tip
// (home-needs-you.ts): every way an agent that needs you could be missed.
// Plain store values in, names out; no request, no poll.

import { describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { homeNeedsYou, homeNeedsYouNames } from './home-needs-you'
import type { Home, HomeRow } from '@/stores/homes'

const HOST_B = 'b.example.k2.dev'
const boxB = { id: 'b', label: 'Box B', hostname: HOST_B, port: 443, secure: true, token: 'tok', username: 'alice', remember: false, lastConnectedAt: null }

const row = (address: string, label: string, workspaceId: string | null = null): HomeRow => ({ address, workspaceId, label })
const docs = row('docs::local', 'docs', 'pd')
const bee = row(`bee::${HOST_B}`, 'Bee', 'rb')

const project = { id: 'pd', name: 'docs', path: '/w/docs', handle: 'docs', color: '#888888', iconUrl: null, workspaces: [] }

const waitingRollup = {
  projectId: 'pd',
  workspacePath: null,
  display: 'waiting',
  counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 },
  since: null,
}
const activityOf = (waiting: boolean, answeredAt: unknown = 1) => ({
  answeredAt,
  supported: true,
  instanceId: null,
  seq: 1,
  skewMs: 0,
  rows: new Map(),
  workspaces: new Map(waiting ? [['p:pd', waitingRollup]] : []),
  unseenDone: new Map(),
})
const cardsOn = (projectId: string) => ({
  byKey: { [`thread:c-${projectId}`]: { kind: 'thread', id: `c-${projectId}`, projectId, lastReadSeq: 0, lastSeq: 1, unread: 0, waiting: 1, muted: false, mutedUntil: null } },
})

/** Box B's summary: Bee waiting (by its activity), or only cards of it. */
const beeWaits = { workspaceId: 'rb', status: 'permission', display: 'waiting', live: true, busy: false, counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 } }
const beeCards = { workspaceId: 'rb', status: 'working', display: 'idle', live: true, busy: false, counts: { working: 0, monitoring: 0, waiting: 0, unverifiable: 0, idle: 1 }, waiting: 2, unread: 0 }
const entryB = (patch: Record<string, unknown> = {}) => ({
  [HOST_B]: {
    hostKey: HOST_B,
    saved: true,
    hostId: 'b',
    reach: 'live',
    boot: { phase: 'ready', ready: true, version: '0.47.7', protocol: 1, instanceId: 'box-b', features: ['activity-live-busy', 'agent-unread-tickets-v1'], view: 'full', at: 1 },
    auth: 'ok',
    authNote: null,
    role: 'member',
    presence: [{ workspaceId: 'rb', handle: 'bee', name: 'Bee', path: '/w/bee', count: 0, people: [] }],
    activity: [beeWaits],
    activityAt: 1,
    offlineStreak: 0,
    checkedAt: 1,
    ...patch,
  },
})

interface Scene {
  homes: Home[]
  activeHost?: unknown
  restrictedHosts?: string[]
  selectedId?: string
  connectionStatus?: string
  activity?: ReturnType<typeof activityOf>
  unread?: { byKey: Record<string, unknown> }
  entries?: Record<string, unknown>
  hosts?: unknown[]
  now?: number
}

/** The names, from a scene (both the group list and the group shown). */
function names(s: Scene): string {
  const selectedId = s.selectedId ?? s.homes[0].id
  const inputs = {
    homes: s.homes,
    selectedId,
    home: s.homes.find((h) => h.id === selectedId),
    connect: { activeHost: s.activeHost ?? 'local', hosts: s.hosts ?? [boxB], connectionStatus: s.connectionStatus ?? 'connected', restrictedHosts: s.restrictedHosts },
    projects: [project],
    activity: s.activity ?? activityOf(false),
    entries: s.entries ?? {},
    rooms: {},
    grok: {},
    unread: s.unread ?? { byKey: {} },
    now: s.now ?? 1,
  }
  return homeNeedsYouNames(inputs as never).join(', ')
}

const group = (id: string, name: string, rows: HomeRow[]): Home => ({ id, name, rows })

describe('Home: who needs you, another server’s agent', () => {
  it('guard: named while its server says it waits, by its activity; cards waiting on you name nobody', () => {
    expect(names({ homes: [group('g1', 'Bakery', [bee])], entries: entryB() })).toBe('Bee')
    expect(names({ homes: [group('g1', 'Bakery', [bee])], entries: entryB({ activity: [beeCards] }) })).toBe('')
  })

  it('guard: its server dropping out of reach keeps what it last said; back, the server’s word again', () => {
    const homes = [group('g1', 'Bakery', [bee])]
    expect(names({ homes, entries: entryB({ reach: 'offline' }) })).toBe('Bee')
    expect(names({ homes, entries: entryB({ reach: 'starting' }) })).toBe('Bee')
    expect(names({ homes, entries: entryB({ reach: 'offline', activity: [beeCards] }) })).toBe('')
    // Back, and answered meanwhile.
    expect(names({ homes, entries: entryB({ activity: [] }) })).toBe('')
  })

  const minute = 60_000
  const day = 24 * 60 * minute

  it('guard: a day after its last word about activity, what it said goes; a new word counts at once', () => {
    const homes = [group('g1', 'Bakery', [bee])]
    const lastWord = 1_000_000
    const offline = entryB({ reach: 'offline', activityAt: lastWord })
    expect(names({ homes, entries: offline, now: lastWord + day - minute })).toBe('Bee')
    expect(names({ homes, entries: offline, now: lastWord + day })).toBe('')
    expect(names({ homes, entries: offline, now: lastWord + 3 * day })).toBe('')
    // A new summary: the server's word at once.
    const now = lastWord + 3 * day
    expect(names({ homes, entries: entryB({ activityAt: now }), now })).toBe('Bee')
    expect(names({ homes, entries: entryB({ activityAt: now, activity: [] }), now })).toBe('')
  })

  it('guard: a server stuck starting for 25 h answers /boot-status all along: that is no word about activity, and it goes', () => {
    const homes = [group('g1', 'Bakery', [bee])]
    const lastWord = 1_000_000
    const now = lastWord + 25 * 60 * minute
    const starting = entryB({ reach: 'starting', activityAt: lastWord, boot: { ...entryB()[HOST_B].boot, ready: false, phase: 'starting', at: now - 30_000 } })
    expect(names({ homes, entries: starting, now })).toBe('')
  })

  it('guard: this window’s server answering only /boot-status for 25 h (its socket down): its last activity goes', () => {
    const homes = [group('g1', 'Studio', [docs])]
    const lastWord = 1_000_000
    const now = lastWord + 25 * 60 * minute
    const local = { local: { ...entryB()[HOST_B], hostKey: 'local', reach: 'live', boot: { ...entryB()[HOST_B].boot, at: now - 30_000 } } }
    expect(names({ homes, activity: activityOf(true, lastWord), connectionStatus: 'connecting', entries: local, now: lastWord + day - minute })).toBe('docs')
    expect(names({ homes, activity: activityOf(true, lastWord), connectionStatus: 'connecting', entries: local, now })).toBe('')
    // Connected again: its live word, at once.
    expect(names({ homes, activity: activityOf(true, now), connectionStatus: 'connected', entries: local, now })).toBe('docs')
  })

  it('guard: a last word with no time, a time that isn’t a number, or one from the future is not kept', () => {
    const homes = [group('g1', 'Bakery', [bee])]
    const now = 10 * day
    // Its /boot-status answered just now: no word about activity either.
    const boot = { ...entryB()[HOST_B].boot, at: now }
    for (const activityAt of [undefined, null, 'yesterday', Number.NaN, now + 60 * minute])
      expect(names({ homes, entries: entryB({ reach: 'offline', boot, activityAt }), now }), String(activityAt)).toBe('')
    // A clock a little ahead still counts.
    expect(names({ homes, entries: entryB({ reach: 'offline', boot, activityAt: now + minute }), now })).toBe('Bee')
    // The same for this window's server.
    const docsHome = [group('g1', 'Studio', [docs])]
    expect(names({ homes: docsHome, activity: activityOf(true, null), connectionStatus: 'connecting', now })).toBe('')
    expect(names({ homes: docsHome, activity: activityOf(true, now + 60 * minute), connectionStatus: 'connecting', now })).toBe('')
  })

  it('guard: signing out of its server, losing access there or removing it ends it', () => {
    const homes = [group('g1', 'Bakery', [bee])]
    expect(names({ homes, entries: entryB({ reach: 'offline' }), hosts: [{ ...boxB, token: '' }] })).toBe('')
    expect(names({ homes, entries: entryB({ reach: 'offline', role: 'voice_chat' }) })).toBe('')
    expect(names({ homes, entries: entryB({ reach: 'offline' }), hosts: [] })).toBe('')
  })

  it('guard: nothing before its server’s summary has come (nobody can know yet)', () => {
    const homes = [group('g1', 'Bakery', [bee])]
    expect(names({ homes, entries: {} })).toBe('')
    expect(names({ homes, entries: entryB({ reach: 'unknown', presence: null, activity: null }) })).toBe('')
  })

  it('guard: an older server that sends no waiting counts: its activity still says it', () => {
    const homes = [group('g1', 'Bakery', [bee])]
    const older = { features: [] as string[] }
    expect(names({ homes, entries: entryB({ boot: { ...entryB()[HOST_B].boot, ...older } }) })).toBe('Bee')
    expect(names({ homes, entries: entryB({ boot: { ...entryB()[HOST_B].boot, ...older }, activity: [{ ...beeCards }] }) })).toBe('')
  })

  it('guard: a row kept by its address only, or with an id from before, is matched by its handle', () => {
    expect(names({ homes: [group('g1', 'Bakery', [row(`bee::${HOST_B}`, 'Bee', null)])], entries: entryB() })).toBe('Bee')
    expect(names({ homes: [group('g1', 'Bakery', [row(`bee::${HOST_B}`, 'Bee', 'old-id')])], entries: entryB() })).toBe('Bee')
  })
})

describe('Home: who needs you, every group', () => {
  it('guard: an agent in a group other than the one shown is named, with its group', () => {
    const homes = [group('g1', 'Studio', [docs]), group('g2', 'Bakery', [bee])]
    expect(names({ homes, entries: entryB() })).toBe('Bee (in Bakery)')
  })

  it('guard: the other groups holding somebody who needs you are marked; the group shown never is', () => {
    const homes = [group('g1', 'Studio', [docs]), group('g2', 'Bakery', [bee]), group('g3', 'Garden', [bee])]
    const inputs = (selectedId: string) =>
      ({
        homes,
        selectedId,
        connect: { activeHost: 'local', hosts: [boxB], connectionStatus: 'connected' },
        projects: [project],
        activity: activityOf(false),
        entries: entryB(),
        rooms: {},
        grok: {},
        unread: { byKey: {} },
      }) as never
    expect(homeNeedsYou(inputs('g1')).groups).toEqual(['g2', 'g3'])
    expect(homeNeedsYou(inputs('g2')).groups).toEqual(['g3'])
    expect(homeNeedsYou(inputs('g2')).names).toEqual(['Bee'])
  })

  it('guard: the group shown first, each agent once, in the group shown when it is in both', () => {
    const homes = [group('g1', 'Bakery', [bee]), group('g2', 'Studio', [docs, bee])]
    expect(names({ homes, selectedId: 'g2', entries: entryB(), activity: activityOf(true) })).toBe('docs, Bee')
    expect(names({ homes, selectedId: 'g1', entries: entryB(), activity: activityOf(true) })).toBe('Bee, docs (in Studio)')
  })
})

describe('Home: who needs you, this server’s agent', () => {
  const homes = [group('g1', 'Studio', [docs])]
  it('guard: named by its activity; cards waiting on you name nobody', () => {
    expect(names({ homes, activity: activityOf(true) })).toBe('docs')
    expect(names({ homes, unread: cardsOn('pd') })).toBe('')
    expect(names({ homes })).toBe('')
  })

  it('guard: kept while the connection is reconnecting, as the Server view keeps it', () => {
    expect(names({ homes, activity: activityOf(true), connectionStatus: 'offline' })).toBe('docs')
    expect(names({ homes, unread: cardsOn('pd'), connectionStatus: 'connecting' })).toBe('')
    expect(names({ homes, activity: activityOf(true), connectionStatus: 'connected' })).toBe('docs')
  })

  it('guard: an agent of this server that isn’t in Home isn’t named', () => {
    expect(names({ homes: [group('g1', 'Studio', [])], activity: activityOf(true) })).toBe('')
  })
})

describe('Home: who needs you, the window’s server signed in or not', () => {
  // The window connected to Box B itself; docs is one of its agents.
  const onB = row(`docs::${HOST_B}`, 'docs', 'pd')
  const homes = [group('g1', 'Studio', [onB])]
  it('guard: its session ended (expired while connected): its agents’ last activity and cards count for nothing', () => {
    expect(names({ homes, activeHost: boxB, activity: activityOf(true) })).toBe('docs')
    expect(names({ homes, activeHost: { ...boxB, token: '' }, activity: activityOf(true), connectionStatus: 'connecting' })).toBe('')
    expect(names({ homes, activeHost: { ...boxB, token: '' }, unread: cardsOn('pd'), connectionStatus: 'connecting' })).toBe('')
    // A temporary password's restricted session isn't a login either.
    expect(names({ homes, activeHost: boxB, restrictedHosts: ['b'], activity: activityOf(true) })).toBe('')
  })
})
