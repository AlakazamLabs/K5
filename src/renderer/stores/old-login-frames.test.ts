// @vitest-environment jsdom
//
// Frames of a login that is gone write nothing, through the real
// session-events socket (fake WebSocket at the boundary), the real unread
// store and the real activity feed:
//   - the window moved to another login (its live line unsubscribed and
//     reopened): a frame the old socket still delivers is dropped;
//   - no login held on the window's own server (signed out, expired): a
//     read-state or activity frame still arriving writes nothing.

import { afterAll, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: vi.fn(async () => ({ port: 9999, token: 'tok', host: '127.0.0.1' })),
  daemonHttpBase: vi.fn(() => 'http://127.0.0.1:9999'),
  daemonWsBase: vi.fn(() => 'ws://127.0.0.1:9999'),
  invalidateDaemonWs: vi.fn(),
  prewarmDaemonWs: vi.fn(),
  getLocalDaemonWs: vi.fn(async () => ({ port: 9999, token: 'tok', host: '127.0.0.1' })),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async () => ({})),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))

class FakeWebSocket {
  static instances: FakeWebSocket[] = []
  url: string
  onopen: (() => void) | null = null
  onmessage: ((ev: { data: unknown }) => void) | null = null
  onerror: (() => void) | null = null
  onclose: ((ev: { code: number; reason?: string }) => void) | null = null
  constructor(url: string) {
    this.url = url
    FakeWebSocket.instances.push(this)
  }
  close(): void {}
}
vi.stubGlobal('WebSocket', FakeWebSocket)
vi.stubGlobal('fetch', vi.fn(async () => {
  throw new TypeError('no network in this test')
}))
afterAll(() => vi.unstubAllGlobals())

import { subscribeToActiveState, onReadStateChanged } from './session-events'
import { primaryScope, noteServerVersion } from '@/kessel/server-scope'
import { useConnectHostStore, type ConnectHost } from './connect-host'
import { __resetUnreadForTests, initUnreadEvents, useUnreadStore } from './unread'
import { attachActivity, __resetActivityForTests } from './activity'
import { daemonCliGet } from '@/lib/daemon-cli'

const B: ConnectHost = { id: 'b', label: 'B', hostname: 'b.example.k2.dev', port: 443, secure: true, username: 'alice', token: 'tok-alice', remember: false, lastConnectedAt: null } as ConnectHost

async function openSocket(): Promise<{ ws: FakeWebSocket; unsub: () => void }> {
  const before = FakeWebSocket.instances.length
  const unsub = subscribeToActiveState(primaryScope())
  await vi.waitFor(() => expect(FakeWebSocket.instances.length).toBeGreaterThan(before))
  const ws = FakeWebSocket.instances[FakeWebSocket.instances.length - 1]!
  ws.onopen?.()
  return { ws, unsub }
}
const push = (ws: FakeWebSocket, frame: unknown) => ws.onmessage?.({ data: JSON.stringify(frame) })
const readFrame = (id: string) => ({ kind: 'thread_read', id, projectId: 'pd', seq: 1, lastReadSeq: 0, lastSeq: 1, unread: 1, waiting: 1, muted: false, total: 1, waitingTotal: 1 })

beforeEach(() => {
  __resetUnreadForTests()
  __resetActivityForTests()
  FakeWebSocket.instances = []
  useConnectHostStore.setState({ hosts: [B], activeHost: B, restrictedHosts: [], connectionStatus: 'connected' } as never)
  noteServerVersion(primaryScope().hostKey, '0.47.7', ['thread-read-v1', 'daemon-activity'])
})

describe('frames of a login that is gone', () => {
  it('guard: the live line unsubscribed for the next login: a frame the old socket still delivers reaches nobody', async () => {
    const heard = vi.fn()
    const off = onReadStateChanged(primaryScope(), heard)
    const { ws, unsub } = await openSocket()
    push(ws, readFrame('c-alice'))
    expect(heard).toHaveBeenCalledTimes(1)
    unsub()
    push(ws, readFrame('c-alice-late'))
    expect(heard).toHaveBeenCalledTimes(1)
    off()
  })

  it('guard: no login held on the window’s own server: a read-state frame writes nothing', async () => {
    initUnreadEvents()
    const { ws, unsub } = await openSocket()
    push(ws, readFrame('c-alice'))
    expect(Object.keys(useUnreadStore.getState().byKey)).toEqual(['thread:c-alice'])
    useUnreadStore.setState({ byKey: {}, total: 0, waitingTotal: 0 })
    useConnectHostStore.setState({ hosts: [{ ...B, token: '' }], activeHost: { ...B, token: '' } } as never)
    push(ws, readFrame('c-alice-late'))
    expect(Object.keys(useUnreadStore.getState().byKey)).toEqual([])
    unsub()
  })

  it('guard: no login held on the window’s own server: an activity frame writes nothing (and asks for nothing)', async () => {
    const detach = attachActivity(primaryScope())
    const { ws, unsub } = await openSocket()
    await new Promise((r) => setTimeout(r, 0))
    vi.mocked(daemonCliGet).mockClear()
    useConnectHostStore.setState({ hosts: [{ ...B, token: '' }], activeHost: { ...B, token: '' } } as never)
    push(ws, { kind: 'activity_changed', seq: 5, instanceId: 'inst-alice', row: null, removed: null, turnEnded: null, workspace: null })
    await new Promise((r) => setTimeout(r, 0))
    expect(vi.mocked(daemonCliGet).mock.calls.filter(([, route]) => route === 'activity/snapshot')).toEqual([])
    unsub()
    detach()
  })
})
