// @vitest-environment jsdom
//
// The agents that need you, on the window's own server, through the real
// stores (projects, activity, unread, the saved logins, Home's groups): the
// one rule (the rollup's ring), which session asks, since when and for
// what, the order, the same array while nothing changed, and nothing for a
// card, a hidden agent, an ended login or an agent taken away.

import { act, renderHook } from '@testing-library/react'
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { useStalledAgents } from './stalled-agents'
import { useProjectsStore, type ProjectWithWorkspaces } from '@/stores/projects'
import { __resetActivityForTests, __seedActivityForTests } from '@/stores/activity'
import { useUnreadStore } from '@/stores/unread'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useHomesStore } from '@/stores/homes'
import { primaryScope } from '@/kessel/server-scope'
import type { ActivityDisplay, ActivityRow, ActivityWorkspace } from '@/stores/session-events'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const BOX: ConnectHost = { id: 'b', label: 'Box B', hostname: 'b.example.k2.dev', port: 443, secure: true, username: 'alice', token: 'tok-alice', remember: false, lastConnectedAt: null } as ConnectHost
const HOST = 'b.example.k2.dev'

const project = (id: string, name: string, extra: Partial<ProjectWithWorkspaces> = {}): ProjectWithWorkspaces =>
  ({ id, name, path: `/w/${id}`, handle: id, color: '#336699', iconUrl: null, workspaces: [], ...extra }) as ProjectWithWorkspaces

function row(sessionId: string, projectId: string, display: ActivityDisplay, over: Partial<ActivityRow> = {}): ActivityRow {
  return {
    sessionId,
    agentName: projectId,
    projectId,
    workspacePath: `/w/${projectId}`,
    harness: 'claude',
    display,
    lead: { state: display === 'waiting' ? 'waiting' : display === 'working' ? 'working' : 'idle', outcome: 'none', since: 0, promptId: null },
    children: { subagents: 0, shells: 0, monitors: 0, crons: 0, unknown: 0, owed: 0, waiting: 0 },
    turnStartedAt: null,
    evidenceAt: 1,
    evidenceSource: 'hook',
    reason: 'turn_running',
    staleSince: null,
    confirmed: true,
    rev: 1,
    ...over,
  } as ActivityRow
}

function rollup(projectId: string, display: ActivityDisplay): ActivityWorkspace {
  const counts = { working: 0, monitoring: 0, waiting: 0, unverifiable: 0, idle: 0 }
  counts[display] = 1
  return { projectId, workspacePath: `/w/${projectId}`, display, counts, since: null }
}

/** The server's activity: these rows, and each project's rollup from them. */
function serverSays(rows: ActivityRow[]): void {
  const byProject = new Map<string, ActivityDisplay>()
  for (const r of rows) if (r.projectId && (r.display === 'waiting' || !byProject.has(r.projectId))) byProject.set(r.projectId, r.display)
  __seedActivityForTests(primaryScope(), { rows, workspaces: [...byProject].map(([p, d]) => rollup(p, d)) })
}

const waits = (sessionId: string, projectId: string, since: number, on: 'permission' | 'question' = 'permission', agentName = projectId) =>
  row(sessionId, projectId, 'waiting', { agentName, waitsOnPerson: { by: 'lead', on, since, confirmed: true } })

beforeEach(() => {
  __resetActivityForTests()
  useConnectHostStore.setState({ activeHost: BOX, hosts: [BOX], restrictedHosts: [], connectionStatus: 'connected' } as never)
  useProjectsStore.setState({ projects: [project('pa', 'Atlas'), project('pb', 'Beacon'), project('pc', 'Cedar')] } as never)
  useHomesStore.setState({ homes: [{ id: 'g1', name: 'Studio', rows: [{ address: `pb::${HOST}`, workspaceId: 'pb', label: 'Beacon' }] }], selectedId: 'g1' } as never)
  useUnreadStore.setState({ byKey: {}, total: 0, waitingTotal: 0 } as never)
})

describe('the window’s own server: who needs you', () => {
  it('guard: every agent of the server whose terminal waits, in or out of Home, with since, what for and its Home group', () => {
    serverSays([waits('s-a', 'pa', 2_000, 'question'), waits('s-b', 'pb', 1_000), row('s-c', 'pc', 'working')])
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current.map((a) => [a.key, a.name, a.since, a.on, a.homeGroup])).toEqual([
      [`${HOST}|pb`, 'Beacon', 1_000, 'permission', 'g1'],
      [`${HOST}|pa`, 'Atlas', 2_000, 'question', null],
    ])
    expect(result.current[0]).toMatchObject({ hostKey: HOST, projectId: 'pb', path: '/w/pb', serverLabel: 'Box B', session: null })
    expect(result.current[0]!.avatar).toEqual({ color: '#336699', iconUrl: null, address: `pb::${HOST}` })
  })

  it('guard: longest wait first, those without a time after them', () => {
    serverSays([row('s-a', 'pa', 'waiting'), waits('s-b', 'pb', 5_000), waits('s-c', 'pc', 3_000)])
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current.map((a) => a.projectId)).toEqual(['pc', 'pb', 'pa'])
    expect(result.current[2]!.since).toBeNull()
  })

  it('guard: a sidecar that asks names its session', () => {
    serverSays([row('s-main', 'pa', 'working'), waits('s-side', 'pa', 1_000, 'question', 'pa-reviewer')])
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current.map((a) => a.session)).toEqual([{ agentName: 'pa-reviewer', name: null, sidecar: true }])
    expect(result.current[0]!.on).toBe('question')
  })

  it('guard: the main chat’s old unconfirmed wait and a sidecar really stuck: the sidecar is named, with its own since', () => {
    serverSays([
      row('s-main', 'pa', 'waiting', { waitsOnPerson: { by: 'lead', on: 'permission', since: 100, confirmed: false } }),
      waits('s-side', 'pa', 5_000, 'question', 'pa-reviewer'),
    ])
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current.map((a) => [a.session, a.since, a.on])).toEqual([[{ agentName: 'pa-reviewer', name: null, sidecar: true }, 5_000, 'question']])
  })

  it('guard: only old unconfirmed waits: the longest of them is the one named', () => {
    serverSays([
      row('s-main', 'pa', 'waiting', { waitsOnPerson: { by: 'lead', on: 'permission', since: 300, confirmed: false } }),
      row('s-side', 'pa', 'waiting', { agentName: 'pa-side', waitsOnPerson: { by: 'lead', on: 'question', since: 100, confirmed: false } }),
    ])
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current.map((a) => [a.session?.agentName ?? null, a.since, a.on])).toEqual([['pa-side', 100, 'question']])
  })

  it('guard: a card waiting on you is no row (only a stuck terminal is)', () => {
    serverSays([row('s-a', 'pa', 'working')])
    useUnreadStore.setState({
      byKey: { 'thread:c1': { kind: 'thread', id: 'c1', projectId: 'pa', lastReadSeq: 0, lastSeq: 1, unread: 1, waiting: 1, muted: false, mutedUntil: null } },
      total: 1,
      waitingTotal: 1,
    } as never)
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current).toEqual([])
  })

  it('guard: an agent this login isn’t told about changes nothing, though its activity waits', () => {
    serverSays([waits('s-a', 'pa', 1_000), waits('s-x', 'px', 500)])
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current.map((a) => a.projectId)).toEqual(['pa'])
  })

  it('guard: a retired agent is no row', () => {
    useProjectsStore.setState({ projects: [project('pa', 'Atlas', { retired: { at: 1 } as never })] } as never)
    serverSays([waits('s-a', 'pa', 1_000)])
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current).toEqual([])
  })

  it('guard: the login gone (signed out, expired, a temporary password, another person): its rows go in the same render', () => {
    serverSays([waits('s-a', 'pa', 1_000)])
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current).toHaveLength(1)
    act(() => useConnectHostStore.setState({ activeHost: { ...BOX, token: '' }, hosts: [{ ...BOX, token: '' }] } as never))
    expect(result.current).toEqual([])
    act(() => useConnectHostStore.setState({ activeHost: BOX, hosts: [BOX], restrictedHosts: ['b'] } as never))
    expect(result.current).toEqual([])
  })

  it('guard: access to one agent taken away (gone from the list): its row goes at once', () => {
    serverSays([waits('s-a', 'pa', 1_000), waits('s-b', 'pb', 2_000)])
    const { result } = renderHook(() => useStalledAgents())
    expect(result.current).toHaveLength(2)
    act(() => useProjectsStore.setState({ projects: [project('pb', 'Beacon')] } as never))
    expect(result.current.map((a) => a.projectId)).toEqual(['pb'])
  })

  it('guard: the same array while nothing it shows changed', () => {
    serverSays([waits('s-a', 'pa', 1_000)])
    const { result, rerender } = renderHook(() => useStalledAgents())
    const first = result.current
    rerender()
    expect(result.current).toBe(first)
    act(() => useHomesStore.setState({ selectedId: 'g1' } as never))
    act(() => useUnreadStore.setState({ total: 3 } as never))
    act(() => serverSays([waits('s-a', 'pa', 1_000), row('s-b', 'pb', 'working')]))
    expect(result.current).toBe(first)
    act(() => serverSays([]))
    expect(result.current).toEqual([])
  })
})
