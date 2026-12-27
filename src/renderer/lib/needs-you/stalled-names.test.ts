// Names of agents one of Home's servers says wait that no Home row names:
// its list of working agents, asked once per login and only for an id not
// asked for yet, tried again after a failed read, forgotten when that
// server's session ends.

import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
const list = vi.hoisted(() => ({ calls: 0, fail: false }))
vi.mock('@/lib/server-projects', () => ({
  fetchServerProjects: vi.fn(async () => {
    list.calls += 1
    if (list.fail) throw new Error('B is down')
    return [
      { id: 'rz', name: 'Zed', path: '/srv/zed', workspaces: [] },
      { id: 'ro', name: 'Old', path: '/srv/old', workspaces: [], retired: { at: 1 } },
    ]
  }),
}))

import { __resetStalledNamesForTests, noteUnknownAgents, stalledNames } from './stalled-names'
import { hostPool } from '@/lib/host-pool-instance'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const B = 'b.example.k2.dev'
const host = (token: string) => ({ id: 'b', label: 'Box B', hostname: B, port: 443, secure: true, username: 'alice', token, remember: false, lastConnectedAt: null }) as ConnectHost
const flush = () => new Promise((r) => setTimeout(r, 0))
beforeEach(() => {
  __resetStalledNamesForTests()
  list.calls = 0
  list.fail = false
  useConnectHostStore.setState({ activeHost: 'local', hosts: [host('tok-alice')], restrictedHosts: [] } as never)
  hostPool.syncLogins()
})

describe('names of agents not in Home', () => {
  it('guard: asked once per login for an unknown id, working agents only; a new login asks again', async () => {
    noteUnknownAgents(B, ['rz', 'ro'])
    noteUnknownAgents(B, ['rz', 'ro'])
    await flush()
    expect(list.calls).toBe(1)
    expect(stalledNames(B)).toEqual({ rz: { name: 'Zed', path: '/srv/zed' } })
    noteUnknownAgents(B, ['ro'])
    await flush()
    expect(list.calls).toBe(1)
    // Bob signs in there: Alice's list is not his; his own is asked.
    useConnectHostStore.setState({ hosts: [host('tok-bob')] } as never)
    expect(stalledNames(B)).toBeNull()
    noteUnknownAgents(B, ['rz'])
    await flush()
    expect(list.calls).toBe(2)
  })

  it('guard: a failed read is tried again with the next round', async () => {
    list.fail = true
    noteUnknownAgents(B, ['rz'])
    await flush()
    expect(stalledNames(B)).toEqual({})
    list.fail = false
    noteUnknownAgents(B, ['rz'])
    await flush()
    expect(list.calls).toBe(2)
    expect(stalledNames(B)).toEqual({ rz: { name: 'Zed', path: '/srv/zed' } })
  })

  it('guard: that server’s session ending forgets what its list said', async () => {
    noteUnknownAgents(B, ['rz'])
    await flush()
    hostPool.noteSignedOut(B)
    expect(stalledNames(B)).toBeNull()
  })
})
