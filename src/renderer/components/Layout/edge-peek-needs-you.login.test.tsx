// @vitest-environment jsdom
//
// The Server view's edge line and slim rail: an ended session of the
// window's own server counts nobody (what the old login read is gone), and
// a login that stands again counts what the server says now, read for it.

import { describe, expect, it, vi } from 'vitest'
import { act, render } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
/** What the window's server says its activity is now. */
const server = vi.hoisted(() => ({ snapshot: null as unknown }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => (route === 'activity/snapshot' ? server.snapshot : {})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))

import { useIdsNeedingYou } from './edge-peek-needs-you'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { attachActivity } from '@/stores/activity'
import { bootSessionEnd } from '@/stores/session-end'
import { noteServerVersion, primaryScope } from '@/kessel/server-scope'

bootSessionEnd()

const boxB = { id: 'b', label: 'Box B', hostname: 'b.example.k2.dev', port: 443, secure: true, username: 'alice', token: 'tok', remember: false, lastConnectedAt: null } as ConnectHost
const docs = [{ id: 'pd', path: '/w/docs' }]
const pdWaits = {
  instanceId: 'inst-b',
  seq: 1,
  serverNow: Date.now(),
  staleAfterSecs: 1800,
  rows: [],
  workspaces: [{ projectId: 'pd', workspacePath: '/w/docs', display: 'waiting', counts: { working: 0, monitoring: 0, waiting: 1, unverifiable: 0, idle: 0 }, since: null }],
}
const settle = async (): Promise<void> => {
  await new Promise((r) => setTimeout(r, 0))
  for (let i = 0; i < 5; i++) await Promise.resolve()
}

describe('the Server view: who needs you, signed in or not', () => {
  it('guard: the window’s server’s session ends (expired while connected): nobody; a login back is read again, and the server saying pd waits brings it back', async () => {
    useConnectHostStore.setState({ activeHost: boxB, hosts: [boxB], connectionStatus: 'connected' } as never)
    noteServerVersion(primaryScope().hostKey, '0.47.7', ['daemon-activity'])
    server.snapshot = pdWaits
    const detach = attachActivity(primaryScope())
    await act(settle)
    let ids = ''
    function Probe(): null {
      ids = useIdsNeedingYou(docs)
      return null
    }
    render(<Probe />)
    expect(ids.split('\n').filter(Boolean)).toEqual(['pd'])
    act(() => useConnectHostStore.setState({ activeHost: { ...boxB, token: '' }, hosts: [{ ...boxB, token: '' }], connectionStatus: 'connecting' } as never))
    expect(ids).toBe('')
    // The same login back, no socket hello: read for it once; the server
    // says pd waits.
    act(() => useConnectHostStore.setState({ activeHost: boxB, hosts: [boxB], connectionStatus: 'connected' } as never))
    await act(settle)
    expect(ids.split('\n').filter(Boolean)).toEqual(['pd'])
    detach()
  })
})
