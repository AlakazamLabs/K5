// @vitest-environment jsdom
// The + panel hears a switch change through the real event bus: a core
// turned on or off on the server shows in the New file column while it is
// open, on the window's own server and in a room of another server.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.hoisted(() => {
  Object.defineProperty(window.navigator, 'platform', { value: 'MacIntel', configurable: true })
})

const h = vi.hoisted(() => ({ cores: null as unknown, coreReads: [] as string[] }))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => {}), listen: vi.fn(async () => () => {}) }))
vi.mock('@/kessel/daemon-ws', async () => {
  const actual = await vi.importActual<typeof import('@/kessel/daemon-ws')>('@/kessel/daemon-ws')
  return {
    ...actual,
    getDaemonWs: vi.fn(async () => ({ port: 9999, token: 'tok', host: '127.0.0.1' })),
    daemonHttpBase: vi.fn(() => 'http://127.0.0.1:9999'),
    daemonWsBase: vi.fn(() => 'ws://127.0.0.1:9999'),
  }
})
vi.mock('@/lib/daemon-cli', async () => {
  const actual = await vi.importActual<typeof import('@/lib/daemon-cli')>('@/lib/daemon-cli')
  return {
    ...actual,
    daemonCliGet: vi.fn(async (scope: { id: string }, route: string) => {
      if (route === 'docs/cores') {
        h.coreReads.push(scope.id)
        return h.cores
      }
      return new Promise(() => {})
    }),
    daemonCliPost: vi.fn(async () => new Promise(() => {})),
  }
})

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
  send(): void {}
  close(): void {}
}
vi.stubGlobal('WebSocket', FakeWebSocket)

if (typeof Element !== 'undefined' && typeof Element.prototype.scrollIntoView !== 'function') {
  Element.prototype.scrollIntoView = () => {}
}

import { act, cleanup, fireEvent, renderHook, waitFor } from '@testing-library/react'
import { LOCAL_HOME_HOST, homeHostKey } from '@/lib/host-key'
import { __resetServerScopesForTests, noteServerVersion, primaryScope, scopeForHost, type ServerScope } from '@/kessel/server-scope'
import { subscribeToActiveState } from '@/stores/session-events'
import { useConnectHostStore, __resetConnectHostStoreForTests, type ConnectHost } from '@/stores/connect-host'
import { TabBar } from '@/components/TabBar/TabBar'
import { usePresetsStore } from '@/stores/presets'
import { useTabsStore } from '@/stores/tabs'
import type { Room } from '@/stores/room'
import { renderInPrimaryRoom } from '@/test-utils/primary-room'
import { takePress, type PressRoom } from '@/lib/press'
import { createRoomDisposal } from '@/stores/tabs-room-disposed'
import { closePlusMenu } from './plus-menu-open'
import { useNewFiles } from './useNewFiles'

const realFetch = usePresetsStore.getState().fetchPresets

function cores(boardOn: boolean, canChange = false): unknown {
  const core = (id: string, on: boolean) => ({ id, name: id, status: 'beta', description: '', view: 'live', on, open: { files: 0, participants: 0, paths: [] }, lastChange: null })
  return { ok: true, canChange, later: [], cores: [core('markdown', true), core('board', boardOn)] }
}

/** The server's app socket for `scope`, opened as the app opens it. */
async function appSocket(scope: ServerScope): Promise<{ push(frame: unknown): void; stop(): void }> {
  const before = FakeWebSocket.instances.length
  const stop = subscribeToActiveState(scope)
  await vi.waitFor(() => expect(FakeWebSocket.instances.length).toBeGreaterThan(before))
  const ws = FakeWebSocket.instances[FakeWebSocket.instances.length - 1]!
  ws.onopen?.()
  return { push: (frame) => ws.onmessage?.({ data: JSON.stringify(frame) }), stop }
}

const changed = { kind: 'doc_cores_changed', cores: { board: true }, core: 'board', on: true, by: 'someone' }
const row = (id: string): HTMLElement | null => document.querySelector(`[data-plus-item="${id}"]`)

beforeEach(() => {
  FakeWebSocket.instances = []
  h.coreReads = []
  h.cores = cores(false)
  useTabsStore.setState({ tabs: [], activeTabId: null, splitCount: 1, extraGroups: [], activeGroupIndex: 0 })
  usePresetsStore.setState({ presets: [], presetsLoaded: true, fetchPresets: vi.fn(async () => {}) })
  useTabsStore.getState().addTab('/ws', { title: 'T' })
})

afterEach(() => {
  act(() => closePlusMenu())
  cleanup()
  __resetServerScopesForTests()
  __resetConnectHostStoreForTests()
  usePresetsStore.setState({ presets: [], fetchPresets: realFetch })
})

describe('the + panel hears its server’s switches change', () => {
  it('guard: on the window’s own server: a core turned on shows in the open panel', async () => {
    noteServerVersion(LOCAL_HOME_HOST, null, ['mobile-sim-v1', 'board-file-v1', 'docs-cores-v1'])
    const socket = await appSocket(primaryScope())
    renderInPrimaryRoom(<TabBar cwd="/ws" groupIndex={0} />)
    await act(async () => {
      fireEvent.click(document.querySelector('[data-tab-add]')!)
    })
    await waitFor(() => expect(row('new:board')?.hasAttribute('data-muted')).toBe(true))
    h.cores = cores(true)
    await act(async () => socket.push(changed))
    await waitFor(() => expect(row('new:board')?.hasAttribute('data-muted')).toBe(false))
    expect(h.coreReads.length).toBe(2)
    socket.stop()
  })

  it('guard: in a room of another server: its own events come to its own scope, and are heard', async () => {
    const other: ConnectHost = { id: 'o', label: 'Box O', hostname: '10.20.0.8', port: 47800, username: 'alice', token: 'tok-o', secure: false, remember: false, lastConnectedAt: null }
    useConnectHostStore.getState().addHost(other)
    const scope = scopeForHost(homeHostKey(other))
    noteServerVersion(scope.hostKey, '99.0.0', ['board-file-v1', 'docs-cores-v1'])
    h.cores = cores(false, true)
    const socket = await appSocket(scope)
    const tabs = Object.assign(Object.create(useTabsStore) as typeof useTabsStore, { room: createRoomDisposal() })
    const room = { scope, readOnly: false, isPrimary: false, tabs, roomId: () => 'p:w' } as unknown as Room
    const press = takePress(room as unknown as PressRoom, { cwd: '/ws', group: 0 })
    const { result } = renderHook(() => useNewFiles(room, press, () => {}))
    // Settings here opens the window's own server: the line says which server, and how.
    await waitFor(() =>
      expect(result.current.newFiles?.coreOff?.(result.current.newFiles.kinds.find((k) => k.id === 'board')!)).toBe(
        `Board is off on ${press.label}. To turn it on, switch this window to ${press.label} and open Settings.`,
      ),
    )
    expect(press.label).toBe('Box O')
    h.cores = cores(true)
    await act(async () => socket.push(changed))
    await waitFor(() => expect(result.current.newFiles?.coreOff?.(result.current.newFiles.kinds.find((k) => k.id === 'board')!)).toBeNull())
    expect(h.coreReads).toEqual([scope.id, scope.id])
    socket.stop()
  })
})
