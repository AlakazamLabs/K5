// @vitest-environment jsdom
//
// Home's status poll asks the servers of every group: one check per server
// per 30 s however many groups and rows it holds, the first ones spread
// out, an unanswering server no more often than before, a server you are
// signed out of never, and nothing new on a group switch.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render } from '@testing-library/react'

const pool = vi.hoisted(() => ({
  calls: [] as Array<{ key: string; at: number }>,
  offline: new Set<string>(),
  streak: new Map<string, number>(),
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/host-pool-instance', async (orig) => {
  const real = await orig<typeof import('@/lib/host-pool-instance')>()
  const hostPool = Object.create(real.hostPool) as typeof real.hostPool
  hostPool.check = vi.fn(async (key: string) => {
    pool.calls.push({ key, at: Date.now() })
    if (!pool.offline.has(key)) return { reach: 'live', offlineStreak: 0 } as never
    const streak = (pool.streak.get(key) ?? 0) + 1
    pool.streak.set(key, streak)
    return { reach: 'offline', offlineStreak: streak } as never
  })
  return { ...real, hostPool }
})

import { useHomeGroupsStatusPoll } from './home-room'
import { usePageViewStore } from '@/stores/page-view'
import { useHomesStore, type Home } from '@/stores/homes'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const server = (id: string, token = 'tok'): ConnectHost =>
  ({ id, label: id.toUpperCase(), hostname: `${id}.example.k2.dev`, port: 443, secure: true, token, remember: false, lastConnectedAt: null, username: 'alice' }) as ConnectHost
const row = (handle: string, host: string) => ({ address: `${handle}::${host}.example.k2.dev`, workspaceId: null, label: handle })

/** Five groups on four servers (a, b, c, d), the connected one local. */
const GROUPS: Home[] = [
  { id: 'g1', name: 'One', rows: [row('ann', 'a'), row('bob', 'b'), row('bea', 'b')] },
  { id: 'g2', name: 'Two', rows: [row('bill', 'b'), row('cat', 'c')] },
  { id: 'g3', name: 'Three', rows: [row('cy', 'c')] },
  { id: 'g4', name: 'Four', rows: [row('dan', 'd')] },
  { id: 'g5', name: 'Five', rows: [row('al', 'a'), row('dot', 'd')] },
]

function Poll(): null {
  useHomeGroupsStatusPoll()
  return null
}

/** Asks of Home's servers (the window's own is asked too, first, for which
 *  server it is). */
const count = (): number => pool.calls.filter((c) => c.key !== 'local').length
const countOf = (host: string): number => pool.calls.filter((c) => c.key === `${host}.example.k2.dev`).length

beforeEach(() => {
  vi.useFakeTimers()
  // Home in front: its own pace (away from Home: lib/needs-you).
  usePageViewStore.setState({ page: 'home' } as never)
  pool.calls = []
  pool.offline.clear()
  pool.streak.clear()
  useConnectHostStore.setState({ activeHost: 'local', connectionStatus: 'connected', hosts: ['a', 'b', 'c', 'd'].map((id) => server(id)) } as never)
  useHomesStore.setState({ homes: GROUPS, selectedId: 'g1' } as never)
})

afterEach(() => {
  cleanup()
  vi.useRealTimers()
})

describe('Home: the status poll', () => {
  it('guard: every group’s servers, once each per 30 s, spread at the start; a group switch asks nothing new', async () => {
    render(<Poll />)
    await vi.advanceTimersByTimeAsync(0)
    // The window's own server at once, the group shown's servers spread
    // after it.
    expect(pool.calls.map((c) => c.key)).toEqual(['local'])
    await vi.advanceTimersByTimeAsync(1_000)
    expect(count()).toBe(4)
    expect(new Set(pool.calls.filter((c) => c.key !== 'local').map((c) => c.at)).size).toBe(4)
    await vi.advanceTimersByTimeAsync(60_000)
    // 61 s: each of the 4 servers three times (at its start, 30 s and 60 s on).
    expect([count(), countOf('a'), countOf('b'), countOf('c'), countOf('d')]).toEqual([12, 3, 3, 3, 3])
    const before = count()
    useHomesStore.getState().selectHome('g2')
    await vi.advanceTimersByTimeAsync(1_000)
    useHomesStore.getState().selectHome('g4')
    await vi.advanceTimersByTimeAsync(1_000)
    expect(count()).toBe(before)
  })

  it('guard: a server that doesn’t answer is asked as before (5 s, 15 s, then every 30 s), no more', async () => {
    pool.offline.add('d.example.k2.dev')
    render(<Poll />)
    await vi.advanceTimersByTimeAsync(61_000)
    const at = pool.calls.filter((c) => c.key === 'd.example.k2.dev').map((c) => c.at)
    const gaps = at.slice(1).map((t, i) => t - at[i])
    expect(gaps).toEqual([5_000, 15_000, 30_000])
  })

  it('guard: a server you are signed out of is never asked', async () => {
    useConnectHostStore.setState({ hosts: [server('a'), server('b'), server('c'), server('d', '')] } as never)
    render(<Poll />)
    await vi.advanceTimersByTimeAsync(61_000)
    expect(countOf('d')).toBe(0)
    expect(count()).toBe(9)
  })
})
