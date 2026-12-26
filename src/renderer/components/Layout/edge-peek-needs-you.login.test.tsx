// @vitest-environment jsdom
//
// The Server view's edge line and slim rail: an ended session of the
// window's own server counts nobody, though its stores still hold what the
// old login read.

import { describe, expect, it, vi } from 'vitest'
import { act, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))

import { useIdsNeedingYou } from './edge-peek-needs-you'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { __seedActivityForTests } from '@/stores/activity'
import { primaryScope } from '@/kessel/server-scope'

const boxB = { id: 'b', label: 'Box B', hostname: 'b.example.k2.dev', port: 443, secure: true, username: 'alice', token: 'tok', remember: false, lastConnectedAt: null } as ConnectHost
const docs = [{ id: 'pd', path: '/w/docs' }]

describe('the Server view: who needs you, signed in or not', () => {
  it('guard: the window’s server’s session ends (expired while connected): nobody, until a login is back', () => {
    useConnectHostStore.setState({ activeHost: boxB, hosts: [boxB], connectionStatus: 'connected' } as never)
    __seedActivityForTests(primaryScope(), {
      workspaces: [{ projectId: 'pd', workspacePath: '/w/docs', display: 'waiting', counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 }, since: null }],
    })
    let ids = ''
    function Probe(): null {
      ids = useIdsNeedingYou(docs)
      return null
    }
    render(<Probe />)
    expect(ids.split('\n').filter(Boolean)).toEqual(['pd'])
    act(() => useConnectHostStore.setState({ activeHost: { ...boxB, token: '' }, hosts: [{ ...boxB, token: '' }], connectionStatus: 'connecting' } as never))
    expect(ids).toBe('')
    act(() => useConnectHostStore.setState({ activeHost: boxB, hosts: [boxB], connectionStatus: 'connected' } as never))
    expect(ids.split('\n').filter(Boolean)).toEqual(['pd'])
  })
})
