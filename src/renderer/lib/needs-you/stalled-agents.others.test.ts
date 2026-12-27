// @vitest-environment jsdom
//
// The agents that need you on the other servers: only what Home's own
// checks already brought into the pool, read and never asked for, and only
// agents with a Home row there. The login and role rules, each server once
// (never the window's own under a second key), a summary that stands about
// three of Home's polls and then leaves by itself, never a card, never an
// agent the summary no longer names, nothing on the web page.

import { act, renderHook } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { stalledAgentsOf, unknownStalledIds, useStalledAgents, type StalledInputs } from './stalled-agents'
import { answerStandsMs } from './pace'
import { usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'

const SUMMARY_STANDS_MS = answerStandsMs(true)
import type { PresenceActivity } from '@/lib/home-status'
import type { ConnectHost } from '@/stores/connect-host'
import { useConnectHostStore } from '@/stores/connect-host'
import { useHomesStore } from '@/stores/homes'
import { useProjectsStore } from '@/stores/projects'
import { hostPool } from '@/lib/host-pool-instance'
import type { HostEntry } from '@/lib/host-pool'

const NOW = 10_000_000
const B = 'b.example.k2.dev'
const C = 'c.example.k2.dev'
const W = 'w.example.k2.dev'
const host = (id: string, hostname: string, token = `tok-${id}`): ConnectHost =>
  ({ id, label: `Box ${id.toUpperCase()}`, hostname, port: 443, secure: true, username: 'alice', token, remember: false, lastConnectedAt: null }) as ConnectHost

const waits = (workspaceId: string, since?: number, on: 'permission' | 'question' = 'permission'): PresenceActivity => ({
  workspaceId,
  status: 'permission',
  display: 'waiting',
  counts: { waiting: 1 },
  live: true,
  busy: false,
  ...(since !== undefined ? { waitsOnPerson: { by: 'lead' as const, on, since, confirmed: true } } : {}),
})
const working = (workspaceId: string, extra: Partial<PresenceActivity> = {}): PresenceActivity => ({ workspaceId, status: 'working', display: 'working', counts: { working: 1 }, live: true, busy: true, ...extra })

const entry = (instanceId: string, activity: PresenceActivity[], over: Partial<HostEntry> = {}): HostEntry =>
  ({ saved: true, reach: 'live', auth: 'ok', authNote: null, role: 'member', presence: [], activity, activityAt: NOW, boot: { instanceId, features: [] }, offlineStreak: 0, ...over }) as unknown as HostEntry

const rowsOf = (...rows: Array<[string, string, string | null, string]>) => [{ id: 'g1', name: 'Studio', rows: rows.map(([handle, h, workspaceId, label]) => ({ address: `${handle}::${h}`, workspaceId, label })) }] as never

function inputs(over: Partial<StalledInputs> = {}): StalledInputs {
  return {
    now: NOW,
    activeHost: 'local',
    hosts: [host('b', B), host('c', C)],
    restrictedHosts: [],
    projects: [],
    activity: { rows: new Map(), workspaces: new Map() },
    homes: rowsOf(['bee', B, 'rb', 'Bee'], ['cat', C, 'rc', 'Cat']),
    selectedId: 'g1',
    entries: { local: entry('inst-here', []), [B]: entry('inst-b', [waits('rb', 3_000)]), [C]: entry('inst-c', [working('rc')]) },
    authIsForLogin: () => true,
    web: false,
    homeInFront: true,
    names: () => null,
    ...over,
  }
}
const keys = (i: StalledInputs) => stalledAgentsOf(i).map((a) => a.key)

describe('the other servers: who needs you, from what Home’s checks brought', () => {
  it('guard: an agent with a Home row whose terminal waits there: name, picture and group from its row, since and what for from the summary', () => {
    expect(stalledAgentsOf(inputs({ entries: { local: entry('inst-here', []), [B]: entry('inst-b', [waits('rb', 3_000, 'question')]) } }))).toEqual([
      {
        key: `${B}|rb`,
        hostKey: B,
        projectId: 'rb',
        name: 'Bee',
        path: null,
        serverLabel: 'Box B',
        avatar: { color: null, iconUrl: null, address: `bee::${B}` },
        homeGroup: 'g1',
        since: 3_000,
        on: 'question',
        session: null,
      },
    ])
  })

  it('guard: an agent of a Home server with no Home row: named from that server’s list once it is read', () => {
    const i = inputs({ entries: { local: entry('inst-here', []), [B]: entry('inst-b', [waits('rz', 1)]) } })
    expect(keys(i)).toEqual([])
    expect(unknownStalledIds(i)).toEqual([{ hostKey: B, ids: ['rz'], at: NOW }])
    const named = inputs({ entries: i.entries, names: (k) => (k === B ? { rz: { name: 'Zed', path: '/srv/zed' } } : null) })
    expect(stalledAgentsOf(named).map((a) => [a.name, a.path, a.homeGroup, a.avatar.address])).toEqual([['Zed', '/srv/zed', null, null]])
    expect(unknownStalledIds(named)).toEqual([])
  })

  it('guard: the window’s own login ended: nothing at all, of any server', () => {
    const own = host('w', W, '')
    expect(keys(inputs({ activeHost: own, hosts: [own, host('b', B)], entries: { [W]: entry('inst-w', []), [B]: entry('inst-b', [waits('rb', 1)]) } }))).toEqual([])
    const temp = host('w', W)
    expect(keys(inputs({ activeHost: temp, hosts: [temp, host('b', B)], restrictedHosts: ['w'], entries: { [W]: entry('inst-w', []), [B]: entry('inst-b', [waits('rb', 1)]) } }))).toEqual([])
  })

  it('guard: away from Home a summary stands three of its once-a-minute asks', () => {
    const at = (age: number) => keys(inputs({ homeInFront: false, now: NOW + age }))
    expect(at(answerStandsMs(true) + 1)).toEqual([`${B}|rb`])
    expect(at(answerStandsMs(false))).toEqual([`${B}|rb`])
    expect(at(answerStandsMs(false) + 1)).toEqual([])
  })

  it('guard: a row synced without its id is matched through the summary’s list by its handle', () => {
    const i = inputs({
      homes: rowsOf(['bee', B, null, 'Bee']),
      entries: { local: entry('inst-here', []), [B]: entry('inst-b', [waits('rb', 1)], { presence: [{ workspaceId: 'rb', handle: 'bee', name: 'Bee', path: '/w/bee', count: 0, people: [] }] as never }) },
    })
    expect(keys(i)).toEqual([`${B}|rb`])
  })

  it('guard: cards waiting on you are no row (the summary’s waiting count)', () => {
    expect(keys(inputs({ entries: { local: entry('inst-here', []), [B]: entry('inst-b', [working('rb', { waiting: 3, unread: 2 })]) } }))).toEqual([])
  })

  it('guard: an agent the summary doesn’t name (hidden from this login, or access taken away) changes nothing', () => {
    expect(keys(inputs({ entries: { local: entry('inst-here', []), [B]: entry('inst-b', []) } }))).toEqual([])
  })

  it('guard: a login that may not open agents there (a viewer, voice and chat only) shows none', () => {
    expect(keys(inputs({ entries: { local: entry('inst-here', []), [B]: entry('inst-b', [waits('rb', 1)], { role: 'viewer' }) } }))).toEqual([])
  })

  it('guard: the web page shows no other server', () => {
    expect(keys(inputs({ web: true }))).toEqual([])
  })

  it('guard: the same server saved twice counts once; a signed-out first key leaves the usable second one', () => {
    const twice = (hosts: ConnectHost[]) =>
      keys(
        inputs({
          hosts,
          homes: rowsOf(['bee', B, 'rb', 'Bee'], ['bee', C, 'rb', 'Bee']),
          entries: { local: entry('inst-here', []), [B]: entry('inst-x', [waits('rb', 1)]), [C]: entry('inst-x', [waits('rb', 1)]) },
        }),
      )
    expect(twice([host('b', B), host('c', C)])).toEqual([`${B}|rb`])
    expect(twice([host('b', B, ''), host('c', C)])).toEqual([`${C}|rb`])
  })

  it('guard: the window’s own server under another key is never counted twice; while which server it is isn’t known, other keys wait', () => {
    const own = host('w', W)
    const base = { activeHost: own, hosts: [own, host('b', B)], homes: rowsOf(['bee', 'local', 'rb', 'Bee'], ['bee', B, 'rb', 'Bee']) }
    // This computer is the window's server: same instance.
    expect(keys(inputs({ ...base, entries: { [W]: entry('inst-w', []), local: entry('inst-w', [waits('rb', 1)]), [B]: entry('inst-b', [waits('rb', 1)]) } }))).toEqual([`${B}|rb`])
    // Before Home has ever checked the window's server: nothing of the others.
    expect(keys(inputs({ ...base, entries: { local: entry('inst-w', [waits('rb', 1)]), [B]: entry('inst-b', [waits('rb', 1)]) } }))).toEqual([])
  })

  it('guard: a server that answered without an instance id (an older one) is a server of its own, and counts', () => {
    const old = (over: Partial<HostEntry> = {}) => entry('x', [waits('rb', 1)], { boot: { instanceId: null, features: [] }, ...over } as never)
    expect(keys(inputs({ entries: { local: entry('inst-here', []), [B]: old() } }))).toEqual([`${B}|rb`])
    // The window's own older server without an id: the others still show.
    expect(keys(inputs({ entries: { local: entry('x', [], { boot: { instanceId: null, features: [] } } as never), [B]: entry('inst-b', [waits('rb', 1)]) } }))).toEqual([`${B}|rb`])
    // One that hasn't answered yet (no /boot-status) waits.
    expect(keys(inputs({ entries: { local: entry('inst-here', []), [B]: entry('x', [waits('rb', 1)], { boot: null } as never) } }))).toEqual([])
  })

  it('guard: two logins in a row: Alice’s rows go the moment the login changes; Bob’s come with his own summary', () => {
    expect(keys(inputs())).toEqual([`${B}|rb`])
    const bobHosts = [host('b', B, 'tok-bob'), host('c', C)]
    expect(keys(inputs({ hosts: bobHosts, entries: { local: entry('inst-here', []), [B]: entry('inst-b', [], { activity: null, activityAt: null } as never) } }))).toEqual([])
    expect(keys(inputs({ hosts: bobHosts, entries: { local: entry('inst-here', []), [B]: entry('inst-b', [waits('rb', 9)]) } }))).toEqual([`${B}|rb`])
  })

  it('guard: signed out, kicked, a temporary password, or the server removed: its rows go', () => {
    const with_ = (over: Partial<HostEntry>) => ({ local: entry('inst-here', []), [B]: entry('inst-b', [waits('rb', 1)], over) })
    expect(keys(inputs({ hosts: [host('b', B, ''), host('c', C)] }))).toEqual([])
    expect(keys(inputs({ restrictedHosts: ['b'] }))).toEqual([])
    expect(keys(inputs({ entries: with_({ auth: 'kicked' }) }))).toEqual([])
    expect(keys(inputs({ entries: with_({ auth: 'signin-required' }) }))).toEqual([])
    expect(keys(inputs({ entries: with_({ auth: 'rotate-required' }) }))).toEqual([])
    expect(keys(inputs({ hosts: [host('c', C)] }))).toEqual([])
    // A word the pool wrote about an earlier login is not about this one.
    expect(keys(inputs({ entries: with_({ auth: 'signin-required' }), authIsForLogin: () => false }))).toEqual([`${B}|rb`])
  })

  it('guard: a summary stands about three of Home’s polls: not after; never one without a time or from the future', () => {
    const at = (activityAt: unknown, now = NOW) => keys(inputs({ now, entries: { local: entry('inst-here', []), [B]: entry('inst-b', [waits('rb', 1)], { activityAt } as never) } }))
    expect(at(NOW - SUMMARY_STANDS_MS)).toEqual([`${B}|rb`])
    expect(at(NOW - SUMMARY_STANDS_MS - 1)).toEqual([])
    expect(at(null)).toEqual([])
    expect(at(Number.NaN)).toEqual([])
    expect(at(NOW + 60_000)).toEqual([])
    expect(at(NOW + 1_000)).toEqual([`${B}|rb`])
  })

  it('guard: longest wait first across servers, those without a time after them', () => {
    const i = inputs({ entries: { local: entry('inst-here', []), [B]: entry('inst-b', [waits('rb')]), [C]: entry('inst-c', [waits('rc', 5)]) } })
    expect(keys(i)).toEqual([`${C}|rc`, `${B}|rb`])
  })
})

describe('a row leaves by itself', () => {
  afterEach(() => vi.useRealTimers())

  it('guard: 90 s pass with no store change: the row is gone; nothing to leave, no timer', () => {
    vi.useFakeTimers()
    vi.setSystemTime(NOW)
    useConnectHostStore.setState({ activeHost: 'local', hosts: [host('b', B)], restrictedHosts: [] } as never)
    useProjectsStore.setState({ projects: [] } as never)
    useHomesStore.setState({ homes: rowsOf(['bee', B, 'rb', 'Bee']), selectedId: 'g1' } as never)
    usePageViewStore.setState({ page: 'home' } as never)
    useSettingsStore.setState({ settingsOpen: false } as never)
    hostPool.store.setState({ entries: { local: entry('inst-here', []), [B]: entry('inst-b', [waits('rb', 1)]) } })
    const { result, unmount } = renderHook(() => useStalledAgents())
    expect(result.current.map((a) => a.key)).toEqual([`${B}|rb`])
    act(() => vi.advanceTimersByTime(SUMMARY_STANDS_MS - 1_000))
    expect(result.current).toHaveLength(1)
    act(() => vi.advanceTimersByTime(2_000))
    expect(result.current).toEqual([])
    expect(vi.getTimerCount()).toBe(0)
    unmount()
  })
})
