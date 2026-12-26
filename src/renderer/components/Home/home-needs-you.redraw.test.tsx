// @vitest-environment jsdom
//
// Home's needs-you line costs nothing while nothing it shows changes: one
// string from the stores, so a change on an agent nobody waits for redraws
// no edge and no group bar.

import { afterEach, describe, expect, it, vi } from 'vitest'
import { act, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { useHomeGroupsNeedingYou, useHomeNeedsYouNames } from './home-needs-you'
import { useHomesStore } from '@/stores/homes'
import { useProjectsStore } from '@/stores/projects'
import { useConnectHostStore } from '@/stores/connect-host'
import { __seedActivityForTests } from '@/stores/activity'
import { primaryScope } from '@/kessel/server-scope'
import { hostPool } from '@/lib/host-pool-instance'

const rollup = (projectId: string, path: string, display: 'waiting' | 'working' | 'idle') => ({
  projectId,
  workspacePath: path,
  display,
  counts: { working: display === 'working' ? 1 : 0, monitoring: 0, waiting: display === 'waiting' ? 1 : 0, unverifiable: 0, idle: display === 'idle' ? 1 : 0 },
  since: null,
})

describe('Home: who needs you, redraws', () => {
  it('guard: a change on an agent nobody waits for redraws nothing; one that starts waiting redraws once', () => {
    const ws = (id: string, name: string) => ({ id, name, path: `/w/${name}`, handle: name, color: '#888888', iconUrl: null, workspaces: [] })
    useConnectHostStore.setState({ activeHost: 'local', connectionStatus: 'connected' })
    useProjectsStore.setState({ projects: [ws('pa', 'atlas'), ws('pd', 'docs')] } as never)
    useHomesStore.setState({
      homes: [
        { id: 'g1', name: 'Studio', rows: [{ address: 'docs::local', workspaceId: 'pd', label: 'docs' }] },
        { id: 'g2', name: 'Bakery', rows: [{ address: 'atlas::local', workspaceId: 'pa', label: 'atlas' }] },
      ],
      selectedId: 'g1',
    } as never)
    __seedActivityForTests(primaryScope(), { workspaces: [rollup('pd', '/w/docs', 'waiting'), rollup('pa', '/w/atlas', 'idle')] })

    let draws = 0
    let seen = ''
    function Probe(): null {
      draws++
      seen = `${useHomeNeedsYouNames(primaryScope())}|${useHomeGroupsNeedingYou(primaryScope())}`
      return null
    }
    render(<Probe />)
    expect(seen).toBe('docs|')
    const before = draws
    // atlas starts working, then goes idle: nobody waits on it.
    act(() => __seedActivityForTests(primaryScope(), { workspaces: [rollup('pd', '/w/docs', 'waiting'), rollup('pa', '/w/atlas', 'working')] }))
    act(() => __seedActivityForTests(primaryScope(), { workspaces: [rollup('pd', '/w/docs', 'waiting'), rollup('pa', '/w/atlas', 'idle')] }))
    expect(draws).toBe(before)
    // atlas waits on you, in the other group: named with it, its group marked.
    act(() => __seedActivityForTests(primaryScope(), { workspaces: [rollup('pd', '/w/docs', 'waiting'), rollup('pa', '/w/atlas', 'waiting')] }))
    expect(seen).toBe('docs, atlas (in Bakery)|g2')
    expect(draws).toBe(before + 1)
  })
})

describe('Home: a server out of reach for a day', () => {
  afterEach(() => vi.useRealTimers())

  it('guard: its last word stands 23 h 59 min, goes at 24 h on the pool’s next check, and comes back at once when it answers', () => {
    vi.useFakeTimers()
    const lastAnswer = new Date(2026, 11, 20, 18, 0, 0).getTime()
    vi.setSystemTime(lastAnswer)
    const host = 'b.example.k2.dev'
    useConnectHostStore.setState({
      activeHost: 'local',
      connectionStatus: 'connected',
      hosts: [{ id: 'b', label: 'Box B', hostname: host, port: 443, secure: true, token: 'tok', username: 'alice', remember: false, lastConnectedAt: null }],
    } as never)
    useHomesStore.setState({ homes: [{ id: 'g1', name: 'Bakery', rows: [{ address: `bee::${host}`, workspaceId: 'rb', label: 'Bee' }] }], selectedId: 'g1' } as never)
    const entry = (patch: Record<string, unknown>) =>
      hostPool.store.setState((st) => ({
        entries: {
          ...st.entries,
          [host]: {
            hostKey: host, saved: true, hostId: 'b', reach: 'offline', auth: 'ok', authNote: null, role: 'member', offlineStreak: 1, checkedAt: Date.now(),
            boot: { phase: 'ready', ready: true, version: '0.47.7', protocol: 1, instanceId: 'b', features: ['activity-live-busy'], at: lastAnswer },
            presence: [{ workspaceId: 'rb', handle: 'bee', name: 'Bee', path: '/w/bee', count: 0, people: [] }],
            activity: [{ workspaceId: 'rb', status: 'permission', display: 'waiting', live: true, busy: false, counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 } }],
            ...patch,
          } as never,
        },
      }))
    entry({})
    let seen = ''
    function Probe(): null {
      seen = useHomeNeedsYouNames(primaryScope())
      return null
    }
    render(<Probe />)
    expect(seen).toBe('Bee')
    // The Mac asleep overnight: the clock moves; the next check (still offline) reads it.
    act(() => {
      vi.setSystemTime(lastAnswer + 24 * 60 * 60_000 - 60_000)
      entry({ offlineStreak: 2, checkedAt: Date.now() })
    })
    expect(seen).toBe('Bee')
    act(() => {
      vi.setSystemTime(lastAnswer + 24 * 60 * 60_000)
      entry({ offlineStreak: 3, checkedAt: Date.now() })
    })
    expect(seen).toBe('')
    // It answers, Bee still waiting: named at once.
    act(() => entry({ reach: 'live', offlineStreak: 0, checkedAt: Date.now(), boot: { phase: 'ready', ready: true, version: '0.47.7', protocol: 1, instanceId: 'b', features: ['activity-live-busy'], at: Date.now() } }))
    expect(seen).toBe('Bee')
  })
})
